// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! Tests for the Add wizard's selected-project manifest read
//! ([`super::read_selected_manifest`]).
//!
//! Two tiers, mirroring `app_validate`'s suite: the typed SELECTION rules
//! run without `cue` (they are filesystem facts), and the EVALUATION tests
//! exercise the real injected CUE pipeline — unvendored schema, multiple
//! files, claimed env refs — over disposable fixtures. `cue` comes from
//! `CUE_BIN` or PATH (the repo pins v0.17.1, in `nix develop`); when it is
//! genuinely unavailable those tests FAIL LOUDLY, the house rule against
//! silent skips — a green run that never evaluated anything would hide
//! exactly the regression this read exists to prevent.
#![cfg_attr(not(unix), allow(dead_code, unused_imports))]

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use tempfile::TempDir;

use crate::{CancellationToken, Context, PathSource};

use super::{
    read_selected_manifest, read_selected_manifest_with_budget, SelectedManifestRead, UnreadableWhy,
};

// ── fixtures ──────────────────────────────────────────────

/// `CUE_BIN`, else `cue` found on PATH — where the repo's pinned binary
/// lives in `nix develop` and CI.
fn cue_binary() -> PathBuf {
    let from_env = std::env::var("CUE_BIN").ok().filter(|s| !s.is_empty());
    let name = from_env
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("cue"));
    if name.is_absolute() {
        return name;
    }
    if let Some(paths) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&paths) {
            let candidate = dir.join(&name);
            if candidate.is_file() {
                return candidate;
            }
        }
    }
    panic!(
        "`cue` not runnable — the injected CUE evaluation is load-bearing; \
         run under `nix develop` (or point CUE_BIN at the pinned binary). \
         Refusing to silently pass."
    );
}

fn cue_available() -> bool {
    std::process::Command::new(cue_binary())
        .arg("version")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

/// A directory holding `cue` — the exact pinned binary, linked under the
/// name the resolver looks for — as a Context tool search path. Linked, not
/// copied, so the test asserts against the binary it named.
#[cfg(unix)]
fn cue_search_dir(root: &Path) -> (TempDir, PathBuf) {
    let dir = tempfile::tempdir_in(root).expect("scratch for the cue search dir");
    #[cfg(unix)]
    std::os::unix::fs::symlink(cue_binary(), dir.path().join("cue"))
        .expect("link the pinned cue into the search dir");
    let path = dir.path().to_path_buf();
    (dir, path)
}

/// A desktop context whose tool search path is exactly `cue_dir` and whose
/// store, marker and runtime dir all live under `root` — no environment
/// read of any kind.
fn context_with_cue(root: &Path, cue_dir: &Path) -> Context {
    Context::for_desktop(root.to_path_buf(), "http://localhost")
        .with_tool_search_path(cue_dir.as_os_str().to_os_string(), PathSource::Explicit)
}

/// A two-file, unvendored bundle (no `cue.mod` anywhere — post-2.12
/// scaffolds don't vendor) whose `DATABASE_URL` is a bare `claim.pg.url`
/// selector with `needs: pg` declared (2.12 / ADR 0046), environments
/// declared in the SECOND file, namespace in the first. The exact shapes a
/// bare `cue export` cannot evaluate.
fn write_env_bundle(selected: &Path) {
    let app_dir = selected.join("apprafter");
    fs::create_dir_all(&app_dir).unwrap();
    fs::write(
        app_dir.join("Application.cue"),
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
        app_dir.join("environments.cue"),
        r#"package apprafter

landing: spec: environments: {
	dev:  replicas: 1
	prod: replicas: 3
}
"#,
    )
    .unwrap();
}

/// One file, no `spec.environments`, no `metadata.namespace` — the
/// base-only bundle the handoff calls a SUCCESSFUL read with empty facts.
fn write_base_only_bundle(selected: &Path) {
    let app_dir = selected.join("apprafter");
    fs::create_dir_all(&app_dir).unwrap();
    fs::write(
        app_dir.join("Application.cue"),
        r#"package apprafter

import v1alpha1 "apprafter.io/schemas/v1alpha1"

solo: v1alpha1.#Application & {
	metadata: name: "solo"
	spec: base: image: "ghcr.io/acme/solo:1"
}
"#,
    )
    .unwrap();
}

/// Two workloads in one package: `alpha` declares `dev`, `zeta` declares
/// `stage`. The facts must come from `alpha` — the shared picker sorts by
/// `metadata.name`, exactly what the CLI wizard reads.
fn write_two_workload_bundle(selected: &Path) {
    let app_dir = selected.join("apprafter");
    fs::create_dir_all(&app_dir).unwrap();
    fs::write(
        app_dir.join("Application.cue"),
        r#"package apprafter

import v1alpha1 "apprafter.io/schemas/v1alpha1"

alpha: v1alpha1.#Application & {
	metadata: name: "alpha"
	spec: {
		base: image: "ghcr.io/acme/alpha:1"
		environments: dev: replicas: 1
	}
}

zeta: v1alpha1.#Application & {
	metadata: name: "zeta"
	spec: {
		base: image: "ghcr.io/acme/zeta:1"
		environments: stage: replicas: 2
	}
}
"#,
    )
    .unwrap();
}

/// A manifest the evaluation must refuse: a claim ref whose need is never
/// declared, so the generated binding has no row for it.
fn write_broken_bundle(selected: &Path) {
    let app_dir = selected.join("apprafter");
    fs::create_dir_all(&app_dir).unwrap();
    fs::write(
        app_dir.join("Application.cue"),
        r#"package apprafter

import v1alpha1 "apprafter.io/schemas/v1alpha1"

app: v1alpha1.#Application & {
	metadata: {
		name:      "demo"
		namespace: "apprafter"
	}
	spec: base: {
		image: "nginxdemos/hello:plain-text"
		needs: {
			pg: {}
		}
		env: {
			REDIS_URL: claim.redis.url
		}
	}
}
"#,
    )
    .unwrap();
}

/// Every path under `dir`, sorted — the write-detector for the selection.
fn snapshot_tree(dir: &Path) -> Vec<String> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(next) = stack.pop() {
        let Ok(entries) = fs::read_dir(&next) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            out.push(path.strip_prefix(dir).unwrap().display().to_string());
            if path.is_dir() {
                stack.push(path);
            }
        }
    }
    out.sort();
    out
}

fn read_facts(ctx: &Context, selected: &Path) -> SelectedManifestRead {
    read_selected_manifest(ctx, &CancellationToken::new(), selected)
        .expect("the read itself must not fail — only its verdict is typed")
}

// ── typed selection rules (no cue) ────────────────────────

#[test]
fn an_empty_selection_is_missing() {
    let tmp = tempfile::tempdir().unwrap();
    let selected = tmp.path().join("project");
    fs::create_dir_all(&selected).unwrap();
    let ctx = Context::for_desktop(tmp.path().to_path_buf(), "http://localhost");
    assert_eq!(read_facts(&ctx, &selected), SelectedManifestRead::Missing);
}

#[test]
fn a_file_named_apprafter_is_not_a_bundle() {
    // The CLI's PathKind::File rule: a plain FILE at `<selected>/apprafter`
    // is not a bundle directory, and with no other `*.cue` the selection
    // has no manifest.
    let tmp = tempfile::tempdir().unwrap();
    let selected = tmp.path().join("project");
    fs::create_dir_all(&selected).unwrap();
    fs::write(selected.join("apprafter"), "not a directory").unwrap();
    let ctx = Context::for_desktop(tmp.path().to_path_buf(), "http://localhost");
    assert_eq!(read_facts(&ctx, &selected), SelectedManifestRead::Missing);
}

#[cfg(unix)]
#[test]
fn a_bundle_link_out_of_the_selection_is_refused_not_followed() {
    // The WI-1079 handoff: don't follow a selected-project manifest
    // symlink out of the selection. `apprafter/` links to a directory
    // OUTSIDE the picked folder — the read refuses it, and does NOT read
    // (or report missing on) the linked content.
    let tmp = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir_in(tmp.path()).unwrap();
    let secret_dir = outside.path().join("elsewhere");
    fs::create_dir_all(&secret_dir).unwrap();
    fs::write(
        secret_dir.join("Application.cue"),
        "package apprafter\nnotRead: {}\n",
    )
    .unwrap();

    let selected = tmp.path().join("project");
    fs::create_dir_all(&selected).unwrap();
    std::os::unix::fs::symlink(&secret_dir, selected.join("apprafter")).unwrap();

    let ctx = Context::for_desktop(tmp.path().to_path_buf(), "http://localhost");
    assert_eq!(
        read_facts(&ctx, &selected),
        SelectedManifestRead::Unreadable {
            why: UnreadableWhy::LinkOutOfSelection
        }
    );
}

#[cfg(unix)]
#[test]
fn a_manifest_file_link_out_of_the_selection_is_refused_not_followed() {
    // Same rule per FILE: a bundle whose manifest file is a link out of
    // the selection is refused at the copy, before any cue runs.
    let tmp = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir_in(tmp.path()).unwrap();
    let outside_manifest = outside.path().join("Application.cue");
    fs::write(&outside_manifest, "package apprafter\nnotRead: {}\n").unwrap();

    let selected = tmp.path().join("project");
    let app_dir = selected.join("apprafter");
    fs::create_dir_all(&app_dir).unwrap();
    std::os::unix::fs::symlink(&outside_manifest, app_dir.join("Application.cue")).unwrap();

    let ctx = Context::for_desktop(tmp.path().to_path_buf(), "http://localhost");
    assert_eq!(
        read_facts(&ctx, &selected),
        SelectedManifestRead::Unreadable {
            why: UnreadableWhy::LinkOutOfSelection
        }
    );
}

#[test]
fn a_bundle_directory_with_no_cue_files_is_empty_bundle() {
    // `apprafter/` exists as a real directory but holds no manifest — a
    // subDIRECTORY named `*.cue` is not a file, so the enumeration sees
    // nothing. Present-but-empty is NOT missing (the CLI's layout step
    // errors the same way), and never scaffold material.
    let tmp = tempfile::tempdir().unwrap();
    let selected = tmp.path().join("project");
    fs::create_dir_all(selected.join("apprafter").join("not-a-manifest.cue")).unwrap();
    let ctx = Context::for_desktop(tmp.path().to_path_buf(), "http://localhost");
    assert_eq!(
        read_facts(&ctx, &selected),
        SelectedManifestRead::Unreadable {
            why: UnreadableWhy::EmptyBundle
        }
    );
}

#[test]
fn a_relative_selection_is_a_caller_error_not_a_read() {
    // Relative would resolve against the process cwd, which this read
    // never consults — the caller's error, before the filesystem.
    let tmp = tempfile::tempdir().unwrap();
    let ctx = Context::for_desktop(tmp.path().to_path_buf(), "http://localhost");
    let err = read_selected_manifest(
        &ctx,
        &CancellationToken::new(),
        Path::new("relative/folder"),
    )
    .expect_err("a relative selection must be refused");
    assert!(
        err.to_string().contains("absolute path"),
        "the refusal names the rule: {err}"
    );
}

#[test]
fn a_cancelled_read_is_cancelled() {
    // B84: a cancel that already landed is the read's own Err — never a
    // fact, never an evaluation.
    let tmp = tempfile::tempdir().unwrap();
    let selected = tmp.path().join("project");
    fs::create_dir_all(selected.join("apprafter")).unwrap();
    let ctx = Context::for_desktop(tmp.path().to_path_buf(), "http://localhost");
    let cancel = CancellationToken::new();
    cancel.cancel();
    let err = read_selected_manifest(&ctx, &cancel, &selected)
        .expect_err("a cancelled read must not answer");
    assert!(err.to_string().contains("cancel"), "cancelled: {err}");
}

#[test]
fn cue_outside_the_client_search_path_is_an_err_not_a_fact() {
    // Explicit Context tool resolution: a desktop whose search path holds
    // no cue gets the read's Err (a toolchain condition, as
    // ClusterAccess::open rules), never Missing and never scaffold bait.
    let tmp = tempfile::tempdir().unwrap();
    let selected = tmp.path().join("project");
    write_env_bundle(&selected);
    let ctx = Context::for_desktop(tmp.path().to_path_buf(), "http://localhost");
    let err = read_selected_manifest(&ctx, &CancellationToken::new(), &selected)
        .expect_err("cue unresolvable on an empty search path must be an Err");
    assert!(
        err.to_string().to_lowercase().contains("cue"),
        "the error names the tool: {err}"
    );
}

// ── the real injected evaluation (pinned cue) ─────────────

#[cfg(unix)]
#[test]
fn facts_carry_the_namespace_and_declared_environments() {
    assert!(
        cue_available(),
        "`cue` not runnable — the injected CUE evaluation is load-bearing; \
         run under `nix develop` (or point CUE_BIN at the pinned binary). \
         Refusing to silently pass."
    );
    let tmp = tempfile::tempdir().unwrap();
    let selected = tmp.path().join("project");
    write_env_bundle(&selected);
    let (_guard, cue_dir) = cue_search_dir(tmp.path());
    let ctx = context_with_cue(tmp.path(), &cue_dir);

    // Unvendored schema (no cue.mod in the fixture), MULTIPLE files, and a
    // claimed env ref: only the shared injected evaluation can answer it,
    // so a Facts here is the proof the recipe ran.
    assert_eq!(
        read_facts(&ctx, &selected),
        SelectedManifestRead::Facts(super::ManifestFacts {
            namespace: Some("shop".to_string()),
            environments: vec!["dev".to_string(), "prod".to_string()],
        })
    );
}

#[cfg(unix)]
#[test]
fn base_only_is_a_successful_facts_read() {
    assert!(
        cue_available(),
        "`cue` not runnable — the injected CUE evaluation is load-bearing; \
         run under `nix develop` (or point CUE_BIN at the pinned binary). \
         Refusing to silently pass."
    );
    let tmp = tempfile::tempdir().unwrap();
    let selected = tmp.path().join("project");
    write_base_only_bundle(&selected);
    let (_guard, cue_dir) = cue_search_dir(tmp.path());
    let ctx = context_with_cue(tmp.path(), &cue_dir);

    // The handoff: a valid manifest with zero envs is a SUCCESSFUL
    // base-only read — empty environments, no namespace preselect.
    assert_eq!(
        read_facts(&ctx, &selected),
        SelectedManifestRead::Facts(super::ManifestFacts {
            namespace: None,
            environments: Vec::new(),
        })
    );
}

#[cfg(unix)]
#[test]
fn the_facts_come_from_the_first_workload_by_name() {
    assert!(
        cue_available(),
        "`cue` not runnable — the injected CUE evaluation is load-bearing; \
         run under `nix develop` (or point CUE_BIN at the pinned binary). \
         Refusing to silently pass."
    );
    let tmp = tempfile::tempdir().unwrap();
    let selected = tmp.path().join("project");
    write_two_workload_bundle(&selected);
    let (_guard, cue_dir) = cue_search_dir(tmp.path());
    let ctx = context_with_cue(tmp.path(), &cue_dir);

    // The shared picker's sort is the rule: `alpha` sorts before `zeta`,
    // so `stage` (zeta's only env) must NOT appear in the facts — the same
    // narrow workload the CLI wizard's `parse_application` reads.
    assert_eq!(
        read_facts(&ctx, &selected),
        SelectedManifestRead::Facts(super::ManifestFacts {
            namespace: None,
            environments: vec!["dev".to_string()],
        })
    );
}

#[cfg(unix)]
#[test]
fn a_broken_manifest_is_unreadable_not_missing() {
    assert!(
        cue_available(),
        "`cue` not runnable — the injected CUE evaluation is load-bearing; \
         run under `nix develop` (or point CUE_BIN at the pinned binary). \
         Refusing to silently pass."
    );
    let tmp = tempfile::tempdir().unwrap();
    let selected = tmp.path().join("project");
    write_broken_bundle(&selected);
    let (_guard, cue_dir) = cue_search_dir(tmp.path());
    let ctx = context_with_cue(tmp.path(), &cue_dir);

    // The handoff: "if CUE input cannot be read or evaluated, that is not
    // 'no manifest' and must not trigger scaffold" — an undeclared claim
    // ref makes the evaluation fail, and the typed answer is Unreadable.
    assert_eq!(
        read_facts(&ctx, &selected),
        SelectedManifestRead::Unreadable {
            why: UnreadableWhy::CueFailed
        }
    );
}

#[cfg(unix)]
#[test]
fn a_clean_evaluation_with_no_apprafter_workload_is_its_own_verdict() {
    assert!(
        cue_available(),
        "`cue` not runnable — the injected CUE evaluation is load-bearing; \
         run under `nix develop` (or point CUE_BIN at the pinned binary). \
         Refusing to silently pass."
    );
    let tmp = tempfile::tempdir().unwrap();
    let selected = tmp.path().join("project");
    fs::create_dir_all(selected.join("apprafter")).unwrap();
    fs::write(
        selected.join("apprafter").join("helper.cue"),
        "package apprafter\n\nhelper: \"not an Application document\"\n",
    )
    .unwrap();
    let (_guard, cue_dir) = cue_search_dir(tmp.path());
    let ctx = context_with_cue(tmp.path(), &cue_dir);

    // The evaluation ANSWERED — cleanly — that there is no AppRafter
    // workload in this bundle. Present source that evaluates is NEVER
    // Missing (Missing is for absent source, the only scaffold-bait
    // verdict): it is the distinct non-scaffoldable NoWorkload.
    assert_eq!(
        read_facts(&ctx, &selected),
        SelectedManifestRead::NoWorkload,
        "an existing but workload-free bundle is not Missing"
    );
    // And the invariant cuts both ways: an EMPTY selection stays Missing.
    let empty = tmp.path().join("empty");
    fs::create_dir_all(&empty).unwrap();
    assert_eq!(read_facts(&ctx, &empty), SelectedManifestRead::Missing);
}

#[cfg(unix)]
#[test]
fn the_read_writes_nothing_into_the_selection_and_cleans_its_scratch() {
    assert!(
        cue_available(),
        "`cue` not runnable — the injected CUE evaluation is load-bearing; \
         run under `nix develop` (or point CUE_BIN at the pinned binary). \
         Refusing to silently pass."
    );
    let tmp = tempfile::tempdir().unwrap();
    let selected = tmp.path().join("project");
    write_env_bundle(&selected);
    let before = snapshot_tree(&selected);

    let (_guard, cue_dir) = cue_search_dir(tmp.path());
    let ctx = context_with_cue(tmp.path(), &cue_dir);
    assert!(matches!(
        read_facts(&ctx, &selected),
        SelectedManifestRead::Facts(_)
    ));

    // No local writes apart from owned scratch: the selection is byte-for-
    // byte the folder it was, and the runtime dir holds no manifest-read
    // leftover — the scratch removed itself.
    assert_eq!(
        snapshot_tree(&selected),
        before,
        "the selection is untouched"
    );
    let run = tmp.path().join("run");
    let leftovers: Vec<String> = fs::read_dir(&run)
        .unwrap_or_else(|e| panic!("{}: {e}", run.display()))
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.starts_with("manifest-read-"))
        .collect();
    assert!(
        leftovers.is_empty(),
        "the read's scratch must clean itself: {leftovers:?}"
    );
}

// ── bounded & cancellable as a whole read ─────────────────
//
// A "cue" that never answers: an executable script on the resolved search
// path that sleeps far past any budget. Deterministic — every cue child
// the read starts (the claim binding's `def` roster first) hangs on it.

#[cfg(unix)]
fn sleeping_cue_search_dir(root: &Path) -> (TempDir, PathBuf) {
    let dir = tempfile::tempdir_in(root).expect("scratch for the fake cue search dir");
    fs::write(dir.path().join("cue"), "#!/bin/sh\nsleep 30\n").unwrap();
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(dir.path().join("cue"), fs::Permissions::from_mode(0o755)).unwrap();
    let path = dir.path().to_path_buf();
    (dir, path)
}

#[cfg(unix)]
#[test]
fn a_hung_cue_child_is_bounded() {
    // The budget bounds EVERY cue child of the read, claim-binding probes
    // included: the first probe hangs on the fake cue, and the read comes
    // back CueTimedOut in about one budget, not after the sleep — and not
    // as Missing (a hung evaluation is not an absent manifest).
    let tmp = tempfile::tempdir().unwrap();
    let selected = tmp.path().join("project");
    write_env_bundle(&selected);
    let (_guard, cue_dir) = sleeping_cue_search_dir(tmp.path());
    let ctx = context_with_cue(tmp.path(), &cue_dir);

    let started = Instant::now();
    let read = read_selected_manifest_with_budget(
        &ctx,
        &CancellationToken::new(),
        &selected,
        Duration::from_millis(700),
    )
    .expect("a timed-out probe is a typed verdict, not a read failure");
    assert!(
        started.elapsed() < Duration::from_secs(20),
        "the budget ended the read, not the sleep: {:?}",
        started.elapsed()
    );
    assert_eq!(
        read,
        SelectedManifestRead::Unreadable {
            why: UnreadableWhy::CueTimedOut
        }
    );
}

#[cfg(unix)]
#[test]
fn a_cancel_during_the_claim_probes_ends_the_whole_read() {
    // The regression the runner seam exists for: the token trips while the
    // read is inside the claim-binding stage (its first probe hangs on the
    // fake cue). The cancelled child must end the WHOLE read as
    // Err(Cancelled) — B84 — never a best-effort "no claims" binding, and
    // never a typed Missing/Unreadable fact.
    let tmp = tempfile::tempdir().unwrap();
    let selected = tmp.path().join("project");
    write_env_bundle(&selected);
    let (_guard, cue_dir) = sleeping_cue_search_dir(tmp.path());
    let ctx = context_with_cue(tmp.path(), &cue_dir);
    let cancel = CancellationToken::new();

    // Cancel as soon as the recipe has laid the pass-1 claim stub — the
    // read is then between (or inside) its claim-binding cue children.
    let run_dir = tmp.path().join("run");
    let watcher_cancel = cancel.clone();
    let watcher = std::thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline {
            if let Ok(entries) = fs::read_dir(&run_dir) {
                for entry in entries.flatten() {
                    let stub = entry
                        .path()
                        .join("workspace")
                        .join("apprafter_claim_gen.cue");
                    if stub.is_file() {
                        watcher_cancel.cancel();
                        return;
                    }
                }
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    });

    let err = read_selected_manifest_with_budget(&ctx, &cancel, &selected, Duration::from_secs(30))
        .expect_err("a cancel that landed mid-probe must end the read");
    watcher.join().expect("the watcher finished");
    assert!(
        err.to_string().to_lowercase().contains("cancel"),
        "the read's answer is the cancel: {err}"
    );
}
