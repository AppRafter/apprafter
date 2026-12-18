// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! `app remove`'s shared selection and destructive review (D.6, WI-1094,
//! ADR 0062 §Write surfaces) — the pure half of the remove flow, moved beside
//! the other app projections so the CLI and Desktop select and review a
//! removal from ONE rule, never a second one.
//!
//! What moved here from `platform-cli`'s `commands::app` (unchanged in
//! meaning): the no-`--env` logical-group selection (`plan_remove`) with its
//! two invariants — the pre-2.9 bare-name fallback, and a single match
//! addressed by its own `metadata.name` — and the `--env` exact-registration
//! derivation, which is [`register::argo_application_name`]'s, so the verb
//! that removes a registration derives its name exactly as the verb that
//! created it. What deliberately did NOT move: every WORD. The CLI's prompts,
//! the batch preamble, the success lines and the error-path resolution (a
//! missing registration resolved as a workload, with its refusal) stay the
//! CLI's own; the review this module builds is the typed facts those words
//! are already true of, and the facts a Desktop words its own way (the
//! roll-up's rule B5). Nothing here prints, spawns, or issues a Kubernetes
//! write.
//!
//! The review is [`PlanClass::Destructive`] and pure: it carries the selected
//! target, the full reviewed set (every registration the scope answers, each
//! with its environment and its discovered workloads — or an explicit
//! UNKNOWN inventory when `status.resources` is absent, null, or not an
//! array, never a zero that reads as "nothing at risk"), and the exact
//! keep-data consequence — the two cleanup outcomes: `--keep-data` retains
//! the synced resources (the cascade finalizer is stripped before the
//! delete), a plain remove REQUESTS Argo CD's ordinary cascading cleanup of
//! them. The request is not a report: nothing here asserts the workloads
//! are already or necessarily gone. NEITHER outcome promises anything about
//! PVCs: what a cascade does beyond the synced resources is a cluster fact
//! this review has no evidence of, so it claims neither "all deleted" nor
//! "all retained". The payload is `()` — this slice executes nothing; the
//! next slice owns the stale-identity checks and the execution.
//!
//! A review serialises names, labels and workload facts only — no raw
//! cluster JSON, no repo URL, no credential — so putting one on the IPC puts
//! nothing secret-bearing on it.

use serde::Serialize;
use serde_json::Value;

use super::{deployment_environment, register, workload_refs};
use crate::op::{ChangeAction, Plan, PlanClass, PlannedChange};

/// The read-only prepare (WI-1096): this review connected to a real
/// [`crate::kube::Kube`] read on one named target — the exact visible read,
/// the chosen scope resolved against the actual object, every member held
/// whole (name/UID/resourceVersion/finalizers) in a private payload, and the
/// CLI's data-consequence reads under cascade. Only reads; the public door
/// is [`crate::cluster::ClusterAccess::app_remove_prepare`].
pub mod prepare;

/// The confirmed execute (WI-1097): the accepted prepare's ready plan, carried
/// out only on its original named target over the identity-conditional
/// transport ([`crate::kube::remove::KubeRemove`]), with the reviewed set
/// freshly re-verified before the first write and a typed per-registration
/// receipt for every outcome. The public door is
/// [`crate::cluster::ClusterAccess::app_remove_execute`].
pub mod execute;

/// The row kind for one reviewed registration — the same noun
/// `apps::register`'s review uses, one name for the same object across both
/// reviews.
const REGISTRATION_KIND: &str = "ArgoApplication";

/// The row kind for the cleanup consequence — the synced resources whose fate
/// the keep-data choice decides, not an object the delete addresses directly.
const SYNCED_RESOURCES_KIND: &str = "SyncedResources";

/// What a remove deletes, once selected — the CLI's `RemovePlan`, moved here
/// unchanged in shape so both clients make the identical decision for the
/// same inputs (WI-1094).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub enum RemoveSelection {
    /// Delete exactly this one Argo CD Application, addressed by its OWN
    /// `metadata.name` — `<logical>-<env>` for a per-environment deploy, or
    /// the bare logical name on the pre-2.9 fallback. Never the logical name
    /// for a labelled object: deleting `<logical>` would target an
    /// Application that does not exist.
    Single(String),
    /// Delete every one of these, behind ONE confirmation, in the order the
    /// selector listed them (cluster list order). A count is not consent —
    /// each client's rendering names every one.
    Batch(Vec<String>),
}

/// Pure — what `app remove <logical> --env <env>` targets (ADR 0044): exactly
/// ONE registration, addressed by the shared registration naming rule
/// ([`register::argo_application_name`]) — `<logical>-<env>`. The derivation
/// is the same one `app add` registered under, so the verb that tears a
/// registration down names it exactly as the verb that created it. It is a
/// derivation, never an inference: no workload name and no hyphen split of
/// anything produces a target here, and the caller's pre-flight read still
/// confirms an object exists under the name before anything is deleted.
pub fn select_exact(logical: &str, env: &str) -> RemoveSelection {
    RemoveSelection::Single(register::argo_application_name(logical, Some(env)))
}

/// Pure — what `app remove <name>` (no `--env`) deletes once the logical-app
/// label selector (`apprafter.io/application=<name>`) has been read: the
/// CLI's `plan_remove`, moved here unchanged in meaning (WI-1094).
///
/// INVARIANTS (the CLI's, preserved verbatim):
///
/// - an EMPTY selector result falls back to the bare logical name — a pre-2.9
///   app carries no `apprafter.io/application` label, so "the selector
///   matched nothing" must not be read as "there is nothing to delete";
/// - a single match uses that object's OWN `metadata.name` (which may be
///   `<name>-<env>`), never the logical name, or the delete would target a
///   non-existent Application;
/// - several matches become a batch of every name, in cluster list order; an
///   entry without a `metadata.name` is skipped, never deleted blind;
/// - a workload name is never consulted. Selection matches the LABEL or the
///   caller's string exactly — the rule that a workload name alone never
///   authorizes deleting the registration that deploys it (ADR 0062
///   §Addressing), and no hyphen is ever split to widen a match: removing
///   `web-prod` does not inherit the `web` group, and removing `api` does not
///   adopt the registration that deploys the workload `api`.
pub fn select_logical_group(name: &str, grouped: &[Value]) -> RemoveSelection {
    if grouped.len() <= 1 {
        return RemoveSelection::Single(
            grouped
                .first()
                .and_then(|a| a.pointer("/metadata/name").and_then(Value::as_str))
                .map(String::from)
                .unwrap_or_else(|| name.to_string()),
        );
    }
    RemoveSelection::Batch(
        grouped
            .iter()
            .filter_map(|a| {
                a.pointer("/metadata/name")
                    .and_then(Value::as_str)
                    .map(String::from)
            })
            .collect(),
    )
}

/// The scope a remove was asked for (ADR 0062 §Write surfaces): ONE exact
/// registration (`--env`, or Desktop's selected row), or the WHOLE logical
/// group (no `--env`). The selected string is carried exactly as the caller
/// gave it; the review resolves it against the known facts by the label or
/// the exact `metadata.name` ONLY — never by a workload name, never by a
/// hyphen split.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "scope", rename_all = "snake_case")]
pub enum RemoveScope {
    /// One exact registration, named by its Argo CD `metadata.name`.
    ExactRegistration {
        /// The exact registration name.
        registration: String,
    },
    /// Every registration carrying the logical application label
    /// `apprafter.io/application=<application>`; when the label matches
    /// NOTHING, the SAME string may still address a pre-2.9 registration by
    /// its own `metadata.name` — but only one that is ACTUALLY UNLABELLED
    /// (the fallback [`select_logical_group`] keeps): a same-named object
    /// labelled into another group is not a legacy registration and is
    /// never adopted. A group the label DID match is answered by its named
    /// rows alone; malformed rows are skipped without substituting another
    /// object.
    LogicalGroup {
        /// The logical application name.
        application: String,
    },
}

/// What the review found: the destructive plan, or no target at all.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "review", rename_all = "snake_case")]
pub enum RemoveReview {
    /// The scope answered the known facts: the plan to confirm. Class
    /// [`PlanClass::Destructive`] — one `Delete` row per reviewed
    /// registration (its environment and workload inventory in the detail),
    /// the cleanup consequence last. The payload is `()`: this slice
    /// executes nothing.
    Planned {
        /// The plan.
        plan: Plan<()>,
    },
    /// Nothing in the known facts answers the scope with a NAMEABLE target:
    /// no plan, no rows, and NOTHING authorized. This is the arm a workload
    /// name lands in — a string that names no registration by label or
    /// exact `metadata.name` never resolves to the registration that
    /// deploys it (ADR 0062 §Addressing: a workload name alone never
    /// authorizes deleting its registration) — and the arm a matched-but-
    /// malformed group lands in: the label answered, but with no rows a
    /// delete could name, so no OTHER object is substituted. The caller
    /// words the miss its own way.
    NoTarget {
        /// The string the caller selected, as given.
        selected: String,
        /// The scope that matched nothing.
        scope: RemoveScope,
    },
}

/// Pure — the destructive review of one remove (WI-1094): the explicit
/// selected target, the chosen scope ([`RemoveScope`]) and the KNOWN
/// registration facts, into the typed preview both clients confirm from. No
/// IO, no clock, no write — the caller's own pre-flight read supplied the
/// facts, and each client words the rendering itself.
///
/// The reviewed set is the scope's answer against those facts: an exact
/// scope is the ONE registration whose `metadata.name` IS the selected
/// string (a name that matches nothing stays nothing — no suffix split, no
/// unfiltered fallback); a group scope is every registration the logical
/// label answers, in the order the facts list them, entries without a
/// `metadata.name` skipped (never deleted blind) — and when the label
/// matches nothing at all, the single ACTUALLY UNLABELLED registration
/// named exactly, the pre-2.9 fallback [`select_logical_group`] keeps. A
/// same-named object labelled into another group is never adopted by the
/// fallback, and matched-but-malformed rows never push the review onto
/// another object. A scope that answers NOTHING nameable is
/// [`RemoveReview::NoTarget`].
pub fn destructive_review(
    selected: &str,
    scope: &RemoveScope,
    known: &[Value],
    keep_data: bool,
) -> RemoveReview {
    let reviewed: Vec<&Value> = match scope {
        RemoveScope::ExactRegistration { registration } => known
            .iter()
            .filter(|app| registration_name(app) == Some(registration.as_str()))
            .collect(),
        RemoveScope::LogicalGroup { application } => {
            // The label answered: every row carrying it, in list order.
            let matched: Vec<&Value> = known
                .iter()
                .filter(|app| logical_application(app) == Some(application.as_str()))
                .collect();
            if matched.is_empty() {
                // The pre-2.9 fallback, as in [`select_logical_group`]: the
                // label matched NOTHING, so the typed string may address an
                // ACTUALLY UNLABELLED registration by its own exact name.
                // An object that shares the name but carries a DIFFERENT
                // logical label is not a legacy registration — it belongs
                // to another group and is never adopted here.
                known
                    .iter()
                    .filter(|app| logical_application(app).is_none())
                    .filter(|app| registration_name(app) == Some(application.as_str()))
                    .collect()
            } else {
                // The group WAS matched: its NAMED rows are the reviewed
                // set, nameless ones skipped (never deleted blind). A
                // matched-but-malformed row must not push the review onto
                // ANOTHER object — substituting whatever happens to share
                // the name would review (and invite deleting) something
                // the scope never answered — so an empty named set stays
                // empty, and the caller sees [`RemoveReview::NoTarget`].
                matched
                    .into_iter()
                    .filter(|app| registration_name(app).is_some())
                    .collect()
            }
        }
    };
    if reviewed.is_empty() {
        return RemoveReview::NoTarget {
            selected: selected.to_string(),
            scope: scope.clone(),
        };
    }
    let mut changes: Vec<PlannedChange> = reviewed
        .iter()
        .map(|app| PlannedChange {
            kind: REGISTRATION_KIND.to_string(),
            object: registration_name(app).unwrap_or_default().to_string(),
            action: ChangeAction::Delete,
            detail: Some(registration_detail(app)),
        })
        .collect();
    let title = review_title(scope, changes.len());
    changes.push(cleanup_change(selected, keep_data));
    RemoveReview::Planned {
        plan: Plan {
            class: PlanClass::Destructive,
            title,
            changes,
            payload: (),
        },
    }
}

/// `/metadata/name`, or nothing — an entry without one is never deleted
/// blind, the selection's own skip rule.
fn registration_name(app: &Value) -> Option<&str> {
    app.pointer("/metadata/name").and_then(Value::as_str)
}

/// The logical application label (`apprafter.io/application`), or nothing —
/// a pre-2.9 registration has none and is addressed by name only.
fn logical_application(app: &Value) -> Option<&str> {
    app.pointer("/metadata/labels/apprafter.io~1application")
        .and_then(Value::as_str)
}

/// One reviewed registration's inventory, as the row's detail: the
/// environment when the registration declares one, then the workload facts —
/// the discovered workloads with their namespaces (a workload whose
/// namespace cannot be resolved is still listed, without one, never under a
/// guessed namespace), an explicit "tracks no workloads" only when the
/// synced list is a GENUINE empty array — a real look that found nothing —
/// or an explicit UNKNOWN when `status.resources` is absent, null, or not
/// an array. Unmeasured is never rendered as zero, and never explained by a
/// guessed why: the review does not know whether the registration is new,
/// unsynced, or the answer is malformed, and says only that the inventory
/// is not known — because on a destructive preview an inventory that
/// silently reads as empty reads as "no data at risk".
fn registration_detail(app: &Value) -> String {
    let mut parts: Vec<String> = Vec::new();
    if let Some(env) = deployment_environment(app) {
        parts.push(format!("env: {env}"));
    }
    match app.pointer("/status/resources") {
        // MEASURED: a genuine array, possibly empty — a real look that
        // found nothing is stated positively, never collapsed into the
        // unknown.
        Some(Value::Array(_)) => {
            let refs = workload_refs(app);
            if refs.is_empty() {
                parts.push("tracks no workloads".to_string());
            } else {
                let workloads = refs
                    .iter()
                    .map(|w| match &w.namespace {
                        Some(ns) => format!("{} (namespace: {ns})", w.name),
                        None => w.name.clone(),
                    })
                    .collect::<Vec<_>>()
                    .join(", ");
                parts.push(format!("workloads: {workloads}"));
            }
        }
        // NOT MEASURED: absent, null, or not an array — the inventory is
        // UNKNOWN, without guessing why.
        _ => parts
            .push("workloads unknown — what this registration deploys is not known".to_string()),
    }
    parts.join("; ")
}

/// The cleanup consequence row — the exact keep-data consequence, and
/// nothing beyond its evidence. `--keep-data` strips the cascade finalizer
/// before the delete, so the synced resources are retained and a re-register
/// re-adopts them; a plain remove REQUESTS Argo CD's ordinary cascading
/// cleanup of the synced resources — a request, not a report: the review
/// runs before anything is deleted, so it never asserts the workloads are
/// already or necessarily gone. NEITHER arm claims anything about PVCs:
/// what a cascade does beyond the synced resources is a cluster fact this
/// review has no evidence of, so it promises neither "all deleted" nor "all
/// retained" — the honesty the CLI's data section practises when it could
/// not look.
fn cleanup_change(selected: &str, keep_data: bool) -> PlannedChange {
    let (action, detail) = if keep_data {
        (
            ChangeAction::Keep,
            "keep-data — the cascade finalizer is stripped before the delete, so the \
             synced resources are retained (re-register to re-adopt)",
        )
    } else {
        (
            ChangeAction::Delete,
            "a plain remove requests Argo CD's ordinary cascading cleanup of the synced \
             resources",
        )
    };
    PlannedChange {
        kind: SYNCED_RESOURCES_KIND.to_string(),
        object: selected.to_string(),
        action,
        detail: Some(detail.to_string()),
    }
}

/// The plan's title: the selected target, and — for a group scope — how many
/// registrations the reviewed set holds. The rows name every one; the title
/// only says what was asked.
fn review_title(scope: &RemoveScope, n: usize) -> String {
    match scope {
        RemoveScope::ExactRegistration { registration } => {
            format!("Remove Argo CD Application '{registration}'")
        }
        RemoveScope::LogicalGroup { application } => format!(
            "Remove application '{application}' ({n} registration{})",
            if n == 1 { "" } else { "s" }
        ),
    }
}
