// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The finish of an actually interrupted key change (WI-1023's PTY stage, second half),
//! over WI-1019's landed stopped-store fixture (`apprafter_core::lock::testing`): a real
//! `lock recovery` — plan, questions, execute — driven to a documented durable cut on a
//! store this test owns and seeded, then the same verb at the pseudo-terminal finishes or
//! puts it back, exactly as §5.4 decides from the bytes on disk.
//!
//! The test owns the store (`secrets::testing::locked_store`: `prod` behind its marker, one
//! recovery-key slot) and reads its id and recovery key before calling the fixture; the
//! fixture is opened with that recovery key and answers no question a person would not —
//! for a `lock recovery` there are none, and it confirms the new key it was shown itself,
//! returning it as [`StoppedKeyChange::shown`]. The cuts are the fixture's own
//! [`KeyChangeStop`] — never a raw `FaultPoint`:
//!
//! * `VaultRotated` (R2) → `lock recovery` finishes the change: `Finished:` and the
//!   resumed change's `Done:` cue with the other terminals' windows on stdout, the
//!   store locked under the same store id, the shown key still opening the vault on disk,
//!   the replaced key gone.
//! * `StoreFileRotating` (R1) → `lock recovery` puts the lock state back: `Restored:` —
//!   the proposed keys were never written — on stdout, with the shown-but-never-written
//!   key named as opening nothing and no `Done:` cue or other-terminals claim, the store
//!   locked under the same store id over its own vault,
//!   which the old recovery key still opens — and the key the interrupted run shown opens
//!   nothing (B80: it was never written).
//! * `VaultRotated` with the fixture's own pre-stop `locked` marker restored over the
//!   retiring vault (§4.5's nominally locked store) → `lock rekey` plans a start — the
//!   keyless plan cannot see the retiring vault — and the one on-disk opener pivots it:
//!   exactly one question, the finish announced with the same secret, the same rotated
//!   vault generation completed, and a cache sealed to the retired store key decrypting
//!   under the final one.

use apprafter_core::lock::testing::{stopped_key_change, KeyChangeStop};
use apprafter_core::lock::{RotateKind, UnknownFacts};
use apprafter_core::secrets::testing::locked_store;
use apprafter_core::secrets::{read_store_file, vault_id_on_disk, write_store_file, StoreFile};
use apprafter_core::Context;
use apprafter_core::SecretString;

use super::{
    cached_kubeconfig, converse, is_locked, line, one_at_a_time, opens_with, seal_cache, store_id,
    Spawn, Step, CACHE_YAML, TOKEN,
};
use crate::common::transcript::check_transcript;

/// The interrupted change the fixture makes at the spawn's store: the test owns and seeds
/// the store (`locked_store`), reads its id and recovery key, then the fixture runs the real
/// `lock recovery` opened with that key and stops at `stop`'s cut. Returns the recovery key
/// the store had and the key the interrupted run shown (B80) — the new recovery key behind
/// every cut from R2 on.
pub(super) fn stopped(sp: &Spawn, stop: KeyChangeStop) -> (String, String) {
    let made = locked_store(&sp.store(), &[("prod", Some(TOKEN))]);
    let old_key = made.recovery_key().expose().to_string();
    let id = store_id(&sp.store());
    let ctx = Context::for_desktop(sp.store(), "http://127.0.0.1:1")
        .with_home_dir(Some(sp.path("home")))
        .with_insecure_kdf_root(sp.path(""));
    let stopped = stopped_key_change(
        &ctx,
        RotateKind::Recovery,
        &UnknownFacts,
        SecretString::new(old_key.clone()),
        &mut |_question| SecretString::new(""),
        stop,
    );
    let shown = stopped
        .shown
        .expect("a recovery change shows and confirms a new key")
        .expose()
        .to_string();
    assert_eq!(
        store_id(&sp.store()),
        id,
        "an interrupted key change keeps the store's id"
    );
    (old_key, shown)
}

/// The fixture's own pre-stop marker, restored: `store.yaml` back to `locked` over the
/// vault on disk, its rotation fields gone — §4.5's nominally locked store, whose vault
/// still retires the previous store key.
fn restore_locked(sp: &Spawn, saved: &StoreFile) {
    let store = cli_core::TargetStorePaths::for_root(sp.store());
    let held = cli_core::StoreLock::exclusive(&store).expect("the store's write lock");
    write_store_file(&sp.store(), saved, &held).expect("store.yaml restored");
}

/// R2: a change stopped after the rotated vault was written finishes — the same verb, the
/// finish plan, one fresh opener, which here can only be the key the interrupted run shown,
/// the rotated vault's only way in — and that key opens the store afterwards.
#[test]
fn a_stopped_change_finishes_and_its_shown_key_opens() {
    let _one = one_at_a_time();
    let sp = Spawn::new();
    let (old_key, shown) = stopped(&sp, KeyChangeStop::VaultRotated);
    let end = converse(
        &sp,
        &["lock", "recovery"],
        &[
            Step::Expect("Finish the interrupted key change of "),
            Step::Expect("Recovery key of "),
            line(&shown),
        ],
    );
    assert!(end.status.success(), "finish exited {}", end.status);
    assert!(end.restored);
    assert!(end.stdout.contains("Finished:"));
    // B80's promise falls due here: the resumed change that actually finished says Done —
    // the key the interrupted run shown now opens — and a real generation change describes
    // the other terminals' windows and the way back in.
    assert!(
        end.stdout
            .lines()
            .any(|line| line == "Done: the interrupted key change is complete."),
        "the resumed change that finished did not say Done"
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
        opens_with(&sp.store(), &shown),
        "the key the interrupted run shown opens what was written"
    );
    assert!(
        !opens_with(&sp.store(), &old_key),
        "the replaced key is out"
    );
    // The whole dialogue, byte for byte (E2 Task 9's canonical PTY golden).
    check_transcript("lock/finish_by_recovery", &sp, &end);
}

/// R1: a change stopped after the marker, before any vault was written, is put back —
/// never finished, never re-minted — and the key it shown opens nothing (B80), while the
/// store's own recovery key still does.
#[test]
fn a_stopped_change_whose_keys_were_never_written_is_put_back() {
    let _one = one_at_a_time();
    let sp = Spawn::new();
    let (old_key, shown) = stopped(&sp, KeyChangeStop::StoreFileRotating);
    let end = converse(
        &sp,
        &["lock", "recovery"],
        &[
            Step::Expect("Put back the lock state of "),
            Step::Expect("Recovery key of "),
            line(&old_key),
        ],
    );
    assert!(end.status.success(), "back-out exited {}", end.status);
    assert!(end.restored);
    assert!(
        end.stdout
            .contains("Restored: the proposed keys were never written."),
        "back-out must say the proposed keys never reached disk"
    );
    // B80: the shown-but-never-written key is named as unusable — and a back-out says
    // neither Done nor anything of other terminals' windows.
    assert!(
        end.stdout.contains(
            "If the interrupted change showed a new recovery key, that key cannot open this store."
        ),
        "the back-out did not explain the shown-but-never-written key"
    );
    assert!(
        !end.stdout.contains("Done:"),
        "a back-out said the post-commit cue"
    );
    assert!(
        !end.stdout.contains("unlock windows"),
        "a back-out claimed other terminals' windows"
    );
    assert!(is_locked(&sp));
    assert!(
        opens_with(&sp.store(), &old_key),
        "the store's own recovery key still opens"
    );
    assert!(
        !opens_with(&sp.store(), &shown),
        "a key shown by an unfinished run opens nothing (B80)"
    );
    // The whole dialogue, byte for byte (E2 Task 9's canonical PTY golden).
    check_transcript("lock/finish_not_written", &sp, &end);
}

/// §4.5's blind spot at the real terminal: the fixture stops a `lock recovery` at R2, the
/// test restores the fixture's own pre-stop `locked` marker over the retiring vault and has
/// sealed a cache to the store key that vault retires. `lock rekey` then plans a start —
/// the keyless plan cannot see the retiring vault — and the one on-disk opener (the key the
/// interrupted run shown) pivots it: the finish plan is announced with the news that the
/// same secret is reused, exactly one question is asked, the same rotated vault generation
/// is completed, and the cache — re-sealed by the finish from the retiring store key —
/// decrypts under the final one.
#[test]
fn a_locked_retiring_vault_pivots_start_into_one_prompted_finish() {
    let _one = one_at_a_time();
    let sp = Spawn::new();
    let made = locked_store(&sp.store(), &[("prod", Some(TOKEN))]);
    let old_key = made.recovery_key().expose().to_string();
    let saved_marker = read_store_file(&sp.store())
        .unwrap()
        .expect("locked marker");
    // Sealed to the store key the interrupted change retires: only the finish's own
    // re-seal carries it to the final store key.
    seal_cache(&sp, &old_key);
    let ctx = Context::for_desktop(sp.store(), "http://127.0.0.1:1")
        .with_home_dir(Some(sp.path("home")))
        .with_insecure_kdf_root(sp.path(""));
    let stopped = stopped_key_change(
        &ctx,
        RotateKind::Recovery,
        &UnknownFacts,
        SecretString::new(old_key.clone()),
        &mut |_question| SecretString::new(""),
        KeyChangeStop::VaultRotated,
    );
    let shown = stopped
        .shown
        .expect("a recovery change shows and confirms a new key")
        .expose()
        .to_string();
    restore_locked(&sp, &saved_marker);
    let generation = vault_id_on_disk(&sp.store())
        .expect("the vault id reads")
        .expect("the rotated vault is on disk");
    let end = converse(
        &sp,
        &["lock", "rekey"],
        &[
            Step::Expect("Replace the keys of the target store at "),
            Step::Expect("Recovery key of "),
            line(&shown.replace('\n', " ")),
            Step::Expect("Finish the interrupted key change of "),
            Step::Expect("not asked again"),
            Step::Expect("Finishing..."),
        ],
    );
    assert!(end.status.success(), "finishing exited {}", end.status);
    assert!(end.restored);
    assert_eq!(
        end.terminal.matches(", to start: ").count(),
        1,
        "exactly one question: the finish reuses the opener already typed"
    );
    assert!(
        !end.terminal.contains(", to finish: "),
        "the same opener was requested twice"
    );
    assert!(end.stdout.contains("Finished:"));
    // The resumed change that finished says Done.
    assert!(
        end.stdout
            .contains("Done: the interrupted key change is complete."),
        "the pivoted finish did not say Done"
    );
    assert!(is_locked(&sp));
    assert_eq!(
        vault_id_on_disk(&sp.store()).expect("the vault id reads"),
        Some(generation),
        "the finish completed the interrupted generation, never re-minted it"
    );
    assert_eq!(cached_kubeconfig(&sp, &shown).as_deref(), Some(CACHE_YAML));
    assert!(opens_with(&sp.store(), &shown));
    assert!(!opens_with(&sp.store(), &old_key), "the retired key is out");
    // The whole dialogue, byte for byte (E2 Task 9's canonical PTY golden).
    check_transcript("lock/finish_put_back", &sp, &end);
}
