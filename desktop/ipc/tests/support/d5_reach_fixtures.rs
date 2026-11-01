// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The owned-input reach pack (WI-689): the two genuine disk-backed cases the core's
//! `fixtures::report::reach` producers (WI-688) answer — the failed-open `status` read
//! of a configured but unprovisioned target, and the `target show` server-type
//! projection — through the desktop's real envelope constructor, with their paired
//! JSON/TS artifacts. Nothing here hand-builds a report, a reach or a SKU: the offline
//! `StatusReport` is the reader's own `Ok` answer, and the machine SKU is the typed
//! config fact the seed put on the target, carried out as the report's own
//! `server_type` field projection and serialized once, as the webview's mock backend
//! will serve them.
//!
//! Fixture-only, like every `fixtures` consumer: every path the reads touch is under
//! the producers' own scratch root ([`tempfile::TempDir`]) — no default HOME, config
//! root, user store, credentials, provider, kube cluster or tool is named, read or
//! launched, and the unprovisioned target refuses the access open before any kube is
//! built.

use std::collections::BTreeMap;

use apprafter_core::fixtures::report::{reach, FIXED_EPOCH_MS};
use apprafter_core::status::StatusReport;
use apprafter_desktop_ipc::LiveRead;
use serde::Serialize;

/// The pack both paired artifacts are cut from: the receipt time, the one failed-open
/// `status` read and the one `target show` server-type projection, each keyed by its
/// catalog id. Test-only — it exists to be serialized and checked, never an IPC type:
/// no production result signature changes. `server_type` is the pack's own map name,
/// serde-camelCase'd to `serverType` on the wire — the projection convention, not a
/// new production field.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct D5ReachFixtures {
    /// Every read envelope's receipt time: the fixtures' fixed epoch.
    pub at: u64,
    /// The one failed-open `status` read of the owned unprovisioned store.
    pub status: BTreeMap<String, LiveRead<StatusReport>>,
    /// The one `target show` case, projected to the report's own `server_type` field.
    pub server_type: BTreeMap<String, Option<String>>,
}

/// The paired TS literal's three exact parts: the double-quoted import the existing
/// resolver requires, the const's prefix, and its `satisfies` suffix. The tests cut the
/// embedded JSON back out with these — no generic cast, no parse-and-pray.
const TS_IMPORT_LINE: &str = "import type { D5ReachFixtures } from \"../D5ReachFixtures\";\n";
const TS_CONST_PREFIX: &str = "export const D5_REACH_FIXTURES = ";
const TS_CONST_SUFFIX: &str = " satisfies D5ReachFixtures;\n";

/// Builds the two-case pack at the fixtures' fixed epoch: the core's landed owned-input
/// producers, the real failed-open read through the desktop's real `from_status`
/// envelope constructor and the real `server_type` field projection — nothing is
/// unwrapped early, reclassified, normalized or overridden.
///
/// # Panics
///
/// Panics when a core producer fails: an unexpected producer error fails the build —
/// it is never silently serialized as a successful empty case. The envelope
/// constructor's `expect` is safe the same way: it errs only on a cancel, and a
/// fixture's fresh token never trips.
#[track_caller]
pub fn build_pack() -> D5ReachFixtures {
    let status_result = reach::status_open_not_provisioned();
    assert!(
        status_result.is_ok(),
        "status-open-not-provisioned: the core owned-input producer failed: {:?}",
        status_result.as_ref().err()
    );
    let envelope = LiveRead::from_status(status_result, FIXED_EPOCH_MS)
        .expect("a fixture envelope is never cancelled");

    let server_type = reach::target_show_server_type();
    assert!(
        server_type.is_ok(),
        "target-show-server-type: the core owned-input producer failed: {:?}",
        server_type.as_ref().err()
    );
    let server_type = server_type.expect("checked above");

    D5ReachFixtures {
        at: FIXED_EPOCH_MS,
        status: BTreeMap::from([("status-open-not-provisioned".to_string(), envelope)]),
        server_type: BTreeMap::from([("target-show-server-type".to_string(), server_type)]),
    }
}

/// The paired artifacts from ONE serialized [`serde_json::Value`]: `(json, ts)`. The
/// pack becomes a `Value` once, `body` is that value's pretty text, and both artifacts
/// are cut from that one body — `json` is `body` plus the JSON artifact's own
/// terminating newline, `ts` is the TypeScript literal embedding `body` itself, so the
/// newline stays outside the literal and `satisfies` attaches to the value (a newline
/// before the operator is a TypeScript syntax error). Never a parse, a cast, or a
/// second authoring of the facts.
pub fn paired_artifacts() -> (String, String) {
    let value = serde_json::to_value(build_pack()).expect("the pack serializes");
    let body = serde_json::to_string_pretty(&value).expect("the wire value prints");
    let json = format!("{body}\n");
    let ts = format!("{TS_IMPORT_LINE}{TS_CONST_PREFIX}{body}{TS_CONST_SUFFIX}");
    (json, ts)
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::*;
    use apprafter_core::cluster::{ClusterReach, NoClusterWhy};
    use apprafter_core::status::{Health, Section};

    /// The catalog: exactly the two owned-input contract ids, the read envelope stamped
    /// with the fixed epoch. No generated file is counted here — the outputs' exact
    /// closure is the preview's and the parent's business.
    #[test]
    fn catalog_holds_exactly_the_two_owned_cases() {
        let pack = build_pack();
        assert_eq!(pack.at, FIXED_EPOCH_MS);
        assert_eq!(pack.status.len(), 1);
        assert_eq!(pack.server_type.len(), 1);
        assert_eq!(
            pack.status.keys().map(String::as_str).collect::<Vec<_>>(),
            ["status-open-not-provisioned"]
        );
        assert_eq!(
            pack.server_type
                .keys()
                .map(String::as_str)
                .collect::<Vec<_>>(),
            ["target-show-server-type"]
        );
        for at in pack.status.values().map(|envelope| envelope.at) {
            assert_eq!(at, FIXED_EPOCH_MS);
        }
    }

    /// The cases carry the readers' own answers: the failed-open read is the honest
    /// offline report — the exact reach tag, every cluster section `NotChecked`, no
    /// backups, the unknown-everything summary — and the shown machine SKU is the
    /// typed config fact the projection carried out. Inspected as fields and tags
    /// only, no Core rule re-derived here.
    #[test]
    fn the_cases_carry_the_readers_own_semantics() {
        let pack = build_pack();

        let report = pack.status["status-open-not-provisioned"]
            .report
            .as_ref()
            .expect("a failed-open read carries its report");
        assert!(matches!(
            report.reach,
            ClusterReach::NoCluster {
                why: NoClusterWhy::NotProvisioned
            }
        ));
        assert!(matches!(report.platform, Section::NotChecked));
        assert!(matches!(report.apps, Section::NotChecked));
        assert!(matches!(report.plans, Section::NotChecked));
        assert!(report.backups.is_none());
        assert_eq!(report.summary.health, Health::Unknown);

        assert_eq!(
            pack.server_type["target-show-server-type"].as_deref(),
            Some("cx22"),
            "the projection is the report's own server_type field"
        );
    }

    /// Reader-to-wire equality: a pack entry is the constructor's own output or the
    /// field's own projection, serialized — here proved entry-for-entry against fresh
    /// producer calls, so the wire can never drift from the reader.
    #[test]
    fn pack_entries_equal_fresh_constructor_outputs() {
        let pack = build_pack();

        let fresh_status =
            LiveRead::from_status(reach::status_open_not_provisioned(), FIXED_EPOCH_MS)
                .expect("a fixture envelope is never cancelled");
        assert_eq!(pack.status["status-open-not-provisioned"], fresh_status);

        let fresh_server_type =
            reach::target_show_server_type().expect("the core owned-input producer");
        assert_eq!(
            pack.server_type["target-show-server-type"],
            fresh_server_type
        );
    }

    /// The wire names the camelCase projection: the pack's `server_type` map
    /// serializes as `serverType` — the serde convention every DTO here follows — and
    /// no snake_case key leaks onto the wire.
    #[test]
    fn the_wire_names_the_camel_case_projection() {
        let (json, _) = paired_artifacts();
        let parsed: Value = serde_json::from_str(&json).expect("the JSON artifact parses");
        assert!(
            parsed.get("serverType").is_some(),
            "the wire key is the camelCase serverType: {json}"
        );
        assert!(
            parsed.get("server_type").is_none(),
            "no snake_case key on the wire: {json}"
        );
    }

    /// The paired artifacts: ONE pretty body cut twice — the TS literal embeds the very
    /// JSON wire value, and two independent builds agree byte for byte.
    #[test]
    fn paired_json_and_typescript_are_identical_and_byte_stable() {
        let (json, ts) = paired_artifacts();
        assert!(
            json.ends_with('\n'),
            "the JSON artifact is newline-terminated"
        );
        let parsed: Value = serde_json::from_str(&json).expect("the JSON artifact parses");
        assert_eq!(
            parsed,
            serde_json::to_value(build_pack()).expect("the pack serializes")
        );

        let body = ts
            .strip_prefix(TS_IMPORT_LINE)
            .expect("the TS import line, double-quoted");
        let body = body
            .strip_prefix(TS_CONST_PREFIX)
            .expect("the TS const prefix");
        let body = body
            .strip_suffix(TS_CONST_SUFFIX)
            .expect("the TS const suffix");
        let json_body = json
            .strip_suffix('\n')
            .expect("the JSON artifact's one terminating newline");
        assert_eq!(
            body, json_body,
            "the TS literal embeds the very pretty body; the artifact newline is outside it"
        );
        let from_ts: Value = serde_json::from_str(body).expect("the embedded JSON parses");
        assert_eq!(from_ts, parsed);

        let (json_again, ts_again) = paired_artifacts();
        assert_eq!(json, json_again, "the JSON artifact is byte-stable");
        assert_eq!(ts, ts_again, "the TS artifact is byte-stable");
    }

    /// The TS literal's boundary: `satisfies` attaches to the value with no newline in
    /// between — a newline before the operator ends the statement and TypeScript refuses
    /// the keyword; the JSON artifact's own terminator stays outside the literal.
    #[test]
    fn typescript_literal_keeps_satisfies_attached_to_the_value() {
        let (_, ts) = paired_artifacts();
        assert!(
            ts.ends_with("} satisfies D5ReachFixtures;\n"),
            "`satisfies` must attach to the value; the literal's last line: {:?}",
            ts.lines().last().expect("the artifact ends with a newline")
        );
        assert!(
            ts.starts_with(TS_IMPORT_LINE),
            "the import is the double-quoted relative one: {TS_IMPORT_LINE:?}"
        );
    }
}
