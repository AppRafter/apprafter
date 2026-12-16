// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The control protocol both ends of the fixture speak: the parent test and the
//! env-cleared `ksni_bus_probe` child run this same compiled code, so the presets
//! they exchange by name build the exact same presentations on both sides and the
//! parent computes its expected words locally from the same accepted producers.

use std::time::Duration;

use apprafter_desktop::tray::contract::LockMenu;

/// Set only in the child processes these tests start: the probe refuses to run
/// without it, and the parent seals the environment down to exactly this set.
pub const PROBE_ENV: &str = "APPRAFTER_TEST_KSNI_BUS_PROBE";

/// Every control-socket step is bounded: a missing reply is a failure, never a wait.
pub const HANDSHAKE_BOUND: Duration = Duration::from_secs(10);
/// Longer than any child of a passing case takes, a dead watcher included.
pub const PATIENCE: Duration = Duration::from_secs(30);
/// How often a bounded poll re-reads its causal answer.
pub const POLL_STEP: Duration = Duration::from_millis(100);
/// The fixture's fixed instant: every `checked_at` lands at or below it.
pub const NOW_MS: u64 = 1_000_000;

/// The caller-owned emblem every render draws over: 3×3 RGBA, fixed bytes, so the
/// parent and the child render byte-identical pixmaps from the same accepted code.
pub const EMBLEM: [u8; 36] = [
    10, 20, 30, 40, 50, 60, 70, 80, 90, 100, 110, 120, 130, 140, 150, 160, 170, 180, 190, 200, 210,
    220, 230, 240, 1, 2, 3, 4, 5, 6, 7, 8, 9, 11, 12, 13,
];

/// The watcher's well-known name and object path, as the production probe names them.
pub const WATCHER: &str = "org.kde.StatusNotifierWatcher";
pub const WATCHER_PATH: &str = "/StatusNotifierWatcher";
pub const WATCHER_IFACE: &str = "org.kde.StatusNotifierWatcher";
/// The item paths and interfaces ksni serves and the parent drives.
pub const SNI_PATH: &str = "/StatusNotifierItem";
pub const SNI_IFACE: &str = "org.kde.StatusNotifierItem";
pub const MENU_PATH: &str = "/MenuBar";
pub const MENU_IFACE: &str = "com.canonical.dbusmenu";

/// The presentation a test names, built into the exact same data on both sides.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Preset {
    /// One fresh known approval, one unknown with a reason carrying markup
    /// characters, one disabled target: the badge shows `1?`, the tooltip the
    /// names, the reason and the not-checked count.
    Badge1Unknown,
    /// Eleven fresh known approvals of two each: the `9+` ceiling.
    BadgeMany,
    /// [`Preset::Badge1Unknown`] with an ineligible Lock item.
    Ineligible,
}

impl Preset {
    pub fn parse(word: &str) -> Option<Self> {
        match word {
            "BADGE_1Q" => Some(Self::Badge1Unknown),
            "BADGE_9PLUS" => Some(Self::BadgeMany),
            "INELIGIBLE" => Some(Self::Ineligible),
            _ => None,
        }
    }

    /// The name the control protocol uses for this preset.
    pub fn word(&self) -> &'static str {
        match self {
            Self::Badge1Unknown => "BADGE_1Q",
            Self::BadgeMany => "BADGE_9PLUS",
            Self::Ineligible => "INELIGIBLE",
        }
    }

    /// The Lock item's truth this preset carries: ineligible only for
    /// [`Preset::Ineligible`], its honest words carried verbatim.
    pub fn lock(&self) -> LockMenu {
        match self {
            Self::Ineligible => LockMenu::Ineligible {
                reason: "already_unlocked".to_string(),
            },
            Self::Badge1Unknown | Self::BadgeMany => LockMenu::Eligible,
        }
    }
}

/// The ownership the probe constructs its controller under.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OwnerChoice {
    Primary,
    Pending,
    Second,
}

impl OwnerChoice {
    pub fn parse(word: &str) -> Option<Self> {
        match word {
            "PRIMARY" => Some(Self::Primary),
            "PENDING" => Some(Self::Pending),
            "SECOND" => Some(Self::Second),
            _ => None,
        }
    }
}

/// The tooltip's markup escaping, the KSNI adapter's own boundary behavior
/// (`sni.rs`): `&`, `<` and `>` become entities so every word stays literal.
/// Replicated here byte-for-byte so the parent can pin what the bus carries.
pub fn escape_markup(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}
