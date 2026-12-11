// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! Adding a way to open the store and replacing its keys (D.4b §5.3, §5.4, §7.1, §7.4).

use apprafter_core::lock::{
    PasswordAdvice, RotateKind, RotateRow, SlotNote, SlotRef, StoreKeyLine,
};
use apprafter_core::secrets::LockSlotKind;
use apprafter_core::UiError;
use serde::Serialize;

use crate::PlanView;

/// What Add a way to open it… plans (D.4b §7.1; B20, B61, B70, B76, B77).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct SlotAddPlan {
    pub plan: PlanView,
    /// `password`, `os_password`, or `windows_hello` (d4b-w3).
    pub kind: LockSlotKind,
    /// This computer's slot of that kind, replaced in the same write (B77).
    pub replaces: Vec<SlotRef>,
    pub notes: Vec<SlotNote>,
}

/// What Replace keys… and New recovery key… plan (D.4b §5.3, §5.4, §7.1).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct RotatePlan {
    pub plan: PlanView,
    pub kind: RotateKind,
    /// It finishes a key change that did not finish (§5.4); `rows` is then empty.
    pub finishing: bool,
    /// A finish only: `store.yaml` says `rotating` (else `locked`, while its vault still retires
    /// a store key, §4.5). `false` for a key change.
    pub interrupted: bool,
    pub rows: Vec<RotateRow>,
    pub store_key: StoreKeyLine,
    /// A new lock password is asked (`lock rekey` on a store that has one).
    pub new_lock_password: bool,
}

/// A key change's next question, asked before the store lock (D.4b §5.3).
#[derive(Debug, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "kind",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum RotateQuestionView {
    /// `lock rekey` on a store with a lock password: a new one, asked twice.
    NewLockPassword,
    /// A typed way in to keep: its secret keeps it, `drop` drops it, empty asks again (B87).
    Keep {
        slot: SlotRef,
        only_recovery_after_drop: bool,
    },
    /// `lock rekey`'s recovery key — typed, it is kept; empty makes a new one.
    KeepRecoveryKey { slot: SlotRef },
    /// A new recovery key (B80), copied by Rust only and typed back in full (T25, O12).
    NewRecoveryKey { new_key: NewRecoveryKeyView },
    /// d4b-w1: this computer's Windows Hello slot, kept by one approval on the person's click.
    ConfirmHello {
        slot: SlotRef,
        only_recovery_after_drop: bool,
    },
}

/// What an answer to a key change's question did.
#[derive(Debug, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "kind",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum RotateAnswered {
    Taken {
        advice: Option<PasswordAdvice>,
        next: Option<RotateQuestionView>,
    },
    Again {
        why: RotateAgain,
    },
}

/// Why a key change asks a question again.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "kind",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum RotateAgain {
    Empty,
    Wrong,
    TypeDrop,
    Refused { error: UiError },
}

/// A new recovery key, shown once (D.4b B80; D.4a T79, O12). No `Clone`, and a `Debug` that
/// names no key. With `LockOnPlan`, the only generated types with a recovery-key field.
#[derive(Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct NewRecoveryKeyView {
    /// Bech32m text, shown once.
    pub recovery_key: String,
    /// 32 hex characters.
    pub slot_id: String,
}

impl std::fmt::Debug for NewRecoveryKeyView {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NewRecoveryKeyView")
            .field("recovery_key", &"<redacted>")
            .field("slot_id", &self.slot_id)
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use apprafter_core::lock::{DropWhy, SlotFate};
    use apprafter_core::PlanClass;
    use serde_json::json;

    use super::*;
    use crate::{Gesture, OpId};

    const ID: &str = "0123456789abcdef0123456789abcdef";

    fn plan() -> PlanView {
        PlanView {
            op_id: OpId(4),
            class: PlanClass::Bounded,
            title: "t".into(),
            changes: Vec::new(),
            target: None,
            expires_at_ms: 600_000,
            gesture: Gesture::StoreSecret,
        }
    }

    fn slot(kind: LockSlotKind) -> SlotRef {
        SlotRef {
            id: ID.into(),
            kind,
            label: "lbl".into(),
        }
    }

    #[test]
    fn slot_add_and_rotate_plans_have_expected_wire_shapes() {
        let add = SlotAddPlan {
            plan: plan(),
            kind: LockSlotKind::OsPassword,
            replaces: vec![slot(LockSlotKind::OsPassword)],
            notes: vec![SlotNote::ManagesStore],
        };
        let v = serde_json::to_value(&add).unwrap();
        assert_eq!(v["kind"], "os_password");
        assert_eq!(v["replaces"][0]["id"], ID);
        assert_eq!(v["notes"][0]["kind"], "manages_store");

        let rot = RotatePlan {
            plan: plan(),
            kind: RotateKind::Rekey,
            finishing: false,
            interrupted: false,
            rows: vec![RotateRow {
                slot: slot(LockSlotKind::Password),
                fate: SlotFate::Dropped {
                    why: DropWhy::OtherComputer,
                },
            }],
            store_key: StoreKeyLine {
                caches: 2,
                targets: 1,
                orphans: 0,
            },
            new_lock_password: true,
        };
        let rv = serde_json::to_value(&rot).unwrap();
        assert_eq!(rv["kind"], "rekey");
        assert_eq!(rv["finishing"], false);
        assert_eq!(rv["interrupted"], false);
        assert_eq!(rv["newLockPassword"], true);
        assert_eq!(
            rv["storeKey"],
            json!({"caches": 2, "targets": 1, "orphans": 0})
        );
        assert_eq!(
            rv["rows"][0]["fate"],
            json!({"fate": "dropped", "why": "other_computer"})
        );
    }

    #[test]
    fn rotate_questions_and_answers_match_wire_tags() {
        let q_keep = RotateQuestionView::Keep {
            slot: slot(LockSlotKind::OsPassword),
            only_recovery_after_drop: true,
        };
        assert_eq!(
            serde_json::to_value(&q_keep).unwrap()["onlyRecoveryAfterDrop"],
            true
        );

        let q_new_key = RotateQuestionView::NewRecoveryKey {
            new_key: NewRecoveryKeyView {
                recovery_key: "secret-recovery-text".into(),
                slot_id: ID.into(),
            },
        };
        let ans = RotateAnswered::Taken {
            advice: Some(PasswordAdvice::Short {
                chars: 8,
                recommended: 15,
            }),
            next: Some(q_new_key),
        };
        let av = serde_json::to_value(&ans).unwrap();
        assert_eq!(av["kind"], "taken");
        assert_eq!(av["next"]["kind"], "new_recovery_key");
        assert_eq!(av["next"]["newKey"]["slotId"], ID);

        let again = RotateAnswered::Again {
            why: RotateAgain::TypeDrop,
        };
        assert_eq!(
            serde_json::to_value(&again).unwrap(),
            json!({"kind": "again", "why": {"kind": "type_drop"}})
        );
    }

    #[test]
    fn new_recovery_key_view_is_never_cloned_and_debug_is_redacted() {
        trait AmbiguousIfClone<A> {
            fn check() {}
        }
        impl<T: ?Sized> AmbiguousIfClone<()> for T {}
        struct IsClone;
        impl<T: Clone> AmbiguousIfClone<IsClone> for T {}
        <NewRecoveryKeyView as AmbiguousIfClone<_>>::check();

        let key = "sensitive-recovery-value".to_string();
        let view = NewRecoveryKeyView {
            recovery_key: key.clone(),
            slot_id: ID.into(),
        };
        let dbg = format!("{view:?}");
        assert!(!dbg.contains(&key) && dbg.contains("<redacted>"), "{dbg}");
    }
}
