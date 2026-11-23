// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The notifier runtime's control child (WI-812): the one pure, in-memory
//! seam between the shell's lock hook, the store-change notice, the quit and
//! the single scheduler thread. One mutex and one condvar; a wake GENERATION
//! so a signal that lands between the thread's cycle completion and its wait
//! cannot be lost; a bounded pending list that retains lock facts while no
//! cycle is attached (a shell born locked never fired a transition) and
//! replays them in hook order at attach; and the attached cycle's handle, so
//! late old-cycle publication can ask whether a protected pause stands. Quit
//! is terminal: it detaches the cycle — dropping the control's handle, so the
//! exclusive service can release once the thread is its last owner — and no
//! later wake or start changes anything. No filesystem IO, sink or
//! re-entry into the lock machine runs under the control's guard: the cycle's
//! own `apply_lock_state` is pure memory and is called with the guard dropped.

use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use apprafter_desktop_ipc::{NotifierInfo, NotifierState};

use crate::notifier::cycle::freshness::Freshness;
use crate::notifier::cycle::NotifierCycle;
use crate::notifier::inbox::InboxSnapshot;

use super::toggle::ToggleVerdict;
use super::SinkEvent;

/// One lock hook fact, exactly as the machine held it: the state's verdict,
/// the protection fact carried beside it, and the state's own wall stamp —
/// the pause's `since`.
pub(super) struct LockFact {
    pub(super) locked: bool,
    pub(super) protected: bool,
    pub(super) at_ms: u64,
}

/// Before attachment no check separates the facts: retain the first pause
/// and its exit, the latest pause and its entry, and the endpoint verdicts.
const PENDING_BOUND: usize = 6;

/// The largest single bounded wait, an overflow/step guard only: the real
/// deadline is re-read from the runtime's clock on every wake, so this caps
/// no cadence and no spacing rule.
const MAX_SPAN: Duration = Duration::from_secs(3600);

/// Why one wait ended.
#[derive(Debug)]
pub(super) enum Wait {
    /// The terminal quit: the thread winds down.
    Quit,
    /// A wake (a lock change, a store change, any actual work).
    Signal,
    /// The deadline passed (checked subtraction — a stepped-back clock or a
    /// past deadline answers at once, never a wrap).
    Deadline,
}

/// One atomic publication's answer: the payloadless events to emit outside
/// every guard, and whether the answer was ACCEPTED — a quitting runtime
/// accepts nothing, and a stale toggle or pause verdict refuses the info
/// arm whole. The accepted verdict is WI-980's after-publication hook's
/// own admission: a refused answer's carried notices deliver nothing.
pub(super) struct Publication {
    pub(super) events: Vec<SinkEvent>,
    pub(super) accepted: bool,
}

pub(super) struct RuntimeControl {
    state: Mutex<ControlState>,
    wake: Condvar,
}

struct ControlState {
    /// Bumped under the guard by every signal, so a waiter that already read
    /// the generation re-checks it first and cannot miss the wake.
    gen: u64,
    quitting: bool,
    attached: bool,
    /// The toggle epoch (WI-819): advanced by every ordered successful
    /// write's acknowledgement, so a cycle report computed under an older
    /// verdict is refused whole at its publication.
    toggles: u64,
    /// The service's last applied toggle-write sequence (WI-819): commits a
    /// later durable write has already passed are dropped, ordering
    /// concurrent writers' acknowledgements by their durable writes.
    toggle_seq: u64,
    /// The last applied `(locked, protected)` pair.
    fact: Option<(bool, bool)>,
    /// The PUBLISHED info lives under this same guard (WI-812 review): the
    /// hook and the quit take only this lock, so a publication's stale/quit
    /// verdict and its store are one atomic step against them.
    info: Option<NotifierInfo>,
    /// The published generation's own freshness (WI-902), committed beside
    /// the info under this one guard: info and fresh set always answer
    /// from the SAME generation. A refusal publication clears it.
    freshness: Freshness,
    /// Bumped on every protected-pause ENTRY (WI-902): a report whose
    /// freshness was sampled before that entry demotes to Unknown at its
    /// commit — the held publication/lock race cannot resurrect freshness.
    pause_epoch: u64,
    snapshot: Option<InboxSnapshot>,
    /// Facts retained while no cycle is attached, hook order, oldest first.
    pending: Vec<LockFact>,
    cycle: Option<Arc<NotifierCycle>>,
}

impl RuntimeControl {
    pub(super) fn new() -> Self {
        Self {
            state: Mutex::new(ControlState {
                gen: 0,
                quitting: false,
                attached: false,
                toggles: 0,
                toggle_seq: 0,
                fact: None,
                info: None,
                freshness: Freshness::Unknown,
                pause_epoch: 0,
                snapshot: None,
                pending: Vec::new(),
                cycle: None,
            }),
            wake: Condvar::new(),
        }
    }

    fn hold(&self) -> MutexGuard<'_, ControlState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The hook's fact (and a born-locked start's): recorded under one hold,
    /// applied to the attached cycle with the guard dropped, and woken only
    /// for actual work — entering or leaving a protected pause (the pause's
    /// publication, the forced catch-up). A files-store lock alone keeps
    /// polling exactly as unlocked, so it never wakes the scheduler.
    /// Idempotent by the cycle's own rules.
    pub(super) fn apply_lock_state(&self, locked: bool, protected: bool, at_ms: u64) {
        let mut state = self.hold();
        let changed = state.fact != Some((locked, protected));
        let was_paused = matches!(state.fact, Some((true, true)));
        state.fact = Some((locked, protected));
        let is_paused = locked && protected;
        // A protected pause's ENTRY invalidates the published freshness
        // under this same hold (WI-902) — before anything renders the
        // paused world — and bumps the epoch every in-flight report's
        // freshness is sampled against. An unlock restores nothing: the
        // fresh set stays empty until the forced catch-up's own genuine
        // publication lands. A files-store lock pauses nothing and keeps
        // both polling and presentation (owner O-d1): no invalidation.
        if is_paused && was_paused != is_paused {
            state.freshness = Freshness::Unknown;
            state.pause_epoch += 1;
        }
        let cycle = if state.attached {
            state.cycle.clone()
        } else {
            match state.pending.last_mut() {
                // One verdict restated: the queue keeps its first stamp — a
                // repeated pause is never restamped with a newer since.
                Some(last) if (last.locked, last.protected) == (locked, protected) => {}
                _ => {
                    state.pending.push(LockFact {
                        locked,
                        protected,
                        at_ms,
                    });
                    if state.pending.len() > PENDING_BOUND {
                        compact_pending(&mut state.pending);
                    }
                }
            }
            None
        };
        drop(state);
        if let Some(cycle) = cycle {
            cycle.apply_lock_state(locked, protected, at_ms);
        }
        if changed && was_paused != is_paused {
            self.signal();
        }
    }

    /// Publish one answer under the SAME guard the hook and the quit take:
    /// a quitting runtime publishes nothing, and a report whose pause
    /// verdict disagrees with the current fact is stale in EITHER direction
    /// — a Running computed before a pause, or a Paused computed before an
    /// unlock. A cycle report also carries the toggle epoch it was computed
    /// under: when a toggle-refresh has committed meanwhile (WI-819), the
    /// whole report is stale and its info is dropped — the refresh's own
    /// verdict stands until the woken cycle re-runs. An actual change stores
    /// atomically and asks for one payloadless pulse event; the caller emits
    /// it outside every guard. The delivery is a hint: a commit that beat
    /// the quit to this hold is delivered even if the quit lands before the
    /// sink — but nothing NEW publishes after the quit.
    ///
    /// The freshness (WI-902) is stored under this very hold, atomically
    /// with the info it belongs to: a refused report refuses its freshness
    /// too, and a numeric freshness whose `fresh_epoch` no longer matches
    /// — a protected pause entered after the report's sampling — demotes
    /// to Unknown, so a held publication landing after an unlock cannot
    /// resurrect pre-pause freshness. A non-report publication (a refusal
    /// word) replaces the stored freshness with Unknown: never
    /// numeric-current.
    ///
    /// The answer carries WI-980's acceptance verdict beside the events:
    /// whether the ANSWER was accepted — a quitting runtime accepts
    /// nothing, and a stale toggle or pause verdict refuses the info arm
    /// whole — so the caller's own after-publication hook (the native
    /// approval-notice dispatch) can refuse what this guard refused. The
    /// snapshot arm never carries the verdict: its durability is its own.
    pub(super) fn commit(
        &self,
        info: Option<NotifierInfo>,
        freshness: Freshness,
        snapshot: Option<InboxSnapshot>,
        epoch: Option<u64>,
        fresh_epoch: Option<u64>,
    ) -> Publication {
        let mut state = self.hold();
        let mut events = Vec::new();
        if state.quitting {
            return Publication {
                events,
                accepted: false,
            };
        }
        let mut accepted = true;
        let paused_now = state.attached && state.fact == Some((true, true));
        if let Some(mut info) = info {
            let paused_info = matches!(info.state, NotifierState::Paused { .. });
            let stale_toggles = matches!(epoch, Some(seen) if seen != state.toggles);
            if !stale_toggles && (!state.attached || paused_now == paused_info) {
                merge_contacts(&mut info, &state.info);
                if state.info.as_ref() != Some(&info) {
                    let freshness = match freshness {
                        Freshness::Current(_) if fresh_epoch != Some(state.pause_epoch) => {
                            Freshness::Unknown
                        }
                        other => other,
                    };
                    state.info = Some(info);
                    state.freshness = freshness;
                    events.push(SinkEvent::Pulse);
                }
            } else {
                // The verdict refused this answer whole: nothing published,
                // and the caller's own hook refuses with it (WI-980).
                accepted = false;
            }
        }
        if let Some(snapshot) = snapshot {
            if state.snapshot.as_ref() != Some(&snapshot) {
                state.snapshot = Some(snapshot);
                events.push(SinkEvent::Inbox);
            }
        }
        Publication { events, accepted }
    }

    /// The toggle write's own publication (WI-819, NOTE-1492): the durable
    /// write's sequence orders the commit — a commit a later write has
    /// already passed is dropped, so two concurrent writers publish in
    /// durable order however their acknowledgements race — and EVERY ordered
    /// commit advances the toggle epoch, so any cycle report still in flight
    /// was computed under an older verdict and is refused whole at its own
    /// publication. The verdict then merges INTO the info that is published
    /// right now, in place under this one guard: only the resolved enabled
    /// flags move (and the Running/NoTargets/SettingsUnreadable word
    /// recomputes for a word that is the rows' to decide) — a concurrent
    /// cycle's newer health, reach, times or paused/refused word is never
    /// rewound. An unchanged merge emits nothing; a real change asks for one
    /// payloadless pulse event, which the caller emits outside every guard.
    /// A quitting runtime publishes nothing.
    pub(super) fn commit_toggle(
        &self,
        seq: u64,
        verdict: Option<&ToggleVerdict>,
    ) -> Vec<SinkEvent> {
        let mut state = self.hold();
        if state.quitting || seq <= state.toggle_seq {
            return Vec::new();
        }
        state.toggle_seq = seq;
        state.toggles += 1;
        let mut events = Vec::new();
        let Some(verdict) = verdict else {
            return events;
        };
        let Some(info) = state.info.as_mut() else {
            return events;
        };
        let mut changed = false;
        if verdict.settings_unreadable {
            for row in &mut info.targets {
                if row.enabled {
                    row.enabled = false;
                    changed = true;
                }
            }
        } else {
            for (name, enabled) in &verdict.enabled {
                if let Some(row) = info.targets.iter_mut().find(|row| row.target == *name) {
                    if row.enabled != *enabled {
                        row.enabled = *enabled;
                        changed = true;
                    }
                }
            }
        }
        let word_is_rows = matches!(
            info.state,
            NotifierState::Running | NotifierState::NoTargets | NotifierState::SettingsUnreadable
        );
        if word_is_rows {
            let word = if verdict.settings_unreadable {
                NotifierState::SettingsUnreadable
            } else if info.targets.iter().any(|row| row.enabled) {
                NotifierState::Running
            } else {
                NotifierState::NoTargets
            };
            if info.state != word {
                info.state = word;
                changed = true;
            }
        }
        if changed {
            events.push(SinkEvent::Pulse);
        }
        events
    }

    /// The toggle epoch a cycle's publication is checked against: the
    /// runtime samples it immediately before `run_cycle`, so a report is
    /// refused when a write committed while that cycle ran (WI-819).
    pub(super) fn toggle_epoch(&self) -> u64 {
        self.hold().toggles
    }

    /// The foreground record's contact presentation (B24): ONLY the named
    /// target's stamp moves, in place under this ONE guard — a concurrent
    /// cycle publication or another record can never be overwritten by a
    /// stale cloned info. Answers the payloadless pulse events to emit
    /// outside the guard; a quitting runtime or an unpublished answer
    /// presents nothing.
    pub(super) fn present_contact(&self, target: &str, contact: Option<u64>) -> Vec<SinkEvent> {
        let mut state = self.hold();
        let mut events = Vec::new();
        if state.quitting {
            return events;
        }
        let Some(info) = state.info.as_mut() else {
            return events;
        };
        let Some(row) = info.targets.iter_mut().find(|row| row.target == target) else {
            return events;
        };
        if row.last_contact == contact {
            return events;
        }
        // Merge max under THIS guard: a caller whose commit predates a
        // newer presented record (A commits 100 and presents, B commits
        // 200 and presents, A presents 100 late) never rewinds the
        // published stamp — and an older or equal answer emits no event.
        if matches!(row.last_contact, Some(presented) if contact < Some(presented)) {
            return events;
        }
        row.last_contact = contact;
        events.push(SinkEvent::Pulse);
        events
    }

    /// The published info, if any answer exists yet.
    pub(super) fn info(&self) -> Option<NotifierInfo> {
        self.hold().info.clone()
    }

    /// The published info AND its freshness of the same generation (WI-902):
    /// one hold, so the tray's snapshot can never mix generations.
    pub(super) fn published(&self) -> (Option<NotifierInfo>, Freshness) {
        let state = self.hold();
        (state.info.clone(), state.freshness.clone())
    }

    /// The protected-pause epoch a cycle's freshness is sampled against
    /// (WI-902): the runtime reads it immediately before `run_cycle`.
    pub(super) fn pause_epoch(&self) -> u64 {
        self.hold().pause_epoch
    }

    /// The cycle attaches once the exclusive service is open: every retained
    /// fact replays in hook order before the cycle is linked, and only an
    /// EMPTY pending list lets the attach land — a fact that arrived while
    /// earlier ones replayed is taken and replayed first. From the attach's
    /// own hold on, a concurrent fact reaches the cycle directly, so none is
    /// lost and none is applied twice.
    pub(super) fn attach(&self, cycle: &Arc<NotifierCycle>) {
        loop {
            let settled = {
                let mut state = self.hold();
                if state.quitting {
                    return;
                }
                let pending = std::mem::take(&mut state.pending);
                if pending.is_empty() {
                    state.cycle = Some(Arc::clone(cycle));
                    state.attached = true;
                    true
                } else {
                    // Replay with the guard dropped, then come back for what
                    // arrived meanwhile — order kept, nothing lost.
                    drop(state);
                    for fact in pending {
                        cycle.apply_lock_state(fact.locked, fact.protected, fact.at_ms);
                    }
                    false
                }
            };
            if settled {
                return;
            }
        }
    }

    /// A wake: one generation bump under the guard, so a waiter that already
    /// read the generation and one that waits both see it.
    pub(super) fn signal(&self) {
        let mut state = self.hold();
        state.gen += 1;
        self.wake.notify_all();
    }

    /// The terminal quit: the control's cycle handle goes (dropped outside
    /// the guard, so the exclusive service can release with the thread's
    /// drop), the pending facts stop mattering, and every later wake changes
    /// nothing for the thread.
    pub(super) fn quit(&self) {
        let cycle = {
            let mut state = self.hold();
            if state.quitting {
                return;
            }
            state.quitting = true;
            state.attached = false;
            state.pending.clear();
            state.cycle.take()
        };
        drop(cycle);
        self.wake.notify_all();
    }

    /// A failed scheduler's wind-down (a caught panic's cleanup, never a
    /// reused half-completed cycle): the cycle detaches and its handle goes,
    /// without the quit's terminality — the quit still belongs to the shell.
    pub(super) fn detach(&self) {
        let cycle = {
            let mut state = self.hold();
            state.attached = false;
            state.pending.clear();
            state.cycle.take()
        };
        drop(cycle);
    }

    /// The retained facts' `(locked, protected, at_ms)` triples, hook order,
    /// oldest first — the attach replay's exact input, read-only, for the
    /// tests' introspection only.
    #[cfg(test)]
    pub(super) fn pending_facts(&self) -> Vec<(bool, bool, u64)> {
        self.hold()
            .pending
            .iter()
            .map(|fact| (fact.locked, fact.protected, fact.at_ms))
            .collect()
    }

    pub(super) fn generation(&self) -> u64 {
        self.hold().gen
    }

    pub(super) fn quitting(&self) -> bool {
        self.hold().quitting
    }

    /// Whether a protected lock's pause fact STANDS (the dispatch gate's
    /// own read, WI-980): the last applied `(locked, protected)` pair is
    /// the standing verdict from its arrival — pre-attach included, a
    /// born-locked pause suppresses — and a report computed before the
    /// pause must not overwrite the paused state late either.
    pub(super) fn protected_paused(&self) -> bool {
        self.hold().fact == Some((true, true))
    }

    /// Wait in the caller's time domain. The runtime supplies an elapsed
    /// budget anchored to monotonic/sleep-aware clocks; tests may use epochs.
    pub(super) fn wait_until(&self, seen: u64, deadline_ms: u64, now_ms: impl Fn() -> u64) -> Wait {
        let mut state = self.hold();
        loop {
            if state.quitting {
                return Wait::Quit;
            }
            if state.gen != seen {
                return Wait::Signal;
            }
            let left = deadline_ms
                .checked_sub(now_ms())
                .map(Duration::from_millis)
                .unwrap_or_default();
            if left.is_zero() {
                return Wait::Deadline;
            }
            let (next, timed_out) = self
                .wake
                .wait_timeout(state, left.min(MAX_SPAN))
                .unwrap_or_else(PoisonError::into_inner);
            state = next;
            // A timeout, the clock having stepped back, or both: re-ask
            // everything before waiting again — never a spin.
            if timed_out.timed_out() && deadline_ms <= now_ms() {
                return Wait::Deadline;
            }
        }
    }
}

/// A publication never rewinds a presented contact below what a newer
/// accepted durable record already showed (B24): the presented stamp is
/// monotone per target, so an older cached sample published between a
/// record and this guard merges up. Shared by `commit` and `commit_toggle`.
fn merge_contacts(info: &mut NotifierInfo, published: &Option<NotifierInfo>) {
    let Some(published) = published else {
        return;
    };
    for row in &mut info.targets {
        if let Some(known) = published
            .targets
            .iter()
            .find(|known| known.target == row.target)
        {
            match (known.last_contact, row.last_contact) {
                (Some(presented), None) => row.last_contact = Some(presented),
                (Some(presented), Some(row_stamp)) if presented > row_stamp => {
                    row.last_contact = Some(presented);
                }
                _ => {}
            }
        }
    }
}

/// Keep actual facts, including a pause that followed an initial files
/// verdict. Intermediate pauses have no intervening check to distinguish them.
fn compact_pending(pending: &mut Vec<LockFact>) {
    let mut keep = vec![0, pending.len() - 1];
    if let Some(first) = pending
        .iter()
        .position(|fact| fact.locked && fact.protected)
    {
        keep.push(first);
        if first + 1 < pending.len() {
            keep.push(first + 1);
        }
    }
    if let Some(last) = pending
        .iter()
        .rposition(|fact| fact.locked && fact.protected)
    {
        keep.push(last);
        keep.push(last.saturating_sub(1));
    }
    let mut merged: Vec<LockFact> = Vec::with_capacity(pending.len());
    for (index, fact) in pending.drain(..).enumerate() {
        if !keep.contains(&index) {
            continue;
        }
        match merged.last_mut() {
            Some(last) if (last.locked, last.protected) == (fact.locked, fact.protected) => {}
            _ => merged.push(fact),
        }
    }
    *pending = merged;
}
