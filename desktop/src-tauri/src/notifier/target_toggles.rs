// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The per-store target-toggle store (B95): stateless fail-closed
//! persistence of explicit notification preferences over ONE owner-only
//! file, `notifier/targets-<16 lower-hex>.json` under the caller's
//! trusted app-data root — the same root layout and accepted IO helpers
//! as the inbox, never a copied algorithm and never an environment or
//! provider discovery. A missing notifier child or file under a valid
//! confidential root is the documented default-ON state; ANY existing
//! unreadable shape — corrupt, foreign-keyed, foreign-versioned, wide,
//! linked, wrong-typed, oversized or behind a refused parent — answers a
//! total all-OFF snapshot with the explicit unreadable status, never a
//! silent on. The store holds ONLY the root and the validated key: no
//! cached choices, errors, clock or counters; every operation
//! fresh-loads the strict disk state, and a mutation writes once, only
//! when something changed, through the durable shared replace. An
//! existing unreadable file refuses ordinary mutations with its bytes
//! unchanged — no auto-repair, auto-delete, rename or backup of
//! unrecognized user bytes; removing the file outside this API stays the
//! user's own documented reset. The rename here is the APP's logical
//! rewrite of THIS FILE only — flag and known hint preserved — never a
//! Core `target_ops` rename hook or a cross-file transaction (that
//! wiring belongs to a later task), and no command, handler or wire
//! contract is added here. The CALLER still serializes operations: no
//! inter-process exclusion is claimed, and an `Err` after the durable
//! replace may have published bytes — the next stateless operation
//! reloads the disk truth.

#[path = "target_toggles_model.rs"]
mod model;

#[path = "target_toggles_codec.rs"]
mod codec;

use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use super::inbox::io::{
    ensure_confidential, ensure_notifier_dir, ensure_safe_container, read_file,
    validate_existing_parents, write_file,
};
use super::inbox::{InboxError, StoreKey};
use model::Prefs;

pub use model::{RenameOutcome, TargetTogglesSnapshot, ToggleAvailability};

/// The trusted root's notifier child: the accepted shared layout.
const NOTIFIER_DIR: &str = "notifier";

/// The stateless per-store toggle store over one owner-only file. The
/// constructor performs no IO: the read answers total availability, and
/// every mutation validates the trusted paths itself.
pub struct TargetToggleStore {
    root: PathBuf,
    key: StoreKey,
}

impl TargetToggleStore {
    /// Opens the store under the caller's trusted app-data root with the
    /// accepted per-store key. Nothing is created here: a snapshot
    /// answers `Missing` until real bytes exist.
    pub fn new(root: &Path, key: StoreKey) -> Self {
        Self {
            root: root.to_path_buf(),
            key,
        }
    }

    /// The total read: every load failure — a refused root, a refused
    /// parent, unreadable or undecodable bytes — maps to the explicit
    /// all-off [`TargetTogglesSnapshot::settings_unreadable`] snapshot;
    /// a missing notifier child or file under a valid confidential root
    /// is the legitimate default-on `Missing`. Nothing is created.
    pub fn snapshot(&self) -> TargetTogglesSnapshot {
        match self.load_existing() {
            Ok(Some(prefs)) => TargetTogglesSnapshot::loaded(prefs),
            Ok(None) => TargetTogglesSnapshot::missing(),
            Err(cause) => TargetTogglesSnapshot::unreadable(cause),
        }
    }

    /// Records one explicit preference: ON rows persist exactly like OFF
    /// rows (an explicit current-name ON must override an old alias's
    /// OFF-hint fallback), a newly supplied id replaces the saved hint
    /// and `None` preserves it. A missing notifier child is created
    /// through the shared owner-only helper; an existing unreadable file
    /// refuses with its bytes unchanged. Success answers only after the
    /// durable replace succeeded.
    pub fn set_target(
        &self,
        name: &str,
        server_id: Option<u64>,
        enabled: bool,
    ) -> Result<(), InboxError> {
        if name.is_empty() {
            return Err(InboxError::InvalidInput);
        }
        ensure_notifier_dir(&self.root)?;
        validate_existing_parents(&self.root)?;
        let mut prefs = self.loaded_or_empty()?;
        if prefs.set(name, server_id, enabled) {
            self.persist(&prefs)?;
        }
        Ok(())
    }

    /// The APP's logical rename over THIS file only: the row's flag and
    /// known hint move to the new name and the old name is removed; a
    /// self-rename or an absent source is a no-op, and a destination that
    /// already carries an explicit preference answers
    /// [`RenameOutcome::RenameConflict`] with the bytes untouched — never
    /// an overwrite of an unknown choice. Nothing else (Core state,
    /// defaults, other files) is touched, and nothing is created for a
    /// no-op.
    pub fn rename_override(&self, from: &str, to: &str) -> Result<RenameOutcome, InboxError> {
        if from.is_empty() || to.is_empty() {
            return Err(InboxError::InvalidInput);
        }
        let mut prefs = match self.load_existing()? {
            Some(prefs) => prefs,
            // Nothing exists to rename: the implicit default is unaffected
            // and nothing is created.
            None => return Ok(RenameOutcome::Unchanged),
        };
        match prefs.rename(from, to) {
            RenameOutcome::Renamed => self.persist(&prefs).map(|()| RenameOutcome::Renamed),
            outcome => Ok(outcome),
        }
    }

    /// The read-side load without creating anything: the trusted root is
    /// judged as the app-data container (`ensure_safe_container`, WI-968),
    /// a MISSING notifier child is the legitimate `Ok(None)` missing
    /// state, an existing bad one refuses under the full strict check, and
    /// the file answers as it stands — missing (`Ok(None)`) or decoded
    /// wholly (`Some`), never partially.
    fn load_existing(&self) -> Result<Option<Prefs>, InboxError> {
        ensure_safe_container(&self.root, true)?;
        if let Err(e) = ensure_confidential(&self.notifier_dir(), true) {
            if matches!(e, InboxError::Io(ErrorKind::NotFound)) {
                return Ok(None);
            }
            return Err(e);
        }
        match read_file(&self.path())? {
            None => Ok(None),
            Some(bytes) => Ok(Some(model::Prefs::hydrate(codec::decode(
                &bytes, &self.key,
            )?)?)),
        }
    }

    /// The loaded state a mutation starts from: the paths were just
    /// ensured, so a missing file is the empty preference map.
    fn loaded_or_empty(&self) -> Result<Prefs, InboxError> {
        Ok(self.load_existing()?.unwrap_or_else(Prefs::empty))
    }

    /// The one durable owner-only write of a changed collection: the
    /// canonical bytes, the parents revalidated, the shared durable
    /// replace.
    fn persist(&self, prefs: &Prefs) -> Result<(), InboxError> {
        let bytes = codec::encode(prefs, &self.key)?;
        validate_existing_parents(&self.root)?;
        write_file(&self.path(), &bytes)
    }

    /// The trusted root's notifier child.
    fn notifier_dir(&self) -> PathBuf {
        self.root.join(NOTIFIER_DIR)
    }

    /// This store's exact file path: the notifier child, keyed name.
    fn path(&self) -> PathBuf {
        self.notifier_dir()
            .join(format!("targets-{}.json", self.key.hex()))
    }
}
