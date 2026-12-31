// SPDX-License-Identifier: FSL-1.1-Apache-2.0
#![allow(deprecated)]
//! `lock off` from an interrupted key change (WI-1011, D.4b-c2b Task 4; ADR 0069 §7, §5.4) on
//! the kit's scratch stores: a real run of `lock rekey` or `lock recovery` stopped at the
//! forward path's own steps and fault points leaves the store `rotating`, and the ordinary
//! authorized lock-off flow — plan, a fresh slot secret, execute under the write lock —
//! returns it to files. The opened payload decides the generation under the lock (retire
//! pending, already retired, or the store's own when the proposed keys never landed), both
//! store keys the vault holds open the caches, the folders no target uses are re-sealed and
//! named (B85), a `state.json` that stopped parsing is set aside losslessly and named (B79),
//! and the vault — with both store keys — is deleted only after every file was read back. A
//! key change another process is running is `key_change_running`, asked for no key and never
//! waited out (B84 c); the keys of the Windows Hello slots the change dropped go to the
//! client by id (WI-1008's interface) while `store.yaml` still lists them. Nothing here
//! touches an OS key store: the only Windows Hello is the kit's recorder.

use cli_core::secrets::{decrypt_with_identity_reason, CachedSecret};
use cli_core::{CliError, LockPhase, VaultProblem};

use super::finish_tests::{cli, running, Holder};
use super::rotate::FailAt;
use super::*;
use crate::secrets::transfer::credentials;
use crate::secrets::STORE_FILE;
use crate::vault::{SlotInput, VAULT_FILE};
use crate::ChangeAction;
use std::sync::Arc;

/// The kit's store, with a home of its own: the shared age key `lock off` reads or creates
/// lands in the test's temp dir, never in a real profile.
fn off_kit(shape: Shape) -> (Kit, Context) {
    let kit = Kit::new(shape);
    let ctx = kit
        .ctx
        .clone()
        .with_home_dir(Some(kit._dir.path().join("home")));
    (kit, ctx)
}

/// A real `lock rekey` of `kit` (opener: its lock password; the recovery key replaced by a
/// new one, shown), seeded with a cache on `prod` sealed to the store key the change
/// retires, stopped either by an injected failure at `fail` or by a crash at `crash`. The
/// store reads `rotating` to the new vault. Returns the new vault id and the recovery key
/// the stopped run showed, which opens the store now.
fn stop_rekey(kit: &Kit, fail: &[FailAt], crash: Option<FaultPoint>) -> (String, String) {
    let to = kit.made.recipient();
    kit.seed(
        "prod",
        json!({"server_id": 1, "server_name": "p", "kubeconfig_age": sealed(to, YAML)}),
    );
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
    let shown = shown.expect("lock rekey makes a new recovery key");
    if let Some(crash) = crash {
        let crashing = kit.ctx.clone().with_fault(crash);
        let err = execute_rotate(
            &crashing,
            plan,
            material,
            &NullReporter,
            &CancellationToken::new(),
        )
        .unwrap_err();
        assert!(
            err.to_string().contains("injected fault"),
            "{crash:?}: {err}"
        );
    } else {
        fail_at(fail);
        let err = execute(kit, plan, material);
        assert!(
            stopped(&err, KeyChangeLeft::Unfinished),
            "{fail:?}: {err:?}"
        );
    }
    assert_eq!(kit.store_file().secrets, SecretsMode::Rotating);
    (new_id, shown)
}

/// A real `lock recovery` of `kit` (opener: this computer's account password, kept), stopped
/// in R3. Returns the new vault id and the recovery key the run showed.
fn stop_recovery(kit: &Kit) -> (String, String) {
    let to = kit.made.recipient();
    kit.seed(
        "prod",
        json!({"server_id": 1, "server_name": "p", "kubeconfig_age": sealed(to, YAML)}),
    );
    let (plan, material, shown) = asked(
        kit,
        RotateKind::Recovery,
        &FixedFacts::on(b'a'),
        ACCOUNT_A,
        |q| panic!("{q:?}"),
    );
    let new_id = plan.payload.new_vault_id();
    let shown = shown.expect("lock recovery shows a new recovery key");
    fail_at(&[FailAt::Reseal]);
    let err = execute(kit, plan, material);
    assert!(stopped(&err, KeyChangeLeft::Unfinished), "{err:?}");
    assert_eq!(kit.store_file().secrets, SecretsMode::Rotating);
    (new_id, shown)
}

/// `ctx`'s vault on disk opened with `secret`, as a client opens it for `lock off`.
fn open_with(ctx: &Context, secret: &str) -> OpenedVault {
    let file = read_store_file(ctx.config_root()).unwrap().unwrap();
    open_at(
        ctx.config_root(),
        file.id.as_ref().unwrap(),
        SlotInput::from_input(SecretString::new(secret), None),
        &KdfPolicy::INSECURE_FAST,
    )
    .unwrap()
}

/// The whole client flow over `ctx`: plan, open with `secret` when the plan needs one,
/// execute to its end.
fn run_off(ctx: &Context, secret: &str) -> LockedOff {
    let plan = plan_off(ctx).unwrap();
    let opened = if plan.payload.needs_secret() {
        Some(open_with(ctx, secret))
    } else {
        None
    };
    match execute_off(ctx, plan, opened, &NullReporter, &CancellationToken::new()).unwrap() {
        Outcome::Completed { result } => result,
        other => panic!("{other:?}"),
    }
}

/// The shared age key the caches go to, read after a run put it there.
fn shared_key(ctx: &Context) -> cli_core::secrets::Identity {
    cli_core::secrets::load_identity(ctx.age_key_path())
        .unwrap()
        .expect("the shared age key is on disk")
}

/// The store as a whole `lock off` from an interrupted change leaves it: in files, `prod`'s
/// token in clear, no vault, and every seeded cache readable under the shared key — and
/// under none of the store keys the vault held.
fn assert_files_whole(kit: &Kit, ctx: &Context, seeded: &[(&str, CachedSecret, &str)]) {
    assert!(!ctx.config_root().join(VAULT_FILE).exists());
    assert_eq!(kit.store_file().secrets, SecretsMode::Files);
    let clear = credentials(&ctx.store(), "prod").unwrap();
    let crate::secrets::transfer::Credentials::Clear(token) = clear else {
        panic!("prod's token is in clear")
    };
    assert_eq!(token.expose(), TOKEN);
    let shared = shared_key(ctx);
    for (folder, secret, plain) in seeded {
        let paths = StatePaths::for_active_target(&ctx.store(), folder);
        let h = State::load_or_default(&paths)
            .unwrap()
            .hetzner_cloud
            .unwrap_or_else(|| panic!("{folder}"));
        let armored = cache(&h, *secret);
        assert_eq!(
            decrypt_with_identity_reason(armored, &shared)
                .ok()
                .as_deref(),
            Some(*plain),
            "{folder} {secret:?}"
        );
    }
}

// ——— End to end: every interrupted generation comes back to files ———

/// AC 1, the retire-pending generation: a real `lock rekey` stopped in R3 leaves the new
/// vault still retiring the old store key, `prod`'s cache sealed to that retiring key and an
/// orphan folder's beside it. The ordinary `lock off` — plan, the recovery key the
/// interrupted run showed, execute — returns the store to files: every cache readable under
/// the shared age key, the orphan named, the token in clear, the vault (and with it both
/// store keys) gone, and no key asked of the client outside its one prompt.
#[test]
fn a_lock_off_from_an_interrupted_rekey_returns_the_store_to_files() {
    let (kit, ctx) = off_kit(Shape::V0280);
    let old_key = kit.store_key(recovery_secret(&kit.recovery()));
    let to = kit.made.recipient();
    kit.seed(
        "old",
        json!({"server_id": 3, "server_name": "o", "kubeconfig_age": sealed(to, YAML)}),
    );
    let (new_id, shown) = stop_rekey(&kit, &[FailAt::Reseal], None);
    // The interrupted change's own vault, still retiring the old store key.
    let opened = kit.open(recovery_secret(&shown)).unwrap();
    assert!(opened.payload().retiring_identity().unwrap().is_some());
    assert_eq!(kit.header().vault_id.to_string(), new_id);

    let plan = plan_off(&ctx).unwrap();
    assert_eq!(plan.class, PlanClass::Destructive);
    assert!(plan.payload.needs_secret());
    assert!(
        matches!(plan.payload.start(), LockOffStart::Rotate { to, .. } if to.to_string() == new_id),
        "{:?}",
        plan.payload.start()
    );
    assert_eq!(plan.payload.store_id(), Some(&kit.made.store_id));
    assert!(
        plan.title
            .starts_with("Finish the interrupted key change and unlock the secrets of"),
        "{}",
        plan.title
    );
    let cache_named = |object: &str| {
        plan.changes.iter().any(|c| {
            c.kind == "Cache"
                && c.object == object
                && c.detail.as_deref().is_some_and(|d| {
                    d.contains("none of the vault's age keys") && d.contains("dropped if")
                })
        })
    };
    assert!(cache_named("prod"), "{:?}", plan.changes);
    assert!(
        cache_named("old"),
        "the orphan folder's cache is named: {:?}",
        plan.changes
    );
    assert_eq!(kit.asked.asked(), 0, "the plan asked no key of the client");
    let vault_before = vault::file::read(&vault_path(ctx.config_root())).unwrap();
    assert_eq!(
        std::fs::read(ctx.config_root().join(VAULT_FILE)).unwrap(),
        vault_before,
        "the plan wrote nothing"
    );

    let done = run_off(&ctx, &shown);
    assert!(
        done.caches_dropped.is_empty() && done.caches_left.is_empty(),
        "{done:?}"
    );
    assert_eq!(done.caches_resealed, 2, "prod's and the orphan folder's");
    assert_eq!(
        done.tokens_restored,
        vec!["prod".to_string()],
        "the token the vault holds, in clear"
    );
    assert_eq!(
        done.orphans,
        vec![super::super::reseal::orphan_line(
            &ctx.store().state_dir("old")
        )],
        "{done:?}"
    );
    assert_eq!(done.store_id.as_deref(), Some(kit.made.store_id.as_str()));
    assert_eq!(kit.asked.asked(), 0, "no key was asked of the client");
    assert_files_whole(
        &kit,
        &ctx,
        &[
            ("prod", CachedSecret::Kubeconfig, YAML),
            ("old", CachedSecret::Kubeconfig, YAML),
        ],
    );
    // The retired store key opens nothing any more: it went with the vault.
    let armored = cache(&kit.hetzner("prod"), CachedSecret::Kubeconfig).to_string();
    assert!(decrypt_with_identity_reason(&armored, &old_key).is_err());
}

/// AC 1, the already-retired generation: a real `lock rekey` crashed after R4 — the retiring
/// store key out of the vault, every cache under the new one, `rotating` over it — and the
/// `lock off` re-seals from the vault's current key alone.
#[test]
fn a_lock_off_from_an_already_retired_change_reseals_under_the_new_key() {
    let (kit, ctx) = off_kit(Shape::V0280);
    let old_key = kit.store_key(recovery_secret(&kit.recovery()));
    let (_, shown) = stop_rekey(&kit, &[], Some(FaultPoint::AfterRetiringDropped));
    let opened = kit.open(recovery_secret(&shown)).unwrap();
    assert!(
        opened.payload().retiring_identity().unwrap().is_none(),
        "R4 had run: the retiring key is out"
    );
    let new_key = opened.payload().age_identity().unwrap();
    let done = run_off(&ctx, &shown);
    assert_eq!(done.caches_resealed, 1, "{done:?}");
    assert!(
        done.set_aside.is_empty() && done.orphans.is_empty(),
        "{done:?}"
    );
    assert_files_whole(&kit, &ctx, &[("prod", CachedSecret::Kubeconfig, YAML)]);
    let armored = cache(&kit.hetzner("prod"), CachedSecret::Kubeconfig).to_string();
    assert!(decrypt_with_identity_reason(&armored, &old_key).is_err());
    assert!(decrypt_with_identity_reason(&armored, &new_key).is_err());
}

/// AC 1, the never-written generation: a real run crashed after R1 — `rotating` over the
/// store's own vault, its proposed keys never on disk — and the `lock off` opens that vault
/// with the store's own recovery key and returns the store to files from it.
#[test]
fn a_lock_off_from_a_change_that_was_never_written_unlocks_the_store_s_own_vault() {
    let (kit, ctx) = off_kit(Shape::V0280);
    let (_, shown_never_valid) = stop_rekey(&kit, &[], Some(FaultPoint::AfterStoreFileRotating));
    assert_eq!(
        kit.header().vault_id,
        kit.made.vault_id,
        "the proposed vault never landed"
    );
    // The key the stopped run showed opens nothing: the store's own key is the way in.
    assert!(open_at(
        ctx.config_root(),
        &kit.made.store_id,
        SlotInput::from_input(SecretString::new(&shown_never_valid), None),
        &KdfPolicy::INSECURE_FAST,
    )
    .is_err());
    let done = run_off(&ctx, &kit.recovery());
    assert_eq!(done.caches_resealed, 1, "{done:?}");
    assert_eq!(done.store_id.as_deref(), Some(kit.made.store_id.as_str()));
    assert_files_whole(&kit, &ctx, &[("prod", CachedSecret::Kubeconfig, YAML)]);
}

/// AC 1, mixed generations per folder: a real `lock rekey` crashed mid-R3 — `prod`'s cache
/// already under the new store key, `staging`'s still under the retiring one — and one
/// `lock off` re-seals each folder from whichever key holds it.
#[test]
fn a_lock_off_reseals_each_folder_under_whichever_store_key_holds_it() {
    let (kit, ctx) = off_kit(Shape::V0280);
    let old_key = kit.store_key(recovery_secret(&kit.recovery()));
    let to = kit.made.recipient();
    kit.seed(
        "staging",
        json!({"server_id": 2, "server_name": "s", "argocd_admin_password_age": sealed(to, PW)}),
    );
    let (_, shown) = stop_rekey(&kit, &[], Some(FaultPoint::AfterCachesRekeyed(0)));
    // The folders walk in name order: prod's cache re-sealed to the new store key, staging's
    // still under the retiring one.
    let prod_state = kit.hetzner("prod");
    let prod = cache(&prod_state, CachedSecret::Kubeconfig).to_string();
    let staging_state = kit.hetzner("staging");
    let staging = cache(&staging_state, CachedSecret::ArgocdPassword).to_string();
    let new_key = kit.store_key(recovery_secret(&shown));
    assert!(
        decrypt_with_identity_reason(&prod, &new_key).is_ok(),
        "prod: new key"
    );
    assert!(
        decrypt_with_identity_reason(&staging, &old_key).is_ok(),
        "staging: the retiring key"
    );
    let done = run_off(&ctx, &shown);
    assert_eq!(done.caches_resealed, 2, "{done:?}");
    assert!(done.caches_dropped.is_empty(), "{done:?}");
    assert_files_whole(
        &kit,
        &ctx,
        &[
            ("prod", CachedSecret::Kubeconfig, YAML),
            ("staging", CachedSecret::ArgocdPassword, PW),
        ],
    );
}

/// AC 1, an interrupted `lock recovery`: the new recovery key the interrupted run showed
/// opens the store, and the same flow returns it to files.
#[test]
fn a_lock_off_from_an_interrupted_recovery_works_the_same() {
    let (kit, ctx) = off_kit(Shape::Default);
    let (_, shown) = stop_recovery(&kit);
    assert!(kit.open(recovery_secret(&shown)).is_ok());
    let plan = plan_off(&ctx).unwrap();
    assert!(matches!(plan.payload.start(), LockOffStart::Rotate { .. }));
    let done = run_off(&ctx, &shown);
    assert_eq!(done.caches_resealed, 1, "{done:?}");
    assert_files_whole(&kit, &ctx, &[("prod", CachedSecret::Kubeconfig, YAML)]);
}

// ——— Refusals: a running change, a changed store, no valid opener ———

/// AC 1: a key change another process is running right now is `key_change_running` — the
/// plan asked for no key, the execute answers under the lock without waiting for the
/// holder's release and writes nothing — and once the holder lets go, the same store is
/// unlocked by the same flow.
#[test]
fn a_running_key_change_is_never_unlocked_and_writes_nothing() {
    let (kit, ctx) = off_kit(Shape::V0280);
    let (_, shown) = stop_rekey(&kit, &[FailAt::Reseal], None);
    let plan = plan_off(&ctx).unwrap();
    let opened = open_with(&ctx, &shown);
    let store = ctx.store();
    let holder = Holder::take(store.clone());
    // Planning while held: the running answer, asked for no key.
    let held_plan = plan_off(&ctx).unwrap_err();
    assert!(running(cli(&held_plan)), "{held_plan:?}");
    assert_eq!(kit.asked.asked(), 0);
    // Executing while held: the execute does not wait for the holder's release.
    let file_bytes = std::fs::read(ctx.config_root().join(STORE_FILE)).unwrap();
    let vault_bytes = vault::file::read(&vault_path(ctx.config_root())).unwrap();
    let attempted = execute_off(
        &ctx,
        plan,
        Some(opened),
        &NullReporter,
        &CancellationToken::new(),
    );
    assert!(
        running(cli(&attempted.unwrap_err())),
        "the execute waited for the holder"
    );
    assert_eq!(
        std::fs::read(ctx.config_root().join(STORE_FILE)).unwrap(),
        file_bytes,
        "nothing was written"
    );
    assert_eq!(
        vault::file::read(&vault_path(ctx.config_root())).unwrap(),
        vault_bytes,
        "the vault stands, both keys in it"
    );
    holder.release();
    // With the lock free, the same store is unlocked.
    let done = run_off(&ctx, &shown);
    assert_eq!(done.caches_resealed, 1, "{done:?}");
    assert_files_whole(&kit, &ctx, &[("prod", CachedSecret::Kubeconfig, YAML)]);
}

/// AC 1: a store the change was completed on since the plan — a finisher marked `locked`
/// under the lock — is `store_changed`: the run refuses and writes nothing, never silently
/// overwriting newer state.
#[test]
fn a_change_completed_since_the_plan_refuses_the_run() {
    use crate::lock::{execute_finish_rotate, plan_finish_rotate};
    let (kit, ctx) = off_kit(Shape::V0280);
    let (_, shown) = stop_rekey(&kit, &[FailAt::Reseal], None);
    let plan = plan_off(&ctx).unwrap();
    let opened = open_with(&ctx, &shown);
    // A finisher completes the change between this plan and this run.
    let finished = plan_finish_rotate(&ctx).unwrap();
    match execute_finish_rotate(
        &ctx,
        finished,
        open_with(&ctx, &shown),
        &NullReporter,
        &CancellationToken::new(),
    )
    .unwrap()
    {
        Outcome::Completed { .. } => {}
        other => panic!("{other:?}"),
    }
    assert_eq!(kit.store_file().secrets, SecretsMode::Locked);
    let file_bytes = std::fs::read(ctx.config_root().join(STORE_FILE)).unwrap();
    let vault_bytes = vault::file::read(&vault_path(ctx.config_root())).unwrap();
    let err = execute_off(
        &ctx,
        plan,
        Some(opened),
        &NullReporter,
        &CancellationToken::new(),
    )
    .unwrap_err();
    assert!(
        matches!(
            &err,
            CoreError::Cli(CliError::StoreChanged {
                prepared: cli_core::SecretsModeKind::Rotating,
                now: cli_core::SecretsModeKind::Locked,
                ..
            })
        ),
        "{err:?}"
    );
    assert_eq!(
        std::fs::read(ctx.config_root().join(STORE_FILE)).unwrap(),
        file_bytes
    );
    assert_eq!(
        vault::file::read(&vault_path(ctx.config_root())).unwrap(),
        vault_bytes
    );
}

/// AC 1: a wrong secret — the store's own earlier recovery key, or the key of a generation
/// that never landed — and no opener at all unlock nothing and mutate nothing.
#[test]
fn a_wrong_or_missing_opener_unlocks_nothing() {
    let (kit, ctx) = off_kit(Shape::V0280);
    let (_, shown) = stop_rekey(&kit, &[FailAt::Reseal], None);
    let file_bytes = std::fs::read(ctx.config_root().join(STORE_FILE)).unwrap();
    let vault_bytes = vault::file::read(&vault_path(ctx.config_root())).unwrap();
    // The store's own earlier recovery key does not open the change's vault.
    assert!(matches!(
        open_at(
            ctx.config_root(),
            &kit.made.store_id,
            SlotInput::from_input(SecretString::new(kit.recovery()), None),
            &KdfPolicy::INSECURE_FAST,
        ),
        Err(CoreError::Cli(CliError::UnlockFailed { .. }))
    ));
    // A run without the opener it needs is refused before any write.
    let plan = plan_off(&ctx).unwrap();
    let err = execute_off(&ctx, plan, None, &NullReporter, &CancellationToken::new()).unwrap_err();
    assert!(
        err.to_string()
            .contains("needs the store's lock password or recovery key")
            && err.to_string().contains("nothing was written"),
        "{err}"
    );
    assert_eq!(
        std::fs::read(ctx.config_root().join(STORE_FILE)).unwrap(),
        file_bytes
    );
    assert_eq!(
        vault::file::read(&vault_path(ctx.config_root())).unwrap(),
        vault_bytes
    );
    // The right opener still finishes the job afterwards.
    let done = run_off(&ctx, &shown);
    assert_eq!(done.caches_resealed, 1);
    assert_files_whole(&kit, &ctx, &[("prod", CachedSecret::Kubeconfig, YAML)]);
}

/// A `rotating` store with no vault at all is never called recoverable: the plan refuses,
/// naming what is missing, as the finish does — the tokens went with no vault to read.
#[test]
fn a_rotating_store_with_no_vault_is_never_unlocked() {
    let (kit, ctx) = off_kit(Shape::V0280);
    let (_, _shown) = stop_rekey(&kit, &[FailAt::Reseal], None);
    std::fs::remove_file(vault_path(ctx.config_root())).unwrap();
    let err = plan_off(&ctx).unwrap_err();
    assert!(
        matches!(
            &err,
            CoreError::Cli(CliError::VaultUnreadable {
                problem: VaultProblem::Missing,
                ..
            })
        ),
        "{err:?}"
    );
    assert!(
        format!("{err:?}").contains("no vault on disk to unlock"),
        "{err:?}"
    );
}

/// The shipped refusals stand beside the new start: a `store.yaml` that reads `rotating`
/// with no key change named is unreadable, and a plain locked store still plans its own
/// ordinary unlock (`from: locked`) — its behavior is off_tests' to hold.
#[test]
fn the_shipped_refusals_stand() {
    let (kit, ctx) = off_kit(Shape::V0280);
    let id = kit.made.store_id.as_str();
    std::fs::write(
        ctx.config_root().join(STORE_FILE),
        format!("format: 1\nsecrets: rotating\nid: {id}\n"),
    )
    .unwrap();
    let err = plan_off(&ctx).unwrap_err();
    assert!(
        matches!(err, CoreError::Cli(CliError::StoreFileUnreadable { .. })),
        "{err:?}"
    );
    let (_kit, ctx) = off_kit(Shape::V0280);
    let held = StoreLock::exclusive(&ctx.store()).unwrap();
    let locked = crate::secrets::StoreFile {
        secrets: SecretsMode::Locked,
        rotation: None,
        ..read_store_file(ctx.config_root()).unwrap().unwrap()
    };
    write_store_file(ctx.config_root(), &locked, &held).unwrap();
    drop(held);
    let plan = plan_off(&ctx).unwrap();
    assert!(matches!(
        plan.payload.start(),
        LockOffStart::Unlock {
            from: SecretsMode::Locked,
            ..
        }
    ));
}

// ——— Corrupt state: set aside losslessly, named, never a silent drop ———

/// AC 1: an orphan folder's `state.json` that stops parsing after the plan is renamed aside
/// — the bytes preserved — and named in the outcome; the recovery itself completes.
#[test]
fn an_orphan_state_file_that_stops_parsing_after_the_plan_is_set_aside_and_named() {
    let (kit, ctx) = off_kit(Shape::V0280);
    let to = kit.made.recipient();
    kit.seed(
        "old",
        json!({"server_id": 3, "server_name": "o", "kubeconfig_age": sealed(to, YAML)}),
    );
    let (_, shown) = stop_rekey(&kit, &[FailAt::Reseal], None);
    let plan = plan_off(&ctx).unwrap();
    assert!(plan.payload.needs_secret());
    let paths = StatePaths::for_active_target(&ctx.store(), "old");
    std::fs::write(paths.state_file(), b"{ not json").unwrap();
    let done = run_off(&ctx, &shown);
    assert_eq!(done.set_aside.len(), 1, "{done:?}");
    assert!(
        done.set_aside[0].starts_with(
            "a state file in a folder no target uses did not parse and was renamed to "
        ),
        "{}",
        done.set_aside[0]
    );
    assert!(!paths.state_file().exists());
    let aside = aside_file(paths.state_dir());
    assert_eq!(
        std::fs::read(&aside).unwrap(),
        b"{ not json",
        "lossless: the bytes stand"
    );
    // The recovery completed around it: prod's cache alone moved, and the store is files.
    assert_eq!(kit.store_file().secrets, SecretsMode::Files);
    assert_eq!(done.caches_resealed, 1, "{done:?}");
}

/// AC 1: a target's `state.json` that stops parsing after the plan is set aside and named
/// with its rebuild, and the recovery still returns the store to files.
#[test]
fn a_target_state_file_that_stops_parsing_after_the_plan_is_set_aside_and_named() {
    let (kit, ctx) = off_kit(Shape::V0280);
    let (_, shown) = stop_rekey(&kit, &[FailAt::Reseal], None);
    let plan = plan_off(&ctx).unwrap();
    assert!(
        plan.changes.iter().all(|c| c.kind != "State"),
        "the state parsed at plan: nothing to name yet: {:?}",
        plan.changes
    );
    let paths = StatePaths::for_active_target(&ctx.store(), "prod");
    std::fs::write(paths.state_file(), b"{ not json").unwrap();
    let done = run_off(&ctx, &shown);
    assert_eq!(done.set_aside.len(), 1, "{done:?}");
    assert!(
        done.set_aside[0]
            .starts_with("the state file of target `prod` did not parse and was renamed to "),
        "{}",
        done.set_aside[0]
    );
    assert!(
        done.set_aside[0].contains("import --force"),
        "{}",
        done.set_aside[0]
    );
    assert_eq!(kit.store_file().secrets, SecretsMode::Files);
}

/// An orphan folder's `state.json` that does not parse before the plan is ever made: the
/// plan discovers and names it, the run preserves its bytes by the named durable set-aside
/// (B79), and the recovery itself completes — a corrupt state that predates the plan never
/// strands the owner, on the documented interrupted start (rotating).
#[test]
fn an_unparsable_orphan_state_predates_the_plan_and_is_set_aside_named() {
    let (kit, ctx) = off_kit(Shape::V0280);
    let to = kit.made.recipient();
    kit.seed(
        "old",
        json!({"server_id": 3, "server_name": "o", "kubeconfig_age": sealed(to, YAML)}),
    );
    let (_, shown) = stop_rekey(&kit, &[FailAt::Reseal], None);
    let paths = StatePaths::for_active_target(&ctx.store(), "old");
    std::fs::write(paths.state_file(), b"{ not json").unwrap();
    // The plan proceeds and names the set-aside before anything is asked.
    let plan = plan_off(&ctx).unwrap();
    assert!(plan.payload.needs_secret());
    assert!(
        plan.changes.iter().any(|c| {
            c.kind == "State"
                && c.object == "old"
                && c.detail
                    .as_deref()
                    .is_some_and(|d| d.contains("renamed aside") && d.contains("never deleted"))
        }),
        "{:?}",
        plan.changes
    );
    let done = run_off(&ctx, &shown);
    assert_eq!(done.set_aside.len(), 1, "{done:?}");
    assert!(
        done.set_aside[0].starts_with(
            "a state file in a folder no target uses did not parse and was renamed to "
        ),
        "{}",
        done.set_aside[0]
    );
    assert!(!paths.state_file().exists());
    let aside = aside_file(paths.state_dir());
    assert_eq!(
        std::fs::read(&aside).unwrap(),
        b"{ not json",
        "lossless: the bytes stand"
    );
    // The recovery completed around it: prod's cache moved, the store is files.
    assert_eq!(kit.store_file().secrets, SecretsMode::Files);
    assert_eq!(done.caches_resealed, 1, "{done:?}");
    assert_files_whole(&kit, &ctx, &[("prod", CachedSecret::Kubeconfig, YAML)]);
}

/// A target's `state.json` that does not parse before the plan is ever made: discovered and
/// named at plan, preserved by the named durable set-aside on execute, the recovery
/// completes — and, no readable cache moving, the shared age key is neither read nor
/// created (D.4a f Task 3).
#[test]
fn an_unparsable_target_state_predates_the_plan_and_is_set_aside_named() {
    let (kit, ctx) = off_kit(Shape::V0280);
    let (_, shown) = stop_rekey(&kit, &[FailAt::Reseal], None);
    let paths = StatePaths::for_active_target(&ctx.store(), "prod");
    std::fs::write(paths.state_file(), b"{ not json").unwrap();
    let plan = plan_off(&ctx).unwrap();
    assert!(plan.payload.needs_secret());
    assert!(
        plan.changes.iter().any(|c| {
            c.kind == "State"
                && c.object == "prod"
                && c.detail
                    .as_deref()
                    .is_some_and(|d| d.contains("renamed aside") && d.contains("import --force"))
        }),
        "{:?}",
        plan.changes
    );
    assert!(
        plan.changes.iter().all(|c| c.kind != "AgeKey"),
        "no readable cache, no key: {:?}",
        plan.changes
    );
    let done = run_off(&ctx, &shown);
    assert_eq!(done.set_aside.len(), 1, "{done:?}");
    assert!(
        done.set_aside[0]
            .starts_with("the state file of target `prod` did not parse and was renamed to "),
        "{}",
        done.set_aside[0]
    );
    let aside = aside_file(paths.state_dir());
    assert_eq!(std::fs::read(&aside).unwrap(), b"{ not json", "lossless");
    assert!(
        !ctx.age_key_path().exists(),
        "no cache moved, no key created"
    );
    assert_eq!(done.caches_resealed, 0, "{done:?}");
    assert_eq!(kit.store_file().secrets, SecretsMode::Files);
    // The tokens still came back to files.
    let clear = credentials(&ctx.store(), "prod").unwrap();
    let crate::secrets::transfer::Credentials::Clear(token) = clear else {
        panic!("prod's token is in clear")
    };
    assert_eq!(token.expose(), TOKEN);
}

/// The same tolerance for the interrupted `lock on` and `lock off` starts (d4b-c2b Task 4's
/// documented set): state that does not parse before a resumed plan is named at plan and
/// preserved by the named durable set-aside on execute — never a refusal that strands the
/// owner after a crash.
#[test]
fn an_unparsable_state_predates_a_resumed_lock_off_and_is_set_aside() {
    for (phase, name) in [
        (SecretsMode::Locking, "locking"),
        (SecretsMode::Unlocking, "unlocking"),
    ] {
        let (kit, ctx) = off_kit(Shape::V0280);
        // `secrets: {phase}` over the store's own vault: the documented interrupted start.
        {
            let mut file = read_store_file(kit.root()).unwrap().unwrap();
            file.secrets = phase;
            let held = StoreLock::exclusive(&ctx.store()).unwrap();
            write_store_file(kit.root(), &file, &held).unwrap();
        }
        let paths = StatePaths::for_active_target(&ctx.store(), "prod");
        paths.create_state_dir().unwrap();
        std::fs::write(paths.state_file(), b"{ not json").unwrap();
        let plan = plan_off(&ctx).unwrap();
        assert!(
            plan.changes.iter().any(|c| {
                c.kind == "State"
                    && c.object == "prod"
                    && c.detail
                        .as_deref()
                        .is_some_and(|d| d.contains("renamed aside"))
            }),
            "{name}: {:?}",
            plan.changes
        );
        let done = run_off(&ctx, &kit.recovery());
        assert_eq!(done.set_aside.len(), 1, "{name}: {done:?}");
        assert!(
            done.set_aside[0]
                .starts_with("the state file of target `prod` did not parse and was renamed to "),
            "{name}: {}",
            done.set_aside[0]
        );
        let aside = aside_file(paths.state_dir());
        assert_eq!(
            std::fs::read(&aside).unwrap(),
            b"{ not json",
            "{name}: lossless"
        );
        assert_eq!(kit.store_file().secrets, SecretsMode::Files, "{name}");
        let clear = credentials(&ctx.store(), "prod").unwrap();
        let crate::secrets::transfer::Credentials::Clear(token) = clear else {
            panic!("{name}: prod's token is in clear")
        };
        assert_eq!(token.expose(), TOKEN, "{name}");
    }
}

/// An ordinary `locked` store keeps its shipped refusal of state that does not parse (the
/// correction's boundary): only an interrupted start's recovery plans over it — and it now
/// walks the orphan folders too, so the same strictness holds there: a corrupt orphan state
/// refuses the plan, naming it, just as a target's does.
#[test]
fn a_locked_store_keeps_its_refusal_of_state_that_does_not_parse() {
    let (kit, ctx) = off_kit(Shape::V0280);
    let paths = StatePaths::for_active_target(&ctx.store(), "prod");
    paths.create_state_dir().unwrap();
    std::fs::write(paths.state_file(), b"{ not json").unwrap();
    match plan_off(&ctx) {
        Err(CoreError::Cli(CliError::InvalidState { path, .. })) => {
            assert_eq!(path, paths.state_file())
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(kit.store_file().secrets, SecretsMode::Locked);
    assert_eq!(std::fs::read(paths.state_file()).unwrap(), b"{ not json");
    let (_kit, ctx) = off_kit(Shape::V0280);
    let paths = StatePaths::for_active_target(&ctx.store(), "old");
    paths.create_state_dir().unwrap();
    std::fs::write(paths.state_file(), b"{ not json").unwrap();
    match plan_off(&ctx) {
        Err(CoreError::Cli(CliError::InvalidState { path, .. })) => {
            assert_eq!(path, paths.state_file())
        }
        other => panic!("{other:?}"),
    }
}

/// The `state.json.corrupt-*` file a set-aside left in `dir`.
fn aside_file(dir: std::path::PathBuf) -> std::path::PathBuf {
    std::fs::read_dir(dir)
        .unwrap()
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .find(|p| {
            p.file_name()
                .is_some_and(|n| n.to_string_lossy().starts_with("state.json.corrupt-"))
        })
        .expect("the file was renamed aside, never deleted")
}

// ——— AC 2: a restart between the critical off steps ———

/// AC 2: the run of `lock off` from an interrupted change is interrupted at every fault
/// point of its own steps, and a run again finishes from exactly where the restart left it.
/// Before the vault's deletion the still-required keys stand: the vault opens with the
/// recovery key the interrupted change showed, the retiring store key is still in it, and
/// readers refuse in between. No readable cache is lost, no valid slot destroyed, and every
/// cache reads under the shared key at the end.
#[test]
fn a_restart_at_every_off_step_resumes_into_whole_files() {
    use FaultPoint as F;
    for at in [
        F::AfterStoreFileUnlocking,
        F::AfterSharedKey,
        F::AfterFilesTarget(0),
        F::AfterFilesTarget(1),
        F::AfterFilesVerified,
        F::AfterVaultDeleted,
        F::AfterFiles,
    ] {
        let (kit, ctx) = off_kit(Shape::V0280);
        let to = kit.made.recipient();
        kit.seed(
            "old",
            json!({"server_id": 3, "server_name": "o", "kubeconfig_age": sealed(to, YAML)}),
        );
        let (new_id, shown) = stop_rekey(&kit, &[FailAt::Reseal], None);
        let plan = plan_off(&ctx).unwrap();
        let opened = Some(open_with(&ctx, &shown));
        let e = execute_off(
            &ctx.clone().with_fault(at),
            plan,
            opened,
            &NullReporter,
            &CancellationToken::new(),
        )
        .unwrap_err();
        assert!(e.to_string().contains("injected fault"), "{at:?}: {e}");
        // The restart left the store resumable: the vault holds the still-required keys
        // until it was deleted.
        if at != F::AfterFiles && at != F::AfterVaultDeleted {
            let opened = kit.open(recovery_secret(&shown)).unwrap();
            assert_eq!(
                kit.header().vault_id.to_string(),
                new_id,
                "{at:?}: the change's own vault stands"
            );
            assert!(
                opened.payload().retiring_identity().unwrap().is_some(),
                "{at:?}: the retiring key the caches still need is in the vault"
            );
            assert!(
                matches!(
                    ctx.secrets().stored_token("prod").unwrap_err(),
                    CliError::LockIncomplete {
                        phase: LockPhase::Unlocking | LockPhase::Rotating,
                        ..
                    }
                ),
                "{at:?}: readers refuse"
            );
        }
        if at == F::AfterVaultDeleted {
            // The vault is gone; the marker alone says unlocking, and readers refuse.
            assert!(
                matches!(
                    ctx.secrets().stored_token("prod").unwrap_err(),
                    CliError::LockIncomplete {
                        phase: LockPhase::Unlocking,
                        ..
                    }
                ),
                "{at:?}: readers refuse"
            );
        }
        // A run again finishes — with the secret while the vault is there, without it after.
        let done = run_off(&ctx, &shown);
        assert!(done.caches_dropped.is_empty(), "{at:?}: {done:?}");
        assert_files_whole(
            &kit,
            &ctx,
            &[
                ("prod", CachedSecret::Kubeconfig, YAML),
                ("old", CachedSecret::Kubeconfig, YAML),
            ],
        );
    }
}

/// A restart after the unlocking marker alone — before any cache moved — is the sharpest
/// resume: the store reads `unlocking`, the vault still retires the key `prod`'s cache is
/// sealed to, and the resumed run opens that cache with it instead of dropping it as
/// unreadable. The orphan folder is re-sealed on the resume too.
#[test]
fn a_resume_after_the_marker_opens_the_caches_with_the_retiring_key() {
    let (kit, ctx) = off_kit(Shape::V0280);
    let old_key = kit.store_key(recovery_secret(&kit.recovery()));
    let to = kit.made.recipient();
    kit.seed(
        "old",
        json!({"server_id": 3, "server_name": "o", "kubeconfig_age": sealed(to, YAML)}),
    );
    let (_, shown) = stop_rekey(&kit, &[FailAt::Reseal], None);
    let plan = plan_off(&ctx).unwrap();
    let opened = Some(open_with(&ctx, &shown));
    let e = execute_off(
        &ctx.clone().with_fault(FaultPoint::AfterStoreFileUnlocking),
        plan,
        opened,
        &NullReporter,
        &CancellationToken::new(),
    )
    .unwrap_err();
    assert!(e.to_string().contains("injected fault"), "{e}");
    let file = kit.store_file();
    assert_eq!(file.secrets, SecretsMode::Unlocking);
    assert_eq!(
        file.rotation, None,
        "the unlocking marker carries no key change's fields (B63)"
    );
    assert!(
        decrypt_with_identity_reason(
            cache(&kit.hetzner("prod"), CachedSecret::Kubeconfig),
            &old_key
        )
        .is_ok(),
        "the cache still reads under the retiring key: nothing was lost"
    );
    let done = run_off(&ctx, &shown);
    assert_eq!(done.caches_resealed, 2, "prod's and the orphan folder's");
    assert!(done.caches_dropped.is_empty(), "{done:?}");
    assert_files_whole(
        &kit,
        &ctx,
        &[
            ("prod", CachedSecret::Kubeconfig, YAML),
            ("old", CachedSecret::Kubeconfig, YAML),
        ],
    );
}

// ——— Windows Hello: the dropped slots' keys, by id, while store.yaml lists them ———

/// B84 a, B25, WI-1008's interface: a change that dropped a Windows Hello slot and was
/// interrupted after R4 hands this computer's key of it to the client by the slot's id
/// alone — the rotated vault replaced the record — while `store.yaml` still lists the id,
/// before the unlocking marker clears the list. No record is invented for the dropped slot:
/// the record-taking API is never called for it.
#[test]
fn the_dropped_hello_key_goes_by_id_while_store_yaml_still_lists_it() {
    let (kit, off) = off_kit(Shape::Roamed);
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
    assert!(kit.hello.calls().is_empty(), "the crash was before R4b");
    assert_eq!(kit.header().vault_id.to_string(), new_id);
    assert!(
        kit.header().slots.iter().all(|slot| slot.id != HELLO_SLOT),
        "the rotated vault no longer holds the dropped slot"
    );
    // A recorder of this computer's Hello keys, on the run's own context.
    let recorder = Arc::new(HelloRecorder::new(kit.root()));
    let ctx = off.clone().with_hello_keys(recorder.clone());
    let plan = plan_off(&ctx).unwrap();
    assert!(
        plan.changes
            .iter()
            .any(|c| c.kind == "HelloKeys" && c.action == ChangeAction::Update),
        "the plan names the hand-over: {:?}",
        plan.changes
    );
    let done = run_off(&ctx, &recovery);
    assert_eq!(
        recorder.id_calls(),
        vec![(HELLO_SLOT.to_string(), true)],
        "by id, while store.yaml still listed it"
    );
    assert_eq!(
        recorder.calls(),
        vec![] as Vec<(String, bool)>,
        "no record was invented for the dropped slot"
    );
    assert_eq!(
        done.hello_keys,
        vec![HelloKeyGone {
            slot: HELLO_SLOT.to_string(),
            label: "Windows Hello".into(),
            deleted: HelloKeyDeleted::Deleted,
        }]
    );
    assert_files_whole(&kit, &ctx, &[("prod", CachedSecret::Kubeconfig, YAML)]);
}

/// B84 a's mirror: a listed id the authenticated vault still holds is a live way in — a
/// change whose proposed keys never landed left the store's own vault, its Hello slot in it
/// — and is never deleted by id; D.4a's own hand-over takes it, with the vault on disk,
/// before the vault goes.
#[test]
fn a_still_live_hello_slot_is_never_deleted_by_id() {
    let (kit, off) = off_kit(Shape::Roamed);
    let to = kit.made.recipient();
    kit.seed(
        "prod",
        json!({"server_id": 1, "server_name": "p", "kubeconfig_age": sealed(to, YAML)}),
    );
    // A real `lock rekey` of the roamed store, opened with its recovery key, crashed after
    // R1: `store.yaml` says `rotating` with the Hello slot in its drop list, and the store's
    // own vault — the slot still live in it — is on disk.
    let recovery = kit.recovery();
    let (plan, material, _) = asked(
        &kit,
        RotateKind::Rekey,
        &FixedFacts::on(b'a'),
        &recovery,
        |_| ACCOUNT_A.into(),
    );
    let crashing = kit
        .ctx
        .clone()
        .with_fault(FaultPoint::AfterStoreFileRotating);
    let err = execute_rotate(
        &crashing,
        plan,
        material,
        &NullReporter,
        &CancellationToken::new(),
    )
    .unwrap_err();
    assert!(err.to_string().contains("injected fault"), "{err}");
    assert_eq!(
        kit.header().vault_id,
        kit.made.vault_id,
        "the store's own vault stands, its slots in it"
    );
    let recorder = Arc::new(HelloRecorder::new(kit.root()));
    let ctx = off.clone().with_hello_keys(recorder.clone());
    let done = run_off(&ctx, &kit.recovery());
    assert!(
        recorder
            .id_calls()
            .iter()
            .all(|(slot, _)| slot != &HELLO_SLOT.to_string()),
        "the live slot's id was never handed over by id: {:?}",
        recorder.id_calls()
    );
    // D.4a's hand-over took it, the vault on disk: B25's rule is the vault naming the slot,
    // not `store.yaml` — the unlocking marker cleared the list at step 1, and the by-id
    // hand-over above skipped this live id.
    assert_eq!(
        recorder.calls(),
        vec![(HELLO_SLOT.to_string(), false)],
        "D.4a's hand-over took it, the vault on disk"
    );
    assert_eq!(done.hello_keys.len(), 1, "{done:?}");
    assert_files_whole(&kit, &ctx, &[("prod", CachedSecret::Kubeconfig, YAML)]);
}

/// The never-written generation drops a cache neither of the vault's keys opens — listed
/// with why, as the plan said — never silently.
#[test]
fn a_cache_no_vault_key_opens_is_dropped_and_listed() {
    let (kit, ctx) = off_kit(Shape::V0280);
    let (_, shown) = stop_rekey(&kit, &[FailAt::Reseal], None);
    let mut prod = kit.hetzner("prod");
    prod.argocd_admin_password_age = Some(
        encrypt_for_recipient(PW, &cli_core::secrets::Identity::generate().to_public()).unwrap(),
    );
    kit.seed("prod", serde_json::to_value(&prod).unwrap());
    let plan = plan_off(&ctx).unwrap();
    assert!(plan.changes.iter().any(|c| {
        c.kind == "Cache"
            && c.object == "prod"
            && c.detail
                .as_deref()
                .is_some_and(|d| d.contains("none of the vault's age keys"))
    }));
    let done = run_off(&ctx, &shown);
    assert_eq!(
        done.caches_dropped
            .iter()
            .map(|c| (c.target.as_str(), c.secret.as_str()))
            .collect::<Vec<_>>(),
        vec![("prod", "argocd_password")],
        "{done:?}"
    );
    assert!(done.caches_left.is_empty());
    assert!(kit.hetzner("prod").argocd_admin_password_age.is_none());
    assert_files_whole(&kit, &ctx, &[("prod", CachedSecret::Kubeconfig, YAML)]);
}

/// The destination the run is planned with is this context's own (`with_home_dir`'s), inside
/// the test's own directory — never a real profile's; a store with no cache reads and
/// creates none (D.4a f Task 3), interrupted change or not.
#[test]
fn the_shared_key_lands_in_the_off_context_s_home_and_nowhere_without_a_cache() {
    let (kit, ctx) = off_kit(Shape::V0280);
    let (_, shown) = stop_rekey(&kit, &[FailAt::Reseal], None);
    let dest = ctx.age_key_path().to_path_buf();
    assert!(
        dest.starts_with(kit._dir.path()),
        "{dest:?} is inside the test's own directory"
    );
    let plan = plan_off(&ctx).unwrap();
    assert!(!plan.payload.dest_exists(), "no key is there yet");
    assert!(plan.changes.iter().any(|c| c.kind == "AgeKey"
        && c.action == ChangeAction::Create
        && c.object == dest.display().to_string()));
    let done = run_off(&ctx, &shown);
    assert!(done.age_key_created, "{done:?}");
    assert_eq!(done.age_key.as_deref(), Some(dest.to_str().unwrap()));
    assert!(dest.exists());
    // No cache, no key: a store whose change carried no caches creates none.
    let (kit, ctx) = off_kit(Shape::V0280);
    let (_, shown) = stop_rekey_without_caches(&kit);
    let plan = plan_off(&ctx).unwrap();
    assert!(!plan.payload.needs_key());
    assert!(plan.changes.iter().all(|c| c.kind != "AgeKey"));
    let done = run_off(&ctx, &shown);
    assert!(!ctx.age_key_path().exists(), "no key was created");
    assert_eq!(done.age_key, None);
    assert_eq!(kit.store_file().secrets, SecretsMode::Files);
}

/// A real `lock rekey` of a store with no caches, stopped in R3.
fn stop_rekey_without_caches(kit: &Kit) -> (String, String) {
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
    let shown = shown.expect("a new recovery key");
    fail_at(&[FailAt::Reseal]);
    let err = execute(kit, plan, material);
    assert!(stopped(&err, KeyChangeLeft::Unfinished), "{err:?}");
    assert_eq!(kit.store_file().secrets, SecretsMode::Rotating);
    (new_id, shown)
}

// ——— AC 3: orphan-only preservation ———

/// AC 3, the ordinary locked store: no cache on a configured target, one cache on an orphan
/// folder. The plan names the move and the shared key it needs; the run re-seals the cache
/// with the vault's own store key; the bytes actually decrypt under the shared age key —
/// and under no store key any more — the vault is removed, and the output names the orphan.
#[test]
fn an_orphan_only_cache_on_an_ordinary_locked_store_is_resealed_and_readable() {
    let (kit, ctx) = off_kit(Shape::V0280);
    let to = kit.made.recipient();
    kit.seed(
        "old",
        json!({"server_id": 3, "server_name": "o", "kubeconfig_age": sealed(to, YAML)}),
    );
    let store_key = kit.store_key(recovery_secret(&kit.recovery()));
    let plan = plan_off(&ctx).unwrap();
    assert!(plan.payload.needs_secret());
    assert!(
        plan.changes.iter().any(|c| {
            c.kind == "Cache"
                && c.object == "old"
                && c.detail.as_deref().is_some_and(|d| {
                    d.contains("re-sealed to the shared age key") && d.contains("no target uses")
                })
        }),
        "{:?}",
        plan.changes
    );
    assert!(plan
        .changes
        .iter()
        .any(|c| c.kind == "AgeKey" && c.action == ChangeAction::Create));
    let done = run_off(&ctx, &kit.recovery());
    assert_eq!(done.caches_resealed, 1, "{done:?}");
    assert_eq!(
        done.orphans,
        vec![super::super::reseal::orphan_line(
            &ctx.store().state_dir("old")
        )],
        "{done:?}"
    );
    assert_files_whole(&kit, &ctx, &[("old", CachedSecret::Kubeconfig, YAML)]);
    // Actually re-sealed: the bytes no longer decrypt under the store key that went with
    // the vault — only under the shared age key, which assert_files_whole proved.
    let prod_state = kit.hetzner("old");
    let armored = cache(&prod_state, CachedSecret::Kubeconfig).to_string();
    assert!(decrypt_with_identity_reason(&armored, &store_key).is_err());
}

/// AC 3, durability of an ordinary run's state write: the orphan folder's `state.json` goes
/// through the durable replace — its directory fsync fails when the test makes it fail, the
/// run stops there with the vault intact, and a run again finishes over the bytes it left.
#[cfg(unix)]
#[test]
fn an_ordinary_lock_off_s_orphan_state_write_is_durable() {
    use cli_core::fsutil;
    let (kit, ctx) = off_kit(Shape::V0280);
    let to = kit.made.recipient();
    kit.seed(
        "old",
        json!({"server_id": 3, "server_name": "o", "kubeconfig_age": sealed(to, YAML)}),
    );
    let plan = plan_off(&ctx).unwrap();
    let opened = Some(open_with(&ctx, &kit.recovery()));
    crate::lock::off::AFTER_FILES_WRITE.with(|h| {
        *h.borrow_mut() = Some(Box::new(|_| fsutil::testing::fail_next_dir_sync()));
    });
    let e = execute_off(&ctx, plan, opened, &NullReporter, &CancellationToken::new());
    crate::lock::off::AFTER_FILES_WRITE.with(|h| *h.borrow_mut() = None);
    let e = e.unwrap_err();
    assert!(
        e.to_string().contains("injected directory fsync failure"),
        "{e}"
    );
    // The run stopped at the write that refused to go through undurable: the vault stands.
    assert!(ctx.config_root().join(VAULT_FILE).exists());
    assert_eq!(kit.store_file().secrets, SecretsMode::Unlocking);
    // A run again finishes over what the durable write had already put on disk.
    let done = run_off(&ctx, &kit.recovery());
    assert_eq!(done.caches_resealed, 0, "the durable bytes stood: {done:?}");
    assert_eq!(done.orphans.len(), 1, "{done:?}");
    assert_files_whole(&kit, &ctx, &[("old", CachedSecret::Kubeconfig, YAML)]);
}

/// A real `lock rekey` of a store whose only cache is on the orphan folder `old`, crashed
/// after R4: the retiring store key is out of the vault, the orphan's cache re-sealed by R3
/// to the vault's current one. Returns the recovery key the run showed — the way in now —
/// and the store key the orphan's cache is sealed to.
fn stop_rekey_orphan_only(kit: &Kit) -> (String, cli_core::secrets::Identity) {
    let to = kit.made.recipient();
    kit.seed(
        "old",
        json!({"server_id": 3, "server_name": "o", "kubeconfig_age": sealed(to, YAML)}),
    );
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
    let shown = shown.expect("a new recovery key");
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
    let opened = kit.open(recovery_secret(&shown)).unwrap();
    assert!(
        opened.payload().retiring_identity().unwrap().is_none(),
        "R4 had run: no retiring key is left"
    );
    let key = opened.payload().age_identity().unwrap();
    (shown, key)
}

/// AC 3, the resumed orphan-only case: a `rotating` store with no retiring key left, whose
/// only cache sits on an orphan folder. `lock off` is interrupted immediately after its own
/// unlocking marker, and the resume re-seals that cache from the vault's current store key:
/// the final bytes decrypt under the shared age key, the original vault is removed, and the
/// output names the orphan.
#[test]
fn an_orphan_only_cache_survives_a_marker_crash_without_a_retiring_key() {
    let (kit, ctx) = off_kit(Shape::V0280);
    let (shown, _) = stop_rekey_orphan_only(&kit);
    let new_key = kit.store_key(recovery_secret(&shown));
    let plan = plan_off(&ctx).unwrap();
    assert!(matches!(plan.payload.start(), LockOffStart::Rotate { .. }));
    assert!(
        plan.changes.iter().any(|c| {
            c.kind == "Cache"
                && c.object == "old"
                && c.detail
                    .as_deref()
                    .is_some_and(|d| d.contains("no target uses"))
        }),
        "{:?}",
        plan.changes
    );
    let opened = Some(open_with(&ctx, &shown));
    let e = execute_off(
        &ctx.clone().with_fault(FaultPoint::AfterStoreFileUnlocking),
        plan,
        opened,
        &NullReporter,
        &CancellationToken::new(),
    )
    .unwrap_err();
    assert!(e.to_string().contains("injected fault"), "{e}");
    assert_eq!(kit.store_file().secrets, SecretsMode::Unlocking);
    assert_eq!(
        kit.store_file().rotation,
        None,
        "the unlocking marker carries no key change's fields (B63)"
    );
    // The resume: caches only on the orphan, no retiring key to help — the vault's current
    // store key opens it, the shared key takes it.
    let done = run_off(&ctx, &shown);
    assert_eq!(done.caches_resealed, 1, "{done:?}");
    assert_eq!(
        done.orphans,
        vec![super::super::reseal::orphan_line(
            &ctx.store().state_dir("old")
        )],
        "{done:?}"
    );
    assert!(
        !ctx.config_root().join(VAULT_FILE).exists(),
        "the original vault was removed"
    );
    assert_files_whole(&kit, &ctx, &[("old", CachedSecret::Kubeconfig, YAML)]);
    let prod_state = kit.hetzner("old");
    let armored = cache(&prod_state, CachedSecret::Kubeconfig).to_string();
    assert!(decrypt_with_identity_reason(&armored, &new_key).is_err());
}

/// AC 3, durability of a resumed run's state write: the same probe as the ordinary run's —
/// the resume stops at the orphan write whose directory fsync fails, and a run again
/// finishes over the bytes it had already put on disk.
#[cfg(unix)]
#[test]
fn a_resumed_orphan_state_write_is_durable() {
    use cli_core::fsutil;
    let (kit, ctx) = off_kit(Shape::V0280);
    let (shown, _) = stop_rekey_orphan_only(&kit);
    let plan = plan_off(&ctx).unwrap();
    let opened = Some(open_with(&ctx, &shown));
    let e = execute_off(
        &ctx.clone().with_fault(FaultPoint::AfterStoreFileUnlocking),
        plan,
        opened,
        &NullReporter,
        &CancellationToken::new(),
    )
    .unwrap_err();
    assert!(e.to_string().contains("injected fault"), "{e}");
    let plan = plan_off(&ctx).unwrap();
    let opened = Some(open_with(&ctx, &shown));
    crate::lock::off::AFTER_FILES_WRITE.with(|h| {
        *h.borrow_mut() = Some(Box::new(|_| fsutil::testing::fail_next_dir_sync()));
    });
    let e = execute_off(&ctx, plan, opened, &NullReporter, &CancellationToken::new());
    crate::lock::off::AFTER_FILES_WRITE.with(|h| *h.borrow_mut() = None);
    let e = e.unwrap_err();
    assert!(
        e.to_string().contains("injected directory fsync failure"),
        "{e}"
    );
    assert!(ctx.config_root().join(VAULT_FILE).exists());
    let done = run_off(&ctx, &shown);
    assert_eq!(done.caches_resealed, 0, "the durable bytes stood: {done:?}");
    assert_eq!(done.orphans.len(), 1, "{done:?}");
    assert!(
        !ctx.config_root().join(VAULT_FILE).exists(),
        "the original vault was removed"
    );
    assert_files_whole(&kit, &ctx, &[("old", CachedSecret::Kubeconfig, YAML)]);
}
