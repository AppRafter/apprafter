// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! WI-804: the native startup runtime choice and the confined kube-cache preparation,
//! pinned from outside the app crate beside its accepted siblings. Both production
//! leaves (`src-tauri/src/native_runtime_paths.rs`, `native_runtime_privacy.rs`) are
//! mounted whole, every base path is a directory this test created under `tempfile`, and
//! the tests compose the real selector ([`choose_runtime`]) with the real preparation
//! ([`prepare_kube_cache`]) — the session fixture and the local-data fixture are the two
//! selector outputs, never a hand-built shape. No environment variable, home path, host
//! resource or process is touched; the only permission seams are cli-core's own
//! `control` (through the leaves) and the `pretend` fake-owner fixture. What the tests
//! prove, one line each:
//! - the session's runtime dir is the app's own child of it, `…/apprafter-desktop/run`;
//! - with no session runtime dir (macOS, Windows, a Linux session without one) the app's
//!   local data dir is chosen, without probing anything;
//! - a data-dir override instance's child keeps the identifier's `.t<hash>` suffix: two
//!   instances' runtimes — and caches — never collide;
//! - the real Core context carries `<chosen runtime>/kube-cache` as its explicit
//!   `--cache-dir`, inside the chosen runtime, under no home directory;
//! - a missing session chain below its existing base is made owner-only (`Ready`),
//!   while a first launch's missing local-data base is made owner-only from the nearest
//!   existing trusted ancestor and nothing above it is created;
//! - a missing session base refuses, a symlinked session base refuses without ever
//!   being canonicalized through, and a normal `0755` parent only this account can
//!   write passes without being chmodded;
//! - every link in the parent chain — a symlinked app child or runtime, a cache root
//!   that is a link or a non-directory, a malformed runtime dir — is refused before
//!   anything is made or judged behind it, and the strict `0755` cache boundary is
//!   refused (`NotOwnerOnly`), never tightened;
//! - a real nested kubectl cache (plain `0755` discovery/http directories behind the
//!   owner-only root) is swept to its regular files, nested directories emptied with
//!   them, the root kept, and every sibling outside the cache untouched;
//! - one symlink, special or foreign-owned descendant anywhere in the cache refuses the
//!   whole sweep before any delete — nothing inside or outside is touched.

#[path = "../../src-tauri/src/native_runtime_paths.rs"]
pub mod native_runtime_paths;
#[path = "../../src-tauri/src/native_runtime_privacy.rs"]
pub mod native_runtime_privacy;

use std::fs;
use std::path::PathBuf;

use apprafter_core::context::Context;
use cli_core::owner_only::pretend;

use native_runtime_paths::{
    app_runtime_child, choose_runtime, kube_cache_path, prepare_kube_cache, CachePrep, ChainPart,
    ChainRefusal, ChosenRuntime, RuntimeSource, APP_RUNTIME_CHILD,
};

/// The configured identifier, before an override's suffix (tauri.conf.json5's).
const BASE_IDENTIFIER: &str = "dev.apprafter.desktop";

/// One owned runtime fixture: the temp root (kept alive by the field), the composed
/// selector output (`chosen`), and its base, runtime dir and cache path spelled out.
/// `base` exists at the normal `0755` parent shape; everything below it is missing.
struct Fixture {
    _root: tempfile::TempDir,
    chosen: ChosenRuntime,
    base: PathBuf,
    runtime: PathBuf,
    cache: PathBuf,
}

/// The session selector's output: `base` is the session runtime dir, the app child and
/// the run dir under it missing.
fn session_fixture() -> Fixture {
    let root = tempfile::tempdir().unwrap();
    let base = root.path().join("run");
    normal_parent_dir(&base);
    let chosen = choose_runtime(
        Some(&base),
        &root.path().join("local"),
        &app_runtime_child(BASE_IDENTIFIER, BASE_IDENTIFIER),
    );
    let runtime = chosen.dir.clone();
    let cache = kube_cache_path(&chosen);
    Fixture {
        _root: root,
        chosen,
        base,
        runtime,
        cache,
    }
}

/// The local-data selector's output: `base` is the app's existing local data dir, the
/// run dir under it missing.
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
    Fixture {
        _root: root,
        chosen,
        base,
        runtime,
        cache,
    }
}

/// A normal `0755` parent: this account's, writable by no one else — whatever the
/// process umask would have made of it.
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

/// A private (owner-only) directory — and every missing directory above it — whatever
/// the process umask would have made; only `path` itself is set to `0700`.
#[cfg(unix)]
fn private_dir(path: &std::path::Path) {
    use std::os::unix::fs::PermissionsExt;
    fs::create_dir_all(path).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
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
    // The caches are as isolated as the runtimes: one instance never sweeps the other's.
    assert_ne!(kube_cache_path(&mine), kube_cache_path(&another));
}

#[test]
fn the_real_core_context_carries_the_explicit_cache_of_the_chosen_runtime() {
    let root = tempfile::tempdir().unwrap();
    let session = root.path().join("run");
    let local = root.path().join("local");
    let home = root.path().join("home");
    for chosen in [
        choose_runtime(Some(&session), &local, APP_RUNTIME_CHILD),
        choose_runtime(None, &local, APP_RUNTIME_CHILD),
    ] {
        let context = Context::for_desktop(local.join("store"), "http://127.0.0.1:1")
            .with_runtime_dir(chosen.dir.clone())
            .with_kube_cache_dir(kube_cache_path(&chosen));
        assert_eq!(context.runtime_dir(), chosen.dir);
        assert_eq!(
            context.kube_cache_dir(),
            Some(kube_cache_path(&chosen).as_path())
        );
        // The cache lives inside the chosen runtime and under no home directory: the
        // explicit path is ours, never `~/.kube/cache`.
        let carried = context.kube_cache_dir().unwrap();
        assert!(carried.starts_with(&chosen.dir), "{carried:?}");
        assert!(!carried.starts_with(&home), "{carried:?}");
    }
}

#[test]
#[cfg(unix)]
fn a_missing_session_chain_is_made_owner_only_below_its_existing_base() {
    let f = session_fixture();
    assert_eq!(
        prepare_kube_cache(&f.chosen).unwrap(),
        CachePrep::Ready { removed: 0 }
    );
    assert!(f.cache.is_dir());
    assert_eq!(mode(&f.base.join(APP_RUNTIME_CHILD)), 0o700);
    assert_eq!(mode(&f.runtime), 0o700);
    assert_eq!(mode(&f.cache), 0o700);
    // Already in place: private and empty, nothing to judge, nothing removed.
    assert_eq!(
        prepare_kube_cache(&f.chosen).unwrap(),
        CachePrep::Ready { removed: 0 }
    );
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
    assert_eq!(
        prepare_kube_cache(&chosen).unwrap(),
        CachePrep::Ready { removed: 0 }
    );
    assert_eq!(mode(&local), 0o700);
    assert_eq!(mode(&chosen.dir), 0o700);
    assert_eq!(mode(&kube_cache_path(&chosen)), 0o700);
    // Nothing was created above the made base, and a second start is a clean `Ready`.
    assert_eq!(fs::read_dir(root.path()).unwrap().count(), 1);
    assert_eq!(
        prepare_kube_cache(&chosen).unwrap(),
        CachePrep::Ready { removed: 0 }
    );
}

#[test]
#[cfg(unix)]
fn a_local_fallback_on_an_existing_base_prepares_without_touching_the_base() {
    let f = local_fixture();
    assert_eq!(mode(&f.base), 0o755);
    assert_eq!(
        prepare_kube_cache(&f.chosen).unwrap(),
        CachePrep::Ready { removed: 0 }
    );
    // The base stands exactly as the OS gave it: never chmodded, never tightened.
    assert_eq!(mode(&f.base), 0o755);
    assert_eq!(mode(&f.runtime), 0o700);
    assert_eq!(mode(&f.cache), 0o700);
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
    assert_eq!(
        prepare_kube_cache(&chosen).unwrap(),
        CachePrep::Refused(ChainRefusal::MissingBase)
    );
    // A session base is Tauri's word for what exists: it is never conjured.
    assert!(!missing.exists());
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
    assert_eq!(
        prepare_kube_cache(&chosen).unwrap(),
        CachePrep::Refused(ChainRefusal::NotADirectory(ChainPart::Base))
    );
    assert_eq!(fs::read_dir(&decoy).unwrap().count(), 0);
}

#[test]
#[cfg(unix)]
fn a_symlinked_chain_component_is_refused_and_never_followed() {
    // The runtime dir itself a link to a decoy outside the chain: refused, and the decoy
    // gains nothing — a creating helper would have made the cache inside it.
    let f = session_fixture();
    let decoy = f.base.join("decoy");
    fs::create_dir(&decoy).unwrap();
    // The app child must exist for the runtime link to sit in it — made as `prepare`
    // would make it, owner-only, so the refusal is the link and nothing else.
    private_dir(&f.runtime.parent().unwrap());
    std::os::unix::fs::symlink(&decoy, &f.runtime).unwrap();
    assert_eq!(
        prepare_kube_cache(&f.chosen).unwrap(),
        CachePrep::Refused(ChainRefusal::NotADirectory(ChainPart::Runtime))
    );
    assert_eq!(fs::read_dir(&decoy).unwrap().count(), 0);
    // The app's own child, the same: judged where it is, never followed.
    let f = session_fixture();
    let outside = f._root.path().join("outside");
    fs::create_dir(&outside).unwrap();
    std::os::unix::fs::symlink(&outside, &f.base.join(APP_RUNTIME_CHILD)).unwrap();
    assert_eq!(
        prepare_kube_cache(&f.chosen).unwrap(),
        CachePrep::Refused(ChainRefusal::NotADirectory(ChainPart::AppChild))
    );
    assert!(f.base.join(APP_RUNTIME_CHILD).exists()); // the link stands
}

#[test]
#[cfg(unix)]
fn a_normal_private_0755_parent_passes_but_a_0755_cache_root_is_refused() {
    use std::os::unix::fs::PermissionsExt;
    // The base the fixture makes is the local data dir's normal shape: `0755`, this
    // account's, no write for anyone else — and the chain is judged from it happily.
    let f = local_fixture();
    assert_eq!(mode(&f.base), 0o755);
    assert_eq!(
        prepare_kube_cache(&f.chosen).unwrap(),
        CachePrep::Ready { removed: 0 }
    );
    // The boundary is stricter than the parent: a `0755` cache root — this account's,
    // writable by no one else, yet wider than owner-only — is refused, never tightened,
    // its contents untouched.
    let f = local_fixture();
    private_dir(&f.runtime);
    private_dir(&f.cache);
    let left = f.cache.join("left.json");
    fs::write(&left, b"stay").unwrap();
    fs::set_permissions(&f.cache, fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(
        prepare_kube_cache(&f.chosen).unwrap(),
        CachePrep::Refused(ChainRefusal::NotOwnerOnly {
            part: ChainPart::CacheRoot,
            mode: Some(0o755),
        })
    );
    assert_eq!(mode(&f.cache), 0o755);
    assert_eq!(fs::read(&left).unwrap(), b"stay");
}

#[test]
#[cfg(unix)]
fn the_sweep_takes_a_real_nested_cache_and_preserves_its_siblings() {
    use std::os::unix::fs::PermissionsExt;
    let f = local_fixture();
    private_dir(&f.runtime);
    fs::create_dir(&f.cache).unwrap();
    fs::set_permissions(&f.cache, fs::Permissions::from_mode(0o700)).unwrap();
    // kubectl's own shape: nested discovery and http caches, plain `0755` directories
    // behind the owner-only root, regular files at every level.
    let discovery = f.cache.join("discovery").join("127.0.0.1-6443");
    fs::create_dir_all(&discovery).unwrap();
    fs::set_permissions(
        f.cache.join("discovery").as_path(),
        fs::Permissions::from_mode(0o755),
    )
    .unwrap();
    fs::write(discovery.join("serverresources.json"), b"discovery").unwrap();
    let http = f.cache.join("http").join("127.0.0.1-6443");
    fs::create_dir_all(&http).unwrap();
    fs::write(http.join("round_tripper"), b"http").unwrap();
    fs::write(f.cache.join("http_127.0.0.1-6443.json"), b"root").unwrap();
    // The runtime dir's own children are another concern, and nothing outside the
    // cache's name is reached at all.
    let copy = f.runtime.join("kubeconfig-4242-1729990000-0.yaml");
    fs::write(&copy, b"kubeconfig").unwrap();
    fs::write(f.runtime.join("notes.txt"), b"notes").unwrap();
    let elsewhere = f.base.join("elsewhere");
    fs::create_dir(&elsewhere).unwrap();
    fs::write(elsewhere.join("file"), b"keep").unwrap();

    assert_eq!(
        prepare_kube_cache(&f.chosen).unwrap(),
        CachePrep::Ready { removed: 3 }
    );
    assert!(!f.cache.join("http_127.0.0.1-6443.json").exists());
    // The nested directories the sweep emptied go with their files; the root stays.
    assert!(!f.cache.join("discovery").exists());
    assert!(!f.cache.join("http").exists());
    assert!(f.cache.is_dir());
    assert_eq!(fs::read(&copy).unwrap(), b"kubeconfig");
    assert!(f.runtime.join("notes.txt").exists());
    assert_eq!(fs::read(elsewhere.join("file")).unwrap(), b"keep");
}

#[test]
#[cfg(unix)]
fn a_symlink_descendant_refuses_the_whole_sweep_before_any_delete() {
    let f = local_fixture();
    private_dir(&f.runtime);
    private_dir(&f.cache);
    let kept_at_root = f.cache.join("kept-root.json");
    fs::write(&kept_at_root, b"keep").unwrap();
    let nested = f.cache.join("nested");
    fs::create_dir(&nested).unwrap();
    let kept_nested = nested.join("kept-nested.json");
    fs::write(&kept_nested, b"keep").unwrap();
    let target = f.base.join("outside.txt");
    fs::write(&target, b"keep").unwrap();
    let link = nested.join("escape");
    std::os::unix::fs::symlink(&target, &link).unwrap();

    assert_eq!(
        prepare_kube_cache(&f.chosen).unwrap(),
        CachePrep::Refused(ChainRefusal::NotOurs { path: link.clone() })
    );
    // Nothing was deleted before the refusal: both kept files, the link, its target.
    assert_eq!(fs::read(&kept_at_root).unwrap(), b"keep");
    assert_eq!(fs::read(&kept_nested).unwrap(), b"keep");
    assert!(link.symlink_metadata().unwrap().file_type().is_symlink());
    assert_eq!(fs::read(&target).unwrap(), b"keep");
}

#[test]
#[cfg(unix)]
fn a_foreign_descendant_refuses_the_whole_sweep_before_any_delete() {
    let f = local_fixture();
    private_dir(&f.runtime);
    private_dir(&f.cache);
    let kept = f.cache.join("kept.json");
    fs::write(&kept, b"keep").unwrap();
    let nested = f.cache.join("nested");
    fs::create_dir(&nested).unwrap();
    let foreign_file = nested.join("theirs.json");
    fs::write(&foreign_file, b"theirs").unwrap();
    let foreign = pretend::foreign_owner(&foreign_file);
    assert_eq!(
        prepare_kube_cache(&f.chosen).unwrap(),
        CachePrep::Refused(ChainRefusal::NotOurs {
            path: foreign_file.clone()
        })
    );
    drop(foreign);
    assert_eq!(fs::read(&kept).unwrap(), b"keep");
    assert_eq!(fs::read(&foreign_file).unwrap(), b"theirs");
}

#[test]
#[cfg(unix)]
fn a_symlinked_cache_root_is_refused_and_never_followed() {
    let f = local_fixture();
    private_dir(&f.runtime);
    let real = f.base.join("elsewhere");
    fs::create_dir(&real).unwrap();
    let kept = real.join("cache-file");
    fs::write(&kept, b"keep").unwrap();
    std::os::unix::fs::symlink(&real, &f.cache).unwrap();
    assert_eq!(
        prepare_kube_cache(&f.chosen).unwrap(),
        CachePrep::Refused(ChainRefusal::NotADirectory(ChainPart::CacheRoot))
    );
    assert!(f.cache.symlink_metadata().unwrap().file_type().is_symlink());
    assert_eq!(fs::read(&kept).unwrap(), b"keep");
}

#[test]
#[cfg(unix)]
fn a_non_directory_cache_root_is_refused_and_left_alone() {
    let f = local_fixture();
    private_dir(&f.runtime);
    fs::write(&f.cache, b"i am not a directory").unwrap();
    assert_eq!(
        prepare_kube_cache(&f.chosen).unwrap(),
        CachePrep::Refused(ChainRefusal::NotADirectory(ChainPart::CacheRoot))
    );
    assert_eq!(fs::read(&f.cache).unwrap(), b"i am not a directory");
}

#[test]
#[cfg(unix)]
fn a_wide_cache_root_is_refused_not_tightened_and_not_swept() {
    use std::os::unix::fs::PermissionsExt;
    let f = local_fixture();
    private_dir(&f.runtime);
    private_dir(&f.cache);
    let entry = f.cache.join("left.json");
    fs::write(&entry, b"stay").unwrap();
    fs::set_permissions(&f.cache, fs::Permissions::from_mode(0o777)).unwrap();
    assert_eq!(
        prepare_kube_cache(&f.chosen).unwrap(),
        CachePrep::Refused(ChainRefusal::NotPrivate {
            part: ChainPart::CacheRoot,
            mode: Some(0o777),
        })
    );
    // The bad permissions stand: this slice never tightens an existing directory.
    assert_eq!(mode(&f.cache), 0o777);
    assert_eq!(fs::read(&entry).unwrap(), b"stay");
}

#[test]
#[cfg(unix)]
fn a_foreign_owned_private_cache_root_is_refused_untouched() {
    let f = local_fixture();
    private_dir(&f.runtime);
    private_dir(&f.cache);
    let entry = f.cache.join("left.json");
    fs::write(&entry, b"stay").unwrap();
    let foreign = pretend::foreign_owner(&f.cache);
    assert_eq!(
        prepare_kube_cache(&f.chosen).unwrap(),
        CachePrep::Refused(ChainRefusal::NotPrivate {
            part: ChainPart::CacheRoot,
            mode: Some(0o700),
        })
    );
    drop(foreign);
    assert_eq!(fs::read(&entry).unwrap(), b"stay");
}

#[test]
#[cfg(unix)]
fn a_malformed_runtime_dir_is_refused_and_left_alone() {
    let f = session_fixture();
    fs::create_dir(&f.base.join(APP_RUNTIME_CHILD)).unwrap();
    fs::write(&f.runtime, b"i am not a runtime").unwrap();
    assert_eq!(
        prepare_kube_cache(&f.chosen).unwrap(),
        CachePrep::Refused(ChainRefusal::NotADirectory(ChainPart::Runtime))
    );
    assert_eq!(fs::read(&f.runtime).unwrap(), b"i am not a runtime");
}
