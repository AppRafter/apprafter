// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The live-read wire, pinned from outside the crate (§4.12, D.5-g): what the three
//! constructors put on the wire when a read fails without being cancelled, and what a
//! platform answer without a stack looks like. Pure: no reader, clock or store runs
//! here — the results arrive already made and the tests only serialize them.

use std::collections::BTreeSet;
use std::sync::Arc;

use apprafter_core::cluster::{ClusterReach, NoClusterWhy};
use apprafter_core::error::CoreError;
use apprafter_core::platform::PlatformReport;
use apprafter_core::status::StatusReport;
use apprafter_core::top::TopRead;
use serde::Serialize;
use serde_json::{json, Value};

use apprafter_desktop_ipc::LiveRead;

/// The wire of one envelope: serialized on its own, so the three constructors'
/// differently-typed answers never have to share one array.
fn wire<T>(envelope: &LiveRead<T>) -> Value
where
    LiveRead<T>: Serialize,
{
    serde_json::to_value(envelope).expect("an envelope serializes")
}

#[test]
fn a_failed_read_answers_on_the_wire_with_a_present_null_report_key() {
    // A non-cancelled failure through each of the three constructors: not the
    // command's error but an answer — `report` present and null, the reach Core's
    // own classification, the receipt time carried exactly as given.
    let at = 1_770_000_000_000;
    let envelopes = [
        wire(&LiveRead::<StatusReport>::from_status(Err(CoreError::NoActiveTarget), at).unwrap()),
        wire(&LiveRead::<TopRead>::from_top(Err(CoreError::NoActiveTarget), at).unwrap()),
        wire(
            &LiveRead::<PlatformReport>::from_platform(Err(CoreError::NoActiveTarget), at).unwrap(),
        ),
    ];
    for envelope in &envelopes {
        // `report` is a present null: the read's answer, not a missing field.
        // Indexing reads an absent key as null too, so `get` does the looking.
        assert_eq!(envelope.get("report"), Some(&Value::Null), "{envelope}");
        let keys: BTreeSet<&str> = envelope
            .as_object()
            .expect("an envelope is an object")
            .keys()
            .map(String::as_str)
            .collect();
        assert_eq!(
            keys,
            BTreeSet::from(["reach", "report", "at"]),
            "{envelope}"
        );
        assert_eq!(envelope.get("at"), Some(&json!(at)), "{envelope}");
        // The reach is the one Core classifier's verdict, carried verbatim.
        assert_eq!(envelope["reach"]["status"], json!("failed"), "{envelope}");
    }
}

#[test]
fn a_platform_answer_without_a_stack_is_not_bootstrapped_with_a_present_null_stack() {
    // The cluster answered and holds no PlatformStack: bootstrap has not finished.
    // The answer keeps its report — an object whose `stack` key is present and
    // null, never a fabricated stack and never a missing key.
    let at = 1_770_000_000_001;
    let envelope =
        LiveRead::<PlatformReport>::from_platform(Ok(PlatformReport { stack: None }), at).unwrap();
    assert_eq!(envelope.reach, ClusterReach::NotBootstrapped);
    let value = wire(&envelope);
    let report = value.get("report").expect("the report key is present");
    assert!(report.is_object(), "{value}");
    assert_eq!(report.get("stack"), Some(&Value::Null), "{value}");
    assert_eq!(value.get("at"), Some(&json!(at)), "{value}");
}

#[test]
fn a_shared_error_classifies_exactly_as_the_owned_one_and_a_cancel_stays_the_error() {
    // The registry's coalesced failure arrives as an Arc the command cannot move out
    // of: the borrowed projection answers the very envelope the owned one does for
    // the same error, and a cancel stays the command's error — never a reach.
    let at = 1_770_000_000_002;
    let make = || CoreError::NoCluster {
        target: "prod".into(),
        why: NoClusterWhy::NotProvisioned,
    };
    let shared = Arc::new(make());
    let borrowed: LiveRead<StatusReport> = LiveRead::from_error_ref(&shared, at).unwrap();
    let owned = LiveRead::<StatusReport>::from_status(Err(make()), at).unwrap();
    assert_eq!(wire(&borrowed), wire(&owned));
    assert!(borrowed.report.is_none(), "{borrowed:?}");
    // A cancellation never becomes an answer, borrowed or owned.
    let cancelled = Arc::new(CoreError::Cancelled);
    for error in [
        LiveRead::<StatusReport>::from_error_ref(&cancelled, at)
            .map(|envelope| format!("{envelope:?}")),
        LiveRead::<TopRead>::from_error_ref(&cancelled, at).map(|envelope| format!("{envelope:?}")),
        LiveRead::<PlatformReport>::from_error_ref(&cancelled, at)
            .map(|envelope| format!("{envelope:?}")),
    ] {
        assert!(matches!(error, Err(CoreError::Cancelled)), "{error:?}");
    }
}
