// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! A running key change vs an interrupted one (WI-1005, D.4b-c2b Task 1, B84 c), on the
//! kit's scratch stores. While another process holds the store's ordinary write lock — the
//! holder is a thread of its own, told over channels, never a clock (GOTCHA-332) — the real
//! secret read and the lock flows answer typed `key_change_running` with retry-when-finished
//! guidance, asked for no key, and answer while the holder still holds, so the check is
//! proven never to wait for release. With the lock free the same store keeps the interrupted
//! diagnosis (`lock_incomplete{rotating}`), so do the other phases, and a thread that holds
//! this store's own lock is answered from that alone: never probed, never a running key
//! change. The probe's own refusals pass through as themselves — a store another account can
//! change is `store_not_private`, a sentinel it cannot open is `io` — never read as either
//! diagnosis.

use cli_core::target::LockHolder;
use cli_core::{CliError, LockPhase, StoreLock};

use super::facts::UnknownFacts;
use super::rotate::RotateKind;
use super::*;
use crate::vault::VaultId;

/// The store's write lock, held by another thread the way another AppRafter holds it, and
/// let go only when the test says so. [`Holder::take`] returns once the lock is held;
/// [`Holder::release`] lets it go and joins. A test that fails between the two drops `go`'s
/// sender, which ends the holder's wait with an error: never a hang.
struct Holder {
    go: std::sync::mpsc::Sender<()>,
    handle: std::thread::JoinHandle<()>,
}

impl Holder {
    fn take(store: cli_core::TargetStorePaths) -> Holder {
        let (held_tx, held_rx) = std::sync::mpsc::channel();
        let (go_tx, go_rx) = std::sync::mpsc::channel::<()>();
        let handle = std::thread::spawn(move || {
            let held = StoreLock::exclusive(&store).unwrap();
            assert!(held.is_held());
            held_tx.send(()).unwrap();
            go_rx
                .recv()
                .expect("the holder is released or the test is over");
        });
        held_rx.recv().unwrap();
        Holder { go: go_tx, handle }
    }

    fn release(self) {
        self.go.send(()).unwrap();
        self.handle.join().unwrap();
    }
}

/// The kit's store, reading `secrets: rotating` to `a5a5…` as R1 leaves it, before any
/// holder takes the lock.
fn rotating_kit() -> Kit {
    let kit = Kit::new(Shape::V0280);
    say_rotating(kit.root(), VaultId([0xa5; 16]), Vec::new());
    kit
}

/// A flow refusal's pass-through `CliError`.
fn cli(e: &CoreError) -> &CliError {
    let CoreError::Cli(e) = e else {
        panic!("{e:?}")
    };
    e
}

/// The running answer, typed: its code, and a retry-when-finished help.
fn running(e: &CliError) -> bool {
    use miette::Diagnostic as _;
    if !matches!(e, CliError::KeyChangeRunning { .. }) {
        return false;
    }
    e.code()
        .is_some_and(|c| c.to_string() == "apprafter::secrets::key_change_running")
        && e.help().is_some_and(|h| {
            h.to_string()
                .contains("Run this again once that AppRafter has finished")
        })
}

/// The interrupted answer, as the finish commands' door left it.
fn interrupted(e: &CliError) -> bool {
    matches!(
        e,
        CliError::LockIncomplete {
            phase: LockPhase::Rotating,
            ..
        }
    )
}

/// A reader of a rotating store whose write lock another process holds is told a key
/// change is running — asked for no key, answered while the holder still holds, so nothing
/// waited for release — and with the lock free the same read is the interrupted diagnosis
/// again.
#[test]
fn a_reader_is_told_running_while_the_writer_holds_and_interrupted_once_free() {
    let kit = rotating_kit();
    let store = kit.ctx.store();
    let holder = Holder::take(store.clone());
    let err = kit.ctx.secrets().stored_token("prod").unwrap_err();
    assert!(running(&err), "{err:?}");
    let CliError::KeyChangeRunning { store: named } = &err else {
        unreachable!("checked by running")
    };
    assert_eq!(named, store.root());
    assert_eq!(kit.asked.asked(), 0, "a running key change asks for no key");
    holder.release();
    let err = kit.ctx.secrets().stored_token("prod").unwrap_err();
    assert!(interrupted(&err), "{err:?}");
    assert_eq!(kit.asked.asked(), 0);
}

/// The lock flows refuse a rotating store whose write lock another process holds with the
/// running answer too — `lock rekey` and `lock recovery`'s plan, `lock on`, `lock off`'s
/// plan, a slot add and a slot remove — and once the lock is free, with the interrupted
/// one. (`lock off`'s steps under the store lock keep the interrupted answer: a thread
/// under its own lock is answered from that.)
#[test]
fn the_lock_flows_tell_running_from_interrupted() {
    let kit = rotating_kit();
    let store = kit.ctx.store();
    let holder = Holder::take(store.clone());
    for err in [
        plan_rotate(&kit.ctx, RotateKind::Rekey, &UnknownFacts).unwrap_err(),
        plan_on(&kit.ctx, None, WayAsked::LockPassword).unwrap_err(),
        plan_off(&kit.ctx).unwrap_err(),
        plan_slot_add(&kit.ctx, SlotAddKind::Password, &UnknownFacts).unwrap_err(),
        plan_slot_remove(&kit.ctx, "password", &UnknownFacts).unwrap_err(),
    ] {
        assert!(running(cli(&err)), "{err:?}");
    }
    holder.release();
    for err in [
        plan_rotate(&kit.ctx, RotateKind::Recovery, &UnknownFacts).unwrap_err(),
        plan_on(&kit.ctx, None, WayAsked::LockPassword).unwrap_err(),
        plan_off(&kit.ctx).unwrap_err(),
        plan_slot_add(&kit.ctx, SlotAddKind::Password, &UnknownFacts).unwrap_err(),
        plan_slot_remove(&kit.ctx, "password", &UnknownFacts).unwrap_err(),
    ] {
        assert!(interrupted(cli(&err)), "{err:?}");
    }
}

/// A thread that already holds the store lock is answered from that alone: the
/// classification names the interrupted key change without touching the sentinel — a probe
/// there would read the holder's own second handle as a stranger and mis-say running. No
/// panic, no deadlock.
#[test]
fn a_thread_holding_the_lock_itself_is_interrupted_and_never_probed() {
    let kit = rotating_kit();
    let store = kit.ctx.store();
    let held = StoreLock::exclusive(&store).unwrap();
    assert!(matches!(
        StoreLock::holder_now(&store),
        Ok(LockHolder::ThisThread)
    ));
    let err = crate::lock::slots::key_change_refusal(&store);
    assert!(interrupted(&err), "{err:?}");
    drop(held);
    assert!(matches!(
        StoreLock::holder_now(&store),
        Ok(LockHolder::Free)
    ));
}

/// The other phases keep the interrupted refusal even while the write lock is held — the
/// running answer is a rotating store's alone.
#[test]
fn another_phase_stays_interrupted_while_the_lock_is_held() {
    let kit = Kit::new(Shape::V0280);
    let store = kit.ctx.store();
    {
        // `secrets: locking`, the shape an interrupted `lock on` leaves, before the holder
        // takes the lock.
        let mut file = read_store_file(kit.root()).unwrap().unwrap();
        file.secrets = crate::secrets::SecretsMode::Locking;
        file.rotation = None;
        let held = StoreLock::exclusive(&store).unwrap();
        write_store_file(kit.root(), &file, &held).unwrap();
    }
    let holder = Holder::take(store.clone());
    let err = kit.ctx.secrets().stored_token("prod").unwrap_err();
    assert!(
        matches!(
            err,
            CliError::LockIncomplete {
                phase: LockPhase::Locking,
                ..
            }
        ),
        "{err:?}"
    );
    holder.release();
}

/// WI-1005: a probe that cannot ask the sentinel — here a `.lock` this account may not
/// open — is the probe's own `io` refusal, passed through the read: neither the running
/// nor the interrupted diagnosis, and no lock state inferred from the refusal.
#[cfg(unix)]
#[test]
fn a_probe_the_filesystem_cannot_answer_is_its_own_io_refusal() {
    use std::os::unix::fs::PermissionsExt;
    let kit = rotating_kit();
    let store = kit.ctx.store();
    std::fs::set_permissions(store.lock_file(), std::fs::Permissions::from_mode(0o000)).unwrap();
    let err = kit.ctx.secrets().stored_token("prod").unwrap_err();
    assert!(
        matches!(&err, CliError::Io(e) if e.to_string().contains(".lock")),
        "{err:?}"
    );
    assert!(!running(&err), "{err:?}");
    assert!(!interrupted(&err), "{err:?}");
    std::fs::set_permissions(store.lock_file(), std::fs::Permissions::from_mode(0o644)).unwrap();
}

/// WI-1005: a store another account can change is the probe's `store_not_private`, on the
/// read that lacks its own privacy check too — never an interrupted (or running) key
/// change read out of the refusal.
#[cfg(unix)]
#[test]
fn a_store_another_account_can_change_is_never_an_interrupted_key_change() {
    use std::os::unix::fs::PermissionsExt;
    let kit = rotating_kit();
    let store = kit.ctx.store();
    std::fs::set_permissions(store.root(), std::fs::Permissions::from_mode(0o777)).unwrap();
    let err = kit.ctx.secrets().token_presence("prod").unwrap_err();
    assert!(matches!(err, CliError::StoreNotPrivate { .. }), "{err:?}");
    assert!(!interrupted(&err), "{err:?}");
    assert!(!running(&err), "{err:?}");
    std::fs::set_permissions(store.root(), std::fs::Permissions::from_mode(0o755)).unwrap();
}
