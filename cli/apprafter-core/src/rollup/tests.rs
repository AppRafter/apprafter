// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! D.5-d1: the roll-up's facts (B61, B62, B90) and its read on `FakeKube` (B60), on every OS.
//! The Argo CD join's tests moved here from `platform-cli`'s `commands/app_open.rs` with
//! their fixtures and assertions (B61).

use chrono::{DateTime, Utc};
use cli_core::CliError;
use serde_json::json;

use super::*;
use crate::fixtures;
use crate::fixtures::apps::{registration, App};
use crate::fixtures::time::Ago;
use crate::kube::{FakeKube, FakeReply, KubeGet, KubeVersion};

#[test]
fn apprafter_app_refs_is_empty_for_a_raw_yaml_app() {
    // An app registered with raw helm / kustomize content: Argo CD HAS
    // synced and `status.resources[]` is populated, but none of it is an
    // `apprafter.io` Application. Distinct from the not-yet-synced case
    // below, and the reason the group filter must not fall back to
    // matching on kind or name — a Deployment called `my-app` must not be
    // mistaken for the workload.
    //
    // `app open` turns this into its raw-YAML diagnostic and `app logs`
    // into its fall-back-to-the-Argo-name selector, so what is pinned here
    // is the input both of those branch on.
    let app = json!({
        "status": {
            "resources": [
                {"group": "apps", "kind": "Deployment", "name": "my-app", "version": "v1"},
                {"group": "", "kind": "Service", "name": "my-app", "version": "v1"}
            ]
        }
    });
    assert!(apprafter_app_refs(&app).is_empty());
}

#[test]
fn apprafter_app_refs_returns_every_application_with_its_namespace() {
    // Inverts the pre-2.27 test that pinned first-wins. Argo CD records a
    // per-entry namespace in status.resources[], which is NOT necessarily
    // spec.destination.namespace — a workload's own metadata.namespace
    // wins when it declares one.
    // The `argoproj.io` entry is the load-bearing one: an app-of-apps
    // child renders `kind: Application` into status.resources[] too, so
    // the filter must key on the GROUP, not the kind alone.
    let app = json!({
        "spec": {"destination": {"namespace": "fallback"}},
        "status": {"resources": [
            {"group": "", "kind": "Namespace", "name": "shop"},
            {"group": "apprafter.io", "kind": "Application", "name": "api", "namespace": "shop"},
            {"group": "argoproj.io", "kind": "Application", "name": "child", "namespace": "argocd"},
            {"group": "apprafter.io", "kind": "Application", "name": "web", "namespace": "shop"},
            {"group": "apprafter.io", "kind": "ServiceProvider", "name": "pg", "namespace": "shop"}
        ]}
    });
    let refs = apprafter_app_refs(&app);
    assert_eq!(
        refs.len(),
        2,
        "both apprafter.io Applications, and none of the Namespace, the \
         argoproj.io Application or the ServiceProvider"
    );
    assert_eq!(refs[0].name, "api");
    assert_eq!(refs[0].namespace.as_deref(), Some("shop"));
    assert_eq!(refs[1].name, "web");
}

#[test]
fn apprafter_app_refs_falls_back_to_the_destination_namespace() {
    // An entry without its own namespace takes the registration's
    // destination — the shape Argo writes before it has reconciled the
    // object's own metadata. An explicitly empty string is the same
    // "absent" case, not a namespace named "".
    let app = json!({
        "spec": {"destination": {"namespace": "fallback"}},
        "status": {"resources": [
            {"group": "apprafter.io", "kind": "Application", "name": "solo"},
            {"group": "apprafter.io", "kind": "Application", "name": "blank", "namespace": ""}
        ]}
    });
    let refs = apprafter_app_refs(&app);
    assert_eq!(refs.len(), 2);
    assert_eq!(refs[0].namespace.as_deref(), Some("fallback"));
    assert_eq!(
        refs[1].namespace.as_deref(),
        Some("fallback"),
        "an empty namespace string is absent, not a namespace named \"\""
    );
}

#[test]
fn apprafter_app_refs_reports_an_unknown_namespace_as_none() {
    // Neither the entry nor the registration names a namespace. The
    // workload is still reported — dropping it would silently lose a
    // workload, the bug class this whole function closes — but its
    // namespace is None, and a caller must refuse rather than hand
    // anything to `kubectl -n`. Both the absent and the empty
    // destination are unknown.
    for dest in [json!({}), json!({"destination": {"namespace": ""}})] {
        let app = json!({
            "spec": dest,
            "status": {"resources": [
                {"group": "apprafter.io", "kind": "Application", "name": "orphan"}
            ]}
        });
        let refs = apprafter_app_refs(&app);
        assert_eq!(refs.len(), 1, "the workload is reported, never dropped");
        assert_eq!(refs[0].name, "orphan");
        assert_eq!(
            refs[0].namespace, None,
            "unknown must not collapse to \"\" or to a default"
        );
    }
}

#[test]
fn apprafter_app_refs_is_empty_before_the_first_sync() {
    // status.resources is absent until Argo has synced once. Empty is the
    // honest answer; callers must not read it as "not registered".
    assert!(apprafter_app_refs(&json!({"metadata": {"name": "fresh"}})).is_empty());
}

/// d5-a2's fixtures' epoch: every time below is an explicit offset from it (B62, B76).
fn now() -> DateTime<Utc> {
    at("2026-10-16T12:00:00Z")
}

fn at(text: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(text)
        .expect("a test time")
        .with_timezone(&Utc)
}

/// An AppRafter Application `namespace/name` whose ledger holds `entries` of
/// `(reason, lastSeen)`, in that order.
fn with_ledger(namespace: &str, name: &str, entries: &[(&str, &str)]) -> Value {
    let rows: Vec<Value> = entries
        .iter()
        .map(|(reason, last_seen)| {
            json!({ "reason": reason, "message": "m", "firstSeen": "2026-10-16T08:00:00Z",
                    "lastSeen": last_seen, "count": 2 })
        })
        .collect();
    json!({ "metadata": { "namespace": namespace, "name": name },
            "status": { "recentProblems": rows } })
}

fn reasons(entries: Vec<LedgerProblem>) -> Vec<String> {
    entries.into_iter().map(|p| p.reason).collect()
}

/// B62: the horizon is the caller's `now` — an entry last seen exactly 24 h before it is
/// reported, one a second older is not, and an earlier `now` reports both.
#[test]
fn the_ledger_keeps_what_was_seen_within_the_horizon_at_the_callers_now() {
    let cr = with_ledger(
        "demo",
        "web",
        &[
            ("Edge", "2026-10-15T12:00:00Z"),
            ("Gone", "2026-10-15T11:59:59Z"),
        ],
    );
    assert_eq!(reasons(live_problems(&cr, now())), ["Edge"]);
    assert_eq!(
        reasons(live_problems(&cr, at("2026-10-16T11:59:59Z"))),
        ["Edge", "Gone"]
    );
    assert!(live_problems(&cr, at("2026-10-17T12:00:01Z")).is_empty());
}

/// An entry that cannot be dated is never shown — the opposite of the operator, which keeps
/// one — and a ledger that is absent or not a list says nothing.
#[test]
fn an_undateable_or_absent_ledger_entry_is_never_reported() {
    let cr = with_ledger(
        "demo",
        "web",
        &[("Garbage", "not-a-time"), ("Live", "2026-10-16T11:50:00Z")],
    );
    assert_eq!(reasons(live_problems(&cr, now())), ["Live"]);
    let unsighted = json!({ "status": { "recentProblems": [{ "reason": "NoTime" }] } });
    assert!(live_problems(&unsighted, now()).is_empty());
    for cr in [
        json!({}),
        json!({ "status": { "recentProblems": "not a list" } }),
    ] {
        assert!(live_problems(&cr, now()).is_empty(), "{cr}");
    }
}

/// Each entry carries what the operator wrote, with the CLI's fallbacks as codes: a missing
/// reason is `Problem`, a missing message empty, a missing count one sighting; a negative
/// count reads 0 (F7).
#[test]
fn a_ledger_entry_carries_what_the_cluster_wrote() {
    let cr = json!({ "status": { "recentProblems": [
        { "reason": "OOMKilled", "message": "killed", "firstSeen": "2026-10-16T11:00:00Z",
          "lastSeen": "2026-10-16T11:57:00Z", "count": 4 },
        { "lastSeen": "2026-10-16T11:58:00Z" },
        { "lastSeen": "2026-10-16T11:59:00Z", "count": -3 }
    ]}});
    let bare = |last_seen: &str, count: u32| LedgerProblem {
        reason: "Problem".to_string(),
        message: String::new(),
        first_seen: None,
        last_seen: last_seen.to_string(),
        count,
    };
    let full = LedgerProblem {
        reason: "OOMKilled".to_string(),
        message: "killed".to_string(),
        first_seen: Some("2026-10-16T11:00:00Z".to_string()),
        last_seen: "2026-10-16T11:57:00Z".to_string(),
        count: 4,
    };
    assert_eq!(
        live_problems(&cr, now()),
        [
            full,
            bare("2026-10-16T11:58:00Z", 1),
            bare("2026-10-16T11:59:00Z", 0)
        ]
    );
}

/// A hold is `Ready` not `True` (False or Unknown), whatever else the conditions say; its
/// fallbacks are the code `NotReady` and an empty message.
#[test]
fn a_hold_is_a_ready_condition_that_is_not_true() {
    let ready = |status: &str| {
        json!({ "status": { "conditions": [
            { "type": "Synced", "status": "False", "reason": "OutOfSync" },
            { "type": "Ready", "status": status, "reason": "EnvSecretMissing",
              "message": "secret shop/db not found",
              "lastTransitionTime": "2026-10-16T09:00:00Z" }
        ]}})
    };
    let hold = HeldReconcile {
        reason: "EnvSecretMissing".to_string(),
        message: "secret shop/db not found".to_string(),
        since: Some("2026-10-16T09:00:00Z".to_string()),
    };
    assert_eq!(held_reconcile(&ready("True")), None);
    assert_eq!(held_reconcile(&ready("False")), Some(hold.clone()));
    assert_eq!(held_reconcile(&ready("Unknown")), Some(hold));
    let bare = json!({ "status": { "conditions": [{ "type": "Ready", "status": "False" }] } });
    let unexplained = HeldReconcile {
        reason: "NotReady".to_string(),
        message: String::new(),
        since: None,
    };
    assert_eq!(held_reconcile(&bare), Some(unexplained));
    assert_eq!(
        held_reconcile(&json!({ "status": { "conditions": [] } })),
        None
    );
    assert_eq!(held_reconcile(&json!({})), None);
}

/// B90: a row is its AppRafter Application; the registration that claims it rides along,
/// with the name `app status` takes.
#[test]
fn a_row_is_keyed_by_its_application_and_named_by_its_registration() {
    let cr = App::ready(now(), "shop", "shop-prod")
        .problem("OOMKilled", "killed", Ago::Minutes(3), 4)
        .json();
    let argo = [registration("shop", Some("prod"), &[("shop", "shop-prod")])];
    let rows = problems(&[&cr], &argo, now());
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!(rows[0].namespace.as_deref(), Some("shop"));
    assert_eq!(rows[0].name.as_deref(), Some("shop-prod"));
    let shop = AppRegistration {
        application: Some("shop".to_string()),
        environment: Some("prod".to_string()),
    };
    assert_eq!(rows[0].registration, Some(shop));
    assert_eq!(rows[0].held, None);
    assert_eq!(rows[0].ledger_count, 1);
    assert_eq!(rows[0].newest.as_ref().map(|p| p.count), Some(4));
}

/// A row no registration claims is still a row — the ones most likely broken — with no
/// registration; and a workload whose namespace nobody names claims nothing, not even a CR
/// in the empty namespace (the key is never guessed).
#[test]
fn an_unclaimed_application_is_still_a_row_with_no_registration() {
    let cr = App::ready(now(), "lab", "scratch")
        .problem("OOMKilled", "killed", Ago::Minutes(7), 1)
        .json();
    assert_eq!(problems(&[&cr], &[], now())[0].registration, None);
    let mut nameless = cr;
    nameless["metadata"]["namespace"] = json!("");
    let unplaced = json!({
        "metadata": { "name": "lab", "labels": { "apprafter.io/application": "lab" } },
        "status": { "resources": [
            { "group": "apprafter.io", "kind": "Application", "name": "scratch" }
        ]}
    });
    assert_eq!(
        problems(&[&nameless], &[unplaced], now())[0].registration,
        None
    );
}

/// ADR 0062: every workload of a bundle resolves to the registration that deploys it.
#[test]
fn every_workload_of_a_bundle_is_claimed_by_its_registration() {
    let api = App::ready(now(), "shop", "api")
        .problem("ReconcileFailed", "x", Ago::Minutes(3), 1)
        .json();
    let worker = App::ready(now(), "shop", "worker")
        .problem("ClaimPruneFailed", "y", Ago::Minutes(3), 1)
        .json();
    let bundle = [registration(
        "shop",
        Some("prod"),
        &[("shop", "api"), ("shop", "worker")],
    )];
    let rows = problems(&[&api, &worker], &bundle, now());
    assert_eq!(rows.len(), 2, "{rows:?}");
    for row in &rows {
        let application = row
            .registration
            .as_ref()
            .and_then(|r| r.application.as_deref());
        assert_eq!(application, Some("shop"), "{row:?}");
    }
}

/// The freshest live entry carries the row — the latest `lastSeen`, the first of a tie in
/// ledger order — never the first listed, which is the one that started earliest; every
/// live entry is counted.
#[test]
fn the_newest_entry_is_the_latest_seen_not_the_first_listed() {
    let cr = with_ledger(
        "demo",
        "web",
        &[
            ("StoppedEarlier", "2026-10-16T09:10:00Z"),
            ("BurningNow", "2026-10-16T11:58:00Z"),
            ("TiedLater", "2026-10-16T11:58:00Z"),
        ],
    );
    let rows = problems(&[&cr], &[], now());
    assert_eq!(
        rows[0].newest.as_ref().map(|p| p.reason.as_str()),
        Some("BurningNow")
    );
    assert_eq!(rows[0].ledger_count, 3);
}

/// A hold and its ledger both reach the row: the CLI words the hold and counts the ledger;
/// the notifier may key on either (B91).
#[test]
fn a_hold_and_its_ledger_both_reach_the_row() {
    let cr = App::ready(now(), "blog", "blog")
        .held(
            "EnvSecretMissing",
            "secret blog/db not found",
            Ago::Hours(3),
        )
        .problem("ProbeFailed", "HTTP 503", Ago::Minutes(5), 2)
        .json();
    let rows = problems(&[&cr], &[], now());
    let hold = rows[0].held.as_ref().expect("held");
    assert_eq!(hold.reason, "EnvSecretMissing");
    assert_eq!(hold.since.as_deref(), Some("2026-10-16T09:00:00Z"));
    assert_eq!(
        rows[0].newest.as_ref().map(|p| p.reason.as_str()),
        Some("ProbeFailed")
    );
    assert_eq!(rows[0].ledger_count, 1);
}

/// A hold never ages out — an application stuck for twelve days is stuck now — while a
/// ledger whose last entry is past the horizon, and a healthy application, are no row.
#[test]
fn a_hold_never_ages_out_and_a_quiet_application_is_no_row() {
    let held = App::ready(now(), "atm", "api")
        .held("ResourceClaimPending", "paused", Ago::Days(12))
        .json();
    let quiet = with_ledger("demo", "old", &[("X", "2026-10-14T12:00:00Z")]);
    let healthy = App::ready(now(), "demo", "web").json();
    let rows = problems(&[&held, &quiet, &healthy], &[], now());
    let names: Vec<Option<&str>> = rows.iter().map(|r| r.name.as_deref()).collect();
    assert_eq!(names, [Some("api")]);
}

/// B61: the report keeps the list's order; the order a reader sees is the renderer's.
#[test]
fn rows_keep_the_order_of_the_list() {
    let old = with_ledger("demo", "old", &[("X", "2026-10-16T09:00:00Z")]);
    let fresh = with_ledger("demo", "fresh", &[("Y", "2026-10-16T11:59:00Z")]);
    let rows = problems(&[&old, &fresh], &[], now());
    let names: Vec<Option<&str>> = rows.iter().map(|r| r.name.as_deref()).collect();
    assert_eq!(names, [Some("old"), Some("fresh")]);
}

/// A registration with no `apprafter.io/application` label is named by itself, and an
/// empty environment label is no environment.
#[test]
fn a_registration_is_named_by_its_label_else_its_own_name_and_an_empty_environment_is_none() {
    let cr = with_ledger("demo", "web", &[("X", "2026-10-16T11:59:00Z")]);
    let unlabelled = json!({
        "metadata": { "name": "web-raw", "labels": { "apprafter.io/environment": "" } },
        "spec": { "destination": { "namespace": "demo" } },
        "status": { "resources": [
            { "group": "apprafter.io", "kind": "Application", "name": "web" }
        ]}
    });
    let expected = AppRegistration {
        application: Some("web-raw".to_string()),
        environment: None,
    };
    assert_eq!(
        problems(&[&cr], &[unlabelled], now())[0].registration,
        Some(expected)
    );
}

/// Only the pins the operator honours, each with its reference — a pin on its way out
/// included, as `apprafter status` lists it (F8).
#[test]
fn pinned_lists_each_honoured_pin_with_its_reference() {
    let items = [
        App::ready(now(), "demo", "web")
            .pinned("ghcr.io/acme/web@sha256:aaa")
            .json(),
        App::ready(now(), "demo", "api").json(),
        App::ready(now(), "other", "gone")
            .pinned("ghcr.io/acme/gone@sha256:bbb")
            .deleting()
            .json(),
    ];
    let pin = |namespace: &str, name: &str, reference: &str| PinnedApp {
        namespace: Some(namespace.to_string()),
        name: Some(name.to_string()),
        reference: reference.to_string(),
    };
    assert_eq!(
        pinned(&items),
        [
            pin("demo", "web", "ghcr.io/acme/web@sha256:aaa"),
            pin("other", "gone", "ghcr.io/acme/gone@sha256:bbb")
        ]
    );
}

/// The roll-up counts what is not on its way out and lists none of that as a problem, keeps
/// every pin, states the window in the core's hours, and says when the registrations were
/// not read (every row then named by its CR).
#[test]
fn the_roll_up_counts_what_is_not_on_its_way_out_and_says_when_naming_failed() {
    let apps = vec![
        App::ready(now(), "shop", "shop-prod")
            .problem("OOMKilled", "killed", Ago::Minutes(3), 1)
            .json(),
        App::ready(now(), "web", "web")
            .pinned("ghcr.io/acme/web@sha256:aaa")
            .json(),
        App::ready(now(), "old", "gone")
            .problem("ImagePullBackOff", "not found", Ago::Minutes(2), 1)
            .pinned("ghcr.io/acme/gone@sha256:bbb")
            .deleting()
            .json(),
    ];
    let argo = [registration("shop", Some("prod"), &[("shop", "shop-prod")])];
    let read = roll_up(&apps, Some(&argo[..]), now());
    assert_eq!(read.checked, 2);
    let names: Vec<Option<&str>> = read.problems.iter().map(|p| p.name.as_deref()).collect();
    assert_eq!(names, [Some("shop-prod")]);
    assert_eq!(
        read.pinned.len(),
        2,
        "a pin on its way out is listed, as status lists it"
    );
    assert!(!read.naming_failed);
    assert_eq!(read.window_hours, 24);
    let unnamed = roll_up(&apps, None, now());
    assert!(unnamed.naming_failed);
    assert_eq!(unnamed.problems[0].registration, None);
}

const FORBIDDEN_APPS: &str =
    "Error from server (Forbidden): applications.apprafter.io is forbidden";
const FORBIDDEN_REGISTRATIONS: &str =
    "Error from server (Forbidden): applications.argoproj.io is forbidden";

/// `apps` and `registrations`, as the cluster lists them.
fn cluster(apps: Vec<Value>, registrations: Vec<Value>) -> FakeKube {
    FakeKube::new()
        .on_list(
            &APPLICATIONS,
            FakeReply::Out(fixtures::list(apps).to_string()),
        )
        .on_list(
            &REGISTRATIONS,
            FakeReply::Out(fixtures::list(registrations).to_string()),
        )
}

/// A cluster whose lock lands while it answers (B84's shape, with no clock): the token
/// trips as the first list returns, so the second meets a cancelled read.
struct TripsAfterTheFirstList<'a> {
    kube: FakeKube,
    cancel: &'a CancellationToken,
}

impl Kube for TripsAfterTheFirstList<'_> {
    fn server_version(&self, cancel: &CancellationToken) -> CoreResult<KubeVersion> {
        self.kube.server_version(cancel)
    }

    fn get(&self, q: &KubeGet<'_>, cancel: &CancellationToken) -> CoreResult<Option<Value>> {
        self.kube.get(q, cancel)
    }

    fn list(&self, q: &KubeList<'_>, cancel: &CancellationToken) -> CoreResult<Vec<Value>> {
        let listed = self.kube.list(q, cancel);
        self.cancel.cancel();
        listed
    }

    fn raw(&self, path: &str, cancel: &CancellationToken) -> CoreResult<Result<Value, String>> {
        self.kube.raw(path, cancel)
    }
}

/// The read is `apprafter status`'s: the two argvs a2's goldens answer, in its order, then
/// the facts.
#[test]
fn the_read_lists_what_status_lists_in_its_order() {
    assert_eq!(
        APPLICATIONS.args(),
        [
            "get",
            "application.apprafter.io",
            "-l",
            "",
            "-A",
            "-o",
            "json"
        ]
    );
    assert_eq!(
        REGISTRATIONS.args(),
        [
            "get",
            "application.argoproj.io",
            "-l",
            "",
            "-n",
            "argocd",
            "-o",
            "json"
        ]
    );
    let apps = vec![
        App::ready(now(), "shop", "shop-prod")
            .problem("OOMKilled", "killed", Ago::Minutes(3), 4)
            .json(),
        App::ready(now(), "blog", "blog").json(),
    ];
    let shop = registration("shop", Some("prod"), &[("shop", "shop-prod")]);
    let kube = cluster(apps, vec![shop]);
    let read = read_with(&kube, now(), &CancellationToken::new()).expect("the roll-up");
    kube.assert_all_answered();
    assert_eq!(kube.calls(), [APPLICATIONS.args(), REGISTRATIONS.args()]);
    assert_eq!(read.checked, 2);
    assert_eq!(read.problems.len(), 1);
    let named = AppRegistration {
        application: Some("shop".to_string()),
        environment: Some("prod".to_string()),
    };
    assert_eq!(read.problems[0].registration, Some(named));
    assert!(!read.naming_failed);
}

/// The applications list refused: the section was not read — the read's error, in the
/// CLI's own words (B2), which `status` quotes — and the registrations were still asked, as
/// `status` asks them (a2's `status::unreachable` pins that sequence; F12).
#[test]
fn an_unreadable_application_list_is_the_reads_error_in_the_clis_words() {
    let refused = FakeReply::Fail {
        exit: 1,
        stderr: FORBIDDEN_APPS.to_string(),
    };
    let kube = cluster(vec![], vec![]).on_list(&APPLICATIONS, refused);
    let err = read_with(&kube, now(), &CancellationToken::new()).expect_err("not read");
    assert!(
        matches!(err, CoreError::Cli(CliError::Kubectl { .. })),
        "{err:?}"
    );
    assert_eq!(
        err.to_string(),
        format!("kubectl get application.apprafter.io -l  failed (exit Some(1)): {FORBIDDEN_APPS}")
    );
    assert_eq!(kube.calls(), [APPLICATIONS.args(), REGISTRATIONS.args()]);
}

/// The registrations refused: the problem facts were read — they live on the AppRafter CRs —
/// so the section stands, every row named by its CR, and it says why.
#[test]
fn unreadable_registrations_name_every_row_by_its_cr() {
    let apps = vec![App::ready(now(), "shop", "shop-prod")
        .problem("OOMKilled", "killed", Ago::Minutes(3), 1)
        .json()];
    let refused = FakeReply::Fail {
        exit: 1,
        stderr: FORBIDDEN_REGISTRATIONS.to_string(),
    };
    let kube = cluster(apps, vec![]).on_list(&REGISTRATIONS, refused);
    let read = read_with(&kube, now(), &CancellationToken::new()).expect("the applications");
    assert!(read.naming_failed);
    assert_eq!(read.problems.len(), 1);
    assert_eq!(read.problems[0].registration, None);
}

/// A cancel is `Cancelled` — before the read (nothing asked) and between its two lists
/// (never a section that reads as unnamed).
#[test]
fn a_cancelled_read_reads_nothing_and_a_cancel_between_the_lists_is_cancelled() {
    let cancel = CancellationToken::new();
    cancel.cancel();
    let kube = cluster(vec![], vec![]);
    assert!(matches!(
        read_with(&kube, now(), &cancel),
        Err(CoreError::Cancelled)
    ));
    assert!(kube.calls().is_empty());

    let cancel = CancellationToken::new();
    let tripping = TripsAfterTheFirstList {
        kube: cluster(vec![], vec![]),
        cancel: &cancel,
    };
    let read = read_with(&tripping, now(), &cancel);
    assert!(matches!(read, Err(CoreError::Cancelled)), "{read:?}");
    assert_eq!(tripping.kube.calls(), [APPLICATIONS.args()]);
}
