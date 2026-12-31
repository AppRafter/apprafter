// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The status report on `FakeKube` at the fixtures' fixed epoch (B60, B62, B76): the health
//! verdict table (§3.4) through [`read_with`], B9's exact short-circuit and call order, the
//! first-request reach rules (B70), the backup facts and retention decisions exactly as the
//! CLI's pure logic reads them, the fallible local header (B64), open-failure degradation,
//! cancellation that is never projected, and the wire shapes (serde, and the `ts` feature).

use std::sync::atomic::{AtomicBool, Ordering as AtomicOrdering};

use cli_core::Tier;
use jiff::{SignedDuration, Timestamp};
use serde_json::{json, Value};

use super::*;
use crate::fixtures;
use crate::fixtures::apps::{registration, App};
use crate::fixtures::time::Ago;
use crate::kube::{FakeKube, FakeReply, KubeList, KubeVersion};
use crate::target::testkit;

/// d5-a2's fixtures' epoch (B76): every time below is an offset from it.
fn now() -> Timestamp {
    str::parse::<jiff::Timestamp>("2026-10-16T12:00:00Z").expect("a test time")
}

/// The argv after the client's flags, per read: what `calls()` records.
fn stack_argv() -> Vec<String> {
    platform::STACK.args()
}

fn record_argv() -> Vec<String> {
    BACKUP_RECORD.args()
}

fn apps_argv() -> Vec<String> {
    rollup::APPLICATIONS.args()
}

fn argo_argv() -> Vec<String> {
    rollup::REGISTRATIONS.args()
}

fn plans_argv() -> Vec<String> {
    migration::PLANS.args()
}

fn stack_reply(stack: Value) -> FakeReply {
    FakeReply::Out(stack.to_string())
}

/// A wrapped `fixtures::list` reply.
fn list_reply(items: Vec<Value>) -> FakeReply {
    FakeReply::Out(fixtures::list(items).to_string())
}

/// The healthy fixture stack, changed by `f`, as the object.
fn stack_value(
    now: Timestamp,
    f: impl FnOnce(fixtures::platform::Stack) -> fixtures::platform::Stack,
) -> Value {
    f(fixtures::platform::Stack::healthy(now)).json()
}

/// [`stack_value`], as the fake's stdout.
fn stack(
    now: Timestamp,
    f: impl FnOnce(fixtures::platform::Stack) -> fixtures::platform::Stack,
) -> FakeReply {
    stack_reply(stack_value(now, f))
}

/// One clean application and the registration that names it.
fn clean_apps(now: Timestamp) -> (FakeReply, FakeReply) {
    (
        list_reply(vec![App::ready(now, "shop", "shop-api").json()]),
        list_reply(vec![registration("shop", None, &[("shop", "shop-api")])]),
    )
}

fn no_plans() -> FakeReply {
    list_reply(vec![])
}

const FORBIDDEN_STACK: &str =
    r#"Error from server (Forbidden): platformstacks.apprafter.io "default" is forbidden"#;
const FORBIDDEN_APPS: &str =
    "Error from server (Forbidden): applications.apprafter.io is forbidden";
const FORBIDDEN_PLANS: &str =
    "Error from server (Forbidden): migrationplans.apprafter.io is forbidden";
const UNAUTHORIZED: &str = "error: You must be logged in to the server (Unauthorized)\n";
const NOT_FOUND_STACK: &str =
    r#"Error from server (NotFound): platformstacks.apprafter.io "default" not found"#;

fn fail(stderr: &str) -> FakeReply {
    FakeReply::Fail {
        exit: 1,
        stderr: stderr.to_string(),
    }
}

/// The healthy fixture stack with backups on, a True verdict, and the runner's record
/// answered — the one backup that asks for it.
fn working_backup_kube(now: Timestamp) -> FakeKube {
    let (apps, argo) = clean_apps(now);
    FakeKube::new()
        .on_get(
            &platform::STACK,
            stack(now, |s| {
                s.backups_on()
                    .condition("BackupHealthy", "True", "Ok", "", Ago::Hours(3))
            }),
        )
        .on_get(
            &BACKUP_RECORD,
            FakeReply::Out(fixtures::platform::backup_status(now, Ago::Hours(3)).to_string()),
        )
        .on_list(&rollup::APPLICATIONS, apps)
        .on_list(&rollup::REGISTRATIONS, argo)
        .on_get(&migration::PLANS, no_plans())
}

fn healthy_kube(now: Timestamp) -> FakeKube {
    let (apps, argo) = clean_apps(now);
    FakeKube::new()
        .on_get(&platform::STACK, stack(now, |s| s))
        .on_list(&rollup::APPLICATIONS, apps)
        .on_list(&rollup::REGISTRATIONS, argo)
        .on_get(&migration::PLANS, no_plans())
}

/// Which reach a row expects, by variant — the projected error inside it is asserted
/// separately, never fabricated here.
#[derive(Debug, Clone, Copy)]
enum ReachExpect {
    Reached,
    Unauthorized,
    Unreachable,
    Failed,
    NotBootstrapped,
}

/// One row of the verdict table: the fake, and what the read must say.
struct Row {
    name: &'static str,
    kube: FakeKube,
    health: Health,
    reach: ReachExpect,
    problem_apps: Option<u32>,
    approvals: Option<u32>,
}

/// §3.4's rule as a table, every case read through `read_with` on `FakeKube` at the fixed
/// epoch — not through an isolated classifier — with the fake's own strictness on: a case
/// that passed on an unanswered call would pin nothing real. Precedence is Unknown reach →
/// Failing reach/backup → Attention → Ok; an unavailable count is `None`, never 0. A read
/// that asks for a reply no row provides fails on `assert_all_answered`, so an unexpected
/// call (a record lookup for a False verdict, a workload read behind B9) fails here.
#[test]
fn health_verdict_table() {
    let now = now();
    let record =
        || FakeReply::Out(fixtures::platform::backup_status(now, Ago::Hours(3)).to_string());
    let rows = vec![
        Row {
            name: "reached-and-clean-is-ok",
            kube: healthy_kube(now),
            health: Health::Ok,
            reach: ReachExpect::Reached,
            problem_apps: Some(0),
            approvals: Some(0),
        },
        Row {
            name: "pinned-rows-alone-are-not-attention",
            kube: {
                let apps = list_reply(vec![App::ready(now, "shop", "shop-api")
                    .pinned("registry.example/app@sha256:aaa")
                    .json()]);
                let argo = list_reply(vec![registration("shop", None, &[("shop", "shop-api")])]);
                FakeKube::new()
                    .on_get(&platform::STACK, stack(now, |s| s))
                    .on_list(&rollup::APPLICATIONS, apps)
                    .on_list(&rollup::REGISTRATIONS, argo)
                    .on_get(&migration::PLANS, no_plans())
            },
            health: Health::Ok,
            reach: ReachExpect::Reached,
            problem_apps: Some(0),
            approvals: Some(0),
        },
        Row {
            name: "naming-failed-alone-is-not-attention",
            kube: {
                let (apps, _) = clean_apps(now);
                FakeKube::new()
                    .on_get(&platform::STACK, stack(now, |s| s))
                    .on_list(&rollup::APPLICATIONS, apps)
                    .on_list(&rollup::REGISTRATIONS, fail(FORBIDDEN_APPS))
                    .on_get(&migration::PLANS, no_plans())
            },
            health: Health::Ok,
            reach: ReachExpect::Reached,
            problem_apps: Some(0),
            approvals: Some(0),
        },
        Row {
            name: "an-unhealthy-condition-is-attention",
            kube: {
                let (apps, argo) = clean_apps(now);
                FakeKube::new()
                    .on_get(
                        &platform::STACK,
                        stack(now, |s| {
                            s.condition("Synced", "False", "OutOfSync", "drifted", Ago::Hours(3))
                        }),
                    )
                    .on_list(&rollup::APPLICATIONS, apps)
                    .on_list(&rollup::REGISTRATIONS, argo)
                    .on_get(&migration::PLANS, no_plans())
            },
            health: Health::Attention,
            reach: ReachExpect::Reached,
            problem_apps: Some(0),
            approvals: Some(0),
        },
        Row {
            name: "a-negative-condition-that-is-true-is-attention",
            kube: {
                let (apps, argo) = clean_apps(now);
                FakeKube::new()
                    .on_get(
                        &platform::STACK,
                        stack(now, |s| {
                            s.condition(
                                "YankedVersion",
                                "True",
                                "Yanked",
                                "needs.redis is broken",
                                Ago::Hours(3),
                            )
                        }),
                    )
                    .on_list(&rollup::APPLICATIONS, apps)
                    .on_list(&rollup::REGISTRATIONS, argo)
                    .on_get(&migration::PLANS, no_plans())
            },
            health: Health::Attention,
            reach: ReachExpect::Reached,
            problem_apps: Some(0),
            approvals: Some(0),
        },
        Row {
            name: "a-condition-this-build-cannot-classify-is-attention",
            kube: {
                let (apps, argo) = clean_apps(now);
                FakeKube::new()
                    .on_get(
                        &platform::STACK,
                        stack(now, |s| {
                            s.condition(
                                "BrandNewCondition",
                                "Unknown",
                                "Why",
                                "the operator wrote something new",
                                Ago::Hours(3),
                            )
                        }),
                    )
                    .on_list(&rollup::APPLICATIONS, apps)
                    .on_list(&rollup::REGISTRATIONS, argo)
                    .on_get(&migration::PLANS, no_plans())
            },
            health: Health::Attention,
            reach: ReachExpect::Reached,
            problem_apps: Some(0),
            approvals: Some(0),
        },
        Row {
            name: "a-problem-application-is-attention",
            kube: {
                let apps = list_reply(vec![App::ready(now, "shop", "shop-api")
                    .problem("OOMKilled", "killed", Ago::Minutes(3), 4)
                    .json()]);
                let argo = list_reply(vec![registration("shop", None, &[("shop", "shop-api")])]);
                FakeKube::new()
                    .on_get(&platform::STACK, stack(now, |s| s))
                    .on_list(&rollup::APPLICATIONS, apps)
                    .on_list(&rollup::REGISTRATIONS, argo)
                    .on_get(&migration::PLANS, no_plans())
            },
            health: Health::Attention,
            reach: ReachExpect::Reached,
            problem_apps: Some(1),
            approvals: Some(0),
        },
        Row {
            name: "a-held-application-is-attention",
            kube: {
                let apps = list_reply(vec![App::ready(now, "shop", "shop-api")
                    .held(
                        "EnvSecretMissing",
                        "secret shop/db not found",
                        Ago::Hours(3),
                    )
                    .json()]);
                let argo = list_reply(vec![registration("shop", None, &[("shop", "shop-api")])]);
                FakeKube::new()
                    .on_get(&platform::STACK, stack(now, |s| s))
                    .on_list(&rollup::APPLICATIONS, apps)
                    .on_list(&rollup::REGISTRATIONS, argo)
                    .on_get(&migration::PLANS, no_plans())
            },
            health: Health::Attention,
            reach: ReachExpect::Reached,
            problem_apps: Some(1),
            approvals: Some(0),
        },
        Row {
            name: "a-pending-approval-is-attention",
            kube: {
                let (apps, argo) = clean_apps(now);
                FakeKube::new()
                    .on_get(&platform::STACK, stack(now, |s| s))
                    .on_list(&rollup::APPLICATIONS, apps)
                    .on_list(&rollup::REGISTRATIONS, argo)
                    .on_get(
                        &migration::PLANS,
                        list_reply(vec![fixtures::plans::plan(
                            now,
                            "shop",
                            "web-9f2",
                            Some("destructive"),
                            None,
                        )]),
                    )
            },
            health: Health::Attention,
            reach: ReachExpect::Reached,
            problem_apps: Some(0),
            approvals: Some(1),
        },
        Row {
            name: "a-first-403-is-the-sections-not-read-and-reached",
            kube: FakeKube::new()
                .on_get(&platform::STACK, fail(FORBIDDEN_STACK))
                .on_list(&rollup::APPLICATIONS, list_reply(vec![]))
                .on_list(&rollup::REGISTRATIONS, list_reply(vec![]))
                .on_get(&migration::PLANS, no_plans()),
            health: Health::Attention,
            reach: ReachExpect::Reached,
            problem_apps: Some(0),
            approvals: Some(0),
        },
        Row {
            name: "a-first-401-is-unauthorized-and-still-reads-the-rest",
            kube: FakeKube::new().otherwise(fail(UNAUTHORIZED)),
            health: Health::Failing,
            reach: ReachExpect::Unauthorized,
            problem_apps: None,
            approvals: None,
        },
        Row {
            name: "an-unreachable-first-read-fails-and-checks-nothing-else",
            kube: FakeKube::new().on_get(&platform::STACK, FakeReply::Silent),
            health: Health::Failing,
            reach: ReachExpect::Unreachable,
            problem_apps: None,
            approvals: None,
        },
        Row {
            name: "any-other-first-read-fails-and-still-reads-the-rest",
            kube: FakeKube::new()
                .on_get(&platform::STACK, fail("something nobody has seen before"))
                .on_list(&rollup::APPLICATIONS, list_reply(vec![]))
                .on_list(&rollup::REGISTRATIONS, list_reply(vec![]))
                .on_get(&migration::PLANS, no_plans()),
            health: Health::Failing,
            reach: ReachExpect::Failed,
            problem_apps: Some(0),
            approvals: Some(0),
        },
        Row {
            name: "an-absent-stack-is-not-bootstrapped-and-still-reads-the-rest",
            kube: FakeKube::new()
                .on_get(&platform::STACK, fail(NOT_FOUND_STACK))
                .on_list(&rollup::APPLICATIONS, list_reply(vec![]))
                .on_list(&rollup::REGISTRATIONS, list_reply(vec![]))
                .on_get(&migration::PLANS, no_plans()),
            health: Health::Failing,
            reach: ReachExpect::NotBootstrapped,
            problem_apps: Some(0),
            approvals: Some(0),
        },
        Row {
            name: "backups-disabled-are-quiet-and-claim-nothing",
            kube: healthy_kube(now),
            health: Health::Ok,
            reach: ReachExpect::Reached,
            problem_apps: Some(0),
            approvals: Some(0),
        },
        Row {
            name: "a-working-backup-is-ok",
            kube: working_backup_kube(now),
            health: Health::Ok,
            reach: ReachExpect::Reached,
            problem_apps: Some(0),
            approvals: Some(0),
        },
        Row {
            name: "a-failing-backup-is-failing",
            kube: {
                let (apps, argo) = clean_apps(now);
                FakeKube::new()
                    .on_get(
                        &platform::STACK,
                        stack(now, |s| {
                            s.backups_on().condition(
                                "BackupHealthy",
                                "False",
                                "RunnerOOMKilled",
                                "the backup runner was killed at its memory limit",
                                Ago::Hours(3),
                            )
                        }),
                    )
                    .on_list(&rollup::APPLICATIONS, apps)
                    .on_list(&rollup::REGISTRATIONS, argo)
                    .on_get(&migration::PLANS, no_plans())
            },
            health: Health::Failing,
            reach: ReachExpect::Reached,
            problem_apps: Some(0),
            approvals: Some(0),
        },
        Row {
            name: "a-backup-not-known-to-be-working-is-attention",
            kube: {
                let (apps, argo) = clean_apps(now);
                FakeKube::new()
                    .on_get(
                        &platform::STACK,
                        stack(now, |s| {
                            s.backups_on().condition(
                                "BackupHealthy",
                                "Degraded",
                                "SomethingNew",
                                "an operator this build has not met",
                                Ago::Hours(3),
                            )
                        }),
                    )
                    .on_list(&rollup::APPLICATIONS, apps)
                    .on_list(&rollup::REGISTRATIONS, argo)
                    .on_get(&migration::PLANS, no_plans())
            },
            health: Health::Attention,
            reach: ReachExpect::Reached,
            problem_apps: Some(0),
            approvals: Some(0),
        },
        Row {
            name: "an-operator-too-old-to-report-backups-is-attention",
            kube: {
                let (apps, argo) = clean_apps(now);
                FakeKube::new()
                    .on_get(
                        &platform::STACK,
                        stack(now, |s| {
                            s.current(fixtures::platform::BEFORE_REPORTING)
                                .backups_on()
                                .condition("BackupHealthy", "True", "Ok", "", Ago::Hours(3))
                        }),
                    )
                    .on_list(&rollup::APPLICATIONS, apps)
                    .on_list(&rollup::REGISTRATIONS, argo)
                    .on_get(&migration::PLANS, no_plans())
            },
            health: Health::Attention,
            reach: ReachExpect::Reached,
            problem_apps: Some(0),
            approvals: Some(0),
        },
        Row {
            name: "an-enabled-backup-with-no-verdict-is-attention",
            kube: {
                let (apps, argo) = clean_apps(now);
                FakeKube::new()
                    .on_get(&platform::STACK, stack(now, |s| s.backups_on()))
                    .on_list(&rollup::APPLICATIONS, apps)
                    .on_list(&rollup::REGISTRATIONS, argo)
                    .on_get(&migration::PLANS, no_plans())
            },
            health: Health::Attention,
            reach: ReachExpect::Reached,
            problem_apps: Some(0),
            approvals: Some(0),
        },
        Row {
            name: "a-retention-warning-is-attention",
            kube: {
                let (apps, argo) = clean_apps(now);
                FakeKube::new()
                    .on_get(
                        &platform::STACK,
                        stack(now, |s| {
                            s.backups_on()
                                .condition("BackupHealthy", "True", "Ok", "", Ago::Hours(3))
                                .condition(
                                    "BackupRetention",
                                    "False",
                                    "PruneFailed",
                                    "the last prune failed",
                                    Ago::Days(9),
                                )
                        }),
                    )
                    .on_get(&BACKUP_RECORD, record())
                    .on_list(&rollup::APPLICATIONS, apps)
                    .on_list(&rollup::REGISTRATIONS, argo)
                    .on_get(&migration::PLANS, no_plans())
            },
            health: Health::Attention,
            reach: ReachExpect::Reached,
            problem_apps: Some(0),
            approvals: Some(0),
        },
        Row {
            name: "enforced-retention-is-quiet",
            kube: {
                let (apps, argo) = clean_apps(now);
                FakeKube::new()
                    .on_get(
                        &platform::STACK,
                        stack(now, |s| {
                            s.backups_on()
                                .condition("BackupHealthy", "True", "Ok", "", Ago::Hours(3))
                                .condition("BackupRetention", "True", "Pruned", "", Ago::Days(3))
                        }),
                    )
                    .on_get(&BACKUP_RECORD, record())
                    .on_list(&rollup::APPLICATIONS, apps)
                    .on_list(&rollup::REGISTRATIONS, argo)
                    .on_get(&migration::PLANS, no_plans())
            },
            health: Health::Ok,
            reach: ReachExpect::Reached,
            problem_apps: Some(0),
            approvals: Some(0),
        },
        Row {
            name: "a-refused-apps-read-is-attention-with-an-unknown-count",
            kube: FakeKube::new()
                .on_get(&platform::STACK, stack(now, |s| s))
                .on_list(&rollup::APPLICATIONS, fail(FORBIDDEN_APPS))
                .on_list(&rollup::REGISTRATIONS, list_reply(vec![]))
                .on_get(&migration::PLANS, no_plans()),
            health: Health::Attention,
            reach: ReachExpect::Reached,
            problem_apps: None,
            approvals: Some(0),
        },
        Row {
            name: "a-refused-plans-read-is-attention-with-an-unknown-count",
            kube: {
                let (apps, argo) = clean_apps(now);
                FakeKube::new()
                    .on_get(&platform::STACK, stack(now, |s| s))
                    .on_list(&rollup::APPLICATIONS, apps)
                    .on_list(&rollup::REGISTRATIONS, argo)
                    .on_get(&migration::PLANS, fail(FORBIDDEN_PLANS))
            },
            health: Health::Attention,
            reach: ReachExpect::Reached,
            problem_apps: Some(0),
            approvals: None,
        },
    ];
    for row in &rows {
        let half = read_with(&row.kube, now, &CancellationToken::new())
            .unwrap_or_else(|e| panic!("{}: read failed: {e}", row.name));
        assert_eq!(half.summary.health, row.health, "{}", row.name);
        assert!(
            matches!(
                (&half.reach, row.reach),
                (ClusterReach::Reached, ReachExpect::Reached)
                    | (ClusterReach::Unauthorized { .. }, ReachExpect::Unauthorized)
                    | (ClusterReach::Unreachable { .. }, ReachExpect::Unreachable)
                    | (ClusterReach::Failed { .. }, ReachExpect::Failed)
                    | (ClusterReach::NotBootstrapped, ReachExpect::NotBootstrapped)
            ),
            "{}: reach was {:?}",
            row.name,
            half.reach
        );
        assert_eq!(half.summary.problem_apps, row.problem_apps, "{}", row.name);
        assert_eq!(half.summary.approvals, row.approvals, "{}", row.name);
        row.kube.assert_all_answered();
    }
}

/// The reach rows the table carries only by variant, with their projected errors: the
/// `kind` field names a 401 apart from a dead cluster (B70), and the desktop never has to
/// parse the sentence.
#[test]
fn the_table_reaches_carry_their_projected_errors() {
    let now = now();
    let half = read_with(
        &FakeKube::new().otherwise(fail(UNAUTHORIZED)),
        now,
        &CancellationToken::new(),
    )
    .unwrap();
    match half.reach {
        ClusterReach::Unauthorized { error } => {
            assert_eq!(error.fields.get("kind"), Some(&json!("unauthorized")));
            assert!(error.message.contains("Unauthorized"), "{error:?}");
        }
        other => panic!("expected unauthorized, got {other:?}"),
    }

    let half = read_with(
        &FakeKube::new().on_get(&platform::STACK, FakeReply::Silent),
        now,
        &CancellationToken::new(),
    )
    .unwrap();
    match half.reach {
        ClusterReach::Unreachable { error } => {
            assert_eq!(error.fields.get("kind"), Some(&json!("unreachable")));
            assert!(error.message.contains("no answer within"), "{error:?}");
        }
        other => panic!("expected unreachable, got {other:?}"),
    }

    let half = read_with(
        &FakeKube::new().on_get(&platform::STACK, fail("something nobody has seen before")),
        now,
        &CancellationToken::new(),
    )
    .unwrap();
    assert!(
        matches!(half.reach, ClusterReach::Failed { .. }),
        "{:?}",
        half.reach
    );
}

/// B9: an unreachable PlatformStack read is the whole read — one call, everything else
/// `NotChecked`, no backup record, unknown counts. And the happy path's exact order:
/// stack, (the runner's record, only when the verdict is True,) the applications, their
/// registrations, the plans.
#[test]
fn b9_short_circuit_and_exact_call_order() {
    let now = now();
    // Unreachable: exactly one call, and the sections say they were not checked.
    let kube = FakeKube::new().on_get(&platform::STACK, FakeReply::Silent);
    let half = read_with(&kube, now, &CancellationToken::new()).unwrap();
    assert_eq!(
        kube.calls(),
        vec![stack_argv()],
        "B9: nothing after the stack"
    );
    kube.assert_all_answered();
    assert!(
        matches!(half.platform, Section::NotRead { .. }),
        "{:?}",
        half.platform
    );
    assert_eq!(half.apps, Section::NotChecked);
    assert_eq!(half.plans, Section::NotChecked);
    assert_eq!(half.backups, None);
    assert_eq!(half.summary.health, Health::Failing);
    assert_eq!(half.summary.problem_apps, None, "unknown is None, not 0");
    assert_eq!(half.summary.approvals, None, "unknown is None, not 0");
    assert!(!half.summary.node_disk_pressure, "no claim of health");

    // Backups off: the record is never asked.
    let kube = healthy_kube(now);
    let half = read_with(&kube, now, &CancellationToken::new()).unwrap();
    assert_eq!(
        kube.calls(),
        vec![stack_argv(), apps_argv(), argo_argv(), plans_argv()]
    );
    assert_eq!(half.summary.health, Health::Ok);

    // A working backup: the record sits between the stack and the workloads.
    let kube = working_backup_kube(now);
    let half = read_with(&kube, now, &CancellationToken::new()).unwrap();
    assert_eq!(
        kube.calls(),
        vec![
            stack_argv(),
            record_argv(),
            apps_argv(),
            argo_argv(),
            plans_argv()
        ]
    );
    kube.assert_all_answered();
    assert_eq!(half.summary.health, Health::Ok);
}

/// A later section's 401 or 403 is that section's `NotRead`; it never reclassifies the
/// reach the first request decided.
#[test]
fn later_section_failures_never_reclassify_the_reach() {
    let now = now();
    // A 403 on the platform section is `Reached`, and the read continues.
    let kube = FakeKube::new()
        .on_get(&platform::STACK, fail(FORBIDDEN_STACK))
        .on_list(&rollup::APPLICATIONS, list_reply(vec![]))
        .on_list(&rollup::REGISTRATIONS, list_reply(vec![]))
        .on_get(&migration::PLANS, no_plans());
    let half = read_with(&kube, now, &CancellationToken::new()).unwrap();
    assert_eq!(half.reach, ClusterReach::Reached);
    assert!(
        matches!(half.platform, Section::NotRead { .. }),
        "{:?}",
        half.platform
    );
    assert!(matches!(half.apps, Section::Read { .. }), "{:?}", half.apps);
    assert_eq!(half.summary.health, Health::Attention);

    // A 403 on the plans: still `Reached`, the plans section's NotRead.
    let (apps, argo) = clean_apps(now);
    let kube = FakeKube::new()
        .on_get(&platform::STACK, stack(now, |s| s))
        .on_list(&rollup::APPLICATIONS, apps)
        .on_list(&rollup::REGISTRATIONS, argo)
        .on_get(&migration::PLANS, fail(FORBIDDEN_PLANS));
    let half = read_with(&kube, now, &CancellationToken::new()).unwrap();
    assert_eq!(half.reach, ClusterReach::Reached);
    assert!(
        matches!(half.plans, Section::NotRead { .. }),
        "{:?}",
        half.plans
    );
    assert_eq!(half.summary.approvals, None);

    // A 401 on the applications: still `Reached`.
    let kube = FakeKube::new()
        .on_get(&platform::STACK, stack(now, |s| s))
        .on_list(&rollup::APPLICATIONS, fail(UNAUTHORIZED))
        .on_list(&rollup::REGISTRATIONS, fail(UNAUTHORIZED))
        .on_get(&migration::PLANS, no_plans());
    let half = read_with(&kube, now, &CancellationToken::new()).unwrap();
    assert_eq!(half.reach, ClusterReach::Reached);
    assert!(
        matches!(half.apps, Section::NotRead { .. }),
        "{:?}",
        half.apps
    );
    assert_eq!(half.summary.health, Health::Attention);
    assert_eq!(half.summary.problem_apps, None);
}

/// A first 401 is not B9: every other kind was asked, in the landed order, and each
/// refused read is its section's `NotRead` — never `NotChecked`, never a reach, and the
/// runner's record is not read (no stack was). Pinned explicitly: an all-`None` count
/// alone could not tell a wrong short-circuit from the real rule.
#[test]
fn a_first_401_continues_reading_every_other_kind() {
    let now = now();
    let kube = FakeKube::new().otherwise(fail(UNAUTHORIZED));
    let half = read_with(&kube, now, &CancellationToken::new()).unwrap();
    assert_eq!(
        kube.calls(),
        vec![stack_argv(), apps_argv(), argo_argv(), plans_argv()],
        "a 401 does not short-circuit the read"
    );
    kube.assert_all_answered();
    assert!(
        matches!(half.platform, Section::NotRead { .. }),
        "{:?}",
        half.platform
    );
    assert!(
        matches!(half.apps, Section::NotRead { .. }),
        "{:?}",
        half.apps
    );
    assert!(
        matches!(half.plans, Section::NotRead { .. }),
        "{:?}",
        half.plans
    );
    assert!(
        matches!(half.reach, ClusterReach::Unauthorized { .. }),
        "{:?}",
        half.reach
    );
    assert_eq!(half.summary.health, Health::Failing);
    assert_eq!(half.summary.problem_apps, None);
    assert_eq!(half.summary.approvals, None);
}

/// An absent stack is an honest `Read { value: None }` with reach `not_bootstrapped` — no
/// fictional stack, no invented error code — and no backups: there is no stack to carry
/// them.
#[test]
fn an_absent_stack_is_read_none_and_has_no_backups() {
    let now = now();
    let kube = FakeKube::new()
        .on_get(&platform::STACK, fail(NOT_FOUND_STACK))
        .on_list(&rollup::APPLICATIONS, list_reply(vec![]))
        .on_list(&rollup::REGISTRATIONS, list_reply(vec![]))
        .on_get(&migration::PLANS, no_plans());
    let half = read_with(&kube, now, &CancellationToken::new()).unwrap();
    assert_eq!(half.reach, ClusterReach::NotBootstrapped);
    assert_eq!(half.platform, Section::Read { value: None });
    assert_eq!(half.backups, None);
    assert_eq!(half.summary.platform_version, None);
    assert_eq!(half.summary.health, Health::Failing);
    kube.assert_all_answered();
}

/// The runner's record is asked only for an enabled, currently reported, `True` verdict —
/// never for False, unknown, missing, an old operator, or backups that are off — and its
/// failure costs only the age.
#[test]
fn the_backup_record_is_a_courtesy_of_the_working_verdict_only() {
    let now = now();
    let asked = |kube: &FakeKube| {
        kube.calls()
            .iter()
            .filter(|argv| *argv == &record_argv())
            .count()
    };

    // True: exactly once, and its stamp rides along.
    let kube = working_backup_kube(now);
    let half = read_with(&kube, now, &CancellationToken::new()).unwrap();
    assert_eq!(asked(&kube), 1, "one courtesy lookup");
    assert_eq!(
        half.backups.as_ref().and_then(|b| b.health.clone()),
        Some(BackupHealth::Working {
            last_success: Some("2026-10-16T09:00:00Z".to_string()),
        }),
    );

    // False: not asked (the strict fake would flag it), and still Failing.
    let (apps, argo) = clean_apps(now);
    let kube = FakeKube::new()
        .on_get(
            &platform::STACK,
            stack(now, |s| {
                s.backups_on().condition(
                    "BackupHealthy",
                    "False",
                    "RunnerOOMKilled",
                    "the backup runner was killed at its memory limit",
                    Ago::Hours(3),
                )
            }),
        )
        .on_list(&rollup::APPLICATIONS, apps)
        .on_list(&rollup::REGISTRATIONS, argo)
        .on_get(&migration::PLANS, no_plans());
    let half = read_with(&kube, now, &CancellationToken::new()).unwrap();
    assert_eq!(asked(&kube), 0, "no record for a False verdict");
    assert_eq!(
        half.backups.as_ref().and_then(|b| b.health.clone()),
        Some(BackupHealth::Failing {
            reason: "RunnerOOMKilled".to_string(),
            since: Some(Ago::Hours(3).before(now)),
            check_verdict: false,
        }),
    );
    assert_eq!(half.summary.health, Health::Failing);

    // A record that fails, or is not there, costs only the age: Working without it, and
    // the rest of the read goes on.
    for bad in [
        FakeReply::Fail {
            exit: 1,
            stderr: "boom".to_string(),
        },
        fail("Error from server (NotFound): configmaps \"apprafter-backup-status\" not found"),
    ] {
        let (apps, argo) = clean_apps(now);
        let kube = FakeKube::new()
            .on_get(
                &platform::STACK,
                stack(now, |s| {
                    s.backups_on()
                        .condition("BackupHealthy", "True", "Ok", "", Ago::Hours(3))
                }),
            )
            .on_get(&BACKUP_RECORD, bad)
            .on_list(&rollup::APPLICATIONS, apps)
            .on_list(&rollup::REGISTRATIONS, argo)
            .on_get(&migration::PLANS, no_plans());
        let half = read_with(&kube, now, &CancellationToken::new()).unwrap();
        kube.assert_all_answered();
        assert_eq!(
            half.backups.as_ref().and_then(|b| b.health.clone()),
            Some(BackupHealth::Working { last_success: None }),
            "a failed courtesy lookup leaves the age out"
        );
        assert!(
            matches!(half.plans, Section::Read { .. }),
            "{:?}",
            half.plans
        );
        assert_eq!(half.summary.health, Health::Ok);
    }
}

/// The typed seam the legacy CLI reads through ([`backups_view_with`]): the callback is
/// the lazy last-success read — asked exactly once, and only for a `Working` verdict — its
/// stamp rides along, and its error is the read's.
#[test]
fn backups_view_with_asks_the_callback_once_only_for_a_working_verdict() {
    let now = now();
    fn view_of(
        now: Timestamp,
        f: impl FnOnce(fixtures::platform::Stack) -> fixtures::platform::Stack,
    ) -> PlatformStackView {
        platform::view(&stack_value(now, f))
    }
    let working = view_of(now, |s| {
        s.backups_on()
            .condition("BackupHealthy", "True", "Ok", "", Ago::Hours(3))
    });

    // Working: asked exactly once, and its stamp rides along.
    let mut asks = 0;
    let backups = backups_view_with(&working, now, || {
        asks += 1;
        Ok(Some("2026-10-16T09:00:00Z".to_string()))
    })
    .unwrap();
    assert_eq!(asks, 1, "one courtesy lookup");
    assert_eq!(
        backups.health,
        Some(BackupHealth::Working {
            last_success: Some("2026-10-16T09:00:00Z".to_string()),
        }),
    );

    // A verdict that is not Working never asks (the one age is a Working line's courtesy).
    for f in [
        |s: fixtures::platform::Stack| {
            s.backups_on().condition(
                "BackupHealthy",
                "False",
                "RunnerOOMKilled",
                "the backup runner was killed at its memory limit",
                Ago::Hours(3),
            )
        },
        |s: fixtures::platform::Stack| {
            s.backups_on().condition(
                "BackupHealthy",
                "Unknown",
                "NoRunYet",
                "no backup Job has run yet",
                Ago::Hours(3),
            )
        },
        |s: fixtures::platform::Stack| s.backups_on(),
    ] {
        let mut asks = 0;
        let backups = backups_view_with(&view_of(now, f), now, || {
            asks += 1;
            Ok(None)
        })
        .unwrap();
        assert_eq!(asks, 0, "no record for a {:?} verdict", backups.health);
    }

    // An error from the callback is the read's: a cancellation inside the lazy lookup is
    // a cancelled read, never a recordless one.
    let err = backups_view_with(&working, now, || Err(CoreError::Cancelled)).unwrap_err();
    assert!(matches!(err, CoreError::Cancelled), "{err:?}");
}

/// Every backup verdict the CLI words, as the report carries it (raw fields, never a
/// sentence), including the check-vs-backups verdict predicate and the old-operator stamps.
#[test]
fn backup_health_variants() {
    let now = now();
    let record =
        || FakeReply::Out(fixtures::platform::backup_status(now, Ago::Hours(3)).to_string());
    let verdict_of = |stack_json: Value, ask_record: bool| {
        let mut kube = FakeKube::new().on_get(&platform::STACK, stack_reply(stack_json));
        if ask_record {
            kube = kube.on_get(&BACKUP_RECORD, record());
        }
        kube = kube
            .on_list(&rollup::APPLICATIONS, list_reply(vec![]))
            .on_list(&rollup::REGISTRATIONS, list_reply(vec![]))
            .on_get(&migration::PLANS, no_plans());
        let half = read_with(&kube, now, &CancellationToken::new()).unwrap();
        kube.assert_all_answered();
        half.backups.expect("a stack was read")
    };

    // A check verdict, not a backup failure: the operator's message names the run.
    let backups = verdict_of(
        stack_value(now, |s| {
            s.backups_on().condition(
                "BackupHealthy",
                "False",
                "RepositoryCheckFailed",
                "repository check Job apprafter-backup-check-30231 failed: exit status 1",
                Ago::Hours(3),
            )
        }),
        false,
    );
    assert_eq!(
        backups.health,
        Some(BackupHealth::Failing {
            reason: "RepositoryCheckFailed".to_string(),
            since: Some(Ago::Hours(3).before(now)),
            check_verdict: true,
        }),
    );
    // The CronJob form is a check verdict too.
    let backups = verdict_of(
        stack_value(now, |s| {
            s.backups_on().condition(
                "BackupHealthy",
                "False",
                "DeadlineExceeded",
                "CronJob apprafter-system/apprafter-backup-check ran into its deadline",
                Ago::Hours(3),
            )
        }),
        false,
    );
    assert_eq!(
        backups.health,
        Some(BackupHealth::Failing {
            reason: "DeadlineExceeded".to_string(),
            since: Some(Ago::Hours(3).before(now)),
            check_verdict: true,
        }),
    );

    // An unknown status keeps the reason; the record is not asked.
    let backups = verdict_of(
        stack_value(now, |s| {
            s.backups_on().condition(
                "BackupHealthy",
                "Halfway",
                "SomethingElse",
                "an operator this build has not met",
                Ago::Hours(3),
            )
        }),
        false,
    );
    assert_eq!(
        backups.health,
        Some(BackupHealth::NotKnown {
            reason: "SomethingElse".to_string(),
        }),
    );

    // An operator too old to report: the stamp it left, and whether a stale condition
    // sits on the stack; the record is never asked for its verdict.
    let stale = verdict_of(
        stack_value(now, |s| {
            s.current(fixtures::platform::BEFORE_REPORTING)
                .backups_on()
                .condition("BackupHealthy", "True", "Ok", "", Ago::Hours(3))
        }),
        false,
    );
    assert_eq!(
        stale.health,
        Some(BackupHealth::NotReported {
            predates: Some(fixtures::platform::BEFORE_REPORTING.to_string()),
            stale_left: true,
        }),
    );
    let clean_old = verdict_of(
        stack_value(now, |s| {
            s.current(fixtures::platform::BEFORE_REPORTING).backups_on()
        }),
        false,
    );
    assert_eq!(
        clean_old.health,
        Some(BackupHealth::NotReported {
            predates: Some(fixtures::platform::BEFORE_REPORTING.to_string()),
            stale_left: false,
        }),
    );

    // An operator that reports, and no verdict written: not reported either.
    let missing = verdict_of(stack_value(now, |s| s.backups_on()), false);
    assert_eq!(
        missing.health,
        Some(BackupHealth::NotReported {
            predates: None,
            stale_left: false,
        }),
    );

    // Disabled: quiet, and no claim at all — not a working backup.
    let disabled = verdict_of(stack_value(now, |s| s), true);
    assert_eq!(
        disabled,
        BackupsView {
            enabled: false,
            health: None,
            retention: None,
        },
    );
}

/// Retention facts exist exactly where the CLI reaches them (enabled, an operator that
/// reports, a health verdict, a condition on the stack) and carry the raw condition, the
/// raw stamp and the derived decision.
#[test]
fn retention_facts_reach_and_attention() {
    let now = now();
    let read_backups = |stack: Value| {
        let kube = FakeKube::new()
            .on_get(&platform::STACK, stack_reply(stack))
            .on_get(
                &BACKUP_RECORD,
                FakeReply::Out(fixtures::platform::backup_status(now, Ago::Hours(3)).to_string()),
            )
            .on_list(&rollup::APPLICATIONS, list_reply(vec![]))
            .on_list(&rollup::REGISTRATIONS, list_reply(vec![]))
            .on_get(&migration::PLANS, no_plans());
        let half = read_with(&kube, now, &CancellationToken::new()).unwrap();
        kube.assert_all_answered();
        half.backups.expect("a stack was read")
    };
    let healthy_true = |s: fixtures::platform::Stack| {
        s.backups_on()
            .condition("BackupHealthy", "True", "Ok", "", Ago::Hours(3))
    };

    // A warning: the raw condition and stamp ride with the decision.
    let backups = read_backups(stack_value(now, |s| {
        healthy_true(s).condition(
            "BackupRetention",
            "False",
            "PruneFailed",
            "the last prune failed",
            Ago::Days(9),
        )
    }));
    let retention = backups.retention.expect("the CLI warns here");
    assert!(retention.attention);
    assert_eq!(retention.condition.type_, "BackupRetention");
    assert_eq!(retention.condition.reason, "PruneFailed");
    assert_eq!(
        retention.last_prune, None,
        "the healthy fixture carries no prune stamp"
    );

    // An outside-cluster choice inside its grace, with the stamp that says so: quiet.
    let backups = read_backups(stack_value(now, |s| {
        healthy_true(s).last_prune(Ago::Days(3)).condition(
            "BackupRetention",
            "False",
            "EnforcedOutsideCluster",
            "nothing in the cluster prunes, by choice",
            Ago::Days(9),
        )
    }));
    let retention = backups.retention.expect("the facts still ride along");
    assert!(
        !retention.attention,
        "a 3-day-old prune is inside the grace"
    );
    assert_eq!(
        retention.last_prune,
        Some(Ago::Days(3).before(now)),
        "the raw stamp, not an age"
    );
    assert_eq!(
        backups.health,
        Some(BackupHealth::Working {
            last_success: Some("2026-10-16T09:00:00Z".to_string()),
        }),
    );

    // Retention on a stack the CLI would never reach it from: no facts, not zeros.
    let disabled = read_backups(stack_value(now, |s| s));
    assert_eq!(disabled.retention, None, "backups are off");
    let old_operator = read_backups(stack_value(now, |s| {
        s.current(fixtures::platform::BEFORE_REPORTING)
            .backups_on()
            .condition("BackupHealthy", "True", "Ok", "", Ago::Hours(3))
            .condition("BackupRetention", "False", "CheckOff", "", Ago::Days(9))
    }));
    assert_eq!(
        old_operator.retention, None,
        "an old operator's stale retention condition is never judged"
    );
    let no_verdict = read_backups(stack_value(now, |s| {
        s.backups_on()
            .condition("BackupRetention", "False", "CheckOff", "", Ago::Days(9))
    }));
    assert_eq!(
        no_verdict.retention, None,
        "no health verdict, no retention line in the CLI"
    );
}

/// The retention decision, exactly as `retention_summary_line` makes it: whole-day grace
/// of [`RETENTION_GRACE_DAYS`] (8d23h quiet, 9d not), a future stamp quiet, an
/// unparseable one not, the paired causes said once, and an unknown reason warned.
#[test]
fn retention_attention_boundaries() {
    let now = now();
    let retention = |status: &str, reason: &str, since: &str| ConditionView {
        type_: "BackupRetention".to_string(),
        status: status.to_string(),
        reason: reason.to_string(),
        message: String::new(),
        polarity: Some(ConditionPolarity::ReportedElsewhere),
        not_current: false,
        last_transition: (!since.is_empty()).then(|| since.to_string()),
    };
    let prune_stamp = |ago: SignedDuration| fixtures::time::stamp(now - ago);
    let quiet_8d23h = prune_stamp(SignedDuration::from_hours(8 * 24 + 23));
    let warn_9d = prune_stamp(SignedDuration::from_hours(9 * 24));
    let says = |condition: &ConditionView, last_prune: Option<&str>| {
        retention_attention(condition, "Ok", last_prune, now)
    };
    let says_with_health = |condition: &ConditionView, health_reason: &str| {
        retention_attention(condition, health_reason, None, now)
    };

    // Enforced and True: quiet, whatever the stamp.
    for reason in ["Pruned", "NothingToPrune"] {
        assert!(
            !says(&retention("False", reason, &quiet_8d23h), Some(&warn_9d)),
            "{reason} is enforced"
        );
    }
    assert!(
        !says(&retention("True", "CheckOff", &warn_9d), Some(&warn_9d)),
        "True is enforced, not judged"
    );

    // Outside the cluster: quiet within the whole-day grace, warned past it, warned
    // without a stamp, warned on a stamp that does not parse, quiet on a future one.
    let external = retention("False", "EnforcedOutsideCluster", &warn_9d);
    assert!(!says(&external, Some(&quiet_8d23h)), "8d23h <= 8 days");
    assert!(says(&external, Some(&warn_9d)), "9 days is past the grace");
    assert!(says(&external, None), "no stamp, no proof of a prune");
    assert!(says(&external, Some("not a time")), "an unparseable stamp");
    assert!(
        !says(
            &external,
            Some(&prune_stamp(SignedDuration::from_hours(-1)))
        ),
        "a future stamp has not aged past the grace"
    );
    let scoped = retention("False", "PruneNotPermitted", &warn_9d);
    assert!(says(&scoped, None), "PruneNotPermitted is external too");

    // Pending: quiet within the grace of the condition's own stamp.
    let pending = |reason: &str, since: &str| retention("Unknown", reason, since);
    assert!(!says(&pending("NoCheckYet", &quiet_8d23h), None));
    assert!(says(&pending("NoCheckYet", &warn_9d), None));
    assert!(says(&pending("NoPruneYet", ""), None), "no stamp to judge");
    assert!(!says(
        &pending(
            "NoPruneYet",
            &prune_stamp(SignedDuration::from_hours(-2 * 24))
        ),
        None
    ));

    // Problems, and the two pairs the Backups line already names.
    let problem = |reason: &str| retention("False", reason, &warn_9d);
    assert!(says(&problem("PruneFailed"), None));
    assert!(says(&problem("CheckOff"), None));
    assert!(says_with_health(&problem("CheckFailed"), "Ok"));
    assert!(!says_with_health(
        &problem("CheckFailed"),
        "RepositoryCheckFailed"
    ));
    assert!(says_with_health(&problem("CheckFailed"), "RunnerOOMKilled"));
    assert!(!says_with_health(
        &problem("RecordUnreadable"),
        "StateUnreadable"
    ));
    assert!(says_with_health(
        &problem("RecordUnreadable"),
        "RunnerOOMKilled"
    ));

    // A reason this build has never heard of: warned, never silently quiet.
    assert!(says(&retention("False", "BrandNewReason", &warn_9d), None));
}

/// The upgrade rule (`version_summary_line`'s comparison): parsed semver strictly newer by
/// precedence, build metadata ignored, the CLI's `v` prefix stripped, raw strings carried.
#[test]
fn upgrade_available_rule() {
    let view = |current: Option<&str>, available: Option<&str>| PlatformStackView {
        versions: crate::platform::Versions {
            current: current.map(str::to_string),
            target: None,
            available: available.map(str::to_string),
            last_upstream_check: None,
        },
        conditions: Vec::new(),
        backups: crate::platform::BackupFacts {
            enabled: false,
            operator_reports: false,
            last_prune: None,
        },
    };
    assert_eq!(
        upgrade_available(&view(Some("1.4.2"), Some("1.5.0"))),
        Some("1.5.0".to_string())
    );
    assert_eq!(
        upgrade_available(&view(Some("v1.4.2"), Some("v1.5.0"))),
        Some("v1.5.0".to_string()),
        "the same v prefix is stripped, and the raw string carried"
    );
    assert_eq!(
        upgrade_available(&view(Some("1.4.2"), Some("1.3.7"))),
        None,
        "an older release is a yanked current, not an upgrade"
    );
    assert_eq!(
        upgrade_available(&view(Some("1.4.2"), Some("1.4.2"))),
        None,
        "equal is not an upgrade (and is filtered first)"
    );
    assert_eq!(
        upgrade_available(&view(Some("1.4.2+build.1"), Some("1.4.2+build.7"))),
        None,
        "build metadata does not order releases"
    );
    assert_eq!(
        upgrade_available(&view(Some("1.4.2"), Some("branch"))),
        None,
        "an uninterpretable release is named, not judged"
    );
    assert_eq!(upgrade_available(&view(None, Some("1.5.0"))), None);
    assert_eq!(
        upgrade_available(&view(Some("1.4.2"), Some("(unset)"))),
        None,
        "the operator's unset marker is never a version"
    );
}

/// A measured `NodeDiskPressure=True` is the flag; a False, or no platform, is no claim.
#[test]
fn node_disk_pressure_is_a_measured_true() {
    let now = now();
    let (apps, argo) = clean_apps(now);
    let kube = FakeKube::new()
        .on_get(
            &platform::STACK,
            stack(now, |s| {
                s.condition(
                    "NodeDiskPressure",
                    "True",
                    "Pressure",
                    "the root volume is full",
                    Ago::Hours(3),
                )
            }),
        )
        .on_list(&rollup::APPLICATIONS, apps)
        .on_list(&rollup::REGISTRATIONS, argo)
        .on_get(&migration::PLANS, no_plans());
    let half = read_with(&kube, now, &CancellationToken::new()).unwrap();
    assert!(half.summary.node_disk_pressure);
    assert_eq!(half.summary.health, Health::Attention);

    // False is a claim the node made, not pressure.
    let (apps, argo) = clean_apps(now);
    let kube = FakeKube::new()
        .on_get(
            &platform::STACK,
            stack(now, |s| {
                s.condition("NodeDiskPressure", "False", "Ok", "", Ago::Hours(3))
            }),
        )
        .on_list(&rollup::APPLICATIONS, apps)
        .on_list(&rollup::REGISTRATIONS, argo)
        .on_get(&migration::PLANS, no_plans());
    let half = read_with(&kube, now, &CancellationToken::new()).unwrap();
    assert!(!half.summary.node_disk_pressure);
    assert_eq!(half.summary.health, Health::Ok);

    // And an unread platform is no claim of health either.
    let kube = FakeKube::new().on_get(&platform::STACK, FakeReply::Silent);
    let half = read_with(&kube, now, &CancellationToken::new()).unwrap();
    assert!(!half.summary.node_disk_pressure);
}

/// B64: the local header. `State.tier` wins over the configured default, the configured
/// default fills a state without one, a target config that cannot be read never
/// withholds the header, a state that cannot be read stays an error, and a target never
/// applied still headers with its name.
#[test]
fn the_local_header_is_fallible_in_exactly_the_stated_places() {
    let (dir, ctx) = testkit::store(&["prod"], Some("prod"));
    let target = TargetRef::named(&ctx, "prod").unwrap();
    let paths = StatePaths::for_active_target(&ctx.store(), "prod");

    // A target never applied: the name, and the configured default tier (the testkit's
    // target carries `default_tier: solo`), and nothing invented.
    let header_report = header(&ctx, &target).unwrap();
    assert_eq!(header_report.name, "prod");
    assert_eq!(header_report.cluster_name, None);
    assert_eq!(header_report.tier.as_deref(), Some("solo"));
    assert_eq!(header_report.provider, None);

    // The state's tier is what was provisioned; it wins over the configured default.
    State {
        cluster_name: Some("apprafter-prod".to_string()),
        tier: Some(Tier::Team),
        provider: Some("hetzner-cloud".to_string()),
        ..Default::default()
    }
    .save(&paths)
    .unwrap();
    let header_report = header(&ctx, &target).unwrap();
    assert_eq!(
        header_report.cluster_name.as_deref(),
        Some("apprafter-prod")
    );
    assert_eq!(
        header_report.tier.as_deref(),
        Some("team"),
        "the state wins"
    );
    assert_eq!(header_report.provider.as_deref(), Some("hetzner-cloud"));

    // No state tier: the configured default fills in.
    State {
        cluster_name: Some("apprafter-prod".to_string()),
        tier: None,
        provider: None,
        ..Default::default()
    }
    .save(&paths)
    .unwrap();
    let header_report = header(&ctx, &target).unwrap();
    assert_eq!(header_report.tier.as_deref(), Some("solo"));

    // Best-effort config: a target whose config.yaml is gone still headers from the
    // state, and never errors for it.
    std::fs::remove_file(ctx.store().target_config_file("prod")).unwrap();
    let header_report = header(&ctx, &target).unwrap();
    assert_eq!(header_report.name, "prod");
    assert_eq!(
        header_report.cluster_name.as_deref(),
        Some("apprafter-prod")
    );
    assert_eq!(
        header_report.tier, None,
        "neither place had a tier; None, not (unset)"
    );

    // A state that cannot be read is an error: the header never invents a target.
    testkit::seed_state_raw(&ctx, "prod", "{ not json");
    header(&ctx, &target).expect_err("a broken state is an error");
    drop(dir);
}

/// A target with no config at all (the default tier can come from nowhere): the header
/// carries only what the state says.
#[test]
fn a_target_without_a_config_defaults_to_no_tier() {
    let (dir, ctx) = testkit::store(&["fresh"], Some("fresh"));
    testkit::edit(&ctx, "fresh", |t| t.config.default_tier = None);
    let target = TargetRef::named(&ctx, "fresh").unwrap();
    let header_report = header(&ctx, &target).unwrap();
    assert_eq!(header_report.name, "fresh");
    assert_eq!(header_report.tier, None);
    assert_eq!(header_report.cluster_name, None);
    assert_eq!(header_report.provider, None);
    drop(dir);
}

/// B64: a failed open degrades into the report — the reach, every cluster section
/// `NotChecked`, backups absent, unknown counts (`None`, never 0) and the reach table's
/// verdict. The local half is still true.
#[test]
fn an_open_failure_degrades_into_the_report() {
    let (dir, ctx) = testkit::store(&["prod"], Some("prod"));
    let target = TargetRef::named(&ctx, "prod").unwrap();

    // No server ever provisioned: `no_cluster`, and nothing was measured.
    let report = read(&ctx, &target, now(), &CancellationToken::new()).unwrap();
    assert_eq!(report.target.name, "prod");
    assert_eq!(
        report.reach,
        ClusterReach::NoCluster {
            why: crate::cluster::NoClusterWhy::NotProvisioned,
        }
    );
    assert_eq!(report.platform, Section::NotChecked);
    assert_eq!(report.apps, Section::NotChecked);
    assert_eq!(report.plans, Section::NotChecked);
    assert_eq!(report.backups, None);
    assert_eq!(report.summary.health, Health::Unknown);
    assert_eq!(report.summary.approvals, None, "not read is None, not 0");
    assert_eq!(report.summary.problem_apps, None, "not read is None, not 0");
    assert_eq!(report.summary.platform_version, None);
    assert_eq!(report.summary.upgrade_available, None);
    assert!(!report.summary.node_disk_pressure);
    drop(dir);
}

/// A locked store with no key here: the store's own refusal, and `unknown`.
#[test]
fn a_locked_store_is_store_refused_and_unknown() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("store");
    let made = crate::secrets::testing::locked_store(&root, &[("prod", None)]);
    let ctx = Context::for_desktop(root, "http://127.0.0.1:1")
        .with_home_dir(Some(dir.path().join("home")));
    let armored = cli_core::secrets::encrypt_for_recipient(
        "apiVersion: v1\nkind: Config\nclusters: []\n",
        made.recipient(),
    )
    .unwrap();
    State {
        hetzner_cloud: Some(
            serde_json::from_value(json!({
                "server_id": 7,
                "server_name": "n",
                "kubeconfig_age": armored
            }))
            .unwrap(),
        ),
        ..Default::default()
    }
    .save(&StatePaths::for_active_target(&ctx.store(), "prod"))
    .unwrap();
    let target = TargetRef::named(&ctx, "prod").unwrap();
    // `open` resolves kubectl before it asks the store; the read must get past that to
    // name the store's own refusal, so give it one that resolves and is never run.
    let bin = dir.path().join("bin");
    std::fs::create_dir(&bin).unwrap();
    let kubectl = bin.join(format!("kubectl{}", std::env::consts::EXE_SUFFIX));
    std::fs::write(&kubectl, b"").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&kubectl, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let ctx = ctx.with_tool_search_path(bin.into_os_string(), crate::context::PathSource::Explicit);
    let report = read(&ctx, &target, now(), &CancellationToken::new()).unwrap();
    assert!(
        matches!(report.reach, ClusterReach::StoreRefused { .. }),
        "{:?}",
        report.reach
    );
    assert_eq!(report.summary.health, Health::Unknown);
    assert_eq!(report.summary.approvals, None);
}

/// A cancellation is never projected: not as a reach, not as a section error, not as a
/// recordless backup line. Before the read nothing is asked; a cancel that lands with a
/// reply propagates; a reply that says `Cancelled` propagates even with an untripped
/// token.
#[test]
fn cancellation_is_never_projected() {
    let now = now();

    // Before the read: nothing is asked.
    let kube = healthy_kube(now);
    let cancel = CancellationToken::new();
    cancel.cancel();
    let err = read_with(&kube, now, &cancel).expect_err("cancelled");
    assert!(matches!(err, CoreError::Cancelled), "{err:?}");
    assert!(kube.calls().is_empty(), "a cancelled read asks nothing");

    // A cancel that lands while the first read is answered: the read stops there.
    let tripper = TripsOnStack {
        inner: healthy_kube(now),
        cancel: CancellationToken::new(),
        tripped: AtomicBool::new(false),
    };
    let cancel = tripper.cancel.clone();
    let err = read_with(&tripper, now, &cancel).expect_err("cancelled mid-read");
    assert!(matches!(err, CoreError::Cancelled), "{err:?}");
    assert_eq!(tripper.inner.calls(), vec![stack_argv()]);

    // A `Cancelled` answer with an untripped token: it propagates as the read's error,
    // never as a section error or a reach.
    let err = read_with(&CancelledKube, now, &CancellationToken::new()).expect_err("cancelled");
    assert!(matches!(err, CoreError::Cancelled), "{err:?}");

    // The same for the courtesy record lookup: a cancelled record get is a cancelled
    // read, not a backup line without an age.
    let (apps, argo) = clean_apps(now);
    let kube = RecordCancelled {
        inner: FakeKube::new()
            .on_get(
                &platform::STACK,
                stack(now, |s| {
                    s.backups_on()
                        .condition("BackupHealthy", "True", "Ok", "", Ago::Hours(3))
                }),
            )
            .on_list(&rollup::APPLICATIONS, apps)
            .on_list(&rollup::REGISTRATIONS, argo)
            .on_get(&migration::PLANS, no_plans()),
    };
    let err = read_with(&kube, now, &CancellationToken::new()).expect_err("cancelled record");
    assert!(matches!(err, CoreError::Cancelled), "{err:?}");

    // And for the workload reads: a cancelled list is a cancelled read, never a section
    // that could not be read.
    let kube = ListsCancelled {
        inner: healthy_kube(now),
    };
    let err = read_with(&kube, now, &CancellationToken::new()).expect_err("cancelled lists");
    assert!(matches!(err, CoreError::Cancelled), "{err:?}");
}

/// `read` itself: an open whose cancel lands (B84's check) is the error, not an offline
/// report.
#[test]
fn a_cancelled_open_is_an_error_not_a_reach() {
    let (dir, ctx) = testkit::store(&["prod"], Some("prod"));
    let bin = dir.path().join("bin");
    std::fs::create_dir(&bin).unwrap();
    let kubectl = bin.join(format!("kubectl{}", std::env::consts::EXE_SUFFIX));
    std::fs::write(&kubectl, b"").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&kubectl, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let ctx = ctx.with_tool_search_path(bin.into_os_string(), crate::context::PathSource::Explicit);
    testkit::seed_server(&ctx, "prod", 7, "node-1", None);
    let target = TargetRef::named(&ctx, "prod").unwrap();
    let cancel = CancellationToken::new();
    cancel.cancel();
    let err = read(&ctx, &target, now(), &cancel).expect_err("cancelled before the store");
    assert!(matches!(err, CoreError::Cancelled), "{err:?}");
    drop(dir);
}

/// A cancellation is never degraded into a report, even when the access fails before its
/// own cancel check: an unprovisioned target and a missing tool are refusals `open` meets
/// before it looks at the token, and a pre-tripped read must still be an error — never an
/// `unknown` report that says nothing was measured.
#[test]
fn cancelled_early_open_failures_are_errors_not_reports() {
    let now = now();
    let (dir, ctx) = testkit::store(&["prod"], Some("prod"));
    let target = TargetRef::named(&ctx, "prod").unwrap();
    let cancel = CancellationToken::new();
    cancel.cancel();

    // `open` refuses an unprovisioned target at its state read, before it checks the
    // token. The read must still answer the cancel.
    let err = read(&ctx, &target, now, &cancel).expect_err("a cancelled read is an error");
    assert!(matches!(err, CoreError::Cancelled), "{err:?}");

    // A server, and no kubectl on the owned (empty) search path: the same early refusal
    // (the resolver runs before the token does), the same rule. No real tool, no store.
    testkit::seed_server(&ctx, "prod", 7, "node-1", None);
    let bin = dir.path().join("empty-bin");
    std::fs::create_dir(&bin).unwrap();
    let ctx = ctx.with_tool_search_path(bin.into_os_string(), crate::context::PathSource::Explicit);
    let err = read(&ctx, &target, now, &cancel).expect_err("a cancelled read is an error");
    assert!(matches!(err, CoreError::Cancelled), "{err:?}");
    drop(dir);
}

/// The wire: `status` on the read sections, snake_case verdicts, camelCase fields, and
/// the three section states distinct on it.
#[test]
fn the_report_serialises_as_documented() {
    let now = now();
    // A working backup plus a quiet retention line with its raw stamp: the wire shapes.
    let (apps, argo) = clean_apps(now);
    let kube = FakeKube::new()
        .on_get(
            &platform::STACK,
            stack(now, |s| {
                s.backups_on()
                    .condition("BackupHealthy", "True", "Ok", "", Ago::Hours(3))
                    .condition(
                        "BackupRetention",
                        "False",
                        "EnforcedOutsideCluster",
                        "nothing in the cluster prunes, by choice",
                        Ago::Days(9),
                    )
                    .last_prune(Ago::Days(3))
            }),
        )
        .on_get(
            &BACKUP_RECORD,
            FakeReply::Out(fixtures::platform::backup_status(now, Ago::Hours(3)).to_string()),
        )
        .on_list(&rollup::APPLICATIONS, apps)
        .on_list(&rollup::REGISTRATIONS, argo)
        .on_get(&migration::PLANS, no_plans());
    let half = read_with(&kube, now, &CancellationToken::new()).unwrap();
    let wire = serde_json::to_value(&half).unwrap();
    assert_eq!(wire["reach"], json!({"status": "reached"}));
    assert_eq!(wire["summary"]["health"], json!("ok"));
    assert_eq!(wire["summary"]["approvals"], json!(0));
    assert_eq!(wire["summary"]["problemApps"], json!(0));
    assert_eq!(wire["summary"]["platformVersion"], json!("1.4.2"));
    assert_eq!(wire["summary"]["upgradeAvailable"], json!(null));
    assert_eq!(wire["summary"]["nodeDiskPressure"], json!(false));
    assert_eq!(wire["platform"]["status"], json!("read"));
    assert!(wire["platform"]["value"].is_object(), "{wire}");
    assert_eq!(wire["apps"]["status"], json!("read"));
    assert_eq!(wire["plans"]["status"], json!("read"));
    assert_eq!(wire["backups"]["enabled"], json!(true));
    assert_eq!(
        wire["backups"]["health"],
        json!({"status": "working", "lastSuccess": "2026-10-16T09:00:00Z"})
    );
    let retention = &wire["backups"]["retention"];
    assert_eq!(retention["attention"], json!(false));
    assert_eq!(retention["lastPrune"], json!(Ago::Days(3).before(now)));
    assert_eq!(retention["condition"]["type"], json!("BackupRetention"));
    assert_eq!(retention["condition"]["notCurrent"], json!(false));

    // A skipped section carries only its name (B9's short-circuit); a refused one
    // carries its projected error; a stack no one wrote is an honest Read of null.
    let kube = FakeKube::new().on_get(&platform::STACK, FakeReply::Silent);
    let half = read_with(&kube, now, &CancellationToken::new()).unwrap();
    let wire = serde_json::to_value(&half).unwrap();
    assert_eq!(wire["platform"]["status"], json!("not_read"));
    assert!(wire["platform"]["error"]["message"].is_string(), "{wire}");
    assert_eq!(wire["apps"], json!({"status": "not_checked"}));
    assert_eq!(wire["plans"], json!({"status": "not_checked"}));
    assert_eq!(wire["backups"], json!(null));
    assert_eq!(wire["summary"]["health"], json!("failing"));
}

/// The courtesy record fails ordinarily while the cancel lands: the read stops — a
/// cancelled read, never a `Working` line without its age.
#[test]
fn record_failure_with_a_landed_cancel_is_cancelled() {
    let now = now();
    let (apps, argo) = clean_apps(now);
    let kube = RecordFailsThenTrips {
        inner: FakeKube::new()
            .on_get(
                &platform::STACK,
                stack(now, |s| {
                    s.backups_on()
                        .condition("BackupHealthy", "True", "Ok", "", Ago::Hours(3))
                }),
            )
            .on_get(&BACKUP_RECORD, fail("boom"))
            .on_list(&rollup::APPLICATIONS, apps)
            .on_list(&rollup::REGISTRATIONS, argo)
            .on_get(&migration::PLANS, no_plans()),
        cancel: CancellationToken::new(),
        tripped: AtomicBool::new(false),
    };
    let err = read_with(&kube, now, &kube.cancel).expect_err("cancelled");
    assert!(matches!(err, CoreError::Cancelled), "{err:?}");
}

/// The `ts` feature compiles the report types' TypeScript declarations (WI-529 exports
/// them; here they only have to exist and name themselves).
#[cfg(feature = "ts")]
#[test]
fn the_report_types_carry_typescript_declarations() {
    use ts_rs::{Config, TS};
    let cfg = Config::new();
    assert_eq!(<StatusReport as TS>::name(&cfg), "StatusReport");
    assert_eq!(<ClusterHalf as TS>::name(&cfg), "ClusterHalf");
    assert_eq!(<TargetHeader as TS>::name(&cfg), "TargetHeader");
    assert_eq!(<StatusSummary as TS>::name(&cfg), "StatusSummary");
    assert_eq!(<BackupsView as TS>::name(&cfg), "BackupsView");
    assert_eq!(<BackupHealth as TS>::name(&cfg), "BackupHealth");
    assert_eq!(<RetentionFacts as TS>::name(&cfg), "RetentionFacts");
    assert_eq!(<Health as TS>::name(&cfg), "Health");
    // The generic section, at two concrete arguments: a generic instantiation is named by
    // its concrete TS type.
    assert_eq!(<Section<u8> as TS>::name(&cfg), "Section<number>");
    assert_eq!(<Section<String> as TS>::name(&cfg), "Section<string>");
}

/// A `Kube` that trips its token while the stack read is answered: the cancel that lands
/// with a reply is what stops the read.
struct TripsOnStack {
    inner: FakeKube,
    cancel: CancellationToken,
    tripped: AtomicBool,
}

impl Kube for TripsOnStack {
    fn server_version(&self, cancel: &CancellationToken) -> CoreResult<KubeVersion> {
        self.inner.server_version(cancel)
    }

    fn get(&self, q: &KubeGet<'_>, cancel: &CancellationToken) -> CoreResult<Option<Value>> {
        // The fake answers first, then the cancel lands: the read stops on the check it
        // makes after every reply.
        let answer = self.inner.get(q, cancel);
        if q.resource == "platformstack" && !self.tripped.swap(true, AtomicOrdering::SeqCst) {
            self.cancel.cancel();
        }
        answer
    }

    fn list(&self, q: &KubeList<'_>, cancel: &CancellationToken) -> CoreResult<Vec<Value>> {
        self.inner.list(q, cancel)
    }

    fn raw(&self, path: &str, cancel: &CancellationToken) -> CoreResult<Result<Value, String>> {
        self.inner.raw(path, cancel)
    }
}

/// Every read answers `Cancelled` while its token stays untripped: a cancelled reply,
/// whatever made it, is the read's error — never a section error or a reach.
struct CancelledKube;

impl Kube for CancelledKube {
    fn server_version(&self, _cancel: &CancellationToken) -> CoreResult<KubeVersion> {
        Err(CoreError::Cancelled)
    }

    fn get(&self, _q: &KubeGet<'_>, _cancel: &CancellationToken) -> CoreResult<Option<Value>> {
        Err(CoreError::Cancelled)
    }

    fn list(&self, _q: &KubeList<'_>, _cancel: &CancellationToken) -> CoreResult<Vec<Value>> {
        Err(CoreError::Cancelled)
    }

    fn raw(&self, _path: &str, _cancel: &CancellationToken) -> CoreResult<Result<Value, String>> {
        Err(CoreError::Cancelled)
    }
}

/// The courtesy record lookup answers `Cancelled` (token untripped): a cancelled read,
/// never a backup line without its age.
struct RecordCancelled {
    inner: FakeKube,
}

impl Kube for RecordCancelled {
    fn server_version(&self, cancel: &CancellationToken) -> CoreResult<KubeVersion> {
        self.inner.server_version(cancel)
    }

    fn get(&self, q: &KubeGet<'_>, cancel: &CancellationToken) -> CoreResult<Option<Value>> {
        if q.resource == "configmap" {
            return Err(CoreError::Cancelled);
        }
        self.inner.get(q, cancel)
    }

    fn list(&self, q: &KubeList<'_>, cancel: &CancellationToken) -> CoreResult<Vec<Value>> {
        self.inner.list(q, cancel)
    }

    fn raw(&self, path: &str, cancel: &CancellationToken) -> CoreResult<Result<Value, String>> {
        self.inner.raw(path, cancel)
    }
}

/// The workload lists answer `Cancelled` (token untripped): a cancelled read, never a
/// section that could not be read.
struct ListsCancelled {
    inner: FakeKube,
}

impl Kube for ListsCancelled {
    fn server_version(&self, cancel: &CancellationToken) -> CoreResult<KubeVersion> {
        self.inner.server_version(cancel)
    }

    fn get(&self, q: &KubeGet<'_>, cancel: &CancellationToken) -> CoreResult<Option<Value>> {
        self.inner.get(q, cancel)
    }

    fn list(&self, _q: &KubeList<'_>, _cancel: &CancellationToken) -> CoreResult<Vec<Value>> {
        Err(CoreError::Cancelled)
    }

    fn raw(&self, path: &str, cancel: &CancellationToken) -> CoreResult<Result<Value, String>> {
        self.inner.raw(path, cancel)
    }
}

/// The courtesy record fails ordinarily while the cancel lands: the fake answers first,
/// then the token trips — the read must stop on the check it makes right after the reply.
struct RecordFailsThenTrips {
    inner: FakeKube,
    cancel: CancellationToken,
    tripped: AtomicBool,
}

impl Kube for RecordFailsThenTrips {
    fn server_version(&self, cancel: &CancellationToken) -> CoreResult<KubeVersion> {
        self.inner.server_version(cancel)
    }

    fn get(&self, q: &KubeGet<'_>, cancel: &CancellationToken) -> CoreResult<Option<Value>> {
        let answer = self.inner.get(q, cancel);
        if q.resource == "configmap" && !self.tripped.swap(true, AtomicOrdering::SeqCst) {
            self.cancel.cancel();
        }
        answer
    }

    fn list(&self, q: &KubeList<'_>, cancel: &CancellationToken) -> CoreResult<Vec<Value>> {
        self.inner.list(q, cancel)
    }

    fn raw(&self, path: &str, cancel: &CancellationToken) -> CoreResult<Result<Value, String>> {
        self.inner.raw(path, cancel)
    }
}
