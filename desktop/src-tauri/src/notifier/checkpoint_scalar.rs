// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! Pure scalar-decoding helpers for the notifier checkpoint codecs (WI-770).
//!
//! Two generic `deserialize_with` field helpers, generic over the owning
//! [`Deserializer`], so a checkpoint DTO can keep declaring plain typed
//! fields while the guard lives at the decode boundary. Nothing here parses
//! the incoming JSON into a [`serde_json::Value`] (which would normalize
//! duplicate keys away and re-serialize spellings), adds a dependency, or
//! touches a business enum, the wire or the platform producer: this leaf
//! only pins the guard shapes, and the later strict consumer leaf wires
//! them onto the real DTOs.
//!
//! # The hazard
//!
//! Serde's derived unit-enum accepts serde_json's externally tagged map
//! spelling (`{"healthy":null}`) as an alternate representation of the
//! `Healthy` variant, so a checkpoint tag persisted as a map instead of a
//! string decoded successfully instead of failing closed — the parent G517
//! RED. [`string_tag`] refuses every non-string shape before the enum
//! visitor runs; the tests pin the literal hazard against the guarded
//! refusal on the current serde.
//!
//! # The required-nullable contract
//!
//! [`null_or_some`] is deliberately not magic-required: on its own it is a
//! plain [`Option::deserialize`] pass-through (`null` is [`None`], anything
//! present decodes through `T`). The missing key is refused because the
//! derive treats a `deserialize_with` field as required — the DTO
//! annotation carries that requirement, never the helper.
//! This pass-through does not tighten `T`'s own accepted shapes: nullable
//! enum tags need their own string boundary rather than this helper alone.
//!
//! Both helpers return serde's own internal errors; the final consumer maps
//! them to the unit `InvalidEncoding` and never echoes raw payloads.

use serde::{Deserialize, Deserializer};

/// Decode a REQUIRED NULLABLE field: `null` is [`None`], anything present
/// decodes through `T`, and a missing key still refuses (see the module
/// docs). Semantics are identical to the reviewed platform helper, kept as
/// a named function so DTO fields require the contract at the boundary.
pub(super) fn null_or_some<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(deserializer)
}

/// Decode a closed ENUM TAG from an actual JSON string and nothing else.
///
/// FIRST the original value must deserialize as a [`String`] — maps (the
/// externally tagged unit-variant hazard), arrays, numbers, booleans and
/// null all refuse here, and JSON escape spellings are decoded on the way
/// in. THEN the decoded string alone is fed straight into `T`'s derived
/// visitor through a [`serde::de::value::StringDeserializer`], so unknown,
/// empty or mis-cased tags fail with the enum's own error: no default, no
/// string coercion, no format normalization between the two passes.
pub(super) fn string_tag<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    let tag = String::deserialize(deserializer)?;
    T::deserialize(serde::de::value::StringDeserializer::<D::Error>::new(tag))
}
