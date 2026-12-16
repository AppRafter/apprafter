// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The Add wizard's Git source facts (D.6, WI-1076): what ONE selected
//! checkout suggests as the Application's source URL, name, revision and
//! in-repo path — the same suggestions `apprafter app add`'s wizard prefills,
//! read here so the CLI and Desktop propose one answer from one rule.
//!
//! The read is local, read-only and scoped to the directory the caller
//! selected: three bounded, cancellable `git` children — `remote get-url
//! <remote>`, `symbolic-ref --short HEAD`, `rev-parse --show-toplevel` — run
//! in that directory and nowhere else. None of the three can touch a network
//! (they read the checkout's own config and HEAD; `ls-remote`'s reachability
//! probe is deliberately NOT here — that is the CLI's `--no-ping` world, and
//! a desktop suggestion never dials out). `git` itself is resolved on the
//! context's tool search path ([`Context::tools`]), never the process `PATH`;
//! whether git works at all stays the toolchain's fact (doctor's), not this
//! read's. The CLI keeps its own cwd/flag semantics and fallbacks and spawns
//! git itself; it takes the pure conventions below, never this spawn path.
//!
//! Every absent fact stays absent — an origin the checkout does not name is
//! `None`, a detached HEAD is `revision: None` beside `detached_head: true`,
//! and a git that cannot run is [`SourceUnavailable`], never folded into an
//! empty suggestion (a missing binary would otherwise read as "no origin",
//! an invented observation). A git that RUNS and answers nothing is an
//! absent fact by construction; only cancellation is the read's error
//! ([`CoreError::Cancelled`]), the rest of the core's rule for reads.
//!
//! The pure conventions, reusable without running git at all: the URL
//! normalisation and name derivation the CLI registers with
//! ([`normalise_git_url`], [`derive_app_name`]), the client-safe
//! presentation of a URL ([`presentable_repo_url`] — cloneable scheme kept,
//! any embedded login, query and fragment cut), and the path-relative
//! convention ([`render_relative_path`], [`strip_apprafter_tail`]).

use std::ffi::OsStr;
use std::path::Path;
use std::process::Command;
use std::time::Duration;

use serde::Serialize;

use crate::cancel::CancellationToken;
use crate::context::{Context, PATH_ENV};
use crate::error::{CoreError, CoreResult};
use crate::process::run_bounded;
use crate::tools::ToolId;

/// How long ONE git read may take: `remote get-url`, `symbolic-ref` and
/// `rev-parse` answer in milliseconds on any real checkout, so five seconds
/// is generous; a read that outlives it found no fact and says so
/// ([`SourceUnavailable::Unrunnable`]) rather than holding the wizard open.
pub const GIT_READ_TIMEOUT: Duration = Duration::from_secs(5);

/// One selected checkout's Add-source suggestion: exactly the prefills the
/// CLI wizard would offer, and nothing else. A field is `None` only when git
/// itself answered "absent" — never a fallback guess; the client keeps its
/// own fallback policy (the CLI wizard's "main" and cwd-basename defaults
/// stay the CLI's words).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct SourceSuggestion {
    /// The origin URL as this module suggests it: [`normalise_git_url`]'s
    /// rewrite (the registration form Argo CD clones), then
    /// [`presentable_repo_url`]'s cut — any embedded login, query and
    /// fragment gone, the scheme kept. `None` when the named remote is not
    /// configured (absent, not guessed) and when the origin itself is
    /// [`ambiguous_origin`]'s malformed shape — a credential-bearing remote
    /// written without its scheme never becomes a suggestion, so it cannot
    /// surface here, in the derived name, or in this struct's `Debug`.
    pub repo_url: Option<String>,
    /// [`derive_app_name`] of `repo_url` — the basename convention, `None`
    /// with it.
    pub name: Option<String>,
    /// The branch `HEAD` names (`symbolic-ref --short HEAD`), `None` when
    /// HEAD is detached — never "main" on its own.
    pub revision: Option<String>,
    /// HEAD named no branch while the directory IS a work tree: detached,
    /// the one revision absence a client should say out loud.
    pub detached_head: bool,
    /// The selected directory's path relative to the work-tree root
    /// ([`render_relative_path`]), `"/"` at the root, `None` when the
    /// directory is in no work tree.
    pub relative_path: Option<String>,
}

/// Why no suggestion could be read at all — kept apart from an absent origin,
/// which is git's own answer ABOUT the checkout; this is the answer about the
/// tool. Cancellation is never here: it is the read's error
/// ([`CoreError::Cancelled`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SourceUnavailable {
    /// `git` is not on the context's tool search path (or, on Windows, found
    /// only as a `.cmd`/`.bat` shim that cannot run). No fact either way.
    NoGit,
    /// `git` was found but a read did not complete inside its bound — a
    /// spawn failure or the timeout. `detail` says which, in the process's
    /// own words or the bound's; no git output rides along.
    Unrunnable {
        /// Why the child produced no fact.
        detail: String,
    },
}

/// One selected checkout's Add-source read: the suggestion, or why none was
/// possible — the two never mixed, so a client never renders an absence as a
/// fact.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub enum CheckoutSource {
    /// The three reads ran; every field is only what git reported.
    Suggestion(SourceSuggestion),
    /// No read was possible; why.
    Unavailable(SourceUnavailable),
}

/// Read the selected checkout ([`checkout_source`] for the spawn path), from
/// the three answers git gave: the origin through the shared normalisation
/// and presentation, the name from it, the branch as the revision, and the
/// directory's path relative to the root. Pure — the file system is touched
/// only by [`render_relative_path`]'s own canonicalisation.
///
/// A scheme-less origin that reads as credentials in search of a scheme
/// (`user:secret@host/acme/repo` — a colon before the `@` in its first
/// path-free segment, [`ambiguous_origin`]) is not suggested at all: the
/// URL is left absent rather than guessing a destination from half of it,
/// while an independently known branch or path still stands.
pub fn suggestion_from(
    checkout: &Path,
    origin: Option<&str>,
    branch: Option<&str>,
    toplevel: Option<&str>,
) -> SourceSuggestion {
    let repo_url = origin
        .filter(|raw| !ambiguous_origin(raw))
        .map(presentable_repo_url);
    let name = repo_url.as_deref().map(derive_app_name);
    let detached_head = toplevel.is_some() && branch.is_none();
    let relative_path = toplevel.and_then(|root| render_relative_path(Path::new(root), checkout));
    SourceSuggestion {
        repo_url,
        name,
        revision: branch.map(String::from),
        detached_head,
        relative_path,
    }
}

/// Read the Add-source suggestion from ONE selected directory — the desktop
/// wizard's picked checkout, never the process cwd. `remote` is the caller's
/// explicit remote name (the CLI's `--remote`, `origin` by default): only
/// that remote is asked. `timeout` bounds each of the three git children
/// (use [`GIT_READ_TIMEOUT`]); `cancel` is checked before every spawn and a
/// tripped read is [`CoreError::Cancelled`].
///
/// `Ok` is [`CheckoutSource::Unavailable`] — not an `Err` — when git cannot
/// be resolved ([`SourceUnavailable::NoGit`]) or a child cannot finish
/// ([`SourceUnavailable::Unrunnable`]); a whole checkout that cannot be read
/// is never half-read and half-guessed.
pub fn checkout_source(
    ctx: &Context,
    checkout: &Path,
    remote: &str,
    timeout: Duration,
    cancel: &CancellationToken,
) -> CoreResult<CheckoutSource> {
    cancel.check()?;
    let git = match ctx.tools().resolve(ToolId::Git) {
        Ok(path) => path,
        Err(_) => return Ok(CheckoutSource::Unavailable(SourceUnavailable::NoGit)),
    };
    let search_path = ctx.tool_search_path().to_os_string();
    let asks: [&[&str]; 3] = [
        &["remote", "get-url", remote],
        &["symbolic-ref", "--short", "HEAD"],
        &["rev-parse", "--show-toplevel"],
    ];
    let mut said: [Option<String>; 3] = [None, None, None];
    for (at, args) in asks.iter().enumerate() {
        match git_line(&git, &search_path, checkout, args, timeout, cancel)? {
            ReadOutcome::Said(line) => said[at] = Some(line),
            ReadOutcome::Absent => {}
            ReadOutcome::Unrunnable(detail) => {
                return Ok(CheckoutSource::Unavailable(SourceUnavailable::Unrunnable {
                    detail,
                }));
            }
        }
    }
    let [origin, branch, toplevel] = said;
    Ok(CheckoutSource::Suggestion(suggestion_from(
        checkout,
        origin.as_deref(),
        branch.as_deref(),
        toplevel.as_deref(),
    )))
}

/// One git child's outcome: a trimmed stdout line, an absent fact, or no run
/// at all. `Absent` covers every "the child ran and named no fact" answer —
/// not a repository, no such remote, detached HEAD, a remote configured with
/// a blank URL — which is git's own word about the checkout, never an error.
enum ReadOutcome {
    Said(String),
    Absent,
    Unrunnable(String),
}

/// Run one read-only git command in `checkout` — nowhere else, nothing
/// networked — killed at `timeout` or when `cancel` trips.
fn git_line(
    git: &Path,
    search_path: &OsStr,
    checkout: &Path,
    args: &[&str],
    timeout: Duration,
    cancel: &CancellationToken,
) -> CoreResult<ReadOutcome> {
    cancel.check()?;
    let mut cmd = Command::new(git);
    cmd.args(args)
        .current_dir(checkout)
        // The tool search path, not the inherited `PATH`: the same child
        // environment every core tool gets (spec §3.1).
        .env(PATH_ENV, search_path);
    let out = match run_bounded(cmd, timeout, cancel) {
        Ok(out) => out,
        // `resolve` found an executable file, so this is the spawn itself
        // (a vanished checkout, an interpreter-less `git`): no fact either way.
        Err(e) => return Ok(ReadOutcome::Unrunnable(e.to_string())),
    };
    if cancel.is_cancelled() {
        // A cancelled read is the read's error, never an absent fact.
        return Err(CoreError::Cancelled);
    }
    if out.timed_out {
        return Ok(ReadOutcome::Unrunnable(format!(
            "git did not finish within {timeout:?}"
        )));
    }
    match out.status {
        Some(status) if status.success() => {
            let said = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if said.is_empty() {
                // A remote configured with a blank URL: `git` exits 0 for it,
                // and an empty URL is not a URL.
                Ok(ReadOutcome::Absent)
            } else {
                Ok(ReadOutcome::Said(said))
            }
        }
        Some(_) => Ok(ReadOutcome::Absent),
        // Killed without a timeout or a cancellation is not an answer either.
        None => Ok(ReadOutcome::Unrunnable(
            "git was killed before it answered".to_string(),
        )),
    }
}

/// How long ONE reachability probe may take: `git ls-remote --exit-code
/// <url> HEAD` dials the network, so it gets a generous-but-finite bound —
/// a silent remote is killed and reported [`GitProbe::Unavailable`],
/// never left holding the wizard open. Bounded and cancellable like every
/// read; the caller may pass a tighter bound (the tests do).
pub const GIT_REACH_TIMEOUT: Duration = Duration::from_secs(10);

/// Why the reachability probe could not be asked at all ([`GitProbe::
/// Unavailable`]). Typed and closed — no git output, no raw URL, no detail
/// string ever rides along.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum ProbeUnavailable {
    /// `git` is not on the context's tool search path — or a resolved git
    /// that then did not run. No fact either way.
    NoGit,
    /// The probe did not finish inside its bound; the child was killed.
    Timeout,
    /// The URL was not the validated canonical `https://` form, so no
    /// child was ever run for it: the probe's argument must be a plain
    /// https URL, because git would EXECUTE any other shape's remote
    /// helper (`ext::sh -c …`) instead of contacting a repository.
    UnsafeForm,
}

/// The one reachability answer (the CLI's normal `app add` pre-flight,
/// `--no-ping` aside): the remote answered, the remote did not answer, or
/// the probe could not be asked. Typed on every arm — no raw URL and no
/// git stderr ever rides along. A probe is a GATE, not a verified fact:
/// nothing here vouches for the repository beyond this one answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(tag = "probe", rename_all = "snake_case")]
pub enum GitProbe {
    /// `ls-remote --exit-code <url> HEAD` exited 0: the remote answered.
    Reachable,
    /// The probe ran and exited nonzero: the remote did not answer as
    /// spelled (`--exit-code` makes even a reachable-but-empty remote
    /// nonzero, as the CLI's pre-flight counts it).
    Unreachable,
    /// No answer was possible; `why` says which.
    Unavailable {
        /// The typed impossibility.
        why: ProbeUnavailable,
    },
}

/// Probe one VALIDATED CANONICAL `https://` URL exactly as the CLI's
/// normal pre-flight does — `git ls-remote --exit-code <url> HEAD` —
/// bounded by `bound`, cancellable, and noninteractive (`GIT_TERMINAL_
/// PROMPT=0`; the child's stdin is null and its `PATH` is the context's
/// tool search path, so nothing interactive can be reached and nothing
/// ambient leaks in). git is resolved on the context's tool search path,
/// never the process `PATH`. The URL is the ONE argument the probe takes,
/// and only the `https://` form is ever probed: any other form is
/// answered [`ProbeUnavailable::UnsafeForm`] before any child exists
/// (a remote-helper or command-looking URL can never become the child's
/// argument, whatever the caller passes). A cancellation that landed
/// before the probe, or trips while it runs, is the read's own error
/// ([`CoreError::Cancelled`]); a nonzero exit is [`GitProbe::Unreachable`];
/// a missing git, a child that outlives the bound, or the unsafe form is
/// [`GitProbe::Unavailable`].
pub fn probe_reachable(
    ctx: &Context,
    https_url: &str,
    bound: Duration,
    cancel: &CancellationToken,
) -> CoreResult<GitProbe> {
    // A cancel that landed before the probe is the typed error, before
    // anything runs (B84's shape at this read's door).
    cancel.check()?;
    // The safe form, and only the safe form — the helper's own gate,
    // regardless of the caller's: `https://` is what the registration's
    // canonicalisation produces, and the only shape whose argument cannot
    // be a remote-helper command. A control character would break the argv
    // shape too; neither is ever spawned for.
    if !https_url.starts_with("https://") || https_url.contains([' ', '\n', '\r', '\t']) {
        return Ok(GitProbe::Unavailable {
            why: ProbeUnavailable::UnsafeForm,
        });
    }
    let git = match ctx.tools().resolve(ToolId::Git) {
        Ok(path) => path,
        Err(_) => {
            return Ok(GitProbe::Unavailable {
                why: ProbeUnavailable::NoGit,
            })
        }
    };
    let mut cmd = Command::new(git);
    cmd.args(["ls-remote", "--exit-code", https_url, "HEAD"])
        .env("GIT_TERMINAL_PROMPT", "0")
        .env(PATH_ENV, ctx.tool_search_path());
    let out = match run_bounded(cmd, bound, cancel) {
        Ok(out) => out,
        // The tool resolved but did not run: the missing-tool arm, never a
        // made-up answer about the remote.
        Err(_) => {
            return Ok(GitProbe::Unavailable {
                why: ProbeUnavailable::NoGit,
            })
        }
    };
    if cancel.is_cancelled() {
        // A cancelled probe is the read's error, never an absent fact (the
        // crate's rule for reads).
        return Err(CoreError::Cancelled);
    }
    if out.timed_out {
        return Ok(GitProbe::Unavailable {
            why: ProbeUnavailable::Timeout,
        });
    }
    Ok(match out.status {
        Some(status) if status.success() => GitProbe::Reachable,
        _ => GitProbe::Unreachable,
    })
}

/// Normalise a git URL to the HTTPS form Argo CD prefers — the exact
/// transformation `apprafter app add` has registered with since B.1.79a,
/// moved here (WI-1076) so Desktop proposes the SAME registration URL:
///
/// - `git@host:org/repo.git` → `https://host/org/repo`
/// - `ssh://git@host/org/repo.git` → `https://host/org/repo`
/// - `https://host/org/repo.git` → `https://host/org/repo`
/// - anything else returned verbatim (caller's responsibility)
///
/// Strips trailing `.git`. Keeps the URL human-readable since it surfaces in
/// `apprafter app list` output. Rewriting is correct on the WRITE path —
/// Argo CD's repo-server wants the HTTPS form; a display that must not
/// rewrite how a reader's remote is spelled is `display_repo_url`'s job, and
/// a client-safe presentation is [`presentable_repo_url`]'s.
pub fn normalise_git_url(url: &str) -> String {
    let url = url.trim();
    let url = url.strip_suffix(".git").unwrap_or(url);
    // SCP-style `git@host:org/repo` — convert to HTTPS.
    if let Some(rest) = url.strip_prefix("git@") {
        if let Some((host, path)) = rest.split_once(':') {
            return format!("https://{host}/{path}");
        }
    }
    // `ssh://git@host/path` → strip `git@` userinfo + flip
    // scheme to https.
    if let Some(rest) = url.strip_prefix("ssh://") {
        let rest = rest.strip_prefix("git@").unwrap_or(rest);
        return format!("https://{rest}");
    }
    url.to_string()
}

/// Derive a sane Application name from a normalised repo URL — the CLI
/// wizard's exact rule, moved here (WI-1076) so both surfaces propose the
/// same name. `https://github.com/foo/my-app` → `my-app`. Strips trailing
/// `.git` defensively (in case the URL slipped through normalisation);
/// everything outside `[a-z0-9-]` becomes a dash, trims to DNS-1123, and
/// falls back to `"app"` — never empty.
pub fn derive_app_name(repo_url: &str) -> String {
    let stripped = repo_url.strip_suffix(".git").unwrap_or(repo_url);
    let last_segment = stripped.rsplit('/').next().unwrap_or("app");
    let cleaned: String = last_segment
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' {
                c
            } else {
                '-'
            }
        })
        .collect();
    let trimmed = cleaned.trim_matches('-');
    if trimmed.is_empty() {
        "app".to_string()
    } else {
        trimmed.to_ascii_lowercase()
    }
}

/// The origin URL as the Add wizard's CLIENT-facing preview shows it:
/// [`normalise_git_url`]'s registration form, then every embedded login,
/// query and fragment cut — the places a credential hides (`https://
/// user:secret@host/repo?token=…#…`) — while the scheme survives, so the
/// previewed URL is still the cloneable one. `https://host/repo` passes
/// through whole; the scp form sheds only its userinfo (`bob@host:acme/x` →
/// `host:acme/x`, an `@` inside the path being a repo name, not a login);
/// scheme-less paths stay verbatim. Idempotent on an already-normalised URL.
pub fn presentable_repo_url(url: &str) -> String {
    let normalised = normalise_git_url(url);
    // A query or fragment is cut FIRST, so an `@`, `:` or `/` inside it can
    // never be mistaken for part of the authority (`?token=a@b`) — the same
    // order `display_repo_url` cuts by.
    let body = match normalised.find(['?', '#']) {
        Some(at) => &normalised[..at],
        None => normalised.as_str(),
    };
    if let Some((scheme, rest)) = split_scheme(body) {
        // The authority ends at the first path slash; a login is everything
        // before its last `@` and never crosses to a client.
        let authority_end = rest.find('/').unwrap_or(rest.len());
        let authority = &rest[..authority_end];
        let path = &rest[authority_end..];
        if let Some(at) = authority.rfind('@') {
            return format!("{scheme}://{}{path}", &authority[at + 1..]);
        }
        return body.to_string();
    }
    // scp syntax: a colon after user@host starts the path; the same cut as
    // above, minus a scheme to keep.
    if let Some((prefix, path)) = body.split_once(':') {
        if !prefix.contains('/') {
            if let Some((_, host)) = prefix.rsplit_once('@') {
                return format!("{host}:{path}");
            }
        }
    }
    body.to_string()
}

/// `scheme://rest` for a real scheme — alphabetic first byte, then RFC 3986
/// scheme characters — so a Windows drive (`C:\repo`) is not read as one.
fn split_scheme(body: &str) -> Option<(&str, &str)> {
    let (scheme, rest) = body.split_once("://")?;
    let ok = scheme.starts_with(|c: char| c.is_ascii_alphabetic())
        && scheme
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"+-.".contains(&b));
    ok.then_some((scheme, rest))
}

/// True for a scheme-less origin whose first path-free segment carries a
/// colon BEFORE its first `@` — the shape of a credential-bearing remote
/// written without its scheme (`user:secret@host/acme/repo`). Which part is
/// login and which is host cannot be known, git itself will not clone it
/// unattended, and guessing a destination from half of it would put somebody
/// else's URL in the wizard, so the suggestion is left absent instead.
///
/// Everything legitimate is shaped the other way round and stays: the
/// scp forms put the `@` first (`git@host:org/repo` → the normalised
/// `https://…`; `bob@host:org/repo` → `host:org/repo` with the login cut),
/// a scheme'd URL is unambiguous (its authority is parsed and its login cut
/// by [`presentable_repo_url`]), and a bare path has neither colon nor `@`
/// in a first segment to argue about.
fn ambiguous_origin(url: &str) -> bool {
    if split_scheme(url).is_some() {
        return false;
    }
    // The first path-free segment: everything before the first `/`. An `@`
    // later in a slash-delimited path is part of a repo name, never a login
    // separator, so only this segment is judged.
    let head = match url.split_once('/') {
        Some((head, _)) => head,
        None => url,
    };
    match (head.find(':'), head.find('@')) {
        (Some(colon), Some(at)) => colon < at,
        _ => false,
    }
}

/// The selected directory's path relative to the work-tree root, rendered
/// with `/` separators and [`strip_apprafter_tail`]'s rule applied; `Some("")`
/// is already the root, returned as `"/"`. `None` when the directory is
/// outside the tree. Both sides are canonicalised first so symlinks (macOS's
/// `/var` → `/private/var`, arbitrary operator setups) don't trip the
/// prefix strip — the CLI wizard's exact rule, moved here (WI-1076).
pub fn render_relative_path(root: &Path, dir: &Path) -> Option<String> {
    let root = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
    let dir = dir.canonicalize().unwrap_or_else(|_| dir.to_path_buf());
    let rel = dir.strip_prefix(&root).ok()?;
    let rendered = rel
        .to_string_lossy()
        .replace(std::path::MAIN_SEPARATOR, "/");
    Some(strip_apprafter_tail(&rendered))
}

/// If the relative path ends in the convention directory segment
/// `apprafter`, strip it. Walk-fix #8 post-B.1.79a: when the operator runs
/// `apprafter app add` from inside `landing/cms/apprafter/` (the convention
/// directory itself, not its parent), the natural cwd → path mapping would
/// suggest `landing/cms/apprafter` — but the CMP plugin's discover prefers
/// the **parent** because that's where `cue export ./...` finds the manifest
/// under a recognisable `apprafter/Application.cue` shape. Stripping the
/// trailing `apprafter` segment in the suggested default gives the operator
/// the right path without needing to know the discovery internals.
///
/// Pure fn — operates on the rendered slash-separated string. Returns the
/// input verbatim when there's no `apprafter` tail to strip, or `/` when the
/// strip would leave an empty path (matches the documented "render whole
/// repo" idiom).
pub fn strip_apprafter_tail(rel: &str) -> String {
    if rel.is_empty() {
        return "/".to_string();
    }
    // Use rsplit_once so we strip only the LAST segment if
    // it's `apprafter`. `landing/apprafter/x` (apprafter in
    // the middle) is left alone — that's a weird layout an
    // operator probably has a reason for.
    if let Some((parent, tail)) = rel.rsplit_once('/') {
        if tail == "apprafter" {
            return if parent.is_empty() {
                "/".to_string()
            } else {
                parent.to_string()
            };
        }
    } else if rel == "apprafter" {
        // cwd is `<repo-root>/apprafter` — the entire
        // relative path IS `apprafter`. Strip to repo root.
        return "/".to_string();
    }
    rel.to_string()
}
