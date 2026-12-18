// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! `apprafter migration …` thin wrappers. Track B.1.79 / 2.16b.
//!
//! `list` reads MigrationPlans across **all namespaces** (`-A`)
//! and formats them as a table — platform-scope plans live in
//! `apprafter-system`, app-scope plans (2.16b) live in the
//! Application's own namespace. `approve` resolves the plan's
//! namespace (explicit `-n` wins, else searched from the `-A`
//! listing) and patches `status.phase=approved`. `reject` stays
//! **platform-only** (`apprafter-system`): app-scope plans are
//! rejected by reverting the change in Git, not via this command
//! (approve-only, spec.md §3.8).

use apprafter_core::migration::PendingPlans;
use cli_core::{CliError, Result};
use serde_json::Value;
use tabled::{Table, Tabled};

use crate::commands::k8s_helpers::{
    ensure_kubeconfig_tempfile, kubectl_get_json, kubectl_get_json_cluster_wide,
    kubectl_get_json_cluster_wide_showing_managed_fields, kubectl_merge_patch,
};
use crate::commands::reconcile_timeout::{self, MIGRATION_PLAN_KIND};

const MIGRATION_PLAN_NAMESPACE: &str = "apprafter-system";

#[derive(Tabled)]
struct PlanRow {
    #[tabled(rename = "NAMESPACE")]
    namespace: String,
    #[tabled(rename = "NAME")]
    name: String,
    #[tabled(rename = "SCOPE")]
    scope: String,
    #[tabled(rename = "CLASSIFICATION")]
    classification: String,
    #[tabled(rename = "PHASE")]
    phase: String,
    #[tabled(rename = "CHANGES")]
    changes: String,
}

pub fn list() -> Result<()> {
    let kc = ensure_kubeconfig_tempfile()?;
    // 2.16b: app-scope plans live in the Application's namespace,
    // platform-scope plans in apprafter-system — list every ns, keeping
    // `metadata.managedFields` so active ReconcileTimedOut warnings clear
    // once `migration-controller` writes status again (WI-418).
    let json =
        kubectl_get_json_cluster_wide_showing_managed_fields("migrationplan", None, kc.path())?;
    let items = json
        .as_ref()
        .and_then(|v| v.get("items"))
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();

    if items.is_empty() {
        println!("No MigrationPlans in any namespace.");
        return Ok(());
    }

    let rows: Vec<PlanRow> = items.iter().map(plan_row).collect();
    let has_pending = rows.iter().any(|r| r.phase == "pending-approval");
    println!("{}", Table::new(&rows));
    if has_pending {
        println!();
        println!("Run `apprafter migration show <name>` to inspect full plan details.");
    }

    let events = reconcile_timeout::read_events_cluster_wide(MIGRATION_PLAN_KIND, kc.path());
    let timeouts = migration_reconcile_lines(&items, &events, chrono::Utc::now());
    if !timeouts.is_empty() {
        println!();
        println!("Reconcile:");
        for line in timeouts {
            println!("  {}", cli_core::style::warn(&line));
        }
    }
    Ok(())
}

pub fn show(name: &str, namespace: Option<&str>, as_json: bool) -> Result<()> {
    let kc = ensure_kubeconfig_tempfile()?;
    let ns = if namespace.is_some() {
        resolve_plan_ns(namespace, name, &[])?
    } else {
        let plans = list_plan_name_ns(kc.path())?;
        resolve_plan_ns(None, name, &plans)?
    };
    let Some(plan) = kubectl_get_json("migrationplan", Some(name), Some(&ns), kc.path())? else {
        return Err(CliError::Other(format!(
            "MigrationPlan {ns}/{name} not found"
        )));
    };
    if as_json {
        let rendered = serde_json::to_string_pretty(&plan)
            .map_err(|e| CliError::Other(format!("serialize MigrationPlan JSON: {e}")))?;
        println!("{rendered}");
    } else {
        println!("{}", format_plan_detail(&plan));
    }
    Ok(())
}

/// Active `ReconcileTimedOut` summaries for `items`, sorted deterministically by
/// `namespace/name` (WI-418).
pub(crate) fn migration_reconcile_lines(
    items: &[Value],
    events: &[Value],
    now: chrono::DateTime<chrono::Utc>,
) -> Vec<String> {
    let latest = reconcile_timeout::latest_by_namespaced_name(events, MIGRATION_PLAN_KIND);
    if latest.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
    for item in items {
        let (name, ns) = plan_name_ns(item);
        if let Some(summary) =
            reconcile_timeout::timeout_summary(item, latest.get(&(ns.clone(), name.clone())), now)
        {
            out.push(format!("{ns}/{name}: {summary}"));
        }
    }
    out
}

/// Pure: `namespace/name (classification)` per waiting plan — no parentheses without a
/// classification, `?` for a part the object does not carry. The rows `apprafter status`
/// renders from the core's typed [`PendingPlans`] (WI-1010): the derivation happened once,
/// where the list was read, and no raw Kubernetes list reaches this renderer.
pub(crate) fn plan_rows(pending: &PendingPlans) -> Vec<String> {
    pending
        .plans
        .iter()
        .map(|plan| {
            let namespace = plan.namespace.as_deref().unwrap_or("?");
            let name = plan.name.as_deref().unwrap_or("?");
            match &plan.classification {
                Some(classification) => format!("{namespace}/{name} ({classification})"),
                None => format!("{namespace}/{name}"),
            }
        })
        .collect()
}

/// Extract `(name, namespace)` from a MigrationPlan JSON object.
fn plan_name_ns(plan: &Value) -> (String, String) {
    let name = plan
        .pointer("/metadata/name")
        .and_then(Value::as_str)
        .unwrap_or("?")
        .to_string();
    let namespace = plan
        .pointer("/metadata/namespace")
        .and_then(Value::as_str)
        .unwrap_or("?")
        .to_string();
    (name, namespace)
}

fn format_changes_summary(plan: &Value) -> String {
    if let Some(changes) = plan.pointer("/spec/changes").and_then(Value::as_array) {
        if !changes.is_empty() {
            let kinds: Vec<&str> = changes
                .iter()
                .filter_map(|c| c.get("type").and_then(Value::as_str))
                .collect();
            let preview = if kinds.len() > 2 {
                format!("{}, {} (+{} more)", kinds[0], kinds[1], kinds.len() - 2)
            } else if !kinds.is_empty() {
                kinds.join(", ")
            } else {
                "change".to_string()
            };
            return format!("{}: {preview}", changes.len());
        }
    }
    plan.pointer("/spec/trigger/type")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(|t| format!("1: {t}"))
        .unwrap_or_default()
}

fn plan_row(plan: &Value) -> PlanRow {
    let (name, namespace) = plan_name_ns(plan);
    let scope = plan
        .pointer("/spec/scope/type")
        .and_then(Value::as_str)
        .unwrap_or("?")
        .to_string();
    let classification = plan
        .pointer("/spec/risks/classification")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let phase = plan
        .pointer("/status/phase")
        .and_then(Value::as_str)
        .unwrap_or("pending-approval")
        .to_string();
    let changes = format_changes_summary(plan);
    PlanRow {
        namespace,
        name,
        scope,
        classification,
        phase,
        changes,
    }
}

pub(crate) fn format_plan_detail(plan: &Value) -> String {
    use std::fmt::Write;
    let mut out = String::new();
    let (name, namespace) = plan_name_ns(plan);
    let scope_type = plan
        .pointer("/spec/scope/type")
        .and_then(Value::as_str)
        .unwrap_or("?");
    let scope_detail = match scope_type {
        "application" => {
            let app_ns = plan
                .pointer("/spec/scope/application/ref/namespace")
                .and_then(Value::as_str)
                .unwrap_or(&namespace);
            let app_name = plan
                .pointer("/spec/scope/application/ref/name")
                .and_then(Value::as_str)
                .unwrap_or("?");
            let env = plan
                .pointer("/spec/scope/application/environment")
                .and_then(Value::as_str)
                .filter(|e| !e.is_empty())
                .map(|e| format!(" (env: {e})"))
                .unwrap_or_default();
            format!("application -> {app_ns}/{app_name}{env}")
        }
        "platform" => {
            let comps = plan
                .pointer("/spec/scope/platform/components")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(Value::as_str)
                        .collect::<Vec<_>>()
                        .join(", ")
                })
                .unwrap_or_default();
            if comps.is_empty() {
                "platform".to_string()
            } else {
                format!("platform ({comps})")
            }
        }
        "sourcecredential" => {
            let sc_ns = plan
                .pointer("/spec/scope/sourcecredential/ref/namespace")
                .and_then(Value::as_str)
                .unwrap_or(&namespace);
            let sc_name = plan
                .pointer("/spec/scope/sourcecredential/ref/name")
                .and_then(Value::as_str)
                .unwrap_or("?");
            format!("sourcecredential -> {sc_ns}/{sc_name}")
        }
        other => other.to_string(),
    };
    let phase = plan
        .pointer("/status/phase")
        .and_then(Value::as_str)
        .unwrap_or("pending-approval");
    let _ = writeln!(out, "MigrationPlan: {namespace}/{name}");
    let _ = writeln!(out, "  Phase:       {phase}");
    let _ = writeln!(out, "  Scope:       {scope_detail}");

    let trigger_type = plan
        .pointer("/spec/trigger/type")
        .and_then(Value::as_str)
        .unwrap_or("?");
    let trigger_field = plan
        .pointer("/spec/trigger/field")
        .and_then(Value::as_str)
        .unwrap_or("?");
    let trigger_from = plan.pointer("/spec/trigger/from").and_then(Value::as_str);
    let trigger_to = plan.pointer("/spec/trigger/to").and_then(Value::as_str);
    match (trigger_from, trigger_to) {
        (Some(f), Some(t)) => {
            let _ = writeln!(
                out,
                "  Trigger:     {trigger_type} on {trigger_field} ({f} -> {t})"
            );
        }
        _ => {
            let _ = writeln!(out, "  Trigger:     {trigger_type} on {trigger_field}");
        }
    }

    if let Some(risks) = plan.pointer("/spec/risks") {
        let primary = risks
            .get("classification")
            .and_then(Value::as_str)
            .unwrap_or("?");
        let classes = risks
            .get("classifications")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join(", ")
            })
            .filter(|s| !s.is_empty());
        let mut flags = Vec::new();
        if risks.get("downtime").and_then(Value::as_bool) == Some(true) {
            flags.push("downtime");
        }
        if risks.get("dataLoss").and_then(Value::as_bool) == Some(true) {
            flags.push("data-loss");
        }
        if risks.get("breakingChange").and_then(Value::as_bool) == Some(true) {
            flags.push("breaking-change");
        }
        let class_line = match classes {
            Some(c) if c != primary => format!("{primary} (all: {c})"),
            _ => primary.to_string(),
        };
        let flag_suffix = if flags.is_empty() {
            String::new()
        } else {
            format!(" [{}]", flags.join(", "))
        };
        let _ = writeln!(out, "  Risks:       {class_line}{flag_suffix}");
    }

    if let Some(changes) = plan.pointer("/spec/changes").and_then(Value::as_array) {
        if !changes.is_empty() {
            let _ = writeln!(out);
            let _ = writeln!(out, "Changes ({}):", changes.len());
            for (idx, ch) in changes.iter().enumerate() {
                let kind = ch.get("type").and_then(Value::as_str).unwrap_or("?");
                let field = ch.get("field").and_then(Value::as_str).unwrap_or("?");
                let class = ch
                    .get("classification")
                    .and_then(Value::as_str)
                    .unwrap_or("?");
                let from = ch.get("from").and_then(Value::as_str).unwrap_or("?");
                let to = ch.get("to").and_then(Value::as_str).unwrap_or("?");
                let _ = writeln!(
                    out,
                    "  {}. [{class}] {kind} on {field}: {from} -> {to}",
                    idx + 1
                );
                if let Some(summary) = ch
                    .get("summary")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                {
                    let _ = writeln!(out, "     {summary}");
                }
            }
        }
    }

    if let Some(steps) = plan.pointer("/spec/plan").and_then(Value::as_array) {
        if !steps.is_empty() {
            let executed = plan
                .pointer("/status/executedSteps")
                .and_then(Value::as_array);
            let _ = writeln!(out);
            let _ = writeln!(out, "Execution Steps ({}):", steps.len());
            for step in steps {
                let num = step.get("step").and_then(Value::as_u64).unwrap_or(0);
                let action = step.get("action").and_then(Value::as_str).unwrap_or("?");
                let outcome = executed
                    .and_then(|arr| {
                        arr.iter()
                            .find(|e| e.get("step").and_then(Value::as_u64) == Some(num))
                            .and_then(|e| e.get("outcome").and_then(Value::as_str))
                    })
                    .unwrap_or("pending");
                let _ = writeln!(out, "  {num}. [{outcome}] {action}");
            }
        }
    }

    if let Some(err) = plan
        .pointer("/status/error")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
    {
        let _ = writeln!(out);
        let _ = writeln!(out, "Status Error: {err}");
    }

    if phase == "pending-approval" {
        let _ = writeln!(out);
        let _ = write!(
            out,
            "Next step: `apprafter migration approve {name} -n {namespace}`"
        );
        if scope_type == "platform" {
            let _ = write!(out, "  (or `apprafter migration reject {name}`)");
        }
    } else if out.ends_with('\n') {
        out.pop();
    }

    out
}

/// Resolve which namespace a MigrationPlan `name` lives in.
///
/// * An explicit `-n/--namespace` (`explicit`) always wins — the
///   caller asked for a specific namespace, so we honour it even
///   if the name isn't in the discovered listing (the plan may
///   have appeared between the list and the patch).
/// * Otherwise the `(name, namespace)` pairs from the `-A`
///   listing are searched:
///   * exactly one match → that namespace,
///   * zero matches → an actionable "not found" error,
///   * 2+ matches (same name in different namespaces) → an error
///     that lists the candidate namespaces and asks for `-n`.
///
/// Pure (no I/O) so it is unit-testable without a cluster.
fn resolve_plan_ns(
    explicit: Option<&str>,
    name: &str,
    plans: &[(String, String)],
) -> Result<String> {
    if let Some(ns) = explicit {
        return Ok(ns.to_string());
    }
    let matches: Vec<&str> = plans
        .iter()
        .filter(|(n, _)| n == name)
        .map(|(_, ns)| ns.as_str())
        .collect();
    match matches.as_slice() {
        [] => Err(CliError::Other(format!(
            "no MigrationPlan named '{name}' found in any namespace; \
             run `apprafter migration list` to see available plans"
        ))),
        [ns] => Ok((*ns).to_string()),
        many => Err(CliError::Other(format!(
            "MigrationPlan '{name}' exists in multiple namespaces ({}); \
             disambiguate with `apprafter migration approve {name} -n <namespace>`",
            many.join(", ")
        ))),
    }
}

/// Collect `(name, namespace)` pairs for every MigrationPlan
/// across all namespaces. Used by `approve` to resolve the
/// namespace of a plan referenced by bare name.
fn list_plan_name_ns(kubeconfig_path: &std::path::Path) -> Result<Vec<(String, String)>> {
    let json = kubectl_get_json_cluster_wide("migrationplan", None, kubeconfig_path)?;
    let items = json
        .as_ref()
        .and_then(|v| v.get("items"))
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    Ok(items.iter().map(plan_name_ns).collect())
}

pub fn approve(name: &str, namespace: Option<&str>) -> Result<()> {
    let kc = ensure_kubeconfig_tempfile()?;
    // 2.16b: a plan named on the CLI may be platform-scope
    // (apprafter-system) or app-scope (the app's namespace).
    // Explicit `-n` wins; else find it in the cluster-wide list.
    let ns = if namespace.is_some() {
        resolve_plan_ns(namespace, name, &[])?
    } else {
        let plans = list_plan_name_ns(kc.path())?;
        resolve_plan_ns(None, name, &plans)?
    };
    kubectl_merge_patch(
        "migrationplan",
        name,
        Some(&ns),
        Some("status"),
        r#"{"status":{"phase":"approved"}}"#,
        kc.path(),
    )?;
    println!("Approved MigrationPlan {ns}/{name}.");
    println!(
        "MigrationController will transition through executing → completed; the \
         PlatformController's next reconcile sees completed and proceeds with the bump."
    );
    Ok(())
}

pub fn reject(name: &str) -> Result<()> {
    let kc = ensure_kubeconfig_tempfile()?;
    // 2.16b: `reject` targets platform plans only (apprafter-system).
    // App-scope plans are rejected by reverting the change in Git,
    // not via this command (approve-only, spec.md §3.8). If the
    // named plan isn't in apprafter-system but DOES exist in an
    // app namespace, guide the user to Git instead of a confusing
    // apiserver NotFound.
    let plans = list_plan_name_ns(kc.path())?;
    let in_platform_ns = plans
        .iter()
        .any(|(n, ns)| n == name && ns == MIGRATION_PLAN_NAMESPACE);
    let app_namespaces: Vec<&str> = plans
        .iter()
        .filter(|(n, ns)| n == name && ns != MIGRATION_PLAN_NAMESPACE)
        .map(|(_, ns)| ns.as_str())
        .collect();
    if !in_platform_ns && !app_namespaces.is_empty() {
        return Err(CliError::Other(format!(
            "MigrationPlan '{name}' is app-scope (namespace: {}); app-scope plans are \
             rejected by reverting the change in Git, not via this command",
            app_namespaces.join(", ")
        )));
    }

    // Webhook denies application-scope rejects per ADR 0027;
    // platform-scope succeeds + PlatformMigrationStrategy.reject
    // reverts spec.pin to previousSpecSnapshot.pin. The CLI
    // just forwards the patch and surfaces whatever the
    // apiserver returns — the message body already contains
    // the ADR-0027 hint when the denial fires (walk-fix #2).
    kubectl_merge_patch(
        "migrationplan",
        name,
        Some(MIGRATION_PLAN_NAMESPACE),
        Some("status"),
        r#"{"status":{"phase":"rejected"}}"#,
        kc.path(),
    )?;
    println!("Rejected MigrationPlan {MIGRATION_PLAN_NAMESPACE}/{name}.");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use apprafter_core::migration::pending_plans;
    use serde_json::json;

    // ---- 2.23a: the slice `apprafter status` lifts from here ----

    /// The rows `apprafter status` prints (WI-1010): the core's one derivation
    /// ([`pending_plans`]) off the raw list, then [`plan_rows`] — the exact path the
    /// command's pending section now runs, with the derivation at the read and the
    /// renderer holding only the typed `PendingPlans`.
    fn pending_plan_rows(items: &[Value]) -> Vec<String> {
        plan_rows(&pending_plans(items))
    }

    fn plan(name: &str, ns: &str, phase: Option<&str>) -> Value {
        let mut v = json!({
            "metadata": { "name": name, "namespace": ns },
            "spec": { "risks": { "classification": "data-migration" } },
        });
        if let Some(phase) = phase {
            v["status"] = json!({ "phase": phase });
        }
        v
    }

    #[test]
    fn pending_plan_rows_keeps_only_what_is_still_waiting() {
        // A mixed list is the whole point: the operator prunes terminal
        // plans on a reconcile, so `approved` / `rejected` / `completed`
        // are routinely still present. Reporting one as outstanding sends
        // an operator to approve something already decided.
        let items = vec![
            plan("waiting", "demo", None),
            plan("also-waiting", "apprafter-system", Some("pending-approval")),
            plan("done", "demo", Some("completed")),
            plan("nope", "demo", Some("rejected")),
            plan("yes", "demo", Some("approved")),
        ];
        let rows = pending_plan_rows(&items);
        assert_eq!(rows.len(), 2, "{rows:?}");
        assert!(rows.iter().any(|r| r.contains("demo/waiting")), "{rows:?}");
        assert!(
            rows.iter()
                .any(|r| r.contains("apprafter-system/also-waiting")),
            "{rows:?}"
        );
    }

    #[test]
    fn a_pending_row_names_the_plan_and_its_classification() {
        let rows = pending_plan_rows(&[plan("web-abc", "demo", None)]);
        assert_eq!(rows, vec!["demo/web-abc (data-migration)".to_string()]);
    }

    #[test]
    fn a_pending_row_without_a_classification_still_renders() {
        let bare = json!({ "metadata": { "name": "p", "namespace": "demo" } });
        assert_eq!(pending_plan_rows(&[bare]), vec!["demo/p".to_string()]);
    }

    #[test]
    fn nothing_pending_is_an_empty_list_not_a_row() {
        assert!(pending_plan_rows(&[]).is_empty());
        assert!(pending_plan_rows(&[plan("done", "demo", Some("completed"))]).is_empty());
    }

    #[test]
    fn plan_row_defaults_to_pending_approval_when_status_missing() {
        // Freshly-created MigrationPlan has no status yet —
        // CLI displays `pending-approval` as the implicit
        // initial phase (matches what MigrationController
        // would treat the empty phase as).
        let plan = json!({
            "metadata": { "name": "x" },
            "spec": {
                "scope": { "type": "platform" },
                "risks": { "classification": "breaking" }
            }
        });
        let row = plan_row(&plan);
        assert_eq!(row.phase, "pending-approval");
    }

    #[test]
    fn plan_row_extracts_all_columns() {
        let plan = json!({
            "metadata": { "name": "platform-0-1-35-to-0-1-36", "namespace": "apprafter-system" },
            "spec": {
                "scope": { "type": "platform" },
                "risks": { "classification": "breaking" }
            },
            "status": { "phase": "rejected" }
        });
        let row = plan_row(&plan);
        assert_eq!(row.namespace, "apprafter-system");
        assert_eq!(row.name, "platform-0-1-35-to-0-1-36");
        assert_eq!(row.scope, "platform");
        assert_eq!(row.classification, "breaking");
        assert_eq!(row.phase, "rejected");
    }

    #[test]
    fn plan_row_extracts_app_scope_namespace() {
        // 2.16b: app-scope plans live in the app's namespace.
        let plan = json!({
            "metadata": { "name": "app-web-0-1-to-0-2", "namespace": "team-a" },
            "spec": {
                "scope": { "type": "application" },
                "risks": { "classification": "additive" }
            },
            "status": { "phase": "pending-approval" }
        });
        let row = plan_row(&plan);
        assert_eq!(row.namespace, "team-a");
        assert_eq!(row.scope, "application");
    }

    #[test]
    fn plan_row_renders_sourcecredential_scope_without_hard_assuming_application() {
        // 2.16b-sc: a sourcecredential-scope plan carries
        // `scope.type="sourcecredential"` + `scope.sourcecredential.ref`
        // and NO `scope.application` / `scope.environment`. The SCOPE
        // column reads `.spec.scope.type` generically, so it renders
        // `sourcecredential` and never touches the absent app fields —
        // no panic, no empty misrender. The plan lives in the
        // SourceCredential's namespace (apprafter-system).
        let plan = json!({
            "metadata": { "name": "srccred-acme-narrow-abc123", "namespace": "apprafter-system" },
            "spec": {
                "scope": {
                    "type": "sourcecredential",
                    "sourcecredential": {
                        "ref": { "name": "acme", "namespace": "apprafter-system" }
                    }
                },
                "risks": { "classification": "security-boundary" }
            },
            "status": { "phase": "pending-approval" }
        });
        let row = plan_row(&plan);
        assert_eq!(row.namespace, "apprafter-system");
        assert_eq!(row.name, "srccred-acme-narrow-abc123");
        assert_eq!(row.scope, "sourcecredential");
        assert_eq!(row.classification, "security-boundary");
        assert_eq!(row.phase, "pending-approval");
    }

    #[test]
    fn resolve_plan_ns_handles_sourcecredential_scope_plan() {
        // `approve` resolves the plan's namespace purely from the
        // `(name, namespace)` listing — it never reads `.spec.scope`,
        // so a sourcecredential-scope plan (which has no
        // `scope.application`) resolves its namespace exactly like any
        // other. A sourcecredential plan lives in apprafter-system.
        let plans = vec![
            (
                "srccred-acme-narrow-abc123".to_string(),
                "apprafter-system".to_string(),
            ),
            ("app-web-0-1-to-0-2".to_string(), "team-a".to_string()),
        ];
        assert_eq!(
            resolve_plan_ns(None, "srccred-acme-narrow-abc123", &plans).unwrap(),
            "apprafter-system"
        );
    }

    #[test]
    fn resolve_plan_namespace_prefers_explicit_then_searches() {
        // explicit -n wins even if the name isn't in the list
        assert_eq!(
            resolve_plan_ns(Some("team-a"), "p1", &[]).unwrap(),
            "team-a"
        );
        // else find by name across (name, ns) pairs
        let plans = vec![
            ("p1".to_string(), "team-a".to_string()),
            ("p2".to_string(), "apprafter-system".to_string()),
        ];
        assert_eq!(
            resolve_plan_ns(None, "p2", &plans).unwrap(),
            "apprafter-system"
        );
        // not found → Err
        assert!(resolve_plan_ns(None, "nope", &plans).is_err());
        // ambiguous (same name in 2 ns) → Err asking for -n
        let dup = vec![
            ("p1".to_string(), "team-a".to_string()),
            ("p1".to_string(), "team-b".to_string()),
        ];
        assert!(resolve_plan_ns(None, "p1", &dup).is_err());
    }

    #[test]
    fn resolve_plan_ns_ambiguous_error_lists_namespaces_and_flag() {
        let dup = vec![
            ("p1".to_string(), "team-a".to_string()),
            ("p1".to_string(), "team-b".to_string()),
        ];
        let err = resolve_plan_ns(None, "p1", &dup).unwrap_err().to_string();
        // actionable: names the plan, both namespaces, and the -n flag
        assert!(err.contains("p1"), "err should name the plan: {err}");
        assert!(err.contains("team-a"), "err should list ns: {err}");
        assert!(err.contains("team-b"), "err should list ns: {err}");
        assert!(err.contains("-n"), "err should point to -n: {err}");
    }

    #[test]
    fn resolve_plan_ns_not_found_error_names_the_plan() {
        let err = resolve_plan_ns(None, "ghost", &[]).unwrap_err().to_string();
        assert!(err.contains("ghost"), "err should name the plan: {err}");
    }

    /// D.5-d1: a part the object does not carry reads `?`, as `migration list` reads it.
    #[test]
    fn a_pending_row_without_a_name_or_namespace_says_so() {
        assert_eq!(
            pending_plan_rows(&[json!({ "spec": {} })]),
            vec!["?/?".to_string()]
        );
    }

    #[test]
    fn migration_reconcile_lines_keep_namespaces_distinct_and_clear_on_status_write() {
        use chrono::TimeZone;
        let now = chrono::Utc.with_ymd_and_hms(2026, 10, 2, 12, 0, 0).unwrap();
        let plan_a =
            json!({ "metadata": { "name": "upgrade", "namespace": "apps-a", "uid": "u-a" } });
        let plan_b = json!({
            "metadata": {
                "name": "upgrade",
                "namespace": "apps-b",
                "uid": "u-b",
                "managedFields": [{
                    "manager": "migration-controller",
                    "operation": "Apply",
                    "subresource": "status",
                    "time": "2026-10-02T11:58:00Z"
                }]
            }
        });
        let ev_a = json!({
            "type": "Warning", "reason": "ReconcileTimedOut", "eventTime": "2026-10-02T11:56:00Z",
            "reportingController": "apprafter-migration-controller",
            "note": "MigrationPlan reconcile did not finish within 190s: abandoned",
            "regarding": { "apiVersion": "apprafter.io/v1alpha1", "kind": "MigrationPlan", "name": "upgrade", "namespace": "apps-a", "uid": "u-a" }
        });
        let ev_b = json!({
            "type": "Warning", "reason": "ReconcileTimedOut", "eventTime": "2026-10-02T11:56:00Z",
            "reportingController": "apprafter-migration-controller",
            "note": "MigrationPlan reconcile did not finish within 190s: abandoned",
            "regarding": { "apiVersion": "apprafter.io/v1alpha1", "kind": "MigrationPlan", "name": "upgrade", "namespace": "apps-b", "uid": "u-b" }
        });
        let lines = migration_reconcile_lines(&[plan_a, plan_b], &[ev_a, ev_b], now);
        assert_eq!(
            lines,
            vec!["apps-a/upgrade: last timed out 4 minutes ago (did not finish within 190s); the operator retries on its own"]
        );
    }

    #[test]
    fn format_plan_detail_renders_changes_risks_steps_and_next_step() {
        let mp = json!({
            "metadata": { "name": "web-mig-1", "namespace": "team-a" },
            "spec": {
                "scope": {
                    "type": "application",
                    "application": {
                        "ref": { "namespace": "team-a", "name": "web" },
                        "environment": "prod"
                    }
                },
                "trigger": {
                    "type": "database-remove",
                    "field": "spec.needs.pg",
                    "from": "pg",
                    "to": "none"
                },
                "risks": {
                    "classification": "data-migration",
                    "classifications": ["data-migration", "security-boundary"],
                    "dataLoss": true,
                    "downtime": true
                },
                "changes": [
                    {
                        "type": "database-remove",
                        "field": "spec.needs.pg",
                        "classification": "data-migration",
                        "from": "pg",
                        "to": "none",
                        "summary": "Detaches shared PostgreSQL claim"
                    },
                    {
                        "type": "jetstream-foreign-subject",
                        "field": "spec.needs.jetstream",
                        "classification": "security-boundary",
                        "from": "web.>",
                        "to": "other.>"
                    }
                ],
                "plan": [
                    { "step": 1, "action": "snapshot-retained-claim" }
                ]
            },
            "status": {
                "phase": "pending-approval",
                "executedSteps": []
            }
        });
        let detail = format_plan_detail(&mp);
        assert!(detail.contains("MigrationPlan: team-a/web-mig-1"));
        assert!(detail.contains("application -> team-a/web (env: prod)"));
        assert!(detail.contains("data-migration (all: data-migration, security-boundary)"));
        assert!(detail.contains("[downtime, data-loss]"));
        assert!(detail.contains("Changes (2):"));
        assert!(detail.contains("Detaches shared PostgreSQL claim"));
        assert!(detail.contains("Execution Steps (1):"));
        assert!(detail.contains("apprafter migration approve web-mig-1 -n team-a"));
        assert!(!detail.contains("migration reject"));

        let row = plan_row(&mp);
        assert_eq!(row.changes, "2: database-remove, jetstream-foreign-subject");
    }

    #[test]
    fn format_plan_detail_platform_pending_shows_reject_hint() {
        let mp = json!({
            "metadata": { "name": "plat-1", "namespace": "apprafter-system" },
            "spec": {
                "scope": { "type": "platform", "platform": { "components": ["cilium"] } },
                "trigger": { "type": "version-bump", "field": "spec.targetVersion", "from": "0.2.80", "to": "0.2.83" },
                "risks": { "classification": "breaking", "breakingChange": true },
                "plan": [{ "step": 1, "action": "unpin-component" }]
            },
            "status": {
                "phase": "pending-approval",
                "executedSteps": [{ "step": 1, "outcome": "succeeded" }]
            }
        });
        let detail = format_plan_detail(&mp);
        assert!(detail.contains("platform (cilium)"));
        assert!(detail.contains("1. [succeeded] unpin-component"));
        assert!(detail.contains("apprafter migration reject plat-1"));
    }
}
