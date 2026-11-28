// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The Applications screen's registration list (D.6, ADR 0067 §app list): one typed
//! projection of the Argo CD `Application` registrations that `apprafter app list` shows,
//! read over the same [`Kube`] seam as the rest of the core, so the CLI and Desktop render
//! one list from one read and one interpretation — never a second one.
//!
//! What moved here from `platform-cli`'s `commands::app` (unchanged in meaning, WI-1049):
//! the project filter, the environment resolution, the workload count, the repo display,
//! and the bundle health fold — the parts a second implementation would get wrong
//! independently. What deliberately did NOT move: the table, the column names, the
//! placeholder words (`?`, `(base)`, the em-dash, `Unknown`) and the footer note — those are
//! the CLI's words about these facts, and Desktop writes its own (the roll-up's rule, B5).
//!
//! The rows are facts, and the fact list is closed. A row carries its registration's name,
//! environment, destination namespace, workload count, repo URL as displayed, sync status
//! and health verdict — nothing else. No raw cluster JSON rides along, no `spec.source`
//! beyond the display URL, no Argo CD repository credential of any kind (Argo CD keeps
//! those in its own repo secrets; a projection that carried one would put it on the
//! Desktop's IPC in the next slice).
//!
//! Health is Argo CD's verdict on the `Application` CRs — the chart's
//! `apprafter.io_Application` health script keys on `status.phase`, which the operator sets
//! the moment it applies the Deployment — and never pod state. Nothing here reads pods, a
//! node or anything else a `kubectl` process could reach beyond the one scoped
//! registration list ([`read_with`]); the CLI's footer under its table says what the
//! column does not see, and points at `app status` for pod health.
//!
//! WI-1055 adds the second surface the Applications screens share: `app status`'s
//! registration addressing — the render-plan decision over one registration's workload
//! references ([`status_render_plan`]), the aggregate selector verdict across an
//! application's per-environment deployments ([`any_matched_selector`]), and the
//! deduplicated workload-name list behind the `--workload` not-found message
//! ([`deployed_workload_names`]). As with the list: the decision moves here, the words a
//! client draws for each plan stay its own. A plan carries workload references and names
//! only — never raw cluster JSON, never a repo URL, never a credential — so a Desktop
//! rendering from it puts nothing secret-bearing on its IPC.

use serde::Serialize;
use serde_json::Value;

use crate::cancel::CancellationToken;
use crate::error::CoreResult;
use crate::kube::{Kube, KubeList, KubeScope};
use crate::rollup::{apprafter_app_refs, is_apprafter_workload, CrRef, ARGOCD_NAMESPACE};

/// The label `app list` filters to by default: a registration made through
/// `apprafter app add`. Argo CD's `argocd` namespace also holds the platform's own root
/// Application and every component under it; listing those alongside a developer's apps
/// would bury the answer. `--all-managed` is the opt-in that drops it.
pub const MANAGED_SELECTOR: &str = "apprafter.io/managed-by=apprafter";

/// The default read: every apprafter-managed registration, scoped to Argo CD's namespace —
/// the argv `apprafter app list` runs today.
pub const REGISTRATIONS_MANAGED: KubeList<'static> = KubeList {
    resource: "application.argoproj.io",
    selector: MANAGED_SELECTOR,
    scope: KubeScope::Namespace(ARGOCD_NAMESPACE),
};

/// [`REGISTRATIONS_MANAGED`] without the label filter: `--all-managed`, every registration
/// in the namespace, the raw-YAML apps included.
pub const REGISTRATIONS_ALL: KubeList<'static> = KubeList {
    resource: "application.argoproj.io",
    selector: "",
    scope: KubeScope::Namespace(ARGOCD_NAMESPACE),
};

/// Which registration list a read takes.
fn registrations(all_managed: bool) -> &'static KubeList<'static> {
    if all_managed {
        &REGISTRATIONS_ALL
    } else {
        &REGISTRATIONS_MANAGED
    }
}

/// Argo CD's health codes, **healthiest first** — the bundle fold's ordering, moved here
/// from `platform-cli` so both clients fold the same way (D.6: no second interpretation).
///
/// Two sources, and they agree. gitops-engine's `pkg/health/health.go` declares
/// `healthOrder = [Healthy, Suspended, Progressing, Missing, Degraded, Unknown]` and its
/// `IsWorse` compares positions in exactly that slice. `platform-stack/cue/component_argocd.cue`
/// (the `resource.customizations.health.apprafter.io_Application` block) depends on
/// position 1 by name:
///
/// > `Suspended` is the SECOND-healthiest code, so it overrides `Healthy` and nothing
/// > else — the pin is invisible on the tile whenever a sibling managed resource is
/// > `Progressing`, including a repository that renders several apps into one Argo
/// > Application.
///
/// That masking note is why the fold counts pins at all. Anyone reordering this slice is
/// changing which workload a multi-workload row speaks for, and must read that chart block
/// first.
pub const HEALTH_ORDER: &[&str] = &[
    "Healthy",
    "Suspended",
    "Progressing",
    "Missing",
    "Degraded",
    "Unknown",
];

/// Position in [`HEALTH_ORDER`]; higher is worse.
///
/// An unrecognised code sorts **worst of all** — one past the end of the slice. This is a
/// deliberate divergence from gitops-engine's `IsWorse`, which leaves an unmatched code at
/// index `0` and so treats a status it has never heard of as the HEALTHIEST thing in the
/// set. There that would be the exact failure the fold was written to end: a fold that
/// silently renders a word it does recognise while a workload sits in a state no client can
/// name. Sorting it worst makes it the word the cell prints, verbatim, so the reader learns
/// of it.
fn health_rank(status: &str) -> usize {
    HEALTH_ORDER
        .iter()
        .position(|h| *h == status)
        .unwrap_or(HEALTH_ORDER.len())
}

/// One `app list` row = one REGISTRATION (one Argo CD `Application`), which ADR 0062
/// defines as a bundle of 1..N workloads. The fields are exactly the facts the CLI's table
/// renders and Desktop's list will — absent facts are `None`, never a placeholder word:
/// each client words its own table cells from these values.
///
/// The order of the rows is the order the cluster listed the registrations in; nothing here
/// sorts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct AppListRow {
    /// `/metadata/name` — the Argo CD Application's own name (`<name>-<env>` for a
    /// per-environment deploy).
    pub name: Option<String>,
    /// Which deployment environment this registration targets (ADR 0044): the
    /// `apprafter.io/environment` label, else `status.environment`. `None` is a base-only
    /// app; the CLI renders that `(base)`.
    pub env: Option<String>,
    /// `spec.destination.namespace` — the namespace Argo CD creates
    /// (`CreateNamespace=true`) and applies every namespaced child into. ADR 0062 makes
    /// this a property of the whole registration.
    pub destination_namespace: Option<String>,
    /// How many `apprafter.io/Application` CRs this registration deploys — the bundle's
    /// size, counted out of `status.resources[]` by [`is_apprafter_workload`]. `None` means
    /// unmeasured: `status.resources` is absent until Argo CD has synced once. That is NOT
    /// the same as zero, which would read as "broken" for an application that is merely new.
    pub workloads: Option<u32>,
    /// The registration's repo URL as a reader sees it — and the only repo fact a client
    /// of this projection receives: the `https://` / `http://` scheme stripped for width,
    /// other schemes kept verbatim, the userinfo dropped under any scheme, and any query
    /// or fragment cut off. The everyday HTTPS / SSH / scp spellings stay recognisable
    /// (host and protocol visible, no login); the raw `repoURL` never leaves the
    /// projection. No field of this row carries a credential.
    pub repo: Option<String>,
    /// `status.sync.status` — Argo CD's sync verdict, `None` before the first sync.
    pub sync: Option<String>,
    /// The bundle's health verdict: the workload fold, or the registration's own verdict
    /// when it tracks no AppRafter workload. Argo CD's verdict on the CRs — never pod
    /// state; see the module docs.
    pub health: Health,
}

/// The health verdict one row carries (D.6: the distinction the CLI's HEALTH column draws
/// in its footer, as a typed fact instead of a footer for Desktop).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(rename = "AppListHealth"))]
#[serde(tag = "source", rename_all = "snake_case")]
pub enum Health {
    /// The bundle fold answered: this registration tracks at least one AppRafter workload,
    /// and [`BundleHealth`] is what folding every workload's health code says.
    Bundle {
        /// The fold.
        fold: BundleHealth,
    },
    /// No AppRafter workload is tracked — a registration Argo CD has not synced yet, or a
    /// raw YAML/Helm/Kustomize app surfaced by `--all-managed`, which deploys no AppRafter
    /// CR and whose only health verdict IS the registration's own `status.health.status`.
    /// `None` there is a registration Argo CD has not health-checked at all.
    Registration {
        /// The registration's own verdict, when recorded.
        status: Option<String>,
    },
}

/// The fold over a bundle's workload healths (ADR 0062): a row stands for a BUNDLE of
/// 1..N workloads, so a single word cannot say what a reader needs when the workloads
/// disagree — and a rollback pin must not hide behind a `Progressing` sibling
/// ([`HEALTH_ORDER`]'s masking note).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct BundleHealth {
    /// The worst code among the bundle's workload healths, in [`HEALTH_ORDER`]'s order —
    /// unrecognised worst of all ([`health_rank`]). Verbatim Argo CD wording: it is the
    /// code the cluster wrote.
    pub worst: String,
    /// How many of the bundle's workloads carry [`BundleHealth::worst`]. Equal to
    /// [`BundleHealth::total`] when every workload agrees — the case that renders as the
    /// single word, which is what keeps today's entire (N=1) fleet's tables unchanged.
    pub worst_count: u32,
    /// The workloads the bundle tracks in all — every `status.resources[]` entry that
    /// [`is_apprafter_workload`] counts, health-checked or not. An entry Argo CD has
    /// recorded but not yet health-checked carries no `health` key and counts as `Unknown`
    /// in the fold, never dropped: dropping it would misreport the denominator.
    pub total: u32,
    /// Workloads held at a rollback pin (`Suspended`). [`HEALTH_ORDER`] puts `Suspended`
    /// second-healthiest, so one `Progressing` sibling masks a pin on the Argo CD tile —
    /// and `app list` is the only listing in the product where a pin surfaces at all.
    pub pinned: u32,
}

/// `/pointer` as a string, or nothing.
fn string_at(app: &Value, pointer: &str) -> Option<String> {
    app.pointer(pointer)
        .and_then(Value::as_str)
        .map(String::from)
}

/// Which deployment environment a registration targets (ADR 0044, 1.83j): the
/// `apprafter.io/environment` label first, then `status.environment`, then nothing — a
/// base-only app. The CLI's per-env aggregation (`app status`) resolves the same way, so
/// the two surfaces cannot disagree.
pub fn deployment_environment(app: &Value) -> Option<String> {
    app.pointer("/metadata/labels/apprafter.io~1environment")
        .and_then(Value::as_str)
        .or_else(|| app.pointer("/status/environment").and_then(Value::as_str))
        .map(String::from)
}

/// The repo URL as a reader sees it (the CLI's `REPO` cell fact, and the only repo fact a
/// client of this projection receives): the `https://` / `http://` scheme stripped for
/// width, the userinfo dropped under any scheme — `user` and `user:password@` alike, since
/// a bare name is still one half of a login — and any query or fragment cut off, where a
/// credential can hide (`?token=…`, `#…`). The everyday spellings survive whole:
/// `https://host/repo` as `host/repo`, `ssh://git@host/repo` as `ssh://host/repo`, the
/// scp form `git@host:acme/x.git` as `host:acme/x.git` — a reader still sees WHICH remote
/// and WHAT protocol, never a login. Anything else (a scheme-less `host/path`) stays
/// verbatim. This is a display fact, not `normalise_git_url`'s rewrite: the raw `repoURL`
/// never leaves the projection at all.
pub fn display_repo_url(repo: &str) -> String {
    // A query or fragment is cut FIRST, so an `@`, `:` or `/` inside it can never be
    // mistaken for part of the authority (`?token=a@b`).
    let body = match repo.find(['?', '#']) {
        Some(at) => &repo[..at],
        None => repo,
    };
    // The scheme prefix the display keeps: `https://` / `http://` are stripped for width,
    // any other scheme stays verbatim — rewriting how a reader's remote is spelled tells
    // them their Argo CD clones over a protocol it does not.
    let (kept_prefix, authority_and_rest) = match body
        .strip_prefix("https://")
        .or_else(|| body.strip_prefix("http://"))
    {
        Some(rest) => ("", rest),
        None => {
            if let Some(rest) = body.strip_prefix("//") {
                ("//", rest)
            } else if let Some((scheme, rest)) = body.split_once("://").filter(|(s, _)| {
                s.starts_with(|c: char| c.is_ascii_alphabetic())
                    && s.bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"+-.".contains(&b))
            }) {
                (&body[..scheme.len() + 3], rest)
            } else {
                // In scp syntax a colon after user@host starts the path. An @ inside
                // that path is part of the repo name, not another login separator.
                if let Some((prefix, path)) = body.split_once(':') {
                    if !prefix.contains('/') {
                        if let Some((_, host)) = prefix.rsplit_once('@') {
                            return format!("{host}:{path}");
                        }
                    }
                }
                ("", body)
            }
        }
    };
    // The authority runs to the first path slash; the scp form has none before its
    // `host:path` colon, which then rides in the authority — `git@host:acme` with the
    // `/x` after — and is kept that way, minus its userinfo.
    let authority_end = authority_and_rest
        .find('/')
        .unwrap_or(authority_and_rest.len());
    let authority = &authority_and_rest[..authority_end];
    let path = &authority_and_rest[authority_end..];
    match authority.rfind('@') {
        // `user` or `user:password@` is dropped whole: a bare name is one half of a
        // login, and the display says which host and protocol, not who clones.
        Some(at) => format!("{kept_prefix}{}{path}", &authority[at + 1..]),
        None => format!("{kept_prefix}{authority_and_rest}"),
    }
}

/// How many AppRafter `Application` CRs a registration deploys, or `None` while
/// `status.resources` is absent (before the first sync) — unmeasured, never zero.
pub fn workload_count(app: &Value) -> Option<u32> {
    let resources = app.pointer("/status/resources").and_then(Value::as_array)?;
    let count = resources
        .iter()
        .filter(|r| is_apprafter_workload(r))
        .count();
    Some(u32::try_from(count).unwrap_or(u32::MAX))
}

/// The bundle fold, or `None` when the registration tracks no AppRafter workload at all —
/// an unsynced registration, or a raw-YAML app under `--all-managed`. The caller falls
/// back to the registration's own verdict ([`health_of`] does it for both clients).
///
/// When every workload agrees the fold is that word with `worst_count == total`, which is
/// what keeps a client's N=1 cell byte-identical to the pre-fold table. The worst code, the
/// counts and the pins are the interpretation; the words a client renders from them are its
/// own.
pub fn bundle_health(app: &Value) -> Option<BundleHealth> {
    let resources = app.pointer("/status/resources").and_then(Value::as_array)?;
    let healths: Vec<&str> = resources
        .iter()
        .filter(|r| is_apprafter_workload(r))
        // An entry Argo CD has not yet health-checked has no `health` key at all;
        // `Unknown` is what every client of this fold calls that.
        .map(|r| {
            r.pointer("/health/status")
                .and_then(Value::as_str)
                .unwrap_or("Unknown")
        })
        .collect();
    // `max_by_key` would keep the LAST maximum, and two *different* unrecognised codes tie
    // at the bottom rank — naming the later one would be arbitrary. Strictly-greater keeps
    // the first, i.e. the order Argo CD records the resources in. An empty fold (the
    // registration tracks no AppRafter workload) is `None` here, and the caller falls back
    // to the registration's own verdict.
    let worst = healths.iter().copied().reduce(|acc, h| {
        if health_rank(h) > health_rank(acc) {
            h
        } else {
            acc
        }
    })?;
    let worst_count = healths.iter().filter(|h| **h == worst).count();
    let pinned = healths.iter().filter(|h| **h == "Suspended").count();
    Some(BundleHealth {
        worst: worst.to_string(),
        worst_count: u32::try_from(worst_count).unwrap_or(u32::MAX),
        total: u32::try_from(healths.len()).unwrap_or(u32::MAX),
        pinned: u32::try_from(pinned).unwrap_or(u32::MAX),
    })
}

/// The row's health verdict: the bundle fold when the registration tracks an AppRafter
/// workload, else the registration's own `status.health.status` (which a raw app's only
/// verdict is), else nothing recorded.
pub fn health_of(app: &Value) -> Health {
    match bundle_health(app) {
        Some(fold) => Health::Bundle { fold },
        None => Health::Registration {
            status: string_at(app, "/status/health/status"),
        },
    }
}

/// One registration, projected.
pub fn row(app: &Value) -> AppListRow {
    AppListRow {
        name: string_at(app, "/metadata/name"),
        env: deployment_environment(app),
        destination_namespace: string_at(app, "/spec/destination/namespace"),
        workloads: workload_count(app),
        repo: string_at(app, "/spec/source/repoURL")
            .as_deref()
            .map(display_repo_url),
        sync: string_at(app, "/status/sync/status"),
        health: health_of(app),
    }
}

/// Narrow a list of registrations to the rows `app list` shows. Without `all_projects`,
/// an Application whose `spec.project` is absent is DROPPED, not kept — the filter is an
/// allow-list on an exact match, so an unparseable CR cannot leak into a project-scoped
/// listing. The order the cluster listed them in is kept.
pub fn filter<'a>(items: &'a [Value], project: &str, all_projects: bool) -> Vec<&'a Value> {
    if all_projects {
        return items.iter().collect();
    }
    items
        .iter()
        .filter(|app| app.pointer("/spec/project").and_then(Value::as_str) == Some(project))
        .collect()
}

/// The projection: the rows `app list` renders, in cluster list order. This is the one
/// place the project filter, the environment resolution, the workload count, the repo
/// display and the health fold meet — both clients' lists start here.
pub fn rows(items: &[Value], project: &str, all_projects: bool) -> Vec<AppListRow> {
    filter(items, project, all_projects)
        .into_iter()
        .map(|app| row(app))
        .collect()
}

/// The section's read (D.6): the ONE scoped registration list — managed-only unless
/// `all_managed` — then [`rows`]. A failed read is the read's own error (the CLI's
/// `kubectl get applications failed (…)`, B2's shape), never an empty list; an empty
/// cluster or a filter that matched nothing is `Ok` with no rows, and each client words
/// that emptiness its own way. No second read happens: no pods, no nodes, nothing but this
/// list.
pub fn read_with(
    kube: &dyn Kube,
    project: &str,
    all_projects: bool,
    all_managed: bool,
    cancel: &CancellationToken,
) -> CoreResult<Vec<AppListRow>> {
    let items = kube.list(registrations(all_managed), cancel)?;
    Ok(rows(&items, project, all_projects))
}

// -------------------------------------------------------------------------------------------
// `app status` — registration addressing (WI-1055)
//
// What moved here from `platform-cli`'s `commands::app`, unchanged in meaning: the
// render-plan decision over one registration's workload references, the aggregate
// selector verdict across the application's per-environment deployments, and the
// deduplicated candidate list behind the `--workload` not-found message. The workload
// references themselves ([`CrRef`], [`apprafter_app_refs`]) are `crate::rollup`'s since
// D.5-d1, one copy for `app open`, `app status`, the roll-up and Desktop; the namespace
// fallback (entry namespace, else the registration's `spec.destination.namespace`, else
// UNKNOWN) and the never-drop-an-unresolvable-ref rule live there with them.
// -------------------------------------------------------------------------------------------

/// What `app status` renders for ONE registration, once the workloads it
/// deploys are known (ADR 0062).
///
/// The decision is separated from the rendering because it is the whole
/// of the bug: the pre-2.27 code took the first workload of however many
/// and scoped five cluster reads to it, and no test could observe that
/// choice because it was fused to the IO. Each client words its own
/// rendering per arm; nothing here prints.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StatusPlan {
    /// Render the full per-workload block for this one — the single
    /// workload of a single-workload bundle, or the one `--workload`
    /// named.
    Detail(CrRef),
    /// Render one row per workload, with a pointer at `--workload`.
    /// NEVER N full blocks: a bundle of six would bury the one that is
    /// broken under five that are not.
    Summary(Vec<CrRef>),
    /// `--workload` named something this registration does not deploy.
    /// Carries what it DOES deploy, because the likeliest cause is a
    /// typo and the second is the addressing rule not being known yet.
    UnknownWorkload {
        /// The name the caller asked for.
        asked: String,
        /// What this registration deploys instead, in Argo CD's order.
        available: Vec<String>,
    },
    /// The registration tracks no workload at all.
    ///
    /// Distinct from `Summary(vec![])` on purpose. `status.resources[]`
    /// is empty until Argo CD's first sync, and an empty summary table
    /// would tell an operator their registration deploys nothing when
    /// the truth is that nothing is known yet. The CLI renders the
    /// pre-2.27 `(workload detail unavailable — app not synced yet)`
    /// line for it, unchanged.
    NoWorkloads,
}

/// Pure helper — did this plan ANSWER the caller's `--workload`?
///
/// Purely about addressing: did the name the caller typed name something
/// this registration deploys. It says nothing about whether the block
/// can then be drawn — `Detail` over a workload whose namespace is
/// UNKNOWN is a match that renders nothing, and reading "no" out of that
/// is what made `app status` report `deploys no workload 'web'. It
/// deploys: web.` and exit non-zero on a state `apprafter_app_refs`
/// documents as real.
///
/// `Summary` counts as matched because a summary is only ever reached
/// with no selector at all, so there is no question outstanding.
pub fn plan_matched_selector(plan: &StatusPlan) -> bool {
    matches!(plan, StatusPlan::Detail(_) | StatusPlan::Summary(_))
}

/// Pure helper — decide what a client renders for one registration. No
/// IO, no clock: the whole addressing rule is table-tested without a
/// cluster.
///
/// INVARIANT: `--workload` is validated even at N=1. Accepting any name
/// when there is only one workload would let a typo silently render a
/// different application's block than the one the reader asked for —
/// and at N=1 the registration name and the workload name are usually
/// the same string, so the typo is easy to make and invisible to catch.
pub fn status_render_plan(refs: &[CrRef], workload: Option<&str>) -> StatusPlan {
    if refs.is_empty() {
        // Before ANY other rule: with nothing synced there is neither a
        // summary to render nor a set of names to correct `--workload`
        // against, and "there is no workload `api`" would be a narrower
        // and wronger claim than "nothing has synced yet".
        return StatusPlan::NoWorkloads;
    }
    match workload {
        Some(asked) => match refs.iter().find(|r| r.name == asked) {
            Some(r) => StatusPlan::Detail(r.clone()),
            None => StatusPlan::UnknownWorkload {
                asked: asked.to_string(),
                available: refs.iter().map(|r| r.name.clone()).collect(),
            },
        },
        None if refs.len() == 1 => StatusPlan::Detail(refs[0].clone()),
        None => StatusPlan::Summary(refs.to_vec()),
    }
}

/// Pure helper — the AGGREGATE selector verdict over ALL of one
/// application's per-environment registrations, the fold `app status`
/// exits on (ADR 0062): a workload that exists in `prod` but not in
/// `dev` must not abort the whole command — each registration's section
/// says what it holds, and only a selector that matched NOWHERE is an
/// error, worded by the caller from [`deployed_workload_names`].
pub fn any_matched_selector(plans: &[StatusPlan]) -> bool {
    plans.iter().any(plan_matched_selector)
}

/// Pure helper — every workload name the application's registrations
/// deploy, deduplicated and sorted: the candidate list the `--workload`
/// not-found message names (ADR 0062 §Addressing — the courtesy lives
/// on the error path). The same bundle name repeats across environments,
/// so the dedup is what keeps the list one workload long, and the sort
/// is what keeps the message stable from run to run regardless of the
/// order the cluster listed the registrations in.
pub fn deployed_workload_names(apps: &[Value]) -> Vec<String> {
    let mut names: Vec<String> = apps
        .iter()
        .flat_map(|app| apprafter_app_refs(app))
        .map(|r| r.name)
        .collect();
    names.sort();
    names.dedup();
    names
}

#[cfg(test)]
mod tests;
