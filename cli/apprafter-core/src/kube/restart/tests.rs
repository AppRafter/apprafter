// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! WI-1105's focused cases for the Restart transport, on the shell fake
//! (Unix) and on pure rules (every OS): the exact SSA argv and the exact
//! body bytes both writes hand the pinned child; the door's refusals —
//! unsafe object names, a blank or whitespace-bearing timestamp, a
//! pre-cancelled token — BEFORE anything spawns; the apiserver's verdicts
//! the transport can prove (a 401, a 403, an invalid body, a kind nothing
//! serves); and every ambiguous end as `Unknown` — never a claimed
//! non-write, never a retry, never a leaked server sentence. No test
//! measures time (GOTCHA-332): a hung fake blocks on a FIFO nobody
//! writes, and a test waits for the fake's own markers.
#![cfg_attr(not(unix), allow(dead_code, unused_imports))]

use std::path::PathBuf;
use std::time::Duration;

use cli_providers::k8s::kubectl::APPRAFTER_CLI_RESTART_FIELD_MANAGER;
use serde_json::Value;

use super::super::{Finished, KubeErrorKind, KubeRestartRecorded, KubeRestartRolled, KubectlKube};
use super::{apply_args, recorded_of, refused_at_the_door, rolled_of, status_reason};
use crate::cancel::CancellationToken;
use crate::context::{Context, PathSource};
use crate::error::CoreError;
#[cfg(unix)]
use crate::kube::tests::{fake_kubectl, fifo, wait_for};
use crate::runtime::{materialise, MaterialisedKubeconfig};

const YAML: &str = "apiVersion: v1\nkind: Config\nclusters: []\n";

/// The workload identity the cases write against: a well-formed name and
/// namespace, and one timestamp as the executor would stamp it.
const NAME: &str = "api";
const NAMESPACE: &str = "shop";
/// The reviewed identity as the just-reverified reads answered it — the
/// pair that rides on both documents as metadata preconditions.
const UID: &str = "11111111-2222-3333-4444-555555555555";
const RV: &str = "1247";
const AT: &str = "2026-09-14T10:00:00+00:00";

/// A context whose only tool directory is `bin`, and a kubeconfig
/// materialised in its runtime dir; `kube()` once a kubectl is in `bin`.
struct Rig {
    /// Held for the lifetime of the context's directories.
    _dir: tempfile::TempDir,
    bin: PathBuf,
    ctx: Context,
    file: MaterialisedKubeconfig,
}

fn rig(timeout: Duration) -> Rig {
    let dir = tempfile::tempdir().unwrap();
    let bin = dir.path().join("bin");
    std::fs::create_dir(&bin).unwrap();
    let ctx = Context::for_desktop(dir.path().join("config"), "http://127.0.0.1:1")
        .with_tool_search_path(bin.clone().into_os_string(), PathSource::Explicit)
        .with_request_timeout(timeout);
    let file = materialise(&ctx, YAML).unwrap();
    Rig {
        _dir: dir,
        bin,
        ctx,
        file,
    }
}

impl Rig {
    fn kube(&self) -> KubectlKube {
        KubectlKube::new(&self.ctx, &self.file).unwrap()
    }

    fn marker(&self) -> String {
        self.ctx
            .marker_location()
            .unwrap()
            .path()
            .display()
            .to_string()
    }

    fn kubeconfig(&self) -> String {
        self.file.path().display().to_string()
    }
}

/// A finished child's shape, for the pure classifiers.
fn finished(success: bool, stderr: &str) -> Finished {
    Finished {
        success,
        exit: Some(if success { 0 } else { 1 }),
        stdout: Vec::new(),
        stderr: stderr.to_string(),
    }
}

/// The fake dumps its argv and copies the apply body (`$9`, after
/// `--kubeconfig <p> --request-timeout=<n>s apply --server-side
/// --field-manager=<m> --force-conflicts -f`) line by line — a copy
/// carries one trailing newline the original lacks, so the body is parsed
/// as JSON, never byte-compared.
const DUMP_ARGV: &str = "for a in \"$@\"; do printf '%s\\n' \"$a\"; done > \"${0%/*}/argv\"\n";
const COPY_BODY: &str = concat!(
    ": > \"${0%/*}/body\"\n",
    "while IFS= read -r line || [ -n \"$line\" ]; do printf '%s\\n' \"$line\" >> \"${0%/*}/body\"; done < \"$9\"\n",
);

/// The pinned argv of one write (WI-1105): the CLI's measured SSA shape —
/// `apply --server-side --field-manager=<the one restart manager>
/// --force-conflicts -f <body>` — with no second caller-settable flag. The
/// manager is pinned in Rust; the body file is the only variable part.
#[test]
fn the_apply_args_are_the_measured_ssa_shape() {
    let body = std::path::Path::new("/tmp/apprafter-test/restart-body.json");
    assert_eq!(
        apply_args(body),
        vec![
            "apply".to_string(),
            "--server-side".to_string(),
            format!("--field-manager={APPRAFTER_CLI_RESTART_FIELD_MANAGER}"),
            "--force-conflicts".to_string(),
            "-f".to_string(),
            body.display().to_string(),
        ]
    );
}

/// The whole child argv, end to end on the roll: the reads' client flags
/// first, then the write's own argv, with the mandatory no-cache pair
/// appended LAST (ADR 0072) — and the body's owner-only tempfile gone with
/// the call.
#[cfg(unix)]
#[test]
fn the_roll_argv_wraps_the_client_flags_and_ends_with_the_marker() {
    let rig = rig(Duration::from_secs(1));
    fake_kubectl(&rig.bin, &format!("{DUMP_ARGV}exit 0\n"));
    let kube = rig.kube();
    match kube.restart_roll(NAME, NAMESPACE, UID, RV, AT, &CancellationToken::new()) {
        Ok(KubeRestartRolled::Requested) => {}
        other => panic!("expected Requested, got {other:?}"),
    }
    let argv = std::fs::read_to_string(rig.bin.join("argv")).unwrap();
    let lines = argv.lines().collect::<Vec<_>>();
    let (before, marker) = lines.split_at(lines.len() - 2);
    assert_eq!(marker, ["--cache-dir", rig.marker().as_str()]);
    assert_eq!(
        before,
        [
            "--kubeconfig",
            rig.kubeconfig().as_str(),
            "--request-timeout=1s",
            "apply",
            "--server-side",
            format!("--field-manager={APPRAFTER_CLI_RESTART_FIELD_MANAGER}").as_str(),
            "--force-conflicts",
            "-f",
            before[8], // the body file's path is the only dynamic part
        ]
    );
    // The body travelled by owner-only tempfile, removed when the call
    // returned — the copy is what remains.
    assert!(!std::path::Path::new(before[8]).exists());
}

/// The roll body is EXACTLY the WI-1102 builder's: the pod-template
/// annotation and nothing else — what keeps the manager an owner of one
/// key.
#[cfg(unix)]
#[test]
fn the_roll_body_is_the_builder_roll_manifest() {
    let rig = rig(Duration::from_secs(1));
    fake_kubectl(&rig.bin, &format!("{DUMP_ARGV}{COPY_BODY}exit 0\n"));
    let kube = rig.kube();
    kube.restart_roll(NAME, NAMESPACE, UID, RV, AT, &CancellationToken::new())
        .unwrap();
    let body: Value =
        serde_json::from_str(&std::fs::read_to_string(rig.bin.join("body")).unwrap()).unwrap();
    // The UNCHANGED CLI builder body, with the outgoing identity guards
    // added: the concrete uid and resourceVersion as metadata
    // preconditions — the fields server-side apply re-checks and strips
    // before ownership is computed.
    let mut want = crate::apps::restart::restart_roll_manifest(NAME, NAMESPACE, AT);
    want["metadata"]["uid"] = serde_json::json!(UID);
    want["metadata"]["resourceVersion"] = serde_json::json!(RV);
    assert_eq!(body, want);
}

/// The record body is EXACTLY the WI-1102 builder's record manifest — same
/// wire, same manager, the CR's annotation and nothing else.
#[cfg(unix)]
#[test]
fn the_record_body_is_the_builder_record_manifest() {
    let rig = rig(Duration::from_secs(1));
    fake_kubectl(&rig.bin, &format!("{DUMP_ARGV}{COPY_BODY}exit 0\n"));
    let kube = rig.kube();
    match kube.restart_record(NAME, NAMESPACE, UID, RV, AT, &CancellationToken::new()) {
        Ok(KubeRestartRecorded::Recorded) => {}
        other => panic!("expected Recorded, got {other:?}"),
    }
    let body: Value =
        serde_json::from_str(&std::fs::read_to_string(rig.bin.join("body")).unwrap()).unwrap();
    let mut want = crate::apps::restart::restart_record_manifest(NAME, NAMESPACE, AT);
    want["metadata"]["uid"] = serde_json::json!(UID);
    want["metadata"]["resourceVersion"] = serde_json::json!(RV);
    assert_eq!(body, want);
}

/// The apiserver's verdicts the transport can prove, one table for both
/// writes: the Status reasons kubectl ITSELF names are definitive
/// refusals that happened BEFORE any commit; everything else is Unknown —
/// kubectl exiting nonzero does NOT prove no apply, because the connection
/// may have died after the apiserver committed it.
#[test]
fn the_verdicts_the_server_can_prove_and_the_ones_it_cannot() {
    for (stderr, want_rolled, want_recorded) in [
        (
            "error: You must be logged in to the server (Unauthorized)",
            KubeRestartRolled::Refused {
                kind: KubeErrorKind::Unauthorized,
            },
            KubeRestartRecorded::Refused {
                kind: KubeErrorKind::Unauthorized,
            },
        ),
        (
            "Error from server (Forbidden): deployments.apps \"api\" is forbidden",
            KubeRestartRolled::Refused {
                kind: KubeErrorKind::Forbidden,
            },
            KubeRestartRecorded::Refused {
                kind: KubeErrorKind::Forbidden,
            },
        ),
        (
            "Error from server (Invalid): Deployment.apps \"api\" is invalid: \
             spec.selector: Required value",
            KubeRestartRolled::Refused {
                kind: KubeErrorKind::Other,
            },
            KubeRestartRecorded::Refused {
                kind: KubeErrorKind::Other,
            },
        ),
        (
            "Error from server (NotFound): the server could not find the requested resource",
            KubeRestartRolled::Refused {
                kind: KubeErrorKind::KindNotServed,
            },
            KubeRestartRecorded::Refused {
                kind: KubeErrorKind::KindNotServed,
            },
        ),
        // The definitive 409: the document's metadata preconditions
        // refused — the object under the name does not carry the reviewed
        // identity. NOTHING was applied, and nothing is re-sent name-only.
        (
            "Error from server (Conflict): Operation cannot be fulfilled",
            KubeRestartRolled::Conflict,
            KubeRestartRecorded::Conflict,
        ),
        // Not verdicts: a connection that died, an empty stderr, free-form
        // text.
        (
            "Unable to connect to the server: dial tcp 127.0.0.1:6443: connect: connection refused",
            KubeRestartRolled::Unknown,
            KubeRestartRecorded::Unknown,
        ),
        ("", KubeRestartRolled::Unknown, KubeRestartRecorded::Unknown),
        (
            "something about not found in a 5xx nobody can classify",
            KubeRestartRolled::Unknown,
            KubeRestartRecorded::Unknown,
        ),
    ] {
        let out = finished(false, stderr);
        assert_eq!(rolled_of(&out), want_rolled, "{stderr}");
        assert_eq!(recorded_of(&out), want_recorded, "{stderr}");
    }
    // Exit 0 is the apiserver's acceptance — a REQUEST for the roll, the
    // record for the record; never "pods replaced".
    assert_eq!(rolled_of(&finished(true, "")), KubeRestartRolled::Requested);
    assert_eq!(
        recorded_of(&finished(true, "")),
        KubeRestartRecorded::Recorded
    );
}

/// The Status-reason parser: the ONLY evidence a refusal verdict uses.
#[test]
fn the_status_reason_is_kubectl_s_own_token() {
    assert_eq!(
        status_reason("Error from server (Forbidden): nope"),
        Some("Forbidden")
    );
    assert_eq!(
        status_reason("error: You must be logged in to the server (Unauthorized)"),
        Some("Unauthorized")
    );
    assert_eq!(status_reason("warning: v1 Deprecated"), None);
    assert_eq!(status_reason(""), None);
}

/// The door's refusals fire BEFORE anything is built or spawned: an unsafe
/// name, an unsafe namespace, a blank or whitespace-bearing timestamp —
/// each the typed sentence, with the fake's argv file proving no child
/// ever ran.
#[cfg(unix)]
#[test]
fn the_door_refuses_unsafe_shapes_before_anything_spawns() {
    let rig = rig(Duration::from_secs(1));
    fake_kubectl(&rig.bin, &format!("{DUMP_ARGV}exit 0\n"));
    let kube = rig.kube();
    for (name, namespace, uid, rv, at) in [
        ("API", NAMESPACE, UID, RV, AT),          // not an object name
        ("", NAMESPACE, UID, RV, AT),             // blank name
        (NAME, "SHOP", UID, RV, AT),              // not an object namespace
        (NAME, "", UID, RV, AT),                  // blank namespace
        (NAME, NAMESPACE, "", RV, AT),            // blank uid
        (NAME, NAMESPACE, "u i d", RV, AT),       // whitespace in the uid
        (NAME, NAMESPACE, UID, "", AT),           // blank resourceVersion
        (NAME, NAMESPACE, UID, "12 47", AT),      // whitespace in the rv
        (NAME, NAMESPACE, UID, RV, ""),           // blank timestamp
        (NAME, NAMESPACE, UID, RV, "2026 09 14"), // whitespace in the stamp
    ] {
        match kube.restart_roll(name, namespace, uid, rv, at, &CancellationToken::new()) {
            Err(CoreError::Kube { kind, detail }) => {
                assert_eq!(kind, KubeErrorKind::Other);
                assert!(
                    detail.starts_with("restart refused before dispatch: "),
                    "{detail}"
                );
            }
            other => {
                panic!("({name}, {namespace}, {uid}, {rv}, {at}): expected a door refusal, got {other:?}")
            }
        }
        assert!(
            !rig.bin.join("argv").exists(),
            "a refused shape spawned a child"
        );
    }
}

/// A cancel that already landed is the typed error before anything is
/// built or spawned — nothing ran, nothing was written.
#[cfg(unix)]
#[test]
fn a_pre_cancelled_write_spawns_nothing() {
    let rig = rig(Duration::from_secs(1));
    fake_kubectl(&rig.bin, &format!("{DUMP_ARGV}exit 0\n"));
    let kube = rig.kube();
    let cancel = CancellationToken::new();
    cancel.cancel();
    match kube.restart_record(NAME, NAMESPACE, UID, RV, AT, &cancel) {
        Err(CoreError::Cancelled) => {}
        other => panic!("expected Cancelled, got {other:?}"),
    }
    assert!(!rig.bin.join("argv").exists());
}

/// A hung kubectl is killed at the deadline and the write reads Unknown:
/// the child RAN, so the request may have been delivered — never a claimed
/// non-write, never a retry.
#[cfg(unix)]
#[test]
fn a_hung_apply_is_killed_at_the_deadline_and_reads_unknown() {
    let rig = rig(Duration::from_secs(1));
    fifo(&rig.bin);
    fake_kubectl(&rig.bin, "read line < \"${0%/*}/fifo\"");
    let kube = rig.kube();
    match kube.restart_roll(NAME, NAMESPACE, UID, RV, AT, &CancellationToken::new()) {
        Ok(KubeRestartRolled::Unknown) => {}
        other => panic!("expected Unknown, got {other:?}"),
    }
}

/// A cancel that lands while the child runs kills the tree; the child RAN,
/// so the write reads Unknown — never a claimed non-write.
#[cfg(unix)]
#[test]
fn a_cancel_during_the_child_reads_unknown() {
    let rig = rig(Duration::from_secs(60));
    fifo(&rig.bin);
    fake_kubectl(
        &rig.bin,
        ": > \"${0%/*}/started\"\nread line < \"${0%/*}/fifo\"\n",
    );
    let kube = rig.kube();
    let cancel = CancellationToken::new();
    let trip = cancel.clone();
    let started = rig.bin.join("started");
    let t = std::thread::spawn(move || {
        wait_for(&started);
        trip.cancel();
    });
    let result = kube.restart_record(NAME, NAMESPACE, UID, RV, AT, &cancel);
    t.join().unwrap();
    assert!(
        matches!(result, Ok(KubeRestartRecorded::Unknown)),
        "{result:?}"
    );
}

/// The one pre-dispatch refusal shape, spelled as the transport spells it.
#[test]
fn the_door_refusal_names_the_transport() {
    match refused_at_the_door("probe") {
        CoreError::Kube { kind, detail } => {
            assert_eq!(kind, KubeErrorKind::Other);
            assert_eq!(detail, "restart refused before dispatch: probe");
        }
        other => panic!("expected Kube, got {other:?}"),
    }
}
