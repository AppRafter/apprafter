// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The selected workload's own diagnostics (WI-1159): the safe typed fields behind what
//! `app status` renders from the workload's AppRafter `Application` CR and its pods —
//! the not-Ready reason and message, the live reconcile problems and the VPA sizing
//! recommendation, the public URLs, the EFFECTIVE probe settings, the pod age words and
//! the whether-a-pod-predates-the-last-secret-rotation comparison — moved beside the
//! drill-in read so the CLI and the Desktop project them from one copy.
//!
//! Facts, never words (B5): every function here is pure over the already-read CR or pod
//! payload, carries only what the object itself records (never a raw manifest, never a
//! secret value — the URLs are scheme-plus-hostname the CR's own `expose` yields, the
//! probes are the resolved numbers the pod actually gets, the recommendation is what the
//! operator wrote), and leaves the clock to the caller: only the age words take a `now`,
//! and the staleness comparison is between two stamps, never a clock. The CLI's renderers
//! delegate to these and keep their own line shapes; the Desktop serialises the types.
//!
//! The Desktop boundary is BOUNDED, because admission cannot vouch for historical free
//! text: an old persisted CR predates any validation of its status messages, so every
//! free-text field the Desktop payload carries is bounded here by the ONE canonical
//! fail-closed redaction ([`crate::redact::redact_diagnostic`] — ordinary reasons ride
//! byte-intact, credential shapes are consumed) and the two shape rules — a public URL's
//! host must be the concrete DNS-1123 subdomain admission itself demands, and a probe's
//! HTTP path must be a plain origin path — omit what fails, never mangle. The CLI's own
//! helpers ([`public_urls`], [`probe_facts`], [`recommendation_facts`], and the roll-up's
//! [`crate::rollup::held_reconcile`]/[`crate::rollup::live_problems`]) stay whole for the
//! CLI's lines; the bounded `*_facts` answers are what crosses to the Desktop.

use chrono::{DateTime, Utc};
use serde::Serialize;
use serde_json::Value;

use crate::redact::redact_diagnostic;
use crate::rollup::{HeldReconcile, LedgerProblem};

// -------------------------------------------------------------------------------------------
// Pod age and secret-rotation staleness (the CLI's `format_pod_age` and `pod_is_stale`,
// moved verbatim beside the pod facts both clients project)
// -------------------------------------------------------------------------------------------

/// Pure helper — format a duration from `since` to `now` using
/// kubectl-style shorthand: `s` under a minute, `m` under an
/// hour, `<h>h<m>m` under a day, `<d>d<h>h` beyond. Returns
/// the original timestamp string when parsing fails (defensive
/// against shape drift).
pub fn format_pod_age(timestamp: &str, now: &DateTime<Utc>) -> String {
    let Ok(t) = DateTime::parse_from_rfc3339(timestamp) else {
        return timestamp.to_string();
    };
    let secs = now
        .signed_duration_since(t.with_timezone(&Utc))
        .num_seconds()
        .max(0);
    if secs < 60 {
        format!("{secs}s")
    } else if secs < 3600 {
        format!("{}m", secs / 60)
    } else if secs < 86400 {
        let h = secs / 3600;
        let m = (secs % 3600) / 60;
        if m == 0 {
            format!("{h}h")
        } else {
            format!("{h}h{m}m")
        }
    } else {
        let d = secs / 86400;
        let h = (secs % 86400) / 3600;
        if h == 0 {
            format!("{d}d")
        } else {
            format!("{d}d{h}h")
        }
    }
}

/// Whether a pod's recorded start predates the application's resolved configuration
/// last changing — i.e. it is running an older set of secret values (2.22c / D6).
///
/// This is the whole drift mechanism, and it needs no marker on the pod.
/// An environment variable sourced from a Secret is resolved once when the
/// kubelet starts the container and is never re-read, so "started before the
/// config changed" is exactly "running the previous configuration".
///
/// Deliberately conservative: an unparseable or absent timestamp on either
/// side reports NOT predating — [`config_freshness`]'s `Unknown`. A false
/// "your pods are stale" teaches the reader to ignore the column, which costs
/// more than the occasional miss.
///
/// # The two sides do not have the same resolution
///
/// COMPARED AT WHOLE SECONDS, ON PURPOSE. `pod.status.startTime` is a
/// Kubernetes `metav1.Time`, which serialises RFC3339 TRUNCATED TO SECONDS —
/// `2026-09-03T01:18:29Z`. The operator's `changedAt` is
/// `Utc::now().to_rfc3339()`, which carries nanoseconds —
/// `2026-09-03T01:18:29.943066898+00:00`. A plain `<` between them therefore
/// says "the pod is older" for every pod that started in the SAME SECOND as
/// the change, because the pod's fractional part was thrown away by the
/// apiserver and reads as `.000000000`.
///
/// That is not a corner case. On a first deployment the operator applies the
/// Deployment and stamps the digest in the same reconcile, so the pod is
/// created in that same second — and every freshly deployed application
/// displayed `← old config` and the "still serving the previous values" note
/// immediately, having changed nothing. Measured: startTime
/// `01:18:29Z` against changedAt `01:18:29.943066898+00:00`, on a pod seven
/// seconds old.
///
/// Truncating both sides to the resolution the apiserver actually provides
/// costs at most one second of sensitivity — a change and a pod start inside
/// the same second read as not-stale — and that is the direction this
/// comparison already commits to.
///
/// Found by the negative control in `e2e/env-and-secrets-walk.sh`, which
/// exists only because two independent reviewers refused to accept a
/// positive-only assertion for this flag.
pub fn pod_predates_config_change(started_at: Option<&str>, changed_at: Option<&str>) -> bool {
    matches!(
        config_freshness(started_at, changed_at),
        ConfigFreshness::Old
    )
}

/// The pod's env-config freshness against one change stamp, as three distinct
/// facts (WI-1159): `Old` — it predates the change and is serving the previous
/// values; `Current` — both stamps are present and parse and it does not
/// predate the change; `Unknown` — either stamp is absent or unparseable, the
/// conservative answer that never reads as stale. The comparison is between
/// the two stamps alone — no clock — so a read can answer it whole.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum ConfigFreshness {
    /// Both stamps resolved and the pod does not predate the change.
    #[default]
    Current,
    /// The pod started before the configuration last changed: it is serving
    /// the previous secret values.
    Old,
    /// Either stamp is absent or unparseable — unknown, never read as stale.
    Unknown,
}

/// The three-way staleness comparison behind [`pod_predates_config_change`]:
/// whole-second truncation on both sides (the resolution the apiserver
/// actually provides), `Unknown` whenever either side is missing or
/// unparseable.
pub fn config_freshness(started_at: Option<&str>, changed_at: Option<&str>) -> ConfigFreshness {
    let (Some(started), Some(changed)) = (started_at, changed_at) else {
        return ConfigFreshness::Unknown;
    };
    let (Ok(started), Ok(changed)) = (
        DateTime::parse_from_rfc3339(started),
        DateTime::parse_from_rfc3339(changed),
    ) else {
        return ConfigFreshness::Unknown;
    };
    // `timestamp()` is whole seconds since the epoch — the truncation the
    // apiserver has already applied to one side, applied to both.
    if started.timestamp() < changed.timestamp() {
        ConfigFreshness::Old
    } else {
        ConfigFreshness::Current
    }
}

// -------------------------------------------------------------------------------------------
// Public URLs (the CLI's `public_endpoint_line`, projection moved whole)
// -------------------------------------------------------------------------------------------

/// The public URL(s) this workload answers on, or an empty Vec when it is not
/// publicly exposed.
///
/// Read from `status.lastAppliedSpec` first, falling back to `spec`: the
/// stamped baseline is the last spec the operator successfully rendered and
/// applied, so during a gated migration it is what is actually serving while
/// `spec` is what is waiting for approval.
///
/// It is the **raw** spec, not a flattened one — `with_stamped_baseline`
/// stamps `app.spec` verbatim — so it carries `base` and `environments`
/// and the per-environment override still has to be folded on here. The
/// fold mirrors `operator-rendering::merge_expose` (2.16c): subfield-level
/// override-wins, with unset override fields inheriting base. Only `network`
/// and `hostname` are read here, so only those two are folded — `tls` is read
/// straight from the winning layer.
///
/// `hostname` is `string | [...string]` in the schema (the 2.6b OneOrMany
/// union), so both shapes are read. A `public` app with no hostname yields
/// nothing: the operator does not emit an HTTPRoute for one either, and the
/// admission webhook refuses it — inventing a URL would be the only place in
/// the product claiming it is reachable.
///
/// The history this fold keeps: an earlier version of the CLI's renderer read
/// `status.lastAppliedSpec.expose` as though the operator stamped an effective
/// spec — that path never resolved, an application whose environment overrides
/// its hostname was shown the base one, and the test asserting otherwise was
/// built on a shape that does not occur.
///
/// `tls` absent is not "no TLS": the platform terminates TLS on the Gateway
/// by default, so only an explicit `tls: false` downgrades the scheme.
pub fn public_urls(cr: &Value) -> Vec<String> {
    let Some(root) = cr
        .pointer("/status/lastAppliedSpec")
        .filter(|v| v.is_object())
        .or_else(|| cr.pointer("/spec"))
    else {
        return Vec::new();
    };
    let base = root.pointer("/base/expose");
    // The environment the operator selected, not one this command picks.
    let env_expose = cr
        .pointer("/status/environment")
        .or_else(|| root.get("environment"))
        .and_then(Value::as_str)
        .and_then(|env| root.pointer(&format!("/environments/{env}/expose")));
    // Subfield override-wins; an unset override field inherits base.
    let pick = |key: &str| -> Option<Value> {
        env_expose
            .and_then(|e| e.get(key))
            .or_else(|| base.and_then(|b| b.get(key)))
            .cloned()
    };
    if base.is_none() && env_expose.is_none() {
        return Vec::new();
    }
    if pick("network")
        .and_then(|n| n.as_str().map(str::to_string))
        .as_deref()
        != Some("public")
    {
        return Vec::new();
    }
    let Some(raw) = pick("hostname") else {
        return Vec::new();
    };
    let hosts: Vec<&str> = match &raw {
        Value::String(s) => vec![s.as_str()],
        Value::Array(a) => a.iter().filter_map(Value::as_str).collect(),
        _ => return Vec::new(),
    };
    let hosts: Vec<&str> = hosts.into_iter().filter(|h| !h.is_empty()).collect();
    if hosts.is_empty() {
        return Vec::new();
    }
    let scheme = match pick("tls").as_ref().and_then(Value::as_bool) {
        Some(false) => "http",
        _ => "https",
    };
    hosts.iter().map(|h| format!("{scheme}://{h}")).collect()
}

// -------------------------------------------------------------------------------------------
// Effective probes (the CLI's `format_probes_line`, resolution moved whole)
// -------------------------------------------------------------------------------------------

/// Where the platform's timing defaults live for this projection: renderer-side
/// constants (`operator-rendering/src/probes.rs`), never CRD defaults — nothing
/// stamps them into the stored object, so this is the only place the effective
/// configuration exists. Pinned against the renderer by the CLI's
/// `the_cli_probe_defaults_match_the_renderers`.
const DEFAULT_PERIOD: i64 = 10;
const DERIVED_STARTUP_PERIOD: i64 = 5;
/// Kubernetes' universal failure threshold — the number a reader already assumes,
/// and the one value for which the CLI's budget words stay silent (the renderer's
/// [`PROBE_DEFAULT_FAILURE_THRESHOLD`]).
pub const PROBE_DEFAULT_FAILURE_THRESHOLD: i64 = 3;
const DERIVED_STARTUP_FAILURE_THRESHOLD: i64 = 60;

/// One probe the pod will actually carry (WI-1159), resolved from the CR's
/// `status.lastAppliedSpec` (falling back to `spec`) with the operator's own
/// per-probe, per-field override-wins merge. `disabled` is a declared-and-off
/// probe (said, never silently dropped); `platform_default` marks the TCP
/// readiness probe an exposed workload gets when it declares none;
/// `derived` marks the startup probe a declared liveness produces — which
/// takes the liveness TARGET but neither of its two numbers, so
/// `period_seconds`/`failure_threshold` are the renderer's own forced pair.
/// An enabled probe whose port cannot resolve at all is OMITTED: there is no
/// target to name, and naming one would claim a probe the pod does not have.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct ProbeFact {
    /// `liveness`, `readiness` or `startup` — the renderer's own names.
    pub name: String,
    /// Declared with `enabled: false`: the pod runs none of it.
    pub disabled: bool,
    /// The HTTP path when the probe is an HTTP probe (`None` is TCP).
    pub http_path: Option<String>,
    /// The resolved probe port — the probe's own when it declares one, else
    /// the effective expose port. Always set on an enabled fact.
    pub port: Option<i64>,
    /// The effective period in seconds (defaults applied); `None` only on a
    /// disabled fact, which carries no numbers.
    pub period_seconds: Option<i64>,
    /// The effective failure threshold (defaults applied); `None` only on a
    /// disabled fact.
    pub failure_threshold: Option<i64>,
    /// The TCP readiness default an exposed workload gets when it declares
    /// none — it appears in no manifest.
    pub platform_default: bool,
    /// The startup probe a declared, ENABLED liveness produces — its target
    /// is the liveness one, its numbers the renderer's forced pair.
    pub derived: bool,
}

/// Every probe the pod will actually carry, in the renderer's order:
/// liveness, readiness, then startup. Pure over the CR.
pub fn probe_facts(cr: &Value) -> Vec<ProbeFact> {
    let Some(root) = cr
        .pointer("/status/lastAppliedSpec")
        .filter(|v| v.is_object())
        .or_else(|| cr.pointer("/spec"))
    else {
        return Vec::new();
    };
    let base = root.pointer("/base");
    // The environment the operator selected, not one this projection picks.
    let env_scope = cr
        .pointer("/status/environment")
        .or_else(|| root.get("environment"))
        .and_then(Value::as_str)
        .and_then(|env| root.pointer(&format!("/environments/{env}")));

    let port = env_scope
        .and_then(|s| s.pointer("/expose/port"))
        .or_else(|| base.and_then(|b| b.pointer("/expose/port")))
        .and_then(Value::as_i64);

    // Per-probe, per-field override-wins — the same merge `merge_probes`
    // performs in the operator. A wholesale pick would report a path the pod
    // does not have whenever an environment tunes one number.
    let merged = |name: &str| -> Option<Value> {
        let b = base.and_then(|b| b.pointer(&format!("/probes/{name}")));
        let o = env_scope.and_then(|s| s.pointer(&format!("/probes/{name}")));
        match (b, o) {
            (None, None) => None,
            (Some(v), None) | (None, Some(v)) => Some(v.clone()),
            (Some(b), Some(o)) => {
                let mut m = b.as_object()?.clone();
                for (k, v) in o.as_object()? {
                    m.insert(k.clone(), v.clone());
                }
                Some(Value::Object(m))
            }
        }
    };

    // One fact for a probe that will render, given its resolved port. An
    // unresolvable port omits the fact: there is no target to name.
    //
    // `forced` is `Some` ONLY for the derived startup probe, which takes the
    // liveness probe's TARGET but neither of its two numbers — the renderer
    // deliberately does not inherit them there (a liveness period answers how
    // fast a hang is caught, not how long a start is tolerated).
    let segment = |name: &str,
                   p: &Value,
                   forced: Option<(i64, i64)>,
                   platform_default: bool,
                   derived: bool|
     -> Option<ProbeFact> {
        let probe_port = p.get("port").and_then(Value::as_i64).or(port)?;
        let http_path = p.get("path").and_then(Value::as_str).map(str::to_string);
        let (period, threshold) = match forced {
            Some(pair) => pair,
            None => (
                p.get("periodSeconds")
                    .and_then(Value::as_i64)
                    .unwrap_or(DEFAULT_PERIOD),
                p.get("failureThreshold")
                    .and_then(Value::as_i64)
                    .unwrap_or(PROBE_DEFAULT_FAILURE_THRESHOLD),
            ),
        };
        Some(ProbeFact {
            name: name.to_string(),
            disabled: false,
            http_path,
            port: Some(probe_port),
            period_seconds: Some(period),
            failure_threshold: Some(threshold),
            platform_default,
            derived,
        })
    };
    let enabled = |p: &Value| p.get("enabled").and_then(Value::as_bool).unwrap_or(true);

    let mut out: Vec<ProbeFact> = Vec::new();

    let liveness = merged("liveness");
    for (name, declared) in [
        ("liveness", liveness.clone()),
        ("readiness", merged("readiness")),
    ] {
        match declared {
            Some(p) if !enabled(&p) => out.push(ProbeFact {
                name: name.to_string(),
                disabled: true,
                http_path: None,
                port: None,
                period_seconds: None,
                failure_threshold: None,
                platform_default: false,
                derived: false,
            }),
            Some(p) => out.extend(segment(name, &p, None, false, false)),
            // Only readiness has a platform default to fall back to.
            None if name == "readiness" => {
                if let Some(port) = port {
                    out.push(ProbeFact {
                        name: name.to_string(),
                        disabled: false,
                        http_path: None,
                        port: Some(port),
                        period_seconds: Some(DEFAULT_PERIOD),
                        failure_threshold: Some(PROBE_DEFAULT_FAILURE_THRESHOLD),
                        platform_default: true,
                        derived: false,
                    });
                }
            }
            None => {}
        }
    }

    match merged("startup") {
        Some(p) if !enabled(&p) => out.push(ProbeFact {
            name: "startup".to_string(),
            disabled: true,
            http_path: None,
            port: None,
            period_seconds: None,
            failure_threshold: None,
            platform_default: false,
            derived: false,
        }),
        Some(p) => out.extend(segment("startup", &p, None, false, false)),
        None => {
            // Derived from a declared, ENABLED liveness — the same condition
            // `resolve_probes` applies, so this cannot claim a probe the pod
            // does not carry.
            if let Some(l) = liveness.filter(enabled) {
                out.extend(segment(
                    "startup",
                    &l,
                    Some((DERIVED_STARTUP_PERIOD, DERIVED_STARTUP_FAILURE_THRESHOLD)),
                    false,
                    true,
                ));
            }
        }
    }

    out
}

// -------------------------------------------------------------------------------------------
// The VPA sizing recommendation (the CLI's `format_recommendation_line`, projection moved
// whole, the CLI's own quantity rendering included verbatim)
// -------------------------------------------------------------------------------------------

/// One resource entry of the recommendation: the display key the CLI names
/// (`limits.memory`, `limits.cpu`, else the resource verbatim), the rendered
/// target value, and the rendered uncapped value ONLY when it differs from the
/// target — a VPA `ResourcePolicy.maxAllowed` cap in effect, which the reader
/// is told how to raise.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct RecommendationEntry {
    /// `limits.memory` | `limits.cpu` | the resource name verbatim.
    pub display_key: String,
    /// The target quantity, rendered the way that resource is read (memory
    /// and storage in binary units, CPU in millicores or cores); an
    /// unparseable quantity verbatim — it is still the only record of what
    /// VPA actually said.
    pub target: String,
    /// The uncapped-target quantity, rendered, when it differs from the
    /// target.
    pub uncapped: Option<String>,
}

/// The Application's `status.recommendedResources` (2.16e), projected: one
/// entry per resource the recommendation targets, plus the updater's
/// `notApplied` reason when a recommendation was recorded but not applied.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct RecommendationFact {
    pub entries: Vec<RecommendationEntry>,
    /// Why the recommendation was recorded but not applied, verbatim.
    pub not_applied: Option<String>,
}

/// Render a resource quantity the way that resource is read: memory and
/// storage in binary units, CPU in millicores or cores.
///
/// VPA writes its recommendation as a serialised `resource.Quantity`, and a
/// computed value serialises WITHOUT a suffix — the reported line was
/// `limits.memory: 183046954`, which asks the reader to divide by 1024
/// twice before knowing whether it is large. A declared value like `512Mi`
/// round-trips unchanged, so the two shapes stop looking like different
/// kinds of number.
///
/// Anything that will not parse is returned verbatim: it is still the only
/// record of what VPA actually said, and a placeholder would delete it.
fn render_resource_quantity(resource: &str, raw: &str) -> String {
    match resource {
        "cpu" => cli_core::quantity::parse_millicores(raw)
            .map(cli_core::quantity::humanise_millicores)
            .unwrap_or_else(|| raw.to_string()),
        _ => cli_core::quantity::parse_bytes(raw)
            .map(cli_core::quantity::humanise_bytes)
            .unwrap_or_else(|| raw.to_string()),
    }
}

/// The VPA sizing recommendation from `Application.status.recommendedResources`
/// (WI-1159), or `None` when the field is absent (VPA not installed, first
/// reconcile not yet done, or `autoscale.mode == off` with no prior run) or
/// carries no target entries. Pure over the CR.
pub fn recommendation_facts(cr: &Value) -> Option<RecommendationFact> {
    let reco = cr.pointer("/status/recommendedResources")?;
    let target = reco.pointer("/recommendation/target")?;

    // Collect resource entries from the `target` object.
    let target_obj = target.as_object()?;

    let uncapped = reco.pointer("/recommendation/uncappedTarget");
    let not_applied = reco.get("notApplied").and_then(Value::as_str);

    let mut entries: Vec<RecommendationEntry> = Vec::new();
    for (resource, value) in target_obj {
        let target_val = value.as_str().unwrap_or("?");

        // The base entry: "limits.memory: 512Mi"
        let display_key = match resource.as_str() {
            "memory" => "limits.memory".to_string(),
            "cpu" => "limits.cpu".to_string(),
            other => other.to_string(),
        };

        // Append the uncapped hint only when it differs from the capped
        // target.
        let uncapped_entry = uncapped
            .and_then(|u| u.get(resource))
            .and_then(Value::as_str)
            .filter(|uncapped_val| *uncapped_val != target_val)
            .map(|uncapped_val| render_resource_quantity(resource, uncapped_val));

        entries.push(RecommendationEntry {
            display_key,
            target: render_resource_quantity(resource, target_val),
            uncapped: uncapped_entry,
        });
    }

    if entries.is_empty() {
        return None;
    }

    Some(RecommendationFact {
        entries,
        not_applied: not_applied.map(str::to_string),
    })
}

// -------------------------------------------------------------------------------------------
// The Desktop boundary: the bounded answers the drill-in serialises
// -------------------------------------------------------------------------------------------

/// The Desktop-bound hold fact: the roll-up's own [`held_reconcile`] projection with its
/// free text — reason AND message — bounded by the ONE canonical whole-input redaction.
/// Admission cannot validate a persisted status message as credential-free (old data may
/// predate every validation), so the Desktop payload never carries it raw; ordinary
/// short reasons and benign remedies ride byte-intact.
pub fn held_reconcile_facts(cr: &Value) -> Option<HeldReconcile> {
    let held = crate::rollup::held_reconcile(cr)?;
    Some(HeldReconcile {
        reason: redact_diagnostic(&held.reason),
        message: redact_diagnostic(&held.message),
        since: held.since,
    })
}

/// The Desktop-bound ledger: [`live_problems`] (the one horizon filter) with each entry's
/// free text bounded the same way — a malformed historical entry is bounded, never
/// echoed raw, and an ordinary one is indistinguishable from before.
pub fn ledger_problem_facts(cr: &Value, now: DateTime<Utc>) -> Vec<LedgerProblem> {
    crate::rollup::live_problems(cr, now)
        .into_iter()
        .map(|p| LedgerProblem {
            reason: redact_diagnostic(&p.reason),
            message: redact_diagnostic(&p.message),
            first_seen: p.first_seen,
            last_seen: p.last_seen,
            count: p.count,
        })
        .collect()
}

/// The Desktop-bound public URLs: [`public_urls`]' fold with the admission webhook's own
/// hostname verdict applied at this boundary — a URL rides only when its host is the
/// CONCRETE DNS-1123 subdomain admission itself demands (`is_dns_subdomain`, the same
/// rule both ends of the drill-in are held to). Userinfo, a path, a query, a fragment,
/// whitespace, uppercase and the wildcard form are all just unsuitable hosts here — the
/// webhook rejects the wildcard explicitly ("the wildcard is the Gateway listener's,
/// not the route's") — and a host that fails the rule omits its URL: a benign absence,
/// never a rewritten or mangled one. The CLI's own line stays [`public_urls`] whole.
pub fn public_url_facts(cr: &Value) -> Vec<String> {
    public_urls(cr)
        .into_iter()
        .filter(|url| match url.split_once("://") {
            Some((_, host)) => super::is_dns_subdomain(host),
            None => false,
        })
        .collect()
}

/// A plain origin path: leading `/`, no query, no fragment, no whitespace or control
/// bytes — everything a probe URL could carry that a diagnostic need not.
fn suitable_http_path(path: Option<&str>) -> bool {
    match path {
        // A TCP probe names no path; nothing to bound.
        None => true,
        Some(p) => {
            p.starts_with('/')
                && !p
                    .chars()
                    .any(|c| c == '?' || c == '#' || c.is_whitespace() || c.is_control())
        }
    }
}

/// The Desktop-bound probes: [`probe_facts`] with ONE boundary rule on the free HTTP
/// path — a segment whose path is not a plain origin path (a signed query is the
/// ordinary historical case) omits WHOLE, never rewritten and never re-dressed as tcp:
/// the renderer decides what the pod carries, and this projection only declines to
/// carry a shape it will not vouch for. Disabled probes are facts, not targets, and
/// stay said.
pub fn probe_facts_bounded(cr: &Value) -> Vec<ProbeFact> {
    probe_facts(cr)
        .into_iter()
        .filter(|p| p.disabled || suitable_http_path(p.http_path.as_deref()))
        .collect()
}

/// The Desktop-bound VPA recommendation: [`recommendation_facts`] with every free
/// string — the resource's display key, the rendered values, the updater's
/// not-applied reason — bounded by the same one redaction.
pub fn recommendation_facts_bounded(cr: &Value) -> Option<RecommendationFact> {
    let fact = recommendation_facts(cr)?;
    Some(RecommendationFact {
        entries: fact
            .entries
            .into_iter()
            .map(|e| RecommendationEntry {
                display_key: redact_diagnostic(&e.display_key),
                target: redact_diagnostic(&e.target),
                uncapped: e.uncapped.map(|u| redact_diagnostic(&u)),
            })
            .collect(),
        not_applied: fact.not_applied.map(|n| redact_diagnostic(&n)),
    })
}

/// The selected workload CR's diagnostics block, assembled whole (WI-1159): the bounded
/// Desktop answers over the ONE read object — the not-Ready hold, the horizon-filtered
/// ledger, the sizing recommendation, the public URLs, the effective probes — plus the
/// env-config change stamp the pods' freshness compares against. This is what
/// [`CrFacts::Found`] serialises; the CLI's own renderers read the whole projections
/// directly and are unchanged.
pub fn cr_diagnostics(cr: &Value, now: DateTime<Utc>) -> CrDiagnostics {
    CrDiagnostics {
        not_ready: held_reconcile_facts(cr),
        problems: ledger_problem_facts(cr, now),
        recommendation: recommendation_facts_bounded(cr),
        public_urls: public_url_facts(cr),
        probes: probe_facts_bounded(cr),
        config_changed_at: super::string_at(cr, "/status/envConfig/changedAt"),
    }
}

// -------------------------------------------------------------------------------------------
// The selected workload CR's own diagnostics block
// -------------------------------------------------------------------------------------------

/// The selected workload CR's diagnostics (WI-1159): the typed fields behind what
/// `app status` renders for this CR, projected from the SAME read object — the
/// not-Ready reason and message ([`HeldReconcile`], the roll-up's own hold fact),
/// the live reconcile problems ([`LedgerProblem`], the roll-up's one render filter
/// already applied), the VPA sizing recommendation, the public URLs, the effective
/// probe settings, and the env-config change stamp the pods' freshness compares
/// against. Every field is what the CR itself records — no raw manifest, no secret
/// value — and each absent field is absent, never invented. The free-text fields are
/// the BOUNDED Desktop answers ([`cr_diagnostics`]'s `*_facts` projections): an old
/// persisted CR's messages are credential-bounded and its unsuitable hosts and probe
/// paths omitted, because admission cannot vouch for historical free text.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct CrDiagnostics {
    /// The reconcile the operator holds (`Ready` is not `True`): its reason,
    /// message and transition time, verbatim. `None` while Ready is True or
    /// no Ready condition is written.
    pub not_ready: Option<HeldReconcile>,
    /// The problem ledger's live entries — the 24 h horizon applied at the
    /// read's `now`, the same one filter every surface uses.
    pub problems: Vec<LedgerProblem>,
    /// The VPA sizing recommendation, when reported.
    pub recommendation: Option<RecommendationFact>,
    /// The public URL(s) the CR's own `expose` yields; empty when it is not
    /// publicly exposed.
    pub public_urls: Vec<String>,
    /// The probes the pod will actually carry, in the renderer's order.
    pub probes: Vec<ProbeFact>,
    /// `status.envConfig.changedAt`, verbatim — the stamp every pod's
    /// freshness compares against (the rotation boundary 2.22c / D6 names).
    pub config_changed_at: Option<String>,
}
