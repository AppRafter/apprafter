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

/// The string at `pointer` in `object`, when it is one.
fn text(object: &Value, pointer: &str) -> Option<String> {
    object
        .pointer(pointer)
        .and_then(Value::as_str)
        .map(str::to_string)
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
}
