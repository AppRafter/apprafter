// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The first report fixtures (B76, WI-661): fifteen deterministic typed cases — five
//! [`StatusCase`] statuses, four [`TopCase`] tops, two [`PlatformCase`] platform reads,
//! three [`NodeCase`] node reads and the provider's literal no-address — each produced
//! through the Core readers themselves (`status::read_with`, `top::read_with`,
//! `platform::read_with`, `node::read_with`) over strict [`FakeKube`] tables and a
//! scripted shell built from this module's raw-fixture siblings. Nothing here
//! hand-builds a report: health, counts, retention, swap and the wire's computed numbers
//! are Core's own arithmetic at the caller's epoch — the time-writing raw builders take the
//! supplied `now` (the byte-identity catalog passes [`fixed_now`]), so a committed mock at
//! the fixed epoch reads the same forever.
//!
//! Strictness: every producer asserts, after its reader and before its result (an `Err`
//! included), that both fakes had an answer for everything they were asked. A missing
//! script entry fails the producer even where the reader would have degraded the field
//! quietly. A deliberately scripted `Silent`/no-session answer is scenario data, not a
//! gap; unused prepared answers are never held against a case.
//!
//! Fixture-only: behind the parent `test-support`/`cfg(test)` gate. No clock, file,
//! environment, tool, provider, store or cluster is touched; the later IPC envelope
//! (store-refused, entry sixteen) belongs to the export layer, not here.

use std::cell::RefCell;
use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use serde_json::Value;

use crate::cancel::CancellationToken;
use crate::cluster::{ClusterReach, NoClusterWhy};
use crate::error::CoreResult;
use crate::fixtures::apps::{registration, App};
use crate::fixtures::list;
use crate::fixtures::node::{
    configz, nodes as cluster_nodes, remote, BREADCRUMB_APPLIED, FSTAB_WITH_SWAP, K3S_ENVIRONMENT,
    KUBELET_VERSION, NODE, SWAPON_ACTIVE, SWAPPINESS, SWAP_CAPACITY,
};
use crate::fixtures::platform::{Stack, NEWER};
use crate::fixtures::time::Ago;
use crate::fixtures::top::{
    node_metrics, other_pod, pending_pod, pod_metrics, solo_nodes, solo_pods, summary,
};
use crate::kube::{FakeKube, FakeReply, Kube, KubeGet, KubeScope};
use crate::migration;
use crate::node::{NodeStatus, NodeStatusReport, RemoteFailure, RemoteShell, SshUnread};
use crate::platform::{self, PlatformReport};
use crate::rollup;
use crate::status::{StatusReport, TargetHeader};
use crate::top::TopRead;

/// The richer scene producers (WI-669): seventeen typed reader-derived cases for the H1
/// screens, through the same strict fakes and readers as the cases above — see the child
/// module for its catalog.
pub mod ui;

/// The missing Desktop read-screen states (WI-683): twenty-two typed reader-derived
/// matrix cases behind the same strict fakes and readers — see the child module for its
/// catalog.
pub mod matrix;

/// The owned-input producers (WI-688): the desktop's two disk-backed reads — the
/// failed-open `status` over a configured but unprovisioned target, and `target show`'s
/// typed machine SKU — each run for real over a store the child module seeds itself in
/// one scratch root of its own.
pub mod reach;

/// The fixtures' fixed epoch (d5-a2's B76): the moment every committed mock is written
/// from, so a case's whole wire shape stays where it was put.
pub const FIXED_EPOCH_MS: u64 = 1_700_000_000_000;

/// [`FIXED_EPOCH_MS`] as `DateTime<Utc>`: `2023-11-14T22:13:20Z`, a literal conversion —
/// no clock, no environment.
pub fn fixed_now() -> DateTime<Utc> {
    DateTime::from_timestamp_millis(i64::try_from(FIXED_EPOCH_MS).expect("the epoch fits i64"))
        .expect("the fixed epoch is a real moment")
}

/// Which `status` fixture to produce.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatusCase {
    /// Reached, everything read, nothing to warn about.
    Healthy,
    /// The same, plus a newer release on the channel — alone still `Health::Ok`.
    UpgradeAvailable,
    /// The first request answered 403: the platform section `NotRead`, the rest still read.
    PlatformForbidden,
    /// The first request never answered: the platform section attempted, everything else
    /// `NotChecked`, the counts unknown.
    Unreachable,
    /// Backups on, the current operator reporting `BackupHealthy=False` — `Health::Failing`,
    /// outranking the retention warning on the same stack.
    BackupsFailing,
}

/// Which `top` fixture to produce.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TopCase {
    /// The one-node cluster, measured, with a pod in `Other`.
    MeasuredWithOther,
    /// The same pods, but every measurement refused: usage `None`, never `0`.
    UnmeasuredWithOther,
    /// The node list is empty: no capacity to show.
    NoNodes,
    /// `get nodes` answered 404: no node list at all.
    NoNodeList,
}

/// Which `platform status` fixture to produce.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlatformCase {
    /// The fixture stack, read whole.
    Stack,
    /// The cluster answered and holds no stack: `None`, never an error.
    NoStack,
}

/// Which `node status` fixture to produce.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NodeCase {
    /// Cluster and shell both answer: swap active with a known size.
    ActiveFull,
    /// The API names a positively-sized swap, every SSH probe opens no session:
    /// still `Active`, sizeless, with the SSH reason retained.
    ApiActiveSshUnavailable,
    /// No cluster to read, the shell measures 4G: `Active` on SSH facts alone.
    KubeUnavailableSshActive,
}

/// kubectl's 404 line, whole: the answer "absent" reads carry (`top`'s and the platform's).
const NOT_SERVED: &str =
    "Error from server (NotFound): the server could not find the requested resource";
/// The first request's 403, whole (the platform section's `NotRead`, B70).
const FORBIDDEN_STACK: &str =
    r#"Error from server (Forbidden): platformstacks.apprafter.io "default" is forbidden"#;
/// The truthful line the refused shell reports for every probe (the scenario's data).
const SSH_REFUSED: &str = "ssh: connect to host solo-1 port 22: Connection refused";

/// `get nodes -o json`: the argv `top` and `node status` send (both readers' own private
/// const, rebuilt here from the public query types — no new public Core API).
const NODES: KubeGet<'static> = KubeGet {
    resource: "nodes",
    name: None,
    scope: KubeScope::Default,
};
/// `get pods -A -o json`: every pod, as `top` reads them.
const PODS: KubeGet<'static> = KubeGet {
    resource: "pods",
    name: None,
    scope: KubeScope::AllNamespaces,
};
/// metrics-server's node samples, as `top`'s read sends them.
const NODE_METRICS_PATH: &str = "/apis/metrics.k8s.io/v1beta1/nodes";
/// metrics-server's pod samples, likewise.
const POD_METRICS_PATH: &str = "/apis/metrics.k8s.io/v1beta1/pods";

/// The kubelet Summary path, as `top`'s private builder writes it.
fn summary_path(node: &str) -> String {
    format!("/api/v1/nodes/{node}/proxy/stats/summary")
}

/// The kubelet configz path, as `node status`'s private builder writes it.
fn configz_path(node: &str) -> String {
    format!("/api/v1/nodes/{node}/proxy/configz")
}

/// kubectl printing `body`, exit 0.
fn out(body: &Value) -> FakeReply {
    FakeReply::Out(body.to_string())
}

/// A wrapped `fixtures::list` reply, exit 0.
fn listed(items: Vec<Value>) -> FakeReply {
    FakeReply::Out(list(items).to_string())
}

/// kubectl failing with `line` on stderr, exit 1.
fn refused(line: &str) -> FakeReply {
    FakeReply::Fail {
        exit: 1,
        stderr: line.to_string(),
    }
}

/// One clean application and the registration that names it (the status tables' workload).
fn clean_apps(now: DateTime<Utc>) -> (FakeReply, FakeReply) {
    (
        listed(vec![App::ready(now, "shop", "shop-api").json()]),
        listed(vec![registration("shop", None, &[("shop", "shop-api")])]),
    )
}

/// The node half every `NodeCase` but the no-cluster one reads: a 1.35 kubelet with
/// 4 GiB of swap, NoSwap (`node status`'s two reads, in its order).
fn node_kube() -> FakeKube {
    FakeKube::new()
        .on_get(
            &NODES,
            out(&cluster_nodes(KUBELET_VERSION, Some(SWAP_CAPACITY))),
        )
        .on_raw(
            &configz_path(NODE),
            FakeReply::Out(configz(false, Some("NoSwap"))),
        )
}

/// The seven probes of a node whose swap is active — the fixture constants, in
/// `remote::ALL`'s order.
fn active_script() -> Vec<(&'static str, &'static str)> {
    vec![
        (remote::HOSTNAME, "solo-1\n"),
        (remote::SWAPON, SWAPON_ACTIVE),
        (remote::FSTAB, FSTAB_WITH_SWAP),
        (remote::SWAPFILE_EXISTS, ""),
        (remote::SWAPPINESS, SWAPPINESS),
        (remote::GOMEMLIMIT, K3S_ENVIRONMENT),
        (remote::BREADCRUMB, BREADCRUMB_APPLIED),
    ]
}

/// A shell that answers every probe with the one truthful no-session reason: the
/// deliberately scripted unreachable node (scenario data, never a gap).
fn refused_shell() -> ScriptedShell {
    ScriptedShell::refusing(SshUnread::Unreachable {
        line: SSH_REFUSED.to_string(),
    })
}

/// The shell a `NodeCase` reads through.
fn node_shell(case: NodeCase) -> ScriptedShell {
    match case {
        NodeCase::ActiveFull | NodeCase::KubeUnavailableSshActive => {
            ScriptedShell::answering(active_script())
        }
        NodeCase::ApiActiveSshUnavailable => refused_shell(),
    }
}

/// A [`RemoteShell`] that answers only from its script, records what it was asked, and
/// records every command nothing answered. An unscripted command gets the honest no-session
/// failure a real node would give — and stays on the record, so the producer's
/// [`ScriptedShell::assert_all_answered`] fails the case instead of a degraded field
/// quietly passing. A deliberately scripted failure (`Silent`, `NoSession`) is an answer.
struct ScriptedShell {
    answers: BTreeMap<String, Result<String, RemoteFailure>>,
    asked: RefCell<Vec<String>>,
    unanswered: RefCell<Vec<String>>,
}

impl ScriptedShell {
    /// The exact command table: one answer per probe command, nothing else.
    fn scripting(answers: Vec<(&'static str, Result<String, RemoteFailure>)>) -> Self {
        Self {
            answers: answers
                .into_iter()
                .map(|(command, answer)| (command.to_string(), answer))
                .collect(),
            asked: RefCell::new(Vec::new()),
            unanswered: RefCell::new(Vec::new()),
        }
    }

    /// Every probe exits 0 with the output given.
    fn answering(answers: Vec<(&'static str, &'static str)>) -> Self {
        Self::scripting(
            answers
                .into_iter()
                .map(|(command, out)| (command, Ok(out.to_string())))
                .collect(),
        )
    }

    /// Every probe opens no session, for the one reason given.
    fn refusing(reason: SshUnread) -> Self {
        Self::scripting(
            remote::ALL
                .iter()
                .map(|command| (*command, Err(RemoteFailure::NoSession(reason.clone()))))
                .collect(),
        )
    }

    /// Fails the case when a command was asked that nothing answers: a case that passed on
    /// its own missing script would pin nothing real. Unused prepared answers are not a
    /// gap — only what was asked and never answered counts.
    #[track_caller]
    fn assert_all_answered(&self) {
        let unanswered = self.unanswered.borrow();
        assert!(
            unanswered.is_empty(),
            "ScriptedShell had no answer for: {}",
            unanswered.join(", ")
        );
    }
}

impl RemoteShell for ScriptedShell {
    fn run_remote(&self, command: &str) -> Result<String, RemoteFailure> {
        self.asked.borrow_mut().push(command.to_string());
        match self.answers.get(command) {
            Some(answer) => answer.clone(),
            None => {
                self.unanswered.borrow_mut().push(command.to_string());
                Err(RemoteFailure::NoSession(SshUnread::Unreachable {
                    line: format!("no script for `{command}`"),
                }))
            }
        }
    }
}

/// The synthetic typed header (B64's shape): a fixture's literal truth, never
/// `status::header`'s store read — this module touches no `Context`, store or provider.
fn fixture_header() -> TargetHeader {
    TargetHeader {
        name: "fixture-prod".to_string(),
        cluster_name: Some("fixture-cluster".to_string()),
        tier: Some("tier-1".to_string()),
        provider: Some("hetzner-cloud".to_string()),
    }
}

/// The [`StatusCase`] report: the reader's own [`ClusterHalf`][crate::status::ClusterHalf]
/// over the case's strict table, its fields copied — never recomputed — under the typed
/// synthetic header.
///
/// # Panics
///
/// Panics when the table answers less than the reader asks (the strictness contract), and
/// on the cancellation a fixture's fresh token never trips.
pub fn status(case: StatusCase, now: DateTime<Utc>) -> CoreResult<StatusReport> {
    let kube = status_kube(case, now);
    status_from(&kube, now)
}

/// [`status`]'s read, over a caller-supplied table: the strictness test's way in.
fn status_from(kube: &FakeKube, now: DateTime<Utc>) -> CoreResult<StatusReport> {
    let read = crate::status::read_with(kube, now, &CancellationToken::new());
    kube.assert_all_answered();
    let half = read?;
    Ok(StatusReport {
        target: fixture_header(),
        reach: half.reach,
        platform: half.platform,
        backups: half.backups,
        apps: half.apps,
        plans: half.plans,
        summary: half.summary,
    })
}

/// The [`StatusCase`]'s kube table, every read `status` makes answered (or, for
/// `Unreachable`, the first one deliberately silent). Every raw builder writes its times
/// from the caller's `now` — the table is the fixture cluster *at that moment*, never the
/// module's fixed epoch.
fn status_kube(case: StatusCase, now: DateTime<Utc>) -> FakeKube {
    let (apps, argo) = clean_apps(now);
    let no_plans = listed(vec![]);
    match case {
        StatusCase::Healthy => FakeKube::new()
            .on_get(&platform::STACK, out(&Stack::healthy(now).json()))
            .on_list(&rollup::APPLICATIONS, apps)
            .on_list(&rollup::REGISTRATIONS, argo)
            .on_get(&migration::PLANS, no_plans),
        StatusCase::UpgradeAvailable => FakeKube::new()
            .on_get(
                &platform::STACK,
                out(&Stack::healthy(now).available(NEWER).json()),
            )
            .on_list(&rollup::APPLICATIONS, apps)
            .on_list(&rollup::REGISTRATIONS, argo)
            .on_get(&migration::PLANS, no_plans),
        StatusCase::BackupsFailing => FakeKube::new()
            .on_get(
                &platform::STACK,
                out(&Stack::healthy(now)
                    .backups_on()
                    .condition(
                        "BackupHealthy",
                        "False",
                        "RunnerOOMKilled",
                        "the backup runner was killed at its memory limit",
                        Ago::Hours(3),
                    )
                    .condition(
                        "BackupRetention",
                        "False",
                        "PruneFailed",
                        "the last prune failed",
                        Ago::Days(9),
                    )
                    .json()),
            )
            .on_list(&rollup::APPLICATIONS, apps)
            .on_list(&rollup::REGISTRATIONS, argo)
            .on_get(&migration::PLANS, no_plans),
        StatusCase::PlatformForbidden => FakeKube::new()
            .on_get(&platform::STACK, refused(FORBIDDEN_STACK))
            .on_list(&rollup::APPLICATIONS, listed(vec![]))
            .on_list(&rollup::REGISTRATIONS, listed(vec![]))
            .on_get(&migration::PLANS, no_plans),
        StatusCase::Unreachable => FakeKube::new().on_get(&platform::STACK, FakeReply::Silent),
    }
}

/// The [`TopCase`] read: `top`'s own answer over the case's strict table.
///
/// # Panics
///
/// Panics when the table answers less than `top` asks.
pub fn top(case: TopCase) -> CoreResult<TopRead> {
    let kube = top_kube(case);
    let read = crate::top::read_with(&kube, &CancellationToken::new());
    kube.assert_all_answered();
    read
}

/// The [`TopCase`]'s kube table, in `top`'s read order.
fn top_kube(case: TopCase) -> FakeKube {
    match case {
        TopCase::MeasuredWithOther => {
            let mut pods = solo_pods();
            pods.push(other_pod());
            pods.push(pending_pod());
            measured_kube(&pods)
        }
        TopCase::UnmeasuredWithOther => {
            let mut pods = solo_pods();
            pods.push(other_pod());
            FakeKube::new()
                .on_get(&NODES, out(&solo_nodes()))
                .on_get(&PODS, out(&list(pods)))
                .on_raw(NODE_METRICS_PATH, refused(NOT_SERVED))
                .on_raw(POD_METRICS_PATH, refused(NOT_SERVED))
                .on_raw(&summary_path(NODE), refused(NOT_SERVED))
        }
        TopCase::NoNodes => FakeKube::new().on_get(&NODES, out(&list(vec![]))),
        TopCase::NoNodeList => FakeKube::new().on_get(&NODES, refused(NOT_SERVED)),
    }
}

/// The one-node cluster running `pods`, every read `top` makes answered.
fn measured_kube(pods: &[Value]) -> FakeKube {
    FakeKube::new()
        .on_get(&NODES, out(&solo_nodes()))
        .on_get(&PODS, out(&list(pods.to_vec())))
        .on_raw(NODE_METRICS_PATH, out(&node_metrics()))
        .on_raw(POD_METRICS_PATH, out(&pod_metrics(pods)))
        .on_raw(&summary_path(NODE), out(&summary(pods)))
}

/// The [`PlatformCase`] read: `platform status`'s whole report over the case's table.
///
/// # Panics
///
/// Panics when the table answers less than the read asks.
pub fn platform(case: PlatformCase, now: DateTime<Utc>) -> CoreResult<PlatformReport> {
    let kube = platform_kube(case, now);
    let read = crate::platform::read_with(&kube, &CancellationToken::new());
    kube.assert_all_answered();
    read
}

/// The [`PlatformCase`]'s kube table: the one stack get, answered or 404.
fn platform_kube(case: PlatformCase, now: DateTime<Utc>) -> FakeKube {
    match case {
        PlatformCase::Stack => FakeKube::new()
            .on_get(&platform::STACK, out(&Stack::healthy(now).json()))
            .on_list(&platform::COMPONENT_APPLICATIONS, out(&list(vec![]))),
        PlatformCase::NoStack => FakeKube::new().on_get(&platform::STACK, refused(NOT_SERVED)),
    }
}

/// The [`NodeCase`] read, boxed as the reader's answer.
///
/// # Panics
///
/// Panics when the script answers less than the read asks.
pub fn node(case: NodeCase) -> CoreResult<NodeStatus> {
    let (report, _) = node_read(case);
    Ok(NodeStatus::Read {
        report: Box::new(report),
    })
}

/// The provider's no-address answer, the bare literal: nothing was read, nothing invented.
pub fn node_no_address(server_id: u64) -> NodeStatus {
    NodeStatus::NoAddress { server_id }
}

/// [`node`]'s read together with the shell that served it, so a case can pin the probes
/// it asked.
fn node_read(case: NodeCase) -> (NodeStatusReport, ScriptedShell) {
    let shell = node_shell(case);
    let report = node_report(case, &shell);
    (report, shell)
}

/// The [`NodeCase`]'s read: its own full table plus the case's scripted shell.
fn node_report(case: NodeCase, shell: &ScriptedShell) -> NodeStatusReport {
    let kube = node_kube();
    node_report_from(case, &kube, shell)
}

/// The node read over a caller-supplied table and scripted shell — the strictness tests'
/// way in. Each fake is checked after the reader, before the result: an answer missing for
/// a call the reader would degrade (the configz read, say) still fails the producer, while
/// unused prepared answers are never a gap (the no-cluster case is asked nothing).
fn node_report_from(case: NodeCase, kube: &FakeKube, shell: &ScriptedShell) -> NodeStatusReport {
    let access: Result<&dyn Kube, ClusterReach> = match case {
        NodeCase::ActiveFull | NodeCase::ApiActiveSshUnavailable => Ok(kube),
        NodeCase::KubeUnavailableSshActive => Err(ClusterReach::NoCluster {
            why: NoClusterWhy::NotCached,
        }),
    };
    let read = crate::node::read_with(access, shell, false, &CancellationToken::new());
    kube.assert_all_answered();
    shell.assert_all_answered();
    read.expect("a fixture node read is only ever cancelled by a tripped token")
}

#[cfg(test)]
mod tests {
    use std::panic::{catch_unwind, AssertUnwindSafe};

    use serde_json::json;

    use super::*;
    use crate::fixtures::platform::CURRENT;
    use crate::fixtures::time;
    use crate::node::{ApiUnread, Field, SwapProvisionState};
    use crate::status::{BackupHealth, Health, Section};
    use crate::top::Bucket;

    /// The shell's record, for the probe-order pin.
    fn asked(shell: &ScriptedShell) -> Vec<String> {
        shell.asked.borrow().clone()
    }

    /// The shell's record of what it was asked and nothing answered.
    fn unanswered(shell: &ScriptedShell) -> Vec<String> {
        shell.unanswered.borrow().clone()
    }

    /// A producer result as the wire sees it.
    fn wire<T: serde::Serialize>(read: CoreResult<T>) -> Value {
        serde_json::to_value(read.expect("a fixture read")).expect("the wire value")
    }

    /// All fifteen cases, named, as their wire values — the catalog under the byte-identity
    /// freeze. Test-only: the producers themselves stay typed.
    fn catalog(now: DateTime<Utc>) -> Vec<(&'static str, Value)> {
        vec![
            ("status-healthy", wire(status(StatusCase::Healthy, now))),
            (
                "status-upgrade-available",
                wire(status(StatusCase::UpgradeAvailable, now)),
            ),
            (
                "status-platform-forbidden",
                wire(status(StatusCase::PlatformForbidden, now)),
            ),
            (
                "status-unreachable",
                wire(status(StatusCase::Unreachable, now)),
            ),
            (
                "status-backups-failing",
                wire(status(StatusCase::BackupsFailing, now)),
            ),
            (
                "top-measured-with-other",
                wire(top(TopCase::MeasuredWithOther)),
            ),
            (
                "top-unmeasured-with-other",
                wire(top(TopCase::UnmeasuredWithOther)),
            ),
            ("top-no-nodes", wire(top(TopCase::NoNodes))),
            ("top-no-node-list", wire(top(TopCase::NoNodeList))),
            ("platform-stack", wire(platform(PlatformCase::Stack, now))),
            (
                "platform-no-stack",
                wire(platform(PlatformCase::NoStack, now)),
            ),
            ("node-active-full", wire(node(NodeCase::ActiveFull))),
            (
                "node-api-active-ssh-unavailable",
                wire(node(NodeCase::ApiActiveSshUnavailable)),
            ),
            (
                "node-kube-unavailable-ssh-active",
                wire(node(NodeCase::KubeUnavailableSshActive)),
            ),
            (
                "node-no-address",
                serde_json::to_value(node_no_address(7)).expect("wire"),
            ),
        ]
    }

    /// The one documented moment, spelled.
    #[test]
    fn fixed_epoch_is_the_documented_moment() {
        assert_eq!(FIXED_EPOCH_MS, 1_700_000_000_000);
        assert_eq!(fixed_now().timestamp_millis(), 1_700_000_000_000);
        assert_eq!(time::stamp(fixed_now()), "2023-11-14T22:13:20Z");
    }

    /// The reader's own verdicts: a clean cluster is `Ok`, and an available newer release
    /// alone is still `Ok` — named in the summary, never forced to `Attention`.
    #[test]
    fn healthy_and_upgrade_are_the_readers_verdicts() {
        let now = fixed_now();
        let healthy = status(StatusCase::Healthy, now).expect("a fixture status");
        assert_eq!(healthy.summary.health, Health::Ok);
        assert!(matches!(healthy.reach, ClusterReach::Reached));
        assert_eq!(healthy.summary.problem_apps, Some(0));
        assert_eq!(healthy.summary.approvals, Some(0));
        assert_eq!(healthy.summary.upgrade_available, None);
        assert_eq!(healthy.summary.platform_version.as_deref(), Some(CURRENT));
        assert_eq!(healthy.target.name, "fixture-prod");
        assert_eq!(
            healthy.target.cluster_name.as_deref(),
            Some("fixture-cluster")
        );
        assert_eq!(healthy.target.tier.as_deref(), Some("tier-1"));
        assert_eq!(healthy.target.provider.as_deref(), Some("hetzner-cloud"));

        let upgrade = status(StatusCase::UpgradeAvailable, now).expect("a fixture status");
        assert_eq!(
            upgrade.summary.health,
            Health::Ok,
            "status.rs's verdict: an \
            available newer release alone is not attention"
        );
        assert_eq!(upgrade.summary.upgrade_available.as_deref(), Some(NEWER));
    }

    /// A first 403 divides the report one way (platform `NotRead`, the rest read, reach
    /// `Reached`), a dead first read the other (platform attempted, everything else
    /// `NotChecked`, the counts unknown, health failing).
    #[test]
    fn a_first_403_and_a_dead_first_read_divide_the_sections() {
        let now = fixed_now();
        let forbidden = status(StatusCase::PlatformForbidden, now).expect("a fixture status");
        assert!(matches!(forbidden.reach, ClusterReach::Reached));
        assert!(matches!(forbidden.platform, Section::NotRead { .. }));
        assert!(matches!(forbidden.apps, Section::Read { .. }));
        assert!(matches!(forbidden.plans, Section::Read { .. }));
        assert_eq!(forbidden.summary.health, Health::Attention);
        assert_eq!(forbidden.summary.problem_apps, Some(0));
        assert_eq!(forbidden.summary.approvals, Some(0));
        assert_eq!(forbidden.summary.platform_version, None);

        let unreachable = status(StatusCase::Unreachable, now).expect("a fixture status");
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
        assert!(unreachable.backups.is_none());
        assert_eq!(unreachable.summary.problem_apps, None);
        assert_eq!(unreachable.summary.approvals, None);
        assert_eq!(unreachable.summary.health, Health::Failing);
    }

    /// The failing backup is `Health::Failing` even though the same stack also carries a
    /// retention warning that would be attention on its own.
    #[test]
    fn a_failing_backup_outranks_retention_attention() {
        let report = status(StatusCase::BackupsFailing, fixed_now()).expect("a fixture status");
        assert!(matches!(report.reach, ClusterReach::Reached));
        assert_eq!(report.summary.health, Health::Failing);
        let backups = report.backups.as_ref().expect("a read stack has backups");
        assert!(backups.enabled);
        match &backups.health {
            Some(BackupHealth::Failing {
                reason,
                check_verdict,
                ..
            }) => {
                assert_eq!(reason, "RunnerOOMKilled");
                assert!(!check_verdict);
            }
            other => panic!("expected a failing backup, got {other:?}"),
        }
        let retention = backups
            .retention
            .as_ref()
            .expect("the current operator reports retention");
        assert!(retention.attention, "retention alone would be attention");
    }

    /// The measured cluster: all four buckets, `Other` among them, and the wire line with
    /// its two computed numbers fresh from the facts — never stored on the report.
    #[test]
    fn measured_top_reports_all_four_buckets_and_fresh_wire_lines() {
        let read = top(TopCase::MeasuredWithOther).expect("a fixture top");
        let TopRead::Report { report } = read else {
            panic!("expected a report, got {read:?}")
        };
        let buckets: Vec<(Bucket, usize)> = report
            .buckets
            .iter()
            .map(|b| (b.bucket, b.totals.pods))
            .collect();
        assert_eq!(
            buckets,
            [
                (Bucket::Platform, 1),
                (Bucket::Integrated, 1),
                (Bucket::Applications, 2),
                (Bucket::Other, 1),
            ]
        );
        assert_eq!(report.other_namespaces, ["skunkworks"]);
        assert_eq!(report.unscheduled, 1, "the pending pod is counted apart");
        let solo = &report.nodes[0];
        assert_eq!(solo.cpu.in_use, Some(413), "metrics-server's node sample");
        assert_eq!(solo.cpu.requested, 425, "100m + 250m + 50m + 25m");
        assert_eq!(
            solo.disk.in_use,
            Some(11_567_756_288),
            "capacity - available"
        );
        let wire = serde_json::to_value(&report).expect("wire");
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
        assert_eq!(cpu["inUse"], json!(413));
        assert_eq!(cpu["free"], json!(1900 - 413), "computed at serialization");
        assert_eq!(cpu["schedulable"], json!(1900 - 425));
    }

    /// Nothing measured: every usage `None` — on the facts and on the wire — while the
    /// capacity, requests, buckets and `Other` stay.
    #[test]
    fn unmeasured_top_keeps_usage_null_not_zero() {
        let read = top(TopCase::UnmeasuredWithOther).expect("a fixture top");
        let TopRead::Report { report } = read else {
            panic!("expected a report, got {read:?}")
        };
        let solo = &report.nodes[0];
        assert_eq!(solo.cpu.in_use, None);
        assert_eq!(solo.cpu.free(), None);
        assert_eq!(solo.disk.in_use, None);
        assert!(report.cpu_mem_absent.is_some());
        assert!(report.disk_absent.is_some());
        let other = report
            .buckets
            .iter()
            .find(|b| b.bucket == Bucket::Other)
            .expect("all four buckets are always reported");
        assert_eq!(other.totals.pods, 1);
        assert_eq!(other.totals.cpu_use, None);
        assert_eq!(other.totals.mem_use, None);
        assert_eq!(other.totals.disk_use, None);
        assert_eq!(report.other_namespaces, ["skunkworks"]);
        let wire = serde_json::to_value(&report).expect("wire");
        assert_eq!(wire["nodes"][0]["cpu"]["inUse"], Value::Null);
        assert_eq!(wire["nodes"][0]["cpu"]["free"], Value::Null);
    }

    /// The two answers with nothing to show are distinct facts, as `top` words them.
    #[test]
    fn no_nodes_and_no_node_list_are_distinct_answers() {
        assert_eq!(
            top(TopCase::NoNodes).expect("a fixture top"),
            TopRead::NoNodes
        );
        assert_eq!(
            top(TopCase::NoNodeList).expect("a fixture top"),
            TopRead::NoNodeList
        );
    }

    /// `platform status`: the fixture stack read whole, and an absent stack as an honest
    /// `None`.
    #[test]
    fn platform_report_is_a_stack_or_none() {
        let now = fixed_now();
        let report = platform(PlatformCase::Stack, now).expect("a fixture platform read");
        let detail = report.stack.as_ref().expect("the fixture stack");
        assert_eq!(detail.tier, Some(1));
        assert_eq!(detail.channel.as_deref(), Some("stable"));
        assert_eq!(detail.auto_upgrade, Some(false));
        assert_eq!(detail.view.versions.current.as_deref(), Some(CURRENT));
        assert_eq!(detail.history.len(), 2);
        let none = platform(PlatformCase::NoStack, now).expect("a fixture platform read");
        assert!(
            none.stack.is_none(),
            "an absent stack is None, never an error"
        );
    }

    /// The status raw builders take the caller's `now`, not the module's fixed epoch: a
    /// status read at a later moment carries that moment's upstream check and condition
    /// times — the same view an independently built platform stack at that `now` shows.
    #[test]
    fn status_inputs_use_the_supplied_now() {
        let later = fixed_now() + chrono::Duration::days(40);
        let actual = status(StatusCase::Healthy, later)
            .expect("a fixture status")
            .platform;
        let expected = platform(PlatformCase::Stack, later)
            .expect("a fixture platform read")
            .stack
            .expect("the fixture stack")
            .view;
        assert_eq!(
            actual,
            Section::Read {
                value: Some(expected)
            }
        );
    }

    /// The fully read node: every group answered, the swap active with its size, and the
    /// seven probes asked in the reader's order.
    #[test]
    fn a_fully_read_node_reports_active_swap() {
        let (report, shell) = node_read(NodeCase::ActiveFull);
        assert_eq!(asked(&shell), remote::ALL, "the seven probes, in order");
        assert!(report.api_unread.is_none());
        assert!(report.config_unread.is_none());
        assert!(report.ssh_unread.is_none());
        assert_eq!(
            report.swap.state,
            SwapProvisionState::Active {
                size: Some("4G".to_string())
            }
        );
        assert!(report.swap.ssh_available);
        assert_eq!(report.swap.node_name.as_deref(), Some(NODE));
        assert_eq!(report.swap.fail_swap_on, Field::Known("false".to_string()));
        assert_eq!(
            report.swap.swap_behavior,
            Field::Known("NoSwap".to_string())
        );
        assert_eq!(
            report.swap.swap_capacity,
            Field::Known(SWAP_CAPACITY.to_string())
        );
        assert_eq!(
            report.swap.kubelet_version,
            Field::Known(KUBELET_VERSION.to_string())
        );
        assert_eq!(
            report.swap.swapon,
            Field::Known("/swapfile file 4G 0B -2".to_string())
        );
        assert_eq!(report.swap.swappiness, Field::Known("10".to_string()));
        assert_eq!(report.swap.gomemlimit, Field::Known("2GiB".to_string()));
        assert_eq!(
            report.swap.provision_breadcrumb,
            Field::Known("applied: /swapfile 4G, swappiness 10".to_string())
        );
    }

    /// The API's positively-sized swap is active-swap evidence on its own: `Active` with no
    /// size invented, the SSH fields unknown, and the configured no-session reason
    /// retained — never the `Unknown`/`Eligible` regression.
    #[test]
    fn an_api_positive_node_with_no_ssh_session_stays_active() {
        let report = node_read(NodeCase::ApiActiveSshUnavailable).0;
        assert_eq!(
            report.swap.state,
            SwapProvisionState::Active { size: None },
            "the API's positive capacity is the evidence; no size is invented"
        );
        assert!(!report.swap.ssh_available);
        assert_eq!(
            report.ssh_unread,
            Some(SshUnread::Unreachable {
                line: SSH_REFUSED.to_string()
            })
        );
        assert!(report.api_unread.is_none());
        assert_eq!(
            report.swap.swap_capacity,
            Field::Known(SWAP_CAPACITY.to_string())
        );
        assert_eq!(
            report.swap.kubelet_version,
            Field::Known(KUBELET_VERSION.to_string())
        );
        assert_eq!(report.swap.swapon, Field::Unknown);
    }

    /// Without the cluster, the shell's known 4G measurement still classifies `Active`,
    /// the API group reports its reach, and its fields stay unknown.
    #[test]
    fn a_known_ssh_measurement_stands_without_the_cluster() {
        let report = node_read(NodeCase::KubeUnavailableSshActive).0;
        assert_eq!(
            report.api_unread,
            Some(ApiUnread::NotReached {
                reach: ClusterReach::NoCluster {
                    why: NoClusterWhy::NotCached
                }
            })
        );
        assert_eq!(report.swap.swap_capacity, Field::Unknown);
        assert_eq!(report.swap.kubelet_version, Field::Unknown);
        assert_eq!(
            report.swap.state,
            SwapProvisionState::Active {
                size: Some("4G".to_string())
            }
        );
        assert!(report.swap.ssh_available);
        assert!(report.ssh_unread.is_none());
    }

    /// The provider's no-address answer is the bare literal: a server id, no provider, no
    /// report, no fabricated connection.
    #[test]
    fn no_address_is_the_bare_literal() {
        let status = node_no_address(7);
        assert_eq!(status, NodeStatus::NoAddress { server_id: 7 });
        let wire = serde_json::to_value(&status).expect("wire");
        assert_eq!(wire, json!({ "status": "no_address", "serverId": 7 }));
    }

    /// Every case regenerates to its own bytes, twice, at the fixed epoch — the freeze a
    /// committed mock promises.
    #[test]
    fn all_fifteen_cases_regenerate_byte_identical() {
        let now = fixed_now();
        let names: Vec<&'static str> = catalog(now).into_iter().map(|(name, _)| name).collect();
        assert_eq!(
            names,
            [
                "status-healthy",
                "status-upgrade-available",
                "status-platform-forbidden",
                "status-unreachable",
                "status-backups-failing",
                "top-measured-with-other",
                "top-unmeasured-with-other",
                "top-no-nodes",
                "top-no-node-list",
                "platform-stack",
                "platform-no-stack",
                "node-active-full",
                "node-api-active-ssh-unavailable",
                "node-kube-unavailable-ssh-active",
                "node-no-address",
            ]
        );
        let once = catalog(now);
        let twice = catalog(now);
        assert_eq!(once.len(), 15);
        for ((name, first), (_, second)) in once.into_iter().zip(twice) {
            let first = serde_json::to_vec(&first).expect("wire bytes");
            let second = serde_json::to_vec(&second).expect("wire bytes");
            assert_eq!(first, second, "{name} regenerated differently");
        }
    }

    /// The strictness the producers promise: a kube answer missing from the table and a
    /// shell probe missing from the script each fail their producer — even though both
    /// readers would have degraded the field and answered `Ok` — and the fakes' own
    /// unanswered records name exactly the unscripted call, so the failure is the missing
    /// reply and nothing else.
    #[test]
    fn unscripted_kube_and_shell_answers_fail_their_producers() {
        let now = fixed_now();

        // The healthy kube table without the plans answer: the read degrades it to
        // `NotRead` and still answers, so only the producer's own check can fail.
        let (apps, argo) = clean_apps(now);
        let kube = FakeKube::new()
            .on_get(&platform::STACK, out(&Stack::healthy(now).json()))
            .on_list(&rollup::APPLICATIONS, apps)
            .on_list(&rollup::REGISTRATIONS, argo);
        let result = catch_unwind(AssertUnwindSafe(|| status_from(&kube, now)));
        assert!(
            result.is_err(),
            "a missing kube answer must fail the producer"
        );
        assert_eq!(
            kube.unanswered(),
            [migration::PLANS.args()],
            "the unscripted read is the plans get, the only gap"
        );

        // The active node's script without its last probe: the breadcrumb degrades to
        // `Unknown` and the read answers, so only the producer's own check can fail.
        let mut script = active_script();
        let dropped = script.pop().expect("the seven-probe script");
        let shell = ScriptedShell::answering(script);
        let result = catch_unwind(AssertUnwindSafe(|| {
            node_report(NodeCase::ActiveFull, &shell)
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

    /// A kube answer missing from the node table fails the producer too: the configz read
    /// degrades to `config_unread` and the reader still answers, so only the producer's own
    /// check can catch it. The shell's script is complete; its record stays empty.
    #[test]
    fn unscripted_node_api_answers_fail_the_producer() {
        let kube = FakeKube::new().on_get(
            &NODES,
            out(&cluster_nodes(KUBELET_VERSION, Some(SWAP_CAPACITY))),
        );
        let shell = ScriptedShell::answering(active_script());
        let result = catch_unwind(AssertUnwindSafe(|| {
            node_report_from(NodeCase::ActiveFull, &kube, &shell)
        }));
        assert!(
            result.is_err(),
            "a missing node API answer must fail the producer"
        );
        assert_eq!(
            kube.unanswered(),
            [crate::kube::raw_args(&configz_path(NODE))],
            "the unscripted read is the node's configz get, the only gap"
        );
        assert!(
            unanswered(&shell).is_empty(),
            "every probe was answered; the shell is not the gap"
        );
    }
}
