// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! A running key change vs an interrupted one (WI-1005, D.4b-c2b Task 1, B84 c), and the
//! finish of an interrupted one (WI-1008, D.4b-c2b Task 3, ADR 0069 §7), on the kit's
//! scratch stores. While another process holds the store's ordinary write lock — the
//! holder is a thread of its own, told over channels, never a clock (GOTCHA-332) — the real
//! secret read and the lock flows answer typed `key_change_running` with retry-when-finished
//! guidance, asked for no key, and answer while the holder still holds, so the check is
//! proven never to wait for release. With the lock free the same store keeps the interrupted
//! diagnosis (`lock_incomplete{rotating}`), so do the other phases, and a thread that holds
//! this store's own lock is answered from that alone: never probed, never a running key
//! change. The probe's own refusals pass through as themselves — a store another account can
//! change is `store_not_private`, a sentinel it cannot open is `io` — never read as either
//! diagnosis. The finish tests below interrupt real runs at the forward path's own steps
//! and fault points, and drive every branch through plan + execute.

use cli_core::target::LockHolder;
use cli_core::{CliError, LockPhase, StoreLock};

use super::facts::UnknownFacts;
use super::rotate::RotateKind;
use super::*;
use crate::error::CoreResult;
use crate::vault::{SlotInput, VaultId};

/// The store's write lock, held by another thread the way another AppRafter holds it, and
/// let go only when the test says so. [`Holder::take`] returns once the lock is held;
/// [`Holder::release`] lets it go and joins. A test that fails between the two drops `go`'s
/// sender, which ends the holder's wait with an error: never a hang.
pub(super) struct Holder {
    go: std::sync::mpsc::Sender<()>,
    handle: std::thread::JoinHandle<()>,
}

impl Holder {
    pub(super) fn take(store: cli_core::TargetStorePaths) -> Holder {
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

    pub(super) fn release(self) {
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
pub(super) fn cli(e: &CoreError) -> &CliError {
    let CoreError::Cli(e) = e else {
        panic!("{e:?}")
    };
    e
}

/// The running answer, typed: its code, and a retry-when-finished help.
pub(super) fn running(e: &CliError) -> bool {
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
pub(super) fn interrupted(e: &CliError) -> bool {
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
/// plan, a slot add and a slot remove — and once the lock is free, with the interrupted one
/// for every flow except `lock off`: since d4b-c2b Task 4 a free interrupted change is
/// provable, and `lock off` plans its return to files (`lock_off_tests`). (`lock off`'s
/// steps under the store lock keep the interrupted answer: a thread under its own lock is
/// answered from that.)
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
        plan_slot_add(&kit.ctx, SlotAddKind::Password, &UnknownFacts).unwrap_err(),
        plan_slot_remove(&kit.ctx, "password", &UnknownFacts).unwrap_err(),
    ] {
        assert!(interrupted(cli(&err)), "{err:?}");
    }
    // `lock off` plans: an interrupted key change, its write lock free.
    let plan = plan_off(&kit.ctx).unwrap();
    assert!(
        matches!(plan.payload.start(), LockOffStart::Rotate { .. }),
        "{:?}",
        plan.payload.start()
    );
    assert!(plan.payload.needs_secret());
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

// ——— Finishing an interrupted key change (WI-1008, D.4b-c2b Task 3; ADR 0069 §7) ———

/// `kit`'s key change interrupted in R3 by a real run: the new vault is durable on disk,
/// still retiring the old store key, `store.yaml` says `rotating` — a crash-matrix state.
/// Returns the new vault id and the recovery key the interrupted run showed, which opens
/// the store now.
pub(super) fn interrupt_at_reseal(kit: &Kit) -> (String, String) {
    let (plan, material, shown) = asked(
        kit,
        RotateKind::Rekey,
        &FixedFacts::on(b'a'),
        LOCK_PASSWORD,
        |q| match q {
            RotateQuestion::NewLockPassword => NEW_LOCK_PASSWORD.into(),
            RotateQuestion::KeepRecoveryKey { .. } => String::new(),
            other => panic!("{other:?}"),
        },
    );
    let new_id = plan.payload.new_vault_id();
    let shown = shown.expect("a new recovery key was shown");
    fail_at(&[FailAt::Reseal]);
    let err = execute(kit, plan, material);
    assert!(stopped(&err, KeyChangeLeft::Unfinished), "{err:?}");
    assert_eq!(kit.store_file().secrets, SecretsMode::Rotating);
    assert_eq!(kit.header().vault_id.to_string(), new_id);
    (new_id, shown)
}

/// What a client does — `plan_finish_rotate`, `open_at` with a typed secret, then
/// `execute_finish_rotate` — never a fabricated outcome.
fn run_finish(
    kit: &Kit,
    plan: Plan<FinishRotatePayload>,
    secret: &str,
) -> CoreResult<KeyChangeFinished> {
    let opened = open_at(
        kit.root(),
        &kit.made.store_id,
        SlotInput::from_input(SecretString::new(secret), None),
        &KdfPolicy::INSECURE_FAST,
    )?;
    match execute_finish_rotate(
        &kit.ctx,
        plan,
        opened,
        &NullReporter,
        &CancellationToken::new(),
    )? {
        Outcome::Completed { result } => Ok(result),
        other => panic!("{other:?}"),
    }
}

fn finish_with(kit: &Kit, secret: &str) -> CoreResult<KeyChangeFinished> {
    run_finish(kit, plan_finish_rotate(&kit.ctx)?, secret)
}

/// §5.4, the retire-pending branch, proven by plan + execute on a real stopped run: the
/// finish resumes forward — the caches re-encrypted, the retiring store key retired,
/// `store.yaml` `locked` — authenticating with the recovery key the interrupted run showed
/// (the surviving appropriate key), and every cache reads under the new store key
/// afterwards. Never another generation: the vault id is the interrupted run's own.
#[test]
fn a_finish_resumes_forward_under_the_key_the_interrupted_run_showed() {
    let kit = Kit::new(Shape::V0280);
    let to = kit.made.recipient();
    kit.seed(
        "prod",
        json!({
            "server_id": 1, "server_name": "p",
            "kubeconfig_age": sealed(to, YAML), "argocd_admin_password_age": sealed(to, PW),
        }),
    );
    kit.seed(
        "staging",
        json!({"server_id": 2, "server_name": "s", "kubeconfig_age": sealed(to, YAML)}),
    );
    let old_key = kit.store_key(recovery_secret(&kit.recovery()));
    let (new_id, shown) = interrupt_at_reseal(&kit);
    assert!(
        kit.open(recovery_secret(&shown)).is_ok(),
        "the key the interrupted run showed opens the store now"
    );
    let plan = plan_finish_rotate(&kit.ctx).unwrap();
    assert_eq!(plan.class, PlanClass::Bounded);
    assert!(
        plan.title
            .starts_with("Finish the interrupted key change of"),
        "{}",
        plan.title
    );
    assert_eq!(
        plan.payload.proposed().map(|v| v.to_string()),
        Some(new_id.clone())
    );
    assert_eq!(
        plan.payload.on_disk().map(|v| v.to_string()),
        Some(new_id.clone())
    );
    assert!(plan.changes.iter().any(|c| {
        c.detail.as_deref() == Some("`secrets: locked`: the interrupted key change marked done")
    }));
    assert_eq!(kit.asked.asked(), 0, "the plan asked no key of the client");
    let done = finish_with(&kit, &shown).unwrap();
    assert_eq!(done.what, FinishWhat::Finished);
    assert_eq!(done.vault_id, new_id, "never another generation");
    assert_eq!(done.opened_with.kind, LockSlotKind::RecoveryKey);
    assert_eq!(done.caches_resealed, 3, "prod's two and staging's one");
    assert!(done.caches_left.is_empty());
    assert!(done.set_aside.is_empty() && done.orphans.is_empty());
    assert!(done.hello_keys.is_empty());
    let file = kit.store_file();
    assert_eq!((file.secrets, file.rotation), (SecretsMode::Locked, None));
    let opened = kit.open(recovery_secret(&shown)).unwrap();
    assert!(opened.payload().retiring_identity().unwrap().is_none());
    let new_key = opened.payload().age_identity().unwrap();
    let record = SealedTo::StoreVault {
        store_id: kit.made.store_id.to_string(),
        vault_id: Some(new_id.clone()),
    };
    for (folder, secret, plain) in [
        ("prod", CachedSecret::Kubeconfig, YAML),
        ("prod", CachedSecret::ArgocdPassword, PW),
        ("staging", CachedSecret::Kubeconfig, YAML),
    ] {
        let h = kit.hetzner(folder);
        let armored = cache(&h, secret);
        assert_eq!(
            decrypt_with_identity_reason(armored, &new_key)
                .ok()
                .as_deref(),
            Some(plain),
            "{folder} {secret:?}"
        );
        assert!(
            decrypt_with_identity_reason(armored, &old_key).is_err(),
            "{folder} {secret:?}"
        );
        assert_eq!(h.sealed_to(secret), Some(&record), "{folder} {secret:?}");
    }
    assert!(kit
        .open(SlotSecret::Password(SecretString::new(NEW_LOCK_PASSWORD)))
        .is_ok());
    assert!(kit
        .open(SlotSecret::Password(SecretString::new(LOCK_PASSWORD)))
        .is_err());
    assert_eq!(kit.asked.asked(), 0, "no key was asked of the client");
}

/// §5.4, the marker branch: a real run crashed after R4 — the retiring store key already
/// out of the vault on disk, the caches re-encrypted, `rotating` over it, the Windows
/// Hello keys not yet handed over — and the finish does only the missing steps: the keys
/// are handed over (a recorder, never the OS) and the store is marked `locked`; no cache
/// is re-sealed again and no vault byte moves.
#[test]
fn a_finish_of_an_already_retired_change_hands_the_hello_keys_over_and_marks_it() {
    let kit = Kit::new(Shape::Roamed);
    let to = kit.made.recipient();
    kit.seed(
        "prod",
        json!({"server_id": 1, "server_name": "p", "kubeconfig_age": sealed(to, YAML)}),
    );
    let recovery = kit.recovery();
    let (plan, material, _) = asked(
        &kit,
        RotateKind::Rekey,
        &FixedFacts::on(b'a'),
        &recovery,
        |_| ACCOUNT_A.into(),
    );
    let new_id = plan.payload.new_vault_id();
    let crashing = kit.ctx.clone().with_fault(FaultPoint::AfterRetiringDropped);
    let err = execute_rotate(
        &crashing,
        plan,
        material,
        &NullReporter,
        &CancellationToken::new(),
    )
    .unwrap_err();
    assert!(err.to_string().contains("injected fault"), "{err}");
    assert_eq!(kit.store_file().secrets, SecretsMode::Rotating);
    assert!(kit.hello.calls().is_empty(), "the crash was before R4b");
    let retired_bytes = vault::file::read(&vault_path(kit.root())).unwrap();
    let opened = kit.open(recovery_secret(&recovery)).unwrap();
    assert!(opened.payload().retiring_identity().unwrap().is_none(),);
    let new_key = opened.payload().age_identity().unwrap();
    assert_eq!(
        decrypt_with_identity_reason(
            cache(&kit.hetzner("prod"), CachedSecret::Kubeconfig),
            &new_key
        )
        .ok()
        .as_deref(),
        Some(YAML),
        "R3 had run: the cache reads under the new store key already"
    );
    let done = finish_with(&kit, &recovery).unwrap();
    assert_eq!(done.what, FinishWhat::Finished);
    assert_eq!(done.vault_id, new_id);
    assert_eq!(done.caches_resealed, 0, "nothing was left to re-encrypt");
    assert_eq!(
        done.hello_keys,
        vec![HelloKeyGone {
            slot: HELLO_SLOT.to_string(),
            label: "Windows Hello".into(),
            deleted: HelloKeyDeleted::Deleted,
        }]
    );
    // The finish cleans up by id alone: the ID-only API ran, the record-taking one did
    // not — no slot record was invented to delete.
    assert_eq!(kit.hello.id_calls(), vec![(HELLO_SLOT.to_string(), true)]);
    assert_eq!(kit.hello.calls(), vec![] as Vec<(String, bool)>);
    let file = kit.store_file();
    assert_eq!((file.secrets, file.rotation), (SecretsMode::Locked, None));
    assert_eq!(
        file.slots.iter().map(|s| s.kind).collect::<Vec<_>>(),
        vec![LockSlotKind::RecoveryKey, LockSlotKind::OsPassword]
    );
    assert_eq!(
        vault::file::read(&vault_path(kit.root())).unwrap(),
        retired_bytes,
        "no vault byte moved"
    );
}

/// §5.4, the never-written branch: a real crash after R1 — `rotating` over the vault the
/// store already had, its proposed keys never written (F5: no back-out follows a crash) —
/// and the finish puts `store.yaml` back to `locked` over that vault, opened with an
/// earlier secret, and says `not_written`: no cache moved, no vault byte moved, and a key
/// the interrupted run showed opens nothing.
#[test]
fn a_finish_of_a_change_that_was_never_written_puts_the_store_back() {
    let kit = Kit::new(Shape::Default);
    let to = kit.made.recipient();
    kit.seed(
        "prod",
        json!({"server_id": 1, "server_name": "p", "kubeconfig_age": sealed(to, YAML)}),
    );
    let recovery = kit.recovery();
    let old_key = kit.store_key(recovery_secret(&recovery));
    let old_vault = vault::file::read(&vault_path(kit.root())).unwrap();
    let old_file = kit.store_file();
    let (plan, material, shown) = recovery_asked(&kit);
    let crashing = kit
        .ctx
        .clone()
        .with_fault(FaultPoint::AfterStoreFileRotating);
    let _crash = execute_rotate(
        &crashing,
        plan,
        material,
        &NullReporter,
        &CancellationToken::new(),
    )
    .unwrap_err();
    assert_eq!(kit.store_file().secrets, SecretsMode::Rotating);
    assert_eq!(
        kit.header().vault_id,
        kit.made.vault_id,
        "the proposed vault never landed"
    );
    let wrong = open_at(
        kit.root(),
        &kit.made.store_id,
        SlotInput::from_input(SecretString::new(&shown), None),
        &KdfPolicy::INSECURE_FAST,
    );
    assert!(
        matches!(
            wrong,
            Err(CoreError::Cli(CliError::UnlockFailed { attempts: 1, .. }))
        ),
        "the key of the stopped run opens nothing: {wrong:?}"
    );
    let plan = plan_finish_rotate(&kit.ctx).unwrap();
    assert!(
        plan.title.starts_with("Put back the lock state of"),
        "{}",
        plan.title
    );
    assert_ne!(plan.payload.proposed(), plan.payload.on_disk());
    let done = finish_with(&kit, &recovery).unwrap();
    assert_eq!(done.what, FinishWhat::NotWritten);
    assert_eq!(done.vault_id, kit.made.vault_id.to_string());
    assert_eq!(done.caches_resealed, 0);
    assert!(done.hello_keys.is_empty());
    assert_eq!(kit.store_file(), old_file, "store.yaml as it was");
    assert_eq!(
        vault::file::read(&vault_path(kit.root())).unwrap(),
        old_vault,
        "no vault byte moved"
    );
    let h = kit.hetzner("prod");
    assert_eq!(
        decrypt_with_identity_reason(cache(&h, CachedSecret::Kubeconfig), &old_key)
            .ok()
            .as_deref(),
        Some(YAML),
        "the cache still reads under the store key it was sealed to"
    );
    assert!(kit.open(recovery_secret(&shown)).is_err());
    assert!(kit.open(recovery_secret(&recovery)).is_ok());
}

/// A planned finish overtaken by another finisher writes nothing: the plan was made while
/// the store read `rotating`; a second run completed the change; the first run's execute,
/// under the lock, finds `locked` and returns `already_finished` with nothing written —
/// both runs went through plan + execute.
#[test]
fn a_finish_overtaken_by_another_finisher_writes_nothing() {
    let kit = Kit::new(Shape::V0280);
    let to = kit.made.recipient();
    kit.seed(
        "prod",
        json!({"server_id": 1, "server_name": "p", "kubeconfig_age": sealed(to, YAML)}),
    );
    let (new_id, shown) = interrupt_at_reseal(&kit);
    let plan = plan_finish_rotate(&kit.ctx).unwrap();
    let first = run_finish(&kit, plan.clone(), &shown).unwrap();
    assert_eq!(first.what, FinishWhat::Finished);
    let file_bytes = std::fs::read(kit.root().join(STORE_FILE)).unwrap();
    let vault_bytes = vault::file::read(&vault_path(kit.root())).unwrap();
    let second = run_finish(&kit, plan, &shown).unwrap();
    assert_eq!(second.what, FinishWhat::AlreadyFinished);
    assert_eq!(second.vault_id, new_id);
    assert_eq!(second.caches_resealed, 0);
    assert!(second.hello_keys.is_empty());
    assert_eq!(
        std::fs::read(kit.root().join(STORE_FILE)).unwrap(),
        file_bytes
    );
    assert_eq!(
        vault::file::read(&vault_path(kit.root())).unwrap(),
        vault_bytes
    );
    assert!(kit.hello.calls().is_empty(), "nothing handed over again");
    assert_eq!(kit.store_file().secrets, SecretsMode::Locked);
}

/// A finish is not planned while another writer holds the lock: the plan answers typed
/// `key_change_running` — asked for no key, while the holder still holds — and only with
/// the lock free does the same store plan. An active lock is not an interrupted operation.
#[test]
fn a_finish_is_not_planned_while_another_writer_holds_the_lock() {
    let kit = Kit::new(Shape::V0280);
    let (_new_id, _shown) = interrupt_at_reseal(&kit);
    let store = kit.ctx.store();
    let holder = Holder::take(store.clone());
    let err = plan_finish_rotate(&kit.ctx).unwrap_err();
    assert!(running(cli(&err)), "{err:?}");
    let CliError::KeyChangeRunning { store: named } = cli(&err) else {
        unreachable!("checked by running")
    };
    assert_eq!(named, store.root());
    assert_eq!(kit.asked.asked(), 0, "a running key change asks for no key");
    holder.release();
    let plan = plan_finish_rotate(&kit.ctx).unwrap();
    assert_eq!(plan.payload.from(), SecretsMode::Rotating);
}

/// After planning too, the finish never waits for another writer: with the plan made
/// while the lock was free, a holder that has taken the lock since is answered typed
/// `key_change_running` while it still holds — the execute returns, nothing waits for its
/// release, and nothing is written; once the holder lets go, the same execute completes
/// the change.
#[test]
fn a_finish_does_not_wait_for_another_writer_after_planning() {
    let kit = Kit::new(Shape::V0280);
    let to = kit.made.recipient();
    kit.seed(
        "prod",
        json!({"server_id": 1, "server_name": "p", "kubeconfig_age": sealed(to, YAML)}),
    );
    let (new_id, shown) = interrupt_at_reseal(&kit);
    let plan = plan_finish_rotate(&kit.ctx).unwrap();
    let opened = open_at(
        kit.root(),
        &kit.made.store_id,
        SlotInput::from_input(SecretString::new(&shown), None),
        &KdfPolicy::INSECURE_FAST,
    )
    .unwrap();
    let store = kit.ctx.store();
    let holder = Holder::take(store.clone());
    let file_bytes = std::fs::read(kit.root().join(STORE_FILE)).unwrap();
    let attempted = match execute_finish_rotate(
        &kit.ctx,
        plan.clone(),
        opened,
        &NullReporter,
        &CancellationToken::new(),
    ) {
        Err(e) => e,
        other => panic!("the execute waited for the holder: {other:?}"),
    };
    assert!(running(cli(&attempted)), "{attempted:?}");
    assert_eq!(
        std::fs::read(kit.root().join(STORE_FILE)).unwrap(),
        file_bytes,
        "nothing was written"
    );
    holder.release();
    let done = run_finish(&kit, plan, &shown).unwrap();
    assert_eq!(done.what, FinishWhat::Finished);
    assert_eq!(done.vault_id, new_id);
    assert_eq!(kit.store_file().secrets, SecretsMode::Locked);
}

/// What the finish refuses rather than vouch for, each said exactly and without a write:
/// a vault on disk that is neither the proposed generation nor a finished one, and a
/// `rotating` store with no vault at all.
#[test]
fn a_finish_refuses_what_it_cannot_vouch_for_and_writes_nothing() {
    // A hand-mangled `rotating_to`: the vault on disk is the change's own retire-pending
    // one, but the file names another vault.
    let kit = Kit::new(Shape::V0280);
    let (_, shown) = interrupt_at_reseal(&kit);
    say_rotating(kit.root(), VaultId([0x5a; 16]), Vec::new());
    let plan = plan_finish_rotate(&kit.ctx).unwrap();
    assert_eq!(
        plan.payload.proposed().map(|v| v.to_string()),
        Some(VaultId([0x5a; 16]).to_string())
    );
    let file_bytes = std::fs::read(kit.root().join(STORE_FILE)).unwrap();
    let vault_bytes = vault::file::read(&vault_path(kit.root())).unwrap();
    let err = run_finish(&kit, plan, &shown).unwrap_err();
    assert!(
        err.to_string()
            .contains("neither the one the interrupted key change proposed"),
        "{err}"
    );
    assert_eq!(
        std::fs::read(kit.root().join(STORE_FILE)).unwrap(),
        file_bytes
    );
    assert_eq!(
        vault::file::read(&vault_path(kit.root())).unwrap(),
        vault_bytes
    );
    // No vault: the plan refuses before any key is asked.
    let kit = Kit::new(Shape::V0280);
    let (_, _shown) = interrupt_at_reseal(&kit);
    std::fs::remove_file(vault_path(kit.root())).unwrap();
    let err = plan_finish_rotate(&kit.ctx).unwrap_err();
    assert!(
        matches!(
            &err,
            CoreError::Cli(CliError::VaultUnreadable {
                problem: cli_core::VaultProblem::Missing,
                ..
            })
        ),
        "{err:?}"
    );
    assert_eq!(kit.asked.asked(), 0);
}

/// The finish's own steps keep the forward path's fault points: a finish crashed mid-R3
/// leaves exactly R3's first folder re-sealed and the change as finishable as it was, and
/// a later finish completes it — every cache reads under the surviving key.
#[test]
fn a_finish_interrupted_midway_stays_finishable() {
    let kit = Kit::new(Shape::V0280);
    let to = kit.made.recipient();
    for (i, folder) in ["prod", "staging"].iter().enumerate() {
        kit.seed(
            folder,
            json!({"server_id": i + 1, "server_name": folder, "kubeconfig_age": sealed(to, YAML)}),
        );
    }
    let (_, shown) = interrupt_at_reseal(&kit);
    let plan = plan_finish_rotate(&kit.ctx).unwrap();
    let finishing = kit
        .ctx
        .clone()
        .with_fault(FaultPoint::AfterCachesRekeyed(0));
    let opened = open_at(
        kit.root(),
        &kit.made.store_id,
        SlotInput::from_input(SecretString::new(&shown), None),
        &KdfPolicy::INSECURE_FAST,
    )
    .unwrap();
    let err = execute_finish_rotate(
        &finishing,
        plan,
        opened,
        &NullReporter,
        &CancellationToken::new(),
    )
    .unwrap_err();
    assert!(err.to_string().contains("injected fault"), "{err}");
    assert_eq!(kit.store_file().secrets, SecretsMode::Rotating);
    let new_key = kit
        .open(recovery_secret(&shown))
        .unwrap()
        .payload()
        .age_identity()
        .unwrap();
    assert_eq!(
        decrypt_with_identity_reason(
            cache(&kit.hetzner("prod"), CachedSecret::Kubeconfig),
            &new_key
        )
        .ok()
        .as_deref(),
        Some(YAML),
        "prod was re-sealed before the fault"
    );
    assert!(
        decrypt_with_identity_reason(
            cache(&kit.hetzner("staging"), CachedSecret::Kubeconfig),
            &new_key
        )
        .is_err(),
        "staging was not"
    );
    let done = finish_with(&kit, &shown).unwrap();
    assert_eq!(done.what, FinishWhat::Finished);
    assert_eq!(done.caches_resealed, 1, "staging's cache was left");
    assert_eq!(kit.store_file().secrets, SecretsMode::Locked);
    assert_eq!(
        decrypt_with_identity_reason(
            cache(&kit.hetzner("staging"), CachedSecret::Kubeconfig),
            &new_key
        )
        .ok()
        .as_deref(),
        Some(YAML)
    );
}

/// R4b's by-id cleanup on a finish never removes a slot the authenticated vault still
/// holds: a live slot id added to `hello_drop` by hand is not handed over, and its way in
/// still opens the store; the genuinely dropped slot's key is.
#[test]
fn a_finish_never_hands_over_a_slot_the_authenticated_vault_still_holds() {
    let kit = Kit::new(Shape::Roamed);
    let to = kit.made.recipient();
    kit.seed(
        "prod",
        json!({"server_id": 1, "server_name": "p", "kubeconfig_age": sealed(to, YAML)}),
    );
    let recovery = kit.recovery();
    let (plan, material, _) = asked(
        &kit,
        RotateKind::Rekey,
        &FixedFacts::on(b'a'),
        &recovery,
        |_| ACCOUNT_A.into(),
    );
    let crashing = kit.ctx.clone().with_fault(FaultPoint::AfterRetiringDropped);
    let _ = execute_rotate(
        &crashing,
        plan,
        material,
        &NullReporter,
        &CancellationToken::new(),
    )
    .unwrap_err();
    // The live recovery slot's id, added to the drop list beside the dropped one.
    let live = kit
        .header()
        .slots
        .iter()
        .find(|slot| slot.kind == SlotKind::RecoveryKey)
        .unwrap()
        .id;
    let mut file = read_store_file(kit.root()).unwrap().unwrap();
    file.rotation.as_mut().unwrap().hello_drop.push(live);
    {
        let held = StoreLock::exclusive(&kit.ctx.store()).unwrap();
        write_store_file(kit.root(), &file, &held).unwrap();
    }
    let done = finish_with(&kit, &recovery).unwrap();
    assert_eq!(
        kit.hello.id_calls(),
        vec![(HELLO_SLOT.to_string(), true)],
        "only the dropped slot's key was handed over, by id alone"
    );
    assert!(
        !kit.hello
            .id_calls()
            .iter()
            .any(|(slot, _)| slot == &live.to_string()),
        "the live slot's id was never handed over"
    );
    assert_eq!(kit.hello.calls(), vec![] as Vec<(String, bool)>);
    assert_eq!(done.hello_keys.len(), 1);
    assert_eq!(kit.store_file().secrets, SecretsMode::Locked);
    assert!(
        kit.open(recovery_secret(&recovery)).is_ok(),
        "the live slot still opens the store"
    );
}

/// §4.5's documented state: a `locked` store whose vault was rotated in place, under the
/// lock, while `store.yaml` stayed `locked` — the recovery key kept under its own id, the
/// previous store key still retiring in the vault, `prod`'s cache sealed to that retiring
/// key. Returns the kit and the retiring store key.
fn locked_but_retiring() -> (Kit, cli_core::secrets::Identity) {
    let kit = Kit::new(Shape::V0280);
    let to = kit.made.recipient();
    kit.seed(
        "prod",
        json!({"server_id": 1, "server_name": "p", "kubeconfig_age": sealed(to, YAML)}),
    );
    let old_key = kit.store_key(recovery_secret(&kit.recovery()));
    let path = vault_path(kit.root());
    let opened = VaultFile::parse(&vault::file::read(&path).unwrap())
        .unwrap()
        .open_with_key(kit.made.data_key(), kit.made.vault_id)
        .unwrap();
    let fast = &KdfPolicy::INSECURE_FAST;
    let kept = opened
        .keep(
            opened.header().slots[0].id,
            KeptMaterial::RecoveryKey(RecoveryKey::parse(&kit.recovery()).unwrap()),
            fast,
        )
        .unwrap();
    let ids = RotationIds::draw(0, &mut OsRandom).unwrap();
    let rotated = vault::rotate(
        &opened,
        &ids,
        vec![kept],
        Vec::new(),
        WRITER,
        fast,
        &mut OsRandom,
    )
    .unwrap();
    let held = StoreLock::exclusive(&kit.ctx.store()).unwrap();
    vault::file::replace(&path, &rotated.bytes, &held).unwrap();
    drop(held);
    assert_eq!(kit.store_file().secrets, SecretsMode::Locked);
    (kit, old_key)
}

/// §4.5's documented recovery: a `locked` store whose vault still retires the previous
/// store key — `store.yaml` put back by hand mid-change — is finished, not started over:
/// the plan proceeds on the locked store, the opened payload decides, the caches move to
/// the vault's own store key, and the retiring key leaves.
#[test]
fn a_locked_store_whose_vault_still_retires_a_key_is_finished() {
    let (kit, old_key) = locked_but_retiring();
    let plan = plan_finish_rotate(&kit.ctx).unwrap();
    assert_eq!(plan.payload.from(), SecretsMode::Locked);
    assert!(plan.changes.iter().any(|c| {
        c.detail.as_deref()
            == Some(
                "`secrets: rotating` while the caches are re-encrypted and the retiring \
                     key leaves the vault, then `secrets: locked`: the interrupted key \
                     change marked done",
            )
    }));
    let done = finish_with(&kit, &kit.recovery()).unwrap();
    assert_eq!(done.what, FinishWhat::Finished);
    assert_eq!(done.caches_resealed, 1);
    assert_eq!(kit.header().vault_id.to_string(), done.vault_id);
    let file = kit.store_file();
    assert_eq!((file.secrets, file.rotation), (SecretsMode::Locked, None));
    assert_eq!(
        file.slots.iter().map(|s| s.kind).collect::<Vec<_>>(),
        vec![LockSlotKind::RecoveryKey],
        "the dropped lock password's row is gone from the mirror"
    );
    let now = kit.open(recovery_secret(&kit.recovery())).unwrap();
    assert!(now.payload().retiring_identity().unwrap().is_none());
    let new_key = now.payload().age_identity().unwrap();
    let h = kit.hetzner("prod");
    assert_eq!(
        decrypt_with_identity_reason(cache(&h, CachedSecret::Kubeconfig), &new_key)
            .ok()
            .as_deref(),
        Some(YAML)
    );
    assert!(decrypt_with_identity_reason(cache(&h, CachedSecret::Kubeconfig), &old_key).is_err());
}

/// The locked-but-retiring recovery writes the forward path's own R1 marker first: a
/// finish crashed right after it leaves `secrets: rotating` to the vault on disk — every
/// reader refuses, no cache has moved — and the store then finishes through the ordinary
/// rotating plan + execute, not a special path.
#[test]
fn a_locked_stores_finish_marks_rotating_first_and_a_crash_there_stays_finishable() {
    let (kit, old_key) = locked_but_retiring();
    let vault_id = kit.header().vault_id.to_string();
    let plan = plan_finish_rotate(&kit.ctx).unwrap();
    let finishing = kit
        .ctx
        .clone()
        .with_fault(FaultPoint::AfterStoreFileRotating);
    let opened = open_at(
        kit.root(),
        &kit.made.store_id,
        SlotInput::from_input(SecretString::new(kit.recovery().as_str()), None),
        &KdfPolicy::INSECURE_FAST,
    )
    .unwrap();
    let err = execute_finish_rotate(
        &finishing,
        plan,
        opened,
        &NullReporter,
        &CancellationToken::new(),
    )
    .unwrap_err();
    assert!(err.to_string().contains("injected fault"), "{err}");
    // The marker is durable; nothing cached has moved, and the vault still retires its key.
    let file = kit.store_file();
    assert_eq!(file.secrets, SecretsMode::Rotating);
    assert_eq!(
        file.rotation.as_ref().map(|r| r.to.to_string()),
        Some(vault_id.clone())
    );
    assert!(file
        .rotation
        .as_ref()
        .is_some_and(|r| r.hello_drop.is_empty()));
    let opened = kit.open(recovery_secret(&kit.recovery())).unwrap();
    assert!(opened.payload().retiring_identity().unwrap().is_some());
    let new_key = opened.payload().age_identity().unwrap();
    let h = kit.hetzner("prod");
    assert_eq!(
        decrypt_with_identity_reason(cache(&h, CachedSecret::Kubeconfig), &old_key)
            .ok()
            .as_deref(),
        Some(YAML),
        "no cache was re-sealed before the fault"
    );
    assert!(decrypt_with_identity_reason(cache(&h, CachedSecret::Kubeconfig), &new_key).is_err());
    // The ordinary rotating finish completes it — the same plan + execute as any
    // interrupted change.
    let plan = plan_finish_rotate(&kit.ctx).unwrap();
    assert_eq!(plan.payload.from(), SecretsMode::Rotating);
    assert_eq!(
        plan.payload.proposed().map(|v| v.to_string()),
        Some(vault_id.clone())
    );
    let done = run_finish(&kit, plan, &kit.recovery()).unwrap();
    assert_eq!(done.what, FinishWhat::Finished);
    assert_eq!(done.vault_id, vault_id);
    let file = kit.store_file();
    assert_eq!((file.secrets, file.rotation), (SecretsMode::Locked, None));
    let opened = kit.open(recovery_secret(&kit.recovery())).unwrap();
    assert!(opened.payload().retiring_identity().unwrap().is_none());
    let new_key = opened.payload().age_identity().unwrap();
    let h = kit.hetzner("prod");
    assert_eq!(
        decrypt_with_identity_reason(cache(&h, CachedSecret::Kubeconfig), &new_key)
            .ok()
            .as_deref(),
        Some(YAML)
    );
}

/// A healthy locked store whose vault retires nothing has no unfinished key change: the
/// read-only plan cannot open the vault, so it proceeds, and the run refuses with the
/// exact observation, writing nothing.
#[test]
fn a_locked_store_with_nothing_to_finish_is_refused_without_writes() {
    let kit = Kit::new(Shape::Default);
    let plan = plan_finish_rotate(&kit.ctx).unwrap();
    assert_eq!(plan.payload.from(), SecretsMode::Locked);
    let file_bytes = std::fs::read(kit.root().join(STORE_FILE)).unwrap();
    let vault_bytes = vault::file::read(&vault_path(kit.root())).unwrap();
    let err = finish_with(&kit, &kit.recovery()).unwrap_err();
    assert!(err.to_string().contains("retires no store key"), "{err}");
    assert!(err.to_string().contains("nothing was written"), "{err}");
    assert_eq!(
        std::fs::read(kit.root().join(STORE_FILE)).unwrap(),
        file_bytes
    );
    assert_eq!(
        vault::file::read(&vault_path(kit.root())).unwrap(),
        vault_bytes
    );
}

/// The outcome's wire names and an honest `what` — `finished` for a change this run
/// completed, `not_written` for one whose keys never landed, `already_finished` for a run
/// that wrote nothing behind a completing finisher, `already_backed_out` for one whose
/// proposed keys never landed and whose store another run put back.
#[test]
fn a_finish_outcome_has_its_wire_shape() {
    for (what, wire) in [
        (FinishWhat::Finished, json!("finished")),
        (FinishWhat::NotWritten, json!("not_written")),
        (FinishWhat::AlreadyFinished, json!("already_finished")),
        (FinishWhat::AlreadyBackedOut, json!("already_backed_out")),
    ] {
        assert_eq!(serde_json::to_value(what).unwrap(), wire);
    }
    let done = KeyChangeFinished {
        store: "/s".into(),
        store_id: "0123456789abcdef".into(),
        what: FinishWhat::Finished,
        vault_id: "a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5".into(),
        opened_with: SlotRef {
            id: "0123456789abcdef0123456789abcdef".into(),
            kind: LockSlotKind::RecoveryKey,
            label: "recovery key".into(),
        },
        caches_resealed: 1,
        caches_left: Vec::new(),
        orphans: Vec::new(),
        set_aside: Vec::new(),
        hello_keys: Vec::new(),
    };
    let v = serde_json::to_value(&done).unwrap();
    assert_eq!(v["what"], "finished");
    assert_eq!(v["storeId"], "0123456789abcdef");
    assert_eq!(v["vaultId"], "a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5");
    assert_eq!(v["openedWith"]["kind"], "recovery_key");
    assert_eq!(v["cachesResealed"], 1);
}

/// The finish refuses what is not its own: a store with no `store.yaml`, and the
/// interrupted states of `lock on` and `lock off`, each named as itself — never read as a
/// key change to finish (Task 4's `lock off` and those flows stay distinct).
#[test]
fn a_finish_refuses_the_states_that_are_not_its_own() {
    let dir = tempfile::tempdir().unwrap();
    let files = Context::for_desktop(dir.path().join("store"), "http://127.0.0.1:1");
    let err = plan_finish_rotate(&files).unwrap_err();
    assert!(
        matches!(err, CoreError::Cli(CliError::UsageRefused { .. })),
        "{err:?}"
    );
    for (mode, phase) in [
        (SecretsMode::Locking, LockPhase::Locking),
        (SecretsMode::Unlocking, LockPhase::Unlocking),
    ] {
        let kit = Kit::new(Shape::V0280);
        let mut file = read_store_file(kit.root()).unwrap().unwrap();
        file.secrets = mode;
        file.rotation = None;
        let held = StoreLock::exclusive(&kit.ctx.store()).unwrap();
        write_store_file(kit.root(), &file, &held).unwrap();
        let err = plan_finish_rotate(&kit.ctx).unwrap_err();
        assert!(
            matches!(
                err,
                CoreError::Cli(CliError::LockIncomplete { phase: p, .. }) if p == phase
            ),
            "{err:?}"
        );
    }
}

// ——— The three receipts: execution outcome, ID-only cleanup, command routing ———

/// Execution receipt, the lock-less side: a filesystem that cannot lock its sentinel
/// gives `try_exclusive_for` a guard holding nothing — a different result from a
/// contender's `Ok(None)`, and `vault_needs_write_lock` on a `rotating` store too, never
/// `key_change_running`. Nothing is written, and the store finishes normally once the
/// sentinel is lockable again.
#[cfg(unix)]
#[test]
fn a_lock_less_filesystem_is_never_a_running_key_change() {
    use std::os::unix::fs::PermissionsExt;
    let kit = Kit::new(Shape::V0280);
    let to = kit.made.recipient();
    kit.seed(
        "prod",
        json!({"server_id": 1, "server_name": "p", "kubeconfig_age": sealed(to, YAML)}),
    );
    let (new_id, shown) = interrupt_at_reseal(&kit);
    let plan = plan_finish_rotate(&kit.ctx).unwrap();
    let opened = open_at(
        kit.root(),
        &kit.made.store_id,
        SlotInput::from_input(SecretString::new(&shown), None),
        &KdfPolicy::INSECURE_FAST,
    )
    .unwrap();
    let store = kit.ctx.store();
    let file_bytes = std::fs::read(kit.root().join(STORE_FILE)).unwrap();
    std::fs::set_permissions(store.lock_file(), std::fs::Permissions::from_mode(0o000)).unwrap();
    let attempted = execute_finish_rotate(
        &kit.ctx,
        plan,
        opened,
        &NullReporter,
        &CancellationToken::new(),
    )
    .unwrap_err();
    std::fs::set_permissions(store.lock_file(), std::fs::Permissions::from_mode(0o644)).unwrap();
    assert!(
        matches!(
            &attempted,
            CoreError::Cli(CliError::VaultNeedsWriteLock { .. })
        ),
        "{attempted:?}"
    );
    assert!(
        !matches!(cli(&attempted), CliError::KeyChangeRunning { .. }),
        "a lock-less filesystem is not a running key change"
    );
    assert_eq!(
        std::fs::read(kit.root().join(STORE_FILE)).unwrap(),
        file_bytes,
        "nothing was written"
    );
    let done = finish_with(&kit, &shown).unwrap();
    assert_eq!(done.what, FinishWhat::Finished);
    assert_eq!(done.vault_id, new_id);
    assert_eq!(kit.store_file().secrets, SecretsMode::Locked);
}

/// Execution receipt, the two-finisher back-out: the first finish executes the back-out
/// of a change whose keys were never written (a real crash after R1); the second — armed
/// with the same plan — finds the store already `locked` under the lock and writes
/// nothing, reporting `already_backed_out` over the vault that SURVIVES (the store's old
/// generation), never the proposed unwritten id.
#[test]
fn an_overtaken_back_out_reports_the_vault_that_survives() {
    let kit = Kit::new(Shape::Default);
    let to = kit.made.recipient();
    kit.seed(
        "prod",
        json!({"server_id": 1, "server_name": "p", "kubeconfig_age": sealed(to, YAML)}),
    );
    let recovery = kit.recovery();
    let old_vault_id = kit.made.vault_id.to_string();
    let (plan_rot, material, _shown) = recovery_asked(&kit);
    let crashing = kit
        .ctx
        .clone()
        .with_fault(FaultPoint::AfterStoreFileRotating);
    let _crash = execute_rotate(
        &crashing,
        plan_rot,
        material,
        &NullReporter,
        &CancellationToken::new(),
    )
    .unwrap_err();
    let proposed = plan_finish_rotate(&kit.ctx).unwrap();
    assert_eq!(
        proposed.payload.on_disk().map(|v| v.to_string()),
        Some(old_vault_id.clone()),
        "the store's own vault is what survived"
    );
    assert_ne!(
        proposed.payload.proposed(),
        proposed.payload.on_disk(),
        "the proposed generation was never written"
    );
    // The first finisher puts the store back.
    let first = run_finish(&kit, proposed.clone(), &recovery).unwrap();
    assert_eq!(first.what, FinishWhat::NotWritten);
    assert_eq!(first.vault_id, old_vault_id);
    let file_bytes = std::fs::read(kit.root().join(STORE_FILE)).unwrap();
    let vault_bytes = vault::file::read(&vault_path(kit.root())).unwrap();
    // The second finisher, on the same plan: nothing is its own to write, and it reports
    // the surviving vault — never the proposed unwritten one.
    let second = run_finish(&kit, proposed, &recovery).unwrap();
    assert_eq!(second.what, FinishWhat::AlreadyBackedOut);
    assert_eq!(second.vault_id, old_vault_id, "the vault that survives");
    assert_eq!(second.caches_resealed, 0);
    assert_eq!(
        std::fs::read(kit.root().join(STORE_FILE)).unwrap(),
        file_bytes
    );
    assert_eq!(
        vault::file::read(&vault_path(kit.root())).unwrap(),
        vault_bytes
    );
    assert!(kit.hello.id_calls().is_empty());
}

/// Cleanup receipt, the conservative default: a client with no native Windows Hello
/// operation (`NoHelloKeys`) finishes a change that dropped a Hello slot — the key is
/// kept, said so in the outcome, never a silent pass, and never a reason to stop: the
/// store still finishes and opens with its key.
#[test]
fn a_client_without_the_native_hello_operation_keeps_the_key_and_says_so() {
    let kit = Kit::new(Shape::Roamed);
    let to = kit.made.recipient();
    kit.seed(
        "prod",
        json!({"server_id": 1, "server_name": "p", "kubeconfig_age": sealed(to, YAML)}),
    );
    let recovery = kit.recovery();
    let (plan_rot, material, _) = asked(
        &kit,
        RotateKind::Rekey,
        &FixedFacts::on(b'a'),
        &recovery,
        |_| ACCOUNT_A.into(),
    );
    let crashing = kit.ctx.clone().with_fault(FaultPoint::AfterRetiringDropped);
    let _ = execute_rotate(
        &crashing,
        plan_rot,
        material,
        &NullReporter,
        &CancellationToken::new(),
    )
    .unwrap_err();
    // The client's access is the default: no native Hello operation exists.
    let no_hello = kit
        .ctx
        .clone()
        .with_hello_keys(std::sync::Arc::new(NoHelloKeys));
    let plan = plan_finish_rotate(&no_hello).unwrap();
    let opened = open_at(
        kit.root(),
        &kit.made.store_id,
        SlotInput::from_input(SecretString::new(&recovery), None),
        &KdfPolicy::INSECURE_FAST,
    )
    .unwrap();
    let done = match execute_finish_rotate(
        &no_hello,
        plan,
        opened,
        &NullReporter,
        &CancellationToken::new(),
    )
    .unwrap()
    {
        Outcome::Completed { result } => result,
        other => panic!("{other:?}"),
    };
    assert_eq!(done.what, FinishWhat::Finished);
    assert_eq!(done.hello_keys.len(), 1);
    let deleted = &done.hello_keys[0].deleted;
    let HelloKeyDeleted::Kept { why } = deleted else {
        panic!("kept, said so: {deleted:?}")
    };
    assert!(why.contains("cannot delete"), "{why}");
    assert_eq!(
        serde_json::to_value(deleted).unwrap(),
        json!({"kind": "kept", "why": why})
    );
    // The recorder of the kit's own access was never asked through the ID-only API.
    assert!(kit.hello.id_calls().is_empty());
    assert_eq!(kit.store_file().secrets, SecretsMode::Locked);
    assert!(kit.open(recovery_secret(&recovery)).is_ok());
}

/// Routing receipt: one key-change command, both kinds, routed by the store's own state.
/// On a normal locked store both rekey and recovery start a new rotation — `plan_rotate`'s
/// own plan, per kind. On an interrupted rotating store both route to the finish, whose
/// plan mints nothing — proposed == on disk == the interrupted run's vault. A key change
/// another process is running is `key_change_running` here too, asked for no key.
#[test]
fn the_key_change_command_routes_locked_to_start_and_rotating_to_finish() {
    for kind in [RotateKind::Rekey, RotateKind::Recovery] {
        let kit = Kit::new(Shape::V0280);
        match plan_key_change(&kit.ctx, kind, &FixedFacts::on(b'a')).unwrap() {
            KeyChangePlan::Start(plan) => {
                assert_eq!(plan.class, PlanClass::Bounded);
                let wanted = match kind {
                    RotateKind::Rekey => vec![
                        (LockSlotKind::RecoveryKey, SlotFate::KeptOrNew),
                        (LockSlotKind::Password, SlotFate::Replaced),
                    ],
                    RotateKind::Recovery => vec![
                        (LockSlotKind::RecoveryKey, SlotFate::Replaced),
                        (LockSlotKind::Password, SlotFate::KeptIfGiven),
                    ],
                };
                assert_eq!(fates_of(&plan), wanted, "{kind:?} starts its own rotation");
            }
            KeyChangePlan::Finish(_) => panic!("a locked store starts a rotation, never finishes"),
        }
        let (new_id, _shown) = interrupt_at_reseal(&kit);
        match plan_key_change(&kit.ctx, kind, &FixedFacts::on(b'a')).unwrap() {
            KeyChangePlan::Start(_) => {
                panic!("an interrupted change is finished, never minted ({kind:?})")
            }
            KeyChangePlan::Finish(plan) => {
                assert_eq!(plan.payload.from(), SecretsMode::Rotating);
                assert_eq!(plan.payload.proposed(), plan.payload.on_disk());
                assert_eq!(
                    plan.payload.proposed().map(|v| v.to_string()),
                    Some(new_id.clone()),
                    "{kind:?}: never another generation"
                );
            }
        }
    }
    let kit = Kit::new(Shape::V0280);
    let (_new_id, _shown) = interrupt_at_reseal(&kit);
    let store = kit.ctx.store();
    let holder = Holder::take(store.clone());
    let err = plan_key_change(&kit.ctx, RotateKind::Recovery, &FixedFacts::on(b'a')).unwrap_err();
    assert!(running(cli(&err)), "{err:?}");
    assert_eq!(kit.asked.asked(), 0, "a running key change asks for no key");
    holder.release();
}

/// The overtaken outcome never conflates the generations it can meet. The store's own
/// vault — the one the plan saw on disk — is `already_backed_out` when the change was put
/// back; the proposed vault is `already_finished` when another finisher completed the
/// change; a third generation — the change completed and a later rotation finished too,
/// or the disk moved another way — is neither: the finish refuses with the neutral
/// `store_changed`, writing nothing and claiming no outcome.
#[test]
fn an_overtaken_finish_never_conflates_the_generations() {
    // The known old: the change was put back over the vault the plan saw.
    {
        let kit = Kit::new(Shape::Default);
        let old = kit.made.vault_id.to_string();
        let (plan_rot, material, _shown) = recovery_asked(&kit);
        let crashing = kit
            .ctx
            .clone()
            .with_fault(FaultPoint::AfterStoreFileRotating);
        let _crash = execute_rotate(
            &crashing,
            plan_rot,
            material,
            &NullReporter,
            &CancellationToken::new(),
        )
        .unwrap_err();
        let plan = plan_finish_rotate(&kit.ctx).unwrap();
        assert_eq!(
            plan.payload.on_disk().map(|v| v.to_string()),
            Some(old.clone())
        );
        let _back_out = run_finish(&kit, plan.clone(), &kit.recovery()).unwrap();
        let overtaken = run_finish(&kit, plan, &kit.recovery()).unwrap();
        assert_eq!(overtaken.what, FinishWhat::AlreadyBackedOut);
        assert_eq!(overtaken.vault_id, old, "the vault the plan saw");
    }
    // The expected new: another finisher completed the planned change.
    {
        let kit = Kit::new(Shape::V0280);
        let (new_id, shown) = interrupt_at_reseal(&kit);
        let plan = plan_finish_rotate(&kit.ctx).unwrap();
        let _first = run_finish(&kit, plan.clone(), &shown).unwrap();
        let overtaken = run_finish(&kit, plan, &shown).unwrap();
        assert_eq!(overtaken.what, FinishWhat::AlreadyFinished);
        assert_eq!(overtaken.vault_id, new_id);
    }
    // An unrelated later generation: neither the proposed vault nor the one the plan
    // saw — refused, nothing written, no outcome claimed.
    {
        let kit = Kit::new(Shape::Default);
        let (plan_rot, material, _shown) = recovery_asked(&kit);
        let crashing = kit
            .ctx
            .clone()
            .with_fault(FaultPoint::AfterStoreFileRotating);
        let _crash = execute_rotate(
            &crashing,
            plan_rot,
            material,
            &NullReporter,
            &CancellationToken::new(),
        )
        .unwrap_err();
        let plan = plan_finish_rotate(&kit.ctx).unwrap();
        // A later normal rotation ran to completion: the vault rotated in place, the
        // file locked over it.
        let path = vault_path(kit.root());
        let opened = VaultFile::parse(&vault::file::read(&path).unwrap())
            .unwrap()
            .open_with_key(kit.made.data_key(), kit.made.vault_id)
            .unwrap();
        let fast = &KdfPolicy::INSECURE_FAST;
        let kept = opened
            .keep(
                opened.header().slots[0].id,
                KeptMaterial::RecoveryKey(RecoveryKey::parse(&kit.recovery()).unwrap()),
                fast,
            )
            .unwrap();
        let ids = RotationIds::draw(0, &mut OsRandom).unwrap();
        let later = vault::rotate(
            &opened,
            &ids,
            vec![kept],
            Vec::new(),
            WRITER,
            fast,
            &mut OsRandom,
        )
        .unwrap();
        {
            let held = StoreLock::exclusive(&kit.ctx.store()).unwrap();
            vault::file::replace(&path, &later.bytes, &held).unwrap();
            let mut file = read_store_file(kit.root()).unwrap().unwrap();
            file.secrets = SecretsMode::Locked;
            file.rotation = None;
            file.slots = later
                .vault
                .header()
                .slots
                .iter()
                .map(|slot| SlotInfo {
                    kind: slot.kind.into(),
                    label: slot.label.clone(),
                })
                .collect();
            write_store_file(kit.root(), &file, &held).unwrap();
        }
        assert_ne!(
            Some(ids.vault_id.to_string()),
            plan.payload.proposed().map(|v| v.to_string()),
            "a generation of its own, not the proposed one"
        );
        assert_ne!(
            Some(ids.vault_id.to_string()),
            plan.payload.on_disk().map(|v| v.to_string()),
            "and not the one the plan saw either"
        );
        let file_bytes = std::fs::read(kit.root().join(STORE_FILE)).unwrap();
        let vault_bytes = vault::file::read(&path).unwrap();
        let err = run_finish(&kit, plan, &kit.recovery()).unwrap_err();
        assert!(
            matches!(
                err,
                CoreError::Cli(CliError::StoreChanged {
                    prepared: cli_core::SecretsModeKind::Rotating,
                    now: cli_core::SecretsModeKind::Locked,
                    ..
                })
            ),
            "{err:?}"
        );
        assert_eq!(
            std::fs::read(kit.root().join(STORE_FILE)).unwrap(),
            file_bytes
        );
        assert_eq!(vault::file::read(&path).unwrap(), vault_bytes);
    }
}
