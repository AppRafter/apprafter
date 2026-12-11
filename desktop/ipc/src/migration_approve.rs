// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The MigrationPlan approval wire (D.7, WI-1185): the choices the page
//! fills and the typed answer the prepare read completes with — the types
//! only. The gates, the plan hold, the OS gesture and the typed receipt
//! stay in the native shell
//! (`desktop/src-tauri/src/target_ops/migration_approve.rs`); these
//! declarations are the contract both sides compile against.
//!
//! The wire carries nothing that could steer or widen an approval: exactly
//! the explicitly selected target and the exact row's `namespace` + `name`
//! — the identity the list row carried whole. No spec, no phase, no hash,
//! no UID, no resourceVersion, no patch or subresource is ever accepted
//! from the page: the reviewed content, the phase gate, the holdable
//! identity and the guarded write are all derived and bound in Rust and in
//! the core, inside the core's `#[serde(skip)]` plan payload that never
//! serialises; a ready answer shows the review — the plan's whole typed
//! detail (its `spec.trigger.approvedSpecHash` present or explicitly
//! absent) and the held [`PlanView`] — and nothing else. Unknown fields
//! are refused at the argument boundary (`deny_unknown_fields`).
//!
//! A refusal publishes NO runnable plan: only a `ready` answer carries the
//! held [`OpId`](crate::OpId) the page confirms ONCE, through the normal
//! `op_execute` — whose gesture is the OS's, kept even when the store's
//! secret is offered (the manager's own approval rule).

use serde::{Deserialize, Serialize};

use crate::ops::PlanView;

/// The form the MigrationPlan approval is prepared from: exactly the three
/// user-facing choices, nothing else. Every unknown field is refused at the
/// argument boundary (`deny_unknown_fields`) — there is no widening an
/// approval past what the page may ask.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MigrationApproveForm {
    /// The explicitly selected target the approval is prepared against.
    /// Resolved as [`apprafter_core::TargetRef::named`] — never the CLI's
    /// default, never substituted.
    pub target: String,
    /// The selected row's exact `metadata.namespace` — half of the one
    /// identity the core prepare GETs and re-verifies. Trimmed natively; a
    /// blank or ill-formed half is the core prepare's own typed refusal
    /// ([`apprafter_core::migration::NoMigrationApproval::
    /// Missing`]), never a search.
    pub namespace: String,
    /// The selected row's exact `metadata.name` — the other half. Trimmed
    /// natively; never a bare-name resolution across namespaces.
    pub name: String,
}

/// What the prepare read answers, typed, as its operation's completed
/// result. Every arm is a truthful end: nothing has been approved in any of
/// them. A `ready` review is only ever answered while this operation's
/// admission still stands — the page confirms it once, by its held
/// [`OpId`](crate::OpId), through the normal `op_execute`. The held plan is
/// [`PlanClass::Bounded`](apprafter_core::PlanClass::Bounded) WITH the
/// approval's own `requires_gesture`, so its `gesture` is `os`: the OS is
/// asked even when a store secret is offered — an approval is one user
/// decision, never a key-stroke.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "prepare",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
#[allow(clippy::large_enum_variant)]
pub enum MigrationApprovePrepared {
    /// The exact plan answered pending and its identity is holdable: the
    /// reviewed content is HELD in the operation manager — the whole typed
    /// detail beside the ordinary held plan view — and confirm runs it by
    /// its [`OpId`](crate::OpId) through the normal `op_execute`. The
    /// detail carries the reviewed `phase` verbatim (`pending-approval`),
    /// the trigger's `approvedSpecHash` when the plan stamps one, and
    /// nothing private: no uid, no resourceVersion, no managed fields.
    Ready {
        /// The plan's whole typed detail: the reviewed content this
        /// approval is about.
        detail: apprafter_core::migration::MigrationPlanDetail,
        /// What the page shows and confirms; the plan (and the held
        /// identity in its payload) stays in Rust.
        plan: PlanView,
    },
    /// The exact typed refusal the core prepare produced — verbatim
    /// (`missing`, `not_pending` with the observed phase or an explicit
    /// absence, `unholdable_identity`), never re-worded, no read invented
    /// for it. No op id: a refusal holds nothing runnable.
    Refused {
        /// The typed why.
        why: apprafter_core::migration::NoMigrationApproval,
    },
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{MigrationApproveForm, MigrationApprovePrepared};
    use apprafter_core::migration::NoMigrationApproval;

    /// The form every wire-shape assertion starts from: the selected target
    /// `prod`, the row `shop/shop-1`.
    fn form() -> MigrationApproveForm {
        MigrationApproveForm {
            target: "prod".into(),
            namespace: "shop".into(),
            name: "shop-1".into(),
        }
    }

    /// The form crosses camelCase with only the three choices — no spec, no
    /// phase, no hash, no uid, no resourceVersion, no patch or subresource
    /// has a field to arrive in.
    #[test]
    fn the_form_crosses_camel_case_with_only_the_three_choices() {
        let wire = serde_json::to_value(form()).unwrap();
        let keys: Vec<&str> = wire
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        assert_eq!(keys, ["name", "namespace", "target"], "{wire}");
    }

    /// Every choice is REQUIRED, and every unknown field is refused at the
    /// form boundary — an approval request cannot be widened past the three
    /// choices: no spec, no phase, no hash, no uid or resourceVersion, no
    /// patch, no subresource from the page.
    #[test]
    fn a_missing_choice_or_unknown_field_is_refused() {
        // No form object at all.
        assert!(serde_json::from_str::<MigrationApproveForm>(r#"{}"#).is_err());
        // Each choice missing in turn.
        for raw in [
            r#"{"target":"prod","namespace":"shop"}"#,
            r#"{"target":"prod","name":"shop-1"}"#,
            r#"{"namespace":"shop","name":"shop-1"}"#,
        ] {
            assert!(
                serde_json::from_str::<MigrationApproveForm>(raw).is_err(),
                "{raw}: every choice is required"
            );
        }
        // A null child is a refused argument, not an absent one.
        let raw = r#"{"target":"prod","namespace":null,"name":"shop-1"}"#;
        assert!(serde_json::from_str::<MigrationApproveForm>(raw).is_err());
        // A choice that is not a string is not the command's shape.
        let raw = r#"{"target":"prod","namespace":{"ns":"shop"},"name":"shop-1"}"#;
        assert!(serde_json::from_str::<MigrationApproveForm>(raw).is_err());
        // Smuggled write machinery is refused.
        for smuggled in [
            r#"{"target":"prod","namespace":"shop","name":"shop-1","phase":"approved"}"#,
            r#"{"target":"prod","namespace":"shop","name":"shop-1","spec":{}}"#,
            r#"{"target":"prod","namespace":"shop","name":"shop-1","uid":"u","resourceVersion":"42"}"#,
            r#"{"target":"prod","namespace":"shop","name":"shop-1","approvedSpecHash":"sha256:aaaa"}"#,
            r#"{"target":"prod","namespace":"shop","name":"shop-1","subresource":"status"}"#,
        ] {
            assert!(
                serde_json::from_str::<MigrationApproveForm>(smuggled).is_err(),
                "{smuggled}: an approval request cannot be widened"
            );
        }
        // Blank halves parse — they are the CORE's typed refusal
        // (`missing`), never a search or a default made here.
        let parsed: MigrationApproveForm =
            serde_json::from_str(r#"{"target":"prod","namespace":"   ","name":"shop-1"}"#).unwrap();
        assert_eq!(parsed.namespace, "   ");
        // The whole form, as it is meant to arrive.
        let parsed: MigrationApproveForm =
            serde_json::from_str(r#"{"target":"prod","namespace":"shop","name":"shop-1"}"#)
                .unwrap();
        assert_eq!(parsed, form());
    }

    /// The prepared arms carry their wire tags; a ready answer is the
    /// review's shape and nothing private; a refusal rides the core's typed
    /// why verbatim, the not-pending observation verbatim or explicitly
    /// absent.
    #[test]
    fn the_prepared_arms_have_their_tags_and_carry_nothing_private() {
        let ready = MigrationApprovePrepared::Ready {
            detail: apprafter_core::migration::MigrationPlanDetail {
                namespace: Some("shop".into()),
                name: Some("shop-1".into()),
                phase: Some("pending-approval".into()),
                ..Default::default()
            },
            plan: crate::ops::PlanView {
                op_id: crate::ops::OpId(9),
                class: apprafter_core::PlanClass::Bounded,
                title: "Approve migration plan 'shop-1' in 'shop'".into(),
                changes: vec![apprafter_core::PlannedChange {
                    kind: "MigrationPlan".into(),
                    object: "shop-1".into(),
                    action: apprafter_core::ChangeAction::Update,
                    detail: Some("records the approval on the plan's own status".into()),
                }],
                target: Some("prod".into()),
                expires_at_ms: 600_000,
                gesture: crate::ops::Gesture::Os,
            },
        };
        let wire = serde_json::to_value(&ready).unwrap();
        assert_eq!(wire["prepare"], json!("ready"), "{wire}");
        let plan = wire["plan"].as_object().expect("the plan view");
        assert!(plan.contains_key("opId") && plan.contains_key("changes"));
        // The approval's gesture is the OS's — kept even with a store
        // secret (the manager's own rule, pinned on the wire shape).
        assert_eq!(plan["gesture"], json!("os"));
        assert_eq!(wire["detail"]["phase"], json!("pending-approval"), "{wire}");
        let body = serde_json::to_string(&wire).unwrap();
        assert!(
            !body.contains("resourceVersion") && !body.contains("\"uid\""),
            "no held identity rides the answer: {body}"
        );

        let refused = MigrationApprovePrepared::Refused {
            why: NoMigrationApproval::Missing {
                namespace: "shop".into(),
                name: "shop-1".into(),
            },
        };
        assert_eq!(
            serde_json::to_value(&refused).unwrap(),
            json!({
                "prepare": "refused",
                "why": { "why": "missing", "namespace": "shop", "name": "shop-1" },
            }),
            "the typed refusal: the requested address, nothing about what answered"
        );

        let decided = MigrationApprovePrepared::Refused {
            why: NoMigrationApproval::NotPending {
                namespace: "shop".into(),
                name: "shop-1".into(),
                observed: Some("approved".into()),
            },
        };
        assert_eq!(
            serde_json::to_value(&decided).unwrap(),
            json!({
                "prepare": "refused",
                "why": {
                    "why": "not_pending",
                    "namespace": "shop",
                    "name": "shop-1",
                    "observed": "approved",
                },
            })
        );

        // A phase the object does not record: the observation OMITTED,
        // never null — the absence is the fact.
        let undecided = MigrationApprovePrepared::Refused {
            why: NoMigrationApproval::NotPending {
                namespace: "shop".into(),
                name: "shop-1".into(),
                observed: None,
            },
        };
        let wire = serde_json::to_value(&undecided).unwrap();
        assert!(
            !wire.to_string().contains("observed"),
            "an absent observation is omitted: {wire}"
        );
    }

    #[cfg(feature = "ts")]
    #[test]
    fn the_typescript_declarations_keep_the_tags_and_the_choices() {
        use ts_rs::TS;
        let cfg = ts_rs::Config::new().with_large_int("number");
        let form = MigrationApproveForm::decl(&cfg);
        for part in ["target: string", "namespace: string", "name: string"] {
            assert!(form.contains(part), "{part} missing from {form}");
        }
        let prepared = MigrationApprovePrepared::decl(&cfg);
        for part in [
            "\"prepare\": \"ready\"",
            "\"prepare\": \"refused\"",
            "detail: MigrationPlanDetail",
            "plan: PlanView",
            "why: NoMigrationApproval",
        ] {
            assert!(prepared.contains(part), "{part} missing from {prepared}");
        }
    }
}
