// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The native live-read dispatch adapter (WI-796): which Core read a consumer asked
//! for, the frozen typed answer it gets back, and the one real adapter over this
//! process's own [`Context`].
//!
//! No domain logic lives here: every kind dispatches to Core's own read API
//! (`status::read_with_opener`, `top::read_with`, `platform::read_with` over the
//! shared access), whose report moves back whole —
//! the same frozen report types the IPC layer's `LiveRead` constructors project
//! (D.5-g). The target is always resolved with [`TargetRef::named`] against the store
//! as it is now, never the CLI's active pointer (ADR 0067 §2). Tests inject their own
//! [`Dispatcher`] (a scripted fixture reader); nothing here calls a live cluster in a
//! test.
//!
//! B83 (WI-801): the read kinds share ONE
//! [`ClusterAccess`](apprafter_core::cluster::ClusterAccess) per target and store
//! generation, borrowed from the [`AccessPool`] this adapter holds. Core's own
//! order is untouched — `status` runs
//! [`status::read_with_opener`](apprafter_core::status::read_with_opener), whose
//! opener slot is where the pool's borrow happens (header, a cancel check, the
//! open, a cancel check, the report), and the lease rides through `read_with` as
//! `A`, so the cleartext copy lives exactly while the read is the active one;
//! `top` and `platform` run their own `read_with` over the borrowed access's
//! `kube`. No private kubeconfig copy, no domain/report/health reconstruction:
//! every report still moves back from Core whole. The pool's generations retire
//! through the registry's lock seam ([`Dispatcher::invalidate`], outside every
//! guard); status sampling stays once per read, and the sample itself — the
//! actual instant — rides on the answer, so every coalesced consumer reports
//! the same report and instant (WI-807).

use std::sync::Arc;

use chrono::DateTime;

use apprafter_core::apps::validate::SelectedValidation;
use apprafter_core::apps::{AppListRow, AppListScope, NamedRegistration};
use apprafter_core::cancel::CancellationToken;
use apprafter_core::context::Context;
use apprafter_core::error::{CoreError, CoreResult};
use apprafter_core::platform::PlatformReport;
use apprafter_core::status::StatusReport;
use apprafter_core::target_ref::TargetRef;
use apprafter_core::top::TopRead;
use apprafter_desktop_ipc::{AddSourceManifest, AddSourceRead, ManifestReadUnavailable};

use crate::access_cell::BorrowError;
use crate::access_pool::{AccessLease, AccessPool};

/// Which native read a consumer asked for. The coalescing key's kind half: two
/// consumers of the same target and kind share one read; different kinds of one
/// target are different reads. A kind that carries callers' selectors
/// ([`ReadKind::AppStatus`]) makes those selectors part of this half — two
/// consumers share a run only when they asked for the same thing.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ReadKind {
    /// Core's `status` report for the target.
    Status,
    /// Core's `top` read for the target.
    Top,
    /// Core's `platform status` report for the target.
    Platform,
    /// Core's `app list` registration rows for the target (D.6, WI-1053; WI-1158):
    /// the read's [`AppListScope`] — the AppProject allow-list, the all-projects drop
    /// and the managed-label drop — carried in the kind itself, the identity is the
    /// payload. Only an IDENTICAL scope coalesces onto one run, so a wider browse's
    /// answer can never be served, cached or coalesced into a narrower scope's read
    /// (or the reverse), and an in-flight run for one scope is a different key from a
    /// scope switch's next read. The default scope is the CLI's own default read
    /// (managed registrations in AppProject `apps`) — a caller omitting the scope
    /// selectors reads exactly what it always did.
    Apps {
        /// The canonical list scope this run answers.
        scope: AppListScope,
    },
    /// Core's status read of ONE exact named registration (D.6, WI-1057; WI-1158):
    /// the selected list row's `/metadata/name`, the optional workload pick, AND the
    /// list scope the row was surfaced under, carried in the kind itself as the
    /// structured data the dispatcher runs with — the identity is the payload, never
    /// a mutable last-selected name and never a lossy joined string. Different
    /// registrations, picks or scopes are different reads; only identical selectors
    /// coalesce, and a drill-in always runs under the same visibility its list did.
    AppStatus {
        /// The exact registration name, addressed as the list row carried it.
        registration: String,
        /// The optional workload drill-in pick.
        workload: Option<String>,
        /// The canonical scope the row was surfaced under — the drill-in's own
        /// exact-name/project/label checks and its sibling list run with it.
        scope: AppListScope,
    },
    /// The Add wizard's ONE local source inspection (D.6, WI-1081): the explicitly
    /// chosen folder and its remote name, carried in the kind itself — the identity
    /// is the payload, so only an identical (folder, remote) pair coalesces onto
    /// one run. The read is local: no cluster target is named (the path IS the
    /// coalescing key's target half), no access pool is opened, and Core's two
    /// local reads answer before anything cluster-shaped is asked.
    AddSource {
        /// The user's chosen checkout: an absolute path to an existing directory.
        path: String,
        /// The caller's explicit remote name (the CLI's `--remote`, `origin` by
        /// default): only that remote is asked.
        remote: String,
    },
    /// The Validate door's ONE local read (D.6, WI-1131): the explicitly
    /// selected folder or `.cue` file, carried in the kind itself — the
    /// identity is the payload, so only an identical selection coalesces onto
    /// one run. The read is local, like [`ReadKind::AddSource`]: no cluster
    /// target is named (the path IS the coalescing key's target half), no
    /// access pool is opened, and Core's one local door answers before
    /// anything cluster-shaped is asked.
    Validate {
        /// The user's selected source: an absolute path to an existing folder
        /// or `.cue` file. Exactly this selection, nothing beside it.
        path: String,
    },
    /// The Add form's ONE target-hints read (D.6, WI-1163): the PlatformStack's
    /// default environment and the existing namespace names, over the SAME
    /// live-read lifecycle as every cluster kind — the NAMED TARGET is the
    /// coalescing key's kind half (no payload: two consumers of one target share
    /// one run), the page-owned id cancels it, a lock or a quit closes it, and
    /// Core's typed answer carries each half's honest arm
    /// (declared/unset/denied/unknown) whole. Best-effort BY SHAPE: an
    /// unavailable half is part of the answer, never the command's error, and
    /// the hints ride beside the Add prepare — never as its prerequisite.
    AddHints,
    /// The Approvals tab's ONE MigrationPlans list read (D.7, WI-1180): EVERY plan
    /// in EVERY namespace, every phase — the same read `apprafter migration list`
    /// prints — over the SAME live-read lifecycle as every cluster kind. The
    /// NAMED TARGET is the coalescing key's kind half (no payload: two consumers
    /// of one target share one run), the page-owned id cancels it, a lock or a
    /// quit closes it. Read-only: no decision command exists beside it.
    MigrationPlans,
    /// One exact MigrationPlan's read-only detail read (D.7, WI-1180): the exact
    /// namespace+name the list row carried, carried in the kind itself — the
    /// identity is the payload, so only an identical (namespace, name) address
    /// coalesces onto one run, and one namespace's plan can never be served for
    /// another's. A point GET at that address, never a bare-name search; a
    /// vanished plan is the reached `Missing` answer. Read-only.
    MigrationPlan {
        /// The exact namespace, as the list row carried it.
        namespace: String,
        /// The exact plan name, as the list row carried it.
        name: String,
    },
    /// SharedDatabase inventory (D.8a; all namespaces when `namespace` is `None`).
    DataDbList { namespace: Option<String> },
    /// SharedDatabase exact namespace/name detail (D.8a).
    DataDbStatus { namespace: String, name: String },
    /// SharedVolume inventory (D.8b; all namespaces when `namespace` is `None`).
    DataVolumeList { namespace: Option<String> },
    /// SharedVolume exact namespace/name detail (D.8b).
    DataVolumeStatus { namespace: String, name: String },
    /// SealedSecret inventory (D.8c; all namespaces when `namespace` is `None`).
    DataSecretList { namespace: Option<String> },
    /// SourceCredential inventory in `apprafter-system` (D.8d).
    DataRepoCredsList,
    /// SourceCredential exact name detail in `apprafter-system` (D.8d).
    DataRepoCredsShow { name: String },
    /// Public IPv4/IPv6 + local Cloudflare-origin posture (D.9).
    NetworkIp,
    /// Allowed domains, imported certificates, missing-cert warnings, and firewall posture (D.9).
    NetworkDomains,
    /// Platform egress profile + Git-ownership detection via managedFields (D.9).
    NetworkEgress,
    /// `backup status` report over PlatformStack, Jobs, Pods, and Conditions (D.11).
    BackupStatus,
}

/// One read's typed answer: Core's own report, carried whole — the types the frozen
/// IPC contracts project, never a desktop-side rebuild of them. The two large reports
/// are boxed (clippy's `large_enum_variant`): the answer moves, it never sits in a
/// match arm's stack.
#[derive(Debug, Clone, PartialEq)]
pub enum ReadAnswer {
    /// A `status` read's report, with the actual epoch-milliseconds instant its
    /// one sample was taken at (WI-807): the same sample the adapter handed to
    /// Core for the read, carried whole to every coalesced consumer — never
    /// stamped at receipt, never resampled for a late joiner.
    Status {
        /// Core's own report, moved whole (boxed: the answer moves, it never sits
        /// in a match arm's stack).
        report: Box<StatusReport>,
        /// The very instant (epoch ms) this read was sampled at.
        checked_at: u64,
    },
    /// A `top` read's honest outcome (`Report`, `NoNodeList` or `NoNodes`).
    Top(TopRead),
    /// A `platform status` read's report (`stack` honestly `None` before bootstrap).
    Platform(Box<PlatformReport>),
    /// An `app list` read's registration rows, in the order the cluster listed
    /// them — an empty list included, never a null standing in for it (WI-1053).
    Apps(Vec<AppListRow>),
    /// An `app status` read's whole typed answer (WI-1057): Core's own
    /// [`NamedRegistration`] — `Missing` is a reached answer (the exact get
    /// answered, nothing there), never a transport failure and never a fabricated
    /// empty status.
    AppStatus(NamedRegistration),
    /// The Add wizard's one local source inspection (D.6, WI-1081): the two
    /// core reads' separate answers for the chosen folder — Git beside manifest,
    /// an unrunnable half beside a run one, never folded into each other and
    /// never a cluster answer.
    AddSource(AddSourceRead),
    /// The Validate door's whole typed answer (D.6, WI-1131): Core's own
    /// [`apprafter_core::apps::validate::SelectedValidation`] — `missing`,
    /// `unreadable` with its typed why, `valid` with scope and roster, and
    /// `invalid` with the exact diagnostics, carried verbatim; a cancelled run
    /// or a missing `cue` is never a verdict and never reaches this arm.
    Validate(apprafter_core::apps::validate::SelectedValidation),
    /// The Add form's whole typed hints answer (D.6, WI-1163): Core's own
    /// [`apprafter_core::apps::add_hints::AddHints`] — each half its own
    /// honest arm (declared/unset/denied/unknown), an unavailable half part
    /// of the answer, never the command's error. A cancelled run reaches no
    /// arm: it is the command's cancelled error.
    AddHints(apprafter_core::apps::add_hints::AddHints),
    /// The Approvals list's plan rows (D.7, WI-1180), in the order the cluster
    /// listed them — an empty list included, never a null standing in for it.
    Plans(Vec<apprafter_core::migration::MigrationPlanRow>),
    /// One exact plan's whole typed answer (D.7, WI-1180): Core's own
    /// [`apprafter_core::migration::NamedPlan`] — `Missing` is a reached answer
    /// (the exact get answered, nothing there — a plan pruned between the list
    /// and the drill-in), never a transport failure and never a fabricated
    /// detail. Absent fields inside a found plan stay absent, exactly as the
    /// object carried them.
    Plan(apprafter_core::migration::NamedPlan),
    DataDbList(Vec<apprafter_core::data::db::SharedDatabaseRow>),
    DataDbStatus(apprafter_core::data::db::NamedSharedDatabase),
    DataVolumeList(Vec<apprafter_core::data::volume::SharedVolumeRow>),
    DataVolumeStatus(apprafter_core::data::volume::NamedSharedVolume),
    DataSecretList(Vec<apprafter_core::data::secret::SealedSecretRow>),
    DataRepoCredsList(Vec<apprafter_core::data::repo_creds::SourceCredentialRow>),
    DataRepoCredsShow(apprafter_core::data::repo_creds::NamedSourceCredential),
    NetworkIp(apprafter_core::networking::TargetPublicIpReport),
    NetworkDomains(Box<apprafter_core::networking::NetworkingDomainsReport>),
    NetworkEgress(apprafter_core::networking::EgressStatus),
    BackupStatus(Box<apprafter_core::backup::BackupStatusReport>),
}

/// The dispatch seam the read registry runs reads through: one target's read of one
/// kind, against a cancellation token the registry owns for the run (B79). The
/// error is the dispatcher's own, already shared (`Arc<CoreError>`) — WI-801's
/// coalesced open fails once for all its borrowers, and the identity moves whole.
/// Production wires [`CoreReads`]; a test wires its own fixture reader.
pub trait Dispatcher: Send + Sync + 'static {
    /// The read's answer, or the read's own error — a cancellation included.
    fn read(
        &self,
        target: &str,
        kind: ReadKind,
        cancel: &CancellationToken,
    ) -> Result<ReadAnswer, Arc<CoreError>>;

    /// Retire the dispatcher's shared-access generations gone by (a lock or a quit
    /// closed this one): called by the registry outside every guard. The default is
    /// nothing — a dispatcher without a pool retires nothing.
    fn invalidate(&self) {}
}

/// The real dispatch: Core's own read APIs over the shell's own context — its target
/// store, its runtime dir, its `VaultAccess` (so a locked store answers the way the
/// store answers, never a desktop-side guess). `tools` is the shell's tool search
/// path: the cluster reads never resolve a tool, and the one local read that does
/// (the Add-source inspection, WI-1081) asks `tools` for it on its own worker
/// thread — the same seam the toolchain runs through ([`crate::app::Shell::tool_context`]).
pub struct CoreReads {
    ctx: Context,
    /// The instant a status read reports, sampled once per read, before it (the
    /// sampler's single-sample rule): the shell hands its own clock's epoch
    /// milliseconds — this adapter reads no clock of its own. The exact `u64`
    /// rides on the answer; the WI-712 `DateTime` bridge runs here, in the one
    /// place Core's `read_with_opener` needs the typed instant (WI-807).
    now: Arc<dyn Fn() -> u64 + Send + Sync>,
    /// B83's shared-access pool: one Core `ClusterAccess` per target and generation
    /// for the overlapping reads, opened through Core's own opener on the slot's own
    /// worker, gone with the last active read.
    pool: AccessPool,
    /// The shell's tool search path (WI-1081): `git` and `cue` resolve through it,
    /// on the read's own worker thread — never the process `PATH`, never an
    /// environment read of the read's own.
    tools: crate::env::ToolSearchPath,
}

impl CoreReads {
    /// The adapter over `ctx`, with `now` the epoch-milliseconds instant source
    /// for status reads. No tool search path: the mounted fixture harnesses build
    /// this form, and its Add-source inspection honestly answers every tool as
    /// unavailable rather than touching the process environment.
    pub fn new(ctx: Context, now: Arc<dyn Fn() -> u64 + Send + Sync>) -> Self {
        CoreReads::with_tools(
            ctx,
            now,
            crate::env::ToolSearchPath::known(
                Default::default(),
                apprafter_core::PathSource::Explicit,
            ),
        )
    }

    /// [`Self::new`], with the shell's tool search path — the production
    /// constructor (WI-1081): the local source inspection resolves `git` and
    /// `cue` through it, on the read's own worker thread, the way the
    /// toolchain resolves them ([`crate::app::Shell::tool_context`]).
    pub fn with_tools(
        ctx: Context,
        now: Arc<dyn Fn() -> u64 + Send + Sync>,
        tools: crate::env::ToolSearchPath,
    ) -> Self {
        CoreReads {
            pool: AccessPool::new(ctx.clone()),
            ctx,
            now,
            tools,
        }
    }

    /// The Add wizard's one local source inspection (D.6, WI-1081): Core's own
    /// `checkout_source` and `read_selected_manifest` over this process's
    /// context — the explicitly chosen folder, never the process cwd; no named
    /// target, no shared-access open, no cluster anywhere. `cancel` is the
    /// registry run's own token: a trip in either read is the read's
    /// `Cancelled`, and it retires the whole answer.
    ///
    /// The halves move separately: a git that cannot run is the Git half's own
    /// typed `unavailable`, and a manifest read that cannot run at all (a
    /// missing `cue`, an unusable selection, an unusable folder) is the
    /// manifest half's own typed `unavailable` — neither erases the other
    /// half's observed facts. Only a cancelled read refuses the whole answer.
    fn add_source(
        &self,
        path: &str,
        remote: &str,
        cancel: &CancellationToken,
    ) -> CoreResult<AddSourceRead> {
        // The tools are the shell's search path, asked on this read's own worker
        // thread — the same wait the toolchain's context makes (at most the
        // path probe's bound), never the process environment of this read.
        let (search_path, source) = self.tools.get();
        let ctx = self.ctx.clone().with_tool_search_path(search_path, source);
        let checkout = std::path::Path::new(path);
        let git = apprafter_core::apps::source::checkout_source(
            &ctx,
            checkout,
            remote,
            apprafter_core::apps::source::GIT_READ_TIMEOUT,
            cancel,
        )?;
        let manifest = manifest_half(
            apprafter_core::apps::manifest_source::read_selected_manifest(&ctx, cancel, checkout),
        )?;
        Ok(AddSourceRead { git, manifest })
    }

    /// The Validate door's one local read (D.6, WI-1131): Core's own
    /// `validate_selected` over this process's context — the explicitly
    /// selected folder or `.cue` file, never the process cwd; no named
    /// target, no shared-access open, no cluster anywhere, and nothing
    /// written outside the door's own self-removing scratch. `cancel` is the
    /// registry run's own token: a trip in any cue child is the read's
    /// `Cancelled`, and it retires the whole answer — a cancelled run and a
    /// missing `cue` are the door's `Err`, never a verdict.
    fn validate(&self, path: &str, cancel: &CancellationToken) -> CoreResult<SelectedValidation> {
        // The tools are the shell's search path, asked on this read's own
        // worker thread — the same seam the Add-source inspection and the
        // toolchain use, never the process environment of this read.
        let (search_path, source) = self.tools.get();
        let ctx = self.ctx.clone().with_tool_search_path(search_path, source);
        let selected = std::path::Path::new(path);
        apprafter_core::apps::validate::validate_selected(&ctx, cancel, selected)
    }

    /// The target's shared access for this read: one coalesced open, this caller's
    /// own cancellation honored. Success and failure coalesce alike — what this
    /// caller drove nothing of, it answers with the shared error whole
    /// (`Arc<CoreError>`, never cloned or rebuilt); a lost worker is the read
    /// failing to run, and says so; a closed generation answers its own
    /// cancellation (the lock seam has already closed the world the read would
    /// answer in).
    pub(crate) fn shared_access(&self, target: &str, cancel: &CancellationToken) -> SharedAccess {
        match self.pool.access(target, cancel) {
            Ok(lease) => Ok(lease),
            Err(BorrowError::Failed(shared)) => Err(shared),
            Err(BorrowError::Lost) => {
                // Not a cluster answer and not a cancellation: the read failed to
                // run. Re-raising here routes it through the run's own
                // catch-unwind into `Outcome::Failed`, the one channel that never
                // shows a fabricated report.
                panic!("the shared open's worker was lost — the read failed to run");
            }
            Err(BorrowError::Cancelled) => Err(Arc::new(CoreError::Cancelled)),
        }
    }
}

/// The shared borrow or the shared error, as the caller holds it.
type SharedAccess = Result<AccessLease, Arc<CoreError>>;

/// The manifest read's `Err`, kept apart as the half's own unavailable why —
/// never a verdict about the manifest, never the other half's eraser. A cancel
/// is never a why: it retires the whole answer. Anything outside the read's
/// own three refusals stays the whole read's error, never a mislabeled half.
fn manifest_half(
    result: CoreResult<apprafter_core::apps::manifest_source::SelectedManifestRead>,
) -> CoreResult<AddSourceManifest> {
    match result {
        Ok(read) => Ok(AddSourceManifest::Read(read)),
        Err(CoreError::Cancelled) => Err(CoreError::Cancelled),
        Err(CoreError::Cli(cli_core::CliError::CueNotFound)) => Ok(AddSourceManifest::Unavailable(
            ManifestReadUnavailable::NoCue,
        )),
        Err(CoreError::Cli(cli_core::CliError::Io(_))) => Ok(AddSourceManifest::Unavailable(
            ManifestReadUnavailable::UnreadableFolder,
        )),
        Err(CoreError::Cli(cli_core::CliError::Other(_))) => Ok(AddSourceManifest::Unavailable(
            ManifestReadUnavailable::InvalidSelection,
        )),
        Err(other) => Err(other),
    }
}

impl Dispatcher for CoreReads {
    fn read(
        &self,
        target: &str,
        kind: ReadKind,
        cancel: &CancellationToken,
    ) -> Result<ReadAnswer, Arc<CoreError>> {
        // The Add-source inspection runs FIRST and wholly local: the explicitly
        // chosen folder is the coalescing key's target half, never a store target
        // — no named-target guard, no shared-access open, no cluster reach. Core's
        // own two local reads answer here, before anything cluster-shaped runs.
        if let ReadKind::AddSource { path, remote } = kind {
            return self
                .add_source(&path, &remote, cancel)
                .map(ReadAnswer::AddSource)
                .map_err(Arc::new);
        }
        // The Validate door (WI-1131) runs beside it, wholly local: the explicitly
        // selected folder or `.cue` file is the coalescing key's target half — the
        // same no-target, no-pool, no-cluster order as the inspection above, with
        // the door's whole typed verdict moving back.
        if let ReadKind::Validate { path } = kind {
            return self
                .validate(&path, cancel)
                .map(ReadAnswer::Validate)
                .map_err(Arc::new);
        }
        // The named-target guard, for every cluster kind, before anything else
        // runs: the target must exist in the store now, and a vanished one is
        // Core's own `TargetNotFound` naming what is available. The pool never
        // opens for a target the store does not contain.
        let target = TargetRef::named(&self.ctx, target).map_err(Arc::new)?;
        match kind {
            ReadKind::Status => {
                // One sample before the read (the sampler's single-sample rule).
                // The exact instant rides on the answer; Core receives the WI-712
                // bridge's `DateTime` of that same sample — the shell's clock, no
                // second sample, no truncation of the carried `u64`.
                let checked_at = (self.now)();
                let now = DateTime::from_timestamp_millis(i64::try_from(checked_at).unwrap_or(0))
                    .unwrap_or_default();
                // Core's own order (B83/WI-799): header, a cancel check, the open —
                // here the pool's shared borrow, inside the opener slot — a cancel
                // check, the report. The lease rides in `A` through `read_with`, so
                // the copy lives exactly while this read is the active one; a
                // failed coalesced open degrades through `Borrow<CoreError>` whole.
                apprafter_core::status::read_with_opener(
                    &self.ctx,
                    &target,
                    now,
                    cancel,
                    |_, target: &TargetRef, cancel| self.shared_access(target.name(), cancel),
                )
                .map(|report| ReadAnswer::Status {
                    report: Box::new(report),
                    checked_at,
                })
                .map_err(Arc::new)
            }
            ReadKind::Top => {
                let lease = self.shared_access(target.name(), cancel)?;
                apprafter_core::top::read_with(lease.kube(), cancel)
                    .map(ReadAnswer::Top)
                    .map_err(Arc::new)
            }
            ReadKind::Platform => {
                let lease = self.shared_access(target.name(), cancel)?;
                apprafter_core::platform::read_with(lease.kube(), cancel)
                    .map(|report| ReadAnswer::Platform(Box::new(report)))
                    .map_err(Arc::new)
            }
            // The Add form's hints (WI-1163): the same borrowed-kube order as `top`
            // and `platform` — one named-target guard, one shared access, Core's one
            // typed read whose answer carries each half's honest arm whole. A cluster
            // that cannot be read is IN the answer (`unknown`/`denied` halves), never
            // this arm's error; only a cancel is.
            ReadKind::AddHints => {
                let lease = self.shared_access(target.name(), cancel)?;
                apprafter_core::apps::add_hints::read_with(lease.kube(), cancel)
                    .map(ReadAnswer::AddHints)
                    .map_err(Arc::new)
            }
            ReadKind::Apps { scope } => {
                let lease = self.shared_access(target.name(), cancel)?;
                // The scope's own query (WI-1158): [`AppListScope::read`] asks exactly
                // the list the scope's selectors name — the same borrowed-kube order
                // as `top` and `platform`, no second read, nothing but this list. The
                // scope rode in the kind, so this run's identity is exactly it.
                scope
                    .read(lease.kube(), cancel)
                    .map(ReadAnswer::Apps)
                    .map_err(Arc::new)
            }
            ReadKind::AppStatus {
                registration,
                workload,
                scope,
            } => {
                // The selectors rode in the kind (WI-1057; WI-1158): this run's identity
                // is exactly them, so Core is asked for the registration under the SAME
                // visibility its list was read with — the same borrowed-kube order, the
                // whole typed answer (`Missing` included).
                let lease = self.shared_access(target.name(), cancel)?;
                scope
                    .registration_status(lease.kube(), &registration, workload.as_deref(), cancel)
                    .map(ReadAnswer::AppStatus)
                    .map_err(Arc::new)
            }
            // The Approvals list (D.7, WI-1180): the same borrowed-kube order as every
            // cluster kind — one named-target guard, one shared access, Core's one
            // all-namespace list, every phase included.
            ReadKind::MigrationPlans => {
                let lease = self.shared_access(target.name(), cancel)?;
                apprafter_core::migration::list_with(lease.kube(), cancel)
                    .map(|plans| ReadAnswer::Plans(plans.plans))
                    .map_err(Arc::new)
            }
            // One exact plan (D.7, WI-1180): the address rode in the kind, so this
            // run's identity is exactly it — Core is asked with a point GET at that
            // exact namespace+name, the whole typed answer (`Missing` included), the
            // same borrowed-kube order.
            ReadKind::MigrationPlan { namespace, name } => {
                let lease = self.shared_access(target.name(), cancel)?;
                apprafter_core::migration::read_plan_with(lease.kube(), &namespace, &name, cancel)
                    .map(ReadAnswer::Plan)
                    .map_err(Arc::new)
            }
            ReadKind::DataDbList { namespace } => {
                let lease = self.shared_access(target.name(), cancel)?;
                apprafter_core::data::db::list_in_namespace_with(
                    lease.kube(),
                    namespace.as_deref(),
                    cancel,
                )
                .map(ReadAnswer::DataDbList)
                .map_err(Arc::new)
            }
            ReadKind::DataDbStatus { namespace, name } => {
                let lease = self.shared_access(target.name(), cancel)?;
                apprafter_core::data::db::status_with(lease.kube(), &namespace, &name, cancel)
                    .map(ReadAnswer::DataDbStatus)
                    .map_err(Arc::new)
            }
            ReadKind::DataVolumeList { namespace } => {
                let lease = self.shared_access(target.name(), cancel)?;
                apprafter_core::data::volume::list_in_namespace_with(
                    lease.kube(),
                    namespace.as_deref(),
                    cancel,
                )
                .map(ReadAnswer::DataVolumeList)
                .map_err(Arc::new)
            }
            ReadKind::DataVolumeStatus { namespace, name } => {
                let lease = self.shared_access(target.name(), cancel)?;
                apprafter_core::data::volume::status_with(lease.kube(), &namespace, &name, cancel)
                    .map(ReadAnswer::DataVolumeStatus)
                    .map_err(Arc::new)
            }
            ReadKind::DataSecretList { namespace } => {
                let lease = self.shared_access(target.name(), cancel)?;
                match namespace.as_deref() {
                    Some(ns) => apprafter_core::data::secret::list_in_namespace_with(
                        lease.kube(),
                        ns,
                        cancel,
                    ),
                    None => apprafter_core::data::secret::list_with(lease.kube(), cancel),
                }
                .map(ReadAnswer::DataSecretList)
                .map_err(Arc::new)
            }
            ReadKind::DataRepoCredsList => {
                let lease = self.shared_access(target.name(), cancel)?;
                apprafter_core::data::repo_creds::list_with(lease.kube(), cancel)
                    .map(ReadAnswer::DataRepoCredsList)
                    .map_err(Arc::new)
            }
            ReadKind::DataRepoCredsShow { name } => {
                let lease = self.shared_access(target.name(), cancel)?;
                apprafter_core::data::repo_creds::show_with(lease.kube(), &name, cancel)
                    .map(ReadAnswer::DataRepoCredsShow)
                    .map_err(Arc::new)
            }
            ReadKind::NetworkIp => {
                apprafter_core::networking::public_ip_read(&self.ctx, &target, cancel)
                    .map(ReadAnswer::NetworkIp)
                    .map_err(Arc::new)
            }
            ReadKind::NetworkDomains => {
                let checked_at = (self.now)();
                let now = DateTime::from_timestamp_millis(i64::try_from(checked_at).unwrap_or(0))
                    .unwrap_or_default();
                let local_cf =
                    apprafter_core::networking::firewall::local_cloudflare_origin_setting(
                        &self.ctx, &target,
                    )
                    .map_err(Arc::new)?;
                let lease = self.shared_access(target.name(), cancel)?;
                apprafter_core::networking::list_with(lease.kube(), local_cf, now, cancel)
                    .map(|report| ReadAnswer::NetworkDomains(Box::new(report)))
                    .map_err(Arc::new)
            }
            ReadKind::NetworkEgress => {
                let lease = self.shared_access(target.name(), cancel)?;
                apprafter_core::networking::show_with(lease.kube(), cancel)
                    .map(ReadAnswer::NetworkEgress)
                    .map_err(Arc::new)
            }
            ReadKind::BackupStatus => {
                let lease = self.shared_access(target.name(), cancel)?;
                apprafter_core::backup::status_with(lease.kube(), cancel)
                    .map(|report| ReadAnswer::BackupStatus(Box::new(report)))
                    .map_err(Arc::new)
            }
            // Unreachable: the Add-source inspection (WI-1081) and the Validate
            // door (WI-1131) answered above, wholly local, before any cluster
            // access. The arms keep the match total without inventing an answer
            // or opening anything.
            ReadKind::AddSource { .. } | ReadKind::Validate { .. } => {
                Err(Arc::new(CoreError::from(cli_core::CliError::Other(
                    "the local source inspection never reaches the cluster dispatcher".into(),
                ))))
            }
        }
    }

    fn invalidate(&self) {
        self.pool.invalidate();
    }
}
