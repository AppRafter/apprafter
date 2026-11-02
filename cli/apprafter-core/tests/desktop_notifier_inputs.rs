// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! WI-702: the desktop notifier's borrowed input projection over actual Core reports.
//!
//! Supervisor-approved test harness: the app-owned module
//! `desktop/src-tauri/src/notifier/inputs.rs` is included by path into this existing
//! `apprafter-core` integration target, so it compiles against the real public Core types
//! without wiring the desktop crate. Inputs are hand-built synthetic Core values or the
//! core's own pure fixture pipeline (`fixtures::report`, a `FakeKube` in memory with an
//! injected fixed `now`); no store, auth, provider, cluster, tool or process is touched.
//! Every failure payload seeded below is synthetic and owned by the test.

// Core exposes fixtures to integration tests only with this feature. The required
// scoped gate enables it; default-feature test builds do not compile this harness.
#![cfg(feature = "test-support")]

#[path = "../../../desktop/src-tauri/src/notifier/inputs.rs"]
mod inputs;

use std::collections::BTreeMap;

use apprafter_core::cluster::{ClusterReach, NoClusterWhy};
use apprafter_core::error::UiError;
use apprafter_core::fixtures::report::{
    fixed_now, status as fixture_status, StatusCase, FIXED_EPOCH_MS,
};
use apprafter_core::migration::{PendingPlan, PendingPlans};
use apprafter_core::platform::{BackupFacts, ConditionView, PlatformStackView, Versions};
use apprafter_core::rollup::{
    AppRegistration, AppRollup, HeldReconcile, LedgerProblem, PinnedApp, ProblemApp,
};
use apprafter_core::status::{
    BackupHealth, BackupsView, Health, RetentionFacts, Section, StatusReport, StatusSummary,
    TargetHeader,
};

use inputs::{ReachKind, Reading, SectionFact};

/// A synthetic, fully owned diagnostic: distinctive words no real producer writes, so a
/// leak into the projection is unmistakable.
fn ui_error() -> UiError {
    UiError {
        code: Some("synthetic::diagnostic".to_string()),
        message: "SYNTHETIC DIAGNOSTIC MESSAGE".to_string(),
        help: Some("SYNTHETIC HELP".to_string()),
        causes: vec!["SYNTHETIC CAUSE".to_string()],
        fields: BTreeMap::from([(
            "synthetic".to_string(),
            serde_json::json!({ "seeded": true }),
        )]),
    }
}

fn header() -> TargetHeader {
    TargetHeader {
        name: "syn-target".to_string(),
        cluster_name: Some("syn-cluster".to_string()),
        tier: Some("tier-2".to_string()),
        provider: None,
    }
}

fn summary(health: Health) -> StatusSummary {
    StatusSummary {
        health,
        approvals: None,
        problem_apps: None,
        platform_version: None,
        upgrade_available: None,
        node_disk_pressure: false,
    }
}

/// A report with nothing read: every cluster section `NotChecked`.
fn bare_report(reach: ClusterReach, health: Health) -> StatusReport {
    StatusReport {
        target: header(),
        reach,
        platform: Section::NotChecked,
        backups: None,
        apps: Section::NotChecked,
        plans: Section::NotChecked,
        summary: summary(health),
    }
}

fn empty_rollup() -> AppRollup {
    AppRollup {
        checked: 0,
        problems: vec![],
        pinned: vec![],
        naming_failed: false,
        window_hours: 24,
    }
}

/// The raw-strings report: identities missing, stamps unparseable, versions the core's own
/// helpers would refuse — all carried exactly as written, never parsed or substituted.
fn synthetic_report() -> StatusReport {
    let problem = ProblemApp {
        namespace: None,
        name: None,
        registration: Some(AppRegistration {
            application: Some("raw-reg-app".to_string()),
            environment: Some("raw-env".to_string()),
        }),
        held: Some(HeldReconcile {
            reason: "RawHold".to_string(),
            message: "raw hold words".to_string(),
            since: Some("not-a-timestamp".to_string()),
        }),
        newest: Some(LedgerProblem {
            reason: "RawProblem".to_string(),
            message: "raw ledger words".to_string(),
            first_seen: Some("17th of May".to_string()),
            last_seen: "yesterday".to_string(),
            count: 3,
        }),
        ledger_count: 7,
    };
    let condition = ConditionView {
        type_: "BackupHealthy".to_string(),
        status: "False".to_string(),
        reason: "RawReason".to_string(),
        message: "raw operator words".to_string(),
        polarity: None,
        not_current: true,
        last_transition: None,
    };
    let mut report = bare_report(ClusterReach::Reached, Health::Ok);
    report.platform = Section::Read {
        value: Some(PlatformStackView {
            versions: Versions {
                current: Some("v1.2.3-syn".to_string()),
                target: Some("weird ".to_string()),
                available: Some("(unset)".to_string()),
                last_upstream_check: None,
            },
            conditions: vec![condition],
            backups: BackupFacts {
                enabled: true,
                operator_reports: true,
                last_prune: Some("raw-prune-stamp".to_string()),
            },
        }),
    };
    report.backups = Some(BackupsView {
        enabled: true,
        health: Some(BackupHealth::Failing {
            reason: "raw reason".to_string(),
            since: Some("1999-13-45T99:99:99Z".to_string()),
            check_verdict: true,
        }),
        retention: Some(RetentionFacts {
            condition: ConditionView {
                type_: "BackupRetention".to_string(),
                status: "False".to_string(),
                reason: "RawPrune".to_string(),
                message: "raw retention words".to_string(),
                polarity: None,
                not_current: false,
                last_transition: None,
            },
            last_prune: Some("unparseable".to_string()),
            attention: true,
        }),
    });
    report.apps = Section::Read {
        value: AppRollup {
            checked: 5,
            problems: vec![problem],
            pinned: vec![PinnedApp {
                namespace: Some("raw-ns".to_string()),
                name: None,
                reference: "raw/ref@sha256:abc".to_string(),
            }],
            naming_failed: true,
            window_hours: 24,
        },
    };
    report.plans = Section::Read {
        value: PendingPlans {
            plans: vec![PendingPlan {
                namespace: None,
                name: Some("raw-plan".to_string()),
                classification: None,
                created: Some("also not rfc3339".to_string()),
            }],
        },
    };
    report.summary = StatusSummary {
        approvals: Some(0),
        problem_apps: Some(1),
        platform_version: Some("v1.2.3-syn".to_string()),
        // The core would never say this, and the projection must not recompute it away.
        upgrade_available: Some("(unset)".to_string()),
        node_disk_pressure: false,
        ..summary(Health::Ok)
    };
    report
}

#[test]
fn every_reach_kind_is_projected_without_any_error_payload() {
    let cases: [(ClusterReach, ReachKind); 9] = [
        (ClusterReach::Reached, ReachKind::Reached),
        (
            ClusterReach::NoCluster {
                why: NoClusterWhy::NotProvisioned,
            },
            ReachKind::NoCluster {
                why: NoClusterWhy::NotProvisioned,
            },
        ),
        (
            ClusterReach::NoCluster {
                why: NoClusterWhy::NotCached,
            },
            ReachKind::NoCluster {
                why: NoClusterWhy::NotCached,
            },
        ),
        (
            ClusterReach::StoreRefused { error: ui_error() },
            ReachKind::StoreRefused,
        ),
        (
            ClusterReach::ToolMissing { error: ui_error() },
            ReachKind::ToolMissing,
        ),
        (
            ClusterReach::Unreachable { error: ui_error() },
            ReachKind::Unreachable,
        ),
        (
            ClusterReach::Unauthorized { error: ui_error() },
            ReachKind::Unauthorized,
        ),
        (ClusterReach::NotBootstrapped, ReachKind::NotBootstrapped),
        (
            ClusterReach::Failed { error: ui_error() },
            ReachKind::Failed,
        ),
    ];
    for (reach, want) in cases {
        let report = bare_report(reach, Health::Unknown);
        let reading = inputs::project_reading(&report, FIXED_EPOCH_MS);
        assert_eq!(reading.reach, want, "reach {want:?} projected wrong");
        let debug = format!("{:?}", reading.reach);
        for seeded in [
            "SYNTHETIC DIAGNOSTIC MESSAGE",
            "SYNTHETIC HELP",
            "SYNTHETIC CAUSE",
            "synthetic::diagnostic",
        ] {
            assert!(!debug.contains(seeded), "payload leaked: {seeded}");
        }
    }
}

#[test]
fn health_is_forwarded_exactly_without_recompute() {
    // Deliberately inconsistent pairs: the verdict is the core's, never re-derived here.
    let cases = [
        (ClusterReach::Reached, Health::Unknown),
        (ClusterReach::Unreachable { error: ui_error() }, Health::Ok),
        (ClusterReach::Reached, Health::Failing),
        (
            ClusterReach::NoCluster {
                why: NoClusterWhy::NotCached,
            },
            Health::Attention,
        ),
    ];
    for (reach, health) in cases {
        let report = bare_report(reach, health);
        let reading = inputs::project_reading(&report, 0);
        assert_eq!(reading.summary.health, health);
    }
}

#[test]
fn approvals_problem_apps_and_checked_at_pass_through_unsampled() {
    let mut report = bare_report(ClusterReach::Reached, Health::Ok);
    report.summary.approvals = Some(0);
    report.summary.problem_apps = Some(0);
    let zero = inputs::project_reading(&report, 0);
    assert_eq!(zero.summary.approvals, Some(0));
    assert_eq!(zero.summary.problem_apps, Some(0));
    assert_eq!(zero.checked_at, 0, "epoch 0 is a legitimate sampling time");

    let largest = inputs::project_reading(&report, u64::MAX);
    assert_eq!(largest.checked_at, u64::MAX);

    let mut none = bare_report(ClusterReach::NotBootstrapped, Health::Failing);
    none.summary.approvals = None;
    none.summary.problem_apps = None;
    let reading = inputs::project_reading(&none, 1_700_000_123_456);
    assert_eq!(reading.summary.approvals, None);
    assert_eq!(reading.summary.problem_apps, None);
    assert_eq!(reading.checked_at, 1_700_000_123_456);
}

#[test]
fn read_empty_not_read_and_not_checked_stay_distinct() {
    let mut report = bare_report(ClusterReach::Reached, Health::Ok);
    report.platform = Section::Read { value: None };
    report.apps = Section::Read {
        value: empty_rollup(),
    };
    report.plans = Section::Read {
        value: PendingPlans { plans: vec![] },
    };
    let reading = inputs::project_reading(&report, 0);
    assert!(
        matches!(reading.platform, SectionFact::Read(None)),
        "a read absent stack is Read(None), not unavailable"
    );
    assert!(matches!(
        reading.apps,
        SectionFact::Read(rollup) if rollup.problems.is_empty() && rollup.pinned.is_empty()
    ));
    assert!(matches!(
        reading.plans,
        SectionFact::Read(plans) if plans.plans.is_empty()
    ));

    let mut refused = bare_report(ClusterReach::Reached, Health::Attention);
    refused.platform = Section::NotRead { error: ui_error() };
    refused.apps = Section::NotRead { error: ui_error() };
    refused.plans = Section::NotRead { error: ui_error() };
    let reading = inputs::project_reading(&refused, 0);
    assert_eq!(reading.platform, SectionFact::NotRead);
    assert_eq!(reading.apps, SectionFact::NotRead);
    assert_eq!(reading.plans, SectionFact::NotRead);

    let mut unchecked = bare_report(
        ClusterReach::Unreachable { error: ui_error() },
        Health::Failing,
    );
    unchecked.platform = Section::NotChecked;
    unchecked.apps = Section::NotChecked;
    unchecked.plans = Section::NotChecked;
    let reading = inputs::project_reading(&unchecked, 0);
    assert_eq!(reading.platform, SectionFact::NotChecked);
    assert_eq!(reading.apps, SectionFact::NotChecked);
    assert_eq!(reading.plans, SectionFact::NotChecked);

    assert_ne!(
        SectionFact::<AppRollup>::NotRead,
        SectionFact::<AppRollup>::NotChecked
    );
}

#[test]
fn source_facts_are_carried_raw_and_borrowed() {
    let report = synthetic_report();

    let Section::Read { value: rollup_ref } = &report.apps else {
        panic!("apps were read");
    };
    let Section::Read { value: plans_ref } = &report.plans else {
        panic!("plans were read");
    };
    let Section::Read {
        value: Some(view_ref),
    } = &report.platform
    else {
        panic!("the stack was read");
    };
    let backups_ref = report.backups.as_ref().expect("backups present");
    let name_ptr = report.target.name.as_ptr();
    let version_ptr = report
        .summary
        .platform_version
        .as_deref()
        .expect("a version")
        .as_ptr();
    let summary_ref: &StatusSummary = &report.summary;

    let reading: Reading<'_> = inputs::project_reading(&report, FIXED_EPOCH_MS);

    // Borrowed, not cloned.
    let SectionFact::Read(projected_rollup) = reading.apps else {
        panic!("apps were read");
    };
    let SectionFact::Read(projected_plans) = reading.plans else {
        panic!("plans were read");
    };
    let SectionFact::Read(Some(projected_view)) = reading.platform else {
        panic!("the stack was read");
    };
    assert!(std::ptr::eq(rollup_ref, projected_rollup));
    assert!(std::ptr::eq(plans_ref, projected_plans));
    assert!(std::ptr::eq(view_ref, projected_view));
    assert!(std::ptr::eq(backups_ref, reading.backups.expect("backups")));
    assert!(std::ptr::eq(summary_ref, reading.summary));
    assert_eq!(reading.target.as_ptr(), name_ptr);
    assert_eq!(
        reading
            .summary
            .platform_version
            .as_deref()
            .expect("a version")
            .as_ptr(),
        version_ptr
    );

    // Raw, unparsed, unsubstituted.
    assert_eq!(reading.target, "syn-target");
    assert_eq!(reading.cluster_name, Some("syn-cluster"));
    assert_eq!(reading.tier, Some("tier-2"));
    assert_eq!(reading.provider, None);
    let SectionFact::Read(rollup) = reading.apps else {
        panic!("apps were read");
    };
    let problem = &rollup.problems[0];
    assert_eq!(problem.namespace, None);
    assert_eq!(problem.name, None);
    assert_eq!(
        problem
            .registration
            .as_ref()
            .and_then(|r| r.application.as_deref()),
        Some("raw-reg-app")
    );
    assert_eq!(
        problem.held.as_ref().and_then(|h| h.since.as_deref()),
        Some("not-a-timestamp")
    );
    let newest = problem.newest.as_ref().expect("a newest entry");
    assert_eq!(newest.first_seen.as_deref(), Some("17th of May"));
    assert_eq!(newest.last_seen, "yesterday");
    assert_eq!(rollup.pinned[0].name, None);
    assert_eq!(rollup.pinned[0].reference, "raw/ref@sha256:abc");
    assert!(rollup.naming_failed);
    let SectionFact::Read(plans) = reading.plans else {
        panic!("plans were read");
    };
    assert_eq!(plans.plans[0].namespace, None);
    assert_eq!(plans.plans[0].created.as_deref(), Some("also not rfc3339"));
    let backups = reading.backups.expect("backups");
    assert_eq!(
        backups
            .retention
            .as_ref()
            .and_then(|r| r.last_prune.as_deref()),
        Some("unparseable")
    );
    assert_eq!(projected_view.versions.target.as_deref(), Some("weird "));
    assert_eq!(
        reading.summary.upgrade_available.as_deref(),
        Some("(unset)")
    );
}

#[test]
fn every_backup_health_variant_is_carried_unchanged() {
    let variants = [
        BackupHealth::Working {
            last_success: Some("raw stamp".to_string()),
        },
        BackupHealth::Working { last_success: None },
        BackupHealth::Failing {
            reason: "raw reason".to_string(),
            since: Some("not a time".to_string()),
            check_verdict: true,
        },
        BackupHealth::Failing {
            reason: "raw reason".to_string(),
            since: None,
            check_verdict: false,
        },
        BackupHealth::NotKnown {
            reason: "raw unknown".to_string(),
        },
        BackupHealth::NotReported {
            predates: Some("raw predates".to_string()),
            stale_left: true,
        },
        BackupHealth::NotReported {
            predates: None,
            stale_left: false,
        },
    ];
    for health in variants {
        let mut report = synthetic_report();
        report.backups = Some(BackupsView {
            enabled: true,
            health: Some(health.clone()),
            retention: None,
        });
        let reading = inputs::project_reading(&report, 0);
        assert_eq!(
            reading.backups.and_then(|b| b.health.as_ref()),
            Some(&health)
        );
    }
}

#[test]
fn the_core_fixture_known_healthy_read_projects_reached_and_ok() {
    let report = fixture_status(StatusCase::Healthy, fixed_now()).expect("the fixture read");
    let reading = inputs::project_reading(&report, FIXED_EPOCH_MS);
    assert_eq!(reading.reach, ReachKind::Reached);
    assert_eq!(reading.summary.health, Health::Ok);
    assert!(matches!(reading.platform, SectionFact::Read(Some(_))));
    let SectionFact::Read(apps) = reading.apps else {
        panic!("apps were read");
    };
    assert!(apps.problems.is_empty() && apps.pinned.is_empty());
    let SectionFact::Read(plans) = reading.plans else {
        panic!("plans were read");
    };
    assert!(plans.plans.is_empty());
    assert_eq!(reading.summary.approvals, Some(0));
    assert_eq!(reading.summary.problem_apps, Some(0));
    assert!(reading.summary.platform_version.is_some());
    assert_eq!(reading.target, "fixture-prod");
    assert_eq!(reading.checked_at, FIXED_EPOCH_MS);
}

#[test]
fn the_core_fixture_unreachable_read_stays_payload_free_with_unknown_counts() {
    let report = fixture_status(StatusCase::Unreachable, fixed_now()).expect("the fixture read");
    let reading = inputs::project_reading(&report, 0);
    assert_eq!(reading.reach, ReachKind::Unreachable);
    assert_eq!(format!("{:?}", reading.reach), "Unreachable");
    assert_eq!(reading.summary.health, Health::Failing);
    assert_eq!(reading.platform, SectionFact::NotRead);
    assert!(reading.backups.is_none());
    assert_eq!(reading.apps, SectionFact::NotChecked);
    assert_eq!(reading.plans, SectionFact::NotChecked);
    assert_eq!(reading.summary.approvals, None);
    assert_eq!(reading.summary.problem_apps, None);

    // The ordinary 403 fixture: one section NotRead, the read still continues (B70).
    let report = fixture_status(StatusCase::PlatformForbidden, fixed_now()).expect("the read");
    let reading = inputs::project_reading(&report, FIXED_EPOCH_MS);
    assert_eq!(reading.reach, ReachKind::Reached);
    assert_eq!(reading.summary.health, Health::Attention);
    assert_eq!(reading.platform, SectionFact::NotRead);
    assert!(matches!(reading.apps, SectionFact::Read(_)));
    assert!(matches!(reading.plans, SectionFact::Read(_)));
}
