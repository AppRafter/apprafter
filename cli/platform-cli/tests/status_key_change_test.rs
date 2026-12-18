// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The three read-only surfaces say what a rotating store's lock observes (WI-1024):
//! `status`'s secrets line, `lock status`'s Secrets line and `lock slot list`'s header
//! over one typed observation of the store's write lock — `apprafter_core::lock`
//! `key_change_state`, asked once beside the read-only report, never inside it. The store
//! is a genuine interrupted key change: the dev-only fixture
//! (`apprafter_core::lock::testing`, WI-1019) drives a real `lock recovery` to its
//! documented R1 cut, leaving the durable bytes a crash there leaves — never a forged
//! header.
//!
//! Held, every surface says a key change is running right now, with retry words only —
//! never the interrupted repair advice. Free again, every surface says the earlier key
//! change did not finish, and names `apprafter lock rekey` or `apprafter lock recovery`
//! to finish it or `apprafter lock off` to return the secrets to files. And when the
//! lock cannot even be asked — the store is a folder other accounts can write — every
//! surface carries that refusal instead and never reads as either state, with no repair
//! advice for a store nobody here can vouch for.
//!
//! Isolation: the store is the kit's own (`secrets::testing::locked_store`, owner-only,
//! inside the spawn point's fence — a private config, gone with the `Spawn`); startup
//! checks are off, no network is reachable, and the store's only slot is its recovery
//! key, so no OS authentication, machine id or native credential store is ever asked.
//! The runs have no terminal, so a command that wanted to ask could not. No key material
//! and no token may appear in any stream a run produces, asserted after each, and every
//! durable byte of the store must stand across every run.

#![cfg(unix)]

mod common;

use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard, PoisonError};

use common::spawn::Spawn;

use apprafter_core::lock::testing::{stopped_key_change, KeyChangeStop};
use apprafter_core::lock::{RotateKind, RotateQuestion, UnknownFacts};
use apprafter_core::secrets::testing::{locked_store, LockedTestStore};
use apprafter_core::secrets::{read_store_file, SecretsMode, STORE_FILE};
use apprafter_core::vault::VAULT_FILE;
use apprafter_core::{Context, SecretString};
use cli_core::TargetStorePaths;

/// One derivation-heavy fixture at a time: a plain build derives release keys.
fn one_at_a_time() -> MutexGuard<'static, ()> {
    static ONE: Mutex<()> = Mutex::new(());
    ONE.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The scratch target's token, the format-valid never-real literal every lock test uses:
/// it sits in the vault behind its marker, as a real store's would.
const TOKEN: &str = "cafecafecafecafecafecafecafecafecafecafecafecafecafecafecafecafe";

/// The store the test owns, inside the spawn root's fence: private, scratch, gone with it.
fn store_root(sp: &Spawn) -> PathBuf {
    sp.store()
}

/// `prod` (TOKEN) in a locked store whose only slot is its recovery key, and the pointer
/// that makes it the active target (`status` resolves the store through it). No OS
/// backend, machine id or native credential store is ever asked: there is nothing to ask
/// one for.
fn seeded(sp: &Spawn) -> LockedTestStore {
    let made = locked_store(&store_root(sp), &[("prod", Some(TOKEN))]);
    cli_core::save_global_config(
        &TargetStorePaths::for_root(store_root(sp)),
        &cli_core::GlobalConfig {
            active_target: "prod".into(),
            version: cli_core::TARGET_STORE_VERSION,
        },
    )
    .unwrap();
    made
}

/// The run's answer callback: the store's one recovery slot opened the change, so a call
/// here means the fixture leaked a question out — a fixture bug, never a test answer.
fn no_answer(_: &RotateQuestion) -> SecretString {
    panic!("the recovery-only fixture unexpectedly asked another question")
}

/// Stops a genuine `lock recovery` at `StoreFileRotating` (R1) on the store, through the
/// dev-only fixture: `store.yaml` reads `rotating`, the vault on disk is still the
/// store's own — the durable bytes a crash at the cut leaves. Returns the recovery key
/// the run showed (B80: it was never written, so it opens nothing and must appear
/// nowhere).
fn stopped_rotating(sp: &Spawn, made: &LockedTestStore) -> SecretString {
    let ctx = Context::for_desktop(store_root(sp), "http://127.0.0.1:1")
        .with_home_dir(Some(sp.path("fixture-home")))
        .with_insecure_kdf_root(sp.root().to_path_buf());
    stopped_key_change(
        &ctx,
        RotateKind::Recovery,
        &UnknownFacts,
        made.recovery_key().clone(),
        &mut no_answer,
        KeyChangeStop::StoreFileRotating,
    )
    .shown
    .expect("a recovery change shows and confirms a new key")
}

/// One run of the binary, its exit code and both pipe streams.
fn run(sp: &Spawn, args: &[&str]) -> (Option<i32>, String, String) {
    let out = sp.cmd(args).output().unwrap();
    (
        out.status.code(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

/// The durable bytes a read-only surface must leave byte for byte: `store.yaml`, the
/// vault, the pointer and the target's marker credentials. A failing comparison names the
/// file and the sizes — never the bytes themselves.
fn durable_bytes(sp: &Spawn) -> Vec<(PathBuf, Vec<u8>)> {
    let root = store_root(sp);
    [
        root.join(STORE_FILE),
        root.join(VAULT_FILE),
        root.join("config.yaml"),
        root.join("targets").join("prod").join("credentials.yaml"),
    ]
    .into_iter()
    .map(|path| {
        let bytes = std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        (path, bytes)
    })
    .collect()
}

/// Every file of `before` stands byte for byte in `after`: a run changed nothing.
fn assert_untouched(before: &[(PathBuf, Vec<u8>)], after: &[(PathBuf, Vec<u8>)]) {
    assert_eq!(before.len(), after.len());
    for ((before_path, before_bytes), (after_path, after_bytes)) in before.iter().zip(after.iter())
    {
        assert_eq!(before_path, after_path);
        assert!(
            before_bytes == after_bytes,
            "{} changed across a run: {} -> {} bytes",
            before_path.display(),
            before_bytes.len(),
            after_bytes.len()
        );
    }
}

/// No stream ever carried key material or the token: neither recovery key's display
/// lines, nor the vault's token, in stdout or stderr.
fn no_secrets_printed(streams: &[&str], keys: &[&str], token: &str) {
    for text in streams {
        for key in keys {
            for half in key.lines() {
                assert!(!text.contains(half), "key material was printed");
            }
        }
        assert!(!text.contains(token), "the token was printed");
    }
}

/// No question was printed anywhere: these surfaces ask nothing, and with no terminal
/// they could not.
fn asked_nowhere(streams: &[&str]) {
    for text in streams {
        for marker in ["Recovery key of ", "password: ", "to confirm: ", "Repeat"] {
            assert!(!text.contains(marker), "a question was printed: {marker}");
        }
    }
}

/// The store still reads `secrets: rotating` after every run: a diagnostic mutated
/// nothing.
fn still_rotating(sp: &Spawn) {
    let file = read_store_file(&store_root(sp))
        .unwrap()
        .expect("store.yaml is there");
    assert_eq!(file.secrets, SecretsMode::Rotating);
}

/// Every run's proof, shared by the three surfaces: exit 0, nothing on stderr, no
/// question anywhere, no secret anywhere, and every durable byte standing.
fn every_run_is_read_only(
    sp: &Spawn,
    code: Option<i32>,
    out: &str,
    err: &str,
    before: &[(PathBuf, Vec<u8>)],
    shown: &SecretString,
    made: &LockedTestStore,
) {
    assert_eq!(code, Some(0), "{err}");
    let clean_err = err.replace(
        "INSECURE-FAST-KDF: this test build derives keys with weak parameters\n",
        "",
    );
    assert!(clean_err.is_empty(), "{err}");
    assert_untouched(before, &durable_bytes(sp));
    asked_nowhere(&[out, err]);
    no_secrets_printed(
        &[out, err],
        &[shown.expose(), made.recovery_key().expose()],
        TOKEN,
    );
}

/// The privacy refusal's own words, as the surfaces carry them: a store other accounts
/// can write, so the lock cannot even be asked. Asserted against the real refusal — not
/// a stand-in — so a wording change in `store_not_private` fails here, loudly.
fn refusal_why(root: &str) -> String {
    format!(
        "other accounts can write to {root}, so they could replace the target store's \
         files there: AppRafter neither uses nor writes this store's secrets until that \
         is fixed"
    )
}

/// One surface's three answers, walked over one store the test owns (WI-1024): the write
/// lock held — a key change running right now; released — the earlier change named as
/// did-not-finish, with what finishes it; refused — a store other accounts can write —
/// carrying that refusal, never either state. `line_of` pulls the surface's one line out
/// of the run's stdout; the three `said` closures name its exact words per state.
fn a_surface_says_running_interrupted_and_uncheckable(
    surface: &[&str],
    line_of: &dyn Fn(&str) -> String,
    running: &dyn Fn(&Spawn) -> String,
    interrupted: &dyn Fn(&Spawn) -> String,
    uncheckable: &dyn Fn(&Spawn) -> String,
) {
    let _one = one_at_a_time();
    let sp = Spawn::new();
    let made = seeded(&sp);
    let shown = stopped_rotating(&sp, &made);
    let store = TargetStorePaths::for_root(store_root(&sp));
    let before = durable_bytes(&sp);

    // Held: another process's key change holds the store's write lock while it runs
    // (B84 c) — this test holds the very sentinel a running change holds.
    let held = cli_core::StoreLock::exclusive(&store).unwrap();
    let (code, out, err) = run(&sp, surface);
    every_run_is_read_only(&sp, code, &out, &err, &before, &shown, &made);
    let line = line_of(&out);
    assert_eq!(line, running(&sp), "held: the surface said something else");
    assert!(
        !out.contains("did not finish") && !out.contains("lock off"),
        "a running change is never given recovery advice: {out}"
    );
    drop(held);

    // Released: no change is running, so the store's `rotating` is an earlier change
    // that did not finish — said so, with the commands that finish it.
    let (code, out, err) = run(&sp, surface);
    every_run_is_read_only(&sp, code, &out, &err, &before, &shown, &made);
    let line = line_of(&out);
    assert_eq!(
        line,
        interrupted(&sp),
        "released: the surface said something else"
    );
    assert!(
        !out.contains("running right now") && !out.contains("is in progress"),
        "the lock is free: no change is running: {out}"
    );

    // Refused: the store is a folder other accounts can write, so the lock cannot even
    // be asked. The refusal is carried, and no surface reads it as either state or
    // suggests repairing a store nobody here can vouch for.
    std::fs::set_permissions(store_root(&sp), std::fs::Permissions::from_mode(0o777)).unwrap();
    let (code, out, err) = run(&sp, surface);
    let said = line_of(&out);
    std::fs::set_permissions(store_root(&sp), std::fs::Permissions::from_mode(0o700)).unwrap();
    every_run_is_read_only(&sp, code, &out, &err, &before, &shown, &made);
    assert_eq!(
        said,
        uncheckable(&sp),
        "refused: the surface said something else"
    );
    assert!(
        !said.contains("did not finish") && !said.contains("running right now"),
        "a refused probe is never either state: {said}"
    );
    assert!(
        !said.contains("lock off") && !said.contains("lock rekey"),
        "no repair advice for an uncheckable store: {said}"
    );
    still_rotating(&sp);
}

/// `status`'s secrets line, as the run printed it. A report is never refused here
/// (WI-481), so the refused probe is always the line, never an exit.
fn status_secrets_line(out: &str) -> String {
    out.lines()
        .find(|l| l.starts_with("  secrets:"))
        .expect("the secrets line is printed")
        .to_string()
}

/// `status`'s secrets line (WI-1024), exact words per state.
#[test]
fn status_says_running_interrupted_and_uncheckable() {
    a_surface_says_running_interrupted_and_uncheckable(
        &["status"],
        &status_secrets_line,
        &|_sp| {
            "  secrets:  a key change is running right now — check again once it ends".to_string()
        },
        &|_sp| {
            "  secrets:  an earlier key change (`apprafter lock rekey` or `apprafter lock \
             recovery`) did not finish — run either again, or `apprafter lock off` to \
             return the secrets to files"
                .to_string()
        },
        &|sp| {
            format!(
                "  secrets:  cannot tell whether a key change is running ({}) — \
                 `apprafter doctor` says more",
                refusal_why(&store_root(sp).display().to_string())
            )
        },
    );
}

/// `lock status`'s Secrets line, as the run printed it.
fn lock_status_secrets_line(out: &str) -> String {
    out.lines()
        .find(|l| l.starts_with("Secrets:"))
        .expect("the Secrets line is printed")
        .to_string()
}

/// `lock status`'s Secrets line (WI-1024), exact words per state.
#[test]
fn lock_status_says_running_interrupted_and_uncheckable() {
    a_surface_says_running_interrupted_and_uncheckable(
        &["lock", "status"],
        &lock_status_secrets_line,
        &|_sp| {
            "Secrets:        rotating — a key change is running right now: check again \
             once it ends"
                .to_string()
        },
        &|_sp| {
            "Secrets:        rotating — an earlier key change (`apprafter lock rekey` or \
             `apprafter lock recovery`) did not finish: run either again, or `apprafter \
             lock off` to return the secrets to files"
                .to_string()
        },
        &|sp| {
            format!(
                "Secrets:        rotating — cannot tell whether a key change is running \
                 ({})",
                refusal_why(&store_root(sp).display().to_string())
            )
        },
    );
}

/// `lock slot list`'s header — its first line, before the slot rows.
fn slot_list_header(out: &str) -> String {
    out.lines()
        .next()
        .expect("the header is printed")
        .to_string()
}

/// `lock slot list`'s header (WI-1024), exact words per state; the slot rows follow as
/// always, under every header.
#[test]
fn lock_slot_list_says_running_interrupted_and_uncheckable() {
    a_surface_says_running_interrupted_and_uncheckable(
        &["lock", "slot", "list"],
        &slot_list_header,
        &|sp| {
            format!(
                "Slots of the target store at {} — a key change is running right now: \
                 check again once it ends:",
                store_root(sp).display()
            )
        },
        &|sp| {
            format!(
                "Slots of the target store at {} — an earlier key change (`apprafter lock \
                 rekey` or `apprafter lock recovery`) did not finish: run either again, \
                 or `apprafter lock off` to return the secrets to files:",
                store_root(sp).display()
            )
        },
        &|sp| {
            format!(
                "Slots of the target store at {} — cannot tell whether a key change is \
                 running ({}):",
                store_root(sp).display(),
                refusal_why(&store_root(sp).display().to_string())
            )
        },
    );
}
