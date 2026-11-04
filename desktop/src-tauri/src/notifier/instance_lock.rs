// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The one-writer notifier lock per data directory (B97 prerequisite):
//! an exclusive, nonblocking, advisory kernel lock on
//! `notifier/lock` under the CALLER'S trusted app-data root, held by an
//! RAII guard for the writer's whole life. Nothing here discovers an
//! environment, a config dir or a user home, and the confidentiality of
//! the root and of the notifier child is ensured and validated through
//! the existing shared `super::inbox::io` helpers — never a copied
//! privacy algorithm, never a tightening, healing, deletion or repair
//! of any existing object.
//!
//! The lock file carries NO contents and NO protocol — no pid, no time
//! lease, no heartbeat, no bytes written or read here. A missing file is
//! created through the existing exclusive owner-only
//! `owner_only::create_new` (owner-only from before its first byte,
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
//! Dropping the guard closes the handle and the kernel releases the
//! lock; the file is NEVER unlinked, replaced, renamed or truncated on
//! release or on any error, because a replaced inode would license two
//! writers at once.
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
/// this guard drops: the drop closes the handle, the kernel releases the
/// lock, and the file is left on disk exactly as it stands.
#[derive(Debug)]
pub struct WriterLock {
    /// The locked handle, held on purpose: its close is the whole
    /// release.
    _file: File,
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
        let file = match owner_only::create_new(&path) {
            Ok(file) => file,
            Err(e) if e.kind() == ErrorKind::AlreadyExists => {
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
            Ok(()) => Ok(Self { _file: file }),
            Err(TryLockError::WouldBlock) => Err(LockError::Busy),
            Err(TryLockError::Error(e)) => Err(LockError::Refused(InboxError::Io(e.kind()))),
        }
    }
}
