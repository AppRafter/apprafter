// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The Restart wire (D.6, WI-1106): the choices the page fills and the typed
//! answer the prepare read completes with — the types only. The gates, the
//! plan hold, the confirmed roll and the typed receipts stay in the native
//! shell (`desktop/src-tauri/src/target_ops/app_restart.rs`); these
//! declarations are the contract both sides compile against, and the
//! TypeScript the export test writes is generated from exactly these items —
//! never guessed.
//!
//! The wire carries nothing that could steer or widen a restart: exactly the
//! explicitly selected target, the selected row's `metadata.name`, and the
//! REQUIRED every-vs-one workload choice. No namespace, no manifest, no
//! timestamp, no workload identity array, no replica count, and no finished
//! plan is ever accepted from the page — the whole validated payload is bound
//! in Rust inside the core's `#[serde(skip)]` plan payload and never
//! serialises; a ready answer shows the review ([`PlanView`]) and nothing
//! else. The scope is refused if omitted, and refused at BOTH boundaries:
//! the form's `deny_unknown_fields` closes the form, and the scope's own
//! strict parser closes the variant, so foreign data cannot ride a `every`
//! choice (`workload` on `every` is refused) and `one` cannot arrive
//! without its workload.

use serde::{Deserialize, Serialize};

use crate::ops::PlanView;

/// The form the Restart confirmation is prepared from: exactly the three
/// user-facing choices, nothing else. Every unknown field is refused at the
/// argument boundary (`deny_unknown_fields`) — there is no widening a
/// restart past what the page may ask.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AppRestartForm {
    /// The explicitly selected target the restart is prepared against.
    /// Resolved as [`apprafter_core::TargetRef::named`] — never the CLI's
    /// default, never substituted.
    pub target: String,
    /// The selected row's exact `metadata.name` — the one identity the core
    /// prepare GETs and re-verifies. Trimmed natively; a blank (or otherwise
    /// unnameable) value is the core prepare's own typed refusal
    /// (`NoRestartPlan::InvalidName` / `Missing`), never a guess.
    pub registration: String,
    /// What the restart covers. REQUIRED, never defaulted: an omitted (or
    /// mistyped, or foreign-carrying) choice is a refused argument, never a
    /// silent every-workload roll — the page always sends its choice
    /// explicitly.
    pub scope: AppRestartScope,
}

/// What "restart" covers, in the page's own words (ADR 0064): every
/// `apprafter.io` workload the selected registration tracks, or exactly one
/// of them. The set itself is never listed here — the core derives it from
/// the registration's own `status.resources[]`; a workload array supplied by
/// the view has no field to arrive in.
///
/// The variant boundary is closed by the derived `deny_unknown_fields` over
/// STRUCT variants (this repo's pinned serde checks unknown keys on tagged
/// struct variants): `every` is an EMPTY struct variant, so a `workload`
/// riding it is refused, `one` requires exactly its `workload`, and the tag
/// itself must be exactly `every` or `one` — omitted or foreign data cannot
/// widen a restart.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(tag = "scope", rename_all = "snake_case", deny_unknown_fields)]
pub enum AppRestartScope {
    /// Every workload the registration tracks as an `apprafter.io`
    /// Application — the core resolves them from the registration's OWN
    /// refs, never from a view-supplied list.
    Every {},
    /// Exactly one workload, by its workload name. The name answers ONLY
    /// against the selected registration's own refs — it is never the
    /// registration itself, never another registration's workload, and
    /// never a way to address an arbitrary Deployment or namespace.
    One {
        /// The workload the row's drill-in named.
        workload: String,
    },
}

/// What the prepare read answers, typed, as its operation's completed
/// result. Both arms are truthful ends: nothing has been rolled in either,
/// and a `Ready` review is only ever answered while this operation's
/// admission still stands — the page confirms it once, by its held `OpId`,
/// through the normal `op_execute`. A restart's plan is
/// [`PlanClass::Bounded`](apprafter_core::PlanClass::Bounded): it replaces
/// pods and loses nothing, so confirming it asks NO destructive owner
/// gesture (`PlanView::gesture` is `none`) — there is deliberately no
/// second lifecycle and no owner password for it.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "prepare",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum AppRestartPrepared {
    /// The cluster's own answers held the reviewed restart and the BOUNDED
    /// review is HELD in the operation manager: confirm runs it by its
    /// [`OpId`](crate::OpId) through the normal `op_execute`, and nothing
    /// about it is accepted again.
    Ready {
        /// What the page shows and confirms; the plan (and the held
        /// identities in its payload) stay in Rust.
        plan: PlanView,
    },
    /// The exact typed refusal the core prepare produced — verbatim
    /// (`missing`, `invalid_name`, `no_observed_inventory`,
    /// `raw_workloads`, `unknown_workload`, `unplaceable_workload`,
    /// `duplicate_workload`, `missing_deployment`, `unholdable_identity`,
    /// `nothing_to_replace`), never re-worded, no read invented for it.
    Refused {
        /// The typed why.
        why: apprafter_core::apps::restart::prepare::NoRestartPlan,
    },
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{AppRestartForm, AppRestartPrepared, AppRestartScope};

    /// The form every wire-shape assertion starts from: the selected target
    /// `prod`, the row `web-prod`, exactly the one workload `jobs`.
    fn form() -> AppRestartForm {
        AppRestartForm {
            target: "prod".into(),
            registration: "web-prod".into(),
            scope: AppRestartScope::One {
                workload: "jobs".into(),
            },
        }
    }

    /// The form crosses camelCase with only the three choices, and the
    /// scope crosses as its tagged object — `every` bare, `one` with its
    /// workload and nothing else.
    #[test]
    fn the_form_crosses_camel_case_with_only_the_three_choices() {
        let wire = serde_json::to_value(form()).unwrap();
        let keys: Vec<&str> = wire
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        assert_eq!(keys, ["registration", "scope", "target"], "{wire}");
        assert_eq!(
            wire["scope"],
            json!({ "scope": "one", "workload": "jobs" }),
            "{wire}"
        );
        let mut every = form();
        every.scope = AppRestartScope::Every {};
        assert_eq!(
            serde_json::to_value(&every).unwrap()["scope"],
            json!({ "scope": "every" }),
            "{wire}"
        );
    }

    /// The scope is REQUIRED, and the variant boundary is closed: an
    /// omitted choice, an unknown tag, a `one` without its workload, a
    /// `every` with foreign data, an unknown form field and a scope that is
    /// not even an object are all refused — omitted or foreign data cannot
    /// widen a restart into a silent every-workload roll.
    #[test]
    fn an_omitted_or_foreign_scope_is_refused_and_the_variant_refuses_its_foreign_data() {
        // An omitted choice is never a silent default.
        let raw = r#"{"target":"prod","registration":"web-prod"}"#;
        assert!(
            serde_json::from_str::<AppRestartForm>(raw).is_err(),
            "an omitted scope is never a default"
        );
        // A scope that is not an object is not the command's shape.
        let raw = r#"{"target":"prod","registration":"web-prod","scope":"every"}"#;
        assert!(serde_json::from_str::<AppRestartForm>(raw).is_err());
        // The tag must be exactly the closed pair.
        let raw = r#"{"target":"prod","registration":"web-prod","scope":{"scope":"some"}}"#;
        assert!(serde_json::from_str::<AppRestartForm>(raw).is_err());
        // `one` cannot arrive without its workload.
        let raw = r#"{"target":"prod","registration":"web-prod","scope":{"scope":"one"}}"#;
        assert!(serde_json::from_str::<AppRestartForm>(raw).is_err());
        // `every` cannot carry foreign data.
        let raw = r#"{"target":"prod","registration":"web-prod","scope":{"scope":"every","workload":"jobs"}}"#;
        assert!(serde_json::from_str::<AppRestartForm>(raw).is_err());
        // No unknown key inside the variant either.
        let raw = r#"{"target":"prod","registration":"web-prod","scope":{"scope":"one","workload":"jobs","replicas":3}}"#;
        assert!(serde_json::from_str::<AppRestartForm>(raw).is_err());
        // Both closed arms, accepted as they are meant to arrive.
        let parsed: AppRestartForm = serde_json::from_str(
            r#"{"target":"prod","registration":"web-prod","scope":{"scope":"every"}}"#,
        )
        .unwrap();
        assert_eq!(parsed.scope, AppRestartScope::Every {});
        let parsed: AppRestartForm =
            serde_json::from_str(r#"{"target":"prod","registration":"web-prod","scope":{"scope":"one","workload":"jobs"}}"#)
                .unwrap();
        assert_eq!(
            parsed.scope,
            AppRestartScope::One {
                workload: "jobs".into()
            }
        );
    }

    /// Every unknown field is refused at the form boundary — a restart
    /// request cannot be widened past the three choices: no namespace, no
    /// manifest, no timestamp, no identities, no replica counts from the
    /// page.
    #[test]
    fn an_unknown_form_field_is_refused() {
        for smuggled in [
            r#"{"target":"prod","registration":"web-prod","scope":{"scope":"every"},"namespace":"ns"}"#,
            r#"{"target":"prod","registration":"web-prod","scope":{"scope":"every"},"manifest":{"a":1}}"#,
            r#"{"target":"prod","registration":"web-prod","scope":{"scope":"every"},"restartedAt":"now"}"#,
            r#"{"target":"prod","registration":"web-prod","scope":{"scope":"every"},"workloads":["web"]}"#,
            r#"{"target":"prod","registration":"web-prod","scope":{"scope":"every"},"replicas":2}"#,
        ] {
            assert!(
                serde_json::from_str::<AppRestartForm>(smuggled).is_err(),
                "{smuggled}: a restart request cannot be widened"
            );
        }
    }

    /// The prepared arms carry their wire tags; a ready answer is the
    /// review's shape and nothing private; a refusal rides the core's typed
    /// why verbatim, `nothing_to_replace` included with its refused review.
    #[test]
    fn the_prepared_arms_have_their_tags_and_carry_nothing_private() {
        use apprafter_core::apps::restart::prepare::NoRestartPlan;
        use apprafter_core::apps::restart::{RestartReview, WorkloadRestart};

        let refused = AppRestartPrepared::Refused {
            why: NoRestartPlan::Missing {
                selected: "web-prod".into(),
            },
        };
        assert_eq!(
            serde_json::to_value(&refused).unwrap(),
            json!({ "prepare": "refused", "why": { "why": "missing", "selected": "web-prod" } })
        );
        // The WI-1102 refusal arm, verbatim: idle causes and live siblings.
        let idle = WorkloadRestart {
            name: "web".into(),
            namespace: "web-ns".into(),
            replicas: 0,
            paused_on: None,
            pre_restore_replicas: None,
        };
        let nothing = AppRestartPrepared::Refused {
            why: NoRestartPlan::NothingToReplace {
                review: RestartReview::Refused {
                    application: "web-prod".into(),
                    idle: vec![idle.clone()],
                    live: Vec::new(),
                },
            },
        };
        let wire = serde_json::to_value(&nothing).unwrap();
        assert_eq!(wire["why"]["why"], json!("nothing_to_replace"), "{wire}");
        assert_eq!(wire["why"]["review"]["review"], json!("refused"), "{wire}");
        assert_eq!(wire["why"]["review"]["idle"][0]["replicas"], json!(0));
        use apprafter_core::{ChangeAction, PlanClass, PlannedChange};
        let ready = AppRestartPrepared::Ready {
            plan: crate::ops::PlanView {
                op_id: crate::ops::OpId(9),
                class: PlanClass::Bounded,
                title: "Restart application 'web-prod'".into(),
                changes: vec![PlannedChange {
                    kind: "Deployment".into(),
                    object: "web".into(),
                    action: ChangeAction::Update,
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
    }

    #[cfg(feature = "ts")]
    #[test]
    fn the_typescript_declarations_keep_the_tags_and_the_choices() {
        use ts_rs::TS;
        let cfg = ts_rs::Config::new().with_large_int("number");
        let form = AppRestartForm::decl(&cfg);
        for part in [
            "target: string",
            "registration: string",
            "scope: AppRestartScope",
        ] {
            assert!(form.contains(part), "{part} missing from {form}");
        }
        let scope = AppRestartScope::decl(&cfg);
        for part in ["\"every\"", "\"one\"", "workload: string", "\"scope\""] {
            assert!(scope.contains(part), "{part} missing from {scope}");
        }
        let prepared = AppRestartPrepared::decl(&cfg);
        for part in [
            "\"prepare\": \"ready\"",
            "\"prepare\": \"refused\"",
            "plan: PlanView",
            "why: NoRestartPlan",
        ] {
            assert!(prepared.contains(part), "{part} missing from {prepared}");
        }
    }
}
