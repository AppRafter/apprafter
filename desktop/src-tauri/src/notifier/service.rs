// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The notifier's one durable persistence owner (WI-805): a concrete
//! [`NotifierService`] over the accepted [`WriterLock`] + [`InboxStore`] +
//! [`TargetToggleStore`] leaves — the native runtime's single writer, later
//! shared by IPC mutations, not a generalized persistence abstraction. The
//! cohesive engine-to-commit observation half is the private
//! `service_observation` child.
//!
//! Open takes an explicitly trusted app-data root and a validated
//! [`StoreKey`] — nothing discovers HOME, env or a default store — and
//! acquires the exclusive writer lock FIRST, keeping its RAII guard for the
//! service's whole lifetime. `Busy` answers as [`ServiceError::Lock`]
//! carrying the typed [`LockError::Busy`], distinct from every path
//! IO/privacy refusal; the lock is never stolen or recreated.
//!
//! EVERY store operation — the inbox snapshot (retention may write), mark,
//! mark-all, the stored-observation read, the toggles and the combined
//! observation commit — runs under ONE internal mutex, so concurrent IPC
//! mutations and background observations cannot lost-update. The
//! filesystem work stays under that hold, and no Core read, callback/sink
//! or shell lock ever runs under it. No raw writer is exposed and the
//! service is not `Clone` — a duplicate would claim the lock's one-writer
//! right twice. No scheduler, registry, clock, sink or OS notification
//! lives here; no engine advancement survives a failed commit (the
//! observation half keeps no state — every attempt reloads the durable
//! frame). Missing files and legacy version 1 files keep the accepted
//! store behavior; snapshot errors stay explicit and a corrupt toggle
//! file stays the accepted all-off, never silently healthy.

#[path = "service_observation.rs"]
mod observation;

#[path = "service_contact.rs"]
mod contact;

use std::path::Path;
use std::sync::{Mutex, MutexGuard, PoisonError};

use apprafter_desktop_ipc::InboxId;

use super::engine::{EngineCheckpointError, EngineError};
use super::inbox::{InboxError, InboxSnapshot, InboxStore, SavedObservation, StoreKey};
use super::instance_lock::{LockError, WriterLock};
use super::target_toggles::{RenameOutcome, TargetToggleStore, TargetTogglesSnapshot};

pub use observation::{ObserveInput, ObserveOutcome};

/// Why one service operation answered no: the accepted coded units carried
/// verbatim — the lock's own [`LockError`], the stores' [`InboxError`], the
/// engine's [`EngineError`] and its checkpoint codec. Nothing is folded,
/// stringified or widened; callers match on the variant.
#[derive(Debug, Clone)]
pub enum ServiceError {
    /// The writer lock refused exactly as it stands; [`LockError::Busy`]
    /// is the second writer's own typed state.
    Lock(LockError),
    /// An inbox or toggle store operation refused exactly as it stands.
    Store(InboxError),
    /// An engine transaction refused exactly as it stands.
    Engine(EngineError),
    /// An engine checkpoint failed to encode or to restore.
    Checkpoint(EngineCheckpointError),
}

/// The two stores one service owns, driven only under the internal mutex.
struct Inner {
    inbox: InboxStore,
    toggles: TargetToggleStore,
    /// The toggle writes' sequence (WI-819): one more on every successful
    /// `toggle_set`, the ordering token its acknowledgement carries.
    toggle_writes: u64,
}

/// The native runtime's single notifier persistence owner: the exclusive
/// writer guard held for this value's whole lifetime, every store read and
/// mutation serialized through one internal mutex.
pub struct NotifierService {
    /// The one-writer lock's RAII guard; its drop is the whole release.
    _lock: WriterLock,
    /// The serialized store pair. Never exposed.
    inner: Mutex<Inner>,
}

impl NotifierService {
    /// Opens the service on the caller's trusted app-data root with the
    /// validated per-store key: the writer lock FIRST, then the stores. A
    /// second open while one is held answers the typed busy state; nothing
    /// is discovered, healed or recreated.
    pub fn open(root: &Path, key: StoreKey) -> Result<Self, ServiceError> {
        let _lock = WriterLock::acquire(root).map_err(ServiceError::Lock)?;
        let inbox = InboxStore::new(root, key.clone()).map_err(ServiceError::Store)?;
        let toggles = TargetToggleStore::new(root, key);
        Ok(Self {
            _lock,
            inner: Mutex::new(Inner {
                inbox,
                toggles,
                toggle_writes: 0,
            }),
        })
    }

    /// The one internal hold. A previously panicked holder poisons the
    /// mutex, not the stores: every operation fresh-loads the strict disk
    /// state, so the guard stays usable and no invented error is needed.
    fn hold(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The whole rendered inbox, newest first, with its unread count.
    /// Retention may write, so this runs under the same hold as a commit.
    pub fn snapshot(&self, now_ms: u64) -> Result<InboxSnapshot, ServiceError> {
        self.hold()
            .inbox
            .snapshot(now_ms)
            .map_err(ServiceError::Store)
    }

    /// Marks the named ids' read state; unknown ids are a no-op.
    pub fn mark(&self, ids: &[InboxId], read: bool, now_ms: u64) -> Result<(), ServiceError> {
        self.hold()
            .inbox
            .mark(ids, read, now_ms)
            .map_err(ServiceError::Store)
    }

    /// Marks every retained entry read.
    pub fn mark_all_read(&self, now_ms: u64) -> Result<(), ServiceError> {
        self.hold()
            .inbox
            .mark_all_read(now_ms)
            .map_err(ServiceError::Store)
    }

    /// The target's saved engine observation, fresh from disk: `None` is
    /// the missing file, the legacy version 1 file or a never-observed
    /// target; a corrupt file or failing checkpoint never becomes a
    /// default observation.
    pub fn observation(
        &self,
        target: &str,
        effective_cadence_ms: u64,
    ) -> Result<Option<SavedObservation>, ServiceError> {
        self.hold()
            .inbox
            .observation(target, effective_cadence_ms)
            .map_err(ServiceError::Store)
    }

    /// The target-toggles snapshot: default-on while nothing exists, the
    /// explicit all-off for any unreadable shape — never silently healthy.
    pub fn toggle_snapshot(&self) -> TargetTogglesSnapshot {
        self.hold().toggles.snapshot()
    }

    /// Records one explicit notification preference and answers the write's
    /// SEQUENCE (WI-819): the internal mutex serializes every toggle write,
    /// so the returned number orders this durable write against every
    /// concurrent writer's. The acknowledgement carries it to the runtime's
    /// control, which drops commits a later write has already passed —
    /// durable order, published order. A no-op write (the same saved choice)
    /// takes a sequence too: its acknowledgement merges nothing but still
    /// orders.
    pub fn toggle_set(
        &self,
        name: &str,
        server_id: Option<u64>,
        enabled: bool,
    ) -> Result<u64, ServiceError> {
        let mut inner = self.hold();
        inner
            .toggles
            .set_target(name, server_id, enabled)
            .map_err(ServiceError::Store)?;
        inner.toggle_writes += 1;
        Ok(inner.toggle_writes)
    }

    /// The app's logical rename over the toggle file only.
    pub fn toggle_rename(&self, from: &str, to: &str) -> Result<RenameOutcome, ServiceError> {
        self.hold()
            .toggles
            .rename_override(from, to)
            .map_err(ServiceError::Store)
    }
}
