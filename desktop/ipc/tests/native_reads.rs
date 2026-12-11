// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! WI-796: the native live-read registry, its coalescing and cancellation, and the
//! lock seam — proven from outside the desktop crate, over the mounted production
//! leaves and Core's own owned report fixtures. No live cluster, no store, no wall
//! clock: every read runs a scripted fixture dispatcher, every wait ends on the
//! answer, the trip or the close, and the only time limit anywhere is the generous
//! hang guard (GOTCHA-332, B85's deadlock detector).
//!
//! Mounted whole, publicly, the same way the accepted harnesses mount their leaves
//! (GOTCHA-524: a public mount keeps every mounted `pub` item live, so no lint is
//! suppressed anywhere):
//! - [`read_runtime`] — the underlying run: one worker, one shared answer, the close.
//! - [`read_registry`] — the shared table: interests, coalescing, the lock seam.
//! - [`reads`] — the dispatch adapter: [`CoreReads`], the real Core read APIs.
//! - [`access_cell`] / [`shared_access`] — the shared access its adapter borrows
//!   through (WI-801); mounted so `reads` compiles, its algorithm proven in
//!   `native_shared_access.rs`.
//!
//! What the tests prove, one line each:
//! - two consumers of one target and kind share one underlying read and its answer;
//! - cancelling one consumer's interest leaves the read and the other consumer alive;
//! - the last interest going ends the underlying read (its token trips);
//! - a lock closes admission and the racing read drops its materialized copy (B84's
//!   desktop half, proxied by the fixture's own marker);
//! - an answer made after the lock never reaches a consumer (the late-result discard);
//! - the vault's missing-key shape — a callback that locks from the reading thread —
//!   re-enters the lock seam without a deadlock (B85);
//! - kinds do not coalesce across, and joining after the answer shares it;
//! - the real adapter names its target against the store for all three kinds, before
//!   anything else runs;
//! - an app status read's registration and workload pick ARE the kind (WI-1057):
//!   identical selectors share one run and its answer; differing registrations or
//!   picks on one target run as separate overlapped reads and never exchange
//!   answers; cancelling one consumer of a shared app status run leaves the other
//!   and its read alive.

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::sync::mpsc::channel;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, PoisonError};
use std::thread;
use std::time::Duration;

use apprafter_core::apps::source::{CheckoutSource, SourceUnavailable};
use apprafter_core::apps::{
    AppListRow, AppListScope, Health, NamedRegistration, RegistrationStatus,
};
use apprafter_core::cancel::CancellationToken;
use apprafter_core::context::Context;
use apprafter_core::error::CoreError;
use apprafter_core::fixtures::report as fixture_report;
use apprafter_core::fixtures::report::{
    fixed_now, PlatformCase, StatusCase, TopCase, FIXED_EPOCH_MS,
};
use apprafter_desktop_ipc::{AddSourceManifest, AddSourceRead, ManifestReadUnavailable};
use tempfile::TempDir;

#[path = "../../src-tauri/src/access_cell.rs"]
pub mod access_cell;
#[path = "../../src-tauri/src/access_pool.rs"]
pub mod access_pool;
#[path = "../../src-tauri/src/read_admission.rs"]
pub mod read_admission;
#[path = "../../src-tauri/src/read_interest.rs"]
pub mod read_interest;
#[path = "../../src-tauri/src/read_registry.rs"]
pub mod read_registry;
#[path = "../../src-tauri/src/read_runtime.rs"]
pub mod read_runtime;
// The tool-path seam the mounted `reads.rs` consumes (`crate::env`, WI-1081): the
// real production type lives in the desktop crate's process-environment module; this
// fixture is its exact two-value contract, reading no environment.
#[path = "support/env_fixture.rs"]
pub mod env;
#[path = "../../src-tauri/src/reads.rs"]
pub mod reads;
#[path = "../../src-tauri/src/shared_access.rs"]
pub mod shared_access;
#[path = "../../src-tauri/src/shared_access_worker.rs"]
pub mod shared_access_worker;

use read_interest::Interest;
use read_registry::{JoinError, Registry};
use read_runtime::{Answer, Outcome, HANG_GUARD};
use reads::{CoreReads, Dispatcher, ReadAnswer, ReadKind};

/// The registry's wait guard, named once for the fixture timeouts: how long any
/// fixture may wait before it decides the run is deadlocked and says so. Generous,
/// and the only clock in this file.
const GUARD: Duration = HANG_GUARD;

/// How long a fixture polls a filesystem-shaped condition before it decides the run
/// is deadlocked and says so. Generous, and still no clock decides a pass.
const POLL_STRIKES: u32 = 4_000;

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Poll a condition on a short sleep, with the generous deadlock guard: the condition
/// decides, the guard only names a stuck run.
fn await_condition(what: &str, mut ready: impl FnMut() -> bool) {
    let mut strikes = 0;
    while !ready() {
        std::thread::park_timeout(Duration::from_millis(5));
        strikes += 1;
        assert!(strikes < POLL_STRIKES, "{what} — deadlock?");
    }
}

/// The fixture answers: Core's own owned report fixtures, one per kind, always equal
/// for the same kind — what two consumers of one read must both receive.
fn answer_of(kind: ReadKind) -> ReadAnswer {
    match kind {
        ReadKind::Status => {
            let mut report =
                fixture_report::status(StatusCase::Healthy, fixed_now()).expect("a fixture report");
            report.target.name = "prod".into(); // The target this harness requests.
            ReadAnswer::Status {
                report: Box::new(report),
                checked_at: FIXED_EPOCH_MS,
            }
        }
        ReadKind::Top => {
            ReadAnswer::Top(fixture_report::top(TopCase::NoNodes).expect("a fixture read"))
        }
        ReadKind::Platform => ReadAnswer::Platform(Box::new(
            fixture_report::platform(PlatformCase::Stack, fixed_now()).expect("a fixture report"),
        )),
        ReadKind::Apps { scope: _ } => ReadAnswer::Apps(Vec::new()),
        // A Missing answer IS a reached answer (WI-1057): the exact get answered,
        // nothing there. The selectors' own echo lives in the dedicated tests'
        // fixture; this shared one only needs one honest answer per call.
        ReadKind::AppStatus { .. } => ReadAnswer::AppStatus(NamedRegistration::Missing),
        // The Add-source inspection's honest no-read answer (WI-1081): `git`
        // unavailable beside the manifest half's missing tool — two typed
        // unavailability facts, always equal for the same kind, and never a
        // fabricated suggestion. This shared fixture never inspects a checkout;
        // the inspection's own behavior is the native shell's suite.
        ReadKind::AddSource { .. } => ReadAnswer::AddSource(AddSourceRead {
            git: CheckoutSource::Unavailable(SourceUnavailable::NoGit),
            manifest: AddSourceManifest::Unavailable(ManifestReadUnavailable::NoCue),
        }),
        // The Validate door's honest no-verdict answer (WI-1131): a folder that
        // holds nothing manifest-like, always equal for the same kind. This
        // shared fixture never evaluates a bundle; the door's own behavior is
        // the native shell's suite.
        ReadKind::Validate { .. } => {
            ReadAnswer::Validate(apprafter_core::apps::validate::SelectedValidation::Missing)
        }
        // The Add form's hints' honest no-fact answer (WI-1163): no cluster is
        // reachable in this shared fixture, so neither half claims a fact — both
        // `unknown`, always equal for the same kind, never a fabricated suggestion.
        // The form's own behavior is the native shell's suite.
        ReadKind::AddHints => ReadAnswer::AddHints(apprafter_core::apps::add_hints::AddHints {
            default_environment: apprafter_core::apps::add_hints::DefaultEnvironmentHint::Unknown,
            namespaces: apprafter_core::apps::add_hints::NamespaceHint::Unknown,
        }),
        // The Approvals list's honest empty answer (D.7, WI-1180): the cluster
        // answered, no plans — `[]`, never null, always equal for the kind. The
        // list's behavior is the native shell's suite.
        ReadKind::MigrationPlans => ReadAnswer::Plans(Vec::new()),
        // One exact plan's honest no-plan answer (D.7, WI-1180): the exact get
        // answered, nothing there — `Missing` is a reached answer, always equal
        // for the kind. The drill-in's identity and its echo are the dedicated
        // tests'.
        ReadKind::MigrationPlan { .. } => {
            ReadAnswer::Plan(apprafter_core::migration::NamedPlan::Missing)
        }
        ReadKind::DataDbList { .. } => ReadAnswer::DataDbList(Vec::new()),
        ReadKind::DataDbStatus { .. } => {
            ReadAnswer::DataDbStatus(apprafter_core::data::db::NamedSharedDatabase::Missing)
        }
        ReadKind::DataVolumeList { .. } => ReadAnswer::DataVolumeList(Vec::new()),
        ReadKind::DataVolumeStatus { .. } => {
            ReadAnswer::DataVolumeStatus(apprafter_core::data::volume::NamedSharedVolume::Missing)
        }
        ReadKind::DataSecretList { .. } => ReadAnswer::DataSecretList(Vec::new()),
        ReadKind::DataRepoCredsList => ReadAnswer::DataRepoCredsList(Vec::new()),
        ReadKind::DataRepoCredsShow { .. } => ReadAnswer::DataRepoCredsShow(
            apprafter_core::data::repo_creds::NamedSourceCredential::Missing,
        ),
        ReadKind::NetworkIp => {
            ReadAnswer::NetworkIp(apprafter_core::networking::TargetPublicIpReport {
                local_cloudflare_origin: false,
                state: apprafter_core::networking::TargetPublicIpState::NotProvisioned,
            })
        }
        ReadKind::NetworkDomains => ReadAnswer::NetworkDomains(Box::new(
            apprafter_core::networking::NetworkingDomainsReport {
                platform_stack_missing: false,
                domains: Vec::new(),
                certs: Vec::new(),
                missing_certs: Vec::new(),
                firewall: apprafter_core::networking::FirewallPosture {
                    local_enabled: false,
                    cluster_recorded: None,
                },
            },
        )),
        ReadKind::NetworkEgress => {
            ReadAnswer::NetworkEgress(apprafter_core::networking::EgressStatus {
                platform_stack_missing: false,
                profile: apprafter_core::networking::EgressProfile::Internet,
                explicit: false,
                git_managed: false,
            })
        }
        ReadKind::BackupStatus => {
            ReadAnswer::BackupStatus(Box::new(apprafter_core::backup::BackupStatusReport {
                configured: false,
                enabled: false,
                config: None,
                last_backup_job: None,
                last_check_job: None,
                active_job_name: None,
                runner_status: None,
                last_external_prune: None,
                healthy_condition: None,
                retention_condition: None,
                cluster_uid: None,
            }))
        }
    }
}

/// What one scripted read recorded, for the tests' event waits.
#[derive(Default)]
struct Script {
    calls: Mutex<Vec<(String, ReadKind)>>,
    wake: Condvar,
}

impl Script {
    fn record(&self, target: &str, kind: ReadKind) {
        let mut calls = lock(&self.calls);
        calls.push((target.to_string(), kind));
        self.wake.notify_all();
    }

    /// Wait until `n` calls are recorded. The count decides; the guard only catches a
    /// deadlocked worker.
    fn await_calls(&self, n: usize) {
        let mut calls = lock(&self.calls);
        let mut strikes = 0;
        while calls.len() < n {
            let (guard, timeout) = self
                .wake
                .wait_timeout(calls, GUARD)
                .unwrap_or_else(PoisonError::into_inner);
            calls = guard;
            if timeout.timed_out() {
                strikes += 1;
                assert!(
                    strikes < 2,
                    "the read's worker never recorded its call — deadlock?"
                );
            } else {
                strikes = 0;
            }
        }
    }

    fn count(&self) -> usize {
        lock(&self.calls).len()
    }
}

/// A test's release gate: the scripted read blocks on it until the test opens it, or
/// the run's cancellation lands first — whichever happens is what the test waits for.
/// The test holds its own handle from the start. A trip wakes the gate (its callback
/// notifies from the tripping thread), so a cancellation lands as an event, never
/// after the guard's clock.
struct Gate {
    open: Mutex<bool>,
    wake: Arc<Condvar>,
}

impl Gate {
    fn closed() -> Arc<Self> {
        Arc::new(Gate {
            open: Mutex::new(false),
            wake: Arc::new(Condvar::new()),
        })
    }

    fn open(&self) {
        *lock(&self.open) = true;
        self.wake.notify_all();
    }

    /// Block until the gate opens or the token trips; `true` once the gate opened.
    fn wait_open(&self, cancel: &CancellationToken) -> bool {
        let mut open = lock(&self.open);
        let _trip_wake = cancel.on_cancel({
            let wake = Arc::clone(&self.wake);
            move || wake.notify_all()
        });
        let mut strikes = 0;
        while !*open && !cancel.is_cancelled() {
            let (guard, timeout) = self
                .wake
                .wait_timeout(open, GUARD)
                .unwrap_or_else(PoisonError::into_inner);
            open = guard;
            if timeout.timed_out() {
                strikes += 1;
                assert!(
                    strikes < 2,
                    "the read's gate never opened and its token never tripped — deadlock?"
                );
            } else {
                strikes = 0;
            }
        }
        *open
    }
}

/// The scripted dispatcher: records each call, honors the test's gate, and can
/// materialize a stand-in kubeconfig marker the way Core's open would — written
/// before the wait, dropped when a cancellation lands after it (B84's shape).
struct Scripted {
    script: Arc<Script>,
    gate: Option<Arc<Gate>>,
    /// The stand-in kubeconfig marker's own path, with the flag that says it landed.
    materialize: Option<(PathBuf, Arc<AtomicBool>)>,
    /// Set once the read saw its own cancellation, for the test's event wait.
    saw_cancel: Arc<AtomicBool>,
    /// Whether the reenter hook already fired (once per fixture).
    reentered: AtomicBool,
    /// The lock seam, re-entered from the reading thread (the missing-key shape):
    /// the registry is set into this slot once it exists, and the read closes its
    /// admission itself — once, on its first call only.
    reenter: Option<Arc<OnceLock<Arc<Registry>>>>,
    /// A read that finishes despite its cancellation — the late-answer case.
    ignore_cancel: bool,
}

impl Scripted {
    fn marker(dir: &std::path::Path) -> PathBuf {
        dir.join("materialized-kubeconfig.yaml")
    }
}

impl Dispatcher for Scripted {
    fn read(
        &self,
        target: &str,
        kind: ReadKind,
        cancel: &CancellationToken,
    ) -> Result<ReadAnswer, Arc<CoreError>> {
        self.script.record(target, kind.clone());
        // The trip itself is the event the tests wait for: registered as a callback,
        // it runs on the tripping thread inside `cancel`, so a flag set here is set
        // before whoever tripped the token can return.
        let tripped = Arc::clone(&self.saw_cancel);
        let _trip = cancel.on_cancel(move || tripped.store(true, SeqCst));
        if let Some((marker, written)) = &self.materialize {
            fs::write(marker, b"kubeconfig: stand-in\n").expect("the stand-in marker writes");
            written.store(true, SeqCst);
        }
        if let Some(gate) = &self.gate {
            gate.wait_open(cancel);
        }
        let cancelled = cancel.is_cancelled();
        self.saw_cancel.store(cancelled, SeqCst);
        if let (true, Some((marker, _))) = (cancelled, &self.materialize) {
            // B84's shape: the copy a cancel raced is removed at once.
            let _ = fs::remove_file(marker);
        }
        if cancelled && !self.ignore_cancel {
            return Err(Arc::new(CoreError::Cancelled));
        }
        if let Some(slot) = &self.reenter {
            // The missing-key hook's shape: the reading thread itself locks — on this
            // read only, so the fresh generation's read answers like any other.
            if let Some(registry) = slot.get() {
                if !self.reentered.swap(true, SeqCst) {
                    registry.pause_and_cancel();
                }
            }
        }
        Ok(answer_of(kind))
    }
}

/// A dispatcher over `script` with every extra behavior off: its calls answer at once.
fn immediate(script: Arc<Script>) -> Arc<dyn Dispatcher> {
    Arc::new(Scripted {
        script,
        gate: None,
        materialize: None,
        saw_cancel: Arc::new(AtomicBool::new(false)),
        reentered: AtomicBool::new(false),
        reenter: None,
        ignore_cancel: false,
    })
}

/// A registry over `script`'s immediate dispatcher.
fn bare_registry(script: Arc<Script>) -> Arc<Registry> {
    Registry::new(immediate(script))
}

/// The one honest wording for "the consumer got no answer": a lock's consumer may see
/// its own cancellation or the run's close, never a report made after the lock.
fn assert_no_report(answer: Answer, where_: &str) {
    match answer {
        Answer::Made(Outcome::Made(Ok(report))) => {
            panic!("{where_}: an answer made after the lock reached a consumer: {report:?}")
        }
        Answer::Made(Outcome::Made(Err(e))) => {
            panic!("{where_}: the closed run's error reached a consumer: {e}")
        }
        Answer::Made(Outcome::Failed(text)) => {
            panic!("{where_}: the closed run's failure reached a consumer: {text}")
        }
        Answer::Made(Outcome::Gone) => {
            panic!("{where_}: the interest's own going reached it as an answer")
        }
        Answer::Cancelled | Answer::Discarded => {}
    }
}

/// A gated dispatcher over `script`, with its gate returned beside it.
fn gated(script: Arc<Script>) -> (Arc<dyn Dispatcher>, Arc<Gate>) {
    let gate = Gate::closed();
    let dispatcher = Arc::new(Scripted {
        script,
        gate: Some(Arc::clone(&gate)),
        materialize: None,
        saw_cancel: Arc::new(AtomicBool::new(false)),
        reentered: AtomicBool::new(false),
        reenter: None,
        ignore_cancel: false,
    });
    (dispatcher, gate)
}

// --- WI-1057: the app status read's selectors are part of the coalescing key.

/// The app-status echo fixture: every `AppStatus` read answers `Found`, carrying
/// the asked registration's own name in its row — so a test can tell WHICH
/// selector's run answered and prove a consumer never receives another selector's
/// report. Calls are recorded, gated, and honor cancellation like [`Scripted`]'s.
struct Echo {
    script: Arc<Script>,
    gate: Arc<Gate>,
}

impl Dispatcher for Echo {
    fn read(
        &self,
        target: &str,
        kind: ReadKind,
        cancel: &CancellationToken,
    ) -> Result<ReadAnswer, Arc<CoreError>> {
        self.script.record(target, kind.clone());
        self.gate.wait_open(cancel);
        if cancel.is_cancelled() {
            return Err(Arc::new(CoreError::Cancelled));
        }
        match kind {
            ReadKind::AppStatus { registration, .. } => {
                Ok(ReadAnswer::AppStatus(NamedRegistration::Found {
                    status: Box::new(echo_status(&registration)),
                }))
            }
            // The exact plan's echo (D.7, WI-1180): the asked namespace and name
            // ARE the detail's identity, so a test can tell WHICH address's run
            // answered and prove a consumer never receives another address's plan.
            ReadKind::MigrationPlan { namespace, name } => Ok(ReadAnswer::Plan(
                apprafter_core::migration::NamedPlan::Found {
                    detail: Box::new(echo_plan(&namespace, &name)),
                },
            )),
            other => Ok(answer_of(other)),
        }
    }
}

/// One registration's echo answer: the registration's own name is the row's
/// (`Missing` never arises here — the point is which selector's report a
/// consumer received). Everything else is unpinned and read from nowhere.
fn echo_status(registration: &str) -> RegistrationStatus {
    RegistrationStatus {
        row: AppListRow {
            name: Some(registration.to_string()),
            env: None,
            destination_namespace: None,
            workloads: None,
            repo: None,
            sync: None,
            health: Health::Registration { status: None },
            argo_health: None,
        },
        application: Some(registration.to_string()),
        // WI-1158: the echo's row answers to the default visibility — a found echo is
        // the eligible fact unless a test overrides it, and the field is part of the
        // answer's identity.
        operations_eligible: true,
        workloads: Vec::new(),
        siblings: apprafter_core::apps::SiblingFacts::Unlabelled,
        // The echo carries none of the WI-1120 readback facts — the literals stay the
        // old answer's shape, absent facts unavailable. The bundle overview (WI-1161)
        // is the same: absent, never a summary that ran and found nothing.
        bundle: None,
        target_revision: None,
        sync_revision: None,
        // WI-1157: the registration's own diagnostics ride only where a read carries
        // them — this echo predates them, so they stay absent, never measured-empty.
        project: None,
        source_path: None,
        argo_health: None,
        conditions: None,
        history: None,
        resources: None,
        selected: apprafter_core::apps::SelectedWorkload::NotRequested,
    }
}

/// An echo dispatcher over `script`, with its gate returned beside it.
fn echo(script: Arc<Script>) -> (Arc<dyn Dispatcher>, Arc<Gate>) {
    let gate = Gate::closed();
    (
        Arc::new(Echo {
            script,
            gate: Arc::clone(&gate),
        }),
        gate,
    )
}

/// One exact plan's echo answer (D.7, WI-1180): the asked namespace and name are
/// the detail's own identity — everything else unpinned, read from nowhere.
fn echo_plan(namespace: &str, name: &str) -> apprafter_core::migration::MigrationPlanDetail {
    apprafter_core::migration::MigrationPlanDetail {
        namespace: Some(namespace.to_string()),
        name: Some(name.to_string()),
        ..Default::default()
    }
}

/// Which address an echoed plan answer carries, as `(namespace, name)` — the
/// identity a test reads to prove the consumer received exactly its own row's plan.
fn echoed_plan_address(answer: &ReadAnswer) -> (String, String) {
    let ReadAnswer::Plan(apprafter_core::migration::NamedPlan::Found { detail }) = answer else {
        panic!("expected an echoed found plan, got {answer:?}");
    };
    (
        detail.namespace.clone().unwrap_or_default(),
        detail.name.clone().unwrap_or_default(),
    )
}

#[test]
fn two_consumers_of_one_target_and_kind_share_one_read_and_its_answer() {
    let script = Arc::new(Script::default());
    let (dispatcher, gate) = gated(script.clone());
    let registry = Registry::new(dispatcher);
    let a = registry
        .join("prod", ReadKind::Status)
        .expect("admission is open");
    let b = registry
        .join("prod", ReadKind::Status)
        .expect("admission is open");
    script.await_calls(1);
    assert_eq!(script.count(), 1, "one underlying read for two consumers");
    gate.open();
    let (Answer::Made(Outcome::Made(Ok(left))), Answer::Made(Outcome::Made(Ok(right)))) =
        (a.wait(), b.wait())
    else {
        panic!("both consumers receive the read's own answer");
    };
    assert_eq!(left, right, "one answer, shared");
    assert_eq!(left, answer_of(ReadKind::Status), "the read's own report");
    assert_eq!(script.count(), 1, "still one read after both answers");
    drop(a);
    drop(b);
}

#[test]
fn cancelling_one_consumer_leaves_the_read_and_the_other_alive() {
    let script = Arc::new(Script::default());
    let (dispatcher, gate) = gated(script.clone());
    let registry = Registry::new(dispatcher);
    let a = registry
        .join("prod", ReadKind::Top)
        .expect("admission is open");
    let b = registry
        .join("prod", ReadKind::Top)
        .expect("admission is open");
    script.await_calls(1);
    a.cancel();
    // The read goes on for `b`: opening the gate lets it answer, and `b` receives the
    // report — not the cancelled read's error, which a dead read would deliver.
    gate.open();
    let Answer::Made(Outcome::Made(Ok(_))) = b.wait() else {
        panic!("the surviving consumer still receives the read's answer");
    };
    assert_eq!(script.count(), 1, "one underlying read throughout");
    drop(b);
}

#[test]
fn the_last_interest_going_ends_the_underlying_read() {
    let script = Arc::new(Script::default());
    let saw_cancel = Arc::new(AtomicBool::new(false));
    let gate = Gate::closed();
    let dispatcher = Arc::new(Scripted {
        script: Arc::clone(&script),
        gate: Some(Arc::clone(&gate)),
        materialize: None,
        saw_cancel: Arc::clone(&saw_cancel),
        reentered: AtomicBool::new(false),
        reenter: None,
        ignore_cancel: false,
    });
    let registry = Registry::new(dispatcher);
    let a = registry
        .join("prod", ReadKind::Platform)
        .expect("admission is open");
    script.await_calls(1);
    assert!(
        !saw_cancel.load(SeqCst),
        "the read runs while its consumer holds it"
    );
    drop(a);
    // The read's token trips: the scripted read's gate wait wakes on it, and the read
    // sees its own cancellation — the underlying work is over with its consumers.
    await_condition("the underlying read never saw its cancellation", || {
        saw_cancel.load(SeqCst)
    });
}

#[test]
fn a_lock_closes_admission_and_the_racing_read_drops_its_copy() {
    let script = Arc::new(Script::default());
    let gate = Gate::closed();
    let scratch = TempDir::new().expect("a scratch dir for the stand-in copy");
    let marker = Scripted::marker(scratch.path());
    let written = Arc::new(AtomicBool::new(false));
    let dispatcher = Arc::new(Scripted {
        script: Arc::clone(&script),
        gate: Some(Arc::clone(&gate)),
        materialize: Some((marker.clone(), Arc::clone(&written))),
        saw_cancel: Arc::new(AtomicBool::new(false)),
        reentered: AtomicBool::new(false),
        reenter: None,
        ignore_cancel: false,
    });
    let registry = Registry::new(dispatcher);
    let a = registry
        .join("prod", ReadKind::Status)
        .expect("admission is open");
    script.await_calls(1);
    await_condition("the stand-in copy never materialized", || {
        written.load(SeqCst)
    });
    // The lock: admission closes and the read's tokens trip in one hold. The read's
    // post-materialization cancellation check (B84's shape) drops the racing copy.
    registry.pause_and_cancel();
    await_condition("the racing copy was never dropped after the lock", || {
        !marker.exists()
    });
    assert_no_report(a.wait(), "the locked read");
    assert!(
        matches!(
            registry.join("prod", ReadKind::Status),
            Err(JoinError::Closed)
        ),
        "a locked app admits nothing: no join, no secret read, no copy"
    );
    assert!(!registry.admission_open());
    // The unlock reopens admission on a new generation: the next join is a fresh read.
    registry.resume();
    let b = registry
        .join("prod", ReadKind::Status)
        .expect("the unlock reopens admission");
    script.await_calls(2);
    gate.open();
    let Answer::Made(Outcome::Made(Ok(_))) = b.wait() else {
        panic!("the fresh generation's read answers");
    };
    drop(b);
}

#[test]
fn an_answer_made_after_the_lock_is_discarded() {
    let script = Arc::new(Script::default());
    let gate = Gate::closed();
    let dispatcher = Arc::new(Scripted {
        script: Arc::clone(&script),
        gate: Some(Arc::clone(&gate)),
        materialize: None,
        saw_cancel: Arc::new(AtomicBool::new(false)),
        reentered: AtomicBool::new(false),
        reenter: None,
        // The read finishes anyway — the answer is made after the lock lands.
        ignore_cancel: true,
    });
    let registry = Registry::new(dispatcher);
    let a = registry
        .join("prod", ReadKind::Status)
        .expect("admission is open");
    script.await_calls(1);
    registry.pause_and_cancel();
    gate.open();
    assert_no_report(a.wait(), "the late answer");
}

#[test]
fn the_missing_key_hook_reenters_the_lock_seam_without_a_deadlock() {
    // The registry is handed to the read through a slot set once it exists: the
    // reading thread itself closes admission, the way the vault's missing-key hook
    // re-enters the shell.
    let reenter = Arc::new(OnceLock::new());
    let script = Arc::new(Script::default());
    let dispatcher = Arc::new(Scripted {
        script: Arc::clone(&script),
        gate: None,
        materialize: None,
        saw_cancel: Arc::new(AtomicBool::new(false)),
        reentered: AtomicBool::new(false),
        reenter: Some(Arc::clone(&reenter)),
        ignore_cancel: false,
    });
    let registry = Registry::new(dispatcher);
    assert!(
        reenter.set(Arc::clone(&registry)).is_ok(),
        "the slot is set once"
    );
    let a = registry
        .join("prod", ReadKind::Status)
        .expect("admission is open");
    // The wait returns — the reading thread's own pause cannot deadlock on it — and
    // the report the read made after closing admission never reaches the consumer.
    assert_no_report(a.wait(), "the re-entering read");
    assert!(
        !registry.admission_open(),
        "the reading thread closed admission"
    );
    registry.resume();
    // The old waiter wakes before cancellation/invalidation finishes. Resume
    // requests reopening, but the outstanding retirement must complete first.
    await_condition("the reentrant close finishes and admission reopens", || {
        registry.admission_open()
    });
    let b = registry
        .join("prod", ReadKind::Status)
        .expect("admission reopens");
    script.await_calls(2);
    let Answer::Made(Outcome::Made(Ok(_))) = b.wait() else {
        panic!("the fresh generation's read answers");
    };
    drop(b);
}

#[test]
fn kinds_of_one_target_do_not_coalesce_across() {
    let script = Arc::new(Script::default());
    let registry = bare_registry(Arc::clone(&script));
    let a = registry
        .join("prod", ReadKind::Status)
        .expect("admission is open");
    let b = registry
        .join("prod", ReadKind::Top)
        .expect("admission is open");
    let c = registry
        .join("prod", ReadKind::Platform)
        .expect("admission is open");
    script.await_calls(3);
    assert_eq!(script.count(), 3, "three kinds, three reads");
    let Answer::Made(Outcome::Made(Ok(ReadAnswer::Status { .. }))) = a.wait() else {
        panic!("the status read answers with a status report");
    };
    let Answer::Made(Outcome::Made(Ok(ReadAnswer::Top(_)))) = b.wait() else {
        panic!("the top read answers with a top outcome");
    };
    let Answer::Made(Outcome::Made(Ok(ReadAnswer::Platform(_)))) = c.wait() else {
        panic!("the platform read answers with a platform report");
    };
    drop(a);
    drop(b);
    drop(c);
}

// WI-1057: an app status read's registration and workload pick ARE the kind —
// identical selectors on one target coalesce onto one run and its one answer;
// different registrations, or different workload picks, never share a run, and
// a consumer only ever receives its own selector's report.

/// Which selector an echo answer carried: the registration named in the row.
fn echoed_registration(answer: &ReadAnswer) -> String {
    let ReadAnswer::AppStatus(NamedRegistration::Found { status }) = answer else {
        panic!("the echo answers a found registration: {answer:?}");
    };
    status
        .row
        .name
        .clone()
        .expect("the echo names its registration")
}

#[test]
fn an_app_status_s_identical_selectors_share_one_read_and_its_answer() {
    let script = Arc::new(Script::default());
    let (dispatcher, gate) = echo(script.clone());
    let registry = Registry::new(dispatcher);
    let kind = || ReadKind::AppStatus {
        registration: "web-prod".into(),
        workload: Some("web".into()),
        scope: AppListScope::default(),
    };
    let a = registry.join("prod", kind()).expect("admission is open");
    let b = registry.join("prod", kind()).expect("admission is open");
    script.await_calls(1);
    assert_eq!(script.count(), 1, "one underlying read for both consumers");
    gate.open();
    let (Answer::Made(Outcome::Made(Ok(left))), Answer::Made(Outcome::Made(Ok(right)))) =
        (a.wait(), b.wait())
    else {
        panic!("both consumers receive the read's own answer");
    };
    assert_eq!(left, right, "one answer, shared");
    assert_eq!(
        echoed_registration(&left),
        "web-prod",
        "the shared answer is the asked registration's"
    );
    drop(a);
    drop(b);
}

#[test]
fn two_registrations_on_one_target_never_share_a_read_or_its_answer() {
    let script = Arc::new(Script::default());
    let (dispatcher, gate) = echo(script.clone());
    let registry = Registry::new(dispatcher);
    let web = registry
        .join(
            "prod",
            ReadKind::AppStatus {
                registration: "web-prod".into(),
                workload: None,
                scope: AppListScope::default(),
            },
        )
        .expect("admission is open");
    let api = registry
        .join(
            "prod",
            ReadKind::AppStatus {
                registration: "api-prod".into(),
                workload: None,
                scope: AppListScope::default(),
            },
        )
        .expect("admission is open");
    // Overlapping: both reads are in flight together, held by the one gate.
    script.await_calls(2);
    assert_eq!(
        script.count(),
        2,
        "different registrations are different reads, even overlapped"
    );
    gate.open();
    let Answer::Made(Outcome::Made(Ok(web_answer))) = web.wait() else {
        panic!("the web registration's read answers");
    };
    let Answer::Made(Outcome::Made(Ok(api_answer))) = api.wait() else {
        panic!("the api registration's read answers");
    };
    assert_eq!(
        echoed_registration(&web_answer),
        "web-prod",
        "the web consumer receives only the web registration's report"
    );
    assert_eq!(
        echoed_registration(&api_answer),
        "api-prod",
        "the api consumer receives only the api registration's report"
    );
    drop(web);
    drop(api);
}

#[test]
fn two_workload_picks_on_one_registration_never_share_a_read_or_its_answer() {
    let script = Arc::new(Script::default());
    let (dispatcher, gate) = echo(script.clone());
    let registry = Registry::new(dispatcher);
    // The selectors differ ONLY in the workload pick — same registration, same
    // target — and every pick that changes the answer changes the read.
    let asked = ["web", "worker"];
    let mut interests = Vec::new();
    for workload in asked {
        interests.push(
            registry
                .join(
                    "prod",
                    ReadKind::AppStatus {
                        registration: "web-prod".into(),
                        workload: Some(workload.to_string()),
                        scope: AppListScope::default(),
                    },
                )
                .expect("admission is open"),
        );
    }
    script.await_calls(asked.len());
    assert_eq!(
        script.count(),
        asked.len(),
        "different workload picks are different reads, even overlapped"
    );
    gate.open();
    for (interest, workload) in interests.iter().zip(asked) {
        let Answer::Made(Outcome::Made(Ok(answer))) = interest.wait() else {
            panic!("the {workload} pick's read answers");
        };
        assert_eq!(
            echoed_registration(&answer),
            "web-prod",
            "every pick reads the same registration"
        );
    }
}

#[test]
fn cancelling_one_consumer_of_a_shared_app_status_leaves_the_other_alive() {
    let script = Arc::new(Script::default());
    let (dispatcher, gate) = echo(script.clone());
    let registry = Registry::new(dispatcher);
    let kind = ReadKind::AppStatus {
        registration: "web-prod".into(),
        workload: None,
        scope: AppListScope::default(),
    };
    let a = registry
        .join("prod", kind.clone())
        .expect("admission is open");
    let b = registry.join("prod", kind).expect("admission is open");
    script.await_calls(1);
    a.cancel();
    // The read goes on for `b`: opening the gate lets it answer with its own
    // selector's report — the cancelled interest shared the same key, never the
    // answer.
    gate.open();
    let Answer::Made(Outcome::Made(Ok(answer))) = b.wait() else {
        panic!("the surviving consumer still receives the read's answer");
    };
    assert_eq!(echoed_registration(&answer), "web-prod", "{answer:?}");
    assert_eq!(script.count(), 1, "one underlying read throughout");
    drop(b);
}

// D.7 (WI-1180): the Approvals reads ride the same registry — the whole list is the
// per-target singleton kind, and one exact plan's namespace+name ARE the kind's
// payload: identical addresses share one run and its answer, and two equal names in
// DIFFERENT namespaces are two different reads that never exchange answers.

#[test]
fn the_plans_list_is_a_singleton_kind_and_the_exact_plan_address_is_its_payload() {
    let script = Arc::new(Script::default());
    let (dispatcher, gate) = echo(script.clone());
    let registry = Registry::new(dispatcher);
    // Two consumers of one target's list share one underlying read.
    let a = registry
        .join("prod", ReadKind::MigrationPlans)
        .expect("admission is open");
    let b = registry
        .join("prod", ReadKind::MigrationPlans)
        .expect("admission is open");
    script.await_calls(1);
    assert_eq!(
        script.count(),
        1,
        "one underlying list read for both consumers"
    );
    // Two consumers of the SAME exact address share that one read too.
    let kind = || ReadKind::MigrationPlan {
        namespace: "shop".into(),
        name: "shop-1".into(),
    };
    let c = registry.join("prod", kind()).expect("admission is open");
    let d = registry.join("prod", kind()).expect("admission is open");
    script.await_calls(2);
    assert_eq!(script.count(), 2, "one underlying read per distinct kind");
    gate.open();
    let (Answer::Made(Outcome::Made(Ok(_))), Answer::Made(Outcome::Made(Ok(_)))) =
        (a.wait(), b.wait())
    else {
        panic!("both list consumers receive the shared answer");
    };
    let (Answer::Made(Outcome::Made(Ok(left))), Answer::Made(Outcome::Made(Ok(right)))) =
        (c.wait(), d.wait())
    else {
        panic!("both plan consumers receive the shared answer");
    };
    assert_eq!(left, right, "one answer, shared");
    assert_eq!(
        echoed_plan_address(&left),
        ("shop".to_string(), "shop-1".to_string()),
        "the shared answer is the asked address's plan"
    );
    drop(a);
    drop(b);
    drop(c);
    drop(d);
}

#[test]
fn two_equal_plan_names_in_different_namespaces_never_share_a_read_or_its_answer() {
    let script = Arc::new(Script::default());
    let (dispatcher, gate) = echo(script.clone());
    let registry = Registry::new(dispatcher);
    // The addresses differ ONLY in the namespace — the list row's namespace half —
    // and every namespace that changes the answer changes the read: overlapping,
    // never coalesced, never exchanged.
    let shop = registry
        .join(
            "prod",
            ReadKind::MigrationPlan {
                namespace: "shop".into(),
                name: "shop-1".into(),
            },
        )
        .expect("admission is open");
    let other = registry
        .join(
            "prod",
            ReadKind::MigrationPlan {
                namespace: "other".into(),
                name: "shop-1".into(),
            },
        )
        .expect("admission is open");
    script.await_calls(2);
    assert_eq!(
        script.count(),
        2,
        "two equal names in different namespaces are two different reads, even overlapped"
    );
    gate.open();
    let Answer::Made(Outcome::Made(Ok(shop_answer))) = shop.wait() else {
        panic!("the shop plan's read answers");
    };
    let Answer::Made(Outcome::Made(Ok(other_answer))) = other.wait() else {
        panic!("the other plan's read answers");
    };
    assert_eq!(
        echoed_plan_address(&shop_answer),
        ("shop".to_string(), "shop-1".to_string()),
        "the shop consumer receives only the shop namespace's plan"
    );
    assert_eq!(
        echoed_plan_address(&other_answer),
        ("other".to_string(), "shop-1".to_string()),
        "the other consumer receives only the other namespace's plan"
    );
    drop(shop);
    drop(other);
}

// WI-1158: the Applications reads' READ scope is part of the coalescing key — identical
// scopes share one run and its one answer; different scopes on one target never share a
// run, and a consumer only ever receives its own scope's answer.

#[test]
fn two_app_list_consumers_of_one_scope_share_one_read() {
    let script = Arc::new(Script::default());
    let (dispatcher, gate) = gated(script.clone());
    let registry = Registry::new(dispatcher);
    let kind = || ReadKind::Apps {
        scope: AppListScope::default(),
    };
    let a = registry.join("prod", kind()).expect("admission is open");
    let b = registry.join("prod", kind()).expect("admission is open");
    script.await_calls(1);
    assert_eq!(script.count(), 1, "one underlying read for both consumers");
    gate.open();
    let (Answer::Made(Outcome::Made(Ok(left))), Answer::Made(Outcome::Made(Ok(right)))) =
        (a.wait(), b.wait())
    else {
        panic!("both consumers receive the read's own answer");
    };
    assert_eq!(left, right, "one answer, shared");
    drop(a);
    drop(b);
}

#[test]
fn two_app_list_scopes_on_one_target_never_share_a_read_or_its_answer() {
    let script = Arc::new(Script::default());
    let (dispatcher, gate) = gated(script.clone());
    let registry = Registry::new(dispatcher);
    // The scopes differ ONLY in the visibility — same target — and every scope that
    // changes the answer changes the read: overlapping, never coalesced, never
    // exchanged.
    let scopes = [
        AppListScope::default(),
        AppListScope::new("apps", false, true),
        AppListScope::new("ops", true, false),
    ];
    let mut interests = Vec::new();
    for scope in scopes.iter().cloned() {
        interests.push(
            registry
                .join("prod", ReadKind::Apps { scope })
                .expect("admission is open"),
        );
    }
    script.await_calls(scopes.len());
    assert_eq!(
        script.count(),
        scopes.len(),
        "different scopes are different reads, even overlapped"
    );
    gate.open();
    for interest in &interests {
        let Answer::Made(Outcome::Made(Ok(ReadAnswer::Apps(rows)))) = interest.wait() else {
            panic!("the scope's read answers");
        };
        assert!(
            rows.is_empty(),
            "this fixture answers the one honest empty list per scope"
        );
    }
    drop(interests);
}

#[test]
fn two_app_status_scopes_on_one_registration_never_share_a_read() {
    let script = Arc::new(Script::default());
    let (dispatcher, gate) = echo(script.clone());
    let registry = Registry::new(dispatcher);
    let strict = ReadKind::AppStatus {
        registration: "web-prod".into(),
        workload: None,
        scope: AppListScope::default(),
    };
    let wider = ReadKind::AppStatus {
        registration: "web-prod".into(),
        workload: None,
        scope: AppListScope::new("apps", false, true),
    };
    let a = registry.join("prod", strict).expect("admission is open");
    let b = registry.join("prod", wider).expect("admission is open");
    script.await_calls(2);
    assert_eq!(
        script.count(),
        2,
        "different scopes of one registration are different reads, even overlapped"
    );
    gate.open();
    for interest in [a, b] {
        let Answer::Made(Outcome::Made(Ok(answer))) = interest.wait() else {
            panic!("the scope's drill-in answers");
        };
        assert_eq!(
            echoed_registration(&answer),
            "web-prod",
            "every scope reads the asked registration"
        );
    }
}

#[test]
fn joining_after_the_answer_shares_it_until_the_last_interest_goes() {
    let script = Arc::new(Script::default());
    let registry = bare_registry(Arc::clone(&script));
    let a = registry
        .join("prod", ReadKind::Status)
        .expect("admission is open");
    let Answer::Made(Outcome::Made(Ok(left))) = a.wait() else {
        panic!("the read answers");
    };
    // A consumer that joins a finished read coalesces onto its answer, never a second
    // read — while an interest keeps the run alive.
    let b = registry
        .join("prod", ReadKind::Status)
        .expect("admission is open");
    let Answer::Made(Outcome::Made(Ok(right))) = b.wait() else {
        panic!("the finished read's answer is shared");
    };
    assert_eq!(left, right, "one answer, shared");
    assert_eq!(script.count(), 1, "still one read");
    // The last interest going retires the run: the next join starts a fresh read.
    drop(a);
    drop(b);
    let c = registry
        .join("prod", ReadKind::Status)
        .expect("admission is open");
    script.await_calls(2);
    let _ = c.wait();
    assert_eq!(script.count(), 2, "the retired run never answers again");
    drop(c);
}

#[test]
fn the_real_adapter_names_its_target_against_the_store_for_every_kind() {
    let store = TempDir::new().expect("an owned empty store root");
    let ctx = Context::for_desktop(store.path().to_path_buf(), "http://unused");
    let reads = CoreReads::new(ctx, Arc::new(|| FIXED_EPOCH_MS));
    let cancel = CancellationToken::new();
    for kind in [ReadKind::Status, ReadKind::Top, ReadKind::Platform] {
        let error = reads
            .read("ghost", kind.clone(), &cancel)
            .expect_err("a target the store does not contain is refused");
        let CoreError::TargetNotFound { name, available } = &*error else {
            panic!("the named-target guard answers, not anything else: {kind:?}");
        };
        assert_eq!(name, "ghost");
        assert!(available.is_empty(), "the store is empty: {available:?}");
    }
}

/// The Validate door (WI-1131) is LOCAL-only at the real adapter: an empty
/// store never names a target — the explicitly selected source is the
/// coalescing key's target half, and the door answers (here the caller's
/// input error for a path that is not absolute) where every cluster kind is
/// refused with `TargetNotFound`.
#[test]
fn the_real_validate_read_never_names_a_store_target() {
    let store = TempDir::new().expect("an owned empty store root");
    let ctx = Context::for_desktop(store.path().to_path_buf(), "http://unused");
    let reads = CoreReads::new(ctx, Arc::new(|| FIXED_EPOCH_MS));
    let cancel = CancellationToken::new();
    let error = reads
        .read(
            "ghost",
            ReadKind::Validate {
                path: "relative/selection".into(),
            },
            &cancel,
        )
        .expect_err("a relative selection is the caller's input error");
    let CoreError::Cli(cli_core::CliError::Other(message)) = &*error else {
        panic!("the door's own refusal answers, not a target guard: {error:?}");
    };
    assert!(
        message.contains("must be an absolute path"),
        "the door's own input refusal: {message}"
    );
}

// --- NOTE-1225 regressions: the consumer side, the pause's completion, the own-cancel
// --- contract and the finished run's refcounts. Each drives its condition as an event;
// --- only the hang guards bound anything.

/// The reviewer's deterministic case: the answer is already QUEUED for `a` (its twin
/// received it) when the lock lands. A wait after the lock validates admission and
/// this interest's own cancellation before it accepts a report — a queued `Made`
/// never crosses the lock.
#[test]
fn an_answer_queued_before_the_lock_is_not_accepted_after_it() {
    let script = Arc::new(Script::default());
    let (dispatcher, gate) = gated(script.clone());
    let registry = Registry::new(dispatcher);
    let a = registry
        .join("prod", ReadKind::Status)
        .expect("admission is open");
    let b = registry
        .join("prod", ReadKind::Status)
        .expect("admission is open");
    script.await_calls(1);
    gate.open();
    // `b`'s copy proves the run delivered to every consumer joined: `a`'s copy sits
    // queued in its own channel.
    let Answer::Made(Outcome::Made(Ok(_))) = b.wait() else {
        panic!("the twin receives the answer");
    };
    registry.pause_and_cancel();
    assert_no_report(a.wait(), "the queued answer");
    drop(a);
    drop(b);
}

/// The delivery/close race: the worker's send and the close interleave freely, but
/// the postcondition is deterministic either way — no report reaches a consumer
/// whose wait observes the lock.
#[test]
fn an_answer_delivered_in_a_race_with_the_lock_is_never_shown() {
    let script = Arc::new(Script::default());
    let (dispatcher, gate) = gated(script.clone());
    let registry = Registry::new(dispatcher);
    let a = registry
        .join("prod", ReadKind::Status)
        .expect("admission is open");
    script.await_calls(1);
    gate.open();
    registry.pause_and_cancel();
    assert_no_report(a.wait(), "the racing answer");
    drop(a);
}

/// B84's completion half: `pause_and_cancel` returns only after every collected
/// token has actually tripped, so no fresh work can race a not-yet-tripped token
/// and an in-flight read's cancellation is prompt, not eventual. The fixture's flag
/// is set inside `cancel` itself (on the tripping thread), so it is set before
/// `pause_and_cancel` can return.
#[test]
fn pause_returns_only_after_every_token_has_tripped() {
    let script = Arc::new(Script::default());
    let saw_cancel = Arc::new(AtomicBool::new(false));
    let dispatcher = Arc::new(Scripted {
        script: Arc::clone(&script),
        gate: Some(Gate::closed()),
        materialize: None,
        saw_cancel: Arc::clone(&saw_cancel),
        reentered: AtomicBool::new(false),
        reenter: None,
        ignore_cancel: false,
    });
    let registry = Registry::new(dispatcher);
    let a = registry
        .join("prod", ReadKind::Top)
        .expect("admission is open");
    script.await_calls(1);
    registry.pause_and_cancel();
    // No poll, no park: the flag is set inside the trip this call waited for.
    assert!(
        saw_cancel.load(SeqCst),
        "pause_and_cancel returned before its tokens finished tripping"
    );
    drop(a);
}

/// The own-cancel contract a future `read_cancel` is built on: cancelling the
/// interest's token DIRECTLY (never through `cancel()`) gives up the interest —
/// the read ends with its last consumer, and the wait returns promptly.
#[test]
fn cancelling_a_token_directly_gives_the_interest_up_and_ends_the_read() {
    let script = Arc::new(Script::default());
    let saw_cancel = Arc::new(AtomicBool::new(false));
    let dispatcher = Arc::new(Scripted {
        script: Arc::clone(&script),
        gate: Some(Gate::closed()),
        materialize: None,
        saw_cancel: Arc::clone(&saw_cancel),
        reentered: AtomicBool::new(false),
        reenter: None,
        ignore_cancel: false,
    });
    let registry = Registry::new(dispatcher);
    let a = registry
        .join("prod", ReadKind::Status)
        .expect("admission is open");
    script.await_calls(1);
    // The direct trip, exactly as a read_cancel command would do it.
    a.token().cancel();
    assert!(
        matches!(a.wait(), Answer::Cancelled),
        "the wait ends promptly"
    );
    // The interest's going reaches the run: with no other consumer, the underlying
    // read ends (its token tripped, seen inside `cancel`).
    await_condition(
        "the underlying read never ended after its last interest cancelled directly",
        || saw_cancel.load(SeqCst),
    );
}

/// Cancellation beats a queued answer: a report that landed before this interest's
/// own token tripped is not shown to a consumer that gave the interest up.
#[test]
fn a_direct_cancellation_beats_a_queued_answer() {
    let script = Arc::new(Script::default());
    let (dispatcher, gate) = gated(script.clone());
    let registry = Registry::new(dispatcher);
    let a = registry
        .join("prod", ReadKind::Status)
        .expect("admission is open");
    let b = registry
        .join("prod", ReadKind::Status)
        .expect("admission is open");
    script.await_calls(1);
    gate.open();
    let Answer::Made(Outcome::Made(Ok(_))) = b.wait() else {
        panic!("the twin receives the answer");
    };
    // The answer now sits queued for `a` too; `a` cancels directly anyway.
    a.token().cancel();
    assert!(
        matches!(a.wait(), Answer::Cancelled),
        "own cancellation beats the queued answer"
    );
    drop(b);
}

/// The finished run's refcounts are real: a consumer that joined the answer counts
/// until it actually goes, so the run — and its shareable answer — survives siblings
/// leaving, and retires only with the actual last one.
#[test]
fn a_finished_run_stays_until_its_actual_last_interest_goes() {
    let script = Arc::new(Script::default());
    let registry = bare_registry(Arc::clone(&script));
    let a = registry
        .join("prod", ReadKind::Status)
        .expect("admission is open");
    let Answer::Made(Outcome::Made(Ok(_))) = a.wait() else {
        panic!("the read answers");
    };
    let b = registry
        .join("prod", ReadKind::Status)
        .expect("admission is open");
    let Answer::Made(Outcome::Made(Ok(_))) = b.wait() else {
        panic!("the finished read's answer is shared");
    };
    // `b` goes first: `a` still holds the run, so the next join coalesces onto the
    // same answer instead of starting a second read.
    drop(b);
    let c = registry
        .join("prod", ReadKind::Status)
        .expect("admission is open");
    assert_eq!(script.count(), 1, "the run outlived its first leaver");
    let Answer::Made(Outcome::Made(Ok(_))) = c.wait() else {
        panic!("the retained answer is shared again");
    };
    // With every interest actually gone, the run retires: the next join is fresh.
    drop(a);
    drop(c);
    let d = registry
        .join("prod", ReadKind::Status)
        .expect("admission is open");
    script.await_calls(2);
    let _ = d.wait();
    assert_eq!(script.count(), 2, "the retired run never answers again");
    drop(d);
}

// --- NOTE-1240 regressions: the acceptance linearization point, the close's explicit
// --- wake for a waiter already past its pre-checks, and the direct cancellation of a
// --- waiting interest. Every wait runs on its own thread behind a started flag — the
// --- test's explicit barrier; the flag proves the wait was entered (past its
// --- pre-checks), the receive-entry latch pins the blocked receive exactly where a
// --- regression needs it, and the closed gate keeps delivery from muddying either.
// --- Outcomes decide; the guards only name a stuck waiter.

/// A wait already blocking when the lock lands wakes at once with no report: close
/// must wake it explicitly, never leave it to a guard's clock.
#[test]
fn a_wait_already_blocking_before_close_wakes_at_once() {
    let script = Arc::new(Script::default());
    // The gate stays shut: no delivery can land. The started flag proves the wait
    // was entered — past its pre-checks — and the close's explicit wake ends its
    // receive at once, whatever nanoseconds separated the flag from the receive.
    let (dispatcher, _gate) = gated(script.clone());
    let registry = Registry::new(dispatcher);
    let a = registry
        .join("prod", ReadKind::Status)
        .expect("admission is open");
    script.await_calls(1);
    let started = Arc::new(AtomicBool::new(false));
    let (done_tx, done_rx) = channel();
    let barrier = Arc::clone(&started);
    thread::spawn(move || {
        barrier.store(true, SeqCst);
        let _ = done_tx.send(a.wait());
    });
    await_condition("the blocked waiter never started", || started.load(SeqCst));
    registry.pause_and_cancel();
    let answer = done_rx
        .recv_timeout(GUARD)
        .expect("the blocked wait never woke — deadlock?");
    assert_no_report(answer, "the answer a locked waiter received");
}

/// A direct cancellation (the future read_cancel's own call) reaches a wait that is
/// already entered (past its pre-checks, in its receive): it wakes at once with
/// `Cancelled`, never times its guard out.
#[test]
fn a_direct_cancellation_wakes_a_wait_already_blocking() {
    let script = Arc::new(Script::default());
    let (dispatcher, _gate) = gated(script.clone());
    let registry = Registry::new(dispatcher);
    let a = registry
        .join("prod", ReadKind::Status)
        .expect("admission is open");
    script.await_calls(1);
    let token = a.token().clone();
    let started = Arc::new(AtomicBool::new(false));
    let (done_tx, done_rx) = channel();
    let barrier = Arc::clone(&started);
    thread::spawn(move || {
        barrier.store(true, SeqCst);
        let _ = done_tx.send(a.wait());
    });
    await_condition("the blocked waiter never started", || started.load(SeqCst));
    token.cancel();
    let answer = done_rx
        .recv_timeout(GUARD)
        .expect("the blocked wait never woke — deadlock?");
    assert!(
        matches!(answer, Answer::Cancelled),
        "the direct cancellation decides the wait: {answer:?}"
    );
}

/// The acceptance linearization point is the receive-under-the-registry-mutex: an
/// answer handed to acceptance while admission is open and the interest is live is
/// accepted; the same answer handed over after the lock landed is refused; an
/// answer handed over for a given-up interest is refused as its cancellation.
#[test]
fn acceptance_is_linearized_under_the_registry_mutex() {
    let script = Arc::new(Script::default());
    let registry = bare_registry(Arc::clone(&script));
    let a = registry
        .join("prod", ReadKind::Status)
        .expect("admission is open");
    let (key, class, stamp) = (&a.key, a.class, a.stamp);
    let token = a.token().clone();
    let answer = answer_of(ReadKind::Status);
    assert!(
        matches!(
            registry.accept_for(key, class, stamp, &token, Outcome::Made(Ok(answer.clone()))),
            Answer::Made(_)
        ),
        "an open world accepts its own answer"
    );
    registry.pause_and_cancel();
    assert!(
        matches!(
            registry.accept_for(key, class, stamp, &token, Outcome::Made(Ok(answer.clone()))),
            Answer::Discarded
        ),
        "the same answer received after the lock is refused"
    );
    // A given-up interest: its answer is its cancellation, whoever held it.
    let registry = Registry::new(immediate(Arc::clone(&script)));
    let b = registry
        .join("prod", ReadKind::Status)
        .expect("admission is open");
    let (key, class, stamp) = (&b.key, b.class, b.stamp);
    let token = b.token().clone();
    token.cancel();
    assert!(
        matches!(
            registry.accept_for(key, class, stamp, &token, Outcome::Made(Ok(answer))),
            Answer::Cancelled
        ),
        "a given-up interest's answer is its cancellation"
    );
    drop(b);
}

/// The reviewer's staged case, ordered by the receive-entry latch: the latch proves
/// `a.wait()` has passed its pre-checks and is PARKED at the latch — before its
/// receive, unable to consume anything. The twin receiving the answer proves a copy
/// is QUEUED in `a`'s own channel; the close lands; the latch releases; `a` must
/// return `Discarded` — the acceptance under the registry's mutex refuses an answer
/// the world closed on, never `Made`.
#[test]
fn a_queued_answer_does_not_cross_a_close_that_lands_while_a_wait_waits() {
    let script = Arc::new(Script::default());
    let (dispatcher, gate) = gated(script.clone());
    let registry = Registry::new(dispatcher);
    let a = registry
        .join("prod", ReadKind::Status)
        .expect("admission is open");
    let b = registry
        .join("prod", ReadKind::Status)
        .expect("admission is open");
    script.await_calls(1);
    let started = Arc::new(AtomicBool::new(false));
    let latch = a.wait_entered_latch();
    let parked = a.wait_gate_handle();
    Interest::arm_wait_gate(&parked);
    let (done_tx, done_rx) = channel();
    let barrier = Arc::clone(&started);
    let latch_reached = Arc::clone(&latch);
    thread::spawn(move || {
        barrier.store(true, SeqCst);
        let _ = latch_reached.load(SeqCst);
        let _ = done_tx.send(a.wait());
    });
    await_condition("the waiter never started", || started.load(SeqCst));
    await_condition("the waiter never parked at its receive-entry latch", || {
        latch.load(SeqCst)
    });
    // The close is armed against a wait PARKED between its checks and its receive:
    // it cannot yet have consumed anything. The twin's copy proves `a`'s copy is
    // queued; the close lands; the latch releases; `a` must refuse the queued copy.
    gate.open();
    let Answer::Made(Outcome::Made(Ok(_))) = b.wait() else {
        panic!("the twin receives the answer");
    };
    registry.pause_and_cancel();
    Interest::release_wait_gate(&parked);
    let answer = done_rx
        .recv_timeout(GUARD)
        .expect("the blocked wait never woke — deadlock?");
    assert!(
        matches!(answer, Answer::Discarded),
        "a queued answer must not cross the close: {answer:?}"
    );
    drop(b);
}

/// The other side of the same point: an answer RECEIVED while the world is open —
/// the blocked receive wakes at the send, before the close — is accepted. The
/// acceptance point refuses what is accepted after the lock, never what the
/// consumer held before it. The post-close-send window itself (a worker's delivery
/// snapshot racing the close) is staged deterministically by
/// [`a_queued_answer_does_not_cross_a_close_that_lands_while_a_wait_waits`] through
/// the receive-entry latch; its refusal is pinned by the acceptance test above too.
#[test]
fn an_answer_received_before_the_close_is_still_accepted() {
    let script = Arc::new(Script::default());
    let (dispatcher, gate) = gated(script.clone());
    let registry = Registry::new(dispatcher);
    let a = registry
        .join("prod", ReadKind::Status)
        .expect("admission is open");
    let b = registry
        .join("prod", ReadKind::Status)
        .expect("admission is open");
    script.await_calls(1);
    let started = Arc::new(AtomicBool::new(false));
    let (done_tx, done_rx) = channel();
    let barrier = Arc::clone(&started);
    thread::spawn(move || {
        barrier.store(true, SeqCst);
        let _ = done_tx.send(a.wait());
    });
    await_condition("the blocked waiter never started", || started.load(SeqCst));
    // The delivery reaches the blocked receive while admission is still open.
    gate.open();
    let Answer::Made(Outcome::Made(Ok(_))) = b.wait() else {
        panic!("the twin receives the answer");
    };
    let answer = done_rx
        .recv_timeout(GUARD)
        .expect("the blocked wait never woke — deadlock?");
    assert!(
        matches!(answer, Answer::Made(Outcome::Made(Ok(_)))),
        "an answer received before the close stays accepted: {answer:?}"
    );
    // The lock then lands on a world with no waiter left in it.
    registry.pause_and_cancel();
    assert!(!registry.admission_open());
    drop(b);
}
