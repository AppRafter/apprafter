// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! Live validity probe for a `SourceCredential` (1.79c S5 / ADR 0039).
//!
//! Coverage in a `SourceCredential` is a **prefix** (`github.com/acme/`,
//! `ghcr.io/acme/`) — org-level, not a single repo. A live reachability
//! probe, however, needs a *concrete* object: git smart-HTTP validates a
//! repository, and a registry token exchange only reliably rejects bad
//! credentials when scoped to a concrete image. So the probe finds the
//! **representative** objects actually covered by the prefix — the git repos
//! of matching Argo CD `Application`s, the images of matching AppRafter
//! `Application`s — and probes those. Validity therefore means "the
//! credential can serve the applications that depend on it."
//!
//! When no application references a covered prefix yet, there is nothing
//! concrete to probe and the half is reported `Unverified` (`status:
//! Unknown`), exactly like the restricted-egress case — the `present`
//! coverage gate accepts both by design.
//!
//! Mapping is deliberately conservative: a half is `Invalid` only on an
//! explicit auth rejection (HTTP 401/403 on git; an auth failure on the
//! registry token exchange), `Valid` only on a clean success, and
//! `Unverified` for everything ambiguous (404, 5xx, DNS/connect errors,
//! no representative object). It never declares `Invalid` from a network
//! error, so a blocked egress can never look like a bad credential.
//!
//! Each half is bounded. Its distinct representatives are probed
//! [`PROBE_CONCURRENCY`] at a time, and the whole half — the cluster-wide
//! list that finds them and every probe — runs inside one
//! [`HALF_PROBE_BUDGET`]. The reconcile writes the derived Secrets, THEN runs
//! both halves, THEN writes status, so an unbounded half is a credential whose
//! status never moves: one silent host behind N applications used to cost
//! N x 10s, sequentially, which outran any reconcile deadline (WI-400). A
//! probe still running when the budget ends counts as `Unverified`; a verdict
//! already reached is KEPT, so a 401/403 seen before the budget ran out still
//! makes the half `Invalid`.
//!
//! The hosts take turns. Silence belongs to a host — a git host or registry
//! behind a dropped route answers none of its representatives — so in list
//! order a silent host listed first held every probe slot until the budget
//! ran out, and a host behind it that would have answered 401/403 was never
//! asked, on any pass. Every host's first representative now starts before
//! any host's second ([`by_host_in_turn`]). Within one host the list order
//! is kept: when a half runs out of budget on every pass, that host's later
//! representatives are not reached, and the condition message's "N of M …
//! did not answer" says so.

use std::collections::HashSet;
use std::future::Future;
use std::time::Duration;

use futures::StreamExt;

use kube::api::{Api, ListParams};
use kube::core::{DynamicObject, GroupVersionKind};
use kube::discovery::ApiResource;
use kube::Client;
use oci_client::client::ClientConfig;
use oci_client::secrets::RegistryAuth;
use oci_client::{Client as OciClient, Reference};
use operator_core::{Application, REASON_AUTH_REJECTED, REASON_REACHABLE, REASON_UNVERIFIED};
use tracing::debug;

/// Per-probe wall-clock ceiling, so a hung host never stalls reconcile.
const PROBE_TIMEOUT: Duration = Duration::from_secs(10);

/// TCP connect (and TLS handshake) bound for the registry probe's client.
const PROBE_CONNECT_TIMEOUT: Duration = Duration::from_secs(3);

/// Bound on each wait for a registry response. One registry probe is two or
/// three requests in sequence — the `/v2/` challenge, the token exchange when
/// the registry asks for one, the tag list — and oci-client swallows a failed
/// challenge (`get_auth_token` ends in `.ok()??`) and sends the tag list
/// anyway, so a silent registry costs two full waits. 3s keeps both inside
/// [`PROBE_TIMEOUT`], which stays the ceiling on the whole probe.
const PROBE_READ_TIMEOUT: Duration = Duration::from_secs(3);

/// Wall-clock budget for ONE half (git or registry): the cluster-wide list
/// that finds its representatives plus every probe of them. Two halves run
/// one after the other, so 2 x 30s = 60s of probing is the most a reconcile
/// spends here, which is what lets the controller's 90s
/// `RECONCILE_DEADLINE` hold with room for its kube calls. Even when every
/// host is silent (10s per probe) a half concludes 3 x
/// [`PROBE_CONCURRENCY`] = 12 probes before it runs out.
pub(crate) const HALF_PROBE_BUDGET: Duration = Duration::from_secs(30);

/// How many representatives of one half are probed at once. Bounded so a
/// cluster with hundreds of applications does not open hundreds of
/// connections to one git host or registry per reconcile — those count
/// against the credential's own rate limit.
const PROBE_CONCURRENCY: usize = 4;

/// Outcome of a validity probe. Maps onto a k8s condition `(status,
/// reason)` pair: `Valid → ("True", Reachable)`, `Invalid → ("False",
/// AuthRejected)`, `Unverified → ("Unknown", Unverified)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Validity {
    Valid,
    Invalid,
    Unverified,
}

impl Validity {
    /// `(status, reason)` for the `*Valid` condition.
    pub fn condition_parts(self) -> (&'static str, &'static str) {
        match self {
            Validity::Valid => ("True", REASON_REACHABLE),
            Validity::Invalid => ("False", REASON_AUTH_REJECTED),
            Validity::Unverified => ("Unknown", REASON_UNVERIFIED),
        }
    }
}

/// Aggregate per-representative probe results into one half verdict.
/// Any explicit `Invalid` wins (a single rejected credential must
/// surface); otherwise any `Valid` makes the half `Valid`; if nothing
/// could be concluded, `Unverified`.
pub fn aggregate(results: &[Validity]) -> Validity {
    if results.contains(&Validity::Invalid) {
        Validity::Invalid
    } else if results.contains(&Validity::Valid) {
        Validity::Valid
    } else {
        Validity::Unverified
    }
}

/// Git smart-HTTP discovery URL for a concrete repo URL.
fn git_info_refs_url(repo_url: &str) -> String {
    format!(
        "{}/info/refs?service=git-upload-pack",
        repo_url.trim_end_matches('/')
    )
}

/// Does an Argo `Application` `repoURL` fall under the normalised
/// credential prefix? Path-boundary aware so `…/acme` does not match
/// `…/acme-evil`.
fn repo_url_matches_prefix(repo_url: &str, normalized_prefix: &str) -> bool {
    let repo = repo_url.trim_end_matches('/');
    let prefix = normalized_prefix.trim_end_matches('/');
    repo == prefix || repo.starts_with(&format!("{prefix}/"))
}

/// Does an image reference fall under a registry host prefix
/// (`ghcr.io/acme/`)? Path-boundary aware.
fn image_matches_host(image: &str, host_prefix: &str) -> bool {
    let prefix = host_prefix.trim_end_matches('/');
    image == prefix || image.starts_with(&format!("{prefix}/"))
}

/// Map an HTTP status to a `Validity` (git smart-HTTP). 2xx → Valid,
/// 401/403 → Invalid (auth rejected), anything else → Unverified.
fn git_validity_from_status(code: u16) -> Validity {
    match code {
        200..=299 => Validity::Valid,
        401 | 403 => Validity::Invalid,
        _ => Validity::Unverified,
    }
}

/// Probe one concrete git repo over smart-HTTP with Basic auth, through the
/// half's shared `client` (built with the [`PROBE_TIMEOUT`] ceiling). Any
/// transport error degrades to `Unverified` (never `Invalid`).
async fn probe_git(
    client: &reqwest::Client,
    repo_url: &str,
    username: &str,
    password: &str,
) -> Validity {
    let url = git_info_refs_url(repo_url);
    match client
        .get(&url)
        .basic_auth(username, Some(password))
        .send()
        .await
    {
        Ok(resp) => git_validity_from_status(resp.status().as_u16()),
        Err(e) => {
            debug!(%e, %repo_url, "git probe transport error; Unverified");
            Validity::Unverified
        }
    }
}

/// Map a failed registry token exchange to a `Validity`. Only an explicit
/// auth rejection is a credential verdict (`Invalid`); every other
/// failure — 5xx, an unparsable manifest, a transport error — is
/// inconclusive, so restricted egress can never look like a bad PAT.
fn registry_validity_from_error(err: &oci_client::errors::OciDistributionError) -> Validity {
    match err {
        oci_client::errors::OciDistributionError::AuthenticationFailure { .. }
        | oci_client::errors::OciDistributionError::UnauthorizedError { .. } => Validity::Invalid,
        _ => Validity::Unverified,
    }
}

/// Probe one concrete image via a scoped registry v2 token exchange.
/// `oci-distribution` performs the `/v2/` challenge → token-endpoint
/// exchange with the supplied Basic credentials; an auth failure means
/// the credential is rejected, any other error is inconclusive.
async fn probe_registry(
    client: &OciClient,
    image: &str,
    username: &str,
    password: &str,
) -> Validity {
    let reference: Reference = match image.parse() {
        Ok(r) => r,
        Err(e) => {
            debug!(%e, %image, "unparsable image ref; Unverified");
            return Validity::Unverified;
        }
    };
    let auth = RegistryAuth::Basic(username.to_string(), password.to_string());
    let probe = client.list_tags(&reference, &auth, Some(1), None);
    match tokio::time::timeout(PROBE_TIMEOUT, probe).await {
        Ok(Ok(_)) => Validity::Valid,
        Ok(Err(e)) => {
            let verdict = registry_validity_from_error(&e);
            if verdict == Validity::Unverified {
                debug!(%e, %image, "registry probe inconclusive; Unverified");
            }
            verdict
        }
        Err(_) => {
            debug!(%image, "registry probe timed out; Unverified");
            Validity::Unverified
        }
    }
}

/// The configuration of the OCI client the registry probes share.
/// `ClientConfig::default()` sets neither a connect nor a read timeout, and
/// reqwest underneath defaults to none, so a registry that accepted the
/// connection and then said nothing held each probe until the outer
/// [`PROBE_TIMEOUT`] dropped it. The outer timeout stays (DNS runs on a
/// blocking thread no reqwest timeout reaches); these bound the transport.
fn probe_client_config() -> ClientConfig {
    ClientConfig {
        connect_timeout: Some(PROBE_CONNECT_TIMEOUT),
        read_timeout: Some(PROBE_READ_TIMEOUT),
        ..ClientConfig::default()
    }
}

/// Collect every Argo CD `Application` `repoURL` (single `source` and
/// multi-`sources`) covered by any of `normalized_prefixes`, trailing slash
/// trimmed so `…/landing` and `…/landing/` are one repo. ONE cluster-wide
/// list for the whole half, not one per prefix; the operator's ClusterRole
/// already grants `argoproj.io/applications` read.
async fn representative_repos(client: &Client, normalized_prefixes: &[String]) -> Vec<String> {
    let ar = ApiResource::from_gvk(&GroupVersionKind {
        group: "argoproj.io".into(),
        version: "v1alpha1".into(),
        kind: "Application".into(),
    });
    let api: Api<DynamicObject> = Api::all_with(client.clone(), &ar);
    let Ok(list) = api.list(&ListParams::default()).await else {
        return Vec::new();
    };
    let mut repos = Vec::new();
    for app in list {
        for prefix in normalized_prefixes {
            repos.extend(
                matching_repo_urls(app.data.get("spec"), prefix)
                    .into_iter()
                    .map(|repo| repo.trim_end_matches('/').to_string()),
            );
        }
    }
    repos
}

/// Pure: the `repoURL`s ONE Argo CD `Application` spec contributes as
/// representatives of `normalized_prefix` — the single `source.repoURL`
/// plus every `sources[].repoURL` (Argo's multi-source form), each kept
/// only when it actually falls under the prefix. Split out of
/// [`representative_repos`] so the (fiddly, optional-at-every-level)
/// extraction is testable without a cluster; the caller only does the
/// list.
fn matching_repo_urls(spec: Option<&serde_json::Value>, normalized_prefix: &str) -> Vec<String> {
    let mut candidates = Vec::new();
    if let Some(u) = spec
        .and_then(|s| s.get("source"))
        .and_then(|s| s.get("repoURL"))
        .and_then(|u| u.as_str())
    {
        candidates.push(u.to_string());
    }
    if let Some(sources) = spec
        .and_then(|s| s.get("sources"))
        .and_then(|s| s.as_array())
    {
        for src in sources {
            if let Some(u) = src.get("repoURL").and_then(|u| u.as_str()) {
                candidates.push(u.to_string());
            }
        }
    }
    candidates
        .into_iter()
        .filter(|repo| repo_url_matches_prefix(repo, normalized_prefix))
        .collect()
}

/// Collect every AppRafter `Application` image (base + environments)
/// covered by any of `host_prefixes` — ONE cluster-wide list for the whole
/// half.
async fn representative_images(client: &Client, host_prefixes: &[String]) -> Vec<String> {
    let api: Api<Application> = Api::all(client.clone());
    let Ok(list) = api.list(&ListParams::default()).await else {
        return Vec::new();
    };
    let mut images = Vec::new();
    for app in list {
        for host in host_prefixes {
            images.extend(matching_images(&app, host));
        }
    }
    images
}

/// Pure: the images ONE AppRafter `Application` contributes as
/// representatives of `host_prefix` — `base.image` plus every
/// `environments[*].image` override (a per-environment image can live in a
/// covered registry while the base does not, and vice versa), each kept
/// only when it falls under the prefix. Split out of
/// [`representative_images`] so the traversal is testable without a
/// cluster.
fn matching_images(app: &Application, host_prefix: &str) -> Vec<String> {
    let mut candidates = Vec::new();
    if let Some(base) = &app.spec.base {
        if let Some(img) = &base.image {
            candidates.push(img.clone());
        }
    }
    if let Some(envs) = &app.spec.environments {
        for env in envs.values() {
            if let Some(img) = &env.image {
                candidates.push(img.clone());
            }
        }
    }
    candidates
        .into_iter()
        .filter(|img| image_matches_host(img, host_prefix))
        .collect()
}

/// What one half's probes concluded within its budget.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct HalfProbe {
    /// Verdicts of the probes that FINISHED, in completion order. A probe
    /// the budget cut off contributes nothing — it is neither `Valid` nor
    /// `Invalid`, which is exactly `Unverified` under [`aggregate`].
    finished: Vec<Validity>,
    /// Distinct representatives found; `None` when the budget ran out
    /// before the list that finds them returned.
    found: Option<usize>,
    /// The budget ran out with work still outstanding.
    expired: bool,
}

impl HalfProbe {
    fn verdict(&self) -> Validity {
        aggregate(&self.finished)
    }

    /// Representatives found but not answered within the budget.
    fn unanswered(&self) -> usize {
        self.found.unwrap_or(0).saturating_sub(self.finished.len())
    }
}

/// Pure: `targets` without repeats, first occurrence kept. One repo named by
/// many Argo CD `Application`s (or matched by two overlapping prefixes), or
/// one image shared by several environments, is probed once — the answer
/// cannot differ, and every repeat used to cost a full probe.
fn distinct(targets: Vec<String>) -> Vec<String> {
    let mut seen = HashSet::new();
    targets
        .into_iter()
        .filter(|target| seen.insert(target.clone()))
        .collect()
}

/// Pure: the host a representative lives on — the authority of a repo URL
/// (`https://github.com/acme/landing` → `github.com`), the registry of an
/// image reference (`ghcr.io/acme/app:v1` → `ghcr.io`). The port is part of
/// it: two ports are two servers.
fn host_of(target: &str) -> &str {
    let rest = target.split_once("://").map_or(target, |(_, rest)| rest);
    rest.split_once('/').map_or(rest, |(host, _)| host)
}

/// Pure: `targets` reordered so their hosts take turns — the first
/// representative of every host (hosts in the order they first appear), then
/// the second of every host, and so on; each host keeps its own list order.
/// Every host's first representative starts before any host's second, so one
/// silent host can no longer keep the others from being asked.
fn by_host_in_turn(targets: Vec<String>) -> Vec<String> {
    let total = targets.len();
    let mut hosts: Vec<(String, Vec<String>)> = Vec::new();
    for target in targets {
        let host = host_of(&target).to_string();
        match hosts.iter_mut().find(|(seen, _)| *seen == host) {
            Some((_, queue)) => queue.push(target),
            None => hosts.push((host, vec![target])),
        }
    }
    let mut queues: Vec<_> = hosts
        .into_iter()
        .map(|(_, queue)| queue.into_iter())
        .collect();
    let mut ordered = Vec::with_capacity(total);
    while ordered.len() < total {
        for queue in &mut queues {
            ordered.extend(queue.next());
        }
    }
    ordered
}

/// Find a half's representatives and probe each distinct one,
/// [`PROBE_CONCURRENCY`] at a time with the hosts taking turns
/// ([`by_host_in_turn`]), all inside `budget`. Verdicts are gathered OUTSIDE
/// the timed future, so when the budget runs out the probes that already
/// answered are kept and only the unfinished ones are lost — throwing them
/// away would turn a 401 already seen into `Unverified`.
async fn probe_within<P, F>(
    budget: Duration,
    representatives: impl Future<Output = Vec<String>>,
    probe: P,
) -> HalfProbe
where
    P: Fn(String) -> F,
    F: Future<Output = Validity>,
{
    let mut finished = Vec::new();
    let mut found = None;
    let gather = async {
        let targets = by_host_in_turn(distinct(representatives.await));
        found = Some(targets.len());
        let mut verdicts = futures::stream::iter(targets)
            .map(&probe)
            .buffer_unordered(PROBE_CONCURRENCY);
        while let Some(verdict) = verdicts.next().await {
            finished.push(verdict);
        }
    };
    let expired = tokio::time::timeout(budget, gather).await.is_err();
    HalfProbe {
        finished,
        found,
        expired,
    }
}

/// Probe the git half: every distinct repo of an Argo CD `Application` under
/// a covered prefix, within [`HALF_PROBE_BUDGET`], then aggregate.
/// `(Validity, message)`.
pub async fn probe_git_half(
    client: &Client,
    normalized_prefixes: &[String],
    username: &str,
    password: &str,
) -> (Validity, String) {
    if normalized_prefixes.is_empty() {
        // Nothing is covered, so there is nothing to look up: no list.
        return (
            Validity::Unverified,
            git_half_message(Validity::Unverified, 0),
        );
    }
    let http = reqwest::Client::builder().timeout(PROBE_TIMEOUT).build();
    let half = probe_within(
        HALF_PROBE_BUDGET,
        representative_repos(client, normalized_prefixes),
        |repo| {
            let http = &http;
            async move {
                match http {
                    Ok(http) => probe_git(http, &repo, username, password).await,
                    Err(e) => {
                        debug!(%e, "reqwest client build failed; reporting Unverified");
                        Validity::Unverified
                    }
                }
            }
        },
    )
    .await;
    (half.verdict(), git_message(&half, HALF_PROBE_BUDGET))
}

/// Pure: what a half whose budget ran out did not get to. `noun` names a
/// representative, `list` the kind whose cluster-wide list finds them.
fn shortfall(half: &HalfProbe, budget: Duration, noun: &str, list: &str) -> String {
    let secs = budget.as_secs();
    match half.found {
        None => format!("the {secs}s probe budget ran out before the {list} list returned"),
        Some(found) => format!(
            "{} of {found} representative {noun} did not answer within the {secs}s probe budget",
            half.unanswered()
        ),
    }
}

/// Pure: the `GitValid` message for a half that ran under a budget. Inside
/// the budget it is [`git_half_message`] unchanged. When the budget ran out,
/// a concluded verdict keeps its wording (a `Valid` one notes what went
/// unprobed), and an inconclusive one says the BUDGET ran out — not
/// "restricted egress", not "nothing to probe", which are the two other
/// states an operator has to be able to tell apart from it.
fn git_message(half: &HalfProbe, budget: Duration) -> String {
    let verdict = half.verdict();
    let base = git_half_message(verdict, half.finished.len());
    if !half.expired {
        return base;
    }
    let shortfall = shortfall(half, budget, "repo(s)", "Argo CD Application");
    match verdict {
        Validity::Invalid => base,
        Validity::Valid => format!("{base}; {shortfall}"),
        Validity::Unverified => {
            format!("git validity unverified: {shortfall}; coverage gated by presence")
        }
    }
}

/// Pure: the `GitValid` condition message for a verdict. The two
/// `Unverified` messages are NOT interchangeable — they are the operator's
/// only way to tell "nothing to probe yet" (no Argo Application references
/// a covered prefix) from "probed and could not reach the host"
/// (restricted egress), and both are the normal steady state on a
/// network-less cluster.
fn git_half_message(verdict: Validity, probed: usize) -> String {
    match verdict {
        Validity::Valid => format!("git smart-HTTP reachable for {probed} representative repo(s)"),
        Validity::Invalid => "git host rejected the credential (HTTP 401/403)".to_string(),
        Validity::Unverified if probed == 0 => {
            "no Argo Application references a covered repoPrefix yet; coverage gated by presence"
                .to_string()
        }
        Validity::Unverified => {
            "git host unreachable (restricted egress); coverage gated by presence".to_string()
        }
    }
}

/// Probe the registry half: every distinct image of an AppRafter
/// `Application` under a covered host, within [`HALF_PROBE_BUDGET`], then
/// aggregate. `(Validity, message)`.
pub async fn probe_registry_half(
    client: &Client,
    host_prefixes: &[String],
    username: &str,
    password: &str,
) -> (Validity, String) {
    if host_prefixes.is_empty() {
        // Nothing is covered, so there is nothing to look up: no list.
        return (
            Validity::Unverified,
            registry_half_message(Validity::Unverified, 0),
        );
    }
    let oci = OciClient::new(probe_client_config());
    let half = probe_within(
        HALF_PROBE_BUDGET,
        representative_images(client, host_prefixes),
        |image| {
            let oci = &oci;
            async move { probe_registry(oci, &image, username, password).await }
        },
    )
    .await;
    (half.verdict(), registry_message(&half, HALF_PROBE_BUDGET))
}

/// Pure: the `RegistryValid` message for a half that ran under a budget —
/// the registry counterpart of [`git_message`].
fn registry_message(half: &HalfProbe, budget: Duration) -> String {
    let verdict = half.verdict();
    let base = registry_half_message(verdict, half.finished.len());
    if !half.expired {
        return base;
    }
    let shortfall = shortfall(half, budget, "image(s)", "Application");
    match verdict {
        Validity::Invalid => base,
        Validity::Valid => format!("{base}; {shortfall}"),
        Validity::Unverified => {
            format!("registry validity unverified: {shortfall}; coverage gated by presence")
        }
    }
}

/// Pure: the `RegistryValid` condition message for a verdict. Same
/// split as [`git_half_message`]: `Unverified` with `probed == 0` means
/// "no Application renders a covered image yet", `Unverified` after a
/// probe means the registry was unreachable.
fn registry_half_message(verdict: Validity, probed: usize) -> String {
    match verdict {
        Validity::Valid => {
            format!("registry token exchange succeeded for {probed} representative image(s)")
        }
        Validity::Invalid => "registry rejected the credential (auth failure)".to_string(),
        Validity::Unverified if probed == 0 => {
            "no Application renders an image under a covered host yet; coverage gated by presence"
                .to_string()
        }
        Validity::Unverified => {
            "registry unreachable (restricted egress); coverage gated by presence".to_string()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    // A `Client` aimed at a closed local port — see its definition for why
    // the rustls provider has to be installed first.
    use crate::tests::unreachable_client;
    use operator_core::{ApplicationBaseSpec, ApplicationEnvOverride, ApplicationSpec};

    #[test]
    fn info_refs_url_appends_service_and_trims_slash() {
        assert_eq!(
            git_info_refs_url("https://github.com/acme/landing"),
            "https://github.com/acme/landing/info/refs?service=git-upload-pack"
        );
        assert_eq!(
            git_info_refs_url("https://github.com/acme/landing/"),
            "https://github.com/acme/landing/info/refs?service=git-upload-pack"
        );
    }

    #[test]
    fn repo_url_match_is_path_boundary_aware() {
        let prefix = "https://github.com/acme";
        assert!(repo_url_matches_prefix(
            "https://github.com/acme/landing",
            prefix
        ));
        assert!(repo_url_matches_prefix("https://github.com/acme", prefix));
        assert!(repo_url_matches_prefix("https://github.com/acme/", prefix));
        // boundary: a sibling org sharing the prefix string must NOT match
        assert!(!repo_url_matches_prefix(
            "https://github.com/acme-evil/x",
            prefix
        ));
        assert!(!repo_url_matches_prefix(
            "https://github.com/other/x",
            prefix
        ));
    }

    #[test]
    fn image_match_is_path_boundary_aware() {
        let host = "ghcr.io/acme/";
        assert!(image_matches_host("ghcr.io/acme/landing:latest", host));
        assert!(image_matches_host("ghcr.io/acme", host)); // exact (rare)
        assert!(!image_matches_host("ghcr.io/acme-evil/x:1", host));
        assert!(!image_matches_host("docker.io/acme/x:1", host));
    }

    #[test]
    fn git_status_mapping_is_conservative() {
        assert_eq!(git_validity_from_status(200), Validity::Valid);
        assert_eq!(git_validity_from_status(204), Validity::Valid);
        assert_eq!(git_validity_from_status(401), Validity::Invalid);
        assert_eq!(git_validity_from_status(403), Validity::Invalid);
        // 404 (org prefix, no repo) and 5xx are NOT a credential verdict
        assert_eq!(git_validity_from_status(404), Validity::Unverified);
        assert_eq!(git_validity_from_status(500), Validity::Unverified);
    }

    #[test]
    fn aggregate_prefers_invalid_then_valid_then_unverified() {
        assert_eq!(aggregate(&[]), Validity::Unverified);
        assert_eq!(aggregate(&[Validity::Unverified]), Validity::Unverified);
        assert_eq!(
            aggregate(&[Validity::Valid, Validity::Unverified]),
            Validity::Valid
        );
        assert_eq!(
            aggregate(&[Validity::Valid, Validity::Invalid, Validity::Unverified]),
            Validity::Invalid
        );
    }

    /// An Argo CD `Application` may declare its repo either as a single
    /// `spec.source` or as a multi-`spec.sources` list; a representative
    /// repo hides in either, so BOTH shapes must be walked. Regression
    /// guard: an extractor that reads only `source` silently reports
    /// `Unverified` forever for every multi-source app.
    #[test]
    fn matching_repo_urls_walks_single_source_and_multi_sources() {
        let spec = serde_json::json!({
            "source": { "repoURL": "https://github.com/acme/landing" },
            "sources": [
                { "repoURL": "https://github.com/acme/api" },
                { "repoURL": "https://github.com/other/thing" },
            ]
        });
        assert_eq!(
            matching_repo_urls(Some(&spec), "https://github.com/acme"),
            vec![
                "https://github.com/acme/landing".to_string(),
                "https://github.com/acme/api".to_string(),
            ]
        );
    }

    /// Every level of the Argo spec is optional and untyped (`DynamicObject`),
    /// so a malformed entry must be SKIPPED, not abort the walk: a
    /// `sources` element with no `repoURL` (or a null/non-string one) sits
    /// happily next to the real representative, and dropping the rest of the
    /// list on hitting it would silently make the half `Unverified`.
    #[test]
    fn matching_repo_urls_skips_malformed_entries_without_aborting_the_walk() {
        assert!(matching_repo_urls(None, "https://github.com/acme").is_empty());
        let no_source = serde_json::json!({ "destination": { "namespace": "x" } });
        assert!(matching_repo_urls(Some(&no_source), "https://github.com/acme").is_empty());
        let junk_then_good = serde_json::json!({
            "source": { "repoURL": 42 },
            "sources": [
                { "path": "." },
                { "repoURL": null },
                { "repoURL": "https://github.com/acme/api" },
            ]
        });
        assert_eq!(
            matching_repo_urls(Some(&junk_then_good), "https://github.com/acme"),
            vec!["https://github.com/acme/api".to_string()]
        );
    }

    /// A per-environment `image` override can point at a covered registry
    /// while `base.image` does not (and vice versa), so both are candidate
    /// representatives. Pins that the environment map is walked and that the
    /// host filter is applied to each candidate independently.
    #[test]
    fn matching_images_walks_base_and_environment_overrides() {
        let app = Application::new(
            "landing",
            ApplicationSpec {
                base: Some(ApplicationBaseSpec {
                    image: Some("docker.io/library/nginx:1".into()),
                    ..ApplicationBaseSpec::default()
                }),
                environments: Some(std::collections::BTreeMap::from([
                    (
                        "prod".to_string(),
                        ApplicationEnvOverride {
                            image: Some("ghcr.io/acme/landing:v2".into()),
                            ..ApplicationEnvOverride::default()
                        },
                    ),
                    (
                        "stage".to_string(),
                        ApplicationEnvOverride::default(), // no image override
                    ),
                ])),
                environment: None,
            },
        );
        // base is on docker.io → not covered; only the prod override is.
        assert_eq!(
            matching_images(&app, "ghcr.io/acme/"),
            vec!["ghcr.io/acme/landing:v2".to_string()]
        );
        // …and the base IS returned when the prefix covers it.
        assert_eq!(
            matching_images(&app, "docker.io/library/"),
            vec!["docker.io/library/nginx:1".to_string()]
        );
    }

    /// An Application whose images all live OUTSIDE the covered host
    /// contributes no representative — probing it would exercise a
    /// credential the SourceCredential does not claim to cover. Same for an
    /// Application with no image at all; both leave the half `Unverified`
    /// (nothing to probe), never `Invalid`.
    #[test]
    fn matching_images_returns_nothing_when_no_image_is_covered() {
        let elsewhere = Application::new(
            "elsewhere",
            ApplicationSpec {
                base: Some(ApplicationBaseSpec {
                    image: Some("docker.io/library/nginx:1".into()),
                    ..ApplicationBaseSpec::default()
                }),
                environments: Some(std::collections::BTreeMap::from([(
                    "prod".to_string(),
                    ApplicationEnvOverride {
                        image: Some("quay.io/acme/api:1".into()),
                        ..ApplicationEnvOverride::default()
                    },
                )])),
                environment: None,
            },
        );
        assert!(matching_images(&elsewhere, "ghcr.io/acme/").is_empty());
        let imageless = Application::new("empty", ApplicationSpec::default());
        assert!(matching_images(&imageless, "ghcr.io/acme/").is_empty());
    }

    /// The two `Unverified` git messages are the operator's only way to tell
    /// "no application references a covered prefix yet" from "probed and the
    /// host was unreachable" — both are normal on a network-less cluster, so
    /// they must not collapse into one string.
    #[test]
    fn git_half_message_distinguishes_nothing_probed_from_unreachable() {
        let nothing = git_half_message(Validity::Unverified, 0);
        let unreachable = git_half_message(Validity::Unverified, 2);
        assert_ne!(nothing, unreachable);
        assert!(nothing.contains("no Argo Application references"));
        assert!(unreachable.contains("unreachable"));
        // The Valid message reports how many representatives were probed.
        assert!(git_half_message(Validity::Valid, 3).contains('3'));
        assert!(git_half_message(Validity::Invalid, 1).contains("401/403"));
    }

    /// Registry half: same `Unverified` split as the git half.
    #[test]
    fn registry_half_message_distinguishes_nothing_probed_from_unreachable() {
        let nothing = registry_half_message(Validity::Unverified, 0);
        let unreachable = registry_half_message(Validity::Unverified, 2);
        assert_ne!(nothing, unreachable);
        assert!(nothing.contains("no Application renders an image"));
        assert!(unreachable.contains("unreachable"));
        assert!(registry_half_message(Validity::Valid, 4).contains('4'));
        assert!(registry_half_message(Validity::Invalid, 1).contains("auth failure"));
    }

    /// Only an explicit auth rejection may condemn the credential. A 5xx, a
    /// malformed manifest or any transport failure is inconclusive — mapping
    /// one of those to `Invalid` would make a blocked egress look like a
    /// revoked PAT, which is exactly what this controller must never do.
    #[test]
    fn registry_error_maps_only_auth_failures_to_invalid() {
        use oci_client::errors::OciDistributionError as E;
        assert_eq!(
            registry_validity_from_error(&E::AuthenticationFailure {
                status: 401,
                reason: "bad token".into(),
            }),
            Validity::Invalid
        );
        assert_eq!(
            registry_validity_from_error(&E::UnauthorizedError {
                url: "https://ghcr.io/v2/acme/landing/tags/list".into()
            }),
            Validity::Invalid
        );
        assert_eq!(
            registry_validity_from_error(&E::ServerError {
                code: 503,
                url: "https://ghcr.io/v2/".into(),
                message: "unavailable".into()
            }),
            Validity::Unverified
        );
        assert_eq!(
            registry_validity_from_error(&E::RegistryNoDigestError),
            Validity::Unverified
        );
        assert_eq!(
            registry_validity_from_error(&E::GenericError(Some("dns failure".into()))),
            Validity::Unverified
        );
    }

    /// THE load-bearing safety property of this module: on a cluster the
    /// controller cannot reach, both halves must come back `Unverified`,
    /// never `Invalid`. `present` coverage is gated on the validity
    /// condition not being `False`, so a network fault reported as
    /// `AuthRejected` would fail every dependent Application on a
    /// restricted-egress cluster. Here the apiserver list itself fails, so
    /// no representative object is ever found and nothing is probed.
    #[tokio::test]
    async fn unreachable_cluster_leaves_both_halves_unverified() {
        let client = unreachable_client();
        let (verdict, message) = probe_git_half(
            &client,
            &["https://github.com/acme".to_string()],
            "git",
            "ghp_x",
        )
        .await;
        assert_eq!(verdict, Validity::Unverified);
        assert!(message.contains("no Argo Application references"));

        let (verdict, message) =
            probe_registry_half(&client, &["ghcr.io/acme/".to_string()], "git", "ghp_x").await;
        assert_eq!(verdict, Validity::Unverified);
        assert!(message.contains("no Application renders an image"));
    }

    /// A half whose coverage list is empty probes nothing at all — the loop
    /// never touches the cluster — and still reports `Unverified` with the
    /// "nothing to probe" message rather than a verdict it did not earn.
    #[tokio::test]
    async fn empty_coverage_probes_nothing_and_stays_unverified() {
        let client = unreachable_client();
        assert_eq!(
            probe_git_half(&client, &[], "git", "ghp_x").await.0,
            Validity::Unverified
        );
        assert_eq!(
            probe_registry_half(&client, &[], "git", "ghp_x").await.0,
            Validity::Unverified
        );
    }

    // -----------------------------------------------------------------
    // Live probes against loopback
    //
    // The mapping functions above are pure, but the property that matters —
    // a blocked egress must never be reported as a rejected credential —
    // only exists once a real HTTP round trip is involved. These point the
    // probe at an ephemeral loopback port: nothing leaves the machine, and
    // "the host said 401" and "nothing answered" are genuinely different
    // events rather than two branches of a match.
    // -----------------------------------------------------------------

    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    use crate::tests::{list_of, scripted_apiserver, Call};

    /// A loopback HTTP/1.1 responder that answers every request with
    /// `status_line`. Returns its base URL and the task serving it.
    async fn local_host(status_line: &'static str) -> (String, tokio::task::JoinHandle<()>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind a loopback port");
        let addr = listener.local_addr().expect("loopback address");
        let serving = tokio::spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                let mut buf = [0u8; 4096];
                let _ = sock.read(&mut buf).await;
                let _ = sock
                    .write_all(
                        format!("HTTP/1.1 {status_line}\r\ncontent-length: 0\r\nconnection: close\r\n\r\n")
                            .as_bytes(),
                    )
                    .await;
                let _ = sock.shutdown().await;
            }
        });
        (format!("http://{addr}"), serving)
    }

    /// An address nothing is listening on — a bound port released before it
    /// is used, so a connection there is refused rather than hanging.
    async fn dead_address() -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind a loopback port");
        let addr = listener.local_addr().expect("loopback address");
        drop(listener);
        addr.to_string()
    }

    /// A `Client` whose Argo CD `Application` list holds one app per
    /// `repo_urls`, and whose AppRafter `Application` list holds one app per
    /// `images`.
    fn apps_client(repo_urls: Vec<String>, images: Vec<String>) -> kube::Client {
        let argo: Vec<serde_json::Value> = repo_urls
            .iter()
            .enumerate()
            .map(|(i, url)| {
                serde_json::json!({
                    "apiVersion": "argoproj.io/v1alpha1",
                    "kind": "Application",
                    "metadata": { "name": format!("argo-{i}"), "namespace": "argocd" },
                    "spec": { "source": { "repoURL": url } },
                })
            })
            .collect();
        let apprafter: Vec<serde_json::Value> = images
            .iter()
            .enumerate()
            .map(|(i, image)| {
                serde_json::json!({
                    "apiVersion": "apprafter.io/v1alpha1",
                    "kind": "Application",
                    "metadata": { "name": format!("app-{i}"), "namespace": "landing" },
                    "spec": { "base": { "image": image } },
                })
            })
            .collect();
        let (client, _log) = scripted_apiserver(move |call: &Call| {
            if call.uri.contains("argoproj.io/v1alpha1/applications") {
                return list_of("argoproj.io/v1alpha1", "ApplicationList", argo.clone());
            }
            if call.uri.contains("apprafter.io/v1alpha1/applications") {
                return list_of(
                    "apprafter.io/v1alpha1",
                    "ApplicationList",
                    apprafter.clone(),
                );
            }
            (200, serde_json::Value::Null)
        });
        client
    }

    /// An explicit auth rejection from the git host is the ONE thing that
    /// condemns the credential. The representative repo comes from a live
    /// Argo `Application`, is probed over real HTTP, and the 401 has to make
    /// it all the way into the half verdict.
    #[tokio::test]
    async fn a_git_host_that_rejects_the_credential_makes_the_half_invalid() {
        let (base, serving) = local_host("401 Unauthorized").await;
        let client = apps_client(vec![format!("{base}/acme/landing")], vec![]);

        let (verdict, message) =
            probe_git_half(&client, &[format!("{base}/acme")], "acme-bot", "ghp_x").await;
        serving.abort();

        assert_eq!(verdict, Validity::Invalid);
        assert!(message.contains("401/403"), "{message}");
    }

    /// A clean 200 makes the half `Valid` and the message reports how many
    /// representatives were actually probed — the number is what tells an
    /// operator the verdict came from somewhere real rather than from an
    /// empty coverage list.
    #[tokio::test]
    async fn a_reachable_git_host_makes_the_half_valid_and_counts_what_it_probed() {
        let (base, serving) = local_host("200 OK").await;
        let client = apps_client(
            vec![
                format!("{base}/acme/landing"),
                format!("{base}/acme/api"),
                // …and one outside the covered prefix, which must NOT be probed.
                format!("{base}/other/thing"),
            ],
            vec![],
        );

        let (verdict, message) =
            probe_git_half(&client, &[format!("{base}/acme")], "acme-bot", "ghp_x").await;
        serving.abort();

        assert_eq!(verdict, Validity::Valid);
        assert!(
            message.contains("2 representative"),
            "only the two covered repos may be probed: {message}"
        );
    }

    /// THE safety property, end to end over a real socket: a host that
    /// cannot be reached leaves the half `Unverified`, and says so with the
    /// "unreachable" wording rather than the "nothing to probe" one. Mapping
    /// a refused connection to `Invalid` would fail every application whose
    /// coverage gate reads this condition the moment egress is restricted.
    #[tokio::test]
    async fn a_git_host_that_cannot_be_reached_is_unverified_not_invalid() {
        let dead = dead_address().await;
        let client = apps_client(vec![format!("http://{dead}/acme/landing")], vec![]);

        let (verdict, message) = probe_git_half(
            &client,
            &[format!("http://{dead}/acme")],
            "acme-bot",
            "ghp_x",
        )
        .await;

        assert_eq!(verdict, Validity::Unverified);
        assert!(
            message.contains("unreachable"),
            "a probed-but-unreachable host must not read as 'nothing to probe': {message}"
        );
    }

    /// The same for the registry half. `oci-distribution` fails the token
    /// exchange against a dead loopback address with a transport error, and
    /// a transport error is not a credential verdict.
    #[tokio::test]
    async fn a_registry_that_cannot_be_reached_is_unverified_not_invalid() {
        let dead = dead_address().await;
        let client = apps_client(vec![], vec![format!("{dead}/acme/landing:v1")]);

        let (verdict, message) =
            probe_registry_half(&client, &[format!("{dead}/acme")], "acme-bot", "ghp_x").await;

        assert_eq!(verdict, Validity::Unverified);
        assert!(
            message.contains("unreachable"),
            "a probed-but-unreachable registry must not read as 'nothing to probe': {message}"
        );
    }

    /// A cluster full of applications that reference NOTHING the credential
    /// covers must probe nothing at all — and say "no application references
    /// a covered prefix", not "unreachable". Probing an uncovered repo would
    /// test a credential this SourceCredential never claimed, and the two
    /// messages are the operator's only way to tell the states apart.
    #[tokio::test]
    async fn applications_outside_the_coverage_are_not_probed_at_all() {
        let dead = dead_address().await;
        let client = apps_client(
            vec![format!("http://{dead}/other/thing")],
            vec![format!("{dead}/other/thing:v1")],
        );

        let (verdict, message) = probe_git_half(
            &client,
            &[format!("http://{dead}/acme")],
            "acme-bot",
            "ghp_x",
        )
        .await;
        assert_eq!(verdict, Validity::Unverified);
        assert!(
            message.contains("no Argo Application references"),
            "{message}"
        );

        let (verdict, message) =
            probe_registry_half(&client, &[format!("{dead}/acme")], "acme-bot", "ghp_x").await;
        assert_eq!(verdict, Validity::Unverified);
        assert!(
            message.contains("no Application renders an image"),
            "{message}"
        );
    }

    /// A registry that completes the TCP handshake and then never says a word
    /// (a wedged registry, a proxy that swallows the request) must be cut by
    /// the probe client's own transport timeouts. `ClientConfig::default()`
    /// sets none and reqwest defaults to none, so before this the silent
    /// registry held every probe for the whole outer `PROBE_TIMEOUT`.
    #[tokio::test(start_paused = true)]
    async fn a_registry_that_never_answers_is_cut_by_the_transport_timeouts() {
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
        // Bound and never accepted: the kernel completes the handshake into
        // the backlog, and nothing ever writes back.
        let silent = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind a loopback port");
        let addr = silent.local_addr().expect("loopback address");

        let started = tokio::time::Instant::now();
        let verdict = probe_registry(
            &OciClient::new(probe_client_config()),
            &format!("{addr}/acme/landing:v1"),
            "acme-bot",
            "ghp_x",
        )
        .await;
        let took = started.elapsed();
        drop(silent);

        assert_eq!(verdict, Validity::Unverified);
        assert!(
            took < PROBE_TIMEOUT,
            "a silent registry held the probe for {took:?}: the client's transport timeouts are not applied"
        );
    }

    // -----------------------------------------------------------------
    // The half budget
    //
    // The reconcile writes its status AFTER both halves, so a half that
    // never ends is a credential whose status never moves. These hold each
    // half — the cluster-wide list that finds the representatives and every
    // probe of them — to one budget, measured on a paused clock: the 10s
    // per-probe timeouts and the budget elapse instantly, and `elapsed()` is
    // exact.
    // -----------------------------------------------------------------

    /// A host that completes the TCP handshake and then never says a word:
    /// bound and never accepted, so the kernel queues the connection in the
    /// backlog and nothing ever writes back.
    async fn silent_host() -> (tokio::net::TcpListener, String) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind a loopback port");
        let addr = listener.local_addr().expect("loopback address").to_string();
        (listener, addr)
    }

    /// Forty covered repos on a git host that never answers. Sequentially,
    /// at 10s each, that was 400s; the half must end at its 30s budget, as
    /// `Unverified`, and say the budget ran out rather than blaming egress.
    #[tokio::test(start_paused = true)]
    async fn git_hosts_that_never_answer_end_at_the_half_budget_as_unverified() {
        let (silent, addr) = silent_host().await;
        let repos = (0..40)
            .map(|i| format!("http://{addr}/acme/repo-{i}"))
            .collect();
        let client = apps_client(repos, vec![]);

        let started = tokio::time::Instant::now();
        let (verdict, message) = tokio::time::timeout(
            Duration::from_secs(120),
            probe_git_half(
                &client,
                &[format!("http://{addr}/acme")],
                "acme-bot",
                "ghp_x",
            ),
        )
        .await
        .expect("the git half must end on its own budget");
        let took = started.elapsed();
        drop(silent);

        assert_eq!(verdict, Validity::Unverified);
        assert!(took <= Duration::from_secs(30), "the git half ran {took:?}");
        assert!(
            message.contains("did not answer within the 30s probe budget"),
            "{message}"
        );
    }

    /// The registry half under the same silence: forty-eight covered images
    /// on a registry that never answers (3s each on oci-client 0.20 — one
    /// transport wait, so 12 waves x 4 exceed the 30s budget) end at the 30s
    /// budget as `Unverified`.
    #[tokio::test(start_paused = true)]
    async fn registries_that_never_answer_end_at_the_half_budget_as_unverified() {
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
        let (silent, addr) = silent_host().await;
        let images = (0..48).map(|i| format!("{addr}/acme/app-{i}:v1")).collect();
        let client = apps_client(vec![], images);

        let started = tokio::time::Instant::now();
        let (verdict, message) = tokio::time::timeout(
            Duration::from_secs(120),
            probe_registry_half(&client, &[format!("{addr}/acme/")], "acme-bot", "ghp_x"),
        )
        .await
        .expect("the registry half must end on its own budget");
        let took = started.elapsed();
        drop(silent);

        assert_eq!(verdict, Validity::Unverified);
        assert!(
            took <= Duration::from_secs(30),
            "the registry half ran {took:?}"
        );
        assert!(
            message.contains("did not answer within the 30s probe budget"),
            "{message}"
        );
    }

    /// The cluster-wide list that finds the representatives is INSIDE the
    /// budget. An apiserver that accepts the LIST and never answers used to
    /// hold the half for as long as the client's 295s read timeout; now the
    /// half ends at exactly its budget, `Unverified`, and says the list never
    /// came back.
    #[tokio::test(start_paused = true)]
    async fn a_representative_list_that_never_returns_ends_at_the_half_budget() {
        let client = operator_core::testing::stalled_client();

        let started = tokio::time::Instant::now();
        let (verdict, message) = tokio::time::timeout(
            Duration::from_secs(120),
            probe_git_half(
                &client,
                &["https://github.com/acme".to_string()],
                "git",
                "ghp_x",
            ),
        )
        .await
        .expect("the git half must end on its own budget");
        assert_eq!(started.elapsed(), Duration::from_secs(30));
        assert_eq!(verdict, Validity::Unverified);
        assert!(
            message.contains("before the Argo CD Application list returned"),
            "{message}"
        );

        let started = tokio::time::Instant::now();
        let (verdict, message) = tokio::time::timeout(
            Duration::from_secs(120),
            probe_registry_half(&client, &["ghcr.io/acme/".to_string()], "git", "ghp_x"),
        )
        .await
        .expect("the registry half must end on its own budget");
        assert_eq!(started.elapsed(), Duration::from_secs(30));
        assert_eq!(verdict, Validity::Unverified);
        assert!(
            message.contains("before the Application list returned"),
            "{message}"
        );
    }

    /// End to end over real sockets: a 403 from one repo, then forty repos on
    /// a host that never answers. The budget runs out with most of them
    /// unprobed, and the rejection already seen must still make the half
    /// `Invalid` — a budget that discarded finished probes would report a
    /// revoked PAT as merely unverified, and the coverage gate accepts that.
    /// (The paused clock advances only when no task can run and no I/O is
    /// ready; the server task's loopback write makes the 403 readable at once,
    /// so it is read before any timer fires.)
    #[tokio::test(start_paused = true)]
    async fn a_rejection_seen_before_the_budget_ran_out_still_makes_the_half_invalid() {
        let (base, serving) = local_host("403 Forbidden").await;
        let (silent, addr) = silent_host().await;
        let mut repos: Vec<String> = (0..40)
            .map(|i| format!("http://{addr}/acme/repo-{i}"))
            .collect();
        repos.insert(0, format!("{base}/acme/landing"));
        let client = apps_client(repos, vec![]);

        let (verdict, message) = probe_git_half(
            &client,
            &[format!("{base}/acme"), format!("http://{addr}/acme")],
            "acme-bot",
            "ghp_x",
        )
        .await;
        serving.abort();
        drop(silent);

        assert_eq!(verdict, Validity::Invalid, "{message}");
        assert!(message.contains("401/403"), "{message}");
    }

    // ---- probe_within, driven by pure futures on a paused clock ----

    const BUDGET: Duration = Duration::from_secs(30);

    fn targets(names: &[&str]) -> Vec<String> {
        names.iter().map(|n| n.to_string()).collect()
    }

    /// Probes that never answer end at exactly the budget, with nothing
    /// concluded — `Unverified`, and `expired` so the message can say why.
    #[tokio::test(start_paused = true)]
    async fn probes_that_never_answer_end_at_exactly_the_budget() {
        let started = tokio::time::Instant::now();
        // Bounded from outside as well, so a collector that ignores its
        // budget fails here instead of hanging the test.
        let half = tokio::time::timeout(
            BUDGET * 4,
            probe_within(BUDGET, async { targets(&["a", "b"]) }, |_target| {
                std::future::pending::<Validity>()
            }),
        )
        .await
        .expect("the budget must end probes that never answer");

        assert_eq!(started.elapsed(), BUDGET);
        assert!(half.expired);
        assert_eq!(half.found, Some(2));
        assert!(half.finished.is_empty());
        assert_eq!(half.unanswered(), 2);
        assert_eq!(half.verdict(), Validity::Unverified);
    }

    /// THE property the budget must not break: a rejection that arrived
    /// before the budget ran out still condemns the credential, even though
    /// other probes were cut off — including one that would have said `Valid`.
    #[tokio::test(start_paused = true)]
    async fn a_rejection_seen_before_the_budget_ran_out_is_kept() {
        let half = probe_within(
            BUDGET,
            async { targets(&["rejects", "silent", "valid-too-late"]) },
            |target| async move {
                match target.as_str() {
                    "rejects" => {
                        tokio::time::sleep(Duration::from_secs(1)).await;
                        Validity::Invalid
                    }
                    "valid-too-late" => {
                        tokio::time::sleep(BUDGET * 2).await;
                        Validity::Valid
                    }
                    _ => std::future::pending::<Validity>().await,
                }
            },
        )
        .await;

        assert!(half.expired);
        assert_eq!(half.finished, vec![Validity::Invalid]);
        assert_eq!(half.unanswered(), 2);
        assert_eq!(half.verdict(), Validity::Invalid);
    }

    /// One repo named by several applications (or matched by two overlapping
    /// prefixes) is ONE probe: the answer cannot differ, and each repeat used
    /// to cost a full probe of the budget.
    #[tokio::test(start_paused = true)]
    async fn a_representative_named_many_times_is_probed_once() {
        let probed = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let half = probe_within(
            BUDGET,
            async { targets(&["a", "b", "a", "a", "b"]) },
            |target| {
                let probed = probed.clone();
                async move {
                    probed.lock().expect("probe log").push(target);
                    Validity::Valid
                }
            },
        )
        .await;

        let mut seen = probed.lock().expect("probe log").clone();
        seen.sort();
        assert_eq!(seen, targets(&["a", "b"]));
        assert_eq!(half.found, Some(2));
        assert!(!half.expired);
    }

    /// At most `PROBE_CONCURRENCY` probes are in flight at once, and they DO
    /// overlap: ten 1s probes take ceil(10 / 4) = 3s, not 10s.
    #[tokio::test(start_paused = true)]
    async fn probes_run_concurrently_but_no_more_than_the_limit_at_once() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let in_flight = std::sync::Arc::new(AtomicUsize::new(0));
        let peak = std::sync::Arc::new(AtomicUsize::new(0));
        let names: Vec<String> = (0..10).map(|i| format!("repo-{i}")).collect();

        let started = tokio::time::Instant::now();
        let half = probe_within(BUDGET, async { names }, |_target| {
            let in_flight = in_flight.clone();
            let peak = peak.clone();
            async move {
                let now = in_flight.fetch_add(1, Ordering::SeqCst) + 1;
                peak.fetch_max(now, Ordering::SeqCst);
                tokio::time::sleep(Duration::from_secs(1)).await;
                in_flight.fetch_sub(1, Ordering::SeqCst);
                Validity::Valid
            }
        })
        .await;

        assert_eq!(peak.load(Ordering::SeqCst), PROBE_CONCURRENCY);
        assert_eq!(half.finished.len(), 10);
        assert_eq!(started.elapsed(), Duration::from_secs(3));
    }

    /// The list that finds the representatives is part of the budget: one
    /// that never returns ends the half at the budget with nothing found.
    #[tokio::test(start_paused = true)]
    async fn a_list_that_never_returns_ends_at_the_budget_with_nothing_found() {
        let started = tokio::time::Instant::now();
        let half = tokio::time::timeout(
            BUDGET * 4,
            probe_within(
                BUDGET,
                std::future::pending::<Vec<String>>(),
                |_target| async { Validity::Valid },
            ),
        )
        .await
        .expect("the budget must cover the list that finds the representatives");

        assert_eq!(started.elapsed(), BUDGET);
        assert!(half.expired);
        assert_eq!(half.found, None);
        assert_eq!(half.verdict(), Validity::Unverified);
    }

    /// The messages for a half whose budget ran out. An inconclusive one says
    /// the BUDGET ran out — never "restricted egress" or "nothing to probe",
    /// the two other `Unverified` states an operator must tell it apart from.
    /// A concluded one keeps its verdict's wording.
    #[test]
    fn an_expired_budget_says_so_instead_of_blaming_egress_or_an_empty_cluster() {
        let cut = HalfProbe {
            finished: vec![Validity::Unverified],
            found: Some(5),
            expired: true,
        };
        let git = git_message(&cut, BUDGET);
        assert!(
            git.contains(
                "4 of 5 representative repo(s) did not answer within the 30s probe budget"
            ),
            "{git}"
        );
        assert!(!git.contains("restricted egress"), "{git}");
        assert!(!git.contains("no Argo Application references"), "{git}");
        let registry = registry_message(&cut, BUDGET);
        assert!(
            registry.contains(
                "4 of 5 representative image(s) did not answer within the 30s probe budget"
            ),
            "{registry}"
        );
        assert!(!registry.contains("restricted egress"), "{registry}");

        let listless = HalfProbe {
            finished: vec![],
            found: None,
            expired: true,
        };
        assert!(git_message(&listless, BUDGET)
            .contains("the 30s probe budget ran out before the Argo CD Application list returned"));
        assert!(registry_message(&listless, BUDGET)
            .contains("the 30s probe budget ran out before the Application list returned"));

        let rejected = HalfProbe {
            finished: vec![Validity::Invalid],
            found: Some(3),
            expired: true,
        };
        assert_eq!(
            git_message(&rejected, BUDGET),
            git_half_message(Validity::Invalid, 1)
        );
        let partly_valid = HalfProbe {
            finished: vec![Validity::Valid],
            found: Some(3),
            expired: true,
        };
        let message = git_message(&partly_valid, BUDGET);
        assert!(
            message.contains("reachable for 1 representative repo(s)"),
            "{message}"
        );
        assert!(
            message.contains("2 of 3 representative repo(s) did not answer"),
            "{message}"
        );
    }

    /// Inside the budget nothing changes: the message is exactly the one the
    /// unbudgeted probe produced.
    #[test]
    fn a_half_that_finished_in_time_keeps_its_unbudgeted_message() {
        let done = HalfProbe {
            finished: vec![Validity::Unverified, Validity::Unverified],
            found: Some(2),
            expired: false,
        };
        assert_eq!(
            git_message(&done, BUDGET),
            git_half_message(Validity::Unverified, 2)
        );
        assert_eq!(
            registry_message(&done, BUDGET),
            registry_half_message(Validity::Unverified, 2)
        );
        let nothing = HalfProbe {
            finished: vec![],
            found: Some(0),
            expired: false,
        };
        assert_eq!(
            git_message(&nothing, BUDGET),
            git_half_message(Validity::Unverified, 0)
        );
    }

    #[test]
    fn distinct_keeps_the_first_of_each_in_order() {
        assert_eq!(
            distinct(targets(&["b", "a", "b", "c", "a"])),
            targets(&["b", "a", "c"])
        );
        assert!(distinct(Vec::new()).is_empty());
    }

    /// A silent host listed first must not starve the others. Ten
    /// representatives on a host that never answers come before one on a host
    /// that rejects the credential. In list order the first
    /// `PROBE_CONCURRENCY` slots all went to the silent host and stayed there
    /// until the budget ran out, so the rejection was never asked for — on
    /// every pass, and `Unverified` passes the `present` gate. With the hosts
    /// taking turns the rejecting host is asked in the first wave.
    #[tokio::test(start_paused = true)]
    async fn a_silent_host_listed_first_does_not_starve_a_rejecting_one() {
        let mut names: Vec<String> = (0..10)
            .map(|i| format!("https://silent.example/acme/repo-{i}"))
            .collect();
        names.push("https://rejects.example/acme/landing".to_string());

        let half = probe_within(BUDGET, async { names }, |target| async move {
            if target.starts_with("https://rejects.example/") {
                Validity::Invalid
            } else {
                std::future::pending::<Validity>().await
            }
        })
        .await;

        assert!(half.expired);
        assert_eq!(half.finished, vec![Validity::Invalid]);
        assert_eq!(half.verdict(), Validity::Invalid);
    }

    #[test]
    fn hosts_take_turns_and_each_keeps_its_own_order() {
        assert_eq!(
            by_host_in_turn(targets(&[
                "https://github.com/acme/a",
                "https://github.com/acme/b",
                "https://github.com/acme/c",
                "https://gitlab.com/acme/a",
                "http://127.0.0.1:8080/acme/a",
                "https://gitlab.com/acme/b",
            ])),
            targets(&[
                "https://github.com/acme/a",
                "https://gitlab.com/acme/a",
                "http://127.0.0.1:8080/acme/a",
                "https://github.com/acme/b",
                "https://gitlab.com/acme/b",
                "https://github.com/acme/c",
            ])
        );
        assert_eq!(
            by_host_in_turn(targets(&[
                "ghcr.io/acme/a:v1",
                "ghcr.io/acme/b:v1",
                "quay.io/acme/a:v1",
            ])),
            targets(&[
                "ghcr.io/acme/a:v1",
                "quay.io/acme/a:v1",
                "ghcr.io/acme/b:v1"
            ])
        );
        assert_eq!(host_of("https://github.com/acme/landing"), "github.com");
        assert_eq!(host_of("http://127.0.0.1:8080/acme/a"), "127.0.0.1:8080");
        assert_eq!(host_of("ghcr.io/acme/app:v1"), "ghcr.io");
        assert!(by_host_in_turn(Vec::new()).is_empty());
    }

    #[test]
    fn condition_parts_map_each_variant() {
        assert_eq!(
            Validity::Valid.condition_parts(),
            ("True", REASON_REACHABLE)
        );
        assert_eq!(
            Validity::Invalid.condition_parts(),
            ("False", REASON_AUTH_REJECTED)
        );
        assert_eq!(
            Validity::Unverified.condition_parts(),
            ("Unknown", REASON_UNVERIFIED)
        );
    }
}
