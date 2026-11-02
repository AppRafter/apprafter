// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! WI-715: the platform slice of the notifier's diff rules — platform conditions,
//! node disk pressure and Core's already-computed update candidate — pinned from
//! outside the crate against the app-owned module
//! `desktop/src-tauri/src/notifier/platform.rs` (supervisor-approved `#[path]`
//! harness, exactly like `notifier_pulse.rs` and `notifier_approvals.rs`).
//!
//! Every output fact here comes out of the actual Rust finite-state machine in
//! [`platform`]: the scripted [`StatusReport`] values below are declared inputs
//! (synthetic Core types, or the core's own pure fixture pipeline over a
//! `FakeKube` — nothing hand-builds a report on the pipeline paths), never
//! recorded answers. The tracker owns no clock, no reader, no locks and no
//! filters: it diffs only the [`Reading`] it is handed, and the emission instant
//! is exactly the caller's `found_at` — `0` and `u64::MAX` included, never a
//! reading's `checked_at` and never a condition timestamp.
//!
//! This slice is three frozen [`InboxKind`]s only — `platform`, `pressure`,
//! `update`. No backup kind (WI-716), no restart/mutant ownership (WI-711), no
//! redaction (WI-698), no persistence, no native surface and no full WI-697 or
//! WI-709 claim is made or tested here.

use std::collections::HashSet;

use apprafter_core::cluster::ClusterReach;
use apprafter_core::fixtures::report::{fixed_now, status as fixture_status, StatusCase};
use apprafter_core::platform::{
    BackupFacts, ConditionPolarity, ConditionView, PlatformStackView, Versions,
};
use apprafter_core::status::{Health, Section, StatusReport, StatusSummary, TargetHeader};
use apprafter_desktop_ipc::InboxKind;

#[path = "../../src-tauri/src/notifier/inputs.rs"]
pub mod inputs;
#[path = "../../src-tauri/src/notifier/platform.rs"]
pub mod platform;

use inputs::project_reading;
use platform::{Batch, ConditionFact, PlatformFact, PlatformTracker, UpdateFact};

/// A synthetic summary: Core's verdicts and counts as a read would carry them,
/// with the update candidate supplied exactly as Core's own summary computed it.
fn summary(upgrade_available: Option<&str>) -> StatusSummary {
    StatusSummary {
        health: Health::Ok,
        approvals: Some(0),
        problem_apps: Some(0),
        platform_version: Some("1.4.2".to_string()),
        upgrade_available: upgrade_available.map(str::to_string),
        node_disk_pressure: false,
    }
}

/// A synthetic target header: the name every tracker below is built for.
fn header() -> TargetHeader {
    TargetHeader {
        name: "syn-prod".to_string(),
        cluster_name: Some("syn-cluster".to_string()),
        tier: Some("tier-1".to_string()),
        provider: None,
    }
}

/// A report with nothing read yet: every section `NotChecked`, reached, so the
/// platform section is the only thing a test has to overwrite.
fn bare(upgrade_available: Option<&str>) -> StatusReport {
    StatusReport {
        target: header(),
        reach: ClusterReach::Reached,
        platform: Section::NotChecked,
        backups: None,
        apps: Section::NotChecked,
        plans: Section::NotChecked,
        summary: summary(upgrade_available),
    }
}

/// A stack view with the given conditions and an unpinned 1.4.2 installation:
/// versions ride along but only Core's summary candidate drives updates.
fn view(conditions: Vec<ConditionView>) -> PlatformStackView {
    PlatformStackView {
        versions: Versions {
            current: Some("1.4.2".to_string()),
            target: Some("1.4.2".to_string()),
            available: Some("1.4.2".to_string()),
            last_upstream_check: None,
        },
        conditions,
        backups: BackupFacts {
            enabled: false,
            operator_reports: true,
            last_prune: None,
        },
    }
}

/// One condition exactly as the operator wrote it: raw strings throughout, the
/// polarity exactly as Core's own view carried it (`None` is an unclassified
/// type), and the raw mark supplied opaque or absent.
fn condition(
    type_: &str,
    status: &str,
    polarity: Option<ConditionPolarity>,
    last_transition: Option<&str>,
) -> ConditionView {
    ConditionView {
        type_: type_.to_string(),
        status: status.to_string(),
        reason: "FixtureReason".to_string(),
        message: "the operator's own raw words".to_string(),
        polarity,
        not_current: false,
        last_transition: last_transition.map(str::to_string),
    }
}

/// The healthy pair the baselines reuse: `Ready` and `Synced` `True`, marked.
fn healthy_view() -> PlatformStackView {
    view(vec![
        condition(
            "Ready",
            "True",
            Some(ConditionPolarity::Positive),
            Some("2026-01-01T00:00:00Z"),
        ),
        condition(
            "Synced",
            "True",
            Some(ConditionPolarity::Positive),
            Some("2026-01-01T00:00:00Z"),
        ),
    ])
}

/// The report with its platform section read: `Read(Some(view))`, a known stack.
fn with_platform(report: StatusReport, stack: PlatformStackView) -> StatusReport {
    let mut report = report;
    report.platform = Section::Read { value: Some(stack) };
    report
}

/// A healthy 1.4.2 read with no upgrade: the standard first reading.
fn healthy_report() -> StatusReport {
    with_platform(bare(None), healthy_view())
}

/// The tracker's observation seam: the report projected at a fixed
/// `checked_at`, observed with the caller's `found_at`. The fixed, distinct
/// `checked_at` proves every emitted instant below is the caller's own.
fn observe(tracker: &mut PlatformTracker, report: &StatusReport, found_at: u64) -> Batch {
    tracker
        .observe(&project_reading(report, 1_000), found_at)
        .expect("the reading belongs to this tracker's target")
}

/// The condition facts of a batch, in batch order.
fn conditions(batch: &Batch) -> Vec<&ConditionFact> {
    batch
        .facts
        .iter()
        .filter_map(|fact| match fact {
            PlatformFact::Condition(condition) => Some(condition),
            PlatformFact::Update(_) => None,
        })
        .collect()
}

/// The update facts of a batch, in batch order.
fn updates(batch: &Batch) -> Vec<&UpdateFact> {
    batch
        .facts
        .iter()
        .filter_map(|fact| match fact {
            PlatformFact::Update(update) => Some(update),
            PlatformFact::Condition(_) => None,
        })
        .collect()
}

/// A tracker that has seen the healthy first reading: its baseline is set and
/// it emitted nothing doing so.
fn baselined_tracker() -> PlatformTracker {
    let mut tracker = PlatformTracker::new("syn-prod");
    let batch = observe(&mut tracker, &healthy_report(), 1);
    assert!(
        batch.facts.is_empty(),
        "the first comparable map baselines silently: {:?}",
        batch.facts
    );
    tracker
}

/// B30/B38: the first comparable whole condition map baselines with no event —
/// even an all-bad map — and repeating the identical reading stays silent: no
/// steady duplicates, no repeated failure occurrences.
#[test]
fn a_first_comparable_map_baselines_without_any_event_even_when_bad() {
    let mut tracker = PlatformTracker::new("syn-prod");
    let bad = with_platform(
        bare(Some("1.5.0")),
        view(vec![
            condition(
                "Ready",
                "False",
                Some(ConditionPolarity::Positive),
                Some("2026-01-02T00:00:00Z"),
            ),
            condition(
                "YankedVersion",
                "True",
                Some(ConditionPolarity::Negative),
                Some("2026-01-02T00:00:01Z"),
            ),
            condition(
                "NodeDiskPressure",
                "True",
                Some(ConditionPolarity::Negative),
                Some("2026-01-02T00:00:02Z"),
            ),
            condition(
                "MysteryCondition",
                "False",
                None,
                Some("2026-01-02T00:00:03Z"),
            ),
        ]),
    );
    let first = observe(&mut tracker, &bad, 2);
    assert!(
        first.facts.is_empty(),
        "a first known bad map is a baseline, not a burst: {:?}",
        first.facts
    );
    let second = observe(&mut tracker, &bad, 3);
    assert!(
        second.facts.is_empty(),
        "the identical second reading emits nothing: {:?}",
        second.facts
    );
}

/// The healthy first reading also baselines silently.
#[test]
fn a_healthy_first_reading_baselines_silently() {
    let _ = baselined_tracker();
}

/// B91/Core polarity: a `Negative` condition is bad *because* it is `True`
/// (never a blanket not-`True` rule): `YankedVersion=True` after a healthy
/// baseline is one Platform fact carrying the raw facts, and the same type
/// back at `False` is healthy — no event, no recovery kind.
#[test]
fn a_negative_true_condition_is_the_bad_one_and_its_false_is_healthy() {
    let mut tracker = baselined_tracker();
    let yanked = with_platform(
        bare(None),
        view(vec![
            condition(
                "Ready",
                "True",
                Some(ConditionPolarity::Positive),
                Some("2026-01-01T00:00:00Z"),
            ),
            condition(
                "YankedVersion",
                "True",
                Some(ConditionPolarity::Negative),
                Some("raw-yank-mark-1"),
            ),
        ]),
    );
    let batch = observe(&mut tracker, &yanked, 77);
    let facts = conditions(&batch);
    assert_eq!(facts.len(), 1, "one occurrence, one fact: {:?}", facts);
    let fact = facts[0];
    assert_eq!(fact.target, "syn-prod");
    assert_eq!(fact.kind, InboxKind::Platform);
    assert_eq!(fact.condition_type, "YankedVersion");
    assert_eq!(
        fact.last_transition, "raw-yank-mark-1",
        "the raw mark, verbatim"
    );
    assert_eq!(fact.status, "True");
    assert_eq!(fact.polarity, Some(ConditionPolarity::Negative));
    assert_eq!(fact.reason, "FixtureReason");
    assert_eq!(fact.message, "the operator's own raw words");
    assert!(!fact.not_current);
    assert_eq!(fact.found_at, 77);
    assert_ne!(
        fact.found_at, 1_000,
        "the caller's instant, never checked_at"
    );

    let healed = healthy_report();
    let batch = observe(&mut tracker, &healed, 78);
    assert!(
        batch.facts.is_empty(),
        "attention healing to healthy is state, never a recovery kind: {:?}",
        batch.facts
    );
}

/// B31: `NodeDiskPressure=True` is a Pressure fact — exactly one, and never a
/// generic Platform fact — while an unrelated attention condition beside it
/// keeps its own Platform fact.
#[test]
fn node_disk_pressure_true_is_one_pressure_fact_and_never_a_generic_one() {
    let mut tracker = baselined_tracker();
    let pressured = with_platform(
        bare(None),
        view(vec![
            condition(
                "Ready",
                "True",
                Some(ConditionPolarity::Positive),
                Some("2026-01-01T00:00:00Z"),
            ),
            condition(
                "Synced",
                "False",
                Some(ConditionPolarity::Positive),
                Some("raw-sync-mark"),
            ),
            condition(
                "NodeDiskPressure",
                "True",
                Some(ConditionPolarity::Negative),
                Some("raw-pressure-mark"),
            ),
        ]),
    );
    let batch = observe(&mut tracker, &pressured, 9);
    let facts = conditions(&batch);
    assert_eq!(
        facts.len(),
        2,
        "two attention types, two facts: {:?}",
        facts
    );
    let pressure = facts
        .iter()
        .find(|fact| fact.condition_type == "NodeDiskPressure")
        .expect("the pressure condition is facted");
    assert_eq!(pressure.kind, InboxKind::Pressure);
    assert_eq!(pressure.last_transition, "raw-pressure-mark");
    let generic = facts
        .iter()
        .find(|fact| fact.condition_type == "Synced")
        .expect("the unrelated attention is facted");
    assert_eq!(generic.kind, InboxKind::Platform);

    // Pressure gone (False is healthy for it, whatever a not-True rule would
    // say): the state updates, and nothing is emitted.
    let relieved = healthy_report();
    let batch = observe(&mut tracker, &relieved, 10);
    assert!(
        batch.facts.is_empty(),
        "pressure relief is not a recovery kind: {:?}",
        batch.facts
    );
}

/// Core polarity: a condition reported elsewhere is said there —
/// `BackupHealthy` and `MigrationPending` never become generic platform
/// events, and they need no mark to baseline.
#[test]
fn reported_elsewhere_conditions_are_ignored_from_generic_platform_events() {
    let mut tracker = baselined_tracker();
    let elsewhere = with_platform(
        bare(None),
        view(vec![
            condition(
                "Ready",
                "True",
                Some(ConditionPolarity::Positive),
                Some("2026-01-01T00:00:00Z"),
            ),
            condition(
                "BackupHealthy",
                "False",
                Some(ConditionPolarity::ReportedElsewhere),
                None,
            ),
            condition(
                "MigrationPending",
                "True",
                Some(ConditionPolarity::ReportedElsewhere),
                None,
            ),
        ]),
    );
    let batch = observe(&mut tracker, &elsewhere, 11);
    assert!(
        batch.facts.is_empty(),
        "reported-elsewhere rows are dedicated facts' business: {:?}",
        batch.facts
    );
}

/// Core polarity `None`: an unclassified condition is always shown, as an
/// honest Platform fact that carries the provided unclassified context and the
/// raw status — never an invented healthy or bad verdict.
#[test]
fn an_unclassified_condition_is_an_honest_platform_fact_with_its_own_polarity() {
    let mut tracker = baselined_tracker();
    let weird = with_platform(
        bare(None),
        view(vec![
            condition(
                "Ready",
                "True",
                Some(ConditionPolarity::Positive),
                Some("2026-01-01T00:00:00Z"),
            ),
            condition("WeirdThing", "False", None, Some("raw-weird-mark")),
        ]),
    );
    let batch = observe(&mut tracker, &weird, 12);
    let facts = conditions(&batch);
    assert_eq!(
        facts.len(),
        1,
        "one unclassified row, one fact: {:?}",
        facts
    );
    assert_eq!(facts[0].kind, InboxKind::Platform);
    assert_eq!(facts[0].condition_type, "WeirdThing");
    assert_eq!(facts[0].polarity, None, "unclassified, as Core said");
    assert_eq!(facts[0].status, "False", "the raw status, verbatim");
    assert_eq!(facts[0].last_transition, "raw-weird-mark");
    assert_eq!(facts[0].found_at, 12);
}

/// B91: update identity is the version. The first comparable candidate
/// baselines even when `Some`; the same candidate repeats nothing; a changed
/// candidate is exactly one Update fact; `Some` to `None` emits nothing and
/// commits the known absence, from which a new candidate still diffs.
#[test]
fn the_update_flow_baselines_first_then_diffs_on_change_only() {
    let mut tracker = PlatformTracker::new("syn-prod");

    let first = with_platform(bare(Some("1.4.9")), healthy_view());
    let batch = observe(&mut tracker, &first, 1);
    assert!(
        batch.facts.is_empty(),
        "a first known candidate baselines: {:?}",
        batch.facts
    );

    let same = with_platform(bare(Some("1.4.9")), healthy_view());
    assert!(
        observe(&mut tracker, &same, 2).facts.is_empty(),
        "the repeated candidate is no occurrence"
    );

    let gone = with_platform(bare(None), healthy_view());
    let batch = observe(&mut tracker, &gone, 3);
    assert!(
        updates(&batch).is_empty(),
        "`Some` to `None` emits nothing: {:?}",
        batch.facts
    );

    let back = with_platform(bare(Some("1.5.0")), healthy_view());
    let batch = observe(&mut tracker, &back, 4);
    let facts = updates(&batch);
    assert_eq!(
        facts.len(),
        1,
        "a changed candidate is one fact: {:?}",
        batch.facts
    );
    assert_eq!(facts[0].target, "syn-prod");
    assert_eq!(facts[0].candidate, "1.5.0");
    assert_eq!(facts[0].found_at, 4);

    let newer = with_platform(bare(Some("1.5.1")), healthy_view());
    let batch = observe(&mut tracker, &newer, 5);
    assert_eq!(updates(&batch).len(), 1, "a newer candidate diffs again");
    assert_eq!(updates(&batch)[0].candidate, "1.5.1");

    let again = with_platform(bare(Some("1.5.1")), healthy_view());
    assert!(
        observe(&mut tracker, &again, 6).facts.is_empty(),
        "the same candidate repeats nothing"
    );
}

/// An empty candidate string is a private uncomparable version: nothing is
/// invented, the prior candidate is retained, and an empty candidate never
/// baselines a fresh tracker.
#[test]
fn an_empty_candidate_is_uncomparable_and_never_baselines_or_invents() {
    let mut tracker = baselined_tracker();
    // An actual known candidate makes both an invented None and an unknown
    // reset observable, rather than using None as the supposed empty string.
    let known = with_platform(bare(Some("1.4.9")), healthy_view());
    assert_eq!(updates(&observe(&mut tracker, &known, 6)).len(), 1);
    let empty = with_platform(bare(Some("")), healthy_view());
    let batch = observe(&mut tracker, &empty, 7);
    assert!(
        batch.facts.is_empty(),
        "an empty candidate is not an id: {:?}",
        batch.facts
    );
    assert!(
        observe(&mut tracker, &known, 8).facts.is_empty(),
        "known value retained"
    );
    assert!(observe(&mut tracker, &empty, 9).facts.is_empty());
    let real = with_platform(bare(Some("1.5.0")), healthy_view());
    let batch = observe(&mut tracker, &real, 10);
    assert_eq!(
        updates(&batch).len(),
        1,
        "the invalid value never reset to Unknown"
    );
    assert_eq!(updates(&batch)[0].candidate, "1.5.0");

    // A fresh tracker: an empty candidate is not a baseline either.
    let mut fresh = PlatformTracker::new("syn-prod");
    let empty = with_platform(bare(Some("")), healthy_view());
    assert!(
        observe(&mut fresh, &empty, 9).facts.is_empty(),
        "an empty candidate emits nothing"
    );
    let real = with_platform(bare(Some("1.5.0")), healthy_view());
    let batch = observe(&mut fresh, &real, 10);
    assert!(
        batch.facts.is_empty(),
        "the empty candidate never baselined, so the first comparable one does: {:?}",
        batch.facts
    );
}

/// B30: `NotRead` and `NotChecked` are unknown classes — no facts, and the
/// last known condition and version states are retained, not dropped or
/// re-baselined. From a fresh tracker they leave both comparisons unknown, so
/// the first comparable reading later still baselines silently.
#[test]
fn unread_and_unchecked_platforms_retain_the_last_known_state() {
    let mut tracker = baselined_tracker();
    let yanked = |mark: &str| {
        with_platform(
            bare(None),
            view(vec![condition(
                "YankedVersion",
                "True",
                Some(ConditionPolarity::Negative),
                Some(mark),
            )]),
        )
    };
    let marked = observe(&mut tracker, &yanked("raw-mark-a"), 20);
    assert_eq!(conditions(&marked).len(), 1, "the bad condition is facted");

    let mut unread = healthy_report();
    unread.reach = ClusterReach::Unauthorized {
        error: apprafter_core::UiError {
            code: Some("synthetic::forbidden".to_string()),
            message: "SYNTHETIC DIAGNOSTIC MESSAGE".to_string(),
            help: None,
            causes: vec![],
            fields: Default::default(),
        },
    };
    unread.platform = Section::NotRead {
        error: apprafter_core::UiError {
            code: Some("synthetic::forbidden".to_string()),
            message: "SYNTHETIC DIAGNOSTIC MESSAGE".to_string(),
            help: None,
            causes: vec![],
            fields: Default::default(),
        },
    };
    let batch = observe(&mut tracker, &unread, 21);
    assert!(
        batch.facts.is_empty(),
        "a NotRead platform diffs nothing: {:?}",
        batch.facts
    );
    let unchecked = bare(None);
    let batch = observe(&mut tracker, &unchecked, 22);
    assert!(
        batch.facts.is_empty(),
        "a NotChecked platform diffs nothing: {:?}",
        batch.facts
    );

    // Both last known states survived: the same marked condition is no new
    // occurrence, and the known `None` candidate still diffs from `Some`.
    let batch = observe(&mut tracker, &yanked("raw-mark-a"), 23);
    assert!(
        conditions(&batch).is_empty(),
        "the retained mark makes the repeat quiet: {:?}",
        batch.facts
    );
    let upgraded = with_platform(
        bare(Some("1.5.0")),
        view(vec![condition(
            "YankedVersion",
            "True",
            Some(ConditionPolarity::Negative),
            Some("raw-mark-a"),
        )]),
    );
    let batch = observe(&mut tracker, &upgraded, 24);
    assert_eq!(
        updates(&batch).len(),
        1,
        "the version state survived the unknown classes"
    );
    assert!(
        conditions(&batch).is_empty(),
        "the unchanged condition stays quiet in the same observation: {:?}",
        batch.facts
    );

    // From scratch, an unknown class leaves the tracker unknown: the first
    // comparable map later baselines silently, even a bad one.
    let mut fresh = PlatformTracker::new("syn-prod");
    assert!(
        observe(&mut fresh, &unchecked, 25).facts.is_empty(),
        "the first NotChecked is not a baseline commitment"
    );
    let bad = with_platform(
        bare(Some("1.5.0")),
        view(vec![condition(
            "YankedVersion",
            "True",
            Some(ConditionPolarity::Negative),
            Some("raw-mark-a"),
        )]),
    );
    let batch = observe(&mut fresh, &bad, 26);
    assert!(
        batch.facts.is_empty(),
        "still the first comparable map: {:?}",
        batch.facts
    );
}

/// A healthy condition needs no mark to baseline: `Ready=True` with no
/// `lastTransitionTime` is comparable, healthy, and quiet.
#[test]
fn a_healthy_condition_without_a_last_transition_still_baselines() {
    let mut tracker = PlatformTracker::new("syn-prod");
    let markless = with_platform(
        bare(None),
        view(vec![condition(
            "Ready",
            "True",
            Some(ConditionPolarity::Positive),
            None,
        )]),
    );
    let batch = observe(&mut tracker, &markless, 1);
    assert!(
        batch.facts.is_empty(),
        "a healthy row needs no mark: {:?}",
        batch.facts
    );
    // And it still established a known baseline a later attention diffs from.
    let yanked = with_platform(
        bare(None),
        view(vec![
            condition("Ready", "True", Some(ConditionPolarity::Positive), None),
            condition(
                "YankedVersion",
                "True",
                Some(ConditionPolarity::Negative),
                Some("raw-mark-b"),
            ),
        ]),
    );
    let batch = observe(&mut tracker, &yanked, 2);
    assert_eq!(conditions(&batch).len(), 1, "the markless baseline diffed");
    assert_eq!(conditions(&batch)[0].condition_type, "YankedVersion");
}

/// An attention condition without a raw mark is a private uncomparable map:
/// no condition facts, the previous condition state is preserved — and the
/// independent version candidate still diffs in that very observation.
#[test]
fn an_attention_condition_without_a_mark_is_uncomparable_while_the_version_still_diffs() {
    let mut tracker = baselined_tracker();
    let unmarked = with_platform(
        bare(Some("1.5.0")),
        view(vec![
            condition(
                "Ready",
                "True",
                Some(ConditionPolarity::Positive),
                Some("2026-01-01T00:00:00Z"),
            ),
            condition(
                "YankedVersion",
                "True",
                Some(ConditionPolarity::Negative),
                None,
            ),
        ]),
    );
    let batch = observe(&mut tracker, &unmarked, 30);
    assert!(
        conditions(&batch).is_empty(),
        "an unmarked attention is uncomparable, never a guess: {:?}",
        batch.facts
    );
    assert_eq!(
        updates(&batch).len(),
        1,
        "condition validation does not block the independent candidate"
    );
    assert_eq!(updates(&batch)[0].candidate, "1.5.0");

    // The state was preserved whole: the same condition, now marked, diffs;
    // had the uncomparable observation committed, this would be silent.
    let marked = with_platform(
        bare(None),
        view(vec![condition(
            "YankedVersion",
            "True",
            Some(ConditionPolarity::Negative),
            Some("raw-mark-c"),
        )]),
    );
    let batch = observe(&mut tracker, &marked, 31);
    assert_eq!(conditions(&batch).len(), 1, "the retained state diffed");
    assert_eq!(conditions(&batch)[0].last_transition, "raw-mark-c");
}

/// An empty condition type is no stable key: the map is a private
/// uncomparable, no condition facts are emitted, the state is retained — and
/// the version candidate still diffs independently.
#[test]
fn an_empty_condition_type_is_uncomparable_while_the_version_still_diffs() {
    let mut tracker = baselined_tracker();
    let nameless = with_platform(
        bare(Some("1.5.1")),
        view(vec![condition(
            "",
            "True",
            Some(ConditionPolarity::Negative),
            Some("raw-mark"),
        )]),
    );
    let batch = observe(&mut tracker, &nameless, 32);
    assert!(
        conditions(&batch).is_empty(),
        "an empty type is no key: {:?}",
        batch.facts
    );
    assert_eq!(updates(&batch).len(), 1, "the candidate still diffs");
    assert_eq!(updates(&batch)[0].candidate, "1.5.1");

    let marked = with_platform(
        bare(None),
        view(vec![condition(
            "YankedVersion",
            "True",
            Some(ConditionPolarity::Negative),
            Some("raw-mark-d"),
        )]),
    );
    let batch = observe(&mut tracker, &marked, 33);
    assert_eq!(
        conditions(&batch).len(),
        1,
        "the state survived the bad key"
    );
    assert_eq!(conditions(&batch)[0].last_transition, "raw-mark-d");
}

/// A duplicated attention type is a private ambiguous map: no condition facts,
/// the previous state is preserved, and the version candidate still diffs.
#[test]
fn a_duplicated_attention_type_is_ambiguous_and_preserves_state() {
    let mut tracker = baselined_tracker();
    let duplicated = with_platform(
        bare(Some("1.5.2")),
        view(vec![
            condition(
                "YankedVersion",
                "True",
                Some(ConditionPolarity::Negative),
                Some("raw-mark-e1"),
            ),
            condition(
                "YankedVersion",
                "True",
                Some(ConditionPolarity::Negative),
                Some("raw-mark-e2"),
            ),
        ]),
    );
    let batch = observe(&mut tracker, &duplicated, 34);
    assert!(
        conditions(&batch).is_empty(),
        "two rows for one attention type are ambiguous, not a pick: {:?}",
        batch.facts
    );
    assert_eq!(updates(&batch).len(), 1, "the candidate still diffs");
    assert_eq!(updates(&batch)[0].candidate, "1.5.2");

    let single = with_platform(
        bare(None),
        view(vec![condition(
            "YankedVersion",
            "True",
            Some(ConditionPolarity::Negative),
            Some("raw-mark-e1"),
        )]),
    );
    let batch = observe(&mut tracker, &single, 35);
    assert_eq!(
        conditions(&batch).len(),
        1,
        "the state survived the ambiguity"
    );
    assert_eq!(conditions(&batch)[0].last_transition, "raw-mark-e1");
}

/// Conflicting duplicate types are ambiguous in either input order. A healthy
/// duplicate must not hide a bad row, nor make that bad row authoritative.
#[test]
fn mixed_healthy_attention_duplicates_are_order_independent_and_keep_state() {
    for bad_first in [true, false] {
        let mut tracker = baselined_tracker();
        let old = condition(
            "YankedVersion",
            "True",
            Some(ConditionPolarity::Negative),
            Some("retained-mark"),
        );
        let previous = with_platform(bare(None), view(vec![old.clone()]));
        assert_eq!(conditions(&observe(&mut tracker, &previous, 1)).len(), 1);
        let bad = condition(
            "YankedVersion",
            "True",
            Some(ConditionPolarity::Negative),
            Some("new-mark"),
        );
        let healthy = condition(
            "YankedVersion",
            "False",
            Some(ConditionPolarity::Negative),
            None,
        );
        let rows = if bad_first {
            vec![bad.clone(), healthy]
        } else {
            vec![healthy, bad.clone()]
        };
        let ambiguous = with_platform(bare(Some("1.5.0")), view(rows));
        let batch = observe(&mut tracker, &ambiguous, 2);
        assert!(
            conditions(&batch).is_empty(),
            "order {bad_first}: {:?}",
            batch.facts
        );
        assert_eq!(updates(&batch).len(), 1, "the version remains independent");
        let retained = with_platform(bare(Some("1.5.0")), view(vec![old]));
        assert!(observe(&mut tracker, &retained, 3).facts.is_empty());
        let changed = with_platform(bare(Some("1.5.0")), view(vec![bad]));
        assert_eq!(conditions(&observe(&mut tracker, &changed, 4)).len(), 1);
    }
}

/// Reason, message, `not_current` and ordering are not occurrence keys: the
/// same type with the same raw mark emits nothing however the operator words
/// change or the stack reorders.
#[test]
fn repeats_reorders_and_reason_or_message_or_not_current_flips_emit_nothing() {
    let mut tracker = baselined_tracker();
    let first = with_platform(
        bare(None),
        view(vec![
            condition(
                "Ready",
                "True",
                Some(ConditionPolarity::Positive),
                Some("2026-01-01T00:00:00Z"),
            ),
            condition(
                "YankedVersion",
                "True",
                Some(ConditionPolarity::Negative),
                Some("raw-mark-f"),
            ),
        ]),
    );
    let batch = observe(&mut tracker, &first, 40);
    assert_eq!(conditions(&batch).len(), 1, "the attention is facted once");

    // Reworded, flagged stale, reordered — the mark is the identity.
    let reworded = with_platform(
        bare(None),
        view(vec![
            condition(
                "Synced",
                "True",
                Some(ConditionPolarity::Positive),
                Some("2026-01-01T00:00:00Z"),
            ),
            ConditionView {
                type_: "YankedVersion".to_string(),
                status: "True".to_string(),
                reason: "AnotherReason".to_string(),
                message: "different operator words entirely".to_string(),
                polarity: Some(ConditionPolarity::Negative),
                not_current: true,
                last_transition: Some("raw-mark-f".to_string()),
            },
            condition(
                "Ready",
                "True",
                Some(ConditionPolarity::Positive),
                Some("2026-01-01T00:00:00Z"),
            ),
        ]),
    );
    let batch = observe(&mut tracker, &reworded, 41);
    assert!(
        batch.facts.is_empty(),
        "words, staleness and order are not occurrences: {:?}",
        batch.facts
    );
}

/// B91: the raw mark is the occurrence key — a changed mark is a new
/// occurrence, exactly once, and its repeat is quiet again.
#[test]
fn a_changed_last_transition_is_a_new_occurrence_exactly_once() {
    let mut tracker = baselined_tracker();
    let yanked = |mark: &str| {
        with_platform(
            bare(None),
            view(vec![condition(
                "YankedVersion",
                "True",
                Some(ConditionPolarity::Negative),
                Some(mark),
            )]),
        )
    };
    let batch = observe(&mut tracker, &yanked("raw-mark-g1"), 50);
    assert_eq!(conditions(&batch).len(), 1);
    assert_eq!(conditions(&batch)[0].last_transition, "raw-mark-g1");
    assert!(
        observe(&mut tracker, &yanked("raw-mark-g1"), 51)
            .facts
            .is_empty(),
        "the same mark repeats nothing"
    );
    let batch = observe(&mut tracker, &yanked("raw-mark-g2"), 52);
    assert_eq!(
        conditions(&batch).len(),
        1,
        "a changed mark is a new occurrence"
    );
    assert_eq!(conditions(&batch)[0].last_transition, "raw-mark-g2");
    assert_eq!(conditions(&batch)[0].found_at, 52);
}

/// An attention that clears updates the state without a recovery kind, and its
/// return with a valid mark is a fresh fact of the same frozen kind — no new
/// public kind is invented for the round trip.
#[test]
fn an_attention_that_clears_and_returns_emits_a_fresh_fact_not_a_new_kind() {
    let mut tracker = baselined_tracker();
    let yanked = |mark: Option<&str>| {
        let mut rows = vec![condition(
            "Ready",
            "True",
            Some(ConditionPolarity::Positive),
            Some("2026-01-01T00:00:00Z"),
        )];
        if let Some(mark) = mark {
            rows.push(condition(
                "YankedVersion",
                "True",
                Some(ConditionPolarity::Negative),
                Some(mark),
            ));
        }
        with_platform(bare(None), view(rows))
    };
    let batch = observe(&mut tracker, &yanked(Some("raw-mark-h")), 60);
    assert_eq!(conditions(&batch).len(), 1);
    assert_eq!(conditions(&batch)[0].kind, InboxKind::Platform);

    // Attention clears: state only.
    assert!(
        observe(&mut tracker, &yanked(None), 61).facts.is_empty(),
        "no recovery kind in this domain"
    );
    // It returns: a fresh occurrence of the same frozen kind.
    let batch = observe(&mut tracker, &yanked(Some("raw-mark-h")), 62);
    let facts = conditions(&batch);
    assert_eq!(
        facts.len(),
        1,
        "the return is a new occurrence: {:?}",
        batch.facts
    );
    assert_eq!(facts[0].kind, InboxKind::Platform, "no new public kind");
    assert_eq!(facts[0].last_transition, "raw-mark-h");
    assert_eq!(facts[0].found_at, 62);
}

/// B87: every provided reading diffs, regardless of freshness or source — a
/// cached, same-instant read still yields exactly the new condition and the
/// new version, each exactly once, with no reader, clock or skip in between.
#[test]
fn a_cached_fresh_reading_still_diffs_the_new_condition_and_version() {
    let mut tracker = baselined_tracker();
    let changed = with_platform(
        bare(Some("1.5.0")),
        view(vec![condition(
            "YankedVersion",
            "True",
            Some(ConditionPolarity::Negative),
            Some("raw-mark-i"),
        )]),
    );
    // Both observations claim the very same `checked_at` (1_000, in `observe`):
    // freshness would make a cache skip, and this tracker must not.
    let first = observe(&mut tracker, &changed, 70);
    assert_eq!(conditions(&first).len(), 1, "the new condition diffs");
    assert_eq!(updates(&first).len(), 1, "the new version diffs");
    let second = observe(&mut tracker, &changed, 71);
    assert!(
        second.facts.is_empty(),
        "the second pass over the same facts is quiet: {:?}",
        second.facts
    );
}

/// `Read(None)` is a *known* absent stack: it commits the known empty
/// condition map and the known `None` candidate — no removal or recovery
/// facts, no invented stack or version — and it is distinct from the unknown
/// classes, which commit nothing.
#[test]
fn read_none_is_a_known_absent_stack_not_an_unknown_one() {
    let mut tracker = baselined_tracker();
    let yanked = with_platform(
        bare(None),
        view(vec![condition(
            "YankedVersion",
            "True",
            Some(ConditionPolarity::Negative),
            Some("raw-mark-j"),
        )]),
    );
    assert_eq!(conditions(&observe(&mut tracker, &yanked, 80)).len(), 1);

    // The stack is gone, known-absent: no removal fact.
    let mut absent = bare(None);
    absent.platform = Section::Read { value: None };
    let batch = observe(&mut tracker, &absent, 81);
    assert!(
        batch.facts.is_empty(),
        "a known absent stack emits no removal: {:?}",
        batch.facts
    );

    // The known emptiness replaced the old map: a returning healthy stack
    // (all healthy rows) is quiet, and a returning attention still diffs.
    let batch = observe(&mut tracker, &healthy_report(), 82);
    assert!(
        batch.facts.is_empty(),
        "healthy rows off a known-empty map are quiet: {:?}",
        batch.facts
    );
    let batch = observe(&mut tracker, &yanked, 83);
    assert_eq!(
        conditions(&batch).len(),
        1,
        "the attention diffs again off the known-empty map"
    );
    assert_eq!(conditions(&batch)[0].last_transition, "raw-mark-j");

    // The known-absent candidate was `None`: a later candidate diffs from it.
    let mut absent = bare(None);
    absent.platform = Section::Read { value: None };
    observe(&mut tracker, &absent, 84);
    let upgraded = with_platform(bare(Some("1.5.0")), healthy_view());
    let batch = observe(&mut tracker, &upgraded, 85);
    assert_eq!(
        updates(&batch).len(),
        1,
        "Read(None) committed known None, not unknown"
    );
    assert_eq!(updates(&batch)[0].candidate, "1.5.0");

    // From a fresh tracker, Read(None) establishes without events — unlike a
    // first NotRead, which commits nothing and leaves the next map a baseline.
    let mut fresh = PlatformTracker::new("syn-prod");
    let batch = observe(&mut fresh, &absent, 86);
    assert!(
        batch.facts.is_empty(),
        "a first known-absent stack is a silent establishment: {:?}",
        batch.facts
    );
    let bad = with_platform(
        bare(Some("1.5.0")),
        view(vec![condition(
            "YankedVersion",
            "True",
            Some(ConditionPolarity::Negative),
            Some("raw-mark-k"),
        )]),
    );
    let batch = observe(&mut fresh, &bad, 87);
    assert_eq!(
        conditions(&batch).len(),
        1,
        "the known-empty map was committed, so the attention diffs"
    );
    assert_eq!(updates(&batch).len(), 1, "known None was committed too");

    let mut other = PlatformTracker::new("syn-prod");
    let mut unread = bare(None);
    unread.platform = Section::NotRead {
        error: apprafter_core::UiError {
            code: Some("synthetic::forbidden".to_string()),
            message: "SYNTHETIC DIAGNOSTIC MESSAGE".to_string(),
            help: None,
            causes: vec![],
            fields: Default::default(),
        },
    };
    observe(&mut other, &unread, 88);
    let batch = observe(&mut other, &bad, 89);
    assert!(
        batch.facts.is_empty(),
        "a NotRead committed nothing, so this is still the baseline: {:?}",
        batch.facts
    );
}

/// The tracker is per store + target: a reading for another target is a
/// `TargetMismatch` error that mutates nothing — the next correct reading
/// diffs exactly as if the mismatch never happened — and two trackers on two
/// targets never share state.
#[test]
fn a_target_mismatch_is_an_error_and_mutates_nothing_between_isolated_trackers() {
    let mut prod = PlatformTracker::new("syn-prod");
    let other_report = {
        let mut report = healthy_report();
        report.target = TargetHeader {
            name: "syn-staging".to_string(),
            cluster_name: None,
            tier: None,
            provider: None,
        };
        report
    };
    let error = prod
        .observe(&project_reading(&other_report, 1_000), 90)
        .expect_err("a foreign reading is a mismatch");
    assert_eq!(error.expected, "syn-prod");
    assert_eq!(error.actual, "syn-staging");

    // Nothing was mutated: the next correct reading is still the baseline.
    let batch = observe(&mut prod, &healthy_report(), 91);
    assert!(
        batch.facts.is_empty(),
        "the mismatch never touched the baseline: {:?}",
        batch.facts
    );
    let yanked = with_platform(
        bare(None),
        view(vec![condition(
            "YankedVersion",
            "True",
            Some(ConditionPolarity::Negative),
            Some("raw-mark-l"),
        )]),
    );
    assert_eq!(conditions(&observe(&mut prod, &yanked, 92)).len(), 1);

    // A staging tracker over the same-shaped readings stays independent: it
    // keeps its own baseline (so the healthy staging repeat is quiet), and a
    // prod-flavored reading is still foreign to it.
    let mut staging = PlatformTracker::new("syn-staging");
    let batch = observe(&mut staging, &other_report, 93);
    assert!(
        batch.facts.is_empty(),
        "staging baselines independently: {:?}",
        batch.facts
    );
    let batch = observe(&mut staging, &other_report, 94);
    assert!(
        batch.facts.is_empty(),
        "prod's yanked occurrence never leaked into staging: {:?}",
        batch.facts
    );
    let error = staging
        .observe(&project_reading(&yanked, 1_000), 95)
        .expect_err("a prod-flavored reading is still foreign to staging");
    assert_eq!(error.expected, "syn-staging");
    assert_eq!(error.actual, "syn-prod");
}

/// The emission instant is exactly the caller's `found_at` — `0` and
/// `u64::MAX` included — never the reading's `checked_at` and never a
/// condition timestamp.
#[test]
fn found_at_is_the_exact_caller_instant_even_the_extremes() {
    let mut tracker = baselined_tracker();
    let yanked = || {
        with_platform(
            bare(None),
            view(vec![condition(
                "YankedVersion",
                "True",
                Some(ConditionPolarity::Negative),
                Some("raw-mark-m"),
            )]),
        )
    };
    // Clear back to healthy so each observation is a fresh occurrence.
    for found_at in [0_u64, u64::MAX] {
        observe(&mut tracker, &healthy_report(), found_at);
        let batch = observe(&mut tracker, &yanked(), found_at);
        let facts = conditions(&batch);
        assert_eq!(facts.len(), 1, "one fact at {found_at}");
        assert_eq!(facts[0].found_at, found_at, "the exact caller instant");
        assert_ne!(facts[0].found_at, 1_000, "never the checked_at");
        // And the same mark repeats nothing at that instant.
        assert!(
            observe(&mut tracker, &yanked(), found_at).facts.is_empty(),
            "the repeated mark is quiet at {found_at}"
        );
    }
}

/// The three kinds this slice may ever emit are the frozen wire kinds, spelled
/// in Core's snake_case exactly as the inbox contract freezes them.
#[test]
fn the_facts_carry_the_frozen_three_kinds_only() {
    let mut tracker = PlatformTracker::new("syn-prod");
    let first = with_platform(
        bare(None),
        view(vec![condition(
            "Ready",
            "True",
            Some(ConditionPolarity::Positive),
            Some("2026-01-01T00:00:00Z"),
        )]),
    );
    observe(&mut tracker, &first, 1);

    let second = with_platform(
        bare(Some("1.5.0")),
        view(vec![
            condition(
                "NodeDiskPressure",
                "True",
                Some(ConditionPolarity::Negative),
                Some("raw-mark-n"),
            ),
            condition(
                "YankedVersion",
                "True",
                Some(ConditionPolarity::Negative),
                Some("raw-mark-o"),
            ),
        ]),
    );
    let batch = observe(&mut tracker, &second, 2);
    assert_eq!(
        batch.facts.len(),
        3,
        "two conditions and one update: {:?}",
        batch.facts
    );
    let mut kinds = HashSet::new();
    for fact in &batch.facts {
        let kind = match fact {
            PlatformFact::Condition(condition) => condition.kind,
            PlatformFact::Update(update) => update.kind,
        };
        kinds.insert(kind);
    }
    assert_eq!(
        kinds,
        HashSet::from([InboxKind::Platform, InboxKind::Pressure, InboxKind::Update]),
        "exactly the three frozen kinds"
    );
    let mut words = HashSet::new();
    for kind in kinds {
        words.insert(
            serde_json::to_value(kind)
                .expect("the frozen kind serializes")
                .to_string(),
        );
    }
    assert_eq!(
        words,
        HashSet::from([
            "\"platform\"".to_string(),
            "\"pressure\"".to_string(),
            "\"update\"".to_string(),
        ]),
        "the frozen snake_case wire words, exactly"
    );
}

/// The candidate is Core's own already-computed summary answer, carried
/// verbatim: the core's pure fixture pipeline (a `FakeKube` in memory) computes
/// `Some("1.5.0")` and the fact repeats it — no semver parsing, no dependency,
/// no re-derivation, even for contrived non-semver input.
#[test]
fn the_core_computed_candidate_is_carried_verbatim_without_any_semver() {
    let before = fixture_status(StatusCase::Healthy, fixed_now())
        .expect("the pure core fixture pipeline answers");
    let after = fixture_status(StatusCase::UpgradeAvailable, fixed_now())
        .expect("the pure core fixture pipeline answers");
    assert_eq!(
        after.summary.upgrade_available.as_deref(),
        Some("1.5.0"),
        "the pipeline really computed the candidate"
    );

    let mut tracker = PlatformTracker::new("fixture-prod");
    let batch = tracker
        .observe(&project_reading(&before, 1_000), 100)
        .expect("the fixture read belongs to fixture-prod");
    assert!(
        batch.facts.is_empty(),
        "the first comparable map baselines: {:?}",
        batch.facts
    );
    let batch = tracker
        .observe(&project_reading(&after, 1_000), 101)
        .expect("the fixture read belongs to fixture-prod");
    let facts = updates(&batch);
    assert_eq!(
        facts.len(),
        1,
        "the computed candidate diffs: {:?}",
        batch.facts
    );
    assert_eq!(facts[0].target, "fixture-prod");
    assert_eq!(facts[0].candidate, "1.5.0", "Core's answer, verbatim");
    assert_eq!(facts[0].found_at, 101);
    assert!(
        conditions(&batch).is_empty(),
        "the pipeline's unchanged conditions stay quiet: {:?}",
        batch.facts
    );

    // Contrived input, declared: a candidate no semver parser would accept is
    // still carried verbatim — the tracker never re-derives or parses.
    let mut weird = before.clone();
    weird.summary.upgrade_available = Some("v9-not-a-semver+build".to_string());
    let batch = observe(&mut tracker, &weird, 102);
    let facts = updates(&batch);
    assert_eq!(facts.len(), 1, "the changed candidate diffs");
    assert_eq!(
        facts[0].candidate, "v9-not-a-semver+build",
        "verbatim, unparsed"
    );
}

/// The tracker never mutates its source: the borrowed report is byte-equal
/// (`PartialEq`) after an observation, and every field the fact carries was a
/// copy, not a hand-out of state the tracker keeps.
#[test]
fn an_observation_leaves_the_source_report_untouched() {
    let mut tracker = baselined_tracker();
    let report = with_platform(
        bare(Some("1.5.0")),
        view(vec![condition(
            "YankedVersion",
            "True",
            Some(ConditionPolarity::Negative),
            Some("raw-mark-p"),
        )]),
    );
    let before = report.clone();
    let batch = observe(&mut tracker, &report, 110);
    assert_eq!(
        batch.facts.len(),
        2,
        "the condition and the version both diff"
    );
    assert_eq!(report, before, "the borrowed source is untouched");
    let fact = conditions(&batch)[0];
    assert_eq!(fact.message, "the operator's own raw words");
    // The state kept no message, reason or report: re-reading the same facts
    // with different words but the same mark stays quiet.
    let mut reworded = report.clone();
    reworded.platform = Section::Read {
        value: Some(view(vec![ConditionView {
            type_: "YankedVersion".to_string(),
            status: "True".to_string(),
            reason: "changed".to_string(),
            message: "completely different words".to_string(),
            polarity: Some(ConditionPolarity::Negative),
            not_current: true,
            last_transition: Some("raw-mark-p".to_string()),
        }])),
    };
    reworded.summary.upgrade_available = Some("1.5.0".to_string());
    let batch = observe(&mut tracker, &reworded, 111);
    assert!(
        batch.facts.is_empty(),
        "the state kept only the type and the mark: {:?}",
        batch.facts
    );
}
