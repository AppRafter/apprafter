// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The MigrationPlans still waiting for a person (D.5 overview §3.3; B61): what the
//! `Migration plans` section of `apprafter status` prints, and what AppRafter Desktop's
//! approvals banner and badge count.
//!
//! One read — every `MigrationPlan` in every namespace (platform-scope plans live in
//! `apprafter-system`, application-scope plans in their application's namespace, 2.16b) — and
//! a pure filter. Facts, never words (B5): `namespace/name (classification)`, the heading and
//! the hint are `platform-cli`'s (`commands/migration.rs`), and the desktop writes its own.

use serde::Serialize;
use serde_json::Value;

use crate::cancel::CancellationToken;
use crate::error::CoreResult;
use crate::kube::{Kube, KubeGet, KubeScope};

/// The phase a plan sits in while it waits for a person — and what a plan with no `status`
/// yet reads as, because a plan the controller has only just created is waiting too.
pub const PHASE_PENDING_APPROVAL: &str = "pending-approval";

/// The section's one read: `get migrationplan -A -o json`, the argv `apprafter status` runs.
pub const PLANS: KubeGet<'static> = KubeGet {
    resource: "migrationplan",
    name: None,
    scope: KubeScope::AllNamespaces,
};

/// The plans still waiting for a decision, in the order the cluster listed them.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct PendingPlans {
    pub plans: Vec<PendingPlan>,
}

/// One plan waiting for a person. The notifier knows it by `namespace/name` and `created`
/// (B91).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct PendingPlan {
    /// `metadata.namespace`; `None` when the object carries none.
    pub namespace: Option<String>,
    /// `metadata.name`; `None` when the object carries none.
    pub name: Option<String>,
    /// `spec.risks.classification`; `None` when absent or empty.
    pub classification: Option<String>,
    /// `metadata.creationTimestamp`, as the cluster wrote it (B17).
    pub created: Option<String>,
}

/// Pure: the plans of a `kubectl get migrationplan -o json` list that still wait for a
/// decision.
///
/// Filtered rather than counted: "2 plans awaiting approval" sends the reader to a second
/// command to find out which. Terminal plans (`approved`, `rejected`, `completed`) are
/// dropped: the operator garbage-collects them, but GC runs on a reconcile, so a terminal
/// plan is routinely present in the window before it is pruned and must not be reported as
/// outstanding work.
pub fn pending_plans(items: &[Value]) -> PendingPlans {
    let plans = items
        .iter()
        .filter(|plan| {
            plan.pointer("/status/phase")
                .and_then(Value::as_str)
                .unwrap_or(PHASE_PENDING_APPROVAL)
                == PHASE_PENDING_APPROVAL
        })
        .map(|plan| PendingPlan {
            namespace: text(plan, "/metadata/namespace"),
            name: text(plan, "/metadata/name"),
            classification: text(plan, "/spec/risks/classification").filter(|c| !c.is_empty()),
            created: text(plan, "/metadata/creationTimestamp"),
        })
        .collect();
    PendingPlans { plans }
}

/// The section's read (B60): [`PLANS`] through `kube`, then [`pending_plans`]. A list
/// kubectl calls `NotFound` holds no plan (B1's 404 rule, as `apprafter status` reads it);
/// any other failure is the read's error — the CLI's own `kubectl get migrationplan failed
/// (…)` (B2), which `status` quotes — and a cancel is `Cancelled`. It neither filters nor
/// ages by time, so it takes no `now` (B62).
pub fn read_with(kube: &dyn Kube, cancel: &CancellationToken) -> CoreResult<PendingPlans> {
    let listed = kube.get(&PLANS, cancel)?;
    let items = listed
        .as_ref()
        .and_then(|list| list.get("items"))
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default();
    Ok(pending_plans(items))
}

/// The confirmed approval flow (D.7, WI-1185): the read-only prepare and
/// the confirmed guarded execute beside this module's reads. Its public
/// types re-export here, beside the module's own read types.
mod approve;
/// The confirmed platform-scope rejection flow (D.7, WI-1182): the read-only
/// prepare (refusing non-platform scopes) and confirmed guarded execute.
mod reject;

pub use approve::execute::{
    MigrationApprovalFact, MigrationApproveExecuted, NoMigrationApprovalExecution,
};
pub use approve::{ApprovePlanPayload, ApprovePrepared, NoMigrationApproval};
pub use reject::execute::{
    MigrationRejectExecuted, MigrationRejectionFact, NoMigrationRejectionExecution,
};
pub use reject::{NoMigrationRejection, RejectPlanPayload, RejectPrepared};

/// The string at `pointer` in `object`, when it is one.
fn text(object: &Value, pointer: &str) -> Option<String> {
    object
        .pointer(pointer)
        .and_then(Value::as_str)
        .map(str::to_string)
}

/// One row of the whole list (D.7): what `apprafter migration list`'s table prints for
/// EVERY plan in EVERY namespace — namespace, name, scope, classification and phase —
/// whatever the phase, because the operator prunes terminal plans lazily and the desktop
/// page must show the same truth the table shows. Absent facts are `None`, never
/// invented; the phase reads as [`PHASE_PENDING_APPROVAL`] when the controller has
/// written no status yet, exactly as the table prints.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct MigrationPlanRow {
    /// `metadata.namespace`; `None` when the object carries none.
    pub namespace: Option<String>,
    /// `metadata.name`; `None` when the object carries none.
    pub name: Option<String>,
    /// `spec.scope.type`; `None` when absent or empty (a legacy object).
    pub scope: Option<String>,
    /// `spec.risks.classification`; `None` when absent or empty.
    pub classification: Option<String>,
    /// `status.phase`, or [`PHASE_PENDING_APPROVAL`] when no status is written — the
    /// table's own reading, and a `pending-approval`-shaped fact, never proof the plan
    /// is safe or decided.
    pub phase: String,
}

/// The whole list's answer: every plan, every namespace, in the order the cluster
/// listed them — an empty list is `[]`, never null.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct MigrationPlans {
    pub plans: Vec<MigrationPlanRow>,
}

/// Pure: every plan of a `kubectl get migrationplan -o json` list, in list order, as
/// the CLI's `migration list` rows carry them (D.7). No phase filter — a terminal plan
/// still listed before the operator's GC prunes it is a row, not a lie.
pub fn list_rows(items: &[Value]) -> MigrationPlans {
    let plans = items
        .iter()
        .map(|plan| MigrationPlanRow {
            namespace: text(plan, "/metadata/namespace"),
            name: text(plan, "/metadata/name"),
            scope: text(plan, "/spec/scope/type").filter(|s| !s.is_empty()),
            classification: text(plan, "/spec/risks/classification").filter(|c| !c.is_empty()),
            phase: text(plan, "/status/phase")
                .filter(|p| !p.is_empty())
                .unwrap_or_else(|| PHASE_PENDING_APPROVAL.to_string()),
        })
        .collect();
    MigrationPlans { plans }
}

/// The list read (D.7): the same one read [`read_with`] runs — [`PLANS`], every
/// namespace — through [`list_rows`]. A list kubectl calls `NotFound` holds no plan
/// (B1); any other failure is the read's error, in the CLI's own words (B2). It
/// neither filters nor ages by time, so it takes no `now`.
pub fn list_with(kube: &dyn Kube, cancel: &CancellationToken) -> CoreResult<MigrationPlans> {
    let listed = kube.get(&PLANS, cancel)?;
    let items = listed
        .as_ref()
        .and_then(|list| list.get("items"))
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default();
    Ok(list_rows(items))
}

/// The plan detail's facts, as the object the exact GET answered carries them (D.7,
/// schema §3.8): identity, scope, trigger (the approved-content hash included when the
/// plan carries one), the rolled-up risk facts, the WHOLE ordered `changes[]`, and the
/// execution steps. Every field the object does not carry stays `None`/empty — an
/// absence is carried as an absence and is never read as safety, as a match, or as a
/// decision.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct MigrationPlanDetail {
    /// `metadata.namespace`, as the object carries it.
    pub namespace: Option<String>,
    /// `metadata.name`, as the object carries it.
    pub name: Option<String>,
    /// `metadata.creationTimestamp`, as the cluster wrote it (B17).
    pub created: Option<String>,
    /// `status.phase`, verbatim; `None` when the controller has written no status —
    /// an explicit absence, never silently read as any particular phase.
    pub phase: Option<String>,
    /// `status.approvedAt`, verbatim, when the plan was approved.
    pub approved_at: Option<String>,
    /// `status.approvedBy`, verbatim, when recorded.
    pub approved_by: Option<String>,
    /// `spec.scope`'s typed facts.
    pub scope: PlanScopeFacts,
    /// `spec.trigger`'s typed facts — the primary the controller picked, with the
    /// approval content hash when the plan stamps one.
    pub trigger: PlanTriggerFacts,
    /// `spec.risks`' rolled-up facts.
    pub risks: PlanRiskFacts,
    /// `spec.changes[]`, whole and in the order the controller listed them — every
    /// detected candidate, not just the primary. An empty list says the object
    /// records no changes (a legacy plan), never that the edit is safe.
    pub changes: Vec<PlanChange>,
    /// `spec.plan[]`, the ordered execution steps.
    pub plan_steps: Vec<PlanStep>,
    /// `spec.approvers[]`, verbatim.
    pub approvers: Vec<String>,
    /// `spec.previousSpecSnapshot`, verbatim when recorded (e.g. `{"pin": "0.2.84"}`
    /// or `{"pin": null}` on platform-scope plans — what `reject` restores).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts", ts(optional))]
    pub previous_spec_snapshot: Option<Value>,
}

/// `spec.scope`'s facts: the discriminator and whichever scope-specific object the
/// plan carries. The unset halves stay `None`/empty — a scope the object does not
/// name is not guessed from the namespace.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct PlanScopeFacts {
    /// `spec.scope.type`, verbatim.
    pub scope_type: Option<String>,
    /// `spec.scope.application`, when this is an application-scope plan.
    pub application: Option<PlanAppRef>,
    /// `spec.scope.platform.components`, when this is a platform-scope plan.
    pub components: Vec<String>,
    /// `spec.scope.sourcecredential.ref`, when this is a sourcecredential-scope plan.
    pub source_credential: Option<PlanRef>,
}

/// `spec.scope.application`: which Application, where, in which environment — the
/// environment carried verbatim, the empty string included (it means the BASE deploy).
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct PlanAppRef {
    pub name: Option<String>,
    pub namespace: Option<String>,
    pub environment: Option<String>,
}

/// A plain `ref` (`spec.scope.sourcecredential.ref`).
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct PlanRef {
    pub name: Option<String>,
    pub namespace: Option<String>,
}

/// `spec.trigger`'s facts. `from`/`to` are the values' own JSON — structured values,
/// `false`, `0` and `null` included — carried verbatim; a MISSING half is omitted
/// from the wire (and `undefined` in the bindings), never read as a value: a change
/// to `null` is a fact, an unrecorded half is not. `approved_spec_hash` is the
/// approval content hash the plan stamps (`None` on legacy plans); a MISSING or
/// EMPTY hash is not evidence of a match — the schema itself treats it as no match.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct PlanTriggerFacts {
    pub trigger_type: Option<String>,
    pub field: Option<String>,
    /// `spec.trigger.from`, verbatim — an explicit JSON `null` is `null` here; a
    /// half the object does not carry is OMITTED from the wire, never null.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts", ts(optional))]
    pub from: Option<Value>,
    /// `spec.trigger.to`, verbatim — the same null-vs-omitted rule as [`from`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts", ts(optional))]
    pub to: Option<Value>,
    pub approved_spec_hash: Option<String>,
}

/// `spec.risks`' rolled-up facts: the primary's classification and the DISTINCT set
/// across every detected change (`classifications[]`), plus the impact metadata the
/// plan carries. Absent fields are absent — never read as a safe default.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct PlanRiskFacts {
    pub classification: Option<String>,
    pub classifications: Vec<String>,
    pub estimated_downtime: Option<String>,
    pub data_volume: Option<String>,
    pub reversible: Option<bool>,
    pub requires_full_backup: Option<bool>,
}

/// One entry of `spec.changes[]` (2.16b S1.2): one detected candidate, whole. The
/// fields the object carries are carried verbatim — a `from`/`to` of `false`, `0` or
/// `null` is THAT value, structurally, never `None`; an omitted half stays OMITTED
/// from the wire (never read as a change to `null`); the ordinal `severity` (0..4)
/// rides as the object states it, without re-deriving the vocabulary.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct PlanChange {
    pub change_type: Option<String>,
    pub field: Option<String>,
    pub classification: Option<String>,
    pub severity: Option<i64>,
    /// The old value, verbatim — explicit `null` is `null`; an omitted half is
    /// omitted from the wire, never null (a missing value is not a change to null).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts", ts(optional))]
    pub from: Option<Value>,
    /// The new value, verbatim — the same null-vs-omitted rule as [`from`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts", ts(optional))]
    pub to: Option<Value>,
}

/// One entry of `spec.plan[]`: one ordered execution step.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct PlanStep {
    pub step: Option<i64>,
    pub action: Option<String>,
    pub estimated_duration: Option<String>,
    pub reversible: Option<bool>,
}

/// The exact plan's read outcome (D.7): like [`crate::apps::NamedRegistration`],
/// `Missing` covers EVERY no-match — a blank or ill-formed namespace or name, no
/// object by that exact address, or an object that is not the requested one. No
/// facts leak and no follow-up is issued: a caller can never render another
/// namespace's plan under this one's row.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(tag = "plan", rename_all = "snake_case")]
pub enum NamedPlan {
    /// The exact namespace/name answered, as [`MigrationPlanDetail`]. Boxed: beside
    /// `Missing`'s nothing, the detail's several hundred bytes stay out of the arm.
    Found {
        /// Its typed facts.
        detail: Box<MigrationPlanDetail>,
    },
    /// No MigrationPlan at exactly this namespace and name.
    Missing,
}

/// The point GET (D.7): `get migrationplan <name> -n <namespace> -o json` — the exact
/// address, never a bare-name search. The identity travels whole; a name-only ask has
/// no argv here at all.
pub fn plan_point_get<'a>(namespace: &'a str, name: &'a str) -> KubeGet<'a> {
    KubeGet {
        resource: "migrationplan",
        name: Some(name),
        scope: KubeScope::Namespace(namespace),
    }
}

/// The value at `pointer` in `object`, carried even when it IS JSON `null` — the
/// difference between "the object says null here" and "the object says nothing".
fn value_at(object: &Value, pointer: &str) -> Option<Value> {
    object.pointer(pointer).cloned()
}

/// The object's `spec.changes[]`, whole and in list order.
fn changes(plan: &Value) -> Vec<PlanChange> {
    plan.pointer("/spec/changes")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .map(|change| PlanChange {
                    change_type: text(change, "/type"),
                    field: text(change, "/field"),
                    classification: text(change, "/classification").filter(|c| !c.is_empty()),
                    severity: change.pointer("/severity").and_then(Value::as_i64),
                    from: value_at(change, "/from"),
                    to: value_at(change, "/to"),
                })
                .collect()
        })
        .unwrap_or_default()
}

/// The object's `spec.plan[]`, the ordered steps.
fn plan_steps(plan: &Value) -> Vec<PlanStep> {
    plan.pointer("/spec/plan")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .map(|step| PlanStep {
                    step: step.pointer("/step").and_then(Value::as_i64),
                    action: text(step, "/action"),
                    estimated_duration: text(step, "/estimatedDuration"),
                    reversible: step.pointer("/reversible").and_then(Value::as_bool),
                })
                .collect()
        })
        .unwrap_or_default()
}

/// The whole object's typed facts — [`MigrationPlanDetail`] off the one GET's answer.
/// Absent stays absent everywhere; nothing is defaulted, deduplicated or re-derived.
fn plan_detail(plan: &Value) -> MigrationPlanDetail {
    let application = value_at(plan, "/spec/scope/application").map(|app| PlanAppRef {
        name: text(&app, "/ref/name"),
        namespace: text(&app, "/ref/namespace"),
        environment: text(&app, "/environment"),
    });
    let source_credential =
        value_at(plan, "/spec/scope/sourcecredential/ref").map(|cred| PlanRef {
            name: text(&cred, "/name"),
            namespace: text(&cred, "/namespace"),
        });
    MigrationPlanDetail {
        namespace: text(plan, "/metadata/namespace"),
        name: text(plan, "/metadata/name"),
        created: text(plan, "/metadata/creationTimestamp"),
        phase: text(plan, "/status/phase").filter(|p| !p.is_empty()),
        approved_at: text(plan, "/status/approvedAt"),
        approved_by: text(plan, "/status/approvedBy"),
        scope: PlanScopeFacts {
            scope_type: text(plan, "/spec/scope/type").filter(|s| !s.is_empty()),
            application,
            components: plan
                .pointer("/spec/scope/platform/components")
                .and_then(Value::as_array)
                .map(|items| {
                    items
                        .iter()
                        .filter_map(Value::as_str)
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default(),
            source_credential,
        },
        trigger: PlanTriggerFacts {
            trigger_type: text(plan, "/spec/trigger/type"),
            field: text(plan, "/spec/trigger/field"),
            from: value_at(plan, "/spec/trigger/from"),
            to: value_at(plan, "/spec/trigger/to"),
            approved_spec_hash: text(plan, "/spec/trigger/approvedSpecHash"),
        },
        risks: PlanRiskFacts {
            classification: text(plan, "/spec/risks/classification").filter(|c| !c.is_empty()),
            classifications: plan
                .pointer("/spec/risks/classifications")
                .and_then(Value::as_array)
                .map(|items| {
                    items
                        .iter()
                        .filter_map(Value::as_str)
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default(),
            estimated_downtime: text(plan, "/spec/risks/estimatedDowntime"),
            data_volume: text(plan, "/spec/risks/dataVolume"),
            reversible: plan
                .pointer("/spec/risks/reversible")
                .and_then(Value::as_bool),
            requires_full_backup: plan
                .pointer("/spec/risks/requiresFullBackup")
                .and_then(Value::as_bool),
        },
        changes: changes(plan),
        plan_steps: plan_steps(plan),
        approvers: plan
            .pointer("/spec/approvers")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default(),
        previous_spec_snapshot: value_at(plan, "/spec/previousSpecSnapshot"),
    }
}

/// The exact plan's read (D.7): the object at exactly `namespace`/`name` — the row the
/// list answered, addressed whole, never resolved by searching a bare name across
/// namespaces. The address is validated BEFORE the cluster is asked (a namespace is a
/// DNS label, a name a DNS subdomain); the exact GET answers, and its object becomes
/// [`NamedPlan::Found`] only when it IS the requested plan — its own
/// `metadata.namespace` and `metadata.name`. On ANY no-match the read reveals no
/// facts and issues no follow-up: [`NamedPlan::Missing`], no sibling list, no
/// unfiltered fallback that could dig out a lookalike. A vanished plan (the operator
/// pruned it between the list and the drill-in) is a reached `Missing`, never an
/// error; a cancel is the read's error.
pub fn read_plan_with(
    kube: &dyn Kube,
    namespace: &str,
    name: &str,
    cancel: &CancellationToken,
) -> CoreResult<NamedPlan> {
    if !crate::apps::is_dns_label(namespace) || !crate::apps::is_dns_subdomain(name) {
        return Ok(NamedPlan::Missing);
    }
    let get = plan_point_get(namespace, name);
    let Some(object) = kube.get(&get, cancel)? else {
        return Ok(NamedPlan::Missing);
    };
    if text(&object, "/metadata/namespace").as_deref() != Some(namespace)
        || text(&object, "/metadata/name").as_deref() != Some(name)
    {
        return Ok(NamedPlan::Missing);
    }
    Ok(NamedPlan::Found {
        detail: Box::new(plan_detail(&object)),
    })
}

#[cfg(test)]
mod tests {
    use chrono::{DateTime, Utc};
    use cli_core::CliError;
    use serde_json::json;

    use super::*;
    use crate::error::CoreError;
    use crate::fixtures::{self, plans::plan};
    use crate::kube::{FakeKube, FakeReply};

    const FORBIDDEN: &str =
        "Error from server (Forbidden): migrationplans.apprafter.io is forbidden";
    const NOT_FOUND: &str =
        "Error from server (NotFound): the server could not find the requested resource";

    /// d5-a2's fixtures' epoch (B76): every time below is an offset from it.
    fn now() -> DateTime<Utc> {
        DateTime::parse_from_rfc3339("2026-10-16T12:00:00Z")
            .expect("a test time")
            .with_timezone(&Utc)
    }

    fn names(pending: &PendingPlans) -> Vec<Option<&str>> {
        pending.plans.iter().map(|p| p.name.as_deref()).collect()
    }

    /// The operator prunes terminal plans on a reconcile, so `approved`, `rejected` and
    /// `completed` are routinely still listed; a plan the controller has written no status
    /// for is waiting.
    #[test]
    fn only_what_still_waits_is_pending() {
        let items = vec![
            plan(now(), "shop", "waiting", Some("destructive"), None),
            plan(
                now(),
                "apprafter-system",
                "also-waiting",
                None,
                Some("pending-approval"),
            ),
            plan(now(), "shop", "done", None, Some("completed")),
            plan(now(), "shop", "nope", None, Some("rejected")),
            plan(now(), "shop", "yes", None, Some("approved")),
        ];
        assert_eq!(
            names(&pending_plans(&items)),
            [Some("waiting"), Some("also-waiting")]
        );
    }

    /// Facts, never words (B5): where the plan is, what it is called, its risk, when it was
    /// made.
    #[test]
    fn a_pending_plan_carries_its_identity_classification_and_creation() {
        let pending = pending_plans(&[plan(now(), "shop", "shop-1", Some("destructive"), None)]);
        let expected = PendingPlan {
            namespace: Some("shop".to_string()),
            name: Some("shop-1".to_string()),
            classification: Some("destructive".to_string()),
            created: Some("2026-10-16T09:00:00Z".to_string()),
        };
        assert_eq!(pending.plans, [expected]);
    }

    /// An empty classification is none — the CLI never printed `()` — and an object with no
    /// name or namespace is still listed, with neither.
    #[test]
    fn an_empty_classification_and_a_missing_identity_are_none() {
        let bare = json!({ "spec": { "risks": { "classification": "" } } });
        let expected = PendingPlan {
            namespace: None,
            name: None,
            classification: None,
            created: None,
        };
        assert_eq!(pending_plans(&[bare]).plans, [expected]);
    }

    /// The read is `apprafter status`'s argv — the key a2's goldens answer; a list kubectl
    /// calls `NotFound`, and a payload with no `items`, hold no plan (B1).
    #[test]
    fn the_read_lists_every_namespace_and_a_missing_list_holds_no_plan() {
        assert_eq!(PLANS.args(), ["get", "migrationplan", "-A", "-o", "json"]);
        let listed = fixtures::list(vec![plan(now(), "shop", "shop-1", None, None)]);
        let kube = FakeKube::new().on_get(&PLANS, FakeReply::Out(listed.to_string()));
        let read = read_with(&kube, &CancellationToken::new()).expect("the plans");
        assert_eq!(names(&read), [Some("shop-1")]);
        kube.assert_all_answered();
        let not_found = FakeReply::Fail {
            exit: 1,
            stderr: NOT_FOUND.to_string(),
        };
        for reply in [not_found, FakeReply::Out("{}".to_string())] {
            let kube = FakeKube::new().on_get(&PLANS, reply);
            let read = read_with(&kube, &CancellationToken::new()).expect("no plan");
            assert_eq!(read, PendingPlans::default());
        }
    }

    /// Any other failure is the read's error, in the CLI's own words (B2): `status` quotes
    /// it.
    #[test]
    fn a_refused_read_is_the_clis_kubectl_error() {
        let refused = FakeReply::Fail {
            exit: 1,
            stderr: FORBIDDEN.to_string(),
        };
        let kube = FakeKube::new().on_get(&PLANS, refused);
        let err = read_with(&kube, &CancellationToken::new()).expect_err("refused");
        assert!(
            matches!(err, CoreError::Cli(CliError::Kubectl { .. })),
            "{err:?}"
        );
        assert_eq!(
            err.to_string(),
            format!("kubectl get migrationplan failed (exit Some(1)): {FORBIDDEN}")
        );
    }

    /// A cancelled read asks the cluster nothing.
    #[test]
    fn a_cancelled_read_reads_nothing() {
        let kube = FakeKube::new().otherwise(FakeReply::Out("{\"items\":[]}".to_string()));
        let cancel = CancellationToken::new();
        cancel.cancel();
        assert!(matches!(
            read_with(&kube, &cancel),
            Err(CoreError::Cancelled)
        ));
        assert!(kube.calls().is_empty());
    }

    // ---- D.7: the whole list, every phase ----

    /// The list is EVERY plan in EVERY namespace, in cluster order, whatever the phase —
    /// the exact rows `migration list`'s table prints: namespace, name, scope,
    /// classification, and the phase the object carries (a plan with no status reads as
    /// waiting). An empty classification or scope is none — never `()` or an empty word.
    #[test]
    fn list_rows_carry_every_plan_in_cluster_order() {
        let rows = list_rows(&[
            plan(now(), "shop", "waiting", Some("destructive"), None),
            plan(now(), "shop", "done", None, Some("completed")),
            plan(
                now(),
                "apprafter-system",
                "p-1",
                Some("requires-restart"),
                Some("pending-approval"),
            ),
            json!({
                "metadata": { "name": "bare" },
                "spec": { "scope": { "type": "platform" } }
            }),
            json!({ "spec": { "scope": { "type": "" }, "risks": { "classification": "" } } }),
        ]);
        let expected = [
            MigrationPlanRow {
                namespace: Some("shop".into()),
                name: Some("waiting".into()),
                scope: Some("app".into()),
                classification: Some("destructive".into()),
                phase: PHASE_PENDING_APPROVAL.into(),
            },
            MigrationPlanRow {
                namespace: Some("shop".into()),
                name: Some("done".into()),
                scope: Some("app".into()),
                classification: None,
                phase: "completed".into(),
            },
            MigrationPlanRow {
                namespace: Some("apprafter-system".into()),
                name: Some("p-1".into()),
                scope: Some("platform".into()),
                classification: Some("requires-restart".into()),
                phase: "pending-approval".into(),
            },
            MigrationPlanRow {
                namespace: None,
                name: Some("bare".into()),
                scope: Some("platform".into()),
                classification: None,
                phase: PHASE_PENDING_APPROVAL.into(),
            },
            MigrationPlanRow {
                namespace: None,
                name: None,
                scope: None,
                classification: None,
                phase: PHASE_PENDING_APPROVAL.into(),
            },
        ];
        assert_eq!(
            rows,
            MigrationPlans {
                plans: expected.to_vec()
            }
        );
    }

    /// The list read is the SAME one read `status` runs — every namespace, NotFound and
    /// a payload with no items hold no plan — and the rows move whole.
    #[test]
    fn list_with_reads_every_namespace_and_an_empty_answer_is_empty() {
        let listed = fixtures::list(vec![plan(now(), "shop", "shop-1", None, None)]);
        let kube = FakeKube::new().on_get(&PLANS, FakeReply::Out(listed.to_string()));
        let read = list_with(&kube, &CancellationToken::new()).expect("the rows");
        assert_eq!(read.plans.len(), 1);
        assert_eq!(read.plans[0].name.as_deref(), Some("shop-1"));
        kube.assert_all_answered();
        let not_found = FakeReply::Fail {
            exit: 1,
            stderr: NOT_FOUND.to_string(),
        };
        for reply in [not_found, FakeReply::Out("{}".to_string())] {
            let kube = FakeKube::new().on_get(&PLANS, reply);
            let read = list_with(&kube, &CancellationToken::new()).expect("no plan");
            assert_eq!(read, MigrationPlans::default());
        }
    }

    /// A refused list is the read's error in the CLI's own words; a cancelled list asks
    /// the cluster nothing.
    #[test]
    fn list_with_refuses_and_cancels_like_its_read() {
        let refused = FakeReply::Fail {
            exit: 1,
            stderr: FORBIDDEN.to_string(),
        };
        let kube = FakeKube::new().on_get(&PLANS, refused);
        let err = list_with(&kube, &CancellationToken::new()).expect_err("refused");
        assert!(
            matches!(err, CoreError::Cli(CliError::Kubectl { .. })),
            "{err:?}"
        );
        let kube = FakeKube::new().otherwise(FakeReply::Out("{\"items\":[]}".to_string()));
        let cancel = CancellationToken::new();
        cancel.cancel();
        assert!(matches!(
            list_with(&kube, &cancel),
            Err(CoreError::Cancelled)
        ));
        assert!(kube.calls().is_empty());
    }

    // ---- D.7: the exact plan, by point GET ----

    /// A full 2.16b plan: the whole ordered `changes[]` (structured from/to values,
    /// `false`, `0` and `null` carried verbatim), the roll-up classifications, the
    /// approval hash, the steps, the scope facts — everything the object carries.
    fn full_plan() -> Value {
        json!({
            "apiVersion": "apprafter.io/v1alpha1",
            "kind": "MigrationPlan",
            "metadata": {
                "name": "shop-1",
                "namespace": "shop",
                "creationTimestamp": "2026-10-16T09:00:00Z"
            },
            "spec": {
                "scope": {
                    "type": "application",
                    "application": {
                        "ref": { "name": "parser", "namespace": "default" },
                        "environment": "prod"
                    }
                },
                "trigger": {
                    "type": "needs-removal",
                    "field": "needs.pg",
                    "from": { "tier": "integrated" },
                    "to": null,
                    "approvedSpecHash": "sha256:abc123"
                },
                "risks": {
                    "classification": "data-migration",
                    "classifications": ["data-migration", "requires-restart"],
                    "estimatedDowntime": "5-15 minutes",
                    "dataVolume": "12 GB",
                    "reversible": false,
                    "requiresFullBackup": true
                },
                "changes": [
                    {
                        "type": "needs-removal",
                        "field": "needs.pg",
                        "classification": "data-migration",
                        "severity": 3,
                        "from": { "tier": "integrated", "replicas": 2 },
                        "to": null
                    },
                    {
                        "type": "scale-to-zero",
                        "field": "replicas",
                        "classification": "requires-restart",
                        "severity": 1,
                        "from": 2,
                        "to": 0
                    },
                    {
                        "type": "env-reference-removal",
                        "field": "env.DATABASE_URL",
                        "classification": "security-boundary",
                        "severity": 4,
                        "from": "secret: pg/uri",
                        "to": false
                    }
                ],
                "plan": [
                    { "step": 1, "action": "Snapshot source DB to S3",
                      "estimatedDuration": "2m", "reversible": true },
                    { "step": 2, "action": "Drop the claim", "reversible": false }
                ],
                "approvers": ["alice@company.com"]
            },
            "status": {
                "phase": "pending-approval",
                "approvedAt": "2026-10-16T12:30:00Z",
                "approvedBy": "alice@company.com"
            }
        })
    }

    /// The point GET argv is the exact address, never a bare name.
    #[test]
    fn the_point_get_addresses_namespace_and_name() {
        assert_eq!(
            plan_point_get("shop", "shop-1").args(),
            ["get", "migrationplan", "shop-1", "-n", "shop", "-o", "json"]
        );
    }

    /// The exact read renders the WHOLE detail: ordered changes with their structured
    /// values verbatim (`false`, `0`, `null` are values, not absences), the roll-up set,
    /// the hash, the steps, the scope and the identity.
    #[test]
    fn the_exact_read_carries_the_whole_plan() {
        let kube = FakeKube::new().on_get(
            &plan_point_get("shop", "shop-1"),
            FakeReply::Out(full_plan().to_string()),
        );
        let read =
            read_plan_with(&kube, "shop", "shop-1", &CancellationToken::new()).expect("the read");
        let NamedPlan::Found { detail: plan } = read else {
            panic!("expected the plan, got Missing");
        };
        assert_eq!(plan.namespace.as_deref(), Some("shop"));
        assert_eq!(plan.name.as_deref(), Some("shop-1"));
        assert_eq!(plan.created.as_deref(), Some("2026-10-16T09:00:00Z"));
        assert_eq!(plan.phase.as_deref(), Some("pending-approval"));
        assert_eq!(plan.approved_at.as_deref(), Some("2026-10-16T12:30:00Z"));
        assert_eq!(plan.approved_by.as_deref(), Some("alice@company.com"));
        // Scope: the application ref and its environment, verbatim.
        assert_eq!(plan.scope.scope_type.as_deref(), Some("application"));
        let app = plan
            .scope
            .application
            .as_ref()
            .expect("the application ref");
        assert_eq!(app.name.as_deref(), Some("parser"));
        assert_eq!(app.namespace.as_deref(), Some("default"));
        assert_eq!(app.environment.as_deref(), Some("prod"));
        assert!(plan.scope.components.is_empty());
        assert!(plan.scope.source_credential.is_none());
        // Trigger: the primary, its structured halves, the approval hash.
        assert_eq!(plan.trigger.trigger_type.as_deref(), Some("needs-removal"));
        assert_eq!(plan.trigger.field.as_deref(), Some("needs.pg"));
        assert_eq!(plan.trigger.from, Some(json!({ "tier": "integrated" })));
        assert_eq!(plan.trigger.to, Some(Value::Null));
        assert_eq!(
            plan.trigger.approved_spec_hash.as_deref(),
            Some("sha256:abc123")
        );
        // Risks: the primary and the DISTINCT roll-up, the impact facts.
        assert_eq!(plan.risks.classification.as_deref(), Some("data-migration"));
        assert_eq!(
            plan.risks.classifications,
            ["data-migration", "requires-restart"]
        );
        assert_eq!(
            plan.risks.estimated_downtime.as_deref(),
            Some("5-15 minutes")
        );
        assert_eq!(plan.risks.data_volume.as_deref(), Some("12 GB"));
        assert_eq!(plan.risks.reversible, Some(false));
        assert_eq!(plan.risks.requires_full_backup, Some(true));
        // The WHOLE ordered change set, values verbatim.
        assert_eq!(plan.changes.len(), 3);
        assert_eq!(
            plan.changes[0].change_type.as_deref(),
            Some("needs-removal")
        );
        assert_eq!(plan.changes[0].severity, Some(3));
        assert_eq!(
            plan.changes[0].from,
            Some(json!({ "tier": "integrated", "replicas": 2 }))
        );
        assert_eq!(plan.changes[0].to, Some(Value::Null));
        assert_eq!(plan.changes[1].from, Some(json!(2)));
        assert_eq!(plan.changes[1].to, Some(json!(0)));
        assert_eq!(
            plan.changes[2].classification.as_deref(),
            Some("security-boundary")
        );
        assert_eq!(plan.changes[2].to, Some(json!(false)));
        // The ordered steps, the optional halves honest.
        assert_eq!(plan.plan_steps.len(), 2);
        assert_eq!(plan.plan_steps[0].step, Some(1));
        assert_eq!(
            plan.plan_steps[0].action.as_deref(),
            Some("Snapshot source DB to S3")
        );
        assert_eq!(plan.plan_steps[0].estimated_duration.as_deref(), Some("2m"));
        assert_eq!(plan.plan_steps[0].reversible, Some(true));
        assert_eq!(plan.plan_steps[1].estimated_duration, None);
        assert_eq!(plan.plan_steps[1].reversible, Some(false));
        assert_eq!(plan.approvers, ["alice@company.com"]);
        kube.assert_all_answered();
    }

    /// Two equal names in different namespaces are two different reads: each exact
    /// address answers its own object, and the other namespace's object is a mismatch
    /// the read refuses as `Missing` — never the other plan's facts under this row.
    #[test]
    fn two_equal_names_answer_their_own_addresses() {
        let shop_plan = full_plan();
        let mut other = full_plan();
        other["metadata"]["namespace"] = json!("other");
        other["spec"]["risks"]["classification"] = json!("breaking");
        let kube = FakeKube::new()
            .on_get(
                &plan_point_get("shop", "shop-1"),
                FakeReply::Out(shop_plan.to_string()),
            )
            .on_get(
                &plan_point_get("other", "shop-1"),
                FakeReply::Out(other.to_string()),
            );
        let NamedPlan::Found { detail: plan } =
            read_plan_with(&kube, "shop", "shop-1", &CancellationToken::new()).expect("shop")
        else {
            panic!("expected shop/shop-1");
        };
        assert_eq!(plan.namespace.as_deref(), Some("shop"));
        assert_eq!(plan.risks.classification.as_deref(), Some("data-migration"));
        let NamedPlan::Found { detail: plan } =
            read_plan_with(&kube, "other", "shop-1", &CancellationToken::new()).expect("other")
        else {
            panic!("expected other/shop-1");
        };
        assert_eq!(plan.namespace.as_deref(), Some("other"));
        assert_eq!(plan.risks.classification.as_deref(), Some("breaking"));
    }

    /// A legacy plan: no status, no hash, no changes roll-up, no steps, no approvers,
    /// no risks at all. Every absence is carried as an absence — the read never
    /// defaults an absent fact into evidence of safety or of a matching hash.
    #[test]
    fn a_legacy_plan_carries_explicit_absences() {
        let bare = plan(now(), "shop", "legacy", None, None);
        let kube = FakeKube::new().on_get(
            &plan_point_get("shop", "legacy"),
            FakeReply::Out(bare.to_string()),
        );
        let NamedPlan::Found { detail: plan } =
            read_plan_with(&kube, "shop", "legacy", &CancellationToken::new()).expect("the read")
        else {
            panic!("expected the legacy plan");
        };
        assert_eq!(plan.phase, None);
        assert_eq!(plan.approved_at, None);
        assert_eq!(plan.approved_by, None);
        assert_eq!(plan.trigger.approved_spec_hash, None);
        assert_eq!(plan.risks, PlanRiskFacts::default());
        assert!(plan.changes.is_empty());
        assert!(plan.plan_steps.is_empty());
        assert!(plan.approvers.is_empty());
    }

    /// `Missing` is EVERY no-match: NotFound, a blank or ill-formed address (refused
    /// BEFORE the cluster is asked), and an object that is not the requested one. No
    /// second read, no fallback.
    #[test]
    fn every_no_match_is_missing_and_nothing_leaks() {
        let not_found = FakeReply::Fail {
            exit: 1,
            stderr: NOT_FOUND.to_string(),
        };
        let kube = FakeKube::new().on_get(&plan_point_get("shop", "gone"), not_found);
        let read = read_plan_with(&kube, "shop", "gone", &CancellationToken::new())
            .expect("a reached answer");
        assert_eq!(read, NamedPlan::Missing);
        kube.assert_all_answered();

        // An ill-formed address never reaches the cluster.
        let kube = FakeKube::new().otherwise(FakeReply::Out(full_plan().to_string()));
        for (namespace, name) in [
            ("", "shop-1"),
            ("shop", ""),
            ("Shop", "shop-1"),
            ("shop", "Shop-1"),
            ("../etc", "shop-1"),
            ("shop", "shop_1"),
        ] {
            let read = read_plan_with(&kube, namespace, name, &CancellationToken::new())
                .expect("a reached answer");
            assert_eq!(read, NamedPlan::Missing, "{namespace}/{name}");
        }
        assert!(
            kube.calls().is_empty(),
            "an ill-formed address asked the cluster"
        );

        // The object the GET answered is not the requested one: Missing, no facts.
        let kube = FakeKube::new().on_get(
            &plan_point_get("other", "shop-1"),
            FakeReply::Out(full_plan().to_string()),
        );
        let read = read_plan_with(&kube, "other", "shop-1", &CancellationToken::new())
            .expect("a reached answer");
        assert_eq!(read, NamedPlan::Missing);
    }

    /// A refused exact read is the read's error in the CLI's own words; a cancelled one
    /// asks the cluster nothing.
    #[test]
    fn the_exact_read_refuses_and_cancels_like_every_read() {
        let refused = FakeReply::Fail {
            exit: 1,
            stderr: FORBIDDEN.to_string(),
        };
        let kube = FakeKube::new().on_get(&plan_point_get("shop", "shop-1"), refused);
        let err = read_plan_with(&kube, "shop", "shop-1", &CancellationToken::new())
            .expect_err("refused");
        assert!(
            matches!(err, CoreError::Cli(CliError::Kubectl { .. })),
            "{err:?}"
        );
        let kube = FakeKube::new().otherwise(FakeReply::Out(full_plan().to_string()));
        let cancel = CancellationToken::new();
        cancel.cancel();
        assert!(matches!(
            read_plan_with(&kube, "shop", "shop-1", &cancel),
            Err(CoreError::Cancelled)
        ));
        assert!(kube.calls().is_empty());
    }

    /// The wire keeps the null-vs-omitted distinction in `from`/`to`: an explicit
    /// JSON `null` serializes as `null` (a recorded value — a change TO null is a
    /// fact), while a half the object does not carry is OMITTED from the JSON
    /// entirely (an unrecorded half is not a change to null). `false` and `0` ride
    /// as the values they are; nesting survives.
    #[test]
    fn from_and_to_distinguish_null_from_omitted_on_the_wire() {
        let plan = json!({
            "metadata": { "name": "w", "namespace": "shop" },
            "spec": {
                "scope": { "type": "app" },
                "trigger": {
                    "type": "needs-removal",
                    "field": "needs.pg",
                    "from": { "tier": "integrated" }
                },
                "changes": [
                    {
                        "type": "scale-to-zero",
                        "field": "replicas",
                        "classification": "requires-restart",
                        "severity": 1,
                        "from": 2,
                        "to": 0
                    },
                    {
                        "type": "trigger-clear",
                        "field": "spec.trigger.from",
                        "classification": "breaking",
                        "severity": 2,
                        "from": null,
                        "to": { "nested": { "flag": false } }
                    },
                    {
                        "type": "add",
                        "field": "env.NEW",
                        "classification": "safe",
                        "severity": 0,
                        "to": "value"
                    }
                ]
            }
        });
        let kube = FakeKube::new().on_get(
            &plan_point_get("shop", "w"),
            FakeReply::Out(plan.to_string()),
        );
        let NamedPlan::Found { detail: found } =
            read_plan_with(&kube, "shop", "w", &CancellationToken::new()).expect("the read")
        else {
            panic!("expected the plan");
        };
        // The trigger's `from` is a structured value; `to` is not carried — the wire
        // omits it whole, never null.
        assert_eq!(found.trigger.from, Some(json!({ "tier": "integrated" })));
        assert_eq!(found.trigger.to, None);
        let v = serde_json::to_value(&found).unwrap();
        assert!(
            v["trigger"].get("to").is_none(),
            "an absent half is omitted, not null: {v}"
        );
        assert!(v["trigger"].get("from").is_some(), "{v}");
        // Change 0: 2 → 0, both numbers, both carried.
        assert_eq!(found.changes[0].from, Some(json!(2)));
        assert_eq!(found.changes[0].to, Some(json!(0)));
        // Change 1: `from` IS null — the wire says null, not an omitted key.
        assert_eq!(found.changes[1].from, Some(Value::Null));
        assert_eq!(
            found.changes[1].to,
            Some(json!({ "nested": { "flag": false } }))
        );
        let v1 = serde_json::to_value(&found.changes[1]).unwrap();
        assert_eq!(v1["from"], Value::Null, "{v1}");
        assert_eq!(v1["to"]["nested"]["flag"], json!(false), "{v1}");
        // Change 2: `from` is not carried — omitted whole, never null.
        assert_eq!(found.changes[2].from, None);
        let v2 = serde_json::to_value(&found.changes[2]).unwrap();
        assert!(v2.get("from").is_none(), "omitted stays omitted: {v2}");
        assert_eq!(v2["to"], json!("value"), "{v2}");
    }

    /// Platform and sourcecredential scope facts, carried from their own objects; a
    /// platform plan's roll-up is its one classification with no set.
    #[test]
    fn platform_and_credential_scope_facts_are_carried() {
        let platform = json!({
            "metadata": { "name": "p-1", "namespace": "apprafter-system" },
            "spec": {
                "scope": { "type": "platform", "platform": { "components": ["pg", "redis"] } },
                "trigger": { "type": "major-version-upgrade", "field": "spec.pin" },
                "risks": { "classification": "requires-restart" }
            }
        });
        let kube = FakeKube::new().on_get(
            &plan_point_get("apprafter-system", "p-1"),
            FakeReply::Out(platform.to_string()),
        );
        let NamedPlan::Found { detail: plan } =
            read_plan_with(&kube, "apprafter-system", "p-1", &CancellationToken::new())
                .expect("the read")
        else {
            panic!("expected the platform plan");
        };
        assert_eq!(plan.scope.scope_type.as_deref(), Some("platform"));
        assert_eq!(plan.scope.components, ["pg", "redis"]);
        assert!(plan.scope.application.is_none());
        assert!(plan.scope.source_credential.is_none());
        assert_eq!(plan.risks.classifications.len(), 0);
        assert_eq!(
            plan.risks.classification.as_deref(),
            Some("requires-restart")
        );

        let credential = json!({
            "metadata": { "name": "cred-1", "namespace": "default" },
            "spec": {
                "scope": {
                    "type": "sourcecredential",
                    "sourcecredential": { "ref": { "name": "corp", "namespace": "default" } }
                },
                "trigger": { "type": "coverage-removal", "field": "repoPrefixes[0]" }
            }
        });
        let kube = FakeKube::new().on_get(
            &plan_point_get("default", "cred-1"),
            FakeReply::Out(credential.to_string()),
        );
        let NamedPlan::Found { detail: plan } =
            read_plan_with(&kube, "default", "cred-1", &CancellationToken::new())
                .expect("the read")
        else {
            panic!("expected the credential plan");
        };
        let cred = plan.scope.source_credential.expect("the credential ref");
        assert_eq!(cred.name.as_deref(), Some("corp"));
        assert_eq!(cred.namespace.as_deref(), Some("default"));
        assert_eq!(plan.previous_spec_snapshot, None);
    }

    #[test]
    fn previous_spec_snapshot_preserves_null_pin_string_pin_and_omission() {
        for (snapshot, expected) in [
            (Some(json!({ "pin": null })), Some(json!({ "pin": null }))),
            (
                Some(json!({ "pin": "0.2.84" })),
                Some(json!({ "pin": "0.2.84" })),
            ),
            (None, None),
        ] {
            let mut spec = json!({
                "scope": { "type": "platform", "platform": { "components": ["platform-stack"] } },
                "trigger": { "type": "platform-classification", "field": "spec.pin" },
            });
            if let Some(snap) = snapshot {
                spec["previousSpecSnapshot"] = snap;
            }
            let raw = json!({
                "metadata": { "name": "p-snap", "namespace": "apprafter-system" },
                "spec": spec,
            });
            let kube = FakeKube::new().on_get(
                &plan_point_get("apprafter-system", "p-snap"),
                FakeReply::Out(raw.to_string()),
            );
            let NamedPlan::Found { detail } = read_plan_with(
                &kube,
                "apprafter-system",
                "p-snap",
                &CancellationToken::new(),
            )
            .expect("read") else {
                panic!("expected found");
            };
            assert_eq!(detail.previous_spec_snapshot, expected);
            let wire = serde_json::to_value(&detail).unwrap();
            assert_eq!(wire.get("previousSpecSnapshot"), expected.as_ref());
        }
    }
}
