// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! HTTP server for the AppRafter admission webhook.
//!
//! Exposes three routes:
//!   - POST /validate — accepts AdmissionReview JSON, validates the
//!     embedded Application object's spec, and returns a corresponding
//!     AdmissionReview response.
//!   - GET /healthz   — liveness probe.
//!   - GET /readyz    — readiness probe.
//!
//! The AdmissionReview shape is hand-rolled via `serde_json::Value`
//! to avoid pulling in the heavy `kube` crate; the request /
//! response wire format follows admission.k8s.io/v1.

use axum::{
    extract::Json,
    http::StatusCode,
    response::IntoResponse,
    routing::{get, post},
    Router,
};
use serde_json::{json, Value};
use tracing::warn;

use crate::validator::{
    validate_application_name_for_jetstream, validate_application_spec, ValidationError,
};

/// Build the axum router. Used by main.rs (binding to a port) and
/// by integration tests (`tower::ServiceExt::oneshot`).
pub fn build_router() -> Router {
    Router::new()
        .route("/validate", post(validate_handler))
        .route("/healthz", get(healthz_handler))
        .route("/readyz", get(readyz_handler))
}

async fn healthz_handler() -> &'static str {
    "ok"
}

async fn readyz_handler() -> &'static str {
    "ready"
}

async fn validate_handler(Json(review): Json<Value>) -> impl IntoResponse {
    let api_version = review
        .get("apiVersion")
        .and_then(Value::as_str)
        .unwrap_or("admission.k8s.io/v1")
        .to_string();
    let request = match review.get("request").and_then(Value::as_object) {
        Some(r) => r,
        None => {
            warn!("AdmissionReview missing request field");
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({
                    "apiVersion": api_version,
                    "kind": "AdmissionReview",
                    "response": {
                        "uid": "",
                        "allowed": false,
                        "status": {
                            "code": 400,
                            "message": "AdmissionReview is missing the request field"
                        }
                    }
                })),
            );
        }
    };

    let uid = request
        .get("uid")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();

    let kind = request
        .get("kind")
        .and_then(|v| v.get("kind"))
        .and_then(Value::as_str)
        .unwrap_or("");

    let object = request
        .get("object")
        .cloned()
        .unwrap_or(Value::Object(Default::default()));
    // `oldObject` is only present on UPDATE operations. The
    // MigrationPlan validator uses it for spec.scope
    // immutability; other validators ignore it.
    let old_object = request.get("oldObject").cloned();
    let user_info = request
        .get("userInfo")
        .cloned()
        .unwrap_or_else(|| Value::Object(Default::default()));
    let operation = request
        .get("operation")
        .and_then(Value::as_str)
        .unwrap_or("");

    // The targeted subresource, if any. A status-subresource write
    // (`kubectl patch --subresource=status`, or a direct
    // `patch <resource>/status` API call) sets `request.subResource` to
    // `"status"`; a write to the main object leaves it absent.
    let sub_resource = request.get("subResource").and_then(Value::as_str);

    // 2.16b-sec (F-1): `Application.status` is the root of trust for the
    // app-migration gate (`status.lastAppliedSpec` is the baseline every
    // destructive-change detection diffs against). The ONLY legitimate
    // writer is the operator's authenticated ServiceAccount; any other
    // subject with `patch applications/status` RBAC could zero
    // `lastAppliedSpec` and silently disarm the gate. Reject every
    // non-operator write to the `Application/status` subresource.
    //
    // F-1: the guard now gates on the AUTHENTICATED `request.userInfo.username`
    // (which the apiserver authenticates), NOT on the `fieldManager` — the
    // fieldManager is a client-supplied string (`--field-manager=...`) any
    // subject can set to `apprafter-operator`, so the old check was trivially
    // bypassable. The fieldManager is kept only as a logged detail. This runs
    // BEFORE the per-kind spec validation `match` below — a status write
    // carries no meaningful `spec` change to validate, only the writer check.
    if kind == "Application" && sub_resource == Some("status") {
        let expected_sa = crate::validator::operator_service_account();
        if !crate::validator::application_status_write_allowed(&user_info, expected_sa) {
            let username = user_info
                .get("username")
                .and_then(Value::as_str)
                .unwrap_or("<unknown>");
            let fm = request_field_manager(request).unwrap_or("<none>");
            let message = format!(
                "Application.status is operator-owned; rejected write from {username} (only the operator ServiceAccount may write it). The migration gate's baseline (status.lastAppliedSpec) must not be overwritten."
            );
            warn!(
                target: "admission_webhook",
                username = %username,
                fieldManager = %fm,
                "rejected non-operator Application.status write"
            );
            return (
                StatusCode::OK,
                Json(json!({
                    "apiVersion": api_version,
                    "kind": "AdmissionReview",
                    "response": {
                        "uid": uid,
                        "allowed": false,
                        "status": {
                            "code": 403,
                            "message": message
                        }
                    }
                })),
            );
        }
    }

    // 2.16b-sec (F-1b): `MigrationPlan.status` has no ownership guard at the
    // CRD layer — only the FSM phase-order (in `validate_migrationplan`). A
    // subject holding `patch migrationplans/status` RBAC could forge
    // `phase→approved` (self-approve) OR write `executedSteps`/`approvedBy`/
    // other controller-owned status fields. Field-restrict external writes:
    // the operator SA (or admin) may write ANY status field; any other
    // (external) subject may change ONLY `status.phase`
    // `pending-approval → approved` (the approval signal), nothing else.
    // Layered ON TOP of the FSM validator, which still runs in the `match`
    // below. Runs on an UPDATE to the status subresource (an approval is a
    // patch of an existing plan — CREATE has no `oldObject`).
    if kind == "MigrationPlan" && sub_resource == Some("status") {
        let expected_sa = crate::validator::operator_service_account();
        let old_status = old_object
            .as_ref()
            .and_then(|o| o.get("status"))
            .cloned()
            .unwrap_or(Value::Null);
        let new_status = object.get("status").cloned().unwrap_or(Value::Null);
        if let Err(message) = crate::validator_migrationplan::migrationplan_status_write_allowed(
            &user_info,
            expected_sa,
            &old_status,
            &new_status,
        ) {
            let username = user_info
                .get("username")
                .and_then(Value::as_str)
                .unwrap_or("<unknown>");
            warn!(
                target: "admission_webhook",
                username = %username,
                "rejected non-operator MigrationPlan.status write"
            );
            return (
                StatusCode::OK,
                Json(json!({
                    "apiVersion": api_version,
                    "kind": "AdmissionReview",
                    "response": {
                        "uid": uid,
                        "allowed": false,
                        "status": {
                            "code": 403,
                            "message": message
                        }
                    }
                })),
            );
        }
    }

    // 2.16b (S7.2): `Application.spec.environment` is IMMUTABLE on UPDATE.
    // It selects which `environments.<env>` override the operator unifies
    // onto `base` (ADR 0044); flipping it (dev→prod) swaps the ENTIRE
    // effective spec at once (image/replicas/expose/env/needs, override-wins)
    // — a gate-laundering vector that would never be audited as the
    // destructive change it is. A different environment is a DIFFERENT
    // deployment (`<name>-<env>` is its own Argo Application / Application
    // CR), not an edit to an existing CR. Mirrors the RetainedClaim
    // spec-immutability guard. Runs ONLY on an UPDATE to the MAIN resource:
    // CREATE has no `oldObject` (each per-env CR is created once, allowed),
    // and a status-subresource write carries no `spec` (skip — the
    // operator-ownership guard above is the whole check for it).
    if kind == "Application" && sub_resource != Some("status") && operation == "UPDATE" {
        let old_env = old_object
            .as_ref()
            .and_then(|o| o.pointer("/spec/environment"))
            .and_then(Value::as_str);
        let new_env = object.pointer("/spec/environment").and_then(Value::as_str);
        if !crate::validator::environment_update_allowed(old_env, new_env) {
            let was = old_env.unwrap_or("<unset>");
            let to = new_env.unwrap_or("<unset>");
            let message = format!(
                "spec.environment is immutable on UPDATE (was '{was}', cannot change to '{to}') — a different environment is a different deployment (<name>-<env>), not an edit"
            );
            warn!(
                target: "admission_webhook",
                was = %was,
                to = %to,
                "rejected Application spec.environment change on UPDATE"
            );
            return (
                StatusCode::OK,
                Json(json!({
                    "apiVersion": api_version,
                    "kind": "AdmissionReview",
                    "response": {
                        "uid": uid,
                        "allowed": false,
                        "status": {
                            "code": 403,
                            "message": message
                        }
                    }
                })),
            );
        }
    }

    // WI-294 (ADR 0052): Migration approval annotations (`approve-migration` on
    // Application and `migration-action` on MigrationPlan) may only be written
    // by argocd-server (UI resource action), the operator SA, or cluster-admin —
    // never by GitOps sync (`argocd-application-controller`) or arbitrary users.
    if matches!(kind, "Application" | "MigrationPlan")
        && sub_resource != Some("status")
        && matches!(operation, "CREATE" | "UPDATE")
    {
        let ann_key = if kind == "Application" {
            operator_core::ANN_APPROVE_MIGRATION
        } else {
            operator_core::ANN_MIGRATION_ACTION
        };
        let expected_sa = crate::validator::operator_service_account();
        let argocd_server_sa = crate::validator::argocd_server_service_account();
        if let Err(message) = crate::validator::approval_annotation_write_allowed(
            ann_key,
            old_object.as_ref(),
            &object,
            &user_info,
            expected_sa,
            argocd_server_sa,
        ) {
            let username = user_info
                .get("username")
                .and_then(Value::as_str)
                .unwrap_or("<unknown>");
            warn!(
                target: "admission_webhook",
                kind = %kind,
                annotation = %ann_key,
                username = %username,
                "rejected protected migration approval annotation write"
            );
            return (
                StatusCode::OK,
                Json(json!({
                    "apiVersion": api_version,
                    "kind": "AdmissionReview",
                    "response": {
                        "uid": uid,
                        "allowed": false,
                        "status": {
                            "code": 403,
                            "message": message
                        }
                    }
                })),
            );
        }
    }

    // WI-239: Only the operator SA or cluster-admin may remove the
    // `apprafter.io/application-delete` finalizer on an Application UPDATE.
    if kind == "Application" && sub_resource != Some("status") && operation == "UPDATE" {
        let expected_sa = crate::validator::operator_service_account();
        if let Err(message) = crate::validator::delete_finalizer_removal_allowed(
            old_object.as_ref(),
            &object,
            &user_info,
            expected_sa,
        ) {
            let username = user_info
                .get("username")
                .and_then(Value::as_str)
                .unwrap_or("<unknown>");
            warn!(
                target: "admission_webhook",
                kind = %kind,
                username = %username,
                "rejected unauthorized application-delete finalizer removal"
            );
            return (
                StatusCode::OK,
                Json(json!({
                    "apiVersion": api_version,
                    "kind": "AdmissionReview",
                    "response": {
                        "uid": uid,
                        "allowed": false,
                        "status": {
                            "code": 403,
                            "message": message
                        }
                    }
                })),
            );
        }
    }

    let errors = match kind {
        // A status-subresource write carries no meaningful spec change to
        // validate — the operator-ownership guard above is the whole check
        // for `Application/status`, and the operator's own status object
        // has no `spec`. Skip spec validation for it (allow); the main
        // Application resource still runs the full spec validator.
        "Application" if sub_resource == Some("status") => Vec::new(),
        "Application" => {
            let spec = object
                .get("spec")
                .cloned()
                .unwrap_or(Value::Object(Default::default()));
            let mut errs = validate_application_spec(&spec);
            // H4 (round-7 review): needs `object.metadata`, which
            // validate_application_spec never sees (it takes `spec`
            // alone) — this is the one call site that holds both, so the
            // check is wired here instead of threaded through that
            // function's ~120 call sites.
            let name = object
                .get("metadata")
                .and_then(|m| m.get("name"))
                .and_then(Value::as_str)
                .unwrap_or("");
            errs.extend(validate_application_name_for_jetstream(name, &spec));
            errs
        }
        "PlatformStack" => crate::validator_platformstack::validate_platformstack(&object),
        "MigrationPlan" => {
            crate::validator_migrationplan::validate_migrationplan(&object, old_object.as_ref())
        }
        "SourceCredential" => crate::validator_sourcecredential::validate_sourcecredential(&object),
        "ServiceProvider" => crate::validator_serviceprovider::validate_serviceprovider(&object),
        "ResourceClaim" => crate::validator_resourceclaim::validate_resourceclaim(
            &object,
            old_object.as_ref(),
            &user_info,
            operation,
        ),
        "RetainedClaim" => crate::validator_retainedclaim::validate_retainedclaim(
            &object,
            old_object.as_ref(),
            &user_info,
            operation,
        ),
        "SharedVolume" => crate::validator::validate_sharedvolume(&object),
        // A DELETE carries the object under deletion as `oldObject` and an
        // EMPTY `object`, so this arm must read the former — validating
        // `object` would see nothing and allow every delete.
        "SharedDatabase" if operation == "DELETE" => {
            crate::validator::validate_shareddatabase_delete(old_object.as_ref())
        }
        "SharedDatabase" => crate::validator::validate_shareddatabase(&object),
        _ => {
            // Webhook registered for an unrecognised kind — allow,
            // log once for operator visibility. The
            // ValidatingWebhookConfiguration's rules list is the
            // source of truth for which kinds reach this handler;
            // unknown kinds should not surface in production.
            warn!(target: "admission_webhook", "AdmissionReview for unrecognised kind {kind:?}; allowing");
            return (
                StatusCode::OK,
                Json(json!({
                    "apiVersion": api_version,
                    "kind": "AdmissionReview",
                    "response": {
                        "uid": uid,
                        "allowed": true,
                    }
                })),
            );
        }
    };

    if errors.is_empty() {
        return (
            StatusCode::OK,
            Json(json!({
                "apiVersion": api_version,
                "kind": "AdmissionReview",
                "response": {
                    "uid": uid,
                    "allowed": true,
                }
            })),
        );
    }

    let message = render_error_message(kind, &errors);
    (
        StatusCode::OK,
        Json(json!({
            "apiVersion": api_version,
            "kind": "AdmissionReview",
            "response": {
                "uid": uid,
                "allowed": false,
                "status": {
                    "code": 400,
                    "message": message
                }
            }
        })),
    )
}

/// 2.16b-sec (F-1): the `fieldManager` that issued this write, or `None`.
///
/// The apiserver forwards the operation's options object in
/// `request.options` — a `PatchOptions` for PATCH, a `CreateOptions` for
/// CREATE, an `UpdateOptions` for UPDATE — and the SSA/Apply field manager
/// is its `fieldManager` field. Returns `None` when the options object is
/// absent or carries no `fieldManager`.
///
/// F-1: the fieldManager is NO LONGER a gate — it is a client-supplied,
/// UNAUTHENTICATED string (anyone can pass `--field-manager=apprafter-operator`),
/// so gating on it was trivially bypassable. The `Application.status` guard now
/// gates on the authenticated `request.userInfo.username`; this value is read
/// ONLY as a logged detail for operator visibility.
fn request_field_manager(request: &serde_json::Map<String, Value>) -> Option<&str> {
    request
        .get("options")
        .and_then(|o| o.get("fieldManager"))
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
}

fn render_error_message(kind: &str, errors: &[ValidationError]) -> String {
    let mut out = format!("{kind} is invalid: ");
    for (i, e) in errors.iter().enumerate() {
        if i > 0 {
            out.push_str("; ");
        }
        out.push_str(&e.field);
        out.push_str(": ");
        out.push_str(&e.message);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::Request;
    use serde_json::json;
    use tower::ServiceExt;

    #[test]
    fn renders_single_error() {
        let msg = render_error_message(
            "Application",
            &[ValidationError::new("spec.base.image", "is required")],
        );
        assert!(msg.starts_with("Application is invalid: "));
        assert!(msg.contains("spec.base.image: is required"));
    }

    #[test]
    fn renders_multiple_errors_with_separator() {
        let msg = render_error_message(
            "Application",
            &[
                ValidationError::new("a", "x"),
                ValidationError::new("b", "y"),
            ],
        );
        assert!(msg.contains("a: x; b: y"));
    }

    #[test]
    fn renders_platformstack_kind_in_message() {
        let msg = render_error_message(
            "PlatformStack",
            &[ValidationError::new("metadata.name", "must be default")],
        );
        assert!(msg.starts_with("PlatformStack is invalid: "));
        assert!(msg.contains("metadata.name: must be default"));
    }

    fn admission_review_for_kind(kind: &str, object: serde_json::Value) -> serde_json::Value {
        json!({
            "apiVersion": "admission.k8s.io/v1",
            "kind": "AdmissionReview",
            "request": {
                "uid": "deadbeef",
                "kind": { "group": "apprafter.io", "version": "v1alpha1", "kind": kind },
                "object": object,
            }
        })
    }

    /// Like `admission_review_for_kind` but also sets `request.userInfo`
    /// and `request.operation` — required for the ResourceClaim identity gate.
    fn admission_review_with_user(
        kind: &str,
        object: serde_json::Value,
        username: &str,
        groups: &[&str],
        operation: &str,
    ) -> serde_json::Value {
        json!({
            "apiVersion": "admission.k8s.io/v1",
            "kind": "AdmissionReview",
            "request": {
                "uid": "deadbeef",
                "kind": { "group": "apprafter.io", "version": "v1alpha1", "kind": kind },
                "object": object,
                "operation": operation,
                "userInfo": {
                    "username": username,
                    "groups": groups,
                },
            }
        })
    }

    #[tokio::test]
    async fn rejects_platformstack_with_wrong_name() {
        let router = build_router();
        let body = admission_review_for_kind(
            "PlatformStack",
            json!({
                "metadata": { "name": "other", "namespace": "apprafter-system" },
                "spec": {
                    "source": {
                        "upstream": "oci://ghcr.io/apprafter/platform-stack",
                        "repoURL": "oci://ghcr.io/apprafter/platform-stack",
                        "checkInterval": "6h"
                    },
                    "values": { "tier": 1 }
                }
            }),
        );

        let response = router
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/validate")
                    .header("content-type", "application/json")
                    .body(Body::from(body.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::OK);
        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        let parsed: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(parsed["response"]["allowed"], json!(false));
        let msg = parsed["response"]["status"]["message"].as_str().unwrap();
        assert!(msg.contains("PlatformStack is invalid"));
        assert!(msg.contains("metadata.name"));
    }

    #[tokio::test]
    async fn accepts_valid_platformstack() {
        let router = build_router();
        let body = admission_review_for_kind(
            "PlatformStack",
            json!({
                "metadata": { "name": "default", "namespace": "apprafter-system" },
                "spec": {
                    "source": {
                        "upstream": "oci://ghcr.io/apprafter/platform-stack",
                        "repoURL": "oci://ghcr.io/apprafter/platform-stack",
                        "checkInterval": "6h"
                    },
                    "values": { "tier": 1 }
                }
            }),
        );

        let response = router
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/validate")
                    .header("content-type", "application/json")
                    .body(Body::from(body.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();

        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        let parsed: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(parsed["response"]["allowed"], json!(true));
    }

    #[tokio::test]
    async fn accepts_valid_serviceprovider() {
        let router = build_router();
        let body = admission_review_for_kind(
            "ServiceProvider",
            json!({
                "metadata": { "name": "pg-integrated", "namespace": "apprafter-system" },
                "spec": { "type": "pg", "backend": "cloudnative-pg" }
            }),
        );

        let response = router
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/validate")
                    .header("content-type", "application/json")
                    .body(Body::from(body.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();

        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        let parsed: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(parsed["response"]["allowed"], json!(true));
    }

    #[tokio::test]
    async fn rejects_serviceprovider_with_unknown_type() {
        let router = build_router();
        let body = admission_review_for_kind(
            "ServiceProvider",
            json!({
                "metadata": { "name": "kafka-provider", "namespace": "apprafter-system" },
                "spec": { "type": "kafka", "backend": "strimzi" }
            }),
        );

        let response = router
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/validate")
                    .header("content-type", "application/json")
                    .body(Body::from(body.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::OK);
        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        let parsed: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(parsed["response"]["allowed"], json!(false));
        let msg = parsed["response"]["status"]["message"].as_str().unwrap();
        assert!(msg.starts_with("ServiceProvider is invalid: "));
    }

    // ── 2.16b-sec F-1: Application.status ownership guard (end-to-end) ────

    /// The default operator SA the webhook resolves to in-process (no
    /// `OPERATOR_SERVICEACCOUNT` set in the test harness → the fallback).
    const OPERATOR_SA: &str = "system:serviceaccount:apprafter-system:apprafter-operator";

    /// AdmissionReview for a status-subresource write, carrying the
    /// AUTHENTICATED `userInfo` the apiserver stamps (F-1: this — not the
    /// client-supplied `fieldManager` — is what the guard consults). A
    /// `fieldManager` is still attached to prove it is NOT the gate.
    fn admission_status_write(
        kind: &str,
        username: Option<&str>,
        groups: &[&str],
        operation: &str,
    ) -> serde_json::Value {
        let mut request = json!({
            "uid": "deadbeef",
            "kind": { "group": "apprafter.io", "version": "v1alpha1", "kind": kind },
            "subResource": "status",
            "operation": operation,
            "object": {
                "metadata": { "name": "web", "namespace": "demo" },
                "status": { "lastAppliedSpec": null }
            },
            // A spoofable fieldManager is always present to prove the gate
            // ignores it — the userInfo below is the only thing that matters.
            "options": {
                "apiVersion": "meta.k8s.io/v1",
                "kind": "PatchOptions",
                "fieldManager": "apprafter-operator",
            },
        });
        if let Some(u) = username {
            request["userInfo"] = json!({ "username": u, "groups": groups });
        }
        json!({
            "apiVersion": "admission.k8s.io/v1",
            "kind": "AdmissionReview",
            "request": request,
        })
    }

    async fn post_review(body: serde_json::Value) -> serde_json::Value {
        let router = build_router();
        let response = router
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/validate")
                    .header("content-type", "application/json")
                    .body(Body::from(body.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        serde_json::from_slice(&bytes).unwrap()
    }

    #[tokio::test]
    async fn allows_application_status_write_from_operator_user() {
        let parsed = post_review(admission_status_write(
            "Application",
            Some(OPERATOR_SA),
            &["system:serviceaccounts"],
            "UPDATE",
        ))
        .await;
        assert_eq!(
            parsed["response"]["allowed"],
            json!(true),
            "the operator's own status write must pass, or the reconcile breaks"
        );
    }

    #[tokio::test]
    async fn rejects_application_status_write_from_other_user_despite_spoofed_manager() {
        // F-1 regression: even though `options.fieldManager` is set to
        // `apprafter-operator` (the old, spoofable gate), the authenticated
        // userInfo is `alice` → REJECT. This is the core of the finding.
        let parsed = post_review(admission_status_write(
            "Application",
            Some("alice"),
            &["system:authenticated"],
            "UPDATE",
        ))
        .await;
        assert_eq!(parsed["response"]["allowed"], json!(false));
        let msg = parsed["response"]["status"]["message"].as_str().unwrap();
        assert!(
            msg.contains("operator-owned"),
            "expected ownership message, got {msg:?}"
        );
        assert!(
            msg.contains("alice"),
            "expected the offending username in the message, got {msg:?}"
        );
        assert!(
            msg.contains("lastAppliedSpec"),
            "expected the baseline reference in the message, got {msg:?}"
        );
    }

    #[tokio::test]
    async fn rejects_application_status_write_with_no_user_info() {
        let parsed = post_review(admission_status_write("Application", None, &[], "UPDATE")).await;
        assert_eq!(
            parsed["response"]["allowed"],
            json!(false),
            "an absent userInfo must be denied (only the operator writes Application.status)"
        );
    }

    #[tokio::test]
    async fn allows_application_status_write_from_admin_break_glass() {
        let parsed = post_review(admission_status_write(
            "Application",
            Some("kubernetes-admin"),
            &["system:masters", "system:authenticated"],
            "UPDATE",
        ))
        .await;
        assert_eq!(
            parsed["response"]["allowed"],
            json!(true),
            "cluster-admin break-glass may write Application.status"
        );
    }

    // ── 2.16b-sec F-1b: MigrationPlan.status field-level allowlist (e2e) ──

    /// AdmissionReview for a MigrationPlan status-subresource UPDATE. `object`
    /// and `oldObject` carry the full plan (valid platform-scope spec) with
    /// the given new/old `status.phase`; `new_extra_status` merges extra
    /// status fields onto the new object (to exercise the field allowlist).
    fn migrationplan_status_update(
        username: &str,
        groups: &[&str],
        old_phase: &str,
        new_phase: &str,
        new_extra_status: serde_json::Value,
    ) -> serde_json::Value {
        let plan = |phase: &str, extra: &serde_json::Value| {
            let mut status = json!({ "phase": phase });
            if let Some(m) = extra.as_object() {
                for (k, v) in m {
                    status[k] = v.clone();
                }
            }
            json!({
                "metadata": { "name": "platform-0-2-0", "namespace": "apprafter-system" },
                "spec": {
                    "scope": { "type": "platform", "platform": { "components": ["apprafter-operator"] } },
                    "trigger": { "type": "platform-classification", "field": "spec.pin" }
                },
                "status": status,
            })
        };
        json!({
            "apiVersion": "admission.k8s.io/v1",
            "kind": "AdmissionReview",
            "request": {
                "uid": "deadbeef",
                "kind": { "group": "apprafter.io", "version": "v1alpha1", "kind": "MigrationPlan" },
                "subResource": "status",
                "operation": "UPDATE",
                "object": plan(new_phase, &new_extra_status),
                "oldObject": plan(old_phase, &json!({})),
                "userInfo": { "username": username, "groups": groups },
            }
        })
    }

    #[tokio::test]
    async fn allows_external_migrationplan_approval() {
        // The legit approve flow: an external subject flips ONLY phase
        // pending-approval→approved. MUST still pass.
        let parsed = post_review(migrationplan_status_update(
            "alice",
            &["system:authenticated"],
            "pending-approval",
            "approved",
            json!({}),
        ))
        .await;
        assert_eq!(
            parsed["response"]["allowed"],
            json!(true),
            "external phase→approved must still pass — the whole approve flow depends on it"
        );
    }

    #[tokio::test]
    async fn rejects_external_migrationplan_executed_steps_write() {
        let parsed = post_review(migrationplan_status_update(
            "alice",
            &["system:authenticated"],
            "pending-approval",
            "approved",
            json!({ "executedSteps": [{ "step": 1, "startedAt": "2026-08-07T00:00:00Z", "outcome": "ok" }] }),
        ))
        .await;
        assert_eq!(parsed["response"]["allowed"], json!(false));
        let msg = parsed["response"]["status"]["message"].as_str().unwrap();
        assert!(
            msg.contains("executedSteps"),
            "expected the offending field named, got {msg:?}"
        );
    }

    #[tokio::test]
    async fn rejects_external_migrationplan_phase_skip() {
        // pending-approval → completed (self-execute) is not the approval
        // signal → rejected.
        let parsed = post_review(migrationplan_status_update(
            "alice",
            &["system:authenticated"],
            "pending-approval",
            "completed",
            json!({}),
        ))
        .await;
        assert_eq!(parsed["response"]["allowed"], json!(false));
    }

    #[tokio::test]
    async fn allows_operator_migrationplan_status_write() {
        // The controller writes phase + executedSteps together — MUST pass.
        let parsed = post_review(migrationplan_status_update(
            OPERATOR_SA,
            &["system:serviceaccounts"],
            "approved",
            "executing",
            json!({ "executedSteps": [{ "step": 1, "startedAt": "2026-08-07T00:00:00Z", "outcome": "ok" }] }),
        ))
        .await;
        assert_eq!(
            parsed["response"]["allowed"],
            json!(true),
            "the operator's own MigrationPlan.status write must pass"
        );
    }

    #[tokio::test]
    async fn allows_application_main_resource_write_regardless_of_manager() {
        // A write to the MAIN Application resource (no subResource) is NOT
        // status-gated — a valid spec from any writer passes as before.
        let body = admission_review_for_kind(
            "Application",
            json!({ "spec": { "base": { "image": "ghcr.io/acme/web:1.0" } } }),
        );
        let parsed = post_review(body).await;
        assert_eq!(parsed["response"]["allowed"], json!(true));
    }

    // ── 2.16b S7.2: Application.spec.environment immutable on UPDATE ──────

    /// AdmissionReview for an Application UPDATE carrying both `object` (new)
    /// and `oldObject` (prior). `old_env`/`new_env` set each side's
    /// `spec.environment` (omitted when `None`). Both specs carry a valid
    /// `base.image` so the spec validator itself passes — the only variable
    /// under test is the environment transition.
    fn application_update(
        old_env: Option<&str>,
        new_env: Option<&str>,
        new_extra: serde_json::Value,
    ) -> serde_json::Value {
        let mut old_spec = json!({ "base": { "image": "ghcr.io/acme/web:1.0" }, "environments": { "dev": {}, "prod": {} } });
        if let Some(e) = old_env {
            old_spec["environment"] = json!(e);
        }
        let mut new_spec = json!({ "base": { "image": "ghcr.io/acme/web:1.0" }, "environments": { "dev": {}, "prod": {} } });
        if let Some(e) = new_env {
            new_spec["environment"] = json!(e);
        }
        // Merge any extra new-spec fields (a legit spec edit) over new_spec.
        if let Some(extra) = new_extra.as_object() {
            for (k, v) in extra {
                new_spec[k] = v.clone();
            }
        }
        json!({
            "apiVersion": "admission.k8s.io/v1",
            "kind": "AdmissionReview",
            "request": {
                "uid": "deadbeef",
                "kind": { "group": "apprafter.io", "version": "v1alpha1", "kind": "Application" },
                "operation": "UPDATE",
                "object": { "metadata": { "name": "web", "namespace": "demo" }, "spec": new_spec },
                "oldObject": { "metadata": { "name": "web", "namespace": "demo" }, "spec": old_spec },
            }
        })
    }

    #[tokio::test]
    async fn rejects_application_environment_change_on_update() {
        let parsed = post_review(application_update(Some("dev"), Some("prod"), json!({}))).await;
        assert_eq!(parsed["response"]["allowed"], json!(false));
        let msg = parsed["response"]["status"]["message"].as_str().unwrap();
        assert!(
            msg.contains("spec.environment is immutable"),
            "expected the immutability message, got {msg:?}"
        );
        assert!(
            msg.contains("dev") && msg.contains("prod"),
            "expected both the old and new environment in the message, got {msg:?}"
        );
    }

    #[tokio::test]
    async fn rejects_clearing_a_set_environment_on_update() {
        let parsed = post_review(application_update(Some("dev"), None, json!({}))).await;
        assert_eq!(
            parsed["response"]["allowed"],
            json!(false),
            "clearing a concretely-set environment still swaps the effective spec back to base-only — a rejected change"
        );
        let msg = parsed["response"]["status"]["message"].as_str().unwrap();
        assert!(msg.contains("spec.environment is immutable"));
    }

    #[tokio::test]
    async fn allows_application_update_with_same_environment() {
        let parsed = post_review(application_update(Some("dev"), Some("dev"), json!({}))).await;
        assert_eq!(
            parsed["response"]["allowed"],
            json!(true),
            "an UPDATE keeping the same environment must pass"
        );
    }

    #[tokio::test]
    async fn allows_application_update_setting_environment_first_time() {
        // An existing default-env CR (old environment unset) may set its
        // environment for the first time — old is None → allowed.
        let parsed = post_review(application_update(None, Some("dev"), json!({}))).await;
        assert_eq!(
            parsed["response"]["allowed"],
            json!(true),
            "first-set of environment on a CR that had none must pass"
        );
    }

    #[tokio::test]
    async fn allows_application_update_that_does_not_touch_environment() {
        // A legit spec edit (bump the image) on a CR with a fixed environment,
        // keeping the environment identical, must pass.
        let parsed = post_review(application_update(
            Some("prod"),
            Some("prod"),
            json!({ "base": { "image": "ghcr.io/acme/web:2.0" } }),
        ))
        .await;
        assert_eq!(
            parsed["response"]["allowed"],
            json!(true),
            "a spec edit that keeps the environment must pass"
        );
    }

    #[tokio::test]
    async fn allows_application_create_with_any_environment() {
        // A CREATE has no oldObject — each `<name>-<env>` CR is created once
        // with its environment, which must always be allowed. (No `operation`
        // UPDATE, and no oldObject → the immutability block does not fire.)
        let body = admission_review_for_kind(
            "Application",
            json!({
                "spec": {
                    "base": { "image": "ghcr.io/acme/web:1.0" },
                    "environments": { "prod": {} },
                    "environment": "prod"
                }
            }),
        );
        let parsed = post_review(body).await;
        assert_eq!(
            parsed["response"]["allowed"],
            json!(true),
            "a CREATE carrying an environment must pass (per-env CRs are created once)"
        );
    }

    #[tokio::test]
    async fn rejects_cross_spelled_self_consume_duplicate_via_admission_review() {
        let body = admission_review_for_kind(
            "Application",
            json!({
                "metadata": { "name": "atm-worker", "namespace": "atm" },
                "spec": {
                    "base": {
                        "image": "ghcr.io/acme/worker:1.0",
                        "needs": {
                            "jetstream": {
                                "streams": [
                                    { "name": "orders", "subjects": ["orders.>"], "maxBytes": "16Mi" }
                                ],
                                "consume": [
                                    { "stream": "orders", "durable": "reader" },
                                    { "from": "atm-worker", "stream": "orders", "durable": "reader" }
                                ]
                            }
                        }
                    }
                }
            }),
        );
        let parsed = post_review(body).await;
        assert_eq!(parsed["response"]["allowed"], json!(false));
        let msg = parsed["response"]["status"]["message"].as_str().unwrap();
        assert!(
            msg.contains("omitting `from` targets this application"),
            "unexpected rejection message: {msg:?}"
        );
    }

    // ── round-7 review (H4): metadata.name must be a label when
    // needs.jetstream is present — wired here, not in
    // validate_application_spec, since only this call site holds both
    // object.metadata and object.spec together (see
    // validate_application_name_for_jetstream's own doc). ────────────────

    #[tokio::test]
    async fn rejects_a_dotted_application_name_when_jetstream_is_present() {
        let body = admission_review_for_kind(
            "Application",
            json!({
                "metadata": { "name": "my.app", "namespace": "demo" },
                "spec": {
                    "base": {
                        "image": "ghcr.io/acme/web:1.0",
                        "needs": { "jetstream": { "streams": [
                            { "name": "orders", "subjects": ["orders.>"], "maxBytes": "1Gi" }
                        ] } }
                    }
                }
            }),
        );
        let parsed = post_review(body).await;
        assert_eq!(parsed["response"]["allowed"], json!(false));
        let msg = parsed["response"]["status"]["message"].as_str().unwrap();
        assert!(
            msg.contains("metadata.name") && msg.contains("DNS-1123 label"),
            "expected a metadata.name/DNS-1123-label rejection, got {msg:?}"
        );
    }

    #[tokio::test]
    async fn allows_a_labelled_application_name_when_jetstream_is_present() {
        let body = admission_review_for_kind(
            "Application",
            json!({
                "metadata": { "name": "my-app", "namespace": "demo" },
                "spec": {
                    "base": {
                        "image": "ghcr.io/acme/web:1.0",
                        "needs": { "jetstream": { "streams": [
                            { "name": "orders", "subjects": ["orders.>"], "maxBytes": "1Gi" }
                        ] } }
                    }
                }
            }),
        );
        let parsed = post_review(body).await;
        assert_eq!(
            parsed["response"]["allowed"],
            json!(true),
            "a DNS-1123-label name must pass: {parsed:?}"
        );
    }

    #[tokio::test]
    async fn allows_unrecognised_kind() {
        let router = build_router();
        let body = admission_review_for_kind("SomethingElse", json!({}));
        let response = router
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/validate")
                    .header("content-type", "application/json")
                    .body(Body::from(body.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        let parsed: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(parsed["response"]["allowed"], json!(true));
    }

    // ── ResourceClaim identity-gate end-to-end tests ──────────────────────

    fn valid_claim_object() -> serde_json::Value {
        json!({
            "metadata": { "name": "demo-web-pg", "namespace": "demo" },
            "spec": { "type": "pg", "selector": { "tier": "integrated" } }
        })
    }

    #[tokio::test]
    async fn allows_resourceclaim_create_from_operator_sa() {
        let router = build_router();
        let body = admission_review_with_user(
            "ResourceClaim",
            valid_claim_object(),
            "system:serviceaccount:apprafter-system:apprafter-operator",
            &["system:serviceaccounts"],
            "CREATE",
        );

        let response = router
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/validate")
                    .header("content-type", "application/json")
                    .body(Body::from(body.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::OK);
        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        let parsed: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(parsed["response"]["allowed"], json!(true));
    }

    #[tokio::test]
    async fn rejects_resourceclaim_create_from_user() {
        let router = build_router();
        let body = admission_review_with_user(
            "ResourceClaim",
            valid_claim_object(),
            "alice",
            &["system:authenticated"],
            "CREATE",
        );

        let response = router
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/validate")
                    .header("content-type", "application/json")
                    .body(Body::from(body.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::OK);
        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        let parsed: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(parsed["response"]["allowed"], json!(false));
        let msg = parsed["response"]["status"]["message"].as_str().unwrap();
        assert!(
            msg.starts_with("ResourceClaim is invalid: "),
            "expected prefix 'ResourceClaim is invalid: ', got {msg:?}"
        );
        assert!(
            msg.contains("apprafter-operator"),
            "expected 'apprafter-operator' in message, got {msg:?}"
        );
    }

    #[tokio::test]
    async fn allows_resourceclaim_update_from_user() {
        let router = build_router();
        let body = admission_review_with_user(
            "ResourceClaim",
            valid_claim_object(),
            "alice",
            &["system:authenticated"],
            "UPDATE",
        );

        let response = router
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/validate")
                    .header("content-type", "application/json")
                    .body(Body::from(body.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::OK);
        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        let parsed: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(
            parsed["response"]["allowed"],
            json!(true),
            "UPDATE should not be identity-gated"
        );
    }

    #[tokio::test]
    async fn rejects_resourceclaim_create_from_operator_with_bad_type() {
        let router = build_router();
        let bad_claim = json!({
            "metadata": { "name": "demo-web-kafka", "namespace": "demo" },
            "spec": { "type": "kafka", "selector": { "tier": "integrated" } }
        });
        let body = admission_review_with_user(
            "ResourceClaim",
            bad_claim,
            "system:serviceaccount:apprafter-system:apprafter-operator",
            &["system:serviceaccounts"],
            "CREATE",
        );

        let response = router
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/validate")
                    .header("content-type", "application/json")
                    .body(Body::from(body.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::OK);
        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        let parsed: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(parsed["response"]["allowed"], json!(false));
        let msg = parsed["response"]["status"]["message"].as_str().unwrap();
        assert!(
            msg.starts_with("ResourceClaim is invalid: "),
            "expected prefix 'ResourceClaim is invalid: ', got {msg:?}"
        );
        assert!(
            msg.contains("spec.type"),
            "expected 'spec.type' in message, got {msg:?}"
        );
    }

    #[tokio::test]
    async fn rejects_application_approve_migration_annotation_from_sync_controller() {
        let router = build_router();
        let app = json!({
            "metadata": {
                "name": "web",
                "namespace": "demo",
                "annotations": {
                    operator_core::ANN_APPROVE_MIGRATION: "web-plan-1"
                }
            },
            "spec": { "base": { "image": "nginx:1.25" } }
        });
        let body = admission_review_with_user(
            "Application",
            app,
            "system:serviceaccount:argocd:argocd-application-controller",
            &["system:serviceaccounts"],
            "CREATE",
        );

        let response = router
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/validate")
                    .header("content-type", "application/json")
                    .body(Body::from(body.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        let parsed: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(parsed["response"]["allowed"], json!(false));
        assert_eq!(parsed["response"]["status"]["code"], json!(403));
    }

    #[tokio::test]
    async fn allows_application_approve_migration_annotation_from_argocd_server() {
        let router = build_router();
        let app = json!({
            "metadata": {
                "name": "web",
                "namespace": "demo",
                "annotations": {
                    operator_core::ANN_APPROVE_MIGRATION: "web-plan-1"
                }
            },
            "spec": { "base": { "image": "nginx:1.25" } }
        });
        let body = admission_review_with_user(
            "Application",
            app,
            crate::validator::DEFAULT_ARGOCD_SERVER_SA,
            &["system:serviceaccounts"],
            "CREATE",
        );

        let response = router
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/validate")
                    .header("content-type", "application/json")
                    .body(Body::from(body.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        let parsed: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(parsed["response"]["allowed"], json!(true));
    }
}
