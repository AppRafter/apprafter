// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! `platform`'s tests (D.5-c): the report's facts from the shapes the operator writes — the core's
//! fixtures at a fixed `now` (B76) — and the facts that moved here from the CLI with their tests
//! (B61). The read's tests follow (Task 3).

use chrono::{DateTime, Utc};
use serde_json::{json, Value};

use super::*;
use crate::fixtures::platform::{Stack, BEFORE_REPORTING, CURRENT, NEWER, OLDER};
use crate::fixtures::time::Ago;

/// The fixtures' moment (B76): a test never reads the clock.
fn now() -> DateTime<Utc> {
    DateTime::parse_from_rfc3339("2026-10-16T12:00:00Z")
        .expect("a test time")
        .with_timezone(&Utc)
}

/// The types the view marks not current, in the stack's order.
fn marked(stack: &Value) -> Vec<String> {
    view(stack)
        .conditions
        .into_iter()
        .filter(|c| c.not_current)
        .map(|c| c.type_)
        .collect()
}

#[test]
fn versions_and_settings_are_the_stacks_own() {
    let mut stack = Stack::healthy(now()).available(NEWER).json();
    stack["spec"]["pin"] = json!(CURRENT);
    stack["spec"]["autoUpgrade"] = json!(true);
    let d = detail(&stack);
    assert_eq!(
        d.view.versions,
        Versions {
            current: Some(CURRENT.into()),
            target: Some(CURRENT.into()),
            available: Some(NEWER.into()),
            last_upstream_check: Some(Ago::Hours(3).before(now())),
        }
    );
    assert_eq!(d.tier, Some(1));
    assert_eq!(d.channel.as_deref(), Some("stable"));
    assert_eq!(d.pin.as_deref(), Some(CURRENT));
    assert_eq!(d.auto_upgrade, Some(true));
}

#[test]
fn a_stack_without_status_has_no_versions_conditions_history_or_components() {
    let d = detail(&Stack::without_status(now()).json());
    assert_eq!(
        d.view.versions,
        Versions {
            current: None,
            target: None,
            available: None,
            last_upstream_check: None,
        }
    );
    assert!(d.view.conditions.is_empty());
    assert!(d.history.is_empty());
    assert_eq!(
        d.components,
        Components {
            versions_reported: false,
            rows: vec![],
        }
    );
    assert_eq!(d.tier, Some(1));
}

/// A type this build does not know has no polarity — a client always shows it — and every
/// condition keeps the operator's time.
#[test]
fn every_condition_carries_its_polarity_and_its_time() {
    let stack = Stack::healthy(now())
        .condition("SomethingNewShipped", "True", "New", "", Ago::Hours(3))
        .json();
    let conditions = view(&stack).conditions;
    let got: Vec<(&str, Option<ConditionPolarity>)> = conditions
        .iter()
        .map(|c| (c.type_.as_str(), c.polarity))
        .collect();
    assert_eq!(
        got,
        [
            ("Ready", Some(ConditionPolarity::Positive)),
            ("Synced", Some(ConditionPolarity::Positive)),
            (
                "UpgradeAvailable",
                Some(ConditionPolarity::ReportedElsewhere)
            ),
            ("SomethingNewShipped", None),
        ]
    );
    let stamp = Ago::Hours(3).before(now());
    assert_eq!(
        conditions[3].last_transition.as_deref(),
        Some(stamp.as_str())
    );
    assert!(conditions.iter().all(|c| !c.not_current));
}

/// B12: below 0.2.80 the running release's operator writes neither backup condition, below
/// 0.2.81 no `ReconcileStalled`; such rows were left by a newer one before a rollback.
#[test]
fn conditions_left_by_a_newer_operator_are_not_current() {
    let left = |current: &str| {
        Stack::healthy(now())
            .current(current)
            .backups_on()
            .condition(
                "BackupHealthy",
                "True",
                "BackupSucceeded",
                "ok",
                Ago::Days(3),
            )
            .condition("BackupRetention", "True", "Pruned", "kept 14", Ago::Days(3))
            .condition(
                "ReconcileStalled",
                "True",
                "ReconcileTimedOut",
                "abandoned",
                Ago::Hours(3),
            )
            .json()
    };
    let old = left(BEFORE_REPORTING);
    assert_eq!(
        marked(&old),
        ["BackupHealthy", "BackupRetention", "ReconcileStalled"]
    );
    assert!(!view(&old).backups.operator_reports);
    let new = left(CURRENT);
    assert!(marked(&new).is_empty(), "{:?}", marked(&new));
    assert!(view(&new).backups.operator_reports);
}

/// The release that first writes a condition reads it as current; a version that does not parse
/// proves nothing, and the condition is read.
#[test]
fn the_release_that_writes_a_condition_reads_it_as_current() {
    let at = |current: Value| {
        let mut stack = Stack::healthy(now())
            .backups_on()
            .condition(
                "BackupHealthy",
                "True",
                "BackupSucceeded",
                "ok",
                Ago::Days(3),
            )
            .condition(
                "ReconcileStalled",
                "True",
                "ReconcileTimedOut",
                "abandoned",
                Ago::Hours(3),
            )
            .json();
        stack["status"]["currentVersion"] = current;
        stack
    };
    assert_eq!(
        marked(&at(json!(BACKUP_CONDITIONS_SINCE))),
        ["ReconcileStalled"]
    );
    for current in [
        json!(RECONCILE_STALLED_SINCE),
        json!("v0.2.81"),
        json!("0.3.0"),
        json!("main"),
        json!(""),
        Value::Null,
    ] {
        assert!(marked(&at(current.clone())).is_empty(), "{current}");
    }
    assert_eq!(
        predates(&at(json!("v0.2.79")), BACKUP_CONDITIONS_SINCE),
        Some("v0.2.79")
    );
}

#[test]
fn backup_facts_are_the_stacks() {
    assert_eq!(
        view(&Stack::healthy(now()).json()).backups,
        BackupFacts {
            enabled: false,
            operator_reports: true,
            last_prune: None,
        }
    );
    let on = view(
        &Stack::healthy(now())
            .backups_on()
            .last_prune(Ago::Days(3))
            .json(),
    );
    assert_eq!(
        on.backups,
        BackupFacts {
            enabled: true,
            operator_reports: true,
            last_prune: Some(Ago::Days(3).before(now())),
        }
    );
}

/// F6: newest first by `appliedAt`; a missing or unparseable time sinks below every one that
/// parses, in the stack's order; the time stays as written.
#[test]
fn history_is_newest_first_and_unstamped_last() {
    let mut stack = Stack::healthy(now())
        .history(&[
            ("1.3.5", Some(Ago::Days(12)), "succeeded"),
            (CURRENT, Some(Ago::Days(3)), "succeeded"),
            ("1.3.2", None, "succeeded"),
            (OLDER, Some(Ago::Days(5)), "rolled-back"),
        ])
        .json();
    stack["status"]["versionHistory"]
        .as_array_mut()
        .expect("history")
        .push(json!({ "version": "0.0.0", "appliedAt": "garbage", "outcome": "failed" }));
    let history = detail(&stack).history;
    let order: Vec<&str> = history.iter().map(|e| e.version.as_str()).collect();
    assert_eq!(order, [CURRENT, OLDER, "1.3.5", "1.3.2", "0.0.0"]);
    assert_eq!(
        history[1],
        HistoryEntry {
            version: OLDER.into(),
            applied_at: Some(Ago::Days(5).before(now())),
            outcome: "rolled-back".into(),
        }
    );
    assert_eq!(history[3].applied_at, None);
    assert_eq!(history[4].applied_at.as_deref(), Some("garbage"));
}

/// B13: the union of the reported versions and the overrides, by name, each pin with its row.
#[test]
fn components_are_the_union_by_name_with_their_pins() {
    let stack = Stack::healthy(now())
        .components(
            &[("cert-manager", "1.16.2"), ("argocd", "7.7.7")],
            &[("cert-manager", "1.16.2"), ("traefik", "2.11.0")],
        )
        .json();
    let c = detail(&stack).components;
    assert!(c.versions_reported);
    assert_eq!(
        c.rows,
        vec![
            Component {
                name: "argocd".into(),
                version: Some("7.7.7".into()),
                frozen_at: None,
            },
            Component {
                name: "cert-manager".into(),
                version: Some("1.16.2".into()),
                frozen_at: Some("1.16.2".into()),
            },
            Component {
                name: "traefik".into(),
                version: None,
                frozen_at: Some("2.11.0".into()),
            },
        ]
    );
}

/// B13: frozen components are rows, but no reported version — and an empty or non-string
/// version, or an override with no pin, says nothing.
#[test]
fn frozen_components_alone_are_not_reported_versions() {
    let mut stack = Stack::healthy(now())
        .components(&[], &[("cert-manager", "1.16.2")])
        .json();
    stack["spec"]["overrides"]["cilium"] = json!({ "enabled": false });
    stack["status"]["componentVersions"] = json!({ "argocd": 7, "traefik": "" });
    let c = detail(&stack).components;
    assert!(!c.versions_reported, "{c:?}");
    let rows: Vec<(&str, Option<&str>, Option<&str>)> = c
        .rows
        .iter()
        .map(|r| {
            (
                r.name.as_str(),
                r.version.as_deref(),
                r.frozen_at.as_deref(),
            )
        })
        .collect();
    // Typed: every version below is `None`, which the comparison alone cannot infer.
    let want: [(&str, Option<&str>, Option<&str>); 4] = [
        ("argocd", None, None),
        ("cert-manager", None, Some("1.16.2")),
        ("cilium", None, None),
        ("traefik", None, None),
    ];
    assert_eq!(rows, want);
}

#[test]
fn cluster_defaults_are_read_or_none() {
    assert_eq!(
        detail(&Stack::healthy(now()).json()).defaults,
        ClusterDefaults::default()
    );
    let set = detail(
        &Stack::healthy(now())
            .autoscale("up-only")
            .default_environment("prod")
            .json(),
    )
    .defaults;
    assert_eq!(
        set,
        ClusterDefaults {
            autoscale: Some("up-only".into()),
            default_environment: Some("prod".into()),
        }
    );
}

#[test]
fn every_condition_type_the_operator_writes_is_classified() {
    // Completeness, DERIVED. The first version of this test carried a
    // hand-written list of six types taken from a grep, and asserted
    // that this build classified all six — which it did, because the
    // grep and the list were the same act. It could not see the two
    // types the grep had missed (`Ready`,
    // `UnauthorizedSourceModification`), so the roll-up shipped
    // reporting both of them as unhealthy on a healthy cluster and
    // this test stayed green through it.
    //
    // It now reads the operator's own declarations. The operator is a
    // separate cargo workspace, so this cannot be a compile-time
    // dependency — but it is the same repository, and the file below
    // is where every PlatformStack condition type is declared. Adding
    // a ninth there fails this test until somebody decides its
    // polarity here.
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../operator/operator-controllers/platform-stack/src/status.rs");
    let src = std::fs::read_to_string(&path).unwrap_or_else(|e| {
        panic!(
            "{}: the operator's condition declarations could not be read, so this \
             test would have judged nothing: {e}",
            path.display()
        )
    });
    let declared: Vec<String> = src
        .lines()
        .filter_map(|l| l.trim().strip_prefix("pub const COND_"))
        .filter_map(|l| l.split_once("= \""))
        .filter_map(|(_, rest)| rest.split_once('"'))
        .map(|(name, _)| name.to_string())
        .collect();
    // Non-vacuity: a rename of the `COND_` prefix, or a move of the
    // file, would otherwise leave this test asserting over an empty
    // list and reporting success.
    assert!(
        declared.len() >= 8,
        "only {declared:?} parsed out of {} — the declaration shape changed, and an \
         empty list would have passed",
        path.display()
    );
    for name in &declared {
        assert!(
            condition_polarity(name).is_some(),
            "`{name}` is declared by the platform-stack controller and this build \
             does not classify it, so `apprafter status` would report it as a problem \
             whatever its value"
        );
    }
}

/// `(platform version, operator version)` for every record in the
/// chart's `compatibility.cue`.
fn compatibility_records() -> Vec<(semver::Version, semver::Version)> {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../platform-stack/cue/compatibility.cue");
    let src = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let mut records: Vec<(semver::Version, semver::Version)> = Vec::new();
    let mut open: Option<semver::Version> = None;
    for line in src.lines() {
        if let Some(v) = line
            .strip_prefix("compatibility: \"")
            .and_then(|r| r.split_once("\": {"))
            .and_then(|(v, _)| semver::Version::parse(v).ok())
        {
            open = Some(v);
        } else if let Some(op) = line
            .strip_prefix("\toperatorVersion: \"")
            .and_then(|r| r.split_once('"'))
            .and_then(|(v, _)| semver::Version::parse(v.trim_start_matches('v')).ok())
        {
            if let Some(v) = open.take() {
                records.push((v, op));
            }
        }
    }
    assert!(
        records.len() > 100,
        "only {} records parsed out of {} — the record shape changed, and an empty list \
         would have passed",
        records.len(),
        path.display()
    );
    records
}

/// `since` names a release the chart's history records, and every
/// release before it runs an older operator — which is what makes "older
/// than this" mean "cannot have written it".
fn assert_every_older_release_runs_an_older_operator(since: &str, what: &str) {
    let records = compatibility_records();
    let since = semver::Version::parse(since).unwrap();
    let (_, first_op) = records
        .iter()
        .find(|(v, _)| *v == since)
        .unwrap_or_else(|| panic!("no compatibility record for {since}"));
    for (v, op) in records.iter().filter(|(v, _)| *v < since) {
        assert!(
            op < first_op,
            "platform {v} runs operator {op}, not older than the {first_op} that {since} \
             introduced {what} with"
        );
    }
}

/// [`BACKUP_CONDITIONS_SINCE`] names a release the chart's history
/// records, and every release before it runs an older operator — which
/// is what makes "older than this" mean "cannot have written them".
#[test]
fn the_first_release_that_reports_backups_is_recorded_and_every_older_one_runs_an_older_operator() {
    assert_every_older_release_runs_an_older_operator(
        BACKUP_CONDITIONS_SINCE,
        "the backup conditions",
    );
}

/// [`RECONCILE_STALLED_SINCE`], the same way: a release older than it
/// runs an operator that cannot have written `ReconcileStalled`.
#[test]
fn the_first_release_that_reports_stalls_is_recorded_and_every_older_one_runs_an_older_operator() {
    assert_every_older_release_runs_an_older_operator(RECONCILE_STALLED_SINCE, "ReconcileStalled");
}

// ---- the one read (B11, B60): FakeKube on every OS, a real access on Unix ----

use crate::error::CoreError;
use crate::kube::{kube_error_kind, FakeKube, FakeReply, KubeErrorKind};

/// kubectl's arguments for the one read, written out (F1): a table keyed on `STACK.args()`
/// would answer whatever `STACK` said.
fn stack_argv() -> Vec<String> {
    [
        "get",
        "platformstack",
        "default",
        "-n",
        "apprafter-system",
        "-o",
        "json",
    ]
    .map(String::from)
    .to_vec()
}

/// A cluster whose PlatformStack is `stack`.
fn cluster_with(stack: &Value) -> FakeKube {
    FakeKube::new().on(stack_argv(), FakeReply::Out(stack.to_string()))
}

/// A cluster whose PlatformStack read fails with `stderr`.
fn cluster_failing(stderr: &str) -> FakeKube {
    FakeKube::new().on(
        stack_argv(),
        FakeReply::Fail {
            exit: 1,
            stderr: stderr.to_string(),
        },
    )
}

const NOT_FOUND: &str =
    "Error from server (NotFound): platformstacks.apprafter.io \"default\" not found\n";
const REFUSED: &str = "The connection to the server 127.0.0.1:1 was refused - did you specify \
                       the right host or port?\n";

/// B11: one `get` when `status` already reports component versions, and the whole report from it.
#[test]
fn the_report_is_one_get_of_the_stack() {
    let stack = Stack::healthy(now())
        .available(NEWER)
        .components(&[("cilium", "1.17.1")], &[])
        .json();
    let kube = cluster_with(&stack);
    let report = read_with(&kube, &CancellationToken::new()).expect("the read");
    kube.assert_all_answered();
    assert_eq!(kube.calls(), vec![stack_argv()]);
    let stack = report.stack.expect("a PlatformStack");
    assert_eq!(stack.view.versions.current.as_deref(), Some(CURRENT));
    assert_eq!(stack.view.versions.available.as_deref(), Some(NEWER));
    assert_eq!(stack.tier, Some(1));
    assert!(stack.components.versions_reported);
}

/// B12: `status` reads the same one object and gets the part both commands share.
#[test]
fn status_reads_the_same_view_with_the_same_one_get() {
    let stack = Stack::healthy(now()).backups_on().json();
    let kube = cluster_with(&stack);
    let got = view_with(&kube, &CancellationToken::new())
        .expect("the read")
        .expect("a PlatformStack");
    assert_eq!(kube.calls(), vec![stack_argv()]);
    assert_eq!(got, detail(&stack).view);
    assert!(got.backups.enabled);
}

/// A cluster with no PlatformStack answered: `stack: None`, never an error (bootstrap not
/// finished; `autoscale show` and `env show` print their defaults, `platform status` its own
/// not-found line).
#[test]
fn no_stack_is_none_never_an_error() {
    let kube = cluster_failing(NOT_FOUND);
    let report = read_with(&kube, &CancellationToken::new()).expect("the read");
    assert_eq!(report, PlatformReport { stack: None });
    assert_eq!(
        view_with(&kube, &CancellationToken::new()).expect("the read"),
        None
    );
}

/// A failed read is kubectl's own error (B2), classified for the desktop (B70): never absence.
#[test]
fn a_refused_connection_is_kubectls_own_error() {
    let e = read_with(&cluster_failing(REFUSED), &CancellationToken::new()).expect_err("refused");
    assert_eq!(kube_error_kind(&e), Some(KubeErrorKind::Unreachable));
    match e {
        CoreError::Cli(cli_core::CliError::Kubectl { verb, resource, .. }) => {
            assert_eq!(verb, "get");
            assert_eq!(resource, "platformstack");
        }
        other => panic!("{other:?}"),
    }
}

/// B8 (4): a cluster that never answers is `unreachable` at our own deadline.
#[test]
fn a_silent_cluster_is_unreachable_at_our_deadline() {
    let kube = FakeKube::new().on(stack_argv(), FakeReply::Silent);
    match read_with(&kube, &CancellationToken::new()) {
        Err(CoreError::Kube {
            kind: KubeErrorKind::Unreachable,
            ..
        }) => {}
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_cancelled_read_asks_nothing() {
    let cancel = CancellationToken::new();
    cancel.cancel();
    let kube = cluster_with(&Stack::healthy(now()).json());
    assert!(matches!(
        read_with(&kube, &cancel),
        Err(CoreError::Cancelled)
    ));
    assert!(kube.calls().is_empty());
}

/// B60: the desktop's read opens one access (its kubeconfig copy in the runtime dir), reads
/// the stack through kubectl with the copy named, and removes the copy with the access.
#[cfg(unix)]
#[test]
fn read_opens_one_access_and_reads_the_stack() {
    use crate::context::PathSource;
    use cli_state::{State, StatePaths};

    let (dir, ctx) = crate::target::testkit::store(&["prod"], Some("prod"));
    let bin = dir.path().join("bin");
    std::fs::create_dir(&bin).unwrap();
    crate::kube::tests::fake_kubectl(
        &bin,
        concat!(
            "for a in \"$@\"; do printf '%s\\n' \"$a\"; done > \"${0%/*}/argv\"\n",
            "printf '%s' '{\"spec\":{\"channel\":\"beta\"},\"status\":{\"components\":[{\"name\":\"cilium\",\"version\":\"1.17.1\",\"ready\":true}]}}'",
        ),
    );
    let ctx = ctx.with_tool_search_path(bin.clone().into_os_string(), PathSource::Explicit);
    let server = json!({
        "server_id": 7,
        "server_name": "n",
        "kubeconfig_yaml": "apiVersion: v1\nkind: Config\n"
    });
    State {
        hetzner_cloud: Some(serde_json::from_value(server).unwrap()),
        ..Default::default()
    }
    .save(&StatePaths::for_active_target(&ctx.store(), "prod"))
    .unwrap();
    let target = TargetRef::named(&ctx, "prod").unwrap();

    let report = read(&ctx, &target, &CancellationToken::new()).expect("the read");

    let stack = report.stack.expect("stack");
    assert_eq!(stack.channel.as_deref(), Some("beta"));
    assert_eq!(
        stack.components.rows,
        vec![Component {
            name: "cilium".into(),
            version: Some("1.17.1".into()),
            frozen_at: None,
        }]
    );
    let argv = std::fs::read_to_string(bin.join("argv")).unwrap();
    let argv: Vec<&str> = argv.lines().collect();
    assert_eq!(argv[0], "--kubeconfig");
    assert_eq!(argv[argv.len() - 2], "--cache-dir");
    assert_eq!(argv[argv.len() - 9..argv.len() - 2], stack_argv());
    let copies = std::fs::read_dir(ctx.runtime_dir())
        .map(|d| {
            d.filter(|e| {
                e.as_ref()
                    .is_ok_and(|e| e.file_name().to_string_lossy().starts_with("kubeconfig-"))
            })
            .count()
        })
        .unwrap_or(0);
    assert_eq!(copies, 0, "the copy goes with the access");
}

#[test]
fn status_components_array_parses_and_merges_with_overrides_and_overrides_legacy() {
    let mut stack = Stack::healthy(now())
        .components(
            &[("cilium", "1.16.0"), ("legacy-only", "0.1.0")],
            &[("cilium", "1.17.1"), ("nats", "1.2.0")],
        )
        .json();
    stack["status"]["components"] = json!([
        { "name": "argocd", "version": "7.7.7", "ready": true },
        { "name": "cilium", "version": "1.17.1", "ready": true },
        { "name": "empty-ver", "version": "", "ready": false },
        { "name": "  ", "version": "1.0.0", "ready": true }
    ]);
    let c = detail(&stack).components;
    assert!(c.versions_reported);
    assert_eq!(
        c.rows,
        vec![
            Component {
                name: "argocd".into(),
                version: Some("7.7.7".into()),
                frozen_at: None,
            },
            Component {
                name: "cilium".into(),
                version: Some("1.17.1".into()),
                frozen_at: Some("1.17.1".into()),
            },
            Component {
                name: "empty-ver".into(),
                version: None,
                frozen_at: None,
            },
            Component {
                name: "legacy-only".into(),
                version: Some("0.1.0".into()),
                frozen_at: None,
            },
            Component {
                name: "nats".into(),
                version: None,
                frozen_at: Some("1.2.0".into()),
            },
        ]
    );
}

#[test]
fn read_falls_back_to_argocd_component_applications_when_status_reports_none() {
    let mut stack = Stack::healthy(now()).json();
    stack["spec"]["overrides"] = json!({
        "nats": { "enabled": true },
        "cilium": { "pin": "1.17.0" }
    });
    let apps = json!({
        "items": [
            {
                "metadata": { "name": "platform", "labels": { "apprafter.io/component": "platform" } },
                "spec": { "source": { "targetRevision": "0.2.80" } }
            },
            {
                "metadata": { "name": "cilium", "labels": { "apprafter.io/component": "cilium" } },
                "spec": { "source": { "targetRevision": "1.17.1" } }
            },
            {
                "metadata": { "name": "nats-app", "labels": { "apprafter.io/component": "nats" } },
                "spec": { "sources": [{ "targetRevision": "1.3.2" }] }
            },
            {
                "metadata": { "name": "cert-manager" },
                "spec": { "source": { "targetRevision": "v1.16.2" } }
            }
        ]
    });
    let kube =
        cluster_with(&stack).on_list(&COMPONENT_APPLICATIONS, FakeReply::Out(apps.to_string()));
    let report = read_with(&kube, &CancellationToken::new()).expect("the read");
    kube.assert_all_answered();
    assert_eq!(
        kube.calls(),
        vec![stack_argv(), COMPONENT_APPLICATIONS.args()]
    );
    let c = report.stack.expect("stack").components;
    assert!(c.versions_reported);
    assert_eq!(
        c.rows,
        vec![
            Component {
                name: "cert-manager".into(),
                version: Some("v1.16.2".into()),
                frozen_at: None,
            },
            Component {
                name: "cilium".into(),
                version: Some("1.17.1".into()),
                frozen_at: Some("1.17.0".into()),
            },
            Component {
                name: "nats".into(),
                version: Some("1.3.2".into()),
                frozen_at: None,
            },
        ]
    );
}

#[test]
fn read_degrades_gracefully_when_argocd_component_list_is_forbidden() {
    let mut stack = Stack::healthy(now()).json();
    stack["spec"]["overrides"] = json!({ "nats": { "enabled": true } });
    let kube = cluster_with(&stack).on_list(
        &COMPONENT_APPLICATIONS,
        FakeReply::Fail {
            exit: 1,
            stderr: "Error from server (Forbidden): applications.argoproj.io is forbidden\n".into(),
        },
    );
    let report = read_with(&kube, &CancellationToken::new()).expect("graceful fallback");
    kube.assert_all_answered();
    let c = report.stack.expect("stack").components;
    assert!(!c.versions_reported);
    assert_eq!(
        c.rows,
        vec![Component {
            name: "nats".into(),
            version: None,
            frozen_at: None,
        }]
    );
}

#[test]
fn read_propagates_cancel_from_argocd_component_fallback() {
    struct CancelOnList {
        stack: Value,
    }
    impl Kube for CancelOnList {
        fn server_version(&self, _: &CancellationToken) -> CoreResult<crate::kube::KubeVersion> {
            unimplemented!()
        }
        fn get(
            &self,
            _: &crate::kube::KubeGet<'_>,
            _: &CancellationToken,
        ) -> CoreResult<Option<Value>> {
            Ok(Some(self.stack.clone()))
        }
        fn list(
            &self,
            _: &crate::kube::KubeList<'_>,
            _: &CancellationToken,
        ) -> CoreResult<Vec<Value>> {
            Err(CoreError::Cancelled)
        }
        fn raw(&self, _: &str, _: &CancellationToken) -> CoreResult<Result<Value, String>> {
            unimplemented!()
        }
    }

    let kube = CancelOnList {
        stack: Stack::healthy(now()).json(),
    };
    let err = read_with(&kube, &CancellationToken::new()).expect_err("cancelled fallback");
    assert!(matches!(err, CoreError::Cancelled), "got {err:?}");
}

#[test]
fn read_defaults_makes_one_get_only() {
    let stack = Stack::healthy(now())
        .autoscale("up-only")
        .default_environment("prod")
        .json();
    let kube = cluster_with(&stack);
    let defaults = read_defaults_with(&kube, &CancellationToken::new()).expect("defaults");
    kube.assert_all_answered();
    assert_eq!(kube.calls(), vec![stack_argv()]);
    assert_eq!(
        defaults,
        ClusterDefaults {
            autoscale: Some("up-only".into()),
            default_environment: Some("prod".into()),
        }
    );
}
