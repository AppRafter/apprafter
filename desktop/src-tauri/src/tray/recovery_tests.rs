// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The recovery leaf and actor's owned-fixture proofs (WI-949): the
//! injected monotonic clock, dispatch seam and window asks drive the REAL
//! actor — every timing fact is the fixture's own instant, no wait is a
//! sleep, and every poll is bounded (a timeout is an observed failure).
//! The pure-leaf identity rules run against the leaf directly, no thread.

use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::SeqCst};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use super::{
    run_attempt, AttemptOutcome, DispatchRefused, Job, JobDispatch, RecoveryActor, RecoveryHandle,
    WindowOps, EPISODE_CAP, MAX_DISPATCH_FAILURES, OBSERVATION_BUDGET,
};

/// One bounded real-time wait for a predicate; a timeout is a failure,
/// never a pass.
fn within(what: &str, bound: Duration, ready: impl Fn() -> bool) {
    let deadline = Instant::now() + bound;
    while !ready() {
        assert!(Instant::now() < deadline, "{what} never happened");
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// The injected monotonic clock: a manual offset over one real origin.
/// Every advance notifies the actor's wake — the park contract.
struct ManualNow {
    offset_ms: AtomicU64,
    origin: Instant,
    wake: Arc<Condvar>,
    shared: Mutex<Option<std::sync::Weak<super::Shared>>>,
}

impl ManualNow {
    fn new(wake: Arc<Condvar>) -> Arc<Self> {
        Arc::new(Self {
            offset_ms: AtomicU64::new(0),
            origin: Instant::now(),
            wake,
            shared: Mutex::new(None),
        })
    }

    fn bind(&self, shared: &Arc<super::Shared>) {
        *self
            .shared
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(Arc::downgrade(shared));
    }

    fn advance(&self, ms: u64) {
        let shared = self
            .shared
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_ref()
            .and_then(std::sync::Weak::upgrade);
        if let Some(shared) = shared {
            let _leaf = shared.lock_leaf();
            self.offset_ms.fetch_add(ms, SeqCst);
            self.wake.notify_all();
        } else {
            self.offset_ms.fetch_add(ms, SeqCst);
            self.wake.notify_all();
        }
    }

    fn instant(&self) -> Instant {
        self.origin + Duration::from_millis(self.offset_ms.load(SeqCst))
    }
}

/// The recording dispatch seam: jobs queue in order and run only when the
/// fixture runs them; a refuse switch answers every ask with the typed
/// refusal without queueing. Only ACCEPTED dispatches count as queued;
/// refused asks are counted separately as asks.
#[derive(Default)]
struct RecordedDispatch {
    jobs: Mutex<Vec<Job>>,
    asks: AtomicUsize,
    queued_total: AtomicUsize,
    refuse: AtomicBool,
}

impl RecordedDispatch {
    fn queued(&self) -> usize {
        self.jobs.lock().expect("the job queue").len()
    }

    /// Runs the OLDEST queued job (FIFO — the demand order is the run
    /// order), if any; answers whether one ran.
    fn run_one(&self) -> bool {
        let job = {
            let mut jobs = self.jobs.lock().expect("the job queue");
            if jobs.is_empty() {
                return false;
            }
            jobs.remove(0)
        };
        job();
        true
    }
}

impl JobDispatch for RecordedDispatch {
    fn dispatch(&self, job: Job) -> Result<(), DispatchRefused> {
        self.asks.fetch_add(1, SeqCst);
        if self.refuse.load(SeqCst) {
            return Err(DispatchRefused);
        }
        self.queued_total.fetch_add(1, SeqCst);
        self.jobs.lock().expect("the job queue").push(job);
        Ok(())
    }
}

/// The recording window asks: every counter, answer and refusal is the
/// fixture's own; the effect reads only these.
#[derive(Default)]
struct RecordedOps {
    unminimize_calls: AtomicUsize,
    reveal_calls: AtomicUsize,
    visible_calls: AtomicUsize,
    minimized_calls: AtomicUsize,
    visible: AtomicBool,
    reveal_fails: AtomicBool,
    unminimize_fails: AtomicBool,
    minimized_supported: AtomicBool,
    minimized: AtomicBool,
}

impl WindowOps for RecordedOps {
    fn unminimize(&self) -> Result<(), String> {
        self.unminimize_calls.fetch_add(1, SeqCst);
        if self.unminimize_fails.load(SeqCst) {
            Err("unminimize refused".into())
        } else {
            Ok(())
        }
    }

    fn reveal(&self) -> Result<(), String> {
        self.reveal_calls.fetch_add(1, SeqCst);
        if self.reveal_fails.load(SeqCst) {
            Err("reveal refused".into())
        } else {
            Ok(())
        }
    }

    fn visible(&self) -> bool {
        self.visible_calls.fetch_add(1, SeqCst);
        self.visible.load(SeqCst)
    }

    fn minimized_supported(&self) -> bool {
        self.minimized_supported.load(SeqCst)
    }

    fn minimized(&self) -> bool {
        self.minimized_calls.fetch_add(1, SeqCst);
        self.minimized.load(SeqCst)
    }
}

/// The started actor over its recording injections.
struct Rig {
    clock: Arc<ManualNow>,
    dispatch: Arc<RecordedDispatch>,
    ops: Arc<RecordedOps>,
    quits: Arc<AtomicUsize>,
    handle: RecoveryHandle,
}

fn rig() -> Rig {
    let wake = Arc::new(Condvar::new());
    let clock = ManualNow::new(Arc::clone(&wake));
    let ops = Arc::new(RecordedOps::default());
    let dispatch = Arc::new(RecordedDispatch::default());
    let quits = Arc::new(AtomicUsize::new(0));
    let now: Arc<dyn Fn() -> Instant + Send + Sync> = {
        let clock = Arc::clone(&clock);
        Arc::new(move || clock.instant())
    };
    let quit: Arc<dyn Fn() + Send + Sync> = {
        let quits = Arc::clone(&quits);
        Arc::new(move || {
            quits.fetch_add(1, SeqCst);
        })
    };
    let ops_dyn: Arc<dyn WindowOps> = ops.clone();
    let dispatch_dyn: Arc<dyn JobDispatch> = dispatch.clone();
    let handle = RecoveryActor::start(ops_dyn, dispatch_dyn, quit, now, wake)
        .expect("the recovery actor starts");
    clock.bind(&handle.shared);
    Rig {
        clock,
        dispatch,
        ops,
        quits,
        handle,
    }
}

/// R4's timing: attempt 1 immediately, retries 250 ms and 750 ms after
/// the previous attempt's end, and the non-resetting cap requests quit
/// exactly once and then goes terminal.
#[test]
fn attempts_run_immediately_then_after_250_then_750_and_the_cap_requests_quit() {
    let rig = rig();
    assert!(
        rig.ops.reveal_calls.load(SeqCst) == 0,
        "no effect before a demand"
    );
    assert!(rig.handle.request(), "the first demand arms");
    within("the first attempt", Duration::from_secs(2), || {
        rig.dispatch.queued() == 1
    });
    rig.dispatch.run_one();
    within(
        "the first attempt completed",
        Duration::from_secs(2),
        || rig.ops.reveal_calls.load(SeqCst) == 1,
    );
    // Hidden after the effect: the retry is due 250 ms after the end.
    rig.clock.advance(249);
    rig.clock.advance(0); // let the actor re-plan at the advanced instant
    std::thread::sleep(Duration::from_millis(10));
    assert_eq!(rig.dispatch.queued(), 0, "the first job was consumed");
    assert_eq!(
        rig.dispatch.queued_total.load(SeqCst),
        1,
        "the 250 ms retry is not yet due"
    );
    rig.clock.advance(2);
    within("the second attempt", Duration::from_secs(2), || {
        rig.dispatch.queued() == 1 && rig.dispatch.queued_total.load(SeqCst) == 2
    });
    rig.dispatch.run_one();
    within(
        "the second attempt completed",
        Duration::from_secs(2),
        || rig.ops.reveal_calls.load(SeqCst) == 2,
    );
    rig.clock.advance(749);
    rig.clock.advance(0);
    std::thread::sleep(Duration::from_millis(10));
    assert_eq!(
        rig.dispatch.queued_total.load(SeqCst),
        2,
        "the 750 ms retry is not yet due"
    );
    rig.clock.advance(2);
    within("the third attempt", Duration::from_secs(2), || {
        rig.dispatch.queued() == 1 && rig.dispatch.queued_total.load(SeqCst) == 3
    });
    rig.dispatch.run_one();
    within(
        "the third attempt completed",
        Duration::from_secs(2),
        || rig.ops.reveal_calls.load(SeqCst) == 3,
    );
    // Attempts are exhausted; only the cap can end the episode. Repeated
    // demands never reset it: the quit lands at the episode's own 10 s.
    assert!(
        rig.handle.request(),
        "a demand during an exhausted episode persists"
    );
    rig.clock.advance((EPISODE_CAP.as_millis() as u64) + 1);
    within("the cap's quit request", Duration::from_secs(2), || {
        rig.quits.load(SeqCst) == 1
    });
    assert_eq!(
        rig.quits.load(SeqCst),
        1,
        "the quit is requested exactly once"
    );
    assert!(
        !rig.handle.request(),
        "terminal: no demand arms after the cap"
    );
}

/// A successful result with no newer demand consumes the demand and goes
/// idle; visible-with-unsupported-query carries the explicit uncertainty.
#[test]
fn a_success_consumes_the_demand_and_visible_without_a_trusted_query_stays_uncertain() {
    let rig = rig();
    rig.ops.visible.store(true, SeqCst);
    // The minimized query is untrusted here: uncertainty, never certification.
    assert!(!rig.ops.minimized_supported.load(SeqCst));
    assert!(rig.handle.request());
    within("the attempt", Duration::from_secs(2), || {
        rig.dispatch.queued() == 1
    });
    rig.dispatch.run_one();
    within("the success completed", Duration::from_secs(2), || {
        rig.ops.reveal_calls.load(SeqCst) == 1
    });
    // Idle: the episode ended, and a fresh demand opens a fresh episode
    // with its own immediate attempt.
    std::thread::sleep(Duration::from_millis(10));
    rig.clock.advance((EPISODE_CAP.as_millis() as u64) + 1);
    std::thread::sleep(Duration::from_millis(10));
    assert_eq!(
        rig.quits.load(SeqCst),
        0,
        "an idle episode never reaches the cap"
    );
    assert!(rig.handle.request(), "a fresh demand opens a fresh episode");
    within("the fresh attempt", Duration::from_secs(2), || {
        rig.dispatch.queued() == 1 && rig.dispatch.queued_total.load(SeqCst) == 2
    });
    rig.dispatch.run_one();
}

/// The one physically owning reservation: a stuck job keeps it across
/// observation timeouts and repeated demands — no replacement from a
/// logical timeout — and a late real completion still frees it.
#[test]
fn a_stuck_job_keeps_the_reservation_until_its_real_completion() {
    let rig = rig();
    assert!(rig.handle.request());
    within("the stuck attempt", Duration::from_secs(2), || {
        rig.dispatch.queued() == 1
    });
    // Demands during the occupied job persist — coalesced to the one bit.
    for _ in 0..5 {
        assert!(
            rig.handle.request(),
            "a demand during an occupied job persists"
        );
    }
    // The observation budget expires ON THE INJECTED CLOCK (one clock):
    // scheduled, but never replacing.
    rig.clock
        .advance((OBSERVATION_BUDGET.as_millis() as u64) + 1);
    within("the observation timeout", Duration::from_secs(2), || {
        rig.handle
            .shared
            .lock_leaf()
            .job
            .as_ref()
            .is_some_and(|occupied| occupied.timed_out)
    });
    rig.clock.advance(OBSERVATION_BUDGET.as_millis() as u64 + 1);
    std::thread::sleep(Duration::from_millis(10));
    assert_eq!(
        rig.dispatch.queued_total.load(SeqCst),
        1,
        "no replacement job from a logical timeout"
    );
    // The stuck job's real completion frees the slot and schedules the
    // retained demand's next attempt.
    assert!(rig.dispatch.run_one(), "the stuck job still runs");
    rig.clock.advance(251);
    within(
        "the retained demand's attempt",
        Duration::from_secs(2),
        || rig.dispatch.queued() == 1,
    );
    assert_eq!(
        rig.dispatch.queued_total.load(SeqCst),
        2,
        "exactly one more attempt"
    );
}

/// The leaf's identity rules, pure: a completion with another identity is
/// a late result and changes nothing; after the terminal fact nothing
/// acts at all.
#[test]
fn late_and_terminal_completions_change_nothing() {
    let mut leaf = super::Leaf::fresh();
    let t0 = Instant::now();
    assert!(leaf.request(t0));
    let (episode, job) = leaf.begin(t0).expect("the first attempt begins");
    leaf.marked(episode, job);
    // A completion naming another job is late: nothing frees, nothing
    // schedules, the demand stays.
    assert!(!leaf.complete(
        episode + 1,
        job,
        AttemptOutcome::Visible {
            minimized_confirmed: true
        },
        t0
    ));
    assert!(!leaf.complete(
        episode,
        job + 1,
        AttemptOutcome::Visible {
            minimized_confirmed: true
        },
        t0
    ));
    assert!(leaf.job.is_some(), "the real job keeps its reservation");
    assert!(leaf.demand, "the demand is untouched by late results");
    // The real completion still acts.
    assert!(leaf.complete(episode, job, AttemptOutcome::HiddenAfterEffect, t0));
    assert!(
        leaf.job.is_none(),
        "the real completion freed the reservation"
    );
    // Terminal: a queued job's completion — even a matching one — is dead.
    leaf.close_terminal();
    assert!(!leaf.complete(
        episode,
        job,
        AttemptOutcome::Visible {
            minimized_confirmed: true
        },
        t0
    ));
    assert!(!leaf.request(t0), "no demand arms after the terminal fact");
}

/// A success consumes the demand it was dispatched under; a demand armed
/// mid-job persists and keeps the episode running for one more attempt.
#[test]
fn a_success_consumes_its_own_demand_and_a_mid_job_demand_persists() {
    let mut leaf = super::Leaf::fresh();
    let t0 = Instant::now();
    assert!(leaf.request(t0));
    let (episode, job) = leaf.begin(t0).expect("the first attempt begins");
    leaf.marked(episode, job);
    // A mid-job demand: a newer epoch armed while the job owns the slot.
    assert!(leaf.request(t0 + Duration::from_millis(5)));
    assert!(
        leaf.complete(
            episode,
            job,
            AttemptOutcome::Visible {
                minimized_confirmed: true
            },
            t0 + Duration::from_millis(10),
        ),
        "the real completion acts"
    );
    assert!(leaf.demand, "the newer demand persists");
    assert!(
        matches!(leaf.phase, super::Phase::Episode { attempts: 1, .. }),
        "the episode continues for the newer demand"
    );
    // The retry's success with no newer demand consumes it and idles.
    let (e2, j2) = leaf
        .begin(t0 + Duration::from_millis(260))
        .expect("the retry begins");
    leaf.marked(e2, j2);
    assert!(leaf.complete(
        e2,
        j2,
        AttemptOutcome::Visible {
            minimized_confirmed: false
        },
        t0 + Duration::from_millis(300),
    ));
    assert!(!leaf.demand, "the consumed demand is cleared");
    assert_eq!(leaf.phase, super::Phase::Idle);
}

/// No show and no hide after the terminal fact: a queued job that only
/// runs afterwards never even asks the window.
#[test]
fn a_job_running_after_the_terminal_fact_never_asks_the_window() {
    let rig = rig();
    assert!(rig.handle.request());
    within("the queued attempt", Duration::from_secs(2), || {
        rig.dispatch.queued() == 1
    });
    rig.handle.terminal();
    assert!(rig.dispatch.run_one(), "the queued job still runs");
    std::thread::sleep(Duration::from_millis(10));
    assert_eq!(
        rig.ops.unminimize_calls.load(SeqCst),
        0,
        "no unminimize ask"
    );
    assert_eq!(rig.ops.reveal_calls.load(SeqCst), 0, "no reveal ask");
    assert_eq!(rig.ops.visible_calls.load(SeqCst), 0, "no visibility query");
    assert!(!rig.handle.request(), "terminal refuses demands");
}

/// Dispatch refusals queue nothing, consume no physical attempt and
/// retain the demand; three consecutive refusals go truthfully terminal
/// without any quit request.
#[test]
fn dispatch_failures_retain_the_demand_then_go_truthfully_terminal() {
    let rig = rig();
    rig.dispatch.refuse.store(true, SeqCst);
    assert!(rig.handle.request());
    within("three consecutive refusals", Duration::from_secs(2), || {
        rig.handle.shared.lock_leaf().dispatch_failures >= MAX_DISPATCH_FAILURES
    });
    std::thread::sleep(Duration::from_millis(10));
    assert!(rig.handle.shared.lock_leaf().phase == super::Phase::Terminal);
    assert_eq!(
        rig.dispatch.queued_total.load(SeqCst),
        0,
        "nothing was ever queued"
    );
    assert_eq!(rig.quits.load(SeqCst), 0, "a refusal terminal never quits");
    assert!(!rig.handle.request(), "terminal refuses demands");
}

/// The refusal semantics, pure: a refused ask queues nothing, consumes no
/// physical attempt and retains the demand; an accepted dispatch resets
/// the count and counts the attempt; three consecutive refusals go
/// truthfully terminal.
#[test]
fn refused_asks_consume_no_attempt_and_three_go_terminal() {
    let mut leaf = super::Leaf::fresh();
    let t0 = Instant::now();
    assert!(leaf.request(t0));
    // First refusal: nothing queued, no attempt counted, demand retained.
    let (episode, job) = leaf.begin(t0).expect("the gate opens");
    leaf.dispatch_refused(t0);
    assert!(leaf.job.is_none(), "nothing was queued");
    assert_eq!(leaf.dispatch_failures, 1);
    assert!(leaf.demand, "the demand is retained by the refusal");
    assert!(
        matches!(leaf.phase, super::Phase::Episode { attempts: 0, .. }),
        "no physical attempt was consumed"
    );
    // Second refusal, then the acceptance: the gate reopens on the next
    // slot and the accepted dispatch counts the attempt.
    leaf.dispatch_refused(t0 + Duration::from_millis(1));
    assert_eq!(leaf.dispatch_failures, 2);
    let (episode2, job2) = leaf
        .begin(t0 + Duration::from_millis(2))
        .expect("the gate reopened");
    assert_eq!(episode2, episode, "the same episode");
    assert_ne!(job2, job, "a fresh job identity");
    leaf.marked(episode2, job2);
    assert!(
        matches!(leaf.phase, super::Phase::Episode { attempts: 1, .. }),
        "the accepted dispatch counted the physical attempt"
    );
    assert_eq!(
        leaf.dispatch_failures, 0,
        "an accepted dispatch resets the count"
    );

    // Three consecutive refusals on a fresh leaf go terminal, without any
    // quit authority of their own and with the demand's record retained.
    let mut leaf = super::Leaf::fresh();
    assert!(leaf.request(t0));
    for _ in 0..MAX_DISPATCH_FAILURES {
        if let Some((_, _)) = leaf.begin(t0) {
            leaf.dispatch_refused(t0);
        }
    }
    assert_eq!(leaf.phase, super::Phase::Terminal);
    assert!(leaf.job.is_none(), "a refusal terminal holds no job");
    assert!(!leaf.request(t0), "terminal refuses demands");
}

/// R5's effect taxonomy over the injected window asks.
#[test]
fn the_effect_taxonomy_is_honest_about_what_was_observed() {
    let ops = RecordedOps::default();
    assert_eq!(
        run_attempt(&ops),
        AttemptOutcome::HiddenAfterEffect,
        "hidden after the effect"
    );
    assert_eq!(
        ops.unminimize_calls.load(SeqCst),
        1,
        "unminimize ran separately"
    );
    assert_eq!(ops.reveal_calls.load(SeqCst), 1);
    assert_eq!(ops.visible_calls.load(SeqCst), 1);
    assert_eq!(
        ops.minimized_calls.load(SeqCst),
        0,
        "no trusted query, no minimized ask"
    );

    let ops = RecordedOps::default();
    ops.reveal_fails.store(true, SeqCst);
    assert_eq!(
        run_attempt(&ops),
        AttemptOutcome::RevealRefused {
            unminimize_refused: false
        },
        "the reveal refusal is named, the unminimize ask recorded as accepted"
    );

    let ops = RecordedOps::default();
    ops.unminimize_fails.store(true, SeqCst);
    ops.reveal_fails.store(true, SeqCst);
    assert_eq!(
        run_attempt(&ops),
        AttemptOutcome::RevealRefused {
            unminimize_refused: true
        },
        "both refusals recorded"
    );

    let ops = RecordedOps::default();
    ops.visible.store(true, SeqCst);
    ops.minimized_supported.store(true, SeqCst);
    ops.minimized.store(true, SeqCst);
    assert_eq!(
        run_attempt(&ops),
        AttemptOutcome::Visible {
            minimized_confirmed: false
        },
        "visible but minimized: the trusted query answers, not a focus claim"
    );
    ops.minimized.store(false, SeqCst);
    assert_eq!(
        run_attempt(&ops),
        AttemptOutcome::Visible {
            minimized_confirmed: true
        },
        "visible and confirmed not minimized"
    );
    assert_eq!(
        ops.minimized_calls.load(SeqCst),
        2,
        "the minimized query only where trusted, once per attempt"
    );
}

/// An actor's own handles are honest: a demand arms once, the terminal
/// fact is monotone, and a terminal actor's refuse answers exactly. The
/// APP's start-once guarantee (one actor per root) lives in
/// `native_ui::start_recovery`'s once-only binding and is proven there.
#[test]
fn handle_facts_are_monotone() {
    let rig = rig();
    assert!(rig.handle.request(), "the first demand arms");
    assert!(rig.handle.request(), "a repeated demand still arms");
    rig.handle.terminal();
    rig.handle.terminal(); // idempotent
    assert!(!rig.handle.request(), "terminal refuses demands");
    assert_eq!(rig.quits.load(SeqCst), 0, "a bare terminal never quits");
}

/// The pure park-target contract (WI-949 correction-v4): every park
/// targets the EARLIEST instant that can legally change the answer — a
/// live job's own observation budget, a spent budget's cap, the next
/// attempt's due instant, the exhausted episode's cap — and the timed
/// transitions fire exactly at those instants on the ONE clock, never
/// before them and never past them.
#[test]
fn plan_parks_at_the_nearest_legal_deadline() {
    let mut leaf = super::Leaf::fresh();
    let t0 = Instant::now();
    // Idle parks unboundedly: only a demand or the terminal fact acts.
    assert_eq!(leaf.plan(t0), super::Plan::Park(None));
    assert!(leaf.request(t0));
    assert_eq!(leaf.plan(t0), super::Plan::Dispatch);
    let (episode, job) = leaf.begin(t0).expect("the gate opens");
    leaf.marked(episode, job);
    // A live job parks at its OWN observation budget — strictly before
    // it, exactly at the nearer of budget and cap, never at the cap
    // alone.
    assert_eq!(
        leaf.plan(t0 + Duration::from_millis(1999)),
        super::Plan::Park(Some(t0 + OBSERVATION_BUDGET))
    );
    assert_eq!(
        leaf.plan(t0 + OBSERVATION_BUDGET),
        super::Plan::ObserveTimeout,
        "the budget's own instant is the timed transition"
    );
    leaf.observe_timeout(t0 + OBSERVATION_BUDGET);
    // A spent budget parks at the cap alone: no replacement, no spin.
    assert_eq!(
        leaf.plan(t0 + OBSERVATION_BUDGET + Duration::from_millis(1)),
        super::Plan::Park(Some(t0 + EPISODE_CAP))
    );
    // The stuck job's real completion frees the slot and schedules the
    // retained demand's retry: the park targets the NEARER retry
    // instant, not the cap.
    assert!(leaf.complete(
        episode,
        job,
        AttemptOutcome::HiddenAfterEffect,
        t0 + Duration::from_millis(2100),
    ));
    assert_eq!(
        leaf.plan(t0 + Duration::from_millis(2200)),
        super::Plan::Park(Some(t0 + Duration::from_millis(2350))),
        "the 250 ms retry, not the cap"
    );
    assert_eq!(
        leaf.plan(t0 + Duration::from_millis(2350)),
        super::Plan::Dispatch,
        "the due instant is the transition"
    );
    let (e2, j2) = leaf
        .begin(t0 + Duration::from_millis(2350))
        .expect("the retry gate opens");
    leaf.marked(e2, j2);
    assert!(leaf.complete(
        e2,
        j2,
        AttemptOutcome::HiddenAfterEffect,
        t0 + Duration::from_millis(2400),
    ));
    // After the second failure the 750 ms retry is nearer than the cap.
    assert_eq!(
        leaf.plan(t0 + Duration::from_millis(2500)),
        super::Plan::Park(Some(t0 + Duration::from_millis(3150))),
        "the 750 ms retry, not the cap"
    );
    let (e3, j3) = leaf
        .begin(t0 + Duration::from_millis(3150))
        .expect("the third gate opens");
    leaf.marked(e3, j3);
    assert!(leaf.complete(
        e3,
        j3,
        AttemptOutcome::HiddenAfterEffect,
        t0 + Duration::from_millis(3200),
    ));
    // An exhausted episode parks at the cap alone: only the cap can end
    // it, and repeated demands never move that instant.
    assert!(leaf.request(t0 + Duration::from_millis(3201)));
    assert_eq!(
        leaf.plan(t0 + Duration::from_millis(3202)),
        super::Plan::Park(Some(t0 + EPISODE_CAP))
    );
    assert_eq!(leaf.plan(t0 + EPISODE_CAP), super::Plan::Cap);
}

/// The REAL monotonic clock drives the retries with no external wakes:
/// after the fixture runs each hidden attempt, the actor's own
/// nearest-deadline park (250 ms, then 750 ms, on the same clock) lands
/// the next attempt — no advance, no notify, no second clock.
#[test]
fn a_real_clock_drives_retries_without_external_wakes() {
    let ops = Arc::new(RecordedOps::default());
    let dispatch = Arc::new(RecordedDispatch::default());
    let ops_dyn: Arc<dyn WindowOps> = ops.clone();
    let dispatch_dyn: Arc<dyn JobDispatch> = dispatch.clone();
    let handle = RecoveryActor::start(
        ops_dyn,
        dispatch_dyn,
        Arc::new(|| ()),
        Arc::new(Instant::now),
        Arc::new(Condvar::new()),
    )
    .expect("the real-clock actor starts");
    assert!(handle.request());
    within("the immediate attempt", Duration::from_secs(2), || {
        dispatch.queued() == 1
    });
    // Hidden after the effect. From here the fixture only OBSERVES: no
    // advance, no notify, no clock of its own.
    let first_completion = Instant::now();
    assert!(dispatch.run_one());
    within("the 250 ms retry", Duration::from_secs(2), || {
        dispatch.queued() == 1
    });
    assert_eq!(dispatch.queued_total.load(SeqCst), 2);
    let second_at = first_completion.elapsed();
    assert!(
        second_at >= Duration::from_millis(250),
        "the retry honours the delay: {second_at:?}"
    );
    let second_completion = Instant::now();
    assert!(dispatch.run_one());
    within("the 750 ms retry", Duration::from_secs(3), || {
        dispatch.queued() == 1
    });
    assert_eq!(dispatch.queued_total.load(SeqCst), 3);
    let third_at = second_completion.elapsed();
    assert!(
        third_at >= Duration::from_millis(750),
        "the second delay honours 750 ms: {third_at:?}"
    );
    handle.terminal();
}
