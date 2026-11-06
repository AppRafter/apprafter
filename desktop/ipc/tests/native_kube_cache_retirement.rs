// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! WI-864: the bounded legacy-cache retirement pinned from outside the app crate,
//! beside its accepted siblings (the same `#[path]` mounts as
//! `native_runtime_paths.rs`). The production leaves are mounted whole; every path is
//! a directory this test created under `tempfile`; the only permission seams are
//! cli-core's own `control` (through the leaves) and the `pretend` fake-owner fixture —
//! `foreign_owner` for account probes and `group_alone` for the control-group branch,
//! so no host NSS/account database is ever consulted — plus the retirement's own
//! `testing` seams for the race, removal-failure and phase windows. Every test that can
//! encounter a group-write bit holds `group_alone(false)` for its ENTIRE execution (the
//! guard lives in the fixture), proving kubectl's native `0660` retires even when the
//! file's group is shared, under private owner-only parents, without a real NSS
//! lookup. No environment variable, home path, network or live cluster is touched.
//! What the tests prove, one line each:
//! - a full kubectl-shaped cache (nested owner-only directories, native `0660` files)
//!   is preflighted, swept with rechecks, its empty root removed, and replaced by a
//!   retained empty owner-only singly linked tombstone at the exact same path — and a
//!   second call accepts that tombstone untouched;
//! - an existing valid tombstone is accepted as-is, and a nonempty ordinary file at
//!   the path refuses without being replaced, truncated or healed;
//! - a missing, unused fallback is left absent with nothing created, while the current
//!   path's missing root has its tombstone ensured exclusively — and an ensuring call
//!   without its managed chain fails explicitly instead of conjuring directories;
//! - the declared base and every managed component below it are judged even when the
//!   legacy root exists: a symlinked base or interior is never canonicalized through, a
//!   foreign or others-writable interior refuses with the cache intact, a grouped
//!   parent refuses (shared group: writable-by-others; the account's alone: still
//!   wider than owner-only), a normal private `0755` interior passes, and an
//!   already-retired path still has its chain judged before its tombstone is accepted;
//! - a `..` inside the base's own spelling refuses before any read, as does any root
//!   that is not the exact declared boundary (equal to the base, `..`-spelled, outside
//!   the base, or relative);
//! - every unsafe descendant — a link, a symlinked directory, a socket, a
//!   world-writable file, a multiply-linked file, a foreign file, a wide directory or
//!   a wide root — refuses the WHOLE preflight before any delete, with the tree's
//!   shape, modes and bytes standing exactly as they were;
//! - in the destructive phase nothing is tolerated: a controlled change between
//!   preflight and sweep stops the sweep honestly (the injected entry is never
//!   followed or deleted), a removal failure — an injected error, or the NotFound of
//!   an entry that vanished at its own removal — stops with an exact partial `removed`
//!   count at the failing path, a root that vanishes before its own removal or
//!   repopulates refuses explicitly with no tombstone afterwards, and a tombstone
//!   collision after the cleanup fails explicitly without validating the colliding
//!   entry away;
//! - on Windows, a multiply-linked cache file preflight-refuses with both names and
//!   contents intact, read through the same cli-core probe the tombstone validator
//!   reads (compiled only there; not a native-Windows runtime claim).

#[path = "../../src-tauri/src/native_kube_cache_retirement.rs"]
pub mod native_kube_cache_retirement;
#[path = "../../src-tauri/src/native_runtime_privacy.rs"]
pub mod native_runtime_privacy;

use std::fs;
use std::path::PathBuf;

use native_kube_cache_retirement::{
    retire_legacy_cache, EntryRefusal, MissingLegacyPath, RetirementStop, StopReason,
};

#[cfg(unix)]
use cli_core::kubectl_cache::MarkerProblem;
#[cfg(unix)]
use cli_core::owner_only::{create_new, pretend};
#[cfg(unix)]
use native_kube_cache_retirement::{testing, Retirement};
#[cfg(unix)]
use std::os::unix::fs::{MetadataExt, PermissionsExt};
#[cfg(unix)]
use std::path::Path;

/// One owned retirement fixture: the temp root (kept alive by the field), the trusted
/// managed base, and the exact legacy root the caller hands the retirement — the
/// prepared shape `<base>/run/kube-cache`, everything that exists owner-only. The
/// `group_alone(false)` guard lives here for the fixture's whole lifetime: every test
/// that can encounter a group-write bit proves its verdict with the file's group
/// SHARED, through the seam, never through the host's account database.
#[cfg(unix)]
struct Fixture {
    _root: tempfile::TempDir,
    _group_shared: pretend::GroupAlone,
    base: PathBuf,
    legacy: PathBuf,
}

#[cfg(unix)]
fn fixture() -> Fixture {
    let _group_shared = pretend::group_alone(false);
    let root = tempfile::tempdir().unwrap();
    let base = root.path().join("local-data");
    let legacy = base.join("run").join("kube-cache");
    owner_only_dir(&base);
    owner_only_dir(&base.join("run"));
    Fixture {
        _root: root,
        _group_shared,
        base,
        legacy,
    }
}

/// A private (owner-only) directory, whatever the process umask would have made.
#[cfg(unix)]
fn owner_only_dir(path: &Path) {
    fs::create_dir_all(path).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
}

/// The permission bits of `path`, the entry itself never followed.
#[cfg(unix)]
fn mode(path: &Path) -> u32 {
    fs::symlink_metadata(path).unwrap().permissions().mode() & 0o7777
}

/// A regular file at kubectl's native `0660` (ADR 0072: post-create chmod, umask-proof).
#[cfg(unix)]
fn write_0660(path: &Path, bytes: &[u8]) -> PathBuf {
    fs::write(path, bytes).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o660)).unwrap();
    path.to_path_buf()
}

/// kubectl's measured cache shape (ADR 0072 / GOTCHA-592): owner-only directories at
/// every level, nested discovery and http stores, every file at the native `0660`.
/// Returns how many files it wrote.
#[cfg(unix)]
fn kubectl_cache(root: &Path) -> usize {
    owner_only_dir(root);
    let mut files = 0usize;
    for child in ["discovery", "http"] {
        let host = root.join(child).join("127.0.0.1-6443");
        fs::create_dir_all(&host).unwrap();
        fs::set_permissions(root.join(child), fs::Permissions::from_mode(0o700)).unwrap();
        fs::set_permissions(&host, fs::Permissions::from_mode(0o700)).unwrap();
        write_0660(&host.join("cache-file"), b"cache");
        files += 1;
    }
    write_0660(&root.join("http_127.0.0.1-6443.json"), b"root");
    files + 1
}

/// The retained tombstone's whole shape: an ordinary, empty, singly linked,
/// owner-only regular file at the exact old cache path.
#[cfg(unix)]
fn assert_tombstone(path: &Path) {
    let meta = fs::symlink_metadata(path).unwrap();
    assert!(!meta.file_type().is_symlink(), "never a link");
    assert!(meta.is_file(), "an ordinary file: {meta:?}");
    assert_eq!(meta.len(), 0, "empty");
    assert_eq!(meta.nlink(), 1, "singly linked");
    assert_eq!(mode(path), 0o600, "owner-only");
}

/// The legacy tree's whole shape — entries, links, kinds, modes, bytes — for the
/// nothing-changed assertions.
#[cfg(unix)]
fn snapshot(dir: &Path) -> Vec<(PathBuf, bool, bool, u32, Vec<u8>)> {
    fn walk(dir: &Path, out: &mut Vec<(PathBuf, bool, bool, u32, Vec<u8>)>) {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            let meta = fs::symlink_metadata(&path).unwrap();
            let content = if meta.is_file() {
                fs::read(&path).unwrap()
            } else {
                Vec::new()
            };
            out.push((
                path.clone(),
                meta.file_type().is_symlink(),
                meta.is_dir(),
                meta.permissions().mode() & 0o7777,
                content,
            ));
            if meta.is_dir() {
                walk(&path, out);
            }
        }
    }
    let mut out = Vec::new();
    walk(dir, &mut out);
    out.sort();
    out
}

/// A preflight refusal: the typed path and reason, the tree byte-for-byte unchanged —
/// no delete, no heal, nothing created.
#[cfg(unix)]
fn refuses_in_preflight(build: impl FnOnce(&Fixture) -> (PathBuf, EntryRefusal)) {
    let f = fixture();
    kubectl_cache(&f.legacy);
    let (bad, why) = build(&f);
    let before = snapshot(&f.legacy);
    match retire_legacy_cache(&f.base, &f.legacy, MissingLegacyPath::EnsureTombstone).unwrap_err() {
        RetirementStop::Preflight(StopReason::Refused { path, why: got }) => {
            assert_eq!(path, bad);
            assert_eq!(got, why);
        }
        other => panic!("expected a preflight refusal at {bad:?}, got {other:?}"),
    }
    assert_eq!(
        snapshot(&f.legacy),
        before,
        "nothing changed before the pass"
    );
    assert!(f.legacy.is_dir(), "the root stood; nothing was created");
}

#[test]
#[cfg(unix)]
fn a_kubectl_shaped_cache_is_retired_to_a_retained_tombstone() {
    let f = fixture();
    assert_eq!(kubectl_cache(&f.legacy), 3);
    let sibling = write_0660(&f.base.join("run").join("kubeconfig.yaml"), b"kubeconfig");
    assert_eq!(
        retire_legacy_cache(&f.base, &f.legacy, MissingLegacyPath::EnsureTombstone).unwrap(),
        Retirement::Retired { removed: 3 }
    );
    // The retained tombstone sits exactly where the cache was; the swept tree is gone.
    assert_tombstone(&f.legacy);
    assert!(!f.legacy.join("discovery").exists());
    assert!(!f.legacy.join("http").exists());
    // Nothing outside the one exact path was touched.
    assert_eq!(fs::read(&sibling).unwrap(), b"kubeconfig");
    assert_eq!(mode(&sibling), 0o660);
    // And the retirement is idempotent: the tombstone is accepted as it stands.
    assert_eq!(
        retire_legacy_cache(&f.base, &f.legacy, MissingLegacyPath::EnsureTombstone).unwrap(),
        Retirement::AlreadyRetired
    );
    assert_tombstone(&f.legacy);
}

#[test]
#[cfg(unix)]
fn an_existing_valid_tombstone_is_accepted_untouched() {
    let f = fixture();
    drop(create_new(&f.legacy).unwrap());
    assert_eq!(
        retire_legacy_cache(&f.base, &f.legacy, MissingLegacyPath::LeaveAbsent).unwrap(),
        Retirement::AlreadyRetired
    );
    assert_tombstone(&f.legacy);
}

#[test]
#[cfg(unix)]
fn a_nonempty_file_at_the_path_refuses_untouched() {
    let f = fixture();
    fs::write(&f.legacy, b"cache bytes").unwrap();
    fs::set_permissions(&f.legacy, fs::Permissions::from_mode(0o600)).unwrap();
    match retire_legacy_cache(&f.base, &f.legacy, MissingLegacyPath::LeaveAbsent).unwrap_err() {
        RetirementStop::Preflight(StopReason::InvalidTombstone { path, problem }) => {
            assert_eq!(path, f.legacy);
            assert_eq!(problem, MarkerProblem::NotEmpty { len: 11 });
        }
        other => panic!("expected a tombstone refusal, got {other:?}"),
    }
    // The file stands, its bytes and mode exactly as they were — never truncated,
    // never replaced by a tombstone, never healed.
    assert_eq!(fs::read(&f.legacy).unwrap(), b"cache bytes");
    assert_eq!(mode(&f.legacy), 0o600);
}

#[test]
#[cfg(unix)]
fn a_missing_unused_fallback_is_left_absent_and_creates_nothing() {
    let f = fixture();
    assert_eq!(
        retire_legacy_cache(&f.base, &f.legacy, MissingLegacyPath::LeaveAbsent).unwrap(),
        Retirement::Absent
    );
    assert!(!f.legacy.exists());
    // Nothing was conjured anywhere below the base: `run` alone is there.
    assert_eq!(fs::read_dir(&f.base).unwrap().count(), 1);
    // A missing base is the same absence: nothing above it is inspected or made.
    let root = tempfile::tempdir().unwrap();
    let base = root.path().join("never-made");
    assert_eq!(
        retire_legacy_cache(
            &base,
            &base.join("run").join("kube-cache"),
            MissingLegacyPath::LeaveAbsent
        )
        .unwrap(),
        Retirement::Absent
    );
    assert_eq!(fs::read_dir(root.path()).unwrap().count(), 0);
}

#[test]
#[cfg(unix)]
fn the_current_path_missing_root_has_its_tombstone_ensured() {
    let f = fixture();
    assert_eq!(
        retire_legacy_cache(&f.base, &f.legacy, MissingLegacyPath::EnsureTombstone).unwrap(),
        Retirement::TombstoneEnsured
    );
    assert_tombstone(&f.legacy);
    // Idempotent: the ensured tombstone is then accepted as it stands.
    assert_eq!(
        retire_legacy_cache(&f.base, &f.legacy, MissingLegacyPath::EnsureTombstone).unwrap(),
        Retirement::AlreadyRetired
    );
}

#[test]
#[cfg(unix)]
fn ensuring_a_tombstone_without_its_chain_fails_explicitly() {
    let f = fixture();
    fs::remove_dir(f.base.join("run")).unwrap();
    // Ensuring cannot conjure the missing directory: an explicit failure, and with
    // `LeaveAbsent` the same absence is simply reported.
    match retire_legacy_cache(&f.base, &f.legacy, MissingLegacyPath::EnsureTombstone).unwrap_err() {
        RetirementStop::Preflight(StopReason::Io { path, source }) => {
            assert_eq!(path, f.base.join("run"));
            assert_eq!(source.kind(), std::io::ErrorKind::NotFound);
        }
        other => panic!("expected the missing-chain failure, got {other:?}"),
    }
    assert_eq!(
        retire_legacy_cache(&f.base, &f.legacy, MissingLegacyPath::LeaveAbsent).unwrap(),
        Retirement::Absent
    );
    assert!(!f.legacy.exists());
    // The removed `run` was the only thing under the base, and nothing returned.
    assert_eq!(fs::read_dir(&f.base).unwrap().count(), 0);
}

#[test]
#[cfg(unix)]
fn a_symlinked_base_refuses_with_private_content_below_untouched() {
    // The declared base is the trust boundary: a link at the base itself refuses where
    // it stands, and the private chain hanging from the decoy — reachable only through
    // the link — gains nothing and loses nothing.
    let root = tempfile::tempdir().unwrap();
    let decoy = root.path().join("decoy");
    let base = root.path().join("local-data");
    owner_only_dir(&decoy);
    owner_only_dir(&decoy.join("run"));
    owner_only_dir(&decoy.join("run").join("kube-cache"));
    let kept = write_0660(
        &decoy.join("run").join("kube-cache").join("kept.json"),
        b"keep",
    );
    std::os::unix::fs::symlink(&decoy, &base).unwrap();
    let legacy = base.join("run").join("kube-cache");
    match retire_legacy_cache(&base, &legacy, MissingLegacyPath::EnsureTombstone).unwrap_err() {
        RetirementStop::Preflight(StopReason::Refused { path, why }) => {
            assert_eq!(path, base);
            assert_eq!(why, EntryRefusal::Symlink);
        }
        other => panic!("expected the base-link refusal, got {other:?}"),
    }
    assert!(base.symlink_metadata().unwrap().file_type().is_symlink());
    assert_eq!(fs::read(&kept).unwrap(), b"keep");
}

#[test]
#[cfg(unix)]
fn a_symlinked_interior_is_refused_and_never_canonicalized_through() {
    // The cache hangs, physically, from a decoy outside the chain — reachable only
    // through the symlinked `run`. The retirement refuses the link where it stands,
    // and the decoy's cache gains nothing.
    let root = tempfile::tempdir().unwrap();
    let base = root.path().join("local-data");
    let legacy = base.join("run").join("kube-cache");
    owner_only_dir(&base);
    let decoy = root.path().join("decoy");
    owner_only_dir(&decoy);
    owner_only_dir(&decoy.join("kube-cache"));
    let kept = write_0660(&decoy.join("kube-cache").join("kept.json"), b"keep");
    std::os::unix::fs::symlink(&decoy, base.join("run")).unwrap();
    match retire_legacy_cache(&base, &legacy, MissingLegacyPath::EnsureTombstone).unwrap_err() {
        RetirementStop::Preflight(StopReason::Refused { path, why }) => {
            assert_eq!(path, base.join("run"));
            assert_eq!(why, EntryRefusal::Symlink);
        }
        other => panic!("expected the interior-link refusal, got {other:?}"),
    }
    assert!(base
        .join("run")
        .symlink_metadata()
        .unwrap()
        .file_type()
        .is_symlink());
    assert_eq!(fs::read(&kept).unwrap(), b"keep");
}

#[test]
#[cfg(unix)]
fn a_foreign_or_others_writable_interior_refuses_with_the_cache_intact() {
    // A foreign interior: judged where it stands, the cache below never adopted.
    let f = fixture();
    kubectl_cache(&f.legacy);
    let foreign = pretend::foreign_owner(&f.base.join("run"));
    let before = snapshot(&f.legacy);
    match retire_legacy_cache(&f.base, &f.legacy, MissingLegacyPath::EnsureTombstone).unwrap_err() {
        RetirementStop::Preflight(StopReason::Refused { path, why }) => {
            assert_eq!(path, f.base.join("run"));
            assert_eq!(why, EntryRefusal::ForeignOwner);
        }
        other => panic!("expected the foreign-interior refusal, got {other:?}"),
    }
    drop(foreign);
    assert_eq!(snapshot(&f.legacy), before);
    assert_eq!(fs::read_dir(&f.legacy).unwrap().count(), 3);
    // An others-writable interior: the same refusal, differently typed, same honesty.
    let f = fixture();
    kubectl_cache(&f.legacy);
    let run = f.base.join("run");
    fs::set_permissions(&run, fs::Permissions::from_mode(0o772)).unwrap();
    match retire_legacy_cache(&f.base, &f.legacy, MissingLegacyPath::EnsureTombstone).unwrap_err() {
        RetirementStop::Preflight(StopReason::Refused { path, why }) => {
            assert_eq!(path, run);
            assert_eq!(why, EntryRefusal::WritableByOthers);
        }
        other => panic!("expected the others-writable refusal, got {other:?}"),
    }
    assert_eq!(mode(&run), 0o772, "never healed");
    assert_eq!(fs::read_dir(&f.legacy).unwrap().count(), 3);
}

#[test]
#[cfg(unix)]
fn a_grouped_dirs_refuse_through_the_control_group_seams_two_branches() {
    // The control-group seam's two branches, judged in the retirement's two layers: a
    // grouped parent (`0770`, group-write, no other-write) in the CHAIN is this
    // account's to write when the group is shared — `WritableByOthers` — and passes
    // the chain's private-only judgement when the group is the account's alone; a
    // grouped LEGACY-TREE directory is refused in both cases, because the strict
    // owner-only boundary refuses group bits whatever the group is. The guards are
    // strictly sequential (no nested premature drop), and the fixtures' embedded
    // `group_alone(false)` is what lets every `0660` file in the other tests retire
    // with a shared group, without a single host NSS lookup.
    let root = tempfile::tempdir().unwrap();
    let base = root.path().join("local-data");
    let run = base.join("run");
    let legacy = run.join("kube-cache");
    owner_only_dir(&base);
    owner_only_dir(&run);
    owner_only_dir(&legacy);
    write_0660(&legacy.join("http_127.0.0.1-6443.json"), b"root");
    fs::set_permissions(&run, fs::Permissions::from_mode(0o770)).unwrap();
    fs::set_permissions(&legacy, fs::Permissions::from_mode(0o770)).unwrap();
    let shared_group = pretend::group_alone(false);
    match retire_legacy_cache(&base, &legacy, MissingLegacyPath::EnsureTombstone).unwrap_err() {
        RetirementStop::Preflight(StopReason::Refused { path, why }) => {
            assert_eq!(path, run);
            assert_eq!(why, EntryRefusal::WritableByOthers);
        }
        other => panic!("expected the grouped-parent refusal, got {other:?}"),
    }
    drop(shared_group);
    assert_eq!(fs::read_dir(&legacy).unwrap().count(), 1);
    let alone_group = pretend::group_alone(true);
    match retire_legacy_cache(&base, &legacy, MissingLegacyPath::EnsureTombstone).unwrap_err() {
        RetirementStop::Preflight(StopReason::Refused { path, why }) => {
            assert_eq!(path, legacy);
            assert_eq!(why, EntryRefusal::WiderThanOwnerOnly { mode: Some(0o770) });
        }
        other => panic!("expected the grouped-root refusal, got {other:?}"),
    }
    drop(alone_group);
    assert_eq!(mode(&run), 0o770, "never healed");
    assert_eq!(mode(&legacy), 0o770, "never healed");
    assert_eq!(fs::read_dir(&legacy).unwrap().count(), 1);
}

#[test]
#[cfg(unix)]
fn a_normal_private_0755_interior_passes_but_a_wide_root_is_refused() {
    // The chain keeps the existing runtime rules: a normal private parent only this
    // account can write passes where it stands — and is never chmodded.
    let f = fixture();
    let run = f.base.join("run");
    fs::set_permissions(&run, fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(kubectl_cache(&f.legacy), 3);
    assert_eq!(
        retire_legacy_cache(&f.base, &f.legacy, MissingLegacyPath::EnsureTombstone).unwrap(),
        Retirement::Retired { removed: 3 }
    );
    assert_tombstone(&f.legacy);
    assert_eq!(mode(&run), 0o755);
    // The cache root is the strict boundary: `0755` — this account's, writable by no
    // one else, yet wider than owner-only — refuses before anything is deleted.
    let f = fixture();
    assert_eq!(kubectl_cache(&f.legacy), 3);
    fs::set_permissions(&f.legacy, fs::Permissions::from_mode(0o755)).unwrap();
    match retire_legacy_cache(&f.base, &f.legacy, MissingLegacyPath::EnsureTombstone).unwrap_err() {
        RetirementStop::Preflight(StopReason::Refused { path, why }) => {
            assert_eq!(path, f.legacy);
            assert_eq!(why, EntryRefusal::WiderThanOwnerOnly { mode: Some(0o755) });
        }
        other => panic!("expected the wide-root refusal, got {other:?}"),
    }
    assert_eq!(mode(&f.legacy), 0o755);
    assert_eq!(fs::read_dir(&f.legacy).unwrap().count(), 3);
}

#[test]
#[cfg(unix)]
fn an_already_retired_path_still_has_its_chain_judged() {
    // The tombstone is never accepted past an unsafe chain: existence is not trust.
    let f = fixture();
    drop(create_new(&f.legacy).unwrap());
    let foreign = pretend::foreign_owner(&f.base.join("run"));
    match retire_legacy_cache(&f.base, &f.legacy, MissingLegacyPath::LeaveAbsent).unwrap_err() {
        RetirementStop::Preflight(StopReason::Refused { path, why }) => {
            assert_eq!(path, f.base.join("run"));
            assert_eq!(why, EntryRefusal::ForeignOwner);
        }
        other => panic!("expected the chain refusal, got {other:?}"),
    }
    drop(foreign);
    assert_tombstone(&f.legacy);
}

#[test]
#[cfg(unix)]
fn every_unsafe_descendant_refuses_the_whole_preflight_without_any_delete() {
    // A symlinked file deep in the tree.
    refuses_in_preflight(|f| {
        let target = f.base.join("outside.json");
        fs::write(&target, b"keep").unwrap();
        let link = f.legacy.join("discovery").join("escape");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        (link, EntryRefusal::Symlink)
    });
    // A symlinked directory at the root.
    refuses_in_preflight(|f| {
        let outside = f._root.path().join("outside-dir");
        owner_only_dir(&outside);
        let link = f.legacy.join("http-store");
        std::os::unix::fs::symlink(&outside, &link).unwrap();
        (link, EntryRefusal::Symlink)
    });
    // A socket: a special entry, never an ordinary cache file.
    refuses_in_preflight(|f| {
        let socket = f.legacy.join("http").join("round_tripper");
        std::os::unix::net::UnixListener::bind(&socket).unwrap();
        (socket, EntryRefusal::SpecialFile)
    });
    // A world-writable file: kubectl's 0660 is group-write only, never this.
    refuses_in_preflight(|f| {
        let wide = f.legacy.join("http").join("round_tripper");
        fs::write(&wide, b"http").unwrap();
        fs::set_permissions(&wide, fs::Permissions::from_mode(0o662)).unwrap();
        (wide, EntryRefusal::WorldWritable { mode: Some(0o662) })
    });
    // A wide nested directory.
    refuses_in_preflight(|f| {
        let wide = f.legacy.join("discovery");
        fs::set_permissions(&wide, fs::Permissions::from_mode(0o755)).unwrap();
        (wide, EntryRefusal::WiderThanOwnerOnly { mode: Some(0o755) })
    });
}

#[test]
#[cfg(unix)]
fn a_multiply_linked_file_refuses_and_the_twin_stands() {
    let f = fixture();
    assert_eq!(kubectl_cache(&f.legacy), 3);
    let linked = write_0660(&f.legacy.join("linked.json"), b"linked");
    let twin = f.base.join("run").join("twin.json");
    fs::hard_link(&linked, &twin).unwrap();
    match retire_legacy_cache(&f.base, &f.legacy, MissingLegacyPath::EnsureTombstone).unwrap_err() {
        RetirementStop::Preflight(StopReason::Refused { path, why }) => {
            assert_eq!(path, linked);
            assert_eq!(why, EntryRefusal::MultipleLinks { links: 2 });
        }
        other => panic!("expected the multiply-linked refusal, got {other:?}"),
    }
    // Both names stand, unbroken and unhealed; nothing else was deleted.
    assert_eq!(fs::read(&linked).unwrap(), b"linked");
    assert_eq!(fs::symlink_metadata(&linked).unwrap().nlink(), 2);
    assert_eq!(fs::read(&twin).unwrap(), b"linked");
    assert_eq!(fs::read_dir(&f.legacy).unwrap().count(), 4);
}

#[test]
#[cfg(windows)]
fn a_multiply_linked_file_preflight_refuses_with_both_names_intact() {
    // The Windows shape of the hardlink refusal, through the same cli-core probe the
    // tombstone validator reads: an owned fixture built with the owner-only creators
    // and ordinary fs APIs — no Unix modes, no Unix imports. Native-Windows compilation
    // and behaviour are release gates elsewhere; this proves the source path end to end
    // only where the probe compiles.
    let root = tempfile::tempdir().unwrap();
    let base = root.path().join("local-data");
    let run = base.join("run");
    let legacy = run.join("kube-cache");
    cli_core::owner_only::create_dir(&base).unwrap();
    cli_core::owner_only::create_dir(&run).unwrap();
    cli_core::owner_only::create_dir(&legacy).unwrap();
    let linked = legacy.join("linked.json");
    fs::write(&linked, b"linked").unwrap();
    let twin = run.join("twin.json");
    fs::hard_link(&linked, &twin).unwrap();
    match retire_legacy_cache(&base, &legacy, MissingLegacyPath::EnsureTombstone).unwrap_err() {
        RetirementStop::Preflight(StopReason::Refused { path, why }) => {
            assert_eq!(path, linked);
            assert_eq!(why, EntryRefusal::MultipleLinks { links: 2 });
        }
        other => panic!("expected the multiply-linked refusal, got {other:?}"),
    }
    // Both names stand, contents intact, nothing deleted before the refusal.
    assert_eq!(fs::read(&linked).unwrap(), b"linked");
    assert_eq!(fs::read(&twin).unwrap(), b"linked");
}

#[test]
#[cfg(unix)]
fn a_foreign_descendant_refuses_the_whole_preflight_without_any_delete() {
    let f = fixture();
    kubectl_cache(&f.legacy);
    let theirs = write_0660(&f.legacy.join("http").join("theirs.json"), b"theirs");
    let before = snapshot(&f.legacy);
    let foreign = pretend::foreign_owner(&theirs);
    match retire_legacy_cache(&f.base, &f.legacy, MissingLegacyPath::EnsureTombstone).unwrap_err() {
        RetirementStop::Preflight(StopReason::Refused { path, why }) => {
            assert_eq!(path, theirs);
            assert_eq!(why, EntryRefusal::ForeignOwner);
        }
        other => panic!("expected the foreign-descendant refusal, got {other:?}"),
    }
    drop(foreign);
    assert_eq!(snapshot(&f.legacy), before);
    assert!(f.legacy.is_dir());
}

#[test]
#[cfg(unix)]
fn a_controlled_change_between_preflight_and_sweep_stops_the_sweep_honestly() {
    let f = fixture();
    assert_eq!(kubectl_cache(&f.legacy), 3);
    let target = f._root.path().join("late-target");
    owner_only_dir(&target);
    let injected = f.legacy.join("late-link");
    let hook_target = target.clone();
    let hook_link = injected.clone();
    testing::once_after_preflight(move || {
        std::os::unix::fs::symlink(&hook_target, &hook_link).unwrap();
    });
    match retire_legacy_cache(&f.base, &f.legacy, MissingLegacyPath::EnsureTombstone).unwrap_err() {
        RetirementStop::Swept { removed, reason } => {
            assert!(removed <= 3, "an honest partial count: {removed}");
            match reason {
                StopReason::Refused { path, why } => {
                    assert_eq!(path, injected);
                    assert_eq!(why, EntryRefusal::Symlink);
                }
                other => panic!("expected the late-link refusal, got {other:?}"),
            }
        }
        other => panic!("expected a swept-phase stop, got {other:?}"),
    }
    // The injected link was rechecked before any delete and stands unbroken; the
    // sweep is stopped, the root stays a directory, and no tombstone was confirmed.
    assert!(injected
        .symlink_metadata()
        .unwrap()
        .file_type()
        .is_symlink());
    assert_eq!(fs::read_dir(&target).unwrap().count(), 0);
    assert!(f.legacy.is_dir());
}

#[test]
#[cfg(unix)]
fn a_root_swapped_for_a_file_after_the_preflight_is_never_deleted() {
    // The walked directory is judged — shape and strict privacy — unconditionally at
    // the walk's own entry, before any callback can dispatch it as content: a root
    // swapped for an ordinary file after a clean preflight refuses `NotADirectory` at
    // its exact path, and the swap is never walked, judged as a cache file, or
    // deleted.
    let f = fixture();
    owner_only_dir(&f.legacy);
    let swapped = f.legacy.clone();
    testing::once_after_preflight(move || {
        fs::remove_dir(&swapped).unwrap();
        fs::write(&swapped, b"not a cache").unwrap();
        fs::set_permissions(&swapped, fs::Permissions::from_mode(0o600)).unwrap();
    });
    match retire_legacy_cache(&f.base, &f.legacy, MissingLegacyPath::EnsureTombstone).unwrap_err() {
        RetirementStop::Swept { removed, reason } => {
            assert_eq!(removed, 0, "a swapped root is never removable content");
            match reason {
                StopReason::Refused { path, why } => {
                    assert_eq!(path, f.legacy);
                    assert_eq!(why, EntryRefusal::NotADirectory);
                }
                other => panic!("expected the swapped-root refusal, got {other:?}"),
            }
        }
        other => panic!("expected the swapped-root stop, got {other:?}"),
    }
    // The swapped file stands byte-for-byte at its mode — never deleted, never
    // replaced by a tombstone.
    assert_eq!(fs::read(&f.legacy).unwrap(), b"not a cache");
    assert_eq!(mode(&f.legacy), 0o600);
}

#[test]
#[cfg(unix)]
fn a_sweep_removal_failure_stops_with_an_honest_partial_count() {
    let f = fixture();
    owner_only_dir(&f.legacy);
    for name in ["a.json", "b.json", "c.json"] {
        write_0660(&f.legacy.join(name), name.as_bytes());
    }
    testing::fail_removal_after(1, std::io::ErrorKind::Other);
    match retire_legacy_cache(&f.base, &f.legacy, MissingLegacyPath::EnsureTombstone).unwrap_err() {
        RetirementStop::Swept { removed, reason } => {
            assert_eq!(removed, 1, "one file went before the injected failure");
            match reason {
                StopReason::Io { path, source } => {
                    assert_eq!(source.to_string(), "injected legacy-cache removal failure");
                    assert_eq!(path.parent().unwrap(), f.legacy.as_path());
                }
                other => panic!("expected the injected removal failure, got {other:?}"),
            }
        }
        other => panic!("expected a swept-phase stop, got {other:?}"),
    }
    // Exactly one file is gone; the failing file and the untouched one stand; the
    // root stays a directory and no tombstone was confirmed.
    let left = fs::read_dir(&f.legacy).unwrap().count();
    assert_eq!(left, 2);
    assert!(f.legacy.is_dir());
}

#[test]
#[cfg(unix)]
fn a_file_vanishing_at_its_own_removal_stops_the_sweep() {
    // Deterministic file case: the flat tree holds ONE file, so the first removal is
    // that file. The seam injects its NotFound fault (the entry never actually
    // vanished — the removal simply fails), and the sweep stops with an exact
    // `removed` count at the file's exact path.
    let f = fixture();
    owner_only_dir(&f.legacy);
    let only = write_0660(&f.legacy.join("only.json"), b"only");
    testing::fail_removal_after(0, std::io::ErrorKind::NotFound);
    match retire_legacy_cache(&f.base, &f.legacy, MissingLegacyPath::EnsureTombstone).unwrap_err() {
        RetirementStop::Swept { removed, reason } => {
            assert_eq!(removed, 0);
            match reason {
                StopReason::Io { path, source } => {
                    assert_eq!(path, only);
                    assert_eq!(source.kind(), std::io::ErrorKind::NotFound);
                }
                other => panic!("expected the vanished-file stop, got {other:?}"),
            }
        }
        other => panic!("expected a swept-phase stop, got {other:?}"),
    }
    // The injected fault means the removal did not happen: the file stands, and no
    // tombstone was confirmed.
    assert_eq!(fs::read(&only).unwrap(), b"only");
    assert!(f.legacy.is_dir());
}

#[test]
#[cfg(unix)]
fn a_subdirectory_vanishing_at_its_own_removal_stops_the_sweep() {
    // Deterministic directory case: the tree holds ONE empty child directory, so the
    // first removal is that directory's own (freshly rechecked, then failed by the
    // injected NotFound fault — the directory never actually vanished). The sweep
    // stops at the child's exact path with `removed: 0`.
    let f = fixture();
    owner_only_dir(&f.legacy);
    owner_only_dir(&f.legacy.join("sub"));
    testing::fail_removal_after(0, std::io::ErrorKind::NotFound);
    match retire_legacy_cache(&f.base, &f.legacy, MissingLegacyPath::EnsureTombstone).unwrap_err() {
        RetirementStop::Swept { removed, reason } => {
            assert_eq!(removed, 0);
            match reason {
                StopReason::Io { path, source } => {
                    assert_eq!(path, f.legacy.join("sub"));
                    assert_eq!(source.kind(), std::io::ErrorKind::NotFound);
                }
                other => panic!("expected the vanished-subdir stop, got {other:?}"),
            }
        }
        other => panic!("expected a swept-phase stop, got {other:?}"),
    }
    // The injected fault means the removal did not happen: the directory stands, and
    // no tombstone was confirmed.
    assert!(f.legacy.join("sub").is_dir());
    assert!(f.legacy.is_dir());
}

#[test]
#[cfg(unix)]
fn a_repopulated_root_refuses_its_own_removal() {
    let f = fixture();
    assert_eq!(kubectl_cache(&f.legacy), 3);
    let reappeared = f.legacy.join("reappeared.json");
    let hook = reappeared.clone();
    testing::once_before_root_removal(move || {
        fs::write(&hook, b"again").unwrap();
    });
    match retire_legacy_cache(&f.base, &f.legacy, MissingLegacyPath::EnsureTombstone).unwrap_err() {
        RetirementStop::Swept { removed, reason } => {
            assert_eq!(removed, 3);
            match reason {
                StopReason::Refused { path, why } => {
                    assert_eq!(path, f.legacy);
                    assert_eq!(why, EntryRefusal::RootRepopulated);
                }
                other => panic!("expected the repopulation stop, got {other:?}"),
            }
        }
        other => panic!("expected the repopulation stop, got {other:?}"),
    }
    // The root stands with what repopulated it; no tombstone replaced it.
    assert!(f.legacy.is_dir());
    assert_eq!(fs::read(&reappeared).unwrap(), b"again");
}

#[test]
#[cfg(unix)]
fn a_root_that_vanishes_before_its_own_removal_stops_the_retirement() {
    // A root removed by a racer between the sweep and its own removal is not a free
    // pass to the tombstone: the fresh recheck names the vanished path, and the
    // retirement stops there — nothing is conjured after the removal error.
    let f = fixture();
    assert_eq!(kubectl_cache(&f.legacy), 3);
    let hook = f.legacy.clone();
    testing::once_before_root_removal(move || {
        fs::remove_dir(&hook).unwrap();
    });
    match retire_legacy_cache(&f.base, &f.legacy, MissingLegacyPath::EnsureTombstone).unwrap_err() {
        RetirementStop::Swept { removed, reason } => {
            assert_eq!(removed, 3);
            match reason {
                StopReason::Io { path, source } => {
                    assert_eq!(path, f.legacy);
                    assert_eq!(source.kind(), std::io::ErrorKind::NotFound);
                }
                other => panic!("expected the vanished-root stop, got {other:?}"),
            }
        }
        other => panic!("expected the vanished-root stop, got {other:?}"),
    }
    assert!(!f.legacy.exists(), "nothing was conjured after the stop");
}

#[test]
#[cfg(unix)]
fn a_tombstone_collision_after_the_cleanup_fails_explicitly() {
    let f = fixture();
    assert_eq!(kubectl_cache(&f.legacy), 3);
    let hook = f.legacy.clone();
    testing::once_before_tombstone(move || {
        // The racer takes the freed path with a nonempty file before the exclusive
        // creation lands.
        fs::write(&hook, b"occupied").unwrap();
    });
    match retire_legacy_cache(&f.base, &f.legacy, MissingLegacyPath::EnsureTombstone).unwrap_err() {
        RetirementStop::Swept { removed, reason } => {
            assert_eq!(removed, 3);
            match reason {
                StopReason::Refused { path, why } => {
                    assert_eq!(path, f.legacy);
                    assert_eq!(why, EntryRefusal::LateCollision);
                }
                other => panic!("expected the tombstone collision, got {other:?}"),
            }
        }
        other => panic!("expected the tombstone collision, got {other:?}"),
    }
    // The collision is explicit: the colliding entry was never validated away,
    // truncated, replaced or retried, and the path holds exactly what the racer left.
    assert_eq!(fs::read(&f.legacy).unwrap(), b"occupied");
    assert_eq!(fs::symlink_metadata(&f.legacy).unwrap().len(), 8);
}

#[test]
fn a_base_spelled_through_a_parent_dir_refuses_before_any_read() {
    let root = tempfile::tempdir().unwrap();
    // A `..` inside the base's own spelling would alias the trusted anchor through a
    // lexical climb: refused, naming the base, before any filesystem read.
    let base = root.path().join("local-data").join("..").join("local-data");
    let legacy = base.join("run").join("kube-cache");
    match retire_legacy_cache(&base, &legacy, MissingLegacyPath::LeaveAbsent).unwrap_err() {
        RetirementStop::Preflight(StopReason::Refused { path, why }) => {
            assert_eq!(path, base);
            assert_eq!(why, EntryRefusal::NotUnderBase);
        }
        other => panic!("expected the base-geometry refusal, got {other:?}"),
    }
    assert_eq!(fs::read_dir(root.path()).unwrap().count(), 0);
}

#[test]
fn a_path_that_is_not_the_exact_declared_root_refuses_before_any_read() {
    let root = tempfile::tempdir().unwrap();
    let base = root.path().join("local-data");
    let legacy = base.join("run").join("kube-cache");
    let bad = [
        // The base itself is never a legacy root.
        (base.clone(), base.clone(), base.clone()),
        // A `..` spelling is never an exact intended root.
        (
            base.clone(),
            base.join("run").join("..").join("kube-cache"),
            base.join("run").join("..").join("kube-cache"),
        ),
        // Anything the base does not prefix is not under it.
        (
            base.clone(),
            root.path().join("elsewhere").join("kube-cache"),
            root.path().join("elsewhere").join("kube-cache"),
        ),
        // A relative legacy root cannot be handed to a no-cwd leaf.
        (
            base.clone(),
            PathBuf::from("relative/kube-cache"),
            PathBuf::from("relative/kube-cache"),
        ),
        // Nor a relative base.
        (
            PathBuf::from("relative-base"),
            legacy.clone(),
            PathBuf::from("relative-base"),
        ),
    ];
    for (base, legacy, expected) in bad {
        match retire_legacy_cache(&base, &legacy, MissingLegacyPath::LeaveAbsent).unwrap_err() {
            RetirementStop::Preflight(StopReason::Refused { path, why }) => {
                assert_eq!(path, expected);
                assert_eq!(why, EntryRefusal::NotUnderBase);
            }
            other => panic!("expected the geometry refusal for {legacy:?}, got {other:?}"),
        }
    }
    // Nothing was ever created anywhere.
    assert_eq!(fs::read_dir(root.path()).unwrap().count(), 0);
}
