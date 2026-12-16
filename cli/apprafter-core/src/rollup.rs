// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The cluster-wide application roll-up (D.5 overview §3.3; B61, B62, B90): which AppRafter
//! Applications report problems or are held, and which are held at a digest — from one
//! cluster-wide `application.apprafter.io` list and the Argo CD registrations that name them.
//!
//! Facts, never words (B5). A row is keyed by its AppRafter Application, `(namespace, name)`
//! (B90); the registration that claims it — the name a reader types into `app status` — rides
//! along for the words only, so a join that starts or stops matching changes no key. The
//! report carries every row and the counts (B61): `platform-cli`'s renderer
//! (`commands/app_rollup.rs`) owns the order, the tie-break, the cap and every sentence, and
//! the desktop writes its own.
//!
//! Time is the caller's (B62): the problem ledger's 24 h horizon is applied at the `now` a
//! read is given, and a row carries the times the cluster wrote, never an age.
//!
//! The pure helpers `app status`, `app open` and the roll-up share live here, moved from
//! `platform-cli` in D.5-d1 so both clients read one copy: the Argo CD join
//! ([`apprafter_app_refs`]), the ledger's render filter (`live_problems`) and the held
//! reconcile (`held_reconcile`).

use std::collections::HashMap;

use chrono::{DateTime, Utc};
use serde::Serialize;
use serde_json::Value;

use crate::cancel::CancellationToken;
use crate::error::{CoreError, CoreResult};
use crate::kube::{Kube, KubeList, KubeScope};

/// The problem ledger's horizon in hours (B62): an entry last seen longer ago than this at
/// the caller's `now` is not reported, even if the operator still carries it.
pub const PROBLEM_HORIZON_HOURS: u32 = 24;

/// [`PROBLEM_HORIZON_HOURS`] in seconds.
pub const PROBLEM_HORIZON_SECS: i64 = PROBLEM_HORIZON_HOURS as i64 * 60 * 60;

/// Where Argo CD keeps its `Application`s.
pub const ARGOCD_NAMESPACE: &str = "argocd";

/// The roll-up's first read: every AppRafter Application, cluster-wide — `-A` and an empty
/// selector, the argv `apprafter status` runs. A `get` with no namespace would list only the
/// kubeconfig's default namespace, which reads as "nothing is pinned".
pub const APPLICATIONS: KubeList<'static> = KubeList {
    resource: "application.apprafter.io",
    selector: "",
    scope: KubeScope::AllNamespaces,
};

/// Its second: the Argo CD registrations that name the rows.
pub const REGISTRATIONS: KubeList<'static> = KubeList {
    resource: "application.argoproj.io",
    selector: "",
    scope: KubeScope::Namespace(ARGOCD_NAMESPACE),
};

/// One cluster's application roll-up, read at one `now`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct AppRollup {
    /// Applications checked: every one listed that is not on its way out.
    pub checked: u32,
    /// Every application held or reporting a problem within the horizon, in the order the
    /// cluster listed them — never sorted or capped here (B61).
    pub problems: Vec<ProblemApp>,
    /// Every application held at a digest, in list order; deletion-marked ones included, as
    /// `apprafter status` has always listed them.
    pub pinned: Vec<PinnedApp>,
    /// The Argo CD registrations could not be read: no row names its registration.
    pub naming_failed: bool,
    /// [`PROBLEM_HORIZON_HOURS`], for the words that state the window ("last 24h").
    pub window_hours: u32,
}

/// One application a reader should look at: held, or reporting a problem within the
/// horizon. At least one of `held` and `newest` is set.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct ProblemApp {
    /// The AppRafter Application's own `metadata.namespace`: with `name`, the row's key
    /// (B90).
    pub namespace: Option<String>,
    /// Its `metadata.name`.
    pub name: Option<String>,
    /// The registration that deploys it, when one claims it; `None` when none does (not
    /// synced yet, raw YAML) or the registrations were not read
    /// ([`AppRollup::naming_failed`]).
    pub registration: Option<AppRegistration>,
    /// The reconcile the operator holds. A hold outranks the ledger: nothing in it can be the
    /// first thing to fix while the workload was never applied.
    pub held: Option<HeldReconcile>,
    /// The freshest live entry of its ledger: the latest `lastSeen`, the first of a tie in
    /// ledger order — never `recentProblems[0]`, the one that started earliest.
    pub newest: Option<LedgerProblem>,
    /// Its live ledger entries in all, `newest` included.
    pub ledger_count: u32,
}

/// The Argo CD registration (ADR 0062) that claims an application.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct AppRegistration {
    /// Its `apprafter.io/application` label, else its own name: the name `app status` takes.
    pub application: Option<String>,
    /// Its `apprafter.io/environment` label, when set and not empty.
    pub environment: Option<String>,
}

/// One entry of an application's problem ledger (`status.recentProblems`) that survived the
/// horizon. A missing reason reads as the code `Problem`, a missing message as empty, a
/// missing count as one sighting.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct LedgerProblem {
    pub reason: String,
    pub message: String,
    /// `firstSeen`, as the operator wrote it.
    pub first_seen: Option<String>,
    /// `lastSeen`, as the operator wrote it (it parses: the horizon read it).
    pub last_seen: String,
    /// Sightings; a negative count reads as 0.
    pub count: u32,
}

/// A reconcile the operator holds: `Ready` is not `True`. A missing reason reads as the code
/// `NotReady`, a missing message as empty.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct HeldReconcile {
    pub reason: String,
    pub message: String,
    /// `Ready`'s `lastTransitionTime`, as the operator wrote it.
    pub since: Option<String>,
}

/// An application held at a digest (ADR 0059): `status.image.pinned`, which the operator
/// writes only for a pin it honours.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct PinnedApp {
    pub namespace: Option<String>,
    pub name: Option<String>,
    /// `status.image.pinned.resolved`: the digest reference it is held at.
    pub reference: String,
}

/// Seconds from an RFC 3339 stamp to `now`, or `None` if it will not parse.
pub fn age_secs(stamp: &str, now: DateTime<Utc>) -> Option<i64> {
    DateTime::parse_from_rfc3339(stamp)
        .ok()
        .map(|t| (now - t.with_timezone(&Utc)).num_seconds())
}

/// THE render filter for `status.recentProblems`, and the only one.
///
/// Shared so `app status` (per application) and the cluster roll-up of `apprafter status`
/// cannot drift apart. If the roll-up re-derived these three rules, the first retune of the
/// horizon would make it name an application whose own `app status` prints nothing — which
/// is the worst failure available to a surface whose entire job is to send you to that
/// command.
///
/// The three rules, and why each is a rule rather than a detail:
///  * absent or non-array `status.recentProblems` — nothing to say;
///  * an unparseable `lastSeen` is SKIPPED. Note this is deliberately the
///    opposite of `operator_core::problems::age_out`, which KEEPS one: the
///    operator must not silently drop state it cannot date, but a reader must
///    not be shown an undateable claim;
///  * older than [`PROBLEM_HORIZON_SECS`] at `now` — the caller's (B62) — is dropped even
///    though the operator still carries it: a surface listing what was ONCE broken is one
///    people learn not to read.
pub fn live_problems(cr: &Value, now: DateTime<Utc>) -> Vec<LedgerProblem> {
    let Some(rows) = cr
        .pointer("/status/recentProblems")
        .and_then(Value::as_array)
    else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for r in rows {
        let last = r.get("lastSeen").and_then(Value::as_str).unwrap_or("");
        let Some(age) = age_secs(last, now) else {
            continue;
        };
        if age > PROBLEM_HORIZON_SECS {
            continue;
        }
        out.push(LedgerProblem {
            reason: r
                .get("reason")
                .and_then(Value::as_str)
                .unwrap_or("Problem")
                .to_string(),
            message: r
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
            first_seen: r
                .get("firstSeen")
                .and_then(Value::as_str)
                .map(str::to_string),
            last_seen: last.to_string(),
            count: r
                .get("count")
                .and_then(Value::as_i64)
                .map_or(1, |n| u32::try_from(n.max(0)).unwrap_or(u32::MAX)),
        });
    }
    out
}

/// A reconcile the operator is DELIBERATELY holding: `status.conditions[type=Ready]` when it
/// is not `True`.
///
/// The counterpart to [`live_problems`], and the two are disjoint by design.
/// `operator-core/src/problems.rs` says so in its own first paragraph:
/// `recentProblems` exists for "the failure nobody planned for", because
/// "DESIGNED failures already surface well — `AwaitingResourceClaim`,
/// `EnvSecretMissing`, `ImageResolved`, `MigrationPending` all reach
/// `status.conditions` and are rendered by `apprafter app status`".
///
/// That premise is true of `app status <name>`. It was carried into the
/// CLUSTER-WIDE roll-up, where nobody has run `app status` yet — and there a
/// ledger-only reading answers "is anything wrong with this cluster?" with
/// `none reporting problems` while every application in a namespace sits
/// unstarted, waiting on a claim or on a Secret nobody sealed. Those are the
/// failures the platform models BEST; they were the ones it would not
/// mention.
///
/// NOT filtered by [`PROBLEM_HORIZON_SECS`], unlike the ledger. A problem that
/// stopped recurring should age out — that is what keeps the list readable. A
/// hold does not stop: an application held for three days is held right now,
/// and ageing it out would rebuild the silence this fixes. `lastTransitionTime`
/// is carried as written (B62); the CLI sorts the row by its age, an
/// unparseable one first — a malformed timestamp is a reason to look, never a
/// reason to hide a held application.
pub fn held_reconcile(cr: &Value) -> Option<HeldReconcile> {
    let ready = cr
        .pointer("/status/conditions")
        .and_then(Value::as_array)?
        .iter()
        .find(|c| c.get("type").and_then(Value::as_str) == Some("Ready"))?;
    if ready.get("status").and_then(Value::as_str) == Some("True") {
        return None;
    }
    Some(HeldReconcile {
        reason: ready
            .get("reason")
            .and_then(Value::as_str)
            .unwrap_or("NotReady")
            .to_string(),
        message: ready
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
        since: ready
            .get("lastTransitionTime")
            .and_then(Value::as_str)
            .map(str::to_string),
    })
}

/// One AppRafter `Application` CR that Argo CD tracks for a registration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CrRef {
    /// `None` when neither the `status.resources[]` entry nor the
    /// registration's `spec.destination.namespace` names one — that is
    /// *unknown*, never "default" and never the empty string. See
    /// [`apprafter_app_refs`] for what a caller owes this case.
    pub namespace: Option<String>,
    pub name: String,
}

/// Is this one of Argo CD's `status.resources[]` entries an AppRafter
/// **workload** (ADR 0062) — i.e. an `apprafter.io` `Application` CR?
///
/// The GROUP, not the kind alone: an app-of-apps child is an
/// `argoproj.io` `Application` and must not be counted as a workload.
/// `status.resources[]` records group and version in separate fields, so
/// the bare group is the exact discriminator.
///
/// It lives beside [`apprafter_app_refs`], whose filter it is — both moved
/// here from `platform-cli`'s `commands/app_open.rs` in D.5-d1, which
/// re-exports them for its callers, `app::workload_count_cell` and
/// `app::workload_health_cell` among them.
///
/// Note this is deliberately the predicate only, NOT
/// [`apprafter_app_refs`]: the display cells must not be wired to a
/// resolution helper that drops nameless entries and resolves a namespace
/// per entry for `app open`'s reasons.
pub fn is_apprafter_workload(entry: &Value) -> bool {
    entry.get("group").and_then(Value::as_str) == Some("apprafter.io")
        && entry.get("kind").and_then(Value::as_str) == Some("Application")
}

/// Every AppRafter `Application` CR a registration deploys, in the order
/// Argo CD records them.
///
/// Replaces the pre-2.27 `Option<String>`, in which N was not
/// representable — the old helper returned the first and every caller
/// silently operated on one workload of however many (ADR 0062
/// §Context). `status.resources[]` is empty until the first sync; that
/// is NOT the same as "not registered", and callers must not conflate
/// them.
///
/// An entry whose namespace is unknown is still returned, with
/// `CrRef::namespace` = `None` — dropping it would silently lose a
/// workload, which is the bug class this function exists to close. A
/// caller must **refuse** on `None` rather than pass anything to
/// `kubectl -n`: that is what `platform-cli`'s `read_apprafter_cr` does
/// (it `?`s on the absent destination namespace), and the roll-up leaves
/// such a workload unclaimed rather than guess its key.
pub fn apprafter_app_refs(argocd_app: &Value) -> Vec<CrRef> {
    let dest = argocd_app
        .pointer("/spec/destination/namespace")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty());
    argocd_app
        .pointer("/status/resources")
        .and_then(Value::as_array)
        .map(|rs| {
            rs.iter()
                .filter(|r| is_apprafter_workload(r))
                .filter_map(|r| {
                    Some(CrRef {
                        namespace: r
                            .get("namespace")
                            .and_then(Value::as_str)
                            .filter(|s| !s.is_empty())
                            .or(dest)
                            .map(str::to_string),
                        name: r.get("name").and_then(Value::as_str)?.to_string(),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

/// The applications a roll-up may speak about: everything not on its way out.
///
/// Deletion-marked CRs are excluded from BOTH the tally and the rows. The
/// Application controller evicts the in-memory ledger and returns before it
/// ever flushes again for a dying object, so whatever entries such a CR still
/// carries can never be updated or cleared — they would be permanent phantom
/// rows for something already being deleted.
pub fn live_applications(crs: &[Value]) -> Vec<&Value> {
    crs.iter()
        .filter(|c| c.pointer("/metadata/deletionTimestamp").is_none())
        .collect()
}

/// Pure: every application in `crs` held or reporting a problem within the horizon at `now`,
/// in `crs`' order (B61: the CLI sorts, breaks ties and caps), each keyed by its CR (B90).
///
/// Takes the registrations too because the identity a reader can act on lives on the Argo CD
/// side. The join is the one `app status` performs, run backwards: [`apprafter_app_refs`]
/// reads EVERY workload out of an Argo Application's `status.resources[]`, each with its own
/// namespace — so `(namespace, cr-name)` maps to the registration's logical name and
/// environment (ADR 0062: a registration is a bundle of 1..N workloads, and its second and
/// later workloads resolve too). An application with problems that does NOT resolve through
/// the join is still a row, with no registration: dropping it would hide exactly the
/// applications most likely to be broken.
pub fn problems(crs: &[&Value], argo: &[Value], now: DateTime<Utc>) -> Vec<ProblemApp> {
    // (namespace, inner CR name) -> registration, for EVERY workload of every registration.
    let mut index: HashMap<(String, String), AppRegistration> = HashMap::new();
    for a in argo {
        let registration = AppRegistration {
            application: a
                .pointer("/metadata/labels/apprafter.io~1application")
                .and_then(Value::as_str)
                .or_else(|| a.pointer("/metadata/name").and_then(Value::as_str))
                .map(str::to_string),
            environment: a
                .pointer("/metadata/labels/apprafter.io~1environment")
                .and_then(Value::as_str)
                .filter(|e| !e.is_empty())
                .map(str::to_string),
        };
        for r in apprafter_app_refs(a) {
            // `CrRef::namespace` is `None` when neither the entry nor the
            // registration names one. That cannot be keyed, so it cannot be
            // matched — and must not be defaulted, which would file the
            // workload under some other namespace's identity. It falls
            // through to a row with no registration, which is the honest
            // answer: we cannot prove which CR it is.
            let Some(ns) = r.namespace else { continue };
            index.insert((ns, r.name), registration.clone());
        }
    }

    let mut rows = Vec::new();
    for cr in crs {
        let ledger = live_problems(cr, now);
        let held = held_reconcile(cr);
        // The FRESHEST entry, explicitly — never `ledger.first()`. The
        // operator writes `recentProblems` sorted by `firstSeen` ASCENDING
        // (`ProblemLedger::snapshot`), so element 0 is the problem that
        // started earliest, which says nothing about what is burning now.
        let newest = ledger
            .iter()
            .min_by_key(|p| age_secs(&p.last_seen, now))
            .cloned();
        if newest.is_none() && held.is_none() {
            continue;
        }
        let namespace = cr.pointer("/metadata/namespace").and_then(Value::as_str);
        let name = cr.pointer("/metadata/name").and_then(Value::as_str);
        let registration = match (namespace, name) {
            (Some(namespace), Some(name)) => index
                .get(&(namespace.to_string(), name.to_string()))
                .cloned(),
            _ => None,
        };
        rows.push(ProblemApp {
            namespace: namespace.map(str::to_string),
            name: name.map(str::to_string),
            registration,
            held,
            newest,
            ledger_count: u32::try_from(ledger.len()).unwrap_or(u32::MAX),
        });
    }
    rows
}

/// Pure: every application in `items` held at a digest (ADR 0059), in list order.
///
/// Reads `status.image.pinned`, which the operator writes only when the pin
/// is HONOURED — a rejected pin must not appear here, or an operator would
/// chase an application that is in fact still following its tag.
pub fn pinned(items: &[Value]) -> Vec<PinnedApp> {
    items
        .iter()
        .filter_map(|app| {
            let reference = app
                .pointer("/status/image/pinned/resolved")
                .and_then(Value::as_str)?;
            Some(PinnedApp {
                namespace: app
                    .pointer("/metadata/namespace")
                    .and_then(Value::as_str)
                    .map(str::to_string),
                name: app
                    .pointer("/metadata/name")
                    .and_then(Value::as_str)
                    .map(str::to_string),
                reference: reference.to_string(),
            })
        })
        .collect()
}

/// Pure: the roll-up of one cluster-wide application list at `now`. `argo` is `None` when
/// the registrations could not be read: the rows are then named by their CRs and the report
/// says why (`naming_failed`). Only the application list can leave the section unread — the
/// problem facts live on the AppRafter CRs, and the registrations only name them.
pub fn roll_up(apps: &[Value], argo: Option<&[Value]>, now: DateTime<Utc>) -> AppRollup {
    let live = live_applications(apps);
    AppRollup {
        checked: u32::try_from(live.len()).unwrap_or(u32::MAX),
        problems: problems(&live, argo.unwrap_or_default(), now),
        pinned: pinned(apps),
        naming_failed: argo.is_none(),
        window_hours: PROBLEM_HORIZON_HOURS,
    }
}

/// The section's read (B60): [`APPLICATIONS`], then [`REGISTRATIONS`] — both, in this order,
/// as `apprafter status` reads them — then [`roll_up`] at `now`.
///
/// The applications' failure is the read's (the CLI's own `kubectl get … failed (…)`, B2):
/// the section was not read. The registrations' is not — the problem facts live on the
/// AppRafter CRs, the registrations only name them — so it reads as `naming_failed`. A
/// cancel before or during the first list, or between the two once the applications were
/// read, is `Cancelled`: never a section that reads as unnamed or empty. When the
/// applications list itself failed, that failure is the answer even if a cancel then stopped
/// the second list (the caller's next read meets the cancel).
pub fn read_with(
    kube: &dyn Kube,
    now: DateTime<Utc>,
    cancel: &CancellationToken,
) -> CoreResult<AppRollup> {
    let apps = kube.list(&APPLICATIONS, cancel);
    let argo = kube.list(&REGISTRATIONS, cancel);
    let apps = apps?;
    if matches!(argo, Err(CoreError::Cancelled)) {
        return Err(CoreError::Cancelled);
    }
    Ok(roll_up(&apps, argo.as_deref().ok(), now))
}

#[cfg(test)]
mod tests;
