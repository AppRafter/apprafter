// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! WI-804/WI-868: the native startup runtime choice and the ADR 0072 no-cache startup,
//! pinned from outside the app crate beside its accepted siblings. Three production
//! leaves are mounted whole (`src-tauri/src/native_runtime_paths.rs`,
//! `native_runtime_privacy.rs`, `native_kube_cache_retirement.rs`); every base path is a
//! directory this test created under `tempfile`; the tests compose the real selector
//! ([`choose_runtime`]) with the real startup helper ([`prepare_no_cache_startup`]) —
//! the session fixture and the local-data fixture are the two selector outputs, never a
//! hand-built shape. No environment variable, home path, host resource or process is
//! touched; the only permission seams are cli-core's own `control` (through the leaves)
//! and the `pretend` fake-owner fixture. The retirement leaf's own suite (WI-864, 25
//! tests) already pins the sweep's mechanics; these tests pin the STARTUP WIRING:
//! - the session's runtime dir is the app's own child of it; a data-dir override
//!   instance's child keeps the `.t<hash>` suffix: runtimes never collide;
//! - the runtime chain is prepared ALONE — app child and run made owner-only below an
//!   existing base, a first launch's missing local base made owner-only from the nearest
//!   trusted ancestor — and NO kube-cache directory is created, because the cache is
//!   retired, not reused;
//! - a missing session base, a symlinked base or chain component, a malformed runtime
//!   dir: refused, nothing made, nothing followed;
//! - the FIRST start through the helper: the current runtime's legacy cache path becomes
//!   a retained empty ordinary owner-only tombstone, the marker stands under the
//!   context's config root, and a missing fallback stays absent with no fallback chain
//!   conjured; the SECOND start is idempotent (already-retired, marker retained, modes
//!   and bytes unchanged);
//! - an existing fallback cache directory (kubectl's native 0660 files included, inside
//!   private parents) is retired to a tombstone with its removed count, siblings
//!   untouched; an identical local-data fallback is retired once, deduped;
//! - an unsafe fallback entry refuses the startup naming its stage, with no global
//!   rollback claim — the earlier current retirement may already stand; an unsafe
//!   existing marker (a directory) refuses the marker stage and is never healed;
//! - the marker is the context's immutable snapshot: under the config root, independent
//!   of the chosen runtime and of any runtime override, never under the local data dir
//!   or the home directory.

#[path = "../../src-tauri/src/native_kube_cache_retirement.rs"]
// The mounted leaf's `cfg(test)` testing seams serve the leaf's own crate's unit tests;
// this harness never calls them (its partial-count mechanics are that suite's, not
// re-tested here).
#[allow(dead_code)]
pub mod native_kube_cache_retirement;
#[path = "../../src-tauri/src/native_runtime_paths.rs"]
pub mod native_runtime_paths;
#[path = "../../src-tauri/src/native_runtime_privacy.rs"]
pub mod native_runtime_privacy;

#[cfg(unix)]
use std::fs;
#[cfg(unix)]
use std::path::{Path, PathBuf};

use apprafter_core::context::Context;
#[cfg(unix)]
use cli_core::kubectl_cache::validate_existing_marker;
#[cfg(unix)]
use cli_core::owner_only::pretend;

#[cfg(unix)]
use native_kube_cache_retirement::{Retirement, RetirementStop};
use native_runtime_paths::{
    app_runtime_child, choose_runtime, kube_cache_path, RuntimeSource, APP_RUNTIME_CHILD,
};
#[cfg(unix)]
use native_runtime_paths::{
    prepare_no_cache_startup, prepare_runtime_chain, ChosenRuntime, StartupPrep, StartupStop,
};

/// The configured identifier, before an override's suffix (tauri.conf.json5's).
const BASE_IDENTIFIER: &str = "dev.apprafter.desktop";

/// One owned runtime fixture: the temp root (kept alive by the field), the composed
/// selector output (`chosen`), its base, runtime dir and legacy cache path, and the
/// app's local data dir the known fallback hangs from. `base` and `local` exist at the
/// normal `0755` parent shape; everything below them is missing.
#[cfg(unix)]
struct Fixture {
    _root: tempfile::TempDir,
    chosen: ChosenRuntime,
    base: PathBuf,
    runtime: PathBuf,
    cache: PathBuf,
    local: PathBuf,
    fallback: PathBuf,
}

/// The session selector's output: `base` is the session runtime dir, the app child and
/// the run dir under it missing; the local data dir (the known fallback's base) exists
/// beside it, empty.
#[cfg(unix)]
fn session_fixture() -> Fixture {
    let root = tempfile::tempdir().unwrap();
    let base = root.path().join("run");
    normal_parent_dir(&base);
    let local = root.path().join("local");
    normal_parent_dir(&local);
    let chosen = choose_runtime(
        Some(&base),
        &local,
        &app_runtime_child(BASE_IDENTIFIER, BASE_IDENTIFIER),
    );
    let runtime = chosen.dir.clone();
    let cache = kube_cache_path(&chosen);
    let fallback = local.join("run").join("kube-cache");
    Fixture {
        _root: root,
        chosen,
        base,
        runtime,
        cache,
        local,
        fallback,
    }
}

/// The local-data selector's output: `base` is the app's existing local data dir, the
/// run dir under it missing; the known fallback is the SAME path as the current cache.
#[cfg(unix)]
fn local_fixture() -> Fixture {
    let root = tempfile::tempdir().unwrap();
    let base = root.path().join("local-data");
    normal_parent_dir(&base);
    let chosen = choose_runtime(
        None,
        &base,
        &app_runtime_child(BASE_IDENTIFIER, BASE_IDENTIFIER),
    );
    let runtime = chosen.dir.clone();
    let cache = kube_cache_path(&chosen);
    let fallback = cache.clone();
    let local = base.clone();
    Fixture {
        _root: root,
        chosen,
        base,
        runtime,
        cache,
        local,
        fallback,
    }
}

/// A normal `0755` parent: this account's, writable by no one else — whatever the
/// process umask would have made of it.
#[cfg(unix)]
fn normal_parent_dir(path: &std::path::Path) {
    use std::os::unix::fs::PermissionsExt;
    fs::create_dir(path).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

/// The permission bits of `path`, the link itself never followed.
#[cfg(unix)]
fn mode(path: &std::path::Path) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    fs::symlink_metadata(path).unwrap().permissions().mode() & 0o7777
}

/// `PrivacyStop` carries an `io::Error` (no derived `Debug`): its own words for panics.
#[cfg(unix)]
fn chain_stop(stop: native_runtime_privacy::PrivacyStop) -> String {
    match stop {
        native_runtime_privacy::PrivacyStop::Refused(r) => format!("refused {r:?}"),
        native_runtime_privacy::PrivacyStop::Io(e) => format!("io error {e}"),
    }
}

/// A private (owner-only) directory — and every missing directory above it — whatever
/// the process umask would have made; only `path` itself is set to `0700`.
#[cfg(unix)]
fn private_dir(path: &std::path::Path) {
    use std::os::unix::fs::PermissionsExt;
    fs::create_dir_all(path).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
}

/// An owned context whose config root is its own temp dir: the marker's snapshot sits
/// under `<config root>/run/kubectl-no-cache`, under no runtime, local-data dir or home.
#[cfg(unix)]
struct OwnedContext {
    _config: tempfile::TempDir,
    context: Context,
    marker: PathBuf,
}

#[cfg(unix)]
fn owned_context() -> OwnedContext {
    let config = tempfile::tempdir().unwrap();
    let context = Context::for_desktop(config.path().join("config"), "http://127.0.0.1:1");
    let marker = config
        .path()
        .join("config")
        .join("run")
        .join("kubectl-no-cache");
    OwnedContext {
        _config: config,
        context,
        marker,
    }
}

/// The marker file's honest shape: an existing, empty, ordinary, strictly valid file.
#[cfg(unix)]
fn assert_retained_marker(path: &Path) {
    let metadata = fs::metadata(path).unwrap();
    assert!(metadata.is_file(), "{path:?} must stay an ordinary file");
    assert_eq!(metadata.len(), 0, "{path:?} must stay empty");
    validate_existing_marker(path).unwrap_or_else(|e| panic!("{path:?}: {e}"));
}

#[test]
fn a_session_runtime_is_the_apps_own_child_of_it() {
    let root = tempfile::tempdir().unwrap();
    let session = root.path().join("run").join("user").join("1000");
    let local = root.path().join("local");
    let chosen = choose_runtime(Some(&session), &local, APP_RUNTIME_CHILD);
    assert_eq!(chosen.base, session);
    assert_eq!(chosen.dir, session.join(APP_RUNTIME_CHILD).join("run"));
    assert_eq!(chosen.source, RuntimeSource::Session);
    // The session path is Tauri's word for it: selection joins names, it probes nothing.
    assert!(!session.exists());
}

#[test]
fn without_a_session_runtime_the_local_data_dir_is_chosen_without_probing() {
    let root = tempfile::tempdir().unwrap();
    // Neither the local data dir nor anything above it exists: the macOS and Windows
    // shape (and a Linux session without a runtime dir) is a pure join, no probe.
    let local = root.path().join("never-made").join("apprafter-desktop");
    let chosen = choose_runtime(None, &local, APP_RUNTIME_CHILD);
    assert_eq!(chosen.base, local);
    assert_eq!(chosen.dir, local.join("run"));
    assert_eq!(chosen.source, RuntimeSource::LocalData);
}

#[test]
fn an_override_instances_child_keeps_the_identifiers_suffix_and_isolates_runtimes() {
    // The default instance: the package name alone.
    assert_eq!(
        app_runtime_child(BASE_IDENTIFIER, BASE_IDENTIFIER),
        APP_RUNTIME_CHILD
    );
    // An override instance: the same child, with the suffix the identifier carries.
    let overridden = format!("{BASE_IDENTIFIER}.t0123456789abcdef");
    assert_eq!(
        app_runtime_child(BASE_IDENTIFIER, &overridden),
        "apprafter-desktop.t0123456789abcdef"
    );
    let root = tempfile::tempdir().unwrap();
    let session = root.path().join("run");
    let local = root.path().join("local");
    let plain = choose_runtime(Some(&session), &local, APP_RUNTIME_CHILD);
    let mine = choose_runtime(
        Some(&session),
        &local,
        "apprafter-desktop.t0123456789abcdef",
    );
    let another = choose_runtime(
        Some(&session),
        &local,
        "apprafter-desktop.tfedcba9876543210",
    );
    assert_ne!(plain.dir, mine.dir);
    assert_ne!(mine.dir, another.dir);
    assert_ne!(plain.dir, another.dir);
    // The retired legacy paths are as isolated as the runtimes.
    assert_ne!(kube_cache_path(&mine), kube_cache_path(&another));
}

// ---------------------------------------------------------------------
// The runtime chain, prepared ALONE: no kube-cache directory is made.
// ---------------------------------------------------------------------

#[test]
#[cfg(unix)]
fn a_missing_session_chain_is_made_owner_only_below_its_existing_base_and_no_cache_is_made() {
    let f = session_fixture();
    prepare_runtime_chain(&f.chosen)
        .unwrap_or_else(|stop| panic!("the chain must prepare: {}", chain_stop(stop)));
    assert_eq!(mode(&f.base.join(APP_RUNTIME_CHILD)), 0o700);
    assert_eq!(mode(&f.runtime), 0o700);
    // The cache is retired, not reused: the chain preparation makes NO cache directory.
    assert!(!f.cache.exists(), "no kube-cache dir may be created");
    // Already in place: judged again, nothing changed.
    prepare_runtime_chain(&f.chosen)
        .unwrap_or_else(|stop| panic!("the chain must prepare: {}", chain_stop(stop)));
    assert_eq!(mode(&f.runtime), 0o700);
    assert!(!f.cache.exists());
}

#[test]
#[cfg(unix)]
fn a_first_launch_local_base_is_made_owner_only_from_the_nearest_trusted_ancestor() {
    let root = tempfile::tempdir().unwrap();
    // The base itself is missing on a first launch: the selector still names the chain,
    // and preparation makes it owner-only from the nearest existing ancestor — here the
    // temp root — creating nothing above the base's own chain.
    let local = root.path().join("local-data").join("apprafter-desktop");
    let chosen = choose_runtime(
        None,
        &local,
        &app_runtime_child(BASE_IDENTIFIER, BASE_IDENTIFIER),
    );
    prepare_runtime_chain(&chosen)
        .unwrap_or_else(|stop| panic!("the chain must prepare: {}", chain_stop(stop)));
    assert_eq!(mode(&local), 0o700);
    assert_eq!(mode(&chosen.dir), 0o700);
    assert!(!kube_cache_path(&chosen).exists());
    // Nothing was created above the made base, and a second start judges it again.
    assert_eq!(fs::read_dir(root.path()).unwrap().count(), 1);
    prepare_runtime_chain(&chosen)
        .unwrap_or_else(|stop| panic!("the chain must prepare: {}", chain_stop(stop)));
    assert_eq!(mode(&chosen.dir), 0o700);
}

#[test]
#[cfg(unix)]
fn a_local_chain_on_an_existing_base_prepares_without_touching_the_base() {
    let f = local_fixture();
    assert_eq!(mode(&f.base), 0o755);
    prepare_runtime_chain(&f.chosen)
        .unwrap_or_else(|stop| panic!("the chain must prepare: {}", chain_stop(stop)));
    // The base stands exactly as the OS gave it: never chmodded, never tightened.
    assert_eq!(mode(&f.base), 0o755);
    assert_eq!(mode(&f.runtime), 0o700);
    assert!(!f.cache.exists());
}

#[test]
#[cfg(unix)]
fn a_missing_session_base_refuses_and_makes_nothing() {
    let root = tempfile::tempdir().unwrap();
    let missing = root.path().join("no-session");
    let chosen = choose_runtime(
        Some(&missing),
        &root.path().join("local"),
        APP_RUNTIME_CHILD,
    );
    match prepare_runtime_chain(&chosen).unwrap_err() {
        native_runtime_privacy::PrivacyStop::Refused(
            native_runtime_privacy::ChainRefusal::MissingBase,
        ) => {}
        other => panic!("expected MissingBase, got {}", chain_stop(other)),
    }
    // A session base is Tauri's word for what exists: it is never conjured.
    assert!(!missing.exists());
    assert!(!chosen.dir.exists());
}

#[test]
#[cfg(unix)]
fn a_symlinked_session_base_refuses_and_is_never_canonicalized_through() {
    let root = tempfile::tempdir().unwrap();
    let decoy = root.path().join("decoy");
    fs::create_dir(&decoy).unwrap();
    let base = root.path().join("run");
    std::os::unix::fs::symlink(&decoy, &base).unwrap();
    let chosen = choose_runtime(Some(&base), &root.path().join("local"), APP_RUNTIME_CHILD);
    match prepare_runtime_chain(&chosen).unwrap_err() {
        native_runtime_privacy::PrivacyStop::Refused(
            native_runtime_privacy::ChainRefusal::NotADirectory(
                native_runtime_privacy::ChainPart::Base,
            ),
        ) => {}
        other => panic!(
            "expected the base's link refusal, got {}",
            chain_stop(other)
        ),
    }
    assert_eq!(fs::read_dir(&decoy).unwrap().count(), 0);
}

#[test]
#[cfg(unix)]
fn a_symlinked_chain_component_is_refused_and_never_followed() {
    // The runtime dir itself a link to a decoy outside the chain: refused, and the decoy
    // gains nothing.
    let f = session_fixture();
    let decoy = f.base.join("decoy");
    fs::create_dir(&decoy).unwrap();
    private_dir(f.runtime.parent().unwrap());
    std::os::unix::fs::symlink(&decoy, &f.runtime).unwrap();
    match prepare_runtime_chain(&f.chosen).unwrap_err() {
        native_runtime_privacy::PrivacyStop::Refused(
            native_runtime_privacy::ChainRefusal::NotADirectory(
                native_runtime_privacy::ChainPart::Runtime,
            ),
        ) => {}
        other => panic!(
            "expected the runtime link refusal, got {}",
            chain_stop(other)
        ),
    }
    assert_eq!(fs::read_dir(&decoy).unwrap().count(), 0);
    // The app's own child, the same: judged where it is, never followed.
    let f = session_fixture();
    let outside = f._root.path().join("outside");
    fs::create_dir(&outside).unwrap();
    std::os::unix::fs::symlink(&outside, f.base.join(APP_RUNTIME_CHILD)).unwrap();
    match prepare_runtime_chain(&f.chosen).unwrap_err() {
        native_runtime_privacy::PrivacyStop::Refused(
            native_runtime_privacy::ChainRefusal::NotADirectory(
                native_runtime_privacy::ChainPart::AppChild,
            ),
        ) => {}
        other => panic!(
            "expected the app-child link refusal, got {}",
            chain_stop(other)
        ),
    }
    assert!(f.base.join(APP_RUNTIME_CHILD).exists()); // the link stands
}

#[test]
#[cfg(unix)]
fn a_malformed_runtime_dir_is_refused_and_left_alone() {
    let f = session_fixture();
    fs::create_dir(f.base.join(APP_RUNTIME_CHILD)).unwrap();
    fs::write(&f.runtime, b"i am not a runtime").unwrap();
    match prepare_runtime_chain(&f.chosen).unwrap_err() {
        native_runtime_privacy::PrivacyStop::Refused(
            native_runtime_privacy::ChainRefusal::NotADirectory(
                native_runtime_privacy::ChainPart::Runtime,
            ),
        ) => {}
        other => panic!(
            "expected the malformed runtime refusal, got {}",
            chain_stop(other)
        ),
    }
    assert_eq!(fs::read(&f.runtime).unwrap(), b"i am not a runtime");
}

// ---------------------------------------------------------------------
// The one startup helper: chain, current tombstone, fallback, shared marker.
// ---------------------------------------------------------------------

/// A first start through the helper: the runtime chain stands, the current legacy cache
/// path is a retained empty ordinary owner-only tombstone, the shared marker stands
/// under the context's config root, and a MISSING fallback stays absent with its chain
/// never conjured.
#[test]
#[cfg(unix)]
fn a_first_start_tombstones_the_current_cache_prepares_the_marker_and_leaves_a_missing_fallback_absent(
) {
    let f = session_fixture();
    let owned = owned_context();
    let prep: StartupPrep = prepare_no_cache_startup(&f.chosen, &f.local, &owned.context)
        .unwrap_or_else(|e| panic!("the first start must succeed: {e:?}"));
    // The current runtime's cache path is the tombstone: an empty ordinary owner-only
    // file, strictly valid, retained.
    assert_eq!(prep.current, Retirement::TombstoneEnsured);
    assert_eq!(prep.marker_path, owned.marker);
    assert_retained_marker(&f.cache);
    #[cfg(unix)]
    assert_eq!(mode(&f.cache), 0o600, "the tombstone is owner-only");
    // The runtime chain is the only directory structure made.
    assert_eq!(mode(&f.runtime), 0o700);
    // The missing fallback stays absent: no fallback chain conjured for inspection.
    assert_eq!(prep.fallback, Some(Retirement::Absent));
    assert!(!f.fallback.exists());
    assert!(
        !f.local.join("run").exists(),
        "no fallback chain is created"
    );
    // The marker lives under the context's config root — never under the runtime or the
    // local data dir — and is independent of both.
    let marker_text = owned.marker.display().to_string();
    assert!(
        owned.marker.starts_with(owned._config.path()),
        "{marker_text}"
    );
    assert!(!owned.marker.starts_with(&f.chosen.dir));
    assert!(!owned.marker.starts_with(&f.local));
}

/// A second start is idempotent: the tombstone reads already-retired, the marker is
/// retained with its bytes and modes unchanged.
#[test]
#[cfg(unix)]
fn a_second_start_is_idempotent_over_the_tombstone_and_the_marker() {
    let f = session_fixture();
    let owned = owned_context();
    let first = prepare_no_cache_startup(&f.chosen, &f.local, &owned.context).unwrap();
    assert_eq!(first.current, Retirement::TombstoneEnsured);
    let marker_bytes = fs::read(&owned.marker).unwrap();
    let marker_mode = mode(&owned.marker);
    let second = prepare_no_cache_startup(&f.chosen, &f.local, &owned.context)
        .unwrap_or_else(|e| panic!("the second start must succeed: {e:?}"));
    assert_eq!(second.current, Retirement::AlreadyRetired);
    assert_eq!(second.fallback, Some(Retirement::Absent));
    assert_eq!(second.marker_path, first.marker_path);
    assert_retained_marker(&f.cache);
    assert_retained_marker(&owned.marker);
    assert_eq!(fs::read(&owned.marker).unwrap(), marker_bytes);
    assert_eq!(mode(&owned.marker), marker_mode);
}

/// An EXISTING fallback cache directory — a distinct path from the current one — and the
/// CURRENT runtime's own leftover cache are BOTH retired through the actual helper: each
/// root becomes a retained empty ordinary owner-only tombstone, each removed count is
/// reported, and the siblings beside them keep their bytes and their exact pre-call
/// modes (snapshotted, never an ambient-umask-dependent literal). kubectl's native 0660
/// regular files inside the private parents are retired, counted, owned-fixture only.
#[test]
#[cfg(unix)]
fn an_existing_distinct_fallback_cache_is_retired_to_a_tombstone_with_siblings_untouched() {
    use std::os::unix::fs::PermissionsExt;
    let f = session_fixture();
    let owned = owned_context();
    // The CURRENT runtime's leftover cache: a private root with one owned regular file,
    // and a sibling kubeconfig copy in the runtime dir beside it.
    private_dir(f.cache.parent().unwrap());
    fs::create_dir(&f.cache).unwrap();
    fs::set_permissions(&f.cache, fs::Permissions::from_mode(0o700)).unwrap();
    let current_file = f.cache.join("http_127.0.0.1-6443.json");
    fs::write(&current_file, b"current cache body").unwrap();
    fs::set_permissions(&current_file, fs::Permissions::from_mode(0o660)).unwrap();
    let current_sibling = f.runtime.join("kubeconfig-kept.yaml");
    fs::write(&current_sibling, b"current kept").unwrap();
    let current_sibling_mode = mode(&current_sibling);
    // The KNOWN fallback's last start's cache: private root, native 0660 file, its own
    // sibling.
    fs::create_dir(f.fallback.parent().unwrap()).unwrap();
    fs::create_dir(&f.fallback).unwrap();
    fs::set_permissions(&f.fallback, fs::Permissions::from_mode(0o700)).unwrap();
    let fallback_file = f.fallback.join("discovery-cache.json");
    fs::write(&fallback_file, b"fallback cache body").unwrap();
    fs::set_permissions(&fallback_file, fs::Permissions::from_mode(0o660)).unwrap();
    let fallback_sibling = f.local.join("run").join("kubeconfig-kept.yaml");
    fs::write(&fallback_sibling, b"fallback kept").unwrap();
    let fallback_sibling_mode = mode(&fallback_sibling);

    let prep = prepare_no_cache_startup(&f.chosen, &f.local, &owned.context)
        .unwrap_or_else(|e| panic!("the bounded retirement must succeed: {e:?}"));
    // BOTH retirements ran, each with its honest removed count.
    assert_eq!(prep.current, Retirement::Retired { removed: 1 });
    assert_eq!(prep.fallback, Some(Retirement::Retired { removed: 1 }));
    // Both roots are now retained empty ordinary owner-only tombstones.
    assert_retained_marker(&f.cache);
    assert_retained_marker(&f.fallback);
    assert_eq!(mode(&f.cache), 0o600);
    assert_eq!(mode(&f.fallback), 0o600);
    // The siblings keep their bytes AND their exact pre-call modes.
    assert_eq!(fs::read(&current_sibling).unwrap(), b"current kept");
    assert_eq!(mode(&current_sibling), current_sibling_mode);
    assert_eq!(fs::read(&fallback_sibling).unwrap(), b"fallback kept");
    assert_eq!(mode(&fallback_sibling), fallback_sibling_mode);
    // The marker stands under the context's config root.
    assert_retained_marker(&owned.marker);
    assert_eq!(prep.marker_path, owned.marker);
}

/// An identical fallback (a local-data start) is the CURRENT path: retired once, no
/// second retirement, and the helper reports the dedup honestly.
#[test]
#[cfg(unix)]
fn an_identical_fallback_is_retired_once_and_deduped() {
    let f = local_fixture();
    let owned = owned_context();
    let prep = prepare_no_cache_startup(&f.chosen, &f.base, &owned.context)
        .unwrap_or_else(|e| panic!("the local-data start must succeed: {e:?}"));
    assert_eq!(prep.current, Retirement::TombstoneEnsured);
    assert_eq!(prep.fallback, None, "the identical fallback is deduped");
    assert_retained_marker(&f.cache);
    // And a second start is the already-retired no-op over the same single tombstone.
    let second = prepare_no_cache_startup(&f.chosen, &f.base, &owned.context).unwrap();
    assert_eq!(second.current, Retirement::AlreadyRetired);
    assert_eq!(second.fallback, None);
    assert_retained_marker(&f.cache);
}

/// An unsafe fallback entry (a symlink descendant) refuses the startup at the fallback
/// stage, naming it: nothing of the fallback is deleted, and — honestly — the EARLIER
/// current retirement stands: there is no global rollback of completed stages.
#[test]
#[cfg(unix)]
fn an_unsafe_fallback_entry_refuses_startup_without_rollback_of_earlier_stages() {
    use std::os::unix::fs::PermissionsExt;
    let f = session_fixture();
    let owned = owned_context();
    // The fallback's cache, with an escaping symlink inside a private parent.
    fs::create_dir_all(&f.fallback).unwrap();
    fs::set_permissions(&f.fallback, fs::Permissions::from_mode(0o700)).unwrap();
    let nested = f.fallback.join("discovery");
    fs::create_dir(&nested).unwrap();
    fs::set_permissions(&nested, fs::Permissions::from_mode(0o700)).unwrap();
    let kept = f.fallback.join("kept.json");
    fs::write(&kept, b"keep").unwrap();
    let target = f.local.join("outside.txt");
    fs::write(&target, b"keep").unwrap();
    let link = nested.join("escape");
    std::os::unix::fs::symlink(&target, &link).unwrap();

    match prepare_no_cache_startup(&f.chosen, &f.local, &owned.context) {
        Err(StartupStop::RetireFallback(RetirementStop::Preflight(_))) => {}
        other => panic!("expected the fallback-stage refusal, got {other:?}"),
    }
    // The refused fallback is untouched; its target was never followed.
    assert_eq!(fs::read(&kept).unwrap(), b"keep");
    assert!(link.symlink_metadata().unwrap().file_type().is_symlink());
    assert_eq!(fs::read(&target).unwrap(), b"keep");
    // No global rollback: the current tombstone the earlier stage ensured stands.
    assert_retained_marker(&f.cache);
}

/// The retirement leaf judges a regular file same-account, singly linked and NOT
/// world-writable — deliberately no group-account judgement (never an NSS or
/// group-account lookup) — so kubectl's native 0660 regular file in the fallback's
/// private parents is retired under EITHER group judgement, pinned through cli-core's
/// `pretend` seam; the current tombstone stands with it.
#[test]
#[cfg(unix)]
fn a_native_0660_fallback_file_retires_under_either_group_judgement() {
    use std::os::unix::fs::PermissionsExt;
    for alone in [false, true] {
        let f = session_fixture();
        let owned = owned_context();
        fs::create_dir(f.fallback.parent().unwrap()).unwrap();
        fs::create_dir(&f.fallback).unwrap();
        fs::set_permissions(&f.fallback, fs::Permissions::from_mode(0o700)).unwrap();
        let native = f.fallback.join("http_127.0.0.1-6443.json");
        fs::write(&native, b"native cache body").unwrap();
        fs::set_permissions(&native, fs::Permissions::from_mode(0o660)).unwrap();
        {
            let _alone = pretend::group_alone(alone);
            let prep = prepare_no_cache_startup(&f.chosen, &f.local, &owned.context)
                .unwrap_or_else(|e| panic!("alone={alone}: the retirement must succeed: {e:?}"));
            assert_eq!(
                prep.fallback,
                Some(Retirement::Retired { removed: 1 }),
                "alone={alone}: the 0660 regular file is retired, counted"
            );
        }
        assert_retained_marker(&f.fallback);
        assert_retained_marker(&f.cache);
    }
}

/// An unsafe entry at the CURRENT path refuses the startup at the retirement stage
/// before the marker is prepared: a 0660 file is tolerated ONLY inside private parents,
/// never at a wide root, and the wide root stands unhealed.
#[test]
#[cfg(unix)]
fn an_unsafe_current_cache_refuses_startup_and_stands_unhealed() {
    use std::os::unix::fs::PermissionsExt;
    let f = session_fixture();
    let owned = owned_context();
    // A current cache root wider than owner-only: never tightened, never swept. The
    // chain above it is made the private way the startup itself would make it.
    private_dir(f.cache.parent().unwrap());
    fs::create_dir(&f.cache).unwrap();
    fs::set_permissions(&f.cache, fs::Permissions::from_mode(0o755)).unwrap();
    let left = f.cache.join("left.json");
    fs::write(&left, b"stay").unwrap();
    fs::set_permissions(&f.cache, fs::Permissions::from_mode(0o755)).unwrap();

    match prepare_no_cache_startup(&f.chosen, &f.local, &owned.context) {
        Err(StartupStop::RetireCurrent(_)) => {}
        other => panic!("expected the current-retirement refusal, got {other:?}"),
    }
    assert_eq!(mode(&f.cache), 0o755);
    assert_eq!(fs::read(&left).unwrap(), b"stay");
    // The marker stage was never reached.
    assert!(!owned.marker.exists());
}

/// An unsafe existing MARKER — a directory where the shared marker must be — refuses the
/// marker stage, and the directory is left exactly as it was: never healed, replaced or
/// truncated.
#[test]
#[cfg(unix)]
fn an_unsafe_existing_marker_refuses_startup_and_is_never_healed() {
    let f = session_fixture();
    let owned = owned_context();
    // A directory at the marker path: the shared preparation refuses it.
    fs::create_dir_all(owned.marker.parent().unwrap()).unwrap();
    fs::create_dir(&owned.marker).unwrap();

    match prepare_no_cache_startup(&f.chosen, &f.local, &owned.context) {
        Err(StartupStop::MarkerPrepare(_)) => {}
        other => panic!("expected the marker-stage refusal, got {other:?}"),
    }
    assert!(
        owned.marker.is_dir(),
        "{:?} must be left untouched",
        owned.marker
    );
    // The earlier stages stand: chain and current tombstone.
    assert_eq!(mode(&f.runtime), 0o700);
    assert_retained_marker(&f.cache);
}

/// A refused runtime chain aborts the startup at the FIRST stage: nothing is retired,
/// no tombstone, no marker, no runtime made — the session base is never conjured.
#[test]
#[cfg(unix)]
fn a_refused_runtime_chain_aborts_before_any_retirement_or_marker() {
    let root = tempfile::tempdir().unwrap();
    let missing = root.path().join("no-session");
    let local = root.path().join("local");
    normal_parent_dir(&local);
    let chosen = choose_runtime(Some(&missing), &local, APP_RUNTIME_CHILD);
    let owned = owned_context();
    match prepare_no_cache_startup(&chosen, &local, &owned.context) {
        Err(StartupStop::RuntimeChain {
            base,
            runtime,
            cause,
        }) => {
            // Both selected paths are carried beside the typed cause.
            assert_eq!(base, missing, "the selected base is named");
            assert_eq!(runtime, chosen.dir, "the selected runtime dir is named");
            // The diagnostic names both selected paths and the cause's own words
            // (the typed MissingBase refusal, not a flattened message).
            let diagnostic = format!(
                "{:?}",
                StartupStop::RuntimeChain {
                    base: base.clone(),
                    runtime: runtime.clone(),
                    cause,
                }
            );
            assert!(
                diagnostic.contains(missing.display().to_string().as_str())
                    && diagnostic.contains(chosen.dir.display().to_string().as_str())
                    && diagnostic.contains("refused: MissingBase"),
                "{diagnostic}"
            );
        }
        other => panic!("expected the runtime-chain refusal, got {other:?}"),
    }
    assert!(!missing.exists());
    assert!(!chosen.dir.exists());
    assert!(!kube_cache_path(&chosen).exists());
    assert!(!owned.marker.exists());
    // The known fallback is not reached either.
    assert!(!fallback_of(&local).exists());
}

#[cfg(unix)]
fn fallback_of(local: &Path) -> PathBuf {
    local.join("run").join("kube-cache")
}

/// The marker is the context's immutable snapshot, independent of the chosen runtime and
/// of any runtime override: two contexts differing only in their runtime dirs snapshot
/// the same marker path, and that path sits under the config root — never under the
/// chosen runtime, the local data dir, or the home directory.
#[test]
fn the_marker_is_the_contexts_persistent_snapshot_independent_of_the_runtime() {
    let root = tempfile::tempdir().unwrap();
    let session = root.path().join("run");
    let local = root.path().join("local");
    let home = root.path().join("home");
    let config = tempfile::tempdir().unwrap();
    let context = Context::for_desktop(config.path().join("config"), "http://127.0.0.1:1");
    let marker = context.marker_location().unwrap().path().to_path_buf();
    assert_eq!(
        marker,
        config
            .path()
            .join("config")
            .join("run")
            .join("kubectl-no-cache")
    );
    for chosen in [
        choose_runtime(Some(&session), &local, APP_RUNTIME_CHILD),
        choose_runtime(None, &local, APP_RUNTIME_CHILD),
    ] {
        // Construction is not installation: the runtime override cannot move the marker.
        let overridden = context
            .clone()
            .with_runtime_dir(chosen.dir.clone())
            .with_tool_search_path(
                root.path().join("bin").into_os_string(),
                apprafter_core::context::PathSource::Explicit,
            );
        assert_eq!(
            overridden.marker_location().unwrap().path(),
            marker.as_path(),
            "the runtime override never moves the marker"
        );
        assert!(!marker.starts_with(&chosen.dir), "{marker:?}");
        assert!(!marker.starts_with(&local), "{marker:?}");
        assert!(!marker.starts_with(&home), "{marker:?}");
        // And the retired legacy path stays the runtime's own, distinct from the marker.
        assert_ne!(kube_cache_path(&chosen), marker);
    }
}

/// A relative explicit-root context keeps its typed refusal in the snapshot, and the
/// startup helper surfaces it at the marker stage — after the chain and the current
/// tombstone stand (honest staging: earlier stages may complete; there is no rollback,
/// and no relative filesystem is ever created).
#[test]
#[cfg(unix)]
fn a_relative_context_refuses_at_the_marker_stage_after_the_chain_is_prepared() {
    use cli_core::kubectl_cache::MarkerLocationError;
    let f = session_fixture();
    let context = Context::for_desktop(PathBuf::from("relative/store"), "http://127.0.0.1:1");
    assert!(matches!(
        context.marker_location(),
        Err(MarkerLocationError::RelativeRootUnanchored { .. })
    ));
    match prepare_no_cache_startup(&f.chosen, &f.local, &context) {
        Err(StartupStop::MarkerLocation(MarkerLocationError::RelativeRootUnanchored {
            ..
        })) => {}
        other => panic!("expected the marker-location refusal, got {other:?}"),
    }
    // The marker stage is last: the chain and the current tombstone stand.
    assert_eq!(mode(&f.runtime), 0o700);
    assert_retained_marker(&f.cache);
    // No relative filesystem was created under the test's working directory.
    assert!(!Path::new("relative").exists());
}
