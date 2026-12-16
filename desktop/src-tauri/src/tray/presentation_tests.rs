// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The presentation producer's composition proofs (WI-918): the accepted
//! pieces are the whole computation — `compose`'s output is exactly
//! [`model::view`]'s answer beside [`icon::render`]'s answer over the
//! caller's emblem — and the inputs' truth survives composition: the `9+`
//! ceiling beside the true word count, the partial `1?`, a target's name
//! with its own reason, the disabled targets' separate not-checked count,
//! the protected pause's mark alone, a files lock's preserved counts, the
//! carried Lock item, the starting view, a refusal as valid pure data, and
//! the second instance's honest absence. No view-model or raster rule is
//! re-proved here; every fixture asserts the composition itself.

use std::collections::BTreeSet;

use apprafter_core::status::Health;
use apprafter_core::UiError;
use apprafter_desktop_ipc::{NotifierInfo, NotifierState, TargetPulse};

use super::compose;
use crate::notifier::cycle::freshness::NotifierSnapshot;
use crate::tray::contract::{LockMenu, Presentation};
use crate::tray::icon::{self, BaseImage, SIZES};
use crate::tray::model::{self, Badge};

const NOW: u64 = 1_770_000_000_000;

/// A 2×2 emblem the caller owns: four distinct colours with full alpha, so
/// the nearest-neighbour scale carries real variation into every size.
static EMBLEM: [u8; 16] = [
    0xC0, 0x40, 0x20, 0xFF, 0x20, 0xC0, 0x40, 0xFF, //
    0x40, 0x20, 0xC0, 0xFF, 0x80, 0x80, 0x80, 0xFF,
];

fn base() -> BaseImage<'static> {
    BaseImage::new(2, 2, &EMBLEM).expect("the 2×2 emblem is valid")
}

fn pulse(
    target: &str,
    approvals: Option<u32>,
    enabled: bool,
    checked_at: Option<u64>,
    reason: Option<&str>,
) -> TargetPulse {
    TargetPulse {
        target: target.into(),
        health: if approvals.is_some() {
            Health::Ok
        } else {
            Health::Unknown
        },
        approvals,
        approvals_unknown_reason: reason.map(Into::into),
        reach: None,
        platform_version: None,
        checked_at,
        last_contact: None,
        next_check: None,
        enabled,
    }
}

fn fresh(targets: &[&str]) -> BTreeSet<String> {
    targets.iter().map(|name| (*name).to_string()).collect()
}

fn snapshot(
    state: NotifierState,
    targets: Vec<TargetPulse>,
    fresh: BTreeSet<String>,
) -> NotifierSnapshot {
    NotifierSnapshot {
        info: NotifierInfo { state, targets },
        fresh_targets: fresh,
    }
}

fn refusal(message: &str) -> UiError {
    UiError {
        code: None,
        message: message.into(),
        help: None,
        causes: vec![],
        fields: Default::default(),
    }
}

/// The composition's whole contract: the presentation's view is the
/// accepted model's answer for exactly these inputs, and its icons are the
/// accepted render of exactly that view's badge — every size, byte for
/// byte.
fn assert_accepted_composition(
    got: &Presentation,
    info: Option<&NotifierInfo>,
    tray_badge: bool,
    fresh: &BTreeSet<String>,
    base: &BaseImage<'_>,
) {
    let view = model::view(info, tray_badge, NOW, fresh).expect("the fixture has a view");
    assert_eq!(got.view(), &view, "the view is model::view's own answer");
    let expected = icon::render(base, &view.badge);
    assert_eq!(
        got.icons().iter().count(),
        SIZES.len(),
        "every size rendered"
    );
    for size in SIZES {
        let got = got.icons().at(size).expect("the size rendered");
        let want = expected.at(size).expect("the size rendered");
        assert_eq!(got.size(), want.size());
        assert_eq!(got.rgba(), want.rgba(), "size {size}: the accepted render");
    }
}

#[test]
fn ten_fresh_approvals_compose_the_9plus_ceiling_beside_the_true_words() {
    let names: Vec<String> = (0..10).map(|n| format!("prod{n}")).collect();
    let targets: Vec<TargetPulse> = names
        .iter()
        .map(|name| pulse(name, Some(1), true, Some(NOW - 1_000), None))
        .collect();
    let name_refs: Vec<&str> = names.iter().map(String::as_str).collect();
    let snapshot = snapshot(NotifierState::Running, targets, fresh(&name_refs));
    let got = compose(Some(&snapshot), true, NOW, LockMenu::Eligible, &base())
        .expect("a running answer has a view");
    assert_eq!(
        got.view().status_line,
        "10 approvals pending",
        "words stay true"
    );
    assert_eq!(
        got.view().badge.text().as_deref(),
        Some("9+"),
        "the badge caps"
    );
    assert_eq!(got.lock(), &LockMenu::Eligible);
    assert_accepted_composition(
        &got,
        Some(snapshot.info()),
        true,
        snapshot.fresh_targets(),
        &base(),
    );
}

#[test]
fn the_partial_1q_keeps_the_target_name_and_its_staleness_reason() {
    let snapshot = snapshot(
        NotifierState::Running,
        vec![
            pulse("prod", Some(1), true, Some(NOW - 1_000), None),
            // A present, past stamp the owner's set does not mark fresh:
            // unknown, with the reason the model gives it.
            pulse("dev", None, true, Some(NOW - 1_000), None),
        ],
        fresh(&["prod"]),
    );
    let got = compose(Some(&snapshot), true, NOW, LockMenu::Eligible, &base())
        .expect("a running answer has a view");
    assert_eq!(
        got.view().badge.text().as_deref(),
        Some("1?"),
        "the partial mark"
    );
    assert_eq!(
        got.view().status_line,
        "1 approval pending · 1 target unknown"
    );
    assert_eq!(
        got.view().tooltip_body,
        vec!["dev · the last check is out of date".to_string()],
        "the target's own name rides its reason; a running answer has no banner"
    );
    assert_accepted_composition(
        &got,
        Some(snapshot.info()),
        true,
        snapshot.fresh_targets(),
        &base(),
    );
}

#[test]
fn a_stated_reason_rides_the_head_and_disabled_targets_stay_their_own_count() {
    let snapshot = snapshot(
        NotifierState::Running,
        vec![
            pulse(
                "prod",
                None,
                true,
                Some(NOW - 1_000),
                Some("the cluster refused the count"),
            ),
            pulse("dev", Some(7), false, Some(NOW - 1_000), None),
            pulse("stage", Some(2), false, None, None),
        ],
        fresh(&["prod"]),
    );
    let got = compose(Some(&snapshot), true, NOW, LockMenu::Eligible, &base())
        .expect("a running answer has a view");
    assert_eq!(
        got.view().status_line,
        "approvals unknown for 1 target · 2 targets not checked",
        "the disabled stay their own category"
    );
    assert_eq!(
        got.view().tooltip_body,
        vec![
            "prod · the cluster refused the count".to_string(),
            "(2 targets not checked)".to_string(),
        ],
        "the stated reason reaches the body through the accepted head; the disabled stay their own count"
    );
    assert_eq!(got.view().badge.text().as_deref(), Some("?"));
    assert_accepted_composition(
        &got,
        Some(snapshot.info()),
        true,
        snapshot.fresh_targets(),
        &base(),
    );
}

#[test]
fn a_protected_pause_snapshot_renders_the_pause_mark_alone() {
    let snapshot = snapshot(
        NotifierState::Paused {
            since: NOW - 90_000,
        },
        vec![pulse("prod", Some(2), true, Some(NOW - 1_000), None)],
        fresh(&[]),
    );
    let got = compose(Some(&snapshot), true, NOW, LockMenu::Eligible, &base())
        .expect("a paused answer has a view");
    assert!(
        got.view()
            .status_line
            .starts_with("AppRafter is locked; notifications are paused since"),
        "the pause names its lock: {}",
        got.view().status_line
    );
    assert_eq!(
        got.view().badge,
        Badge {
            paused: true,
            ..Badge::default()
        },
        "the protected pause hides counts"
    );
    assert_accepted_composition(
        &got,
        Some(snapshot.info()),
        true,
        snapshot.fresh_targets(),
        &base(),
    );
}

#[test]
fn a_files_lock_preserves_the_supplied_counts_and_carries_the_menu_verbatim() {
    // A files-store lock preserves polling and counts: the snapshot's own
    // truth stays numeric, and the lock fact lives only in the Lock item
    // the caller supplies — the producer invents no lock policy.
    let snapshot = snapshot(
        NotifierState::Running,
        vec![pulse("prod", Some(3), true, Some(NOW - 1_000), None)],
        fresh(&["prod"]),
    );
    let lock = LockMenu::Ineligible {
        reason: "already locked".to_string(),
    };
    let got = compose(Some(&snapshot), true, NOW, lock.clone(), &base())
        .expect("a running answer has a view");
    assert_eq!(got.view().status_line, "3 approvals pending", "counts stay");
    assert_eq!(
        got.view().badge.text().as_deref(),
        Some("3"),
        "no pause mark"
    );
    assert_eq!(got.lock(), &lock, "the Lock item is carried verbatim");
    assert_accepted_composition(
        &got,
        Some(snapshot.info()),
        true,
        snapshot.fresh_targets(),
        &base(),
    );
}

#[test]
fn a_refusal_is_valid_pure_data_that_asserts_no_numeric_count() {
    let snapshot = snapshot(
        NotifierState::StoreRefused {
            reason: refusal("the store door is stuck"),
        },
        vec![pulse("prod", Some(5), true, Some(NOW - 1_000), None)],
        fresh(&[]),
    );
    let got = compose(Some(&snapshot), true, NOW, LockMenu::Eligible, &base())
        .expect("a refusal view is valid pure data (NOTE-2173)");
    assert_eq!(
        got.view().status_line,
        "the target store refused the notifier: the store door is stuck"
    );
    assert_eq!(
        got.view().badge.text().as_deref(),
        Some("?"),
        "a refusal asserts no numeric count (B34/B95)"
    );
    assert_accepted_composition(
        &got,
        Some(snapshot.info()),
        true,
        snapshot.fresh_targets(),
        &base(),
    );
}

#[test]
fn the_second_instance_has_no_presentation_at_all() {
    let snapshot = snapshot(NotifierState::SecondInstance, vec![], fresh(&[]));
    assert!(
        compose(Some(&snapshot), true, NOW, LockMenu::Eligible, &base()).is_none(),
        "the accepted model gives a second instance no view"
    );
}

#[test]
fn the_starting_answer_is_the_starting_view_with_its_own_mark() {
    let got = compose(None, true, NOW, LockMenu::Eligible, &base())
        .expect("the starting answer is a valid presentation");
    assert_eq!(
        got.view().status_line,
        "the notifier has not answered yet",
        "never an invented healthy state"
    );
    assert_eq!(got.view().badge.text().as_deref(), Some("?"));
    assert_accepted_composition(&got, None, true, &fresh(&[]), &base());
}

#[test]
fn the_badge_setting_clears_marks_only_and_the_words_keep_their_truth() {
    let names: Vec<String> = (0..10).map(|n| format!("prod{n}")).collect();
    let targets: Vec<TargetPulse> = names
        .iter()
        .map(|name| pulse(name, Some(1), true, Some(NOW - 1_000), None))
        .collect();
    let name_refs: Vec<&str> = names.iter().map(String::as_str).collect();
    let snapshot = snapshot(NotifierState::Running, targets, fresh(&name_refs));
    let got = compose(Some(&snapshot), false, NOW, LockMenu::Eligible, &base())
        .expect("a running answer has a view");
    assert_eq!(
        got.view().status_line,
        "10 approvals pending",
        "the words keep their truth"
    );
    assert_eq!(got.view().badge, Badge::default(), "the marks are cleared");
    assert_accepted_composition(
        &got,
        Some(snapshot.info()),
        false,
        snapshot.fresh_targets(),
        &base(),
    );
}
