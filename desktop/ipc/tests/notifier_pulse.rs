// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The frozen [`TargetPulse`] mapping, pinned from outside the crate (WI-706): one
//! pure constructor maps an actual sampled Core report plus explicit engine facts
//! onto every one of the ten frozen fields. Nothing here is a running notifier or
//! a live producer; every reach, health verdict, count or time that is not a core
//! fixture case is synthetic scripted input, never claimed to be a genuine UI
//! answer.
//!
//! The report source is the pure sampling seam itself ([`reader`]): the
//! [`SampledReport`][reader::SampledReport] the tests feed comes out of
//! [`read_sampled`][reader::read_sampled] over a scripted clock and a faithful
//! reader, so the mapping is exercised on the type the engine actually holds and
//! the timestamp it actually sampled. The constructor takes that sample by
//! reference — a pulse before the first successful sample is not this function's
//! answer, and nothing here fabricates one.

use std::collections::{BTreeMap, BTreeSet};

use apprafter_core::cluster::{ClusterReach, NoClusterWhy};
use apprafter_core::error::CoreError;
use apprafter_core::fixtures::report::{fixed_now, status as fixture_status, StatusCase};
use apprafter_core::status::{Health, StatusReport};
use apprafter_core::UiError;
use serde_json::{json, Value};

use apprafter_desktop_ipc::TargetPulse;

#[path = "../../src-tauri/src/notifier/pulse.rs"]
pub mod pulse;
#[path = "../../src-tauri/src/notifier/reader.rs"]
pub mod reader;

use pulse::{project_pulse, EngineFacts};

/// The notifier's own frozen ten camelCase keys, exactly the wire it contracts.
const PULSE_KEYS: [&str; 10] = [
    "target",
    "health",
    "approvals",
    "approvalsUnknownReason",
    "reach",
    "platformVersion",
    "checkedAt",
    "lastContact",
    "nextCheck",
    "enabled",
];

/// A reader the sampling seam sees: the one core fixture answer at the scripted
/// instant, then refusals for any further attempt. Scenario data, not a cluster.
struct FixtureReader {
    report: StatusReport,
    served: bool,
}

impl reader::ClusterReader for FixtureReader {
    type Error = CoreError;

    fn read(&mut self, _target: &str, _at: u64) -> Result<StatusReport, Self::Error> {
        if self.served {
            return Err(CoreError::NoActiveTarget);
        }
        self.served = true;
        Ok(self.report.clone())
    }
}

/// One instant, forever: the sampler's only clock sample.
struct FixedClock(u64);

impl reader::Clock for FixedClock {
    fn now_millis(&mut self) -> u64 {
        self.0
    }
}

/// One real sample through the actual seam: the core fixture read at the given
/// instant, stamped by the very clock sample the reader was handed.
fn sampled(case: StatusCase, checked_at: u64) -> reader::SampledReport {
    let report = fixture_status(case, fixed_now()).expect("a pure core fixture read");
    let mut one = FixtureReader {
        report,
        served: false,
    };
    let mut clock = FixedClock(checked_at);
    reader::read_sampled(&mut one, &mut clock, "fixture-prod")
        .expect("the fixture answers for the target it was asked about")
}

/// Engine facts the tests reuse: every runtime field supplied, nothing derived.
fn facts() -> EngineFacts {
    EngineFacts {
        approvals_unknown_reason: Some("the plans were never read".into()),
        last_contact: Some(1_769_999_940_000),
        next_check: Some(1_770_000_030_000),
        enabled: true,
    }
}

/// A synthetic diagnostic with every field filled: the equality contract for a
/// reach's payload, so no field can pass by being silently empty.
fn ui_error() -> UiError {
    UiError {
        code: Some("apprafter::cluster::kube_failed".into()),
        message: "the cluster API request failed: connection refused".into(),
        help: Some("check the server is reachable".into()),
        causes: vec!["kubernetes.io: connection refused".into()],
        fields: BTreeMap::from([("server".to_string(), json!("fixture-cluster"))]),
    }
}

/// The [`ui_error`] on the wire, exactly as the core's own serializer spells it.
fn ui_error_json() -> Value {
    json!({
        "code": "apprafter::cluster::kube_failed",
        "message": "the cluster API request failed: connection refused",
        "help": "check the server is reachable",
        "causes": ["kubernetes.io: connection refused"],
        "fields": {"server": "fixture-cluster"},
    })
}

/// A synchronous sample of the given instant with a synthetic reach: scripted core
/// input declared as such, so all eight arms are answerable from pure fakes.
fn sample_with_reach(checked_at: u64, reach: ClusterReach) -> reader::SampledReport {
    let mut report =
        fixture_status(StatusCase::Healthy, fixed_now()).expect("a pure core fixture read");
    report.reach = reach;
    reader::SampledReport { report, checked_at }
}

fn serialized<T: serde::Serialize>(value: &T) -> Value {
    serde_json::to_value(value).expect("the frozen wire type serializes")
}

/// Every one of the ten mapped fields sits beside the sample's own answer: the
/// constructor forwards the core report verbatim and the engine facts the caller
/// gave — and the sample it read from comes out unchanged.
#[test]
fn a_healthy_sample_maps_all_ten_fields_whole() {
    let checked_at = 1_770_000_000_000;
    let sample = sampled(StatusCase::Healthy, checked_at);
    let before = sample.clone();
    let given = facts();

    let pulse = project_pulse(&sample, &given);

    assert_eq!(pulse.target, sample.report.target.name);
    assert_eq!(pulse.health, sample.report.summary.health);
    assert_eq!(pulse.approvals, sample.report.summary.approvals);
    assert_eq!(
        pulse.approvals_unknown_reason,
        given.approvals_unknown_reason
    );
    assert_eq!(pulse.reach, Some(sample.report.reach.clone()));
    assert_eq!(
        pulse.platform_version,
        sample.report.summary.platform_version
    );
    assert_eq!(pulse.checked_at, Some(sample.checked_at));
    assert_eq!(pulse.checked_at, Some(checked_at));
    assert_eq!(pulse.last_contact, given.last_contact);
    assert_eq!(pulse.next_check, given.next_check);
    assert_eq!(pulse.enabled, given.enabled);
    // The sample the constructor borrowed: untouched, whole.
    assert_eq!(sample, before);
}

/// Core's own verdicts reach the pulse without any derivation here: `Ok` from a
/// fully read cluster, `Attention` from a first 403, `Failing` from never
/// answering — and `Unknown` stays `Unknown`, even beside a reached cluster,
/// when the caller supplies a report that says so.
#[test]
fn every_core_health_verdict_is_forwarded_without_derivation() {
    let rows: [(StatusCase, Option<Health>); 4] = [
        (StatusCase::Healthy, None),
        (StatusCase::PlatformForbidden, None),
        (StatusCase::Unreachable, None),
        // Scripted input, declared: the healthy fixture's verdict overwritten
        // with the never-measured verdict the engine still has to carry verbatim.
        (StatusCase::Healthy, Some(Health::Unknown)),
    ];
    for (case, override_health) in rows {
        let mut sample = sampled(case, 1_770_000_000_000);
        if let Some(health) = override_health {
            sample.report.summary.health = health;
        }
        let pulse = project_pulse(&sample, &facts());
        assert_eq!(pulse.health, sample.report.summary.health, "{case:?}");
    }
}

/// An unknown count stays unknown and a `Some(0)` reading is not unknown — on the
/// type and on the wire — while a positive count and a missing platform version
/// ride exactly as the read left them.
#[test]
fn unknown_and_zero_and_positive_counts_stay_as_read() {
    let unread = project_pulse(&sampled(StatusCase::Unreachable, 7), &facts());
    assert_eq!(unread.approvals, None, "the plans were not read: never a 0");
    assert_eq!(
        unread.platform_version, None,
        "no stack read: never labelled"
    );
    let wire = serialized(&unread);
    assert_eq!(wire["approvals"], Value::Null, "{wire}");
    assert_eq!(wire["platformVersion"], Value::Null, "{wire}");

    let zero = project_pulse(&sampled(StatusCase::Healthy, 7), &facts());
    assert_eq!(zero.approvals, Some(0), "a zero is a reading, not unknown");
    let wire = serialized(&zero);
    assert_eq!(wire["approvals"], json!(0), "{wire}");

    // Scripted input, declared: the read's count overwritten with a positive one.
    let mut sample = sampled(StatusCase::Healthy, 7);
    sample.report.summary.approvals = Some(3);
    let positive = project_pulse(&sample, &facts());
    assert_eq!(positive.approvals, Some(3));
}

/// All eight reach variants ride whole: the pulse carries the report's own reach,
/// and inside an error variant none of [`UiError`]'s five fields is reconstructed,
/// stripped or re-worded. The synthetic reaches here are declared inputs.
#[test]
fn every_reach_variant_rides_whole() {
    let declaring = ui_error();
    let reaches: Vec<(String, ClusterReach)> = vec![
        ("reached".into(), ClusterReach::Reached),
        (
            "no_cluster not_provisioned".into(),
            ClusterReach::NoCluster {
                why: NoClusterWhy::NotProvisioned,
            },
        ),
        (
            "no_cluster not_cached".into(),
            ClusterReach::NoCluster {
                why: NoClusterWhy::NotCached,
            },
        ),
        ("not_bootstrapped".into(), ClusterReach::NotBootstrapped),
        (
            "store_refused".into(),
            ClusterReach::StoreRefused {
                error: declaring.clone(),
            },
        ),
        (
            "tool_missing".into(),
            ClusterReach::ToolMissing {
                error: declaring.clone(),
            },
        ),
        (
            "unreachable".into(),
            ClusterReach::Unreachable {
                error: declaring.clone(),
            },
        ),
        (
            "unauthorized".into(),
            ClusterReach::Unauthorized {
                error: declaring.clone(),
            },
        ),
        (
            "failed".into(),
            ClusterReach::Failed {
                error: declaring.clone(),
            },
        ),
    ];
    for (name, reach) in reaches {
        let sample = sample_with_reach(1_770_000_000_000, reach.clone());
        let pulse = project_pulse(&sample, &facts());
        assert_eq!(pulse.reach, Some(reach.clone()), "{name}");
        if let (
            Some(
                ClusterReach::StoreRefused { error }
                | ClusterReach::ToolMissing { error }
                | ClusterReach::Unreachable { error }
                | ClusterReach::Unauthorized { error }
                | ClusterReach::Failed { error },
            ),
            name,
        ) = (pulse.reach.clone(), name.as_str())
        {
            // Every field of the diagnostic, whole: code, message, help,
            // causes, fields — the value the reach itself came with.
            assert_eq!(error.code, declaring.code, "{name}");
            assert_eq!(error.message, declaring.message, "{name}");
            assert_eq!(error.help, declaring.help, "{name}");
            assert_eq!(error.causes, declaring.causes, "{name}");
            assert_eq!(error.fields, declaring.fields, "{name}");
        }
    }
}

/// The reach arms that carry nothing but their tag, on the wire: the frozen
/// `status` tag in Core's own snake_case, with the tagged shape the pulse has
/// always serialized — no flat kind string, no reshaped payload.
#[test]
fn tag_only_reaches_serialize_in_the_frozen_shape() {
    let rows: [(Value, ClusterReach); 4] = [
        (json!({"status": "reached"}), ClusterReach::Reached),
        (
            json!({"status": "no_cluster", "why": "not_provisioned"}),
            ClusterReach::NoCluster {
                why: NoClusterWhy::NotProvisioned,
            },
        ),
        (
            json!({"status": "no_cluster", "why": "not_cached"}),
            ClusterReach::NoCluster {
                why: NoClusterWhy::NotCached,
            },
        ),
        (
            json!({"status": "not_bootstrapped"}),
            ClusterReach::NotBootstrapped,
        ),
    ];
    for (expected, reach) in rows {
        let pulse = project_pulse(&sample_with_reach(1, reach), &facts());
        let wire = serialized(&pulse);
        assert_eq!(wire["reach"], expected, "{wire}");
    }
}

/// The reaches that carry a diagnostic, on the wire: the original tagged shape
/// with the whole [`ui_error`] object under the core's own payload key.
#[test]
fn error_reaches_serialize_the_whole_diagnostic() {
    let ui = ui_error();
    let rows: Vec<(&str, ClusterReach)> = vec![
        (
            "store_refused",
            ClusterReach::StoreRefused { error: ui.clone() },
        ),
        (
            "tool_missing",
            ClusterReach::ToolMissing { error: ui.clone() },
        ),
        (
            "unreachable",
            ClusterReach::Unreachable { error: ui.clone() },
        ),
        (
            "unauthorized",
            ClusterReach::Unauthorized { error: ui.clone() },
        ),
        ("failed", ClusterReach::Failed { error: ui.clone() }),
    ];
    for (status, reach) in rows {
        let pulse = project_pulse(&sample_with_reach(1, reach), &facts());
        let wire = serialized(&pulse);
        assert_eq!(
            wire["reach"],
            json!({"status": status, "error": ui_error_json()}),
            "{wire}"
        );
    }
}

/// Every sampled time the seam produced is the pulse's own non-null answer: `0`
/// and `u64::MAX` are legitimate exact instants, serialized as the same numbers
/// the clock gave — never null, never normalized.
#[test]
fn sampled_times_ride_exactly_even_the_extremes() {
    for checked_at in [0_u64, 1_770_000_000_000, u64::MAX] {
        let pulse = project_pulse(&sampled(StatusCase::Healthy, checked_at), &facts());
        assert_eq!(pulse.checked_at, Some(checked_at), "typed: {checked_at}");
        let wire = serialized(&pulse);
        assert_eq!(wire["checkedAt"], json!(checked_at), "{wire}");
    }
}

/// The four engine facts are carried exactly as given: no scheduling, label or
/// reason wording is invented, `None` stays null, `Some(0)` stays zero — even
/// when the caller's facts are artificially inconsistent with the sample, which
/// is the engine's consistency to keep, not the constructor's.
#[test]
fn engine_facts_are_carried_with_no_derivation() {
    // All None, disabled — despite a fully read, healthy sample.
    let quiet = EngineFacts {
        approvals_unknown_reason: None,
        last_contact: None,
        next_check: None,
        enabled: false,
    };
    let pulse = project_pulse(&sampled(StatusCase::Healthy, 42), &quiet);
    assert_eq!(pulse.approvals_unknown_reason, None);
    assert_eq!(pulse.last_contact, None);
    assert_eq!(pulse.next_check, None);
    assert!(!pulse.enabled);
    let wire = serialized(&pulse);
    assert_eq!(wire["approvalsUnknownReason"], Value::Null, "{wire}");
    assert_eq!(wire["lastContact"], Value::Null, "{wire}");
    assert_eq!(wire["nextCheck"], Value::Null, "{wire}");
    assert_eq!(wire["enabled"], json!(false), "{wire}");

    // The extremes and an invented-looking inconsistency, carried verbatim: a
    // last contact later than the sample's own instant is not corrected here.
    let wayward = EngineFacts {
        approvals_unknown_reason: Some("Checks unavailable \u{1f512}".into()),
        last_contact: Some(u64::MAX),
        next_check: Some(0),
        enabled: true,
    };
    let pulse = project_pulse(&sampled(StatusCase::Healthy, 42), &wayward);
    assert_eq!(
        pulse.approvals_unknown_reason,
        Some("Checks unavailable \u{1f512}".to_string())
    );
    assert_eq!(pulse.last_contact, Some(u64::MAX));
    assert_eq!(pulse.next_check, Some(0));
    let wire = serialized(&pulse);
    assert_eq!(wire["lastContact"], json!(u64::MAX), "{wire}");
    assert_eq!(wire["nextCheck"], json!(0), "{wire}");
    assert_eq!(
        wire["approvalsUnknownReason"],
        json!("Checks unavailable \u{1f512}"),
        "{wire}"
    );
}

/// The serialized pulse is the frozen contract, whole: exactly the ten camelCase
/// keys, `None` null and `Some` present, the reach in its original tagged shape —
/// and no new key of any later design (counts, gaps, freshness) ever appears.
#[test]
fn the_wire_keeps_the_frozen_ten_keys_and_the_null_contract() {
    let pulse = project_pulse(&sampled(StatusCase::Unreachable, 5), &facts());
    let wire = serialized(&pulse);
    let keys: BTreeSet<&str> = wire
        .as_object()
        .expect("a pulse serializes to an object")
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(keys, BTreeSet::from(PULSE_KEYS), "{wire}");
    // `None` values are present nulls, the sampled instant is present, the reach
    // is the core classification — not a kind word.
    assert_eq!(wire["target"], json!("fixture-prod"), "{wire}");
    assert_eq!(wire["health"], json!("failing"), "{wire}");
    assert_eq!(wire["approvals"], Value::Null, "{wire}");
    assert_eq!(
        wire["approvalsUnknownReason"],
        json!("the plans were never read"),
        "{wire}"
    );
    assert!(wire["reach"].get("status").is_some(), "{wire}");
    assert_eq!(wire["platformVersion"], Value::Null, "{wire}");
    assert_eq!(wire["checkedAt"], json!(5), "{wire}");
    assert_eq!(wire["lastContact"], json!(1_769_999_940_000_u64), "{wire}");
    assert_eq!(wire["nextCheck"], json!(1_770_000_030_000_u64), "{wire}");
    assert_eq!(wire["enabled"], json!(true), "{wire}");
}

/// The tests' pulse type stays the crate's frozen declaration: no mapping here
/// can silently substitute a different record that merely serializes alike.
#[test]
fn the_constructed_pulse_is_the_frozen_type() {
    let pulse: TargetPulse = project_pulse(&sampled(StatusCase::Healthy, 9), &facts());
    // Only the frozen type's own `Serialize` ran, in-process, end to end.
    let wire = serialized(&pulse);
    assert_eq!(keys_of(&wire).len(), 10, "{wire}");
}

fn keys_of(value: &Value) -> BTreeSet<&str> {
    value
        .as_object()
        .map(|object| object.keys().map(String::as_str).collect())
        .unwrap_or_default()
}
