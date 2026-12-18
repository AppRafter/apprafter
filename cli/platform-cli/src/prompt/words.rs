// SPDX-License-Identifier: FSL-1.1-Apache-2.0

//! The words of a prompt for a locked store's secret (D.4b B27, B69, B76; ADR 0069 §3, §6):
//! what it asks for — the kinds typed text tries on this computer, this computer's account
//! password first, then the lock password, and the recovery key, which is always tried — what a
//! wrong answer is told, the store's own line before the first question when only its recovery
//! key can open it here, and the hint after the last wrong answer. The core decides what is
//! tried (`lock::PromptSlots`: the vault's header and this computer's facts); these are the
//! CLI's words for it, one place each — defaults to revisit after use. A store of a lock
//! password and its recovery key keeps D.4a's words byte for byte. Nothing here names a way
//! into the store that AppRafter does not offer today: what regains access is what a prompt
//! already tries.

use apprafter_core::lock::PromptSlots;

/// What a store of a lock password and its recovery key is asked for (D.4a C27).
pub(crate) const LOCK_PASSWORD_OR_KEY: &str = "Lock password or recovery key";

/// D.4a C29, for a store of a lock password and its recovery key.
pub(crate) const NEITHER_LOCK_PASSWORD_NOR_KEY: &str =
    "That is neither the lock password nor the recovery key of this store.\n";

/// B76 (overview §6.3): before the first question, when the store's account-password slot does
/// not open on this computer and nothing but its recovery key does.
const ONLY_KEY_ELSEWHERE: &str = "Only the recovery key opens this store on this computer: its \
     account-password slot was made on another computer or before this computer's id changed. \
     `apprafter lock slot list` says which of its slots open here.\n";
/// B30, B76: the same when this AppRafter could not ask this computer for its machine id.
const ONLY_KEY_UNCHECKED: &str = "Only the recovery key can be tried here: this AppRafter did \
     not ask this computer for its machine id (APPRAFTER_SANDBOX is set, or the system could not \
     be asked), so the store's account-password slot is not tried.\n";
/// WI-1032: the same when this computer positively has no machine id — the account-password
/// slot cannot open here, and "made on another computer" would not be true.
const ONLY_KEY_NO_ID: &str = "Only the recovery key opens this store on this computer: it has \
     no machine id, so its account-password slot cannot open here. `apprafter lock slot list` \
     says which of its slots open here.\n";
/// B76: the same for any other way in this build does not try here.
const ONLY_KEY_THIS_BUILD: &str = "Only the recovery key opens this store here: this AppRafter \
     cannot use its other ways in on this computer (`apprafter lock slot list` says why).\n";
/// B76's hint after the last wrong answer, where the lock password is tried and the store's
/// account-password slot is not: made elsewhere.
const ELSEWHERE_HINT: &str = "This store's account-password slot was made on another computer, \
     or before this computer's id changed: it does not open here. Open the store with the lock \
     password or the recovery key.\n";
/// B30's hint after the last wrong answer, where the lock password is tried and the store's
/// account-password slot could not be.
const UNCHECKED_HINT: &str = "This store's account-password slot was not tried: this \
     AppRafter did not ask this computer for its machine id (APPRAFTER_SANDBOX is set, or the \
     system could not be asked).\n";
/// WI-1032's hint after the last wrong answer, where the lock password is tried and the
/// store's account-password slot cannot open: this computer has no machine id.
const NO_ID_HINT: &str = "This store's account-password slot does not open here: this \
     computer has no machine id to open it with. Open the store with the lock password or the \
     recovery key.\n";

/// A prompt's words for one store on this computer (module docs).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct SecretWords {
    slots: PromptSlots,
}

impl SecretWords {
    pub(crate) fn of(slots: PromptSlots) -> SecretWords {
        SecretWords { slots }
    }

    /// What the prompt asks for, without its question's end: the kinds tried here (B27).
    pub(crate) fn head(&self) -> &'static str {
        match (self.slots.account_password, self.slots.lock_password) {
            (true, true) => "Account password, lock password or recovery key",
            (true, false) => "Account password or recovery key",
            (false, true) => LOCK_PASSWORD_OR_KEY,
            (false, false) => "Recovery key",
        }
    }

    /// A command's own prompt where its answer opens no window (C28).
    pub(crate) fn inline(&self) -> String {
        format!("{} (asked again by the next command): ", self.head())
    }

    /// What a wrong answer is told (C29, over the kinds tried).
    pub(crate) fn wrong(&self) -> &'static str {
        match (self.slots.account_password, self.slots.lock_password) {
            (true, true) => {
                "That is not the account password, the lock password or the recovery key of \
                 this store.\n"
            }
            (true, false) => {
                "That is neither the account password nor the recovery key of this store.\n"
            }
            (false, true) => NEITHER_LOCK_PASSWORD_NOR_KEY,
            (false, false) => "That is not the recovery key of this store.\n",
        }
    }

    /// The store's own line before the first question (B76): only its recovery key can open
    /// it on this computer, and why.
    pub(crate) fn first(&self) -> Option<&'static str> {
        let s = &self.slots;
        if !s.only_the_recovery_key_here() {
            return None;
        }
        Some(if s.account_password_elsewhere {
            ONLY_KEY_ELSEWHERE
        } else if s.account_password_no_id {
            ONLY_KEY_NO_ID
        } else if s.account_password_unchecked {
            ONLY_KEY_UNCHECKED
        } else {
            ONLY_KEY_THIS_BUILD
        })
    }

    /// The hint after the last wrong answer (B69, B76): what still opens the store when this
    /// computer's account password changed — `account` names the account, when the system
    /// named it — or why the store's account-password slot was not tried; none where the
    /// first line said it.
    pub(crate) fn last_hint(&self, account: Option<&str>) -> Option<String> {
        let s = &self.slots;
        if s.account_password {
            return Some(changed_hint(account, s.lock_password));
        }
        if !s.lock_password {
            return None;
        }
        if s.account_password_elsewhere {
            Some(ELSEWHERE_HINT.to_string())
        } else if s.account_password_no_id {
            Some(NO_ID_HINT.to_string())
        } else if s.account_password_unchecked {
            Some(UNCHECKED_HINT.to_string())
        } else {
            None
        }
    }
}

/// B69: the account password changed since its slot was added — the slot still opens with the
/// previous one, and the ways in a prompt here already tries are what remains.
fn changed_hint(account: Option<&str>, lock_password: bool) -> String {
    let whose = match account {
        Some(name) => format!("the password of account `{name}`"),
        None => "your account password".to_string(),
    };
    let others = if lock_password {
        "the lock password or the recovery key"
    } else {
        "the recovery key"
    };
    format!(
        "If {whose} changed since its slot was added, the slot still opens with the previous \
         one: give the previous one, or {others}.\n"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(set: impl FnOnce(&mut PromptSlots)) -> SecretWords {
        let mut slots = PromptSlots::default();
        set(&mut slots);
        SecretWords::of(slots)
    }

    /// B27: the question and a wrong answer name what is tried here, this computer's account
    /// password first; a store of a lock password and its recovery key keeps D.4a's words.
    #[test]
    fn the_question_and_a_wrong_answer_name_what_is_tried() {
        let lock = words(|s| s.lock_password = true);
        assert_eq!(
            lock.inline(),
            "Lock password or recovery key (asked again by the next command): "
        );
        assert_eq!(
            lock.wrong(),
            "That is neither the lock password nor the recovery key of this store.\n"
        );
        let account = words(|s| s.account_password = true);
        assert_eq!(account.head(), "Account password or recovery key");
        assert_eq!(
            account.wrong(),
            "That is neither the account password nor the recovery key of this store.\n"
        );
        let both = words(|s| {
            s.account_password = true;
            s.lock_password = true;
        });
        assert_eq!(
            both.head(),
            "Account password, lock password or recovery key"
        );
        assert_eq!(
            both.wrong(),
            "That is not the account password, the lock password or the recovery key of \
             this store.\n"
        );
        let key = words(|_| {});
        assert_eq!(key.head(), "Recovery key");
        assert_eq!(key.wrong(), "That is not the recovery key of this store.\n");
    }

    /// B76: only where the store has ways in and nothing but its recovery key opens it here is
    /// a line said first, naming why.
    #[test]
    fn only_the_recovery_key_here_is_said_first_with_its_reason() {
        let elsewhere = words(|s| {
            s.account_password_elsewhere = true;
            s.others_not_tried = true;
        });
        assert_eq!(elsewhere.first(), Some(ONLY_KEY_ELSEWHERE));
        assert!(ONLY_KEY_ELSEWHERE.starts_with(
            "Only the recovery key opens this store on this computer: its account-password \
             slot was made on another computer or before this computer's id changed."
        ));
        let unchecked = words(|s| {
            s.account_password_unchecked = true;
            s.others_not_tried = true;
        });
        assert_eq!(unchecked.first(), Some(ONLY_KEY_UNCHECKED));
        // WI-1032: a computer with no machine id says its own reason first — never
        // "made on another computer", which need not be true.
        let idless = words(|s| {
            s.account_password_no_id = true;
            s.others_not_tried = true;
        });
        assert_eq!(idless.first(), Some(ONLY_KEY_NO_ID));
        assert!(ONLY_KEY_NO_ID.starts_with(
            "Only the recovery key opens this store on this computer: it has no machine id, \
             so its account-password slot cannot open here."
        ));
        assert!(
            !ONLY_KEY_NO_ID.contains("another computer"),
            "{ONLY_KEY_NO_ID}"
        );
        let newer = words(|s| s.others_not_tried = true);
        assert_eq!(newer.first(), Some(ONLY_KEY_THIS_BUILD));
        assert_eq!(
            words(|_| {}).first(),
            None,
            "a store of nothing but its recovery key"
        );
        let with_lock = words(|s| {
            s.lock_password = true;
            s.account_password_elsewhere = true;
            s.others_not_tried = true;
        });
        assert_eq!(with_lock.first(), None, "its lock password is tried");
    }

    /// B69, B76: after the last wrong answer, what still opens the store when this computer's
    /// account password changed — naming the account — or why the account-password slot was
    /// not tried; nothing the first line said already. No hint names a way in a prompt does
    /// not try, and none names a command this AppRafter does not ship.
    #[test]
    fn the_last_hint_says_what_still_opens_after_an_account_password_change() {
        let account = words(|s| s.account_password = true);
        let hint = account.last_hint(Some("walker")).unwrap();
        assert!(
            hint.starts_with(
                "If the password of account `walker` changed since its slot was added, the \
                 slot still opens with the previous one: give the previous one, or the \
                 recovery key."
            ),
            "{hint}"
        );
        let both = words(|s| {
            s.account_password = true;
            s.lock_password = true;
        });
        let hint = both.last_hint(None).unwrap();
        assert!(
            hint.starts_with("If your account password changed since its slot was added"),
            "{hint}"
        );
        assert!(
            hint.contains("or the lock password or the recovery key"),
            "{hint}"
        );
        let elsewhere = words(|s| {
            s.lock_password = true;
            s.account_password_elsewhere = true;
            s.others_not_tried = true;
        });
        assert_eq!(
            elsewhere.last_hint(Some("walker")).as_deref(),
            Some(ELSEWHERE_HINT)
        );
        let unchecked = words(|s| {
            s.lock_password = true;
            s.account_password_unchecked = true;
            s.others_not_tried = true;
        });
        assert_eq!(unchecked.last_hint(None).as_deref(), Some(UNCHECKED_HINT));
        // WI-1032: the lock password stays a valid input, and the hint names it and the
        // recovery key — the viable methods — with the computer's own reason.
        let idless = words(|s| {
            s.lock_password = true;
            s.account_password_no_id = true;
            s.others_not_tried = true;
        });
        assert_eq!(
            idless.head(),
            LOCK_PASSWORD_OR_KEY,
            "the surviving lock password is still tried"
        );
        assert_eq!(idless.last_hint(None).as_deref(), Some(NO_ID_HINT));
        assert_eq!(words(|s| s.lock_password = true).last_hint(None), None);
        let only = words(|s| {
            s.account_password_elsewhere = true;
            s.others_not_tried = true;
        });
        assert_eq!(only.last_hint(None), None, "the first line said it");
        for words in [account, both, elsewhere, unchecked, idless] {
            let told = [
                words.head(),
                words.wrong(),
                words.last_hint(None).unwrap_or_default().as_str(),
            ]
            .concat();
            for not_shipped in ["lock slot add", "lock rekey", "lock recovery"] {
                assert!(
                    !told.contains(not_shipped),
                    "`{not_shipped}` is not this branch's: {told}"
                );
            }
        }
    }
}
