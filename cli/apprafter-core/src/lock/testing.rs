// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! A genuinely interrupted key change on a store a test owns (D.4b-e2 Task 1):
//! [`stopped_key_change`] drives the real `lock rekey` / `lock recovery` — plan, questions,
//! execute — on the store `ctx` names and stops the run at a documented durable cut
//! ([`KeyChangeStop`]), leaving `store.yaml` and the vault exactly what a crash at the cut
//! leaves. The questions are answered the way a person answers them, by `answer` — except
//! the new recovery key the run shows: the fixture confirms the key it showed itself, and
//! `answer` is never asked for it; [`StoppedKeyChange`] carries that key, in a
//! `Debug`-redacted [`SecretString`] — never a data key, never a decrypted payload, and
//! nothing logged, not in a failed assertion either. The caller creates the scratch store
//! and its context (the kit's `secrets::testing::locked_store`, `Context::for_desktop`);
//! this module only runs the operation, and asserts the stop: the error is the requested
//! cut's own injected fault, and the durable bytes are the cut's. Never in a shipped
//! build: the whole module sits behind `test-support`, which only a `[dev-dependencies]`
//! may enable (tests/guards.rs keeps it out of every client's shipped build, and its L6b
//! scan keeps the fixture's symbols out of every client's `src`, test modules included —
//! their integration `tests/` drive it). A client never names a `FaultPoint` (L6): the
//! cuts are this module's [`KeyChangeStop`], mapped to the fault points here.

use super::facts::SlotFacts;
use super::faults::FaultPoint;
use super::rotate::{Answered, RotateAnswer, RotateKind, RotateQuestion};
use super::{begin_rotate, execute_rotate, plan_rotate};
use crate::context::{Context, SecretString};
use crate::secrets::{read_store_file, vault_id_on_disk, SecretsMode};
use crate::{CancellationToken, NullReporter};

/// How often `answer` may see the same question before the fixture gives up: the
/// interactive flow asks a typed way in again until it is taken or dropped, and a
/// deterministic test answer is taken at once — more than this is a wrong answer, not a
/// dialog.
const ASKS_PER_QUESTION: usize = 16;

/// Where the run stops: the key change's documented durable cuts (rotate.rs's R1–R5). A
/// client names these — never a `FaultPoint` (L6, tests/guards.rs) — and this module arms
/// the context's fault just after that step. A [`KeyChangeStop::CachesRekeyed`] index
/// must name a state folder the run actually visits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyChangeStop {
    /// R1: `store.yaml` says `rotating` to the new vault; the vault on disk is still the
    /// store's own — the state a finish backs out of.
    StoreFileRotating,
    /// R2: the rotated vault is durable on disk, not yet read back.
    VaultRotated,
    /// R2's read-back passed: the new vault opened with every way in it holds; no cache
    /// has moved yet.
    RotatedVerified,
    /// R3: state folder `n`'s caches are re-sealed to the new store key, `store.yaml`
    /// still `rotating`. The folder must be there (the kit's own store seeds none).
    CachesRekeyed(usize),
    /// R4: the retiring store key is out of the vault; `store.yaml` still `rotating`.
    RetiringDropped,
    /// R4b: the Windows Hello handover step is complete, even when there were no keys
    /// to hand over; `store.yaml` still says `rotating`.
    HelloKeysHandedOver,
    /// R5: `store.yaml` says `locked` — the change is complete on disk, and the run
    /// reported stopped all the same: a crash between the last write and its outcome.
    Rotated,
}

/// The fault point each cut is armed at: the durable write the cut sits behind.
fn fault(at: KeyChangeStop) -> FaultPoint {
    match at {
        KeyChangeStop::StoreFileRotating => FaultPoint::AfterStoreFileRotating,
        KeyChangeStop::VaultRotated => FaultPoint::AfterVaultRotated,
        KeyChangeStop::RotatedVerified => FaultPoint::AfterRotatedVerified,
        KeyChangeStop::CachesRekeyed(n) => FaultPoint::AfterCachesRekeyed(n),
        KeyChangeStop::RetiringDropped => FaultPoint::AfterRetiringDropped,
        KeyChangeStop::HelloKeysHandedOver => FaultPoint::AfterHelloKeysHandedOver,
        KeyChangeStop::Rotated => FaultPoint::AfterRotated,
    }
}

/// What [`stopped_key_change`] hands back — only what the person it stands for would have
/// been shown. `Debug` names no key: [`SecretString`] redacts itself.
#[derive(Debug)]
pub struct StoppedKeyChange {
    /// The recovery key the run showed, with the slot id the plan minted for it (B80),
    /// when it showed one — `lock recovery`, or `lock rekey` on Enter at its recovery-key
    /// question. The fixture typed it back itself before the run went on, so past R2 it
    /// opens the store. `None`: the change kept the store's own recovery key, and its
    /// person goes on opening the store with what they had.
    pub shown: Option<SecretString>,
}

/// Runs the key change `kind` names on `ctx`'s store, opened with `opener`, and stops the
/// run at `at`'s cut by the context's own fault — the same marker and vault bytes a crash
/// there leaves. `answer` answers every ordinary question (a shown recovery key never
/// reaches it: the fixture confirms the key it showed itself, and returns it). The store
/// and the context are the caller's (an owned scratch store, never a real one); `facts`
/// are this computer's, as every lock flow takes them. The run asks `ctx`'s vault access
/// for no key (B19). A question asked again (B87: Enter, a wrong secret) is asked of
/// `answer` again, up to `ASKS_PER_QUESTION`. Panics on any refusal, a run that got past
/// its cut, a stop that is not the requested injected fault, or a cut whose durable state
/// is not on disk afterwards — naming no secret material in any of them: test setup.
pub fn stopped_key_change(
    ctx: &Context,
    kind: RotateKind,
    facts: &dyn SlotFacts,
    opener: SecretString,
    answer: &mut dyn FnMut(&RotateQuestion) -> SecretString,
    at: KeyChangeStop,
) -> StoppedKeyChange {
    let root = ctx.config_root();
    // The vault the change replaces, read before anything is written: the cut's own
    // on-disk vault is checked against it below.
    let replaced = vault_id_on_disk(root)
        .expect("the store's vault reads before the key change")
        .expect("the store's vault is on disk before the key change");
    let plan = plan_rotate(ctx, kind, facts).expect("the key change plans");
    let new_vault = plan.payload.new_vault_id();
    let mut material = begin_rotate(ctx, &plan, opener).expect("the run begins");
    let mut shown = None;
    while let Some(question) = material.question() {
        // The run's own show-and-type-back (B80): the fixture confirms the key it was
        // shown — `answer` never sees it, for it could not confirm what it was never
        // shown.
        if let RotateQuestion::NewRecoveryKey { shown: key, .. } = question {
            shown = Some(key.clone());
            match material.answer(RotateAnswer::Typed(key)) {
                Ok(Answered::Taken | Answered::TakenShort(_)) => {}
                other => {
                    panic!("the fixture's confirmation of the key it showed was refused: {other:?}")
                }
            }
            continue;
        }
        for ask in 0.. {
            let text = answer(&question);
            match material.answer(RotateAnswer::Typed(text)) {
                Ok(Answered::Taken | Answered::TakenShort(_)) => break,
                Ok(Answered::Again(why)) => {
                    assert!(
                        ask + 1 < ASKS_PER_QUESTION,
                        "{question:?} kept being refused: {why:?}"
                    );
                }
                Err(e) => panic!("{question:?} refused its answer: {e:?}"),
            }
        }
    }
    assert!(
        material.is_complete(),
        "questions were left unanswered: the run cannot be driven to its cut",
    );
    let Err(stopped) = execute_rotate(
        &ctx.clone().with_fault(fault(at)),
        plan,
        material,
        &NullReporter,
        &CancellationToken::new(),
    ) else {
        panic!("the key change got past {at:?}: the cut's fault never fired");
    };
    // The stop must be this cut's own injected fault — every path it takes embeds the
    // fault's text, unmapped or as a `KeyChangeStopped`'s cause — not any refusal that
    // happens to leave the same bytes.
    let wanted = format!("injected fault at {:?}", fault(at));
    assert!(
        format!("{stopped:?}").contains(&wanted),
        "the stop at {at:?} is another refusal than the requested fault: {stopped:?}",
    );
    // The cut's durable state, as a crash there leaves it: `store.yaml` says `rotating`
    // until R5 and `locked` from it, and the vault on disk is the cut's own.
    let file = read_store_file(root)
        .expect("store.yaml reads after the stop")
        .expect("store.yaml is there after the stop");
    let mode = match at {
        KeyChangeStop::Rotated => SecretsMode::Locked,
        _ => SecretsMode::Rotating,
    };
    assert_eq!(
        file.secrets, mode,
        "the stop at {at:?} left store.yaml in another state than the cut writes",
    );
    let now = vault_id_on_disk(root)
        .expect("the store's vault reads after the stop")
        .expect("the store's vault is on disk after the stop");
    let wanted = match at {
        KeyChangeStop::StoreFileRotating => replaced.to_string(),
        _ => new_vault,
    };
    assert_eq!(
        now.to_string(),
        wanted,
        "the stop at {at:?} left another vault on disk than the cut writes",
    );
    StoppedKeyChange { shown }
}

#[cfg(test)]
mod scratch_walks {
    use super::*;
    use crate::lock::facts::UnknownFacts;
    use crate::lock::open_at;
    use crate::secrets::testing::{locked_store, LockedTestStore};
    use crate::secrets::vault_path;
    use crate::secrets::StoreId;
    use crate::vault::{KdfPolicy, SlotInput, VaultFile};
    use std::path::Path;

    /// The scratch target's token, the format-valid never-real literal every lock test
    /// uses: it sits in the vault behind its marker, as a real store's would.
    const TARGET_TOKEN: &str = "ababababababababababababababababababababababababababababababababab";

    /// A disposable store of the kit's own shape, its context under the build's own
    /// policy: exactly what a walk's caller prepares.
    fn scratch_store() -> (tempfile::TempDir, Context, LockedTestStore) {
        let dir = tempfile::tempdir().expect("a scratch directory for the walk");
        let root = dir.path().join("store");
        let made = locked_store(&root, &[("prod", Some(TARGET_TOKEN))]);
        let ctx = Context::for_desktop(root, "http://127.0.0.1:1")
            .with_home_dir(Some(dir.path().join("home")))
            .with_insecure_kdf_root(dir.path().to_path_buf());
        (dir, ctx, made)
    }

    /// Opens the vault on disk the way a person would — `typed` at the real opener — and
    /// reports whether its payload still retires a store key.
    fn retires_a_store_key(root: &Path, store_id: &StoreId, typed: &SecretString) -> bool {
        let opened = open_at(
            root,
            store_id,
            SlotInput::from_input(typed.clone(), None),
            KdfPolicy::active(),
        )
        .expect("the typed key opens the store");
        let bytes = std::fs::read(vault_path(root)).expect("the vault on disk reads");
        let vault = VaultFile::parse(&bytes)
            .expect("the vault on disk parses")
            .open_with_key(&opened.key, opened.vault_id)
            .expect("the typed key's vault opens");
        vault
            .payload()
            .retiring_identity()
            .expect("the payload reads")
            .is_some()
    }

    /// The answer callback of a run this shape never asks a question of: the fixture
    /// confirms the recovery key it showed itself, and the kit store's one slot opened
    /// the run — a call here means the fixture leaked its question out.
    fn never() -> impl FnMut(&RotateQuestion) -> SecretString {
        |_| panic!("the fixture asked the ordinary answer callback for its own shown key")
    }

    /// Task 1's scratch walk 1: every cut the kit store's shape can reach leaves its own
    /// vault id, `store.yaml` mode and retiring-key presence — read back through the real
    /// opener, with the keys a person would have at that cut. The callback above proves
    /// the shown key never leaves the fixture.
    #[test]
    fn every_reachable_cut_leaves_its_vault_id_mode_and_retiring_key() {
        for (cut, mode, retires, old_vault_on_disk) in [
            (
                KeyChangeStop::StoreFileRotating,
                SecretsMode::Rotating,
                false,
                true,
            ),
            (
                KeyChangeStop::VaultRotated,
                SecretsMode::Rotating,
                true,
                false,
            ),
            (
                KeyChangeStop::RotatedVerified,
                SecretsMode::Rotating,
                true,
                false,
            ),
            (
                KeyChangeStop::RetiringDropped,
                SecretsMode::Rotating,
                false,
                false,
            ),
            (
                KeyChangeStop::HelloKeysHandedOver,
                SecretsMode::Rotating,
                false,
                false,
            ),
            (KeyChangeStop::Rotated, SecretsMode::Locked, false, false),
        ] {
            let (_dir, ctx, made) = scratch_store();
            let root = ctx.config_root();
            let old = vault_id_on_disk(root)
                .expect("the store's vault reads before the cut")
                .expect("the store's vault is on disk before the cut");
            let stopped = stopped_key_change(
                &ctx,
                RotateKind::Recovery,
                &UnknownFacts,
                made.recovery_key().clone(),
                &mut never(),
                cut,
            );
            let shown = stopped.shown.expect("lock recovery shows a recovery key");
            let file = read_store_file(root)
                .expect("store.yaml reads after the cut")
                .expect("store.yaml is there after the cut");
            assert_eq!(file.secrets, mode, "{cut:?}: store.yaml is in another mode");
            let now = vault_id_on_disk(root)
                .expect("the vault on disk reads after the cut")
                .expect("the vault on disk is there after the cut");
            if old_vault_on_disk {
                assert_eq!(now, old, "{cut:?}: the store's own vault is not on disk");
            } else {
                assert_ne!(now, old, "{cut:?}: the vault was not replaced");
                if let Some(rotation) = &file.rotation {
                    assert_eq!(
                        now.to_string(),
                        rotation.to.to_string(),
                        "{cut:?}: store.yaml names another vault than the one on disk",
                    );
                }
            }
            // What opens the store at this cut opens what retires: the previous key
            // until the vault is replaced, the shown one after.
            let with = if old_vault_on_disk {
                made.recovery_key()
            } else {
                &shown
            };
            assert_eq!(
                retires_a_store_key(root, &made.store_id, with),
                retires,
                "{cut:?}: the vault on disk retires a store key differently than the cut leaves it",
            );
        }
    }

    /// Task 1's scratch walk 2: at R1 the shown replacement key cannot open the store —
    /// the old vault is still on disk, and B80 makes a shown key valid only once durable
    /// — while the previous key opens it, as the walk's back-out needs.
    #[test]
    fn the_shown_key_cannot_open_the_old_vault_at_r1_but_the_previous_key_does() {
        let (_dir, ctx, made) = scratch_store();
        let root = ctx.config_root();
        let old = vault_id_on_disk(root)
            .expect("the store's vault reads before the cut")
            .expect("the store's vault is on disk before the cut");
        let stopped = stopped_key_change(
            &ctx,
            RotateKind::Recovery,
            &UnknownFacts,
            made.recovery_key().clone(),
            &mut never(),
            KeyChangeStop::StoreFileRotating,
        );
        let shown = stopped.shown.expect("lock recovery shows a recovery key");
        assert!(
            open_at(
                root,
                &made.store_id,
                SlotInput::from_input(shown, None),
                KdfPolicy::active(),
            )
            .is_err(),
            "the shown key opened the store's own vault, which it was never written into",
        );
        let opened = open_at(
            root,
            &made.store_id,
            SlotInput::from_input(made.recovery_key().clone(), None),
            KdfPolicy::active(),
        )
        .expect("the previous key opens the store at R1");
        assert_eq!(
            opened.vault_id, old,
            "the previous key opened another vault than the store's own",
        );
    }
}
