// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The Unpin wire (D.6, WI-1123): the choices the page fills and the typed
//! answer the prepare read completes with — the types only. The gates, the
//! plan hold, the confirmed run and the typed receipt stay in the native
//! shell (`desktop/src-tauri/src/target_ops/app_unpin.rs`); these
//! declarations are the contract both sides compile against.
//!
//! The wire carries nothing that could steer or widen a release: exactly the
//! explicitly selected target, the selected row's `metadata.name`, and the
//! REQUIRED workload the row's drill-in named (the presentation ask already
//! supplies one actual workload name — a placed sole choice included — so
//! there is deliberately no every-vs-one choice and no unnamed resolution
//! here). No namespace, no manager, no old pin, no annotations, no UID, no
//! resourceVersion, and no resolved mode is ever accepted from the page —
//! the whole validated payload is derived in Rust and in the core and bound
//! inside the core's `#[serde(skip)]` plan payload that never serialises; a
//! ready answer shows the review ([`PlanView`]) and nothing else. The
//! workload is REQUIRED, never defaulted, and refused at the argument
//! boundary (`deny_unknown_fields`): an omitted or null child is a refused
//! argument, and a blank one can never become a default selection — it
//! answers against the registration's own refs as typed and is the core
//! prepare's own typed refusal (`unknown_workload`), never a silent sole
//! pick.
//!
//! A no-op or a refusal publishes NO runnable plan: the measured
//! `already_unpinned` answer (the workload and namespace that were checked)
//! and every typed refusal complete the prepare read without holding one —
//! only a `ready` answer carries the held [`OpId`](crate::OpId) the page
//! confirms once, through the normal `op_execute`.

use serde::{Deserialize, Serialize};

use crate::ops::PlanView;

/// The form the Unpin confirmation is prepared from: exactly the three
/// user-facing choices, nothing else. Every unknown field is refused at the
/// argument boundary (`deny_unknown_fields`) — there is no widening a
/// release past what the page may ask.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AppUnpinForm {
    /// The explicitly selected target the release is prepared against.
    /// Resolved as [`apprafter_core::TargetRef::named`] — never the CLI's
    /// default, never substituted.
    pub target: String,
    /// The selected row's exact `metadata.name` — the one identity the core
    /// prepare GETs and re-verifies. Trimmed natively; a blank (or otherwise
    /// unnameable) value is the core prepare's own typed refusal
    /// (`NoUnpinPlan::InvalidName` / `Missing`), never a guess.
    pub registration: String,
    /// The workload whose image pin is released. REQUIRED, never defaulted:
    /// an omitted or null choice is a refused argument, and a blank one
    /// answers against the registration's own refs as typed — the core's
    /// typed refusal (`unknown_workload`), never a silently resolved sole
    /// pick. The page always sends the name the row's drill-in showed,
    /// including the placed sole choice.
    pub workload: String,
}

/// What the prepare read answers, typed, as its operation's completed
/// result. Every arm is a truthful end: nothing has been released in any of
/// them. A `ready` review is only ever answered while this operation's
/// admission still stands — the page confirms it once, by its held
/// [`OpId`](crate::OpId), through the normal `op_execute`. A release's plan
/// is [`PlanClass::Bounded`](apprafter_core::PlanClass::Bounded): ONE
/// identity-guarded sparse apply of empty annotations, so confirming it asks
/// NO destructive owner gesture (`PlanView::gesture` is `none`) — there is
/// deliberately no second lifecycle and no owner password for it.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "prepare",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum AppUnpinPrepared {
    /// The cluster's own answers held the reviewed release and the BOUNDED
    /// review is HELD in the operation manager: confirm runs it by its
    /// [`OpId`](crate::OpId) through the normal `op_execute`, and nothing
    /// about it is accepted again.
    Ready {
        /// What the page shows and confirms; the plan (and the held
        /// identities in its payload) stay in Rust.
        plan: PlanView,
    },
    /// The workload's CR was read and carries NO pin annotation — there is
    /// nothing to release, and NO plan exists to show. Carries the measured
    /// workload and namespace that were checked, so a caller words the no-op
    /// its own way; carries nothing else, because there is nothing else —
    /// and no op id, because nothing is runnable.
    AlreadyUnpinned {
        /// The workload whose CR was read.
        workload: String,
        /// The namespace it was read in.
        namespace: String,
    },
    /// The exact typed refusal the core prepare produced — verbatim
    /// (`invalid_name`, `missing`, `unknown_workload`, `duplicate_workload`,
    /// `ambiguous_workload`, `unplaceable_workload`, `not_synced`,
    /// `unholdable_identity`, `unreadable_pin`, `unresolvable_pin_ownership`,
    /// `git_owned_pin`, `foreign_pin_owner`, `co_owned_pin`, `unowned_pin`,
    /// `unproven_apply_ownership`, `unrelinquishable_pin`, `unusable_pin`,
    /// `extra_pin_manager_fields`), never re-worded, no read invented for
    /// it. No op id: a refusal holds nothing runnable.
    Refused {
        /// The typed why.
        why: apprafter_core::apps::unpin::NoUnpinPlan,
    },
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{AppUnpinForm, AppUnpinPrepared};

    /// The form every wire-shape assertion starts from: the selected target
    /// `prod`, the row `web-prod`, the workload whose drill-in named `jobs`.
    fn form() -> AppUnpinForm {
        AppUnpinForm {
            target: "prod".into(),
            registration: "web-prod".into(),
            workload: "jobs".into(),
        }
    }

    /// The form crosses camelCase with only the three choices — no namespace,
    /// no manager, no pin, no annotations, no identity, no mode has a field
    /// to arrive in.
    #[test]
    fn the_form_crosses_camel_case_with_only_the_three_choices() {
        let wire = serde_json::to_value(form()).unwrap();
        let keys: Vec<&str> = wire
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        assert_eq!(keys, ["registration", "target", "workload"], "{wire}");
    }

    /// The workload is REQUIRED: an omitted or null child is a refused
    /// argument — never a defaulted sole pick — and a blank one parses only
    /// to be the core prepare's own typed refusal, never a default made
    /// here. A form that is not the closed three-choice shape is refused.
    #[test]
    fn an_omitted_or_null_workload_is_refused_and_the_form_is_closed() {
        // No form object at all.
        assert!(serde_json::from_str::<AppUnpinForm>(r#"{}"#).is_err());
        // Missing choices.
        let raw = r#"{"target":"prod","registration":"web-prod"}"#;
        assert!(
            serde_json::from_str::<AppUnpinForm>(raw).is_err(),
            "an omitted workload is never a default selection"
        );
        let raw = r#"{"registration":"web-prod","workload":"jobs"}"#;
        assert!(serde_json::from_str::<AppUnpinForm>(raw).is_err());
        let raw = r#"{"target":"prod","workload":"jobs"}"#;
        assert!(serde_json::from_str::<AppUnpinForm>(raw).is_err());
        // A null child is a refused argument, not an absent one.
        let raw = r#"{"target":"prod","registration":"web-prod","workload":null}"#;
        assert!(serde_json::from_str::<AppUnpinForm>(raw).is_err());
        // A workload that is not a string is not the command's shape.
        let raw = r#"{"target":"prod","registration":"web-prod","workload":{"name":"jobs"}}"#;
        assert!(serde_json::from_str::<AppUnpinForm>(raw).is_err());
        // A blank child parses — it is the CORE's typed refusal
        // (`unknown_workload`), never a default made at this boundary.
        let parsed: AppUnpinForm =
            serde_json::from_str(r#"{"target":"prod","registration":"web-prod","workload":"   "}"#)
                .unwrap();
        assert_eq!(parsed.workload, "   ");
        // The whole form, as it is meant to arrive.
        let parsed: AppUnpinForm = serde_json::from_str(
            r#"{"target":"prod","registration":"web-prod","workload":"jobs"}"#,
        )
        .unwrap();
        assert_eq!(parsed, form());
    }

    /// Every unknown field is refused at the form boundary — a release
    /// request cannot be widened past the three choices: no namespace, no
    /// manager, no old pin, no annotations, no uid or resourceVersion, no
    /// resolved mode from the page.
    #[test]
    fn an_unknown_form_field_is_refused() {
        for smuggled in [
            r#"{"target":"prod","registration":"web-prod","workload":"jobs","namespace":"ns"}"#,
            r#"{"target":"prod","registration":"web-prod","workload":"jobs","manager":"argocd"}"#,
            r#"{"target":"prod","registration":"web-prod","workload":"jobs","pin":"repo@sha256:aaaa"}"#,
            r#"{"target":"prod","registration":"web-prod","workload":"jobs","annotations":{}}"#,
            r#"{"target":"prod","registration":"web-prod","workload":"jobs","uid":"u","resourceVersion":"42"}"#,
            r#"{"target":"prod","registration":"web-prod","workload":"jobs","mode":"sole"}"#,
        ] {
            assert!(
                serde_json::from_str::<AppUnpinForm>(smuggled).is_err(),
                "{smuggled}: a release request cannot be widened"
            );
        }
    }

    /// The prepared arms carry their wire tags; a ready answer is the
    /// review's shape and nothing private; the measured no-op carries the
    /// checked workload and namespace and nothing runnable; a refusal rides
    /// the core's typed why verbatim.
    #[test]
    fn the_prepared_arms_have_their_tags_and_carry_nothing_private() {
        use apprafter_core::apps::unpin::NoUnpinPlan;

        let ready = AppUnpinPrepared::Ready {
            plan: crate::ops::PlanView {
                op_id: crate::ops::OpId(9),
                class: apprafter_core::PlanClass::Bounded,
                title: "Un-pin workload 'jobs' of application 'web-prod'".into(),
                changes: vec![apprafter_core::PlannedChange {
                    kind: "Application".into(),
                    object: "jobs".into(),
                    action: apprafter_core::ChangeAction::Update,
                    detail: None,
                }],
                target: Some("prod".into()),
                expires_at_ms: 600_000,
                gesture: crate::ops::Gesture::None,
            },
        };
        let wire = serde_json::to_value(&ready).unwrap();
        assert_eq!(wire["prepare"], json!("ready"));
        let plan = wire["plan"].as_object().expect("the plan view");
        assert!(plan.contains_key("opId") && plan.contains_key("changes"));
        assert_eq!(plan["gesture"], json!("none"));
        let body = serde_json::to_string(&wire).unwrap();
        assert!(
            !body.contains("resourceVersion") && !body.contains("uid"),
            "no held identity rides the answer: {body}"
        );

        let unpinned = AppUnpinPrepared::AlreadyUnpinned {
            workload: "jobs".into(),
            namespace: "web-ns".into(),
        };
        assert_eq!(
            serde_json::to_value(&unpinned).unwrap(),
            json!({
                "prepare": "already_unpinned",
                "workload": "jobs",
                "namespace": "web-ns",
            }),
            "the measured no-op: the checked child and namespace, nothing runnable"
        );

        let refused = AppUnpinPrepared::Refused {
            why: NoUnpinPlan::Missing {
                selected: "web-prod".into(),
            },
        };
        assert_eq!(
            serde_json::to_value(&refused).unwrap(),
            json!({ "prepare": "refused", "why": { "why": "missing", "selected": "web-prod" } })
        );
    }

    #[cfg(feature = "ts")]
    #[test]
    fn the_typescript_declarations_keep_the_tags_and_the_choices() {
        use ts_rs::TS;
        let cfg = ts_rs::Config::new().with_large_int("number");
        let form = AppUnpinForm::decl(&cfg);
        for part in [
            "target: string",
            "registration: string",
            "workload: string",
        ] {
            assert!(form.contains(part), "{part} missing from {form}");
        }
        let prepared = AppUnpinPrepared::decl(&cfg);
        for part in [
            "\"prepare\": \"ready\"",
            "\"prepare\": \"already_unpinned\"",
            "\"prepare\": \"refused\"",
            "plan: PlanView",
            "workload: string",
            "namespace: string",
            "why: NoUnpinPlan",
        ] {
            assert!(prepared.contains(part), "{part} missing from {prepared}");
        }
    }
}
