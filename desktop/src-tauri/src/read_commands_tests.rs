// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The live-read command adapters' own proofs (WI-813 A1), over the shell's ONE
//! registry through the WI-812 scripted-dispatcher seam (`ShellExtras::dispatcher`):
//! the queued-phase cancel never starts a read, a page's `read_cancel` trips only
//! its own interest while a joined consumer of the same shared run still answers,
//! a duplicate active id is refused without replacing the original, an ended or
//! unknown id's cancel is a no-op, the receipt stamp is the shell's clock while the
//! dispatch sample stays on the accepted snapshot, a refused registry answers its
//! exact refusal, and a lock mid-read cancels — never a fabricated answer. Every
//! wait is event-driven (`test_wait::within`, the dispatcher's entry counter): a
//! timeout fails the test, it never passes one (GOTCHA-556).

use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
use std::sync::mpsc;
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::thread;
use std::time::Duration;

use apprafter_core::apps::{
    AppListRow, AppListScope, BundleHealth, Health as AppListHealth, NamedRegistration,
};
use apprafter_core::cancel::CancellationToken;
use apprafter_core::cluster::ClusterReach;
use apprafter_core::error::CoreError;
use apprafter_core::kube::KubeErrorKind;
use apprafter_core::platform::PlatformReport;
use apprafter_core::status::{Health, Section, StatusReport, StatusSummary, TargetHeader};
use apprafter_core::top::TopRead;
use apprafter_core::{Context, PathSource, UiError};
use apprafter_desktop_ipc::{
    AddSourceRead, InboxId, InboxItem, InboxKind, OpId, OpState, ReadId, Settings,
};
use serde_json::json;

use crate::app::ShellExtras;
use crate::auth::FakeAuthenticator;
use crate::env::ToolSearchPath;
use crate::ops::test_clock::ManualClock;
use crate::ops::test_wait::{within, LONG};
use crate::read_requests::ReserveError;
use crate::reads::{Dispatcher, ReadAnswer, ReadKind};
use crate::settings::SettingsStore;

use super::{
    add_source_inspect, app_add_hints, app_list, app_status, app_validate, cluster_status,
    migration_plan, migration_plans, platform_show, read_cancel,
};

#[cfg(test)]
#[path = "read_commands_node_contact_tests.rs"]
mod node_contact;

/// Where the fixtures' clocks start: the shell's receipt instants are measured
/// against moves of this clock, never a wall clock.
const T0: u64 = 1_700_000_000_000;

/// A dispatcher that records its entries, holds the read until the test releases
/// it, then answers with the one typed answer the test chose — the real command
/// adapter over the shell's ONE registry, no live cluster anywhere.
struct Scripted {
    reads: AtomicUsize,
    open: (Mutex<bool>, Condvar),
    /// The status read's dispatch sample (WI-807): what the answer carries.
    checked_at: u64,
    /// The apps read's typed answer (WI-1053): the rows, or the one shared
    /// error a failure case chose — the registry's own `Arc<CoreError>` shape,
    /// whole and never cloned's payload.
    apps: Mutex<Result<Vec<AppListRow>, Arc<CoreError>>>,
    /// The app status read's typed answer (WI-1057): the whole
    /// `NamedRegistration`, or the one shared error — same shape as `apps`.
    app_status: Mutex<Result<NamedRegistration, Arc<CoreError>>>,
    /// The Add-source inspection's typed answer (WI-1081): both halves whole,
    /// or the one shared error — same shape as `apps`.
    add_source: Mutex<Result<AddSourceRead, Arc<CoreError>>>,
    /// The Validate door's typed answer (WI-1131): the whole verdict, or the
    /// one shared error — same shape as `apps`.
    validate: Mutex<Result<apprafter_core::apps::validate::SelectedValidation, Arc<CoreError>>>,
    /// The Add-form hints read's typed answer (WI-1163): both halves whole,
    /// or the one shared error — same shape as `apps`.
    add_hints: Mutex<Result<apprafter_core::apps::add_hints::AddHints, Arc<CoreError>>>,
    /// The Approvals list's typed answer (D.7, WI-1180): the rows, or the one
    /// shared error — same shape as `apps`.
    plans: Mutex<Result<Vec<apprafter_core::migration::MigrationPlanRow>, Arc<CoreError>>>,
    /// The exact plan read's typed answer (D.7, WI-1180): the whole `NamedPlan`,
    /// or the one shared error — same shape as `apps`.
    plan: Mutex<Result<apprafter_core::migration::NamedPlan, Arc<CoreError>>>,
    /// The last (target, kind) this dispatcher was asked for: the identity
    /// proof the Add-source tests read.
    last: Mutex<Option<(String, ReadKind)>>,
}

impl Scripted {
    fn new(checked_at: u64) -> Self {
        Self {
            reads: AtomicUsize::new(0),
            open: (Mutex::new(false), Condvar::new()),
            checked_at,
            apps: Mutex::new(Ok(Vec::new())),
            app_status: Mutex::new(Ok(NamedRegistration::Missing)),
            add_source: Mutex::new(Ok(add_source_read())),
            validate: Mutex::new(Ok(validation_answer())),
            add_hints: Mutex::new(Ok(hints_answer())),
            plans: Mutex::new(Ok(Vec::new())),
            plan: Mutex::new(Ok(apprafter_core::migration::NamedPlan::Missing)),
            last: Mutex::new(None),
        }
    }

    /// The apps read answers `answer`.
    fn set_apps(&self, answer: Result<Vec<AppListRow>, Arc<CoreError>>) {
        *self.apps.lock().unwrap_or_else(PoisonError::into_inner) = answer;
    }

    /// The app status read answers `answer`.
    fn set_app_status(&self, answer: Result<NamedRegistration, Arc<CoreError>>) {
        *self
            .app_status
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = answer;
    }

    /// The Add-source inspection answers `answer`.
    #[allow(dead_code)]
    fn set_add_source(&self, answer: Result<AddSourceRead, Arc<CoreError>>) {
        *self
            .add_source
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = answer;
    }

    /// The Add-form hints read answers `answer`.
    fn set_add_hints(
        &self,
        answer: Result<apprafter_core::apps::add_hints::AddHints, Arc<CoreError>>,
    ) {
        *self
            .add_hints
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = answer;
    }

    /// The Approvals list read answers `answer` (D.7, WI-1180).
    fn set_plans(
        &self,
        answer: Result<Vec<apprafter_core::migration::MigrationPlanRow>, Arc<CoreError>>,
    ) {
        *self.plans.lock().unwrap_or_else(PoisonError::into_inner) = answer;
    }

    /// The exact plan read answers `answer` (D.7, WI-1180).
    #[allow(dead_code)]
    fn set_plan(&self, answer: Result<apprafter_core::migration::NamedPlan, Arc<CoreError>>) {
        *self.plan.lock().unwrap_or_else(PoisonError::into_inner) = answer;
    }

    /// The test lets the read answer.
    fn release(&self) {
        let (open, wake) = &self.open;
        *open.lock().unwrap_or_else(PoisonError::into_inner) = true;
        wake.notify_all();
    }

    fn hold(&self) {
        // The gate's wait is bounded ONCE, by the test's own hang guard: a timeout
        // is the test's failure, never a pass (GOTCHA-556) — no resetting strikes.
        let (open, wake) = &self.open;
        let mut o = open.lock().unwrap_or_else(PoisonError::into_inner);
        let deadline = std::time::Instant::now() + LONG;
        while !*o {
            let left = deadline.saturating_duration_since(std::time::Instant::now());
            assert!(
                !left.is_zero(),
                "the fixture's gate never opened — deadlock?"
            );
            let (guard, timeout) = wake
                .wait_timeout(o, left.min(Duration::from_secs(1)))
                .unwrap_or_else(PoisonError::into_inner);
            o = guard;
            let _ = timeout;
        }
    }
}

impl Dispatcher for Scripted {
    fn read(
        &self,
        _target: &str,
        kind: ReadKind,
        _cancel: &CancellationToken,
    ) -> Result<ReadAnswer, Arc<CoreError>> {
        self.reads.fetch_add(1, SeqCst);
        *self.last.lock().unwrap_or_else(PoisonError::into_inner) =
            Some((_target.to_string(), kind.clone()));
        self.hold();
        match kind {
            ReadKind::Status => Ok(ReadAnswer::Status {
                report: Box::new(status_report()),
                checked_at: self.checked_at,
            }),
            ReadKind::Top => Ok(ReadAnswer::Top(TopRead::NoNodes)),
            ReadKind::Platform => Ok(ReadAnswer::Platform(Box::new(PlatformReport {
                stack: None,
            }))),
            ReadKind::Apps { scope: _ } => {
                let answer = self
                    .apps
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .clone();
                Ok(ReadAnswer::Apps(answer?))
            }
            ReadKind::AppStatus { .. } => {
                let answer = self
                    .app_status
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .clone();
                Ok(ReadAnswer::AppStatus(answer?))
            }
            ReadKind::AddSource { .. } => {
                let answer = self
                    .add_source
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .clone();
                Ok(ReadAnswer::AddSource(answer?))
            }
            ReadKind::Validate { .. } => {
                let answer = self
                    .validate
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .clone();
                Ok(ReadAnswer::Validate(answer?))
            }
            ReadKind::AddHints => {
                let answer = self
                    .add_hints
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .clone();
                Ok(ReadAnswer::AddHints(answer?))
            }
            ReadKind::MigrationPlans => {
                let answer = self
                    .plans
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .clone();
                Ok(ReadAnswer::Plans(answer?))
            }
            ReadKind::MigrationPlan { .. } => {
                let answer = self
                    .plan
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .clone();
                Ok(ReadAnswer::Plan(answer?))
            }
            ReadKind::DataDbList { .. } => Ok(ReadAnswer::DataDbList(Vec::new())),
            ReadKind::DataDbStatus { .. } => Ok(ReadAnswer::DataDbStatus(
                apprafter_core::data::db::NamedSharedDatabase::Missing,
            )),
            ReadKind::DataVolumeList { .. } => Ok(ReadAnswer::DataVolumeList(Vec::new())),
            ReadKind::DataVolumeStatus { .. } => Ok(ReadAnswer::DataVolumeStatus(
                apprafter_core::data::volume::NamedSharedVolume::Missing,
            )),
            ReadKind::DataSecretList { .. } => Ok(ReadAnswer::DataSecretList(Vec::new())),
            ReadKind::DataRepoCredsList => Ok(ReadAnswer::DataRepoCredsList(Vec::new())),
            ReadKind::DataRepoCredsShow { .. } => Ok(ReadAnswer::DataRepoCredsShow(
                apprafter_core::data::repo_creds::NamedSourceCredential::Missing,
            )),
            ReadKind::NetworkIp => Ok(ReadAnswer::NetworkIp(
                apprafter_core::networking::TargetPublicIpReport {
                    local_cloudflare_origin: false,
                    state: apprafter_core::networking::TargetPublicIpState::NotProvisioned,
                },
            )),
            ReadKind::NetworkDomains => Ok(ReadAnswer::NetworkDomains(Box::new(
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
            ))),
            ReadKind::NetworkEgress => Ok(ReadAnswer::NetworkEgress(
                apprafter_core::networking::EgressStatus {
                    platform_stack_missing: false,
                    profile: apprafter_core::networking::EgressProfile::Internet,
                    explicit: false,
                    git_managed: false,
                },
            )),
            ReadKind::BackupStatus => Ok(ReadAnswer::BackupStatus(Box::new(
                apprafter_core::backup::BackupStatusReport {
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
                },
            ))),
        }
    }
}

/// The fixture's Validate answer (WI-1131): one whole typed verdict — a valid
/// selection's scope and roster, exactly what the door answers, never a
/// reach or a receipt beside it.
fn validation_answer() -> apprafter_core::apps::validate::SelectedValidation {
    apprafter_core::apps::validate::SelectedValidation::Valid {
        scope: apprafter_core::apps::validate::ValidationScope {
            kind: apprafter_core::apps::validate::ValidationScopeKind::ProjectPackage,
            files: vec!["apprafter.cue".into(), "environments.cue".into()],
        },
        roster: vec![apprafter_core::apps::validate::ValidationWorkload {
            key: "landing".into(),
            name: "landing".into(),
            namespace: "web".into(),
            environment: "prod".into(),
            environments: vec!["dev".into(), "prod".into()],
        }],
    }
}

/// The fixture's Add-source answer (WI-1081): the two halves' facts, whole — a
/// Git suggestion beside manifest facts, never folded into one another.
fn add_source_read() -> AddSourceRead {
    AddSourceRead {
        git: apprafter_core::apps::source::CheckoutSource::Suggestion(
            apprafter_core::apps::source::SourceSuggestion {
                repo_url: Some("https://host.example/acme/landing".into()),
                name: Some("landing".into()),
                revision: Some("main".into()),
                detached_head: false,
                relative_path: Some("/".into()),
            },
        ),
        manifest: apprafter_desktop_ipc::AddSourceManifest::Read(
            apprafter_core::apps::manifest_source::SelectedManifestRead::Facts(
                apprafter_core::apps::manifest_source::ManifestFacts {
                    namespace: Some("web".into()),
                    environments: vec!["prod".into(), "staging".into()],
                },
            ),
        ),
    }
}

/// A typed status report with the reach and health a test asks for: the header
/// given, every cluster section not asked — what a read's answer moves whole.
fn status_report_with(reach: ClusterReach, health: Health) -> StatusReport {
    StatusReport {
        target: TargetHeader {
            name: "prod".into(),
            cluster_name: None,
            tier: None,
            provider: None,
        },
        reach,
        platform: Section::NotChecked,
        backups: None,
        apps: Section::NotChecked,
        plans: Section::NotChecked,
        summary: StatusSummary {
            health,
            approvals: None,
            problem_apps: None,
            platform_version: None,
            upgrade_available: None,
            node_disk_pressure: false,
        },
    }
}

/// The dispatcher's own answer: reached, of unknown health — the facts a read
/// carries, never a fabricated verdict.
fn status_report() -> StatusReport {
    status_report_with(ClusterReach::Reached, Health::Unknown)
}

struct Rig {
    shell: Arc<crate::app::Shell>,
    clock: Arc<ManualClock>,
    scripted: Arc<Scripted>,
    _dir: tempfile::TempDir,
}

/// A shell whose ONE registry is allowed and scripted: the live-read permission is
/// the extras' explicit `Ok(())` and the dispatcher is the fixture's — the same seam
/// the runtime and the hook share.
fn rig(checked_at: u64) -> Rig {
    rig_with_permission(checked_at, Ok(()))
}

/// [`rig`], with the startup verdict a test needs: the fence's exact refusal for the
/// refused-registry proof.
fn rig_with_permission(checked_at: u64, permission: Result<(), UiError>) -> Rig {
    let dir = tempfile::tempdir().unwrap();
    let clock = Arc::new(ManualClock::at(T0));
    let store = SettingsStore::load(dir.path(), &*clock);
    store
        .set(Settings {
            lock_on_start: false,
            ..Settings::default()
        })
        .unwrap();
    let scripted = Arc::new(Scripted::new(checked_at));
    let shell = crate::app::Shell::new_with(
        store,
        Arc::new(FakeAuthenticator::new()),
        clock.clone(),
        Context::for_desktop(dir.path().join("store"), "http://127.0.0.1:9"),
        ToolSearchPath::known(Default::default(), PathSource::Explicit),
        false,
        ShellExtras {
            live_read_permission: Some(permission),
            dispatcher: Some(scripted.clone()),
            ..ShellExtras::default()
        },
        |_| {},
    );
    assert!(shell.auth.settled(LONG), "the authenticator never answered");
    Rig {
        shell,
        clock,
        scripted,
        _dir: dir,
    }
}

/// The fixture's dispatcher has entered the read: the event the tests wait on.
fn entered(rig: &Rig) {
    let deadline = std::time::Instant::now() + LONG;
    while rig.scripted.reads.load(SeqCst) == 0 {
        assert!(
            std::time::Instant::now() < deadline,
            "the read never started"
        );
        thread::yield_now();
    }
}

/// The fixture's dispatcher has entered its Nth read (overlapped runs included).
fn entered_runs(rig: &Rig, n: usize) {
    let deadline = std::time::Instant::now() + LONG;
    while rig.scripted.reads.load(SeqCst) < n {
        assert!(
            std::time::Instant::now() < deadline,
            "the reads never started"
        );
        thread::yield_now();
    }
}

/// The fixture's dispatcher has run the asked kind (WI-1158): the entry counter and
/// the recorded kind are two stores, so the kind has its own event wait.
fn awaited_last_kind(rig: &Rig, want: ReadKind) {
    let deadline = std::time::Instant::now() + LONG;
    loop {
        let last = rig
            .scripted
            .last
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        if last.as_ref().is_some_and(|(_, kind)| *kind == want) {
            return;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the dispatcher never ran the asked kind"
        );
        thread::yield_now();
    }
}

/// The page's command on a thread of its own — the wrapper's blocking-pool
/// hand-off, stood in by a thread so the test can hold the read meanwhile.
fn run<T, F>(work: F) -> mpsc::Receiver<T>
where
    T: Send + 'static,
    F: FnOnce() -> T + Send + 'static,
{
    let (sender, receiver) = mpsc::channel();
    thread::spawn(move || {
        let _ = sender.send(work());
    });
    receiver
}

/// The cancelled error's exact code — the one answer a cancelled read may give.
fn cancelled_code() -> &'static str {
    "apprafter::op::cancelled"
}

#[test]
fn d5_command_a_queued_cancel_ends_the_read_before_the_registry_sees_it() {
    let rig = rig(1_000);
    let id = ReadId(7);
    reserve_at_dispatch(&rig, id);
    // The page cancelled while the command was still queued (Tauri polls the
    // spawned future at an arbitrary later time).
    rig.shell.page_reads.cancel(id);
    let answer = within("the queued read", {
        let shell = Arc::clone(&rig.shell);
        move || cluster_status(&shell, "prod".into(), id)
    });
    let Err(ui) = answer else {
        panic!("a queued-cancelled read answered {answer:?}");
    };
    assert_eq!(ui.code.as_deref(), Some(cancelled_code()), "{ui:?}");
    assert_eq!(
        rig.scripted.reads.load(SeqCst),
        0,
        "the cancelled read never started"
    );
    // The ownership ended with the answer: the id is free again.
    reserve_at_dispatch(&rig, id);
}

#[test]
fn d5_command_read_cancel_trips_only_this_interest_and_a_joined_consumer_still_answers() {
    let rig = rig(1_000);
    let id = ReadId(11);
    reserve_at_dispatch(&rig, id);
    // PAGE FIRST: the page's command starts the run and is IN the read (the
    // fixture's dispatcher entered) before any other consumer exists.
    let page = run({
        let shell = Arc::clone(&rig.shell);
        move || cluster_status(&shell, "prod".into(), id)
    });
    entered(&rig);
    // Only then the notifier-class consumer joins the SAME target×kind run —
    // the coalescing key never names the class (O-d1).
    let consumer = rig
        .shell
        .reads
        .join_class(
            crate::read_interest::InterestClass::Notifier,
            "prod",
            ReadKind::Status,
        )
        .expect("the notifier class is admitted");
    let (answer_sender, answer) = mpsc::channel();
    thread::spawn(move || {
        let _ = answer_sender.send(format!("{:?}", consumer.wait()));
    });
    // One shared read for both interests.
    assert_eq!(rig.scripted.reads.load(SeqCst), 1, "the read coalesced");
    // The page cancels; the shared read is NOT cancelled with it — the gate
    // stays shut until after both answers have landed.
    rig.shell.page_reads.cancel(id);
    let Err(ui) = page
        .recv_timeout(LONG)
        .expect("the page's command finished")
    else {
        panic!("a cancelled read answered Ok");
    };
    assert_eq!(ui.code.as_deref(), Some(cancelled_code()), "{ui:?}");
    // The read keeps running for its remaining consumer: releasing it answers
    // the joined interest's wait — the last-interest release is the registry's
    // job, and it never happened here.
    rig.scripted.release();
    let heard = answer.recv_timeout(LONG).expect("the consumer finished");
    assert!(heard.contains("Made"), "the consumer heard {heard}");
    assert_eq!(
        rig.scripted.reads.load(SeqCst),
        1,
        "the shared read never restarted for the consumer"
    );
    // The page's ownership ended with its cancelled answer.
    reserve_at_dispatch(&rig, id);
}

#[test]
fn d5_command_a_duplicate_active_id_is_refused_without_replacing_the_original() {
    let rig = rig(1_000);
    let id = ReadId(3);
    reserve_at_dispatch(&rig, id);
    let page = run({
        let shell = Arc::clone(&rig.shell);
        move || cluster_status(&shell, "prod".into(), id)
    });
    entered(&rig);
    // The same id while the first read is active: refused — the original is
    // never replaced (B20). The refusal is id-keyed; any stamp asks it.
    assert_eq!(
        rig.shell.page_reads.reserve(id, 0),
        Err(ReserveError::Duplicate),
        "a duplicate active id was admitted"
    );
    rig.scripted.release();
    let answer = page.recv_timeout(LONG).expect("the original finished");
    let Ok(envelope) = answer else {
        panic!("the original read answered {answer:?}");
    };
    assert!(envelope.report.is_some(), "{envelope:?}");
    // The ended read freed its id; a fresh one may own it now.
    reserve_at_dispatch(&rig, id);
}

#[test]
fn d5_command_an_ended_or_unknown_cancel_is_a_no_op() {
    let rig = rig(1_000);
    // An id no read ever owned.
    read_cancel(&rig.shell, ReadId(99)).unwrap();
    // A read that ran and answered: its cancel is nothing, and its id is free.
    let id = ReadId(5);
    reserve_at_dispatch(&rig, id);
    let page = run({
        let shell = Arc::clone(&rig.shell);
        move || platform_show(&shell, "prod".into(), id)
    });
    entered(&rig);
    rig.scripted.release();
    let answer = page.recv_timeout(LONG).expect("the read finished");
    assert!(answer.is_ok(), "{answer:?}");
    read_cancel(&rig.shell, id).unwrap();
    reserve_at_dispatch(&rig, id);
}

#[test]
fn d5_command_the_receipt_stamp_is_the_shells_clock_and_the_sample_stays() {
    // The read's dispatch sample is 1_000; the shell's clock reads 5_000 by the
    // time the answer is received.
    let rig = rig(1_000);
    let id = ReadId(21);
    reserve_at_dispatch(&rig, id);
    let page = run({
        let shell = Arc::clone(&rig.shell);
        move || cluster_status(&shell, "prod".into(), id)
    });
    entered(&rig);
    rig.clock.set(5_000);
    rig.scripted.release();
    let Ok(envelope) = page.recv_timeout(LONG).expect("the read finished") else {
        panic!("the read answered cancelled");
    };
    assert_eq!(
        envelope.at, 5_000,
        "the envelope's at is the receipt, never the sample"
    );
    // The registry's acceptance owns the snapshot: the dispatch sample stays
    // there, never restamped by the command (WI-807/809).
    let snapshot = rig
        .shell
        .reads
        .status_snapshot("prod")
        .expect("an accepted status answer");
    assert_eq!(snapshot.checked_at, 1_000, "{snapshot:?}");
    assert!(snapshot.fresh);
}

#[test]
fn d5_command_a_lock_cycle_between_capture_and_reserve_makes_the_join_stale() {
    // The authority's gate→reserve schedule, materialized deterministically: the
    // wrapper samples the admission stamp at dispatch; a lock (and its unlock,
    // from the idle ticker's or the session's own thread) can pass through before
    // the reservation inserts its uncancelled entry. The join then demands the
    // CAPTURED stamp under the registry's hold: stale — the read never spawns,
    // and its answer is the exact cancelled error even though the app is
    // unlocked again.
    let rig = rig(1_000);
    let id = ReadId(61);
    let stamp = rig.shell.reads.foreground_ticket().expect("admitted");
    rig.shell.lock_now();
    rig.shell.unlock().expect("the fake owner unlocked");
    rig.shell.page_reads.reserve(id, stamp).unwrap();
    let answer = within("the stale read", {
        let shell = Arc::clone(&rig.shell);
        move || cluster_status(&shell, "prod".into(), id)
    });
    let Err(ui) = answer else {
        panic!("a stale-capture read answered {answer:?}");
    };
    assert_eq!(ui.code.as_deref(), Some(cancelled_code()), "{ui:?}");
    assert_eq!(
        rig.scripted.reads.load(SeqCst),
        0,
        "the stale-capture read never started"
    );
    // The world's CURRENT stamp admits fresh reads after the cycle.
    reserve_at_dispatch(&rig, id);
    rig.shell.page_reads.cancel(id);
}

#[test]
fn d5_command_a_lock_mid_read_cancels_and_never_shows_an_answer() {
    let rig = rig(1_000);
    let id = ReadId(41);
    reserve_at_dispatch(&rig, id);
    let page = run({
        let shell = Arc::clone(&rig.shell);
        move || cluster_status(&shell, "prod".into(), id)
    });
    entered(&rig);
    // The hook's files-lock act: the foreground class closes, the interest goes.
    rig.shell.reads.close_foreground();
    let Err(ui) = page.recv_timeout(LONG).expect("the read finished") else {
        panic!("a closed world answered with a report");
    };
    assert!(
        ui.code.as_deref() == Some(cancelled_code())
            || ui.code.as_deref() == Some("apprafter::desktop::locked"),
        "{ui:?}"
    );
    // The fixture's read still unwinds now that the test has its answer.
    rig.scripted.release();
}

#[test]
fn d5_command_the_lock_hook_cancels_a_queued_request_before_the_registry_sees_it() {
    let rig = rig(1_000);
    let id = ReadId(51);
    reserve_at_dispatch(&rig, id);
    // The shell itself locks: the hook ends the page's reads — the queued one
    // included, before it ever reaches the registry (rapid lock/unlock included:
    // the reservation is tripped, so a body that polls after an unlock still
    // answers the cancel, never a fresh read).
    rig.shell.lock_now();
    let answer = within("the hook-cancelled read", {
        let shell = Arc::clone(&rig.shell);
        move || cluster_status(&shell, "prod".into(), id)
    });
    let Err(ui) = answer else {
        panic!("a hook-cancelled read answered {answer:?}");
    };
    assert_eq!(ui.code.as_deref(), Some(cancelled_code()), "{ui:?}");
    assert_eq!(
        rig.scripted.reads.load(SeqCst),
        0,
        "the hook-cancelled read never started"
    );
    // The ended ownership freed the id: unlocked again, a fresh capture owns it.
    rig.shell.unlock().expect("the fake owner unlocked");
    reserve_at_dispatch(&rig, id);
}

/// One typed registration row (WI-1053): the projection's own facts, whole —
/// what the fixture's app list answers.
fn app_row(name: &str) -> AppListRow {
    AppListRow {
        name: Some(name.to_string()),
        env: Some("prod".into()),
        destination_namespace: Some("web".into()),
        workloads: Some(2),
        repo: Some("host.example/repo".into()),
        sync: Some("Synced".into()),
        health: AppListHealth::Bundle {
            fold: BundleHealth {
                worst: "Healthy".into(),
                worst_count: 2,
                total: 2,
                pinned: 0,
            },
        },
        argo_health: None,
    }
}

#[test]
fn d6_command_app_list_moves_the_rows_whole_and_an_empty_list_is_an_empty_list() {
    let rig = rig(1_000);
    rig.scripted
        .set_apps(Ok(vec![app_row("web"), app_row("api")]));
    let id = ReadId(71);
    reserve_at_dispatch(&rig, id);
    let page = run({
        let shell = Arc::clone(&rig.shell);
        move || app_list(&shell, "prod".into(), AppListScope::default(), id)
    });
    entered(&rig);
    rig.scripted.release();
    let Ok(envelope) = page.recv_timeout(LONG).expect("the read finished") else {
        panic!("a healthy app list answered cancelled");
    };
    assert_eq!(envelope.reach, ClusterReach::Reached, "{envelope:?}");
    assert_eq!(
        envelope.report.as_ref().map(Vec::len),
        Some(2),
        "{envelope:?}"
    );
    assert_eq!(envelope.at, T0, "the receipt is the shell's clock");
    // A healthy empty list is the read's own answer: `Some([])`, whose wire
    // report is [] — never a null standing in for it.
    rig.scripted.set_apps(Ok(Vec::new()));
    let id = ReadId(72);
    reserve_at_dispatch(&rig, id);
    let page = run({
        let shell = Arc::clone(&rig.shell);
        move || app_list(&shell, "prod".into(), AppListScope::default(), id)
    });
    entered(&rig);
    rig.scripted.release();
    let Ok(envelope) = page.recv_timeout(LONG).expect("the empty list finished") else {
        panic!("an empty app list answered cancelled");
    };
    assert!(
        envelope.report.as_ref().is_some_and(Vec::is_empty),
        "{envelope:?}"
    );
    assert_eq!(
        serde_json::to_value(&envelope).unwrap()["report"],
        json!([]),
        "the wire report is an empty array, not null"
    );
}

#[test]
fn d6_command_a_failed_app_list_read_is_classified_and_never_an_empty_table() {
    let rig = rig(1_000);
    // A 403: the cluster refused the list — the read's own Core classification
    // with no report, never an empty table.
    rig.scripted.set_apps(Err(Arc::new(CoreError::Kube {
        kind: KubeErrorKind::Forbidden,
        detail: "403".into(),
    })));
    let id = ReadId(73);
    reserve_at_dispatch(&rig, id);
    let page = run({
        let shell = Arc::clone(&rig.shell);
        move || app_list(&shell, "prod".into(), AppListScope::default(), id)
    });
    entered(&rig);
    rig.scripted.release();
    let Ok(envelope) = page.recv_timeout(LONG).expect("the read finished") else {
        panic!("a failed read answered cancelled");
    };
    assert!(envelope.report.is_none(), "{envelope:?}");
    let ClusterReach::Failed { error } = envelope.reach else {
        panic!("expected the failed reach, got {:?}", envelope.reach);
    };
    assert_eq!(
        error.code.as_deref(),
        Some("apprafter::cluster::kube_failed"),
        "{error:?}"
    );
}

/// One exact plan's typed answer (D.7, WI-1180): the detail's facts whole —
/// the hash, the ordered change set, `false` where the object said false —
/// exactly what a found plan carries.
fn found_plan_answer() -> apprafter_core::migration::NamedPlan {
    use apprafter_core::migration::{
        MigrationPlanDetail, PlanChange, PlanRiskFacts, PlanScopeFacts, PlanTriggerFacts,
    };
    apprafter_core::migration::NamedPlan::Found {
        detail: Box::new(MigrationPlanDetail {
            namespace: Some("shop".into()),
            name: Some("shop-1".into()),
            created: Some("2026-10-16T09:00:00Z".into()),
            phase: Some("pending-approval".into()),
            approved_at: None,
            approved_by: None,
            scope: PlanScopeFacts {
                scope_type: Some("application".into()),
                application: None,
                components: Vec::new(),
                source_credential: None,
            },
            trigger: PlanTriggerFacts {
                trigger_type: Some("needs-removal".into()),
                field: Some("needs.pg".into()),
                from: Some(json!({ "tier": "integrated" })),
                to: Some(json!(false)),
                approved_spec_hash: Some("sha256:abc123".into()),
            },
            risks: PlanRiskFacts {
                classification: Some("data-migration".into()),
                classifications: vec!["data-migration".into(), "requires-restart".into()],
                estimated_downtime: None,
                data_volume: None,
                reversible: Some(false),
                requires_full_backup: None,
            },
            changes: vec![PlanChange {
                change_type: Some("needs-removal".into()),
                field: Some("needs.pg".into()),
                classification: Some("data-migration".into()),
                severity: Some(3),
                from: Some(json!({ "tier": "integrated" })),
                to: Some(json!(false)),
            }],
            plan_steps: Vec::new(),
            approvers: Vec::new(),
            previous_spec_snapshot: None,
        }),
    }
}

#[test]
fn d7_command_migration_plans_moves_the_rows_whole_and_an_empty_list_is_an_empty_list() {
    let rig = rig(1_000);
    rig.scripted.set_plans(Ok(vec![
        apprafter_core::migration::MigrationPlanRow {
            namespace: Some("shop".into()),
            name: Some("waiting".into()),
            scope: Some("app".into()),
            classification: Some("destructive".into()),
            phase: "pending-approval".into(),
        },
        apprafter_core::migration::MigrationPlanRow {
            namespace: Some("shop".into()),
            name: Some("done".into()),
            scope: Some("app".into()),
            classification: None,
            phase: "completed".into(),
        },
    ]));
    let id = ReadId(81);
    reserve_at_dispatch(&rig, id);
    let page = run({
        let shell = Arc::clone(&rig.shell);
        move || migration_plans(&shell, "prod".into(), id)
    });
    entered(&rig);
    rig.scripted.release();
    let Ok(envelope) = page.recv_timeout(LONG).expect("the read finished") else {
        panic!("a healthy plans read answered cancelled");
    };
    assert_eq!(envelope.reach, ClusterReach::Reached, "{envelope:?}");
    assert_eq!(
        envelope.report.as_ref().map(Vec::len),
        Some(2),
        "{envelope:?}"
    );
    assert_eq!(envelope.at, T0, "the receipt is the shell's clock");
    // The rows moved whole: both phases, an absent classification carried as null.
    let v = serde_json::to_value(&envelope).unwrap();
    assert_eq!(v["report"][0]["phase"], json!("pending-approval"), "{v}");
    assert_eq!(v["report"][1]["phase"], json!("completed"), "{v}");
    assert_eq!(v["report"][1]["classification"], json!(null), "{v}");
    // A healthy empty list is the read's own answer: [] on the wire, never null.
    rig.scripted.set_plans(Ok(Vec::new()));
    let id = ReadId(82);
    reserve_at_dispatch(&rig, id);
    let page = run({
        let shell = Arc::clone(&rig.shell);
        move || migration_plans(&shell, "prod".into(), id)
    });
    entered(&rig);
    rig.scripted.release();
    let Ok(envelope) = page.recv_timeout(LONG).expect("the empty list finished") else {
        panic!("an empty plans list answered cancelled");
    };
    assert!(
        envelope.report.as_ref().is_some_and(Vec::is_empty),
        "{envelope:?}"
    );
    assert_eq!(
        serde_json::to_value(&envelope).unwrap()["report"],
        json!([]),
        "the wire report is an empty array, not null"
    );
}

#[test]
fn d7_command_a_failed_plans_read_is_classified_and_never_no_plans() {
    let rig = rig(1_000);
    // A 403: the cluster refused the list — the read's own Core classification
    // with no report, never dressed up as "no plans".
    rig.scripted.set_plans(Err(Arc::new(CoreError::Kube {
        kind: KubeErrorKind::Forbidden,
        detail: "403".into(),
    })));
    let id = ReadId(83);
    reserve_at_dispatch(&rig, id);
    let page = run({
        let shell = Arc::clone(&rig.shell);
        move || migration_plans(&shell, "prod".into(), id)
    });
    entered(&rig);
    rig.scripted.release();
    let Ok(envelope) = page.recv_timeout(LONG).expect("the read finished") else {
        panic!("a failed read answered cancelled");
    };
    assert!(envelope.report.is_none(), "{envelope:?}");
    let ClusterReach::Failed { error } = envelope.reach else {
        panic!("expected the failed reach, got {:?}", envelope.reach);
    };
    assert_eq!(
        error.code.as_deref(),
        Some("apprafter::cluster::kube_failed"),
        "{error:?}"
    );
}

#[test]
fn d7_command_a_queued_cancel_ends_the_plans_read_before_the_registry_sees_it() {
    let rig = rig(1_000);
    let id = ReadId(84);
    reserve_at_dispatch(&rig, id);
    // The page cancelled while the command was still queued.
    rig.shell.page_reads.cancel(id);
    let answer = within("the queued plans read", {
        let shell = Arc::clone(&rig.shell);
        move || migration_plans(&shell, "prod".into(), id)
    });
    let Err(ui) = answer else {
        panic!("a queued-cancelled plans read answered {answer:?}");
    };
    assert_eq!(ui.code.as_deref(), Some(cancelled_code()), "{ui:?}");
    assert_eq!(
        rig.scripted.reads.load(SeqCst),
        0,
        "the cancelled plans read never started"
    );
    // The ownership ended with the answer: the id is free again.
    reserve_at_dispatch(&rig, id);
}

#[test]
fn d7_command_migration_plan_answers_whole_and_a_vanished_plan_is_a_reached_missing() {
    let rig = rig(1_000);
    // Found: the whole typed detail moves — hash, ordered changes, `false` values.
    rig.scripted.set_plan(Ok(found_plan_answer()));
    let id = ReadId(85);
    reserve_at_dispatch(&rig, id);
    let page = run({
        let shell = Arc::clone(&rig.shell);
        move || migration_plan(&shell, "prod".into(), "shop".into(), "shop-1".into(), id)
    });
    entered(&rig);
    rig.scripted.release();
    let Ok(envelope) = page.recv_timeout(LONG).expect("the read finished") else {
        panic!("a healthy plan read answered cancelled");
    };
    assert_eq!(envelope.reach, ClusterReach::Reached, "{envelope:?}");
    let v = serde_json::to_value(&envelope).unwrap();
    assert_eq!(v["report"]["plan"], json!("found"), "{v}");
    assert_eq!(
        v["report"]["detail"]["trigger"]["approvedSpecHash"],
        json!("sha256:abc123"),
        "{v}"
    );
    assert_eq!(v["report"]["detail"]["trigger"]["to"], json!(false), "{v}");
    assert_eq!(
        v["report"]["detail"]["changes"][0]["severity"],
        json!(3),
        "{v}"
    );
    // The dispatcher was asked with the EXACT address the row carried —
    // target beside it, never a bare name, never another namespace. The
    // guard is read in its own block and dropped at once: the same mutex
    // is every later read's entry record.
    {
        let last = rig
            .scripted
            .last
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        assert_eq!(
            last.as_ref(),
            Some(&(
                "prod".to_string(),
                ReadKind::MigrationPlan {
                    namespace: "shop".into(),
                    name: "shop-1".into(),
                }
            )),
            "{last:?}"
        );
    }
    // Gone: the plan was pruned between the list and the drill-in — a REACHED
    // answer whose report is Missing, never a reach failure.
    rig.scripted
        .set_plan(Ok(apprafter_core::migration::NamedPlan::Missing));
    let id = ReadId(86);
    reserve_at_dispatch(&rig, id);
    let page = run({
        let shell = Arc::clone(&rig.shell);
        move || migration_plan(&shell, "prod".into(), "shop".into(), "gone".into(), id)
    });
    entered(&rig);
    rig.scripted.release();
    let Ok(envelope) = page.recv_timeout(LONG).expect("the vanished read finished") else {
        panic!("a vanished plan answered cancelled");
    };
    assert_eq!(envelope.reach, ClusterReach::Reached, "{envelope:?}");
    let v = serde_json::to_value(&envelope).unwrap();
    assert_eq!(v["report"]["plan"], json!("missing"), "{v}");
}

#[test]
fn d7_command_a_failed_plan_read_is_classified_and_never_a_detail() {
    let rig = rig(1_000);
    // A 403 at the point GET: the classified reach with no report, never a
    // fabricated detail.
    rig.scripted.set_plan(Err(Arc::new(CoreError::Kube {
        kind: KubeErrorKind::Forbidden,
        detail: "403".into(),
    })));
    let id = ReadId(87);
    reserve_at_dispatch(&rig, id);
    let page = run({
        let shell = Arc::clone(&rig.shell);
        move || migration_plan(&shell, "prod".into(), "shop".into(), "shop-1".into(), id)
    });
    entered(&rig);
    rig.scripted.release();
    let Ok(envelope) = page.recv_timeout(LONG).expect("the read finished") else {
        panic!("a failed read answered cancelled");
    };
    assert!(envelope.report.is_none(), "{envelope:?}");
    let ClusterReach::Failed { error } = envelope.reach else {
        panic!("expected the failed reach, got {:?}", envelope.reach);
    };
    assert_eq!(
        error.code.as_deref(),
        Some("apprafter::cluster::kube_failed"),
        "{error:?}"
    );
}

#[test]
fn d6_command_a_queued_cancel_ends_the_app_list_before_the_registry_sees_it() {
    let rig = rig(1_000);
    let id = ReadId(74);
    reserve_at_dispatch(&rig, id);
    // The page cancelled while the command was still queued.
    rig.shell.page_reads.cancel(id);
    let answer = within("the queued app list", {
        let shell = Arc::clone(&rig.shell);
        move || app_list(&shell, "prod".into(), AppListScope::default(), id)
    });
    let Err(ui) = answer else {
        panic!("a queued-cancelled app list answered {answer:?}");
    };
    assert_eq!(ui.code.as_deref(), Some(cancelled_code()), "{ui:?}");
    assert_eq!(
        rig.scripted.reads.load(SeqCst),
        0,
        "the cancelled app list never started"
    );
    // The ownership ended with the answer: the id is free again.
    reserve_at_dispatch(&rig, id);
}

#[test]
fn d6_command_read_cancel_trips_an_app_list_in_flight() {
    let rig = rig(1_000);
    let id = ReadId(75);
    reserve_at_dispatch(&rig, id);
    let page = run({
        let shell = Arc::clone(&rig.shell);
        move || app_list(&shell, "prod".into(), AppListScope::default(), id)
    });
    entered(&rig);
    // The page's own cancel, mid-read: the interest goes, the wait answers the
    // trip — never a fabricated report.
    read_cancel(&rig.shell, id).unwrap();
    let Err(ui) = page.recv_timeout(LONG).expect("the read finished") else {
        panic!("a cancelled app list answered with rows");
    };
    assert_eq!(ui.code.as_deref(), Some(cancelled_code()), "{ui:?}");
    // The fixture's read unwinds now that the test has its answer.
    rig.scripted.release();
}

#[test]
fn d6_command_a_lock_mid_read_cancels_the_app_list_and_never_shows_an_answer() {
    let rig = rig(1_000);
    let id = ReadId(76);
    reserve_at_dispatch(&rig, id);
    let page = run({
        let shell = Arc::clone(&rig.shell);
        move || app_list(&shell, "prod".into(), AppListScope::default(), id)
    });
    entered(&rig);
    // The hook's files-lock act: the foreground class closes, the interest goes.
    rig.shell.reads.close_foreground();
    let Err(ui) = page.recv_timeout(LONG).expect("the read finished") else {
        panic!("a closed world answered with rows");
    };
    assert!(
        ui.code.as_deref() == Some(cancelled_code())
            || ui.code.as_deref() == Some("apprafter::desktop::locked"),
        "{ui:?}"
    );
    // The fixture's read still unwinds now that the test has its answer.
    rig.scripted.release();
}

// The D.6 Add-source inspection (WI-1081): the chosen folder and its remote
// ARE the read's identity, the two halves move whole, and a cancel, a lock or
// a stale capture retires the whole answer — the same live-read discipline,
// answered about no cluster at all.

#[test]
fn d6_command_add_source_moves_both_halves_whole() {
    let rig = rig(1_000);
    let id = ReadId(81);
    reserve_at_dispatch(&rig, id);
    let page = run({
        let shell = Arc::clone(&rig.shell);
        move || add_source_inspect(&shell, "/picked/repo".into(), Some("upstream".into()), id)
    });
    entered(&rig);
    rig.scripted.release();
    let Ok(read) = page.recv_timeout(LONG).expect("the read finished") else {
        panic!("the inspection refused");
    };
    assert_eq!(read, add_source_read(), "{read:?}");
    // The folder and its remote ARE the kind: only that exact pair coalesces
    // onto one run, different folders or remotes never share one.
    let last = rig
        .scripted
        .last
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone()
        .expect("the read ran");
    assert_eq!(last.0, "/picked/repo");
    assert_eq!(
        last.1,
        ReadKind::AddSource {
            path: "/picked/repo".into(),
            remote: "upstream".into(),
        }
    );
}

#[test]
fn d6_command_add_source_without_a_remote_asks_the_cli_default() {
    let rig = rig(1_000);
    let id = ReadId(82);
    reserve_at_dispatch(&rig, id);
    let page = run({
        let shell = Arc::clone(&rig.shell);
        move || add_source_inspect(&shell, "/picked/repo".into(), None, id)
    });
    entered(&rig);
    rig.scripted.release();
    page.recv_timeout(LONG)
        .expect("the read finished")
        .expect("the inspection answered");
    let last = rig
        .scripted
        .last
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone()
        .expect("the read ran");
    assert_eq!(
        last.1,
        ReadKind::AddSource {
            path: "/picked/repo".into(),
            remote: "origin".into(),
        },
        "an omitted remote is the CLI wizard's own default"
    );
}

#[test]
fn d6_command_a_queued_cancel_ends_the_add_source_before_the_registry_sees_it() {
    let rig = rig(1_000);
    let id = ReadId(83);
    reserve_at_dispatch(&rig, id);
    rig.shell.page_reads.cancel(id);
    let answer = within("the queued inspection", {
        let shell = Arc::clone(&rig.shell);
        move || add_source_inspect(&shell, "/picked/repo".into(), None, id)
    });
    let Err(ui) = answer else {
        panic!("a cancelled inspection answered {answer:?}");
    };
    assert_eq!(ui.code.as_deref(), Some(cancelled_code()), "{ui:?}");
    assert_eq!(
        rig.scripted.reads.load(SeqCst),
        0,
        "the queued cancel never started a read"
    );
}

#[test]
fn d6_command_read_cancel_trips_an_add_source_in_flight() {
    let rig = rig(1_000);
    let id = ReadId(84);
    reserve_at_dispatch(&rig, id);
    let page = run({
        let shell = Arc::clone(&rig.shell);
        move || add_source_inspect(&shell, "/picked/repo".into(), None, id)
    });
    entered(&rig);
    // The page's own cancellation, and only its own: the interest goes, the
    // wait answers the cancel, and no half of an answer crosses.
    rig.shell.page_reads.cancel(id);
    let Err(ui) = page.recv_timeout(LONG).expect("the read finished") else {
        panic!("a cancelled inspection answered");
    };
    assert_eq!(ui.code.as_deref(), Some(cancelled_code()), "{ui:?}");
    rig.scripted.release();
}

#[test]
fn d6_command_a_lock_mid_read_cancels_the_add_source_and_never_shows_an_answer() {
    let rig = rig(1_000);
    let id = ReadId(85);
    reserve_at_dispatch(&rig, id);
    let page = run({
        let shell = Arc::clone(&rig.shell);
        move || add_source_inspect(&shell, "/picked/repo".into(), None, id)
    });
    entered(&rig);
    // The hook's files-lock act: the foreground class closes, the interest
    // goes — the local facts are as retired as any cluster read's.
    rig.shell.reads.close_foreground();
    let Err(ui) = page.recv_timeout(LONG).expect("the read finished") else {
        panic!("a closed world answered with local facts");
    };
    assert!(
        ui.code.as_deref() == Some(cancelled_code())
            || ui.code.as_deref() == Some("apprafter::desktop::locked"),
        "{ui:?}"
    );
    rig.scripted.release();
}

#[test]
fn d6_command_an_unowned_add_source_id_is_refused_and_runs_nothing() {
    let rig = rig(1_000);
    let id = ReadId(86);
    let answer = add_source_inspect(&rig.shell, "/picked/repo".into(), None, id);
    let Err(ui) = answer else {
        panic!("an unowned id answered {answer:?}");
    };
    assert_eq!(
        ui.code.as_deref(),
        Some(apprafter_desktop_ipc::errors::INTERNAL),
        "{ui:?}"
    );
    assert!(ui.message.contains("not an owned read"), "{ui:?}");
    assert_eq!(
        rig.scripted.reads.load(SeqCst),
        0,
        "an unowned id never started a read"
    );
}

#[test]
fn d6_command_a_lock_cycle_between_capture_and_reserve_makes_the_add_source_stale() {
    // The dispatch boundary's own schedule, materialized: the capture, a whole
    // lock and unlock, then the reservation. The join demands the CAPTURED
    // stamp under the registry's hold: stale — no read, no facts, the exact
    // cancelled error even though the app is unlocked again.
    let rig = rig(1_000);
    let id = ReadId(87);
    let stamp = rig.shell.reads.foreground_ticket().expect("admitted");
    rig.shell.lock_now();
    rig.shell.unlock().expect("the fake owner unlocked");
    rig.shell.page_reads.reserve(id, stamp).unwrap();
    let answer = within("the stale inspection", {
        let shell = Arc::clone(&rig.shell);
        move || add_source_inspect(&shell, "/picked/repo".into(), None, id)
    });
    let Err(ui) = answer else {
        panic!("a stale-capture inspection answered {answer:?}");
    };
    assert_eq!(ui.code.as_deref(), Some(cancelled_code()), "{ui:?}");
    assert_eq!(
        rig.scripted.reads.load(SeqCst),
        0,
        "the stale-capture inspection never started"
    );
    // The world's CURRENT stamp admits fresh inspections after the cycle.
    reserve_at_dispatch(&rig, id);
    rig.shell.page_reads.cancel(id);
}

// The D.6 Validate door (WI-1131): the explicitly selected source IS the
// read's identity, the typed verdict moves whole, and a cancel, a lock or a
// stale capture retires it — the same live-read discipline, answered about no
// cluster at all.

#[test]
fn d6_command_app_validate_moves_the_whole_verdict_and_the_selection_is_the_kind() {
    let rig = rig(1_000);
    let id = ReadId(88);
    reserve_at_dispatch(&rig, id);
    let page = run({
        let shell = Arc::clone(&rig.shell);
        move || app_validate(&shell, "/picked/landing".into(), id)
    });
    entered(&rig);
    rig.scripted.release();
    let Ok(verdict) = page.recv_timeout(LONG).expect("the read finished") else {
        panic!("the validation refused");
    };
    assert_eq!(verdict, validation_answer(), "{verdict:?}");
    // The selected source IS the kind: only that exact path coalesces onto
    // one run, and the read never names a cluster target.
    let last = rig
        .scripted
        .last
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone()
        .expect("the read ran");
    assert_eq!(last.0, "/picked/landing");
    assert_eq!(
        last.1,
        ReadKind::Validate {
            path: "/picked/landing".into(),
        }
    );
}

#[test]
fn d6_command_a_queued_cancel_ends_the_validate_before_the_registry_sees_it() {
    let rig = rig(1_000);
    let id = ReadId(89);
    reserve_at_dispatch(&rig, id);
    rig.shell.page_reads.cancel(id);
    let answer = within("the queued validation", {
        let shell = Arc::clone(&rig.shell);
        move || app_validate(&shell, "/picked/landing".into(), id)
    });
    let Err(ui) = answer else {
        panic!("a cancelled validation answered {answer:?}");
    };
    assert_eq!(ui.code.as_deref(), Some(cancelled_code()), "{ui:?}");
    assert_eq!(
        rig.scripted.reads.load(SeqCst),
        0,
        "the queued cancel never started a read"
    );
}

#[test]
fn d6_command_read_cancel_trips_a_validate_in_flight() {
    let rig = rig(1_000);
    let id = ReadId(90);
    reserve_at_dispatch(&rig, id);
    let page = run({
        let shell = Arc::clone(&rig.shell);
        move || app_validate(&shell, "/picked/landing".into(), id)
    });
    entered(&rig);
    rig.shell.page_reads.cancel(id);
    let Err(ui) = page.recv_timeout(LONG).expect("the read finished") else {
        panic!("a cancelled validation answered");
    };
    assert_eq!(ui.code.as_deref(), Some(cancelled_code()), "{ui:?}");
    rig.scripted.release();
}

#[test]
fn d6_command_a_lock_mid_read_cancels_the_validate_and_never_shows_a_verdict() {
    let rig = rig(1_000);
    let id = ReadId(91);
    reserve_at_dispatch(&rig, id);
    let page = run({
        let shell = Arc::clone(&rig.shell);
        move || app_validate(&shell, "/picked/landing".into(), id)
    });
    entered(&rig);
    // The hook's files-lock act: the foreground class closes, the interest
    // goes — the local verdict is as retired as any cluster read's.
    rig.shell.reads.close_foreground();
    let Err(ui) = page.recv_timeout(LONG).expect("the read finished") else {
        panic!("a closed world answered a verdict");
    };
    assert!(
        ui.code.as_deref() == Some(cancelled_code())
            || ui.code.as_deref() == Some("apprafter::desktop::locked"),
        "{ui:?}"
    );
    rig.scripted.release();
}

#[test]
fn d6_command_an_unowned_validate_id_is_refused_and_runs_nothing() {
    let rig = rig(1_000);
    let id = ReadId(92);
    let answer = app_validate(&rig.shell, "/picked/landing".into(), id);
    let Err(ui) = answer else {
        panic!("an unowned id answered {answer:?}");
    };
    assert_eq!(
        ui.code.as_deref(),
        Some(apprafter_desktop_ipc::errors::INTERNAL),
        "{ui:?}"
    );
    assert!(ui.message.contains("not an owned read"), "{ui:?}");
    assert_eq!(
        rig.scripted.reads.load(SeqCst),
        0,
        "an unowned id never started a read"
    );
}

// The D.6 Add-form hints (WI-1163): the NAMED TARGET is the read's whole
// identity, each half's honest arm moves whole, an unavailable half is part of
// the answer and never the command's error, and a cancel, a lock or a stale
// capture retires it — the same live-read lifecycle as every cluster kind,
// beside the prepare and never its prerequisite.

/// The fixture's hints answer (WI-1163): one whole typed answer — the default
/// environment declared, the namespaces listed — exactly what the read carries,
/// never a reach or a receipt beside it.
fn hints_answer() -> apprafter_core::apps::add_hints::AddHints {
    apprafter_core::apps::add_hints::AddHints {
        default_environment: apprafter_core::apps::add_hints::DefaultEnvironmentHint::Declared {
            env: "dev".into(),
        },
        namespaces: apprafter_core::apps::add_hints::NamespaceHint::Listed {
            names: vec!["apprafter".into(), "default".into()],
        },
    }
}

#[test]
fn d6_command_app_add_hints_moves_the_whole_answer_and_the_target_is_the_kind() {
    let rig = rig(1_000);
    let id = ReadId(93);
    reserve_at_dispatch(&rig, id);
    let page = run({
        let shell = Arc::clone(&rig.shell);
        move || app_add_hints(&shell, "prod".into(), id)
    });
    entered(&rig);
    rig.scripted.release();
    let Ok(hints) = page.recv_timeout(LONG).expect("the read finished") else {
        panic!("the hints read refused");
    };
    assert_eq!(hints, hints_answer(), "{hints:?}");
    // The named target IS the kind: the read ran on exactly that target, and
    // two consumers of one target share one run.
    let last = rig
        .scripted
        .last
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone()
        .expect("the read ran");
    assert_eq!(last.0, "prod");
    assert_eq!(last.1, ReadKind::AddHints);
}

#[test]
fn d6_command_an_unavailable_half_is_part_of_the_answer_whole() {
    // The scripted dispatcher answers BOTH halves unavailable — the honest shape
    // an unreachable target's read carries — and the command still moves it
    // whole: no hint is invented, and the command refuses nothing.
    let rig = rig(1_000);
    rig.scripted
        .set_add_hints(Ok(apprafter_core::apps::add_hints::AddHints {
            default_environment: apprafter_core::apps::add_hints::DefaultEnvironmentHint::Unknown,
            namespaces: apprafter_core::apps::add_hints::NamespaceHint::Unknown,
        }));
    let id = ReadId(94);
    reserve_at_dispatch(&rig, id);
    let page = run({
        let shell = Arc::clone(&rig.shell);
        move || app_add_hints(&shell, "prod".into(), id)
    });
    entered(&rig);
    rig.scripted.release();
    let Ok(hints) = page.recv_timeout(LONG).expect("the read finished") else {
        panic!("an unavailable-halves answer is the answer, never a refusal");
    };
    assert_eq!(
        hints.default_environment,
        apprafter_core::apps::add_hints::DefaultEnvironmentHint::Unknown
    );
    assert_eq!(
        hints.namespaces,
        apprafter_core::apps::add_hints::NamespaceHint::Unknown
    );
}

#[test]
fn d6_command_a_queued_cancel_ends_the_hints_before_the_registry_sees_it() {
    let rig = rig(1_000);
    let id = ReadId(95);
    reserve_at_dispatch(&rig, id);
    rig.shell.page_reads.cancel(id);
    let answer = within("the queued hints read", {
        let shell = Arc::clone(&rig.shell);
        move || app_add_hints(&shell, "prod".into(), id)
    });
    let Err(ui) = answer else {
        panic!("a cancelled hints read answered {answer:?}");
    };
    assert_eq!(ui.code.as_deref(), Some(cancelled_code()), "{ui:?}");
    assert_eq!(
        rig.scripted.reads.load(SeqCst),
        0,
        "the queued cancel never started a read"
    );
}

#[test]
fn d6_command_read_cancel_trips_the_hints_in_flight() {
    let rig = rig(1_000);
    let id = ReadId(96);
    reserve_at_dispatch(&rig, id);
    let page = run({
        let shell = Arc::clone(&rig.shell);
        move || app_add_hints(&shell, "prod".into(), id)
    });
    entered(&rig);
    rig.shell.page_reads.cancel(id);
    let Err(ui) = page.recv_timeout(LONG).expect("the read finished") else {
        panic!("a cancelled hints read answered");
    };
    assert_eq!(ui.code.as_deref(), Some(cancelled_code()), "{ui:?}");
    rig.scripted.release();
}

#[test]
fn d6_command_a_lock_mid_read_cancels_the_hints_and_never_shows_an_answer() {
    let rig = rig(1_000);
    let id = ReadId(97);
    reserve_at_dispatch(&rig, id);
    let page = run({
        let shell = Arc::clone(&rig.shell);
        move || app_add_hints(&shell, "prod".into(), id)
    });
    entered(&rig);
    // The hook's files-lock act: the foreground class closes, the interest goes.
    rig.shell.reads.close_foreground();
    let Err(ui) = page.recv_timeout(LONG).expect("the read finished") else {
        panic!("a closed world answered with hints");
    };
    assert!(
        ui.code.as_deref() == Some(cancelled_code())
            || ui.code.as_deref() == Some("apprafter::desktop::locked"),
        "{ui:?}"
    );
    rig.scripted.release();
}

#[test]
fn d6_command_an_unowned_hints_id_is_refused_and_runs_nothing() {
    let rig = rig(1_000);
    let id = ReadId(98);
    let answer = app_add_hints(&rig.shell, "prod".into(), id);
    let Err(ui) = answer else {
        panic!("an unowned id answered {answer:?}");
    };
    assert_eq!(
        ui.code.as_deref(),
        Some(apprafter_desktop_ipc::errors::INTERNAL),
        "{ui:?}"
    );
    assert!(ui.message.contains("not an owned read"), "{ui:?}");
    assert_eq!(
        rig.scripted.reads.load(SeqCst),
        0,
        "an unowned id never started a read"
    );
}

/// The fixture's exclusive service key: sixteen ASCII lower-hex bytes, the
/// accepted shape.
const SERVICE_KEY: [u8; 16] = *b"0123456789abcdef";

/// The dispatch boundary's own two steps, replayed exactly: capture the admission
/// stamp under the registry's guard, then own the id. Every reservation a test
/// makes goes through here, so the join's captured-stamp demand is exercised in
/// every oracle.
fn reserve_at_dispatch(rig: &Rig, id: ReadId) {
    let stamp = rig
        .shell
        .reads
        .foreground_ticket()
        .expect("admitted at dispatch");
    rig.shell
        .page_reads
        .reserve(id, stamp)
        .expect("the id is free");
}

/// The node command's real body on the rig: the operation it registered.
fn target_ops_start(rig: &Rig, name: &str) -> Result<OpId, UiError> {
    crate::target_ops::start_node_status(&rig.shell, name.to_string())
}

#[test]
fn d5_command_a_node_op_reports_a_missing_target_on_its_lifecycle() {
    let rig = rig(1_000);
    // The real command on the rig's owned store: the operation registers, the
    // executor rechecks its ticket, Core resolves the target against the store
    // as it is — and a name it does not hold ends the operation failed, its own
    // typed refusal on the page's lifecycle (no SSH, no provider anywhere).
    let op = target_ops_start(&rig, "ghost").expect("the op started");
    let ended = |rig: &Rig, op: OpId| {
        let deadline = std::time::Instant::now() + LONG;
        loop {
            let Some(state) = rig
                .shell
                .ops
                .list()
                .into_iter()
                .find(|row| row.op_id == op)
                .map(|row| row.state)
            else {
                panic!("the op vanished from the list");
            };
            if state != OpState::Running {
                return state;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "the node op never ended"
            );
            thread::yield_now();
        }
    };
    assert_eq!(
        ended(&rig, op),
        OpState::Failed,
        "the refused target's op must end failed"
    );
}

/// The real Core path, including its provider lookup and context-resolved SSH.
/// Only this owned executable runs; it uses shell builtins and blocks on a FIFO.
#[cfg(unix)]
#[test]
fn d5_command_lock_and_quit_cancel_real_node_status_in_the_resolved_ssh() {
    use std::os::unix::{ffi::OsStrExt, fs::PermissionsExt};

    for quitting in [false, true] {
        let root = cli_core::owner_only::temp_dir("d5-node-command-").unwrap();
        let bin = root.path().join("bin");
        std::fs::create_dir(&bin).unwrap();
        let ssh = bin.join("ssh");
        std::fs::write(&ssh, "#!/bin/sh\ncase \"$1\" in __probe) exit 0;; esac\nprintf '%s' \"$PATH\" > \"${0%/*}/path\"\n: > \"${0%/*}/started\"\nread value < \"${0%/*}/hold\"\n").unwrap();
        std::fs::set_permissions(&ssh, std::fs::Permissions::from_mode(0o700)).unwrap();
        let fifo = std::ffi::CString::new(bin.join("hold").as_os_str().as_bytes()).unwrap();
        // SAFETY: a live NUL-terminated path in this test's owned directory.
        assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);
        let deadline = std::time::Instant::now() + LONG;
        loop {
            match std::process::Command::new(&ssh).arg("__probe").status() {
                Err(error) if error.raw_os_error() == Some(26) => {
                    assert!(std::time::Instant::now() < deadline, "fixture remains busy");
                    thread::yield_now();
                }
                result => {
                    assert!(result.unwrap().success());
                    break;
                }
            }
        }
        let mut server = mockito::Server::new();
        let route = server.mock("GET", "/v1/servers/42")
            .match_header("authorization", "Bearer fixture-token")
            .with_status(200)
            .with_body(json!({"server": {"id":42,"name":"prod-node","status":"running","labels":{},"public_net":{"ipv4":{"ip":"203.0.113.10"},"ipv6":{"ip":"2001:db8:1::/64"}}}}).to_string())
            .expect(1).create();
        let config = root.path().join("store");
        let context = Context::for_desktop(config.clone(), server.url())
            .with_home_dir(Some(root.path().join("home")))
            .with_request_timeout(Duration::from_secs(60));
        cli_core::save_target(
            &context.store(),
            &cli_core::Target {
                name: "prod".into(),
                config: cli_core::TargetConfig {
                    provider: "hetzner-cloud".into(),
                    ..Default::default()
                },
                credentials: cli_core::TargetCredentials {
                    hetzner_token: Some("fixture-token".into()),
                },
            },
        )
        .unwrap();
        let state = config.join("state/prod/.apprafter");
        std::fs::create_dir_all(&state).unwrap();
        std::fs::write(
            state.join("state.json"),
            r#"{"hetzner_cloud":{"server_id":42,"server_name":"prod-node"}}"#,
        )
        .unwrap();
        let clock = Arc::new(ManualClock::at(T0));
        let settings = SettingsStore::load(root.path(), &*clock);
        settings
            .set(Settings {
                lock_on_start: false,
                ..Settings::default()
            })
            .unwrap();
        let shell = crate::app::Shell::new_with(
            settings,
            Arc::new(FakeAuthenticator::new()),
            clock,
            context,
            ToolSearchPath::known(bin.clone().into_os_string(), PathSource::LoginShell),
            false,
            ShellExtras {
                live_read_permission: Some(Ok(())),
                ..ShellExtras::default()
            },
            |_| {},
        );
        assert!(shell.auth.settled(LONG));
        let op = crate::target_ops::start_node_status(&shell, "prod".into()).unwrap();
        let deadline = std::time::Instant::now() + LONG;
        while !bin.join("started").exists() {
            assert!(
                std::time::Instant::now() < deadline,
                "real node did not reach fixture SSH: {:?}",
                shell.ops.list()
            );
            thread::yield_now();
        }
        assert_eq!(
            std::fs::read_to_string(bin.join("path")).unwrap(),
            bin.to_string_lossy()
        );
        if quitting {
            // begin_quit only closes admission; the exit path owns cancellation
            // and draining of already-running operations.
            shell.on_exit();
            assert!(shell.quitting());
        } else {
            let locked = shell.lock_now();
            assert!(
                shell.lock.is_locked(),
                "lock did not take effect: {locked:?}"
            );
        }
        loop {
            let row = shell
                .ops
                .list()
                .into_iter()
                .find(|row| row.op_id == op)
                .unwrap();
            if row.state != OpState::Running {
                assert_eq!(
                    row.state,
                    OpState::Cancelled,
                    "a timeout or failure is not cancellation"
                );
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "real node SSH did not cancel (quit={quitting}): {:?}",
                shell.ops.list()
            );
            thread::yield_now();
        }
        route.assert();
    }
}

fn ipc_window(
    shell: Arc<crate::app::Shell>,
) -> (
    tauri::App<tauri::test::MockRuntime>,
    tauri::WebviewWindow<tauri::test::MockRuntime>,
) {
    let cell = crate::app::ShellCell::default();
    let app = crate::app::builder(tauri::test::mock_builder(), cell.clone())
        .build(tauri::generate_context!(test = true))
        .unwrap();
    crate::app::install(&app, &cell, shell).unwrap();
    let window = tauri::WebviewWindowBuilder::new(&app, "main", tauri::WebviewUrl::default())
        .build()
        .unwrap();
    (app, window)
}

fn invoke(
    window: &tauri::WebviewWindow<tauri::test::MockRuntime>,
    cmd: &str,
    args: serde_json::Value,
) -> Result<serde_json::Value, serde_json::Value> {
    tauri::test::get_ipc_response(
        window,
        tauri::webview::InvokeRequest {
            cmd: cmd.into(),
            callback: tauri::ipc::CallbackFn(0),
            error: tauri::ipc::CallbackFn(1),
            url: (if cfg!(windows) {
                "http://tauri.localhost"
            } else {
                "tauri://localhost"
            })
            .parse()
            .unwrap(),
            body: tauri::ipc::InvokeBody::Json(args),
            headers: Default::default(),
            invoke_key: tauri::test::INVOKE_KEY.into(),
        },
    )
    .map(|body| body.deserialize().unwrap())
}

#[test]
fn d5_command_actual_invoke_carries_admission_across_the_lock_gate() {
    let rig = rig(1_000);
    let (_app, window) = ipc_window(Arc::clone(&rig.shell));
    *rig.shell.before_live_gate.lock().unwrap() = Some(Box::new(|shell| {
        shell.lock_now();
        shell.unlock().unwrap();
    }));
    let error = invoke(
        &window,
        "cluster_status",
        json!({"target":"prod","readId":71}),
    )
    .unwrap_err();
    assert_eq!(error["code"], cancelled_code());
    assert_eq!(rig.scripted.reads.load(SeqCst), 0);
    reserve_at_dispatch(&rig, ReadId(71));
}

#[test]
fn d5_command_actual_invoke_duplicates_and_malformed_args_preserve_the_original() {
    let rig = rig(1_000);
    let (_app, window) = ipc_window(Arc::clone(&rig.shell));
    let pending = run({
        let window = window.clone();
        move || {
            invoke(
                &window,
                "cluster_status",
                json!({"target":"prod","readId":81}),
            )
        }
    });
    entered(&rig);
    let duplicate =
        invoke(&window, "cluster_top", json!({"target":"prod","readId":81})).unwrap_err();
    assert_eq!(duplicate["code"], "apprafter::desktop::internal");
    assert!(invoke(&window, "cluster_status", json!({"target":42,"readId":81})).is_err());
    assert!(invoke(&window, "cluster_status", json!({"readId":82})).is_err());
    reserve_at_dispatch(&rig, ReadId(82));
    rig.scripted.release();
    assert!(pending.recv_timeout(LONG).unwrap().unwrap()["report"].is_object());
    reserve_at_dispatch(&rig, ReadId(81));
}

#[test]
fn d5_command_the_node_ticket_rejects_a_start_after_a_lock_and_a_stale_stamp() {
    let rig = rig(1_000);
    // A ticket on the open world...
    let stamp = rig.shell.reads.foreground_ticket().expect("admitted");
    assert!(rig.shell.reads.foreground_ticket_valid(stamp));
    // ...ends at the lock: the stamp moves, the ticket is stale, and a start
    // that asks now is refused for the lock's own reason — never a read of a
    // closed world.
    rig.shell.lock_now();
    assert!(
        !rig.shell.reads.foreground_ticket_valid(stamp),
        "the lock left the ticket valid"
    );
    let refused = target_ops_start(&rig, "ghost").unwrap_err();
    assert_eq!(
        refused.code.as_deref(),
        Some("apprafter::desktop::locked"),
        "{refused:?}"
    );
}

#[test]
fn d5_command_the_notifier_answers_honestly_and_the_real_service_persists_the_marks() {
    let rig = rig(1_000);
    // Before the runtime has answered: the honest fixed refusal, never an
    // invented healthy state and never an empty inbox.
    let info = crate::read_commands::notifier_info(&rig.shell).unwrap_err();
    assert_eq!(info.code.as_deref(), Some("apprafter::desktop::internal"));
    assert!(info.message.contains("has not answered yet"), "{info:?}");
    crate::read_commands::inbox_list(&rig.shell).unwrap_err();
    // The one exclusive service the runtime would have opened — here a real
    // one on an owned root, retained on the runtime so the handlers reach it
    // exactly as the started thread grants it. The root is owner-only from
    // its creation (the fixture roots' own maker), as the service demands.
    let root = cli_core::owner_only::temp_dir("read-commands-test").expect("an owned root");
    let service = Arc::new(
        crate::notifier::service::NotifierService::open(
            root.path(),
            crate::notifier::inbox::StoreKey::from_bytes(&SERVICE_KEY).unwrap(),
        )
        .expect("the owned root's service"),
    );
    rig.shell
        .notifier
        .retain_service_for_test(Arc::clone(&service));
    // The real snapshot of a real (empty) store: honestly empty, carried.
    assert_eq!(
        crate::read_commands::inbox_list(&rig.shell).unwrap(),
        Vec::<InboxItem>::new()
    );
    // A real preference, persisted by the exclusive service and read back
    // through its own snapshot.
    crate::read_commands::notifier_set_target(&rig.shell, "prod".into(), false).unwrap();
    assert!(
        !service.toggle_snapshot().enabled("prod", None),
        "the preference did not persist"
    );
    // Marks on ids the store does not hold: a no-op success, the store's own
    // answer.
    crate::read_commands::inbox_mark(&rig.shell, vec![InboxId("absent".into())], true).unwrap();
    crate::read_commands::inbox_mark_all_read(&rig.shell).unwrap();
}

/// The store's own unreachable sentence for the NAMED target, for the observation
/// samples that mint its offline entry: the engine matches the report's header
/// target against the observed one.
fn unreachable_report(target: &str, at: u64) -> crate::notifier::reader::SampledReport {
    let mut report = status_report_with(
        ClusterReach::Unreachable {
            error: UiError {
                code: Some("apprafter::cluster::kube_failed".into()),
                message: "no answer within the bound".into(),
                help: None,
                causes: Vec::new(),
                fields: Default::default(),
            },
        },
        Health::Failing,
    );
    report.target.name = target.to_string();
    crate::notifier::reader::SampledReport {
        report,
        checked_at: at,
    }
}

#[test]
fn d5_command_the_inbox_survives_a_restart_with_its_read_state() {
    let rig = rig(1_000);
    let root = cli_core::owner_only::temp_dir("read-commands-restart").unwrap();
    let key = crate::notifier::inbox::StoreKey::from_bytes(&SERVICE_KEY).unwrap();
    let service = Arc::new(
        crate::notifier::service::NotifierService::open(root.path(), key.clone())
            .expect("the owned root's service"),
    );
    rig.shell
        .notifier
        .retain_service_for_test(Arc::clone(&service));

    // ≥2 REAL entries, minted by the service's own observation pipeline: two
    // unreachable actual checks per target make each target offline — one row
    // per target, the reach-episode fold keeping a target's episode history in
    // its own row.
    let cadence = 60_000;
    let observe = |service: &Arc<crate::notifier::service::NotifierService>,
                   target: &str,
                   report: StatusReport,
                   at: u64| {
        service
            .observe(
                target,
                crate::notifier::service::ObserveInput {
                    sampled: &crate::notifier::reader::SampledReport {
                        report,
                        checked_at: at,
                    },
                    effective_cadence_ms: cadence,
                    found_at: at,
                    mode: crate::notifier::engine::ObservationMode::ActualCheck {
                        effective_cadence_ms: cadence,
                    },
                    cause: None,
                    last_contact: None,
                },
            )
            .expect("the observation commits");
    };
    let first = unreachable_report("prod", 1_700_000_200_000);
    observe(&service, "prod", first.report, first.checked_at);
    let second = unreachable_report("prod", 1_700_000_260_000);
    observe(&service, "prod", second.report, second.checked_at);
    let third = unreachable_report("staging", 1_700_000_320_000);
    observe(&service, "staging", third.report, third.checked_at);
    let fourth = unreachable_report("staging", 1_700_000_380_000);
    observe(&service, "staging", fourth.report, fourth.checked_at);

    // The real handler lists the real, nonempty inbox.
    let items = crate::read_commands::inbox_list(&rig.shell).unwrap();
    assert!(
        items.len() >= 2,
        "the pipeline minted the entries: {items:?}"
    );
    let offline = items
        .iter()
        .find(|entry| entry.target == "prod" && entry.kind == InboxKind::Offline)
        .expect("prod's offline entry");
    assert!(!offline.read, "a new entry is unread");
    let offline_id = offline.id.clone();

    // Real marks through the handlers: INDIVIDUAL true AND false, per entry.
    let staging_id = items
        .iter()
        .find(|entry| entry.target == "staging")
        .expect("the staging entry")
        .id
        .clone();
    crate::read_commands::inbox_mark(&rig.shell, vec![offline_id.clone()], true).unwrap();
    let after = crate::read_commands::inbox_list(&rig.shell).unwrap();
    assert!(
        after
            .iter()
            .find(|entry| entry.id == offline_id)
            .is_some_and(|entry| entry.read),
        "the named mark (true) did not take: {after:?}"
    );
    crate::read_commands::inbox_mark(&rig.shell, vec![staging_id.clone()], true).unwrap();
    let after = crate::read_commands::inbox_list(&rig.shell).unwrap();
    assert!(
        after
            .iter()
            .find(|entry| entry.id == staging_id)
            .is_some_and(|entry| entry.read),
        "the named mark (true) did not take: {after:?}"
    );
    // Then everything, unread entries included.
    crate::read_commands::inbox_mark_all_read(&rig.shell).unwrap();
    assert!(
        crate::read_commands::inbox_list(&rig.shell)
            .unwrap()
            .iter()
            .all(|entry| entry.read),
        "mark-all did not take"
    );
    // And one INDIVIDUAL false, AFTER the mark-all: the last write per id wins.
    crate::read_commands::inbox_mark(&rig.shell, vec![staging_id.clone()], false).unwrap();
    let after = crate::read_commands::inbox_list(&rig.shell).unwrap();
    assert!(
        after
            .iter()
            .find(|entry| entry.id == staging_id)
            .is_some_and(|entry| !entry.read),
        "the individual false did not take: {after:?}"
    );
    // A real preference, persisted with the marks.
    crate::read_commands::notifier_set_target(&rig.shell, "prod-eu".into(), false).unwrap();

    // Quit refuses further commands; after every writer owner goes the SAME
    // root/key reopens. This is native service persistence, not a GUI restart.
    assert!(rig.shell.begin_quit());
    assert_eq!(
        crate::read_commands::inbox_list(&rig.shell)
            .unwrap_err()
            .code
            .as_deref(),
        Some("apprafter::desktop::closing")
    );
    drop(service);
    rig.shell.notifier.release_service_for_test();
    let reopened = crate::notifier::service::NotifierService::open(root.path(), key)
        .expect("the service reopens after its owners are gone");
    let snapshot = reopened
        .snapshot(1_700_000_500_000)
        .expect("the durable snapshot");
    assert_eq!(
        snapshot.items.len(),
        items.len(),
        "the entries survived the restart"
    );
    let survived = snapshot
        .items
        .iter()
        .find(|entry| entry.id == offline_id)
        .expect("the offline entry survived");
    assert!(survived.read, "the named mark survived the restart");
    let staging = snapshot
        .items
        .iter()
        .find(|entry| entry.id == staging_id)
        .expect("the staging entry survived");
    assert!(
        !staging.read,
        "the individual false survived the restart: {staging:?}"
    );
    // mark-all then took everything the false left unread.
    assert!(
        reopened.mark_all_read(1_700_000_500_001).is_ok(),
        "mark-all answers after the restart"
    );
    assert!(
        !reopened.toggle_snapshot().enabled("prod-eu", None),
        "the preference survived the restart"
    );
    // Unknown ids stay a no-op after the restart, as the store answers.
    reopened
        .mark(&[InboxId("absent".into())], true, 1_700_000_400_001)
        .expect("an unknown id is a no-op");
}

#[test]
fn d5_command_b24_an_accepted_top_read_records_the_durable_contact() {
    let rig = rig(1_000);
    let root = cli_core::owner_only::temp_dir("b24-command-top-contact").expect("an owned root");
    let service = Arc::new(
        crate::notifier::service::NotifierService::open(
            root.path(),
            crate::notifier::inbox::StoreKey::from_bytes(&SERVICE_KEY).unwrap(),
        )
        .expect("the owned root's service"),
    );
    rig.shell
        .notifier
        .retain_service_for_test(Arc::clone(&service));
    let id = ReadId(31);
    reserve_at_dispatch(&rig, id);
    let page = run({
        let shell = Arc::clone(&rig.shell);
        move || crate::read_commands::cluster_top(&shell, "prod".into(), id)
    });
    entered(&rig);
    rig.clock.set(5_000);
    rig.scripted.release();
    let answer = page.recv_timeout(LONG).expect("the read finished");
    let Ok(envelope) = answer else {
        panic!("the top read answered {answer:?}");
    };
    // The receipt instant is the stamp, and the dispatcher's NoNodes answer
    // is one of Top's three honest answered outcomes (B24).
    assert_eq!(envelope.at, 5_000);
    let saved = service
        .observation("prod", 60_000)
        .expect("readable")
        .expect("the contact frame");
    assert_eq!(saved.last_contact, Some(5_000));
    assert_eq!(saved.checked_at, None, "a contact is not an actual check");
    // The same owned store reopens with the contact the COMMAND recorded.
    drop(service);
    rig.shell.notifier.release_service_for_test();
    let reopened = crate::notifier::service::NotifierService::open(
        root.path(),
        crate::notifier::inbox::StoreKey::from_bytes(&SERVICE_KEY).unwrap(),
    )
    .expect("the reopened service");
    let saved = reopened
        .observation("prod", 60_000)
        .expect("readable")
        .expect("the frame survived");
    assert_eq!(saved.last_contact, Some(5_000));
}

#[test]
fn d5_command_b24_contact_classification_follows_core_explicit_reach() {
    use apprafter_core::cluster::ClusterReach;
    use apprafter_core::platform::PlatformReport;
    use apprafter_core::top::TopRead;
    use apprafter_core::UiError;
    let ui = || UiError {
        code: None,
        message: String::new(),
        help: None,
        causes: Vec::new(),
        fields: Default::default(),
    };
    // Status: only an explicitly Reached report is contact — the cycle's
    // own B24 rule; Unreachable and Failed never fabricate it.
    assert!(crate::read_commands::read_proves_contact(
        &ReadAnswer::Status {
            report: Box::new(status_report_with(ClusterReach::Reached, Health::Unknown)),
            checked_at: 1,
        }
    ));
    assert!(!crate::read_commands::read_proves_contact(
        &ReadAnswer::Status {
            report: Box::new(status_report_with(
                ClusterReach::Unreachable { error: ui() },
                Health::Failing,
            )),
            checked_at: 1,
        }
    ));
    assert!(!crate::read_commands::read_proves_contact(
        &ReadAnswer::Status {
            report: Box::new(status_report_with(
                ClusterReach::Failed { error: ui() },
                Health::Unknown
            )),
            checked_at: 1,
        }
    ));
    // Top's three honest outcomes and Platform's two all mean the cluster
    // answered (the envelope says so; NotBootstrapped is "answered", B78).
    assert!(crate::read_commands::read_proves_contact(&ReadAnswer::Top(
        TopRead::NoNodes
    )));
    assert!(crate::read_commands::read_proves_contact(
        &ReadAnswer::Platform(Box::new(PlatformReport { stack: None }))
    ));
}

#[test]
fn d5_command_b24_a_status_contact_stamps_the_callers_sample_not_the_receipt() {
    let rig = rig(1_000);
    let root = cli_core::owner_only::temp_dir("b24-command-status-stamp").expect("an owned root");
    let service = Arc::new(
        crate::notifier::service::NotifierService::open(
            root.path(),
            crate::notifier::inbox::StoreKey::from_bytes(&SERVICE_KEY).unwrap(),
        )
        .expect("the owned root's service"),
    );
    rig.shell
        .notifier
        .retain_service_for_test(Arc::clone(&service));
    let id = ReadId(41);
    reserve_at_dispatch(&rig, id);
    let page = run({
        let shell = Arc::clone(&rig.shell);
        move || crate::read_commands::cluster_status(&shell, "prod".into(), id)
    });
    entered(&rig);
    rig.clock.set(5_000);
    rig.scripted.release();
    let answer = page.recv_timeout(LONG).expect("the read finished");
    let Ok(envelope) = answer else {
        panic!("the status read answered {answer:?}");
    };
    // The receipt stays LiveRead::at; the contact stamp is the sample's own.
    assert_eq!(envelope.at, 5_000);
    let saved = service
        .observation("prod", 60_000)
        .expect("readable")
        .expect("the contact frame");
    assert_eq!(
        saved.last_contact,
        Some(1_000),
        "the genuine checked_at stamps"
    );
    assert_eq!(saved.checked_at, None);
}

#[test]
fn d5_command_b24_an_accepted_platform_read_records_the_durable_contact() {
    let rig = rig(1_000);
    let root = cli_core::owner_only::temp_dir("b24-command-platform").expect("an owned root");
    let service = Arc::new(
        crate::notifier::service::NotifierService::open(
            root.path(),
            crate::notifier::inbox::StoreKey::from_bytes(&SERVICE_KEY).unwrap(),
        )
        .expect("the owned root's service"),
    );
    rig.shell
        .notifier
        .retain_service_for_test(Arc::clone(&service));
    let id = ReadId(43);
    reserve_at_dispatch(&rig, id);
    let page = run({
        let shell = Arc::clone(&rig.shell);
        move || crate::read_commands::platform_show(&shell, "prod".into(), id)
    });
    entered(&rig);
    rig.clock.set(5_000);
    rig.scripted.release();
    let answer = page.recv_timeout(LONG).expect("the read finished");
    let Ok(envelope) = answer else {
        panic!("the platform read answered {answer:?}");
    };
    // The receipt is the stamp: a platform answer carries no sample stamp,
    // and `NotBootstrapped` (no stack) is still "the cluster answered".
    assert_eq!(envelope.at, 5_000);
    let saved = service
        .observation("prod", 60_000)
        .expect("readable")
        .expect("the contact frame");
    assert_eq!(saved.last_contact, Some(5_000));
    assert_eq!(saved.checked_at, None);
}

#[test]
fn d5_command_b24_a_held_read_cancelled_by_the_lock_records_no_contact() {
    let rig = rig(1_000);
    let root = cli_core::owner_only::temp_dir("b24-command-held-cancel").expect("an owned root");
    let service = Arc::new(
        crate::notifier::service::NotifierService::open(
            root.path(),
            crate::notifier::inbox::StoreKey::from_bytes(&SERVICE_KEY).unwrap(),
        )
        .expect("the owned root's service"),
    );
    rig.shell
        .notifier
        .retain_service_for_test(Arc::clone(&service));
    let id = ReadId(45);
    reserve_at_dispatch(&rig, id);
    let page = run({
        let shell = Arc::clone(&rig.shell);
        move || crate::read_commands::cluster_status(&shell, "prod".into(), id)
    });
    entered(&rig);
    // The lock's act while the read is HELD: the admission retires and the
    // interest goes — the answer is the cancelled error, never a report.
    rig.shell.reads.close_foreground();
    let answer = page.recv_timeout(LONG).expect("the read finished");
    let Err(ui) = answer else {
        panic!("a cancelled held read answered {answer:?}");
    };
    // The closed world answers the lock's own word (cancelled or locked —
    // the close both trips the interest and drops the run): either way the
    // read never showed a report and records nothing.
    assert!(
        ui.code.as_deref() == Some(cancelled_code())
            || ui.code.as_deref() == Some("apprafter::desktop::locked"),
        "{ui:?}"
    );
    rig.scripted.release();
    assert!(
        service
            .observation("prod", 60_000)
            .expect("readable")
            .is_none(),
        "a cancelled held read records nothing, durable and published"
    );
}

#[test]
fn d5_command_b24_a_queued_cancelled_read_records_no_contact() {
    let rig = rig(1_000);
    let root = cli_core::owner_only::temp_dir("b24-command-queued-cancel").expect("an owned root");
    let service = Arc::new(
        crate::notifier::service::NotifierService::open(
            root.path(),
            crate::notifier::inbox::StoreKey::from_bytes(&SERVICE_KEY).unwrap(),
        )
        .expect("the owned root's service"),
    );
    rig.shell
        .notifier
        .retain_service_for_test(Arc::clone(&service));
    let id = ReadId(47);
    reserve_at_dispatch(&rig, id);
    rig.shell.page_reads.cancel(id);
    let answer = within("the queued read", {
        let shell = Arc::clone(&rig.shell);
        move || crate::read_commands::cluster_status(&shell, "prod".into(), id)
    });
    let Err(ui) = answer else {
        panic!("a queued-cancelled read answered {answer:?}");
    };
    assert_eq!(ui.code.as_deref(), Some(cancelled_code()), "{ui:?}");
    assert_eq!(
        rig.scripted.reads.load(SeqCst),
        0,
        "the cancelled read never started"
    );
    assert!(
        service
            .observation("prod", 60_000)
            .expect("readable")
            .is_none(),
        "a queued-cancelled read records nothing"
    );
}

#[test]
fn d6_command_two_app_list_commands_of_one_scope_share_one_run_and_its_answer() {
    // WI-1158: the scope rode in the kind, so an identical scope on one target is the
    // SAME coalescing identity as before — one underlying read, one answer for both
    // consumers, and one dispatcher entry the second command joins mid-flight.
    let rig = rig(1_000);
    rig.scripted.set_apps(Ok(vec![app_row("web")]));
    let first = ReadId(80);
    reserve_at_dispatch(&rig, first);
    let page = run({
        let shell = Arc::clone(&rig.shell);
        move || app_list(&shell, "prod".into(), AppListScope::default(), first)
    });
    entered(&rig);
    let second = ReadId(81);
    reserve_at_dispatch(&rig, second);
    let joined = run({
        let shell = Arc::clone(&rig.shell);
        move || app_list(&shell, "prod".into(), AppListScope::default(), second)
    });
    // The join waits on the SAME held run: no second dispatcher entry, no second read.
    assert_eq!(
        rig.scripted.reads.load(SeqCst),
        1,
        "one run for an identical scope"
    );
    rig.scripted.release();
    for page in [page, joined] {
        let Ok(envelope) = page.recv_timeout(LONG).expect("the read finished") else {
            panic!("a shared app list answered cancelled");
        };
        assert_eq!(envelope.report.as_ref().map(Vec::len), Some(1));
    }
}

#[test]
fn d6_command_a_different_app_list_scope_is_a_different_run_never_its_answer() {
    // WI-1158: the scope IS the identity — a wider browse of the same target, while
    // the default read is still in flight, is its own run: a second dispatcher entry
    // carrying the WIDER scope's kind, whose answer can never be served to the
    // narrower read or the reverse.
    let rig = rig(1_000);
    rig.scripted.set_apps(Ok(vec![app_row("web")]));
    let first = ReadId(82);
    reserve_at_dispatch(&rig, first);
    let page = run({
        let shell = Arc::clone(&rig.shell);
        move || app_list(&shell, "prod".into(), AppListScope::default(), first)
    });
    entered(&rig);
    let second = ReadId(83);
    reserve_at_dispatch(&rig, second);
    let wider = run({
        let shell = Arc::clone(&rig.shell);
        move || {
            app_list(
                &shell,
                "prod".into(),
                AppListScope::new("ops", true, false),
                second,
            )
        }
    });
    entered_runs(&rig, 2);
    assert_eq!(
        rig.scripted.reads.load(SeqCst),
        2,
        "two scopes are two runs, even overlapped"
    );
    // The wider run's dispatcher call carried the wider scope's kind: the identity is
    // the payload, never a mutable last-selected scope.
    awaited_last_kind(
        &rig,
        ReadKind::Apps {
            scope: AppListScope::new("ops", true, false),
        },
    );
    rig.scripted.release();
    for page in [page, wider] {
        let Ok(envelope) = page.recv_timeout(LONG).expect("the read finished") else {
            panic!("a scoped app list answered cancelled");
        };
        assert_eq!(envelope.report.as_ref().map(Vec::len), Some(1));
    }
}

#[test]
fn d6_command_an_app_status_command_carries_its_scope_to_the_dispatcher() {
    // WI-1158: the drill-in runs under the visibility its row was surfaced with — the
    // command builds the canonical scope and the dispatcher's kind carries it beside
    // the registration and the pick.
    let rig = rig(1_000);
    let id = ReadId(84);
    reserve_at_dispatch(&rig, id);
    let page = run({
        let shell = Arc::clone(&rig.shell);
        move || {
            app_status(
                &shell,
                "prod".into(),
                "web-prod".into(),
                None,
                AppListScope::new("apps", false, true),
                id,
            )
        }
    });
    entered_runs(&rig, 1);
    awaited_last_kind(
        &rig,
        ReadKind::AppStatus {
            registration: "web-prod".into(),
            workload: None,
            scope: AppListScope::new("apps", false, true),
        },
    );
    rig.scripted.release();
    let Ok(envelope) = page.recv_timeout(LONG).expect("the read finished") else {
        panic!("a scoped app status answered cancelled");
    };
    assert_eq!(envelope.reach, ClusterReach::Reached, "{envelope:?}");
}

#[test]
fn d6_command_an_app_status_envelope_moves_the_whole_typed_answer_bundle_included() {
    // WI-1161: the envelope is the typed answer's transport, never a desktop-side
    // rebuild — the bundle overview (the two namespace-scoped bulk reads' typed facts,
    // a denied pod list INCLUDED as the denial it is) and the rows' own Argo health
    // beside the fold move back whole, exactly as Core answered them.
    use apprafter_core::apps::{
        BundleSummary, RegistrationStatus, SelectedWorkload, SiblingFacts, SummaryListRead,
        WorkloadSummaryRow,
    };

    let row = AppListRow {
        argo_health: Some("Degraded".into()),
        ..app_row("api-prod")
    };
    let mut sibling = app_row("api-staging");
    sibling.argo_health = Some("Healthy".into());
    sibling.health = AppListHealth::Bundle {
        fold: BundleHealth {
            worst: "Progressing".into(),
            worst_count: 1,
            total: 1,
            pinned: 0,
        },
    };
    let answer = NamedRegistration::Found {
        status: Box::new(RegistrationStatus {
            row,
            application: Some("api".into()),
            workloads: Vec::new(),
            operations_eligible: true,
            siblings: SiblingFacts::Listed {
                rows: vec![sibling],
            },
            target_revision: None,
            sync_revision: None,
            project: None,
            source_path: None,
            argo_health: None,
            conditions: None,
            history: None,
            resources: None,
            // The overview with an INDEPENDENT pod denial: the CR facts answered, the
            // pod list was refused — the denial rides typed, never folded into a zero.
            bundle: Some(BundleSummary::Read {
                namespace: "api".into(),
                crs: SummaryListRead::Listed,
                pods: SummaryListRead::Denied {
                    reason: KubeErrorKind::Forbidden,
                },
                rows: vec![WorkloadSummaryRow {
                    name: "api".into(),
                    phase: Some("Ready".into()),
                    image: Some("host.example/api:1.0".into()),
                    pods: None,
                }],
            }),
            selected: SelectedWorkload::NotRequested,
        }),
    };
    let wire = serde_json::to_value(&answer).expect("the answer serializes");
    assert_eq!(
        wire["status"]["bundle"],
        json!({
            "bundle": "read",
            "namespace": "api",
            "crs": { "read": "listed" },
            "pods": { "read": "denied", "reason": "forbidden" },
            "rows": [{
                "name": "api",
                "phase": "Ready",
                "image": "host.example/api:1.0",
            }],
        }),
        "the overview's wire shape: the denial typed, the measured-absent pods absent"
    );
    assert_eq!(
        wire["status"]["row"]["argoHealth"],
        json!("Degraded"),
        "the registration's OWN verdict rides the row beside the fold"
    );

    let rig = rig(1_000);
    rig.scripted.set_app_status(Ok(answer.clone()));
    let id = ReadId(85);
    reserve_at_dispatch(&rig, id);
    let page = run({
        let shell = Arc::clone(&rig.shell);
        move || {
            app_status(
                &shell,
                "prod".into(),
                "api-prod".into(),
                None,
                AppListScope::default(),
                id,
            )
        }
    });
    entered_runs(&rig, 1);
    rig.scripted.release();
    let Ok(envelope) = page.recv_timeout(LONG).expect("the read finished") else {
        panic!("a healthy app status answered cancelled");
    };
    assert_eq!(envelope.reach, ClusterReach::Reached, "{envelope:?}");
    // The WHOLE answer, moved back whole: no desktop-side rebuild dropped or reshaped a
    // fact — the overview and the row's own verdict arrive byte-for-byte as scripted.
    assert_eq!(envelope.report, Some(answer), "{envelope:?}");
    assert_eq!(envelope.at, T0, "the receipt is the shell's clock");
}
