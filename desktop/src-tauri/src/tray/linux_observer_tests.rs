// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The observer-slot proofs (WI-934, B2): a silently dead watch is
//! removed BY IDENTITY — the sampled Arc and only while it is still
//! the installed one — so a deterministic concurrent replacement
//! survives, and every liveness ask and Arc destruction runs OUTSIDE
//! the Core guards, demonstrated with reentrant fixtures and bounded
//! barriers (no sleeps, no unbounded joins, every wait released even
//! on assertion failure). The REAL `Core`, `RunState` steps and the
//! parent module's fixtures drive every path; nothing here copies a
//! production algorithm or bypasses a gate.

use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use apprafter_desktop_ipc::TrayCapability;

use super::{
    core_with, harness, presentation, proved_permit, reveal_counter, DoubleFace, TestObserver,
};
use crate::tray::contract::LossSink;
use crate::tray::linux_core::Core;
use crate::tray::linux_native::Observer;
use crate::tray::linux_worker::RunState;
use crate::tray::native_io::{ProofOutcome, SpawnOutcome};
use crate::tray::policy::{Ownership, ProofFact};

/// The one bound for every wait in this module: a deadlock regression
/// times out here and fails the test instead of hanging the binary.
const BOUND: Duration = Duration::from_secs(5);

/// The honest lost-watcher words the policy publishes, for assertions.
fn lost_watcher() -> TrayCapability {
    TrayCapability::Unavailable {
        reason: "the tray watcher was lost".into(),
    }
}

/// A watch double whose liveness ask announces entry, parks until
/// released, and then REENTERS the core's slot and policy — possible
/// only because no Core guard is held across the ask. A regression
/// that calls liveness under a guard parks holding it; the bounded
/// joins below fail the test instead of hanging it.
struct RaceObserver {
    live: Mutex<bool>,
    park: Option<Park>,
    core: Mutex<Option<Arc<Core>>>,
    reentries: Mutex<Vec<&'static str>>,
}

/// The deterministic park: the ask announces on `entered` and waits
/// bounded for the release.
struct Park {
    entered: mpsc::Sender<()>,
    release: Mutex<mpsc::Receiver<()>>,
}

/// Sends the release on scope exit — success or assertion failure —
/// so a parked fixture thread never outlives the test parked.
struct ReleaseOnDrop(mpsc::Sender<()>);

impl Drop for ReleaseOnDrop {
    fn drop(&mut self) {
        let _ = self.0.send(());
    }
}

impl RaceObserver {
    /// A DEAD watch whose liveness ask parks, plus the test's handles:
    /// the entered receiver and the release sender.
    fn parked_dead(core: Arc<Core>) -> (Arc<Self>, mpsc::Receiver<()>, mpsc::Sender<()>) {
        let (entered, entered_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let observer = Arc::new(Self {
            live: Mutex::new(false),
            park: Some(Park {
                entered,
                release: Mutex::new(release_rx),
            }),
            core: Mutex::new(Some(core)),
            reentries: Mutex::new(Vec::new()),
        });
        (observer, entered_rx, release_tx)
    }

    fn reentries(&self) -> Vec<&'static str> {
        self.reentries.lock().unwrap().clone()
    }
}

impl Observer for RaceObserver {
    fn observation_live(&self) -> bool {
        let Some(park) = self.park.as_ref() else {
            return *self.live.lock().unwrap();
        };
        let _ = park.entered.send(());
        let released = park.release.lock().unwrap().recv_timeout(BOUND).is_ok();
        // Reenter AFTER the release: the slot now holds whatever the
        // test installed during the park, so both asks target it — and
        // they can only run at all because no Core guard is held here.
        if let Some(core) = self.core.lock().unwrap().clone() {
            let slot = core.observer_live();
            let available = core.capability() == TrayCapability::Available;
            let tag = match (slot, available) {
                (true, true) => "slot-live,available",
                (true, false) => "slot-live",
                (false, _) => "slot-not-live",
            };
            self.reentries.lock().unwrap().push(tag);
        }
        self.reentries.lock().unwrap().push(if released {
            "released"
        } else {
            "release-timeout"
        });
        *self.live.lock().unwrap()
    }

    fn stop(self: Arc<Self>, _bound: Duration) {
        *self.live.lock().unwrap() = false;
    }
}

/// A watch double whose DESTRUCTOR reenters the core's slot and
/// policy and announces the reentry on a channel: Arc destruction
/// must happen outside every guard, or the bounded joins fail.
struct DropProbeObserver {
    live: Mutex<bool>,
    core: Mutex<Option<Arc<Core>>>,
    on_drop: Mutex<Option<mpsc::Sender<&'static str>>>,
}

impl DropProbeObserver {
    /// A DEAD probe whose slot Arc is the only reference, so the
    /// destructor runs exactly when the Core (or the caller) lets go.
    fn installed(core: Arc<Core>, on_drop: mpsc::Sender<&'static str>) -> Arc<dyn Observer> {
        Arc::new(Self {
            live: Mutex::new(false),
            core: Mutex::new(Some(core)),
            on_drop: Mutex::new(Some(on_drop)),
        })
    }
}

impl Observer for DropProbeObserver {
    fn observation_live(&self) -> bool {
        *self.live.lock().unwrap()
    }

    fn stop(self: Arc<Self>, _bound: Duration) {
        *self.live.lock().unwrap() = false;
    }
}

impl Drop for DropProbeObserver {
    fn drop(&mut self) {
        let Some(core) = self.core.lock().unwrap().clone() else {
            return;
        };
        // Slot access during destruction: the content is whatever the
        // replacement installed, or nothing after a take. Policy access
        // during destruction: a read and a refresh arm. All of it is
        // possible only outside every guard.
        let tag = if core.observer_live() {
            "drop:slot-live"
        } else {
            "drop:slot-not-live"
        };
        let _ = core.capability();
        core.request_refresh();
        if let Some(on_drop) = self.on_drop.lock().unwrap().take() {
            let _ = on_drop.send(tag);
        }
    }
}

/// The full proved harness over the parent's fixtures: one check sweep
/// connects, installs the scripted watch, spawns once and proves —
/// leaving the capability Available, the watch live, one proof left
/// for [`proved_permit`], and the retry clock disarmed.
fn proved_harness(
    reveal: Option<LossSink>,
) -> (Arc<Core>, RunState, DoubleFace, Arc<TestObserver>) {
    let observer = TestObserver::new();
    let mut face = DoubleFace::scripted(
        Some(Arc::clone(&observer)),
        vec![
            ProofOutcome::Anchored(ProofFact::Proved),
            ProofOutcome::Anchored(ProofFact::Proved),
        ],
        vec![SpawnOutcome::Spawned],
    );
    let core = core_with(
        Ownership::Primary,
        Some(presentation("1 approval pending")),
        reveal,
    );
    let (mut state, _mailbox) = harness(Arc::clone(&core));
    state.check(&mut face);
    (core, state, face, observer)
}

#[test]
fn take_dead_observer_takes_only_the_installed_dead_watch_once() {
    let core = core_with(Ownership::Primary, None, None);
    assert!(
        core.take_dead_observer().is_none(),
        "an empty slot has no death to report"
    );
    assert!(
        core.take_dead_observer().is_none(),
        "a repeated ask never invents a death from an empty slot"
    );

    let live = TestObserver::new();
    let installed = Arc::clone(&live) as Arc<dyn Observer>;
    core.set_observer(Some(Arc::clone(&installed)));
    assert!(
        core.take_dead_observer().is_none(),
        "a live watch is never taken"
    );
    assert!(core.observer_live(), "the live watch survives the ask");

    live.kill();
    let taken = core
        .take_dead_observer()
        .expect("the installed dead watch is taken");
    assert!(
        Arc::ptr_eq(&taken, &installed),
        "the taken Arc is exactly the installed one"
    );
    assert!(
        core.take_dead_observer().is_none(),
        "the emptied slot never dies twice"
    );
    assert!(!core.observer_live() && !core.observer_installed_and_dead());
    drop(taken);
}

#[test]
fn a_replacement_installed_while_the_dead_ask_is_parked_survives_the_take() {
    let core = core_with(Ownership::Primary, None, None);
    let (race, entered_rx, release_tx) = RaceObserver::parked_dead(Arc::clone(&core));
    core.set_observer(Some(Arc::clone(&race) as Arc<dyn Observer>));
    let _release_guard = ReleaseOnDrop(release_tx.clone());

    let (done_tx, done_rx) = mpsc::channel();
    {
        let core = Arc::clone(&core);
        thread::spawn(move || {
            let taken = core.take_dead_observer();
            let _ = done_tx.send(taken.is_some());
        });
    }
    assert_eq!(
        entered_rx.recv_timeout(BOUND).ok(),
        Some(()),
        "the dead candidate's liveness ask entered and parked"
    );

    // Install the live replacement WHILE the stale candidate's ask is
    // parked — the deterministic interleaving, no timing races.
    let fresh = TestObserver::new();
    let fresh_installed = Arc::clone(&fresh) as Arc<dyn Observer>;
    let (replaced_tx, replaced_rx) = mpsc::channel();
    {
        let core = Arc::clone(&core);
        thread::spawn(move || {
            core.set_observer(Some(fresh_installed));
            let _ = replaced_tx.send(());
        });
    }
    assert_eq!(
        replaced_rx.recv_timeout(BOUND).ok(),
        Some(()),
        "the replacement was installed during the parked ask"
    );

    let _ = release_tx.send(());
    assert_eq!(
        done_rx.recv_timeout(BOUND).ok(),
        Some(false),
        "a candidate replaced before the compare is never taken"
    );
    assert!(
        core.observer_live(),
        "the live replacement's slot survives the stale take"
    );
    assert!(!core.observer_installed_and_dead());
    let reentries = race.reentries();
    assert!(
        reentries.contains(&"slot-live"),
        "the liveness ask reentered the slot guard-free: {reentries:?}"
    );
    assert!(
        reentries.contains(&"released"),
        "the parked ask was released: {reentries:?}"
    );
    assert!(
        core.take_refresh_ticket().is_none(),
        "a stale candidate arms nothing"
    );
}

#[test]
fn admits_with_a_parked_dead_candidate_admits_the_live_replacement() {
    let (core, mut state, mut face, first) = proved_harness(None);
    let permit = proved_permit(&mut state, &mut face, &core);
    assert!(core.admits(&permit), "the fresh permit validates");

    // The installed watch dies; a parked DEAD candidate replaces it in
    // the slot while the permit stays valid.
    first.kill();
    let (race, entered_rx, release_tx) = RaceObserver::parked_dead(Arc::clone(&core));
    core.set_observer(Some(Arc::clone(&race) as Arc<dyn Observer>));
    let _release_guard = ReleaseOnDrop(release_tx.clone());

    let (done_tx, done_rx) = mpsc::channel();
    {
        let core = Arc::clone(&core);
        thread::spawn(move || {
            let admitted = core.admits(&permit);
            let _ = done_tx.send(admitted);
        });
    }
    assert_eq!(
        entered_rx.recv_timeout(BOUND).ok(),
        Some(()),
        "admits parked inside the dead candidate's guard-free liveness ask"
    );

    let fresh = TestObserver::new();
    let fresh_installed = Arc::clone(&fresh) as Arc<dyn Observer>;
    let (replaced_tx, replaced_rx) = mpsc::channel();
    {
        let core = Arc::clone(&core);
        thread::spawn(move || {
            core.set_observer(Some(fresh_installed));
            let _ = replaced_tx.send(());
        });
    }
    assert_eq!(
        replaced_rx.recv_timeout(BOUND).ok(),
        Some(()),
        "the live replacement was installed during the parked ask"
    );

    let _ = release_tx.send(());
    assert_eq!(
        done_rx.recv_timeout(BOUND).ok(),
        Some(true),
        "the stale candidate yields to the live replacement and admits"
    );
    assert!(
        core.observer_live(),
        "the replacement's slot survives the refused candidate"
    );
    assert_eq!(
        core.capability(),
        TrayCapability::Available,
        "a stale candidate never moved the era"
    );
    assert!(
        core.take_refresh_ticket().is_none(),
        "a stale candidate arms no refresh"
    );
    let reentries = race.reentries();
    assert!(
        reentries.contains(&"slot-live,available"),
        "the liveness ask reentered slot and policy guard-free: {reentries:?}"
    );
}

#[test]
fn set_observer_releases_the_replaced_watch_outside_the_guard() {
    let (core, mut state, mut face, first) = proved_harness(None);
    let _permit = proved_permit(&mut state, &mut face, &core);
    // An eligible lifecycle, then the slot holds the ONLY reference to
    // the probe: its destructor runs exactly when the Core lets go.
    first.kill();
    let removed = core
        .take_dead_observer()
        .expect("the dead scripted watch is taken");
    drop(removed);
    assert!(
        core.take_refresh_ticket().is_none(),
        "the bare identity take itself arms nothing"
    );

    let (drop_tx, drop_rx) = mpsc::channel();
    let probe = DropProbeObserver::installed(Arc::clone(&core), drop_tx);
    core.set_observer(Some(probe));

    let fresh = TestObserver::new();
    let fresh_installed = Arc::clone(&fresh) as Arc<dyn Observer>;
    let (done_tx, done_rx) = mpsc::channel();
    {
        let core = Arc::clone(&core);
        thread::spawn(move || {
            core.set_observer(Some(fresh_installed));
            let _ = done_tx.send(());
        });
    }
    assert_eq!(
        done_rx.recv_timeout(BOUND).ok(),
        Some(()),
        "the replacement completed: the old Arc's destruction never held the guard"
    );
    assert_eq!(
        drop_rx.recv_timeout(BOUND).ok(),
        Some("drop:slot-live"),
        "the replaced watch's destructor reentered the slot holding the fresh watch"
    );
    assert!(
        core.observer_live(),
        "the replacement stands after the swap"
    );
    assert_eq!(
        fresh.stop_calls(),
        0,
        "the swap never stops the replaced watch"
    );
    assert!(
        core.take_refresh_ticket().is_some(),
        "the destructor's policy reentry armed the refresh"
    );
}

#[test]
fn the_dead_take_hands_the_watch_to_the_caller_for_guard_free_destruction() {
    let (core, mut state, mut face, first) = proved_harness(None);
    let _permit = proved_permit(&mut state, &mut face, &core);
    first.kill();

    let (drop_tx, drop_rx) = mpsc::channel();
    let probe = DropProbeObserver::installed(Arc::clone(&core), drop_tx);
    core.set_observer(Some(probe));

    let taken = core
        .take_dead_observer()
        .expect("the dead probe is taken by identity");
    assert!(
        core.take_dead_observer().is_none(),
        "the slot is empty after the take"
    );
    assert!(
        core.take_refresh_ticket().is_none(),
        "the bare take arms nothing before the destruction"
    );

    let (done_tx, done_rx) = mpsc::channel();
    thread::spawn(move || {
        drop(taken);
        let _ = done_tx.send(());
    });
    assert_eq!(
        done_rx.recv_timeout(BOUND).ok(),
        Some(()),
        "the caller's destruction ran outside every guard"
    );
    assert_eq!(
        drop_rx.recv_timeout(BOUND).ok(),
        Some("drop:slot-not-live"),
        "the taken watch's destructor reentered the emptied slot and the policy"
    );
    assert!(
        core.take_refresh_ticket().is_some(),
        "the destructor's policy reentry armed the refresh"
    );
    assert!(!core.observer_live(), "the slot stays empty");
}

#[test]
fn guard_tick_takes_the_dead_watch_once_and_arms_one_refresh() {
    let (hook, reveals) = reveal_counter();
    let (core, mut state, mut face, observer) = proved_harness(Some(hook));
    assert!(core.observer_live());

    core.guard_tick();
    assert!(core.observer_live(), "a live watch survives the guard tick");
    assert!(
        core.take_refresh_ticket().is_none(),
        "a live watch arms nothing"
    );

    observer.kill();
    core.guard_tick();
    assert!(
        !core.observer_live() && !core.observer_installed_and_dead(),
        "the dead watch was removed at observation"
    );
    assert!(
        core.take_refresh_ticket().is_some(),
        "the recheck was armed by the actual take"
    );
    assert!(core.take_refresh_ticket().is_none());
    assert_eq!(
        core.capability(),
        lost_watcher(),
        "the silent death was invalidated at observation"
    );
    core.drain_reveal();
    assert_eq!(*reveals.lock().unwrap(), 1, "the death demanded the reveal");

    core.guard_tick();
    assert!(
        core.take_refresh_ticket().is_none(),
        "the emptied slot never dies twice"
    );
    core.drain_reveal();
    assert_eq!(
        *reveals.lock().unwrap(),
        1,
        "the emptied slot invents no second death"
    );
}

#[test]
fn observe_takes_the_dead_watch_once_and_arms_one_refresh() {
    let (hook, reveals) = reveal_counter();
    let (core, mut state, mut face, observer) = proved_harness(Some(hook));
    assert!(core.observer_live());

    observer.kill();
    state.observe(&mut face);
    assert!(
        !core.observer_live() && !core.observer_installed_and_dead(),
        "the dead watch was taken at observation"
    );
    assert!(
        core.take_refresh_ticket().is_some(),
        "the recheck was armed"
    );
    assert_eq!(
        core.capability(),
        lost_watcher(),
        "the silent death was invalidated at observation"
    );
    core.drain_reveal();
    assert_eq!(*reveals.lock().unwrap(), 1, "the death demanded the reveal");

    state.observe(&mut face);
    assert!(
        core.take_refresh_ticket().is_none(),
        "the emptied slot arms no second refresh"
    );
    core.drain_reveal();
    assert_eq!(
        *reveals.lock().unwrap(),
        1,
        "the emptied slot invents no second death"
    );
}

#[test]
fn ensure_observer_takes_the_dead_watch_then_installs_the_fresh_one() {
    let (hook, reveals) = reveal_counter();
    let (core, mut state, mut face, first) = proved_harness(Some(hook));
    let second = TestObserver::new();
    face.observer = Some(Arc::clone(&second));

    first.kill();
    let reason = state.ensure_observer(&mut face);
    assert_eq!(reason, None, "the fresh install succeeded");
    assert_eq!(face.count("install"), 2, "a fresh watch was installed");
    assert!(core.observer_live(), "the fresh watch stands");
    assert!(!core.observer_installed_and_dead());
    assert_eq!(
        first.stop_calls(),
        0,
        "the identity-safe take never stops the removed watch"
    );
    assert!(
        core.take_refresh_ticket().is_some(),
        "the dead take armed the recheck before the install"
    );
    core.drain_reveal();
    assert_eq!(
        *reveals.lock().unwrap(),
        1,
        "the dead take demanded the reveal"
    );
    assert_eq!(
        core.capability(),
        lost_watcher(),
        "the fresh watch alone proves nothing"
    );
}

#[test]
fn admits_takes_a_dead_watch_even_when_the_permit_is_already_stale() {
    let (hook, reveals) = reveal_counter();
    let (core, mut state, mut face, observer) = proved_harness(Some(hook));
    let permit = proved_permit(&mut state, &mut face, &core);

    // The era moves FIRST: the permit is stale before the validation.
    core.invalidate();
    core.drain_reveal();
    assert_eq!(*reveals.lock().unwrap(), 1);

    observer.kill();
    assert!(
        !core.admits(&permit),
        "a dead watch refuses even a stale permit"
    );
    assert!(
        core.take_refresh_ticket().is_some(),
        "the successful take armed the recheck despite the stale permit"
    );
    assert!(
        !core.observer_live() && !core.observer_installed_and_dead(),
        "the dead slot was removed by the validation"
    );
    assert_eq!(core.capability(), lost_watcher());

    assert!(!core.admits(&permit), "the moved era keeps refusing");
    assert!(
        core.take_refresh_ticket().is_none(),
        "the emptied slot arms no second refresh"
    );
    core.drain_reveal();
    assert_eq!(
        *reveals.lock().unwrap(),
        1,
        "the emptied slot invents no second death"
    );
}

#[test]
fn admits_refuses_a_valid_permit_once_and_never_dies_twice() {
    let (hook, reveals) = reveal_counter();
    let (core, mut state, mut face, observer) = proved_harness(Some(hook));
    let permit = proved_permit(&mut state, &mut face, &core);
    assert!(core.admits(&permit), "the fresh permit validates");
    assert!(
        core.take_refresh_ticket().is_none(),
        "a live validation arms nothing"
    );

    observer.kill();
    assert!(!core.admits(&permit), "no permit outlives its watch");
    assert!(
        core.take_refresh_ticket().is_some(),
        "the dead take armed the recheck"
    );
    assert_eq!(
        core.capability(),
        lost_watcher(),
        "the era moved with the watch"
    );
    core.drain_reveal();
    assert_eq!(*reveals.lock().unwrap(), 1);

    assert!(!core.admits(&permit), "the emptied slot keeps refusing");
    assert!(
        core.take_refresh_ticket().is_none(),
        "no repeated death from the empty slot"
    );
    core.drain_reveal();
    assert_eq!(*reveals.lock().unwrap(), 1, "no second reveal");
}

#[test]
fn admits_keeps_a_live_watch_and_fails_closed_when_the_watch_is_missing() {
    let (hook, reveals) = reveal_counter();
    let (core, mut state, mut face, _observer) = proved_harness(Some(hook));
    let permit = proved_permit(&mut state, &mut face, &core);

    assert!(
        core.admits(&permit),
        "the live watch admits the fresh permit"
    );
    assert!(
        core.observer_live(),
        "the admitted watch's slot survives untouched"
    );
    assert!(core.take_refresh_ticket().is_none());

    // The watch goes missing (an explicit reset): fail closed WITH the
    // loss — the original missing-watch behavior stands.
    core.set_observer(None);
    assert!(!core.admits(&permit), "a missing watch fails closed");
    assert_eq!(
        core.capability(),
        lost_watcher(),
        "the missing watch refused with the loss"
    );
    core.drain_reveal();
    assert_eq!(
        *reveals.lock().unwrap(),
        1,
        "the loss of the live tray demanded the reveal"
    );

    assert!(!core.admits(&permit), "the moved era keeps refusing");
    core.drain_reveal();
    assert_eq!(
        *reveals.lock().unwrap(),
        1,
        "no second loss, no second reveal"
    );
}

#[test]
fn a_replacement_after_the_dead_take_survives_the_conservative_invalidation() {
    let (core, mut state, mut face, observer) = proved_harness(None);
    let permit = proved_permit(&mut state, &mut face, &core);

    observer.kill();
    assert!(
        !core.admits(&permit),
        "the dead watch was taken and the permit refused"
    );
    assert!(
        core.take_refresh_ticket().is_some(),
        "the refresh stands armed for the worker"
    );

    // A live replacement installed AFTER the take: its slot survives
    // the conservative invalidation, and its proof is simply owed.
    let fresh = TestObserver::new();
    core.set_observer(Some(Arc::clone(&fresh) as Arc<dyn Observer>));
    assert!(
        core.observer_live(),
        "the replacement's slot survives the conservative invalidation"
    );
    assert_eq!(
        fresh.stop_calls(),
        0,
        "the conservative invalidation never stopped the replacement"
    );
    assert!(
        !core.admits(&permit),
        "the era moved: the old permit stays refused"
    );
    assert!(
        core.observer_live(),
        "the refused permit never erased the replacement"
    );
    assert_eq!(fresh.stop_calls(), 0);
}
