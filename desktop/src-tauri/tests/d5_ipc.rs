// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The D.5 commands as the real webview meets them (WI-813): Tauri's mock runtime
//! with the app's real config and capability — every invoke passes the same ACL,
//! lock gate and argument parsing as the app's — and the shell's ONE registry over
//! its REAL adapter (CoreReads), on owned stores. No cluster, no SSH, no provider:
//! a live read that cannot reach one answers the store's own verdict, whole.

// The rig's other helpers (the lock routes, the session watch) serve the other targets.
#[allow(dead_code)]
mod common;

use apprafter_core::Outcome;
use apprafter_desktop_ipc::{errors, OpEvent, OpId, Settings};
#[cfg(unix)]
use common::rig_with_tools_live_reads;
use common::{code, follow_to_end, invoke, invoke_on, lock_off, rig, rig_live_reads};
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

/// D.6 (`app_add_hints`): `admit_command::RESERVED` includes `app_add_hints`, so invoking it
/// through the real ACL reserves and claims its read id instead of rejecting every invoke
/// with `"the read id is not an owned read"`.
#[test]
fn an_app_add_hints_through_the_real_acl_answers_the_target_store_s_own_verdict() {
    let rig = rig_live_reads(lock_off());
    let reply = invoke(
        &rig,
        "app_add_hints",
        json!({ "target": "ghost", "readId": 10 }),
    );
    let Err(Value::Object(error)) = reply else {
        panic!("expected store verdict for missing target: {reply:?}");
    };
    assert_eq!(
        error["code"],
        json!("apprafter::target::not_found"),
        "expected store verdict instead of unowned-read dispatch error: {error:?}"
    );
    assert_eq!(error["fields"]["name"], json!("ghost"));
    // The id ended with the answer: a fresh read may own it again.
    let second = invoke(
        &rig,
        "app_add_hints",
        json!({ "target": "ghost", "readId": 10 }),
    );
    let Err(Value::Object(second_err)) = second else {
        panic!("expected store verdict on re-used read id: {second:?}");
    };
    assert_eq!(second_err["code"], json!("apprafter::target::not_found"));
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
    assert_eq!(
        envelope["reach"]["error"]["code"],
        json!("apprafter::target::not_found")
    );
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
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    };
    git(&["init", "--quiet", "-b", "main"]);
    git(&[
        "remote",
        "add",
        "origin",
        "https://host.example/acme/landing.git",
    ]);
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
    apprafter_desktop::env::ToolSearchPath::known(
        bin.as_os_str().to_os_string(),
        apprafter_core::PathSource::Explicit,
    )
}

/// A store the startup fence refused: the refusal is the WRAPPER's dispatch
/// answer — the exact typed fence, before any command body exists, with nothing
/// reserved and no git or cue child started.
#[test]
fn a_fenced_registry_refuses_the_add_source_at_dispatch() {
    let rig = rig(lock_off());
    let reply = invoke(
        &rig,
        "add_source_inspect",
        inspect_args("/nowhere/real", json!("origin"), 21),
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
    let reply = invoke(
        &rig,
        "add_source_inspect",
        inspect_args("/nowhere/real", json!("origin"), 22),
    );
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
                    error.contains("invalid args")
                        && error.contains("command `add_source_inspect`"),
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
    assert_eq!(
        read["manifest"],
        json!({ "read": { "kind": "missing" } }),
        "{read}"
    );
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
    assert_eq!(
        read["git"]["suggestion"]["name"],
        json!("landing"),
        "{read}"
    );
    assert_eq!(
        read["git"]["suggestion"]["revision"],
        json!("main"),
        "{read}"
    );
    assert_eq!(
        read["git"]["suggestion"]["detachedHead"],
        json!(false),
        "{read}"
    );
    assert_eq!(
        read["git"]["suggestion"]["relativePath"],
        json!("/"),
        "{read}"
    );
    // The manifest's half: the injected CUE evaluation answered — the
    // namespace preselect and the sorted environment options, exactly the
    // CLI wizard's own read of the same folder.
    assert_eq!(read["manifest"]["read"]["kind"], json!("facts"), "{read}");
    assert_eq!(
        read["manifest"]["read"]["namespace"],
        json!("shop"),
        "{read}"
    );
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
    assert_eq!(
        read["git"],
        json!({ "unavailable": { "kind": "no_git" } }),
        "{read}"
    );
    assert_eq!(
        read["manifest"],
        json!({ "read": { "kind": "missing" } }),
        "{read}"
    );
}

// The D.6 Validate door (WI-1131) through the same real path: the registered
// command and the real ACL (the capability authorizes exactly the MAIN
// window), the lock gate, the startup fence, the dispatch reservation of the
// selection's own shape — and the one real CUE read from a disposable scratch
// project, the typed verdict whole, nothing written in the selected folder and
// no cluster anywhere on the wire.

/// The full argument shape the validate read runs with.
fn validate_args(path: &str, id: i64) -> Value {
    json!({ "path": path, "readId": id })
}

/// The selected folder's snapshot: every file's relative path and exact bytes,
/// sorted — the proof the read wrote nothing inside the selection.
#[cfg(unix)]
fn selection_snapshot(root: &std::path::Path) -> Vec<(String, Vec<u8>)> {
    let mut snapshot = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).unwrap() {
            let entry = entry.unwrap();
            let path = entry.path();
            let relative = path
                .strip_prefix(root)
                .unwrap()
                .to_string_lossy()
                .into_owned();
            if path.is_dir() {
                stack.push(path);
            } else {
                snapshot.push((relative, std::fs::read(&path).unwrap()));
            }
        }
    }
    snapshot.sort();
    snapshot
}

/// A locked app refuses the validation before anything runs: the read is not
/// on the locked allowlist, and the gate answers the lock's own refusal —
/// never a read of the selection into a closed world.
#[test]
fn a_locked_app_refuses_the_validate_before_anything_runs() {
    let rig = rig(Settings::default());
    assert_eq!(
        invoke(&rig, "lock_status", json!({})).unwrap()["locked"],
        true
    );
    let reply = invoke(&rig, "app_validate", validate_args("/nowhere/real", 27));
    match reply {
        Err(Value::Object(error)) => {
            assert_eq!(error["code"], json!(errors::LOCKED), "{error:?}");
        }
        other => panic!("a locked app answered a validation: {other:?}"),
    }
}

/// A store the startup fence refused: the refusal is the WRAPPER's dispatch
/// answer — the exact typed fence, before any command body exists, with
/// nothing reserved and no cue child started.
#[test]
fn a_fenced_registry_refuses_the_validate_at_dispatch() {
    let rig = rig(lock_off());
    let reply = invoke(&rig, "app_validate", validate_args("/nowhere/real", 28));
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

/// A ReadId beyond JavaScript's safe integers owns nothing of the validation:
/// the reservation is refused at dispatch, and the command answers honestly as
/// unowned — the read never starts.
#[test]
fn an_unsafe_read_id_owns_no_validate_and_the_read_never_starts() {
    let rig = rig_live_reads(lock_off());
    let unsafe_id = (1u64 << 53) + 27;
    let reply = invoke(
        &rig,
        "app_validate",
        json!({ "path": "/nowhere/real", "readId": unsafe_id }),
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
        other => panic!("an unsafe id answered a validation: {other:?}"),
    }
}

/// A shape the command will never run reserves nothing: a missing selection, a
/// selection typed as a number, a missing read id — each is refused by the
/// command's own argument parser (the reservation demands the whole shape),
/// and the SAME read id is still free for a valid request after.
#[test]
fn a_malformed_validate_reserves_nothing_and_its_id_stays_free() {
    let rig = rig_live_reads(lock_off());
    let id = 29;
    let malformed = [
        json!({ "readId": id }),
        json!({ "path": 7, "readId": id }),
        json!({ "path": "/tmp" }),
    ];
    for args in malformed {
        match invoke(&rig, "app_validate", args.clone()) {
            Err(Value::String(error)) => {
                assert!(
                    error.contains("invalid args") && error.contains("command `app_validate`"),
                    "{args}: the command's own parser refuses: {error}"
                );
            }
            other => panic!("{args}: a malformed validation reached a read: {other:?}"),
        }
    }
    // The whole time, the id was never owned: a valid request takes it and the
    // honest missing verdict comes back — an empty folder holds nothing
    // manifest-like, and the answer needs no cue to say so.
    let dir = tempfile::tempdir().unwrap();
    let valid = invoke(
        &rig,
        "app_validate",
        validate_args(dir.path().to_str().unwrap(), id),
    );
    let Ok(verdict) = valid else {
        panic!("the id stayed free for a valid request: {valid:?}");
    };
    assert_eq!(verdict, json!({ "kind": "missing" }), "{verdict}");
}

/// THE real read (WI-1131): one end-to-end validation of a disposable scratch
/// project — the real ACL, the real registry interest, the real injected CUE
/// evaluation of its bundle. The typed verdict moves whole on the wire
/// (`valid`, scope beside roster), the selected folder is byte-for-byte
/// unchanged after the read (the only bytes the door writes live in its own
/// scratch), and nothing cluster-shaped rides with it: no reach, no receipt.
#[test]
#[cfg(unix)]
fn an_app_validate_reads_the_real_cue_verdict_of_a_scratch_project() {
    let root = cli_core::owner_only::temp_dir("d5-app-validate-").unwrap();
    let bin = tools_dir(root.path(), true, true);
    let checkout = scratch_checkout(root.path());
    let before = selection_snapshot(&checkout);
    let rig = rig_with_tools_live_reads(lock_off(), tools_of(&bin));
    let reply = invoke(
        &rig,
        "app_validate",
        validate_args(checkout.to_str().unwrap(), 30),
    );
    let Ok(verdict) = reply else {
        panic!("the real validation refused: {reply:?}");
    };
    // The scope: a project folder whose `apprafter/` bundle was the package,
    // its two sources evaluated (order is the staging copy's, compared as a set).
    assert_eq!(verdict["kind"], json!("valid"), "{verdict}");
    assert_eq!(
        verdict["scope"]["kind"],
        json!("project_package"),
        "{verdict}"
    );
    let files: Vec<&str> = verdict["scope"]["files"]
        .as_array()
        .expect("the scope names its files")
        .iter()
        .map(|f| f.as_str().expect("a file name"))
        .collect();
    assert_eq!(files.len(), 2, "{verdict}");
    assert!(files.contains(&"Application.cue"), "{verdict}");
    assert!(files.contains(&"environments.cue"), "{verdict}");
    // The roster: the bundle's one workload, the shared rows the CLI's success
    // output lists — sorted keys, `spec.environment` undeclared stays empty.
    assert_eq!(
        verdict["roster"],
        json!([
            {
                "key": "landing",
                "name": "landing",
                "namespace": "shop",
                "environment": "",
                "environments": ["dev", "prod"],
            }
        ]),
        "{verdict}"
    );
    // The read answered about a folder, not a cluster: no reach, no receipt.
    assert!(verdict.get("reach").is_none(), "{verdict}");
    assert!(verdict.get("at").is_none(), "{verdict}");
    // Nothing was written inside the selection: every file's bytes are exactly
    // what they were, and nothing new appeared.
    assert_eq!(
        selection_snapshot(&checkout),
        before,
        "the validation wrote inside the selected folder"
    );
}

/// The real INVALID verdict (WI-1131): a present `.cue` selection the vet
/// refuses answers `invalid` — the exact diagnostics, one element per finding,
/// the file it names among them — never a missing/unreadable shape standing in
/// for a real failure, and never a `valid` with an empty roster.
#[test]
#[cfg(unix)]
fn an_app_validate_answers_the_real_invalid_verdict_with_the_exact_findings() {
    let root = cli_core::owner_only::temp_dir("d5-app-validate-invalid-").unwrap();
    let bin = tools_dir(root.path(), true, true);
    let file = root.path().join("broken.cue");
    std::fs::write(&file, "package apprafter\n\nlanding: spec: {\n").unwrap();
    let rig = rig_with_tools_live_reads(lock_off(), tools_of(&bin));
    let reply = invoke(
        &rig,
        "app_validate",
        validate_args(file.to_str().unwrap(), 31),
    );
    let Ok(verdict) = reply else {
        panic!("the invalid validation refused: {reply:?}");
    };
    assert_eq!(verdict["kind"], json!("invalid"), "{verdict}");
    // An explicit FILE is the whole scope: exactly that file, siblings omitted.
    assert_eq!(verdict["scope"]["kind"], json!("single_file"), "{verdict}");
    assert_eq!(
        verdict["scope"]["files"],
        json!(["broken.cue"]),
        "{verdict}"
    );
    let findings = verdict["findings"].as_array().expect("the diagnostics");
    assert!(
        !findings.is_empty(),
        "a refused vet carries its diagnostics: {verdict}"
    );
    // The diagnostics are the vet's own words, verbatim — the message beside
    // the location it names, line breaks kept as separate elements.
    let joined = findings
        .iter()
        .map(|f| f.as_str().expect("a diagnostic line"))
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        joined.contains("broken.cue"),
        "the diagnostics name the file they came from: {verdict}"
    );
    assert!(verdict.get("roster").is_none(), "{verdict}");
}

/// A missing CUE tool is the door's Err (WI-1131): the established UiError
/// with the toolchain's install hint — a missing tool never becomes an invalid
/// manifest and never a `missing` verdict.
#[test]
#[cfg(unix)]
fn a_missing_cue_tool_is_the_door_s_err_with_its_install_hint() {
    let root = cli_core::owner_only::temp_dir("d5-app-validate-nocue-").unwrap();
    let bin = tools_dir(root.path(), true, false);
    let checkout = scratch_checkout(root.path());
    let rig = rig_with_tools_live_reads(lock_off(), tools_of(&bin));
    let reply = invoke(
        &rig,
        "app_validate",
        validate_args(checkout.to_str().unwrap(), 32),
    );
    match reply {
        Err(Value::Object(error)) => {
            assert_eq!(
                error["code"],
                json!("apprafter::env::cue_not_found"),
                "{error:?}"
            );
            assert!(
                error["help"]
                    .as_str()
                    .is_some_and(|h| h.to_lowercase().contains("cue")),
                "the install hint names the tool: {error:?}"
            );
        }
        other => panic!("a missing cue answered a verdict: {other:?}"),
    }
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
                    error.contains("invalid args") && error.contains("command `op_start_app_logs`"),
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

// The D.6 Restart confirmation (WI-1106) through the same real path: the
// registered command and the real ACL (the capability authorizes exactly the
// MAIN window), the lock gate, the startup fence at the synchronous ticket
// capture, and the exact argument shape as the typed validation boundary —
// the every-vs-one choice REQUIRED, unknown fields refused at the form and
// at the scope variant, so omitted or foreign data cannot widen a restart.
// The existing operation lifecycle (op_subscribe / op_cancel on the answer's
// OpId), never a second registry, never a caller-supplied plan, and never a
// write outside op_execute. The native prepare/execute lifecycle over a REAL
// cluster transport is covered in target_ops/app_restart.rs's own tests.

/// The full argument shape the command runs with: exactly the three
/// user-facing choices, riding as `args`.
fn restart_args(target: &str) -> Value {
    json!({
        "args": {
            "target": target,
            "registration": "web-prod",
            "scope": { "scope": "one", "workload": "jobs" },
        }
    })
}

/// A main-window invocation through the real ACL starts the prepare the page
/// follows: the answer is the OpId, and the subscription hears the operation's
/// own terminal error — the named-target guard's store verdict (`ghost` holds
/// no target), whole. No cluster was asked, no plan was held.
#[test]
fn the_app_restart_prepare_starts_on_the_main_window_and_answers_the_store_s_verdict() {
    let rig = rig_live_reads(lock_off());
    let reply = invoke(&rig, "op_start_app_restart_prepare", restart_args("ghost"));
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

/// A locked app refuses the application-restart prepare before any body
/// runs: the start is not on the locked allowlist, the gate answers the
/// lock's own refusal, and no prepare runs and no plan is held behind a lock.
#[test]
fn a_locked_app_refuses_the_app_restart_prepare_before_anything_runs() {
    let rig = rig(Settings::default());
    assert_eq!(
        invoke(&rig, "lock_status", json!({})).unwrap()["locked"],
        true
    );
    let reply = invoke(&rig, "op_start_app_restart_prepare", restart_args("prod"));
    match reply {
        Err(Value::Object(error)) => {
            assert_eq!(error["code"], json!(errors::LOCKED), "{error:?}");
        }
        other => panic!("a locked app started a restart prepare: {other:?}"),
    }
}

/// A foreign webview's invoke is refused by the ACL itself — the capability
/// authorizes exactly the MAIN window — before the gate, before the body,
/// with no operation and nothing held.
#[test]
fn the_app_restart_prepare_is_refused_from_a_foreign_webview_before_the_gate() {
    let rig = rig(lock_off());
    let foreign = WebviewWindowBuilder::new(&rig._app, "other", WebviewUrl::default())
        .build()
        .unwrap();
    match invoke_on(
        &foreign,
        "op_start_app_restart_prepare",
        restart_args("prod"),
    ) {
        Err(Value::String(error)) => {
            assert!(
                error.contains("not allowed on window") && error.contains("\"other\""),
                "{error}"
            );
            assert!(
                error.contains("allow-op-start-app-restart-prepare"),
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
fn a_fenced_registry_refuses_the_app_restart_prepare_at_the_ticket_capture() {
    let rig = rig(lock_off());
    let reply = invoke(&rig, "op_start_app_restart_prepare", restart_args("prod"));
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
/// operation. An omitted scope is NEVER a default, foreign data cannot ride
/// a scope variant, and the same invocation, whole, still starts one
/// afterwards.
#[test]
fn a_malformed_app_restart_invocation_starts_nothing_and_the_parser_refuses_it() {
    let rig = rig_live_reads(lock_off());
    let malformed = [
        // No form object at all.
        json!({}),
        // No scope: an omitted choice is never a silent every-workload roll.
        json!({ "args": { "target": "prod", "registration": "web-prod" } }),
        // A scope that is not an object is not the command's shape.
        json!({ "args": { "target": "prod", "registration": "web-prod", "scope": "every" } }),
        // A tag outside the closed pair.
        json!({ "args": { "target": "prod", "registration": "web-prod", "scope": { "scope": "some" } } }),
        // `one` without its workload.
        json!({ "args": { "target": "prod", "registration": "web-prod", "scope": { "scope": "one" } } }),
        // Foreign data on the every choice: never silently ignored.
        json!({ "args": { "target": "prod", "registration": "web-prod", "scope": { "scope": "every", "workload": "jobs" } } }),
        // No unknown key inside the variant either.
        json!({ "args": { "target": "prod", "registration": "web-prod", "scope": { "scope": "one", "workload": "jobs", "replicas": 3 } } }),
        // No namespace, manifest, timestamp, identities or replica counts
        // from the page: every unknown FORM field is refused.
        json!({ "args": { "target": "prod", "registration": "web-prod", "scope": { "scope": "every" }, "namespace": "ns" } }),
        json!({ "args": { "target": "prod", "registration": "web-prod", "scope": { "scope": "every" }, "replicas": 2 } }),
    ];
    for args in malformed {
        match invoke(&rig, "op_start_app_restart_prepare", args.clone()) {
            Err(Value::String(error)) => {
                assert!(
                    error.contains("invalid args")
                        && error.contains("command `op_start_app_restart_prepare`"),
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
    // The whole form still starts one.
    let reply = invoke(&rig, "op_start_app_restart_prepare", restart_args("ghost"));
    assert!(
        reply.is_ok(),
        "a well-formed form is a well-formed start: {reply:?}"
    );
}

#[test]
fn app_rotate_credentials_prepare_enforces_lock_acl_and_strict_form() {
    let valid = json!({ "args": { "target": "prod", "registration": "web-prod", "claim": null } });

    let locked = rig(Settings::default());
    match invoke(
        &locked,
        "op_start_app_rotate_credentials_prepare",
        valid.clone(),
    ) {
        Err(Value::Object(error)) => assert_eq!(error["code"], json!(errors::LOCKED), "{error:?}"),
        other => panic!("locked app allowed rotate prepare: {other:?}"),
    }

    let rig_open = rig(lock_off());
    let foreign = WebviewWindowBuilder::new(&rig_open._app, "other", WebviewUrl::default())
        .build()
        .unwrap();
    match invoke_on(&foreign, "op_start_app_rotate_credentials_prepare", valid) {
        Err(Value::String(error)) => {
            assert!(
                error.contains("allow-op-start-app-rotate-credentials-prepare"),
                "{error}"
            );
        }
        other => panic!("foreign webview allowed rotate prepare: {other:?}"),
    }

    let live = rig_live_reads(lock_off());
    for bad in [
        json!({}),
        json!({ "args": { "target": "prod", "registration": "web-prod", "claim": null, "namespace": "x" } }),
    ] {
        match invoke(
            &live,
            "op_start_app_rotate_credentials_prepare",
            bad.clone(),
        ) {
            Err(Value::String(error)) => {
                assert!(error.contains("invalid args"), "{bad}: {error}");
            }
            other => panic!("malformed rotate args accepted: {bad}: {other:?}"),
        }
    }

    let reply = invoke(
        &live,
        "op_start_app_rotate_credentials_prepare",
        json!({ "args": { "target": "ghost", "registration": "web-prod", "claim": "pg" } }),
    );
    let op_id = reply.expect("valid start").as_u64().expect("OpId number");
    let events = follow_to_end(&live, OpId(op_id));
    match events.last() {
        Some(OpEvent::Failed { error }) => {
            assert_eq!(
                error.code.as_deref(),
                Some("apprafter::target::not_found"),
                "{error:?}"
            );
        }
        other => panic!("expected target not_found failure: {other:?}"),
    }
}

// The D.6 Rollback confirmation (WI-1115) through the same real path: the
// registered command and the real ACL (the capability authorizes exactly the
// MAIN window), the lock gate, and the exact argument shape as the typed
// validation boundary — the two closed choices (registration-vs-one
// workload; previous-vs-explicit) REQUIRED, unknown fields refused at the
// form and at each choice's variant, so omitted or foreign data cannot
// widen or steer a rollback. The existing operation lifecycle, never a
// second registry, never a caller-supplied plan, and never a write outside
// op_execute. The native prepare/execute lifecycle over a REAL cluster
// transport is covered in target_ops/app_rollback.rs's own tests.

/// The full argument shape the command runs with: exactly the four
/// user-facing choices, riding as `args` — the destination's inner tag is
/// exactly `to` (`{destination:{to:"previous"}}` / `{destination:{to:
/// "explicit",value}}`), no alias.
fn rollback_args(target: &str) -> Value {
    json!({
        "args": {
            "target": target,
            "registration": "web-prod",
            "scope": { "scope": "registration" },
            "destination": { "to": "previous" },
        }
    })
}

/// A main-window invocation through the real ACL starts the prepare the page
/// follows: the answer is the OpId, and the subscription hears the operation's
/// own terminal error — the named-target guard's store verdict (`ghost` holds
/// no target), whole. No cluster was asked, no plan was held.
#[test]
fn the_app_rollback_prepare_starts_on_the_main_window_and_answers_the_store_s_verdict() {
    let rig = rig_live_reads(lock_off());
    let reply = invoke(
        &rig,
        "op_start_app_rollback_prepare",
        rollback_args("ghost"),
    );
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

/// A locked app refuses the application-rollback prepare before any body
/// runs: the start is not on the locked allowlist, the gate answers the
/// lock's own refusal, and no prepare runs and no plan is held behind a lock.
#[test]
fn a_locked_app_refuses_the_app_rollback_prepare_before_anything_runs() {
    let rig = rig(Settings::default());
    assert_eq!(
        invoke(&rig, "lock_status", json!({})).unwrap()["locked"],
        true
    );
    let reply = invoke(&rig, "op_start_app_rollback_prepare", rollback_args("prod"));
    match reply {
        Err(Value::Object(error)) => {
            assert_eq!(error["code"], json!(errors::LOCKED), "{error:?}");
        }
        other => panic!("a locked app started a rollback prepare: {other:?}"),
    }
}

/// A shape the command will never run is the command's own parser refusal —
/// the typed form is the validation boundary — and it registers no
/// operation. An omitted choice is NEVER a default, foreign data cannot ride
/// a choice's variant, and every closed arm (both scopes × both
/// destinations), whole, still starts one afterwards.
#[test]
fn a_malformed_app_rollback_invocation_starts_nothing_and_the_parser_refuses_it() {
    let rig = rig_live_reads(lock_off());
    let malformed = [
        // No form object at all.
        json!({}),
        // No destination: an omitted choice is never a silent previous.
        json!({ "args": { "target": "prod", "registration": "web-prod", "scope": { "scope": "registration" } } }),
        // No scope: an omitted choice is never a silent whole-registration roll.
        json!({ "args": { "target": "prod", "registration": "web-prod", "destination": { "to": "previous" } } }),
        // A choice that is not an object is not the command's shape.
        json!({ "args": { "target": "prod", "registration": "web-prod", "scope": "registration", "destination": { "to": "previous" } } }),
        // Tags outside the closed pairs.
        json!({ "args": { "target": "prod", "registration": "web-prod", "scope": { "scope": "all" }, "destination": { "to": "previous" } } }),
        json!({ "args": { "target": "prod", "registration": "web-prod", "scope": { "scope": "registration" }, "destination": { "to": "last" } } }),
        // The destination's inner tag is exactly `to`: the property's own
        // name inside is an unknown tag, never an alias.
        json!({ "args": { "target": "prod", "registration": "web-prod", "scope": { "scope": "registration" }, "destination": { "destination": "previous" } } }),
        // `workload` without its name; `explicit` without its value.
        json!({ "args": { "target": "prod", "registration": "web-prod", "scope": { "scope": "workload" }, "destination": { "to": "previous" } } }),
        json!({ "args": { "target": "prod", "registration": "web-prod", "scope": { "scope": "registration" }, "destination": { "to": "explicit" } } }),
        // Foreign data on the bare choices: never silently ignored.
        json!({ "args": { "target": "prod", "registration": "web-prod", "scope": { "scope": "registration", "workload": "jobs" }, "destination": { "to": "previous" } } }),
        json!({ "args": { "target": "prod", "registration": "web-prod", "scope": { "scope": "registration" }, "destination": { "to": "previous", "value": "v1" } } }),
        // No unknown key inside the carrying variants either.
        json!({ "args": { "target": "prod", "registration": "web-prod", "scope": { "scope": "workload", "workload": "jobs", "replicas": 3 }, "destination": { "to": "previous" } } }),
        // No namespace, manager, manifest, pin reference, resolved mode or
        // identities from the page: every unknown FORM field is refused.
        json!({ "args": { "target": "prod", "registration": "web-prod", "scope": { "scope": "registration" }, "destination": { "to": "previous" }, "namespace": "ns" } }),
        json!({ "args": { "target": "prod", "registration": "web-prod", "scope": { "scope": "registration" }, "destination": { "to": "previous" }, "to": "v1" } }),
    ];
    for args in malformed {
        match invoke(&rig, "op_start_app_rollback_prepare", args.clone()) {
            Err(Value::String(error)) => {
                assert!(
                    error.contains("invalid args")
                        && error.contains("command `op_start_app_rollback_prepare`"),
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
    // Every closed arm (both scopes × both destinations), whole, still
    // starts one — the destination riding its exact `to` tag.
    for (scope, destination) in [
        (
            json!({ "scope": "registration" }),
            json!({ "to": "previous" }),
        ),
        (
            json!({ "scope": "registration" }),
            json!({ "to": "explicit", "value": "v1.2.2" }),
        ),
        (
            json!({ "scope": "workload", "workload": "jobs" }),
            json!({ "to": "previous" }),
        ),
        (
            json!({ "scope": "workload", "workload": "jobs" }),
            json!({ "to": "explicit", "value": "sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa" }),
        ),
    ] {
        let args = json!({
            "args": {
                "target": "ghost",
                "registration": "web-prod",
                "scope": scope,
                "destination": destination,
            }
        });
        let reply = invoke(&rig, "op_start_app_rollback_prepare", args);
        assert!(
            reply.is_ok(),
            "a well-formed form is a well-formed start: {reply:?}"
        );
    }
}

// The D.6 Unpin confirmation (WI-1123) through the same real path: the
// registered command and the real ACL (the capability authorizes exactly the
// MAIN window), the lock gate, the startup fence at the synchronous ticket
// capture, and the exact argument shape as the typed validation boundary —
// the REQUIRED workload (a placed sole choice included), unknown fields
// refused at the form, an omitted or null child refused, a blank child never
// a default selection. The existing operation lifecycle (op_subscribe /
// op_cancel on the answer's OpId), never a second registry, never a
// caller-supplied plan, and never a write outside op_execute — the measured
// no-op and every refusal hold NOTHING runnable. The native prepare/execute
// lifecycle over a REAL cluster transport is covered in
// target_ops/app_unpin.rs's own tests.

/// The full argument shape the command runs with: exactly the three
/// user-facing choices, riding as `args`.
fn unpin_args(target: &str) -> Value {
    json!({
        "args": {
            "target": target,
            "registration": "web-prod",
            "workload": "web",
        }
    })
}

/// A main-window invocation through the real ACL starts the prepare the page
/// follows: the answer is the OpId, and the subscription hears the operation's
/// own terminal error — the named-target guard's store verdict (`ghost` holds
/// no target), whole. No cluster was asked, no plan was held.
#[test]
fn the_app_unpin_prepare_starts_on_the_main_window_and_answers_the_store_s_verdict() {
    let rig = rig_live_reads(lock_off());
    let reply = invoke(&rig, "op_start_app_unpin_prepare", unpin_args("ghost"));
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

/// A locked app refuses the application-unpin prepare before any body
/// runs: the start is not on the locked allowlist, the gate answers the
/// lock's own refusal, and no prepare runs and no plan is held behind a lock.
#[test]
fn a_locked_app_refuses_the_app_unpin_prepare_before_anything_runs() {
    let rig = rig(Settings::default());
    assert_eq!(
        invoke(&rig, "lock_status", json!({})).unwrap()["locked"],
        true
    );
    let reply = invoke(&rig, "op_start_app_unpin_prepare", unpin_args("prod"));
    match reply {
        Err(Value::Object(error)) => {
            assert_eq!(error["code"], json!(errors::LOCKED), "{error:?}");
        }
        other => panic!("a locked app started an unpin prepare: {other:?}"),
    }
}

/// A shape the command will never run is the command's own parser refusal —
/// the typed form is the validation boundary — and it registers no
/// operation. An omitted or null workload is NEVER a default selection, no
/// namespace, manager, pin, annotation, identity or mode has a field to
/// arrive in, and the whole form, whole, still starts one afterwards.
#[test]
fn a_malformed_app_unpin_invocation_starts_nothing_and_the_parser_refuses_it() {
    let rig = rig_live_reads(lock_off());
    let malformed = [
        // No form object at all.
        json!({}),
        // A missing choice: target, registration and workload are all REQUIRED.
        json!({ "args": { "registration": "web-prod", "workload": "web" } }),
        json!({ "args": { "target": "prod", "workload": "web" } }),
        // No workload: an omitted child is never a defaulted sole pick.
        json!({ "args": { "target": "prod", "registration": "web-prod" } }),
        // A null child is a refused argument, not an absent one.
        json!({ "args": { "target": "prod", "registration": "web-prod", "workload": null } }),
        // A workload that is not a string is not the command's shape.
        json!({ "args": { "target": "prod", "registration": "web-prod", "workload": { "name": "web" } } }),
        // No namespace, manager, old pin, annotations, identities or
        // resolved mode from the page: every unknown FORM field is refused.
        json!({ "args": { "target": "prod", "registration": "web-prod", "workload": "web", "namespace": "web-ns" } }),
        json!({ "args": { "target": "prod", "registration": "web-prod", "workload": "web", "manager": "argocd" } }),
        json!({ "args": { "target": "prod", "registration": "web-prod", "workload": "web", "pin": "repo@sha256:aaaa" } }),
        json!({ "args": { "target": "prod", "registration": "web-prod", "workload": "web", "annotations": {} } }),
        json!({ "args": { "target": "prod", "registration": "web-prod", "workload": "web", "uid": "u", "resourceVersion": "42" } }),
    ];
    for args in malformed {
        match invoke(&rig, "op_start_app_unpin_prepare", args.clone()) {
            Err(Value::String(error)) => {
                assert!(
                    error.contains("invalid args")
                        && error.contains("command `op_start_app_unpin_prepare`"),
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
    // The whole form still starts one.
    let reply = invoke(&rig, "op_start_app_unpin_prepare", unpin_args("ghost"));
    assert!(
        reply.is_ok(),
        "a well-formed form is a well-formed start: {reply:?}"
    );
}

/// The foreign-webview guard (the ACL's own, before the gate): the
/// capability authorizes exactly the MAIN window, so another webview's
/// invoke of the release prepare is refused with that capability's own
/// answer — nothing started, nothing held.
#[test]
fn the_app_unpin_prepare_is_refused_from_a_foreign_webview_before_the_gate() {
    let rig = rig(lock_off());
    let foreign = WebviewWindowBuilder::new(&rig._app, "other", WebviewUrl::default())
        .build()
        .unwrap();
    match invoke_on(&foreign, "op_start_app_unpin_prepare", unpin_args("prod")) {
        Err(Value::String(error)) => {
            assert!(
                error.contains("not allowed on window") && error.contains("\"other\""),
                "{error}"
            );
            assert!(
                error.contains("allow-op-start-app-unpin-prepare"),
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

// The MigrationPlan approval's prepare/execute boundary (WI-1185): the
// registered command and the real ACL (only the unlocked MAIN window), the
// form validation refusing unknown fields/missing halves/smuggled spec/uid/rv,
// and op_subscribe/op_cancel lifecycle.

fn migration_approve_args(target: &str) -> Value {
    json!({
        "args": {
            "target": target,
            "namespace": "shop",
            "name": "shop-1",
        }
    })
}

#[test]
fn the_migration_approve_prepare_starts_on_the_main_window_and_answers_the_store_s_verdict() {
    let rig = rig_live_reads(lock_off());
    let reply = invoke(
        &rig,
        "op_start_migration_approve_prepare",
        migration_approve_args("ghost"),
    );
    let Ok(op_id) = reply else {
        panic!("the command refused a well-formed start: {reply:?}");
    };
    let id = op_id.as_u64().expect("the OpId is a bare number");
    let events = follow_to_end(&rig, OpId(id));
    assert_eq!(
        events.len(),
        1,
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
    assert_eq!(
        invoke(&rig, "op_cancel", json!({ "opId": id })),
        Ok(Value::Null)
    );
}

#[test]
fn a_locked_app_refuses_the_migration_approve_prepare_before_anything_runs() {
    let rig = rig(Settings::default());
    assert_eq!(
        invoke(&rig, "lock_status", json!({})).unwrap()["locked"],
        true
    );
    let reply = invoke(
        &rig,
        "op_start_migration_approve_prepare",
        migration_approve_args("prod"),
    );
    match reply {
        Err(Value::Object(error)) => {
            assert_eq!(error["code"], json!(errors::LOCKED), "{error:?}");
        }
        other => panic!("a locked app started a migration approve prepare: {other:?}"),
    }
}

#[test]
fn a_malformed_migration_approve_invocation_starts_nothing_and_the_parser_refuses_it() {
    let rig = rig_live_reads(lock_off());
    let malformed = [
        json!({}),
        json!({ "args": { "namespace": "shop", "name": "shop-1" } }),
        json!({ "args": { "target": "prod", "name": "shop-1" } }),
        json!({ "args": { "target": "prod", "namespace": "shop" } }),
        json!({ "args": { "target": "prod", "namespace": null, "name": "shop-1" } }),
        json!({ "args": { "target": "prod", "namespace": { "ns": "shop" }, "name": "shop-1" } }),
        json!({ "args": { "target": "prod", "namespace": "shop", "name": "shop-1", "phase": "approved" } }),
        json!({ "args": { "target": "prod", "namespace": "shop", "name": "shop-1", "spec": {} } }),
        json!({ "args": { "target": "prod", "namespace": "shop", "name": "shop-1", "uid": "u", "resourceVersion": "42" } }),
        json!({ "args": { "target": "prod", "namespace": "shop", "name": "shop-1", "approvedSpecHash": "sha256:aaaa" } }),
        json!({ "args": { "target": "prod", "namespace": "shop", "name": "shop-1", "subresource": "status" } }),
    ];
    for args in malformed {
        match invoke(&rig, "op_start_migration_approve_prepare", args.clone()) {
            Err(Value::String(error)) => {
                assert!(
                    error.contains("invalid args")
                        && error.contains("command `op_start_migration_approve_prepare`"),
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
    let reply = invoke(
        &rig,
        "op_start_migration_approve_prepare",
        migration_approve_args("ghost"),
    );
    assert!(
        reply.is_ok(),
        "a well-formed form is a well-formed start: {reply:?}"
    );
}

fn migration_reject_args(target: &str) -> Value {
    json!({
        "args": {
            "target": target,
            "namespace": "apprafter-system",
            "name": "platform-bump",
        }
    })
}

#[test]
fn the_migration_reject_prepare_starts_on_the_main_window_and_answers_the_store_s_verdict() {
    let rig = rig_live_reads(lock_off());
    let op_id = invoke(
        &rig,
        "op_start_migration_reject_prepare",
        migration_reject_args("ghost"),
    )
    .expect("well-formed reject prepare start");
    let id = op_id.as_u64().expect("OpId is a bare number");
    let events = follow_to_end(&rig, OpId(id));
    assert_eq!(events.len(), 1);
    match events.first() {
        Some(OpEvent::Failed { error }) => {
            assert_eq!(error.code.as_deref(), Some("apprafter::target::not_found"));
            assert_eq!(error.fields["name"], json!("ghost"));
        }
        other => panic!("unexpected event: {other:?}"),
    }
    assert_eq!(
        invoke(&rig, "op_cancel", json!({ "opId": id })),
        Ok(Value::Null)
    );
}

#[test]
fn a_locked_app_refuses_the_migration_reject_prepare_before_anything_runs() {
    let rig = rig(Settings::default());
    assert_eq!(
        invoke(&rig, "lock_status", json!({})).unwrap()["locked"],
        true
    );
    match invoke(
        &rig,
        "op_start_migration_reject_prepare",
        migration_reject_args("prod"),
    ) {
        Err(Value::Object(error)) => assert_eq!(error["code"], json!(errors::LOCKED)),
        other => panic!("locked reject prepare did not refuse: {other:?}"),
    }
}

#[test]
fn a_malformed_migration_reject_invocation_starts_nothing_and_the_parser_refuses_it() {
    let rig = rig_live_reads(lock_off());
    let malformed = [
        json!({}),
        json!({ "args": { "namespace": "apprafter-system", "name": "platform-bump" } }),
        json!({ "args": { "target": "prod", "name": "platform-bump" } }),
        json!({ "args": { "target": "prod", "namespace": "apprafter-system" } }),
        json!({ "args": { "target": "prod", "namespace": null, "name": "platform-bump" } }),
        json!({ "args": { "target": "prod", "namespace": "apprafter-system", "name": "platform-bump", "phase": "rejected" } }),
        json!({ "args": { "target": "prod", "namespace": "apprafter-system", "name": "platform-bump", "scope": "platform" } }),
        json!({ "args": { "target": "prod", "namespace": "apprafter-system", "name": "platform-bump", "uid": "u", "resourceVersion": "42" } }),
    ];
    for args in malformed {
        match invoke(&rig, "op_start_migration_reject_prepare", args.clone()) {
            Err(Value::String(error)) => {
                assert!(
                    error.contains("invalid args")
                        && error.contains("command `op_start_migration_reject_prepare`"),
                    "{args}: {error}"
                );
            }
            other => panic!("{args}: malformed reject started: {other:?}"),
        }
    }
    assert_eq!(invoke(&rig, "op_list", json!({})).unwrap(), json!([]));
}

#[test]
fn the_migration_reject_prepare_is_refused_from_a_foreign_webview_before_the_gate() {
    let rig = rig(lock_off());
    let foreign = WebviewWindowBuilder::new(&rig._app, "other", WebviewUrl::default())
        .build()
        .unwrap();
    match invoke_on(
        &foreign,
        "op_start_migration_reject_prepare",
        migration_reject_args("prod"),
    ) {
        Err(Value::String(error)) => {
            assert!(error.contains("not allowed on window") && error.contains("\"other\""));
            assert!(error.contains("allow-op-start-migration-reject-prepare"));
        }
        other => panic!("foreign reject prepare answered: {other:?}"),
    }
    assert_eq!(invoke(&rig, "op_list", json!({})).unwrap(), json!([]));
}

fn db_create_args(target: &str) -> Value {
    json!({
        "args": {
            "target": target,
            "name": "orders-db",
            "namespace": "team-a",
            "dbType": "pg",
            "size": "small",
            "extensions": [],
            "persistent": false,
        }
    })
}

fn db_remove_args(target: &str) -> Value {
    json!({
        "args": {
            "target": target,
            "namespace": "team-a",
            "name": "orders-db",
        }
    })
}

#[test]
fn a_locked_app_refuses_db_prepare_commands_before_anything_runs() {
    let rig = rig(Settings::default());
    for (cmd, args) in [
        ("op_start_db_create_prepare", db_create_args("prod")),
        ("op_start_db_remove_prepare", db_remove_args("prod")),
    ] {
        match invoke(&rig, cmd, args) {
            Err(Value::Object(error)) => assert_eq!(error["code"], json!(errors::LOCKED), "{cmd}"),
            other => panic!("locked {cmd} did not refuse: {other:?}"),
        }
    }
}

#[test]
fn malformed_db_prepare_invocations_start_nothing_and_the_parser_refuses_them() {
    let rig = rig_live_reads(lock_off());
    let bad_create = [
        json!({}),
        json!({ "args": { "target": "prod", "namespace": "team-a", "name": "orders-db" } }),
        json!({ "args": { "target": "prod", "name": "orders-db", "namespace": "team-a", "dbType": "pg", "size": "small", "extensions": [], "persistent": false, "extra": 1 } }),
    ];
    for args in bad_create {
        assert!(
            matches!(
                invoke(&rig, "op_start_db_create_prepare", args),
                Err(Value::String(_))
            ),
            "malformed db create should fail parse"
        );
    }
    let bad_remove = [
        json!({}),
        json!({ "args": { "target": "prod", "namespace": "team-a" } }),
        json!({ "args": { "target": "prod", "namespace": "team-a", "name": "orders-db", "uid": "u", "resourceVersion": "1" } }),
        json!({ "args": { "target": "prod", "namespace": "team-a", "name": "orders-db", "force": true } }),
    ];
    for args in bad_remove {
        assert!(
            matches!(
                invoke(&rig, "op_start_db_remove_prepare", args),
                Err(Value::String(_))
            ),
            "malformed db remove should fail parse"
        );
    }
    assert_eq!(invoke(&rig, "op_list", json!({})).unwrap(), json!([]));
}

#[test]
fn db_prepare_and_read_commands_are_refused_from_a_foreign_webview() {
    let rig = rig(lock_off());
    let foreign = WebviewWindowBuilder::new(&rig._app, "other", WebviewUrl::default())
        .build()
        .unwrap();
    for (cmd, args, cap) in [
        (
            "op_start_db_create_prepare",
            db_create_args("prod"),
            "allow-op-start-db-create-prepare",
        ),
        (
            "op_start_db_remove_prepare",
            db_remove_args("prod"),
            "allow-op-start-db-remove-prepare",
        ),
        (
            "data_db_list",
            json!({ "target": "prod", "readId": 1 }),
            "allow-data-db-list",
        ),
        (
            "data_db_status",
            json!({ "target": "prod", "namespace": "team-a", "name": "orders-db", "readId": 2 }),
            "allow-data-db-status",
        ),
        (
            "op_start_volume_create_prepare",
            json!({ "args": { "target": "prod", "name": "uploads", "namespace": "media", "size": "10Gi" } }),
            "allow-op-start-volume-create-prepare",
        ),
        (
            "op_start_volume_remove_prepare",
            json!({ "args": { "target": "prod", "namespace": "media", "name": "uploads" } }),
            "allow-op-start-volume-remove-prepare",
        ),
        (
            "data_volume_list",
            json!({ "target": "prod", "readId": 3 }),
            "allow-data-volume-list",
        ),
        (
            "data_volume_status",
            json!({ "target": "prod", "namespace": "media", "name": "uploads", "readId": 4 }),
            "allow-data-volume-status",
        ),
        (
            "op_start_secret_seal_prepare",
            json!({ "args": { "target": "prod", "namespace": "shop", "name": "app-env", "entries": [{ "key": "TOKEN", "value": "x" }], "createNamespace": false } }),
            "allow-op-start-secret-seal-prepare",
        ),
        (
            "op_start_secret_remove_prepare",
            json!({ "args": { "target": "prod", "namespace": "shop", "name": "app-env" } }),
            "allow-op-start-secret-remove-prepare",
        ),
        (
            "data_secret_list",
            json!({ "target": "prod", "readId": 5 }),
            "allow-data-secret-list",
        ),
        (
            "data_repo_creds_list",
            json!({ "target": "prod", "readId": 6 }),
            "allow-data-repo-creds-list",
        ),
        (
            "data_repo_creds_show",
            json!({ "target": "prod", "name": "gh-main", "readId": 7 }),
            "allow-data-repo-creds-show",
        ),
        (
            "op_start_repo_creds_add_prepare",
            json!({ "args": { "target": "prod", "name": "gh-main", "urlPrefix": "https://github.com/acme", "authType": "pat", "username": "git", "skipValidation": false }, "token": "tok" }),
            "allow-op-start-repo-creds-add-prepare",
        ),
        (
            "op_start_repo_creds_rotate_prepare",
            json!({ "args": { "target": "prod", "name": "gh-main", "skipValidation": false }, "token": "tok" }),
            "allow-op-start-repo-creds-rotate-prepare",
        ),
        (
            "op_start_repo_creds_remove_prepare",
            json!({ "args": { "target": "prod", "name": "gh-main", "force": false } }),
            "allow-op-start-repo-creds-remove-prepare",
        ),
    ] {
        match invoke_on(&foreign, cmd, args) {
            Err(Value::String(error)) => {
                assert!(
                    error.contains("not allowed on window") && error.contains(cap),
                    "{cmd}: {error}"
                );
            }
            other => panic!("foreign {cmd} answered: {other:?}"),
        }
    }
}

#[test]
fn the_migration_approve_prepare_is_refused_from_a_foreign_webview_before_the_gate() {
    let rig = rig(lock_off());
    let foreign = WebviewWindowBuilder::new(&rig._app, "other", WebviewUrl::default())
        .build()
        .unwrap();
    match invoke_on(
        &foreign,
        "op_start_migration_approve_prepare",
        migration_approve_args("prod"),
    ) {
        Err(Value::String(error)) => {
            assert!(
                error.contains("not allowed on window") && error.contains("\"other\""),
                "{error}"
            );
            assert!(
                error.contains("allow-op-start-migration-approve-prepare"),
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

// The D.6 Add-wizard LOCAL Generate surface (WI-1089) through the same real
// path: the registered commands and the real ACL (the capability authorizes
// exactly the MAIN window), the lock gate, the dispatch's synchronous
// reservation (the page's own owner `readId`, well-shaped only) with its
// ORIGINAL foreground ticket, the dispatch-captured consent fence, and the
// typed answers over an owned folder — the held preview writes nothing until
// the page's own op_execute runs it once, a decline, a cancel, a lock, a
// reload or a spent id never writes, and a request retired before the body's
// first poll holds nothing at all. No cluster, no registration: the local
// confirmations stay separate from `op_start_app_add_prepare`'s.

/// The full choice shape the prepare runs with: the bun preset over `folder`,
/// owned by the page's `readId`.
fn scaffold_args(folder: &std::path::Path, read_id: i64) -> Value {
    json!({
        "args": {
            "folder": folder.display().to_string(),
            "runtimeSlug": "bun",
            "name": "demo",
            "namespace": "demo-ns",
            "needs": ["pg"],
        },
        "readId": read_id,
    })
}

/// The local Generate suggestions through the real ACL on an owned checkout:
/// the ONE shared detection of that folder (bun via its lockfile, high
/// confidence, the marker named) beside the shared registry's closed choices
/// — every preset's slug and display wording, the closed needs set — one
/// answer, so the page's choices cannot drift from the detection. The ask
/// rides the page's own `readId`.
#[test]
fn the_local_scaffold_suggestions_answer_the_shared_detection_and_the_closed_choices() {
    let rig = rig_live_reads(lock_off());
    let root = tempfile::tempdir().unwrap();
    let folder = root.path().join("checkout");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("bun.lock"), "{}\n").unwrap();

    let reply = invoke(
        &rig,
        "add_scaffold_suggest",
        json!({ "folder": folder.display().to_string(), "readId": 30 }),
    );
    let Ok(answer) = reply else {
        panic!("the suggestions refused a well-formed ask: {reply:?}");
    };
    let bun = answer["detected"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["runtime"] == "bun")
        .expect("bun detected");
    assert_eq!(bun["confidence"], json!("high"), "{answer}");
    assert_eq!(bun["marker"], json!("bun.lock"), "{answer}");
    let runtimes = answer["runtimes"].as_array().unwrap();
    assert!(
        runtimes.contains(&json!({ "runtime": "bun", "display": "Bun" }))
            && runtimes.contains(&json!({ "runtime": "blank", "display": "blank" })),
        "the closed choices, slug beside display: {runtimes:?}"
    );
    assert_eq!(answer["needs"], json!(["pg", "redis", "disk"]), "{answer}");
}

/// A relative folder is refused by name, before anything is read — never
/// resolved against the app's working directory, and never an empty answer
/// standing in for one. The prepare refuses the same way: the typed-path rule
/// is the dispatch boundary's, before the consent fence even matters.
#[test]
fn a_relative_scaffold_folder_is_refused_by_name_and_owns_nothing() {
    let rig = rig_live_reads(lock_off());
    for (cmd, args) in [
        (
            "add_scaffold_suggest",
            json!({ "folder": "Cargo.toml", "readId": 31 }),
        ),
        (
            "add_scaffold_prepare",
            json!({
                "args": {
                    "folder": "Cargo.toml", "runtimeSlug": "bun",
                    "name": "demo", "namespace": "demo-ns", "needs": ["pg"],
                },
                "readId": 32,
            }),
        ),
    ] {
        match invoke(&rig, cmd, args) {
            Err(Value::Object(error)) => {
                assert_eq!(error["code"], json!(errors::RELATIVE_PATH), "{error:?}");
                assert_eq!(error["fields"]["path"], json!("Cargo.toml"), "{error:?}");
            }
            other => panic!("{cmd} answered a relative folder: {other:?}"),
        }
    }
    assert_eq!(
        invoke(&rig, "op_list", json!({})).unwrap(),
        json!([]),
        "a refused ask registered nothing"
    );
}

/// A locked app refuses the whole local surface before any body runs: neither
/// command is on the locked allowlist, and the gate answers the lock's own
/// refusal — no detection of a folder into a closed world, no held plan
/// behind a lock.
#[test]
fn a_locked_app_refuses_the_local_scaffold_surface_before_anything_runs() {
    let rig = rig(Settings::default());
    assert_eq!(
        invoke(&rig, "lock_status", json!({})).unwrap()["locked"],
        true
    );
    for (cmd, args) in [
        (
            "add_scaffold_suggest",
            json!({ "folder": "/nowhere/real", "readId": 33 }),
        ),
        (
            "add_scaffold_prepare",
            scaffold_args(std::path::Path::new("/nowhere/real"), 34),
        ),
    ] {
        match invoke(&rig, cmd, args) {
            Err(Value::Object(error)) => {
                assert_eq!(error["code"], json!(errors::LOCKED), "{cmd}: {error:?}");
            }
            other => panic!("{cmd} answered a locked app: {other:?}"),
        }
    }
}

/// A foreign webview's invokes are refused by the ACL itself — the capability
/// authorizes exactly the MAIN window — before the gate, before the body,
/// with no answer, no detection and no held plan.
#[test]
fn the_local_scaffold_surface_is_refused_from_a_foreign_webview_before_the_gate() {
    let rig = rig(lock_off());
    let foreign = WebviewWindowBuilder::new(&rig._app, "other", WebviewUrl::default())
        .build()
        .unwrap();
    for (cmd, capability, args) in [
        (
            "add_scaffold_suggest",
            "allow-add-scaffold-suggest",
            json!({ "folder": "/nowhere/real", "readId": 35 }),
        ),
        (
            "add_scaffold_prepare",
            "allow-add-scaffold-prepare",
            scaffold_args(std::path::Path::new("/nowhere/real"), 36),
        ),
    ] {
        match invoke_on(&foreign, cmd, args) {
            Err(Value::String(error)) => {
                assert!(
                    error.contains("not allowed on window") && error.contains("\"other\""),
                    "{cmd}: {error}"
                );
                assert!(
                    error.contains(capability),
                    "{cmd}: the refusal is its own capability: {error}"
                );
            }
            other => panic!("{cmd} answered a foreign webview: {other:?}"),
        }
    }
    assert_eq!(
        invoke(&rig, "op_list", json!({})).unwrap(),
        json!([]),
        "the foreign window held nothing"
    );
}

/// THE real prepare (WI-1089): an owned folder, the bun choices, and the
/// typed `ready` answer — the held preview the page confirms ONCE. The review
/// names the exact destination and the exact bytes, the plan is Bounded with
/// no target and no gesture, and NOTHING is written before consent: the
/// manifest does not exist while the answer is only a preview.
#[test]
fn the_local_prepare_holds_the_reviewed_preview_and_writes_nothing() {
    let rig = rig_live_reads(lock_off());
    let root = tempfile::tempdir().unwrap();
    let folder = root.path().join("project");
    std::fs::create_dir_all(&folder).unwrap();

    let reply = invoke(&rig, "add_scaffold_prepare", scaffold_args(&folder, 37));
    let Ok(planned) = reply else {
        panic!("the prepare refused a well-formed ask: {reply:?}");
    };
    assert_eq!(planned["scaffold"], json!("ready"), "{planned}");
    let review = &planned["plan"]["review"];
    let destination = folder.join("apprafter").join("Application.cue");
    assert_eq!(
        review["project"],
        json!(folder.display().to_string()),
        "{planned}"
    );
    assert_eq!(
        review["destination"],
        json!(destination.display().to_string())
    );
    assert_eq!(review["runtimeSlug"], json!("bun"));
    assert_eq!(review["name"], json!("demo"));
    assert_eq!(review["namespace"], json!("demo-ns"));
    assert_eq!(review["needs"], json!(["pg"]));
    assert_eq!(review["gitignore"], json!({ "gitignore": "absent" }));
    let content = review["content"].as_str().unwrap();
    assert!(
        content.contains("demo") && content.contains("demo-ns"),
        "{content}"
    );
    assert!(
        content.contains("3000") && content.contains("pg"),
        "{content}"
    );
    assert!(
        content.contains("REPLACE-ME"),
        "this rig has no git on its search path: the origin is genuinely absent,\n\
         so the image ref is the placeholder, never a guess\n{content}"
    );
    let view = &planned["plan"]["view"];
    assert_eq!(view["class"], json!("bounded"), "{planned}");
    assert_eq!(view["target"], Value::Null, "no cluster anywhere");
    assert_eq!(view["gesture"], json!("none"));
    assert_eq!(view["title"], json!("Generate the local manifest of demo"));
    assert_eq!(view["changes"][0]["kind"], json!("LocalManifest"));
    assert_eq!(
        view["changes"][0]["object"],
        json!(destination.display().to_string())
    );
    assert_eq!(view["changes"][1]["kind"], json!("Gitignore"));
    assert!(
        !folder.join("apprafter").exists(),
        "no file before consent: the answer is a preview, not a write"
    );
    assert_eq!(
        invoke(&rig, "op_list", json!({})).unwrap(),
        json!([]),
        "a held plan is not a started operation"
    );
}

/// The held id is the ONLY way a byte is written: `op_execute` runs it ONCE —
/// the manifest lands byte-for-byte the review showed, the finished outcome is
/// the typed `done` with the verified facts — and the spent id refuses a
/// second dispatch (`plan_not_found`), writing nothing more.
#[test]
fn the_held_local_generate_runs_once_through_op_execute_and_reports_the_effects() {
    let rig = rig_live_reads(lock_off());
    let root = tempfile::tempdir().unwrap();
    let folder = root.path().join("project");
    std::fs::create_dir_all(&folder).unwrap();

    let planned = invoke(&rig, "add_scaffold_prepare", scaffold_args(&folder, 38)).unwrap();
    let op_id = planned["plan"]["view"]["opId"]
        .as_u64()
        .expect("the held OpId");
    let content = planned["plan"]["review"]["content"]
        .as_str()
        .unwrap()
        .to_string();

    let reply = invoke(
        &rig,
        "op_execute",
        json!({ "opId": op_id, "onEvent": "__CHANNEL__:7" }),
    );
    assert!(reply.is_ok(), "the execute refused a held plan: {reply:?}");
    let events = follow_to_end(&rig, OpId(op_id));
    match events.last() {
        Some(OpEvent::Finished {
            outcome: Outcome::Completed { result },
        }) => {
            assert_eq!(result["generate"], json!("done"), "{result}");
            assert_eq!(
                result["outcome"]["manifestPath"],
                json!(folder
                    .join("apprafter")
                    .join("Application.cue")
                    .display()
                    .to_string()),
                "{result}"
            );
            assert_eq!(
                result["outcome"]["manifestContent"],
                json!(content),
                "the verified reread is the reviewed content"
            );
            assert_eq!(
                result["outcome"]["gitignore"],
                json!({ "gitignore": "absent" })
            );
        }
        other => panic!("the held generate did not end done: {other:?}"),
    }
    let written =
        std::fs::read_to_string(folder.join("apprafter").join("Application.cue")).unwrap();
    assert_eq!(written, content, "the disk holds the reviewed bytes");

    // Once: the id is spent, and no second dispatch can write again.
    let again = invoke(
        &rig,
        "op_execute",
        json!({ "opId": op_id, "onEvent": "__CHANNEL__:8" }),
    );
    assert_eq!(code(&again), Some(errors::PLAN_NOT_FOUND), "{again:?}");
    assert_eq!(
        std::fs::read_to_string(folder.join("apprafter").join("Application.cue")).unwrap(),
        content,
        "the second dispatch wrote nothing"
    );
}

/// A decline makes the held plan unrunnable: `op_cancel` drops it whole, the
/// execute refuses its id, and the folder was never touched.
#[test]
fn a_declined_local_generate_writes_nothing_and_the_id_refuses() {
    let rig = rig_live_reads(lock_off());
    let root = tempfile::tempdir().unwrap();
    let folder = root.path().join("project");
    std::fs::create_dir_all(&folder).unwrap();

    let planned = invoke(&rig, "add_scaffold_prepare", scaffold_args(&folder, 39)).unwrap();
    let op_id = planned["plan"]["view"]["opId"].as_u64().unwrap();

    assert_eq!(
        invoke(&rig, "op_cancel", json!({ "opId": op_id })),
        Ok(Value::Null)
    );
    let spent = invoke(
        &rig,
        "op_execute",
        json!({ "opId": op_id, "onEvent": "__CHANNEL__:9" }),
    );
    assert_eq!(code(&spent), Some(errors::PLAN_NOT_FOUND), "{spent:?}");
    assert!(
        !folder.join("apprafter").exists(),
        "a decline writes nothing"
    );
    assert_eq!(
        invoke(&rig, "op_list", json!({})).unwrap(),
        json!([]),
        "the declined plan left no operation behind"
    );
}

/// A lock after the review drops the held plan before any write: the lock's
/// own transition discards it in the manager, the execute answers
/// `plan_not_found`, and the folder stays untouched — the dispatch-captured
/// consent fence's whole story, at the boundary. The store here starts locked
/// (the rig's default settings): unlock through the stand-in OS, prepare, and
/// lock again.
#[test]
fn a_lock_after_the_review_drops_the_held_local_plan() {
    // The SANDBOXED rig (the reserved commands' admission capture demands the
    // development sandbox) with the default settings: it STARTS locked.
    let rig = rig_live_reads(Settings::default());
    assert_eq!(
        invoke(&rig, "lock_status", json!({})).unwrap()["locked"],
        true
    );
    assert_eq!(invoke(&rig, "unlock", json!({})).unwrap()["locked"], false);

    let root = tempfile::tempdir().unwrap();
    let folder = root.path().join("project");
    std::fs::create_dir_all(&folder).unwrap();

    let planned = invoke(&rig, "add_scaffold_prepare", scaffold_args(&folder, 40)).unwrap();
    let op_id = planned["plan"]["view"]["opId"].as_u64().unwrap();
    assert_eq!(invoke(&rig, "lock_now", json!({})).unwrap()["locked"], true);

    // While locked, the execute is the gate's own refusal: the local surface
    // is unlocked-only, so a stale consent cannot even be dispatched.
    let refused = invoke(
        &rig,
        "op_execute",
        json!({ "opId": op_id, "onEvent": "__CHANNEL__:10" }),
    );
    assert_eq!(code(&refused), Some(errors::LOCKED), "{refused:?}");
    assert!(
        !folder.join("apprafter").exists(),
        "a locked-away plan writes nothing"
    );

    // Unlocked again, the pre-lock id is gone: the lock's own transition
    // dropped the held plan, and no late dispatch can resurrect it.
    assert_eq!(invoke(&rig, "unlock", json!({})).unwrap()["locked"], false);
    let dropped = invoke(
        &rig,
        "op_execute",
        json!({ "opId": op_id, "onEvent": "__CHANNEL__:11" }),
    );
    assert_eq!(code(&dropped), Some(errors::PLAN_NOT_FOUND), "{dropped:?}");
    assert!(
        !folder.join("apprafter").exists(),
        "no late dispatch after the drop writes anything"
    );
}

/// The typed refusals, each decided before any plan exists and nothing
/// touched: a slug the suggestions do not carry is `unknown_runtime` naming
/// the supported slugs; an existing manifest is `manifest_exists` left
/// byte-identical; a missing folder is `project_missing` — a typed refusal,
/// never an empty success standing in for one.
#[test]
fn the_local_prepare_refuses_typed_and_touches_nothing() {
    let rig = rig_live_reads(lock_off());
    let root = tempfile::tempdir().unwrap();

    // The slug is not one the suggestions carry.
    let folder = root.path().join("slug");
    std::fs::create_dir_all(&folder).unwrap();
    let mut ask = scaffold_args(&folder, 41);
    ask["args"]["runtimeSlug"] = json!("makefiles");
    let refused = invoke(&rig, "add_scaffold_prepare", ask).unwrap();
    assert_eq!(refused["scaffold"], json!("refused"), "{refused}");
    assert_eq!(refused["why"]["why"], json!("unknown_runtime"), "{refused}");
    assert_eq!(refused["why"]["slug"], json!("makefiles"));
    assert!(
        refused["why"]["supported"]
            .as_array()
            .unwrap()
            .contains(&json!("bun")),
        "{refused}"
    );
    assert!(!folder.join("apprafter").exists());

    // The manifest is already there: refused by name, byte-identical.
    let folder = root.path().join("existing");
    let existing = folder.join("apprafter");
    std::fs::create_dir_all(&existing).unwrap();
    std::fs::write(existing.join("Application.cue"), "keep me\n").unwrap();
    let refused = invoke(&rig, "add_scaffold_prepare", scaffold_args(&folder, 42)).unwrap();
    assert_eq!(refused["scaffold"], json!("refused"), "{refused}");
    assert_eq!(refused["why"]["why"], json!("manifest_exists"), "{refused}");
    assert_eq!(
        refused["why"]["path"],
        json!(existing.join("Application.cue").display().to_string())
    );
    assert_eq!(
        std::fs::read_to_string(existing.join("Application.cue")).unwrap(),
        "keep me\n",
        "nothing replaced"
    );

    // The folder is missing: a typed refusal by name, never a success.
    let ghost = root.path().join("ghost");
    let refused = invoke(&rig, "add_scaffold_prepare", scaffold_args(&ghost, 43)).unwrap();
    assert_eq!(refused["scaffold"], json!("refused"), "{refused}");
    assert_eq!(refused["why"]["why"], json!("project_missing"), "{refused}");
    assert_eq!(refused["why"]["path"], json!(ghost.display().to_string()));

    // The whole time, no plan was registered for any refusal.
    assert_eq!(
        invoke(&rig, "op_list", json!({})).unwrap(),
        json!([]),
        "a refusal registers nothing"
    );
}

/// A nonexistent or unreadable selected folder is refused by name — the
/// core's own `apprafter::io::error`, a typed rejection — never the blank
/// fallback standing in for a folder that cannot be read. A real, readable
/// directory that holds nothing is the only thing that answers blank.
#[test]
fn a_missing_or_unreadable_folder_is_refused_distinctly_from_a_blank_one() {
    let rig = rig_live_reads(lock_off());
    let root = tempfile::tempdir().unwrap();
    // Nonexistent: the OS's own not-found, typed.
    let ghost = root.path().join("ghost");
    let reply = invoke(
        &rig,
        "add_scaffold_suggest",
        json!({ "folder": ghost.display().to_string(), "readId": 46 }),
    );
    match reply {
        Err(Value::Object(error)) => {
            assert_eq!(error["code"], json!("apprafter::io::error"), "{error:?}");
        }
        other => panic!("a missing folder answered suggestions: {other:?}"),
    }
    // Unreadable as a folder: a FILE where a folder was chosen.
    let file = root.path().join("a-file");
    std::fs::write(&file, b"not a folder\n").unwrap();
    let reply = invoke(
        &rig,
        "add_scaffold_suggest",
        json!({ "folder": file.display().to_string(), "readId": 47 }),
    );
    match reply {
        Err(Value::Object(error)) => {
            assert_eq!(error["code"], json!("apprafter::io::error"), "{error:?}");
            assert!(
                error["message"]
                    .as_str()
                    .is_some_and(|m| m.contains("not a directory")),
                "{error:?}"
            );
        }
        other => panic!("a file answered suggestions: {other:?}"),
    }
    // A real, readable, EMPTY directory: the blank fallback — a genuine
    // answer, distinct from both refusals above.
    let empty = root.path().join("empty");
    std::fs::create_dir_all(&empty).unwrap();
    let answer = invoke(
        &rig,
        "add_scaffold_suggest",
        json!({ "folder": empty.display().to_string(), "readId": 48 }),
    )
    .unwrap();
    assert_eq!(
        answer["detected"],
        json!([{ "runtime": "blank", "confidence": "fallback", "marker": null }]),
        "{answer}"
    );
}

// The STANDALONE scaffold (WI-1134) through the real ACL: the explicitly
// chosen folder, the CLOSED Create/Replace intent, and the typed answers over
// an owned folder — the held preview writes, removes and cleans nothing until
// the page's own op_execute runs it once, a decline, a lock or a spent id
// never touches anything, a stale replacement or a stale legacy tree is the
// typed refusal that preserves what it found, and every refusal is decided
// before any plan exists. The desktop twin of `apprafter app scaffold`,
// separate from the Add wizard's LOCAL Generate surface above: that surface's
// commands and plans never move here, and this door gains nothing from them.

/// The standalone choice shape the prepare runs with: `intent` rides beside
/// the bun preset over `folder`, owned by the page's `readId`.
fn standalone_args(folder: &std::path::Path, read_id: i64, intent: &str) -> Value {
    json!({
        "args": {
            "folder": folder.display().to_string(),
            "intent": intent,
            "runtimeSlug": "bun",
            "name": "demo",
            "namespace": "demo-ns",
            "needs": ["pg"],
        },
        "readId": read_id,
    })
}

/// THE real standalone prepare (WI-1134), Create intent, on an empty owned
/// folder: the typed `ready` answer — the held preview the page confirms
/// ONCE — names the exact destination and the exact bytes, and a create's
/// review carries neither a replacement nor a legacy module. The plan is
/// Bounded with no target and no gesture, and NOTHING exists before consent.
#[test]
fn the_standalone_create_holds_the_reviewed_preview_and_writes_nothing() {
    let rig = rig_live_reads(lock_off());
    let root = tempfile::tempdir().unwrap();
    let folder = root.path().join("project");
    std::fs::create_dir_all(&folder).unwrap();

    let reply = invoke(
        &rig,
        "scaffold_prepare",
        standalone_args(&folder, 50, "create"),
    );
    let Ok(planned) = reply else {
        panic!("the prepare refused a well-formed ask: {reply:?}");
    };
    assert_eq!(planned["standalone"], json!("ready"), "{planned}");
    let review = &planned["plan"]["review"];
    let destination = folder.join("apprafter").join("Application.cue");
    assert_eq!(
        review["project"],
        json!(folder.display().to_string()),
        "{planned}"
    );
    assert_eq!(
        review["destination"],
        json!(destination.display().to_string())
    );
    assert_eq!(review["runtimeSlug"], json!("bun"));
    assert_eq!(review["name"], json!("demo"));
    assert_eq!(review["namespace"], json!("demo-ns"));
    assert_eq!(review["needs"], json!(["pg"]));
    assert_eq!(review["gitignore"], json!({ "gitignore": "absent" }));
    assert!(
        review.get("replaces").is_none() && review.get("legacyModule").is_none(),
        "a create's review carries no replacement and no legacy module: {planned}"
    );
    let content = review["content"].as_str().unwrap();
    assert!(
        content.contains("demo") && content.contains("demo-ns") && content.contains("3000"),
        "{content}"
    );
    let view = &planned["plan"]["view"];
    assert_eq!(view["class"], json!("bounded"), "{planned}");
    assert_eq!(view["target"], Value::Null, "no cluster anywhere");
    assert_eq!(view["gesture"], json!("none"));
    assert_eq!(
        view["title"],
        json!("Generate the standalone manifest of demo")
    );
    assert_eq!(view["changes"][0]["kind"], json!("LocalManifest"));
    assert_eq!(view["changes"][0]["action"], json!("create"));
    assert_eq!(
        view["changes"][0]["object"],
        json!(destination.display().to_string())
    );
    assert_eq!(view["changes"][1]["kind"], json!("Gitignore"));
    assert!(
        !folder.join("apprafter").exists(),
        "no file before consent: the answer is a preview, not a write"
    );
    assert_eq!(
        invoke(&rig, "op_list", json!({})).unwrap(),
        json!([]),
        "a held plan is not a started operation"
    );
}

/// The held standalone id is the ONLY way a byte is written or a reviewed
/// entry is removed: `op_execute` runs it ONCE — the manifest lands
/// byte-for-byte the review showed, the reviewed legacy vendored module is
/// gone whole, the finished outcome carries the typed `done` with the
/// manifest receipt, the cleanup receipt and the actual gitignore effect —
/// and the spent id refuses a second dispatch, writing nothing more.
#[test]
fn the_standalone_held_generate_runs_once_through_op_execute_and_reports_every_effect() {
    let rig = rig_live_reads(lock_off());
    let root = tempfile::tempdir().unwrap();
    let folder = root.path().join("project");
    std::fs::create_dir_all(&folder).unwrap();
    let cue_mod = folder.join("apprafter").join("cue.mod");
    std::fs::create_dir_all(&cue_mod).unwrap();
    std::fs::write(cue_mod.join("pkg.cue"), "package apprafter\n").unwrap();

    let planned = invoke(
        &rig,
        "scaffold_prepare",
        standalone_args(&folder, 51, "create"),
    )
    .unwrap();
    assert_eq!(
        planned["plan"]["review"]["legacyModule"],
        json!({ "paths": ["apprafter/cue.mod", "apprafter/cue.mod/pkg.cue"] }),
        "{planned}"
    );
    let view = &planned["plan"]["view"];
    assert_eq!(view["changes"][0]["kind"], json!("LocalManifest"));
    assert_eq!(view["changes"][1]["kind"], json!("LegacyModule"));
    assert_eq!(view["changes"][1]["action"], json!("delete"));
    assert_eq!(view["changes"][2]["kind"], json!("Gitignore"));
    let op_id = view["opId"].as_u64().expect("the held OpId");
    let content = planned["plan"]["review"]["content"]
        .as_str()
        .unwrap()
        .to_string();

    let reply = invoke(
        &rig,
        "op_execute",
        json!({ "opId": op_id, "onEvent": "__CHANNEL__:12" }),
    );
    assert!(reply.is_ok(), "the execute refused a held plan: {reply:?}");
    let events = follow_to_end(&rig, OpId(op_id));
    match events.last() {
        Some(OpEvent::Finished {
            outcome: Outcome::Completed { result },
        }) => {
            assert_eq!(result["generate"], json!("done"), "{result}");
            assert_eq!(
                result["outcome"]["manifest"],
                json!({
                    "manifest": "created",
                    "path": folder.join("apprafter").join("Application.cue").display().to_string(),
                    "content": content,
                }),
                "the verified manifest receipt is the reviewed bytes"
            );
            assert_eq!(
                result["outcome"]["cleanup"],
                json!({
                    "cleanup": "removed",
                    "removed": ["apprafter/cue.mod/pkg.cue", "apprafter/cue.mod"],
                }),
                "the cleanup receipt is the truth, deepest first: {result}"
            );
            assert_eq!(
                result["outcome"]["gitignore"],
                json!({ "gitignore": "absent" })
            );
        }
        other => panic!("the held generate did not end done: {other:?}"),
    }
    let written =
        std::fs::read_to_string(folder.join("apprafter").join("Application.cue")).unwrap();
    assert_eq!(written, content, "the disk holds the reviewed bytes");
    assert!(!cue_mod.exists(), "the reviewed legacy module is gone");

    // Once: the id is spent, and no second dispatch can write or remove again.
    let again = invoke(
        &rig,
        "op_execute",
        json!({ "opId": op_id, "onEvent": "__CHANNEL__:13" }),
    );
    assert_eq!(code(&again), Some(errors::PLAN_NOT_FOUND), "{again:?}");
    assert_eq!(
        std::fs::read_to_string(folder.join("apprafter").join("Application.cue")).unwrap(),
        content,
        "the second dispatch wrote nothing"
    );
}

/// The REPLACE intent reviews the standing manifest (its exact path and size,
/// never its bytes) and the confirmed execute swaps it once; a replacement
/// whose reviewed file changed after the review is the typed refusal that
/// preserves the changed file — a replacement the review never saw never
/// happens.
#[test]
fn the_standalone_replace_lands_once_and_a_stale_replacement_refuses_preserving_the_file() {
    let rig = rig_live_reads(lock_off());
    let root = tempfile::tempdir().unwrap();
    let folder = root.path().join("project");
    let existing = folder.join("apprafter").join("Application.cue");
    std::fs::create_dir_all(existing.parent().unwrap()).unwrap();
    std::fs::write(&existing, "old bytes\n").unwrap();

    let planned = invoke(
        &rig,
        "scaffold_prepare",
        standalone_args(&folder, 52, "replace"),
    )
    .unwrap();
    assert_eq!(planned["standalone"], json!("ready"), "{planned}");
    assert_eq!(
        planned["plan"]["review"]["replaces"],
        json!({
            "path": existing.display().to_string(),
            "sizeBytes": 10,
        }),
        "{planned}"
    );
    assert_eq!(
        planned["plan"]["view"]["changes"][0]["action"],
        json!("replace"),
        "{planned}"
    );
    assert_eq!(
        std::fs::read_to_string(&existing).unwrap(),
        "old bytes\n",
        "the review is a preview, not a write"
    );

    let op_id = planned["plan"]["view"]["opId"].as_u64().unwrap();
    let content = planned["plan"]["review"]["content"]
        .as_str()
        .unwrap()
        .to_string();
    invoke(
        &rig,
        "op_execute",
        json!({ "opId": op_id, "onEvent": "__CHANNEL__:14" }),
    )
    .expect("the execute starts");
    let events = follow_to_end(&rig, OpId(op_id));
    match events.last() {
        Some(OpEvent::Finished {
            outcome: Outcome::Completed { result },
        }) => {
            assert_eq!(result["generate"], json!("done"), "{result}");
            assert_eq!(
                result["outcome"]["manifest"]["manifest"],
                json!("replaced"),
                "{result}"
            );
            assert_eq!(result["outcome"]["cleanup"], json!({ "cleanup": "absent" }));
        }
        other => panic!("the held replace did not end done: {other:?}"),
    }
    assert_eq!(
        std::fs::read_to_string(&existing).unwrap(),
        content,
        "the disk holds the reviewed new bytes"
    );

    // A stale replacement: a NEW review, then the file edited before the run.
    let planned = invoke(
        &rig,
        "scaffold_prepare",
        standalone_args(&folder, 53, "replace"),
    )
    .unwrap();
    let op_id = planned["plan"]["view"]["opId"].as_u64().unwrap();
    std::fs::write(&existing, "edited after the review\n").unwrap();
    invoke(
        &rig,
        "op_execute",
        json!({ "opId": op_id, "onEvent": "__CHANNEL__:15" }),
    )
    .expect("the execute starts");
    let events = follow_to_end(&rig, OpId(op_id));
    match events.last() {
        Some(OpEvent::Finished {
            outcome: Outcome::Completed { result },
        }) => {
            assert_eq!(result["generate"], json!("refused"), "{result}");
            assert_eq!(
                result["why"]["why"],
                json!("replacement_changed"),
                "{result}"
            );
        }
        other => panic!("the stale replace did not end refused: {other:?}"),
    }
    assert_eq!(
        std::fs::read_to_string(&existing).unwrap(),
        "edited after the review\n",
        "the changed file is preserved exactly"
    );
}

/// A legacy tree that changed after the review refuses before any effect:
/// nothing is written and no reviewed entry is removed — only the reviewed
/// set may ever be touched, and this is not it.
#[test]
fn a_stale_standalone_legacy_tree_refuses_before_any_effect_and_removes_nothing() {
    let rig = rig_live_reads(lock_off());
    let root = tempfile::tempdir().unwrap();
    let folder = root.path().join("project");
    let cue_mod = folder.join("apprafter").join("cue.mod");
    std::fs::create_dir_all(&cue_mod).unwrap();
    let nested = cue_mod.join("pkg.cue");
    std::fs::write(&nested, "package apprafter\n").unwrap();

    let planned = invoke(
        &rig,
        "scaffold_prepare",
        standalone_args(&folder, 54, "create"),
    )
    .unwrap();
    let op_id = planned["plan"]["view"]["opId"].as_u64().unwrap();
    std::fs::write(&nested, "edited after the review\n").unwrap();

    invoke(
        &rig,
        "op_execute",
        json!({ "opId": op_id, "onEvent": "__CHANNEL__:16" }),
    )
    .expect("the execute starts");
    let events = follow_to_end(&rig, OpId(op_id));
    match events.last() {
        Some(OpEvent::Finished {
            outcome: Outcome::Completed { result },
        }) => {
            assert_eq!(result["generate"], json!("refused"), "{result}");
            assert_eq!(
                result["why"]["why"],
                json!("legacy_module_changed"),
                "{result}"
            );
        }
        other => panic!("the stale legacy generate did not end refused: {other:?}"),
    }
    assert!(nested.exists() && cue_mod.exists(), "nothing was removed");
    assert!(
        !folder.join("apprafter").join("Application.cue").exists(),
        "nothing was written either"
    );
}

/// A decline (op_cancel) makes the held standalone plan unrunnable: the
/// execute refuses its id, and the folder — manifest and legacy tree — was
/// never touched.
#[test]
fn a_declined_standalone_generate_touches_nothing_and_the_id_refuses() {
    let rig = rig_live_reads(lock_off());
    let root = tempfile::tempdir().unwrap();
    let folder = root.path().join("project");
    std::fs::create_dir_all(&folder).unwrap();
    let cue_mod = folder.join("apprafter").join("cue.mod");
    std::fs::create_dir_all(&cue_mod).unwrap();
    std::fs::write(cue_mod.join("pkg.cue"), "keep\n").unwrap();

    let planned = invoke(
        &rig,
        "scaffold_prepare",
        standalone_args(&folder, 55, "create"),
    )
    .unwrap();
    let op_id = planned["plan"]["view"]["opId"].as_u64().unwrap();

    assert_eq!(
        invoke(&rig, "op_cancel", json!({ "opId": op_id })),
        Ok(Value::Null)
    );
    let spent = invoke(
        &rig,
        "op_execute",
        json!({ "opId": op_id, "onEvent": "__CHANNEL__:17" }),
    );
    assert_eq!(code(&spent), Some(errors::PLAN_NOT_FOUND), "{spent:?}");
    assert!(
        !folder.join("apprafter").join("Application.cue").exists(),
        "a decline writes nothing"
    );
    assert_eq!(
        std::fs::read_to_string(cue_mod.join("pkg.cue")).unwrap(),
        "keep\n",
        "a decline removes nothing"
    );
    assert_eq!(
        invoke(&rig, "op_list", json!({})).unwrap(),
        json!([]),
        "the declined plan left no operation behind"
    );
}

/// The typed refusals, each decided before any plan exists and nothing
/// touched: a slug the suggestions do not carry; an existing manifest against
/// the CREATE intent; nothing standing against the REPLACE intent; a missing
/// folder. No plan is registered for any of them.
#[test]
fn the_standalone_prepare_refuses_typed_and_touches_nothing() {
    let rig = rig_live_reads(lock_off());
    let root = tempfile::tempdir().unwrap();

    // The slug is not one the suggestions carry.
    let folder = root.path().join("slug");
    std::fs::create_dir_all(&folder).unwrap();
    let mut ask = standalone_args(&folder, 56, "create");
    ask["args"]["runtimeSlug"] = json!("makefiles");
    let refused = invoke(&rig, "scaffold_prepare", ask).unwrap();
    assert_eq!(refused["standalone"], json!("refused"), "{refused}");
    assert_eq!(refused["why"]["why"], json!("unknown_runtime"), "{refused}");
    assert_eq!(refused["why"]["slug"], json!("makefiles"));
    assert!(
        refused["why"]["supported"]
            .as_array()
            .unwrap()
            .contains(&json!("bun")),
        "{refused}"
    );
    assert!(!folder.join("apprafter").exists());

    // An existing manifest: the CREATE intent refuses it by name,
    // byte-identical — the intent never silently becomes a replace.
    let folder = root.path().join("existing");
    let existing = folder.join("apprafter");
    std::fs::create_dir_all(&existing).unwrap();
    std::fs::write(existing.join("Application.cue"), "keep me\n").unwrap();
    let refused = invoke(
        &rig,
        "scaffold_prepare",
        standalone_args(&folder, 57, "create"),
    )
    .unwrap();
    assert_eq!(refused["standalone"], json!("refused"), "{refused}");
    assert_eq!(refused["why"]["why"], json!("manifest_exists"), "{refused}");
    assert_eq!(
        refused["why"]["path"],
        json!(existing.join("Application.cue").display().to_string())
    );
    assert_eq!(
        std::fs::read_to_string(existing.join("Application.cue")).unwrap(),
        "keep me\n",
        "nothing replaced"
    );

    // Nothing standing: the REPLACE intent refuses too — it never silently
    // becomes a create.
    let folder = root.path().join("nothing-there");
    std::fs::create_dir_all(&folder).unwrap();
    let refused = invoke(
        &rig,
        "scaffold_prepare",
        standalone_args(&folder, 58, "replace"),
    )
    .unwrap();
    assert_eq!(
        refused["why"]["why"],
        json!("nothing_to_replace"),
        "{refused}"
    );
    assert!(!folder.join("apprafter").exists());

    // The folder is missing: a typed refusal by name, never a success.
    let ghost = root.path().join("ghost");
    let refused = invoke(
        &rig,
        "scaffold_prepare",
        standalone_args(&ghost, 59, "create"),
    )
    .unwrap();
    assert_eq!(refused["why"]["why"], json!("project_missing"), "{refused}");
    assert_eq!(refused["why"]["path"], json!(ghost.display().to_string()));

    // The whole time, no plan was registered for any refusal.
    assert_eq!(
        invoke(&rig, "op_list", json!({})).unwrap(),
        json!([]),
        "a refusal registers nothing"
    );
}

/// A relative folder is refused by name through the real ACL, before anything
/// is read, and owns nothing — never resolved against the app's working
/// directory.
#[test]
fn a_relative_standalone_folder_is_refused_by_name_and_owns_nothing() {
    let rig = rig_live_reads(lock_off());
    match invoke(
        &rig,
        "scaffold_prepare",
        json!({
            "args": {
                "folder": "Cargo.toml", "intent": "create", "runtimeSlug": "bun",
                "name": "demo", "namespace": "demo-ns", "needs": ["pg"],
            },
            "readId": 60,
        }),
    ) {
        Err(Value::Object(error)) => {
            assert_eq!(error["code"], json!(errors::RELATIVE_PATH), "{error:?}");
            assert_eq!(error["fields"]["path"], json!("Cargo.toml"), "{error:?}");
        }
        other => panic!("scaffold_prepare answered a relative folder: {other:?}"),
    }
    assert_eq!(
        invoke(&rig, "op_list", json!({})).unwrap(),
        json!([]),
        "a refused ask registered nothing"
    );
}

/// A locked app refuses the standalone door before any body runs: the
/// command is not on the locked allowlist, and the gate answers the lock's
/// own refusal — no review of a folder into a closed world, no held plan
/// behind a lock.
#[test]
fn a_locked_app_refuses_the_standalone_prepare_before_anything_runs() {
    let rig = rig(Settings::default());
    assert_eq!(
        invoke(&rig, "lock_status", json!({})).unwrap()["locked"],
        true
    );
    match invoke(
        &rig,
        "scaffold_prepare",
        standalone_args(std::path::Path::new("/nowhere/real"), 61, "create"),
    ) {
        Err(Value::Object(error)) => {
            assert_eq!(error["code"], json!(errors::LOCKED), "{error:?}");
        }
        other => panic!("scaffold_prepare answered a locked app: {other:?}"),
    }
}

/// A foreign webview's invoke is refused by the ACL itself — the capability
/// authorizes exactly the MAIN window — before the gate, before the body,
/// with no answer, no review and no held plan.
#[test]
fn the_standalone_prepare_is_refused_from_a_foreign_webview_before_the_gate() {
    let rig = rig(lock_off());
    let foreign = WebviewWindowBuilder::new(&rig._app, "other", WebviewUrl::default())
        .build()
        .unwrap();
    match invoke_on(
        &foreign,
        "scaffold_prepare",
        standalone_args(std::path::Path::new("/nowhere/real"), 62, "create"),
    ) {
        Err(Value::String(error)) => {
            assert!(
                error.contains("not allowed on window") && error.contains("\"other\""),
                "{error}"
            );
            assert!(
                error.contains("allow-scaffold-prepare"),
                "the refusal is its own capability: {error}"
            );
        }
        other => panic!("scaffold_prepare answered a foreign webview: {other:?}"),
    }
    assert_eq!(
        invoke(&rig, "op_list", json!({})).unwrap(),
        json!([]),
        "the foreign window held nothing"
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
        !rig.shell.settings.notice_permission_introduction_offered(),
        "a fresh installation is unclaimed"
    );
    let reply = invoke(&rig, "notice_permission_introduction_take", json!({}));
    assert_eq!(reply, Ok(json!({ "showIntroduction": false })), "{reply:?}");
    assert!(
        !rig.shell.settings.notice_permission_introduction_offered(),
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
        !rig.shell.settings.notice_permission_introduction_offered(),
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

#[test]
fn a_locked_app_refuses_networking_commands_before_anything_runs() {
    let rig = rig(Settings::default());
    for (cmd, args) in [
        ("network_ip", json!({ "target": "prod", "readId": 1 })),
        (
            "network_domains_list",
            json!({ "target": "prod", "readId": 2 }),
        ),
        (
            "network_egress_show",
            json!({ "target": "prod", "readId": 3 }),
        ),
        (
            "op_start_domain_add_prepare",
            json!({ "args": { "target": "prod", "domain": "apps.example.com", "cert": "cf-tls" } }),
        ),
        (
            "op_start_domain_remove_prepare",
            json!({ "args": { "target": "prod", "domain": "apps.example.com", "force": false } }),
        ),
        (
            "op_start_cert_import_prepare",
            json!({ "args": { "target": "prod", "name": "cf-tls", "namespace": "apprafter-system", "replace": false }, "certPem": "CRT", "keyPem": "KEY" }),
        ),
        (
            "op_start_firewall_toggle_prepare",
            json!({ "args": { "target": "prod", "enable": true } }),
        ),
        (
            "op_start_egress_set_prepare",
            json!({ "args": { "target": "prod", "profile": "strict" } }),
        ),
    ] {
        match invoke(&rig, cmd, args) {
            Err(Value::Object(error)) => assert_eq!(error["code"], json!(errors::LOCKED), "{cmd}"),
            other => panic!("locked {cmd} did not refuse: {other:?}"),
        }
    }
}

#[test]
fn malformed_networking_prepare_invocations_fail_parse_and_start_nothing() {
    let rig = rig_live_reads(lock_off());
    for (cmd, args) in [
        (
            "op_start_domain_add_prepare",
            json!({ "args": { "target": "prod", "domain": "apps.example.com", "cert": "cf-tls", "unknownField": "spoof" } }),
        ),
        (
            "op_start_domain_remove_prepare",
            json!({ "args": { "target": "prod", "domain": "apps.example.com" } }),
        ),
        (
            "op_start_cert_import_prepare",
            json!({ "args": { "target": "prod", "name": "cf-tls", "namespace": "apprafter-system", "replace": false, "keyPem": "leak" }, "certPem": "CRT", "keyPem": "KEY" }),
        ),
        (
            "op_start_firewall_toggle_prepare",
            json!({ "args": { "target": "prod", "enable": true, "ips": [] } }),
        ),
        (
            "op_start_egress_set_prepare",
            json!({ "args": { "target": "prod", "profile": "invalid" } }),
        ),
    ] {
        assert!(
            matches!(invoke(&rig, cmd, args.clone()), Err(Value::String(_))),
            "malformed {cmd} should fail parse: {args}"
        );
    }
    assert_eq!(invoke(&rig, "op_list", json!({})).unwrap(), json!([]));
}

#[test]
fn networking_commands_are_refused_from_a_foreign_webview() {
    let rig = rig(lock_off());
    let foreign = WebviewWindowBuilder::new(&rig._app, "other", WebviewUrl::default())
        .build()
        .unwrap();
    for (cmd, args, cap) in [
        (
            "network_ip",
            json!({ "target": "prod", "readId": 10 }),
            "allow-network-ip",
        ),
        (
            "network_domains_list",
            json!({ "target": "prod", "readId": 11 }),
            "allow-network-domains-list",
        ),
        (
            "network_egress_show",
            json!({ "target": "prod", "readId": 12 }),
            "allow-network-egress-show",
        ),
        (
            "op_start_domain_add_prepare",
            json!({ "args": { "target": "prod", "domain": "apps.example.com", "cert": "cf-tls" } }),
            "allow-op-start-domain-add-prepare",
        ),
        (
            "op_start_domain_remove_prepare",
            json!({ "args": { "target": "prod", "domain": "apps.example.com", "force": false } }),
            "allow-op-start-domain-remove-prepare",
        ),
        (
            "op_start_cert_import_prepare",
            json!({ "args": { "target": "prod", "name": "cf-tls", "namespace": "apprafter-system", "replace": false }, "certPem": "CRT", "keyPem": "KEY" }),
            "allow-op-start-cert-import-prepare",
        ),
        (
            "op_start_firewall_toggle_prepare",
            json!({ "args": { "target": "prod", "enable": true } }),
            "allow-op-start-firewall-toggle-prepare",
        ),
        (
            "op_start_egress_set_prepare",
            json!({ "args": { "target": "prod", "profile": "strict" } }),
            "allow-op-start-egress-set-prepare",
        ),
    ] {
        match invoke_on(&foreign, cmd, args) {
            Err(Value::String(error)) => {
                assert!(
                    error.contains("not allowed on window") && error.contains(cap),
                    "{cmd}: {error}"
                );
            }
            other => panic!("foreign {cmd} answered: {other:?}"),
        }
    }
}

#[test]
fn a_locked_app_refuses_platform_commands_before_anything_runs() {
    let rig = rig(Settings::default());
    for (cmd, args) in [
        (
            "op_start_platform_recheck",
            json!({ "args": { "target": "prod" } }),
        ),
        (
            "op_start_platform_upgrade_prepare",
            json!({ "args": { "target": "prod", "to": null, "cached": false } }),
        ),
        (
            "op_start_platform_freeze_prepare",
            json!({ "args": { "target": "prod", "component": "cilium", "version": null } }),
        ),
        (
            "op_start_platform_unfreeze_prepare",
            json!({ "args": { "target": "prod", "component": "cilium" } }),
        ),
        (
            "op_start_platform_rescue_prepare",
            json!({ "args": { "target": "prod" } }),
        ),
        (
            "op_start_platform_autoscale_set_prepare",
            json!({ "args": { "target": "prod", "mode": "up-only" } }),
        ),
        (
            "op_start_platform_env_set_prepare",
            json!({ "args": { "target": "prod", "env": "staging" } }),
        ),
    ] {
        match invoke(&rig, cmd, args) {
            Err(Value::Object(error)) => assert_eq!(error["code"], json!(errors::LOCKED), "{cmd}"),
            other => panic!("locked {cmd} did not refuse: {other:?}"),
        }
    }
}

#[test]
fn malformed_platform_invocations_fail_parse_and_start_nothing() {
    let rig = rig_live_reads(lock_off());
    for (cmd, args) in [
        (
            "op_start_platform_recheck",
            json!({ "args": { "target": "prod", "force": true } }),
        ),
        (
            "op_start_platform_upgrade_prepare",
            json!({ "args": { "target": "prod", "to": null, "cached": false, "yes": true } }),
        ),
        (
            "op_start_platform_freeze_prepare",
            json!({ "args": { "target": "prod", "component": "cilium", "version": 123 } }),
        ),
        (
            "op_start_platform_unfreeze_prepare",
            json!({ "args": { "target": "prod", "component": "cilium", "extra": 1 } }),
        ),
        (
            "op_start_platform_rescue_prepare",
            json!({ "args": { "target": "prod", "skipCilium": true } }),
        ),
        (
            "op_start_platform_autoscale_set_prepare",
            json!({ "args": { "target": "prod", "mode": "bogus" } }),
        ),
        (
            "op_start_platform_env_set_prepare",
            json!({ "args": { "target": "prod", "env": "staging", "extra": true } }),
        ),
    ] {
        assert!(
            matches!(invoke(&rig, cmd, args.clone()), Err(Value::String(_))),
            "malformed {cmd} should fail parse: {args}"
        );
    }
    assert_eq!(invoke(&rig, "op_list", json!({})).unwrap(), json!([]));
}

#[test]
fn platform_commands_are_refused_from_a_foreign_webview() {
    let rig = rig(lock_off());
    let foreign = WebviewWindowBuilder::new(&rig._app, "other", WebviewUrl::default())
        .build()
        .unwrap();
    for (cmd, args, cap) in [
        (
            "op_start_platform_recheck",
            json!({ "args": { "target": "prod" } }),
            "allow-op-start-platform-recheck",
        ),
        (
            "op_start_platform_upgrade_prepare",
            json!({ "args": { "target": "prod", "to": null, "cached": false } }),
            "allow-op-start-platform-upgrade-prepare",
        ),
        (
            "op_start_platform_freeze_prepare",
            json!({ "args": { "target": "prod", "component": "cilium", "version": null } }),
            "allow-op-start-platform-freeze-prepare",
        ),
        (
            "op_start_platform_unfreeze_prepare",
            json!({ "args": { "target": "prod", "component": "cilium" } }),
            "allow-op-start-platform-unfreeze-prepare",
        ),
        (
            "op_start_platform_rescue_prepare",
            json!({ "args": { "target": "prod" } }),
            "allow-op-start-platform-rescue-prepare",
        ),
        (
            "op_start_platform_autoscale_set_prepare",
            json!({ "args": { "target": "prod", "mode": "up-only" } }),
            "allow-op-start-platform-autoscale-set-prepare",
        ),
        (
            "op_start_platform_env_set_prepare",
            json!({ "args": { "target": "prod", "env": "staging" } }),
            "allow-op-start-platform-env-set-prepare",
        ),
    ] {
        match invoke_on(&foreign, cmd, args) {
            Err(Value::String(error)) => {
                assert!(
                    error.contains("not allowed on window") && error.contains(cap),
                    "{cmd}: {error}"
                );
            }
            other => panic!("foreign {cmd} answered: {other:?}"),
        }
    }
}

#[test]
fn a_locked_app_refuses_backup_commands_before_anything_runs() {
    let rig = rig(Settings::default());
    for (cmd, args) in [
        ("backup_status", json!({ "target": "prod", "readId": 1 })),
        (
            "op_start_backup_list",
            json!({ "args": { "target": "prod", "source": { "kind": "cluster" }, "details": false, "allClusters": false }, "creds": null }),
        ),
        (
            "op_start_backup_show",
            json!({ "args": { "target": "prod", "source": { "kind": "cluster" }, "snapshot": null }, "creds": null }),
        ),
        (
            "op_start_backup_enable_prepare",
            json!({ "args": {
                "target": "prod", "bucket": "b", "endpoint": "https://s3.example",
                "prefix": null, "credentialName": null, "clusterName": null,
                "at": "03:00", "check": "06:00", "timezone": "UTC",
                "keepDaily": 7, "keepWeekly": 4, "keepMonthly": 6,
                "enforce": null, "stagingMode": null, "failureWebhook": null,
                "iHaveSavedCredentials": false, "runInitialBackup": false
            }, "creds": null }),
        ),
        (
            "op_start_backup_disable_prepare",
            json!({ "args": { "target": "prod" } }),
        ),
        (
            "op_start_backup_set_prepare",
            json!({ "args": { "target": "prod", "key": "keep-daily", "value": "14" } }),
        ),
        (
            "op_start_backup_run_prepare",
            json!({ "args": { "target": "prod", "wait": false, "timeoutMinutes": null } }),
        ),
        (
            "op_start_backup_create_prepare",
            json!({ "args": { "target": "prod", "namespaces": [], "select": false, "repo": null, "stagingMode": "sequential" }, "creds": null }),
        ),
        (
            "op_start_backup_export_prepare",
            json!({ "args": { "target": "prod", "namespaces": [], "select": false, "outDir": null } }),
        ),
        (
            "op_start_backup_check_prepare",
            json!({ "args": { "target": "prod", "source": { "kind": "cluster" }, "readData": false }, "creds": null }),
        ),
        (
            "op_start_backup_unlock_prepare",
            json!({ "args": { "target": "prod", "source": { "kind": "cluster" } }, "creds": null }),
        ),
        (
            "op_start_backup_prune_prepare",
            json!({ "args": {
                "target": "prod", "source": { "kind": "cluster" },
                "keepDaily": 7, "keepWeekly": 4, "keepMonthly": 6,
                "timezone": "UTC", "clusterUidOverride": null
            }, "creds": null }),
        ),
        (
            "op_start_backup_restore_prepare",
            json!({ "args": {
                "target": "prod", "source": { "kind": "cluster" },
                "snapshot": null, "dataOnly": true, "reprovision": false,
                "schedulePolicy": null
            }, "creds": null }),
        ),
    ] {
        match invoke(&rig, cmd, args) {
            Err(Value::Object(error)) => assert_eq!(error["code"], json!(errors::LOCKED), "{cmd}"),
            other => panic!("locked {cmd} did not refuse: {other:?}"),
        }
    }
}

#[test]
fn malformed_backup_invocations_fail_parse_and_start_nothing() {
    let rig = rig_live_reads(lock_off());
    for (cmd, args) in [
        (
            "op_start_backup_list",
            json!({ "args": { "target": "prod", "source": { "kind": "cluster" }, "details": false, "allClusters": false, "extra": 1 }, "creds": null }),
        ),
        (
            "op_start_backup_disable_prepare",
            json!({ "args": { "target": "prod", "force": true } }),
        ),
        (
            "op_start_backup_set_prepare",
            json!({ "args": { "target": "prod", "key": "keep-daily" } }),
        ),
        (
            "op_start_backup_create_prepare",
            json!({ "args": { "target": "prod", "namespaces": [], "select": false, "repo": null, "stagingMode": "bogus" }, "creds": null }),
        ),
        (
            "op_start_backup_restore_prepare",
            json!({ "args": {
                "target": "prod", "source": { "kind": "cluster" },
                "snapshot": null, "dataOnly": true, "reprovision": false,
                "schedulePolicy": "invalid"
            }, "creds": null }),
        ),
    ] {
        assert!(
            matches!(invoke(&rig, cmd, args.clone()), Err(Value::String(_))),
            "malformed {cmd} should fail parse: {args}"
        );
    }
    assert_eq!(invoke(&rig, "op_list", json!({})).unwrap(), json!([]));
}

#[test]
fn backup_commands_are_refused_from_a_foreign_webview() {
    let rig = rig(lock_off());
    let foreign = WebviewWindowBuilder::new(&rig._app, "other", WebviewUrl::default())
        .build()
        .unwrap();
    for (cmd, args, cap) in [
        (
            "backup_status",
            json!({ "target": "prod", "readId": 20 }),
            "allow-backup-status",
        ),
        (
            "op_start_backup_disable_prepare",
            json!({ "args": { "target": "prod" } }),
            "allow-op-start-backup-disable-prepare",
        ),
        (
            "op_start_backup_prune_prepare",
            json!({ "args": {
                "target": "prod", "source": { "kind": "cluster" },
                "keepDaily": null, "keepWeekly": null, "keepMonthly": null,
                "timezone": null, "clusterUidOverride": null
            }, "creds": null }),
            "allow-op-start-backup-prune-prepare",
        ),
        (
            "op_start_backup_restore_prepare",
            json!({ "args": {
                "target": "prod", "source": { "kind": "cluster" },
                "snapshot": null, "dataOnly": false, "reprovision": true,
                "schedulePolicy": null
            }, "creds": null }),
            "allow-op-start-backup-restore-prepare",
        ),
    ] {
        match invoke_on(&foreign, cmd, args) {
            Err(Value::String(error)) => {
                assert!(
                    error.contains("not allowed on window") && error.contains(cap),
                    "{cmd}: {error}"
                );
            }
            other => panic!("foreign {cmd} answered: {other:?}"),
        }
    }
}
