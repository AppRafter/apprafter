// SPDX-License-Identifier: FSL-1.1-Apache-2.0

//! Which of a locked store's slots a build opens on this computer, typed (D.4b B27, B69, B76;
//! ADR 0069 §3). The judgement is told from the slots as the one lock report lists them
//! (`status::header_views`: the vault's header and the client's facts, never a secret), so
//! every surface that shows the report — `lock status`, `lock slot list`, doctor and the
//! desktop — cannot disagree about it (T73). The words are each client's.
//!
//! What a prompt for the store's secret tries on this computer is the same judgement over the
//! same header; that reader arrives with the typed prompts and asks nothing here.

use super::{SlotNote, SlotView};
use crate::secrets::LockSlotKind;

/// What is known to open a locked store on this computer, and what is known not to (D.4b B27,
/// B76), told from its slots. A recovery key is always tried, so it has no field.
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
    /// An account-password slot this AppRafter could not ask this computer about (B30: under
    /// `APPRAFTER_SANDBOX`'s fence, without a backend): not tried here.
    pub account_password_unchecked: bool,
    /// A slot other than the recovery key's that is not tried here, whatever the reason: the
    /// two above, a slot of a newer AppRafter, one whose costs this build refuses, a second one
    /// of its kind.
    pub others_not_tried: bool,
}

impl PromptSlots {
    /// The slots of a lock report, told from their refusals and notes.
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
                out.account_password_unchecked |= unchecked;
            }
        }
        out
    }

    /// The store has ways in besides its recovery key, and none of them opens it on this
    /// computer (B76): a diagnostic says so, and a prompt would ask for the recovery key first.
    pub fn only_the_recovery_key_here(&self) -> bool {
        !self.lock_password && !self.account_password && self.others_not_tried
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lock::SlotRefusalView;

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

    /// B27, B76: what opens the store here is told from each slot's refusal and notes; only the
    /// recovery key opens the store here when it has ways in and none of them is tried; a store
    /// of nothing but its recovery key has nothing else to say.
    #[test]
    fn what_opens_here_is_told_from_the_report() {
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
}
