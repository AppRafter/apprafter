// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! [`super::source`]'s tests (WI-1076): pins for the pure conventions, and
//! real disposable git repositories for the read. Every repository here is
//! `git init`'d under a `tempfile` and configured, never fetched from — the
//! origin URLs are recorded, not contacted; the fake-git case runs a shell
//! script off the context's tool search path. No probe reaches past the
//! directory the test handed the read, and nothing here opens a network.

use std::path::{Path, PathBuf};
use std::process::Command;

use super::source::{
    checkout_source, derive_app_name, normalise_git_url, presentable_repo_url, probe_reachable,
    render_relative_path, strip_apprafter_tail, suggestion_from, CheckoutSource, GitProbe,
    ProbeUnavailable, SourceSuggestion, SourceUnavailable, GIT_READ_TIMEOUT,
};
use crate::cancel::CancellationToken;
use crate::context::{Context, PathSource};
use crate::error::CoreError;

/// A disposable repository: `git init`, one empty commit (identifiable, for
/// the detach case), `origin` recorded, and the nested convention layout
/// `landing/cms/apprafter` under the root.
fn init_repo(root: &Path) -> PathBuf {
    std::fs::create_dir_all(root).unwrap();
    git(root, &["init"]);
    git(
        root,
        &[
            "-c",
            "user.email=wi1076@example.test",
            "-c",
            "user.name=wi1076",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "--allow-empty",
            "-m",
            "seed",
        ],
    );
    git(
        root,
        &[
            "remote",
            "add",
            "origin",
            "https://github.com/acme/landing.git",
        ],
    );
    std::fs::create_dir_all(root.join("landing/cms/apprafter")).unwrap();
    root.to_path_buf()
}

fn git(dir: &Path, args: &[&str]) {
    let out = Command::new("git")
        .args(args)
        .current_dir(dir)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?} in {}: {}",
        dir.display(),
        String::from_utf8_lossy(&out.stderr)
    );
}

fn git_stdout(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .args(args)
        .current_dir(dir)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}");
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

/// A desktop context whose tool search path is the test's own `PATH`, so the
/// real `git` resolves the way a desktop's would — through
/// `Context::for_desktop`, which reads no real environment of its own.
fn desktop_ctx(store_root: &Path) -> Context {
    Context::for_desktop(store_root.to_path_buf(), "http://unused").with_tool_search_path(
        std::env::var_os("PATH").unwrap_or_default(),
        PathSource::Explicit,
    )
}

// -------------------------------------------------------------------------
// The pure conventions
// -------------------------------------------------------------------------

#[test]
fn normalise_git_url_rewrites_the_forms_argo_prefers_https() {
    assert_eq!(
        normalise_git_url("https://github.com/foo/bar.git"),
        "https://github.com/foo/bar"
    );
    assert_eq!(
        normalise_git_url("git@github.com:foo/bar.git"),
        "https://github.com/foo/bar"
    );
    assert_eq!(
        normalise_git_url("git@gitlab.com:acme/app"),
        "https://gitlab.com/acme/app"
    );
    assert_eq!(
        normalise_git_url("ssh://git@github.com/foo/bar.git"),
        "https://github.com/foo/bar"
    );
    assert_eq!(
        normalise_git_url("https://gitlab.com/acme/platform"),
        "https://gitlab.com/acme/platform"
    );
}

#[test]
fn derive_app_name_takes_the_last_segment_and_dns_1123s_it() {
    assert_eq!(derive_app_name("https://github.com/foo/bar-baz"), "bar-baz");
    assert_eq!(derive_app_name("https://gitlab.com/acme/My_App"), "my-app");
    assert_eq!(
        derive_app_name("https://x.com/MIXED.case_v2"),
        "mixed-case-v2"
    );
    assert_eq!(derive_app_name("https://x.com/..."), "app");
}

#[test]
fn strip_apprafter_tail_drops_only_the_trailing_convention_segment() {
    assert_eq!(strip_apprafter_tail("landing/cms/apprafter"), "landing/cms");
    assert_eq!(strip_apprafter_tail("apprafter"), "/");
    assert_eq!(strip_apprafter_tail(""), "/");
    assert_eq!(
        strip_apprafter_tail("landing/apprafter/web"),
        "landing/apprafter/web"
    );
    assert_eq!(strip_apprafter_tail("landing/cms"), "landing/cms");
    assert_eq!(strip_apprafter_tail("foo"), "foo");
}

#[test]
fn render_relative_path_nests_strips_and_refuses_the_outside() {
    assert_eq!(
        render_relative_path(Path::new("/repo"), Path::new("/repo/landing/cms")),
        Some("landing/cms".to_string())
    );
    assert_eq!(
        render_relative_path(Path::new("/repo"), Path::new("/repo")),
        Some("/".to_string())
    );
    assert_eq!(
        render_relative_path(Path::new("/repo"), Path::new("/elsewhere/x")),
        None
    );
}

#[test]
fn presentable_keeps_the_scheme_and_never_publishes_a_login_query_or_fragment() {
    // The scheme survives: the preview is still the cloneable URL.
    assert_eq!(
        presentable_repo_url("https://host.test/acme/repo"),
        "https://host.test/acme/repo"
    );
    // An embedded login — name, password or both — is cut whole.
    assert_eq!(
        presentable_repo_url("https://user:secret@host.test/acme/repo"),
        "https://host.test/acme/repo"
    );
    assert_eq!(
        presentable_repo_url("https://user@host.test/acme/repo"),
        "https://host.test/acme/repo"
    );
    // A query or fragment is cut before any `@` in it can read as a login.
    assert_eq!(
        presentable_repo_url("https://host.test/acme/repo?token=a@b"),
        "https://host.test/acme/repo"
    );
    assert_eq!(
        presentable_repo_url("https://host.test/acme/repo#frag"),
        "https://host.test/acme/repo"
    );
    // The rewrite forms arrive already login-free and keep their scheme.
    assert_eq!(
        presentable_repo_url("git@github.com:acme/repo.git"),
        "https://github.com/acme/repo"
    );
    assert_eq!(
        presentable_repo_url("ssh://git@github.com/acme/repo"),
        "https://github.com/acme/repo"
    );
    // scp with a login that is not `git@` survives normalisation, so the
    // presentation cuts the userinfo itself.
    assert_eq!(
        presentable_repo_url("bob@host.test:acme/repo"),
        "host.test:acme/repo"
    );
    // Non-HTTP schemes and plain paths pass through untouched.
    assert_eq!(presentable_repo_url("file:///srv/repo"), "file:///srv/repo");
    assert_eq!(presentable_repo_url("/srv/repo"), "/srv/repo");
}

#[test]
fn suggestion_from_builds_every_fact_and_leaves_every_absence_absent() {
    // Nothing at all: an invented default would be a lie on every field.
    assert_eq!(
        suggestion_from(Path::new("/repo"), None, None, None),
        SourceSuggestion {
            repo_url: None,
            name: None,
            revision: None,
            detached_head: false,
            relative_path: None,
        }
    );
    // The full case: scp origin normalised + presented, name derived, the
    // branch as revision, the nested directory as the relative path.
    let full = suggestion_from(
        Path::new("/repo/landing/cms"),
        Some("git@github.com:acme/landing.git"),
        Some("main"),
        Some("/repo"),
    );
    assert_eq!(
        full.repo_url.as_deref(),
        Some("https://github.com/acme/landing")
    );
    assert_eq!(full.name.as_deref(), Some("landing"));
    assert_eq!(full.revision.as_deref(), Some("main"));
    assert!(!full.detached_head);
    assert_eq!(full.relative_path.as_deref(), Some("landing/cms"));
    // Detached: revision absent and SAID, not papered over with a default.
    let detached = suggestion_from(
        Path::new("/repo"),
        Some("https://h.test/r"),
        None,
        Some("/repo"),
    );
    assert_eq!(detached.revision, None);
    assert!(detached.detached_head);
    // An origin absent from a real tree: the path and revision stay, the
    // source and name do not become guesses.
    let no_origin = suggestion_from(Path::new("/repo/sub"), None, Some("main"), Some("/repo"));
    assert_eq!(no_origin.repo_url, None);
    assert_eq!(no_origin.name, None);
    assert_eq!(no_origin.revision.as_deref(), Some("main"));
    assert_eq!(no_origin.relative_path.as_deref(), Some("sub"));
}

#[test]
fn the_wire_shape_is_stable_for_the_desktop_ipc() {
    assert_eq!(
        serde_json::to_value(SourceUnavailable::NoGit).unwrap(),
        serde_json::json!({ "kind": "no_git" })
    );
    assert_eq!(
        serde_json::to_value(SourceUnavailable::Unrunnable {
            detail: "git did not finish within 5s".into()
        })
        .unwrap(),
        serde_json::json!({ "kind": "unrunnable", "detail": "git did not finish within 5s" })
    );
    assert_eq!(
        serde_json::to_value(&SourceSuggestion {
            repo_url: None,
            name: None,
            revision: Some("main".into()),
            detached_head: true,
            relative_path: None,
        })
        .unwrap(),
        serde_json::json!({
            "repoUrl": null,
            "name": null,
            "revision": "main",
            "detachedHead": true,
            "relativePath": null
        })
    );
    assert_eq!(
        serde_json::to_value(&CheckoutSource::Unavailable(SourceUnavailable::NoGit)).unwrap(),
        serde_json::json!({ "unavailable": { "kind": "no_git" } })
    );
}

/// Wire regression (review residual, WI-1076): a scheme-less origin with a
/// colon before its `@` is a credential-bearing remote missing its scheme —
/// it never becomes a suggested URL, a derived name, or `Debug` material,
/// while the branch and path git knew independently still stand; the
/// legitimate shapes keep their suggestions.
#[test]
fn a_malformed_credential_bearing_origin_never_reaches_the_wire() {
    let s = suggestion_from(
        Path::new("/repo/sub"),
        Some("user:secret@host.test/acme/repo"),
        Some("main"),
        Some("/repo"),
    );

    // The URL suggestion is absent, not guessed; the name with it.
    assert_eq!(s.repo_url, None);
    assert_eq!(s.name, None);
    // The independently known facts stand.
    assert_eq!(s.revision.as_deref(), Some("main"));
    assert!(!s.detached_head);
    assert_eq!(s.relative_path.as_deref(), Some("sub"));

    // Neither the wire nor `Debug` carries the origin or its login.
    let wire = serde_json::to_value(&s).unwrap();
    assert_eq!(
        wire,
        serde_json::json!({
            "repoUrl": null,
            "name": null,
            "revision": "main",
            "detachedHead": false,
            "relativePath": "sub"
        })
    );
    let debug = format!("{s:?}");
    assert!(!debug.contains("secret"), "{debug}");
    assert!(!debug.contains("user:"), "{debug}");

    // The legitimate shapes keep their suggestions: the scp rewrite, the
    // non-git scp form with its login cut, and an `@` inside a repo PATH
    // (slash-delimited) left alone.
    let scp = suggestion_from(Path::new("/r"), Some("git@host.test:org/repo"), None, None);
    assert_eq!(scp.repo_url.as_deref(), Some("https://host.test/org/repo"));
    let non_git_scp = suggestion_from(Path::new("/r"), Some("bob@host.test:org/repo"), None, None);
    assert_eq!(non_git_scp.repo_url.as_deref(), Some("host.test:org/repo"));
    let at_in_path = suggestion_from(Path::new("/r"), Some("host.test/acme/re@po/v2"), None, None);
    assert_eq!(
        at_in_path.repo_url.as_deref(),
        Some("host.test/acme/re@po/v2")
    );
}

// -------------------------------------------------------------------------
// The read, against real disposable repositories
// -------------------------------------------------------------------------

#[test]
fn a_nested_checkout_with_a_named_remote_yields_source_revision_and_path() {
    let dir = tempfile::tempdir().unwrap();
    let repo = init_repo(&dir.path().join("repo"));
    let checkout = repo.join("landing/cms");
    let ctx = desktop_ctx(&dir.path().join("store"));

    let got = checkout_source(
        &ctx,
        &checkout,
        "origin",
        GIT_READ_TIMEOUT,
        &CancellationToken::new(),
    )
    .unwrap();

    let expected_branch = git_stdout(&repo, &["symbolic-ref", "--short", "HEAD"]);
    match got {
        CheckoutSource::Suggestion(s) => {
            assert_eq!(
                s.repo_url.as_deref(),
                Some("https://github.com/acme/landing")
            );
            assert_eq!(s.name.as_deref(), Some("landing"));
            assert_eq!(s.revision.as_deref(), Some(expected_branch.as_str()));
            assert!(!s.detached_head);
            assert_eq!(s.relative_path.as_deref(), Some("landing/cms"));
        }
        other => panic!("a real nested checkout with an origin suggested nothing: {other:?}"),
    }
}

#[test]
fn a_checkout_inside_the_convention_directory_suggests_its_parent() {
    let dir = tempfile::tempdir().unwrap();
    let repo = init_repo(&dir.path().join("repo"));
    let checkout = repo.join("landing/cms/apprafter");
    let ctx = desktop_ctx(&dir.path().join("store"));

    match checkout_source(
        &ctx,
        &checkout,
        "origin",
        GIT_READ_TIMEOUT,
        &CancellationToken::new(),
    )
    .unwrap()
    {
        CheckoutSource::Suggestion(s) => {
            assert_eq!(s.relative_path.as_deref(), Some("landing/cms"));
            assert_eq!(
                s.repo_url.as_deref(),
                Some("https://github.com/acme/landing")
            );
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn the_named_remote_is_the_only_one_asked() {
    let dir = tempfile::tempdir().unwrap();
    let repo = init_repo(&dir.path().join("repo"));
    git(
        &repo,
        &[
            "remote",
            "add",
            "upstream",
            "https://example.test/upstream/repo.git",
        ],
    );
    let ctx = desktop_ctx(&dir.path().join("store"));

    // The explicitly named remote is the origin that is read.
    match checkout_source(
        &ctx,
        &repo,
        "upstream",
        GIT_READ_TIMEOUT,
        &CancellationToken::new(),
    )
    .unwrap()
    {
        CheckoutSource::Suggestion(s) => {
            assert_eq!(
                s.repo_url.as_deref(),
                Some("https://example.test/upstream/repo")
            );
            assert_eq!(s.name.as_deref(), Some("repo"));
        }
        other => panic!("{other:?}"),
    }

    // A remote the checkout does not configure: the source stays absent —
    // `None`, never a borrowed `origin` or an invented name — while the
    // facts git did have (revision, path) stand.
    match checkout_source(
        &ctx,
        &repo,
        "missing",
        GIT_READ_TIMEOUT,
        &CancellationToken::new(),
    )
    .unwrap()
    {
        CheckoutSource::Suggestion(s) => {
            assert_eq!(s.repo_url, None);
            assert_eq!(s.name, None);
            assert!(s.revision.is_some());
            assert_eq!(s.relative_path.as_deref(), Some("/"));
            assert!(!s.detached_head);
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_detached_head_is_said_and_not_invented_into_a_branch() {
    let dir = tempfile::tempdir().unwrap();
    let repo = init_repo(&dir.path().join("repo"));
    git(&repo, &["checkout", "--detach"]);
    let ctx = desktop_ctx(&dir.path().join("store"));

    match checkout_source(
        &ctx,
        &repo,
        "origin",
        GIT_READ_TIMEOUT,
        &CancellationToken::new(),
    )
    .unwrap()
    {
        CheckoutSource::Suggestion(s) => {
            assert_eq!(s.revision, None);
            assert!(s.detached_head);
            // The rest of the checkout's facts stand.
            assert_eq!(
                s.repo_url.as_deref(),
                Some("https://github.com/acme/landing")
            );
            assert_eq!(s.relative_path.as_deref(), Some("/"));
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_directory_in_no_work_tree_reports_absent_facts_not_an_error() {
    let dir = tempfile::tempdir().unwrap();
    let plain = dir.path().join("plain");
    std::fs::create_dir_all(&plain).unwrap();
    let ctx = desktop_ctx(&dir.path().join("store"));

    match checkout_source(
        &ctx,
        &plain,
        "origin",
        GIT_READ_TIMEOUT,
        &CancellationToken::new(),
    )
    .unwrap()
    {
        CheckoutSource::Suggestion(s) => {
            assert_eq!(
                s,
                SourceSuggestion {
                    repo_url: None,
                    name: None,
                    revision: None,
                    detached_head: false,
                    relative_path: None,
                }
            );
        }
        other => panic!("a plain directory is not unavailable, it is empty: {other:?}"),
    }
}

#[test]
fn git_off_the_search_path_is_unavailable_never_an_empty_suggestion() {
    let dir = tempfile::tempdir().unwrap();
    let repo = init_repo(&dir.path().join("repo"));
    let ctx = Context::for_desktop(dir.path().join("store").into(), "http://unused")
        .with_tool_search_path(std::ffi::OsString::new(), PathSource::Explicit);

    assert_eq!(
        checkout_source(
            &ctx,
            &repo,
            "origin",
            GIT_READ_TIMEOUT,
            &CancellationToken::new()
        )
        .unwrap(),
        CheckoutSource::Unavailable(SourceUnavailable::NoGit)
    );
}

/// `sleep` by its absolute path: a spawned git child's `PATH` is the search
/// path, where a bare `sleep` would not be found.
#[cfg(unix)]
fn sleep_bin() -> String {
    let path = std::env::var_os("PATH").unwrap_or_default();
    cli_core::tools::find_on_path("sleep", &path, cli_core::tools::is_executable_file)
        .expect("a `sleep` on the test's PATH")
        .display()
        .to_string()
}

/// The git children run ONLY the git the context's search path resolves and
/// ONLY in the supplied directory, and a read that outlives its bound says
/// so instead of answering.
#[cfg(unix)]
#[test]
fn the_reads_run_the_supplied_git_in_the_supplied_directory_and_are_bounded() {
    use std::os::unix::fs::PermissionsExt;

    let dir = tempfile::tempdir().unwrap();
    let repo = init_repo(&dir.path().join("repo"));
    let bin = dir.path().join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let log = dir.path().join("calls.log");
    let script = format!(
        "#!/bin/sh\nprintf '%s :: %s\\n' \"$(pwd -P)\" \"$*\" >> {}\nexec '{}' 30\n",
        log.display(),
        sleep_bin(),
    );
    let fake_git = bin.join("git");
    std::fs::write(&fake_git, script).unwrap();
    std::fs::set_permissions(&fake_git, std::fs::Permissions::from_mode(0o755)).unwrap();

    let ctx = Context::for_desktop(dir.path().join("store").into(), "http://unused")
        .with_tool_search_path(bin.as_os_str().to_owned(), PathSource::Explicit);

    // Bounded: the child sleeps far past the bound, and the read reports an
    // unrunnable child rather than facts or a hang.
    let got = checkout_source(
        &ctx,
        &repo,
        "origin",
        std::time::Duration::from_millis(300),
        &CancellationToken::new(),
    )
    .unwrap();
    match got {
        CheckoutSource::Unavailable(SourceUnavailable::Unrunnable { detail }) => {
            assert!(detail.contains("did not finish"), "{detail}");
        }
        other => panic!("a sleeping git is not a fact: {other:?}"),
    }

    // And it ran exactly where it was told: the fake git's recorded cwd is
    // the supplied checkout, and its argv the origin read.
    let calls = std::fs::read_to_string(&log).unwrap();
    let (cwd, args) = calls.lines().next().unwrap().split_once(" :: ").unwrap();
    assert_eq!(
        Path::new(cwd).canonicalize().unwrap(),
        repo.canonicalize().unwrap()
    );
    assert_eq!(args, "remote get-url origin");
}

#[test]
fn a_cancelled_read_is_the_read_error_and_never_a_fact() {
    let dir = tempfile::tempdir().unwrap();
    let repo = init_repo(&dir.path().join("repo"));
    let ctx = desktop_ctx(&dir.path().join("store"));
    let cancel = CancellationToken::new();
    cancel.cancel();

    match checkout_source(&ctx, &repo, "origin", GIT_READ_TIMEOUT, &cancel) {
        Err(CoreError::Cancelled) => {}
        other => panic!("a cancelled read is the read's error, never a fact: {other:?}"),
    }
}

// -------------------------------------------------------------------------
// The reachability probe (the CLI's normal `app add` pre-flight)
// -------------------------------------------------------------------------

/// A fake `git` on the context's search path: every invocation's argv (and
/// `GIT_TERMINAL_PROMPT`) is recorded on `log`, then `behavior` runs. The
/// recorded prefix distinguishes probe calls from any other git read.
#[cfg(unix)]
fn fake_git(bin: &Path, log: &Path, behavior: &str) {
    use std::os::unix::fs::PermissionsExt;

    std::fs::create_dir_all(bin).unwrap();
    let script = format!(
        "#!/bin/sh\nprintf 'prompt=%s :: %s\\n' \"$GIT_TERMINAL_PROMPT\" \"$*\" >> {}\n{behavior}\n",
        log.display()
    );
    let fake = bin.join("git");
    std::fs::write(&fake, script).unwrap();
    std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
}

/// A probe context whose tool search path is ONLY `bin`.
#[cfg(unix)]
fn probe_ctx(bin: &Path) -> crate::context::Context {
    crate::context::Context::for_desktop(
        bin.parent().unwrap().join("store").into(),
        "http://unused",
    )
    .with_tool_search_path(bin.as_os_str().to_owned(), PathSource::Explicit)
}

#[cfg(unix)]
#[test]
fn the_probe_runs_the_exact_prelight_argv_noninteractively_and_answers_reachable() {
    let dir = tempfile::tempdir().unwrap();
    let bin = dir.path().join("bin");
    let log = dir.path().join("git-calls.log");
    fake_git(&bin, &log, "exit 0");
    let ctx = probe_ctx(&bin);

    let got = probe_reachable(
        &ctx,
        "https://git.example.com/org/web",
        GIT_READ_TIMEOUT,
        &CancellationToken::new(),
    )
    .unwrap();
    assert_eq!(got, GitProbe::Reachable);
    // The CLI's own pre-flight, byte for byte, and noninteractive: the
    // prompt var was exported as 0 to the child.
    let calls = std::fs::read_to_string(&log).unwrap();
    assert_eq!(
        calls.trim(),
        "prompt=0 :: ls-remote --exit-code https://git.example.com/org/web HEAD"
    );
}

#[cfg(unix)]
#[test]
fn a_nonzero_answer_is_unreachable_and_no_stderr_rides_along() {
    let dir = tempfile::tempdir().unwrap();
    let bin = dir.path().join("bin");
    let log = dir.path().join("git-calls.log");
    fake_git(
        &bin,
        &log,
        "echo 'fatal: REACH-STDERR-MARKER' >&2\nexit 128",
    );
    let ctx = probe_ctx(&bin);

    match probe_reachable(
        &ctx,
        "https://git.example.com/org/web",
        GIT_READ_TIMEOUT,
        &CancellationToken::new(),
    )
    .unwrap()
    {
        GitProbe::Unreachable => {}
        other => panic!("a nonzero pre-flight is unreachable: {other:?}"),
    }
    // The typed answer is the whole answer: nothing the child printed can
    // be in it, because there is nowhere for it to be.
}

#[cfg(unix)]
#[test]
fn a_probe_that_outlives_its_bound_is_unavailable_and_the_child_is_killed() {
    let dir = tempfile::tempdir().unwrap();
    let bin = dir.path().join("bin");
    let log = dir.path().join("git-calls.log");
    fake_git(&bin, &log, &format!("exec '{}' 30\n", sleep_bin()));
    let ctx = probe_ctx(&bin);

    let started = std::time::Instant::now();
    match probe_reachable(
        &ctx,
        "https://git.example.com/org/web",
        std::time::Duration::from_millis(300),
        &CancellationToken::new(),
    )
    .unwrap()
    {
        GitProbe::Unavailable {
            why: ProbeUnavailable::Timeout,
        } => {}
        other => panic!("a silent remote is unavailable, not a fact: {other:?}"),
    }
    assert!(
        started.elapsed() < std::time::Duration::from_secs(10),
        "bounded"
    );
}

#[cfg(unix)]
#[test]
fn a_probe_without_git_is_the_missing_tool_answer_with_no_child() {
    let dir = tempfile::tempdir().unwrap();
    let bin = dir.path().join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let log = dir.path().join("git-calls.log");
    let ctx = probe_ctx(&bin);

    match probe_reachable(
        &ctx,
        "https://git.example.com/org/web",
        GIT_READ_TIMEOUT,
        &CancellationToken::new(),
    )
    .unwrap()
    {
        GitProbe::Unavailable {
            why: ProbeUnavailable::NoGit,
        } => {}
        other => panic!("no git is unavailable, not a fact: {other:?}"),
    }
    assert!(!log.exists(), "no child ever ran");
}

#[test]
fn only_the_validated_https_form_is_ever_probed() {
    let dir = tempfile::tempdir().unwrap();
    let bin = dir.path().join("bin");
    let log = dir.path().join("git-calls.log");
    #[cfg(unix)]
    fake_git(&bin, &log, "exit 0");
    let ctx = desktop_ctx(&dir.path().join("store"));

    // A remote-helper URL is a COMMAND in git's eyes; it must never become
    // the child's argument, whatever the caller passes.
    for unsafe_form in [
        "ext::sh -c touch /tmp/reach-pwn",
        "git@host:org/repo",
        "file:///srv/repo",
        "ssh://host/org/repo",
    ] {
        match probe_reachable(
            &ctx,
            unsafe_form,
            GIT_READ_TIMEOUT,
            &CancellationToken::new(),
        )
        .unwrap()
        {
            GitProbe::Unavailable {
                why: ProbeUnavailable::UnsafeForm,
            } => {}
            other => panic!("{unsafe_form}: {other:?}"),
        }
    }
    #[cfg(unix)]
    assert!(!log.exists(), "no child ever ran for an unsafe form");
}

#[cfg(unix)]
#[test]
fn a_cancelled_probe_is_the_read_error_and_never_an_answer() {
    let dir = tempfile::tempdir().unwrap();
    let bin = dir.path().join("bin");
    let log = dir.path().join("git-calls.log");
    fake_git(&bin, &log, &format!("exec '{}' 30\n", sleep_bin()));
    let ctx = probe_ctx(&bin);

    // The cancel trips WHILE the child runs: the read's error, never an
    // answer — the caller cannot have learned anything about the remote.
    let cancel = CancellationToken::new();
    let handle = std::thread::spawn({
        let ctx = ctx.clone();
        let cancel = cancel.clone();
        move || {
            probe_reachable(
                &ctx,
                "https://git.example.com/org/web",
                GIT_READ_TIMEOUT,
                &cancel,
            )
        }
    });
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while !log.exists() {
        assert!(std::time::Instant::now() < deadline, "the probe never ran");
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    cancel.cancel();
    match handle.join().unwrap() {
        Err(CoreError::Cancelled) => {}
        other => panic!("a cancelled probe is the read's error: {other:?}"),
    }
}
