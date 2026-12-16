// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The missing Desktop read-screen states (WI-683): twenty-two typed reader-derived
//! matrix cases — one [`status`], three [`top`] and eighteen [`node`] — each produced
//! through the same Core readers ([`super::status_from`], `top::read_with`,
//! `node::read_with`) over strict [`FakeKube`] tables and scripted shells built from this
//! module's raw-fixture siblings and the parent's own private case parts. Nothing here
//! hand-builds a report: the disk-pressure bool, the six serialized line fields, the swap
//! verdicts and the SSH refusal payloads are the readers' own arithmetic and
//! classification over the injected inputs — raw cluster objects, typed probe answers and
//! typed refusal reasons; a case patches a value on a raw *input*, never on a returned
//! report.
//!
//! Strictness: every producer asserts, after its reader and before its result, that both
//! fakes had an answer for everything they were asked (the parent's contract). A refusal
//! (`RemoteFailure::NoSession` with one [`SshUnread`], a failed configz get, a 403 on the
//! node list) is typed scenario data the reader classifies — never an error the producer
//! invents, softens or turns into a success.
//!
//! Fixture-only: behind the parent module's `test-support`/`cfg(test)` gate. No clock,
//! file, environment, tool, provider, store, key or cluster is touched: the one status
//! case writes its times from the caller's `now` (the catalog passes [`super::fixed_now`]),
//! the fake key paths are strings, and no case reads anything real.

use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use serde_json::{json, Value};

use super::{
    active_script, configz_path, measured_kube, node_kube, out, refused, status_from, status_kube,
    summary_path, ScriptedShell, NODES, NODE_METRICS_PATH, SSH_REFUSED,
};
use crate::cancel::CancellationToken;
use crate::cluster::{ClusterReach, NoClusterWhy};
use crate::error::{CoreResult, UiError};
use crate::fixtures::list;
use crate::fixtures::node::{
    configz, nodes as cluster_nodes, remote, BREADCRUMB_APPLIED, FSTAB_WITHOUT_SWAP,
    K3S_ENVIRONMENT, KUBELET_VERSION, NODE, SWAP_CAPACITY,
};
use crate::fixtures::platform::Stack;
use crate::fixtures::time::Ago;
use crate::fixtures::top::{node as raw_node, solo_pods};
use crate::kube::{FakeKube, FakeReply, Kube};
use crate::node::{NodeStatus, RemoteFailure, SshUnread};
use crate::platform::STACK;
use crate::status::StatusReport;
use crate::top::TopRead;

/// The node the matrix's own reads answer with when the name matters: a second node of
/// the same cluster, distinct from [`NODE`] (`solo-1`) that every existing fixture and
/// `top` scene selects.
const OTHER_NODE: &str = "solo-2";

/// The node-list 403, whole: the credentials may not list nodes (the shape the fake's
/// documented answer carries, B70).
const NODES_FORBIDDEN: &str = "Error from server (Forbidden): nodes is forbidden";

/// The configz read's failure, whole: the first line the raw read reports.
const CONFIGZ_REFUSED: &str =
    "Error from server (InternalError): an error on the server (\"\") has prevented the request from succeeding";

/// The kubelet below the NoSwap gate (1.34): the API's own ineligibility evidence.
const OLD_KUBELET_VERSION: &str = "v1.30.13+k3s1";

/// The identity the SSH refusals name: a fake path string, never a real key file.
const KEY_PATH: &str = "/home/fixture/.ssh/id_ed25519";

/// Which matrix `status` case to produce.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MatrixStatusCase {
    /// A measured `NodeDiskPressure=True` on the healthy stack: the summary's own bool,
    /// read from the conditions the reader classifies.
    DiskPressure,
}

/// Which matrix `top` case to produce.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MatrixTopCase {
    /// Two listed nodes; only one carries metrics samples — the second genuinely
    /// unmeasured, its disk still measured by its own kubelet summary.
    MultiNodeSecondUnmeasured,
    /// metrics-server answered with a sample for a node the list does not name: the
    /// name-keyed join leaves the listed node unmeasured, nothing invented.
    MetricsNameMismatch,
    /// The one node reports zero capacity, zero allocatable and a measured zero: all six
    /// serialized line fields exist at the zero edge (a measured `0`, never an unmeasured
    /// `0`).
    ZeroCapacity,
}

/// Which matrix `node status` case to produce.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MatrixNodeCase {
    /// The API names the node and the SSH probe answers with the same second node's
    /// name: the read's own `node_name`, no rewrite.
    NameOther,
    /// The configz read fails as typed input: `config_unread` carries kubectl's line
    /// while the API and SSH facts stay independent.
    ConfigUnread,
    /// `skip_env` set: the skipped verdict the hook forces when no swap is live.
    SwapSkippedByEnv,
    /// The kubelet is below the NoSwap gate: the API's `k8s <1.34` ineligibility.
    SwapIneligible,
    /// Eligible, no swap applied, no breadcrumb: the actionable not-yet state.
    SwapEligibleNotApplied,
    /// The FAIL-SOFT breadcrumb on a cushionless node.
    SwapProvisionFailed,
    /// `/swapfile` on disk, neither active nor persisted, breadcrumb applied.
    SwapOrphan,
    /// No cluster and no SSH session: the state is genuinely unknown.
    SwapUnknown,
    /// ssh itself missing from the tool path.
    SshToolMissing,
    /// No key file at the identity path.
    SshKeyMissing,
    /// The key file is encrypted and needs its passphrase.
    SshKeyNeedsPassphrase,
    /// The node refused the key.
    SshKeyRefused,
    /// No host key recorded for the node.
    SshHostUnknown,
    /// The host key is not the recorded one.
    SshHostKeyChanged,
    /// No connection: ssh's own refused line.
    SshUnreachable,
    /// Connected, no answer within the bound.
    SshNoAnswer,
    /// ssh ended some other way.
    SshFailed,
    /// The node list is refused 403 while SSH reads the swap active: both halves stand.
    ApiForbiddenSshActive,
}

impl MatrixNodeCase {
    /// The typed [`SshUnread`] each refusal case injects: the one payload the shell's
    /// whole script answers with; `None` for the non-refusal cases.
    fn ssh_reason(self) -> Option<SshUnread> {
        match self {
            MatrixNodeCase::SshToolMissing => Some(SshUnread::ToolMissing {
                error: UiError {
                    code: None,
                    message: "no ssh on the tool path".to_string(),
                    help: None,
                    causes: Vec::new(),
                    fields: BTreeMap::new(),
                },
            }),
            MatrixNodeCase::SshKeyMissing => Some(SshUnread::KeyMissing {
                path: KEY_PATH.to_string(),
            }),
            MatrixNodeCase::SshKeyNeedsPassphrase => Some(SshUnread::KeyNeedsPassphrase {
                path: KEY_PATH.to_string(),
            }),
            MatrixNodeCase::SshKeyRefused => Some(SshUnread::KeyRefused),
            MatrixNodeCase::SshHostUnknown => Some(SshUnread::HostUnknown),
            MatrixNodeCase::SshHostKeyChanged => Some(SshUnread::HostKeyChanged),
            MatrixNodeCase::SshUnreachable => Some(SshUnread::Unreachable {
                line: SSH_REFUSED.to_string(),
            }),
            MatrixNodeCase::SshNoAnswer => Some(SshUnread::NoAnswer { secs: 12 }),
            MatrixNodeCase::SshFailed => Some(SshUnread::Failed {
                exit: Some(255),
                line: Some("ssh: exchanged no banner".to_string()),
            }),
            _ => None,
        }
    }
}

/// The [`MatrixStatusCase`] report: the healthy cluster's table with the pressure
/// condition on its stack, through the parent's [`super::status_from`].
///
/// # Panics
///
/// Panics when the table answers less than the reader asks, and on the cancellation a
/// fixture's fresh token never trips.
pub fn status(case: MatrixStatusCase, now: DateTime<Utc>) -> CoreResult<StatusReport> {
    let kube = status_matrix_kube(case, now);
    status_from(&kube, now)
}

/// The [`MatrixStatusCase`]'s table: the parent's healthy cluster at the caller's `now`,
/// with the pressure condition replacing the stack get.
fn status_matrix_kube(case: MatrixStatusCase, now: DateTime<Utc>) -> FakeKube {
    match case {
        MatrixStatusCase::DiskPressure => {
            let stack = Stack::healthy(now).condition(
                "NodeDiskPressure",
                "True",
                "DiskFillUp",
                "the node's root disk is 96% full",
                Ago::Minutes(3),
            );
            status_kube(super::StatusCase::Healthy, now).on_get(&STACK, out(&stack.json()))
        }
    }
}

/// The [`MatrixTopCase`] read: `top`'s own answer over the case's strict table.
///
/// # Panics
///
/// Panics when the table answers less than `top` asks.
pub fn top(case: MatrixTopCase) -> CoreResult<TopRead> {
    let kube = top_matrix_kube(case);
    let read = crate::top::read_with(&kube, &CancellationToken::new());
    kube.assert_all_answered();
    read
}

/// The [`MatrixTopCase`]'s table, in `top`'s read order: the measured solo cluster where
/// the case's reads are replaced or added.
fn top_matrix_kube(case: MatrixTopCase) -> FakeKube {
    let pods = solo_pods();
    match case {
        MatrixTopCase::MultiNodeSecondUnmeasured => {
            let two = list(vec![
                raw_node(NODE, false, true),
                raw_node(OTHER_NODE, false, true),
            ]);
            measured_kube(&pods)
                .on_get(&NODES, out(&two))
                .on_raw(&summary_path(OTHER_NODE), out(&other_node_summary()))
        }
        MatrixTopCase::MetricsNameMismatch => {
            measured_kube(&pods).on_raw(NODE_METRICS_PATH, out(&mismatched_metrics()))
        }
        MatrixTopCase::ZeroCapacity => measured_kube(&[])
            .on_get(&NODES, out(&zero_capacity_node()))
            .on_raw(NODE_METRICS_PATH, out(&zero_metrics())),
    }
}

/// The kubelet summary of [`OTHER_NODE`]: its own root filesystem, no pods on it.
fn other_node_summary() -> Value {
    json!({
        "node": {
            "nodeName": OTHER_NODE,
            "fs": {
                "availableBytes": 20_000_000_000_i64,
                "capacityBytes": 41_000_000_000_i64,
                "usedBytes": 5_000_000_000_i64
            }
        },
        "pods": []
    })
}

/// metrics-server's sample naming [`OTHER_NODE`] — a node the one-node list does not
/// carry: the reader's name-keyed join must leave the listed node unmeasured.
fn mismatched_metrics() -> Value {
    json!({
        "kind": "NodeMetricsList",
        "apiVersion": "metrics.k8s.io/v1beta1",
        "items": [
            { "metadata": { "name": OTHER_NODE }, "usage": { "cpu": "412500000n", "memory": "1258291Ki" } }
        ]
    })
}

/// metrics-server's sample of [`NODE`] at the zero edge: a measured zero, as the API
/// writes it.
fn zero_metrics() -> Value {
    json!({
        "kind": "NodeMetricsList",
        "apiVersion": "metrics.k8s.io/v1beta1",
        "items": [
            { "metadata": { "name": NODE }, "usage": { "cpu": "0n", "memory": "0Ki" } }
        ]
    })
}

/// The one node at the zero edge: every capacity and allocatable quantity `0`, patched on
/// the raw input object, never on a report.
fn zero_capacity_node() -> Value {
    let mut node = raw_node(NODE, false, true);
    node["status"]["capacity"] = json!({
        "cpu": "0", "memory": "0", "ephemeral-storage": "0", "pods": "0"
    });
    node["status"]["allocatable"] = json!({
        "cpu": "0", "memory": "0", "ephemeral-storage": "0", "pods": "0"
    });
    list(vec![node])
}

/// The [`MatrixNodeCase`] read, boxed as the reader's answer.
///
/// # Panics
///
/// Panics when the script answers less than the read asks.
pub fn node(case: MatrixNodeCase) -> CoreResult<NodeStatus> {
    let (kube, shell, skip_env) = node_inputs(case);
    let access: Result<&dyn Kube, ClusterReach> = match case {
        MatrixNodeCase::SwapUnknown => Err(ClusterReach::NoCluster {
            why: NoClusterWhy::NotCached,
        }),
        _ => Ok(&kube),
    };
    let read = crate::node::read_with(access, &shell, skip_env, &CancellationToken::new());
    kube.assert_all_answered();
    shell.assert_all_answered();
    let report = read.expect("a fixture node read is only ever cancelled by a tripped token");
    Ok(NodeStatus::Read {
        report: Box::new(report),
    })
}

/// The [`MatrixNodeCase`]'s kube table, shell script and `skip_env` argument, in the
/// reader's order: each case's typed inputs, nothing else.
fn node_inputs(case: MatrixNodeCase) -> (FakeKube, ScriptedShell, bool) {
    match case {
        MatrixNodeCase::NameOther => (other_name_kube(), other_name_shell(), false),
        MatrixNodeCase::ConfigUnread => (
            config_refused_kube(),
            ScriptedShell::answering(active_script()),
            false,
        ),
        MatrixNodeCase::SwapSkippedByEnv => {
            (swap_kube(KUBELET_VERSION), unprovisioned_script(None), true)
        }
        MatrixNodeCase::SwapIneligible => (
            swap_kube(OLD_KUBELET_VERSION),
            unprovisioned_script(None),
            false,
        ),
        MatrixNodeCase::SwapEligibleNotApplied => (
            swap_kube(KUBELET_VERSION),
            unprovisioned_script(None),
            false,
        ),
        MatrixNodeCase::SwapProvisionFailed => (
            swap_kube(KUBELET_VERSION),
            unprovisioned_script(Some("failed: mkswap exited 1\n")),
            false,
        ),
        MatrixNodeCase::SwapOrphan => (swap_kube(KUBELET_VERSION), orphan_script(), false),
        MatrixNodeCase::SwapUnknown => (
            FakeKube::new(),
            ScriptedShell::refusing(SshUnread::Unreachable {
                line: SSH_REFUSED.to_string(),
            }),
            false,
        ),
        MatrixNodeCase::ApiForbiddenSshActive => (
            FakeKube::new().on_get(&NODES, refused(NODES_FORBIDDEN)),
            ScriptedShell::answering(active_script()),
            false,
        ),
        // The nine SSH refusals: the fully read kube table and a shell that answers every
        // probe with the one typed no-session reason.
        case => {
            let reason = case
                .ssh_reason()
                .expect("the remaining matrix node cases are ssh refusals");
            (node_kube(), ScriptedShell::refusing(reason), false)
        }
    }
}

/// The kube table of the swap verdicts: the node list with the case's kubelet and no swap
/// capacity, the configz read answered whole.
fn swap_kube(kubelet_version: &str) -> FakeKube {
    FakeKube::new()
        .on_get(&NODES, out(&cluster_nodes(kubelet_version, None)))
        .on_raw(&configz_path(NODE), FakeReply::Out(configz(false, None)))
}

/// The kube table of [`MatrixNodeCase::NameOther`]: the second node, named by the API,
/// its configz read at its own proxy path.
fn other_name_kube() -> FakeKube {
    let bytes: u64 = SWAP_CAPACITY
        .parse()
        .expect("a swap capacity is a number of bytes");
    let nodes = list(vec![json!({
        "metadata": { "name": OTHER_NODE },
        "status": { "nodeInfo": { "kubeletVersion": KUBELET_VERSION, "swap": { "capacity": bytes } } }
    })]);
    FakeKube::new().on_get(&NODES, out(&nodes)).on_raw(
        &configz_path(OTHER_NODE),
        FakeReply::Out(configz(false, Some("NoSwap"))),
    )
}

/// The kube table of [`MatrixNodeCase::ConfigUnread`]: the node list answered, the
/// configz read failed as typed input.
fn config_refused_kube() -> FakeKube {
    FakeKube::new()
        .on_get(
            &NODES,
            out(&cluster_nodes(KUBELET_VERSION, Some(SWAP_CAPACITY))),
        )
        .on_raw(&configz_path(NODE), refused(CONFIGZ_REFUSED))
}

/// The shell of [`MatrixNodeCase::NameOther`]: the active node's probes, its `hostname`
/// answering with the second node's name.
fn other_name_shell() -> ScriptedShell {
    let mut script = active_script();
    script[0] = (remote::HOSTNAME, "solo-2\n");
    ScriptedShell::answering(script)
}

/// A cushionless node's script: no swap active, nothing persisted, no swapfile on disk,
/// the breadcrumb present (a verdict line) or absent (its own exit-1 answer).
fn unprovisioned_script(breadcrumb: Option<&str>) -> ScriptedShell {
    let mut answers: Vec<(&'static str, Result<String, RemoteFailure>)> = vec![
        (remote::HOSTNAME, Ok("solo-1\n".to_string())),
        (remote::SWAPON, Ok(String::new())),
        (remote::FSTAB, Ok(FSTAB_WITHOUT_SWAP.to_string())),
        (
            remote::SWAPFILE_EXISTS,
            Err(RemoteFailure::Exit {
                code: Some(1),
                line: None,
            }),
        ),
        (remote::SWAPPINESS, Ok("60\n".to_string())),
        (remote::GOMEMLIMIT, Ok(K3S_ENVIRONMENT.to_string())),
    ];
    answers.push(match breadcrumb {
        Some(line) => (remote::BREADCRUMB, Ok(line.to_string())),
        None => (
            remote::BREADCRUMB,
            Err(RemoteFailure::Exit {
                code: Some(1),
                line: Some(
                    "cat: /var/lib/apprafter/swap-provision.status: No such file or directory"
                        .to_string(),
                ),
            }),
        ),
    });
    ScriptedShell::scripting(answers)
}

/// The orphan's script: the swapfile on disk but neither active nor persisted, the
/// breadcrumb from the provision that left it behind.
fn orphan_script() -> ScriptedShell {
    ScriptedShell::scripting(vec![
        (remote::HOSTNAME, Ok("solo-1\n".to_string())),
        (remote::SWAPON, Ok(String::new())),
        (remote::FSTAB, Ok(FSTAB_WITHOUT_SWAP.to_string())),
        (remote::SWAPFILE_EXISTS, Ok(String::new())),
        (remote::SWAPPINESS, Ok("60\n".to_string())),
        (remote::GOMEMLIMIT, Ok(K3S_ENVIRONMENT.to_string())),
        (remote::BREADCRUMB, Ok(BREADCRUMB_APPLIED.to_string())),
    ])
}

#[cfg(test)]
mod tests {
    use std::panic::{catch_unwind, AssertUnwindSafe};

    use serde_json::json;

    use super::*;
    use crate::node::{ApiUnread, Field, SwapProvisionState};
    use crate::status::{Health, Section};

    /// A producer result as the wire sees it.
    fn wire<T: serde::Serialize>(read: CoreResult<T>) -> Value {
        serde_json::to_value(read.expect("a fixture read")).expect("the wire value")
    }

    /// The shell's record of what it was asked and nothing answered.
    fn unanswered(shell: &ScriptedShell) -> Vec<String> {
        shell.unanswered.borrow().clone()
    }

    /// A node case's report.
    fn node_read(case: MatrixNodeCase) -> crate::node::NodeStatusReport {
        match node(case).expect("a fixture node read") {
            NodeStatus::Read { report } => *report,
            other => panic!("expected a read node, got {other:?}"),
        }
    }

    /// All twenty-two cases, named, as their wire values — the matrix catalog under the
    /// byte-identity freeze, every producer invoked.
    fn catalog(now: DateTime<Utc>) -> Vec<(&'static str, Value)> {
        vec![
            (
                "status-disk-pressure",
                wire(status(MatrixStatusCase::DiskPressure, now)),
            ),
            (
                "top-multi-node-second-unmeasured",
                wire(top(MatrixTopCase::MultiNodeSecondUnmeasured)),
            ),
            (
                "top-metrics-name-mismatch",
                wire(top(MatrixTopCase::MetricsNameMismatch)),
            ),
            ("top-zero-capacity", wire(top(MatrixTopCase::ZeroCapacity))),
            ("node-name-other", wire(node(MatrixNodeCase::NameOther))),
            (
                "node-config-unread",
                wire(node(MatrixNodeCase::ConfigUnread)),
            ),
            (
                "node-swap-skipped-env",
                wire(node(MatrixNodeCase::SwapSkippedByEnv)),
            ),
            (
                "node-swap-ineligible",
                wire(node(MatrixNodeCase::SwapIneligible)),
            ),
            (
                "node-swap-eligible-not-applied",
                wire(node(MatrixNodeCase::SwapEligibleNotApplied)),
            ),
            (
                "node-swap-provision-failed",
                wire(node(MatrixNodeCase::SwapProvisionFailed)),
            ),
            ("node-swap-orphan", wire(node(MatrixNodeCase::SwapOrphan))),
            ("node-swap-unknown", wire(node(MatrixNodeCase::SwapUnknown))),
            (
                "node-ssh-tool-missing",
                wire(node(MatrixNodeCase::SshToolMissing)),
            ),
            (
                "node-ssh-key-missing",
                wire(node(MatrixNodeCase::SshKeyMissing)),
            ),
            (
                "node-ssh-key-needs-passphrase",
                wire(node(MatrixNodeCase::SshKeyNeedsPassphrase)),
            ),
            (
                "node-ssh-key-refused",
                wire(node(MatrixNodeCase::SshKeyRefused)),
            ),
            (
                "node-ssh-host-unknown",
                wire(node(MatrixNodeCase::SshHostUnknown)),
            ),
            (
                "node-ssh-host-key-changed",
                wire(node(MatrixNodeCase::SshHostKeyChanged)),
            ),
            (
                "node-ssh-unreachable",
                wire(node(MatrixNodeCase::SshUnreachable)),
            ),
            (
                "node-ssh-no-answer",
                wire(node(MatrixNodeCase::SshNoAnswer)),
            ),
            ("node-ssh-failed", wire(node(MatrixNodeCase::SshFailed))),
            (
                "node-api-forbidden-ssh-active",
                wire(node(MatrixNodeCase::ApiForbiddenSshActive)),
            ),
        ]
    }

    /// The closed catalog: twenty-two fixed names, no duplicates, every producer run.
    #[test]
    fn the_matrix_catalog_is_the_closed_twenty_two() {
        let names: Vec<&'static str> = catalog(super::super::fixed_now())
            .into_iter()
            .map(|(name, _)| name)
            .collect();
        assert_eq!(names.len(), 22);
        let mut sorted = names.clone();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(sorted.len(), 22, "the catalog's names are unique");
        assert_eq!(
            names,
            [
                "status-disk-pressure",
                "top-multi-node-second-unmeasured",
                "top-metrics-name-mismatch",
                "top-zero-capacity",
                "node-name-other",
                "node-config-unread",
                "node-swap-skipped-env",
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
            ]
        );
    }

    /// Every case regenerates to its own bytes, twice, at the fixed epoch — the freeze a
    /// committed mock promises.
    #[test]
    fn all_twenty_two_cases_regenerate_byte_identical() {
        let once = catalog(super::super::fixed_now());
        let twice = catalog(super::super::fixed_now());
        assert_eq!(once.len(), 22);
        for ((name, first), (_, second)) in once.into_iter().zip(twice) {
            let first = serde_json::to_vec(&first).expect("wire bytes");
            let second = serde_json::to_vec(&second).expect("wire bytes");
            assert_eq!(first, second, "{name} regenerated differently");
        }
    }

    /// The pressure bool is the summary's own read of the stack's conditions — true here,
    /// with the reached reach and the reader's attention verdict.
    #[test]
    fn disk_pressure_is_true_in_the_summary() {
        let report = status(MatrixStatusCase::DiskPressure, super::super::fixed_now())
            .expect("a fixture status");
        assert!(matches!(report.reach, ClusterReach::Reached));
        assert!(report.summary.node_disk_pressure);
        assert_eq!(report.summary.health, Health::Attention);
        assert!(matches!(report.platform, Section::Read { .. }));
    }

    /// The second node arrives whole but unmeasured: its cpu and memory carry no sample
    /// (`None`, never `0`), its disk is its own kubelet's measurement, and neither
    /// absence reason fires.
    #[test]
    fn the_second_node_is_listed_unmeasured_and_disk_measured() {
        let read = top(MatrixTopCase::MultiNodeSecondUnmeasured).expect("a fixture top");
        let TopRead::Report { report } = read else {
            panic!("expected a report, got {read:?}")
        };
        assert_eq!(report.nodes.len(), 2);
        assert_eq!(report.nodes[1].name, OTHER_NODE);
        assert_eq!(report.nodes[1].cpu.in_use, None);
        assert_eq!(report.nodes[1].memory.in_use, None);
        assert_eq!(
            report.nodes[1].disk.in_use,
            Some(41_000_000_000 - 20_000_000_000),
            "the second node's own kubelet measured its disk"
        );
        assert_eq!(report.nodes[0].cpu.in_use, Some(413));
        assert!(report.cpu_mem_absent.is_none());
        assert!(report.disk_absent.is_none());
    }

    /// metrics-server answered — with a sample the name-keyed join cannot place. The
    /// listed node stays unmeasured (`None`), nothing is invented, and the answer was no
    /// absence: `cpu_mem_absent` stays unset.
    #[test]
    fn a_metrics_sample_for_another_node_leaves_the_listed_node_unmeasured() {
        let read = top(MatrixTopCase::MetricsNameMismatch).expect("a fixture top");
        let TopRead::Report { report } = read else {
            panic!("expected a report, got {read:?}")
        };
        assert_eq!(report.nodes.len(), 1);
        assert_eq!(report.nodes[0].name, NODE);
        assert_eq!(report.nodes[0].cpu.in_use, None);
        assert_eq!(report.nodes[0].memory.in_use, None);
        assert!(report.cpu_mem_absent.is_none());
        assert_eq!(
            report.nodes[0].disk.in_use,
            Some(11_567_756_288),
            "the kubelet summary still measured the disk"
        );
    }

    /// The zero edge is a measured zero: all six serialized line fields exist with `0` —
    /// distinct from an unmeasured line's `null` — computed by Core's own arithmetic at
    /// serialization.
    #[test]
    fn zero_capacity_serializes_all_six_line_fields_at_zero() {
        let read = top(MatrixTopCase::ZeroCapacity).expect("a fixture top");
        let TopRead::Report { report } = read else {
            panic!("expected a report, got {read:?}")
        };
        let solo = &report.nodes[0];
        assert_eq!(solo.cpu.capacity, 0);
        assert_eq!(solo.cpu.allocatable, 0);
        assert_eq!(solo.cpu.requested, 0);
        assert_eq!(solo.cpu.in_use, Some(0), "a measured zero, not an absence");
        assert_eq!(solo.cpu.schedulable(), 0);
        assert_eq!(solo.cpu.free(), Some(0));
        let wire = serde_json::to_value(&report).expect("wire");
        let cpu = &wire["nodes"][0]["cpu"];
        for (key, value) in [
            ("capacity", json!(0)),
            ("allocatable", json!(0)),
            ("requested", json!(0)),
            ("inUse", json!(0)),
            ("schedulable", json!(0)),
            ("free", json!(0)),
        ] {
            assert_eq!(cpu.get(key), Some(&value), "the wire carries {key} at zero");
        }
    }

    /// The read's own name is the second node's — the API names it, the SSH probe
    /// answers it, and the swap verdict stays the fully read active state.
    #[test]
    fn the_other_name_is_the_reads_own_name() {
        let report = node_read(MatrixNodeCase::NameOther);
        assert_eq!(report.swap.node_name.as_deref(), Some(OTHER_NODE));
        assert_eq!(
            report.swap.state,
            SwapProvisionState::Active {
                size: Some("4G".to_string())
            }
        );
        assert!(report.api_unread.is_none());
        assert!(report.ssh_unread.is_none());
        assert!(report.swap.ssh_available);
    }

    /// A failed configz read is that read's own typed input: `config_unread` carries
    /// kubectl's line while the API fields and the SSH facts stay independent.
    #[test]
    fn a_refused_configz_keeps_the_other_facts() {
        let report = node_read(MatrixNodeCase::ConfigUnread);
        assert_eq!(report.config_unread.as_deref(), Some(CONFIGZ_REFUSED));
        assert_eq!(
            report.swap.state,
            SwapProvisionState::Active {
                size: Some("4G".to_string())
            }
        );
        assert_eq!(
            report.swap.fail_swap_on,
            Field::Unknown,
            "the configz fields degrade on their own"
        );
        assert!(report.api_unread.is_none());
        assert!(report.ssh_unread.is_none());
        assert!(report.swap.ssh_available);
    }

    /// The six non-active swap verdicts, each from its own typed inputs through the
    /// classifier: the env hook, the old kubelet, the actionable not-yet, the FAIL-SOFT
    /// breadcrumb, the orphan, and the genuinely unknown.
    #[test]
    fn the_six_nonactive_swap_states_arrive_whole() {
        let skipped = node_read(MatrixNodeCase::SwapSkippedByEnv);
        assert_eq!(skipped.swap.state, SwapProvisionState::SkippedByEnv);
        assert!(skipped.swap.ssh_available);

        let ineligible = node_read(MatrixNodeCase::SwapIneligible);
        assert_eq!(
            ineligible.swap.state,
            SwapProvisionState::Ineligible {
                detail: "k8s <1.34".to_string()
            },
            "the API's kubelet below the gate is the evidence"
        );
        assert_eq!(
            ineligible.swap.kubelet_version,
            Field::Known(OLD_KUBELET_VERSION.to_string())
        );

        let not_applied = node_read(MatrixNodeCase::SwapEligibleNotApplied);
        assert_eq!(
            not_applied.swap.state,
            SwapProvisionState::EligibleNotApplied
        );

        let failed = node_read(MatrixNodeCase::SwapProvisionFailed);
        assert_eq!(
            failed.swap.state,
            SwapProvisionState::ProvisionFailed {
                detail: "mkswap exited 1".to_string()
            }
        );

        let orphan = node_read(MatrixNodeCase::SwapOrphan);
        assert_eq!(orphan.swap.state, SwapProvisionState::OrphanSwapfile);

        let unknown = node_read(MatrixNodeCase::SwapUnknown);
        assert_eq!(unknown.swap.state, SwapProvisionState::Unknown);
        assert!(matches!(
            unknown.api_unread,
            Some(ApiUnread::NotReached { .. })
        ));
        assert_eq!(
            unknown.ssh_unread,
            Some(SshUnread::Unreachable {
                line: SSH_REFUSED.to_string()
            })
        );
    }

    /// All nine refusal kinds ride the read as typed inputs and land in the report's
    /// `ssh_unread` unchanged, with the API's positive capacity still classifying the
    /// swap active and no size invented.
    #[test]
    fn all_nine_ssh_refusals_propagate_their_reason() {
        let cases = [
            MatrixNodeCase::SshToolMissing,
            MatrixNodeCase::SshKeyMissing,
            MatrixNodeCase::SshKeyNeedsPassphrase,
            MatrixNodeCase::SshKeyRefused,
            MatrixNodeCase::SshHostUnknown,
            MatrixNodeCase::SshHostKeyChanged,
            MatrixNodeCase::SshUnreachable,
            MatrixNodeCase::SshNoAnswer,
            MatrixNodeCase::SshFailed,
        ];
        for case in cases {
            let report = node_read(case);
            let expected = case
                .ssh_reason()
                .expect("an ssh refusal case names its reason");
            assert_eq!(report.ssh_unread, Some(expected), "{case:?}");
            assert!(!report.swap.ssh_available, "{case:?}");
            assert_eq!(
                report.swap.state,
                SwapProvisionState::Active { size: None },
                "the API's positive capacity is the evidence; no size is invented ({case:?})"
            );
            assert!(report.api_unread.is_none(), "{case:?}");
        }
    }

    /// A refused node list is the API half's own refusal while SSH still reads the swap
    /// active: both halves stand independent in one report.
    #[test]
    fn a_refused_node_list_keeps_the_ssh_active_read() {
        let report = node_read(MatrixNodeCase::ApiForbiddenSshActive);
        assert!(matches!(
            report.api_unread,
            Some(ApiUnread::Forbidden { .. })
        ));
        assert_eq!(
            report.swap.state,
            SwapProvisionState::Active {
                size: Some("4G".to_string())
            }
        );
        assert!(report.swap.ssh_available);
        assert!(report.ssh_unread.is_none());
        assert!(report.config_unread.is_none());
    }

    /// The strictness the producers promise: a probe missing from a matrix script fails
    /// its producer, and the shell's own record names the unscripted probe — even though
    /// the reader would have degraded the field quietly.
    #[test]
    fn unscripted_shell_answers_fail_the_producer() {
        let mut script = active_script();
        let dropped = script.pop().expect("the seven-probe script");
        let shell = ScriptedShell::answering(script);
        let kube = node_kube();
        let result = catch_unwind(AssertUnwindSafe(|| {
            let read = crate::node::read_with(Ok(&kube), &shell, false, &CancellationToken::new());
            kube.assert_all_answered();
            shell.assert_all_answered();
            read
        }));
        assert!(
            result.is_err(),
            "a missing shell answer must fail the producer"
        );
        assert_eq!(
            unanswered(&shell),
            [dropped.0.to_string()],
            "the unscripted probe is the gap the producer named"
        );
    }
}
