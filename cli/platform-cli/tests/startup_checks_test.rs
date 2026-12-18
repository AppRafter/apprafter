// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! `--help` must not reach a cluster.
//!
//! Before any command, the binary may run two checks that reach outside this
//! machine: the newer-release notice (api.github.com) and the node-disk
//! banner, a `kubectl get platformstack` against the ambient kubeconfig. They
//! used to run before clap had parsed the arguments, so `apprafter --help`
//! read the PlatformStack of whatever cluster the current kubeconfig context
//! named. These tests run the shipped binary the way a person does and watch
//! both checks from outside it:
//!
//! * `kubectl` on the child's `PATH` is a stand-in that writes its arguments
//!   to a log and fails, so a run of the node-disk probe leaves a line and
//!   nothing reaches a real cluster (`KUBECONFIG` points nowhere as well);
//! * the version check's cache is seeded, fresh, with a release far above
//!   this build, so a run of that check prints its notice without the
//!   network.
//!
//! The same sandbox with a command that does reach a cluster must show BOTH
//! traces — which is what proves the watch sees a check when one runs, and
//! keeps the "nothing ran" assertions from passing on a harness that could
//! not have seen anything.
//!
//! The spawn point sets `APPRAFTER_SKIP_STARTUP_CHECKS` for every other
//! test; this one asks it not to (`Spawn::with_startup_checks`), so the
//! checks run.
//!
//! Unix only: the stand-in is a `#!/bin/sh` script, and the version cache
//! is seeded where `dirs::cache_dir` looks on Linux and macOS, not Windows.
#![cfg(unix)]

mod common;

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use common::spawn::Spawn;

/// What the seeded version cache names as the latest release: newer than any
/// build this test can run against.
const SEEDED_RELEASE: &str = "999.0.0";

/// The node-disk probe's own arguments, verb-first, exactly as the stand-in's
/// `$*` logs them once the mandatory no-cache pair (ADR 0072) is consumed.
const DISK_PROBE: &str = "get platformstack default -n apprafter-system -o json";

/// The logging `kubectl` stand-in's shell text: builtins only — it records
/// the arguments every call was started with, one `$*` line each, and fails.
/// `log` is the owned path the lines land in; whoever installs the fake owns
/// where that is (`Sandbox`, or a direct fixture — no `Spawn` needed).
fn logging_kubectl_script(log: &Path) -> String {
    format!("#!/bin/sh\necho \"$*\" >> '{}'\nexit 1\n", log.display())
}

/// The store's shared no-cache marker (ADR 0072): `<config root>/run/kubectl-no-cache`.
fn store_marker(store: &Path) -> PathBuf {
    store.join("run").join("kubectl-no-cache")
}

/// The marker behind the mandatory no-cache pair, checked for real at the independently
/// expected path: absolute by construction, read no-follow through `symlink_metadata` —
/// which a shell `[ -f ]` inside the fake is not — and judged as the ordinary, empty,
/// retained file ADR 0072 retains. A link, a directory, a missing or a non-empty file at
/// the path is a refused pair, before any token of the line is consumed.
fn validate_retained_marker(expected_marker: &Path) {
    assert!(
        !expected_marker.as_os_str().is_empty(),
        "the expected marker path is nonempty"
    );
    assert!(
        expected_marker.is_absolute(),
        "the expected marker path is absolute: {}",
        expected_marker.display()
    );
    let meta = std::fs::symlink_metadata(expected_marker).unwrap_or_else(|e| {
        panic!(
            "the marker at {} cannot be read no-follow: {e}",
            expected_marker.display()
        )
    });
    assert!(
        !meta.file_type().is_symlink(),
        "the marker at {} is a link, not an ordinary file",
        expected_marker.display()
    );
    assert!(
        meta.file_type().is_file(),
        "the marker at {} is not an ordinary file",
        expected_marker.display()
    );
    assert_eq!(
        meta.len(),
        0,
        "the marker at {} is not empty",
        expected_marker.display()
    );
}

/// The recorded `$*` line of one `kubectl` start, judged by the mandatory no-cache pair
/// (ADR 0072) BEFORE anything is consumed: the pair is identified POSITIONALLY — the
/// leading flag token followed by exactly `expected_marker`, the independently expected
/// store path (asserted nonempty and absolute) — never guessed by splitting the line on
/// spaces and never scanned as flag text, so an owned root holding spaces or even the
/// flag's own text in its name cannot fail. `Some`: the arguments after the pair is
/// consumed; their tokens must carry no further cache flag in either exact form. `None`:
/// the line leads with no pinned pair and carries no cache flag text at all — a plain
/// unstamped call and a plain non-match. Any other shape — a misplaced flag, the equals
/// spelling, a wrong or unsafe marker, a second flag — is a refused record that panics,
/// naming the raw line. (A `$*` join gives no argv-boundary proof; the token checks are
/// on our own known verb tokens.)
fn stripped_call<'a>(raw_line: &'a str, expected_marker: &Path) -> Option<&'a str> {
    assert!(
        !expected_marker.as_os_str().is_empty(),
        "the expected marker path is nonempty"
    );
    assert!(
        expected_marker.is_absolute(),
        "the expected marker path is absolute: {}",
        expected_marker.display()
    );
    let stamped = format!("--cache-dir {} ", expected_marker.display());
    let Some(rest) = raw_line.strip_prefix(&stamped) else {
        if raw_line.contains("--cache-dir") {
            panic!(
                "the recorded pair must lead, naming exactly the expected marker ({}): {raw_line}",
                expected_marker.display()
            )
        }
        return None;
    };
    assert!(
        !rest
            .split_whitespace()
            .any(|t| t == "--cache-dir" || t.starts_with("--cache-dir=")),
        "a second cache flag reached the verbs: {raw_line}"
    );
    validate_retained_marker(expected_marker);
    Some(rest)
}

/// The actual matching route [`Traces::disk_probe_ran`] takes: a recorded `kubectl` start
/// is the disk probe exactly when the validated, pinned pair is consumed and what remains
/// is the probe's own arguments, verb-first and unchanged.
fn is_disk_probe_call(raw_line: &str, expected_marker: &Path) -> bool {
    stripped_call(raw_line, expected_marker) == Some(DISK_PROBE)
}

/// A throwaway machine: a `PATH` holding only the logging `kubectl`, and a
/// home, cache, configuration and age key of its own.
struct Sandbox {
    spawn: Spawn,
}

/// What one invocation left behind.
struct Traces {
    stderr: String,
    /// Every argument list `kubectl` was started with, one per line.
    kubectl: String,
    /// The marker this sandbox's own store names (ADR 0072): the independently expected
    /// path every recorded cache pair is pinned against.
    marker: PathBuf,
}

impl Traces {
    fn version_check_ran(&self) -> bool {
        self.stderr
            .contains(&format!("apprafter {SEEDED_RELEASE} is available"))
    }

    fn disk_probe_ran(&self) -> bool {
        self.kubectl
            .lines()
            .any(|l| is_disk_probe_call(l, &self.marker))
    }
}

impl Sandbox {
    fn new() -> Self {
        let spawn = Spawn::new().with_startup_checks();
        let kubectl = spawn.path("bin").join("kubectl");
        fs::write(&kubectl, logging_kubectl_script(&spawn.path("kubectl.log"))).unwrap();
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&kubectl, fs::Permissions::from_mode(0o755)).unwrap();
        }
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let seeded = format!(r#"{{"latest_tag":"{SEEDED_RELEASE}","fetched_at_secs":{now}}}"#);
        // `dirs::cache_dir()`: `$XDG_CACHE_HOME` on Linux, the home's `Library/Caches` on macOS.
        for cache in [
            spawn.path("cache"),
            spawn.home().join("Library").join("Caches"),
        ] {
            let at = cache.join("apprafter");
            fs::create_dir_all(&at).unwrap();
            fs::write(at.join("version-check.json"), &seeded).unwrap();
        }
        Sandbox { spawn }
    }

    fn path(&self, name: &str) -> PathBuf {
        self.spawn.path(name)
    }

    fn run(&self, args: &[&str]) -> Traces {
        let output = self
            .spawn
            .cmd(args)
            .current_dir(self.spawn.root())
            .output()
            .unwrap();
        Traces {
            stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
            kubectl: fs::read_to_string(self.path("kubectl.log")).unwrap_or_default(),
            marker: store_marker(&self.spawn.store()),
        }
    }
}

/// The control: a command that reads the cluster runs both checks, and the
/// sandbox sees each of them.
#[test]
fn a_cluster_command_runs_both_startup_checks_and_the_sandbox_sees_them() {
    for args in [&["platform", "status"][..], &["backup", "status"]] {
        let sandbox = Sandbox::new();
        let traces = sandbox.run(args);
        assert!(
            traces.version_check_ran(),
            "{args:?}: no newer-release notice on stderr: {}",
            traces.stderr
        );
        assert!(
            traces.disk_probe_ran(),
            "{args:?}: kubectl never ran the node-disk probe; it logged {:?}",
            traces.kubectl
        );
    }
}

/// `--help`, `--version`, `help` and an argument error are answered by clap
/// before any check could run: no `kubectl`, no notice.
#[test]
fn help_version_and_argument_errors_reach_no_cluster() {
    for args in [
        &["--help"][..],
        &["-h"],
        &["--version"],
        &["-V"],
        &["help"],
        &["help", "backup"],
        &["backup", "--help"],
        &["backup", "prune", "-h"],
        &["platform", "status", "--help"],
        &[],
        &["no-such-command"],
        &["backup", "prune", "--no-such-flag"],
    ] {
        let traces = Sandbox::new().run(args);
        assert!(
            traces.kubectl.is_empty(),
            "{args:?} started kubectl: {:?}",
            traces.kubectl
        );
        assert!(
            !traces.version_check_ran(),
            "{args:?} ran the version check: {}",
            traces.stderr
        );
    }
}

/// A command that only reads or writes this machine runs neither check.
#[test]
fn a_command_that_never_leaves_this_machine_reaches_no_cluster() {
    for args in [
        &["completion", "bash"][..],
        &["completion", "zsh"],
        &["target", "list"],
        &["target", "show"],
        &["plan"],
        &["login"],
        &["auth", "status"],
        &["app", "validate", "Application.cue"],
    ] {
        let traces = Sandbox::new().run(args);
        assert!(
            traces.kubectl.is_empty(),
            "{args:?} started kubectl: {:?}",
            traces.kubectl
        );
        assert!(
            !traces.version_check_ran(),
            "{args:?} ran the version check: {}",
            traces.stderr
        );
    }
}

// -------------------------------------------------------------------------
// The matching and fake-construction seams, verified directly on owned
// fixtures: no `Spawn`, no product binary, no environment of this process
// touched. These run the very validator/normalizer `disk_probe_ran` routes
// through and the very stand-in text `Sandbox` installs, against owned
// no-secret marker fixtures.
// -------------------------------------------------------------------------

/// An owned no-secret fixture store: `<dir>/<tag>/run/kubectl-no-cache`, created as the
/// ordinary empty file the marker's preparation retains. `tag` may hold spaces — and even
/// the flag's own text: the matching seam must never guess a path out of a `$*` line by
/// splitting on them, nor scan the marker's path as flag tokens.
fn owned_marker(dir: &Path, tag: &str) -> PathBuf {
    let marker = store_marker(&dir.join(tag));
    fs::create_dir_all(marker.parent().unwrap()).unwrap();
    fs::write(&marker, b"").unwrap();
    marker
}

/// Runs the owned fake by its ABSOLUTE path and waits BOUNDED: the fake is builtins-only
/// and must exit at once; a child still running at the deadline is killed and waited
/// (single PID only — no process-group claim) instead of hanging the test. stdout and
/// stderr are FILE-backed under the owned fixture dir, so output volume can never fill a
/// pipe. No environment is set or overridden.
fn run_bounded(
    fake: &Path,
    args: &[std::ffi::OsString],
    out_dir: &Path,
) -> (std::process::ExitStatus, String, String) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    let stdout_path = out_dir.join("bounded-stdout");
    let stderr_path = out_dir.join("bounded-stderr");
    let stdout = fs::File::create(&stdout_path).expect("bounded stdout file");
    let stderr = fs::File::create(&stderr_path).expect("bounded stderr file");
    let mut child = std::process::Command::new(fake)
        .args(args)
        .stdout(std::process::Stdio::from(stdout))
        .stderr(std::process::Stdio::from(stderr))
        .spawn()
        .expect("spawn the owned fake");
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                return (
                    status,
                    fs::read_to_string(&stdout_path).expect("bounded stdout"),
                    fs::read_to_string(&stderr_path).expect("bounded stderr"),
                );
            }
            Ok(None) if std::time::Instant::now() >= deadline => {
                // Deadline reached with no exit: kill, then reap — every outcome
                // reported literally. A kill failure is NEVER followed by a wait (no
                // unbounded wait after a known kill failure); any cleanup failure fails
                // the test explicitly instead of passing.
                match child.kill() {
                    Ok(()) => match child.wait() {
                        Ok(killed_status) => panic!(
                            "the owned fake did not exit within 10 s; killed and reaped \
                             (final exit {killed_status:?})"
                        ),
                        Err(wait_error) => panic!(
                            "the owned fake did not exit within 10 s; the kill succeeded \
                             but reaping it failed: {wait_error}"
                        ),
                    },
                    Err(kill_error) => panic!(
                        "the owned fake did not exit within 10 s and kill failed \
                         ({kill_error}); no wait is attempted after a known kill failure"
                    ),
                }
            }
            Ok(None) => std::thread::sleep(std::time::Duration::from_millis(5)),
            Err(wait_error) => {
                // The wait itself failed. Attempt to leave no unreaped child — kill
                // and, if the kill succeeded, reap — then fail with the ORIGINAL wait
                // error and the literal kill/reap outcomes.
                let kill_outcome = child.kill();
                let reap_outcome = match kill_outcome {
                    Ok(()) => Some(child.wait()),
                    Err(_) => None,
                };
                panic!(
                    "could not wait for the owned fake (original wait error: \
                     {wait_error}); kill outcome: {kill_outcome:?}; reap outcome: \
                     {reap_outcome:?}"
                );
            }
        }
    }
}

/// The recorded `$*` line of a stamped probe: the pair leads, naming `marker`.
fn stamped_probe_line(marker: &Path) -> String {
    format!("--cache-dir {} {DISK_PROBE}", marker.display())
}

/// The pair leads with exactly the expected marker; what the consumed pair leaves is
/// exactly the probe's verbs — nothing added, nothing dropped.
#[test]
fn a_stamped_probe_line_normalizes_to_exactly_the_probe_verbs() {
    let dir = tempfile::tempdir().unwrap();
    let marker = owned_marker(dir.path(), "apprafter-config");
    let line = stamped_probe_line(&marker);
    assert_eq!(stripped_call(&line, &marker), Some(DISK_PROBE));
    assert!(is_disk_probe_call(&line, &marker));
}

/// A marker path with spaces in the owned root matches as the exact expected prefix,
/// never by whitespace-splitting the recorded line.
#[test]
fn a_stamped_probe_from_an_owned_root_with_spaces_needs_no_whitespace_guessing() {
    let dir = tempfile::tempdir().unwrap();
    let marker = owned_marker(dir.path(), "owned root with spaces");
    let line = stamped_probe_line(&marker);
    assert_eq!(stripped_call(&line, &marker), Some(DISK_PROBE));
    assert!(is_disk_probe_call(&line, &marker));
}

/// A call without the pair is a plain non-match, not a refusal: the record keeps such
/// lines and the probe simply was not seen in them.
#[test]
fn a_call_without_a_cache_pair_stays_a_plain_non_match() {
    let dir = tempfile::tempdir().unwrap();
    let marker = owned_marker(dir.path(), "apprafter-config");
    assert_eq!(stripped_call(DISK_PROBE, &marker), None);
    assert!(!is_disk_probe_call(DISK_PROBE, &marker));
}

/// A validly stamped call that is not the probe stays a non-match: nothing is skipped.
#[test]
fn a_stamped_call_with_other_verbs_is_no_disk_probe() {
    let dir = tempfile::tempdir().unwrap();
    let marker = owned_marker(dir.path(), "apprafter-config");
    let line = format!("--cache-dir {} get services -o json", marker.display());
    assert_eq!(stripped_call(&line, &marker), Some("get services -o json"));
    assert!(!is_disk_probe_call(&line, &marker));
}

#[test]
#[should_panic(expected = "a second cache flag reached the verbs")]
fn a_second_cache_flag_is_counted_and_refused_before_any_token_is_consumed() {
    let dir = tempfile::tempdir().unwrap();
    let marker = owned_marker(dir.path(), "apprafter-config");
    let line = format!(
        "--cache-dir {m} --cache-dir {m} {DISK_PROBE}",
        m = marker.display()
    );
    is_disk_probe_call(&line, &marker);
}

#[test]
#[should_panic(expected = "naming exactly the expected marker")]
fn an_equals_spelled_cache_flag_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let marker = owned_marker(dir.path(), "apprafter-config");
    let line = format!("--cache-dir={} {DISK_PROBE}", marker.display());
    is_disk_probe_call(&line, &marker);
}

#[test]
#[should_panic(expected = "naming exactly the expected marker")]
fn a_pair_naming_another_owned_marker_is_refused_by_the_independent_pin() {
    let dir = tempfile::tempdir().unwrap();
    let marker = owned_marker(dir.path(), "apprafter-config");
    let other = owned_marker(dir.path(), "another-store");
    let line = format!("--cache-dir {} {DISK_PROBE}", other.display());
    is_disk_probe_call(&line, &marker);
}

/// `[-f]` follows links and is nobody's authority here: a symlink AT the expected marker
/// path is refused on the no-follow read, and the link and its target are untouched.
#[test]
fn a_symlinked_marker_is_refused_no_follow_and_left_untouched() {
    let dir = tempfile::tempdir().unwrap();
    let marker = owned_marker(dir.path(), "apprafter-config");
    let target = dir.path().join("elsewhere");
    fs::write(&target, b"the link's target").unwrap();
    fs::remove_file(&marker).unwrap();
    std::os::unix::fs::symlink(&target, &marker).unwrap();
    let line = stamped_probe_line(&marker);
    let refused = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        is_disk_probe_call(&line, &marker)
    }));
    assert!(refused.is_err(), "a symlinked marker is refused");
    assert_eq!(
        fs::read(&target).unwrap(),
        b"the link's target",
        "the link stands and its bytes are untouched"
    );
}

/// A non-empty file at the expected marker path is refused too, byte for byte untouched:
/// the seam judges, it never repairs or rewrites.
#[test]
fn a_nonempty_marker_is_refused_and_left_byte_for_byte_untouched() {
    let dir = tempfile::tempdir().unwrap();
    let marker = owned_marker(dir.path(), "apprafter-config");
    fs::write(&marker, b"cached").unwrap();
    let line = stamped_probe_line(&marker);
    let refused = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        is_disk_probe_call(&line, &marker)
    }));
    assert!(refused.is_err(), "a nonempty marker is refused");
    assert_eq!(fs::read(&marker).unwrap(), b"cached", "bytes untouched");
}

/// The installed stand-in, run by its owned absolute path (builtins only, no `Spawn`, no
/// `HOME`/`PATH` change): a stamped probe leaves its raw `$*` line — pair included — and
/// the matching seam takes it; a pair-less call still logs its raw argv and stays a plain
/// non-match.
#[test]
fn the_logging_fake_records_the_stamped_pair_for_the_matching_seam() {
    let dir = tempfile::tempdir().unwrap();
    let marker = owned_marker(dir.path(), "apprafter-config");
    let log = dir.path().join("kubectl.log");
    let fake = dir.path().join("kubectl");
    fs::write(&fake, logging_kubectl_script(&log)).unwrap();
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&fake, fs::Permissions::from_mode(0o755)).unwrap();
    }
    let verbs = [
        "get",
        "platformstack",
        "default",
        "-n",
        "apprafter-system",
        "-o",
        "json",
    ];
    let mut stamped = vec![std::ffi::OsString::from("--cache-dir")];
    stamped.push(marker.as_os_str().to_os_string());
    stamped.extend(verbs.iter().map(std::ffi::OsString::from));
    let (status, stdout, stderr) = run_bounded(&fake, &stamped, dir.path());
    assert!(
        !status.success(),
        "the logging fake always fails: {stdout}\n{stderr}"
    );
    let logged = fs::read_to_string(&log).unwrap();
    let first = logged.lines().next().expect("the stamped call's line");
    assert!(
        first.starts_with(&format!("--cache-dir {}", marker.display())),
        "the raw argv is logged with the pair: {first}"
    );
    assert!(is_disk_probe_call(first, &marker), "{first}");

    let bare: Vec<std::ffi::OsString> = verbs.iter().map(std::ffi::OsString::from).collect();
    let (status, stdout, stderr) = run_bounded(&fake, &bare, dir.path());
    assert!(
        !status.success(),
        "the logging fake always fails: {stdout}\n{stderr}"
    );
    let logged = fs::read_to_string(&log).unwrap();
    let mut lines = logged.lines();
    assert!(is_disk_probe_call(lines.next().unwrap(), &marker));
    assert_eq!(
        stripped_call(lines.next().unwrap(), &marker),
        None,
        "the pair-less record is a plain non-match: {logged}"
    );
    assert_eq!(lines.next(), None, "one line per call: {logged}");
}

/// The exact pinned prefix handles an owned root whose name holds spaces AND the flag's
/// own text: the marker path is never guessed by splitting and never scanned as flag
/// tokens.
#[test]
fn a_marker_path_holding_flag_text_and_spaces_still_matches_its_exact_prefix() {
    let dir = tempfile::tempdir().unwrap();
    let marker = owned_marker(dir.path(), "an owned --cache-dir root with spaces");
    let line = stamped_probe_line(&marker);
    assert_eq!(stripped_call(&line, &marker), Some(DISK_PROBE));
    assert!(is_disk_probe_call(&line, &marker));
}

/// A cache flag misplaced in the arguments — no pinned leading pair — is a refused
/// record, not a plain non-match.
#[test]
#[should_panic(expected = "naming exactly the expected marker")]
fn a_cache_flag_outside_the_pinned_leading_pair_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let marker = owned_marker(dir.path(), "apprafter-config");
    let line = format!("get platformstack --cache-dir {} -o json", marker.display());
    is_disk_probe_call(&line, &marker);
}
