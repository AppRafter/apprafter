// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The refresh presenter's cache proofs (WI-924): the accepted pieces
//! stay the whole computation — every recomposed presentation is exactly
//! [`presentation::compose`]'s answer — while the cache answers the
//! questions the scope names: the same semantic answer reuses the one
//! produced presentation, a changed menu or changed data recomposes with
//! the counts kept, a future stamp crosses into the presentable past on
//! the recomputed view alone (no new snapshot), a protected pause
//! consumes the empty fresh set and gives the counts back after, a
//! second instance clears the record so nothing stale is served across
//! the gap, and a refused emblem constructs nothing without suppressing
//! later valid output. No view-model or raster rule is re-proved here.

use std::collections::BTreeSet;
use std::sync::Arc;

use apprafter_core::status::Health;
use apprafter_desktop_ipc::{NotifierInfo, NotifierState, TargetPulse};

use super::{Emblem, RefreshPresenter};
use crate::notifier::cycle::freshness::NotifierSnapshot;
use crate::tray::contract::{LockMenu, Presentation};
use crate::tray::icon::{self, BaseImage, IconError, SIZES};
use crate::tray::model::{self, Badge};
use crate::tray::presentation;

const NOW: u64 = 1_770_000_000_000;

/// A 2×2 emblem the presenter owns: four distinct colours with full
/// alpha, so the nearest-neighbour scale carries real variation into
/// every size.
static EMBLEM: [u8; 16] = [
    0xC0, 0x40, 0x20, 0xFF, 0x20, 0xC0, 0x40, 0xFF, //
    0x40, 0x20, 0xC0, 0xFF, 0x80, 0x80, 0x80, 0xFF,
];

fn emblem() -> Emblem {
    Emblem::new(2, 2, EMBLEM.to_vec()).expect("the 2×2 emblem is valid")
}

fn base_image() -> BaseImage<'static> {
    BaseImage::new(2, 2, &EMBLEM).expect("the 2×2 emblem is valid")
}

fn pulse(
    target: &str,
    approvals: Option<u32>,
    enabled: bool,
    checked_at: Option<u64>,
) -> TargetPulse {
    TargetPulse {
        target: target.into(),
        health: if approvals.is_some() {
            Health::Ok
        } else {
            Health::Unknown
        },
        approvals,
        approvals_unknown_reason: None,
        reach: None,
        platform_version: None,
        checked_at,
        last_contact: None,
        next_check: None,
        enabled,
    }
}

fn running(targets: Vec<TargetPulse>, fresh: &[&str]) -> NotifierSnapshot {
    NotifierSnapshot {
        info: NotifierInfo {
            state: NotifierState::Running,
            targets,
        },
        fresh_targets: fresh.iter().map(|name| (*name).to_string()).collect(),
    }
}

fn state_snapshot(state: NotifierState, targets: Vec<TargetPulse>) -> NotifierSnapshot {
    NotifierSnapshot {
        info: NotifierInfo { state, targets },
        fresh_targets: Default::default(),
    }
}

/// The composition's whole contract: the presentation's view is the
/// accepted model's answer for exactly these inputs, and its icons are
/// the accepted render of exactly that view's badge — every size, byte
/// for byte.
/// The empty fresh set of the starting answer (no snapshot yet).
static NO_SNAPSHOT_FRESH: BTreeSet<String> = BTreeSet::new();

fn assert_accepted_composition(
    got: &Presentation,
    snapshot: Option<&NotifierSnapshot>,
    tray_badge: bool,
) {
    let (info, fresh) = match snapshot {
        Some(snapshot) => (Some(snapshot.info()), snapshot.fresh_targets()),
        None => (None, &NO_SNAPSHOT_FRESH),
    };
    let view = model::view(info, tray_badge, NOW, fresh).expect("the fixture has a view");
    assert_eq!(got.view(), &view, "the view is model::view's own answer");
    let expected = icon::render(&base_image(), &view.badge);
    assert_eq!(
        got.icons().iter().count(),
        SIZES.len(),
        "every size rendered"
    );
    for size in SIZES {
        assert_eq!(
            got.icons().at(size).expect("the size rendered").rgba(),
            expected.at(size).expect("the size rendered").rgba(),
            "size {size}: the accepted render"
        );
    }
}

#[test]
fn the_first_observation_composes_and_an_unchanged_semantic_answer_reuses_it() {
    let snapshot = running(
        vec![pulse("prod", Some(3), true, Some(NOW - 1_000))],
        &["prod"],
    );
    let mut tray = RefreshPresenter::new(emblem());
    let first = tray
        .observe(Some(&snapshot), true, NOW, LockMenu::Eligible)
        .expect("a running answer has a view");
    assert_eq!(first.view().status_line, "3 approvals pending");
    assert_eq!(first.lock(), &LockMenu::Eligible);
    assert_accepted_composition(&first, Some(&snapshot), true);
    let again = tray
        .observe(Some(&snapshot), true, NOW, LockMenu::Eligible)
        .expect("the same answer has the same view");
    assert_eq!(again.view(), first.view());
    assert_eq!(again.lock(), first.lock());
    assert!(
        Arc::ptr_eq(again.icons(), first.icons()),
        "unchanged semantics reuse the one produced presentation"
    );
}

#[test]
fn a_future_stamp_crosses_into_the_present_on_the_recomputed_view_alone() {
    // The snapshot's bytes never change across the three observations;
    // only the caller's instant moves — across a stamp that named the
    // future at first sight.
    let stamp = NOW + 5_000;
    let snapshot = running(vec![pulse("prod", Some(1), true, Some(stamp))], &["prod"]);
    let mut tray = RefreshPresenter::new(emblem());
    let before = tray
        .observe(Some(&snapshot), true, NOW, LockMenu::Eligible)
        .expect("a running answer has a view");
    assert_eq!(
        before.view().badge.text().as_deref(),
        Some("?"),
        "a future stamp is no fresh count at all"
    );
    assert_eq!(before.view().status_line, "approvals unknown for 1 target");
    let crossed = tray
        .observe(Some(&snapshot), true, stamp, LockMenu::Eligible)
        .expect("the crossed answer has a view");
    assert_eq!(
        crossed.view().badge.text().as_deref(),
        Some("1"),
        "the crossing is seen on the recomputed view, with no new snapshot"
    );
    assert_eq!(crossed.view().status_line, "1 approval pending");
    assert!(
        !Arc::ptr_eq(crossed.icons(), before.icons()),
        "a changed view recomposes"
    );
    let after = tray
        .observe(Some(&snapshot), true, stamp + 1_000, LockMenu::Eligible)
        .expect("the settled answer has a view");
    assert_eq!(after.view(), crossed.view());
    assert!(
        Arc::ptr_eq(after.icons(), crossed.icons()),
        "the same semantic answer is the cache hit"
    );
}

#[test]
fn a_changed_menu_recomposes_while_the_counts_stay() {
    let snapshot = running(
        vec![pulse("prod", Some(3), true, Some(NOW - 1_000))],
        &["prod"],
    );
    let mut tray = RefreshPresenter::new(emblem());
    let eligible = tray
        .observe(Some(&snapshot), true, NOW, LockMenu::Eligible)
        .expect("a running answer has a view");
    let locked = LockMenu::Ineligible {
        reason: "already locked".to_string(),
    };
    let files_lock = tray
        .observe(Some(&snapshot), true, NOW, locked.clone())
        .expect("a running answer has a view");
    assert_eq!(
        files_lock.view(),
        eligible.view(),
        "a files lock keeps the counts — the menu is the caller's fact"
    );
    assert_eq!(
        files_lock.lock(),
        &locked,
        "the Lock item is carried verbatim"
    );
    assert!(
        !Arc::ptr_eq(files_lock.icons(), eligible.icons()),
        "the menu rides the presentation: it recomposes"
    );
    let again = tray
        .observe(Some(&snapshot), true, NOW, locked)
        .expect("the same answer has the same menu");
    assert!(
        Arc::ptr_eq(again.icons(), files_lock.icons()),
        "the same semantic answer and menu is the cache hit"
    );
}

#[test]
fn a_protected_pause_consumes_the_empty_fresh_set_and_the_counts_return_after() {
    let mut tray = RefreshPresenter::new(emblem());
    let active = running(
        vec![pulse("prod", Some(2), true, Some(NOW - 1_000))],
        &["prod"],
    );
    let shown = tray
        .observe(Some(&active), true, NOW, LockMenu::Eligible)
        .expect("a running answer has a view");
    assert_eq!(shown.view().badge.text().as_deref(), Some("2"));
    // The authoritative pause arrives as its own snapshot: the fresh set
    // is empty — the presenter invents no pause policy of its own.
    let paused = state_snapshot(
        NotifierState::Paused {
            since: NOW - 90_000,
        },
        vec![pulse("prod", Some(2), true, Some(NOW - 1_000))],
    );
    let paused_view = tray
        .observe(Some(&paused), true, NOW, LockMenu::Eligible)
        .expect("a paused answer has a view");
    assert!(
        paused_view
            .view()
            .status_line
            .starts_with("AppRafter is locked; notifications are paused since"),
        "the pause names its lock: {}",
        paused_view.view().status_line
    );
    assert_eq!(
        paused_view.view().badge,
        Badge {
            paused: true,
            ..Badge::default()
        },
        "the protected pause hides the counts"
    );
    assert!(
        !Arc::ptr_eq(paused_view.icons(), shown.icons()),
        "the pause changed the data: it recomposes"
    );
    let resumed = tray
        .observe(Some(&active), true, NOW, LockMenu::Eligible)
        .expect("the lifted pause shows the counts again");
    assert_eq!(
        resumed.view(),
        shown.view(),
        "the counts return with the pause lifted"
    );
    assert_eq!(
        resumed.icons().at(16).expect("16 rendered").rgba(),
        shown.icons().at(16).expect("16 rendered").rgba(),
        "the same semantics render the same bytes"
    );
    assert!(
        !Arc::ptr_eq(resumed.icons(), paused_view.icons()),
        "the return recomposes over the cleared pause record"
    );
}

#[test]
fn a_second_instance_clears_the_record_and_no_stale_presentation_is_served() {
    let snapshot = running(
        vec![pulse("prod", Some(1), true, Some(NOW - 1_000))],
        &["prod"],
    );
    let second = state_snapshot(NotifierState::SecondInstance, vec![]);
    let mut tray = RefreshPresenter::new(emblem());
    let first = tray
        .observe(Some(&snapshot), true, NOW, LockMenu::Eligible)
        .expect("a running answer has a view");
    assert!(
        tray.observe(Some(&second), true, NOW, LockMenu::Eligible)
            .is_none(),
        "no view, no presentation"
    );
    let back = tray
        .observe(Some(&snapshot), true, NOW, LockMenu::Eligible)
        .expect("the answer returns with the record cleared");
    assert!(
        !Arc::ptr_eq(back.icons(), first.icons()),
        "the gap was honestly empty: the return recomposes instead of serving the old record"
    );
    assert_eq!(back.view(), first.view());
}

#[test]
fn the_ceiling_and_partial_words_survive_a_data_change_and_a_cache_hit() {
    let names: Vec<String> = (0..10).map(|n| format!("prod{n}")).collect();
    let mut targets: Vec<TargetPulse> = names
        .iter()
        .map(|name| pulse(name, Some(1), true, Some(NOW - 1_000)))
        .collect();
    targets.push(pulse("dev", None, true, Some(NOW - 1_000)));
    let name_refs: Vec<&str> = names.iter().map(String::as_str).collect();
    let partial = running(targets.clone(), &name_refs);
    let mut tray = RefreshPresenter::new(emblem());
    let before = tray
        .observe(Some(&partial), true, NOW, LockMenu::Eligible)
        .expect("a running answer has a view");
    assert_eq!(
        before.view().status_line,
        "10 approvals pending · 1 target unknown",
        "the words stay true beside the capped badge"
    );
    assert_eq!(
        before.view().badge.text().as_deref(),
        Some("9+?"),
        "the ceiling beside the partial mark"
    );
    assert!(
        before
            .view()
            .tooltip_body
            .contains(&"dev · the last check is out of date".to_string()),
        "the target's own name rides its reason"
    );
    // The owner's data changed: the fresh set now admits dev and dev now
    // carries a count — the presenter sees the changed semantic view and
    // recomposes.
    let mut admitted = targets;
    admitted
        .last_mut()
        .expect("dev is the last target")
        .approvals = Some(1);
    let mut all_names = name_refs.clone();
    all_names.push("dev");
    let complete = running(admitted, &all_names);
    let after = tray
        .observe(Some(&complete), true, NOW, LockMenu::Eligible)
        .expect("a running answer has a view");
    assert_eq!(after.view().status_line, "11 approvals pending");
    assert_eq!(
        after.view().badge.text().as_deref(),
        Some("9+"),
        "the partial mark is gone with its unknown"
    );
    assert!(
        !Arc::ptr_eq(after.icons(), before.icons()),
        "changed data recomposes"
    );
    let again = tray
        .observe(Some(&complete), true, NOW, LockMenu::Eligible)
        .expect("the same answer has the same view");
    assert_eq!(again.view(), after.view());
    assert!(
        Arc::ptr_eq(again.icons(), after.icons()),
        "identical semantics hit the one cache record"
    );
}

#[test]
fn an_invalid_emblem_constructs_nothing_and_later_valid_output_is_not_suppressed() {
    assert!(
        matches!(Emblem::new(0, 2, vec![0; 8]), Err(IconError::Empty)),
        "the accepted renderer's own refusal"
    );
    assert!(
        matches!(
            Emblem::new(2, 2, vec![0; 7]),
            Err(IconError::BufferLength {
                expected: 16,
                actual: 7
            })
        ),
        "the exact buffer-length refusal"
    );
    // The refused constructions cached nothing and produced nothing — a
    // later valid emblem observes fresh output on the first try.
    let mut tray = RefreshPresenter::new(emblem());
    let snapshot = running(
        vec![pulse("prod", Some(1), true, Some(NOW - 1_000))],
        &["prod"],
    );
    let got = tray
        .observe(Some(&snapshot), true, NOW, LockMenu::Eligible)
        .expect("a valid emblem observes on the first try");
    assert_accepted_composition(&got, Some(&snapshot), true);
}

#[test]
fn the_starting_answer_is_a_valid_presentation_the_cache_holds_honestly() {
    let mut tray = RefreshPresenter::new(emblem());
    let first = tray
        .observe(None, true, NOW, LockMenu::Eligible)
        .expect("the starting answer is a valid presentation");
    assert_eq!(
        first.view().status_line,
        "the notifier has not answered yet",
        "never an invented healthy state"
    );
    assert_accepted_composition(&first, None, true);
    let again = tray
        .observe(None, true, NOW, LockMenu::Eligible)
        .expect("...");
    assert!(
        Arc::ptr_eq(again.icons(), first.icons()),
        "the unchanged starting answer is the cache hit"
    );
    // And the accepted composition answers identically for these inputs.
    let accepted = presentation::compose(None, true, NOW, LockMenu::Eligible, &base_image())
        .expect("the starting answer composes");
    assert_eq!(accepted.view(), first.view());
}
