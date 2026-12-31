// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! Reconcile loop for the `ResourceClaim` provisioner (Phase 2.4c).
//!
//! The I/O orchestration is thin; the decision points are pure functions
//! (`should_provision`, the `Backend` dispatch, `ready_condition`,
//! `connection_secret_object`) unit-tested without a cluster. The actual
//! lazy-Cluster / role / database / Secret apply path is exercised by the
//! gated real-cluster smoke (`tests/cluster_smoke_test.rs`) and the 2.4g
//! manual walk.
//!
//! ## SSA field-manager split (CRITICAL)
//!
//! The status patch this controller sends contains ONLY `status.ready`,
//! `status.connectionSecretRef`, and the `Ready` condition, under field
//! manager [`crate::FIELD_MANAGER`]. It NEVER includes `status.provider`
//! or a `Scheduled` condition — those are owned by the scheduler, and
//! patching them would make the two controllers fight.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::Duration;

use base64::Engine as _;
use k8s_openapi::api::apps::v1::StatefulSet;
use kube::api::{Api, ApiResource, DeleteParams, DynamicObject, Patch, PatchParams, PostParams};
use kube::core::GroupVersionKind;
use kube::runtime::controller::Action;
use kube::{Client, Resource as _, ResourceExt};
use rand::distr::Alphanumeric;
use rand::Rng;
use serde_json::{json, Value};
use tracing::{debug, info, warn};

use operator_core::{
    ClaimStreamInventory, ResourceClaim, ResourceClaimCondition, RetainedClaim, ServiceProvider,
    SharedVolume,
};

use crate::cnpg;
use crate::disk;
use crate::dragonfly;
use crate::grace;
use crate::nats;
use crate::nats_accounts;
use crate::{
    Context, ReconcileError, FIELD_MANAGER, JETSTREAM_FIELD_MANAGER, KIND, PROVISIONER_FINALIZER,
};

/// Condition type this controller owns. The scheduler owns `Scheduled`;
/// this controller owns ONLY `Ready`.
const COND_READY: &str = "Ready";

/// Namespace the finalizer snapshots a deleted claim's `RetainedClaim`
/// into. A platform namespace that outlives tenant namespaces, so the
/// 7-day-grace GC always fires even if the app's own namespace is torn
/// down (Phase 2.4f, decision 1). The lineage is preserved in
/// `spec.claimRef`.
pub(crate) const RETAINED_CLAIM_NAMESPACE: &str = "apprafter-system";

/// CNPG cluster + namespace the finalizer snapshot falls back to when
/// the matched provider config is missing them. Mirrors the
/// provisioning defaults so a snapshot never stalls on a config miss.
pub(crate) const DEFAULT_CNPG_CLUSTER: &str = "platform-postgres";
pub(crate) const DEFAULT_CNPG_NAMESPACE: &str = "cnpg-system";

/// Condition type the scheduler writes — read-only here.
const COND_SCHEDULED: &str = "Scheduled";

/// Length of the generated role password (alphanumeric).
const PASSWORD_LEN: usize = 32;

/// StorageClass the disk backend falls back to when the matched
/// `disk-local` ServiceProvider config omits `/storageClass`. `local-path`
/// is the StorageClass that ships on the launch tier (k3s/kind), 2.6b.
const DEFAULT_DISK_STORAGE_CLASS: &str = "local-path";

/// `Ready=False` reason a `shared-disk` reference-claim publishes while the
/// referenced `SharedVolume` is absent or not yet `status.ready` (2.6c).
const REASON_AWAITING_SHARED_VOLUME: &str = "AwaitingSharedVolume";

/// `Ready=False` reason while a dragonfly claim or shared cache is waiting for
/// a `$N` of its own (WI-402). Self-clearing — the `Awaiting` prefix the Argo
/// CD health scripts read as Progressing. A shared cache carries it from its
/// allocation checkpoint until it has checked and flushed that number; a claim
/// or shared cache carries it after releasing a number it found someone else
/// holding (named in the message), until its next pass allocates another.
pub(crate) const REASON_AWAITING_KEYSPACE: &str = "AwaitingKeyspace";

/// `Ready=False` reason when a persistent reattach finds the `$N` that holds
/// its retained data also held by something else (WI-402) — a claim, a
/// retention snapshot or a shared database, named in the message. The
/// allocator reserves every holder it can see, so this follows a write it
/// could not see: a reconcile dropped mid-request whose allocation committed
/// late. The claim keeps its number, since that number IS its retained data,
/// and stays not ready until a person resolves the overlap; nothing is flushed
/// and no ACL user is created on it.
pub(crate) const REASON_DBNUM_CONFLICT: &str = "DbnumConflict";

/// How many times to retry the read-modify-write of the shared Cluster's
/// unkeyed `spec.managed.roles` list when the GET→replace races another
/// claim's provisioner pass (HTTP 409 Conflict).
const ROLE_RMW_RETRIES: usize = 5;

/// How long the decorative refresh on a READY claim's 60s gate may run, as a
/// whole (WI-400).
///
/// The refresh — the database-size scrape, the kubelet volume sample, the
/// jetstream inventory — is best-effort by contract: every step swallows its
/// own failure. Its proxied reads carry their own bounds
/// (`operator_core::promscrape::SCRAPE_TIMEOUT` and
/// `operator_core::capacity::FETCH_TIMEOUT`, 15s each), but the plain apiserver
/// reads around them (the Node LIST, the CNPG `Cluster` GET) are bounded only
/// by the client's 295s per-read timeout. Without this budget one of those
/// would run the pass into the 120s reconcile deadline, which would turn "skip
/// the figure this tick" into a timed-out reconcile, a Warning Event and a
/// backoff on a claim that is fine.
///
/// 40s, so that the inner bounds fire first. A never-measured disk claim on a
/// hung kubelet samples twice, two Node LISTs and two fetches at
/// `FETCH_TIMEOUT`, before its own "disk usage has never been measured"
/// warning, which names the node. A pg size miss re-scrapes once, two scrapes
/// at `SCRAPE_TIMEOUT`. Each comes to just over 30s, so a 30s budget would cut
/// them on every pass and replace that warning with this one. 40s is a third
/// of the deadline. Healthy, the refresh costs milliseconds, because both
/// proxied reads are TTL-cached. A cut costs nothing durable: the size,
/// capacity and inventory writes it can interrupt use their own field managers
/// and are idempotent, and a cut stream sweep resumes next tick.
const READY_REFRESH_BUDGET: Duration = Duration::from_secs(40);

/// How long `provision_disk` and `provision_shared_disk` wait for the
/// best-effort volume sample (WI-400).
///
/// The sample runs BEFORE the terminal status write. Without a bound, a hung
/// Node LIST held that write for up to the client's 295s read timeout, and
/// under the 120s reconcile deadline it would cut the write entirely, leaving
/// the claim unready on every pass for want of a decorative figure.
///
/// 20s, above `operator_core::capacity::FETCH_TIMEOUT` (15s): a hung kubelet is
/// ended by that bound first, with a warning naming the node, so this one
/// fires only for a hung Node LIST. A healthy sample is a Node LIST plus one
/// cached Summary.
const PROVISION_SAMPLE_BOUND: Duration = Duration::from_secs(20);

// ---------------------------------------------------------------------------
// NATS / jetstream (2.5d, ADR 0061)
// ---------------------------------------------------------------------------

/// Namespace + name of the singleton `PlatformStack` CR — the CLI's own
/// `PLATFORMSTACK_NAMESPACE` / `PLATFORMSTACK_NAME`
/// (`cli/platform-cli/src/commands/platform.rs`) confirm both; duplicated
/// here rather than shared because the CLI and operator are separate Cargo
/// workspaces with no common dependency for it.
const PLATFORMSTACK_NAMESPACE: &str = "apprafter-system";
const PLATFORMSTACK_NAME: &str = "default";

/// Fallback `nats-system` namespace when the matched ServiceProvider's
/// `config.namespace` is absent — the `jetstream-integrated` seed
/// (`service_providers.cue`) always sets it explicitly today, but every
/// other backend in this file (`DEFAULT_DISK_STORAGE_CLASS`,
/// `DEFAULT_CNPG_CLUSTER`/`DEFAULT_CNPG_NAMESPACE`) reads its platform
/// location FROM the provider config with a documented fallback rather
/// than a bare hardcode, and there is no reason for jetstream to be the
/// one exception.
pub(crate) const DEFAULT_NATS_SYSTEM_NAMESPACE: &str = "nats-system";

/// The `nats` Helm chart's StatefulSet resource name — confirmed by
/// rendering the exact pinned chart (`helm template nats nats/nats
/// --version 2.14.6`, `component_nats.cue`'s own version) rather than
/// assumed: the chart names the StatefulSet after the Helm RELEASE name,
/// which is `nats` (matches `_components.nats.name` in
/// `component_nats.cue`, and every other component in this codebase's
/// Argo CD wiring uses the component name as the release name).
pub(crate) const NATS_STATEFULSET_NAME: &str = "nats";

/// Minimum cooldown between self-heal `nats-0` pod restarts when working
/// around the upstream nats-server SIGHUP removed-account memory leak
/// (`scripts/upstream-pins.json#image-nats`).
const NATS_RECLAIM_RESTART_COOLDOWN: Duration = Duration::from_secs(120);

/// Client-facing (non-headless) NATS Service port — the `nats` chart's
/// `service.yaml` `port: 4222`, confirmed the same way as
/// [`NATS_STATEFULSET_NAME`].
pub(crate) const NATS_CLIENT_PORT: u16 = 4222;

/// The accounts fragment Secret's name AND its one key — both fixed by
/// `component_nats.cue`'s own `podTemplate.patch` (`secretName:
/// "nats-accounts"`) and `config.merge`'s `"accounts$include":
/// "./accounts-secret/accounts.conf"` (the chart mounts the Secret's data
/// keys as files, so the key name IS the filename `include` names).
const NATS_ACCOUNTS_SECRET_NAME: &str = "nats-accounts";
const NATS_ACCOUNTS_SECRET_KEY: &str = "accounts.conf";

/// Bidirectional stamp on the `PlatformStack` — "the provisioner and a
/// human operator write the same override key. Stamp on enable, clear in
/// the same patch on disable, and never disable while it is absent — an
/// operator who turned NATS on by hand keeps it." (2.5d Task 6). The exact
/// key AND that description come straight from ADR 0061 §1 ("Deployment"):
/// "The provisioner stamps `PlatformStack` with
/// `apprafter.io/nats-auto-enabled: \"true\"` when it enables the
/// component, and disables again only while that annotation is present,
/// clearing it in the same patch." No `.rs` file anywhere under
/// `operator/` implements it yet, though (checked before writing this) —
/// the ADR specifies the CONTRACT, this is its first implementation.
const NATS_AUTO_ENABLED_ANNOTATION: &str = "apprafter.io/nats-auto-enabled";

const REASON_AWAITING_NATS_COMPONENT: &str = "AwaitingNatsComponent";
const REASON_AWAITING_NATS_READY: &str = "AwaitingNatsUserReady";
/// 2.5e Task 3: the jetstream.nats.io CRDs (the `nack` component) have
/// not synced yet — applying a Stream/Consumer CR before they are
/// Established returns `NoKindMatch`. Transient, the same shape as
/// [`REASON_AWAITING_NATS_COMPONENT`]: nack's own sync-wave (-5, same as
/// the server) means this should resolve within the same bootstrap
/// window, not linger.
///
/// 2.5d part 2 shipped `REASON_AWAITING_STREAM_CREATION` here — "the
/// platform cannot yet build what you declared" — as a placeholder for
/// exactly this gap. That reason is NOT retired (see it below); this one
/// is narrower and separate.
const REASON_AWAITING_NACK_CRDS: &str = "AwaitingNackCrds";

/// A claim DECLARED streams/consumers, the provisioner has applied their
/// NACK CRs, and NACK has not reported them `Ready` yet (2.5d part-2
/// closure, restored in 2.5e).
///
/// **This guard was deleted once and had to come back, so its reason is
/// recorded here rather than in a commit message.** Commit `5ad748f`
/// added it because deploying an application whose declared streams do
/// not exist is worse than not deploying it at all: with
/// `dynamicStreams: false` the application cannot self-heal, and it fails
/// at runtime with JetStream errors that name nothing about the real
/// cause. The 2.5e plan then instructed deleting the guard, on the
/// premise that 2.5e makes streams real. 2.5e's first walk did not — NACK
/// was locked out of NATS entirely, for want of `--crd-connect` (see
/// `component_nack.cue`) — and the guard had already been deleted, so
/// the walk recorded
/// `part3[1] PASS` (the claim reached `Ready=True`) beside
/// `part3[2] FAIL` (its stream did not exist). That is precisely the
/// status lie the guard exists to prevent, reintroduced by the change
/// that intended to make it unnecessary.
///
/// What came back is NOT the 2.5d placeholder. That one was
/// `streams.is_empty()` — "a declared stream is never deliverable" —
/// which was honest while nothing created streams and would now wedge
/// every declaring claim at `Ready=False` forever. The restored guard
/// asks the real question instead: has NACK reported every one of THIS
/// claim's applied `Stream`/`Consumer` objects `Ready=True`? It therefore
/// never needs deleting again — it goes green on its own the moment the
/// streams genuinely exist, and red on its own the moment they stop.
const REASON_AWAITING_STREAM_CREATION: &str = "AwaitingStreamCreation";

/// `Ready=False` reason when the namespace account cannot fit this
/// claim's declared streams (2.5f, ADR 0061 §6).
///
/// A separate reason from [`REASON_AWAITING_STREAM_CREATION`], not a
/// variant of it, because the two call for opposite responses: that one
/// resolves itself (wait for NACK), this one never does (edit the
/// manifest or the namespace's `size`). Collapsing them would tell an
/// operator to wait for something that is not coming.
///
/// The claim is held UNREADY here rather than merely annotated, because
/// the pre-flight has REFUSED to apply the `Stream` CR — and a claim that
/// went `Ready=True` with a stream nobody created is the exact status lie
/// [`REASON_AWAITING_STREAM_CREATION`]'s own doc records at length.
const REASON_JETSTREAM_QUOTA_EXCEEDED: &str = "QuotaExceeded";

/// `Ready=False` reason when the CLUSTER is out of JetStream memory
/// budget: every namespace account reserves `max_mem` on the one shared
/// server ([`nats_accounts`]'s `account_max_mem_bytes`), and their sum has
/// to fit `component_nats.cue`'s `memoryStore.maxSize`
/// ([`NATS_MEMORY_BUDGET_BYTES_FALLBACK`]).
///
/// Distinct from [`REASON_JETSTREAM_QUOTA_EXCEEDED`], which is about ONE
/// account's FILE quota against ITS OWN declared streams. This one is
/// about every namespace's memory reservation against a server-wide
/// ceiling, so the claim carrying it need not be the claim that pushed
/// the cluster over — the remedy is to remove a jetstream namespace or
/// move to a tier with a larger server, not to edit this manifest's
/// `maxBytes`. Telling an operator to shrink a stream that is not the
/// problem is exactly the wrong-diagnosis failure this whole change is
/// about.
///
/// ONE reason for both gates that can produce the state (the render
/// refusal, and the residual live-server probe below) rather than two:
/// they are the same fact about the cluster, caught at different
/// distances from the server, and an operator's next action is identical.
/// The MESSAGE says which one spoke.
const REASON_NATS_MEMORY_BUDGET: &str = "NatsMemoryBudgetExceeded";

/// `Ready=False` reason when the CLUSTER is out of JetStream FILE
/// storage budget: every namespace account promises `max_file` out of the
/// one shared server's JetStream volume, and their sum has to fit
/// `component_nats.cue`'s `fileStore.pvc.size`
/// ([`NATS_GLOBAL_BUDGET_BYTES_FALLBACK`]).
///
/// The sibling of [`REASON_NATS_MEMORY_BUDGET`], and deliberately NOT the
/// same string. The refusal itself is older than that one (2.5d Task 8b)
/// and shipped without any condition at all, surfacing only as a
/// `Provisioning` error in the controller's log while the claim kept
/// whatever reason it last had and never went ready. Once the memory axis
/// started saying so, that silence became actively misleading rather than
/// merely incomplete: an operator who has learned that an over-budget
/// cluster announces itself reads a quiet claim as a different problem.
///
/// Two reasons rather than one shared "budget exceeded" because the
/// remedies differ. Memory is floored per namespace
/// ([`nats_accounts`]'s `ACCOUNT_MAX_MEM_FLOOR_BYTES`), so shrinking a
/// declaration often cannot free any; file storage is the summed,
/// ceiling-clamped `size` of the live claims, so lowering one genuinely
/// does. A single reason could only ever recommend one of the two.
///
/// Also distinct from [`REASON_JETSTREAM_QUOTA_EXCEEDED`], which is ONE
/// account's own declared streams against ITS OWN quota. This one is
/// cluster-wide, so — exactly as on the memory axis — the claim carrying
/// it need not be the claim that pushed the cluster over.
const REASON_NATS_STORAGE_BUDGET: &str = "NatsStorageBudgetExceeded";

/// Reporter identity stamped onto every Kubernetes Event this controller
/// publishes (2.5f — the `ForeignSubjectCapture` event ADR 0061 §5 pairs
/// with the condition). Visible in `kubectl describe resourceclaim` under
/// Events. Distinct from the scheduler's own reporter so the two
/// controllers' events are never confused for each other.
const EVENT_REPORTER_CONTROLLER: &str = "apprafter-resourceclaim-provisioner";

/// How stale an observed inventory may get before it is rewritten even
/// though nothing in it changed (2.5f).
///
/// Every status write bumps `resourceVersion` and wakes this controller
/// again, so an unconditional stamp on each 60s resync would be a write
/// loop — the same hazard `size_write_is_worth_it` exists for. Content is
/// therefore the trigger, and this is only the backstop that keeps
/// `observedAt` from reading as ancient on a healthy, unchanging account.
const JETSTREAM_INVENTORY_MAX_AGE: jiff::SignedDuration = jiff::SignedDuration::from_hours(1);

/// Fallback platform-wide `max_file` budget for
/// [`nats_accounts::render_accounts_file`]'s `global_budget_bytes`
/// parameter (2.5d Task 8b, already shipped) — **a finding, not part of
/// the Task 6/9/10/11 brief**: `service_providers.cue`'s own comment on
/// `jetstream-integrated`'s `ceilingBytes` says outright "nothing enforces
/// a platform-wide total today; that is a follow-up for ... a later CUE
/// task" — the seed has NO `config.globalBudgetBytes` key, yet
/// `render_accounts_file` requires a value unconditionally (it does not
/// take an `Option`). Rather than inventing an arbitrary number, or
/// passing `u64::MAX` (which would silently defeat Task 8b's whole
/// check), this is the ACTUAL physical disk every namespace's `max_file`
/// promise is carved out of: `component_nats.cue`'s
/// `config.jetstream.fileStore.pvc.size: "5Gi"` — the one real,
/// already-committed platform fact available until the seed grows its own
/// key. Flagged, not solved, the same way that CUE file flags its own
/// gap between the per-account memory floor and the server-wide memory
/// ceiling.
const NATS_GLOBAL_BUDGET_BYTES_FALLBACK: u64 = 5 * 1024 * 1024 * 1024; // 5Gi

/// Fallback server-wide JetStream MEMORY budget for
/// [`nats_accounts::render_accounts_file`]'s `memory_budget_bytes`
/// parameter — a fallback of exactly the same kind as
/// [`NATS_GLOBAL_BUDGET_BYTES_FALLBACK`] above, and for the same reason:
/// the `jetstream-integrated` seed has no `config.memoryBudgetBytes` key
/// to read, so this is the ACTUAL already-committed chart fact every
/// account's `max_mem` promise is carved out of —
/// `component_nats.cue`'s `config.jetstream.memoryStore.maxSize: "192Mi"`
/// — until that seed grows its own key and this becomes tier-aware.
///
/// Restating a chart number in Rust is how the enforcement silently
/// starts guarding the wrong ceiling, so BOTH constants are gated against
/// their source by `the_nats_budget_constants_match_component_nats_cue`
/// in this module's tests, which reads `component_nats.cue` itself.
const NATS_MEMORY_BUDGET_BYTES_FALLBACK: u64 = 192 * 1024 * 1024; // 192Mi

// ---------------------------------------------------------------------------
// Backend dispatch
// ---------------------------------------------------------------------------

/// The provisioning backends this controller knows how to drive.
/// `cloudnative-pg` (2.4), `dragonfly` (2.6), `disk` (2.6b), and `nats`
/// (2.5d) are wired.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Backend {
    Cloudnativepg,
    Dragonfly,
    Disk,
    /// Reference arm (2.6c): a `shared-disk` claim BINDS to an existing
    /// `SharedVolume`'s PVC. It provisions nothing and owns no backing, so
    /// it never snapshots a `RetainedClaim`.
    SharedDisk,
    /// `needs.jetstream` (2.5, ADR 0061). Unlike every other backend here,
    /// the underlying component starts OFF (`component_nats.cue`'s own
    /// `enabled: false`) and is turned on by the FIRST matched claim — see
    /// `provision_nats`.
    Nats,
}

impl Backend {
    /// Map a `ServiceProvider.spec.backend` string to a known backend.
    /// Unknown backends return `None` (a future controller may handle
    /// them; this one requeues).
    pub fn from_spec_backend(backend: &str) -> Option<Self> {
        match backend {
            "cloudnative-pg" => Some(Backend::Cloudnativepg),
            "dragonfly" => Some(Backend::Dragonfly),
            "disk" => Some(Backend::Disk),
            "shared-disk" => Some(Backend::SharedDisk),
            "nats" => Some(Backend::Nats),
            _ => None,
        }
    }
}

// ---------------------------------------------------------------------------
// Public reconcile + error_policy
// ---------------------------------------------------------------------------

/// How long one claim pass may run before it is abandoned (WI-400,
/// GOTCHA-51).
///
/// The claim controller runs at `concurrency(1)`, which the dbnum allocator
/// needs, so kube-runtime holds EVERY claim's triggers while one pass is in
/// flight. Without a deadline one hung apiserver read froze provisioning,
/// finalizer release and the 60s ready refresh cluster-wide for up to the
/// client's 295s per-read timeout, and for longer when the read kept
/// trickling.
///
/// No pass waits in-reconcile, because every wait is a requeue. The slowest
/// legitimate passes are these. `provision_nats` with every NATS bound hit
/// takes about 25s, plus 10s per capture delete. A disk provision whose
/// volume sample runs to `PROVISION_SAMPLE_BOUND` takes 20s. An owned CNPG
/// provision behind a Postgres server that is slow but answering is the
/// worst: its extension probe makes one call per declared extension, each
/// capped at `pg_client::CALL_TIMEOUT` (45s), so 45s × declared extensions
/// on top of a handful of apiserver round trips. 120s holds two extensions
/// at that cap. A third at the cap is cut, and the cut is safe: the terminal
/// status write comes after the probe, so the claim simply stays unready and
/// the next pass re-applies every object with a fresh role password. 120s
/// also ends an accepted-and-never-answered request about 2.5x sooner than
/// the read timeout. The decorative reads cannot reach it: see
/// `READY_REFRESH_BUDGET` and `PROVISION_SAMPLE_BOUND`.
pub const RECONCILE_DEADLINE: Duration = Duration::from_secs(120);

/// [`reconcile`] under [`RECONCILE_DEADLINE`] — what [`crate::run`] hands
/// kube-runtime, never the unbounded reconcile.
///
/// A timed-out pass writes NOTHING to the claim. The provisioner owns the
/// claim's status under [`FIELD_MANAGER`] with full-body SSA, so a
/// `Ready=False` body would prune `instance`/`dbnum`/`connectionSecretRef`
/// (freeing a `$N` whose ACL user is still pinned to it), and `ready=false`
/// on a live claim would make it provision again — a `FLUSHDB` on a
/// Dragonfly tenant, a password rotation under a running app. What it does
/// instead:
///
/// - the error reaches [`error_policy`], which warns, counts
///   `apprafter_reconcile_timeouts_total{kind="ResourceClaim"}` and backs off;
/// - a Warning Event with reason `ReconcileTimedOut` lands on the claim;
/// - the ACL resync loop is poked, because a pass cut after its terminal
///   status committed never reached its own `acl_dirty.notify_one()` — a
///   bare poke is always safe, the loop re-derives from a fresh LIST.
///
/// Dropping the pass also drops any `Context::dbnum_alloc` guard it held,
/// while a checkpoint write it sent may still commit. What covers that is the
/// re-read of every `$N` holder before each `FLUSHDB` (WI-402), not this
/// wrapper.
pub async fn reconcile_with_deadline(
    claim: Arc<ResourceClaim>,
    ctx: Arc<Context>,
) -> Result<Action, ReconcileError> {
    let outcome =
        operator_core::deadline::within(RECONCILE_DEADLINE, reconcile(claim.clone(), ctx.clone()))
            .await;
    if let Err(ReconcileError::TimedOut(timed_out)) = &outcome {
        ctx.acl_dirty.notify_one();
        operator_core::deadline_event::publish(
            &ctx.client,
            crate::REPORTER_CONTROLLER,
            claim.object_ref(&()),
            KIND,
            *timed_out,
        )
        .await;
    }
    outcome
}

/// Reconcile a single `ResourceClaim`:
///
/// 1. On delete (`deletion_timestamp` set) → snapshot the claim into an
///    immutable `RetainedClaim` in `apprafter-system` (retainUntil =
///    deletion + 7d) BEFORE dropping the provisioner finalizer, then
///    await change. The 7-day-grace GC controller drops the role/DB/
///    Secret later. The connection Secret cascades via its ownerRef.
/// 2. Ensure the provisioner finalizer is present so deletes are seen.
/// 3. If the scheduler hasn't marked the claim `Scheduled=True` with a
///    provider yet (or it's already `ready`) → requeue 60s.
/// 4. Read the matched `ServiceProvider` and dispatch on `spec.backend`.
/// 5. For `cloudnative-pg`: lazy-apply the shared Cluster, generate a
///    role + password, RMW the Cluster's managed roles, apply the
///    Database + the connection Secret, and write
///    `status.ready` / `status.connectionSecretRef` / `Ready=True`.
pub async fn reconcile(
    claim: Arc<ResourceClaim>,
    ctx: Arc<Context>,
) -> Result<Action, ReconcileError> {
    let ns = claim.namespace().unwrap_or_default();
    let name = claim.name_any();
    let _timer = ctx
        .metrics
        .reconcile_duration
        .with_label_values(&[KIND])
        .start_timer();
    let recent_rate = ctx
        .metrics
        .record_reconcile_object(KIND, &ns, &name, jiff::Timestamp::now());
    if recent_rate > operator_core::metrics::RECONCILE_SPIN_THRESHOLD_PER_MIN
        && (recent_rate == operator_core::metrics::RECONCILE_SPIN_THRESHOLD_PER_MIN + 1
            || recent_rate.is_multiple_of(20))
    {
        warn!(
            %name, %ns,
            reconciles_per_min = recent_rate,
            "high reconcile frequency detected on ResourceClaim (provisioner)"
        );
    }

    // 1. Deletion → snapshot a RetainedClaim, THEN un-finalize (2.4f).
    let finalizers = claim.metadata.finalizers.clone().unwrap_or_default();
    if claim.metadata.deletion_timestamp.is_some() {
        if finalizers.iter().any(|f| f == PROVISIONER_FINALIZER) {
            // Crash-safe order: snapshot FIRST (an idempotent SSA-apply
            // of a deterministic-named object — a crash before
            // un-finalizing simply re-applies the byte-identical
            // RetainedClaim on the next reconcile), THEN drop the
            // finalizer. The snapshot is the GC's only handle on the
            // retained role/DB/Secret, so it MUST exist before the
            // finalizer (and thus the only delete observation) is gone.
            // 2.5e Task 3: a jetstream claim's own declared Stream/
            // Consumer CRs have no ownerReference (cross-namespace,
            // Kubernetes forbids one) — delete them explicitly, before
            // the snapshot+finalizer-drop below, same crash-safety
            // reasoning ("must exist/complete before the only delete
            // observation is gone").
            if claim.spec.type_ == "jetstream" {
                delete_nats_declared_objects(&ctx, &claim, &ns).await?;
            }
            // 2.29 (ADR 0066 §6). A consumer of a SHARED database owns no
            // backing and must not be snapshotted — but it does own one thing
            // that has to go: its credential.
            //
            // Two failures if this is skipped, and the second is the one that
            // matters. The snapshot would carry the CNPG shape derived from
            // the claim's own coordinates — a role and a database this
            // consumer never owned — and the grace-GC would later try to drop
            // them. And the consumer's role would simply stay on the server
            // with its password intact, so "revocation is per application"
            // would be false: the Secret cascades out of the cluster while
            // the login it held keeps working against the shared data.
            if claim.spec.shared_ref.is_some() {
                // WI-400: a revoke the server cancelled on a lock keeps the
                // finalizer for another try; releasing it would leave the
                // consumer's login behind (`REVOKE_LOCK_PATIENCE`).
                if crate::shared_database::revoke_consumer(&ctx, &claim, &ns, &name).await
                    == crate::shared_database::Revocation::RetryAfterLock
                {
                    return Ok(Action::requeue(crate::shared_database::REVOKE_LOCK_RETRY));
                }
                info!(
                    %name, %ns,
                    "shared-database consumer deleted — credential revoked, no RetainedClaim snapshot"
                );
                set_finalizers(&ctx.client, &ns, &name, without_finalizer(&finalizers)).await?;
                return Ok(Action::await_change());
            }
            snapshot_retained_claim(&ctx, &claim, &ns, &name).await?;
            info!(
                %name, %ns,
                "ResourceClaim deleted — snapshotted RetainedClaim for 2.4f GC; releasing finalizer"
            );
            set_finalizers(&ctx.client, &ns, &name, without_finalizer(&finalizers)).await?;
        }
        return Ok(Action::await_change());
    }

    // 2. Ensure the finalizer is present so deletes are observed.
    if !finalizers.iter().any(|f| f == PROVISIONER_FINALIZER) {
        set_finalizers(&ctx.client, &ns, &name, with_finalizer(&finalizers)).await?;
        // The patch re-triggers reconcile; provisioning proceeds below.
    }

    // 3. Gate on the scheduler's verdict (plus Ready jetstream spec-drift).
    let status_json = claim
        .status
        .as_ref()
        .map(serde_json::to_value)
        .transpose()?
        .unwrap_or_else(|| json!({}));
    let jetstream_update = needs_jetstream_reconcile(claim.as_ref(), &status_json);
    if !should_provision(&status_json) && !jetstream_update {
        // 2.22d (D8): a ready claim never provisions again, so this 60s gate
        // is the only place a size figure can be kept current. Best-effort
        // and deadbanded — see `refresh_claim_size`.
        let mut rot_requeue: Option<Duration> = None;
        if status_json.pointer("/ready").and_then(Value::as_bool) == Some(true) {
            let refresh = async {
                refresh_claim_size(ctx.as_ref(), &claim, &ns, &name).await;
                if claim.spec.type_ == "jetstream" {
                    refresh_jetstream_claim(&ctx, &claim, &ns, &name).await;
                }
            };
            // WI-400: bounded as a whole — see `READY_REFRESH_BUDGET`.
            if tokio::time::timeout(READY_REFRESH_BUDGET, refresh)
                .await
                .is_err()
            {
                warn!(
                    %name, %ns, budget_secs = READY_REFRESH_BUDGET.as_secs(),
                    "ready-claim refresh did not finish within its budget — skipped this tick"
                );
            }
            // WI-223: zero-downtime credential rotation state machine (runs on
            // its own dedicated CREDENTIALS_FIELD_MANAGER).
            match crate::rotation::reconcile_rotation(&ctx, &claim, &ns, &name).await {
                Ok(req) => rot_requeue = req,
                Err(e) => {
                    warn!(%name, %ns, error = %e, "credential rotation pass failed — retrying");
                }
            }
        }
        debug!(%name, %ns, "not yet Scheduled (or already ready) — waiting for scheduler");
        return Ok(Action::requeue(
            rot_requeue.unwrap_or_else(|| Duration::from_secs(60)),
        ));
    }

    let provider_name = status_json
        .pointer("/provider")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();

    // 4. Read the matched ServiceProvider. Providers are seeded into
    //    `apprafter-system`; list cluster-wide and match by name so we
    //    do not assume the namespace.
    let provider = match find_provider(&ctx.client, &provider_name).await? {
        Some(p) => p,
        None => {
            warn!(%name, %ns, provider = %provider_name, "matched ServiceProvider not found — requeue");
            return Ok(Action::requeue(Duration::from_secs(60)));
        }
    };

    // 2.29 (ADR 0066 §2). A claim carrying `sharedRef` BINDS an existing
    // SharedDatabase rather than provisioning its own. Branching here rather
    // than inside each backend arm keeps the rule in one place: presence of
    // the field decides, and the backend only decides HOW to bind.
    //
    // The claim is otherwise unchanged — same connection Secret, same
    // `claim.<type>.*` references, same egress rule, same readiness gate,
    // same GC. That is why a reference need generates a claim at all, where
    // `needs.disk.ref` generates none: a database binding has something to
    // provision per consumer (a role, a password, a Secret), and a volume
    // binding does not.
    if claim.spec.shared_ref.is_some() {
        return match Backend::from_spec_backend(&provider.spec.backend) {
            Some(Backend::Cloudnativepg) => {
                crate::shared_database::bind_pg_consumer(&ctx, &claim, &ns, &name, &provider).await
            }
            Some(Backend::Dragonfly) => {
                crate::shared_database::bind_redis_consumer(&ctx, &claim, &ns, &name, &provider)
                    .await
            }
            other => {
                warn!(
                    %name, %ns, backend = %provider.spec.backend,
                    "sharedRef on a backend with no bind path — requeue"
                );
                let _ = other;
                Ok(Action::requeue(Duration::from_secs(300)))
            }
        };
    }

    match Backend::from_spec_backend(&provider.spec.backend) {
        Some(Backend::Cloudnativepg) => {
            provision_cloudnativepg(&ctx, &claim, &ns, &name, &provider).await
        }
        Some(Backend::Dragonfly) => provision_dragonfly(&ctx, &claim, &ns, &name, &provider).await,
        Some(Backend::Disk) => provision_disk(&ctx, &claim, &ns, &name, &provider).await,
        Some(Backend::SharedDisk) => {
            provision_shared_disk(&ctx, &claim, &ns, &name, &provider).await
        }
        Some(Backend::Nats) => provision_nats(&ctx, &claim, &ns, &name, &provider).await,
        None => {
            warn!(
                %name, %ns, backend = %provider.spec.backend,
                "unknown provider backend — no provisioner wired; requeue (a future backend may handle it)"
            );
            Ok(Action::requeue(Duration::from_secs(300)))
        }
    }
}

/// Lazily SSA-apply the shared CNPG `Cluster`, sole-owned by this operator.
///
/// The first pg claim on a cluster creates `platform-postgres`; every later
/// apply is a no-op. Extracted from `provision_cloudnativepg` when the
/// `SharedDatabase` controller turned out to need it too — and it turned out
/// to need it the hard way.
///
/// The shared path originally went straight to creating the platform role,
/// which does a GET on the Cluster. On a cluster where an owned pg claim had
/// already run that GET succeeds and everything works; on a fresh one it
/// 404s and the database never provisions. A walk on a fresh cluster is the
/// only thing that distinguishes those two, which is the argument for running
/// one.
pub(crate) async fn ensure_cnpg_cluster(
    ctx: &Arc<Context>,
    cfg: &Value,
    cluster: &str,
    cnpg_ns: &str,
) -> Result<(), ReconcileError> {
    let instances = cfg
        .pointer("/instances")
        .and_then(Value::as_i64)
        .unwrap_or(1);
    let storage = cfg
        .pointer("/storage")
        .and_then(Value::as_str)
        .unwrap_or("10Gi")
        .to_string();
    // Guaranteed backend resources (2.16d): per-field override from the
    // provider config, else the T1 Guaranteed baseline. requests==limits and
    // `shared_buffers` coherent with `memory` — CNPG >=1.19's webhook rejects
    // an incoherent pair.
    let default_res = cnpg::BackendResources::cnpg_t1();
    let res = cnpg::BackendResources {
        cpu: cfg
            .pointer("/resources/cpu")
            .and_then(Value::as_str)
            .unwrap_or(&default_res.cpu)
            .to_string(),
        memory: cfg
            .pointer("/resources/memory")
            .and_then(Value::as_str)
            .unwrap_or(&default_res.memory)
            .to_string(),
        ephemeral_storage: cfg
            .pointer("/resources/ephemeralStorage")
            .and_then(Value::as_str)
            .unwrap_or(&default_res.ephemeral_storage)
            .to_string(),
        shared_buffers: cfg
            .pointer("/resources/sharedBuffers")
            .and_then(Value::as_str)
            .unwrap_or(&default_res.shared_buffers)
            .to_string(),
    };
    let api: Api<DynamicObject> = Api::namespaced_with(ctx.client.clone(), cnpg_ns, &cluster_ar());
    let body = cnpg::cluster_object(cluster, cnpg_ns, instances, &storage, &res);
    api.patch(cluster, &apply_params(), &Patch::Apply(&body))
        .await?;
    Ok(())
}

/// A Dragonfly pool instance, brought up and ready to allocate a `$N` on.
pub(crate) struct DragonflyPool {
    pub instance: String,
    pub df_ns: String,
    /// The allocator's upper bound, from the provider config.
    pub dbnum_max: u16,
}

/// Lazily bring up the pool instance for `persistent` and return its
/// coordinates (ADR 0042 §3).
///
/// Extracted from `provision_dragonfly` when the `SharedDatabase` controller
/// needed the same thing (2.29 / ADR 0066): a shared cache takes a `$N` on the
/// SAME pool instances an owned claim does, so if the two paths brought an
/// instance up differently, whichever ran second would apply a `Dragonfly` CR
/// contradicting the first and roll the StatefulSet under a live tenant.
///
/// Idempotent, and deliberately not uniformly so: the CR apply is an
/// unconditional SSA (a re-apply of identical content is a no-op), while both
/// Secrets are CREATE-IF-ABSENT because their contents are generated and an
/// apply would rotate them on every reconcile.
pub(crate) async fn ensure_dragonfly_instance(
    ctx: &Arc<Context>,
    provider: &ServiceProvider,
    persistent: bool,
) -> Result<DragonflyPool, ReconcileError> {
    let cfg = provider.spec.config.clone().unwrap_or_else(|| json!({}));
    let df_ns = cfg
        .pointer("/namespace")
        .and_then(Value::as_str)
        .unwrap_or("dragonfly-system")
        .to_string();
    let dbnum_max = cfg
        .pointer("/dbnum")
        .and_then(Value::as_u64)
        .unwrap_or(1024) as u16;
    let num_shards = cfg
        .pointer("/numShards")
        .and_then(Value::as_u64)
        .unwrap_or(1) as u16;
    // Instance replica count. MUST be >= 1 — the dragonfly-operator does not
    // default it, so 0 means no instance pod (see dragonfly_object). Tier-1 =
    // single instance; HA tiers raise it via the provider config `replicas`.
    let replicas = cfg
        .pointer("/replicas")
        .and_then(Value::as_u64)
        .filter(|n| *n >= 1)
        .unwrap_or(1) as u16;

    // Guaranteed backend resources (2.16d): per-field override from the
    // provider config (`/resources/*`), else the T1 Guaranteed baseline
    // (cpu 50m, memory 320Mi req==limit above the ADR-0042 ~287MB floor).
    // `dragonfly_object` emits `spec.resources` (requests==limits) and the
    // `--maxmemory` RSS cap; `shared_buffers` on `BackendResources` is a
    // Postgres-ism Dragonfly ignores and is left at its default.
    let default_res = cnpg::BackendResources::dragonfly_t1();
    let res = cnpg::BackendResources {
        cpu: cfg
            .pointer("/resources/cpu")
            .and_then(Value::as_str)
            .unwrap_or(&default_res.cpu)
            .to_string(),
        memory: cfg
            .pointer("/resources/memory")
            .and_then(Value::as_str)
            .unwrap_or(&default_res.memory)
            .to_string(),
        ephemeral_storage: cfg
            .pointer("/resources/ephemeralStorage")
            .and_then(Value::as_str)
            .unwrap_or(&default_res.ephemeral_storage)
            .to_string(),
        shared_buffers: default_res.shared_buffers.clone(),
    };

    let instance = dragonfly::pool_instance_name(persistent, POOL_INSTANCE_INDEX);

    // 1. Lazily SSA-apply the per-instance admin Secret then the shared
    //    `Dragonfly` CR. First claim of a class creates both; later claims
    //    no-op the apply. `generate_password()` returns a fresh random
    //    value on every call, so an unconditional `Patch::Apply` would
    //    clobber any existing `stringData.password` (SSA overwrites whatever
    //    the field manager sends). Hence read-or-create: only apply the
    //    admin Secret when it is absent, so an established password survives
    //    re-reconciles.
    let admin_secret_name = dragonfly::admin_secret_name(&instance);
    let secret_api: Api<DynamicObject> =
        Api::namespaced_with(ctx.client.clone(), &df_ns, &secret_ar());
    if secret_api.get_opt(&admin_secret_name).await?.is_none() {
        let admin_pw = generate_password();
        let admin_secret = dragonfly::admin_secret_object(&admin_secret_name, &df_ns, &admin_pw);
        secret_api
            .patch(
                &admin_secret_name,
                &apply_params(),
                &Patch::Apply(&admin_secret),
            )
            .await?;
        info!(%instance, %df_ns, "created Dragonfly admin password Secret");
    }

    // 1b. Seed the ACL file BEFORE the CR names it, so a new instance is BORN
    //     loading one (ADR 0042 §10).
    //
    //     WHY THIS IS NOT "the loop writes it": if the CR is created without
    //     `aclFromSecret` and the loop adds the field a moment later, the
    //     dragonfly-operator rolls the StatefulSet — so the FIRST claim on a
    //     fresh instance would be handed a connection Secret and then have its
    //     instance restarted out from under it, seconds later. The walk caught
    //     exactly that. Seeding here means a fresh instance never rolls for
    //     this reason at all; the one-time roll is left where it belongs, on
    //     instances that predate the feature.
    //
    //     CREATE-IF-ABSENT, never overwrite. The resync loop owns the file's
    //     CONTENTS and is still its only writer — this seeds a default-only
    //     file so the mount has something to point at, and the loop adds the
    //     tenant lines on its next pass. Overwriting here would make the
    //     provisioner a second content writer, which is what one-writer
    //     exists to prevent.
    //
    //     Ordering is not cosmetic: the operator never sets
    //     `SecretVolumeSource.Optional`, so a CR naming a Secret that does not
    //     exist yields a pod that cannot start.
    let acl_secret_name = dragonfly::acl_secret_name(&instance);
    if secret_api.get_opt(&acl_secret_name).await?.is_none() {
        let admin_pw =
            crate::acl_reconcile::read_secret_key(ctx, &df_ns, &admin_secret_name, "password")
                .await?;
        match dragonfly::acl_file_contents(&admin_pw, &[]) {
            Ok(contents) => {
                let obj = dragonfly::acl_secret_object(&acl_secret_name, &df_ns, &contents);
                secret_api
                    .patch(&acl_secret_name, &apply_params(), &Patch::Apply(&obj))
                    .await?;
                info!(%instance, %df_ns, "seeded the instance ACL file (default line only)");
            }
            Err(err) => {
                // Cannot happen with a generated password, but a file without
                // a `default` line would DISABLE authentication on the shared
                // instance — so refuse to create the CR rather than create one
                // pointing at a Secret we could not build.
                return Err(ReconcileError::Provisioning(format!(
                    "refusing to seed the ACL file for {instance}: {err}"
                )));
            }
        }
    }

    let df_api: Api<DynamicObject> =
        Api::namespaced_with(ctx.client.clone(), &df_ns, &dragonfly_cluster_ar());
    let df_body = dragonfly::dragonfly_object(
        &instance, &df_ns, dbnum_max, num_shards, replicas, persistent, &res,
    );
    df_api
        .patch(&instance, &apply_params(), &Patch::Apply(&df_body))
        .await?;

    Ok(DragonflyPool {
        instance,
        df_ns,
        dbnum_max,
    })
}

/// Error policy: increment error metrics and requeue after 30 seconds — or,
/// for a pass abandoned at [`RECONCILE_DEADLINE`], count the timeout and back
/// off by one deadline.
///
/// The longer backoff is for the single slot (`concurrency(1)`): a claim
/// that stalls on every pass would otherwise hold it 120s out of every 150s,
/// starving every other claim; one deadline of backoff halves that. It only
/// sets the fallback requeue — a watch event for the claim still runs it at
/// once.
pub fn error_policy(claim: Arc<ResourceClaim>, err: &ReconcileError, ctx: Arc<Context>) -> Action {
    let name = claim.name_any();
    let namespace = claim.namespace().unwrap_or_default();
    warn!(%name, %namespace, %err, "resourceclaim provisioner reconcile error");
    ctx.metrics
        .reconcile_total
        .with_label_values(&[KIND, &namespace, "error"])
        .inc();
    ctx.metrics
        .reconcile_errors
        .with_label_values(&[KIND])
        .inc();
    if let ReconcileError::TimedOut(timed_out) = err {
        ctx.metrics
            .reconcile_timeouts
            .with_label_values(&[KIND])
            .inc();
        return Action::requeue(timed_out.after);
    }
    Action::requeue(Duration::from_secs(30))
}

// ---------------------------------------------------------------------------
// CloudNativePG provisioning (I/O orchestration)
// ---------------------------------------------------------------------------

/// `Ready=False` reason when a cross-app or legacy (UID-less) `RetainedClaim`
/// snapshot blocks provisioning until an operator-stamped adoption approval
/// (`apprafter.io/adopted-retained-claim-uid`) lands on the claim (WI-239).
pub(crate) const REASON_RETAINED_CLAIM_ADOPTION_REQUIRED: &str = "RetainedClaimAdoptionRequired";

/// Check whether `claim` is authorized to adopt an existing `RetainedClaim`
/// snapshot named `object_name` in `apprafter-system` (WI-239).
///
/// Returns `Ok(true)` if no snapshot exists or the claim is authorized
/// (matching `ownerAppUid` or matching `apprafter.io/adopted-retained-claim-uid`
/// annotation). Returns `Ok(false)` after patching `Ready=False` with
/// `RetainedClaimAdoptionRequired` when blocked.
async fn ensure_retained_claim_adoption_allowed(
    ctx: &Arc<Context>,
    claim: &Arc<ResourceClaim>,
    ns: &str,
    name: &str,
    object_name: &str,
) -> Result<bool, ReconcileError> {
    let rc_api: Api<RetainedClaim> = Api::namespaced(ctx.client.clone(), RETAINED_CLAIM_NAMESPACE);
    let Some(rc) = rc_api.get_opt(object_name).await? else {
        return Ok(true);
    };
    let owner_app_uid = operator_core::claim_owner_app_uid(claim);
    let adopted_uid = claim
        .metadata
        .annotations
        .as_ref()
        .and_then(|a| a.get(operator_core::ANN_ADOPTED_RETAINED_CLAIM_UID))
        .map(String::as_str);
    if operator_core::is_retained_claim_adoption_allowed(&rc, owner_app_uid, adopted_uid) {
        return Ok(true);
    }
    let existing_status = claim.status.as_ref();
    let prior: Vec<ResourceClaimCondition> = existing_status
        .and_then(|s| s.conditions.clone())
        .unwrap_or_default();
    let cond = ready_condition(
        "False",
        REASON_RETAINED_CLAIM_ADOPTION_REQUIRED,
        &format!(
            "RetainedClaim {object_name} in {RETAINED_CLAIM_NAMESPACE} belongs to a different \
             or legacy (UID-less) Application; approve a retained-claim-adopt MigrationPlan \
             before provisioning can proceed"
        ),
        &prior,
    );
    let fields = ClaimStatusFields {
        conn_secret_name: existing_status.and_then(|s| s.connection_secret_ref.as_deref()),
        allocation: existing_status.and_then(|s| Some((s.instance.as_deref()?, s.dbnum?))),
        volume_claim_ref: existing_status.and_then(|s| s.volume_claim_ref.as_deref()),
        observed_generation: existing_status.and_then(|s| s.observed_generation),
        ..Default::default()
    };
    warn!(
        %name, %ns, snapshot = %object_name,
        owner_app_uid = ?owner_app_uid,
        snapshot_owner_app_uid = ?rc.spec.owner_app_uid,
        "blocking ResourceClaim provision — RetainedClaim adoption approval required"
    );
    patch_status_if_changed(&ctx.client, claim, ns, name, cond, fields).await?;
    Ok(false)
}

/// Provision a `cloudnative-pg` claim into the shared CNPG Cluster.
async fn provision_cloudnativepg(
    ctx: &Arc<Context>,
    claim: &Arc<ResourceClaim>,
    ns: &str,
    name: &str,
    provider: &ServiceProvider,
) -> Result<Action, ReconcileError> {
    let object_name = cnpg::k8s_name(ns, name);
    if !ensure_retained_claim_adoption_allowed(ctx, claim, ns, name, &object_name).await? {
        return Ok(Action::requeue(Duration::from_secs(30)));
    }
    let cfg = provider.spec.config.clone().unwrap_or_else(|| json!({}));
    let cluster = cfg
        .pointer("/cluster")
        .and_then(Value::as_str)
        .unwrap_or("platform-postgres")
        .to_string();
    let cnpg_ns = cfg
        .pointer("/namespace")
        .and_then(Value::as_str)
        .unwrap_or("cnpg-system")
        .to_string();
    // `instances`, `storage` and the tier-aware resource overrides are all
    // read inside `ensure_cnpg_cluster`, which is the only thing that uses
    // them.
    info!(%name, %ns, %cluster, %cnpg_ns, "provisioning cloudnative-pg claim");

    // 1. Lazily SSA-apply the shared Cluster (sole-owned). First claim
    //    creates `platform-postgres`; later claims no-op the apply.
    ensure_cnpg_cluster(ctx, &cfg, &cluster, &cnpg_ns).await?;

    // 2. Derive Postgres identifiers (role/db — `_` is valid inside
    //    Postgres) AND a DNS-1123 Kubernetes object name (`-` — for the
    //    Database CR + password Secret `metadata.name`, which the
    //    apiserver validates and would reject with `_`) + a fresh password.
    let role = cnpg::pg_identifier(ns, name);
    let db = role.clone();
    let password = generate_password();
    let pw_secret_name = format!("{object_name}-pw");

    // 3. Apply the basic-auth password Secret in the CNPG namespace.
    let secret_api: Api<DynamicObject> =
        Api::namespaced_with(ctx.client.clone(), &cnpg_ns, &secret_ar());
    let pw_secret = cnpg::basic_auth_secret(&pw_secret_name, &cnpg_ns, &role, &password);
    secret_api
        .patch(&pw_secret_name, &apply_params(), &Patch::Apply(&pw_secret))
        .await?;

    // 4. RMW the Cluster's unkeyed `spec.managed.roles` (retry on 409).
    upsert_managed_role(ctx, &cnpg_ns, &cluster, &role, &pw_secret_name).await?;

    // 5. Apply the Database (DynamicObject). CNPG retries until the
    //    owner role materialises.
    let db_api: Api<DynamicObject> =
        Api::namespaced_with(ctx.client.clone(), &cnpg_ns, &database_ar());
    // 2.29 (ADR 0066 §4): the claim's declared extensions ride the Database
    // CR. The webhook already bounded them against the allow list; the
    // provisioner re-checks because a ResourceClaim can be written directly.
    let extensions = claim.spec.extensions.clone().unwrap_or_default();
    let db_body = cnpg::database_object(
        &object_name,
        &cnpg_ns,
        &cluster,
        &db,
        &role,
        "present",
        &extensions,
    );
    db_api
        .patch(&object_name, &apply_params(), &Patch::Apply(&db_body))
        .await?;

    // 6. Apply the connection Secret in the claim's namespace, owned by
    //    the claim so it cascades on delete.
    let conn_secret_name = connection_secret_name(name);
    let pg_host = format!("{cluster}-rw.{cnpg_ns}.svc");
    let owner_uid = claim.metadata.uid.clone().unwrap_or_default();
    let conn_secret = connection_secret_object(
        &conn_secret_name,
        ns,
        &role,
        &password,
        &pg_host,
        5432,
        &db,
        &owner_uid,
        name,
    );
    let conn_api: Api<DynamicObject> = Api::namespaced_with(ctx.client.clone(), ns, &secret_ar());
    conn_api
        .patch(
            &conn_secret_name,
            &apply_params(),
            &Patch::Apply(&conn_secret),
        )
        .await?;

    let prior: Vec<ResourceClaimCondition> = claim
        .status
        .as_ref()
        .and_then(|s| s.conditions.clone())
        .unwrap_or_default();

    // 6b. 2.29 (ADR 0066 §4.2): ASK the running server whether each declared
    //     extension exists, rather than trusting the allow list to imply it.
    //     Whether `vector` is present is a property of the operand IMAGE, the
    //     image is not pinned, and a CNPG bump can take one away under a live
    //     database. CNPG reports its own failure in `Database.status`, but
    //     that surfaces as a Database that never reconciles — the claim would
    //     sit `Ready=False` with nothing naming the cause.
    //
    //     Best-effort on the CONNECTION: a server we cannot reach is not the
    //     same finding as an extension that does not exist, and failing the
    //     claim on a transient dial would turn a network blip into a
    //     provisioning error. An unreachable server simply skips the check and
    //     the next reconcile asks again.
    if !extensions.is_empty() {
        let probe_dsn = cnpg::dsn(&role, &password, &db, &cluster, &cnpg_ns);
        let probe =
            crate::pg_client::probe_extensions(ctx.pg.as_ref(), &probe_dsn, &extensions).await;
        if probe == crate::pg_client::ExtensionProbe::Unreachable {
            warn!(%name, %ns, "could not check extension availability; skipping the check this reconcile");
        }
        if let crate::pg_client::ExtensionProbe::Missing(missing) = probe {
            let cond = ready_condition(
                "False",
                operator_core::shareddatabase::COND_EXTENSION_UNAVAILABLE,
                &format!(
                    "the running PostgreSQL image does not provide {}. The extension list is \
                     bounded by the platform's allow list, but whether a given extension EXISTS \
                     is a property of the operand image — check the image the shared cluster runs \
                     and either drop the extension or raise it with the platform operator.",
                    missing.join(", ")
                ),
                &prior,
            );
            patch_status(&ctx.client, ns, name, cond, ClaimStatusFields::default()).await?;
            return Ok(Action::requeue(Duration::from_secs(60)));
        }
    }

    // 7. Write status — ONLY ready / connectionSecretRef / Ready
    //    condition, under our own field manager.
    let cond = ready_condition(
        "True",
        "Provisioned",
        &format!("provisioned into {cluster} ({cnpg_ns})"),
        &prior,
    );
    // CNPG owns no instance/dbnum (and no volumeClaimRef) → thread None.
    patch_status(
        &ctx.client,
        ns,
        name,
        cond,
        ClaimStatusFields {
            conn_secret_name: Some(&conn_secret_name),
            ..Default::default()
        },
    )
    .await?;

    ctx.metrics
        .claim_provisioned_total
        .with_label_values(&["cloudnative-pg", ns])
        .inc();
    ctx.metrics
        .reconcile_total
        .with_label_values(&[KIND, ns, "ok"])
        .inc();
    info!(%name, %ns, %role, %db, "ResourceClaim provisioned");

    // Recovery (2.4f Fix A): the claim is (re)provisioned, so any
    // RetainedClaim from a prior deletion is stale — cancel it so its
    // grace-GC can never drop this now-live claim's role/DB. The snapshot
    // name is deterministic (`cnpg::k8s_name(ns, name)` == `object_name`),
    // so this targets exactly the matching RetainedClaim. 404-tolerant.
    let rc_api: Api<RetainedClaim> = Api::namespaced(ctx.client.clone(), RETAINED_CLAIM_NAMESPACE);
    if let Err(e) = rc_api.delete(&object_name, &DeleteParams::default()).await {
        if !matches!(&e, kube::Error::Api(ae) if ae.code == 404) {
            warn!(%object_name, error=%e, "could not cancel stale RetainedClaim on re-provision");
        }
    }

    Ok(Action::requeue(Duration::from_secs(300)))
}

// ---------------------------------------------------------------------------
// Dragonfly provisioning (I/O orchestration)
// ---------------------------------------------------------------------------

/// Index of the single shared pool instance per persistence class. The
/// 2.6 baseline runs one ephemeral + one persistent instance and grows
/// the pool horizontally (a new index) only when the current instance's
/// 1024-DB ceiling is hit (ADR 0042 §3). Spreading claims across multiple
/// instances is future work; today the allocator always targets index 0
/// and surfaces a "pool full → grow" error when it fills.
const POOL_INSTANCE_INDEX: u32 = 0;

/// Provision a `dragonfly` claim into a lazily-created shared Dragonfly
/// pool instance — a single-pass provision that lands the claim `Ready`.
///
/// One reconcile drives the whole sequence:
/// 1. resolve the persistence class from the claim and lazily SSA-apply
///    the per-instance admin Secret (read-or-create, so an established
///    password survives re-reconciles) + the shared `Dragonfly` CR;
/// 2. allocate the claim a numbered logical DB off the live-claim source
///    of truth (idempotent: an existing `status.{instance,dbnum}` on this
///    instance is reused rather than re-allocated);
/// 3. persist `status.{instance,dbnum}` under the provisioner field
///    manager so a crash before the ACL apply re-reads it back;
/// 4. read the admin password, `FLUSHDB` the target DB first
///    (recycle-safety — a reused dbnum must start empty, ADR 0042 §3),
///    then `ACL SETUSER` the per-claim `$N`-pinned, keyspace-isolated user;
/// 5. SSA-apply the owner-ref'd connection Secret (`$N`-pinned DSN +
///    pub/sub channel prefix) in the claim's namespace;
/// 6. patch `status` with `connectionSecretRef` + `Ready=True`.
///
/// Every step is idempotent so a crash anywhere requeues and replays
/// cleanly. (Tasks 2.6-3 and 2.6-4 once split this between allocation and
/// the ACL/Secret path; 2.6-4 folded both halves into this one function.)
async fn provision_dragonfly(
    ctx: &Arc<Context>,
    claim: &Arc<ResourceClaim>,
    ns: &str,
    name: &str,
    provider: &ServiceProvider,
) -> Result<Action, ReconcileError> {
    let object_name = cnpg::k8s_name(ns, name);
    if !ensure_retained_claim_adoption_allowed(ctx, claim, ns, name, &object_name).await? {
        return Ok(Action::requeue(Duration::from_secs(30)));
    }
    // Steps 1 / 1b / the CR apply live in `ensure_dragonfly_instance`, shared
    // with the SharedDatabase controller (2.29): a shared cache occupies a
    // `$N` on the SAME pool instances, so both paths must bring an instance up
    // the same way or the second one to run would apply a CR that disagrees
    // with the first.
    let persistent = claim.spec.persistent.unwrap_or(false);
    let DragonflyPool {
        instance,
        df_ns,
        dbnum_max,
    } = ensure_dragonfly_instance(ctx, provider, persistent).await?;
    info!(%name, %ns, %instance, %df_ns, persistent, "provisioning dragonfly claim");

    // 2. Allocate a numbered logical DB.
    //
    //    (a) Own-status idempotency: if THIS claim already holds an
    //        allocation on this instance (a re-reconcile after the status
    //        landed but before the ACL/Secret steps finished), keep it. The
    //        claim is not `ready`, but that does NOT mean the `$N` is empty:
    //        a persistent REATTACH checkpoints the retained `$N` it is
    //        recovering, and any failure before the terminal status write
    //        (admin password GET, ACL SETUSER, connection Secret apply) lands
    //        the retry here. Flushing then wipes the very data the reattach
    //        exists to recover (WI-402). So the retry flushes only when the
    //        checkpoint is NOT a reattach in flight — see `skip_flush` below.
    //    (b) Otherwise resolve via `resolve_allocation` (ADR 0042 §8): if a
    //        `RetainedClaim` snapshot for THIS claim is still within grace
    //        (deleted + re-created), REATTACH to its original (instance,
    //        dbnum) — recovering retained data on a persistent instance
    //        (skip_flush) — and cancel the now-stale snapshot after. Else
    //        allocate a FRESH dbnum off the reserved set (live claims UNION
    //        every pending RetainedClaim, so a freed-but-in-grace dbnum is
    //        never recycled out from under its snapshot's grace-GC).
    let existing_alloc =
        claim
            .status
            .as_ref()
            .and_then(|s| match (s.instance.as_deref(), s.dbnum) {
                (Some(i), Some(n)) if i == instance => Some(n),
                _ => None,
            });
    // Deterministic snapshot name for THIS claim (the SAME name
    // `snapshot_retained_claim` emits, and `cnpg::k8s_name` is the shared
    // derivation). Used both to look up a reattach target and to cancel the
    // snapshot after a successful (re)provision.
    let rc_api: Api<RetainedClaim> = Api::namespaced(ctx.client.clone(), RETAINED_CLAIM_NAMESPACE);

    // WI-402: allocate under the pool-wide lock the SharedDatabase
    // controller also takes (see `Context::dbnum_alloc`), held until the
    // checkpoint below is answered — from then on a fresh LIST sees our
    // number. Taken on the `existing_alloc` path too: it re-sends the same
    // checkpoint, and one rule is easier to keep than two.
    let alloc_guard = ctx.dbnum_alloc.lock().await;
    let (dbnum, skip_flush, reattached) = match existing_alloc {
        // A checkpointed reattach is still in flight iff THIS claim's own
        // snapshot still names the checkpoint's exact (instance, dbnum): the
        // provisioner deletes that snapshot only after the terminal status
        // write below, and the GC keeps a persistent one while this claim is
        // mid-reattach (`gc::reattach_in_progress`), so it outlives every
        // failed pass. Only a PERSISTENT reattach skips the flush — an
        // ephemeral instance retains nothing (`resolve_allocation`'s
        // `skip_flush = persistent`) — and a fresh allocation has no such
        // snapshot and is flushed as before (recycle-safety, ADR 0042 §3).
        // A GET error propagates: an unknown answer must not become a
        // FLUSHDB.
        Some(n) => {
            let own_snapshot = rc_api.get_opt(&object_name).await?.is_some_and(|rc| {
                rc.spec.instance.as_deref() == Some(instance.as_str()) && rc.spec.dbnum == Some(n)
            });
            (n, persistent && own_snapshot, own_snapshot)
        }
        None => {
            // List live claims AND retained snapshots so the used-set
            // reserves both (Fix #2a) and we can detect a reattach.
            let live: Vec<ResourceClaim> = Api::<ResourceClaim>::all(ctx.client.clone())
                .list(&Default::default())
                .await?
                .items;
            let retained: Vec<RetainedClaim> = rc_api.list(&Default::default()).await?.items;
            // ...and every SharedDatabase, cluster-wide (2.29 / ADR 0066). A
            // shared cache holds its `$N` in its OWN status — no claim carries
            // it — so an allocator reading only claims would hand the same
            // number to this owned claim and put two unrelated tenants in one
            // keyspace. Listed across all namespaces because the pool
            // instances are cluster-wide: a shared database in namespace `a`
            // and an owned claim in `b` contend for the same numbers.
            let shared_dbs: Vec<operator_core::SharedDatabase> =
                Api::<operator_core::SharedDatabase>::all(ctx.client.clone())
                    .list(&Default::default())
                    .await?
                    .items;
            // Reattach only to a snapshot on THIS class's instance. Step 1 has
            // already committed the admin Secret + `Dragonfly` CR for the
            // class-derived `instance`; a snapshot on a different instance (a
            // persistence-class flip across delete→recreate, an edge case) is
            // left for its OWN grace-GC and we allocate fresh here — its dbnum
            // is still reserved by `used_dbnums` on its instance, so no
            // cross-instance recycle. In the normal (same-class) case the
            // snapshot's instance equals `instance`.
            let existing_snapshot = retained
                .iter()
                .find(|r| {
                    r.name_any() == object_name && r.spec.instance.as_deref() == Some(&instance)
                })
                .and_then(|r| Some((r.spec.instance.clone()?, r.spec.dbnum?)));
            let used = dragonfly::used_dbnums(&live, &retained, &shared_dbs, &instance);
            match dragonfly::resolve_allocation(existing_snapshot, persistent, &used, dbnum_max) {
                dragonfly::Resolution::Reattach {
                    instance: ri,
                    dbnum: rn,
                    skip_flush,
                } => {
                    info!(
                        %name, %ns, instance = %ri, dbnum = rn, skip_flush,
                        "reattaching dragonfly claim to its retained allocation (ADR 0042 §8)"
                    );
                    debug_assert_eq!(ri, instance, "reattach instance must match the class");
                    (rn, skip_flush, true)
                }
                dragonfly::Resolution::Fresh { dbnum } => (dbnum, false, false),
                dragonfly::Resolution::Insufficient => {
                    warn!(
                        %name, %ns, %instance, dbnum_max,
                        "dragonfly pool instance full — grow the pool (ADR 0042 §3); requeue"
                    );
                    return Ok(Action::requeue(Duration::from_secs(60)));
                }
            }
        }
    };

    // 3. Persist the allocation (instance + dbnum) so a crash between here
    //    and the ACL apply re-reads it back idempotently (the
    //    `existing_alloc` short-circuit above), and a later reconcile / the
    //    re-pin loop (2.6-5) reads it. Under our own field manager (the SSA
    //    split stays intact: instance/dbnum are provisioner-owned, never
    //    scheduler fields). This patch does NOT set `ready` — step 6 does,
    //    only after the ACL user + connection Secret exist. The TERMINAL
    //    status apply (step 6) re-sends instance+dbnum so SSA does not prune
    //    this checkpoint (2.6 Fix #1).
    patch_allocation(&ctx.client, ns, name, &instance, dbnum).await?;
    // Released before any Redis I/O: a slow instance must not stall every
    // other allocator in the cluster.
    drop(alloc_guard);

    // 4. Drive the per-claim `$N` ACL user imperatively (it is runtime
    //    state, not declarable on the CR). Read the instance admin
    //    password, FLUSHDB the target DB FIRST (recycle-safety: a reused
    //    dbnum must start empty — ADR 0042 §3) UNLESS we reattached to a
    //    persistent instance (skip_flush — flushing would wipe the retained
    //    data we are recovering), then ACL SETUSER the `$N`-pinned,
    //    keyspace-isolated user with a fresh password.
    let addr = dragonfly::instance_addr(&instance, &df_ns);
    // Derived rather than threaded out of `ensure_dragonfly_instance`: the
    // name is a pure function of the instance, so recomputing it cannot drift
    // from what that function created, while an extra returned field could.
    let admin_pw =
        read_admin_password(ctx, &df_ns, &dragonfly::admin_secret_name(&instance)).await?;
    let user = dragonfly::acl_user(ns, name);
    let claim_pw = generate_password();

    // WI-402: the last read before this pass touches the keyspace. One LIST
    // before the checkpoint does not make this `$N` ours — a reconcile
    // dropped mid-request can commit its own checkpoint onto the same number
    // after that LIST — so re-read every holder now, on BOTH branches: a
    // FLUSHDB would wipe the other holder's data, and an ACL user pinned to
    // their `$N` would read it.
    let others = dbnum_holders_besides(
        &ctx.client,
        &instance,
        dbnum,
        dragonfly::DbnumOwner::Claim {
            namespace: ns,
            name,
        },
    )
    .await?;
    if !others.is_empty() {
        // Which of two holders gives way. A number this pass was about to
        // FLUSHDB holds nothing of this claim's own yet, so it lets go: the
        // status apply below leaves `instance`/`dbnum` out, which prunes the
        // checkpoint, and the next pass allocates around the other holder.
        // Without that, two claims checkpointed on one number would each
        // refuse forever. An ephemeral reattach also cancels its own
        // snapshot, which retains nothing and would otherwise send the next
        // pass straight back to this number. A persistent reattach
        // (`skip_flush`) is the one holder that may not move — its number IS
        // the retained data — so it re-sends its checkpoint (nothing is
        // pruned) and refuses until a person resolves the overlap.
        let (reason, allocation, outcome) = if skip_flush {
            (
                REASON_DBNUM_CONFLICT,
                Some((instance.as_str(), dbnum)),
                "it holds the data this claim is re-attaching to, so the claim keeps it \
                 and stays not ready; nothing was flushed and no ACL user was created on it",
            )
        } else {
            if reattached {
                if let Err(e) = rc_api.delete(&object_name, &DeleteParams::default()).await {
                    if !matches!(&e, kube::Error::Api(ae) if ae.code == 404) {
                        return Err(e.into());
                    }
                }
            }
            (
                REASON_AWAITING_KEYSPACE,
                None,
                "this claim had not used it yet, so it released it and takes another \
                 number on its next attempt",
            )
        };
        let message = format!(
            "dragonfly {instance} ${dbnum} is also held by {}; {outcome}",
            others.join(", ")
        );
        let prior: Vec<ResourceClaimCondition> = claim
            .status
            .as_ref()
            .and_then(|s| s.conditions.clone())
            .unwrap_or_default();
        patch_status(
            &ctx.client,
            ns,
            name,
            ready_condition("False", reason, &message, &prior),
            ClaimStatusFields {
                allocation,
                ..Default::default()
            },
        )
        .await?;
        return Err(ReconcileError::Provisioning(message));
    }
    if skip_flush {
        info!(
            %name, %ns, %instance, dbnum,
            "skipping FLUSHDB — reattaching to retained data on a persistent instance"
        );
    } else {
        ctx.redis
            .flushdb(&addr, &admin_pw, dbnum)
            .await
            .map_err(|e| ReconcileError::Provisioning(format!("dragonfly FLUSHDB: {e}")))?;
    }
    let setuser_args = dragonfly::acl_setuser_args(&user, &claim_pw, dbnum);
    ctx.redis
        .acl_setuser(&addr, &admin_pw, &setuser_args)
        .await
        .map_err(|e| ReconcileError::Provisioning(format!("dragonfly ACL SETUSER: {e}")))?;

    // 5. Apply the connection Secret in the claim's namespace, owner-ref'd
    //    to the claim so it cascades on delete. Decomposed keys: url, host,
    //    port, user, pass, db, channelPrefix (2.12 — ADR 0046 decision #3).
    let conn_secret_name = connection_secret_name(name);
    let redis_host = format!("{instance}.{df_ns}.svc");
    let prefix = dragonfly::channel_prefix(&user);
    let owner_uid = claim.metadata.uid.clone().unwrap_or_default();
    let conn_secret = redis_connection_secret_object(
        &conn_secret_name,
        ns,
        &user,
        &claim_pw,
        &redis_host,
        6379,
        dbnum,
        &prefix,
        &owner_uid,
        name,
    );
    let conn_api: Api<DynamicObject> = Api::namespaced_with(ctx.client.clone(), ns, &secret_ar());
    conn_api
        .patch(
            &conn_secret_name,
            &apply_params(),
            &Patch::Apply(&conn_secret),
        )
        .await?;

    // 6. Write status — ready / connectionSecretRef / Ready condition,
    //    under our own field manager.
    let prior: Vec<ResourceClaimCondition> = claim
        .status
        .as_ref()
        .and_then(|s| s.conditions.clone())
        .unwrap_or_default();
    let cond = ready_condition(
        "True",
        "Provisioned",
        &format!("provisioned into {instance} ({df_ns}) DB {dbnum}"),
        &prior,
    );
    // 2.6 Fix #1: re-send instance + dbnum in the TERMINAL apply so SSA does
    // not prune the allocation patch_allocation wrote (same field manager).
    patch_status(
        &ctx.client,
        ns,
        name,
        cond,
        ClaimStatusFields {
            conn_secret_name: Some(&conn_secret_name),
            allocation: Some((&instance, dbnum)),
            ..Default::default()
        },
    )
    .await?;

    // ADR 0042 §10: tell the resync loop the live ACL set changed, so the
    // durable file catches up in seconds rather than on the next 300s tick.
    //
    // AFTER the terminal status apply, deliberately. The loop derives the
    // file from claims filtered on `status.ready`, which is written by that
    // apply — poking before it would wake the loop into a LIST that cannot
    // see this claim yet, and the file would be re-derived WITHOUT its line.
    //
    // A poke, not the content: the loop stays the sole writer.
    ctx.acl_dirty.notify_one();

    ctx.metrics
        .claim_provisioned_total
        .with_label_values(&["dragonfly", ns])
        .inc();
    ctx.metrics
        .reconcile_total
        .with_label_values(&[KIND, ns, "ok"])
        .inc();
    info!(%name, %ns, %instance, dbnum, %user, "dragonfly claim provisioned");

    // Cancel the matching RetainedClaim (2.4f Fix A, mirrored for dragonfly +
    // ADR 0042 §8 reattach): the claim is now (re)provisioned and LIVE, so its
    // snapshot — whether we reattached to it (recovering its data) or it is a
    // stale leftover — MUST be deleted so the grace-GC can never reclaim this
    // live claim's DB/user. Deterministic name (`object_name`), 404-tolerant.
    // Idempotent: a crash here re-enters and re-deletes (no-op on 404).
    if let Err(e) = rc_api.delete(&object_name, &DeleteParams::default()).await {
        if !matches!(&e, kube::Error::Api(ae) if ae.code == 404) {
            warn!(%object_name, reattached, error=%e, "could not cancel RetainedClaim on dragonfly (re)provision");
        }
    }

    // Re-poll on the standard cadence; the ACL user is re-asserted by the
    // 2.6-5 reconcile loop after an instance restart.
    Ok(Action::requeue(Duration::from_secs(300)))
}

// ---------------------------------------------------------------------------
// Disk provisioning (I/O orchestration) — Phase 2.6b / ADR 0043
// ---------------------------------------------------------------------------

/// Provision a `disk` claim into a standalone `ReadWriteOnce`
/// PersistentVolumeClaim — a single-pass provision that lands the claim
/// `Ready`.
///
/// 1. Resolve the StorageClass from the matched `disk-local`
///    ServiceProvider's `config.storageClass` (fallback
///    [`DEFAULT_DISK_STORAGE_CLASS`]).
/// 2. Derive the deterministic PVC name `cnpg::k8s_name(ns, claim_name)`
///    (the SAME DNS-1123 folder the other backends use), read the
///    requested size from `claim.spec.size`, and SSA-apply the
///    **unowned** PVC (`disk::pvc_object`) into the claim's namespace.
///    Idempotent reuse: an SSA-apply of a deterministic-named PVC is a
///    no-op if it already exists — a redeployed app **reattaches** to the
///    retained PVC; the PVC is NEVER deleted/recreated here. Its drop is
///    INTENDED to be GC-managed via the 2.4f RetainedClaim + grace; the
///    disk GC arm (`gc_drop_disk` + the disk snapshot branch) lands in
///    2.6b-5 and is not wired yet.
/// 3. SSA-write the terminal status `ready=true` + `volumeClaimRef=<pvc>`
///    under the provisioner field manager (the renderer reads the PVC
///    name there). NEVER touches `status.provider` / `Scheduled` (the SSA
///    split) and writes NO connection Secret.
///
/// `ready` means the PVC EXISTS, not Bound — `local-path` binds
/// `WaitForFirstConsumer`, so binding waits for the pod (rendered after
/// the claim is ready); requiring Bound would deadlock claim↔pod.
async fn provision_disk(
    ctx: &Arc<Context>,
    claim: &Arc<ResourceClaim>,
    ns: &str,
    name: &str,
    provider: &ServiceProvider,
) -> Result<Action, ReconcileError> {
    // Deterministic PVC name == the snapshot name the finalizer/GC use, so
    // a redeploy reattaches to the SAME PVC (idempotent SSA reuse).
    let pvc_name = cnpg::k8s_name(ns, name);
    if !ensure_retained_claim_adoption_allowed(ctx, claim, ns, name, &pvc_name).await? {
        return Ok(Action::requeue(Duration::from_secs(30)));
    }
    let cfg = provider.spec.config.clone().unwrap_or_else(|| json!({}));
    let storage_class = cfg
        .pointer("/storageClass")
        .and_then(Value::as_str)
        .unwrap_or(DEFAULT_DISK_STORAGE_CLASS)
        .to_string();

    // Size is a Kubernetes quantity string carried on the claim (the
    // Application controller copies `needs.disk.size` onto the generated
    // claim spec). A missing size would render an invalid PVC; default to
    // a small floor with a warning rather than stalling (the webhook
    // already requires `size` on a disk need, so this is belt-and-braces).
    let size = claim.spec.size.clone().unwrap_or_else(|| {
        warn!(%name, %ns, "disk claim missing spec.size — defaulting to 1Gi");
        "1Gi".to_string()
    });

    info!(%name, %ns, %pvc_name, %storage_class, %size, "provisioning disk claim");

    // 1. SSA-apply the unowned RWO PVC into the claim's namespace.
    //    Idempotent: re-applying an existing PVC is a no-op (reattach);
    //    the PVC is never deleted/recreated on this path.
    let pvc_api: Api<DynamicObject> = Api::namespaced_with(ctx.client.clone(), ns, &pvc_ar());
    let pvc_body = disk::pvc_object(&pvc_name, ns, &size, &storage_class);
    pvc_api
        .patch(&pvc_name, &apply_params(), &Patch::Apply(&pvc_body))
        .await?;

    // 2. Write status — ready / volumeClaimRef / Ready condition, under
    //    our own field manager (no connectionSecretRef, no allocation).
    let prior: Vec<ResourceClaimCondition> = claim
        .status
        .as_ref()
        .and_then(|s| s.conditions.clone())
        .unwrap_or_default();
    let cond = ready_condition(
        "True",
        "Provisioned",
        &format!("provisioned PVC {pvc_name} (class {storage_class})"),
        &prior,
    );
    // 2.22d (D8): sample this claim's OWN volume while we are here. An owned
    // disk has its own PVC and therefore its own denominator, which is what
    // makes a fraction meaningful — unlike a tenant slice of a shared
    // backend. Best-effort: an unreadable kubelet leaves capacity absent
    // rather than failing a provision that otherwise succeeded.
    let capacity = sample_claim_volume_bounded(ctx, &pvc_name).await;
    patch_status(
        &ctx.client,
        ns,
        name,
        cond,
        ClaimStatusFields {
            volume_claim_ref: Some(&pvc_name),
            capacity,
            ..Default::default()
        },
    )
    .await?;

    ctx.metrics
        .claim_provisioned_total
        .with_label_values(&["disk", ns])
        .inc();
    ctx.metrics
        .reconcile_total
        .with_label_values(&[KIND, ns, "ok"])
        .inc();
    info!(%name, %ns, %pvc_name, "disk claim provisioned");

    // Recovery (2.4f Fix A, mirrored for disk): the claim is now
    // (re)provisioned and LIVE, so any RetainedClaim from a prior deletion
    // is stale — cancel it so its grace-GC can never drop this now-live
    // claim's PVC once the disk GC arm lands (2.6b-5; `gc_drop_disk` + the
    // disk snapshot branch are not wired yet). The snapshot name is
    // deterministic (== `pvc_name` == `cnpg::k8s_name(ns, name)`).
    // 404-tolerant.
    let rc_api: Api<RetainedClaim> = Api::namespaced(ctx.client.clone(), RETAINED_CLAIM_NAMESPACE);
    if let Err(e) = rc_api.delete(&pvc_name, &DeleteParams::default()).await {
        if !matches!(&e, kube::Error::Api(ae) if ae.code == 404) {
            warn!(%pvc_name, error=%e, "could not cancel stale RetainedClaim on disk (re)provision");
        }
    }

    Ok(Action::requeue(Duration::from_secs(300)))
}

/// The `SharedVolume` name a `shared-disk` reference-claim binds, read from
/// its `apprafter.io/shared-volume=<ref>` label (the app-controller stamps
/// this when a `needs.disk.ref` is rendered, 2.6c-T9).
///
/// The RFC6901 escape `~1` encodes the `/` in the label key so the JSON
/// pointer resolves the single label entry rather than walking a path.
pub fn shared_volume_ref_of(claim: &Value) -> Option<String> {
    claim
        .pointer("/metadata/labels/apprafter.io~1shared-volume")
        .and_then(Value::as_str)
        .map(str::to_string)
}

/// Provision arm for a `shared-disk` reference-claim (2.6c). BINDING-ONLY:
/// it neither creates a PVC nor snapshots a `RetainedClaim` — a
/// reference-claim owns no backing storage. It reads the
/// `apprafter.io/shared-volume=<ref>` label, GETs that `SharedVolume` in
/// the claim's own namespace, and on `status.ready` writes the
/// SharedVolume's `status.pvcRef` onto this claim's `status.volumeClaimRef`
/// (the renderer reads the PVC name there). The PVC itself is owned by the
/// `SharedVolume` reconciler; this arm only points at it.
///
/// Absent or not-yet-ready `SharedVolume` → `Ready=False` reason
/// [`REASON_AWAITING_SHARED_VOLUME`], requeue 30s. The status write
/// honours the SSA split (only `ready` / `volumeClaimRef` / the `Ready`
/// condition under [`FIELD_MANAGER`]; never `status.provider` /
/// `Scheduled`). No connection Secret, no allocation.
async fn provision_shared_disk(
    ctx: &Arc<Context>,
    claim: &Arc<ResourceClaim>,
    ns: &str,
    name: &str,
    _provider: &ServiceProvider,
) -> Result<Action, ReconcileError> {
    let claim_json = serde_json::to_value(claim.as_ref())?;
    let sv_name = shared_volume_ref_of(&claim_json).ok_or_else(|| {
        ReconcileError::Provisioning(
            "shared-disk claim missing apprafter.io/shared-volume label".into(),
        )
    })?;

    let prior: Vec<ResourceClaimCondition> = claim
        .status
        .as_ref()
        .and_then(|s| s.conditions.clone())
        .unwrap_or_default();

    // GET the referenced SharedVolume in the claim's own namespace. A
    // missing CR (`get_opt` → None) and a present-but-not-ready CR both
    // route to the same waiting path: surface `AwaitingSharedVolume` and
    // requeue. This arm NEVER creates a PVC or a SharedVolume.
    let sv_api: Api<SharedVolume> = Api::namespaced(ctx.client.clone(), ns);
    let pvc_ref = match sv_api.get_opt(&sv_name).await? {
        Some(sv) if sv.status.as_ref().and_then(|s| s.ready) == Some(true) => sv
            .status
            .as_ref()
            .and_then(|s| s.pvc_ref.clone())
            .filter(|p| !p.is_empty()),
        _ => None,
    };

    let Some(pvc_ref) = pvc_ref else {
        info!(
            %name, %ns, shared_volume = %sv_name,
            "referenced SharedVolume absent or not ready — awaiting; requeue 30s"
        );
        let cond = ready_condition(
            "False",
            REASON_AWAITING_SHARED_VOLUME,
            &format!("SharedVolume {sv_name} not ready"),
            &prior,
        );
        patch_status(&ctx.client, ns, name, cond, ClaimStatusFields::default()).await?;
        return Ok(Action::requeue(Duration::from_secs(30)));
    };

    // BIND: write the existing SharedVolume PVC onto this claim's status.
    // No PVC apply, no RetainedClaim snapshot — the SharedVolume owns the
    // PVC's lifecycle; this reference-claim only points at it.
    let cond = ready_condition(
        "True",
        "Bound",
        &format!("bound SharedVolume {sv_name} PVC {pvc_ref}"),
        &prior,
    );
    let capacity = sample_claim_volume_bounded(ctx, &pvc_ref).await;
    patch_status(
        &ctx.client,
        ns,
        name,
        cond,
        ClaimStatusFields {
            volume_claim_ref: Some(&pvc_ref),
            capacity,
            ..Default::default()
        },
    )
    .await?;

    ctx.metrics
        .claim_provisioned_total
        .with_label_values(&["shared-disk", ns])
        .inc();
    ctx.metrics
        .reconcile_total
        .with_label_values(&[KIND, ns, "ok"])
        .inc();
    info!(%name, %ns, shared_volume = %sv_name, %pvc_ref, "shared-disk reference-claim bound");

    Ok(Action::requeue(Duration::from_secs(300)))
}

// ---------------------------------------------------------------------------
// NATS / jetstream provisioning (2.5d, ADR 0061)
// ---------------------------------------------------------------------------

/// The ordered steps `provision_nats` executes (ADR 0061 §1 ("Deployment")) — pulled out
/// as a standalone, pure, fully unit-tested fact (2.5d Task 6: "write a
/// test that pins the ORDER, not just the end state") independent of any
/// cluster, rather than trusting that a hand-written imperative sequence
/// below happens to match a prose description of it. `provision_nats`
/// consults this at its two REAL branch points (whether to wait on the
/// StatefulSet, whether to wait on verify) — accounts-secret-write and
/// component-enable have no branch of their own (both run unconditionally,
/// every pass, before either check), which is why calling this at those
/// two points always passes `true` for the two earlier flags: the earlier
/// steps are guaranteed already-attempted by construction at that point in
/// the function, and this module's own tests are what prove the ordering
/// those `true`s encode is actually the right one to guarantee.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NatsBootstrapStep {
    WriteAccountsSecret,
    EnableComponent,
    AwaitStatefulSetReady,
    VerifyUserReady,
    /// 2.5e: the claim's DECLARED `Stream`/`Consumer` CRs are applied but
    /// NACK has not reported them `Ready` yet. LAST before `Done`, and
    /// that position is the whole point — see
    /// [`REASON_AWAITING_STREAM_CREATION`] for why this step was deleted
    /// once and had to be restored.
    AwaitDeclaredObjectsReady,
    Done,
}

fn next_nats_bootstrap_step(
    accounts_secret_written: bool,
    component_enabled: bool,
    statefulset_ready: bool,
    user_verified: bool,
    declared_objects_ready: bool,
) -> NatsBootstrapStep {
    if !accounts_secret_written {
        NatsBootstrapStep::WriteAccountsSecret
    } else if !component_enabled {
        NatsBootstrapStep::EnableComponent
    } else if !statefulset_ready {
        NatsBootstrapStep::AwaitStatefulSetReady
    } else if !user_verified {
        NatsBootstrapStep::VerifyUserReady
    } else if !declared_objects_ready {
        NatsBootstrapStep::AwaitDeclaredObjectsReady
    } else {
        NatsBootstrapStep::Done
    }
}

/// The `Ready=False` (reason, message) a FAILED verify deserves — pure,
/// so the choice is testable without a server, the same way
/// [`next_nats_bootstrap_step`] makes the step order testable without a
/// cluster.
///
/// Only ever called when the verify did NOT succeed
/// ([`crate::nats_client::UserReadiness::Ready`] falls through to the
/// transient message it can never actually reach, rather than this
/// function taking an un-constructable "failed readiness" type — the
/// caller's `next_nats_bootstrap_step` gate is what guarantees it).
///
/// The split is the whole point. `AwaitingNatsUserReady`'s message says
/// the server "may not have reloaded the accounts file yet" — true and
/// useful when the connection itself was refused, and actively
/// misleading when the server HAS reloaded, HAS this user, and simply
/// gave its account no JetStream. That second state is permanent: it
/// resolves only when a human frees memory budget, so a message telling
/// an operator to wait is a message that never comes true.
fn nats_verify_failure_condition(
    readiness: crate::nats_client::UserReadiness,
    user: &str,
    account: &str,
) -> (&'static str, String) {
    match readiness {
        crate::nats_client::UserReadiness::NoAccountJetstream => (
            REASON_NATS_MEMORY_BUDGET,
            format!(
                "{user} authenticates against the shared NATS server, but the {account} \
                 account has no JetStream: the server accepted the accounts file and \
                 then could not enable JetStream on every account in it, which is what \
                 it does when the accounts' summed memory reservations exceed its own \
                 {NATS_MEMORY_BUDGET_BYTES_FALLBACK}-byte memory store. Remove a \
                 jetstream namespace (or move to a larger tier) to free budget; waiting \
                 will not clear this."
            ),
        ),
        _ => (
            REASON_AWAITING_NATS_READY,
            format!(
                "waiting for {user} to authenticate — the server may not have reloaded the \
                 accounts file yet"
            ),
        ),
    }
}

/// Classify a REFUSED accounts-file render: which failures the claim gets
/// told about, and which stay controller-log noise.
///
/// Pure, and separate from the `map_err` that calls it, so the mapping is
/// testable without a cluster — the same reason
/// [`nats_verify_failure_condition`] is its own function. The pairing
/// matters: getting the arm wrong (a file overrun classified as the
/// memory one) produces a claim that names the wrong budget and sends an
/// operator after the wrong remedy, which is a worse outcome than the
/// silence this whole change replaces.
///
/// Both global-budget refusals map to a variant `provision_nats` turns
/// into a condition. Everything else — an empty password, an account with
/// no users — stays [`ReconcileError::Provisioning`]: those are platform
/// bugs with nothing an operator could do about them from a manifest, and
/// a condition telling a tenant about one would be noise on their claim.
fn accounts_render_refusal(e: nats_accounts::AccountsFileError) -> ReconcileError {
    match e {
        e @ nats_accounts::AccountsFileError::GlobalMemoryBudgetExceeded { .. } => {
            ReconcileError::NatsMemoryBudget(e.to_string())
        }
        e @ nats_accounts::AccountsFileError::GlobalBudgetExceeded { .. } => {
            ReconcileError::NatsStorageBudget(e.to_string())
        }
        e => ReconcileError::Provisioning(format!("rendering nats-accounts: {e}")),
    }
}

/// The `Ready=False` (reason, message) a refused accounts-file render
/// deserves, or `None` when the error is not one a claim should carry —
/// in which case the caller propagates it unchanged.
///
/// Pure for the same reason [`nats_verify_failure_condition`] is: the
/// alternative is a choice that can only be checked on a cluster whose
/// NATS budgets are already exhausted.
///
/// The two budgets get two messages, not one parameterised by which
/// number blew. They share a shape — name the budget, say the file was
/// not written, say who is unaffected — and differ exactly where the
/// remedy differs, which is the part an operator acts on. See
/// [`REASON_NATS_STORAGE_BUDGET`] for why that difference is real rather
/// than cosmetic.
fn nats_budget_refusal_condition(e: &ReconcileError) -> Option<(&'static str, String)> {
    match e {
        // The cluster is out of JetStream memory budget, so the file the
        // server would have to load is one it cannot fully honour — and
        // the render was refused BEFORE it was written, which is what
        // keeps every namespace already on the installed file working.
        ReconcileError::NatsMemoryBudget(detail) => Some((
            REASON_NATS_MEMORY_BUDGET,
            format!(
                "the shared NATS server has no JetStream memory budget left for this \
                 namespace's account: {detail}. Every namespace with a jetstream claim \
                 reserves memory on the one server, so the remedy is to remove a \
                 jetstream namespace (or move to a larger tier) — not to change this \
                 application's declaration. The accounts file was NOT written, so every \
                 namespace already on the server keeps working."
            ),
        )),
        // The file-storage twin. Same refusal, same preserved-file
        // guarantee, different remedy: `max_file` is the summed,
        // ceiling-clamped `size` of the live claims, so lowering a `size`
        // somewhere in the cluster genuinely frees budget here — which it
        // frequently cannot on the memory axis, where a per-namespace
        // floor holds the reservation up.
        ReconcileError::NatsStorageBudget(detail) => Some((
            REASON_NATS_STORAGE_BUDGET,
            format!(
                "the shared NATS server has no JetStream disk budget left for this \
                 namespace's account: {detail}. Every namespace with a jetstream claim \
                 is promised part of the one server's volume, so the namespace named on \
                 this claim need not be the one that filled it: lower a `size` on a \
                 jetstream need anywhere in the cluster, remove a jetstream namespace, \
                 or move to a larger tier. The accounts file was NOT written, so every \
                 namespace already on the server keeps working."
            ),
        )),
        _ => None,
    }
}

/// Whether ONE applied NACK object (`Stream` or `Consumer`) is reported
/// live by the nack controller: `status.conditions[type=Ready].status ==
/// "True"`.
///
/// Reads the CONDITION, never `observedGeneration` alone or mere
/// existence of the object. The CR existing proves only that the
/// provisioner's own apply succeeded — the whole failure this gate exists
/// for (2.5e's first walk) is a `Stream` CR sitting happily in etcd while
/// no stream exists in NATS, because the controller that would create it
/// cannot connect. `Ready` is the only field that distinguishes those.
///
/// Absent status → `false`: a freshly applied object has no conditions
/// yet, and "not observed yet" is exactly "not ready".
pub(crate) fn nack_object_ready(obj: &DynamicObject) -> bool {
    if !obj
        .data
        .pointer("/status/conditions")
        .and_then(Value::as_array)
        .is_some_and(|conds| {
            conds.iter().any(|c| {
                c.pointer("/type").and_then(Value::as_str) == Some("Ready")
                    && c.pointer("/status").and_then(Value::as_str) == Some("True")
            })
        })
    {
        return false;
    }
    if let (Some(gen), Some(obs)) = (
        obj.metadata.generation,
        obj.data
            .pointer("/status/observedGeneration")
            .and_then(Value::as_i64),
    ) {
        if obs < gen {
            return false;
        }
    }
    true
}

/// NACK's OWN explanation for a not-yet-ready object, lifted off its
/// `Ready` condition as `reason: message`. `None` while NACK has not
/// observed the object at all (no conditions yet — the ordinary first
/// pass, which needs no explanation beyond "just applied").
///
/// **Carried into the claim's own status, not merely logged.** Without
/// it the gate says "applied but not yet created" and stops, leaving the
/// actual cause one `kubectl -n nats-system describe stream …` away in a
/// namespace an application's owner has no reason to look in and may not
/// be able to read. The 2.5e walk hit exactly this: a declared stream
/// that NACK refused with `insufficient storage resources available
/// (10047)` — the namespace account's `max_file` could not fit it —
/// presented identically to a stream that was simply still being
/// created.
pub(crate) fn nack_object_detail(obj: &DynamicObject) -> Option<String> {
    if let (Some(gen), Some(obs)) = (
        obj.metadata.generation,
        obj.data
            .pointer("/status/observedGeneration")
            .and_then(Value::as_i64),
    ) {
        if obs < gen {
            return Some(format!(
                "ObservedGenerationLag: nack observed generation {obs}, waiting for {gen}"
            ));
        }
    }
    let conds = obj
        .data
        .pointer("/status/conditions")
        .and_then(Value::as_array)?;
    let cond = conds
        .iter()
        .find(|c| c.pointer("/type").and_then(Value::as_str) == Some("Ready"))?;
    let reason = cond
        .pointer("/reason")
        .and_then(Value::as_str)
        .unwrap_or("NotReady");
    match cond.pointer("/message").and_then(Value::as_str) {
        Some(m) if !m.is_empty() => Some(format!("{reason}: {m}")),
        _ => Some(reason.to_string()),
    }
}

/// One outstanding object as it appears in the claim's status message:
/// `Kind/name` on its own while NACK has said nothing yet, and
/// `Kind/name (reason: message)` once it has. Split out so the two call
/// sites (Stream and Consumer) cannot drift into two formats.
fn pending_label(kind: &str, name: &str, detail: Option<String>) -> String {
    match detail {
        Some(d) => format!("{kind}/{name} ({d})"),
        None => format!("{kind}/{name}"),
    }
}

/// The actionable `Ready=False` message for the
/// [`REASON_AWAITING_STREAM_CREATION`] gate — names the objects actually
/// outstanding rather than a bare "not ready" a reader could mistake for
/// a transient stall like [`REASON_AWAITING_NATS_READY`]'s.
fn stream_creation_pending_message(pending: &[String]) -> String {
    format!(
        "{} declared jetstream object(s) are applied but not yet created in NATS by the nack \
         controller ({}) — the application is held unready deliberately: with \
         dynamicStreams disabled it cannot create them itself and would fail at runtime with \
         JetStream errors naming nothing about the cause",
        pending.len(),
        pending.join(", ")
    )
}

/// The bidirectional `PlatformStack.spec.overrides.nats` decision (2.5d
/// Task 6): "the provisioner and a human operator write the same override
/// key. Stamp on enable, clear in the same patch on disable, and never
/// disable while it is absent — an operator who turned NATS on by hand
/// keeps it." `None` means no patch is needed at all (already in the
/// desired state, or a disable the provisioner must not perform).
///
/// Only the `desired_enabled: true` direction has a caller in this task
/// set — `provision_nats` never turns the component back off (there is no
/// GC/reap path for NATS yet, the same way dragonfly's own shared-backend
/// reaper (`reaper.rs`, ADR 0042 §9) came well after dragonfly's own first
/// provisioning task). The `false` direction is implemented and tested
/// here exactly as specified so the contract exists in one place the day a
/// reap task needs it, rather than being designed under time pressure
/// then.
fn nats_override_patch(
    desired_enabled: bool,
    currently_enabled: bool,
    annotation_present: bool,
) -> Option<Value> {
    if desired_enabled {
        if currently_enabled {
            None
        } else {
            Some(json!({
                "metadata": {"annotations": {NATS_AUTO_ENABLED_ANNOTATION: "true"}},
                "spec": {"overrides": {"nats": {"enabled": true}}},
            }))
        }
    } else if currently_enabled && annotation_present {
        Some(json!({
            "metadata": {"annotations": {NATS_AUTO_ENABLED_ANNOTATION: Value::Null}},
            "spec": {"overrides": {"nats": {"enabled": false}}},
        }))
    } else {
        None
    }
}

/// Base64-decode `secret.data.<key>` off an ALREADY-FETCHED Secret
/// `DynamicObject`. `Ok(None)` when the key (or the whole `data` object)
/// is absent — distinct from [`acl_reconcile::read_secret_key`], which
/// does its own GET and errors on a missing SECRET; every call site here
/// has already fetched the secret as part of a read-or-create /
/// byte-stable-compare decision and needs to decode what it already has.
pub(crate) fn decoded_secret_key(
    secret: &DynamicObject,
    key: &str,
) -> Result<Option<String>, ReconcileError> {
    let Some(raw) = secret
        .data
        .pointer(&format!("/data/{key}"))
        .and_then(Value::as_str)
    else {
        return Ok(None);
    };
    let decoded = base64::engine::general_purpose::STANDARD
        .decode(raw)
        .map_err(|e| ReconcileError::Provisioning(format!("Secret key {key} not base64: {e}")))?;
    Ok(Some(String::from_utf8(decoded).map_err(|e| {
        ReconcileError::Provisioning(format!("Secret key {key} not UTF-8: {e}"))
    })?))
}

/// Idempotently ensure the `nats` platform-stack component is enabled,
/// stamping [`NATS_AUTO_ENABLED_ANNOTATION`] in the SAME patch (2.5d Task
/// 6, ADR 0061 §1 ("Deployment") step 3). Reads the `PlatformStack` singleton first so
/// an already-enabled cluster's steady-state claims never send a spurious
/// write every reconcile — `nats_override_patch`'s own no-op branch.
async fn ensure_nats_component_enabled(client: &Client) -> Result<(), ReconcileError> {
    let ps_api: Api<operator_core::PlatformStack> =
        Api::namespaced(client.clone(), PLATFORMSTACK_NAMESPACE);
    let current = ps_api.get(PLATFORMSTACK_NAME).await?;
    let currently_enabled = current
        .spec
        .overrides
        .as_ref()
        .and_then(|o| o.get("nats"))
        .and_then(|o| o.enabled)
        .unwrap_or(false);
    let annotation_present = current
        .metadata
        .annotations
        .as_ref()
        .is_some_and(|a| a.contains_key(NATS_AUTO_ENABLED_ANNOTATION));

    let Some(patch) = nats_override_patch(true, currently_enabled, annotation_present) else {
        return Ok(());
    };
    ps_api
        .patch(
            PLATFORMSTACK_NAME,
            &PatchParams::default(),
            &Patch::Merge(&patch),
        )
        .await?;
    info!("stamped nats-auto-enabled and enabled the nats platform-stack component");
    Ok(())
}

/// Read `.status.readyReplicas` off the `nats` StatefulSet (2.5d Task 6,
/// ADR 0061 §1 ("Deployment") step 4). `0` both when the StatefulSet does not exist yet
/// (Argo CD has not synced the newly-enabled component) and when it exists
/// with zero ready pods — both are "not ready," and `provision_nats`
/// treats them identically (requeue, never an error: a not-yet-synced
/// component is an expected transient state on the very first jetstream
/// claim, not a reconcile failure).
async fn nats_statefulset_ready_replicas(
    client: &Client,
    nats_ns: &str,
) -> Result<i32, ReconcileError> {
    let api: Api<StatefulSet> = Api::namespaced(client.clone(), nats_ns);
    let ready = api
        .get_opt(NATS_STATEFULSET_NAME)
        .await?
        .and_then(|sts| sts.status)
        .and_then(|s| s.ready_replicas)
        .unwrap_or(0);
    Ok(ready)
}

/// Derive + write the WHOLE `nats-accounts` Secret from the live,
/// cluster-wide jetstream `ResourceClaim` set (2.5d Task 10, ADR 0061 §3).
/// Four properties, each with its own test in this module:
///
/// - **Sole writer, whole derivation, never patched.** Rebuilt from
///   scratch every call and written via [`Api::replace`] (full-object
///   PUT) or [`Api::create`], never `Patch::Merge`/`Patch::Apply` of a
///   fragment — a partial write could never remove a revoked user's line.
/// - **Byte-stable — an unchanged derivation performs NO write at all.**
///   The freshly rendered content is compared against the Secret's own
///   CURRENT `data.accounts.conf` before any write call; identical
///   content skips the API call entirely.
/// - **resourceVersion precondition — a stale writer fails rather than
///   clobbering.** [`Api::replace`] carries the resourceVersion this
///   function just read; the apiserver 409s a writer racing a newer one.
///   Leader election already serializes this controller's own reconciles
///   (`apprafter-operator/src/main.rs`'s leadership gate, plus
///   `ControllerConfig::default().concurrency(1)` on this controller in
///   `lib.rs`, confirmed by reading both before writing this), so this is
///   defence against a STALE LEADER that has not yet realised it lost
///   leadership, not against concurrency healthy operation ever produces.
/// - **Blast radius is the whole cluster, not one namespace.** Every
///   namespace's accounts live in ONE file — any claim change ANYWHERE
///   forces a re-render of the WHOLE thing (this function always lists
///   every jetstream claim cluster-wide). A deny vector's own CONTENTS
///   still depend only on claims within ITS OWN namespace
///   (`nats_accounts::deny_vector`) — re-deriving the whole file on every
///   call is not the same as every namespace's rendered BYTES changing;
///   most blocks come out byte-identical to before, which is exactly what
///   the byte-stable property above is protecting.
///
/// **Scope note — not in the Task 6/9/10/11 brief**: this only re-derives
/// when SOME claim's own `provision_nats` pass calls it — a claim
/// DELETION does not, on its own, trigger a re-render (no periodic or
/// poke-driven loop exists for NATS the way `acl_reconcile.rs` provides
/// for dragonfly). A deleted claim's line is dropped from the file only
/// the next time some OTHER claim's own reconcile calls this function.
/// Flagged as a follow-up, the same way `component_nats.cue`'s own
/// comments flag its unenforced gaps rather than leaving them unmentioned.
/// Task 10's byte-stable property, pulled out as a pure, named comparison:
/// an unchanged derivation performs NO write at all. `None` (no existing
/// Secret — a namespace's first render, or the accounts Secret has never
/// been created) is always "changed" — there is nothing to compare
/// against, so there is no "unchanged" to claim.
fn accounts_file_unchanged(existing: Option<&str>, rendered: &str) -> bool {
    existing == Some(rendered)
}

pub(crate) async fn reconcile_accounts_secret(
    ctx: &Arc<Context>,
    nats_ns: &str,
    ceiling_bytes: u64,
    size_bytes: &BTreeMap<String, u64>,
) -> Result<String, ReconcileError> {
    let all_claims: Vec<ResourceClaim> = Api::<ResourceClaim>::all(ctx.client.clone())
        .list(&Default::default())
        .await?
        .items;

    // Per-claim views AND their own connection-Secret password, correlated
    // by calling `claim_views` one claim at a time — a batch call's
    // `filter_map` does not preserve an index a caller could zip back
    // against `all_claims`, and each claim's own k8s object name (needed
    // to find ITS connection Secret) is not part of `ClaimView` at all.
    let mut claims = Vec::new();
    let mut passwords: BTreeMap<String, String> = BTreeMap::new();
    let mut claim_users: BTreeMap<String, Vec<(String, String)>> = BTreeMap::new();
    for c in &all_claims {
        let Some(cv) = nats::claim_views(std::slice::from_ref(c), size_bytes)
            .into_iter()
            .next()
        else {
            continue;
        };
        let conn_ns = c.metadata.namespace.clone().unwrap_or_default();
        let conn_name = connection_secret_name(&c.name_any());
        let conn_api: Api<DynamicObject> =
            Api::namespaced_with(ctx.client.clone(), &conn_ns, &secret_ar());
        let Some(secret) = conn_api.get_opt(&conn_name).await? else {
            continue;
        };
        let Some(pass) = decoded_secret_key(&secret, "pass")? else {
            continue;
        };
        let active_user = decoded_secret_key(&secret, "user")?
            .filter(|u| !u.is_empty())
            .unwrap_or_else(|| cv.user());
        let mut users = vec![(active_user.clone(), pass.clone())];

        // WI-223: during Preparing/Rolling, include any staged next/previous
        // user from the companion `<conn>-rot` Secret so both credentials stay
        // valid simultaneously across SIGHUP reload and pod rollout.
        let rot_name = crate::rotation::rotation_secret_name(&conn_name);
        if let Some(rot_sec) = conn_api.get_opt(&rot_name).await? {
            for (u_key, p_key) in [("nextUser", "nextPass"), ("prevUser", "prevPass")] {
                if let (Some(u), Some(p)) = (
                    decoded_secret_key(&rot_sec, u_key)?.filter(|s| !s.is_empty()),
                    decoded_secret_key(&rot_sec, p_key)?.filter(|s| !s.is_empty()),
                ) {
                    if !users.iter().any(|(eu, _)| eu == &u) {
                        users.push((u, p));
                    }
                }
            }
        }

        // Keep user order deterministic so `accounts.conf` stays byte-identical
        // when `connectionSecret` switches from `prevUser` to `nextUser`.
        users.sort_by(|a, b| a.0.cmp(&b.0));

        passwords.insert(cv.user(), pass);
        claim_users.insert(cv.user(), users);
        claims.push(cv);
    }

    // The per-namespace management user's password — read-or-create,
    // shared/platform-scoped, deliberately NOT claim-owned (deleting the
    // last claim in a namespace must not delete the identity a future
    // claim there would need again). See `nats::mgr_secret_name`'s own
    // doc: the ADR names `mgr_<ns>` and its home (`nats-system`) but not
    // how its password is sourced, and `render_account` refuses to render
    // ANY account whose mgr password is empty — so this gap had to be
    // closed one way or another before this function could work at all.
    let mut namespaces: Vec<String> = claims.iter().map(|c| c.namespace.clone()).collect();
    namespaces.sort();
    namespaces.dedup();
    for namespace in &namespaces {
        let mgr_user = nats_accounts::mgr_user(namespace);
        let secret_name = nats::mgr_secret_name(namespace);
        let mgr_api: Api<DynamicObject> =
            Api::namespaced_with(ctx.client.clone(), nats_ns, &secret_ar());
        // Read-or-create. There is deliberately NO "add the missing `user`
        // key" self-heal branch here (2.5f): 2.5e's `Account` CR points
        // `spec.user.user` at a `user` KEY inside this Secret, and part 2
        // wrote the object with `password` only — but `needs.jetstream`
        // has never been released, so no cluster anywhere holds a Secret
        // written by that intermediate code. The branch was unreachable
        // and untested; it was deleted rather than carried.
        let pass = match mgr_api.get_opt(&secret_name).await? {
            Some(existing) => decoded_secret_key(&existing, "password")?.unwrap_or_default(),
            None => {
                let fresh = generate_password();
                let obj = nats::mgr_secret_object(&secret_name, nats_ns, &mgr_user, &fresh);
                mgr_api
                    .patch(&secret_name, &apply_params(), &Patch::Apply(&obj))
                    .await?;
                fresh
            }
        };

        // 2.5e Task 2: ensure this namespace's Account CR — the
        // connection configuration NACK reads to authenticate as
        // mgr_<ns> when it creates/updates Stream/Consumer objects in
        // this account (ADR 0061 §1/§8). Idempotent SSA-apply, safe
        // every pass: fully deterministic given (namespace,
        // mgr_secret_name), no drift risk from re-applying.
        //
        // Soft-gated on the jetstream.nats.io CRDs being Established:
        // SKIP rather than fail this whole function on a cluster where
        // NACK has not synced yet — the accounts-file write below must
        // always complete regardless, and this namespace's Account CR
        // is retried the next time any claim's reconcile calls this
        // function (there is no separate resync loop for it, the same
        // scope note this function's own doc already carries for claim
        // deletion).
        if jetstream_crds_established(&ctx.client).await? {
            let account_api: Api<DynamicObject> =
                Api::namespaced_with(ctx.client.clone(), nats_ns, &jetstream_account_ar());
            let server_url =
                format!("nats://{NATS_STATEFULSET_NAME}.{nats_ns}.svc:{NATS_CLIENT_PORT}");
            let account_obj = nats::account_object(namespace, nats_ns, &server_url, &secret_name);
            account_api
                .patch(
                    &nats::account_k8s_name(namespace),
                    &apply_params(),
                    &Patch::Apply(&account_obj),
                )
                .await?;
        }

        passwords.insert(mgr_user, pass);
    }

    let rendered = nats_accounts::render_accounts_file_with_users(
        &claims,
        ceiling_bytes,
        NATS_GLOBAL_BUDGET_BYTES_FALLBACK,
        NATS_MEMORY_BUDGET_BYTES_FALLBACK,
        &|user| passwords.get(user).cloned().unwrap_or_default(),
        &|cv| {
            claim_users.get(&cv.user()).cloned().unwrap_or_else(|| {
                let u = cv.user();
                let p = passwords.get(&u).cloned().unwrap_or_default();
                vec![(u, p)]
            })
        },
    )
    // Which refusals a CLAIM is told about rather than only the log, and
    // which stay log-only — see `accounts_render_refusal`'s own doc.
    .map_err(accounts_render_refusal)?;

    let secret_api: Api<DynamicObject> =
        Api::namespaced_with(ctx.client.clone(), nats_ns, &secret_ar());
    let existing = secret_api.get_opt(NATS_ACCOUNTS_SECRET_NAME).await?;

    let current_accounts_conf = match &existing {
        Some(s) => decoded_secret_key(s, NATS_ACCOUNTS_SECRET_KEY)?,
        None => None,
    };
    if accounts_file_unchanged(current_accounts_conf.as_deref(), &rendered) {
        return Ok(rendered);
    }

    let mut body = nats::accounts_secret_object(NATS_ACCOUNTS_SECRET_NAME, nats_ns, &rendered);
    match existing {
        Some(current) => {
            // resourceVersion precondition (see this function's own doc):
            // `replace` is a full-object PUT that the apiserver rejects
            // with 409 if this resourceVersion is stale — unlike
            // `Patch::Apply`'s `force()` semantics used everywhere ELSE in
            // this crate, which carry no such protection.
            body["metadata"]["resourceVersion"] = json!(current.resource_version());
            let obj: DynamicObject = serde_json::from_value(body)?;
            secret_api
                .replace(NATS_ACCOUNTS_SECRET_NAME, &PostParams::default(), &obj)
                .await?;
        }
        None => {
            let obj: DynamicObject = serde_json::from_value(body)?;
            secret_api.create(&PostParams::default(), &obj).await?;
        }
    }
    Ok(rendered)
}

/// Delete `pod/nats-0` at most once per rendered `accounts.conf` (and never
/// faster than [`NATS_RECLAIM_RESTART_COOLDOWN`]) when `render_accounts_file`
/// proved active accounts fit the server's memory store yet `nats-server`
/// reports `NoAccountJetstream` after SIGHUP reload — upstream
/// `nats-io/nats-server#5459` workaround tracked in
/// `scripts/upstream-pins.json#image-nats`.
async fn try_restart_nats_pod_for_memory_reclaim(
    ctx: &Arc<Context>,
    claim: &ResourceClaim,
    ns: &str,
    name: &str,
    nats_ns: &str,
    rendered_accounts: &str,
) -> bool {
    let now = tokio::time::Instant::now();
    {
        let mut guard = ctx
            .nats_restart_guard
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if guard.last_accounts_conf.as_deref() == Some(rendered_accounts) {
            return false;
        }
        if guard
            .last_restart_at
            .is_some_and(|t| now.saturating_duration_since(t) < NATS_RECLAIM_RESTART_COOLDOWN)
        {
            return false;
        }
        guard.last_accounts_conf = Some(rendered_accounts.to_string());
        guard.last_restart_at = Some(now);
    }

    let pod_name = format!("{NATS_STATEFULSET_NAME}-0");
    let pods: Api<k8s_openapi::api::core::v1::Pod> = Api::namespaced(ctx.client.clone(), nats_ns);
    match pods.delete(&pod_name, &DeleteParams::default()).await {
        Ok(_) => {
            warn!(
                %name, %ns, %nats_ns, pod = %pod_name,
                "restarting nats pod to reclaim JetStream memory leaked by removed accounts across SIGHUP (nats-server#5459 workaround)"
            );
        }
        Err(kube::Error::Api(ae)) if ae.code == 404 => {
            warn!(
                %name, %ns, %nats_ns, pod = %pod_name,
                "nats pod already absent while triggering JetStream memory reclaim restart (nats-server#5459 workaround)"
            );
        }
        Err(e) => {
            warn!(
                %name, %ns, %nats_ns, pod = %pod_name, error = %e,
                "failed to delete nats pod for memory reclaim (falling back to NatsMemoryBudgetExceeded)"
            );
            let mut guard = ctx
                .nats_restart_guard
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if guard.last_accounts_conf.as_deref() == Some(rendered_accounts) {
                guard.last_accounts_conf = None;
                guard.last_restart_at = None;
            }
            return false;
        }
    }

    let recorder = {
        let reporter = kube::runtime::events::Reporter {
            controller: EVENT_REPORTER_CONTROLLER.into(),
            instance: std::env::var("POD_NAME").ok(),
        };
        let reference: k8s_openapi::api::core::v1::ObjectReference = claim.object_ref(&());
        operator_core::events::ObjectRecorder::new(ctx.client.clone(), reporter, reference)
    };
    let ev = kube::runtime::events::Event {
        type_: kube::runtime::events::EventType::Warning,
        reason: "NatsAccountMemoryReclaim".into(),
        note: Some(format!(
            "restarted {pod_name} in {nats_ns} to reclaim JetStream memory leaked by removed accounts across SIGHUP (nats-server#5459 workaround)"
        )),
        action: "RestartNatsPod".into(),
        secondary: None,
    };
    if let Err(e) = recorder.publish(ev).await {
        warn!(%name, %ns, error = %e, "failed to publish NatsAccountMemoryReclaim event (continuing)");
    }
    true
}

/// Provision a `nats` (`needs.jetstream`) claim (2.5d Tasks 6/9/10, ADR
/// 0061).
///
/// The literal ADR 0061 §1 ("Deployment") ordering is four steps ("nats-system already
/// exists — nothing to create; write the nats-accounts Secret;
/// merge-patch enable + stamp; await StatefulSet readiness") plus
/// verify-then-ready. This function adds ONE step ahead of "write the
/// accounts Secret" that is NOT in that literal brief: read-or-create
/// THIS claim's own connection Secret first, so its password is STABLE
/// across retries before it is ever fed into the accounts-file render.
///
/// Why that addition is necessary, not optional: `provision_cloudnativepg`
/// (this file) calls `generate_password()` fresh on EVERY not-yet-ready
/// reconcile pass and unconditionally re-applies the password Secret —
/// safe there because CNPG's own controller re-syncs the role's actual
/// password reactively, with no config-reload lag involved. NATS has no
/// such reactive sync: the server picks up a changed accounts file only
/// on its own SIGHUP reload, which is asynchronous and exactly what
/// step 5 below is built to tolerate. If THIS claim's own password
/// changed on every retry the way CNPG's does, every retry would
/// invalidate the very credential the PREVIOUS attempt was waiting on the
/// reload to pick up — and could livelock if the reload ever takes longer
/// than the retry interval. Dragonfly's admin-Secret read-or-create is
/// the closer precedent here, not CNPG's blind regenerate.
async fn provision_nats(
    ctx: &Arc<Context>,
    claim: &Arc<ResourceClaim>,
    ns: &str,
    name: &str,
    provider: &ServiceProvider,
) -> Result<Action, ReconcileError> {
    let object_name = cnpg::k8s_name(ns, name);
    if !ensure_retained_claim_adoption_allowed(ctx, claim, ns, name, &object_name).await? {
        return Ok(Action::requeue(Duration::from_secs(30)));
    }
    let cfg = provider.spec.config.clone().unwrap_or_else(|| json!({}));
    let nats_ns = cfg
        .pointer("/namespace")
        .and_then(Value::as_str)
        .unwrap_or(DEFAULT_NATS_SYSTEM_NAMESPACE)
        .to_string();
    let size_bytes = nats::size_bytes_map(&cfg);
    let ceiling_bytes = cfg
        .pointer("/ceilingBytes")
        .and_then(Value::as_u64)
        .unwrap_or(u64::MAX);

    let cv = nats::claim_views(std::slice::from_ref(claim.as_ref()), &size_bytes)
        .into_iter()
        .next()
        .ok_or_else(|| {
            ReconcileError::Provisioning(format!(
                "{name}: matched to the nats backend but is not a well-formed jetstream claim \
                 (missing spec.jetstream or its declaring Application ownerReference)"
            ))
        })?;

    info!(%name, %ns, %nats_ns, account = %cv.account(), "provisioning nats (jetstream) claim");

    // Read-or-create this claim's own connection Secret (see this
    // function's own doc for why this precedes the ADR's literal step 2).
    //
    // **Deliberate deviation from ADR 0061 §8 ("Lifecycle"), recorded here
    // so a reader comparing against the ADR does not "fix" it**: §8 orders
    // the connection Secret LAST — after verify, after the partial status
    // write, after applying the NACK CRs — not first. This function writes
    // it here, before verify, because the ADR's own ordering implicitly
    // assumes the claim's password is decided once (as part of "derive and
    // write the accounts file") and simply carried forward; this codebase
    // has no in-memory place to carry a value forward BETWEEN separate
    // reconcile invocations, so the Kubernetes Secret object itself is
    // what makes the password durable (read-or-create), and reusing this
    // object for that means creating it here rather than at the end.
    //
    // This is safe despite jumping the §8 order: this object's existence
    // alone exposes nothing to a consumer — only the TERMINAL status write
    // (further down, which does not run until after the stream-creation
    // gate below also passes) sets `status.connectionSecretRef`, which is
    // the field the renderer actually reads to wire a Secret into a pod.
    // An unready claim's connection Secret sits in its own namespace,
    // unreferenced, exactly as it would if this write happened last.
    let conn_secret_name = connection_secret_name(name);
    let conn_api: Api<DynamicObject> = Api::namespaced_with(ctx.client.clone(), ns, &secret_ar());
    let (active_user, pass) = match conn_api.get_opt(&conn_secret_name).await? {
        Some(existing) => (
            decoded_secret_key(&existing, "user")?
                .filter(|u| !u.is_empty())
                .unwrap_or_else(|| cv.user()),
            decoded_secret_key(&existing, "pass")?.unwrap_or_else(generate_password),
        ),
        None => (cv.user(), generate_password()),
    };

    let host = format!("{NATS_STATEFULSET_NAME}.{nats_ns}.svc");
    let owner_uid = claim.metadata.uid.clone().unwrap_or_default();
    let conn_secret = nats::connection_secret_object_with_user(
        &conn_secret_name,
        ns,
        &cv,
        &active_user,
        &pass,
        &host,
        NATS_CLIENT_PORT,
        &owner_uid,
        name,
    );
    conn_api
        .patch(
            &conn_secret_name,
            &apply_params(),
            &Patch::Apply(&conn_secret),
        )
        .await?;

    // Step 1 (ADR 0061 §1 ("Deployment")): `nats-system` already exists unconditionally
    // (2.5c's `namespaces.cue`) — nothing to create.

    // Step 2: derive + write the WHOLE accounts Secret from the live
    // cluster claim set (Task 10 — see `reconcile_accounts_secret`'s own
    // doc for the sole-writer / byte-stable / resourceVersion-precondition
    // / cluster-wide-blast-radius properties). Runs BEFORE the component is
    // ever enabled: the server `include`s this file at boot, and a
    // missing/incomplete file is fatal on the very first start.
    let existing_status = claim.status.as_ref();
    let was_ready = existing_status.and_then(|s| s.ready) == Some(true);
    let prior_conn_secret = existing_status.and_then(|s| s.connection_secret_ref.as_deref());
    let prior_observed_generation = existing_status.and_then(|s| s.observed_generation);
    let pending_fields = ClaimStatusFields {
        conn_secret_name: prior_conn_secret,
        observed_generation: prior_observed_generation,
        ..Default::default()
    };
    let prior: Vec<ResourceClaimCondition> = existing_status
        .and_then(|s| s.conditions.clone())
        .unwrap_or_default();

    let rendered_accounts =
        match reconcile_accounts_secret(ctx, &nats_ns, ceiling_bytes, &size_bytes).await {
            Ok(rendered) => rendered,
            Err(e) => {
                // A global budget is exhausted, so the file the server would have
                // to load is one it cannot fully honour — and the render was
                // refused BEFORE it was written, which is what keeps every
                // namespace already on the installed file working. Say so on the
                // claim: the alternative (propagating the error) leaves this
                // claim sitting at whatever reason it last had, with the real
                // cause visible only in the controller's log.
                let Some((reason, message)) = nats_budget_refusal_condition(&e) else {
                    return Err(e);
                };
                let cond = ready_condition("False", reason, &message, &prior);
                patch_status_if_changed(&ctx.client, claim, ns, name, cond, pending_fields).await?;
                return Ok(Action::requeue(Duration::from_secs(60)));
            }
        };

    // Step 3: merge-patch `PlatformStack.spec.overrides.nats.enabled=true`,
    // stamping the bidirectional annotation — idempotent no-op once
    // already on (`nats_override_patch`, `ensure_nats_component_enabled`).
    ensure_nats_component_enabled(&ctx.client).await?;

    // Step 4: await StatefulSet readiness. Unlike dragonfly/cnpg (always-on
    // controllers reacting to a lazy CR within seconds), the FIRST claim
    // to enable this component is the first time it exists AT ALL — Argo
    // CD's own sync cadence plus the pod's JetStream store init make an
    // EXPLICIT wait warranted here in a way it is not for the other
    // backends.
    let accounts_secret_written = true; // unconditional, just above
    let component_enabled = true; // unconditional, just above
    let ready_replicas = nats_statefulset_ready_replicas(&ctx.client, &nats_ns).await?;
    let statefulset_ready = ready_replicas > 0;
    if next_nats_bootstrap_step(
        accounts_secret_written,
        component_enabled,
        statefulset_ready,
        false,
        false,
    ) == NatsBootstrapStep::AwaitStatefulSetReady
    {
        let cond = ready_condition(
            "False",
            REASON_AWAITING_NATS_COMPONENT,
            &format!(
                "waiting for the {NATS_STATEFULSET_NAME} StatefulSet in {nats_ns} to report a \
                 ready replica"
            ),
            &prior,
        );
        patch_status_if_changed(&ctx.client, claim, ns, name, cond, pending_fields).await?;
        return Ok(Action::requeue(Duration::from_secs(30)));
    }

    // Step 5: verify-then-ready. A NATS permissions violation on the reply
    // inbox delivers NO error signal — the request simply never gets a
    // reply, riding `NatsClient`'s own production request timeout (see
    // `nats_client.rs` for the deliberate value and why) — so the FIRST
    // attempt right after a fresh accounts-file write will often ride
    // that stall before requeueing here. Expected, not a bug: the server
    // may not have finished its SIGHUP reload yet.
    let user = active_user;
    let inbox_prefix = cv.inbox_prefix();
    let url = format!("nats://{host}:{NATS_CLIENT_PORT}");
    let readiness =
        crate::nats_client::user_readiness(ctx.nats.as_ref(), &url, &user, &pass, &inbox_prefix)
            .await;
    let user_verified = readiness == crate::nats_client::UserReadiness::Ready;
    if next_nats_bootstrap_step(
        accounts_secret_written,
        component_enabled,
        statefulset_ready,
        user_verified,
        false,
    ) == NatsBootstrapStep::VerifyUserReady
    {
        if readiness == crate::nats_client::UserReadiness::NoAccountJetstream
            && try_restart_nats_pod_for_memory_reclaim(
                ctx,
                claim,
                ns,
                name,
                &nats_ns,
                &rendered_accounts,
            )
            .await
        {
            let cond = ready_condition(
                "False",
                REASON_AWAITING_NATS_READY,
                &format!(
                    "restarting {NATS_STATEFULSET_NAME}-0 in {nats_ns} to reclaim JetStream memory from removed accounts (upstream nats-server SIGHUP workaround)"
                ),
                &prior,
            );
            patch_status_if_changed(&ctx.client, claim, ns, name, cond, pending_fields).await?;
            return Ok(Action::requeue(Duration::from_secs(15)));
        }
        let (reason, message) = nats_verify_failure_condition(readiness, &user, &cv.account());
        let cond = ready_condition("False", reason, &message, &prior);
        patch_status_if_changed(&ctx.client, claim, ns, name, cond, pending_fields).await?;
        return Ok(Action::requeue(Duration::from_secs(30)));
    }

    // Step 6 (2.5e Task 3, ADR 0061 §8): apply this claim's OWN declared
    // Stream/Consumer CRs via NACK. Gated on the jetstream.nats.io CRDs
    // being Established — a Stream applied before nack has synced its
    // CRDs returns NoKindMatch. Runs AFTER verify, matching ADR §8's own
    // literal order (accounts file -> verify -> NACK CRs -> ready): verify
    // is a general canary for "is this account healthy at all," and
    // there is no reason to attempt NACK CR application against an
    // account that just failed it.
    if !jetstream_crds_established(&ctx.client).await? {
        let cond = ready_condition(
            "False",
            REASON_AWAITING_NACK_CRDS,
            "waiting for the jetstream.nats.io CRDs (the nack component) to be Established",
            &prior,
        );
        patch_status_if_changed(&ctx.client, claim, ns, name, cond, pending_fields).await?;
        return Ok(Action::requeue(Duration::from_secs(30)));
    }

    // Step 6a (2.5f, ADR 0061 §5/§6/§7): observe the account ONCE — the
    // inventory, the capture detector and the quota pre-flight all run off
    // this single `STREAM.LIST`. It has to happen HERE, after verify (so
    // there is a live server to ask) and before the `Stream` CRs below (so
    // a declaration that cannot fit is refused by us, with the account's
    // actual numbers, rather than by nats-server with `insufficient
    // storage resources available (10047)` — which names neither the
    // quota nor what exhausted it).
    //
    // `None` means the observation failed, and the pre-flight then blocks
    // NOTHING. That is the deliberate direction: an unobservable account
    // falls back to exactly the pre-2.5f behaviour (apply, and let NACK
    // report whatever the server says), never to refusing work on a guess.
    let signals = refresh_jetstream_signals(ctx, claim, ns, name, &cfg).await;
    let quota_blocked: Vec<String> = signals
        .as_ref()
        .map(|s| s.quota.blocked.clone())
        .unwrap_or_default();
    if !quota_blocked.is_empty() {
        let quota = signals
            .as_ref()
            .map(|s| s.quota.clone())
            .unwrap_or_default();
        let cond = ready_condition(
            "False",
            REASON_JETSTREAM_QUOTA_EXCEEDED,
            &format!(
                "declared stream(s) {} were not created: the {} account promises {} bytes of \
                 file quota and {} are already committed. This claim is held unready \
                 deliberately — creating the rest and reporting Ready would leave the \
                 application running against streams that do not exist.",
                quota_blocked.join(", "),
                cv.account(),
                quota.budget_bytes,
                quota.reserved_bytes
            ),
            &prior,
        );
        patch_status_if_changed(&ctx.client, claim, ns, name, cond, pending_fields).await?;
        return Ok(Action::requeue(Duration::from_secs(60)));
    }

    // Every declared object this claim applied that NACK has NOT yet
    // reported Ready. Collected as the applies happen (SSA returns the
    // stored object, status included) so the gate below costs no extra
    // round trip.
    let mut pending_objects: Vec<String> = Vec::new();

    let account_obj_name = nats::account_k8s_name(ns);
    let stream_api: Api<DynamicObject> =
        Api::namespaced_with(ctx.client.clone(), &nats_ns, &jetstream_stream_ar());
    let materialised = claim
        .spec
        .jetstream
        .as_ref()
        .map(|js| nats::materialised_streams(&cv.app, js))
        .unwrap_or_default();
    if !materialised.is_empty() {
        // 2.28: the DECLARED streams plus the DLQ-derived ones, from the same
        // `materialised_streams` list `claim_view` builds `ClaimView.streams`
        // from. Iterating `js.streams` here instead would create a DLQ in NATS
        // that the allow list, the deny vector, the quota sum and the capture
        // detector never heard of.
        for stream in &materialised {
            let max_bytes = nats::quantity_bytes(&stream.max_bytes).ok_or_else(|| {
                ReconcileError::Provisioning(format!(
                    "{name}: streams[{:?}].maxBytes {:?} is not a parseable quantity — the \
                     admission webhook should have rejected this before the claim was ever \
                     created",
                    stream.name, stream.max_bytes
                ))
            })?;
            let stream_body =
                nats::stream_object(ns, &nats_ns, &cv.app, stream, max_bytes, &account_obj_name);
            let applied = stream_api
                .patch(
                    &format!("{ns}-{}-{}", cv.app, stream.name),
                    &apply_params(),
                    &Patch::Apply(&stream_body),
                )
                .await?;
            if !nack_object_ready(&applied) {
                pending_objects.push(pending_label(
                    "Stream",
                    &nats_accounts::nats_stream_name(&cv.app, &stream.name),
                    nack_object_detail(&applied),
                ));
            }
        }
    }

    let consumer_api: Api<DynamicObject> =
        Api::namespaced_with(ctx.client.clone(), &nats_ns, &jetstream_consumer_ar());
    // 2.28: iterate the DECLARED entries, not the `ConsumeView`s — the view
    // carries only what the permission model needs, while the Consumer object
    // needs the whole tuning surface. The owner is resolved through the same
    // `consume_owner` the view uses, so the two cannot disagree about which
    // application's stream a `from`-less entry names.
    let declared_consumes: Vec<operator_core::JetStreamConsume> = claim
        .spec
        .jetstream
        .as_ref()
        .map(|js| js.consume.clone())
        .unwrap_or_default();
    for consume in &declared_consumes {
        let owner = nats::consume_owner(&cv.app, consume);
        let consumer_body =
            nats::consumer_object(ns, &nats_ns, &cv.app, consume, &owner, &account_obj_name);
        let cr_name =
            nats::consumer_k8s_name(ns, &cv.app, &owner, &consume.stream, &consume.durable);
        let applied = consumer_api
            .patch(&cr_name, &apply_params(), &Patch::Apply(&consumer_body))
            .await?;
        if !nack_object_ready(&applied) {
            pending_objects.push(pending_label(
                "Consumer",
                &format!(
                    "{}/{}",
                    nats_accounts::nats_stream_name(&owner, &consume.stream),
                    nats_accounts::nats_durable_name(&cv.app, &consume.durable),
                ),
                nack_object_detail(&applied),
            ));
        }
    }

    // Step 7 — the status guard (see `REASON_AWAITING_STREAM_CREATION`).
    // A claim that declared streams/consumers does NOT reach Ready until
    // NACK reports each of them live. `pending_objects` is empty by
    // construction for a claim that declared nothing (a bare
    // `needs: {jetstream: {}}`, or a `dynamicStreams: true` claim with no
    // declarations), so neither is gated here — this only ever holds back
    // a claim whose own declarations are not there yet.
    if next_nats_bootstrap_step(
        accounts_secret_written,
        component_enabled,
        statefulset_ready,
        user_verified,
        pending_objects.is_empty(),
    ) == NatsBootstrapStep::AwaitDeclaredObjectsReady
    {
        let cond = ready_condition(
            "False",
            REASON_AWAITING_STREAM_CREATION,
            &stream_creation_pending_message(&pending_objects),
            &prior,
        );
        patch_status_if_changed(&ctx.client, claim, ns, name, cond, pending_fields).await?;
        return Ok(Action::requeue(Duration::from_secs(30)));
    }

    // Step 7b: safely retire any legacy `{ns}-{app}-{durable}` Consumer CRs
    // created before stream-scoped naming. Sets `spec.preventDelete: true`,
    // waits until NACK observes it (`observedGeneration >= generation`), and
    // only then deletes the CR — keeping the claim Ready (without advancing
    // `observedGeneration`) so applications suffer zero downtime or cursor loss.
    let retiring_legacy =
        retire_legacy_consumer_crs(&consumer_api, ns, &cv.app, &declared_consumes).await?;
    if retiring_legacy {
        let cond = ready_condition(
            "True",
            "Provisioned",
            &format!("provisioned into account {} ({nats_ns})", cv.account()),
            &prior,
        );
        patch_status_if_changed(
            &ctx.client,
            claim,
            ns,
            name,
            cond,
            ClaimStatusFields {
                conn_secret_name: Some(&conn_secret_name),
                observed_generation: prior_observed_generation,
                ..Default::default()
            },
        )
        .await?;
        return Ok(Action::requeue(Duration::from_secs(10)));
    }

    // Refresh observed stream inventory if any newly materialised stream was
    // absent from the pre-apply snapshot (e.g. NACK marked it Ready before this
    // pass's SSA response returned).
    let missing_from_snapshot = signals.as_ref().is_some_and(|sig| {
        materialised.iter().any(|s| {
            let composed = nats_accounts::nats_stream_name(&cv.app, &s.name);
            !sig.inventory.declared.contains(&composed)
        })
    });
    if missing_from_snapshot {
        refresh_jetstream_signals(ctx, claim, ns, name, &cfg).await;
    }

    // Terminal status write.
    let cond = ready_condition(
        "True",
        "Provisioned",
        &format!("provisioned into account {} ({nats_ns})", cv.account()),
        &prior,
    );
    patch_status_if_changed(
        &ctx.client,
        claim,
        ns,
        name,
        cond,
        ClaimStatusFields {
            conn_secret_name: Some(&conn_secret_name),
            observed_generation: claim.metadata.generation,
            ..Default::default()
        },
    )
    .await?;

    if !was_ready && prior_conn_secret.is_none() {
        ctx.metrics
            .claim_provisioned_total
            .with_label_values(&["nats", ns])
            .inc();
    }
    ctx.metrics
        .reconcile_total
        .with_label_values(&[KIND, ns, "ok"])
        .inc();
    info!(%name, %ns, %user, "nats (jetstream) claim provisioned");

    Ok(Action::requeue(Duration::from_secs(300)))
}

// ---------------------------------------------------------------------------
// 2.5f — the observed-stream inventory, the capture detector and the
// conditions (ADR 0061 §5 "Detection", §7, §6 quota)
// ---------------------------------------------------------------------------
//
// **Where this runs, and why it is not simply the tail of
// `provision_nats`.** A ready claim never provisions again —
// `should_provision` returns false the moment `status.ready` is true — so
// anything living only in the provisioning path is computed once, at the
// moment a claim goes live, and never again. For a size sample that is a
// stale number (2.22d's own finding); for a capture detector it would mean
// the platform stops looking the instant there is something to look at.
//
// So this runs from BOTH: the 60s resync gate for a live claim (where ADR
// 0061 §5's "the provisioner resync that already lists the account's
// streams" actually is), and once inside `provision_nats`, where the
// `QuotaExceeded` pre-flight has to run BEFORE any `Stream` CR is applied.
// One listing per pass either way.

/// Gather one jetstream claim's signals: the namespace's declarations,
/// ONE `STREAM.LIST` as `mgr_<ns>`, and the pure rules in `nats.rs`.
///
/// `None` — never an error — on any missing input: an unreadable
/// management Secret, an unreachable server, a claim that is not
/// well-formed. Every caller treats that as "learned nothing this pass,"
/// which is the correct reading: the detector is an OBSERVER, and an
/// observer that cannot see must not be allowed to conclude. Returning an
/// error instead would fail reconciles for a server that is merely
/// restarting, and — worse — a `None` from `list_streams` must never be
/// read as "no streams", which would clear a live inventory and make
/// every capture condition vanish exactly when NATS is unhealthy.
async fn jetstream_signals_for(
    ctx: &Arc<Context>,
    claim: &ResourceClaim,
    ns: &str,
    cfg: &Value,
) -> Option<nats::JetStreamSignals> {
    let nats_ns = cfg
        .pointer("/namespace")
        .and_then(Value::as_str)
        .unwrap_or(DEFAULT_NATS_SYSTEM_NAMESPACE)
        .to_string();
    let size_bytes = nats::size_bytes_map(cfg);
    let ceiling_bytes = cfg
        .pointer("/ceilingBytes")
        .and_then(Value::as_u64)
        .unwrap_or(u64::MAX);

    let me = nats::claim_views(std::slice::from_ref(claim), &size_bytes)
        .into_iter()
        .next()?;

    // The whole NAMESPACE's claims, because legitimacy is a property of
    // the namespace's declarations as a SET, not of any one claim's — the
    // same input `render_accounts_file` takes, for the same reason.
    let listed = Api::<ResourceClaim>::namespaced(ctx.client.clone(), ns)
        .list(&Default::default())
        .await
        .ok()?
        .items;
    let mut peers = nats::claim_views(&listed, &size_bytes);
    // `me` MUST be in `peers`. It normally is (the list includes this
    // claim), but a claim mid-write can be missing from a cached list, and
    // several rules are wrong rather than merely incomplete without it:
    // `quota_verdict`'s budget would omit this claim's own `size`, and
    // `foreign_subject_captures` would stop recognising this
    // application's OWN dynamic streams as legitimate and report every one
    // of them as a capture.
    if !peers.iter().any(|p| p.app == me.app) {
        peers.push(me.clone());
    }

    let mgr_user = nats_accounts::mgr_user(ns);
    let mgr_secret = nats::mgr_secret_name(ns);
    let mgr_pass = match crate::acl_reconcile::read_secret_key(
        ctx,
        &nats_ns,
        &mgr_secret,
        "password",
    )
    .await
    {
        Ok(p) => p,
        Err(e) => {
            tracing::debug!(%ns, secret = %mgr_secret, %e, "jetstream inventory: no management credential this pass");
            return None;
        }
    };
    let url = format!("nats://{NATS_STATEFULSET_NAME}.{nats_ns}.svc:{NATS_CLIENT_PORT}");
    let observed = match ctx.nats.list_streams(&url, &mgr_user, &mgr_pass).await {
        Ok(s) => s,
        Err(e) => {
            tracing::debug!(%ns, %url, %e, "jetstream inventory: STREAM.LIST failed this pass");
            return None;
        }
    };

    let prior = claim
        .status
        .as_ref()
        .and_then(|s| s.conditions.clone())
        .unwrap_or_default();
    let signals = nats::jetstream_signals(
        &observed,
        &me,
        &peers,
        ceiling_bytes,
        &jiff::Timestamp::now().to_string(),
        &prior,
    );

    // ADR 0061 §5's policy ladder. `report` is the default and the only
    // value the shipped seed sets; `delete` is the operator's escalation,
    // and there is deliberately no `quarantine` (it needs attribution —
    // see `nats::CapturePolicy`).
    let (policy, ignored) = nats::capture_policy(cfg);
    if let Some(unknown) = ignored {
        warn!(
            %ns, policy = %unknown,
            "unknown jetstream capturePolicy — falling back to `report` (the ladder is \
             report|delete; `quarantine` needs attribution and is not implemented)"
        );
    }
    if policy == nats::CapturePolicy::Delete {
        for stream in &signals.captures {
            match ctx
                .nats
                .delete_stream(&url, &mgr_user, &mgr_pass, stream)
                .await
            {
                Ok(()) => warn!(
                    %ns, %stream, app = %me.app,
                    "capturePolicy=delete: removed a stream carrying subjects no declaration \
                     in this namespace accounts for"
                ),
                Err(e) => warn!(%ns, %stream, %e, "capturePolicy=delete: STREAM.DELETE failed"),
            }
        }
    }

    Some(signals)
}

/// Whether the inventory/conditions are worth writing (2.5f).
///
/// Content is the trigger, with an age backstop — the same shape
/// [`size_write_is_worth_it`] uses and for the same reason: every status
/// write bumps `resourceVersion` and wakes this controller again, so a
/// stamp on every 60s resync is a write loop. `observedAt` alone must
/// therefore NEVER be a reason to write, or the deadband would be
/// self-defeating.
///
/// An absent previous inventory is always worth writing: there is nothing
/// to compare against, so there is no "unchanged" to claim.
fn jetstream_status_write_is_worth_it(
    previous: Option<&ClaimStreamInventory>,
    previous_conditions: &[ResourceClaimCondition],
    next: &nats::JetStreamSignals,
    now: &str,
) -> bool {
    let Some(prev) = previous else {
        return true;
    };
    if prev.declared != next.inventory.declared
        || prev.dynamic != next.inventory.dynamic
        || prev.unattributed != next.inventory.unattributed
    {
        return true;
    }
    // Compare only the conditions THIS manager owns — `Ready` belongs to
    // the provisioner's own manager and moves on its own schedule.
    let mine =
        |c: &&ResourceClaimCondition| nats::JETSTREAM_CONDITION_TYPES.contains(&c.type_.as_str());
    let before: Vec<(&str, Option<&str>)> = previous_conditions
        .iter()
        .filter(mine)
        .map(|c| (c.type_.as_str(), c.message.as_deref()))
        .collect();
    let after: Vec<(&str, Option<&str>)> = next
        .conditions
        .iter()
        .map(|c| (c.type_.as_str(), c.message.as_deref()))
        .collect();
    if before != after {
        return true;
    }
    match (
        str::parse::<jiff::Timestamp>(&prev.observed_at),
        str::parse::<jiff::Timestamp>(now),
    ) {
        (Ok(then), Ok(current)) => current.duration_since(then) >= JETSTREAM_INVENTORY_MAX_AGE,
        // An unparseable stored timestamp is written over rather than
        // trusted: it is the one field a reader uses to decide whether to
        // believe the rest.
        _ => true,
    }
}

/// The `status.streams` + jetstream-conditions apply body. Carries NOTHING
/// else — [`crate::JETSTREAM_FIELD_MANAGER`] owns exactly these fields and
/// SSA replaces a manager's whole field-set on every apply.
fn jetstream_status_body(name: &str, signals: &nats::JetStreamSignals) -> Value {
    json!({
        "apiVersion": "apprafter.io/v1alpha1",
        "kind": "ResourceClaim",
        "metadata": { "name": name },
        "status": {
            "streams": {
                "declared": signals.inventory.declared,
                "dynamic": signals.inventory.dynamic,
                "unattributed": signals.inventory.unattributed,
                "observedAt": signals.inventory.observed_at,
            },
            "conditions": signals.conditions,
        },
    })
}

/// Write the inventory + conditions under the dedicated manager, and emit
/// a Warning Event for a capture (ADR 0061 §5: "a `ForeignSubjectCapture`
/// condition plus an event").
///
/// The event rides the same deadband as the write, so a standing capture
/// is announced when it appears and when it changes — not once a minute
/// forever. The consequence, stated rather than engineered around: a
/// publish that FAILS is not retried, because the next pass finds the
/// content unchanged and writes nothing. The condition is the durable
/// signal and the event is the notification — losing the notification
/// costs a `kubectl describe`, and a retry ledger for it would be more
/// machinery than the thing it protects.
async fn write_jetstream_status(
    ctx: &Arc<Context>,
    claim: &ResourceClaim,
    ns: &str,
    name: &str,
    signals: &nats::JetStreamSignals,
) {
    let status = claim.status.as_ref();
    let previous = status.and_then(|s| s.streams.as_ref());
    let previous_conditions = status
        .and_then(|s| s.conditions.clone())
        .unwrap_or_default();
    if !jetstream_status_write_is_worth_it(
        previous,
        &previous_conditions,
        signals,
        &signals.inventory.observed_at,
    ) {
        return;
    }

    let api: Api<ResourceClaim> = Api::namespaced(ctx.client.clone(), ns);
    let body = jetstream_status_body(name, signals);
    if let Err(e) = api
        .patch_status(
            name,
            &PatchParams::apply(JETSTREAM_FIELD_MANAGER).force(),
            &Patch::Apply(&body),
        )
        .await
    {
        tracing::debug!(%name, %ns, %e, "jetstream inventory write failed (retrying next tick)");
        return;
    }

    if signals.captures.is_empty() {
        return;
    }
    let recorder = {
        let reporter = kube::runtime::events::Reporter {
            controller: EVENT_REPORTER_CONTROLLER.into(),
            instance: std::env::var("POD_NAME").ok(),
        };
        let reference: k8s_openapi::api::core::v1::ObjectReference = claim.object_ref(&());
        operator_core::events::ObjectRecorder::new(ctx.client.clone(), reporter, reference)
    };
    let ev = kube::runtime::events::Event {
        type_: kube::runtime::events::EventType::Warning,
        reason: "ForeignSubjectCapture".into(),
        note: Some(format!(
            "stream(s) {} carry subjects under this application's prefix that no declaration \
             in this namespace accounts for",
            signals.captures.join(", ")
        )),
        action: "DetectCapture".into(),
        secondary: None,
    };
    if let Err(e) = recorder.publish(ev).await {
        warn!(%name, %ns, error = %e, "failed to publish ForeignSubjectCapture event (continuing)");
    }
}

/// Write `status.size.bytes` for a jetstream claim — the bytes its own
/// streams hold (2.5f, the generic path `apprafter app status` already
/// renders).
///
/// Its OWN function, under [`crate::SIZE_FIELD_MANAGER`] and nothing else,
/// deliberately kept apart from [`write_jetstream_status`]: that manager
/// may own `status.size` and NOTHING more, and one body carrying both
/// would prune whichever field the other manager was written under.
async fn write_jetstream_size(
    ctx: &Arc<Context>,
    claim: &ResourceClaim,
    ns: &str,
    name: &str,
    held_bytes: u64,
) {
    let bytes = held_bytes.min(i64::MAX as u64) as i64;
    let previous = claim.status.as_ref().and_then(|s| s.size.clone());
    let measured_at = jiff::Timestamp::now().to_string();
    if !size_write_is_worth_it(previous.as_ref(), bytes, &measured_at) {
        return;
    }
    let api: Api<ResourceClaim> = Api::namespaced(ctx.client.clone(), ns);
    let body = json!({
        "apiVersion": "apprafter.io/v1alpha1",
        "kind": "ResourceClaim",
        "metadata": { "name": name },
        "status": { "size": {
            "bytes": bytes,
            "measuredAt": measured_at,
        }},
    });
    // DEDICATED manager (see `crate::SIZE_FIELD_MANAGER`) — a size-only
    // body under the provisioner's own manager prunes `ready`,
    // `connectionSecretRef` and the allocation.
    if let Err(e) = api
        .patch_status(name, &size_apply_params(), &Patch::Apply(&body))
        .await
    {
        tracing::debug!(%name, %ns, %e, "jetstream size write failed (retrying next tick)");
    }
}

/// One full 2.5f pass for a jetstream claim: observe, detect, report.
/// Best-effort throughout — it must never fail the reconcile that called
/// it. Returns the signals so the provisioning path can consult the quota
/// verdict it just computed instead of computing it twice.
pub(crate) async fn refresh_jetstream_signals(
    ctx: &Arc<Context>,
    claim: &ResourceClaim,
    ns: &str,
    name: &str,
    cfg: &Value,
) -> Option<nats::JetStreamSignals> {
    let signals = jetstream_signals_for(ctx, claim, ns, cfg).await?;
    write_jetstream_status(ctx, claim, ns, name, &signals).await;
    write_jetstream_size(ctx, claim, ns, name, signals.held_bytes).await;
    Some(signals)
}

/// The resync entry point for a claim that is already ready — the gate
/// where `should_provision` has already said "nothing to provision".
/// Resolves this claim's own matched `ServiceProvider` for its config
/// (the namespace, the ceiling, the capture policy) and runs one pass.
pub(crate) async fn refresh_jetstream_claim(
    ctx: &Arc<Context>,
    claim: &ResourceClaim,
    ns: &str,
    name: &str,
) {
    let Some(provider_name) = claim.status.as_ref().and_then(|s| s.provider.clone()) else {
        return;
    };
    let provider = match find_provider(&ctx.client, &provider_name).await {
        Ok(Some(p)) => p,
        _ => return,
    };
    let cfg = provider.spec.config.clone().unwrap_or_else(|| json!({}));
    refresh_jetstream_signals(ctx, claim, ns, name, &cfg).await;
}

/// Read the `password` key from a pool instance's admin Secret. The
/// Secret is created with `stringData`, so on read the value comes back
/// base64-encoded under `data.password`. Thin wrapper over the
/// parameterised [`acl_reconcile::read_secret_key`] (the `password`-keyed
/// special case) so there is one Secret-read implementation in the crate.
async fn read_admin_password(
    ctx: &Arc<Context>,
    df_ns: &str,
    admin_secret_name: &str,
) -> Result<String, ReconcileError> {
    crate::acl_reconcile::read_secret_key(ctx, df_ns, admin_secret_name, "password").await
}

/// Everything other than `me` holding `(instance, dbnum)`, read FRESH from
/// the apiserver right before a `FLUSHDB` (WI-402). Empty = `me` holds it
/// exclusively.
///
/// Fresh means three quorum LISTs (`ListParams::default()` sends no
/// `resourceVersion`), never a cache: a stale read here does not look stale,
/// it looks like "nobody else", and the next command wipes a keyspace. An
/// apiserver error propagates — an unknown answer is never a "go".
///
/// It is the safety net under allocation only because every allocator COMMITS
/// its number (the claim's checkpoint, the shared database's `AwaitingKeyspace`
/// status) before it calls this, and calls this before it flushes or pins
/// anything. Of two allocators that took one number, the later re-read then
/// always sees the other's committed write, whatever the allocation lock
/// (`Context::dbnum_alloc`) did: that lock is released when a reconcile future
/// is dropped while its checkpoint may still commit, and only a read taken
/// after the fact can see such a write.
pub(crate) async fn dbnum_holders_besides(
    client: &Client,
    instance: &str,
    dbnum: u16,
    me: dragonfly::DbnumOwner<'_>,
) -> Result<Vec<String>, ReconcileError> {
    let live = Api::<ResourceClaim>::all(client.clone())
        .list(&Default::default())
        .await?
        .items;
    let retained = Api::<RetainedClaim>::namespaced(client.clone(), RETAINED_CLAIM_NAMESPACE)
        .list(&Default::default())
        .await?
        .items;
    let shared = Api::<operator_core::SharedDatabase>::all(client.clone())
        .list(&Default::default())
        .await?
        .items;
    Ok(dragonfly::other_dbnum_holders(
        &live, &retained, &shared, instance, dbnum, me,
    ))
}

/// SSA-patch ONLY the dragonfly allocation fields (`status.instance` /
/// `status.dbnum`) under the provisioner field manager. Never touches
/// `ready` / `connectionSecretRef` (step 6) or the scheduler's
/// `provider` / `Scheduled` (the SSA split).
async fn patch_allocation(
    client: &Client,
    ns: &str,
    name: &str,
    instance: &str,
    dbnum: u16,
) -> Result<(), ReconcileError> {
    let api: Api<ResourceClaim> = Api::namespaced(client.clone(), ns);
    let body = json!({
        "apiVersion": "apprafter.io/v1alpha1",
        "kind": "ResourceClaim",
        "metadata": { "name": name },
        "status": {
            "instance": instance,
            "dbnum": dbnum,
        },
    });
    api.patch_status(name, &apply_params(), &Patch::Apply(&body))
        .await?;
    Ok(())
}

/// Read-modify-write the shared Cluster's `spec.managed.roles`. The list
/// is unkeyed under SSA, so we GET the whole Cluster, `merge_role`, and
/// replace it — retrying on a 409 conflict from a racing provisioner.
///
/// Why `replace` (PUT) and not `Patch::Apply` here, when step 1's lazy
/// Cluster create IS an SSA apply: an SSA apply of an unkeyed list takes
/// ownership of the WHOLE list, so applying our one role would strip every
/// foreign entry (CNPG-seeded roles, other claims' roles). `merge_role`
/// preserves them and the PUT writes the full object back. The interaction
/// with step 1 is safe: that apply body deliberately omits `spec.managed`
/// (see `cnpg::cluster_object`), so this manager never owns `roles` via its
/// Apply entry — it owns them via this PUT's Update entry, and a later
/// apply that omits `roles` does not strip a field held by an Update entry.
/// (First live validation is the 2.4g manual walk: confirm a second claim's
/// role survives the first claim's next reconcile.)
async fn upsert_managed_role(
    ctx: &Arc<Context>,
    cnpg_ns: &str,
    cluster: &str,
    role: &str,
    pw_secret_name: &str,
) -> Result<(), ReconcileError> {
    upsert_role_entry(
        ctx,
        cnpg_ns,
        cluster,
        cnpg::managed_role_entry(role, pw_secret_name),
    )
    .await
}

/// Upsert the platform's own `apprafter_admin` entry (2.29 / ADR 0066 §3.1).
///
/// Same read-modify-write as [`upsert_managed_role`] and deliberately routed
/// through the same helper: the list is unkeyed, so two writers with two
/// implementations of "preserve the foreign entries" is exactly how one of
/// them ends up not doing it.
pub(crate) async fn upsert_platform_role(
    ctx: &Arc<Context>,
    cnpg_ns: &str,
    cluster: &str,
    pw_secret_name: &str,
) -> Result<(), ReconcileError> {
    upsert_role_entry(
        ctx,
        cnpg_ns,
        cluster,
        cnpg::platform_role_entry(pw_secret_name),
    )
    .await
}

/// Upsert an arbitrary managed-role entry (used by rotation.rs, WI-223).
pub(crate) async fn upsert_managed_role_entry(
    ctx: &Arc<Context>,
    cnpg_ns: &str,
    cluster: &str,
    entry: Value,
) -> Result<(), ReconcileError> {
    upsert_role_entry(ctx, cnpg_ns, cluster, entry).await
}

/// Remove a managed-role entry from the Cluster's unkeyed `spec.managed.roles`
/// (retried on 409, used by rotation.rs after CNPG confirms role drop).
pub(crate) async fn remove_managed_role_entry(
    ctx: &Arc<Context>,
    cnpg_ns: &str,
    cluster: &str,
    role: &str,
) -> Result<(), ReconcileError> {
    let api: Api<DynamicObject> = Api::namespaced_with(ctx.client.clone(), cnpg_ns, &cluster_ar());
    for attempt in 0..ROLE_RMW_RETRIES {
        let current = api.get(cluster).await?;
        let mut current_json = serde_json::to_value(&current)?;
        let existing: Vec<Value> = current_json
            .pointer("/spec/managed/roles")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let merged = cnpg::remove_role(existing, role);
        let Some(managed) = current_json
            .get_mut("spec")
            .and_then(Value::as_object_mut)
            .and_then(|s| s.get_mut("managed"))
            .and_then(Value::as_object_mut)
        else {
            return Ok(());
        };
        managed.insert("roles".to_string(), Value::Array(merged));
        let replaced: DynamicObject = serde_json::from_value(current_json)?;
        match api.replace(cluster, &Default::default(), &replaced).await {
            Ok(_) => return Ok(()),
            Err(kube::Error::Api(err)) if err.code == 409 => {
                warn!(attempt, %cluster, %role, "409 removing managed role — retrying");
            }
            Err(e) => return Err(e.into()),
        }
    }
    Err(ReconcileError::Provisioning(format!(
        "exhausted {ROLE_RMW_RETRIES} retries removing role {role} on {cluster}"
    )))
}

/// The shared read-modify-write of the Cluster's unkeyed
/// `spec.managed.roles`, retried on the 409 a concurrent writer causes.
async fn upsert_role_entry(
    ctx: &Arc<Context>,
    cnpg_ns: &str,
    cluster: &str,
    entry: Value,
) -> Result<(), ReconcileError> {
    let api: Api<DynamicObject> = Api::namespaced_with(ctx.client.clone(), cnpg_ns, &cluster_ar());

    for attempt in 0..ROLE_RMW_RETRIES {
        let current = api.get(cluster).await?;
        let mut current_json = serde_json::to_value(&current)?;

        let existing: Vec<Value> = current_json
            .pointer("/spec/managed/roles")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let merged = cnpg::merge_role(existing, entry.clone());

        // Splice the merged list back in, preserving the resourceVersion
        // so the replace is optimistic-concurrency guarded.
        let spec = current_json
            .get_mut("spec")
            .and_then(Value::as_object_mut)
            .ok_or_else(|| {
                ReconcileError::Provisioning(format!("Cluster {cluster} has no spec object"))
            })?;
        let managed = spec
            .entry("managed")
            .or_insert_with(|| json!({}))
            .as_object_mut()
            .ok_or_else(|| {
                ReconcileError::Provisioning(format!(
                    "Cluster {cluster} spec.managed not an object"
                ))
            })?;
        managed.insert("roles".to_string(), Value::Array(merged));

        let replaced: DynamicObject = serde_json::from_value(current_json)?;
        match api.replace(cluster, &Default::default(), &replaced).await {
            Ok(_) => return Ok(()),
            Err(kube::Error::Api(err)) if err.code == 409 => {
                warn!(
                    %cluster, attempt,
                    "managed.roles RMW conflict (409) — retrying with fresh resourceVersion"
                );
                continue;
            }
            Err(e) => return Err(e.into()),
        }
    }
    Err(ReconcileError::Provisioning(format!(
        "managed.roles RMW for {cluster} exhausted {ROLE_RMW_RETRIES} retries on 409 conflict"
    )))
}

/// Explicitly delete a deleting jetstream claim's OWN declared
/// Stream/Consumer CRs (2.5e Task 3, ADR 0061 §1's "Namespaces" section:
/// "`Stream` and `Consumer` live in `nats-system` while the `ResourceClaim`
/// lives in the application's namespace, and Kubernetes forbids a
/// cross-namespace `ownerReference`, so there is no cascade — the
/// provisioner deletes them explicitly, the pattern `needs.disk` already
/// uses for its own unowned PVC").
///
/// **This deletes the CRs, NOT the streams**, and the distinction is the
/// whole reason the function is worth reading.
///
/// NACK's LEGACY controller adds no finalizer of its own (checked: there
/// is no finalizer handling anywhere in `controllers/jetstream` at
/// v0.24.0), and its delete branch is gated on
/// `str.GetDeletionTimestamp() != nil`. A `Stream` CR with no finalizer
/// is gone from etcd the instant it is deleted, so NACK NEVER OBSERVES
/// the deletion and the underlying NATS stream survives untouched —
/// walk-measured: after deleting the declaring Application, the CR was
/// gone and `streamapp_orders` was still there. Deleting the CR is
/// therefore not a way to delete a stream, and no amount of waiting makes
/// it one.
///
/// Which is fine, because a stream holds DATA and every other backend
/// here retains data for the seven-day `RetainedClaim` grace: a Postgres
/// role+DB, a Dragonfly `$N`, a disk PVC. ADR 0061 §8 puts stream
/// deletion in exactly the same place — "GC, after the seven-day grace,
/// as `mgr_<ns>`" — and `gc::gc_drop_nats` is what implements it,
/// authenticating as the management user and issuing a real
/// `STREAM.DELETE`.
///
/// So this function's job is narrow and immediate: drop the platform's
/// own declarative objects so nothing re-reconciles them, and leave the
/// data to the grace window. A redeploy inside that window re-applies the
/// same CRs and NACK reattaches to the surviving stream — the same
/// reattach-on-recovery behaviour `needs.disk` gets from its retained
/// PVC.
///
/// 404-tolerant per delete (idempotent: a re-entrant call after a crash,
/// or a stream that was never actually created because NACK had not
/// synced yet, must not fail the finalizer).
/// Safely retire legacy `{ns}-{app}-{durable}` NACK `Consumer` CRs once all
/// stream-scoped replacements are Ready.
///
/// Never touches a CR without `apprafter.io/managed-by=apprafter`. For each
/// managed legacy CR:
/// 1. If `spec.preventDelete` is not `true`, merge-patches it to `true` and
///    returns `pending = true` without deleting.
/// 2. If NACK has not yet observed the latest generation
///    (`status.observedGeneration < metadata.generation`), returns
///    `pending = true` without deleting.
/// 3. Otherwise deletes the legacy CR (404-tolerant); NACK sees
///    `preventDelete: true` and leaves the live NATS consumer cursor intact.
async fn retire_legacy_consumer_crs(
    consumer_api: &Api<DynamicObject>,
    ns: &str,
    app: &str,
    declared_consumes: &[operator_core::JetStreamConsume],
) -> Result<bool, ReconcileError> {
    if declared_consumes.is_empty() {
        return Ok(false);
    }
    let unique_durables: BTreeSet<&str> = declared_consumes
        .iter()
        .map(|c| c.durable.as_str())
        .collect();
    let active_names: BTreeSet<String> = declared_consumes
        .iter()
        .map(|c| {
            let owner = nats::consume_owner(app, c);
            nats::consumer_k8s_name(ns, app, &owner, &c.stream, &c.durable)
        })
        .collect();

    let mut pending = false;
    for durable in unique_durables {
        let legacy_name = nats::legacy_consumer_k8s_name(ns, app, durable);
        if active_names.contains(&legacy_name) {
            continue;
        }
        let Some(legacy_obj) = consumer_api.get_opt(&legacy_name).await? else {
            continue;
        };
        let managed = legacy_obj
            .metadata
            .labels
            .as_ref()
            .and_then(|l| l.get("apprafter.io/managed-by"))
            .map(String::as_str)
            == Some("apprafter");
        if !managed {
            continue;
        }
        if legacy_obj.metadata.deletion_timestamp.is_some() {
            pending = true;
            continue;
        }
        let prevent_delete = legacy_obj
            .data
            .pointer("/spec/preventDelete")
            .and_then(Value::as_bool)
            == Some(true);
        if !prevent_delete {
            consumer_api
                .patch(
                    &legacy_name,
                    &PatchParams::default(),
                    &Patch::Merge(&json!({ "spec": { "preventDelete": true } })),
                )
                .await?;
            info!(
                %ns, %app, legacy_consumer = %legacy_name,
                "marked legacy Consumer CR preventDelete=true ahead of safe retirement"
            );
            pending = true;
            continue;
        }
        let nack_lagging = match (
            legacy_obj.metadata.generation,
            legacy_obj
                .data
                .pointer("/status/observedGeneration")
                .and_then(Value::as_i64),
        ) {
            (Some(gen), Some(obs)) => obs < gen,
            _ => false,
        };
        if nack_lagging {
            pending = true;
            continue;
        }
        match consumer_api
            .delete(&legacy_name, &DeleteParams::default())
            .await
        {
            Ok(_) => {
                info!(
                    %ns, %app, legacy_consumer = %legacy_name,
                    "retired legacy Consumer CR after preventDelete=true observed by nack"
                );
            }
            Err(kube::Error::Api(ae)) if ae.code == 404 => {}
            Err(e) => return Err(e.into()),
        }
    }
    Ok(pending)
}

async fn delete_nats_declared_objects(
    ctx: &Arc<Context>,
    claim: &Arc<ResourceClaim>,
    ns: &str,
) -> Result<(), ReconcileError> {
    let Some(js) = claim.spec.jetstream.as_ref() else {
        return Ok(());
    };
    let Some(app) = nats::declaring_app(claim) else {
        return Ok(());
    };

    // The Account CR's own namespace (nats-system) is where Stream/
    // Consumer objects live too — re-read from the matched provider the
    // same way provision_nats does, falling back to the documented
    // default if the provider is gone (mirrors snapshot_retained_claim's
    // own "a missing provider never stalls the finalizer" tolerance).
    let provider_name = claim
        .status
        .as_ref()
        .and_then(|s| s.provider.clone())
        .unwrap_or_default();
    let nats_ns = match find_provider(&ctx.client, &provider_name).await? {
        Some(p) => {
            let cfg = p.spec.config.clone().unwrap_or_else(|| json!({}));
            cfg.pointer("/namespace")
                .and_then(Value::as_str)
                .unwrap_or(DEFAULT_NATS_SYSTEM_NAMESPACE)
                .to_string()
        }
        None => DEFAULT_NATS_SYSTEM_NAMESPACE.to_string(),
    };

    let stream_api: Api<DynamicObject> =
        Api::namespaced_with(ctx.client.clone(), &nats_ns, &jetstream_stream_ar());
    for stream in &js.streams {
        let object_name = format!("{ns}-{app}-{}", stream.name);
        if let Err(e) = stream_api
            .delete(&object_name, &DeleteParams::default())
            .await
        {
            if !matches!(&e, kube::Error::Api(ae) if ae.code == 404) {
                warn!(%object_name, %ns, error=%e, "could not delete declared Stream CR on claim deletion");
            }
        }
    }

    let consumer_api: Api<DynamicObject> =
        Api::namespaced_with(ctx.client.clone(), &nats_ns, &jetstream_consumer_ar());
    let mut legacy_durables: BTreeSet<&str> = BTreeSet::new();
    for consume in &js.consume {
        let owner = nats::consume_owner(&app, consume);
        let object_name =
            nats::consumer_k8s_name(ns, &app, &owner, &consume.stream, &consume.durable);
        if let Err(e) = consumer_api
            .delete(&object_name, &DeleteParams::default())
            .await
        {
            if !matches!(&e, kube::Error::Api(ae) if ae.code == 404) {
                warn!(%object_name, %ns, error=%e, "could not delete declared Consumer CR on claim deletion");
            }
        }
        legacy_durables.insert(consume.durable.as_str());
    }
    for durable in legacy_durables {
        let legacy_name = nats::legacy_consumer_k8s_name(ns, &app, durable);
        if let Err(e) = consumer_api
            .delete(&legacy_name, &DeleteParams::default())
            .await
        {
            if !matches!(&e, kube::Error::Api(ae) if ae.code == 404) {
                warn!(object_name=%legacy_name, %ns, error=%e, "could not delete legacy Consumer CR on claim deletion");
            }
        }
    }

    Ok(())
}

/// Snapshot a deleting `ResourceClaim` into an immutable `RetainedClaim`
/// in `apprafter-system` (Phase 2.4f). Idempotent SSA-apply: the
/// snapshot name is deterministic and the body is byte-stable, so a
/// crash before the finalizer is dropped re-applies the same object.
///
/// The finalizer ONLY creates the RetainedClaim (its own object) — it
/// never writes `ResourceClaim` status here (SSA split preserved). A
/// missing provider / config never stalls the finalizer: the CNPG
/// cluster + namespace fall back to the provisioning defaults with a
/// `warn!`, and an absent deletion timestamp falls back to `jiff::Timestamp::now()`.
async fn snapshot_retained_claim(
    ctx: &Arc<Context>,
    claim: &Arc<ResourceClaim>,
    ns: &str,
    name: &str,
) -> Result<(), ReconcileError> {
    // Re-derive the same identifiers the provisioner used (deterministic
    // from the claim's (namespace, name)).
    let role = cnpg::pg_identifier(ns, name);
    let db = role.clone();
    let object_name = cnpg::k8s_name(ns, name);
    let pw_secret_name = format!("{object_name}-pw");
    let claim_uid = claim.metadata.uid.as_deref();
    let owner_app_uid = operator_core::claim_owner_app_uid(claim);

    // Provider lineage + CNPG target. status.provider may be absent if
    // the claim never got scheduled — snapshot anyway with empty
    // provider/backend and the default CNPG target (the GC tolerates a
    // missing role/DB/Secret 404).
    let provider_name = claim
        .status
        .as_ref()
        .and_then(|s| s.provider.clone())
        .unwrap_or_default();
    let (backend, cluster, cnpg_ns) = match find_provider(&ctx.client, &provider_name).await? {
        Some(p) => {
            let cfg = p.spec.config.clone().unwrap_or_else(|| json!({}));
            let cluster = cfg
                .pointer("/cluster")
                .and_then(Value::as_str)
                .unwrap_or(DEFAULT_CNPG_CLUSTER)
                .to_string();
            let cnpg_ns = cfg
                .pointer("/namespace")
                .and_then(Value::as_str)
                .unwrap_or(DEFAULT_CNPG_NAMESPACE)
                .to_string();
            (p.spec.backend.clone(), cluster, cnpg_ns)
        }
        None => {
            warn!(
                %name, %ns, provider = %provider_name,
                "matched ServiceProvider not found on delete — snapshotting RetainedClaim with default CNPG target"
            );
            (
                String::new(),
                DEFAULT_CNPG_CLUSTER.to_string(),
                DEFAULT_CNPG_NAMESPACE.to_string(),
            )
        }
    };

    // retainUntil = deletionTimestamp + 7-day grace. The injected clock
    // is the deletion instant; `jiff::Timestamp::now()` is the fallback only if the
    // apiserver somehow omitted the timestamp (it never does on a
    // delete, but the finalizer must never stall).
    let deletion = claim
        .metadata
        .deletion_timestamp
        .as_ref()
        .map(operator_core::k8s_time::from_time)
        .unwrap_or_else(jiff::Timestamp::now);
    let retain_until = grace::compute_retain_until(deletion, grace::GRACE_PERIOD).to_string();

    // Backend-dispatch the snapshot shape. A dragonfly claim carries its
    // allocation (`status.instance` / `status.dbnum`) — snapshot that +
    // the deterministic ACL user + connection-Secret ref so the GC
    // (2.6-7) can FLUSHDB + DELUSER. Everything else stays the CNPG shape.
    let payload = match Backend::from_spec_backend(&backend) {
        Some(Backend::SharedDisk) => {
            // A `shared-disk` reference-claim owns NO backing storage — it
            // only points at a `SharedVolume`'s PVC (the SharedVolume owns
            // that PVC's lifecycle). Snapshotting a RetainedClaim here would
            // be wrong: the grace-GC would eventually try to drop a PVC this
            // claim never owned, racing the SharedVolume's own refCount-based
            // reaping. So retain NOTHING and skip the snapshot entirely.
            info!(
                %name, %ns,
                "shared-disk reference-claim deleted — owns no backing; no RetainedClaim snapshot"
            );
            return Ok(());
        }
        Some(Backend::Dragonfly) => {
            let (instance, dbnum) = claim
                .status
                .as_ref()
                .and_then(|s| Some((s.instance.clone()?, s.dbnum?)))
                .unwrap_or_default();
            if instance.is_empty() {
                // A dragonfly claim deleted before it was ever allocated:
                // no DB/ACL exists, so there is nothing for the GC to drop.
                // Snapshot it anyway (the GC tolerates the missing
                // allocation) so the 7-day RetainedClaim lifecycle is
                // uniform — the dragonfly GC path 404-tolerates everything.
                warn!(
                    %name, %ns,
                    "dragonfly claim deleted before allocation — snapshotting without instance/dbnum"
                );
            }
            let acl_user = dragonfly::acl_user(ns, name);
            let conn_secret_name = connection_secret_name(name);
            retained_claim_dragonfly_object(
                &object_name,
                name,
                ns,
                &provider_name,
                &instance,
                dbnum,
                &acl_user,
                &conn_secret_name,
                ns,
                &retain_until,
                claim_uid,
                owner_app_uid,
            )
        }
        Some(Backend::Disk) => {
            // A disk claim carries the unowned RWO PVC reference in
            // `status.volumeClaimRef` — snapshot that + its namespace so the
            // GC (`gc_drop_disk`) can delete the PVC after grace. Without this
            // arm a deleted disk claim would fall through to the CNPG shape
            // and the GC would mis-route it to the phased role/DB drop (a
            // no-op on the absent CNPG fields, but it would never delete the
            // PVC → leak). Default to the deterministic PVC name (==
            // `object_name`, the name `provision_disk` applies) if the claim
            // was deleted before `status.volumeClaimRef` landed — the GC's
            // PVC delete is 404-tolerant, so a snapshot that points at a PVC
            // that was never created is harmless.
            let volume_claim_ref = claim
                .status
                .as_ref()
                .and_then(|s| s.volume_claim_ref.clone())
                .filter(|v| !v.is_empty())
                .unwrap_or_else(|| object_name.clone());
            retained_claim_disk_object(
                &object_name,
                name,
                ns,
                &provider_name,
                &volume_claim_ref,
                ns,
                &retain_until,
                claim_uid,
                owner_app_uid,
            )
        }
        Some(Backend::Nats) => {
            // 2.5e (walk-found): without this arm a jetstream claim fell
            // through to the CNPG shape below and its GC ran the CNPG
            // role/DB reclaim against `nats-system`, reclaiming nothing
            // NATS-side — see `retained_claim_nats_object`'s own doc for
            // the observed log lines.
            //
            // `cnpg_ns` was resolved from the SAME `/namespace` key the
            // nats provider config uses, so it already holds `nats-system`
            // here — but it is re-read under its own name rather than
            // reused, because a reader should not have to know that a
            // variable called `cnpg_ns` is what carries the NATS namespace.
            let nats_ns = cnpg_ns.clone();
            let js = claim.spec.jetstream.as_ref();
            let declared_streams: Vec<String> = js
                .map(|j| j.streams.iter().map(|s| s.name.clone()).collect())
                .unwrap_or_default();
            let app = nats::declaring_app(claim).unwrap_or_default();
            let declared_consumers: Vec<String> = if app.is_empty() {
                Vec::new()
            } else {
                js.map(|j| {
                    j.consume
                        .iter()
                        .map(|c| {
                            let owner = nats::consume_owner(&app, c);
                            format!(
                                "cr:{}",
                                nats::consumer_k8s_name(ns, &app, &owner, &c.stream, &c.durable)
                            )
                        })
                        .collect()
                })
                .unwrap_or_default()
            };
            if app.is_empty() {
                warn!(
                    %name, %ns,
                    "jetstream claim deleted with no declaring Application ownerReference — \
                     snapshotting without natsApp; the GC will skip the dynamic-stream sweep"
                );
            }
            retained_claim_nats_object(
                &object_name,
                name,
                ns,
                &provider_name,
                &nats_ns,
                &app,
                &declared_streams,
                &declared_consumers,
                &connection_secret_name(name),
                ns,
                &retain_until,
                claim_uid,
                owner_app_uid,
            )
        }
        // CNPG (or an unknown/empty backend — legacy snapshots default to
        // the CNPG shape, matching the GC's `gc_backend("")` default).
        _ => retained_claim_object(
            &object_name,
            name,
            ns,
            &provider_name,
            &backend,
            &cluster,
            &cnpg_ns,
            &role,
            &db,
            &object_name,
            &pw_secret_name,
            &retain_until,
            claim_uid,
            owner_app_uid,
        ),
    };

    let api: Api<RetainedClaim> = Api::namespaced(ctx.client.clone(), RETAINED_CLAIM_NAMESPACE);

    // CREATE-IF-ABSENT, never a blind re-apply.
    //
    // A snapshot for this claim can already exist: the claim was deleted,
    // retained, recreated, and deleted AGAIN inside the grace window, faster
    // than the intervening provision could cancel the first snapshot (the
    // re-provision arms delete it). The snapshot name is deterministic, and a
    // `RetainedClaim` spec is IMMUTABLE by admission — while `retainUntil` is
    // derived from THIS deletion's timestamp. So the second apply is not the
    // "byte-identical re-apply" this function used to assume: it is a 422, on
    // the line that runs BEFORE the finalizer is released.
    //
    // The consequence was a deadlock with no user-facing recovery. The claim
    // stays in Terminating forever, its Application sits at
    // `Ready=False: paused awaiting ResourceClaim provisioning` forever, and
    // clearing it requires a human editing a finalizer out by hand. Found by
    // the 2.22 e2e battery on `needs-disk-walk` — two deletions 42 seconds
    // apart — but nothing about it is disk-specific: the name and the
    // `retainUntil` derivation are shared by every backend.
    //
    // The EXISTING snapshot wins, deliberately. It already points at the same
    // retained resources (the name is derived from them), and the grace clock
    // must run from the FIRST deletion — a second delete silently restarting
    // a seven-day window is how "seven days" becomes unbounded.
    let already = api.get_opt(&object_name).await?;
    if let Some(existing) = already {
        info!(
            %name, %ns, snapshot = %object_name,
            kept_retain_until = %existing.spec.retain_until,
            would_have_been = %retain_until,
            "RetainedClaim snapshot already exists — keeping it; the grace clock \
             runs from the first deletion, and its spec is immutable"
        );
        return Ok(());
    }

    if let Err(e) = api
        .patch(&object_name, &apply_params(), &Patch::Apply(&payload))
        .await
    {
        // Lost a race with a concurrent reconcile that created it between the
        // GET and this apply. Same outcome as the branch above: the snapshot
        // exists, which is all the finalizer release requires.
        match &e {
            kube::Error::Api(ae) if ae.code == 409 || ae.code == 422 => {
                info!(
                    %name, %ns, snapshot = %object_name, code = ae.code,
                    "RetainedClaim snapshot was created concurrently — treating as done"
                );
                return Ok(());
            }
            _ => return Err(e.into()),
        }
    }

    // 2.16b S3: count every RetainedClaim snapshot so the (previously
    // silent) grace-retention creation is observable. Labelled by the
    // claim's backend (empty for a never-scheduled claim → the CNPG-shape
    // default) and its source namespace. The `shared-disk` arm returned
    // above WITHOUT snapshotting, so it is correctly never counted here.
    // Counted only on an actual create, so the metric stays a count of
    // snapshots rather than of delete observations.
    let backend_label = if backend.is_empty() {
        "unknown"
    } else {
        backend.as_str()
    };
    ctx.metrics
        .claim_retained_total
        .with_label_values(&[backend_label, ns])
        .inc();

    info!(
        %name, %ns, snapshot = %object_name, %retain_until,
        "RetainedClaim snapshot applied"
    );
    Ok(())
}

// ---------------------------------------------------------------------------
// Dynamic ApiResources for the externally-installed CNPG CRDs + Secrets
// ---------------------------------------------------------------------------

pub(crate) fn cluster_ar() -> ApiResource {
    ApiResource::from_gvk(&GroupVersionKind::gvk(
        "postgresql.cnpg.io",
        "v1",
        "Cluster",
    ))
}

pub(crate) fn database_ar() -> ApiResource {
    ApiResource::from_gvk(&GroupVersionKind::gvk(
        "postgresql.cnpg.io",
        "v1",
        "Database",
    ))
}

pub(crate) fn secret_ar() -> ApiResource {
    ApiResource::from_gvk(&GroupVersionKind::gvk("", "v1", "Secret"))
}

/// ApiResource for the core `PersistentVolumeClaim` (group "", v1). Used
/// by the disk backend to SSA-apply a standalone RWO PVC (2.6b).
pub(crate) fn pvc_ar() -> ApiResource {
    ApiResource::from_gvk(&GroupVersionKind::gvk("", "v1", "PersistentVolumeClaim"))
}

/// ApiResource for the externally-installed dragonfly-operator
/// `Dragonfly` CRD (plan.md 2.6-1 component; group `dragonflydb.io`).
pub(crate) fn dragonfly_cluster_ar() -> ApiResource {
    ApiResource::from_gvk(&GroupVersionKind::gvk(
        "dragonflydb.io",
        "v1alpha1",
        "Dragonfly",
    ))
}

/// ApiResources for the externally-installed `nack` CRDs (2.5e Task 2/3;
/// `component_nack.cue`, group `jetstream.nats.io`). Version confirmed
/// `v1beta2` against the CRD the `nack` chart 0.35.0 actually installs
/// (the CRD also serves a legacy `v1beta1` for Stream/Consumer, but
/// `v1beta2` is the storage version and the one Account is served under
/// at all) — not assumed from a recollection.
pub(crate) fn jetstream_account_ar() -> ApiResource {
    ApiResource::from_gvk(&GroupVersionKind::gvk(
        "jetstream.nats.io",
        "v1beta2",
        "Account",
    ))
}
pub(crate) fn jetstream_stream_ar() -> ApiResource {
    ApiResource::from_gvk(&GroupVersionKind::gvk(
        "jetstream.nats.io",
        "v1beta2",
        "Stream",
    ))
}
pub(crate) fn jetstream_consumer_ar() -> ApiResource {
    ApiResource::from_gvk(&GroupVersionKind::gvk(
        "jetstream.nats.io",
        "v1beta2",
        "Consumer",
    ))
}

/// Live check: are the `jetstream.nats.io` CRDs (the `nack` component)
/// Established? `component_nack.cue`'s own comment already promises this
/// exact gate ("the jetstream.nats.io CRDs... must exist and be
/// Established before part 2's provisioner — or anything else — applies
/// a Stream or Consumer object"), so this reads the CRD's own
/// `status.conditions[type=Established]` rather than the weaker
/// mere-existence check `apprafter-operator/src/main.rs`'s
/// cilium/gateway-api/vpa probes use (those are a looser, "good enough"
/// proxy this codebase already accepts elsewhere; here there is a
/// specific written promise to keep). Checks ONE of the three CRDs
/// (`streams.jetstream.nats.io`) as a proxy for all three — they install
/// and become Established together, as part of the same chart.
///
/// A LIVE per-reconcile check, not a startup-cached probe threaded
/// through `Context` the way the three in `main.rs` are: this crate has
/// no existing startup-probe/Context-threading convention of its own,
/// and introducing the first one here would mean touching
/// `apprafter-operator`'s shared `main.rs` for a single call site. A
/// cluster-scoped CRD GET is cheap and this reconcile already does
/// heavier cluster-wide list calls on every pass (`reconcile_accounts_secret`'s
/// own `Api::<ResourceClaim>::all(...)`), so the cost is not the
/// concern; scope is.
async fn jetstream_crds_established(client: &Client) -> Result<bool, ReconcileError> {
    use k8s_openapi::apiextensions_apiserver::pkg::apis::apiextensions::v1::CustomResourceDefinition;
    let api: Api<CustomResourceDefinition> = Api::all(client.clone());
    let Some(crd) = api.get_opt("streams.jetstream.nats.io").await? else {
        return Ok(false);
    };
    Ok(crd
        .status
        .and_then(|s| s.conditions)
        .unwrap_or_default()
        .iter()
        .any(|c| c.type_ == "Established" && c.status == "True"))
}

pub(crate) fn apply_params() -> PatchParams {
    PatchParams::apply(FIELD_MANAGER).force()
}

/// Apply params for the size/keys sample — a DIFFERENT field manager, so the
/// partial body merges instead of pruning the provisioner's whole status.
/// See [`crate::SIZE_FIELD_MANAGER`] for what it cost to learn that.
pub(crate) fn size_apply_params() -> PatchParams {
    PatchParams::apply(crate::SIZE_FIELD_MANAGER).force()
}

/// Retry budget for the GC's `spec.managed.roles` read-modify-write
/// (mirrors the provisioner's [`ROLE_RMW_RETRIES`]).
pub(crate) const GC_ROLE_RMW_RETRIES: usize = ROLE_RMW_RETRIES;

// ---------------------------------------------------------------------------
// Status + finalizer I/O
// ---------------------------------------------------------------------------

/// Build the terminal status SSA-apply body. Always carries the `Ready`
/// condition the caller passed and a `ready` bool DERIVED from it
/// (`ready = cond.status == "True"`). `connectionSecretRef` and `volumeClaimRef` are
/// mutually-exclusive optionals: the pg/redis backends send
/// `connectionSecretRef` (a connection Secret), the disk backend sends
/// `volumeClaimRef` (the PVC name) and no Secret. When an `allocation`
/// `(instance, dbnum)` is threaded (the dragonfly path), it ALSO re-sends
/// `status.instance` + `status.dbnum`.
///
/// ## Why the allocation MUST ride this terminal body (2.6 Fix #1)
///
/// Server-side apply REPLACES (does not accumulate) a field manager's owned
/// field-set on each apply. The dragonfly path writes status in two applies
/// under the SAME manager: `patch_allocation` writes ONLY instance+dbnum (a
/// crash-recovery checkpoint), then THIS terminal apply runs. If the
/// terminal body omitted instance+dbnum, this apply's field-set would no
/// longer include them and SSA would PRUNE the allocation — handing the same
/// dbnum to a new claim (isolation breach), breaking the ACL re-pin loop
/// (WRONGPASS after a pod restart), and snapshotting an empty allocation
/// into the GC (leaked ACL user). Re-sending the full provisioner-owned
/// status in the terminal apply keeps all four fields owned — the same
/// full-body re-send the crate uses in `cnpg.rs` / `gc.rs`. The CNPG path
/// threads `None` (it owns no instance/dbnum) and is unaffected.
/// The optional fields a claim-status apply may carry (2.22d).
///
/// Bundled rather than passed positionally because the list had grown to
/// four `Option`s and every call site read `None, None, None` — a shape in
/// which a miscount compiles cleanly and writes the wrong field. Named
/// fields make each site say which half of the claim it is publishing.
#[derive(Default, Clone, Copy)]
pub(crate) struct ClaimStatusFields<'a> {
    /// CNPG / dragonfly publish this; the disk backends do not.
    pub(crate) conn_secret_name: Option<&'a str>,
    /// The disk backends publish this; CNPG / dragonfly do not.
    pub(crate) volume_claim_ref: Option<&'a str>,
    /// Dragonfly's `(instance, dbnum)` allocation.
    pub(crate) allocation: Option<(&'a str, u16)>,
    /// Used/total bytes of the volume behind a disk claim (2.22d / D8), and
    /// absent when the sample failed.
    ///
    /// Carries its SCOPE (D29): for a local-path volume the kubelet reports
    /// the backing filesystem, so these are the host disk's numbers, not the
    /// claim's. Recording which one was measured is what stops a 1Gi claim
    /// from being rendered as an 80GB one.
    pub(crate) capacity: Option<VolumeSample>,
    /// Last converged `ResourceClaim.metadata.generation` (`jetstream` claims,
    /// WI-822). Omitted on non-jetstream claims so SSA never owns it there.
    pub(crate) observed_generation: Option<i64>,
}

fn status_apply_body(
    name: &str,
    cond: ResourceClaimCondition,
    fields: ClaimStatusFields<'_>,
) -> Value {
    let ClaimStatusFields {
        conn_secret_name,
        volume_claim_ref,
        allocation,
        capacity,
        observed_generation,
    } = fields;
    // `ready` is DERIVED from the Ready condition the caller passed (the
    // `cond` arg is always the `Ready` condition): `ready=true` iff the
    // condition is `True`. The success paths (CNPG / dragonfly / disk /
    // shared-disk bind) pass `Ready=True` → `ready:true` (unchanged); the
    // not-ready paths (e.g. shared-disk `AwaitingSharedVolume`) pass
    // `Ready=False` → `ready:false`. Hard-coding `ready:true` here let a
    // `Ready=False` write still flip `ready` true, so `should_provision`
    // then skipped the claim forever (walk-found: a reference-claim to a
    // missing SharedVolume came up `ready:true` with no durable
    // `Ready` condition).
    let ready = cond.status == "True";
    let mut status = json!({
        "ready": ready,
        "conditions": [cond],
    });
    // The CNPG / dragonfly backends publish a `connectionSecretRef`; the
    // disk backend publishes a `volumeClaimRef` instead (no Secret). Only
    // the relevant field is sent so SSA never owns an empty placeholder.
    if let Some(conn) = conn_secret_name {
        status["connectionSecretRef"] = json!(conn);
    }
    if let Some(vcr) = volume_claim_ref {
        status["volumeClaimRef"] = json!(vcr);
    }
    // 2.22d (D8): only sent when sampled, so a cycle that could not read the
    // kubelet leaves the previous figure alone instead of pruning it to
    // nothing. An absent capacity means "not measured this pass", which is
    // different from "empty" and must not render as it.
    if let Some(VolumeSample { used, cap, scope }) = capacity {
        status["capacity"] = json!({ "usedBytes": used, "capacityBytes": cap, "scope": scope });
    }
    if let Some((instance, dbnum)) = allocation {
        status["instance"] = json!(instance);
        status["dbnum"] = json!(dbnum);
    }
    if let Some(gen) = observed_generation {
        status["observedGeneration"] = json!(gen);
    }
    json!({
        "apiVersion": "apprafter.io/v1alpha1",
        "kind": "ResourceClaim",
        "metadata": { "name": name },
        "status": status,
    })
}

/// SSA-patch the claim status with `ready` / `connectionSecretRef` / the
/// `Ready` condition, plus (when threaded) the provisioner-owned
/// `instance` / `dbnum` allocation. Never touches `provider` or
/// `Scheduled`. See [`status_apply_body`] for why the allocation MUST ride
/// the terminal apply.
/// On-disk bytes of a claim's Postgres database (2.22d / D8).
///
/// Scraped from the CNPG instance manager's Prometheus exporter, which runs
/// on every instance pod and exports `cnpg_pg_database_size_bytes{datname}`
/// among its DEFAULT metrics. No SQL client, and — the part that makes this
/// better rather than merely cheaper — the exporter holds its own metrics
/// connection, so the scrape costs nothing from the shared cluster's
/// `max_connections`, which a client of ours would take from the tenants it
/// is measuring.
///
/// One scrape carries every tenant database on the cluster, so the TTL cache
/// on `ctx.backend_metrics` means this costs one HTTP GET per cluster per
/// window however many claims ask.
///
/// `None` on any failure — an unreadable Cluster CR, no primary yet, an
/// unreachable pod, an absent metric. Decorative: it must never fail the
/// reconcile that called it.
///
/// Returns the STAGE that produced nothing on failure, rather than a bare
/// `None`. Four stages can each yield nothing and they call for four different
/// fixes; collapsing them into `None` is why this sampler could be inert on
/// every cluster we ever ran while the log said nothing either way (2.22d
/// shipped it that way; the 2.22 e2e battery is what noticed).
async fn sample_pg_size_bytes(
    ctx: &Context,
    cnpg_ns: &str,
    cluster: &str,
    datname: &str,
) -> Result<i64, String> {
    let api: Api<DynamicObject> = Api::namespaced_with(ctx.client.clone(), cnpg_ns, &cluster_ar());
    let cr = match api.get_opt(cluster).await {
        Ok(Some(cr)) => cr,
        Ok(None) => return Err(format!("CNPG Cluster {cnpg_ns}/{cluster} not found")),
        Err(e) => return Err(format!("reading CNPG Cluster {cnpg_ns}/{cluster}: {e}")),
    };
    let Some(primary) = cr
        .data
        .pointer("/status/currentPrimary")
        .and_then(Value::as_str)
    else {
        return Err(format!(
            "CNPG Cluster {cnpg_ns}/{cluster} has no status.currentPrimary yet"
        ));
    };
    let body = ctx
        .backend_metrics
        .body_for_pod(&ctx.client, cnpg_ns, primary, 9187, "/metrics")
        .await
        .map_err(|e| format!("scraping {cnpg_ns}/{primary}:9187/metrics: {e}"))?;
    let read = |b: &str| {
        operator_core::promscrape::parse_labelled_gauge(
            b,
            "cnpg_pg_database_size_bytes",
            "datname",
            datname,
        )
        .map(|v| v as i64)
    };
    if let Some(v) = read(&body) {
        return Ok(v);
    }

    // MISS — which may only mean the cached body predates this database.
    // The scrape cache holds a body for 300s and every tenant on this backend
    // shares it, so a claim provisioned a minute ago is asking about a
    // database that did not exist when the body was captured. Re-scrape ONCE
    // before concluding the figure is unavailable; if it is still absent from
    // a body taken just now, it is genuinely absent.
    let body = ctx
        .backend_metrics
        .body_for_pod_uncached(&ctx.client, cnpg_ns, primary, 9187, "/metrics")
        .await
        .map_err(|e| format!("re-scraping {cnpg_ns}/{primary}:9187/metrics: {e}"))?;
    read(&body).ok_or_else(|| {
        let seen = operator_core::promscrape::label_values(
            &body,
            "cnpg_pg_database_size_bytes",
            "datname",
        );
        if seen.is_empty() {
            format!(
                "scraped {cnpg_ns}/{primary} but it publishes no \
                 cnpg_pg_database_size_bytes at all — the metric is not enabled on this cluster"
            )
        } else {
            format!(
                "scraped {cnpg_ns}/{primary}: cnpg_pg_database_size_bytes exists for \
                 datname [{}] but not for {datname}",
                seen.join(", ")
            )
        }
    })
}

/// Refresh `status.size` on a claim that is already ready (2.22d / D8).
///
/// Runs on the 60s gate rather than the provisioning path, because a ready
/// claim never provisions again — `should_provision` returns false — and a
/// size that only ever reflected provisioning time would be a number frozen
/// at zero.
///
/// DEADBAND, and it is load-bearing. Every status write bumps
/// `resourceVersion` and wakes this controller again, so an unconditional
/// stamp would write once per claim per window forever and each write would
/// fire its own reconcile. Only a material move — or a sample older than an
/// hour — earns a write.
async fn refresh_claim_size(ctx: &Context, claim: &ResourceClaim, ns: &str, name: &str) {
    // An OWNED DISK is refreshed here too, and until 2.22 it was not.
    //
    // `status.capacity` was sampled in exactly one place — inside
    // `provision_disk` — which runs once, at a moment when no pod has mounted
    // the PVC yet, so the kubelet reports no volume stats and the sample is
    // `None`. A ready claim never provisions again (`should_provision` is
    // false), and this gate returned early for every non-`pg` type. So the
    // disk half of D8 — the one figure with a meaningful denominator, the one
    // `volume status` and the `app status` claims table are supposed to show —
    // never populated on any cluster. Built, unit-tested, unreachable: the
    // fourth defect of that exact shape in this subphase.
    if claim.spec.type_ == "disk" {
        refresh_claim_capacity(ctx, claim, ns, name).await;
        return;
    }
    if claim.spec.type_ != "pg" {
        return;
    }
    let cnpg_ns = DEFAULT_CNPG_NAMESPACE;
    let datname = cnpg::pg_identifier(ns, name);
    let bytes = match sample_pg_size_bytes(ctx, cnpg_ns, DEFAULT_CNPG_CLUSTER, &datname).await {
        Ok(b) => b,
        Err(why) => {
            // A sampler that has NEVER produced a figure for this claim is a
            // different thing from one that missed a tick, and only the first
            // is worth a human's attention: it means the signal does not work
            // here AT ALL. Warn once per claim in that state; a claim that
            // already carries a figure stays at debug so a flapping endpoint
            // cannot turn the log into a firehose.
            let never_measured = claim
                .status
                .as_ref()
                .and_then(|s| s.size.as_ref())
                .and_then(|z| z.bytes)
                .is_none();
            if never_measured {
                warn!(%name, %ns, %why, "database size has never been measured for this claim");
            } else {
                tracing::debug!(%name, %ns, %why, "size sample missed a tick");
            }
            return;
        }
    };
    let previous = claim.status.as_ref().and_then(|s| s.size.clone());
    if !size_write_is_worth_it(
        previous.as_ref(),
        bytes,
        &jiff::Timestamp::now().to_string(),
    ) {
        return;
    }
    let api: Api<ResourceClaim> = Api::namespaced(ctx.client.clone(), ns);
    let body = json!({
        "apiVersion": "apprafter.io/v1alpha1",
        "kind": "ResourceClaim",
        "metadata": { "name": name },
        "status": { "size": {
            "bytes": bytes,
            "measuredAt": jiff::Timestamp::now().to_string(),
        }},
    });
    // DEDICATED manager, not `apply_params()`. This body carries only
    // `status.size`, and SSA replaces a manager's field-set on every apply —
    // so under the provisioner's own manager it would prune `ready`,
    // `instance`, `dbnum` and `connectionSecretRef`, re-provisioning a live
    // claim and handing its dbnum away. See `crate::SIZE_FIELD_MANAGER`.
    if let Err(e) = api
        .patch_status(name, &size_apply_params(), &Patch::Apply(&body))
        .await
    {
        tracing::debug!(%name, %ns, %e, "size refresh status write failed (retrying next tick)");
    }
}

/// Refresh `status.capacity` on a ready OWNED-disk claim (2.22d / D8).
///
/// Separate from the pg arm because the figure, its source and its deadband
/// all differ: this is the kubelet's own view of a volume THIS claim owns, so
/// it has a denominator and the useful reading is a fraction.
///
/// No staleness clause, deliberately. `ClaimCapacity` carries no `measuredAt`
/// — there is no timestamp that could read as ancient — so a purely material
/// deadband is the whole rule. Adding a refresh-on-age would write on a fixed
/// cadence forever, and every status write wakes this controller again.
async fn refresh_claim_capacity(ctx: &Context, claim: &ResourceClaim, ns: &str, name: &str) {
    let Some(pvc) = claim
        .status
        .as_ref()
        .and_then(|s| s.volume_claim_ref.clone())
        .filter(|p| !p.is_empty())
    else {
        return;
    };
    let Some(VolumeSample { used, cap, scope }) = sample_claim_volume(ctx, &pvc).await else {
        // Same rule as the pg arm: never-measured is the actionable state.
        let never_measured = claim
            .status
            .as_ref()
            .and_then(|s| s.capacity.as_ref())
            .is_none();
        if never_measured {
            let why = sample_claim_volume_detailed(ctx, &pvc)
                .await
                .err()
                .unwrap_or_else(|| "unknown".to_string());
            warn!(
                %name, %ns, %pvc, %why,
                "disk usage has never been measured for this claim"
            );
        }
        return;
    };
    let previous = claim
        .status
        .as_ref()
        .and_then(|s| s.capacity.as_ref())
        .map(|c| c.used_bytes);
    if !figure_moved_materially(previous, used, BYTES_DEADBAND) {
        return;
    }
    let api: Api<ResourceClaim> = Api::namespaced(ctx.client.clone(), ns);
    let body = json!({
        "apiVersion": "apprafter.io/v1alpha1",
        "kind": "ResourceClaim",
        "metadata": { "name": name },
        "status": { "capacity": { "usedBytes": used, "capacityBytes": cap, "scope": scope } },
    });
    // DEDICATED manager, for the reason spelled out on the pg arm: SSA
    // replaces a manager's whole field-set, so a partial body under the
    // provisioner's own manager would prune the rest of the claim's status.
    if let Err(e) = api
        .patch_status(name, &size_apply_params(), &Patch::Apply(&body))
        .await
    {
        tracing::debug!(%name, %ns, %e, "capacity refresh status write failed (retrying next tick)");
    }
}

/// Whether a new size sample is worth a status write (2.22d / D8).
///
/// Pure, so the deadband is testable — and it needs to be, because getting
/// it wrong is not a wrong number but a write loop: each status write wakes
/// the controller, which samples again, which writes again.
///
/// Writes when there is no previous figure, when it moved by more than 1%
/// or 1 MiB, or when the last sample is over an hour old. The age clause
/// exists so a database that genuinely stops changing still shows a fresh
/// `measuredAt` rather than looking abandoned.
pub fn size_write_is_worth_it(
    previous: Option<&operator_core::ClaimSize>,
    bytes: i64,
    now_rfc3339: &str,
) -> bool {
    let Some(prev) = previous else { return true };
    figure_write_is_worth_it(
        prev.bytes,
        prev.measured_at.as_deref(),
        bytes,
        BYTES_DEADBAND,
        now_rfc3339,
    )
}

/// Whether a new Dragonfly key count is worth a status write (2.22d / D8).
///
/// The redis figure is sampled from the ACL resync loop, which sleeps on a
/// fixed interval rather than waking on `resourceVersion`, so the deadband
/// here is not guarding against the write loop the Postgres one guards
/// against — it is just declining to churn an object every five minutes for
/// a number that did not move.
pub fn keys_write_is_worth_it(
    previous: Option<&operator_core::ClaimSize>,
    keys: i64,
    now_rfc3339: &str,
) -> bool {
    let Some(prev) = previous else { return true };
    figure_write_is_worth_it(
        prev.keys,
        prev.measured_at.as_deref(),
        keys,
        KEYS_DEADBAND,
        now_rfc3339,
    )
}

/// A move of more than a mebibyte is worth recording whatever the database's
/// size, so a large one is not held to a proportional threshold it would
/// take gigabytes to cross.
const BYTES_DEADBAND: i64 = 1_048_576;

/// The same role for a key count. Small enough that a tenant watching their
/// cache fill sees it move, large enough that ordinary churn on a busy
/// keyspace does not rewrite the object on every tick.
const KEYS_DEADBAND: i64 = 100;

/// The deadband itself, over one figure and its own absolute threshold.
///
/// Shared by both sampled figures so bytes and keys cannot drift into
/// different write cadences.
///
/// Writes when there is no previous figure, when it moved materially, or
/// when the last sample is over an hour old. "Material" is a move past
/// `absolute` OR past 1% — the two clauses cover each other, since the
/// proportional one is useless on a tiny figure and the absolute one is
/// useless on a huge one.
///
/// Crossing zero is always material and is handled first. For bytes that is
/// a formality, since an empty Postgres database still occupies megabytes;
/// for keys it is the common case, because an empty logical DB is a normal
/// steady state, and without this clause a tenant's first writes would show
/// up only when the staleness timer eventually fired.
fn figure_write_is_worth_it(
    previous: Option<i64>,
    previous_measured_at: Option<&str>,
    sample: i64,
    absolute: i64,
    now_rfc3339: &str,
) -> bool {
    // `figure_moved_materially` already returns true for an absent previous,
    // so the first-sample case is covered before the staleness clause.
    if figure_moved_materially(previous, sample, absolute) {
        return true;
    }
    previous_measured_at
        .and_then(|t| str::parse::<jiff::Timestamp>(t).ok())
        .zip(str::parse::<jiff::Timestamp>(now_rfc3339).ok())
        .map(|(then, now)| now.duration_since(then).as_secs() > 3600)
        .unwrap_or(true)
}

/// Did the figure move enough to be worth telling anyone about?
///
/// Extracted from [`figure_write_is_worth_it`] so the capacity arm can use the
/// materiality rule WITHOUT the staleness clause — `ClaimCapacity` carries no
/// timestamp, so "refresh because the sample is old" has nothing to read and
/// would degrade into an unconditional write on every tick.
///
/// An absent previous figure is always material: the first sample is the one
/// that turns an empty surface into a number.
fn figure_moved_materially(previous: Option<i64>, sample: i64, absolute: i64) -> bool {
    let Some(prev) = previous else { return true };
    if prev == 0 || sample == 0 {
        return prev != sample;
    }
    let delta = (sample - prev).abs();
    delta > absolute || delta * 100 / prev >= 1
}

/// Used/total bytes of a claim's own PVC, sampled from the kubelet (2.22d / D8).
///
/// Only meaningful for an OWNED disk: it has its own PVC and therefore its
/// own denominator. A `pg` or `redis` claim is a tenant of a shared backend,
/// where a per-tenant byte count has no per-tenant limit to be read against,
/// and the actionable figure is the backend's own fullness instead.
///
/// `None` on any failure — an unreadable kubelet leaves the previous figure
/// alone rather than failing a provision that otherwise succeeded, and the
/// status writer omits the field so SSA does not prune it.
async fn sample_claim_volume(ctx: &Context, pvc_name: &str) -> Option<VolumeSample> {
    sample_claim_volume_detailed(ctx, pvc_name).await.ok()
}

/// [`sample_claim_volume`] given at most [`PROVISION_SAMPLE_BOUND`] (WI-400).
///
/// For the provisioning paths, where the sample precedes the terminal status
/// write: a read that does not answer costs the provision its figure, never
/// its write. `None` here means exactly what any other failed sample means:
/// the field is omitted from the apply.
async fn sample_claim_volume_bounded(ctx: &Context, pvc_name: &str) -> Option<VolumeSample> {
    match tokio::time::timeout(PROVISION_SAMPLE_BOUND, sample_claim_volume(ctx, pvc_name)).await {
        Ok(sample) => sample,
        Err(_) => {
            warn!(
                %pvc_name, bound_secs = PROVISION_SAMPLE_BOUND.as_secs(),
                "volume sample did not finish within its bound — writing status without it"
            );
            None
        }
    }
}

/// As [`sample_claim_volume`], but naming the stage that produced nothing.
///
/// Three stages can each yield nothing and they mean different things: no
/// readable node, no kubelet summary (RBAC on `nodes/proxy`), or a summary
/// that simply carries no entry for this PVC. The last is not necessarily a
/// defect — the kubelet reports volume statistics only for volume plugins that
/// implement a metrics provider, and a `hostPath`-backed volume (what
/// local-path-provisioner hands out on kind) does not. Saying which one it is
/// keeps "unsupported here" from reading as "broken".
async fn sample_claim_volume_detailed(
    ctx: &Context,
    pvc_name: &str,
) -> Result<VolumeSample, String> {
    let nodes = Api::<k8s_openapi::api::core::v1::Node>::all(ctx.client.clone())
        .list(&Default::default())
        .await
        .map_err(|e| format!("listing nodes: {e}"))?;
    let node = nodes
        .items
        .first()
        .ok_or_else(|| "no nodes readable".to_string())?
        .name_any();
    let summary = ctx
        .capacity
        .summary_for_node(&ctx.client, &node)
        .await
        .ok_or_else(|| format!("no kubelet stats summary for node {node}"))?;
    let (used, cap) = operator_core::capacity::pvc_usage(&summary, pvc_name).ok_or_else(|| {
        let reported = operator_core::capacity::reported_pvc_names(&summary);
        if reported.is_empty() {
            format!(
                "the kubelet on {node} reports NO volume statistics at all — its volume plugin \
                 has no metrics provider (hostPath-backed volumes, e.g. local-path on kind, \
                 never report)"
            )
        } else {
            format!(
                "the kubelet on {node} reports volume stats for [{}] but not for {pvc_name}",
                reported.join(", ")
            )
        }
    })?;
    // D29: decide from THIS summary whether the figure is the volume's own or
    // the host disk's. Both numbers come out of one document, so the comparison
    // cannot be skewed by two samples taken a poll apart.
    let scope = operator_core::capacity::capacity_scope(
        cap,
        operator_core::capacity::node_fs_capacity(&summary),
    );
    Ok(VolumeSample { used, cap, scope })
}

/// A sampled volume figure, and WHICH THING it measured (D29).
///
/// The scope is not decoration. For a local-path volume the kubelet reports
/// the backing filesystem, so `cap` is the node's disk — and a reader told
/// "1Gi claim: 74.8 GiB capacity" has been misinformed by a number that is
/// individually correct.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct VolumeSample {
    pub used: i64,
    pub cap: i64,
    pub scope: &'static str,
}

pub(crate) async fn patch_status(
    client: &Client,
    ns: &str,
    name: &str,
    cond: ResourceClaimCondition,
    fields: ClaimStatusFields<'_>,
) -> Result<(), ReconcileError> {
    let api: Api<ResourceClaim> = Api::namespaced(client.clone(), ns);
    let body = status_apply_body(name, cond, fields);
    api.patch_status(name, &apply_params(), &Patch::Apply(&body))
        .await?;
    Ok(())
}

/// SSA-patch claim status only when one of the provisioner-owned fields
/// differs from the existing `ResourceClaim.status`, preventing a self-echo
/// watch loop on repeated pending requeues.
pub(crate) async fn patch_status_if_changed(
    client: &Client,
    claim: &ResourceClaim,
    ns: &str,
    name: &str,
    cond: ResourceClaimCondition,
    fields: ClaimStatusFields<'_>,
) -> Result<(), ReconcileError> {
    let desired_ready = cond.status == "True";
    let unchanged = claim.status.as_ref().is_some_and(|s| {
        let ready_cond_matches = s
            .conditions
            .as_ref()
            .and_then(|cs| cs.iter().find(|c| c.type_ == COND_READY))
            .is_some_and(|c| {
                c.status == cond.status && c.reason == cond.reason && c.message == cond.message
            });
        let capacity_matches = match (s.capacity.as_ref(), fields.capacity) {
            (None, None) => true,
            (Some(prev), Some(next)) => {
                prev.used_bytes == next.used
                    && prev.capacity_bytes == next.cap
                    && prev.scope.as_deref() == Some(next.scope)
            }
            _ => false,
        };
        let alloc_matches = match (s.instance.as_deref(), s.dbnum, fields.allocation) {
            (None, None, None) => true,
            (Some(pi), Some(pd), Some((ni, nd))) => pi == ni && pd == nd,
            _ => false,
        };
        s.ready == Some(desired_ready)
            && ready_cond_matches
            && s.connection_secret_ref.as_deref() == fields.conn_secret_name
            && s.volume_claim_ref.as_deref() == fields.volume_claim_ref
            && alloc_matches
            && capacity_matches
            && s.observed_generation == fields.observed_generation
    });
    if unchanged {
        return Ok(());
    }
    patch_status(client, ns, name, cond, fields).await
}

/// Merge-patch the claim's `metadata.finalizers` to `list`.
async fn set_finalizers(
    client: &Client,
    ns: &str,
    name: &str,
    list: Vec<String>,
) -> Result<(), ReconcileError> {
    let api: Api<ResourceClaim> = Api::namespaced(client.clone(), ns);
    let patch = json!({ "metadata": { "finalizers": list } });
    api.patch(name, &PatchParams::default(), &Patch::Merge(&patch))
        .await?;
    Ok(())
}

// ---------------------------------------------------------------------------
// Pure decision helpers (unit-tested without a cluster)
// ---------------------------------------------------------------------------

fn is_scheduled_with_provider(status: &Value) -> bool {
    let provider_set = status
        .pointer("/provider")
        .and_then(Value::as_str)
        .map(|p| !p.is_empty())
        .unwrap_or(false);
    if !provider_set {
        return false;
    }
    status
        .pointer("/conditions")
        .and_then(Value::as_array)
        .map(|conds| {
            conds.iter().any(|c| {
                c.get("type").and_then(Value::as_str) == Some(COND_SCHEDULED)
                    && c.get("status").and_then(Value::as_str) == Some("True")
            })
        })
        .unwrap_or(false)
}

/// True iff the claim is ready to be provisioned: the scheduler set
/// `Scheduled=True`, `status.provider` is a non-empty string, and the
/// claim is not already `ready` (don't re-provision a done claim).
pub fn should_provision(status: &Value) -> bool {
    if status.pointer("/ready").and_then(Value::as_bool) == Some(true) {
        return false;
    }
    is_scheduled_with_provider(status)
}

/// True iff a ready `jetstream` claim has drifted from its last converged
/// `metadata.generation` (`observedGeneration != generation`, WI-822) — either
/// because its `spec.jetstream` was edited (`generation` incremented) or because
/// it became ready before `observedGeneration` existed (`None`).
pub fn needs_jetstream_reconcile(claim: &ResourceClaim, status: &Value) -> bool {
    if claim.spec.type_ != "jetstream" {
        return false;
    }
    if status.pointer("/ready").and_then(Value::as_bool) != Some(true) {
        return false;
    }
    if !is_scheduled_with_provider(status) {
        return false;
    }
    let Some(gen) = claim.metadata.generation else {
        return false;
    };
    status
        .pointer("/observedGeneration")
        .and_then(Value::as_i64)
        != Some(gen)
}

/// Build the `Ready` condition, preserving `lastTransitionTime` when the
/// `(type, status)` pair is unchanged — the same hot-loop guard the
/// scheduler uses. Always emits the `Ready` type.
pub fn ready_condition(
    status: &str,
    reason: &str,
    message: &str,
    previous: &[ResourceClaimCondition],
) -> ResourceClaimCondition {
    let last_transition_time = previous
        .iter()
        .find(|c| c.type_ == COND_READY && c.status == status)
        .map(|c| c.last_transition_time.clone())
        .unwrap_or_else(|| jiff::Timestamp::now().to_string());
    ResourceClaimCondition {
        type_: COND_READY.to_string(),
        status: status.to_string(),
        last_transition_time,
        reason: Some(reason.to_string()),
        message: Some(message.to_string()),
    }
}

/// Deterministic name for a claim's connection Secret (in the claim's
/// own namespace).
pub fn connection_secret_name(claim_name: &str) -> String {
    format!("{claim_name}-conn")
}

/// Build the connection Secret apply body: an `Opaque` Secret carrying
/// decomposed pg connection keys (`url`, `user`, `pass`, `host`, `port`,
/// `db`), with an `ownerReference` back to the `ResourceClaim` so it
/// cascades on claim delete (no finalizer needed for it).
///
/// The canonical key names MUST stay in sync with the renderer's
/// `NEEDS_ENV_BINDINGS` table and the schema enum added in 2.12 — do not
/// rename without updating those.
#[allow(clippy::too_many_arguments)]
pub fn connection_secret_object(
    name: &str,
    ns: &str,
    role: &str,
    password: &str,
    host: &str,
    port: u16,
    db: &str,
    owner_uid: &str,
    owner_name: &str,
) -> Value {
    let url = format!("postgresql://{role}:{password}@{host}:{port}/{db}");
    json!({
        "apiVersion": "v1",
        "kind": "Secret",
        "metadata": {
            "name": name,
            "namespace": ns,
            "labels": {
                "apprafter.io/managed-by": "apprafter",
            },
            "ownerReferences": [{
                "apiVersion": "apprafter.io/v1alpha1",
                "kind": "ResourceClaim",
                "name": owner_name,
                "uid": owner_uid,
                "controller": true,
                "blockOwnerDeletion": true,
            }],
        },
        "type": "Opaque",
        "stringData": {
            "url":  url,
            "user": role,
            "pass": password,
            "host": host,
            "port": port.to_string(),
            "db":   db,
        },
    })
}

/// Build the dragonfly connection Secret apply body: an `Opaque` Secret
/// carrying decomposed redis connection keys (`url`, `host`, `port`, `user`,
/// `pass`, `db`, `channelPrefix`), owner-ref'd to the `ResourceClaim` so
/// it cascades on claim delete.
///
/// `db` is the `$N`-pinned database index as a string. `channelPrefix` is
/// the pub/sub prefix (`{user}:`) that the `&{user}:*` ACL enforces.
///
/// The canonical key names MUST stay in sync with the renderer's
/// `NEEDS_ENV_BINDINGS` table and the schema enum added in 2.12 — do not
/// rename without updating those. The ACL re-pin loop reads `pass`
/// directly; do not remove it.
#[allow(clippy::too_many_arguments)]
pub fn redis_connection_secret_object(
    name: &str,
    ns: &str,
    user: &str,
    password: &str,
    host: &str,
    port: u16,
    db: u16,
    channel_prefix: &str,
    owner_uid: &str,
    owner_name: &str,
) -> Value {
    let url = format!("redis://{user}:{password}@{host}:{port}/{db}");
    json!({
        "apiVersion": "v1",
        "kind": "Secret",
        "metadata": {
            "name": name,
            "namespace": ns,
            "labels": {
                "apprafter.io/managed-by": "apprafter",
            },
            "ownerReferences": [{
                "apiVersion": "apprafter.io/v1alpha1",
                "kind": "ResourceClaim",
                "name": owner_name,
                "uid": owner_uid,
                "controller": true,
                "blockOwnerDeletion": true,
            }],
        },
        "type": "Opaque",
        "stringData": {
            "url":           url,
            "host":          host,
            "port":          port.to_string(),
            "user":          user,
            "pass":          password,
            "db":            db.to_string(),
            "channelPrefix": channel_prefix,
        },
    })
}

/// Build the flat `apprafter.io/v1alpha1` `RetainedClaim` SSA-apply body
/// the finalizer snapshots into `apprafter-system` before un-finalizing
/// a deleted claim (Phase 2.4f).
///
/// `snapshot_name` is `cnpg::k8s_name(claim_ns, claim_name)` — a
/// deterministic, DNS-1123-safe name that encodes the claim origin, so
/// every claim maps to a unique RetainedClaim in the single
/// `apprafter-system` namespace and a crash-then-retry re-applies the
/// byte-identical object (idempotent SSA). The original
/// `(claim_name, claim_ns)` lineage is preserved in `spec.claimRef`.
fn stamp_retained_uids(spec: &mut Value, claim_uid: Option<&str>, owner_app_uid: Option<&str>) {
    if let Some(uid) = claim_uid.filter(|s| !s.is_empty()) {
        spec["claimUid"] = json!(uid);
    }
    if let Some(owner) = owner_app_uid.filter(|s| !s.is_empty()) {
        spec["ownerAppUid"] = json!(owner);
    }
}

#[allow(clippy::too_many_arguments)]
pub fn retained_claim_object(
    snapshot_name: &str,
    claim_name: &str,
    claim_ns: &str,
    provider: &str,
    backend: &str,
    cnpg_cluster: &str,
    cnpg_namespace: &str,
    role: &str,
    database: &str,
    database_object_name: &str,
    password_secret_name: &str,
    retain_until: &str,
    claim_uid: Option<&str>,
    owner_app_uid: Option<&str>,
) -> Value {
    let mut obj = json!({
        "apiVersion": "apprafter.io/v1alpha1",
        "kind": "RetainedClaim",
        "metadata": {
            "name": snapshot_name,
            "namespace": RETAINED_CLAIM_NAMESPACE,
        },
        "spec": {
            "claimRef": {
                "name": claim_name,
                "namespace": claim_ns,
            },
            "provider": provider,
            "backend": backend,
            "cnpgCluster": cnpg_cluster,
            "cnpgNamespace": cnpg_namespace,
            "role": role,
            "database": database,
            "databaseObjectName": database_object_name,
            "passwordSecretName": password_secret_name,
            "retainUntil": retain_until,
        },
    });
    stamp_retained_uids(&mut obj["spec"], claim_uid, owner_app_uid);
    obj
}

/// Build the flat `RetainedClaim` SSA-apply body for a DRAGONFLY claim
/// (2.6-4). Carries the allocation (`instance` / `dbnum`), the `$N` ACL
/// username, and the connection-Secret ref/namespace — everything the GC
/// (2.6-7) needs to `FLUSHDB` + `ACL DELUSER` + drop the Secret once
/// `retainUntil` passes. No CNPG fields are set (the GC backend-dispatches
/// on `spec.backend`). Same deterministic `snapshot_name` /
/// `apprafter-system` placement / `claimRef` lineage as the CNPG path.
#[allow(clippy::too_many_arguments)]
pub fn retained_claim_dragonfly_object(
    snapshot_name: &str,
    claim_name: &str,
    claim_ns: &str,
    provider: &str,
    instance: &str,
    dbnum: u16,
    acl_user: &str,
    connection_secret_ref: &str,
    connection_secret_namespace: &str,
    retain_until: &str,
    claim_uid: Option<&str>,
    owner_app_uid: Option<&str>,
) -> Value {
    let mut obj = json!({
        "apiVersion": "apprafter.io/v1alpha1",
        "kind": "RetainedClaim",
        "metadata": {
            "name": snapshot_name,
            "namespace": RETAINED_CLAIM_NAMESPACE,
        },
        "spec": {
            "claimRef": {
                "name": claim_name,
                "namespace": claim_ns,
            },
            "provider": provider,
            "backend": "dragonfly",
            "instance": instance,
            "dbnum": dbnum,
            "aclUser": acl_user,
            "connectionSecretRef": connection_secret_ref,
            "connectionSecretNamespace": connection_secret_namespace,
            "retainUntil": retain_until,
        },
    });
    stamp_retained_uids(&mut obj["spec"], claim_uid, owner_app_uid);
    obj
}

/// Build the flat `RetainedClaim` SSA-apply body for a DISK claim
/// (2.6b-5). Carries the unowned RWO PVC reference (`volumeClaimRef` +
/// `volumeClaimNamespace`) — everything the GC (`gc_drop_disk`) needs to
/// delete the PVC once `retainUntil` passes. No CNPG / dragonfly fields
/// are set (the GC backend-dispatches on `spec.backend`). Same
/// deterministic `snapshot_name` / `apprafter-system` placement /
/// `claimRef` lineage as the other backends; the same deterministic name
/// the provisioner cancels on re-provision (reattach), so a redeploy
/// within grace keeps the PVC.
#[allow(clippy::too_many_arguments)]
pub fn retained_claim_disk_object(
    snapshot_name: &str,
    claim_name: &str,
    claim_ns: &str,
    provider: &str,
    volume_claim_ref: &str,
    volume_claim_namespace: &str,
    retain_until: &str,
    claim_uid: Option<&str>,
    owner_app_uid: Option<&str>,
) -> Value {
    let mut obj = json!({
        "apiVersion": "apprafter.io/v1alpha1",
        "kind": "RetainedClaim",
        "metadata": {
            "name": snapshot_name,
            "namespace": RETAINED_CLAIM_NAMESPACE,
        },
        "spec": {
            "claimRef": {
                "name": claim_name,
                "namespace": claim_ns,
            },
            "provider": provider,
            "backend": "disk",
            "volumeClaimRef": volume_claim_ref,
            "volumeClaimNamespace": volume_claim_namespace,
            "retainUntil": retain_until,
        },
    });
    stamp_retained_uids(&mut obj["spec"], claim_uid, owner_app_uid);
    obj
}

/// The `RetainedClaim` snapshot for a deleted jetstream claim (2.5e, ADR
/// 0061 §8).
///
/// **Why this exists at all** — walk-found, 2.5e: `Backend::Nats` had no
/// arm in `snapshot_retained_claim`'s dispatch, so a jetstream claim fell
/// through to the CNPG default shape and its GC then ran the CloudNativePG
/// reclaim against it — writing `ensure: absent` to a CNPG `Database`
/// object named after the jetstream claim and doing a CNPG role
/// read-modify-write, both aimed at `nats-system`. Observed verbatim:
/// `gc: Database set to ensure:absent (CNPG drops the DB)
/// database=claim-jslife-accta-jetstream cnpg_ns=nats-system`. Nothing
/// NATS-side was ever reclaimed, so the namespace account outlived its
/// last claim.
///
/// Carries no CNPG/dragonfly/disk field at all: `gc_backend` routes on
/// `spec.backend`, and every field this snapshot does carry is one
/// `gc_drop_nats` reads.
#[allow(clippy::too_many_arguments)]
pub fn retained_claim_nats_object(
    snapshot_name: &str,
    claim_name: &str,
    claim_ns: &str,
    provider: &str,
    nats_namespace: &str,
    app: &str,
    declared_streams: &[String],
    declared_consumers: &[String],
    connection_secret_ref: &str,
    connection_secret_namespace: &str,
    retain_until: &str,
    claim_uid: Option<&str>,
    owner_app_uid: Option<&str>,
) -> Value {
    let mut obj = json!({
        "apiVersion": "apprafter.io/v1alpha1",
        "kind": "RetainedClaim",
        "metadata": {
            "name": snapshot_name,
            "namespace": RETAINED_CLAIM_NAMESPACE,
        },
        "spec": {
            "claimRef": {
                "name": claim_name,
                "namespace": claim_ns,
            },
            "provider": provider,
            "backend": "nats",
            "natsNamespace": nats_namespace,
            "natsApp": app,
            "natsDeclaredStreams": declared_streams,
            "natsDeclaredConsumers": declared_consumers,
            "connectionSecretRef": connection_secret_ref,
            "connectionSecretNamespace": connection_secret_namespace,
            "retainUntil": retain_until,
        },
    });
    stamp_retained_uids(&mut obj["spec"], claim_uid, owner_app_uid);
    obj
}

/// `current` with the provisioner finalizer appended (idempotent).
fn with_finalizer(current: &[String]) -> Vec<String> {
    let mut out = current.to_vec();
    if !out.iter().any(|f| f == PROVISIONER_FINALIZER) {
        out.push(PROVISIONER_FINALIZER.to_string());
    }
    out
}

/// `current` without the provisioner finalizer.
fn without_finalizer(current: &[String]) -> Vec<String> {
    current
        .iter()
        .filter(|f| *f != PROVISIONER_FINALIZER)
        .cloned()
        .collect()
}

/// Generate a random alphanumeric password for a managed role.
pub(crate) fn generate_password() -> String {
    rand::rng()
        .sample_iter(&Alphanumeric)
        .take(PASSWORD_LEN)
        .map(char::from)
        .collect()
}

/// Find the matched `ServiceProvider` by name across all namespaces.
/// Providers are seeded into `apprafter-system`, but listing cluster-wide
/// keeps the controller agnostic to where they live.
pub(crate) async fn find_provider(
    client: &Client,
    provider_name: &str,
) -> Result<Option<ServiceProvider>, ReconcileError> {
    let providers: Vec<ServiceProvider> = Api::<ServiceProvider>::all(client.clone())
        .list(&Default::default())
        .await?
        .items;
    Ok(providers
        .into_iter()
        .find(|p| p.name_any() == provider_name))
}

#[cfg(test)]
mod tests {

    // ---- generate_password: the shape of every managed credential ----
    //
    // Added during the 2026-09 rand 0.8 -> 0.9 bump, which renamed
    // `rand::distributions` to `rand::distr` and `thread_rng()` to `rng()`.
    // Both are compile errors, so THAT bump was safe — but nothing here
    // asserted the resulting string's length or alphabet, so a future
    // dependency move that changed either (a different sampler, a narrower
    // alphabet) would weaken every Postgres and Redis role this operator
    // creates, silently and with every test still green. These pin the
    // contract rather than the implementation.

    #[test]
    fn a_generated_password_is_exactly_password_len_chars() {
        for _ in 0..64 {
            assert_eq!(super::generate_password().len(), super::PASSWORD_LEN);
        }
    }

    #[test]
    fn a_generated_password_is_ascii_alphanumeric_only() {
        // The value is interpolated into DSNs and SQL role statements, so a
        // non-alphanumeric byte is a quoting bug waiting to happen, not just
        // an aesthetic change.
        for _ in 0..64 {
            let pw = super::generate_password();
            assert!(
                pw.chars().all(|c| c.is_ascii_alphanumeric()),
                "generated password carried a non-alphanumeric character: {pw:?}"
            );
        }
    }

    #[test]
    fn two_generated_passwords_differ() {
        // Guards the degenerate failure mode a seeded or stubbed RNG would
        // introduce: same value every call, every role, every cluster.
        assert_ne!(super::generate_password(), super::generate_password());
    }

    // ---- 2.22d / D8: the materiality rule, alone ----

    #[test]
    fn a_first_sample_is_always_material() {
        // The one that turns an empty surface into a number.
        assert!(figure_moved_materially(None, 0, BYTES_DEADBAND));
        assert!(figure_moved_materially(None, 12_345, BYTES_DEADBAND));
    }

    #[test]
    fn a_move_across_zero_is_material_however_small() {
        // An empty logical DB is a normal steady state, so a tenant's FIRST
        // key must show up immediately rather than waiting out a deadband it
        // could never cross.
        assert!(figure_moved_materially(Some(0), 1, KEYS_DEADBAND));
        assert!(figure_moved_materially(Some(1), 0, KEYS_DEADBAND));
        assert!(!figure_moved_materially(Some(0), 0, KEYS_DEADBAND));
    }

    #[test]
    fn a_small_relative_move_on_a_large_figure_is_not_material() {
        // 1 GiB used, one extra byte: not worth a status write, and every
        // status write wakes this controller again.
        let gib: i64 = 1_073_741_824;
        assert!(!figure_moved_materially(Some(gib), gib + 1, BYTES_DEADBAND));
        // A whole percent is.
        assert!(figure_moved_materially(
            Some(gib),
            gib + gib / 100,
            BYTES_DEADBAND
        ));
        // So is more than the absolute floor, even sub-percent.
        assert!(figure_moved_materially(
            Some(gib * 100),
            gib * 100 + BYTES_DEADBAND + 1,
            BYTES_DEADBAND
        ));
    }

    #[test]
    fn capacity_uses_materiality_without_a_staleness_clause() {
        // The distinction that earned the extraction: `figure_write_is_worth_it`
        // ALSO writes when the previous sample is over an hour old, which needs
        // a timestamp. `ClaimCapacity` has none, so the capacity arm must use
        // the materiality rule alone or it would write on every 60s tick.
        let unchanged = figure_moved_materially(Some(500), 500, BYTES_DEADBAND);
        assert!(!unchanged, "an unchanged figure must not earn a write");
        let stale_would_write = figure_write_is_worth_it(
            Some(500),
            Some("2026-09-01T10:00:00+00:00"),
            500,
            BYTES_DEADBAND,
            "2026-09-01T12:00:00+00:00",
        );
        assert!(
            stale_would_write,
            "the size arm DOES refresh on age — that is the behaviour capacity must not inherit"
        );
    }
    use super::*;
    use serde_json::json;

    fn prev_cond(type_: &str, status: &str, ts: &str) -> ResourceClaimCondition {
        ResourceClaimCondition {
            type_: type_.to_string(),
            status: status.to_string(),
            last_transition_time: ts.to_string(),
            reason: Some("Reason".to_string()),
            message: Some("msg".to_string()),
        }
    }

    // --- should_provision() ---

    #[test]
    fn a_first_sample_always_writes() {
        assert!(size_write_is_worth_it(None, 1000, "2026-08-31T10:00:00Z"));
    }

    #[test]
    fn an_unchanged_size_does_not_write() {
        // The deadband is not a nicety. Every status write bumps
        // resourceVersion and wakes this controller, which samples again and
        // writes again — an unconditional stamp is a write loop, not a
        // chatty log line.
        let prev = operator_core::ClaimSize {
            bytes: Some(100_000_000),
            keys: None,
            measured_at: Some("2026-08-31T10:00:00+00:00".into()),
        };
        assert!(!size_write_is_worth_it(
            Some(&prev),
            100_000_100,
            "2026-08-31T10:05:00+00:00"
        ));
    }

    #[test]
    fn a_material_move_writes() {
        let prev = operator_core::ClaimSize {
            bytes: Some(100_000_000),
            keys: None,
            measured_at: Some("2026-08-31T10:00:00+00:00".into()),
        };
        // > 1 MiB
        assert!(size_write_is_worth_it(
            Some(&prev),
            110_000_000,
            "2026-08-31T10:05:00+00:00"
        ));
    }

    #[test]
    fn a_small_database_moving_by_a_percent_writes() {
        // The absolute 1 MiB clause alone would never fire for a small
        // database, so a 10 MB DB doubling would look static forever.
        let prev = operator_core::ClaimSize {
            bytes: Some(10_000_000),
            keys: None,
            measured_at: Some("2026-08-31T10:00:00+00:00".into()),
        };
        assert!(size_write_is_worth_it(
            Some(&prev),
            10_200_000,
            "2026-08-31T10:05:00+00:00"
        ));
    }

    #[test]
    fn an_hour_old_sample_refreshes_even_when_the_size_is_static() {
        // Otherwise a database that genuinely stops changing shows a
        // measuredAt that keeps ageing, and reads as abandoned rather than
        // steady.
        let prev = operator_core::ClaimSize {
            bytes: Some(100_000_000),
            keys: None,
            measured_at: Some("2026-08-31T09:00:00+00:00".into()),
        };
        assert!(size_write_is_worth_it(
            Some(&prev),
            100_000_000,
            "2026-08-31T11:00:00+00:00"
        ));
    }

    /// A previous key-count figure, as the ACL loop reads it off the claim.
    fn prev_keys(keys: i64, measured_at: &str) -> operator_core::ClaimSize {
        operator_core::ClaimSize {
            bytes: None,
            keys: Some(keys),
            measured_at: Some(measured_at.into()),
        }
    }

    #[test]
    fn a_tenants_first_key_writes_immediately() {
        // The clause this exists for. An empty logical DB is a perfectly
        // normal steady state for redis, so `prev == 0` is common — and with
        // only the proportional and absolute clauses, a tenant's first
        // writes would show up when the staleness timer fired an hour later.
        // Postgres never hits this, because an empty database still occupies
        // megabytes; that is why the old rule survived without it.
        let prev = prev_keys(0, "2026-08-31T10:00:00+00:00");
        assert!(keys_write_is_worth_it(
            Some(&prev),
            1,
            "2026-08-31T10:05:00+00:00"
        ));
    }

    #[test]
    fn a_flushed_keyspace_writes_immediately() {
        // The same crossing in the other direction: a tenant who cleared
        // their cache should not keep reading as full for an hour.
        let prev = prev_keys(5_000, "2026-08-31T10:00:00+00:00");
        assert!(keys_write_is_worth_it(
            Some(&prev),
            0,
            "2026-08-31T10:05:00+00:00"
        ));
    }

    #[test]
    fn a_steady_empty_keyspace_still_refreshes_when_stale() {
        // Zero-to-zero is not a move, so it must fall through to the
        // staleness clause rather than being answered by the crossing check.
        // Otherwise an idle claim's measuredAt ages forever and the tenant
        // cannot tell "empty" from "we stopped looking".
        let prev = prev_keys(0, "2026-08-31T09:00:00+00:00");
        assert!(!keys_write_is_worth_it(
            Some(&prev),
            0,
            "2026-08-31T09:05:00+00:00"
        ));
        assert!(keys_write_is_worth_it(
            Some(&prev),
            0,
            "2026-08-31T11:00:00+00:00"
        ));
    }

    #[test]
    fn ordinary_churn_on_a_busy_keyspace_does_not_write() {
        // 20 keys on a 100k keyspace is neither 100 keys nor 1%.
        let prev = prev_keys(100_000, "2026-08-31T10:00:00+00:00");
        assert!(!keys_write_is_worth_it(
            Some(&prev),
            100_020,
            "2026-08-31T10:05:00+00:00"
        ));
        assert!(keys_write_is_worth_it(
            Some(&prev),
            101_500,
            "2026-08-31T10:05:00+00:00"
        ));
    }

    #[test]
    fn a_first_key_sample_always_writes() {
        assert!(keys_write_is_worth_it(None, 0, "2026-08-31T10:00:00Z"));
        // A claim that has only ever carried a byte figure has no key
        // figure to compare against, so the first key sample is new.
        let bytes_only = operator_core::ClaimSize {
            bytes: Some(1000),
            keys: None,
            measured_at: Some("2026-08-31T10:00:00+00:00".into()),
        };
        assert!(keys_write_is_worth_it(
            Some(&bytes_only),
            42,
            "2026-08-31T10:00:30+00:00"
        ));
    }

    #[test]
    fn the_two_figures_do_not_share_a_threshold() {
        // A 200-key move is material; 200 bytes is not. If both ever read
        // the same constant, one of the two would be wrong by orders of
        // magnitude, and it would look correct in whichever test came first.
        let keys = prev_keys(100_000, "2026-08-31T10:00:00+00:00");
        assert!(keys_write_is_worth_it(
            Some(&keys),
            100_200,
            "2026-08-31T10:05:00+00:00"
        ));
        let bytes = operator_core::ClaimSize {
            bytes: Some(100_000_000),
            keys: None,
            measured_at: Some("2026-08-31T10:00:00+00:00".into()),
        };
        assert!(!size_write_is_worth_it(
            Some(&bytes),
            100_000_200,
            "2026-08-31T10:05:00+00:00"
        ));
    }

    #[test]
    fn should_provision_true_when_scheduled_provider_set_not_ready() {
        let status = json!({
            "provider": "pg-integrated",
            "conditions": [{ "type": "Scheduled", "status": "True" }],
        });
        assert!(should_provision(&status));
    }

    #[test]
    fn should_provision_false_when_not_scheduled() {
        let status = json!({
            "provider": "pg-integrated",
            "conditions": [{ "type": "Scheduled", "status": "False" }],
        });
        assert!(!should_provision(&status));
    }

    #[test]
    fn should_provision_false_when_no_scheduled_condition() {
        let status = json!({ "provider": "pg-integrated", "conditions": [] });
        assert!(!should_provision(&status));
    }

    #[test]
    fn should_provision_false_when_provider_empty_or_absent() {
        let absent = json!({ "conditions": [{ "type": "Scheduled", "status": "True" }] });
        assert!(!should_provision(&absent));
        let empty = json!({
            "provider": "",
            "conditions": [{ "type": "Scheduled", "status": "True" }],
        });
        assert!(!should_provision(&empty));
    }

    #[test]
    fn should_provision_false_when_already_ready() {
        let status = json!({
            "provider": "pg-integrated",
            "ready": true,
            "conditions": [{ "type": "Scheduled", "status": "True" }],
        });
        assert!(!should_provision(&status));
    }

    // --- Backend dispatch ---

    #[test]
    fn backend_maps_cloudnative_pg() {
        assert_eq!(
            Backend::from_spec_backend("cloudnative-pg"),
            Some(Backend::Cloudnativepg)
        );
    }

    #[test]
    fn backend_maps_dragonfly() {
        assert_eq!(
            Backend::from_spec_backend("dragonfly"),
            Some(Backend::Dragonfly)
        );
    }

    #[test]
    fn backend_maps_disk() {
        assert_eq!(Backend::from_spec_backend("disk"), Some(Backend::Disk));
    }

    #[test]
    fn backend_maps_shared_disk() {
        assert_eq!(
            Backend::from_spec_backend("shared-disk"),
            Some(Backend::SharedDisk)
        );
    }

    #[test]
    fn shared_volume_name_from_claim_label() {
        let claim = json!({"metadata":{"labels":{"apprafter.io/shared-volume":"shared"}}});
        assert_eq!(shared_volume_ref_of(&claim), Some("shared".to_string()));
    }

    #[test]
    fn shared_volume_name_absent_when_no_label() {
        let claim = json!({"metadata":{"labels":{"app":"web"}}});
        assert_eq!(shared_volume_ref_of(&claim), None);
        assert_eq!(shared_volume_ref_of(&json!({"metadata":{}})), None);
    }

    #[test]
    fn backend_unknown_is_none() {
        assert_eq!(Backend::from_spec_backend("redis"), None); // type, not backend
        assert_eq!(Backend::from_spec_backend(""), None);
    }

    // --- ready_condition() (reuses condition() shape) ---

    #[test]
    fn ready_condition_reuses_timestamp_when_status_unchanged() {
        let ts = "2026-01-01T00:00:00+00:00";
        let prev = vec![prev_cond(COND_READY, "True", ts)];
        let c = ready_condition("True", "Provisioned", "ok", &prev);
        assert_eq!(c.last_transition_time, ts);
        assert_eq!(c.type_, COND_READY);
    }

    #[test]
    fn ready_condition_bumps_timestamp_when_status_changes() {
        let ts = "2026-01-01T00:00:00+00:00";
        let prev = vec![prev_cond(COND_READY, "False", ts)];
        let c = ready_condition("True", "Provisioned", "ok", &prev);
        assert_ne!(c.last_transition_time, ts);
    }

    // --- connection_secret_object() ---

    #[test]
    fn connection_secret_carries_decomposed_keys_and_owner_ref_cascade() {
        let s = connection_secret_object(
            "demo-web-pg-conn",
            "demo",
            "r",
            "p",
            "platform-postgres-rw.cnpg-system.svc",
            5432,
            "db",
            "uid-123",
            "demo-web-pg",
        );
        assert_eq!(s["apiVersion"], "v1");
        assert_eq!(s["kind"], "Secret");
        assert_eq!(s["metadata"]["name"], "demo-web-pg-conn");
        assert_eq!(s["metadata"]["namespace"], "demo");
        assert_eq!(s["type"], "Opaque");
        assert_eq!(
            s["stringData"]["url"],
            "postgresql://r:p@platform-postgres-rw.cnpg-system.svc:5432/db"
        );
        assert_eq!(s["stringData"]["user"], "r");
        assert_eq!(s["stringData"]["pass"], "p");
        assert_eq!(
            s["stringData"]["host"],
            "platform-postgres-rw.cnpg-system.svc"
        );
        assert_eq!(s["stringData"]["port"], "5432");
        assert_eq!(s["stringData"]["db"], "db");
        assert!(
            s["stringData"].get("DATABASE_URL").is_none(),
            "legacy key DATABASE_URL must be absent"
        );
        // ownerReference → ResourceClaim cascade.
        let owner = &s["metadata"]["ownerReferences"][0];
        assert_eq!(owner["apiVersion"], "apprafter.io/v1alpha1");
        assert_eq!(owner["kind"], "ResourceClaim");
        assert_eq!(owner["name"], "demo-web-pg");
        assert_eq!(owner["uid"], "uid-123");
        assert_eq!(owner["controller"], true);
        assert_eq!(owner["blockOwnerDeletion"], true);
    }

    #[test]
    fn pg_connection_secret_has_decomposed_keys() {
        let s = connection_secret_object(
            "demo-web-pg-conn",
            "demo",
            "role1",
            "secretpw",
            "platform-postgres-rw.cnpg-system.svc",
            5432,
            "db1",
            "uid-abc",
            "demo-web-pg",
        );
        let sd = &s["stringData"];
        assert_eq!(
            sd["url"],
            "postgresql://role1:secretpw@platform-postgres-rw.cnpg-system.svc:5432/db1"
        );
        assert_eq!(sd["user"], "role1");
        assert_eq!(sd["pass"], "secretpw");
        assert_eq!(sd["host"], "platform-postgres-rw.cnpg-system.svc");
        assert_eq!(sd["port"], "5432");
        assert_eq!(sd["db"], "db1");
        assert!(sd.get("DATABASE_URL").is_none(), "legacy key dropped");
    }

    #[test]
    fn connection_secret_name_is_deterministic() {
        assert_eq!(connection_secret_name("demo-web-pg"), "demo-web-pg-conn");
    }

    // --- retained_claim_object() (2.4f finalizer snapshot) ---

    #[test]
    fn retained_claim_object_is_a_flat_apprafter_snapshot_in_apprafter_system() {
        let snapshot_name = cnpg::k8s_name("demo", "demo-web-pg");
        let rc = retained_claim_object(
            &snapshot_name,
            "demo-web-pg",
            "demo",
            "pg-integrated",
            "cloudnative-pg",
            "platform-postgres",
            "cnpg-system",
            "claim_demo_demo_web_pg",
            "claim_demo_demo_web_pg",
            &snapshot_name,
            &format!("{snapshot_name}-pw"),
            "2026-06-10T00:00:00+00:00",
            Some("claim-uid-1"),
            Some("app-uid-1"),
        );
        assert_eq!(rc["apiVersion"], "apprafter.io/v1alpha1");
        assert_eq!(rc["kind"], "RetainedClaim");
        assert_eq!(rc["spec"]["claimUid"], "claim-uid-1");
        assert_eq!(rc["spec"]["ownerAppUid"], "app-uid-1");
        // Deterministic name = k8s_name(claim_ns, claim_name); always in
        // apprafter-system, never the claim's own namespace.
        assert_eq!(rc["metadata"]["name"], snapshot_name);
        assert_eq!(rc["metadata"]["namespace"], "apprafter-system");
        // Lineage preserved in spec.claimRef.
        assert_eq!(rc["spec"]["claimRef"]["name"], "demo-web-pg");
        assert_eq!(rc["spec"]["claimRef"]["namespace"], "demo");
        // Every flat spec field carries through.
        assert_eq!(rc["spec"]["provider"], "pg-integrated");
        assert_eq!(rc["spec"]["backend"], "cloudnative-pg");
        assert_eq!(rc["spec"]["cnpgCluster"], "platform-postgres");
        assert_eq!(rc["spec"]["cnpgNamespace"], "cnpg-system");
        assert_eq!(rc["spec"]["role"], "claim_demo_demo_web_pg");
        assert_eq!(rc["spec"]["database"], "claim_demo_demo_web_pg");
        assert_eq!(rc["spec"]["databaseObjectName"], snapshot_name);
        assert_eq!(
            rc["spec"]["passwordSecretName"],
            format!("{snapshot_name}-pw")
        );
        assert_eq!(rc["spec"]["retainUntil"], "2026-06-10T00:00:00+00:00");
    }

    #[test]
    fn reprovision_cancels_the_matching_retained_claim_by_deterministic_name() {
        // 2.4f Fix A: on (re)provision the tail deletes the RetainedClaim
        // named `cnpg::k8s_name(ns, name)` — the SAME deterministic name
        // the finalizer snapshots under (`object_name` in the provision
        // body) and the same name encoded in the snapshot's metadata.name.
        // If these ever diverged, the cancel would 404 forever and the
        // recovery time-bomb would survive. Pin the equality.
        let ns = "demo";
        let name = "demo-web-pg";
        let object_name = cnpg::k8s_name(ns, name);
        // The cancel target (object_name) == the snapshot's metadata.name.
        let snapshot = retained_claim_object(
            &object_name,
            name,
            ns,
            "p",
            "b",
            "c",
            "n",
            "r",
            "d",
            &object_name,
            "pw",
            "2026-06-10T00:00:00+00:00",
            Some("claim-uid-1"),
            Some("app-uid-1"),
        );
        assert_eq!(snapshot["metadata"]["name"], object_name);
        assert_eq!(object_name, "claim-demo-demo-web-pg");
    }

    // --- status_apply_body() (2.6 Fix #1: terminal apply owns all 4 fields) ---

    #[test]
    fn terminal_status_body_keeps_instance_and_dbnum_alongside_ready() {
        // 2.6 Fix #1: provision_dragonfly writes status in TWO SSA applies
        // under the SAME field manager. SSA REPLACES a manager's field set on
        // each apply, so the TERMINAL apply must re-send instance + dbnum or
        // it PRUNES the allocation patch_allocation wrote (isolation breach +
        // ACL re-pin failure + leaked ACL user). Assert all four provisioner-
        // owned status fields ride the terminal body together.
        let cond = ready_condition("True", "Provisioned", "ok", &[]);
        let body = status_apply_body(
            "web-redis",
            cond,
            ClaimStatusFields {
                conn_secret_name: Some("web-redis-conn"),
                allocation: Some(("platform-redis-ephemeral-000", 7)),
                ..Default::default()
            },
        );
        assert_eq!(body["status"]["ready"], true);
        assert_eq!(body["status"]["connectionSecretRef"], "web-redis-conn");
        assert_eq!(body["status"]["instance"], "platform-redis-ephemeral-000");
        assert_eq!(body["status"]["dbnum"], 7);
        assert!(body["status"]["conditions"].is_array());
        assert_eq!(body["metadata"]["name"], "web-redis");
    }

    #[test]
    fn terminal_status_body_omits_allocation_when_none() {
        // The CNPG path threads None (it has no instance/dbnum) — the body
        // then carries only ready / connectionSecretRef / conditions, exactly
        // as before, so the pg path is unaffected.
        let cond = ready_condition("True", "Provisioned", "ok", &[]);
        let body = status_apply_body(
            "demo-web-pg",
            cond,
            ClaimStatusFields {
                conn_secret_name: Some("demo-web-pg-conn"),
                ..Default::default()
            },
        );
        assert_eq!(body["status"]["ready"], true);
        assert_eq!(body["status"]["connectionSecretRef"], "demo-web-pg-conn");
        assert!(body["status"].get("instance").is_none());
        assert!(body["status"].get("dbnum").is_none());
        assert!(body["status"].get("volumeClaimRef").is_none());
    }

    // --- status_apply_body() for the disk backend (2.6b) ---

    #[test]
    fn terminal_status_body_carries_volume_claim_ref_for_disk() {
        // The disk path has NO connection Secret — it publishes a
        // `volumeClaimRef` instead (the renderer reads the PVC name there).
        // The terminal body must carry `ready` + `volumeClaimRef` and omit
        // `connectionSecretRef` (no Secret) and the dragonfly allocation.
        let cond = ready_condition("True", "Provisioned", "ok", &[]);
        let body = status_apply_body(
            "claim-demo-app-disk-data",
            cond,
            ClaimStatusFields {
                volume_claim_ref: Some("claim-demo-app-disk-data"),
                ..Default::default()
            },
        );
        assert_eq!(body["status"]["ready"], true);
        assert_eq!(body["status"]["volumeClaimRef"], "claim-demo-app-disk-data");
        assert!(
            body["status"].get("connectionSecretRef").is_none(),
            "disk has no connection Secret"
        );
        assert!(body["status"].get("instance").is_none());
        assert!(body["status"].get("dbnum").is_none());
        assert!(body["status"]["conditions"].is_array());
        assert_eq!(body["metadata"]["name"], "claim-demo-app-disk-data");
    }

    #[test]
    fn terminal_status_body_derives_ready_false_from_not_ready_condition() {
        // Walk-found regression: a `shared-disk` reference-claim to a MISSING
        // SharedVolume writes status via patch_status with a `Ready=False /
        // AwaitingSharedVolume` condition. status_apply_body previously
        // hard-coded `ready:true`, so the claim came up `ready:true` (and
        // should_provision then skipped it forever). `ready` is now DERIVED
        // from the condition: a non-`True` Ready condition → `ready:false`.
        let cond = ready_condition(
            "False",
            REASON_AWAITING_SHARED_VOLUME,
            "SharedVolume does-not-exist not ready",
            &[],
        );
        let body = status_apply_body("web-shared-disk", cond, ClaimStatusFields::default());
        assert_eq!(
            body["status"]["ready"], false,
            "a Ready=False condition must yield ready:false"
        );
        // The durable Ready=False condition rides along (no longer pruned by a
        // bogus ready:true that masked it).
        assert_eq!(body["status"]["conditions"][0]["type"], "Ready");
        assert_eq!(body["status"]["conditions"][0]["status"], "False");
        assert_eq!(
            body["status"]["conditions"][0]["reason"],
            REASON_AWAITING_SHARED_VOLUME
        );
    }

    // --- redis_connection_secret_object() (2.6-4 → 2.12 decomposed keys) ---

    #[test]
    fn redis_connection_secret_carries_decomposed_keys_and_owner_ref_cascade() {
        let s = redis_connection_secret_object(
            "web-redis-conn",
            "demo",
            "claim_demo_web_redis",
            "p",
            "platform-redis-ephemeral-000.dragonfly-system.svc",
            6379,
            7,
            "claim_demo_web_redis:",
            "uid-123",
            "web-redis",
        );
        assert_eq!(s["apiVersion"], "v1");
        assert_eq!(s["kind"], "Secret");
        assert_eq!(s["metadata"]["name"], "web-redis-conn");
        assert_eq!(s["metadata"]["namespace"], "demo");
        assert_eq!(s["type"], "Opaque");
        // All decomposed keys land in the connection Secret.
        assert_eq!(
            s["stringData"]["url"],
            "redis://claim_demo_web_redis:p@platform-redis-ephemeral-000.dragonfly-system.svc:6379/7"
        );
        assert_eq!(
            s["stringData"]["host"],
            "platform-redis-ephemeral-000.dragonfly-system.svc"
        );
        assert_eq!(s["stringData"]["port"], "6379");
        assert_eq!(s["stringData"]["user"], "claim_demo_web_redis");
        assert_eq!(s["stringData"]["pass"], "p");
        assert_eq!(s["stringData"]["db"], "7");
        assert_eq!(s["stringData"]["channelPrefix"], "claim_demo_web_redis:");
        assert!(
            s["stringData"].get("REDIS_URL").is_none(),
            "legacy key REDIS_URL must be absent"
        );
        assert!(
            s["stringData"].get("REDIS_CHANNEL_PREFIX").is_none(),
            "legacy key REDIS_CHANNEL_PREFIX must be absent"
        );
        // ownerReference → ResourceClaim cascade (same as the pg path).
        let owner = &s["metadata"]["ownerReferences"][0];
        assert_eq!(owner["apiVersion"], "apprafter.io/v1alpha1");
        assert_eq!(owner["kind"], "ResourceClaim");
        assert_eq!(owner["name"], "web-redis");
        assert_eq!(owner["uid"], "uid-123");
        assert_eq!(owner["controller"], true);
        assert_eq!(owner["blockOwnerDeletion"], true);
    }

    #[test]
    fn redis_connection_secret_has_decomposed_keys() {
        let s = redis_connection_secret_object(
            "web-redis-conn",
            "demo",
            "claim_demo_web_redis",
            "secretpw",
            "platform-redis-ephemeral-000.dragonfly-system.svc",
            6379,
            7,
            "claim_demo_web_redis:",
            "uid-abc",
            "web-redis",
        );
        let sd = &s["stringData"];
        assert_eq!(
            sd["url"],
            "redis://claim_demo_web_redis:secretpw@platform-redis-ephemeral-000.dragonfly-system.svc:6379/7"
        );
        assert_eq!(
            sd["host"],
            "platform-redis-ephemeral-000.dragonfly-system.svc"
        );
        assert_eq!(sd["port"], "6379");
        assert_eq!(sd["user"], "claim_demo_web_redis");
        assert_eq!(sd["pass"], "secretpw");
        assert_eq!(sd["db"], "7");
        assert_eq!(sd["channelPrefix"], "claim_demo_web_redis:");
        assert!(sd.get("REDIS_URL").is_none(), "legacy key dropped");
        assert!(
            sd.get("REDIS_CHANNEL_PREFIX").is_none(),
            "legacy key dropped"
        );
    }

    // --- retained_claim_dragonfly_object() (2.6-4 finalizer snapshot) ---

    #[test]
    fn retained_claim_dragonfly_object_carries_allocation_and_no_cnpg_fields() {
        let snapshot_name = cnpg::k8s_name("demo", "web-redis");
        let rc = retained_claim_dragonfly_object(
            &snapshot_name,
            "web-redis",
            "demo",
            "redis-integrated",
            "platform-redis-ephemeral-000",
            7,
            "claim_demo_web-redis_redis",
            "web-redis-conn",
            "demo",
            "2026-06-12T00:00:00+00:00",
            Some("claim-uid-df"),
            Some("app-uid-df"),
        );
        assert_eq!(rc["apiVersion"], "apprafter.io/v1alpha1");
        assert_eq!(rc["kind"], "RetainedClaim");
        assert_eq!(rc["metadata"]["name"], snapshot_name);
        assert_eq!(rc["metadata"]["namespace"], "apprafter-system");
        assert_eq!(rc["spec"]["claimRef"]["name"], "web-redis");
        assert_eq!(rc["spec"]["claimRef"]["namespace"], "demo");
        assert_eq!(rc["spec"]["provider"], "redis-integrated");
        assert_eq!(rc["spec"]["backend"], "dragonfly");
        assert_eq!(rc["spec"]["instance"], "platform-redis-ephemeral-000");
        assert_eq!(rc["spec"]["dbnum"], 7);
        assert_eq!(rc["spec"]["aclUser"], "claim_demo_web-redis_redis");
        assert_eq!(rc["spec"]["connectionSecretRef"], "web-redis-conn");
        assert_eq!(rc["spec"]["connectionSecretNamespace"], "demo");
        assert_eq!(rc["spec"]["retainUntil"], "2026-06-12T00:00:00+00:00");
        // No CNPG fields leak onto a dragonfly snapshot.
        assert!(rc["spec"].get("cnpgCluster").is_none());
        assert!(rc["spec"].get("role").is_none());
        assert!(rc["spec"].get("databaseObjectName").is_none());
    }

    // --- retained_claim_disk_object() (2.6b-5 finalizer snapshot) ---

    #[test]
    fn retained_claim_disk_object_carries_volume_claim_and_no_cnpg_or_dragonfly_fields() {
        // 2.6b-5: a deleted disk claim snapshots `volumeClaimRef` +
        // `volumeClaimNamespace` (the unowned RWO PVC the GC deletes after
        // grace) and NONE of the CNPG (role/db/cluster) or dragonfly
        // (instance/dbnum/aclUser) fields. Same deterministic snapshot_name /
        // apprafter-system placement / claimRef lineage as the other backends.
        let snapshot_name = cnpg::k8s_name("demo", "web-disk-data");
        let rc = retained_claim_disk_object(
            &snapshot_name,
            "web-disk-data",
            "demo",
            "disk-local",
            &snapshot_name,
            "demo",
            "2026-06-13T00:00:00+00:00",
            Some("claim-uid-disk"),
            Some("app-uid-disk"),
        );
        assert_eq!(rc["apiVersion"], "apprafter.io/v1alpha1");
        assert_eq!(rc["kind"], "RetainedClaim");
        assert_eq!(rc["metadata"]["name"], snapshot_name);
        assert_eq!(rc["metadata"]["namespace"], "apprafter-system");
        // Lineage preserved in spec.claimRef.
        assert_eq!(rc["spec"]["claimRef"]["name"], "web-disk-data");
        assert_eq!(rc["spec"]["claimRef"]["namespace"], "demo");
        assert_eq!(rc["spec"]["provider"], "disk-local");
        assert_eq!(rc["spec"]["backend"], "disk");
        // The disk allocation: the PVC name + its namespace.
        assert_eq!(rc["spec"]["volumeClaimRef"], snapshot_name);
        assert_eq!(rc["spec"]["volumeClaimNamespace"], "demo");
        assert_eq!(rc["spec"]["retainUntil"], "2026-06-13T00:00:00+00:00");
        // No CNPG fields leak onto a disk snapshot.
        assert!(rc["spec"].get("cnpgCluster").is_none());
        assert!(rc["spec"].get("role").is_none());
        assert!(rc["spec"].get("database").is_none());
        assert!(rc["spec"].get("databaseObjectName").is_none());
        assert!(rc["spec"].get("passwordSecretName").is_none());
        // No dragonfly fields leak onto a disk snapshot.
        assert!(rc["spec"].get("instance").is_none());
        assert!(rc["spec"].get("dbnum").is_none());
        assert!(rc["spec"].get("aclUser").is_none());
        assert!(rc["spec"].get("connectionSecretRef").is_none());
    }

    #[test]
    fn retained_claim_object_name_encodes_origin_and_is_dns1123() {
        // The snapshot name must be the DNS-1123-safe k8s_name (NOT the
        // underscore pg_identifier — the apiserver rejects `_` in a
        // metadata.name).
        let snapshot_name = cnpg::k8s_name("my.ns", "my/claim");
        let rc = retained_claim_object(
            &snapshot_name,
            "my/claim",
            "my.ns",
            "p",
            "b",
            "c",
            "n",
            "r",
            "d",
            &snapshot_name,
            "pw",
            "2026-06-10T00:00:00+00:00",
            None,
            None,
        );
        let name = rc["metadata"]["name"].as_str().unwrap();
        assert!(
            !name.contains('_'),
            "snapshot name must be DNS-1123: {name}"
        );
        assert!(name.starts_with("claim-"));
    }

    // --- next_nats_bootstrap_step (2.5d Task 6, ADR 0061 §1 ("Deployment")) ---------
    //
    // Pins the ORDER, not just the end state (the coordinator's explicit
    // ask): every test below holds every LATER precondition true while one
    // EARLIER one is false, and asserts the function still names the
    // EARLIER step — proving it cannot be satisfied by short-circuiting on
    // a downstream flag. `provision_nats` calls this at each of its own
    // gates instead of re-deriving the same if/else chain inline, so the
    // production control flow is literally driven by the function these
    // tests pin (not a hand-written parallel description of it that could
    // drift).

    #[test]
    fn nothing_done_yet_writes_the_accounts_secret_first() {
        assert_eq!(
            next_nats_bootstrap_step(false, false, false, false, false),
            NatsBootstrapStep::WriteAccountsSecret
        );
    }

    #[test]
    fn accounts_secret_missing_wins_even_if_every_later_step_is_already_true() {
        // The order-pinning case: component enabled, StatefulSet ready,
        // AND the user already verified — none of that may cause the
        // function to skip past a missing accounts Secret. A naive
        // implementation checking each flag independently (rather than an
        // ordered if/else chain) would pass every OTHER test here and
        // still fail this one.
        assert_eq!(
            next_nats_bootstrap_step(false, true, true, true, true),
            NatsBootstrapStep::WriteAccountsSecret
        );
    }

    #[test]
    fn accounts_secret_written_moves_to_enable_component() {
        assert_eq!(
            next_nats_bootstrap_step(true, false, false, false, false),
            NatsBootstrapStep::EnableComponent
        );
    }

    #[test]
    fn component_not_yet_enabled_wins_even_if_ready_and_verified_are_true() {
        assert_eq!(
            next_nats_bootstrap_step(true, false, true, true, true),
            NatsBootstrapStep::EnableComponent
        );
    }

    #[test]
    fn component_enabled_moves_to_await_statefulset_ready() {
        assert_eq!(
            next_nats_bootstrap_step(true, true, false, false, false),
            NatsBootstrapStep::AwaitStatefulSetReady
        );
    }

    #[test]
    fn statefulset_not_ready_wins_even_if_verified_is_true() {
        // Can only happen for a claim reattaching after the file/component
        // were reset out from under it — still must not skip the readiness
        // wait.
        assert_eq!(
            next_nats_bootstrap_step(true, true, false, true, true),
            NatsBootstrapStep::AwaitStatefulSetReady
        );
    }

    #[test]
    fn statefulset_ready_moves_to_verify_user_ready() {
        assert_eq!(
            next_nats_bootstrap_step(true, true, true, false, true),
            NatsBootstrapStep::VerifyUserReady
        );
    }

    #[test]
    fn verify_not_done_wins_even_if_the_declared_objects_are_ready() {
        // Order-pinning for the LAST step, the same shape as every test
        // above: NACK reporting the declared objects live must not let
        // the function skip past a user that cannot authenticate.
        assert_eq!(
            next_nats_bootstrap_step(true, true, true, false, true),
            NatsBootstrapStep::VerifyUserReady
        );
    }

    #[test]
    fn verified_but_undelivered_declarations_move_to_await_declared_objects_ready() {
        // 2.5e: this is the step that stops the status lie the 2.5e walk
        // recorded (`part3[1] PASS` — claim Ready=True — beside
        // `part3[2] FAIL` — its stream does not exist).
        assert_eq!(
            next_nats_bootstrap_step(true, true, true, true, false),
            NatsBootstrapStep::AwaitDeclaredObjectsReady
        );
    }

    #[test]
    fn every_precondition_true_is_done() {
        assert_eq!(
            next_nats_bootstrap_step(true, true, true, true, true),
            NatsBootstrapStep::Done
        );
    }

    // --- nats_verify_failure_condition (the 2.5 memory-budget
    // follow-up: which failure the claim is actually told about) -------

    #[test]
    fn a_connection_that_never_opened_still_blames_the_reload() {
        // The transient case, unchanged and deliberately so: this message
        // is right, and the first attempt after every fresh accounts-file
        // write lands here.
        let (reason, msg) = nats_verify_failure_condition(
            crate::nats_client::UserReadiness::Unverified,
            "claim_demo_feeder_jetstream",
            "ns_demo",
        );
        assert_eq!(reason, REASON_AWAITING_NATS_READY);
        assert!(msg.contains("may not have reloaded"), "{msg}");
        assert!(
            !msg.contains("memory"),
            "a transient wait must not be dressed up as a budget problem: {msg}"
        );
    }

    #[test]
    fn an_account_without_jetstream_names_the_memory_budget_not_the_reload() {
        // The defect this whole change is about: the account IS in the
        // file the server reloaded, its user authenticates, and its
        // JetStream is missing because the reload could not fit every
        // account's `max_mem`. Saying "the server may not have reloaded
        // the accounts file yet" names the one thing that demonstrably
        // worked, and points an operator away from the only remedy.
        let (reason, msg) = nats_verify_failure_condition(
            crate::nats_client::UserReadiness::NoAccountJetstream,
            "claim_demo_feeder_jetstream",
            "ns_demo",
        );
        assert_eq!(reason, REASON_NATS_MEMORY_BUDGET);
        assert!(
            msg.contains("ns_demo"),
            "the message must name the account: {msg}"
        );
        assert!(
            msg.contains(&NATS_MEMORY_BUDGET_BYTES_FALLBACK.to_string()),
            "the message must name the budget it is measured against: {msg}"
        );
        assert!(
            !msg.contains("may not have reloaded"),
            "this state is NOT a reload lag and must never say it is: {msg}"
        );
        assert!(
            msg.contains("waiting will not clear this"),
            "a permanent condition must say it is permanent: {msg}"
        );
    }

    // --- nats_budget_refusal_condition: which refused render the claim
    // is told about, and in whose words ------------------------------
    //
    // Both axes go through `accounts_render_refusal` first, so these
    // cover the classification as well as the wording: an arm pointed at
    // the wrong variant fails here exactly as a wrong reason does.

    #[test]
    fn a_memory_budget_refusal_names_the_memory_budget_not_the_disk_one() {
        let err = accounts_render_refusal(
            nats_accounts::AccountsFileError::GlobalMemoryBudgetExceeded {
                total: 248_302_796,
                budget: NATS_MEMORY_BUDGET_BYTES_FALLBACK,
            },
        );
        let (reason, msg) = nats_budget_refusal_condition(&err)
            .expect("a memory-budget refusal must reach the claim, not only the log");
        assert_eq!(reason, REASON_NATS_MEMORY_BUDGET);
        assert!(
            msg.contains(&NATS_MEMORY_BUDGET_BYTES_FALLBACK.to_string()),
            "the message must name the budget it is measured against: {msg}"
        );
        assert!(
            !msg.contains("disk"),
            "the two budgets have different remedies, so neither may be described in \
             the other's terms: {msg}"
        );
        assert!(
            msg.contains("NOT written"),
            "the message must say the installed file survived, which is why every \
             other namespace keeps working: {msg}"
        );
    }

    #[test]
    fn a_file_budget_refusal_names_the_disk_budget_not_the_memory_one() {
        // The asymmetry this change closes. This refusal shipped first
        // and had no condition at all: it surfaced as a `Provisioning`
        // error in the log while the claim sat on a stale reason. Once
        // the memory axis started announcing itself, that silence stopped
        // being merely incomplete and became a wrong diagnosis by
        // omission — the one over-budget cluster that says nothing.
        let err = accounts_render_refusal(nats_accounts::AccountsFileError::GlobalBudgetExceeded {
            total: 6_442_450_944,
            budget: NATS_GLOBAL_BUDGET_BYTES_FALLBACK,
        });
        let (reason, msg) = nats_budget_refusal_condition(&err)
            .expect("a file-budget refusal must reach the claim, not only the log");
        assert_eq!(reason, REASON_NATS_STORAGE_BUDGET);
        assert_ne!(
            reason, REASON_NATS_MEMORY_BUDGET,
            "a disk overrun reported as a memory overrun sends an operator after \
             memory it has plenty of: {msg}"
        );
        assert!(
            msg.contains(&NATS_GLOBAL_BUDGET_BYTES_FALLBACK.to_string()),
            "the message must name the budget it is measured against: {msg}"
        );
        assert!(
            !msg.contains("memory"),
            "the two budgets have different remedies, so neither may be described in \
             the other's terms: {msg}"
        );
        assert!(
            msg.contains("size"),
            "unlike the memory axis, lowering a declared size genuinely frees this \
             budget — the message is the only place an operator learns that: {msg}"
        );
        assert!(
            msg.contains("NOT written"),
            "the message must say the installed file survived, which is why every \
             other namespace keeps working: {msg}"
        );
    }

    #[test]
    fn a_render_refusal_no_operator_can_act_on_stays_out_of_the_claim() {
        // An empty password is a platform bug, not a budget an operator
        // provisioned too little of. Putting it on a tenant's claim would
        // be noise they cannot act on, so it propagates as an error and
        // stays in the controller's log — the behaviour every non-budget
        // variant had before either condition existed.
        let err = accounts_render_refusal(nats_accounts::AccountsFileError::EmptyPassword(
            "claim_demo_feeder_jetstream".into(),
        ));
        assert!(
            nats_budget_refusal_condition(&err).is_none(),
            "only the two global-budget refusals are conditions: {err}"
        );
        assert!(
            matches!(err, ReconcileError::Provisioning(_)),
            "everything else keeps propagating as a provisioning error: {err}"
        );
    }

    // --- the chart-drift gate over the two NATS budget constants ------

    /// Pull one `<key>: "<quantity>"` out of a CUE source, anchored under
    /// `block` so `size:`/`maxSize:` can't be picked up from some other
    /// component's stanza. Returns bytes via the same parser the
    /// provisioner uses on claim quantities.
    fn cue_quantity_bytes(src: &str, block: &str, key: &str) -> u64 {
        let (_, after) = src.split_once(block).unwrap_or_else(|| {
            panic!(
                "component_nats.cue has no `{block}` — the chart was reshaped, and this \
                 gate would otherwise compare against nothing"
            )
        });
        let line = after
            .lines()
            .find(|l| l.trim_start().starts_with(&format!("{key}:")))
            .unwrap_or_else(|| panic!("component_nats.cue: no `{key}:` line under `{block}`"));
        let raw = line
            .split_once(':')
            .map(|(_, v)| v.trim().trim_matches('"').to_string())
            .unwrap_or_default();
        let bytes = crate::nats::quantity_bytes(&raw).unwrap_or_else(|| {
            panic!("component_nats.cue: `{key}: {raw}` under `{block}` is not a quantity")
        });
        u64::try_from(bytes).unwrap_or_else(|_| {
            panic!("component_nats.cue: `{key}: {raw}` under `{block}` is negative")
        })
    }

    /// `NATS_GLOBAL_BUDGET_BYTES_FALLBACK` and
    /// `NATS_MEMORY_BUDGET_BYTES_FALLBACK` are Rust restatements of two
    /// numbers that live in `platform-stack/cue/component_nats.cue`. Both
    /// are now ENFORCED — the render is refused when a cluster's promises
    /// exceed them — which makes a stale copy strictly worse than no copy
    /// at all: the platform would confidently refuse work the server
    /// could have taken, or admit work it cannot, and every unit test
    /// here would still pass.
    ///
    /// `fs::read_to_string` reached via `CARGO_MANIFEST_DIR`, not
    /// `include_str!`: `platform-stack/` is outside the operator image's
    /// Docker build context (`context: operator`), and a `#[cfg(test)]`
    /// read never runs during that build — the same technique, for the
    /// same reason, as `admission-webhook`'s `declared_claim_fields()`
    /// reading `schemas/v1alpha1/application.cue`.
    ///
    /// Deliberately asserts the CHART value against the CONSTANT, with a
    /// message naming both files: the chart is the source of truth, so a
    /// deliberate chart change is told exactly which constant to follow
    /// it, and an accidental constant change is told it invented a
    /// ceiling nothing in the cluster honours.
    #[test]
    fn the_nats_budget_constants_match_component_nats_cue() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../platform-stack/cue/component_nats.cue");
        let src = std::fs::read_to_string(&path).unwrap_or_else(|e| {
            panic!(
                "{}: the chart's own NATS budgets could not be read, so this gate \
                 would have judged nothing: {e}",
                path.display()
            )
        });

        let chart_file = cue_quantity_bytes(&src, "fileStore: pvc: {", "size");
        let chart_memory = cue_quantity_bytes(&src, "memoryStore: {", "maxSize");

        // Non-vacuity: a parse that silently produced 0 would make both
        // comparisons below meaningless in the one direction that
        // matters (a constant of 0 refuses everything).
        assert!(
            chart_file > 0 && chart_memory > 0,
            "parsed 0 out of the chart"
        );

        assert_eq!(
            NATS_GLOBAL_BUDGET_BYTES_FALLBACK, chart_file,
            "platform-stack/cue/component_nats.cue's \
             config.jetstream.fileStore.pvc.size is {chart_file} bytes, but \
             NATS_GLOBAL_BUDGET_BYTES_FALLBACK in this file says \
             {NATS_GLOBAL_BUDGET_BYTES_FALLBACK}. The chart is the source of truth: \
             update the constant here to match it (and check whether the tier's \
             account ceilings still make sense against the new figure)."
        );
        assert_eq!(
            NATS_MEMORY_BUDGET_BYTES_FALLBACK, chart_memory,
            "platform-stack/cue/component_nats.cue's \
             config.jetstream.memoryStore.maxSize is {chart_memory} bytes, but \
             NATS_MEMORY_BUDGET_BYTES_FALLBACK in this file says \
             {NATS_MEMORY_BUDGET_BYTES_FALLBACK}. The chart is the source of truth: \
             update the constant here to match it. This one is ENFORCED — \
             render_accounts_file refuses an accounts file whose accounts jointly \
             reserve more than it — so a stale copy silently guards the wrong ceiling."
        );
    }

    // --- nack_object_ready / stream_creation_pending_message
    // (2.5e: the restored AwaitingStreamCreation gate) -----------------

    fn nack_obj(status: Value) -> DynamicObject {
        let mut o = DynamicObject::new("s", &jetstream_stream_ar());
        o.data = json!({ "status": status });
        o
    }

    #[test]
    fn a_nack_object_reporting_ready_true_is_ready() {
        assert!(nack_object_ready(&nack_obj(json!({
            "conditions": [{"type": "Ready", "status": "True", "reason": "Created"}]
        }))));
    }

    #[test]
    fn a_nack_object_with_no_status_yet_is_not_ready() {
        // The case that actually fires in production: the provisioner
        // has just SSA-applied the object and NACK has not observed it.
        // "Not observed yet" is "not ready", never "assume fine".
        let mut o = DynamicObject::new("s", &jetstream_stream_ar());
        o.data = json!({});
        assert!(!nack_object_ready(&o));
        assert!(!nack_object_ready(&nack_obj(json!({ "conditions": [] }))));
    }

    #[test]
    fn a_nack_object_reporting_ready_false_is_not_ready() {
        // The 2.5e walk's shape: the CR exists in etcd, the controller
        // has seen it, and it CANNOT create the stream. Mere existence of
        // the object must never satisfy the gate.
        assert!(!nack_object_ready(&nack_obj(json!({
            "conditions": [{"type": "Ready", "status": "False", "reason": "Errored"}]
        }))));
    }

    #[test]
    fn a_nack_object_whose_only_true_condition_is_not_ready_is_not_ready() {
        // Guards against a `.any(|c| c.status == "True")` implementation
        // that ignores the condition TYPE — it would pass every other
        // test in this group.
        assert!(!nack_object_ready(&nack_obj(json!({
            "conditions": [{"type": "Synced", "status": "True", "reason": "Whatever"}]
        }))));
    }

    #[test]
    fn a_not_ready_object_carries_nacks_own_reason_into_the_claim_status() {
        // The 2.5e walk's second-order finding: a declared stream that
        // NACK REFUSED (`insufficient storage resources available
        // (10047)` — the namespace account's max_file could not fit it)
        // presented in the claim's status identically to one that was
        // merely still being created. The cause lived in a Stream CR in
        // `nats-system`, a namespace the application's owner has no
        // reason to look in.
        let obj = nack_obj(json!({
            "conditions": [{
                "type": "Ready",
                "status": "False",
                "reason": "Errored",
                "message": "insufficient storage resources available (10047)"
            }]
        }));
        let detail = nack_object_detail(&obj).expect("a reason");
        assert!(detail.contains("Errored"), "{detail}");
        assert!(detail.contains("10047"), "{detail}");
        let msg = stream_creation_pending_message(&[pending_label(
            "Stream",
            "streamapp2_invoices",
            Some(detail),
        )]);
        assert!(msg.contains("streamapp2_invoices"), "{msg}");
        assert!(
            msg.contains("insufficient storage resources"),
            "the claim's own status must say WHY, not only WHICH: {msg}"
        );
    }

    #[test]
    fn a_freshly_applied_object_carries_no_reason_yet() {
        // The ordinary first pass — NACK has not observed the object, so
        // there is no explanation to give and the label must not invent
        // one (`Stream/x ()` or `Stream/x (NotReady: )` would both read
        // as a failure that has not happened).
        let mut o = DynamicObject::new("s", &jetstream_stream_ar());
        o.data = json!({});
        assert_eq!(nack_object_detail(&o), None);
        assert_eq!(
            pending_label("Stream", "x", None),
            "Stream/x",
            "no parenthetical when there is nothing to say"
        );
    }

    #[test]
    fn a_reason_without_a_message_still_names_the_reason() {
        let obj = nack_obj(json!({
            "conditions": [{ "type": "Ready", "status": "False", "reason": "Errored" }]
        }));
        assert_eq!(nack_object_detail(&obj).as_deref(), Some("Errored"));
    }

    #[test]
    fn the_pending_message_names_the_outstanding_objects_not_a_generic_not_ready() {
        let msg = stream_creation_pending_message(&[
            "Stream/streamapp_orders".to_string(),
            "Consumer/consumerapp_reader".to_string(),
        ]);
        assert!(msg.contains('2'), "must name the count: {msg}");
        assert!(msg.contains("Stream/streamapp_orders"), "{msg}");
        assert!(msg.contains("Consumer/consumerapp_reader"), "{msg}");
        assert!(
            msg.contains("nack"),
            "must name what the claim is waiting ON: {msg}"
        );
        assert_ne!(msg, "not ready");
    }

    // --- nats_override_patch (2.5d Task 6, bidirectional annotation
    // contract) -----------------------------------------------------
    //
    // "the provisioner and a human operator write the same override key.
    // Stamp on enable, clear in the same patch on disable, and never
    // disable while it is absent — an operator who turned NATS on by hand
    // keeps it." Only the enable direction has a caller in THIS task set
    // (provision_nats never turns the component back off — there is no
    // GC/reap task for it yet); the disable direction is implemented and
    // tested here as specified, flagged as callerless the same way
    // `component_nats.cue`'s own comments flag an unenforced gap rather
    // than silently shipping dead-looking code with no note.

    #[test]
    fn enable_stamps_the_annotation_when_currently_off() {
        let patch = nats_override_patch(true, false, false).expect("must patch");
        assert_eq!(patch["spec"]["overrides"]["nats"]["enabled"], true);
        assert_eq!(
            patch["metadata"]["annotations"][NATS_AUTO_ENABLED_ANNOTATION],
            "true"
        );
    }

    #[test]
    fn enable_is_a_noop_when_already_on_regardless_of_annotation() {
        assert!(
            nats_override_patch(true, true, true).is_none(),
            "already enabled, annotation present — nothing to do"
        );
        assert!(
            nats_override_patch(true, true, false).is_none(),
            "already enabled by a human (no annotation) — must not restamp or repatch"
        );
    }

    #[test]
    fn disable_clears_the_annotation_when_present() {
        let patch = nats_override_patch(false, true, true).expect("must patch");
        assert_eq!(patch["spec"]["overrides"]["nats"]["enabled"], false);
        assert_eq!(
            patch["metadata"]["annotations"][NATS_AUTO_ENABLED_ANNOTATION],
            serde_json::Value::Null,
            "must clear (JSON Merge Patch null), not merely omit, the annotation"
        );
    }

    #[test]
    fn disable_never_fires_while_the_annotation_is_absent() {
        // The load-bearing case: a human enabled NATS by hand (no
        // annotation), a jetstream claim was later deleted, and the
        // provisioner now wants nats "off" again — it must NEVER touch a
        // component it did not itself turn on.
        assert!(
            nats_override_patch(false, true, false).is_none(),
            "human-enabled component must survive a provisioner disable decision"
        );
    }

    // --- accounts_file_unchanged (2.5d Task 10 byte-stable property) ---
    //
    // The I/O half of `reconcile_accounts_secret` (the GET / create /
    // replace calls) is thin orchestration in the same sense
    // `provision_cloudnativepg`/`provision_dragonfly`/`provision_disk`
    // already are in this file — none of THOSE are unit-tested at the
    // orchestration level either, only via the gated real-cluster smoke
    // test + the manual walk (this file's own module doc says so). Pulling
    // the comparison itself out as a named, pure function is what makes
    // the one property Task 10 actually asked to be pinned — "an
    // unchanged derivation performs NO write at all" — genuinely
    // red-green testable without a cluster, rather than leaving the whole
    // property untestable on the "impractical without a cluster" excuse.

    #[test]
    fn identical_content_is_unchanged() {
        assert!(accounts_file_unchanged(
            Some("ns_demo: {}\n"),
            "ns_demo: {}\n"
        ));
    }

    #[test]
    fn different_content_is_changed() {
        assert!(!accounts_file_unchanged(
            Some("ns_demo: {}\n"),
            "ns_demo: { jetstream: {} }\n"
        ));
    }

    #[test]
    fn no_existing_secret_is_always_changed() {
        // A brand new namespace's FIRST render — nothing to compare
        // against, so there is no "unchanged" to claim.
        assert!(!accounts_file_unchanged(None, "ns_demo: {}\n"));
    }

    #[test]
    fn disable_is_a_noop_when_already_off() {
        assert!(nats_override_patch(false, false, true).is_none());
        assert!(nats_override_patch(false, false, false).is_none());
    }

    // --- 2.5f: the jetstream inventory deadband + apply body ----------

    fn js_signals(
        declared: &[&str],
        conditions: Vec<ResourceClaimCondition>,
        observed_at: &str,
    ) -> nats::JetStreamSignals {
        nats::JetStreamSignals {
            inventory: nats::StreamInventory {
                declared: declared.iter().map(|s| s.to_string()).collect(),
                dynamic: vec![],
                unattributed: vec![],
                observed_at: observed_at.to_string(),
            },
            captures: vec![],
            quota: nats::QuotaVerdict::default(),
            held_bytes: 0,
            conditions,
        }
    }

    fn js_cond(type_: &str, message: &str) -> ResourceClaimCondition {
        ResourceClaimCondition {
            type_: type_.to_string(),
            status: "True".to_string(),
            reason: Some("R".to_string()),
            message: Some(message.to_string()),
            last_transition_time: "2026-09-12T00:00:00+00:00".to_string(),
        }
    }

    fn js_previous(declared: &[&str], observed_at: &str) -> ClaimStreamInventory {
        ClaimStreamInventory {
            declared: declared.iter().map(|s| s.to_string()).collect(),
            dynamic: vec![],
            unattributed: vec![],
            observed_at: observed_at.to_string(),
        }
    }

    #[test]
    fn an_unchanged_inventory_is_not_written_again() {
        // The write loop this deadband exists for: every status write bumps
        // resourceVersion and wakes this controller, which observes again.
        // `observedAt` moving MUST NOT be a reason to write, or the
        // deadband defeats itself.
        let prev = js_previous(&["feeder_orders"], "2026-09-12T00:00:00+00:00");
        let next = js_signals(&["feeder_orders"], vec![], "2026-09-12T00:00:30+00:00");
        assert!(!jetstream_status_write_is_worth_it(
            Some(&prev),
            &[],
            &next,
            &next.inventory.observed_at
        ));
    }

    #[test]
    fn a_changed_inventory_is_written() {
        let prev = js_previous(&["feeder_orders"], "2026-09-12T00:00:00+00:00");
        let next = js_signals(
            &["feeder_orders", "feeder_audit"],
            vec![],
            "2026-09-12T00:00:30+00:00",
        );
        assert!(jetstream_status_write_is_worth_it(
            Some(&prev),
            &[],
            &next,
            &next.inventory.observed_at
        ));
    }

    #[test]
    fn a_newly_firing_or_newly_cleared_condition_is_written() {
        let prev = js_previous(&[], "2026-09-12T00:00:00+00:00");
        let now = "2026-09-12T00:00:30+00:00";

        // Newly firing.
        let firing = js_signals(&[], vec![js_cond("ForeignSubjectCapture", "squatter")], now);
        assert!(jetstream_status_write_is_worth_it(
            Some(&prev),
            &[],
            &firing,
            now
        ));

        // Newly cleared — the case a "write when something fires" deadband
        // would miss, leaving a resolved problem on the object forever.
        let cleared = js_signals(&[], vec![], now);
        assert!(jetstream_status_write_is_worth_it(
            Some(&prev),
            &[js_cond("ForeignSubjectCapture", "squatter")],
            &cleared,
            now
        ));

        // Same condition, DIFFERENT message (one more stream captured).
        let grown = js_signals(
            &[],
            vec![js_cond("ForeignSubjectCapture", "squatter, squatter2")],
            now,
        );
        assert!(jetstream_status_write_is_worth_it(
            Some(&prev),
            &[js_cond("ForeignSubjectCapture", "squatter")],
            &grown,
            now
        ));
    }

    #[test]
    fn the_provisioners_own_ready_condition_never_triggers_an_inventory_write() {
        // `Ready` belongs to a DIFFERENT field manager and moves on its own
        // schedule. Counting it here would make every provisioning-path
        // status write trigger an inventory write, which would wake the
        // controller, which would write again.
        let prev = js_previous(&[], "2026-09-12T00:00:00+00:00");
        let now = "2026-09-12T00:00:30+00:00";
        let next = js_signals(&[], vec![], now);
        assert!(!jetstream_status_write_is_worth_it(
            Some(&prev),
            &[ResourceClaimCondition {
                type_: COND_READY.to_string(),
                status: "True".to_string(),
                reason: Some("Provisioned".to_string()),
                message: Some("anything at all".to_string()),
                last_transition_time: now.to_string(),
            }],
            &next,
            now
        ));
    }

    #[test]
    fn a_stale_inventory_is_refreshed_even_when_nothing_changed() {
        let prev = js_previous(&["feeder_orders"], "2026-09-12T00:00:00+00:00");
        let next = js_signals(&["feeder_orders"], vec![], "2026-09-12T02:00:00+00:00");
        assert!(
            jetstream_status_write_is_worth_it(
                Some(&prev),
                &[],
                &next,
                &next.inventory.observed_at
            ),
            "a healthy, unchanging account must not end up showing an ancient observedAt"
        );
    }

    #[test]
    fn an_absent_or_unparseable_previous_inventory_is_always_written() {
        let now = "2026-09-12T00:00:30+00:00";
        let next = js_signals(&[], vec![], now);
        assert!(jetstream_status_write_is_worth_it(None, &[], &next, now));

        // observedAt is the field a reader uses to decide whether to
        // believe the rest, so an unreadable one is overwritten rather
        // than trusted.
        let broken = js_previous(&[], "not-a-timestamp");
        assert!(jetstream_status_write_is_worth_it(
            Some(&broken),
            &[],
            &next,
            now
        ));
    }

    #[test]
    fn the_inventory_body_carries_only_streams_and_conditions() {
        // SSA replaces a manager's whole field-set on every apply, so this
        // body must name NOTHING the jetstream manager is not meant to own
        // — `ready`, `connectionSecretRef`, `instance`, `dbnum`, `size`
        // all belong to other managers and would be pruned from a live
        // claim the moment this manager claimed them once.
        let signals = js_signals(
            &["feeder_orders"],
            vec![js_cond("ForeignSubjectCapture", "squatter")],
            "2026-09-12T00:00:00+00:00",
        );
        let body = jetstream_status_body("feeder-jetstream", &signals);
        assert_eq!(body["metadata"]["name"], "feeder-jetstream");
        let status = body["status"].as_object().expect("status object");
        let keys: std::collections::BTreeSet<&str> = status.keys().map(String::as_str).collect();
        assert_eq!(
            keys,
            ["conditions", "streams"].into_iter().collect(),
            "the jetstream manager owns exactly these two fields"
        );
        assert_eq!(
            body["status"]["streams"]["declared"],
            json!(["feeder_orders"])
        );
        assert_eq!(
            body["status"]["streams"]["observedAt"],
            "2026-09-12T00:00:00+00:00"
        );
        assert_eq!(
            body["status"]["conditions"][0]["type"],
            "ForeignSubjectCapture"
        );
        assert_eq!(body["status"]["conditions"][0]["status"], "True");
    }
}

/// WI-400: the bounds on the claim reconcile's decorative I/O, driven
/// through the scripted apiserver (`crate::route_apiserver`) on a paused clock.
#[cfg(test)]
mod deadline_tests {
    use super::*;
    use crate::route_apiserver::{apiserver, calls_to, route, Reply, Route};
    use operator_core::capacity::FETCH_TIMEOUT;
    use operator_core::Metrics;

    /// Longer than any bound under test, so a bound that stops cutting fails
    /// the test instead of hanging it.
    const OUTER_GUARD: Duration = Duration::from_secs(600);

    const PROVIDERS: &str = "/apis/apprafter.io/v1alpha1/serviceproviders";
    const NODES: &str = "/api/v1/nodes";
    const SUMMARY: &str = "/api/v1/nodes/n1/proxy/stats/summary";
    const DISK_STATUS: &str =
        "/apis/apprafter.io/v1alpha1/namespaces/apps/resourceclaims/web-disk/status";

    fn context(client: Client) -> Arc<Context> {
        Arc::new(Context::new(client, Arc::new(Metrics::new())))
    }

    fn ok(body: Value) -> Reply {
        Reply::Json(200, body)
    }

    fn not_found() -> Reply {
        Reply::Json(
            404,
            json!({
                "kind": "Status", "apiVersion": "v1", "status": "Failure",
                "reason": "NotFound", "code": 404, "message": "not found",
            }),
        )
    }

    /// One schedulable node, `n1`.
    fn node_list() -> Reply {
        ok(json!({
            "apiVersion": "v1", "kind": "NodeList", "metadata": {},
            "items": [{ "apiVersion": "v1", "kind": "Node", "metadata": { "name": "n1" } }],
        }))
    }

    fn provider_list(provider: Value) -> Reply {
        ok(json!({
            "apiVersion": "apprafter.io/v1alpha1", "kind": "ServiceProviderList",
            "metadata": {}, "items": [provider],
        }))
    }

    fn disk_provider() -> Value {
        json!({
            "apiVersion": "apprafter.io/v1alpha1", "kind": "ServiceProvider",
            "metadata": { "name": "disk-local", "namespace": "apprafter-system" },
            "spec": { "type": "disk", "backend": "disk" },
        })
    }

    /// The backing PVC (and RetainedClaim) name of claim `apps/web-disk`.
    fn disk_pvc() -> String {
        cnpg::k8s_name("apps", "web-disk")
    }

    fn scheduled() -> Value {
        json!({
            "type": "Scheduled", "status": "True",
            "lastTransitionTime": "2026-10-01T00:00:00Z",
        })
    }

    /// A disk claim the scheduler matched to `disk-local`, `status` merged in.
    fn disk_claim(status: Value) -> Arc<ResourceClaim> {
        let mut st = json!({ "provider": "disk-local", "conditions": [scheduled()] });
        if let (Some(base), Some(extra)) = (st.as_object_mut(), status.as_object()) {
            for (k, v) in extra {
                base.insert(k.clone(), v.clone());
            }
        }
        Arc::new(
            serde_json::from_value(json!({
                "apiVersion": "apprafter.io/v1alpha1", "kind": "ResourceClaim",
                "metadata": {
                    "name": "web-disk", "namespace": "apps", "uid": "u-1",
                    "finalizers": [PROVISIONER_FINALIZER],
                },
                "spec": { "type": "disk", "selector": {}, "size": "1Gi" },
                "status": st,
            }))
            .expect("claim fixture"),
        )
    }

    /// A READY disk claim that has never been measured.
    fn ready_disk_claim() -> Arc<ResourceClaim> {
        disk_claim(json!({ "ready": true, "volumeClaimRef": disk_pvc() }))
    }

    /// The bare object an apiserver hands back from a claim write.
    fn claim_object(name: &str, type_: &str) -> Value {
        json!({
            "apiVersion": "apprafter.io/v1alpha1", "kind": "ResourceClaim",
            "metadata": { "name": name, "namespace": "apps" },
            "spec": { "type": type_, "selector": {} },
        })
    }

    /// Every request a disk provision makes, the volume sample's Node LIST
    /// and kubelet Summary answered by `nodes` and `summary`.
    fn disk_provision(nodes: Reply, summary: Reply) -> Vec<Route> {
        vec![
            route("GET", PROVIDERS, provider_list(disk_provider())),
            route(
                "GET",
                format!(
                    "/apis/apprafter.io/v1alpha1/namespaces/apprafter-system/retainedclaims/{}",
                    disk_pvc()
                ),
                not_found(),
            ),
            route(
                "PATCH",
                format!(
                    "/api/v1/namespaces/apps/persistentvolumeclaims/{}",
                    disk_pvc()
                ),
                ok(json!({
                    "apiVersion": "v1", "kind": "PersistentVolumeClaim",
                    "metadata": { "name": disk_pvc(), "namespace": "apps" },
                })),
            ),
            route("GET", NODES, nodes),
            route("GET", SUMMARY, summary),
            route("PATCH", DISK_STATUS, ok(claim_object("web-disk", "disk"))),
            route(
                "DELETE",
                format!(
                    "/apis/apprafter.io/v1alpha1/namespaces/apprafter-system/retainedclaims/{}",
                    disk_pvc()
                ),
                not_found(),
            ),
        ]
    }

    /// A READY disk claim refreshes its capacity on the 60s gate. The Node
    /// LIST is a plain apiserver read, which nothing below the gate bounds
    /// but the client's 295s read timeout. Hung, the gate gives up at its
    /// budget and the pass returns the gate's own requeue, instead of running
    /// into the reconcile deadline.
    #[tokio::test(start_paused = true)]
    async fn a_hung_node_list_on_a_ready_claim_costs_the_tick_not_the_pass() {
        let (client, log) = apiserver(vec![route("GET", NODES, Reply::Never)]);

        let started = tokio::time::Instant::now();
        let outcome =
            tokio::time::timeout(OUTER_GUARD, reconcile(ready_disk_claim(), context(client)))
                .await
                .expect("the ready gate must not hang");

        assert_eq!(
            outcome.expect("the gate never fails"),
            Action::requeue(Duration::from_secs(60))
        );
        assert_eq!(started.elapsed(), READY_REFRESH_BUDGET);
        let methods: Vec<String> = log
            .lock()
            .expect("log")
            .iter()
            .map(|c| c.method.clone())
            .collect();
        assert_eq!(methods, vec!["GET"], "the refresh wrote nothing");
    }

    /// A hung KUBELET on the same gate is pg-bounds' to end. A never-measured
    /// claim samples twice, the second time for the reason, and each fetch
    /// gives up at `FETCH_TIMEOUT`. The budget leaves room for both, so the
    /// refresh ends through its own "disk usage has never been measured"
    /// warning, which names the node, and not through the budget's generic one.
    #[tokio::test(start_paused = true)]
    async fn a_hung_kubelet_on_a_never_measured_claim_reaches_its_own_warning_first() {
        let (client, log) = apiserver(vec![
            route("GET", NODES, node_list()),
            route("GET", SUMMARY, Reply::Never),
        ]);

        let started = tokio::time::Instant::now();
        let outcome =
            tokio::time::timeout(OUTER_GUARD, reconcile(ready_disk_claim(), context(client)))
                .await
                .expect("the ready gate must not hang");

        assert_eq!(
            outcome.expect("the gate never fails"),
            Action::requeue(Duration::from_secs(60))
        );
        assert_eq!(started.elapsed(), FETCH_TIMEOUT * 2);
        assert_eq!(
            calls_to(&log, "GET", SUMMARY).len(),
            2,
            "sampled, then sampled again for the reason"
        );
        assert!(calls_to(&log, "PATCH", DISK_STATUS).is_empty());
    }

    /// The disk arm samples its volume BEFORE its terminal status write. A
    /// Node LIST that never answers is cut at `PROVISION_SAMPLE_BOUND`, and
    /// the write lands without a capacity figure.
    #[tokio::test(start_paused = true)]
    async fn a_hung_node_list_does_not_hold_the_disk_claims_terminal_write() {
        let (client, log) = apiserver(disk_provision(Reply::Never, Reply::Never));

        let started = tokio::time::Instant::now();
        let outcome = tokio::time::timeout(
            OUTER_GUARD,
            reconcile(disk_claim(json!({})), context(client)),
        )
        .await
        .expect("a hung sample must not hold the provision");

        assert_eq!(
            outcome.expect("provisioned"),
            Action::requeue(Duration::from_secs(300))
        );
        assert_eq!(started.elapsed(), PROVISION_SAMPLE_BOUND);
        let writes = calls_to(&log, "PATCH", DISK_STATUS);
        assert_eq!(writes.len(), 1, "the terminal status write landed once");
        let status = &writes[0].body["status"];
        assert_eq!(status["ready"], json!(true));
        assert_eq!(status["volumeClaimRef"], json!(disk_pvc()));
        assert!(
            status.get("capacity").is_none(),
            "no figure was sampled, so none is claimed: {status}"
        );
    }

    /// A hung kubelet on the same path ends at its OWN bound, `FETCH_TIMEOUT`,
    /// whose warning names the node, before `PROVISION_SAMPLE_BOUND` would.
    /// The outer bound is there for the Node LIST.
    #[tokio::test(start_paused = true)]
    async fn a_hung_kubelet_on_a_disk_provision_gives_up_at_its_own_fetch_timeout() {
        let (client, log) = apiserver(disk_provision(node_list(), Reply::Never));

        let started = tokio::time::Instant::now();
        let outcome = tokio::time::timeout(
            OUTER_GUARD,
            reconcile(disk_claim(json!({})), context(client)),
        )
        .await
        .expect("a hung kubelet must not hold the provision");

        assert_eq!(
            outcome.expect("provisioned"),
            Action::requeue(Duration::from_secs(300))
        );
        assert_eq!(started.elapsed(), FETCH_TIMEOUT);
        assert_eq!(calls_to(&log, "PATCH", DISK_STATUS).len(), 1);
    }

    /// The same bound on the `shared-disk` bind arm, which also samples before
    /// its terminal write.
    #[tokio::test(start_paused = true)]
    async fn a_hung_node_list_does_not_hold_a_shared_disk_bind() {
        let shared_status =
            "/apis/apprafter.io/v1alpha1/namespaces/apps/resourceclaims/web-shared/status";
        let (client, log) = apiserver(vec![
            route(
                "GET",
                PROVIDERS,
                provider_list(json!({
                    "apiVersion": "apprafter.io/v1alpha1", "kind": "ServiceProvider",
                    "metadata": { "name": "shared-local", "namespace": "apprafter-system" },
                    "spec": { "type": "shared-disk", "backend": "shared-disk" },
                })),
            ),
            route(
                "GET",
                "/apis/apprafter.io/v1alpha1/namespaces/apps/sharedvolumes/data",
                ok(json!({
                    "apiVersion": "apprafter.io/v1alpha1", "kind": "SharedVolume",
                    "metadata": { "name": "data", "namespace": "apps" },
                    "spec": { "size": "1Gi" },
                    "status": { "ready": true, "pvcRef": "sv-apps-data" },
                })),
            ),
            route("GET", NODES, Reply::Never),
            route(
                "PATCH",
                shared_status,
                ok(claim_object("web-shared", "shared-disk")),
            ),
        ]);
        let claim: Arc<ResourceClaim> = Arc::new(
            serde_json::from_value(json!({
                "apiVersion": "apprafter.io/v1alpha1", "kind": "ResourceClaim",
                "metadata": {
                    "name": "web-shared", "namespace": "apps", "uid": "u-2",
                    "finalizers": [PROVISIONER_FINALIZER],
                    "labels": { "apprafter.io/shared-volume": "data" },
                },
                "spec": { "type": "shared-disk", "selector": {} },
                "status": { "provider": "shared-local", "conditions": [scheduled()] },
            }))
            .expect("claim fixture"),
        );

        let started = tokio::time::Instant::now();
        let outcome = tokio::time::timeout(OUTER_GUARD, reconcile(claim, context(client)))
            .await
            .expect("a hung sample must not hold the bind");

        assert_eq!(
            outcome.expect("bound"),
            Action::requeue(Duration::from_secs(300))
        );
        assert_eq!(started.elapsed(), PROVISION_SAMPLE_BOUND);
        assert_eq!(
            calls_to(&log, "PATCH", shared_status).len(),
            1,
            "the terminal status write landed"
        );
    }

    /// What an apiserver hands back from an Event create.
    fn created_event() -> Reply {
        Reply::Json(
            201,
            json!({
                "apiVersion": "events.k8s.io/v1", "kind": "Event",
                "metadata": { "name": "web-disk.1", "namespace": "apps" },
            }),
        )
    }

    /// A pass that never returns is abandoned at the deadline and comes back
    /// as the controller's own `TimedOut` error. Every request hangs here,
    /// the Event publish included, so the wrapper returns one publish bound
    /// later, and no later.
    #[tokio::test(start_paused = true)]
    async fn a_claim_pass_that_never_returns_is_abandoned_at_the_deadline() {
        let ctx = context(operator_core::testing::stalled_client());
        let claim: Arc<ResourceClaim> = Arc::new(
            serde_json::from_value(json!({
                "apiVersion": "apprafter.io/v1alpha1", "kind": "ResourceClaim",
                "metadata": { "name": "web-pg", "namespace": "apps", "uid": "u-3" },
                "spec": { "type": "pg", "selector": {} },
            }))
            .expect("claim fixture"),
        );

        let started = tokio::time::Instant::now();
        let outcome =
            tokio::time::timeout(RECONCILE_DEADLINE * 2, reconcile_with_deadline(claim, ctx))
                .await
                .expect("the deadline must end the pass");

        match outcome {
            Err(ReconcileError::TimedOut(t)) => assert_eq!(t.after, RECONCILE_DEADLINE),
            other => panic!("expected TimedOut, got {other:?}"),
        }
        assert_eq!(
            started.elapsed(),
            RECONCILE_DEADLINE + operator_core::deadline_event::PUBLISH_BOUND
        );
    }

    /// THE property of the timeout path: it writes nothing to the claim's
    /// status. The pass is cut mid-provision (PVC apply sent, never
    /// answered), and the only request after the cut is the Warning Event.
    /// A `Ready=False` here, under the provisioner's field manager, would
    /// prune the allocation a Dragonfly claim checkpointed and make a live
    /// claim provision again.
    #[tokio::test(start_paused = true)]
    async fn a_timed_out_claim_pass_writes_no_status() {
        let (client, log) = apiserver(vec![
            route("GET", PROVIDERS, provider_list(disk_provider())),
            route(
                "GET",
                format!(
                    "/apis/apprafter.io/v1alpha1/namespaces/apprafter-system/retainedclaims/{}",
                    disk_pvc()
                ),
                not_found(),
            ),
            route(
                "PATCH",
                format!(
                    "/api/v1/namespaces/apps/persistentvolumeclaims/{}",
                    disk_pvc()
                ),
                Reply::Never,
            ),
            route(
                "POST",
                "/apis/events.k8s.io/v1/namespaces/apps/events",
                created_event(),
            ),
        ]);

        let outcome = tokio::time::timeout(
            RECONCILE_DEADLINE * 2,
            reconcile_with_deadline(disk_claim(json!({})), context(client)),
        )
        .await
        .expect("the deadline must end the pass");
        assert!(
            matches!(outcome, Err(ReconcileError::TimedOut(_))),
            "{outcome:?}"
        );

        let log = log.lock().expect("log").clone();
        assert!(
            !log.iter().any(|c| c.path.ends_with("/status")),
            "a timed-out pass must not touch status: {log:#?}"
        );
        let methods: Vec<&str> = log.iter().map(|c| c.method.as_str()).collect();
        assert_eq!(methods, vec!["GET", "GET", "PATCH", "POST"], "{log:#?}");
        assert_eq!(log[3].body["reason"], json!("ReconcileTimedOut"));
        assert_eq!(log[3].body["regarding"]["name"], json!("web-disk"));
        assert_eq!(
            log[3].body["reportingController"],
            json!("apprafter-resourceclaim-provisioner")
        );
    }

    /// A cut can land after a terminal status committed but before the pass
    /// reached `acl_dirty.notify_one()`, which would leave the ACL file a
    /// full resync tick behind. The wrapper pokes the loop on every timeout.
    #[tokio::test(start_paused = true)]
    async fn a_timed_out_claim_pass_pokes_the_acl_resync() {
        let ctx = context(operator_core::testing::stalled_client());
        let outcome = tokio::time::timeout(
            RECONCILE_DEADLINE * 2,
            reconcile_with_deadline(disk_claim(json!({})), ctx.clone()),
        )
        .await
        .expect("the deadline must end the pass");
        assert!(matches!(outcome, Err(ReconcileError::TimedOut(_))));

        tokio::time::timeout(Duration::from_millis(1), ctx.acl_dirty.notified())
            .await
            .expect("the timeout path stores a wake-up for the ACL resync loop");
    }

    #[tokio::test]
    async fn error_policy_counts_a_timeout_and_backs_off_one_deadline() {
        let ctx = context(operator_core::testing::stalled_client());
        let claim = disk_claim(json!({}));
        let timed_out = ReconcileError::TimedOut(operator_core::deadline::ReconcileTimedOut {
            after: RECONCILE_DEADLINE,
        });

        let action = error_policy(claim.clone(), &timed_out, ctx.clone());
        assert_eq!(action, Action::requeue(RECONCILE_DEADLINE));
        let timeouts = || {
            ctx.metrics
                .reconcile_timeouts
                .with_label_values(&[KIND])
                .get()
        };
        assert_eq!(timeouts(), 1.0);

        let other = ReconcileError::Provisioning("refused".into());
        assert_eq!(
            error_policy(claim, &other, ctx.clone()),
            Action::requeue(Duration::from_secs(30))
        );
        assert_eq!(timeouts(), 1.0, "only a timeout counts as one");
        assert_eq!(
            ctx.metrics
                .reconcile_errors
                .with_label_values(&[KIND])
                .get(),
            2.0
        );
    }

    #[tokio::test]
    async fn provision_blocks_cross_app_and_legacy_retained_claim_adoption() {
        let log = Arc::new(std::sync::Mutex::new(Vec::<(String, String)>::new()));
        let sink = log.clone();
        let rc_cross_app = json!({
            "apiVersion": "apprafter.io/v1alpha1",
            "kind": "RetainedClaim",
            "metadata": {
                "name": "claim-demo-web-pg",
                "namespace": "apprafter-system",
                "uid": "rc-uid-123"
            },
            "spec": {
                "claimRef": { "name": "web-pg", "namespace": "demo" },
                "claimUid": "old-claim-uid",
                "ownerAppUid": "old-app-uid",
                "provider": "pg-integrated",
                "backend": "cloudnative-pg",
                "retainUntil": "2027-01-01T00:00:00Z"
            }
        });
        let service = tower::service_fn(move |req: http::Request<kube::client::Body>| {
            let sink = sink.clone();
            let rc = rc_cross_app.clone();
            async move {
                let method = req.method().to_string();
                let path = req.uri().path().to_string();
                sink.lock()
                    .expect("log")
                    .push((method.clone(), path.clone()));
                let payload =
                    if method == "GET" && path.ends_with("/retainedclaims/claim-demo-web-pg") {
                        rc
                    } else if method == "PATCH" && path.ends_with("/status") {
                        json!({
                            "apiVersion": "apprafter.io/v1alpha1",
                            "kind": "ResourceClaim",
                            "metadata": { "name": "web-pg", "namespace": "demo" },
                            "spec": { "type": "pg", "selector": {} },
                            "status": { "ready": false }
                        })
                    } else {
                        panic!("unexpected apiserver call while adoption blocked: {method} {path}");
                    };
                Ok::<_, std::convert::Infallible>(
                    http::Response::builder()
                        .status(200)
                        .header("content-type", "application/json")
                        .body(kube::client::Body::from(
                            serde_json::to_vec(&payload).unwrap(),
                        ))
                        .unwrap(),
                )
            }
        });
        let ctx = context(Client::new(service, "demo"));
        let provider: ServiceProvider = serde_json::from_value(json!({
            "apiVersion": "apprafter.io/v1alpha1",
            "kind": "ServiceProvider",
            "metadata": { "name": "pg-integrated", "namespace": "apprafter-system" },
            "spec": { "backend": "cloudnative-pg", "type": "pg", "capabilities": [], "config": {} }
        }))
        .unwrap();
        let claim: Arc<ResourceClaim> = Arc::new(
            serde_json::from_value(json!({
                "apiVersion": "apprafter.io/v1alpha1",
                "kind": "ResourceClaim",
                "metadata": {
                    "name": "web-pg",
                    "namespace": "demo",
                    "uid": "new-claim-uid",
                    "ownerReferences": [{
                        "apiVersion": "apprafter.io/v1alpha1",
                        "kind": "Application",
                        "name": "web",
                        "uid": "new-app-uid"
                    }]
                },
                "spec": { "type": "pg", "selector": {} }
            }))
            .unwrap(),
        );
        let action = provision_cloudnativepg(&ctx, &claim, "demo", "web-pg", &provider)
            .await
            .expect("blocked claim requeues cleanly");
        assert_eq!(action, Action::requeue(Duration::from_secs(30)));
        let calls = log.lock().expect("log");
        assert!(calls
            .iter()
            .any(|(m, p)| m == "PATCH" && p.ends_with("/status")));
    }

    #[tokio::test]
    async fn adoption_guard_allows_matching_owner_or_approved_uid() {
        let rc_owned = json!({
            "apiVersion": "apprafter.io/v1alpha1",
            "kind": "RetainedClaim",
            "metadata": {
                "name": "claim-demo-web-pg",
                "namespace": "apprafter-system",
                "uid": "rc-uid-999"
            },
            "spec": {
                "claimRef": { "name": "web-pg", "namespace": "demo" },
                "ownerAppUid": "app-uid-same",
                "provider": "pg-integrated",
                "backend": "cloudnative-pg",
                "retainUntil": "2027-01-01T00:00:00Z"
            }
        });
        let service = tower::service_fn(move |_req: http::Request<kube::client::Body>| {
            let rc = rc_owned.clone();
            async move {
                Ok::<_, std::convert::Infallible>(
                    http::Response::builder()
                        .status(200)
                        .header("content-type", "application/json")
                        .body(kube::client::Body::from(serde_json::to_vec(&rc).unwrap()))
                        .unwrap(),
                )
            }
        });
        let ctx = context(Client::new(service, "demo"));
        let same_owner: Arc<ResourceClaim> = Arc::new(
            serde_json::from_value(json!({
                "apiVersion": "apprafter.io/v1alpha1",
                "kind": "ResourceClaim",
                "metadata": {
                    "name": "web-pg",
                    "namespace": "demo",
                    "ownerReferences": [{
                        "apiVersion": "apprafter.io/v1alpha1",
                        "kind": "Application",
                        "name": "web",
                        "uid": "app-uid-same"
                    }]
                },
                "spec": { "type": "pg", "selector": {} }
            }))
            .unwrap(),
        );
        assert!(ensure_retained_claim_adoption_allowed(
            &ctx,
            &same_owner,
            "demo",
            "web-pg",
            "claim-demo-web-pg"
        )
        .await
        .unwrap());

        let approved_foreign: Arc<ResourceClaim> = Arc::new(
            serde_json::from_value(json!({
                "apiVersion": "apprafter.io/v1alpha1",
                "kind": "ResourceClaim",
                "metadata": {
                    "name": "web-pg",
                    "namespace": "demo",
                    "annotations": {
                        operator_core::ANN_ADOPTED_RETAINED_CLAIM_UID: "rc-uid-999"
                    },
                    "ownerReferences": [{
                        "apiVersion": "apprafter.io/v1alpha1",
                        "kind": "Application",
                        "name": "web",
                        "uid": "app-uid-other"
                    }]
                },
                "spec": { "type": "pg", "selector": {} }
            }))
            .unwrap(),
        );
        assert!(ensure_retained_claim_adoption_allowed(
            &ctx,
            &approved_foreign,
            "demo",
            "web-pg",
            "claim-demo-web-pg"
        )
        .await
        .unwrap());
    }
}
