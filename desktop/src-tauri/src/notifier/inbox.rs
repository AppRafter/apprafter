// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The durable per-store Inbox (WI-791): real owner-only file storage over
//! accepted sanitized [`CapturedEvent`]s, with minted monotonic ids, full
//! [`EventIdentity`] dedupe, thirty-day retention and the 2000-entry cap.
//! One product vertical, not a storage framework. The store holds ONLY the
//! validated app-data root and store key — never cached entries, never a
//! counter, never a clock. Every operation fresh-loads the strict disk
//! state, applies the pure policy to a local value and writes once, only
//! when something changed; success is returned only after the chosen
//! durable helper succeeded. The CALLER serializes operations: no
//! concurrent-writer safety is certified, and an `Err` after a durable
//! replace may have published bytes — never a rollback promise. The next
//! stateless operation reloads the disk, so a caller retry dedupes what
//! arrived and never reuses a stale id.
//!
//! Privacy: entries carry the already-sanitized captured records plus
//! render-only historical-gap and registration CONTEXT — never a rendered
//! wire item, a title/body, words, a raw draft or a UI error. Words are
//! rendered in Rust at read time through the accepted factory; the
//! authoritative unread count is computed in Rust. The store never
//! discovers an environment, config dir or user path: the root is trusted
//! caller input whose leaf privacy/type is still checked, and an owned
//! path that fails the strict confidentiality precheck is refused, never
//! tightened or healed.

#[path = "inbox_model.rs"]
mod model;

#[path = "inbox_policy.rs"]
mod policy;

#[path = "inbox_codec.rs"]
mod codec;

#[path = "inbox_entry_codec.rs"]
mod entry_codec;

#[path = "inbox_io.rs"]
pub(crate) mod io;

pub use io::StoreKey;
pub use model::{AppendInput, AppendOutcome, InboxSnapshot};

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use apprafter_desktop_ipc::{InboxId, InboxKind};

use super::identity::EventIdentity;

/// Why an inbox operation refused, as coded units: never a serde message,
/// a path, a payload or a byte echo — the variants are the whole story,
/// and callers match on the variant.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InboxError {
    /// The store key is not exactly 16 ASCII lower-hex bytes.
    InvalidStoreKey,
    /// An append input hangs a historical gap on another target or on a
    /// gap row itself; the whole batch refuses before anything is written.
    InvalidInput,
    /// The private file is not JSON, not UTF-8, not a named map, or
    /// carries a missing, duplicated or unknown key or a wrong-typed value.
    InvalidEncoding,
    /// The private file names a format version this store does not carry.
    UnsupportedVersion,
    /// The private file names another store's exact key: its bytes are
    /// never displayed as this store's.
    StoreMismatch,
    /// The file describes a state no store could produce: a non-positive,
    /// duplicated or counter-exceeding sequence, a duplicate identity, a
    /// backwards gap, an unread gap row or a cross-target gap context.
    InvalidState,
    /// A mark batch asked a gap row to become unread; nothing is marked.
    GapReadOnly,
    /// The store's monotonic counter is exhausted; a whole batch refuses
    /// before anything is published.
    SequenceOverflow,
    /// The private file exceeds the technical 64 MiB ceiling.
    TooLarge,
    /// An owned path refused: a link or reparse leaf, a wrong type, a
    /// group/other permission bit, a foreign owner or a non-owner-only
    /// DACL. Nothing is tightened, healed, chmodded or deleted.
    NotConfidential,
    /// A filesystem helper answered with this typed `io::ErrorKind` —
    /// never a message, a path or a payload echo.
    Io(std::io::ErrorKind),
}

/// The per-store Inbox facade over one owner-only file:
/// `notifier/inbox-<16 lower-hex>.json` under the caller's trusted
/// app-data root. Ids are unique within this store only.
pub struct InboxStore {
    root: PathBuf,
    key: StoreKey,
}

impl InboxStore {
    /// Opens the store under the caller's trusted app-data root: the
    /// root's leaf privacy/type is checked, the owner-only notifier child
    /// is made through the existing helper (an existing one is validated,
    /// never modified), and the file itself is not touched — a missing
    /// file is the legitimate empty store, starting at sequence 0.
    pub fn new(root: &Path, key: StoreKey) -> Result<Self, InboxError> {
        io::ensure_notifier_dir(root)?;
        Ok(Self {
            root: root.to_path_buf(),
            key,
        })
    }

    /// Appends one explicit input: the batch of one.
    pub fn append(&self, input: AppendInput<'_>, now_ms: u64) -> Result<AppendOutcome, InboxError> {
        let mut outcomes = self.append_batch(std::slice::from_ref(&input), now_ms)?;
        Ok(outcomes.pop().expect("one input yields one outcome"))
    }

    /// The one batch write. Every input validates first; the fresh disk
    /// state is pruned by retention; each row dedupes against the retained
    /// identities (the FULL reconstructed identity, so an evicted or
    /// expired identity re-enters with a NEW sequence); the counter mints
    /// checked monotonic sequences; and the cap evicts read rows oldest
    /// first, then ordinary unread rows, then unread Approval/BackupFailed
    /// rows. A late invalid row or counter exhaustion refuses the WHOLE
    /// batch before anything is published; a changed collection is written
    /// exactly once.
    pub fn append_batch(
        &self,
        inputs: &[AppendInput<'_>],
        now_ms: u64,
    ) -> Result<Vec<AppendOutcome>, InboxError> {
        for input in inputs {
            if let Some(gap) = input.after_gap {
                if gap.target() != input.event.identity().target()
                    || input.event.identity().kind() == InboxKind::Gap
                {
                    return Err(InboxError::InvalidInput);
                }
            }
        }
        let mut state = self.load()?;
        let mut changed = policy::prune_expired(&mut state.entries, now_ms);
        let mut known: HashMap<EventIdentity, u64> = state
            .entries
            .iter()
            .map(|entry| (entry.identity().clone(), entry.sequence()))
            .collect();
        let mut refs: HashMap<u64, Vec<usize>> = HashMap::new();
        let mut outcomes = Vec::with_capacity(inputs.len());
        for input in inputs {
            let identity = input.event.identity();
            if let Some(existing) = known.get(identity).copied() {
                let at = outcomes.len();
                outcomes.push(AppendOutcome::Duplicate(model::id_of(existing)));
                refs.entry(existing).or_default().push(at);
                continue;
            }
            let sequence = state
                .next_sequence
                .checked_add(1)
                .ok_or(InboxError::SequenceOverflow)?;
            state.next_sequence = sequence;
            let entry = model::Entry::fresh(
                sequence,
                now_ms,
                input.event.clone(),
                input.after_gap.cloned(),
                input.registration.cloned(),
            );
            state.entries.push(entry);
            known.insert(identity.clone(), sequence);
            let at = outcomes.len();
            refs.entry(sequence).or_default().push(at);
            outcomes.push(AppendOutcome::Inserted(model::id_of(sequence)));
            changed = true;
            if let Some(evicted) = policy::evict_one(&mut state.entries) {
                known.remove(evicted.identity());
                for at in refs.remove(&evicted.sequence()).unwrap_or_default() {
                    outcomes[at] = AppendOutcome::Discarded;
                }
            }
        }
        if changed {
            self.persist(&state)?;
        }
        Ok(outcomes)
    }

    /// The whole rendered store, newest first, with its Rust-computed
    /// unread count. Retention pruning is applied and persisted here; a
    /// write failure is an error, never a known-empty fallback.
    pub fn snapshot(&self, now_ms: u64) -> Result<InboxSnapshot, InboxError> {
        let mut state = self.load()?;
        if policy::prune_expired(&mut state.entries, now_ms) {
            self.persist(&state)?;
        }
        policy::sort_newest_first(&mut state.entries);
        let mut items = Vec::with_capacity(state.entries.len());
        let mut unread = 0;
        for entry in &state.entries {
            let item = entry.render()?;
            if !item.read {
                unread += 1;
            }
            items.push(item);
        }
        Ok(InboxSnapshot { items, unread })
    }

    /// Marks the named ids' read state (`false` re-marks unread). Unknown
    /// ids are a documented no-op; asking a gap row to become unread
    /// refuses the WHOLE batch with nothing marked; a changed collection
    /// (or pruned retention) is written exactly once.
    pub fn mark(&self, ids: &[InboxId], read: bool, now_ms: u64) -> Result<(), InboxError> {
        let mut state = self.load()?;
        let pruned = policy::prune_expired(&mut state.entries, now_ms);
        let mut touched = false;
        for entry in &mut state.entries {
            if ids.contains(&entry.id()) {
                if !read && entry.is_gap() {
                    return Err(InboxError::GapReadOnly);
                }
                if entry.read() != read {
                    entry.mark_read(read);
                    touched = true;
                }
            }
        }
        if touched || pruned {
            self.persist(&state)?;
        }
        Ok(())
    }

    /// Marks every retained entry read (a gap row already is), applying
    /// retention first and writing once, only when something changed.
    pub fn mark_all_read(&self, now_ms: u64) -> Result<(), InboxError> {
        let mut state = self.load()?;
        let mut changed = policy::prune_expired(&mut state.entries, now_ms);
        for entry in &mut state.entries {
            if !entry.read() {
                entry.mark_read(true);
                changed = true;
            }
        }
        if changed {
            self.persist(&state)?;
        }
        Ok(())
    }

    /// The fresh strict disk state: missing is empty; anything present
    /// decodes wholly or the operation refuses — corrupt bytes never
    /// become a default store.
    fn load(&self) -> Result<model::StoreState, InboxError> {
        io::validate_existing_parents(&self.root)?;
        match io::read_file(&self.path())? {
            None => Ok(model::StoreState {
                next_sequence: 0,
                entries: Vec::new(),
            }),
            Some(bytes) => {
                let (next_sequence, texts) = codec::decode(&bytes, &self.key)?;
                model::hydrate(next_sequence, &texts)
            }
        }
    }

    /// The one durable owner-only write of a changed collection, its
    /// parents revalidated first.
    fn persist(&self, state: &model::StoreState) -> Result<(), InboxError> {
        io::validate_existing_parents(&self.root)?;
        let bytes = codec::encode(state, &self.key)?;
        io::write_file(&self.path(), &bytes)
    }

    /// This store's exact file path: root, notifier child, keyed name.
    fn path(&self) -> PathBuf {
        io::file_path(&self.root, self.key.hex())
    }
}
