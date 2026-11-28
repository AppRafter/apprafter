// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! Live reads as the webview sees them (D.5-g): an answer even when the read failed.
//!
//! Every read the desktop makes over a target's cluster — `status`, `top`, `platform
//! status`, and the D.6 application reads (`app list`, `app status`) — becomes a
//! [`LiveRead`]: what the cluster made of the read, the report when
//! there is one, and nothing invented when there is not (§4.12: a failed read is an
//! answer — its Core-classified reach with no report — and only a cancel is the command's
//! error). `node status` keeps the existing async lifecycle: its typed result is
//! [`NodeStatusOutcome`]. No reader runs here: these are pure projections of results the
//! desktop already has.

use apprafter_core::apps::{AppListRow, NamedRegistration};
use apprafter_core::cluster::ClusterReach;
use apprafter_core::error::{CoreError, CoreResult};
use apprafter_core::node::NodeStatus;
use apprafter_core::op::Outcome;
use apprafter_core::platform::PlatformReport;
use apprafter_core::status::StatusReport;
use apprafter_core::top::TopRead;
use serde::{Deserialize, Serialize};

/// Names one live read across IPC (D.5-g), so a page can tell its own read's answer from
/// another's. Ids stay below 2^53, so a JavaScript `number` holds them exactly (ts-rs:
/// `number`). On the wire it is the bare number both ways: serde_json writes and reads a
/// newtype struct as its inner value. No `#[serde(transparent)]`: ts-rs cannot parse it
/// and warns on every build.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct ReadId(pub u64);

/// One live read's answer (§4.12, D.5-g). `reach` is what the read made of the cluster —
/// Core's own classification, carried unchanged. `report` is the read's report; `None`
/// only when the read did not answer, and then `reach` says why — never a fabricated
/// header or report. `at` is the caller's receipt time in epoch milliseconds, carried
/// exactly as given whatever the read made of the cluster; no clock is consulted here.
/// Built only through the per-read constructors: a `status` read's [`LiveRead::<StatusReport>::from_status`],
/// a `top` read's [`LiveRead::<TopRead>::from_top`], a `platform status` read's
/// [`LiveRead::<PlatformReport>::from_platform`].
#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct LiveRead<T> {
    pub reach: ClusterReach,
    pub report: Option<T>,
    /// The caller's epoch milliseconds.
    pub at: u64,
}

/// `node status`'s typed result over the existing async [`OpId`](crate::OpId) /
/// [`OpEvent`](crate::OpEvent) lifecycle: what a finished node operation carries. The
/// event on the wire stays `Outcome` of a JSON value; this is the Rust half's type. There
/// is no node `LiveRead` endpoint and no new event tag.
pub type NodeStatusOutcome = Outcome<NodeStatus>;

/// The one error mapping behind all three constructors (§4.12): a read that did not
/// answer is still an answer — its [`ClusterReach::from_error`] classification with no
/// report, at the same receipt time — and only a cancel is the command's error, never a
/// reach. No Core reader, clock or store is touched: `result` arrives already made.
fn projected<T>(
    result: CoreResult<T>,
    at: u64,
    reach_of: impl Fn(&T) -> ClusterReach,
) -> CoreResult<LiveRead<T>> {
    match result {
        Ok(report) => Ok(LiveRead {
            reach: reach_of(&report),
            report: Some(report),
            at,
        }),
        Err(e) => LiveRead::from_error_ref(&e, at),
    }
}

impl<T> LiveRead<T> {
    /// The failure half of the one mapping, borrowed (WI-813): the registry's shared
    /// run result carries its error as an `Arc<CoreError>` — already coalesced for
    /// every consumer, so it cannot move out (no `Arc::try_unwrap`, no rebuilt
    /// diagnostics). The exact same answer as the owned constructors' `Err` arm: a
    /// cancel stays the command's `Err(CoreError::Cancelled)`, never a reach; any
    /// other failure is [`ClusterReach::from_error`]'s classification with no report,
    /// at the same receipt time.
    pub fn from_error_ref(error: &CoreError, at: u64) -> CoreResult<Self> {
        if matches!(error, CoreError::Cancelled) {
            return Err(CoreError::Cancelled);
        }
        Ok(LiveRead {
            reach: ClusterReach::from_error(error),
            report: None,
            at,
        })
    }
}

impl LiveRead<StatusReport> {
    /// A `status` read's envelope: the report's own reach — the local half's failure
    /// included, classified by Core — and a failed read's reach with no report. A header
    /// error arrives as `Err` before any report exists; nothing is fabricated for it.
    pub fn from_status(result: CoreResult<StatusReport>, at: u64) -> CoreResult<Self> {
        projected(result, at, |report| report.reach.clone())
    }
}

impl LiveRead<TopRead> {
    /// A `top` read's envelope: all three honest outcomes mean the cluster answered —
    /// reached, with the exact outcome, the no-node cases included.
    pub fn from_top(result: CoreResult<TopRead>, at: u64) -> CoreResult<Self> {
        projected(result, at, |read| match read {
            TopRead::Report { .. } | TopRead::NoNodeList | TopRead::NoNodes => {
                ClusterReach::Reached
            }
        })
    }
}

impl LiveRead<PlatformReport> {
    /// A `platform status` read's envelope: a stack means the cluster answered; none
    /// means it answered and holds no PlatformStack yet (bootstrap has not finished,
    /// B78's `not_bootstrapped`) — the report carried either way.
    pub fn from_platform(result: CoreResult<PlatformReport>, at: u64) -> CoreResult<Self> {
        projected(result, at, |report| match report.stack {
            Some(_) => ClusterReach::Reached,
            None => ClusterReach::NotBootstrapped,
        })
    }
}

impl LiveRead<Vec<AppListRow>> {
    /// An `app list` read's envelope (D.6, WI-1053): `Ok` means the cluster answered
    /// the one scoped registration list — `Reached`, an empty list included, whose
    /// wire report is `[]`, never a null standing in for it — and every failure is
    /// the one mapping's classified reach with no report. The rows move whole, in
    /// the order the cluster listed them; nothing is filtered, sorted or rebuilt
    /// here. A cancel stays the command's error, never a reach.
    pub fn from_apps(result: CoreResult<Vec<AppListRow>>, at: u64) -> CoreResult<Self> {
        projected(result, at, |_| ClusterReach::Reached)
    }
}

impl LiveRead<NamedRegistration> {
    /// An `app status` read's envelope (D.6, WI-1057): `Ok` means the read of the
    /// exact named registration answered — `Reached`, `Missing` included, because
    /// the exact get answered and found nothing (a reached report, never a transport
    /// failure and never a fabricated empty status). The whole typed answer moves
    /// whole: a partial child answer (one workload fact refused) stays inside the
    /// report, exactly as Core made it; nothing is rebuilt here. A cancel stays the
    /// command's error, never a reach.
    pub fn from_app_status(result: CoreResult<NamedRegistration>, at: u64) -> CoreResult<Self> {
        projected(result, at, |_| ClusterReach::Reached)
    }
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, BTreeSet};

    use apprafter_core::apps::{
        CrFacts, PodFacts, RegistrationStatus, SelectedWorkload, SiblingFacts, WorkloadDetail,
        WorkloadRef,
    };
    use apprafter_core::cluster::NoClusterWhy;
    use apprafter_core::kube::KubeErrorKind;
    use apprafter_core::node::SwapProvisionState;
    use apprafter_core::platform::{
        BackupFacts, ClusterDefaults, Components, PlatformDetail, PlatformStackView, Versions,
    };
    use apprafter_core::rollup::AppRollup;
    use apprafter_core::status::{Health, Section, StatusSummary, TargetHeader};
    use apprafter_core::top::{TopReport, Totals};
    use apprafter_core::UiError;
    use serde_json::json;

    use super::*;

    /// One Core projection to refuse with: a 403-shaped kube failure, the section's and
    /// the read's own sentence.
    fn ui_error() -> UiError {
        UiError {
            code: Some("apprafter::cluster::kube_failed".into()),
            message: "the cluster API request failed (forbidden): the app list".into(),
            help: None,
            causes: vec![],
            fields: BTreeMap::new(),
        }
    }

    /// A full status report, typed field by field: `reach` and the apps section given,
    /// every cluster section not asked and every count unknown — what a read that never
    /// got past the local half reports.
    fn status_report(reach: ClusterReach, apps: Section<AppRollup>) -> StatusReport {
        StatusReport {
            target: TargetHeader {
                name: "prod".into(),
                cluster_name: Some("prod cluster".into()),
                tier: None,
                provider: None,
            },
            reach,
            platform: Section::NotChecked,
            backups: None,
            apps,
            plans: Section::NotChecked,
            summary: StatusSummary {
                health: Health::Unknown,
                approvals: None,
                problem_apps: None,
                platform_version: None,
                upgrade_available: None,
                node_disk_pressure: false,
            },
        }
    }

    /// An empty top report, typed field by field: the envelope pins the outcome, not the
    /// table's contents.
    fn top_report() -> TopReport {
        TopReport {
            nodes: Vec::new(),
            buckets: Vec::new(),
            total: Totals {
                pods: 0,
                cpu_request: 0,
                cpu_use: None,
                mem_request: 0,
                mem_use: None,
                disk_request: 0,
                disk_use: None,
            },
            unscheduled: 0,
            unsampled_usage: 0,
            unsampled_disk: 0,
            other_namespaces: Vec::new(),
            cpu_mem_absent: None,
            disk_absent: None,
        }
    }

    /// A minimal read stack, typed field by field.
    fn platform_detail() -> PlatformDetail {
        PlatformDetail {
            view: PlatformStackView {
                versions: Versions {
                    current: Some("v1.2.3".into()),
                    target: None,
                    available: None,
                    last_upstream_check: None,
                },
                conditions: Vec::new(),
                backups: BackupFacts {
                    enabled: true,
                    operator_reports: true,
                    last_prune: None,
                },
            },
            tier: Some(4),
            channel: Some("stable".into()),
            pin: None,
            auto_upgrade: Some(true),
            history: Vec::new(),
            components: Components {
                versions_reported: true,
                rows: Vec::new(),
            },
            defaults: ClusterDefaults::default(),
        }
    }

    #[test]
    fn a_read_id_is_a_bare_number_both_ways() {
        assert_eq!(serde_json::to_string(&ReadId(7)).unwrap(), "7");
        assert_eq!(serde_json::from_str::<ReadId>("7").unwrap(), ReadId(7));
    }

    #[test]
    fn an_envelope_carries_its_reach_report_and_receipt_time() {
        // The generic envelope, wired with an honest top read: the reach's tag, the
        // report's own wire shape, and `at` a JSON number of milliseconds — no string,
        // no pruning.
        let envelope: LiveRead<TopRead> = LiveRead {
            reach: ClusterReach::Reached,
            report: Some(TopRead::NoNodes),
            at: 1_759_000_000_000,
        };
        assert_eq!(
            serde_json::to_string(&envelope).unwrap(),
            r#"{"reach":{"status":"reached"},"report":{"status":"no_nodes"},"at":1759000000000}"#
        );
        let v = serde_json::to_value(&envelope).unwrap();
        assert!(v["at"].is_u64(), "{v}");
    }

    #[test]
    fn a_successful_status_keeps_the_reports_own_reach_sections_and_counts() {
        // A read that never opened the cluster: the store's own refusal as the reach,
        // every cluster section not checked and every count unknown — all carried
        // unchanged, at the same receipt time.
        let refused = status_report(
            ClusterReach::StoreRefused { error: ui_error() },
            Section::NotChecked,
        );
        let envelope = LiveRead::<StatusReport>::from_status(Ok(refused.clone()), 42).unwrap();
        assert_eq!(
            envelope.reach,
            ClusterReach::StoreRefused { error: ui_error() }
        );
        assert_eq!(envelope.report.as_ref(), Some(&refused));
        assert_eq!(envelope.at, 42);
        // A reached read whose apps section alone was refused: the section's own refusal
        // stays the section's, the outer reach stays the report's own.
        let reached = status_report(
            ClusterReach::Reached,
            Section::NotRead { error: ui_error() },
        );
        let envelope = LiveRead::<StatusReport>::from_status(Ok(reached.clone()), 43).unwrap();
        assert_eq!(envelope.reach, ClusterReach::Reached);
        assert_eq!(envelope.report.as_ref(), Some(&reached));
        assert_eq!(envelope.at, 43);
    }

    #[test]
    fn a_failed_status_read_answers_with_a_core_mapped_reach_and_no_report() {
        // The header never found the target: nothing is fabricated for it — the answer is
        // Core's own classification of the failure, at the same receipt time.
        let envelope = LiveRead::<StatusReport>::from_status(
            Err(CoreError::TargetNotFound {
                name: "prod".into(),
                available: vec![],
            }),
            1_759_000_000_000,
        )
        .unwrap();
        assert!(envelope.report.is_none(), "{envelope:?}");
        assert_eq!(envelope.at, 1_759_000_000_000);
        let ClusterReach::Failed { error } = envelope.reach else {
            panic!(
                "expected the Core-mapped failure reach, got {:?}",
                envelope.reach
            );
        };
        assert_eq!(error.code.as_deref(), Some("apprafter::target::not_found"));
        assert_eq!(error.fields["name"], json!("prod"));
    }

    #[test]
    fn a_failed_top_read_maps_every_refusal_through_the_one_core_classifier() {
        let at = 1_759_000_000_000;
        // No server for the target.
        let no_cluster = LiveRead::<TopRead>::from_top(
            Err(CoreError::NoCluster {
                target: "prod".into(),
                why: NoClusterWhy::NotProvisioned,
            }),
            at,
        )
        .unwrap();
        assert_eq!(
            no_cluster.reach,
            ClusterReach::NoCluster {
                why: NoClusterWhy::NotProvisioned
            }
        );
        assert!(no_cluster.report.is_none(), "{no_cluster:?}");
        assert_eq!(no_cluster.at, at);
        // A 401: the cached credentials no longer open the cluster.
        let unauthorized = LiveRead::<TopRead>::from_top(
            Err(CoreError::Kube {
                kind: KubeErrorKind::Unauthorized,
                detail: "401".into(),
            }),
            at,
        )
        .unwrap();
        assert!(unauthorized.report.is_none(), "{unauthorized:?}");
        assert_eq!(unauthorized.at, at);
        let ClusterReach::Unauthorized { error } = unauthorized.reach else {
            panic!("expected unauthorized, got {:?}", unauthorized.reach);
        };
        assert_eq!(
            error.code.as_deref(),
            Some("apprafter::cluster::kube_failed")
        );
        // The target store refused its secrets: the store's own sentence, never "can't
        // reach".
        let refused = LiveRead::<TopRead>::from_top(
            Err(CoreError::AgeKeyMissing {
                path: "/store/age.key".into(),
            }),
            at,
        )
        .unwrap();
        assert!(refused.report.is_none(), "{refused:?}");
        assert_eq!(refused.at, at);
        let ClusterReach::StoreRefused { error } = refused.reach else {
            panic!("expected store refused, got {:?}", refused.reach);
        };
        assert_eq!(
            error.code.as_deref(),
            Some("apprafter::secrets::age_key_missing")
        );
    }

    /// A cancel propagates from every read and never becomes a reach (§4.12).
    #[test]
    fn a_cancel_propagates_from_all_reads_and_never_becomes_a_reach() {
        let results = [
            LiveRead::<StatusReport>::from_status(Err(CoreError::Cancelled), 7)
                .map(|envelope| format!("{envelope:?}")),
            LiveRead::<TopRead>::from_top(Err(CoreError::Cancelled), 7)
                .map(|envelope| format!("{envelope:?}")),
            LiveRead::<PlatformReport>::from_platform(Err(CoreError::Cancelled), 7)
                .map(|envelope| format!("{envelope:?}")),
            LiveRead::<Vec<AppListRow>>::from_apps(Err(CoreError::Cancelled), 7)
                .map(|envelope| format!("{envelope:?}")),
            LiveRead::<NamedRegistration>::from_app_status(Err(CoreError::Cancelled), 7)
                .map(|envelope| format!("{envelope:?}")),
        ];
        for result in results {
            match result {
                Ok(envelope) => panic!("a cancelled read fabricated an answer: {envelope:?}"),
                Err(e) => assert!(matches!(e, CoreError::Cancelled), "{e:?}"),
            }
        }
    }

    /// One typed `app list` row, whole: the registration's own facts, nothing
    /// else — what the projection moves and the wire carries.
    fn app_row(name: &str) -> AppListRow {
        AppListRow {
            name: Some(name.to_string()),
            env: Some("prod".into()),
            destination_namespace: Some("web".into()),
            workloads: Some(2),
            repo: Some("host.example/repo".into()),
            sync: Some("Synced".into()),
            health: apprafter_core::apps::Health::Bundle {
                fold: apprafter_core::apps::BundleHealth {
                    worst: "Healthy".into(),
                    worst_count: 2,
                    total: 2,
                    pinned: 0,
                },
            },
        }
    }

    #[test]
    fn an_app_list_read_moves_its_rows_whole_and_an_empty_list_is_an_empty_array() {
        let at = 1_759_000_000_000;
        // The cluster answered: Reached, the rows in the order the cluster listed
        // them, the receipt time carried exactly.
        let rows = vec![app_row("web"), app_row("api")];
        let envelope = LiveRead::from_apps(Ok(rows.clone()), at).unwrap();
        assert_eq!(envelope.reach, ClusterReach::Reached, "{envelope:?}");
        assert_eq!(envelope.report.as_ref(), Some(&rows), "{envelope:?}");
        assert_eq!(envelope.at, at);
        // A healthy empty list is the read's answer: the wire report is [], never
        // a null standing in for it and never a missing key.
        let empty = LiveRead::<Vec<AppListRow>>::from_apps(Ok(Vec::new()), at).unwrap();
        assert!(
            empty.report.as_ref().is_some_and(Vec::is_empty),
            "{empty:?}"
        );
        let v = serde_json::to_value(&empty).unwrap();
        assert_eq!(v["report"], json!([]), "{v}");
        assert_eq!(v["reach"], json!({"status": "reached"}), "{v}");
    }

    #[test]
    fn a_failed_app_list_read_answers_a_classified_reach_with_no_report() {
        let at = 1_759_000_000_000;
        // A 403: the cluster answered the request with a refusal — the read's own
        // Core classification, no report, never an empty table.
        let envelope = LiveRead::from_apps(
            Err(CoreError::Kube {
                kind: KubeErrorKind::Forbidden,
                detail: "403".into(),
            }),
            at,
        )
        .unwrap();
        assert!(envelope.report.is_none(), "{envelope:?}");
        assert_eq!(envelope.at, at);
        let ClusterReach::Failed { error } = envelope.reach else {
            panic!("expected the failed reach, got {:?}", envelope.reach);
        };
        assert_eq!(
            error.code.as_deref(),
            Some("apprafter::cluster::kube_failed")
        );
        // Unreachable keeps its own reach: the distinctions stay Core's own.
        let unreachable = LiveRead::from_apps(
            Err(CoreError::Kube {
                kind: KubeErrorKind::Unreachable,
                detail: "no answer within 12 s".into(),
            }),
            at,
        )
        .unwrap();
        assert!(unreachable.report.is_none(), "{unreachable:?}");
        assert!(matches!(
            unreachable.reach,
            ClusterReach::Unreachable { .. }
        ));
    }

    /// One typed registration answer with a PARTIAL child read (WI-1057): the
    /// primary's facts given, the drill-in's CR found and its pods refused —
    /// exactly what a reached report carries whole, the refusal the child's own.
    fn registration_with_partial_child() -> NamedRegistration {
        NamedRegistration::Found {
            status: Box::new(RegistrationStatus {
                row: app_row("web-prod"),
                application: Some("web".into()),
                workloads: vec![WorkloadRef {
                    namespace: Some("web".into()),
                    name: "web".into(),
                }],
                siblings: SiblingFacts::Unlabelled,
                selected: SelectedWorkload::Read {
                    detail: WorkloadDetail {
                        workload: WorkloadRef {
                            namespace: Some("web".into()),
                            name: "web".into(),
                        },
                        cr: CrFacts::Found {
                            phase: Some("Ready".into()),
                        },
                        pods: PodFacts::Failed {
                            reason: KubeErrorKind::Unreachable,
                        },
                    },
                },
            }),
        }
    }

    #[test]
    fn an_app_status_read_answers_whole_and_a_missing_stays_a_reached_report() {
        let at = 1_759_000_000_000;
        // Missing IS a reached answer: the exact get answered and found nothing.
        // The report carries it; the reach stays reached; nothing is fabricated
        // and nothing is reclassified as a transport failure.
        let envelope =
            LiveRead::<NamedRegistration>::from_app_status(Ok(NamedRegistration::Missing), at)
                .unwrap();
        assert_eq!(envelope.reach, ClusterReach::Reached, "{envelope:?}");
        assert_eq!(
            envelope.report,
            Some(NamedRegistration::Missing),
            "{envelope:?}"
        );
        assert_eq!(envelope.at, at);
        let v = serde_json::to_value(&envelope).unwrap();
        assert_eq!(v["report"], json!({ "registration": "missing" }), "{v}");
        assert_eq!(v["reach"], json!({ "status": "reached" }), "{v}");
    }

    #[test]
    fn an_app_status_read_moves_a_partial_child_answer_whole() {
        let at = 1_759_000_000_000;
        let answer = registration_with_partial_child();
        let envelope = LiveRead::<NamedRegistration>::from_app_status(Ok(answer.clone()), at)
            .expect("a reached report is the envelope");
        assert_eq!(envelope.reach, ClusterReach::Reached, "{envelope:?}");
        assert_eq!(envelope.report.as_ref(), Some(&answer), "{envelope:?}");
        assert_eq!(envelope.at, at);
        // The refused pod read stays the CHILD fact's own, inside the report —
        // never the envelope's reach, never dropped, never rebuilt.
        let v = serde_json::to_value(&envelope).unwrap();
        assert_eq!(v["report"]["registration"], json!("found"), "{v}");
        let selected = &v["report"]["status"]["selected"];
        assert_eq!(selected["selected"], json!("read"), "{v}");
        assert_eq!(
            selected["detail"]["cr"],
            json!({ "cr": "found", "phase": "Ready" }),
            "{v}"
        );
        assert_eq!(selected["detail"]["pods"]["kind"], json!("failed"), "{v}");
    }

    #[test]
    fn a_failed_app_status_read_answers_a_classified_reach_and_a_cancel_is_the_error() {
        let at = 1_759_000_000_000;
        // A 403: the cluster answered the request with a refusal — the read's
        // own Core classification, no report, never a Missing standing in for it.
        let envelope = LiveRead::<NamedRegistration>::from_app_status(
            Err(CoreError::Kube {
                kind: KubeErrorKind::Forbidden,
                detail: "403".into(),
            }),
            at,
        )
        .unwrap();
        assert!(envelope.report.is_none(), "{envelope:?}");
        assert_eq!(envelope.at, at);
        let ClusterReach::Failed { error } = envelope.reach else {
            panic!("expected the failed reach, got {:?}", envelope.reach);
        };
        assert_eq!(
            error.code.as_deref(),
            Some("apprafter::cluster::kube_failed")
        );
        // A cancel is the command's error, never a reach.
        match LiveRead::<NamedRegistration>::from_app_status(Err(CoreError::Cancelled), at) {
            Ok(envelope) => panic!("a cancelled read fabricated an answer: {envelope:?}"),
            Err(e) => assert!(matches!(e, CoreError::Cancelled), "{e:?}"),
        }
    }

    #[test]
    fn every_honest_top_outcome_stays_reached_and_exact() {
        let at = 1_759_000_000_000;
        let outcomes = vec![
            TopRead::NoNodeList,
            TopRead::NoNodes,
            TopRead::Report {
                report: Box::new(top_report()),
            },
        ];
        for outcome in outcomes {
            // The cluster answered for all three: reached, with the exact outcome — the
            // no-node cases included, no report folded into a reach.
            let envelope = LiveRead::<TopRead>::from_top(Ok(outcome.clone()), at).unwrap();
            assert_eq!(envelope.reach, ClusterReach::Reached);
            assert_eq!(envelope.report, Some(outcome));
            assert_eq!(envelope.at, at);
        }
    }

    #[test]
    fn a_platform_report_without_a_stack_stays_not_bootstrapped_with_its_report() {
        let at = 1_759_000_000_000;
        // The cluster answered and holds no PlatformStack: bootstrap has not finished.
        let envelope =
            LiveRead::<PlatformReport>::from_platform(Ok(PlatformReport { stack: None }), at)
                .unwrap();
        assert_eq!(envelope.reach, ClusterReach::NotBootstrapped);
        assert!(envelope.report.is_some(), "{envelope:?}");
        assert_eq!(envelope.at, at);
        // On the wire the missing stack is null, never a fabricated stack.
        let v = serde_json::to_value(&envelope).unwrap();
        assert!(v["report"]["stack"].is_null(), "{v}");
        // A read stack means the cluster answered: reached, the report carried with it.
        let envelope = LiveRead::<PlatformReport>::from_platform(
            Ok(PlatformReport {
                stack: Some(platform_detail()),
            }),
            at,
        )
        .unwrap();
        assert_eq!(envelope.reach, ClusterReach::Reached);
        assert!(envelope.report.is_some(), "{envelope:?}");
        assert_eq!(envelope.at, at);
    }

    #[test]
    fn a_failed_platform_read_carries_its_mapped_reach_and_no_report() {
        let at = 1_759_000_000_000;
        let envelope = LiveRead::<PlatformReport>::from_platform(
            Err(CoreError::Kube {
                kind: KubeErrorKind::Unreachable,
                detail: "no answer within 12 s".into(),
            }),
            at,
        )
        .unwrap();
        assert!(envelope.report.is_none(), "{envelope:?}");
        assert_eq!(envelope.at, at);
        let ClusterReach::Unreachable { error } = envelope.reach else {
            panic!("expected unreachable, got {:?}", envelope.reach);
        };
        assert_eq!(
            error.code.as_deref(),
            Some("apprafter::cluster::kube_failed")
        );
    }

    #[test]
    fn a_node_status_outcome_keeps_the_lifecycle_tags_and_no_address() {
        // The existing async lifecycle's typed result: the wire keeps the Outcome tags,
        // and NoAddress stays the honest no-address answer, its server id with it.
        let done: NodeStatusOutcome = Outcome::Completed {
            result: NodeStatus::NoAddress { server_id: 5 },
        };
        assert_eq!(
            serde_json::to_string(&done).unwrap(),
            r#"{"status":"completed","result":{"status":"no_address","serverId":5}}"#
        );
        let stopped: NodeStatusOutcome = Outcome::Cancelled {
            cleaned: vec![],
            left: vec!["pod/a".into()],
        };
        assert_eq!(
            serde_json::to_string(&stopped).unwrap(),
            r#"{"status":"cancelled","cleaned":[],"left":["pod/a"]}"#
        );
    }

    #[test]
    fn an_active_swap_state_wires_its_size_and_fabricates_nothing() {
        // An active swap whose size is unknown says null — not an empty size, and never
        // a `swapSize` key.
        let unknown = SwapProvisionState::Active { size: None };
        let v = serde_json::to_value(&unknown).unwrap();
        assert_eq!(v, json!({"status": "active", "size": null}), "{v}");
        let known = SwapProvisionState::Active {
            size: Some("2G".into()),
        };
        assert_eq!(
            serde_json::to_value(&known).unwrap(),
            json!({"status": "active", "size": "2G"})
        );
        let wire = serde_json::to_string(&known).unwrap();
        assert!(!wire.contains("swapSize"), "{wire}");
    }

    #[test]
    fn unread_sections_keep_their_own_reasons_and_missing_counts_stay_null() {
        // A reached read whose apps section alone the cluster refused, an unchecked
        // platform section and nothing measured: each section's own reason is its own,
        // the counts are null, and none of it reclassifies the outer reach.
        let report = status_report(
            ClusterReach::Reached,
            Section::NotRead { error: ui_error() },
        );
        let v = serde_json::to_value(&report).unwrap();
        assert_eq!(v["reach"], json!({"status": "reached"}), "{v}");
        assert_eq!(v["apps"]["status"], "not_read", "{v}");
        assert_eq!(
            v["apps"]["error"]["code"],
            "apprafter::cluster::kube_failed"
        );
        assert_eq!(v["platform"], json!({"status": "not_checked"}), "{v}");
        assert!(v["backups"].is_null(), "{v}");
        assert_eq!(
            v["summary"]["health"],
            json!("unknown"),
            "the report's own verdict, carried not re-derived"
        );
        assert!(v["summary"]["approvals"].is_null(), "{v}");
        assert!(v["summary"]["problemApps"].is_null(), "{v}");
        assert!(v["summary"]["platformVersion"].is_null(), "{v}");
        assert_eq!(v["summary"]["nodeDiskPressure"], json!(false));
        // The helper's own set of wire keys, once, to pin the shape.
        let keys: BTreeSet<&str> = v.as_object().unwrap().keys().map(String::as_str).collect();
        assert_eq!(
            keys,
            BTreeSet::from(["target", "reach", "platform", "backups", "apps", "plans", "summary"])
        );
    }

    #[cfg(feature = "ts")]
    #[test]
    fn the_reads_typescript_declarations_keep_numbers_nulls_and_tags() {
        use ts_rs::TS;
        let cfg = ts_rs::Config::new().with_large_int("number");
        // The id is a number, like OpId and SubscriptionId.
        let read_id = ReadId::decl(&cfg);
        assert!(read_id.contains("number"), "{read_id}");
        // The envelope stays generic: a number `at` and a nullable report; its type
        // parameter is not assumed to expand a concrete dependency here.
        let envelope = LiveRead::<TopRead>::decl(&cfg);
        assert!(envelope.contains("at: number"), "{envelope}");
        assert!(envelope.contains("report: T | null"), "{envelope}");
        // The lifecycle's generic outcome keeps its two tags — inspected on its own
        // declaration, without assuming it expands NodeStatus.
        let outcome = Outcome::<NodeStatus>::decl(&cfg);
        for tag in ["completed", "cancelled"] {
            assert!(
                outcome.contains(&format!("\"status\": \"{tag}\""))
                    || outcome.contains(&format!("status: \"{tag}\"")),
                "{tag} missing from {outcome}"
            );
        }
        // NoAddress is NodeStatus's own variant — inspected on its own declaration,
        // without assuming it expands the report's nested types.
        let node_status = NodeStatus::decl(&cfg);
        assert!(node_status.contains("no_address"), "{node_status}");
        // The swap state's wire field is `size`, nullable — not `swapSize`.
        let swap = SwapProvisionState::decl(&cfg);
        assert!(swap.contains("size: string | null"), "{swap}");
        assert!(!swap.contains("swapSize"), "{swap}");
        // The app list row's health verdict is the ROW's own AppListHealth (WI-1053):
        // the ts rename keeps the registration health out of the target-level
        // Health declaration's name — no binding collision.
        let app_row = AppListRow::decl(&cfg);
        assert!(app_row.contains("health: AppListHealth"), "{app_row}");
        assert!(!app_row.contains("health: Health"), "{app_row}");
        for decl in [&read_id, &envelope, &outcome, &node_status, &swap, &app_row] {
            assert!(!decl.contains("bigint"), "{decl}");
        }
    }
}
