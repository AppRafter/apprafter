// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! D.5-b: `Kube::{get, list, raw}` (overview §3.1; B1, B2, B70–B73). What kubectl is given —
//! the client's flags, then today's argv, the materialised file and nothing ambient — on the
//! shell fake (Unix); the three reading rules, the error shapes, the cancel and our own
//! deadline on `FakeKube` (every OS) and the shell fake. No test measures time (GOTCHA-332): a
//! hung fake blocks on a FIFO nobody writes, and a test waits for the fake's own marker.

use std::path::{Path, PathBuf};
use std::time::Duration;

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

/// B1, B73: every call names the materialised file and the request timeout; `--cache-dir` only
/// when the client chose one — the desktop's runtime dir — so the CLI's kubectl keeps its own
/// cache under HOME, as today.
#[test]
fn the_client_flags_name_the_file_and_the_timeout_and_a_cache_only_when_chosen() {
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
    let cache = r.dir.path().join("kube-cache");
    let ctx = r.ctx.clone().with_kube_cache_dir(cache.clone());
    let desktop = KubectlKube::new(&ctx, &r.file).unwrap();
    let cache = cache.display().to_string();
    assert_eq!(
        flags(desktop),
        [
            "--kubeconfig",
            path.as_str(),
            "--request-timeout=7s",
            "--cache-dir",
            cache.as_str()
        ]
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
            "json"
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
            "  *' get pods -l app=web -n apps -o json') printf '%s' ",
            "'{\"items\":[{\"metadata\":{\"name\":\"a\"}},{\"metadata\":{\"name\":\"b\"}}]}' ;;\n",
            "  *' get --raw /healthz') printf '%s' '{\"ok\":true}' ;;\n",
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
        ["--kubeconfig", path.as_str(), "--request-timeout=2s"]
            .iter()
            .chain(rest)
            .map(|a| a.to_string())
            .collect()
    };
    assert_eq!(
        calls,
        [
            with_flags(&["get", "pods", "-l", "app=web", "-n", "apps", "-o", "json"]),
            with_flags(&["get", "--raw", "/healthz"]),
        ]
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
