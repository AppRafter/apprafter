// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The approved tray's pure view model (WI-893, ADR-73): the notifier's own
//! [`NotifierInfo`] in, a typed [`TrayView`] out — no KSNI, no UI, no IO, no
//! store, no inbox, no clock. Freshness is NOT a tray decision: the caller
//! supplies the authoritative fresh-target set (the owner's presentation
//! policy — overview §4.5, later slice's producer), membership alone admits
//! a count, and absence means unknown; the cycle's 30 s is a read-reuse
//! window (B23/B87), never a presentation TTL, so no TTL is invented here.
//! The explicit `now_ms` only rejects stamps that name no presentable
//! instant: an absent reading is never-checked and a future stamp is
//! rejected, whatever the set says. Pending approvals come only from
//! enabled targets that are both fresh by the set and known; an enabled
//! target without one is unknown with its reason, and a disabled target is
//! its own category — counted as "(N targets not checked)", never mixed
//! into the unknowns (B102). [`NotifierState::StoreRefused`] carries the
//! sanitized supplied reason and asserts no numeric count — only the
//! unknown indication (B34/B95); [`NotifierState::SettingsUnreadable`] says
//! exactly what to check and keeps no old count; [`NotifierState::Paused`]
//! explains the lock and the supplied `since`, formatted through the
//! accepted time bridge. [`NotifierState::SecondInstance`] has no view at
//! all, and a missing answer (the source `None`) is the explicit starting
//! unknown — never a fabricated zero. Words are the desktop's own; a
//! diagnostic reaches a tooltip only through the accepted redactor's
//! message head, and no report payload rides any field. The badge setting
//! clears the badge's marks only; every word keeps its truth, and no saved
//! setting is read or written.

use std::collections::BTreeSet;

use apprafter_core::UiError;
use apprafter_desktop_ipc::{NotifierInfo, NotifierState, TargetPulse};

use crate::notifier::redact::message_head;
use crate::notifier::time::utc_at;
use crate::PRODUCT_NAME;

/// The honest words before the notifier's first answer — never an invented
/// healthy state.
const STARTING: &str = "the notifier has not answered yet";

/// The refusal's own base words; the state's sanitized reason follows them.
const STORE_REFUSED: &str = "the target store refused the notifier";

/// The exact explanatory banner the unreadable settings keep (B34/B95).
const SETTINGS_UNREADABLE: &str =
    "the notifier's settings could not be read; check each target's Notifications";

/// The no-targets line.
const NO_TARGETS: &str = "no enabled target to check";

/// The badge's numeric half: an exact count of one to nine, or ten or more
/// as the `9+` ceiling. Zero never becomes a badge, and no count ever
/// renders as "0".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BadgeCount {
    /// An exact count, one to nine.
    Exact(u64),
    /// Ten or more pending: the badge's ceiling.
    Many,
}

impl BadgeCount {
    /// The total's badge: `None` for zero, exact to nine, `Many` above.
    fn from_total(total: u64) -> Option<Self> {
        match total {
            0 => None,
            1..=9 => Some(Self::Exact(total)),
            _ => Some(Self::Many),
        }
    }

    /// The count's own text: "1"–"9" or "9+".
    fn text(self) -> String {
        match self {
            Self::Exact(count) => count.to_string(),
            Self::Many => "9+".to_string(),
        }
    }
}

/// The icon's visual marks, typed: the approval count, the unknown marker
/// and the paused mark. `tray_badge = false` arrives as all three cleared;
/// the words carry the truth regardless. The paused mark shows alone — the
/// protected pause hides counts.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Badge {
    /// The pending-approval count: enabled targets the owner marks fresh
    /// with a known count.
    pub count: Option<BadgeCount>,
    /// At least one enabled target has no fresh known count.
    pub unknown: bool,
    /// The notifier is paused (`NotifierState::Paused` only).
    pub paused: bool,
}

impl Badge {
    /// The badge's rendered text: the count plus the unknown marker —
    /// "1?", "9+?", "?" — or `None` where nothing shows. Zero approvals
    /// with no unknown is no badge, never "0". The paused mark is the icon
    /// layer's concern, not text.
    pub fn text(&self) -> Option<String> {
        let mut text = self.count.map(BadgeCount::text).unwrap_or_default();
        if self.unknown {
            text.push('?');
        }
        (!text.is_empty()).then_some(text)
    }
}

/// The tray's whole view: what the icon shows and what its tooltip says.
/// Pure render-time output — nothing serializes, persists or sends here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrayView {
    /// The tooltip's title: the product's own name.
    pub title: String,
    /// The first status line, suitable as the B42 menu's header label: the
    /// state's own words, true even where the badge is cleared or capped,
    /// with unknown enabled targets and disabled targets kept distinct.
    pub status_line: String,
    /// The tooltip body: the state banner first (when any), then each
    /// unknown enabled target with its reason, then the disabled targets'
    /// not-checked count.
    pub tooltip_body: Vec<String>,
    /// The marks over the icon.
    pub badge: Badge,
}

/// Why one enabled target has no fresh known approval count.
enum Reason {
    /// No reading has ever arrived.
    NeverChecked,
    /// The owner's set does not mark the target fresh, or its stamp names
    /// a future instant — either way there is no presentable fresh reading.
    Stale,
    /// The engine's own stated reason, through the redactor's head.
    Stated(String),
}

impl Reason {
    fn words(&self) -> String {
        match self {
            Self::NeverChecked => "has not been checked yet".to_string(),
            Self::Stale => "the last check is out of date".to_string(),
            Self::Stated(head) if head.is_empty() => "the approval count is not known".to_string(),
            Self::Stated(head) => head.clone(),
        }
    }
}

/// One enabled target's tray reading: a fresh known count, or unknown.
enum Reading {
    Known(u32),
    Unknown(Reason),
}

/// One target's reading under the owner's authority: membership in the
/// fresh set admits a count; no membership, an absent stamp or a future
/// stamp is unknown — no TTL and no implicit default exists here.
fn reading(pulse: &TargetPulse, now_ms: u64, fresh: &BTreeSet<String>) -> Reading {
    match pulse.checked_at {
        None => Reading::Unknown(Reason::NeverChecked),
        Some(at) if at > now_ms => Reading::Unknown(Reason::Stale),
        Some(_) if !fresh.contains(&pulse.target) => Reading::Unknown(Reason::Stale),
        Some(_) => match pulse.approvals {
            Some(count) => Reading::Known(count),
            None => Reading::Unknown(Reason::Stated(message_head(
                pulse
                    .approvals_unknown_reason
                    .as_deref()
                    .unwrap_or_default(),
            ))),
        },
    }
}

/// The running state's one line: the true total — the badge's "9+" never
/// caps the words — then the unknown enabled targets, then the disabled
/// ones, each category its own words (B102).
fn running_line(known: u64, unknown: usize, off: usize) -> String {
    let count = |n: usize, word: &str| {
        format!(
            "{} {} {}",
            n,
            if n == 1 { "target" } else { "targets" },
            word
        )
    };
    let mut parts: Vec<String> = Vec::new();
    if known > 0 {
        parts.push(format!(
            "{} approval{} pending",
            known,
            if known == 1 { "" } else { "s" }
        ));
        if unknown > 0 {
            parts.push(count(unknown, "unknown"));
        }
    } else if unknown > 0 {
        parts.push(format!(
            "approvals unknown for {} {}",
            unknown,
            if unknown == 1 { "target" } else { "targets" }
        ));
    } else {
        parts.push("no pending approvals".to_string());
    }
    if off > 0 {
        parts.push(count(off, "not checked"));
    }
    parts.join(" · ")
}

/// The refusal's line: the base words and the supplied reason's sanitized
/// head — the actual reason, never a raw payload (B34/B95).
fn refused_line(reason: &UiError) -> String {
    let head = message_head(&reason.message);
    if head.is_empty() {
        STORE_REFUSED.to_string()
    } else {
        format!("{STORE_REFUSED}: {head}")
    }
}

/// The paused line: the lock it names and the supplied `since`, formatted
/// through the accepted time bridge — an undateable epoch stays explicit,
/// and no clock is read.
fn paused_line(since_ms: u64) -> String {
    match utc_at(since_ms) {
        Some(at) => format!(
            "AppRafter is locked; notifications are paused since {}",
            at.strftime("%Y-%m-%d %H:%M UTC")
        ),
        None => format!(
            "AppRafter is locked; notifications are paused since epoch {since_ms} ms (date unknown)"
        ),
    }
}

fn starting_view(tray_badge: bool) -> TrayView {
    TrayView {
        title: PRODUCT_NAME.to_string(),
        status_line: STARTING.to_string(),
        tooltip_body: vec![STARTING.to_string()],
        badge: Badge {
            unknown: tray_badge,
            ..Badge::default()
        },
    }
}

/// The tray's view over the notifier's last answer: `info` of `None` is the
/// explicit starting unknown, [`NotifierState::SecondInstance`] is no view
/// at all, `now_ms` is the caller's instant — no clock is read — and
/// `fresh` is the owner's authoritative fresh-target set, with no default.
/// No saved setting is read or written, and no lock is an input.
pub fn view(
    info: Option<&NotifierInfo>,
    tray_badge: bool,
    now_ms: u64,
    fresh: &BTreeSet<String>,
) -> Option<TrayView> {
    let Some(info) = info else {
        return Some(starting_view(tray_badge));
    };
    let paused = matches!(info.state, NotifierState::Paused { .. });
    let mut known = 0u64;
    let mut unchecked: Vec<(String, Reason)> = Vec::new();
    let mut off = 0usize;
    for pulse in &info.targets {
        if !pulse.enabled {
            off += 1;
            continue;
        }
        match reading(pulse, now_ms, fresh) {
            Reading::Known(count) => known = known.saturating_add(u64::from(count)),
            Reading::Unknown(reason) => unchecked.push((pulse.target.clone(), reason)),
        }
    }
    let mut body = Vec::new();
    let status = match &info.state {
        NotifierState::SecondInstance => return None,
        NotifierState::StoreRefused { reason } => {
            let line = refused_line(reason);
            body.push(line.clone());
            line
        }
        NotifierState::SettingsUnreadable => {
            body.push(SETTINGS_UNREADABLE.to_string());
            SETTINGS_UNREADABLE.to_string()
        }
        NotifierState::Paused { since } => paused_line(*since),
        NotifierState::NoTargets => NO_TARGETS.to_string(),
        NotifierState::Running => running_line(known, unchecked.len(), off),
    };
    for (target, reason) in &unchecked {
        body.push(format!("{target} · {}", reason.words()));
    }
    if off > 0 {
        body.push(format!(
            "({} {} not checked)",
            off,
            if off == 1 { "target" } else { "targets" },
        ));
    }
    let badge = if !tray_badge {
        Badge::default()
    } else if paused {
        Badge {
            paused: true,
            ..Badge::default()
        }
    } else {
        match &info.state {
            // A refused store asserts no count at all — the unknown
            // indication is the honest mark (B34/B95).
            NotifierState::StoreRefused { .. } => Badge {
                count: None,
                unknown: true,
                paused: false,
            },
            // Unreadable settings keep no old numeric count either.
            NotifierState::SettingsUnreadable => Badge {
                count: None,
                unknown: !unchecked.is_empty(),
                paused: false,
            },
            _ => Badge {
                count: BadgeCount::from_total(known),
                unknown: !unchecked.is_empty(),
                paused: false,
            },
        }
    };
    Some(TrayView {
        title: PRODUCT_NAME.to_string(),
        status_line: status,
        tooltip_body: body,
        badge,
    })
}
