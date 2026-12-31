// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! kube-rs Controller for v1alpha1 `ResourceClaim` provisioning
//! (Phase 2.4c).
//!
//! The 2.3 scheduler matches each claim to a `ServiceProvider` and
//! records the winner in `status.provider` + a `Scheduled=True`
//! condition. This controller — the provisioner — picks up every
//! claim the scheduler marked `Scheduled=True` and materialises the
//! backing resource:
//!
//!   - dispatch on the matched provider's `spec.backend`; `cloudnative-pg`
//!     (2.4), `dragonfly` (2.6), `disk` (2.6b), and `shared-disk` (2.6c, a
//!     reference arm that binds to an existing `SharedVolume` and
//!     provisions nothing) are wired today (round-7 review: this bullet
//!     was two phases stale — `Backend` in `reconcile.rs` is the source
//!     of truth). `needs.jetstream` (2.5) has its accounts-file renderer
//!     (`nats_accounts`) but no `Backend` dispatch arm here yet — wiring
//!     it into this controller is part 2;
//!   - for `cloudnative-pg`: lazily SSA-apply the shared
//!     `platform-postgres` CNPG `Cluster` (created on the first claim,
//!     so a solo cluster with no pg apps pays no Postgres-pod cost),
//!     provision a per-claim Postgres role + database + a basic-auth
//!     password Secret (in the CNPG namespace), and write a connection
//!     Secret with decomposed keys (`url`/`user`/`pass`/…) into the
//!     claim's namespace (2.12 — ADR 0046);
//!   - write `status.ready` + `status.connectionSecretRef` + a `Ready`
//!     condition under its OWN field manager.
//!
//! ## SSA field-manager split (CRITICAL)
//!
//! This controller writes ONLY `status.ready`,
//! `status.connectionSecretRef`, and the `Ready` condition, under field
//! manager `resourceclaim-provisioner`. It NEVER touches
//! `status.provider` or the `Scheduled` condition — those are owned by
//! the scheduler (`resourceclaim-scheduler`). Patching them would fight
//! the scheduler over the same fields. The status patch this controller
//! sends therefore contains ONLY the provisioner's own keys.
//!
//! ## Cleanup scope (2.4f — RetainedClaim snapshot + 7-day grace GC)
//!
//! The connection Secret in the claim's namespace carries an
//! `ownerReference` to the `ResourceClaim`, so it cascades on claim
//! delete with no finalizer logic of its own. The per-claim role +
//! database + password Secret in the shared cluster are NOT dropped
//! immediately: on delete the provisioner finalizer ([`reconcile`])
//! snapshots the claim into an immutable `RetainedClaim` in
//! `apprafter-system` (`retainUntil = deletion + 7d`) BEFORE removing
//! itself, and the [`gc`] Controller (the 7th controller) drops the
//! role (RMW `spec.managed.roles` via `cnpg::remove_role`), the
//! database (`spec.ensure: absent` — CNPG drops it; deleting the CR
//! would not, because the Postgres reclaim default is `retain`), the
//! password Secret, and finally the snapshot once `retainUntil` passes.
//! The 7-day timer is exercised via injected-clock unit tests
//! ([`grace`]) — no real wait.

use std::sync::Arc;

use futures::StreamExt;
use kube::api::Api;
use kube::runtime::controller::{Config as ControllerConfig, Controller};
use kube::runtime::watcher;
use kube::Client;
use thiserror::Error;
use tracing::{debug, info, warn};

use operator_core::{Metrics, ResourceClaim, SharedDatabase, SharedVolume};

pub mod acl_reconcile;
pub mod cnpg;
pub mod disk;
pub mod dragonfly;
#[cfg(test)]
mod dragonfly_alloc_tests;
#[cfg(test)]
mod fake_apiserver;
pub mod gc;
pub mod grace;
#[cfg(test)]
mod jetstream_update_tests;
pub mod nats;
pub mod nats_accounts;
pub mod nats_client;
pub mod pg_client;
pub mod reaper;
pub mod reconcile;
pub mod redis_client;
pub mod rotation;
pub mod shared_database;
pub mod shared_pg;
pub mod shared_volume;

#[cfg(test)]
mod route_apiserver;

use nats_client::{NatsAdmin, NatsClient};
use operator_core::capacity::CapacityCache;
use pg_client::{PgAdmin, PgClient};
use redis_client::{RedisAdmin, RedisClient};

pub(crate) const KIND: &str = "ResourceClaim";

/// The `reportingController` of the `ReconcileTimedOut` Warning Event a
/// deadline-cut pass of any controller in this crate leaves on its object
/// (`operator_core::deadline_event`) — the same one the claim's and the
/// SharedVolume's own Events carry, and distinct from the scheduler's, so a
/// reader can tell which controller's pass was cut.
pub(crate) const REPORTER_CONTROLLER: &str = "apprafter-resourceclaim-provisioner";

/// SSA field manager for everything this controller owns
/// (`status.ready` / `status.connectionSecretRef` / the `Ready`
/// condition, plus the connection Secret + the lazily-created CNPG
/// `Cluster` / `Database`). Distinct from `resourceclaim-scheduler` so
/// the scheduler and this controller never fight over `ResourceClaim`
/// status fields.
pub const FIELD_MANAGER: &str = "resourceclaim-provisioner";

/// Field manager for the **size/keys sample only** (2.22d / D8).
///
/// Server-side apply REPLACES a manager's owned field-set on every apply, so
/// a partial body under [`FIELD_MANAGER`] prunes everything that manager owns
/// and no longer lists. The terminal status apply owns `ready`, `instance`,
/// `dbnum`, `connectionSecretRef` and the conditions — so a size-only apply
/// under the same manager **deletes the whole allocation**.
///
/// That is not a hypothetical: measured on a real apiserver, a claim whose
/// status read
/// `{conditions, connectionSecretRef, dbnum, instance, ready:true}` read
/// `{size}` and nothing else after one size-only apply. The consequences
/// compound — a pruned `ready` makes `should_provision` true again, and a
/// re-provision hands the freed `dbnum` to another claim and `FLUSHDB`s on
/// allocation, which is the 2.6 isolation breach plus data loss.
///
/// A dedicated manager makes the write a MERGE instead: it owns exactly
/// `status.size` and nothing else can be pruned by it. Same reasoning as
/// `apprafter-cli-egress` and `apprafter-cli-pin` on the CLI side.
///
/// **Nothing else may ever be written under this manager**, or a later
/// size-only apply would prune that too.
pub const SIZE_FIELD_MANAGER: &str = "resourceclaim-provisioner-size";

/// Field manager for the **jetstream inventory and its conditions only**
/// (2.5f / ADR 0061 §5/§7) — `status.streams` plus the condition types in
/// `nats::JETSTREAM_CONDITION_TYPES`.
///
/// A third manager for the same reason there is a second (see
/// [`SIZE_FIELD_MANAGER`]), and it buys something specific here beyond
/// avoiding a prune. The detector runs on a DIFFERENT cadence from
/// provisioning — a ready claim never provisions again
/// (`should_provision` is false), so the inventory refreshes on the 60s
/// resync gate — and the provisioning path's own early returns write
/// `Ready=False` with no inventory at all. Under one manager those two
/// writers would take turns pruning each other's fields: every
/// "waiting for the StatefulSet" write would erase a live
/// `ForeignSubjectCapture`, and every inventory refresh would erase
/// `ready`/`connectionSecretRef`.
///
/// `status.conditions` is an SSA **list-type map keyed by `type`** in the
/// CRD, which is what makes two managers writing conditions
/// well-defined: each owns its own entries, so this manager's apply
/// merges alongside the provisioner's `Ready` instead of replacing the
/// list. A condition that stops firing is OMITTED from this manager's
/// next apply and pruned — which is exactly how "the problem went away"
/// should read.
///
/// **Nothing else may ever be written under this manager.**
pub const JETSTREAM_FIELD_MANAGER: &str = "resourceclaim-provisioner-jetstream";

/// Finalizer the provisioner installs so deletes are observed. On
/// delete it only logs (role/DB retained for 2.4f) and self-removes.
pub(crate) const PROVISIONER_FINALIZER: &str = "apprafter.io/resourceclaim-provisioner";

/// Single-shot restart guard for the upstream nats-server SIGHUP
/// removed-account memory leak workaround
/// (<https://github.com/nats-io/nats-server/issues/5459>,
/// `scripts/upstream-pins.json#image-nats`). Prevents restarting `nats-0`
/// more than once for the same rendered `accounts.conf` or faster than the
/// cooldown window.
#[derive(Default)]
pub(crate) struct NatsRestartGuard {
    pub(crate) last_accounts_conf: Option<String>,
    pub(crate) last_restart_at: Option<tokio::time::Instant>,
}

/// Per-controller reconcile context.
pub struct Context {
    pub client: Client,
    pub metrics: Arc<Metrics>,
    /// Imperative Redis admin seam for the dragonfly backend (per-claim
    /// `$N` ACL users + `FLUSHDB`). Injected so the reconcile + GC logic
    /// is testable with a fake; production is [`RedisClient`]. Unused by
    /// the CNPG path. ADR 0042 §2/§4.
    pub redis: Arc<dyn RedisAdmin>,
    /// Imperative NATS admin seam for the nats/jetstream backend (2.5d Task
    /// 6/9/10) — the post-connect permission round trip `provision_nats`
    /// uses to decide "is this user's account actually usable yet" before
    /// marking a claim ready. Same injection reasoning as `redis` above;
    /// production is [`NatsClient`]. Unused by every other backend.
    pub nats: Arc<dyn NatsAdmin>,
    /// Imperative Postgres admin seam (2.29 / ADR 0066 §3.1). Used by the
    /// CNPG path to ask the LIVE server whether a declared extension exists
    /// before reporting a claim ready, and — once the shared-database
    /// controller lands — to run the role model's statements. Same injection
    /// reasoning as `redis` and `nats`; production is [`PgClient`].
    pub pg: Arc<dyn PgAdmin>,
    /// Per-node TTL cache of kubelet Summary documents (2.6c, T11). Shared
    /// across BOTH controllers so a single node's kubelet is sampled at
    /// most once per TTL across all reconciles. Capacity sampling is
    /// best-effort and NEVER fails a reconcile.
    pub capacity: Arc<CapacityCache>,
    /// TTL cache of scraped backend metric bodies (2.22d / D8). One CNPG
    /// scrape carries EVERY tenant database's size, so the cache means the
    /// per-claim size refresh costs one HTTP GET per backend per window
    /// rather than one per claim per reconcile.
    pub backend_metrics: Arc<operator_core::promscrape::MetricsCache>,
    /// "The set of live ACL users changed" — a POKE, never content
    /// (ADR 0042 §10).
    ///
    /// The ACL file is derived whole by the resync loop, which owns it
    /// alone. Without this the loop only notices a change on its 300s tick,
    /// so a claim provisioned at T is not durable until T+300s, and a
    /// revoked tenant's line survives in the file for the same window — a
    /// restart inside it re-grants a credential the platform already
    /// revoked.
    ///
    /// It carries no payload on purpose. Sending the content would make the
    /// provisioner a second writer, which is exactly what the one-writer
    /// design exists to prevent; a bare wake-up lets the loop re-derive from
    /// a fresh LIST, and `ListParams::default()` sends no resourceVersion, so
    /// that LIST is a quorum read which observes any committed prior write.
    pub acl_dirty: Arc<tokio::sync::Notify>,
    /// One Dragonfly `$N` allocation at a time, across the claim controller
    /// AND the SharedDatabase controller (WI-402).
    ///
    /// Allocation is LIST → pick the lowest free number → record it, and is
    /// not atomic. `concurrency(1)` serializes it within ONE controller only;
    /// since 2.29 the SharedDatabase controller allocates from the same pool
    /// instances concurrently (`tokio::join!` in [`run`]), so both could LIST
    /// before either recorded and take the same number. Both controllers share
    /// this `Context`, so this lock is the one place both pass through. Each
    /// holds it from its allocation LIST until its allocation checkpoint is
    /// answered — from then on a fresh LIST sees the number — and never across
    /// Redis I/O.
    ///
    /// It is NOT a guarantee on its own. Dropping a reconcile future (a
    /// deadline, a lost leader) releases the guard at once while the dropped
    /// checkpoint may still commit on the apiserver after the next allocator's
    /// LIST. The safety net for that is the re-read of every holder that each
    /// allocator runs AFTER its own checkpoint is committed and BEFORE it
    /// flushes or pins anything (`reconcile::dbnum_holders_besides`): of two
    /// allocators that raced, the later re-read always sees the other's
    /// committed number. This lock only makes the race rare.
    ///
    /// Waiting for it counts against the waiting reconcile's own deadline.
    pub dbnum_alloc: tokio::sync::Mutex<()>,
    /// When each SharedVolume's last NON-deleting pass failed, keyed by
    /// `(namespace, name)` (WI-400).
    ///
    /// Such a pass may have left its PVC apply in flight, and the SharedVolume
    /// deletion path holds its finalizer until that apply can no longer land
    /// — see `shared_volume::DELETE_SETTLE`. In memory on purpose: a fact
    /// about requests this process sent, which no other process could have
    /// sent.
    pub(crate) sv_unsettled:
        std::sync::Mutex<std::collections::HashMap<(String, String), tokio::time::Instant>>,
    pub(crate) nats_restart_guard: std::sync::Mutex<NatsRestartGuard>,
}

impl Context {
    /// Construct a [`Context`] with the production [`RedisClient`] seam.
    /// Both controllers ([`run`] + [`gc::run`]) share this so the redis
    /// admin path is wired identically.
    pub fn new(client: Client, metrics: Arc<Metrics>) -> Self {
        Self::with_acl_dirty(client, metrics, Arc::new(tokio::sync::Notify::new()))
    }

    /// Construct a [`Context`] sharing an `acl_dirty` signal with the other
    /// controllers. Each `run*` builds its OWN `Context`, so the `Notify`
    /// has to be created once in `main` and threaded in — a per-context one
    /// would be a signal nobody else can hear.
    pub fn with_acl_dirty(
        client: Client,
        metrics: Arc<Metrics>,
        acl_dirty: Arc<tokio::sync::Notify>,
    ) -> Self {
        Self {
            client,
            metrics,
            redis: Arc::new(RedisClient),
            pg: Arc::new(PgClient),
            nats: Arc::new(NatsClient),
            capacity: Arc::new(CapacityCache::new()),
            backend_metrics: Arc::new(operator_core::promscrape::MetricsCache::new()),
            acl_dirty,
            dbnum_alloc: tokio::sync::Mutex::new(()),
            sv_unsettled: std::sync::Mutex::new(std::collections::HashMap::new()),
            nats_restart_guard: std::sync::Mutex::new(NatsRestartGuard::default()),
        }
    }
}

#[derive(Debug, Error)]
pub enum ReconcileError {
    #[error("kube api error: {0}")]
    Kube(#[from] kube::Error),
    #[error("serde error: {0}")]
    Serde(#[from] serde_json::Error),
    #[error("provisioning: {0}")]
    Provisioning(String),
    /// The cluster's namespace accounts jointly reserve more JetStream
    /// MEMORY than the shared NATS server's `max_memory_store`, so
    /// `nats_accounts::render_accounts_file` refused to produce the
    /// accounts file at all (2.5 follow-up).
    ///
    /// Its own variant rather than a [`Self::Provisioning`] string
    /// because `provision_nats` has to TELL the claim about this one: it
    /// is a standing condition an operator must act on, not a transient
    /// failure worth retrying silently, and a `Provisioning` error would
    /// surface only as controller log noise while the claim sat unready
    /// with a stale reason. Carries the rendered message rather than the
    /// numbers because the only consumer puts it straight into a
    /// condition.
    #[error("nats memory budget: {0}")]
    NatsMemoryBudget(String),
    /// The same refusal as [`Self::NatsMemoryBudget`], over the OTHER
    /// budget the accounts file is bounded by: the namespace accounts
    /// jointly promise more `max_file` than the shared NATS server's
    /// JetStream volume holds, so `nats_accounts::render_accounts_file`
    /// refused to produce the file at all.
    ///
    /// Its own variant for the same reason that one has one — a claim an
    /// operator must act on should be TOLD, not left at a stale reason
    /// while the cause lives in the controller log — and SEPARATE from it
    /// because the two name different chart facts with different remedies
    /// (`fileStore.pvc.size` vs `memoryStore.maxSize` in
    /// `component_nats.cue`). This axis shipped its refusal first
    /// (2.5d Task 8b) and went a release without a condition; the memory
    /// axis then added one, which left an operator who had learned that an
    /// over-budget cluster SAYS SO free to misread this silence as
    /// something else entirely. Closing that asymmetry is the whole
    /// content of this variant.
    #[error("nats storage budget: {0}")]
    NatsStorageBudget(String),
    /// A pass ran past its controller's reconcile deadline and was abandoned
    /// (WI-400). One variant for the whole crate, like the type itself: each
    /// of the four controllers here wires its own deadline at its
    /// `Controller::run` site, and `error_policy` tells a cut pass from a
    /// failed one by this variant.
    #[error(transparent)]
    TimedOut(#[from] operator_core::deadline::ReconcileTimedOut),
}

/// Spawn the ResourceClaim provisioner Controller.
///
/// Watches `apprafter.io/v1alpha1` `ResourceClaim` resources
/// cluster-wide and provisions each one the scheduler marked
/// `Scheduled=True` into its matched backend.
///
/// # No `.watches` on the backend CRs
///
/// The reconcile re-evaluates every claim on a 300s requeue (60s while
/// waiting for the scheduler), which is sufficient to pick up a claim
/// once `status.provider` lands without a watch fan-out over the CNPG
/// `Cluster` / `Database` CRs. A proper watch is future work.
pub async fn run(
    client: Client,
    metrics: Arc<Metrics>,
    acl_dirty: Arc<tokio::sync::Notify>,
) -> Result<(), ReconcileError> {
    let claims: Api<ResourceClaim> = Api::all(client.clone());
    let shared_volumes: Api<SharedVolume> = Api::all(client.clone());
    let shared_databases: Api<SharedDatabase> = Api::all(client.clone());
    let ctx = Arc::new(Context::with_acl_dirty(client, metrics, acl_dirty));
    info!(
        field_manager = FIELD_MANAGER,
        "ResourceClaimProvisioner starting"
    );

    // Controller 1 — ResourceClaim. Serialize reconciles (concurrency = 1).
    // The dbnum allocator does a read-allocate-write (list live claims → pick
    // the lowest free dbnum → patch status) that is NOT atomic: with the
    // default unbounded concurrency, two claims provisioning onto the same
    // pool instance at the same time both list before either writes its dbnum,
    // so both pick the same number → two tenants pinned to one logical DB
    // (isolation breach). One in-flight reconcile at a time makes each claim's
    // allocation visible (a fresh apiserver list) before the next claim
    // allocates.
    //
    // That serializes CLAIM allocations only. The SharedDatabase controller
    // (controller 3, 2.29) allocates from the same pool instances in its own
    // Runner, concurrently under the `join!` below — so the two share
    // `Context::dbnum_alloc`, which is what actually orders allocations across
    // both. And neither serializes against a reconcile that was DROPPED with
    // its checkpoint still in flight: that write can commit after the next
    // allocator's LIST. The re-read every allocator runs after committing its
    // number and before flushing it (`reconcile::dbnum_holders_besides`) is
    // the net under both (WI-402).
    let claim_drive = Controller::new(claims, watcher::Config::default())
        .with_config(ControllerConfig::default().concurrency(1))
        .run(
            reconcile::reconcile_with_deadline,
            reconcile::error_policy,
            ctx.clone(),
        )
        .for_each(|res| async move {
            match res {
                Ok((obj_ref, _)) => debug!(claim = %obj_ref.name, "provisioned"),
                Err(e) => warn!(error = %e, "provision failed"),
            }
        });

    // Controller 2 — SharedVolume (2.6c). Driven concurrently in the same
    // binary; it provisions an unowned RWO backing PVC per SharedVolume CR,
    // maintains `status.refCount`, and reaps the PVC via a finalizer on
    // delete. Serialized too (concurrency = 1) under the same leader so the
    // refCount list-then-write never races a sibling SharedVolume reconcile.
    //
    // `.watches(ResourceClaim, …)` fans a reference-claim CREATE/DELETE back
    // to the SharedVolume it labels (`apprafter.io/shared-volume`), so
    // `status.refCount` (computed by listing those claims) refreshes promptly
    // instead of only on the 300s requeue. Without it the `volume rm`
    // delete-guard would read a stale refCount=0 and wrongly allow deletion of
    // an in-use volume — a correctness bug, walk-found. The 300s requeue stays
    // as the safety net.
    // Cloned BEFORE controller 2's `run()` takes `ctx` by value.
    let sd_ctx = ctx.clone();
    let sv_claims: Api<ResourceClaim> = Api::all(ctx.client.clone());
    let sv_controller = Controller::new(shared_volumes, watcher::Config::default())
        .with_config(ControllerConfig::default().concurrency(1));
    // Reflector store of the SharedVolume controller, used by the watch
    // mapper to drop fan-outs to a SharedVolume that does NOT exist (an
    // ORPHAN reference-claim labelled `apprafter.io/shared-volume=<gone>`).
    // Without this guard the mapper still emits `ObjectRef(<gone>)`, and the
    // Controller runtime errors `tried to reconcile object SharedVolume/<gone>
    // that was not found in local store` and requeues it forever (30s storm,
    // walk-found). The store is the same reflector the runtime reconciles
    // from, so `store.get(&r).is_some()` is exactly "the runtime can reconcile
    // this" — no extra apiserver call. A SharedVolume that DOES exist always
    // self-reconciles on its own create/300s-requeue, so dropping a fan-out
    // for one not-yet-in-store is at worst a brief refCount-refresh delay (the
    // safety net), never a missed reconcile — the only case fully dropped is
    // the genuinely-orphan ref, which is exactly the storm we kill.
    let sv_store = sv_controller.store();
    let sv_drive = sv_controller
        .watches(sv_claims, watcher::Config::default(), move |claim| {
            shared_volume::shared_volume_refs_in_store(&claim, &sv_store).into_iter()
        })
        .run(
            shared_volume::reconcile_shared_volume_with_deadline,
            shared_volume::error_policy_sv,
            ctx,
        )
        .for_each(|res| async move {
            match res {
                Ok((obj_ref, _)) => debug!(shared_volume = %obj_ref.name, "provisioned"),
                Err(e) => warn!(error = %e, "SharedVolume provision failed"),
            }
        });

    // Controller 3 — SharedDatabase (2.29 / ADR 0066). Same shape as
    // controller 2 and for the same reasons, with one difference worth
    // naming: the watch mapper reads `spec.sharedRef` off the claim rather
    // than a label. `ResourceClaim` is typed here and the field is part of
    // its schema, so a label would be a second copy that can disagree with
    // the first — and `refCount` gates a destructive `db rm`, so it reads the
    // field the provisioner acts on.
    //
    // The store filter is carried over verbatim: an orphan consumer claim
    // whose `sharedRef` names a database that is gone would otherwise make
    // the runtime error and requeue forever. That storm is SharedVolume's
    // walk-found Bug C, and it costs one line not to repeat it.
    let sd_claims: Api<ResourceClaim> = Api::all(sd_ctx.client.clone());
    let sd_controller = Controller::new(shared_databases, watcher::Config::default())
        .with_config(ControllerConfig::default().concurrency(1));
    let sd_store = sd_controller.store();
    let sd_drive = sd_controller
        .watches(sd_claims, watcher::Config::default(), move |claim| {
            shared_database::shared_database_refs_in_store(&claim, &sd_store).into_iter()
        })
        .run(
            shared_database::reconcile_shared_database_with_deadline,
            shared_database::error_policy_sd,
            sd_ctx,
        )
        .for_each(|res| async move {
            match res {
                Ok((obj_ref, _)) => debug!(shared_database = %obj_ref.name, "reconciled"),
                Err(e) => warn!(error = %e, "SharedDatabase reconcile failed"),
            }
        });

    // Drive ALL THREE controllers for the binary's lifetime. `tokio::join!`
    // runs the stream-drive futures concurrently and returns only if all ever
    // complete (the kube-rs `Controller` streams run forever in practice).
    // NOTE: if one stream terminates, `run()` stays pending on the others and
    // the ended controller is NOT restarted — a future improvement would
    // drive each under its own `tokio::spawn` with a restart-on-exit policy.
    tokio::join!(claim_drive, sv_drive, sd_drive);
    info!("ResourceClaimProvisioner streams ended");
    Ok(())
}

/// Spawn the dragonfly ACL re-pin loop (Phase 2.6-5, ADR 0042 §4).
///
/// Per-claim `$N` ACL users are runtime state on a Dragonfly instance —
/// wiped on a pod restart. This loop periodically re-asserts every live
/// ready dragonfly claim's user (idempotent `ACL SETUSER`, password
/// recovered from the claim's connection-Secret DSN) so an app reconnects
/// without `WRONGPASS`/`NOPERM` after the instance churns. Shares the
/// production [`RedisClient`] seam via [`Context::new`], identical to the
/// provisioner + GC controllers. Unlike them it is NOT a kube-rs
/// `Controller` (there is no clean per-object trigger for "the instance
/// restarted"); it is a simple interval task in the same crate.
pub async fn run_acl_reconcile(
    client: Client,
    metrics: Arc<Metrics>,
    acl_dirty: Arc<tokio::sync::Notify>,
) -> Result<(), ReconcileError> {
    let ctx = Arc::new(Context::with_acl_dirty(client, metrics, acl_dirty));
    acl_reconcile::run(ctx).await
}

/// Spawn the shared-backend reaper loop (ADR 0042 §9).
///
/// Deletes a Dragonfly pool instance, or the shared CNPG `Cluster`, once
/// nothing in the cluster can be pointing at it anymore (no live
/// `ResourceClaim` allocated or in-flight onto it, no `RetainedClaim`
/// snapshot naming it — see [`reaper::reap_decision`] for the full veto
/// table). `dwell` is the minimum time a candidate must stay continuously
/// empty before it is reaped; the caller owns any env-var override so this
/// function stays a pure "wire the config in" seam.
///
/// # An interval task, NOT a kube-rs `Controller`
///
/// Same shape as [`run_acl_reconcile`], and for a sharper reason than that
/// loop's: this one deletes. Two independent facts rule out a `Controller`.
///
/// **A destructive sweeper must not own a reflector store.** The predicate
/// this loop drives is a NEGATIVE — "nothing in the cluster references this
/// instance" — so a stale watch cache does not read as "stale", it reads as
/// "empty", and an empty read here means a delete. A `Controller`'s
/// reflector is exactly that stale cache, handed to the one task that must
/// never trust it; a plain LIST on every tick is the only read this
/// predicate can safely be built on.
///
/// **A `Controller` would watch-storm where the CRDs are not served.** Both
/// `dragonflydb.io` and `postgresql.cnpg.io` are cluster-optional — absent
/// on any cluster that has not installed that backend's component. A watch
/// against an unserved GVK retries forever; the sweep's LIST just 404s once
/// per tick and moves on. See [`reaper::run`]'s own doc comment for the
/// full accounting (this wrapper only threads the `Context`).
pub async fn run_reaper(
    client: Client,
    metrics: Arc<Metrics>,
    dwell: std::time::Duration,
) -> Result<(), ReconcileError> {
    let ctx = Arc::new(Context::new(client, metrics));
    reaper::run(ctx, dwell).await
}
