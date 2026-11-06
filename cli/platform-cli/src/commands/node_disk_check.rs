// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! "Your node is nearly out of disk" banner. 2.22d / D8.
//!
//! Runs before every command that reaches beyond this machine
//! ([`crate::startup`]), on the model of [`super::version_check`], because
//! the thing it warns about is not specific to any one command: the node's
//! root filesystem carries every local-path volume, the database's data
//! directory, snapshot files, the container image store and the logs. When
//! it fills, everything on that node stops writing at once, and the operator
//! finds out from whichever symptom happens to surface first.
//!
//! # Why a banner and not a status line
//!
//! The signal already existed — the provisioner computed it and stamped a
//! `CapacityWarning` on the `SharedVolume` being reconciled. Two problems
//! with that, both recorded as D8. It was only computed while reconciling a
//! `SharedVolume`, so a cluster with none was never warned at all. And no
//! CLI surface read it, so even where it fired it reached nobody.
//!
//! A node running out of disk is not something you go and look for. It is
//! something that should interrupt whatever you are doing, which is exactly
//! what the version banner's shape is for.
//!
//! # Cost
//!
//! One `kubectl get platformstack` behind a five-minute file cache, so a
//! busy operator does not pay a cluster round-trip per shell command. Every
//! failure — no target, no kubeconfig, no cluster, no such CRD, a parse
//! error — is swallowed and negatively cached for the same window, so an
//! offline or half-configured machine costs one attempt per five minutes
//! rather than one per command.

use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use cli_core::kubectl_cache::process_env;
use cli_core::{CliError, Result};
use serde::{Deserialize, Serialize};
use tracing::debug;

const CACHE_TTL: Duration = Duration::from_secs(5 * 60);

#[derive(Debug, Serialize, Deserialize)]
struct CachedPressure {
    /// The condition message, or `None` when the cluster reported no
    /// pressure OR could not be reached. The two are deliberately the same
    /// on this path: a banner that said "could not check your disk" on
    /// every command from a laptop with no cluster would be noise, and the
    /// place that must distinguish them is `apprafter platform status`,
    /// which does.
    message: Option<String>,
    fetched_at_secs: u64,
}

/// Print a warning when the cluster reports `NodeDiskPressure=True`.
///
/// Best-effort throughout: this must never delay or fail a command. It is
/// the same contract the sampler in the operator holds — a decorative read
/// that fails is silence, not an error.
pub fn maybe_warn_about_node_disk() {
    if let Some(message) = resolve_pressure() {
        eprintln!(
            "{}",
            cli_core::style::warn(&format!("Node disk: {message}"))
        );
    }
}

fn resolve_pressure() -> Option<String> {
    let path = cache_path();
    resolve_pressure_with(
        || read_fresh_cache(&path),
        probe_cluster,
        |entry| {
            let _ = write_cache(&cache_path(), entry);
        },
        now_secs,
    )
}

/// Seconds since the epoch, or 0 when the clock predates it.
fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// The cache-or-probe decision, with every impure part injected.
///
/// # Why this seam exists — the same reason as `version_check`, one file later
///
/// This function read a five-minute disk cache, shelled out to a real
/// `kubectl`, and stamped `SystemTime::now()` inline. That made the measured
/// coverage of this file depend on whether a previous run had warmed the cache:
/// two consecutive workspace measurements reported 89.89% and 66.85% for it,
/// with nothing changed in between, because the second run started inside the
/// TTL and never executed the probe or the write at all.
///
/// `version_check.rs` had a byte-for-byte identical defect and was fixed first.
/// This one was left standing, which is worth recording: the lesson was
/// learned as a fact about a FILE rather than as a rule about a SHAPE — a
/// decision welded to a disk cache, a subprocess and a clock — and the sibling
/// went unnoticed until an independent measurement disagreed with itself.
///
/// The ordering is asserted, not assumed: a fresh cache must short-circuit
/// BEFORE the probe, or every command pays a `kubectl` round trip.
fn resolve_pressure_with(
    read_cache: impl FnOnce() -> Option<CachedPressure>,
    probe: impl FnOnce() -> Option<String>,
    write: impl FnOnce(&CachedPressure),
    now: impl FnOnce() -> u64,
) -> Option<String> {
    if let Some(cached) = read_cache() {
        return cached.message;
    }
    let message = probe();
    write(&CachedPressure {
        message: message.clone(),
        fetched_at_secs: now(),
    });
    message
}

/// The exact `kubectl` command [`probe_cluster`] runs: the shared no-cache factory (ADR 0072)
/// stamps the retained marker first — a preparation failure builds no command and nothing is
/// launched — then the site adds only its read arguments. No environment is set, so the
/// probe keeps its ambient-kubeconfig semantics untouched. Extracted as the diagnostic-site
/// seam (WI-862): the no-cache access harness inspects this production-built command without
/// launching it.
pub(crate) fn probe_command() -> Result<Command> {
    let mut command = process_env::command("kubectl")
        .map_err(|e| CliError::Other(format!("prepare kubectl no-cache marker: {e}")))?;
    command.args([
        "get",
        "platformstack",
        "default",
        "-n",
        "apprafter-system",
        "-o",
        "json",
    ]);
    Ok(command)
}

/// Read `NodeDiskPressure` off the PlatformStack singleton.
///
/// Uses the ambient kubeconfig rather than resolving the CLI's own target
/// store: this runs before any command has decided which target it is
/// operating on, and reaching into the state store here would both cost
/// more and be wrong for a command that carries an explicit `--target`.
pub(crate) fn probe_cluster() -> Option<String> {
    // The shared no-cache factory first (ADR 0072): an unavailable marker skips this
    // optional diagnostic the same way an unspawnable kubectl always has — reported at
    // debug, never worked around with an unprotected launch.
    let mut command = match probe_command() {
        Ok(command) => command,
        Err(error) => {
            debug!("node-disk check: kubectl no-cache marker unavailable: {error}");
            return None;
        }
    };
    let out = command.output().ok()?;
    if !out.status.success() {
        debug!("node-disk check: kubectl get platformstack did not succeed");
        return None;
    }
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).ok()?;
    pressure_message(&v)
}

/// The `NodeDiskPressure` message when the condition is `True`.
///
/// Pure, so the shape is tested without a cluster. Returns `None` for any
/// other status — including a missing condition, which is what an older
/// operator or a cluster whose kubelet could not be sampled reports.
/// Silence on "unknown" is deliberate: an unfounded disk warning is the
/// kind of banner people learn to scroll past, and then miss the real one.
pub fn pressure_message(stack: &serde_json::Value) -> Option<String> {
    let conds = stack.pointer("/status/conditions")?.as_array()?;
    let c = conds
        .iter()
        .find(|c| c.get("type").and_then(serde_json::Value::as_str) == Some("NodeDiskPressure"))?;
    if c.get("status").and_then(serde_json::Value::as_str) != Some("True") {
        return None;
    }
    c.get("message")
        .and_then(serde_json::Value::as_str)
        .map(str::to_string)
}

fn cache_path() -> PathBuf {
    let base = dirs::cache_dir().unwrap_or_else(std::env::temp_dir);
    base.join("apprafter").join("node-disk-check.json")
}

/// Whether an entry stamped `fetched_at_secs` is still within the TTL at
/// `now`.
///
/// Pure, and separated from the read for one reason: a stamp in the
/// FUTURE must be a miss. `now.saturating_sub(future)` is `0`, which is
/// inside every TTL there is, so an entry stamped ahead of the clock
/// never expires — it is cached forever, and the banner it holds prints
/// before every command until somebody deletes the file by hand.
///
/// That is not hypothetical. A machine here carried
/// `{"message":"warm","fetched_at_secs":99999999999}` — a stamp in the
/// year 5138, from a hand-written probe that outlived its purpose — and
/// printed `Node disk: warm` above every command for two days, on a
/// cluster whose node had 69% free.
///
/// The version-check cache next door already refuses a cached value it
/// cannot make sense of, for the same class of reason. This is that
/// guard, on the field this cache can be poisoned through.
fn is_fresh(fetched_at_secs: u64, now: u64) -> bool {
    if fetched_at_secs > now {
        return false;
    }
    now - fetched_at_secs < CACHE_TTL.as_secs()
}

fn read_fresh_cache(path: &PathBuf) -> Option<CachedPressure> {
    let raw = fs::read_to_string(path).ok()?;
    let cached: CachedPressure = serde_json::from_str(&raw).ok()?;
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    is_fresh(cached.fetched_at_secs, now).then_some(cached)
}

fn write_cache(path: &PathBuf, value: &CachedPressure) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(path, serde_json::to_string(value).unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    // -----------------------------------------------------------------
    // The cache-or-probe decision, with no kubectl and no clock
    // -----------------------------------------------------------------

    #[test]
    fn a_stamp_from_the_future_is_a_miss_not_an_immortal_hit() {
        // The live defect. `now.saturating_sub(future)` is 0, which is
        // inside every TTL, so an entry stamped ahead of the clock was
        // cached forever — and the banner it held printed above every
        // command until the file was deleted by hand.
        assert!(!super::is_fresh(99_999_999_999, 1_757_000_000));
        // Clock skew of a few seconds is the same shape and the same
        // answer: re-probe rather than trust a stamp we cannot have
        // written.
        assert!(!super::is_fresh(1_757_000_010, 1_757_000_000));
    }

    #[test]
    fn a_stamp_inside_the_window_is_a_hit_and_one_outside_is_not() {
        // The ordinary cases, asserted beside the one above so the guard
        // cannot be "fixed" into refusing everything.
        assert!(super::is_fresh(1_757_000_000, 1_757_000_000));
        assert!(super::is_fresh(1_757_000_000, 1_757_000_299));
        assert!(!super::is_fresh(1_757_000_000, 1_757_000_300));
    }

    #[test]
    fn a_fresh_cache_short_circuits_before_kubectl_runs() {
        // This hook runs before EVERY command. If a warm cache does not
        // short-circuit, every invocation pays a `kubectl get platformstack`
        // — which is both slow and, on a machine with no cluster, a guaranteed
        // failure on the critical path of commands that need no cluster at all.
        let probed = Cell::new(false);
        let wrote = Cell::new(false);
        let got = super::resolve_pressure_with(
            || {
                Some(super::CachedPressure {
                    message: Some("the node's filesystem is 91% full".into()),
                    fetched_at_secs: 1,
                })
            },
            || {
                probed.set(true);
                None
            },
            |_| wrote.set(true),
            || 42,
        );
        assert_eq!(got.as_deref(), Some("the node's filesystem is 91% full"));
        assert!(!probed.get(), "a fresh cache must not shell out to kubectl");
        assert!(!wrote.get(), "nothing to rewrite when the cache was used");
    }

    #[test]
    fn a_cached_absence_is_still_an_answer() {
        // `message: None` means "checked, and the node is fine". It must be
        // honoured as a cache HIT, not re-probed — otherwise the healthy case,
        // which is the common one, never benefits from the cache at all.
        let probed = Cell::new(false);
        let got = super::resolve_pressure_with(
            || {
                Some(super::CachedPressure {
                    message: None,
                    fetched_at_secs: 1,
                })
            },
            || {
                probed.set(true);
                Some("stale warning".into())
            },
            |_| {},
            || 42,
        );
        assert_eq!(got, None);
        assert!(!probed.get(), "a cached healthy verdict must not re-probe");
    }

    #[test]
    fn a_cache_miss_probes_and_records_the_verdict_with_the_time() {
        let wrote: Cell<Option<(Option<String>, u64)>> = Cell::new(None);
        let got = super::resolve_pressure_with(
            || None,
            || Some("the node's filesystem is 90% full".into()),
            |e| wrote.set(Some((e.message.clone(), e.fetched_at_secs))),
            || 1_700_000_000,
        );
        assert_eq!(got.as_deref(), Some("the node's filesystem is 90% full"));
        assert_eq!(
            wrote.take(),
            Some((
                Some("the node's filesystem is 90% full".to_string()),
                1_700_000_000
            ))
        );
    }

    #[test]
    fn a_healthy_probe_is_cached_too_so_the_next_command_stays_quiet() {
        // Caching only the WARNING would make every command on a healthy
        // cluster pay the probe — the expensive half of the decision, spent on
        // the outcome that has nothing to say.
        let wrote = Cell::new(false);
        let got = super::resolve_pressure_with(|| None, || None, |_| wrote.set(true), || 7);
        assert_eq!(got, None);
        assert!(wrote.get(), "a healthy verdict must be cached as well");
    }

    use super::*;
    use serde_json::json;

    fn stack_with(status: &str, message: &str) -> serde_json::Value {
        json!({ "status": { "conditions": [
            { "type": "Ready", "status": "True" },
            { "type": "NodeDiskPressure", "status": status, "message": message }
        ]}})
    }

    #[test]
    fn it_reports_the_message_when_the_condition_is_true() {
        let m = pressure_message(&stack_with("True", "the node's filesystem is 91% full"));
        assert_eq!(m.as_deref(), Some("the node's filesystem is 91% full"));
    }

    #[test]
    fn a_healthy_node_produces_no_banner() {
        assert!(pressure_message(&stack_with("False", "plenty of room")).is_none());
    }

    #[test]
    fn an_absent_condition_is_silence_not_a_warning() {
        // An older operator, or one whose kubelet could not be sampled,
        // reports no condition at all. Warning on that would be an
        // unfounded banner, and unfounded banners are what teach people to
        // scroll past the founded ones.
        let no_cond = json!({ "status": { "conditions": [{ "type": "Ready", "status": "True" }] }});
        assert!(pressure_message(&no_cond).is_none());
        assert!(pressure_message(&json!({ "status": {} })).is_none());
        assert!(pressure_message(&json!({})).is_none());
    }

    #[test]
    fn a_true_condition_with_no_message_stays_silent() {
        // Printing "Node disk: " with nothing after it is worse than
        // printing nothing: it tells the reader something is wrong and
        // refuses to say what.
        let v = json!({ "status": { "conditions": [
            { "type": "NodeDiskPressure", "status": "True" }
        ]}});
        assert!(pressure_message(&v).is_none());
    }
}

/// The no-cache access proofs for the disk probe (WI-862, ADR 0072): the production builder
/// under an owned child root keeps its ambient-kubeconfig shape while carrying the stamp,
/// and an unsafe marker skips the optional diagnostic without launching anything.
#[cfg(all(test, unix))]
mod no_cache_access_tests {
    use std::fs;

    use crate::commands::app::no_cache_access_harness::run;

    fn fixture() -> tempfile::TempDir {
        let dir = tempfile::tempdir().expect("owned fixture");
        fs::write(dir.path().join("kubeconfig"), "").expect("owned kubeconfig");
        dir
    }

    #[test]
    fn the_probe_stays_ambient_and_stamps_the_marker() {
        let dir = fixture();
        let marker = dir.path().join("run").join("kubectl-no-cache");
        let lines = run("node_probe", dir.path(), &[]);
        let expected = vec![
            "program kubectl".to_string(),
            "arg --cache-dir".to_string(),
            format!("arg {}", marker.display()),
            "arg get".to_string(),
            "arg platformstack".to_string(),
            "arg default".to_string(),
            "arg -n".to_string(),
            "arg apprafter-system".to_string(),
            "arg -o".to_string(),
            "arg json".to_string(),
            // `envs 0` is `get_envs`' explicit-delta count: the site adds and removes
            // nothing — no `KUBECONFIG` override is configured. The spawned kubectl still
            // inherits the CLI process's ambient environment (the ambient-kubeconfig
            // channel this probe has always used); inherited entries are not enumerated.
            "envs 0".to_string(),
            format!("marker {}", marker.display()),
            "marker_exists true".to_string(),
        ];
        assert_eq!(
            lines, expected,
            "the production probe command under an owned root"
        );
    }

    /// A directory squats the marker path: the optional diagnostic skips — reported at
    /// debug, `None` to the caller — and nothing is ever launched unprotected.
    #[test]
    fn a_refused_marker_skips_the_probe_without_launching_it() {
        let dir = fixture();
        let squat = dir.path().join("run").join("kubectl-no-cache");
        fs::create_dir_all(&squat).expect("the unsafe squatter");
        let lines = run("node_probe_refused", dir.path(), &[]);
        assert_eq!(lines, vec!["probe none", "squat_intact true"]);
    }
}
