// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! D.5-b: `Kube::{get, list, raw}` (overview §3.1; B1, B2, B70–B73) and ADR 0072's
//! mandatory shared no-cache marker: what kubectl is given — the client's flags, today's
//! argv, the materialised file, nothing ambient, and the decoration's appended
//! `--cache-dir` pair as the final argv entries — on the shell fake (Unix); the three
//! reading rules, the error shapes, the cancel and our own deadline on `FakeKube` (every
//! OS) and the shell fake. No test measures time (GOTCHA-332): a hung fake blocks on a FIFO
//! nobody writes, and a test waits for the fake's own marker.
#![cfg_attr(not(unix), allow(dead_code, unused_imports))]

use std::path::{Path, PathBuf};
use std::time::Duration;

use cli_core::kubectl_cache::MarkerLocationError;
use serde_json::json;

use super::*;
use crate::context::PathSource;
use crate::runtime::materialise;

const YAML: &str = "apiVersion: v1\nkind: Config\nclusters: []\n";
const UNAUTHORIZED: &str = "error: You must be logged in to the server (Unauthorized)";
const FORBIDDEN: &str = "Error from server (Forbidden): platformstacks.apprafter.io \
                         \"apprafter\" is forbidden: User \"system:serviceaccount:x:y\" cannot \
                         get resource \"platformstacks\"";

/// A context whose only tool directory is `bin`, and a kubeconfig materialised in its runtime
/// dir; `kube()` once a kubectl is in `bin`.
struct Rig {
    dir: tempfile::TempDir,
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
        dir,
        bin,
        ctx,
        file,
    }
}

impl Rig {
    fn kube(&self) -> KubectlKube {
        KubectlKube::new(&self.ctx, &self.file).unwrap()
    }

    fn path(&self) -> String {
        self.file.path().display().to_string()
    }
}

/// A `kubectl` that is a file and nothing more, on every OS: it resolves, and is never run.
fn inert_kubectl(bin: &Path) -> PathBuf {
    let path = bin.join(format!("kubectl{}", std::env::consts::EXE_SUFFIX));
    std::fs::write(&path, "").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    path
}

fn nodes() -> KubeGet<'static> {
    KubeGet {
        resource: "nodes",
        name: None,
        scope: KubeScope::Default,
    }
}

/// B1: each read's argv is the CLI's own for its scope — neither `-n` nor `-A`, `-n <ns>`, or
/// `-A` — and an empty selector stays an argument of its own (`-l ""`), as the roll-up lists.
#[test]
fn each_read_builds_todays_argv_for_its_scope() {
    let get = |name: Option<&'static str>, scope: KubeScope<'static>| {
        KubeGet {
            resource: "platformstack",
            name,
            scope,
        }
        .args()
    };
    assert_eq!(
        get(Some("apprafter"), KubeScope::Default),
        ["get", "platformstack", "apprafter", "-o", "json"]
    );
    assert_eq!(
        get(None, KubeScope::Namespace("argocd")),
        ["get", "platformstack", "-n", "argocd", "-o", "json"]
    );
    assert_eq!(
        get(None, KubeScope::AllNamespaces),
        ["get", "platformstack", "-A", "-o", "json"]
    );
    let list = |scope: KubeScope<'static>| {
        KubeList {
            resource: "application.apprafter.io",
            selector: "",
            scope,
        }
        .args()
    };
    assert_eq!(
        list(KubeScope::AllNamespaces),
        [
            "get",
            "application.apprafter.io",
            "-l",
            "",
            "-A",
            "-o",
            "json"
        ]
    );
    assert_eq!(
        list(KubeScope::Namespace("argocd")),
        [
            "get",
            "application.apprafter.io",
            "-l",
            "",
            "-n",
            "argocd",
            "-o",
            "json"
        ]
    );
    assert_eq!(
        raw_args("/apis/metrics.k8s.io/v1beta1/nodes"),
        ["get", "--raw", "/apis/metrics.k8s.io/v1beta1/nodes"]
    );
}

/// ADR 0072: the client flags are the materialised file and the request timeout only — the
/// cache pair is no longer a client argument. The mandatory marker is the decoration of
/// the resolved command (the real-path tests below), never an optional client choice.
#[test]
fn client_args_carry_no_cache_flag_the_marker_is_the_decoration() {
    let r = rig(Duration::from_secs(7));
    inert_kubectl(&r.bin);
    let flags = |kube: KubectlKube| -> Vec<String> {
        kube.client_args()
            .into_iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect()
    };
    let path = r.path();
    assert_eq!(
        flags(r.kube()),
        ["--kubeconfig", path.as_str(), "--request-timeout=7s"]
    );
    // And the context the rig builds snapshots the marker under its own config root: the
    // decoration reads that snapshot, never an ambient choice.
    assert_eq!(
        r.ctx.marker_location().unwrap().path(),
        r.dir
            .path()
            .join("config")
            .join("run")
            .join("kubectl-no-cache"),
        "{:?}",
        r.ctx.marker_location()
    );
}

/// B1, S4: a get runs kubectl with the client's flags in front of today's argv, the
/// materialised file in `KUBECONFIG` too — never the ambient one — and parses its answer.
#[cfg(unix)]
#[test]
fn a_get_runs_kubectl_with_the_client_flags_then_todays_argv() {
    let r = rig(Duration::from_secs(1));
    super::tests::fake_kubectl(
        &r.bin,
        concat!(
            "for a in \"$@\"; do printf '%s\\n' \"$a\"; done > \"${0%/*}/argv\"\n",
            "printf '%s' \"$KUBECONFIG\" > \"${0%/*}/kubeconfig-env\"\n",
            "printf '%s' '{\"kind\":\"PlatformStack\",\"metadata\":{\"name\":\"apprafter\"}}'",
        ),
    );
    let q = KubeGet {
        resource: "platformstack",
        name: Some("apprafter"),
        scope: KubeScope::Default,
    };
    let got = r.kube().get(&q, &CancellationToken::new()).unwrap();
    assert_eq!(
        got,
        Some(json!({"kind": "PlatformStack", "metadata": {"name": "apprafter"}}))
    );
    let argv = std::fs::read_to_string(r.bin.join("argv")).unwrap();
    let path = r.path();
    let marker = r
        .dir
        .path()
        .join("config")
        .join("run")
        .join("kubectl-no-cache")
        .display()
        .to_string();
    // ADR 0072: the mandatory pair trails — the client's flags and the call's own argv
    // first, exactly one appended cache pair naming the context's snapshot.
    assert_eq!(
        argv.lines().collect::<Vec<_>>(),
        [
            "--kubeconfig",
            path.as_str(),
            "--request-timeout=1s",
            "get",
            "platformstack",
            "apprafter",
            "-o",
            "json",
            "--cache-dir",
            marker.as_str()
        ]
    );
    assert_eq!(
        std::fs::read_to_string(r.bin.join("kubeconfig-env")).unwrap(),
        path
    );
}

/// B1: a list and a raw read put the same flags in front of their own argv; the list's items
/// and the raw answer come back parsed.
#[cfg(unix)]
#[test]
fn a_list_and_a_raw_read_put_the_same_flags_in_front() {
    let r = rig(Duration::from_secs(2));
    super::tests::fake_kubectl(
        &r.bin,
        concat!(
            "printf '%s\\n' \"$@\" . >> \"${0%/*}/argv\"\n",
            "case \"$*\" in\n",
            // The decoration appends the cache pair after the call's own argv, so the
            // patterns tolerate (and the assertions below pin) exactly one trailing pair.
            "  *' get pods -l app=web -n apps -o json'*) printf '%s' ",
            "'{\"items\":[{\"metadata\":{\"name\":\"a\"}},{\"metadata\":{\"name\":\"b\"}}]}' ;;\n",
            "  *' get --raw /healthz'*) printf '%s' '{\"ok\":true}' ;;\n",
            "  *) printf 'unexpected: %s\\n' \"$*\" >&2; exit 9 ;;\n",
            "esac",
        ),
    );
    let kube = r.kube();
    let cancel = CancellationToken::new();
    let pods = KubeList {
        resource: "pods",
        selector: "app=web",
        scope: KubeScope::Namespace("apps"),
    };
    let items = kube.list(&pods, &cancel).unwrap();
    assert_eq!(
        items
            .iter()
            .map(|i| i["metadata"]["name"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["a", "b"]
    );
    assert_eq!(
        kube.raw("/healthz", &cancel).unwrap(),
        Ok(json!({"ok": true}))
    );
    let mut calls: Vec<Vec<String>> = Vec::new();
    let mut call = Vec::new();
    for line in std::fs::read_to_string(r.bin.join("argv")).unwrap().lines() {
        if line == "." {
            calls.push(std::mem::take(&mut call));
        } else {
            call.push(line.to_string());
        }
    }
    let with_flags = |rest: &[&str]| -> Vec<String> {
        let path = r.path();
        let marker = r
            .dir
            .path()
            .join("config")
            .join("run")
            .join("kubectl-no-cache")
            .display()
            .to_string();
        let mut expected: Vec<String> = ["--kubeconfig", path.as_str(), "--request-timeout=2s"]
            .iter()
            .chain(rest)
            .map(|a| (*a).to_string())
            .collect();
        // ADR 0072: the decoration appends exactly one trailing cache pair.
        expected.push("--cache-dir".to_string());
        expected.push(marker);
        expected
    };
    assert_eq!(
        calls,
        [
            with_flags(&["get", "pods", "-l", "app=web", "-n", "apps", "-o", "json"]),
            with_flags(&["get", "--raw", "/healthz"]),
        ]
    );
}

/// ADR 0072: the marker the real path appends is the context's snapshot — a retained,
/// empty, ordinary, owner-only file at `<config root>/run/kubectl-no-cache` — unchanged by
/// a successful read through an owned absolute fake (never a real kubectl, never a host
/// resolution). The pair is the decoration's append: the LAST two argv entries.
#[cfg(unix)]
#[test]
fn the_real_path_appends_the_snapshotted_marker_and_retains_it_empty_and_ordinary() {
    let r = rig(Duration::from_secs(1));
    super::tests::fake_kubectl(
        &r.bin,
        concat!(
            "for a in \"$@\"; do printf '%s\\n' \"$a\"; done > \"${0%/*}/argv\"\n",
            "printf '%s' '{\"items\":[]}'",
        ),
    );
    let marker = r
        .dir
        .path()
        .join("config")
        .join("run")
        .join("kubectl-no-cache");
    r.kube().get(&nodes(), &CancellationToken::new()).unwrap();
    // The appended pair names exactly the snapshotted path, as the final two argv entries.
    let argv = std::fs::read_to_string(r.bin.join("argv")).unwrap();
    let lines: Vec<&str> = argv.lines().collect();
    let marker_text = marker.display().to_string();
    assert_eq!(
        lines[lines.len() - 2..],
        ["--cache-dir", marker_text.as_str()],
        "the trailing pair names the snapshot, not an ambient choice"
    );
    // Retained after the run: still there, still an empty ordinary owner-only file that
    // passes the shared validation — nothing truncated, replaced or unlinked.
    let metadata = std::fs::metadata(&marker).unwrap();
    assert!(metadata.is_file(), "{marker:?}");
    assert_eq!(metadata.len(), 0, "{marker:?}");
    cli_core::kubectl_cache::validate_existing_marker(&marker)
        .unwrap_or_else(|e| panic!("{marker:?}: {e}"));
}

/// ADR 0072: an unsafe entry at the marker path — here a directory — refuses the managed
/// command BEFORE any child: the error is the preparation's own contextual one, the fake
/// never runs, and the unsafe entry is left exactly as it was (never healed, truncated or
/// replaced).
#[cfg(unix)]
#[test]
fn an_unsafe_existing_marker_refuses_the_command_before_any_child() {
    let r = rig(Duration::from_secs(1));
    super::tests::fake_kubectl(
        &r.bin,
        "for a in \"$@\"; do printf '%s\\n' \"$a\"; done > \"${0%/*}/argv\"\n",
    );
    let marker = r
        .dir
        .path()
        .join("config")
        .join("run")
        .join("kubectl-no-cache");
    std::fs::create_dir(&marker).unwrap();
    match r.kube().get(&nodes(), &CancellationToken::new()) {
        Err(CoreError::Kube {
            kind: KubeErrorKind::Other,
            detail,
        }) => {
            assert!(
                detail.contains("prepare kubectl (no-cache marker)"),
                "{detail}"
            );
        }
        other => panic!("expected the marker preparation refusal, got {other:?}"),
    }
    // The refusal happened before any spawn: the fake's log was never written.
    assert!(
        !r.bin.join("argv").exists(),
        "nothing may run behind a refused marker"
    );
    // The unsafe entry is retained as it was — a directory, never healed or replaced.
    assert!(marker.is_dir(), "{marker:?} must be left untouched");
}

/// ADR 0072 through the real public API: a `KubeGet` whose dynamic resource field carries a
/// duplicate cache flag in the equals spelling reaches a FULLY configured command, whose
/// decoration must refuse it BEFORE any managed child — the fake's argv log is never
/// written, and the run's own marker stays valid, empty and retained.
#[cfg(unix)]
#[test]
fn a_public_get_refuses_a_duplicate_cache_flag_in_the_equals_spelling_before_any_child() {
    let r = rig(Duration::from_secs(1));
    super::tests::fake_kubectl(
        &r.bin,
        "for a in \"$@\"; do printf '%s\\n' \"$a\"; done > \"${0%/*}/argv\"\n",
    );
    let q = KubeGet {
        resource: "--cache-dir=/owned-other",
        name: None,
        scope: KubeScope::Default,
    };
    let marker = r
        .dir
        .path()
        .join("config")
        .join("run")
        .join("kubectl-no-cache");
    match r.kube().get(&q, &CancellationToken::new()) {
        Err(CoreError::Kube {
            kind: KubeErrorKind::Other,
            detail,
        }) => {
            assert!(
                detail.contains("decorate kubectl (no-cache marker)"),
                "{detail}"
            );
        }
        other => panic!("expected the decoration refusal, got {other:?}"),
    }
    assert!(
        !r.bin.join("argv").exists(),
        "nothing may run behind the refusal"
    );
    // The run's own marker was prepared and stays valid, empty, retained.
    assert!(marker.is_file(), "{marker:?}");
    assert_eq!(std::fs::metadata(&marker).unwrap().len(), 0);
    cli_core::kubectl_cache::validate_existing_marker(&marker)
        .unwrap_or_else(|e| panic!("{marker:?}: {e}"));
}

/// ADR 0072 through the real public API: the split spelling — `--cache-dir` naming a value
/// in the next argument — is refused by the complete-argv decoration before any managed
/// child, exactly like the equals spelling.
#[cfg(unix)]
#[test]
fn a_public_get_refuses_a_split_cache_flag_pair_before_any_child() {
    let r = rig(Duration::from_secs(1));
    super::tests::fake_kubectl(
        &r.bin,
        "for a in \"$@\"; do printf '%s\\n' \"$a\"; done > \"${0%/*}/argv\"\n",
    );
    let q = KubeGet {
        resource: "--cache-dir",
        name: Some("/owned-other"),
        scope: KubeScope::Default,
    };
    match r.kube().get(&q, &CancellationToken::new()) {
        Err(CoreError::Kube {
            kind: KubeErrorKind::Other,
            detail,
        }) => {
            assert!(
                detail.contains("decorate kubectl (no-cache marker)"),
                "{detail}"
            );
        }
        other => panic!("expected the decoration refusal, got {other:?}"),
    }
    assert!(
        !r.bin.join("argv").exists(),
        "nothing may run behind the refusal"
    );
}

/// ADR 0072 through the real public API: a standalone `--` in the configured argv is
/// refused — everything after it is positional payload, so a stamp appended there would
/// reach kubectl as payload, not as a global flag.
#[cfg(unix)]
#[test]
fn a_public_get_refuses_a_standalone_positional_separator_before_any_child() {
    let r = rig(Duration::from_secs(1));
    super::tests::fake_kubectl(
        &r.bin,
        "for a in \"$@\"; do printf '%s\\n' \"$a\"; done > \"${0%/*}/argv\"\n",
    );
    let q = KubeGet {
        resource: "--",
        name: None,
        scope: KubeScope::Default,
    };
    match r.kube().get(&q, &CancellationToken::new()) {
        Err(CoreError::Kube {
            kind: KubeErrorKind::Other,
            detail,
        }) => {
            assert!(
                detail.contains("decorate kubectl (no-cache marker)"),
                "{detail}"
            );
        }
        other => panic!("expected the decoration refusal, got {other:?}"),
    }
    assert!(
        !r.bin.join("argv").exists(),
        "nothing may run behind the refusal"
    );
}

/// The typed relative-root refusal is retained in the context AND fires on the actual
/// managed read: no marker location, no managed child, no ambient default fallback, and
/// no relative filesystem creation anywhere.
#[cfg(unix)]
#[test]
fn a_relative_context_refuses_the_managed_read_with_no_child_and_no_relative_creation() {
    let r = rig(Duration::from_secs(1));
    super::tests::fake_kubectl(
        &r.bin,
        "for a in \"$@\"; do printf '%s\\n' \"$a\"; done > \"${0%/*}/argv\"\n",
    );
    // The context's explicit root is relative on purpose; the kubeconfig fixture is the
    // absolute rig's (materialised through the absolute context).
    let relative = Context::for_desktop(PathBuf::from("relative/store"), "http://127.0.0.1:1")
        .with_tool_search_path(r.bin.clone().into_os_string(), PathSource::Explicit);
    match relative.marker_location() {
        Err(MarkerLocationError::RelativeRootUnanchored { .. }) => {}
        other => panic!("the typed refusal must sit in the context: {other:?}"),
    }
    // The real command path, driven directly: fields are the kube module's own, and this
    // child module drives the actual `run` path, not a mirror of it.
    let kube = KubectlKube {
        ctx: relative,
        kubeconfig: r.file.path().to_path_buf(),
    };
    match kube.get(&nodes(), &CancellationToken::new()) {
        Err(CoreError::Kube {
            kind: KubeErrorKind::Other,
            detail,
        }) => {
            assert!(
                detail.contains("kubectl no-cache marker location"),
                "{detail}"
            );
        }
        other => panic!("expected the location refusal before any child, got {other:?}"),
    }
    assert!(!r.bin.join("argv").exists(), "no managed child may run");
    assert!(
        !Path::new("relative/store").exists(),
        "no relative filesystem creation"
    );
}

/// B1: the very stderr a get reads as absence is a failure for a list — the kind is not served
/// — named with its selector, kubectl's stderr whole (B2).
#[test]
fn a_get_reads_not_found_as_absence_and_a_list_never_does() {
    let not_found =
        "Error from server (NotFound): the server could not find the requested resource";
    let get = KubeGet {
        resource: "sharedvolume.apprafter.io",
        name: None,
        scope: KubeScope::AllNamespaces,
    };
    let list = KubeList {
        resource: "sharedvolume.apprafter.io",
        selector: "apprafter.io/application=web",
        scope: KubeScope::AllNamespaces,
    };
    let fail = || FakeReply::Fail {
        exit: 1,
        stderr: format!("{not_found}\n"),
    };
    let kube = FakeKube::new().on_get(&get, fail()).on_list(&list, fail());
    let cancel = CancellationToken::new();
    assert_eq!(
        kube.get(&get, &cancel).unwrap(),
        None,
        "a 404 is absence, for the caller to judge"
    );
    match kube.list(&list, &cancel) {
        Err(CoreError::Cli(cli_core::CliError::Kubectl {
            verb,
            resource,
            exit,
            stderr,
            ..
        })) => {
            assert_eq!(
                (verb.as_str(), resource.as_str(), exit),
                (
                    "get",
                    "sharedvolume.apprafter.io -l apprafter.io/application=web",
                    Some(1)
                )
            );
            assert_eq!(stderr, format!("{not_found}\n"));
        }
        other => panic!("a list's not found is the kind not served, never empty: {other:?}"),
    }
    kube.assert_all_answered();
}

/// B2: a failed get is the CLI's own error, so the line that quotes it reads as today — the
/// words, the stderr whole, the remedy of its class.
#[test]
fn a_failed_get_is_the_clis_own_kubectl_error() {
    let get = KubeGet {
        resource: "platformstack",
        name: Some("apprafter"),
        scope: KubeScope::Default,
    };
    let kube = FakeKube::new().on_get(
        &get,
        FakeReply::Fail {
            exit: 1,
            stderr: format!("{FORBIDDEN}\n"),
        },
    );
    let e = kube.get(&get, &CancellationToken::new()).unwrap_err();
    assert_eq!(
        e.to_string(),
        format!("kubectl get platformstack failed (exit Some(1)): {FORBIDDEN}\n")
    );
    match &e {
        CoreError::Cli(cli_core::CliError::Kubectl { hint, .. }) => assert_eq!(
            Some(hint.as_str()),
            cli_core::diagnose::KubectlFailure::Forbidden.hint()
        ),
        other => panic!("{other:?}"),
    }
    assert_eq!(kube_error_kind(&e), Some(KubeErrorKind::Forbidden));
}

/// B72: a raw read keeps `top`'s words — kubectl's first line whole (no 300-character cut),
/// its words for a silent failure, and the path of an answer that is not JSON.
#[test]
fn a_raw_read_keeps_tops_words() {
    let long = format!("Error from server: {}", "x".repeat(400));
    let kube = FakeKube::new()
        .on_raw(
            "/a",
            FakeReply::Fail {
                exit: 1,
                stderr: format!("\n  {long}  \nusage text\n"),
            },
        )
        .on_raw(
            "/b",
            FakeReply::Fail {
                exit: 1,
                stderr: String::new(),
            },
        )
        .on_raw("/c", FakeReply::Out("not json".into()))
        .on_raw("/d", FakeReply::Out("{\"ok\":true}".into()));
    let cancel = CancellationToken::new();
    assert_eq!(kube.raw("/a", &cancel).unwrap(), Err(long));
    assert_eq!(
        kube.raw("/b", &cancel).unwrap(),
        Err("kubectl failed without a message".to_string())
    );
    let not_json = kube.raw("/c", &cancel).unwrap().unwrap_err();
    assert!(
        not_json.starts_with("/c: response was not JSON: "),
        "{not_json}"
    );
    assert_eq!(kube.raw("/d", &cancel).unwrap(), Ok(json!({"ok": true})));
}

/// spec §3.1: a kubectl gone since the access opened is `tool_not_found` for every read —
/// `raw` included, which errs only for a cancel, our deadline or this.
#[test]
fn a_missing_kubectl_is_tool_not_found_for_every_read() {
    let r = rig(Duration::from_secs(1));
    let path = inert_kubectl(&r.bin);
    let kube = r.kube();
    std::fs::remove_file(path).unwrap();
    let cancel = CancellationToken::new();
    let pods = KubeList {
        resource: "pods",
        selector: "app=web",
        scope: KubeScope::AllNamespaces,
    };
    for e in [
        kube.get(&nodes(), &cancel).unwrap_err(),
        kube.list(&pods, &cancel).unwrap_err(),
        kube.raw("/healthz", &cancel).unwrap_err(),
    ] {
        match e {
            CoreError::Cli(cli_core::CliError::ExternalToolNotFound { tool, .. }) => {
                assert_eq!(tool, "kubectl")
            }
            other => panic!("expected tool_not_found, got {other:?}"),
        }
    }
}

/// B72, §3.1 (critic finding 4): a kubectl that is there and does not start — its interpreter
/// is gone, so the spawn says ENOENT though the resolver still finds it — is `top`'s "could not
/// run kubectl: …", never a missing kubectl and never an error of the read.
#[cfg(unix)]
#[test]
fn a_kubectl_that_cannot_start_is_tops_could_not_run() {
    use std::os::unix::fs::PermissionsExt;
    let r = rig(Duration::from_secs(1));
    let path = r.bin.join("kubectl");
    std::fs::write(&path, "#!/nonexistent/interpreter\n").unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    // `fake_kubectl`'s ETXTBSY drain: a sibling thread that forked while the file was open for
    // writing makes `execve` refuse (26) until that child execs; then the spawn says ENOENT.
    for _ in 0..200 {
        match std::process::Command::new(&path).status() {
            Err(e) if e.raw_os_error() == Some(26) => std::thread::sleep(Duration::from_millis(5)),
            _ => break,
        }
    }
    let reason = r
        .kube()
        .raw("/healthz", &CancellationToken::new())
        .unwrap()
        .unwrap_err();
    assert!(reason.starts_with("could not run kubectl: "), "{reason}");
}

/// spec §3.1: our own deadline (the request timeout and the grace) reads `unreachable`, in
/// doctor's words. The fake blocks on a FIFO nobody writes: hung without spinning.
#[cfg(unix)]
#[test]
fn a_kubectl_that_never_answers_is_unreachable_at_our_deadline() {
    let r = rig(Duration::from_secs(1));
    super::tests::fifo(&r.bin);
    super::tests::fake_kubectl(&r.bin, "read line < \"${0%/*}/fifo\"");
    match r.kube().get(&nodes(), &CancellationToken::new()) {
        Err(CoreError::Kube {
            kind: KubeErrorKind::Unreachable,
            detail,
        }) => assert_eq!(detail, "no answer within 3 s"),
        other => panic!("expected our own deadline, got {other:?}"),
    }
}

/// A cancel while kubectl runs is `Cancelled`, not a killed child read as a failure. The
/// request timeout is a minute, so a cancel that did not stop kubectl would read
/// `unreachable`: the outcome is the evidence, never a measured time (GOTCHA-332).
#[cfg(unix)]
#[test]
fn a_cancel_while_kubectl_runs_is_cancelled_not_unreachable() {
    let r = rig(Duration::from_secs(60));
    super::tests::fifo(&r.bin);
    super::tests::fake_kubectl(
        &r.bin,
        ": > \"${0%/*}/started\"\nread line < \"${0%/*}/fifo\"",
    );
    let kube = r.kube();
    let cancel = CancellationToken::new();
    let trip = cancel.clone();
    let started = r.bin.join("started");
    let waiter = std::thread::spawn(move || {
        super::tests::wait_for(&started);
        trip.cancel();
    });
    let got = kube.get(&nodes(), &cancel);
    waiter.join().unwrap();
    assert!(matches!(got, Err(CoreError::Cancelled)), "{got:?}");
}

/// A tripped token runs nothing: it is checked before kubectl starts (a removed kubectl would
/// otherwise say `tool_not_found`), and the fake records no call.
#[test]
fn a_cancelled_read_runs_nothing() {
    let cancel = CancellationToken::new();
    cancel.cancel();
    let fake = FakeKube::new().otherwise(FakeReply::Out("{}".into()));
    assert!(matches!(
        fake.get(&nodes(), &cancel),
        Err(CoreError::Cancelled)
    ));
    assert!(fake.calls().is_empty(), "{:?}", fake.calls());
    let r = rig(Duration::from_secs(1));
    let path = inert_kubectl(&r.bin);
    let kube = r.kube();
    std::fs::remove_file(path).unwrap();
    let got = kube.get(&nodes(), &cancel);
    assert!(matches!(got, Err(CoreError::Cancelled)), "{got:?}");
}

/// B60: the fake answers from its table — a later answer replacing an earlier — records every
/// call, and records what it could not answer as an `other` error that names the call.
#[test]
fn a_fake_answers_from_its_table_and_records_what_it_could_not() {
    let pods = KubeGet {
        resource: "pods",
        name: None,
        scope: KubeScope::AllNamespaces,
    };
    let kube = FakeKube::new()
        .on_get(&nodes(), FakeReply::Out("{\"items\":[]}".into()))
        .on_get(&nodes(), FakeReply::Silent);
    let cancel = CancellationToken::new();
    match kube.get(&nodes(), &cancel) {
        Err(CoreError::Kube {
            kind: KubeErrorKind::Unreachable,
            detail,
        }) => assert_eq!(detail, "no answer within 12 s"),
        other => panic!("a silent read is our own deadline: {other:?}"),
    }
    match kube.get(&pods, &cancel) {
        Err(CoreError::Kube {
            kind: KubeErrorKind::Other,
            detail,
        }) => assert_eq!(
            detail,
            "FakeKube has no answer for `kubectl get pods -A -o json`"
        ),
        other => panic!("{other:?}"),
    }
    assert_eq!(kube.calls(), [nodes().args(), pods.args()]);
    assert_eq!(kube.unanswered(), [pods.args()]);
}

/// A case whose fake went unanswered fails, naming the call: it would otherwise pass on the
/// fake's own error and pin nothing real.
#[test]
#[should_panic(expected = "FakeKube had no answer for: `kubectl get pods -A -o json`")]
fn a_fake_with_an_unanswered_call_fails_its_case() {
    let pods = KubeGet {
        resource: "pods",
        name: None,
        scope: KubeScope::AllNamespaces,
    };
    let kube = FakeKube::new();
    let _ = kube.get(&pods, &CancellationToken::new());
    kube.assert_all_answered();
}

/// B60: a default answer covers every call no other answer names (a 401 on every read), and
/// `/version` reads as `KubectlKube` reads it.
#[test]
fn a_fakes_default_answers_every_other_call_and_its_version() {
    let kube = FakeKube::new()
        .on_raw(
            "/version",
            FakeReply::Out("{\"gitVersion\":\"v1.31.0+k3s1\"}".into()),
        )
        .otherwise(FakeReply::Fail {
            exit: 1,
            stderr: format!("{UNAUTHORIZED}\n"),
        });
    let cancel = CancellationToken::new();
    assert_eq!(
        kube.server_version(&cancel).unwrap(),
        KubeVersion {
            git_version: "v1.31.0+k3s1".into(),
            elapsed_ms: 0
        }
    );
    let plans = KubeList {
        resource: "migrationplans.apprafter.io",
        selector: "",
        scope: KubeScope::AllNamespaces,
    };
    for e in [
        kube.get(&nodes(), &cancel).unwrap_err(),
        kube.list(&plans, &cancel).unwrap_err(),
    ] {
        assert_eq!(
            kube_error_kind(&e),
            Some(KubeErrorKind::Unauthorized),
            "{e}"
        );
    }
    assert!(kube.unanswered().is_empty());
}

/// B2, B70: both shapes of a failed read carry their kind — our own `Kube` error and kubectl's
/// own, classified from its stderr — with a 401 and a 403 apart.
#[test]
fn both_shapes_of_a_failed_read_carry_their_kind_401_and_403_apart() {
    let kubectl = |stderr: &str| {
        CoreError::from(cli_core::diagnose::kubectl_error(
            "get",
            "platformstack",
            Some(1),
            stderr,
        ))
    };
    assert_eq!(
        kube_error_kind(&kubectl(&format!("{UNAUTHORIZED}\n"))),
        Some(KubeErrorKind::Unauthorized)
    );
    assert_eq!(
        kube_error_kind(&kubectl(&format!("{FORBIDDEN}\n"))),
        Some(KubeErrorKind::Forbidden)
    );
    assert_eq!(
        kube_error_kind(&kubectl(
            "The connection to the server 127.0.0.1:6443 was refused - did you specify the \
             right host or port?\n"
        )),
        Some(KubeErrorKind::Unreachable)
    );
    assert_eq!(
        kube_error_kind(&CoreError::Kube {
            kind: KubeErrorKind::Unreachable,
            detail: "no answer within 12 s".into()
        }),
        Some(KubeErrorKind::Unreachable)
    );
    assert_eq!(kube_error_kind(&CoreError::Cancelled), None);
}

/// B71: kubectl's detail is its first non-empty line, cut to 300 characters, or how it ended.
#[test]
fn kubectls_detail_is_its_first_line_cut_to_300_or_how_it_ended() {
    let long = "y".repeat(400);
    assert_eq!(
        kubectl_detail(&format!("\n {long}\nmore"), Some(1)),
        "y".repeat(DETAIL_MAX_CHARS)
    );
    assert_eq!(
        kubectl_detail("", Some(1)),
        "kubectl exited 1 without a message"
    );
    assert_eq!(
        kubectl_detail("  \n", None),
        "kubectl was stopped by a signal"
    );
}

// ==== WI-846: the kubectl CHILD creates its cache owner-private, whatever the umask the
// ==== surrounding process carries (the desktop restart finding: a cache tree made under a
// ==== permissive umask fails the strict cache-ownership guard on the next start).

/// Unix: the actual `KubectlKube` command path is driven in a child of this test binary
/// whose umask is the controlled permissive 002 (a shared-group scenario), and the fake
/// kubectl creates kubectl's own cache shape — a nested discovery directory with a regular
/// file — in the scratch it is handed. The kubectl CHILD (and every descendant it spawns,
/// the fake's `mkdir` helper included) must run with umask 077, so what it creates is
/// owner-private: file 0600, directory 0700 — and THIS test process's own umask must stay
/// the controlled 002, asserted inside the child after the real command path has run.
/// The outer ordinary test is only the seam's invoker: it holds no umask assertion of its
/// own (an unsafe raw peek here would momentarily set 077 under sibling test threads).
/// RED before the production `pre_exec`, GREEN after.
#[cfg(unix)]
#[test]
fn the_kubectl_child_creates_owner_private_cache_under_a_permissive_parent_umask() {
    let scratch = tempfile::tempdir().unwrap();
    cli_core::owner_only::under_umask::run(
        "kube::reads_tests::the_kubectl_child_under_its_own_077_umask",
        0o002,
        scratch.path(),
    );
}

/// The child half of the producer regression above: permissive 002 confirmed, the real
/// command path driven against the shell fake, the created cache tree owner-private, and
/// this process's own umask still 002 after the run — the correction lives in the kubectl
/// child's `pre_exec`, never here.
#[cfg(unix)]
#[test]
#[ignore = "runs only inside the_kubectl_child_creates_owner_private_cache_under_a_permissive_parent_umask"]
fn the_kubectl_child_under_its_own_077_umask() {
    use cli_core::owner_only::under_umask;
    use std::os::unix::fs::PermissionsExt;
    assert_eq!(
        under_umask::mask(),
        0o002,
        "the controlled permissive umask"
    );
    let scratch = under_umask::scratch();
    let cache = scratch.join("kube-cache");
    let r = rig(Duration::from_secs(2));
    // The fake kubectl's nested-directory creation goes through a `mkdir` helper in `bin`
    // (the child's whole PATH): a `/bin/sh` script exec'ing an absolute `mkdir` resolved
    // from the TEST process's own PATH, so it is a DESCENDANT of the kubectl child and
    // inherits its `pre_exec` umask — the same inheritance the real kubectl uses when it
    // builds its cache tree itself. The helper is probe-executed (its own exec must have
    // succeeded) exactly like `fake_kubectl`'s ETXTBSY drain.
    let mkdir_bin = std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
        .map(|dir| dir.join("mkdir"))
        .find(|p| p.is_file())
        .expect("a `mkdir` on the test process's own PATH");
    let mkdir = r.bin.join("mkdir");
    std::fs::write(
        &mkdir,
        format!(
            "#!/bin/sh\nexec '{}' \"$@\"\n",
            mkdir_bin.display().to_string().replace('\'', "'\\''")
        ),
    )
    .unwrap();
    std::fs::set_permissions(&mkdir, std::fs::Permissions::from_mode(0o755)).unwrap();
    for _ in 0..200 {
        match std::process::Command::new(&mkdir).status() {
            Err(e) if e.raw_os_error() == Some(26) => std::thread::sleep(Duration::from_millis(5)),
            _ => break,
        }
    }
    let discovery = cache.join("discovery").join("127.0.0.1_45949");
    super::tests::fake_kubectl(
        &r.bin,
        &format!(
            "mkdir -p '{d}'\nprintf '{{}}' > '{d}/servergroups.json'\nprintf '%s' '{{\"major\":\"1\",\"minor\":\"31\",\"gitVersion\":\"v1.31.0+k3s1\"}}'\n",
            d = discovery.display()
        ),
    );
    // ADR 0072 retired the client-chosen cache dir: the real command path now stamps the
    // context's shared no-cache marker, and the fake's tree below is created at its own
    // scripted scratch path — what this producer regression pins is the kubectl CHILD's
    // umask, which is independent of where that tree is named.
    let version = KubectlKube::new(&r.ctx, &r.file)
        .unwrap()
        .server_version(&CancellationToken::new())
        .unwrap();
    assert_eq!(version.git_version, "v1.31.0+k3s1");
    // The `pre_exec` belongs to the kubectl child alone: THIS process's own umask is still
    // the controlled 002 after the real command path has run (re-read via the seam, which
    // sets and restores around its check).
    assert_eq!(
        under_umask::mask(),
        0o002,
        "this child's own umask must be unchanged after the kubectl run"
    );
    let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o7777;
    assert_eq!(
        mode(&discovery),
        0o700,
        "the kubectl child's created directory must be 0700: {discovery:?}"
    );
    let created = discovery.join("servergroups.json");
    assert_eq!(
        mode(&created),
        0o600,
        "the kubectl child's created file must be 0600: {created:?}"
    );
}

// -------------------------------------------------------------------------------------------
// The create-only write (WI-1078): the pinned child gets the client's flags, `create
// --save-config -f <owner-only tempfile>` and the marker pair LAST; the manifest
// travels by owner-only tempfile and is gone after the run; ONLY the apiserver's own
// verdict (exit 0, a 409, a 401, a 403) is a definitive answer — every other end
// (empty/unrecognised stderr, a 5xx, the deadline, the cancel) is Unknown, and no raw
// server text ever rides on an answer. Shell fake, Unix; no test measures time
// (GOTCHA-332): waits are for the fake's own markers, bounds only turn a hang into a
// failure.
// -------------------------------------------------------------------------------------------

/// The WI-1078 argv/body/privacy pin: the full configured argv with the marker pair
/// LAST, `KUBECONFIG` naming only the materialised copy, the manifest handed by
/// tempfile in the exact bytes the caller rendered (pretty JSON — the CLI's own
/// tempfile shape), and the tempfile removed when the call returns. The create exits 0,
/// so the answer is `Created`.
#[cfg(unix)]
#[test]
fn a_create_sends_the_manifest_by_owner_only_tempfile_through_the_pinned_argv() {
    let r = rig(Duration::from_secs(1));
    super::tests::fake_kubectl(
        &r.bin,
        concat!(
            "for a in \"$@\"; do printf '%s\\n' \"$a\"; done > \"${0%/*}/argv\"\n",
            "printf '%s' \"$KUBECONFIG\" > \"${0%/*}/kubeconfig-env\"\n",
            "printf '<%s>' \"$7\" > \"${0%/*}/dbg\"\n",
            ": > \"${0%/*}/body\"\n",
            "while IFS= read -r line || [ -n \"$line\" ]; do printf '%s\\n' \"$line\" >> \"${0%/*}/body\"; done < \"$7\"\n",
            "printf 'application.argoproj.io/web-prod created'\n",
        ),
    );
    let manifest = json!({
        "apiVersion": "argoproj.io/v1alpha1",
        "kind": "Application",
        "metadata": { "name": "web-prod", "namespace": "argocd" },
    });
    let answer = r
        .kube()
        .create(&manifest, &CancellationToken::new())
        .unwrap();
    assert_eq!(answer, KubeCreated::Created);
    // The argv: client flags, then the create-only argv, then the marker pair LAST.
    let argv = std::fs::read_to_string(r.bin.join("argv")).unwrap();
    let lines: Vec<&str> = argv.lines().collect();
    let path = r.file.path().display().to_string();
    let marker = r
        .ctx
        .marker_location()
        .unwrap()
        .path()
        .display()
        .to_string();
    assert_eq!(lines[0], "--kubeconfig");
    assert_eq!(lines[1], path);
    assert_eq!(lines[2], "--request-timeout=1s");
    assert_eq!(lines[3..6], ["create", "--save-config", "-f"]);
    let handed = lines[6];
    assert_eq!(lines[7..], ["--cache-dir", marker.as_str()]);
    // The child saw the manifest's exact bytes, by tempfile, never on the argv.
    // The builtin-only fake copies line by line, so the copy carries one trailing
    // newline the original lacks — the bytes in between must be exact.
    let body = std::fs::read(r.bin.join("body")).unwrap();
    let mut want = serde_json::to_vec_pretty(&manifest).unwrap();
    want.push(b'\n');
    assert_eq!(
        body,
        want,
        "dbg={:?}",
        std::fs::read_to_string(r.bin.join("dbg"))
    );
    assert!(
        !handed.contains("web-prod"),
        "the manifest reached the argv: {lines:?}"
    );
    // Never the ambient kubeconfig.
    assert_eq!(
        std::fs::read_to_string(r.bin.join("kubeconfig-env")).unwrap(),
        path
    );
    // The tempfile was removed with the run.
    assert!(!Path::new(handed).exists(), "{handed} outlived the create");
}

/// The apiserver's definitive 409 — the `(AlreadyExists)` stderr `kubectl create`
/// prints — is the typed `AlreadyExists`, never a generic error and never a retry.
#[cfg(unix)]
#[test]
fn a_create_the_apiserver_answers_already_exists_is_that_answer() {
    let r = rig(Duration::from_secs(1));
    super::tests::fake_kubectl(
        &r.bin,
        concat!(
            "printf '%s\\n' 'Error from server (AlreadyExists): error when creating",
            " \"STDIN\": applications.argoproj.io \\\"web-prod\\\" already exists' >&2\n",
            "exit 1\n",
        ),
    );
    let manifest = json!({ "metadata": { "name": "web-prod", "namespace": "argocd" } });
    let answer = r
        .kube()
        .create(&manifest, &CancellationToken::new())
        .unwrap();
    assert_eq!(answer, KubeCreated::AlreadyExists);
}

/// Any other definitive PRE-COMMIT refusal — a 403 among them — is the classified kind
/// ALONE: no server sentence, and the synthetic secret-looking token in this fixture's
/// stderr must never appear in the answer or its Debug.
#[cfg(unix)]
#[test]
fn a_definitively_refused_create_is_classified() {
    let r = rig(Duration::from_secs(1));
    let stderr = "Error from server (Forbidden): applications.argoproj.io is forbidden: \
                  User \"operator\" cannot create resource \"applications\" \
                  (audit ref hush-hush-token-9f3a)";
    super::tests::fake_kubectl(&r.bin, &format!("printf '%s\\n' '{stderr}' >&2\nexit 1\n"));
    let manifest = json!({ "metadata": { "name": "web-prod", "namespace": "argocd" } });
    let answer = r
        .kube()
        .create(&manifest, &CancellationToken::new())
        .unwrap();
    assert_eq!(
        answer,
        KubeCreated::Refused {
            kind: KubeErrorKind::Forbidden,
        }
    );
    // The verdict is the kind alone: nothing the server said — least of all the
    // synthetic token — rides on the answer.
    let shown = format!("{answer:?}");
    assert!(!shown.contains("hush-hush-token-9f3a"), "{shown}");
    assert!(!shown.contains("forbidden"), "{shown}");
}

/// A 401 is a definitive pre-commit refusal too — the classified kind alone.
#[cfg(unix)]
#[test]
fn an_unauthorized_create_is_a_refused_kind() {
    let r = rig(Duration::from_secs(1));
    super::tests::fake_kubectl(
        &r.bin,
        concat!(
            "printf '%s\\n' 'error: You must be logged in to the server (Unauthorized)' >&2\n",
            "exit 1\n",
        ),
    );
    let manifest = json!({ "metadata": { "name": "web-prod", "namespace": "argocd" } });
    let answer = r
        .kube()
        .create(&manifest, &CancellationToken::new())
        .unwrap();
    assert_eq!(
        answer,
        KubeCreated::Refused {
            kind: KubeErrorKind::Unauthorized,
        }
    );
}

/// A child that exits nonzero with an EMPTY stderr — the shape of an EOF after the
/// request was dispatched — is `Unknown`: a nonzero exit does NOT prove no write, and
/// neither "created" nor "refused" may be claimed from it.
#[cfg(unix)]
#[test]
fn a_nonzero_end_with_no_verdict_is_unknown() {
    let r = rig(Duration::from_secs(1));
    super::tests::fake_kubectl(
        &r.bin,
        concat!(
            "for a in \"$@\"; do printf '%s\\n' \"$a\"; done > \"${0%/*}/argv\"\n",
            "exit 1\n",
        ),
    );
    let manifest = json!({ "metadata": { "name": "web-prod", "namespace": "argocd" } });
    let answer = r
        .kube()
        .create(&manifest, &CancellationToken::new())
        .unwrap();
    assert_eq!(answer, KubeCreated::Unknown);
    // The argv dump proves the child ran — dispatched, then gone without a verdict.
    assert!(r.bin.join("argv").exists());
}

/// A synthetic 5xx-shaped stderr carrying a secret-looking token is NOT a verdict (a
/// 5xx may follow a commit): `Unknown`, and the token never appears in the answer.
#[cfg(unix)]
#[test]
fn a_server_error_shape_after_dispatch_is_unknown_and_leaks_nothing() {
    let r = rig(Duration::from_secs(1));
    let stderr = "Error from server (InternalError): an internal error occurred \
                  (token sk-9f3a-hush-hush)";
    super::tests::fake_kubectl(&r.bin, &format!("printf '%s\\n' '{stderr}' >&2\nexit 1\n"));
    let manifest = json!({ "metadata": { "name": "web-prod", "namespace": "argocd" } });
    let answer = r
        .kube()
        .create(&manifest, &CancellationToken::new())
        .unwrap();
    assert_eq!(answer, KubeCreated::Unknown);
    let shown = format!("{answer:?}");
    assert!(!shown.contains("sk-9f3a-hush-hush"), "{shown}");
    assert!(!shown.contains("InternalError"), "{shown}");
}

/// A child killed at our deadline AFTER it was dispatched is `Unknown`: the request may
/// have been delivered, so neither `Created` nor any plain error may be claimed — the
/// executor must not retry it, and the tempfile is still cleaned up.
#[cfg(unix)]
#[test]
fn a_create_killed_at_the_deadline_is_unknown() {
    let r = rig(Duration::from_secs(1));
    super::tests::fifo(&r.bin);
    super::tests::fake_kubectl(
        &r.bin,
        concat!(
            "for a in \"$@\"; do printf '%s\\n' \"$a\"; done > \"${0%/*}/argv\"\n",
            "read line < \"${0%/*}/fifo\"\n",
        ),
    );
    let manifest = json!({ "metadata": { "name": "web-prod", "namespace": "argocd" } });
    let answer = r
        .kube()
        .create(&manifest, &CancellationToken::new())
        .unwrap();
    assert_eq!(answer, KubeCreated::Unknown);
    // The tempfile was removed even on the ambiguous end.
    let argv = std::fs::read_to_string(r.bin.join("argv")).unwrap();
    let handed = argv.lines().nth(6).unwrap();
    assert!(!Path::new(handed).exists(), "{handed} outlived the create");
}

/// A cancel that lands while the child RUNS is `Unknown`, not `Cancelled`: the request
/// may have been delivered by then, and the packet's rule is that a cancelled write is
/// never silently claimed as unwritten (or as written). The wait is for the fake's own
/// `sent` marker — dispatched, then hung, then stopped.
#[cfg(unix)]
#[test]
fn a_cancel_mid_flight_create_is_unknown() {
    let r = rig(Duration::from_secs(60));
    super::tests::fifo(&r.bin);
    super::tests::fake_kubectl(
        &r.bin,
        concat!(
            "for a in \"$@\"; do printf '%s\\n' \"$a\"; done > \"${0%/*}/argv\"\n",
            ": > \"${0%/*}/sent\"\n",
            "read line < \"${0%/*}/fifo\"\n",
        ),
    );
    let cancel = CancellationToken::new();
    let trip = cancel.clone();
    let sent = r.bin.join("sent");
    let t = std::thread::spawn(move || {
        super::tests::wait_for(&sent);
        trip.cancel();
    });
    let manifest = json!({ "metadata": { "name": "web-prod", "namespace": "argocd" } });
    let answer = r.kube().create(&manifest, &cancel).unwrap();
    t.join().unwrap();
    assert_eq!(answer, KubeCreated::Unknown);
}

/// A cancel that landed BEFORE the create is the typed error, and nothing was ever
/// dispatched: the fake never even wrote its argv dump.
#[cfg(unix)]
#[test]
fn a_cancel_before_the_create_dispatches_nothing() {
    let r = rig(Duration::from_secs(1));
    super::tests::fake_kubectl(
        &r.bin,
        "for a in \"$@\"; do printf '%s\\n' \"$a\"; done > \"${0%/*}/argv\"\n",
    );
    let cancel = CancellationToken::new();
    cancel.cancel();
    let manifest = json!({ "metadata": { "name": "web-prod", "namespace": "argocd" } });
    let got = r.kube().create(&manifest, &cancel);
    assert!(matches!(got, Err(CoreError::Cancelled)), "{got:?}");
    assert!(
        !r.bin.join("argv").exists(),
        "a cancelled create dispatched a child"
    );
}
