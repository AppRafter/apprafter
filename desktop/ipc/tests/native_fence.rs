// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! WI-798: the D5 non-release store fence (B77), pinned from outside the app crate beside
//! its accepted siblings. The production leaf (`src-tauri/src/native_fence.rs`, mounted
//! through `env.rs`) runs here over owned fixtures: every store and sandbox is a directory
//! this test created under `tempfile`, the build flavour is an injected predicate, and
//! nothing reads the process environment. No real store, cluster or host resource is
//! touched — the leaf `canonicalize`s only its own fixtures.

#[path = "../../src-tauri/src/native_fence.rs"]
pub mod native_fence;

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use serde_json::Value;

use native_fence::{gate, LIVE_READS_OFF, OUTSIDE_SANDBOX};

/// The release flavour: B77 does not fence it, whatever the inputs are.
const RELEASE: bool = false;

/// The development flavours B77 fences: debug assertions (`true` here stands for a plain
/// debug build) and the test-build feature alike — the injected predicate pins every case
/// separately from the compile boundary `env::fence_enforced` derives in the app crate.
const DEVELOPMENT: bool = true;

/// One sandbox value pointing at `root`.
fn sandbox(root: &Path) -> Option<OsString> {
    Some(OsString::from(root.display().to_string()))
}

/// `root` plus `rest`, created, as a store path.
fn store(root: &Path, rest: &[&str]) -> PathBuf {
    let mut path = root.to_path_buf();
    for part in rest {
        path = path.join(part);
    }
    std::fs::create_dir_all(&path).unwrap();
    path
}

/// `path` as the raw value `gate` takes.
fn value(path: &Path) -> Option<OsString> {
    Some(OsString::from(path.display().to_string()))
}

/// The refusal is the typed `outside_sandbox` one: the exact code, help present, no causes
/// and no fields.
fn assert_refused(gated: Result<(), apprafter_core::UiError>) {
    let refusal = gated.expect_err("the store must be refused");
    assert_eq!(
        refusal.code.as_deref(),
        Some(OUTSIDE_SANDBOX),
        "{refusal:?}"
    );
    assert!(
        refusal
            .help
            .as_deref()
            .unwrap_or_default()
            .contains("APPRAFTER_SANDBOX"),
        "{refusal:?}"
    );
    assert!(refusal.causes.is_empty(), "{refusal:?}");
    assert!(refusal.fields.is_empty(), "{refusal:?}");
}

#[test]
fn the_refusal_code_and_the_startup_line_are_the_two_exact_strings() {
    assert_eq!(OUTSIDE_SANDBOX, "apprafter::desktop::outside_sandbox");
    assert_eq!(
        LIVE_READS_OFF,
        "live reads and notifications are off: this development build reads clusters only of a \
         store inside APPRAFTER_SANDBOX"
    );
}

#[test]
fn a_release_flavour_gates_nothing_at_all() {
    // No sandbox, an empty one, a sibling and a missing store: a release build reads none
    // of it — `gate` answers before any variable or path is looked at.
    for sandbox in [None, Some(OsString::new())] {
        assert!(
            gate(RELEASE, Path::new("/never/probed"), sandbox.as_deref()).is_ok(),
            "{sandbox:?}"
        );
    }
    let scratch = tempfile::tempdir().unwrap();
    let sb = scratch.path().join("sb");
    assert!(
        gate(
            RELEASE,
            &scratch.path().join("sb-evil").join("store"),
            value(&sb).as_deref()
        )
        .is_ok(),
        "a release build refuses nothing"
    );
}

#[test]
fn an_unset_empty_or_blank_sandbox_refuses_a_development_read() {
    let scratch = tempfile::tempdir().unwrap();
    let store = store(&scratch.path().join("sb"), &["store"]);
    for sandbox in [
        None,
        Some(OsString::new()),
        // A list with only empty entries names no directory at all.
        Some(OsString::from("::")),
    ] {
        assert_refused(gate(DEVELOPMENT, &store, sandbox.as_deref()));
    }
}

#[test]
fn the_refusal_keeps_the_existing_ui_error_shape_on_the_wire() {
    let refusal = gate(DEVELOPMENT, Path::new("/missing/store"), None).unwrap_err();
    let wire = serde_json::to_value(&refusal).unwrap();
    assert_eq!(
        wire["code"],
        Value::String(OUTSIDE_SANDBOX.into()),
        "{wire}"
    );
    assert_eq!(wire["fields"], serde_json::json!({}), "{wire}");
    assert_eq!(
        wire["causes"],
        Value::Array(Vec::new()),
        "a refusal carries no cause chain"
    );
}

#[test]
fn a_store_inside_the_sandbox_opens_in_a_development_build() {
    let scratch = tempfile::tempdir().unwrap();
    let sb = scratch.path().join("sb");
    let deep = store(&sb, &["walk", "store"]);
    assert!(
        gate(DEVELOPMENT, &deep, sandbox(&sb).as_deref()).is_ok(),
        "nesting opens"
    );
    // The sandbox root itself contains itself.
    assert!(
        gate(DEVELOPMENT, &sb, sandbox(&sb).as_deref()).is_ok(),
        "the root is inside itself"
    );
}

#[test]
fn a_prefix_sibling_or_a_plain_outside_store_refuses() {
    let scratch = tempfile::tempdir().unwrap();
    let sb = scratch.path().join("sb");
    let sibling = store(&scratch.path().join("sb-evil"), &["store"]);
    assert_refused(gate(DEVELOPMENT, &sibling, sandbox(&sb).as_deref()));
    let outside = store(&scratch.path().join("elsewhere"), &["store"]);
    assert_refused(gate(DEVELOPMENT, &outside, sandbox(&sb).as_deref()));
}

/// Symlinks are Unix fixtures; the containment they probe is platform-shape anyway.
#[cfg(unix)]
#[test]
fn a_symlink_that_escapes_refuses_and_one_that_stays_inside_opens() {
    use std::os::unix::fs::symlink;

    let scratch = tempfile::tempdir().unwrap();
    let sb = scratch.path().join("sb");
    std::fs::create_dir_all(&sb).unwrap();
    // `sb/out` leads outside `sb`: the read through it is refused, and the link proves
    // the fence saw through it (what it canonicalized left `sb`).
    let fugitive = scratch.path().join("elsewhere");
    std::fs::create_dir_all(fugitive.join("store")).unwrap();
    symlink(&fugitive, sb.join("out")).unwrap();
    let escaped = sb.join("out").join("store");
    assert_refused(gate(DEVELOPMENT, &escaped, sandbox(&sb).as_deref()));
    assert!(!std::fs::canonicalize(&escaped).unwrap().starts_with(&sb));
    // `sb/in` stays inside `sb`: the read through it opens.
    let real = store(&sb, &["real"]);
    symlink(&real, sb.join("in")).unwrap();
    assert!(
        gate(DEVELOPMENT, &sb.join("in"), sandbox(&sb).as_deref()).is_ok(),
        "a link resolved inside the sandbox opens"
    );
    // A sandbox root that is itself a link still fences: the root resolves first.
    let elsewhere = scratch.path().join("real-sb");
    std::fs::create_dir_all(&elsewhere).unwrap();
    let linked_root = scratch.path().join("sb-link");
    symlink(&elsewhere, &linked_root).unwrap();
    let inside = store(&elsewhere, &["store"]);
    assert!(
        gate(DEVELOPMENT, &inside, value(&linked_root).as_deref()).is_ok(),
        "a linked sandbox root fences its own target"
    );
}

#[test]
fn a_missing_store_or_a_missing_sandbox_root_is_denied_in_a_development_build() {
    let scratch = tempfile::tempdir().unwrap();
    let sb = scratch.path().join("sb");
    let real = store(&scratch.path().join("real"), &["store"]);
    // The store does not resolve: fail closed, though the sandbox is fine.
    assert_refused(gate(
        DEVELOPMENT,
        &scratch.path().join("absent"),
        sandbox(&sb).as_deref(),
    ));
    // The root does not resolve: it grants nothing.
    assert_refused(gate(DEVELOPMENT, &real, sandbox(&sb).as_deref()));
}

#[test]
fn the_fence_accepts_any_listed_root_and_denies_only_the_bad_ones() {
    let scratch = tempfile::tempdir().unwrap();
    let first = scratch.path().join("first");
    let second = scratch.path().join("second");
    let inside = store(&second, &["store"]);
    let list = std::env::join_paths([&first, &second]).unwrap();
    assert!(
        gate(DEVELOPMENT, &inside, Some(list.as_os_str())).is_ok(),
        "a missing first root does not deny a good second one"
    );
    let elsewhere = store(&scratch.path().join("elsewhere"), &["store"]);
    let list = std::env::join_paths([&second, &first]).unwrap();
    assert_refused(gate(DEVELOPMENT, &elsewhere, Some(list.as_os_str())));
    // Empty entries between roots are not directories of their own.
    let list = std::env::join_paths([std::ffi::OsStr::new(""), second.as_os_str()]).unwrap();
    assert!(gate(DEVELOPMENT, &inside, Some(list.as_os_str())).is_ok());
}
