// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The store file's private versioned frame (WI-791, combined WI-803): a
//! fail-closed, map-only root whose `version` gates before any other key
//! is named. Version 1 (WI-791) is exactly the four keys `version`,
//! `storeKey`, `nextSequence`, `entries`; version 2 (WI-803, ADR 0071) is
//! exactly those four plus `observations` — the per-target saved engine
//! observations as a strict array of the observation frame's own DTOs.
//! Every write is a version 2 frame (an empty `observations` array on a
//! store with none yet); a version 1 file stays strictly readable until a
//! successful mutation upgrades it.
//!
//! `entries` carries the ORIGINAL private entry JSON texts as strings,
//! passed to the strict entry decoder byte for byte; the observations'
//! checkpoint texts ride verbatim the same way. Nothing is pre-parsed,
//! re-encoded or normalized on the way in. Not a public wire format and
//! not a store: the frames reuse the accepted map-only `Object` guard, so
//! a positional array, a duplicate key, an unknown field, a missing key or
//! a wrong-typed value refuses instead of decoding. The root's version and
//! exact store key gate before any entry or observation is touched —
//! another store's bytes answer `StoreMismatch`, never this store's
//! display. The encoded size refuses at the same technical 64 MiB ceiling
//! the bounded read enforces.

#[path = "checkpoint_object.rs"]
// Deliberately included by every checkpoint codec: one private copy per parent.
#[allow(clippy::duplicate_mod)]
mod checkpoint_object;

use serde::{Deserialize, Serialize};

use super::model::StoreState;
use super::observation_codec::{obs_out, ObsIn, ObsOut};
use super::observation_state::SavedObservation;
use super::{InboxError, StoreKey};
use checkpoint_object::Object;

/// The private combined frame, as written: always version 2, the validated
/// state under the frame's five identity keys. The store key rides the
/// root, so bytes moved across stores refuse at the decode gate.
#[derive(Debug, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct FileV2<'a> {
    version: u64,
    store_key: &'a str,
    next_sequence: u64,
    entries: &'a [String],
    observations: &'a [ObsOut<'a>],
}

/// The version probe: a first map-only pass reading exactly the pinned
/// `version` key — the one key both versions share — so an unknown version
/// answers [`InboxError::UnsupportedVersion`] before any other key is
/// named. Every other key decodes in the version's own exact second pass,
/// which refuses it if this shape does not carry it.
#[derive(Debug, Deserialize)]
struct VersionProbe {
    version: u64,
}

/// The private V1 root, as read: exactly the four keys, every value typed;
/// an `observations` key refuses as unknown.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct FileV1In {
    version: u64,
    store_key: String,
    next_sequence: u64,
    entries: Vec<String>,
}

/// The private V2 root, as read: exactly the five keys, every value typed;
/// a missing or null `observations` refuses. Each member is map-only
/// through the accepted guard.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct FileV2In {
    version: u64,
    store_key: String,
    next_sequence: u64,
    entries: Vec<String>,
    observations: Vec<Object<ObsIn>>,
}

/// One decode's answer: the file's own counter, the ORIGINAL entry texts
/// and the decoded observation frames (unvalidated beyond typing; the
/// state's hydrate and the engine's own restore finish the job).
pub(super) struct Decoded {
    pub(super) next_sequence: u64,
    pub(super) entries: Vec<String>,
    pub(super) observations: Vec<SavedObservation>,
}

/// Encodes the changed collection as private version 2 bytes: the original
/// entry texts and every target's observation (sorted by target) under
/// exactly the five keys, refused whole if the encoding exceeds the
/// technical ceiling — never trimmed, never split.
pub(super) fn encode(state: &StoreState, key: &StoreKey) -> Result<Vec<u8>, InboxError> {
    if state.entries.len() > super::policy::CAP {
        return Err(InboxError::InvalidState);
    }
    let observations = state
        .observations
        .values()
        .map(obs_out)
        .collect::<Result<Vec<_>, _>>()?;
    let frame = FileV2 {
        version: 2,
        store_key: key.hex(),
        next_sequence: state.next_sequence,
        entries: &state.entry_texts()?,
        observations: &observations,
    };
    let bytes = serde_json::to_vec(&frame).map_err(|_| InboxError::InvalidEncoding)?;
    if bytes.len() as u64 > super::io::MAX_FILE_BYTES {
        return Err(InboxError::TooLarge);
    }
    Ok(bytes)
}

/// Decodes private bytes strictly: the map-only version probe first, then
/// the version's own exact shape — a missing, duplicated, unknown or
/// wrong-typed key refuses at either pass; another store's file refuses as
/// [`InboxError::StoreMismatch`]. The entry texts come back ORIGINAL for
/// the strict entry decoder and the observation frames verbatim for the
/// state's hydrate; the counter is the file's own, trusted only as far as
/// the model's per-entry checks carry it.
pub(super) fn decode(bytes: &[u8], key: &StoreKey) -> Result<Decoded, InboxError> {
    let Object(probe): Object<VersionProbe> =
        serde_json::from_slice(bytes).map_err(|_| InboxError::InvalidEncoding)?;
    match probe.version {
        1 => {
            let Object(frame): Object<FileV1In> =
                serde_json::from_slice(bytes).map_err(|_| InboxError::InvalidEncoding)?;
            // Each version's exact decoder verifies its own pinned
            // version: the probe gated the pass, and the same bytes
            // cannot answer two versions.
            if frame.version != 1 {
                return Err(InboxError::UnsupportedVersion);
            }
            if frame.store_key != key.hex() {
                return Err(InboxError::StoreMismatch);
            }
            Ok(Decoded {
                next_sequence: frame.next_sequence,
                entries: frame.entries,
                observations: Vec::new(),
            })
        }
        2 => {
            let Object(frame): Object<FileV2In> =
                serde_json::from_slice(bytes).map_err(|_| InboxError::InvalidEncoding)?;
            if frame.version != 2 {
                return Err(InboxError::UnsupportedVersion);
            }
            if frame.store_key != key.hex() {
                return Err(InboxError::StoreMismatch);
            }
            Ok(Decoded {
                next_sequence: frame.next_sequence,
                entries: frame.entries,
                observations: frame
                    .observations
                    .into_iter()
                    .map(|Object(obs)| obs.into_saved())
                    .collect(),
            })
        }
        _ => Err(InboxError::UnsupportedVersion),
    }
}
