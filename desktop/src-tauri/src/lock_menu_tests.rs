// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! `LockMachine::manual_lock_availability` — the one authoritative sample of what a manual
//! lock (Lock now) would do. The fixtures inject a real [`LockMachine`] over a steered
//! OS answer and hold it against the manual lock's own acts: what the menu may say is
//! what `lock` does, with the cached [`AuthInfo`], protection and pins in the same roles
//! they play in `lock_if` — and a sample that asks the OS nothing and reports nothing.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use apprafter_core::CancellationToken;
use apprafter_desktop_ipc::{AuthInfo, AuthOutcome, AutoLock, LockReason, LockState, Settings};

use super::{LockAvailability, LockMachine};
use crate::auth::{AuthPurpose, Authenticator, FakeAuthenticator, NoAuthenticator};
use crate::auth_cache::AuthCache;
use crate::ops::test_clock::ManualClock;

const T0: u64 = 1_700_000_000_000;
const MIN: u64 = 60_000;
/// What a test waits before it calls something stuck.
const LONG: Duration = Duration::from_secs(10);

/// An OS the test steers: `available` is what its answer says now, `asked` counts every
/// question it heard — how a test tells what the samples asked (nothing) from what the
/// start and the test's own refreshes asked.
struct Steered {
    available: AtomicBool,
    asked: AtomicUsize,
}

impl Steered {
    fn answers(available: bool) -> Arc<Self> {
        Arc::new(Self {
            available: AtomicBool::new(available),
            asked: AtomicUsize::new(0),
        })
    }
}

impl Authenticator for Steered {
    fn info(&self) -> AuthInfo {
        self.asked.fetch_add(1, SeqCst);
        if self.available.load(SeqCst) {
            FakeAuthenticator::new().info()
        } else {
            NoAuthenticator.info()
        }
    }

    fn verify(&self, _purpose: &AuthPurpose, _cancel: &CancellationToken) -> AuthOutcome {
        AuthOutcome::Verified
    }
}

/// Every state the hook is told of: the samples must add none.
#[derive(Default)]
struct Hooked(Mutex<Vec<LockState>>);

impl Hooked {
    fn calls(&self) -> Vec<LockState> {
        self.0.lock().unwrap().clone()
    }
}

struct Rig {
    clock: Arc<ManualClock>,
    hooked: Arc<Hooked>,
    machine: Arc<LockMachine>,
    cache: Arc<AuthCache>,
    #[allow(dead_code)]
    os: Arc<Steered>,
}

/// The machine over `os`, its first answer in.
fn rig(settings: Settings, os: Arc<Steered>) -> Rig {
    let clock = Arc::new(ManualClock::at(T0));
    let hooked = Arc::new(Hooked::default());
    let cache = AuthCache::new(os.clone());
    let machine = {
        let hooked = hooked.clone();
        LockMachine::new(
            settings,
            cache.clone(),
            clock.clone(),
            Box::new(move |state, _, _| hooked.0.lock().unwrap().push(state.clone())),
        )
    };
    assert!(cache.settled(LONG), "the authenticator never answered");
    Rig {
        clock,
        hooked,
        machine,
        cache,
        os,
    }
}

/// [`rig`] over a store born protected (D.4a T74): locked from the start whatever the
/// settings and the OS say.
fn rig_protected(settings: Settings, os: Arc<Steered>) -> Rig {
    let clock = Arc::new(ManualClock::at(T0));
    let hooked = Arc::new(Hooked::default());
    let cache = AuthCache::new(os.clone());
    let machine = {
        let hooked = hooked.clone();
        LockMachine::new_protected(
            settings,
            cache.clone(),
            clock.clone(),
            Box::new(move |state, _, _| hooked.0.lock().unwrap().push(state.clone())),
            true,
        )
    };
    assert!(cache.settled(LONG), "the authenticator never answered");
    Rig {
        clock,
        hooked,
        machine,
        cache,
        os,
    }
}

/// The lock on, not at start (the start asks nothing, its first answer coming in the
/// background): the ordinary unlocked rig.
fn on_at_start() -> Settings {
    Settings {
        lock_on_start: false,
        ..Settings::default()
    }
}

/// Every lock switch off, auto-lock never: what the person saved on a store whose lock
/// they had switched off.
fn all_off() -> Settings {
    Settings {
        lock_enabled: false,
        lock_on_start: false,
        lock_on_sleep: false,
        auto_lock: AutoLock::Never,
        ..Settings::default()
    }
}

/// One sample per state of the machine, and the manual lock's own act beside it: what
/// the sample names is what Lock now does, in every direction.
#[test]
fn the_sample_names_what_an_actual_manual_lock_would_do() {
    // Unlocked, switch on, the OS can verify: eligible — and Lock now fires.
    let r = rig(on_at_start(), Steered::answers(true));
    assert_eq!(
        r.machine.manual_lock_availability(),
        LockAvailability::Eligible
    );
    r.machine.lock(LockReason::Manual);
    assert_eq!(r.machine.state().reason, Some(LockReason::Manual));
    assert_eq!(
        r.machine.manual_lock_availability(),
        LockAvailability::AlreadyLocked,
        "locked, another Lock now would only close a prompt"
    );

    // Unlocked, switch off: disabled, whatever the OS says — and Lock now does nothing.
    let off = Settings {
        lock_enabled: false,
        ..on_at_start()
    };
    for available in [true, false] {
        let r = rig(off.clone(), Steered::answers(available));
        assert_eq!(
            r.machine.manual_lock_availability(),
            LockAvailability::Disabled,
            "available={available}"
        );
        r.machine.lock(LockReason::Manual);
        assert!(
            !r.machine.is_locked(),
            "available={available}: no lock fired"
        );
        assert_eq!(
            r.machine.manual_lock_availability(),
            LockAvailability::Disabled,
            "available={available}"
        );
    }

    // Unlocked, switch on, the cached answer says nothing can verify the owner:
    // unavailable — and Lock now does nothing (a lock nobody could open is no lock).
    let r = rig(on_at_start(), Steered::answers(false));
    assert_eq!(
        r.machine.manual_lock_availability(),
        LockAvailability::AuthenticationUnavailable
    );
    r.machine.lock(LockReason::Manual);
    assert!(
        !r.machine.is_locked(),
        "nothing could open it: no lock fired"
    );
    assert_eq!(
        r.machine.manual_lock_availability(),
        LockAvailability::AuthenticationUnavailable
    );

    // Locked from the start: already locked, whatever put it there.
    let r = rig(Settings::default(), Steered::answers(true));
    assert_eq!(
        r.machine.manual_lock_availability(),
        LockAvailability::AlreadyLocked
    );
}

/// Protection rewords the menu but tells the same truth as the lock: a protected store
/// with the switch saved off stays eligible while unlocked; a files store whose cached
/// answer says nothing can verify the owner is never eligible; the store's own secret
/// still opens, and the samples add no transition of their own.
#[test]
fn protection_rewords_the_menu_but_not_the_truth() {
    // A protected store, born locked whatever the settings and the OS say (D.4a T74).
    let r = rig_protected(all_off(), Steered::answers(false));
    assert_eq!(
        r.machine.manual_lock_availability(),
        LockAvailability::AlreadyLocked
    );
    let heard = r.hooked.calls().len();
    // The vault's own field opens it: protected, saved-off, unlocked — eligible, not
    // disabled, though the saved switch is off and nothing can verify the owner.
    r.machine
        .unlock_with_store_secret(|_| Ok(()), |()| {})
        .unwrap();
    assert_eq!(
        r.machine.manual_lock_availability(),
        LockAvailability::Eligible
    );
    assert_eq!(
        r.hooked.calls().len() - heard,
        1,
        "the unlock only: no sample reported anything"
    );
    // Lock now fires (the pins hold), and the sample follows.
    r.machine.lock(LockReason::Manual);
    assert!(r.machine.is_locked());
    assert_eq!(
        r.machine.manual_lock_availability(),
        LockAvailability::AlreadyLocked
    );
    assert_eq!(
        r.hooked.calls().len() - heard,
        2,
        "the lock only: no sample reported anything"
    );

    // The shell's re-read protects an unlocked files store: the pins apply while the
    // person's own switch stays saved off, and the menu keeps its eligible word.
    let r = rig(all_off(), Steered::answers(false));
    r.machine.set_protected(true);
    assert!(
        !r.machine.is_locked(),
        "the shell decides, by the key it holds"
    );
    assert_eq!(
        r.machine.manual_lock_availability(),
        LockAvailability::Eligible
    );
    r.machine.lock(LockReason::Manual);
    assert!(r.machine.is_locked(), "the actual manual lock fires too");

    // Files (not protected), switch on, nothing can verify: never eligible.
    let r = rig(on_at_start(), Steered::answers(false));
    assert_eq!(
        r.machine.manual_lock_availability(),
        LockAvailability::AuthenticationUnavailable
    );
    r.machine.lock(LockReason::Manual);
    assert!(!r.machine.is_locked());
    assert_eq!(
        r.machine.manual_lock_availability(),
        LockAvailability::AuthenticationUnavailable
    );
}

/// The sample rides the cache, never the OS: it changes when a cached answer changes (as
/// a lock's or a save's own question would learn one), asks nothing itself, reports
/// nothing, and moves no numbered change.
#[test]
fn the_sample_follows_the_cached_answer_and_asks_nothing_of_the_os() {
    let os = Steered::answers(false);
    let r = rig(on_at_start(), os.clone());
    assert_eq!(
        r.machine.manual_lock_availability(),
        LockAvailability::AuthenticationUnavailable
    );

    // One sample, read repeatedly: no question, no report, no update to the page.
    let heard = r.hooked.calls().len();
    let state = r.machine.state();
    for _ in 0..10 {
        assert_eq!(
            r.machine.manual_lock_availability(),
            LockAvailability::AuthenticationUnavailable
        );
    }
    assert_eq!(r.hooked.calls().len(), heard, "a sample reports nothing");
    assert_eq!(r.machine.state(), state, "a sample is no update");
    let asked = os.asked.load(SeqCst);

    // The OS's answer changes; the cache learns it the way a prompt's or a save's own
    // question would (the test asks, the sample never does).
    os.available.store(true, SeqCst);
    r.cache.refresh();
    assert!(r.cache.settled(LONG));
    assert_eq!(
        r.machine.manual_lock_availability(),
        LockAvailability::Eligible,
        "the cached answer is the one the sample reads"
    );

    os.available.store(false, SeqCst);
    r.cache.refresh();
    assert!(r.cache.settled(LONG));
    assert_eq!(
        r.machine.manual_lock_availability(),
        LockAvailability::AuthenticationUnavailable
    );

    // The start asked once; only the test's own two refreshes asked since.
    assert_eq!(os.asked.load(SeqCst), asked + 2, "samples asked nothing");
}

/// Reading the menu is no activity and no idle-time change: the idle lock still fires at
/// its own deadline after any number of samples, and the hook heard only that transition.
#[test]
fn reading_the_menu_never_moves_the_idle_deadline() {
    let r = rig(on_at_start(), Steered::answers(true));
    r.clock.set(T0 + 9 * MIN);
    r.machine.tick();
    assert!(!r.machine.is_locked());
    for _ in 0..25 {
        assert_eq!(
            r.machine.manual_lock_availability(),
            LockAvailability::Eligible
        );
    }
    r.clock.set(T0 + 10 * MIN);
    r.machine.tick();
    let state = r.machine.state();
    assert_eq!(
        (state.locked, state.reason, state.since_ms),
        (true, Some(LockReason::Idle), T0 + 10 * MIN),
        "the deadline stands: the samples were no activity"
    );
    assert_eq!(r.hooked.calls().len(), 1, "the idle transition only");
    assert_eq!(
        r.machine.manual_lock_availability(),
        LockAvailability::AlreadyLocked
    );
    assert_eq!(r.hooked.calls().len(), 1, "and the sample added none");
}
