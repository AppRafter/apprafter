// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The one-writer notifier lock per data directory (B97 prerequisite):
//! an exclusive, nonblocking, advisory kernel lock on
//! `notifier/lock` under the CALLER'S trusted app-data root, held by an
//! RAII guard for the writer's whole life. Nothing here discovers an
//! environment, a config dir or a user home, and the safety of the root
//! and the confidentiality of the notifier child are ensured and
//! validated through the existing shared `super::inbox::io` helpers —
//! the container verdict for the root ([`super::inbox::io::
//! ensure_safe_container`], WI-968) and the full strict check for the
//! child — never a copied privacy algorithm, never a tightening, healing,
//! deletion or repair of any existing object.
//!
//! The lock file carries NO contents and NO protocol — no pid, no time
//! lease, no heartbeat, no bytes written or read here. A missing file is
//! created through the existing exclusive owner-only
//! `owner_only::create_new_shared` (owner-only from before its first byte,
//! `AlreadyExists` when the name is taken — never a clobber); an
//! EXISTING name is validated first the strict way — a regular,
//! no-link, owner-only file through the shared
//! [`super::inbox::io::ensure_confidential`] — and then opened
//! read-only through the existing `owner_only::open_secret` inside
//! `owner_only::without_tightening`, so no DACL is altered. The lock
//! itself is std's nonblocking exclusive `File::try_lock` (stable on the
//! required 1.95, no dependency): `WouldBlock` answers the typed
//! [`LockError::Busy`] — the documented second-instance state — which is
//! a variant of its own, never folded into a refusal or an IO error.
//! Release is owned and explicit: the ACQUIRING process's drop sends the
//! kernel's unlock (`File::unlock`) before the handle closes, so an
//! incidental duplicate of the open file description — the kind an
//! unexec'd `fork` child holds of its parent's every descriptor — cannot
//! extend the writer's lifetime past the owner's drop (a close-only
//! release could: the child's inherited reference keeps the description,
//! and with it the advisory lock, held after both known owners are gone;
//! that is the deterministic WI-823 mechanism the fork fixture pins). A
//! guard copy inside such a child is NOT the owner: the acquisition's
//! process identity is retained in memory only (the file stays
//! contentless), and a drop that answers a different pid stays
//! close-only, so it can never unlock a still-live parent's lock through
//! the shared description. An unlock that itself fails stays fail-closed:
//! the handle then closes, and a closed last reference releases the lock
//! while any surviving copy keeps it held — either way no second writer
//! is ever admitted. The file is NEVER unlinked, replaced, renamed or
//! truncated on release or on any error, because a replaced inode would
//! license two writers at once.
//!
//! Honesty: between the exclusive create refusing `AlreadyExists`, the
//! validation and the open, another same-owner process may still swap
//! the name — this primitive holds the lock on the object it actually
//! opened and claims no TOCTOU or symlink-security immunity; same-owner
//! races stay possible. The final native runtime consumes this
//! primitive: it decides that [`LockError::Busy`] means the second
//! instance runs without notifier or tray behind the explicit
//! "Another AppRafter is checking these targets" state. No command,
//! handler, wire type, UI or native notifier ships here.

use std::fs::{File, TryLockError};
use std::io::ErrorKind;
use std::path::Path;

use cli_core::owner_only;

use super::inbox::io::{ensure_confidential, ensure_notifier_dir};
use super::inbox::InboxError;

// WI-823's fork-inheritance fixture: deterministic, owned, kernel-locked
// evidence about release completeness under an incidental inherited
// descriptor. The fork discipline is Unix-only, so the module only exists
// there.
#[cfg(all(test, unix))]
#[path = "instance_lock_fork_tests.rs"]
mod fork_tests;

/// The trusted root's notifier child: the accepted shared layout.
const NOTIFIER_DIR: &str = "notifier";

/// The lock file's exact leaf name under the notifier child.
const LOCK_FILE: &str = "lock";

/// Why one acquisition answered no guard: [`LockError::Busy`] is the
/// second writer's own typed state; everything else is the existing
/// coded refusal unit, carried unchanged.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LockError {
    /// Another writer holds `notifier/lock` on this data directory (the
    /// kernel's advisory lock answered `WouldBlock`): the second
    /// instance runs without notifier or tray. Distinct from every
    /// refusal below.
    Busy,
    /// An owned path or the existing lock file refused exactly as it
    /// stands: [`InboxError::NotConfidential`] for a link, a wrong type,
    /// a wide or foreign object, [`InboxError::Io`] for a failed open
    /// or lock. Nothing is tightened, healed, replaced or deleted.
    Refused(InboxError),
}

/// The exclusive notifier writer lock for one data directory, held until
/// this guard drops: the acquiring process's drop unlocks the kernel lock
/// explicitly and the handle then closes; a forked child's guard copy
/// stays close-only (see the module docs). The file is left on disk
/// exactly as it stands.
#[derive(Debug)]
pub struct WriterLock {
    /// The locked handle, held on purpose: its close is the release's
    /// last step.
    _file: File,
    /// The acquiring process's identity, IN MEMORY ONLY (the lock file
    /// stays contentless): a fork child shares the locked open file
    /// description, and an unlock sent through that shared description
    /// would release the still-live parent's lock — so a drop answering
    /// a different pid stays close-only. The identity reads through
    /// `std::process::id`, which answers the real OS pid in an unexec'd
    /// fork child too; a stale value there would fail OPEN (a copy
    /// unlocking the live parent), which the child-copy fork fixture
    /// pins byte-precisely.
    acquired_by_pid: u32,
}

impl WriterLock {
    /// Takes the exclusive writer lock for the caller's trusted app-data
    /// root. The confidential notifier child is ensured through the
    /// shared helpers; a missing lock file is created exclusively and
    /// owner-only; an existing one is strictly validated before it is
    /// opened without tightening; the kernel's nonblocking exclusive
    /// lock answers [`LockError::Busy`] when another writer holds it.
    pub fn acquire(root: &Path) -> Result<Self, LockError> {
        ensure_notifier_dir(root).map_err(LockError::Refused)?;
        let path = root.join(NOTIFIER_DIR).join(LOCK_FILE);
        let file = match owner_only::create_new_shared(&path) {
            Ok(file) => file,
            Err(e)
                if e.kind() == ErrorKind::AlreadyExists
                    || (cfg!(windows)
                        && e.kind() == ErrorKind::PermissionDenied
                        && std::fs::symlink_metadata(&path).is_ok()) =>
            {
                // The existing leaf must be a REGULAR file before
                // anything opens it: the strict confidentiality precheck
                // alone would pass a FIFO or a socket (its type check is
                // only "not a directory"), and opening a FIFO blocks
                // forever — the same explicit regular-file requirement
                // as the shared read/write helpers. The leaf's privacy
                // and type are then checked as a whole; nothing is
                // followed, healed or repaired.
                let meta = std::fs::symlink_metadata(&path)
                    .map_err(|e| LockError::Refused(InboxError::Io(e.kind())))?;
                if !meta.is_file() {
                    return Err(LockError::Refused(InboxError::NotConfidential));
                }
                ensure_confidential(&path, false).map_err(LockError::Refused)?;
                owner_only::without_tightening(|| owner_only::open_secret(&path))
                    .map_err(|e| LockError::Refused(InboxError::Io(e.kind())))?
            }
            Err(e) => return Err(LockError::Refused(InboxError::Io(e.kind()))),
        };
        match file.try_lock() {
            Ok(()) => Ok(Self {
                _file: file,
                acquired_by_pid: std::process::id(),
            }),
            Err(TryLockError::WouldBlock) => Err(LockError::Busy),
            Err(TryLockError::Error(e)) => Err(LockError::Refused(InboxError::Io(e.kind()))),
        }
    }
}

impl Drop for WriterLock {
    /// The owned release: the acquiring process sends the kernel's unlock,
    /// so the lock cannot outlive the guard through an incidental
    /// duplicated description, and the handle then closes. A fork child's
    /// copy answers a different pid and stays close-only — through the
    /// shared description its unlock would kill the live parent's lock.
    /// An unlock failure is swallowed DELIBERATELY and stays fail-closed:
    /// with no surviving copy the closing last reference releases the
    /// lock; with one, the lock stays held and every later acquire answers
    /// Busy — no path ever admits a second writer. The file is never
    /// unlinked, replaced or truncated here.
    fn drop(&mut self) {
        if std::process::id() != self.acquired_by_pid {
            return;
        }
        let _ = self._file.unlock();
    }
}
