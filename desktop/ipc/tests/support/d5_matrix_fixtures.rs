// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The strict Core read-screen matrix pack (WI-685): the twenty-two typed matrix cases
//! (WI-683) — one `status`, three `top` and eighteen `node status` — every one produced
//! by the core's own `fixtures::report::matrix` producers and wrapped in the desktop's
//! real envelope constructors, with their paired JSON/TS artifacts. Nothing here
//! hand-builds a report, a reach or a refusal: the pressure bool, the six serialized
//! line fields, the swap verdicts and the typed SSH refusal payloads are the readers'
//! own answers, serialized once, as the webview's mock backend will serve them.
//!
//! Fixture-only, like every `fixtures` consumer: no clock, file, environment, process,
//! provider, store, key or cluster is touched. The nine SSH refusals are the core's
//! typed injected-refusal propagation — scenario data, never a live probe.

use std::collections::BTreeMap;

use apprafter_core::fixtures::report::matrix::{MatrixNodeCase, MatrixStatusCase, MatrixTopCase};
use apprafter_core::fixtures::report::{self, matrix, FIXED_EPOCH_MS};
use apprafter_core::node::NodeStatus;
use apprafter_core::op::Outcome;
use apprafter_core::status::StatusReport;
use apprafter_core::top::TopRead;
use apprafter_desktop_ipc::LiveRead;
use serde::Serialize;

/// The pack both paired artifacts are cut from: the receipt time and the three matrix
/// families, each entry keyed by its catalog id. Test-only — it exists to be serialized
/// and checked, never an IPC type: no production result signature changes.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct D5MatrixFixtures {
    /// Every read envelope's receipt time: the fixtures' fixed epoch.
    pub at: u64,
    /// The one measured-pressure `status` read.
    pub status: BTreeMap<String, LiveRead<StatusReport>>,
    /// The three `top` edge reads.
    pub top: BTreeMap<String, LiveRead<TopRead>>,
    /// The eighteen `node status` answers, in the node lifecycle's own envelope.
    pub node: BTreeMap<String, Outcome<NodeStatus>>,
}

/// The paired TS literal's three exact parts: the double-quoted import the existing
/// resolver requires, the const's prefix, and its `satisfies` suffix. The tests cut the
/// embedded JSON back out with these — no generic cast, no parse-and-pray.
const TS_IMPORT_LINE: &str = "import type { D5MatrixFixtures } from \"../D5MatrixFixtures\";\n";
const TS_CONST_PREFIX: &str = "export const D5_MATRIX_FIXTURES = ";
const TS_CONST_SUFFIX: &str = " satisfies D5MatrixFixtures;\n";

/// Builds the twenty-two-case pack at the fixtures' fixed epoch: the core's landed
/// matrix producers through the desktop's real envelope constructors. Every core result
/// goes into the real `from_*` constructor (or the node lifecycle's canonical
/// `Outcome::Completed`) unchanged — nothing is unwrapped early, reclassified or
/// overridden.
///
/// # Panics
///
/// Panics when a core matrix producer fails: an unexpected producer error fails the
/// build — it is never silently serialized as a successful empty case. The envelope
/// constructors' `expect` is safe the same way: they err only on a cancel, and a
/// fixture's fresh token never trips.
#[track_caller]
pub fn build_pack() -> D5MatrixFixtures {
    let now = report::fixed_now();

    let status: BTreeMap<String, LiveRead<StatusReport>> =
        [(MatrixStatusCase::DiskPressure, "status-disk-pressure")]
            .into_iter()
            .map(|(case, name)| {
                let result = matrix::status(case, now);
                assert!(
                    result.is_ok(),
                    "{name}: the core matrix producer failed: {:?}",
                    result.as_ref().err()
                );
                let envelope = LiveRead::from_status(result, FIXED_EPOCH_MS)
                    .expect("a fixture envelope is never cancelled");
                (name.to_string(), envelope)
            })
            .collect();

    let top: BTreeMap<String, LiveRead<TopRead>> = [
        (
            MatrixTopCase::MultiNodeSecondUnmeasured,
            "top-multi-node-second-unmeasured",
        ),
        (
            MatrixTopCase::MetricsNameMismatch,
            "top-metrics-name-mismatch",
        ),
        (MatrixTopCase::ZeroCapacity, "top-zero-capacity"),
    ]
    .into_iter()
    .map(|(case, name)| {
        let result = matrix::top(case);
        assert!(
            result.is_ok(),
            "{name}: the core matrix producer failed: {:?}",
            result.as_ref().err()
        );
        let envelope = LiveRead::from_top(result, FIXED_EPOCH_MS)
            .expect("a fixture envelope is never cancelled");
        (name.to_string(), envelope)
    })
    .collect();

    let node: BTreeMap<String, Outcome<NodeStatus>> = [
        (MatrixNodeCase::NameOther, "node-name-other"),
        (MatrixNodeCase::ConfigUnread, "node-config-unread"),
        (MatrixNodeCase::SwapSkippedByEnv, "node-swap-skipped-by-env"),
        (MatrixNodeCase::SwapIneligible, "node-swap-ineligible"),
        (
            MatrixNodeCase::SwapEligibleNotApplied,
            "node-swap-eligible-not-applied",
        ),
        (
            MatrixNodeCase::SwapProvisionFailed,
            "node-swap-provision-failed",
        ),
        (MatrixNodeCase::SwapOrphan, "node-swap-orphan"),
        (MatrixNodeCase::SwapUnknown, "node-swap-unknown"),
        (MatrixNodeCase::SshToolMissing, "node-ssh-tool-missing"),
        (MatrixNodeCase::SshKeyMissing, "node-ssh-key-missing"),
        (
            MatrixNodeCase::SshKeyNeedsPassphrase,
            "node-ssh-key-needs-passphrase",
        ),
        (MatrixNodeCase::SshKeyRefused, "node-ssh-key-refused"),
        (MatrixNodeCase::SshHostUnknown, "node-ssh-host-unknown"),
        (
            MatrixNodeCase::SshHostKeyChanged,
            "node-ssh-host-key-changed",
        ),
        (MatrixNodeCase::SshUnreachable, "node-ssh-unreachable"),
        (MatrixNodeCase::SshNoAnswer, "node-ssh-no-answer"),
        (MatrixNodeCase::SshFailed, "node-ssh-failed"),
        (
            MatrixNodeCase::ApiForbiddenSshActive,
            "node-api-forbidden-ssh-active",
        ),
    ]
    .into_iter()
    .map(|(case, name)| {
        let outcome = Outcome::Completed {
            result: matrix::node(case).expect("the core matrix node read"),
        };
        (name.to_string(), outcome)
    })
    .collect();

    D5MatrixFixtures {
        at: FIXED_EPOCH_MS,
        status,
        top,
        node,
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
    use std::collections::BTreeSet;

    use serde_json::Value;

    use super::*;
    use apprafter_core::cluster::ClusterReach;
    use apprafter_core::node::{ApiUnread, SshUnread, SwapProvisionState};

    /// The report of a node family entry: `Outcome::Completed` around a real read.
    fn node_report<'a>(
        pack: &'a D5MatrixFixtures,
        id: &str,
    ) -> &'a apprafter_core::node::NodeStatusReport {
        match &pack.node[id] {
            Outcome::Completed {
                result: NodeStatus::Read { report },
            } => report,
            other => panic!("{id}: not a completed node read: {other:?}"),
        }
    }

    /// The catalog: exactly the twenty-two matrix contract ids in the three families
    /// (1/3/18), every read envelope stamped with the fixed epoch, every key the closed
    /// 1:1 kebab image of its core `Matrix*Case` variant. No generated file is counted
    /// here — the outputs' exact closure is the preview's and the parent's business.
    #[test]
    fn catalog_holds_exactly_the_twenty_two_matrix_cases() {
        let pack = build_pack();
        assert_eq!(pack.at, FIXED_EPOCH_MS);
        assert_eq!(pack.status.len(), 1);
        assert_eq!(pack.top.len(), 3);
        assert_eq!(pack.node.len(), 18);
        assert_eq!(
            pack.status
                .keys()
                .map(String::as_str)
                .collect::<BTreeSet<_>>(),
            BTreeSet::from(["status-disk-pressure"])
        );
        assert_eq!(
            pack.top.keys().map(String::as_str).collect::<BTreeSet<_>>(),
            BTreeSet::from([
                "top-multi-node-second-unmeasured",
                "top-metrics-name-mismatch",
                "top-zero-capacity",
            ])
        );
        assert_eq!(
            pack.node
                .keys()
                .map(String::as_str)
                .collect::<BTreeSet<_>>(),
            BTreeSet::from([
                "node-name-other",
                "node-config-unread",
                "node-swap-skipped-by-env",
                "node-swap-ineligible",
                "node-swap-eligible-not-applied",
                "node-swap-provision-failed",
                "node-swap-orphan",
                "node-swap-unknown",
                "node-ssh-tool-missing",
                "node-ssh-key-missing",
                "node-ssh-key-needs-passphrase",
                "node-ssh-key-refused",
                "node-ssh-host-unknown",
                "node-ssh-host-key-changed",
                "node-ssh-unreachable",
                "node-ssh-no-answer",
                "node-ssh-failed",
                "node-api-forbidden-ssh-active",
            ])
        );
        for at in pack
            .status
            .values()
            .map(|envelope| envelope.at)
            .chain(pack.top.values().map(|envelope| envelope.at))
        {
            assert_eq!(at, FIXED_EPOCH_MS);
        }
    }

    /// The cases carry the readers' own answers: the pressure bool is the summary's,
    /// the zero-capacity line is measured zeros (never unmeasured `None`s), the
    /// name-join leaves the listed node unmeasured, and the swap/SSH verdicts are the
    /// typed classifications — inspected as fields and tags only, no Core rule
    /// re-derived here.
    #[test]
    fn the_cases_carry_the_readers_own_semantics() {
        let pack = build_pack();

        let pressure = pack.status["status-disk-pressure"]
            .report
            .as_ref()
            .expect("a read status carries its report");
        assert!(pressure.summary.node_disk_pressure);

        let report_of = |id: &str| match &pack.top[id] {
            LiveRead {
                report: Some(apprafter_core::top::TopRead::Report { report }),
                ..
            } => report,
            other => panic!("{id}: not a top report: {other:?}"),
        };
        // Zero edge: all six serialized fields exist, the measured pair `Some(0)`.
        let zero = report_of("top-zero-capacity");
        let zero_line = &zero.nodes[0].cpu;
        let view = apprafter_core::top::LineView::from(*zero_line);
        assert_eq!(
            (
                view.capacity,
                view.allocatable,
                view.requested,
                view.in_use,
                view.schedulable,
                view.free
            ),
            (0, 0, 0, Some(0), 0, Some(0)),
        );
        // Name-keyed join: the listed node stays unmeasured, nothing invented.
        let mismatch = report_of("top-metrics-name-mismatch");
        assert!(mismatch.nodes[0].cpu.in_use.is_none());
        // Two listed nodes; only the first carries metrics samples.
        let multi = report_of("top-multi-node-second-unmeasured");
        assert_eq!(multi.nodes.len(), 2);
        assert!(multi.nodes[0].cpu.in_use.is_some());
        assert!(multi.nodes[1].cpu.in_use.is_none());

        // The API's own node_name, no rewrite: the second node's name.
        assert_eq!(
            node_report(&pack, "node-name-other")
                .swap
                .node_name
                .as_deref(),
            Some("solo-2")
        );
        // The configz refusal is kubectl's own line; API and SSH facts stay independent.
        assert!(node_report(&pack, "node-config-unread")
            .config_unread
            .is_some());
        assert!(node_report(&pack, "node-config-unread")
            .ssh_unread
            .is_none());

        // The six swap verdicts, exactly as the classifier returns them.
        use SwapProvisionState as S;
        assert!(matches!(
            node_report(&pack, "node-swap-skipped-by-env").swap.state,
            S::SkippedByEnv
        ));
        assert!(matches!(
            node_report(&pack, "node-swap-ineligible").swap.state,
            S::Ineligible { .. }
        ));
        assert!(matches!(
            node_report(&pack, "node-swap-eligible-not-applied")
                .swap
                .state,
            S::EligibleNotApplied
        ));
        assert!(matches!(
            node_report(&pack, "node-swap-provision-failed").swap.state,
            S::ProvisionFailed { .. }
        ));
        assert!(matches!(
            node_report(&pack, "node-swap-orphan").swap.state,
            S::OrphanSwapfile
        ));
        // No cluster and no SSH session: genuinely unknown, the API's reach is the cause.
        let unknown = node_report(&pack, "node-swap-unknown");
        assert!(matches!(unknown.swap.state, S::Unknown));
        assert!(matches!(
            unknown.api_unread,
            Some(ApiUnread::NotReached {
                reach: ClusterReach::NoCluster { .. }
            })
        ));

        // The nine SSH refusals: the typed payload the case injects, propagated whole.
        use SshUnread as U;
        assert!(matches!(
            node_report(&pack, "node-ssh-tool-missing").ssh_unread,
            Some(U::ToolMissing { .. })
        ));
        assert!(matches!(
            node_report(&pack, "node-ssh-key-missing").ssh_unread,
            Some(U::KeyMissing { ref path }) if path.starts_with("/home/fixture/")
        ));
        assert!(matches!(
            node_report(&pack, "node-ssh-key-needs-passphrase").ssh_unread,
            Some(U::KeyNeedsPassphrase { .. })
        ));
        assert!(matches!(
            node_report(&pack, "node-ssh-key-refused").ssh_unread,
            Some(U::KeyRefused)
        ));
        assert!(matches!(
            node_report(&pack, "node-ssh-host-unknown").ssh_unread,
            Some(U::HostUnknown)
        ));
        assert!(matches!(
            node_report(&pack, "node-ssh-host-key-changed").ssh_unread,
            Some(U::HostKeyChanged)
        ));
        assert!(matches!(
            node_report(&pack, "node-ssh-unreachable").ssh_unread,
            Some(U::Unreachable { .. })
        ));
        assert!(matches!(
            node_report(&pack, "node-ssh-no-answer").ssh_unread,
            Some(U::NoAnswer { .. })
        ));
        assert!(matches!(
            node_report(&pack, "node-ssh-failed").ssh_unread,
            Some(U::Failed { .. })
        ));

        // Both halves stand: the 403 is the API's own refusal while SSH reads swap active.
        let both = node_report(&pack, "node-api-forbidden-ssh-active");
        assert!(matches!(both.api_unread, Some(ApiUnread::Forbidden { .. })));
        assert!(both.swap.ssh_available);
        assert!(matches!(both.swap.state, S::Active { .. }));
    }

    /// Reader-to-wire equality: a pack entry is the constructor's own output,
    /// serialized — here proved entry-for-entry against fresh producer calls, so the
    /// wire can never drift from the reader.
    #[test]
    fn pack_entries_equal_fresh_constructor_outputs() {
        let pack = build_pack();
        let fresh_status = LiveRead::from_status(
            matrix::status(MatrixStatusCase::DiskPressure, report::fixed_now()),
            FIXED_EPOCH_MS,
        )
        .expect("a fixture envelope is never cancelled");
        assert_eq!(pack.status["status-disk-pressure"], fresh_status);

        let fresh_node = Outcome::Completed {
            result: matrix::node(MatrixNodeCase::ApiForbiddenSshActive)
                .expect("the core matrix node read"),
        };
        assert_eq!(pack.node["node-api-forbidden-ssh-active"], fresh_node);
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
            ts.ends_with("} satisfies D5MatrixFixtures;\n"),
            "`satisfies` must attach to the value; the literal's last line: {:?}",
            ts.lines().last().expect("the artifact ends with a newline")
        );
        assert!(
            ts.starts_with(TS_IMPORT_LINE),
            "the import is the double-quoted relative one: {TS_IMPORT_LINE:?}"
        );
    }
}
