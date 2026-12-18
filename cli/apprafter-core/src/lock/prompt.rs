// SPDX-License-Identifier: FSL-1.1-Apache-2.0

//! What a prompt for a locked store's secret tries on this computer (D.4b B27, B69, B76; ADR
//! 0069 §3, §6). Typed text at any prompt or field tries the store's lock-password slot, then the
//! account-password slot made on this computer (`vault::SlotInput::Typed`); a recovery key, the
//! recovery slot. Which of them this computer tries is told from the slots as the lock report
//! lists them (`status::header_views`: the vault's header and the client's facts, never a
//! secret), so a prompt, `lock status`, `lock slot list`, doctor and the desktop cannot disagree
//! about it (T73). The words are each client's.

use std::path::Path;

use cli_core::TargetStorePaths;

use super::facts::SlotFacts;
use super::{SlotNote, SlotView};
use crate::error::CoreResult;
use crate::secrets::{read_vault, vault_error, LockSlotKind, StoreId};
use crate::vault::{KdfPolicy, VaultFile};

/// What typed text at a prompt for a store tries on this computer, and what it leaves untried
/// (D.4b B27, B76). A recovery key is always tried.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PromptSlots {
    /// The store's lock-password slot, which this build opens (B18: the first one).
    pub lock_password: bool,
    /// This computer's account-password slot: this computer's machine id known, the slot made
    /// on it, and opened by this build (B27, B54).
    pub account_password: bool,
    /// An account-password slot made on another computer, or before this computer's id
    /// changed (B70, B76): not tried here.
    pub account_password_elsewhere: bool,
    /// An account-password slot on a computer that positively has no machine id
    /// (WI-1032): it cannot open here, whichever computer made it.
    pub account_password_no_id: bool,
    /// An account-password slot this AppRafter could not ask this computer about (B30: under
    /// `APPRAFTER_SANDBOX`'s fence, without a backend): not tried here.
    pub account_password_unchecked: bool,
    /// A slot other than the recovery key's that is not tried here, whatever the reason: the
    /// two above, a slot of a newer AppRafter, one whose costs this build refuses, a second one
    /// of its kind.
    pub others_not_tried: bool,
}

impl PromptSlots {
    /// The slots of a lock report, or of [`prompt_slots`], told from their refusals and notes.
    pub fn of(slots: &[SlotView]) -> PromptSlots {
        let mut out = PromptSlots::default();
        for slot in slots {
            if slot.kind == LockSlotKind::RecoveryKey {
                continue;
            }
            let unchecked = slot.notes.contains(&SlotNote::NotCheckedHere);
            let tried = slot.refused.is_none() && !unchecked;
            match slot.kind {
                LockSlotKind::Password if tried => out.lock_password = true,
                LockSlotKind::OsPassword if tried => out.account_password = true,
                _ => out.others_not_tried = true,
            }
            if slot.kind == LockSlotKind::OsPassword {
                out.account_password_elsewhere |=
                    slot.notes.contains(&SlotNote::OsPasswordOtherComputer);
                out.account_password_no_id |= slot.notes.contains(&SlotNote::NoMachineId);
                out.account_password_unchecked |= unchecked;
            }
        }
        out
    }

    /// The store has ways in besides its recovery key, and none of them opens it on this
    /// computer (B76): a prompt says so first and asks for the recovery key; doctor warns
    /// (d4b-f).
    pub fn only_the_recovery_key_here(&self) -> bool {
        !self.lock_password && !self.account_password && self.others_not_tried
    }
}

/// [`PromptSlots`] of the locked store at `root` whose `store.yaml` names `id` (D.4b B27, B76):
/// its vault read as every command reads it — `read_vault`, which refuses one that names another
/// store — and its header judged under `policy`, the one the prompt opens with, and this
/// computer's `facts`. Nothing is opened, nothing derived. A vault that cannot be read is the
/// refusal the open after the prompt would give.
pub fn prompt_slots(
    root: &Path,
    id: &StoreId,
    policy: &KdfPolicy,
    facts: &dyn SlotFacts,
) -> CoreResult<PromptSlots> {
    let bytes = read_vault(&TargetStorePaths::for_root(root.to_path_buf()), id)?;
    let parsed = VaultFile::parse(&bytes).map_err(|e| vault_error(root, e))?;
    let views = super::status::header_views(parsed.header(), parsed.slot_policy(policy), facts);
    Ok(PromptSlots::of(&views))
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::path::{Path, PathBuf};

    use cli_core::error::{DamageKind, VaultProblem};
    use cli_core::{CliError, StoreLock, TargetStorePaths};

    use super::*;
    use crate::error::CoreError;
    use crate::lock::facts::{FixedFacts, HostOs, MachineFact};
    use crate::lock::SlotRefusalView;
    use crate::secrets::testing::{locked_store, LockedTestStore};
    use crate::vault::{self, MachineId, NewSlot, OsRandom, VAULT_FILE};
    use crate::SecretString;

    /// The account password of these tests' slot.
    const ACCOUNT: &str = "walker-account-password-1";

    fn view(kind: LockSlotKind, refused: Option<SlotRefusalView>, notes: &[SlotNote]) -> SlotView {
        SlotView {
            id: Some("0123456789abcdef0123456789abcdef".into()),
            kind,
            label: "a slot".into(),
            refused,
            notes: notes.to_vec(),
        }
    }

    fn key() -> SlotView {
        view(LockSlotKind::RecoveryKey, None, &[])
    }

    fn password() -> SlotView {
        view(LockSlotKind::Password, None, &[])
    }

    /// An account-password slot made here (c1's notes for one).
    fn here() -> SlotView {
        view(
            LockSlotKind::OsPassword,
            None,
            &[SlotNote::AccountPasswordOffline, SlotNote::ManagesStore],
        )
    }

    /// One made on another computer, or before this computer's id changed.
    fn elsewhere() -> SlotView {
        view(
            LockSlotKind::OsPassword,
            Some(SlotRefusalView::GestureNotHere),
            &[
                SlotNote::AccountPasswordOffline,
                SlotNote::ManagesStore,
                SlotNote::OsPasswordOtherComputer,
            ],
        )
    }

    /// One this AppRafter could not ask this computer about (under the fence).
    fn unchecked() -> SlotView {
        view(
            LockSlotKind::OsPassword,
            None,
            &[
                SlotNote::AccountPasswordOffline,
                SlotNote::ManagesStore,
                SlotNote::NotCheckedHere,
            ],
        )
    }

    /// One on a computer with no machine id at all (WI-1032): it cannot open here,
    /// whichever computer made it.
    fn no_id_here() -> SlotView {
        view(
            LockSlotKind::OsPassword,
            Some(SlotRefusalView::GestureNotHere),
            &[
                SlotNote::AccountPasswordOffline,
                SlotNote::ManagesStore,
                SlotNote::NoMachineId,
            ],
        )
    }

    /// B27, B76: what a prompt tries here is told from each slot's refusal and notes; only the
    /// recovery key opens the store here when it has ways in and none of them is tried.
    #[test]
    fn what_a_prompt_tries_is_told_from_the_report() {
        let none = PromptSlots::default();
        assert_eq!(
            PromptSlots::of(&[password(), key()]),
            PromptSlots {
                lock_password: true,
                ..none
            }
        );
        assert_eq!(
            PromptSlots::of(&[here(), key()]),
            PromptSlots {
                account_password: true,
                ..none
            }
        );
        assert_eq!(
            PromptSlots::of(&[here(), password(), key()]),
            PromptSlots {
                lock_password: true,
                account_password: true,
                ..none
            }
        );
        let away = PromptSlots::of(&[elsewhere(), key()]);
        assert_eq!(
            away,
            PromptSlots {
                account_password_elsewhere: true,
                others_not_tried: true,
                ..none
            }
        );
        assert!(away.only_the_recovery_key_here());
        let fenced = PromptSlots::of(&[unchecked(), key()]);
        assert_eq!(
            fenced,
            PromptSlots {
                account_password_unchecked: true,
                others_not_tried: true,
                ..none
            }
        );
        assert!(fenced.only_the_recovery_key_here());
        // WI-1032: a computer with no machine id says its own reason, and a surviving
        // lock password stays tried beside it.
        let idless = PromptSlots::of(&[no_id_here(), key()]);
        assert_eq!(
            idless,
            PromptSlots {
                account_password_no_id: true,
                others_not_tried: true,
                ..none
            }
        );
        assert!(idless.only_the_recovery_key_here());
        let idless_with_lock = PromptSlots::of(&[no_id_here(), password(), key()]);
        assert!(
            idless_with_lock.lock_password && idless_with_lock.account_password_no_id,
            "{idless_with_lock:?}"
        );
        assert!(
            !idless_with_lock.only_the_recovery_key_here(),
            "its lock password is tried"
        );
        let weak = view(
            LockSlotKind::Password,
            Some(SlotRefusalView::KdfTooWeak),
            &[],
        );
        assert!(
            PromptSlots::of(&[weak, key()]).only_the_recovery_key_here(),
            "a lock password this build refuses is not tried"
        );
        let newer = view(
            LockSlotKind::WindowsHello,
            Some(SlotRefusalView::NewerKind),
            &[],
        );
        assert!(PromptSlots::of(&[newer, key()]).only_the_recovery_key_here());
        let both = PromptSlots::of(&[elsewhere(), password(), key()]);
        assert!(both.lock_password && both.account_password_elsewhere);
        assert!(
            !both.only_the_recovery_key_here(),
            "its lock password is tried"
        );
        let alone = PromptSlots::of(&[key()]);
        assert_eq!(alone, none);
        assert!(
            !alone.only_the_recovery_key_here(),
            "a store of nothing but its recovery key has nothing else to say"
        );
    }

    /// `made`'s store with an account-password slot bound to `machine` beside its recovery key —
    /// a test's slot, made directly, without the system's check.
    fn with_account_password(root: &Path, made: &LockedTestStore, machine: &MachineId) {
        let bytes = std::fs::read(root.join(VAULT_FILE)).unwrap();
        let mut vault = VaultFile::parse(&bytes)
            .unwrap()
            .open_with_key(made.data_key(), made.vault_id)
            .unwrap();
        let slot = NewSlot::OsPassword {
            secret: SecretString::new(ACCOUNT),
            label: "account password of walker on box-a".into(),
            enrolled_at: 1_800_000_000,
            machine: machine.clone(),
        };
        vault
            .add_slot(slot, &KdfPolicy::INSECURE_FAST, &mut OsRandom)
            .unwrap();
        let sealed = vault.seal("apprafter prompt test", &mut OsRandom).unwrap();
        let held = StoreLock::exclusive(&TargetStorePaths::for_root(root.to_path_buf())).unwrap();
        vault::file::replace(&root.join(VAULT_FILE), &sealed, &held).unwrap();
    }

    /// B27, B76 through the vault's header: a store its recovery key alone opens has nothing
    /// else to try; one with an account-password slot made on computer 7 tries it on 7 and not on
    /// 8, where only its recovery key opens it; a vault of another store is refused, as the open
    /// after a prompt would refuse it.
    #[test]
    fn a_prompt_reads_what_it_tries_from_the_vaults_header() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("store");
        let made = locked_store(&root, &[("prod", None)]);
        let fast = &KdfPolicy::INSECURE_FAST;
        let on = |n| prompt_slots(&root, &made.store_id, fast, &FixedFacts::on(n));
        assert_eq!(on(7).unwrap(), PromptSlots::default());
        with_account_password(&root, &made, &MachineId::new(&[7; 16]).unwrap());
        let on_7 = on(7).unwrap();
        assert!(
            on_7.account_password && !on_7.only_the_recovery_key_here(),
            "{on_7:?}"
        );
        let on_8 = on(8).unwrap();
        assert!(
            on_8.account_password_elsewhere && on_8.only_the_recovery_key_here(),
            "{on_8:?}"
        );
        // WI-1032: a computer that positively has no machine id says its own reason, not
        // "made on another computer".
        let idless = prompt_slots(
            &root,
            &made.store_id,
            fast,
            &FixedFacts {
                machine: MachineFact::NoId,
                ..FixedFacts::on(7)
            },
        )
        .unwrap();
        assert!(
            idless.account_password_no_id
                && !idless.account_password_elsewhere
                && idless.only_the_recovery_key_here(),
            "{idless:?}"
        );
        let other = dir.path().join("other");
        locked_store(&other, &[("prod", None)]);
        std::fs::copy(other.join(VAULT_FILE), root.join(VAULT_FILE)).unwrap();
        assert!(
            matches!(
                on(7),
                Err(CoreError::Cli(CliError::VaultUnreadable {
                    problem: VaultProblem::OtherStore,
                    ..
                }))
            ),
            "{:?}",
            on(7)
        );
    }

    /// The facts a rejected read must never be asked (WI-554): every method counts the entries
    /// it sees and then panics, so an error path that consults them fails its test twice.
    #[derive(Debug)]
    struct FactsNeverAsked;

    impl SlotFacts for FactsNeverAsked {
        fn os(&self) -> HostOs {
            entered();
        }

        fn machine_id(&self) -> MachineFact {
            entered();
        }

        fn machine_id_may_change(&self) -> Option<bool> {
            entered();
        }
    }

    thread_local! {
        /// How many times the facts of this thread's test were entered (the counter half of
        /// the proof that a rejected read consults none of them).
        static FACTS_ASKED: Cell<usize> = const { Cell::new(0) };
    }

    /// Counts one entry, then stops the test: a read that refuses the vault has no call for
    /// any fact.
    fn entered() -> ! {
        FACTS_ASKED.with(|c| c.set(c.get() + 1));
        panic!("a rejected read must never consult the client's facts")
    }

    /// The facts a rejected read must never be asked: none of them may have been entered.
    fn facts_asked() -> usize {
        FACTS_ASKED.with(Cell::get)
    }

    /// The store root's vault path, as [`prompt_slots`] reads it.
    fn vault_of(root: &Path) -> PathBuf {
        root.join(VAULT_FILE)
    }

    /// WI-554: a locked store whose vault file is gone — `store.yaml` still says locked. The
    /// prompt's read returns the exact refusal `VaultError::Missing` maps to, naming the vault
    /// path, before the client's facts are asked, and touches nothing: the vault stays absent
    /// and `store.yaml` keeps its bytes.
    #[test]
    fn the_missing_vault_is_refused_before_the_facts_are_asked() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("store");
        let made = locked_store(&root, &[("prod", None)]);
        let store_yaml = root.join(crate::secrets::STORE_FILE);
        let yaml_bytes = std::fs::read(&store_yaml).unwrap();
        std::fs::remove_file(vault_of(&root)).unwrap();
        let asked = facts_asked();
        assert_eq!(asked, 0, "the previous test's count leaked into this one");
        let on = prompt_slots(
            &root,
            &made.store_id,
            &KdfPolicy::INSECURE_FAST,
            &FactsNeverAsked,
        );
        let Err(CoreError::Cli(CliError::VaultUnreadable {
            path: vault_at,
            problem: VaultProblem::Missing,
            ..
        })) = &on
        else {
            panic!("the missing vault must be refused with its path: {on:?}");
        };
        assert_eq!(vault_at, &vault_of(&root), "{on:?}");
        assert_eq!(facts_asked(), 0);
        assert!(!vault_of(&root).exists(), "the vault must stay absent");
        assert_eq!(
            std::fs::read(&store_yaml).unwrap(),
            yaml_bytes,
            "store.yaml moved"
        );
    }

    /// WI-554: a locked store whose vault file is cut short past its prefix — the header
    /// spans slots and payload AppRafter reads after the prefix. The prompt's read returns the
    /// exact refusal the open after the prompt would give, naming the vault path, before the
    /// client's facts are asked; the cut vault and `store.yaml` keep their bytes.
    #[test]
    fn the_truncated_vault_is_refused_before_the_facts_are_asked() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("store");
        let made = locked_store(&root, &[("prod", None)]);
        let store_yaml = root.join(crate::secrets::STORE_FILE);
        let yaml_bytes = std::fs::read(&store_yaml).unwrap();
        let path = vault_of(&root);
        let bytes = std::fs::read(&path).unwrap();
        std::fs::write(&path, &bytes[..bytes.len() / 2]).unwrap();
        let short = std::fs::read(&path).unwrap();
        let on = prompt_slots(
            &root,
            &made.store_id,
            &KdfPolicy::INSECURE_FAST,
            &FactsNeverAsked,
        );
        let Err(CoreError::Cli(CliError::VaultUnreadable {
            path: vault_at,
            problem:
                VaultProblem::Damaged {
                    what: DamageKind::Malformed,
                },
            ..
        })) = &on
        else {
            panic!("the truncated vault must be refused with its path: {on:?}");
        };
        assert_eq!(vault_at, &vault_of(&root), "{on:?}");
        assert_eq!(facts_asked(), 0);
        assert_eq!(std::fs::read(&path).unwrap(), short, "the vault moved");
        assert_eq!(
            std::fs::read(&store_yaml).unwrap(),
            yaml_bytes,
            "store.yaml moved"
        );
    }

    /// WI-554: a locked store whose vault file is whole in length but no longer names the
    /// vault's magic — its first byte flipped, its size kept. `store.yaml` still says locked,
    /// and the prompt refuses the read as the open after the prompt would refuse it, with the
    /// vault path and none of the client's facts asked; the wreck keeps its bytes and length,
    /// and `store.yaml` keeps its bytes.
    #[test]
    fn the_corrupted_vault_is_refused_before_the_facts_are_asked() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("store");
        let made = locked_store(&root, &[("prod", None)]);
        let store_yaml = root.join(crate::secrets::STORE_FILE);
        let yaml_bytes = std::fs::read(&store_yaml).unwrap();
        let path = vault_of(&root);
        let bytes = std::fs::read(&path).unwrap();
        let mut wrecked = bytes.clone();
        wrecked[0] = 0x88;
        std::fs::write(&path, &wrecked).unwrap();
        assert_eq!(wrecked.len(), bytes.len(), "the wreck must keep the length");
        let on = prompt_slots(
            &root,
            &made.store_id,
            &KdfPolicy::INSECURE_FAST,
            &FactsNeverAsked,
        );
        let Err(CoreError::Cli(CliError::VaultUnreadable {
            path: bad_at,
            problem: VaultProblem::NotAVault,
            ..
        })) = &on
        else {
            panic!("the corrupted vault must be refused with its path: {on:?}");
        };
        assert_eq!(bad_at, &vault_of(&root), "{on:?}");
        assert_eq!(
            facts_asked(),
            0,
            "the corrupted vault answers before the facts"
        );
        assert_eq!(std::fs::read(&path).unwrap(), wrecked, "the vault moved");
        assert_eq!(
            std::fs::read(&store_yaml).unwrap(),
            yaml_bytes,
            "store.yaml moved"
        );
    }
}
