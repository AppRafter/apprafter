// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The richer scene producers (WI-669): seventeen typed reader-derived cases for the H1
//! screens — ten [`status`] scenes, five [`top`] scenes, two [`platform`] scenes — each
//! produced through the same Core readers ([`super::status_from`], `top::read_with`,
//! `platform::read_with`) over strict [`FakeKube`] tables built from the raw-fixture
//! siblings. Nothing here hand-builds a report: reach, health, counts, lines, versions,
//! components and verdicts are Core's own arithmetic; a scene only writes raw cluster
//! objects, and where a scene needs a shape the healthy builder does not carry, it patches
//! a value on that raw *input* — never on a returned report.
//!
//! Strictness: every producer asserts, after its reader and before its result (an `Err`
//! included), that the fake had an answer for everything it was asked. A missing script
//! entry fails the producer even where the reader would have degraded the field quietly,
//! and a scripted error (a 403, a 401, a silent cluster) is scenario data the reader
//! classifies — never an error the producer invents, softens or turns into a success.
//!
//! Fixture-only: behind the parent module's `test-support`/`cfg(test)` gate. No clock,
//! file, environment, tool, provider, store or cluster is touched: every time is written
//! from the caller's `now` (the byte-identity catalog passes [`super::fixed_now`]), and a
//! scene takes no other input.

use chrono::{DateTime, Utc};
use serde_json::{json, Value};

use super::{
    listed, measured_kube, out, refused, status_from, NODES, NODE_METRICS_PATH, NOT_SERVED,
};
use crate::cancel::CancellationToken;
use crate::error::CoreResult;
use crate::fixtures::apps::{registration, App};
use crate::fixtures::list;
use crate::fixtures::plans::plan;
use crate::fixtures::platform::{backup_status, Stack, BEFORE_REPORTING, CURRENT, NEWER, OLDER};
use crate::fixtures::time::Ago;
use crate::fixtures::top::{node as raw_node, node_metrics, solo_pods, NODE};
use crate::kube::{FakeKube, FakeReply};
use crate::migration::{PHASE_PENDING_APPROVAL, PLANS};
use crate::platform::{PlatformReport, COMPONENT_APPLICATIONS, STACK};
use crate::rollup::{APPLICATIONS, REGISTRATIONS};
use crate::status::{StatusReport, BACKUP_RECORD};
use crate::top::TopRead;

/// The stderr the cluster answers a refused credential with — the fake's documented 401,
/// classified `unauthorized` by the same rules the real client reads by.
const UNAUTHORIZED: &str = "error: You must be logged in to the server (Unauthorized)";
/// The plans section's 403, with the second stderr line the projection's detail must not carry.
const PLANS_FORBIDDEN: &str =
    "Error from server (Forbidden): migrationplans.apprafter.io is forbidden\na second line of the server's answer";
/// The applications list's 403.
const APPS_FORBIDDEN: &str = "Error from server (Forbidden): application.apprafter.io is forbidden";
/// The Argo CD registrations' 403: the names could not be read.
const REGISTRATIONS_FORBIDDEN: &str =
    "Error from server (Forbidden): application.argoproj.io is forbidden";
/// The nodes list's 403.
const NODES_FORBIDDEN: &str = "Error from server (Forbidden): nodes is forbidden";
/// The digest `workload-01`'s pin resolves to: a fixed synthetic reference.
const PINNED_DIGEST: &str =
    "registry.example.invalid/shop@sha256:1111111111111111111111111111111111111111111111111111111111111111";

/// Which richer `status` scene to produce: each variant names the strict table under its
/// arm in [`status_kube`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatusScene {
    /// Three raw plans, two of them waiting — one without a phase yet — and one completed.
    ApprovalsPending,
    /// The plans read refused 403: the section `NotRead`, the rest read.
    PlansForbidden,
    /// The applications list refused 403, the registrations still read.
    ApplicationsForbidden,
    /// One problem application, the Argo CD registrations refused 403.
    NamingForbidden,
    /// Twelve problem applications in one namespace, one also held, one pinned.
    ApplicationsAttention,
    /// Backups on, `BackupHealthy=True`, the runner's own record answering.
    BackupWorking,
    /// Backups on, a `BackupHealthy` verdict the reader cannot classify.
    BackupNotKnown,
    /// Backups on, the operator writing no verdict at all.
    BackupNotReported,
    /// The stack get answered 404: the cluster answered with nothing to read.
    NotBootstrapped,
    /// The stack get answered 401: the credential refused, the other sections read.
    Unauthorized,
}

/// Which richer `top` scene to produce.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TopScene {
    /// The solo cluster with one pod over-asking and the node measured over-committed.
    CpuOvercommitted,
    /// The same measured cluster, its one node cordoned and not ready.
    NotReadyCordoned,
    /// The first read answered 403.
    Forbidden,
    /// The first read answered 401.
    Unauthorized,
    /// The first read never answered.
    Unreachable,
}

/// Which richer `platform status` scene to produce.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlatformScene {
    /// The fixture stack, whole: held, auto-upgrading, reporting, six releases deep.
    Rich,
    /// The stack rolled back below the operators that report conditions and components.
    LegacyRollback,
}

/// The [`StatusScene`]'s report: the scene's strict table through the parent's
/// [`super::status_from`] — the reader's own cluster half under the typed synthetic
/// header, its strictness check sitting between the read and the result.
///
/// # Panics
///
/// Panics when the table answers less than the reader asks (the strictness contract), and
/// on the cancellation a fixture's fresh token never trips.
pub fn status(scene: StatusScene, now: DateTime<Utc>) -> CoreResult<StatusReport> {
    let kube = status_kube(scene, now);
    status_from(&kube, now)
}

/// The [`StatusScene`]'s kube table: the parent's healthy cluster at the caller's `now`,
/// with the reads the scene is about replaced — a later `on_*` answer replaces the
/// earlier one, so every read the scene does not name stays the parent's. Every raw
/// builder writes its times from the caller's `now`, as the parent's do.
fn status_kube(scene: StatusScene, now: DateTime<Utc>) -> FakeKube {
    let kube = super::status_kube(super::StatusCase::Healthy, now);
    match scene {
        StatusScene::ApprovalsPending => {
            let plans = listed(vec![
                plan(now, "shop", "docs-migration", Some("destructive"), None),
                plan(
                    now,
                    "shop",
                    "keys-rotation",
                    None,
                    Some(PHASE_PENDING_APPROVAL),
                ),
                plan(now, "shop", "finished", None, Some("completed")),
            ]);
            kube.on_get(&PLANS, plans)
        }
        StatusScene::PlansForbidden => {
            let refused_plans = refused(PLANS_FORBIDDEN);
            kube.on_get(&PLANS, refused_plans)
        }
        StatusScene::ApplicationsForbidden => {
            let refused_apps = refused(APPS_FORBIDDEN);
            kube.on_list(&APPLICATIONS, refused_apps)
        }
        StatusScene::NamingForbidden => {
            let app = App::ready(now, "shop", "shop-api").problem(
                "OOMKilled",
                "killed at its memory limit",
                Ago::Minutes(3),
                4,
            );
            let named = listed(vec![app.json()]);
            let refused_registrations = refused(REGISTRATIONS_FORBIDDEN);
            let kube = kube.on_list(&APPLICATIONS, named);
            kube.on_list(&REGISTRATIONS, refused_registrations)
        }
        StatusScene::ApplicationsAttention => {
            let named = listed(attention_apps(now));
            let registrations = listed(attention_registrations());
            let kube = kube.on_list(&APPLICATIONS, named);
            kube.on_list(&REGISTRATIONS, registrations)
        }
        StatusScene::BackupWorking => {
            let stack = out(&working_backup_stack(now).json());
            let record = out(&backup_status(now, Ago::Hours(3)));
            let kube = kube.on_get(&STACK, stack);
            kube.on_get(&BACKUP_RECORD, record)
        }
        StatusScene::BackupNotKnown => {
            let stack = out(&unknown_backup_stack(now).json());
            kube.on_get(&STACK, stack)
        }
        StatusScene::BackupNotReported => {
            let stack = out(&unreported_backup_stack(now).json());
            kube.on_get(&STACK, stack)
        }
        StatusScene::NotBootstrapped => {
            let absent = refused(NOT_SERVED);
            kube.on_get(&STACK, absent)
        }
        StatusScene::Unauthorized => {
            let refused_stack = refused(UNAUTHORIZED);
            kube.on_get(&STACK, refused_stack)
        }
    }
}

/// The twelve problem applications of [`StatusScene::ApplicationsAttention`]:
/// `workload-00…11` in `shop`, each reporting `OOMKilled` three minutes ago four times,
/// the first also held on its reconcile, the second pinned at a fixed synthetic digest.
fn attention_apps(now: DateTime<Utc>) -> Vec<Value> {
    (0..12)
        .map(|n| {
            let name = format!("workload-{n:02}");
            let app = App::ready(now, "shop", &name).problem(
                "OOMKilled",
                "killed at its memory limit",
                Ago::Minutes(3),
                4,
            );
            let app = if n == 0 {
                app.held(
                    "EnvSecretMissing",
                    "secret shop/db not found",
                    Ago::Hours(3),
                )
            } else {
                app
            };
            let app = if n == 1 {
                app.pinned(PINNED_DIGEST)
            } else {
                app
            };
            app.json()
        })
        .collect()
}

/// The eleven registrations naming the first eleven of them, one logical `app-00…10` per
/// workload in `prod`; the twelfth is unregistered.
fn attention_registrations() -> Vec<Value> {
    (0..11)
        .map(|n| {
            let logical = format!("app-{n:02}");
            let workload = format!("workload-{n:02}");
            registration(&logical, Some("prod"), &[("shop", workload.as_str())])
        })
        .collect()
}

/// The stack of the two working-backup scenes: backups on, the operator's
/// `BackupHealthy=True` three hours ago.
fn working_backup_stack(now: DateTime<Utc>) -> Stack {
    Stack::healthy(now).backups_on().condition(
        "BackupHealthy",
        "True",
        "RunnerHealthy",
        "the backup finished",
        Ago::Hours(3),
    )
}

/// The stack of [`StatusScene::BackupNotKnown`]: backups on, a verdict the reader
/// cannot classify.
fn unknown_backup_stack(now: DateTime<Utc>) -> Stack {
    Stack::healthy(now).backups_on().condition(
        "BackupHealthy",
        "Unknown",
        "AwaitingFirstRun",
        "not yet judged",
        Ago::Hours(3),
    )
}

/// The stack of [`StatusScene::BackupNotReported`]: backups on, the current operator,
/// and no `BackupHealthy` verdict written at all.
fn unreported_backup_stack(now: DateTime<Utc>) -> Stack {
    Stack::healthy(now).backups_on()
}

/// The [`TopScene`]'s read: `top`'s own answer over the scene's strict table, its
/// strictness check sitting between the read and the result.
///
/// # Panics
///
/// Panics when the table answers less than `top` asks.
pub fn top(scene: TopScene) -> CoreResult<TopRead> {
    let kube = top_kube(scene);
    let read = crate::top::read_with(&kube, &CancellationToken::new());
    kube.assert_all_answered();
    read
}

/// The [`TopScene`]'s kube table: the measured solo cluster, with the one read the scene
/// is about replaced.
fn top_kube(scene: TopScene) -> FakeKube {
    match scene {
        TopScene::CpuOvercommitted => {
            let mut pods = solo_pods();
            pods[2]["spec"]["containers"][0]["resources"]["requests"]["cpu"] = json!("3");
            let mut metrics = node_metrics();
            metrics["items"][0]["usage"]["cpu"] = json!("2500000000n");
            let kube = measured_kube(&pods);
            let node_sample = out(&metrics);
            kube.on_raw(NODE_METRICS_PATH, node_sample)
        }
        TopScene::NotReadyCordoned => {
            let kube = measured_kube(&solo_pods());
            let cordoned = out(&list(vec![raw_node(NODE, true, false)]));
            kube.on_get(&NODES, cordoned)
        }
        TopScene::Forbidden => {
            let kube = measured_kube(&solo_pods());
            kube.on_get(&NODES, refused(NODES_FORBIDDEN))
        }
        TopScene::Unauthorized => {
            let kube = measured_kube(&solo_pods());
            kube.on_get(&NODES, refused(UNAUTHORIZED))
        }
        TopScene::Unreachable => {
            let kube = measured_kube(&solo_pods());
            kube.on_get(&NODES, FakeReply::Silent)
        }
    }
}

/// The [`PlatformScene`]'s read: `platform status`'s whole report over the scene's table,
/// its strictness check sitting between the read and the result.
///
/// # Panics
///
/// Panics when the table answers less than the read asks.
pub fn platform(scene: PlatformScene, now: DateTime<Utc>) -> CoreResult<PlatformReport> {
    let kube = platform_kube(scene, now);
    let read = crate::platform::read_with(&kube, &CancellationToken::new());
    kube.assert_all_answered();
    read
}

/// The [`PlatformScene`]'s kube table: the one stack get, answered with the scene's stack.
fn platform_kube(scene: PlatformScene, now: DateTime<Utc>) -> FakeKube {
    match scene {
        PlatformScene::Rich => FakeKube::new().on_get(&STACK, out(&rich_stack(now))),
        PlatformScene::LegacyRollback => FakeKube::new()
            .on_get(&STACK, out(&legacy_stack(now)))
            .on_list(&COMPONENT_APPLICATIONS, out(&list(vec![]))),
    }
}

/// The stack of [`PlatformScene::Rich`]: held at the release it runs while a newer one
/// waits, auto-upgrading, autoscale and default environment set, six releases of
/// history, two reported components with one frozen pin — and the three conditions in
/// the three polarities the reader assigns.
fn rich_stack(now: DateTime<Utc>) -> Value {
    let mut stack = Stack::healthy(now)
        .available(NEWER)
        .autoscale("up-only")
        .default_environment("prod")
        .components(
            &[("ingress", "1.11.2"), ("postgres", "16.2")],
            &[("ingress", CURRENT)],
        )
        .history(&[
            (CURRENT, Some(Ago::Days(3)), "succeeded"),
            ("1.4.1", Some(Ago::Days(8)), "succeeded"),
            ("1.4.0", Some(Ago::Days(13)), "succeeded"),
            (OLDER, Some(Ago::Days(18)), "succeeded"),
            ("1.3.6", Some(Ago::Days(23)), "failed"),
            (BEFORE_REPORTING, Some(Ago::Days(28)), "succeeded"),
        ])
        .condition(
            "Ready",
            "False",
            "Degraded",
            "the platform Application is Degraded",
            Ago::Hours(3),
        )
        .condition(
            "ReconcileStalled",
            "True",
            "DeadlineExceeded",
            "the last reconcile hit its deadline",
            Ago::Hours(3),
        )
        .condition("FutureSignal", "False", "Quiet", "no signal", Ago::Hours(3))
        .json();
    // The two spec fields the healthy builder leaves unset: the stack is held at the
    // release it runs while a newer one waits, and it upgrades itself. A patch on the
    // raw input object, never on a returned report.
    stack["spec"]["pin"] = json!(CURRENT);
    stack["spec"]["autoUpgrade"] = json!(true);
    stack
}

/// The stack of [`PlatformScene::LegacyRollback`]: the release before the operators that
/// write the backup and stall conditions, with their conditions left on the stack.
fn legacy_stack(now: DateTime<Utc>) -> Value {
    Stack::healthy(now)
        .current(BEFORE_REPORTING)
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
        .condition(
            "ReconcileStalled",
            "True",
            "DeadlineExceeded",
            "the last reconcile hit its deadline",
            Ago::Hours(3),
        )
        .json()
}

#[cfg(test)]
mod tests {
    use std::panic::{catch_unwind, AssertUnwindSafe};

    use serde_json::Value;

    use super::*;
    use crate::cluster::ClusterReach;
    use crate::error::{codes, CoreError, UiError};
    use crate::fixtures::report::fixed_now;
    use crate::kube::KubeErrorKind;
    use crate::status::{BackupHealth, Health, Section};

    /// A producer result as the wire sees it.
    fn wire<T: serde::Serialize>(read: CoreResult<T>) -> Value {
        serde_json::to_value(read.expect("a fixture read")).expect("the wire value")
    }

    /// A scene's scripted error as the wire sees it: the real [`UiError`] projection, so
    /// the catalog freezes what the desktop would receive — the result is never turned
    /// into a success to fit it in.
    fn err_wire(read: CoreResult<TopRead>) -> Value {
        let error = read.expect_err("the scene's scripted error");
        serde_json::to_value(UiError::from(&error)).expect("the wire error")
    }

    /// All seventeen scenes, named, as their wire values — the byte-identity freeze. The
    /// three deliberately scripted top errors ride as their error projections.
    fn catalog(now: DateTime<Utc>) -> Vec<(&'static str, Value)> {
        vec![
            (
                "status-approvals-pending",
                wire(status(StatusScene::ApprovalsPending, now)),
            ),
            (
                "status-plans-forbidden",
                wire(status(StatusScene::PlansForbidden, now)),
            ),
            (
                "status-applications-forbidden",
                wire(status(StatusScene::ApplicationsForbidden, now)),
            ),
            (
                "status-naming-forbidden",
                wire(status(StatusScene::NamingForbidden, now)),
            ),
            (
                "status-applications-attention",
                wire(status(StatusScene::ApplicationsAttention, now)),
            ),
            (
                "status-backup-working",
                wire(status(StatusScene::BackupWorking, now)),
            ),
            (
                "status-backup-not-known",
                wire(status(StatusScene::BackupNotKnown, now)),
            ),
            (
                "status-backup-not-reported",
                wire(status(StatusScene::BackupNotReported, now)),
            ),
            (
                "status-not-bootstrapped",
                wire(status(StatusScene::NotBootstrapped, now)),
            ),
            (
                "status-unauthorized",
                wire(status(StatusScene::Unauthorized, now)),
            ),
            (
                "top-cpu-overcommitted",
                wire(top(TopScene::CpuOvercommitted)),
            ),
            (
                "top-not-ready-cordoned",
                wire(top(TopScene::NotReadyCordoned)),
            ),
            ("top-forbidden", err_wire(top(TopScene::Forbidden))),
            ("top-unauthorized", err_wire(top(TopScene::Unauthorized))),
            ("top-unreachable", err_wire(top(TopScene::Unreachable))),
            ("platform-rich", wire(platform(PlatformScene::Rich, now))),
            (
                "platform-legacy-rollback",
                wire(platform(PlatformScene::LegacyRollback, now)),
            ),
        ]
    }

    /// Two of the three raw plans still wait — the completed one is terminal — and the
    /// reader's summary counts exactly those, carrying each plan's name, classification
    /// and creation.
    #[test]
    fn approvals_pending_counts_two_of_three_plans() {
        let now = fixed_now();
        let report = status(StatusScene::ApprovalsPending, now).expect("a fixture status");
        assert!(matches!(report.reach, ClusterReach::Reached));
        assert!(matches!(report.platform, Section::Read { .. }));
        assert!(matches!(report.apps, Section::Read { .. }));
        let plans = match &report.plans {
            Section::Read { value } => value,
            other => panic!("expected the plans section, got {other:?}"),
        };
        assert_eq!(plans.plans.len(), 2, "the completed plan is terminal");
        assert_eq!(report.summary.approvals, Some(2));
        assert_eq!(report.summary.health, Health::Attention);
        assert_eq!(plans.plans[0].name.as_deref(), Some("docs-migration"));
        assert_eq!(
            plans.plans[0].classification.as_deref(),
            Some("destructive")
        );
        assert_eq!(
            plans.plans[0].created.as_deref(),
            Some(Ago::Hours(3).before(now).as_str())
        );
        // A plan the controller has written no phase for is waiting too.
        assert_eq!(plans.plans[1].name.as_deref(), Some("keys-rotation"));
        assert_eq!(plans.plans[1].classification.as_deref(), None);
    }

    /// A 403 on the plans read is that section's `NotRead` with the real projection's
    /// kind and first stderr line — the rest of the read continues, and the summary
    /// carries no invented approval count.
    #[test]
    fn a_refused_plans_read_is_not_read_with_its_detail() {
        let now = fixed_now();
        let report = status(StatusScene::PlansForbidden, now).expect("a fixture status");
        assert!(matches!(report.reach, ClusterReach::Reached));
        assert!(matches!(report.platform, Section::Read { .. }));
        assert!(matches!(report.apps, Section::Read { .. }));
        let error = match &report.plans {
            Section::NotRead { error } => error,
            other => panic!("expected a refused plans section, got {other:?}"),
        };
        let mut keys = error.fields.keys();
        assert_eq!(keys.next().map(String::as_str), Some("detail"));
        assert_eq!(keys.next().map(String::as_str), Some("kind"));
        assert_eq!(keys.next(), None, "no invented field rides along");
        assert_eq!(
            error.fields.get("kind").and_then(Value::as_str),
            Some("forbidden")
        );
        let first = PLANS_FORBIDDEN
            .lines()
            .next()
            .expect("the 403's first line");
        assert_eq!(
            error.fields.get("detail").and_then(Value::as_str),
            Some(first)
        );
        assert_eq!(report.summary.approvals, None);
        assert_eq!(report.summary.problem_apps, Some(0));
        assert_eq!(report.summary.health, Health::Attention);
    }

    /// A 403 on the applications list leaves the problems unknown (`None`, never `0`)
    /// while the registrations were still read and the plans are known — one refused
    /// section is not a whole refused cluster.
    #[test]
    fn a_refused_applications_list_names_no_problem_apps() {
        let now = fixed_now();
        let report = status(StatusScene::ApplicationsForbidden, now).expect("a fixture status");
        assert!(matches!(report.reach, ClusterReach::Reached));
        assert!(matches!(report.platform, Section::Read { .. }));
        assert!(matches!(report.plans, Section::Read { .. }));
        let error = match &report.apps {
            Section::NotRead { error } => error,
            other => panic!("expected a refused apps section, got {other:?}"),
        };
        assert_eq!(
            error.fields.get("kind").and_then(Value::as_str),
            Some("forbidden")
        );
        assert_eq!(report.summary.problem_apps, None);
        assert_eq!(report.summary.approvals, Some(0));
        assert_eq!(report.summary.health, Health::Attention);
    }

    /// With the registrations refused, the one problem application still arrives —
    /// unnamed (`registration: None` is *unknown* while `naming_failed`, never a
    /// confident unclaimed) — and the summary counts it.
    #[test]
    fn refused_registrations_leave_rows_unnamed_not_unclaimed() {
        let now = fixed_now();
        let report = status(StatusScene::NamingForbidden, now).expect("a fixture status");
        assert!(matches!(report.reach, ClusterReach::Reached));
        let rollup = match &report.apps {
            Section::Read { value } => value,
            other => panic!("expected the roll-up, got {other:?}"),
        };
        assert!(rollup.naming_failed, "the registrations were refused");
        assert_eq!(rollup.problems.len(), 1);
        let row = &rollup.problems[0];
        assert_eq!(row.name.as_deref(), Some("shop-api"));
        assert!(
            row.registration.is_none(),
            "unnamed, not confidently unclaimed"
        );
        assert_eq!(
            row.newest.as_ref().map(|p| p.reason.as_str()),
            Some("OOMKilled")
        );
        assert_eq!(report.summary.problem_apps, Some(1));
        assert_eq!(report.summary.health, Health::Attention);
    }

    /// Twelve problem applications arrive as twelve rows — the core caps nothing — with
    /// the held-and-problem row counted once, the pinned row on its own list, eleven
    /// rows named by their registrations and the last one genuinely unclaimed.
    #[test]
    fn twelve_problem_applications_arrive_whole() {
        let now = fixed_now();
        let report = status(StatusScene::ApplicationsAttention, now).expect("a fixture status");
        assert!(matches!(report.reach, ClusterReach::Reached));
        assert!(matches!(report.platform, Section::Read { .. }));
        let rollup = match &report.apps {
            Section::Read { value } => value,
            other => panic!("expected the roll-up, got {other:?}"),
        };
        assert_eq!(rollup.checked, 12);
        assert_eq!(rollup.problems.len(), 12, "the core reports every row");
        assert!(!rollup.naming_failed, "the registrations answered");
        assert_eq!(report.summary.problem_apps, Some(12));
        assert_eq!(report.summary.health, Health::Attention);
        let first = &rollup.problems[0];
        assert_eq!(first.name.as_deref(), Some("workload-00"));
        assert_eq!(
            first.held.as_ref().map(|h| h.reason.as_str()),
            Some("EnvSecretMissing")
        );
        assert_eq!(
            first.newest.as_ref().map(|p| p.reason.as_str()),
            Some("OOMKilled")
        );
        assert_eq!(first.ledger_count, 1, "the hold and the ledger are one row");
        assert_eq!(
            first
                .registration
                .as_ref()
                .map(|r| r.application.as_deref()),
            Some(Some("app-00"))
        );
        assert_eq!(
            first
                .registration
                .as_ref()
                .and_then(|r| r.environment.as_deref()),
            Some("prod")
        );
        let last = &rollup.problems[11];
        assert_eq!(last.name.as_deref(), Some("workload-11"));
        assert!(
            last.registration.is_none(),
            "the last workload is genuinely unclaimed"
        );
        assert_eq!(rollup.pinned.len(), 1);
        assert_eq!(rollup.pinned[0].name.as_deref(), Some("workload-01"));
        assert_eq!(rollup.pinned[0].reference, PINNED_DIGEST);
    }

    /// The working backup is `Working` with the runner's own last-success stamp — read
    /// from the record the reader alone asks for when the verdict is `True` — and the
    /// health stays `Ok`.
    #[test]
    fn a_working_backup_carries_the_runners_last_success() {
        let now = fixed_now();
        let report = status(StatusScene::BackupWorking, now).expect("a fixture status");
        let backups = report.backups.as_ref().expect("a read stack has backups");
        assert!(backups.enabled);
        match &backups.health {
            Some(BackupHealth::Working { last_success }) => {
                assert_eq!(
                    last_success.as_deref(),
                    Some(Ago::Hours(3).before(now).as_str())
                );
            }
            other => panic!("expected a working backup, got {other:?}"),
        }
        assert!(
            backups.retention.is_none(),
            "no BackupRetention condition here"
        );
        assert_eq!(report.summary.health, Health::Ok);
    }

    /// A verdict the reader cannot classify is `NotKnown` with the operator's reason —
    /// attention, and the record is never asked.
    #[test]
    fn an_unclassifiable_backup_verdict_is_not_known() {
        let now = fixed_now();
        let report = status(StatusScene::BackupNotKnown, now).expect("a fixture status");
        let backups = report.backups.as_ref().expect("a read stack has backups");
        assert!(backups.enabled);
        match &backups.health {
            Some(BackupHealth::NotKnown { reason }) => {
                assert_eq!(reason, "AwaitingFirstRun");
            }
            other => panic!("expected an unknown backup verdict, got {other:?}"),
        }
        assert_eq!(report.summary.health, Health::Attention);
    }

    /// An enabled backup with no verdict at all is `NotReported` — no release named, no
    /// stale condition carried, no working backup invented.
    #[test]
    fn a_missing_backup_verdict_is_not_reported() {
        let now = fixed_now();
        let report = status(StatusScene::BackupNotReported, now).expect("a fixture status");
        let backups = report.backups.as_ref().expect("a read stack has backups");
        assert!(backups.enabled);
        match &backups.health {
            Some(BackupHealth::NotReported {
                predates,
                stale_left,
            }) => {
                assert_eq!(predates.as_deref(), None);
                assert!(!stale_left);
            }
            other => panic!("expected an unreported backup, got {other:?}"),
        }
        assert!(backups.retention.is_none());
        assert_eq!(report.summary.health, Health::Attention);
    }

    /// A cluster with no stack read honestly (`Read` of `None`), reach
    /// `NotBootstrapped`, no backups — and the core's own `Failing` verdict, not a
    /// guessed `Unknown`.
    #[test]
    fn a_missing_stack_is_not_bootstrapped_and_failing() {
        let now = fixed_now();
        let report = status(StatusScene::NotBootstrapped, now).expect("a fixture status");
        assert!(matches!(report.reach, ClusterReach::NotBootstrapped));
        assert_eq!(report.platform, Section::Read { value: None });
        assert!(report.backups.is_none(), "backups are facts on the stack");
        assert!(matches!(report.apps, Section::Read { .. }));
        assert!(matches!(report.plans, Section::Read { .. }));
        assert_eq!(report.summary.health, Health::Failing);
    }

    /// A first 401 is an `Unauthorized` reach carrying the projection's kind and detail,
    /// and the read continues — the other four reads still happen and read.
    #[test]
    fn a_first_401_is_unauthorized_and_keeps_reading() {
        let now = fixed_now();
        let kube = status_kube(StatusScene::Unauthorized, now);
        let report = status_from(&kube, now).expect("a fixture status");
        assert_eq!(
            kube.calls().len(),
            4,
            "a refused credential does not stop the other sections"
        );
        let error = match &report.reach {
            ClusterReach::Unauthorized { error } => error,
            other => panic!("expected an unauthorized reach, got {other:?}"),
        };
        assert_eq!(
            error.fields.get("kind").and_then(Value::as_str),
            Some("unauthorized")
        );
        assert_eq!(
            error.fields.get("detail").and_then(Value::as_str),
            Some(UNAUTHORIZED)
        );
        assert!(matches!(report.platform, Section::NotRead { .. }));
        assert!(matches!(report.apps, Section::Read { .. }));
        assert!(matches!(report.plans, Section::Read { .. }));
        assert!(report.backups.is_none());
        assert_eq!(report.summary.health, Health::Failing);
    }

    /// Requested and in-use stay two different halves: with the shop pod asking 3 cores
    /// and the node measured at 2500m, the reader reports the over-commit on each half
    /// itself — and memory and disk are not claimed over-committed.
    #[test]
    fn cpu_overcommit_arrives_as_two_distinct_halves() {
        let read = top(TopScene::CpuOvercommitted).expect("a fixture top");
        let TopRead::Report { report } = read else {
            panic!("expected a report, got {read:?}")
        };
        assert_eq!(
            report.buckets.len(),
            4,
            "all four buckets, built by the core"
        );
        let solo = &report.nodes[0];
        assert_eq!(solo.cpu.requested, 3350, "100m + 250m + 3000m");
        assert_eq!(solo.cpu.schedulable(), -1450);
        assert_eq!(solo.cpu.in_use, Some(2500));
        assert_eq!(solo.cpu.free(), Some(-600));
        assert!(
            solo.memory.schedulable() > 0,
            "memory is not over-requested"
        );
        assert!(solo.memory.free() > Some(0), "memory is not over-used");
        assert!(solo.disk.schedulable() > 0, "disk is not over-requested");
        assert!(solo.disk.free() > Some(0), "disk is not over-used");
    }

    /// The cordoned, not-ready node keeps its two flags next to its measured numbers —
    /// the reader's own words, no new endpoint.
    #[test]
    fn a_cordoned_node_keeps_its_flags() {
        let read = top(TopScene::NotReadyCordoned).expect("a fixture top");
        let TopRead::Report { report } = read else {
            panic!("expected a report, got {read:?}")
        };
        let solo = &report.nodes[0];
        assert!(!solo.ready);
        assert!(solo.cordoned);
        assert_eq!(
            solo.cpu.in_use,
            Some(413),
            "the measured base still answers"
        );
    }

    /// A 403 on the nodes read is the top read's error — kubectl's own, classified —
    /// and never an empty report. The refused first read is the whole read.
    #[test]
    fn a_refused_nodes_read_is_the_top_reads_error() {
        let kube = top_kube(TopScene::Forbidden);
        let read = crate::top::read_with(&kube, &CancellationToken::new());
        kube.assert_all_answered();
        assert_eq!(
            kube.calls().len(),
            1,
            "the refused first read ends the read"
        );
        let error = read.expect_err("a refused nodes read is an error, never a report");
        assert!(
            matches!(error, CoreError::Cli(cli_core::CliError::Kubectl { .. })),
            "{error:?}"
        );
        let ui = UiError::from(&error);
        assert_eq!(
            ui.fields.get("kind").and_then(Value::as_str),
            Some("forbidden")
        );
        assert_eq!(
            ui.fields.get("detail").and_then(Value::as_str),
            Some(NODES_FORBIDDEN)
        );
    }

    /// A 401 on the nodes read likewise fails with its own kind and detail.
    #[test]
    fn an_unauthorized_nodes_read_carries_kind_and_detail() {
        let kube = top_kube(TopScene::Unauthorized);
        let read = crate::top::read_with(&kube, &CancellationToken::new());
        kube.assert_all_answered();
        let error = read.expect_err("a refused credential is an error, never a report");
        assert!(
            matches!(error, CoreError::Cli(cli_core::CliError::Kubectl { .. })),
            "{error:?}"
        );
        let ui = UiError::from(&error);
        assert_eq!(
            ui.fields.get("kind").and_then(Value::as_str),
            Some("unauthorized")
        );
        assert_eq!(
            ui.fields.get("detail").and_then(Value::as_str),
            Some(UNAUTHORIZED)
        );
    }

    /// A cluster that never answers fails the top read with our own `unreachable` — the
    /// core's own code, its kind in the fields, and no detail field invented.
    #[test]
    fn a_silent_nodes_read_is_our_own_unreachable() {
        let kube = top_kube(TopScene::Unreachable);
        let read = crate::top::read_with(&kube, &CancellationToken::new());
        kube.assert_all_answered();
        let error = read.expect_err("a silent cluster is an error, never a report");
        match &error {
            CoreError::Kube {
                kind: KubeErrorKind::Unreachable,
                ..
            } => {}
            other => panic!("expected our own unreachable, got {other:?}"),
        }
        let ui = UiError::from(&error);
        assert_eq!(ui.code.as_deref(), Some(codes::KUBE_FAILED));
        assert_eq!(
            ui.fields.get("kind").and_then(Value::as_str),
            Some("unreachable")
        );
        assert!(
            !ui.fields.contains_key("detail"),
            "the core's own error projects no detail field"
        );
    }

    /// The rich stack arrives whole: held at the release it runs while a newer one
    /// waits, auto-upgrading, autoscale and default environment set, six history
    /// entries newest-first, two reported components with one frozen pin — and the
    /// three conditions in the three polarities the reader assigns.
    #[test]
    fn the_rich_stack_arrives_whole() {
        let now = fixed_now();
        let report = platform(PlatformScene::Rich, now).expect("a fixture platform read");
        let detail = report.stack.as_ref().expect("the fixture stack");
        assert_eq!(detail.tier, Some(1));
        assert_eq!(detail.channel.as_deref(), Some("stable"));
        assert_eq!(detail.pin.as_deref(), Some(CURRENT));
        assert_eq!(detail.auto_upgrade, Some(true));
        assert_eq!(detail.view.versions.current.as_deref(), Some(CURRENT));
        assert_eq!(detail.view.versions.available.as_deref(), Some(NEWER));
        assert_eq!(detail.defaults.autoscale.as_deref(), Some("up-only"));
        assert_eq!(detail.defaults.default_environment.as_deref(), Some("prod"));
        let versions: Vec<&str> = detail.history.iter().map(|e| e.version.as_str()).collect();
        assert_eq!(versions.first(), Some(&CURRENT), "newest first");
        assert_eq!(detail.history.len(), 6);
        let components = &detail.components;
        assert!(components.versions_reported);
        assert_eq!(components.rows.len(), 2);
        assert_eq!(components.rows[0].name, "ingress");
        assert_eq!(components.rows[0].version.as_deref(), Some("1.11.2"));
        assert_eq!(components.rows[0].frozen_at.as_deref(), Some(CURRENT));
        assert_eq!(components.rows[1].name, "postgres");
        assert_eq!(components.rows[1].frozen_at.as_deref(), None);
        let find = |type_: &str| {
            detail
                .view
                .conditions
                .iter()
                .find(|c| c.type_ == type_)
                .unwrap_or_else(|| panic!("the {type_} condition is on the stack"))
        };
        let ready = find("Ready");
        assert_eq!(ready.status, "False");
        assert!(matches!(
            ready.polarity,
            Some(crate::platform::ConditionPolarity::Positive)
        ));
        let stalled = find("ReconcileStalled");
        assert_eq!(stalled.status, "True");
        assert!(matches!(
            stalled.polarity,
            Some(crate::platform::ConditionPolarity::Negative)
        ));
        let future = find("FutureSignal");
        assert_eq!(future.status, "False");
        assert!(future.polarity.is_none(), "a type this build does not know");
        assert!(!ready.not_current && !stalled.not_current && !future.not_current);
    }

    /// A stack rolled back below the operators that write the backup and stall
    /// conditions: the conditions ride along marked not current, the operator reports
    /// no backups, and the components are not reported.
    #[test]
    fn a_rolled_back_stack_marks_its_inherited_conditions() {
        let now = fixed_now();
        let report = platform(PlatformScene::LegacyRollback, now).expect("a fixture platform read");
        let detail = report.stack.as_ref().expect("the fixture stack");
        assert_eq!(
            detail.view.versions.current.as_deref(),
            Some(BEFORE_REPORTING)
        );
        let backups = &detail.view.backups;
        assert!(backups.enabled);
        assert!(
            !backups.operator_reports,
            "the running operator predates the conditions"
        );
        assert!(detail.components.rows.is_empty());
        assert!(
            !detail.components.versions_reported,
            "the operator reports no components"
        );
        let inherited = ["BackupHealthy", "BackupRetention", "ReconcileStalled"];
        for type_ in inherited {
            let condition = detail
                .view
                .conditions
                .iter()
                .find(|c| c.type_ == type_)
                .unwrap_or_else(|| panic!("the {type_} condition is on the stack"));
            assert!(
                condition.not_current,
                "{type_} was left by a newer operator"
            );
        }
        let healthy = detail
            .view
            .conditions
            .iter()
            .find(|c| c.type_ == "BackupHealthy")
            .expect("the BackupHealthy condition");
        assert_eq!(healthy.status, "False");
        assert_eq!(healthy.reason, "RunnerOOMKilled");
    }

    /// Every scene regenerates to its own bytes, twice, at the fixed epoch — the freeze
    /// a committed mock promises — under seventeen fixed names.
    #[test]
    fn the_scene_catalog_regenerates_byte_identical() {
        let now = fixed_now();
        let names: Vec<&'static str> = catalog(now).iter().map(|(name, _)| *name).collect();
        assert_eq!(
            names,
            [
                "status-approvals-pending",
                "status-plans-forbidden",
                "status-applications-forbidden",
                "status-naming-forbidden",
                "status-applications-attention",
                "status-backup-working",
                "status-backup-not-known",
                "status-backup-not-reported",
                "status-not-bootstrapped",
                "status-unauthorized",
                "top-cpu-overcommitted",
                "top-not-ready-cordoned",
                "top-forbidden",
                "top-unauthorized",
                "top-unreachable",
                "platform-rich",
                "platform-legacy-rollback",
            ]
        );
        let once = catalog(now);
        let twice = catalog(now);
        assert_eq!(once.len(), 17);
        for ((name, first), (_, second)) in once.into_iter().zip(twice) {
            let first = serde_json::to_vec(&first).expect("wire bytes");
            let second = serde_json::to_vec(&second).expect("wire bytes");
            assert_eq!(first, second, "{name} regenerated differently");
        }
    }

    /// The raw builders write their times from the caller's `now`: a scene produced at a
    /// later moment carries that moment's stamps through the readers, both in the
    /// runner's record and in a plan's creation.
    #[test]
    fn scene_inputs_use_the_supplied_clock() {
        let later = fixed_now() + chrono::Duration::days(40);
        let report = status(StatusScene::BackupWorking, later).expect("a fixture status");
        let backups = report.backups.as_ref().expect("a read stack has backups");
        match &backups.health {
            Some(BackupHealth::Working { last_success }) => {
                assert_eq!(
                    last_success.as_deref(),
                    Some(Ago::Hours(3).before(later).as_str())
                );
            }
            other => panic!("expected a working backup, got {other:?}"),
        }
        let report = status(StatusScene::ApprovalsPending, later).expect("a fixture status");
        let plans = match &report.plans {
            Section::Read { value } => value,
            other => panic!("expected the plans section, got {other:?}"),
        };
        assert_eq!(
            plans.plans[0].created.as_deref(),
            Some(Ago::Hours(3).before(later).as_str())
        );
    }

    /// The strictness the producers promise: the working backup's record answer missing
    /// from the table — a read the reader degrades to a recordless `Working` — fails the
    /// producer, and the fake's own record names the unscripted get.
    #[test]
    fn unscripted_fake_answers_panic_the_producer() {
        let now = fixed_now();
        let kube = super::super::status_kube(super::super::StatusCase::Healthy, now)
            .on_get(&STACK, out(&working_backup_stack(now).json()));
        let result = catch_unwind(AssertUnwindSafe(|| status_from(&kube, now)));
        assert!(
            result.is_err(),
            "a missing kube answer must fail the producer"
        );
        assert_eq!(
            kube.unanswered(),
            [BACKUP_RECORD.args()],
            "the unscripted read is the backup record get, the only gap"
        );
    }
}
