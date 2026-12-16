// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The concrete notifier cycle (WI-810, §4.6): one coordinator composing
//! Core target enumeration → shared Registry reads/cache → the durable
//! [`NotifierService`]'s atomic observation. Construction starts no thread
//! and reads nothing; `run_cycle` is the one entry the later scheduler
//! thread calls — Core's local reads, the registry's shared reads (at
//! most four concurrently, never a direct Dispatcher call), the service's
//! own mutex-guarded store IO. Honesty: the fence answers before any
//! target work; a protected lock pauses and its unlock forces one read of
//! every enabled target while minting the Locked cause from that pause's
//! own historical fact (a repeated protected report stays paused; a
//! protected→files transition while locked resumes without a catch-up;
//! a files-store lock alone pauses nothing); a fresh, young cache skips
//! only the READ and every enabled target's latest snapshot is still
//! diffed, an accounted one as a ProvidedView that never restamps a
//! backwards clock; a Core store/tool refusal — report reach or error
//! classification, cached samples included — keeps Core's original
//! error, stops further batches, freezes the durable cursor and captures
//! the FIRST historical cause for the recovery gap (an enumeration
//! failure captures it too); only Unreachable for MORE THAN ten
//! consecutive actual checked outcomes arms the 300s-effective backoff
//! through deferred views and the next due read; the next cycle is
//! `max(start + 60s, end + 15s)`. Requests carry generations; each target
//! retains the first cause before its check and the first during it. A
//! successful check consumes only the former; a failed check merges both
//! windows, oldest first. The per-target half is the `cycle_targets`
//! child; the report's private presentation freshness (WI-902) is the
//! `freshness` child this module mounts and fills. WI-977 adds the report's
//! carried approval notices: each target's commit hands back an ephemeral,
//! target-only/count-only B100 notice for its genuinely newly persisted
//! non-initial approvals — carried, never delivered here.
#[path = "cycle_targets.rs"]
mod targets;

#[path = "freshness.rs"]
pub mod freshness;

use self::freshness::Freshness;

// The acknowledgement leaf's input (WI-819): one enumeration, one resolution.
use super::gaps::CapturedCause;
use super::reader::SampledReport;
use super::service::NotifierService;
use super::words::ApprovalNotice;
use crate::read_registry::{Registry, StatusSnapshot};
use apprafter_core::context::Context;
use apprafter_core::{CoreError, UiError};
use apprafter_desktop_ipc::errors as codes;
use apprafter_desktop_ipc::{NotifierInfo, NotifierState, TargetPulse};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
#[allow(unused_imports)]
pub(crate) use targets::enumerate;

const CADENCE_MS: u64 = 60_000;
const CATCH_UP_DELAY_MS: u64 = 15_000;
const UNREACHABLE_LIMIT: u32 = 10;
const MAX_CONCURRENT_READS: usize = 4;
#[derive(Debug)]
pub enum CycleRefusal {
    Fence(Box<UiError>),
    Core(Box<CoreError>),
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FailureReason {
    Store,
    Engine,
    Read,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TargetFailure {
    pub target: String,
    pub reason: FailureReason,
}
#[derive(Debug, Clone)]
pub struct CycleReport {
    pub info: NotifierInfo,
    /// The report's own presentation freshness (WI-902): per sampled
    /// enabled target, the target's effective cadence at this publication
    /// — [`Freshness::Unknown`] for the paused (pre-protected-lock)
    /// answer, a `SettingsUnreadable` or `StoreRefused` word. The runtime
    /// commits it atomically beside the info.
    #[allow(dead_code)]
    pub(crate) freshness: Freshness,
    pub deadline_ms: u64,
    pub failures: Vec<TargetFailure>,
    /// WI-977's carried approval notices, one per target whose commit this
    /// cycle genuinely newly persisted non-initial eligible approvals for
    /// (target-only/count-only, sorted by target, at most one per target —
    /// the cycle observes each target once). Ephemeral render-time output:
    /// never persisted, never delivered here — the native dispatcher's own
    /// osNotify/permission/generation policy stays a later leaf's decision.
    pub approval_notices: Vec<ApprovalNotice>,
}
#[derive(Clone, Default)]
struct TargetState {
    enabled: bool,
    pending_cause: Option<CapturedCause>,
    during_check: Option<CapturedCause>,
    checking: bool,
    unreachable: u32,
    backoff_until: Option<u64>,
}
#[derive(Default)]
struct CycleState {
    paused: Option<(u64, bool)>,
    forced: bool,
    forced_gen: u64,
    boot: bool,
    targets: BTreeMap<String, TargetState>,
    pulses: BTreeMap<String, TargetPulse>,
}
impl CycleState {
    fn capture_cause(&mut self, cause: CapturedCause) {
        for target in self.targets.values_mut() {
            if target.enabled {
                target.capture_cause(cause);
            }
        }
    }
}
impl TargetState {
    fn capture_cause(&mut self, cause: CapturedCause) {
        let slot = if self.checking {
            &mut self.during_check
        } else {
            &mut self.pending_cause
        };
        slot.get_or_insert(cause);
    }
}
#[derive(Default)]
struct CycleWork {
    samples: BTreeMap<String, (SampledReport, Option<u64>)>,
    failures: Vec<TargetFailure>,
    refusal: Option<UiError>,
    /// Each successful commit's own carried notice; a report sorts them by
    /// target. One observe per target per cycle keeps them distinct.
    notices: Vec<ApprovalNotice>,
}
fn store_refusal() -> UiError {
    UiError {
        code: Some(codes::INTERNAL.to_string()),
        message: "the notifier store refused this cycle".into(),
        help: None,
        causes: Vec::new(),
        fields: BTreeMap::new(),
    }
}
fn plus(instant: u64, span: u64) -> u64 {
    instant.saturating_add(span)
}
impl CycleWork {
    #[allow(clippy::type_complexity)]
    fn absorb(
        &mut self,
        out: Result<
            (String, SampledReport, Option<u64>, Option<ApprovalNotice>),
            (String, targets::WorkFailure),
        >,
    ) {
        match out {
            Ok((name, sample, contact, notice)) => {
                self.samples.insert(name, (sample, contact));
                if let Some(notice) = notice {
                    self.notices.push(notice);
                }
            }
            Err((_, targets::WorkFailure::Moved)) => {}
            Err((name, targets::WorkFailure::Read)) => self.named(name, FailureReason::Read),
            Err((name, targets::WorkFailure::Engine)) => self.named(name, FailureReason::Engine),
            Err((name, targets::WorkFailure::CoreRefused(error))) => {
                if self.refusal.is_none() {
                    self.refusal = Some(*error);
                }
                self.named(name, FailureReason::Store);
            }
            Err((name, targets::WorkFailure::Store)) => {
                if self.refusal.is_none() {
                    self.refusal = Some(store_refusal());
                }
                self.named(name, FailureReason::Store);
            }
        }
    }
    fn named(&mut self, target: String, reason: FailureReason) {
        self.failures.push(TargetFailure { target, reason });
    }
}
pub struct NotifierCycle {
    ctx: Context,
    registry: Arc<Registry>,
    service: Arc<NotifierService>,
    clock: Box<dyn Fn() -> u64 + Send + Sync>,
    state: Mutex<CycleState>,
}
impl NotifierCycle {
    pub fn new(
        ctx: Context,
        registry: Arc<Registry>,
        service: Arc<NotifierService>,
        clock: Box<dyn Fn() -> u64 + Send + Sync>,
    ) -> Self {
        Self {
            ctx,
            registry,
            service,
            clock,
            state: Mutex::new(CycleState {
                boot: true,
                ..CycleState::default()
            }),
        }
    }
    pub fn apply_lock_state(&self, locked: bool, protected: bool, at_ms: u64) {
        let mut state = self.hold();
        match (locked, protected) {
            (true, true) => {
                if state.paused.is_none() {
                    state.paused = Some((at_ms, true));
                }
            }
            (true, false) => {
                if let Some((_, true)) = state.paused {
                    if let Some(cause) = CapturedCause::capture_lock_pause(Some(true)) {
                        state.capture_cause(cause);
                    }
                    state.paused = None;
                }
            }
            (false, _) => {
                if let Some((_, true)) = state.paused {
                    state.forced = true;
                    state.forced_gen += 1;
                    if let Some(cause) = CapturedCause::capture_lock_pause(Some(true)) {
                        state.capture_cause(cause);
                    }
                }
                state.paused = None;
            }
        }
    }
    /// Called sequentially by the single scheduler; lock inputs may run concurrently.
    pub fn run_cycle(&self) -> Result<CycleReport, CycleRefusal> {
        let start = self.now();
        if let Err(refused) = self.registry.live_read_permission() {
            return Err(CycleRefusal::Fence(Box::new(refused)));
        }
        let held = self.hold();
        let paused = held.paused;
        drop(held);
        if let Some((since, _)) = paused {
            // The pause's own verdict stands, but the rows' enabled values
            // re-resolve from the ACTUAL toggles (WI-819): a preference
            // written mid-pause must publish with the pause and survive the
            // pause's own re-publications, instead of being overwritten by
            // the paused snapshot's stale map until the unlock.
            let toggles = self.service.toggle_snapshot();
            let known = self
                .hold()
                .pulses
                .values()
                .map(|pulse| {
                    let mut row = pulse.clone();
                    row.enabled = targets::resolved_enabled(&self.ctx, &toggles, &pulse.target);
                    row
                })
                .collect::<Vec<_>>();
            return Ok(CycleReport {
                info: NotifierInfo {
                    state: NotifierState::Paused { since },
                    targets: known,
                },
                // The pause's answer re-publishes the pre-protected-lock
                // pulses: not numeric-current, whatever their stamps say.
                freshness: Freshness::Unknown,
                deadline_ms: plus(start, CADENCE_MS),
                failures: Vec::new(),
                // A paused cycle observes nothing, so it carries nothing.
                approval_notices: Vec::new(),
            });
        }
        let toggles = self.service.toggle_snapshot();
        let found = match targets::enumerate(&self.ctx, &toggles) {
            Ok(found) => found,
            Err(error) => {
                self.hold()
                    .capture_cause(CapturedCause::capture_store_refused());
                return Err(CycleRefusal::Core(Box::new(error)));
            }
        };
        self.absorb(&found);
        let (forced, forced_gen, per_target) = {
            let state = self.hold();
            (state.forced, state.forced_gen, state.targets.clone())
        };
        let now = self.now();
        let mut reads: Vec<targets::ReadWork> = Vec::new();
        let mut cached: Vec<(String, StatusSnapshot, u64)> = Vec::new();
        for row in &found.targets {
            let Some(entry) = per_target.get(&row.name).filter(|_| row.enabled) else {
                continue;
            };
            let armed = entry.backoff_until.is_some();
            let deferred = armed && now < entry.backoff_until.unwrap_or(0);
            let effective = if armed {
                targets::BACKOFF_MS
            } else {
                CADENCE_MS
            };
            let snapshot = self.registry.status_snapshot(&row.name);
            let young = snapshot.as_ref().is_some_and(|s| {
                s.fresh
                    && now
                        .checked_sub(s.checked_at)
                        .is_some_and(|age| age < 30_000)
            });
            if !forced && (young || deferred) {
                if let Some(snapshot) = snapshot {
                    cached.push((row.name.clone(), snapshot, effective));
                }
                continue;
            }
            reads.push(targets::ReadWork {
                target: row.name.clone(),
                cadence_ms: effective,
            });
        }
        let mut work = CycleWork::default();
        for batch in reads.chunks(MAX_CONCURRENT_READS) {
            if work.refusal.is_some() {
                break;
            }
            let worked = std::thread::scope(|scope| {
                batch
                    .iter()
                    .map(|each| scope.spawn(|| self.read_and_observe(each)))
                    .collect::<Vec<_>>()
                    .into_iter()
                    .map(|handle| handle.join().expect("the cycle's read thread"))
                    .collect::<Vec<_>>()
            });
            for answer in worked {
                work.absorb(answer);
            }
        }
        for (name, snapshot, effective) in cached {
            if work.refusal.is_some() {
                break;
            }
            let cause = self.begin_check(&name);
            let sample = SampledReport {
                report: *snapshot.report,
                checked_at: snapshot.checked_at,
            };
            let observed = self.observe_sample(&name, sample, false, cause, effective);
            self.finish_check(
                &name,
                observed.as_ref().is_ok_and(|(_, _, actual, _)| *actual),
            );
            work.absorb(
                observed.map(|(sample, contact, _, notice)| (name, sample, contact, notice)),
            );
        }
        if work.refusal.is_some() {
            self.hold()
                .capture_cause(CapturedCause::capture_store_refused());
        }
        let end = self.now();
        let deadline = plus(start, CADENCE_MS).max(plus(end, CATCH_UP_DELAY_MS));
        // The pulse's contact stamp is the DURABLE one (B24), read fresh
        // from the service per row — enabled or not — so a foreground
        // contact recorded after the last sample is exposed at once and an
        // older cached sample never rewinds it. A refused read is the
        // cycle's own store refusal: the state says StoreRefused and the
        // row keeps its last presented stamp — never a fabricated None.
        let mut contacts: BTreeMap<String, Option<Option<u64>>> = BTreeMap::new();
        for row in &found.targets {
            if let Ok(durable) = self.service.observation(&row.name, CADENCE_MS) {
                contacts.insert(row.name.clone(), Some(durable.and_then(|d| d.last_contact)));
            }
        }
        if contacts.len() != found.targets.len() && work.refusal.is_none() {
            work.refusal = Some(store_refusal());
            self.hold()
                .capture_cause(CapturedCause::capture_store_refused());
        }
        let mut pulses = Vec::new();
        // The generation's own freshness (WI-902), built where the target's
        // effective cadence is already decided for this publication: per
        // enabled target with a sample this cycle, the cadence the SCHEDULE
        // now runs it at — the armed verdict beside next_check, never a
        // read-time leftover (the arming cycle itself read at ordinary
        // cadence before its backoff stood) and never an inferred
        // next_check duration.
        let mut sampled = BTreeMap::new();
        {
            let mut state = self.hold();
            for row in &found.targets {
                let entry = state.targets.get(&row.name);
                let cadence = match entry {
                    Some(entry) if entry.backoff_until.is_some() => targets::BACKOFF_MS,
                    _ => CADENCE_MS,
                };
                let (enabled, next_check) = match entry {
                    Some(entry) if row.enabled => (true, entry.backoff_until.or(Some(deadline))),
                    _ => (row.enabled, None),
                };
                // Absent from the map is the store's refusal for this row
                // (the presented stamp stands); present is the durable
                // answer verbatim — `None` a genuine never-contacted.
                let contact = match contacts.get(&row.name) {
                    Some(Some(contact)) => *contact,
                    _ => state
                        .pulses
                        .get(&row.name)
                        .and_then(|known| known.last_contact),
                };
                let pulse = match work.samples.get(&row.name) {
                    Some((sample, _)) => {
                        if row.enabled {
                            sampled.insert(row.name.clone(), cadence);
                        }
                        targets::pulse(&row.name, enabled, next_check, contact, Some(sample))
                    }
                    None => match state.pulses.get(&row.name) {
                        Some(known) => TargetPulse {
                            enabled,
                            next_check,
                            last_contact: contact,
                            ..known.clone()
                        },
                        None => targets::pulse(&row.name, enabled, next_check, contact, None),
                    },
                };
                state.pulses.insert(row.name.clone(), pulse.clone());
                pulses.push(pulse);
            }
        }
        if work.refusal.is_none() {
            let mut state = self.hold();
            if state.forced_gen == forced_gen {
                state.forced = false;
            }
        }
        let state_word = if found.settings_unreadable {
            NotifierState::SettingsUnreadable
        } else if let Some(reason) = work.refusal {
            NotifierState::StoreRefused { reason }
        } else if !pulses.iter().any(|pulse| pulse.enabled) {
            NotifierState::NoTargets
        } else {
            NotifierState::Running
        };
        // The generation's freshness word (WI-902): what this cycle actually
        // observed. A refusal word or an unreadable settings store is not
        // numeric-current at all, so the whole generation demotes.
        let freshness = if matches!(
            state_word,
            NotifierState::StoreRefused { .. } | NotifierState::SettingsUnreadable
        ) {
            Freshness::Unknown
        } else {
            Freshness::Current(sampled)
        };
        // The carried notices are the report's own: one per target this
        // cycle genuinely newly persisted non-initial eligible approvals
        // for, sorted by target so the output is deterministic. Delivery
        // decisions (osNotify, permission, generation, lock rules) are the
        // native dispatcher's later concern — this step only carries.
        let mut approval_notices = work.notices;
        approval_notices.sort_by(|a, b| a.target.cmp(&b.target));
        Ok(CycleReport {
            info: NotifierInfo {
                state: state_word,
                targets: pulses,
            },
            freshness,
            deadline_ms: deadline,
            failures: work.failures,
            approval_notices,
        })
    }
    fn absorb(&self, found: &targets::Enumerated) {
        let mut state = self.hold();
        let boot = state.boot;
        for row in &found.targets {
            let entry = state.targets.entry(row.name.clone()).or_default();
            let was_enabled = entry.enabled;
            let cause = if was_enabled && !row.enabled {
                Some(CapturedCause::capture_target_off())
            } else if boot && row.enabled {
                Some(CapturedCause::capture_not_running())
            } else {
                None
            };
            if let Some(cause) = cause {
                entry.capture_cause(cause);
            }
            entry.enabled = row.enabled;
        }
        state
            .targets
            .retain(|name, _| found.targets.iter().any(|row| row.name == *name));
        // A vanished target leaves the retained pulses too (WI-812, the named
        // WI-810 review residual), so a paused snapshot built from them
        // cannot resurrect it.
        state
            .pulses
            .retain(|name, _| found.targets.iter().any(|row| row.name == *name));
        state.boot = false;
    }
    fn begin_check(&self, name: &str) -> Option<CapturedCause> {
        let mut state = self.hold();
        let entry = state.targets.get_mut(name)?;
        entry.checking = true;
        entry.pending_cause
    }
    fn finish_check(&self, name: &str, actual: bool) {
        if let Some(entry) = self.hold().targets.get_mut(name) {
            if actual {
                entry.pending_cause = None;
            }
            entry.pending_cause = entry.pending_cause.or(entry.during_check.take());
            entry.checking = false;
        }
    }
    fn hold(&self) -> MutexGuard<'_, CycleState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
    fn now(&self) -> u64 {
        (self.clock)()
    }
}
