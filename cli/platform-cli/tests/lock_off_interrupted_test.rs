// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! `apprafter lock off` and `apprafter unlock` against a genuinely interrupted key change
//! (WI-1020; D.4b-e2 Task 6). A store the test owns is stopped by the dev-only fixture
//! (`apprafter_core::lock::testing`, WI-1019) at a documented cut of a real `lock
//! recovery` — the durable bytes a crash there leaves, never a synthetic header — and the
//! shipping binary then meets it: the plan names the interrupted change before anything is
//! asked, the generation whose key does not open the vault on disk is refused (with the
//! generic wrong line and WI-1021's previous-secret hint, before the question is asked
//! again), the other generation's key opens, and the store is returned to files with
//! `prod`'s cached kubeconfig decrypted under the shared age key the run created — bytes,
//! not terminal text. A key change another process still runs is refused, before any
//! question is printed anywhere, as running — `unlock` too, through the core's own reader
//! — and every durable byte is left untouched, with nothing left running.
//!
//! Isolation: the store is the kit's own (`secrets::testing::locked_store`, owner-only,
//! inside the spawn point's fence — a private config, gone with the `Spawn`); the age key
//! the caches are re-sealed under is the private test home's shared age key;
//! no network is reachable (the spawn point points provider calls at a closed port, and
//! `lock off`/`unlock` make none); the store's slots are a recovery key alone, so no OS
//! authentication, machine id or native credential store is ever asked; no holder or window
//! is started (the refusals precede any window, and the conversations end their own
//! sessions — a holder one of them left behind fails the test when the `Spawn` drops). The
//! conversations run at a pseudo-terminal of their own (`common::terminal`, Unix). No key
//! material and no token may appear in any stream a run produces, asserted after each.

mod common;

use std::path::PathBuf;

use common::spawn::Spawn;

use apprafter_core::lock::testing::{stopped_key_change, KeyChangeStop};
use apprafter_core::lock::{RotateKind, RotateQuestion, UnknownFacts};
use apprafter_core::secrets::testing::{locked_store, LockedTestStore};
use apprafter_core::secrets::{read_store_file, SecretsMode};
use apprafter_core::{Context, SecretString};
use cli_core::TargetStorePaths;
#[cfg(unix)]
use common::terminal::{converse, line, Ended, Step};
#[cfg(unix)]
use common::transcript::check_transcript;

/// The scratch target's token, the format-valid never-real literal: it sits in the vault
/// behind its marker, as a real store's would, and comes back in clear when `lock off`
/// returns the store to files.
const TOKEN: &str = "efefefefefefefefefefefefefefefefefefefefefefefefefefefefefefefef";

/// The kubeconfig planted as `prod`'s cached secret, sealed to the vault's own store key:
/// what `lock off` must re-seal under the shared key, and what decrypting it back proves.
const YAML: &str = "apiVersion: v1\nkind: Config\nclusters: []\n";

/// Bytes no `state.json` parses from, planted in a folder no target uses: the recovery
/// names the set-aside that preserves them, and the bytes must still be there after.
#[cfg(unix)]
const CORRUPT: &str = "{ not json";

/// The store the test owns, inside the spawn root's fence: private, scratch, gone with it.
fn store_root(sp: &Spawn) -> PathBuf {
    sp.store()
}

/// `prod`'s cached `state.json`, under the store root.
fn prod_state(sp: &Spawn) -> PathBuf {
    cli_state::StatePaths::for_active_target(&TargetStorePaths::for_root(store_root(sp)), "prod")
        .state_file()
}

/// A folder of no target's, its `state.json` not parsing — what an interrupted earlier
/// tool left beside a key change (B79/B85's case).
#[cfg(unix)]
fn orphan_state(sp: &Spawn) -> PathBuf {
    cli_state::StatePaths::for_active_target(
        &TargetStorePaths::for_root(store_root(sp)),
        "left-over",
    )
    .state_file()
}

/// `prod` (TOKEN) in the vault behind its marker, and `prod`'s kubeconfig cache sealed to
/// the vault's own store key: exactly what a person's `lock off` finds before a key change
/// stops. The cache is the one that must still decrypt, under either key of the change.
fn seeded(sp: &Spawn) -> LockedTestStore {
    let root = store_root(sp);
    let made = locked_store(&root, &[("prod", Some(TOKEN))]);
    let sealed = cli_core::secrets::encrypt_for_recipient(YAML, made.recipient()).unwrap();
    std::fs::create_dir_all(prod_state(sp).parent().unwrap()).unwrap();
    std::fs::write(
        prod_state(sp),
        serde_json::json!({
            "hetzner_cloud": {"server_id": 7, "server_name": "n", "kubeconfig_age": sealed},
        })
        .to_string(),
    )
    .unwrap();
    made
}

/// The run's answer callback: the store's one recovery slot opened the change, so a call
/// here means the fixture leaked a question out — a fixture bug, never a test answer.
fn no_answer(_: &RotateQuestion) -> SecretString {
    panic!("the recovery-only fixture unexpectedly asked another question")
}

/// Stops a genuine `lock recovery` at `cut` on the store, through the dev-only fixture
/// (WI-1019), and returns the recovery key the run showed — the one user secret the
/// store's old slot does not know. The durable bytes afterwards are the cut's own:
/// `store.yaml` reads `rotating`, and the vault on disk is the cut's.
fn stopped(sp: &Spawn, made: &LockedTestStore, cut: KeyChangeStop) -> SecretString {
    let ctx = Context::for_desktop(store_root(sp), "http://127.0.0.1:1")
        .with_home_dir(Some(sp.path("fixture-home")))
        .with_insecure_kdf_root(sp.root().to_path_buf());
    let stopped = stopped_key_change(
        &ctx,
        RotateKind::Recovery,
        &UnknownFacts,
        made.recovery_key().clone(),
        &mut no_answer,
        cut,
    );
    stopped.shown.expect("lock recovery shows a recovery key")
}

/// `store.yaml` as the CLI left it.
fn store_file(sp: &Spawn) -> apprafter_core::secrets::StoreFile {
    read_store_file(&store_root(sp))
        .unwrap()
        .expect("store.yaml is there")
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

/// miette's wrapping undone: its gutter dropped, each run of whitespace one space.
fn squeeze(text: &str) -> String {
    text.replace('│', " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// The durable bytes a refusal must leave byte for byte: `store.yaml`, the vault, the
/// target's marker credentials and its cached state. A failing comparison names the file
/// and the sizes — never the bytes themselves.
fn durable_bytes(sp: &Spawn) -> Vec<(PathBuf, Vec<u8>)> {
    let root = store_root(sp);
    [
        root.join(apprafter_core::secrets::STORE_FILE),
        root.join(apprafter_core::vault::VAULT_FILE),
        root.join("targets").join("prod").join("credentials.yaml"),
        prod_state(sp),
    ]
    .into_iter()
    .map(|path| {
        let bytes = std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        (path, bytes)
    })
    .collect()
}

/// Every file of `before` stands byte for byte in `after`: a refusal wrote nothing.
fn assert_untouched(before: &[(PathBuf, Vec<u8>)], after: &[(PathBuf, Vec<u8>)]) {
    assert_eq!(before.len(), after.len());
    for ((before_path, before_bytes), (after_path, after_bytes)) in before.iter().zip(after.iter())
    {
        assert_eq!(before_path, after_path);
        assert!(
            before_bytes == after_bytes,
            "{} changed across a refused run: {} -> {} bytes",
            before_path.display(),
            before_bytes.len(),
            after_bytes.len()
        );
    }
}

/// No lock question was printed anywhere in `streams`: no ask, no told wrong-answer line.
fn asked_nowhere(streams: &[&str]) {
    for text in streams {
        for marker in [
            "Recovery key of ",
            "to confirm: ",
            "That is not the recovery key",
        ] {
            assert!(!text.contains(marker), "a question was printed: {marker}");
        }
    }
}

/// No stream ever carried key material or the token: neither recovery key's display lines,
/// nor the vault's token, in stdout, stderr, or anything the terminal echoed back.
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

/// Nothing was ever asked for and nothing was left running: no holder lock in either run
/// directory, and the store's write lock free once every test guard was dropped.
fn no_live_resources(sp: &Spawn, store: &TargetStorePaths) {
    for dir in [sp.path("run").join("apprafter"), store_root(sp).join("run")] {
        if let Ok(entries) = std::fs::read_dir(&dir) {
            let names: Vec<String> = entries
                .flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect();
            assert!(
                names.is_empty(),
                "live resources in {}: {names:?}",
                dir.display()
            );
        }
    }
    assert!(
        matches!(
            cli_core::StoreLock::holder_now(store),
            Ok(cli_core::target::LockHolder::Free)
        ),
        "the store's write lock is held after every guard was dropped"
    );
}

/// The `lock off` conversation over an interrupted change: the plan names the interrupted
/// change and its cache before anything is asked; the rejected generation's key is refused
/// with the generic wrong line and WI-1021's previous-secret hint — both before the
/// question is asked again; the other generation's key opens.
#[cfg(unix)]
fn off_converse(sp: &Spawn, wrong: &str, right: &str) -> Ended {
    converse(
        sp,
        &["lock", "off"],
        &[
            Step::Expect("An earlier key change did not finish:"),
            Step::Expect("The secrets will be on disk in clear again"),
            Step::Expect("Recovery key of "),
            line(wrong),
            Step::Expect("That is not the recovery key of this store."),
            // WI-1021's line after a failed opening in this mode only: which secret to
            // retry — the previous one — not a bare wrong-key line.
            Step::Expect("An earlier secret of this store may still open its vault:"),
            Step::Expect("Recovery key of "),
            line(right),
        ],
    )
}

/// What a completed `lock off` over the interrupted change left: `store.yaml` says files
/// with the rotation gone, the vault gone, the token in clear in its credentials file, and
/// the shared age key the run created decrypting `prod`'s cached kubeconfig to the planted
/// bytes — the re-seal proven, not claimed.
#[cfg(unix)]
fn returned_to_files(sp: &Spawn, age_key: &std::path::Path) {
    let file = store_file(sp);
    assert_eq!(file.secrets, SecretsMode::Files, "{file:?}");
    assert!(file.rotation.is_none(), "{file:?}");
    let root = store_root(sp);
    assert!(
        !root.join(apprafter_core::vault::VAULT_FILE).exists(),
        "the vault is still on disk"
    );
    let creds = std::fs::read_to_string(root.join("targets").join("prod").join("credentials.yaml"))
        .unwrap();
    assert!(
        creds.contains(TOKEN),
        "the token did not come back in clear in its credentials file"
    );
    let key = cli_core::secrets::load_identity(age_key)
        .unwrap()
        .expect("the shared age key the run created");
    let state: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(prod_state(sp)).unwrap()).unwrap();
    let armored = state["hetzner_cloud"]["kubeconfig_age"].as_str().unwrap();
    assert_eq!(
        cli_core::secrets::decrypt_with_identity(armored, &key).unwrap(),
        YAML
    );
}

/// The genuine crash before the change's new vault landed (R1): `store.yaml` reads
/// `rotating`, the vault on disk is still the store's own, and the key the interrupted run
/// showed never entered it (B80: a shown key is valid only once durable). `lock off` at
/// its private test PTY refuses the shown key — the incorrect generation — and opens with
/// the person's earlier key, then returns the secrets to files with the cache decryptable
/// under the shared key. No key or token reaches any stream.
#[test]
#[cfg(unix)]
fn lock_off_at_r1_refuses_the_shown_key_and_returns_to_files_with_a_decryptable_cache() {
    let sp = Spawn::new();
    let root = sp.store();
    let age_key = sp.age_key();
    let made = seeded(&sp);
    let shown = stopped(&sp, &made, KeyChangeStop::StoreFileRotating);
    let file = store_file(&sp);
    assert_eq!(file.secrets, SecretsMode::Rotating, "{file:?}");
    assert!(file.rotation.is_some(), "{file:?}");
    assert!(root.join(apprafter_core::vault::VAULT_FILE).exists());

    let end = off_converse(
        &sp,
        &shown.expose().replace('\n', " "),
        &made.recovery_key().expose().replace('\n', " "),
    );
    assert!(end.status.success(), "lock off exited {}", end.status);
    assert!(end.restored, "the terminal was not restored");
    assert!(end.stdout.contains("Unlocked for good:"));
    assert!(end.stdout.contains("Created the shared age key at "));
    no_secrets_printed(
        &[end.terminal.as_str(), end.stdout.as_str()],
        &[shown.expose(), made.recovery_key().expose()],
        TOKEN,
    );
    returned_to_files(&sp, &age_key);
}

/// The genuine crash after the change's new vault was durable and verified (R2's read-back
/// passed): the vault on disk is the change's own, and the store key it retires is still
/// in it. `lock off` refuses the person's earlier key — the incorrect generation — with
/// the previous-secret hint, opens with the key the run showed, re-seals `prod`'s cache —
/// which the retiring key alone still opened — under the shared key (decrypted here), and
/// names the preserved state and the folder no target uses through the existing renderer.
#[test]
#[cfg(unix)]
fn lock_off_at_r2_refuses_the_earlier_key_and_reports_preserved_and_orphan_notices() {
    let sp = Spawn::new();
    let age_key = sp.age_key();
    let made = seeded(&sp);
    let shown = stopped(&sp, &made, KeyChangeStop::RotatedVerified);
    std::fs::create_dir_all(orphan_state(&sp).parent().unwrap()).unwrap();
    std::fs::write(orphan_state(&sp), CORRUPT).unwrap();

    let end = off_converse(
        &sp,
        &made.recovery_key().expose().replace('\n', " "),
        &shown.expose().replace('\n', " "),
    );
    assert!(end.status.success(), "lock off exited {}", end.status);
    assert!(end.restored, "the terminal was not restored");
    assert!(end.stdout.contains("Unlocked for good:"));
    assert!(end.stdout.contains("Created the shared age key at "));
    // WI-1016's notices, through the existing renderer: the preserved bytes named, and the
    // folder no target uses named with its notice.
    assert!(end.stdout.contains(
        "preserved, not recovered: a state file in a folder no target uses did not parse"
    ));
    assert!(end
        .stdout
        .contains("orphan folder: a state folder left by an earlier target remove or rename: "));
    no_secrets_printed(
        &[end.terminal.as_str(), end.stdout.as_str()],
        &[shown.expose(), made.recovery_key().expose()],
        TOKEN,
    );
    // The preserved state: renamed aside beside itself, never deleted — its original bytes
    // still there, and no live `state.json` standing in the way.
    let aside_dir = orphan_state(&sp).parent().unwrap().to_path_buf();
    assert!(
        !orphan_state(&sp).exists(),
        "the corrupt state was replaced, not set aside"
    );
    let kept: Vec<PathBuf> = std::fs::read_dir(&aside_dir)
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .collect();
    assert_eq!(kept.len(), 1, "the orphan folder holds its set-aside alone");
    let aside = &kept[0];
    assert!(
        aside
            .file_name()
            .is_some_and(|n| n.to_string_lossy().starts_with("state.json.corrupt-")),
        "{aside:?}"
    );
    assert_eq!(std::fs::read_to_string(aside).unwrap(), CORRUPT);
    assert!(
        end.stdout.contains(aside.to_string_lossy().as_ref()),
        "the CLI did not name the file that actually contains the saved bytes"
    );
    let orphan = TargetStorePaths::for_root(sp.store()).state_dir("left-over");
    assert!(
        end.stdout
            .contains(&format!("rename: {} —", orphan.display())),
        "the orphan notice did not name the actual folder"
    );
    returned_to_files(&sp, &age_key);
    // The whole dialogue, byte for byte (E2 Task 9's canonical PTY golden): the set-aside's
    // `state.json.corrupt-<epoch>` stamp is the transcript normaliser's masked epoch.
    check_transcript("lock/lock_off_rotating", &sp, &end);
}

/// A key change another process is running right now (B84 c: its write lock held) refuses
/// `lock off` before it plans anything for a person to read: typed `key_change_running`,
/// never the interrupted refusal; no question is printed anywhere; every durable byte is
/// left untouched; and nothing is left running — no holder, the write lock free.
#[test]
fn a_running_key_change_refuses_lock_off_before_it_asks_or_writes() {
    let sp = Spawn::new();
    let root = sp.store();
    let made = seeded(&sp);
    let shown = stopped(&sp, &made, KeyChangeStop::StoreFileRotating);
    let store = TargetStorePaths::for_root(root.clone());
    let before = durable_bytes(&sp);
    // Another process's key change holds the store's write lock while it runs (B84 c):
    // this test holds the very sentinel a running change holds.
    let held = cli_core::StoreLock::exclusive(&store).unwrap();
    let (code, out, err) = run(&sp, &["lock", "off"]);
    assert_eq!(code, Some(1));
    let flat = squeeze(&err);
    assert!(flat.contains("apprafter::secrets::key_change_running"));
    assert!(flat.contains("is running right now"));
    assert!(!flat.contains("did not finish"));
    asked_nowhere(&[out.as_str(), err.as_str()]);
    no_secrets_printed(
        &[out.as_str(), err.as_str()],
        &[shown.expose(), made.recovery_key().expose()],
        TOKEN,
    );
    assert!(
        out.is_empty(),
        "a plan was shown beside a running key change"
    );
    drop(held);
    assert_eq!(store_file(&sp).secrets, SecretsMode::Rotating);
    let after = durable_bytes(&sp);
    assert_untouched(&before, &after);
    no_live_resources(&sp, &store);
}

/// `unlock` tells a running key change from an interrupted one through the core's own
/// reader (WI-1020, B84 c — no lock probe in the CLI): with the store's write lock held
/// the refusal says a key change is running right now — never "did not finish" — and, the
/// lock free again, the same rotating store keeps the interrupted refusal. Both refuse
/// before any question is printed anywhere, leave every durable byte untouched, and leave
/// nothing running.
#[test]
fn unlock_says_a_running_key_change_is_running_not_interrupted() {
    let sp = Spawn::new();
    let root = sp.store();
    let made = seeded(&sp);
    let shown = stopped(&sp, &made, KeyChangeStop::StoreFileRotating);
    let store = TargetStorePaths::for_root(root.clone());
    let before = durable_bytes(&sp);
    let held = cli_core::StoreLock::exclusive(&store).unwrap();
    let (code, out, err) = run(&sp, &["unlock"]);
    assert_eq!(code, Some(1));
    let flat = squeeze(&err);
    assert!(flat.contains("apprafter::secrets::key_change_running"));
    assert!(flat.contains("is running right now"));
    assert!(!flat.contains("did not finish"));
    assert!(out.is_empty());
    no_secrets_printed(
        &[&out, &err],
        &[shown.expose(), made.recovery_key().expose()],
        TOKEN,
    );
    asked_nowhere(&[out.as_str(), err.as_str()]);
    drop(held);
    // The lock free again: the same rotating store is the interrupted one, as before.
    let (code, out, err) = run(&sp, &["unlock"]);
    assert_eq!(code, Some(1));
    let flat = squeeze(&err);
    assert!(flat.contains("apprafter::secrets::lock_incomplete"));
    assert!(flat.contains("did not finish"));
    assert!(!flat.contains("is running right now"));
    assert!(out.is_empty());
    asked_nowhere(&[out.as_str(), err.as_str()]);
    no_secrets_printed(
        &[out.as_str(), err.as_str()],
        &[shown.expose(), made.recovery_key().expose()],
        TOKEN,
    );
    assert_eq!(store_file(&sp).secrets, SecretsMode::Rotating);
    let after = durable_bytes(&sp);
    assert_untouched(&before, &after);
    no_live_resources(&sp, &store);
}
