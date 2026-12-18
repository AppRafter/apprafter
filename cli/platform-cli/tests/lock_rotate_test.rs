// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! `apprafter lock rekey` and `apprafter lock recovery` as a person meets them (D.4b-e2;
//! WI-1023's PTY stage): the two fresh verbs and the finish of an interrupted change, at a
//! pseudo-terminal of their own (`common::terminal`, Unix) over a synthetic store in an
//! isolated sandbox — one `common::spawn::Spawn` per case, its own HOME and store,
//! `APPRAFTER_SANDBOX` set, no cluster, no provider, no holder: no case opens an unlock
//! window, so nothing here reuses a real holder. Openability is proven against the vault
//! file on disk, and every conversation's typed secrets are read with echo off, so no
//! secret reaches the terminal's echoed text, stdout or a store file. No account-password
//! slot plays a part, so the scripted stand-in is not needed and nothing here reaches PAM,
//! Windows Hello, this computer's machine id or any host inspection. Plain and feature
//! builds both run these cases: every derivation in the test process uses
//! [`KdfPolicy::active()`], the same feature-derived policy the spawned binary derives
//! with, and the derivation-heavy cases run one at a time.
//!
//! Per-case evidence:
//!
//! * `rekey_keeps_the_typed_way_in_and_re_seals_the_cache` — the rekey plan at the
//!   terminal, a fresh opener (the old lock password), the new lock password twice, the old
//!   recovery key typed to keep it; exit 0; stdout names replaced and kept slots, the
//!   re-sealed cache, what the change leaves, the keep-until line, the change's `Done` cue
//!   (no shown-key cue — nothing was shown) and the other terminals' windows with the way
//!   back in; the store is locked;
//!   the new lock password opens the vault on disk, the old one does not, the retained old
//!   recovery key still does; the cache written before the change decrypts with the new
//!   store key exactly.
//! * `recovery_replaces_the_key_and_shows_it_only_at_the_terminal` — the recovery plan, the
//!   fresh opener keeping the lock password, the new key shown once and typed back; exit
//!   0; the new key's groups appear at the terminal (it is shown there) but in no stdout
//!   byte and no store file; the shown key's `Done` cue is on stdout (never the
//!   pre-confirmation promise), with the other terminals' windows and the way back in; the
//!   new key opens the vault on disk, the old one no longer
//!   does, the lock password still does.
//! * `three_wrong_answers_at_the_opener_change_nothing` — exactly three typed answers,
//!   none of them the store's; exit 1; the wrong line told exactly three times; no later
//!   question asked; `store.yaml`, the vault and the target's marker byte for byte what
//!   they were.
//! * `a_cancel_after_the_new_key_is_shown_writes_nothing_and_the_shown_key_opens_nothing`
//!   — the new key shown, then Ctrl-C before it is typed back: exit 1 as cancelled, the
//!   owned stderr file and the stdout pipe carry no key byte, the key's groups appear at
//!   the controlling terminal exactly once (its display; an echo would be two), no
//!   `Done` cue reaches stdout, the
//!   durable store bytes are what they were, and the shown key opens nothing (B80).
//! * `a_held_store_refuses_rekey_and_recovery_before_any_question_or_write` — the store's
//!   write lock held by another writer (the test's own sentinel, no host probes): each
//!   verb refuses as `key_change_running` with no plan, no question and no write;
//!   released, the refusal is the terminal's instead.
//! * [`interrupted`] — WI-1019's stopped-store pair: finish versus put-back, with the key
//!   the interrupted run shown opening exactly what was actually written (B80). The
//!   fixture has landed (`apprafter_core::lock::testing`): the test owns and seeds the
//!   store, reads its id and recovery key, and the fixture drives the real `lock recovery`
//!   to its cut — named as its own [`KeyChangeStop`], never a raw `FaultPoint` — returning
//!   only the key it shown.
//! * [`race`] — WI-1025's overtaken finish: while terminal A waits at its opener prompt,
//!   terminal B (another PTY of the same Spawn) finishes or puts the change back and wins
//!   the durable bytes; A answers for the generation B left and succeeds as a no-op whose
//!   words name the other run's outcome (B39), every post-B byte untouched.
#![cfg(unix)]

#[cfg(feature = "test-os-slots")]
#[path = "lock_rotate_test/account.rs"]
mod account;
mod common;
#[path = "lock_rotate_test/interrupted.rs"]
mod interrupted;
#[path = "lock_rotate_test/race.rs"]
mod race;

use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use apprafter_core::lock::open_at;
use apprafter_core::secrets::read_store_file;
use apprafter_core::vault::{KdfPolicy, SlotInput};
use apprafter_core::SecretString;
use common::spawn::Spawn;
use common::terminal::{converse, converse_with, line, shown_recovery_key, Step};
use common::transcript::check_transcript;

const TOKEN: &str = "eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee";
const PASSWORD: &str = "correct horse battery staple";
const NEW_PASSWORD: &str = "a new lock password, long enough";
const CACHE_YAML: &str = "apiVersion: v1\nkind: Config\nclusters: [rotate-test]\n";
const NEW_PROMPT: &str = "New lock password for ";
const REPEAT: &str = "Repeat the lock password: ";
const CONFIRM: &str = "Type the recovery key to confirm you saved it";
/// The opener question's stable head (D.4b B27's words over a lock-password store's kinds).
const OPENER: &str = "Lock password or recovery key of ";
/// What a wrong opener is told at a lock-password store (C29's kinds).
const WRONG: &str = "That is neither the lock password nor the recovery key of this store.";

/// One derivation-heavy case at a time: a plain build derives release keys.
fn one_at_a_time() -> MutexGuard<'static, ()> {
    static ONE: Mutex<()> = Mutex::new(());
    ONE.lock().unwrap_or_else(PoisonError::into_inner)
}

/// `prod` (TOKEN), the CLI default, in a store in files.
fn seeded(sp: &Spawn) {
    let store = cli_core::TargetStorePaths::for_root(sp.store());
    cli_core::save_target(
        &store,
        &cli_core::Target {
            name: "prod".into(),
            config: cli_core::TargetConfig {
                provider: "hetzner-cloud".into(),
                region: Some("nbg1".into()),
                ..Default::default()
            },
            credentials: cli_core::TargetCredentials {
                hetzner_token: Some(TOKEN.into()),
            },
        },
    )
    .unwrap();
    cli_core::save_global_config(
        &store,
        &cli_core::GlobalConfig {
            active_target: "prod".into(),
            version: cli_core::TARGET_STORE_VERSION,
        },
    )
    .unwrap();
}

/// The typed form of the recovery key shown: its two lines, a space between.
fn type_key(terminal: &str) -> Vec<u8> {
    format!("{}\r", shown_recovery_key(terminal)).into_bytes()
}

/// `lock on --lock-password` with PASSWORD, the recovery key typed back; returns the key
/// shown, for the cases that keep or retire it.
fn lock_on(sp: &Spawn) -> String {
    let end = converse(
        sp,
        &["lock", "on", "--lock-password"],
        &[
            Step::Expect(NEW_PROMPT),
            line(PASSWORD),
            Step::Expect(REPEAT),
            line(PASSWORD),
            Step::Expect(CONFIRM),
            Step::TypeFrom(type_key),
        ],
    );
    assert!(end.status.success(), "lock on exited {}", end.status);
    assert!(end.restored);
    shown_recovery_key(&end.terminal)
}

/// The store id `store.yaml` names.
fn store_id(root: &Path) -> apprafter_core::secrets::StoreId {
    read_store_file(root)
        .expect("store.yaml reads")
        .expect("the store is locked")
        .id
        .expect("a locked store's id")
}

/// Whether `secret` opens the vault on disk — the persisted openability proof, in this
/// process, with the same feature-derived policy the binary derives with.
fn opens_with(root: &Path, secret: &str) -> bool {
    open_at(
        root,
        &store_id(root),
        SlotInput::from_input(SecretString::new(secret), None),
        KdfPolicy::active(),
    )
    .is_ok()
}

/// `prod`'s kubeconfig cached in the state on disk, opened with the store key of the vault
/// `password` opens — the persisted proof that a change re-sealed the cache.
fn cached_kubeconfig(sp: &Spawn, password: &str) -> Option<String> {
    let root = sp.store();
    let opened = open_at(
        &root,
        &store_id(&root),
        SlotInput::from_input(SecretString::new(password), None),
        KdfPolicy::active(),
    )
    .expect("the vault on disk opens");
    let ctx = apprafter_core::Context::for_desktop(root.clone(), "http://127.0.0.1:1")
        .with_vault_access(Arc::new(apprafter_core::secrets::FixedVaultAccess::new(
            opened.key.clone(),
            opened.vault_id,
        )));
    let store = cli_core::TargetStorePaths::for_root(root);
    let paths = cli_state::StatePaths::for_active_target(&store, "prod");
    let state = cli_state::State::load_or_default(&paths).ok()?;
    ctx.secrets()
        .cached_kubeconfig(&state.hetzner_cloud?, "prod")
        .ok()?
        .map(|yaml| yaml.as_str().to_string())
}

/// `prod`'s kubeconfig cached under the store key the vault `password` opens, as a
/// change's re-seal will find it.
fn seal_cache(sp: &Spawn, password: &str) {
    let root = sp.store();
    let opened = open_at(
        &root,
        &store_id(&root),
        SlotInput::from_input(SecretString::new(password), None),
        KdfPolicy::active(),
    )
    .expect("the vault on disk opens");
    let ctx = apprafter_core::Context::for_desktop(root.clone(), "http://127.0.0.1:1")
        .with_vault_access(Arc::new(apprafter_core::secrets::FixedVaultAccess::new(
            opened.key.clone(),
            opened.vault_id,
        )));
    let store = cli_core::TargetStorePaths::for_root(root);
    let paths = cli_state::StatePaths::for_active_target(&store, "prod");
    // Match a provisioned target: the real cache writer refuses to invent provider state.
    std::fs::create_dir_all(paths.state_dir()).unwrap();
    std::fs::write(
        paths.state_file(),
        r#"{"hetzner_cloud":{"server_id":7,"server_name":"test-node"}}"#,
    )
    .unwrap();
    let new = ctx
        .secrets()
        .new_cache("prod", cli_core::secrets::CachedSecret::Kubeconfig, true)
        .expect("a cache key");
    let held = cli_core::StoreLock::exclusive(&store).expect("the store's write lock");
    ctx.secrets()
        .write_cache(&held, &paths, new, CACHE_YAML, false)
        .expect("the cache written");
}

/// The bytes a refusal must leave alone: `store.yaml`, the vault, the target's marker.
fn frozen(sp: &Spawn) -> Vec<(String, Option<Vec<u8>>)> {
    let root = sp.store();
    [
        root.join("store.yaml"),
        root.join("vault"),
        root.join("targets").join("prod").join("credentials.yaml"),
    ]
    .into_iter()
    .map(|p| (p.display().to_string(), std::fs::read(&p).ok()))
    .collect()
}

/// Whether no file under `root` carries `needle` — a shown key's groups reach no store
/// file (a secret lives at the terminal alone).
fn no_file_carries(root: &Path, needle: &str) -> bool {
    let mut clean = true;
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).expect("the store reads") {
            let path = entry.expect("a store entry").path();
            if path.is_dir() {
                stack.push(path);
            } else if let Ok(body) = std::fs::read(&path) {
                let needle = needle.as_bytes();
                clean &= !body.windows(needle.len()).any(|w| w == needle);
            }
        }
    }
    clean
}

/// Whether the store reads `secrets: locked`.
fn is_locked(sp: &Spawn) -> bool {
    std::fs::read_to_string(sp.store().join("store.yaml"))
        .expect("store.yaml reads")
        .contains("secrets: locked")
}

/// One run without a terminal: its exit and its two pipes.
fn run(sp: &Spawn, args: &[&str]) -> (Option<i32>, String, String) {
    let out = sp.cmd(args).output().unwrap();
    (
        out.status.code(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

/// `lock rekey` keeps a typed way in (B68) and re-seals the caches: the whole dialogue,
/// then the persisted truth — the new password opens, the old does not, the retained old
/// recovery key does, and the cache decrypts with the new store key exactly.
#[test]
fn rekey_keeps_the_typed_way_in_and_re_seals_the_cache() {
    let _one = one_at_a_time();
    let sp = Spawn::new();
    seeded(&sp);
    let old_key = lock_on(&sp);
    seal_cache(&sp, PASSWORD);
    let end = converse(
        &sp,
        &["lock", "rekey"],
        &[
            Step::Expect("Replace the keys of the target store at "),
            Step::Expect("Copies of the vault made before this"),
            Step::Expect(OPENER),
            line(PASSWORD),
            Step::Expect(NEW_PROMPT),
            line(NEW_PASSWORD),
            Step::Expect(REPEAT),
            line(NEW_PASSWORD),
            Step::Expect("The recovery key of "),
            // The old key typed whole keeps it (B68); read_secret echoes nothing.
            line(&old_key),
        ],
    );
    assert!(end.status.success(), "lock rekey exited {}", end.status);
    assert!(end.restored);
    assert!(
        !end.terminal.contains(&old_key),
        "typed recovery key was echoed"
    );
    assert!(end.stdout.contains("Rekeyed:"));
    assert!(
        end.stdout.contains(") replaced") && end.stdout.contains(") kept"),
        "slot outcomes were not shown"
    );
    assert!(
        end.stdout.contains("1 cached secret(s) re-encrypted"),
        "the re-encrypted cache was not reported"
    );
    assert!(
        !end.stdout.contains("Keep the previous recovery key"),
        "the retained recovery key was incorrectly described as replaced"
    );
    // B80's promise kept on the pipe, and only about what this run did: it kept the old
    // recovery key, so the cue names the change — never "the recovery key shown above" —
    // and a real generation change describes the other terminals' windows and the way
    // back in.
    assert!(
        end.stdout
            .lines()
            .any(|line| line == "Done: the store key has been replaced."),
        "the post-commit cue was not said"
    );
    assert!(
        !end.stdout
            .contains("the new recovery key now opens this store"),
        "a run that kept the old recovery key cued about a shown key"
    );
    assert!(
        end.stdout
            .contains("In other terminals, this store's unlock windows normally close")
            && end
                .stdout
                .contains("run `apprafter unlock` in that terminal"),
        "the other terminals' windows and the way back in were not described"
    );
    assert!(is_locked(&sp));
    assert!(
        opens_with(&sp.store(), NEW_PASSWORD),
        "the new password opens"
    );
    assert!(
        !opens_with(&sp.store(), PASSWORD),
        "the old password is out"
    );
    assert!(opens_with(&sp.store(), &old_key), "the retained key opens");
    assert_eq!(
        cached_kubeconfig(&sp, NEW_PASSWORD).as_deref(),
        Some(CACHE_YAML)
    );
    // The whole dialogue, byte for byte (E2 Task 9's canonical PTY golden).
    check_transcript("lock/rekey_lock_password_store", &sp, &end);
}

/// `lock recovery` replaces the key and shows it only at the terminal: the new key's
/// groups reach no stdout byte and no store file; the new key opens, the old one does not,
/// the lock password (kept by the typed opener) still does.
#[test]
fn recovery_replaces_the_key_and_shows_it_only_at_the_terminal() {
    let _one = one_at_a_time();
    let sp = Spawn::new();
    seeded(&sp);
    let old_key = lock_on(&sp);
    let old_groups = old_key.split_once(' ').expect("typed key groups").1;
    let stderr = sp.path("recovery.stderr");
    let end = converse_with(
        &sp,
        &["lock", "recovery"],
        &[
            Step::Expect("Make a new recovery key for the target store at "),
            Step::Expect(OPENER),
            line(PASSWORD),
            Step::Expect("This recovery key opens the store only when AppRafter says Done"),
            Step::Expect(CONFIRM),
            Step::TypeFrom(type_key),
        ],
        |cmd| {
            cmd.stderr(std::fs::File::create(&stderr).unwrap());
        },
    );
    assert!(end.status.success(), "lock recovery exited {}", end.status);
    assert!(end.restored);
    let new_key = shown_recovery_key(&end.terminal);
    let new_groups = new_key.split_once(' ').expect("typed key groups").1;
    assert!(new_groups != old_groups, "the key was not replaced");
    assert_eq!(
        end.terminal.matches(new_groups).count(),
        1,
        "the shown key's groups appeared at the controlling terminal more than once — an echo"
    );
    let err = std::fs::read_to_string(stderr).unwrap();
    assert!(
        !err.contains(old_groups) && !err.contains(new_groups),
        "key groups were printed on stderr"
    );
    assert!(
        !end.stdout.contains("APPRAFTER-RECOVERY-KEY-1"),
        "key header was printed on stdout"
    );
    assert!(
        !end.stdout.contains(new_groups),
        "key groups were printed on stdout"
    );
    assert!(
        no_file_carries(&sp.store(), new_groups),
        "the shown key reached a store file"
    );
    assert!(end.stdout.contains("Recovered:"));
    assert!(end.stdout.contains("Keep the previous recovery key"));
    // B80's promise kept on the pipe: the exact post-success cue about the key this run
    // showed — the pre-confirmation notice itself stays at the terminal, never on stdout —
    // with the other terminals' windows and the way back in.
    assert!(
        end.stdout
            .lines()
            .any(|line| line == "Done: the new recovery key now opens this store."),
        "the shown key's post-commit cue was not said"
    );
    assert!(
        !end.stdout.contains("only when AppRafter says Done"),
        "the pre-confirmation promise reached the stdout pipe"
    );
    assert!(
        end.stdout
            .contains("In other terminals, this store's unlock windows normally close")
            && end
                .stdout
                .contains("run `apprafter unlock` in that terminal"),
        "the other terminals' windows and the way back in were not described"
    );
    assert!(opens_with(&sp.store(), &new_key), "the new key opens");
    assert!(!opens_with(&sp.store(), &old_key), "the old key is retired");
    assert!(
        opens_with(&sp.store(), PASSWORD),
        "the lock password is kept"
    );
    // The whole dialogue, byte for byte (E2 Task 9's canonical PTY golden).
    check_transcript("lock/recovery_lock_password_store", &sp, &end);
}

/// Exactly three wrong answers at the opener: refused, the wrong line three times, no
/// later question — and `store.yaml`, the vault and the marker byte for byte what they
/// were.
#[test]
fn three_wrong_answers_at_the_opener_change_nothing() {
    let _one = one_at_a_time();
    let sp = Spawn::new();
    seeded(&sp);
    assert!(lock_on(&sp).starts_with("APPRAFTER-RECOVERY-KEY-1"));
    let before = frozen(&sp);
    let end = converse(
        &sp,
        &["lock", "rekey"],
        &[
            Step::Expect(OPENER),
            line("not it, 1"),
            Step::Expect(WRONG),
            line("not it, 2"),
            Step::Expect(WRONG),
            line("not it, 3"),
            Step::Expect(WRONG),
        ],
    );
    assert_eq!(end.status.code(), Some(1));
    assert!(end.restored);
    assert_eq!(
        end.terminal.matches(WRONG).count(),
        3,
        "expected exactly three wrong-answer messages"
    );
    assert!(
        !end.terminal.contains(NEW_PROMPT),
        "a later question was asked"
    );
    assert!(
        frozen(&sp) == before,
        "the refused operation changed store bytes"
    );
}

/// A cancel at the new key's confirmation — after it was shown, before it was typed back —
/// writes nothing, and the shown key opens nothing (B80: it was never written). stderr
/// runs to an owned file: the key's groups appear at the controlling terminal exactly once
/// (its display; an echo would make it two), and no secret byte reaches the file or the
/// stdout pipe. No failure message here carries raw output — every claim is a count or a
/// yes/no.
#[test]
fn a_cancel_after_the_new_key_is_shown_writes_nothing_and_the_shown_key_opens_nothing() {
    let _one = one_at_a_time();
    let sp = Spawn::new();
    seeded(&sp);
    let old_key = lock_on(&sp);
    let before = frozen(&sp);
    let stderr_file = sp.path("rekey-cancel.stderr");
    let end = converse_with(
        &sp,
        &["lock", "rekey"],
        &[
            Step::Expect(OPENER),
            line(PASSWORD),
            Step::Expect(NEW_PROMPT),
            line(NEW_PASSWORD),
            Step::Expect(REPEAT),
            line(NEW_PASSWORD),
            Step::Expect("The recovery key of "),
            // Enter at a kept recovery key makes a new one: shown next (B80).
            line(""),
            Step::Expect("This recovery key opens the store only when AppRafter says Done"),
            Step::Expect(CONFIRM),
            Step::Type(vec![0x03]),
        ],
        |cmd| {
            cmd.stderr(std::process::Stdio::from(
                std::fs::File::create(&stderr_file).expect("the owned stderr file"),
            ));
        },
    );
    assert_eq!(
        end.status.code(),
        Some(1),
        "the cancel did not stop the run at exit 1"
    );
    assert!(end.restored, "the terminal was not put back");
    // B80: the promise falls due nowhere on a cancel — the post-commit cue is a result
    // line, and stdout here carries none.
    assert!(
        !end.stdout.contains("Done"),
        "a cancelled run said a post-commit cue on stdout"
    );
    let shown = shown_recovery_key(&end.terminal);
    let groups = shown.split_once(' ').expect("the shown key's groups").1;
    assert_eq!(
        end.terminal.matches(groups).count(),
        1,
        "the shown key's groups appeared at the controlling terminal more than once — an echo"
    );
    assert!(
        !end.stdout.contains(groups),
        "the shown key leaked to the stdout pipe"
    );
    let stderr = std::fs::read(&stderr_file).expect("the owned stderr file reads");
    assert!(
        !stderr
            .windows(groups.len())
            .any(|window| window == groups.as_bytes()),
        "the shown key's groups leaked to the redirected stderr file"
    );
    assert!(
        !String::from_utf8_lossy(&stderr).contains("APPRAFTER-RECOVERY-KEY-1"),
        "the shown key's prefix leaked to the redirected stderr file"
    );
    assert!(
        String::from_utf8_lossy(&stderr).contains("apprafter::op::cancelled"),
        "the cancel was not reported as cancelled"
    );
    assert!(
        opens_with(&sp.store(), &old_key),
        "the store no longer opens as before"
    );
    assert!(
        !opens_with(&sp.store(), &shown),
        "a key shown by a cancelled run opens nothing (B80)"
    );
    assert!(frozen(&sp) == before, "the durable bytes changed");
}

/// A key change another writer holds: the store's write-lock sentinel — held by this test,
/// no host or OS probe — refuses each verb as `key_change_running` with no plan, no
/// question and no write. Released, the refusal is the terminal's instead: the held lock,
/// never the store, was the reason.
#[test]
fn a_held_store_refuses_rekey_and_recovery_before_any_question_or_write() {
    let sp = Spawn::new();
    interrupted::stopped(
        &sp,
        apprafter_core::lock::testing::KeyChangeStop::StoreFileRotating,
    );
    let before = frozen(&sp);
    let store = cli_core::TargetStorePaths::for_root(sp.store());
    let held = cli_core::StoreLock::exclusive(&store).expect("the test holds the write lock");
    for verb in ["rekey", "recovery"] {
        let (code, stdout, stderr) = run(&sp, &["lock", verb]);
        assert_eq!(code, Some(1), "`lock {verb}` exited otherwise");
        assert!(
            stdout.is_empty(),
            "`lock {verb}` printed a plan or a question"
        );
        assert!(
            stderr.contains("apprafter::secrets::key_change_running"),
            "`lock {verb}` was not refused as a change running right now"
        );
        assert!(frozen(&sp) == before, "`lock {verb}` changed the store");
    }
    drop(held);
    let (code, stdout, stderr) = run(&sp, &["lock", "rekey"]);
    assert_eq!(code, Some(1));
    assert!(
        !stderr.contains("apprafter::secrets::key_change_running") && stderr.contains("terminal"),
        "with the sentinel gone the refusal is the terminal's, not the held lock's"
    );
    assert!(
        stdout.is_empty(),
        "the terminal refusal printed to the pipe"
    );
}
