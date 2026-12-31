// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! kube-rs Controller for the v1alpha1 `Application` CRD.
//!
//! v0.1.31 (sub-phase 1.9b) wires the v0.1.30 renderer into
//! `reconcile` via server-side apply with field manager
//! `apprafter-operator` and updates the Application's `status`
//! subresource (phase, observedGeneration, conditions, endpointURL).

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use futures::StreamExt;
use jiff::Timestamp;
use k8s_openapi::api::apps::v1::Deployment;
use k8s_openapi::api::core::v1::{LocalObjectReference, ObjectReference, Pod, Secret, Service};
use k8s_openapi::apimachinery::pkg::apis::meta::v1::OwnerReference;
use kube::api::{Api, ApiResource, DeleteParams, DynamicObject, ListParams, Patch, PatchParams};
use kube::core::GroupVersionKind;
use kube::runtime::controller::{Action, Controller};
use kube::runtime::events::{Event as KubeEvent, EventType, Reporter};
use kube::runtime::watcher;
use kube::{Client, Resource, ResourceExt};
use operator_core::events::ObjectRecorder;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use thiserror::Error;
use tracing::{debug, info, warn};

mod oci_resolve;
mod pull_secret;
use pull_secret::{app_pull_secret_name, pick_pull_credential};

use operator_controllers_sourcecredential::pull_secret_name;
#[cfg(test)]
use operator_core::DiskClaim;
use operator_core::{
    disk_identity_name, image_repo, is_retained_claim_adoption_allowed, resolve_egress_profile,
    retained_claim_snapshot_name, Application, ApplicationBaseSpec, ApplicationCondition,
    ApplicationSpec, ApplicationStatus, ContainerRecommendation, DestructiveChange, EgressProfile,
    EnvValue, Metrics, MigrationPlan, Needs, PendingMigrationStatus, PlatformStack,
    PlatformStackValues, RecommendedResources, ResourceClaim, ResourceClaimJetStream,
    RetainedClaim, SourceCredential, StatusImage, ANN_ADOPTED_RETAINED_CLAIM_UID,
    ANN_APPROVE_MIGRATION, APPLICATION_DELETE_FINALIZER, COND_IMAGE_RESOLVED,
    COND_MIGRATION_PENDING, COND_PUBLIC_ROUTE_READY, COND_RESOURCE_CLAIM_PENDING,
    COND_WORKLOAD_HEALTHY, PHASE_AWAITING_MIGRATION_APPROVAL, PHASE_AWAITING_RESOURCE_CLAIM,
    PHASE_DEGRADED, PHASE_ENV_SECRET_MISSING, PHASE_INVALID_EFFECTIVE_SPEC, PHASE_PROGRESSING,
    REASON_WORKLOAD_PROGRESSING,
};
// 2.16b-sc: the app-scope migration state machine now lives in
// `operator-core::migration_state` (hoisted verbatim, zero behavior change)
// so the SourceCredential controller can call the identical decision table.
use operator_core::migration_state::{decide, plan_state, plan_state_no_change, MigrationDecision};
// 2.16b Task 11: the app-scope migration classifier is now WIRED into
// `reconcile_application`'s state machine (was a deferred "feature flag"
// import through B.1.77). `detect_destructive` diffs the effective spec
// against the stamped `status.lastAppliedSpec` baseline; `create_plan_for`
// builds the gating MigrationPlan in the app's own namespace.
use operator_controllers_migration::ApplicationMigrationStrategy;
use operator_rendering::{
    default_target, effective_spec, owner_reference, render_application_for_env, ConnectionTarget,
    DiskMount,
};

/// Resource kind label used for every metric tagged with `kind`.
const KIND: &str = "Application";

/// SSA field manager. Each apply / status-patch tags the fields it
/// owns under this name, so future controllers (e.g. operators
/// extending Applications) can co-own without conflicts.
pub const FIELD_MANAGER: &str = "apprafter-operator";

/// Field manager for `status.recentProblems` and NOTHING else (2.22h / D16).
///
/// Dedicated for the reason `SIZE_FIELD_MANAGER` is: server-side apply
/// replaces a manager's owned field-set on every apply, so a partial body
/// under [`FIELD_MANAGER`] would prune the rest of the status. Measured on a
/// live apiserver with this repository's own CRD: the two managers coexist,
/// the whole-status apply leaves `recentProblems` alone, and a problems
/// refresh leaves the operator's fields alone.
///
/// **Nothing else may ever be written under this manager.**
pub const PROBLEM_FIELD_MANAGER: &str = "apprafter-problems";

/// `reportingController` stamped on the Kubernetes Events this controller
/// publishes (2.16b `SoftDestructiveChange`). Mirrors the pattern in the
/// scheduler / provisioner / platform-stack controllers.
const EVENT_REPORTER_CONTROLLER: &str = "apprafter-application-controller";

/// Minimum interval between registry HEAD probes for the SAME tag
/// (2.4h Fix 1 / ADR 0040). The controller reconciles on a 60s requeue
/// AND on `.owns(ResourceClaim)` / `.owns(Deployment)` watch events, so
/// without this throttle it would issue a registry HEAD on every step.
/// Mirrors `MIN_OCI_POLL_INTERVAL_SECS` in the PlatformController. A tag
/// change or an elapsed interval re-arms resolution; intermediate
/// reconciles reuse the cached `status.image.resolved`.
const MIN_IMAGE_RESOLVE_INTERVAL_SECS: i64 = 60;

/// Annotation on the rendered Deployment naming the image reference, as the
/// spec wrote it, that its container's digest was rendered for (ADR 0040,
/// amended 2026-09-23). A failed lookup keeps that digest when the spec
/// still names the same reference (`running_digest_for`).
///
/// It rides the same server-side apply as the image, so the two can never
/// disagree. `status.image` can: it is written at the END of a reconcile, so
/// a reconcile that applies a moved tag's Deployment and then fails leaves it
/// naming the build from before the move. It sits on the Deployment's own
/// metadata, not the pod template, so writing or changing it rolls nothing.
pub const ANN_IMAGE_REF: &str = "apprafter.io/image-ref";

/// Per-controller reconcile context.
pub struct Context {
    pub client: Client,
    pub metrics: Arc<Metrics>,
    /// HTTP seam for the 2.4h OCI tag→digest resolution. A single
    /// `ReqwestHttp` built at startup and reused — its inner
    /// `reqwest::Client` pools connections across reconciles. A trait object
    /// so the reconcile-level tests can stand a scripted registry here.
    pub oci_http: Arc<dyn oci_resolve::RegistryHttp + Send + Sync>,
    /// Whether the `ciliumnetworkpolicies.cilium.io` CRD is served on this
    /// cluster (2.10 / ADR 0045). Probed ONCE at operator startup (see
    /// `apprafter-operator`'s `cilium_available`) and stored here so the
    /// reconcile loop can gate the egress-CNP SSA apply: e2e / kindnet
    /// clusters have no Cilium, and applying a `CiliumNetworkPolicy` there
    /// 404s every reconcile. When `false`, the controller renders the CNP
    /// the same way but skips the apply.
    pub cilium_available: bool,
    /// Whether the `httproutes.gateway.networking.k8s.io` CRD is served on this
    /// cluster (1.83b). Probed ONCE at startup; gates the HTTPRoute SSA apply +
    /// prune (a non-Gateway-API cluster renders the route but skips the apply).
    pub gateway_api_available: bool,
    /// Whether the `verticalpodautoscalers.autoscaling.k8s.io` CRD is served on
    /// this cluster (2.16e / ADR 0054). Gates the VPA SSA apply + prune + status
    /// mirror. Seeded by a startup probe but **lazily re-probed** in the
    /// reconcile while `false` (see [`vpa_crd_served`]): the startup probe can
    /// LOSE the race with the VPA component's CRD install — sync-wave ordering
    /// does not serialise the operator's startup vs the CRD apply (observed the
    /// operator probing ~0.06s BEFORE the CRD landed), which would otherwise
    /// silently disable VPA for the operator's lifetime. Latches `true` once the
    /// CRD is served; an `AtomicBool` so the re-probe result survives across
    /// reconciles without a per-reconcile probe once served.
    pub vpa_available: std::sync::Arc<std::sync::atomic::AtomicBool>,
    /// Whether this cluster's Kubernetes can actuate an in-place pod resize
    /// at all (2.22d / D10). Probed ONCE at startup from the apiserver
    /// version.
    ///
    /// In-place resize is a Kubernetes feature, not a VPA one, and the
    /// platform does not pin a Kubernetes version — `build_k3s_user_data`
    /// installs the stable channel with no `INSTALL_K3S_VERSION`. It works
    /// today by upstream default rather than by anything we arrange, so a
    /// cluster below the threshold would leave `updateMode: InPlace` doing
    /// nothing, forever, with every gate green. That is the exact shape of
    /// the defect this probe exists to make loud.
    pub in_place_resize_supported: bool,
    /// Undesigned reconcile failures, kept in memory until the next reconcile
    /// flushes them onto the object (2.22h / D16).
    ///
    /// Shared rather than per-reconcile because `error_policy` — which is
    /// SYNCHRONOUS and cannot await — records into it, and the async reconcile
    /// reads it back on its next pass.
    pub problems: Arc<operator_core::problems::ProblemLedger>,
    /// Retention policy for the ledger above. Both knobs are pinned by env
    /// (`APPRAFTER_PROBLEM_TTL_SECS`, `APPRAFTER_PROBLEM_REFRESH_FLOOR_SECS`)
    /// so a walk can prove ageing and accumulation without waiting an hour and
    /// a quarter respectively.
    pub problem_tuning: operator_core::problems::ProblemTuning,
}

#[derive(Debug, Error)]
pub enum ReconcileError {
    #[error("kube-rs error: {0}")]
    Kube(#[from] kube::Error),

    #[error("serde_json error: {0}")]
    Serde(#[from] serde_json::Error),

    /// 2.16b Task 11: an Application without a `metadata.uid` reached the
    /// MigrationPlan-creation path. The uid is required for the plan's
    /// controller `ownerReference` (so the plan cascades on Application
    /// delete); the apiserver always assigns one, so this is defensive —
    /// surface it rather than emit an owner-less plan.
    #[error("Application {0} has no metadata.uid; cannot own a MigrationPlan")]
    MissingUid(String),

    /// WI-400: the reconcile ran past its deadline and was abandoned at its
    /// next `.await` (see [`operator_core::deadline::within`]). Without one,
    /// a call that never answers holds this Application, and every trigger
    /// kube-runtime queues behind it, until the client's 295s read timeout,
    /// with nothing in status, Events or the log.
    #[error(transparent)]
    TimedOut(#[from] operator_core::deadline::ReconcileTimedOut),
}

/// How long one Application reconcile may run before it is abandoned (WI-400).
///
/// kube-runtime runs at most one reconcile per object and holds every later
/// trigger for that object until the running one returns, so a call that
/// never answers freezes the Application: no status, no Event, no log line.
/// The client's 295s read timeout (`CLIENT_READ_TIMEOUT` in
/// `apprafter-operator`) bounds only a socket that goes silent; this bounds
/// the whole pass.
///
/// Why 120s. A plain Application costs about 10 sequential apiserver round
/// trips and a public one with Cilium, Gateway API, VPA and two claims about
/// 20, plus one Secret GET per `secret:` env reference. At most one registry
/// resolve per pass adds up to three sends of at most 10s each
/// (`oci_resolve::ReqwestHttp`). After a worst-case registry pass that
/// leaves 90s, about 1s per call for 90 calls. That budget is per slot: it
/// holds because [`RECONCILE_CONCURRENCY`] caps how many passes share the
/// apiserver at once, so only a degraded apiserver trips it. Without the cap
/// every call slows with the size of the herd, and no constant is enough
/// (see there). Do not go much lower: the 60s image-resolve throttle
/// (`MIN_IMAGE_RESOLVE_INTERVAL_SECS`) is persisted only by the final status
/// write, so a deadline that keeps cutting a slow but working pass re-polls
/// the registry every time and never completes. A stall reaches
/// `status.recentProblems` as `ReconcileTimedOut` about 150s after it starts:
/// the deadline, the 30s error requeue, then the next pass's flush.
pub const RECONCILE_DEADLINE: Duration = Duration::from_secs(120);

/// At most this many Application reconciles run at once (WI-400).
///
/// kube-runtime's default is unbounded, and [`RECONCILE_DEADLINE`] makes that
/// a livelock: after the initial list, or on any synchronised requeue, every
/// Application reconciles at once, each call's latency grows with the number
/// in flight, they all reach the deadline together, the fixed 30s error
/// requeue puts them back in step, and the only lasting progress (the final
/// status stamp) is written last, so none ever completes. A longer deadline
/// only moves the herd size at which that starts.
///
/// With a bound, kube-runtime creates the reconcile future only when a slot
/// is free (`Runner`, kube-runtime's `controller/runner.rs`), so the deadline
/// measures one pass's own execution, not its wait in the queue. The
/// apiserver, not the slot count, sets throughput, so the bound costs little:
/// at about 100 requests/s, 16 passes of 20 calls take about 3s each and a
/// 500-Application herd drains in about 100s.
///
/// The trade-off: 16 Applications that stall on every pass can hold every
/// slot for 120s of every 150s (the deadline, then the 30s error requeue),
/// and the rest reconcile only in the gaps. An apiserver stall is
/// cluster-wide anyway, and without the bound it would stall the rest too.
pub const RECONCILE_CONCURRENCY: u16 = 16;

/// Faster polling interval while a workload Deployment has 0 ready replicas
/// and is still starting (`PHASE_PROGRESSING`, WI-295). `.owns(Deployment)`
/// already wakes immediately on Deployment status updates; this acts as a bound.
const PROGRESSING_REQUEUE: Duration = Duration::from_secs(10);

/// Spawn the Application Controller. Watches `apprafter.io/v1alpha1`
/// `Application` resources cluster-wide and reconciles them through
/// [`reconcile`], at most [`RECONCILE_CONCURRENCY`] at once, each abandoned
/// at [`RECONCILE_DEADLINE`]. Errors from individual reconcile calls, the
/// deadline included, go through [`error_policy`].
pub async fn run(
    client: Client,
    metrics: Arc<Metrics>,
    cilium_available: bool,
    gateway_api_available: bool,
    vpa_available: std::sync::Arc<std::sync::atomic::AtomicBool>,
    in_place_resize_supported: bool,
    problem_tuning: operator_core::problems::ProblemTuning,
) -> Result<(), ReconcileError> {
    let apps: Api<Application> = Api::all(client.clone());
    // Watch child Deployments so rollout/readiness transitions wake the owning
    // Application immediately (WI-295).
    let deployments: Api<Deployment> = Api::all(client.clone());
    // 2.4d: watch child ResourceClaims so the provisioner flipping a
    // claim ready re-enqueues the owning Application immediately
    // (resume from the AwaitingResourceClaim pause). Clone the client
    // BEFORE it moves into Context.
    let claims: Api<ResourceClaim> = Api::all(client.clone());
    // 2.16b (R3-mn-a): watch the app-scope MigrationPlan children so a plan
    // reaching `completed` (Task 8: a same-ns child with a controlling
    // ownerRef → the Application) re-fires the owning Application reconcile
    // IMMEDIATELY (instant consume → ConsumeApply), instead of waiting for
    // the 30s paused-arm requeue. Mirrors the `.owns(claims)` shape below.
    let plans: Api<MigrationPlan> = Api::all(client.clone());
    // WI-239: delete plans carry no ownerReference (so GC does not drop them
    // while the Application is terminating), so watch them explicitly by label
    // and map back to the target Application.
    let delete_plans: Api<MigrationPlan> = Api::all(client.clone());
    let context = Arc::new(Context {
        client,
        metrics,
        oci_http: Arc::new(oci_resolve::ReqwestHttp::new()),
        cilium_available,
        gateway_api_available,
        vpa_available,
        in_place_resize_supported,
        problems: Arc::new(operator_core::problems::ProblemLedger::new()),
        problem_tuning,
    });

    Controller::new(apps, watcher::Config::default())
        .with_config(
            kube::runtime::controller::Config::default().concurrency(RECONCILE_CONCURRENCY),
        )
        .owns(deployments, watcher::Config::default())
        .owns(claims, watcher::Config::default())
        .owns(plans, watcher::Config::default())
        .watches(delete_plans, watcher::Config::default(), |plan| {
            let is_delete_plan = plan
                .metadata
                .labels
                .as_ref()
                .and_then(|l| l.get("apprafter.io/lifecycle"))
                .map(String::as_str)
                == Some("application-delete");
            if !is_delete_plan || plan.spec.scope.type_ != "application" {
                return None;
            }
            let app_scope = plan.spec.scope.application.as_ref()?;
            Some(
                kube::runtime::reflector::ObjectRef::<Application>::new(&app_scope.ref_.name)
                    .within(&app_scope.ref_.namespace),
            )
        })
        // WI-400: never the bare `reconcile`; see `reconcile_with_deadline`.
        .run(reconcile_with_deadline, error_policy, context)
        .for_each(|res| async move {
            match res {
                Ok((obj_ref, _action)) => {
                    debug!(?obj_ref, "controller step ok");
                }
                Err(err) => {
                    warn!(%err, "controller step error");
                }
            }
        })
        .await;
    Ok(())
}

/// The reconcile [`run`] hands the controller: [`reconcile`], abandoned at
/// [`RECONCILE_DEADLINE`] (WI-400).
///
/// Expiry comes back as [`ReconcileError::TimedOut`], so it takes the path
/// every other failure takes: [`error_policy`] logs it, records
/// `ReconcileTimedOut` for `status.recentProblems`, counts it and requeues,
/// and the triggers kube-runtime held behind the stalled pass are released.
/// Abandoning a pass at any `.await` leaves nothing the next pass cannot
/// repair: every step is one idempotent server-side apply, a 404-tolerant
/// delete or a read, and the next pass starts by reading what is there. What
/// can be lost is observational only: a pass cut between the status stamp
/// and its `SoftDestructiveChange` Event drops that Event, and one cut
/// inside the re-gate signal repeats it. A plan apply the apiserver commits
/// after the pass was abandoned can leave a second, later-stamped
/// MigrationPlan for the same key. `pick_any_key_plan` takes the first match
/// and `ConsumeApply` deletes every key plan, so it is repaired, but the plan
/// named in status may change once.
///
/// A named fn rather than a closure at the `.run(..)` site, so the wiring is
/// testable: the deadline tests drive THIS function, and if `run` stopped
/// calling it, it would be dead code, which clippy's `-D warnings` rejects.
pub(crate) async fn reconcile_with_deadline(
    app: Arc<Application>,
    ctx: Arc<Context>,
) -> Result<Action, ReconcileError> {
    operator_core::deadline::within(RECONCILE_DEADLINE, reconcile(app, ctx)).await
}

/// Reconcile fn — renders the Application, applies the children
/// via SSA, updates the Application status. Returns Action::requeue
/// 60s on success.
///
/// **Pause gate (B.1.77 / ADR 0027).** Before patching any child
/// resource, the reconciler checks for an unsealed MigrationPlan
/// gating this Application + environment pair. If one exists,
/// the reconciler:
///
///   * skips Deployment / Service / HTTPRoute patches — child
///     resources keep running the previously-deployed spec;
///   * writes `status.phase = AwaitingMigrationApproval` plus
///     a `MigrationPending=True` condition naming the gating
///     plan;
///   * requeues in 30s so a phase change on the plan is picked
///     up promptly.
///
/// "Unsealed" = phase is empty / `pending-approval` / `approved`
/// / `executing` / `failed`. Plans in `completed` or `rejected`
/// no longer gate (user has either accepted the change or
/// reverted the source).
///
/// **Detection.** Live (2.16b, v0.2.34): the reconcile diffs the effective
/// spec (`detect_all`) against `status.lastAppliedSpec` and creates a
/// gating MigrationPlan when a destructive change is detected.
pub async fn reconcile(app: Arc<Application>, ctx: Arc<Context>) -> Result<Action, ReconcileError> {
    let name = app.name_any();
    let namespace = app.namespace().unwrap_or_default();
    let _timer = ctx
        .metrics
        .reconcile_duration
        .with_label_values(&[KIND])
        .start_timer();

    let recent_rate =
        ctx.metrics
            .record_reconcile_object(KIND, &namespace, &name, jiff::Timestamp::now());
    if recent_rate > operator_core::metrics::RECONCILE_SPIN_THRESHOLD_PER_MIN
        && (recent_rate == operator_core::metrics::RECONCILE_SPIN_THRESHOLD_PER_MIN + 1
            || recent_rate.is_multiple_of(20))
    {
        warn!(
            %name, %namespace,
            reconciles_per_min = recent_rate,
            "high reconcile frequency detected on Application"
        );
    }
    debug!(%name, %namespace, env = ?app.spec.environment, "reconciling Application");

    let pp = PatchParams::apply(FIELD_MANAGER).force();

    // Deletion gate (1.79c walk-fix #4, extended by WI-239). Once the
    // Application carries a `deletionTimestamp`, never re-apply children.
    // Applications that carry `apprafter.io/application-delete` (stamped only
    // when effective `needs` is non-empty) pause deletion behind an
    // ownerRef-less `data-migration` MigrationPlan until approved and completed.
    if is_deletion_marked(&app) {
        if has_delete_finalizer(&app) {
            return reconcile_deleting_application(&app, &ctx, &namespace, &name, &pp).await;
        }
        info!(%name, %namespace, "Application is being deleted; skipping reconcile");
        // Stop tracking a dying object, or its ledger entry would live as long
        // as the operator does.
        ctx.problems.evict(&namespace, &name);
        return Ok(Action::await_change());
    }

    // 2.22h / D16: record what went wrong LAST time, before doing anything
    // that can fail this time. Best-effort by construction — it returns `()`,
    // so it cannot be `?`-ed and cannot freeze the reconcile.
    flush_problems(&ctx, &app).await;

    // ---- 2.16b Task 11: app-scope migration state machine ----
    // Wired at the former B.1.77 pause-gate site: runs BEFORE the 2.4d
    // needs gate + the render, so a destructive edit pauses the app
    // before any child is re-applied. The machine is a pure function of
    // "did we detect a destructive change vs the stamped baseline?" ×
    // the live plan's `PlanState` (see `decide`); this block only does
    // the async I/O each arm dictates.
    //
    // The (app, env) key + a fresh plan name. `env` is the app's active
    // environment (`spec.environment`) or the empty string for the
    // base/default env — the same value `create_plan_for` / the plan
    // scope carry, and a wildcard-compatible key for the
    // `spec.environment.as_deref()` (None) search below.
    let env_owned = app.spec.environment.clone().unwrap_or_default();
    let env = env_owned.as_str();
    let key: PlanKey = (name.clone(), env_owned.clone());

    // 1. Effective diff, EACH SIDE UNDER ITS OWN ENVIRONMENT (H4/R2-M2).
    // A missing baseline (never applied yet, or a pre-2.16b app) does
    // NOT gate — detection is skipped and the render stamps the first
    // baseline below.
    //
    // 2.16c (R4-M6): the effective spec (base ⊕ pinned env) may be invalid —
    // e.g. an env-only `expose` override with no `port` and no `base.expose`
    // to inherit from. An invalid spec can't be rendered, so it applies
    // NOTHING: we surface `Ready=False/InvalidEffectiveSpec` and requeue
    // BEFORE the detection, plan, needs-claim, and render steps below. This
    // is a defense-in-depth terminal state — the webhook should reject it at
    // admission — so a 60s requeue (not a fast retry) is appropriate.
    let new_eff = match effective_spec(&app, app.spec.environment.as_deref()) {
        Ok(e) => e,
        Err(e) => {
            info!(
                %name, %namespace, error = %e,
                "effective spec is invalid — setting Ready=False/InvalidEffectiveSpec, applying nothing"
            );
            let status = build_invalid_effective_spec_status(&app, &e.to_string());
            apply_status_if_changed(&ctx.client, &app, &namespace, &name, &status, &pp).await?;
            ctx.metrics
                .reconcile_total
                .with_label_values(&[KIND, &namespace, "paused"])
                .inc();
            return Ok(Action::requeue(Duration::from_secs(60)));
        }
    };
    let has_needs_early = new_eff.needs.as_ref().is_some_and(|n| !n.is_empty());
    let app_uid_early = app.metadata.uid.clone().unwrap_or_default();
    if has_needs_early && !has_delete_finalizer(&app) {
        let mut finalizers = app.metadata.finalizers.clone().unwrap_or_default();
        finalizers.push(APPLICATION_DELETE_FINALIZER.to_string());
        set_application_finalizers(&ctx.client, &namespace, &name, finalizers).await?;
    }

    let baseline_spec = app
        .status
        .as_ref()
        .and_then(|s| s.last_applied_spec.clone());
    let (mut candidates, _baseline_primary, soft_notes) =
        detect_changes_against_baseline(&app, baseline_spec.as_ref(), &new_eff);

    // 2. Find the (at most one) key-matching plan of ANY phase and bucket
    // it against the change. `find_any_key_plan` (no blocking filter) is
    // load-bearing: the state machine must SEE a `completed` plan (→
    // ConsumeApply) and a `rejected`/relic plan (→ cleanup), not just live
    // gating ones.
    let plan = find_any_key_plan(
        &ctx.client,
        &name,
        &namespace,
        app.spec.environment.as_deref(),
    )
    .await?;

    // WI-239: check owned needs against existing RetainedClaim snapshots in
    // `apprafter-system`, EVEN when `baseline_spec` is None (newly created
    // same-name Application with a new UID). When `has_needs_early` is false,
    // makes zero RetainedClaim GETs.
    let mut adopted_uids: BTreeMap<String, String> = BTreeMap::new();
    if has_needs_early {
        let (adopt_candidates, uids) = detect_retained_claim_adoptions(
            &ctx.client,
            &namespace,
            &name,
            &app_uid_early,
            &new_eff,
        )
        .await?;
        adopted_uids = uids;
        candidates.extend(adopt_candidates);
    }

    // Combined-edit crash-safety (WI-239): if a completed plan approved a
    // `retained-claim-adopt` change whose RetainedClaim snapshot is already
    // gone because the provisioner finished adoption before `lastAppliedSpec`
    // stamped, keep that satisfied change in `candidates` so `plan_state`
    // matches the approved hash instead of re-gating.
    if let Some(ref p) = plan {
        let phase = p.status.as_ref().and_then(|s| s.phase.as_deref());
        if phase == Some("completed") {
            let claim_api: Api<ResourceClaim> = Api::namespaced(ctx.client.clone(), &namespace);
            if let Some(plan_changes) = p.spec.changes.as_ref() {
                for ch in plan_changes {
                    if ch.trigger != "retained-claim-adopt" {
                        continue;
                    }
                    if candidates
                        .iter()
                        .any(|c| c.trigger_type == ch.trigger && c.field == ch.field)
                    {
                        continue;
                    }
                    if let Some(cname) = claim_name_for_needs_field(&name, &ch.field) {
                        if let Ok(Some(live)) = claim_api.get_opt(&cname).await {
                            let stamped = live
                                .metadata
                                .annotations
                                .as_ref()
                                .and_then(|a| a.get(ANN_ADOPTED_RETAINED_CLAIM_UID))
                                .is_some_and(|v| !v.is_empty());
                            if stamped {
                                candidates.push(DestructiveChange {
                                    trigger_type: ch.trigger.clone(),
                                    field: ch.field.clone(),
                                    from: ch.from.clone(),
                                    to: ch.to.clone(),
                                    classification: ch.classification.clone(),
                                });
                            }
                        }
                    }
                }
            }
        }
    }

    candidates.sort_by(|a, b| {
        operator_core::migration::classification_severity(&b.classification)
            .cmp(&operator_core::migration::classification_severity(
                &a.classification,
            ))
            .then(a.trigger_type.cmp(&b.trigger_type))
            .then(a.field.cmp(&b.field))
    });
    let change = candidates.first().cloned();
    let state = match &change {
        Some(c) => plan_state(plan.as_ref(), c, &candidates),
        None => plan_state_no_change(plan.as_ref()),
    };

    // 3. Decide + act. The render arms (`Render` / `ConsumeApply` /
    // `DeleteThenRender`) fall through to the 2.4d needs gate + render
    // below and ALWAYS stamp the baseline after a successful apply; the
    // paused arms write a paused status and return here. `consume_plan`
    // names the plan to delete AFTER the render+stamp (crash-ordering:
    // render → stamp → delete) — set only by `ConsumeApply`.
    let mut consume_plan: Option<String> = None;
    let approval_ann = pending_approval_annotation(&app);
    match decide(change.is_some(), state) {
        MigrationDecision::Render => {
            // No change + no plan → render normally and stamp the
            // (possibly first) baseline below.
            if let Some(stale) = approval_ann {
                debug!(%name, %namespace, stale_plan = %stale, "clearing stale approve-migration annotation");
                if let Err(e) =
                    clear_approve_migration_annotation(&ctx.client, &namespace, &name).await
                {
                    warn!(%name, %namespace, error = %e, "could not clear stale approve-migration annotation");
                }
            }
        }
        MigrationDecision::CreatePlan => {
            let change = change.expect("CreatePlan implies a detected change");
            if let Some(stale) = approval_ann {
                debug!(%name, %namespace, stale_plan = %stale, "clearing pre-existing approve-migration annotation before creating new plan");
                if let Err(e) =
                    clear_approve_migration_annotation(&ctx.client, &namespace, &name).await
                {
                    warn!(%name, %namespace, error = %e, "could not clear pre-existing approve-migration annotation");
                }
            }
            // 2.16b S1.2 / S-4: hand the FULL candidate set to create_plan_for
            // so spec.changes[] rolls up every op and the approval hash covers
            // them all. `candidates` is non-empty here (CreatePlan implies a
            // detected change → detect_all returned >=1).
            let mp = ApplicationMigrationStrategy::create_plan_for(
                &candidates,
                &plan_name(&name, env, jiff::Timestamp::now()),
                &namespace,
                &name,
                env,
                app_uid_or(&app)?,
            );
            let plan_name = mp.name_any();
            let old_digest = baseline_spec
                .as_ref()
                .map(|b| effective_spec_digest(&effective_baseline(b)))
                .unwrap_or_default();
            let new_digest = effective_spec_digest(&new_eff);
            let triggers: Vec<String> = candidates
                .iter()
                .map(|c| format!("{}:{}", c.trigger_type, c.field))
                .collect();
            info!(
                %name, %namespace, plan = %plan_name, trigger = %change.trigger_type,
                old_digest = %old_digest, new_digest = %new_digest,
                candidates = %triggers.join(","),
                "destructive change detected — creating gating MigrationPlan"
            );
            ssa_apply_plan(&ctx.client, &namespace, &mp, &pp).await?;
            let status = build_paused_status(
                &app,
                &namespace,
                &plan_name,
                Some(pending_migration_summary(&mp)),
            );
            apply_status_if_changed(&ctx.client, &app, &namespace, &name, &status, &pp).await?;
            ctx.metrics
                .reconcile_total
                .with_label_values(&[KIND, &namespace, "paused"])
                .inc();
            return Ok(Action::requeue(Duration::from_secs(30)));
        }
        MigrationDecision::NoOp => {
            // Change + a matching blocking plan already gates → stay
            // paused, do not re-apply children.
            let plan_name = plan.as_ref().map(|p| p.name_any()).unwrap_or_default();
            let plan_phase = plan
                .as_ref()
                .and_then(|p| p.status.as_ref())
                .and_then(|s| s.phase.as_deref())
                .unwrap_or("pending-approval");
            let mut requeue = Duration::from_secs(30);
            if let Some(ann_plan) = approval_ann {
                if !plan_name.is_empty()
                    && ann_plan == plan_name
                    && plan_phase == "pending-approval"
                {
                    approve_migration_plan_status(&ctx.client, &namespace, &plan_name).await?;
                    if let Err(e) =
                        clear_approve_migration_annotation(&ctx.client, &namespace, &name).await
                    {
                        warn!(%name, %namespace, error = %e, "could not clear approve-migration annotation");
                    }
                    info!(
                        %name, %namespace, plan = %plan_name,
                        "approved pending MigrationPlan via Application annotation"
                    );
                    requeue = Duration::from_secs(2);
                } else {
                    debug!(
                        %name, %namespace, ann_plan = %ann_plan, active_plan = %plan_name, %plan_phase,
                        "clearing stale approve-migration annotation"
                    );
                    if let Err(e) =
                        clear_approve_migration_annotation(&ctx.client, &namespace, &name).await
                    {
                        warn!(%name, %namespace, error = %e, "could not clear stale approve-migration annotation");
                    }
                }
            }
            debug!(
                %name, %namespace, plan = %plan_name,
                "destructive change already gated by a matching MigrationPlan — staying paused"
            );
            let status = build_paused_status(
                &app,
                &namespace,
                &plan_name,
                plan.as_ref().map(pending_migration_summary),
            );
            apply_status_if_changed(&ctx.client, &app, &namespace, &name, &status, &pp).await?;
            ctx.metrics
                .reconcile_total
                .with_label_values(&[KIND, &namespace, "paused"])
                .inc();
            return Ok(Action::requeue(requeue));
        }
        MigrationDecision::DeleteThenCreate => {
            if let Some(stale) = approval_ann {
                debug!(%name, %namespace, stale_plan = %stale, "clearing pre-existing approve-migration annotation before superseding plan");
                if let Err(e) =
                    clear_approve_migration_annotation(&ctx.client, &namespace, &name).await
                {
                    warn!(%name, %namespace, error = %e, "could not clear stale approve-migration annotation");
                }
            }
            // The lingering plan gates a DIFFERENT change (stale gate /
            // relic) → delete every key plan, then create the right one.
            let change = change.expect("DeleteThenCreate implies a detected change");
            // 2.16b-sec N-3: BEFORE the delete, if the lingering plan is a
            // COMPLETED, trigger-matching plan (so `plan_state` demoted it to
            // a Relic ONLY on an approval-hash failure — the S-4 drift or a
            // hashless/forged plan), surface the re-gate to the USER via a
            // Warning Event on both the Application and the plan, + a metric.
            // Without this the only signal is an operator-log `warn!`, which a
            // managed-plan user cannot see — externally it looks like "I
            // approved, and it asks again" with no reason. Emitted while the
            // plan object is still live (its `object_ref` targets a real
            // object) and best-effort (never blocks the re-gate).
            if let Some(relic) = plan.as_ref() {
                if is_hash_regate(relic, &change) {
                    let reason = regate_reason(relic);
                    warn!(
                        %name, %namespace, plan = %relic.name_any(), reason = reason.as_reason(),
                        "re-gating an approved-but-hash-failed MigrationPlan — emitting user-facing Warning Event"
                    );
                    emit_regate_signal(&ctx, &app, relic, reason).await;
                }
            }
            delete_all_key_plans_except(&ctx.client, &namespace, &key, None).await?;
            // 2.16b S1.2 / S-4: full candidate set → rollup + all-candidate
            // approval hash (same as the CreatePlan arm).
            let mp = ApplicationMigrationStrategy::create_plan_for(
                &candidates,
                &plan_name(&name, env, jiff::Timestamp::now()),
                &namespace,
                &name,
                env,
                app_uid_or(&app)?,
            );
            let plan_name = mp.name_any();
            let old_digest = baseline_spec
                .as_ref()
                .map(|b| effective_spec_digest(&effective_baseline(b)))
                .unwrap_or_default();
            let new_digest = effective_spec_digest(&new_eff);
            let triggers: Vec<String> = candidates
                .iter()
                .map(|c| format!("{}:{}", c.trigger_type, c.field))
                .collect();
            info!(
                %name, %namespace, plan = %plan_name, trigger = %change.trigger_type,
                old_digest = %old_digest, new_digest = %new_digest,
                candidates = %triggers.join(","),
                "superseding stale/relic MigrationPlan with a fresh gating plan"
            );
            ssa_apply_plan(&ctx.client, &namespace, &mp, &pp).await?;
            let status = build_paused_status(
                &app,
                &namespace,
                &plan_name,
                Some(pending_migration_summary(&mp)),
            );
            apply_status_if_changed(&ctx.client, &app, &namespace, &name, &status, &pp).await?;
            ctx.metrics
                .reconcile_total
                .with_label_values(&[KIND, &namespace, "paused"])
                .inc();
            return Ok(Action::requeue(Duration::from_secs(30)));
        }
        MigrationDecision::ConsumeApply => {
            if let Some(stale) = approval_ann {
                debug!(%name, %namespace, stale_plan = %stale, "clearing consumed approve-migration annotation");
                if let Err(e) =
                    clear_approve_migration_annotation(&ctx.client, &namespace, &name).await
                {
                    warn!(%name, %namespace, error = %e, "could not clear stale approve-migration annotation");
                }
            }
            // The change's plan completed → consume the migration
            // result: render + stamp, THEN delete the plan (crash
            // ordering: a crash after stamp re-enters as
            // detect=None×completed → DeleteThenRender cleanup; a crash
            // before stamp re-enters as Some×completed-match → idempotent
            // re-apply).
            consume_plan = plan.as_ref().and_then(|p| p.metadata.name.clone());
            info!(
                %name, %namespace, plan = ?consume_plan,
                "MigrationPlan completed — consuming result and applying children"
            );
        }
        MigrationDecision::DeleteThenRender => {
            if let Some(stale) = approval_ann {
                debug!(%name, %namespace, stale_plan = %stale, "clearing stale approve-migration annotation");
                if let Err(e) =
                    clear_approve_migration_annotation(&ctx.client, &namespace, &name).await
                {
                    warn!(%name, %namespace, error = %e, "could not clear stale approve-migration annotation");
                }
            }
            // No change but a plan lingers → delete the stale plan(s),
            // then render normally and re-stamp the baseline below.
            info!(
                %name, %namespace,
                "no destructive change but a stale MigrationPlan lingers — cleaning up before render"
            );
            delete_all_key_plans_except(&ctx.client, &namespace, &key, None).await?;
        }
        MigrationDecision::BlockFailed => {
            if let Some(stale) = approval_ann {
                debug!(%name, %namespace, stale_plan = %stale, "clearing stale approve-migration annotation on failed plan");
                if let Err(e) =
                    clear_approve_migration_annotation(&ctx.client, &namespace, &name).await
                {
                    warn!(%name, %namespace, error = %e, "could not clear stale approve-migration annotation");
                }
            }
            // The change's plan is `failed` → keep gating; surface a
            // `MigrationFailed=True` condition requiring manual delete.
            let plan_name = plan.as_ref().map(|p| p.name_any()).unwrap_or_default();
            warn!(
                %name, %namespace, plan = %plan_name,
                "gating MigrationPlan is in phase=failed — staying paused, manual delete required"
            );
            let status = build_migration_failed_status(&app, &plan_name);
            apply_status_if_changed(&ctx.client, &app, &namespace, &name, &status, &pp).await?;
            ctx.metrics
                .reconcile_total
                .with_label_values(&[KIND, &namespace, "paused"])
                .inc();
            return Ok(Action::requeue(Duration::from_secs(30)));
        }
    }

    // ---- 2.4d: generate ResourceClaims for needs, pause until ready ----
    // Runs AFTER the migration gate, BEFORE the render. Generates one
    // child ResourceClaim per `needs` entry (SSA, owner-ref → this
    // Application for cascade) writing spec+metadata only — never
    // status (the scheduler owns status.provider/Scheduled, the
    // provisioner owns status.ready/connectionSecretRef/Ready). Pauses
    // in `AwaitingResourceClaim` until every claim reports
    // status.ready + connectionSecretRef; the `.owns(ResourceClaim)`
    // watch re-enqueues this Application the moment the provisioner
    // flips one ready. DSN injection into the Deployment is 2.4e — on
    // resume the Deployment renders WITHOUT DATABASE_URL until then.
    // 2.4e: resolved `needs-type → connectionSecretRef` map, threaded
    // into the render so a ready needs.pg workload gets DATABASE_URL
    // injected. Built from the SAME `current` ready claims the gate
    // below validated, AFTER the gate passes — so it is empty unless
    // execution falls through to the render (all claims ready).
    let mut needs_secrets: BTreeMap<(String, Option<String>), String> = BTreeMap::new();
    let mut disk_mounts: Vec<DiskMount> = Vec::new();
    let mut credentials_hash: Option<String> = None;
    // Reuses the SAME (app, env) inputs the migration gate validated above at
    // step 1 — `effective_spec` is a pure function, so an `Ok` there implies an
    // `Ok` here. The invalid-spec early return above is the single guard;
    // `expect` documents that invariant rather than re-handling it.
    let effective = effective_spec(&app, app.spec.environment.as_deref())
        .expect("effective_spec validated at the migration gate (step 1) — Ok is invariant here");
    let has_needs = effective.needs.as_ref().is_some_and(|n| !n.is_empty());
    let app_uid = app.metadata.uid.clone().unwrap_or_default();

    // The desired claim set, hoisted OUT of the `has_needs` arm below so the
    // prune that follows can see it even when it is empty.
    let mut payloads = if has_needs {
        generate_resource_claims(&effective, &name, &app_uid, &namespace)
    } else {
        Vec::new()
    };

    // WI-239: stamp operator-authorized adoption UIDs on claims after the
    // `retained-claim-adopt` MigrationPlan gate has passed.
    for (claim_name, payload) in &mut payloads {
        if let Some(rc_uid) = adopted_uids.get(claim_name).filter(|s| !s.is_empty()) {
            let meta = payload
                .as_object_mut()
                .and_then(|o| o.get_mut("metadata"))
                .and_then(Value::as_object_mut);
            if let Some(meta) = meta {
                let anns = meta
                    .entry("annotations")
                    .or_insert_with(|| json!({}))
                    .as_object_mut();
                if let Some(anns) = anns {
                    anns.insert(ANN_ADOPTED_RETAINED_CLAIM_UID.to_string(), json!(rc_uid));
                }
            }
        }
    }

    // ---- 2.22b (D4): delete the claims this Application no longer declares ----
    //
    // Placed here for three reasons, each of which a more obvious position
    // gets wrong:
    //
    //  * OUTSIDE the `has_needs` arm. That arm is gated on the NEW spec, so
    //    removing the LAST need skips it wholesale and any `else` inside it
    //    never runs — which is why "a third prune arm in the same shape as
    //    `prune_http_route`" does not work here.
    //  * BEFORE the readiness gate below. That gate returns early while any
    //    remaining claim is unready; an orphan behind it would wait for a
    //    sibling it has nothing to do with.
    //  * AFTER the migration gate at step 1, which returns early while a plan
    //    is pending. `needs-removal` is a detected, `data-migration`-classified
    //    trigger, so by the time execution is here the removal has been
    //    approved. Nothing is destroyed on an unapproved edit.
    //
    // The delete is what starts the documented retention path: the apiserver
    // stamps a deletionTimestamp, the provisioner finalizer snapshots a
    // RetainedClaim, and the seven-day clock begins. Until now nothing deleted,
    // so none of that ever ran for a removed need.
    let desired: std::collections::BTreeSet<String> =
        payloads.iter().map(|(n, _)| n.clone()).collect();
    prune_orphaned_claims(
        &ctx.client,
        &namespace,
        &app_uid,
        &desired,
        &ctx.problems,
        &name,
    )
    .await?;

    // WI-239: strip `apprafter.io/application-delete` once effective `needs` is
    // empty AND the migration gate + orphan prune have passed.
    if !has_needs && has_delete_finalizer(&app) {
        let remaining: Vec<String> = app
            .metadata
            .finalizers
            .clone()
            .unwrap_or_default()
            .into_iter()
            .filter(|f| f != APPLICATION_DELETE_FINALIZER)
            .collect();
        set_application_finalizers(&ctx.client, &namespace, &name, remaining).await?;
    }

    if has_needs {
        let claim_api: Api<ResourceClaim> = Api::namespaced(ctx.client.clone(), &namespace);
        for (claim_name, payload) in &payloads {
            claim_api
                .patch(claim_name, &pp, &Patch::Apply(payload))
                .await?;
        }
        // Re-fetch to read provisioner-written status.
        let mut current = Vec::with_capacity(payloads.len());
        for (claim_name, _) in &payloads {
            if let Ok(c) = claim_api.get(claim_name).await {
                current.push(c);
            }
        }
        let unready = unready_claim_names(&current);
        if !unready.is_empty() || current.len() != payloads.len() {
            let names = if unready.is_empty() {
                payloads.iter().map(|(n, _)| n.clone()).collect()
            } else {
                unready
            };
            let status = build_resource_claim_paused_status(&app, &names);
            apply_status_if_changed(&ctx.client, &app, &namespace, &name, &status, &pp).await?;
            ctx.metrics
                .reconcile_total
                .with_label_values(&[KIND, &namespace, "paused"])
                .inc();
            return Ok(Action::requeue(Duration::from_secs(30)));
        }
        // Gate passed — every claim is ready with a connection Secret.
        // Resolve the SAME `current` claims into the DSN map for render.
        needs_secrets = resolve_needs_secrets(&current);
        disk_mounts = resolve_disk_mounts(&effective, &name, &current);
        // WI-223: stamp pod-template annotation only when at least one claim
        // has rotated (`generation > 0`), preventing spurious rollouts on upgrade.
        credentials_hash = claim_credentials_hash(&current);
    }

    // ---- 2.12e (ADR 0046 Decision #4): env secret-ref existence check ----
    // After the claim gate (all claim Secrets guaranteed ready), verify every
    // `env` `secret` ref points at an existing Secret+key in the app namespace.
    // Claim refs and literals are skipped — they're either gated already or have
    // no Secret dependency. If any secret ref is unresolvable, set
    // `Ready=False/EnvSecretMissing` and requeue in 30s. Do NOT render or apply
    // children in this case — the missing Secret may not exist yet / ever.
    // 2.22c (D6): the digest of the resolved `secret:` material, computed in
    // the same pass that validates the refs. `None` when the app binds no
    // secret refs, or when any ref is unresolved (a partial configuration has
    // no meaningful digest and would otherwise churn the drift boundary).
    let mut env_config_now: Option<(String, Timestamp)> = None;
    if let Some(env) = effective.env.as_ref() {
        let (missing, digest) = check_env_secret_refs(env, &ctx.client, &namespace).await?;
        // Capture the observation timestamp immediately after reading the
        // Secrets and strictly BEFORE `apply_deployment` below, so any pod
        // spawned by this reconcile cannot start in an earlier whole second
        // than `status.envConfig.changedAt` and get stuck showing `← old config`.
        env_config_now = digest.map(|d| (d, jiff::Timestamp::now()));
        if !missing.is_empty() {
            info!(
                %name, %namespace,
                missing = ?missing,
                "env secret refs unresolved — setting Ready=False/EnvSecretMissing"
            );
            let status = build_env_secret_missing_status(&app, &missing);
            apply_status_if_changed(&ctx.client, &app, &namespace, &name, &status, &pp).await?;
            ctx.metrics
                .reconcile_total
                .with_label_values(&[KIND, &namespace, "paused"])
                .inc();
            return Ok(Action::requeue(Duration::from_secs(30)));
        }
    }

    // ---- 2.4h-d (ADR 0040): resolve base.image's tag → registry digest ----
    // so a moved tag auto-rolls the Deployment. Best-effort: ANY failure
    // (registry unreachable, missing credential, malformed reference)
    // sets ImageResolved=False and NEVER blocks the rollout. It keeps
    // rendering the digest the running Deployment was rendered with for the
    // same reference, or failing that the one `status.image` recorded for
    // it, and the verbatim tag only when there is neither
    // (`resolution_outcome`, WI-381) — so a registry blip is a condition, not
    // a rollout. `imagePolicy.resolve: "off"` skips the poll entirely — no
    // I/O, no ImageResolved condition.
    //
    // 2.4h Fix 1 (C): list SourceCredentials ONCE here and thread the
    // result into both the resolution auth-pick AND `attach_pull_secret`
    // below — the old code listed twice per reconcile. Best-effort
    // (`unwrap_or_default`): a cred-list failure must not break resolution
    // nor block the rollout, so it degrades to an empty list (anonymous
    // resolve + no pull-secret attach, retried next reconcile).
    let source_creds = list_source_credentials(&ctx.client)
        .await
        .unwrap_or_default();

    let mut image_status: Option<StatusImage> = None;
    let mut image_resolved_cond: Option<ImageResolvedState> = None;
    // ADR 0059: is this application held at a digest by `app rollback`?
    // Evaluated before resolution, because the pinned arm must not traverse
    // any code path that can yield `None` — the renderer falls back to the
    // verbatim TAG on `None`, so a "resolve then override" shape would
    // silently un-pin during a registry outage and re-expose the bad build.
    let pin = read_pin(&app, &effective);
    let prior_image_owned = app.status.as_ref().and_then(|s| s.image.clone());
    let resolved_image: Option<String> = match (&pin, effective.image.as_deref()) {
        (Some(Ok(pinned)), tag) => {
            // `resolvedAt` deliberately unset: `should_resolve_image` re-arms
            // on an absent timestamp, so an un-pin resumes tag-following on
            // the very next reconcile rather than up to a minute later.
            image_status = Some(StatusImage {
                tag: tag.map(str::to_string),
                resolved: Some(pinned.clone()),
                resolved_at: None,
                // A hold must never rewrite history.
                previous: prior_image_owned.as_ref().and_then(|p| p.previous.clone()),
                pinned: Some(operator_core::StatusImagePin {
                    resolved: Some(pinned.clone()),
                    at: pin_placed_at(&app),
                }),
            });
            image_resolved_cond = Some(ImageResolvedState::Pinned {
                digest: pinned.clone(),
                tag: tag.unwrap_or("its tag").to_string(),
                app: name.clone(),
            });
            ctx.metrics
                .image_resolve_total
                .with_label_values(&["pinned"])
                .inc();
            Some(pinned.clone())
        }
        (Some(Err(reject)), Some(tag)) if image_resolution_enabled(&effective) => {
            // The pin is present but not honourable. Fall through to normal
            // resolution — never freeze the reconcile (the ADR 0048
            // anchor-403 rule) — but say so loudly, and do NOT mark the
            // application pinned: claiming a pin that is not in effect is
            // exactly the assertion that passes in the degenerate case.
            warn!(app = %name, reason = %reject, "image pin rejected; still following the tag");
            let prior_image = prior_image_owned.as_ref();
            let auth = match pick_pull_credential(tag, &source_creds) {
                Some(cred) => read_cred_auth(&ctx.client, cred, tag).await,
                None => oci_resolve::RegistryAuth::Anonymous,
            };
            let attempt = oci_resolve::resolve_digest(ctx.oci_http.as_ref(), tag, &auth).await;
            let running = running_on_failure(&ctx.client, &namespace, &name, &attempt).await?;
            let outcome = resolution_outcome(
                prior_image,
                running.as_ref(),
                tag,
                attempt,
                jiff::Timestamp::now(),
            );
            if let Some(error) = &outcome.failure {
                // The condition is spent on the rejected pin, the louder of
                // the two; the registry failure still must not roll the app.
                warn!(
                    image = tag, %error, kept = ?outcome.rendered,
                    "image digest resolution failed"
                );
            }
            image_status = Some(outcome.status);
            image_resolved_cond = Some(ImageResolvedState::PinRejected {
                why: reject.clone(),
                tag: tag.to_string(),
            });
            ctx.metrics
                .image_resolve_total
                .with_label_values(&["pin_rejected"])
                .inc();
            outcome.rendered
        }
        (_, Some(tag)) if image_resolution_enabled(&effective) => {
            // 2.4h Fix 1 (A): throttle the registry HEAD. The controller
            // reconciles on a 60s requeue AND on child-watch events, so a
            // HEAD per reconcile would hammer the registry. Skip the poll
            // when the prior status.image already resolved THIS tag within
            // the throttle window — reuse the cached digest and carry the
            // prior status (resolvedAt) forward unchanged.
            let prior_image = app.status.as_ref().and_then(|s| s.image.as_ref());
            if !should_resolve_image(
                prior_image,
                tag,
                jiff::Timestamp::now(),
                MIN_IMAGE_RESOLVE_INTERVAL_SECS,
            ) {
                let prior = prior_image.expect("should_resolve_image=false implies Some(prior)");
                // Whole-struct clone, which is what carries `previous`
                // forward untouched. Rebuilding the struct field-by-field
                // here would silently drop the rollback target every time
                // the throttle served a cached digest (ADR 0059).
                image_status = Some(prior.clone());
                image_resolved_cond = Some(ImageResolvedState::Resolved);
                ctx.metrics
                    .image_resolve_total
                    .with_label_values(&["cached"])
                    .inc();
                prior.resolved.clone()
            } else {
                let auth = match pick_pull_credential(tag, &source_creds) {
                    Some(cred) => read_cred_auth(&ctx.client, cred, tag).await,
                    None => oci_resolve::RegistryAuth::Anonymous,
                };
                let attempt = oci_resolve::resolve_digest(ctx.oci_http.as_ref(), tag, &auth).await;
                let running = running_on_failure(&ctx.client, &namespace, &name, &attempt).await?;
                let outcome = resolution_outcome(
                    prior_image,
                    running.as_ref(),
                    tag,
                    attempt,
                    jiff::Timestamp::now(),
                );
                image_resolved_cond = Some(match &outcome.failure {
                    None => {
                        ctx.metrics
                            .image_resolve_total
                            .with_label_values(&["ok"])
                            .inc();
                        ImageResolvedState::Resolved
                    }
                    Some(error) => {
                        match &outcome.rendered {
                            Some(kept) => warn!(
                                image = tag, %error, %kept,
                                "image digest resolution failed; keeping the digest last rendered for this tag"
                            ),
                            None => warn!(
                                image = tag, %error,
                                "image digest resolution failed; nothing resolved for this tag yet, rendering it as written"
                            ),
                        }
                        ctx.metrics
                            .image_resolve_total
                            .with_label_values(&["failed"])
                            .inc();
                        ImageResolvedState::ResolveFailed {
                            error: error.clone(),
                            kept: outcome.rendered.clone(),
                        }
                    }
                });
                image_status = Some(outcome.status);
                outcome.rendered
            }
        }
        // No image, or `resolve: off` — render the verbatim reference,
        // emit no ImageResolved condition.
        //
        // ADR 0059: keep the retained rollback target even here. `status.image`
        // is written whole under one forced field manager, so leaving
        // `image_status` at `None` PRUNES the field — and toggling
        // `imagePolicy.resolve: off` and back on would silently destroy the
        // history. Only `previous` survives: `resolved` must not claim a digest
        // when the verbatim tag is what got rendered.
        _ => {
            if let Some(prev) = prior_image_owned.as_ref().and_then(|p| p.previous.clone()) {
                image_status = Some(StatusImage {
                    tag: effective.image.clone(),
                    resolved: None,
                    resolved_at: None,
                    previous: Some(prev),
                    pinned: None,
                });
            }
            None
        }
    };

    // ---- 2.10 (ADR 0045): resolve the egress CNP render inputs ----
    // The cluster-wide profile from the singleton PlatformStack (absent /
    // unreadable → the documented `Internet` default) and the static
    // connection-target catalog (namespace overrides from
    // ServiceProvider.spec.config — an empty map + the static defaults at
    // launch). The catalog covers ONLY the effective needs' network types
    // (disk entries carry no target). Both are threaded into the pure
    // renderer, which emits the CNP into `rendered.network_policy`; the
    // controller SSA-applies it below ONLY when Cilium is present.
    let egress_profile = read_egress_profile(&ctx.client).await;
    let service_types: Vec<String> = effective
        .needs
        .as_ref()
        .map(|n| {
            n.entries()
                .into_iter()
                .filter(|(_, entry)| entry.disk.is_none())
                .map(|(ty, _)| ty)
                .collect()
        })
        .unwrap_or_default();
    let needs_targets = resolve_needs_targets(&service_types, &BTreeMap::new());

    // ---- 2.16e (ADR 0054): resolve the VPA autoscale config ----
    // Best-effort read from the singleton PlatformStack (absent / unreadable →
    // compiled-in defaults: Full, 25m/32Mi min, 1/512Mi max). Never writes spec.
    let autoscale = read_autoscale_config(&ctx.client).await;

    let mut rendered = render_application_for_env(
        &app,
        app.spec.environment.as_deref(),
        if needs_secrets.is_empty() {
            None
        } else {
            Some(&needs_secrets)
        },
        resolved_image.as_deref(),
        if disk_mounts.is_empty() {
            None
        } else {
            Some(&disk_mounts)
        },
        egress_profile,
        Some(&needs_targets),
        Some(&autoscale),
    )
    // The renderer folds the SAME (app, env) effective spec the migration gate
    // (step 1) already validated to `Ok`; the only `EffectiveSpecError` it can
    // raise is the invalid-effective-spec case guarded there. `expect`
    // documents that invariant — the invalid-spec path never reaches here.
    .expect(
        "effective_spec validated at the migration gate (step 1) — render Ok is invariant here",
    );

    // ADR 0040 (amended 2026-09-23): record, in the same apply as the image,
    // which reference the rendered digest stands for. A later failed lookup
    // keeps that digest for as long as the spec names the same reference.
    if let (Some(_), Some(reference)) = (resolved_image.as_deref(), effective.image.as_deref()) {
        stamp_image_ref(&mut rendered.deployment, reference);
    }

    // Seam A (1.79c S3): if a SourceCredential covers this image's
    // registry, project its derived pull-secret into the workload
    // namespace and attach it to the Deployment's imagePullSecrets.
    // Threads the single hoisted `source_creds` list (Fix 1 (C)).
    attach_pull_secret(
        &ctx.client,
        &namespace,
        &mut rendered.deployment,
        &source_creds,
        &app,
    )
    .await?;

    if let Some(hash) = credentials_hash.as_deref() {
        stamp_claim_credentials_hash(&mut rendered.deployment, hash);
    }

    let applied_deployment =
        apply_deployment(&ctx.client, &namespace, &rendered.deployment, &pp).await?;

    if let Some(service) = &rendered.service {
        apply_service(&ctx.client, &namespace, service, &pp).await?;
    } else {
        // 2.22b (D12): the app dropped `expose`, so the Service it rendered
        // must go. It never did: 1.83b's design doc asserted "same prune
        // discipline the Service already follows", the implementer found that
        // false and recorded it in `prune_http_route`'s own doc comment — "the
        // Service has no analogous prune" — and shipped the route arm alone.
        // `delete` on services has been in the RBAC the whole time.
        //
        // A singleton at a name derived from the app's, so the fixed-name
        // shape is right here; claims needed the desired-set diff above only
        // because their names are data-dependent.
        prune_service(&ctx.client, &namespace, &name).await?;
    }

    // 2.10 (ADR 0045): SSA-apply the per-Application egress CNP — but ONLY
    // when Cilium is present. The probe ran once at startup; on a
    // non-Cilium cluster (e2e / kindnet) the `ciliumnetworkpolicies.cilium.io`
    // CRD is unserved and the apply would 404 every reconcile. The CNP
    // carries the SAME Application ownerRef the Deployment/Service do, so it
    // cascades on Application delete.
    if ctx.cilium_available {
        if let Some(cnp) = rendered.network_policy.take() {
            let owner = owner_reference(&app);
            apply_network_policy(&ctx.client, &namespace, &owner, cnp).await?;
        } else {
            // 2.22b (D12): defensive rather than reachable today — the
            // controller always threads `needs_targets`, so this arm belongs
            // to the bare `render_application` entry point used by tests. It
            // exists so the table of "children that disappear when
            // undeclared" has no remaining blank, which is how the other two
            // gaps survived.
            prune_network_policy(&ctx.client, &namespace, &name).await?;
        }
    } else {
        debug!(
            %name, %namespace,
            "Cilium not detected on this cluster; skipping egress CiliumNetworkPolicy apply"
        );
    }

    // 1.83b: SSA-apply the per-Application HTTPRoute when the app is public —
    // but ONLY when the Gateway-API CRDs are served (the probe ran once at
    // startup; a non-Gateway-API cluster would 404). When NOT public (or
    // unset) PRUNE any stale route (the app flipped public → internal). The
    // route carries the SAME Application ownerRef → cascades on app delete.
    if ctx.gateway_api_available {
        if let Some(route) = rendered.httproute.take() {
            let owner = owner_reference(&app);
            apply_http_route(&ctx.client, &namespace, &owner, route).await?;
        } else {
            prune_http_route(&ctx.client, &namespace, &name).await?;
        }
    }

    // 2.16e (ADR 0054): SSA-apply the per-Application VPA — but ONLY when the
    // VPA CRD is served. LAZILY re-probe while `false` (the startup probe can
    // lose the race with the VPA component's CRD install → VPA silently off for
    // the operator's lifetime otherwise); latch `true` once served so we stop
    // probing. When NOT a managed env (renderer emits no VPA) PRUNE any stale
    // VPA (pro-mode / explicit resources). The VPA carries the SAME Application
    // ownerRef → cascades on app delete.
    let vpa_available = if ctx.vpa_available.load(std::sync::atomic::Ordering::Relaxed) {
        true
    } else if vpa_crd_served(&ctx.client).await {
        ctx.vpa_available
            .store(true, std::sync::atomic::Ordering::Relaxed);
        true
    } else {
        false
    };
    let vpa_applied = if vpa_available {
        if let Some(vpa) = rendered.vpa.take() {
            let owner = owner_reference(&app);
            apply_vpa(&ctx.client, &namespace, &owner, vpa).await?;
            true
        } else {
            prune_vpa(&ctx.client, &namespace, &name).await?;
            false
        }
    } else {
        false
    };

    // 1.83b: a public app's endpoint is its public HTTPS URL (the first
    // hostname); otherwise the internal cluster-DNS Service URL.
    let public_hostnames: Vec<String> = effective
        .expose
        .as_ref()
        .filter(|e| e.network.as_deref() == Some("public"))
        .and_then(|e| e.hostname.as_ref())
        .map(|h| h.as_slice_vec())
        .unwrap_or_default();
    let endpoint_url = if let Some(first) = public_hostnames.first() {
        Some(format!("https://{first}/"))
    } else {
        rendered
            .service
            .as_ref()
            .and_then(|s| s.metadata.name.as_deref())
            .map(|svc_name| cluster_internal_endpoint_url(svc_name, &namespace, 80))
    };

    // Preserve lastTransitionTime if the previous Ready condition
    // already had the same `status` value — per k8s convention the
    // timestamp moves only when `status` transitions. Without this,
    // each reconcile bumps the timestamp → status diff → watch
    // event on our own write → fresh reconcile → hot loop spinning
    // the operator's CPU.
    let previous_conditions = app
        .status
        .as_ref()
        .and_then(|s| s.conditions.as_deref())
        .unwrap_or(&[]);

    // Inspect live Deployment + Pod health when the applied Deployment is not
    // yet 100% ready (WI-295). Steady-state healthy workloads do 0 pod-list
    // calls; crashing/pull-failing workloads with 0 ready replicas surface as
    // `phase = Degraded` + `WorkloadHealthy=False` + `recentProblems` ledger.
    let inspected_pods = match applied_deployment.as_ref() {
        Some(dep) if needs_pod_inspection(dep) => {
            list_deployment_pods(&ctx.client, &namespace, &name).await
        }
        _ => Vec::new(),
    };
    let workload_health = applied_deployment
        .as_ref()
        .map(|dep| assess_workload_health(dep, &inspected_pods))
        .unwrap_or(WorkloadHealth::Ready);
    let (phase, ready_cond, requeue_after) = match &workload_health {
        WorkloadHealth::Ready | WorkloadHealth::ScaledToZero => (
            "Ready",
            ready_condition(
                "True",
                "ReconcileSucceeded",
                "Reconcile completed; child Deployment and Service applied.",
                previous_conditions,
            ),
            Duration::from_secs(60),
        ),
        WorkloadHealth::Progressing { message, .. } => (
            PHASE_PROGRESSING,
            ready_condition(
                "False",
                REASON_WORKLOAD_PROGRESSING,
                message,
                previous_conditions,
            ),
            PROGRESSING_REQUEUE,
        ),
        WorkloadHealth::Degraded {
            ready_replicas,
            reason,
            message,
            ..
        } => {
            ctx.problems
                .record(&namespace, &name, reason, message, jiff::Timestamp::now());
            flush_problems(&ctx, &app).await;
            if *ready_replicas == 0 {
                (
                    PHASE_DEGRADED,
                    ready_condition("False", reason, message, previous_conditions),
                    Duration::from_secs(60),
                )
            } else {
                (
                    "Ready",
                    ready_condition(
                        "True",
                        "ReconcileSucceeded",
                        "Reconcile completed; child Deployment and Service applied.",
                        previous_conditions,
                    ),
                    Duration::from_secs(60),
                )
            }
        }
    };

    let mut conditions = vec![ready_cond];
    conditions.push(workload_healthy_condition(
        &workload_health,
        previous_conditions,
    ));
    // 2.4h-d: emit ImageResolved only when resolution actually ran
    // (`imagePolicy.resolve` != "off" and an image is set). `resolve: off`
    // leaves both `image_resolved_cond` and `image_status` None → no
    // condition, no status.image.
    if let Some(state) = &image_resolved_cond {
        conditions.push(image_resolved_condition(state, previous_conditions));
    }
    // 1.83b: soft PublicRouteReady condition for a public app — zone coverage
    // + the route's own Accepted/ResolvedRefs. NEVER gates Ready; the route is
    // always emitted regardless of the verdict.
    if !public_hostnames.is_empty() {
        let allowed_domains = read_allowed_domains(&ctx.client).await;
        let route_status = if ctx.gateway_api_available {
            read_http_route_status(&ctx.client, &namespace, &name).await
        } else {
            None
        };
        conditions.push(public_route_ready_condition(
            &public_hostnames,
            &allowed_domains,
            route_status.as_ref(),
            previous_conditions,
        ));
    }
    let mut status = build_status(&app, phase, conditions, endpoint_url);
    status.image = image_status;

    // 2.22c (D6): record the resolved-config digest, and move `changedAt`
    // ONLY when the digest itself moved. That is what makes the field usable
    // as a drift boundary — `app status` compares it against each pod's
    // startTime, so a pod that began before the last change is running an
    // older configuration. Stamping the time on every reconcile would make
    // every pod look stale a minute after it started.
    if let Some((digest, observed_at)) = env_config_now {
        let previous = existing_env_config(&app);
        let deployment_created_at = applied_deployment
            .as_ref()
            .and_then(|d| d.metadata.creation_timestamp.as_ref())
            .map(operator_core::k8s_time::from_time);
        status.env_config = Some(resolve_env_config_status(
            previous.as_ref(),
            digest,
            observed_at,
            deployment_created_at,
        ));
    }

    // 2.16e (ADR 0054): if the VPA is available AND we applied one for this
    // reconcile, GET the live VPA CR and mirror its recommendation into the
    // status. A missing or not-yet-populated VPA is OK (best-effort read; the
    // recommendation is advisory). Flows into the SINGLE apply_status below —
    // no second status patch.
    if vpa_available && vpa_applied {
        let vpa_api = Api::<DynamicObject>::namespaced_with(
            ctx.client.clone(),
            &namespace,
            &vpa_api_resource(),
        );
        if let Ok(Some(live_vpa)) = vpa_api.get_opt(&name).await {
            // 2.22d (D10): in observe-only mode nothing is applied BY DESIGN,
            // so there is no block to report — `platform autoscale show`
            // already says why. Reporting "not applied" here would dress a
            // deliberate setting up as a fault, and the unsupported-Kubernetes
            // message would be an outright wrong diagnosis.
            let observe_only = live_vpa
                .data
                .pointer("/spec/updatePolicy/updateMode")
                .and_then(Value::as_str)
                == Some("Off");
            let blocked = if observe_only {
                None
            } else {
                resize_block(
                    &ctx.client,
                    &namespace,
                    &name,
                    ctx.in_place_resize_supported,
                )
                .await
            };
            status.recommended_resources = map_vpa_recommendation(&live_vpa.data, blocked);
        }
    }

    // 2.16b Task 11: stamp `status.lastAppliedSpec = spec` (the RAW current
    // spec) after the successful render+apply. Only the render arms
    // (`Render` / `ConsumeApply` / `DeleteThenRender`) reach here — every
    // paused arm returned early above — so an unconditional stamp is
    // correct: a gated app never reaches this line and keeps its prior
    // baseline. The classifier diffs the next reconcile's effective spec
    // against this baseline. Folding the stamp into THIS status write means
    // the child apply (above) precedes the stamp — satisfying the
    // crash-order render → stamp → delete for `ConsumeApply`. A crash before
    // this write re-enters as an idempotent re-apply of the same spec.
    status = with_stamped_baseline(status, &app.spec);
    apply_status_if_changed(&ctx.client, &app, &namespace, &name, &status, &pp).await?;

    // 2.16b (R3-mn-d): a non-gated but SOFT-destructive edit rolled through —
    // publish ONE `SoftDestructiveChange` Event on the Application so
    // operators notice. `soft_notes` is populated ONLY on the `change.is_none()`
    // path (see the diff block above), so reaching here with a non-empty list
    // means a soft-destructive, un-gated edit was applied. Best-effort: a
    // publish failure is logged, never fatal.
    if !soft_notes.is_empty() {
        // 2.16b S7.1: derive the stable trigger label per note and count each
        // in `apprafter_soft_destructive_total{trigger,namespace}` — so every
        // soft op is individually observable even though ONE aggregate Event
        // is published. The Event severity ESCALATES to `Warning` if ANY note
        // is one of the remaining disruption-prone ops
        // (env-literal removal, scale-down); otherwise it
        // stays `Normal`. Keeping a single event (vs one-per-note) avoids
        // Event-spam on a multi-op edit while the metric carries the detail.
        let mut event_type = EventType::Normal;
        for soft_note in &soft_notes {
            let trigger = soft_note_trigger(soft_note);
            ctx.metrics
                .soft_destructive_total
                .with_label_values(&[trigger, &namespace])
                .inc();
            if soft_event_type(trigger) == EventType::Warning {
                event_type = EventType::Warning;
            }
        }
        let note = format!(
            "soft-destructive changes applied (not gated): {}",
            soft_notes.join("; ")
        );
        let recorder = build_recorder(&ctx.client, &app);
        let ev = KubeEvent {
            type_: event_type,
            reason: "SoftDestructiveChange".into(),
            note: Some(note),
            action: "Reconcile".into(),
            secondary: None,
        };
        if let Err(e) = recorder.publish(ev).await {
            warn!(%name, %namespace, error = %e, "failed to publish SoftDestructiveChange event (continuing)");
        }
    }

    // 2.16b Task 11: `ConsumeApply` — delete the completed plan AFTER the
    // render + baseline stamp landed (crash-order render → stamp → delete).
    // A crash between the stamp and this delete re-enters as
    // detect=None × completed-plan → `DeleteThenRender`, which cleans the
    // relic up; so the delete is safe to be the last step. Best-effort
    // (404-tolerant) via `delete_all_key_plans_except`.
    if let Some(plan_to_delete) = &consume_plan {
        delete_all_key_plans_except(
            &ctx.client,
            &namespace,
            &key,
            // keep = None → delete every key plan incl. the consumed one.
            None,
        )
        .await?;
        info!(%name, %namespace, plan = %plan_to_delete, "consumed MigrationPlan deleted after apply");
    }

    ctx.metrics
        .reconcile_total
        .with_label_values(&[KIND, &namespace, "ok"])
        .inc();
    Ok(Action::requeue(requeue_after))
}

/// Classify a reconcile error into a low-cardinality reason (2.22h / D16).
///
/// Low-cardinality on purpose: the reason is the DEDUP KEY, so anything
/// derived from the message would make every tick a new problem and turn the
/// surface into the firehose it exists to replace.
///
/// Every variant is named, with no `_` arm: a catch-all is how a new variant
/// gets filed as `ReconcileFailed` without anyone deciding it should be, and
/// with the variants listed the compiler asks instead.
pub(crate) fn reconcile_problem_reason(err: &ReconcileError) -> &'static str {
    match err {
        ReconcileError::Kube(kube::Error::Api(e)) => match e.code {
            401 | 403 => "ReconcileForbidden",
            404 => "ReconcileNotFound",
            409 => "ReconcileConflict",
            422 => "ReconcileInvalid",
            _ => "ReconcileFailed",
        },
        // WI-400: a stall, not a failure the apiserver reported, and
        // `app status` must be able to tell the two apart.
        ReconcileError::TimedOut(_) => "ReconcileTimedOut",
        ReconcileError::Kube(_) | ReconcileError::Serde(_) | ReconcileError::MissingUid(_) => {
            "ReconcileFailed"
        }
    }
}

/// Write the ledger's problems onto the object, and age out the ones that
/// stopped (2.22h / D16).
///
/// Returns `()`, not `Result`, so it is structurally impossible to `?` — a
/// decorative write must never be able to freeze the reconcile it rides on,
/// which is the ADR 0048 anchor-403 lesson and, note, one of the four
/// incidents this feature exists to have caught.
///
/// # Why it runs at the TOP of the reconcile
///
/// The failures this surfaces are precisely the ones that abort the reconcile
/// before its own status write. A flush on the success path would therefore
/// never run for the object that needs it. The cost is that the surface lags
/// the failure by one requeue interval — acceptable for a repeating failure,
/// which is the class this is for.
async fn flush_problems(ctx: &Context, app: &Application) {
    let Some(namespace) = app.namespace() else {
        return;
    };
    let name = app.name_any();
    let now = jiff::Timestamp::now();

    let written: Vec<operator_core::problems::RecentProblem> = app
        .status
        .as_ref()
        .map(|s| s.recent_problems.clone())
        .unwrap_or_default();
    let ledger = ctx.problems.snapshot(&namespace, &name);

    // The object's list is the union, then aged. The ledger is authoritative
    // for a reason it holds (it has the live count and lastSeen); anything the
    // object still carries that the ledger has forgotten — after an operator
    // restart, say — is kept until the TTL retires it, so a restart does not
    // erase a problem that is still happening.
    let mut merged = ledger.clone();
    for w in &written {
        if !merged.iter().any(|m| m.reason == w.reason) {
            merged.push(w.clone());
        }
    }
    let computed = operator_core::problems::age_out(&merged, ctx.problem_tuning.ttl_secs, now);

    if !operator_core::problems::problems_write_is_worth_it(
        &written,
        &computed,
        now,
        ctx.problem_tuning.refresh_floor_secs,
    ) {
        return;
    }

    let api: Api<Application> = Api::namespaced(ctx.client.clone(), &namespace);
    let body = serde_json::json!({
        "apiVersion": "apprafter.io/v1alpha1",
        "kind": "Application",
        "metadata": { "name": name },
        "status": { "recentProblems": computed },
    });
    let pp = PatchParams::apply(PROBLEM_FIELD_MANAGER).force();
    if let Err(e) = api.patch_status(&name, &pp, &Patch::Apply(&body)).await {
        warn!(%name, %namespace, %e, "could not record recent problems (continuing)");
    }
}

/// Error policy — logs the error, records it in the problem ledger that the
/// next reconcile flushes onto `status.recentProblems`, increments the error
/// counters (and `apprafter_reconcile_timeouts_total` when the reconcile was
/// abandoned at its deadline, [`ReconcileError::TimedOut`]), and requeues
/// with a fixed 30s delay.
///
/// It writes nothing to the apiserver: it is synchronous and cannot. The only
/// status write a failure leads to is that flush, under
/// [`PROBLEM_FIELD_MANAGER`], which owns `recentProblems` and nothing else, so
/// it cannot prune a field this controller's own status apply owns.
pub fn error_policy(app: Arc<Application>, err: &ReconcileError, ctx: Arc<Context>) -> Action {
    let name = app.name_any();
    let namespace = app.namespace().unwrap_or_default();
    warn!(%name, %namespace, %err, "reconcile error");
    // 2.22h / D16: this is the choke point every `?` in the reconcile passes
    // through, so recording here covers all of them at once. It cannot await —
    // `error_policy` returns an `Action`, not a future — which is exactly why
    // the sink is an in-memory ledger the next reconcile flushes.
    ctx.problems.record(
        &namespace,
        &name,
        reconcile_problem_reason(err),
        &err.to_string(),
        jiff::Timestamp::now(),
    );
    ctx.metrics
        .reconcile_total
        .with_label_values(&[KIND, &namespace, "error"])
        .inc();
    ctx.metrics
        .reconcile_errors
        .with_label_values(&[KIND])
        .inc();
    if matches!(err, ReconcileError::TimedOut(_)) {
        ctx.metrics
            .reconcile_timeouts
            .with_label_values(&[KIND])
            .inc();
    }
    Action::requeue(Duration::from_secs(30))
}

async fn apply_deployment(
    client: &Client,
    namespace: &str,
    deployment: &Deployment,
    pp: &PatchParams,
) -> Result<Option<Deployment>, ReconcileError> {
    let api: Api<Deployment> = Api::namespaced(client.clone(), namespace);
    let name = deployment
        .metadata
        .name
        .as_deref()
        .unwrap_or_default()
        .to_string();

    // One-time selector migration. `spec.selector` is IMMUTABLE, so a
    // Deployment created under an older selector label-set can never be
    // SSA-updated to a new one — the apiserver 422s ("field is immutable")
    // every reconcile and the workload is wedged (no image roll, no spec
    // change). Walk-found: 2.9 widened the selector label-set and stranded
    // every pre-2.9 Deployment. When the live selector differs from the
    // rendered (now stable+minimal) one, delete the Deployment (cascade) so
    // the `.owns(Deployment)` watch re-fires and the next reconcile recreates
    // it cleanly. One-time, brief downtime, only for mismatched Deployments.
    if let Some(existing) = api.get_opt(&name).await? {
        if selector_needs_migration(&existing, deployment) {
            warn!(
                deployment = %name,
                namespace = %namespace,
                "Deployment selector changed (immutable field) — deleting to recreate with the stable minimal selector (one-time migration)"
            );
            api.delete(&name, &DeleteParams::default()).await?;
            // Skip the apply this cycle: recreating while the old object is
            // terminating races the name. The delete fires the
            // `.owns(Deployment)` watch → the next reconcile recreates it.
            return Ok(None);
        }
    }

    let payload = into_apply_payload("apps/v1", "Deployment", deployment)?;
    let applied = api.patch(&name, pp, &Patch::Apply(&payload)).await?;
    Ok(Some(applied))
}

/// True when an existing Deployment's IMMUTABLE `spec.selector.matchLabels`
/// differs from the rendered one — so it must be delete+recreated (the
/// selector cannot change in place). Walk-found: 2.9 widened the selector
/// label-set, wedging every Deployment created before it.
fn selector_needs_migration(existing: &Deployment, desired: &Deployment) -> bool {
    let match_labels = |d: &Deployment| {
        d.spec
            .as_ref()
            .and_then(|s| s.selector.match_labels.clone())
            .unwrap_or_default()
    };
    match_labels(existing) != match_labels(desired)
}

async fn apply_service(
    client: &Client,
    namespace: &str,
    service: &Service,
    pp: &PatchParams,
) -> Result<(), ReconcileError> {
    let api: Api<Service> = Api::namespaced(client.clone(), namespace);
    let name = service
        .metadata
        .name
        .as_deref()
        .unwrap_or_default()
        .to_string();
    let payload = into_apply_payload("v1", "Service", service)?;
    api.patch(&name, pp, &Patch::Apply(&payload)).await?;
    Ok(())
}

// ---- 2.10 (ADR 0045): egress CiliumNetworkPolicy apply + profile read ----

/// Namespace + name of the singleton `PlatformStack` (CLI-bootstrap-seeded
/// in `apprafter-system`; see `cluster_bootstrap.rs`). Duplicated rather
/// than imported from the platform-stack controller crate to avoid a
/// circular workspace-internal dep.
const PLATFORM_STACK_NAMESPACE: &str = "apprafter-system";
const PLATFORM_STACK_NAME: &str = "default";

/// `ApiResource` for the externally-installed Cilium `CiliumNetworkPolicy`
/// CRD (group `cilium.io`, version `v2`). Cilium is a bootstrap dependency
/// installed before the operator, so on a Cilium cluster the CRD is already
/// Established; the [`Context::cilium_available`] probe gates the apply on
/// non-Cilium clusters.
fn cnp_api_resource() -> ApiResource {
    ApiResource::from_gvk(&GroupVersionKind::gvk(
        "cilium.io",
        "v2",
        "CiliumNetworkPolicy",
    ))
}

/// Read the cluster-wide egress profile from the singleton PlatformStack
/// (2.10 / ADR 0045). Best-effort: a missing CR (`get_opt` → `None`) or any
/// read error degrades to the documented default `EgressProfile::Internet`
/// — the egress posture must never break a reconcile, and "absent" is the
/// documented default, not "empty". This is a READ only; the controller
/// never writes PlatformStack spec/status here (the PlatformController owns
/// it under its own field manager).
async fn read_egress_profile(client: &Client) -> EgressProfile {
    let api: Api<PlatformStack> = Api::namespaced(client.clone(), PLATFORM_STACK_NAMESPACE);
    match api.get_opt(PLATFORM_STACK_NAME).await {
        Ok(Some(ps)) => resolve_egress_profile(&ps.spec),
        Ok(None) => EgressProfile::Internet,
        Err(e) => {
            warn!(error = %e, "could not read PlatformStack egress profile; defaulting to internet");
            EgressProfile::Internet
        }
    }
}

/// SSA-apply the per-Application egress `CiliumNetworkPolicy` as a
/// `DynamicObject` (cilium.io/v2). Sets `metadata.namespace` (the app's
/// namespace) and `metadata.ownerReferences` to the Application (the SAME
/// ownerRef the Deployment/Service carry, so the CNP cascades on Application
/// delete) on the rendered body, then applies under field manager
/// [`FIELD_MANAGER`] (`apprafter-operator` — the operator owns this child,
/// so writing it here keeps the SSA split intact; we never touch
/// ResourceClaim / PlatformStack status from this path).
async fn apply_network_policy(
    client: &Client,
    namespace: &str,
    owner: &OwnerReference,
    mut body: Value,
) -> Result<(), ReconcileError> {
    let name = body
        .pointer("/metadata/name")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    body["metadata"]["namespace"] = json!(namespace);
    body["metadata"]["ownerReferences"] = json!([owner]);

    let api: Api<DynamicObject> =
        Api::namespaced_with(client.clone(), namespace, &cnp_api_resource());
    api.patch(
        &name,
        &PatchParams::apply(FIELD_MANAGER).force(),
        &Patch::Apply(&body),
    )
    .await?;
    Ok(())
}

// ---- 1.83b: per-Application HTTPRoute apply / prune / status read ----

/// `ApiResource` for the externally-installed Gateway-API `HTTPRoute` CRD
/// (group `gateway.networking.k8s.io`, version `v1`). 1.83b. Gated by
/// [`Context::gateway_api_available`] on clusters without the Gateway-API CRDs.
fn httproute_api_resource() -> ApiResource {
    ApiResource::from_gvk(&GroupVersionKind::gvk(
        "gateway.networking.k8s.io",
        "v1",
        "HTTPRoute",
    ))
}

/// SSA-apply the per-Application `HTTPRoute` as a `DynamicObject`
/// (gateway.networking.k8s.io/v1), mirroring `apply_network_policy`: inject
/// `metadata.namespace` (the app's) + `ownerReferences` (the SAME Application
/// ownerRef the Deployment/Service carry → cascade on delete), then apply under
/// [`FIELD_MANAGER`]. 1.83b.
async fn apply_http_route(
    client: &Client,
    namespace: &str,
    owner: &OwnerReference,
    mut body: Value,
) -> Result<(), ReconcileError> {
    let name = body
        .pointer("/metadata/name")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    body["metadata"]["namespace"] = json!(namespace);
    body["metadata"]["ownerReferences"] = json!([owner]);

    let api: Api<DynamicObject> =
        Api::namespaced_with(client.clone(), namespace, &httproute_api_resource());
    api.patch(
        &name,
        &PatchParams::apply(FIELD_MANAGER).force(),
        &Patch::Apply(&body),
    )
    .await?;
    Ok(())
}

/// Best-effort delete of a stale `HTTPRoute` named `name` (the app flipped
/// `public → internal`, or removed `expose`). 404-tolerant (a missing route is
/// a no-op — it may never have existed, or already cascaded). 1.83b — the
/// Service has no analogous prune, but the design requires the route disappears
/// when the app stops being public.
async fn prune_http_route(
    client: &Client,
    namespace: &str,
    name: &str,
) -> Result<(), ReconcileError> {
    let api: Api<DynamicObject> =
        Api::namespaced_with(client.clone(), namespace, &httproute_api_resource());
    match api.delete(name, &DeleteParams::default()).await {
        Ok(_) => Ok(()),
        Err(kube::Error::Api(e)) if e.code == 404 => Ok(()),
        Err(e) => Err(e.into()),
    }
}

/// Read the applied `HTTPRoute`'s `status` value for the soft
/// `PublicRouteReady` condition (best-effort; `None` when absent / not yet
/// populated). 1.83b.
async fn read_http_route_status(client: &Client, namespace: &str, name: &str) -> Option<Value> {
    let api: Api<DynamicObject> =
        Api::namespaced_with(client.clone(), namespace, &httproute_api_resource());
    api.get_opt(name)
        .await
        .ok()
        .flatten()
        .and_then(|o| o.data.get("status").cloned())
}

/// Read `spec.values.gateway.allowedDomains[].domain` from the singleton
/// PlatformStack (1.83b). Best-effort: a missing CR / read error → empty (the
/// route is still emitted; the soft condition reports `NoMatchingZone`).
async fn read_allowed_domains(client: &Client) -> Vec<String> {
    let api: Api<PlatformStack> = Api::namespaced(client.clone(), PLATFORM_STACK_NAMESPACE);
    match api.get_opt(PLATFORM_STACK_NAME).await {
        Ok(Some(ps)) => allowed_domains_from_values(&ps.spec.values),
        _ => Vec::new(),
    }
}

// ---- 2.16e (ADR 0054): VPA apply / prune / autoscale config read ----

/// Live check: is the `verticalpodautoscalers.autoscaling.k8s.io` CRD served?
/// Used to lazily re-probe [`Context::vpa_available`] in the reconcile when the
/// startup probe lost the race with the VPA component's CRD install. Mirrors
/// the startup probe in `apprafter-operator::vpa_available`.
async fn vpa_crd_served(client: &Client) -> bool {
    use k8s_openapi::apiextensions_apiserver::pkg::apis::apiextensions::v1::CustomResourceDefinition;
    let api: Api<CustomResourceDefinition> = Api::all(client.clone());
    api.get_opt("verticalpodautoscalers.autoscaling.k8s.io")
        .await
        .ok()
        .flatten()
        .is_some()
}

/// `ApiResource` for the externally-installed VPA `VerticalPodAutoscaler` CRD
/// (group `autoscaling.k8s.io`, version `v1`). Gated by
/// [`Context::vpa_available`] on clusters without the VPA operator.
fn vpa_api_resource() -> ApiResource {
    ApiResource::from_gvk(&GroupVersionKind::gvk(
        "autoscaling.k8s.io",
        "v1",
        "VerticalPodAutoscaler",
    ))
}

/// SSA-apply the per-Application `VerticalPodAutoscaler` as a `DynamicObject`
/// (autoscaling.k8s.io/v1), mirroring `apply_network_policy`: inject
/// `metadata.namespace` (the app's) + `ownerReferences` (the SAME Application
/// ownerRef the Deployment/Service carry → cascade on delete), then apply under
/// [`FIELD_MANAGER`]. 2.16e.
async fn apply_vpa(
    client: &Client,
    namespace: &str,
    owner: &OwnerReference,
    mut body: Value,
) -> Result<(), ReconcileError> {
    let name = body
        .pointer("/metadata/name")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    body["metadata"]["namespace"] = json!(namespace);
    body["metadata"]["ownerReferences"] = json!([owner]);

    let api: Api<DynamicObject> =
        Api::namespaced_with(client.clone(), namespace, &vpa_api_resource());
    api.patch(
        &name,
        &PatchParams::apply(FIELD_MANAGER).force(),
        &Patch::Apply(&body),
    )
    .await?;
    Ok(())
}

/// Best-effort delete of a stale `VerticalPodAutoscaler` named `name` (the app
/// switched to pro-mode / explicit resources). 404-tolerant (a missing VPA is a
/// no-op — it may never have existed, or already cascaded). 2.16e.
/// Names of live claims this Application owns and no longer declares.
///
/// Pure, so the safety rules below are testable without a cluster — which
/// matters more here than anywhere else in this file, because getting them
/// wrong deletes a tenant's database.
///
/// Three guards, each load-bearing:
///
///  * **An empty `app_uid` prunes nothing.** `app.metadata.uid` is read with
///    `unwrap_or_default()`, so an Application without one yields `""` — and
///    `""` would match every claim carrying no controller reference. Refusing
///    outright is the only safe reading of "I cannot prove I own this".
///  * **Ownership is the CONTROLLER reference, not any owner reference.** A
///    claim may legitimately carry several; only the controlling one means
///    "this Application decides whether it exists".
///  * **A claim already terminating is left alone.** It has a
///    deletionTimestamp, so the finalizer is running and the retention
///    snapshot is being written; a second delete would race that.
pub(crate) fn claims_to_prune<'a>(
    live: &'a [ResourceClaim],
    app_uid: &str,
    desired: &std::collections::BTreeSet<String>,
) -> Vec<&'a str> {
    if app_uid.is_empty() {
        return Vec::new();
    }
    live.iter()
        .filter(|c| c.metadata.deletion_timestamp.is_none())
        .filter(|c| {
            c.metadata
                .owner_references
                .as_deref()
                .unwrap_or_default()
                .iter()
                .any(|o| o.controller.unwrap_or(false) && o.uid == app_uid)
        })
        .filter_map(|c| c.metadata.name.as_deref())
        .filter(|n| !desired.contains(*n))
        .collect()
}

/// Delete the claims this Application owns and no longer declares (2.22b / D4).
///
/// This is the first thing in this controller that removes a child on the
/// strength of the desired set rather than a fixed name — the generic form the
/// two singleton prune arms below could not generalise into, because claim
/// names are data-dependent (`<app>-<type>[-<name>]`) and the loop had no view
/// of the live set at all.
///
/// 404-tolerant per claim, and a failure on one claim does not abandon the
/// rest: the next reconcile retries, and leaving a second orphan behind
/// because the first errored would be the worse outcome.
async fn prune_orphaned_claims(
    client: &Client,
    namespace: &str,
    app_uid: &str,
    desired: &std::collections::BTreeSet<String>,
    problems: &operator_core::problems::ProblemLedger,
    app_name: &str,
) -> Result<(), ReconcileError> {
    if app_uid.is_empty() {
        return Ok(());
    }
    let api: Api<ResourceClaim> = Api::namespaced(client.clone(), namespace);
    let live = api.list(&Default::default()).await?.items;
    for name in claims_to_prune(&live, app_uid, desired) {
        info!(
            %name, %namespace,
            "claim is no longer declared by its owning Application — deleting; \
             the provisioner finalizer snapshots a RetainedClaim and starts the \
             retention window"
        );
        match api.delete(name, &DeleteParams::default()).await {
            Ok(_) => {}
            Err(kube::Error::Api(e)) if e.code == 404 => {}
            Err(e) => {
                warn!(%name, %namespace, %e, "failed to delete orphaned claim; retrying next reconcile");
                // 2.22h / D16: THE incident that opened this defect. The warn
                // is correct — a failed decorative delete must not abort the
                // reconcile (ADR 0048) — but for three walk runs it was the
                // ONLY trace, while `app status` said Ready and the claim
                // simply never went away. Record it so it is visible without
                // a log read. This path never reaches `error_policy`, which
                // is why hooking only `error_policy` would have shipped D16
                // without covering D16.
                problems.record(
                    namespace,
                    app_name,
                    "ClaimPruneFailed",
                    &format!("could not delete claim {name}: {e}"),
                    jiff::Timestamp::now(),
                );
            }
        }
    }
    Ok(())
}

/// Best-effort delete of a stale `Service` (2.22b / D12). 404-tolerant.
async fn prune_service(client: &Client, namespace: &str, name: &str) -> Result<(), ReconcileError> {
    let api: Api<Service> = Api::namespaced(client.clone(), namespace);
    match api.delete(name, &DeleteParams::default()).await {
        Ok(_) => Ok(()),
        Err(kube::Error::Api(e)) if e.code == 404 => Ok(()),
        Err(e) => Err(e.into()),
    }
}

/// Best-effort delete of a stale egress `CiliumNetworkPolicy` (2.22b / D12).
/// 404-tolerant, and tolerant of the CRD being absent entirely — this runs
/// only under the `cilium_available` probe, but a cluster that loses the CRD
/// between probe and delete must not fail a reconcile over it.
async fn prune_network_policy(
    client: &Client,
    namespace: &str,
    name: &str,
) -> Result<(), ReconcileError> {
    let api: Api<DynamicObject> =
        Api::namespaced_with(client.clone(), namespace, &cnp_api_resource());
    match api.delete(name, &DeleteParams::default()).await {
        Ok(_) => Ok(()),
        Err(kube::Error::Api(e)) if e.code == 404 => Ok(()),
        Err(e) => Err(e.into()),
    }
}

async fn prune_vpa(client: &Client, namespace: &str, name: &str) -> Result<(), ReconcileError> {
    let api: Api<DynamicObject> =
        Api::namespaced_with(client.clone(), namespace, &vpa_api_resource());
    match api.delete(name, &DeleteParams::default()).await {
        Ok(_) => Ok(()),
        Err(kube::Error::Api(e)) if e.code == 404 => Ok(()),
        Err(e) => Err(e.into()),
    }
}

/// The compiled-in VPA autoscale floor defaults (2.16e / ADR 0054).
/// Tier-invariant: `Full` mode, 25m/32Mi min, 1/512Mi max. When the
/// PlatformStack `spec.resources.autoscale` knob is absent or only overrides
/// the `mode`, these floors are preserved as-is via `resolve_autoscale_config`.
///
/// COUPLED TO CHART SOURCE, one-directionally. `min_allowed` is a clamp the VPA
/// recommender applies AFTER its own minimum-recommendation floor, which
/// platform-stack 0.2.56 pins to 32Mi in `platform-stack/cue/component_vpa.cue`
/// (`--pod-recommendation-min-memory-mb`). That makes this value authoritative
/// only UPWARD: raise the memory minimum above 32Mi and it binds; lower it below
/// and the chart pin silently overrides it, and nothing here reports the
/// conflict. Change one and change the other. (Before 0.2.56 the floor was
/// unpinned at upstream's 250Mi default, which made this clamp structurally dead
/// — ADR 0054, second amendment.)
fn default_autoscale_config() -> operator_core::AutoscaleConfig {
    operator_core::AutoscaleConfig {
        mode: operator_core::AutoscaleMode::Full,
        min_allowed: Some(operator_core::ResourceQuantities::from([
            ("cpu", "25m"),
            ("memory", "32Mi"),
        ])),
        max_allowed: Some(operator_core::ResourceQuantities::from([
            ("memory", "512Mi"),
            ("cpu", "1"),
        ])),
    }
}

/// Resolve the effective autoscale config from an optional `PlatformStackSpec`
/// (2.16e). The knob overrides `mode`; ABSENT floors fall back to the compiled-in
/// defaults — so an off-knob that omits floors still gets 32Mi/512Mi. Never
/// writes spec.
fn resolve_autoscale_config(
    spec: Option<&operator_core::PlatformStackSpec>,
) -> operator_core::AutoscaleConfig {
    let mut cfg = default_autoscale_config();
    if let Some(ac) = spec
        .and_then(|s| s.resources.as_ref())
        .and_then(|r| r.autoscale.as_ref())
    {
        cfg.mode = ac.mode;
        if ac.min_allowed.is_some() {
            cfg.min_allowed = ac.min_allowed.clone();
        }
        if ac.max_allowed.is_some() {
            cfg.max_allowed = ac.max_allowed.clone();
        }
    }
    cfg
}

/// Read the cluster-wide autoscale config from the singleton PlatformStack
/// (2.16e). Best-effort: a missing CR (`get_opt` → `None`) or any read error
/// degrades to the compiled-in defaults — the VPA posture must never break a
/// reconcile, and "absent" is the documented default. Never writes spec.
async fn read_autoscale_config(client: &Client) -> operator_core::AutoscaleConfig {
    let api: Api<PlatformStack> = Api::namespaced(client.clone(), PLATFORM_STACK_NAMESPACE);
    match api.get_opt(PLATFORM_STACK_NAME).await {
        Ok(Some(ps)) => resolve_autoscale_config(Some(&ps.spec)),
        Ok(None) => resolve_autoscale_config(None),
        Err(e) => {
            warn!(error = %e, "could not read PlatformStack autoscale config; using compiled-in defaults");
            default_autoscale_config()
        }
    }
}

/// Extract a `BTreeMap<String, String>` of resource quantities from a VPA
/// container recommendation sub-object (e.g. `/target` or `/uncappedTarget`).
fn quantities(v: Option<&Value>) -> Option<BTreeMap<String, String>> {
    v.and_then(|m| m.as_object()).map(|m| {
        m.iter()
            .filter_map(|(k, val)| val.as_str().map(|s| (k.clone(), s.to_string())))
            .collect()
    })
}

/// Map a live VPA CR's `.status.recommendation.containerRecommendations[0]`
/// into an [`operator_core::RecommendedResources`] for the Application status.
///
/// `not_applied` is the message from [`resize_block_message`], or `None` when
/// the resize is not blocked. Returns `None` when there is no recommendation
/// AND nothing is blocked (VPA not yet populated — omit the field rather than
/// emit an empty struct), so a blocked resize is reported even before the
/// recommender has produced a target.
fn map_vpa_recommendation(
    vpa: &Value,
    not_applied: Option<String>,
) -> Option<RecommendedResources> {
    let cr = vpa.pointer("/status/recommendation/containerRecommendations/0");
    let recommendation = cr.map(|c| ContainerRecommendation {
        target: quantities(c.pointer("/target")),
        uncapped_target: quantities(c.pointer("/uncappedTarget")),
    });
    if recommendation.is_none() && not_applied.is_none() {
        return None;
    }
    Some(RecommendedResources {
        container_name: cr
            .and_then(|c| c.pointer("/containerName"))
            .and_then(|v| v.as_str())
            .map(String::from),
        recommendation,
        not_applied,
    })
}

/// List the app's pods and ask [`resize_block_message`] whether a resize is
/// stuck (2.22d / D10).
///
/// Selects on `apprafter.io/application`, the stable minimal label the
/// Deployment selector itself uses, so it matches the workload's pods across
/// the label-set widening that made the selector immutable.
///
/// Best-effort: an unreadable pod list yields `None`, leaving the status as
/// "not blocked" rather than failing a reconcile over a decorative read. That
/// is the ADR 0048 anchor-403 lesson, and it is why the `pods` `list` verb
/// ships in the same change as this code rather than after it.
async fn resize_block(
    client: &Client,
    namespace: &str,
    name: &str,
    in_place_supported: bool,
) -> Option<String> {
    if !in_place_supported {
        // No point reading pods: the kubelet was never asked, so no pod
        // carries a resize condition and the silence would look like health.
        return Some(UNSUPPORTED_IN_PLACE.to_string());
    }
    let api: Api<DynamicObject> =
        Api::namespaced_with(client.clone(), namespace, &pod_api_resource());
    let lp = kube::api::ListParams::default().labels(&format!("apprafter.io/application={name}"));
    let pods = api.list(&lp).await.ok()?;
    let docs: Vec<Value> = pods.items.into_iter().map(|p| p.data).collect();
    resize_block_message(&docs)
}

/// What the status says when the cluster's Kubernetes cannot resize a pod in
/// place at all. Named rather than inlined so the walk can assert on the
/// exact string.
pub const UNSUPPORTED_IN_PLACE: &str =
    "recommendation not applied — this cluster's Kubernetes does not support in-place \
     pod resize (needs 1.33 or newer)";

/// The Kubernetes minor version from which in-place pod resize is on by
/// default: beta from 1.33, GA at 1.35. Below it the feature gate is alpha
/// and off, so `updateMode: InPlace` can never actuate.
const IN_PLACE_RESIZE_MIN_MINOR: u64 = 33;

/// `true` when an apiserver `(major, minor)` can actuate in-place pod resize.
///
/// Compares the minor NUMERICALLY, which is the whole point: a string
/// comparison puts `"1.9"` above `"1.33"` and would report an ancient
/// cluster as capable. Unparseable input is handled by the caller.
pub fn in_place_resize_supported(major: u64, minor: u64) -> bool {
    major > 1 || (major == 1 && minor >= IN_PLACE_RESIZE_MIN_MINOR)
}

/// Parse an apiserver-reported `(major, minor)` pair.
///
/// The apiserver reports minor with a build suffix on many distributions
/// (`"33+"` on GKE, `"31+"` on some k3s builds), so take the leading digits
/// rather than parsing the field whole. `None` when either field carries no
/// leading digit at all.
pub fn parse_apiserver_version(major: &str, minor: &str) -> Option<(u64, u64)> {
    fn digits(s: &str) -> Option<u64> {
        let d: String = s.trim().chars().take_while(char::is_ascii_digit).collect();
        d.parse().ok()
    }
    Some((digits(major)?, digits(minor)?))
}

/// `v1/Pod` as a dynamic API resource — the controller reads pods only for
/// the resize probe above, so it does not pull in the typed `Pod` here.
fn pod_api_resource() -> kube::discovery::ApiResource {
    kube::discovery::ApiResource::from_gvk(&kube::core::GroupVersionKind {
        group: String::new(),
        version: "v1".into(),
        kind: "Pod".into(),
    })
}

/// Why an in-place resize has not landed, read off the app's own pods
/// (2.22d / D10). `None` when nothing is blocked.
///
/// # Why the pod and not the VPA
///
/// ADR 0054 specified this signal and the whole downstream path — the CRD
/// field, the operator type, the CLI rendering — was built for it, but the
/// only production call site passed a hardcoded `false`, so it has never
/// fired. The follow-up note left in its place guessed that the VPA CR
/// carries an in-place condition to read. It does not: the updater's only
/// observable outputs for this path are log lines, an Event on the pod, and
/// its own Prometheus counters. Nothing lands on the VPA CR.
///
/// The kubelet, on the other hand, states it directly. `PodResizePending`
/// carries `Infeasible` (the node cannot fit this, ever, as it stands) or
/// `Deferred` (not now, possibly later), and `PodResizeInProgress` with
/// reason `Error` carries an actuation failure. That is a first-hand fact
/// from the component that would do the resizing, rather than an inference
/// about node capacity — which is what the old hardcoded message asserted
/// without evidence, and which is only ever right for `Infeasible`.
///
/// This matters more under `InPlace` than it would under
/// `InPlaceOrRecreate`: because `InPlace` never falls back to eviction, a
/// blocked resize is silent and indefinite. Nothing else would ever say so.
///
/// Pure over the pod list so the mapping is testable without a cluster.
pub fn resize_block_message(pods: &[Value]) -> Option<String> {
    for pod in pods {
        let conds = pod
            .pointer("/status/conditions")
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or_default();
        for c in conds {
            if c.get("status").and_then(Value::as_str) != Some("True") {
                continue;
            }
            // A condition without a type is not ours; skip it rather than
            // abandoning the whole scan (a `?` here would make one malformed
            // condition hide a real block on a later pod).
            let Some(type_) = c.get("type").and_then(Value::as_str) else {
                continue;
            };
            let reason = c.get("reason").and_then(Value::as_str).unwrap_or_default();
            let detail = c.get("message").and_then(Value::as_str).unwrap_or_default();
            let head = match (type_, reason) {
                ("PodResizePending", "Infeasible") => {
                    "recommendation not applied — the node cannot fit it"
                }
                ("PodResizePending", "Deferred") => {
                    "recommendation not applied — waiting for room on the node"
                }
                ("PodResizePending", _) => "recommendation not applied — the kubelet is holding it",
                ("PodResizeInProgress", "Error") => {
                    "recommendation not applied — the resize failed"
                }
                _ => continue,
            };
            // The kubelet's own message names the resource that did not fit.
            // Carry it when there is one; the head alone says a resize is
            // stuck without saying what would unstick it.
            return Some(if detail.is_empty() {
                head.to_string()
            } else {
                format!("{head}: {detail}")
            });
        }
    }
    None
}

/// Resolve the connection-target catalog for the effective needs' network
/// service types (2.10 / ADR 0045 §B). For each type, look up its static
/// [`default_target`] (a `None` — e.g. `disk` or an unknown type — yields no
/// entry), then apply a per-type namespace override from `namespace_overrides`
/// when present (the namespace the provisioner reads from
/// `ServiceProvider.spec.config`; an empty map + the static defaults is the
/// launch slice). Pure — the controller threads the result into the renderer.
fn resolve_needs_targets(
    service_types: &[String],
    namespace_overrides: &BTreeMap<String, String>,
) -> BTreeMap<String, ConnectionTarget> {
    let mut targets = BTreeMap::new();
    for service_type in service_types {
        let Some(mut target) = default_target(service_type) else {
            continue;
        };
        if let Some(ns) = namespace_overrides.get(service_type) {
            target.namespace = ns.clone();
        }
        targets.insert(service_type.clone(), target);
    }
    targets
}

/// Hash the resolved `secret:` env material into a stable digest (2.22c / D6).
///
/// The values go in and only a hex digest comes out — they are never logged,
/// stored or returned. Sorted by `(secret, key)` first, so the digest is a
/// function of the CONFIGURATION rather than of map iteration order: an
/// unsorted hash would appear to change on every reconcile and turn the
/// drift signal into permanent noise, which is the failure mode that makes a
/// surface get ignored.
///
/// Length is mixed in per field. Without it `("ab","c")` and `("a","bc")`
/// hash alike, so two different configurations could look identical — and a
/// drift signal that misses a change is worse than none.
fn env_config_digest(material: &mut [(String, String, Vec<u8>)]) -> String {
    use sha2::{Digest, Sha256};
    material.sort_by(|a, b| (&a.0, &a.1).cmp(&(&b.0, &b.1)));
    let mut h = Sha256::new();
    for (secret, key, value) in material.iter() {
        h.update((secret.len() as u64).to_be_bytes());
        h.update(secret.as_bytes());
        h.update((key.len() as u64).to_be_bytes());
        h.update(key.as_bytes());
        h.update((value.len() as u64).to_be_bytes());
        h.update(value);
    }
    // Hex by hand rather than `format!("{:x}", …)`: sha2 0.11 moved to
    // hybrid-array, whose `Array` does not implement `LowerHex`. The bytes and
    // the `sha256:` prefix are unchanged on purpose — this digest is compared
    // against the one already stored in `status.envConfig.digest`, so a
    // different RENDERING of the same hash would make every application on the
    // cluster report a configuration change once, for nothing.
    let digest = h.finalize();
    let mut out = String::with_capacity(7 + 64);
    out.push_str("sha256:");
    for byte in digest {
        use std::fmt::Write as _;
        // Writing to a String is infallible.
        let _ = write!(out, "{byte:02x}");
    }
    out
}

/// Whether `secret` carries `key` in either `data` or `stringData`.
fn secret_carries_key(secret: &Secret, key: &str) -> bool {
    let in_data = secret.data.as_ref().is_some_and(|d| d.contains_key(key));
    let in_string_data = secret
        .string_data
        .as_ref()
        .is_some_and(|d| d.contains_key(key));
    in_data || in_string_data
}

/// The keys a Secret does carry, rendered for the `EnvSecretMissing` message.
///
/// Key NAMES only — never values, and the values are never read. A name is
/// not secret material, and printing them turns "carries no key `foo`" into
/// something the reader can act on without a second command: the common
/// cause is a `stripe_api_key` / `stripe-api-key` mismatch, which is obvious
/// the moment both spellings are on screen and invisible otherwise.
///
/// Capped, because a Secret may legitimately carry many keys and a condition
/// message is not a place to page through them.
fn describe_available_keys(secret: &Secret) -> String {
    const MAX: usize = 8;
    let mut keys: Vec<&str> = secret
        .data
        .as_ref()
        .into_iter()
        .flat_map(|d| d.keys().map(String::as_str))
        .chain(
            secret
                .string_data
                .as_ref()
                .into_iter()
                .flat_map(|d| d.keys().map(String::as_str)),
        )
        .collect();
    keys.sort_unstable();
    keys.dedup();
    if keys.is_empty() {
        return " (it carries no keys at all)".to_string();
    }
    let shown = keys.len().min(MAX);
    let more = keys.len().saturating_sub(shown);
    let list = keys[..shown].join(", ");
    if more > 0 {
        format!(" (it carries: {list}, and {more} more)")
    } else {
        format!(" (it carries: {list})")
    }
}

/// Namespace SourceCredentials and their canonical derived
/// pull-secrets live in.
const SOURCECRED_NAMESPACE: &str = "apprafter-system";

/// The effective container image of the rendered Deployment.
fn deployment_image(deployment: &Deployment) -> Option<String> {
    deployment
        .spec
        .as_ref()?
        .template
        .spec
        .as_ref()?
        .containers
        .first()?
        .image
        .clone()
}

/// Seam A: host-match the rendered image to a SourceCredential, project
/// its derived `dockerconfigjson` into the workload namespace, and set
/// the Deployment's `imagePullSecrets`. A no-op (leaves the Deployment
/// untouched) when the image is public or no covering credential's
/// pull-secret has been derived yet — the next reconcile retries.
///
/// 2.4h Fix 1 (C): takes the pre-listed `creds` slice (the reconcile loop
/// lists SourceCredentials once and threads it here and into the image
/// resolution above) rather than re-listing the API internally.
async fn attach_pull_secret(
    client: &Client,
    namespace: &str,
    deployment: &mut Deployment,
    creds: &[SourceCredential],
    app: &Application,
) -> Result<(), ReconcileError> {
    let Some(image) = deployment_image(deployment) else {
        return Ok(());
    };
    let Some(cred) = pick_pull_credential(&image, creds) else {
        return Ok(());
    };
    let cred_name = cred.name_any();

    // The canonical dockerconfigjson the SourceCredential controller
    // derived. Absent if it has not reconciled yet — skip, retry later.
    let canonical = pull_secret_name(&cred_name);
    let Some(dockercfg) = read_dockercfgjson(client, SOURCECRED_NAMESPACE, &canonical).await?
    else {
        info!(%cred_name, "covering SourceCredential found but pull-secret not derived yet; deferring attach");
        return Ok(());
    };

    let copy_name = app_pull_secret_name(&cred_name);
    apply_pull_secret_copy(client, namespace, &copy_name, &cred_name, &dockercfg, app).await?;
    set_image_pull_secret(deployment, &copy_name);
    info!(%cred_name, %copy_name, %namespace, "attached pull-secret to workload");
    Ok(())
}

async fn list_source_credentials(client: &Client) -> Result<Vec<SourceCredential>, ReconcileError> {
    let api: Api<SourceCredential> = Api::namespaced(client.clone(), SOURCECRED_NAMESPACE);
    Ok(api.list(&Default::default()).await?.items)
}

/// Read the `.dockerconfigjson` value of a dockerconfigjson Secret.
/// Returns `None` if the Secret does not exist.
async fn read_dockercfgjson(
    client: &Client,
    namespace: &str,
    name: &str,
) -> Result<Option<String>, ReconcileError> {
    let api: Api<Secret> = Api::namespaced(client.clone(), namespace);
    let Some(secret) = api.get_opt(name).await? else {
        return Ok(None);
    };
    let value = secret
        .data
        .as_ref()
        .and_then(|d| d.get(".dockerconfigjson"))
        .map(|b| String::from_utf8_lossy(&b.0).into_owned());
    Ok(value)
}

/// Load the registry `RegistryAuth` for `image` from a covering
/// SourceCredential's derived `dockerconfigjson` (the canonical
/// `pull_secret_name(cred)` Secret in `apprafter-system`). Best-effort:
/// if the Secret has not been derived yet, can't be read, or has no
/// matching host entry, falls back to `Anonymous` so the resolve still
/// attempts an unauthenticated HEAD (public-image path). Never errors —
/// 2.4h-d treats resolution as non-blocking.
async fn read_cred_auth(
    client: &Client,
    cred: &SourceCredential,
    image: &str,
) -> oci_resolve::RegistryAuth {
    let cred_name = cred.name_any();
    let canonical = pull_secret_name(&cred_name);
    let dcj = match read_dockercfgjson(client, SOURCECRED_NAMESPACE, &canonical).await {
        Ok(Some(dcj)) => dcj,
        _ => return oci_resolve::RegistryAuth::Anonymous,
    };
    let host = match oci_resolve::parse_image_ref(image) {
        Ok(r) => r.host,
        Err(_) => return oci_resolve::RegistryAuth::Anonymous,
    };
    oci_resolve::auth_from_dockerconfigjson(dcj.as_bytes(), &host)
        .unwrap_or(oci_resolve::RegistryAuth::Anonymous)
}

/// 2.12e (ADR 0046 Decision #4): check every `env` `Secret` ref for existence.
///
/// Iterates the env map via [`unresolved_env_secret_refs`] with a real
/// `Api::<Secret>` lookup: for each `secret` ref `<name>/<key>`, reads the
/// Secret in the app namespace with `get_opt` and checks that `key` is present
/// in `.data` or `.string_data`. Returns one message per missing ref in
/// BTreeMap key order (deterministic). An empty vec means all refs resolve.
///
/// `Literal` and `Claim` refs are ignored (see [`unresolved_env_secret_refs`]).
async fn check_env_secret_refs(
    env: &std::collections::BTreeMap<String, operator_core::EnvValue>,
    client: &Client,
    namespace: &str,
) -> Result<(Vec<String>, Option<String>), ReconcileError> {
    use operator_core::{EnvRef, EnvValue};
    // Collect the (var_name, secret_name, key) tuples we need to check.
    // Same iteration order as unresolved_env_secret_refs (BTreeMap).
    let mut checks: Vec<(String, String, String)> = Vec::new();
    for (var_name, value) in env.iter() {
        let path = match value {
            EnvValue::Ref(EnvRef::Secret(p)) => p,
            _ => continue,
        };
        let Some(slash) = path.find('/') else {
            continue; // malformed — webhook already rejected these
        };
        checks.push((
            var_name.clone(),
            path[..slash].to_string(),
            path[slash + 1..].to_string(),
        ));
    }
    if checks.is_empty() {
        return Ok((Vec::new(), None));
    }
    let api: Api<Secret> = Api::namespaced(client.clone(), namespace);
    let mut missing: Vec<String> = Vec::new();
    // 2.22c (D6): hash the RESOLVED values as we go, in the pass that already
    // fetches each Secret. Values are hashed and dropped — never logged,
    // never stored, never returned. Sorted by (secret, key) so the digest is
    // a function of the configuration and not of map iteration order.
    let mut material: Vec<(String, String, Vec<u8>)> = Vec::new();
    for (var_name, secret_name, key) in &checks {
        // 2.22c (D7): name WHICH of the two causes it is, and in which
        // namespace. This match already knows — the `None` arm is "no such
        // Secret" and a failed key lookup is "wrong key" — and the previous
        // version collapsed both into one bool and reported "not found OR
        // missing key", so the operator raised a question it then refused to
        // answer. The namespace was in scope the whole time and unnamed,
        // even though sealing into the wrong one is the likeliest way here.
        let detail = match api.get_opt(secret_name).await? {
            None => Some(format!(
                "no Secret \"{secret_name}\" in namespace \"{namespace}\""
            )),
            Some(secret) => {
                if secret_carries_key(&secret, key) {
                    if let Some(v) = secret.data.as_ref().and_then(|d| d.get(key)) {
                        material.push((secret_name.clone(), key.clone(), v.0.clone()));
                    }
                    None
                } else {
                    Some(format!(
                        "Secret \"{secret_name}\" exists in namespace \"{namespace}\" \
                         but carries no key \"{key}\"{}",
                        describe_available_keys(&secret)
                    ))
                }
            }
        };
        if let Some(detail) = detail {
            missing.push(format!(
                "env {var_name} → secret \"{secret_name}/{key}\": {detail}"
            ));
        }
    }
    let digest =
        (missing.is_empty() && !material.is_empty()).then(|| env_config_digest(&mut material));
    Ok((missing, digest))
}

/// SSA-apply a per-workload copy of the derived pull-secret.
/// Project the SourceCredential's derived pull-secret into the workload
/// namespace, owned by every Application that consumes it (2.22b / D13).
///
/// This Secret has TWO dependencies, and neither is expressible as a single
/// controlling ownerReference — which is what left it owned by nobody:
///
///  * **The SourceCredential it is derived from** lives in another namespace,
///    and Kubernetes forbids cross-namespace owner references (the GC reads
///    the owner as absent). That half is the SourceCredential's finalizer,
///    which sweeps by [`SOURCE_CREDENTIAL_LABEL`] — so the copy carries that
///    label from here on, which is exactly what it was missing.
///  * **The Applications that pull through it** are several, in this
///    namespace, and the copy is named after the CREDENTIAL, so they share
///    one object. A controlling ownerRef from any one of them would
///    cascade-delete a Secret its neighbours still need.
///
/// The second half is what `ownerReferences` being a LIST is for: the garbage
/// collector removes a dependent only when **all** its owners are gone, so
/// adding one non-controller entry per consuming Application gives reference
/// counting for free, executed by the apiserver.
///
/// The field manager is per-Application deliberately. Server-side apply owns
/// `metadata.ownerReferences` as a map keyed by `uid`, so each Application's
/// entry belongs to its own manager and they coexist; a single shared manager
/// would prune whichever entry it did not send this time, and two apps would
/// take turns evicting each other.
async fn apply_pull_secret_copy(
    client: &Client,
    namespace: &str,
    name: &str,
    cred_name: &str,
    dockercfg: &str,
    app: &Application,
) -> Result<(), ReconcileError> {
    let api: Api<Secret> = Api::namespaced(client.clone(), namespace);
    let owner = owner_reference(app);
    let payload = json!({
        "apiVersion": "v1",
        "kind": "Secret",
        "metadata": {
            "name": name,
            "namespace": namespace,
            "labels": {
                "apprafter.io/managed-by": "apprafter",
                "apprafter.io/source-credential": cred_name,
            },
            "ownerReferences": [{
                "apiVersion": owner.api_version,
                "kind": owner.kind,
                "name": owner.name,
                "uid": owner.uid,
                // NOT the controller: no single Application decides whether a
                // shared Secret exists. `blockOwnerDeletion` is likewise off —
                // this must never hold up deleting an app.
                "controller": false,
                "blockOwnerDeletion": false,
            }],
        },
        "type": "kubernetes.io/dockerconfigjson",
        "stringData": { ".dockerconfigjson": dockercfg }
    });
    let per_app = PatchParams::apply(&format!(
        "{FIELD_MANAGER}.app.{}",
        app.metadata.name.as_deref().unwrap_or("unknown")
    ))
    .force();
    api.patch(name, &per_app, &Patch::Apply(&payload)).await?;
    Ok(())
}

/// Set the Deployment's `imagePullSecrets` to the projected copy.
fn set_image_pull_secret(deployment: &mut Deployment, secret_name: &str) {
    if let Some(spec) = deployment.spec.as_mut() {
        if let Some(pod) = spec.template.spec.as_mut() {
            pod.image_pull_secrets = Some(vec![LocalObjectReference {
                name: secret_name.to_string(),
            }]);
        }
    }
}

fn application_status_unchanged(
    existing: Option<&ApplicationStatus>,
    desired: &ApplicationStatus,
) -> bool {
    let Some(existing) = existing else {
        return false;
    };
    let conditions_match = |a: &[ApplicationCondition], b: &[ApplicationCondition]| -> bool {
        a.len() == b.len()
            && a.iter().zip(b.iter()).all(|(ca, cb)| {
                ca.type_ == cb.type_
                    && ca.status == cb.status
                    && ca.reason == cb.reason
                    && ca.message == cb.message
                    && ca.observed_generation == cb.observed_generation
            })
    };
    let a_conds = existing.conditions.as_deref().unwrap_or(&[]);
    let b_conds = desired.conditions.as_deref().unwrap_or(&[]);
    existing.phase == desired.phase
        && existing.observed_generation == desired.observed_generation
        && existing.endpoint_url == desired.endpoint_url
        && existing.image == desired.image
        && existing.environment == desired.environment
        && existing.last_applied_spec == desired.last_applied_spec
        && existing.env_config == desired.env_config
        && existing.recommended_resources == desired.recommended_resources
        && existing.pending_migration == desired.pending_migration
        && conditions_match(a_conds, b_conds)
}

async fn apply_status_if_changed(
    client: &Client,
    app: &Application,
    namespace: &str,
    name: &str,
    status: &ApplicationStatus,
    pp: &PatchParams,
) -> Result<(), ReconcileError> {
    if application_status_unchanged(app.status.as_ref(), status) {
        debug!(%name, %namespace, "Application status unchanged — skipping patch_status");
        return Ok(());
    }
    let api: Api<Application> = Api::namespaced(client.clone(), namespace);
    let payload = json!({
        "apiVersion": "apprafter.io/v1alpha1",
        "kind": "Application",
        "metadata": { "name": name },
        "status": status,
    });
    api.patch_status(name, pp, &Patch::Apply(&payload)).await?;
    Ok(())
}

/// Serialize an arbitrary k8s-openapi type and inject the
/// `apiVersion` + `kind` fields the apiserver requires for SSA.
fn into_apply_payload<T: serde::Serialize>(
    api_version: &str,
    kind: &str,
    obj: &T,
) -> Result<Value, serde_json::Error> {
    let mut value = serde_json::to_value(obj)?;
    if let Value::Object(map) = &mut value {
        map.insert(
            "apiVersion".to_string(),
            Value::String(api_version.to_string()),
        );
        map.insert("kind".to_string(), Value::String(kind.to_string()));
    }
    Ok(value)
}

/// Cluster-internal FQDN for the rendered Service.
fn cluster_internal_endpoint_url(service: &str, namespace: &str, port: i32) -> String {
    format!("http://{service}.{namespace}.svc.cluster.local:{port}")
}

/// Build a fresh `ApplicationStatus` from the Application's
/// observed generation + reconcile result.
fn build_status(
    app: &Application,
    phase: &str,
    conditions: Vec<ApplicationCondition>,
    endpoint_url: Option<String>,
) -> ApplicationStatus {
    ApplicationStatus {
        phase: Some(phase.to_string()),
        observed_generation: app.metadata.generation,
        conditions: Some(conditions),
        endpoint_url,
        image: None,
        // 2.9 (ADR 0044): surface the per-CR active environment so
        // consumers see which `spec.environment` override resolved.
        environment: app.spec.environment.clone(),
        // 2.16b Task 7: `None` here omits `lastAppliedSpec` from this SSA
        // payload (skip_serializing_if), so this status write does not
        // clobber a baseline stamped by the classifier's own apply. The
        // stamp itself lands with a later 2.16b reconcile task.
        last_applied_spec: None,
        // 2.22c: carried forward rather than recomputed here. `build_status`
        // has no access to the resolved secrets, and the success path
        // overwrites this with the fresh digest before applying; every other
        // caller genuinely wants the previous value preserved.
        env_config: existing_env_config(app),
        // 2.16e: VPA recommendations are written by a later task; None
        // here omits the field from the SSA payload (skip_serializing_if).
        recommended_resources: None,
        recent_problems: Vec::new(),
        pending_migration: None,
    }
}

fn detect_changes_against_baseline(
    app: &Application,
    baseline_spec: Option<&ApplicationSpec>,
    new_eff: &ApplicationBaseSpec,
) -> (
    Vec<DestructiveChange>,
    Option<DestructiveChange>,
    Vec<String>,
) {
    let Some(baseline_spec) = baseline_spec else {
        return (Vec::new(), None, Vec::new());
    };
    if *baseline_spec == app.spec {
        return (Vec::new(), None, Vec::new());
    }
    let old_eff = effective_baseline(baseline_spec);
    let candidates = ApplicationMigrationStrategy::detect_all(&old_eff, new_eff, &app.name_any());
    let change = candidates.first().cloned();
    let soft_notes = if change.is_none() {
        soft_destructive_notes(&old_eff, new_eff)
    } else {
        Vec::new()
    };
    (candidates, change, soft_notes)
}

fn effective_spec_digest(spec: &ApplicationBaseSpec) -> String {
    let bytes = serde_json::to_vec(spec).unwrap_or_default();
    let mut hasher = Sha256::new();
    hasher.update(&bytes);
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(16);
    for b in &digest[..8] {
        use std::fmt::Write;
        let _ = write!(&mut hex, "{b:02x}");
    }
    hex
}

fn pending_approval_annotation(app: &Application) -> Option<&str> {
    app.metadata
        .annotations
        .as_ref()
        .and_then(|a| a.get(ANN_APPROVE_MIGRATION))
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
}

async fn approve_migration_plan_status(
    client: &Client,
    namespace: &str,
    plan_name: &str,
) -> Result<(), ReconcileError> {
    let api: Api<MigrationPlan> = Api::namespaced(client.clone(), namespace);
    let patch = json!({
        "status": {
            "phase": "approved",
        }
    });
    api.patch_status(plan_name, &PatchParams::default(), &Patch::Merge(&patch))
        .await?;
    Ok(())
}

async fn clear_approve_migration_annotation(
    client: &Client,
    namespace: &str,
    app_name: &str,
) -> Result<(), ReconcileError> {
    let api: Api<Application> = Api::namespaced(client.clone(), namespace);
    let patch = json!({
        "metadata": {
            "annotations": {
                ANN_APPROVE_MIGRATION: Value::Null,
            }
        }
    });
    api.patch(app_name, &PatchParams::default(), &Patch::Merge(&patch))
        .await?;
    Ok(())
}

fn pending_migration_summary(plan: &MigrationPlan) -> PendingMigrationStatus {
    let classifications = plan
        .spec
        .risks
        .as_ref()
        .map(|r| {
            r.classifications
                .as_ref()
                .filter(|c| !c.is_empty())
                .cloned()
                .unwrap_or_else(|| {
                    if !r.classification.is_empty() {
                        vec![r.classification.clone()]
                    } else {
                        Vec::new()
                    }
                })
        })
        .unwrap_or_default();
    let changes_count = plan
        .spec
        .changes
        .as_ref()
        .map(|c| u32::try_from(c.len()).unwrap_or(u32::MAX))
        .filter(|&n| n > 0)
        .unwrap_or(1);
    PendingMigrationStatus {
        plan: plan.name_any(),
        classifications,
        changes_count,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum WorkloadHealth {
    Ready,
    ScaledToZero,
    Progressing {
        ready_replicas: i32,
        desired_replicas: i32,
        message: String,
    },
    Degraded {
        ready_replicas: i32,
        desired_replicas: i32,
        reason: String,
        message: String,
    },
}

const FAILING_WAIT_REASONS: &[&str] = &[
    "CrashLoopBackOff",
    "ImagePullBackOff",
    "ErrImagePull",
    "CreateContainerConfigError",
    "CreateContainerError",
    "InvalidImageName",
    "RunContainerError",
];

fn needs_pod_inspection(dep: &Deployment) -> bool {
    let desired = dep.spec.as_ref().and_then(|s| s.replicas).unwrap_or(1);
    if desired == 0 {
        return false;
    }
    let Some(st) = dep.status.as_ref() else {
        return true;
    };
    let ready = st.ready_replicas.unwrap_or(0);
    let updated = st.updated_replicas.unwrap_or(0);
    let unavailable = st.unavailable_replicas.unwrap_or(0);
    ready < desired || updated < desired || unavailable > 0
}

async fn list_deployment_pods(client: &Client, namespace: &str, app_name: &str) -> Vec<Pod> {
    let api: Api<Pod> = Api::namespaced(client.clone(), namespace);
    let lp = ListParams::default().labels(&format!("app.kubernetes.io/name={app_name}"));
    match api.list(&lp).await {
        Ok(list) => list.items,
        Err(e) => {
            warn!(%app_name, %namespace, error = %e, "could not list workload pods for health check");
            Vec::new()
        }
    }
}

fn pod_failing_status(pod: &Pod) -> Option<(String, String)> {
    if pod.metadata.deletion_timestamp.is_some() {
        return None;
    }
    let pod_name = pod.name_any();
    let status = pod.status.as_ref()?;
    let all_statuses = status
        .init_container_statuses
        .iter()
        .flatten()
        .chain(status.container_statuses.iter().flatten());
    for cs in all_statuses {
        let restarts = if cs.restart_count > 0 {
            let suffix = if cs.restart_count == 1 { "" } else { "s" };
            format!(" ({} restart{suffix})", cs.restart_count)
        } else {
            String::new()
        };
        if let Some(waiting) = cs.state.as_ref().and_then(|s| s.waiting.as_ref()) {
            if let Some(reason) = waiting.reason.as_deref() {
                if FAILING_WAIT_REASONS.contains(&reason) {
                    let detail = waiting
                        .message
                        .as_deref()
                        .map(str::trim)
                        .filter(|m| !m.is_empty())
                        .map(|m| format!(": {m}"))
                        .unwrap_or_default();
                    return Some((
                        reason.to_string(),
                        format!(
                            "pod {pod_name} container {} {reason}{restarts}{detail}",
                            cs.name
                        ),
                    ));
                }
            }
        }
        let terminated = cs
            .state
            .as_ref()
            .and_then(|s| s.terminated.as_ref())
            .or_else(|| cs.last_state.as_ref().and_then(|s| s.terminated.as_ref()));
        if let Some(term) = terminated {
            if term.reason.as_deref() == Some("OOMKilled") || term.exit_code == 137 {
                return Some((
                    "OOMKilled".to_string(),
                    format!(
                        "pod {pod_name} container {} OOMKilled{restarts} (exit 137)",
                        cs.name
                    ),
                ));
            }
        }
    }
    None
}

fn assess_workload_health(dep: &Deployment, pods: &[Pod]) -> WorkloadHealth {
    let desired_replicas = dep.spec.as_ref().and_then(|s| s.replicas).unwrap_or(1);
    if desired_replicas == 0 {
        return WorkloadHealth::ScaledToZero;
    }
    let ready_replicas = dep
        .status
        .as_ref()
        .and_then(|s| s.ready_replicas)
        .unwrap_or(0);

    for pod in pods {
        if let Some((reason, message)) = pod_failing_status(pod) {
            return WorkloadHealth::Degraded {
                ready_replicas,
                desired_replicas,
                reason,
                message,
            };
        }
    }

    if let Some(conditions) = dep.status.as_ref().and_then(|s| s.conditions.as_ref()) {
        if let Some(stalled) = conditions.iter().find(|c| {
            c.type_ == "Progressing"
                && c.status == "False"
                && c.reason.as_deref() == Some("ProgressDeadlineExceeded")
        }) {
            return WorkloadHealth::Degraded {
                ready_replicas,
                desired_replicas,
                reason: "ProgressDeadlineExceeded".to_string(),
                message: stalled
                    .message
                    .clone()
                    .unwrap_or_else(|| "Deployment exceeded its progress deadline".to_string()),
            };
        }
    }

    if ready_replicas == 0 {
        return WorkloadHealth::Progressing {
            ready_replicas,
            desired_replicas,
            message: format!("0/{desired_replicas} replicas ready; workload starting"),
        };
    }

    WorkloadHealth::Ready
}

fn workload_healthy_condition(
    health: &WorkloadHealth,
    previous: &[ApplicationCondition],
) -> ApplicationCondition {
    let (status, reason, message) = match health {
        WorkloadHealth::Ready => (
            "True",
            "Available".to_string(),
            "Workload Deployment has ready replicas.".to_string(),
        ),
        WorkloadHealth::ScaledToZero => (
            "True",
            "ScaledToZero".to_string(),
            "Workload Deployment is scaled to 0 replicas.".to_string(),
        ),
        WorkloadHealth::Progressing { message, .. } => (
            "False",
            REASON_WORKLOAD_PROGRESSING.to_string(),
            message.clone(),
        ),
        WorkloadHealth::Degraded {
            reason, message, ..
        } => ("False", reason.clone(), message.clone()),
    };
    let last_transition_time = previous
        .iter()
        .find(|c| c.type_ == COND_WORKLOAD_HEALTHY && c.status == status && c.reason == reason)
        .map(|c| c.last_transition_time.clone())
        .unwrap_or_else(|| jiff::Timestamp::now().to_string());
    ApplicationCondition {
        type_: COND_WORKLOAD_HEALTHY.to_string(),
        status: status.to_string(),
        last_transition_time,
        reason,
        message,
        observed_generation: None,
    }
}

/// 2.16b Task 9 (R1-H1): app-scope MigrationPlans are created in
/// the Application's own namespace (Task 8), so the blocking-plan
/// finder searches *there*, not the platform `apprafter-system`.
/// Pure + trivial for unit-testability of the namespace choice.
fn blocking_plan_namespace(app_ns: &str) -> String {
    app_ns.to_string()
}

/// 2.16b (R3-mn-d): the human notes for SOFT-destructive changes from
/// `old` → `new` (two **effective** specs). Soft-destructive changes are
/// NOT gated (no MigrationPlan) but SHOULD surface a `SoftDestructiveChange`
/// Kubernetes Event so operators notice a potentially-disruptive-but-allowed
/// edit rolled through.
///
/// This is the deliberate COMPLEMENT of
/// [`ApplicationMigrationStrategy::detect_destructive`]: every op the
/// classifier treats as HARD (env-ref removal, needs-removal, image-*repo*
/// change, scale-to-zero, public-visibility/domain change) is intentionally
/// absent here — those pause the app and already surface a MigrationPlan.
/// The soft set is:
///
///   * env **literal** removal → `removed env <KEY> (literal)`
///   * `needs.*.size` change (provisioner-guarded — V14) → `changed <key> size`
///   * image **tag** change (repo unchanged) → `image tag <old>→<new>`
///   * scale-DOWN N→M with M>0 → `scaled down <N>→<M>`
///
/// Order is deterministic (env keys by BTreeMap order, then needs by
/// `Needs::entries`' fixed order, then image, then scale) so the joined
/// Event note is stable across reconciles.
fn soft_destructive_notes(old: &ApplicationBaseSpec, new: &ApplicationBaseSpec) -> Vec<String> {
    let mut notes: Vec<String> = Vec::new();

    // Env LITERAL removal (a ref removal is HARD — handled by the classifier).
    let new_env_keys: Vec<&String> = new
        .env
        .as_ref()
        .map(|m| m.keys().collect())
        .unwrap_or_default();
    if let Some(old_env) = old.env.as_ref() {
        for (key, value) in old_env {
            if new_env_keys.contains(&key) {
                continue;
            }
            if let EnvValue::Literal(_) = value {
                notes.push(format!("removed env {key} (literal)"));
            }
        }
    }

    // needs.*.size changes on a need present on BOTH sides.
    // (Removed needs and selector changes are HARD; added needs are neutral.)
    let old_map = needs_by_key(old.needs.as_ref());
    let new_map = needs_by_key(new.needs.as_ref());
    for (key, old_need) in &old_map {
        let Some(new_need) = new_map.get(key) else {
            continue; // removed — hard, not soft
        };
        if old_need.size != new_need.size {
            notes.push(format!("changed {key} size"));
        }
    }

    // Image TAG change (repo unchanged; a repo change is HARD). Only when both
    // sides carry an image AND the repository is identical — the differing
    // suffix is the tag.
    if let (Some(old_img), Some(new_img)) = (old.image.as_deref(), new.image.as_deref()) {
        if old_img != new_img && image_repo(old_img) == image_repo(new_img) {
            notes.push(format!("image tag {old_img}→{new_img}"));
        }
    }

    // Scale-DOWN N→M, M>0 (scale-to-zero is HARD; scale-up is neutral).
    // `replicas` resolves to 1 at render time (application.cue), matching the
    // classifier's REPLICAS_RENDER_DEFAULT.
    const REPLICAS_RENDER_DEFAULT: i32 = 1;
    let old_r = old.replicas.unwrap_or(REPLICAS_RENDER_DEFAULT);
    let new_r = new.replicas.unwrap_or(REPLICAS_RENDER_DEFAULT);
    if new_r > 0 && new_r < old_r {
        notes.push(format!("scaled down {old_r}→{new_r}"));
    }

    notes
}

/// 2.16b S7.1: classify a `soft_destructive_notes` note-string into a STABLE
/// machine trigger label (distinct from the human note). The label is what
/// tags the `apprafter_soft_destructive_total` metric and drives
/// [`soft_event_type`]'s Warning-vs-Normal escalation. The mapping mirrors
/// the note prefixes `soft_destructive_notes` emits, in the same order:
///
///   * `removed env <KEY> (literal)` → `env-literal-removal`
///   * `changed <key> size`          → `needs-size-change`
///   * `image tag <old>→<new>`       → `image-tag-change`
///   * `scaled down <N>→<M>`         → `scale-down`
///
/// An unrecognised note (should never happen — every note is one of the
/// above) maps to `soft-other`, which is treated as Normal.
fn soft_note_trigger(note: &str) -> &'static str {
    if note.starts_with("removed env ") {
        "env-literal-removal"
    } else if note.ends_with(" size") {
        "needs-size-change"
    } else if note.starts_with("image tag ") {
        "image-tag-change"
    } else if note.starts_with("scaled down ") {
        "scale-down"
    } else {
        "soft-other"
    }
}

/// 2.16b S7.1 + 2.16i: escalate the Kubernetes Event severity for a
/// soft-destructive trigger. Env-literal removal (a workload may silently lose
/// a required value) and scale-DOWN N→M (capacity/availability drop) publish a
/// `Warning`; every other soft op (image-tag change, `needs.*.size` change)
/// stays `Normal`. `needs.*.selector` is now a HARD gated `data-migration`
/// change (2.16i) and no longer flows through soft events.
fn soft_event_type(trigger: &str) -> EventType {
    match trigger {
        "env-literal-removal" | "scale-down" => EventType::Warning,
        _ => EventType::Normal,
    }
}

/// 2.16b: build a per-reconcile `Recorder` publishing Events against the
/// given `Application`. Constructing per-reconcile keeps `reconcile` pure;
/// `Recorder::new` is cheap (wires an Api + reference). Mirrors the scheduler
/// / provisioner / platform-stack `build_recorder`.
fn build_recorder(client: &Client, app: &Application) -> ObjectRecorder {
    let reporter = Reporter {
        controller: EVENT_REPORTER_CONTROLLER.into(),
        instance: std::env::var("POD_NAME").ok(),
    };
    let reference: ObjectReference = app.object_ref(&());
    ObjectRecorder::new(client.clone(), reporter, reference)
}

/// 2.16b: flatten a `Needs` block into a `key → ServiceNeed` map keyed on
/// the stable `needs.<type>[.<name>]` key (matching the classifier's
/// `needs_keys`). Disk entries carry no `ServiceNeed` (`selector`/`size`
/// live on services) so they're skipped — a disk `size` change is handled
/// by the 2.6b PVC-expansion path, not here.
fn needs_by_key(needs: Option<&Needs>) -> BTreeMap<String, operator_core::ServiceNeed> {
    let mut out = BTreeMap::new();
    let Some(needs) = needs else {
        return out;
    };
    for (ty, entry) in needs.entries() {
        let Some(service) = entry.service else {
            continue;
        };
        let key = match entry.name {
            Some(name) => format!("needs.{ty}.{name}"),
            None => format!("needs.{ty}"),
        };
        out.insert(key, service);
    }
    out
}

/// 2.16b Task 11: delete every app-namespace MigrationPlan gating the
/// `(app_name, env)` key EXCEPT `keep` (best-effort). Lists the plans in
/// the app namespace, filters to the key via [`plans_to_delete`], and
/// deletes each — a 404 is tolerated (the plan already cascaded / a
/// concurrent reconcile removed it). This enforces "≤1 live plan per key"
/// (R2-mn4 / R3-M1) and is the supersede (`keep = Some(new_plan)`) /
/// consume / cleanup (`keep = None`) delete. A list failure propagates
/// (the reconcile retries); an individual delete failure that is NOT a 404
/// propagates too so a genuine RBAC / apiserver fault surfaces rather than
/// silently leaving a stale gate.
async fn delete_all_key_plans_except(
    client: &Client,
    app_ns: &str,
    key: &PlanKey,
    keep: Option<&str>,
) -> Result<(), ReconcileError> {
    let (app_name, env) = key;
    let api: Api<MigrationPlan> = Api::namespaced(client.clone(), &blocking_plan_namespace(app_ns));
    let list = api.list(&Default::default()).await?;
    for name in plans_to_delete(&list.items, app_name, env, keep) {
        match api.delete(&name, &DeleteParams::default()).await {
            Ok(_) => {
                info!(%app_name, %env, plan = %name, "deleted superseded/consumed MigrationPlan");
            }
            Err(kube::Error::Api(e)) if e.code == 404 => {
                debug!(plan = %name, "MigrationPlan already gone on delete (404, tolerated)");
            }
            Err(e) => return Err(e.into()),
        }
    }
    Ok(())
}

/// 2.16b Task 11: SSA-apply a freshly-built MigrationPlan into the app's
/// own namespace (2.16b co-locates the plan with the Application it gates).
/// The plan already carries its `metadata.name`/`namespace` +
/// controller-ownerRef (from [`ApplicationMigrationStrategy::create_plan_for`]);
/// this serializes it, injects the `apiVersion`/`kind` SSA requires, and
/// applies under [`FIELD_MANAGER`] (`apprafter-operator` — the operator owns
/// the plan). The RBAC `migrationplans` ClusterRole grants `create`/`patch`
/// cluster-wide, so the write into any app namespace succeeds.
async fn ssa_apply_plan(
    client: &Client,
    app_ns: &str,
    plan: &MigrationPlan,
    pp: &PatchParams,
) -> Result<(), ReconcileError> {
    let name = plan
        .metadata
        .name
        .as_deref()
        .unwrap_or_default()
        .to_string();
    let payload = into_apply_payload("apprafter.io/v1alpha1", "MigrationPlan", plan)?;
    let api: Api<MigrationPlan> = Api::namespaced(client.clone(), app_ns);
    api.patch(&name, pp, &Patch::Apply(&payload)).await?;
    Ok(())
}

/// Pure application-scope match: the plan targets this exact
/// `(app_name, app_namespace)` and — when `environment` is `Some` —
/// this environment (a `None` environment wildcards). The blocking-vs-not
/// distinction is NOT applied here — the state machine (`plan_state`) needs
/// completed/rejected/failed plans too, and applies `plan_is_blocking` when
/// it buckets. Pure — unit testable without a client.
fn plan_scope_matches(
    plan: &MigrationPlan,
    app_name: &str,
    app_namespace: &str,
    environment: Option<&str>,
) -> bool {
    if plan.spec.scope.type_ != "application" {
        return false;
    }
    let Some(app_scope) = &plan.spec.scope.application else {
        return false;
    };
    if app_scope.ref_.name != app_name || app_scope.ref_.namespace != app_namespace {
        return false;
    }
    match environment {
        Some(e) => app_scope.environment == e,
        None => true,
    }
}

/// 2.16b Task 11: the (at most one) MigrationPlan for this key REGARDLESS
/// of phase — the state machine's bucketer (`plan_state`) needs to see a
/// `completed` plan (→ `ConsumeApply`) and a `rejected`/relic plan (→
/// cleanup). Pure scope match (no blocking filter) — unit testable without
/// a client; [`find_any_key_plan`] wraps it.
fn pick_any_key_plan(
    plans: Vec<MigrationPlan>,
    app_name: &str,
    app_namespace: &str,
    environment: Option<&str>,
) -> Option<MigrationPlan> {
    plans
        .into_iter()
        .find(|plan| plan_scope_matches(plan, app_name, app_namespace, environment))
}

/// 2.16b Task 11: find the (at most one) key-matching MigrationPlan of ANY
/// phase in the app namespace (2.16b app-scope plans live there). Returns
/// completed / rejected / failed plans too (no blocking filter), so
/// [`plan_state`] can bucket them for the `ConsumeApply` / cleanup arms of
/// the state machine.
async fn find_any_key_plan(
    client: &Client,
    app_name: &str,
    app_namespace: &str,
    environment: Option<&str>,
) -> Result<Option<MigrationPlan>, ReconcileError> {
    let api: Api<MigrationPlan> =
        Api::namespaced(client.clone(), &blocking_plan_namespace(app_namespace));
    let list = api.list(&Default::default()).await?;
    Ok(pick_any_key_plan(
        list.items,
        app_name,
        app_namespace,
        environment,
    ))
}

/// 2.16b-sec N-3: why a completed, trigger-matching MigrationPlan re-gated
/// at consume time — the distinguishable reason surfaced on the user-facing
/// Warning Event (and the `apprafter_migration_regate_total` metric label).
/// The two cases are qualitatively different for a user reading the Event:
/// a `HashMissing` plan carried NO approval hash (legacy / forged), while a
/// `HashMismatch` plan's approval was for a DIFFERENT spec than the one now
/// pending (the spec drifted after approval — the S-4 vector).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RegateReason {
    /// The completed plan has no / an empty `approvedSpecHash`.
    HashMissing,
    /// The plan's stamped hash is present but ≠ the current change's hash.
    HashMismatch,
}

impl RegateReason {
    /// The k8s Event `reason` (a distinguishable, machine-greppable token —
    /// the review wants the reason itself distinguishable, and the Recorder
    /// takes an arbitrary reason string).
    pub fn as_reason(self) -> &'static str {
        match self {
            RegateReason::HashMissing => "HashMissing",
            RegateReason::HashMismatch => "HashMismatch",
        }
    }

    /// Stable metric label (same token as the Event reason).
    pub fn as_label(self) -> &'static str {
        self.as_reason()
    }
}

/// 2.16b-sec N-3: classify WHY a re-gating plan failed its approval hash.
/// Recomputed in the reconcile from the plan object in scope (rather than
/// threaded through the pure `plan_state` enum, to keep that enum stable) —
/// but the classification itself is a pure function of the plan's stamped
/// `approvedSpecHash`: `None` / empty → [`RegateReason::HashMissing`];
/// present (but, by construction of the `Relic` bucket, ≠ the current hash)
/// → [`RegateReason::HashMismatch`]. Only meaningful for a completed,
/// trigger-matching plan that `plan_state` demoted to `Relic` on a hash
/// failure; a live (blocking) stale gate is NOT a re-gate of an approval and
/// does not go through this path.
fn regate_reason(plan: &MigrationPlan) -> RegateReason {
    let hash_missing = plan
        .spec
        .trigger
        .approved_spec_hash
        .as_deref()
        .is_none_or(str::is_empty);
    if hash_missing {
        RegateReason::HashMissing
    } else {
        RegateReason::HashMismatch
    }
}

/// 2.16b-sec N-3: is this completed plan a re-gate CANDIDATE — i.e. did it
/// complete AND match the current change's trigger tuple, so that
/// `plan_state` demoting it to `Relic` can ONLY be an approval-hash failure
/// (S-4 drift or a hashless/forged plan)? A `BlockingMismatch` relic (a live
/// stale gate) or a plain rejected/completed-different-tuple relic is NOT an
/// approval re-gate — the user never approved anything to be re-asked, so no
/// re-gate Event is warranted. Pure: mirrors the completed-branch guard in
/// `plan_state`.
fn is_hash_regate(plan: &MigrationPlan, current: &DestructiveChange) -> bool {
    let phase = plan
        .status
        .as_ref()
        .and_then(|s| s.phase.as_deref())
        .unwrap_or("pending-approval");
    let trigger_matches =
        plan.spec.trigger.type_ == current.trigger_type && plan.spec.trigger.field == current.field;
    phase == "completed" && trigger_matches
}

/// 2.16b-sec N-3: build the user-facing re-gate Warning Event. Kept pure (no
/// client / recorder) so a unit test can assert its shape. The `note`
/// explains the ACTION a user must take (re-approve the NEW plan), NOT the
/// internal hash state — a managed-plan user has no operator-log access, so
/// the Event is their only signal that "I approved and it asks again" has a
/// legitimate cause. `plan_name` names the OLD (superseded) plan for context.
fn build_regate_event(reason: RegateReason, plan_name: &str) -> KubeEvent {
    let note = match reason {
        RegateReason::HashMismatch => format!(
            "the change was modified after it was approved — re-approve the new MigrationPlan \
             (superseded plan {plan_name})"
        ),
        RegateReason::HashMissing => format!(
            "the migration plan carried no approval hash and was re-gated — approve the new \
             MigrationPlan (superseded plan {plan_name})"
        ),
    };
    KubeEvent {
        type_: EventType::Warning,
        reason: reason.as_reason().into(),
        note: Some(note),
        action: "Reconcile".into(),
        secondary: None,
    }
}

/// 2.16b-sec N-3: emit the re-gate Warning Event on BOTH the `Application`
/// (via the existing [`build_recorder`] path) and the superseded
/// `MigrationPlan` (a recorder referencing `plan.object_ref(&())`), and bump
/// the `apprafter_migration_regate_total{reason,namespace}` counter. All of
/// it is BEST-EFFORT: a publish failure is `warn!`-logged and never fatal
/// (mirrors the `SoftDestructiveChange` emit) — the re-gate itself already
/// landed via `DeleteThenCreate`, so this is pure observability.
async fn emit_regate_signal(
    ctx: &Context,
    app: &Application,
    plan: &MigrationPlan,
    reason: RegateReason,
) {
    let name = app.name_any();
    let namespace = app.namespace().unwrap_or_default();
    let plan_name = plan.name_any();

    ctx.metrics
        .migration_regate_total
        .with_label_values(&[reason.as_label(), &namespace])
        .inc();

    // On the Application — the object a user watches (`kubectl describe app`,
    // Argo's Events tab, Backstage).
    let app_recorder = build_recorder(&ctx.client, app);
    if let Err(e) = app_recorder
        .publish(build_regate_event(reason, &plan_name))
        .await
    {
        warn!(%name, %namespace, plan = %plan_name, error = %e,
            "failed to publish re-gate Event on the Application (continuing)");
    }
    // On the superseded MigrationPlan itself — so `kubectl describe
    // migrationplan` carries the reason too (the plan is about to be deleted;
    // the Event outlives it briefly / is attached before the supersede).
    let plan_reporter = Reporter {
        controller: EVENT_REPORTER_CONTROLLER.into(),
        instance: std::env::var("POD_NAME").ok(),
    };
    let plan_recorder =
        ObjectRecorder::new(ctx.client.clone(), plan_reporter, plan.object_ref(&()));
    if let Err(e) = plan_recorder
        .publish(build_regate_event(reason, &plan_name))
        .await
    {
        warn!(%name, %namespace, plan = %plan_name, error = %e,
            "failed to publish re-gate Event on the MigrationPlan (continuing)");
    }
}

/// 2.16b Task 11: the (app, env) identity key a MigrationPlan gates,
/// used to scope the "≤1 live plan per key" delete set. Held as an owned
/// pair so the async delete helpers can move it around freely.
type PlanKey = (String, String);

/// 2.16b Task 11: synthesize a stable, human-readable MigrationPlan name
/// for an (app, env) pair — `<app>-<env>-migration-<unix-secs>`. The
/// timestamp gives each superseding plan a fresh name so a delete-then-
/// create never collides with the object it just deleted (which may still
/// be terminating). An empty `env` (the base/default env) collapses to
/// `<app>-migration-<secs>`. Folded to a DNS-1123 name via [`claim_name`]'s
/// per-char fold so any app/env string yields a valid `metadata.name`.
fn plan_name(app: &str, env: &str, now: Timestamp) -> String {
    let secs = now.as_second();
    let raw = if env.is_empty() {
        format!("{app}-migration-{secs}")
    } else {
        format!("{app}-{env}-migration-{secs}")
    };
    let mut out = String::with_capacity(raw.len().min(63));
    for ch in raw.chars() {
        out.push(if ch.is_ascii_alphanumeric() {
            ch.to_ascii_lowercase()
        } else {
            '-'
        });
    }
    out.truncate(63);
    while out.ends_with('-') {
        out.pop();
    }
    out
}

/// 2.16b Task 11: the effective baseline spec — reconstruct an
/// `Application` from the stamped `status.lastAppliedSpec` snapshot and run
/// it through the SAME `effective_spec` unifier the render path uses, under
/// the baseline's OWN `spec.environment` (H4/R2-M2: each side is diffed
/// under its own environment). `effective_spec` reads only `spec.base` +
/// `spec.environments` (never `metadata`), so a `default()` meta on the
/// reconstructed object is sufficient and keeps the diff a pure function of
/// the two specs. Pure — a seam so the reconstruction is unit-testable
/// without a client.
///
/// 2.16c: `effective_spec` is now fallible, but the stamped baseline was
/// itself rendered — hence `effective_spec`-validated — before it was
/// written to `status.lastAppliedSpec`, so an `Err` here is unreachable. The
/// `expect` documents that invariant; an invalid live spec never reaches
/// detection (guarded by the invalid-effective-spec early return in step 1).
fn effective_baseline(baseline_spec: &ApplicationSpec) -> ApplicationBaseSpec {
    let baseline_app = Application {
        metadata: Default::default(),
        spec: baseline_spec.clone(),
        status: None,
    };
    effective_spec(&baseline_app, baseline_spec.environment.as_deref())
        .expect("stamped baseline was effective_spec-validated before being written to status")
}

/// 2.16b Task 11: return the names of app-namespace MigrationPlans that
/// gate the given `(app_name, env)` key and are NOT `keep` — the set a
/// supersede / consume / cleanup delete must remove to enforce "≤1 live
/// plan per key" (R2-mn4 / R3-M1). Scope-matching mirrors
/// [`pick_blocking_plan`]: application-scope, same app name + the plan's
/// `environment` equals `env`. Pure so the filter is unit-testable without
/// a client; the async [`delete_all_key_plans_except`] wraps it.
fn plans_to_delete(
    plans: &[MigrationPlan],
    app_name: &str,
    env: &str,
    keep: Option<&str>,
) -> Vec<String> {
    plans
        .iter()
        .filter(|plan| {
            if plan.spec.scope.type_ != "application" {
                return false;
            }
            let Some(app_scope) = &plan.spec.scope.application else {
                return false;
            };
            app_scope.ref_.name == app_name && app_scope.environment == env
        })
        .filter_map(|plan| plan.metadata.name.clone())
        .filter(|name| Some(name.as_str()) != keep)
        .collect()
}

/// 2.16b Task 11: the `status` payload with `lastAppliedSpec` stamped to
/// `spec` (the RAW current spec snapshot the classifier diffs against),
/// preserving every other field of `base`. Pure seam over the SSA stamp
/// path so the field-set behaviour is unit-testable; the async caller
/// applies the result via [`apply_status`]. `base` carries the status the
/// happy-path reconcile just built (phase / conditions / endpoint / image
/// / environment) — this only fills the one new field.
fn with_stamped_baseline(base: ApplicationStatus, spec: &ApplicationSpec) -> ApplicationStatus {
    ApplicationStatus {
        env_config: base.env_config.clone(),
        last_applied_spec: Some(spec.clone()),
        ..base
    }
}

/// 2.16b Task 11: the Application's `metadata.uid` for the MigrationPlan
/// controller ownerRef, or a clear [`ReconcileError::MissingUid`] when it
/// is absent (the apiserver always assigns one, so this only fires on a
/// hand-built object — defensively surfaced rather than emitting an
/// owner-less plan).
fn app_uid_or(app: &Application) -> Result<&str, ReconcileError> {
    app.metadata
        .uid
        .as_deref()
        .ok_or_else(|| ReconcileError::MissingUid(app.name_any()))
}

/// True once the Application is marked for deletion. The reconcile loop
/// skips deletion-marked objects so it never re-applies children that a
/// cascade delete (Argo CD finalizer) is trying to remove.
fn is_deletion_marked(app: &Application) -> bool {
    app.metadata.deletion_timestamp.is_some()
}

fn has_delete_finalizer(app: &Application) -> bool {
    app.metadata
        .finalizers
        .as_deref()
        .is_some_and(|fs| fs.iter().any(|f| f == APPLICATION_DELETE_FINALIZER))
}

fn application_ar() -> ApiResource {
    ApiResource::from_gvk(&GroupVersionKind::gvk(
        "apprafter.io",
        "v1alpha1",
        "Application",
    ))
}

async fn set_application_finalizers(
    client: &Client,
    namespace: &str,
    name: &str,
    finalizers: Vec<String>,
) -> Result<(), ReconcileError> {
    let api: Api<DynamicObject> =
        Api::namespaced_with(client.clone(), namespace, &application_ar());
    let patch = json!({ "metadata": { "finalizers": finalizers } });
    api.patch(name, &PatchParams::default(), &Patch::Merge(&patch))
        .await?;
    Ok(())
}

async fn reconcile_deleting_application(
    app: &Application,
    ctx: &Arc<Context>,
    namespace: &str,
    name: &str,
    pp: &PatchParams,
) -> Result<Action, ReconcileError> {
    let has_needs = effective_spec(app, app.spec.environment.as_deref())
        .map(|e| e.needs.as_ref().is_some_and(|n| !n.is_empty()))
        .unwrap_or_else(|_| {
            app.spec
                .base
                .as_ref()
                .and_then(|b| b.needs.as_ref())
                .is_some_and(|n| !n.is_empty())
        });
    if !has_needs {
        let remaining: Vec<String> = app
            .metadata
            .finalizers
            .clone()
            .unwrap_or_default()
            .into_iter()
            .filter(|f| f != APPLICATION_DELETE_FINALIZER)
            .collect();
        set_application_finalizers(&ctx.client, namespace, name, remaining).await?;
        ctx.problems.evict(namespace, name);
        return Ok(Action::await_change());
    }

    let env_owned = app.spec.environment.clone().unwrap_or_default();
    let env = env_owned.as_str();
    let key: PlanKey = (name.to_string(), env_owned.clone());
    let delete_change = ApplicationMigrationStrategy::detect_delete(namespace, name);
    let candidates = std::slice::from_ref(&delete_change);
    let plan = find_any_key_plan(
        &ctx.client,
        name,
        namespace,
        app.spec.environment.as_deref(),
    )
    .await?;
    let state = plan_state(plan.as_ref(), &delete_change, candidates);
    let approval_ann = pending_approval_annotation(app);

    match decide(true, state) {
        MigrationDecision::CreatePlan => {
            if approval_ann.is_some() {
                if let Err(e) =
                    clear_approve_migration_annotation(&ctx.client, namespace, name).await
                {
                    warn!(%name, %namespace, error = %e, "could not clear stale approve-migration annotation");
                }
            }
            let mp = ApplicationMigrationStrategy::create_delete_plan_for(
                candidates,
                &plan_name(name, env, jiff::Timestamp::now()),
                namespace,
                name,
                env,
            );
            let mp_name = mp.name_any();
            ssa_apply_plan(&ctx.client, namespace, &mp, pp).await?;
            let status = build_paused_status(
                app,
                namespace,
                &mp_name,
                Some(pending_migration_summary(&mp)),
            );
            apply_status_if_changed(&ctx.client, app, namespace, name, &status, pp).await?;
            Ok(Action::requeue(Duration::from_secs(10)))
        }
        MigrationDecision::DeleteThenCreate => {
            if approval_ann.is_some() {
                if let Err(e) =
                    clear_approve_migration_annotation(&ctx.client, namespace, name).await
                {
                    warn!(%name, %namespace, error = %e, "could not clear stale approve-migration annotation");
                }
            }
            if let Some(relic) = plan.as_ref() {
                if is_hash_regate(relic, &delete_change) {
                    let reason = regate_reason(relic);
                    emit_regate_signal(ctx, app, relic, reason).await;
                }
            }
            delete_all_key_plans_except(&ctx.client, namespace, &key, None).await?;
            let mp = ApplicationMigrationStrategy::create_delete_plan_for(
                candidates,
                &plan_name(name, env, jiff::Timestamp::now()),
                namespace,
                name,
                env,
            );
            let mp_name = mp.name_any();
            ssa_apply_plan(&ctx.client, namespace, &mp, pp).await?;
            let status = build_paused_status(
                app,
                namespace,
                &mp_name,
                Some(pending_migration_summary(&mp)),
            );
            apply_status_if_changed(&ctx.client, app, namespace, name, &status, pp).await?;
            Ok(Action::requeue(Duration::from_secs(10)))
        }
        MigrationDecision::NoOp => {
            let mp_name = plan.as_ref().map(|p| p.name_any()).unwrap_or_default();
            let mp_phase = plan
                .as_ref()
                .and_then(|p| p.status.as_ref())
                .and_then(|s| s.phase.as_deref())
                .unwrap_or("pending-approval");
            let mut requeue = Duration::from_secs(10);
            if let Some(ann_plan) = approval_ann {
                if !mp_name.is_empty() && ann_plan == mp_name && mp_phase == "pending-approval" {
                    approve_migration_plan_status(&ctx.client, namespace, &mp_name).await?;
                    if let Err(e) =
                        clear_approve_migration_annotation(&ctx.client, namespace, name).await
                    {
                        warn!(%name, %namespace, error = %e, "could not clear approve-migration annotation");
                    }
                    requeue = Duration::from_secs(2);
                } else if let Err(e) =
                    clear_approve_migration_annotation(&ctx.client, namespace, name).await
                {
                    warn!(%name, %namespace, error = %e, "could not clear stale approve-migration annotation");
                }
            }
            let status = build_paused_status(
                app,
                namespace,
                &mp_name,
                plan.as_ref().map(pending_migration_summary),
            );
            apply_status_if_changed(&ctx.client, app, namespace, name, &status, pp).await?;
            Ok(Action::requeue(requeue))
        }
        MigrationDecision::BlockFailed => {
            let mp_name = plan.as_ref().map(|p| p.name_any()).unwrap_or_default();
            let status = build_migration_failed_status(app, &mp_name);
            apply_status_if_changed(&ctx.client, app, namespace, name, &status, pp).await?;
            Ok(Action::requeue(Duration::from_secs(30)))
        }
        MigrationDecision::ConsumeApply => {
            delete_all_key_plans_except(&ctx.client, namespace, &key, None).await?;
            let remaining: Vec<String> = app
                .metadata
                .finalizers
                .clone()
                .unwrap_or_default()
                .into_iter()
                .filter(|f| f != APPLICATION_DELETE_FINALIZER)
                .collect();
            set_application_finalizers(&ctx.client, namespace, name, remaining).await?;
            ctx.problems.evict(namespace, name);
            info!(%name, %namespace, "application-delete MigrationPlan completed — stripped finalizer");
            Ok(Action::await_change())
        }
        MigrationDecision::Render | MigrationDecision::DeleteThenRender => {
            Ok(Action::requeue(Duration::from_secs(10)))
        }
    }
}

fn claim_name_for_needs_field(app_name: &str, field: &str) -> Option<String> {
    let rest = field.strip_prefix("needs.")?;
    let mut parts = rest.splitn(2, '.');
    let ty = parts.next()?;
    let entry_name = parts.next();
    Some(claim_name(app_name, ty, entry_name))
}

async fn detect_retained_claim_adoptions(
    client: &Client,
    namespace: &str,
    app_name: &str,
    app_uid: &str,
    effective: &ApplicationBaseSpec,
) -> Result<(Vec<DestructiveChange>, BTreeMap<String, String>), ReconcileError> {
    let Some(needs) = effective.needs.as_ref() else {
        return Ok((Vec::new(), BTreeMap::new()));
    };
    let rc_api: Api<RetainedClaim> = Api::namespaced(client.clone(), "apprafter-system");
    let mut candidates = Vec::new();
    let mut adopted_uids = BTreeMap::new();
    for (service_type, entry) in needs.entries() {
        if entry.disk.as_ref().is_some_and(|d| d.reference.is_some()) {
            continue;
        }
        if entry.service.as_ref().is_some_and(|s| s.ref_.is_some()) {
            continue;
        }
        let cname = claim_name(app_name, &service_type, entry.name.as_deref());
        let claim_key = match entry.name.as_deref() {
            Some(n) if !n.is_empty() => format!("{service_type}.{n}"),
            _ => service_type.clone(),
        };
        let snapshot_name = retained_claim_snapshot_name(namespace, &cname);
        if let Some(rc) = rc_api.get_opt(&snapshot_name).await? {
            if !is_retained_claim_adoption_allowed(&rc, Some(app_uid), None) {
                adopted_uids.insert(cname, rc.metadata.uid.clone().unwrap_or_default());
                candidates.push(
                    ApplicationMigrationStrategy::detect_retained_claim_adoption(
                        &claim_key,
                        &snapshot_name,
                        rc.spec.owner_app_uid.as_deref(),
                    ),
                );
            }
        }
    }
    Ok((candidates, adopted_uids))
}

/// 2.16b (walk-found): carry the stamped `lastAppliedSpec` migration baseline
/// forward on every pause/awaiting status write. [`apply_status`] is a
/// server-side apply under a SINGLE field manager ([`FIELD_MANAGER`],
/// `.force()`), so a status payload that OMITS `lastAppliedSpec` makes the
/// apiserver PRUNE it — the manager relinquishes the field, and no one else
/// owns it. This is NOT "leave it untouched" (the merge-patch mental model the
/// old `last_applied_spec: None` comments assumed). Emitting `None` on a paused
/// write therefore wiped the baseline, so the NEXT reconcile read no baseline,
/// skipped destructive detection, and the gate deleted its own MigrationPlan
/// (the pause self-cancelled in ~200ms). Re-sending the existing baseline keeps
/// the manager's ownership so it survives the pause. Only the render path
/// ([`with_stamped_baseline`]) deliberately overrides it with the new spec.
/// The `envConfig` a previous reconcile recorded (2.22c / D6).
///
/// Carried forward on every status write the way the migration baseline is:
/// `apply_status` is single-field-manager SSA with `.force()`, so a payload
/// omitting the field PRUNES it. A paused or failing reconcile would
/// otherwise erase the drift boundary the CLI reads, which is exactly when a
/// reader most wants it.
fn existing_env_config(app: &Application) -> Option<operator_core::EnvConfigStatus> {
    app.status.as_ref().and_then(|s| s.env_config.clone())
}

/// Compute the next `status.envConfig` from the previous status, the digest
/// read in this reconcile, the timestamp captured immediately after reading
/// the Secrets (before `apply_deployment`), and the applied Deployment's
/// `metadata.creationTimestamp`.
///
/// - Unchanged digest: preserve `previous.changed_at` verbatim (drift
///   boundary, not a heartbeat).
/// - Changed digest with a prior digest (secret rotation on a tracked app):
///   stamp `observed_at` unconditionally so pre-rotation pods are flagged.
/// - First observation (`previous` has no digest: initial deploy, retry after
///   a post-Deployment error before `apply_status`, or operator upgrade on an
///   existing Deployment): clamp to `min(observed_at, deployment_created_at)`
///   so a pod created alongside or before this observation is never falsely
///   flagged as `← old config`.
fn resolve_env_config_status(
    previous: Option<&operator_core::EnvConfigStatus>,
    digest: String,
    observed_at: Timestamp,
    deployment_created_at: Option<Timestamp>,
) -> operator_core::EnvConfigStatus {
    let prev_digest = previous.and_then(|p| p.digest.as_deref());
    let unchanged = prev_digest == Some(digest.as_str());
    let changed_at = if unchanged {
        previous.and_then(|p| p.changed_at.clone())
    } else {
        let stamp = match (prev_digest, deployment_created_at) {
            (None, Some(created)) if created < observed_at => created,
            _ => observed_at,
        };
        Some(stamp.to_string())
    };
    operator_core::EnvConfigStatus {
        digest: Some(digest),
        changed_at,
    }
}

/// The `status.image` already on the object (ADR 0059).
///
/// Every pause / failure status builder must carry this forward. `apply_status`
/// is a whole-object SSA under one forced field manager, so a payload that
/// OMITS a field makes the apiserver PRUNE it — the same trap this file already
/// documents for `endpointURL`. Five builders hard-coded `image: None`, which
/// meant entering a MigrationPlan gate, a claim pause, `EnvSecretMissing` or an
/// invalid effective spec **deleted `status.image` outright**.
///
/// That was benign while nothing read the field. It is fatal once
/// `status.image.previous` is the only rollback target a developer has, because
/// it would be destroyed exactly when the application is in trouble — which is
/// exactly when someone reaches for a rollback.
fn existing_image(app: &Application) -> Option<StatusImage> {
    app.status.as_ref().and_then(|s| s.image.clone())
}

/// Carry `previous` across a fresh resolution (ADR 0059).
///
/// Shifts `previous ← prior.resolved` only when this resolution genuinely
/// MOVED the digest; otherwise carries the prior `previous` forward untouched.
/// Pure, because each non-shift case is a distinct way to destroy the rollback
/// target and none of them is obvious from the call site:
///
///  * a resolve FAILURE writes `resolved: None`. Shifting unconditionally would
///    let a second consecutive registry outage overwrite `previous` with
///    nothing — the target is gone precisely during an incident.
///  * a same-digest re-resolve, after the 60s throttle expires, would set
///    `previous = current`, making rollback a no-op onto the build being
///    escaped.
///  * a first resolution has nothing to shift.
///
/// A manifest tag change (`v1`→`v2`) DOES shift, under the same single rule:
/// the digest moved, and what was running before is a true thing to offer. The
/// record carries the tag it came from so the CLI can say so rather than let a
/// reader assume it was the current tag.
fn shift_previous(
    prior: Option<&StatusImage>,
    new_resolved: Option<&str>,
) -> Option<operator_core::StatusImagePrevious> {
    let prior = prior?;
    let moved = match (prior.resolved.as_deref(), new_resolved) {
        (Some(p), Some(d)) => p != d,
        _ => false,
    };
    if !moved {
        return prior.previous.clone();
    }
    Some(operator_core::StatusImagePrevious {
        resolved: prior.resolved.clone(),
        tag: prior.tag.clone(),
        resolved_at: prior.resolved_at.clone(),
    })
}

/// What one tag→digest resolution attempt leaves behind (ADR 0040).
#[derive(Debug)]
struct ResolutionOutcome {
    /// The reference to render; `None` renders the tag as written.
    rendered: Option<String>,
    /// `status.image` for this reconcile.
    status: StatusImage,
    /// Why the registry could not be read this time, if it could not.
    failure: Option<String>,
}

/// Fold one resolution attempt into what gets rendered and recorded.
///
/// A success renders the fresh digest. A FAILURE renders the digest already
/// running for this same tag, and the tag as written only when there is none
/// (WI-381). Rendering the tag on every failure, as this did until then,
/// changed the pod template from `@sha256:…` to `:tag` on a registry blip and
/// back again on the next success: two rollouts of an unchanged image. The
/// failure is reported by the `ImageResolved` condition instead.
///
/// What runs is read from the `running` Deployment first, whose
/// `ANN_IMAGE_REF` says which reference its digest was rendered for, and
/// from `prior` (`status.image`) only when the Deployment cannot say. The
/// status alone is not enough: it is written at the end of a reconcile, so
/// one that applied a moved tag's Deployment and then failed leaves it
/// naming the build from before the move — and keeping that on a blip rolls
/// the app BACK to it.
///
/// Keeping the digest changes none of ADR 0040's promises. A tag that MOVED
/// is only ever learnt from a successful resolve, which renders the new
/// digest and rolls. A changed reference in the spec does not match the
/// recorded tag, so the digest of the OLD reference is never carried over.
/// And `imagePolicy.resolve: off` never reaches this function.
///
/// `resolvedAt` travels with the kept digest: it is when that digest was last
/// CONFIRMED, never the time of this failed attempt. Stamping it now would
/// let the 60s throttle serve the kept digest as if the registry had just
/// vouched for it; carried over, it is outside the window whenever the
/// throttle is what sent this reconcile to the registry, so the next one
/// asks again. A digest the status never recorded has no such time, so it
/// gets none, and the next reconcile asks again for that reason.
fn resolution_outcome(
    prior: Option<&StatusImage>,
    running: Option<&Deployment>,
    tag: &str,
    attempt: Result<String, oci_resolve::OciResolveError>,
    now: Timestamp,
) -> ResolutionOutcome {
    let (rendered, resolved_at, failure) = match attempt {
        Ok(digest) => (Some(digest), Some(now.to_string()), None),
        Err(e) => {
            let recorded = last_resolved_for(prior, tag);
            let kept = running_digest_for(running, tag).or_else(|| recorded.clone());
            let confirmed_at = match (&kept, &recorded) {
                (Some(kept), Some(recorded)) if kept == recorded => {
                    prior.and_then(|p| p.resolved_at.clone())
                }
                _ => None,
            };
            (kept, confirmed_at, Some(e.to_string()))
        }
    };
    ResolutionOutcome {
        status: StatusImage {
            tag: Some(tag.to_string()),
            resolved: rendered.clone(),
            resolved_at,
            // A kept digest equals `prior.resolved`, and a `None` never
            // shifts, so a failure carries the rollback target forward
            // untouched however many times it repeats (ADR 0059).
            previous: shift_previous(prior, rendered.as_deref()),
            pinned: None,
        },
        rendered,
        failure,
    }
}

/// The digest `status.image` recorded for `tag` — resolved for it, or held
/// by a pin that has since been lifted. The controller writes that field
/// under a forced field manager and it survives an operator restart, unlike
/// anything held in memory. It is the fallback for a Deployment that cannot
/// say what it runs (see [`running_digest_for`]), because it is written last
/// and so can be behind the Deployment.
///
/// Only for the SAME tag string: a spec that now names a different reference
/// must never run the previous reference's image.
fn last_resolved_for(prior: Option<&StatusImage>, tag: &str) -> Option<String> {
    let prior = prior?;
    if prior.tag.as_deref() != Some(tag) {
        return None;
    }
    digest_into_repository_of(prior.resolved.as_deref()?, tag)
}

/// The digest the running Deployment was rendered with for `tag`: its
/// container's image, when its `ANN_IMAGE_REF` names that same reference.
///
/// The annotation is what makes the image usable here. An image alone does
/// not say which reference it came from, and a Deployment rolled out for
/// `:2.0` by a reconcile that then failed would otherwise be "kept" for a
/// spec that has meanwhile gone back to `:1.0`. `None` for a Deployment
/// applied before the annotation existed, so that one falls back to the
/// status.
fn running_digest_for(running: Option<&Deployment>, tag: &str) -> Option<String> {
    let running = running?;
    let rendered_for = running.metadata.annotations.as_ref()?.get(ANN_IMAGE_REF)?;
    if rendered_for != tag {
        return None;
    }
    // The renderer names the application's container after the Deployment.
    let name = running.metadata.name.as_deref()?;
    let image = running
        .spec
        .as_ref()?
        .template
        .spec
        .as_ref()?
        .containers
        .iter()
        .find(|c| c.name == name)?
        .image
        .as_deref()?;
    digest_into_repository_of(image, tag)
}

/// `candidate` when it is a well-formed `sha256` digest reference into
/// `tag`'s own repository: the checks anything spliced into a pod spec in
/// the tag's place has to pass, the same a pin gets. Both sources of a kept
/// digest are the controller's own writes, but they are still objects
/// anyone with write access can edit.
fn digest_into_repository_of(candidate: &str, tag: &str) -> Option<String> {
    let kept = oci_resolve::parse_image_ref(candidate).ok()?;
    let wanted = oci_resolve::parse_image_ref(tag).ok()?;
    let same_repository = kept.host == wanted.host && kept.repository == wanted.repository;
    (kept.is_digest && oci_resolve::is_valid_sha256_digest(&kept.reference) && same_repository)
        .then(|| candidate.to_string())
}

/// The Deployment as it runs now, read only when the lookup FAILED — the one
/// case in which what runs decides what is rendered. An apiserver error here
/// fails the reconcile, as it would a moment later at the Deployment apply:
/// guessing instead is how a blip picks the wrong build.
async fn running_on_failure<T, E>(
    client: &Client,
    namespace: &str,
    name: &str,
    attempt: &Result<T, E>,
) -> Result<Option<Deployment>, ReconcileError> {
    if attempt.is_ok() {
        return Ok(None);
    }
    let api: Api<Deployment> = Api::namespaced(client.clone(), namespace);
    Ok(api.get_opt(name).await?)
}

/// Record on the Deployment which reference its image stands for
/// ([`ANN_IMAGE_REF`]).
fn stamp_image_ref(deployment: &mut Deployment, reference: &str) {
    deployment
        .metadata
        .annotations
        .get_or_insert_with(BTreeMap::new)
        .insert(ANN_IMAGE_REF.to_string(), reference.to_string());
}

/// Hash `(claim_name, generation)` for ready claims whose credential rotation
/// generation is `> 0` (2.16a / WI-223). Returns `None` when no claim has
/// rotated yet so existing workloads never roll spuriously on operator upgrade.
fn claim_credentials_hash(claims: &[ResourceClaim]) -> Option<String> {
    let mut active: Vec<(String, i64)> = claims
        .iter()
        .filter_map(|c| {
            let gen = c
                .status
                .as_ref()?
                .credentials
                .as_ref()?
                .generation
                .unwrap_or(0);
            (gen > 0).then(|| (c.name_any(), gen))
        })
        .collect();
    if active.is_empty() {
        return None;
    }
    active.sort_by(|a, b| a.0.cmp(&b.0));
    let mut hasher = Sha256::new();
    for (name, gen) in active {
        hasher.update(format!("{name}={gen}\n").as_bytes());
    }
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(16);
    for b in &digest[..8] {
        use std::fmt::Write;
        let _ = write!(&mut hex, "{b:02x}");
    }
    Some(hex)
}

fn stamp_claim_credentials_hash(deployment: &mut Deployment, hash: &str) {
    if let Some(tpl) = deployment.spec.as_mut().map(|s| &mut s.template) {
        let meta = tpl.metadata.get_or_insert_with(Default::default);
        meta.annotations.get_or_insert_with(BTreeMap::new).insert(
            operator_core::ANN_CLAIM_CREDENTIALS_HASH.to_string(),
            hash.to_string(),
        );
    }
}

fn existing_baseline(app: &Application) -> Option<ApplicationSpec> {
    app.status
        .as_ref()
        .and_then(|s| s.last_applied_spec.clone())
}

/// Build the Application status payload for the pause path.
/// Preserves `observedGeneration` + `endpointURL` from the
/// previous reconcile (child resources keep running, so the
/// endpoint URL remains live), flips `phase` to
/// `AwaitingMigrationApproval`, and emits two conditions:
///
///   * `Ready=False/MigrationPending` so consumers (Argo CD
///     health Lua, alertmanager) see the platform halted.
///   * `MigrationPending=True` carrying the plan name in
///     `message` for direct `kubectl describe` discovery.
fn build_paused_status(
    app: &Application,
    plan_ns: &str,
    plan_name: &str,
    pending_migration: Option<PendingMigrationStatus>,
) -> ApplicationStatus {
    let previous_conditions = app
        .status
        .as_ref()
        .and_then(|s| s.conditions.as_deref())
        .unwrap_or(&[]);
    let previous_endpoint = app.status.as_ref().and_then(|s| s.endpoint_url.clone());

    let ready = ready_condition(
        "False",
        "MigrationPending",
        &format!(
            "paused awaiting approval of MigrationPlan \
             {plan_ns}/{plan_name}"
        ),
        previous_conditions,
    );
    let pending = migration_pending_condition(plan_ns, plan_name, previous_conditions);

    ApplicationStatus {
        env_config: existing_env_config(app),
        phase: Some(PHASE_AWAITING_MIGRATION_APPROVAL.to_string()),
        observed_generation: app.metadata.generation,
        conditions: Some(vec![ready, pending]),
        endpoint_url: previous_endpoint,
        // ADR 0059: carry the resolved-image truth across the pause.
        // Omitting it makes the whole-object status SSA PRUNE it, which
        // would destroy the rollback target exactly when an app is stuck.
        image: existing_image(app),
        environment: app.spec.environment.clone(),
        // 2.16b (walk-found): carry the baseline forward — omitting it under
        // SSA prunes it, self-cancelling the gate. See `existing_baseline`.
        last_applied_spec: existing_baseline(app),
        recommended_resources: None,
        recent_problems: Vec::new(),
        pending_migration,
    }
}

/// 2.16b Task 11: condition type for a gating MigrationPlan stuck in
/// phase `failed`. Kept local to the controller (not a schema constant)
/// — it is an operator-emitted status condition, not part of the CRD's
/// declared vocabulary.
const COND_MIGRATION_FAILED: &str = "MigrationFailed";

/// 2.16b Task 11: build the paused status for the `BlockFailed` decision
/// arm — the change's gating MigrationPlan is in phase `failed` and needs
/// manual resolution. Mirrors [`build_paused_status`] (preserves
/// `observedGeneration` + `endpointURL`, `phase =
/// AwaitingMigrationApproval`) but emits a `MigrationFailed=True`
/// condition instead of `MigrationPending`, so consumers can distinguish
/// "awaiting approval" from "failed, manual delete required". `Ready`
/// stays `False`.
fn build_migration_failed_status(app: &Application, plan_name: &str) -> ApplicationStatus {
    let previous_conditions = app
        .status
        .as_ref()
        .and_then(|s| s.conditions.as_deref())
        .unwrap_or(&[]);
    let previous_endpoint = app.status.as_ref().and_then(|s| s.endpoint_url.clone());

    let ready = ready_condition(
        "False",
        "MigrationFailed",
        &format!("paused: MigrationPlan {plan_name} failed — manual delete required"),
        previous_conditions,
    );
    let failed = migration_failed_condition(plan_name, previous_conditions);

    ApplicationStatus {
        env_config: existing_env_config(app),
        phase: Some(PHASE_AWAITING_MIGRATION_APPROVAL.to_string()),
        observed_generation: app.metadata.generation,
        conditions: Some(vec![ready, failed]),
        endpoint_url: previous_endpoint,
        // ADR 0059: carry the resolved-image truth across the pause.
        // Omitting it makes the whole-object status SSA PRUNE it, which
        // would destroy the rollback target exactly when an app is stuck.
        image: existing_image(app),
        environment: app.spec.environment.clone(),
        // 2.16b: a failed gate does NOT re-stamp the baseline — the app is
        // still on the prior applied spec. CARRY it forward: apply_status is
        // SSA, so omitting the field prunes it (walk-found) rather than leaving
        // it untouched. See `existing_baseline`.
        last_applied_spec: existing_baseline(app),
        recommended_resources: None,
        recent_problems: Vec::new(),
        pending_migration: None,
    }
}

/// 2.16b Task 11: the `MigrationFailed=True` condition. `lastTransitionTime`
/// preserved when the prior `MigrationFailed` was already `True` (mirrors
/// [`migration_pending_condition`]).
fn migration_failed_condition(
    plan_name: &str,
    previous: &[ApplicationCondition],
) -> ApplicationCondition {
    let last_transition_time = previous
        .iter()
        .find(|c| c.type_ == COND_MIGRATION_FAILED && c.status == "True")
        .map(|c| c.last_transition_time.clone())
        .unwrap_or_else(|| jiff::Timestamp::now().to_string());
    ApplicationCondition {
        type_: COND_MIGRATION_FAILED.to_string(),
        status: "True".to_string(),
        last_transition_time,
        reason: "MigrationPlanFailed".to_string(),
        message: format!(
            "MigrationPlan {plan_name} failed — manual delete required to unblock the Application"
        ),
        observed_generation: None,
    }
}

fn migration_pending_condition(
    plan_ns: &str,
    plan_name: &str,
    previous: &[ApplicationCondition],
) -> ApplicationCondition {
    let last_transition_time = previous
        .iter()
        .find(|c| c.type_ == COND_MIGRATION_PENDING && c.status == "True")
        .map(|c| c.last_transition_time.clone())
        .unwrap_or_else(|| jiff::Timestamp::now().to_string());
    ApplicationCondition {
        type_: COND_MIGRATION_PENDING.to_string(),
        status: "True".to_string(),
        last_transition_time,
        reason: "MigrationPlanPending".to_string(),
        // 2.16b (Task 11 review Risk 2): app-scope plans live in the APP
        // namespace (Task 8), not `apprafter-system` — surface the plan's
        // real namespace so `kubectl describe migrationplan -n <ns>` lands.
        message: format!("MigrationPlan {plan_ns}/{plan_name} is awaiting approval"),
        observed_generation: None,
    }
}

// ---- 2.4d: pure ResourceClaim generation + pause helpers ----

/// Derive a DNS-1123-safe `metadata.name` for a child ResourceClaim
/// from the owning Application name, the need's service type, and the
/// optional `(type, name)` entry name (2.6b / ADR 0043):
///
///   * `name == None` (the unnamed default claim) → `{app}-{type}`
///     (unchanged — zero migration for pre-2.6b single claims);
///   * `name == Some(n)` (a named array entry) → `{app}-{type}-{n}`.
///
/// The whole join is folded: non-alphanumerics → `-`, lowercased,
/// truncated to 63 bytes, trailing `-` trimmed. An empty / all-`-`
/// `name` collapses to the unnamed form (the trailing-`-` trim drops
/// the dangling separator). Mirrors
/// `resourceclaim-provisioner::cnpg::k8s_name`'s fold (without the
/// `claim-` prefix — the `{app}-` prefix already guarantees a leading
/// alphanumeric for any valid Application name).
fn claim_name(app: &str, service_type: &str, name: Option<&str>) -> String {
    let raw = match name {
        Some(n) if !n.is_empty() => format!("{app}-{service_type}-{n}"),
        _ => format!("{app}-{service_type}"),
    };
    let mut out = String::with_capacity(raw.len().min(63));
    for ch in raw.chars() {
        out.push(if ch.is_ascii_alphanumeric() {
            ch.to_ascii_lowercase()
        } else {
            '-'
        });
    }
    out.truncate(63);
    while out.ends_with('-') {
        out.pop();
    }
    out
}

/// Default selector injected into a generated ResourceClaim when the
/// need omits one — the integrated (in-cluster) tier. The 2.3
/// scheduler matches this against `ServiceProvider.metadata.labels`.
fn default_integrated_selector() -> BTreeMap<String, String> {
    BTreeMap::from([("tier".to_string(), "integrated".to_string())])
}

/// Build one SSA apply payload per `needs` entry of the effective
/// spec. Returns `(claim_name, apply_payload)` pairs in deterministic
/// (BTreeMap) order. The payload carries spec + metadata only —
/// **never `status`** — because the scheduler owns
/// `status.provider`/`Scheduled` and the provisioner owns
/// `status.ready`/`connectionSecretRef`/`Ready` (SSA split under the
/// `apprafter-operator` field manager). A default
/// `{tier: integrated}` selector is injected when the need omits one;
/// `size` is emitted only when present.
fn generate_resource_claims(
    spec: &ApplicationBaseSpec,
    app_name: &str,
    app_uid: &str,
    namespace: &str,
) -> Vec<(String, Value)> {
    let Some(needs) = spec.needs.as_ref() else {
        return Vec::new();
    };
    // 2.6b (ADR 0043): walk the flattened `Needs::entries()` in its
    // deterministic order and emit ONE claim per `(type, name)` entry —
    // a scalar yields one, an array yields N. The unnamed default
    // (`name: None`) keeps `<app>-<type>` (zero migration); a named
    // entry yields `<app>-<type>-<name>` and carries `spec.name` so the
    // provisioner can disambiguate sibling claims.
    //
    // 2.6b-4: `disk` entries now generate a `type: disk` claim too (the
    // `Backend::Disk` provisioner landed in 2.6b-3). A disk entry carries
    // `disk = Some(DiskClaim)` / `service = None`; only its `size` (and
    // the integrated-tier selector matching the seeded `disk-local`
    // provider) reach the claim — `mountPath`/`readOnly`/`class` stay
    // render-side. The claim name `<app>-disk[-<name>]` matches what
    // `resolve_disk_mounts` looks up.
    let mut out: Vec<(String, Value)> = Vec::new();
    for (service_type, entry) in needs.entries() {
        let name = claim_name(app_name, &service_type, entry.name.as_deref());

        // A disk entry has `service = None` + `disk = Some(..)`; emit a
        // minimal `type: disk` claim and skip the service-only fields.
        if let Some(disk) = entry.disk {
            // 2.6c (T9): a referenced disk (`needs.disk.ref`) binds an
            // existing SharedVolume. Emit a `shared-disk` ResourceClaim
            // carrying ONLY the binding label `apprafter.io/shared-volume`
            // (the key the T6/T7 provisioner reads to find the SharedVolume
            // and write back `status.volumeClaimRef`) + the integrated-tier
            // selector + the Application ownerRef. NO `size`, NO `spec.name`
            // — the reference shape is discriminated purely by `ref`, and
            // `resolve_disk_mounts` pairs the mount back by that same label.
            if let Some(reference) = disk.reference.as_deref() {
                let ref_name = claim_name(app_name, "shared-disk", Some(reference));
                let payload = json!({
                    "apiVersion": "apprafter.io/v1alpha1",
                    "kind": "ResourceClaim",
                    "metadata": {
                        "name": ref_name,
                        "namespace": namespace,
                        "labels": { "apprafter.io/shared-volume": reference },
                        "ownerReferences": [{
                            "apiVersion": "apprafter.io/v1alpha1",
                            "kind": "Application",
                            "name": app_name,
                            "uid": app_uid,
                            "controller": true,
                            "blockOwnerDeletion": true,
                        }],
                    },
                    "spec": {
                        "type": "shared-disk",
                        "selector": default_integrated_selector(),
                    },
                });
                out.push((ref_name, payload));
                continue;
            }
            let mut claim_spec = json!({
                "type": service_type,
                "selector": default_integrated_selector(),
                "size": disk.size,
            });
            if let Some(entry_name) = entry.name.as_deref() {
                if !entry_name.is_empty() {
                    claim_spec["name"] = json!(entry_name);
                }
            }
            let payload = json!({
                "apiVersion": "apprafter.io/v1alpha1",
                "kind": "ResourceClaim",
                "metadata": {
                    "name": name,
                    "namespace": namespace,
                    "ownerReferences": [{
                        "apiVersion": "apprafter.io/v1alpha1",
                        "kind": "Application",
                        "name": app_name,
                        "uid": app_uid,
                        "controller": true,
                        "blockOwnerDeletion": true,
                    }],
                },
                "spec": claim_spec,
            });
            out.push((name, payload));
            continue;
        }

        let Some(need) = entry.service else {
            continue;
        };

        let selector = need
            .selector
            .clone()
            .unwrap_or_else(default_integrated_selector);
        let mut claim_spec = json!({
            "type": service_type,
            "selector": selector,
        });
        // `(type, name)` identity (2.6b): a named array entry carries
        // `spec.name` so the provisioner derives distinct DBs/users/secrets
        // for sibling claims of one app. The unnamed default omits it.
        if let Some(entry_name) = entry.name.as_deref() {
            if !entry_name.is_empty() {
                claim_spec["name"] = json!(entry_name);
            }
        }
        if let Some(size) = &need.size {
            claim_spec["size"] = json!(size);
        }
        // Persistence passthrough (ADR 0042): the dragonfly provisioner
        // reads `spec.persistent` to route the claim to a persistent vs
        // ephemeral pool instance. Mirrors the `size` passthrough.
        if let Some(persistent) = need.persistent {
            claim_spec["persistent"] = json!(persistent);
        }
        // 2.29 (ADR 0066 §2): a reference need rides the SAME claim as an
        // owned one — unlike `needs.disk.ref`, which generates none. The
        // provisioner branches on `spec.sharedRef`: present means bind a
        // consumer to an existing database (a role, a password, a Secret),
        // absent means the pre-2.29 provision path verbatim. Keeping it on
        // the claim is what leaves `claim.<type>.*` references, the egress
        // rule, the readiness gate and GC working unchanged.
        //
        // `access` and `extensions` ride alongside rather than being folded
        // into one shape: the webhook has already refused every combination
        // that would make them ambiguous (access without ref, extensions
        // with ref, extensions off pg), so this passthrough can stay literal.
        if let Some(reference) = need.ref_.as_deref() {
            claim_spec["sharedRef"] = json!(reference);
        }
        if let Some(access) = need.access.as_deref() {
            claim_spec["access"] = json!(access);
        }
        if let Some(extensions) = need.extensions.as_ref() {
            if !extensions.is_empty() {
                claim_spec["extensions"] = json!(extensions);
            }
        }
        if let Some(rotation) = need.rotation.as_ref() {
            claim_spec["rotation"] = json!(rotation);
        }
        // 2.5d prerequisite (ADR 0061 §6 amendment): the jetstream
        // permission model's input rides ALONGSIDE the generic `need`
        // projection, not through it — `JetStreamNeed::as_service_need()`
        // stays exactly as it is (the generic selector/size/name
        // projection only) and is NOT widened to carry these. `spec`
        // here is already the EFFECTIVE per-environment spec (this
        // function's own caller resolves it via `effective_spec` before
        // calling in — see the call site), so `spec.needs.jetstream` is
        // what this environment resolves to after per-entry deep-merge (2.16i),
        // so reading `spec.needs` here — not `app.spec.base.needs` — is what
        // — is what makes the claim carry the right environment's
        // declarations rather than base's. Guarded on `service_type ==
        // "jetstream"` so an app declaring BOTH `needs.pg` and
        // `needs.jetstream` doesn't attach this onto the pg claim too —
        // `spec.needs.jetstream` is a single field independent of which
        // claim this loop iteration is currently building.
        if service_type == "jetstream" {
            if let Some(js) = spec.needs.as_ref().and_then(|n| n.jetstream.as_ref()) {
                let view = ResourceClaimJetStream {
                    dynamic_streams: js.dynamic_streams,
                    streams: js.streams.clone(),
                    consume: js.consume.clone(),
                };
                claim_spec["jetstream"] =
                    serde_json::to_value(&view).expect("ResourceClaimJetStream always serializes");
            }
        }
        let payload = json!({
            "apiVersion": "apprafter.io/v1alpha1",
            "kind": "ResourceClaim",
            "metadata": {
                "name": name,
                "namespace": namespace,
                "ownerReferences": [{
                    "apiVersion": "apprafter.io/v1alpha1",
                    "kind": "Application",
                    "name": app_name,
                    "uid": app_uid,
                    "controller": true,
                    "blockOwnerDeletion": true,
                }],
            },
            "spec": claim_spec,
        });
        out.push((name, payload));
    }
    out
}

/// Names of claims that are NOT yet ready. A claim is ready only when
/// `status.ready == Some(true)` AND it carries its backend OUTPUT ref —
/// `connectionSecretRef` for a service claim (pg/redis/…; the renderer
/// injects its env) OR `volumeClaimRef` for a `disk` claim (2.6b /
/// ADR 0043; the renderer mounts that PVC, there is no connection
/// Secret). The provisioner writes `ready` + the output ref together,
/// so the AND closes the half-ready resume race at zero cost. Returns
/// the unready names in the claims' iteration order.
fn unready_claim_names(claims: &[ResourceClaim]) -> Vec<String> {
    claims
        .iter()
        .filter(|c| {
            let ready = c
                .status
                .as_ref()
                .map(|s| {
                    s.ready == Some(true)
                        && (s.connection_secret_ref.is_some() || s.volume_claim_ref.is_some())
                })
                .unwrap_or(false);
            !ready
        })
        .map(|c| c.name_any())
        .collect()
}

/// Resolve ready claims into a `(type, name) → connectionSecretRef`
/// map for the renderer's DSN injection. Keyed on the `(spec.type_,
/// spec.name)` claim identity (2.6b / ADR 0043) — `name == None` is the
/// unnamed/default claim of a type (renders the base env NAME, e.g.
/// `DATABASE_URL`), `Some(name)` is a named array entry (renders
/// `<VAR>_<fold(name)>`). Valued by `status.connectionSecretRef`; claims
/// without a resolved connection Secret are skipped (defensive — post-gate
/// every claim has one). Pure: the operator only READS provisioner-owned
/// claim status here, never writes it (the SSA split is preserved). The
/// caller threads the result into `render_application_for_env` AFTER the
/// 2.4d readiness gate passes, building it from the SAME `current` claims
/// the gate validated.
fn resolve_needs_secrets(claims: &[ResourceClaim]) -> BTreeMap<(String, Option<String>), String> {
    let mut map = BTreeMap::new();
    for claim in claims {
        if let Some(secret) = claim
            .status
            .as_ref()
            .and_then(|s| s.connection_secret_ref.clone())
        {
            let name = claim.spec.name.clone().filter(|n| !n.is_empty());
            map.insert((claim.spec.type_.clone(), name), secret);
        }
    }
    map
}

/// Derive a `needs.disk` entry's `(disk, name)` identity (2.6b / ADR
/// Resolve ready `needs.disk` claims into renderer [`DiskMount`] input
/// (2.6b / ADR 0043). For each `needs.disk` entry of the effective spec,
/// match the ready disk ResourceClaim by its k8s name
/// (`<app>-disk[-<name>]`, via [`claim_name`]) or `spec.name`, and pair
/// the entry's `mountPath`/`readOnly`/derived volume name with the
/// claim's `status.volumeClaimRef` (the provisioned PVC). A disk entry
/// whose claim is absent / not ready / lacks a `volumeClaimRef` is
/// skipped (defensive — post-gate every claim is ready). Pure: only READS
/// claim status, never writes. The caller threads the result into
/// `render_application_for_env` AFTER the 2.4d readiness gate, building it
/// from the SAME `current` ready claims the gate validated.
fn resolve_disk_mounts(
    spec: &ApplicationBaseSpec,
    app: &str,
    claims: &[ResourceClaim],
) -> Vec<DiskMount> {
    let Some(needs) = spec.needs.as_ref() else {
        return Vec::new();
    };
    let Some(disks) = needs.disk.as_ref() else {
        return Vec::new();
    };
    let mut mounts: Vec<DiskMount> = Vec::new();
    for disk in disks.as_slice_vec() {
        // The VOLUME name uses the derived identity (`disk-<name>`); the
        // CLAIM name uses the disk entry's RAW name exactly as claim-gen
        // does (`<app>-disk` for a derived-default entry, `<app>-disk-<n>`
        // for an explicit name) — so a derived-default entry matches its
        // `<app>-disk` claim (whose `spec.name` is None).
        let identity = disk_identity_name(&disk);
        // 2.6c (T9): a referenced disk pairs with its `shared-disk` claim
        // by the `apprafter.io/shared-volume` label (== `ref`) — the SAME
        // binding key the T6/T7 provisioner uses — NOT by k8s/spec name
        // (the reference claim carries neither a size nor a spec.name). The
        // owned path below keeps its name-based pairing.
        let claim = if let Some(reference) = disk.reference.as_deref() {
            claims.iter().find(|c| {
                c.spec.type_ == "shared-disk"
                    && c.metadata
                        .labels
                        .as_ref()
                        .and_then(|l| l.get("apprafter.io/shared-volume"))
                        .map(String::as_str)
                        == Some(reference)
            })
        } else {
            let want_spec_name = disk.name.as_deref().filter(|n| !n.is_empty());
            let want_claim_name = claim_name(app, "disk", want_spec_name);
            // Match by k8s claim name (robust for both named + derived-default
            // entries) OR by spec.name (the explicit (disk,name) identity).
            claims.iter().find(|c| {
                c.name_any() == want_claim_name
                    || (want_spec_name.is_some() && c.spec.name.as_deref() == want_spec_name)
            })
        };
        let Some(pvc_name) = claim
            .and_then(|c| c.status.as_ref())
            .and_then(|s| s.volume_claim_ref.clone())
        else {
            continue;
        };
        mounts.push(DiskMount {
            volume_name: format!("disk-{identity}"),
            mount_path: disk.mount_path.clone(),
            read_only: disk.read_only.unwrap_or(false),
            pvc_name,
            owned: !disk.is_reference(),
        });
    }
    mounts
}

/// Build the Application status payload for the ResourceClaim pause
/// path. Mirrors [`build_paused_status`]: preserves
/// `observedGeneration` + `endpointURL`, flips `phase` to
/// `AwaitingResourceClaim`, and emits two conditions —
/// `Ready=False/ResourceClaimPending` plus a positive
/// `ResourceClaimPending=True` naming the unready claim(s).
fn build_resource_claim_paused_status(app: &Application, unready: &[String]) -> ApplicationStatus {
    let previous_conditions = app
        .status
        .as_ref()
        .and_then(|s| s.conditions.as_deref())
        .unwrap_or(&[]);
    let previous_endpoint = app.status.as_ref().and_then(|s| s.endpoint_url.clone());

    let ready = ready_condition(
        "False",
        "ResourceClaimPending",
        &format!(
            "paused awaiting ResourceClaim provisioning: {}",
            unready.join(", ")
        ),
        previous_conditions,
    );
    let pending = resource_claim_pending_condition(unready, previous_conditions);

    ApplicationStatus {
        env_config: existing_env_config(app),
        phase: Some(PHASE_AWAITING_RESOURCE_CLAIM.to_string()),
        observed_generation: app.metadata.generation,
        conditions: Some(vec![ready, pending]),
        endpoint_url: previous_endpoint,
        // ADR 0059: carry the resolved-image truth across the pause.
        // Omitting it makes the whole-object status SSA PRUNE it, which
        // would destroy the rollback target exactly when an app is stuck.
        image: existing_image(app),
        environment: app.spec.environment.clone(),
        // 2.16b (walk-found): carry the baseline forward — omitting it under
        // SSA prunes it. See `existing_baseline`.
        last_applied_spec: existing_baseline(app),
        recommended_resources: None,
        recent_problems: Vec::new(),
        pending_migration: None,
    }
}

/// The `ResourceClaimPending=True` condition. `lastTransitionTime`
/// is preserved when the prior `ResourceClaimPending` was already
/// `True` (mirror [`migration_pending_condition`]), bumped otherwise.
fn resource_claim_pending_condition(
    unready: &[String],
    previous: &[ApplicationCondition],
) -> ApplicationCondition {
    let last_transition_time = previous
        .iter()
        .find(|c| c.type_ == COND_RESOURCE_CLAIM_PENDING && c.status == "True")
        .map(|c| c.last_transition_time.clone())
        .unwrap_or_else(|| jiff::Timestamp::now().to_string());
    ApplicationCondition {
        type_: COND_RESOURCE_CLAIM_PENDING.to_string(),
        status: "True".to_string(),
        last_transition_time,
        reason: "ResourceClaimPending".to_string(),
        message: format!("awaiting ResourceClaim(s): {}", unready.join(", ")),
        observed_generation: None,
    }
}

// ---- 2.12e: env secret-ref existence check (ADR 0046 Decision #4) ----

/// Scan `env` for every `EnvValue::Ref(EnvRef::Secret(…))` entry whose
/// backing Secret / key is absent (as reported by `secret_has_key`).
/// Returns one human-readable message per missing ref, in BTreeMap key
/// order (deterministic). `secret_has_key(name, key) → bool` abstracts
/// the cluster lookup so the function can be unit-tested without a client.
///
/// **Only `Secret` refs are checked here.** `Claim` refs cannot reach this
/// path — the `AwaitingResourceClaim` gate (2.4d) holds the Application
/// until all claim Secrets are ready before the render proceeds.
/// `Literal` values carry no Secret dependency and are skipped.
pub fn unresolved_env_secret_refs(
    env: &std::collections::BTreeMap<String, operator_core::EnvValue>,
    secret_has_key: &dyn Fn(&str, &str) -> bool,
) -> Vec<String> {
    use operator_core::{EnvRef, EnvValue};
    env.iter()
        .filter_map(|(var_name, value)| {
            let path = match value {
                EnvValue::Ref(EnvRef::Secret(p)) => p,
                _ => return None, // Literal + Claim: skip
            };
            // Parse `"<name>/<key>"` on the first `/`.
            let slash = path.find('/')?; // malformed (no `/`) → skip defensively
            let secret_name = &path[..slash];
            let key = &path[slash + 1..];
            if secret_has_key(secret_name, key) {
                None
            } else {
                Some(format!(
                    "env {} → secret \"{}\": Secret \"{}\" not found or missing key \"{}\"",
                    var_name, path, secret_name, key
                ))
            }
        })
        .collect()
}

/// Build the Application status payload for the env-secret-missing path
/// (2.12 / ADR 0046 Decision #4). Mirrors `build_resource_claim_paused_status`:
/// preserves `observedGeneration` + `endpointURL`, sets `phase` to
/// `EnvSecretMissing`, and emits a single `Ready=False/EnvSecretMissing`
/// condition whose `message` carries the joined per-ref diagnostic.
fn build_env_secret_missing_status(app: &Application, messages: &[String]) -> ApplicationStatus {
    let previous_conditions = app
        .status
        .as_ref()
        .and_then(|s| s.conditions.as_deref())
        .unwrap_or(&[]);
    let previous_endpoint = app.status.as_ref().and_then(|s| s.endpoint_url.clone());

    let message = messages.join("; ");
    let ready = ready_condition("False", "EnvSecretMissing", &message, previous_conditions);

    ApplicationStatus {
        env_config: existing_env_config(app),
        phase: Some(PHASE_ENV_SECRET_MISSING.to_string()),
        observed_generation: app.metadata.generation,
        conditions: Some(vec![ready]),
        endpoint_url: previous_endpoint,
        // ADR 0059: carry the resolved-image truth across the pause.
        // Omitting it makes the whole-object status SSA PRUNE it, which
        // would destroy the rollback target exactly when an app is stuck.
        image: existing_image(app),
        environment: app.spec.environment.clone(),
        // 2.16b (walk-found): carry the baseline forward — omitting it under
        // SSA prunes it. See `existing_baseline`.
        last_applied_spec: existing_baseline(app),
        recommended_resources: None,
        recent_problems: Vec::new(),
        pending_migration: None,
    }
}

/// Build the Application status payload for the invalid-effective-spec path
/// (2.16c / R4-M6). Mirrors [`build_env_secret_missing_status`]: preserves
/// `observedGeneration` + `endpointURL`, sets `phase` to
/// `InvalidEffectiveSpec`, and emits a single `Ready=False/InvalidEffectiveSpec`
/// condition whose `message` carries the renderer diagnostic (the
/// `EffectiveSpecError` display). The effective spec is invalid, so NOTHING is
/// rendered — but the prior baseline is still carried forward (omitting it
/// under SSA prunes it; see [`existing_baseline`]), so a subsequent fix diffs
/// cleanly against the last-good spec instead of re-stamping from scratch.
fn build_invalid_effective_spec_status(app: &Application, message: &str) -> ApplicationStatus {
    let previous_conditions = app
        .status
        .as_ref()
        .and_then(|s| s.conditions.as_deref())
        .unwrap_or(&[]);
    let previous_endpoint = app.status.as_ref().and_then(|s| s.endpoint_url.clone());

    let ready = ready_condition(
        "False",
        "InvalidEffectiveSpec",
        message,
        previous_conditions,
    );

    ApplicationStatus {
        env_config: existing_env_config(app),
        phase: Some(PHASE_INVALID_EFFECTIVE_SPEC.to_string()),
        observed_generation: app.metadata.generation,
        conditions: Some(vec![ready]),
        endpoint_url: previous_endpoint,
        // ADR 0059: carry the resolved-image truth across the pause.
        // Omitting it makes the whole-object status SSA PRUNE it, which
        // would destroy the rollback target exactly when an app is stuck.
        image: existing_image(app),
        environment: app.spec.environment.clone(),
        last_applied_spec: existing_baseline(app),
        recommended_resources: None,
        recent_problems: Vec::new(),
        pending_migration: None,
    }
}

/// Whether this reconcile should issue a registry HEAD to resolve the
/// current `tag` → digest, or reuse the prior `status.image.resolved`
/// (2.4h Fix 1 (A); mirrors the PlatformController OCI-poll throttle).
///
/// Returns `false` (SKIP the HEAD, reuse cache) **only** when ALL hold:
///
///   * a prior `status.image` exists, AND
///   * its `tag` equals the current spec tag (a moved tag re-arms), AND
///   * it carries a `resolved` digest (a recorded-but-failed attempt —
///     `resolved: None`, Fix 1 (B) — re-arms), AND
///   * `resolvedAt` parses as RFC3339 AND is within the throttle window
///     (`now - resolvedAt < min_interval`; an unparseable or stale
///     timestamp re-arms).
///
/// Otherwise returns `true` (resolve this cycle). Throttle-only: it never
/// blocks the rollout. A failed attempt that kept the running digest
/// (`resolution_outcome`) records it with the `resolvedAt` of its last
/// confirmation — outside the window, since the window's expiry is what
/// sent the reconcile to the registry — so the next reconcile retries.
fn should_resolve_image(
    prior: Option<&StatusImage>,
    current_tag: &str,
    now: Timestamp,
    min_interval_secs: i64,
) -> bool {
    let Some(prior) = prior else {
        return true;
    };
    if prior.tag.as_deref() != Some(current_tag) {
        return true;
    }
    if prior.resolved.is_none() {
        return true;
    }
    let Some(resolved_at) = prior
        .resolved_at
        .as_deref()
        .and_then(|s| str::parse::<jiff::Timestamp>(s).ok())
    else {
        return true;
    };
    now.duration_since(resolved_at).as_secs() >= min_interval_secs
}

/// Whether the controller should resolve `base.image` to a registry
/// digest this reconcile (ADR 0040). Default — absent `imagePolicy` or
/// `resolve: "digest"` — is yes; only `resolve: "off"` disables it
/// (verbatim tag, no registry poll, no ImageResolved condition).
fn image_resolution_enabled(spec: &ApplicationBaseSpec) -> bool {
    let resolve = spec
        .image_policy
        .as_ref()
        .and_then(|p| p.resolve.as_deref());
    !matches!(resolve, Some("off"))
}

/// Read and validate the pin annotation (ADR 0059).
///
/// `None` — no pin. `Some(Ok(reference))` — honour it. `Some(Err(why))` — a
/// pin is present but must not be honoured, and the reason is user-facing.
///
/// Validated rather than trusted, because the annotation is hand-writable and
/// its value is spliced verbatim into the container image field. Two checks:
///
///  * it must parse as an OCI reference AND be a digest. A bare `sha256:…`
///    would render an invalid reference and the workload would not start.
///  * its repository must match the manifest image's repository. Otherwise a
///    pin left behind by an earlier manifest keeps pulling from a DIFFERENT
///    repository after the image path changes — a substitution the migration
///    classifier grades `security-boundary`, arrived at silently.
///
/// Both repositories are normalised through `parse_image_ref` before
/// comparison: `nginx` and `index.docker.io/library/nginx` are the same
/// repository, and a string compare would reject every short-name image.
fn read_pin(app: &Application, effective: &ApplicationBaseSpec) -> Option<Result<String, String>> {
    let raw = app
        .metadata
        .annotations
        .as_ref()?
        .get(operator_core::ANN_IMAGE_PIN)?
        .trim()
        .to_string();
    if raw.is_empty() {
        return None;
    }
    Some(validate_pin(&raw, effective.image.as_deref()))
}

/// The pure half of [`read_pin`], so every rejection is testable without a
/// cluster — and every rejection is a case where the platform keeps deploying
/// against the user's stated intent, which is not a thing to leave unproven.
fn validate_pin(raw: &str, spec_image: Option<&str>) -> Result<String, String> {
    let parsed = oci_resolve::parse_image_ref(raw)
        .map_err(|e| format!("`{raw}` is not a valid image reference: {e}"))?;
    if !parsed.is_digest {
        return Err(format!(
            "`{raw}` is not a digest reference — a pin must name `repo@sha256:…`"
        ));
    }
    // `sha512:` is legal OCI, but this platform only ever writes `sha256:`
    // (ADR 0040), so accepting anything else would mean honouring a reference
    // no part of the system produced.
    if !oci_resolve::is_valid_sha256_digest(&parsed.reference) {
        return Err(format!(
            "`{}` is not a canonical sha256 digest",
            parsed.reference
        ));
    }
    let Some(spec_image) = spec_image else {
        return Err("the manifest declares no image to pin".to_string());
    };
    let spec_parsed = oci_resolve::parse_image_ref(spec_image)
        .map_err(|e| format!("manifest image `{spec_image}` is not a valid reference: {e}"))?;
    let pin_repo = format!("{}/{}", parsed.host, parsed.repository);
    let spec_repo = format!("{}/{}", spec_parsed.host, spec_parsed.repository);
    if pin_repo != spec_repo {
        return Err(format!(
            "pin names repository `{pin_repo}` but the manifest names `{spec_repo}`"
        ));
    }
    Ok(raw.to_string())
}

/// The RFC3339 time the pin was placed, as recorded by the CLI. Best-effort:
/// a missing or garbage value costs the status a timestamp and nothing else.
fn pin_placed_at(app: &Application) -> Option<String> {
    app.metadata
        .annotations
        .as_ref()?
        .get(operator_core::ANN_IMAGE_PINNED_AT)
        .cloned()
}

/// What the `ImageResolved` condition should say this reconcile
/// (2.4h-d, extended to four states by ADR 0059).
///
/// An enum rather than the old `(bool, String)` because "absent" was already
/// spent on `imagePolicy.resolve: off` and could not be stretched to carry a
/// pin state as well — and because a bare bool cannot distinguish "held on
/// purpose" from "could not reach the registry", which are opposite facts
/// that a reader must not have to guess between.
#[derive(Clone, Debug, PartialEq)]
pub enum ImageResolvedState {
    /// Tag→digest lookup succeeded (or the throttle served a cached digest).
    Resolved,
    /// Held at a digest by `app rollback` (ADR 0059).
    Pinned {
        digest: String,
        tag: String,
        app: String,
    },
    /// A pin annotation is present but not honourable; still following the tag.
    PinRejected { why: String, tag: String },
    /// Resolution failed this cycle. `kept` is the digest still rendered —
    /// the one last rendered for this tag — or `None` when there is none and
    /// the tag is rendered as written.
    ResolveFailed { error: String, kept: Option<String> },
}

impl ImageResolvedState {
    /// `True` for both `Resolved` and `Pinned`, because in both cases the
    /// rendered reference IS a digest — which is what this condition asserts.
    /// A pinned application reporting `False` would read as a fault to
    /// anything gated on health, and being deliberately held is not a fault.
    fn ok(&self) -> bool {
        matches!(self, Self::Resolved | Self::Pinned { .. })
    }

    fn reason(&self) -> &'static str {
        match self {
            Self::Resolved => "Resolved",
            Self::Pinned { .. } => "Pinned",
            Self::PinRejected { .. } => "PinRejected",
            Self::ResolveFailed { .. } => "ResolveFailed",
        }
    }

    fn message(&self) -> String {
        match self {
            Self::Resolved => "image tag resolved to a registry digest".to_string(),
            Self::Pinned { digest, tag, app } => format!(
                "held at {digest} by rollback; not following {tag} — \
                 resume with `apprafter app unpin {app}`"
            ),
            Self::PinRejected { why, tag } => {
                format!("image pin ignored ({why}); the app is following {tag}")
            }
            Self::ResolveFailed {
                error,
                kept: Some(kept),
            } => format!(
                "ResolveFailed: {error}; keeping {kept}, the digest last rendered \
                 for this tag, until the registry answers"
            ),
            Self::ResolveFailed { error, kept: None } => format!(
                "ResolveFailed: {error}; nothing has been resolved for this tag yet, \
                 so it is rendered as written"
            ),
        }
    }
}

/// Build the `ImageResolved` condition from the state above.
///
/// `lastTransitionTime` follows the same k8s convention as `ready_condition`,
/// but keys on `(status, reason)` rather than `status` alone — otherwise a
/// `Resolved`→`Pinned` move, which keeps `status: True`, would inherit the
/// older timestamp and the condition could not say when the pin took effect.
fn image_resolved_condition(
    state: &ImageResolvedState,
    previous: &[ApplicationCondition],
) -> ApplicationCondition {
    let status = if state.ok() { "True" } else { "False" };
    let reason = state.reason();
    let last_transition_time = previous
        .iter()
        .find(|c| c.type_ == COND_IMAGE_RESOLVED && c.status == status && c.reason == reason)
        .map(|c| c.last_transition_time.clone())
        .unwrap_or_else(|| jiff::Timestamp::now().to_string());
    ApplicationCondition {
        type_: COND_IMAGE_RESOLVED.to_string(),
        status: status.to_string(),
        last_transition_time,
        reason: reason.to_string(),
        message: state.message(),
        observed_generation: None,
    }
}

fn ready_condition(
    status: &str,
    reason: &str,
    message: &str,
    previous: &[ApplicationCondition],
) -> ApplicationCondition {
    // Per k8s convention, `lastTransitionTime` moves only when the
    // condition's `status` field changes (False → True etc.). If
    // we just observed a Ready condition with the same `status`
    // value, reuse its timestamp. This is what stops the v0.1.61
    // hot-reconcile loop: identical status output ⇒ SSA patch is
    // a no-op ⇒ no watch event on our own write ⇒ no spurious
    // re-reconcile.
    let last_transition_time = previous
        .iter()
        .find(|c| c.type_ == "Ready" && c.status == status)
        .map(|c| c.last_transition_time.clone())
        .unwrap_or_else(|| jiff::Timestamp::now().to_string());
    ApplicationCondition {
        type_: "Ready".to_string(),
        status: status.to_string(),
        last_transition_time,
        reason: reason.to_string(),
        message: message.to_string(),
        observed_generation: None,
    }
}

// ---- 1.83b: PublicRouteReady soft condition (pure helpers) ----

/// A hostname is covered by a zone when it is the zone apex (exact) or a
/// single-label subdomain (`<label>.zone`, no further dots — the Gateway
/// wildcard listener matches one level only). 1.83b.
fn hostname_covered_by_zone(host: &str, zone: &str) -> bool {
    if host == zone {
        return true;
    }
    match host.strip_suffix(&format!(".{zone}")) {
        Some(prefix) => !prefix.is_empty() && !prefix.contains('.'),
        None => false,
    }
}

/// Read `Accepted` / `ResolvedRefs` from an HTTPRoute `status` value
/// (`status.parents[].conditions[]`). Across all parents (any parent that
/// reports the condition `True`).
fn route_accepted_resolved(status: &Value) -> (bool, bool) {
    let mut accepted = false;
    let mut resolved = false;
    if let Some(parents) = status.get("parents").and_then(Value::as_array) {
        for p in parents {
            if let Some(conds) = p.get("conditions").and_then(Value::as_array) {
                for c in conds {
                    let t = c.get("type").and_then(Value::as_str);
                    let s = c.get("status").and_then(Value::as_str);
                    if t == Some("Accepted") && s == Some("True") {
                        accepted = true;
                    }
                    if t == Some("ResolvedRefs") && s == Some("True") {
                        resolved = true;
                    }
                }
            }
        }
    }
    (accepted, resolved)
}

/// Compute the soft `PublicRouteReady` verdict (status, reason, message) for a
/// public app's hostnames against the registered zones and the route's own
/// status. The route is ALWAYS emitted — this is informational only. 1.83b.
fn evaluate_public_route(
    hostnames: &[String],
    allowed_domains: &[String],
    route_status: Option<&Value>,
) -> (&'static str, String, String) {
    if let Some(uncovered) = hostnames.iter().find(|h| {
        !allowed_domains
            .iter()
            .any(|z| hostname_covered_by_zone(h, z))
    }) {
        return (
            "False",
            "NoMatchingZone".to_string(),
            format!(
                "hostname {uncovered:?} is not under any registered allowedDomains zone; the HTTPRoute is emitted and will attach once the zone is added (apprafter target domain add)"
            ),
        );
    }
    match route_status.map(route_accepted_resolved) {
        Some((true, true)) => (
            "True",
            "Accepted".to_string(),
            "HTTPRoute accepted by the platform Gateway (Accepted, ResolvedRefs).".to_string(),
        ),
        _ => (
            "False",
            "Pending".to_string(),
            "HTTPRoute applied; awaiting Gateway acceptance.".to_string(),
        ),
    }
}

/// Extract `spec.values.gateway.allowedDomains[].domain` from a PlatformStack
/// values block (the 1.83a gateway schema). Empty when the gateway key /
/// allowedDomains is absent. 1.83b.
fn allowed_domains_from_values(values: &PlatformStackValues) -> Vec<String> {
    values
        .extras
        .get("gateway")
        .and_then(|g| g.get("allowedDomains"))
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|e| e.get("domain").and_then(Value::as_str).map(String::from))
                .collect()
        })
        .unwrap_or_default()
}

/// Build the soft `PublicRouteReady` condition, preserving `lastTransitionTime`
/// across status-unchanged reconciles (the k8s convention used by
/// `ready_condition`). 1.83b.
fn public_route_ready_condition(
    hostnames: &[String],
    allowed_domains: &[String],
    route_status: Option<&Value>,
    previous: &[ApplicationCondition],
) -> ApplicationCondition {
    let (status, reason, message) = evaluate_public_route(hostnames, allowed_domains, route_status);
    let last_transition_time = previous
        .iter()
        .find(|c| c.type_ == COND_PUBLIC_ROUTE_READY && c.status == status)
        .map(|c| c.last_transition_time.clone())
        .unwrap_or_else(|| jiff::Timestamp::now().to_string());
    ApplicationCondition {
        type_: COND_PUBLIC_ROUTE_READY.to_string(),
        status: status.to_string(),
        last_transition_time,
        reason,
        message,
        observed_generation: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Walk-found: 2.9 widened the Deployment selector label-set, and
    // because spec.selector is immutable every Deployment created under the
    // prior set 422'd forever. The fix delete+recreates only when the live
    // selector differs from the rendered (stable minimal) one.
    #[test]
    fn selector_needs_migration_detects_widened_selector() {
        let mk = |labels: serde_json::Value| -> Deployment {
            serde_json::from_value(json!({
                "apiVersion": "apps/v1",
                "kind": "Deployment",
                "metadata": {"name": "web"},
                "spec": {
                    "selector": {"matchLabels": labels},
                    "template": {"spec": {"containers": []}}
                }
            }))
            .unwrap()
        };
        // Pre-2.9 (no apprafter.io/application) vs rendered minimal → migrate.
        let existing = mk(json!({
            "app.kubernetes.io/name": "web",
            "app.kubernetes.io/managed-by": "apprafter-operator",
            "apprafter": "true"
        }));
        let desired = mk(json!({"apprafter.io/application": "web"}));
        assert!(selector_needs_migration(&existing, &desired));
        // Post-migration (already minimal) == rendered → steady, no delete.
        assert!(!selector_needs_migration(&desired, &desired));
    }
    use operator_core::{
        ApplicationBaseSpec, ApplicationSpec, MigrationApplicationRef, MigrationApplicationScope,
        MigrationPlanScope, MigrationPlanSpec, MigrationPlanStatus, MigrationTrigger,
    };
    use std::collections::BTreeMap;

    fn app_plan(
        name: &str,
        target_app: &str,
        target_ns: &str,
        environment: &str,
        phase: Option<&str>,
    ) -> MigrationPlan {
        let spec = MigrationPlanSpec {
            scope: MigrationPlanScope {
                type_: "application".into(),
                application: Some(MigrationApplicationScope {
                    ref_: MigrationApplicationRef {
                        name: target_app.into(),
                        namespace: target_ns.into(),
                    },
                    environment: environment.into(),
                }),
                platform: None,
                sourcecredential: None,
            },
            trigger: MigrationTrigger {
                type_: "t".into(),
                field: "f".into(),
                from: None,
                to: None,
                approved_spec_hash: None,
            },
            risks: None,
            changes: None,
            plan: None,
            approvers: None,
            previous_spec_snapshot: None,
        };
        let mut plan = MigrationPlan::new(name, spec);
        // 2.16b: app-scope plans are co-located in the APP namespace (Task 8),
        // so the fixture's metadata.namespace mirrors the app's own ns.
        plan.metadata.namespace = Some(target_ns.into());
        if let Some(p) = phase {
            plan.status = Some(MigrationPlanStatus {
                phase: Some(p.into()),
                ..MigrationPlanStatus::default()
            });
        }
        plan
    }

    fn platform_plan(name: &str) -> MigrationPlan {
        let spec = MigrationPlanSpec {
            scope: MigrationPlanScope {
                type_: "platform".into(),
                application: None,
                platform: Some(operator_core::MigrationPlatformScope {
                    components: vec!["apprafter-operator".into()],
                }),
                sourcecredential: None,
            },
            trigger: MigrationTrigger {
                type_: "t".into(),
                field: "f".into(),
                from: None,
                to: None,
                approved_spec_hash: None,
            },
            risks: None,
            changes: None,
            plan: None,
            approvers: None,
            previous_spec_snapshot: None,
        };
        let mut plan = MigrationPlan::new(name, spec);
        // Platform-scope plans live in the platform `apprafter-system` ns.
        plan.metadata.namespace = Some("apprafter-system".into());
        plan
    }

    // 2.16b Task 11: `pick_any_key_plan` returns the (at most one)
    // key-matching plan of ANY phase. The blocking-vs-not distinction
    // that the old `pick_blocking_plan` applied here now lives in
    // `plan_state` (covered by `plan_state_buckets_by_phase_and_trigger_match`),
    // because the state machine must SEE completed / rejected / failed
    // plans (ConsumeApply / cleanup arms). These tests therefore assert
    // the SCOPE match only — and that phase does NOT filter.
    #[test]
    fn pick_any_key_plan_finds_matching_pending_plan() {
        // Baseline: a plan whose scope matches the Application's name +
        // namespace + environment is picked up.
        let plans = vec![app_plan(
            "parser-pg",
            "parser",
            "demo",
            "prod",
            Some("pending-approval"),
        )];
        let plan = pick_any_key_plan(plans, "parser", "demo", Some("prod"));
        assert!(plan.is_some());
        assert_eq!(plan.unwrap().metadata.name.as_deref(), Some("parser-pg"));
    }

    #[test]
    fn pick_any_key_plan_returns_completed_and_rejected_plans() {
        // Phase does NOT filter here (unlike the old blocking finder) —
        // the state machine needs to consume a `completed` plan and clean
        // up a `rejected` relic, so both must be returned.
        for phase in ["completed", "rejected", "failed", "executing"] {
            let plans = vec![app_plan("parser-pg", "parser", "demo", "prod", Some(phase))];
            assert!(
                pick_any_key_plan(plans, "parser", "demo", Some("prod")).is_some(),
                "phase {phase} must still be returned by the any-phase finder"
            );
        }
        // A just-created plan (no status.phase yet) is returned too.
        let plans = vec![app_plan("parser-pg", "parser", "demo", "prod", None)];
        assert!(pick_any_key_plan(plans, "parser", "demo", Some("prod")).is_some());
    }

    #[test]
    fn pick_any_key_plan_ignores_platform_scope_plans() {
        // Platform-scope plans are observed by PlatformController,
        // not the Application reconciler. Scope filter must exclude them.
        let plans = vec![platform_plan("p-1")];
        let plan = pick_any_key_plan(plans, "parser", "demo", None);
        assert!(plan.is_none());
    }

    #[test]
    fn pick_any_key_plan_filters_by_application_namespace() {
        // Same name in a different namespace must NOT match.
        let plans = vec![app_plan(
            "parser-pg",
            "parser",
            "other-ns",
            "prod",
            Some("pending-approval"),
        )];
        let plan = pick_any_key_plan(plans, "parser", "demo", Some("prod"));
        assert!(plan.is_none());
    }

    #[test]
    fn pick_any_key_plan_filters_by_environment_when_set() {
        // Environments are scoped — a `dev` plan must not match the
        // `prod` reconcile.
        let plans = vec![app_plan(
            "parser-pg",
            "parser",
            "demo",
            "dev",
            Some("pending-approval"),
        )];
        let plan = pick_any_key_plan(plans, "parser", "demo", Some("prod"));
        assert!(plan.is_none());
    }

    #[test]
    fn pick_any_key_plan_ignores_environment_when_caller_passes_none() {
        // The Application's `spec.environment` may be unset (the
        // base-only / single-env case). Environment becomes a wildcard
        // matcher then — any matching app + namespace matches.
        let plans = vec![app_plan(
            "parser-pg",
            "parser",
            "demo",
            "prod",
            Some("pending-approval"),
        )];
        let plan = pick_any_key_plan(plans, "parser", "demo", None);
        assert!(plan.is_some());
    }

    #[test]
    fn build_paused_status_sets_awaiting_migration_phase_and_pending_condition() {
        // Pause-path status contract: phase flips to
        // `AwaitingMigrationApproval`, conditions include
        // `Ready=False/MigrationPending` plus a positive
        // `MigrationPending=True` carrying the plan name.
        let mut app = Application::new("web", ApplicationSpec::default());
        app.metadata.generation = Some(7);
        app.status = Some(ApplicationStatus {
            env_config: None,
            phase: Some("Ready".into()),
            observed_generation: Some(6),
            conditions: None,
            endpoint_url: Some("http://web.demo.svc.cluster.local:80".into()),
            image: None,
            environment: None,
            last_applied_spec: None,
            recommended_resources: None,
            recent_problems: Vec::new(),
            pending_migration: None,
        });
        let status = build_paused_status(&app, "team-a", "web-prod-migration-1", None);

        assert_eq!(
            status.phase.as_deref(),
            Some(PHASE_AWAITING_MIGRATION_APPROVAL)
        );
        // observedGeneration carries the *current* generation —
        // the controller observed this revision but chose to
        // pause. Argo CD diffs read this to surface "sync paused
        // on rev=N".
        assert_eq!(status.observed_generation, Some(7));
        // EndpointURL preserved — children still running.
        assert_eq!(
            status.endpoint_url.as_deref(),
            Some("http://web.demo.svc.cluster.local:80")
        );

        let conds = status.conditions.as_ref().expect("conditions");
        let ready = conds.iter().find(|c| c.type_ == "Ready").expect("ready");
        assert_eq!(ready.status, "False");
        assert_eq!(ready.reason, "MigrationPending");

        let pending = conds
            .iter()
            .find(|c| c.type_ == COND_MIGRATION_PENDING)
            .expect("migration pending");
        assert_eq!(pending.status, "True");
        assert!(pending.message.contains("web-prod-migration-1"));
        // 2.16b (Task 11 review Risk 2): the message references the plan's
        // REAL namespace (the app namespace), not the platform
        // `apprafter-system` — an app-scope plan lives in the app's own ns.
        assert!(pending.message.contains("team-a/web-prod-migration-1"));
        assert!(!pending.message.contains("apprafter-system"));
        // The Ready condition message carries the same real namespace.
        assert!(ready.message.contains("team-a/web-prod-migration-1"));
        assert!(!ready.message.contains("apprafter-system"));
    }

    #[test]
    fn build_paused_status_preserves_endpoint_when_status_absent() {
        // First reconcile that pauses before ever succeeding:
        // app.status is None. Endpoint stays None too.
        let app = Application::new("web", ApplicationSpec::default());
        let status = build_paused_status(&app, "team-a", "plan-1", None);
        assert!(status.endpoint_url.is_none());
        assert_eq!(
            status.phase.as_deref(),
            Some(PHASE_AWAITING_MIGRATION_APPROVAL)
        );
    }

    #[test]
    fn pause_status_builders_carry_the_baseline_forward() {
        // 2.16b WALK-FOUND regression: apply_status is SSA under a single
        // field manager, so a paused status payload that OMITS
        // `lastAppliedSpec` makes the apiserver PRUNE the stamped baseline
        // (the manager relinquishes it). That wiped the baseline on the very
        // next reconcile → detection was skipped → the gate deleted its own
        // MigrationPlan (the pause self-cancelled in ~200ms). Every
        // pause/awaiting builder MUST re-send the existing baseline so the
        // SSA manager keeps ownership and it survives the pause.
        let baseline = ApplicationSpec {
            environment: Some("dev".into()),
            ..Default::default()
        };
        let mut app = Application::new("web", ApplicationSpec::default());
        app.status = Some(ApplicationStatus {
            env_config: None,
            phase: Some("Ready".into()),
            observed_generation: Some(3),
            conditions: None,
            endpoint_url: None,
            image: None,
            environment: Some("dev".into()),
            last_applied_spec: Some(baseline.clone()),
            recommended_resources: None,
            recent_problems: Vec::new(),
            pending_migration: None,
        });

        // All four production pause/awaiting builders must preserve it.
        for (label, got) in [
            (
                "paused",
                build_paused_status(&app, "team-a", "web-dev-migration-1", None),
            ),
            (
                "migration-failed",
                build_migration_failed_status(&app, "web-dev-migration-1"),
            ),
            (
                "resource-claim",
                build_resource_claim_paused_status(&app, &["pg".to_string()]),
            ),
            (
                "env-secret-missing",
                build_env_secret_missing_status(&app, &["DB missing".to_string()]),
            ),
        ] {
            assert_eq!(
                got.last_applied_spec.as_ref().and_then(|s| s.environment.as_deref()),
                Some("dev"),
                "{label} status dropped the migration baseline — SSA will prune it and the gate self-cancels"
            );
        }

        // And `existing_baseline` returns None when there is no prior stamp
        // (first reconcile) — the render path stamps it, the pause path must
        // not fabricate one.
        let fresh = Application::new("web", ApplicationSpec::default());
        assert!(existing_baseline(&fresh).is_none());
    }

    // ---- 2.16b (R3-mn-d): soft-destructive notes (SoftDestructiveChange) ----

    #[test]
    fn soft_event_type_escalates_remaining_warning_ops() {
        for op in ["env-literal-removal", "scale-down"] {
            assert_eq!(soft_event_type(op), EventType::Warning);
        }
        assert_eq!(soft_event_type("image-tag-change"), EventType::Normal);
        // `needs.*.size` is soft but stays Normal.
        assert_eq!(soft_event_type("needs-size-change"), EventType::Normal);
    }

    #[test]
    fn soft_note_trigger_maps_every_note_shape() {
        assert_eq!(
            soft_note_trigger("removed env DATABASE_URL (literal)"),
            "env-literal-removal"
        );
        assert_eq!(
            soft_note_trigger("changed needs.pg.main size"),
            "needs-size-change"
        );
        assert_eq!(
            soft_note_trigger("image tag app:v1→app:v2"),
            "image-tag-change"
        );
        assert_eq!(soft_note_trigger("scaled down 3→1"), "scale-down");
    }

    #[test]
    fn soft_destructive_notes_lists_soft_ops() {
        use operator_core::{OneOrMany, ServiceNeed};

        // old: env X=literal + needs.pg size small
        let mut env = std::collections::BTreeMap::new();
        env.insert("X".to_string(), EnvValue::Literal("hi".into()));
        let old = ApplicationBaseSpec {
            env: Some(env),
            needs: Some(Needs {
                pg: Some(OneOrMany::One(ServiceNeed {
                    size: Some("small".into()),
                    ..Default::default()
                })),
                ..Default::default()
            }),
            ..Default::default()
        };

        // new: env X removed (soft literal removal) + needs.pg size large (soft)
        let new = ApplicationBaseSpec {
            needs: Some(Needs {
                pg: Some(OneOrMany::One(ServiceNeed {
                    size: Some("large".into()),
                    ..Default::default()
                })),
                ..Default::default()
            }),
            ..Default::default()
        };

        let notes = soft_destructive_notes(&old, &new);
        assert!(
            notes.iter().any(|n| n.contains("env") && n.contains("X")),
            "expected an env-X removal note, got {notes:?}"
        );
        assert!(
            notes.iter().any(|n| n.contains("size")),
            "expected a size-change note, got {notes:?}"
        );
    }

    #[test]
    fn detect_changes_gates_selector_change_without_soft_notes() {
        use operator_core::OneOrMany;
        let baseline_spec = ApplicationSpec {
            base: Some(ApplicationBaseSpec {
                image: Some("ghcr.io/acme/app:v1".into()),
                needs: Some(Needs {
                    pg: Some(OneOrMany::One(pg_selector_need("tier-a"))),
                    ..Default::default()
                }),
                ..Default::default()
            }),
            ..Default::default()
        };
        let app = Application::new(
            "web",
            ApplicationSpec {
                base: Some(ApplicationBaseSpec {
                    image: Some("ghcr.io/acme/app:v1".into()),
                    needs: Some(Needs {
                        pg: Some(OneOrMany::One(pg_selector_need("tier-b"))),
                        ..Default::default()
                    }),
                    ..Default::default()
                }),
                ..Default::default()
            },
        );
        let new_eff = app.spec.base.clone().unwrap();
        let (candidates, change, soft_notes) =
            detect_changes_against_baseline(&app, Some(&baseline_spec), &new_eff);
        assert_eq!(candidates.len(), 1);
        assert_eq!(
            change.as_ref().unwrap().trigger_type,
            "needs-selector-change"
        );
        assert_eq!(change.as_ref().unwrap().classification, "data-migration");
        assert!(soft_notes.is_empty());
    }

    /// A `needs.pg` `ServiceNeed` carrying only `selector: {tier: <tier>}`.
    fn pg_selector_need(tier: &str) -> operator_core::ServiceNeed {
        operator_core::ServiceNeed {
            selector: Some(
                [("tier".to_string(), tier.to_string())]
                    .into_iter()
                    .collect(),
            ),
            ..Default::default()
        }
    }

    #[test]
    fn soft_destructive_notes_empty_when_no_soft_change() {
        use operator_core::{OneOrMany, ServiceNeed};
        let s = ApplicationBaseSpec {
            needs: Some(Needs {
                pg: Some(OneOrMany::One(ServiceNeed::default())),
                ..Default::default()
            }),
            ..Default::default()
        };
        assert!(soft_destructive_notes(&s, &s).is_empty());
    }

    #[test]
    fn soft_destructive_notes_covers_image_tag_and_scale_down_and_size() {
        use operator_core::{OneOrMany, ServiceNeed};
        let pg_sized = |size: &str| ServiceNeed {
            size: Some(size.into()),
            ..Default::default()
        };
        // image tag change (repo unchanged) → soft; scale down 3→2; pg size change.
        let old = ApplicationBaseSpec {
            image: Some("ghcr.io/acme/api:v1".into()),
            replicas: Some(3),
            needs: Some(Needs {
                pg: Some(OneOrMany::One(pg_sized("10Gi"))),
                ..Default::default()
            }),
            ..Default::default()
        };
        let new = ApplicationBaseSpec {
            image: Some("ghcr.io/acme/api:v2".into()),
            replicas: Some(2), // scale down N->M, M>0 → soft
            needs: Some(Needs {
                pg: Some(OneOrMany::One(pg_sized("20Gi"))),
                ..Default::default()
            }),
            ..Default::default()
        };

        let notes = soft_destructive_notes(&old, &new);
        assert!(
            notes.iter().any(|n| n.contains("v1") && n.contains("v2")),
            "expected an image-tag note, got {notes:?}"
        );
        assert!(
            notes.iter().any(|n| n.contains("3") && n.contains("2")),
            "expected a scale-down note, got {notes:?}"
        );
        assert!(
            notes.iter().any(|n| n.to_lowercase().contains("size")),
            "expected a size note, got {notes:?}"
        );
    }

    #[test]
    fn soft_destructive_notes_ignores_hard_and_neutral_changes() {
        use operator_core::{EnvRef, OneOrMany, ServiceNeed};
        // env REF removal is hard-gated, not soft → not listed.
        let mut env = std::collections::BTreeMap::new();
        env.insert(
            "DB".to_string(),
            EnvValue::Ref(EnvRef::Claim("pg.url".into())),
        );
        let old = ApplicationBaseSpec {
            env: Some(env),
            ..Default::default()
        };
        let new = ApplicationBaseSpec::default();
        assert!(soft_destructive_notes(&old, &new).is_empty());

        // scale UP (2->3) and scale-to-ZERO are NOT soft-destructive here.
        let up = soft_destructive_notes(
            &ApplicationBaseSpec {
                replicas: Some(2),
                ..Default::default()
            },
            &ApplicationBaseSpec {
                replicas: Some(3),
                ..Default::default()
            },
        );
        assert!(
            up.is_empty(),
            "scale-up must not be a soft note, got {up:?}"
        );
        let to_zero = soft_destructive_notes(
            &ApplicationBaseSpec {
                replicas: Some(2),
                ..Default::default()
            },
            &ApplicationBaseSpec {
                replicas: Some(0),
                ..Default::default()
            },
        );
        assert!(
            to_zero.is_empty(),
            "scale-to-zero is HARD-gated, not a soft note, got {to_zero:?}"
        );

        // image REPO change is hard-gated, not soft.
        let repo = soft_destructive_notes(
            &ApplicationBaseSpec {
                image: Some("ghcr.io/acme/api:v1".into()),
                ..Default::default()
            },
            &ApplicationBaseSpec {
                image: Some("ghcr.io/acme/other:v1".into()),
                ..Default::default()
            },
        );
        assert!(repo.is_empty(), "image-repo change is hard, got {repo:?}");

        // adding a need is neutral (needs-removal is hard, needs-add is neutral).
        let add = soft_destructive_notes(
            &ApplicationBaseSpec::default(),
            &ApplicationBaseSpec {
                needs: Some(Needs {
                    pg: Some(OneOrMany::One(ServiceNeed::default())),
                    ..Default::default()
                }),
                ..Default::default()
            },
        );
        assert!(add.is_empty(), "needs-add is neutral, got {add:?}");
    }

    #[test]
    fn migration_pending_condition_preserves_transition_time_when_already_true() {
        // Same k8s convention as ready_condition: timestamp
        // moves only when status flips. The condition starts
        // at True the moment a plan appears; subsequent
        // reconciles must NOT bump the timestamp until the
        // plan resolves and we drop the condition.
        let prior = vec![ApplicationCondition {
            type_: COND_MIGRATION_PENDING.into(),
            status: "True".into(),
            last_transition_time: "2026-05-22T12:00:00+00:00".into(),
            reason: "MigrationPlanPending".into(),
            message: "old message".into(),
            observed_generation: None,
        }];
        let next = migration_pending_condition("team-a", "plan-1", &prior);
        assert_eq!(next.last_transition_time, "2026-05-22T12:00:00+00:00");
    }

    #[test]
    fn endpoint_url_uses_cluster_local_fqdn() {
        let url = cluster_internal_endpoint_url("web", "default", 80);
        assert_eq!(url, "http://web.default.svc.cluster.local:80");
    }

    #[test]
    fn into_apply_payload_injects_apiversion_and_kind() {
        let value = into_apply_payload(
            "apps/v1",
            "Deployment",
            &serde_json::json!({"metadata": {"name": "x"}}),
        )
        .unwrap();
        let map = value.as_object().unwrap();
        assert_eq!(
            map.get("apiVersion").and_then(|v| v.as_str()),
            Some("apps/v1")
        );
        assert_eq!(map.get("kind").and_then(|v| v.as_str()), Some("Deployment"));
        // The original metadata.name still survives.
        assert_eq!(
            map.get("metadata")
                .and_then(|v| v.get("name"))
                .and_then(|v| v.as_str()),
            Some("x")
        );
    }

    #[test]
    fn build_status_carries_observed_generation_phase_and_endpoint() {
        let mut app = Application::new("web", ApplicationSpec::default());
        app.metadata.generation = Some(7);
        let conds = vec![ready_condition("True", "Ok", "ok", &[])];
        let s = build_status(&app, "Ready", conds, Some("http://x:80".into()));
        assert_eq!(s.phase.as_deref(), Some("Ready"));
        assert_eq!(s.observed_generation, Some(7));
        assert_eq!(s.endpoint_url.as_deref(), Some("http://x:80"));
        let cs = s.conditions.expect("conditions");
        assert_eq!(cs.len(), 1);
        assert_eq!(cs[0].type_, "Ready");
        assert_eq!(cs[0].status, "True");
    }

    #[test]
    fn build_status_surfaces_spec_environment() {
        // 2.9 (ADR 0044): the per-CR `spec.environment` is mirrored into
        // `status.environment` so consumers see which env this
        // Application resolves against.
        let mut app = Application::new("web", ApplicationSpec::default());
        app.spec.environment = Some("prod".into());
        let st = build_status(&app, "Ready", vec![], None);
        assert_eq!(st.environment.as_deref(), Some("prod"));
    }

    #[test]
    fn ready_condition_preserves_transition_time_when_status_unchanged() {
        // Regression guard for v0.1.63: the operator wrote status
        // on every reconcile, and the previous `ready_condition`
        // always set `jiff::Timestamp::now()` for lastTransitionTime — so each
        // write produced a status-diff, the apiserver fired a
        // watch event on our own update, and the controller looped
        // hot. Per k8s convention `lastTransitionTime` moves only
        // when the condition's `status` value changes. With the
        // fix in place, a second `ready_condition` call carrying
        // the previous condition slice must return the SAME
        // timestamp string.
        let previous = vec![ApplicationCondition {
            type_: "Ready".to_string(),
            status: "True".to_string(),
            last_transition_time: "2026-05-11T00:21:18.194260724+00:00".to_string(),
            reason: "ReconcileSucceeded".to_string(),
            message: "first reconcile".to_string(),
            observed_generation: None,
        }];
        let next = ready_condition(
            "True",
            "ReconcileSucceeded",
            "Reconcile completed; child Deployment and Service applied.",
            &previous,
        );
        assert_eq!(
            next.last_transition_time, previous[0].last_transition_time,
            "lastTransitionTime must be preserved when status is unchanged (k8s convention)"
        );
        assert_eq!(next.status, "True");
    }

    #[test]
    fn ready_condition_bumps_transition_time_when_status_flips() {
        // The other half of the invariant: when status DOES change
        // (True ↔ False), the timestamp MUST move forward so
        // downstream tooling (alertmanager, dashboards, audit
        // logs) sees a real transition event.
        let previous = vec![ApplicationCondition {
            type_: "Ready".to_string(),
            status: "False".to_string(),
            last_transition_time: "2026-05-11T00:00:00+00:00".to_string(),
            reason: "ApplyFailed".to_string(),
            message: "old".to_string(),
            observed_generation: None,
        }];
        let next = ready_condition("True", "ReconcileSucceeded", "now ok", &previous);
        assert_ne!(
            next.last_transition_time, previous[0].last_transition_time,
            "lastTransitionTime must change when status flips False → True"
        );
        assert_eq!(next.status, "True");
    }

    #[test]
    fn ready_condition_has_rfc3339_timestamp_and_required_fields() {
        let c = ready_condition(
            "False",
            "ApplyFailed",
            "the deployment apply step returned an error",
            &[],
        );
        assert_eq!(c.type_, "Ready");
        assert_eq!(c.status, "False");
        assert_eq!(c.reason, "ApplyFailed");
        assert!(c.message.contains("apply step"));
        // RFC3339 timestamps look like `2026-05-08T12:34:56.789+00:00`
        // — assert the structural anchors.
        assert!(
            c.last_transition_time.contains('T'),
            "{}",
            c.last_transition_time
        );
        assert!(
            c.last_transition_time.ends_with("+00:00") || c.last_transition_time.ends_with('Z'),
            "{}",
            c.last_transition_time
        );
    }

    #[test]
    fn is_deletion_marked_detects_deletion_timestamp() {
        // Regression guard (1.79c walk-fix #4): the reconcile loop must
        // skip Applications carrying a deletionTimestamp, otherwise it
        // re-applies the Deployment a cascade delete is removing and the
        // Argo CD finalizer hangs forever.
        let mut app = Application::new("web", ApplicationSpec::default());
        assert!(!is_deletion_marked(&app));
        app.metadata.deletion_timestamp =
            Some(operator_core::k8s_time::time(jiff::Timestamp::now()));
        assert!(is_deletion_marked(&app));
    }

    // ---- 2.4d: pure ResourceClaim generation + pause helpers ----

    use operator_core::{
        ResourceClaim, ResourceClaimSpec, ResourceClaimStatus, ServiceNeed,
        COND_RESOURCE_CLAIM_PENDING, PHASE_AWAITING_RESOURCE_CLAIM,
    };

    /// Build an `ApplicationBaseSpec` from a `type → ServiceNeed` map.
    /// 2.6b: `needs` is a closed struct, so the test-input map is folded
    /// into a `Needs` (each type → a scalar `OneOrMany::One`). Unknown
    /// keys panic — tests only use the six service types. `jetstream`
    /// carries its own type (`JetStreamNeed`, ADR 0061 §6), not
    /// `OneOrMany<ServiceNeed>` — the caller's `ServiceNeed` fields that
    /// still apply (`selector`/`size`/`name`/`persistent`) carry over;
    /// the jetstream-only fields (`dynamicStreams`/`streams`/`consume`)
    /// default empty, which is fine since no test uses this helper with
    /// `ty == "jetstream"` today.
    fn base_with_needs(needs: BTreeMap<String, ServiceNeed>) -> ApplicationBaseSpec {
        use operator_core::{JetStreamNeed, Needs, OneOrMany};
        let mut n = Needs::default();
        for (ty, need) in needs {
            match ty.as_str() {
                "pg" => n.pg = Some(OneOrMany::One(need)),
                "jetstream" => {
                    n.jetstream = Some(JetStreamNeed {
                        selector: need.selector,
                        size: need.size,
                        name: need.name,
                        persistent: need.persistent,
                        ..Default::default()
                    })
                }
                "clickhouse" => n.clickhouse = Some(OneOrMany::One(need)),
                "redis" => n.redis = Some(OneOrMany::One(need)),
                "s3" => n.s3 = Some(OneOrMany::One(need)),
                "notifications" => n.notifications = Some(OneOrMany::One(need)),
                other => panic!("base_with_needs: unknown service type {other}"),
            }
        }
        ApplicationBaseSpec {
            image: Some("ghcr.io/acme/web:1.0".into()),
            needs: Some(n),
            ..Default::default()
        }
    }

    #[test]
    fn claim_name_joins_app_and_type_and_is_dns1123_safe() {
        // Unnamed default (name=None): unchanged `<app>-<type>`.
        assert_eq!(claim_name("parser", "pg", None), "parser-pg");
        // Non-alphanumerics fold to `-`, lowercase, trailing `-` trimmed.
        let n = claim_name("My_App.", "Redis_Cache_", None);
        assert_eq!(n, "my-app--redis-cache");
        // DNS-1123 validity: lowercased, no `_`, start/end alphanumeric.
        assert!(!n.contains('_'));
        assert_eq!(n, n.to_lowercase());
        assert!(n.chars().next().unwrap().is_ascii_alphanumeric());
        assert!(n.chars().last().unwrap().is_ascii_alphanumeric());
        // Truncates to 63 bytes.
        let long = claim_name(&"a".repeat(80), &"b".repeat(80), None);
        assert!(long.len() <= 63, "len was {}", long.len());
        assert!(long.chars().last().unwrap().is_ascii_alphanumeric());
    }

    #[test]
    fn claim_name_appends_folded_name_when_present() {
        // 2.6b: a named entry yields `<app>-<type>-<fold(name)>`.
        assert_eq!(
            claim_name("parser", "pg", Some("analytics")),
            "parser-pg-analytics"
        );
        // The name is DNS-1123-folded too (uppercase + `_`/`.` → `-`).
        assert_eq!(
            claim_name("parser", "pg", Some("Analytics_DB")),
            "parser-pg-analytics-db"
        );
        // An empty name behaves like None (no trailing `-`).
        assert_eq!(claim_name("parser", "pg", Some("")), "parser-pg");
        // Still DNS-1123-safe + truncated to 63 bytes even with a long name.
        let long = claim_name(&"a".repeat(40), "pg", Some(&"b".repeat(40)));
        assert!(long.len() <= 63, "len was {}", long.len());
        assert!(!long.contains('_'));
        assert!(long.chars().last().unwrap().is_ascii_alphanumeric());
    }

    #[test]
    fn default_integrated_selector_is_tier_integrated() {
        let sel = default_integrated_selector();
        assert_eq!(sel.get("tier").map(String::as_str), Some("integrated"));
        assert_eq!(sel.len(), 1);
    }

    #[test]
    fn generate_resource_claims_injects_default_selector_and_owner_ref_no_status() {
        let mut needs = BTreeMap::new();
        needs.insert("pg".to_string(), ServiceNeed::default());
        let spec = base_with_needs(needs);
        let payloads = generate_resource_claims(&spec, "parser", "uid-123", "demo");
        assert_eq!(payloads.len(), 1);
        let (name, payload) = &payloads[0];
        assert_eq!(name, "parser-pg");
        assert_eq!(payload["metadata"]["name"], json!("parser-pg"));
        assert_eq!(payload["metadata"]["namespace"], json!("demo"));
        assert_eq!(payload["apiVersion"], json!("apprafter.io/v1alpha1"));
        assert_eq!(payload["kind"], json!("ResourceClaim"));
        assert_eq!(payload["spec"]["type"], json!("pg"));
        // Default selector injected when the need omits it.
        assert_eq!(payload["spec"]["selector"], json!({ "tier": "integrated" }));
        // No size key when absent.
        assert!(payload["spec"].get("size").is_none());
        // ownerRef → Application, controller + blockOwnerDeletion.
        let owner = &payload["metadata"]["ownerReferences"][0];
        assert_eq!(owner["apiVersion"], json!("apprafter.io/v1alpha1"));
        assert_eq!(owner["kind"], json!("Application"));
        assert_eq!(owner["name"], json!("parser"));
        assert_eq!(owner["uid"], json!("uid-123"));
        assert_eq!(owner["controller"], json!(true));
        assert_eq!(owner["blockOwnerDeletion"], json!(true));
        // SSA split guard: the apply payload must carry NO status key.
        assert!(
            payload.get("status").is_none(),
            "claim apply payload must not write status (scheduler/provisioner own it)"
        );
    }

    #[test]
    fn generate_resource_claims_passes_through_selector_and_size() {
        let mut needs = BTreeMap::new();
        needs.insert(
            "pg".to_string(),
            ServiceNeed {
                name: None,
                selector: Some(BTreeMap::from([(
                    "tier".to_string(),
                    "managed".to_string(),
                )])),
                size: Some("small".into()),
                persistent: None,
                ..Default::default()
            },
        );
        let spec = base_with_needs(needs);
        let payloads = generate_resource_claims(&spec, "parser", "uid-1", "demo");
        let (_, payload) = &payloads[0];
        assert_eq!(payload["spec"]["selector"], json!({ "tier": "managed" }));
        assert_eq!(payload["spec"]["size"], json!("small"));
    }

    #[test]
    fn generate_resource_claims_passes_through_the_shared_database_binding() {
        // 2.29 (ADR 0066 §2): a reference need rides the SAME claim as an
        // owned one, carrying the three fields the provisioner branches on.
        // Generating no claim — the `needs.disk.ref` shape — would leave a
        // consumer with no role, no password and no connection Secret.
        let mut needs = BTreeMap::new();
        needs.insert(
            "pg".to_string(),
            ServiceNeed {
                ref_: Some("orders-db".into()),
                access: Some("ro".into()),
                ..Default::default()
            },
        );
        let spec = base_with_needs(needs);
        let payloads = generate_resource_claims(&spec, "parser", "uid-1", "demo");
        assert_eq!(
            payloads.len(),
            1,
            "a reference need still generates a claim"
        );
        let (name, payload) = &payloads[0];
        assert_eq!(name, "parser-pg", "and keeps the ordinary claim name");
        assert_eq!(payload["spec"]["sharedRef"], json!("orders-db"));
        assert_eq!(payload["spec"]["access"], json!("ro"));
        assert_eq!(payload["spec"]["type"], json!("pg"));
    }

    #[test]
    fn generate_resource_claims_omits_the_binding_fields_on_an_owned_need() {
        // The provisioner branches on the PRESENCE of sharedRef, so an owned
        // claim must not carry the key at all — an empty string would route
        // it down the binding path looking for a SharedDatabase called "".
        let mut needs = BTreeMap::new();
        needs.insert("pg".to_string(), ServiceNeed::default());
        let spec = base_with_needs(needs);
        let payloads = generate_resource_claims(&spec, "parser", "uid-1", "demo");
        let pg = &payloads[0].1;
        assert!(pg["spec"].get("sharedRef").is_none());
        assert!(pg["spec"].get("access").is_none());
        assert!(pg["spec"].get("extensions").is_none());
    }

    #[test]
    fn generate_resource_claims_passes_through_extensions() {
        let mut needs = BTreeMap::new();
        needs.insert(
            "pg".to_string(),
            ServiceNeed {
                extensions: Some(vec![operator_core::PgExtension {
                    name: "vector".into(),
                    ..Default::default()
                }]),
                ..Default::default()
            },
        );
        let spec = base_with_needs(needs);
        let payloads = generate_resource_claims(&spec, "parser", "uid-1", "demo");
        assert_eq!(
            payloads[0].1["spec"]["extensions"][0]["name"],
            json!("vector")
        );
        // An absent `version` must not serialize as null — CNPG would read
        // that as an explicit request for the null version.
        assert!(payloads[0].1["spec"]["extensions"][0]
            .get("version")
            .is_none());
    }

    #[test]
    fn generate_resource_claims_passes_through_persistent() {
        // ADR 0042: `needs.<type>.persistent` is copied onto the generated
        // claim's spec so the dragonfly provisioner can route persistent vs
        // ephemeral. Mirrors the `size` passthrough.
        let mut needs = BTreeMap::new();
        needs.insert(
            "redis".to_string(),
            ServiceNeed {
                name: None,
                selector: None,
                size: None,
                persistent: Some(true),
                ..Default::default()
            },
        );
        // A second need WITHOUT persistent must omit the key entirely.
        needs.insert("pg".to_string(), ServiceNeed::default());
        let spec = base_with_needs(needs);
        let payloads = generate_resource_claims(&spec, "parser", "uid-1", "demo");
        // BTreeMap order: pg, redis.
        let pg = &payloads[0].1;
        let redis = &payloads[1].1;
        assert_eq!(redis["spec"]["persistent"], json!(true));
        assert!(
            pg["spec"].get("persistent").is_none(),
            "absent persistent must not emit the key"
        );
    }

    #[test]
    fn generate_resource_claims_puts_jetstream_declarations_only_on_the_jetstream_claim() {
        // 2.5d prerequisite (ADR 0061 §6 amendment): the jetstream
        // permission model's input rides ALONGSIDE the generic `need`
        // projection (`JetStreamNeed::as_service_need()` stays exactly
        // as it is — the generic selector/size/name projection only).
        // An app declaring BOTH `needs.pg` and `needs.disk` alongside
        // `needs.jetstream` must get the sub-block on ONLY the
        // jetstream claim — never pg, never disk (disk takes a wholly
        // separate code path in `generate_resource_claims` that can't
        // reach the new code at all, but asserted explicitly rather
        // than trusted).
        use operator_core::{
            DiskClaim, JetStreamConsume, JetStreamNeed, JetStreamStream, Needs, OneOrMany,
        };

        let spec = ApplicationBaseSpec {
            image: Some("ghcr.io/acme/web:1.0".into()),
            needs: Some(Needs {
                pg: Some(OneOrMany::One(ServiceNeed::default())),
                disk: Some(OneOrMany::One(DiskClaim {
                    size: Some("1Gi".into()),
                    mount_path: "/data".into(),
                    ..Default::default()
                })),
                jetstream: Some(JetStreamNeed {
                    dynamic_streams: true,
                    streams: vec![JetStreamStream {
                        name: "orders".into(),
                        subjects: vec!["shop.orders.>".into()],
                        max_bytes: "1Gi".into(),
                        ..Default::default()
                    }],
                    consume: vec![JetStreamConsume {
                        from: Some("feeder".into()),
                        stream: "blocks-head".into(),
                        durable: "indexer".into(),
                        ..Default::default()
                    }],
                    ..Default::default()
                }),
                ..Default::default()
            }),
            ..Default::default()
        };
        let payloads = generate_resource_claims(&spec, "web", "uid-1", "demo");
        assert_eq!(payloads.len(), 3, "{payloads:?}");

        let find = |suffix: &str| {
            payloads
                .iter()
                .find(|(n, _)| n.ends_with(suffix))
                .unwrap_or_else(|| panic!("no claim named *{suffix}: {payloads:?}"))
                .1
                .clone()
        };

        let pg_payload = find("-pg");
        assert!(
            pg_payload["spec"].get("jetstream").is_none(),
            "pg claim must carry no jetstream block: {pg_payload:?}"
        );
        let disk_payload = find("-disk");
        assert!(
            disk_payload["spec"].get("jetstream").is_none(),
            "disk claim must carry no jetstream block: {disk_payload:?}"
        );

        let js_payload = find("-jetstream");
        let js_spec = &js_payload["spec"]["jetstream"];
        assert_eq!(js_spec["dynamicStreams"], json!(true));
        assert_eq!(js_spec["streams"][0]["name"], json!("orders"));
        assert_eq!(js_spec["streams"][0]["subjects"], json!(["shop.orders.>"]));
        assert_eq!(js_spec["consume"][0]["durable"], json!("indexer"));
        assert_eq!(js_spec["consume"][0]["from"], json!("feeder"));
    }

    #[test]
    fn generate_resource_claims_uses_the_effective_per_environment_jetstream_declarations() {
        // 2.16i: an environment override deep-merges `needs.jetstream` onto
        // `base` — keeping `base-stream` and appending `prod-stream`. Runs
        // the REAL `effective_spec` resolution (not a hand-simulated spec) so
        // this exercises the exact pipeline `generate_resource_claims`'s own
        // production caller runs (`&effective`, not `&app.spec.base`).
        use operator_core::{ApplicationEnvOverride, JetStreamNeed, JetStreamStream, Needs};

        let base_spec = ApplicationBaseSpec {
            image: Some("ghcr.io/acme/web:1.0".into()),
            needs: Some(Needs {
                jetstream: Some(JetStreamNeed {
                    streams: vec![JetStreamStream {
                        name: "base-stream".into(),
                        subjects: vec!["web.>".into()],
                        max_bytes: "1Gi".into(),
                        ..Default::default()
                    }],
                    ..Default::default()
                }),
                ..Default::default()
            }),
            ..Default::default()
        };
        let mut environments = BTreeMap::new();
        environments.insert(
            "prod".to_string(),
            ApplicationEnvOverride {
                needs: Some(Needs {
                    jetstream: Some(JetStreamNeed {
                        streams: vec![JetStreamStream {
                            name: "prod-stream".into(),
                            subjects: vec!["web.>".into()],
                            max_bytes: "2Gi".into(),
                            ..Default::default()
                        }],
                        ..Default::default()
                    }),
                    ..Default::default()
                }),
                ..Default::default()
            },
        );
        let app = Application::new(
            "web",
            ApplicationSpec {
                base: Some(base_spec),
                environments: Some(environments),
                environment: Some("prod".into()),
            },
        );
        let effective =
            effective_spec(&app, app.spec.environment.as_deref()).expect("valid effective spec");
        let payloads = generate_resource_claims(&effective, "web", "uid-1", "demo");
        assert_eq!(payloads.len(), 1, "{payloads:?}");
        let (_, payload) = &payloads[0];
        let streams = payload["spec"]["jetstream"]["streams"]
            .as_array()
            .expect("streams array present");
        assert_eq!(streams.len(), 2, "{payload:?}");
        assert_eq!(
            streams[0]["name"],
            json!("base-stream"),
            "deep-merge must preserve base's stream: {payload:?}"
        );
        assert_eq!(
            streams[1]["name"],
            json!("prod-stream"),
            "deep-merge must append the environment's stream: {payload:?}"
        );
    }

    #[test]
    fn generate_resource_claims_emits_one_claim_per_named_array_entry() {
        // 2.6b: a `needs.pg` array of two named entries → two claims
        // `app-pg-a` + `app-pg-b`, each carrying `spec.type=pg`,
        // `spec.name=<entry name>`, ownerRef → app.
        use operator_core::{Needs, OneOrMany};
        let n = Needs {
            pg: Some(OneOrMany::Many(vec![
                ServiceNeed {
                    name: Some("a".into()),
                    ..Default::default()
                },
                ServiceNeed {
                    name: Some("b".into()),
                    ..Default::default()
                },
            ])),
            ..Default::default()
        };
        let spec = ApplicationBaseSpec {
            image: Some("ghcr.io/acme/web:1.0".into()),
            needs: Some(n),
            ..Default::default()
        };
        let payloads = generate_resource_claims(&spec, "app", "uid-1", "demo");
        assert_eq!(payloads.len(), 2);
        assert_eq!(payloads[0].0, "app-pg-a");
        assert_eq!(payloads[1].0, "app-pg-b");
        // Each claim carries spec.type=pg and spec.name = the entry name so
        // the provisioner can disambiguate sibling claims of one app.
        for (idx, expected_name) in ["a", "b"].iter().enumerate() {
            let payload = &payloads[idx].1;
            assert_eq!(payload["spec"]["type"], json!("pg"));
            assert_eq!(payload["spec"]["name"], json!(expected_name));
            let owner = &payload["metadata"]["ownerReferences"][0];
            assert_eq!(owner["name"], json!("app"));
            assert_eq!(owner["uid"], json!("uid-1"));
        }
    }

    #[test]
    fn generate_resource_claims_scalar_unnamed_omits_spec_name() {
        // The scalar (unnamed default) form is unchanged: ONE `app-pg`
        // claim, and `spec.name` must NOT be emitted (only named array
        // entries carry it).
        let mut needs = BTreeMap::new();
        needs.insert("pg".to_string(), ServiceNeed::default());
        let spec = base_with_needs(needs);
        let payloads = generate_resource_claims(&spec, "app", "uid-1", "demo");
        assert_eq!(payloads.len(), 1);
        assert_eq!(payloads[0].0, "app-pg");
        assert!(
            payloads[0].1["spec"].get("name").is_none(),
            "unnamed default claim must not carry spec.name"
        );
    }

    #[test]
    fn generate_resource_claims_yields_one_payload_per_need_in_deterministic_order() {
        let mut needs = BTreeMap::new();
        needs.insert("redis".to_string(), ServiceNeed::default());
        needs.insert("pg".to_string(), ServiceNeed::default());
        let spec = base_with_needs(needs);
        let payloads = generate_resource_claims(&spec, "app", "u", "ns");
        assert_eq!(payloads.len(), 2);
        // BTreeMap iteration → deterministic: pg before redis.
        assert_eq!(payloads[0].0, "app-pg");
        assert_eq!(payloads[1].0, "app-redis");
    }

    #[test]
    fn generate_resource_claims_emits_disk_claim_unnamed_default() {
        // 2.6b-4: a scalar `needs.disk` entry (no explicit name) →
        // ONE `<app>-disk` claim carrying spec.type=disk + spec.size, the
        // integrated-tier selector, NO spec.name (unnamed default), and
        // NO status. The claim name must match what resolve_disk_mounts
        // looks up (`<app>-disk`).
        let spec = base_with_disk(None, "/data", None);
        let payloads = generate_resource_claims(&spec, "demo-app", "uid-1", "demo");
        assert_eq!(payloads.len(), 1);
        let (name, payload) = &payloads[0];
        assert_eq!(name, "demo-app-disk");
        assert_eq!(payload["metadata"]["name"], json!("demo-app-disk"));
        assert_eq!(payload["spec"]["type"], json!("disk"));
        assert_eq!(payload["spec"]["size"], json!("1Gi"));
        // disk-local provider carries the integrated-tier selector.
        assert_eq!(payload["spec"]["selector"], json!({ "tier": "integrated" }));
        // Unnamed default → no spec.name.
        assert!(
            payload["spec"].get("name").is_none(),
            "unnamed default disk claim must not carry spec.name"
        );
        // SSA split guard: no status on the apply payload.
        assert!(payload.get("status").is_none());
        // ownerRef → Application.
        let owner = &payload["metadata"]["ownerReferences"][0];
        assert_eq!(owner["name"], json!("demo-app"));
        assert_eq!(owner["uid"], json!("uid-1"));
    }

    #[test]
    fn generate_resource_claims_emits_named_disk_claim_with_spec_name() {
        // 2.6b-4: a named disk array entry → `<app>-disk-<name>` carrying
        // spec.name = the entry name so resolve_disk_mounts (which builds
        // the same `<app>-disk-<name>`) pairs the claim with the entry.
        use operator_core::{Needs, OneOrMany};
        let spec = ApplicationBaseSpec {
            image: Some("ghcr.io/acme/web:1.0".into()),
            needs: Some(Needs {
                disk: Some(OneOrMany::Many(vec![DiskClaim {
                    name: Some("data".into()),
                    size: Some("2Gi".into()), // 2.6c: owned-disk path; reference handling in T9/T10
                    reference: None,
                    mount_path: "/var/lib/data".into(),
                    class: None,
                    read_only: None,
                }])),
                ..Default::default()
            }),
            ..Default::default()
        };
        let payloads = generate_resource_claims(&spec, "demo-app", "uid-1", "demo");
        assert_eq!(payloads.len(), 1);
        let (name, payload) = &payloads[0];
        assert_eq!(name, "demo-app-disk-data");
        assert_eq!(payload["spec"]["type"], json!("disk"));
        assert_eq!(payload["spec"]["name"], json!("data"));
        assert_eq!(payload["spec"]["size"], json!("2Gi"));
    }

    /// A claim owned (or not) by `owner_uid`, for the prune tests.
    fn owned_claim(name: &str, owner_uid: Option<&str>, controller: bool) -> ResourceClaim {
        let mut c = ready_claim(name, Some(true), Some("s"));
        c.metadata.owner_references = owner_uid.map(|uid| {
            vec![
                k8s_openapi::apimachinery::pkg::apis::meta::v1::OwnerReference {
                    api_version: "apprafter.io/v1alpha1".into(),
                    kind: "Application".into(),
                    name: "web".into(),
                    uid: uid.into(),
                    controller: Some(controller),
                    block_owner_deletion: Some(true),
                },
            ]
        });
        c
    }

    fn desired(names: &[&str]) -> std::collections::BTreeSet<String> {
        names.iter().map(|s| s.to_string()).collect()
    }

    fn secret_with(keys: &[&str]) -> Secret {
        Secret {
            data: Some(
                keys.iter()
                    .map(|k| (k.to_string(), k8s_openapi::ByteString(b"redacted".to_vec())))
                    .collect(),
            ),
            ..Default::default()
        }
    }

    #[test]
    fn the_digest_is_a_function_of_configuration_not_iteration_order() {
        // An unsorted hash would appear to change on every reconcile and turn
        // the drift signal into permanent noise — the failure mode that makes
        // a surface get ignored.
        let mut a = vec![
            ("s2".to_string(), "k".to_string(), b"v2".to_vec()),
            ("s1".to_string(), "k".to_string(), b"v1".to_vec()),
        ];
        let mut b = vec![
            ("s1".to_string(), "k".to_string(), b"v1".to_vec()),
            ("s2".to_string(), "k".to_string(), b"v2".to_vec()),
        ];
        assert_eq!(env_config_digest(&mut a), env_config_digest(&mut b));
    }

    #[test]
    fn the_digest_matches_an_independently_computed_sha256() {
        // The two tests around this one assert only RELATIVE properties —
        // order-independence and that a change is detected. Both would pass
        // through a change to the digest FORMAT, which is the thing that
        // actually hurts: the value is compared against the one already in
        // `status.envConfig.digest`, so a re-rendered hash makes every
        // application on the cluster report a config change once, for nothing.
        // Added when sha2 0.10 -> 0.11 forced the hex encoding to be rewritten.
        //
        // The literal was computed OUTSIDE Rust, so this pins the framing
        // (big-endian u64 length prefixes) as well as the rendering:
        //
        //   python3 -c "
        //   import hashlib,struct
        //   h=hashlib.sha256()
        //   for s,k,v in [(b's',b'k',b'v')]:
        //       h.update(struct.pack('>Q',len(s))); h.update(s)
        //       h.update(struct.pack('>Q',len(k))); h.update(k)
        //       h.update(struct.pack('>Q',len(v))); h.update(v)
        //   print('sha256:'+h.hexdigest())"
        let mut material = vec![("s".to_string(), "k".to_string(), b"v".to_vec())];
        assert_eq!(
            env_config_digest(&mut material),
            "sha256:700477bc2b594dde8a0ed45f5ff99fd684f427c7475683fd213fb69be358274c"
        );
    }

    #[test]
    fn a_changed_value_changes_the_digest() {
        let mut before = vec![("s".to_string(), "k".to_string(), b"old".to_vec())];
        let mut after = vec![("s".to_string(), "k".to_string(), b"new".to_vec())];
        assert_ne!(
            env_config_digest(&mut before),
            env_config_digest(&mut after)
        );
    }

    #[test]
    fn field_boundaries_cannot_be_shifted_without_changing_the_digest() {
        // Without a length prefix ("ab","c") and ("a","bc") hash alike, so two
        // different configurations would look identical. A drift signal that
        // MISSES a change is worse than none.
        let mut x = vec![("ab".to_string(), "c".to_string(), b"v".to_vec())];
        let mut y = vec![("a".to_string(), "bc".to_string(), b"v".to_vec())];
        assert_ne!(env_config_digest(&mut x), env_config_digest(&mut y));
    }

    #[test]
    fn the_digest_never_contains_the_material() {
        let mut m = vec![(
            "s".to_string(),
            "k".to_string(),
            b"sk_live_super_secret".to_vec(),
        )];
        let d = env_config_digest(&mut m);
        assert!(d.starts_with("sha256:"), "{d}");
        assert!(
            !d.contains("sk_live"),
            "material leaked into the digest: {d}"
        );
    }

    fn rfc3339(s: &str) -> Timestamp {
        str::parse::<jiff::Timestamp>(s).expect("valid RFC3339 test timestamp")
    }

    #[test]
    fn env_config_unchanged_digest_preserves_changed_at() {
        let previous = operator_core::EnvConfigStatus {
            digest: Some("sha256:aaa".to_string()),
            changed_at: Some("2026-12-20T15:40:00+00:00".to_string()),
        };
        let next = resolve_env_config_status(
            Some(&previous),
            "sha256:aaa".to_string(),
            rfc3339("2026-12-20T15:47:54.222Z"),
            Some(rfc3339("2026-12-20T15:47:53Z")),
        );
        assert_eq!(next.digest.as_deref(), Some("sha256:aaa"));
        assert_eq!(
            next.changed_at.as_deref(),
            Some("2026-12-20T15:40:00+00:00")
        );
    }

    #[test]
    fn env_config_first_observation_uses_observed_at_when_predating_deployment() {
        let observed = rfc3339("2026-12-20T15:47:52.400Z");
        let created = rfc3339("2026-12-20T15:47:53Z");
        let next =
            resolve_env_config_status(None, "sha256:aaa".to_string(), observed, Some(created));
        assert_eq!(next.digest.as_deref(), Some("sha256:aaa"));
        assert_eq!(next.changed_at, Some(observed.to_string()));
    }

    #[test]
    fn env_config_first_observation_clamps_to_deployment_creation_on_same_second_truncation_or_retry(
    ) {
        let created = rfc3339("2026-12-20T15:47:53Z");
        for observed_str in [
            "2026-12-20T15:47:53.420Z", // same-second truncation
            "2026-12-20T15:47:58.200Z", // retry after post-Deployment error
        ] {
            let observed = rfc3339(observed_str);
            let next =
                resolve_env_config_status(None, "sha256:aaa".to_string(), observed, Some(created));
            let changed = rfc3339(next.changed_at.as_deref().expect("changed_at stamped"));
            assert_eq!(changed, created, "observed={observed_str}");
            assert!(
                !(created.as_second() < changed.as_second()),
                "pod starting at deployment creation must not be flagged as old config"
            );
        }
    }

    #[test]
    fn env_config_rotation_never_clamps_to_old_deployment_creation() {
        let previous = operator_core::EnvConfigStatus {
            digest: Some("sha256:old".to_string()),
            changed_at: Some("2026-12-20T14:00:00+00:00".to_string()),
        };
        let observed = rfc3339("2026-12-20T15:47:54.222Z");
        let old_created = rfc3339("2026-12-20T14:47:54Z");
        let next = resolve_env_config_status(
            Some(&previous),
            "sha256:new".to_string(),
            observed,
            Some(old_created),
        );
        let changed = rfc3339(next.changed_at.as_deref().expect("changed_at stamped"));
        assert_eq!(changed, observed);
        assert!(changed > old_created);
    }

    #[test]
    fn env_config_empty_previous_struct_behaves_like_first_observation() {
        let previous = operator_core::EnvConfigStatus {
            digest: None,
            changed_at: None,
        };
        let created = rfc3339("2026-12-20T15:47:53Z");
        let observed = rfc3339("2026-12-20T15:47:54.222Z");
        let next = resolve_env_config_status(
            Some(&previous),
            "sha256:aaa".to_string(),
            observed,
            Some(created),
        );
        assert_eq!(next.digest.as_deref(), Some("sha256:aaa"));
        assert_eq!(
            rfc3339(next.changed_at.as_deref().expect("changed_at stamped")),
            created
        );
    }

    #[test]
    fn it_lists_the_keys_a_secret_does_carry() {
        // The whole point of D7's cheapest fix: "carries no key
        // stripe-api-key (it carries: stripe_api_key)" answers the
        // question on the spot. Sorted, so the message is stable.
        let s = secret_with(&["stripe_api_key", "webhook_secret"]);
        assert_eq!(
            describe_available_keys(&s),
            " (it carries: stripe_api_key, webhook_secret)"
        );
    }

    #[test]
    fn it_caps_a_long_key_list_rather_than_paging_a_condition_message() {
        let names: Vec<String> = (0..12).map(|i| format!("k{i:02}")).collect();
        let refs: Vec<&str> = names.iter().map(String::as_str).collect();
        let out = describe_available_keys(&secret_with(&refs));
        assert!(out.contains("and 4 more"), "{out}");
        assert!(!out.contains("k11"), "{out}");
    }

    #[test]
    fn an_empty_secret_says_so_rather_than_rendering_an_empty_list() {
        // "(it carries: )" reads like a bug. This is a real state — a
        // sealed secret whose keys were all removed — and deserves words.
        assert_eq!(
            describe_available_keys(&Secret::default()),
            " (it carries no keys at all)"
        );
    }

    #[test]
    fn key_lookup_covers_both_data_and_string_data() {
        // `stringData` is write-only on a live object, but the check has
        // always accepted either and a Secret built locally uses it.
        let s = Secret {
            string_data: Some([("k".to_string(), "v".to_string())].into_iter().collect()),
            ..Default::default()
        };
        assert!(secret_carries_key(&s, "k"));
        assert!(!secret_carries_key(&s, "other"));
    }

    #[test]
    fn it_prunes_a_claim_the_app_owns_and_no_longer_declares() {
        // The D4 case exactly: a two-need app drops one need. The
        // remaining claim stays; the dropped one goes.
        let live = vec![
            owned_claim("web-pg", Some("uid-1"), true),
            owned_claim("web-redis", Some("uid-1"), true),
        ];
        let out = claims_to_prune(&live, "uid-1", &desired(&["web-pg"]));
        assert_eq!(out, vec!["web-redis"]);
    }

    #[test]
    fn removing_the_last_need_still_prunes() {
        // The position that matters: `has_needs` is false here, so a
        // prune living inside that arm would never run. Every claim is
        // undeclared and every one must go.
        let live = vec![owned_claim("web-pg", Some("uid-1"), true)];
        assert_eq!(
            claims_to_prune(&live, "uid-1", &desired(&[])),
            vec!["web-pg"]
        );
    }

    #[test]
    fn an_empty_app_uid_prunes_nothing_at_all() {
        // `app.metadata.uid` is read with `unwrap_or_default()`, so an
        // Application without one yields "". Matching on "" would delete
        // every claim carrying no controller reference — somebody else's
        // databases. Refusing outright is the only safe reading of "I
        // cannot prove I own this".
        let live = vec![
            owned_claim("web-pg", None, false),
            owned_claim("other-pg", Some("uid-2"), true),
        ];
        assert!(claims_to_prune(&live, "", &desired(&[])).is_empty());
    }

    #[test]
    fn another_applications_claims_are_never_touched() {
        let live = vec![
            owned_claim("web-pg", Some("uid-1"), true),
            owned_claim("other-pg", Some("uid-2"), true),
        ];
        assert_eq!(
            claims_to_prune(&live, "uid-1", &desired(&[])),
            vec!["web-pg"]
        );
    }

    #[test]
    fn a_non_controller_owner_reference_does_not_confer_ownership() {
        // A claim may legitimately carry several owner references; only
        // the CONTROLLING one means "this Application decides whether it
        // exists". Treating any reference as ownership would let a
        // bystander delete it.
        let live = vec![owned_claim("web-pg", Some("uid-1"), false)];
        assert!(claims_to_prune(&live, "uid-1", &desired(&[])).is_empty());
    }

    #[test]
    fn a_claim_already_terminating_is_left_alone() {
        // It has a deletionTimestamp, so the provisioner finalizer is
        // running and the retention snapshot is being written. A second
        // delete would race that.
        let mut c = owned_claim("web-pg", Some("uid-1"), true);
        c.metadata.deletion_timestamp = Some(operator_core::k8s_time::time(jiff::Timestamp::now()));
        assert!(claims_to_prune(&[c], "uid-1", &desired(&[])).is_empty());
    }

    fn ready_claim(name: &str, ready: Option<bool>, secret: Option<&str>) -> ResourceClaim {
        let mut c = ResourceClaim::new(
            name,
            ResourceClaimSpec {
                type_: "pg".into(),
                name: None,
                selector: BTreeMap::from([("tier".to_string(), "integrated".to_string())]),
                size: None,
                persistent: None,
                jetstream: None,
                ..Default::default()
            },
        );
        c.metadata.namespace = Some("demo".into());
        c.status = Some(ResourceClaimStatus {
            provider: None,
            connection_secret_ref: secret.map(String::from),
            ready,
            conditions: None,
            ..Default::default()
        });
        c
    }

    #[test]
    fn unready_claim_names_requires_ready_true_and_connection_secret() {
        // ready + secret → ready (absent from unready list).
        let ready = vec![ready_claim("a-pg", Some(true), Some("a-pg-conn"))];
        assert!(unready_claim_names(&ready).is_empty());
        // ready but no secret → unready (half-ready resume race).
        let half = vec![ready_claim("a-pg", Some(true), None)];
        assert_eq!(unready_claim_names(&half), vec!["a-pg".to_string()]);
        // not ready (with secret) → unready.
        let not_ready = vec![ready_claim("a-pg", Some(false), Some("a-pg-conn"))];
        assert_eq!(unready_claim_names(&not_ready), vec!["a-pg".to_string()]);
        // status missing entirely → unready.
        let no_status = vec![ready_claim("a-pg", None, None)];
        assert_eq!(unready_claim_names(&no_status), vec!["a-pg".to_string()]);
        // multi-claim partial → returns only the unready name(s).
        let partial = vec![
            ready_claim("a-pg", Some(true), Some("a-pg-conn")),
            ready_claim("a-redis", Some(false), None),
        ];
        assert_eq!(unready_claim_names(&partial), vec!["a-redis".to_string()]);
    }

    /// Build a disk-backed ResourceClaim status (no connectionSecretRef;
    /// its output ref is volumeClaimRef — 2.6b / ADR 0043).
    fn disk_claim(name: &str, ready: Option<bool>, vcr: Option<&str>) -> ResourceClaim {
        let mut c = ResourceClaim::new(
            name,
            ResourceClaimSpec {
                type_: "disk".into(),
                name: None,
                selector: BTreeMap::from([("tier".to_string(), "integrated".to_string())]),
                size: Some("1Gi".into()),
                persistent: None,
                jetstream: None,
                ..Default::default()
            },
        );
        c.metadata.namespace = Some("demo".into());
        c.status = Some(ResourceClaimStatus {
            provider: None,
            connection_secret_ref: None,
            volume_claim_ref: vcr.map(String::from),
            ready,
            conditions: None,
            ..Default::default()
        });
        c
    }

    #[test]
    fn unready_claim_names_disk_ready_via_volume_claim_ref() {
        // A disk claim has NO connectionSecretRef — readiness is gated on
        // volumeClaimRef instead (the renderer mounts that PVC).
        let ready = vec![disk_claim(
            "app-disk",
            Some(true),
            Some("claim-demo-app-disk"),
        )];
        assert!(
            unready_claim_names(&ready).is_empty(),
            "ready disk claim with volumeClaimRef must count as ready"
        );
        // ready but no volumeClaimRef (and no secret) → still unready.
        let half = vec![disk_claim("app-disk", Some(true), None)];
        assert_eq!(unready_claim_names(&half), vec!["app-disk".to_string()]);
        // a disk + a pg claim, both ready via their own output refs → empty.
        let mixed = vec![
            disk_claim("app-disk", Some(true), Some("claim-demo-app-disk")),
            ready_claim("app-pg", Some(true), Some("app-pg-conn")),
        ];
        assert!(unready_claim_names(&mixed).is_empty());
    }

    #[test]
    fn build_resource_claim_paused_status_sets_phase_and_conditions() {
        let mut app = Application::new("parser", ApplicationSpec::default());
        app.metadata.generation = Some(4);
        app.status = Some(ApplicationStatus {
            env_config: None,
            phase: Some("Ready".into()),
            observed_generation: Some(3),
            conditions: None,
            endpoint_url: Some("http://parser.demo.svc.cluster.local:80".into()),
            image: None,
            environment: None,
            last_applied_spec: None,
            recommended_resources: None,
            recent_problems: Vec::new(),
            pending_migration: None,
        });
        let status = build_resource_claim_paused_status(&app, &["parser-pg".to_string()]);
        assert_eq!(status.phase.as_deref(), Some(PHASE_AWAITING_RESOURCE_CLAIM));
        // observedGeneration + endpointURL preserved (mirror migration gate).
        assert_eq!(status.observed_generation, Some(4));
        assert_eq!(
            status.endpoint_url.as_deref(),
            Some("http://parser.demo.svc.cluster.local:80")
        );
        let conds = status.conditions.as_ref().expect("conditions");
        let ready = conds.iter().find(|c| c.type_ == "Ready").expect("ready");
        assert_eq!(ready.status, "False");
        assert_eq!(ready.reason, "ResourceClaimPending");
        let pending = conds
            .iter()
            .find(|c| c.type_ == COND_RESOURCE_CLAIM_PENDING)
            .expect("resource claim pending");
        assert_eq!(pending.status, "True");
        assert!(pending.message.contains("parser-pg"));
    }

    #[test]
    fn build_resource_claim_paused_status_preserves_endpoint_when_status_absent() {
        let app = Application::new("parser", ApplicationSpec::default());
        let status = build_resource_claim_paused_status(&app, &["parser-pg".to_string()]);
        assert!(status.endpoint_url.is_none());
        assert_eq!(status.phase.as_deref(), Some(PHASE_AWAITING_RESOURCE_CLAIM));
    }

    #[test]
    fn resource_claim_pending_condition_preserves_transition_time_when_already_true() {
        let prior = vec![ApplicationCondition {
            type_: COND_RESOURCE_CLAIM_PENDING.into(),
            status: "True".into(),
            last_transition_time: "2026-06-01T12:00:00+00:00".into(),
            reason: "ResourceClaimPending".into(),
            message: "old".into(),
            observed_generation: None,
        }];
        let next = resource_claim_pending_condition(&["parser-pg".to_string()], &prior);
        assert_eq!(next.last_transition_time, "2026-06-01T12:00:00+00:00");
        assert!(next.message.contains("parser-pg"));
    }

    #[test]
    fn resource_claim_pending_condition_bumps_transition_time_when_status_changes() {
        // Prior condition was False (or absent) → fresh timestamp.
        let prior = vec![ApplicationCondition {
            type_: COND_RESOURCE_CLAIM_PENDING.into(),
            status: "False".into(),
            last_transition_time: "2026-06-01T12:00:00+00:00".into(),
            reason: "ResourceClaimPending".into(),
            message: "old".into(),
            observed_generation: None,
        }];
        let next = resource_claim_pending_condition(&["parser-pg".to_string()], &prior);
        assert_ne!(next.last_transition_time, "2026-06-01T12:00:00+00:00");
        assert_eq!(next.status, "True");
    }

    /// Rebuild a ResourceClaim from a generated apply payload so the
    /// generate → re-fetch → readiness → pause composition can be
    /// exercised purely (no kube Client). Mirrors what the apiserver
    /// would hand back, plus the provisioner-written status.
    fn claim_from_payload(payload: &Value, status: Option<ResourceClaimStatus>) -> ResourceClaim {
        let name = payload["metadata"]["name"].as_str().unwrap().to_string();
        let type_ = payload["spec"]["type"].as_str().unwrap().to_string();
        let selector: BTreeMap<String, String> =
            serde_json::from_value(payload["spec"]["selector"].clone()).unwrap();
        let mut c = ResourceClaim::new(
            &name,
            ResourceClaimSpec {
                type_,
                name: None,
                selector,
                size: None,
                persistent: None,
                jetstream: None,
                ..Default::default()
            },
        );
        c.metadata.namespace = Some("demo".into());
        c.status = status;
        c
    }

    #[test]
    fn generated_unready_claim_composes_into_pause_status_with_name_in_message() {
        // 2.4d gate composition: generate a claim, simulate the
        // apiserver handing it back WITHOUT provisioner status
        // (status.ready unset), prove the readiness predicate flags
        // it unready and the resulting pause status carries the
        // AwaitingResourceClaim phase + the claim name in the
        // pending-condition message. The full generate → provision →
        // resume loop is the 2.4g real-cluster walk, not a unit.
        let mut needs = BTreeMap::new();
        needs.insert("pg".to_string(), ServiceNeed::default());
        let spec = base_with_needs(needs);
        let payloads = generate_resource_claims(&spec, "parser", "uid-1", "demo");
        assert_eq!(payloads.len(), 1);

        // SSA-split guard, re-asserted at the gate-composition layer:
        // the apply payload must never carry a status key.
        assert!(
            payloads[0].1.get("status").is_none(),
            "claim apply payload must not write status"
        );

        // Fresh claim, no provisioner status yet → unready.
        let fresh = vec![claim_from_payload(&payloads[0].1, None)];
        let unready = unready_claim_names(&fresh);
        assert_eq!(unready, vec!["parser-pg".to_string()]);

        let app = Application::new("parser", ApplicationSpec::default());
        let status = build_resource_claim_paused_status(&app, &unready);
        assert_eq!(status.phase.as_deref(), Some(PHASE_AWAITING_RESOURCE_CLAIM));
        let pending = status
            .conditions
            .as_ref()
            .unwrap()
            .iter()
            .find(|c| c.type_ == COND_RESOURCE_CLAIM_PENDING)
            .expect("pending condition");
        assert!(pending.message.contains("parser-pg"));
    }

    #[test]
    fn generated_ready_claim_clears_the_gate() {
        // The resume half: a claim the provisioner flipped ready
        // (status.ready==true AND connectionSecretRef set) drops out
        // of the unready set, so the gate would NOT pause.
        let mut needs = BTreeMap::new();
        needs.insert("pg".to_string(), ServiceNeed::default());
        let spec = base_with_needs(needs);
        let payloads = generate_resource_claims(&spec, "parser", "uid-1", "demo");
        let provisioned = vec![claim_from_payload(
            &payloads[0].1,
            Some(ResourceClaimStatus {
                provider: Some("pg-integrated".into()),
                connection_secret_ref: Some("parser-pg-conn".into()),
                ready: Some(true),
                conditions: None,
                ..Default::default()
            }),
        )];
        assert!(unready_claim_names(&provisioned).is_empty());
    }

    // ---- 2.4e: resolve ready claims → needs-type → connectionSecretRef ----

    #[test]
    fn resolve_needs_secrets_maps_type_to_connection_secret_ref() {
        // A ready unnamed pg claim with a connection secret resolves to
        // {("pg", None): "parser-pg-conn"}; the map key is the
        // `(spec.type_, spec.name)` identity, the value is
        // `status.connectionSecretRef`.
        let claims = vec![ready_claim("parser-pg", Some(true), Some("parser-pg-conn"))];
        let map = resolve_needs_secrets(&claims);
        assert_eq!(
            map.get(&("pg".to_string(), None)).map(String::as_str),
            Some("parser-pg-conn")
        );
        assert_eq!(map.len(), 1);
    }

    #[test]
    fn resolve_needs_secrets_keys_named_claim_by_spec_name() {
        // 2.6b: a ready NAMED pg claim (spec.name = "analytics") resolves
        // to the `(pg, Some("analytics"))` key so the renderer suffixes
        // its env NAME (DATABASE_URL_ANALYTICS), while the unnamed sibling
        // keeps `(pg, None)` → DATABASE_URL.
        let default = ready_claim("parser-pg", Some(true), Some("parser-pg-conn"));
        let mut named = ready_claim(
            "parser-pg-analytics",
            Some(true),
            Some("parser-pg-analytics-conn"),
        );
        named.spec.name = Some("analytics".to_string());
        let map = resolve_needs_secrets(&[default, named]);
        assert_eq!(
            map.get(&("pg".to_string(), None)).map(String::as_str),
            Some("parser-pg-conn")
        );
        assert_eq!(
            map.get(&("pg".to_string(), Some("analytics".to_string())))
                .map(String::as_str),
            Some("parser-pg-analytics-conn")
        );
        assert_eq!(map.len(), 2);
    }

    #[test]
    fn resolve_needs_secrets_skips_claim_without_connection_secret_ref() {
        // A claim with no connectionSecretRef (status absent or
        // half-ready) must NOT appear in the map — render then skips
        // its injection. (Post-gate this should not happen, but the
        // resolver stays defensive + pure.)
        let claims = vec![
            ready_claim("parser-pg", Some(true), Some("parser-pg-conn")),
            ready_claim("parser-redis", Some(true), None),
        ];
        let map = resolve_needs_secrets(&claims);
        assert_eq!(
            map.get(&("pg".to_string(), None)).map(String::as_str),
            Some("parser-pg-conn")
        );
        assert!(!map.contains_key(&("redis".to_string(), None)));
        assert_eq!(map.len(), 1);
    }

    // ---- 2.6b-4: resolve ready disk claims → DiskMount render input ----

    /// Helper: a ready disk ResourceClaim with a `volumeClaimRef`. `name`
    /// is the claim's `spec.name` (the `(disk, name)` identity); `vcr` the
    /// provisioned PVC name in `status.volumeClaimRef`.
    fn ready_disk_claim(k8s_name: &str, name: Option<&str>, vcr: Option<&str>) -> ResourceClaim {
        let mut c = ResourceClaim::new(
            k8s_name,
            ResourceClaimSpec {
                type_: "disk".into(),
                name: name.map(String::from),
                selector: BTreeMap::from([("tier".to_string(), "integrated".to_string())]),
                size: Some("1Gi".into()),
                persistent: None,
                jetstream: None,
                ..Default::default()
            },
        );
        c.metadata.namespace = Some("demo".into());
        c.status = Some(ResourceClaimStatus {
            provider: None,
            connection_secret_ref: None,
            ready: Some(true),
            conditions: None,
            volume_claim_ref: vcr.map(String::from),
            ..Default::default()
        });
        c
    }

    /// Helper: base spec with a single disk need.
    fn base_with_disk(
        name: Option<&str>,
        mount_path: &str,
        read_only: Option<bool>,
    ) -> ApplicationBaseSpec {
        use operator_core::{Needs, OneOrMany};
        ApplicationBaseSpec {
            image: Some("ghcr.io/acme/web:1.0".into()),
            needs: Some(Needs {
                disk: Some(OneOrMany::One(DiskClaim {
                    name: name.map(String::from),
                    size: Some("1Gi".into()), // 2.6c: owned-disk path; reference handling in T9/T10
                    reference: None,
                    mount_path: mount_path.to_string(),
                    class: None,
                    read_only,
                })),
                ..Default::default()
            }),
            ..Default::default()
        }
    }

    #[test]
    fn disk_identity_name_explicit_wins_else_mountpath_last_segment() {
        // Explicit name passes through (folded).
        assert_eq!(
            disk_identity_name(&DiskClaim {
                name: Some("data".into()),
                size: Some("1Gi".into()), // 2.6c: owned-disk path; reference handling in T9/T10
                reference: None,
                mount_path: "/var/data".into(),
                class: None,
                read_only: None,
            }),
            "data"
        );
        // No name → last non-empty mountPath segment.
        assert_eq!(
            disk_identity_name(&DiskClaim {
                name: None,
                size: Some("1Gi".into()), // 2.6c: owned-disk path; reference handling in T9/T10
                reference: None,
                mount_path: "/var/lib/uploads".into(),
                class: None,
                read_only: None,
            }),
            "uploads"
        );
        // Trailing slash tolerated.
        assert_eq!(
            disk_identity_name(&DiskClaim {
                name: None,
                size: Some("1Gi".into()), // 2.6c: owned-disk path; reference handling in T9/T10
                reference: None,
                mount_path: "/data/".into(),
                class: None,
                read_only: None,
            }),
            "data"
        );
    }

    #[test]
    fn resolve_disk_mounts_pairs_entry_with_ready_claim_volume_claim_ref() {
        // An app `demo-app` with needs.disk.data {mountPath:/data} + a
        // ready claim (k8s name demo-app-disk-data, spec.name=data,
        // volumeClaimRef=claim-demo-app-disk-data) → one DiskMount
        // disk-data@/data → that PVC, readOnly false.
        let spec = base_with_disk(Some("data"), "/data", None);
        let claims = vec![ready_disk_claim(
            "demo-app-disk-data",
            Some("data"),
            Some("claim-demo-app-disk-data"),
        )];
        let mounts = resolve_disk_mounts(&spec, "demo-app", &claims);
        assert_eq!(mounts.len(), 1);
        assert_eq!(mounts[0].volume_name, "disk-data");
        assert_eq!(mounts[0].mount_path, "/data");
        assert!(!mounts[0].read_only);
        assert_eq!(mounts[0].pvc_name, "claim-demo-app-disk-data");
    }

    #[test]
    fn resolve_disk_mounts_derives_name_from_mountpath_and_matches_default_claim() {
        // A disk entry with NO explicit name → derived identity `uploads`,
        // matched against the default disk claim (k8s name demo-app-disk,
        // spec.name=None). readOnly true threads through.
        let spec = base_with_disk(None, "/var/lib/uploads", Some(true));
        let claims = vec![ready_disk_claim(
            "demo-app-disk",
            None,
            Some("claim-demo-app-disk"),
        )];
        let mounts = resolve_disk_mounts(&spec, "demo-app", &claims);
        assert_eq!(mounts.len(), 1);
        assert_eq!(mounts[0].volume_name, "disk-uploads");
        assert_eq!(mounts[0].mount_path, "/var/lib/uploads");
        assert!(mounts[0].read_only);
        assert_eq!(mounts[0].pvc_name, "claim-demo-app-disk");
    }

    #[test]
    fn resolve_disk_mounts_skips_claim_without_volume_claim_ref() {
        // A disk claim with no volumeClaimRef (not yet provisioned) is
        // skipped — render then omits the mount. (Post-gate this should
        // not happen, but the resolver stays defensive.)
        let spec = base_with_disk(Some("data"), "/data", None);
        let claims = vec![ready_disk_claim("demo-app-disk-data", Some("data"), None)];
        assert!(resolve_disk_mounts(&spec, "demo-app", &claims).is_empty());
    }

    #[test]
    fn resolve_disk_mounts_empty_when_no_disk_need() {
        // An app with a non-disk need (pg) yields no disk mounts.
        let mut needs = BTreeMap::new();
        needs.insert("pg".to_string(), ServiceNeed::default());
        let spec = base_with_needs(needs);
        let claims = vec![ready_claim("demo-app-pg", Some(true), Some("conn"))];
        assert!(resolve_disk_mounts(&spec, "demo-app", &claims).is_empty());
    }

    // ---- 2.6c (T9): reference disk (needs.disk.ref) — SharedVolume bind ----

    /// Helper: base spec with a single REFERENCED disk need
    /// (`needs.disk.ref = <ref>`, `mountPath = <mount_path>`, no `size`).
    fn base_with_disk_ref(reference: &str, mount_path: &str) -> ApplicationBaseSpec {
        use operator_core::{Needs, OneOrMany};
        ApplicationBaseSpec {
            image: Some("ghcr.io/acme/web:1.0".into()),
            needs: Some(Needs {
                disk: Some(OneOrMany::One(DiskClaim {
                    name: None,
                    size: None,
                    reference: Some(reference.to_string()),
                    mount_path: mount_path.to_string(),
                    class: None,
                    read_only: None,
                })),
                ..Default::default()
            }),
            ..Default::default()
        }
    }

    /// Helper: a ready `shared-disk` reference ResourceClaim as the
    /// provisioner's T7 arm writes it — type=`shared-disk`, the binding
    /// label `apprafter.io/shared-volume=<ref>`, `status.ready=true`,
    /// `status.volumeClaimRef=<pvc_name>` (no connectionSecretRef).
    fn ready_reference_claim(reference: &str, pvc_name: &str) -> ResourceClaim {
        let mut c = ResourceClaim::new(
            "demo-app-shared-disk",
            ResourceClaimSpec {
                type_: "shared-disk".into(),
                name: None,
                selector: BTreeMap::from([("tier".to_string(), "integrated".to_string())]),
                size: None,
                persistent: None,
                jetstream: None,
                ..Default::default()
            },
        );
        c.metadata.namespace = Some("demo".into());
        c.metadata.labels = Some(BTreeMap::from([(
            "apprafter.io/shared-volume".to_string(),
            reference.to_string(),
        )]));
        c.status = Some(ResourceClaimStatus {
            provider: None,
            connection_secret_ref: None,
            ready: Some(true),
            conditions: None,
            volume_claim_ref: Some(pvc_name.to_string()),
            ..Default::default()
        });
        c
    }

    #[test]
    fn reference_disk_emits_shared_disk_claim_with_label() {
        // A `needs.disk.ref = shared` entry → ONE `shared-disk` claim
        // carrying the binding label + NO size + NO spec.name + the
        // integrated-tier selector + an Application ownerRef.
        let spec = base_with_disk_ref("shared", "/data");
        let claims = generate_resource_claims(&spec, "demo-app", "uid-1", "demo");
        assert_eq!(claims.len(), 1);
        let (name, claim) = claims
            .iter()
            .find(|(_, c)| c["spec"]["type"] == json!("shared-disk"))
            .expect("a shared-disk claim is emitted");
        assert_eq!(name, "demo-app-shared-disk-shared");
        assert_eq!(
            claim["metadata"]["name"],
            json!("demo-app-shared-disk-shared")
        );
        assert_eq!(
            claim["metadata"]["labels"]["apprafter.io/shared-volume"],
            json!("shared")
        );
        assert_eq!(claim["spec"]["selector"], json!({ "tier": "integrated" }));
        // No size + no spec.name on the reference claim.
        assert!(claim["spec"].get("size").is_none());
        assert!(claim["spec"].get("name").is_none());
        // SSA split guard: no status on the apply payload.
        assert!(claim.get("status").is_none());
        // ownerRef → Application (controller + blockOwnerDeletion).
        let owner = &claim["metadata"]["ownerReferences"][0];
        assert_eq!(owner["name"], json!("demo-app"));
        assert_eq!(owner["uid"], json!("uid-1"));
        assert_eq!(owner["controller"], json!(true));
        assert_eq!(owner["blockOwnerDeletion"], json!(true));
    }

    #[test]
    fn reference_disks_array_emits_distinct_claims_per_ref() {
        // Regression: an app with TWO reference disks pointing at DIFFERENT
        // SharedVolumes must emit TWO `shared-disk` claims with DISTINCT k8s
        // names (`<app>-shared-disk-<ref>`).  The old code used
        // `claim_name(app, "shared-disk", None)` → both collapsed to
        // `demo-app-shared-disk` (last-write-wins SSA bug).
        use operator_core::{Needs, OneOrMany};
        let spec = ApplicationBaseSpec {
            image: Some("ghcr.io/acme/web:1.0".into()),
            needs: Some(Needs {
                disk: Some(OneOrMany::Many(vec![
                    DiskClaim {
                        name: None,
                        size: None,
                        reference: Some("shared-a".into()),
                        mount_path: "/a".into(),
                        class: None,
                        read_only: None,
                    },
                    DiskClaim {
                        name: None,
                        size: None,
                        reference: Some("shared-b".into()),
                        mount_path: "/b".into(),
                        class: None,
                        read_only: None,
                    },
                ])),
                ..Default::default()
            }),
            ..Default::default()
        };
        let claims = generate_resource_claims(&spec, "demo-app", "uid-1", "demo");
        assert_eq!(claims.len(), 2, "one claim per referenced SharedVolume");
        let names: Vec<&str> = claims.iter().map(|(n, _)| n.as_str()).collect();
        assert!(
            names.contains(&"demo-app-shared-disk-shared-a"),
            "expected demo-app-shared-disk-shared-a in {names:?}"
        );
        assert!(
            names.contains(&"demo-app-shared-disk-shared-b"),
            "expected demo-app-shared-disk-shared-b in {names:?}"
        );
        // Each carries its own apprafter.io/shared-volume label.
        let label_for = |ref_val: &str| {
            claims.iter().any(|(_, c)| {
                c["metadata"]["labels"]["apprafter.io/shared-volume"] == json!(ref_val)
            })
        };
        assert!(
            label_for("shared-a"),
            "missing shared-volume=shared-a label"
        );
        assert!(
            label_for("shared-b"),
            "missing shared-volume=shared-b label"
        );
    }

    #[test]
    fn resolve_disk_mounts_marks_reference_mount_unowned() {
        // A referenced disk entry pairs with the ready `shared-disk` claim
        // by the `apprafter.io/shared-volume` label, reads its
        // volumeClaimRef as the PVC, and yields a DiskMount with
        // owned=false.
        let spec = base_with_disk_ref("shared", "/data");
        let claims = vec![ready_reference_claim("shared", "sv-ns-shared")];
        let mounts = resolve_disk_mounts(&spec, "demo-app", &claims);
        assert_eq!(mounts.len(), 1);
        assert!(!mounts[0].owned);
        assert_eq!(mounts[0].pvc_name, "sv-ns-shared");
        assert_eq!(mounts[0].mount_path, "/data");
        assert!(!mounts[0].read_only);
    }

    #[test]
    fn resolve_disk_mounts_skips_reference_claim_without_volume_claim_ref() {
        // A `shared-disk` claim not yet bound (no volumeClaimRef) is
        // skipped — render omits the reference mount until the bind lands.
        let spec = base_with_disk_ref("shared", "/data");
        let mut claim = ready_reference_claim("shared", "ignored");
        claim.status.as_mut().unwrap().volume_claim_ref = None;
        assert!(resolve_disk_mounts(&spec, "demo-app", &[claim]).is_empty());
    }

    // ---- 2.4h-d: image-resolution policy gate + ImageResolved condition ----

    use operator_core::ImagePolicy;

    fn base_spec(resolve: Option<&str>) -> ApplicationBaseSpec {
        ApplicationBaseSpec {
            image: Some("ghcr.io/acme/web:1.0".into()),
            image_policy: resolve.map(|r| ImagePolicy {
                resolve: Some(r.to_string()),
            }),
            ..Default::default()
        }
    }

    #[test]
    fn resolve_is_enabled_default_and_off() {
        // Absent imagePolicy => resolution ON (default digest, ADR 0040).
        assert!(image_resolution_enabled(&base_spec(None)));
        // resolve: "digest" => ON.
        assert!(image_resolution_enabled(&base_spec(Some("digest"))));
        // resolve: "off" => OFF (verbatim tag, no registry poll).
        assert!(!image_resolution_enabled(&base_spec(Some("off"))));
        // An empty/unknown policy object (resolve unset) defaults ON.
        let mut spec = base_spec(None);
        spec.image_policy = Some(ImagePolicy { resolve: None });
        assert!(image_resolution_enabled(&spec));
    }

    // ---- ADR 0059: retained digest + pin ----

    fn img(tag: &str, resolved: Option<&str>, prev: Option<&str>) -> StatusImage {
        StatusImage {
            tag: Some(tag.into()),
            resolved: resolved.map(String::from),
            resolved_at: resolved.map(|_| "2026-08-31T10:00:00+00:00".to_string()),
            previous: prev.map(|p| operator_core::StatusImagePrevious {
                resolved: Some(p.into()),
                tag: Some("app:old".into()),
                resolved_at: None,
            }),
            pinned: None,
        }
    }

    #[test]
    fn a_moved_digest_becomes_the_rollback_target() {
        let prior = img("app:latest", Some("app@sha256:aaa"), None);
        let shifted = shift_previous(Some(&prior), Some("app@sha256:bbb")).unwrap();
        assert_eq!(shifted.resolved.as_deref(), Some("app@sha256:aaa"));
        // The tag travels with the digest: after a manifest tag change a bare
        // digest could not say which tag it belonged to, and a status line
        // offering it would read as a claim about the CURRENT tag.
        assert_eq!(shifted.tag.as_deref(), Some("app:latest"));
    }

    #[test]
    fn a_registry_outage_does_not_destroy_the_rollback_target() {
        // The failure arm writes `resolved: None`. Shifting on every write
        // would mean the SECOND consecutive outage reads `prior.resolved ==
        // None` and sets previous = None — the target is gone precisely
        // during the incident someone would roll back because of.
        let prior = img("app:latest", None, Some("app@sha256:aaa"));
        let carried = shift_previous(Some(&prior), None).unwrap();
        assert_eq!(carried.resolved.as_deref(), Some("app@sha256:aaa"));
    }

    #[test]
    fn a_same_digest_re_resolve_does_not_make_rollback_a_no_op() {
        // The 60s throttle expires and the tag still points at the same
        // build. Shifting here would set previous = current, so `rollback`
        // would offer to roll back onto the build being escaped.
        let prior = img("app:latest", Some("app@sha256:bbb"), Some("app@sha256:aaa"));
        let carried = shift_previous(Some(&prior), Some("app@sha256:bbb")).unwrap();
        assert_eq!(carried.resolved.as_deref(), Some("app@sha256:aaa"));
    }

    #[test]
    fn a_first_resolution_has_nothing_to_roll_back_to() {
        assert!(shift_previous(None, Some("app@sha256:aaa")).is_none());
        let fresh = img("app:latest", None, None);
        assert!(shift_previous(Some(&fresh), Some("app@sha256:aaa")).is_none());
    }

    // ---- validate_pin ----

    #[test]
    fn a_well_formed_pin_on_the_same_repository_is_honoured() {
        let d = format!("ghcr.io/acme/web@sha256:{}", "a".repeat(64));
        assert_eq!(
            validate_pin(&d, Some("ghcr.io/acme/web:latest")),
            Ok(d.clone())
        );
    }

    #[test]
    fn a_short_name_image_is_not_rejected_by_registry_normalisation() {
        // `nginx` and `index.docker.io/library/nginx` are the same
        // repository. A string compare would reject every short-name image
        // — and the rejection would look like a security finding.
        let d = format!("nginx@sha256:{}", "b".repeat(64));
        assert!(validate_pin(&d, Some("nginx:1.28")).is_ok());
        assert!(validate_pin(&d, Some("index.docker.io/library/nginx:1.28")).is_ok());
    }

    #[test]
    fn a_pin_naming_another_repository_is_refused() {
        // A pin outliving an image-path change would keep pulling from a
        // DIFFERENT repository — the substitution the migration classifier
        // grades `security-boundary`, arrived at silently.
        let d = format!("ghcr.io/attacker/web@sha256:{}", "c".repeat(64));
        let err = validate_pin(&d, Some("ghcr.io/acme/web:latest")).unwrap_err();
        assert!(err.contains("attacker"), "{err}");
        assert!(err.contains("acme"), "{err}");
    }

    #[test]
    fn a_tag_reference_is_not_a_pin() {
        // Pinning to a tag would pin to nothing: the tag is the thing that
        // moved.
        let err = validate_pin("ghcr.io/acme/web:v1", Some("ghcr.io/acme/web:latest")).unwrap_err();
        assert!(err.contains("not a digest"), "{err}");
    }

    #[test]
    fn a_malformed_digest_is_refused_rather_than_rendered() {
        // The value is spliced verbatim into the container image field, so
        // a truncated hex string would render a reference the kubelet
        // cannot pull — a pin that breaks the app instead of holding it.
        let short = format!("ghcr.io/acme/web@sha256:{}", "a".repeat(63));
        assert!(validate_pin(&short, Some("ghcr.io/acme/web:latest")).is_err());
        let upper = format!("ghcr.io/acme/web@sha256:{}", "A".repeat(64));
        assert!(validate_pin(&upper, Some("ghcr.io/acme/web:latest")).is_err());
    }

    #[test]
    fn a_pin_with_no_manifest_image_is_refused() {
        let d = format!("ghcr.io/acme/web@sha256:{}", "a".repeat(64));
        assert!(validate_pin(&d, None).is_err());
    }

    // ---- ImageResolvedState ----

    #[test]
    fn a_pinned_app_reports_true_not_false() {
        // The rendered reference IS a digest, which is what this condition
        // asserts. `False` would read as a fault to health-gated automation,
        // and being deliberately held is not a fault.
        let s = ImageResolvedState::Pinned {
            digest: "app@sha256:aaa".into(),
            tag: "app:latest".into(),
            app: "web".into(),
        };
        let c = image_resolved_condition(&s, &[]);
        assert_eq!(c.status, "True");
        assert_eq!(c.reason, "Pinned");
        // The message must name the way out. An absent condition is
        // unreadable by a human; a present one that does not say how to
        // resume is barely better.
        assert!(
            c.message.contains("apprafter app unpin web"),
            "{}",
            c.message
        );
        assert!(c.message.contains("app:latest"), "{}", c.message);
    }

    #[test]
    fn a_rejected_pin_is_loud_and_says_the_app_still_follows_the_tag() {
        let s = ImageResolvedState::PinRejected {
            why: "pin names repository `x` but the manifest names `y`".into(),
            tag: "app:latest".into(),
        };
        let c = image_resolved_condition(&s, &[]);
        assert_eq!(c.status, "False");
        assert_eq!(c.reason, "PinRejected");
        assert!(c.message.contains("following app:latest"), "{}", c.message);
    }

    #[test]
    fn resolved_to_pinned_stamps_a_new_transition_time() {
        // Both are `status: True`, so a lookup keyed on status alone would
        // inherit the older timestamp and the condition could not say when
        // the pin took effect.
        let prior = vec![ApplicationCondition {
            type_: COND_IMAGE_RESOLVED.into(),
            status: "True".into(),
            last_transition_time: "2026-06-05T10:00:00+00:00".into(),
            reason: "Resolved".into(),
            message: "ok".into(),
            observed_generation: None,
        }];
        let next = image_resolved_condition(
            &ImageResolvedState::Pinned {
                digest: "app@sha256:aaa".into(),
                tag: "app:latest".into(),
                app: "web".into(),
            },
            &prior,
        );
        assert_eq!(next.status, "True");
        assert_ne!(next.last_transition_time, "2026-06-05T10:00:00+00:00");
    }

    #[test]
    fn image_resolved_condition_ok_is_true_resolved() {
        let c = image_resolved_condition(&ImageResolvedState::Resolved, &[]);
        assert_eq!(c.type_, COND_IMAGE_RESOLVED);
        assert_eq!(c.status, "True");
        assert_eq!(c.reason, "Resolved");
    }

    #[test]
    fn image_resolved_condition_failure_is_false_with_message() {
        // The failure path carries the error string into `message` so
        // `kubectl describe` surfaces WHY the verbatim tag was rendered.
        let c = image_resolved_condition(
            &ImageResolvedState::ResolveFailed {
                error: "registry returned status 404".into(),
                kept: None,
            },
            &[],
        );
        assert_eq!(c.status, "False");
        assert_eq!(c.reason, "ResolveFailed");
        assert!(c.message.contains("404"));
    }

    #[test]
    fn image_resolved_condition_preserves_transition_time_when_status_unchanged() {
        // Same k8s convention as ready_condition: timestamp moves only
        // when `status` flips. A second resolve that still succeeds must
        // NOT bump the timestamp (else the operator hot-loops on its own
        // status write).
        let prior = vec![ApplicationCondition {
            type_: COND_IMAGE_RESOLVED.into(),
            status: "True".into(),
            last_transition_time: "2026-06-05T10:00:00+00:00".into(),
            reason: "Resolved".into(),
            message: "old".into(),
            observed_generation: None,
        }];
        let next = image_resolved_condition(&ImageResolvedState::Resolved, &prior);
        assert_eq!(next.last_transition_time, "2026-06-05T10:00:00+00:00");
    }

    #[test]
    fn image_resolved_condition_bumps_transition_time_when_status_flips() {
        // True (resolved) → False (registry went down this cycle): the
        // transition timestamp MUST advance so downstream tooling sees a
        // real event.
        let prior = vec![ApplicationCondition {
            type_: COND_IMAGE_RESOLVED.into(),
            status: "True".into(),
            last_transition_time: "2026-06-05T10:00:00+00:00".into(),
            reason: "Resolved".into(),
            message: "ok".into(),
            observed_generation: None,
        }];
        let next = image_resolved_condition(
            &ImageResolvedState::ResolveFailed {
                error: "timeout".into(),
                kept: None,
            },
            &prior,
        );
        assert_eq!(next.status, "False");
        assert_ne!(next.last_transition_time, "2026-06-05T10:00:00+00:00");
    }

    // ---- 2.4h Fix 1 (A): registry HEAD throttle (should_resolve_image) ----

    fn status_image(tag: Option<&str>, resolved: Option<&str>, at: Option<&str>) -> StatusImage {
        StatusImage {
            tag: tag.map(String::from),
            resolved: resolved.map(String::from),
            resolved_at: at.map(String::from),
            previous: None,
            pinned: None,
        }
    }

    #[test]
    fn should_resolve_image_when_no_prior_status() {
        // First reconcile — no prior status.image → must resolve.
        let now = jiff::Timestamp::now();
        assert!(should_resolve_image(
            None,
            "ghcr.io/acme/web:1.0",
            now,
            MIN_IMAGE_RESOLVE_INTERVAL_SECS
        ));
    }

    #[test]
    fn should_resolve_image_when_tag_changed() {
        // The spec tag moved (1.0 → 2.0) since the last resolution —
        // the cached digest is for the old tag, so we MUST re-resolve
        // even if the interval has not elapsed.
        let now = jiff::Timestamp::now();
        let prior = status_image(
            Some("ghcr.io/acme/web:1.0"),
            Some("ghcr.io/acme/web@sha256:aaa"),
            Some(&now.to_string()),
        );
        assert!(should_resolve_image(
            Some(&prior),
            "ghcr.io/acme/web:2.0",
            now,
            MIN_IMAGE_RESOLVE_INTERVAL_SECS
        ));
    }

    #[test]
    fn should_resolve_image_when_resolved_at_is_stale() {
        // Same tag, already resolved, but the last resolution is older
        // than the throttle interval → re-resolve (a moved tag would be
        // missed otherwise).
        let now = jiff::Timestamp::now();
        let stale = (now - jiff::SignedDuration::from_secs(MIN_IMAGE_RESOLVE_INTERVAL_SECS + 5))
            .to_string();
        let prior = status_image(
            Some("ghcr.io/acme/web:1.0"),
            Some("ghcr.io/acme/web@sha256:aaa"),
            Some(&stale),
        );
        assert!(should_resolve_image(
            Some(&prior),
            "ghcr.io/acme/web:1.0",
            now,
            MIN_IMAGE_RESOLVE_INTERVAL_SECS
        ));
    }

    #[test]
    fn should_skip_resolution_when_recent_same_tag_resolved() {
        // The hot-path guard: same tag, already resolved, within the
        // throttle window → SKIP the registry HEAD (reuse the cached
        // digest). This is what stops a HEAD on every 60s requeue /
        // every child-watch event.
        let now = jiff::Timestamp::now();
        let recent = (now - jiff::SignedDuration::from_secs(5)).to_string();
        let prior = status_image(
            Some("ghcr.io/acme/web:1.0"),
            Some("ghcr.io/acme/web@sha256:aaa"),
            Some(&recent),
        );
        assert!(!should_resolve_image(
            Some(&prior),
            "ghcr.io/acme/web:1.0",
            now,
            MIN_IMAGE_RESOLVE_INTERVAL_SECS
        ));
    }

    #[test]
    fn should_resolve_image_when_prior_never_resolved() {
        // Prior status recorded the attempted tag but resolution failed
        // (resolved=None, resolvedAt=None — Fix 1 (B)). The next
        // reconcile must retry, not skip.
        let now = jiff::Timestamp::now();
        let prior = status_image(Some("ghcr.io/acme/web:1.0"), None, None);
        assert!(should_resolve_image(
            Some(&prior),
            "ghcr.io/acme/web:1.0",
            now,
            MIN_IMAGE_RESOLVE_INTERVAL_SECS
        ));
    }

    #[test]
    fn should_resolve_image_when_resolved_at_unparseable() {
        // Defensive: a corrupt/non-RFC3339 resolvedAt can't be aged →
        // treat as stale and re-resolve.
        let now = jiff::Timestamp::now();
        let prior = status_image(
            Some("ghcr.io/acme/web:1.0"),
            Some("ghcr.io/acme/web@sha256:aaa"),
            Some("not-a-timestamp"),
        );
        assert!(should_resolve_image(
            Some(&prior),
            "ghcr.io/acme/web:1.0",
            now,
            MIN_IMAGE_RESOLVE_INTERVAL_SECS
        ));
    }

    // ---- 2.10 (ADR 0045): resolve_needs_targets + CNP composition ----

    #[test]
    fn resolve_needs_targets_uses_static_defaults_and_skips_disk() {
        // pg + redis resolve to their static catalog defaults; disk (and
        // any unknown type) has no network target → no entry. No override
        // map, so the namespaces are the provisioner defaults.
        let types = vec![
            "pg".to_string(),
            "redis".to_string(),
            "disk".to_string(),
            "clickhouse".to_string(),
        ];
        let targets = resolve_needs_targets(&types, &BTreeMap::new());
        // Only pg + redis have targets.
        assert_eq!(targets.len(), 2);
        let pg = targets.get("pg").expect("pg target");
        assert_eq!(pg.namespace, "cnpg-system");
        assert_eq!(pg.port, 5432);
        let redis = targets.get("redis").expect("redis target");
        assert_eq!(redis.namespace, "dragonfly-system");
        assert_eq!(redis.port, 6379);
        // disk + unknown contribute no catalog entry.
        assert!(!targets.contains_key("disk"));
        assert!(!targets.contains_key("clickhouse"));
    }

    #[test]
    fn resolve_needs_targets_applies_namespace_override() {
        // A per-type namespace override (the namespace the provisioner reads
        // from ServiceProvider.spec.config) replaces the static default; the
        // selector + port stay the catalog defaults.
        let overrides = BTreeMap::from([("pg".to_string(), "custom-pg-ns".to_string())]);
        let targets = resolve_needs_targets(&["pg".to_string()], &overrides);
        let pg = targets.get("pg").expect("pg target");
        assert_eq!(pg.namespace, "custom-pg-ns");
        assert_eq!(pg.port, 5432);
        assert_eq!(
            pg.pod_selector.get("cnpg.io/cluster").map(String::as_str),
            Some("platform-postgres")
        );
    }

    #[test]
    fn render_for_env_with_pg_need_and_target_emits_cnp_with_pg_rule() {
        // 2.10 composition (pure, no client): an app with needs.pg + a
        // non-empty pg target → render_application_for_env yields a CNP with
        // the pg egress rule. Mirrors what the reconcile loop threads in.
        use operator_core::{Needs, OneOrMany, ServiceNeed};
        let spec = ApplicationSpec {
            base: Some(ApplicationBaseSpec {
                image: Some("ghcr.io/acme/web:1.0".into()),
                needs: Some(Needs {
                    pg: Some(OneOrMany::One(ServiceNeed::default())),
                    ..Default::default()
                }),
                ..Default::default()
            }),
            environments: None,
            environment: None,
        };
        let mut app = Application::new("web", spec);
        app.metadata.namespace = Some("demo".into());
        app.metadata.uid = Some("uid-1".into());

        let targets = resolve_needs_targets(&["pg".to_string()], &BTreeMap::new());
        assert!(!targets.is_empty(), "pg yields a non-empty target catalog");

        let rendered = render_application_for_env(
            &app,
            None,
            None,
            None,
            None,
            EgressProfile::Internet,
            Some(&targets),
            None, // autoscale: threaded in by 2.16e controller task
        )
        .expect("valid effective spec renders");
        let cnp = rendered
            .network_policy
            .as_ref()
            .expect("CNP rendered when needs_targets is threaded");
        assert_eq!(cnp["kind"], json!("CiliumNetworkPolicy"));
        assert_eq!(cnp["apiVersion"], json!("cilium.io/v2"));
        assert_eq!(cnp["metadata"]["name"], json!("web-egress"));
        let rules = cnp["spec"]["egress"].as_array().expect("egress rules");
        // DNS + same-ns + world (internet baseline) + pg = 4.
        assert_eq!(rules.len(), 4);
        // The pg rule targets cnpg-system on 5432.
        let pg_rule = rules
            .iter()
            .find(|r| {
                r["toEndpoints"][0]["matchLabels"]["io.kubernetes.pod.namespace"] == "cnpg-system"
            })
            .expect("pg egress rule present");
        assert_eq!(pg_rule["toPorts"][0]["ports"][0]["port"], "5432");
    }

    #[test]
    fn apply_network_policy_sets_namespace_and_owner_reference() {
        // The apply helper's pure body-mutation half: it must stamp
        // metadata.namespace + metadata.ownerReferences (the cascading-delete
        // ownerRef) onto the rendered CNP before SSA. We exercise the body
        // mutation directly (the network call needs a cluster) by replicating
        // the two assignments the helper makes.
        let owner = owner_reference(&{
            let mut app = Application::new("web", ApplicationSpec::default());
            app.metadata.uid = Some("uid-1".into());
            app
        });
        let mut body = json!({
            "apiVersion": "cilium.io/v2",
            "kind": "CiliumNetworkPolicy",
            "metadata": { "name": "web-egress" },
            "spec": { "egress": [] }
        });
        body["metadata"]["namespace"] = json!("demo");
        body["metadata"]["ownerReferences"] = json!([owner]);

        assert_eq!(body["metadata"]["namespace"], json!("demo"));
        let or = &body["metadata"]["ownerReferences"][0];
        assert_eq!(or["apiVersion"], json!("apprafter.io/v1alpha1"));
        assert_eq!(or["kind"], json!("Application"));
        assert_eq!(or["name"], json!("web"));
        assert_eq!(or["uid"], json!("uid-1"));
        assert_eq!(or["controller"], json!(true));
        assert_eq!(or["blockOwnerDeletion"], json!(true));
    }

    // ---- 2.12e: env secret-ref existence check (pure helper) ----

    use operator_core::{EnvRef, EnvValue};

    #[test]
    fn flags_missing_env_secret_refs() {
        // A secret ref whose Secret+key does not exist → flagged.
        // Literal + Claim refs are never checked here.
        let mut env = std::collections::BTreeMap::new();
        env.insert(
            "K".to_string(),
            EnvValue::Ref(EnvRef::Secret("stripe/api-key".into())),
        );
        env.insert("LOG".to_string(), EnvValue::Literal("info".into()));
        // Claim refs are NOT checked (gated by the AwaitingResourceClaim path):
        env.insert(
            "DB".to_string(),
            EnvValue::Ref(EnvRef::Claim("pg.url".into())),
        );

        // Nothing exists → one missing message (only the secret ref is checked).
        let missing = unresolved_env_secret_refs(&env, &|_n, _k| false);
        assert_eq!(missing.len(), 1, "expected 1 missing, got: {:?}", missing);
        assert!(
            missing[0].contains("K"),
            "message should name the env var: {}",
            missing[0]
        );
        assert!(
            missing[0].contains("stripe/api-key"),
            "message should include the ref path: {}",
            missing[0]
        );

        // Secret exists with the right key → empty (no missing).
        let ok = unresolved_env_secret_refs(&env, &|n, k| n == "stripe" && k == "api-key");
        assert!(
            ok.is_empty(),
            "all resolved — expected empty, got: {:?}",
            ok
        );
    }

    #[test]
    fn multiple_secret_refs_all_missing() {
        // Two secret refs, neither exists → two messages in BTreeMap order.
        let mut env = std::collections::BTreeMap::new();
        env.insert(
            "A_KEY".to_string(),
            EnvValue::Ref(EnvRef::Secret("sa/key-a".into())),
        );
        env.insert(
            "B_KEY".to_string(),
            EnvValue::Ref(EnvRef::Secret("sb/key-b".into())),
        );
        let missing = unresolved_env_secret_refs(&env, &|_n, _k| false);
        assert_eq!(missing.len(), 2);
        // BTreeMap order: A_KEY before B_KEY.
        assert!(
            missing[0].contains("A_KEY"),
            "first should be A_KEY: {:?}",
            missing
        );
        assert!(
            missing[1].contains("B_KEY"),
            "second should be B_KEY: {:?}",
            missing
        );
    }

    #[test]
    fn partial_secret_refs_one_missing() {
        // Three secret refs, only the middle one missing.
        let mut env = std::collections::BTreeMap::new();
        env.insert(
            "A_KEY".to_string(),
            EnvValue::Ref(EnvRef::Secret("sa/key-a".into())),
        );
        env.insert(
            "B_KEY".to_string(),
            EnvValue::Ref(EnvRef::Secret("sb/key-b".into())),
        );
        env.insert(
            "C_KEY".to_string(),
            EnvValue::Ref(EnvRef::Secret("sc/key-c".into())),
        );
        // Only B_KEY is missing.
        let missing = unresolved_env_secret_refs(&env, &|n, _k| n != "sb");
        assert_eq!(missing.len(), 1);
        assert!(
            missing[0].contains("B_KEY"),
            "only B_KEY missing: {:?}",
            missing
        );
    }

    #[test]
    fn no_secret_refs_returns_empty() {
        // Env with only literals + claim refs → no secret check, always empty.
        let mut env = std::collections::BTreeMap::new();
        env.insert("LOG".to_string(), EnvValue::Literal("debug".into()));
        env.insert(
            "DB".to_string(),
            EnvValue::Ref(EnvRef::Claim("pg.url".into())),
        );
        let missing = unresolved_env_secret_refs(&env, &|_n, _k| false);
        assert!(missing.is_empty());
    }

    #[test]
    fn empty_env_returns_empty() {
        let env = std::collections::BTreeMap::new();
        let missing = unresolved_env_secret_refs(&env, &|_n, _k| false);
        assert!(missing.is_empty());
    }

    #[test]
    fn build_env_secret_missing_status_sets_phase_and_ready_false() {
        // Status builder contract: phase = EnvSecretMissing, Ready=False,
        // reason = EnvSecretMissing, message contains the diagnostics,
        // observedGeneration + endpointURL preserved.
        let mut app = Application::new("web", ApplicationSpec::default());
        app.metadata.generation = Some(5);
        app.status = Some(ApplicationStatus {
            env_config: None,
            phase: Some("Ready".into()),
            observed_generation: Some(4),
            conditions: None,
            endpoint_url: Some("http://web.demo.svc.cluster.local:80".into()),
            image: None,
            environment: None,
            last_applied_spec: None,
            recommended_resources: None,
            recent_problems: Vec::new(),
            pending_migration: None,
        });
        let messages = vec![
            "env STRIPE_KEY → secret \"stripe/api-key\": Secret \"stripe\" not found or missing key \"api-key\"".to_string(),
        ];
        let status = build_env_secret_missing_status(&app, &messages);

        assert_eq!(status.phase.as_deref(), Some(PHASE_ENV_SECRET_MISSING));
        assert_eq!(status.observed_generation, Some(5));
        assert_eq!(
            status.endpoint_url.as_deref(),
            Some("http://web.demo.svc.cluster.local:80")
        );

        let conds = status.conditions.as_ref().expect("conditions present");
        assert_eq!(conds.len(), 1, "exactly one condition");
        let ready = &conds[0];
        assert_eq!(ready.type_, "Ready");
        assert_eq!(ready.status, "False");
        assert_eq!(ready.reason, "EnvSecretMissing");
        assert!(
            ready.message.contains("STRIPE_KEY"),
            "message should carry the var name: {}",
            ready.message
        );
    }

    #[test]
    fn build_env_secret_missing_status_preserves_endpoint_when_status_absent() {
        // First reconcile: app.status is None → endpoint stays None.
        let app = Application::new("web", ApplicationSpec::default());
        let status = build_env_secret_missing_status(
            &app,
            &["env K → secret \"s/k\": Secret \"s\" not found or missing key \"k\"".to_string()],
        );
        assert!(status.endpoint_url.is_none());
        assert_eq!(status.phase.as_deref(), Some(PHASE_ENV_SECRET_MISSING));
    }

    #[test]
    fn build_env_secret_missing_status_preserves_transition_time() {
        // lastTransitionTime must NOT change when Ready=False was already
        // set for the same reason (k8s hot-reconcile-prevention convention).
        let fixed_time = "2026-06-10T12:00:00+00:00".to_string();
        let mut app = Application::new("web", ApplicationSpec::default());
        app.status = Some(ApplicationStatus {
            env_config: None,
            phase: Some(PHASE_ENV_SECRET_MISSING.into()),
            observed_generation: None,
            conditions: Some(vec![ApplicationCondition {
                type_: "Ready".into(),
                status: "False".into(),
                last_transition_time: fixed_time.clone(),
                reason: "EnvSecretMissing".into(),
                message: "prior".into(),
                observed_generation: None,
            }]),
            endpoint_url: None,
            image: None,
            environment: None,
            last_applied_spec: None,
            recommended_resources: None,
            recent_problems: Vec::new(),
            pending_migration: None,
        });
        let status = build_env_secret_missing_status(
            &app,
            &["env K → secret \"s/k\": Secret \"s\" not found or missing key \"k\"".to_string()],
        );
        let ready = status
            .conditions
            .as_ref()
            .unwrap()
            .iter()
            .find(|c| c.type_ == "Ready")
            .expect("Ready condition");
        assert_eq!(
            ready.last_transition_time, fixed_time,
            "lastTransitionTime must be preserved when Ready=False is unchanged"
        );
    }

    // ---- 1.83b: PublicRouteReady pure helpers ----

    #[test]
    fn hostname_covered_by_zone_apex_and_single_label_wildcard() {
        assert!(hostname_covered_by_zone("demo.dev", "demo.dev"));
        assert!(hostname_covered_by_zone("app.demo.dev", "demo.dev"));
        assert!(!hostname_covered_by_zone("a.b.demo.dev", "demo.dev"));
        assert!(!hostname_covered_by_zone("app.other.dev", "demo.dev"));
        assert!(!hostname_covered_by_zone(".demo.dev", "demo.dev"));
    }

    #[test]
    fn evaluate_public_route_no_matching_zone_is_false() {
        let (status, reason, msg) =
            evaluate_public_route(&["app.unknown.dev".into()], &["demo.dev".into()], None);
        assert_eq!(status, "False");
        assert_eq!(reason, "NoMatchingZone");
        assert!(msg.contains("app.unknown.dev"));
    }

    #[test]
    fn evaluate_public_route_covered_but_no_status_is_pending() {
        let (status, reason, _) =
            evaluate_public_route(&["app.demo.dev".into()], &["demo.dev".into()], None);
        assert_eq!(status, "False");
        assert_eq!(reason, "Pending");
    }

    #[test]
    fn evaluate_public_route_covered_and_accepted_is_true() {
        let route_status = serde_json::json!({
            "parents": [{
                "conditions": [
                    { "type": "Accepted", "status": "True" },
                    { "type": "ResolvedRefs", "status": "True" }
                ]
            }]
        });
        let (status, reason, _) = evaluate_public_route(
            &["app.demo.dev".into()],
            &["demo.dev".into()],
            Some(&route_status),
        );
        assert_eq!(status, "True");
        assert_eq!(reason, "Accepted");
    }

    #[test]
    fn allowed_domains_from_values_reads_gateway_allowed_domains() {
        use operator_core::PlatformStackValues;
        let values: PlatformStackValues = serde_json::from_value(serde_json::json!({
            "tier": 1,
            "gateway": { "allowedDomains": [
                { "domain": "demo.dev", "importedCertRef": "demo-cert" },
                { "domain": "demo2.dev", "importedCertRef": "demo2-cert" }
            ]}
        }))
        .unwrap();
        assert_eq!(
            allowed_domains_from_values(&values),
            vec!["demo.dev".to_string(), "demo2.dev".to_string()]
        );
        let bare: PlatformStackValues =
            serde_json::from_value(serde_json::json!({ "tier": 1 })).unwrap();
        assert!(allowed_domains_from_values(&bare).is_empty());
    }

    // 2.16b Task 9 (R1-H1): app-scope MigrationPlans land in the APP
    // namespace, so the blocking-plan finder must search there — NOT
    // the platform `apprafter-system` namespace.
    #[test]
    fn blocking_plan_searched_in_app_namespace() {
        assert_eq!(blocking_plan_namespace("team-a"), "team-a"); // NOT "apprafter-system"
    }

    // Helper: an app-scope plan carrying a specific (type, field)
    // trigger and phase — the `app_plan` helper above hard-codes the
    // trigger to `t`/`f`, so build one directly here. (The pure
    // state-machine tests moved to `operator-core::migration_state` in
    // 2.16b-sc; this fixture stays for the delete-set / re-gate-Event
    // tests below.)
    fn plan_with_trigger(trigger_type: &str, field: &str, phase: Option<&str>) -> MigrationPlan {
        let spec = MigrationPlanSpec {
            scope: MigrationPlanScope {
                type_: "application".into(),
                application: Some(MigrationApplicationScope {
                    ref_: MigrationApplicationRef {
                        name: "parser".into(),
                        namespace: "demo".into(),
                    },
                    environment: "prod".into(),
                }),
                platform: None,
                sourcecredential: None,
            },
            trigger: MigrationTrigger {
                type_: trigger_type.into(),
                field: field.into(),
                from: None,
                to: None,
                approved_spec_hash: None,
            },
            risks: None,
            changes: None,
            plan: None,
            approvers: None,
            previous_spec_snapshot: None,
        };
        let mut plan = MigrationPlan::new("parser-pg", spec);
        if let Some(p) = phase {
            plan.status = Some(MigrationPlanStatus {
                phase: Some(p.into()),
                ..MigrationPlanStatus::default()
            });
        }
        plan
    }

    // ---- 2.16b S-4: app approval is NON-transferable across a spec change ----

    // Build a `completed` app-scope plan whose trigger carries a specific
    // `(type, field, from, to)` and stamped `approvedSpecHash`. Lets a test
    // build a plan whose trigger TUPLE matches the current change but whose
    // stamped CONTENT hash differs (the S-4 attack: approve a benign
    // `from->to`, then swap the payload before consume).
    fn completed_plan_with_hash(
        change: &DestructiveChange,
        approved_spec_hash: Option<String>,
    ) -> MigrationPlan {
        let spec = MigrationPlanSpec {
            scope: MigrationPlanScope {
                type_: "application".into(),
                application: Some(MigrationApplicationScope {
                    ref_: MigrationApplicationRef {
                        name: "parser".into(),
                        namespace: "demo".into(),
                    },
                    environment: "prod".into(),
                }),
                platform: None,
                sourcecredential: None,
            },
            trigger: MigrationTrigger {
                type_: change.trigger_type.clone(),
                field: change.field.clone(),
                from: change.from.clone(),
                to: change.to.clone(),
                approved_spec_hash,
            },
            risks: None,
            changes: None,
            plan: None,
            approvers: None,
            previous_spec_snapshot: None,
        };
        let mut plan = MigrationPlan::new("parser-pg", spec);
        plan.status = Some(MigrationPlanStatus {
            phase: Some("completed".into()),
            ..MigrationPlanStatus::default()
        });
        plan
    }

    // The pure state-machine consume / re-gate tests over
    // `completed_plan_with_hash` (content-hash match, S-4 non-transfer,
    // hash-mismatch re-gate, drop/add-along) moved to
    // `operator-core::migration_state` in 2.16b-sc. This fixture stays for
    // the app-scope re-gate-Event + `is_hash_regate` tests below.

    // ---- 2.16b-sec N-3: user-facing re-gate Event + reason classifier ----

    // The reason classifier: a completed plan with NO / empty stamped hash →
    // HashMissing; a present-but-different hash → HashMismatch. (Same fixtures
    // as the F-4 completed-plan tests: `completed_plan_with_hash`.)
    #[test]
    fn regate_reason_classifies_missing_vs_mismatch() {
        let current = DestructiveChange {
            trigger_type: "scale-to-zero".into(),
            field: "replicas".into(),
            from: Some(serde_json::json!("1")),
            to: Some(serde_json::json!("0")),
            classification: "requires-restart".into(),
        };
        // No stamped hash → HashMissing.
        let hashless = completed_plan_with_hash(&current, None);
        assert_eq!(regate_reason(&hashless), RegateReason::HashMissing);
        // Empty stamped hash → HashMissing (an empty string is "no hash").
        let empty = completed_plan_with_hash(&current, Some(String::new()));
        assert_eq!(regate_reason(&empty), RegateReason::HashMissing);
        // A present hash (for a DIFFERENT change) → HashMismatch.
        let approved = DestructiveChange {
            from: Some(serde_json::json!("2")),
            ..current.clone()
        };
        let approved_hash = operator_core::migration::change_hash(std::slice::from_ref(&approved));
        let mismatched = completed_plan_with_hash(&approved, Some(approved_hash));
        assert_eq!(regate_reason(&mismatched), RegateReason::HashMismatch);
    }

    // `is_hash_regate` is the gate that keeps the Event scoped to an APPROVAL
    // re-gate: a completed, trigger-matching plan qualifies (its Relic bucket
    // can ONLY be a hash failure), but a rejected / different-tuple / live
    // plan does NOT (the user never approved anything to be re-asked).
    #[test]
    fn is_hash_regate_only_for_completed_trigger_match() {
        let current = DestructiveChange {
            trigger_type: "scale-to-zero".into(),
            field: "replicas".into(),
            from: Some(serde_json::json!("1")),
            to: Some(serde_json::json!("0")),
            classification: "requires-restart".into(),
        };
        // completed + same tuple → yes.
        let completed = completed_plan_with_hash(&current, None);
        assert!(is_hash_regate(&completed, &current));
        // completed but a DIFFERENT trigger tuple → no (not an approval re-gate
        // of THIS change; a plain relic cleanup).
        let other = DestructiveChange {
            trigger_type: "needs-removal".into(),
            field: "needs.pg".into(),
            ..current.clone()
        };
        assert!(!is_hash_regate(&completed, &other));
        // A rejected plan (not completed) → no.
        let mut rejected = completed_plan_with_hash(&current, None);
        rejected.status = Some(MigrationPlanStatus {
            phase: Some("rejected".into()),
            ..MigrationPlanStatus::default()
        });
        assert!(!is_hash_regate(&rejected, &current));
    }

    // The pure Event builder: a HashMismatch re-gate yields a Warning Event
    // whose reason is the distinguishable token and whose note names the
    // ACTION (re-approve), not internal hash state.
    #[test]
    fn build_regate_event_names_the_action() {
        let ev = build_regate_event(RegateReason::HashMismatch, "parser-prod-migration-42");
        assert_eq!(ev.type_, EventType::Warning);
        assert_eq!(ev.reason, "HashMismatch");
        let note = ev.note.expect("re-gate Event carries a note");
        // Names the action a user must take …
        assert!(note.contains("re-approve"), "{note}");
        assert!(note.contains("modified after it was approved"), "{note}");
        // … and references the superseded plan for context.
        assert!(note.contains("parser-prod-migration-42"), "{note}");
        assert_eq!(ev.action, "Reconcile");

        // The HashMissing variant carries its own distinguishable reason +
        // action ("approve the new MigrationPlan").
        let missing = build_regate_event(RegateReason::HashMissing, "parser-prod-migration-9");
        assert_eq!(missing.type_, EventType::Warning);
        assert_eq!(missing.reason, "HashMissing");
        let mnote = missing.note.expect("re-gate Event carries a note");
        assert!(mnote.contains("no approval hash"), "{mnote}");
        assert!(mnote.contains("approve the new MigrationPlan"), "{mnote}");
    }

    // The full-candidate-set consume tests (drop / add-along S-4 laundering)
    // + the `plan_state_no_change` bucketer test moved to
    // `operator-core::migration_state` in 2.16b-sc.

    // ---- 2.16b Task 11: reconcile-wiring pure seams ----

    // `with_stamped_baseline` — sets `last_applied_spec` to the passed spec
    // and preserves every other status field it was handed (mirrors how the
    // happy-path stamp folds into the render's own status write).
    #[test]
    fn with_stamped_baseline_sets_field_and_preserves_rest() {
        let base = ApplicationStatus {
            env_config: None,
            phase: Some("Ready".into()),
            observed_generation: Some(9),
            conditions: Some(vec![ready_condition("True", "Ok", "ok", &[])]),
            endpoint_url: Some("http://web.demo.svc.cluster.local:80".into()),
            image: Some(StatusImage {
                tag: Some("app:v1".into()),
                resolved: Some("app@sha256:abc".into()),
                resolved_at: Some("2026-07-01T00:00:00Z".into()),
                previous: None,
                pinned: None,
            }),
            environment: Some("prod".into()),
            last_applied_spec: None,
            recommended_resources: None,
            recent_problems: Vec::new(),
            pending_migration: None,
        };
        let spec = ApplicationSpec {
            base: Some(ApplicationBaseSpec {
                image: Some("app:v1".into()),
                ..Default::default()
            }),
            environment: Some("prod".into()),
            ..Default::default()
        };
        let stamped = with_stamped_baseline(base.clone(), &spec);
        // The one new field is set to the RAW spec.
        assert_eq!(stamped.last_applied_spec.as_ref(), Some(&spec));
        assert_eq!(
            stamped
                .last_applied_spec
                .as_ref()
                .unwrap()
                .base
                .as_ref()
                .unwrap()
                .image
                .as_deref(),
            Some("app:v1")
        );
        // Every other field is carried through untouched.
        assert_eq!(stamped.phase, base.phase);
        assert_eq!(stamped.observed_generation, base.observed_generation);
        assert_eq!(stamped.conditions, base.conditions);
        assert_eq!(stamped.endpoint_url, base.endpoint_url);
        assert_eq!(stamped.image, base.image);
        assert_eq!(stamped.environment, base.environment);
    }

    // `plans_to_delete` — the pure filter behind `delete_all_key_plans_except`.
    // Keeps `keep`, drops every OTHER key-matching plan, ignores plans of a
    // different app / env / scope.
    #[test]
    fn plans_to_delete_keeps_keep_and_scopes_by_app_env() {
        // Two plans for (parser, prod): one is the keep, one is stale.
        let keep = {
            let mut p = plan_with_trigger("a", "f", Some("pending-approval"));
            p.metadata.name = Some("parser-prod-migration-2".into());
            p
        };
        let stale = {
            let mut p = plan_with_trigger("b", "g", Some("completed"));
            p.metadata.name = Some("parser-prod-migration-1".into());
            p
        };
        // A plan for the SAME app but a DIFFERENT env — must be ignored.
        let other_env = {
            let mut p = plan_with_trigger("a", "f", Some("pending-approval"));
            p.spec.scope.application.as_mut().unwrap().environment = "dev".into();
            p.metadata.name = Some("parser-dev-migration-1".into());
            p
        };
        // A plan for a DIFFERENT app — must be ignored.
        let other_app = {
            let mut p = plan_with_trigger("a", "f", Some("pending-approval"));
            p.spec.scope.application.as_mut().unwrap().ref_.name = "other".into();
            p.metadata.name = Some("other-prod-migration-1".into());
            p
        };
        // A platform-scope plan — must be ignored (wrong scope).
        let platform = platform_plan("platform-bump");

        let plans = vec![keep.clone(), stale.clone(), other_env, other_app, platform];
        let to_delete = plans_to_delete(&plans, "parser", "prod", Some("parser-prod-migration-2"));
        // Only the stale (parser, prod) plan that is NOT the keep is deleted.
        assert_eq!(to_delete, vec!["parser-prod-migration-1".to_string()]);

        // keep = None → both (parser, prod) plans are deleted; scope filter
        // still excludes the other-app / other-env / platform plans.
        let all = plans_to_delete(&plans, "parser", "prod", None);
        assert_eq!(
            all,
            vec![
                "parser-prod-migration-2".to_string(),
                "parser-prod-migration-1".to_string(),
            ]
        );
    }

    // `effective_baseline` — reconstructs an Application from the stamped
    // spec and unifies it under the baseline's OWN environment (H4/R2-M2).
    // The prod override must win over base when the baseline pins env=prod.
    #[test]
    fn effective_baseline_unifies_under_baseline_own_env() {
        let baseline = ApplicationSpec {
            base: Some(ApplicationBaseSpec {
                image: Some("app:base".into()),
                replicas: Some(1),
                ..Default::default()
            }),
            environments: Some(
                [(
                    "prod".to_string(),
                    operator_core::ApplicationEnvOverride {
                        replicas: Some(5),
                        ..Default::default()
                    },
                )]
                .into_iter()
                .collect(),
            ),
            environment: Some("prod".into()),
        };
        let eff = effective_baseline(&baseline);
        // base.image survives; prod override replaces replicas.
        assert_eq!(eff.image.as_deref(), Some("app:base"));
        assert_eq!(eff.replicas, Some(5));

        // With NO environment pinned, the base (replicas=1) is the effective.
        let base_only = ApplicationSpec {
            base: baseline.base.clone(),
            environments: baseline.environments.clone(),
            environment: None,
        };
        assert_eq!(effective_baseline(&base_only).replicas, Some(1));
    }

    // 2.16c (R4-M6): an Application whose effective spec (base ⊕ pinned env) is
    // invalid — here `base` has NO `expose` and `environments.prod.expose`
    // sets `network` but NO `port` (nothing to inherit) — must reconcile to
    // `Ready=False` reason `InvalidEffectiveSpec` and apply NOTHING: no
    // detection, no MigrationPlan, no rendered children. This is a
    // decision-unit test (the crate has no fake-apiserver reconcile harness):
    // it pins the pure `effective_spec` `Err` the reconcile keys on AND the
    // status the invalid-spec branch stamps.
    #[test]
    fn invalid_effective_spec_yields_ready_false_and_applies_nothing() {
        use operator_core::{ApplicationEnvOverride, ExposeOverride};

        let app = Application::new(
            "web",
            ApplicationSpec {
                // No base.expose — nothing for the env override to inherit a
                // port from.
                base: Some(ApplicationBaseSpec {
                    image: Some("app:1".into()),
                    ..Default::default()
                }),
                environments: Some(
                    [(
                        "prod".to_string(),
                        ApplicationEnvOverride {
                            expose: Some(ExposeOverride {
                                port: None,
                                network: Some("internal".into()),
                                hostname: None,
                                tls: None,
                            }),
                            ..Default::default()
                        },
                    )]
                    .into_iter()
                    .collect(),
                ),
                environment: Some("prod".into()),
            },
        );

        // (a) The pure unifier the reconcile calls at ~:244 rejects it.
        let err = effective_spec(&app, Some("prod"))
            .expect_err("env-only expose with no port and no base.expose must be Err");
        assert_eq!(
            err,
            operator_rendering::EffectiveSpecError::ExposeMissingPort
        );

        // (b) The reconcile maps that Err to the invalid-effective-spec status:
        // phase = InvalidEffectiveSpec, a single Ready=False/InvalidEffectiveSpec
        // condition whose message carries the renderer diagnostic. No
        // MigrationPlan / child object is implied — this status is the ONLY
        // side effect the branch produces before its early return.
        let status = build_invalid_effective_spec_status(&app, &err.to_string());
        assert_eq!(
            status.phase.as_deref(),
            Some(operator_core::PHASE_INVALID_EFFECTIVE_SPEC)
        );
        // The invalid spec renders no children, so no NEW baseline is stamped;
        // this fixture has no prior `status.lastAppliedSpec`, so the carried-
        // forward baseline is None (a real prior baseline would survive under
        // SSA — see `existing_baseline`).
        assert!(status.last_applied_spec.is_none());
        let conds = status.conditions.as_ref().expect("conditions present");
        assert_eq!(conds.len(), 1, "exactly one condition");
        let ready = &conds[0];
        assert_eq!(ready.type_, "Ready");
        assert_eq!(ready.status, "False");
        assert_eq!(ready.reason, "InvalidEffectiveSpec");
        assert!(
            ready.message.contains("port"),
            "message should carry the renderer diagnostic: {}",
            ready.message
        );
    }

    // `plan_name` — stable, DNS-1123-safe `<app>-<env>-migration-<secs>`;
    // empty env collapses to `<app>-migration-<secs>`.
    #[test]
    fn plan_name_is_dns_safe_and_env_aware() {
        let now = str::parse::<jiff::Timestamp>("2026-07-17T00:00:00Z").unwrap();
        let secs = now.as_second();
        assert_eq!(
            plan_name("web", "prod", now),
            format!("web-prod-migration-{secs}")
        );
        // Empty env → no double dash, collapses cleanly.
        assert_eq!(plan_name("web", "", now), format!("web-migration-{secs}"));
        // Uppercase / underscores fold to a DNS-1123 name.
        let folded = plan_name("Web_App", "Prod", now);
        assert!(folded
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-'));
        assert!(folded.starts_with("web-app-prod-migration-"));
    }

    // `app_uid_or` — returns the uid when present, a clear MissingUid error
    // otherwise (never emits an owner-less plan).
    #[test]
    fn app_uid_or_returns_uid_or_errors() {
        let mut app = Application::new("web", ApplicationSpec::default());
        app.metadata.uid = Some("uid-abc".into());
        assert_eq!(app_uid_or(&app).unwrap(), "uid-abc");

        let no_uid = Application::new("web", ApplicationSpec::default());
        let err = app_uid_or(&no_uid).unwrap_err();
        assert!(matches!(err, ReconcileError::MissingUid(name) if name == "web"));
    }

    // `build_migration_failed_status` — the BlockFailed arm status: phase
    // stays AwaitingMigrationApproval, Ready=False/MigrationFailed, a
    // MigrationFailed=True condition naming the plan; endpoint + generation
    // preserved; lastAppliedSpec omitted (the failed gate does NOT re-stamp).
    #[test]
    fn build_migration_failed_status_sets_failed_condition() {
        let mut app = Application::new("web", ApplicationSpec::default());
        app.metadata.generation = Some(8);
        app.status = Some(ApplicationStatus {
            env_config: None,
            phase: Some("Ready".into()),
            observed_generation: Some(7),
            conditions: None,
            endpoint_url: Some("http://web.demo.svc.cluster.local:80".into()),
            image: None,
            environment: None,
            last_applied_spec: Some(ApplicationSpec {
                base: Some(ApplicationBaseSpec {
                    image: Some("app:v1".into()),
                    ..Default::default()
                }),
                ..Default::default()
            }),
            recommended_resources: None,
            recent_problems: Vec::new(),
            pending_migration: None,
        });
        let status = build_migration_failed_status(&app, "web-prod-migration-3");
        assert_eq!(
            status.phase.as_deref(),
            Some(PHASE_AWAITING_MIGRATION_APPROVAL)
        );
        assert_eq!(status.observed_generation, Some(8));
        assert_eq!(
            status.endpoint_url.as_deref(),
            Some("http://web.demo.svc.cluster.local:80")
        );
        // 2.16b (walk-found): a failed gate must NOT re-stamp the baseline to
        // the NEW spec — but under SSA it MUST re-send the EXISTING baseline,
        // because omitting a field the manager owns PRUNES it (an omitted
        // `None` did NOT "survive on the wire" — it wiped the baseline and the
        // gate self-cancelled). So the prior baseline is carried forward here.
        assert_eq!(
            status
                .last_applied_spec
                .as_ref()
                .and_then(|s| s.base.as_ref())
                .and_then(|b| b.image.as_deref()),
            Some("app:v1")
        );

        let conds = status.conditions.as_ref().expect("conditions");
        let ready = conds.iter().find(|c| c.type_ == "Ready").expect("ready");
        assert_eq!(ready.status, "False");
        assert_eq!(ready.reason, "MigrationFailed");
        let failed = conds
            .iter()
            .find(|c| c.type_ == COND_MIGRATION_FAILED)
            .expect("migration failed");
        assert_eq!(failed.status, "True");
        assert!(failed.message.contains("web-prod-migration-3"));
    }

    // ---- 2.16e VPA autoscale config resolution + recommendation mapping ----

    #[test]
    fn resolve_autoscale_falls_back_to_tier_default_when_absent() {
        let ac = resolve_autoscale_config(None);
        assert_eq!(ac.mode, operator_core::AutoscaleMode::Full);
        assert_eq!(ac.min_allowed.as_ref().unwrap().0["memory"], "32Mi");
        assert_eq!(ac.max_allowed.as_ref().unwrap().0["memory"], "512Mi");
    }

    #[test]
    fn resolve_autoscale_uses_mode_keeps_default_floors() {
        let spec = operator_core::PlatformStackSpec {
            resources: Some(operator_core::ResourceGovernanceConfig {
                autoscale: Some(operator_core::AutoscaleConfig {
                    mode: operator_core::AutoscaleMode::Off,
                    min_allowed: None,
                    max_allowed: None,
                }),
            }),
            ..Default::default()
        };
        let ac = resolve_autoscale_config(Some(&spec));
        assert_eq!(ac.mode, operator_core::AutoscaleMode::Off);
        assert_eq!(ac.min_allowed.as_ref().unwrap().0["memory"], "32Mi");
    }

    #[test]
    fn map_vpa_reco_extracts_target_and_uncapped() {
        let vpa = serde_json::json!({
            "status": {
                "recommendation": {
                    "containerRecommendations": [{
                        "containerName": "*",
                        "target": { "memory": "300Mi" },
                        "uncappedTarget": { "memory": "900Mi" }
                    }]
                }
            }
        });
        let r = map_vpa_recommendation(&vpa, None).unwrap();
        assert_eq!(
            r.recommendation.as_ref().unwrap().target.as_ref().unwrap()["memory"],
            "300Mi"
        );
        assert_eq!(
            r.recommendation
                .as_ref()
                .unwrap()
                .uncapped_target
                .as_ref()
                .unwrap()["memory"],
            "900Mi"
        );
        assert!(r.not_applied.is_none());
    }

    #[test]
    fn map_vpa_reco_reports_a_block_even_with_no_recommendation_yet() {
        // A blocked resize must surface before the recommender has produced
        // a target, not only after — the block is the more urgent fact.
        let vpa = serde_json::json!({
            "status": {
                "recommendation": {
                    "containerRecommendations": []
                }
            }
        });
        assert_eq!(
            map_vpa_recommendation(&vpa, Some("recommendation not applied — x".into()))
                .unwrap()
                .not_applied
                .as_deref(),
            Some("recommendation not applied — x")
        );
    }

    // --- in-place resize support gate (2.22d / D10) ---

    #[test]
    fn the_minor_version_is_compared_as_a_number_not_a_string() {
        // The trap this test exists for: "1.9" > "1.33" as strings, so a
        // lexical comparison would report a 2018-era cluster as capable of a
        // feature that went beta in 2025 — and the failure would be silent,
        // because InPlace never evicts and so never complains.
        assert!(!in_place_resize_supported(1, 9));
        assert!(!in_place_resize_supported(1, 32));
        assert!(in_place_resize_supported(1, 33));
        assert!(in_place_resize_supported(1, 35));
        assert!(in_place_resize_supported(2, 0));
    }

    #[test]
    fn a_build_suffixed_minor_still_parses() {
        // GKE and several k3s builds report minor as "33+".
        assert_eq!(parse_apiserver_version("1", "33+"), Some((1, 33)));
        assert_eq!(parse_apiserver_version("1", " 34 "), Some((1, 34)));
        assert_eq!(parse_apiserver_version("1", "33"), Some((1, 33)));
        assert_eq!(parse_apiserver_version("", "33"), None);
        assert_eq!(parse_apiserver_version("1", "next"), None);
    }

    // --- resize_block_message() (2.22d / D10) ---

    /// A pod carrying one condition.
    fn pod_with(type_: &str, status: &str, reason: &str, message: &str) -> serde_json::Value {
        serde_json::json!({ "status": { "conditions": [
            { "type": type_, "status": status, "reason": reason, "message": message }
        ]}})
    }

    #[test]
    fn an_infeasible_resize_names_the_node_and_carries_the_kubelet_message() {
        let pods = [pod_with(
            "PodResizePending",
            "True",
            "Infeasible",
            "memory 4Gi exceeds node allocatable",
        )];
        assert_eq!(
            resize_block_message(&pods).as_deref(),
            Some(
                "recommendation not applied — the node cannot fit it: \
                 memory 4Gi exceeds node allocatable"
            )
        );
    }

    #[test]
    fn a_deferred_resize_is_not_reported_as_a_capacity_failure() {
        // The old hardcoded message said "node capacity" for every block.
        // Deferred means "not now, possibly later" — asserting the node is
        // too small is a diagnosis we have no evidence for, and it would
        // send someone to resize a node that was never the problem.
        let pods = [pod_with("PodResizePending", "True", "Deferred", "")];
        assert_eq!(
            resize_block_message(&pods).as_deref(),
            Some("recommendation not applied — waiting for room on the node")
        );
    }

    #[test]
    fn a_healthy_pod_reports_no_block() {
        let pods = [pod_with("Ready", "True", "", "")];
        assert!(resize_block_message(&pods).is_none());
        assert!(resize_block_message(&[]).is_none());
    }

    #[test]
    fn a_resolved_condition_is_not_a_block() {
        // The kubelet leaves PodResizePending in place with status False once
        // the resize lands. Reading the type without the status would report
        // every successfully resized pod as blocked forever.
        let pods = [pod_with("PodResizePending", "False", "Deferred", "")];
        assert!(resize_block_message(&pods).is_none());
    }

    #[test]
    fn a_malformed_condition_does_not_hide_a_real_block_behind_it() {
        // A `?` on the type lookup would have returned None here and the
        // genuine block on the second pod would never have been seen.
        let pods = [
            serde_json::json!({ "status": { "conditions": [{ "status": "True" }] }}),
            pod_with("PodResizePending", "True", "Infeasible", ""),
        ];
        assert_eq!(
            resize_block_message(&pods).as_deref(),
            Some("recommendation not applied — the node cannot fit it")
        );
    }

    #[test]
    fn an_actuation_error_is_reported_too() {
        let pods = [pod_with(
            "PodResizeInProgress",
            "True",
            "Error",
            "container runtime refused",
        )];
        assert_eq!(
            resize_block_message(&pods).as_deref(),
            Some("recommendation not applied — the resize failed: container runtime refused")
        );
    }
}

/// What a registry failure does to the pod template, one whole `reconcile` at
/// a time (WI-381).
///
/// The pure helpers pin each decision; what they cannot show is the thing a
/// user sees — whether the Deployment the reconcile APPLIES changes. A pod
/// template that changes is a rollout, so these drive the real `reconcile`
/// against a scripted in-process apiserver and a scripted registry, and read
/// the image out of the Deployment it actually sent. Each pass feeds the next
/// the status the previous one wrote, which is how the controller carries
/// state across reconciles (and across an operator restart).
#[cfg(test)]
mod image_reconcile_tests {
    use super::*;

    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::Mutex;

    use kube::client::Body;
    use oci_resolve::{HttpReq, HttpResp, OciResolveError, RegistryHttp};
    use operator_core::problems::{ProblemLedger, ProblemTuning};
    use operator_core::Metrics;

    const IMAGE: &str = "ghcr.io/acme/web:1.0";

    /// `ghcr.io/acme/web@sha256:<64 × c>` — what a resolve of `IMAGE` yields.
    fn at_digest(c: char) -> String {
        format!("ghcr.io/acme/web@sha256:{}", c.to_string().repeat(64))
    }

    /// A registry that answers every manifest request with one digest, or
    /// fails the way an unreachable one does.
    struct Registry {
        digest: Option<String>,
        calls: AtomicUsize,
    }

    impl Registry {
        fn serving(c: char) -> Arc<Self> {
            let digest = at_digest(c);
            let (_, hex) = digest.split_once('@').expect("a digest reference");
            Arc::new(Self {
                digest: Some(hex.to_string()),
                calls: AtomicUsize::new(0),
            })
        }

        fn down() -> Arc<Self> {
            Arc::new(Self {
                digest: None,
                calls: AtomicUsize::new(0),
            })
        }
    }

    #[async_trait::async_trait]
    impl RegistryHttp for Registry {
        async fn send(&self, _req: HttpReq<'_>) -> Result<HttpResp, OciResolveError> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            match &self.digest {
                Some(d) => Ok(HttpResp {
                    status: 200,
                    headers: [("docker-content-digest".to_string(), d.clone())]
                        .into_iter()
                        .collect(),
                    body: Vec::new(),
                }),
                None => Err(OciResolveError::Http(
                    "error sending request for url (https://ghcr.io/v2/acme/web/manifests/1.0)"
                        .to_string(),
                )),
            }
        }
    }

    #[derive(Clone, Debug)]
    struct Call {
        method: String,
        path: String,
        body: Value,
    }

    /// What one reconcile did.
    struct Pass {
        /// The container image in the Deployment it applied.
        image: String,
        /// The Deployment it applied, as the apiserver now holds it — what
        /// the next pass finds running.
        deployment: Value,
        /// The `status` it wrote.
        status: Value,
        registry_calls: usize,
    }

    impl Pass {
        fn condition(&self, type_: &str) -> Value {
            self.status["conditions"]
                .as_array()
                .and_then(|cs| cs.iter().find(|c| c["type"] == type_))
                .cloned()
                .unwrap_or_else(|| panic!("no {type_} condition in {}", self.status))
        }

        /// The Application as the next reconcile will see it: this pass's
        /// status on it, and the resolution old enough that the 60s throttle
        /// asks the registry again.
        fn next(&self, spec_image: &str, resolve: Option<&str>) -> Value {
            let mut status = self.status.clone();
            if status["image"]["resolvedAt"].is_string() {
                status["image"]["resolvedAt"] = json!(aged());
            }
            application(spec_image, resolve, Some(status), None)
        }
    }

    /// Everything about the cluster a pass runs against besides the
    /// Application itself.
    #[derive(Clone, Default)]
    struct Cluster {
        /// The Deployment a previous pass applied; `None` when there is none
        /// yet (or it was deleted).
        running: Option<Value>,
        /// The Service apply fails the way an unavailable apiserver fails
        /// it, so the reconcile fails AFTER the Deployment was applied.
        service_apply_fails: bool,
    }

    impl Cluster {
        fn running(pass_deployment: &Value) -> Self {
            Self {
                running: Some(pass_deployment.clone()),
                ..Self::default()
            }
        }
    }

    /// What one reconcile did, whether or not it succeeded.
    struct Attempt {
        succeeded: bool,
        /// The Deployment it applied, if it got that far.
        deployment: Option<Value>,
        /// The `status` it wrote, if it got that far.
        status: Option<Value>,
        registry_calls: usize,
    }

    impl Attempt {
        fn image(&self) -> Option<&str> {
            self.deployment
                .as_ref()?
                .pointer("/spec/template/spec/containers/0/image")
                .and_then(Value::as_str)
        }
    }

    /// Serve the application at `port` (it gets a Service, which the
    /// failure scenarios need).
    fn exposed(mut app: Value) -> Value {
        app["spec"]["base"]["expose"] = json!({ "port": 8080 });
        app
    }

    /// A resolution five minutes old: outside the throttle window.
    fn aged() -> String {
        (jiff::Timestamp::now() - jiff::SignedDuration::from_mins(5)).to_string()
    }

    fn application(
        image: &str,
        resolve: Option<&str>,
        status: Option<Value>,
        pin: Option<&str>,
    ) -> Value {
        let mut base = json!({ "image": image });
        if let Some(r) = resolve {
            base["imagePolicy"] = json!({ "resolve": r });
        }
        let mut app = json!({
            "apiVersion": "apprafter.io/v1alpha1",
            "kind": "Application",
            "metadata": {
                "name": "web",
                "namespace": "shop",
                "uid": "5b0e2a52-7f55-4a4b-9d1c-3c1e3c6f1a01",
                "generation": 1,
                "resourceVersion": "7",
            },
            "spec": { "base": base },
        });
        if let Some(s) = status {
            app["status"] = s;
        }
        if let Some(p) = pin {
            app["metadata"]["annotations"] = json!({ operator_core::ANN_IMAGE_PIN: p });
        }
        app
    }

    /// The apiserver for a plain application (no needs, no env, no public
    /// route) on a cluster with neither Cilium nor Gateway API nor VPA: every
    /// collection is empty, every named read is a 404 except the Deployment
    /// `cluster` runs, and every write is accepted as sent unless `cluster`
    /// fails it.
    fn answer(
        method: &str,
        path: &str,
        body: &Value,
        app: &Value,
        cluster: &Cluster,
    ) -> (u16, Value) {
        if path.ends_with("/namespaces/shop/deployments/web") && method == "GET" {
            if let Some(running) = &cluster.running {
                return (200, running.clone());
            }
        }
        if cluster.service_apply_fails && method == "PATCH" && path.contains("/services/") {
            return (
                500,
                json!({
                    "kind": "Status", "apiVersion": "v1", "status": "Failure",
                    "message": "etcdserver: request timed out",
                    "reason": "InternalError", "code": 500,
                }),
            );
        }
        let collection = match path.rsplit('/').next().unwrap_or_default() {
            "migrationplans" => Some("MigrationPlanList"),
            "resourceclaims" => Some("ResourceClaimList"),
            "sourcecredentials" => Some("SourceCredentialList"),
            _ => None,
        };
        match (method, collection) {
            ("GET", Some(kind)) => (
                200,
                json!({
                    "apiVersion": "apprafter.io/v1alpha1", "kind": kind,
                    "metadata": { "resourceVersion": "1" }, "items": [],
                }),
            ),
            ("GET" | "DELETE", None) => (
                404,
                json!({
                    "kind": "Status", "apiVersion": "v1", "status": "Failure",
                    "message": format!("{path} not found"), "reason": "NotFound", "code": 404,
                }),
            ),
            ("PATCH", _) if path.ends_with("/status") => {
                let mut stored = app.clone();
                stored["status"] = body["status"].clone();
                (200, stored)
            }
            ("PATCH", _) if path.contains("/deployments/") => {
                let mut dep = body.clone();
                if dep.get("status").is_none() || dep["status"].is_null() {
                    let replicas = dep
                        .pointer("/spec/replicas")
                        .and_then(Value::as_i64)
                        .unwrap_or(1);
                    dep["status"] = json!({
                        "replicas": replicas,
                        "updatedReplicas": replicas,
                        "readyReplicas": replicas,
                        "availableReplicas": replicas,
                    });
                }
                (200, dep)
            }
            _ => (200, body.clone()),
        }
    }

    /// One reconcile against `cluster`, successful or not.
    async fn attempt(app: Value, registry: Arc<Registry>, cluster: Cluster) -> Attempt {
        let log = Arc::new(Mutex::new(Vec::<Call>::new()));
        let sink = log.clone();
        let stored = app.clone();
        let service = tower::service_fn(move |req: http::Request<Body>| {
            let sink = sink.clone();
            let stored = stored.clone();
            let cluster = cluster.clone();
            async move {
                let method = req.method().to_string();
                let path = req.uri().path().to_string();
                let bytes = req.into_body().collect_bytes().await.expect("request body");
                let body: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
                let (code, payload) = answer(&method, &path, &body, &stored, &cluster);
                sink.lock().expect("log").push(Call { method, path, body });
                Ok::<_, std::convert::Infallible>(
                    http::Response::builder()
                        .status(code)
                        .header("content-type", "application/json")
                        .body(Body::from(serde_json::to_vec(&payload).expect("json")))
                        .expect("response"),
                )
            }
        });
        let ctx = Arc::new(Context {
            client: Client::new(service, "shop"),
            metrics: Arc::new(Metrics::new()),
            oci_http: registry.clone(),
            cilium_available: false,
            gateway_api_available: false,
            vpa_available: Arc::new(AtomicBool::new(false)),
            in_place_resize_supported: true,
            problems: Arc::new(ProblemLedger::new()),
            problem_tuning: ProblemTuning::default(),
        });
        let app: Application = serde_json::from_value(app).expect("a valid Application");
        let succeeded = reconcile(Arc::new(app), ctx).await.is_ok();

        let calls = log.lock().expect("log").clone();
        let deployment = calls
            .iter()
            .find(|c| c.method == "PATCH" && c.path.contains("/deployments/"))
            .map(|c| c.body.clone());
        let status = calls
            .iter()
            .rev()
            .find(|c| c.method == "PATCH" && c.path.ends_with("/applications/web/status"))
            .map(|c| c.body["status"].clone());
        Attempt {
            succeeded,
            deployment,
            status,
            registry_calls: registry.calls.load(Ordering::SeqCst),
        }
    }

    /// One reconcile against `cluster` that must succeed, apply a
    /// Deployment and write a status.
    async fn reconcile_in(app: Value, registry: Arc<Registry>, cluster: Cluster) -> Pass {
        let done = attempt(app, registry, cluster).await;
        assert!(
            done.succeeded,
            "a registry failure must never fail the reconcile"
        );
        let deployment = done.deployment.expect("no Deployment was applied");
        let image = deployment
            .pointer("/spec/template/spec/containers/0/image")
            .and_then(Value::as_str)
            .expect("the applied Deployment names an image")
            .to_string();
        Pass {
            image,
            deployment,
            status: done.status.expect("no status was written"),
            registry_calls: done.registry_calls,
        }
    }

    /// The first reconcile: no Deployment exists yet.
    async fn reconcile_once(app: Value, registry: Arc<Registry>) -> Pass {
        reconcile_in(app, registry, Cluster::default()).await
    }

    /// A reconcile of a cluster running what `before` applied.
    async fn reconcile_after(before: &Pass, app: Value, registry: Arc<Registry>) -> Pass {
        reconcile_in(app, registry, Cluster::running(&before.deployment)).await
    }

    /// THE regression. A digest is resolved and rendered; the registry is
    /// then unreachable for one reconcile; then it answers again with the
    /// same digest. The pod template must be the same in all three passes —
    /// a different image string is a new ReplicaSet, and the old code
    /// rendered `:1.0` in the middle pass and the digest again after it: two
    /// rollouts of an image that never changed. The failure is still loud,
    /// on the condition, and still does not block the reconcile.
    #[tokio::test]
    async fn a_registry_blip_after_a_resolve_leaves_the_pod_template_alone() {
        let first =
            reconcile_once(application(IMAGE, None, None, None), Registry::serving('a')).await;
        assert_eq!(first.image, at_digest('a'));

        let blip = reconcile_after(&first, first.next(IMAGE, None), Registry::down()).await;
        assert_eq!(blip.registry_calls, 1, "the registry must still be asked");
        assert_eq!(
            blip.image, first.image,
            "a failed resolve changed the pod template — that is a rollout"
        );
        let cond = blip.condition(COND_IMAGE_RESOLVED);
        assert_eq!(cond["status"], "False");
        assert_eq!(cond["reason"], "ResolveFailed");
        let message = cond["message"].as_str().unwrap_or_default();
        assert!(message.contains("error sending request"), "{message}");
        assert!(message.contains(&at_digest('a')), "{message}");
        assert_eq!(blip.condition("Ready")["status"], "True");
        // The kept digest is recorded as what runs, with the time it was last
        // CONFIRMED — never stamped fresh, or the throttle would serve it for
        // another minute as if the registry had just vouched for it.
        assert_eq!(blip.status["image"]["resolved"], json!(at_digest('a')));
        assert_ne!(
            blip.status["image"]["resolvedAt"], first.status["image"]["resolvedAt"],
            "the fixture ages resolvedAt; the blip must carry the aged value"
        );
        let carried = blip.status["image"]["resolvedAt"]
            .as_str()
            .expect("resolvedAt");
        let age = jiff::Timestamp::now() - str::parse::<jiff::Timestamp>(carried).expect("rfc3339");
        assert!(
            age.as_secs() >= MIN_IMAGE_RESOLVE_INTERVAL_SECS,
            "{carried}"
        );

        let back = reconcile_after(&blip, blip.next(IMAGE, None), Registry::serving('a')).await;
        assert_eq!(back.registry_calls, 1, "the next reconcile must retry");
        assert_eq!(back.image, first.image);
        assert_eq!(back.condition(COND_IMAGE_RESOLVED)["status"], "True");
        // A blip is not a move: nothing to roll back to was invented.
        assert!(
            back.status["image"].get("previous").is_none(),
            "{}",
            back.status
        );
    }

    /// ADR 0040's promise survives: a tag that moved while the registry was
    /// down rolls as soon as a resolve succeeds, and the digest that ran
    /// through the outage becomes the rollback target (ADR 0059) — the old
    /// code had recorded `resolved: None` during the outage and lost it.
    #[tokio::test]
    async fn a_tag_that_moved_during_the_outage_rolls_once_the_registry_answers() {
        let first =
            reconcile_once(application(IMAGE, None, None, None), Registry::serving('a')).await;
        let blip = reconcile_after(&first, first.next(IMAGE, None), Registry::down()).await;
        let moved = reconcile_after(&blip, blip.next(IMAGE, None), Registry::serving('b')).await;
        assert_eq!(moved.image, at_digest('b'));
        assert_eq!(
            moved.status["image"]["previous"]["resolved"],
            json!(at_digest('a'))
        );
        assert_eq!(moved.status["image"]["previous"]["tag"], json!(IMAGE));
    }

    /// A different reference in the spec is a different image: the digest
    /// recorded for `1.0` must never be rendered for `2.0`. With the registry
    /// down, `2.0` is rendered as written — the same as before the fix.
    #[tokio::test]
    async fn a_changed_reference_never_runs_the_old_references_digest() {
        let first =
            reconcile_once(application(IMAGE, None, None, None), Registry::serving('a')).await;
        let changed = "ghcr.io/acme/web:2.0";
        let pass = reconcile_after(&first, first.next(changed, None), Registry::down()).await;
        assert_eq!(pass.image, changed);
        assert!(
            pass.status["image"].get("resolved").is_none(),
            "{}",
            pass.status
        );
        assert_eq!(pass.status["image"]["tag"], json!(changed));
    }

    /// Nothing was ever resolved: the tag as written is all there is, as
    /// before, and the condition says that is what is running.
    #[tokio::test]
    async fn an_image_never_resolved_still_renders_the_tag_on_a_failure() {
        let pass = reconcile_once(application(IMAGE, None, None, None), Registry::down()).await;
        assert_eq!(pass.image, IMAGE);
        let cond = pass.condition(COND_IMAGE_RESOLVED);
        assert_eq!(cond["reason"], "ResolveFailed");
        assert!(
            cond["message"]
                .as_str()
                .unwrap_or_default()
                .contains("rendered as written"),
            "{cond}"
        );
    }

    /// The per-application opt-out is untouched: `resolve: off` renders the
    /// reference exactly as written and asks no registry, even when a digest
    /// was resolved before the opt-out.
    #[tokio::test]
    async fn resolve_off_renders_the_reference_as_written_and_asks_no_registry() {
        let first =
            reconcile_once(application(IMAGE, None, None, None), Registry::serving('a')).await;
        let registry = Registry::serving('b');
        let pass = reconcile_after(&first, first.next(IMAGE, Some("off")), registry).await;
        assert_eq!(pass.image, IMAGE);
        assert_eq!(pass.registry_calls, 0);
    }

    /// The other place a resolve can fail: a pin annotation that cannot be
    /// honoured (here a tag, not a digest) sends the reconcile down the
    /// pin-rejected arm, which resolves too. A registry blip there must not
    /// roll the app either.
    #[tokio::test]
    async fn a_blip_under_a_rejected_pin_leaves_the_pod_template_alone_too() {
        let first =
            reconcile_once(application(IMAGE, None, None, None), Registry::serving('a')).await;
        let mut next = first.next(IMAGE, None);
        next["metadata"]["annotations"] =
            json!({ operator_core::ANN_IMAGE_PIN: "ghcr.io/acme/web:0.9" });
        let pass = reconcile_after(&first, next, Registry::down()).await;
        assert_eq!(pass.registry_calls, 1);
        assert_eq!(pass.image, first.image);
        assert_eq!(pass.condition(COND_IMAGE_RESOLVED)["reason"], "PinRejected");
    }

    /// `status` is the controller's own, but it is spliced into a pod spec,
    /// so a recorded digest that is not a well-formed reference into the
    /// tag's own repository is never kept — the tag is rendered instead.
    #[test]
    fn a_recorded_digest_that_is_not_the_tags_repository_is_never_kept() {
        let recorded = |resolved: &str| StatusImage {
            tag: Some(IMAGE.to_string()),
            resolved: Some(resolved.to_string()),
            ..StatusImage::default()
        };
        let foreign = format!("ghcr.io/attacker/web@sha256:{}", "a".repeat(64));
        assert_eq!(last_resolved_for(Some(&recorded(&foreign)), IMAGE), None);
        assert_eq!(
            last_resolved_for(Some(&recorded("ghcr.io/acme/web:1.0")), IMAGE),
            None
        );
        assert_eq!(
            last_resolved_for(Some(&recorded(&at_digest('a'))), IMAGE),
            Some(at_digest('a'))
        );
    }

    /// A tag that moved was rolled out, but a later apply in the same
    /// reconcile failed, so `status.image` still names the digest from BEFORE
    /// the move while the Deployment runs the one after it. A registry blip
    /// on the next reconcile must keep what runs. Taking the status's word
    /// for it rolls the app back to the older build for as long as the
    /// registry is down, and forward again when it answers.
    #[tokio::test]
    async fn a_blip_keeps_the_running_digest_when_the_status_is_behind_it() {
        let first = reconcile_once(
            exposed(application(IMAGE, None, None, None)),
            Registry::serving('a'),
        )
        .await;
        assert_eq!(first.image, at_digest('a'));

        // The tag moves to b. The Deployment is applied with b, then the
        // Service apply fails: the reconcile errors and writes no status.
        let moved = attempt(
            exposed(first.next(IMAGE, None)),
            Registry::serving('b'),
            Cluster {
                running: Some(first.deployment.clone()),
                service_apply_fails: true,
            },
        )
        .await;
        assert!(!moved.succeeded, "the Service apply was made to fail");
        assert_eq!(moved.image(), Some(at_digest('b').as_str()));
        assert!(moved.status.is_none(), "{:?}", moved.status);
        let running = moved.deployment.expect("the Deployment was applied");

        // The registry is down, and the status is still the first pass's.
        let blip = reconcile_in(
            exposed(first.next(IMAGE, None)),
            Registry::down(),
            Cluster::running(&running),
        )
        .await;
        assert_eq!(blip.registry_calls, 1, "the registry must still be asked");
        assert_eq!(
            blip.image,
            at_digest('b'),
            "a failed resolve rolled the app back to the build before the move"
        );
        let cond = blip.condition(COND_IMAGE_RESOLVED);
        assert_eq!(cond["reason"], "ResolveFailed");
        let message = cond["message"].as_str().unwrap_or_default();
        assert!(message.contains(&at_digest('b')), "{message}");
        // Recorded as what runs. The move the failed pass learnt IS a move,
        // so the build before it becomes the rollback target (ADR 0059). The
        // status never confirmed b, so there is no resolvedAt to carry and
        // the next reconcile asks the registry again.
        assert_eq!(blip.status["image"]["resolved"], json!(at_digest('b')));
        assert_eq!(
            blip.status["image"]["previous"]["resolved"],
            json!(at_digest('a'))
        );
        assert!(
            blip.status["image"].get("resolvedAt").is_none(),
            "{}",
            blip.status
        );

        let back = reconcile_after(
            &blip,
            exposed(blip.next(IMAGE, None)),
            Registry::serving('b'),
        )
        .await;
        assert_eq!(back.registry_calls, 1, "the next reconcile must retry");
        assert_eq!(back.image, at_digest('b'));
        assert_eq!(
            back.status["image"]["previous"]["resolved"],
            json!(at_digest('a'))
        );
    }

    /// Why the Deployment records its reference. A reconcile rolls the
    /// spec's new reference `:2.0` out and then fails, so the status still
    /// says `:1.0` → a. The spec then goes back to `:1.0` while the registry
    /// is down. What runs is a digest into the same repository, and the
    /// status names the very tag the spec does — yet that digest is `:2.0`'s,
    /// and keeping it would run 2.0 under a spec that says 1.0.
    #[tokio::test]
    async fn a_blip_never_keeps_a_digest_rendered_for_another_reference() {
        let first = reconcile_once(
            exposed(application(IMAGE, None, None, None)),
            Registry::serving('a'),
        )
        .await;
        let other = "ghcr.io/acme/web:2.0";
        let rolled = attempt(
            exposed(first.next(other, None)),
            Registry::serving('c'),
            Cluster {
                running: Some(first.deployment.clone()),
                service_apply_fails: true,
            },
        )
        .await;
        assert!(!rolled.succeeded, "the Service apply was made to fail");
        assert_eq!(rolled.image(), Some(at_digest('c').as_str()));
        let running = rolled.deployment.expect("the Deployment was applied");

        let back = reconcile_in(
            exposed(first.next(IMAGE, None)),
            Registry::down(),
            Cluster::running(&running),
        )
        .await;
        assert_eq!(
            back.image,
            at_digest('a'),
            "kept the digest rendered for {other} under a spec that names {IMAGE}"
        );
    }

    /// A Deployment that cannot say what it runs — there is none (it was
    /// deleted), or it was applied before it carried the record — leaves the
    /// status as the only witness, and a blip keeps the digest the status
    /// recorded for the tag, with the time the status confirmed it.
    #[tokio::test]
    async fn without_a_record_on_the_deployment_a_blip_keeps_the_status_digest() {
        let first =
            reconcile_once(application(IMAGE, None, None, None), Registry::serving('a')).await;

        let deleted = reconcile_once(first.next(IMAGE, None), Registry::down()).await;
        assert_eq!(deleted.image, at_digest('a'));

        let mut unrecorded = first.deployment.clone();
        unrecorded["metadata"]["annotations"]
            .as_object_mut()
            .expect("the first pass recorded its reference")
            .remove(ANN_IMAGE_REF);
        let before_the_record = reconcile_in(
            first.next(IMAGE, None),
            Registry::down(),
            Cluster::running(&unrecorded),
        )
        .await;
        assert_eq!(before_the_record.image, at_digest('a'));
        assert!(
            before_the_record.status["image"]["resolvedAt"].is_string(),
            "{}",
            before_the_record.status
        );
    }

    /// What makes the record trustworthy: it is written in the same apply as
    /// the image, on the Deployment's own metadata (on the pod template it
    /// would roll the app whenever it changed), and only when a digest was
    /// rendered for the reference. `resolve: off` drops it with the digest.
    #[tokio::test]
    async fn the_deployment_records_the_reference_its_digest_was_rendered_for() {
        let record = |deployment: &Value, at: &str| {
            deployment
                .pointer(at)
                .and_then(|annotations| annotations.get(ANN_IMAGE_REF))
                .cloned()
        };
        let first =
            reconcile_once(application(IMAGE, None, None, None), Registry::serving('a')).await;
        assert_eq!(
            record(&first.deployment, "/metadata/annotations"),
            Some(json!(IMAGE))
        );
        assert_eq!(
            record(&first.deployment, "/spec/template/metadata/annotations"),
            None,
            "on the pod template the record would roll the app"
        );

        let never = reconcile_once(application(IMAGE, None, None, None), Registry::down()).await;
        assert_eq!(never.image, IMAGE);
        assert_eq!(record(&never.deployment, "/metadata/annotations"), None);

        let off = reconcile_after(
            &first,
            first.next(IMAGE, Some("off")),
            Registry::serving('a'),
        )
        .await;
        assert_eq!(off.image, IMAGE);
        assert_eq!(record(&off.deployment, "/metadata/annotations"), None);
    }

    /// The running image is spliced back into the pod spec, so it must pass
    /// the checks a recorded digest passes, and only for the reference it
    /// was recorded for.
    #[test]
    fn a_running_digest_is_kept_only_for_its_own_reference_and_repository() {
        let running = |rendered_for: &str, container: &str, image: &str| -> Deployment {
            serde_json::from_value(json!({
                "metadata": { "name": "web", "annotations": { ANN_IMAGE_REF: rendered_for } },
                "spec": {
                    "selector": {},
                    "template": { "spec": { "containers": [ { "name": container, "image": image } ] } },
                },
            }))
            .expect("a Deployment")
        };
        let kept = |d: Deployment| running_digest_for(Some(&d), IMAGE);
        assert_eq!(
            kept(running(IMAGE, "web", &at_digest('a'))),
            Some(at_digest('a'))
        );
        assert_eq!(
            kept(running("ghcr.io/acme/web:2.0", "web", &at_digest('a'))),
            None
        );
        let foreign = format!("ghcr.io/attacker/web@sha256:{}", "a".repeat(64));
        assert_eq!(kept(running(IMAGE, "web", &foreign)), None);
        assert_eq!(kept(running(IMAGE, "web", IMAGE)), None);
        assert_eq!(kept(running(IMAGE, "sidecar", &at_digest('a'))), None);
        assert_eq!(running_digest_for(None, IMAGE), None);
    }
}

/// WI-400: a reconcile abandoned at its deadline, from the classifier through
/// `error_policy` to the ledger that `status.recentProblems` is flushed from.
#[cfg(test)]
mod deadline_tests {
    use super::*;

    use std::sync::atomic::AtomicBool;
    use std::sync::Mutex;

    use kube::client::Body;
    use oci_resolve::{HttpReq, HttpResp, OciResolveError, RegistryHttp};
    use operator_core::deadline::ReconcileTimedOut;
    use operator_core::problems::{ProblemLedger, ProblemTuning};
    use tokio::time::Instant;

    /// A registry that, like the apiserver under it, never answers.
    struct StalledRegistry;

    #[async_trait::async_trait]
    impl RegistryHttp for StalledRegistry {
        async fn send(&self, _req: HttpReq<'_>) -> Result<HttpResp, OciResolveError> {
            std::future::pending().await
        }
    }

    /// The Context `run` builds, over `client` and a registry that never
    /// answers. Call it inside a tokio runtime: kube's client spawns its
    /// request buffer as a task.
    fn context_over(client: Client) -> Arc<Context> {
        Arc::new(Context {
            client,
            metrics: Arc::new(Metrics::new()),
            oci_http: Arc::new(StalledRegistry),
            cilium_available: false,
            gateway_api_available: false,
            vpa_available: Arc::new(AtomicBool::new(false)),
            in_place_resize_supported: true,
            problems: Arc::new(ProblemLedger::new()),
            problem_tuning: ProblemTuning::default(),
        })
    }

    /// Every remote this reconcile can reach accepts the request and never
    /// answers.
    fn stalled_context() -> Arc<Context> {
        context_over(operator_core::testing::stalled_client())
    }

    /// The JSON of a plain Application `shop/web`: no needs, no env, no
    /// public route.
    fn web_json() -> Value {
        json!({
            "apiVersion": "apprafter.io/v1alpha1",
            "kind": "Application",
            "metadata": {
                "name": "web",
                "namespace": "shop",
                "uid": "5b0e2a52-7f55-4a4b-9d1c-3c1e3c6f1a01",
                "generation": 1,
                "resourceVersion": "7",
            },
            "spec": { "base": { "image": "ghcr.io/acme/web:1.0" } },
        })
    }

    fn web() -> Arc<Application> {
        Arc::new(serde_json::from_value(web_json()).expect("a valid Application"))
    }

    fn timed_out() -> ReconcileError {
        ReconcileError::from(ReconcileTimedOut {
            after: Duration::from_secs(120),
        })
    }

    fn api_error(code: u16) -> ReconcileError {
        ReconcileError::Kube(kube::Error::Api(
            kube::core::Status::failure("scripted", "Scripted")
                .with_code(code)
                .boxed(),
        ))
    }

    #[test]
    fn a_timed_out_reconcile_is_its_own_problem_reason() {
        // Before WI-400 the `_` arm filed anything new as `ReconcileFailed`;
        // a stall must read as a stall in `app status`, not as a failure the
        // apiserver reported.
        assert_eq!(reconcile_problem_reason(&timed_out()), "ReconcileTimedOut");
    }

    /// `apprafter_reconcile_timeouts_total{kind="Application"}`.
    fn timeouts(ctx: &Context) -> f64 {
        ctx.metrics
            .reconcile_timeouts
            .with_label_values(&[KIND])
            .get()
    }

    /// `apprafter_reconcile_errors_total{kind="Application"}`.
    fn errors(ctx: &Context) -> f64 {
        ctx.metrics
            .reconcile_errors
            .with_label_values(&[KIND])
            .get()
    }

    #[test]
    fn the_existing_problem_reasons_are_unchanged() {
        for (code, reason) in [
            (401, "ReconcileForbidden"),
            (403, "ReconcileForbidden"),
            (404, "ReconcileNotFound"),
            (409, "ReconcileConflict"),
            (422, "ReconcileInvalid"),
            (500, "ReconcileFailed"),
        ] {
            assert_eq!(
                reconcile_problem_reason(&api_error(code)),
                reason,
                "HTTP {code}"
            );
        }
        let serde = serde_json::from_str::<Value>("{").expect_err("not JSON");
        assert_eq!(
            reconcile_problem_reason(&ReconcileError::Serde(serde)),
            "ReconcileFailed"
        );
        assert_eq!(
            reconcile_problem_reason(&ReconcileError::MissingUid("web".into())),
            "ReconcileFailed"
        );
    }

    #[tokio::test]
    async fn error_policy_records_a_timeout_as_a_problem_that_names_the_deadline() {
        let ctx = stalled_context();

        let action = error_policy(web(), &timed_out(), ctx.clone());

        assert_eq!(action, Action::requeue(Duration::from_secs(30)));
        let rows = ctx.problems.snapshot("shop", "web");
        assert_eq!(rows.len(), 1, "{rows:?}");
        assert_eq!(rows[0].reason, "ReconcileTimedOut");
        assert!(
            rows[0].message.contains("within 120s"),
            "the problem must name the deadline: {:?}",
            rows[0].message
        );
        assert_eq!(timeouts(&ctx), 1.0);
        assert_eq!(errors(&ctx), 1.0, "a timeout is still an error");
    }

    #[tokio::test]
    async fn error_policy_counts_only_a_timeout_as_a_timeout() {
        let ctx = stalled_context();

        error_policy(web(), &api_error(500), ctx.clone());

        assert_eq!(timeouts(&ctx), 0.0);
        assert_eq!(errors(&ctx), 1.0);
        assert_eq!(
            ctx.problems.snapshot("shop", "web")[0].reason,
            "ReconcileFailed"
        );
    }

    /// The control: with nothing bounding it, `reconcile` over a stalled
    /// apiserver is still running at twice the deadline. Without this, the
    /// test below could pass against a client that merely fails fast.
    #[tokio::test(start_paused = true)]
    async fn without_a_deadline_a_stalled_apiserver_holds_the_reconcile() {
        let started = Instant::now();

        let out =
            tokio::time::timeout(RECONCILE_DEADLINE * 2, reconcile(web(), stalled_context())).await;

        assert!(out.is_err(), "the bare reconcile returned: {out:?}");
        assert_eq!(started.elapsed(), RECONCILE_DEADLINE * 2);
    }

    /// One `reconcile_with_deadline` pass, under an outer bound that turns a
    /// missing deadline into a failure rather than a test that hangs.
    async fn bounded_pass(
        app: Arc<Application>,
        ctx: Arc<Context>,
    ) -> Result<Action, ReconcileError> {
        tokio::time::timeout(RECONCILE_DEADLINE * 2, reconcile_with_deadline(app, ctx))
            .await
            .expect("still running at twice RECONCILE_DEADLINE: the deadline is not applied")
    }

    #[tokio::test(start_paused = true)]
    async fn reconcile_with_deadline_abandons_a_stalled_reconcile_at_the_deadline() {
        let ctx = stalled_context();
        let started = Instant::now();

        let out = bounded_pass(web(), ctx.clone()).await;

        assert_eq!(started.elapsed(), RECONCILE_DEADLINE);
        match out {
            Err(ReconcileError::TimedOut(t)) => assert_eq!(
                t,
                ReconcileTimedOut {
                    after: RECONCILE_DEADLINE
                }
            ),
            other => panic!("expected ReconcileError::TimedOut, got {other:?}"),
        }
        // The duration timer lives inside `reconcile`, so the abandoned pass
        // is still observed when it is dropped. A wrapper-side timer would
        // hide exactly the outliers.
        assert_eq!(
            ctx.metrics
                .reconcile_duration
                .with_label_values(&[KIND])
                .get_sample_count(),
            1
        );
    }

    /// WI-400 wiring guard: `run` hands the controller the deadline-bound
    /// reconcile, never the bare one, and bounds its concurrency, without
    /// which the deadline livelocks a herd (see `RECONCILE_CONCURRENCY`). Its
    /// twin is the `dead_code` lint: if `run` stops calling
    /// `reconcile_with_deadline`, nothing outside the tests does, and clippy's
    /// `-D warnings` fails.
    #[test]
    fn run_hands_the_controller_the_deadline_bound_reconcile() {
        let src = include_str!("lib.rs");
        let start = src
            .find("\npub async fn run(")
            .expect("run() is defined in lib.rs");
        let run = &src[start..];
        let run = &run[..run.find("\n}\n").expect("run() closes at column 0")];
        assert!(
            run.contains(".run(reconcile_with_deadline, error_policy, context)"),
            "run() must hand the controller `reconcile_with_deadline`, not the bare \
             `reconcile`: an unbounded reconcile freezes its Application"
        );
        assert!(
            run.contains(".concurrency(RECONCILE_CONCURRENCY)"),
            "run() must bound concurrency: under the deadline an unbounded herd never completes"
        );
    }

    /// One request the scripted apiserver below received.
    #[derive(Debug)]
    struct Seen {
        method: String,
        path: String,
        query: String,
        body: Value,
    }

    /// A stall that recurs every pass still reaches `status.recentProblems`:
    /// the next pass flushes the ledger FIRST, before the call that stalls
    /// again, under the problems-only field manager with a body that carries
    /// nothing but `recentProblems`, so the write cannot prune the
    /// operator's own status fields.
    #[tokio::test(start_paused = true)]
    async fn a_recurring_stall_still_reaches_status_through_the_problems_manager() {
        let log = Arc::new(Mutex::new(Vec::<Seen>::new()));
        let sink = log.clone();
        // Answers the status write; every other request never answers.
        let service = tower::service_fn(move |req: http::Request<Body>| {
            let sink = sink.clone();
            async move {
                let method = req.method().to_string();
                let path = req.uri().path().to_string();
                let query = req.uri().query().unwrap_or_default().to_string();
                let bytes = req.into_body().collect_bytes().await.expect("request body");
                let body: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
                let answered = method == "PATCH" && path.ends_with("/applications/web/status");
                let mut stored = web_json();
                stored["status"] = body["status"].clone();
                sink.lock().expect("log").push(Seen {
                    method,
                    path,
                    query,
                    body,
                });
                if !answered {
                    std::future::pending::<()>().await;
                }
                Ok::<_, std::convert::Infallible>(
                    http::Response::builder()
                        .status(200)
                        .header("content-type", "application/json")
                        .body(Body::from(serde_json::to_vec(&stored).expect("json")))
                        .expect("response"),
                )
            }
        });
        let ctx = context_over(Client::new(service, "shop"));

        let first = bounded_pass(web(), ctx.clone())
            .await
            .expect_err("the first pass stalls");
        assert!(matches!(first, ReconcileError::TimedOut(_)), "{first}");
        error_policy(web(), &first, ctx.clone());
        let before = log.lock().expect("log").len();

        let second = bounded_pass(web(), ctx.clone())
            .await
            .expect_err("the second pass stalls again");
        assert!(matches!(second, ReconcileError::TimedOut(_)), "{second}");

        let log = log.lock().expect("log");
        let pass = &log[before..];
        assert!(
            pass.len() >= 2,
            "the flush, then the call that stalls: {pass:#?}"
        );
        let flush = &pass[0];
        assert_eq!(flush.method, "PATCH", "{flush:#?}");
        assert!(
            flush
                .path
                .ends_with("/namespaces/shop/applications/web/status"),
            "{flush:#?}"
        );
        assert!(
            flush
                .query
                .contains(&format!("fieldManager={PROBLEM_FIELD_MANAGER}")),
            "{flush:#?}"
        );
        let status = flush.body["status"].as_object().expect("a status body");
        assert_eq!(
            status.keys().collect::<Vec<_>>(),
            ["recentProblems"],
            "the flush must carry nothing it would prune: {flush:#?}"
        );
        let problem = &flush.body["status"]["recentProblems"][0];
        assert_eq!(problem["reason"], "ReconcileTimedOut", "{flush:#?}");
        assert!(
            problem["message"]
                .as_str()
                .is_some_and(|m| m.contains("within 120s")),
            "{flush:#?}"
        );
        assert!(
            !log.iter().any(|c| c.path.ends_with("/status")
                && c.query.contains(&format!("fieldManager={FIELD_MANAGER}"))),
            "a timed-out pass must never reach the whole-status apply: {log:#?}"
        );
    }
}

#[cfg(test)]
mod stabilization_tests {
    use super::*;
    use k8s_openapi::api::apps::v1::{
        Deployment, DeploymentCondition, DeploymentSpec, DeploymentStatus,
    };
    use k8s_openapi::api::core::v1::{
        ContainerState, ContainerStateTerminated, ContainerStateWaiting, ContainerStatus, Pod,
        PodStatus,
    };
    use kube::client::Body;
    use operator_core::{
        JetStreamConsume, JetStreamNeed, JetStreamStream, MigrationPlanStatus, Needs, OneOrMany,
    };
    use std::sync::Mutex;

    fn dep_with_status(
        replicas: i32,
        ready_replicas: Option<i32>,
        conditions: Vec<DeploymentCondition>,
    ) -> Deployment {
        Deployment {
            spec: Some(DeploymentSpec {
                replicas: Some(replicas),
                ..Default::default()
            }),
            status: ready_replicas.map(|r| DeploymentStatus {
                ready_replicas: Some(r),
                updated_replicas: Some(replicas),
                unavailable_replicas: Some((replicas - r).max(0)),
                conditions: if conditions.is_empty() {
                    None
                } else {
                    Some(conditions)
                },
                ..Default::default()
            }),
            ..Default::default()
        }
    }

    fn pod_waiting(name: &str, reason: &str, message: Option<&str>) -> Pod {
        let mut pod = Pod::default();
        pod.metadata.name = Some(name.to_string());
        pod.status = Some(PodStatus {
            container_statuses: Some(vec![ContainerStatus {
                name: "app".to_string(),
                restart_count: if reason == "CrashLoopBackOff" { 4 } else { 0 },
                state: Some(ContainerState {
                    waiting: Some(ContainerStateWaiting {
                        reason: Some(reason.to_string()),
                        message: message.map(str::to_string),
                    }),
                    ..Default::default()
                }),
                ..Default::default()
            }]),
            ..Default::default()
        });
        pod
    }

    fn pod_oom(name: &str) -> Pod {
        let mut pod = Pod::default();
        pod.metadata.name = Some(name.to_string());
        pod.status = Some(PodStatus {
            container_statuses: Some(vec![ContainerStatus {
                name: "app".to_string(),
                last_state: Some(ContainerState {
                    terminated: Some(ContainerStateTerminated {
                        reason: Some("OOMKilled".to_string()),
                        exit_code: 137,
                        ..Default::default()
                    }),
                    ..Default::default()
                }),
                ..Default::default()
            }]),
            ..Default::default()
        });
        pod
    }

    #[test]
    fn application_status_unchanged_ignores_timestamps_and_recent_problems() {
        let existing = ApplicationStatus {
            phase: Some("Ready".into()),
            observed_generation: Some(4),
            conditions: Some(vec![ApplicationCondition {
                type_: "Ready".into(),
                status: "True".into(),
                last_transition_time: "2026-01-01T00:00:00Z".into(),
                reason: "ReconcileSucceeded".into(),
                message: "ok".into(),
                observed_generation: None,
            }]),
            recent_problems: vec![operator_core::problems::RecentProblem {
                reason: "Old".into(),
                message: "old".into(),
                first_seen: "2026-01-01T00:00:00Z".into(),
                last_seen: "2026-01-01T00:00:00Z".into(),
                count: 1,
            }],
            ..Default::default()
        };
        let mut desired = existing.clone();
        desired.recent_problems.clear();
        desired.conditions.as_mut().unwrap()[0].last_transition_time =
            "2026-12-01T00:00:00Z".into();

        assert!(application_status_unchanged(Some(&existing), &desired));

        desired.phase = Some(PHASE_DEGRADED.into());
        assert!(!application_status_unchanged(Some(&existing), &desired));

        desired.phase = Some("Ready".into());
        desired.pending_migration = Some(PendingMigrationStatus {
            plan: "p-1".into(),
            classifications: vec!["breaking".into()],
            changes_count: 1,
        });
        assert!(!application_status_unchanged(Some(&existing), &desired));
    }

    #[test]
    fn raw_spec_equality_short_circuits_migration_detection() {
        let js = JetStreamNeed {
            dynamic_streams: true,
            streams: vec![JetStreamStream {
                name: "events".into(),
                subjects: vec!["app.events.>".into(), "foreign.events.>".into()],
                allow_purge: true,
                ..Default::default()
            }],
            consume: vec![JetStreamConsume {
                from: Some("other".into()),
                stream: "feed".into(),
                durable: "worker".into(),
                ..Default::default()
            }],
            ..Default::default()
        };
        let spec = ApplicationSpec {
            base: Some(ApplicationBaseSpec {
                image: Some("ghcr.io/acme/worker:1.0".into()),
                needs: Some(Needs {
                    jetstream: Some(js),
                    ..Default::default()
                }),
                ..Default::default()
            }),
            ..Default::default()
        };
        let mut app = Application::new("app", spec.clone());
        app.status = Some(ApplicationStatus {
            last_applied_spec: Some(spec.clone()),
            ..Default::default()
        });
        let new_eff = effective_spec(&app, None).unwrap();

        let (candidates, change, soft) = detect_changes_against_baseline(
            &app,
            app.status.as_ref().unwrap().last_applied_spec.as_ref(),
            &new_eff,
        );
        assert!(candidates.is_empty());
        assert!(change.is_none());
        assert!(soft.is_empty());

        let d1 = effective_spec_digest(&new_eff);
        assert_eq!(d1.len(), 16);
        let d2 = effective_spec_digest(&new_eff);
        assert_eq!(d1, d2);
    }

    #[test]
    fn assess_workload_health_covers_progressing_crashloop_pull_oom_partial_and_zero() {
        assert_eq!(
            assess_workload_health(&dep_with_status(0, Some(0), vec![]), &[]),
            WorkloadHealth::ScaledToZero
        );
        assert_eq!(
            assess_workload_health(&dep_with_status(1, Some(1), vec![]), &[]),
            WorkloadHealth::Ready
        );
        assert_eq!(
            assess_workload_health(&dep_with_status(1, Some(0), vec![]), &[]),
            WorkloadHealth::Progressing {
                ready_replicas: 0,
                desired_replicas: 1,
                message: "0/1 replicas ready; workload starting".into(),
            }
        );

        match assess_workload_health(
            &dep_with_status(1, Some(0), vec![]),
            &[pod_waiting(
                "web-1",
                "CrashLoopBackOff",
                Some("back-off 5m"),
            )],
        ) {
            WorkloadHealth::Degraded {
                ready_replicas: 0,
                desired_replicas: 1,
                reason,
                message,
            } => {
                assert_eq!(reason, "CrashLoopBackOff");
                assert!(
                    message.contains("web-1")
                        && message.contains("4 restarts")
                        && message.contains("back-off 5m"),
                    "unexpected CrashLoopBackOff message: {message}"
                );
            }
            other => panic!("expected Degraded, got {other:?}"),
        }

        match assess_workload_health(
            &dep_with_status(1, Some(0), vec![]),
            &[pod_waiting("web-2", "ImagePullBackOff", None)],
        ) {
            WorkloadHealth::Degraded { reason, .. } => assert_eq!(reason, "ImagePullBackOff"),
            other => panic!("expected ImagePullBackOff Degraded, got {other:?}"),
        }

        match assess_workload_health(&dep_with_status(2, Some(1), vec![]), &[pod_oom("web-oom")]) {
            WorkloadHealth::Degraded {
                ready_replicas: 1,
                desired_replicas: 2,
                reason,
                ..
            } => assert_eq!(reason, "OOMKilled"),
            other => panic!("expected partial OOMKilled Degraded, got {other:?}"),
        }

        match assess_workload_health(
            &dep_with_status(
                1,
                Some(0),
                vec![DeploymentCondition {
                    type_: "Progressing".into(),
                    status: "False".into(),
                    reason: Some("ProgressDeadlineExceeded".into()),
                    message: Some("ReplicaSet timed out".into()),
                    ..Default::default()
                }],
            ),
            &[],
        ) {
            WorkloadHealth::Degraded { reason, .. } => {
                assert_eq!(reason, "ProgressDeadlineExceeded")
            }
            other => panic!("expected ProgressDeadlineExceeded, got {other:?}"),
        }
    }

    fn make_context(client: Client) -> Arc<Context> {
        Arc::new(Context {
            client,
            metrics: Arc::new(Metrics::new()),
            oci_http: Arc::new(oci_resolve::ReqwestHttp::new()),
            cilium_available: false,
            gateway_api_available: false,
            vpa_available: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            in_place_resize_supported: true,
            problems: Arc::new(operator_core::problems::ProblemLedger::new()),
            problem_tuning: operator_core::problems::ProblemTuning::default(),
        })
    }

    #[tokio::test]
    async fn reconcile_marks_crashlooping_pod_degraded_and_records_problem() {
        let recorded = Arc::new(Mutex::new(Vec::<(String, String, Value)>::new()));
        let sink = recorded.clone();
        let app_json = json!({
            "apiVersion": "apprafter.io/v1alpha1",
            "kind": "Application",
            "metadata": {
                "name": "web",
                "namespace": "shop",
                "uid": "5b0e2a52-7f55-4a4b-9d1c-3c1e3c6f1a01",
                "generation": 1,
                "resourceVersion": "7"
            },
            "spec": {
                "base": {
                    "image": "ghcr.io/acme/web:1.0",
                    "imagePolicy": { "resolve": "off" }
                }
            }
        });
        let stored_app = app_json.clone();
        let service = tower::service_fn(move |req: http::Request<Body>| {
            let sink = sink.clone();
            let app_ref = stored_app.clone();
            async move {
                let method = req.method().to_string();
                let path = req.uri().path().to_string();
                let bytes = req.into_body().collect_bytes().await.expect("body");
                let body: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
                sink.lock()
                    .expect("log")
                    .push((method.clone(), path.clone(), body.clone()));
                let (code, payload) = if method == "GET" && path.ends_with("/pods") {
                    (
                        200,
                        json!({
                            "apiVersion": "v1",
                            "kind": "PodList",
                            "metadata": { "resourceVersion": "1" },
                            "items": [pod_waiting("web-pod-1", "CrashLoopBackOff", Some("exit status 1"))]
                        }),
                    )
                } else if method == "GET"
                    && (path.ends_with("/migrationplans")
                        || path.ends_with("/resourceclaims")
                        || path.ends_with("/sourcecredentials"))
                {
                    (
                        200,
                        json!({ "apiVersion": "apprafter.io/v1alpha1", "kind": "List", "items": [] }),
                    )
                } else if method == "GET" || method == "DELETE" {
                    (
                        404,
                        json!({
                            "kind": "Status",
                            "apiVersion": "v1",
                            "status": "Failure",
                            "message": format!("{path} not found"),
                            "reason": "NotFound",
                            "code": 404
                        }),
                    )
                } else if method == "PATCH" && path.contains("/deployments/") {
                    let mut dep = body;
                    dep["status"] = json!({ "replicas": 1, "readyReplicas": 0, "updatedReplicas": 1, "unavailableReplicas": 1 });
                    (200, dep)
                } else if method == "PATCH" && path.ends_with("/status") {
                    let mut stored = app_ref;
                    stored["status"] = body["status"].clone();
                    (200, stored)
                } else {
                    (200, body)
                };
                Ok::<_, std::convert::Infallible>(
                    http::Response::builder()
                        .status(code)
                        .header("content-type", "application/json")
                        .body(Body::from(serde_json::to_vec(&payload).expect("json")))
                        .expect("response"),
                )
            }
        });

        let app: Application = serde_json::from_value(app_json).expect("valid app");
        let ctx = make_context(Client::new(service, "shop"));
        reconcile(Arc::new(app), ctx.clone())
            .await
            .expect("degraded workload still reconciles");

        let calls = recorded.lock().expect("log");
        let status_patch = calls
            .iter()
            .rev()
            .find(|(m, p, b)| {
                m == "PATCH"
                    && p.ends_with("/applications/web/status")
                    && b["status"]["phase"].is_string()
            })
            .expect("status patch");
        assert_eq!(status_patch.2["status"]["phase"], PHASE_DEGRADED);
        let conds = status_patch.2["status"]["conditions"].as_array().unwrap();
        let ready = conds.iter().find(|c| c["type"] == "Ready").unwrap();
        assert_eq!(ready["status"], "False");
        assert_eq!(ready["reason"], "CrashLoopBackOff");
        assert!(
            ready["message"]
                .as_str()
                .unwrap_or_default()
                .contains("4 restarts"),
            "expected restart count in Ready message: {ready:?}"
        );
        let healthy = conds
            .iter()
            .find(|c| c["type"] == COND_WORKLOAD_HEALTHY)
            .unwrap();
        assert_eq!(healthy["status"], "False");
        assert_eq!(healthy["reason"], "CrashLoopBackOff");
        assert!(
            healthy["message"]
                .as_str()
                .unwrap_or_default()
                .contains("4 restarts"),
            "expected restart count in WorkloadHealthy message: {healthy:?}"
        );

        assert!(
            calls.iter().any(|(m, p, b)| {
                m == "PATCH"
                    && p.ends_with("/applications/web/status")
                    && b["status"]["recentProblems"][0]["reason"] == "CrashLoopBackOff"
                    && b["status"]["recentProblems"][0]["message"]
                        .as_str()
                        .unwrap_or_default()
                        .contains("4 restarts")
            }),
            "expected CrashLoopBackOff problem flush with restart count in {calls:#?}"
        );
    }

    #[tokio::test]
    async fn reconcile_approves_pending_plan_from_application_annotation_and_clears_it() {
        let baseline_spec = ApplicationSpec {
            base: Some(ApplicationBaseSpec {
                image: Some("ghcr.io/acme/web:1.0".into()),
                needs: Some(Needs {
                    pg: Some(OneOrMany::One(operator_core::ServiceNeed::default())),
                    ..Default::default()
                }),
                ..Default::default()
            }),
            ..Default::default()
        };
        let new_spec = ApplicationSpec {
            base: Some(ApplicationBaseSpec {
                image: Some("ghcr.io/acme/web:1.0".into()),
                ..Default::default()
            }),
            ..Default::default()
        };
        let mut app = Application::new("web", new_spec.clone());
        app.metadata.namespace = Some("shop".into());
        app.metadata.uid = Some("uid-1".into());
        app.metadata.annotations = Some(std::collections::BTreeMap::from([(
            ANN_APPROVE_MIGRATION.to_string(),
            "web-plan-1".to_string(),
        )]));
        app.status = Some(ApplicationStatus {
            last_applied_spec: Some(baseline_spec.clone()),
            ..Default::default()
        });

        let old_eff = effective_baseline(&baseline_spec);
        let new_eff = effective_spec(&app, None).unwrap();
        let candidates = ApplicationMigrationStrategy::detect_all(&old_eff, &new_eff, "web");
        let mut pending_plan = ApplicationMigrationStrategy::create_plan_for(
            &candidates,
            "web-plan-1",
            "shop",
            "web",
            "",
            "uid-1",
        );
        pending_plan.status = Some(MigrationPlanStatus {
            phase: Some("pending-approval".into()),
            ..Default::default()
        });
        let plan_json = serde_json::to_value(&pending_plan).unwrap();

        let recorded = Arc::new(Mutex::new(Vec::<(String, String, Value)>::new()));
        let sink = recorded.clone();
        let app_json = serde_json::to_value(&app).unwrap();
        let service = tower::service_fn(move |req: http::Request<Body>| {
            let sink = sink.clone();
            let app_ref = app_json.clone();
            let plan_ref = plan_json.clone();
            async move {
                let method = req.method().to_string();
                let path = req.uri().path().to_string();
                let bytes = req.into_body().collect_bytes().await.expect("body");
                let body: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
                sink.lock()
                    .expect("log")
                    .push((method.clone(), path.clone(), body.clone()));
                let payload = if method == "GET" && path.ends_with("/migrationplans") {
                    json!({
                        "apiVersion": "apprafter.io/v1alpha1",
                        "kind": "MigrationPlanList",
                        "items": [plan_ref]
                    })
                } else if method == "GET" && path.ends_with("/sourcecredentials") {
                    json!({ "apiVersion": "apprafter.io/v1alpha1", "kind": "SourceCredentialList", "items": [] })
                } else if method == "PATCH"
                    && path.ends_with("/status")
                    && path.contains("/migrationplans/")
                {
                    let mut p = plan_ref;
                    p["status"]["phase"] = json!("approved");
                    p
                } else if method == "PATCH" && path.ends_with("/status") {
                    let mut stored = app_ref;
                    stored["status"] = body["status"].clone();
                    stored
                } else {
                    body
                };
                Ok::<_, std::convert::Infallible>(
                    http::Response::builder()
                        .status(200)
                        .header("content-type", "application/json")
                        .body(Body::from(serde_json::to_vec(&payload).expect("json")))
                        .expect("response"),
                )
            }
        });

        let action = reconcile(Arc::new(app), make_context(Client::new(service, "shop")))
            .await
            .expect("approval annotation path succeeds");
        assert_eq!(action, Action::requeue(Duration::from_secs(2)));

        let calls = recorded.lock().expect("log");
        assert!(
            calls.iter().any(|(m, p, b)| {
                m == "PATCH"
                    && p.ends_with("/migrationplans/web-plan-1/status")
                    && b.pointer("/status/phase") == Some(&json!("approved"))
            }),
            "expected MigrationPlan/status approval in {calls:#?}"
        );
        assert!(
            calls.iter().any(|(m, p, b)| {
                m == "PATCH"
                    && p.ends_with("/applications/web")
                    && b.pointer("/metadata/annotations")
                        .and_then(|a| a.get(ANN_APPROVE_MIGRATION))
                        == Some(&Value::Null)
            }),
            "expected approve-migration annotation cleared in {calls:#?}"
        );
        assert!(
            calls.iter().any(|(m, p, b)| {
                m == "PATCH"
                    && p.ends_with("/applications/web/status")
                    && b.pointer("/status/pendingMigration/plan") == Some(&json!("web-plan-1"))
            }),
            "expected status.pendingMigration summary in {calls:#?}"
        );
    }

    #[tokio::test]
    async fn stateless_app_does_not_stamp_delete_finalizer_and_queries_no_retained_claims() {
        let recorded = Arc::new(Mutex::new(Vec::<(String, String, Value)>::new()));
        let sink = recorded.clone();
        let app = Application::new(
            "web",
            ApplicationSpec {
                base: Some(ApplicationBaseSpec {
                    image: Some("ghcr.io/acme/web:1.0".into()),
                    ..Default::default()
                }),
                ..Default::default()
            },
        );
        let mut app = app;
        app.metadata.namespace = Some("shop".into());
        app.metadata.uid = Some("uid-stateless".into());
        let app_json = serde_json::to_value(&app).unwrap();
        let service = tower::service_fn(move |req: http::Request<Body>| {
            let sink = sink.clone();
            let app_ref = app_json.clone();
            async move {
                let method = req.method().to_string();
                let path = req.uri().path().to_string();
                let bytes = req.into_body().collect_bytes().await.expect("body");
                let body: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
                sink.lock()
                    .expect("log")
                    .push((method.clone(), path.clone(), body.clone()));
                let (code, payload) = if method == "GET"
                    && (path.ends_with("/migrationplans")
                        || path.ends_with("/resourceclaims")
                        || path.ends_with("/sourcecredentials"))
                {
                    (
                        200,
                        json!({ "apiVersion": "apprafter.io/v1alpha1", "kind": "List", "items": [] }),
                    )
                } else if method == "GET" && path.contains("/retainedclaims") {
                    panic!("stateless app must not query RetainedClaims: {path}");
                } else if method == "GET" || method == "DELETE" {
                    (
                        404,
                        json!({
                            "kind": "Status",
                            "apiVersion": "v1",
                            "status": "Failure",
                            "message": format!("{path} not found"),
                            "reason": "NotFound",
                            "code": 404
                        }),
                    )
                } else if method == "PATCH" && path.ends_with("/status") {
                    let mut stored = app_ref;
                    stored["status"] = body["status"].clone();
                    (200, stored)
                } else {
                    (200, body)
                };
                Ok::<_, std::convert::Infallible>(
                    http::Response::builder()
                        .status(code)
                        .header("content-type", "application/json")
                        .body(Body::from(serde_json::to_vec(&payload).unwrap()))
                        .unwrap(),
                )
            }
        });
        reconcile(Arc::new(app), make_context(Client::new(service, "shop")))
            .await
            .expect("stateless reconcile succeeds");
        let calls = recorded.lock().expect("log");
        assert!(
            !calls.iter().any(|(m, p, b)| {
                m == "PATCH"
                    && p.ends_with("/applications/web")
                    && b.pointer("/metadata/finalizers").is_some()
            }),
            "stateless app must not receive delete finalizer: {calls:#?}"
        );
    }

    #[tokio::test]
    async fn delete_with_finalizer_creates_ownerless_plan_then_strips_on_completion() {
        let now_ts = operator_core::k8s_time::time(jiff::Timestamp::now());
        let mut app = Application::new(
            "web",
            ApplicationSpec {
                base: Some(ApplicationBaseSpec {
                    image: Some("ghcr.io/acme/web:1.0".into()),
                    needs: Some(Needs {
                        pg: Some(OneOrMany::One(operator_core::ServiceNeed::default())),
                        ..Default::default()
                    }),
                    ..Default::default()
                }),
                ..Default::default()
            },
        );
        app.metadata.namespace = Some("shop".into());
        app.metadata.uid = Some("uid-del".into());
        app.metadata.deletion_timestamp = Some(now_ts);
        app.metadata.finalizers = Some(vec![APPLICATION_DELETE_FINALIZER.to_string()]);
        let app_json = serde_json::to_value(&app).unwrap();

        // Pass 1: no plan exists -> creates ownerRef-less application-delete plan and pauses.
        let recorded = Arc::new(Mutex::new(Vec::<(String, String, Value)>::new()));
        let sink = recorded.clone();
        let app_ref = app_json.clone();
        let service = tower::service_fn(move |req: http::Request<Body>| {
            let sink = sink.clone();
            let app_ref = app_ref.clone();
            async move {
                let method = req.method().to_string();
                let path = req.uri().path().to_string();
                let bytes = req.into_body().collect_bytes().await.expect("body");
                let body: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
                sink.lock()
                    .expect("log")
                    .push((method.clone(), path.clone(), body.clone()));
                let payload = if method == "GET" && path.ends_with("/migrationplans") {
                    json!({ "apiVersion": "apprafter.io/v1alpha1", "kind": "MigrationPlanList", "items": [] })
                } else if method == "PATCH" && path.ends_with("/status") {
                    let mut stored = app_ref;
                    stored["status"] = body["status"].clone();
                    stored
                } else {
                    body
                };
                Ok::<_, std::convert::Infallible>(
                    http::Response::builder()
                        .status(200)
                        .header("content-type", "application/json")
                        .body(Body::from(serde_json::to_vec(&payload).unwrap()))
                        .unwrap(),
                )
            }
        });
        let action = reconcile(
            Arc::new(app.clone()),
            make_context(Client::new(service, "shop")),
        )
        .await
        .expect("delete gate creates plan");
        assert_eq!(action, Action::requeue(Duration::from_secs(10)));
        let created_plan = {
            let calls = recorded.lock().expect("log");
            let created_plan = calls
                .iter()
                .find(|(m, p, _)| m == "PATCH" && p.contains("/migrationplans/"))
                .map(|(_, _, b)| b.clone())
                .expect("expected delete MigrationPlan apply");
            assert_eq!(
                created_plan["spec"]["trigger"]["type"],
                "application-delete"
            );
            assert!(
                created_plan.pointer("/metadata/ownerReferences").is_none(),
                "delete plan must have no ownerReferences: {created_plan:#?}"
            );
            created_plan
        };

        // Pass 2: plan completed -> deletes plan and strips finalizer.
        let mut completed_plan = created_plan;
        completed_plan["status"] = json!({ "phase": "completed" });
        let recorded2 = Arc::new(Mutex::new(Vec::<(String, String, Value)>::new()));
        let sink2 = recorded2.clone();
        let service2 = tower::service_fn(move |req: http::Request<Body>| {
            let sink = sink2.clone();
            let cp = completed_plan.clone();
            async move {
                let method = req.method().to_string();
                let path = req.uri().path().to_string();
                let bytes = req.into_body().collect_bytes().await.expect("body");
                let body: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
                sink.lock()
                    .expect("log")
                    .push((method.clone(), path.clone(), body.clone()));
                let payload = if method == "GET" && path.ends_with("/migrationplans") {
                    json!({ "apiVersion": "apprafter.io/v1alpha1", "kind": "MigrationPlanList", "items": [cp] })
                } else if method == "DELETE" {
                    json!({ "apiVersion": "v1", "kind": "Status", "status": "Success" })
                } else {
                    body
                };
                Ok::<_, std::convert::Infallible>(
                    http::Response::builder()
                        .status(200)
                        .header("content-type", "application/json")
                        .body(Body::from(serde_json::to_vec(&payload).unwrap()))
                        .unwrap(),
                )
            }
        });
        let action2 = reconcile(Arc::new(app), make_context(Client::new(service2, "shop")))
            .await
            .expect("completed delete plan releases finalizer");
        assert_eq!(action2, Action::await_change());
        let calls2 = recorded2.lock().expect("log");
        assert!(calls2
            .iter()
            .any(|(m, p, _)| m == "DELETE" && p.contains("/migrationplans/")));
        assert!(calls2.iter().any(|(m, p, b)| {
            m == "PATCH"
                && p.ends_with("/applications/web")
                && b.pointer("/metadata/finalizers") == Some(&json!([]))
        }));
    }

    #[tokio::test]
    async fn cross_app_and_legacy_retained_claim_gate_even_without_baseline_and_stamp_on_consume() {
        let mut app = Application::new(
            "web",
            ApplicationSpec {
                base: Some(ApplicationBaseSpec {
                    image: Some("ghcr.io/acme/web:1.0".into()),
                    needs: Some(Needs {
                        pg: Some(OneOrMany::One(operator_core::ServiceNeed::default())),
                        ..Default::default()
                    }),
                    ..Default::default()
                }),
                ..Default::default()
            },
        );
        app.metadata.namespace = Some("shop".into());
        app.metadata.uid = Some("new-app-uid".into());
        app.metadata.finalizers = Some(vec![APPLICATION_DELETE_FINALIZER.to_string()]);
        let app_json = serde_json::to_value(&app).unwrap();
        let rc_json = json!({
            "apiVersion": "apprafter.io/v1alpha1",
            "kind": "RetainedClaim",
            "metadata": {
                "name": "claim-shop-web-pg",
                "namespace": "apprafter-system",
                "uid": "rc-uid-legacy-1"
            },
            "spec": {
                "claimRef": { "name": "web-pg", "namespace": "shop" },
                "provider": "pg-integrated",
                "backend": "cloudnative-pg",
                "retainUntil": "2027-01-01T00:00:00Z"
            }
        });

        // Pass 1: legacy snapshot (no ownerAppUid) + no baseline -> creates retained-claim-adopt plan.
        let recorded = Arc::new(Mutex::new(Vec::<(String, String, Value)>::new()));
        let sink = recorded.clone();
        let app_ref = app_json.clone();
        let rc_ref = rc_json.clone();
        let service = tower::service_fn(move |req: http::Request<Body>| {
            let sink = sink.clone();
            let app_ref = app_ref.clone();
            let rc_ref = rc_ref.clone();
            async move {
                let method = req.method().to_string();
                let path = req.uri().path().to_string();
                let bytes = req.into_body().collect_bytes().await.expect("body");
                let body: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
                sink.lock()
                    .expect("log")
                    .push((method.clone(), path.clone(), body.clone()));
                let payload = if method == "GET" && path.ends_with("/migrationplans") {
                    json!({ "apiVersion": "apprafter.io/v1alpha1", "kind": "MigrationPlanList", "items": [] })
                } else if method == "GET" && path.ends_with("/retainedclaims/claim-shop-web-pg") {
                    rc_ref
                } else if method == "PATCH" && path.ends_with("/status") {
                    let mut stored = app_ref;
                    stored["status"] = body["status"].clone();
                    stored
                } else {
                    body
                };
                Ok::<_, std::convert::Infallible>(
                    http::Response::builder()
                        .status(200)
                        .header("content-type", "application/json")
                        .body(Body::from(serde_json::to_vec(&payload).unwrap()))
                        .unwrap(),
                )
            }
        });
        reconcile(
            Arc::new(app.clone()),
            make_context(Client::new(service, "shop")),
        )
        .await
        .expect("legacy RetainedClaim triggers adoption gate");
        let adopt_plan = {
            let calls = recorded.lock().expect("log");
            let adopt_plan = calls
                .iter()
                .find(|(m, p, _)| m == "PATCH" && p.contains("/migrationplans/"))
                .map(|(_, _, b)| b.clone())
                .expect("expected retained-claim-adopt MigrationPlan");
            assert_eq!(
                adopt_plan["spec"]["trigger"]["type"],
                "retained-claim-adopt"
            );
            adopt_plan
        };

        // Pass 2: plan completed -> stamps ANN_ADOPTED_RETAINED_CLAIM_UID on generated ResourceClaim.
        let mut completed_plan = adopt_plan;
        completed_plan["status"] = json!({ "phase": "completed" });
        let recorded2 = Arc::new(Mutex::new(Vec::<(String, String, Value)>::new()));
        let sink2 = recorded2.clone();
        let app_ref2 = app_json;
        let rc_ref2 = rc_json;
        let service2 = tower::service_fn(move |req: http::Request<Body>| {
            let sink = sink2.clone();
            let app_ref = app_ref2.clone();
            let rc_ref = rc_ref2.clone();
            let cp = completed_plan.clone();
            async move {
                let method = req.method().to_string();
                let path = req.uri().path().to_string();
                let bytes = req.into_body().collect_bytes().await.expect("body");
                let body: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
                sink.lock()
                    .expect("log")
                    .push((method.clone(), path.clone(), body.clone()));
                let payload = if method == "GET" && path.ends_with("/migrationplans") {
                    json!({ "apiVersion": "apprafter.io/v1alpha1", "kind": "MigrationPlanList", "items": [cp] })
                } else if method == "GET" && path.ends_with("/retainedclaims/claim-shop-web-pg") {
                    rc_ref
                } else if method == "GET" && path.ends_with("/resourceclaims") {
                    json!({ "apiVersion": "apprafter.io/v1alpha1", "kind": "ResourceClaimList", "items": [] })
                } else if method == "GET" && path.ends_with("/resourceclaims/web-pg") {
                    json!({
                        "apiVersion": "apprafter.io/v1alpha1",
                        "kind": "ResourceClaim",
                        "metadata": { "name": "web-pg", "namespace": "shop" },
                        "spec": { "type": "pg" },
                        "status": { "ready": false }
                    })
                } else if method == "PATCH" && path.ends_with("/status") {
                    let mut stored = app_ref;
                    stored["status"] = body["status"].clone();
                    stored
                } else {
                    body
                };
                Ok::<_, std::convert::Infallible>(
                    http::Response::builder()
                        .status(200)
                        .header("content-type", "application/json")
                        .body(Body::from(serde_json::to_vec(&payload).unwrap()))
                        .unwrap(),
                )
            }
        });
        reconcile(Arc::new(app), make_context(Client::new(service2, "shop")))
            .await
            .expect("completed adoption plan stamps ResourceClaim");
        let calls2 = recorded2.lock().expect("log");
        let claim_patch = calls2
            .iter()
            .find(|(m, p, _)| m == "PATCH" && p.ends_with("/resourceclaims/web-pg"))
            .map(|(_, _, b)| b.clone())
            .expect("expected ResourceClaim apply");
        assert_eq!(
            claim_patch
                .pointer("/metadata/annotations")
                .and_then(|a| a.get(ANN_ADOPTED_RETAINED_CLAIM_UID)),
            Some(&json!("rc-uid-legacy-1"))
        );
    }

    #[test]
    fn claim_credentials_hash_omits_gen_zero_and_hashes_rotated_claims() {
        let mut c0 = ResourceClaim::new(
            "web-pg",
            operator_core::ResourceClaimSpec {
                type_: "pg".into(),
                ..Default::default()
            },
        );
        assert_eq!(claim_credentials_hash(&[c0.clone()]), None);

        c0.status = Some(operator_core::ResourceClaimStatus {
            credentials: Some(operator_core::ClaimCredentialsStatus {
                generation: Some(0),
                ..Default::default()
            }),
            ..Default::default()
        });
        assert_eq!(claim_credentials_hash(&[c0.clone()]), None);

        c0.status = Some(operator_core::ResourceClaimStatus {
            credentials: Some(operator_core::ClaimCredentialsStatus {
                generation: Some(1),
                ..Default::default()
            }),
            ..Default::default()
        });
        let h1 = claim_credentials_hash(&[c0.clone()]).expect("hash for gen 1");
        assert_eq!(h1.len(), 16);
        assert_eq!(claim_credentials_hash(&[c0]), Some(h1));
    }
}
