// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! Focused unit tests for platform-scope MigrationPlan rejection prepare (D.7, WI-1182).

use serde_json::{json, Value};

use super::{prepare_migration_rejection, NoMigrationRejection, RejectPrepared, SCOPE_PLATFORM};
use crate::cancel::CancellationToken;
use crate::error::CoreError;
use crate::kube::{kube_error_kind, FakeKube, FakeReply, KubeErrorKind, KubeGet, KubeScope};
use crate::migration::PHASE_PENDING_APPROVAL;
use crate::target_ref::TargetRef;

fn plan_get(namespace: &'static str, name: &'static str) -> KubeGet<'static> {
    KubeGet {
        resource: "migrationplan",
        name: Some(name),
        scope: KubeScope::Namespace(namespace),
    }
}

fn target_ref(name: &str) -> TargetRef {
    let dir = tempfile::tempdir().unwrap();
    let ctx = crate::context::Context::for_desktop(dir.path().to_path_buf(), "http://127.0.0.1:1");
    let t = cli_core::target::Target {
        name: name.into(),
        config: cli_core::target::TargetConfig {
            provider: "hetzner-cloud".into(),
            ..Default::default()
        },
        credentials: cli_core::TargetCredentials::default(),
    };
    cli_core::save_target(&ctx.store(), &t).unwrap();
    TargetRef::named(&ctx, name).unwrap()
}

fn plan(
    namespace: &str,
    name: &str,
    uid: Option<&str>,
    rv: Option<&str>,
    scope_type: Option<&str>,
    phase: Option<Value>,
) -> Value {
    let mut obj = json!({
        "apiVersion": "apprafter.io/v1alpha1",
        "kind": "MigrationPlan",
        "metadata": {
            "name": name,
            "namespace": namespace,
            "creationTimestamp": "2026-10-16T09:00:00Z"
        },
        "spec": {
            "scope": {},
            "risks": { "classification": "requires-restart" },
            "trigger": {
                "type": "platform-upgrade",
                "field": "spec.version",
                "from": "0.2.1",
                "to": "0.2.2",
                "approvedSpecHash": "sha256:plat123"
            }
        }
    });
    if let Some(uid) = uid {
        obj["metadata"]["uid"] = json!(uid);
    }
    if let Some(rv) = rv {
        obj["metadata"]["resourceVersion"] = json!(rv);
    }
    if let Some(scope) = scope_type {
        obj["spec"]["scope"]["type"] = json!(scope);
        if scope == SCOPE_PLATFORM {
            obj["spec"]["scope"]["platform"] = json!({ "components": ["cilium", "cert-manager"] });
        }
    }
    if let Some(phase) = phase {
        obj["status"]["phase"] = phase;
    }
    obj
}

fn out(value: &Value) -> FakeReply {
    FakeReply::Out(serde_json::to_string(value).unwrap())
}

#[test]
fn pending_platform_plan_prepares_whole_detail_and_bindings() {
    let target = target_ref("prod-eu");
    let get = plan_get("apprafter-system", "platform-bump");
    let reads = FakeKube::new().on_get(
        &get,
        out(&plan(
            "apprafter-system",
            "platform-bump",
            Some("uid-plat-1"),
            Some("420"),
            Some(SCOPE_PLATFORM),
            Some(json!(PHASE_PENDING_APPROVAL)),
        )),
    );
    match prepare_migration_rejection(
        &reads,
        &target,
        "apprafter-system",
        "platform-bump",
        &CancellationToken::new(),
    )
    .expect("prepare failed")
    {
        RejectPrepared::Ready { detail, plan } => {
            assert_eq!(detail.namespace.as_deref(), Some("apprafter-system"));
            assert_eq!(detail.name.as_deref(), Some("platform-bump"));
            assert_eq!(detail.scope.scope_type.as_deref(), Some("platform"));
            assert_eq!(
                detail.scope.components,
                vec!["cilium".to_string(), "cert-manager".to_string()]
            );
            assert_eq!(
                plan.title,
                "Reject migration plan 'platform-bump' in 'apprafter-system'"
            );
            assert_eq!(plan.payload.identity.uid, "uid-plat-1");
            assert_eq!(plan.payload.identity.resource_version, "420");
            assert_eq!(reads.calls(), [get.args()]);
        }
        other => panic!("expected Ready, got {other:?}"),
    }
}

#[test]
fn non_platform_scopes_even_in_apprafter_system_refuse_unsupported_scope() {
    let target = target_ref("prod-eu");
    for scope in [
        Some("application"),
        Some("sourcecredential"),
        Some("unknown-scope"),
        None,
        Some(""),
    ] {
        let get = plan_get("apprafter-system", "app-in-system");
        let reads = FakeKube::new().on_get(
            &get,
            out(&plan(
                "apprafter-system",
                "app-in-system",
                Some("uid-1"),
                Some("99"),
                scope,
                Some(json!(PHASE_PENDING_APPROVAL)),
            )),
        );
        let prepared = prepare_migration_rejection(
            &reads,
            &target,
            "apprafter-system",
            "app-in-system",
            &CancellationToken::new(),
        )
        .expect("prepare failed");
        let expected_scope = scope.filter(|s| !s.is_empty()).map(str::to_string);
        assert_eq!(
            prepared,
            RejectPrepared::Refused {
                why: NoMigrationRejection::UnsupportedScope {
                    namespace: "apprafter-system".into(),
                    name: "app-in-system".into(),
                    observed_scope: expected_scope,
                }
            },
            "scope={scope:?}"
        );
    }
}

#[test]
fn app_scope_with_absent_phase_still_reports_unsupported_scope_while_platform_prepares_ready() {
    let target = target_ref("prod-eu");
    let get_app = plan_get("apprafter-system", "app-no-status");
    let reads_app = FakeKube::new().on_get(
        &get_app,
        out(&plan(
            "apprafter-system",
            "app-no-status",
            Some("uid-1"),
            Some("10"),
            Some("application"),
            None,
        )),
    );
    assert_eq!(
        prepare_migration_rejection(
            &reads_app,
            &target,
            "apprafter-system",
            "app-no-status",
            &CancellationToken::new(),
        )
        .unwrap(),
        RejectPrepared::Refused {
            why: NoMigrationRejection::UnsupportedScope {
                namespace: "apprafter-system".into(),
                name: "app-no-status".into(),
                observed_scope: Some("application".into()),
            }
        }
    );

    let get_plat = plan_get("apprafter-system", "plat-no-status");
    let reads_plat = FakeKube::new().on_get(
        &get_plat,
        out(&plan(
            "apprafter-system",
            "plat-no-status",
            Some("uid-2"),
            Some("11"),
            Some("platform"),
            None,
        )),
    );
    match prepare_migration_rejection(
        &reads_plat,
        &target,
        "apprafter-system",
        "plat-no-status",
        &CancellationToken::new(),
    )
    .unwrap()
    {
        RejectPrepared::Ready { detail, plan } => {
            assert_eq!(detail.phase, None);
            assert_eq!(plan.payload.namespace, "apprafter-system");
            assert_eq!(plan.payload.name, "plat-no-status");
            assert_eq!(plan.payload.identity.uid, "uid-2");
        }
        other => panic!("expected ready for platform plan with absent phase, got {other:?}"),
    }
}

#[test]
fn decided_missing_unholdable_and_forbidden_reads_fail_closed() {
    let target = target_ref("prod-eu");

    for decided in ["approved", "rejected", "completed"] {
        let get = plan_get("apprafter-system", "plat-1");
        let reads = FakeKube::new().on_get(
            &get,
            out(&plan(
                "apprafter-system",
                "plat-1",
                Some("uid-1"),
                Some("2"),
                Some("platform"),
                Some(json!(decided)),
            )),
        );
        assert_eq!(
            prepare_migration_rejection(
                &reads,
                &target,
                "apprafter-system",
                "plat-1",
                &CancellationToken::new(),
            )
            .unwrap(),
            RejectPrepared::Refused {
                why: NoMigrationRejection::NotPending {
                    namespace: "apprafter-system".into(),
                    name: "plat-1".into(),
                    observed: Some(decided.into()),
                }
            }
        );
    }

    let get = plan_get("apprafter-system", "plat-1");
    let reads_missing = FakeKube::new().on_get(
        &get,
        FakeReply::Fail {
            exit: 1,
            stderr:
                "Error from server (NotFound): migrationplans.apprafter.io \"plat-1\" not found"
                    .into(),
        },
    );
    assert_eq!(
        prepare_migration_rejection(
            &reads_missing,
            &target,
            "apprafter-system",
            "plat-1",
            &CancellationToken::new(),
        )
        .unwrap(),
        RejectPrepared::Refused {
            why: NoMigrationRejection::Missing {
                namespace: "apprafter-system".into(),
                name: "plat-1".into(),
            }
        }
    );

    let reads_bad_addr = FakeKube::new();
    assert_eq!(
        prepare_migration_rejection(
            &reads_bad_addr,
            &target,
            "../bad",
            "plat-1",
            &CancellationToken::new(),
        )
        .unwrap(),
        RejectPrepared::Refused {
            why: NoMigrationRejection::Missing {
                namespace: "../bad".into(),
                name: "plat-1".into(),
            }
        }
    );
    assert!(reads_bad_addr.calls().is_empty());

    let reads_unholdable = FakeKube::new().on_get(
        &get,
        out(&plan(
            "apprafter-system",
            "plat-1",
            None,
            Some("4"),
            Some("platform"),
            Some(json!(PHASE_PENDING_APPROVAL)),
        )),
    );
    assert_eq!(
        prepare_migration_rejection(
            &reads_unholdable,
            &target,
            "apprafter-system",
            "plat-1",
            &CancellationToken::new(),
        )
        .unwrap(),
        RejectPrepared::Refused {
            why: NoMigrationRejection::UnholdableIdentity {
                namespace: "apprafter-system".into(),
                name: "plat-1".into(),
            }
        }
    );

    let reads_403 = FakeKube::new().on_get(
        &get,
        FakeReply::Fail {
            exit: 1,
            stderr: "Error from server (Forbidden): nope".into(),
        },
    );
    let err = prepare_migration_rejection(
        &reads_403,
        &target,
        "apprafter-system",
        "plat-1",
        &CancellationToken::new(),
    )
    .expect_err("403 must propagate as classified read error");
    assert_eq!(kube_error_kind(&err), Some(KubeErrorKind::Forbidden));
    assert!(!matches!(err, CoreError::Cancelled));
}
