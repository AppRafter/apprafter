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
//! WI-797 adds one product behavior on that store: the tracker's
//! offline/back-online facts fold — bounded, persisted, replay-safe — into
//! ONE row per same-target episode inside the approved fixed ten-minute
//! window (see the `flap` leaf). Every other event kind keeps its own row
//! and the exact semantics it always had.
//!
//! WI-803 (ADR 0071) adds the second durable half: each target's engine
//! observation — the engine's own checkpoint bytes plus two caller-owned
//! stamps — rides the same private file in a version 2 combined frame,
//! and [`InboxStore::commit`] persists a batch's events together with its
//! target's observation in ONE durable replacement, the candidate
//! validated whole (a fresh engine restore at the declared positive
//! cadence) and the per-target commit epoch gated before anything is
//! written. An events-empty commit still checkpoints; every plain path
//! (append, snapshot, mark, mark-all) preserves the observations; a
//! version 1 Inbox-only file stays readable and upgrades only on a
//! successful mutation. The two stamps are required-but-nullable: an
//! explicit null is the genuine never-checked/never-contacted answer, a
//! value — zero included, distinct from null — is the caller's stamp, and
//! a missing key refuses.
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

#[path = "inbox_reach.rs"]
mod flap;

#[path = "inbox_io.rs"]
pub(crate) mod io;

#[path = "observation_state.rs"]
mod observation_state;

#[path = "observation_codec.rs"]
mod observation_codec;

pub use io::StoreKey;
pub use model::{AppendInput, AppendOutcome, InboxSnapshot};
pub use observation_state::{CommitOutcome, ObservationCommit, SavedObservation};

use std::collections::{BTreeMap, HashMap};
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
    /// An input refuses before anything is written: an append input hangs
    /// a historical gap on another target or on a gap row itself; a
    /// combined commit's batch carries another target's event; its
    /// candidate checkpoint fails the strict restore or names a zero
    /// cadence. The whole batch refuses before anything is published.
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
    /// The store's monotonic counters are exhausted: an entry sequence or
    /// a target's commit epoch could not advance, and a whole batch
    /// refuses before anything is published.
    SequenceOverflow,
    /// A combined commit named an epoch the actual file no longer carries:
    /// this target's saved observation moved past it (another writer, or a
    /// possibly-published earlier commit the caller never reloaded).
    /// Nothing is written; the caller reloads and rebases.
    StaleObservation,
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

    /// The one batch write, events only: see [`InboxStore::run_batch`].
    pub fn append_batch(
        &self,
        inputs: &[AppendInput<'_>],
        now_ms: u64,
    ) -> Result<Vec<AppendOutcome>, InboxError> {
        Ok(self.run_batch(inputs, None, now_ms)?.0)
    }

    /// The combined commit (WI-803, ADR 0071): the batch's events —
    /// possibly EMPTY — and one target's engine observation validated
    /// whole and persisted in ONE durable replacement. The candidate
    /// checkpoint validates through a fresh engine restore at the
    /// declared positive cadence before the file is even read; the
    /// per-target commit epoch gates before anything is minted; the
    /// observation lands with the events in the same single write, and
    /// the minted epoch is the token the caller's next commit names. An
    /// events-empty commit still checkpoints: the file moves with every
    /// actual check, not only with emitted events.
    pub fn commit(
        &self,
        inputs: &[AppendInput<'_>],
        observation: &ObservationCommit<'_>,
        now_ms: u64,
    ) -> Result<CommitOutcome, InboxError> {
        let (events, epoch) = self.run_batch(inputs, Some(observation), now_ms)?;
        Ok(CommitOutcome {
            events,
            epoch: epoch.expect("an observation commit always mints its epoch"),
        })
    }

    /// The one batch write, with an optional observation commit riding the
    /// same single replacement. Every input validates first; the candidate
    /// checkpoint validates whole (the fresh engine restore) before the
    /// file is read; the fresh disk state is pruned by retention; each row
    /// dedupes against the retained identities (the FULL reconstructed
    /// identity, so an evicted or expired identity re-enters with a NEW
    /// sequence); the counter mints checked monotonic sequences; and the
    /// cap evicts read rows oldest first, then ordinary unread rows, then
    /// unread Approval/BackupFailed rows. A late invalid row or counter
    /// exhaustion refuses the WHOLE batch before anything is published; a
    /// changed collection is written exactly once — and a commit's
    /// observation always counts as a change, minting its next epoch.
    ///
    /// WI-797 folds the two reach kinds before any of that minting: a
    /// historical gap row for a target — or a reach fact carrying its own
    /// found-after context — closes that target's open reach episodes (the
    /// first post-gap offline starts a new row), and a reach fact inside a
    /// target's open ten-minute episode folds into that one persisted row
    /// — an offline adds a checked episode and re-unreads, a back-online
    /// only moves the current state — while a fact whose occurrence
    /// counter sits inside ANY retained episode's absorbed interval is
    /// bookkeeping replay and answers a plain duplicate naming the row
    /// that absorbed it (a counter below every retained interval belongs
    /// to a departed episode and re-enters as new). The initial offline
    /// always persists immediately; only an offline opens an episode.
    fn run_batch(
        &self,
        inputs: &[AppendInput<'_>],
        observation: Option<&ObservationCommit<'_>>,
        now_ms: u64,
    ) -> Result<(Vec<AppendOutcome>, Option<u64>), InboxError> {
        for input in inputs {
            if let Some(gap) = input.after_gap {
                if gap.target() != input.event.identity().target()
                    || input.event.identity().kind() == InboxKind::Gap
                {
                    return Err(InboxError::InvalidInput);
                }
            }
        }
        // A commit's batch is bound to its target: every input answers for
        // the observation's own target, refused whole as invalid input —
        // the combined frame commits one target's engine state with that
        // target's corresponding events.
        if let Some(obs) = observation {
            for input in inputs {
                if input.event.identity().target() != obs.target {
                    return Err(InboxError::InvalidInput);
                }
            }
        }
        // The candidate validates WHOLE before any disk state is read or
        // minted: its checkpoint bytes must pass the fresh engine's strict
        // restore at the declared positive cadence; any failure is this
        // commit's invalid input.
        if let Some(obs) = observation {
            observation_state::validate_candidate(
                obs.target,
                obs.checkpoint,
                obs.effective_cadence_ms,
            )?;
        }
        let mut state = self.load()?;
        // The minimal epoch gate: the caller's expectation must name
        // exactly what the actual file carries for this target — a stale
        // writer's commit would move a saved checkpoint backwards.
        if let Some(obs) = observation {
            let saved = state.observations.get(obs.target).map(|s| s.epoch);
            if saved != obs.expected_epoch {
                return Err(InboxError::StaleObservation);
            }
        }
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
            if identity.kind() == InboxKind::Gap {
                // The observation-gap rule for the gap row itself: close
                // the target's open episodes; the gap row is inserted
                // below, exactly as always, so the batch is persisted
                // regardless — the closure only ends the target's folding.
                model::close_target(&mut state.entries, identity.target());
            } else if let Some((kind, occurrences)) = flap::classify(identity) {
                // The bookkeeping-replay rule across EVERY retained
                // episode of the target — BEFORE any gap effect, so a
                // replayed input (a found-after context included) is a
                // byte-identical no-op: a counter inside a retained row's
                // absorbed interval was already folded there — never a
                // count, never a re-unread, never a fresh row, never a
                // re-closure — open, window-expired, gap-closed or
                // superseded alike. The known map above answers only each
                // row's CURRENT stored event; the interval answers the
                // whole absorbed range, and a counter BELOW every
                // retained interval belongs to a departed episode and
                // re-enters as genuinely new.
                if let Some(index) =
                    model::retained_replay_index(&state.entries, identity, occurrences)
                {
                    let row = state.entries[index].sequence();
                    let at = outcomes.len();
                    outcomes.push(AppendOutcome::Duplicate(model::id_of(row)));
                    refs.entry(row).or_default().push(at);
                    continue;
                }
                // The historical status is computed ONCE, after the exact
                // and interval replay checks: a counter below the lower
                // edge of every retained interval of the target is a
                // departed episode's re-entry, and it skips ALL gap and
                // fold side effects — only a GENUINELY fresh fact's
                // found-after context closes the target's open episodes.
                let historical = flap::older_than_range(&state.entries, identity, occurrences);
                if input.after_gap.is_some() && !historical {
                    // A genuinely fresh fact carrying its own found-after
                    // context declares the observation gap by itself,
                    // caller-ordering independent: close the target's
                    // open episodes — it never folds into them and starts
                    // its own row below (an offline re-opens the episode
                    // with its context riding).
                    model::close_target(&mut state.entries, identity.target());
                } else if !historical {
                    if let Some(index) = model::episode_index(&state.entries, identity, now_ms) {
                        // A genuinely fresh reach fact folds into the open
                        // episode: an offline adds a checked episode and
                        // re-unreads, a back-online only moves the current
                        // state; the counter sits outside every retained
                        // interval.
                        let row = state.entries[index].sequence();
                        let prior = state.entries[index].identity().clone();
                        let re_unread = {
                            let aggregate = state.entries[index]
                                .flap_mut()
                                .expect("an episode match implies an aggregate");
                            aggregate
                                .absorb(kind, occurrences)
                                .map_err(|_| InboxError::InvalidState)?
                        };
                        let entry = &mut state.entries[index];
                        // The fold keeps the OPENING append's gap and
                        // registration context: it is the episode's own
                        // start-of-episode story, not the folded fact's — a
                        // folded fact never carries a found-after context,
                        // which took the split branch above (a historical
                        // re-entry took neither).
                        entry.absorb_event(input.event.clone(), now_ms);
                        if re_unread {
                            entry.mark_read(false);
                        }
                        known.remove(&prior);
                        known.insert(identity.clone(), row);
                        let at = outcomes.len();
                        outcomes.push(AppendOutcome::Absorbed(model::id_of(row)));
                        refs.entry(row).or_default().push(at);
                        changed = true;
                        continue;
                    }
                }
                // No open episode — or a historical re-entry: the insert
                // below OPENS an episode for a genuinely fresh offline
                // fact and stays plain for a back-online one and for a
                // historical re-entry (whose own found-after context
                // rides its plain row).
            } else if input.after_gap.is_some() {
                // A NON-reach fact carrying its own found-after context
                // declares the observation gap the same way: close the
                // target's open episodes; the fact inserts below as its
                // own plain row.
                model::close_target(&mut state.entries, identity.target());
            }
            let sequence = state
                .next_sequence
                .checked_add(1)
                .ok_or(InboxError::SequenceOverflow)?;
            state.next_sequence = sequence;
            // An OFFLINE fact with no open episode OPENS the target's
            // episode row, anchored at this stamp; a back-online with no
            // open episode stays the plain row it always was — only an
            // offline anchors an episode. A historical re-entry (a counter
            // older than every retained interval) never anchors: it is a
            // departed episode's fact, inserting as a standalone plain row
            // so no stale group steals subsequent fresh events.
            let aggregate = match flap::classify(identity) {
                Some((flap::FlapKind::Offline, occurrences))
                    if !flap::older_than_range(&state.entries, identity, occurrences) =>
                {
                    Some(flap::Aggregate::open(now_ms, occurrences))
                }
                _ => None,
            };
            let entry = model::Entry::fresh(
                sequence,
                now_ms,
                input.event.clone(),
                input.after_gap.cloned(),
                input.registration.cloned(),
                aggregate,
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
        // The observation lands with the events, in the same single
        // replacement: an events-empty commit still checkpoints, and the
        // next epoch is this commit's own freshness token.
        let mut minted = None;
        if let Some(obs) = observation {
            let epoch = match state.observations.get(obs.target) {
                Some(saved) => saved.epoch.checked_add(1),
                None => Some(1),
            }
            .ok_or(InboxError::SequenceOverflow)?;
            state.observations.insert(
                obs.target.to_string(),
                observation_state::SavedObservation {
                    target: obs.target.to_string(),
                    epoch,
                    checkpoint: obs.checkpoint.to_vec(),
                    checked_at: obs.checked_at,
                    last_contact: obs.last_contact,
                },
            );
            changed = true;
            minted = Some(epoch);
        }
        if changed {
            self.persist(&state)?;
        }
        Ok((outcomes, minted))
    }

    /// The target's saved engine observation, fresh from the actual file:
    /// the checkpoint bytes validate the accepted way — a fresh engine
    /// restores them whole at the caller's declared positive cadence — or
    /// the coded refusal answers and the file stands unchanged. A missing
    /// file, a version 1 file or a target with no saved observation
    /// answers `None`; a corrupt file or a failing checkpoint never
    /// becomes a default or empty observation.
    pub fn observation(
        &self,
        target: &str,
        effective_cadence_ms: u64,
    ) -> Result<Option<SavedObservation>, InboxError> {
        let state = self.load()?;
        let saved = match state.observations.get(target) {
            Some(saved) => saved.clone(),
            None => return Ok(None),
        };
        observation_state::validate_saved(target, &saved.checkpoint, effective_cadence_ms)?;
        Ok(Some(saved))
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
    /// decodes wholly — version 1 or the version 2 combined frame — or the
    /// operation refuses; corrupt bytes never become a default store.
    fn load(&self) -> Result<model::StoreState, InboxError> {
        io::validate_existing_parents(&self.root)?;
        match io::read_file(&self.path())? {
            None => Ok(model::StoreState {
                next_sequence: 0,
                entries: Vec::new(),
                observations: BTreeMap::new(),
            }),
            Some(bytes) => {
                let decoded = codec::decode(&bytes, &self.key)?;
                model::hydrate(
                    decoded.next_sequence,
                    &decoded.entries,
                    decoded.observations,
                )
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
