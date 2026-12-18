// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The checkpoint scalar-tag guards (WI-770), pinned from outside the app
//! crate like every other notifier codec: the two pure serde scalar helpers
//! that the checkpoint DTOs annotate their fields with are included here by
//! `#[path]` and driven through real `serde_json` decoding — no IO, no
//! business values, no producer wiring (the strict platform consumer is a
//! later leaf).
//!
//! The representation hazard pinned here is the parent G517 RED: serde's derived
//! unit-enum accepts serde_json's externally tagged map spelling
//! (`{"healthy":null}`) as an alternate representation of a variant, so a
//! checkpoint tag persisted as a map instead of a string decoded as the
//! variant instead of failing closed. The guarded field demands an actual
//! JSON string FIRST — decoding JSON escape spellings on the way in — and
//! then feeds that decoded string alone into the private enum's derived
//! visitor: maps, arrays, numbers, booleans, null and unknown, empty or
//! mis-cased tags all refuse with serde's own internal errors, which the
//! final consumer maps to the unit `InvalidEncoding` (no raw payload echo).
//!
//! The fixtures are DECLARED here and are scalar/unit shapes only, not
//! business facts: they demonstrate the default derived enum hazard against
//! the guarded refusal on the current serde, the required-nullable
//! missing-vs-null contract of `null_or_some`, and — through the shared
//! `Object` root guard — that duplicate and unknown keys stay typed
//! evidence, never `serde_json::Value`-normalized.

#[path = "../../src-tauri/src/notifier/checkpoint_object.rs"]
pub mod checkpoint_object;
#[path = "../../src-tauri/src/notifier/checkpoint_scalar.rs"]
pub mod checkpoint_scalar;

use checkpoint_object::Object;
use checkpoint_scalar::{null_or_some, string_tag};
use serde::Deserialize;

/// The declared closed tag set of the fixture codec: exactly the two
/// snake_case tags of the parent RED (`healthy`, `unknown`). A fixture enum
/// declared here — serde never touches a business enum through these
/// generic helpers.
#[derive(Debug, PartialEq, Deserialize)]
#[serde(rename_all = "snake_case")]
enum FixtureTag {
    Healthy,
    Unknown,
}

/// The control root: the same tag field with NO scalar guard — exactly the
/// derived shape that still accepts the externally tagged map hazard today.
#[derive(Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
struct UnguardedRoot {
    kind: FixtureTag,
}

/// The guarded root: a required string-tag field — every non-string shape
/// refuses before the enum visitor ever runs, and the key itself stays
/// required (`deserialize_with` without `default`).
#[derive(Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
struct GuardedRoot {
    #[serde(deserialize_with = "string_tag")]
    kind: FixtureTag,
}

/// The guarded required-nullable root: `deserialize_with` on a non-default
/// field keeps a MISSING key refused while `null` honestly is `None`.
#[derive(Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
struct GuardedNullableRoot {
    #[serde(deserialize_with = "null_or_some")]
    kind: Option<FixtureTag>,
}

/// Decode a guarded root and demand the refusal, naming the refused bytes
/// in the panic so a regression shows exactly which shape leaked.
fn refuse(raw: &str) -> serde_json::Error {
    serde_json::from_str::<GuardedRoot>(raw).expect_err(raw)
}

// ---------------------------------------------------------------- control

/// LITERAL parent-G517 hazard, pinned on the current serde: the derived
/// unit enum accepts serde_json's externally tagged map for BOTH variants
/// where the contract demands a string. This control must keep passing so
/// the guarded refusals below stay paired against it.
#[test]
fn derived_unit_enum_still_accepts_variant_maps_without_guard() {
    let healthy: UnguardedRoot = serde_json::from_str(r#"{"kind":{"healthy":null}}"#).unwrap();
    assert_eq!(healthy.kind, FixtureTag::Healthy);
    let unknown: UnguardedRoot = serde_json::from_str(r#"{"kind":{"unknown":null}}"#).unwrap();
    assert_eq!(unknown.kind, FixtureTag::Unknown);
}

/// The identical bytes against the guarded field: both variant maps and a
/// shaped object refuse with the string pass's internal serde error
/// ("invalid type: map, expected a string") — never decoded as a variant.
#[test]
fn guarded_tag_refuses_both_externally_tagged_variant_maps() {
    for raw in [
        r#"{"kind":{"healthy":null}}"#,
        r#"{"kind":{"unknown":null}}"#,
    ] {
        let shown = refuse(raw).to_string();
        assert!(
            shown.contains("invalid type: map") && shown.contains("expected a string"),
            "internal string-guard error expected, got: {shown}"
        );
    }
    let shown = refuse(r#"{"kind":{"tag":"healthy"}}"#).to_string();
    assert!(shown.contains("expected a string"), "got: {shown}");
}

/// Every other non-string JSON shape refuses on the guarded field before
/// any enum visitor: null, signed number, float, bool and array.
#[test]
fn guarded_tag_refuses_every_nonstring_shape() {
    for raw in [
        r#"{"kind":null}"#,
        r#"{"kind":42}"#,
        r#"{"kind":-7}"#,
        r#"{"kind":1.5}"#,
        r#"{"kind":true}"#,
        r#"{"kind":["healthy"]}"#,
    ] {
        refuse(raw);
    }
}

/// A missing key refuses too: the helper never guesses a default, the
/// derive keeps `deserialize_with` fields required.
#[test]
fn guarded_tag_refuses_missing_key() {
    refuse("{}");
}

// ------------------------------------------------- closed set and escapes

/// Genuine closed-string tags decode exactly, including a JSON-escaped
/// spelling: the escape is decoded by the string pass BEFORE the enum
/// visitor, so the exact tag — never a coerced or normalized spelling —
/// reaches it.
#[test]
fn guarded_tag_decodes_exact_and_escaped_tags() {
    let plain: GuardedRoot = serde_json::from_str(r#"{"kind":"healthy"}"#).unwrap();
    assert_eq!(plain.kind, FixtureTag::Healthy);
    let other: GuardedRoot = serde_json::from_str(r#"{"kind":"unknown"}"#).unwrap();
    assert_eq!(other.kind, FixtureTag::Unknown);
    let escaped: GuardedRoot = serde_json::from_str(r#"{"kind":"healt\u0068y"}"#).unwrap();
    assert_eq!(escaped.kind, FixtureTag::Healthy);
}

/// Strings outside the closed set refuse with the enum's own visitor error
/// after the string pass has already accepted them as strings: empty,
/// wrong case, whitespace-padded, unknown — never a default or coercion.
#[test]
fn guarded_tag_refuses_nonmember_strings() {
    for raw in [
        r#"{"kind":""}"#,
        r#"{"kind":"Healthy"}"#,
        r#"{"kind":" healthy"}"#,
    ] {
        refuse(raw);
    }
    let shown = refuse(r#"{"kind":"bogus"}"#).to_string();
    assert!(shown.contains("unknown variant"), "got: {shown}");
}

// ------------------------------------------------ required-nullable field

/// `null_or_some` keeps the required-nullable contract: a missing key
/// refuses, `null` is `None`, and a genuine tag is `Some` — the helper is
/// not magic-required; the derive's `deserialize_with` field is.
#[test]
fn nullable_field_missing_refused_null_is_none_tag_is_some() {
    assert!(serde_json::from_str::<GuardedNullableRoot>(r#"{}"#).is_err());
    let none: GuardedNullableRoot = serde_json::from_str(r#"{"kind":null}"#).unwrap();
    assert_eq!(none.kind, None);
    let some: GuardedNullableRoot = serde_json::from_str(r#"{"kind":"healthy"}"#).unwrap();
    assert_eq!(some.kind, Some(FixtureTag::Healthy));
}

/// Required-nullable is not a string-tag guard: the inner enum keeps its
/// own accepted map shape unless the consumer adds a real string boundary.
#[test]
fn nullable_helper_does_not_silently_harden_the_inner_decoder() {
    let some: GuardedNullableRoot = serde_json::from_str(r#"{"kind":{"healthy":null}}"#).unwrap();
    assert_eq!(some.kind, Some(FixtureTag::Healthy));
    refuse(r#"{"kind":{"healthy":null}}"#);
}

// ---------------------------------------------- named root, typed evidence

/// Through the shared `Object` named-root guard the decode stays typed:
/// a positional array root refuses, an unknown key refuses, and a
/// duplicated known key is the derive's duplicate-field error — duplicate
/// keys are never normalized away, so no `serde_json::Value` pre-parse
/// sits between the bytes and the DTO.
#[test]
fn named_root_stays_typed_positional_unknown_and_duplicates_refuse() {
    let unwrapped: GuardedRoot = serde_json::from_str(r#"["healthy"]"#).unwrap();
    assert_eq!(unwrapped.kind, FixtureTag::Healthy);
    let positional = serde_json::from_str::<Object<GuardedRoot>>(r#"["healthy"]"#);
    assert!(positional.is_err(), "positional root must refuse");
    let unknown = serde_json::from_str::<Object<GuardedRoot>>(r#"{"kind":"healthy","extra":1}"#);
    assert!(unknown.is_err(), "unknown key must refuse");
    let duplicate =
        serde_json::from_str::<Object<GuardedRoot>>(r#"{"kind":"healthy","kind":"unknown"}"#)
            .expect_err(r#"{"kind":"healthy","kind":"unknown"}"#);
    let shown = duplicate.to_string();
    assert!(shown.contains("duplicate field"), "got: {shown}");
}

/// The guarded decode through the named-object root succeeds for genuine
/// tags and for the escaped spelling, preserving the exact variant.
#[test]
fn named_root_decodes_genuine_and_escaped_tags() {
    let root: Object<GuardedRoot> = serde_json::from_str(r#"{"kind":"unknown"}"#).unwrap();
    assert_eq!(root.0.kind, FixtureTag::Unknown);
    let escaped: Object<GuardedRoot> = serde_json::from_str(r#"{"kind":"he\u0061lthy"}"#).unwrap();
    assert_eq!(escaped.0.kind, FixtureTag::Healthy);
}
