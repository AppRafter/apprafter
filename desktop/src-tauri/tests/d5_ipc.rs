// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The D.5 commands as the real webview meets them (WI-813): Tauri's mock runtime
//! with the app's real config and capability — every invoke passes the same ACL,
//! lock gate and argument parsing as the app's — and the shell's ONE registry over
//! its REAL adapter (CoreReads), on owned stores. No cluster, no SSH, no provider:
//! a live read that cannot reach one answers the store's own verdict, whole.

// The rig's other helpers (the lock routes, the session watch) serve the other targets.
#[allow(dead_code)]
mod common;

use apprafter_desktop_ipc::{errors, OpEvent, OpId, Settings};
use common::{
    follow_to_end, invoke, invoke_on, lock_off, rig, rig_live_reads, rig_with_tools_live_reads,
};
use serde_json::{json, Value};
use tauri::{WebviewUrl, WebviewWindowBuilder};

/// A live read through the real ACL on an owned store that holds no target: the
/// real adapter's named-target guard is Core's own `TargetNotFound`, and the
/// command's answer is that verdict as the read's reach — `report` present and
/// null, the receipt instant a number, nothing fabricated.
#[test]
fn a_live_read_through_the_real_acl_answers_the_target_store_s_own_verdict() {
    let rig = rig_live_reads(lock_off());
    let reply = invoke(
        &rig,
        "cluster_status",
        json!({ "target": "ghost", "readId": 7 }),
    );
    let Ok(envelope) = reply else {
        panic!("a failed read is an answer, not an error: {reply:?}");
    };
    assert_eq!(envelope["report"], Value::Null, "{envelope}");
    assert_eq!(envelope["reach"]["status"], json!("failed"), "{envelope}");
    assert_eq!(
        envelope["reach"]["error"]["code"],
        json!("apprafter::target::not_found"),
        "{envelope}"
    );
    assert_eq!(envelope["reach"]["error"]["fields"]["name"], json!("ghost"));
    assert!(envelope["at"].is_u64(), "{envelope}");
    // The duplicate active id is refused at dispatch, without replacing the
    // original: the same id again while the first is (instantly) done is a fresh
    // read — here the store answers the same verdict twice.
    let second = invoke(
        &rig,
        "cluster_status",
        json!({ "target": "ghost", "readId": 7 }),
    );
    assert!(second.is_ok(), "{second:?}");
}

/// The notifier's own state, through the real ACL, before its runtime has
/// answered: the honest fixed refusal — never an invented healthy state and
/// never an empty inbox standing in for one.
#[test]
fn the_notifier_answers_honestly_while_it_has_not_answered() {
    let rig = rig_live_reads(lock_off());
    let reply = invoke(&rig, "notifier_info", json!({}));
    match reply {
        Err(Value::Object(error)) => {
            assert_eq!(error["code"], json!(errors::INTERNAL), "{error:?}");
            assert!(
                error["message"]
                    .as_str()
                    .is_some_and(|m| m.contains("has not answered yet")),
                "{error:?}"
            );
        }
        other => panic!("the notifier invented an answer: {other:?}"),
    }
}

/// A live read on a store the startup fence refused (this test build's own
/// default): the refusal is the WRAPPER's dispatch answer — the exact typed
/// fence, before any command body exists, with nothing reserved and nothing run.
#[test]
fn a_fenced_registry_refuses_the_live_read_at_dispatch() {
    let rig = rig(lock_off());
    let reply = invoke(
        &rig,
        "cluster_status",
        json!({ "target": "prod", "readId": 7 }),
    );
    match reply {
        Err(Value::Object(error)) => {
            assert_eq!(
                error["code"],
                json!("apprafter::desktop::outside_sandbox"),
                "{error:?}"
            );
        }
        other => panic!("the fence did not refuse at dispatch: {other:?}"),
    }
}

/// A ReadId beyond JavaScript's safe integers owns nothing: the reservation is
/// refused at dispatch, and the command answers honestly as unowned — the read
/// never starts (WI-813 correction pass).
#[test]
fn an_unsafe_read_id_owns_nothing_and_the_read_never_starts() {
    let rig = rig_live_reads(lock_off());
    let unsafe_id = (1u64 << 53) + 7;
    let reply = invoke(
        &rig,
        "cluster_status",
        json!({ "target": "prod", "readId": unsafe_id }),
    );
    match reply {
        Err(Value::Object(error)) => {
            assert_eq!(error["code"], json!(errors::INTERNAL), "{error:?}");
            assert!(
                error["message"]
                    .as_str()
                    .is_some_and(|m| m.contains("not an owned read")),
                "{error:?}"
            );
        }
        other => panic!("an unsafe id answered a read: {other:?}"),
    }
}

// The D.6 app list (WI-1053) through the same real path: the registered
// command, the dispatch reservation, the named-target guard — the store's own
// verdicts, never a fabricated list.

/// The app list through the real ACL on an owned store that holds no target:
/// the real adapter's named-target guard is Core's own `TargetNotFound`, and
/// the command's answer is that verdict as the read's reach — `report` present
/// and null (never an empty table standing in for it), the receipt instant a
/// number, nothing fabricated.
#[test]
fn an_app_list_through_the_real_acl_answers_the_target_store_s_own_verdict() {
    let rig = rig_live_reads(lock_off());
    let reply = invoke(&rig, "app_list", json!({ "target": "ghost", "readId": 9 }));
    let Ok(envelope) = reply else {
        panic!("a failed read is an answer, not an error: {reply:?}");
    };
    assert_eq!(envelope["report"], Value::Null, "{envelope}");
    assert_eq!(envelope["reach"]["status"], json!("failed"), "{envelope}");
    assert_eq!(
        envelope["reach"]["error"]["code"],
        json!("apprafter::target::not_found"),
        "{envelope}"
    );
    assert_eq!(envelope["reach"]["error"]["fields"]["name"], json!("ghost"));
    assert!(envelope["at"].is_u64(), "{envelope}");
    // The id ended with the answer: a fresh read may own it again.
    let second = invoke(&rig, "app_list", json!({ "target": "ghost", "readId": 9 }));
    assert!(second.is_ok(), "{second:?}");
}

/// The app list on a store the startup fence refused: the refusal is the
/// WRAPPER's dispatch answer — the exact typed fence, before any command body
/// exists, with nothing reserved and nothing run.
#[test]
fn a_fenced_registry_refuses_the_app_list_at_dispatch() {
    let rig = rig(lock_off());
    let reply = invoke(&rig, "app_list", json!({ "target": "prod", "readId": 9 }));
    match reply {
        Err(Value::Object(error)) => {
            assert_eq!(
                error["code"],
                json!("apprafter::desktop::outside_sandbox"),
                "{error:?}"
            );
        }
        other => panic!("the fence did not refuse at dispatch: {other:?}"),
    }
}

/// A ReadId beyond JavaScript's safe integers owns nothing of the app list:
/// the reservation is refused at dispatch, and the command answers honestly as
/// unowned — the read never starts.
#[test]
fn an_unsafe_read_id_owns_no_app_list_and_the_read_never_starts() {
    let rig = rig_live_reads(lock_off());
    let unsafe_id = (1u64 << 53) + 9;
    let reply = invoke(
        &rig,
        "app_list",
        json!({ "target": "prod", "readId": unsafe_id }),
    );
    match reply {
        Err(Value::Object(error)) => {
            assert_eq!(error["code"], json!(errors::INTERNAL), "{error:?}");
            assert!(
                error["message"]
                    .as_str()
                    .is_some_and(|m| m.contains("not an owned read")),
                "{error:?}"
            );
        }
        other => panic!("an unsafe id answered an app list: {other:?}"),
    }
}

// The D.6 app status (WI-1057) through the same real path: the registered
// command, the dispatch reservation — which demands the registration the
// command will run with — the lock and the startup fence, and the
// named-target guard's store verdict, never a fabricated answer.

/// The app status through the real ACL on an owned store that holds no target:
/// the real adapter's named-target guard is Core's own `TargetNotFound`, and
/// the command's answer is that verdict as the read's reach — `report` present
/// and null (never a fabricated registration answer), the receipt instant a
/// number, nothing invented for the missing workload pick.
#[test]
fn an_app_status_through_the_real_acl_answers_the_target_store_s_own_verdict() {
    let rig = rig_live_reads(lock_off());
    let reply = invoke(
        &rig,
        "app_status",
        json!({
            "target": "ghost",
            "registration": "web-prod",
            "workload": null,
            "readId": 11,
        }),
    );
    let Ok(envelope) = reply else {
        panic!("a failed read is an answer, not an error: {reply:?}");
    };
    assert_eq!(envelope["report"], Value::Null, "{envelope}");
    assert_eq!(envelope["reach"]["status"], json!("failed"), "{envelope}");
    assert_eq!(
        envelope["reach"]["error"]["code"],
        json!("apprafter::target::not_found"),
        "{envelope}"
    );
    assert_eq!(envelope["reach"]["error"]["fields"]["name"], json!("ghost"));
    assert!(envelope["at"].is_u64(), "{envelope}");
    // The id ended with the answer: a fresh read may own it again.
    let second = invoke(
        &rig,
        "app_status",
        json!({
            "target": "ghost",
            "registration": "web-prod",
            "readId": 11,
        }),
    );
    assert!(second.is_ok(), "{second:?}");
}

/// The app status on a store the startup fence refused: the refusal is the
/// WRAPPER's dispatch answer — the exact typed fence, before any command body
/// exists, with nothing reserved and nothing run.
#[test]
fn a_fenced_registry_refuses_the_app_status_at_dispatch() {
    let rig = rig(lock_off());
    let reply = invoke(
        &rig,
        "app_status",
        json!({
            "target": "prod",
            "registration": "web-prod",
            "readId": 11,
        }),
    );
    match reply {
        Err(Value::Object(error)) => {
            assert_eq!(
                error["code"],
                json!("apprafter::desktop::outside_sandbox"),
                "{error:?}"
            );
        }
        other => panic!("the fence did not refuse at dispatch: {other:?}"),
    }
}

/// A ReadId beyond JavaScript's safe integers owns nothing of the app status:
/// the reservation is refused at dispatch, and the command answers honestly as
/// unowned — the read never starts.
#[test]
fn an_unsafe_read_id_owns_no_app_status_and_the_read_never_starts() {
    let rig = rig_live_reads(lock_off());
    let unsafe_id = (1u64 << 53) + 11;
    let reply = invoke(
        &rig,
        "app_status",
        json!({
            "target": "prod",
            "registration": "web-prod",
            "readId": unsafe_id,
        }),
    );
    match reply {
        Err(Value::Object(error)) => {
            assert_eq!(error["code"], json!(errors::INTERNAL), "{error:?}");
            assert!(
                error["message"]
                    .as_str()
                    .is_some_and(|m| m.contains("not an owned read")),
                "{error:?}"
            );
        }
        other => panic!("an unsafe id answered an app status: {other:?}"),
    }
}

/// A locked app refuses the app status before any body runs: the read is not on
/// the locked allowlist, and the gate answers the lock's own refusal — never a
/// read started into a closed world.
#[test]
fn a_locked_app_refuses_the_app_status_before_anything_runs() {
    let rig = rig(Settings::default());
    assert_eq!(
        invoke(&rig, "lock_status", json!({})).unwrap()["locked"],
        true
    );
    let reply = invoke(
        &rig,
        "app_status",
        json!({
            "target": "prod",
            "registration": "web-prod",
            "readId": 11,
        }),
    );
    match reply {
        Err(Value::Object(error)) => {
            assert_eq!(error["code"], json!(errors::LOCKED), "{error:?}");
        }
        other => panic!("a locked app answered an app status: {other:?}"),
    }
}

/// A shape the command will never run reserves nothing: a missing registration,
/// a registration typed as a number, a workload typed as a number, a missing
/// read id — each is refused by the command's own argument parser (the
/// reservation demands the whole app-status shape), and the SAME read id is
/// still free for a valid request afterwards. One id throughout: had any
/// malformed shape reserved it, the final valid request would answer the
/// dispatch's duplicate refusal instead of a read.
#[test]
fn a_malformed_app_status_reserves_nothing_and_its_id_stays_free() {
    let rig = rig_live_reads(lock_off());
    let id = 12;
    let malformed = [
        // The registration is the read's identity: without it nothing runs.
        json!({ "target": "prod", "readId": id }),
        // A registration that is not a name is not a shape the command runs.
        json!({ "target": "prod", "registration": 7, "readId": id }),
        // The optional pick, when present, is a workload's name or nothing.
        json!({ "target": "prod", "registration": "web-prod", "workload": 7, "readId": id }),
        // No id, no ownership.
        json!({ "target": "prod", "registration": "web-prod" }),
    ];
    for args in malformed {
        match invoke(&rig, "app_status", args.clone()) {
            Err(Value::String(error)) => {
                assert!(
                    error.contains("invalid args") && error.contains("command `app_status`"),
                    "{args}: the command's own parser refuses: {error}"
                );
            }
            other => panic!("{args}: a malformed app status reached a read: {other:?}"),
        }
    }
    // The whole time, the id was never owned: a valid request takes it and the
    // store answers its own verdict (the ghost target here, as everywhere).
    let valid = invoke(
        &rig,
        "app_status",
        json!({
            "target": "ghost",
            "registration": "web-prod",
            "readId": id,
        }),
    );
    let Ok(envelope) = valid else {
        panic!("the id stayed free for a valid request: {valid:?}");
    };
    assert_eq!(envelope["reach"]["error"]["code"], json!("apprafter::target::not_found"));
}

// The D.6 Add-source inspection (WI-1081) through the same real path: the
// registered command and the real ACL (the capability authorizes exactly the
// MAIN window), the lock gate, the startup fence and the dispatch reservation
// of the chosen folder's own shape — and the one real native+Git+CUE read from
// a disposable scratch project, Git beside manifest, an unrunnable half beside
// a run one, no cluster anywhere on the wire.

/// The full argument shape the inspection runs with.
fn inspect_args(path: &str, remote: serde_json::Value, id: i64) -> Value {
    json!({ "path": path, "remote": remote, "readId": id })
}

/// A disposable scratch checkout the real read answers about: a git repository
/// with an `origin` remote on a `main` HEAD, holding the two-file unvendored
/// AppRafter bundle (post-2.12 shape: no `cue.mod`; the schema arrives by
/// injection) whose facts the CLI wizard would read the same way.
#[cfg(unix)]
fn scratch_checkout(root: &std::path::Path) -> std::path::PathBuf {
    use std::fs;
    use std::process::Command;

    let checkout = root.join("landing");
    fs::create_dir_all(checkout.join("apprafter")).unwrap();
    let git = |args: &[&str]| {
        let out = Command::new("git")
            .args(args)
            .current_dir(&checkout)
            .output()
            .expect("git ran");
        assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    };
    git(&["init", "--quiet", "-b", "main"]);
    git(&["remote", "add", "origin", "https://host.example/acme/landing.git"]);
    fs::write(
        checkout.join("apprafter/Application.cue"),
        r#"package apprafter

import v1alpha1 "apprafter.io/schemas/v1alpha1"

landing: v1alpha1.#Application & {
	metadata: {
		name:      "landing"
		namespace: "shop"
	}
	spec: base: {
		image: "ghcr.io/shop/landing:latest"
		needs: {
			pg: {}
		}
		env: {
			DATABASE_URL: claim.pg.url
		}
	}
}
"#,
    )
    .unwrap();
    fs::write(
        checkout.join("apprafter/environments.cue"),
        r#"package apprafter

landing: spec: environments: {
	dev:  replicas: 1
	prod: replicas: 3
}
"#,
    )
    .unwrap();
    checkout
}

/// An owned bin dir linking exactly the tools the test asks for: `git` from the
/// test's own PATH, `cue` from `CUE_BIN` or PATH (the pinned v0.17.1 the repo
/// builds with). A missing tool fails loudly — the injected evaluation is
/// load-bearing, and a green run that never ran it would hide exactly the
/// regression this read exists to prevent.
#[cfg(unix)]
fn tools_dir(root: &std::path::Path, with_git: bool, with_cue: bool) -> std::path::PathBuf {
    use std::fs;
    use std::os::unix::fs::symlink;
    use std::path::PathBuf;

    let dir = root.join("bin");
    fs::create_dir_all(&dir).unwrap();
    let on_path = |env_var: &str, bin: &str| -> PathBuf {
        if let Some(explicit) = std::env::var_os(env_var).filter(|v| !v.is_empty()) {
            return PathBuf::from(explicit);
        }
        let Some(paths) = std::env::var_os("PATH") else {
            panic!("`{bin}` not runnable — point {env_var} at the pinned binary; refusing to silently pass");
        };
        for dir in std::env::split_paths(&paths) {
            let candidate = dir.join(bin);
            if candidate.is_file() {
                return candidate;
            }
        }
        panic!("`{bin}` not runnable — point {env_var} at the pinned binary; refusing to silently pass");
    };
    if with_git {
        symlink(on_path("GIT", "git"), dir.join("git")).unwrap();
    }
    if with_cue {
        symlink(on_path("CUE_BIN", "cue"), dir.join("cue")).unwrap();
    }
    dir
}

/// The caller's own tools as the shell learns them (as the app on macOS learns
/// its login shell's PATH): an explicit search path of exactly the linked dir.
#[cfg(unix)]
fn tools_of(bin: &std::path::Path) -> apprafter_desktop::env::ToolSearchPath {
    apprafter_desktop::env::ToolSearchPath::known(bin.as_os_str().to_os_string(), apprafter_core::PathSource::Explicit)
}

/// A store the startup fence refused: the refusal is the WRAPPER's dispatch
/// answer — the exact typed fence, before any command body exists, with nothing
/// reserved and no git or cue child started.
#[test]
fn a_fenced_registry_refuses_the_add_source_at_dispatch() {
    let rig = rig(lock_off());
    let reply = invoke(&rig, "add_source_inspect", inspect_args("/nowhere/real", json!("origin"), 21));
    match reply {
        Err(Value::Object(error)) => {
            assert_eq!(
                error["code"],
                json!("apprafter::desktop::outside_sandbox"),
                "{error:?}"
            );
        }
        other => panic!("the fence did not refuse at dispatch: {other:?}"),
    }
}

/// A locked app refuses the inspection before any body runs: the read is not
/// on the locked allowlist, and the gate answers the lock's own refusal — never
/// a read of the chosen folder into a closed world.
#[test]
fn a_locked_app_refuses_the_add_source_before_anything_runs() {
    let rig = rig(Settings::default());
    assert_eq!(
        invoke(&rig, "lock_status", json!({})).unwrap()["locked"],
        true
    );
    let reply = invoke(&rig, "add_source_inspect", inspect_args("/nowhere/real", json!("origin"), 22));
    match reply {
        Err(Value::Object(error)) => {
            assert_eq!(error["code"], json!(errors::LOCKED), "{error:?}");
        }
        other => panic!("a locked app answered an inspection: {other:?}"),
    }
}

/// A ReadId beyond JavaScript's safe integers owns nothing of the inspection:
/// the reservation is refused at dispatch, and the command answers honestly as
/// unowned — the read never starts.
#[test]
fn an_unsafe_read_id_owns_no_add_source_and_the_read_never_starts() {
    let rig = rig_live_reads(lock_off());
    let unsafe_id = (1u64 << 53) + 21;
    let reply = invoke(
        &rig,
        "add_source_inspect",
        json!({ "path": "/nowhere/real", "remote": "origin", "readId": unsafe_id }),
    );
    match reply {
        Err(Value::Object(error)) => {
            assert_eq!(error["code"], json!(errors::INTERNAL), "{error:?}");
            assert!(
                error["message"]
                    .as_str()
                    .is_some_and(|m| m.contains("not an owned read")),
                "{error:?}"
            );
        }
        other => panic!("an unsafe id answered an inspection: {other:?}"),
    }
}

/// A shape the command will never run reserves nothing: a missing path, a path
/// typed as a number, a remote typed as a number, a missing read id — each is
/// refused by the command's own argument parser (the reservation demands the
/// whole shape), and the SAME read id is still free for a valid request after.
#[test]
fn a_malformed_add_source_reserves_nothing_and_its_id_stays_free() {
    let rig = rig_live_reads(lock_off());
    let id = 23;
    let malformed = [
        json!({ "readId": id }),
        json!({ "path": 7, "readId": id }),
        json!({ "path": "/tmp", "remote": 7, "readId": id }),
        json!({ "path": "/tmp" }),
    ];
    for args in malformed {
        match invoke(&rig, "add_source_inspect", args.clone()) {
            Err(Value::String(error)) => {
                assert!(
                    error.contains("invalid args") && error.contains("command `add_source_inspect`"),
                    "{args}: the command's own parser refuses: {error}"
                );
            }
            other => panic!("{args}: a malformed inspection reached a read: {other:?}"),
        }
    }
    // The whole time, the id was never owned: a valid request takes it and the
    // honest empty-folder answer comes back (no git on the tool path, no
    // manifest in the folder — both halves truthful, nothing invented).
    let dir = tempfile::tempdir().unwrap();
    let valid = invoke(
        &rig,
        "add_source_inspect",
        inspect_args(dir.path().to_str().unwrap(), json!("origin"), id),
    );
    let Ok(read) = valid else {
        panic!("the id stayed free for a valid request: {valid:?}");
    };
    assert_eq!(
        read["git"],
        json!({ "unavailable": { "kind": "no_git" } }),
        "{read}"
    );
    assert_eq!(read["manifest"], json!({ "read": { "kind": "missing" } }), "{read}");
}

/// THE real read (WI-1081): one end-to-end inspection of a disposable scratch
/// project — the real ACL, the real registry interest, real `git` children in
/// the chosen folder, and the real injected CUE evaluation of its bundle. Git
/// and manifest answer side by side on the wire, and nothing cluster-shaped
/// rides with them: no reach, no receipt, no contact.
#[test]
#[cfg(unix)]
fn an_add_source_inspection_reads_the_real_git_and_cue_of_a_scratch_project() {
    let root = cli_core::owner_only::temp_dir("d5-add-source-").unwrap();
    let bin = tools_dir(root.path(), true, true);
    let checkout = scratch_checkout(root.path());
    let rig = rig_with_tools_live_reads(lock_off(), tools_of(&bin));
    let reply = invoke(
        &rig,
        "add_source_inspect",
        inspect_args(checkout.to_str().unwrap(), json!("origin"), 24),
    );
    let Ok(read) = reply else {
        panic!("the real inspection refused: {reply:?}");
    };
    // Git's half: the normalised, credential-cut origin, the derived name, the
    // branch as the revision, the folder's path from the work-tree root.
    assert_eq!(
        read["git"]["suggestion"]["repoUrl"],
        json!("https://host.example/acme/landing"),
        "{read}"
    );
    assert_eq!(read["git"]["suggestion"]["name"], json!("landing"), "{read}");
    assert_eq!(read["git"]["suggestion"]["revision"], json!("main"), "{read}");
    assert_eq!(read["git"]["suggestion"]["detachedHead"], json!(false), "{read}");
    assert_eq!(read["git"]["suggestion"]["relativePath"], json!("/"), "{read}");
    // The manifest's half: the injected CUE evaluation answered — the
    // namespace preselect and the sorted environment options, exactly the
    // CLI wizard's own read of the same folder.
    assert_eq!(read["manifest"]["read"]["kind"], json!("facts"), "{read}");
    assert_eq!(read["manifest"]["read"]["namespace"], json!("shop"), "{read}");
    assert_eq!(
        read["manifest"]["read"]["environments"],
        json!(["dev", "prod"]),
        "{read}"
    );
    // The read answered about a folder, not a cluster: no reach, no receipt.
    assert!(read.get("reach").is_none(), "{read}");
    assert!(read.get("at").is_none(), "{read}");
}

/// A missing CUE tool cannot erase the observed Git facts (WI-1081): with only
/// git linked, the suggestion stands whole and the manifest half says its own
/// typed `no_cue` — never a verdict about the manifest.
#[test]
#[cfg(unix)]
fn a_missing_cue_cannot_erase_the_observed_git_facts() {
    let root = cli_core::owner_only::temp_dir("d5-add-source-nocue-").unwrap();
    let bin = tools_dir(root.path(), true, false);
    let checkout = scratch_checkout(root.path());
    let rig = rig_with_tools_live_reads(lock_off(), tools_of(&bin));
    let reply = invoke(
        &rig,
        "add_source_inspect",
        inspect_args(checkout.to_str().unwrap(), json!("origin"), 25),
    );
    let Ok(read) = reply else {
        panic!("the partial inspection refused: {reply:?}");
    };
    assert_eq!(
        read["git"]["suggestion"]["repoUrl"],
        json!("https://host.example/acme/landing"),
        "{read}"
    );
    assert_eq!(
        read["manifest"],
        json!({ "unavailable": { "kind": "no_cue" } }),
        "{read}"
    );
}

/// A missing git leaves the manifest verdict whole (WI-1081): with only cue
/// linked, an empty folder answers the typed `no_git` beside the manifest's
/// own `missing` — the one verdict a client may offer a scaffold on.
#[test]
#[cfg(unix)]
fn a_missing_git_leaves_the_manifest_verdict_whole() {
    let root = cli_core::owner_only::temp_dir("d5-add-source-nogit-").unwrap();
    let bin = tools_dir(root.path(), false, true);
    let folder = root.path().join("empty");
    std::fs::create_dir_all(&folder).unwrap();
    let rig = rig_with_tools_live_reads(lock_off(), tools_of(&bin));
    let reply = invoke(
        &rig,
        "add_source_inspect",
        inspect_args(folder.to_str().unwrap(), json!("origin"), 26),
    );
    let Ok(read) = reply else {
        panic!("the partial inspection refused: {reply:?}");
    };
    assert_eq!(read["git"], json!({ "unavailable": { "kind": "no_git" } }), "{read}");
    assert_eq!(read["manifest"], json!({ "read": { "kind": "missing" } }), "{read}");
}

// The D.6 application-logs operation (WI-1065) through the same real path: the
// registered command and the real ACL (the capability authorizes exactly the MAIN
// window), the lock gate, the startup fence at the synchronous ticket capture, the
// named-target guard's store verdict as the operation's terminal error — the
// existing operation lifecycle (op_subscribe / op_cancel on the answer's OpId),
// never a second registry and never a fabricated answer.

/// The full argument shape the command runs with.
fn logs_args(target: &str, registration: &str) -> Value {
    json!({
        "target": target,
        "registration": registration,
        "workload": null,
        "pod": null,
        "follow": false,
        "tail": 100,
        "container": null,
    })
}

/// A main-window invocation through the real ACL starts the operation the page
/// follows: the answer is the OpId, the subscription hears the operation's own
/// terminal error — the named-target guard's store verdict (`ghost` holds no
/// target), whole — and nothing is fabricated into a read or a report.
#[test]
fn the_app_logs_operation_starts_on_the_main_window_and_answers_the_store_s_verdict() {
    let rig = rig_live_reads(lock_off());
    let reply = invoke(&rig, "op_start_app_logs", logs_args("ghost", "web-prod"));
    let Ok(op_id) = reply else {
        panic!("the command refused a well-formed start: {reply:?}");
    };
    let id = op_id.as_u64().expect("the OpId is a bare number");
    let events = follow_to_end(&rig, OpId(id));
    assert!(
        events.len() == 1,
        "the operation said one thing, its error: {events:?}"
    );
    match events.first() {
        Some(OpEvent::Failed { error }) => {
            assert_eq!(
                error.code.as_deref(),
                Some("apprafter::target::not_found"),
                "{error:?}"
            );
            assert_eq!(error.fields["name"], json!("ghost"), "{error:?}");
        }
        other => panic!("the operation ended otherwise than its own error: {other:?}"),
    }
    // The page may cancel the same opId; an ended one is no error — the
    // operation's ownership was the answer's id, and it is spent.
    assert_eq!(
        invoke(&rig, "op_cancel", json!({ "opId": id })),
        Ok(Value::Null)
    );
}

/// A locked app refuses the application-logs operation before any body runs: the
/// start is not on the locked allowlist, the gate answers the lock's own refusal,
/// and no operation is registered into a closed world.
#[test]
fn a_locked_app_refuses_the_app_logs_operation_before_anything_runs() {
    let rig = rig(Settings::default());
    assert_eq!(
        invoke(&rig, "lock_status", json!({})).unwrap()["locked"],
        true
    );
    let reply = invoke(&rig, "op_start_app_logs", logs_args("prod", "web-prod"));
    match reply {
        Err(Value::Object(error)) => {
            assert_eq!(error["code"], json!(errors::LOCKED), "{error:?}");
        }
        other => panic!("a locked app started a log stream: {other:?}"),
    }
    // The gate refused before the body: the same refusal every locked command
    // answers (op_list among them — the ipc_mock enumeration pins the list).
}

/// A foreign webview's invoke is refused by the ACL itself — the capability
/// authorizes exactly the MAIN window — before the gate, before the body, with
/// no operation and nothing started.
#[test]
fn the_app_logs_operation_is_refused_from_a_foreign_webview_before_the_gate() {
    let rig = rig(lock_off());
    let foreign = WebviewWindowBuilder::new(&rig._app, "other", WebviewUrl::default())
        .build()
        .unwrap();
    match invoke_on(&foreign, "op_start_app_logs", logs_args("prod", "web-prod")) {
        Err(Value::String(error)) => {
            assert!(
                error.contains("not allowed on window") && error.contains("\"other\""),
                "{error}"
            );
            assert!(
                error.contains("allow-op-start-app-logs"),
                "the refusal is the operation's own capability: {error}"
            );
        }
        other => panic!("the operation answered a foreign webview: {other:?}"),
    }
    assert_eq!(
        invoke(&rig, "op_list", json!({})).unwrap(),
        json!([]),
        "the foreign window started nothing"
    );
}

/// A store the startup fence refused answers the fence's exact typed refusal at
/// the synchronous ticket capture — before any operation exists, before the
/// executor, nothing registered.
#[test]
fn a_fenced_registry_refuses_the_app_logs_operation_at_the_ticket_capture() {
    let rig = rig(lock_off());
    let reply = invoke(&rig, "op_start_app_logs", logs_args("prod", "web-prod"));
    match reply {
        Err(Value::Object(error)) => {
            assert_eq!(
                error["code"],
                json!("apprafter::desktop::outside_sandbox"),
                "{error:?}"
            );
        }
        other => panic!("the fence did not refuse at dispatch: {other:?}"),
    }
    assert_eq!(
        invoke(&rig, "op_list", json!({})).unwrap(),
        json!([]),
        "no operation exists behind a refused ticket"
    );
}

/// A shape the command will never run is the command's own parser refusal —
/// the typed arguments are the validation boundary — and it registers no
/// operation: the same invocation, whole, still starts one afterwards.
#[test]
fn a_malformed_app_logs_invocation_starts_nothing_and_the_parser_refuses_it() {
    let rig = rig_live_reads(lock_off());
    let malformed = [
        // The tail is a number or the shape is not the command's.
        json!({
            "target": "prod", "registration": "web-prod",
            "follow": false, "tail": "100",
        }),
        // Follow is a boolean or the shape is not the command's.
        json!({
            "target": "prod", "registration": "web-prod",
            "follow": "yes", "tail": 100,
        }),
        // No target, no read.
        json!({ "registration": "web-prod", "follow": false, "tail": 100 }),
    ];
    for args in malformed {
        match invoke(&rig, "op_start_app_logs", args.clone()) {
            Err(Value::String(error)) => {
                assert!(
                    error.contains("invalid args")
                        && error.contains("command `op_start_app_logs`"),
                    "{args}: the command's own parser refuses: {error}"
                );
            }
            other => panic!("{args}: a malformed shape started an operation: {other:?}"),
        }
    }
    assert_eq!(
        invoke(&rig, "op_list", json!({})).unwrap(),
        json!([]),
        "no malformed shape registered anything"
    );
    // The whole time, nothing was spent: a well-formed invocation starts its
    // operation (the ghost target's own verdict, as everywhere).
    let reply = invoke(&rig, "op_start_app_logs", logs_args("ghost", "web-prod"));
    assert!(reply.is_ok(), "{reply:?}");
}

// The D.6 application-open operation (WI-1070) through the same real path:
// the registered command and the real ACL (the capability authorizes exactly
// the MAIN window), the lock gate, the startup fence at the synchronous
// ticket capture, the named-target guard's store verdict as the operation's
// terminal error — the existing operation lifecycle (op_subscribe /
// op_cancel on the answer's OpId), never a second registry, never a URL in
// any argument, and never a fabricated answer.

/// The full argument shape the open command runs with.
fn open_args(target: &str, registration: &str) -> Value {
    json!({
        "target": target,
        "registration": registration,
        "workload": null,
        "containerPort": null,
        "localPort": null,
        "ack": null,
    })
}

/// A main-window invocation through the real ACL starts the operation the
/// page follows: the answer is the OpId, the subscription hears the
/// operation's own terminal error — the named-target guard's store verdict
/// (`ghost` holds no target), whole — and nothing is fabricated into a
/// forward or a ready fact.
#[test]
fn the_app_open_operation_starts_on_the_main_window_and_answers_the_store_s_verdict() {
    let rig = rig_live_reads(lock_off());
    let reply = invoke(&rig, "op_start_app_open", open_args("ghost", "web-prod"));
    let Ok(op_id) = reply else {
        panic!("the command refused a well-formed start: {reply:?}");
    };
    let id = op_id.as_u64().expect("the OpId is a bare number");
    let events = follow_to_end(&rig, OpId(id));
    assert!(
        events.len() == 1,
        "the operation said one thing, its error: {events:?}"
    );
    match events.first() {
        Some(OpEvent::Failed { error }) => {
            assert_eq!(
                error.code.as_deref(),
                Some("apprafter::target::not_found"),
                "{error:?}"
            );
            assert_eq!(error.fields["name"], json!("ghost"), "{error:?}");
        }
        other => panic!("the operation ended otherwise than its own error: {other:?}"),
    }
    // No ready fact ever existed: a vanished target never launched a child.
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, OpEvent::Ready { .. })),
        "no ready fact behind a refused start: {events:?}"
    );
    // The page may cancel the same opId; an ended one is no error — the
    // operation's ownership was the answer's id, and it is spent.
    assert_eq!(
        invoke(&rig, "op_cancel", json!({ "opId": id })),
        Ok(Value::Null)
    );
}

/// A locked app refuses the application-open operation before any body runs:
/// the start is not on the locked allowlist, the gate answers the lock's own
/// refusal, and no operation is registered into a closed world.
#[test]
fn a_locked_app_refuses_the_app_open_operation_before_anything_runs() {
    let rig = rig(Settings::default());
    assert_eq!(
        invoke(&rig, "lock_status", json!({})).unwrap()["locked"],
        true
    );
    let reply = invoke(&rig, "op_start_app_open", open_args("prod", "web-prod"));
    match reply {
        Err(Value::Object(error)) => {
            assert_eq!(error["code"], json!(errors::LOCKED), "{error:?}");
        }
        other => panic!("a locked app started a forward: {other:?}"),
    }
    // The gate refused before the body: the same refusal every locked command
    // answers (op_list among them — the ipc_mock enumeration pins the list).
}

/// A foreign webview's invoke is refused by the ACL itself — the capability
/// authorizes exactly the MAIN window — before the gate, before the body,
/// with no operation and nothing started.
#[test]
fn the_app_open_operation_is_refused_from_a_foreign_webview_before_the_gate() {
    let rig = rig(lock_off());
    let foreign = WebviewWindowBuilder::new(&rig._app, "other", WebviewUrl::default())
        .build()
        .unwrap();
    match invoke_on(&foreign, "op_start_app_open", open_args("prod", "web-prod")) {
        Err(Value::String(error)) => {
            assert!(
                error.contains("not allowed on window") && error.contains("\"other\""),
                "{error}"
            );
            assert!(
                error.contains("allow-op-start-app-open"),
                "the refusal is the operation's own capability: {error}"
            );
        }
        other => panic!("the operation answered a foreign webview: {other:?}"),
    }
    assert_eq!(
        invoke(&rig, "op_list", json!({})).unwrap(),
        json!([]),
        "the foreign window started nothing"
    );
}

/// A store the startup fence refused answers the fence's exact typed refusal
/// at the synchronous ticket capture — before any operation exists, before
/// the executor, nothing registered.
#[test]
fn a_fenced_registry_refuses_the_app_open_operation_at_the_ticket_capture() {
    let rig = rig(lock_off());
    let reply = invoke(&rig, "op_start_app_open", open_args("prod", "web-prod"));
    match reply {
        Err(Value::Object(error)) => {
            assert_eq!(
                error["code"],
                json!("apprafter::desktop::outside_sandbox"),
                "{error:?}"
            );
        }
        other => panic!("the fence did not refuse at dispatch: {other:?}"),
    }
    assert_eq!(
        invoke(&rig, "op_list", json!({})).unwrap(),
        json!([]),
        "no operation exists behind a refused ticket"
    );
}

/// A shape the command will never run is the command's own parser refusal —
/// the typed arguments are the validation boundary — and it registers no
/// operation: the same invocation, whole, still starts one afterwards.
#[test]
fn a_malformed_app_open_invocation_starts_nothing_and_the_parser_refuses_it() {
    let rig = rig_live_reads(lock_off());
    let malformed = [
        // A container port that is not a number is not the command's shape.
        json!({
            "target": "prod", "registration": "web-prod",
            "containerPort": "8080", "localPort": null, "ack": null,
        }),
        // A local port that is not a number either.
        json!({
            "target": "prod", "registration": "web-prod",
            "containerPort": null, "localPort": true, "ack": null,
        }),
        // An acknowledgment that is not the typed pair is not one either.
        json!({
            "target": "prod", "registration": "web-prod",
            "containerPort": null, "localPort": null, "ack": "yes",
        }),
        // The browser choice is a boolean or the shape is not the command's.
        json!({
            "target": "prod", "registration": "web-prod",
            "containerPort": null, "localPort": null, "ack": null,
            "openBrowser": "yes",
        }),
        // No target, no forward.
        json!({ "registration": "web-prod", "containerPort": null, "localPort": null }),
    ];
    for args in malformed {
        match invoke(&rig, "op_start_app_open", args.clone()) {
            Err(Value::String(error)) => {
                assert!(
                    error.contains("invalid args") && error.contains("command `op_start_app_open`"),
                    "{args}: the command's own parser refuses: {error}"
                );
            }
            other => panic!("{args}: a malformed shape started an operation: {other:?}"),
        }
    }
    assert_eq!(
        invoke(&rig, "op_list", json!({})).unwrap(),
        json!([]),
        "no malformed shape registered anything"
    );
    // The whole time, nothing was spent: a well-formed invocation starts its
    // operation (the ghost target's own verdict, as everywhere) — the browser
    // request included, which nothing here can ever satisfy: a refused start
    // launches no child, so no ready fact lands and no browser is asked.
    let reply = invoke(
        &rig,
        "op_start_app_open",
        json!({
            "target": "ghost", "registration": "web-prod",
            "workload": null, "containerPort": null, "localPort": null,
            "ack": null, "openBrowser": true,
        }),
    );
    let Ok(op_id) = reply else {
        panic!("an explicit browser request is a well-formed start: {reply:?}");
    };
    let events = follow_to_end(&rig, OpId(op_id.as_u64().unwrap()));
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, OpEvent::Ready { .. })),
        "a refused start never readies, so it never opens: {events:?}"
    );
}

// The D.6 application-add prepare operation (WI-1085) through the same real
// path: the registered command and the real ACL (the capability authorizes
// exactly the MAIN window), the lock gate, the startup fence at the
// synchronous ticket capture, and the exact user-editable form as the typed
// validation boundary — the existing operation lifecycle
// (op_subscribe / op_cancel on the answer's OpId), never a second registry,
// never a caller-supplied manifest, and never a write outside op_execute.

/// The full argument shape the command runs with: exactly the user-editable
/// form, riding as `args`. The reachability choice is the user's own opt-out
/// (`skipGitCheck` true): the rig carries no git, and the named-target guard —
/// not a missing tool — is this test's subject, so the pre-flight is skipped
/// exactly as the page's own choice allows.
fn add_args(target: &str) -> Value {
    json!({
        "args": {
            "target": target,
            "repoUrl": "git@git.example.com:org/web.git",
            "revision": "main",
            "directory": "apps/web",
            "logicalName": "web",
            "project": "apps",
            "namespace": "web-prod-ns",
            "env": "prod",
            "gate": "present",
            "skipGitCheck": true,
        }
    })
}

/// A main-window invocation through the real ACL starts the prepare the page
/// follows: the answer is the OpId, the subscription hears the operation's own
/// terminal error — the named-target guard's store verdict (`ghost` holds no
/// target), whole — and no cluster was ever asked, no plan was ever held.
#[test]
fn the_app_add_prepare_starts_on_the_main_window_and_answers_the_store_s_verdict() {
    let rig = rig_live_reads(lock_off());
    let reply = invoke(&rig, "op_start_app_add_prepare", add_args("ghost"));
    let Ok(op_id) = reply else {
        panic!("the command refused a well-formed start: {reply:?}");
    };
    let id = op_id.as_u64().expect("the OpId is a bare number");
    let events = follow_to_end(&rig, OpId(id));
    assert!(
        events.len() == 1,
        "the operation said one thing, its error: {events:?}"
    );
    match events.first() {
        Some(OpEvent::Failed { error }) => {
            assert_eq!(
                error.code.as_deref(),
                Some("apprafter::target::not_found"),
                "{error:?}"
            );
            assert_eq!(error.fields["name"], json!("ghost"), "{error:?}");
        }
        other => panic!("the operation ended otherwise than its own error: {other:?}"),
    }
    // The page may cancel the same opId; an ended one is no error.
    assert_eq!(
        invoke(&rig, "op_cancel", json!({ "opId": id })),
        Ok(Value::Null)
    );
}

/// A locked app refuses the application-add prepare before any body runs: the
/// start is not on the locked allowlist, the gate answers the lock's own
/// refusal, and no prepare runs and no plan is held behind a lock.
#[test]
fn a_locked_app_refuses_the_app_add_prepare_before_anything_runs() {
    let rig = rig(Settings::default());
    assert_eq!(
        invoke(&rig, "lock_status", json!({})).unwrap()["locked"],
        true
    );
    let reply = invoke(&rig, "op_start_app_add_prepare", add_args("prod"));
    match reply {
        Err(Value::Object(error)) => {
            assert_eq!(error["code"], json!(errors::LOCKED), "{error:?}");
        }
        other => panic!("a locked app started a registration prepare: {other:?}"),
    }
    // The gate refused before the body: the same refusal every locked command
    // answers (op_list among them — the ipc_mock enumeration pins the list).
}

/// A foreign webview's invoke is refused by the ACL itself — the capability
/// authorizes exactly the MAIN window — before the gate, before the body,
/// with no operation and nothing held.
#[test]
fn the_app_add_prepare_is_refused_from_a_foreign_webview_before_the_gate() {
    let rig = rig(lock_off());
    let foreign = WebviewWindowBuilder::new(&rig._app, "other", WebviewUrl::default())
        .build()
        .unwrap();
    match invoke_on(&foreign, "op_start_app_add_prepare", add_args("prod")) {
        Err(Value::String(error)) => {
            assert!(
                error.contains("not allowed on window") && error.contains("\"other\""),
                "{error}"
            );
            assert!(
                error.contains("allow-op-start-app-add-prepare"),
                "the refusal is the operation's own capability: {error}"
            );
        }
        other => panic!("the operation answered a foreign webview: {other:?}"),
    }
    assert_eq!(
        invoke(&rig, "op_list", json!({})).unwrap(),
        json!([]),
        "the foreign window started nothing"
    );
}

/// A store the startup fence refused answers the fence's exact typed refusal
/// at the synchronous ticket capture — before any operation exists, before
/// the executor, nothing registered, nothing held.
#[test]
fn a_fenced_registry_refuses_the_app_add_prepare_at_the_ticket_capture() {
    let rig = rig(lock_off());
    let reply = invoke(&rig, "op_start_app_add_prepare", add_args("prod"));
    match reply {
        Err(Value::Object(error)) => {
            assert_eq!(
                error["code"],
                json!("apprafter::desktop::outside_sandbox"),
                "{error:?}"
            );
        }
        other => panic!("the fence did not refuse at dispatch: {other:?}"),
    }
    assert_eq!(
        invoke(&rig, "op_list", json!({})).unwrap(),
        json!([]),
        "no operation exists behind a refused ticket"
    );
}

/// A shape the command will never run is the command's own parser refusal —
/// the typed form is the validation boundary — and it registers no
/// operation. An OMITTED skipGitCheck is the DEFAULT (false, the normal
/// pre-flight choice), never a skipped check. The same invocation, whole,
/// still starts one afterwards.
#[test]
fn a_malformed_app_add_invocation_starts_nothing_and_the_parser_refuses_it() {
    let rig = rig_live_reads(lock_off());
    let mut good_form = add_args("ghost");
    let malformed = [
        // No form object at all.
        json!({}),
        // A gate that is not the closed pair is not the command's shape.
        json!({
            "args": {
                "target": "prod", "repoUrl": "https://git.example.com/org/web",
                "revision": "main", "directory": "apps/web", "logicalName": "web",
                "project": "apps", "namespace": "web-prod-ns", "env": null,
                "gate": "strict",
            }
        }),
        // A reachability choice that is not a boolean is not one either.
        json!({
            "args": {
                "target": "prod", "repoUrl": "https://git.example.com/org/web",
                "revision": "main", "directory": "apps/web", "logicalName": "web",
                "project": "apps", "namespace": "web-prod-ns", "env": null,
                "gate": "present", "skipGitCheck": "yes",
            }
        }),
        // No target, no prepare.
        json!({
            "args": {
                "repoUrl": "https://git.example.com/org/web",
                "revision": "main", "directory": "apps/web", "logicalName": "web",
                "project": "apps", "namespace": "web-prod-ns", "env": null,
                "gate": "present",
            }
        }),
    ];
    for args in malformed {
        match invoke(&rig, "op_start_app_add_prepare", args.clone()) {
            Err(Value::String(error)) => {
                assert!(
                    error.contains("invalid args")
                        && error.contains("command `op_start_app_add_prepare`"),
                    "{args}: the command's own parser refuses: {error}"
                );
            }
            other => panic!("{args}: a malformed shape started a prepare: {other:?}"),
        }
    }
    assert_eq!(
        invoke(&rig, "op_list", json!({})).unwrap(),
        json!([]),
        "no malformed shape registered anything"
    );
    // An omitted skipGitCheck is the command's shape: the default is false.
    if let Value::Object(form) = &mut good_form {
        if let Some(Value::Object(args)) = form.get_mut("args") {
            args.remove("skipGitCheck");
        }
    }
    let reply = invoke(&rig, "op_start_app_add_prepare", good_form);
    assert!(
        reply.is_ok(),
        "an omitted skipGitCheck is a well-formed start: {reply:?}"
    );
}

// The foreground notification-authorization pair (WI-993) through the
// real ACL on this Linux test OS: the honest `unsupported` state — the
// macOS route's answer on a platform that has none — and the guarded ask
// that refuses without asking. The locked refusals ride the registry
// (the pair is not on the locked allowlist; ipc_mock pins the gate).

/// The authorization read through the real ACL (WI-993): the honest
/// `unsupported` state here — an answer, never an error, and never a
/// state a macOS route could claim.
#[test]
fn the_authorization_read_answers_unsupported_where_no_macos_route_exists() {
    let rig = rig(lock_off());
    let reply = invoke(&rig, "notice_permission_read", json!({}));
    assert_eq!(reply, Ok(json!("unsupported")), "{reply:?}");
}

/// The explicit ask through the real ACL (WI-993): refused without
/// asking — `asked` false, and the actual state it read: `unsupported`
/// here. Never an error for the platform's lack, never a fabricated
/// grant.
#[test]
fn the_authorization_request_refuses_without_asking_where_no_macos_route_exists() {
    let rig = rig(lock_off());
    let reply = invoke(&rig, "notice_permission_request", json!({}));
    assert_eq!(
        reply,
        Ok(json!({ "asked": false, "state": "unsupported" })),
        "{reply:?}"
    );
}

// The first-unlock introduction's once-per-installation offer (WI-997)
// through the real ACL on this Linux test OS: the decision is NATIVE —
// and here the route is unsupported, so the take answers the typed
// `false` and writes NO marker: osNotify, the read and the ask stay
// untouched. The positive, hidden, late-off and denied decisions run the
// same native core with stand-ins (macos_notice_permission); the locked
// refusal rides the registry (ipc_mock pins the gate).

/// The take on a platform whose route cannot own the ask: `false`, and
/// nothing claimed — no marker in the store, no preference moved, and a
/// second take answers the same typed false.
#[test]
fn the_introduction_take_rejects_an_unsupported_route_without_writing_a_marker() {
    let rig = rig(lock_off());
    assert!(
        !rig
            .shell
            .settings
            .notice_permission_introduction_offered(),
        "a fresh installation is unclaimed"
    );
    let reply = invoke(&rig, "notice_permission_introduction_take", json!({}));
    assert_eq!(reply, Ok(json!({ "showIntroduction": false })), "{reply:?}");
    assert!(
        !rig
            .shell
            .settings
            .notice_permission_introduction_offered(),
        "no marker for an unsupported route"
    );
    assert!(
        rig.shell.settings.get().os_notify,
        "osNotify untouched by the refusal"
    );
    assert_eq!(
        invoke(&rig, "notice_permission_introduction_take", json!({})),
        Ok(json!({ "showIntroduction": false })),
        "nothing was claimed, so nothing changes"
    );
}

/// The take is guarded from the window's side like the pair it sits
/// beside: the capability authorizes exactly the MAIN window, so a
/// foreign webview's invoke is refused by the ACL itself — before the
/// gate, before the body, with no answer and nothing marked.
#[test]
fn the_introduction_take_is_refused_from_a_foreign_webview_before_the_gate() {
    let rig = rig(lock_off());
    let foreign = WebviewWindowBuilder::new(&rig._app, "other", WebviewUrl::default())
        .build()
        .unwrap();
    match invoke_on(&foreign, "notice_permission_introduction_take", json!({})) {
        Err(Value::String(error)) => {
            assert!(
                error.contains("not allowed on window") && error.contains("\"other\""),
                "{error}"
            );
            assert!(
                error.contains("allow-notice-permission"),
                "the refusal is the take's own capability: {error}"
            );
        }
        other => panic!("the take answered a foreign webview: {other:?}"),
    }
    assert!(
        !rig
            .shell
            .settings
            .notice_permission_introduction_offered(),
        "a refused take marked nothing"
    );
}

/// The pair is guarded from the window's side too (WI-993): the
/// capability authorizes exactly the MAIN window, so a foreign webview's
/// invoke of either command is refused by the ACL itself — before the
/// gate, before the body, with no answer and no ask. The command's own
/// MAIN-only refusal remains the second, defense-in-depth guard
/// (macos_notice_permission pins it at source).
#[test]
fn the_authorization_pair_is_refused_from_a_foreign_webview_before_the_gate() {
    let rig = rig(lock_off());
    let foreign = WebviewWindowBuilder::new(&rig._app, "other", WebviewUrl::default())
        .build()
        .unwrap();
    for cmd in ["notice_permission_read", "notice_permission_request"] {
        match invoke_on(&foreign, cmd, json!({})) {
            Err(Value::String(error)) => {
                assert!(
                    error.contains("not allowed on window") && error.contains("\"other\""),
                    "{cmd}: {error}"
                );
                assert!(
                    error.contains("allow-notice-permission"),
                    "{cmd}: the refusal is the pair's own capability: {error}"
                );
            }
            other => panic!("{cmd} answered a foreign webview: {other:?}"),
        }
    }
}
