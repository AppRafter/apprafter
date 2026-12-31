// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! Zero-downtime per-claim credential rotation (Phase 2.16a, WI-223).
//!
//! State machine per `ResourceClaim`:
//! `Idle -> Preparing -> Rolling -> Completing -> Idle`.
//!
//! - Uses dedicated SSA field manager [`CREDENTIALS_FIELD_MANAGER`] for
//!   `status.credentials` so `FIELD_MANAGER` status writes never prune it.
//! - Pre-2.16a claims (no `status.credentials` yet) are seeded with
//!   `generation: 0`, `phase: "Idle"`, `lastRotatedAt` from
//!   `connectionSecret.metadata.creationTimestamp` (fallback: claim creation
//!   timestamp or `now`), and `nextRotationAt = max(lastRotatedAt + interval,
//!   now + 24h)`, so existing clusters neither storm-rotate immediately on
//!   upgrade nor wait a full interval past due.
//! - At most one automatic rotation runs cluster-wide at a time. A manual
//!   trigger (`apprafter.io/rotate-credentials` differing from
//!   `status.credentials.lastManualToken`) bypasses both the interval check and
//!   the automatic concurrency cap.
//! - Backends rotate without downtime:
//!   - **CNPG Postgres (owned):** twin login slots (`<role>_a` / `<role>_b`)
//!     with `inRoles: [<owner>]`, `inherit: true`, and
//!     `ALTER ROLE CURRENT_USER SET role = '<owner>'`.
//!   - **CNPG Postgres (`SharedDatabase`):** twin consumer login slots created
//!     by `apprafter_admin`.
//!   - **Dragonfly (owned & shared):** dual-password `ACL SETUSER resetpass
//!     >new >old` during `Preparing`/`Rolling` (companion `<conn>-rot` Secret
//!     keeps `acl_reconcile` in sync across restarts).
//!   - **JetStream:** twin NATS usernames in `nats-accounts` (`accounts.conf`)
//!     with `SIGHUP` reload during `Preparing`/`Rolling`.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use base64::Engine as _;
use jiff::Timestamp;
use kube::api::{Api, DeleteParams, DynamicObject, Patch, PatchParams};
use kube::ResourceExt;
use serde_json::{json, Value};
use tracing::{debug, info, warn};

use operator_core::{
    default_credential_rotation_interval_secs, parse_rotation_duration_secs,
    ClaimCredentialsStatus, PlatformStack, ResourceClaim, ServiceProvider, SharedDatabase,
    ANN_CLAIM_CREDENTIALS_HASH, ANN_ROTATE_CREDENTIALS,
};

use crate::cnpg;
use crate::dragonfly::{self, SharedAccess};
use crate::nats;
use crate::reconcile::{
    apply_params, cluster_ar, decoded_secret_key, find_provider, generate_password,
    reconcile_accounts_secret, remove_managed_role_entry, secret_ar, upsert_managed_role_entry,
    Backend, DEFAULT_CNPG_CLUSTER, DEFAULT_CNPG_NAMESPACE, DEFAULT_NATS_SYSTEM_NAMESPACE,
    NATS_CLIENT_PORT, NATS_STATEFULSET_NAME,
};
use crate::shared_database::consumer_role;
use crate::shared_pg::{self, Access};
use crate::{Context, ReconcileError};

/// Dedicated SSA field manager for `ResourceClaim.status.credentials`.
pub const CREDENTIALS_FIELD_MANAGER: &str = "resourceclaim-provisioner-credentials";

/// Companion Secret suffix storing outgoing credentials during `Preparing`/`Rolling`.
pub const ROTATION_SECRET_SUFFIX: &str = "-rot";

const PLATFORMSTACK_NAMESPACE: &str = "apprafter-system";
const PLATFORMSTACK_NAME: &str = "default";

const PHASE_IDLE: &str = "Idle";
const PHASE_PREPARING: &str = "Preparing";
const PHASE_ROLLING: &str = "Rolling";
const PHASE_COMPLETING: &str = "Completing";

const DEPLOYMENT_ROLLOUT_REQUEUE: Duration = Duration::from_secs(10);
const COMPLETING_REQUEUE: Duration = Duration::from_secs(5);
const SEED_GRACE_FLOOR_SECS: i64 = 86_400;

/// Compute the Dragonfly ACL channel-prefix override and access level for a
/// claim. Shared Redis claims scope pub/sub channels to `shd_<ns>_<shared>` and
/// honor `spec.access` (unknown values fail closed to `ReadOnly`); owned claims
/// keep their per-user prefix and `ReadWrite`.
pub(crate) fn dragonfly_acl_scope(
    ns: &str,
    claim: &ResourceClaim,
) -> (Option<String>, SharedAccess) {
    match claim.spec.shared_ref.as_deref() {
        Some(shared_name) => {
            let prefix = crate::shared_database::shd_database_name(ns, shared_name);
            let access = match claim.spec.access.as_deref() {
                Some("rw") | None => SharedAccess::ReadWrite,
                Some(_) => SharedAccess::ReadOnly,
            };
            (Some(prefix), access)
        }
        None => (None, SharedAccess::ReadWrite),
    }
}

/// Companion Secret name holding outgoing rotation material during overlap.
pub fn rotation_secret_name(conn_secret_name: &str) -> String {
    format!("{conn_secret_name}{ROTATION_SECRET_SUFFIX}")
}

/// Alternate slot label (`"a"` -> `"b"`, anything else -> `"a"`).
pub fn next_slot(active: Option<&str>) -> &'static str {
    if active == Some("a") {
        "b"
    } else {
        "a"
    }
}

/// Effective cluster-wide + per-claim credential rotation policy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EffectiveRotationPolicy {
    pub enabled: bool,
    pub interval_secs: i64,
}

/// Compute the effective rotation policy from optional `PlatformStack` and
/// per-claim overrides.
pub fn resolve_policy(
    platform: Option<&PlatformStack>,
    claim: &ResourceClaim,
) -> EffectiveRotationPolicy {
    let tier = platform.map(|p| p.spec.values.tier as u32).unwrap_or(1);
    let global_enabled = platform
        .and_then(|p| p.spec.credential_rotation.as_ref())
        .and_then(|c| c.enabled)
        .unwrap_or(true);
    let global_interval = platform
        .and_then(|p| p.spec.credential_rotation.as_ref())
        .and_then(|c| c.interval.as_deref())
        .and_then(|raw| parse_rotation_duration_secs(raw).ok())
        .unwrap_or_else(|| default_credential_rotation_interval_secs(tier));

    let enabled = claim
        .spec
        .rotation
        .as_ref()
        .and_then(|r| r.enabled)
        .unwrap_or(global_enabled);
    let interval_secs = claim
        .spec
        .rotation
        .as_ref()
        .and_then(|r| r.interval.as_deref())
        .and_then(|raw| parse_rotation_duration_secs(raw).ok())
        .unwrap_or(global_interval);

    EffectiveRotationPolicy {
        enabled,
        interval_secs,
    }
}

/// Return true when an annotation carries a new manual rotation token.
pub fn manual_rotation_token(
    claim: &ResourceClaim,
    creds: &ClaimCredentialsStatus,
) -> Option<String> {
    let tok = claim
        .metadata
        .annotations
        .as_ref()?
        .get(ANN_ROTATE_CREDENTIALS)?
        .trim();
    if tok.is_empty() {
        return None;
    }
    if creds.last_manual_token.as_deref() == Some(tok) {
        return None;
    }
    Some(tok.to_string())
}

/// Check whether a `Deployment` object has completed rolling the exact
/// expected rotated-credentials hash.
pub fn deployment_rollout_complete(dep: &Value, expected_hash: Option<&str>) -> bool {
    let replicas = dep
        .pointer("/spec/replicas")
        .and_then(Value::as_i64)
        .unwrap_or(1);
    if replicas == 0 {
        return true;
    }
    let Some(expected) = expected_hash else {
        return false;
    };
    let actual_hash = dep
        .pointer("/spec/template/metadata/annotations")
        .and_then(|a| a.get(ANN_CLAIM_CREDENTIALS_HASH))
        .and_then(Value::as_str);
    if actual_hash != Some(expected) {
        return false;
    }
    let gen = dep
        .pointer("/metadata/generation")
        .and_then(Value::as_i64)
        .unwrap_or(0);
    let obs = dep
        .pointer("/status/observedGeneration")
        .and_then(Value::as_i64)
        .unwrap_or(0);
    let updated = dep
        .pointer("/status/updatedReplicas")
        .and_then(Value::as_i64)
        .unwrap_or(0);
    let ready = dep
        .pointer("/status/readyReplicas")
        .and_then(Value::as_i64)
        .unwrap_or(0);
    let unavail = dep
        .pointer("/status/unavailableReplicas")
        .and_then(Value::as_i64)
        .unwrap_or(0);
    obs >= gen && updated == replicas && ready == replicas && unavail == 0
}

fn is_in_flight(claim: &ResourceClaim) -> bool {
    claim
        .status
        .as_ref()
        .and_then(|s| s.credentials.as_ref())
        .and_then(|c| c.phase.as_deref())
        .is_some_and(|p| matches!(p, PHASE_PREPARING | PHASE_ROLLING | PHASE_COMPLETING))
}

fn add_secs(ts: Timestamp, secs: i64) -> Timestamp {
    ts.checked_add(jiff::SignedDuration::from_secs(secs))
        .unwrap_or(ts)
}

async fn patch_credentials_status(
    client: &kube::Client,
    ns: &str,
    name: &str,
    creds: &ClaimCredentialsStatus,
) -> Result<(), ReconcileError> {
    let api: Api<ResourceClaim> = Api::namespaced(client.clone(), ns);
    let body = json!({
        "apiVersion": "apprafter.io/v1alpha1",
        "kind": "ResourceClaim",
        "metadata": { "name": name, "namespace": ns },
        "status": {
            "credentials": creds,
        }
    });
    let pp = PatchParams::apply(CREDENTIALS_FIELD_MANAGER).force();
    api.patch_status(name, &pp, &Patch::Apply(&body)).await?;
    Ok(())
}

/// Drive zero-downtime credential rotation for a ready `ResourceClaim`.
/// Returns `Some(requeue)` when the claim is actively rotating and wants a
/// tighter requeue cadence than the default 60s ready gate.
pub async fn reconcile_rotation(
    ctx: &Arc<Context>,
    claim: &Arc<ResourceClaim>,
    ns: &str,
    name: &str,
) -> Result<Option<Duration>, ReconcileError> {
    let Some(provider_name) = claim.status.as_ref().and_then(|s| s.provider.clone()) else {
        return Ok(None);
    };
    let Some(conn_secret_name) = claim
        .status
        .as_ref()
        .and_then(|s| s.connection_secret_ref.clone())
    else {
        // Non-credential backends (disk / shared-disk) have no secret to rotate.
        return Ok(None);
    };
    let Some(provider) = find_provider(&ctx.client, &provider_name).await? else {
        return Ok(None);
    };
    let Some(backend) = Backend::from_spec_backend(&provider.spec.backend) else {
        return Ok(None);
    };
    if matches!(backend, Backend::Disk | Backend::SharedDisk) {
        return Ok(None);
    }
    let backend_label = provider.spec.backend.as_str();

    let platform = Api::<PlatformStack>::namespaced(ctx.client.clone(), PLATFORMSTACK_NAMESPACE)
        .get_opt(PLATFORMSTACK_NAME)
        .await
        .ok()
        .flatten();
    let policy = resolve_policy(platform.as_ref(), claim);
    let now = Timestamp::now();

    let conn_api: Api<DynamicObject> = Api::namespaced_with(ctx.client.clone(), ns, &secret_ar());

    // 1. Seed pre-2.16a claims from connectionSecret.creationTimestamp so
    //    upgrading existing clusters never triggers a rotation storm.
    let Some(mut creds) = claim.status.as_ref().and_then(|s| s.credentials.clone()) else {
        let seed_ts = match conn_api.get_opt(&conn_secret_name).await? {
            Some(sec) => sec
                .metadata
                .creation_timestamp
                .as_ref()
                .map(operator_core::k8s_time::from_time),
            None => None,
        }
        .or_else(|| {
            claim
                .metadata
                .creation_timestamp
                .as_ref()
                .map(operator_core::k8s_time::from_time)
        })
        .unwrap_or(now);

        let natural_next = add_secs(seed_ts, policy.interval_secs);
        let floor_next = add_secs(now, SEED_GRACE_FLOOR_SECS);
        let seeded = ClaimCredentialsStatus {
            active_slot: None,
            pending_slot: None,
            generation: Some(0),
            phase: Some(PHASE_IDLE.to_string()),
            last_rotated_at: Some(seed_ts.to_string()),
            next_rotation_at: Some(natural_next.max(floor_next).to_string()),
            last_manual_token: None,
        };
        patch_credentials_status(&ctx.client, ns, name, &seeded).await?;
        ctx.metrics
            .claim_credential_last_rotated_timestamp_seconds
            .with_label_values(&[backend_label, ns, name])
            .set(seed_ts.as_second() as f64);
        return Ok(None);
    };

    let phase = creds.phase.as_deref().unwrap_or(PHASE_IDLE).to_string();
    match phase.as_str() {
        PHASE_IDLE => {
            let manual_tok = manual_rotation_token(claim, &creds);
            let due_auto = policy.enabled
                && creds
                    .next_rotation_at
                    .as_deref()
                    .and_then(|s| s.parse::<Timestamp>().ok())
                    .is_some_and(|next| now >= next);

            if manual_tok.is_none() && !due_auto {
                return Ok(None);
            }

            if manual_tok.is_none() {
                // Cluster-wide cap: at most one automatic rotation in-flight.
                let all_claims = Api::<ResourceClaim>::all(ctx.client.clone())
                    .list(&Default::default())
                    .await?
                    .items;
                if all_claims.iter().any(|c| {
                    is_in_flight(c)
                        && !(c.namespace().as_deref() == Some(ns) && c.name_any() == name)
                }) {
                    debug!(%ns, %name, "deferring automatic credential rotation — another claim is in flight");
                    return Ok(None);
                }
            }

            let target_slot = next_slot(creds.active_slot.as_deref()).to_string();
            creds.phase = Some(PHASE_PREPARING.to_string());
            creds.pending_slot = Some(target_slot);
            if let Some(tok) = manual_tok {
                creds.last_manual_token = Some(tok);
            }
            patch_credentials_status(&ctx.client, ns, name, &creds).await?;
            info!(%ns, %name, backend = %backend_label, "starting zero-downtime credential rotation (Preparing)");
            Ok(Some(COMPLETING_REQUEUE))
        }
        PHASE_PREPARING => {
            let target_slot = creds
                .pending_slot
                .as_deref()
                .unwrap_or_else(|| next_slot(creds.active_slot.as_deref()))
                .to_string();
            let slot_char = target_slot.chars().next().unwrap_or('a');
            let prepared = match backend {
                Backend::Cloudnativepg if claim.spec.shared_ref.is_some() => {
                    prepare_shared_pg(
                        ctx,
                        claim,
                        ns,
                        name,
                        &provider,
                        &conn_secret_name,
                        slot_char,
                    )
                    .await?
                }
                Backend::Cloudnativepg => {
                    prepare_owned_pg(
                        ctx,
                        claim,
                        ns,
                        name,
                        &provider,
                        &conn_secret_name,
                        slot_char,
                    )
                    .await?
                }
                Backend::Dragonfly => {
                    prepare_dragonfly(ctx, claim, ns, name, &provider, &conn_secret_name).await?
                }
                Backend::Nats => {
                    prepare_nats(
                        ctx,
                        claim,
                        ns,
                        name,
                        &provider,
                        &conn_secret_name,
                        slot_char,
                    )
                    .await?
                }
                Backend::Disk | Backend::SharedDisk => true,
            };
            if !prepared {
                return Ok(Some(DEPLOYMENT_ROLLOUT_REQUEUE));
            }
            let next_gen = creds.generation.unwrap_or(0) + 1;
            creds.generation = Some(next_gen);
            creds.active_slot = Some(target_slot);
            creds.phase = Some(PHASE_ROLLING.to_string());
            patch_credentials_status(&ctx.client, ns, name, &creds).await?;
            info!(%ns, %name, backend = %backend_label, generation = next_gen, "new credential ready (Rolling)");
            Ok(Some(DEPLOYMENT_ROLLOUT_REQUEUE))
        }
        PHASE_ROLLING => {
            let app_name = claim
                .metadata
                .owner_references
                .as_deref()
                .and_then(|refs| refs.iter().find(|r| r.kind == "Application"))
                .map(|r| r.name.clone());
            let rollout_done = match app_name {
                None => true,
                Some(app) => {
                    let dep_api: Api<DynamicObject> = Api::namespaced_with(
                        ctx.client.clone(),
                        ns,
                        &kube::api::ApiResource::from_gvk(&kube::core::GroupVersionKind::gvk(
                            "apps",
                            "v1",
                            "Deployment",
                        )),
                    );
                    match dep_api.get_opt(&app).await? {
                        None => true,
                        Some(dep) => {
                            let val = serde_json::to_value(&dep)?;
                            let claims_api: Api<ResourceClaim> =
                                Api::namespaced(ctx.client.clone(), ns);
                            let mut app_claims: Vec<ResourceClaim> = claims_api
                                .list(&Default::default())
                                .await?
                                .items
                                .into_iter()
                                .filter(|c| {
                                    c.metadata.deletion_timestamp.is_none()
                                        && c.metadata.owner_references.as_deref().is_some_and(
                                            |refs| {
                                                refs.iter().any(|r| {
                                                    r.kind == "Application" && r.name == app
                                                })
                                            },
                                        )
                                })
                                .collect();
                            // Ensure the current claim's freshly written generation is
                            // reflected even if the list cache lags behind the status patch.
                            let mut fresh_claim = (**claim).clone();
                            fresh_claim
                                .status
                                .get_or_insert_with(Default::default)
                                .credentials = Some(creds.clone());
                            if let Some(pos) = app_claims.iter().position(|c| c.name_any() == name)
                            {
                                app_claims[pos] = fresh_claim;
                            } else {
                                app_claims.push(fresh_claim);
                            }
                            let expected_hash = operator_core::claim_credentials_hash(&app_claims);
                            deployment_rollout_complete(&val, expected_hash.as_deref())
                        }
                    }
                }
            };
            if !rollout_done {
                debug!(%ns, %name, "waiting for Application Deployment to roll rotated credentials");
                return Ok(Some(DEPLOYMENT_ROLLOUT_REQUEUE));
            }
            creds.phase = Some(PHASE_COMPLETING.to_string());
            patch_credentials_status(&ctx.client, ns, name, &creds).await?;
            info!(%ns, %name, backend = %backend_label, "workload rolled over (Completing)");
            Ok(Some(COMPLETING_REQUEUE))
        }
        PHASE_COMPLETING => {
            let outgoing_slot = match creds.active_slot.as_deref() {
                Some("a") => Some('b'),
                Some("b") => Some('a'),
                _ => None,
            };
            let is_from_legacy = creds.generation.unwrap_or(0) == 1;
            let done = match backend {
                Backend::Cloudnativepg if claim.spec.shared_ref.is_some() => {
                    complete_shared_pg(
                        ctx,
                        claim,
                        ns,
                        name,
                        &provider,
                        outgoing_slot,
                        is_from_legacy,
                    )
                    .await?
                }
                Backend::Cloudnativepg => {
                    complete_owned_pg(ctx, ns, name, &provider, outgoing_slot, is_from_legacy)
                        .await?
                }
                Backend::Dragonfly => {
                    complete_dragonfly(ctx, claim, ns, name, &provider, &conn_secret_name).await?
                }
                Backend::Nats => complete_nats(ctx, ns, &provider, &conn_secret_name).await?,
                Backend::Disk | Backend::SharedDisk => true,
            };
            if !done {
                return Ok(Some(DEPLOYMENT_ROLLOUT_REQUEUE));
            }
            creds.pending_slot = None;
            creds.phase = Some(PHASE_IDLE.to_string());
            creds.last_rotated_at = Some(now.to_string());
            creds.next_rotation_at = Some(add_secs(now, policy.interval_secs).to_string());
            patch_credentials_status(&ctx.client, ns, name, &creds).await?;
            ctx.metrics
                .claim_credential_last_rotated_timestamp_seconds
                .with_label_values(&[backend_label, ns, name])
                .set(now.as_second() as f64);
            ctx.metrics
                .claim_credential_rotations_total
                .with_label_values(&[backend_label, ns, "ok"])
                .inc();
            info!(%ns, %name, backend = %backend_label, "zero-downtime credential rotation complete");
            Ok(None)
        }
        other => {
            warn!(%ns, %name, phase = %other, "unknown credential rotation phase — resetting to Idle");
            creds.phase = Some(PHASE_IDLE.to_string());
            creds.pending_slot = None;
            patch_credentials_status(&ctx.client, ns, name, &creds).await?;
            Ok(None)
        }
    }
}

async fn apply_conn_secret_keys(
    ctx: &Arc<Context>,
    ns: &str,
    secret_name: &str,
    claim: &ResourceClaim,
    updates: BTreeMap<String, String>,
) -> Result<(), ReconcileError> {
    let api: Api<DynamicObject> = Api::namespaced_with(ctx.client.clone(), ns, &secret_ar());
    let existing_sec = api.get(secret_name).await?;
    let mut existing = existing_sec
        .data
        .get("data")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    for (k, v) in updates {
        let enc = base64::engine::general_purpose::STANDARD.encode(v.as_bytes());
        existing.insert(k, json!(enc));
    }
    let mut metadata = json!({
        "name": secret_name,
        "namespace": ns,
        "ownerReferences": [{
            "apiVersion": "apprafter.io/v1alpha1",
            "kind": "ResourceClaim",
            "name": claim.name_any(),
            "uid": claim.metadata.uid.clone().unwrap_or_default(),
            "controller": true,
            "blockOwnerDeletion": true,
        }],
    });
    if let Some(labels) = existing_sec
        .metadata
        .labels
        .as_ref()
        .filter(|l| !l.is_empty())
    {
        metadata["labels"] = json!(labels);
    }
    let body = json!({
        "apiVersion": "v1",
        "kind": "Secret",
        "metadata": metadata,
        "data": existing,
    });
    api.patch(secret_name, &apply_params(), &Patch::Apply(&body))
        .await?;
    Ok(())
}

async fn write_rotation_secret(
    ctx: &Arc<Context>,
    ns: &str,
    conn_secret_name: &str,
    claim: &ResourceClaim,
    entries: BTreeMap<String, String>,
) -> Result<(), ReconcileError> {
    let rot_name = rotation_secret_name(conn_secret_name);
    let api: Api<DynamicObject> = Api::namespaced_with(ctx.client.clone(), ns, &secret_ar());
    let body = json!({
        "apiVersion": "v1",
        "kind": "Secret",
        "type": "Opaque",
        "metadata": {
            "name": rot_name,
            "namespace": ns,
            "ownerReferences": [{
                "apiVersion": "apprafter.io/v1alpha1",
                "kind": "ResourceClaim",
                "name": claim.name_any(),
                "uid": claim.metadata.uid.clone().unwrap_or_default(),
                "controller": true,
                "blockOwnerDeletion": true,
            }],
        },
        "stringData": entries,
    });
    api.patch(&rot_name, &apply_params(), &Patch::Apply(&body))
        .await?;
    Ok(())
}

async fn delete_secret_404(ctx: &Arc<Context>, ns: &str, name: &str) -> Result<(), ReconcileError> {
    let api: Api<DynamicObject> = Api::namespaced_with(ctx.client.clone(), ns, &secret_ar());
    match api.delete(name, &DeleteParams::default()).await {
        Ok(_) => Ok(()),
        Err(kube::Error::Api(e)) if e.code == 404 => Ok(()),
        Err(e) => Err(e.into()),
    }
}

async fn prepare_owned_pg(
    ctx: &Arc<Context>,
    claim: &ResourceClaim,
    ns: &str,
    name: &str,
    provider: &ServiceProvider,
    conn_secret_name: &str,
    slot: char,
) -> Result<bool, ReconcileError> {
    let cfg = provider.spec.config.clone().unwrap_or_else(|| json!({}));
    let cluster = cfg
        .pointer("/cluster")
        .and_then(Value::as_str)
        .unwrap_or(DEFAULT_CNPG_CLUSTER);
    let cnpg_ns = cfg
        .pointer("/namespace")
        .and_then(Value::as_str)
        .unwrap_or(DEFAULT_CNPG_NAMESPACE);

    let owner_role = cnpg::pg_identifier(ns, name);
    let object_name = cnpg::k8s_name(ns, name);
    let slot_role = cnpg::rotation_slot_role(&owner_role, slot);
    let slot_secret = cnpg::rotation_slot_secret_name(&object_name, slot);

    let sec_api: Api<DynamicObject> =
        Api::namespaced_with(ctx.client.clone(), cnpg_ns, &secret_ar());
    let password = match sec_api.get_opt(&slot_secret).await? {
        Some(existing) => {
            decoded_secret_key(&existing, "password")?.unwrap_or_else(generate_password)
        }
        None => {
            let pw = generate_password();
            let body = cnpg::basic_auth_secret(&slot_secret, cnpg_ns, &slot_role, &pw);
            sec_api
                .patch(&slot_secret, &apply_params(), &Patch::Apply(&body))
                .await?;
            pw
        }
    };

    let entry = cnpg::managed_slot_role_entry(&slot_role, &owner_role, &slot_secret);
    upsert_managed_role_entry(ctx, cnpg_ns, cluster, entry).await?;

    // Check CNPG status before connecting as the new slot.
    let cluster_api: Api<DynamicObject> =
        Api::namespaced_with(ctx.client.clone(), cnpg_ns, &cluster_ar());
    let cluster_obj = cluster_api.get(cluster).await?;
    let reconciled = cluster_obj
        .data
        .pointer("/status/managedRolesStatus/byStatus/reconciled")
        .and_then(Value::as_array)
        .is_some_and(|arr| arr.iter().any(|v| v.as_str() == Some(slot_role.as_str())));
    if !reconciled {
        return Ok(false);
    }

    let dsn = cnpg::dsn(&slot_role, &password, &owner_role, cluster, cnpg_ns);
    let set_role_stmt = format!(
        "ALTER ROLE CURRENT_USER SET role = {};",
        shared_pg::quote_literal(&owner_role)
    );
    if let Err(err) = ctx.pg.execute_all(&dsn, &[set_role_stmt]).await {
        warn!(%ns, %name, %slot_role, %err, "waiting to apply SET ROLE on rotated Postgres slot");
        return Ok(false);
    }

    let mut updates = BTreeMap::new();
    updates.insert("user".into(), slot_role);
    updates.insert("pass".into(), password.clone());
    updates.insert("url".into(), dsn);
    apply_conn_secret_keys(ctx, ns, conn_secret_name, claim, updates).await?;
    Ok(true)
}

async fn complete_owned_pg(
    ctx: &Arc<Context>,
    ns: &str,
    name: &str,
    provider: &ServiceProvider,
    outgoing_slot: Option<char>,
    is_from_legacy: bool,
) -> Result<bool, ReconcileError> {
    let cfg = provider.spec.config.clone().unwrap_or_else(|| json!({}));
    let cluster = cfg
        .pointer("/cluster")
        .and_then(Value::as_str)
        .unwrap_or(DEFAULT_CNPG_CLUSTER);
    let cnpg_ns = cfg
        .pointer("/namespace")
        .and_then(Value::as_str)
        .unwrap_or(DEFAULT_CNPG_NAMESPACE);

    let owner_role = cnpg::pg_identifier(ns, name);
    let object_name = cnpg::k8s_name(ns, name);

    let cluster_api: Api<DynamicObject> =
        Api::namespaced_with(ctx.client.clone(), cnpg_ns, &cluster_ar());
    let cluster_obj = cluster_api.get(cluster).await?;
    let managed_roles = cluster_obj
        .data
        .pointer("/spec/managed/roles")
        .and_then(Value::as_array);
    let role_reconciled = |role: &str| {
        cluster_obj
            .data
            .pointer("/status/managedRolesStatus/byStatus/reconciled")
            .and_then(Value::as_array)
            .is_some_and(|arr| arr.iter().any(|v| v.as_str() == Some(role)))
    };
    // Measured on CNPG 1.31.0: on `login: false` without `passwordSecret`,
    // CNPG keeps `passwordStatus[role]` with `transactionID` and DROPS
    // `resourceVersion`. On `ensure: absent`, CNPG keeps the whole entry
    // even after dropping the role from Postgres.
    let password_secret_tracked = |role: &str| {
        cluster_obj
            .data
            .pointer("/status/managedRolesStatus/passwordStatus")
            .and_then(Value::as_object)
            .and_then(|map| map.get(role))
            .and_then(|entry| entry.get("resourceVersion"))
            .is_some()
    };

    if is_from_legacy {
        // Two-pass gate: only trust `byStatus.reconciled` once `spec.managed.roles`
        // ALREADY declares `login: false` without `passwordSecret`.
        let owner_spec_nologin = managed_roles
            .and_then(|roles| {
                roles
                    .iter()
                    .find(|r| r.get("name").and_then(Value::as_str) == Some(owner_role.as_str()))
            })
            .is_some_and(|entry| {
                entry.get("login").and_then(Value::as_bool) == Some(false)
                    && entry.get("passwordSecret").is_none()
            });
        if !owner_spec_nologin {
            let entry = cnpg::managed_owner_nologin_entry(&owner_role);
            upsert_managed_role_entry(ctx, cnpg_ns, cluster, entry).await?;
            return Ok(false);
        }
        if !role_reconciled(&owner_role) || password_secret_tracked(&owner_role) {
            if let Some(reason) = cluster_obj
                .data
                .pointer("/status/managedRolesStatus")
                .and_then(|st| crate::gc::role_cannot_reconcile_reason(st, &owner_role))
            {
                warn!(%ns, %name, %owner_role, %reason, "waiting for CNPG to reconcile legacy owner role as nologin");
            }
            return Ok(false);
        }
        delete_secret_404(ctx, cnpg_ns, &format!("{object_name}-pw")).await?;
        return Ok(true);
    }

    let Some(slot) = outgoing_slot else {
        return Ok(true);
    };
    let old_role = cnpg::rotation_slot_role(&owner_role, slot);
    let old_secret = cnpg::rotation_slot_secret_name(&object_name, slot);
    let old_entry = managed_roles.and_then(|roles| {
        roles
            .iter()
            .find(|r| r.get("name").and_then(Value::as_str) == Some(old_role.as_str()))
    });
    let Some(old_entry) = old_entry else {
        delete_secret_404(ctx, cnpg_ns, &old_secret).await?;
        return Ok(true);
    };
    // Two-pass gate: do not trust stale `byStatus.reconciled` on the same pass
    // that writes `ensure: absent`.
    if old_entry.get("ensure").and_then(Value::as_str) != Some("absent") {
        let absent = cnpg::managed_role_entry_absent(&old_role);
        upsert_managed_role_entry(ctx, cnpg_ns, cluster, absent).await?;
        return Ok(false);
    }
    if !role_reconciled(&old_role) {
        if let Some(reason) = cluster_obj
            .data
            .pointer("/status/managedRolesStatus")
            .and_then(|st| crate::gc::role_cannot_reconcile_reason(st, &old_role))
        {
            warn!(%ns, %name, %old_role, %reason, "waiting for CNPG to drop outgoing rotation slot role");
        }
        return Ok(false);
    }

    // Prune tombstone entry and delete outgoing secret.
    remove_managed_role_entry(ctx, cnpg_ns, cluster, &old_role).await?;
    delete_secret_404(ctx, cnpg_ns, &old_secret).await?;
    Ok(true)
}

async fn prepare_shared_pg(
    ctx: &Arc<Context>,
    claim: &ResourceClaim,
    ns: &str,
    name: &str,
    provider: &ServiceProvider,
    conn_secret_name: &str,
    slot: char,
) -> Result<bool, ReconcileError> {
    let Some(shared_name) = claim.spec.shared_ref.as_deref() else {
        return Ok(true);
    };
    let sd_api: Api<SharedDatabase> = Api::namespaced(ctx.client.clone(), ns);
    let Some(sd) = sd_api.get_opt(shared_name).await? else {
        return Ok(false);
    };
    let Some(database) = sd.status.as_ref().and_then(|s| s.database.clone()) else {
        return Ok(false);
    };
    let cfg = provider.spec.config.clone().unwrap_or_else(|| json!({}));
    let cluster = cfg
        .pointer("/cluster")
        .and_then(Value::as_str)
        .unwrap_or(DEFAULT_CNPG_CLUSTER);
    let cnpg_ns = cfg
        .pointer("/namespace")
        .and_then(Value::as_str)
        .unwrap_or(DEFAULT_CNPG_NAMESPACE);

    let base_role = consumer_role(ns, name);
    let slot_role = cnpg::rotation_slot_role(&base_role, slot);
    let admin_secret = cnpg::platform_role_secret_name(cluster);
    let admin_pw =
        crate::acl_reconcile::read_secret_key(ctx, cnpg_ns, &admin_secret, "password").await?;
    let admin_dsn = cnpg::dsn(cnpg::PLATFORM_ROLE, &admin_pw, &database, cluster, cnpg_ns);

    let access = Access::from_spec(claim.spec.access.as_deref());
    let password = generate_password();
    let stmts = shared_pg::bind_consumer(ns, shared_name, &slot_role, &database, &password, access);
    ctx.pg
        .execute_all(&admin_dsn, &stmts)
        .await
        .map_err(|e| ReconcileError::Provisioning(format!("shared pg rotate prepare: {e}")))?;

    let mut updates = BTreeMap::new();
    updates.insert("user".into(), slot_role.clone());
    updates.insert("pass".into(), password.clone());
    updates.insert(
        "url".into(),
        cnpg::dsn(&slot_role, &password, &database, cluster, cnpg_ns),
    );
    apply_conn_secret_keys(ctx, ns, conn_secret_name, claim, updates).await?;
    Ok(true)
}

async fn complete_shared_pg(
    ctx: &Arc<Context>,
    claim: &ResourceClaim,
    ns: &str,
    name: &str,
    provider: &ServiceProvider,
    outgoing_slot: Option<char>,
    is_from_legacy: bool,
) -> Result<bool, ReconcileError> {
    let Some(shared_name) = claim.spec.shared_ref.as_deref() else {
        return Ok(true);
    };
    let sd_api: Api<SharedDatabase> = Api::namespaced(ctx.client.clone(), ns);
    let Some(sd) = sd_api.get_opt(shared_name).await? else {
        return Ok(true);
    };
    let Some(database) = sd.status.as_ref().and_then(|s| s.database.clone()) else {
        return Ok(true);
    };
    let cfg = provider.spec.config.clone().unwrap_or_else(|| json!({}));
    let cluster = cfg
        .pointer("/cluster")
        .and_then(Value::as_str)
        .unwrap_or(DEFAULT_CNPG_CLUSTER);
    let cnpg_ns = cfg
        .pointer("/namespace")
        .and_then(Value::as_str)
        .unwrap_or(DEFAULT_CNPG_NAMESPACE);

    let base_role = consumer_role(ns, name);
    let old_role = if is_from_legacy {
        base_role
    } else if let Some(slot) = outgoing_slot {
        cnpg::rotation_slot_role(&base_role, slot)
    } else {
        return Ok(true);
    };

    let admin_secret = cnpg::platform_role_secret_name(cluster);
    let admin_pw =
        crate::acl_reconcile::read_secret_key(ctx, cnpg_ns, &admin_secret, "password").await?;
    let admin_dsn = cnpg::dsn(cnpg::PLATFORM_ROLE, &admin_pw, &database, cluster, cnpg_ns);
    ctx.pg
        .execute_all(&admin_dsn, &shared_pg::unbind_consumer(&old_role))
        .await
        .map_err(|e| ReconcileError::Provisioning(format!("shared pg rotate complete: {e}")))?;
    Ok(true)
}

async fn resolve_dragonfly_target(
    ctx: &Arc<Context>,
    ns: &str,
    claim: &ResourceClaim,
) -> Result<Option<(String, u16)>, ReconcileError> {
    if let Some(shared_name) = claim.spec.shared_ref.as_deref() {
        let sd_api: Api<SharedDatabase> = Api::namespaced(ctx.client.clone(), ns);
        let Some(sd) = sd_api.get_opt(shared_name).await? else {
            return Ok(None);
        };
        let Some(st) = sd.status.as_ref() else {
            return Ok(None);
        };
        let (Some(instance), Some(dbnum)) = (
            st.instance.clone(),
            st.dbnum.and_then(|n| u16::try_from(n).ok()),
        ) else {
            return Ok(None);
        };
        return Ok(Some((instance, dbnum)));
    }
    let Some(st) = claim.status.as_ref() else {
        return Ok(None);
    };
    let (Some(instance), Some(dbnum)) = (st.instance.clone(), st.dbnum) else {
        return Ok(None);
    };
    Ok(Some((instance, dbnum)))
}

async fn prepare_dragonfly(
    ctx: &Arc<Context>,
    claim: &ResourceClaim,
    ns: &str,
    name: &str,
    provider: &ServiceProvider,
    conn_secret_name: &str,
) -> Result<bool, ReconcileError> {
    let Some((instance, dbnum)) = resolve_dragonfly_target(ctx, ns, claim).await? else {
        return Ok(false);
    };
    let instance = instance.as_str();
    let cfg = provider.spec.config.clone().unwrap_or_else(|| json!({}));
    let df_ns = cfg
        .pointer("/namespace")
        .and_then(Value::as_str)
        .unwrap_or("dragonfly-system");
    let user = dragonfly::acl_user(ns, name);
    let sec_api: Api<DynamicObject> = Api::namespaced_with(ctx.client.clone(), ns, &secret_ar());
    let rot_name = rotation_secret_name(conn_secret_name);
    let (old_pw, new_pw) = match sec_api.get_opt(&rot_name).await? {
        Some(rot_sec) => match (
            decoded_secret_key(&rot_sec, "prevPass")?.filter(|s| !s.is_empty()),
            decoded_secret_key(&rot_sec, "nextPass")?.filter(|s| !s.is_empty()),
        ) {
            (Some(prev), Some(next)) => (prev, next),
            _ => {
                let prev = crate::acl_reconcile::read_secret_key(ctx, ns, conn_secret_name, "pass")
                    .await?;
                let next = generate_password();
                let mut rot_entries = BTreeMap::new();
                rot_entries.insert("prevPass".into(), prev.clone());
                rot_entries.insert("nextPass".into(), next.clone());
                write_rotation_secret(ctx, ns, conn_secret_name, claim, rot_entries).await?;
                (prev, next)
            }
        },
        None => {
            let prev =
                crate::acl_reconcile::read_secret_key(ctx, ns, conn_secret_name, "pass").await?;
            let next = generate_password();
            let mut rot_entries = BTreeMap::new();
            rot_entries.insert("prevPass".into(), prev.clone());
            rot_entries.insert("nextPass".into(), next.clone());
            write_rotation_secret(ctx, ns, conn_secret_name, claim, rot_entries).await?;
            (prev, next)
        }
    };

    let admin_pw = crate::acl_reconcile::read_secret_key(
        ctx,
        df_ns,
        &dragonfly::admin_secret_name(instance),
        "password",
    )
    .await?;
    let addr = dragonfly::instance_addr(instance, df_ns);
    let (channel_prefix, access) = dragonfly_acl_scope(ns, claim);
    let args = dragonfly::acl_setuser_args_reset_passwords(
        &user,
        &[&new_pw, &old_pw],
        dbnum,
        channel_prefix.as_deref(),
        access,
    );
    ctx.redis
        .acl_setuser(&addr, &admin_pw, &args)
        .await
        .map_err(|e| ReconcileError::Provisioning(format!("dragonfly rotate prepare: {e}")))?;

    let host = format!("{instance}.{df_ns}.svc");
    let mut updates = BTreeMap::new();
    updates.insert("pass".into(), new_pw.clone());
    updates.insert(
        "url".into(),
        format!("redis://{user}:{new_pw}@{host}:6379/{dbnum}"),
    );
    apply_conn_secret_keys(ctx, ns, conn_secret_name, claim, updates).await?;
    ctx.acl_dirty.notify_one();
    Ok(true)
}

async fn complete_dragonfly(
    ctx: &Arc<Context>,
    claim: &ResourceClaim,
    ns: &str,
    name: &str,
    provider: &ServiceProvider,
    conn_secret_name: &str,
) -> Result<bool, ReconcileError> {
    let Some((instance, dbnum)) = resolve_dragonfly_target(ctx, ns, claim).await? else {
        return Ok(true);
    };
    let instance = instance.as_str();
    let cfg = provider.spec.config.clone().unwrap_or_else(|| json!({}));
    let df_ns = cfg
        .pointer("/namespace")
        .and_then(Value::as_str)
        .unwrap_or("dragonfly-system");
    let user = dragonfly::acl_user(ns, name);
    let new_pw = crate::acl_reconcile::read_secret_key(ctx, ns, conn_secret_name, "pass").await?;
    let admin_pw = crate::acl_reconcile::read_secret_key(
        ctx,
        df_ns,
        &dragonfly::admin_secret_name(instance),
        "password",
    )
    .await?;
    let addr = dragonfly::instance_addr(instance, df_ns);
    let (channel_prefix, access) = dragonfly_acl_scope(ns, claim);
    let args = dragonfly::acl_setuser_args_reset_passwords(
        &user,
        &[&new_pw],
        dbnum,
        channel_prefix.as_deref(),
        access,
    );
    ctx.redis
        .acl_setuser(&addr, &admin_pw, &args)
        .await
        .map_err(|e| ReconcileError::Provisioning(format!("dragonfly rotate complete: {e}")))?;
    delete_secret_404(ctx, ns, &rotation_secret_name(conn_secret_name)).await?;
    ctx.acl_dirty.notify_one();
    Ok(true)
}

async fn prepare_nats(
    ctx: &Arc<Context>,
    claim: &ResourceClaim,
    ns: &str,
    name: &str,
    provider: &ServiceProvider,
    conn_secret_name: &str,
    slot: char,
) -> Result<bool, ReconcileError> {
    let cfg = provider.spec.config.clone().unwrap_or_else(|| json!({}));
    let nats_ns = cfg
        .pointer("/namespace")
        .and_then(Value::as_str)
        .unwrap_or(DEFAULT_NATS_SYSTEM_NAMESPACE);
    let size_bytes = nats::size_bytes_map(&cfg);
    let ceiling_bytes = cfg
        .pointer("/ceilingBytes")
        .and_then(Value::as_u64)
        .unwrap_or(u64::MAX);

    let Some(cv) = nats::claim_views(std::slice::from_ref(claim), &size_bytes)
        .into_iter()
        .next()
    else {
        return Ok(false);
    };
    let base_user = cv.user();
    let new_user = format!("{base_user}_{slot}");
    let sec_api: Api<DynamicObject> = Api::namespaced_with(ctx.client.clone(), ns, &secret_ar());
    let rot_name = rotation_secret_name(conn_secret_name);
    let existing_staged = match sec_api.get_opt(&rot_name).await? {
        Some(rot_sec) => {
            let staged_next_user = decoded_secret_key(&rot_sec, "nextUser")?;
            let staged_next_pass =
                decoded_secret_key(&rot_sec, "nextPass")?.filter(|s| !s.is_empty());
            let staged_prev_user =
                decoded_secret_key(&rot_sec, "prevUser")?.filter(|s| !s.is_empty());
            let staged_prev_pass =
                decoded_secret_key(&rot_sec, "prevPass")?.filter(|s| !s.is_empty());
            match (
                staged_next_user.as_deref(),
                staged_next_pass,
                staged_prev_user,
                staged_prev_pass,
            ) {
                (Some(nu), Some(np), Some(_), Some(_)) if nu == new_user => Some(np),
                _ => None,
            }
        }
        None => None,
    };
    let new_pass = match existing_staged {
        Some(pass) => pass,
        None => {
            let old_user = crate::acl_reconcile::read_secret_key(ctx, ns, conn_secret_name, "user")
                .await
                .unwrap_or_else(|_| base_user.clone());
            let old_pass =
                crate::acl_reconcile::read_secret_key(ctx, ns, conn_secret_name, "pass").await?;
            let generated = generate_password();
            // Save outgoing and incoming user+pass in companion Secret so
            // reconcile_accounts_secret keeps both valid across SIGHUP reload
            // and pod rollout, and retries stay idempotent.
            let mut rot_entries = BTreeMap::new();
            rot_entries.insert("prevUser".into(), old_user);
            rot_entries.insert("prevPass".into(), old_pass);
            rot_entries.insert("nextUser".into(), new_user.clone());
            rot_entries.insert("nextPass".into(), generated.clone());
            write_rotation_secret(ctx, ns, conn_secret_name, claim, rot_entries).await?;
            generated
        }
    };

    let _ = reconcile_accounts_secret(ctx, nats_ns, ceiling_bytes, &size_bytes).await?;

    let host = format!("{NATS_STATEFULSET_NAME}.{nats_ns}.svc");
    let probe_url = format!("nats://{host}:{NATS_CLIENT_PORT}");
    let readiness = crate::nats_client::user_readiness(
        ctx.nats.as_ref(),
        &probe_url,
        &new_user,
        &new_pass,
        &cv.inbox_prefix(),
    )
    .await;
    if readiness != crate::nats_client::UserReadiness::Ready {
        debug!(%ns, %name, %new_user, ?readiness, "waiting for rotated NATS user after accounts.conf reload");
        return Ok(false);
    }

    let url = format!("nats://{new_user}:{new_pass}@{host}:{NATS_CLIENT_PORT}");
    let mut updates = BTreeMap::new();
    updates.insert("user".into(), new_user);
    updates.insert("pass".into(), new_pass);
    updates.insert("url".into(), url);
    apply_conn_secret_keys(ctx, ns, conn_secret_name, claim, updates).await?;
    info!(%ns, %name, "nats rotated user live and connection Secret updated");
    Ok(true)
}

async fn complete_nats(
    ctx: &Arc<Context>,
    ns: &str,
    provider: &ServiceProvider,
    conn_secret_name: &str,
) -> Result<bool, ReconcileError> {
    let cfg = provider.spec.config.clone().unwrap_or_else(|| json!({}));
    let nats_ns = cfg
        .pointer("/namespace")
        .and_then(Value::as_str)
        .unwrap_or(DEFAULT_NATS_SYSTEM_NAMESPACE);
    let size_bytes = nats::size_bytes_map(&cfg);
    let ceiling_bytes = cfg
        .pointer("/ceilingBytes")
        .and_then(Value::as_u64)
        .unwrap_or(u64::MAX);

    delete_secret_404(ctx, ns, &rotation_secret_name(conn_secret_name)).await?;
    let _ = reconcile_accounts_secret(ctx, nats_ns, ceiling_bytes, &size_bytes).await?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use operator_core::{PlatformStackSpec, PlatformStackValues, ResourceClaimSpec};

    #[test]
    fn rotation_slot_and_secret_names_stay_within_63_bytes() {
        let short = cnpg::rotation_slot_role("claim_demo_web_pg", 'a');
        assert_eq!(short, "claim_demo_web_pg_a");
        assert!(short.len() <= 63);

        let long_role = "claim_very_long_namespace_name_with_lots_of_chars_app_postgres_db";
        let hashed_role = cnpg::rotation_slot_role(long_role, 'b');
        assert!(hashed_role.len() <= 63, "len={}", hashed_role.len());
        assert!(hashed_role.ends_with("_b"));

        let long_obj = "claim-very-long-namespace-name-with-lots-of-chars-app-postgres";
        let hashed_sec = cnpg::rotation_slot_secret_name(long_obj, 'a');
        assert!(hashed_sec.len() <= 63, "len={}", hashed_sec.len());
        assert!(hashed_sec.ends_with("-pw-a"));
    }

    #[test]
    fn policy_uses_tier_defaults_and_claim_overrides() {
        let mut p = PlatformStack::new(
            "default",
            PlatformStackSpec {
                values: PlatformStackValues {
                    tier: 1,
                    ..Default::default()
                },
                ..Default::default()
            },
        );
        let mut claim = ResourceClaim::new(
            "web-pg",
            ResourceClaimSpec {
                type_: "pg".into(),
                ..Default::default()
            },
        );
        assert_eq!(resolve_policy(Some(&p), &claim).interval_secs, 30 * 86_400);

        p.spec.values.tier = 3;
        assert_eq!(resolve_policy(Some(&p), &claim).interval_secs, 7 * 86_400);

        claim.spec.rotation = Some(operator_core::CredentialRotationPolicy {
            enabled: Some(false),
            interval: Some("2d".into()),
        });
        let eff = resolve_policy(Some(&p), &claim);
        assert!(!eff.enabled);
        assert_eq!(eff.interval_secs, 2 * 86_400);
    }

    #[test]
    fn deployment_rollout_complete_checks_hash_and_replicas() {
        let zero = json!({ "spec": { "replicas": 0 } });
        assert!(deployment_rollout_complete(&zero, None));

        let no_hash = json!({
            "metadata": { "generation": 2 },
            "spec": { "replicas": 1, "template": { "metadata": { "annotations": {} } } },
            "status": { "observedGeneration": 2, "updatedReplicas": 1, "readyReplicas": 1 }
        });
        assert!(!deployment_rollout_complete(&no_hash, Some("abc")));

        let no_expected = json!({
            "metadata": { "generation": 2 },
            "spec": { "replicas": 1, "template": { "metadata": { "annotations": { ANN_CLAIM_CREDENTIALS_HASH: "abc" } } } },
            "status": { "observedGeneration": 2, "updatedReplicas": 1, "readyReplicas": 1 }
        });
        assert!(!deployment_rollout_complete(&no_expected, None));

        let stale_hash = json!({
            "metadata": { "generation": 3 },
            "spec": { "replicas": 2, "template": { "metadata": { "annotations": { ANN_CLAIM_CREDENTIALS_HASH: "old-hash" } } } },
            "status": { "observedGeneration": 3, "updatedReplicas": 2, "readyReplicas": 2, "unavailableReplicas": 0 }
        });
        assert!(!deployment_rollout_complete(&stale_hash, Some("new-hash")));

        let rolling = json!({
            "metadata": { "generation": 3 },
            "spec": { "replicas": 2, "template": { "metadata": { "annotations": { ANN_CLAIM_CREDENTIALS_HASH: "abc" } } } },
            "status": { "observedGeneration": 3, "updatedReplicas": 1, "readyReplicas": 1, "unavailableReplicas": 1 }
        });
        assert!(!deployment_rollout_complete(&rolling, Some("abc")));

        let done = json!({
            "metadata": { "generation": 3 },
            "spec": { "replicas": 2, "template": { "metadata": { "annotations": { ANN_CLAIM_CREDENTIALS_HASH: "abc" } } } },
            "status": { "observedGeneration": 3, "updatedReplicas": 2, "readyReplicas": 2, "unavailableReplicas": 0 }
        });
        assert!(deployment_rollout_complete(&done, Some("abc")));
    }

    mod mock_rot {
        use super::*;
        use std::sync::Mutex;

        use async_trait::async_trait;
        use kube::client::Body;

        use crate::nats_client::FakeNats;
        use crate::pg_client::{PgAdmin, PgAdminError};
        use crate::redis_client::FakeRedis;

        #[derive(Default)]
        pub(super) struct RecordingPg {
            pub calls: Mutex<Vec<(String, Vec<String>)>>,
        }

        #[async_trait]
        impl PgAdmin for RecordingPg {
            async fn execute_all(
                &self,
                dsn: &str,
                statements: &[String],
            ) -> Result<(), PgAdminError> {
                self.calls
                    .lock()
                    .unwrap()
                    .push((dsn.to_string(), statements.to_vec()));
                Ok(())
            }

            async fn extension_available(
                &self,
                _dsn: &str,
                _extension: &str,
            ) -> Result<bool, PgAdminError> {
                Ok(true)
            }
        }

        #[derive(Default)]
        pub(super) struct Store {
            pub claims: BTreeMap<(String, String), Value>,
            pub secrets: BTreeMap<(String, String), Value>,
            pub providers: BTreeMap<String, Value>,
            pub platform: Option<Value>,
            pub deployments: BTreeMap<(String, String), Value>,
            pub shared_dbs: BTreeMap<(String, String), Value>,
            pub cnpg_clusters: BTreeMap<(String, String), Value>,
        }

        pub(super) fn client_for(store: Arc<Mutex<Store>>) -> kube::Client {
            let service = tower::service_fn(move |req: http::Request<Body>| {
                let store = store.clone();
                async move {
                    let method = req.method().to_string();
                    let path = req.uri().path().to_string();
                    let bytes = req.into_body().collect_bytes().await.expect("body");
                    let body: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
                    let mut st = store.lock().expect("store");
                    let resp = handle(&mut st, &method, &path, body);
                    Ok::<_, std::convert::Infallible>(
                        http::Response::builder()
                            .status(resp.0)
                            .header("content-type", "application/json")
                            .body(Body::from(resp.1.to_string().into_bytes()))
                            .expect("resp"),
                    )
                }
            });
            kube::Client::new(service, "default")
        }

        fn not_found(msg: &str) -> (u16, Value) {
            (
                404,
                json!({
                    "kind": "Status", "apiVersion": "v1", "status": "Failure",
                    "reason": "NotFound", "code": 404, "message": msg
                }),
            )
        }

        fn apply_secret_body(existing: Option<&Value>, mut body: Value) -> Value {
            let mut data = existing
                .and_then(|v| v.get("data"))
                .and_then(Value::as_object)
                .cloned()
                .unwrap_or_default();
            if let Some(d) = body.get("data").and_then(Value::as_object) {
                data = d.clone();
            }
            if let Some(sd) = body.get("stringData").and_then(Value::as_object) {
                for (k, v) in sd {
                    if let Some(s) = v.as_str() {
                        let enc = base64::engine::general_purpose::STANDARD.encode(s.as_bytes());
                        data.insert(k.clone(), json!(enc));
                    }
                }
                if let Some(obj) = body.as_object_mut() {
                    obj.remove("stringData");
                }
            }
            body["data"] = Value::Object(data);
            body
        }

        fn handle(st: &mut Store, method: &str, path: &str, body: Value) -> (u16, Value) {
            let segs: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
            match (method, segs.as_slice()) {
                ("GET", ["apis", "apprafter.io", "v1alpha1", "serviceproviders"]) => {
                    let items: Vec<Value> = st.providers.values().cloned().collect();
                    (
                        200,
                        json!({
                            "apiVersion": "apprafter.io/v1alpha1",
                            "kind": "ServiceProviderList",
                            "metadata": {},
                            "items": items
                        }),
                    )
                }
                ("GET", ["apis", "apprafter.io", "v1alpha1", "serviceproviders", name]) => st
                    .providers
                    .get(*name)
                    .cloned()
                    .map(|v| (200, v))
                    .unwrap_or_else(|| not_found(path)),
                (
                    "GET",
                    ["apis", "apprafter.io", "v1alpha1", "namespaces", ns, "platformstacks", name],
                ) if *ns == PLATFORMSTACK_NAMESPACE && *name == PLATFORMSTACK_NAME => st
                    .platform
                    .clone()
                    .map(|v| (200, v))
                    .unwrap_or_else(|| not_found(path)),
                ("GET", ["apis", "apprafter.io", "v1alpha1", "resourceclaims"]) => {
                    let items: Vec<Value> = st.claims.values().cloned().collect();
                    (
                        200,
                        json!({
                            "apiVersion": "apprafter.io/v1alpha1",
                            "kind": "ResourceClaimList",
                            "metadata": {},
                            "items": items
                        }),
                    )
                }
                (
                    "GET",
                    ["apis", "apprafter.io", "v1alpha1", "namespaces", ns, "resourceclaims"],
                ) => {
                    let items: Vec<Value> = st
                        .claims
                        .iter()
                        .filter(|((c_ns, _), _)| c_ns == *ns)
                        .map(|(_, v)| v.clone())
                        .collect();
                    (
                        200,
                        json!({
                            "apiVersion": "apprafter.io/v1alpha1",
                            "kind": "ResourceClaimList",
                            "metadata": {},
                            "items": items
                        }),
                    )
                }
                (
                    "GET",
                    ["apis", "apprafter.io", "v1alpha1", "namespaces", ns, "resourceclaims", name],
                ) => st
                    .claims
                    .get(&((*ns).into(), (*name).into()))
                    .cloned()
                    .map(|v| (200, v))
                    .unwrap_or_else(|| not_found(path)),
                (
                    "PATCH",
                    ["apis", "apprafter.io", "v1alpha1", "namespaces", ns, "resourceclaims", name, "status"],
                ) => {
                    let key = ((*ns).into(), (*name).into());
                    let entry = st.claims.entry(key).or_insert_with(|| json!({}));
                    if let Some(creds) = body.pointer("/status/credentials") {
                        entry["status"]["credentials"] = creds.clone();
                    }
                    (200, entry.clone())
                }
                (
                    "GET",
                    ["apis", "apprafter.io", "v1alpha1", "namespaces", ns, "shareddatabases", name],
                ) => st
                    .shared_dbs
                    .get(&((*ns).into(), (*name).into()))
                    .cloned()
                    .map(|v| (200, v))
                    .unwrap_or_else(|| not_found(path)),
                (
                    "GET",
                    ["apis", "postgresql.cnpg.io", "v1", "namespaces", ns, "clusters", name],
                ) => st
                    .cnpg_clusters
                    .get(&((*ns).into(), (*name).into()))
                    .cloned()
                    .map(|v| (200, v))
                    .unwrap_or_else(|| not_found(path)),
                (
                    "PUT",
                    ["apis", "postgresql.cnpg.io", "v1", "namespaces", ns, "clusters", name],
                )
                | (
                    "PATCH",
                    ["apis", "postgresql.cnpg.io", "v1", "namespaces", ns, "clusters", name],
                ) => {
                    let key = ((*ns).into(), (*name).into());
                    let entry = st.cnpg_clusters.entry(key).or_insert_with(|| json!({}));
                    if let Some(roles) = body.pointer("/spec/managed/roles") {
                        entry["spec"]["managed"]["roles"] = roles.clone();
                    }
                    (200, entry.clone())
                }
                ("GET", ["api", "v1", "namespaces", ns, "secrets", name]) => st
                    .secrets
                    .get(&((*ns).into(), (*name).into()))
                    .cloned()
                    .map(|v| (200, v))
                    .unwrap_or_else(|| not_found(path)),
                ("POST", ["api", "v1", "namespaces", ns, "secrets"]) => {
                    let name = body
                        .pointer("/metadata/name")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string();
                    let key = ((*ns).into(), name);
                    let created = apply_secret_body(None, body);
                    st.secrets.insert(key, created.clone());
                    (201, created)
                }
                ("PUT", ["api", "v1", "namespaces", ns, "secrets", name]) => {
                    let key = ((*ns).into(), (*name).into());
                    let updated = apply_secret_body(st.secrets.get(&key), body);
                    st.secrets.insert(key, updated.clone());
                    (200, updated)
                }
                ("PATCH", ["api", "v1", "namespaces", ns, "secrets", name]) => {
                    let key = ((*ns).into(), (*name).into());
                    let updated = apply_secret_body(st.secrets.get(&key), body);
                    st.secrets.insert(key, updated.clone());
                    (200, updated)
                }
                ("DELETE", ["api", "v1", "namespaces", ns, "secrets", name]) => {
                    let key = ((*ns).into(), (*name).into());
                    if st.secrets.remove(&key).is_some() {
                        (
                            200,
                            json!({ "kind": "Status", "apiVersion": "v1", "status": "Success" }),
                        )
                    } else {
                        not_found(path)
                    }
                }
                ("GET", ["apis", "apiextensions.k8s.io", "v1", "customresourcedefinitions"]) => (
                    200,
                    json!({
                        "apiVersion": "apiextensions.k8s.io/v1",
                        "kind": "CustomResourceDefinitionList",
                        "metadata": {},
                        "items": []
                    }),
                ),
                ("GET", ["apis", "apiextensions.k8s.io", "v1", "customresourcedefinitions", _]) => {
                    not_found(path)
                }
                ("GET", ["apis", "apps", "v1", "namespaces", ns, "deployments", name]) => st
                    .deployments
                    .get(&((*ns).into(), (*name).into()))
                    .cloned()
                    .map(|v| (200, v))
                    .unwrap_or_else(|| not_found(path)),
                _ => (
                    500,
                    json!({
                        "kind": "Status", "apiVersion": "v1", "status": "Failure",
                        "reason": "InternalError", "code": 500,
                        "message": format!("unscripted: {method} {path}")
                    }),
                ),
            }
        }

        pub(super) fn ctx_with(store: Arc<Mutex<Store>>, redis: Arc<FakeRedis>) -> Arc<Context> {
            let mut ctx = Context::new(client_for(store), Arc::new(operator_core::Metrics::new()));
            ctx.redis = redis;
            Arc::new(ctx)
        }

        pub(super) fn ctx_with_all(
            store: Arc<Mutex<Store>>,
            redis: Arc<FakeRedis>,
            nats: Arc<FakeNats>,
            pg: Arc<RecordingPg>,
        ) -> Arc<Context> {
            let mut ctx = Context::new(client_for(store), Arc::new(operator_core::Metrics::new()));
            ctx.redis = redis;
            ctx.nats = nats;
            ctx.pg = pg;
            Arc::new(ctx)
        }
    }

    #[tokio::test]
    async fn seeds_pre_rotation_claim_caps_auto_concurrency_and_completes_dragonfly_cycle() {
        use std::sync::Mutex;

        use crate::redis_client::FakeRedis;

        let now = Timestamp::now();
        let old_ts = add_secs(now, -40 * 86_400).to_string();
        let fresh_ts = add_secs(now, -86_400).to_string();
        let enc = |s: &str| base64::engine::general_purpose::STANDARD.encode(s.as_bytes());

        let mut store = mock_rot::Store::default();
        store.providers.insert(
            "redis-df".into(),
            json!({
                "apiVersion": "apprafter.io/v1alpha1",
                "kind": "ServiceProvider",
                "metadata": { "name": "redis-df" },
                "spec": { "type": "redis", "backend": "dragonfly", "config": { "namespace": "dragonfly-system" } }
            }),
        );
        store.platform = Some(json!({
            "apiVersion": "apprafter.io/v1alpha1",
            "kind": "PlatformStack",
            "metadata": { "name": "default", "namespace": PLATFORMSTACK_NAMESPACE },
            "spec": { "values": { "tier": 1, "domain": "example.com" } }
        }));
        store.secrets.insert(
            ("apps".into(), "web-redis-conn".into()),
            json!({
                "apiVersion": "v1",
                "kind": "Secret",
                "metadata": { "name": "web-redis-conn", "namespace": "apps", "creationTimestamp": fresh_ts },
                "data": { "pass": enc("oldpass"), "url": enc("redis://u:oldpass@h:6379/0") }
            }),
        );
        store.secrets.insert(
            ("dragonfly-system".into(), dragonfly::admin_secret_name("df-0")),
            json!({
                "apiVersion": "v1",
                "kind": "Secret",
                "metadata": { "name": dragonfly::admin_secret_name("df-0"), "namespace": "dragonfly-system" },
                "data": { "password": enc("adminpw") }
            }),
        );
        store.claims.insert(
            ("apps".into(), "web-redis".into()),
            json!({
                "apiVersion": "apprafter.io/v1alpha1",
                "kind": "ResourceClaim",
                "metadata": {
                    "name": "web-redis", "namespace": "apps", "uid": "uid-web",
                    "ownerReferences": [{ "apiVersion": "apprafter.io/v1alpha1", "kind": "Application", "name": "web", "uid": "app-uid", "controller": true }]
                },
                "spec": { "type": "redis", "selector": {} },
                "status": {
                    "provider": "redis-df",
                    "ready": true,
                    "connectionSecretRef": "web-redis-conn",
                    "instance": "df-0",
                    "dbnum": 0
                }
            }),
        );
        store.deployments.insert(
            ("apps".into(), "web".into()),
            json!({
                "apiVersion": "apps/v1",
                "kind": "Deployment",
                "metadata": { "name": "web", "namespace": "apps", "generation": 1 },
                "spec": { "replicas": 1, "template": { "metadata": { "annotations": {} } } },
                "status": { "observedGeneration": 1, "updatedReplicas": 1, "readyReplicas": 1 }
            }),
        );

        let store = Arc::new(Mutex::new(store));
        let redis = Arc::new(FakeRedis::default());
        let ctx = mock_rot::ctx_with(store.clone(), redis.clone());

        // Pass 1: pre-2.16a claim gets seeded from Secret creationTimestamp (no immediate rotate).
        let c: ResourceClaim = serde_json::from_value(
            store.lock().unwrap().claims[&("apps".into(), "web-redis".into())].clone(),
        )
        .unwrap();
        assert_eq!(
            reconcile_rotation(&ctx, &Arc::new(c), "apps", "web-redis")
                .await
                .unwrap(),
            None
        );
        {
            let st = store.lock().unwrap();
            let creds = &st.claims[&("apps".into(), "web-redis".into())]["status"]["credentials"];
            assert_eq!(creds["generation"], 0);
            assert_eq!(creds["phase"], "Idle");
            assert_eq!(creds["lastRotatedAt"], fresh_ts);
        }

        // Seed due timestamp and put a second claim in-flight: auto-rotation must defer.
        {
            let mut st = store.lock().unwrap();
            let creds = &mut st
                .claims
                .get_mut(&("apps".into(), "web-redis".into()))
                .unwrap()["status"]["credentials"];
            creds["nextRotationAt"] = json!(old_ts);
            st.claims.insert(
                ("apps".into(), "other-redis".into()),
                json!({
                    "apiVersion": "apprafter.io/v1alpha1",
                    "kind": "ResourceClaim",
                    "metadata": { "name": "other-redis", "namespace": "apps" },
                    "spec": { "type": "redis", "selector": {} },
                    "status": { "provider": "redis-df", "ready": true, "credentials": { "phase": "Rolling" } }
                }),
            );
        }
        let c: ResourceClaim = serde_json::from_value(
            store.lock().unwrap().claims[&("apps".into(), "web-redis".into())].clone(),
        )
        .unwrap();
        assert_eq!(
            reconcile_rotation(&ctx, &Arc::new(c), "apps", "web-redis")
                .await
                .unwrap(),
            None
        );
        assert_eq!(
            store.lock().unwrap().claims[&("apps".into(), "web-redis".into())]["status"]
                ["credentials"]["phase"],
            "Idle"
        );

        // Manual annotation bypasses concurrency cap and enters Preparing.
        {
            let mut st = store.lock().unwrap();
            st.claims
                .get_mut(&("apps".into(), "web-redis".into()))
                .unwrap()["metadata"]["annotations"] =
                json!({ ANN_ROTATE_CREDENTIALS: "manual-1" });
        }
        let c: ResourceClaim = serde_json::from_value(
            store.lock().unwrap().claims[&("apps".into(), "web-redis".into())].clone(),
        )
        .unwrap();
        assert!(reconcile_rotation(&ctx, &Arc::new(c), "apps", "web-redis")
            .await
            .unwrap()
            .is_some());
        assert_eq!(
            store.lock().unwrap().claims[&("apps".into(), "web-redis".into())]["status"]
                ["credentials"]["phase"],
            "Preparing"
        );

        // Preparing -> Rolling: dual-password resetpass (>new >old) + companion -rot Secret created.
        let c: ResourceClaim = serde_json::from_value(
            store.lock().unwrap().claims[&("apps".into(), "web-redis".into())].clone(),
        )
        .unwrap();
        assert!(reconcile_rotation(&ctx, &Arc::new(c), "apps", "web-redis")
            .await
            .unwrap()
            .is_some());
        {
            let st = store.lock().unwrap();
            let creds = &st.claims[&("apps".into(), "web-redis".into())]["status"]["credentials"];
            assert_eq!(creds["phase"], "Rolling");
            assert_eq!(creds["generation"], 1);
            assert!(st
                .secrets
                .contains_key(&("apps".into(), rotation_secret_name("web-redis-conn"))));
            let calls = redis.setuser_calls.lock().unwrap();
            assert_eq!(calls.len(), 1);
            let args = &calls[0].1;
            let pw_count = args.iter().filter(|a| a.starts_with('>')).count();
            assert_eq!(pw_count, 2, "expected dual passwords in {args:?}");
            assert!(args.iter().any(|a| a == ">oldpass"), "{args:?}");
        }

        // Rolling stays in Rolling until Deployment carries the rotated credentials hash.
        let c: ResourceClaim = serde_json::from_value(
            store.lock().unwrap().claims[&("apps".into(), "web-redis".into())].clone(),
        )
        .unwrap();
        assert!(reconcile_rotation(&ctx, &Arc::new(c), "apps", "web-redis")
            .await
            .unwrap()
            .is_some());
        assert_eq!(
            store.lock().unwrap().claims[&("apps".into(), "web-redis".into())]["status"]
                ["credentials"]["phase"],
            "Rolling"
        );

        // Mark Deployment rolled out with the exact computed hash -> Completing.
        let expected_hash = {
            let st = store.lock().unwrap();
            let c: ResourceClaim =
                serde_json::from_value(st.claims[&("apps".into(), "web-redis".into())].clone())
                    .unwrap();
            operator_core::claim_credentials_hash(&[c]).unwrap()
        };
        {
            let mut st = store.lock().unwrap();
            st.deployments
                .get_mut(&("apps".into(), "web".into()))
                .unwrap()["spec"]["template"]["metadata"]["annotations"] =
                json!({ ANN_CLAIM_CREDENTIALS_HASH: "stale-wrong-hash" });
        }
        let c: ResourceClaim = serde_json::from_value(
            store.lock().unwrap().claims[&("apps".into(), "web-redis".into())].clone(),
        )
        .unwrap();
        assert!(reconcile_rotation(&ctx, &Arc::new(c), "apps", "web-redis")
            .await
            .unwrap()
            .is_some());
        assert_eq!(
            store.lock().unwrap().claims[&("apps".into(), "web-redis".into())]["status"]
                ["credentials"]["phase"],
            "Rolling",
            "stale hash must keep claim in Rolling"
        );
        {
            let mut st = store.lock().unwrap();
            st.deployments
                .get_mut(&("apps".into(), "web".into()))
                .unwrap()["spec"]["template"]["metadata"]["annotations"] =
                json!({ ANN_CLAIM_CREDENTIALS_HASH: expected_hash });
        }
        let c: ResourceClaim = serde_json::from_value(
            store.lock().unwrap().claims[&("apps".into(), "web-redis".into())].clone(),
        )
        .unwrap();
        assert!(reconcile_rotation(&ctx, &Arc::new(c), "apps", "web-redis")
            .await
            .unwrap()
            .is_some());
        assert_eq!(
            store.lock().unwrap().claims[&("apps".into(), "web-redis".into())]["status"]
                ["credentials"]["phase"],
            "Completing"
        );

        // Completing -> Idle: single-password resetpass (>new only) + -rot Secret removed.
        let c: ResourceClaim = serde_json::from_value(
            store.lock().unwrap().claims[&("apps".into(), "web-redis".into())].clone(),
        )
        .unwrap();
        assert_eq!(
            reconcile_rotation(&ctx, &Arc::new(c), "apps", "web-redis")
                .await
                .unwrap(),
            None
        );
        {
            let st = store.lock().unwrap();
            let creds = &st.claims[&("apps".into(), "web-redis".into())]["status"]["credentials"];
            assert_eq!(creds["phase"], "Idle");
            assert_eq!(creds["generation"], 1);
            assert!(creds.get("pendingSlot").is_none());
            assert!(!st
                .secrets
                .contains_key(&("apps".into(), rotation_secret_name("web-redis-conn"))));
            let calls = redis.setuser_calls.lock().unwrap();
            assert_eq!(calls.len(), 2);
            let args = &calls[1].1;
            let pw_count = args.iter().filter(|a| a.starts_with('>')).count();
            assert_eq!(pw_count, 1, "expected single password in {args:?}");
            assert!(!args.iter().any(|a| a == ">oldpass"), "{args:?}");
        }
    }

    #[tokio::test]
    async fn option_b_seeding_applies_24h_floor_without_delaying_fresh_claims() {
        use std::sync::Mutex;

        use crate::redis_client::FakeRedis;

        let now = Timestamp::now();
        let ninety_days_ago = add_secs(now, -90 * 86_400).to_string();
        let one_day_ago = add_secs(now, -86_400);
        let one_day_ago_str = one_day_ago.to_string();
        let enc = |s: &str| base64::engine::general_purpose::STANDARD.encode(s.as_bytes());

        let mut store = mock_rot::Store::default();
        store.providers.insert(
            "redis-df".into(),
            json!({
                "apiVersion": "apprafter.io/v1alpha1",
                "kind": "ServiceProvider",
                "metadata": { "name": "redis-df" },
                "spec": { "type": "redis", "backend": "dragonfly", "config": { "namespace": "dragonfly-system" } }
            }),
        );
        store.platform = Some(json!({
            "apiVersion": "apprafter.io/v1alpha1",
            "kind": "PlatformStack",
            "metadata": { "name": "default", "namespace": PLATFORMSTACK_NAMESPACE },
            "spec": { "values": { "tier": 1, "domain": "example.com" } }
        }));
        for (cname, ts) in [
            ("old-redis", &ninety_days_ago),
            ("fresh-redis", &one_day_ago_str),
        ] {
            store.secrets.insert(
                ("apps".into(), format!("{cname}-conn")),
                json!({
                    "apiVersion": "v1",
                    "kind": "Secret",
                    "metadata": { "name": format!("{cname}-conn"), "namespace": "apps", "creationTimestamp": ts },
                    "data": { "pass": enc("pw") }
                }),
            );
            store.claims.insert(
                ("apps".into(), cname.into()),
                json!({
                    "apiVersion": "apprafter.io/v1alpha1",
                    "kind": "ResourceClaim",
                    "metadata": { "name": cname, "namespace": "apps" },
                    "spec": { "type": "redis", "selector": {} },
                    "status": {
                        "provider": "redis-df",
                        "ready": true,
                        "connectionSecretRef": format!("{cname}-conn"),
                    }
                }),
            );
        }

        let store = Arc::new(Mutex::new(store));
        let ctx = mock_rot::ctx_with(store.clone(), Arc::new(FakeRedis::default()));

        for cname in ["old-redis", "fresh-redis"] {
            let c: ResourceClaim = serde_json::from_value(
                store.lock().unwrap().claims[&("apps".into(), cname.into())].clone(),
            )
            .unwrap();
            assert_eq!(
                reconcile_rotation(&ctx, &Arc::new(c), "apps", cname)
                    .await
                    .unwrap(),
                None
            );
        }

        let st = store.lock().unwrap();
        let old_creds = &st.claims[&("apps".into(), "old-redis".into())]["status"]["credentials"];
        assert_eq!(old_creds["lastRotatedAt"], ninety_days_ago);
        let old_next: Timestamp = old_creds["nextRotationAt"]
            .as_str()
            .unwrap()
            .parse()
            .unwrap();
        assert!(
            old_next >= add_secs(now, SEED_GRACE_FLOOR_SECS - 60),
            "expected >= 24h floor, got {old_next}"
        );

        let fresh_creds =
            &st.claims[&("apps".into(), "fresh-redis".into())]["status"]["credentials"];
        assert_eq!(fresh_creds["lastRotatedAt"], one_day_ago_str);
        assert_eq!(
            fresh_creds["nextRotationAt"],
            add_secs(one_day_ago, 30 * 86_400).to_string()
        );
    }

    #[tokio::test]
    async fn prepare_shared_pg_binds_slot_role_and_database_in_correct_order() {
        use std::sync::Mutex;

        use crate::nats_client::FakeNats;
        use crate::redis_client::FakeRedis;

        let enc = |s: &str| base64::engine::general_purpose::STANDARD.encode(s.as_bytes());
        let mut store = mock_rot::Store::default();
        store.shared_dbs.insert(
            ("apps".into(), "team-pg".into()),
            json!({
                "apiVersion": "apprafter.io/v1alpha1",
                "kind": "SharedDatabase",
                "metadata": { "name": "team-pg", "namespace": "apps" },
                "spec": { "type": "pg", "selector": {} },
                "status": { "database": "shd_apps_team_pg", "ready": true }
            }),
        );
        store.secrets.insert(
            (
                "cnpg-system".into(),
                cnpg::platform_role_secret_name("platform-postgres"),
            ),
            json!({
                "apiVersion": "v1",
                "kind": "Secret",
                "metadata": { "name": cnpg::platform_role_secret_name("platform-postgres"), "namespace": "cnpg-system" },
                "data": { "password": enc("adminpw") }
            }),
        );
        store.secrets.insert(
            ("apps".into(), "web-pg-conn".into()),
            json!({
                "apiVersion": "v1",
                "kind": "Secret",
                "metadata": {
                    "name": "web-pg-conn", "namespace": "apps",
                    "labels": { "apprafter.io/managed-by": "apprafter" }
                },
                "data": { "user": enc("olduser"), "pass": enc("oldpw"), "url": enc("postgresql://old") }
            }),
        );
        let provider: ServiceProvider = serde_json::from_value(json!({
            "apiVersion": "apprafter.io/v1alpha1",
            "kind": "ServiceProvider",
            "metadata": { "name": "pg-integrated" },
            "spec": { "type": "pg", "backend": "cloudnative-pg", "config": { "cluster": "platform-postgres", "namespace": "cnpg-system" } }
        }))
        .unwrap();
        let claim: ResourceClaim = serde_json::from_value(json!({
            "apiVersion": "apprafter.io/v1alpha1",
            "kind": "ResourceClaim",
            "metadata": { "name": "web-pg", "namespace": "apps", "uid": "uid-1" },
            "spec": { "type": "pg", "sharedRef": "team-pg", "access": "rw", "selector": {} }
        }))
        .unwrap();

        let store = Arc::new(Mutex::new(store));
        let pg = Arc::new(mock_rot::RecordingPg::default());
        let ctx = mock_rot::ctx_with_all(
            store.clone(),
            Arc::new(FakeRedis::default()),
            Arc::new(FakeNats::default()),
            pg.clone(),
        );

        let prepared = prepare_shared_pg(
            &ctx,
            &claim,
            "apps",
            "web-pg",
            &provider,
            "web-pg-conn",
            'a',
        )
        .await
        .unwrap();
        assert!(prepared);

        let calls = pg.calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        let sql = calls[0].1.join("\n");
        let expected_slot = cnpg::rotation_slot_role(&consumer_role("apps", "web-pg"), 'a');
        assert!(
            sql.contains(&format!("CREATE ROLE \"{expected_slot}\"")),
            "expected slot role in SQL, got: {sql}"
        );
        assert!(
            sql.contains("GRANT CONNECT ON DATABASE \"shd_apps_team_pg\""),
            "expected shared database in SQL, got: {sql}"
        );
        assert!(
            !sql.contains("CREATE ROLE \"shd_apps_team_pg\""),
            "database name must not be used as role: {sql}"
        );
        let conn = &store.lock().unwrap().secrets[&("apps".into(), "web-pg-conn".into())];
        assert_eq!(
            conn["metadata"]["labels"]["apprafter.io/managed-by"], "apprafter",
            "managed-by label must be preserved on rotation"
        );
    }

    #[tokio::test]
    async fn prepare_nats_waits_for_readiness_and_preserves_staged_password_across_retries() {
        use std::sync::Mutex;

        use crate::nats_client::FakeNats;
        use crate::redis_client::FakeRedis;

        let enc = |s: &str| base64::engine::general_purpose::STANDARD.encode(s.as_bytes());
        let mut store = mock_rot::Store::default();
        store.secrets.insert(
            ("apps".into(), "web-jetstream-conn".into()),
            json!({
                "apiVersion": "v1",
                "kind": "Secret",
                "metadata": {
                    "name": "web-jetstream-conn", "namespace": "apps",
                    "labels": { "apprafter.io/managed-by": "apprafter" }
                },
                "data": { "user": enc("app_web"), "pass": enc("oldpass"), "url": enc("nats://app_web:oldpass@nats.nats-system.svc:4222") }
            }),
        );
        let claim: ResourceClaim = serde_json::from_value(json!({
            "apiVersion": "apprafter.io/v1alpha1",
            "kind": "ResourceClaim",
            "metadata": {
                "name": "web-jetstream", "namespace": "apps", "uid": "uid-js",
                "ownerReferences": [{ "apiVersion": "apprafter.io/v1alpha1", "kind": "Application", "name": "web", "uid": "app-uid", "controller": true }]
            },
            "spec": {
                "type": "jetstream",
                "size": "small",
                "selector": {},
                "jetstream": { "dynamicStreams": true, "streams": [], "consume": [] }
            }
        }))
        .unwrap();
        store.claims.insert(
            ("apps".into(), "web-jetstream".into()),
            serde_json::to_value(&claim).unwrap(),
        );
        let provider: ServiceProvider = serde_json::from_value(json!({
            "apiVersion": "apprafter.io/v1alpha1",
            "kind": "ServiceProvider",
            "metadata": { "name": "jetstream-integrated" },
            "spec": {
                "type": "jetstream",
                "backend": "nats",
                "config": {
                    "namespace": "nats-system",
                    "ceilingBytes": 4294967296_u64,
                    "sizeBytes": { "small": 268435456_u64 }
                }
            }
        }))
        .unwrap();

        let store = Arc::new(Mutex::new(store));
        let nats = Arc::new(FakeNats::default());
        *nats.fails.lock().unwrap() = true;
        let ctx = mock_rot::ctx_with_all(
            store.clone(),
            Arc::new(FakeRedis::default()),
            nats.clone(),
            Arc::new(mock_rot::RecordingPg::default()),
        );

        // Pass 1: NATS not reloaded yet -> returns Ok(false), connectionSecret untouched.
        assert!(!prepare_nats(
            &ctx,
            &claim,
            "apps",
            "web-jetstream",
            &provider,
            "web-jetstream-conn",
            'a'
        )
        .await
        .unwrap());
        let (staged_next_pass, staged_next_user) = {
            let st = store.lock().unwrap();
            let rot = serde_json::from_value::<DynamicObject>(
                st.secrets[&("apps".into(), rotation_secret_name("web-jetstream-conn"))].clone(),
            )
            .unwrap();
            let conn = serde_json::from_value::<DynamicObject>(
                st.secrets[&("apps".into(), "web-jetstream-conn".into())].clone(),
            )
            .unwrap();
            assert_eq!(
                decoded_secret_key(&conn, "pass").unwrap().as_deref(),
                Some("oldpass"),
                "connectionSecret must not flip before NATS verifies the new user"
            );
            (
                decoded_secret_key(&rot, "nextPass").unwrap().unwrap(),
                decoded_secret_key(&rot, "nextUser").unwrap().unwrap(),
            )
        };

        // Pass 2: NATS now Ready -> reuses staged nextPass and flips connectionSecret.
        *nats.fails.lock().unwrap() = false;
        assert!(prepare_nats(
            &ctx,
            &claim,
            "apps",
            "web-jetstream",
            &provider,
            "web-jetstream-conn",
            'a'
        )
        .await
        .unwrap());
        let st = store.lock().unwrap();
        let rot = serde_json::from_value::<DynamicObject>(
            st.secrets[&("apps".into(), rotation_secret_name("web-jetstream-conn"))].clone(),
        )
        .unwrap();
        assert_eq!(
            decoded_secret_key(&rot, "nextPass").unwrap().as_deref(),
            Some(staged_next_pass.as_str()),
            "retry must reuse staged nextPass"
        );
        let conn = serde_json::from_value::<DynamicObject>(
            st.secrets[&("apps".into(), "web-jetstream-conn".into())].clone(),
        )
        .unwrap();
        assert_eq!(
            decoded_secret_key(&conn, "user").unwrap().as_deref(),
            Some(staged_next_user.as_str())
        );
        assert_eq!(
            decoded_secret_key(&conn, "pass").unwrap().as_deref(),
            Some(staged_next_pass.as_str())
        );
    }

    #[tokio::test]
    async fn dragonfly_shared_ro_preserves_scope_and_retry_idempotency() {
        use std::sync::Mutex;

        use crate::redis_client::FakeRedis;

        let enc = |s: &str| base64::engine::general_purpose::STANDARD.encode(s.as_bytes());
        let mut store = mock_rot::Store::default();
        store.secrets.insert(
            ("apps".into(), "ro-cache-conn".into()),
            json!({
                "apiVersion": "v1",
                "kind": "Secret",
                "metadata": { "name": "ro-cache-conn", "namespace": "apps" },
                "data": { "pass": enc("oldro") }
            }),
        );
        store.secrets.insert(
            ("dragonfly-system".into(), dragonfly::admin_secret_name("df-0")),
            json!({
                "apiVersion": "v1",
                "kind": "Secret",
                "metadata": { "name": dragonfly::admin_secret_name("df-0"), "namespace": "dragonfly-system" },
                "data": { "password": enc("adminpw") }
            }),
        );
        let provider: ServiceProvider = serde_json::from_value(json!({
            "apiVersion": "apprafter.io/v1alpha1",
            "kind": "ServiceProvider",
            "metadata": { "name": "redis-df" },
            "spec": { "type": "redis", "backend": "dragonfly", "config": { "namespace": "dragonfly-system" } }
        }))
        .unwrap();
        // Shared Redis consumer claims deliberately omit status.instance and
        // status.dbnum (those belong to the SharedDatabase); rotation resolves
        // them from SharedDatabase.status.
        store.shared_dbs.insert(
            ("apps".into(), "team-cache".into()),
            json!({
                "apiVersion": "apprafter.io/v1alpha1",
                "kind": "SharedDatabase",
                "metadata": { "name": "team-cache", "namespace": "apps" },
                "spec": { "type": "redis", "selector": {} },
                "status": { "ready": true, "instance": "df-0", "dbnum": 2 }
            }),
        );
        let claim: ResourceClaim = serde_json::from_value(json!({
            "apiVersion": "apprafter.io/v1alpha1",
            "kind": "ResourceClaim",
            "metadata": { "name": "ro-cache", "namespace": "apps", "uid": "uid-ro" },
            "spec": { "type": "redis", "sharedRef": "team-cache", "access": "ro", "selector": {} },
            "status": {
                "provider": "redis-df", "ready": true,
                "connectionSecretRef": "ro-cache-conn"
            }
        }))
        .unwrap();

        let store = Arc::new(Mutex::new(store));
        let redis = Arc::new(FakeRedis::default());
        let ctx = mock_rot::ctx_with(store.clone(), redis.clone());

        assert!(
            prepare_dragonfly(&ctx, &claim, "apps", "ro-cache", &provider, "ro-cache-conn")
                .await
                .unwrap()
        );
        let first_rot = serde_json::from_value::<DynamicObject>(
            store.lock().unwrap().secrets[&("apps".into(), rotation_secret_name("ro-cache-conn"))]
                .clone(),
        )
        .unwrap();
        let first_prev = decoded_secret_key(&first_rot, "prevPass").unwrap().unwrap();
        let first_next = decoded_secret_key(&first_rot, "nextPass").unwrap().unwrap();
        assert_eq!(first_prev, "oldro");

        // Second call (retry) must preserve prevPass and nextPass.
        assert!(
            prepare_dragonfly(&ctx, &claim, "apps", "ro-cache", &provider, "ro-cache-conn")
                .await
                .unwrap()
        );
        let second_rot = serde_json::from_value::<DynamicObject>(
            store.lock().unwrap().secrets[&("apps".into(), rotation_secret_name("ro-cache-conn"))]
                .clone(),
        )
        .unwrap();
        assert_eq!(
            decoded_secret_key(&second_rot, "prevPass")
                .unwrap()
                .as_deref(),
            Some("oldro")
        );
        assert_eq!(
            decoded_secret_key(&second_rot, "nextPass")
                .unwrap()
                .as_deref(),
            Some(first_next.as_str())
        );

        {
            let calls = redis.setuser_calls.lock().unwrap();
            let args = &calls[0].1;
            assert!(
                args.iter().any(|a| a == "&shd_apps_team_cache:*"),
                "{args:?}"
            );
            assert!(args.iter().any(|a| a == "-@write"), "{args:?}");
            assert!(args.iter().any(|a| a == "-publish"), "{args:?}");
            assert!(args.iter().any(|a| a == "-spublish"), "{args:?}");
        }

        assert!(
            complete_dragonfly(&ctx, &claim, "apps", "ro-cache", &provider, "ro-cache-conn")
                .await
                .unwrap()
        );
        let complete_args = &redis.setuser_calls.lock().unwrap()[2].1;
        assert!(
            complete_args.iter().any(|a| a == "&shd_apps_team_cache:*"),
            "{complete_args:?}"
        );
        assert!(
            complete_args.iter().any(|a| a == "-publish"),
            "{complete_args:?}"
        );
    }

    #[tokio::test]
    async fn complete_owned_pg_uses_two_pass_gate_before_deleting_secret_or_pruning_role() {
        use std::sync::Mutex;

        use crate::redis_client::FakeRedis;

        let enc = |s: &str| base64::engine::general_purpose::STANDARD.encode(s.as_bytes());
        let owner_role = cnpg::pg_identifier("apps", "web-pg");
        let obj_name = cnpg::k8s_name("apps", "web-pg");
        let slot_a = cnpg::rotation_slot_role(&owner_role, 'a');
        let slot_a_secret = cnpg::rotation_slot_secret_name(&obj_name, 'a');

        let mut store = mock_rot::Store::default();
        store.secrets.insert(
            ("cnpg-system".into(), format!("{obj_name}-pw")),
            json!({ "apiVersion": "v1", "kind": "Secret", "metadata": { "name": format!("{obj_name}-pw"), "namespace": "cnpg-system" }, "data": { "password": enc("pw0") } }),
        );
        store.secrets.insert(
            ("cnpg-system".into(), slot_a_secret.clone()),
            json!({ "apiVersion": "v1", "kind": "Secret", "metadata": { "name": slot_a_secret, "namespace": "cnpg-system" }, "data": { "password": enc("pwa") } }),
        );
        // Stale byStatus.reconciled STILL lists both roles before CNPG sees spec changes.
        store.cnpg_clusters.insert(
            ("cnpg-system".into(), "platform-postgres".into()),
            json!({
                "apiVersion": "postgresql.cnpg.io/v1",
                "kind": "Cluster",
                "metadata": { "name": "platform-postgres", "namespace": "cnpg-system" },
                "spec": {
                    "managed": {
                        "roles": [
                            { "name": owner_role, "ensure": "present", "login": true, "passwordSecret": { "name": format!("{obj_name}-pw") } },
                            { "name": slot_a, "ensure": "present", "login": true, "passwordSecret": { "name": slot_a_secret } }
                        ]
                    }
                },
                "status": {
                    "managedRolesStatus": {
                        "byStatus": { "reconciled": [owner_role, slot_a] }
                    }
                }
            }),
        );
        let provider: ServiceProvider = serde_json::from_value(json!({
            "apiVersion": "apprafter.io/v1alpha1",
            "kind": "ServiceProvider",
            "metadata": { "name": "pg-integrated" },
            "spec": { "type": "pg", "backend": "cloudnative-pg", "config": { "cluster": "platform-postgres", "namespace": "cnpg-system" } }
        }))
        .unwrap();

        let store = Arc::new(Mutex::new(store));
        let ctx = mock_rot::ctx_with(store.clone(), Arc::new(FakeRedis::default()));

        // Legacy pass 1: sets login=false, returns Ok(false), keeps -pw Secret.
        assert!(
            !complete_owned_pg(&ctx, "apps", "web-pg", &provider, None, true)
                .await
                .unwrap()
        );
        assert!(store
            .lock()
            .unwrap()
            .secrets
            .contains_key(&("cnpg-system".into(), format!("{obj_name}-pw"))));

        // Legacy pass 2: while passwordStatus still carries resourceVersion, keep waiting.
        store
            .lock()
            .unwrap()
            .cnpg_clusters
            .get_mut(&("cnpg-system".into(), "platform-postgres".into()))
            .unwrap()["status"]["managedRolesStatus"]["passwordStatus"] = json!({
            owner_role.clone(): { "resourceVersion": "573", "transactionID": 758 },
            slot_a.clone(): { "resourceVersion": "574", "transactionID": 759 },
        });
        assert!(
            !complete_owned_pg(&ctx, "apps", "web-pg", &provider, None, true)
                .await
                .unwrap()
        );
        assert!(store
            .lock()
            .unwrap()
            .secrets
            .contains_key(&("cnpg-system".into(), format!("{obj_name}-pw"))));

        // Legacy pass 3: CNPG 1.31.0 drops resourceVersion while keeping transactionID -> deletes -pw.
        store
            .lock()
            .unwrap()
            .cnpg_clusters
            .get_mut(&("cnpg-system".into(), "platform-postgres".into()))
            .unwrap()["status"]["managedRolesStatus"]["passwordStatus"] = json!({
            owner_role.clone(): { "transactionID": 768 },
            slot_a.clone(): { "resourceVersion": "574", "transactionID": 759 },
        });
        assert!(
            complete_owned_pg(&ctx, "apps", "web-pg", &provider, None, true)
                .await
                .unwrap()
        );
        assert!(!store
            .lock()
            .unwrap()
            .secrets
            .contains_key(&("cnpg-system".into(), format!("{obj_name}-pw"))));

        // Slot-a pass 1: sets ensure=absent, returns Ok(false), keeps slot_a Secret & spec entry.
        assert!(
            !complete_owned_pg(&ctx, "apps", "web-pg", &provider, Some('a'), false)
                .await
                .unwrap()
        );
        assert!(store
            .lock()
            .unwrap()
            .secrets
            .contains_key(&("cnpg-system".into(), slot_a_secret.clone())));

        // Slot-a pass 2: CNPG 1.31.0 keeps passwordStatus[slot_a] (with resourceVersion)
        // even after dropping the role -> reconciled alone prunes entry & deletes Secret.
        assert!(
            complete_owned_pg(&ctx, "apps", "web-pg", &provider, Some('a'), false)
                .await
                .unwrap()
        );
        let st = store.lock().unwrap();
        assert!(!st
            .secrets
            .contains_key(&("cnpg-system".into(), slot_a_secret)));
        let roles = st.cnpg_clusters[&("cnpg-system".into(), "platform-postgres".into())]["spec"]
            ["managed"]["roles"]
            .as_array()
            .unwrap();
        assert!(!roles
            .iter()
            .any(|r| r.get("name").and_then(Value::as_str) == Some(slot_a.as_str())));
    }
}
