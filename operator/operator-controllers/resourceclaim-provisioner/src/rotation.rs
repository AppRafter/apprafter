// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! Zero-downtime per-claim credential rotation (Phase 2.16a, WI-223).
//!
//! State machine per `ResourceClaim`:
//! `Idle -> Preparing -> Rolling -> Completing -> Idle`.
//!
//! - Uses dedicated SSA field manager [`CREDENTIALS_FIELD_MANAGER`] for
//!   `status.credentials` so `FIELD_MANAGER` status writes never prune it.
//! - Pre-2.16a claims (no `status.credentials` yet) are seeded with
//!   `generation: 0`, `phase: "Idle"`, and `lastRotatedAt` from
//!   `connectionSecret.metadata.creationTimestamp` (fallback: claim creation
//!   timestamp or `now`), so existing clusters do not storm-rotate on upgrade.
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

/// Check whether a `Deployment` object has completed rolling the rotated credentials.
pub fn deployment_rollout_complete(dep: &Value) -> bool {
    let replicas = dep
        .pointer("/spec/replicas")
        .and_then(Value::as_i64)
        .unwrap_or(1);
    if replicas == 0 {
        return true;
    }
    let has_hash = dep
        .pointer("/spec/template/metadata/annotations")
        .and_then(|a| a.get(ANN_CLAIM_CREDENTIALS_HASH))
        .and_then(Value::as_str)
        .is_some_and(|s| !s.is_empty());
    if !has_hash {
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

        let seeded = ClaimCredentialsStatus {
            active_slot: None,
            pending_slot: None,
            generation: Some(0),
            phase: Some(PHASE_IDLE.to_string()),
            last_rotated_at: Some(seed_ts.to_string()),
            next_rotation_at: Some(add_secs(seed_ts, policy.interval_secs).to_string()),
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
                            deployment_rollout_complete(&val)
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
    let mut existing = api
        .get(secret_name)
        .await?
        .data
        .get("data")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    for (k, v) in updates {
        let enc = base64::engine::general_purpose::STANDARD.encode(v.as_bytes());
        existing.insert(k, json!(enc));
    }
    let body = json!({
        "apiVersion": "v1",
        "kind": "Secret",
        "metadata": {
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
        },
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

    if is_from_legacy {
        let entry = cnpg::managed_owner_nologin_entry(&owner_role);
        upsert_managed_role_entry(ctx, cnpg_ns, cluster, entry).await?;
        delete_secret_404(ctx, cnpg_ns, &format!("{object_name}-pw")).await?;
        return Ok(true);
    }

    let Some(slot) = outgoing_slot else {
        return Ok(true);
    };
    let old_role = cnpg::rotation_slot_role(&owner_role, slot);
    let old_secret = cnpg::rotation_slot_secret_name(&object_name, slot);
    let absent = cnpg::managed_role_entry_absent(&old_role);
    upsert_managed_role_entry(ctx, cnpg_ns, cluster, absent).await?;

    let cluster_api: Api<DynamicObject> =
        Api::namespaced_with(ctx.client.clone(), cnpg_ns, &cluster_ar());
    let cluster_obj = cluster_api.get(cluster).await?;
    let reconciled = cluster_obj
        .data
        .pointer("/status/managedRolesStatus/byStatus/reconciled")
        .and_then(Value::as_array)
        .is_some_and(|arr| arr.iter().any(|v| v.as_str() == Some(old_role.as_str())));
    if !reconciled {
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

    let access = match claim.spec.access.as_deref() {
        Some("ro") => Access::ReadOnly,
        _ => Access::ReadWrite,
    };
    let password = generate_password();
    let stmts = shared_pg::bind_consumer(ns, shared_name, &database, &slot_role, &password, access);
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

async fn prepare_dragonfly(
    ctx: &Arc<Context>,
    claim: &ResourceClaim,
    ns: &str,
    name: &str,
    provider: &ServiceProvider,
    conn_secret_name: &str,
) -> Result<bool, ReconcileError> {
    let (Some(instance), Some(dbnum)) = (
        claim.status.as_ref().and_then(|s| s.instance.as_deref()),
        claim.status.as_ref().and_then(|s| s.dbnum),
    ) else {
        return Ok(false);
    };
    let cfg = provider.spec.config.clone().unwrap_or_else(|| json!({}));
    let df_ns = cfg
        .pointer("/namespace")
        .and_then(Value::as_str)
        .unwrap_or("dragonfly-system");
    let user = dragonfly::acl_user(ns, name);
    let old_pw = crate::acl_reconcile::read_secret_key(ctx, ns, conn_secret_name, "pass").await?;
    let new_pw = generate_password();

    let mut rot_entries = BTreeMap::new();
    rot_entries.insert("prevPass".into(), old_pw.clone());
    write_rotation_secret(ctx, ns, conn_secret_name, claim, rot_entries).await?;

    let admin_pw = crate::acl_reconcile::read_secret_key(
        ctx,
        df_ns,
        &dragonfly::admin_secret_name(instance),
        "password",
    )
    .await?;
    let addr = dragonfly::instance_addr(instance, df_ns);
    let access = match claim.spec.access.as_deref() {
        Some("ro") => SharedAccess::ReadOnly,
        _ => SharedAccess::ReadWrite,
    };
    let args = dragonfly::acl_setuser_args_reset_passwords(
        &user,
        &[&new_pw, &old_pw],
        dbnum,
        None,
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
    let (Some(instance), Some(dbnum)) = (
        claim.status.as_ref().and_then(|s| s.instance.as_deref()),
        claim.status.as_ref().and_then(|s| s.dbnum),
    ) else {
        return Ok(true);
    };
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
    let access = match claim.spec.access.as_deref() {
        Some("ro") => SharedAccess::ReadOnly,
        _ => SharedAccess::ReadWrite,
    };
    let args = dragonfly::acl_setuser_args_reset_passwords(&user, &[&new_pw], dbnum, None, access);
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
    let old_user = crate::acl_reconcile::read_secret_key(ctx, ns, conn_secret_name, "user")
        .await
        .unwrap_or_else(|_| base_user.clone());
    let old_pass = crate::acl_reconcile::read_secret_key(ctx, ns, conn_secret_name, "pass").await?;
    let new_user = format!("{base_user}_{slot}");
    let new_pass = generate_password();

    // Save outgoing user+pass in companion Secret so reconcile_accounts_secret
    // keeps both valid across any concurrent render during Preparing/Rolling.
    let mut rot_entries = BTreeMap::new();
    rot_entries.insert("prevUser".into(), old_user);
    rot_entries.insert("prevPass".into(), old_pass);
    rot_entries.insert("nextUser".into(), new_user.clone());
    rot_entries.insert("nextPass".into(), new_pass.clone());
    write_rotation_secret(ctx, ns, conn_secret_name, claim, rot_entries).await?;

    let _ = reconcile_accounts_secret(ctx, nats_ns, ceiling_bytes, &size_bytes).await?;

    let host = format!("{NATS_STATEFULSET_NAME}.{nats_ns}.svc");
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
        assert!(deployment_rollout_complete(&zero));

        let no_hash = json!({
            "metadata": { "generation": 2 },
            "spec": { "replicas": 1, "template": { "metadata": { "annotations": {} } } },
            "status": { "observedGeneration": 2, "updatedReplicas": 1, "readyReplicas": 1 }
        });
        assert!(!deployment_rollout_complete(&no_hash));

        let rolling = json!({
            "metadata": { "generation": 3 },
            "spec": { "replicas": 2, "template": { "metadata": { "annotations": { ANN_CLAIM_CREDENTIALS_HASH: "abc" } } } },
            "status": { "observedGeneration": 3, "updatedReplicas": 1, "readyReplicas": 1, "unavailableReplicas": 1 }
        });
        assert!(!deployment_rollout_complete(&rolling));

        let done = json!({
            "metadata": { "generation": 3 },
            "spec": { "replicas": 2, "template": { "metadata": { "annotations": { ANN_CLAIM_CREDENTIALS_HASH: "abc" } } } },
            "status": { "observedGeneration": 3, "updatedReplicas": 2, "readyReplicas": 2, "unavailableReplicas": 0 }
        });
        assert!(deployment_rollout_complete(&done));
    }

    mod mock_rot {
        use super::*;
        use std::sync::Mutex;

        use kube::client::Body;

        use crate::redis_client::FakeRedis;

        #[derive(Default)]
        pub(super) struct Store {
            pub claims: BTreeMap<(String, String), Value>,
            pub secrets: BTreeMap<(String, String), Value>,
            pub providers: BTreeMap<String, Value>,
            pub platform: Option<Value>,
            pub deployments: BTreeMap<(String, String), Value>,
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
                ("GET", ["api", "v1", "namespaces", ns, "secrets", name]) => st
                    .secrets
                    .get(&((*ns).into(), (*name).into()))
                    .cloned()
                    .map(|v| (200, v))
                    .unwrap_or_else(|| not_found(path)),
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
                    "ownerReferences": [{ "apiVersion": "apprafter.io/v1alpha1", "kind": "Application", "name": "web", "uid": "app-uid" }]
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

        // Mark Deployment rolled out -> Completing.
        {
            let mut st = store.lock().unwrap();
            st.deployments
                .get_mut(&("apps".into(), "web".into()))
                .unwrap()["spec"]["template"]["metadata"]["annotations"] =
                json!({ ANN_CLAIM_CREDENTIALS_HASH: "hash-1" });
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
}
