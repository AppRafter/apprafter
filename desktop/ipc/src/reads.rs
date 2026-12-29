// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! Live reads as the webview sees them (D.5-g): an answer even when the read failed.
//!
//! Every read the desktop makes over a target's cluster — `status`, `top`, `platform
//! status`, and the D.6 application reads (`app list`, `app status`) — becomes a
//! [`LiveRead`]: what the cluster made of the read, the report when
//! there is one, and nothing invented when there is not (§4.12: a failed read is an
//! answer — its Core-classified reach with no report — and only a cancel is the command's
//! error). `node status` keeps the existing async lifecycle: its typed result is
//! [`NodeStatusOutcome`]. The one read that answers about no cluster at all — the
//! Add wizard's local source inspection (WI-1081) — is [`AddSourceRead`], a plain
//! report: its two observations are Core's own typed answers, no reach is invented
//! for them. No reader runs here: these are pure projections of results the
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

    pub fn from_reached(result: CoreResult<T>, at: u64) -> CoreResult<Self> {
        projected(result, at, |_| ClusterReach::Reached)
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

impl LiveRead<Vec<apprafter_core::migration::MigrationPlanRow>> {
    /// A migration-plans list read's envelope (D.7, WI-1180): `Ok` means the cluster
    /// answered the one all-namespace plan list — `Reached`, an empty list included,
    /// whose wire report is `[]`, never a null standing in for it — and every failure
    /// is the one mapping's classified reach with no report (a refusal is its own
    /// state, never dressed up as "no plans"). The rows move whole, in the order the
    /// cluster listed them, every phase included; nothing is filtered, sorted or
    /// rebuilt here. A cancel stays the command's error, never a reach.
    pub fn from_plans(
        result: CoreResult<Vec<apprafter_core::migration::MigrationPlanRow>>,
        at: u64,
    ) -> CoreResult<Self> {
        projected(result, at, |_| ClusterReach::Reached)
    }
}

impl LiveRead<apprafter_core::migration::NamedPlan> {
    /// One exact plan's read envelope (D.7, WI-1180): `Ok` means the point GET at the
    /// exact namespace+name answered — `Reached`, `Missing` included, because the
    /// exact get answered and found nothing (a vanished plan is a reached answer,
    /// never a transport failure and never a fabricated detail). The whole typed
    /// answer moves whole: absent fields stay absent, exactly as the object carried
    /// them; nothing is rebuilt here. A cancel stays the command's error, never a
    /// reach.
    pub fn from_plan(
        result: CoreResult<apprafter_core::migration::NamedPlan>,
        at: u64,
    ) -> CoreResult<Self> {
        projected(result, at, |_| ClusterReach::Reached)
    }
}

/// The Add wizard's one local source inspection (D.6, WI-1081): the two shipped
/// core reads' separate answers for the ONE explicitly chosen directory — Git
/// beside manifest, never folded into each other. A git that cannot run says so
/// ([`CheckoutSource::Unavailable`]) and leaves the manifest's answer standing; a
/// manifest whose read cannot run at all says so ([`AddSourceManifest::Unavailable`])
/// and leaves the Git facts standing. No cluster reach and no receipt ride along:
/// nothing here answers about a cluster, and the wizard re-asks rather than ages a
/// stamp. A cancelled or closed read (the page's own id, a lock, a quit) is the
/// COMMAND's error — no half of an answer crosses after it.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct AddSourceRead {
    /// The checkout's Git facts ([`apprafter_core::apps::source::CheckoutSource`]):
    /// the suggested repo URL (credential-bearing parts already cut), name,
    /// revision, detached-head flag and in-repo path — or why no read was possible.
    /// Absent facts are absent, never guesses.
    pub git: apprafter_core::apps::source::CheckoutSource,
    /// The selected project's manifest answer ([`AddSourceManifest`]): the
    /// namespace and environment picker facts, `missing` (the only scaffold
    /// verdict), `no_workload` or `unreadable` with its typed why — or why the
    /// read could not run at all.
    pub manifest: AddSourceManifest,
}

/// The manifest half of one Add-source inspection: the read's own typed verdict,
/// or the reason it could not run at all. The two are kept apart so a missing
/// `cue` or an unusable selection is never read as a verdict ABOUT the manifest —
/// and never erases the Git facts that rode in beside it.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum AddSourceManifest {
    /// The read answered — Core's own closed set
    /// ([`apprafter_core::apps::manifest_source::SelectedManifestRead`]):
    /// `missing` (and only this) may offer a scaffold, `unreadable` with its
    /// typed why never may, `no_workload` is present source with nothing to
    /// prefill, `facts` carries the two picker fields.
    Read(apprafter_core::apps::manifest_source::SelectedManifestRead),
    /// The read could not run at all ([`ManifestReadUnavailable`]): a tool or
    /// selection condition, never a verdict about the manifest.
    Unavailable(ManifestReadUnavailable),
}

/// Why the manifest read could not run at all. Closed: each variant is one
/// step of the read that can refuse before any manifest question is answered —
/// named for what failed, never the tool's own words, never a path echo.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ManifestReadUnavailable {
    /// `cue` is not on the tool search path — the toolchain's fact (doctor's),
    /// not the manifest's: a missing tool does not make a missing manifest.
    NoCue,
    /// The selection is not an absolute path to an existing directory — the
    /// caller's input, refused before any manifest question.
    InvalidSelection,
    /// The folder or the read's own scratch could not be used on disk.
    UnreadableFolder,
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, BTreeSet};

    use apprafter_core::apps::{
        ClaimFacts, ClaimNotReady, CrFacts, PodFacts, RegistrationCondition,
        RegistrationConditions, RegistrationStatus, ResourceClaimFact, SecretRefFact,
        SelectedWorkload, ServiceFact, ServiceFacts, SiblingFacts, TrackedResourceRow,
        WorkloadDetail, WorkloadRef,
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
            // The fixture pins no parent verdict: the old answer's shape.
            argo_health: None,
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
                // The demo registration is a managed `apps` row: the default
                // visibility's eligibility fact answers true (WI-1158).
                operations_eligible: true,
                siblings: SiblingFacts::Unlabelled,
                // WI-1120 literals: the echo's answer predates the revision/pin facts —
                // absent, unavailable, and serialized exactly as the old bytes.
                target_revision: None,
                sync_revision: None,
                // WI-1157: the same honest absence for the registration's own
                // diagnostics — an old answer carries none of them, and `None` is
                // absent/unknown, never a measured-empty standing in for it.
                project: None,
                source_path: None,
                argo_health: None,
                conditions: None,
                history: None,
                resources: None,
                // The overview is the COMPOSED read's fact (WI-1161): this literal is
                // the old answer's shape — absent, never a summary that ran.
                bundle: None,
                selected: SelectedWorkload::Read {
                    detail: WorkloadDetail {
                        workload: WorkloadRef {
                            namespace: Some("web".into()),
                            name: "web".into(),
                        },
                        cr: CrFacts::Found {
                            phase: Some("Ready".into()),
                            pin: None,
                            image: None,
                            // The echo's answer predates the diagnostics facts too —
                            // absent, unavailable, and serialized exactly as the old
                            // bytes.
                            diagnostics: None,
                        },
                        pods: PodFacts::Failed {
                            reason: KubeErrorKind::Unreachable,
                        },
                        // The echo's answer predates the WI-1160 resource facts too —
                        // absent, unavailable, and serialized exactly as the old bytes.
                        services: None,
                        claims: None,
                        secret_refs: None,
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
    fn an_app_status_read_moves_the_workload_resources_whole() {
        // WI-1160: the drill-in's Services, claims and secret refs cross the SAME
        // envelope, typed and whole — the wire keys are the generated TS's, and a
        // measured-empty list stays a measured-empty list.
        let answer = registration_with_resources();
        let envelope = LiveRead::<NamedRegistration>::from_app_status(Ok(answer.clone()), 42)
            .expect("a reached report is the envelope");
        assert_eq!(envelope.report.as_ref(), Some(&answer), "{envelope:?}");
        let v = serde_json::to_value(&envelope).unwrap();
        let detail = &v["report"]["status"]["selected"]["detail"];
        assert_eq!(
            detail["services"],
            json!({ "kind": "listed", "services": [
                { "name": "web", "type": "LoadBalancer", "clusterIp": "10.0.0.9",
                  "ports": ["8080/TCP", "9090/UDP"] }
            ] }),
            "{v}"
        );
        assert_eq!(
            detail["claims"],
            json!({ "kind": "listed", "claims": [
                { "name": "web-db", "provider": "pg", "ready": true, "scheduled": true,
                  "notReady": { "reason": "CapacityBound", "message": "waiting" },
                  "advisories": [], "reconcileTimeout": null,
                  "secretRef": "web-db-conn", "backing": null, "size": null }
            ] }),
            "{v}"
        );
        assert_eq!(
            detail["secretRefs"],
            json!([{ "env": "DATABASE_URL", "secret": "web-db-conn", "key": "url",
                     "scope": "base" }]),
            "{v}"
        );
    }

    #[test]
    fn a_missing_cr_read_carries_no_secret_ref_fact_on_the_wire() {
        // The CR was not there: the Services and claims reads still answer (their own
        // facts), and the bindings question was not asked — the wire carries NO
        // secretRefs key, which a renderer must read as unavailable, never as
        // "no secret bindings".
        let answer = NamedRegistration::Found {
            status: Box::new(RegistrationStatus {
                row: app_row("web-prod"),
                application: Some("web".into()),
                workloads: vec![WorkloadRef {
                    namespace: Some("team".into()),
                    name: "web".into(),
                }],
                operations_eligible: true,
                siblings: SiblingFacts::Unlabelled,
                target_revision: None,
                sync_revision: None,
                project: None,
                source_path: None,
                argo_health: None,
                conditions: None,
                history: None,
                resources: None,
                bundle: None,
                selected: SelectedWorkload::Read {
                    detail: WorkloadDetail {
                        workload: WorkloadRef {
                            namespace: Some("team".into()),
                            name: "web".into(),
                        },
                        cr: CrFacts::Missing,
                        pods: PodFacts::Listed { pods: Vec::new() },
                        services: Some(ServiceFacts::Listed {
                            services: Vec::new(),
                        }),
                        claims: Some(ClaimFacts::Listed { claims: Vec::new() }),
                        secret_refs: None,
                    },
                },
            }),
        };
        let envelope = LiveRead::<NamedRegistration>::from_app_status(Ok(answer), 42).unwrap();
        let v = serde_json::to_value(&envelope).unwrap();
        let detail = &v["report"]["status"]["selected"]["detail"];
        assert_eq!(detail["services"]["kind"], json!("listed"), "{v}");
        assert_eq!(detail["claims"]["kind"], json!("listed"), "{v}");
        assert!(
            detail.get("secretRefs").is_none(),
            "no CR, no bindings fact: {v}"
        );
    }

    /// The WI-1160 resources at full shape, on one drill-in read.
    fn registration_with_resources() -> NamedRegistration {
        NamedRegistration::Found {
            status: Box::new(RegistrationStatus {
                row: app_row("web-prod"),
                application: Some("web".into()),
                workloads: vec![WorkloadRef {
                    namespace: Some("team".into()),
                    name: "web".into(),
                }],
                operations_eligible: true,
                siblings: SiblingFacts::Unlabelled,
                target_revision: None,
                sync_revision: None,
                project: None,
                source_path: None,
                argo_health: None,
                conditions: None,
                history: None,
                resources: None,
                bundle: None,
                selected: SelectedWorkload::Read {
                    detail: WorkloadDetail {
                        workload: WorkloadRef {
                            namespace: Some("team".into()),
                            name: "web".into(),
                        },
                        cr: CrFacts::Found {
                            phase: Some("Ready".into()),
                            pin: None,
                            image: None,
                            diagnostics: None,
                        },
                        pods: PodFacts::Listed { pods: Vec::new() },
                        services: Some(ServiceFacts::Listed {
                            services: vec![ServiceFact {
                                name: "web".into(),
                                type_: "LoadBalancer".into(),
                                cluster_ip: "10.0.0.9".into(),
                                ports: vec!["8080/TCP".into(), "9090/UDP".into()],
                            }],
                        }),
                        claims: Some(ClaimFacts::Listed {
                            claims: vec![ResourceClaimFact {
                                name: "web-db".into(),
                                provider: Some("pg".into()),
                                ready: Some(true),
                                scheduled: true,
                                not_ready: Some(ClaimNotReady {
                                    reason: "CapacityBound".into(),
                                    message: "waiting".into(),
                                }),
                                advisories: Vec::new(),
                                reconcile_timeout: None,
                                secret_ref: Some("web-db-conn".into()),
                                backing: None,
                                size: None,
                            }],
                        }),
                        secret_refs: Some(vec![SecretRefFact {
                            env: "DATABASE_URL".into(),
                            secret: "web-db-conn".into(),
                            key: "url".into(),
                            scope: "base".into(),
                        }]),
                    },
                },
            }),
        }
    }

    /// One registration answer carrying the WI-1157 diagnostics at full shape: the
    /// measured facts (some empty, some populated) beside the populated ones, exactly
    /// what a reached report moves whole.
    fn registration_with_diagnostics() -> NamedRegistration {
        NamedRegistration::Found {
            status: Box::new(RegistrationStatus {
                row: app_row("web-prod"),
                application: Some("web".into()),
                workloads: Vec::new(),
                siblings: SiblingFacts::Unlabelled,
                // WI-1158's eligibility fact rides every answer now; this fixture's
                // assertions bind only the WI-1157 diagnostics keys, so the default
                // `apps` visibility's eligible fact is carried.
                operations_eligible: true,
                target_revision: None,
                sync_revision: None,
                project: Some("apps".into()),
                source_path: Some("deploy/prod".into()),
                argo_health: Some("Progressing".into()),
                conditions: Some(RegistrationConditions {
                    items: vec![RegistrationCondition {
                        type_: "ComparisonError".into(),
                        // The shape the core projection produces AFTER redaction: the
                        // markers crossed; the secrets they replaced never exist here.
                        lines: vec![
                            "::cue-cmp:: bundle_refuse: clone of https://[redacted]@git.example/acme/web?[redacted] failed".into(),
                            "probe sent Authorization: [redacted]".into(),
                            String::new(),
                            "Remedy: align spec.environment, then re-sync.".into(),
                        ],
                        truncated: false,
                    }],
                    dropped: 0,
                }),
                // Measured-empty rides as `[]` — distinct from an absent fact, which
                // stays `None` and serializes as nothing.
                history: Some(Vec::new()),
                resources: Some(vec![TrackedResourceRow {
                    kind: Some("Service".into()),
                    name: "web-svc".into(),
                    namespace: Some("web".into()),
                    status: Some("Synced".into()),
                    health: None,
                }]),
                // The overview rides where a whole-bundle ask carried it (WI-1161);
                // this diagnostics literal stays the old shape — absent, unavailable.
                bundle: None,
                selected: SelectedWorkload::NotRequested,
            }),
        }
    }

    #[test]
    fn an_app_status_read_moves_the_registration_diagnostics_whole() {
        let at = 1_759_000_000_000;
        let answer = registration_with_diagnostics();
        let envelope =
            LiveRead::<NamedRegistration>::from_app_status(Ok(answer.clone()), at).unwrap();
        assert_eq!(envelope.reach, ClusterReach::Reached, "{envelope:?}");
        assert_eq!(envelope.report.as_ref(), Some(&answer), "{envelope:?}");
        let v = serde_json::to_value(&envelope).unwrap();
        let status = &v["report"]["status"];
        assert_eq!(status["project"], json!("apps"), "{v}");
        assert_eq!(status["sourcePath"], json!("deploy/prod"), "{v}");
        assert_eq!(status["argoHealth"], json!("Progressing"), "{v}");
        // The condition rides with its folded lines — first line, the redacted
        // credentials as the markers the projection produced, the interior blank and
        // the remedy — the cut flag it did not trip, and the set's zero dropped: the
        // whole reported set is on the wire.
        let cond = &status["conditions"]["items"][0];
        assert_eq!(cond["type"], json!("ComparisonError"), "{v}");
        assert_eq!(cond["truncated"], json!(false), "{v}");
        assert_eq!(
            status["conditions"]["dropped"],
            json!(0),
            "no condition dropped whole: {v}"
        );
        assert_eq!(cond["lines"][0], json!("::cue-cmp:: bundle_refuse: clone of https://[redacted]@git.example/acme/web?[redacted] failed"), "{v}");
        // And NO secret shape anywhere in the SERIALIZED envelope bytes the screen
        // receives — the markers are what crosses, never what they replaced.
        let bytes = serde_json::to_string(&envelope).unwrap();
        for secret in ["sekret", "hunter2", "Bearer eyJ", "BEGIN PRIVATE KEY"] {
            assert!(
                !bytes.contains(secret),
                "{secret} crossed the wire: {bytes}"
            );
        }
        // Measured-empty is `[]` on the wire; an absent fact serializes as nothing.
        assert_eq!(status["history"], json!([]), "{v}");
        assert!(status.get("targetRevision").is_none(), "{v}");
        // The tracked Service row, its un-health-checked verdict absent, never "Unknown".
        assert_eq!(
            status["resources"],
            json!([{ "kind": "Service", "name": "web-svc", "namespace": "web", "status": "Synced" }]),
            "{v}"
        );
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

    /// One typed local source inspection (WI-1081): the Git suggestion and the
    /// manifest facts of one chosen folder, exactly what the two core reads
    /// answered — nothing rebuilt.
    fn add_source_read(
        git: apprafter_core::apps::source::CheckoutSource,
        manifest: apprafter_core::apps::manifest_source::SelectedManifestRead,
    ) -> AddSourceRead {
        AddSourceRead {
            git,
            manifest: AddSourceManifest::Read(manifest),
        }
    }

    #[test]
    fn an_add_source_read_moves_its_git_and_manifest_answers_side_by_side() {
        // The full happy path: the checkout's own suggestion and the manifest's
        // picker facts, each its own typed answer on the wire.
        let read = add_source_read(
            apprafter_core::apps::source::CheckoutSource::Suggestion(
                apprafter_core::apps::source::SourceSuggestion {
                    repo_url: Some("https://host.example/acme/landing".into()),
                    name: Some("landing".into()),
                    revision: Some("main".into()),
                    detached_head: false,
                    relative_path: Some("/".into()),
                },
            ),
            apprafter_core::apps::manifest_source::SelectedManifestRead::Facts(
                apprafter_core::apps::manifest_source::ManifestFacts {
                    namespace: Some("web".into()),
                    environments: vec!["prod".into(), "staging".into()],
                },
            ),
        );
        let v = serde_json::to_value(&read).unwrap();
        // Git's half: the credential-cut URL, the derived name, the branch, the path.
        assert_eq!(
            v["git"],
            json!({
                "suggestion": {
                    "repoUrl": "https://host.example/acme/landing",
                    "name": "landing",
                    "revision": "main",
                    "detachedHead": false,
                    "relativePath": "/",
                }
            }),
            "{v}"
        );
        // The manifest's half: the namespace preselect and the sorted environment
        // options — the only two picker facts the wizard prefills from — under the
        // half's own `read` tag.
        assert_eq!(
            v["manifest"],
            json!({
                "read": {
                    "kind": "facts",
                    "namespace": "web",
                    "environments": ["prod", "staging"],
                }
            }),
            "{v}"
        );
        // The report carries exactly the two observations — no reach, no receipt.
        let keys: BTreeSet<&str> = v.as_object().unwrap().keys().map(String::as_str).collect();
        assert_eq!(keys, BTreeSet::from(["git", "manifest"]), "{v}");
    }

    #[test]
    fn missing_git_does_not_hide_a_valid_manifest_and_unreadable_cue_does_not_erase_git_facts() {
        // Git cannot run (no binary on the tool search path): the git half says so,
        // and the manifest's valid answer stands beside it — whole, never folded in.
        let read = add_source_read(
            apprafter_core::apps::source::CheckoutSource::Unavailable(
                apprafter_core::apps::source::SourceUnavailable::NoGit,
            ),
            apprafter_core::apps::manifest_source::SelectedManifestRead::Facts(
                apprafter_core::apps::manifest_source::ManifestFacts {
                    namespace: None,
                    environments: Vec::new(),
                },
            ),
        );
        let v = serde_json::to_value(&read).unwrap();
        assert_eq!(
            v["git"],
            json!({ "unavailable": { "kind": "no_git" } }),
            "{v}"
        );
        // EMPTY IS BASE-ONLY: no environments declared is a successful read.
        assert_eq!(
            v["manifest"],
            json!({ "read": { "kind": "facts", "namespace": null, "environments": [] } }),
            "{v}"
        );
        // CUE ran and refused the manifest: the git facts that were already
        // detected stand, the manifest's why is its own typed refusal.
        let read = add_source_read(
            apprafter_core::apps::source::CheckoutSource::Suggestion(
                apprafter_core::apps::source::SourceSuggestion {
                    repo_url: Some("https://host.example/acme/landing".into()),
                    name: Some("landing".into()),
                    revision: None,
                    detached_head: true,
                    relative_path: Some("/services/api".into()),
                },
            ),
            apprafter_core::apps::manifest_source::SelectedManifestRead::Unreadable {
                why: apprafter_core::apps::manifest_source::UnreadableWhy::CueFailed,
            },
        );
        let v = serde_json::to_value(&read).unwrap();
        assert_eq!(
            v["git"]["suggestion"]["detachedHead"],
            json!(true),
            "the detached-head fact survives: {v}"
        );
        assert_eq!(
            v["manifest"],
            json!({ "read": { "kind": "unreadable", "why": "cue_failed" } }),
            "{v}"
        );
    }

    /// The manifest read could not run at all: the half says so without a
    /// verdict, and the Git answer beside it stays whole (WI-1081).
    #[test]
    fn an_unrunnable_manifest_read_is_an_unavailable_half_not_a_verdict() {
        let git = apprafter_core::apps::source::CheckoutSource::Suggestion(
            apprafter_core::apps::source::SourceSuggestion {
                repo_url: Some("https://host.example/acme/landing".into()),
                name: Some("landing".into()),
                revision: Some("main".into()),
                detached_head: false,
                relative_path: Some("/".into()),
            },
        );
        let read = AddSourceRead {
            git,
            manifest: AddSourceManifest::Unavailable(ManifestReadUnavailable::NoCue),
        };
        let v = serde_json::to_value(&read).unwrap();
        // The tool's fact, tagged its own — no manifest verdict is invented.
        assert_eq!(
            v["manifest"],
            json!({ "unavailable": { "kind": "no_cue" } }),
            "{v}"
        );
        // The detected Git facts stand beside it, untouched.
        assert_eq!(
            v["git"]["suggestion"]["repoUrl"],
            json!("https://host.example/acme/landing"),
            "{v}"
        );
    }

    #[test]
    fn only_a_missing_manifest_is_scaffold_material_and_a_present_source_is_not() {
        let at = |manifest| {
            serde_json::to_value(add_source_read(
                apprafter_core::apps::source::CheckoutSource::Unavailable(
                    apprafter_core::apps::source::SourceUnavailable::NoGit,
                ),
                manifest,
            ))
            .unwrap()["manifest"]
                .clone()
        };
        use apprafter_core::apps::manifest_source::SelectedManifestRead;
        // Missing is the one verdict a client may offer a scaffold on.
        assert_eq!(
            at(SelectedManifestRead::Missing),
            json!({ "read": { "kind": "missing" } })
        );
        // A bundle that evaluates but declares no AppRafter workload is present
        // source: never Missing, never scaffold bait.
        assert_eq!(
            at(SelectedManifestRead::NoWorkload),
            json!({ "read": { "kind": "no_workload" } })
        );
        // A detached HEAD is the one revision absence a client says out loud.
        let v = at(SelectedManifestRead::Facts(
            apprafter_core::apps::manifest_source::ManifestFacts {
                namespace: Some("web".into()),
                environments: vec!["prod".into()],
            },
        ));
        assert_eq!(v["read"]["kind"], json!("facts"), "{v}");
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
        // The Add-source inspection's report (WI-1081): its two observations are
        // fields, not a reach — no ClusterReach slot is invented for a local read.
        let add_source = AddSourceRead::decl(&cfg);
        assert!(add_source.contains("git: CheckoutSource"), "{add_source}");
        assert!(
            add_source.contains("manifest: AddSourceManifest"),
            "{add_source}"
        );
        assert!(!add_source.contains("reach"), "{add_source}");
        // The manifest half keeps its two arms: a verdict, or an unavailable why.
        let manifest_half = AddSourceManifest::decl(&cfg);
        assert!(manifest_half.contains("read"), "{manifest_half}");
        assert!(manifest_half.contains("unavailable"), "{manifest_half}");
        for decl in [
            &read_id,
            &envelope,
            &outcome,
            &node_status,
            &swap,
            &app_row,
            &add_source,
            &manifest_half,
        ] {
            assert!(!decl.contains("bigint"), "{decl}");
        }
    }

    /// One typed plan row (D.7), as Core's list answers it: `?`-free facts, the
    /// phase the object carries.
    fn plan_row(name: &str, phase: &str) -> apprafter_core::migration::MigrationPlanRow {
        apprafter_core::migration::MigrationPlanRow {
            namespace: Some("shop".into()),
            name: Some(name.into()),
            scope: Some("app".into()),
            classification: Some("destructive".into()),
            phase: phase.into(),
        }
    }

    #[test]
    fn a_plans_read_moves_its_rows_whole_and_an_empty_list_is_an_empty_array() {
        let at = 1_759_000_000_000;
        let rows = vec![
            plan_row("waiting", "pending-approval"),
            plan_row("done", "completed"),
        ];
        let envelope = LiveRead::from_plans(Ok(rows.clone()), at).unwrap();
        assert_eq!(envelope.reach, ClusterReach::Reached, "{envelope:?}");
        assert_eq!(envelope.report.as_ref(), Some(&rows), "{envelope:?}");
        assert_eq!(envelope.at, at);
        // A reached no-plans answer is [] on the wire, never null.
        let empty = LiveRead::<Vec<apprafter_core::migration::MigrationPlanRow>>::from_plans(
            Ok(Vec::new()),
            at,
        )
        .unwrap();
        assert!(
            empty.report.as_ref().is_some_and(Vec::is_empty),
            "{empty:?}"
        );
        let v = serde_json::to_value(&empty).unwrap();
        assert_eq!(v["report"], json!([]), "{v}");
        assert_eq!(v["reach"], json!({ "status": "reached" }), "{v}");
    }

    #[test]
    fn a_failed_plans_read_answers_a_classified_reach_with_no_report() {
        let at = 1_759_000_000_000;
        // A refusal is the read's own state — never dressed up as "no plans".
        let envelope = LiveRead::from_plans(
            Err(CoreError::Kube {
                kind: KubeErrorKind::Forbidden,
                detail: "403".into(),
            }),
            at,
        )
        .unwrap();
        assert!(envelope.report.is_none(), "{envelope:?}");
        assert!(
            matches!(envelope.reach, ClusterReach::Failed { .. }),
            "{envelope:?}"
        );
        // A cancel is never an envelope at all.
        assert!(
            LiveRead::<Vec<apprafter_core::migration::MigrationPlanRow>>::from_plans(
                Err(CoreError::Cancelled),
                at,
            )
            .is_err()
        );
    }

    /// One typed exact-plan answer (D.7): the detail's facts as Core's point GET
    /// answered them — identity, trigger with the approval hash, the whole ordered
    /// change set.
    fn found_plan() -> apprafter_core::migration::NamedPlan {
        use apprafter_core::migration::{
            MigrationPlanDetail, PlanAppRef, PlanChange, PlanRiskFacts, PlanScopeFacts,
            PlanTriggerFacts,
        };
        apprafter_core::migration::NamedPlan::Found {
            detail: Box::new(MigrationPlanDetail {
                namespace: Some("shop".into()),
                name: Some("shop-1".into()),
                created: Some("2026-10-16T09:00:00Z".into()),
                phase: Some("pending-approval".into()),
                approved_at: None,
                approved_by: None,
                scope: PlanScopeFacts {
                    scope_type: Some("application".into()),
                    application: Some(PlanAppRef {
                        name: Some("parser".into()),
                        namespace: Some("default".into()),
                        environment: Some("prod".into()),
                    }),
                    components: Vec::new(),
                    source_credential: None,
                },
                trigger: PlanTriggerFacts {
                    trigger_type: Some("needs-removal".into()),
                    field: Some("needs.pg".into()),
                    from: Some(json!({ "tier": "integrated" })),
                    to: Some(json!(false)),
                    approved_spec_hash: Some("sha256:abc123".into()),
                },
                risks: PlanRiskFacts {
                    classification: Some("data-migration".into()),
                    classifications: vec!["data-migration".into(), "requires-restart".into()],
                    estimated_downtime: None,
                    data_volume: None,
                    reversible: Some(false),
                    requires_full_backup: None,
                },
                changes: vec![PlanChange {
                    change_type: Some("needs-removal".into()),
                    field: Some("needs.pg".into()),
                    classification: Some("data-migration".into()),
                    severity: Some(3),
                    from: Some(json!({ "tier": "integrated" })),
                    to: Some(json!(false)),
                }],
                plan_steps: Vec::new(),
                approvers: Vec::new(),
                previous_spec_snapshot: None,
            }),
        }
    }

    #[test]
    fn a_plan_read_answers_whole_and_a_vanished_plan_stays_a_reached_report() {
        let at = 1_759_000_000_000;
        let answer = found_plan();
        let envelope = LiveRead::from_plan(Ok(answer.clone()), at).unwrap();
        assert_eq!(envelope.reach, ClusterReach::Reached, "{envelope:?}");
        assert_eq!(envelope.report.as_ref(), Some(&answer), "{envelope:?}");
        assert_eq!(envelope.at, at);
        // The wire keeps the tag and the whole detail, false values included.
        let v = serde_json::to_value(&envelope).unwrap();
        assert_eq!(v["report"]["plan"], json!("found"), "{v}");
        assert_eq!(
            v["report"]["detail"]["trigger"]["approvedSpecHash"],
            json!("sha256:abc123"),
            "{v}"
        );
        assert_eq!(v["report"]["detail"]["trigger"]["to"], json!(false), "{v}");
        assert_eq!(
            v["report"]["detail"]["changes"][0]["severity"],
            json!(3),
            "{v}"
        );
        // A vanished plan (pruned between the list and the drill-in) is a REACHED
        // answer: Missing is the report, never a reach failure.
        let vanished =
            LiveRead::from_plan(Ok(apprafter_core::migration::NamedPlan::Missing), at).unwrap();
        assert_eq!(vanished.reach, ClusterReach::Reached, "{vanished:?}");
        let v = serde_json::to_value(&vanished).unwrap();
        assert_eq!(v["report"]["plan"], json!("missing"), "{v}");
        // A cancel is never an envelope at all.
        assert!(LiveRead::<apprafter_core::migration::NamedPlan>::from_plan(
            Err(CoreError::Cancelled),
            at,
        )
        .is_err());
    }
}
