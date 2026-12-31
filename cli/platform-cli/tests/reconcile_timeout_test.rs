// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The status commands that report the provisioner's latest abandoned
//! reconcile (WI-400), end to end through the shipped binary.
//!
//! Nothing here reaches a cluster. The child's `PATH` holds one program, a
//! `kubectl` stand-in that logs its arguments and answers each exact
//! argument list from a fixture (anything else fails as NotFound). The
//! cached kubeconfig is a placeholder that no real kubectl reads, the
//! ambient `KUBECONFIG` points nowhere, and the startup checks are off.
//!
//! The unit tests pin the text. These pin the wiring that no unit test can
//! see: that each command reads its object with its `managedFields`, then
//! lists the right Events, goes quiet once the reporting controller has
//! written the status since, and stays quiet when the Event read fails.
#![cfg(unix)]

mod common;

use std::fs;
use std::path::{Path, PathBuf};

use common::spawn::Spawn;
use jiff::{SignedDuration, Timestamp};
use serde_json::{json, Value};

/// What the stand-in does for one exact argument list.
enum Reply {
    /// Print this JSON and exit 0.
    Json(Value),
    /// Print this to stderr and exit 1.
    Fail(&'static str),
}

const VOLUME_GET: &str = "get sharedvolume.apprafter.io --show-managed-fields data -n apps -o json";
const VOLUME_EVENTS: &str = "get events.events.k8s.io -n apps --field-selector \
     reason=ReconcileTimedOut,regarding.kind=SharedVolume,regarding.name=data -o json";
const DATABASE_GET: &str =
    "get shareddatabase.apprafter.io --show-managed-fields orders -n apps -o json";
const CLAIMS: &str = "get resourceclaim.apprafter.io -n apps -o json";
const DATABASE_EVENTS: &str = "get events.events.k8s.io -n apps --field-selector \
     reason=ReconcileTimedOut,regarding.kind=SharedDatabase,regarding.name=orders -o json";
const DATABASE_ROLE_EVENTS: &str = "get events.events.k8s.io -n apps --field-selector \
     reason=ConsumerRoleNotDropped,regarding.kind=SharedDatabase,regarding.name=orders -o json";
const SOURCE_CRED_GET: &str =
    "get sourcecredential --show-managed-fields acme -n apprafter-system -o json";
const SOURCE_CRED_EVENTS: &str = "get events.events.k8s.io -n apprafter-system --field-selector \
     reason=ReconcileTimedOut,regarding.kind=SourceCredential,regarding.name=acme -o json";
const MIGRATION_LIST_GET: &str = "get migrationplan --show-managed-fields -A -o json";
const MIGRATION_EVENTS: &str = "get events.events.k8s.io -A --field-selector \
     reason=ReconcileTimedOut,regarding.kind=MigrationPlan -o json";
const APP_REGISTRATIONS: &str =
    "get application.argoproj.io -l apprafter.io/application=web -n argocd -o json";
/// `app status` reads the claims with their `managedFields`, so that a
/// claim's `Reconcile:` block goes quiet once the controller whose pass was
/// cut has written its status since (owner override O2).
const APP_CLAIMS: &str = "get resourceclaim.apprafter.io --show-managed-fields -n apps -o json";
const APP_CLAIM_EVENTS: &str = "get events.events.k8s.io -n apps --field-selector \
     reason=ReconcileTimedOut,regarding.kind=ResourceClaim -o json";

struct Sandbox {
    spawn: Spawn,
}

impl Sandbox {
    /// A config dir with an active target whose state caches a placeholder
    /// kubeconfig, and a `bin/kubectl` that answers `replies`.
    fn new(replies: &[(&str, Reply)]) -> Self {
        let sandbox = Sandbox {
            spawn: Spawn::new(),
        };
        sandbox.seed_state();
        sandbox.write_kubectl(replies);
        sandbox
    }

    fn path(&self, name: &str) -> PathBuf {
        self.spawn.path(name)
    }

    /// The local-only commands every other integration test uses to make a
    /// target, then the cached kubeconfig `ensure_kubeconfig_tempfile` reads.
    fn seed_state(&self) {
        let local = |args: &[&str]| {
            self.spawn
                .cmd(args)
                .current_dir(self.spawn.root())
                .assert()
                .success();
        };
        let token = "a".repeat(64);
        local(&[
            "target",
            "add",
            "default",
            "--provider",
            "hetzner-cloud",
            "--token",
            &token,
            "--region",
            "nbg1",
            "--tier",
            "solo",
            "--no-ping",
            "--no-interactive",
        ]);
        local(&[
            "init",
            "--provider",
            "hetzner-cloud",
            "--tier",
            "solo",
            "--region",
            "nbg1",
        ]);
        let state_path = self
            .path("apprafter-config")
            .join("state/default/.apprafter/state.json");
        let mut state: Value =
            serde_json::from_str(&fs::read_to_string(&state_path).unwrap()).unwrap();
        state["hetzner_cloud"] = json!({
            "server_id": 1,
            "server_name": "platform-1",
            "ssh_key_ids": [],
            "network_id": null,
            "firewall_id": null,
            "floating_ip_ids": [],
            "kubeconfig_yaml": "apiVersion: v1\nkind: Config\n# read by no real kubectl\n"
        });
        fs::write(&state_path, serde_json::to_vec_pretty(&state).unwrap()).unwrap();
    }

    /// A POSIX-shell `kubectl` built from shell builtins only, since the
    /// child's `PATH` holds nothing else.
    fn write_kubectl(&self, replies: &[(&str, Reply)]) {
        let bin = self.path("bin");
        fs::create_dir_all(&bin).unwrap();
        let mut arms = String::new();
        for (i, (args, reply)) in replies.iter().enumerate() {
            match reply {
                Reply::Json(body) => {
                    let file = self.path(&format!("reply-{i}.json"));
                    fs::write(&file, serde_json::to_vec(body).unwrap()).unwrap();
                    arms.push_str(&format!(
                        "  '{args}')\n    while IFS= read -r l || [ -n \"$l\" ]; do \
                         printf '%s\\n' \"$l\"; done < '{}'\n    exit 0 ;;\n",
                        file.display()
                    ));
                }
                Reply::Fail(stderr) => arms.push_str(&format!(
                    "  '{args}')\n    echo '{stderr}' >&2\n    exit 1 ;;\n"
                )),
            }
        }
        let script = kubectl_script(&self.path("kubectl.log"), &arms);
        let kubectl = bin.join("kubectl");
        cli_core::fsutil::testing::executable_with(&kubectl, script.as_bytes());
    }

    /// Run `apprafter <args>` with nothing on `PATH` but the stand-in.
    fn run(&self, args: &[&str]) -> (bool, String, String) {
        let out = self
            .spawn
            .cmd(args)
            .current_dir(self.spawn.root())
            .output()
            .unwrap();
        (
            out.status.success(),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    }

    /// The recorded calls, normalized through the actual normalizer against
    /// this child's owned store marker: the pair is validated no-follow,
    /// pinned to exactly `store/run/kubectl-no-cache`, and both cache tokens
    /// are consumed — what comes back is the argv the scenarios have always
    /// matched.
    fn kubectl_calls(&self) -> Vec<String> {
        let expected = self.spawn.store().join("run").join("kubectl-no-cache");
        fs::read_to_string(self.path("kubectl.log"))
            .unwrap_or_default()
            .lines()
            .map(|line| normalized_call(line, &expected))
            .collect()
    }
}

/// The actual normalizer, shared by [`Sandbox::kubectl_calls`] and the
/// direct owned-fake verification below: `raw_line` must lead with exactly
/// one `--cache-dir` pair naming `expected_marker` — read no-follow and
/// validated as the ordinary empty absolute file by [`retained_marker`],
/// then pinned to the independently known expected path — and the returned
/// argv has BOTH cache tokens consumed, leaving the verbs and arguments the
/// scenarios have always matched, unchanged.
fn normalized_call(raw_line: &str, expected_marker: &Path) -> String {
    let marker = retained_marker(raw_line);
    assert_eq!(
        marker,
        expected_marker,
        "the recorded pair must name the expected marker ({}): {raw_line}",
        expected_marker.display()
    );
    let mut parts = raw_line.split(' ');
    assert_eq!(
        parts.next(),
        Some("--cache-dir"),
        "the pair leads: {raw_line}"
    );
    parts.next(); // the marker path: exactly the second cache token leaves
    parts.collect::<Vec<_>>().join(" ")
}

/// The marker behind a recorded cache pair, checked for real: the recorded
/// path must be absolute and — read no-follow through `symlink_metadata`,
/// which a shell `[ -f ]` inside the fake is not — an ordinary, empty,
/// retained file (ADR 0072). Returns the recorded marker path for the
/// caller's pin; the pin itself lives in [`normalized_call`].
fn retained_marker(raw_line: &str) -> PathBuf {
    assert_eq!(
        raw_line.matches("--cache-dir").count(),
        1,
        "exactly one cache flag per recorded call: {raw_line}"
    );
    let mut parts = raw_line.split(' ');
    assert_eq!(
        parts.next(),
        Some("--cache-dir"),
        "the pair leads: {raw_line}"
    );
    let recorded = parts
        .next()
        .expect("the pair names a marker path: {raw_line}");
    let path = PathBuf::from(recorded);
    assert!(
        path.is_absolute(),
        "the stamped marker path is absolute: {recorded}"
    );
    let meta = std::fs::symlink_metadata(&path)
        .unwrap_or_else(|e| panic!("the marker at {recorded} cannot be read no-follow: {e}"));
    assert!(
        !meta.file_type().is_symlink(),
        "the marker at {recorded} is a link, not an ordinary file"
    );
    assert!(
        meta.file_type().is_file(),
        "the marker at {recorded} is not an ordinary file"
    );
    assert_eq!(meta.len(), 0, "the marker at {recorded} is not empty");
    path
}

/// The fake kubectl's shell text: the raw argv — the mandatory cache pair
/// included — is logged first, then the pair is asserted (exactly one flag, a
/// marker file behind it) and shifted off, so the scenario arms match the
/// verbs they always matched (ADR 0072, the CLI's no-cache marker).
fn kubectl_script(log: &Path, arms: &str) -> String {
    format!(
        "#!/bin/sh\necho \"$*\" >> '{log}'\n\
         if [ \"$1\" != \"--cache-dir\" ] || [ $# -lt 3 ]; then\n    \
         echo 'the mandatory --cache-dir pair did not lead the arguments' >&2\n    \
         exit 1\nfi\n\
         [ -f \"$2\" ] || {{ echo 'the cache pair names no marker file' >&2; exit 1; }}\n\
         shift 2\ncase \"$*\" in\n{arms}  *)\n    \
         echo 'Error from server (NotFound): the server could not find the requested \
         resource' >&2\n    exit 1 ;;\nesac\n",
        log = log.display(),
        arms = arms,
    )
}

fn rfc3339(at: Timestamp) -> String {
    format!(
        "{}.{:06}Z",
        at.strftime("%Y-%m-%dT%H:%M:%S"),
        at.subsec_nanosecond() / 1_000
    )
}

/// The object `kind/name` as `kubectl get -o json` returns it.
fn object(kind: &str, name: &str, status: Value) -> Value {
    json!({
        "apiVersion": "apprafter.io/v1alpha1", "kind": kind,
        "metadata": { "name": name, "namespace": "apps", "uid": format!("uid-{name}") },
        "spec": { "size": "1Gi", "type": "pg" },
        "status": status
    })
}

/// The provisioner's Event about that object, for a pass abandoned `ago`.
fn abandoned(kind: &str, name: &str, ago: SignedDuration, deadline: u64) -> Value {
    json!({ "items": [{
        "apiVersion": "events.k8s.io/v1", "kind": "Event",
        "metadata": { "name": format!("{name}.17a3b0c2d4e5f607"), "namespace": "apps" },
        "eventTime": rfc3339(jiff::Timestamp::now() - ago),
        "type": "Warning", "reason": "ReconcileTimedOut", "action": "Reconcile",
        "note": format!(
            "{kind} reconcile did not finish within {deadline}s: the controller abandoned \
             this pass and will retry it; nothing was written to this object's status"
        ),
        "regarding": { "apiVersion": "apprafter.io/v1alpha1", "kind": kind,
                       "name": name, "namespace": "apps", "uid": format!("uid-{name}") },
        "reportingController": "apprafter-resourceclaim-provisioner"
    }]})
}

fn volume() -> Value {
    object(
        "SharedVolume",
        "data",
        json!({ "ready": true, "refCount": 2, "pvcRef": "sv-data" }),
    )
}

#[test]
fn volume_status_names_an_abandoned_pass() {
    let sandbox = Sandbox::new(&[
        (VOLUME_GET, Reply::Json(volume())),
        (
            VOLUME_EVENTS,
            Reply::Json(abandoned(
                "SharedVolume",
                "data",
                SignedDuration::from_mins(3),
                60,
            )),
        ),
    ]);
    let (ok, stdout, stderr) = sandbox.run(&["volume", "status", "data", "-n", "apps"]);
    assert!(ok, "stdout:\n{stdout}\nstderr:\n{stderr}");
    assert!(
        stdout.contains(
            "  Reconcile:   last timed out 3 minutes ago (did not finish within 60s); the \
             operator retries on its own"
        ),
        "{stdout}"
    );
    let calls = sandbox.kubectl_calls();
    assert_eq!(calls, [VOLUME_GET, VOLUME_EVENTS], "{calls:#?}");
}

#[test]
fn volume_status_against_an_operator_without_the_event_prints_nothing_extra() {
    let sandbox = Sandbox::new(&[
        (VOLUME_GET, Reply::Json(volume())),
        (VOLUME_EVENTS, Reply::Json(json!({ "items": [] }))),
    ]);
    let (ok, stdout, stderr) = sandbox.run(&["volume", "status", "data", "-n", "apps"]);
    assert!(ok, "stdout:\n{stdout}\nstderr:\n{stderr}");
    assert!(!stdout.contains("Reconcile"), "{stdout}");
    assert!(stdout.contains("  Ref count:   2"), "{stdout}");
}

#[test]
fn volume_status_is_quiet_once_the_provisioner_has_written_the_status_since() {
    // A status write under the provisioner's own field manager after the
    // Event: a later pass got through. kubectl returns `managedFields` only
    // under `--show-managed-fields`, which `VOLUME_GET` asks for; a plain
    // read would see none, and keep the line until the Event expired.
    let mut recovered = volume();
    recovered["metadata"]["managedFields"] = json!([{
        "manager": "resourceclaim-provisioner", "operation": "Apply",
        "apiVersion": "apprafter.io/v1alpha1", "subresource": "status",
        "time": (jiff::Timestamp::now() - SignedDuration::from_mins(1)).strftime("%Y-%m-%dT%H:%M:%SZ").to_string(),
        "fieldsType": "FieldsV1", "fieldsV1": { "f:status": {} }
    }]);
    let sandbox = Sandbox::new(&[
        (VOLUME_GET, Reply::Json(recovered)),
        (
            VOLUME_EVENTS,
            Reply::Json(abandoned(
                "SharedVolume",
                "data",
                SignedDuration::from_mins(3),
                60,
            )),
        ),
    ]);
    let (ok, stdout, stderr) = sandbox.run(&["volume", "status", "data", "-n", "apps"]);
    assert!(ok, "stdout:\n{stdout}\nstderr:\n{stderr}");
    assert!(!stdout.contains("Reconcile"), "{stdout}");
    assert!(stdout.contains("  Ref count:   2"), "{stdout}");
    let calls = sandbox.kubectl_calls();
    assert_eq!(calls, [VOLUME_GET, VOLUME_EVENTS], "{calls:#?}");
}

#[test]
fn a_reader_who_may_not_list_events_gets_the_volume_and_no_warning() {
    let sandbox = Sandbox::new(&[
        (VOLUME_GET, Reply::Json(volume())),
        (
            VOLUME_EVENTS,
            Reply::Fail(
                "Error from server (Forbidden): events.events.k8s.io is forbidden: User \
                 \"reader\" cannot list resource \"events\"",
            ),
        ),
    ]);
    let (ok, stdout, stderr) = sandbox.run(&["volume", "status", "data", "-n", "apps"]);
    assert!(ok, "stdout:\n{stdout}\nstderr:\n{stderr}");
    assert!(!stdout.contains("Reconcile"), "{stdout}");
    assert!(stdout.contains("  Ref count:   2"), "{stdout}");
    assert!(stderr.trim().is_empty(), "{stderr}");
}

#[test]
fn db_status_names_an_abandoned_pass() {
    let database = object(
        "SharedDatabase",
        "orders",
        json!({ "ready": true, "refCount": 0, "database": "shd_apps_orders" }),
    );
    let sandbox = Sandbox::new(&[
        (DATABASE_GET, Reply::Json(database)),
        (CLAIMS, Reply::Json(json!({ "items": [] }))),
        (
            DATABASE_EVENTS,
            Reply::Json(abandoned(
                "SharedDatabase",
                "orders",
                SignedDuration::from_mins(2),
                120,
            )),
        ),
        (DATABASE_ROLE_EVENTS, Reply::Json(json!({ "items": [] }))),
    ]);
    let (ok, stdout, stderr) = sandbox.run(&["db", "status", "orders", "-n", "apps"]);
    assert!(ok, "stdout:\n{stdout}\nstderr:\n{stderr}");
    assert!(
        stdout.contains(
            "  Reconcile:    last timed out 2 minutes ago (did not finish within 120s); the \
             operator retries on its own"
        ),
        "{stdout}"
    );
    let calls = sandbox.kubectl_calls();
    assert_eq!(
        calls,
        [DATABASE_GET, CLAIMS, DATABASE_EVENTS, DATABASE_ROLE_EVENTS],
        "{calls:#?}"
    );
}

#[test]
fn db_status_is_quiet_once_the_provisioner_has_written_the_status_since() {
    // A status write under the provisioner's own field manager after the
    // Event: a later pass got through. kubectl returns `managedFields` only
    // under `--show-managed-fields`, which `DATABASE_GET` asks for; a plain
    // read would see none, and keep the line until the Event expired.
    let mut recovered = object(
        "SharedDatabase",
        "orders",
        json!({ "ready": true, "refCount": 0, "database": "shd_apps_orders" }),
    );
    recovered["metadata"]["managedFields"] = json!([{
        "manager": "resourceclaim-provisioner", "operation": "Apply",
        "apiVersion": "apprafter.io/v1alpha1", "subresource": "status",
        "time": (jiff::Timestamp::now() - SignedDuration::from_mins(1)).strftime("%Y-%m-%dT%H:%M:%SZ").to_string(),
        "fieldsType": "FieldsV1", "fieldsV1": { "f:status": {} }
    }]);
    let sandbox = Sandbox::new(&[
        (DATABASE_GET, Reply::Json(recovered)),
        (CLAIMS, Reply::Json(json!({ "items": [] }))),
        (
            DATABASE_EVENTS,
            Reply::Json(abandoned(
                "SharedDatabase",
                "orders",
                SignedDuration::from_mins(2),
                120,
            )),
        ),
        (DATABASE_ROLE_EVENTS, Reply::Json(json!({ "items": [] }))),
    ]);
    let (ok, stdout, stderr) = sandbox.run(&["db", "status", "orders", "-n", "apps"]);
    assert!(ok, "stdout:\n{stdout}\nstderr:\n{stderr}");
    assert!(!stdout.contains("Reconcile"), "{stdout}");
    assert!(stdout.contains("  Bound apps:   0"), "{stdout}");
    let calls = sandbox.kubectl_calls();
    assert_eq!(
        calls,
        [DATABASE_GET, CLAIMS, DATABASE_EVENTS, DATABASE_ROLE_EVENTS],
        "{calls:#?}"
    );
}

/// One registration of `web` that deploys the AppRafter Application `web`
/// into `apps`.
fn web_registration() -> Value {
    json!({ "items": [{
        "apiVersion": "argoproj.io/v1alpha1", "kind": "Application",
        "metadata": {
            "name": "web", "namespace": "argocd",
            "labels": { "apprafter.io/application": "web" }
        },
        "spec": { "destination": { "namespace": "apps" } },
        "status": {
            "sync": { "status": "Synced" }, "health": { "status": "Healthy" },
            "resources": [{ "group": "apprafter.io", "version": "v1alpha1",
                            "kind": "Application", "name": "web", "namespace": "apps" }]
        }
    }]})
}

/// `web`'s claim `web-pg`, as the claims LIST returns it.
fn web_claim() -> Value {
    let mut claim = object(
        "ResourceClaim",
        "web-pg",
        json!({ "provider": "cnpg", "ready": true, "connectionSecretRef": "web-pg-conn" }),
    );
    claim["metadata"]["ownerReferences"] = json!([{ "kind": "Application", "name": "web" }]);
    claim
}

#[test]
fn app_status_names_an_abandoned_claim_pass_under_the_claims_table() {
    // One registration of `web` that deploys the AppRafter Application
    // `web` into `apps`. Every read this test does not answer (the inner
    // Application, pods, services) fails as NotFound, and `app status`
    // carries on past it, as it does on a cluster.
    let sandbox = Sandbox::new(&[
        (APP_REGISTRATIONS, Reply::Json(web_registration())),
        (APP_CLAIMS, Reply::Json(json!({ "items": [web_claim()] }))),
        (
            APP_CLAIM_EVENTS,
            Reply::Json(abandoned(
                "ResourceClaim",
                "web-pg",
                SignedDuration::from_mins(3),
                120,
            )),
        ),
    ]);
    let (ok, stdout, stderr) = sandbox.run(&["app", "status", "web"]);
    assert!(ok, "stdout:\n{stdout}\nstderr:\n{stderr}");
    assert!(
        stdout.contains(
            "  web-pg — Reconcile:\n    last timed out 3 minutes ago (did not finish within \
             120s)\n    the operator retries on its own\n"
        ),
        "{stdout}"
    );
    let calls = sandbox.kubectl_calls();
    let at = |args: &str| calls.iter().position(|c| c == args);
    assert!(
        at(APP_CLAIMS).is_some() && at(APP_CLAIMS) < at(APP_CLAIM_EVENTS),
        "the claims, then their Events: {calls:#?}"
    );
    assert_eq!(
        calls
            .iter()
            .filter(|c| c.contains("events.events.k8s.io"))
            .count(),
        1,
        "one Event LIST for the whole claims table: {calls:#?}"
    );
}

#[test]
fn app_status_is_quiet_once_the_provisioner_has_written_the_claims_status_since() {
    // A status write under the provisioner's own field manager after the
    // Event: a later pass got through. kubectl returns `managedFields` only
    // under `--show-managed-fields`, which `APP_CLAIMS` asks for; a plain
    // read would see none, and keep the block until the Event expired.
    let mut recovered = web_claim();
    recovered["metadata"]["managedFields"] = json!([{
        "manager": "resourceclaim-provisioner", "operation": "Apply",
        "apiVersion": "apprafter.io/v1alpha1", "subresource": "status",
        "time": (jiff::Timestamp::now() - SignedDuration::from_mins(1)).strftime("%Y-%m-%dT%H:%M:%SZ").to_string(),
        "fieldsType": "FieldsV1", "fieldsV1": { "f:status": {} }
    }]);
    let sandbox = Sandbox::new(&[
        (APP_REGISTRATIONS, Reply::Json(web_registration())),
        (APP_CLAIMS, Reply::Json(json!({ "items": [recovered] }))),
        (
            APP_CLAIM_EVENTS,
            Reply::Json(abandoned(
                "ResourceClaim",
                "web-pg",
                SignedDuration::from_mins(3),
                120,
            )),
        ),
    ]);
    let (ok, stdout, stderr) = sandbox.run(&["app", "status", "web"]);
    assert!(ok, "stdout:\n{stdout}\nstderr:\n{stderr}");
    assert!(!stdout.contains("Reconcile"), "{stdout}");
    assert!(
        stdout.contains("  web-pg "),
        "the claims table itself: {stdout}"
    );
    let calls = sandbox.kubectl_calls();
    let at = |args: &str| calls.iter().position(|c| c == args);
    assert!(
        at(APP_CLAIMS).is_some() && at(APP_CLAIMS) < at(APP_CLAIM_EVENTS),
        "the claims, then their Events: {calls:#?}"
    );
}

#[test]
fn db_status_surfaces_left_behind_consumer_role_even_after_later_status_write() {
    let mut database = object(
        "SharedDatabase",
        "orders",
        json!({ "ready": true, "refCount": 0, "database": "shd_apps_orders" }),
    );
    database["metadata"]["managedFields"] = json!([{
        "manager": "resourceclaim-provisioner", "operation": "Apply",
        "apiVersion": "apprafter.io/v1alpha1", "subresource": "status",
        "time": (jiff::Timestamp::now() - SignedDuration::from_mins(1)).strftime("%Y-%m-%dT%H:%M:%SZ").to_string(),
    }]);
    let ts = jiff::Timestamp::now() - SignedDuration::from_mins(4);
    let event_time = format!(
        "{}.{:06}Z",
        ts.strftime("%Y-%m-%dT%H:%M:%S"),
        ts.subsec_nanosecond() / 1_000
    );
    let role_events = json!({
        "items": [
            {
                "apiVersion": "events.k8s.io/v1", "kind": "Event",
                "eventTime": event_time,
                "type": "Warning",
                "reason": "ConsumerRoleNotDropped",
                "note": "Postgres role 'claim_apps_web' for deleted consumer apps/web was NOT dropped (lock wait) — drop it by hand",
                "regarding": {
                    "apiVersion": "apprafter.io/v1alpha1", "kind": "SharedDatabase",
                    "name": "orders", "namespace": "apps", "uid": "uid-orders"
                }
            },
            {
                "apiVersion": "events.k8s.io/v1", "kind": "Event",
                "eventTime": event_time,
                "type": "Warning",
                "reason": "ConsumerRoleNotDropped",
                "note": "Postgres role 'claim_apps_stale' was NOT dropped (stale uid)",
                "regarding": {
                    "apiVersion": "apprafter.io/v1alpha1", "kind": "SharedDatabase",
                    "name": "orders", "namespace": "apps", "uid": "uid-prior-db"
                }
            }
        ]
    });
    let sandbox = Sandbox::new(&[
        (DATABASE_GET, Reply::Json(database)),
        (CLAIMS, Reply::Json(json!({ "items": [] }))),
        (DATABASE_EVENTS, Reply::Json(json!({ "items": [] }))),
        (DATABASE_ROLE_EVENTS, Reply::Json(role_events)),
    ]);
    let (ok, stdout, stderr) = sandbox.run(&["db", "status", "orders", "-n", "apps"]);
    assert!(ok, "stdout:\n{stdout}\nstderr:\n{stderr}");
    assert!(
        stdout.contains("  Left-behind:  Postgres role 'claim_apps_web' for deleted consumer apps/web was NOT dropped (lock wait) — drop it by hand (4 minutes ago)"),
        "{stdout}"
    );
    assert!(
        !stdout.contains("claim_apps_stale"),
        "a mismatched uid must not surface: {stdout}"
    );
}

#[test]
fn repo_creds_show_surfaces_and_clears_reconcile_timeout() {
    let mut cred = object("SourceCredential", "acme", json!({}));
    cred["metadata"]["namespace"] = json!("apprafter-system");
    cred["spec"] = json!({ "git": { "repoPrefixes": ["github.com/acme/"] } });

    let mut ev = abandoned("SourceCredential", "acme", SignedDuration::from_mins(3), 90);
    ev["items"][0]["reportingController"] = json!("apprafter-sourcecredential");
    ev["items"][0]["regarding"]["namespace"] = json!("apprafter-system");

    let sandbox = Sandbox::new(&[
        (SOURCE_CRED_GET, Reply::Json(cred.clone())),
        (SOURCE_CRED_EVENTS, Reply::Json(ev.clone())),
    ]);
    let (ok, stdout, stderr) = sandbox.run(&["repo", "creds", "show", "acme"]);
    assert!(ok, "stdout:\n{stdout}\nstderr:\n{stderr}");
    assert!(
        stdout.contains("  Reconcile:      last timed out 3 minutes ago (did not finish within 90s); the operator retries on its own"),
        "{stdout}"
    );

    let mut recovered = cred;
    recovered["metadata"]["managedFields"] = json!([{
        "manager": "apprafter-sourcecredential", "operation": "Apply",
        "subresource": "status",
        "time": (jiff::Timestamp::now() - SignedDuration::from_mins(1)).strftime("%Y-%m-%dT%H:%M:%SZ").to_string(),
    }]);
    let sandbox = Sandbox::new(&[
        (SOURCE_CRED_GET, Reply::Json(recovered)),
        (SOURCE_CRED_EVENTS, Reply::Json(ev)),
    ]);
    let (ok, stdout, stderr) = sandbox.run(&["repo", "creds", "show", "acme"]);
    assert!(ok, "stdout:\n{stdout}\nstderr:\n{stderr}");
    assert!(!stdout.contains("Reconcile:"), "{stdout}");
}

#[test]
fn migration_list_surfaces_and_clears_reconcile_timeout() {
    let mut plan = object("MigrationPlan", "upgrade", json!({ "phase": "approved" }));
    plan["spec"] = json!({ "scope": { "type": "platform" } });

    let mut ev = abandoned(
        "MigrationPlan",
        "upgrade",
        SignedDuration::from_mins(4),
        190,
    );
    ev["items"][0]["reportingController"] = json!("apprafter-migration-controller");

    let sandbox = Sandbox::new(&[
        (
            MIGRATION_LIST_GET,
            Reply::Json(json!({ "items": [plan.clone()] })),
        ),
        (MIGRATION_EVENTS, Reply::Json(ev.clone())),
    ]);
    let (ok, stdout, stderr) = sandbox.run(&["migration", "list"]);
    assert!(ok, "stdout:\n{stdout}\nstderr:\n{stderr}");
    assert!(
        stdout.contains("Reconcile:\n  apps/upgrade: last timed out 4 minutes ago (did not finish within 190s); the operator retries on its own"),
        "{stdout}"
    );

    let mut recovered = plan;
    recovered["metadata"]["managedFields"] = json!([{
        "manager": "migration-controller", "operation": "Apply",
        "subresource": "status",
        "time": (jiff::Timestamp::now() - SignedDuration::from_mins(1)).strftime("%Y-%m-%dT%H:%M:%SZ").to_string(),
    }]);
    let sandbox = Sandbox::new(&[
        (
            MIGRATION_LIST_GET,
            Reply::Json(json!({ "items": [recovered] })),
        ),
        (MIGRATION_EVENTS, Reply::Json(ev)),
    ]);
    let (ok, stdout, stderr) = sandbox.run(&["migration", "list"]);
    assert!(ok, "stdout:\n{stdout}\nstderr:\n{stderr}");
    assert!(!stdout.contains("Reconcile:"), "{stdout}");
}

/// The adapted fake itself, verified without the Spawn suite: the generated
/// script insists on the mandatory cache pair (ADR 0072) — the raw argv is
/// logged with the pair, a call without the pair refuses before any scenario
/// arm matches, and the pair is shifted off so the arms see the verbs. The
/// script is run by its owned absolute path; no app, no HOME or PATH change.
#[test]
fn the_fake_kubectl_insists_on_the_mandatory_cache_pair() {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("kubectl.log");
    let marker = dir
        .path()
        .join("apprafter-config")
        .join("run")
        .join("kubectl-no-cache");
    fs::create_dir_all(marker.parent().unwrap()).unwrap();
    fs::write(&marker, b"").unwrap();
    let fake = dir.path().join("kubectl");
    cli_core::fsutil::testing::executable_with(
        &fake,
        kubectl_script(&log, "  'get events')\n    echo '[]'\n    exit 0 ;;\n").as_bytes(),
    );

    let with_pair = std::process::Command::new(&fake)
        .arg("--cache-dir")
        .arg(&marker)
        .args(["get", "events"])
        .output()
        .unwrap();
    assert!(
        with_pair.status.success(),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&with_pair.stdout),
        String::from_utf8_lossy(&with_pair.stderr)
    );
    let logged = fs::read_to_string(&log).unwrap();
    // One recorded line: the line-oriented normalizer takes it without the
    // file's trailing newline.
    let logged = logged.trim_end();
    assert!(
        logged.starts_with(&format!("--cache-dir {} get events", marker.display())),
        "the raw argv is logged with the pair: {logged}"
    );
    // The actual normalizer runs against the fake's record: the marker it
    // names is the owned, absolute, no-follow ordinary empty file, and the
    // normalized argv is EXACTLY the verbs — both cache tokens consumed.
    assert_eq!(retained_marker(logged), marker);
    assert_eq!(normalized_call(logged, &marker), "get events");

    fs::write(&log, b"").unwrap();
    let without_pair = std::process::Command::new(&fake)
        .args(["get", "events"])
        .output()
        .unwrap();
    assert!(
        !without_pair.status.success(),
        "a call without the pair is refused"
    );
    assert!(
        String::from_utf8_lossy(&without_pair.stderr)
            .contains("the mandatory --cache-dir pair did not lead the arguments"),
        "the refusal names the missing pair: {}",
        String::from_utf8_lossy(&without_pair.stderr)
    );
    // The raw argv is logged BEFORE the pair check (log-then-assert), so a
    // refused call leaves its pair-less argv on the record — which is what
    // `kubectl_calls` would refuse when reading it back.
    assert_eq!(
        fs::read_to_string(&log).unwrap(),
        "get events\n",
        "the refused call is logged raw, without any pair"
    );

    // Meaningful negatives through the same helper, each against an OWNED
    // unsafe entry whose bytes stay untouched:
    // 1. a symlink at the marker path — no-follow is the whole point.
    let target = dir.path().join("link-target");
    fs::write(&target, b"real").unwrap();
    fs::remove_file(&marker).unwrap();
    std::os::unix::fs::symlink(&target, &marker).unwrap();
    let refused = refused_retained_marker(logged);
    assert!(
        refused.contains("is a link"),
        "the link is refused no-follow: {refused}"
    );
    assert!(
        marker.symlink_metadata().unwrap().file_type().is_symlink(),
        "the owned symlink stands as it was"
    );
    assert_eq!(
        fs::read(&target).unwrap(),
        b"real",
        "the target's bytes are untouched"
    );

    // 2. a nonempty ordinary file — the empty predicate refuses it.
    fs::remove_file(&marker).unwrap();
    fs::write(&marker, b"left in place").unwrap();
    let refused = refused_retained_marker(logged);
    assert!(refused.contains("is not empty"), "{refused}");
    assert_eq!(
        fs::read(&marker).unwrap(),
        b"left in place",
        "the refused entry's bytes are untouched"
    );

    // 3. a DIFFERENT owned empty ordinary marker does not satisfy the
    // expected root: the actual normalizer refuses the pin, and both
    // fixtures are untouched.
    fs::write(&marker, b"").unwrap();
    let wrong_root = dir.path().join("other-config").join("run");
    fs::create_dir_all(&wrong_root).unwrap();
    let wrong = wrong_root.join("kubectl-no-cache");
    fs::write(&wrong, b"").unwrap();
    let refused = refused_normalized(logged, &wrong);
    assert!(
        refused.contains("the expected marker"),
        "a wrong owned empty marker is refused by the pin: {refused}"
    );
    assert_eq!(
        fs::read(&wrong).unwrap(),
        b"",
        "the wrong fixture is untouched"
    );
    assert_eq!(
        fs::read(&marker).unwrap(),
        b"",
        "the real marker is untouched"
    );
}

/// [`retained_marker`]'s panic message for an entry it must refuse — the
/// negative-proof form of the same assertion (a refusal, never a repair).
fn refused_retained_marker(raw_line: &str) -> String {
    refusal_of(|| retained_marker(raw_line).to_string_lossy().into_owned())
}

/// [`normalized_call`]'s panic message when the expected-marker pin must
/// refuse — the negative-proof form of the shared normalizer.
fn refused_normalized(raw_line: &str, expected: &Path) -> String {
    refusal_of(|| normalized_call(raw_line, expected))
}

/// Runs `try_it` expecting its panic: the refusal text is the proof, and a
/// run that does NOT panic fails the caller ("refused, not accepted").
fn refusal_of(try_it: impl FnOnce() -> String) -> String {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(try_it))
        .err()
        .map(|payload| {
            payload
                .downcast_ref::<String>()
                .cloned()
                .or_else(|| {
                    payload
                        .downcast_ref::<&'static str>()
                        .map(|s| (*s).to_string())
                })
                .unwrap_or_else(|| "an unnamed refusal".to_string())
        })
        .expect("the unsafe marker must be refused, not accepted")
}
