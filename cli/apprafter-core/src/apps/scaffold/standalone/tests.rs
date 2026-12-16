// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! WI-1133's post-manifest cleanup facts, exercised DIRECTLY on the
//! owned helpers — deterministic fixture files, no timing tricks,
//! no root guard: the manifest→cleanup boundary recheck, and the
//! per-entry reviewed-bytes recheck the identity check cannot see
//! (an in-place save with the same inode and length, landed during
//! the manifest write, must stop the cleanup and keep the edit).

use std::fs;
use std::path::{Path, PathBuf};

use tempfile::tempdir;

use super::{
    cleanup_reviewed_legacy, legacy_boundary_mismatch, prepare_standalone, LegacyCleanupDone,
    LegacyModuleHeld, StandaloneIntent, StandaloneScaffoldPrepared,
};
use crate::apps::scaffold::LocalScaffoldChoices;
use crate::cancel::CancellationToken;
use cli_core::scaffold::Runtime;

fn rust_choices() -> LocalScaffoldChoices {
    LocalScaffoldChoices {
        runtime: Runtime::Rust,
        name: "my-app".to_string(),
        namespace: "apprafter".to_string(),
        needs: Vec::new(),
        git_origin: None,
    }
}

fn fresh_project() -> tempfile::TempDir {
    let dir = tempdir().unwrap();
    fs::write(dir.path().join("Cargo.toml"), "[package]\n").unwrap();
    dir
}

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

fn types_cue(project: &Path) -> PathBuf {
    project
        .join("apprafter")
        .join("cue.mod")
        .join("pkg")
        .join("apprafter.io")
        .join("schemas")
        .join("v1alpha1")
        .join("types.cue")
}

/// The reviewed tree as the prepare held it — real prepare, real
/// bindings (kinds, identities, SHA-256 digests).
fn held_tree(project: &Path) -> LegacyModuleHeld {
    match prepare_standalone(
        project,
        StandaloneIntent::Create,
        &rust_choices(),
        &CancellationToken::new(),
    )
    .unwrap()
    {
        StandaloneScaffoldPrepared::Ready { plan } => plan.payload.legacy_module.unwrap(),
        other => panic!("expected a ready plan, got {other:?}"),
    }
}

/// The review order of the standard fixture, shallowest first.
fn fixture_review_order() -> Vec<&'static str> {
    vec![
        "apprafter/cue.mod",
        "apprafter/cue.mod/pkg",
        "apprafter/cue.mod/pkg/apprafter.io",
        "apprafter/cue.mod/pkg/apprafter.io/schemas",
        "apprafter/cue.mod/pkg/apprafter.io/schemas/v1alpha1",
        "apprafter/cue.mod/pkg/apprafter.io/schemas/v1alpha1/types.cue",
    ]
}

#[test]
fn cleanup_stops_on_a_changed_reviewed_file_and_preserves_the_edit() {
    // The post-manifest phase, deterministic and owned: the deepest
    // NEW file is removed first, then the cleanup reaches an older
    // reviewed file that was saved in place (same entry, different
    // bytes) during the manifest write. It must stop THERE, keep
    // the edit byte-for-byte, and leave everything past the stop —
    // the changed file and every reviewed directory — untouched.
    let dir = fresh_project();
    legacy_fixture(dir.path());
    // gen.cue sorts BEFORE types.cue in the shared directory, so in
    // deepest-first (reverse-sorted) removal order types.cue is
    // taken first and gen.cue is the changed entry that stops it.
    let gen_cue = types_cue(dir.path()).parent().unwrap().join("gen.cue");
    fs::write(&gen_cue, "generated schema\n").unwrap();

    let held = held_tree(dir.path());
    assert_eq!(held.entries.len(), 7);

    // The in-place save in the manifest→cleanup window.
    fs::write(&gen_cue, "// EDITED IN PLACE\n").unwrap();

    let done = cleanup_reviewed_legacy(dir.path(), &held);
    let LegacyCleanupDone::Partial {
        removed,
        remained,
        detail,
    } = done
    else {
        panic!("expected Partial, got {done:?}")
    };
    // Deepest-first: types.cue was removed BEFORE the stop.
    assert_eq!(
        removed,
        vec!["apprafter/cue.mod/pkg/apprafter.io/schemas/v1alpha1/types.cue"]
    );
    assert_eq!(
        detail,
        format!(
            "{} no longer holds the reviewed bytes (changed after the review) — the edit is preserved",
            gen_cue.display()
        )
    );
    // The edit is preserved byte-for-byte.
    assert_eq!(
        fs::read_to_string(&gen_cue).unwrap(),
        "// EDITED IN PLACE\n"
    );
    // Nothing past the stop was touched: the changed file stands,
    // every reviewed directory stands, the module root stands.
    assert!(
        !types_cue(dir.path()).exists(),
        "types.cue was the removed entry"
    );
    assert!(dir.path().join("apprafter").join("cue.mod").is_dir());
    assert!(types_cue(dir.path()).parent().unwrap().is_dir());
    // remained is the review order's prefix — exactly the entries
    // the stop preserved, in the order the review named them: the
    // standard fixture with the removed types.cue replaced by the
    // preserved gen.cue.
    let mut expected = fixture_review_order();
    expected.pop();
    expected.push("apprafter/cue.mod/pkg/apprafter.io/schemas/v1alpha1/gen.cue");
    assert_eq!(remained, expected);
    // …and the gitignore-eligible project files were never this
    // helper's concern.
    assert!(dir.path().join("Cargo.toml").is_file());
}

#[test]
fn cleanup_stops_immediately_when_the_first_removal_target_changed() {
    // The same proof at the removal order's very first entry: a
    // changed types.cue stops the cleanup before ANY entry is
    // removed — removed stays empty, the whole reviewed tree stands,
    // the edit is preserved.
    let dir = fresh_project();
    legacy_fixture(dir.path());
    let held = held_tree(dir.path());

    fs::write(types_cue(dir.path()), "// STALE EDITED\n").unwrap();

    let done = cleanup_reviewed_legacy(dir.path(), &held);
    let LegacyCleanupDone::Partial {
        removed,
        remained,
        detail,
    } = done
    else {
        panic!("expected Partial, got {done:?}")
    };
    assert!(removed.is_empty(), "got {removed:?}");
    assert_eq!(
        detail,
        format!(
        "{} no longer holds the reviewed bytes (changed after the review) — the edit is preserved",
        types_cue(dir.path()).display()
    )
    );
    assert_eq!(
        fs::read_to_string(types_cue(dir.path())).unwrap(),
        "// STALE EDITED\n"
    );
    let expected = fixture_review_order();
    assert_eq!(remained, expected);
    assert!(dir.path().join("apprafter").join("cue.mod").is_dir());
}

#[test]
fn cleanup_of_the_reviewed_tree_still_removes_everything_when_it_matches() {
    // The control, on the same helper: an unchanged reviewed tree is
    // removed whole, deepest first.
    let dir = fresh_project();
    legacy_fixture(dir.path());
    let held = held_tree(dir.path());

    let done = cleanup_reviewed_legacy(dir.path(), &held);
    let LegacyCleanupDone::Removed { removed } = done else {
        panic!("expected Removed, got {done:?}")
    };
    let mut deepest_first = fixture_review_order();
    deepest_first.reverse();
    assert_eq!(removed, deepest_first);
    assert!(!dir.path().join("apprafter").join("cue.mod").exists());
}

#[test]
fn boundary_recheck_catches_a_tree_that_changed_at_the_manifest_cleanup_edge() {
    // The manifest→cleanup boundary, on owned files: an unchanged
    // tree passes; an entry added during the write, an in-place
    // save and a vanished module are each caught WHOLE — named in
    // the detail, with nothing removed — instead of surfacing only
    // after children were already taken.
    let dir = fresh_project();
    legacy_fixture(dir.path());
    let held = held_tree(dir.path());
    let cue_mod = dir.path().join("apprafter").join("cue.mod");
    assert_eq!(legacy_boundary_mismatch(dir.path(), &held, &cue_mod), None);

    // An entry the review never saw, present at the boundary.
    let late = dir
        .path()
        .join("apprafter")
        .join("cue.mod")
        .join("pkg")
        .join("late.cue");
    fs::write(&late, "late\n").unwrap();
    let detail = legacy_boundary_mismatch(dir.path(), &held, &cue_mod)
        .expect("an added entry must fail the boundary");
    assert!(
        detail.contains("changed after the manifest was written"),
        "got {detail:?}"
    );
    assert!(
        detail.contains("apprafter/cue.mod/pkg/late.cue"),
        "got {detail:?}"
    );
    assert!(detail.contains("nothing was removed"), "got {detail:?}");
    // The addition is preserved — the boundary removes nothing.
    assert_eq!(fs::read_to_string(&late).unwrap(), "late\n");

    // An in-place save on a reviewed file: caught by the digest the
    // boundary re-measures.
    fs::remove_file(&late).unwrap();
    fs::write(types_cue(dir.path()), "// STALE EDITED\n").unwrap();
    let detail = legacy_boundary_mismatch(dir.path(), &held, &cue_mod)
        .expect("an edited file must fail the boundary");
    assert!(
        detail.contains("changed after the review"),
        "got {detail:?}"
    );
    assert!(
        detail.contains("apprafter/cue.mod/pkg/apprafter.io/schemas/v1alpha1/types.cue"),
        "got {detail:?}"
    );
    assert_eq!(
        fs::read_to_string(types_cue(dir.path())).unwrap(),
        "// STALE EDITED\n"
    );

    // The whole reviewed module gone at the boundary: caught.
    fs::remove_dir_all(&cue_mod).unwrap();
    let detail = legacy_boundary_mismatch(dir.path(), &held, &cue_mod)
        .expect("a vanished module must fail the boundary");
    assert!(
        detail.contains("is gone after the manifest was written"),
        "got {detail:?}"
    );
    assert!(detail.contains("nothing was removed"), "got {detail:?}");
}
