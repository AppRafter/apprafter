// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! Native live reads (WI-796/WI-806): one run per generation×target×kind, shared by
//! foreground and notifier interests. The last interest cancels the read (B79).
//!
//! ONE registry, two interest classes (O-d1): every interest carries a class
//! ([`InterestClass::Foreground`], the desktop's own reads, or
//! [`InterestClass::Notifier`], the notifier service's) and the coalescing key stays
//! generation×target×kind — it never names the class. Each interest also carries
//! its class's admission stamp; foreground and notifier share exactly ONE run
//! across files-store locks, without sharing permission to accept its answer.
//! A files-store lock closes the FOREGROUND class only ([`Registry::close_foreground`]),
//! its unlock ([`Registry::resume_foreground`]) reopens it without invalidating any
//! notifier run, answer or pooled access — no observation gap; a protected lock and
//! a quit close BOTH classes under one brief hold ([`Registry::pause_and_cancel`],
//! [`Registry::quit`]), detach every run, trip every token, then retire the
//! dispatcher's generations outside the guards.
//!
//! Admission, registration and acceptance share this registry's hold (B84).
//! Callbacks, Core reads and deliveries run outside it (B85). The shell's hook
//! drives `apply_lock_state` without re-entering the lock machine. Reopening waits
//! for every outstanding dispatcher invalidation; a later close cancels the request.
//!
//! Acceptance is also where the accepted status snapshot is retained (WI-809,
//! B23): one in-memory latest sample per target, fed by every accepted status
//! answer — foreground and notifier alike — and queried by the runtime without
//! starting a read or sampling a clock. Its freshness is the shared run epoch's
//! verdict, never an age.
//!
//! Above the lifecycle sits the startup's live-read permission (WI-808, B77): an
//! immutable verdict decided once at construction, outside `Inner`, that a lock and
//! its unlock never clear. A refused registry admits no class — `join_class` answers
//! the exact typed refusal before any run exists; [`Registry::admission_open`] and its
//! class query stay lifecycle-only, saying nothing about the fence.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use apprafter_core::cancel::CancellationToken;
use apprafter_core::status::StatusReport;
use apprafter_core::UiError;

use crate::read_admission::Admission;
use crate::read_interest::{Interest, InterestClass};
use crate::read_runtime::{trip, trip_all, Answer, Outcome, Run};
use crate::reads::{Dispatcher, ReadAnswer, ReadKind};

/// Shared run epoch×target×kind; class stamps never split this key.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct ReadKey {
    pub(crate) epoch: u64,
    pub(crate) target: String,
    pub(crate) kind: ReadKind,
}

/// One accepted status sample kept per target (B23, WI-809): Core's own report
/// and the read's own instant, with the run epoch the acceptance happened in —
/// the epoch, never an age, decides freshness at query time.
#[derive(Debug, Clone)]
struct AcceptedStatus {
    report: Box<StatusReport>,
    checked_at: u64,
    epoch: u64,
}

/// One target's retained status snapshot (B23, WI-809): Core's own accepted
/// report, the read's exact sample instant, and the registry's freshness
/// verdict. The verdict is the run epoch's alone — a files-store lock and its
/// unlock leave a sample eligible, a whole-registry close (a protected lock, the
/// quit) retires it for good and no unlock revives it. Age stays the caller's
/// decision; this answers no clock and starts no read.
#[derive(Debug, Clone, PartialEq)]
pub struct StatusSnapshot {
    /// Core's own report, exactly as the accepted read carried it.
    pub report: Box<StatusReport>,
    /// The accepted read's own epoch-milliseconds sample, never restamped.
    pub checked_at: u64,
    /// Still freshness-eligible: accepted in the run epoch that is current now.
    pub fresh: bool,
}

/// State protected by the registry's short-lived lock.
struct Inner {
    admission: Admission,
    /// No admission opens until every retirement already started has finished.
    invalidations: usize,
    /// Latest requested reopen, cleared by every close, including an already-closed
    /// lock. An older invalidation's completion cannot overwrite a newer request.
    reopen: Option<(bool, bool)>,
    runs: HashMap<ReadKey, Arc<Run>>,
    /// One target's latest accepted status answer (WI-809): fed only by
    /// acceptance, plain data only, never a run or resource object.
    snapshots: HashMap<String, AcceptedStatus>,
    dispatcher: Arc<dyn Dispatcher>,
}

/// Shared native reads on the Shell's context, driven by its lock hook.
pub struct Registry {
    /// The startup's verdict on the context these reads open (B77, WI-808), decided
    /// once at construction and immutable for the registry's whole life.
    permission: Result<(), UiError>,
    inner: Mutex<Inner>,
}

/// Admission refusal, before any read starts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JoinError {
    /// Admission is closed (locked or quitting); join again after the unlock.
    Closed,
    /// The startup's live-only fence refused this store (B77, WI-808): the exact
    /// typed refusal, never reconstructed. Static — no lock state clears it.
    Refused(UiError),
    /// A caller's captured admission stamp is no longer the current generation's:
    /// the world the capture was made in closed and, if it reopened, reopened
    /// under another stamp. The captured read is not admitted — its owner treats
    /// this as the cancellation it is (WI-813 correction pass).
    Stale,
}

impl Registry {
    /// The fixture constructor: both classes start admitted and the fence passes,
    /// whatever the store is — the mounted harnesses pin the fence itself, so a test
    /// never joins the ambient store. Production builds through
    /// [`Self::with_live_read_permission`].
    pub fn new(dispatcher: Arc<dyn Dispatcher>) -> Arc<Self> {
        Self::with_live_read_permission(Ok(()), dispatcher)
    }

    /// The guarded constructor (WI-808): `permission` is the startup's verdict —
    /// `env::live_read_permission` — on the context `dispatcher` reads through. A
    /// refused registry admits no class: [`Self::join_class`] answers the exact typed
    /// refusal before any run is created, registered or spawned. The lock lifecycle
    /// below it is unchanged, and nothing clears the verdict.
    pub fn with_live_read_permission(
        permission: Result<(), UiError>,
        dispatcher: Arc<dyn Dispatcher>,
    ) -> Arc<Self> {
        Arc::new(Registry {
            permission,
            inner: Mutex::new(Inner {
                admission: Admission::fresh(),
                invalidations: 0,
                reopen: None,
                runs: HashMap::new(),
                snapshots: HashMap::new(),
                dispatcher,
            }),
        })
    }

    /// The startup's verdict, for the native node's and notifier's startup gates
    /// (WI-808): the same policy the joins enforce, answered without starting a read.
    pub fn live_read_permission(&self) -> Result<(), UiError> {
        self.permission.clone()
    }

    /// The foreground admission ticket (WI-813 A2): the class stamp captured under
    /// this guard, checked in a join's own order — admission first (a locked app
    /// refuses for its own reason), then the static fence's exact refusal (B77).
    /// The node operation captures it before any async work exists and rechecks it
    /// at execution ([`Self::foreground_ticket_valid`]), so a lock landing between
    /// capture and execution rejects the read instead of admitting it into a closed
    /// world: the check-versus-start race closes on the stamp, never on a re-ask of
    /// `is_locked`.
    pub fn foreground_ticket(&self) -> Result<u64, JoinError> {
        let inner = self.lock();
        if !inner.admission.open(InterestClass::Foreground) {
            return Err(JoinError::Closed);
        }
        if let Err(refused) = &self.permission {
            return Err(JoinError::Refused(refused.clone()));
        }
        Ok(inner.admission.stamp(InterestClass::Foreground))
    }

    /// Whether a captured ticket is still this generation's admitted one: the class
    /// open and the stamp unchanged since capture. A query, never a join — it
    /// starts no read and creates nothing.
    pub fn foreground_ticket_valid(&self, stamp: u64) -> bool {
        self.admission_for(InterestClass::Foreground, stamp)
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Join `target`'s read of `kind` as the desktop's own foreground read.
    pub fn join(self: &Arc<Self>, target: &str, kind: ReadKind) -> Result<Interest, JoinError> {
        self.join_class(InterestClass::Foreground, target, kind)
    }

    /// Join a read under this class's admission. Check and registration share one
    /// hold (B84), so a racing close always finds this interest to cancel.
    pub fn join_class(
        self: &Arc<Self>,
        class: InterestClass,
        target: &str,
        kind: ReadKind,
    ) -> Result<Interest, JoinError> {
        self.join_class_at(class, None, target, kind)
    }

    /// Join with a CAPTURED admission stamp (WI-813 correction pass): `captured` —
    /// sampled synchronously at the invoke boundary and carried through the page's
    /// reservation — must still be this generation's stamp, checked under the SAME
    /// hold that registers the interest (B84). A lock that closed and, if it
    /// reopened, reopened the class between the capture and this join leaves the
    /// captured stamp stale: the read is not admitted into a world it was never
    /// owned by — no fresh stamp is inherited, no run spawns. Everything else is
    /// exactly [`Self::join_class`].
    pub fn join_class_at(
        self: &Arc<Self>,
        class: InterestClass,
        captured: Option<u64>,
        target: &str,
        kind: ReadKind,
    ) -> Result<Interest, JoinError> {
        let (key, run, fresh, mut joined, token, stamp) = {
            let mut inner = self.lock();
            if !inner.admission.open(class) {
                return Err(JoinError::Closed);
            }
            // The static fence (B77): a refused store admits no read — before any run
            // is created, registered or spawned, and before any Core target lookup.
            // `Closed` may answer first (a locked app refuses for its own reason); the
            // fence itself no lock state clears.
            if let Err(refused) = &self.permission {
                return Err(JoinError::Refused(refused.clone()));
            }
            let stamp = inner.admission.stamp(class);
            // The captured stamp is validated HERE, under this hold: a stale capture
            // never registers, never spawns, never inherits the current generation.
            if captured.is_some_and(|captured| captured != stamp) {
                return Err(JoinError::Stale);
            }
            let key = ReadKey {
                epoch: inner.admission.run_epoch(),
                target: target.to_string(),
                kind,
            };
            let (run, fresh) = match inner.runs.get(&key) {
                Some(run) => (Arc::clone(run), false),
                None => {
                    let run = Arc::new(Run::new(
                        key.target.clone(),
                        key.kind.clone(),
                        Arc::clone(&inner.dispatcher),
                    ));
                    inner.runs.insert(key.clone(), Arc::clone(&run));
                    (run, true)
                }
            };
            let token = CancellationToken::new();
            let Some(joined) = run.register(class, token.clone()) else {
                // Unreachable while this hold is live (a whole-run close drains the
                // map and takes this same lock); honest if that ever changes.
                return Err(JoinError::Closed);
            };
            (key, run, fresh, joined, token, stamp)
        };
        // Both the worker and an already-made answer's delivery run outside holds.
        if fresh {
            run.spawn();
        }
        if let Some((sender, answer)) = joined.ready.take() {
            let _ = sender.send(answer);
        }
        let id = joined.id;
        // The interest's own trip is its give-up: whoever trips this token — the
        // consumer, a future read_cancel command, a close's sweep — releases it
        // through the registration, outside every lock.
        let trip_registry = Arc::clone(self);
        let trip_key = key.clone();
        let trip_run = Arc::clone(&run);
        let trip_link = token.on_cancel(move || {
            trip_registry.release_interest(&trip_key, &trip_run, id);
        });
        Ok(Interest::new(
            key,
            (class, stamp),
            token,
            trip_link,
            joined,
            run,
            Arc::clone(self),
        ))
    }

    /// Files-store lock: remove and trip foreground interests only. Notifier
    /// interests, results and pooled access survive; an empty run retires.
    pub fn close_foreground(&self) {
        self.close(false, false);
    }

    /// Protected lock: close both classes and wait for their cancellation callbacks,
    /// then retire pooled access. The machine mutex may be held (B85).
    pub fn pause_and_cancel(&self) {
        self.close(true, false);
    }

    /// The quit: [`Self::pause_and_cancel`], and terminal — nothing reopens after.
    pub fn quit(&self) {
        self.close(true, true);
    }

    /// Clear pending reopens even when admission is already closed.
    fn close(&self, all: bool, terminal: bool) {
        let (tokens, wake, dispatcher, retired) = {
            let mut inner = self.lock();
            inner.reopen = None;
            let changed = if all {
                inner.admission.close_both(terminal)
            } else {
                inner.admission.close(InterestClass::Foreground)
            };
            if !changed {
                return;
            }
            let dispatcher = if all {
                inner.invalidations += 1;
                Some(Arc::clone(&inner.dispatcher))
            } else {
                None
            };
            let mut tokens = Vec::new();
            let mut wake = Vec::new();
            let mut retired = Vec::new();
            inner.runs.retain(|_, run| {
                let (run_tokens, run_wake, empty) = if all {
                    let (tokens, wake) = run.close();
                    (tokens, wake, true)
                } else {
                    run.close_foreground()
                };
                tokens.extend(run_tokens);
                wake.extend(run_wake);
                if empty {
                    retired.push(Arc::clone(run));
                }
                !empty
            });
            (tokens, wake, dispatcher, retired)
        };
        for sender in wake {
            let _ = sender.send(Outcome::Gone);
        }
        trip_all(tokens);
        drop(retired);
        // Counted before unlocking: a concurrent resume must wait for this too.
        if let Some(dispatcher) = dispatcher {
            dispatcher.invalidate();
            self.invalidation_finished();
        }
    }

    /// Request both classes after retirement; if another retirement is still
    /// running, it completes this request. An already-open world is a no-op.
    pub fn resume(&self) {
        self.request_reopen(true, true, true);
    }

    /// Files-store unlock: reopen foreground without retiring notifier access.
    pub fn resume_foreground(&self) {
        self.request_reopen(true, false, false);
    }

    /// A protected store became files while the app remained locked.
    fn resume_notifier(&self) {
        self.request_reopen(false, true, false);
    }

    /// Repeated unlocks share the outstanding retirement. Even a newer lock and
    /// unlock cannot open admission while an older retirement is still running.
    fn request_reopen(&self, foreground: bool, notifier: bool, refresh: bool) {
        let dispatcher = {
            let mut inner = self.lock();
            if inner.admission.terminal() {
                return;
            }
            let wanted = inner.reopen.unwrap_or((
                inner.admission.open(InterestClass::Foreground),
                inner.admission.open(InterestClass::Notifier),
            ));
            inner.reopen = Some((wanted.0 || foreground, wanted.1 || notifier));
            if inner.invalidations != 0 {
                return;
            }
            if refresh && !inner.admission.open(InterestClass::Notifier) {
                inner.invalidations += 1;
                Some(Arc::clone(&inner.dispatcher))
            } else {
                Self::reopen_ready(&mut inner);
                None
            }
        };
        if let Some(dispatcher) = dispatcher {
            dispatcher.invalidate();
            self.invalidation_finished();
        }
    }

    fn invalidation_finished(&self) {
        let mut inner = self.lock();
        inner.invalidations -= 1;
        Self::reopen_ready(&mut inner);
    }

    fn reopen_ready(inner: &mut Inner) {
        if inner.invalidations == 0 && !inner.admission.terminal() {
            if let Some((foreground, notifier)) = inner.reopen.take() {
                if foreground {
                    inner.admission.reopen(InterestClass::Foreground);
                }
                if notifier {
                    inner.admission.reopen(InterestClass::Notifier);
                }
            }
        }
    }

    /// Apply both transitions and updates: a protection change matters even when
    /// the public lock state did not change. Quit remains terminal.
    pub fn apply_lock_state(&self, locked: bool, protected: bool) {
        if self.lock().admission.terminal() {
            return;
        }
        match (locked, protected) {
            (true, true) => self.pause_and_cancel(),
            (true, false) => {
                self.close_foreground();
                self.resume_notifier();
            }
            (false, _) => {
                // Actual admission, not the current store type, records the pause.
                let notifier_shut = !self.lock().admission.open(InterestClass::Notifier);
                if notifier_shut {
                    self.resume();
                } else {
                    self.resume_foreground();
                }
            }
        }
    }

    /// Whether a foreground join would be admitted, without starting a read. The lock
    /// lifecycle only: a registry whose startup fence refused the store can read open
    /// here while every join is refused (WI-808) — a query never starts work.
    pub fn admission_open(&self) -> bool {
        self.admission_open_for(InterestClass::Foreground)
    }

    /// Side-effect-free admission query for either class. Lifecycle only, as
    /// [`Self::admission_open`]: it says nothing about the fence.
    pub fn admission_open_for(&self, class: InterestClass) -> bool {
        self.lock().admission.open(class)
    }

    /// The target's latest accepted status snapshot, `None` until a read for that
    /// target has been accepted (B23, WI-809). The sample survives interest drops
    /// and files-store lock cycles alike; `fresh` says whether the run epoch it
    /// was accepted in is still the current one. Starts no read, samples no clock:
    /// age is the caller's decision, against the returned exact instant.
    pub fn status_snapshot(&self, target: &str) -> Option<StatusSnapshot> {
        let inner = self.lock();
        let kept = inner.snapshots.get(target)?;
        Some(StatusSnapshot {
            report: kept.report.clone(),
            checked_at: kept.checked_at,
            fresh: kept.epoch == inner.admission.run_epoch(),
        })
    }

    /// The wait's pre-receive check, under the registry guard.
    pub(crate) fn admission_for(&self, class: InterestClass, stamp: u64) -> bool {
        let inner = self.lock();
        inner.admission.open(class) && inner.admission.stamp(class) == stamp
    }

    /// Acceptance after receive: the original class stamp must still be admitted
    /// and the token untripped. Unlock never rehabilitates an old interest. This
    /// is also the accepted status sample's only feed (WI-809): a made `Status`
    /// answer publishes here, under the same hold and after the same checks — so
    /// a discarded, cancelled, failed, refused or mismatched answer never enters
    /// the cache. The key's own target routes it, never the report's header; the
    /// recorded epoch is the run's own.
    pub(crate) fn accept_for(
        &self,
        key: &ReadKey,
        class: InterestClass,
        stamp: u64,
        token: &CancellationToken,
        outcome: Outcome,
    ) -> Answer {
        let mut inner = self.lock();
        if !inner.admission.open(class) || inner.admission.stamp(class) != stamp {
            return Answer::Discarded;
        }
        if token.is_cancelled() {
            return Answer::Cancelled;
        }
        if let Outcome::Made(Ok(ReadAnswer::Status { report, checked_at })) = &outcome {
            if report.target.name != key.target || key.kind != ReadKind::Status {
                return Answer::Discarded;
            }
            inner.snapshots.insert(
                key.target.clone(),
                AcceptedStatus {
                    report: report.clone(),
                    checked_at: *checked_at,
                    epoch: key.epoch,
                },
            );
        }
        drop(inner);
        Answer::Made(outcome)
    }

    /// One interest went, by whatever hand — its own drop, its own
    /// [`Interest::cancel`], a direct trip of its token, a close's sweep. Under the
    /// hold the run's count drops, the last interest takes the run out; outside it
    /// the leaving channel gets its `Gone`, and the read ends if this was last.
    pub(crate) fn release_interest(&self, key: &ReadKey, run: &Arc<Run>, id: u64) {
        let (ended, gone) = {
            let mut inner = self.lock();
            if !inner
                .runs
                .get(key)
                .is_some_and(|kept| Arc::ptr_eq(kept, run))
            {
                // A close already drained this run: its tokens went with the close.
                return;
            }
            let (last, gone) = run.release(id);
            let ended = if last {
                inner.runs.remove(key);
                Some(run.token().clone())
            } else {
                None
            };
            (ended, gone)
        };
        if let Some(sender) = gone {
            let _ = sender.send(Outcome::Gone);
        }
        // The underlying read ends with its last actual consumer (B79).
        if let Some(token) = ended {
            trip(token);
        }
    }
}
