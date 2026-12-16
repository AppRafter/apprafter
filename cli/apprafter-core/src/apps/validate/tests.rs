// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! Tests for the selected-source local validation door
//! ([`super::validate_selected`]).
//!
//! Two tiers, mirroring the Add read's suite (`manifest_source`): the
//! typed SELECTION and WIRE-SHAPE rules run without `cue` (they are
//! filesystem facts and serde facts), and the EVALUATION tests exercise
//! the real injected CUE pipeline — vet first, export only on success,
//! the shared checks and roster — over the SIDECAR'S OWN pre-move
//! fixtures (`argocd-cue-cmp/testdata/`), the same fixtures the CLI's
//! oracle tests use, so the door and the CLI cannot quietly fork. `cue`
//! comes from `CUE_BIN` or PATH (the repo pins it, in `nix develop`);
//! when it is genuinely unavailable those tests FAIL LOUDLY, the house
//! rule against silent skips.
//!
//! The two BOUNDED-runner behaviours (a hung child, a cancel mid-run) use
//! a scripted stand-in `cue` on the search path — deterministic, no real
//! binary needed — exactly as the Add read's tests do.
#![cfg_attr(not(unix), allow(dead_code, unused_imports))]

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use tempfile::{tempdir, TempDir};

use crate::apps::manifest_source::UnreadableWhy;
use crate::{CancellationToken, Context, PathSource};

use super::{
    validate_selected, validate_selected_with_budget, SelectedValidation, ValidationScopeKind,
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
        "`cue` not runnable — the local validation door is load-bearing; \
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

fn plain_context(root: &Path) -> Context {
    Context::for_desktop(root.to_path_buf(), "http://localhost")
}

/// Repository root, derived from this crate's manifest directory.
fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .expect("cli/apprafter-core is two levels below the repo root")
        .to_path_buf()
}

/// Copy `argocd-cue-cmp/testdata/<name>/apprafter/`'s TOP-LEVEL files into
/// a fresh temp dir's `apprafter/` and return the guard plus that bundle
/// directory.
///
/// COPIED, never validated in place, for the same reason the CLI's
/// oracle copies: the real `entrypoint.sh` writes `cue.mod/` and the
/// generated binding into whatever it renders, and these fixtures are
/// committed. Sharing the fixtures is the point — a door that drifts from
/// the CLI on the same bytes is a second validator.
fn sidecar_bundle(name: &str) -> (TempDir, PathBuf) {
    let src = repo_root()
        .join("argocd-cue-cmp")
        .join("testdata")
        .join(name)
        .join("apprafter");
    assert!(
        src.is_dir(),
        "cue-cmp fixture '{name}' is missing at {} — the door, the CLI checks and the \
         sidecar checks share these fixtures on purpose; do not fork a copy",
        src.display()
    );
    let tmp = tempdir().unwrap();
    let dst = tmp.path().join("apprafter");
    fs::create_dir_all(&dst).unwrap();
    for entry in fs::read_dir(&src).unwrap() {
        let p = entry.unwrap().path();
        if p.is_file() {
            fs::copy(&p, dst.join(p.file_name().unwrap())).unwrap();
        }
    }
    (tmp, dst)
}

/// The copied bundle laid as a PROJECT: `<tmp>/project/apprafter/`, the
/// folder form a Desktop picker hands over. Returns the guard and the
/// PROJECT folder to select.
fn sidecar_project(name: &str) -> (TempDir, PathBuf) {
    let (tmp, bundle) = sidecar_bundle(name);
    let project = tmp.path().join("project");
    fs::create_dir_all(&project).unwrap();
    fs::rename(&bundle, project.join("apprafter")).unwrap();
    (tmp, project)
}

/// A manifest the evaluation must refuse: a claim ref whose need is never
/// declared, so the generated binding has no row for it and `cue vet -c`
/// fails with the render-time diagnostic.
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

/// One helper file, no Application document — the valid package with no
/// workload, the door's empty-roster `Valid`.
fn write_helper_only_package(selected: &Path) {
    let app_dir = selected.join("apprafter");
    fs::create_dir_all(&app_dir).unwrap();
    fs::write(
        app_dir.join("helper.cue"),
        "package apprafter\n\nhelper: \"not an Application document\"\n",
    )
    .unwrap();
}

/// Every path under `dir`, sorted — the write-detector for the selection
/// and the runtime dir.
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

fn validate(ctx: &Context, selected: &Path) -> SelectedValidation {
    validate_selected(ctx, &CancellationToken::new(), selected)
        .expect("the run itself must not fail — only its verdict is typed")
}

// ── typed selection rules (no cue) ────────────────────────

#[test]
fn a_relative_selection_is_a_caller_error_not_a_run() {
    // Relative would resolve against the process cwd, which this door
    // never consults — there is no implicit scope to fall back to.
    let tmp = tempfile::tempdir().unwrap();
    let ctx = plain_context(tmp.path());
    let err = validate_selected(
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
fn an_empty_selection_is_missing() {
    let tmp = tempfile::tempdir().unwrap();
    let selected = tmp.path().join("project");
    fs::create_dir_all(&selected).unwrap();
    let ctx = plain_context(tmp.path());
    assert_eq!(validate(&ctx, &selected), SelectedValidation::Missing);
}

#[test]
fn a_missing_explicit_file_is_a_caller_error() {
    // A picked file that does not exist is the caller's input, not a
    // verdict about a manifest — never Missing.
    let tmp = tempfile::tempdir().unwrap();
    let ctx = plain_context(tmp.path());
    let ghost = tmp.path().join("absent.cue");
    let err = validate_selected(&ctx, &CancellationToken::new(), &ghost)
        .expect_err("a missing explicit file must be refused");
    assert!(
        err.to_string().contains("absent.cue"),
        "the refusal names the path: {err}"
    );
}

#[test]
fn an_explicit_non_cue_file_is_a_caller_error() {
    // The door takes a `.cue` manifest; anything else is not a selection
    // it can scope, and guessing would validate something never picked.
    let tmp = tempfile::tempdir().unwrap();
    let notes = tmp.path().join("notes.txt");
    fs::write(&notes, "not a manifest").unwrap();
    let ctx = plain_context(tmp.path());
    let err = validate_selected(&ctx, &CancellationToken::new(), &notes)
        .expect_err("a non-.cue selection must be refused");
    assert!(
        err.to_string().contains(".cue"),
        "the refusal names the rule: {err}"
    );
}

#[cfg(unix)]
#[test]
fn a_bundle_link_out_of_the_selection_is_refused_not_followed() {
    // The Add read's containment rule, shared: `apprafter/` links to a
    // directory OUTSIDE the picked folder — the door refuses it and does
    // NOT evaluate (or report missing on) the linked content.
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

    let ctx = plain_context(tmp.path());
    assert_eq!(
        validate(&ctx, &selected),
        SelectedValidation::Unreadable {
            why: UnreadableWhy::LinkOutOfSelection
        }
    );
    assert_eq!(
        snapshot_tree(&secret_dir),
        vec!["Application.cue"],
        "the linked content was never read into anything"
    );
}

#[cfg(unix)]
#[test]
fn a_manifest_file_link_out_of_the_selection_is_refused_not_followed() {
    // Same rule per FILE inside a folder scope: a bundle whose manifest
    // file is a link out of the selection is refused at the copy, before
    // any cue runs.
    let tmp = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir_in(tmp.path()).unwrap();
    let outside_manifest = outside.path().join("Application.cue");
    fs::write(&outside_manifest, "package apprafter\nnotRead: {}\n").unwrap();

    let selected = tmp.path().join("project");
    let app_dir = selected.join("apprafter");
    fs::create_dir_all(&app_dir).unwrap();
    std::os::unix::fs::symlink(&outside_manifest, app_dir.join("Application.cue")).unwrap();

    let ctx = plain_context(tmp.path());
    assert_eq!(
        validate(&ctx, &selected),
        SelectedValidation::Unreadable {
            why: UnreadableWhy::LinkOutOfSelection
        }
    );
}

#[test]
fn a_bundle_directory_with_no_cue_files_is_empty_bundle() {
    // Present-but-empty is NOT missing and NOT valid: the scope resolved,
    // there is just nothing manifest-like in it to evaluate.
    let tmp = tempfile::tempdir().unwrap();
    let selected = tmp.path().join("project");
    fs::create_dir_all(selected.join("apprafter").join("not-a-manifest.cue")).unwrap();
    let ctx = plain_context(tmp.path());
    assert_eq!(
        validate(&ctx, &selected),
        SelectedValidation::Unreadable {
            why: UnreadableWhy::EmptyBundle
        }
    );
}

#[test]
fn a_cancelled_run_is_cancelled() {
    // B84: a cancel that already landed is the door's Err — never a fact,
    // never a verdict.
    let tmp = tempfile::tempdir().unwrap();
    let selected = tmp.path().join("project");
    fs::create_dir_all(selected.join("apprafter")).unwrap();
    let ctx = plain_context(tmp.path());
    let cancel = CancellationToken::new();
    cancel.cancel();
    let err =
        validate_selected(&ctx, &cancel, &selected).expect_err("a cancelled run must not answer");
    assert!(err.to_string().contains("cancel"), "cancelled: {err}");
}

#[test]
fn cue_outside_the_client_search_path_is_an_err_not_a_fact() {
    // Explicit Context tool resolution: a desktop whose search path holds
    // no cue gets the door's Err — the honest missing-tool answer that
    // carries the install hint — never Missing, never Invalid.
    let tmp = tempfile::tempdir().unwrap();
    let selected = tmp.path().join("project");
    write_broken_bundle(&selected);
    let ctx = plain_context(tmp.path());
    let err = validate_selected(&ctx, &CancellationToken::new(), &selected)
        .expect_err("cue unresolvable on an empty search path must be an Err");
    assert!(
        err.to_string().to_lowercase().contains("cue"),
        "the error names the tool: {err}"
    );
}

#[test]
fn a_selection_error_leaves_the_selection_and_the_runtime_dir_clean() {
    // EmptyBundle is decided INSIDE the pipeline, after the owned scratch
    // opened: the verdict still costs the selection nothing, and the
    // scratch removed itself on the way out.
    let tmp = tempfile::tempdir().unwrap();
    let selected = tmp.path().join("project");
    fs::create_dir_all(selected.join("apprafter").join("keep.cue.dir")).unwrap();
    let before = snapshot_tree(&selected);
    let ctx = plain_context(tmp.path());

    assert_eq!(
        validate(&ctx, &selected),
        SelectedValidation::Unreadable {
            why: UnreadableWhy::EmptyBundle
        }
    );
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
        .filter(|n| n.starts_with("manifest-validate-"))
        .collect();
    assert!(
        leftovers.is_empty(),
        "the door's scratch must clean itself on an error path: {leftovers:?}"
    );
}

// ── the wire shape (no cue) ───────────────────────────────

#[test]
fn the_typed_answers_serialise_with_just_the_facts() {
    // The wire: tagged kinds, camelCase fields, the scope's facts and the
    // findings — and NO exported document, manifest text or tool dump
    // anywhere in the shape.
    let valid = SelectedValidation::Valid {
        scope: super::ValidationScope {
            kind: ValidationScopeKind::ProjectPackage,
            files: vec!["Application.cue".to_string()],
        },
        roster: vec![super::ValidationWorkload {
            key: "web".to_string(),
            name: "web".to_string(),
            namespace: "shop".to_string(),
            environment: String::new(),
            environments: vec!["dev".to_string()],
        }],
    };
    let v = serde_json::to_value(&valid).unwrap();
    assert_eq!(v["kind"], "valid");
    assert_eq!(v["scope"]["kind"], "project_package");
    assert_eq!(v["scope"]["files"][0], "Application.cue");
    assert_eq!(v["roster"][0]["name"], "web");
    assert_eq!(v["roster"][0]["environments"][0], "dev");
    let s = serde_json::to_string(&valid).unwrap();
    assert!(
        !s.contains("apiVersion") && !s.contains("image"),
        "the wire carries roster facts, not the exported document: {s}"
    );

    let invalid = SelectedValidation::Invalid {
        scope: super::ValidationScope {
            kind: ValidationScopeKind::SingleFile,
            files: vec!["Application.cue".to_string()],
        },
        findings: vec!["first line\nsecond line".to_string()],
    };
    let v = serde_json::to_value(&invalid).unwrap();
    assert_eq!(v["kind"], "invalid");
    assert_eq!(v["scope"]["kind"], "single_file");
    assert_eq!(v["findings"][0], "first line\nsecond line");

    assert_eq!(
        serde_json::to_value(&SelectedValidation::Missing).unwrap()["kind"],
        "missing"
    );
    assert_eq!(
        serde_json::to_value(&SelectedValidation::Unreadable {
            why: UnreadableWhy::CueTimedOut
        })
        .unwrap(),
        serde_json::json!({ "kind": "unreadable", "why": "cue_timed_out" })
    );
}

// ── the real injected evaluation (pinned cue) ─────────────

#[cfg(unix)]
#[test]
fn a_project_folder_with_a_two_workload_bundle_validates_with_the_shared_roster() {
    assert!(
        cue_available(),
        "`cue` not runnable — the local validation door is load-bearing; \
         run under `nix develop` (or point CUE_BIN at the pinned binary). \
         Refusing to silently pass."
    );
    let (guard, project) = sidecar_project("bundle-multi-file");
    let (_cue_guard, cue_dir) = cue_search_dir(guard.path());
    let ctx = context_with_cue(guard.path(), &cue_dir);

    let answer = validate(&ctx, &project);
    let SelectedValidation::Valid { scope, roster } = answer else {
        panic!("the consistent pre-move fixture must validate; got {answer:?}")
    };
    // The scope names the canonical facts: the PROJECT folder picked, its
    // `apprafter/` package, exactly the two files the bundle holds. The
    // order is `list_cue_files`'s — a PATH sort, where `-` (0x2D) sorts
    // before `.` (0x2E), so the preview file leads by bytes.
    assert_eq!(scope.kind, ValidationScopeKind::ProjectPackage);
    assert_eq!(
        scope.files,
        vec![
            "Application-preview.cue".to_string(),
            "Application.cue".to_string()
        ]
    );
    // The shared roster, sorted by top-level key — the sequence the CLI
    // prints and the sidecar walks.
    assert_eq!(
        roster.iter().map(|w| w.key.as_str()).collect::<Vec<_>>(),
        vec!["multiFileWeb", "multiFileWebPreview"],
        "the roster is the shared one, ordered by top-level key"
    );
    assert_eq!(
        roster.iter().map(|w| w.name.as_str()).collect::<Vec<_>>(),
        vec!["multi-file-web", "multi-file-web-preview"]
    );
    assert!(roster.iter().all(|w| w.namespace == "multi-file"));
}

#[cfg(unix)]
#[test]
fn a_package_folder_selection_takes_the_folders_own_top_level_sources() {
    assert!(
        cue_available(),
        "`cue` not runnable — refusing to silently pass (see sibling test)."
    );
    // The SAME files, selected as the package folder itself (no
    // `apprafter/` nesting): one bundle either way, but the scope kind
    // must name the pick the caller actually made.
    let (guard, bundle) = sidecar_bundle("bundle-multi-file");
    let pkg = guard.path().join("pkg");
    fs::create_dir_all(&pkg).unwrap();
    for entry in fs::read_dir(&bundle).unwrap() {
        let p = entry.unwrap().path();
        fs::copy(&p, pkg.join(p.file_name().unwrap())).unwrap();
    }
    let (_cue_guard, cue_dir) = cue_search_dir(guard.path());
    let ctx = context_with_cue(guard.path(), &cue_dir);

    let answer = validate(&ctx, &pkg);
    let SelectedValidation::Valid { scope, roster } = answer else {
        panic!("the package-folder form must validate; got {answer:?}")
    };
    assert_eq!(scope.kind, ValidationScopeKind::PackageFolder);
    assert_eq!(
        roster.len(),
        2,
        "both files of the package folder evaluated"
    );
}

#[cfg(unix)]
#[test]
fn an_explicit_single_file_scope_omits_siblings_and_a_folder_scope_does_not() {
    assert!(
        cue_available(),
        "`cue` not runnable — refusing to silently pass (see sibling test)."
    );
    // The pre-move split-namespace fixture: two files of ONE package that
    // disagree on `metadata.namespace`. A FOLDER scope must read both and
    // refuse; an explicitly selected FILE scope is exactly that one file,
    // which alone is valid — the only pick allowed to omit siblings, and
    // the proof that no sibling content swept into its verdict.
    let (guard, project) = sidecar_project("bundle-multi-file-split-ns");
    let (_cue_guard, cue_dir) = cue_search_dir(guard.path());
    let ctx = context_with_cue(guard.path(), &cue_dir);

    let folder_answer = validate(&ctx, &project);
    let SelectedValidation::Invalid { scope, findings } = folder_answer else {
        panic!(
            "the split-namespace bundle must be refused as a folder scope; got {folder_answer:?}"
        )
    };
    assert_eq!(scope.kind, ValidationScopeKind::ProjectPackage);
    let msg = findings.join("\n");
    assert!(
        msg.contains("2 different namespaces")
            && msg.contains(r#"splitFileWeb -> "prod""#)
            && msg.contains(r#"splitFileWebPreview -> "preview""#),
        "the folder scope read BOTH files across the file boundary; got:\n{msg}"
    );

    let file = project.join("apprafter").join("Application.cue");
    let file_answer = validate(&ctx, &file);
    let SelectedValidation::Valid { scope, roster } = file_answer else {
        panic!("the explicitly selected file alone is valid; got {file_answer:?}")
    };
    assert_eq!(scope.kind, ValidationScopeKind::SingleFile);
    assert_eq!(scope.files, vec!["Application.cue".to_string()]);
    assert_eq!(roster.len(), 1, "exactly the selected file was evaluated");
    assert_eq!(roster[0].name, "split-file-web");
    assert_eq!(roster[0].namespace, "prod");
}

#[cfg(unix)]
#[test]
fn the_four_consistency_refusals_answer_as_one_multiline_finding_each() {
    assert!(
        cue_available(),
        "`cue` not runnable — the four consistency refusals ARE the door's \
         reason to exist; run under `nix develop` (or point CUE_BIN at the \
         pinned binary). Refusing to silently pass."
    );
    // The sidecar's own pre-move fixtures, one per refusal, in the
    // entrypoint's order. Each refusal is EXACTLY ONE finding — a
    // multiline one, the sidecar's words verbatim, original line breaks
    // intact — never an enum, never a paraphrase, never several findings.
    let cases: [(&str, &[&str]); 5] = [
        (
            "bundle-mixed-style",
            &[
                "bundle is inconsistent: ",
                "package-scope manifest mixed with named wrapper(s)",
                "wrapped",
                "--- apprafter bundle check ---",
            ],
        ),
        (
            "bundle-split-ns",
            &[
                "bundle is inconsistent: ",
                "2 different namespaces",
                r#"nsOne -> "one""#,
                r#"nsTwo -> "two""#,
                "metadata.namespace:",
            ],
        ),
        (
            "bundle-dup-name",
            &[
                "bundle is inconsistent: ",
                "share one (namespace, name)",
                "dup-demo/dup-app",
                "dupOne, dupTwo",
            ],
        ),
        (
            "bundle-split-env",
            &[
                "bundle is inconsistent: ",
                "2 different environments",
                r#"envOne -> "dev""#,
                r#"envTwo -> "prod""#,
            ],
        ),
        (
            // The PARTIAL environment form: an ABSENT spec.environment is
            // its own distinct value — the sidecar's rule, so the door's.
            "bundle-env-partial",
            &[
                "bundle is inconsistent: ",
                "2 different environments",
                "(not declared)",
                "partialDeclared",
                "partialAbsent",
            ],
        ),
    ];
    for (name, needles) in cases {
        let (guard, project) = sidecar_project(name);
        let (_cue_guard, cue_dir) = cue_search_dir(guard.path());
        let ctx = context_with_cue(guard.path(), &cue_dir);
        let answer = validate(&ctx, &project);
        let SelectedValidation::Invalid { findings, .. } = answer else {
            panic!(
                "ADR 0063 §5: the sidecar REFUSES fixture '{name}' at render; the door \
                 answering anything but Invalid would be the local twin returning the \
                 OPPOSITE verdict. Got {answer:?}"
            )
        };
        assert_eq!(
            findings.len(),
            1,
            "one consistency refusal is ONE finding for '{name}'; got {findings:?}"
        );
        let finding = &findings[0];
        for needle in needles {
            assert!(
                finding.contains(needle),
                "the refusal must carry '{needle}' verbatim for '{name}'; got:\n{finding}"
            );
        }
        assert!(
            finding.contains('\n'),
            "the refusal keeps its original line breaks for '{name}'"
        );
    }
}

#[cfg(unix)]
#[test]
fn a_vet_refusal_answers_with_cues_own_diagnostics() {
    assert!(
        cue_available(),
        "`cue` not runnable — refusing to silently pass (see sibling test)."
    );
    let tmp = tempfile::tempdir().unwrap();
    let selected = tmp.path().join("project");
    write_broken_bundle(&selected);
    let (_cue_guard, cue_dir) = cue_search_dir(tmp.path());
    let ctx = context_with_cue(tmp.path(), &cue_dir);

    let answer = validate(&ctx, &selected);
    let SelectedValidation::Invalid { scope, findings } = answer else {
        panic!("the undeclared-claim manifest must fail the vet; got {answer:?}")
    };
    assert_eq!(
        scope.kind,
        ValidationScopeKind::ProjectPackage,
        "the findings still carry the scope they are about"
    );
    // The findings are the vet's OWN diagnostics — cue's words, not a
    // typed paraphrase — one line per finding, no empty filler.
    let msg = findings.join("\n");
    assert!(
        msg.contains("undefined field"),
        "the exact cue diagnostic must survive, unmapped; got:\n{msg}"
    );
    assert!(
        findings.iter().all(|f| !f.trim().is_empty()),
        "no empty filler findings: {findings:?}"
    );
}

#[cfg(unix)]
#[test]
fn an_invalid_run_writes_nothing_into_the_selection_and_cleans_its_scratch() {
    assert!(
        cue_available(),
        "`cue` not runnable — refusing to silently pass (see sibling test)."
    );
    let tmp = tempfile::tempdir().unwrap();
    let selected = tmp.path().join("project");
    write_broken_bundle(&selected);
    let before = snapshot_tree(&selected);
    let (_cue_guard, cue_dir) = cue_search_dir(tmp.path());
    let ctx = context_with_cue(tmp.path(), &cue_dir);

    assert!(matches!(
        validate(&ctx, &selected),
        SelectedValidation::Invalid { .. }
    ));
    assert_eq!(
        snapshot_tree(&selected),
        before,
        "no source-file or repository writes, even on an invalid verdict"
    );
    let run = tmp.path().join("run");
    let leftovers: Vec<String> = fs::read_dir(&run)
        .unwrap_or_else(|e| panic!("{}: {e}", run.display()))
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.starts_with("manifest-validate-"))
        .collect();
    assert!(
        leftovers.is_empty(),
        "the door's scratch must clean itself after an invalid verdict: {leftovers:?}"
    );
}

#[cfg(unix)]
#[test]
fn a_valid_package_with_no_workload_is_valid_with_an_empty_roster() {
    assert!(
        cue_available(),
        "`cue` not runnable — refusing to silently pass (see sibling test)."
    );
    let tmp = tempfile::tempdir().unwrap();
    let selected = tmp.path().join("project");
    write_helper_only_package(&selected);
    let (_cue_guard, cue_dir) = cue_search_dir(tmp.path());
    let ctx = context_with_cue(tmp.path(), &cue_dir);

    // Honest at this edge too: present source that vets clean and declares
    // no AppRafter workload IS valid — the CLI's bare `✓ valid` — never a
    // Missing (that would invite a scaffold over existing CUE) and never
    // an Invalid.
    let answer = validate(&ctx, &selected);
    let SelectedValidation::Valid { scope, roster } = answer else {
        panic!("a workload-free package that vets clean is valid; got {answer:?}")
    };
    assert_eq!(scope.files, vec!["helper.cue".to_string()]);
    assert!(
        roster.is_empty(),
        "the empty roster IS the answer: {roster:?}"
    );
}

// ── bounded & cancellable as a whole run ──────────────────
//
// A scripted stand-in `cue` on the resolved search path, deterministic —
// no real binary involved. The vet arm refuses; the package export arm
// would succeed AND leave a marker, so the answer proves which children
// actually ran.

#[cfg(unix)]
fn vet_refusing_cue_search_dir(root: &Path) -> (TempDir, PathBuf, PathBuf) {
    let dir = tempfile::tempdir_in(root).expect("scratch for the fake cue search dir");
    fs::write(
        dir.path().join("cue"),
        "#!/bin/sh\ncase \"$1\" in\n\tvet)\n\t\techo \"cue vet: scripted refusal\" >&2\n\t\texit 1\n\t\t;;\n\texport)\n\t\tif [ \"$2\" = \".\" ]; then\n\t\t\techo export-ran >> \"$(dirname \"$0\")/export-marker\"\n\t\t\techo '{}'\n\t\tfi\n\t\texit 0\n\t\t;;\n\t*)\n\t\texit 0\n\t\t;;\nesac\n",
    )
    .unwrap();
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(dir.path().join("cue"), fs::Permissions::from_mode(0o755)).unwrap();
    let path = dir.path().to_path_buf();
    let marker = dir.path().join("export-marker");
    (dir, path, marker)
}

#[cfg(unix)]
#[test]
fn a_vet_failure_suppresses_the_package_export() {
    // The ordering the whole verdict rests on: a vet that refuses ends the
    // evaluation — the package export never runs (the marker stays
    // absent), and the findings are exactly the vet's, in the CLI's
    // mapping (each stderr line one finding).
    let tmp = tempfile::tempdir().unwrap();
    let selected = tmp.path().join("project");
    write_broken_bundle(&selected);
    let (_cue_guard, cue_dir, marker) = vet_refusing_cue_search_dir(tmp.path());
    let ctx = context_with_cue(tmp.path(), &cue_dir);

    let answer = validate(&ctx, &selected);
    let SelectedValidation::Invalid { findings, .. } = answer else {
        panic!("a vet refusal is an Invalid, never a valid verdict; got {answer:?}")
    };
    assert_eq!(
        findings,
        vec!["cue vet: scripted refusal".to_string()],
        "the vet's own diagnostic, one line one finding, nothing from an export"
    );
    assert!(
        !marker.exists(),
        "the package export must be suppressed while the vet refuses"
    );
}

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
fn a_hung_cue_child_yields_no_verdict_only_the_timeout() {
    // The budget bounds EVERY cue child of the run, the claim binding's
    // probes included: the first child hangs on the fake cue, and the door
    // comes back Unreadable(CueTimedOut) in about one budget, not after
    // the sleep — and never as a Valid or Invalid verdict.
    let tmp = tempfile::tempdir().unwrap();
    let selected = tmp.path().join("project");
    write_broken_bundle(&selected);
    let (_guard, cue_dir) = sleeping_cue_search_dir(tmp.path());
    let ctx = context_with_cue(tmp.path(), &cue_dir);

    let started = Instant::now();
    let answer = validate_selected_with_budget(
        &ctx,
        &CancellationToken::new(),
        &selected,
        Duration::from_millis(700),
    )
    .expect("a timed-out child is a typed no-verdict, not a run failure");
    assert!(
        started.elapsed() < Duration::from_secs(20),
        "the budget ended the run, not the sleep: {:?}",
        started.elapsed()
    );
    assert_eq!(
        answer,
        SelectedValidation::Unreadable {
            why: UnreadableWhy::CueTimedOut
        }
    );
}

#[cfg(unix)]
#[test]
fn a_cancel_mid_run_ends_it_without_a_verdict() {
    // The regression the runner seam exists for: the token trips while the
    // run is inside the claim-binding stage (its first probe hangs on the
    // fake cue). The cancelled child must end the WHOLE run as
    // Err(Cancelled) — B84 — never a best-effort binding, and never a
    // typed verdict.
    let tmp = tempfile::tempdir().unwrap();
    let selected = tmp.path().join("project");
    write_broken_bundle(&selected);
    let (_guard, cue_dir) = sleeping_cue_search_dir(tmp.path());
    let ctx = context_with_cue(tmp.path(), &cue_dir);
    let cancel = CancellationToken::new();

    // Cancel as soon as the recipe has laid the pass-1 claim stub — the
    // run is then between (or inside) its claim-binding cue children.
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

    let err = validate_selected_with_budget(&ctx, &cancel, &selected, Duration::from_secs(30))
        .expect_err("a cancel that landed mid-run must end it");
    watcher.join().expect("the watcher finished");
    assert!(
        err.to_string().to_lowercase().contains("cancel"),
        "the run's answer is the cancel: {err}"
    );
}
