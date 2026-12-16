// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The toggle file's private versioned frame (B95): one fail-closed V1
//! root — exactly `version`, `storeKey`, `targets` — where `targets`
//! carries each ORIGINAL row JSON text, decoded strictly on the way in
//! and never re-parsed into a `Value` on the way out: the canonical
//! encoding writes this store's own DTOs, sorted by raw name. Every row
//! is a map with exactly `name`, required-nullable `serverId` (`null` is
//! a value, a missing key never is) and `enabled`; unknown fields,
//! duplicate keys, positional arrays, wrong-typed values, a wrong version
//! or another store's exact key refuse as coded units. The encoded size
//! is bounded by the shared read/write helpers' technical 64 MiB guard —
//! delegated, never copied here.

#[path = "checkpoint_object.rs"]
// Deliberately included by every checkpoint codec: one private copy per parent.
#[allow(clippy::duplicate_mod)]
mod checkpoint_object;

use serde::{Deserialize, Serialize};

use super::model::{Prefs, ToggleRow};
use super::{InboxError, StoreKey};
use checkpoint_object::Object;

/// The private V1 root, as written: the rows' DTO texts under the
/// frame's three identity keys. The store key rides the root, so bytes
/// moved across stores refuse at the decode gate.
#[derive(Debug, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct FileV1<'a> {
    version: u64,
    store_key: &'a str,
    targets: &'a [String],
}

/// The private V1 root, as read: every key required, every value typed.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct FileIn {
    version: u64,
    store_key: String,
    targets: Vec<String>,
}

/// One saved target row: the exact opaque name, the required-nullable
/// rename hint and the explicit flag.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct RowV1 {
    name: String,
    // The exact serde delegate used by the reviewed null_or_some helper;
    // deserialize_with keeps this nullable field REQUIRED when absent.
    #[serde(deserialize_with = "Option::deserialize")]
    server_id: Option<u64>,
    enabled: bool,
}

/// Encodes the collection as private V1 bytes: this store's own row DTOs
/// in raw-name order under exactly the three keys, no incoming-value
/// parse-re-encode.
pub(super) fn encode(prefs: &Prefs, key: &StoreKey) -> Result<Vec<u8>, InboxError> {
    let mut targets = Vec::new();
    for (name, row) in prefs.rows() {
        targets.push(
            serde_json::to_string(&Object(RowV1 {
                name: name.clone(),
                server_id: row.server_id,
                enabled: row.enabled,
            }))
            .map_err(|_| InboxError::InvalidEncoding)?,
        );
    }
    serde_json::to_vec(&FileV1 {
        version: 1,
        store_key: key.hex(),
        targets: &targets,
    })
    .map_err(|_| InboxError::InvalidEncoding)
}

/// Decodes private V1 bytes strictly: map only, all three keys, the
/// version gate first, then the exact store key — another store's file
/// refuses as [`InboxError::StoreMismatch`] — then each ORIGINAL row
/// text wholly. The rows come back in file order; duplicate and empty
/// names are the model's invalid-state refusals.
pub(super) fn decode(bytes: &[u8], key: &StoreKey) -> Result<Vec<(String, ToggleRow)>, InboxError> {
    let Object(frame): Object<FileIn> =
        serde_json::from_slice(bytes).map_err(|_| InboxError::InvalidEncoding)?;
    if frame.version != 1 {
        return Err(InboxError::UnsupportedVersion);
    }
    if frame.store_key != key.hex() {
        return Err(InboxError::StoreMismatch);
    }
    let mut rows = Vec::with_capacity(frame.targets.len());
    for text in &frame.targets {
        let Object(row): Object<RowV1> =
            serde_json::from_str(text).map_err(|_| InboxError::InvalidEncoding)?;
        rows.push((
            row.name,
            ToggleRow {
                enabled: row.enabled,
                server_id: row.server_id,
            },
        ));
    }
    Ok(rows)
}
