// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The Remove wire (D.6, WI-1099): the choices the page fills, the typed answer
//! the prepare read completes with — the types only. The gates, the plan hold,
//! the destructive gesture and the confirmed write stay in the native shell
//! (`desktop/src-tauri/src/target_ops/app_remove.rs`); these declarations are the
//! contract both sides compile against, and the TypeScript the export test writes
//! is generated from exactly these items — never guessed.
//!
//! The wire carries nothing that could steer a destructive write: exactly the
//! explicitly selected target, the selected row's `metadata.name`, the user's
//! single-vs-group choice and the retention choice. No group member array, no
//! UID, no resourceVersion, no finalizers, no patch or path, and no finished
//! plan is ever accepted from the page — the whole validated payload is bound in
//! Rust inside the core's `#[serde(skip)]` plan payload and never serialises;
//! a ready answer shows the review ([`PlanView`]) and nothing else.

use serde::{Deserialize, Serialize};

use crate::ops::PlanView;

/// The form the Remove confirmation is prepared from: exactly the four
/// user-facing choices, nothing else. Every unknown field is refused at the
/// argument boundary (`deny_unknown_fields`) — there is no widening a
/// destructive request past what the page may ask.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AppRemoveForm {
    /// The explicitly selected target the removal is prepared against.
    /// Resolved as [`apprafter_core::TargetRef::named`] — never the CLI's
    /// default, never substituted.
    pub target: String,
    /// The selected row's exact `metadata.name` — the one identity the core
    /// prepare GETs and re-verifies. Trimmed natively; a blank (or otherwise
    /// unnameable) value is the core prepare's own typed refusal
    /// (`NoRemovePlan::InvalidName` / `Missing`), never a guess.
    pub registration: String,
    /// Only the selected row, or the whole logical group the ROW belongs to.
    /// The group itself is never named here — the core derives it from the
    /// actual object's `apprafter.io/application` label; a group label
    /// supplied by the view has no field to arrive in.
    pub scope: AppRemoveScope,
    /// Retain (keep-data: the synced resources and their data stay) vs
    /// cascade (the reviewed registrations are deleted with their finalizers
    /// in place). REQUIRED, never defaulted: an omitted choice is a refused
    /// argument, not a silent cascade — the page (or the UI's own default)
    /// always sends its retention choice explicitly.
    pub keep_data: bool,
}

/// What "remove" covers, in the page's own words (ADR 0062 §Write surfaces):
/// the selected row alone, or the logical group derived from that row's
/// actual label. The choice is the page's; the group's identity is the
/// cluster's own answer, never this wire's.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum AppRemoveScope {
    /// Only the selected registration — one exact row.
    ThisRegistration,
    /// The row's whole logical group, derived and validated by the core
    /// prepare from the row's actual `apprafter.io/application` label.
    LogicalGroup,
}

/// What the prepare read answers, typed, as its operation's completed
/// result. Both arms are truthful ends: nothing has been removed in either,
/// and a `Ready` review is only ever answered while this operation's
/// admission still stands — the page confirms it once, by its held `OpId`,
/// through the normal `op_execute`, whose destructive gesture asks the OS
/// (or the store's secret) before anything runs.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "prepare",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum AppRemovePrepared {
    /// The cluster's own answers held the reviewed removal and the
    /// destructive review is HELD in the operation manager: confirm runs it
    /// by its [`OpId`](crate::OpId) through the normal `op_execute`, and
    /// nothing about it is accepted again.
    Ready {
        /// What the page shows and confirms; the plan (and the held
        /// identities in its payload) stay in Rust.
        plan: PlanView,
    },
    /// The exact typed refusal the core prepare produced — verbatim
    /// (`missing`, `invalid_name`, `unaddressable_group`,
    /// `group_disagrees`, `cross_scope_group`, `duplicate_member`,
    /// `foreign_finalizer`, `review_diverged`, `unholdable_identity`),
    /// never re-worded, no read invented for it.
    Refused {
        /// The typed why.
        why: apprafter_core::apps::remove::prepare::NoRemovePlan,
    },
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{AppRemoveForm, AppRemovePrepared, AppRemoveScope};

    /// The form every wire-shape assertion starts from.
    fn form() -> AppRemoveForm {
        AppRemoveForm {
            target: "prod".into(),
            registration: "web-prod".into(),
            scope: AppRemoveScope::ThisRegistration,
            keep_data: false,
        }
    }

    #[test]
    fn the_form_crosses_camel_case_with_only_the_four_choices() {
        let wire = serde_json::to_value(form()).unwrap();
        let keys: Vec<&str> = wire
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        assert_eq!(
            keys,
            ["keepData", "registration", "scope", "target"],
            "{wire}"
        );
        assert_eq!(wire["scope"], json!("this_registration"));
        assert_eq!(wire["keepData"], json!(false));
        let mut group = form();
        group.scope = AppRemoveScope::LogicalGroup;
        assert_eq!(
            serde_json::to_value(&group).unwrap()["scope"],
            json!("logical_group")
        );
    }

    /// The retention choice is EXPLICIT: an omitted `keepData` is a refused
    /// argument (never a silent cascade), and every unknown field is refused
    /// at the boundary — a destructive request cannot be widened past the
    /// four choices.
    #[test]
    fn an_omitted_keep_data_is_refused_and_an_unknown_field_is_refused() {
        let raw = r#"{"target":"prod","registration":"web-prod","scope":"logical_group"}"#;
        assert!(
            serde_json::from_str::<AppRemoveForm>(raw).is_err(),
            "an omitted keepData is never a silent default"
        );
        let raw = r#"{"target":"prod","registration":"web-prod","scope":"logical_group","keepData":false}"#;
        let parsed: AppRemoveForm = serde_json::from_str(raw).unwrap();
        assert_eq!(parsed.scope, AppRemoveScope::LogicalGroup);
        assert!(!parsed.keep_data);
        let smuggled = r#"{"target":"prod","registration":"web-prod","scope":"this_registration","keepData":false,"finalizers":[]}"#;
        assert!(serde_json::from_str::<AppRemoveForm>(smuggled).is_err());
        let smuggled = r#"{"target":"prod","registration":"web-prod","scope":"this_registration","keepData":false,"registrations":[{"name":"x"}]}"#;
        assert!(serde_json::from_str::<AppRemoveForm>(smuggled).is_err());
    }

    /// The prepared arms carry their wire tags, and a ready answer shows the
    /// review's shape and nothing private.
    #[test]
    fn the_prepared_arms_have_their_tags_and_a_ready_answer_is_the_review_only() {
        let refused = AppRemovePrepared::Refused {
            why: apprafter_core::apps::remove::prepare::NoRemovePlan::Missing {
                selected: "web-prod".into(),
            },
        };
        assert_eq!(
            serde_json::to_value(&refused).unwrap(),
            json!({ "prepare": "refused", "why": { "why": "missing", "selected": "web-prod" } })
        );
        use apprafter_core::{ChangeAction, PlanClass, PlannedChange};
        let ready = AppRemovePrepared::Ready {
            plan: crate::ops::PlanView {
                op_id: crate::ops::OpId(9),
                class: PlanClass::Destructive,
                title: "Remove application 'web-prod'".into(),
                changes: vec![PlannedChange {
                    kind: "Application".into(),
                    object: "web-prod".into(),
                    action: ChangeAction::Delete,
                    detail: None,
                }],
                target: Some("prod".into()),
                expires_at_ms: 600_000,
                gesture: crate::ops::Gesture::Os,
            },
        };
        let wire = serde_json::to_value(&ready).unwrap();
        assert_eq!(wire["prepare"], json!("ready"));
        let plan = wire["plan"].as_object().expect("the plan view");
        assert!(plan.contains_key("opId") && plan.contains_key("changes"));
        let body = serde_json::to_string(&wire).unwrap();
        assert!(
            !body.contains("resourceVersion") && !body.contains("uid"),
            "no held identity rides the answer: {body}"
        );
    }

    #[cfg(feature = "ts")]
    #[test]
    fn the_typescript_declarations_keep_the_tags_and_the_choices() {
        use ts_rs::TS;
        let cfg = ts_rs::Config::new().with_large_int("number");
        let form = AppRemoveForm::decl(&cfg);
        for part in [
            "target: string",
            "registration: string",
            "scope: AppRemoveScope",
            "keepData",
        ] {
            assert!(form.contains(part), "{part} missing from {form}");
        }
        let scope = AppRemoveScope::decl(&cfg);
        for part in ["\"this_registration\"", "\"logical_group\""] {
            assert!(scope.contains(part), "{part} missing from {scope}");
        }
        let prepared = AppRemovePrepared::decl(&cfg);
        for part in [
            "\"prepare\": \"ready\"",
            "\"prepare\": \"refused\"",
            "plan: PlanView",
            "why: NoRemovePlan",
        ] {
            assert!(prepared.contains(part), "{part} missing from {prepared}");
        }
    }
}
