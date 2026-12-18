// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The H1 screen fixture pack (WI-670): the fifty family answers the H1 screens read —
//! the D.5 pack's sixteen cases moved unchanged, the core's seventeen richer scenes
//! (`apprafter_core::fixtures::report::ui`) through the desktop's real envelope
//! constructors, and the explicit constructor-only error projections — plus the access
//! pack's own synthetic target and fence sample, never a second authored one. One typed
//! pack, serialized once, cut twice: the paired `fixtures/h1-screens.json`/`.ts`.
//!
//! Fixture-only, like every `fixtures` consumer: no clock, file, environment, process,
//! provider, store, tool or cluster is touched. `CoreError` is not `Clone`, so every
//! projection builds its own fresh owned error values. The constructor-only cases are
//! ERROR-PROJECTION scenes, not a claim to exercise an actual read's access-open
//! failure: a constructor that receives an error answers with that error's classified
//! reach and no report — exactly what [`LiveRead::from_status`], [`LiveRead::from_top`]
//! and [`LiveRead::from_platform`] do, nothing fabricated around them.

use std::collections::BTreeMap;

use apprafter_core::cluster::{ClusterReach, NoClusterWhy};
use apprafter_core::error::CoreError;
use apprafter_core::fixtures::report::{self, ui, FIXED_EPOCH_MS};
use apprafter_core::kube::KubeErrorKind;
use apprafter_core::node::NodeStatus;
use apprafter_core::op::Outcome;
use apprafter_core::platform::PlatformReport;
use apprafter_core::status::StatusReport;
use apprafter_core::top::TopRead;
use apprafter_desktop_ipc::{LiveRead, UiError};
use serde::Serialize;

/// The pack both paired artifacts are cut from: the receipt time, the synthetic target,
/// the four read families keyed by catalog id, the access pack's own fence sample, and
/// the per-family `projectionOnly` metadata. Test-only — it exists to be serialized and
/// checked, never an IPC type: no production result signature changes.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct H1ScreenFixtures {
    /// Every read envelope's receipt time: the fixtures' fixed epoch.
    pub at: u64,
    /// The synthetic target the scenes name: the access pack's own fixture metadata.
    pub target: String,
    /// All twenty `status` answers, keyed by catalog id.
    pub status: BTreeMap<String, LiveRead<StatusReport>>,
    /// All fifteen `top` answers, keyed by catalog id.
    pub top: BTreeMap<String, LiveRead<TopRead>>,
    /// All eleven `platform status` answers, keyed by catalog id.
    pub platform: BTreeMap<String, LiveRead<PlatformReport>>,
    /// The four `node status` answers, the D.5 lifecycle's own envelope, unchanged.
    pub node: BTreeMap<String, Outcome<NodeStatus>>,
    /// The separate desktop fence sample, reused from the access pack.
    pub fence: UiError,
    /// Per family, the sorted ids whose answers are explicit constructor-only error
    /// projections (a fresh synthetic `CoreError` through the real constructor), never
    /// a core reader scene.
    pub projection_only: BTreeMap<String, Vec<String>>,
}

/// The synthetic target the scenes name: the value the fresh no-cluster errors carry —
/// the pack's `target` field itself is the access helper's, not this constant.
const TARGET: &str = "fixture-prod";
/// The synthetic path string the store-refusal projection names: scenario data the
/// core's own error carries — nothing reads, creates or checks it.
const REFUSED_STORE_PATH: &str = "fixture-store/age.key";
/// The synthetic `kubectl` the tool-missing projection names: no resolver ever runs.
const TOOL: &str = "kubectl";
/// Who needed the tool, the projection's scenario text.
const NEEDED_BY: &str = "cluster reads";
/// What for, the projection's scenario text.
const PURPOSE: &str = "read the cluster";
/// The source-neutral install sentence the tool-missing error carries: a sentence,
/// never a CLI command — the core's projection embeds it in the help.
const INSTALL: &str =
    "AppRafter needs kubectl on PATH: install it with your usual package manager.";
/// The synthetic scene text the unreachable error carries: scenario data, never an
/// actual cluster's answer.
const UNREACHABLE_DETAIL: &str = "fixture: the cluster API request got no answer";
/// The synthetic scene text the unauthorized error carries: scenario data, never an
/// actual credential's fate.
const UNAUTHORIZED_DETAIL: &str = "fixture: the cached credential no longer opens the cluster";
/// The synthetic scene text the failed error carries: scenario data, never an actual
/// cluster's answer.
const FAILED_DETAIL: &str = "fixture: the cluster API request failed for another reason";

/// The five constructor-only suffixes every read family projects, sorted.
const CTOR_SUFFIXES: [&str; 5] = [
    "failed",
    "no-cluster-not-cached",
    "no-cluster-not-provisioned",
    "store-refused",
    "tool-missing",
];

/// The paired TS literal's three exact parts: the double-quoted import the existing
/// resolver requires, the const's prefix, and its `satisfies` suffix. The tests cut the
/// embedded JSON back out with these — no generic cast, no parse-and-pray.
const TS_IMPORT_LINE: &str = "import type { H1ScreenFixtures } from \"../H1ScreenFixtures\";\n";
const TS_CONST_PREFIX: &str = "export const H1_SCREEN_FIXTURES = ";
const TS_CONST_SUFFIX: &str = " satisfies H1ScreenFixtures;\n";

/// The projection's fresh error value: `CoreError` is not `Clone`, so every call builds
/// a new owned value — nothing is stored or shared. Every field is synthetic scenario
/// data; no resolver, file, store, tool or cluster ever sees it. A cancel is never one
/// of these: it is the caller's error, and the constructors keep it one.
#[track_caller]
fn error_of(suffix: &str) -> CoreError {
    match suffix {
        "no-cluster-not-provisioned" => CoreError::NoCluster {
            target: TARGET.to_string(),
            why: NoClusterWhy::NotProvisioned,
        },
        "no-cluster-not-cached" => CoreError::NoCluster {
            target: TARGET.to_string(),
            why: NoClusterWhy::NotCached,
        },
        "store-refused" => CoreError::AgeKeyMissing {
            path: REFUSED_STORE_PATH.to_string(),
        },
        "tool-missing" => CoreError::Cli(cli_core::CliError::ExternalToolNotFound {
            tool: TOOL.to_string(),
            needed_by: NEEDED_BY.to_string(),
            purpose: PURPOSE.to_string(),
            install: INSTALL.to_string(),
        }),
        "failed" => CoreError::Kube {
            kind: KubeErrorKind::Other,
            detail: FAILED_DETAIL.to_string(),
        },
        "unreachable" => CoreError::Kube {
            kind: KubeErrorKind::Unreachable,
            detail: UNREACHABLE_DETAIL.to_string(),
        },
        "unauthorized" => CoreError::Kube {
            kind: KubeErrorKind::Unauthorized,
            detail: UNAUTHORIZED_DETAIL.to_string(),
        },
        other => panic!("no constructor error scene named {other}"),
    }
}

/// The `status` family's constructor-only envelope: a fresh error through the real
/// `from_status` constructor, at the fixed epoch.
#[track_caller]
fn status_ctor_envelope(suffix: &str) -> LiveRead<StatusReport> {
    LiveRead::from_status(Err(error_of(suffix)), FIXED_EPOCH_MS)
        .expect("a fixture envelope is never cancelled")
}

/// The `top` family's constructor-only envelope, likewise through `from_top`.
#[track_caller]
fn top_ctor_envelope(suffix: &str) -> LiveRead<TopRead> {
    LiveRead::from_top(Err(error_of(suffix)), FIXED_EPOCH_MS)
        .expect("a fixture envelope is never cancelled")
}

/// The `platform` family's constructor-only envelope, likewise through `from_platform`.
#[track_caller]
fn platform_ctor_envelope(suffix: &str) -> LiveRead<PlatformReport> {
    LiveRead::from_platform(Err(error_of(suffix)), FIXED_EPOCH_MS)
        .expect("a fixture envelope is never cancelled")
}

/// Inserts one named envelope, refusing to overwrite: a duplicate id would silently
/// replace an existing case.
#[track_caller]
fn insert_new<T>(map: &mut BTreeMap<String, LiveRead<T>>, id: &str, envelope: LiveRead<T>) {
    assert!(
        map.insert(id.to_string(), envelope).is_none(),
        "{id}: a duplicate id would overwrite an existing case"
    );
}

/// Builds the fifty-case pack at the fixtures' fixed epoch. The D.5 pack's sixteen
/// answers move unchanged, the access pack's target and fence are reused, the core's
/// seventeen richer scenes go through the real envelope constructors, and the
/// constructor-only projections insert fresh synthetic errors — each id inserted only
/// into an empty slot, never over an old case. Nothing is unwrapped early, reclassified
/// or overridden: the constructors and the reach classifier do all the mapping.
///
/// # Panics
///
/// Panics when a core fixture producer fails: an unexpected producer error fails the
/// build — it is never silently serialized as a successful empty case. The expected
/// top errors must stay errors. The envelope constructors' `expect` is safe the same
/// way: they err only on a cancel, and no fixture error here is a cancel.
#[track_caller]
pub fn build_pack() -> H1ScreenFixtures {
    // The two existing packs this one is seeded from: the sixteen D.5 answers moved
    // unchanged, the access pack's own synthetic target and fence sample reused — never
    // a second authored literal. Their receipt times agree at the fixed epoch.
    let base = super::d5_fixtures::build_pack();
    let access = super::h1_access_fixtures::build_pack();
    assert_eq!(
        base.at, FIXED_EPOCH_MS,
        "the base pack's receipt time moved"
    );
    assert_eq!(
        access.at, FIXED_EPOCH_MS,
        "the access pack's receipt time moved"
    );
    assert_eq!(access.target, TARGET, "the access pack's target moved");
    let now = report::fixed_now();

    // The core's ten richer `status` scenes through the real `from_status` constructor:
    // an unexpected producer error fails the build, never a silent empty case.
    let mut status = base.status;
    for (scene, id) in [
        (
            ui::StatusScene::ApprovalsPending,
            "status-approvals-pending",
        ),
        (ui::StatusScene::PlansForbidden, "status-plans-forbidden"),
        (
            ui::StatusScene::ApplicationsForbidden,
            "status-applications-forbidden",
        ),
        (ui::StatusScene::NamingForbidden, "status-naming-forbidden"),
        (
            ui::StatusScene::ApplicationsAttention,
            "status-applications-attention",
        ),
        (ui::StatusScene::BackupWorking, "status-backup-working"),
        (ui::StatusScene::BackupNotKnown, "status-backup-not-known"),
        (
            ui::StatusScene::BackupNotReported,
            "status-backup-not-reported",
        ),
        (ui::StatusScene::NotBootstrapped, "status-not-bootstrapped"),
        (ui::StatusScene::Unauthorized, "status-unauthorized"),
    ] {
        let result = ui::status(scene, now);
        assert!(
            result.is_ok(),
            "{id}: the core fixture producer failed: {:?}",
            result.as_ref().err()
        );
        let envelope = LiveRead::from_status(result, FIXED_EPOCH_MS)
            .expect("a fixture envelope is never cancelled");
        insert_new(&mut status, id, envelope);
    }
    let mut projection_status: Vec<String> = CTOR_SUFFIXES
        .iter()
        .map(|s| format!("status-ctor-{s}"))
        .collect();
    projection_status.sort();
    for id in &projection_status {
        let suffix = id.strip_prefix("status-ctor-").expect("the ctor prefix");
        insert_new(&mut status, id, status_ctor_envelope(suffix));
    }

    // The core's five richer `top` scenes: the two measured reads answer, the three
    // scripted errors stay errors and ride to the real `from_top` unchanged — no early
    // unwrap, no reclassification, no hand-built report in their place.
    let mut top = base.top;
    for (scene, id) in [
        (ui::TopScene::CpuOvercommitted, "top-cpu-overcommitted"),
        (ui::TopScene::NotReadyCordoned, "top-not-ready-cordoned"),
    ] {
        let result = ui::top(scene);
        assert!(
            result.is_ok(),
            "{id}: the core fixture producer failed: {:?}",
            result.as_ref().err()
        );
        let envelope = LiveRead::from_top(result, FIXED_EPOCH_MS)
            .expect("a fixture envelope is never cancelled");
        insert_new(&mut top, id, envelope);
    }
    for (scene, id) in [
        (ui::TopScene::Forbidden, "top-forbidden"),
        (ui::TopScene::Unauthorized, "top-unauthorized"),
        (ui::TopScene::Unreachable, "top-unreachable"),
    ] {
        let result = ui::top(scene);
        assert!(
            result.is_err(),
            "{id}: the scripted read must stay an error, never a fabricated report"
        );
        let envelope = LiveRead::from_top(result, FIXED_EPOCH_MS)
            .expect("a fixture envelope is never cancelled");
        insert_new(&mut top, id, envelope);
    }
    let mut projection_top: Vec<String> = CTOR_SUFFIXES
        .iter()
        .map(|s| format!("top-ctor-{s}"))
        .collect();
    projection_top.push("top-store-refused".to_string());
    projection_top.sort();
    for id in &projection_top {
        if let Some(suffix) = id.strip_prefix("top-ctor-") {
            insert_new(&mut top, id, top_ctor_envelope(suffix));
        }
    }

    // The core's two richer `platform status` scenes through the real `from_platform`.
    let mut platform = base.platform;
    for (scene, id) in [
        (ui::PlatformScene::Rich, "platform-rich"),
        (
            ui::PlatformScene::LegacyRollback,
            "platform-legacy-rollback",
        ),
    ] {
        let result = ui::platform(scene, now);
        assert!(
            result.is_ok(),
            "{id}: the core fixture producer failed: {:?}",
            result.as_ref().err()
        );
        let envelope = LiveRead::from_platform(result, FIXED_EPOCH_MS)
            .expect("a fixture envelope is never cancelled");
        insert_new(&mut platform, id, envelope);
    }
    // The two extra constructor-only scenes the platform family lacks reader scenes
    // for — status and top already carry their genuine reader-derived answers. Fresh
    // synthetic errors through the real constructor, never fake reports.
    let mut projection_platform: Vec<String> = CTOR_SUFFIXES
        .iter()
        .chain(["unreachable", "unauthorized"].iter())
        .map(|s| format!("platform-ctor-{s}"))
        .collect();
    projection_platform.sort();
    for id in &projection_platform {
        let suffix = id.strip_prefix("platform-ctor-").expect("the ctor prefix");
        insert_new(&mut platform, id, platform_ctor_envelope(suffix));
    }

    H1ScreenFixtures {
        at: FIXED_EPOCH_MS,
        target: access.target,
        status,
        top,
        platform,
        node: base.node,
        fence: access.fence,
        projection_only: BTreeMap::from([
            ("status".to_string(), projection_status),
            ("top".to_string(), projection_top),
            ("platform".to_string(), projection_platform),
        ]),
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
    use apprafter_core::status::Health;

    /// The one classification of a reach, for the tag-set checks: an exhaustive
    /// test-only match with no wildcard, so a new Core reach variant stops compiling
    /// here until the catalog decides it — never silently unsampled.
    fn tag_of(reach: &ClusterReach) -> &'static str {
        match reach {
            ClusterReach::Reached => "reached",
            ClusterReach::NotBootstrapped => "not_bootstrapped",
            ClusterReach::NoCluster { .. } => "no_cluster",
            ClusterReach::StoreRefused { .. } => "store_refused",
            ClusterReach::ToolMissing { .. } => "tool_missing",
            ClusterReach::Unreachable { .. } => "unreachable",
            ClusterReach::Unauthorized { .. } => "unauthorized",
            ClusterReach::Failed { .. } => "failed",
        }
    }

    /// The catalog: exactly the fifty contract ids in the four families (20/15/11/4),
    /// every read envelope stamped with the fixed epoch, the access pack's own target —
    /// and the node family still the D.5 lifecycle's own four answers, no new node
    /// endpoint. No generated file is counted here: the outputs' exact closure is the
    /// preview's and the parent's business.
    #[test]
    fn catalog_holds_fifty_cases_at_the_fixed_epoch() {
        let pack = build_pack();
        assert_eq!(pack.at, FIXED_EPOCH_MS);
        assert_eq!(pack.target, "fixture-prod");
        assert_eq!(pack.status.len(), 20);
        assert_eq!(pack.top.len(), 15);
        assert_eq!(pack.platform.len(), 11);
        assert_eq!(pack.node.len(), 4);
        assert_eq!(
            pack.status
                .keys()
                .map(String::as_str)
                .collect::<BTreeSet<_>>(),
            BTreeSet::from([
                "status-approvals-pending",
                "status-applications-attention",
                "status-applications-forbidden",
                "status-backup-not-known",
                "status-backup-not-reported",
                "status-backup-working",
                "status-backups-failing",
                "status-ctor-failed",
                "status-ctor-no-cluster-not-cached",
                "status-ctor-no-cluster-not-provisioned",
                "status-ctor-store-refused",
                "status-ctor-tool-missing",
                "status-healthy",
                "status-naming-forbidden",
                "status-not-bootstrapped",
                "status-platform-forbidden",
                "status-plans-forbidden",
                "status-unauthorized",
                "status-unreachable",
                "status-upgrade-available",
            ])
        );
        assert_eq!(
            pack.top.keys().map(String::as_str).collect::<BTreeSet<_>>(),
            BTreeSet::from([
                "top-ctor-failed",
                "top-ctor-no-cluster-not-cached",
                "top-ctor-no-cluster-not-provisioned",
                "top-ctor-store-refused",
                "top-ctor-tool-missing",
                "top-cpu-overcommitted",
                "top-forbidden",
                "top-measured-with-other",
                "top-no-node-list",
                "top-no-nodes",
                "top-not-ready-cordoned",
                "top-store-refused",
                "top-unauthorized",
                "top-unmeasured-with-other",
                "top-unreachable",
            ])
        );
        assert_eq!(
            pack.platform
                .keys()
                .map(String::as_str)
                .collect::<BTreeSet<_>>(),
            BTreeSet::from([
                "platform-ctor-failed",
                "platform-ctor-no-cluster-not-cached",
                "platform-ctor-no-cluster-not-provisioned",
                "platform-ctor-store-refused",
                "platform-ctor-tool-missing",
                "platform-ctor-unauthorized",
                "platform-ctor-unreachable",
                "platform-legacy-rollback",
                "platform-no-stack",
                "platform-rich",
                "platform-stack",
            ])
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

    /// The old sixteen ride untouched: every entry of the existing base helper's four
    /// maps is the pack's very same entry — typed and serialized — so a new case can
    /// only add, never rewrite, an old answer. The two packs' receipt times and the
    /// access pack's target agree.
    #[test]
    fn the_old_sixteen_entries_stay_the_base_packs_own_values() {
        let base = crate::d5_fixtures::build_pack();
        let access = crate::h1_access_fixtures::build_pack();
        let pack = build_pack();
        for (id, envelope) in &base.status {
            assert_eq!(
                &pack.status[id], envelope,
                "{id}: an old status case was rewritten"
            );
            assert_eq!(
                serde_json::to_value(&pack.status[id]).expect("the envelope serializes"),
                serde_json::to_value(envelope).expect("the envelope serializes"),
                "{id}: an old status case's wire value was rewritten"
            );
        }
        for (id, envelope) in &base.top {
            assert_eq!(
                &pack.top[id], envelope,
                "{id}: an old top case was rewritten"
            );
            assert_eq!(
                serde_json::to_value(&pack.top[id]).expect("the envelope serializes"),
                serde_json::to_value(envelope).expect("the envelope serializes"),
                "{id}: an old top case's wire value was rewritten"
            );
        }
        for (id, envelope) in &base.platform {
            assert_eq!(
                &pack.platform[id], envelope,
                "{id}: an old platform case was rewritten"
            );
            assert_eq!(
                serde_json::to_value(&pack.platform[id]).expect("the envelope serializes"),
                serde_json::to_value(envelope).expect("the envelope serializes"),
                "{id}: an old platform case's wire value was rewritten"
            );
        }
        for (id, outcome) in &base.node {
            assert_eq!(
                &pack.node[id], outcome,
                "{id}: an old node case was rewritten"
            );
            assert_eq!(
                serde_json::to_value(&pack.node[id]).expect("the outcome serializes"),
                serde_json::to_value(outcome).expect("the outcome serializes"),
                "{id}: an old node case's wire value was rewritten"
            );
        }
        assert_eq!(pack.at, base.at, "the base pack's receipt time");
        assert_eq!(pack.at, access.at, "the access pack's receipt time");
        assert_eq!(pack.target, access.target, "the access pack's target");
    }

    /// The added seventeen are the core's own answers: each richer scene rebuilds to the
    /// very envelope in the pack — the two measured tops and both platform scenes
    /// answer, the three scripted top errors stay errors and ride to the real `from_top`
    /// unchanged, which keeps them report-less — and each constructor-only projection
    /// rebuilds from its own fresh error value. Spot fields pin the genuine verdicts:
    /// the readers' health, the approvals count, the over-committed line's negative
    /// free half.
    #[test]
    fn the_added_seventeen_equal_the_core_scenes_and_ctors() {
        let now = report::fixed_now();
        let pack = build_pack();

        for (scene, id) in [
            (
                ui::StatusScene::ApprovalsPending,
                "status-approvals-pending",
            ),
            (ui::StatusScene::PlansForbidden, "status-plans-forbidden"),
            (
                ui::StatusScene::ApplicationsForbidden,
                "status-applications-forbidden",
            ),
            (ui::StatusScene::NamingForbidden, "status-naming-forbidden"),
            (
                ui::StatusScene::ApplicationsAttention,
                "status-applications-attention",
            ),
            (ui::StatusScene::BackupWorking, "status-backup-working"),
            (ui::StatusScene::BackupNotKnown, "status-backup-not-known"),
            (
                ui::StatusScene::BackupNotReported,
                "status-backup-not-reported",
            ),
            (ui::StatusScene::NotBootstrapped, "status-not-bootstrapped"),
            (ui::StatusScene::Unauthorized, "status-unauthorized"),
        ] {
            let result = ui::status(scene, now);
            assert!(
                result.is_ok(),
                "{id}: the core fixture producer failed: {:?}",
                result.as_ref().err()
            );
            let envelope = LiveRead::from_status(result, FIXED_EPOCH_MS)
                .expect("a fixture envelope is never cancelled");
            assert_eq!(
                pack.status[id], envelope,
                "{id}: not the reader's own answer"
            );
        }

        for (scene, id) in [
            (ui::TopScene::CpuOvercommitted, "top-cpu-overcommitted"),
            (ui::TopScene::NotReadyCordoned, "top-not-ready-cordoned"),
        ] {
            let result = ui::top(scene);
            assert!(
                result.is_ok(),
                "{id}: the core fixture producer failed: {:?}",
                result.as_ref().err()
            );
            let envelope = LiveRead::from_top(result, FIXED_EPOCH_MS)
                .expect("a fixture envelope is never cancelled");
            assert_eq!(pack.top[id], envelope, "{id}: not the reader's own answer");
        }
        for (scene, id) in [
            (ui::TopScene::Forbidden, "top-forbidden"),
            (ui::TopScene::Unauthorized, "top-unauthorized"),
            (ui::TopScene::Unreachable, "top-unreachable"),
        ] {
            let result = ui::top(scene);
            assert!(
                result.is_err(),
                "{id}: the scripted read must stay an error"
            );
            let envelope = LiveRead::from_top(result, FIXED_EPOCH_MS)
                .expect("a fixture envelope is never cancelled");
            assert_eq!(
                pack.top[id], envelope,
                "{id}: not the constructor's own projection"
            );
            assert!(
                envelope.report.is_none(),
                "{id}: an error read fabricates no report"
            );
        }

        for (scene, id) in [
            (ui::PlatformScene::Rich, "platform-rich"),
            (
                ui::PlatformScene::LegacyRollback,
                "platform-legacy-rollback",
            ),
        ] {
            let result = ui::platform(scene, now);
            assert!(
                result.is_ok(),
                "{id}: the core fixture producer failed: {:?}",
                result.as_ref().err()
            );
            let envelope = LiveRead::from_platform(result, FIXED_EPOCH_MS)
                .expect("a fixture envelope is never cancelled");
            assert_eq!(
                pack.platform[id], envelope,
                "{id}: not the reader's own answer"
            );
        }

        for suffix in CTOR_SUFFIXES {
            let id = format!("status-ctor-{suffix}");
            assert_eq!(
                pack.status[&id],
                status_ctor_envelope(suffix),
                "{id}: not the constructor's own projection"
            );
        }
        for suffix in CTOR_SUFFIXES {
            let id = format!("top-ctor-{suffix}");
            assert_eq!(
                pack.top[&id],
                top_ctor_envelope(suffix),
                "{id}: not the constructor's own projection"
            );
        }
        for suffix in CTOR_SUFFIXES {
            let id = format!("platform-ctor-{suffix}");
            assert_eq!(
                pack.platform[&id],
                platform_ctor_envelope(suffix),
                "{id}: not the constructor's own projection"
            );
        }
        for suffix in ["unreachable", "unauthorized"] {
            let id = format!("platform-ctor-{suffix}");
            assert_eq!(
                pack.platform[&id],
                platform_ctor_envelope(suffix),
                "{id}: not the constructor's own projection"
            );
        }

        // Genuine reader facts, pinned on the pack's own entries: the pending approvals
        // count, the refused credential's failing verdict with its full report, and the
        // over-committed line's negative free half — computed by the core, never a
        // fixture literal.
        let pending = pack.status["status-approvals-pending"]
            .report
            .as_ref()
            .expect("a reached read carries its report");
        assert_eq!(pending.summary.approvals, Some(2));
        assert_eq!(pending.summary.health, Health::Attention);
        let unauthorized = pack.status["status-unauthorized"]
            .report
            .as_ref()
            .expect("a first 401 still carries its full report");
        assert_eq!(unauthorized.summary.health, Health::Failing);
        assert!(matches!(
            unauthorized.reach,
            ClusterReach::Unauthorized { .. }
        ));
        let overcommitted = pack.top["top-cpu-overcommitted"]
            .report
            .as_ref()
            .expect("a reached read carries its report");
        let TopRead::Report { report } = overcommitted else {
            panic!("expected a report, got {overcommitted:?}")
        };
        assert_eq!(report.nodes[0].cpu.free(), Some(-600));
    }

    /// The projectionOnly metadata: exactly the constructor-only ids per family, sorted,
    /// the original `top-store-refused` envelope-only refusal included, the three
    /// genuine top reader errors never marked. Every listed answer carries no report,
    /// and the families' reach tags stay honest: all eight on status and platform, the
    /// seven possible ones on top — no top answer can be `NotBootstrapped`, because
    /// every successful top outcome is `Reached` and no core error maps there.
    #[test]
    fn projection_only_lists_exact_ids_and_carries_no_reports() {
        let pack = build_pack();

        let status_ids = &pack.projection_only["status"];
        let top_ids = &pack.projection_only["top"];
        let platform_ids = &pack.projection_only["platform"];
        assert_eq!(
            pack.projection_only.len(),
            3,
            "the three read families, no fourth"
        );
        assert_eq!(
            status_ids.as_slice(),
            [
                "status-ctor-failed",
                "status-ctor-no-cluster-not-cached",
                "status-ctor-no-cluster-not-provisioned",
                "status-ctor-store-refused",
                "status-ctor-tool-missing",
            ]
        );
        assert_eq!(
            top_ids.as_slice(),
            [
                "top-ctor-failed",
                "top-ctor-no-cluster-not-cached",
                "top-ctor-no-cluster-not-provisioned",
                "top-ctor-store-refused",
                "top-ctor-tool-missing",
                "top-store-refused",
            ]
        );
        assert_eq!(
            platform_ids.as_slice(),
            [
                "platform-ctor-failed",
                "platform-ctor-no-cluster-not-cached",
                "platform-ctor-no-cluster-not-provisioned",
                "platform-ctor-store-refused",
                "platform-ctor-tool-missing",
                "platform-ctor-unauthorized",
                "platform-ctor-unreachable",
            ]
        );

        for id in status_ids {
            let envelope = &pack.status[id];
            assert!(
                envelope.report.is_none(),
                "{id}: a projection fabricates no report"
            );
            assert_eq!(envelope.at, FIXED_EPOCH_MS, "{id}");
        }
        for id in top_ids {
            let envelope = &pack.top[id];
            assert!(
                envelope.report.is_none(),
                "{id}: a projection fabricates no report"
            );
            assert_eq!(envelope.at, FIXED_EPOCH_MS, "{id}");
        }
        for id in platform_ids {
            let envelope = &pack.platform[id];
            assert!(
                envelope.report.is_none(),
                "{id}: a projection fabricates no report"
            );
            assert_eq!(envelope.at, FIXED_EPOCH_MS, "{id}");
        }

        for id in ["top-forbidden", "top-unauthorized", "top-unreachable"] {
            assert!(
                !top_ids.contains(&id.to_string()),
                "{id}: a genuine reader error is not constructor-only"
            );
        }

        let mut status_tags = BTreeSet::new();
        for envelope in pack.status.values() {
            status_tags.insert(tag_of(&envelope.reach));
        }
        let mut top_tags = BTreeSet::new();
        for (id, envelope) in &pack.top {
            assert!(
                !matches!(envelope.reach, ClusterReach::NotBootstrapped),
                "{id}: no top answer can be not_bootstrapped"
            );
            top_tags.insert(tag_of(&envelope.reach));
        }
        let mut platform_tags = BTreeSet::new();
        for envelope in pack.platform.values() {
            platform_tags.insert(tag_of(&envelope.reach));
        }
        let all: BTreeSet<&str> = BTreeSet::from([
            "reached",
            "not_bootstrapped",
            "no_cluster",
            "store_refused",
            "tool_missing",
            "unreachable",
            "unauthorized",
            "failed",
        ]);
        let all_but_boot: BTreeSet<&str> = all
            .iter()
            .copied()
            .filter(|tag| *tag != "not_bootstrapped")
            .collect();
        assert_eq!(status_tags, all, "status samples all eight possible tags");
        assert_eq!(
            top_tags, all_but_boot,
            "top samples the seven tags a real top read can reach"
        );
        assert_eq!(
            platform_tags, all,
            "platform samples all eight possible tags"
        );
    }

    /// The honest answer slots: a first 401 or a dead cluster still carries its full
    /// status report, the two no-answer tops carry their exact outcomes `Reached`, the
    /// bootstrap answer keeps its report with `stack` present-null on the wire, and
    /// every constructor-only projection's `report` key is present and null — an
    /// absence, never a missing key.
    #[test]
    fn honest_report_slots_and_null_keys_are_preserved() {
        let pack = build_pack();

        for id in ["status-unauthorized", "status-unreachable"] {
            let envelope = &pack.status[id];
            let report = envelope
                .report
                .as_ref()
                .unwrap_or_else(|| panic!("{id}: the read's own full report is carried"));
            assert_eq!(report.target.name, "fixture-prod", "{id}");
        }

        let no_nodes = &pack.top["top-no-nodes"];
        assert_eq!(no_nodes.reach, ClusterReach::Reached);
        assert_eq!(no_nodes.report.as_ref(), Some(&TopRead::NoNodes));
        let no_list = &pack.top["top-no-node-list"];
        assert_eq!(no_list.reach, ClusterReach::Reached);
        assert_eq!(no_list.report.as_ref(), Some(&TopRead::NoNodeList));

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
        assert_eq!(
            wire.get("report").and_then(|report| report.get("stack")),
            Some(&Value::Null),
            "present and null, not a missing key"
        );

        for id in &pack.projection_only["status"] {
            let wire = serde_json::to_value(&pack.status[id]).expect("the envelope serializes");
            assert_eq!(
                wire.get("report"),
                Some(&Value::Null),
                "{id}: present and null, not a missing key"
            );
        }
        for id in &pack.projection_only["top"] {
            let wire = serde_json::to_value(&pack.top[id]).expect("the envelope serializes");
            assert_eq!(
                wire.get("report"),
                Some(&Value::Null),
                "{id}: present and null, not a missing key"
            );
        }
        for id in &pack.projection_only["platform"] {
            let wire = serde_json::to_value(&pack.platform[id]).expect("the envelope serializes");
            assert_eq!(
                wire.get("report"),
                Some(&Value::Null),
                "{id}: present and null, not a missing key"
            );
        }
    }

    /// A cancel is the caller's error, never a fixture answer: all three constructors
    /// return it unchanged, and the pack's `failed` projections are the core's own
    /// `Failed` classification of a real synthetic error — not a cancelled read wearing
    /// a fixture tag.
    #[test]
    fn a_cancellation_stays_an_error_and_never_becomes_a_fixture() {
        assert!(matches!(
            LiveRead::<StatusReport>::from_status(Err(CoreError::Cancelled), FIXED_EPOCH_MS),
            Err(CoreError::Cancelled)
        ));
        assert!(matches!(
            LiveRead::<TopRead>::from_top(Err(CoreError::Cancelled), FIXED_EPOCH_MS),
            Err(CoreError::Cancelled)
        ));
        assert!(matches!(
            LiveRead::<PlatformReport>::from_platform(Err(CoreError::Cancelled), FIXED_EPOCH_MS),
            Err(CoreError::Cancelled)
        ));

        let pack = build_pack();
        assert!(matches!(
            &pack.status["status-ctor-failed"].reach,
            ClusterReach::Failed { .. }
        ));
        assert!(matches!(
            &pack.top["top-ctor-failed"].reach,
            ClusterReach::Failed { .. }
        ));
        assert!(matches!(
            &pack.platform["platform-ctor-failed"].reach,
            ClusterReach::Failed { .. }
        ));
    }

    /// The pair is one truth twice: the TS literal embeds the very pretty body, the JSON
    /// artifact's newline sits outside the literal, both parse back to exactly the
    /// pack's own wire value, two independent builds agree byte for byte, and the
    /// double-quoted import names the rendered pack type.
    #[test]
    fn paired_artifacts_cut_one_body_twice_and_stay_byte_stable() {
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
        assert!(
            TS_IMPORT_LINE
                .starts_with("import type { H1ScreenFixtures } from \"../H1ScreenFixtures\";"),
            "the import is the double-quoted relative one: {TS_IMPORT_LINE:?}"
        );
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

    /// The fence is the access pack's own sample, not a second authored literal: the
    /// exact source-neutral sentence, no help, causes or fields, no CLI command in the
    /// copy — and the constructor-only projections' error shapes come from the core's
    /// own projection of the fresh error, never a detail inserted here. The brand's
    /// capitalised name is no lowercase CLI word: the neutrality ban on the fence copy
    /// stays case-sensitive by design.
    #[test]
    fn the_fence_is_the_access_packs_own_source_neutral_sample() {
        let pack = build_pack();
        let access = crate::h1_access_fixtures::build_pack();
        assert_eq!(
            pack.fence, access.fence,
            "the fence is reused, never re-authored"
        );
        assert_eq!(
            pack.target, access.target,
            "the target is reused, never re-authored"
        );

        let fence = &pack.fence;
        assert_eq!(
            fence.code.as_deref(),
            Some("apprafter::desktop::outside_sandbox")
        );
        assert_eq!(
            fence.message,
            "This development build reads clusters only of a store inside APPRAFTER_SANDBOX."
        );
        assert_eq!(fence.help, None);
        assert!(fence.causes.is_empty());
        assert!(fence.fields.is_empty());
        assert!(
            !fence.message.contains('`'),
            "no CLI command in the copy: {fence:?}"
        );
        let copy = fence.message.to_lowercase();
        for word in ["install", "command", "run"] {
            assert!(
                !copy.contains(word),
                "the fence copy says {word:?}: {fence:?}"
            );
        }
        assert!(
            fence.message.contains("APPRAFTER_SANDBOX"),
            "the capitalised brand phrase stays: {fence:?}"
        );

        // The constructor-only projection carries the core's own projection of the value
        // the fresh error held — checked against a fresh rebuild, so nothing here
        // inserts a detail the core did not project.
        let fresh = LiveRead::<PlatformReport>::from_platform(
            Err(CoreError::Kube {
                kind: KubeErrorKind::Unreachable,
                detail: UNREACHABLE_DETAIL.to_string(),
            }),
            FIXED_EPOCH_MS,
        )
        .expect("a fixture envelope is never cancelled");
        assert_eq!(pack.platform["platform-ctor-unreachable"], fresh);
        let ClusterReach::Unreachable { error } = &fresh.reach else {
            panic!("expected unreachable, got {:?}", fresh.reach)
        };
        assert_eq!(
            error.fields.get("kind").and_then(Value::as_str),
            Some("unreachable")
        );
        assert!(error.message.contains(UNREACHABLE_DETAIL), "{error:?}");
    }
}
