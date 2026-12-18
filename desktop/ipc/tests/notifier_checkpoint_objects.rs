// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The checkpoint object-shape leaf (WI-754), pinned from outside the app
//! crate like the sibling checkpoint suites: every private checkpoint codec
//! — the reach, gap and joint-frame roots, and the approval rows — decodes
//! NAMED JSON objects only, never serde's alternate positional struct
//! arrays, while the shapes that are arrays on purpose stay valid.
//!
//! Pinned rules: a fully populated positional root array in exact field
//! order is refused as [`InvalidEncoding`](reach::ReachCheckpointError) by
//! every codec (reach, gap, frame), and the named-object counterparts of the
//! very same states are accepted and round-trip byte-identically; the reach
//! observation pair stays an intended two-element tuple array inside the
//! named root, the approval `lastKnown` stays an intended collection of
//! named rows, and the frame keeps forwarding its children's raw texts
//! verbatim so a duplicate key inside a child is still refused. Duplicate
//! root keys and duplicate subject-row fields stay coding errors. The
//! canonical object bytes are unchanged: a shared map-only guard must never
//! touch the writer.
//!
//! Nothing here is a running notifier: every tracker, cursor, reading and
//! stamp is synthetic scripted input (typed fixture reads at declared
//! stamps), and no prebuilt UI record is ever fed in.

use std::collections::BTreeMap;

use apprafter_core::cluster::ClusterReach;
use apprafter_core::fixtures::report::{fixed_now, status as fixture_status, StatusCase};
use apprafter_core::status::StatusReport;
use apprafter_core::UiError;

#[path = "../../src-tauri/src/notifier/approvals.rs"]
pub mod approvals;
#[path = "../../src-tauri/src/notifier/reach_gap_checkpoint.rs"]
pub mod frame;
#[path = "../../src-tauri/src/notifier/gaps.rs"]
pub mod gaps;
#[path = "../../src-tauri/src/notifier/inputs.rs"]
pub mod inputs;
#[path = "../../src-tauri/src/notifier/reach.rs"]
pub mod reach;

use approvals::{ApprovalCheckpointError, ApprovalTracker};
use frame::FrameCheckpointError;
use gaps::{GapCheckpointError, GapCursor};
use inputs::project_reading;
use reach::{ReachCheckpointError, ReachTracker};

/// The fixture header's own target name ([`fixture_status`] always answers
/// for it), so both components, the reading and the frame header agree
/// without any invention here.
const TARGET: &str = "fixture-prod";
/// The standard effective own cadence: 60 s, the value the declared gap
/// keys carry and the cursor is constructed with.
const CADENCE: u64 = 60_000;
/// A distinctive diagnostic seed a real [`UiError`] payload would carry;
/// it rides only in the scripted input, never in any accepted bytes.
const SEED: &str = "confidential-seed-754-unreachable-words";

/// A pure core fixture read ([`StatusCase::Healthy`] answers everything
/// known and clean). The report is synthetic fixture data, declared as such.
fn fixture_report() -> StatusReport {
    fixture_status(StatusCase::Healthy, fixed_now()).expect("a pure core fixture read")
}

/// A synthetic refusal diagnostic with the given seed words, declared input.
fn seeded_error(seed: &str) -> UiError {
    UiError {
        code: Some("apprafter::cluster::kube_failed".into()),
        message: seed.to_string(),
        help: Some("check the server is reachable".into()),
        causes: vec!["kubernetes.io: connection refused".into()],
        fields: BTreeMap::new(),
    }
}

/// Scripted input: the read never answered — a confirmed bad observation.
fn unreachable_reach(seed: &str) -> ClusterReach {
    ClusterReach::Unreachable {
        error: seeded_error(seed),
    }
}

/// Scripted input: a 401 stopped the read — the other bad observation.
fn unauthorized_reach(seed: &str) -> ClusterReach {
    ClusterReach::Unauthorized {
        error: seeded_error(seed),
    }
}

/// One actual fixture reading — its reach whatever the caller scripted —
/// projected through the real reading projection at `checked_at`, handed to the
/// tracker with the caller's exact `found_at`.
fn observe(
    tracker: &mut ReachTracker,
    report: &StatusReport,
    checked_at: u64,
    found_at: u64,
) -> Result<reach::ReachBatch, reach::ReachError> {
    let reading = project_reading(report, checked_at);
    tracker.observe(&reading, found_at)
}

/// A brand-new cursor at the standard cadence: no check, no cause.
fn fresh_gap() -> GapCursor {
    GapCursor::new(TARGET, CADENCE).expect("a fresh cursor at a positive cadence")
}

/// The live pair every byte-level pin starts from: a reach tracker latched
/// offline at occurrence 1 with the third distinct bad left pending
/// (`lastObservation [3000,"unreachable"]`, `pendingInitial false`), and a
/// gap cursor holding one actually recorded check at stamp 130 000.
fn holding_pair() -> (ReachTracker, GapCursor) {
    let mut report = fixture_report();
    let mut reach = ReachTracker::new(TARGET);
    with_reach(&mut report, unreachable_reach(SEED));
    observe(&mut reach, &report, 1_000, 1_100).expect("the first bad");
    with_reach(&mut report, unauthorized_reach(SEED));
    observe(&mut reach, &report, 2_000, 2_100).expect("the confirming bad");
    with_reach(&mut report, unreachable_reach(SEED));
    observe(&mut reach, &report, 3_000, 3_100).expect("the pending bad");
    let mut gap = fresh_gap();
    gap.record_check(TARGET, 130_000, CADENCE, 130_100)
        .expect("the recorded check");
    (reach, gap)
}

/// Scripted override: set the report's reach to exactly the given class.
fn with_reach(report: &mut StatusReport, reach: ClusterReach) {
    report.reach = reach;
}

/// The tracker's full state as its Debug text, for unchanged-state asserts.
fn debug_of(tracker: &ReachTracker) -> String {
    format!("{tracker:?}")
}

/// Both components' own canonical checkpoint texts, from their own exports.
fn canonical_texts(reach: &ReachTracker, gap: &GapCursor) -> (String, String) {
    let reach_text = String::from_utf8(reach.checkpoint().expect("a valid reach export"))
        .expect("utf-8 reach text");
    let gap_text =
        String::from_utf8(gap.checkpoint().expect("a valid gap export")).expect("utf-8 gap text");
    (reach_text, gap_text)
}

/// Escapes a child text into the JSON string value that carries it opaquely.
fn json_text(inner: &str) -> String {
    // Serialize a STRING, never parse or normalize its JSON contents.
    serde_json::to_string(inner).expect("a JSON string value")
}

/// The exact declared reach keys matching [`holding_pair`]'s scripted state:
/// every key spelled out, the observation pair the intended tuple array.
fn declared_reach() -> Vec<u8> {
    format!(
        r#"{{"version":1,"target":"{TARGET}","lastObservation":[3000,"unreachable"],"pendingInitial":false,"offlineEmitted":true,"occurrences":1}}"#
    )
    .into_bytes()
}

/// The exact declared gap keys matching [`holding_pair`]'s recorded check.
fn declared_gap() -> Vec<u8> {
    format!(
        r#"{{"version":1,"target":"{TARGET}","lastCheckedAt":130000,"effectiveCadenceMs":{CADENCE},"capturedCause":null}}"#
    )
    .into_bytes()
}

/// A full V1 frame literal around two child texts: four required keys, the
/// children embedded as escaped JSON strings, nothing else.
fn declared_frame(target: &str, reach_keys: &str, gap_keys: &str) -> Vec<u8> {
    format!(
        r#"{{"version":1,"target":"{target}","reachKeys":{},"gapKeys":{}}}"#,
        json_text(reach_keys),
        json_text(gap_keys)
    )
    .into_bytes()
}

/// Duplicates a top-level key with its same value at the end of a flat child
/// text: corruption a `serde_json::Value` round-trip would silently hide,
/// present verbatim in the raw text.
fn with_duplicate_key(text: &str, key: &str) -> String {
    let trimmed = text.strip_suffix('}').expect("the closing brace");
    let needle = format!("\"{key}\":");
    let start = text.rfind(&needle).expect("the key is present") + needle.len();
    let value = text[start..].trim_end_matches('}');
    format!("{trimmed},\"{key}\":{value}}}")
}

/// A reach checkpoint root handed as a fully populated positional array in
/// exact field order — version, target, lastObservation, pendingInitial,
/// offlineEmitted, occurrences — decodes nothing: the V1 root is a named
/// object only, and the refusal leaves the fresh target untouched.
#[test]
fn positional_reach_root_array_is_refused() {
    let mut tracker = ReachTracker::new(TARGET);
    let fresh = tracker.checkpoint().expect("a fresh export");
    let bytes: &[u8] = br#"[1,"fixture-prod",null,null,false,0]"#;
    assert_eq!(
        tracker.restore_checkpoint(bytes),
        Err(ReachCheckpointError::InvalidEncoding),
        "a positional root array is not a named checkpoint object"
    );
    assert_eq!(
        tracker.checkpoint().expect("the export after a refusal"),
        fresh,
        "the positional refusal changed nothing"
    );
}

/// A gap checkpoint root handed as a fully populated positional array in
/// exact field order — version, target, lastCheckedAt, effectiveCadenceMs,
/// capturedCause — decodes nothing: the V1 root is a named object only.
#[test]
fn positional_gap_root_array_is_refused() {
    let mut cursor = fresh_gap();
    let fresh = cursor.checkpoint().expect("a fresh export");
    let bytes: &[u8] = br#"[1,"fixture-prod",null,60000,null]"#;
    assert_eq!(
        cursor.restore_checkpoint(bytes),
        Err(GapCheckpointError::InvalidEncoding),
        "a positional root array is not a named checkpoint object"
    );
    assert_eq!(
        cursor.checkpoint().expect("the export after a refusal"),
        fresh,
        "the positional refusal changed nothing"
    );
}

/// A joint frame root handed as a fully populated positional array in exact
/// field order — version, target, reachKeys, gapKeys — with both children's
/// own canonical texts embedded, decodes nothing: the V1 envelope is a named
/// object only, and the refusal leaves both drafts fresh.
#[test]
fn positional_frame_root_array_is_refused() {
    let (reach, gap) = holding_pair();
    let (reach_text, gap_text) = canonical_texts(&reach, &gap);
    let bytes = format!(
        r#"[1,"{TARGET}",{},{}]"#,
        json_text(&reach_text),
        json_text(&gap_text)
    )
    .into_bytes();
    let mut next_reach = ReachTracker::new(TARGET);
    let mut next_gap = fresh_gap();
    let fresh_state = (debug_of(&next_reach), format!("{next_gap:?}"));
    assert_eq!(
        frame::restore_checkpoint(&mut next_reach, &mut next_gap, &bytes),
        Err(FrameCheckpointError::InvalidEncoding),
        "a positional root array is not a named checkpoint envelope"
    );
    assert_eq!(
        (debug_of(&next_reach), format!("{next_gap:?}")),
        fresh_state,
        "the positional refusal changed neither draft"
    );
}

/// The named-object counterpart is the whole contract: the writer stays
/// transparent (the fresh export is the exact key literal), the scripted
/// latched state's own canonical bytes are pinned exactly, they restore into
/// a fresh tracker to an identical full state, and the observation pair
/// stays the intended two-element tuple array inside the named root.
#[test]
fn named_reach_object_roundtrips_and_keeps_the_tuple_pair_valid() {
    let fresh = ReachTracker::new(TARGET)
        .checkpoint()
        .expect("a fresh export");
    assert_eq!(
        String::from_utf8(fresh).expect("utf-8 fresh keys"),
        format!(
            r#"{{"version":1,"target":"{TARGET}","lastObservation":null,"pendingInitial":null,"offlineEmitted":false,"occurrences":0}}"#
        ),
        "the fresh bytes are the exact object literal, writer untouched"
    );

    let (scripted, _) = holding_pair();
    let bytes = scripted.checkpoint().expect("the latched export");
    assert_eq!(bytes, declared_reach(), "the canonical latched bytes");

    let mut tracker = ReachTracker::new(TARGET);
    tracker
        .restore_checkpoint(&bytes)
        .expect("the named object restores");
    assert_eq!(
        debug_of(&tracker),
        debug_of(&scripted),
        "every field crossed exactly"
    );
    assert_eq!(
        tracker.checkpoint().expect("the re-export"),
        bytes,
        "the re-export is byte-identical"
    );
}

/// The named gap object round-trips too: the fresh export is the exact key
/// literal, the recorded check's canonical bytes restore into a fresh cursor
/// to an identical state, and a held cause rides its string tag — the enum
/// object form stays refused.
#[test]
fn named_gap_object_roundtrips_and_keeps_the_string_cause_valid() {
    let fresh = fresh_gap().checkpoint().expect("a fresh export");
    assert_eq!(
        String::from_utf8(fresh).expect("utf-8 fresh keys"),
        format!(
            r#"{{"version":1,"target":"{TARGET}","lastCheckedAt":null,"effectiveCadenceMs":{CADENCE},"capturedCause":null}}"#
        ),
        "the fresh bytes are the exact object literal, writer untouched"
    );

    let (_, gap) = holding_pair();
    let bytes = gap.checkpoint().expect("the recorded export");
    assert_eq!(bytes, declared_gap(), "the canonical recorded bytes");
    let mut cursor = fresh_gap();
    cursor
        .restore_checkpoint(&bytes)
        .expect("the named object restores");
    assert_eq!(cursor.last_checked_at(), Some(130_000));
    assert_eq!(
        cursor.checkpoint().expect("the re-export"),
        bytes,
        "the re-export is byte-identical"
    );

    // A held cause with no last check is a legal pause-before-first history,
    // carried by its safe string tag only.
    let paused = format!(
        r#"{{"version":1,"target":"{TARGET}","lastCheckedAt":null,"effectiveCadenceMs":{CADENCE},"capturedCause":"not_running"}}"#
    )
    .into_bytes();
    let mut cursor = fresh_gap();
    cursor
        .restore_checkpoint(&paused)
        .expect("the string-tag cause restores");
    assert_eq!(
        cursor.checkpoint().expect("the re-export"),
        paused,
        "the held cause round-trips byte-identically"
    );
    let enum_form = format!(
        r#"{{"version":1,"target":"{TARGET}","lastCheckedAt":null,"effectiveCadenceMs":{CADENCE},"capturedCause":{{"not_running":null}}}}"#
    )
    .into_bytes();
    let mut cursor = fresh_gap();
    assert_eq!(
        cursor.restore_checkpoint(&enum_form),
        Err(GapCheckpointError::InvalidEncoding),
        "a cause rides its string tag, never the enum object"
    );
}

/// The named frame envelope round-trips the whole pair: the export embeds
/// both children's canonical texts verbatim under the exact key literal, a
/// fresh pair restores to identical full states and identical bytes, and a
/// subsequent observe of the already-seen pending sample replays silently —
/// the hysteresis crossed the frame without a duplicate.
#[test]
fn named_frame_object_roundtrips_the_pair_and_replays_without_a_duplicate() {
    let (reach, gap) = holding_pair();
    let frame_bytes = frame::checkpoint(&reach, &gap).expect("the joint export");
    let (reach_text, gap_text) = canonical_texts(&reach, &gap);
    assert_eq!(
        frame_bytes,
        declared_frame(TARGET, &reach_text, &gap_text),
        "the frame is the exact object literal with verbatim children"
    );

    let mut next_reach = ReachTracker::new(TARGET);
    let mut next_gap = fresh_gap();
    frame::restore_checkpoint(&mut next_reach, &mut next_gap, &frame_bytes)
        .expect("the named frame restores into the fresh pair");
    assert_eq!(
        debug_of(&next_reach),
        debug_of(&reach),
        "the tracker crossed exactly"
    );
    assert_eq!(next_gap.last_checked_at(), Some(130_000));
    assert_eq!(
        canonical_texts(&next_reach, &next_gap),
        (reach_text, gap_text),
        "both re-exports are byte-identical"
    );
    assert_eq!(
        frame::checkpoint(&next_reach, &next_gap).expect("the joint re-export"),
        frame_bytes,
        "the frame re-export is byte-identical"
    );

    // The same pending bad sample replayed after the restore stays a replay:
    // no duplicate confirmation, no counter movement, no byte change.
    let mut report = fixture_report();
    with_reach(&mut report, unreachable_reach(SEED));
    observe(&mut next_reach, &report, 3_000, 3_100).expect("the replayed bad");
    assert_eq!(
        next_reach
            .checkpoint()
            .expect("the export after the replay"),
        declared_reach(),
        "the replay neither confirmed nor counted"
    );
}

/// The arrays that are the format on purpose stay valid: the approval
/// `lastKnown` is a collection of named rows (not a positional array), and
/// `null` stays a value for the absent set — the named root and named rows
/// decode both.
#[test]
fn approval_last_known_collection_of_named_rows_stays_valid() {
    let bytes = format!(
        r#"{{"version":1,"target":"{TARGET}","lastKnown":[{{"namespace":"shop","name":"shop-1","created":"2026-10-01T09:00:00Z"}},{{"namespace":"shop","name":"shop-2","created":"2026-11-01T09:00:00Z"}}]}}"#
    )
    .into_bytes();
    let mut tracker = ApprovalTracker::new(TARGET);
    tracker
        .restore_checkpoint(&bytes)
        .expect("the named row collection restores");
    assert_eq!(
        tracker.checkpoint().expect("the re-export"),
        bytes,
        "the collection round-trips byte-identically"
    );

    let null_bytes =
        format!(r#"{{"version":1,"target":"{TARGET}","lastKnown":null}}"#).into_bytes();
    let mut tracker = ApprovalTracker::new(TARGET);
    tracker
        .restore_checkpoint(&null_bytes)
        .expect("null is a value, not a missing key");
    assert_eq!(
        tracker.checkpoint().expect("the re-export"),
        null_bytes,
        "the null set round-trips byte-identically"
    );
}

/// A named envelope must not hide positional child roots. In the second
/// direction, the valid reach draft changes before the invalid gap refuses.
#[test]
fn named_frame_refuses_positional_children_without_a_half_restore() {
    let (held_reach, held_gap) = holding_pair();
    let (reach_text, gap_text) = canonical_texts(&held_reach, &held_gap);
    let reach_array = r#"[1,"fixture-prod",null,null,false,0]"#;
    let gap_array = r#"[1,"fixture-prod",null,60000,null]"#;
    let mut proof = ReachTracker::new(TARGET);
    let fresh = debug_of(&proof);
    proof.restore_checkpoint(reach_text.as_bytes()).unwrap();
    assert_ne!(
        debug_of(&proof),
        fresh,
        "the first local candidate really changes state"
    );
    for (r, g) in [
        (reach_array, gap_text.as_str()),
        (reach_text.as_str(), gap_array),
    ] {
        let mut reach = ReachTracker::new(TARGET);
        let mut gap = fresh_gap();
        let state = (debug_of(&reach), format!("{gap:?}"));
        let keys = canonical_texts(&reach, &gap);
        let bytes = declared_frame(TARGET, r, g);
        assert_eq!(
            frame::restore_checkpoint(&mut reach, &mut gap, &bytes),
            Err(FrameCheckpointError::InvalidEncoding),
        );
        assert_eq!((debug_of(&reach), format!("{gap:?}")), state);
        assert_eq!(canonical_texts(&reach, &gap), keys);
    }
}

/// Duplicate evidence survives the shared guard everywhere: a duplicated
/// root key on the reach object, a duplicated field inside an approval
/// subject row, and a duplicated key in a frame's opaque child text (forwarded
/// verbatim, never parsed and re-serialized) are all
/// [`InvalidEncoding`](reach::ReachCheckpointError)-class coding errors that
/// leave every holder exactly as they were.
#[test]
fn duplicate_root_subject_and_child_fields_stay_invalid_encoding() {
    // Duplicate reach root key.
    let mut tracker = ReachTracker::new(TARGET);
    let fresh = tracker.checkpoint().expect("a fresh export");
    let dup_root = format!(
        r#"{{"version":1,"version":1,"target":"{TARGET}","lastObservation":null,"pendingInitial":null,"offlineEmitted":false,"occurrences":0}}"#
    );
    assert_eq!(
        tracker.restore_checkpoint(dup_root.as_bytes()),
        Err(ReachCheckpointError::InvalidEncoding),
        "a duplicated root key is a coding error"
    );
    assert_eq!(
        tracker.checkpoint().expect("the export after the refusal"),
        fresh,
        "the duplicate-root refusal changed nothing"
    );

    // Duplicate field inside an approval subject row.
    let mut approvals = ApprovalTracker::new(TARGET);
    let fresh_rows = approvals.checkpoint().expect("a fresh export");
    let dup_row = format!(
        r#"{{"version":1,"target":"{TARGET}","lastKnown":[{{"namespace":"shop","namespace":"shop","name":"shop-1","created":"2026-10-01T09:00:00Z"}}]}}"#
    );
    assert_eq!(
        approvals.restore_checkpoint(dup_row.as_bytes()),
        Err(ApprovalCheckpointError::InvalidEncoding),
        "a duplicated subject field is a coding error"
    );
    assert_eq!(
        approvals
            .checkpoint()
            .expect("the export after the refusal"),
        fresh_rows,
        "the duplicate-row refusal changed nothing"
    );

    // Duplicate key in a frame's opaque child text: forwarded verbatim, the
    // child's own strict decode refuses it — no value round-trip hides it.
    let (reach, gap) = holding_pair();
    let (reach_text, gap_text) = canonical_texts(&reach, &gap);
    let dup_child = with_duplicate_key(&reach_text, "occurrences");
    assert_eq!(
        dup_child.matches("\"occurrences\":").count(),
        2,
        "the raw duplicate evidence must exist before encoding the envelope"
    );
    let bytes = declared_frame(TARGET, &dup_child, &gap_text);
    let mut next_reach = ReachTracker::new(TARGET);
    let mut next_gap = fresh_gap();
    let fresh_state = (debug_of(&next_reach), format!("{next_gap:?}"));
    assert_eq!(
        frame::restore_checkpoint(&mut next_reach, &mut next_gap, &bytes),
        Err(FrameCheckpointError::InvalidEncoding),
        "the child's duplicate key rides the raw text and is refused"
    );
    assert_eq!(
        (debug_of(&next_reach), format!("{next_gap:?}")),
        fresh_state,
        "the duplicate-child refusal changed neither draft"
    );
}
