// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The D.5 UI fixture pack (B76, WI-663): sixteen named answers at the core fixtures'
//! fixed epoch, every one produced by the core's own `fixtures::report` producers and
//! wrapped in the desktop's real envelope constructors. Nothing here hand-builds a
//! report, a health verdict or a reach — the pack is the core's typed answers, serialized
//! once, as the webview's mock backend will serve them.
//!
//! Fixture-only, like every `fixtures` consumer: no clock, file, environment, process,
//! provider, store or cluster is touched. The one deliberate non-read case —
//! `top-store-refused` — is an envelope-only projection of a synthetic `AgeKeyMissing`
//! path string through [`LiveRead::from_top`]: nothing reads, creates or checks it.

use std::collections::BTreeMap;

use apprafter_core::error::CoreError;
use apprafter_core::fixtures::report::{
    self, NodeCase, PlatformCase, StatusCase, TopCase, FIXED_EPOCH_MS,
};
use apprafter_core::node::NodeStatus;
use apprafter_core::op::Outcome;
use apprafter_core::platform::PlatformReport;
use apprafter_core::status::StatusReport;
use apprafter_core::top::TopRead;
use apprafter_desktop_ipc::LiveRead;
use serde::Serialize;

/// The pack both paired artifacts are cut from: the receipt time and the four read
/// families, each entry keyed by its catalog id. Test-only — it exists to be serialized
/// and checked, never an IPC type: no production result signature changes.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct D5FixturePack {
    /// Every read envelope's receipt time: the fixtures' fixed epoch.
    pub at: u64,
    /// The five `status` reads.
    pub status: BTreeMap<String, LiveRead<StatusReport>>,
    /// The five `top` reads, the store refusal included.
    pub top: BTreeMap<String, LiveRead<TopRead>>,
    /// The two `platform status` reads.
    pub platform: BTreeMap<String, LiveRead<PlatformReport>>,
    /// The four `node status` answers, in the node lifecycle's own envelope.
    pub node: BTreeMap<String, Outcome<NodeStatus>>,
}

/// The synthetic path string the store-refusal envelope names: scenario data the core's
/// own error carries — nothing reads, creates or checks it.
const REFUSED_STORE_PATH: &str = "fixture-store/age.key";

/// The paired TS literal's three exact parts: the double-quoted import the existing
/// resolver requires, the const's prefix, and its `satisfies` suffix. The tests cut the
/// embedded JSON back out with these — no generic cast, no parse-and-pray.
const TS_IMPORT_LINE: &str = "import type { D5FixturePack } from \"../D5FixturePack\";\n";
const TS_CONST_PREFIX: &str = "export const D5_FIXTURES = ";
const TS_CONST_SUFFIX: &str = " satisfies D5FixturePack;\n";

/// Builds the sixteen-case pack at the fixtures' fixed epoch: the core's fifteen committed
/// producers through the desktop's real envelope constructors, plus the one deliberate
/// envelope-only store refusal. Every core result goes into the real `from_*` constructor
/// unchanged — nothing is unwrapped early, reclassified or overridden.
///
/// # Panics
///
/// Panics when a core fixture producer fails: an unexpected producer error fails the
/// build — it is never silently serialized as a successful empty case. The envelope
/// constructors' `expect` is safe the same way: they err only on a cancel, and a
/// fixture's fresh token never trips.
#[track_caller]
pub fn build_pack() -> D5FixturePack {
    let now = report::fixed_now();

    let status: BTreeMap<String, LiveRead<StatusReport>> = [
        (StatusCase::Healthy, "status-healthy"),
        (StatusCase::UpgradeAvailable, "status-upgrade-available"),
        (StatusCase::PlatformForbidden, "status-platform-forbidden"),
        (StatusCase::Unreachable, "status-unreachable"),
        (StatusCase::BackupsFailing, "status-backups-failing"),
    ]
    .into_iter()
    .map(|(case, name)| {
        let result = report::status(case, now);
        assert!(
            result.is_ok(),
            "{name}: the core fixture producer failed: {:?}",
            result.as_ref().err()
        );
        let envelope = LiveRead::from_status(result, FIXED_EPOCH_MS)
            .expect("a fixture envelope is never cancelled");
        (name.to_string(), envelope)
    })
    .collect();

    let top: BTreeMap<String, LiveRead<TopRead>> = [
        (TopCase::MeasuredWithOther, "top-measured-with-other"),
        (TopCase::UnmeasuredWithOther, "top-unmeasured-with-other"),
        (TopCase::NoNodes, "top-no-nodes"),
        (TopCase::NoNodeList, "top-no-node-list"),
    ]
    .into_iter()
    .map(|(case, name)| {
        let result = report::top(case);
        assert!(
            result.is_ok(),
            "{name}: the core fixture producer failed: {:?}",
            result.as_ref().err()
        );
        let envelope = LiveRead::from_top(result, FIXED_EPOCH_MS)
            .expect("a fixture envelope is never cancelled");
        (name.to_string(), envelope)
    })
    // The sixteenth case, deliberately envelope-only: the core's `AgeKeyMissing` naming a
    // synthetic path string, projected by the real constructor — `from_top` maps the
    // secrets code to `StoreRefused` and carries no report. No file is read.
    .chain(std::iter::once((
        "top-store-refused".to_string(),
        LiveRead::from_top(
            Err(CoreError::AgeKeyMissing {
                path: REFUSED_STORE_PATH.to_string(),
            }),
            FIXED_EPOCH_MS,
        )
        .expect("a fixture envelope is never cancelled"),
    )))
    .collect();

    let platform: BTreeMap<String, LiveRead<PlatformReport>> = [
        (PlatformCase::Stack, "platform-stack"),
        (PlatformCase::NoStack, "platform-no-stack"),
    ]
    .into_iter()
    .map(|(case, name)| {
        let result = report::platform(case, now);
        assert!(
            result.is_ok(),
            "{name}: the core fixture producer failed: {:?}",
            result.as_ref().err()
        );
        let envelope = LiveRead::from_platform(result, FIXED_EPOCH_MS)
            .expect("a fixture envelope is never cancelled");
        (name.to_string(), envelope)
    })
    .collect();

    let node: BTreeMap<String, Outcome<NodeStatus>> = [
        (NodeCase::ActiveFull, "node-active-full"),
        (
            NodeCase::ApiActiveSshUnavailable,
            "node-api-active-ssh-unavailable",
        ),
        (
            NodeCase::KubeUnavailableSshActive,
            "node-kube-unavailable-ssh-active",
        ),
    ]
    .into_iter()
    .map(|(case, name)| {
        let outcome = Outcome::Completed {
            result: report::node(case).expect("the core fixture node read"),
        };
        (name.to_string(), outcome)
    })
    .chain(std::iter::once((
        "node-no-address".to_string(),
        Outcome::Completed {
            result: report::node_no_address(7),
        },
    )))
    .collect();

    D5FixturePack {
        at: FIXED_EPOCH_MS,
        status,
        top,
        platform,
        node,
    }
}

/// The paired artifacts from ONE serialized [`serde_json::Value`]: `(json, ts)`. The pack
/// becomes a `Value` once, `body` is that value's pretty text, and both artifacts are cut
/// from that one body — `json` is `body` plus the JSON artifact's own terminating newline,
/// `ts` is the TypeScript literal embedding `body` itself, so the newline stays outside
/// the literal and `satisfies` attaches to the value (a newline before the operator is a
/// TypeScript syntax error). Never a parse, a cast, or a second authoring of the facts.
pub fn paired_artifacts() -> (String, String) {
    let value = serde_json::to_value(build_pack()).expect("the pack serializes");
    let body = serde_json::to_string_pretty(&value).expect("the wire value prints");
    let json = format!("{body}\n");
    let ts = format!("{TS_IMPORT_LINE}{TS_CONST_PREFIX}{body}{TS_CONST_SUFFIX}");
    (json, ts)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use serde_json::{json, Value};

    use super::*;
    use apprafter_core::cluster::{ClusterReach, NoClusterWhy};
    use apprafter_core::fixtures::platform::NEWER;
    use apprafter_core::node::{ApiUnread, Field, SshUnread, SwapProvisionState};
    use apprafter_core::status::{BackupHealth, Health, Section};
    use apprafter_core::top::Bucket;

    /// The catalog: exactly the sixteen contract ids in the four families (5/5/2/4), every
    /// read envelope stamped with the fixed epoch. No generated file is counted here — the
    /// outputs' exact closure is the preview's and the parent's business.
    #[test]
    fn pack_catalog_and_receipt_time_are_fixed() {
        let pack = build_pack();
        assert_eq!(pack.at, FIXED_EPOCH_MS);
        assert_eq!(pack.status.len(), 5);
        assert_eq!(pack.top.len(), 5);
        assert_eq!(pack.platform.len(), 2);
        assert_eq!(pack.node.len(), 4);
        assert_eq!(
            pack.status
                .keys()
                .map(String::as_str)
                .collect::<BTreeSet<_>>(),
            BTreeSet::from([
                "status-healthy",
                "status-upgrade-available",
                "status-platform-forbidden",
                "status-unreachable",
                "status-backups-failing",
            ])
        );
        assert_eq!(
            pack.top.keys().map(String::as_str).collect::<BTreeSet<_>>(),
            BTreeSet::from([
                "top-measured-with-other",
                "top-unmeasured-with-other",
                "top-no-nodes",
                "top-no-node-list",
                "top-store-refused",
            ])
        );
        assert_eq!(
            pack.platform
                .keys()
                .map(String::as_str)
                .collect::<BTreeSet<_>>(),
            BTreeSet::from(["platform-stack", "platform-no-stack"])
        );
        assert_eq!(
            pack.node
                .keys()
                .map(String::as_str)
                .collect::<BTreeSet<_>>(),
            BTreeSet::from([
                "node-active-full",
                "node-api-active-ssh-unavailable",
                "node-kube-unavailable-ssh-active",
                "node-no-address",
            ])
        );
        for at in pack
            .status
            .values()
            .map(|envelope| envelope.at)
            .chain(pack.top.values().map(|envelope| envelope.at))
            .chain(pack.platform.values().map(|envelope| envelope.at))
        {
            assert_eq!(at, FIXED_EPOCH_MS);
        }
    }

    /// The five statuses carry the core's own verdicts and sections: an available newer
    /// release alone is still `Ok`; a first 403 is that section's `NotRead` with the reach
    /// still `Reached` and the rest read; a dead first read leaves the counts unknown; a
    /// failing enabled backup outranks everything as `Failing`.
    #[test]
    fn status_cases_preserve_core_verdicts_and_sections() {
        let pack = build_pack();

        let healthy = pack.status["status-healthy"]
            .report
            .as_ref()
            .expect("a reached read carries its report");
        assert!(matches!(healthy.reach, ClusterReach::Reached));
        assert_eq!(healthy.summary.health, Health::Ok);
        assert_eq!(healthy.summary.upgrade_available, None);
        assert_eq!(healthy.summary.problem_apps, Some(0));
        assert_eq!(healthy.summary.approvals, Some(0));

        let upgrade = pack.status["status-upgrade-available"]
            .report
            .as_ref()
            .expect("a reached read carries its report");
        assert_eq!(upgrade.summary.health, Health::Ok);
        assert_eq!(upgrade.summary.upgrade_available.as_deref(), Some(NEWER));

        let forbidden = pack.status["status-platform-forbidden"]
            .report
            .as_ref()
            .expect("a reached read carries its report");
        assert!(
            matches!(forbidden.reach, ClusterReach::Reached),
            "the 403 is the section's, never the reach's"
        );
        assert!(matches!(forbidden.platform, Section::NotRead { .. }));
        assert!(matches!(forbidden.apps, Section::Read { .. }));
        assert!(matches!(forbidden.plans, Section::Read { .. }));

        let unreachable = pack.status["status-unreachable"]
            .report
            .as_ref()
            .expect("the status producer answers even an unreachable cluster");
        assert!(matches!(
            unreachable.reach,
            ClusterReach::Unreachable { .. }
        ));
        assert!(
            matches!(unreachable.platform, Section::NotRead { .. }),
            "the platform section was attempted, not skipped"
        );
        assert!(matches!(unreachable.apps, Section::NotChecked));
        assert!(matches!(unreachable.plans, Section::NotChecked));
        assert_eq!(unreachable.summary.problem_apps, None);
        assert_eq!(unreachable.summary.approvals, None);
        assert_eq!(unreachable.summary.health, Health::Failing);

        let failing = pack.status["status-backups-failing"]
            .report
            .as_ref()
            .expect("a reached read carries its report");
        assert_eq!(failing.summary.health, Health::Failing);
        let backups = failing.backups.as_ref().expect("a read stack has backups");
        assert!(backups.enabled);
        assert!(matches!(backups.health, Some(BackupHealth::Failing { .. })));
    }

    /// The tops keep the core's own facts: the measured line's fresh computed numbers, the
    /// unmeasured line's present nulls (never 0), the four buckets with `Other` among
    /// them, the two distinct no-answer outcomes both `Reached`, and the store refusal as
    /// an envelope-only answer whose `report` key is present and null.
    #[test]
    fn top_cases_keep_other_unknowns_and_absence_outcomes() {
        let pack = build_pack();

        let measured = pack.top["top-measured-with-other"]
            .report
            .as_ref()
            .expect("a reached read carries its outcome");
        let TopRead::Report { report } = measured else {
            panic!("expected a report, got {measured:?}")
        };
        assert_eq!(report.nodes[0].cpu.in_use, Some(413));
        assert_eq!(report.nodes[0].cpu.requested, 425);
        let wire = serde_json::to_value(report.as_ref()).expect("the report serializes");
        let cpu = &wire["nodes"][0]["cpu"];
        for key in [
            "capacity",
            "allocatable",
            "requested",
            "inUse",
            "schedulable",
            "free",
        ] {
            assert!(cpu.get(key).is_some(), "the wire line carries {key}");
        }
        assert_eq!(cpu["requested"], json!(425));
        assert_eq!(cpu["inUse"], json!(413));
        assert_eq!(cpu["schedulable"], json!(1900 - 425));
        assert_eq!(cpu["free"], json!(1900 - 413));
        let buckets: Vec<Bucket> = report.buckets.iter().map(|b| b.bucket).collect();
        assert_eq!(
            buckets,
            [
                Bucket::Platform,
                Bucket::Integrated,
                Bucket::Applications,
                Bucket::Other,
            ]
        );

        let unmeasured = pack.top["top-unmeasured-with-other"]
            .report
            .as_ref()
            .expect("a reached read carries its outcome");
        let TopRead::Report { report } = unmeasured else {
            panic!("expected a report, got {unmeasured:?}")
        };
        assert_eq!(report.nodes[0].cpu.in_use, None);
        let wire = serde_json::to_value(report.as_ref()).expect("the report serializes");
        let cpu = &wire["nodes"][0]["cpu"];
        assert_eq!(
            cpu.get("inUse"),
            Some(&Value::Null),
            "present and null, never missing, never 0"
        );
        assert_eq!(cpu.get("free"), Some(&Value::Null));
        let other = report
            .buckets
            .iter()
            .find(|b| b.bucket == Bucket::Other)
            .expect("all four buckets are always reported");
        assert_eq!(other.totals.pods, 1);
        assert_eq!(other.totals.cpu_use, None);

        let no_nodes = pack.top["top-no-nodes"]
            .report
            .as_ref()
            .expect("the cluster answered");
        assert_eq!(*no_nodes, TopRead::NoNodes);
        assert_eq!(pack.top["top-no-nodes"].reach, ClusterReach::Reached);
        let no_list = pack.top["top-no-node-list"]
            .report
            .as_ref()
            .expect("the cluster answered");
        assert_eq!(*no_list, TopRead::NoNodeList);
        assert_eq!(pack.top["top-no-node-list"].reach, ClusterReach::Reached);

        let refused = &pack.top["top-store-refused"];
        assert!(
            refused.report.is_none(),
            "an envelope-only refusal fabricates no report: {refused:?}"
        );
        let ClusterReach::StoreRefused { error } = &refused.reach else {
            panic!("expected store refused, got {:?}", refused.reach)
        };
        assert_eq!(
            error.code.as_deref(),
            Some("apprafter::secrets::age_key_missing")
        );
        assert!(
            error.message.contains(REFUSED_STORE_PATH),
            "the synthetic path flows through the core's own projection: {error:?}"
        );
        let wire = serde_json::to_value(refused).expect("the envelope serializes");
        assert_eq!(
            wire.get("report"),
            Some(&Value::Null),
            "the report key is present and null, not missing"
        );
        assert_eq!(wire["at"], json!(FIXED_EPOCH_MS));
    }

    /// The platform reads keep the report either way: a stack present with its own facts,
    /// an absent stack `NotBootstrapped` with the report object still carried and `stack`
    /// present-null on the wire — checked by key, not by a blind `is_null`.
    #[test]
    fn platform_cases_keep_report_and_null_stack() {
        let pack = build_pack();

        assert_eq!(pack.platform["platform-stack"].reach, ClusterReach::Reached);
        let stack = pack.platform["platform-stack"]
            .report
            .as_ref()
            .expect("a reached read carries its report");
        let detail = stack.stack.as_ref().expect("the fixture stack");
        assert_eq!(detail.tier, Some(1));
        assert_eq!(detail.channel.as_deref(), Some("stable"));
        assert_eq!(detail.auto_upgrade, Some(false));

        let none = &pack.platform["platform-no-stack"];
        assert_eq!(none.reach, ClusterReach::NotBootstrapped);
        let report = none
            .report
            .as_ref()
            .expect("the envelope carries the report object");
        assert!(
            report.stack.is_none(),
            "an absent stack is None, never an error"
        );
        let wire = serde_json::to_value(none).expect("the envelope serializes");
        let report = wire.get("report").expect("the report key is present");
        assert!(report.is_object());
        assert_eq!(
            report.get("stack"),
            Some(&Value::Null),
            "present and null, not a missing key"
        );
    }

    /// The node answers keep the API's and SSH's facts independent: the full read with its
    /// sized active swap; the API-positive node with no SSH session still `Active`
    /// sizeless with the SSH reason retained; the shell's 4G standing without the
    /// cluster; and the provider's bare no-address literal.
    #[test]
    fn node_outcomes_keep_independent_api_and_ssh_facts() {
        let pack = build_pack();

        let Outcome::Completed { result } = &pack.node["node-active-full"] else {
            panic!(
                "expected a completed node read, got {:?}",
                pack.node["node-active-full"]
            )
        };
        let NodeStatus::Read { report } = result else {
            panic!("expected a read node, got {result:?}")
        };
        assert!(report.api_unread.is_none());
        assert!(report.ssh_unread.is_none());
        assert_eq!(
            report.swap.state,
            SwapProvisionState::Active {
                size: Some("4G".to_string())
            }
        );
        assert!(report.swap.ssh_available);

        let Outcome::Completed {
            result: NodeStatus::Read { report },
        } = &pack.node["node-api-active-ssh-unavailable"]
        else {
            panic!(
                "expected a read node, got {:?}",
                pack.node["node-api-active-ssh-unavailable"]
            )
        };
        assert!(
            report.api_unread.is_none(),
            "the API answered the node list"
        );
        assert_eq!(
            report.swap.state,
            SwapProvisionState::Active { size: None },
            "the API's positive capacity is the evidence; no size is invented"
        );
        assert!(!report.swap.ssh_available);
        assert_eq!(
            report.swap.swapon,
            Field::Unknown,
            "the SSH fields are unknown, never invented"
        );
        let Some(SshUnread::Unreachable { line }) = report.ssh_unread.as_ref() else {
            panic!(
                "expected the retained SSH reason, got {:?}",
                report.ssh_unread
            )
        };
        assert!(line.contains("Connection refused"), "{line}");
        let wire = serde_json::to_value(report.as_ref()).expect("the report serializes");
        assert_eq!(
            wire["swap"]["state"].get("size"),
            Some(&Value::Null),
            "present and null on the wire"
        );

        let Outcome::Completed {
            result: NodeStatus::Read { report },
        } = &pack.node["node-kube-unavailable-ssh-active"]
        else {
            panic!(
                "expected a read node, got {:?}",
                pack.node["node-kube-unavailable-ssh-active"]
            )
        };
        assert_eq!(
            report.api_unread,
            Some(ApiUnread::NotReached {
                reach: ClusterReach::NoCluster {
                    why: NoClusterWhy::NotCached,
                },
            })
        );
        assert_eq!(report.swap.swap_capacity, Field::Unknown);
        assert_eq!(
            report.swap.state,
            SwapProvisionState::Active {
                size: Some("4G".to_string())
            },
            "the shell's known measurement stands without the cluster"
        );
        assert!(report.swap.ssh_available);
        assert!(report.ssh_unread.is_none());

        assert_eq!(
            pack.node["node-no-address"],
            Outcome::Completed {
                result: NodeStatus::NoAddress { server_id: 7 },
            },
            "the provider's bare literal: no report, no invented connection"
        );
        let wire = serde_json::to_value(&pack.node["node-no-address"]).expect("serializes");
        assert_eq!(
            wire["result"],
            json!({"status": "no_address", "serverId": 7})
        );
    }

    /// The pair is one truth twice: the TS literal embeds the very pretty body, the JSON
    /// artifact's newline sits outside the literal, both parse back to exactly the pack's
    /// own wire value, and two independent builds agree byte for byte.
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
            ts.ends_with("} satisfies D5FixturePack;\n"),
            "`satisfies` must attach to the value; the literal's last line: {:?}",
            ts.lines().last().expect("the artifact ends with a newline")
        );
    }
}
