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
//! the moment it applies the Deployment — and never pod state. The LIST read
//! ([`read_with`]) still touches nothing but that one scoped registration list, and its
//! verdict is still Argo CD's; the pod reads arrived with WI-1056's drill-in
//! ([`registration_with`], [`workload_pods_with`]) and stay scoped to the EXACT selected
//! registration and the one workload it drills into — what those pods are is the
//! cluster's own typed answer, never something Argo's verdict implies, and never a raw
//! object (a fact carries names, counts and the words the cluster wrote, nothing else).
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

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::cancel::CancellationToken;
use crate::error::{CoreError, CoreResult};
use crate::kube::{kube_error_kind, Kube, KubeErrorKind, KubeGet, KubeList, KubeScope};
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

/// The label value [`MANAGED_SELECTOR`] selects: the fact the visible rows are scoped by,
/// which the exact-object read also demands of the primary before it reveals anything.
const MANAGED_LABEL_VALUE: &str = "apprafter";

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

// -------------------------------------------------------------------------------------------
// The selected registration's drill-in (WI-1056)
//
// Desktop's entry point is the selected list row's argocd `metadata.name`, and this is the
// typed, cancellable read behind it: the EXACT registration object (never a suffix split
// of a hyphenated name, never a sibling environment's, never an unfiltered fallback),
// validated BEFORE anything is revealed — the object must answer the requested name
// itself, carry the managed scope the visible rows are scoped by, and sit in the
// requested AppProject visibility; only then does it count as the primary. Its real
// logical application label decides whether per-environment siblings are read at all (a
// legacy registration has none and is exact-only), and the selected workload's real pods
// are read namespaced on drill-in. The pure decisions stay the WI-1055 projections:
// [`status_render_plan`] decides which workload a drill-in reads (and when it must read
// none), [`apprafter_app_refs`] resolves the namespaces; this section adds only the reads
// and the typed facts they return — known facts only, never a raw cluster object, never a
// repo URL with its userinfo or query, never a pod health inferred from Argo's verdict.
// -------------------------------------------------------------------------------------------

/// One workload the registration deploys, with the namespace its pods live in — the
/// serialisable shape of [`CrRef`] (that type carries no serde; everything that crosses
/// the IPC is defined in this file). The namespace is [`apprafter_app_refs`]'s resolution:
/// the `status.resources[]` entry's own, else the registration's
/// `spec.destination.namespace`, else `None` — UNKNOWN, which a caller must refuse to pass
/// to `kubectl -n`, never "default" and never the empty string.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct WorkloadRef {
    /// `None` is unknown: no entry namespace and no destination namespace. The drill-in
    /// read answers it with [`NoPodRead::NamespaceUnknown`] instead of guessing a
    /// namespace to read in.
    pub namespace: Option<String>,
    /// The AppRafter `Application` CR's name — the name the operator stamps
    /// `app.kubernetes.io/name=<name>` on the workload's pods with.
    pub name: String,
}

/// Every workload the registration deploys, namespaces resolved, in the order Argo CD
/// records them — the projection of [`apprafter_app_refs`] into the serialisable shape.
/// An entry whose namespace cannot be resolved is still here (dropping it would silently
/// lose a workload); it just drills in to [`NoPodRead::NamespaceUnknown`].
pub fn workload_refs(app: &Value) -> Vec<WorkloadRef> {
    apprafter_app_refs(app)
        .into_iter()
        .map(|r| WorkloadRef {
            namespace: r.namespace,
            name: r.name,
        })
        .collect()
}

/// One pod's known facts — only what the pod object records, verbatim: the phase the
/// kubelet wrote (or none, never an invented word), the container counts, the restart
/// counter, the waiting reason the container state names. No age (a fact has no clock in
/// it — the client that displays an age owns its `now`), no health verdict, nothing
/// derived from Argo CD.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct PodFact {
    /// `/metadata/name`.
    pub name: Option<String>,
    /// `/status/phase`, verbatim; `None` when the kubelet has written none yet.
    pub phase: Option<String>,
    /// How many container statuses report ready.
    pub ready: u32,
    /// The denominator that count is out of: the container statuses when the kubelet has
    /// written ANY, else `spec.containers` — an EMPTY statuses array is not a denominator,
    /// the same rule the CLI's cell applies, so a pod with `containerStatuses: []` reads
    /// `0/<spec containers>`, never `0/0` — else `None`, unknown, never a made-up 1.
    pub containers: Option<u32>,
    /// The sum of the container statuses' `restartCount` (0 when none are written).
    pub restarts: u64,
    /// The first container status' `state.waiting.reason`, verbatim — `CrashLoopBackOff`,
    /// `ContainerCreating`, … — the CLI's first-status rule, as a fact instead of a cell.
    pub waiting: Option<String>,
}

/// A Kubernetes object name: an RFC 1123 subdomain — dot-separated segments of at most 63
/// lowercase alphanumeric-or-hyphen characters, each starting and ending alphanumeric, 253
/// characters in all. The rule BOTH ends of the drill-in are held to: the registration
/// identifier before its GET, the workload's inner name and namespace before any argv is
/// built from them — a name the apiserver could never have given an object is refused
/// before the cluster is asked, never passed through to `kubectl`.
fn is_dns_subdomain(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 253
        && name.split('.').all(|segment| {
            !segment.is_empty()
                && segment.len() <= 63
                && segment
                    .bytes()
                    .all(|b| b.is_ascii_digit() || b.is_ascii_lowercase() || b == b'-')
                && segment.starts_with(|b: char| b.is_ascii_alphanumeric())
                && segment.ends_with(|b: char| b.is_ascii_alphanumeric())
        })
}

/// A namespace: RFC 1123 label — a DNS subdomain of a single segment. The same shape
/// the CLI's `validate_dns_1123` demands of an `app add` name (lowercase `[a-z0-9-]`,
/// no leading or trailing `-`), held to by WI-1077's registration prepare for the
/// logical name and the env before anything is derived or queried.
pub(crate) fn is_dns_label(name: &str) -> bool {
    !name.contains('.') && is_dns_subdomain(name)
}

/// The pods a pod list answered, as typed facts in list order.
pub fn pod_facts(items: &[Value]) -> Vec<PodFact> {
    items.iter().map(pod_fact).collect()
}

/// One pod object, projected into its known facts.
pub fn pod_fact(pod: &Value) -> PodFact {
    let statuses = pod
        .pointer("/status/containerStatuses")
        .and_then(Value::as_array);
    let ready = statuses
        .map(|s| {
            s.iter()
                .filter(|c| c.get("ready").and_then(Value::as_bool) == Some(true))
                .count()
        })
        .unwrap_or(0);
    let restarts = statuses
        .map(|s| {
            s.iter()
                .map(|c| c.get("restartCount").and_then(Value::as_i64).unwrap_or(0))
                .sum::<i64>()
        })
        .unwrap_or(0)
        .max(0);
    let waiting = statuses.and_then(|s| {
        s.iter().find_map(|c| {
            c.pointer("/state/waiting/reason")
                .and_then(Value::as_str)
                .map(String::from)
        })
    });
    PodFact {
        name: string_at(pod, "/metadata/name"),
        phase: string_at(pod, "/status/phase"),
        ready: u32::try_from(ready).unwrap_or(u32::MAX),
        containers: statuses
            .and_then(|s| (!s.is_empty()).then_some(s.len()))
            .or_else(|| {
                pod.pointer("/spec/containers")
                    .and_then(Value::as_array)
                    .map(|a| a.len())
            })
            .map(|n| u32::try_from(n).unwrap_or(u32::MAX)),
        restarts: u64::try_from(restarts).unwrap_or(u64::MAX),
        waiting,
    }
}

/// What the drill-in pod read answered (WI-1056). ZERO pods is a [`PodFacts::Listed`] with
/// an empty list — a fact, never a failure; a read the cluster refused or could not answer
/// is [`PodFacts::Failed`] carrying the classified kind, so a caller keeps the
/// registration facts it already had and words the refusal its own way.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PodFacts {
    /// The namespace answered: the pods it listed, possibly zero.
    Listed {
        /// The pods, in cluster list order.
        pods: Vec<PodFact>,
    },
    /// No answer. `reason` is the same classification every read gets from
    /// [`kube_error_kind`] — `forbidden` (denied), `object_not_found` (the namespace is
    /// not there), `unreachable`, … — and nothing more: the caller words the refusal, and
    /// no stderr, URL or object rides along.
    Failed {
        /// The classified why.
        reason: KubeErrorKind,
    },
}

/// Why no pod read happened (WI-1056) — the typed answer to a drill-in that cannot read:
/// every arm here is an ANSWER (the caller keeps its registration facts and words the
/// why), never an empty pod list and never an error.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(tag = "why", rename_all = "snake_case")]
pub enum NoPodRead {
    /// `status.resources[]` is empty — nothing has synced yet, so there is no workload to
    /// read pods for. The same state [`StatusPlan::NoWorkloads`] answers.
    NotSynced,
    /// The bundle deploys several workloads and none was picked: the chooser's case. No
    /// read is made for a bundle the reader has not narrowed.
    ChooseWorkload {
        /// What it could pick from, in Argo CD's order.
        available: Vec<String>,
    },
    /// The picked name deploys nowhere in this registration — a typo's answer, carrying
    /// what it DOES deploy.
    UnknownWorkload {
        /// The name the caller asked for.
        asked: String,
        /// What this registration deploys instead, in Argo CD's order.
        available: Vec<String>,
    },
    /// The selected workload's namespace is UNKNOWN ([`CrRef`]'s documented `None`): there
    /// is no `-n` to read with, and guessing one would read another application's pods.
    NamespaceUnknown {
        /// The workload that has no resolvable namespace.
        name: String,
    },
    /// The selected workload's identity failed the object-name checks — the inner name or
    /// its namespace cannot be a Kubernetes object address, so no argv is built from it
    /// and no child read runs. Carries what the primary's resources answered, unused.
    InvalidIdentity {
        /// The workload name the cluster answered with.
        name: String,
        /// The resolved namespace, when one resolved at all.
        namespace: Option<String>,
    },
}

/// The outcome of the drill-in pod read: either a typed no-read, or the pods.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(tag = "read", rename_all = "snake_case")]
pub enum WorkloadPods {
    /// No pod read happened, and [`NoPodRead`] is why.
    NotAsked {
        /// The typed why.
        why: NoPodRead,
    },
    /// The read went out and [`PodFacts`] is what came back — pods, zero pods, or the
    /// classified refusal.
    Answered {
        /// What the cluster answered.
        facts: PodFacts,
    },
}

/// The named registration's read outcome (WI-1056). `Missing` covers EVERY no-match — the
/// name was blank, the cluster has no such object, or the object it answered is not the
/// requested VISIBLE registration (a different object by that name, an unmanaged one, one
/// outside the requested AppProject visibility). All of them reveal no facts and issue no
/// follow-up: a caller can never silently render another environment's registration, and
/// never half of one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(tag = "registration", rename_all = "snake_case")]
pub enum NamedRegistration {
    /// The exact named registration answered, as [`RegistrationStatus`]. Boxed: beside
    /// `Missing`'s nothing the status's several hundred bytes are clippy's
    /// `large_enum_variant`; serde and ts-rs see through.
    Found {
        /// Its typed facts.
        status: Box<RegistrationStatus>,
    },
    /// No registration by that exact name in Argo CD's namespace.
    Missing,
}

/// The application's sibling registrations, as the scoped sibling list answered (WI-1056).
/// A refusal and an empty scope are DIFFERENT facts: `Unavailable` keeps the primary's own
/// facts and says the siblings could not be read; `Listed` with no rows says the scope WAS
/// read and has nothing else to show; `Unlabelled` says the primary is a legacy
/// registration with no logical application label, so no sibling scope exists and none was
/// asked.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(tag = "siblings", rename_all = "snake_case")]
pub enum SiblingFacts {
    /// The scoped sibling list answered: the visible sibling rows, possibly none.
    Listed {
        /// The rows, in cluster list order.
        rows: Vec<AppListRow>,
    },
    /// The sibling list was refused or could not answer — `reason` is the classification
    /// every read gets ([`kube_error_kind`]). The primary's own facts are unaffected.
    Unavailable {
        /// The classified why.
        reason: KubeErrorKind,
    },
    /// The primary carries no logical application label — a legacy registration, exact
    /// only. There is nothing to match siblings by, and NO sibling list is issued.
    Unlabelled,
}

/// The selected workload CR's image-pin annotation (`apprafter.io/image-pin`), as the
/// CR itself answers (WI-1120). The three answers stay distinct: a pin is the
/// annotation's reference verbatim; a read CR without the annotation is a MEASURED
/// not-pinned, never a read failure dressed up; and an annotation whose value is not a
/// string leaves the pin state unavailable — never "not pinned".
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(tag = "pin", rename_all = "snake_case")]
pub enum ImagePin {
    /// The CR carries the annotation; `reference` is its value, verbatim.
    Pinned {
        /// The pinned image reference the annotation holds, verbatim.
        reference: String,
    },
    /// The CR was successfully read whole and carries no such annotation — a measured
    /// absence, never invented and never a refusal.
    NotPinned,
    /// The annotation's value is not a string, so its shape is unreadable: the pin state
    /// is unavailable, never "not pinned".
    Malformed,
}

/// The selected workload CR's observed image facts (`status.image`), when the operator
/// reports them (WI-1120): the tag the CR tracks and the resolved reference the operator
/// last resolved it to, both verbatim. Each absent field is unreported (`imagePolicy
/// resolve: off`, or no resolution yet) — unavailable, never invented.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct ImageStatus {
    /// The CR's `status.image.tag`, verbatim — the tracked tag it deploys.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts", ts(optional))]
    pub tag: Option<String>,
    /// The CR's `status.image.resolved`, verbatim — the resolved image reference
    /// (`repo@sha256:…`) the tag last resolved to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts", ts(optional))]
    pub resolved: Option<String>,
}

/// The selected workload's own AppRafter `Application` CR (`application.apprafter.io`),
/// read by its EXACT inner name in its resolved namespace (WI-1056).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(tag = "cr", rename_all = "snake_case")]
pub enum CrFacts {
    /// The CR is there. `phase` is the operator's `status.phase`, verbatim — `None` when
    /// the CR has not been given one yet, a fact and never an invented word. No other
    /// field of the CR rides along. WI-1120 projects the same object's image-pin
    /// annotation ([`ImagePin`]) and observed image facts ([`ImageStatus`]): a live read
    /// always measures the pin (the CR it read is whole), while `pin: None` is the
    /// OLDER answer's shape — an answer recorded before these facts existed — and stays
    /// unavailable, never "not pinned".
    Found {
        /// The CR's `status.phase`, verbatim.
        phase: Option<String>,
        /// The CR's image-pin annotation, measured ([`ImagePin`]).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "ts", ts(optional))]
        pin: Option<ImagePin>,
        /// The CR's observed image facts ([`ImageStatus`]), when reported.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "ts", ts(optional))]
        image: Option<ImageStatus>,
    },
    /// No CR by that exact inner name in that namespace. The pods read still answers
    /// independently ([`SelectedWorkload::Read`] carries both).
    Missing,
    /// The read was refused or could not answer — `reason` is the classification every
    /// read gets ([`kube_error_kind`]). The pods read is unaffected.
    Failed {
        /// The classified why.
        reason: KubeErrorKind,
    },
}

/// The selected workload's two child reads: the exact inner CR and, INDEPENDENTLY, its
/// pods. Either can fail without costing the other its facts; only a cancellation aborts
/// the whole drill-in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct WorkloadDetail {
    /// The workload these facts are about — the ref the primary's own resources named,
    /// namespace resolved and validated.
    pub workload: WorkloadRef,
    /// The exact inner CR read.
    pub cr: CrFacts,
    /// The pods read.
    pub pods: PodFacts,
}

/// Whether the drill-in descended into a workload, and what it read there (WI-1056). A
/// chooser, an unknown identity and an unsynced bundle issue NO child read; a READ carries
/// both child outcomes even when one of them failed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(tag = "selected", rename_all = "snake_case")]
pub enum SelectedWorkload {
    /// No drill-in was asked for — [`registration_with`]'s answer: it reads the primary
    /// and its siblings and nothing else.
    NotRequested,
    /// A workload was selected (by name, or the bundle's unique default) and both child
    /// reads ran.
    Read {
        /// The child reads' subject and outcomes.
        detail: WorkloadDetail,
    },
    /// No child read happened, and [`NoPodRead`] is why — including the validated-away
    /// identities nothing may be read through.
    NotAsked {
        /// The typed why.
        why: NoPodRead,
    },
}

/// The exact selected registration's typed facts (WI-1056): what a drill-in screen
/// renders for one list row's registration. The row is the SAME projection the list
/// rendered ([`row`] — the credentials boundary included, [`display_repo_url`]'s); the
/// workloads and pods are the cluster's own answers. Nothing raw rides along: no cluster
/// object, no repo URL beyond the display fact, no Argo CD repository credential.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct RegistrationStatus {
    /// The selected registration's list-row facts — the row the reader clicked,
    /// projected once.
    pub row: AppListRow,
    /// The logical application label (`apprafter.io/application`) the operator or
    /// `app add` stamped, exactly as the cluster carries it. `None` is a LEGACY
    /// registration (`apprafter app add` before 2.9 registered a single Argo CD
    /// Application named exactly `<name>` with no label): such a registration is
    /// addressed exactly and has no addressable siblings.
    pub application: Option<String>,
    /// Every workload the registration deploys, namespaces resolved
    /// ([`workload_refs`]).
    pub workloads: Vec<WorkloadRef>,
    /// Whether this registration answers to the DEFAULT visibility every existing
    /// write and stream operation verifies — the apprafter-managed label AND
    /// AppProject `apps` ([`list_scope::DEFAULT_PROJECT`]). This is a DIFFERENT fact
    /// from the read scope that surfaced the row (WI-1158): a registration a wider
    /// list scope revealed is still read-only unless it sits inside this visibility,
    /// and one that does stays actionable whatever scope the list was read under. A
    /// client advertises its write sections only where this is true; `false` is the
    /// truthful read-only state, never an error, and no write check is widened or
    /// skipped because of it — the operations' own exact checks still run.
    pub operations_eligible: bool,
    /// The application's OTHER per-environment registrations, as the scoped sibling list
    /// answered ([`SiblingFacts`]): listed rows (possibly none), an unavailable scope
    /// (the primary's facts retained), or no addressable siblings at all (the legacy,
    /// unlabelled primary — no sibling read issued). Listed rows keep the visible rows'
    /// scope exactly: [`REGISTRATIONS_MANAGED`] + the project filter, matched by the
    /// application label, the selected registration excluded, cluster list order.
    pub siblings: SiblingFacts,
    /// The registration's requested Git revision (`spec.source.targetRevision`),
    /// verbatim — what the operator asked Argo CD to sync (WI-1120). A rollback patch
    /// writes exactly this field; it is a REQUEST, never evidence of what synced.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts", ts(optional))]
    pub target_revision: Option<String>,
    /// The registration's observed sync revision (`status.sync.revision`), verbatim —
    /// what Argo CD last synced (WI-1120). Held beside [`Self::target_revision`], never
    /// folded into it: neither revision proves the other.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts", ts(optional))]
    pub sync_revision: Option<String>,
    /// Whether the drill-in descended into a workload, and what it read there
    /// ([`SelectedWorkload`]). [`registration_with`] — the primary-and-siblings read —
    /// reports [`SelectedWorkload::NotRequested`] here: it was not asked to drill in.
    pub selected: SelectedWorkload,
    /// `spec.project` — the AppProject this registration lives in, the visibility scope
    /// the exact read enforces (WI-1157). `None` is genuinely unwritten, or an answer
    /// that predates the fact: unavailable, never a made-up default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts", ts(optional))]
    pub project: Option<String>,
    /// `spec.source.path` — the directory in the repo Argo CD renders this registration
    /// from (WI-1157). `None` where the registration writes no path: Argo CD's implicit
    /// repo root is ITS default, not a fact the cluster wrote, and an answer predating
    /// the fact stays absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts", ts(optional))]
    pub source_path: Option<String>,
    /// The registration's OWN Argo CD health verdict (`status.health.status`), held
    /// BESIDE the row's workload fold ([`AppListRow::health`]) (WI-1157): the
    /// registration's aggregate and the children's roll-up are two different facts that
    /// can disagree — a bundle mid-rollout is `Progressing` under a parent Argo CD has
    /// not re-checked, and vice versa — and neither stands in for the other. `None` is a
    /// registration Argo CD has not health-checked at all (or an answer predating the
    /// fact).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts", ts(optional))]
    pub argo_health: Option<String>,
    /// The registration's Argo CD conditions (`status.conditions[]`), every message's
    /// line structure kept ([`RegistrationCondition`]) (WI-1157): a manifest-generation
    /// refusal's remedy and its failing-workload table ride whole, exactly as
    /// `app status` prints them — redacted and bounded before the wire. `None` is the
    /// honest absent: the object the get answered wrote no `status.conditions` at all
    /// (or the answer predates the fact) — never conflated with a present set, which is
    /// Argo CD reporting the set and finding none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts", ts(optional))]
    pub conditions: Option<RegistrationConditions>,
    /// The last three deployments out of `status.history`, NEWEST first (WI-1157) —
    /// Argo CD appends, so the newest entry is last and the CLI's same reversal applies:
    /// id, revision and deployed time, the cluster's own words. `None` is the object
    /// writing no history (or an answer predating the fact); `Some(empty)` is Argo CD
    /// reporting the list and finding no deployments — three different facts, kept
    /// three.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts", ts(optional))]
    pub history: Option<Vec<RegistrationHistoryEntry>>,
    /// The tracked `status.resources[]` rows (the CLI's `--resources` table, WI-1157),
    /// every entry the cluster listed — the bundle's AppRafter workloads beside any raw
    /// tracked kind — each field the cluster's own answer. `None` is `status.resources`
    /// unsynced-absent (or an answer predating the fact); `Some(empty)` is measured.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts", ts(optional))]
    pub resources: Option<Vec<TrackedResourceRow>>,
}

/// One Argo CD condition of the selected registration (WI-1157): the condition's own
/// `type` — the name a reader looks up (`ComparisonError`, `SyncError`, …) — and the
/// message's own lines, folded exactly as `app status` folds them. Nothing is dropped
/// and nothing is counted: the remedy and the failing-workload table live in the detail
/// lines, and a "(+N more lines)" summary would re-create the trip to the Argo CD UI
/// this projection exists to remove.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct RegistrationCondition {
    /// `status.conditions[].type`, verbatim — `Unknown` where the cluster wrote none,
    /// the CLI's same default.
    #[serde(rename = "type")]
    pub type_: String,
    /// The message's own folded lines ([`fold_condition_message`]), redacted and
    /// bounded ([`argo_conditions`]). The first line rides the type when a client
    /// renders `<Type>: <first line>`; an empty vec is a condition with no message,
    /// which a client still names — the type alone says which surface to look at.
    pub lines: Vec<String>,
    /// Whether the wire bounds cut this message: `true` means `lines` are a PREFIX of
    /// the cluster's text, not the whole, and a client says so in its own words — the
    /// full text stays in the cluster, and `app status` still prints it unbounded.
    pub truncated: bool,
}

/// The registration's conditions as one bounded set (WI-1157): the items Argo CD
/// reported, in the cluster's order, redacted and line-bounded per condition — and the
/// count of further conditions the set bound dropped WHOLE, so a client can say a cut
/// happened instead of rendering a silently shortened list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct RegistrationConditions {
    /// The kept conditions, cluster order.
    pub items: Vec<RegistrationCondition>,
    /// How many further conditions the set bound dropped whole (`0` is nothing
    /// dropped — the whole reported set is here). A dropped condition's facts are
    /// nowhere on the wire; `app status` still prints it.
    pub dropped: u32,
}

/// One deployment out of the registration's `status.history` (WI-1157), the facts the
/// CLI's `Recent revisions` tail renders: the deployment's own id, the Git revision it
/// synced and when Argo CD deployed it, each the cluster's own words — the timestamp
/// verbatim machine form, and a revision never echoed through anything URL- or
/// credential-shaped ([`honest_ref`], the two readback revisions' rule).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct RegistrationHistoryEntry {
    /// The deployment's own id, as Argo CD numbers them; `None` where the entry
    /// carries none — a made-up 0 would read as a real first deployment.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts", ts(optional))]
    pub id: Option<u64>,
    /// The Git revision the deployment synced, verbatim; `None` where absent or not
    /// a plain reference.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts", ts(optional))]
    pub revision: Option<String>,
    /// `deployedAt`, the cluster's own timestamp verbatim — a client formats or
    /// passes through, never invents.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts", ts(optional))]
    pub deployed_at: Option<String>,
}

/// One tracked resource row out of the registration's `status.resources[]` (WI-1157) —
/// the CLI's `--resources` table's facts, every entry the cluster listed: the bundle's
/// AppRafter workloads beside any raw tracked kind (`Service`, `ConfigMap`, …). Each
/// field is the cluster's own answer; absent is absent, never a stand-in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct TrackedResourceRow {
    /// The resource's kind, verbatim; `None` where the entry carries none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts", ts(optional))]
    pub kind: Option<String>,
    /// The resource's name, verbatim. An entry with no name at all is not projected —
    /// a nameless row names nothing a reader can act on (the CLI's same drop).
    pub name: String,
    /// The resource's namespace, verbatim; `None` is a cluster-scoped object (or an
    /// entry Argo CD wrote without one) — never the registration's destination guessed in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts", ts(optional))]
    pub namespace: Option<String>,
    /// The resource's sync status, verbatim; `None` where Argo CD wrote none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts", ts(optional))]
    pub status: Option<String>,
    /// The resource's own health verdict, verbatim; `None` is a resource Argo CD has
    /// not health-checked — the list fold's same Unknown, carried as absence.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts", ts(optional))]
    pub health: Option<String>,
}

// -------------------------------------------------------------------------------------------
// The registration's own Argo CD diagnostics, beside the workload fold (WI-1157)
//
// The same exact GET that projects the row and the two revisions (WI-1120) also answers
// the registration's own diagnostics: its `status.health.status`, `status.conditions[]`,
// the last three `status.history[]` deployments and the tracked `status.resources[]`
// rows. Every helper below is pure over the object already in hand — no added cluster
// request — and the condition fold is the CLI's rule moved beside the read, so the CLI
// and Desktop say exactly what the cluster said, never two paraphrases of it.
//
// The marker `argocd-cue-cmp/entrypoint.sh` opens every one of its own stderr lines
// with. Ours, not Argo CD's — which is the whole reason [`strip_transport_prefix`] is
// safe.
pub const CUE_CMP_SENTINEL: &str = "::cue-cmp::";

/// Drop whatever precedes the first [`CUE_CMP_SENTINEL`] in a condition message; return
/// the message untouched when there is none. Pure.
///
/// Argo CD delivers a CMP failure as a Go error chain with our sidecar's stderr appended
/// to the end of it, so the rendered first line would otherwise open with ~180
/// characters of transport framing before the one sentence `bundle_refuse` wrote to BE
/// the whole finding. This deliberately does not parse Argo CD's wrapper: it searches for
/// a marker WE emit, so Argo CD may reshape, translate or extend its error chain freely
/// and this keeps working. A condition Argo CD raises on its own (`SyncError`,
/// `OrphanedResourceWarning`, `InvalidSpecError`, …) carries no sentinel and falls
/// through byte-for-byte, which is the behaviour that must not regress. The cut is the
/// FIRST occurrence in the whole message, because the sidecar can write several sentinel
/// lines before the fatal one and every one of them is content worth keeping. The
/// sentinel stays in the output: it names which layer refused, and it is greppable in a
/// pasted scrollback.
pub fn strip_transport_prefix(message: &str) -> &str {
    match message.find(CUE_CMP_SENTINEL) {
        Some(at) => &message[at..],
        None => message,
    }
}

/// The line-level half of the condition fold ([`argo_conditions`]): trailing whitespace
/// stripped, leading and trailing blank lines dropped, runs of interior blanks collapsed
/// to one. Returns the message's own lines, un-indented — the caller owns the indent.
/// Pure.
pub fn fold_condition_message(message: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for line in message.lines().map(str::trim_end) {
        let blank = line.is_empty();
        // Leading blanks never open the block; a run never widens it.
        if blank && out.last().is_none_or(String::is_empty) {
            continue;
        }
        out.push(line.to_string());
    }
    while out.last().is_some_and(String::is_empty) {
        out.pop();
    }
    out
}

/// The IPC answer's generous bounds on one condition's text (WI-1157). A CMP refusal can
/// embed arbitrarily much of a repository's stderr on the cluster's side; the typed
/// answer a screen renders must not carry it unbounded — and the bounds are set far
/// above anything a real `bundle_refuse` writes (its failing-workload table plus remedy
/// sits in the tens of lines), so the useful messages survive whole and the
/// pathological is capped. A bound that CUTS is visible
/// ([`RegistrationCondition::truncated`]), never silent. The INPUT bound is applied
/// FIRST, before any copy: the redactor and the fold then only ever copy a bounded
/// string, never the diagnostic's full unbounded size.
struct ConditionBounds {
    /// Conditions projected per registration, of the set Argo CD reported.
    max_conditions: usize,
    /// Bytes of the raw message kept before redaction (char-boundary safe) — the
    /// input's own bound, so nothing downstream copies more than this.
    max_input_bytes: usize,
    /// Folded lines kept per condition.
    max_lines: usize,
    /// Characters kept per line.
    max_line_chars: usize,
    /// Characters kept per condition message in all.
    max_total_chars: usize,
}

const CONDITION_BOUNDS: ConditionBounds = ConditionBounds {
    max_conditions: 10,
    max_input_bytes: 8 * 1024,
    max_lines: 48,
    max_line_chars: 400,
    max_total_chars: 6_000,
};

/// The raw message's bounded prefix, cut on a char boundary, with whether the bound
/// cut. Nothing downstream ever copies more than the bounded string.
fn bounded_message(raw: &str) -> (&str, bool) {
    let max = CONDITION_BOUNDS.max_input_bytes;
    if raw.len() <= max {
        return (raw, false);
    }
    let mut at = max;
    while !raw.is_char_boundary(at) {
        at -= 1;
    }
    (&raw[..at], true)
}

/// The selected registration's Argo CD conditions (`status.conditions[]`), every message
/// folded by the CLI's rule: the transport framing ahead of our cue-cmp sentinel dropped,
/// the message never re-wrapped (a column-aligned failing-workload table would not
/// survive it), interior blank lines kept. `None` is the object writing no
/// `status.conditions` at all — honest absence, never an empty set standing in for it;
/// a present empty array is `Some` with no items, Argo CD reporting the set and finding
/// none.
///
/// Before anything crosses to a screen, the WHOLE diagnostic is made SAFE for the IPC
/// answer by the ONE shared redactor (`crate::redact::redact_diagnostic`, the notifier's
/// fail-closed policy plus the signed-query cut): redaction runs on the ENTIRE message
/// as one scan BEFORE folding or truncating, so a multiline credential field keeps its
/// state across lines — a bare sensitive value consumes the rest, fail-closed, exactly
/// the notifier's documented rule — and a benign multiline remedy with no credential
/// shape anywhere in it rides through byte-intact, lines and all. A per-line pass would
/// reset that state and leak a secret's continuation lines; it is deliberately not
/// used. The INPUT bound is applied first ([`bounded_message`]), so the redactor and
/// the fold only ever copy a bounded string. Then the generous [`CONDITION_BOUNDS`]
/// hold on the folded lines, and a bound that CUTS says so
/// ([`RegistrationCondition::truncated`], and [`RegistrationConditions::dropped`] for
/// whole conditions over the set bound), never silently. The CLI keeps its own
/// unbounded terminal rendering — these bounds are the IPC answer's, not the
/// terminal's. Pure.
pub fn argo_conditions(app: &Value) -> Option<RegistrationConditions> {
    let arr = app
        .pointer("/status/conditions")
        .and_then(Value::as_array)?;
    let mut items = Vec::new();
    for cond in arr.iter().take(CONDITION_BOUNDS.max_conditions) {
        let type_ = cond
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or("Unknown")
            .to_string();
        // The input's own bound FIRST (a char-boundary prefix, no deep copy), then the
        // CLI's transport cut, then the ONE whole-input redaction, then the fold.
        let (raw, pre_cut) =
            bounded_message(cond.get("message").and_then(Value::as_str).unwrap_or(""));
        let safe = crate::redact::redact_diagnostic(strip_transport_prefix(raw));
        let folded = fold_condition_message(&safe);
        let folded_len = folded.len();
        let mut lines = Vec::new();
        let mut truncated = pre_cut;
        let mut total = 0usize;
        for line in folded.into_iter().take(CONDITION_BOUNDS.max_lines) {
            let line = match line.char_indices().nth(CONDITION_BOUNDS.max_line_chars) {
                Some((at, _)) => {
                    truncated = true;
                    line[..at].to_string()
                }
                None => line,
            };
            total += line.chars().count();
            if total > CONDITION_BOUNDS.max_total_chars {
                truncated = true;
                break;
            }
            lines.push(line);
        }
        // Fewer lines than the fold produced means a lines bound cut; a bounds break
        // above already said so.
        truncated = truncated || folded_len > lines.len();
        items.push(RegistrationCondition {
            type_,
            lines,
            truncated,
        });
    }
    let dropped = arr.len().saturating_sub(items.len());
    Some(RegistrationConditions {
        items,
        dropped: u32::try_from(dropped).unwrap_or(u32::MAX),
    })
}

/// The last three deployments out of `status.history`, newest first (WI-1157). Argo CD
/// appends, so the newest entry is LAST: the CLI's same reversal and cap, as typed facts
/// instead of lines. `None` is the object writing no history at all — honest absence,
/// never an empty set standing in for it; a present empty array is `Some(empty)`, Argo
/// CD reporting the list and finding no deployments. Pure.
pub fn registration_history(app: &Value) -> Option<Vec<RegistrationHistoryEntry>> {
    let revs = app.pointer("/status/history").and_then(Value::as_array)?;
    Some(
        revs.iter()
            .rev()
            .take(3)
            .map(|rev| RegistrationHistoryEntry {
                id: rev.get("id").and_then(Value::as_u64),
                revision: rev
                    .get("revision")
                    .and_then(Value::as_str)
                    .and_then(honest_ref),
                deployed_at: rev
                    .get("deployedAt")
                    .and_then(Value::as_str)
                    .map(String::from),
            })
            .collect(),
    )
}

/// Every tracked `status.resources[]` row (WI-1157) — the CLI's `--resources` table's
/// extraction, as typed facts: every entry the cluster listed, the bundle's AppRafter
/// workloads beside any raw tracked kind, each field the cluster's own answer and absent
/// where the cluster wrote none. An entry with no name names nothing a reader can act on
/// and is skipped (the CLI's same drop). `None` is `status.resources` absent — a
/// registration Argo CD has not synced yet; a present empty array is `Some(empty)`,
/// measured. Pure.
pub fn tracked_resource_rows(app: &Value) -> Option<Vec<TrackedResourceRow>> {
    let arr = app.pointer("/status/resources").and_then(Value::as_array)?;
    Some(
        arr.iter()
            .filter_map(|r| {
                let name = r.get("name").and_then(Value::as_str)?.to_string();
                Some(TrackedResourceRow {
                    kind: r.get("kind").and_then(Value::as_str).map(String::from),
                    name,
                    namespace: r.get("namespace").and_then(Value::as_str).map(String::from),
                    status: r.get("status").and_then(Value::as_str).map(String::from),
                    health: r
                        .pointer("/health/status")
                        .and_then(Value::as_str)
                        .map(String::from),
                })
            })
            .collect(),
    )
}

/// The exact named managed registration in the requested visibility, or `None` — the
/// primary half of [`registration_with`] (WI-1056), shared with the logs read (WI-1064
/// round 2): the caller's name is canonicalised (trimmed) and validated BEFORE the cluster
/// is asked (a blank name is no registration, and neither is a name that cannot be a
/// Kubernetes object name — [`is_dns_subdomain`]), the exact object in Argo CD's namespace
/// is GET'd, and it becomes the answer only when the object the get answered IS the
/// requested VISIBLE registration — its own `metadata.name`, the apprafter-managed label
/// the visible rows are scoped by, and an AppProject inside the requested visibility (the
/// SAME allow-list [`filter`] applies to the list). A legacy registration may lack the
/// logical application label; managed and project it may not lack. On ANY no-match there
/// is `None`: no facts, no follow-up, no unfiltered fallback that could dig out a lookalike.
///
/// The STRICT form every write path and stream is verified by (WI-1158): the managed
/// label is always demanded here, whatever a read scope says. The scope-aware check is
/// [`named_visible_registration`]; this wrapper pins the label demand to it, so the
/// reads that must never widen keep one implementation.
pub(crate) fn named_managed_registration(
    kube: &dyn Kube,
    name: &str,
    project: &str,
    all_projects: bool,
    cancel: &CancellationToken,
) -> CoreResult<Option<Value>> {
    named_visible_registration(kube, name, project, all_projects, false, cancel)
}

/// [`named_managed_registration`]'s scope-aware body (WI-1158): the same exact-name
/// GET and the same project allow-list, but the LABEL demand follows the requested
/// read scope — with `all_managed` set (the CLI's `--all-managed`, the list scope
/// that surfaces raw apps), a registration without the apprafter-managed label is as
/// visible as one with it, and READS as its own read-only details: an unlabelled row
/// the list answered is never a `Missing`, and never silently upgraded to managed.
/// With `all_managed` clear the demand is unchanged — the default read stays strict.
/// The AppProject allow-list and the object-name checks are identical in both modes;
/// nothing here touches a write (every write keeps [`named_managed_registration`]).
pub(crate) fn named_visible_registration(
    kube: &dyn Kube,
    name: &str,
    project: &str,
    all_projects: bool,
    all_managed: bool,
    cancel: &CancellationToken,
) -> CoreResult<Option<Value>> {
    let name = name.trim();
    if name.is_empty() || !is_dns_subdomain(name) {
        return Ok(None);
    }
    let app = kube.get(
        &KubeGet {
            resource: "application.argoproj.io",
            name: Some(name),
            scope: KubeScope::Namespace(ARGOCD_NAMESPACE),
        },
        cancel,
    )?;
    let Some(app) = app else {
        return Ok(None);
    };
    let managed = string_at(&app, "/metadata/labels/apprafter.io~1managed-by").as_deref()
        == Some(MANAGED_LABEL_VALUE);
    if string_at(&app, "/metadata/name").as_deref() != Some(name)
        || (!all_managed && !managed)
        || filter(std::slice::from_ref(&app), project, all_projects).is_empty()
    {
        return Ok(None);
    }
    Ok(Some(app))
}

/// The selected registration's read (WI-1056): the EXACT named registration object in
/// Argo CD's namespace — the selected list row's `/metadata/name`, addressed as returned,
/// never a suffix split off a hyphenated name, and never re-asked as an unfiltered list
/// when the exact object is not there.
///
/// The strict read the default scope runs (WI-1158): the caller's name is canonicalised
/// (trimmed) and validated BEFORE the cluster is asked ([`is_dns_subdomain`]), and the
/// answer becomes [`NamedRegistration::Found`] only when the object the get answered IS
/// the requested VISIBLE registration — its own `metadata.name`, the apprafter-managed
/// label, and an AppProject inside the requested visibility (the SAME allow-list
/// [`filter`] applies to the list). Delegates to [`registration_with_scope`] with the
/// managed-label demand pinned on; see there for the rest.
pub fn registration_with(
    kube: &dyn Kube,
    name: &str,
    project: &str,
    all_projects: bool,
    cancel: &CancellationToken,
) -> CoreResult<NamedRegistration> {
    registration_with_scope(
        kube,
        name,
        &AppListScope::new(project, all_projects, false),
        cancel,
    )
}

/// The scope's selected-registration read (WI-1158): the drill-in a list row opens,
/// under the SAME visibility the list was read with — the exact object check and the
/// sibling list both follow the scope's project filter and label scope, so a page can
/// never answer for another scope's rows.
///
/// The caller's name is canonicalised and validated BEFORE the cluster is asked
/// ([`is_dns_subdomain`]); the exact object in Argo CD's namespace is GET'd, and it
/// becomes [`NamedRegistration::Found`] only when the object the get answered IS the
/// requested VISIBLE registration — its own `metadata.name`, an AppProject inside the
/// scope's allow-list ([`filter`]), and the label the scope demands:
/// [`named_visible_registration`] requires the apprafter-managed label UNLESS the
/// scope dropped it (`all_managed`) — a raw app the wider list answered READS as its
/// own read-only details, never a `Missing` merely for lacking the label, and never
/// silently upgraded to managed. On ANY no-match the read reveals no facts and issues
/// no follow-up: [`NamedRegistration::Missing`], no sibling list, no unfiltered
/// fallback that could dig out a lookalike.
///
/// When the primary IS valid and carries a logical application label, ONE scoped
/// sibling read follows — the scope's OWN registration list ([`registrations`], managed
/// or all-managed as the list the rows came from) + [`filter`], matched by the label,
/// the selected registration excluded by name: exact name/project/label filtering for
/// siblings, exactly the list's rule. A refused or unanswerable sibling list does NOT
/// discard the primary: [`SiblingFacts::Unavailable`] carries the classified kind. A
/// CANCELLED sibling list is still the read's error. No mutation, no third kind: two
/// reads at most. The answer also carries [`RegistrationStatus::operations_eligible`] —
/// whether THIS registration answers to the default visibility every existing write
/// verifies — computed from the read object, never from the scope. This read does NOT
/// descend into a workload; the composed drill-in is [`registration_status_with_scope`].
pub fn registration_with_scope(
    kube: &dyn Kube,
    name: &str,
    scope: &AppListScope,
    cancel: &CancellationToken,
) -> CoreResult<NamedRegistration> {
    let Some(app) = named_visible_registration(
        kube,
        name,
        &scope.project,
        scope.all_projects,
        scope.all_managed,
        cancel,
    )?
    else {
        return Ok(NamedRegistration::Missing);
    };
    let application = string_at(&app, "/metadata/labels/apprafter.io~1application");
    // The row's eligibility to use the existing operations (WI-1158), straight off the
    // read object: the apprafter-managed label AND the default AppProject — the exact
    // visibility every write path verifies. A wider read scope never widens this, and
    // a narrower-looking row (a raw app) is read-only, not refused.
    let operations_eligible = string_at(&app, "/metadata/labels/apprafter.io~1managed-by")
        .as_deref()
        == Some(MANAGED_LABEL_VALUE)
        && !filter(std::slice::from_ref(&app), DEFAULT_PROJECT, false).is_empty();
    let siblings = match &application {
        // The OTHER registrations of the same logical application, from the SAME list
        // scope the rows the reader picked from were rendered from — the scope's own
        // managed-or-all list and project filter, never a different visibility's. The
        // selected registration is already `row`; its exact name is its identity here,
        // as it is everywhere in this read.
        Some(label) => match kube.list(registrations(scope.all_managed), cancel) {
            Ok(items) => SiblingFacts::Listed {
                rows: filter(&items, &scope.project, scope.all_projects)
                    .into_iter()
                    .filter(|sibling| {
                        string_at(sibling, "/metadata/labels/apprafter.io~1application").as_deref()
                            == Some(label.as_str())
                    })
                    .filter(|sibling| string_at(sibling, "/metadata/name").as_deref() != Some(name))
                    .map(row)
                    .collect(),
            },
            // A cancelled list is the read's error, never an "unavailable" fact; any other
            // refusal keeps the primary and classifies the siblings instead.
            Err(e @ CoreError::Cancelled) => return Err(e),
            Err(e) => SiblingFacts::Unavailable {
                reason: kube_error_kind(&e).unwrap_or(KubeErrorKind::Other),
            },
        },
        // No label → no addressable siblings, and NO second read: a legacy registration is
        // exact-only.
        None => SiblingFacts::Unlabelled,
    };
    Ok(NamedRegistration::Found {
        status: Box::new(RegistrationStatus {
            row: row(&app),
            application,
            workloads: workload_refs(&app),
            operations_eligible,
            siblings,
            // The same GET's two revisions, projected as the two distinct facts they are
            // (WI-1120): what the registration requests, and what Argo CD last synced —
            // one read, never one standing in for the other. [`honest_ref`] keeps a
            // URL-shaped "revision" from being echoed.
            target_revision: string_at(&app, "/spec/source/targetRevision")
                .and_then(|rev| honest_ref(&rev)),
            sync_revision: string_at(&app, "/status/sync/revision")
                .and_then(|rev| honest_ref(&rev)),
            // The same GET's own diagnostics (WI-1157), projected beside the fold — the
            // registration's project and source directory, its own Argo CD health
            // (distinct from the row's workload verdict above), its conditions with the
            // messages' line structure kept, its last three deployments newest-first and
            // its tracked resource rows. No added read: all of it was in the object the
            // exact get already answered, and absent stays absent.
            project: string_at(&app, "/spec/project"),
            source_path: string_at(&app, "/spec/source/path"),
            argo_health: string_at(&app, "/status/health/status"),
            conditions: argo_conditions(&app),
            history: registration_history(&app),
            resources: tracked_resource_rows(&app),
            selected: SelectedWorkload::NotRequested,
        }),
    })
}

/// The label selector the operator stamps on a workload's pods and services — the CLI's
/// `operator_workload_selector` rule, moved beside the read that needs it so both clients
/// select pods by one rule.
pub fn workload_pod_selector(workload: &str) -> String {
    format!("app.kubernetes.io/name={workload}")
}

/// Which workload a drill-in descends into — the shared plan's Detail arm, VALIDATED. The
/// inner name and its namespace are held to the object-name rules ([`is_dns_subdomain`],
/// [`is_dns_label`]) before any argv is built from them, and every other arm is a typed
/// no-read that issues NO child read at all.
enum ChildRead {
    Detail { name: String, namespace: String },
    NotAsked(NoPodRead),
}

fn selected_child(workloads: &[WorkloadRef], picked: Option<&str>) -> ChildRead {
    // The plan is the shared projection's, over the refs it knows: same addressing, same
    // namespace fallback, one decision for both clients.
    let refs: Vec<CrRef> = workloads
        .iter()
        .map(|w| CrRef {
            namespace: w.namespace.clone(),
            name: w.name.clone(),
        })
        .collect();
    let selected = match status_render_plan(&refs, picked) {
        StatusPlan::Detail(r) => r,
        StatusPlan::NoWorkloads => return ChildRead::NotAsked(NoPodRead::NotSynced),
        StatusPlan::Summary(refs) => {
            return ChildRead::NotAsked(NoPodRead::ChooseWorkload {
                available: refs.into_iter().map(|r| r.name).collect(),
            })
        }
        StatusPlan::UnknownWorkload { asked, available } => {
            return ChildRead::NotAsked(NoPodRead::UnknownWorkload { asked, available })
        }
    };
    let Some(namespace) = selected.namespace else {
        return ChildRead::NotAsked(NoPodRead::NamespaceUnknown {
            name: selected.name,
        });
    };
    // Validated BEFORE use: the identity the primary's resources answered may be anything
    // the operator wrote — only an address that could name a Kubernetes object is read.
    if !is_dns_subdomain(&selected.name) || !is_dns_label(&namespace) {
        return ChildRead::NotAsked(NoPodRead::InvalidIdentity {
            name: selected.name,
            namespace: Some(namespace),
        });
    }
    ChildRead::Detail {
        name: selected.name,
        namespace,
    }
}

/// The selected workload's pods, in its OWN resolved namespace — the one read of
/// [`workload_pods_with`] and the second read of [`registration_status_with`].
fn pods_facts_with(
    kube: &dyn Kube,
    workload: &str,
    namespace: &str,
    cancel: &CancellationToken,
) -> CoreResult<PodFacts> {
    // One namespaced selector list, scoped to the workload's OWN resolved namespace.
    let selector = workload_pod_selector(workload);
    match kube.list(
        &KubeList {
            resource: "pods",
            selector: &selector,
            scope: KubeScope::Namespace(namespace),
        },
        cancel,
    ) {
        Ok(items) => Ok(PodFacts::Listed {
            pods: pod_facts(&items),
        }),
        // A cancelled read is the read's error, never a `Failed` fact.
        Err(e @ CoreError::Cancelled) => Err(e),
        Err(e) => Ok(PodFacts::Failed {
            reason: kube_error_kind(&e).unwrap_or(KubeErrorKind::Other),
        }),
    }
}

/// The pin annotation's three answers off one already-read CR ([`ImagePin`], WI-1120).
/// Measured absence is exactly: no annotations map at all, or a map with no pin key —
/// the CR was read whole, so the absence is a fact. Everything else keeps the pin state
/// unavailable, never "not pinned": a map PRESENT in another shape (null, string,
/// array), a pin value that is not a string, and a string that is blank or carries a
/// URL/credential shape no image reference has.
fn image_pin_facts(cr: &Value) -> ImagePin {
    let annotations = match cr.pointer("/metadata/annotations") {
        None => return ImagePin::NotPinned,
        Some(Value::Object(map)) => map,
        Some(_) => return ImagePin::Malformed,
    };
    match annotations.get("apprafter.io/image-pin") {
        None => ImagePin::NotPinned,
        Some(Value::String(reference)) => match honest_ref(reference) {
            Some(reference) => ImagePin::Pinned { reference },
            None => ImagePin::Malformed,
        },
        Some(_) => ImagePin::Malformed,
    }
}

/// The already-read CR's observed image facts ([`ImageStatus`], WI-1120): the tracked tag
/// and the resolved reference, verbatim, when the operator reports them at all — an
/// absent `status.image` reports no image facts, never an invented one.
fn image_status_facts(cr: &Value) -> Option<ImageStatus> {
    cr.pointer("/status/image").map(|_| ImageStatus {
        tag: string_at(cr, "/status/image/tag").and_then(|tag| honest_ref(&tag)),
        resolved: string_at(cr, "/status/image/resolved").and_then(|r| honest_ref(&r)),
    })
}

/// The honest string a new status fact may carry (WI-1120): the value verbatim, but only
/// when its shape is a plain reference — an OCI image reference (registry host, optional
/// port, `repo@sha256:…`) or a Git revision. A value carrying a URL scheme, userinfo, a
/// query, a fragment or whitespace is not echoed: the read omits it — unavailable —
/// rather than forwarding something credential-shaped. Pure.
fn honest_ref(value: &str) -> Option<String> {
    if value.is_empty()
        || value.chars().any(char::is_whitespace)
        || value.contains("://")
        || value.contains('?')
        || value.contains('#')
    {
        return None;
    }
    // The login boundary. With a registry authority — anything BEFORE the first `/` —
    // an `@` there is a login marker whatever it carries (`user:pass@ghcr.io/x`, and a
    // scheme-less bare token `userinfo@host.example/image` too): refused. A registry
    // port (`localhost:5000/x`) keeps its colon. WITHOUT a `/` there is no authority at
    // all, so the `@` is a digest separator — the short repository digests
    // `nginx@sha256:…` and `name:tag@sha256:…` carry verbatim — refused only as a
    // password slot, a colon BEFORE an `@` whose tail carries no `sha256:` digest.
    match value.split_once('/') {
        Some((authority, _)) if authority.contains('@') => return None,
        None => {
            if let Some((before, tail)) = value.rsplit_once('@') {
                if before.contains(':') && !tail.contains("sha256:") {
                    return None;
                }
            }
        }
        _ => {}
    }
    Some(value.to_string())
}

/// The selected workload's own AppRafter `Application` CR, by EXACT inner name in its
/// resolved namespace — the first child read of [`registration_status_with`].
fn cr_facts_with(
    kube: &dyn Kube,
    workload: &str,
    namespace: &str,
    cancel: &CancellationToken,
) -> CoreResult<CrFacts> {
    match kube.get(
        &KubeGet {
            resource: "application.apprafter.io",
            name: Some(workload),
            scope: KubeScope::Namespace(namespace),
        },
        cancel,
    ) {
        // The operator's `status.phase`, verbatim — None when the CR carries none. The
        // pin annotation and the observed image facts are projected from the SAME
        // object (WI-1120); no other field rides along, and nothing is inferred from
        // Argo's verdict.
        Ok(Some(cr)) => Ok(CrFacts::Found {
            phase: string_at(&cr, "/status/phase"),
            pin: Some(image_pin_facts(&cr)),
            image: image_status_facts(&cr),
        }),
        Ok(None) => Ok(CrFacts::Missing),
        Err(e @ CoreError::Cancelled) => Err(e),
        Err(e) => Ok(CrFacts::Failed {
            reason: kube_error_kind(&e).unwrap_or(KubeErrorKind::Other),
        }),
    }
}

/// The drill-in pod read for the selected workload (WI-1056). WHICH workload the pods are
/// read for is [`status_render_plan`]'s decision — the picked name when one was picked,
/// else the unique workload of a single-workload bundle — so the Desktop cannot drift
/// from the CLI's addressing. A bundle without a pick is a CHOOSER, not a read.
///
/// A drill-in that cannot read is typed and `Ok` ([`NoPodRead`]), so the caller keeps
/// every registration fact it already had; what the pod read itself answered is
/// [`PodFacts`], where zero pods, a refusal and an absent namespace stay three different
/// facts. Only a CANCELLED read is this function's `Err` — cancellation propagates
/// between and through reads, never into a made-up fact.
pub fn workload_pods_with(
    kube: &dyn Kube,
    workloads: &[WorkloadRef],
    picked: Option<&str>,
    cancel: &CancellationToken,
) -> CoreResult<WorkloadPods> {
    match selected_child(workloads, picked) {
        ChildRead::NotAsked(why) => Ok(WorkloadPods::NotAsked { why }),
        ChildRead::Detail { name, namespace } => Ok(WorkloadPods::Answered {
            facts: pods_facts_with(kube, &name, &namespace, cancel)?,
        }),
    }
}

/// The composed status read (WI-1056's final slice) — ONE callable read that assembles
/// the primary, its per-environment siblings and the selected workload's own facts over
/// the same Kube seam and the same cancellation token. The caller supplies only the
/// exact registration name (the selected list row's `metadata.name`) and an optional
/// workload pick; the namespaces and refs are always the cluster's own answers, never the
/// UI's.
///
/// The strict, default-scope form (WI-1158): the managed-label demand stays on and the
/// sibling list stays the managed one — delegating to [`registration_status_with_scope`]
/// with the label demand pinned off. Which workload the child reads descend into is
/// [`selected_child`]'s decision: the picked name, else the bundle's unique workload —
/// and a CHOOSER or an unknown/unusable identity triggers NO child read at all. When a
/// workload IS selected, two INDEPENDENT reads run: the exact inner
/// `application.apprafter.io` CR ([`CrFacts`]) and its pods ([`PodFacts`]) — a failure
/// of either keeps the other's facts (partial facts), and only a CANCELLATION aborts
/// the whole read, never a partial success.
pub fn registration_status_with(
    kube: &dyn Kube,
    name: &str,
    workload: Option<&str>,
    project: &str,
    all_projects: bool,
    cancel: &CancellationToken,
) -> CoreResult<NamedRegistration> {
    registration_status_with_scope(
        kube,
        name,
        workload,
        &AppListScope::new(project, all_projects, false),
        cancel,
    )
}

/// [`registration_status_with`]'s scope-aware body (WI-1158): the whole composed
/// drill-in — primary, siblings, child reads — under the read scope the list answered
/// with ([`registration_with_scope`]: the exact object check and the sibling list both
/// follow the scope's project filter and label scope), with the child-read descent
/// unchanged. An unmanaged row the `all_managed` list answered drills into its own
/// read-only details here; the answer's [`RegistrationStatus::operations_eligible`]
/// says whether the existing operations apply, and nothing about the child reads (a
/// CR read and a pod list, both reads) depends on it.
pub fn registration_status_with_scope(
    kube: &dyn Kube,
    name: &str,
    workload: Option<&str>,
    scope: &AppListScope,
    cancel: &CancellationToken,
) -> CoreResult<NamedRegistration> {
    let NamedRegistration::Found { mut status } =
        registration_with_scope(kube, name, scope, cancel)?
    else {
        return Ok(NamedRegistration::Missing);
    };
    match selected_child(&status.workloads, workload) {
        ChildRead::NotAsked(why) => status.selected = SelectedWorkload::NotAsked { why },
        ChildRead::Detail {
            name: inner,
            namespace,
        } => {
            let cr = cr_facts_with(kube, &inner, &namespace, cancel)?;
            let pods = pods_facts_with(kube, &inner, &namespace, cancel)?;
            status.selected = SelectedWorkload::Read {
                detail: WorkloadDetail {
                    workload: WorkloadRef {
                        namespace: Some(namespace),
                        name: inner,
                    },
                    cr,
                    pods,
                },
            };
        }
    }
    Ok(NamedRegistration::Found { status })
}

// -------------------------------------------------------------------------------------------
// The logs read's addressing and argv (WI-1061, round 1 — the pure decisions only)
//
// `app logs` streams `kubectl logs` over one registration's workloads. The functions below
// are the CLI's log projection (`platform-cli`'s `commands::app::resolve_logs_workload`,
// `build_kubectl_logs_target` and `build_kubectl_logs_args`), moved beside the other app
// projections so the CLI and Desktop resolve the exact intended read from one rule and one
// argv — never a second one. They stay PURE: no spawn, no Kube seam, no environment — a
// caller resolves here and runs the argv itself. The mux banner and every error WORD stay
// the client's (the roll-up's rule B5); this layer hands back the typed facts those words
// must be true of, byte-for-byte compatible with what `app logs` streams today.

/// What `kubectl logs` targets — a direct pod name or a label selector. The two forms
/// emit incompatible flags (positional pod name vs `-l` selector), so the branch is
/// modelled up-front, exactly as the CLI's `KubectlLogsTarget` does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KubectlLogsTarget {
    /// `kubectl logs <pod>` — `--pod`, which overrides any selector at any bundle size.
    Pod(String),
    /// A label selector plus how many WORKLOADS it spans (ADR 0062).
    ///
    /// The count is carried rather than re-derived from the selector string, because it
    /// decides `--max-log-requests` and parsing it back out of `in (…)` would be a second
    /// source of truth for a fact the caller already had.
    Selector { selector: String, workloads: usize },
}

/// Pure — resolve the `kubectl logs` target. Without `--pod`: a label selector over the
/// already-resolved INNER workload names (never the Argo CD parent). One name keeps the
/// pre-2.27b equality selector byte-for-byte — today's entire fleet — and several use a
/// set-based requirement, which `kubectl logs` parses with the same `labels.Parse` every
/// other `-l` goes through.
pub fn build_kubectl_logs_target(workloads: &[String], pod: Option<&str>) -> KubectlLogsTarget {
    if let Some(name) = pod {
        return KubectlLogsTarget::Pod(name.to_string());
    }
    let selector = match workloads {
        [one] => workload_pod_selector(one),
        many => format!("app.kubernetes.io/name in ({})", many.join(",")),
    };
    KubectlLogsTarget::Selector {
        selector,
        workloads: workloads.len(),
    }
}

/// Pure — the exact `kubectl logs` argv, in the CLI's order: the verb, the target, the
/// namespace, then the stream shape (`-f`, `--tail=`, `-c`) and — in selector mode ONLY —
/// `--prefix=true` (a multi-pod stream has no single-container guarantee, so lines are
/// named) and `--max-log-requests` capped per WORKLOAD rather than per command (10 is
/// kubectl's documented ceiling; a three-workload bundle with four replicas each is twelve
/// streams, and a shared ceiling of 10 would fail `-f` with a flag the CLI does not
/// expose). One workload still gets exactly 10.
pub fn build_kubectl_logs_args(
    target: &KubectlLogsTarget,
    namespace: &str,
    follow: bool,
    tail: i64,
    container: Option<&str>,
) -> Vec<String> {
    let mut args = vec!["logs".to_string()];
    match target {
        KubectlLogsTarget::Pod(name) => args.push(name.clone()),
        KubectlLogsTarget::Selector { selector, .. } => {
            args.push("-l".into());
            args.push(selector.clone());
        }
    }
    args.push("-n".into());
    args.push(namespace.to_string());
    if follow {
        args.push("-f".into());
    }
    if tail >= 0 {
        args.push(format!("--tail={tail}"));
    }
    if let Some(c) = container {
        args.push("-c".into());
        args.push(c.to_string());
    }
    if let KubectlLogsTarget::Selector { workloads, .. } = target {
        args.push("--prefix=true".into());
        args.push(format!("--max-log-requests={}", 10 * (*workloads).max(1)));
    }
    args
}

/// The logs addressing decision over one registration — the CLI's
/// `resolve_logs_workload`, typed instead of worded. A caller words each refusal itself
/// (the CLI's `unknown_workload_message` and friends are its words; this is the fact
/// they must be true of).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LogsResolution {
    /// Stream these 1..N INNER workload names in this namespace. The names are the
    /// AppRafter app names from `status.resources[]` — `Application.cue`'s
    /// `metadata.name`, which need not equal the Argo CD parent typed at `app add` —
    /// and the namespace is the registration's `spec.destination.namespace`.
    Stream {
        namespace: String,
        workloads: Vec<String>,
    },
    /// The registration carries no `spec.destination.namespace` — there is no namespace
    /// to point `kubectl logs` at. A refusal for every client.
    NoDestinationNamespace,
    /// `--workload` named something this registration does not deploy. The likeliest
    /// cause is a typo; `available` is what corrects it, in Argo CD's own order.
    UnknownWorkload {
        asked: String,
        available: Vec<String>,
    },
    /// A chosen workload names no namespace. A refusal: a stream missing one workload
    /// reads exactly like a workload that logged nothing.
    Unplaceable(String),
}

/// Pure — resolve `(namespace, workload names)` for the logs read from the Argo CD
/// Application, exactly as the CLI's `resolve_logs_workload` does. No IO, no clock.
///
/// INVARIANT: the pod selectors are the INNER AppRafter app names from
/// `status.resources[]`. Only when Argo tracks no AppRafter CR (a raw-YAML app) does the
/// resolution fall back to the RESOLVED Argo name — `<name>-<env>` for an env deploy,
/// never the bare logical name.
///
/// The namespace comes from the registration's `spec.destination.namespace` rather than
/// from the chosen workloads — a bundle is one namespace (ADR 0062 §Decision), and this
/// is the read that has always refused when there is none rather than defaulting. The
/// refusal order is the CLI's: the missing namespace is decided BEFORE any workload
/// resolution. Note the check is string-typed only — an EMPTY destination namespace
/// passes it (the argv then carries `-n ""`) while [`crate::rollup::apprafter_app_refs`]
/// filters the empty string back out of the refs; that one state is the only way
/// [`LogsResolution::Unplaceable`] is reachable here.
///
/// `--workload` is validated even at N=1 (a bundle's sole workload), and every workload
/// of a multiplexed bundle must be placed — the first unnamed one is the refusal.
pub fn resolve_logs_workload(
    app: &Value,
    argo_name: &str,
    workload: Option<&str>,
) -> LogsResolution {
    let Some(workload_ns) = app
        .pointer("/spec/destination/namespace")
        .and_then(Value::as_str)
    else {
        return LogsResolution::NoDestinationNamespace;
    };
    let refs = apprafter_app_refs(app);

    // One workload's name, PLACED. The ref's own namespace is checked even though the
    // argv's `-n` comes from the destination: `kubectl -n ""` does not error — it falls
    // through to the kubeconfig's default namespace — so a defaulted placement would
    // stream, successfully and silently, whatever shares the name there.
    let placed = |r: &CrRef| -> Result<String, String> {
        if r.namespace.is_some() {
            Ok(r.name.clone())
        } else {
            Err(r.name.clone())
        }
    };

    // The read-every demand's arms, in the CLI's `workload_for` rule order: nothing
    // synced first, then the explicit selector (validated at any bundle size), then the
    // unique workload, then the whole bundle.
    let inner = if refs.is_empty() {
        // The raw-YAML fallback, unchanged: Argo CD tracks no AppRafter CR at all, so
        // the Argo object's own name is the best selector value available.
        vec![argo_name.to_string()]
    } else if let Some(asked) = workload {
        match refs.iter().find(|r| r.name == asked) {
            Some(r) => match placed(r) {
                Ok(name) => vec![name],
                Err(w) => return LogsResolution::Unplaceable(w),
            },
            None => {
                return LogsResolution::UnknownWorkload {
                    asked: asked.to_string(),
                    available: refs.iter().map(|r| r.name.clone()).collect(),
                }
            }
        }
    } else if refs.len() == 1 {
        match placed(&refs[0]) {
            Ok(name) => vec![name],
            Err(w) => return LogsResolution::Unplaceable(w),
        }
    } else {
        let mut names = Vec::with_capacity(refs.len());
        for r in &refs {
            match placed(r) {
                Ok(name) => names.push(name),
                Err(w) => return LogsResolution::Unplaceable(w),
            }
        }
        names
    };
    LogsResolution::Stream {
        namespace: workload_ns.to_string(),
        workloads: inner,
    }
}

// -------------------------------------------------------------------------------------------
// The logs read's launch (WI-1064, round 2): the stream an owned cluster access runs
//
// The pure decisions above resolve WHAT to read; this section adds the launch decision and
// the typed outcome. NOTHING here spawns: [`logs_launch_plan`] maps one exact registration
// to the shared resolution, the shared argv and the object-name checks — every refusal a
// typed [`NoLogsRead`] — and the caller ([`crate::cluster::ClusterAccess::app_logs`]) adds
// the only two IO steps, the exact GET over the `Kube` seam and the streamed kubectl child
// over its owned kubeconfig copy. What did NOT move: the CLI's `app logs` command, its
// banner and every error WORD stay `platform-cli`'s (the roll-up's rule B5); these are the
// typed facts its behavior is already true of, and the facts a Desktop client words its own
// way — nothing here prints, and no secret, stderr or raw cluster object rides along.
// -------------------------------------------------------------------------------------------

/// Why no `kubectl logs` child was launched (WI-1064 round 2): startup refuses before any
/// child, so every arm here is an `Ok` answer the caller words its own way. Only a
/// CANCELLATION (and a refused cluster read) is the operation's `Err` — never a made-up
/// refusal.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(tag = "why", rename_all = "snake_case")]
pub enum NoLogsRead {
    /// No registration by that exact name in Argo CD's namespace — or the object there is
    /// not the requested VISIBLE managed registration (a different object by that name, an
    /// unmanaged one, one outside the requested AppProject visibility): the three are never
    /// distinguished, exactly as [`NamedRegistration::Missing`] does not distinguish them.
    Missing,
    /// The registration carries no `spec.destination.namespace` — the shared resolution's
    /// ([`resolve_logs_workload`]) own arm.
    NoDestinationNamespace,
    /// `--workload` named something this registration does not deploy. The likeliest cause
    /// is a typo; `available` is what corrects it, in Argo CD's own order.
    UnknownWorkload {
        /// The name the caller asked for.
        asked: String,
        /// What the registration deploys instead, in Argo CD's order.
        available: Vec<String>,
    },
    /// A chosen workload names no namespace (the shared resolution's own arm).
    Unplaceable {
        /// The workload for which no namespace was reported.
        name: String,
    },
    /// A resolved identity failed the Kubernetes object-name checks — the destination
    /// namespace cannot be a DNS label, or a name the argv would carry (a workload, a
    /// `--pod`, a container) cannot be what its position demands. No argv is built past the
    /// check: the child is never launched.
    InvalidIdentity {
        /// The workload, pod or container name that failed its check (`None` when it was
        /// the namespace alone).
        name: Option<String>,
        /// The namespace that failed its check (`None` when it was a name alone).
        namespace: Option<String>,
    },
}

/// The counts one stream's relay produced (WI-1064 round 2): how many [`Event::Output`]
/// events each stream produced and the bytes they carried, as the reporter relayed them
/// before the outcome was returned.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct LogsCounts {
    pub stdout_events: u64,
    pub stderr_events: u64,
    pub stdout_bytes: u64,
    pub stderr_bytes: u64,
}

/// How a launched `kubectl logs` child ended (WI-1064 round 2): the child's OWN end — a
/// finite read, or a follow the cluster closed — is distinct from the caller's Stop, and
/// its nonzero exit (or a signal) is distinct from success. Both carry what the reporter
/// relayed per stream.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(tag = "end", rename_all = "snake_case")]
pub enum LogsEnd {
    /// The child ended on its own. `exit` is its exit code (`None`: a signal); `Some(0)`
    /// is success, and any other code is the failure the caller words — the CLI's
    /// `kubectl logs failed (exit …)` fact.
    Exited {
        /// The exit code; `None` when a signal ended the child.
        exit: Option<i32>,
        /// What the reporter relayed.
        counts: LogsCounts,
    },
    /// The cancel tripped: the child's whole tree was killed, the child reaped, and what
    /// the pipes had delivered up to the kill was relayed. A follow ends here and nothing
    /// else does.
    Stopped {
        /// What the reporter relayed.
        counts: LogsCounts,
    },
}

/// The application-logs operation's outcome (WI-1064 round 2): a typed no-launch, or the
/// stream that ran and how it ended. The facts a client's banner names — the destination
/// namespace and the INNER workload names the resolution answered — are the cluster's own
/// answers, resolved once; nothing else about the registration rides along.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(tag = "logs", rename_all = "snake_case")]
pub enum AppLogs {
    /// No child was launched, and [`NoLogsRead`] is why — every refusal startup can make.
    Refused {
        /// The typed why.
        why: NoLogsRead,
    },
    /// `kubectl logs` ran and ended: `end` says whose end it was, and the resolution's
    /// answers name what was streamed.
    Ran {
        /// The destination namespace the stream was pointed at (`-n`).
        namespace: String,
        /// The INNER workload names the resolution answered — the selector's values; a
        /// `--pod` read names the workload too, though the pod overrides the selector.
        workloads: Vec<String>,
        /// How the child ended.
        end: LogsEnd,
    },
}

/// The launch a plan approved (WI-1064 round 2): the exact argv after the client's flags,
/// and the facts a client's banner names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogsLaunch {
    /// The destination namespace the stream is pointed at (`-n`).
    pub namespace: String,
    /// The INNER workload names the resolution answered (the selector's values).
    pub workloads: Vec<String>,
    /// The exact `kubectl logs` argv after the client's flags and before the no-cache
    /// marker pair — [`build_kubectl_logs_target`] and [`build_kubectl_logs_args`]'s, one
    /// rule for both clients.
    pub args: Vec<String>,
}

/// Pure — the launch decision for one EXACT registration's logs read (WI-1064 round 2):
/// the shared resolution ([`resolve_logs_workload`]), the shared target and argv
/// ([`build_kubectl_logs_target`] / [`build_kubectl_logs_args`]) and the object-name
/// checks, all BEFORE any child. `Ok` is the launch; `Err` is the typed [`NoLogsRead`].
///
/// The identities validated are the ones the argv CARRIES: a `--pod` overrides the
/// selector, so with one the workload names are not argv and are not held to the checks —
/// the CLI's logs streams the same way — while without one every workload name is a
/// selector value and each is checked ([`is_dns_subdomain`], WI-1056's rule). The
/// destination namespace is always checked ([`is_dns_label`]): an EMPTY one reaches the
/// argv only on the raw-YAML arm (synced resources with no destination are the shared
/// resolution's own [`NoLogsRead::Unplaceable`]), and unchecked it would make
/// `kubectl -n ""` fall through to the kubeconfig's default namespace, streaming whatever
/// shares the name there. A container must be a DNS label ([`is_dns_label`]).
pub fn logs_launch_plan(
    app: &Value,
    workload: Option<&str>,
    pod: Option<&str>,
    follow: bool,
    tail: i64,
    container: Option<&str>,
) -> Result<LogsLaunch, NoLogsRead> {
    // The registration's own name is the raw-YAML fallback's selector value — the shared
    // resolution's rule ([`resolve_logs_workload`]).
    let argo_name = string_at(app, "/metadata/name").unwrap_or_default();
    let (namespace, workloads) = match resolve_logs_workload(app, &argo_name, workload) {
        LogsResolution::Stream {
            namespace,
            workloads,
        } => (namespace, workloads),
        LogsResolution::NoDestinationNamespace => return Err(NoLogsRead::NoDestinationNamespace),
        LogsResolution::UnknownWorkload { asked, available } => {
            return Err(NoLogsRead::UnknownWorkload { asked, available })
        }
        LogsResolution::Unplaceable(name) => return Err(NoLogsRead::Unplaceable { name }),
    };
    // The read's whole placement (`-n`) is checked before anything is selected.
    if !is_dns_label(&namespace) {
        return Err(NoLogsRead::InvalidIdentity {
            name: None,
            namespace: Some(namespace),
        });
    }
    // The selector's values — or the `--pod` that overrides them — are checked where they
    // are used.
    match pod {
        Some(pod) => {
            if !is_dns_subdomain(pod) {
                return Err(NoLogsRead::InvalidIdentity {
                    name: Some(pod.to_string()),
                    namespace: None,
                });
            }
        }
        None => {
            if let Some(name) = workloads.iter().find(|n| !is_dns_subdomain(n)) {
                return Err(NoLogsRead::InvalidIdentity {
                    name: Some(name.clone()),
                    namespace: None,
                });
            }
        }
    }
    // A container names one container of the pods: a DNS label, as a namespace is.
    if let Some(c) = container {
        if !is_dns_label(c) {
            return Err(NoLogsRead::InvalidIdentity {
                name: Some(c.to_string()),
                namespace: None,
            });
        }
    }
    let target = build_kubectl_logs_target(&workloads, pod);
    let args = build_kubectl_logs_args(&target, &namespace, follow, tail, container);
    Ok(LogsLaunch {
        namespace,
        workloads,
        args,
    })
}

// -------------------------------------------------------------------------------------------
// The open verb's Service facts and port decision (WI-1066 — the pure decisions only)
//
// `app open` port-forwards ONE of a registration's workload Services (ADR 0062): it lists
// the destination namespace's Services by the operator's
// `app.kubernetes.io/name=<apprafter-app-name>` label — the label value is the INNER
// AppRafter Application CR's `metadata.name`, the same workload identity
// [`apprafter_app_refs`] resolves — picks one Service, and resolves the remote port
// `kubectl port-forward` targets. The three decisions below are `platform-cli`'s
// `commands::app_open` `ServiceInfo`, `parse_services`, `select_service` and
// `resolve_container_port`, moved beside the other app projections (unchanged in meaning)
// so the CLI and Desktop resolve the exact same Service and port from one rule — never a
// second one. They stay PURE: no kubectl, no spawn, no cluster — a caller parses here and
// runs the listing itself. The listing's transport, the health prompt, the child launch
// and every error WORD stay the client's (the roll-up's rule B5): the zero-match,
// multi-match and no-port answers come back typed, and each client words them its own way.

/// One Service the `app open` listing answered: its object name and every
/// `spec.ports[].port` it declares, in declared order. First-port-wins for the container
/// target, so the order is load-bearing. An EMPTY `ports` is a Service that declares no
/// ports — a fact, not an error: the caller refuses or overrides its own way.
///
/// Serialisable since WI-1069: the open resolution carries the selected Service whole
/// (name + declared ports), and a refusal's ambiguous candidates list them too — facts a
/// Desktop words its own way, never a pre-built `svc/<name>` guess.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct ServiceInfo {
    /// `/metadata/name`.
    pub name: String,
    /// Every `spec.ports[].port`, in declared order. Empty when the Service declares
    /// none — headless, or a Service rendered without any user-app traffic: the
    /// `--container-port`-override territory.
    pub ports: Vec<u16>,
}

/// Pure — extract [`ServiceInfo`] entries from a `kubectl get svc -o json` payload, in
/// list order. An item without a `metadata/name` is skipped (a Service that cannot be
/// named has no `svc/<name>` to forward); one WITH a name but no parseable ports is KEPT
/// with an empty list, because "exists but declares no ports" and "does not exist" are
/// different facts a caller words differently. A port the JSON carries as a non-integer
/// or outside `u16` is not a Service port and is dropped from the list. Defensive
/// against kubectl JSON shape drift.
pub fn parse_services(payload: &Value) -> Vec<ServiceInfo> {
    let items = payload.get("items").and_then(Value::as_array);
    let Some(items) = items else { return vec![] };
    items.iter().filter_map(service_info).collect()
}

/// One Service item, projected — the per-item rule [`parse_services`] applies, shared
/// with [`open_with`], whose list arrives over the `Kube` seam with `items[]` already
/// split. One parse rule, so the CLI's fixture-driven listing and the composed read can
/// never disagree about what a Service item said.
fn service_info(item: &Value) -> Option<ServiceInfo> {
    let name = item
        .pointer("/metadata/name")
        .and_then(Value::as_str)?
        .to_string();
    let ports = item
        .pointer("/spec/ports")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|p| p.get("port").and_then(Value::as_u64))
                .filter_map(|n| u16::try_from(n).ok())
                .collect::<Vec<u16>>()
        })
        .unwrap_or_default();
    Some(ServiceInfo { name, ports })
}

/// The Service-selection decision over one labelled listing, typed instead of worded.
/// The CLI's `select_service` words each arm into its operator-facing refusals (naming
/// the label value it asked about — the caller's own input, so no arm carries it); this
/// is the fact those words must be true of, and the answer Desktop renders from. Exactly
/// one match is the happy arm; zero and several are the caller's to word.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ServiceSelection {
    /// The one Service to forward.
    Single(ServiceInfo),
    /// No Service in the destination namespace matched the label.
    NoMatch,
    /// Several matched — every candidate, in the order the cluster listed them. That
    /// order is what a caller's enumeration shows; disambiguating by Service name is a
    /// future walk-fix both clients await together.
    Ambiguous(Vec<ServiceInfo>),
}

/// Pure — pick the Service to forward out of one labelled listing. Zero, one or many,
/// decided without a cluster: this is the whole of the ambiguity rule, shared so the
/// clients cannot drift.
pub fn select_service(services: &[ServiceInfo]) -> ServiceSelection {
    match services {
        [] => ServiceSelection::NoMatch,
        [one] => ServiceSelection::Single(one.clone()),
        many => ServiceSelection::Ambiguous(many.to_vec()),
    }
}

/// The container-port decision, typed instead of worded: the remote port
/// `kubectl port-forward` targets, or the fact that the Service offers none to pick.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PortResolution {
    /// The remote port to forward: the caller's explicit override, else the Service's
    /// first declared port.
    Port(u16),
    /// No override, and the Service declares no `spec.ports` — nothing to pick. The
    /// caller words the hint (the CLI's names `--container-port`).
    NoPorts,
}

/// Pure — resolve the remote port to target: the operator's explicit `--container-port`
/// override wins over everything, otherwise the Service's FIRST declared port (declared
/// order is load-bearing — [`ServiceInfo::ports`]). An override needs no Service ports at
/// all: pinning a port onto a Service that declares none is exactly how an operator
/// forwards a headless Service.
pub fn resolve_container_port(override_port: Option<u16>, service: &ServiceInfo) -> PortResolution {
    if let Some(p) = override_port {
        return PortResolution::Port(p);
    }
    match service.ports.first() {
        Some(&p) => PortResolution::Port(p),
        None => PortResolution::NoPorts,
    }
}

// -------------------------------------------------------------------------------------------
// The open verb's plan/read (WI-1069, round 1 — the resolution only, no child)
//
// `app open` port-forwards ONE workload's Service of one registration (ADR 0062). The
// Service facts and the port decision above (WI-1066) are the tail of that resolution;
// this section adds the head, over the same `Kube` seam as every other read: the EXACT
// managed registration (the same primary [`named_managed_registration`] the drill-in and
// the logs read are held to — addressed as the selected row returned it, never a suffix
// split off a hyphenated name, never a lookalike), the registration's OWN
// `spec.destination.namespace` as the one namespace the listing and the later forward are
// scoped by (the CLI's `-n`, preserved verbatim — never a workload ref's own namespace
// and never a default), the registration's REAL health gate (the CLI's "Continue
// anyway?", typed — see [`UnhealthyAck`]), the bundle decision (one exact INNER workload
// name — the value the operator stamps `app.kubernetes.io/name=` with, which need not
// resemble the Argo CD parent's name at all — never inferred from the registration's name
// and never guessed), and ONE scoped Service list. The Service and port decisions then
// reuse WI-1066's rules unchanged. The resolution stays childless: no child, no port
// probe, no URL, no browser — the launch (round 2) composes these facts with the forward
// mechanics in `crate::kube::forward` and the entry point
// `crate::cluster::ClusterAccess::app_open`.
//
// The refusal ORDER is the CLI's and is load-bearing: registration → destination
// namespace → health gate → workload → Service → port. The first arm a state qualifies
// for is the one returned, so the tests pin pairs, not arms. Every refusal is typed and
// `Ok` — the caller words it (B5), and no arm carries a word the cluster did not write —
// while a cancelled or refused read (the GET, the Service list) is the read's own `Err`,
// never a made-up refusal. Two honest guards sharpen the CLI's looser checks without
// moving its order: the destination namespace is held to [`is_dns_label`] (the CLI's open
// would let `-n ""` fall through to the kubeconfig's default namespace and forward
// whatever shares the name there — the exact hole the logs launch closed in WI-1064
// round 2), and the selected inner name is held to [`is_dns_subdomain`] where it is used,
// as a selector value. There is NO raw-YAML fallback arm (unlike the logs read): `app
// open` has always refused when Argo CD tracks no AppRafter workload, because there is no
// inner Application CR to take a Service label value from.
// -------------------------------------------------------------------------------------------

/// What the operator confirmed about a not-Healthy registration — the answer a client
/// sends back after showing [`NoOpenRead::Unhealthy`] (the CLI's "Continue anyway?" as a
/// typed fact, WI-1069). The acknowledgment carries the FACTS that were shown: the
/// registration's `status.sync.status` and `status.health.status` as observed, `None`
/// where Argo CD had written none (a client words `None` its own way — the CLI prints
/// `Unknown`). [`open_with`] honours it only when ITS OWN fresh GET of the registration
/// still reports exactly that pair: an acknowledgment of a state the cluster no longer
/// reports is refused again with the fresh facts, so a plan can never proceed on what a
/// screen showed a moment ago. An ack is never demanded for a registration the fresh read
/// finds Healthy — the gate passes on Healthy alone.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct UnhealthyAck {
    /// The `status.sync.status` the operator was shown.
    pub sync: Option<String>,
    /// The `status.health.status` the operator was shown — never `"Healthy"`: a Healthy
    /// registration takes no acknowledgment.
    pub health: Option<String>,
}

/// Why the open resolution refused, before any child (WI-1069 round 1). Every arm is an
/// `Ok` answer the caller words its own way; only a cancelled or refused cluster read is
/// the operation's `Err`. The arms are DECIDED in the CLI's refusal order (the section
/// docs above); the variants are listed in that order here.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(tag = "why", rename_all = "snake_case")]
pub enum NoOpenRead {
    /// No registration by that exact name in Argo CD's namespace — or the object there is
    /// not the requested VISIBLE managed registration (a different object by that name,
    /// an unmanaged one, one outside the requested AppProject visibility): the three are
    /// never distinguished, exactly as [`NamedRegistration::Missing`] does not.
    Missing,
    /// The registration carries no `spec.destination.namespace` — there is no namespace
    /// to list Services in or point the forward at. The CLI's first refusal after the
    /// registration itself.
    NoDestinationNamespace,
    /// The registration's own `status.health.status` is not `Healthy` (absent included —
    /// Argo CD has not health-checked it yet, which is not Healthy either) and no valid
    /// acknowledgment covers the observed state. `sync` and `health` are what THIS read
    /// observed; the caller shows exactly these facts, and the operator's answer comes
    /// back as an [`UnhealthyAck`].
    Unhealthy {
        /// The registration's `status.sync.status`, verbatim; `None` when absent.
        sync: Option<String>,
        /// The registration's `status.health.status`, verbatim; `None` when absent.
        health: Option<String>,
    },
    /// The bundle deploys several workloads and none was picked: the chooser's case, and
    /// NO Service list is issued for a bundle the caller has not narrowed — forwarding
    /// whichever workload sorts first would put a different application on localhost than
    /// the reader named.
    ChooseWorkload {
        /// What it could pick from, in Argo CD's order.
        available: Vec<String>,
    },
    /// A picked workload this registration does not deploy — the likeliest cause is a
    /// typo; `available` is what corrects it, in Argo CD's own order.
    UnknownWorkload {
        /// The name the caller asked for.
        asked: String,
        /// What the registration deploys instead, in Argo CD's order.
        available: Vec<String>,
    },
    /// Argo CD tracks no AppRafter workload at all — not synced yet, or a raw-YAML app:
    /// no inner Application CR, hence no label value to list Services by and no
    /// port-forward target. Unlike the logs read, the open resolution has ALWAYS refused
    /// here (no raw-YAML fallback arm), because there is nothing to forward.
    NoWorkloads,
    /// The scoped Service list answered EMPTY: no Service in the destination namespace
    /// carries the workload's `app.kubernetes.io/name=<inner>` label. Never guessed
    /// around: a `svc/<registration-name>` fallback would forward a Service the operator
    /// did not render for this workload.
    NoServiceMatch,
    /// Several Services carry the label — every candidate, in the order the cluster
    /// listed them ([`ServiceSelection::Ambiguous`]'s fact). Picking one by name is a
    /// future walk-fix both clients await together.
    AmbiguousService {
        /// The candidates, as their typed facts.
        candidates: Vec<ServiceInfo>,
    },
    /// No remote port was overridden and the selected Service declares no
    /// `spec.ports[]` — nothing to target. The caller words the hint (the CLI names
    /// `--container-port`).
    NoServicePort {
        /// The Service that declares no ports.
        service: String,
    },
    /// A resolved identity failed the Kubernetes object-name checks — the destination
    /// namespace cannot be a DNS label (an EMPTY one included: `kubectl -n ""` falls
    /// through to the kubeconfig's default namespace), or the selected workload's inner
    /// name cannot be a label value. No Service list is issued past the check.
    InvalidIdentity {
        /// The workload name that failed its check (`None` when it was the namespace
        /// alone).
        name: Option<String>,
        /// The namespace that failed its check (`None` when it was a name alone).
        namespace: Option<String>,
    },
    /// A loopback local port of `0` was pinned: kubectl would bind an arbitrary port
    /// behind the caller's back, and there is no honest `localhost:0` to expose — the
    /// resolution refuses rather than report a made-up port. Pass a concrete port.
    LocalPortZero,
    /// Every candidate of the loopback probe window was taken (`start` through
    /// `start + LOCAL_PORT_PROBES - 1`, [`crate::kube::LOCAL_PORT_PROBES]): nothing this
    /// run could bind. The caller words the hint (the CLI names `--port`).
    NoFreeLocalPort {
        /// The port the probe started from.
        start: u16,
        /// How many candidates were tried ([`crate::kube::LOCAL_PORT_PROBES]).
        tried: u16,
    },
}

/// The namespace, health-gate and workload half of one open resolution — the pure
/// decision [`open_with`] runs between the exact GET and the Service list, and the facts
/// a client's banner names before any Service exists. `namespace` is the registration's
/// own `spec.destination.namespace`, validated ([`is_dns_label`]); `workload` is the
/// exact INNER name, validated ([`is_dns_subdomain`]); `sync`/`health` are the
/// registration's own verdicts as observed, gate passed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct OpenTarget {
    /// The destination namespace the Service list is scoped by — and the `-n` the later
    /// forward (round 2) inherits. The registration's OWN answer, never a default.
    pub namespace: String,
    /// The exact INNER AppRafter Application name whose Service label selects the
    /// candidates.
    pub workload: String,
    /// The registration's `status.sync.status`, as observed.
    pub sync: Option<String>,
    /// The registration's `status.health.status`, as observed — `Some("Healthy")` unless
    /// a valid [`UnhealthyAck`] covered it.
    pub health: Option<String>,
}

/// Pure — the destination namespace, real health gate and bundle decision for one exact
/// registration's open resolution, in the CLI's refusal order and with no IO: the
/// namespace is taken from `spec.destination.namespace` (presence, then the DNS-label
/// check — an EMPTY destination namespace refuses here rather than reaching any argv),
/// the gate reads the registration's OWN `status.health.status` (Healthy passes; anything
/// else — absent included — passes only under an [`UnhealthyAck`] that matches the
/// observed `sync`/`health` pair exactly), and the bundle decision is the shared status
/// plan's ([`status_render_plan`]): the picked name validated even at N=1, the unique
/// workload of a single-workload bundle outright, and N>1 without a pick a
/// [`NoOpenRead::ChooseWorkload`] — never a first-workload guess. The chosen inner name
/// is then held to [`is_dns_subdomain`] as the selector value it becomes. Every workload
/// ref is placeable by construction here (a non-empty destination namespace is the
/// fallback [`apprafter_app_refs`] resolves with), which is why this decision has no
/// unplaceable arm where the logs read has one.
pub fn resolve_open_target(
    app: &Value,
    workload: Option<&str>,
    ack: Option<&UnhealthyAck>,
) -> Result<OpenTarget, NoOpenRead> {
    // (1) The destination namespace: the one namespace the listing and the forward are
    // scoped by. Presence first (the CLI's own refusal), then validity — `kubectl -n ""`
    // falls through to the kubeconfig's default namespace, so an empty destination
    // namespace is refused HERE, before the gate, not after it.
    let Some(namespace) = app
        .pointer("/spec/destination/namespace")
        .and_then(Value::as_str)
    else {
        return Err(NoOpenRead::NoDestinationNamespace);
    };
    if !is_dns_label(namespace) {
        return Err(NoOpenRead::InvalidIdentity {
            name: None,
            namespace: Some(namespace.to_string()),
        });
    }
    // (2) The real registration health gate — the CLI's "Continue anyway?", typed.
    // Healthy passes alone; any other verdict (absent included) needs an acknowledgment
    // of EXACTLY the observed pair, checked against the caller's ack here. The fresh-read
    // recheck lives in [`open_with`]: it GETs the registration again on every call, so an
    // ack is always judged against the state the cluster reports NOW.
    let sync = string_at(app, "/status/sync/status");
    let health = string_at(app, "/status/health/status");
    if health.as_deref() != Some("Healthy") {
        let confirmed = ack.is_some_and(|a| a.sync == sync && a.health == health);
        if !confirmed {
            return Err(NoOpenRead::Unhealthy { sync, health });
        }
    }
    // (3) The bundle decision: one exact INNER workload name — the shared status plan's
    // Detail arm, the same addressing `app status` and the drill-in resolve. N>1 without
    // a pick is a CHOOSER, decided here, so no Service list is ever issued for an
    // unnarrowed bundle.
    let refs = apprafter_app_refs(app);
    let selected = match status_render_plan(&refs, workload) {
        StatusPlan::Detail(r) => r,
        StatusPlan::NoWorkloads => return Err(NoOpenRead::NoWorkloads),
        StatusPlan::Summary(available) => {
            return Err(NoOpenRead::ChooseWorkload {
                available: available.into_iter().map(|r| r.name).collect(),
            })
        }
        StatusPlan::UnknownWorkload { asked, available } => {
            return Err(NoOpenRead::UnknownWorkload { asked, available })
        }
    };
    // (4) The inner name is validated where it is used — the label value the Service
    // list selects by (the same rule the logs selector values are held to).
    if !is_dns_subdomain(&selected.name) {
        return Err(NoOpenRead::InvalidIdentity {
            name: Some(selected.name),
            namespace: None,
        });
    }
    Ok(OpenTarget {
        namespace: namespace.to_string(),
        workload: selected.name,
        sync,
        health,
    })
}

/// The selected registration's open resolution (WI-1069 round 1): the EXACT named managed
/// registration in the requested visibility (the primary half of
/// [`registration_with`]), the pure target decision above, ONE scoped Service list over
/// the `Kube` seam (`get services -l app.kubernetes.io/name=<inner> -n <destination
/// namespace> -o json` — the operator's own label value, the INNER name, never the Argo
/// CD parent's and never derived from it), then WI-1066's shared selection and port rules
/// unchanged. These are the facts a client's banner names and the launch (round 2) hangs
/// off: which Service, which remote port, in which namespace, for which workload.
///
/// Every refusal is typed and `Ok` ([`NoOpenRead`]), decided in the CLI's order; a
/// cancelled or refused GET or Service list is the read's own `Err` (`Cancelled`, or the
/// classified cluster error) — never a made-up refusal. Exactly two cluster reads run on
/// the happy path: the exact GET and the scoped list. No child, no local port probe, no
/// URL — round 2 adds those on top of [`AppOpen::Resolved`].
#[allow(clippy::too_many_arguments)]
pub fn open_with(
    kube: &dyn Kube,
    name: &str,
    workload: Option<&str>,
    container_port: Option<u16>,
    ack: Option<&UnhealthyAck>,
    project: &str,
    all_projects: bool,
    cancel: &CancellationToken,
) -> CoreResult<AppOpen> {
    // (1) The exact registration — GET, then the same three checks the list rows, the
    // drill-in and the logs read are held to. Nothing else is read until it answers.
    let Some(app) = named_managed_registration(kube, name, project, all_projects, cancel)? else {
        return Ok(AppOpen::Refused {
            why: NoOpenRead::Missing,
        });
    };
    // (2)–(4) Namespace, health gate, workload: the pure decision, in the CLI's order.
    let target = match resolve_open_target(&app, workload, ack) {
        Ok(target) => target,
        Err(why) => return Ok(AppOpen::Refused { why }),
    };
    // (5) ONE scoped Service list — by the operator's label carrying the INNER name, in
    // the registration's own destination namespace. A refused or cancelled list is the
    // read's error (propagated), never an empty-answer refusal.
    let selector = workload_pod_selector(&target.workload);
    let items = kube.list(
        &KubeList {
            resource: "services",
            selector: &selector,
            scope: KubeScope::Namespace(&target.namespace),
        },
        cancel,
    )?;
    let services: Vec<ServiceInfo> = items.iter().filter_map(service_info).collect();
    let service = match select_service(&services) {
        ServiceSelection::Single(service) => service,
        ServiceSelection::NoMatch => {
            return Ok(AppOpen::Refused {
                why: NoOpenRead::NoServiceMatch,
            })
        }
        ServiceSelection::Ambiguous(candidates) => {
            return Ok(AppOpen::Refused {
                why: NoOpenRead::AmbiguousService { candidates },
            })
        }
    };
    // (6) The remote port: the override wins, else the Service's first declared port.
    let container_port = match resolve_container_port(container_port, &service) {
        PortResolution::Port(port) => port,
        PortResolution::NoPorts => {
            return Ok(AppOpen::Refused {
                why: NoOpenRead::NoServicePort {
                    service: service.name.clone(),
                },
            })
        }
    };
    Ok(AppOpen::Resolved {
        resolution: OpenResolution {
            namespace: target.namespace,
            workload: target.workload,
            service,
            container_port,
            sync: target.sync,
            health: target.health,
        },
    })
}

/// One open resolution's facts (WI-1069 round 1): what a client's banner names and what
/// the round-2 launch hangs off — the destination namespace, the exact INNER workload,
/// the selected Service whole (its declared ports included), the resolved remote port,
/// and the registration's own verdicts as observed. No local port, no URL, no child: the
/// local port is probed at launch time, never at resolution time, because the probe's
/// answer is only true while the listener holds it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct OpenResolution {
    /// The destination namespace the Service was listed in — the `-n` the forward
    /// inherits ([`OpenTarget::namespace`]).
    pub namespace: String,
    /// The exact INNER workload whose label selected the Service
    /// ([`OpenTarget::workload`]).
    pub workload: String,
    /// The selected Service, whole: its object name and every declared port.
    pub service: ServiceInfo,
    /// The remote port to target: the caller's override, else the Service's first
    /// declared port.
    pub container_port: u16,
    /// The registration's `status.sync.status` as observed.
    pub sync: Option<String>,
    /// The registration's `status.health.status` as observed — `Some("Healthy")` unless
    /// a valid [`UnhealthyAck`] covered it.
    pub health: Option<String>,
}

/// The open operation's resolution outcome (WI-1069): a typed refusal, the resolution
/// alone (the resolve-only read, [`open_with`]), or the resolution run to one of the
/// forward's ends ([`ClusterAccess::app_open`](crate::cluster::ClusterAccess::app_open),
/// round 2). The `refused` arm is final; every other arm is an answer the caller words.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "open",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum AppOpen {
    /// No resolution, and [`NoOpenRead`] is why — every refusal startup can make, decided
    /// in the CLI's order.
    Refused {
        /// The typed why.
        why: NoOpenRead,
    },
    /// The registration, workload, Service and remote port are resolved. These are the
    /// launch's inputs — nothing has been forwarded yet.
    Resolved {
        /// The resolution's facts.
        resolution: OpenResolution,
    },
    /// The forward ran (round 2): the resolution it hung off, the loopback port it was
    /// pinned to, and how the child ended. A ready fact, if one came, was already
    /// delivered to its callback — exactly once, only while the child was alive, and only
    /// for the port pinned here ([`OpenReady`]).
    Forwarded {
        /// The resolution the forward was launched from.
        resolution: OpenResolution,
        /// The loopback port the child was pinned to bind — the probe's pick, never `0`.
        local_port: u16,
        /// How the child ended.
        end: ForwardEnd,
    },
}

/// The ONE ready fact a forward may emit (WI-1069 round 2), and only while the child is
/// alive: it fires exactly once per run, only after the child's own stdout named a
/// LOOPBACK listener on the port pinned in the argv ([`crate::kube::forwarding_port`]'s
/// rule — never another port, never a non-loopback interface, never `localhost:0`, and
/// never from a banner the child printed before this run). The port is the numeric one
/// actually bound; there is no URL — a client builds any address it wants from these
/// facts, or none.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct OpenReady {
    /// The loopback port the banner named — the port pinned in the argv, numeric, never
    /// `0`.
    pub local_port: u16,
    /// The destination namespace the Service lives in.
    pub namespace: String,
    /// The exact Service object the forward targets (`svc/<name>`'s name).
    pub service: String,
    /// The exact INNER workload the Service belongs to.
    pub workload: String,
    /// The remote port the argv pinned (the Service port or the caller's override). The
    /// banner's own remote side may name the pod's resolved `targetPort` instead — that
    /// is kubectl's business and is deliberately NOT this fact.
    pub container_port: u16,
}

/// The relay counts one forward's pipes produced — the same shape the logs stream counts.
pub type ForwardCounts = LogsCounts;

/// How a launched `kubectl port-forward` ended (WI-1069 round 2). The child's own end is
/// split by whether a ready fact had already fired — an exit BEFORE any readiness is the
/// early failure, an exit after it is just the forward closing — and the caller's Stop is
/// distinct from both, as is a readiness bound that ran out on a child that readied
/// nothing. Every arm carries what the reporter relayed per pipe before the outcome was
/// returned; no stderr text or child diagnostic rides along — the reporter already had
/// those bytes, and none of them are trusted facts here.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(tag = "end", rename_all = "snake_case")]
pub enum ForwardEnd {
    /// The child's own end AFTER a ready fact: `exit` is its exit code (`None` when a
    /// signal ended it). The port stopped being forwarded at this moment; a caller keeps
    /// telling its user only while it relays nothing new.
    Exited {
        /// The exit code; `None` when a signal ended the child.
        exit: Option<i32>,
        /// What the reporter relayed.
        counts: ForwardCounts,
    },
    /// The cancel tripped: the child's whole tree was killed, the child reaped, and what
    /// the pipes had delivered up to the kill was relayed. May or may not follow a ready
    /// fact (the caller knows whether its own callback fired); after either form, the
    /// pinned port is closed and connections to it are refused.
    Stopped {
        /// What the reporter relayed.
        counts: ForwardCounts,
    },
    /// The child's own end BEFORE any ready fact — the readiness banner never landed
    /// (kubectl's own early failure: no Endpoints, RBAC, an unreachable cluster). Its
    /// nonzero exit is that value, never an error, and never a ready fact.
    Failed {
        /// The exit code; `None` when a signal ended the child first.
        exit: Option<i32>,
        /// What the reporter relayed.
        counts: ForwardCounts,
    },
    /// Bounded readiness ran out on a child that readied NOTHING — silent, or only
    /// banners that never named this loopback listener. The tree was killed, the child
    /// reaped, and no ready fact was ever emitted: there is nothing to un-emit and no
    /// port to report.
    NotReady {
        /// What the reporter relayed.
        counts: ForwardCounts,
    },
}

pub mod manifest_source;
pub mod register;

// D.6 Validate (WI-1128): the selected-source LOCAL validation door —
// folder vs explicit single `.cue` scope, the CLI's vet/export argv and
// diagnostics over the shared recipe, the shared four consistency checks
// and roster, typed valid(scope, roster) vs invalid(findings). Kept as its
// own hunk beside `manifest_source` so it reviews and merges separately.
pub mod validate;

// D.6 (WI-1158): the Applications list's READ scope — the typed
// project/all-projects/managed-label visibility both clients carry, canonical
// (one spelling per visibility), with the one list read and one drill-in
// status read the scope names. Read scope only: no write path re-scopes.
// Kept as its own hunk so it reviews and merges separately.
pub mod list_scope;

pub use list_scope::{AppListScope, DEFAULT_PROJECT};

/// The registration's second slice (WI-1077): the prepare-only check — the collision
/// GET and the confirmed-mode credential coverage — beside the proposal it checks, and
/// the shared coverage predicates the CLI's `repo creds` policy moved here for. The
/// Kube seam itself stays crate-internal: the public door is
/// [`crate::cluster::ClusterAccess::app_register_prepare`].
pub use register::coverage::CoverageGate;
pub use register::prepare::{NoRegistration, RegistrationPlanPayload, RegistrationPrepared};

/// The registration's third slice (WI-1078): the confirmed execute — the rechecks at
/// the write's door and the one create-only Application request, answered in short,
/// truthful outcomes. The public door is
/// [`crate::cluster::ClusterAccess::app_register_execute`]. After a `Created`, the
/// present-mode coverage notice's eligibility is decided as the CLI decides it (WI-1083):
/// one anonymous advert probe through [`register::probe`] — the endpoint, the bound and
/// the 200-means-public verdict as the one shared copy.
pub use register::execute::{RegistrationApplied, RegistrationNotice};

#[cfg(test)]
mod logs_tests;

#[cfg(test)]
mod open_tests;

#[cfg(test)]
mod register_prepare_tests;

#[cfg(test)]
mod register_execute_tests;

#[cfg(test)]
mod register_tests;

#[cfg(test)]
mod tests;

#[cfg(test)]
#[path = "apps/list_scope_tests.rs"]
mod list_scope_tests;

// D.6 Add-source (WI-1076): the selected-checkout facts behind the Add
// wizard's source/revision/path suggestions — the CLI's and Desktop's one
// rule for them. Kept as its own hunk below the registration projection's
// tests so it reviews and merges separately from them.
pub mod source;

// D.6 Add (WI-1080): the Add wizard's separately confirmed LOCAL scaffold —
// plan the exact `apprafter/Application.cue` effects for one explicit
// project folder, generate only on the caller's confirmation. Kept as its
// own hunk beside `source` so it reviews and merges separately.
pub mod scaffold;

#[cfg(test)]
mod source_tests;

#[cfg(test)]
mod scaffold_tests;

// D.6 Remove (WI-1094): the shared remove selection and destructive review —
// the CLI's `app remove` selection (`plan_remove` and the `--env` exact
// derivation) moved beside the other app projections, plus the typed
// destructive review a Desktop confirms from. Kept as its own hunk below
// `scaffold` so it reviews and merges separately.
pub mod remove;

#[cfg(test)]
mod remove_tests;

// D.6 Restart (WI-1102): the explicit roll's shared facts and annotation
// builders — the CLI's `app restart` per-workload fold (the ACTUAL Deployment
// replica count, the migration pause, the restore marker), the two partial
// annotation bodies and the bounded request review a Desktop words its own
// way. Kept as its own hunk below `remove` so it reviews and merges
// separately from it (the remove executor stays untouched).
pub mod restart;

// D.6 Rollback/unpin (WI-1109): the shared rollback TARGET selection and the
// narrowly scoped WRITE documents — the CLI's `app rollback`/`app unpin`
// target classification (digest pin vs Git `targetRevision`, ADR 0059), the
// previous-revision pick, the pin reference composition, the two-annotation
// pin SSA body (empty for unpin), the Git-revision merge patch and the
// git-ownership guard. The prompts, success lines and scope vetting stay the
// CLI's; the refusal strings move wrapped as `CliError::Other` so the
// recorded sessions replay byte-for-byte. Kept as its own hunk below
// `restart` so it reviews and merges separately from it.
pub mod rollback;

// D.6 Unpin (WI-1119): the READ-ONLY review of one workload's real image
// pin, owner and tag — the exact visible registration at the fixed apps
// visibility, the workload resolved among its own placed refs, the pin's
// CR read with the SAME managed-fields GET the rollback pin uses, and the
// ACCEPTED rollback ownership/field-set guards shared verbatim (already
// unpinned vs unknown/denied; Git-owned, foreign, co-owned, unowned and
// extra-field pins refused, never force-released by a pretend sparse
// apply). The ready scope surfaces the actual pin, the tag (or explicitly
// none) and the roll-forward warning; the plan and identities stay
// private. No write path, no GUI wiring — the CLI's unpin apply is
// untouched. Kept as its own hunk below `rollback` so it reviews and
// merges separately from it.
pub mod unpin;
