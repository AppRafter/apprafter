// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! WI-800: the notifier writer lock's own integration tests (the B97
//! prerequisite primitive only), over the ACTUAL owned filesystem and
//! the actual std kernel lock. The accepted WI-791 harness is mounted
//! whole as a PUBLIC child module — its one hundred sixteen existing
//! tests ride along and stay distinguishable because every test this
//! file adds is named `lock_` — and the new production leaf is mounted
//! the same way production wiring will mount it: its `super::inbox`
//! sibling route lands on this file's root re-export.
//!
//! Fixtures are owned: every path is made through the existing
//! owner-only helpers inside a per-test owned temp dir, hostile file
//! shapes are installed as declared literal bytes at strict owner-only
//! protection, and every refused call asserts the object left standing
//! unchanged. Foreign ownership uses the existing `owner_only::pretend`
//! seam on owned paths only; the Unix-only mode and symlink parts are
//! guarded so the common tests stay portable. The two-open exclusion
//! here IS the kernel's advisory lock across independent open file
//! descriptions (and across processes it behaves the same); no separate
//! helper binary is shipped and the native runtime, second-instance UI,
//! commands and wire types are NOT claimed here — that integration is
//! explicit future work. No wall clock, live cluster, credential, host
//! account or system path is read, and no Cyrillic appears anywhere.

#[path = "notifier_inbox_store.rs"]
pub mod inbox_harness;

// The mounted leaf's `super::inbox` sibling route lands HERE.
pub use inbox_harness::inbox;

#[path = "../../src-tauri/src/notifier/instance_lock.rs"]
pub mod instance_lock;

#[cfg(unix)]
use std::os::unix::fs::{FileTypeExt, PermissionsExt};
use std::path::{Path, PathBuf};

use cli_core::{fsutil, owner_only};

use inbox::InboxError;
use instance_lock::{LockError, WriterLock};

/// Declared fixture bytes for a PREEXISTING lock file: the lock
/// protocol carries no contents, so whatever owner-only bytes stand
/// there must survive every acquire, drop and refusal untouched.
const SEED: &[u8] = b"wi800-preexisting-owner-only-lock-bytes";
/// The symlink test's decoy payload: pointed at, never touched.
#[cfg(unix)]
const DECOY: &[u8] = b"wi800-decoy";

/// An owned fixture root, made through the existing owner-only helper:
/// owner-only from its creation on every platform.
fn owned_root() -> owner_only::TempDir {
    owner_only::temp_dir("apprafter-wi800-").expect("an owned fixture root")
}

/// The lock file's exact path for the root (the documented layout).
fn lock_path(root: &Path) -> PathBuf {
    root.join("notifier").join("lock")
}

/// Installs a PREEXISTING lock file with the declared literal bytes at
/// strict owner-only protection (an owner-only notifier child made
/// through the existing helper, the bytes through the accepted durable
/// helper).
fn install_preexisting_lock(root: &Path, bytes: &[u8]) {
    owner_only::create_dir(&root.join("notifier")).expect("the owned notifier fixture child");
    fsutil::atomic_replace(&lock_path(root), bytes, ".lockfixture", None)
        .expect("the declared fixture lock bytes are written");
}

/// The file's permission mode (Unix-specific guard territory).
#[cfg(unix)]
fn mode_of(path: &Path) -> u32 {
    std::fs::metadata(path)
        .expect("the path exists")
        .permissions()
        .mode()
        & 0o777
}

// ── 1: one lock per data directory ─────────────────────────────────────

/// Two separate opens on one root: the first takes the lock, the second
/// answers the typed Busy state (never a refusal), and after the holder
/// drops, the lock reacquires — the file standing the whole time, never
/// unlinked.
#[test]
fn lock_two_opens_on_one_root_busy_then_drop_reacquires() {
    let dir = owned_root();
    let first = WriterLock::acquire(dir.path()).expect("the first writer takes the lock");
    let second =
        WriterLock::acquire(dir.path()).expect_err("a second open on the same root is busy");
    assert_eq!(second, LockError::Busy, "busy is its own typed state");
    // The busy answer carries no handle: a plain coded value, nothing to
    // release (`let _` silences the copy-drop lint on purpose).
    let _ = second;
    let path = lock_path(dir.path());
    assert!(path.is_file(), "the lock file stands after the busy answer");
    #[cfg(unix)]
    assert_eq!(mode_of(&path), 0o600, "owner-only from its creation");
    drop(first);
    let third = WriterLock::acquire(dir.path()).expect("the released lock reacquires");
    drop(third);
    assert!(path.is_file(), "the lock file is never unlinked on release");
}

/// Two independent data directories hold their locks at the same time:
/// one writer per directory, never one per process or per account.
#[test]
fn lock_independent_roots_hold_their_own_locks() {
    let a = owned_root();
    let b = owned_root();
    let _ga = WriterLock::acquire(a.path()).expect("root A takes its lock");
    let _gb = WriterLock::acquire(b.path()).expect("root B takes its own lock while A holds");
}

/// A PREEXISTING owner-only lock file is used, not replaced: its exact
/// declared bytes and its mode survive a whole acquire-and-drop cycle.
#[test]
fn lock_preexisting_file_is_retained_not_clobbered() {
    let dir = owned_root();
    install_preexisting_lock(dir.path(), SEED);
    let path = lock_path(dir.path());
    {
        let _guard = WriterLock::acquire(dir.path())
            .expect("an existing owner-only lock file is used, not replaced");
    }
    assert_eq!(
        std::fs::read(&path).expect("the preexisting file stands"),
        SEED,
        "the bytes are never clobbered, truncated or rewritten"
    );
    #[cfg(unix)]
    assert_eq!(mode_of(&path), 0o600, "still the owner-only file it was");
}

// ── 2: the hostile leaves refuse unchanged ─────────────────────────────

/// A symlink in the lock file's place refuses before anything follows
/// the name, and the link and its target stand exactly as they were.
#[cfg(unix)]
#[test]
fn lock_symlink_leaf_refused_and_left_standing() {
    let dir = owned_root();
    owner_only::create_dir(&dir.path().join("notifier")).expect("the owned notifier child");
    let decoy = dir.path().join("decoy.bin");
    std::fs::write(&decoy, DECOY).expect("the owned decoy bytes");
    std::os::unix::fs::symlink(&decoy, lock_path(dir.path())).expect("the owned symlink");
    let err = WriterLock::acquire(dir.path()).expect_err("a symlink leaf refuses the acquire");
    assert_eq!(
        err,
        LockError::Refused(InboxError::NotConfidential),
        "the coded refusal"
    );
    assert!(
        lock_path(dir.path())
            .symlink_metadata()
            .expect("the symlink stands")
            .file_type()
            .is_symlink(),
        "the link was never followed into a replacement and stands"
    );
    assert_eq!(
        std::fs::read(&decoy).expect("the decoy stands"),
        DECOY,
        "the pointed-at bytes unchanged"
    );
}

/// A widened existing lock file refuses with its bytes AND its width
/// untouched — no tightening, no healing — and narrow again it locks.
#[cfg(unix)]
#[test]
fn lock_wide_existing_file_refused_untightened() {
    let dir = owned_root();
    install_preexisting_lock(dir.path(), SEED);
    let path = lock_path(dir.path());
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644))
        .expect("the test widens the owned file");
    let err = WriterLock::acquire(dir.path()).expect_err("a wide file refuses the acquire");
    assert_eq!(
        err,
        LockError::Refused(InboxError::NotConfidential),
        "the coded refusal"
    );
    assert_eq!(mode_of(&path), 0o644, "no tightening: it stands as it is");
    assert_eq!(
        std::fs::read(&path).expect("the file stands"),
        SEED,
        "bytes unchanged"
    );
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))
        .expect("the test restores the owner-only mode");
    let guard = WriterLock::acquire(dir.path())
        .expect("narrow again, the very file locks: the refusal was exactly its width");
    drop(guard);
}

/// A file whose owner is another account (through the existing pretend
/// seam, on the tests' own owned path) refuses, unchanged.
#[cfg(unix)]
#[test]
fn lock_foreign_owner_refused_and_unchanged() {
    let dir = owned_root();
    install_preexisting_lock(dir.path(), SEED);
    let path = lock_path(dir.path());
    let _foreign = owner_only::pretend::foreign_owner(&path);
    let err = WriterLock::acquire(dir.path()).expect_err("a foreign owner refuses");
    assert_eq!(
        err,
        LockError::Refused(InboxError::NotConfidential),
        "the coded refusal"
    );
    drop(_foreign);
    assert_eq!(
        std::fs::read(&path).expect("the file stands"),
        SEED,
        "bytes unchanged"
    );
    assert_eq!(mode_of(&path), 0o600, "nothing tightened or deleted");
}

/// A directory planted where the lock file belongs refuses as a wrong
/// type and is left standing — never deleted, never used.
#[test]
fn lock_directory_in_its_place_refused_unchanged() {
    let dir = owned_root();
    owner_only::create_dir(&dir.path().join("notifier")).expect("the owned notifier child");
    owner_only::create_dir(&lock_path(dir.path())).expect("the test plants the wrong-typed leaf");
    let err = WriterLock::acquire(dir.path()).expect_err("a directory in the lock's place refuses");
    assert_eq!(
        err,
        LockError::Refused(InboxError::NotConfidential),
        "the coded refusal"
    );
    assert!(
        lock_path(dir.path()).is_dir(),
        "the planted directory stands, never deleted"
    );
}

/// A Unix socket planted where the lock file belongs refuses as a
/// NON-REGULAR leaf before anything opens it — `open` on a special file
/// never runs (a FIFO planted there would hang the acquire forever; the
/// socket answers ENXIO instead) — and the listening socket stands
/// exactly as the test planted it, owner-only, never deleted.
#[cfg(unix)]
#[test]
fn lock_unix_socket_in_its_place_refused_before_open() {
    let dir = owned_root();
    owner_only::create_dir(&dir.path().join("notifier")).expect("the owned notifier child");
    let path = lock_path(dir.path());
    let listener = std::os::unix::net::UnixListener::bind(&path)
        .expect("the test plants the local listening socket");
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))
        .expect("the test makes the socket owner-only");
    let err =
        WriterLock::acquire(dir.path()).expect_err("a non-regular leaf refuses before any open");
    assert_eq!(
        err,
        LockError::Refused(InboxError::NotConfidential),
        "the coded refusal, never an open of the special file"
    );
    assert_eq!(mode_of(&path), 0o600, "the socket's protection untouched");
    assert!(
        path.symlink_metadata()
            .expect("the planted socket stands")
            .file_type()
            .is_socket(),
        "the listening socket itself, never deleted or replaced"
    );
    drop(listener);
}

/// A missing trusted root refuses with the typed IO unit — readable,
/// distinct from Busy, and creating nothing.
#[test]
fn lock_missing_root_refuses_typed_not_found() {
    let dir = owned_root();
    let err = WriterLock::acquire(&dir.path().join("absent"))
        .expect_err("a missing trusted root refuses");
    assert_eq!(
        err,
        LockError::Refused(InboxError::Io(std::io::ErrorKind::NotFound)),
        "the typed IO refusal, distinct from busy"
    );
    assert!(
        !dir.path().join("absent").join("notifier").exists(),
        "a refused root creates nothing"
    );
}
