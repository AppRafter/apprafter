// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! Integration tests for `cli_core::kubectl_cache::process_env` — the explicit legacy
//! kubectl acquisition boundary (WI-866, ADR 0072).
//!
//! Every fixture is a temp directory this test created and owns. The parent test process
//! never touches its own environment (`APPRAFTER_CONFIG_DIR` included) and never resolves a
//! default or real store root: the ambient-boundary proofs re-invoke this same test binary
//! as a child harness whose `APPRAFTER_CONFIG_DIR` the parent controls through
//! `Command::env` — child-side only — and which always points at an owned fixture (an
//! absolute one, or a relative one with the child's working directory set to the fixture),
//! so the absent/empty override and Windows platform-default policies are proven against
//! the pure seams instead. The synthetic roots of the pure-seam tests are path strings
//! only: the pure policy touches no filesystem.
//!
//! Platform truth, without over-claiming:
//!
//! - Unix-gated (`#[cfg(unix)]`): the owned shell-script fake and every spawn proof, and
//!   the removed-cwd scenarios — a `getcwd` failure after `rmdir` of the process's own
//!   working directory is Unix filesystem semantics; Windows cannot remove its own working
//!   directory this way. Windows conditional-cwd behavior therefore stays unverified here,
//!   and nothing is asserted by expectation. A native Windows executable/spawn proof
//!   remains an explicit future gate: batch quoting and argv semantics are not verified in
//!   this file.
//! - Portable (every target): the pure-seam policy assertions, the unsafe-marker refusal,
//!   the factory construction/refusal/path assertions, the harness snapshot child tests
//!   and the harness itself.
//! - The `#[cfg(windows)]` blocks in this file are compiled by no gate on this Linux host:
//!   neither compiled nor run here, unverified until a Windows gate executes them. On
//!   Linux the production dispatch executes the Unix policy, so the Windows-default
//!   assertions live in `cfg(windows)` resolver tests; nothing here claims the Linux run
//!   exercises the Windows branch.
//!
//! The test-only harness keys live in this file alone — harness control, not a product
//! knob. Owned children are waited bounded: the outer harness deadline exceeds the inner
//! fake deadline plus a cleanup allowance; kill and wait failures are reported, never
//! silent. That bound is a direct-child best effort — the owned fake spawns no children of
//! its own — not a universal descendant-death or OS-level wait bound.

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use cli_core::kubectl_cache::process_env::{
    command, command_from_location, snapshot_location, ProcessEnvError,
};
use cli_core::kubectl_cache::{
    marker_location_for_explicit_root, marker_location_for_legacy_process_env, prepare_marker,
    MarkerLocationError, MarkerPrepareError, MarkerProblem, MarkerRootKind, MARKER_FILE_NAME,
};

/// Synthetic absolute roots for the pure-seam tests: absolute only on their own platform
/// (`Path::is_absolute` is the exact predicate the policy applies), and never touched on the
/// filesystem — the pure policy only resolves paths.
#[cfg(not(windows))]
const SYNTH_ROOT: &str = "/synth/legacy";
#[cfg(windows)]
const SYNTH_ROOT: &str = r"C:\synth\legacy";
#[cfg(not(windows))]
const SYNTH_OTHER: &str = "/synth/other";
#[cfg(windows)]
const SYNTH_OTHER: &str = r"C:\synth\other";
/// A target-correct synthetic absolute machine-local data dir: supplied to the pure legacy
/// resolver so the Windows platform-default branch (absent/empty override) can resolve on
/// its own platform instead of refusing with `WindowsLocalDataUnavailable`; ignored by the
/// Unix dispatch.
#[cfg(not(windows))]
const SYNTH_LOCAL: &str = "/synth/local";
#[cfg(windows)]
const SYNTH_LOCAL: &str = r"C:\synth\local";

/// The child harness's test-only keys: directive, result file, fake binary. Spelled here
/// only; the parent sets them on the child alone.
const HARNESS_KEY: &str = "APPRAFTER_WI866_PROCESS_ENV_HARNESS";
const HARNESS_OUT: &str = "APPRAFTER_WI866_PROCESS_ENV_HARNESS_OUT";
const HARNESS_FAKE: &str = "APPRAFTER_WI866_PROCESS_ENV_HARNESS_FAKE";
/// The harness test's name, passed as the child's test filter.
const HARNESS_TEST_NAME: &str = "process_env_subprocess_harness";
/// The override the child harness always runs under: an owned fixture, never absent, never
/// a real or default root.
#[cfg(unix)]
const CHILD_RELATIVE_OVERRIDE: &str = "rel-override";

/// The inner deadline: how long an owned fake child may run before it is killed and
/// waited.
const FAKE_CHILD_LIMIT_SECS: u64 = 15;
/// Cleanup allowance: killing and waiting a child at its deadline must fit inside the gap
/// between the inner and outer deadlines.
const CLEANUP_ALLOWANCE_SECS: u64 = 10;
/// The outer deadline: how long the harness child may run. It must exceed the inner fake
/// deadline plus the cleanup allowance, so the harness can never be killed at the outer
/// deadline while its own fake child is still inside the inner one.
const HARNESS_CHILD_LIMIT_SECS: u64 = FAKE_CHILD_LIMIT_SECS + CLEANUP_ALLOWANCE_SECS + 20;
const _: () = assert!(
    HARNESS_CHILD_LIMIT_SECS > FAKE_CHILD_LIMIT_SECS + CLEANUP_ALLOWANCE_SECS,
    "the outer harness deadline must exceed the inner fake deadline plus the cleanup allowance"
);

// -------------------------------------------------------------------------
// Owned children: bounded waits with cleanup on every path
// -------------------------------------------------------------------------

/// An owned child this harness spawned, cleaned up on every path — normal return, deadline,
/// poll error or unwind. Dropping a still-running child kills it and waits once; the owned
/// fake spawns no children of its own, so this is direct-child cleanup, best effort, with
/// kill or wait failures reported and never silenced.
struct OwnedChild(std::process::Child);

impl OwnedChild {
    /// Spawns `command`, naming it `label` in every failure. Retries briefly
    /// on `ExecutableFileBusy` (`ETXTBSY`) when a sibling test thread forks
    /// while a fixture script is being closed.
    fn spawn(command: &mut Command, label: &'static str) -> Self {
        for attempt in 0..20 {
            match command.spawn() {
                Ok(child) => return Self(child),
                Err(error)
                    if error.kind() == std::io::ErrorKind::ExecutableFileBusy && attempt < 19 =>
                {
                    std::thread::sleep(Duration::from_millis(5));
                }
                Err(error) => panic!("{label} failed to spawn: {error}"),
            }
        }
        unreachable!("loop returns or panics")
    }

    /// Waits bounded: polls for exit; at the deadline kills and waits, then fails the test
    /// with the cleanup report; a failed status poll is also cleaned up before failing.
    /// Bounds this direct child only — not a universal descendant or OS-level wait bound.
    fn wait_bounded(mut self, limit: Duration, label: &'static str) -> std::process::ExitStatus {
        let deadline = Instant::now() + limit;
        loop {
            match self.0.try_wait() {
                Ok(Some(status)) => return status,
                Ok(None) if Instant::now() >= deadline => {
                    let cleanup = self.kill_and_wait();
                    panic!("{label} exceeded the {limit:?} deadline; cleanup: {cleanup}");
                }
                Ok(None) => std::thread::sleep(Duration::from_millis(20)),
                Err(error) => {
                    let cleanup = self.kill_and_wait();
                    panic!("{label} status poll failed: {error}; cleanup: {cleanup}");
                }
            }
        }
    }

    /// Kills the child and waits for it, spelling out every failure instead of dropping
    /// one on the floor.
    fn kill_and_wait(&mut self) -> String {
        let mut report = String::from("kill ");
        match self.0.kill() {
            Ok(()) => report.push_str("ok"),
            Err(error) => report.push_str(&format!("failed: {error}")),
        }
        match self.0.wait() {
            Ok(status) => report.push_str(&format!("; wait ok: {status}")),
            Err(error) => report.push_str(&format!("; wait failed: {error}")),
        }
        report
    }
}

impl Drop for OwnedChild {
    fn drop(&mut self) {
        // A path that did not already reap the child (unwind, early return): kill and
        // wait, failures printed, never silenced.
        if matches!(self.0.try_wait(), Ok(None) | Err(_)) {
            eprintln!("owned child cleaned up on drop: {}", self.kill_and_wait());
        }
    }
}

/// Spawns `command` as an owned child and waits bounded: `limit_secs` is the inner fake
/// deadline or the outer harness deadline — the caller names which, and the outer must
/// exceed the inner plus [`CLEANUP_ALLOWANCE_SECS`] (const-asserted above).
fn run_owned_bounded(
    command: &mut Command,
    limit_secs: u64,
    label: &'static str,
) -> std::process::ExitStatus {
    OwnedChild::spawn(command, label).wait_bounded(Duration::from_secs(limit_secs), label)
}

// -------------------------------------------------------------------------
// Fixtures
// -------------------------------------------------------------------------

/// A fake child the test wrote into its own fixture: an owned absolute shell script that
/// prints every argument it received into the file whose absolute path is baked into its
/// content. Unix-only: the shell-fake spawn proofs are `cfg(unix)`; a native Windows
/// executable proof (whose batch quoting and argv semantics this file does not verify) is
/// an explicit future gate.
#[cfg(unix)]
fn write_argv_fake(dir: &Path, argv_out: &Path) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let path = dir.join("argv-fake-child");
    std::fs::write(
        &path,
        format!(
            "#!/bin/sh\n{{\n  for a in \"$@\"; do printf '%s\\n' \"$a\"; done\n}} > '{}'\n",
            argv_out.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    path
}

/// Squats an unsafe entry at the marker path and returns the refusal the validator owes
/// for it: a dangling symlink on Unix, a non-empty file on Windows (that Windows branch is
/// not compiled on this Linux host — no Windows compilation gate — and is eye-reviewed
/// only).
fn squat_unsafe_marker(marker: &Path) -> MarkerProblem {
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(marker.with_extension("squatted-target"), marker).unwrap();
        MarkerProblem::Symlink
    }
    #[cfg(windows)]
    {
        std::fs::write(marker, b"occupied").unwrap();
        MarkerProblem::NotEmpty { len: 8 }
    }
}

/// Spawns this test binary in harness mode and returns its result lines. The child's
/// `APPRAFTER_CONFIG_DIR` is set here — on the child alone — and always names an owned
/// fixture (absolute, or relative with the child's working directory pinned to the
/// fixture); the parent's own environment is never read or written. Stdout and stderr go
/// to a log inside the fixture, so a failed child leaves its story there instead of
/// blocking on a full pipe. The child is waited bounded under the outer deadline, which
/// exceeds the inner fake deadline plus the cleanup allowance.
fn run_harness(
    fixture: &Path,
    directive: &str,
    config_dir: &OsStr,
    child_cwd: Option<&Path>,
    fake: Option<&Path>,
) -> Vec<String> {
    let out = fixture.join("harness-out");
    let exe = std::env::current_exe().expect("this test binary's path");
    let log = std::fs::File::create(fixture.join("harness-child.log")).expect("harness log");
    let mut cmd = Command::new(exe);
    cmd.arg(HARNESS_TEST_NAME)
        .env(HARNESS_KEY, directive)
        .env(HARNESS_OUT, &out)
        .env("APPRAFTER_CONFIG_DIR", config_dir)
        .stdin(Stdio::null())
        .stdout(Stdio::from(log.try_clone().expect("harness log clone")))
        .stderr(Stdio::from(log));
    if let Some(fake) = fake {
        cmd.env(HARNESS_FAKE, fake);
    }
    if let Some(cwd) = child_cwd {
        cmd.current_dir(cwd);
    }
    let status = run_owned_bounded(&mut cmd, HARNESS_CHILD_LIMIT_SECS, "harness child");
    assert!(
        status.success(),
        "the harness child failed ({status}); its log is in the fixture"
    );
    std::fs::read_to_string(&out)
        .expect("the harness child wrote its result file")
        .lines()
        .map(str::to_owned)
        .collect()
}

// -------------------------------------------------------------------------
// The child harness (production wrapper under a parent-controlled ambient env)
// -------------------------------------------------------------------------

/// (Child only, Unix) closes the child's own working directory: chdir into an owned temp
/// dir, remove it beneath the child, and confirm `getcwd` now fails. Unix filesystem
/// semantics — Windows cannot remove its own working directory this way — so both the
/// helper and the harness arms that call it are `cfg(unix)`.
#[cfg(unix)]
fn close_own_cwd() {
    let dir = tempfile::tempdir().unwrap();
    std::env::set_current_dir(dir.path()).unwrap();
    std::fs::remove_dir(dir.path()).unwrap();
    assert!(
        std::env::current_dir().is_err(),
        "the child's working directory should be gone: getcwd must fail"
    );
}

/// The subprocess harness. Run in the normal suite (no key set) it returns at once; when
/// the parent re-invokes this binary with the harness key, it calls the production wrapper
/// under the ambient environment the parent gave it and writes a one-line outcome —
/// `location <path>`, `command ...` or `error ...` — to the result file. The removed-cwd
/// arms are Unix semantics (see [`close_own_cwd`]) and exist only on Unix.
#[test]
fn process_env_subprocess_harness() {
    let Ok(directive) = std::env::var(HARNESS_KEY) else {
        return;
    };
    let out = PathBuf::from(std::env::var(HARNESS_OUT).expect("harness out path"));
    let snapshot = || match snapshot_location() {
        Ok(location) => format!("location {}", location.path().display()),
        Err(error) => format!("error\n{error}"),
    };
    let factory = || {
        let fake = PathBuf::from(std::env::var(HARNESS_FAKE).expect("harness fake path"));
        match command(&fake) {
            Ok(mut cmd) => {
                let stamped = cmd
                    .get_args()
                    .map(|a| a.to_string_lossy().into_owned())
                    .collect::<Vec<_>>();
                let status =
                    run_owned_bounded(&mut cmd, FAKE_CHILD_LIMIT_SECS, "fixture fake child");
                format!("command\n{}\nexit {status}", stamped.join("\n"))
            }
            Err(error) => format!("error\n{error}"),
        }
    };
    let payload = match directive.as_str() {
        "snapshot" => snapshot(),
        "command" => factory(),
        #[cfg(unix)]
        "snapshot_closed_cwd" => {
            close_own_cwd();
            snapshot()
        }
        #[cfg(unix)]
        "command_closed_cwd" => {
            close_own_cwd();
            factory()
        }
        other => format!("error\nunknown harness directive {other}"),
    };
    std::fs::write(&out, payload).expect("harness result written");
}

// -------------------------------------------------------------------------
// The ambient boundary, proven in a child process
// -------------------------------------------------------------------------

/// The real ambient boundary reads the child's `APPRAFTER_CONFIG_DIR` once and resolves the
/// marker under the owned absolute fixture — on Unix the explicit-override policy, on
/// Windows the non-empty-override branch (same policy function); the machine-local data dir
/// is not even consulted for an override. Portable: runs on Windows too.
#[test]
fn the_child_boundary_snapshots_an_absolute_override_under_the_owned_fixture() {
    let fixture = tempfile::tempdir().unwrap();
    let lines = run_harness(
        fixture.path(),
        "snapshot",
        fixture.path().as_os_str(),
        None,
        None,
    );
    let expected = fixture
        .path()
        .join("run")
        .join(MARKER_FILE_NAME)
        .display()
        .to_string();
    assert_eq!(lines, vec![format!("location {expected}")]);
}

/// The strongest cwd proof (Unix): the child's working directory is gone — `getcwd` fails
/// — yet an absolute override snapshots fine, because the boundary captures the working
/// directory only when the resolved root is relative. Unix filesystem semantics; the
/// Windows conditional-cwd case stays unverified rather than asserted by expectation.
#[cfg(unix)]
#[test]
fn an_absolute_override_is_snapshotted_even_when_the_childs_cwd_is_gone() {
    let fixture = tempfile::tempdir().unwrap();
    let lines = run_harness(
        fixture.path(),
        "snapshot_closed_cwd",
        fixture.path().as_os_str(),
        None,
        None,
    );
    let expected = fixture
        .path()
        .join("run")
        .join(MARKER_FILE_NAME)
        .display()
        .to_string();
    assert_eq!(lines, vec![format!("location {expected}")]);
}

/// A relative override needs the child's real working directory as its anchor (Unix): the
/// child runs with its cwd pinned to the owned fixture, the marker is prepared under the
/// anchored root inside the fixture, and the spawned fake child received exactly the cache
/// pair with that absolute path.
#[cfg(unix)]
#[test]
fn the_child_boundary_anchors_a_relative_override_against_the_childs_own_cwd() {
    let fixture = tempfile::tempdir().unwrap();
    let argv_out = fixture.path().join("argv-out");
    let fake = write_argv_fake(fixture.path(), &argv_out);
    let lines = run_harness(
        fixture.path(),
        "command",
        OsStr::new(CHILD_RELATIVE_OVERRIDE),
        Some(fixture.path()),
        Some(&fake),
    );
    let marker = fixture
        .path()
        .join(CHILD_RELATIVE_OVERRIDE)
        .join("run")
        .join(MARKER_FILE_NAME);
    assert!(
        marker.is_file(),
        "the marker is prepared inside the owned fixture"
    );
    let expected_marker = marker.canonicalize().unwrap();
    assert_eq!(
        std::fs::read_to_string(&argv_out).unwrap(),
        format!("--cache-dir\n{}\n", expected_marker.display()),
        "the fake child ran with exactly the mandatory cache pair"
    );
    assert!(
        lines.first().is_some_and(|first| first == "command"),
        "the factory produced a command and ran it: {lines:?}"
    );
}

/// A relative override with no usable working directory is a typed refusal (Unix) — the
/// boundary captures the cwd only when it is needed, and its failure is retained as the
/// cause, with no fallback and nothing created.
#[cfg(unix)]
#[test]
fn a_relative_override_without_a_usable_cwd_refuses_in_typed_failure() {
    let fixture = tempfile::tempdir().unwrap();
    let lines = run_harness(
        fixture.path(),
        "snapshot_closed_cwd",
        OsStr::new(CHILD_RELATIVE_OVERRIDE),
        None,
        None,
    );
    assert_eq!(lines.first().map(String::as_str), Some("error"));
    assert!(
        lines.iter().any(|line| line.contains("working directory")),
        "the typed cwd cause survives: {lines:?}"
    );
    assert!(
        !fixture.path().join(CHILD_RELATIVE_OVERRIDE).exists(),
        "the refusal preceded any preparation: nothing was created"
    );
}

/// The factory refuses the same way with nothing to spawn (Unix): the fake binary is
/// registered with the child, the child's cwd is gone, the override is relative — no
/// command is built, and the fake child never runs (its argv file never appears). The
/// explicit fail-closed no-fake-spawn negative case.
#[cfg(unix)]
#[test]
fn the_factory_fails_closed_without_a_usable_cwd_and_spawns_nothing() {
    let fixture = tempfile::tempdir().unwrap();
    let argv_out = fixture.path().join("argv-out");
    let fake = write_argv_fake(fixture.path(), &argv_out);
    let lines = run_harness(
        fixture.path(),
        "command_closed_cwd",
        OsStr::new(CHILD_RELATIVE_OVERRIDE),
        None,
        Some(&fake),
    );
    assert_eq!(lines.first().map(String::as_str), Some("error"));
    assert!(
        !argv_out.exists(),
        "fail before the fake child: nothing was spawned"
    );
    assert!(
        !fixture.path().join(CHILD_RELATIVE_OVERRIDE).exists(),
        "no marker was prepared either"
    );
}

// -------------------------------------------------------------------------
// The prepared factory over pure seams (no ambient reads at all)
// -------------------------------------------------------------------------

/// The pure legacy seam collapses an absent and an empty override to the same platform
/// default — the exact collapse `config_root_from_override` performs — and keeps a
/// non-empty override verbatim. A Windows-valid synthetic machine-local dir is supplied
/// because the Windows platform-default branch needs one to resolve (`None` there is a
/// guaranteed typed refusal, covered separately by a genuine `cfg(windows)` resolver
/// test); the Unix dispatch ignores it. This dispatch executes the Unix policy on Linux —
/// the Windows-default assertions are `cfg(windows)` here and do not run on Linux.
#[test]
fn the_pure_legacy_seam_collapses_absent_and_empty_overrides_and_keeps_nonempty_verbatim() {
    let local = Path::new(SYNTH_LOCAL);
    let absent =
        marker_location_for_legacy_process_env(Path::new(SYNTH_ROOT), None, Some(local), None)
            .unwrap();
    let empty =
        marker_location_for_legacy_process_env(Path::new(SYNTH_ROOT), Some(""), Some(local), None)
            .unwrap();
    assert_eq!(absent, empty);
    #[cfg(not(windows))]
    {
        // The Unix dispatch: the platform default lands under the root itself.
        assert_eq!(absent.kind(), MarkerRootKind::ConfigRoot);
        assert_eq!(
            absent.path(),
            Path::new(SYNTH_ROOT).join("run").join(MARKER_FILE_NAME)
        );
    }
    #[cfg(windows)]
    {
        // The Windows platform-default policy: under the machine-local data dir's store
        // tag, with the local dir itself as the declared managed base.
        assert_eq!(absent.kind(), MarkerRootKind::WindowsLocalData);
        assert_eq!(absent.base(), local);
        let expected = local
            .join("apprafter")
            .join("run")
            .join(synth_store_tag(SYNTH_ROOT))
            .join(MARKER_FILE_NAME);
        assert_eq!(absent.path(), expected);
    }
    // A non-empty explicit override still lands under the supplied root itself, on every
    // platform, with the machine-local dir unconsulted.
    let nonempty = marker_location_for_legacy_process_env(
        Path::new(SYNTH_OTHER),
        Some(SYNTH_OTHER),
        Some(local),
        None,
    )
    .unwrap();
    assert_eq!(nonempty.kind(), MarkerRootKind::ConfigRoot);
    assert_eq!(
        nonempty,
        marker_location_for_explicit_root(Path::new(SYNTH_OTHER), None).unwrap()
    );
    assert_eq!(
        nonempty.path(),
        Path::new(SYNTH_OTHER).join("run").join(MARKER_FILE_NAME)
    );
}

/// The Windows platform-default branch without a machine-local data dir is a typed refusal
/// through a genuine resolver call — `marker_location_for_legacy_process_env` with `None`
/// — not a constructed error enum. Not compiled on this Linux host (no Windows
/// compilation gate): unverified here, eye-reviewed only.
#[cfg(windows)]
#[test]
fn the_windows_default_without_local_data_refuses_through_the_real_resolver() {
    let error = marker_location_for_legacy_process_env(Path::new(SYNTH_ROOT), None, None, None)
        .unwrap_err();
    assert_eq!(error, MarkerLocationError::WindowsLocalDataUnavailable);
}

/// The store tag exactly as the policy computes it — first four SHA-256 bytes of the
/// root's lossy OS string as eight lowercase hex characters — recomputed here to assert
/// the Windows-default path policy; the policy code itself stays in cli-core.
#[cfg(windows)]
fn synth_store_tag(root: &str) -> String {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(root.as_bytes());
    digest[..4].iter().map(|b| format!("{b:02x}")).collect()
}

/// An absolute root needs no anchor: the pure seam resolves it with no working directory at
/// all — the shape the boundary relies on when it skips the cwd capture. (That the real
/// lookup is skipped even when it would fail is proven by the Unix-gated closed-cwd
/// harness tests.)
#[test]
fn the_pure_legacy_seam_skips_the_working_directory_for_an_absolute_root() {
    let marker = marker_location_for_legacy_process_env(
        Path::new(SYNTH_ROOT),
        Some(SYNTH_ROOT),
        Some(Path::new(SYNTH_LOCAL)),
        None,
    )
    .unwrap();
    assert_eq!(
        marker.path(),
        Path::new(SYNTH_ROOT).join("run").join(MARKER_FILE_NAME)
    );
}

/// The factory path is identical through the seam and the prepared handle, and the command
/// carries nothing beyond the mandatory pair: the program is kept exactly as given (never
/// PATH-resolved or probed — it names no existing binary at all), the argv is exactly one
/// `--cache-dir <marker path>` pair, and no environment or working directory is set on the
/// caller's behalf. Portable.
#[test]
fn the_factory_path_is_shared_and_the_command_is_exactly_the_cache_pair() {
    let fixture = tempfile::tempdir().unwrap();
    let location = marker_location_for_explicit_root(fixture.path(), None).unwrap();
    let absent_program = fixture.path().join("no-such-binary-anywhere");
    let via_seam = command_from_location(&location, &absent_program).unwrap();
    let direct = prepare_marker(&location).unwrap().command(&absent_program);
    assert_eq!(via_seam.get_program(), direct.get_program());
    assert_eq!(
        via_seam.get_args().collect::<Vec<_>>(),
        direct.get_args().collect::<Vec<_>>()
    );
    let expected = vec![
        OsString::from("--cache-dir"),
        location.path().as_os_str().to_owned(),
    ];
    assert_eq!(
        via_seam.get_args().map(OsString::from).collect::<Vec<_>>(),
        expected,
        "exactly one nonempty --cache-dir pair"
    );
    assert_eq!(
        via_seam.get_program(),
        absent_program.as_os_str(),
        "the chosen binary is preserved literally"
    );
    assert!(
        via_seam.get_envs().next().is_none(),
        "no environment beyond the caller's own"
    );
    assert!(
        via_seam.get_current_dir().is_none(),
        "no working directory chosen on the caller's behalf"
    );
    // The stdio stays the caller's own: stable `std` exposes no getter for a configured
    // stream, and the factory touches none of them.
}

/// A relative root anchored at snapshot time stays anchored (Unix, spawn proof): after the
/// command's working directory is later pointed somewhere else entirely, the spawned fake
/// child still receives the cache pair with the originally anchored absolute marker path.
#[cfg(unix)]
#[test]
fn the_anchored_marker_survives_a_later_command_current_dir_change() {
    let anchor = tempfile::tempdir().unwrap();
    let elsewhere = tempfile::tempdir().unwrap();
    let argv_out = anchor.path().join("argv-out");
    let fake = write_argv_fake(anchor.path(), &argv_out);
    let location = marker_location_for_legacy_process_env(
        Path::new(CHILD_RELATIVE_OVERRIDE),
        Some(CHILD_RELATIVE_OVERRIDE),
        None,
        Some(anchor.path()),
    )
    .unwrap();
    let marker = anchor
        .path()
        .join(CHILD_RELATIVE_OVERRIDE)
        .join("run")
        .join(MARKER_FILE_NAME);
    let mut cmd = command_from_location(&location, &fake).unwrap();
    assert_eq!(
        cmd.get_args().map(OsString::from).collect::<Vec<_>>(),
        vec![OsString::from("--cache-dir"), marker.as_os_str().to_owned()]
    );
    cmd.current_dir(elsewhere.path());
    let status = run_owned_bounded(&mut cmd, FAKE_CHILD_LIMIT_SECS, "fixture fake child");
    assert!(status.success(), "the fake child ran under the new cwd");
    assert_eq!(
        std::fs::read_to_string(&argv_out).unwrap(),
        format!("--cache-dir\n{}\n", marker.display()),
        "the stamp names the anchored marker, not the moved cwd"
    );
    assert!(marker.is_file());
}

/// An unsafe entry squatting at the marker path refuses preparation — portable: the typed
/// refusal is the prepared factory's, no command exists at all, and the unsafe entry is
/// left exactly as it was. (The explicit fail-before-fake-child negative case, with a
/// registered fake binary that provably never runs, is the Unix-gated
/// `the_factory_fails_closed_without_a_usable_cwd_and_spawns_nothing`.)
#[test]
fn an_unsafe_existing_marker_refuses_before_any_command_or_spawn() {
    let fixture = tempfile::tempdir().unwrap();
    let location = marker_location_for_explicit_root(fixture.path(), None).unwrap();
    // The unsafe entry's parent (`run`) is created first — owned by this fixture, plain
    // std — so the squatted entry can exist; the refusal below is about the entry itself.
    std::fs::create_dir(location.root()).unwrap();
    let expected_problem = squat_unsafe_marker(location.path());
    let absent_program = fixture.path().join("never-spawned-binary");
    let error = command_from_location(&location, &absent_program).unwrap_err();
    let ProcessEnvError::Prepare(MarkerPrepareError::InvalidMarker { path, problem }) = error
    else {
        panic!("expected an invalid-marker refusal: {error:?}")
    };
    assert_eq!(path, location.path().to_path_buf());
    assert_eq!(problem, expected_problem);
    assert!(
        std::fs::symlink_metadata(location.path()).is_ok(),
        "the unsafe entry is left exactly as it was"
    );
}

/// The typed causes survive: a location refusal nests under
/// [`ProcessEnvError::Location`], the cause chain is walkable, and the Windows
/// platform-default refusal keeps its meaning. The genuine resolver-level refusal for a
/// missing Windows machine-local data dir is asserted separately by the `cfg(windows)`
/// `the_windows_default_without_local_data_refuses_through_the_real_resolver`; the
/// constructed enums here only prove cause retention, not the policy branch.
#[test]
fn the_boundary_error_keeps_its_typed_causes() {
    let location_error = MarkerLocationError::RelativeRootUnanchored {
        root: PathBuf::from("rel"),
    };
    let error = ProcessEnvError::from(location_error.clone());
    let ProcessEnvError::Location(inner) = &error else {
        panic!("the location cause is retained: {error:?}")
    };
    assert_eq!(*inner, location_error);
    assert!(
        std::error::Error::source(&error).is_some(),
        "the cause chain is walkable"
    );
    let windows_refusal = ProcessEnvError::from(MarkerLocationError::WindowsLocalDataUnavailable);
    assert!(
        windows_refusal.to_string().contains("LocalAppData"),
        "the Windows default's refusal keeps its meaning: {windows_refusal}"
    );
}
