// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! WI-1080's tests: the Add wizard's separately confirmed local
//! scaffold. Every consent-path fact is pinned on real tempdir
//! fixtures — what plan READS (and that it writes nothing), every
//! typed refusal (existing manifest, legacy `cue.mod`, symlink
//! escape, blocked parent, bad identity, unknown need), the exact
//! generate effects (create-new manifest, append-only gitignore,
//! reread bytes), and the CLI-parity of the rendered bytes.
//! WI-1130's standalone prepare adds its own focused cases at the
//! bottom: the closed create/replace intent, the privately bound
//! replacement, the exact legacy-module listing, the honest
//! refusals, and that a prepare/cancel changes nothing on disk.
//! WI-1133's standalone generate closes the slice: the held plan
//! executes alone (create-new vs prepared rename replacement), the
//! reviewed legacy tree is cleaned deepest-first, and every
//! changed-world refusal, truthful partial and hard-link fact is
//! pinned on real fixtures.

use std::fs;
use std::path::Path;

use serde_json::Value;
use tempfile::tempdir;

use cli_core::scaffold::{render_application, Runtime, GITIGNORE_LOCAL_LINE};

use super::scaffold::{
    generate, generate_standalone, plan, prepare_standalone, GitignoreDone, GitignorePlan,
    LegacyCleanupDone, LegacyEntryKind, LocalScaffoldChoices, LocalScaffoldGenerated,
    LocalScaffoldPrepared, ManifestDone, NoStandaloneScaffold, StandaloneIntent,
    StandaloneScaffoldGenerated, StandaloneScaffoldPlan, StandaloneScaffoldPrepared,
};
use crate::cancel::CancellationToken;
use crate::error::CoreError;

fn choices(runtime: Runtime, name: &str) -> LocalScaffoldChoices {
    LocalScaffoldChoices {
        runtime,
        name: name.to_string(),
        namespace: "apprafter".to_string(),
        needs: Vec::new(),
        git_origin: None,
    }
}

fn rust_choices() -> LocalScaffoldChoices {
    choices(Runtime::Rust, "my-app")
}

/// A project folder with a Rust marker (Cargo.toml) and nothing
/// apprafter-shaped in it.
fn fresh_project() -> tempfile::TempDir {
    let dir = tempdir().unwrap();
    fs::write(dir.path().join("Cargo.toml"), "[package]\n").unwrap();
    dir
}

fn manifest_path(project: &Path) -> std::path::PathBuf {
    project.join("apprafter").join("Application.cue")
}

fn ready_plan(project: &Path, ch: &LocalScaffoldChoices) -> super::scaffold::LocalScaffoldPlan {
    match plan(project, ch, &CancellationToken::new()).unwrap() {
        LocalScaffoldPrepared::Ready { plan } => *plan,
        other => panic!("expected a ready plan, got {other:?}"),
    }
}

// ── Plan: read-only, exact, CLI-identical ──────────────────────

#[test]
fn plan_on_a_missing_manifest_project_is_ready_and_names_exact_destinations() {
    let dir = fresh_project();
    let prepared = plan(dir.path(), &rust_choices(), &CancellationToken::new()).unwrap();
    let LocalScaffoldPrepared::Ready { plan } = prepared else {
        panic!("expected Ready, got {prepared:?}")
    };
    assert_eq!(
        plan.review.destination,
        manifest_path(dir.path()).display().to_string()
    );
    assert_eq!(
        plan.review.apprafter_dir,
        dir.path().join("apprafter").display().to_string()
    );
    assert_eq!(plan.review.project, dir.path().display().to_string());
    assert_eq!(plan.review.runtime_slug, "rust");
    assert_eq!(plan.review.runtime_display, "Rust");
    assert_eq!(plan.review.port, 8080);
    assert_eq!(plan.review.name, "my-app");
    assert_eq!(plan.review.namespace, "apprafter");
    assert_eq!(plan.review.gitignore, GitignorePlan::Absent);
}

#[test]
fn plan_writes_nothing_ready_or_refused() {
    // The no-write-before-consent rule, on the happy path AND on a
    // refusal: after either, the project has exactly the files it
    // started with.
    let dir = fresh_project();
    let before: Vec<_> = fs::read_dir(dir.path()).unwrap().collect();
    plan(dir.path(), &rust_choices(), &CancellationToken::new()).unwrap();
    let after: Vec<_> = fs::read_dir(dir.path()).unwrap().collect();
    assert_eq!(before.len(), after.len(), "plan must not create anything");
    assert!(!dir.path().join("apprafter").exists(), "no apprafter/ yet");
    assert!(!manifest_path(dir.path()).exists(), "no manifest yet");

    // A refused plan (existing manifest) also writes nothing.
    fs::create_dir(dir.path().join("apprafter")).unwrap();
    fs::write(manifest_path(dir.path()), "existing\n").unwrap();
    let gitignore_before = fs::read(dir.path().join(".gitignore")).ok();
    let refused = plan(dir.path(), &rust_choices(), &CancellationToken::new()).unwrap();
    let LocalScaffoldPrepared::Refused { why } = refused else {
        panic!("expected Refused, got {refused:?}")
    };
    assert!(
        matches!(why, super::scaffold::NoLocalManifest::ManifestExists { .. }),
        "got {why:?}"
    );
    assert_eq!(
        fs::read_to_string(manifest_path(dir.path())).unwrap(),
        "existing\n"
    );
    assert_eq!(
        fs::read(dir.path().join(".gitignore")).ok(),
        gitignore_before
    );
}

#[test]
fn plan_gitignore_preview_append_keep_and_absent() {
    // Append: a .gitignore with other entries.
    let dir = fresh_project();
    fs::write(dir.path().join(".gitignore"), "target/\nnode_modules/\n").unwrap();
    let p = ready_plan(dir.path(), &rust_choices());
    assert_eq!(p.review.gitignore, GitignorePlan::Append);

    // Keep: the line is already listed.
    let dir = fresh_project();
    fs::write(
        dir.path().join(".gitignore"),
        "target/\n.apprafter/local/\n",
    )
    .unwrap();
    let p = ready_plan(dir.path(), &rust_choices());
    assert_eq!(p.review.gitignore, GitignorePlan::Keep);

    // Absent: no .gitignore at all.
    let dir = fresh_project();
    let p = ready_plan(dir.path(), &rust_choices());
    assert_eq!(p.review.gitignore, GitignorePlan::Absent);

    // Unreadable: a DIRECTORY standing where the file belongs is a
    // distinct inspection failure, never reported as an absent file.
    let dir = fresh_project();
    fs::create_dir(dir.path().join(".gitignore")).unwrap();
    let p = ready_plan(dir.path(), &rust_choices());
    assert!(matches!(
        p.review.gitignore,
        GitignorePlan::Unreadable { .. }
    ));
}

#[test]
fn rendered_content_is_byte_identical_to_the_cli_engine() {
    // The desktop generates what `apprafter app scaffold` generates:
    // the review's content must equal the shared engine's render for
    // the same inputs, placeholder image and all.
    let dir = fresh_project();
    let p = ready_plan(dir.path(), &rust_choices());
    let expected = render_application(Runtime::Rust, "my-app", "apprafter", None, &[]).unwrap();
    assert_eq!(p.review.content, expected);
    assert!(p.review.content.contains("\"my-app\""));
    assert!(p.review.content.contains("port: 8080"));
    assert!(p
        .review
        .content
        .contains("import v1alpha1 \"apprafter.io/schemas/v1alpha1\""));

    // Blank runtime → the blank template, same rule.
    let dir = fresh_project();
    let p = ready_plan(dir.path(), &choices(Runtime::Blank, "x"));
    let expected = render_application(Runtime::Blank, "x", "apprafter", None, &[]).unwrap();
    assert_eq!(p.review.content, expected);
    assert!(p.review.content.contains("blank template"));
}

#[test]
fn git_origin_choice_derives_the_same_image_ref_as_the_cli() {
    let dir = fresh_project();
    let mut ch = rust_choices();
    ch.git_origin = Some("https://github.com/ProcVue/landing".to_string());
    let p = ready_plan(dir.path(), &ch);
    let expected = render_application(
        Runtime::Rust,
        "my-app",
        "apprafter",
        Some("https://github.com/ProcVue/landing"),
        &[],
    )
    .unwrap();
    assert_eq!(p.review.content, expected);
    assert!(p.review.content.contains("ghcr.io/procvue/landing:latest"));
    assert!(p.review.content.contains("Derived from your git origin"));
    assert!(!p.review.content.contains("REPLACE-ME"));
}

// ── Typed refusals ────────────────────────────────────────────

#[test]
fn refuses_manifest_exists_and_never_replaces_it() {
    // No overwrite on the Add path — not at plan, not at generate.
    let dir = fresh_project();
    fs::create_dir(dir.path().join("apprafter")).unwrap();
    fs::write(manifest_path(dir.path()), "existing\n").unwrap();

    let refused = plan(dir.path(), &rust_choices(), &CancellationToken::new()).unwrap();
    let LocalScaffoldPrepared::Refused { why } = refused else {
        panic!("expected Refused, got {refused:?}")
    };
    let super::scaffold::NoLocalManifest::ManifestExists { path } = why else {
        panic!("expected ManifestExists, got {why:?}")
    };
    assert_eq!(path, manifest_path(dir.path()).display().to_string());
    assert_eq!(
        fs::read_to_string(manifest_path(dir.path())).unwrap(),
        "existing\n"
    );
}

#[test]
fn refuses_existing_cue_mod_and_never_removes_it() {
    // The standalone CLI removes a vendored cue.mod/; the Add path
    // refuses it instead. Both a directory AND a symlinked one are
    // the same typed refusal, and the tree survives untouched.
    let dir = fresh_project();
    let cue_mod = dir.path().join("apprafter").join("cue.mod");
    let pkg = cue_mod.join("pkg").join("apprafter.io");
    fs::create_dir_all(&pkg).unwrap();
    fs::write(pkg.join("types.cue"), "// stale vendored\n").unwrap();

    let refused = plan(dir.path(), &rust_choices(), &CancellationToken::new()).unwrap();
    let LocalScaffoldPrepared::Refused { why } = refused else {
        panic!("expected Refused, got {refused:?}")
    };
    let super::scaffold::NoLocalManifest::VendoredModule { path } = why else {
        panic!("expected VendoredModule, got {why:?}")
    };
    assert_eq!(path, cue_mod.display().to_string());
    assert!(cue_mod.exists(), "cue.mod must survive the refusal");
    assert_eq!(
        fs::read_to_string(cue_mod.join("pkg/apprafter.io/types.cue")).unwrap(),
        "// stale vendored\n"
    );
    assert!(!manifest_path(dir.path()).exists(), "nothing was generated");

    // A plain FILE named cue.mod is the same refusal.
    let dir = fresh_project();
    fs::create_dir(dir.path().join("apprafter")).unwrap();
    fs::write(dir.path().join("apprafter").join("cue.mod"), "x").unwrap();
    let refused = plan(dir.path(), &rust_choices(), &CancellationToken::new()).unwrap();
    assert!(matches!(
        refused,
        LocalScaffoldPrepared::Refused {
            why: super::scaffold::NoLocalManifest::VendoredModule { .. }
        }
    ));
}

#[test]
fn refuses_symlinked_apprafter_component_instead_of_following_it() {
    // apprafter/ as a symlink to another directory INSIDE the tree
    // — a stand-in for any target. Writing through it could land
    // outside the chosen project; the rule is to refuse, not probe
    // where it points.
    let dir = fresh_project();
    fs::create_dir(dir.path().join("elsewhere")).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(dir.path().join("elsewhere"), dir.path().join("apprafter")).unwrap();
    #[cfg(not(unix))]
    {
        // Windows directory symlinks need privileges; the fixture
        // falls back to a junction-like surrogate that still fails
        // the is_symlink check — so on non-Unix this test asserts
        // the refusal via a regular file instead (see next test).
        fs::write(dir.path().join("apprafter"), "not a dir").unwrap();
    }

    let refused = plan(dir.path(), &rust_choices(), &CancellationToken::new()).unwrap();
    #[cfg(unix)]
    assert!(matches!(
        refused,
        LocalScaffoldPrepared::Refused {
            why: super::scaffold::NoLocalManifest::Escape { .. }
        }
    ));
    #[cfg(not(unix))]
    assert!(matches!(
        refused,
        LocalScaffoldPrepared::Refused {
            why: super::scaffold::NoLocalManifest::ManifestParentBlocked { .. }
        }
    ));
    // The link itself survives; nothing was generated anywhere.
    assert!(dir.path().join("apprafter").exists());
    assert!(!dir
        .path()
        .join("elsewhere")
        .join("Application.cue")
        .exists());
}

#[test]
fn refuses_apprafter_parent_that_is_not_a_directory() {
    let dir = fresh_project();
    fs::write(dir.path().join("apprafter"), "a plain file").unwrap();
    let refused = plan(dir.path(), &rust_choices(), &CancellationToken::new()).unwrap();
    let LocalScaffoldPrepared::Refused { why } = refused else {
        panic!("expected Refused, got {refused:?}")
    };
    let super::scaffold::NoLocalManifest::ManifestParentBlocked { path } = why else {
        panic!("expected ManifestParentBlocked, got {why:?}")
    };
    assert_eq!(path, dir.path().join("apprafter").display().to_string());
    // The blocking file is untouched.
    assert_eq!(
        fs::read_to_string(dir.path().join("apprafter")).unwrap(),
        "a plain file"
    );
}

#[test]
fn refuses_project_folder_that_is_missing_or_not_a_directory() {
    let dir = fresh_project();
    let missing = dir.path().join("nope");
    let refused = plan(&missing, &rust_choices(), &CancellationToken::new()).unwrap();
    let LocalScaffoldPrepared::Refused { why } = refused else {
        panic!("expected Refused, got {refused:?}")
    };
    let super::scaffold::NoLocalManifest::ProjectMissing { path } = why else {
        panic!("expected ProjectMissing, got {why:?}")
    };
    assert_eq!(path, missing.display().to_string());

    let file_target = dir.path().join("Cargo.toml");
    let refused = plan(&file_target, &rust_choices(), &CancellationToken::new()).unwrap();
    assert!(matches!(
        refused,
        LocalScaffoldPrepared::Refused {
            why: super::scaffold::NoLocalManifest::ProjectMissing { .. }
        }
    ));
}

#[test]
fn refuses_invalid_identity_and_unknown_need_before_any_path_probe() {
    let dir = fresh_project();

    for (name, namespace) in [("", "apprafter"), ("MyApp", "apprafter"), ("ok", "Bad_NS")] {
        let mut ch = rust_choices();
        ch.name = name.to_string();
        ch.namespace = namespace.to_string();
        let refused = plan(dir.path(), &ch, &CancellationToken::new()).unwrap();
        assert!(
            matches!(
                &refused,
                LocalScaffoldPrepared::Refused {
                    why: super::scaffold::NoLocalManifest::InvalidName { .. }
                } | LocalScaffoldPrepared::Refused {
                    why: super::scaffold::NoLocalManifest::InvalidNamespace { .. }
                }
            ),
            "({name:?}, {namespace:?}) must be an identity refusal, got {refused:?}"
        );
    }

    let mut ch = rust_choices();
    ch.needs = vec!["mysql".to_string()];
    let refused = plan(dir.path(), &ch, &CancellationToken::new()).unwrap();
    let LocalScaffoldPrepared::Refused { why } = refused else {
        panic!("expected Refused, got {refused:?}")
    };
    let super::scaffold::NoLocalManifest::UnknownNeed { value, supported } = why else {
        panic!("expected UnknownNeed, got {why:?}")
    };
    assert_eq!(value, "mysql");
    assert_eq!(
        supported,
        vec!["pg".to_string(), "redis".to_string(), "disk".to_string()]
    );
}

// ── Generate: one confirmed write, truthful effects ───────────

#[test]
fn generate_writes_the_confirmed_content_once_and_rereads_it() {
    let dir = fresh_project();
    let p = ready_plan(dir.path(), &rust_choices());
    let done = generate(&p, &CancellationToken::new()).unwrap();
    let LocalScaffoldGenerated::Done { outcome } = done else {
        panic!("expected Done, got {done:?}")
    };
    assert_eq!(
        outcome.manifest_path,
        manifest_path(dir.path()).display().to_string()
    );
    assert_eq!(outcome.manifest_content, p.review.content);
    assert_eq!(
        fs::read_to_string(manifest_path(dir.path())).unwrap(),
        p.review.content,
        "the file on disk is the confirmed content"
    );
    assert_eq!(outcome.gitignore, GitignoreDone::Absent);
}

#[test]
fn generate_appends_one_line_and_preserves_existing_gitignore_entries() {
    let dir = fresh_project();
    fs::write(dir.path().join(".gitignore"), "target/\nnode_modules/\n").unwrap();
    let p = ready_plan(dir.path(), &rust_choices());
    let done = generate(&p, &CancellationToken::new()).unwrap();
    let LocalScaffoldGenerated::Done { outcome } = done else {
        panic!("expected Done, got {done:?}")
    };
    assert_eq!(outcome.gitignore, GitignoreDone::Appended);
    let content = fs::read_to_string(dir.path().join(".gitignore")).unwrap();
    assert_eq!(content, "target/\nnode_modules/\n.apprafter/local/\n");
    assert_eq!(content.matches(GITIGNORE_LOCAL_LINE).count(), 1);
}

#[test]
fn generate_keeps_a_gitignore_that_already_lists_the_line() {
    let dir = fresh_project();
    let original = "target/\n.apprafter/local/\n";
    fs::write(dir.path().join(".gitignore"), original).unwrap();
    let p = ready_plan(dir.path(), &rust_choices());
    let done = generate(&p, &CancellationToken::new()).unwrap();
    let LocalScaffoldGenerated::Done { outcome } = done else {
        panic!("expected Done, got {done:?}")
    };
    assert_eq!(outcome.gitignore, GitignoreDone::Keep);
    assert_eq!(
        fs::read_to_string(dir.path().join(".gitignore")).unwrap(),
        original
    );
}

#[cfg(unix)]
#[test]
fn generate_never_follows_a_symlinked_gitignore() {
    let dir = fresh_project();
    let outside_target = tempdir().unwrap();
    fs::write(outside_target.path().join("real.gitignore"), "keep/\n").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(
        outside_target.path().join("real.gitignore"),
        dir.path().join(".gitignore"),
    )
    .unwrap();

    let p = ready_plan(dir.path(), &rust_choices());
    assert_eq!(p.review.gitignore, GitignorePlan::SkippedSymlink);
    let done = generate(&p, &CancellationToken::new()).unwrap();
    let LocalScaffoldGenerated::Done { outcome } = done else {
        panic!("expected Done, got {done:?}")
    };
    // The manifest still generated; the gitignore effect is a
    // reported skip and the SYMLINK TARGET is untouched.
    assert!(manifest_path(dir.path()).is_file());
    assert_eq!(outcome.gitignore, GitignoreDone::SkippedSymlink);
    assert_eq!(
        fs::read_to_string(outside_target.path().join("real.gitignore")).unwrap(),
        "keep/\n",
        "no write may land outside the chosen directory"
    );
}

#[test]
fn generate_refuses_when_facts_changed_since_the_plan() {
    // A ready plan, then the world moves: an existing manifest, a
    // new cue.mod, a symlinked apprafter/ — generate re-checks and
    // refuses with the same typed arms, and writes NOTHING.
    let dir = fresh_project();
    let p = ready_plan(dir.path(), &rust_choices());

    // (a) The destination appeared since the plan.
    fs::create_dir_all(dir.path().join("apprafter")).unwrap();
    fs::write(manifest_path(dir.path()), "someone else's\n").unwrap();
    let done = generate(&p, &CancellationToken::new()).unwrap();
    assert!(matches!(
        done,
        LocalScaffoldGenerated::Refused {
            why: super::scaffold::NoLocalManifest::ManifestExists { .. }
        }
    ));
    assert_eq!(
        fs::read_to_string(manifest_path(dir.path())).unwrap(),
        "someone else's\n",
        "never overwritten"
    );
    fs::remove_file(manifest_path(dir.path())).unwrap();

    // (b) A cue.mod appeared since the plan — refused, NEVER
    // silently removed, and no manifest lands beside it.
    let cue_mod = dir.path().join("apprafter").join("cue.mod");
    fs::create_dir_all(cue_mod.join("pkg")).unwrap();
    fs::write(cue_mod.join("pkg/schema.cue"), "// vendored\n").unwrap();
    let done = generate(&p, &CancellationToken::new()).unwrap();
    assert!(matches!(
        done,
        LocalScaffoldGenerated::Refused {
            why: super::scaffold::NoLocalManifest::VendoredModule { .. }
        }
    ));
    assert!(cue_mod.exists(), "cue.mod must survive");
    assert_eq!(
        fs::read_to_string(cue_mod.join("pkg/schema.cue")).unwrap(),
        "// vendored\n"
    );
    assert!(!manifest_path(dir.path()).exists(), "nothing was generated");
    fs::remove_dir_all(&cue_mod).unwrap();

    // (c) The project folder vanished since the plan.
    let gone = tempdir().unwrap();
    let p = ready_plan(gone.path(), &rust_choices());
    let project = gone.path().to_path_buf();
    drop(gone); // the folder no longer exists
    let done = generate(&p, &CancellationToken::new()).unwrap();
    assert!(matches!(
        done,
        LocalScaffoldGenerated::Refused {
            why: super::scaffold::NoLocalManifest::ProjectMissing { .. }
        }
    ));
    assert!(!project.join("apprafter").exists());
}

#[test]
fn generate_failure_to_append_gitignore_is_reported_not_swallowed() {
    // A .gitignore that is a DIRECTORY: the review names it
    // Unreadable (never an absent file), the execute re-inspects to
    // the same unreadable state and carries out the reviewed effect
    // — a truthful `Failed`, never a silent skip. The manifest is
    // the primary effect and stays.
    let dir = fresh_project();
    fs::create_dir(dir.path().join(".gitignore")).unwrap();
    let p = ready_plan(dir.path(), &rust_choices());
    assert!(matches!(
        p.review.gitignore,
        GitignorePlan::Unreadable { .. }
    ));
    let done = generate(&p, &CancellationToken::new()).unwrap();
    let LocalScaffoldGenerated::Done { outcome } = done else {
        panic!("expected Done, got {done:?}")
    };
    assert!(manifest_path(dir.path()).is_file(), "manifest still lands");
    assert!(matches!(outcome.gitignore, GitignoreDone::Failed { .. }));
}

// ── Reviewed-only effects and the bound root ──────────────────

#[test]
fn generate_never_appends_when_the_gitignore_state_changed_since_the_plan() {
    // Reviewed ABSENT (no .gitignore), then one appears before the
    // execute: appending to it would be an append the operator
    // never reviewed. The execute leaves it untouched and reports
    // the drift; the manifest still lands (its own reviewed effect
    // held).
    let dir = fresh_project();
    let p = ready_plan(dir.path(), &rust_choices());
    assert_eq!(p.review.gitignore, GitignorePlan::Absent);
    fs::write(dir.path().join(".gitignore"), "target/\n").unwrap();

    let done = generate(&p, &CancellationToken::new()).unwrap();
    let LocalScaffoldGenerated::Done { outcome } = done else {
        panic!("expected Done, got {done:?}")
    };
    let GitignoreDone::StateChanged { planned, current } = outcome.gitignore else {
        panic!("expected StateChanged, got {:?}", outcome.gitignore)
    };
    assert_eq!(planned, "absent");
    assert_eq!(current, "append");
    assert_eq!(
        fs::read_to_string(dir.path().join(".gitignore")).unwrap(),
        "target/\n",
        "no unreviewed append — the file is untouched"
    );
    assert!(manifest_path(dir.path()).is_file());
}

#[test]
fn generate_appends_only_the_required_suffix() {
    // A .gitignore whose last line has no trailing newline: the
    // append adds exactly the missing newline + the line, and the
    // existing bytes are never rewritten.
    let dir = fresh_project();
    fs::write(dir.path().join(".gitignore"), "target/").unwrap();
    let p = ready_plan(dir.path(), &rust_choices());
    assert_eq!(p.review.gitignore, GitignorePlan::Append);

    let done = generate(&p, &CancellationToken::new()).unwrap();
    let LocalScaffoldGenerated::Done { outcome } = done else {
        panic!("expected Done, got {done:?}")
    };
    assert_eq!(outcome.gitignore, GitignoreDone::Appended);
    assert_eq!(
        fs::read_to_string(dir.path().join(".gitignore")).unwrap(),
        "target/\n.apprafter/local/\n"
    );
}

#[cfg(unix)]
#[test]
fn generate_refuses_a_project_directory_replaced_across_consent() {
    // The reviewed folder is DELETED and a fresh directory is
    // created at the same path before the execute. The plan is
    // bound to the reviewed directory (canonical path, and on Unix
    // device + inode): the stand-in is refused, nothing is written
    // into it.
    let base = tempdir().unwrap();
    let project = base.path().join("my-project");
    fs::create_dir(&project).unwrap();
    fs::write(project.join("Cargo.toml"), "[package]\n").unwrap();

    let p = ready_plan(&project, &rust_choices());

    // Move the reviewed directory aside instead of deleting it so ext4 cannot immediately reuse
    // its freed inode for the replacement directory.
    fs::rename(&project, base.path().join("my-project-replaced")).unwrap();
    fs::create_dir(&project).unwrap(); // same path, a DIFFERENT directory

    let done = generate(&p, &CancellationToken::new()).unwrap();
    let LocalScaffoldGenerated::Refused { why } = done else {
        panic!("expected Refused, got {done:?}")
    };
    let super::scaffold::NoLocalManifest::ProjectChanged { path } = why else {
        panic!("expected ProjectChanged, got {why:?}")
    };
    assert_eq!(path, project.display().to_string());
    assert!(
        !project.join("apprafter").exists(),
        "nothing was written into the stand-in directory"
    );
}

// ── Cancellation ──────────────────────────────────────────────

#[test]
fn cancelled_reads_and_writes_are_the_typed_error() {
    let dir = fresh_project();
    let cancel = CancellationToken::new();
    cancel.cancel();

    let refused = plan(dir.path(), &rust_choices(), &cancel);
    assert!(matches!(refused, Err(CoreError::Cancelled)));

    let p = ready_plan(dir.path(), &rust_choices());
    let done = generate(&p, &cancel);
    assert!(matches!(done, Err(CoreError::Cancelled)));
    assert!(
        !dir.path().join("apprafter").exists(),
        "a cancelled generate wrote nothing"
    );
}

// ── Wire shape ────────────────────────────────────────────────

#[test]
fn review_crosses_the_wire_without_the_rust_payload() {
    let dir = fresh_project();
    let p = ready_plan(dir.path(), &rust_choices());
    let v = serde_json::to_value(&p).unwrap();
    let Value::Object(map) = v else {
        panic!("object")
    };
    assert!(
        !map.contains_key("payload"),
        "the payload never crosses IPC"
    );
    let review = map.get("review").expect("the review serialises");
    assert_eq!(
        review.get("destination").and_then(Value::as_str),
        Some(manifest_path(dir.path()).to_string_lossy().as_ref())
    );
    assert_eq!(
        review.get("runtimeSlug").and_then(Value::as_str),
        Some("rust"),
        "the runtime crosses as the slug, camelCase fields"
    );
    assert_eq!(
        review
            .get("gitignore")
            .and_then(|g| g.get("gitignore"))
            .and_then(Value::as_str),
        Some("absent")
    );
}

// ── WI-1130: the standalone prepare (read-only) ───────────────

/// The legacy CLI fixture's stale vendored module: the pre-2.12
/// schema tree under `apprafter/cue.mod/`, nested directories and
/// ordinary marker files only.
fn legacy_fixture(project: &Path) {
    let pkg = project
        .join("apprafter")
        .join("cue.mod")
        .join("pkg")
        .join("apprafter.io")
        .join("schemas")
        .join("v1alpha1");
    fs::create_dir_all(&pkg).unwrap();
    fs::write(pkg.join("types.cue"), "// stale vendored\n").unwrap();
}

fn standalone_ready(
    project: &Path,
    intent: StandaloneIntent,
    ch: &LocalScaffoldChoices,
) -> StandaloneScaffoldPlan {
    match prepare_standalone(project, intent, ch, &CancellationToken::new()).unwrap() {
        StandaloneScaffoldPrepared::Ready { plan } => *plan,
        other => panic!("expected a ready standalone plan, got {other:?}"),
    }
}

/// Every path and byte beneath `root` — directories recorded as
/// `(path, None)`, files as `(path, bytes)` — so a prepare or a
/// cancel that changed ANYTHING on disk fails the comparison.
fn snapshot(root: &Path) -> Vec<(String, Option<Vec<u8>>)> {
    fn walk(dir: &Path, project: &Path, out: &mut Vec<(String, Option<Vec<u8>>)>) {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            let rel = path
                .strip_prefix(project)
                .unwrap()
                .to_string_lossy()
                .into_owned();
            if path.is_dir() {
                out.push((rel, None));
                walk(&path, project, out);
            } else {
                out.push((rel, fs::read(&path).ok()));
            }
        }
    }
    let mut out = Vec::new();
    walk(root, root, &mut out);
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

#[test]
fn standalone_create_plan_is_ready_and_reuses_the_add_facts() {
    let dir = fresh_project();
    fs::write(dir.path().join(".gitignore"), "target/\n").unwrap();

    let p = standalone_ready(dir.path(), StandaloneIntent::Create, &rust_choices());

    // The SAME render, the SAME destinations and gitignore review
    // the Add plan shows for the same choices.
    let add = ready_plan(dir.path(), &rust_choices());
    assert_eq!(p.review.content, add.review.content);
    assert_eq!(
        p.review.content,
        render_application(Runtime::Rust, "my-app", "apprafter", None, &[]).unwrap()
    );
    assert_eq!(p.review.destination, add.review.destination);
    assert_eq!(p.review.runtime_slug, "rust");
    assert_eq!(p.review.runtime_display, "Rust");
    assert_eq!(p.review.port, 8080);
    assert_eq!(p.review.gitignore, GitignorePlan::Append);
    assert!(p.review.replaces.is_none(), "a create replaces nothing");
    assert!(p.review.legacy_module.is_none());

    // Nothing was written: no apprafter/ yet, .gitignore untouched.
    assert!(!dir.path().join("apprafter").exists());
    assert_eq!(
        fs::read_to_string(dir.path().join(".gitignore")).unwrap(),
        "target/\n"
    );
}

#[test]
fn standalone_create_refuses_an_existing_manifest_without_a_plan() {
    // The default posture: an existing destination refuses without
    // a plan, exactly like the CLI does without `--force`.
    let dir = fresh_project();
    fs::create_dir(dir.path().join("apprafter")).unwrap();
    fs::write(manifest_path(dir.path()), "existing\n").unwrap();

    let refused = prepare_standalone(
        dir.path(),
        StandaloneIntent::Create,
        &rust_choices(),
        &CancellationToken::new(),
    )
    .unwrap();
    let StandaloneScaffoldPrepared::Refused { why } = refused else {
        panic!("expected Refused, got {refused:?}")
    };
    let NoStandaloneScaffold::ManifestExists { path } = why else {
        panic!("expected ManifestExists, got {why:?}")
    };
    assert_eq!(path, manifest_path(dir.path()).display().to_string());
    assert_eq!(
        fs::read_to_string(manifest_path(dir.path())).unwrap(),
        "existing\n"
    );
}

#[test]
fn standalone_replace_plan_shows_path_size_exact_bytes_and_binds_privately() {
    let dir = fresh_project();
    fs::create_dir(dir.path().join("apprafter")).unwrap();
    let old = "existing manifest bytes\n";
    fs::write(manifest_path(dir.path()), old).unwrap();

    let p = standalone_ready(dir.path(), StandaloneIntent::Replace, &rust_choices());

    // The review: concrete path, existing size, exact new bytes.
    let replaces = p.review.replaces.as_ref().expect("the replacement shows");
    assert_eq!(
        replaces.path,
        manifest_path(dir.path()).display().to_string()
    );
    assert_eq!(replaces.size_bytes, old.len() as u64);
    assert_eq!(
        p.review.content,
        render_application(Runtime::Rust, "my-app", "apprafter", None, &[]).unwrap()
    );

    // The private binding: path, identity and CONTENT of the
    // reviewed file, for the execute to re-check.
    let held = p.payload.replaces.as_ref().expect("held replacement");
    assert_eq!(held.path, manifest_path(dir.path()));
    assert_eq!(held.content, old);
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let md = fs::symlink_metadata(manifest_path(dir.path())).unwrap();
        assert_eq!(held.dev, md.dev());
        assert_eq!(held.ino, md.ino());
    }

    // The wire shows the exact NEW bytes and never the old ones,
    // and the payload never crosses.
    let json = serde_json::to_string(&p).unwrap();
    assert!(!json.contains(old), "no raw old-file contents on the wire");
    assert!(!json.contains("payload"), "the payload never crosses IPC");

    // A replace PREPARE wrote nothing.
    assert_eq!(
        fs::read_to_string(manifest_path(dir.path())).unwrap(),
        old,
        "prepare must not replace the reviewed file"
    );
}

#[test]
fn standalone_replace_refuses_when_nothing_stands_at_the_destination() {
    let dir = fresh_project();
    let refused = prepare_standalone(
        dir.path(),
        StandaloneIntent::Replace,
        &rust_choices(),
        &CancellationToken::new(),
    )
    .unwrap();
    let StandaloneScaffoldPrepared::Refused { why } = refused else {
        panic!("expected Refused, got {refused:?}")
    };
    let NoStandaloneScaffold::NothingToReplace { path } = why else {
        panic!("expected NothingToReplace, got {why:?}")
    };
    assert_eq!(path, manifest_path(dir.path()).display().to_string());
    assert!(!dir.path().join("apprafter").exists(), "nothing created");
}

#[test]
fn standalone_replace_refuses_a_destination_that_is_not_a_regular_file() {
    // A DIRECTORY standing at the destination: its content cannot
    // be bound, so no replacement review is offered and the
    // directory is untouched.
    let dir = fresh_project();
    fs::create_dir_all(manifest_path(dir.path())).unwrap();
    let refused = prepare_standalone(
        dir.path(),
        StandaloneIntent::Replace,
        &rust_choices(),
        &CancellationToken::new(),
    )
    .unwrap();
    let StandaloneScaffoldPrepared::Refused {
        why: NoStandaloneScaffold::ManifestNotRegular { path, detail },
    } = refused
    else {
        panic!("expected ManifestNotRegular, got {refused:?}")
    };
    assert_eq!(path, manifest_path(dir.path()).display().to_string());
    assert!(detail.contains("not a regular file"), "got {detail:?}");
    assert!(manifest_path(dir.path()).is_dir(), "the directory survives");

    // A symlinked destination is never followed, even when its
    // target is an ordinary file inside the project.
    let dir = fresh_project();
    fs::create_dir(dir.path().join("apprafter")).unwrap();
    fs::write(dir.path().join("apprafter").join("real.cue"), "target\n").unwrap();
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(
            dir.path().join("apprafter").join("real.cue"),
            manifest_path(dir.path()),
        )
        .unwrap();
        let refused = prepare_standalone(
            dir.path(),
            StandaloneIntent::Replace,
            &rust_choices(),
            &CancellationToken::new(),
        )
        .unwrap();
        let StandaloneScaffoldPrepared::Refused {
            why: NoStandaloneScaffold::ManifestNotRegular { detail, .. },
        } = refused
        else {
            panic!("expected ManifestNotRegular, got {refused:?}")
        };
        assert!(detail.contains("symbolic link"), "got {detail:?}");
        // The link and its target are untouched.
        assert_eq!(
            fs::read_to_string(dir.path().join("apprafter").join("real.cue")).unwrap(),
            "target\n"
        );
    }
}

#[test]
fn standalone_legacy_module_lists_the_exact_tree_and_binds_it_privately() {
    // The legacy CLI fixture — nested vendored schema tree plus an
    // existing manifest — is reviewable: the replacement names the
    // file, and the exact legacy paths appear in a deterministic
    // order.
    let dir = fresh_project();
    legacy_fixture(dir.path());
    fs::write(manifest_path(dir.path()), "// old manifest\n").unwrap();

    let p = standalone_ready(dir.path(), StandaloneIntent::Replace, &rust_choices());

    let legacy = p.review.legacy_module.as_ref().expect("the legacy tree");
    assert_eq!(
        legacy.paths,
        vec![
            "apprafter/cue.mod",
            "apprafter/cue.mod/pkg",
            "apprafter/cue.mod/pkg/apprafter.io",
            "apprafter/cue.mod/pkg/apprafter.io/schemas",
            "apprafter/cue.mod/pkg/apprafter.io/schemas/v1alpha1",
            "apprafter/cue.mod/pkg/apprafter.io/schemas/v1alpha1/types.cue",
        ]
    );

    // The observed tree is bound privately, in the same order.
    let held = p.payload.legacy_module.as_ref().expect("held legacy tree");
    assert_eq!(held.entries.len(), 6);
    assert_eq!(held.entries[0].path, "apprafter/cue.mod");
    assert_eq!(held.entries[0].kind, LegacyEntryKind::Dir);
    assert_eq!(
        held.entries.last().unwrap().path,
        "apprafter/cue.mod/pkg/apprafter.io/schemas/v1alpha1/types.cue"
    );
    assert_eq!(held.entries.last().unwrap().kind, LegacyEntryKind::File);
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        // Identity spot-check on the fixture's real file.
        let types = fs::symlink_metadata(
            dir.path()
                .join("apprafter")
                .join("cue.mod")
                .join("pkg")
                .join("apprafter.io")
                .join("schemas")
                .join("v1alpha1")
                .join("types.cue"),
        )
        .unwrap();
        assert_eq!(held.entries.last().unwrap().dev, types.dev());
        assert_eq!(held.entries.last().unwrap().ino, types.ino());
    }

    // The wire carries the relative paths but NO raw old-file
    // contents — neither the manifest's nor the vendored schema's.
    let json = serde_json::to_string(&p).unwrap();
    assert!(json.contains("apprafter/cue.mod/pkg/apprafter.io"));
    assert!(!json.contains("// stale vendored"));
    assert!(!json.contains("// old manifest"));
    assert!(!json.contains("payload"));

    // The replacement is reviewed beside the legacy listing.
    assert!(p.review.replaces.is_some());

    // Nothing was measured into a removal: the tree survives
    // byte-identical, and the old manifest stands.
    assert_eq!(
        fs::read_to_string(
            dir.path()
                .join("apprafter")
                .join("cue.mod")
                .join("pkg")
                .join("apprafter.io")
                .join("schemas")
                .join("v1alpha1")
                .join("types.cue")
        )
        .unwrap(),
        "// stale vendored\n"
    );
    assert_eq!(
        fs::read_to_string(manifest_path(dir.path())).unwrap(),
        "// old manifest\n"
    );
}

#[test]
fn standalone_create_lists_a_stale_legacy_module_too() {
    // The vendored module is the standalone scaffold's OWN concern,
    // independent of the create/replace intent: a create on the
    // legacy fixture (no manifest) still names the exact tree.
    let dir = fresh_project();
    legacy_fixture(dir.path());

    let p = standalone_ready(dir.path(), StandaloneIntent::Create, &rust_choices());
    let legacy = p.review.legacy_module.as_ref().expect("the legacy tree");
    assert_eq!(legacy.paths.len(), 6);
    assert_eq!(legacy.paths[0], "apprafter/cue.mod");
    assert!(!manifest_path(dir.path()).exists(), "nothing was written");
    assert_eq!(
        fs::read_to_string(
            dir.path()
                .join("apprafter")
                .join("cue.mod")
                .join("pkg")
                .join("apprafter.io")
                .join("schemas")
                .join("v1alpha1")
                .join("types.cue")
        )
        .unwrap(),
        "// stale vendored\n",
        "prepare removes nothing"
    );
}

#[test]
fn add_plan_still_refuses_the_legacy_module_standalone_reviews() {
    // The accepted Add behaviour is intact: the same fixture the
    // standalone reviews is still Add's typed VendoredModule
    // refusal — no flag and no widening leaks into the Add wizard.
    let dir = fresh_project();
    legacy_fixture(dir.path());
    let refused = plan(dir.path(), &rust_choices(), &CancellationToken::new()).unwrap();
    assert!(matches!(
        refused,
        LocalScaffoldPrepared::Refused {
            why: super::scaffold::NoLocalManifest::VendoredModule { .. }
        }
    ));

    // The standalone prepare reviews the same tree explicitly.
    let p = standalone_ready(dir.path(), StandaloneIntent::Create, &rust_choices());
    assert!(p.review.legacy_module.is_some());
}

#[cfg(unix)]
#[test]
fn standalone_refuses_a_legacy_module_root_that_is_a_symlink() {
    // `apprafter/cue.mod` pointing elsewhere: the removal's reach
    // cannot be known without following the link, and no read here
    // follows one — refused, target untouched.
    let dir = fresh_project();
    fs::create_dir(dir.path().join("apprafter")).unwrap();
    fs::create_dir(dir.path().join("real-mod")).unwrap();
    fs::write(dir.path().join("real-mod").join("schema.cue"), "x\n").unwrap();
    std::os::unix::fs::symlink(
        dir.path().join("real-mod"),
        dir.path().join("apprafter").join("cue.mod"),
    )
    .unwrap();

    let refused = prepare_standalone(
        dir.path(),
        StandaloneIntent::Create,
        &rust_choices(),
        &CancellationToken::new(),
    )
    .unwrap();
    let StandaloneScaffoldPrepared::Refused {
        why: NoStandaloneScaffold::LegacyModuleSymlink { path },
    } = refused
    else {
        panic!("expected LegacyModuleSymlink, got {refused:?}")
    };
    assert_eq!(
        path,
        dir.path()
            .join("apprafter")
            .join("cue.mod")
            .display()
            .to_string()
    );
    // The link and its target are untouched.
    assert!(dir.path().join("apprafter").join("cue.mod").exists());
    assert_eq!(
        fs::read_to_string(dir.path().join("real-mod").join("schema.cue")).unwrap(),
        "x\n"
    );
}

#[cfg(unix)]
#[test]
fn standalone_refuses_a_symlinked_entry_inside_the_legacy_module() {
    // An ordinary directory tree, except ONE entry beneath cue.mod
    // is a symlink: the whole prepare refuses, naming that entry —
    // it never shows a partial tree as if it were the whole one.
    let dir = fresh_project();
    legacy_fixture(dir.path());
    fs::write(dir.path().join("inside.cue"), "inside\n").unwrap();
    std::os::unix::fs::symlink(
        dir.path().join("inside.cue"),
        dir.path()
            .join("apprafter")
            .join("cue.mod")
            .join("pkg")
            .join("link.cue"),
    )
    .unwrap();

    let refused = prepare_standalone(
        dir.path(),
        StandaloneIntent::Create,
        &rust_choices(),
        &CancellationToken::new(),
    )
    .unwrap();
    let StandaloneScaffoldPrepared::Refused {
        why: NoStandaloneScaffold::LegacyModuleSymlink { path },
    } = refused
    else {
        panic!("expected LegacyModuleSymlink, got {refused:?}")
    };
    assert_eq!(
        path,
        dir.path()
            .join("apprafter")
            .join("cue.mod")
            .join("pkg")
            .join("link.cue")
            .display()
            .to_string()
    );
    assert_eq!(
        fs::read_to_string(dir.path().join("inside.cue")).unwrap(),
        "inside\n",
        "the link's target was never touched"
    );
}

#[cfg(unix)]
#[test]
fn standalone_refuses_a_legacy_entry_that_is_neither_file_nor_directory() {
    // A unix socket inside the vendored tree: measurable, but not
    // an entry whose removal this review can state as a fact.
    let dir = fresh_project();
    legacy_fixture(dir.path());
    let socket = dir
        .path()
        .join("apprafter")
        .join("cue.mod")
        .join("pkg")
        .join("app.sock");
    let _listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();

    let refused = prepare_standalone(
        dir.path(),
        StandaloneIntent::Create,
        &rust_choices(),
        &CancellationToken::new(),
    )
    .unwrap();
    let StandaloneScaffoldPrepared::Refused {
        why: NoStandaloneScaffold::LegacyModuleUnsupported { path, detail },
    } = refused
    else {
        panic!("expected LegacyModuleUnsupported, got {refused:?}")
    };
    assert_eq!(path, socket.display().to_string());
    assert!(detail.contains("neither a regular file"), "got {detail:?}");
}

#[cfg(unix)]
#[test]
fn standalone_refuses_a_legacy_tree_it_cannot_fully_measure() {
    // A directory beneath cue.mod that cannot be listed: refused
    // with the OS's own words — never reviewed as zero or partial.
    // Skips its assertion under a root user, where the permission
    // seal cannot block the read.
    use std::os::unix::fs::PermissionsExt;

    let dir = fresh_project();
    legacy_fixture(dir.path());
    let sealed = dir.path().join("apprafter").join("cue.mod").join("pkg");
    fs::set_permissions(&sealed, fs::Permissions::from_mode(0o000)).unwrap();
    let blocked = fs::read_dir(&sealed).is_err();
    if blocked {
        let refused = prepare_standalone(
            dir.path(),
            StandaloneIntent::Create,
            &rust_choices(),
            &CancellationToken::new(),
        )
        .unwrap();
        let StandaloneScaffoldPrepared::Refused {
            why: NoStandaloneScaffold::LegacyModuleUnmeasurable { path, detail },
        } = refused
        else {
            panic!("expected LegacyModuleUnmeasurable, got {refused:?}")
        };
        assert_eq!(path, sealed.display().to_string());
        assert!(!detail.is_empty());
    }
    fs::set_permissions(&sealed, fs::Permissions::from_mode(0o755)).unwrap();
}

#[test]
fn standalone_identity_refusals_come_before_any_path_fact() {
    let dir = fresh_project();
    fs::create_dir(dir.path().join("apprafter")).unwrap();
    fs::write(manifest_path(dir.path()), "existing\n").unwrap();

    // A bad name refuses as an identity refusal — the existing
    // destination is never even probed.
    let mut ch = rust_choices();
    ch.name = "MyApp".to_string();
    let refused = prepare_standalone(
        dir.path(),
        StandaloneIntent::Replace,
        &ch,
        &CancellationToken::new(),
    )
    .unwrap();
    assert!(matches!(
        refused,
        StandaloneScaffoldPrepared::Refused {
            why: NoStandaloneScaffold::InvalidName { .. }
        }
    ));

    // An unknown need is the same posture, with the closed set.
    let mut ch = rust_choices();
    ch.needs = vec!["mysql".to_string()];
    let refused = prepare_standalone(
        dir.path(),
        StandaloneIntent::Replace,
        &ch,
        &CancellationToken::new(),
    )
    .unwrap();
    let StandaloneScaffoldPrepared::Refused {
        why: NoStandaloneScaffold::UnknownNeed { value, supported },
    } = refused
    else {
        panic!("expected UnknownNeed, got {refused:?}")
    };
    assert_eq!(value, "mysql");
    assert_eq!(
        supported,
        vec!["pg".to_string(), "redis".to_string(), "disk".to_string()]
    );
}

#[test]
fn standalone_prepare_and_cancel_change_nothing_on_disk() {
    // A fixture with everything a plan could touch: an existing
    // manifest, a stale vendored module, a .gitignore with entries.
    // Neither a ready plan, a refusal nor a cancellation changes a
    // single path or byte (and this module spawns no process, so no
    // git state can move without one of those files moving).
    let dir = fresh_project();
    legacy_fixture(dir.path());
    fs::write(manifest_path(dir.path()), "existing\n").unwrap();
    fs::write(dir.path().join(".gitignore"), "target/\n").unwrap();
    let before = snapshot(dir.path());

    // Refused (Create over an existing manifest).
    let refused = prepare_standalone(
        dir.path(),
        StandaloneIntent::Create,
        &rust_choices(),
        &CancellationToken::new(),
    )
    .unwrap();
    assert!(matches!(
        refused,
        StandaloneScaffoldPrepared::Refused { .. }
    ));

    // Ready (Replace) — the plan holds facts in memory only.
    standalone_ready(dir.path(), StandaloneIntent::Replace, &rust_choices());

    // Cancelled before anything ran.
    let cancel = CancellationToken::new();
    cancel.cancel();
    let cancelled = prepare_standalone(
        dir.path(),
        StandaloneIntent::Replace,
        &rust_choices(),
        &cancel,
    );
    assert!(matches!(cancelled, Err(CoreError::Cancelled)));

    let after = snapshot(dir.path());
    assert_eq!(before, after, "prepare and cancel changed nothing");
}

#[test]
fn standalone_wire_shape_carries_the_review_and_not_the_payload() {
    // Ready: tagged, camelCase, gitignore tagged, the private
    // facts absent — a create shows neither `replaces` nor
    // `legacyModule` at all.
    let dir = fresh_project();
    let p = standalone_ready(dir.path(), StandaloneIntent::Create, &rust_choices());
    let v = serde_json::to_value(&StandaloneScaffoldPrepared::Ready { plan: Box::new(p) }).unwrap();
    let Value::Object(map) = v else {
        panic!("object")
    };
    assert_eq!(map.get("standalone").and_then(Value::as_str), Some("ready"));
    assert!(
        !map.contains_key("payload"),
        "the payload never crosses IPC"
    );
    let review = map
        .get("plan")
        .and_then(|p| p.get("review"))
        .expect("the review serialises");
    assert!(
        map.get("plan").unwrap().get("payload").is_none(),
        "the payload never crosses IPC"
    );
    assert_eq!(
        review.get("destination").and_then(Value::as_str),
        Some(manifest_path(dir.path()).to_string_lossy().as_ref())
    );
    assert_eq!(
        review.get("runtimeSlug").and_then(Value::as_str),
        Some("rust")
    );
    assert_eq!(
        review
            .get("gitignore")
            .and_then(|g| g.get("gitignore"))
            .and_then(Value::as_str),
        Some("absent")
    );
    assert!(
        review.get("replaces").is_none(),
        "a create review names no replacement"
    );
    assert!(
        review.get("legacyModule").is_none(),
        "a clean project names no legacy module"
    );

    // Refused: the typed why crosses the same way the Add path's
    // does — no plan, no facts beyond the arm's own.
    let dir = fresh_project();
    fs::create_dir(dir.path().join("apprafter")).unwrap();
    fs::write(manifest_path(dir.path()), "existing\n").unwrap();
    let refused = prepare_standalone(
        dir.path(),
        StandaloneIntent::Create,
        &rust_choices(),
        &CancellationToken::new(),
    )
    .unwrap();
    let v = serde_json::to_value(&refused).unwrap();
    assert_eq!(v["standalone"], "refused");
    assert_eq!(v["why"]["why"], "manifest_exists");
    assert_eq!(
        v["why"]["path"],
        manifest_path(dir.path()).to_string_lossy().as_ref()
    );
    assert!(v["why"].get("content").is_none(), "no bytes on a refusal");
}

#[test]
fn standalone_legacy_files_bind_their_bytes_and_an_unchanged_tree_digests_stably() {
    // The control: two prepares over an untouched legacy tree bind
    // the SAME digest for every regular file, and directories carry
    // no digest at all — the binding is deterministic, not noise.
    let dir = fresh_project();
    legacy_fixture(dir.path());

    let first = standalone_ready(dir.path(), StandaloneIntent::Create, &rust_choices());
    let second = standalone_ready(dir.path(), StandaloneIntent::Create, &rust_choices());

    let a = first.payload.legacy_module.as_ref().unwrap();
    let b = second.payload.legacy_module.as_ref().unwrap();
    assert_eq!(a.entries, b.entries, "an unchanged tree binds identically");
    let file = a.entries.last().unwrap();
    assert_eq!(file.kind, LegacyEntryKind::File);
    assert!(file.digest.is_some(), "a regular file binds its bytes");
    assert!(
        a.entries[..a.entries.len() - 1]
            .iter()
            .all(|e| e.kind == LegacyEntryKind::Dir && e.digest.is_none()),
        "directories bind no bytes"
    );
    // The wire is unchanged: paths only, never digests.
    let json = serde_json::to_string(&first).unwrap();
    assert!(!json.contains("digest"));
}

#[test]
fn standalone_a_same_length_same_inode_edit_of_a_reviewed_legacy_file_changes_the_plan() {
    // The real-gate hole, pinned: rewriting a reviewed legacy file
    // IN PLACE (same inode, same length, different bytes) must not
    // yield the same private plan — the identity binding alone
    // cannot see the edit, the digest does.
    let dir = fresh_project();
    legacy_fixture(dir.path());
    let types = dir
        .path()
        .join("apprafter")
        .join("cue.mod")
        .join("pkg")
        .join("apprafter.io")
        .join("schemas")
        .join("v1alpha1")
        .join("types.cue");

    let before = standalone_ready(dir.path(), StandaloneIntent::Create, &rust_choices());
    let held_before = before
        .payload
        .legacy_module
        .as_ref()
        .unwrap()
        .entries
        .last()
        .unwrap()
        .clone();
    let old_digest = held_before.digest.expect("a regular file binds its bytes");

    // Truncate-and-rewrite in place: same inode, same 18 bytes'
    // length, different content.
    fs::write(&types, "// STALE VENDORED\n").unwrap();
    let md = fs::symlink_metadata(&types).unwrap();
    assert_eq!(md.len(), 18, "the fixture rewrite keeps the length");

    let after = standalone_ready(dir.path(), StandaloneIntent::Create, &rust_choices());
    let held_after = after
        .payload
        .legacy_module
        .as_ref()
        .unwrap()
        .entries
        .last()
        .unwrap()
        .clone();
    let new_digest = held_after.digest.expect("a regular file binds its bytes");

    #[cfg(unix)]
    assert_eq!(
        held_before.ino, held_after.ino,
        "the edit rode the SAME inode — identity alone is blind to it"
    );
    assert_ne!(
        old_digest, new_digest,
        "the digest binds the bytes an identity check cannot see"
    );
    // The REVIEWED surface is unchanged either way: exact sorted
    // visible paths, and the digest never crosses the wire.
    assert_eq!(before.review.legacy_module, after.review.legacy_module);
    let json = serde_json::to_string(&after).unwrap();
    assert!(!json.contains("// STALE VENDORED"));
    assert!(!json.contains("digest"));
}

#[cfg(unix)]
#[test]
fn standalone_refuses_an_unreadable_legacy_file_rather_than_binding_nothing() {
    // A regular file inside the tree that cannot be opened: no
    // bytes, no digest, no plan — typed nonready, not a silent
    // entry. Skips its assertion under a root user, where the
    // permission seal cannot block the open.
    use std::os::unix::fs::PermissionsExt;

    let dir = fresh_project();
    legacy_fixture(dir.path());
    let types = dir
        .path()
        .join("apprafter")
        .join("cue.mod")
        .join("pkg")
        .join("apprafter.io")
        .join("schemas")
        .join("v1alpha1")
        .join("types.cue");
    fs::set_permissions(&types, fs::Permissions::from_mode(0o000)).unwrap();
    let blocked = fs::File::open(&types).is_err();
    if blocked {
        let refused = prepare_standalone(
            dir.path(),
            StandaloneIntent::Create,
            &rust_choices(),
            &CancellationToken::new(),
        )
        .unwrap();
        let StandaloneScaffoldPrepared::Refused {
            why: NoStandaloneScaffold::LegacyModuleUnmeasurable { path, detail },
        } = refused
        else {
            panic!("expected LegacyModuleUnmeasurable, got {refused:?}")
        };
        assert_eq!(path, types.display().to_string());
        assert!(detail.contains("could not be opened"), "got {detail:?}");
    }
    fs::set_permissions(&types, fs::Permissions::from_mode(0o644)).unwrap();
}

// ── WI-1133: the standalone generate (confirmed, held plan only) ──

fn legacy_types_cue(project: &Path) -> std::path::PathBuf {
    project
        .join("apprafter")
        .join("cue.mod")
        .join("pkg")
        .join("apprafter.io")
        .join("schemas")
        .join("v1alpha1")
        .join("types.cue")
}

fn done_outcome(
    generated: StandaloneScaffoldGenerated,
) -> super::scaffold::StandaloneScaffoldOutcome {
    let StandaloneScaffoldGenerated::Done { outcome } = generated else {
        panic!("expected Done, got {generated:?}")
    };
    outcome
}

#[test]
fn standalone_generate_create_writes_the_confirmed_bytes_and_cleans_the_reviewed_legacy_tree() {
    let dir = fresh_project();
    legacy_fixture(dir.path());
    // Siblings the cleanup must never touch: one beside the legacy
    // tree inside `apprafter/`, one at the project root.
    fs::write(
        dir.path().join("apprafter").join("keep.cue"),
        "sibling bytes\n",
    )
    .unwrap();
    fs::write(dir.path().join("notes.txt"), "root notes\n").unwrap();
    fs::write(dir.path().join(".gitignore"), "target/\n").unwrap();

    let p = standalone_ready(dir.path(), StandaloneIntent::Create, &rust_choices());
    let reviewed_paths = p.review.legacy_module.as_ref().unwrap().paths.clone();

    let outcome = done_outcome(generate_standalone(&p, &CancellationToken::new()).unwrap());

    // The manifest: created NEW, the verified confirmed bytes —
    // exactly the CLI engine's render for the same inputs.
    let ManifestDone::Created { path, content } = &outcome.manifest else {
        panic!("expected Created, got {:?}", outcome.manifest)
    };
    assert_eq!(path, &manifest_path(dir.path()).display().to_string());
    let expected = render_application(Runtime::Rust, "my-app", "apprafter", None, &[]).unwrap();
    assert_eq!(content, &expected);
    assert_eq!(
        fs::read_to_string(manifest_path(dir.path())).unwrap(),
        expected
    );

    // The cleanup: EVERY reviewed entry, deepest first — exactly
    // the review order reversed — and nothing else.
    let LegacyCleanupDone::Removed { removed } = &outcome.cleanup else {
        panic!("expected Removed, got {:?}", outcome.cleanup)
    };
    let mut deepest_first = reviewed_paths.clone();
    deepest_first.reverse();
    assert_eq!(removed, &deepest_first);
    assert!(!dir.path().join("apprafter").join("cue.mod").exists());

    // The siblings survive byte-identical.
    assert_eq!(
        fs::read_to_string(dir.path().join("apprafter").join("keep.cue")).unwrap(),
        "sibling bytes\n"
    );
    assert_eq!(
        fs::read_to_string(dir.path().join("notes.txt")).unwrap(),
        "root notes\n"
    );

    // The gitignore: the same append-only effect the CLI create
    // has — existing entries preserved, only the reviewed suffix.
    assert_eq!(outcome.gitignore, GitignoreDone::Appended);
    assert_eq!(
        fs::read_to_string(dir.path().join(".gitignore")).unwrap(),
        "target/\n.apprafter/local/\n"
    );
}

#[test]
fn standalone_generate_replace_preserves_the_old_file_until_the_new_bytes_are_ready() {
    let dir = fresh_project();
    legacy_fixture(dir.path());
    let old = "// old manifest bytes\n";
    fs::write(manifest_path(dir.path()), old).unwrap();
    // A second hard link to the reviewed manifest: the replacement
    // must never change data through it.
    let hardlink = dir.path().join("old-bytes-link");
    std::fs::hard_link(manifest_path(dir.path()), &hardlink).unwrap();

    let p = standalone_ready(dir.path(), StandaloneIntent::Replace, &rust_choices());
    let outcome = done_outcome(generate_standalone(&p, &CancellationToken::new()).unwrap());

    // The manifest: replaced, the verified confirmed bytes.
    let ManifestDone::Replaced { content, .. } = &outcome.manifest else {
        panic!("expected Replaced, got {:?}", outcome.manifest)
    };
    let expected = render_application(Runtime::Rust, "my-app", "apprafter", None, &[]).unwrap();
    assert_eq!(content, &expected);
    assert_eq!(
        fs::read_to_string(manifest_path(dir.path())).unwrap(),
        expected
    );

    // The hard link still sees the OLD bytes: the replacement
    // swapped the directory entry, it never wrote through the old
    // inode's data.
    assert_eq!(
        fs::read_to_string(&hardlink).unwrap(),
        old,
        "shared hard links must keep their data"
    );

    // The reviewed legacy tree is gone; no .gitignore existed and
    // none was created.
    assert!(!dir.path().join("apprafter").join("cue.mod").exists());
    assert_eq!(
        outcome.cleanup,
        LegacyCleanupDone::Removed {
            removed: p
                .review
                .legacy_module
                .as_ref()
                .unwrap()
                .paths
                .iter()
                .rev()
                .cloned()
                .collect()
        }
    );
    assert_eq!(outcome.gitignore, GitignoreDone::Absent);
    assert!(!dir.path().join(".gitignore").exists());
}

#[test]
fn standalone_generate_create_cannot_replace_a_manifest_that_appeared() {
    // The consent gate: the plan reviewed a CREATE; a manifest that
    // appears before the execute is refused — a previously existing
    // manifest cannot be replaced without replacement consent.
    let dir = fresh_project();
    let p = standalone_ready(dir.path(), StandaloneIntent::Create, &rust_choices());
    fs::create_dir(dir.path().join("apprafter")).unwrap();
    fs::write(manifest_path(dir.path()), "someone else's\n").unwrap();

    let done = generate_standalone(&p, &CancellationToken::new()).unwrap();
    let StandaloneScaffoldGenerated::Refused {
        why: NoStandaloneScaffold::ManifestExists { path },
    } = done
    else {
        panic!("expected ManifestExists, got {done:?}")
    };
    assert_eq!(path, manifest_path(dir.path()).display().to_string());
    assert_eq!(
        fs::read_to_string(manifest_path(dir.path())).unwrap(),
        "someone else's\n",
        "never overwritten"
    );
}

#[test]
fn standalone_generate_replace_refuses_a_same_length_edit_of_the_reviewed_manifest() {
    // The reviewed file is edited IN PLACE after the consent — same
    // length, different bytes. The old-bytes binding must refuse
    // the replacement and preserve the file exactly as found.
    let dir = fresh_project();
    let old = "original manifest bytes\n";
    let edited = "edited manifest bytes!!\n";
    assert_eq!(old.len(), edited.len());
    fs::create_dir(dir.path().join("apprafter")).unwrap();
    fs::write(manifest_path(dir.path()), old).unwrap();

    let p = standalone_ready(dir.path(), StandaloneIntent::Replace, &rust_choices());
    fs::write(manifest_path(dir.path()), edited).unwrap();

    let done = generate_standalone(&p, &CancellationToken::new()).unwrap();
    let StandaloneScaffoldGenerated::Refused {
        why: NoStandaloneScaffold::ReplacementChanged { path, .. },
    } = done
    else {
        panic!("expected ReplacementChanged, got {done:?}")
    };
    assert_eq!(path, manifest_path(dir.path()).display().to_string());
    assert_eq!(
        fs::read_to_string(manifest_path(dir.path())).unwrap(),
        edited,
        "no mutation after the changed consent — the file stands as found"
    );
    assert!(!dir.path().join("apprafter").join("cue.mod").exists());

    // A same-name swap with the SAME bytes but a fresh inode is
    // also refused (Unix identity binding).
    #[cfg(unix)]
    {
        let dir = fresh_project();
        fs::create_dir(dir.path().join("apprafter")).unwrap();
        fs::write(manifest_path(dir.path()), old).unwrap();
        let p = standalone_ready(dir.path(), StandaloneIntent::Replace, &rust_choices());
        // Write to a sibling path first and rename over so ext4 cannot reuse the
        // freed inode before the replacement is created.
        let tmp = dir.path().join("apprafter").join("Application.cue.new");
        fs::write(&tmp, old).unwrap();
        fs::rename(&tmp, manifest_path(dir.path())).unwrap();
        use std::os::unix::fs::MetadataExt;
        let now = fs::symlink_metadata(manifest_path(dir.path())).unwrap();
        let held = p.payload.replaces.as_ref().unwrap();
        assert_ne!(held.ino, now.ino(), "the fixture must swap the inode");
        let done = generate_standalone(&p, &CancellationToken::new()).unwrap();
        assert!(matches!(
            done,
            StandaloneScaffoldGenerated::Refused {
                why: NoStandaloneScaffold::ReplacementChanged { .. }
            }
        ));
        assert_eq!(fs::read_to_string(manifest_path(dir.path())).unwrap(), old);
    }
}

#[test]
fn standalone_generate_refuses_a_changed_legacy_tree_before_any_write() {
    // Same-length edit of a reviewed legacy file: the digest
    // binding refuses the whole generate before ANY effect.
    let dir = fresh_project();
    legacy_fixture(dir.path());
    let p = standalone_ready(dir.path(), StandaloneIntent::Create, &rust_choices());
    let types = legacy_types_cue(dir.path());
    fs::write(&types, "// STALE VENDORED\n").unwrap(); // same 18 bytes, same inode
    let before = snapshot(dir.path());

    let done = generate_standalone(&p, &CancellationToken::new()).unwrap();
    let StandaloneScaffoldGenerated::Refused {
        why: NoStandaloneScaffold::LegacyModuleChanged { path, detail },
    } = done
    else {
        panic!("expected LegacyModuleChanged, got {done:?}")
    };
    // The held tree names entries by their project-relative path.
    assert_eq!(
        path,
        "apprafter/cue.mod/pkg/apprafter.io/schemas/v1alpha1/types.cue"
    );
    assert!(
        detail.contains("changed after the review"),
        "got {detail:?}"
    );
    assert_eq!(before, snapshot(dir.path()), "zero writes");
    assert!(!manifest_path(dir.path()).exists());

    // An ADDED entry the review never saw: refused, tree intact.
    let dir = fresh_project();
    legacy_fixture(dir.path());
    let p = standalone_ready(dir.path(), StandaloneIntent::Create, &rust_choices());
    fs::write(
        dir.path()
            .join("apprafter")
            .join("cue.mod")
            .join("pkg")
            .join("extra.cue"),
        "extra\n",
    )
    .unwrap();
    let before = snapshot(dir.path());
    let done = generate_standalone(&p, &CancellationToken::new()).unwrap();
    let StandaloneScaffoldGenerated::Refused {
        why: NoStandaloneScaffold::LegacyModuleChanged { path, detail },
    } = done
    else {
        panic!("expected LegacyModuleChanged, got {done:?}")
    };
    assert!(detail.contains("the review never saw"), "got {detail:?}");
    assert_eq!(path, "apprafter/cue.mod/pkg/extra.cue");
    assert_eq!(before, snapshot(dir.path()), "zero writes");

    // A VANISHED entry: refused, what remains is intact.
    let dir = fresh_project();
    legacy_fixture(dir.path());
    let p = standalone_ready(dir.path(), StandaloneIntent::Create, &rust_choices());
    fs::remove_file(legacy_types_cue(dir.path())).unwrap();
    let before = snapshot(dir.path());
    let done = generate_standalone(&p, &CancellationToken::new()).unwrap();
    let StandaloneScaffoldGenerated::Refused {
        why: NoStandaloneScaffold::LegacyModuleChanged { detail, .. },
    } = done
    else {
        panic!("expected LegacyModuleChanged, got {done:?}")
    };
    assert!(detail.contains("gone"), "got {detail:?}");
    assert_eq!(before, snapshot(dir.path()), "zero writes");

    // The whole reviewed module gone: refused.
    let dir = fresh_project();
    legacy_fixture(dir.path());
    let p = standalone_ready(dir.path(), StandaloneIntent::Create, &rust_choices());
    fs::remove_dir_all(dir.path().join("apprafter").join("cue.mod")).unwrap();
    let before = snapshot(dir.path());
    let done = generate_standalone(&p, &CancellationToken::new()).unwrap();
    let StandaloneScaffoldGenerated::Refused {
        why: NoStandaloneScaffold::LegacyModuleChanged { path, detail },
    } = done
    else {
        panic!("expected LegacyModuleChanged, got {done:?}")
    };
    assert_eq!(
        path,
        dir.path()
            .join("apprafter")
            .join("cue.mod")
            .display()
            .to_string()
    );
    assert!(detail.contains("gone"), "got {detail:?}");
    assert_eq!(before, snapshot(dir.path()), "zero writes");

    // Reviewed as ABSENT, a plain FILE appears at cue.mod: the
    // unsupported-set refusal — stop, nothing written, nothing
    // removed.
    let dir = fresh_project();
    let p = standalone_ready(dir.path(), StandaloneIntent::Create, &rust_choices());
    fs::create_dir(dir.path().join("apprafter")).unwrap();
    fs::write(dir.path().join("apprafter").join("cue.mod"), "stale\n").unwrap();
    let before = snapshot(dir.path());
    let done = generate_standalone(&p, &CancellationToken::new()).unwrap();
    let StandaloneScaffoldGenerated::Refused {
        why: NoStandaloneScaffold::LegacyModuleUnsupported { path, detail },
    } = done
    else {
        panic!("expected LegacyModuleUnsupported, got {done:?}")
    };
    assert_eq!(
        path,
        dir.path()
            .join("apprafter")
            .join("cue.mod")
            .display()
            .to_string()
    );
    assert!(detail.contains("not a directory"), "got {detail:?}");
    assert_eq!(before, snapshot(dir.path()), "zero writes");
    assert_eq!(
        fs::read_to_string(dir.path().join("apprafter").join("cue.mod")).unwrap(),
        "stale\n",
        "the unreviewed module was never removed"
    );

    // Reviewed as ABSENT, a whole unreviewed TREE appears: the
    // changed-set refusal — the tree is never swept.
    let dir = fresh_project();
    let p = standalone_ready(dir.path(), StandaloneIntent::Create, &rust_choices());
    legacy_fixture(dir.path());
    let before = snapshot(dir.path());
    let done = generate_standalone(&p, &CancellationToken::new()).unwrap();
    let StandaloneScaffoldGenerated::Refused {
        why: NoStandaloneScaffold::LegacyModuleChanged { path, detail },
    } = done
    else {
        panic!("expected LegacyModuleChanged, got {done:?}")
    };
    assert_eq!(
        path,
        dir.path()
            .join("apprafter")
            .join("cue.mod")
            .display()
            .to_string()
    );
    assert!(detail.contains("appeared"), "got {detail:?}");
    assert_eq!(before, snapshot(dir.path()), "zero writes");
    assert_eq!(
        fs::read_to_string(legacy_types_cue(dir.path())).unwrap(),
        "// stale vendored\n",
        "the unreviewed tree was never removed"
    );
}

#[cfg(unix)]
#[test]
fn standalone_generate_refuses_a_project_directory_replaced_across_consent() {
    // The reviewed folder is deleted and a stand-in created at the
    // same path — even with the manifest bytes restored inside it,
    // the folder binding refuses the generate.
    let base = tempdir().unwrap();
    let project = base.path().join("my-project");
    fs::create_dir(&project).unwrap();
    fs::create_dir(project.join("apprafter")).unwrap();
    fs::write(manifest_path(&project), "original manifest bytes\n").unwrap();

    let p = standalone_ready(&project, StandaloneIntent::Replace, &rust_choices());

    // Move the reviewed directory aside instead of deleting it so ext4 cannot immediately reuse
    // its freed inode for the replacement directory.
    fs::rename(&project, base.path().join("my-project-replaced")).unwrap();
    fs::create_dir(&project).unwrap(); // same path, a DIFFERENT directory
    fs::create_dir(project.join("apprafter")).unwrap();
    fs::write(manifest_path(&project), "original manifest bytes\n").unwrap();

    let done = generate_standalone(&p, &CancellationToken::new()).unwrap();
    let StandaloneScaffoldGenerated::Refused {
        why: NoStandaloneScaffold::ProjectChanged { path },
    } = done
    else {
        panic!("expected ProjectChanged, got {done:?}")
    };
    assert_eq!(path, project.display().to_string());
    assert_eq!(
        fs::read_to_string(manifest_path(&project)).unwrap(),
        "original manifest bytes\n",
        "the stand-in was never written into"
    );
}

#[test]
fn standalone_generate_precancel_writes_nothing() {
    let dir = fresh_project();
    legacy_fixture(dir.path());
    fs::write(manifest_path(dir.path()), "existing\n").unwrap();
    fs::write(dir.path().join(".gitignore"), "target/\n").unwrap();
    let before = snapshot(dir.path());

    let cancel = CancellationToken::new();
    cancel.cancel();
    let p = standalone_ready(dir.path(), StandaloneIntent::Replace, &rust_choices());
    let done = generate_standalone(&p, &cancel);
    assert!(matches!(done, Err(CoreError::Cancelled)));
    assert_eq!(before, snapshot(dir.path()), "a pre-cancel wrote nothing");
}

#[cfg(unix)]
#[test]
fn standalone_generate_reports_a_partial_cleanup_and_preserves_the_remaining_tree() {
    // The truthful partial: the manifest's verified effect stands,
    // but the cleanup's first entry cannot be removed (its parent
    // directory is write-sealed). NOTHING else is touched — the
    // receipt names exactly what was removed (nothing) and what
    // remains (the whole reviewed tree), and the unreviewed data is
    // preserved. Skips its partial assertion under a root user,
    // where the seal cannot block the unlink.
    use std::os::unix::fs::PermissionsExt;

    let dir = fresh_project();
    legacy_fixture(dir.path());
    let sealed = legacy_types_cue(dir.path()).parent().unwrap().to_path_buf();
    let original = "// stale vendored\n";

    let p = standalone_ready(dir.path(), StandaloneIntent::Create, &rust_choices());

    fs::set_permissions(&sealed, fs::Permissions::from_mode(0o555)).unwrap();
    // Probe: can this process unlink inside the sealed directory?
    let probe = sealed.join(".probe");
    let can_unlink = fs::write(&probe, "x").is_ok() && fs::remove_file(&probe).is_ok();

    let outcome = done_outcome(generate_standalone(&p, &CancellationToken::new()).unwrap());

    fs::set_permissions(&sealed, fs::Permissions::from_mode(0o755)).unwrap();

    // The manifest effect STANDS either way — a partial cleanup is
    // never a blanket "nothing changed".
    let ManifestDone::Created { content, .. } = &outcome.manifest else {
        panic!("expected Created, got {:?}", outcome.manifest)
    };
    assert_eq!(
        content,
        &render_application(Runtime::Rust, "my-app", "apprafter", None, &[]).unwrap()
    );
    assert!(manifest_path(dir.path()).is_file());

    if can_unlink {
        // The seal does not bind this process (root): the cleanup
        // completes.
        assert!(matches!(outcome.cleanup, LegacyCleanupDone::Removed { .. }));
        assert!(!dir.path().join("apprafter").join("cue.mod").exists());
    } else {
        let LegacyCleanupDone::Partial {
            removed,
            remained,
            detail,
        } = &outcome.cleanup
        else {
            panic!("expected Partial, got {:?}", outcome.cleanup)
        };
        assert!(removed.is_empty(), "the first removal is the blocked one");
        assert_eq!(remained, &p.review.legacy_module.as_ref().unwrap().paths);
        assert!(detail.contains("could not be removed"), "got {detail:?}");
        // Every unreviewed byte preserved.
        assert!(dir.path().join("apprafter").join("cue.mod").is_dir());
        assert_eq!(
            fs::read_to_string(legacy_types_cue(dir.path())).unwrap(),
            original
        );
    }
}

#[test]
fn standalone_generate_receipt_serialises_effects_and_never_private_facts() {
    let dir = fresh_project();
    legacy_fixture(dir.path());
    let old = "// old manifest\n";
    fs::write(manifest_path(dir.path()), old).unwrap();

    let p = standalone_ready(dir.path(), StandaloneIntent::Replace, &rust_choices());
    let outcome = done_outcome(generate_standalone(&p, &CancellationToken::new()).unwrap());

    let v = serde_json::to_value(&StandaloneScaffoldGenerated::Done { outcome }).unwrap();
    assert_eq!(v["generate"], "done");
    assert_eq!(v["outcome"]["manifest"]["manifest"], "replaced");
    assert_eq!(v["outcome"]["manifest"]["content"], p.review.content);
    assert_eq!(v["outcome"]["cleanup"]["cleanup"], "removed");
    assert_eq!(v["outcome"]["gitignore"]["gitignore"], "absent");
    let json = v.to_string();
    assert!(!json.contains("payload"), "the payload never crosses IPC");
    assert!(!json.contains("digest"), "digests stay off the wire");
    assert!(!json.contains(old), "no raw old-file bytes in the receipt");
}

#[test]
fn standalone_generate_matches_the_cli_bytes_for_explicit_runtime_and_needs() {
    // The standalone generate's bytes are the CLI create's bytes:
    // the ONE shared render, an explicit runtime and an explicit
    // --needs list. With no legacy module, the receipt's cleanup is
    // plainly Absent.
    let dir = fresh_project();
    let ch = LocalScaffoldChoices {
        runtime: Runtime::Bun,
        name: "web-app".to_string(),
        namespace: "apprafter".to_string(),
        needs: vec!["redis".to_string(), "pg".to_string()],
        git_origin: None,
    };
    let p = standalone_ready(dir.path(), StandaloneIntent::Create, &ch);
    let outcome = done_outcome(generate_standalone(&p, &CancellationToken::new()).unwrap());

    let ManifestDone::Created { content, .. } = &outcome.manifest else {
        panic!("expected Created, got {:?}", outcome.manifest)
    };
    let expected = render_application(
        Runtime::Bun,
        "web-app",
        "apprafter",
        None,
        &["redis".to_string(), "pg".to_string()],
    )
    .unwrap();
    assert_eq!(content, &expected);
    assert_eq!(
        fs::read_to_string(manifest_path(dir.path())).unwrap(),
        expected
    );
    assert_eq!(outcome.cleanup, LegacyCleanupDone::Absent);
    assert!(
        dir.path()
            .join("apprafter")
            .join("cue.mod")
            .symlink_metadata()
            .is_err(),
        "no legacy module stood and none was invented"
    );
}
