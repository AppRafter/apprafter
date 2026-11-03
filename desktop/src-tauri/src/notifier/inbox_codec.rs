// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The store file's private versioned frame (WI-791): one fail-closed V1
//! root — exactly the four keys `version`, `storeKey`, `nextSequence`,
//! `entries` — where `entries` carries the ORIGINAL private entry JSON
//! texts as strings, passed to the strict entry decoder byte for byte:
//! nothing is pre-parsed, re-encoded or normalized on the way in. Not a
//! public wire format and not a store: the frame reuses the accepted
//! map-only `Object` guard, so a positional array, a duplicate key, an
//! unknown field, a missing key or a wrong-typed value refuses instead of
//! decoding, and the root's version and exact store key gate before any
//! entry is touched — another store's bytes answer `StoreMismatch`, never
//! this store's display. The encoded size refuses at the same technical
//! 64 MiB ceiling the bounded read enforces.

#[path = "checkpoint_object.rs"]
// Deliberately included by every checkpoint codec: one private copy per parent.
#[allow(clippy::duplicate_mod)]
mod checkpoint_object;

use serde::{Deserialize, Serialize};

use super::model::StoreState;
use super::{InboxError, StoreKey};
use checkpoint_object::Object;

/// The private V1 root, as written: the validated state's texts under the
/// frame's four identity keys. The store key rides the root, so bytes
/// moved across stores refuse at the decode gate.
#[derive(Debug, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct FileV1<'a> {
    version: u64,
    store_key: &'a str,
    next_sequence: u64,
    entries: &'a [String],
}

/// The private V1 root, as read: every key required, every value typed.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct FileIn {
    version: u64,
    store_key: String,
    next_sequence: u64,
    entries: Vec<String>,
}

/// Encodes the changed collection as private V1 bytes: the original entry
/// texts under exactly the four keys, refused whole if the encoding
/// exceeds the technical ceiling — never trimmed, never split.
pub(super) fn encode(state: &StoreState, key: &StoreKey) -> Result<Vec<u8>, InboxError> {
    if state.entries.len() > super::policy::CAP {
        return Err(InboxError::InvalidState);
    }
    let frame = FileV1 {
        version: 1,
        store_key: key.hex(),
        next_sequence: state.next_sequence,
        entries: &state.entry_texts()?,
    };
    let bytes = serde_json::to_vec(&frame).map_err(|_| InboxError::InvalidEncoding)?;
    if bytes.len() as u64 > super::io::MAX_FILE_BYTES {
        return Err(InboxError::TooLarge);
    }
    Ok(bytes)
}

/// Decodes private V1 bytes strictly: map only, all four keys, the
/// version gate first, then the exact store key — another store's file
/// refuses as [`InboxError::StoreMismatch`]. The entry texts come back
/// ORIGINAL for the strict entry decoder; the counter is the file's own,
/// trusted only as far as the model's per-entry checks carry it.
pub(super) fn decode(bytes: &[u8], key: &StoreKey) -> Result<(u64, Vec<String>), InboxError> {
    let Object(frame): Object<FileIn> =
        serde_json::from_slice(bytes).map_err(|_| InboxError::InvalidEncoding)?;
    if frame.version != 1 {
        return Err(InboxError::UnsupportedVersion);
    }
    if frame.store_key != key.hex() {
        return Err(InboxError::StoreMismatch);
    }
    Ok((frame.next_sequence, frame.entries))
}
