// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The tray view model's own proofs (WI-893): the badge's rendering rules,
//! the owner's authoritative fresh set (never a tray-owned TTL), the two
//! distinct not-checked categories (B102), and every state's honest words
//! (B34/B95) — with the badge setting clearing marks only, never words.

use std::collections::BTreeSet;

use apprafter_core::status::Health;
use apprafter_core::UiError;
use apprafter_desktop_ipc::{NotifierInfo, NotifierState, TargetPulse};

use super::model::{view, Badge, BadgeCount};
use crate::PRODUCT_NAME;

const NOW: u64 = 1_770_000_000_000;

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

fn fresh(targets: &[&str]) -> BTreeSet<String> {
    targets.iter().map(|name| (*name).to_string()).collect()
}

fn info(state: NotifierState, targets: Vec<TargetPulse>) -> NotifierInfo {
    NotifierInfo { state, targets }
}

fn refused(message: &str) -> NotifierState {
    NotifierState::StoreRefused {
        reason: UiError {
            code: None,
            message: message.into(),
            help: None,
            causes: vec![],
            fields: Default::default(),
        },
    }
}

#[test]
fn one_known_beside_an_unknown_renders_1q() {
    let info = info(
        NotifierState::Running,
        vec![
            pulse("prod", Some(1), true, Some(NOW - 1_000)),
            pulse("dev", None, true, None),
        ],
    );
    let got = view(Some(&info), true, NOW, &fresh(&["prod"])).expect("a running view");
    assert_eq!(got.badge.text().as_deref(), Some("1?"));
    assert_eq!(
        got.badge,
        Badge {
            count: Some(BadgeCount::Exact(1)),
            unknown: true,
            paused: false
        }
    );
    assert_eq!(got.status_line, "1 approval pending · 1 target unknown");
    assert_eq!(got.tooltip_body, ["dev · has not been checked yet"]);
}

#[test]
fn ten_known_renders_9plus_and_ten_plus_unknown_renders_9plusq() {
    let names: Vec<String> = ('a'..='j').map(|name| name.to_string()).collect();
    let set = fresh(&names.iter().map(String::as_str).collect::<Vec<_>>());
    let ten: Vec<TargetPulse> = names
        .iter()
        .map(|name| pulse(name, Some(1), true, Some(NOW - 1_000)))
        .collect();
    let got = view(Some(&info(NotifierState::Running, ten)), true, NOW, &set).expect("a view");
    assert_eq!(got.badge.text().as_deref(), Some("9+"));
    assert_eq!(got.status_line, "10 approvals pending");
    let mut ten_plus_unknown = names
        .iter()
        .map(|name| pulse(name, Some(1), true, Some(NOW - 1_000)))
        .collect::<Vec<_>>();
    ten_plus_unknown.push(pulse("dev", None, true, None));
    let got = view(
        Some(&info(NotifierState::Running, ten_plus_unknown)),
        true,
        NOW,
        &set,
    )
    .expect("a view");
    assert_eq!(got.badge.text().as_deref(), Some("9+?"));
    assert_eq!(got.status_line, "10 approvals pending · 1 target unknown");
}

#[test]
fn a_zero_count_and_an_unknown_render_q_and_zero_never_renders_a_badge() {
    let all_zero = vec![pulse("prod", Some(0), true, Some(NOW - 1_000))];
    let got = view(
        Some(&info(NotifierState::Running, all_zero)),
        true,
        NOW,
        &fresh(&["prod"]),
    )
    .expect("a view");
    assert_eq!(got.badge.text(), None);
    assert_eq!(got.status_line, "no pending approvals");
    let zero_plus_unknown = vec![
        pulse("prod", Some(0), true, Some(NOW - 1_000)),
        pulse("dev", None, true, None),
    ];
    let got = view(
        Some(&info(NotifierState::Running, zero_plus_unknown)),
        true,
        NOW,
        &fresh(&["prod"]),
    )
    .expect("a view");
    assert_eq!(got.badge.text().as_deref(), Some("?"));
    assert_eq!(got.badge.count, None, "zero is never a numeric badge");
}

#[test]
fn a_disabled_target_is_its_own_not_checked_count_and_never_marks() {
    // B102's own example: enabled known 1, enabled unknown `lab`, disabled
    // `off` — "1?", the lab reason, and "(1 target not checked)" counting
    // the DISABLED target, distinct from the unknown-enabled one.
    let info = info(
        NotifierState::Running,
        vec![
            pulse("prod", Some(1), true, Some(NOW - 1_000)),
            pulse("lab", None, true, None),
            pulse("off", Some(5), false, Some(NOW - 1_000)),
        ],
    );
    let got = view(Some(&info), true, NOW, &fresh(&["prod", "off"])).expect("a view");
    assert_eq!(got.badge.text().as_deref(), Some("1?"));
    assert_eq!(
        got.badge.count,
        Some(BadgeCount::Exact(1)),
        "a disabled count is nothing"
    );
    assert_eq!(
        got.status_line,
        "1 approval pending · 1 target unknown · 1 target not checked"
    );
    assert_eq!(
        got.tooltip_body,
        ["lab · has not been checked yet", "(1 target not checked)"]
    );
}

#[test]
fn a_31s_and_61s_old_reading_stays_known_when_the_owner_marks_it_fresh() {
    let targets = vec![
        pulse("old31", Some(2), true, Some(NOW - 31_000)),
        pulse("old61", Some(3), true, Some(NOW - 61_000)),
        pulse("young", Some(4), true, Some(NOW - 1_000)),
    ];
    let got = view(
        Some(&info(NotifierState::Running, targets)),
        true,
        NOW,
        &fresh(&["old31", "old61", "young"]),
    )
    .expect("a view");
    assert_eq!(
        got.badge.count,
        Some(BadgeCount::Exact(9)),
        "age is the owner's call, not a TTL"
    );
    assert!(!got.badge.unknown);
    assert_eq!(got.status_line, "9 approvals pending");
}

#[test]
fn an_invalidated_recent_or_listed_future_reading_is_unknown() {
    let targets = vec![
        pulse("old31", Some(2), true, Some(NOW - 31_000)),
        pulse("old61", Some(3), true, Some(NOW - 61_000)),
        pulse("young", Some(4), true, Some(NOW - 1_000)),
    ];
    // The owner invalidates the freshest reading alone: it goes unknown,
    // the still-listed old ones stay known — membership decides, nothing
    // defaults to fresh.
    let got = view(
        Some(&info(NotifierState::Running, targets)),
        true,
        NOW,
        &fresh(&["old31", "old61"]),
    )
    .expect("a view");
    assert_eq!(got.badge.text().as_deref(), Some("5?"));
    assert!(got
        .tooltip_body
        .contains(&"young · the last check is out of date".to_string()));
    // A future stamp is rejected even when the owner lists the target.
    let backwards = vec![pulse("back", Some(7), true, Some(NOW + 1_000))];
    let got = view(
        Some(&info(NotifierState::Running, backwards)),
        true,
        NOW,
        &fresh(&["back"]),
    )
    .expect("a view");
    assert_eq!(got.badge.text().as_deref(), Some("?"));
    assert!(got
        .tooltip_body
        .contains(&"back · the last check is out of date".to_string()));
}

#[test]
fn a_fresh_unknown_reason_reaches_the_tooltip_only_through_the_redactor() {
    let mut stated = pulse("prod", None, true, Some(NOW - 1_000));
    stated.approvals_unknown_reason = Some("the plans could not be read".into());
    let got = view(
        Some(&info(NotifierState::Running, vec![stated])),
        true,
        NOW,
        &fresh(&["prod"]),
    )
    .expect("a view");
    assert_eq!(got.tooltip_body[0], "prod · the plans could not be read");
    assert_eq!(got.badge.text().as_deref(), Some("?"));
    // A credential-shaped diagnostic fails closed through the accepted
    // redactor — the secret never rides the tooltip in any form.
    let mut secret = pulse("vault", None, true, Some(NOW - 1_000));
    secret.approvals_unknown_reason = Some("password=hunter2 the plans could not be read".into());
    let got = view(
        Some(&info(NotifierState::Running, vec![secret])),
        true,
        NOW,
        &fresh(&["vault"]),
    )
    .expect("a view");
    let line = &got.tooltip_body[0];
    assert!(line.contains("vault"), "{line}");
    assert!(
        !line.contains("hunter2"),
        "no raw diagnostic rides the tooltip: {line}"
    );
}

#[test]
fn the_states_answer_honestly() {
    let none = BTreeSet::new();
    assert_eq!(
        view(
            Some(&info(NotifierState::SecondInstance, vec![])),
            true,
            NOW,
            &none
        ),
        None,
        "a second instance runs no tray"
    );
    let starting = view(None, true, NOW, &none).expect("the starting view");
    assert_eq!(starting.title, PRODUCT_NAME);
    assert_eq!(starting.status_line, "the notifier has not answered yet");
    assert_eq!(starting.tooltip_body, ["the notifier has not answered yet"]);
    assert_eq!(starting.badge.text().as_deref(), Some("?"));
    // B102: an all-disabled NoTargets still shows the correct not-checked
    // count.
    let got = view(
        Some(&info(
            NotifierState::NoTargets,
            vec![
                pulse("a", Some(2), false, Some(NOW - 1_000)),
                pulse("b", None, false, None),
            ],
        )),
        true,
        NOW,
        &none,
    )
    .expect("a view");
    assert_eq!(got.status_line, "no enabled target to check");
    assert_eq!(got.badge.text(), None);
    assert_eq!(got.tooltip_body, ["(2 targets not checked)"]);
}

#[test]
fn store_refused_carries_the_sanitized_reason_and_asserts_no_count() {
    let targets = vec![
        pulse("prod", Some(2), true, Some(NOW - 1_000)),
        pulse("dev", None, true, None),
    ];
    let got = view(
        Some(&info(refused("the vault refused the read"), targets)),
        true,
        NOW,
        &fresh(&["prod"]),
    )
    .expect("a view");
    assert_eq!(
        got.status_line,
        "the target store refused the notifier: the vault refused the read"
    );
    assert_eq!(
        got.tooltip_body[0], got.status_line,
        "the reason leads the body"
    );
    assert_eq!(
        got.badge,
        Badge {
            count: None,
            unknown: true,
            paused: false
        },
        "no optimistic numeric count; the unknown indication is the mark"
    );
    // The supplied reason rides sanitized: a credential-shaped message
    // fails closed, the secret never appears.
    let got = view(
        Some(&info(
            refused("password=hunter2 the store write was refused"),
            Vec::new(),
        )),
        true,
        NOW,
        &BTreeSet::new(),
    )
    .expect("a view");
    assert!(
        got.status_line
            .starts_with("the target store refused the notifier: "),
        "{got:?}"
    );
    assert!(
        !got.status_line.contains("hunter2"),
        "no raw reason rides the tray: {got:?}"
    );
    // An empty reason leaves the base words alone.
    let got = view(
        Some(&info(refused(""), Vec::new())),
        true,
        NOW,
        &BTreeSet::new(),
    )
    .expect("a view");
    assert_eq!(got.status_line, "the target store refused the notifier");
    // Even a wholly fresh-known picture asserts no count under a refusal.
    let known_only = vec![pulse("prod", Some(2), true, Some(NOW - 1_000))];
    let got = view(
        Some(&info(refused("the vault refused the read"), known_only)),
        true,
        NOW,
        &fresh(&["prod"]),
    )
    .expect("a view");
    assert_eq!(
        got.badge,
        Badge {
            count: None,
            unknown: true,
            paused: false
        }
    );
}

#[test]
fn settings_unreadable_says_what_to_check_and_keeps_no_old_count() {
    let targets = vec![pulse("prod", Some(4), true, Some(NOW - 1_000))];
    let got = view(
        Some(&info(NotifierState::SettingsUnreadable, targets)),
        true,
        NOW,
        &fresh(&["prod"]),
    )
    .expect("a view");
    assert_eq!(
        got.status_line,
        "the notifier's settings could not be read; check each target's Notifications"
    );
    assert_eq!(got.tooltip_body, [got.status_line.as_str()]);
    assert_eq!(got.badge.count, None, "no old numeric count");
    assert_eq!(got.badge.text(), None);
}

#[test]
fn a_protected_pause_hides_counts_and_names_its_lock_and_since() {
    let paused = info(
        NotifierState::Paused { since: NOW },
        vec![
            pulse("prod", Some(3), true, Some(NOW - 1_000)),
            pulse("dev", None, true, None),
            pulse("off", None, false, None),
        ],
    );
    let got = view(Some(&paused), true, NOW, &fresh(&["prod"])).expect("a view");
    assert_eq!(
        got.badge,
        Badge {
            count: None,
            unknown: false,
            paused: true
        }
    );
    assert_eq!(
        got.status_line,
        "AppRafter is locked; notifications are paused since 2026-02-02 02:40 UTC"
    );
    assert_eq!(
        got.tooltip_body,
        ["dev · has not been checked yet", "(1 target not checked)"],
        "the words keep their truth; only the counts hide"
    );
    // An undateable epoch stays explicit through the accepted time bridge.
    let got = view(
        Some(&info(NotifierState::Paused { since: u64::MAX }, Vec::new())),
        true,
        NOW,
        &BTreeSet::new(),
    )
    .expect("a view");
    assert_eq!(
        got.status_line,
        "AppRafter is locked; notifications are paused since epoch 18446744073709551615 ms (date unknown)"
    );
}

#[test]
fn the_badge_setting_clears_marks_only_and_never_the_words() {
    let paused = info(
        NotifierState::Paused { since: NOW },
        vec![
            pulse("prod", Some(3), true, Some(NOW - 1_000)),
            pulse("dev", None, true, None),
        ],
    );
    let with_badge = view(Some(&paused), true, NOW, &fresh(&["prod"])).expect("a view");
    let without = view(Some(&paused), false, NOW, &fresh(&["prod"])).expect("a view");
    assert_eq!(
        without.badge,
        Badge::default(),
        "count, unknown and paused mark all clear"
    );
    assert_eq!(without.status_line, with_badge.status_line);
    assert_eq!(without.tooltip_body, with_badge.tooltip_body);
    let running = info(
        NotifierState::Running,
        vec![pulse("prod", Some(4), true, Some(NOW - 1_000))],
    );
    let with_badge = view(Some(&running), true, NOW, &fresh(&["prod"])).expect("a view");
    let without = view(Some(&running), false, NOW, &fresh(&["prod"])).expect("a view");
    assert_eq!(with_badge.badge.text().as_deref(), Some("4"));
    assert_eq!(without.badge, Badge::default());
    assert_eq!(without.status_line, with_badge.status_line);
    assert_eq!(without.tooltip_body, with_badge.tooltip_body);
    let refused_info = info(
        refused("the vault refused the read"),
        vec![
            pulse("prod", Some(2), true, Some(NOW - 1_000)),
            pulse("dev", None, true, None),
        ],
    );
    let with_badge = view(Some(&refused_info), true, NOW, &fresh(&["prod"])).expect("a view");
    let without = view(Some(&refused_info), false, NOW, &fresh(&["prod"])).expect("a view");
    assert_eq!(with_badge.badge.text().as_deref(), Some("?"));
    assert_eq!(without.badge, Badge::default());
    assert_eq!(without.status_line, with_badge.status_line);
    assert_eq!(without.tooltip_body, with_badge.tooltip_body);
}

#[test]
fn a_huge_sum_stays_overflow_safe() {
    let huge = vec![
        pulse("a", Some(u32::MAX), true, Some(NOW - 1_000)),
        pulse("b", Some(u32::MAX), true, Some(NOW - 1_000)),
    ];
    let got = view(
        Some(&info(NotifierState::Running, huge)),
        true,
        NOW,
        &fresh(&["a", "b"]),
    )
    .expect("a view");
    assert_eq!(got.badge.count, Some(BadgeCount::Many));
    assert_eq!(got.badge.text().as_deref(), Some("9+"));
    assert_eq!(got.status_line, "8589934590 approvals pending");
}
