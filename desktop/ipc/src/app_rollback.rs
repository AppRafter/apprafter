// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The Rollback wire (D.6, WI-1115): the choices the page fills and the typed
//! answer the prepare read completes with — the types only. The gates, the
//! plan hold, the confirmed run and the typed receipt stay in the native
//! shell (`desktop/src-tauri/src/target_ops/app_rollback.rs`); these
//! declarations are the contract both sides compile against, and the
//! TypeScript the export test writes is generated from exactly these items —
//! never guessed.
//!
//! The wire carries nothing that could steer or widen a rollback: exactly the
//! explicitly selected target, the selected row's `metadata.name`, and the
//! two REQUIRED closed choices — WHAT it covers (`scope`: the whole
//! registration's Git revision, or exactly one workload's image pin) and TO
//! WHERE (`destination`: the cluster's own previous, or an explicit revision
//! or digest). No namespace, no manager, no manifest, no UID, no
//! resourceVersion, no pin reference, and no resolved mode is ever accepted
//! from the page — the whole validated payload is derived in Rust from those
//! four choices and bound inside the core's `#[serde(skip)]` plan payload
//! that never serialises; a ready answer shows the review ([`PlanView`]) and
//! nothing else. Both choices are REQUIRED, never defaulted, and refused at
//! BOTH boundaries: the form's `deny_unknown_fields` closes the form, and
//! each choice's own strict parser closes its variants, so foreign data
//! cannot ride a `registration` choice (`workload` on it is refused) and
//! `workload` cannot arrive without its name.

use serde::{Deserialize, Serialize};

use crate::ops::PlanView;

/// The form the Rollback confirmation is prepared from: exactly the four
/// user-facing choices, nothing else. Every unknown field is refused at the
/// argument boundary (`deny_unknown_fields`) — there is no widening a
/// rollback past what the page may ask.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AppRollbackForm {
    /// The explicitly selected target the rollback is prepared against.
    /// Resolved as [`apprafter_core::TargetRef::named`] — never the CLI's
    /// default, never substituted.
    pub target: String,
    /// The selected row's exact `metadata.name` — the one identity the core
    /// prepare GETs and re-verifies. Trimmed natively; a blank (or otherwise
    /// unnameable) value is the core prepare's own typed refusal
    /// (`NoRollbackPlan::InvalidName` / `Missing`), never a guess.
    pub registration: String,
    /// What the rollback covers. REQUIRED, never defaulted: an omitted (or
    /// mistyped, or foreign-carrying) choice is a refused argument, never a
    /// silent whole-registration roll — the page always sends its choice
    /// explicitly.
    pub scope: AppRollbackScope,
    /// Where the rollback moves to. REQUIRED, never defaulted: an omitted
    /// choice is a refused argument, never a silent "previous" — the page
    /// always sends its choice explicitly.
    pub destination: AppRollbackDestination,
}

/// What the rollback covers, in the page's own words (ADR 0059): the whole
/// registration's Git revision, or exactly one workload's image pin. The
/// revision, digest, workload set and pin reference are never listed here —
/// the core derives them from the cluster's own answers; a resolved mode or
/// a pin reference supplied by the view has no field to arrive in.
///
/// The variant boundary is closed by the derived `deny_unknown_fields` over
/// STRUCT variants (this repo's pinned serde checks unknown keys on tagged
/// struct variants — the `Every {}` precedent): `registration` is an EMPTY
/// struct variant, so a `workload` riding it is refused, `workload` requires
/// exactly its `workload`, and the tag itself must be exactly `registration`
/// or `workload` — omitted or foreign data cannot widen a rollback.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(tag = "scope", rename_all = "snake_case", deny_unknown_fields)]
pub enum AppRollbackScope {
    /// The whole registration: ONE Git-revision patch of its
    /// `targetRevision`, and every workload it tracks re-renders with it —
    /// as known from the registration's OWN inventory, never a view list.
    Registration {},
    /// Exactly one workload's image pin, by its workload name. The name
    /// answers ONLY against the selected registration's own refs — it is
    /// never the registration itself, never another registration's
    /// workload, and never a way to address an arbitrary CR or namespace.
    Workload {
        /// The workload the row's drill-in named.
        workload: String,
    },
}

/// Where the rollback moves to, in the page's own words (ADR 0059): the
/// cluster's own previous choice, or an explicitly typed revision or digest.
/// The value is judged by the ONE shared classifier exactly as the CLI's
/// `--to` is — an explicitly blank value stays the CLI's own typed refusal,
/// never re-read as "previous".
///
/// The property the page fills is `destination`; the variant tag INSIDE it
/// is exactly `to` (`{destination:{to:"previous"}}` /
/// `{destination:{to:"explicit",value}}`) — the CLI's own flag's name, the
/// agreed wire shape. No alias: a `destination`-tagged object inside is an
/// unknown tag and is refused, like any foreign data.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(tag = "to", rename_all = "snake_case", deny_unknown_fields)]
pub enum AppRollbackDestination {
    /// The cluster's own previous: a retained digest wins when the workload
    /// records one, else the previous Git revision — derived by the core
    /// from the cluster's answers, never a caller-supplied value.
    Previous {},
    /// An explicit `--to`, exactly as typed: a Git revision patches the
    /// registration, a `sha256:…` digest pins the workload. Judged by the
    /// ONE shared classifier, byte for byte.
    Explicit {
        /// The revision or digest the page typed, as given.
        value: String,
    },
}

/// What the prepare read answers, typed, as its operation's completed
/// result. Both arms are truthful ends: nothing has been rolled back in
/// either, and a `Ready` review is only ever answered while this operation's
/// admission still stands — the page confirms it once, by its held
/// [`OpId`](crate::OpId), through the normal `op_execute`. A rollback's plan
/// is [`PlanClass::Bounded`](apprafter_core::PlanClass::Bounded): one
/// conditional patch or one pin apply, so confirming it asks NO destructive
/// owner gesture (`PlanView::gesture` is `none`) — there is deliberately no
/// second lifecycle and no owner password for it.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "prepare",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum AppRollbackPrepared {
    /// The cluster's own answers held the reviewed rollback and the BOUNDED
    /// review is HELD in the operation manager: confirm runs it by its
    /// [`OpId`](crate::OpId) through the normal `op_execute`, and nothing
    /// about it is accepted again.
    Ready {
        /// What the page shows and confirms; the plan (and the held
        /// identities in its payload) stay in Rust.
        plan: PlanView,
    },
    /// The exact typed refusal the core prepare produced — verbatim
    /// (`invalid_name`, `missing`, `unknown_workload`, `duplicate_workload`,
    /// `ambiguous_workload`, `unplaceable_workload`, `not_synced`,
    /// `unholdable_identity`, `widened_workload`, `no_op_revision`,
    /// `unresolvable_pin_ownership`, `git_owned_pin`, `foreign_pin_owner`,
    /// `no_op_pin`, `unusable_revision`), never re-worded, no read invented
    /// for it.
    Refused {
        /// The typed why.
        why: apprafter_core::apps::rollback::prepare::NoRollbackPlan,
    },
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{AppRollbackDestination, AppRollbackForm, AppRollbackPrepared, AppRollbackScope};

    /// The form every wire-shape assertion starts from: the selected target
    /// `prod`, the row `web-prod`, the one workload `jobs`, explicitly to
    /// revision `v1.2.2`.
    fn form() -> AppRollbackForm {
        AppRollbackForm {
            target: "prod".into(),
            registration: "web-prod".into(),
            scope: AppRollbackScope::Workload {
                workload: "jobs".into(),
            },
            destination: AppRollbackDestination::Explicit {
                value: "v1.2.2".into(),
            },
        }
    }

    /// The form crosses camelCase with only the four choices, and each
    /// choice crosses as its tagged object — `registration` and `previous`
    /// bare, `workload` with its name, `explicit` with its value.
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
            ["destination", "registration", "scope", "target"],
            "{wire}"
        );
        assert_eq!(
            wire["scope"],
            json!({ "scope": "workload", "workload": "jobs" }),
            "{wire}"
        );
        assert_eq!(
            wire["destination"],
            json!({ "to": "explicit", "value": "v1.2.2" }),
            "{wire}"
        );
        let mut whole = form();
        whole.scope = AppRollbackScope::Registration {};
        whole.destination = AppRollbackDestination::Previous {};
        let wire = serde_json::to_value(&whole).unwrap();
        assert_eq!(wire["scope"], json!({ "scope": "registration" }), "{wire}");
        assert_eq!(wire["destination"], json!({ "to": "previous" }), "{wire}");
    }

    /// Both choices are REQUIRED, and both variant boundaries are closed:
    /// an omitted choice, an unknown tag (the destination's inner tag is
    /// exactly `to` — no alias), a `workload` without its name, an
    /// `explicit` without its value, a `registration` carrying foreign
    /// data, a `previous` carrying foreign data, an unknown key inside a
    /// variant and a choice that is not even an object are all refused —
    /// omitted or foreign data cannot widen or steer a rollback.
    #[test]
    fn an_omitted_or_foreign_choice_is_refused_and_the_variants_refuse_foreign_data() {
        // An omitted choice is never a default — either one.
        let raw = r#"{"target":"prod","registration":"web-prod","destination":{"to":"previous"}}"#;
        assert!(
            serde_json::from_str::<AppRollbackForm>(raw).is_err(),
            "an omitted scope is never a default"
        );
        let raw = r#"{"target":"prod","registration":"web-prod","scope":{"scope":"registration"}}"#;
        assert!(
            serde_json::from_str::<AppRollbackForm>(raw).is_err(),
            "an omitted destination is never a silent previous"
        );
        // A choice that is not an object is not the command's shape.
        let raw = r#"{"target":"prod","registration":"web-prod","scope":"registration","destination":{"to":"previous"}}"#;
        assert!(serde_json::from_str::<AppRollbackForm>(raw).is_err());
        // The tags must be exactly the closed pairs.
        let raw = r#"{"target":"prod","registration":"web-prod","scope":{"scope":"every"},"destination":{"to":"previous"}}"#;
        assert!(serde_json::from_str::<AppRollbackForm>(raw).is_err());
        let raw = r#"{"target":"prod","registration":"web-prod","scope":{"scope":"registration"},"destination":{"to":"before"}}"#;
        assert!(serde_json::from_str::<AppRollbackForm>(raw).is_err());
        // The destination's inner tag is exactly `to`: the property's own
        // name inside is an unknown tag, never an alias.
        let raw = r#"{"target":"prod","registration":"web-prod","scope":{"scope":"registration"},"destination":{"destination":"previous"}}"#;
        assert!(
            serde_json::from_str::<AppRollbackForm>(raw).is_err(),
            "no alias: the inner tag is `to`, not `destination`"
        );
        // `workload` cannot arrive without its name; `explicit` without its value.
        let raw = r#"{"target":"prod","registration":"web-prod","scope":{"scope":"workload"},"destination":{"to":"previous"}}"#;
        assert!(serde_json::from_str::<AppRollbackForm>(raw).is_err());
        let raw = r#"{"target":"prod","registration":"web-prod","scope":{"scope":"registration"},"destination":{"to":"explicit"}}"#;
        assert!(serde_json::from_str::<AppRollbackForm>(raw).is_err());
        // The bare choices cannot carry foreign data.
        let raw = r#"{"target":"prod","registration":"web-prod","scope":{"scope":"registration","workload":"jobs"},"destination":{"to":"previous"}}"#;
        assert!(serde_json::from_str::<AppRollbackForm>(raw).is_err());
        let raw = r#"{"target":"prod","registration":"web-prod","scope":{"scope":"registration"},"destination":{"to":"previous","value":"v1"}}"#;
        assert!(serde_json::from_str::<AppRollbackForm>(raw).is_err());
        // No unknown key inside the carrying variants either.
        let raw = r#"{"target":"prod","registration":"web-prod","scope":{"scope":"workload","workload":"jobs","replicas":3},"destination":{"to":"previous"}}"#;
        assert!(serde_json::from_str::<AppRollbackForm>(raw).is_err());
        let raw = r#"{"target":"prod","registration":"web-prod","scope":{"scope":"registration"},"destination":{"to":"explicit","value":"v1.2.2","at":"now"}}"#;
        assert!(serde_json::from_str::<AppRollbackForm>(raw).is_err());
        // All four closed arms, accepted as they are meant to arrive.
        for raw in [
            r#"{"target":"prod","registration":"web-prod","scope":{"scope":"registration"},"destination":{"to":"previous"}}"#,
            r#"{"target":"prod","registration":"web-prod","scope":{"scope":"registration"},"destination":{"to":"explicit","value":"v1.2.2"}}"#,
            r#"{"target":"prod","registration":"web-prod","scope":{"scope":"workload","workload":"jobs"},"destination":{"to":"previous"}}"#,
            r#"{"target":"prod","registration":"web-prod","scope":{"scope":"workload","workload":"jobs"},"destination":{"to":"explicit","value":"v1.2.2"}}"#,
        ] {
            let parsed: AppRollbackForm = serde_json::from_str(raw).unwrap();
            assert_eq!(parsed.target, "prod", "{raw}");
        }
    }

    /// Every unknown field is refused at the form boundary — a rollback
    /// request cannot be widened past the four choices: no namespace, no
    /// manager, no manifest, no pin reference, no resolved mode, no
    /// identities from the page.
    #[test]
    fn an_unknown_form_field_is_refused() {
        for smuggled in [
            r#"{"target":"prod","registration":"web-prod","scope":{"scope":"registration"},"destination":{"to":"previous"},"namespace":"ns"}"#,
            r#"{"target":"prod","registration":"web-prod","scope":{"scope":"registration"},"destination":{"to":"previous"},"manager":"argocd"}"#,
            r#"{"target":"prod","registration":"web-prod","scope":{"scope":"registration"},"destination":{"to":"previous"},"manifest":{"a":1}}"#,
            r#"{"target":"prod","registration":"web-prod","scope":{"scope":"registration"},"destination":{"to":"previous"},"to":"v1"}"#,
            r#"{"target":"prod","registration":"web-prod","scope":{"scope":"registration"},"destination":{"to":"previous"},"workloads":["web"]}"#,
            r#"{"target":"prod","registration":"web-prod","scope":{"scope":"registration"},"destination":{"to":"previous"},"mode":"git"}"#,
        ] {
            assert!(
                serde_json::from_str::<AppRollbackForm>(smuggled).is_err(),
                "{smuggled}: a rollback request cannot be widened"
            );
        }
    }

    /// The prepared arms carry their wire tags; a ready answer is the
    /// review's shape and nothing private; a refusal rides the core's typed
    /// why verbatim.
    #[test]
    fn the_prepared_arms_have_their_tags_and_carry_nothing_private() {
        use apprafter_core::apps::rollback::prepare::NoRollbackPlan;

        let refused = AppRollbackPrepared::Refused {
            why: NoRollbackPlan::Missing {
                selected: "web-prod".into(),
            },
        };
        assert_eq!(
            serde_json::to_value(&refused).unwrap(),
            json!({ "prepare": "refused", "why": { "why": "missing", "selected": "web-prod" } })
        );
        use apprafter_core::{ChangeAction, PlanClass, PlannedChange};
        let ready = AppRollbackPrepared::Ready {
            plan: crate::ops::PlanView {
                op_id: crate::ops::OpId(9),
                class: PlanClass::Bounded,
                title: "Roll back application 'web-prod' to revision 'v1.2.2'".into(),
                changes: vec![PlannedChange {
                    kind: "ArgoApplication".into(),
                    object: "web-prod".into(),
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
        let form = AppRollbackForm::decl(&cfg);
        for part in [
            "target: string",
            "registration: string",
            "scope: AppRollbackScope",
            "destination: AppRollbackDestination",
        ] {
            assert!(form.contains(part), "{part} missing from {form}");
        }
        let scope = AppRollbackScope::decl(&cfg);
        for part in [
            "\"registration\"",
            "\"workload\"",
            "workload: string",
            "\"scope\"",
        ] {
            assert!(scope.contains(part), "{part} missing from {scope}");
        }
        let destination = AppRollbackDestination::decl(&cfg);
        for part in ["\"previous\"", "\"explicit\"", "value: string", "\"to\""] {
            assert!(
                destination.contains(part),
                "{part} missing from {destination}"
            );
        }
        let prepared = AppRollbackPrepared::decl(&cfg);
        for part in [
            "\"prepare\": \"ready\"",
            "\"prepare\": \"refused\"",
            "plan: PlanView",
            "why: NoRollbackPlan",
        ] {
            assert!(prepared.contains(part), "{part} missing from {prepared}");
        }
    }
}
