// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! npm-style "newer CLI available" check. Track B.1.79.
//!
//! Runs before every command that reaches beyond this machine
//! ([`crate::startup`]); never for `--help`, `--version` or a
//! local-only command such as `completion`. Caches the
//! latest-release lookup in `~/.cache/apprafter/version-
//! check.json` with a 6-hour TTL — busy operators don't pay
//! for a GitHub API round-trip on every shell command. The
//! warning prints once per shell session (cache hit on
//! subsequent calls).
//!
//! Every monorepo stream (`v0.*`, `platform-stack/v*`, `operator/v*`,
//! `apprafter-backup/v*`, `argocd-cue-cmp/v*`, `desktop/v*`, `landing-v*`)
//! shares GitHub Releases, so `/releases/latest` is short-circuited by
//! non-CLI tags. Walk `/releases?per_page=100&page=N` newest-first across
//! pages (bounded at `MAX_RELEASE_PAGES`) until a canonical non-draft CLI
//! semver tag (`X.Y.Z[-prerelease]`) matches, so bursts of desktop or chart
//! releases can never push the CLI out of a fixed 30-release window.
//!
//! 2.23a/b: the same endpoint was still in the printed banner, which
//! sent a reader to a page that redirects by the same broken rule the
//! fetch above works around — usually to a chart release. The notice now
//! points at `apprafter.dev/download`, which resolves the CLI series and
//! carries the verifying installer.
//!
//! TTL also dropped from 24h → 6h: the project is in active
//! daily development, so a 6h dial keeps operators current
//! without paying the GitHub API on every command.
//!
//! Failures (network down, GitHub rate-limited, malformed
//! response, parse error) are swallowed silently — version
//! check is a courtesy banner, not an operational
//! prerequisite. Logging at `debug` level surfaces what went
//! wrong via `RUST_LOG=apprafter=debug`.

use std::fs;
use std::path::PathBuf;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use tracing::debug;

const RELEASES_PAGE_SIZE: usize = 100;
const MAX_RELEASE_PAGES: usize = 20;
const CACHE_TTL: Duration = Duration::from_secs(6 * 60 * 60);
const HTTP_TIMEOUT: Duration = Duration::from_secs(3);

fn releases_page_url(page: usize) -> String {
    format!(
        "https://api.github.com/repos/apprafter/apprafter/releases?per_page={RELEASES_PAGE_SIZE}&page={page}"
    )
}

#[derive(Debug, Serialize, Deserialize)]
struct CachedCheck {
    latest_tag: String,
    fetched_at_secs: u64,
}

/// Check for a newer published CLI version and print a warning
/// line to stderr if one exists. Best-effort — failures
/// swallowed silently (logged at debug level).
pub fn maybe_warn_about_newer_version() {
    if let Some(line) = upgrade_notice(env!("CARGO_PKG_VERSION"), resolve_latest_tag().as_deref()) {
        eprintln!("{line}");
    }
}

/// The upgrade line for `(current, latest)`, or `None` when there is nothing
/// to say.
///
/// Split out from the printing so the DECISION can be tested. Fail-quiet is
/// the rule here — an unknown latest, an equal one, or an older one all mean
/// silence, because a version notice that fires wrongly is a notice people
/// learn to ignore, and this one prints before every command.
fn upgrade_notice(current: &str, latest: Option<&str>) -> Option<String> {
    let latest = latest?;
    newer_than(latest, current).then(|| {
        format!(
            "apprafter {latest} is available; you're on {current}. \
             Upgrade: https://apprafter.dev/download/"
        )
    })
}

fn resolve_latest_tag() -> Option<String> {
    let path = cache_path();
    resolve_latest_tag_with(
        || read_fresh_cache(&path),
        fetch_latest_tag,
        |entry| {
            let _ = write_cache(&cache_path(), entry);
        },
        now_secs,
    )
}

/// Seconds since the epoch, or 0 when the clock is before it.
fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// The cache-or-fetch decision, with every impure part injected.
///
/// # Why this seam exists
///
/// This function used to read a disk cache, call api.github.com and stamp
/// `SystemTime::now()` inline. That made its behaviour depend on the network
/// and on whatever ran before it — and it made the CODE COVERAGE OF THIS FILE
/// NON-REPRODUCIBLE: two consecutive measurement runs reported 93.31% and
/// 73.94% for it, with nothing changed in between. A coverage number that
/// moves on its own cannot be used as a gate, so the seam is not only about
/// testability.
///
/// The order matters and is asserted: a fresh cache must short-circuit
/// BEFORE the fetch, or every command pays a network round trip.
fn resolve_latest_tag_with(
    read_cache: impl FnOnce() -> Option<CachedCheck>,
    fetch: impl FnOnce() -> Result<String, String>,
    write: impl FnOnce(&CachedCheck),
    now: impl FnOnce() -> u64,
) -> Option<String> {
    if let Some(cached) = read_cache() {
        return Some(cached.latest_tag);
    }
    let fetched = match fetch() {
        Ok(tag) => tag,
        Err(e) => {
            debug!(error = %e, "version check fetch failed");
            return None;
        }
    };
    write(&CachedCheck {
        latest_tag: fetched.clone(),
        fetched_at_secs: now(),
    });
    Some(fetched)
}

fn fetch_latest_tag() -> Result<String, String> {
    let agent = ureq::AgentBuilder::new().timeout(HTTP_TIMEOUT).build();
    resolve_latest_tag_from_pages(|page| {
        let url = releases_page_url(page);
        agent
            .get(&url)
            .set("User-Agent", "apprafter-cli")
            .set("Accept", "application/vnd.github+json")
            .call()
            .map_err(|e| format!("HTTP: {e}"))?
            .into_json()
            .map_err(|e| format!("JSON: {e}"))
    })
}

fn resolve_latest_tag_from_pages<F>(mut fetch_page: F) -> Result<String, String>
where
    F: FnMut(usize) -> Result<serde_json::Value, String>,
{
    for page in 1..=MAX_RELEASE_PAGES {
        let body = fetch_page(page)?;
        let Some(arr) = body.as_array() else {
            return Err("unexpected /releases response shape (expected array)".into());
        };
        if let Some(tag) = pick_canonical_cli_tag(&body) {
            return Ok(tag);
        }
        if arr.len() < RELEASES_PAGE_SIZE {
            break;
        }
    }
    Err("no canonical CLI release tag found across published releases".into())
}

/// Pull the first canonical CLI tag from a `/releases` array.
/// GitHub returns releases newest-first, so walking in order
/// yields the latest CLI release.
///
/// "Canonical CLI tag" = non-draft `tag_name` whose stripped form
/// (leading `v` removed) parses as a `semver::Version`. The
/// monorepo's other tag series (`platform-stack/v*`,
/// `desktop/v*`, `landing-v*`, `argocd-cue-cmp/v*`) all fail this filter
/// because the prefix isn't strippable by `trim_start_matches`
/// and the resulting string isn't valid semver.
///
/// Pure fn — tests exercise every prefix permutation without
/// needing the network.
pub(crate) fn pick_canonical_cli_tag(releases: &serde_json::Value) -> Option<String> {
    let arr = releases.as_array()?;
    for release in arr {
        if release.get("draft").and_then(serde_json::Value::as_bool) == Some(true) {
            continue;
        }
        let tag = release
            .get("tag_name")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("");
        if let Some(stripped) = canonicalise_cli_tag(tag) {
            return Some(stripped);
        }
    }
    None
}

/// Strip a leading `v` from a tag and validate it as semver.
/// Returns `Some(stripped)` only for canonical CLI tags
/// (`v0.1.150` → `0.1.150`); returns `None` for prefixed tags
/// (`platform-stack/v0.1.38`, `landing-v0.1.0`,
/// `argocd-cue-cmp/v0.1.1`) and for non-semver garbage.
fn canonicalise_cli_tag(tag: &str) -> Option<String> {
    if tag.is_empty() {
        return None;
    }
    let stripped = tag.trim_start_matches('v').to_string();
    if semver::Version::parse(&stripped).is_ok() {
        Some(stripped)
    } else {
        None
    }
}

fn cache_path() -> PathBuf {
    let cache_dir = dirs::cache_dir().unwrap_or_else(|| PathBuf::from("."));
    cache_dir.join("apprafter").join("version-check.json")
}

fn read_fresh_cache(path: &std::path::Path) -> Option<CachedCheck> {
    let raw = fs::read_to_string(path).ok()?;
    let parsed: CachedCheck = serde_json::from_str(&raw).ok()?;
    // Defensive: a cached `latest_tag` that doesn't parse as
    // semver is leftover garbage from a prior version (e.g.
    // pre-walk-fix-#4 cache holding `platform-stack/v0.1.38`).
    // Treat it as a cache miss so the next fetch overwrites
    // the bad value with a canonical CLI tag.
    if semver::Version::parse(parsed.latest_tag.trim_start_matches('v')).is_err() {
        debug!(
            cached = %parsed.latest_tag,
            "ignoring non-semver cached tag — forcing fresh fetch"
        );
        return None;
    }
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    if now.saturating_sub(parsed.fetched_at_secs) > CACHE_TTL.as_secs() {
        return None;
    }
    Some(parsed)
}

fn write_cache(path: &std::path::Path, entry: &CachedCheck) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let body = serde_json::to_string(entry).map_err(std::io::Error::other)?;
    fs::write(path, body)
}

/// Semver-aware "is `candidate` > `current`?" comparison.
/// Tolerates `v` prefix on either side. Falls back to false
/// (no warning) on unparseable input — fail-quiet.
fn newer_than(candidate: &str, current: &str) -> bool {
    use semver::Version;
    let cand = Version::parse(candidate.trim_start_matches('v')).ok();
    let cur = Version::parse(current.trim_start_matches('v')).ok();
    matches!((cand, cur), (Some(c), Some(s)) if c > s)
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    // -----------------------------------------------------------------
    // The cache-or-fetch decision, with no network and no clock
    // -----------------------------------------------------------------

    #[test]
    fn a_fresh_cache_short_circuits_before_the_network() {
        // This is the property that keeps a version check off the critical
        // path of every command. If the fetch runs anyway, the cache is
        // decoration and each invocation pays a round trip to api.github.com.
        let fetched = Cell::new(false);
        let wrote = Cell::new(false);
        let got = super::resolve_latest_tag_with(
            || {
                Some(super::CachedCheck {
                    latest_tag: "v9.9.9".into(),
                    fetched_at_secs: 1,
                })
            },
            || {
                fetched.set(true);
                Ok("v1.0.0".into())
            },
            |_| wrote.set(true),
            || 42,
        );
        assert_eq!(got.as_deref(), Some("v9.9.9"));
        assert!(!fetched.get(), "a fresh cache must not trigger a fetch");
        assert!(!wrote.get(), "nothing to rewrite when the cache was used");
    }

    #[test]
    fn a_cache_miss_fetches_and_records_the_result_with_the_current_time() {
        let wrote: Cell<Option<(String, u64)>> = Cell::new(None);
        let got = super::resolve_latest_tag_with(
            || None,
            || Ok("v2.3.4".into()),
            |e| wrote.set(Some((e.latest_tag.clone(), e.fetched_at_secs))),
            || 1_700_000_000,
        );
        assert_eq!(got.as_deref(), Some("v2.3.4"));
        // The stamp is what makes the NEXT run's freshness check meaningful;
        // writing the tag without it would make every cache entry immortal or
        // instantly stale depending on the default.
        assert_eq!(wrote.take(), Some(("v2.3.4".to_string(), 1_700_000_000)));
    }

    #[test]
    fn a_failed_fetch_is_silent_and_writes_nothing() {
        // Fail-quiet: a version check that errors must not print, must not
        // poison the cache with a sentinel, and must not fail the command it
        // is running in front of.
        let wrote = Cell::new(false);
        let got = super::resolve_latest_tag_with(
            || None,
            || Err("HTTP: timed out".into()),
            |_| wrote.set(true),
            || 42,
        );
        assert_eq!(got, None);
        assert!(!wrote.get(), "a failed fetch must not be cached as success");
    }

    // -----------------------------------------------------------------
    // The notice itself
    // -----------------------------------------------------------------

    #[test]
    fn a_newer_release_produces_a_notice_naming_both_versions() {
        let line = super::upgrade_notice("0.2.58", Some("v0.3.0")).expect("a notice");
        assert!(
            line.contains("v0.3.0"),
            "names the available version: {line}"
        );
        assert!(line.contains("0.2.58"), "names the running version: {line}");
        assert!(
            line.contains("apprafter.dev/download"),
            "says where to go: {line}"
        );
        // NOT `/releases/latest`. This module's own header explains why
        // that endpoint is wrong for the API call; it is wrong for a
        // human too, and for the same reason — five tag series share it,
        // so the page it redirects to is usually a chart release. Fixing
        // the fetch in v0.1.151 and leaving the banner pointing there
        // fixed half the bug.
        assert!(
            !line.contains("releases/latest"),
            "must not send a reader to the endpoint this module exists to avoid: {line}"
        );
    }

    #[test]
    fn nothing_is_said_when_there_is_nothing_to_say() {
        // Same version, older version, and no known latest all mean silence.
        assert_eq!(super::upgrade_notice("0.2.58", Some("v0.2.58")), None);
        assert_eq!(super::upgrade_notice("0.2.58", Some("v0.2.57")), None);
        assert_eq!(super::upgrade_notice("0.2.58", None), None);
        // And an unparseable tag is silence rather than a notice about
        // garbage — `newer_than` is fail-quiet by design.
        assert_eq!(super::upgrade_notice("0.2.58", Some("not-a-version")), None);
    }

    use super::*;
    use serde_json::json;

    #[test]
    fn newer_than_strips_v_prefix() {
        assert!(newer_than("v0.1.135", "0.1.134"));
        assert!(newer_than("0.1.135", "v0.1.134"));
    }

    #[test]
    fn newer_than_returns_false_for_equal() {
        assert!(!newer_than("0.1.134", "0.1.134"));
    }

    #[test]
    fn newer_than_returns_false_for_older() {
        assert!(!newer_than("0.1.130", "0.1.134"));
    }

    #[test]
    fn newer_than_returns_false_for_garbage() {
        // Fail-quiet — don't warn the operator on a stale
        // cache OR malformed GitHub response.
        assert!(!newer_than("not-a-version", "0.1.134"));
        assert!(!newer_than("0.1.134", "garbage"));
    }

    #[test]
    fn canonicalise_cli_tag_strips_v_prefix_for_canonical_semver() {
        assert_eq!(
            canonicalise_cli_tag("v0.1.150"),
            Some("0.1.150".to_string())
        );
        assert_eq!(canonicalise_cli_tag("v1.0.0"), Some("1.0.0".to_string()));
        // Pre-release suffix is valid semver and a legitimate
        // CLI release shape.
        assert_eq!(
            canonicalise_cli_tag("v0.2.0-mvp"),
            Some("0.2.0-mvp".to_string())
        );
    }

    #[test]
    fn canonicalise_cli_tag_rejects_platform_stack_prefix() {
        // Load-bearing: this is the exact case that broke the
        // banner on the v0.1.149 walk — `releases/latest`
        // returned `platform-stack/v0.1.38` (chronologically
        // latest), and the trim_start_matches('v') strip
        // didn't touch it, so semver::parse failed silently
        // and the banner never showed.
        assert_eq!(canonicalise_cli_tag("platform-stack/v0.1.38"), None);
    }

    #[test]
    fn canonicalise_cli_tag_rejects_landing_prefix() {
        // `landing-v0.1.0` doesn't start with `v` so the
        // strip is a no-op; the whole string fails semver
        // parse.
        assert_eq!(canonicalise_cli_tag("landing-v0.1.0"), None);
    }

    #[test]
    fn canonicalise_cli_tag_rejects_argocd_cue_cmp_prefix() {
        assert_eq!(canonicalise_cli_tag("argocd-cue-cmp/v0.1.1"), None);
    }

    #[test]
    fn canonicalise_cli_tag_rejects_empty_and_garbage() {
        assert_eq!(canonicalise_cli_tag(""), None);
        assert_eq!(canonicalise_cli_tag("not-a-version"), None);
        // Defensive: a stripped tag that's still partial
        // semver (no patch component) is rejected.
        assert_eq!(canonicalise_cli_tag("v0.1"), None);
    }

    #[test]
    fn pick_canonical_cli_tag_skips_prefixed_tags() {
        // Real-world walk-fix #4 scenario: the most recent
        // releases are a mix of platform-stack, landing, and
        // CLI tags. The CLI tag must surface even when it's
        // not literally the newest entry in the list.
        let releases = json!([
            { "tag_name": "platform-stack/v0.1.41" },
            { "tag_name": "landing-v0.1.2" },
            { "tag_name": "v0.1.150" },
            { "tag_name": "v0.1.149" },
            { "tag_name": "argocd-cue-cmp/v0.1.1" }
        ]);
        assert_eq!(
            pick_canonical_cli_tag(&releases),
            Some("0.1.150".to_string())
        );
    }

    #[test]
    fn pick_canonical_cli_tag_returns_none_when_no_canonical_in_window() {
        // Pathological case: every recent release is a
        // platform-stack or landing tag (CLI hasn't shipped
        // anything new in a while). Resolver returns None,
        // banner stays silent — same as before fix, no
        // surprise.
        let releases = json!([
            { "tag_name": "platform-stack/v0.1.41" },
            { "tag_name": "landing-v0.1.2" }
        ]);
        assert_eq!(pick_canonical_cli_tag(&releases), None);
    }

    #[test]
    fn pick_canonical_cli_tag_handles_malformed_release_objects() {
        // Defensive: some releases may omit `tag_name`
        // entirely (corrupt CRs, partial publishes); the
        // walker just skips them and continues.
        let releases = json!([
            { "name": "no tag_name field" },
            { "tag_name": null },
            { "tag_name": "" },
            { "tag_name": "v0.1.150" }
        ]);
        assert_eq!(
            pick_canonical_cli_tag(&releases),
            Some("0.1.150".to_string())
        );
    }

    #[test]
    fn pick_canonical_cli_tag_returns_none_for_non_array() {
        // Pre-fix-#4 endpoint returned a single object
        // (the latest release). Defensive: the new endpoint
        // returns an array, but if a future schema change
        // breaks that contract the resolver fails quiet.
        let single_object = json!({ "tag_name": "v0.1.150" });
        assert_eq!(pick_canonical_cli_tag(&single_object), None);
    }

    #[test]
    fn pick_canonical_cli_tag_skips_draft_releases() {
        let releases = json!([
            { "tag_name": "v0.3.0", "draft": true },
            { "tag_name": "desktop/v0.1.0", "draft": false },
            { "tag_name": "v0.2.80", "draft": false },
        ]);
        assert_eq!(
            pick_canonical_cli_tag(&releases),
            Some("0.2.80".to_string())
        );
    }

    #[test]
    fn resolve_from_pages_walks_past_full_page_of_non_cli_releases() {
        let page1: Vec<serde_json::Value> = (0..super::RELEASES_PAGE_SIZE)
            .map(|i| {
                let tag = if i % 2 == 0 {
                    format!("desktop/v0.1.{i}")
                } else {
                    format!("platform-stack/v0.2.{i}")
                };
                json!({ "tag_name": tag, "draft": false })
            })
            .collect();
        let mut seen_pages = Vec::new();
        let got = super::resolve_latest_tag_from_pages(|page| {
            seen_pages.push(page);
            match page {
                1 => Ok(serde_json::Value::Array(page1.clone())),
                2 => Ok(json!([{ "tag_name": "v0.2.80", "draft": false }])),
                other => panic!("unexpected page {other}"),
            }
        });
        assert_eq!(got.as_deref(), Ok("0.2.80"));
        assert_eq!(seen_pages, vec![1, 2]);
    }

    #[test]
    fn resolve_from_pages_stops_early_on_short_page() {
        let mut calls = 0;
        let got = super::resolve_latest_tag_from_pages(|_page| {
            calls += 1;
            Ok(json!([
                { "tag_name": "desktop/v0.1.0" },
                { "tag_name": "operator/v0.2.60" },
            ]))
        });
        assert!(got.is_err());
        assert_eq!(calls, 1);
    }

    #[test]
    fn resolve_from_pages_respects_max_page_bound() {
        let full_non_cli: Vec<serde_json::Value> = (0..super::RELEASES_PAGE_SIZE)
            .map(|i| json!({ "tag_name": format!("desktop/v0.1.{i}") }))
            .collect();
        let mut calls = 0;
        let got = super::resolve_latest_tag_from_pages(|_page| {
            calls += 1;
            Ok(serde_json::Value::Array(full_non_cli.clone()))
        });
        assert!(got.is_err());
        assert_eq!(calls, super::MAX_RELEASE_PAGES);
    }
}
