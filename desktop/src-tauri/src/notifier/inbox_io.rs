// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The inbox store's owned paths, reads and writes (WI-791):
//! `notifier/inbox-<16 lower-hex>.json` under the CALLER'S trusted
//! app-data root — nothing here discovers an environment, a config dir or
//! a user home, and nothing is tightened, healed, chmodded or deleted: an
//! owned path that fails the strict precheck is refused exactly as it
//! stands, never silently fixed.
//!
//! Confidentiality is NOT `Control::is_private` (a 0644 file of this
//! account is "private" there while every local account may read it): on
//! Unix the strict mode check (any group/other bit refuses) runs BEFORE
//! `control`, so a wide file never reaches an account/group lookup, and
//! the owner check follows only for narrow files; on Windows the existing
//! `dacl_of_path(...).is_owner_only` answers together with the owner
//! control — never a writable-only check — and a reparse point refuses
//! through std metadata alone. A link or reparse leaf refuses before any
//! helper follows the name. A NEW file and a NEW notifier child go
//! through the existing owner-only helpers; `AlreadyExists` falls to the
//! same explicit no-link/private-owner validation. The APP-DATA ROOT is
//! judged one step narrower — [`ensure_safe_container`], WI-968: it is
//! the platform-created container the app does not always make, so what
//! it needs is real, unlinked, this account's and unwritable by any other
//! account; the strict full check governs everything the app itself
//! creates beneath it.
//!
//! Reads go through `owner_only::read_secret` inside
//! `without_tightening` — the strict precheck ran first, so the read
//! alters no DACL — bounded by the technical 64 MiB ceiling before and
//! after; a missing file is the legitimate empty store, while refused or
//! corrupt bytes never become empty. Writes go through the accepted
//! `fsutil::replace_durable` (owner-only `None` mode: the temp file is
//! protected from its first byte and the same-volume rename keeps it), an
//! existing destination prechecked, never silently widened or tightened.
//! A post-rename `Err` may have published bytes: that is the helper's own
//! documented semantics, never a rollback — the next stateless operation
//! reloads the disk. Same-owner races stay possible and the caller
//! serializes operations: this is the owned-file contract above, not a
//! TOCTOU or symlink-security certificate.

use std::io;
use std::path::{Path, PathBuf};

use cli_core::{fsutil, owner_only};

use super::InboxError;

/// The technical private-file ceiling: 64 MiB, bounding the read and the
/// encoded write; never a trim of typed keys or a business cap.
pub(super) const MAX_FILE_BYTES: u64 = 64 * 1024 * 1024;

/// The validated per-store key: exactly `Env::data_store_identifier`'s 16
/// ASCII lower-hex bytes — accepted, never rederived or hashed here. The
/// filename carries it and the file root repeats it, so bytes swapped
/// across stores refuse instead of displaying.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoreKey {
    hex: String,
}

impl StoreKey {
    /// Validates the accepted 16-byte identifier: every byte an ASCII
    /// lower-hex digit.
    pub fn from_bytes(bytes: &[u8; 16]) -> Result<Self, InboxError> {
        if bytes.iter().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
            Ok(Self {
                hex: String::from_utf8_lossy(bytes).into_owned(),
            })
        } else {
            Err(InboxError::InvalidStoreKey)
        }
    }

    /// The key's exact hex spelling: the filename and the file root carry it.
    pub fn hex(&self) -> &str {
        &self.hex
    }
}

/// The notifier folder child under the caller's trusted root.
const NOTIFIER_DIR: &str = "notifier";

/// The durable replace's temp-file prefix (`<prefix>XXXXXX.tmp`).
const TEMP_PREFIX: &str = ".inbox";

/// `FILE_ATTRIBUTE_REPARSE_POINT` (winnt.h), as std reports it.
#[cfg(windows)]
const REPARSE_POINT: u32 = 0x0000_0400;

/// The leaf of an EXISTING path carries no link: a symlink refuses on
/// every platform and a Windows reparse point refuses through std
/// metadata alone — all before any helper follows the name.
fn reject_link_leaf(meta: &std::fs::Metadata) -> Result<(), InboxError> {
    if meta.file_type().is_symlink() {
        return Err(InboxError::NotConfidential);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & REPARSE_POINT != 0 {
            return Err(InboxError::NotConfidential);
        }
    }
    Ok(())
}

/// The strict confidentiality precheck of an EXISTING owned directory or
/// regular file at `path`: the leaf checked first, the type as asked, on
/// Unix no group/other permission bit (checked BEFORE `control`, so a
/// wide file never reaches an account/group database lookup) plus a
/// trusted owner — never `is_private` alone — and on Windows the existing
/// owner-only DACL read by path plus the owner control. Nothing is read
/// from the contents and nothing is changed; every refusal is the same
/// coded unit, never a diagnostic.
pub(crate) fn ensure_confidential(path: &Path, want_dir: bool) -> Result<(), InboxError> {
    let meta = std::fs::symlink_metadata(path).map_err(|e| InboxError::Io(e.kind()))?;
    reject_link_leaf(&meta)?;
    if meta.is_dir() != want_dir {
        return Err(InboxError::NotConfidential);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if meta.permissions().mode() & 0o077 != 0 {
            return Err(InboxError::NotConfidential);
        }
    }
    let control = owner_only::control(path).map_err(|e| InboxError::Io(e.kind()))?;
    if control.foreign_owner {
        return Err(InboxError::NotConfidential);
    }
    #[cfg(windows)]
    if !owner_only::dacl_of_path(path)
        .map_err(|e| InboxError::Io(e.kind()))?
        .is_owner_only()
    {
        return Err(InboxError::NotConfidential);
    }
    Ok(())
}

/// The APP-DATA CONTAINER's safety precheck (WI-968), one step narrower
/// than [`ensure_confidential`]: the leaf checked first (a link or reparse
/// point refuses, a wrong type refuses), then the existing
/// [`owner_only::control`] verdict — this account owns it and no other
/// account may CHANGE it (`Control::is_private`: no group/other write bit,
/// or the group is the account's own private group, on Unix; no
/// write/delete-granting ACE to an untrusted SID, on Windows).
///
/// The container is the platform's app-data directory, which the app does
/// not always create: Tauri and older releases make it with the creator's
/// default mode (`0755` on Unix) and an inherited, non-protected folder
/// DACL on Windows, and an existing directory is never chmodded
/// (`crate::env::prepare_data_dir`). Requiring the container itself to be
/// owner-only refused exactly those ordinary safe layouts — the reported
/// "the notifier store could not be opened". The store's confidentiality
/// never rested on the container's mode: group and other may traverse and
/// list it, and every object that carries content — the notifier child and
/// each file within — is created by this app and keeps the FULL strict
/// check ([`ensure_notifier_dir`], [`validate_existing_parents`],
/// [`ensure_confidential`]). Nothing is read from contents, nothing is
/// changed; every refusal is the same coded unit, never a diagnostic.
pub(crate) fn ensure_safe_container(path: &Path, want_dir: bool) -> Result<(), InboxError> {
    let meta = std::fs::symlink_metadata(path).map_err(|e| InboxError::Io(e.kind()))?;
    reject_link_leaf(&meta)?;
    if meta.is_dir() != want_dir {
        return Err(InboxError::NotConfidential);
    }
    let control = owner_only::control(path).map_err(|e| InboxError::Io(e.kind()))?;
    if !control.is_private() {
        return Err(InboxError::NotConfidential);
    }
    Ok(())
}

/// The owner-only notifier child under the trusted root, made through the
/// existing `owner_only::create_dir`; an `AlreadyExists` answer falls to
/// the same explicit no-link/private-owner validation — never a chmod, a
/// delete or a use of an object this process did not make. The root is the
/// app-data container: its own safety is the narrower
/// [`ensure_safe_container`] verdict (WI-968), while the child this app
/// owns keeps the full strict check.
pub(crate) fn ensure_notifier_dir(root: &Path) -> Result<(), InboxError> {
    ensure_safe_container(root, true)?;
    let dir = root.join(NOTIFIER_DIR);
    match owner_only::create_dir(&dir) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => ensure_confidential(&dir, true),
        Err(e) => Err(InboxError::Io(e.kind())),
    }
}

/// The store file's exact path: the ensured notifier child, keyed name.
pub(super) fn file_path(root: &Path, store_hex: &str) -> PathBuf {
    root.join(NOTIFIER_DIR)
        .join(format!("inbox-{store_hex}.json"))
}

/// The file's bytes, or `None` for the legitimate missing store: the leaf
/// refuses links and wrong types, the strict confidentiality precheck
/// runs before anything is read, the ceiling bounds the read, and the
/// read itself goes through the existing helper inside
/// `without_tightening` — strict first, so no DACL is altered. Refused or
/// oversized bytes are coded errors, never empty.
pub(crate) fn read_file(path: &Path) -> Result<Option<Vec<u8>>, InboxError> {
    let meta = match std::fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(InboxError::Io(e.kind())),
    };
    reject_link_leaf(&meta)?;
    if !meta.is_file() {
        return Err(InboxError::NotConfidential);
    }
    ensure_confidential(path, false)?;
    if meta.len() > MAX_FILE_BYTES {
        return Err(InboxError::TooLarge);
    }
    let file = owner_only::without_tightening(|| owner_only::open_secret(path))
        .map_err(|e| InboxError::Io(e.kind()))?;
    read_bounded(file, MAX_FILE_BYTES).map(Some)
}

/// One HARD-bounded read of an open confidential file: `take(limit + 1)`
/// answers at most `limit` bytes or refuses [`InboxError::TooLarge`]
/// before any unbounded allocation — metadata and post checks alone do
/// not bound a file that grows. The production caller passes the
/// constant [`MAX_FILE_BYTES`]; a test's injected `limit` is private
/// byte-mechanism context, never runtime configuration.
fn read_bounded(mut reader: impl io::Read, limit: u64) -> Result<Vec<u8>, InboxError> {
    use std::io::Read;
    let mut bytes = Vec::new();
    (&mut reader)
        .take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| InboxError::Io(e.kind()))?;
    if bytes.len() as u64 > limit {
        return Err(InboxError::TooLarge);
    }
    Ok(bytes)
}

/// The EXISTING trusted root and notifier parent, revalidated before
/// every load and persist: the root as the app-data container
/// ([`ensure_safe_container`], WI-968 — an ordinary platform-created
/// layout stays supported), the notifier child under the FULL strict
/// check; type as asked, no link, never created, healed or tightened
/// along the way. A missing parent is the typed `NotFound`; a wrong-typed,
/// linked or wide child refuses without touching the store file.
pub(crate) fn validate_existing_parents(root: &Path) -> Result<(), InboxError> {
    ensure_safe_container(root, true)?;
    ensure_confidential(&root.join(NOTIFIER_DIR), true)
}

/// One durable owner-only replace through the accepted helper (`None`
/// keeps its protection from the temp file's first byte). The ceiling
/// refuses before any byte exists, and an existing destination is
/// prechecked the same strict way — an existing broad or foreign file is
/// refused as it stands, never silently tightened, healed or widened. An
/// `Err` is the typed kind only; after the rename the bytes may be
/// published, which the next stateless reload handles.
pub(crate) fn write_file(path: &Path, bytes: &[u8]) -> Result<(), InboxError> {
    if bytes.len() as u64 > MAX_FILE_BYTES {
        return Err(InboxError::TooLarge);
    }
    match std::fs::symlink_metadata(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(InboxError::Io(e.kind())),
        Ok(meta) => {
            reject_link_leaf(&meta)?;
            if !meta.is_file() {
                return Err(InboxError::NotConfidential);
            }
            ensure_confidential(path, false)?;
        }
    }
    fsutil::replace_durable(path, bytes, TEMP_PREFIX, None).map_err(|e| InboxError::Io(e.kind()))
}

#[cfg(test)]
#[path = "../../../ipc/tests/support/notifier_inbox_read_bound.rs"]
mod read_bound_tests;
