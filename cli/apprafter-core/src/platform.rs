// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The platform's own record — the one `PlatformStack` the operator keeps — read once (D.5
//! overview B11, B12, B13).
//!
//! [`read_with`] makes one `get` and returns the whole [`PlatformReport`]: `platform status`
//! prints its detail view from it, `platform autoscale show` and `platform env show` their
//! cluster defaults, and the desktop's Platform screen shows it. [`view_with`] reads the same
//! object for `status`, which composes the part both commands share ([`PlatformStackView`]) and
//! never reads the stack twice. A report holds facts as the cluster wrote them — versions,
//! conditions, raw RFC 3339 times — and never a sentence: each client words them (B5, B17).
//! Nothing here reads a clock or ages a fact, so these reads take no `now` (B62 is for the
//! reads that filter or age).

use std::cmp::Ordering;
use std::collections::BTreeMap;

use crate::cancel::CancellationToken;
use crate::cluster::ClusterAccess;
use crate::context::Context;
use crate::error::{CoreError, CoreResult};
use crate::kube::{Kube, KubeGet, KubeList, KubeScope};
use crate::target_ref::TargetRef;
use chrono::{DateTime, FixedOffset};
use serde::Serialize;
use serde_json::Value;

#[cfg(test)]
mod tests;

/// The stack's name: a cluster has one.
pub const NAME: &str = "default";
/// The stack's namespace.
pub const NAMESPACE: &str = "apprafter-system";
/// Argo CD namespace where umbrella-chart component Applications live.
pub const ARGOCD_NAMESPACE: &str = "argocd";
/// Label stamped by `platform-stack` on every component Argo CD `Application`.
pub const COMPONENT_APP_LABEL: &str = "apprafter.io/component";
/// The one read (B11): `kubectl get platformstack default -n apprafter-system -o json`, the
/// CLI's argv since 2.23a.
pub const STACK: KubeGet<'static> = KubeGet {
    resource: "platformstack",
    name: Some(NAME),
    scope: KubeScope::Namespace(NAMESPACE),
};
/// Fallback read when `PlatformStack.status` does not report component versions yet:
/// `kubectl get application.argoproj.io -l apprafter.io/component -n argocd -o json`.
pub const COMPONENT_APPLICATIONS: KubeList<'static> = KubeList {
    resource: "application.argoproj.io",
    selector: COMPONENT_APP_LABEL,
    scope: KubeScope::Namespace(ARGOCD_NAMESPACE),
};

/// The first platform release whose operator writes `BackupHealthy` and `BackupRetention`
/// (operator v0.2.52; a test checks the chart's compatibility record).
pub const BACKUP_CONDITIONS_SINCE: &str = "0.2.80";

/// The first platform release whose operator writes `ReconcileStalled` (WI-400; a test checks
/// the chart's compatibility record).
pub const RECONCILE_STALLED_SINCE: &str = "0.2.81";

/// What a condition's `status: "True"` MEANS. Read from the platform-stack controller, which is
/// the only writer of these.
///
/// Polarity is not decoration. `apprafter status` shows the conditions worth a reader's
/// attention, and the obvious filter — "anything not `True`" — is exactly backwards for half of
/// this list: `YankedVersion` and `NodeDiskPressure` are bad news *because* they are `True`, so
/// that filter hides the two conditions a reader most needs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum ConditionPolarity {
    /// `True` is healthy — surface when it is anything else.
    Positive,
    /// `True` is the problem — surface only when it is `True`.
    Negative,
    /// Real, but reported better somewhere else in the same output, so surfacing it there
    /// would be a second vaguer copy of a fact the reader already has a line above.
    ReportedElsewhere,
}

/// Classify a condition type, or `None` if this build has never heard of it.
///
/// `None` is not "ignore": an unclassified condition is always surfaced (the CLI's
/// `unhealthy_condition_rows`). The operator is a separate cargo workspace, so this list cannot
/// be derived at compile time; a test asserts it covers every type the controller writes, so
/// growing one there forces a decision here.
pub fn condition_polarity(type_: &str) -> Option<ConditionPolarity> {
    match type_ {
        // `Ready` mirrors the parent platform Application's health, and
        // `Synced` its agreement with the desired state: True is the
        // good news on both.
        "Ready" | "Synced" | "UpstreamReachable" => Some(ConditionPolarity::Positive),
        // `UnauthorizedSourceModification=True` means a foreign writer
        // WAS detected on `spec.source`. Reading it as positive is how
        // the roll-up came to call a clean cluster unhealthy.
        // `ReconcileStalled=True` (WI-400): the operator's last reconcile
        // of the stack was abandoned at its deadline, so every other row is
        // from the last one that finished. Absent on a healthy stack.
        "YankedVersion"
        | "NodeDiskPressure"
        | "UnauthorizedSourceModification"
        | "ReconcileStalled" => Some(ConditionPolarity::Negative),
        // On the version line.
        "UpgradeAvailable" => Some(ConditionPolarity::ReportedElsewhere),
        // Gets its own section, which names the plans rather than just
        // asserting that some exist.
        "MigrationPending" => Some(ConditionPolarity::ReportedElsewhere),
        // Positive (`True` is healthy), but `apprafter status` gives backups
        // a line of its own that says it in plain words and points to
        // `backup status`, so a table row would be a second copy of the same
        // fact.
        "BackupHealthy" => Some(ConditionPolarity::ReportedElsewhere),
        // Retention, on a line of its own under Backups when it needs the
        // reader, which knows when a `False` is a choice and when it is not.
        "BackupRetention" => Some(ConditionPolarity::ReportedElsewhere),
        _ => None,
    }
}

/// What `read_with` returns: the one PlatformStack, read once (B11).
#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct PlatformReport {
    /// `None`: the cluster answered and holds no PlatformStack — bootstrap has not finished
    /// (the desktop's `not_bootstrapped`, B78).
    pub stack: Option<PlatformDetail>,
}

/// Everything the PlatformStack says, as `platform status` shows it.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct PlatformDetail {
    /// The part `status` shares (B12).
    pub view: PlatformStackView,
    /// `spec.values.tier`.
    pub tier: Option<i64>,
    /// `spec.channel`.
    pub channel: Option<String>,
    /// `spec.pin`: the release the stack is held at.
    pub pin: Option<String>,
    /// `spec.autoUpgrade`.
    pub auto_upgrade: Option<bool>,
    /// `status.versionHistory`, newest first (by `appliedAt`; an entry whose time is missing or
    /// does not parse after every one that does, in the stack's order). All of it: a client
    /// shows as many as it has room for.
    pub history: Vec<HistoryEntry>,
    /// The platform's components (B13).
    pub components: Components,
    /// The cluster-wide defaults `platform autoscale` and `platform env` set.
    pub defaults: ClusterDefaults,
}

/// What the stack says that `status` and `platform status` both show (B12). `status` reads it
/// with [`view_with`] and never reads the stack twice.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct PlatformStackView {
    pub versions: Versions,
    /// Every condition, in the stack's order.
    pub conditions: Vec<ConditionView>,
    pub backups: BackupFacts,
}

/// The four versions the operator reports, as it wrote them.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct Versions {
    /// `status.currentVersion`: the release the cluster runs.
    pub current: Option<String>,
    /// `status.targetVersion`: the release the operator rolls to.
    pub target: Option<String>,
    /// `status.availableVersion`: the channel's newest release the resolver may pick.
    pub available: Option<String>,
    /// `status.lastUpstreamCheck`.
    pub last_upstream_check: Option<String>,
}

/// One condition as the operator wrote it, with what `True` means for it.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct ConditionView {
    /// The operator's words: empty where it wrote none.
    #[serde(rename = "type")]
    pub type_: String,
    pub status: String,
    pub reason: String,
    pub message: String,
    /// `None` for a type this build does not know, which a client always shows.
    pub polarity: Option<ConditionPolarity>,
    /// Left on the stack by a newer release before a rollback: the running release's operator
    /// carries it forward and re-evaluates nothing — `BackupHealthy` and `BackupRetention`
    /// before [`BACKUP_CONDITIONS_SINCE`], `ReconcileStalled` before
    /// [`RECONCILE_STALLED_SINCE`].
    pub not_current: bool,
    /// `lastTransitionTime`.
    pub last_transition: Option<String>,
}

/// What the stack says about backups, for `status`'s backup line (d5-d2a builds it from these,
/// the two backup conditions and the runner's own record).
#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct BackupFacts {
    /// `spec.backup.enabled`.
    pub enabled: bool,
    /// Whether the release the cluster runs is new enough that its operator writes the backup
    /// conditions: `false` before [`BACKUP_CONDITIONS_SINCE`] (a backup condition on the stack
    /// was then left by a newer operator, and is not current). A version that does not parse
    /// proves nothing: `true`. It does not say that a backup condition is there.
    pub operator_reports: bool,
    /// `apprafter.io/last-prune`: when `apprafter backup prune` last ran against this cluster.
    pub last_prune: Option<String>,
}

/// One entry of `status.versionHistory`.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct HistoryEntry {
    pub version: String,
    /// `appliedAt` as written, which may not be a time; `None` when there is none.
    pub applied_at: Option<String>,
    pub outcome: String,
}

/// The platform's components (B13): the versions the operator reports and the pins
/// `platform freeze` set.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct Components {
    /// `status.componentVersions` named a version for at least one component. When it did
    /// not, a client says so ("not reported by the operator"), never an empty table.
    pub versions_reported: bool,
    /// The union of the `status.componentVersions` and `spec.overrides` keys, by name.
    pub rows: Vec<Component>,
}

/// One component.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct Component {
    pub name: String,
    /// What `status.componentVersions` says; `None` when it says nothing (or an empty string).
    pub version: Option<String>,
    /// `spec.overrides.<name>.pin`: the version `platform freeze` holds it at.
    pub frozen_at: Option<String>,
}

/// The cluster-wide defaults.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct ClusterDefaults {
    /// `spec.resources.autoscale.mode`; `None` is the operator's default.
    pub autoscale: Option<String>,
    /// `spec.defaultEnvironment`.
    pub default_environment: Option<String>,
}

/// The desktop's read (B60): one access to the target's cluster, opened for this read and
/// dropped with it (its kubeconfig copy removed), then [`read_with`].
pub fn read(
    ctx: &Context,
    target: &TargetRef,
    cancel: &CancellationToken,
) -> CoreResult<PlatformReport> {
    let access = ClusterAccess::open(ctx, target, cancel)?;
    read_with(access.kube(), cancel)
}

/// B11: one `get` of the stack over an open access, and the whole report from it. When the
/// operator does not report component versions on `PlatformStack.status` yet, also lists
/// Argo CD `Application`s labeled `apprafter.io/component` in `argocd` (degrading gracefully on
/// non-cancel errors so RBAC restrictions never break the stack read). A stack that is not there is
/// `stack: None`, never an error; a cluster that cannot be read is the read's own error — kubectl's
/// `CliError::Kubectl` as it said it, or our own deadline's `unreachable` (B8 (4)).
pub fn read_with(kube: &dyn Kube, cancel: &CancellationToken) -> CoreResult<PlatformReport> {
    let Some(stack) = kube.get(&STACK, cancel)? else {
        return Ok(PlatformReport { stack: None });
    };
    let mut d = detail(&stack);
    if !d.components.versions_reported {
        match kube.list(&COMPONENT_APPLICATIONS, cancel) {
            Ok(items) => {
                d.components = merge_argocd_components(d.components, &items);
            }
            Err(CoreError::Cancelled) => return Err(CoreError::Cancelled),
            Err(_) => {}
        }
    }
    Ok(PlatformReport { stack: Some(d) })
}

/// Strictly one `get` of the stack for commands (`autoscale show`, `env show`) that only need
/// [`ClusterDefaults`] and never inspect component versions.
pub fn read_defaults_with(
    kube: &dyn Kube,
    cancel: &CancellationToken,
) -> CoreResult<ClusterDefaults> {
    Ok(kube
        .get(&STACK, cancel)?
        .map(|stack| detail(&stack).defaults)
        .unwrap_or_default())
}

/// B12: the same one `get`, for `status`, which shows the shared part only.
pub fn view_with(
    kube: &dyn Kube,
    cancel: &CancellationToken,
) -> CoreResult<Option<PlatformStackView>> {
    Ok(kube.get(&STACK, cancel)?.map(|stack| view(&stack)))
}

/// Everything `stack` — the object `kubectl get platformstack … -o json` prints — says.
pub fn detail(stack: &Value) -> PlatformDetail {
    let text = |pointer: &str| {
        stack
            .pointer(pointer)
            .and_then(Value::as_str)
            .map(str::to_string)
    };
    PlatformDetail {
        view: view(stack),
        tier: stack.pointer("/spec/values/tier").and_then(Value::as_i64),
        channel: text("/spec/channel"),
        pin: text("/spec/pin"),
        auto_upgrade: stack.pointer("/spec/autoUpgrade").and_then(Value::as_bool),
        history: history(stack),
        components: components(stack),
        defaults: ClusterDefaults {
            autoscale: text("/spec/resources/autoscale/mode"),
            default_environment: text("/spec/defaultEnvironment"),
        },
    }
}

/// The part of `stack` that `status` shares with `platform status` (B12).
pub fn view(stack: &Value) -> PlatformStackView {
    let text = |pointer: &str| {
        stack
            .pointer(pointer)
            .and_then(Value::as_str)
            .map(str::to_string)
    };
    let backups_reported = predates(stack, BACKUP_CONDITIONS_SINCE).is_none();
    let stalls_reported = predates(stack, RECONCILE_STALLED_SINCE).is_none();
    let conditions = stack
        .pointer("/status/conditions")
        .and_then(Value::as_array)
        .map(|list| {
            list.iter()
                .map(|c| condition(c, backups_reported, stalls_reported))
                .collect()
        })
        .unwrap_or_default();
    let enabled = stack
        .pointer("/spec/backup/enabled")
        .and_then(Value::as_bool);
    PlatformStackView {
        versions: Versions {
            current: text("/status/currentVersion"),
            target: text("/status/targetVersion"),
            available: text("/status/availableVersion"),
            last_upstream_check: text("/status/lastUpstreamCheck"),
        },
        conditions,
        backups: BackupFacts {
            enabled: enabled.unwrap_or(false),
            operator_reports: backups_reported,
            last_prune: text("/metadata/annotations/apprafter.io~1last-prune"),
        },
    }
}

/// The release the stack runs, when it is older than `since` — the first release whose operator
/// writes some condition: one such condition on the stack was then left by a newer operator
/// before a rollback, carried forward untouched in every status write, and re-evaluated by
/// nothing. `None` when the release is not older, or when either version does not parse (a
/// branch, an unset field): that proves nothing, and the condition is read as current.
pub fn predates<'a>(stack: &'a Value, since: &str) -> Option<&'a str> {
    let current = stack
        .pointer("/status/currentVersion")
        .and_then(Value::as_str)?;
    let version = semver::Version::parse(current.trim_start_matches('v')).ok()?;
    let since = semver::Version::parse(since).ok()?;
    (version < since).then_some(current)
}

/// One condition, with its polarity and its not-current mark.
fn condition(c: &Value, backups_reported: bool, stalls_reported: bool) -> ConditionView {
    let field = |k: &str| c.get(k).and_then(Value::as_str).unwrap_or("").to_string();
    let type_ = field("type");
    let not_current = match type_.as_str() {
        "BackupHealthy" | "BackupRetention" => !backups_reported,
        "ReconcileStalled" => !stalls_reported,
        _ => false,
    };
    ConditionView {
        polarity: condition_polarity(&type_),
        not_current,
        status: field("status"),
        reason: field("reason"),
        message: field("message"),
        last_transition: c
            .get("lastTransitionTime")
            .and_then(Value::as_str)
            .map(str::to_string),
        type_,
    }
}

/// `status.versionHistory`, newest first: the CLI's order since B.1.79, a stable sort.
fn history(stack: &Value) -> Vec<HistoryEntry> {
    let mut entries: Vec<&Value> = stack
        .pointer("/status/versionHistory")
        .and_then(Value::as_array)
        .map(|list| list.iter().collect())
        .unwrap_or_default();
    entries.sort_by(|a, b| match (applied_at(a), applied_at(b)) {
        (Some(a), Some(b)) => b.cmp(&a),
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => Ordering::Equal,
    });
    entries
        .into_iter()
        .map(|e| {
            let text = |k: &str| e.get(k).and_then(Value::as_str);
            HistoryEntry {
                version: text("version").unwrap_or("").to_string(),
                applied_at: text("appliedAt").map(str::to_string),
                outcome: text("outcome").unwrap_or("").to_string(),
            }
        })
        .collect()
}

/// When an entry was applied, if its `appliedAt` parses.
fn applied_at(entry: &Value) -> Option<DateTime<FixedOffset>> {
    entry
        .get("appliedAt")
        .and_then(Value::as_str)
        .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
}

/// Extract a reported component version from `PlatformStack.status`.
///
/// Prefers canonical `status.components[]` entries written by `PlatformController`, falling
/// back to legacy `status.componentVersions.<component>`. Empty or non-string values count as
/// unreported (`None`).
pub fn status_component_version(stack: &Value, component: &str) -> Option<String> {
    let from_array = stack
        .pointer("/status/components")
        .and_then(Value::as_array)
        .and_then(|list| {
            list.iter().find_map(|entry| {
                let name = entry.get("name").and_then(Value::as_str)?;
                if name != component {
                    return None;
                }
                entry
                    .get("version")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
            })
        });
    if from_array.is_some() {
        return from_array;
    }
    stack
        .get("status")
        .and_then(|s| s.get("componentVersions"))
        .and_then(|m| m.get(component))
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

/// B13: every component the operator reports a version for (`status.components` or legacy
/// `status.componentVersions`) and every one `spec.overrides` names, by name. An empty version or
/// pin says nothing.
fn components(stack: &Value) -> Components {
    let text = |v: &Value| v.as_str().filter(|s| !s.is_empty()).map(str::to_string);
    let mut rows: BTreeMap<String, Component> = BTreeMap::new();
    if let Some(versions) = stack
        .pointer("/status/componentVersions")
        .and_then(Value::as_object)
    {
        for (name, version) in versions {
            row(&mut rows, name).version = text(version);
        }
    }
    if let Some(list) = stack
        .pointer("/status/components")
        .and_then(Value::as_array)
    {
        for entry in list {
            let Some(name) = entry
                .get("name")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            else {
                continue;
            };
            let r = row(&mut rows, name);
            if let Some(v) = entry.get("version").and_then(text) {
                r.version = Some(v);
            }
        }
    }
    if let Some(overrides) = stack.pointer("/spec/overrides").and_then(Value::as_object) {
        for (name, over) in overrides {
            row(&mut rows, name).frozen_at = over.get("pin").and_then(text);
        }
    }
    let rows: Vec<Component> = rows.into_values().collect();
    Components {
        versions_reported: rows.iter().any(|c| c.version.is_some()),
        rows,
    }
}

/// Merge Argo CD component `Application` objects (labeled `apprafter.io/component`) into an
/// existing [`Components`] summary without discarding `spec.overrides` rows or pins.
fn merge_argocd_components(existing: Components, items: &[Value]) -> Components {
    let mut rows: BTreeMap<String, Component> = existing
        .rows
        .into_iter()
        .map(|c| (c.name.clone(), c))
        .collect();
    let label_pointer = "/metadata/labels/apprafter.io~1component";
    fn non_empty_trimmed(v: Option<&Value>) -> Option<&str> {
        v.and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
    }
    for item in items {
        let Some(name) = non_empty_trimmed(item.pointer(label_pointer))
            .or_else(|| non_empty_trimmed(item.pointer("/metadata/name")))
        else {
            continue;
        };
        if name == "platform" {
            continue;
        }
        let version = non_empty_trimmed(item.pointer("/spec/source/targetRevision"))
            .or_else(|| non_empty_trimmed(item.pointer("/spec/sources/0/targetRevision")));
        let r = row(&mut rows, name);
        if r.version.is_none() {
            r.version = version.map(str::to_string);
        }
    }
    let rows: Vec<Component> = rows.into_values().collect();
    Components {
        versions_reported: rows.iter().any(|c| c.version.is_some()),
        rows,
    }
}

/// `name`'s row, made empty the first time it is named.
fn row<'m>(rows: &'m mut BTreeMap<String, Component>, name: &str) -> &'m mut Component {
    rows.entry(name.to_string()).or_insert_with(|| Component {
        name: name.to_string(),
        version: None,
        frozen_at: None,
    })
}

pub mod mutations;
pub mod rescue;

pub use mutations::*;
pub use rescue::*;
