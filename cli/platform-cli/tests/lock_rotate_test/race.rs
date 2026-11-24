// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! A finish overtaken at its own opener prompt (WI-1025; D4b-e2 Task 5, B39; WI-1023's
//! review): two real `apprafter` processes at two pseudo-terminals of one [`Spawn`], over a
//! genuinely interrupted store — the fixture (`apprafter_core::lock::testing`) drove the real
//! `lock recovery` to a durable cut, and this module never arms a fault of its own. Terminal
//! A plans the finish and waits at its opener question; the after-match rendezvous
//! ([`converse_rendezvous`]) then drives terminal B — the same verb, another PTY — to B's own
//! exit, records every byte under the store, and only then lets A answer with the secret
//! valid for the generation B left on disk. The overtaken finisher must succeed as a no-op
//! whose words say what the other run did (`Nothing to do: another run finished …` /
//! `… backed … out already`, exit 0) — never the winner's words (`Finished:` / `Restored:`) —
//! and must leave the winner's durable bytes byte for byte: the winning vault stays, the
//! store stays locked under the same id, and no rotation follows. The no-op says neither
//! `Done:` nor anything of other terminals' windows; the winner says its own (B80's cue).
//!
//! No host probe, no account, no cluster, no env switch, no clock of its own: the only
//! coordination is the two children's own PTYs, every step and every exit bounded by the
//! harness's STEP_TIMEOUT. Nothing here runs the lock window suite; the windows a winner
//! ends are its own. No raw lease or key byte is named in a message — what a mismatch says
//! is a path, a length, a count or a yes/no.
//!
//! * [`a_second_finisher_preserves_the_completed_rotation`] — R2 (`VaultRotated`): B
//!   finishes the change; A's shown key still opens, the replaced key stays out.
//! * [`a_second_finisher_preserves_the_restored_vault`] — R1 (`StoreFileRotating`): B puts
//!   the lock state back; the store's own key still opens, the key the interrupted run shown
//!   opens nothing (B80: it was never written).

use std::path::Path;

use apprafter_core::lock::testing::KeyChangeStop;
use apprafter_core::secrets::read_store_file;

use super::common::terminal::{converse, converse_rendezvous};
use super::interrupted;
use super::{is_locked, line, one_at_a_time, opens_with, store_id, Spawn, Step};

/// Every file under the store, as (path, bytes): the durable truth a losing finisher must
/// leave alone — the marker, the vault, every cache and state file. Sorted, so two walks
/// compare; what a mismatch says is paths and lengths, never a byte.
fn durable(root: &Path) -> Vec<(String, Vec<u8>)> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).expect("the store reads") {
            let path = entry.expect("a store entry").path();
            if path.is_dir() {
                stack.push(path);
            } else {
                let bytes = std::fs::read(&path).expect("a store file reads");
                out.push((path.display().to_string(), bytes));
            }
        }
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

/// Whether the two walks are the same files with the same bytes; the error names what
/// differs, as paths and lengths — never a byte of them.
fn same_bytes(a: &[(String, Vec<u8>)], b: &[(String, Vec<u8>)]) -> Result<(), String> {
    if a.len() != b.len() {
        return Err(format!(
            "{} files after the winner, {} after the loser",
            b.len(),
            a.len()
        ));
    }
    for (now, then) in a.iter().zip(b.iter()) {
        if now.0 != then.0 {
            return Err(format!("a file was renamed: {} became {}", then.0, now.0));
        }
        if now.1.len() != then.1.len() {
            return Err(format!(
                "{}: {} bytes after the winner, {} after the loser",
                now.0,
                then.1.len(),
                now.1.len()
            ));
        }
        if now.1 != then.1 {
            return Err(format!("{}: the bytes differ", now.0));
        }
    }
    Ok(())
}

/// `store.yaml` carries no rotation: the change is settled, and nothing followed it.
fn no_rotation_follows(sp: &Spawn) {
    let file = read_store_file(&sp.store())
        .expect("store.yaml reads")
        .expect("store.yaml is there");
    assert!(
        file.rotation.is_none(),
        "a rotation followed the settled change"
    );
}

/// R2 (`VaultRotated`): the rotated vault is durable, `store.yaml` says `rotating`. Terminal
/// A plans the finish and waits at its opener question; terminal B finishes the change
/// (`Finished:`, exit 0); A answers with the key the interrupted run shown — the rotated
/// vault's only way in — and is a successful no-op told in `Nothing to do`'s words. Every
/// byte B left, A leaves; the shown key still opens, the replaced key stays out, the store
/// stays locked under the same id, and no rotation follows.
#[test]
fn a_second_finisher_preserves_the_completed_rotation() {
    let _one = one_at_a_time();
    let sp = Spawn::new();
    let (old_key, shown) = interrupted::stopped(&sp, KeyChangeStop::VaultRotated);
    let id = store_id(&sp.store());
    let mut won = None;
    let mut after_b = None;
    let lost = converse_rendezvous(
        &sp,
        &["lock", "recovery"],
        &[
            Step::Expect("Finish the interrupted key change of "),
            Step::Expect("Recovery key of "),
            line(&shown),
        ],
        "Recovery key of ",
        &mut || {
            let done = converse(
                &sp,
                &["lock", "recovery"],
                &[
                    Step::Expect("Finish the interrupted key change of "),
                    Step::Expect("Recovery key of "),
                    line(&shown),
                ],
            );
            after_b = Some(durable(&sp.store()));
            won = Some(done);
        },
    );
    let won = won.expect("the second finisher ran to its own exit");
    assert_eq!(won.status.code(), Some(0), "the second finisher's exit");
    assert!(
        won.stdout.contains("Finished:"),
        "the second finisher did not say it completed the rotation"
    );
    assert!(
        !won.stdout.contains("Nothing to do"),
        "the second finisher spoke the overtaken run's words"
    );
    // The winner's own durable success says Done.
    assert!(
        won.stdout
            .lines()
            .any(|line| line == "Done: the interrupted key change is complete."),
        "the winning finisher did not say Done"
    );
    assert!(won.restored, "the second finisher left its terminal raw");
    assert_eq!(
        lost.status.code(),
        Some(0),
        "the overtaken finisher did not succeed as a no-op"
    );
    assert!(
        lost.restored,
        "the overtaken finisher left its terminal raw"
    );
    assert!(
        lost.stdout
            .contains("Nothing to do: another run finished this key change of "),
        "the overtaken finisher was not told another run finished it"
    );
    assert!(
        lost.stdout.contains("this run wrote nothing"),
        "the overtaken finisher did not own that it wrote nothing"
    );
    // The no-op rotated nothing and ended no window: no Done cue, no other-terminals
    // claim.
    assert!(
        !lost.stdout.contains("Done:"),
        "the overtaken no-op said a post-commit cue"
    );
    assert!(
        !lost.stdout.contains("unlock windows"),
        "the no-op implied it moved other terminals' windows"
    );
    assert!(
        !lost.stdout.contains("Finished:"),
        "the overtaken finisher spoke the winner's words"
    );
    assert!(
        lost.terminal.contains("Finishing..."),
        "the overtaken finisher never reached its execute"
    );
    let left = after_b.expect("the winner's durable bytes were recorded");
    same_bytes(&durable(&sp.store()), &left)
        .expect("the overtaken finisher moved the winner's durable bytes");
    assert_eq!(store_id(&sp.store()), id, "the store's id moved");
    assert!(is_locked(&sp));
    assert!(
        opens_with(&sp.store(), &shown),
        "the key the interrupted run shown no longer opens the completed vault"
    );
    assert!(
        !opens_with(&sp.store(), &old_key),
        "the replaced key came back"
    );
    no_rotation_follows(&sp);
}

/// R1 (`StoreFileRotating`): the proposed keys were never written; the store's own vault is
/// what sits on disk behind the `rotating` marker. Terminal A plans the finish — the
/// back-out plan — and waits at its opener question; terminal B puts the lock state back
/// (`Restored:`, exit 0); A answers with the store's own recovery key, the secret valid for
/// the restored vault, and is a successful no-op told in `Nothing to do`'s words. Every byte
/// B left, A leaves; the store's own key still opens, the key the interrupted run shown
/// opens nothing (B80), the store stays locked under the same id, and no rotation follows.
#[test]
fn a_second_finisher_preserves_the_restored_vault() {
    let _one = one_at_a_time();
    let sp = Spawn::new();
    let (old_key, shown) = interrupted::stopped(&sp, KeyChangeStop::StoreFileRotating);
    let id = store_id(&sp.store());
    let mut won = None;
    let mut after_b = None;
    let lost = converse_rendezvous(
        &sp,
        &["lock", "recovery"],
        &[
            Step::Expect("Put back the lock state of "),
            Step::Expect("Recovery key of "),
            line(&old_key),
        ],
        "Recovery key of ",
        &mut || {
            let done = converse(
                &sp,
                &["lock", "recovery"],
                &[
                    Step::Expect("Put back the lock state of "),
                    Step::Expect("Recovery key of "),
                    line(&old_key),
                ],
            );
            after_b = Some(durable(&sp.store()));
            won = Some(done);
        },
    );
    let won = won.expect("the second finisher ran to its own exit");
    assert_eq!(won.status.code(), Some(0), "the second finisher's exit");
    assert!(
        won.stdout
            .contains("Restored: the proposed keys were never written."),
        "the second finisher did not say it put the lock state back"
    );
    // The winning back-out names the shown-but-never-written key.
    assert!(
        won.stdout.contains(
            "If the interrupted change showed a new recovery key, that key cannot open this store."
        ),
        "the winning back-out did not explain the shown-but-never-written key"
    );
    assert!(
        !won.stdout.contains("Nothing to do"),
        "the second finisher spoke the overtaken run's words"
    );
    assert!(won.restored, "the second finisher left its terminal raw");
    assert_eq!(
        lost.status.code(),
        Some(0),
        "the overtaken finisher did not succeed as a no-op"
    );
    assert!(
        lost.restored,
        "the overtaken finisher left its terminal raw"
    );
    assert!(
        lost.stdout
            .contains("Nothing to do: another run backed this key change of "),
        "the overtaken finisher was not told another run backed it out"
    );
    assert!(
        lost.stdout.contains("this run wrote nothing"),
        "the overtaken finisher did not own that it wrote nothing"
    );
    // The no-op rotated nothing and ended no window: no Done cue, no other-terminals
    // claim.
    assert!(
        !lost.stdout.contains("Done:"),
        "the overtaken no-op said a post-commit cue"
    );
    assert!(
        !lost.stdout.contains("unlock windows"),
        "the no-op implied it moved other terminals' windows"
    );
    assert!(
        !lost.stdout.contains("Restored:"),
        "the overtaken finisher spoke the winner's words"
    );
    assert!(
        lost.terminal.contains("Finishing..."),
        "the overtaken finisher never reached its execute"
    );
    let left = after_b.expect("the winner's durable bytes were recorded");
    same_bytes(&durable(&sp.store()), &left)
        .expect("the overtaken finisher moved the restored store's durable bytes");
    assert_eq!(store_id(&sp.store()), id, "the store's id moved");
    assert!(is_locked(&sp));
    assert!(
        opens_with(&sp.store(), &old_key),
        "the store's own key no longer opens its restored vault"
    );
    assert!(
        !opens_with(&sp.store(), &shown),
        "a key whose generation was never written opens the store (B80)"
    );
    no_rotation_follows(&sp);
}
