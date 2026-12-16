// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The notifier, inbox and shell-event contracts as the webview sees them
//! (overview §4.6, §4.12). Declarations only: the notifier thread, its
//! scheduling and diffing, the inbox store and every event emission stay later
//! work — nothing here reads a clock, a file, a store or a window, and no
//! command or listener exists yet. The wire shape of each type is the contract;
//! each test pins it.

use apprafter_core::cluster::ClusterReach;
use apprafter_core::status::Health;
use apprafter_core::UiError;
use serde::{Deserialize, Serialize};

/// The notifier re-read its targets' pulses: no payload — the page asks
/// `notifier_info` when its handler lands, the same payloadless invalidation
/// hint as [`crate::STORE_CHANGED`]. The name is frozen; nothing emits it yet.
pub const PULSE_CHANGED: &str = "pulse-changed";

/// The notifier appended to or changed the inbox: no payload — the page asks
/// `inbox_list` when its handler lands. The name is frozen; nothing emits it yet.
pub const INBOX_CHANGED: &str = "inbox-changed";

/// The window's visibility changed; the payload is a [`WindowVisibility`].
/// Dormant: the name is frozen, no emitter exists yet.
pub const WINDOW_VISIBILITY: &str = "window-visibility";

/// The shell should navigate; the payload is a [`Navigate`]. Dormant: the name
/// is frozen, no emitter exists yet.
pub const NAVIGATE: &str = "navigate";

/// The notifier thread's own state (§4.6): what the notifier shows about
/// itself, and why notifications are quiet. The Rust desktop engine owns this
/// lifecycle; the webview does not re-derive it. Core error projections are carried
/// unchanged.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "status",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum NotifierState {
    /// Checking the enabled targets on their cadence.
    Running,
    /// Quiet since `since`, when the lock hook set the flag.
    Paused {
        /// The pause's start, epoch milliseconds.
        since: u64,
    },
    /// The target store refused; `reason` is Core's own error projection.
    StoreRefused {
        /// Core's serialisable refusal, carried whole.
        reason: UiError,
    },
    /// The notifier's settings could not be read.
    SettingsUnreadable,
    /// Another instance holds the notifier lock.
    SecondInstance,
    /// No enabled target to check.
    NoTargets,
}

/// The notifier's whole answer to `notifier_info` (§4.12): its state and one
/// pulse per target it knows about.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct NotifierInfo {
    /// The thread's own state.
    pub state: NotifierState,
    /// One pulse per target, enabled or not.
    pub targets: Vec<TargetPulse>,
}

/// One target's pulse (§4.12): report health, reach and counts come from Core,
/// while the Rust desktop engine owns freshness, scheduling and contact times.
/// These declarations compute none of them. Reach is null before a first reading;
/// unknown counts and caller-supplied times stay null, never zero or fabricated.
/// Every supplied time is epoch milliseconds; no clock runs here.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct TargetPulse {
    /// The target's name, as `target::list` spells it.
    pub target: String,
    /// Core's verdict for the target, computed from its report.
    pub health: Health,
    /// Pending approvals, when known.
    pub approvals: Option<u32>,
    /// Why the approval count is unknown, supplied by the Rust desktop engine.
    pub approvals_unknown_reason: Option<String>,
    /// What the last read made of the cluster; null before the first reading,
    /// never a fabricated reached-or-no-cluster.
    pub reach: Option<ClusterReach>,
    /// The platform's version, when the read brought one.
    pub platform_version: Option<String>,
    /// When this pulse was read, epoch milliseconds.
    pub checked_at: Option<u64>,
    /// When the target was last heard from, epoch milliseconds.
    pub last_contact: Option<u64>,
    /// When the notifier plans to read again, epoch milliseconds.
    pub next_check: Option<u64>,
    /// Whether the notifier checks this target at all.
    pub enabled: bool,
}

/// One inbox entry's opaque id (§4.12): a bare string on the wire both ways,
/// meaningful only to the inbox store that minted it. No generation, parsing or
/// validation happens here.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct InboxId(pub String);

/// What an inbox entry is about (§4.6's table): the thirteen kinds, no more.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum InboxKind {
    /// A pending plan appeared.
    Approval,
    /// An application entered the problem rows or was held.
    Degraded,
    /// A problem cleared.
    Recovered,
    /// A platform condition became unhealthy.
    Platform,
    /// `NodeDiskPressure` became True.
    Pressure,
    /// A newer platform version became available.
    Update,
    /// A backup finished.
    Backup,
    /// Backups became failing.
    BackupFailed,
    /// A backup check failed.
    IntegrityFailed,
    /// Backups are not enabled — a change after the first known reading.
    Warn,
    /// The target went unreachable, twice in a row.
    Offline,
    /// It is reachable again, after an offline.
    BackOnline,
    /// A longer-than-cadence span without a check ended.
    Gap,
}

/// Why a check gap happened (B92): the four answers, no more.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum GapReason {
    /// The app was locked.
    Locked,
    /// The app was not running.
    NotRunning,
    /// The target store could not be used.
    StoreRefused,
    /// Notifications were off for the target.
    TargetOff,
}

/// A longer-than-cadence span without a check (§4.6, B92), its ends epoch
/// milliseconds as given.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct CheckGap {
    /// The span's start, epoch milliseconds.
    pub from: u64,
    /// The span's end — the check that closed it, epoch milliseconds.
    pub to: u64,
    /// Why the span happened.
    pub reason: GapReason,
}

/// One inbox entry (§4.12). `title` and `body` are the desktop's own words,
/// built in Rust from typed fields; nothing on the TypeScript side formats an
/// event.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct InboxItem {
    /// The entry's opaque id.
    pub id: InboxId,
    /// When the entry was appended, epoch milliseconds.
    pub at: u64,
    /// The target the entry is about.
    pub target: String,
    /// What the entry is about.
    pub kind: InboxKind,
    /// The entry's title, the desktop's own words.
    pub title: String,
    /// The entry's body, the desktop's own words.
    pub body: String,
    /// Whether the entry has been read.
    pub read: bool,
    /// Which screen the entry leads to.
    pub section: NavigationSection,
    /// The check gap behind the entry, when the entry closes one.
    pub after_gap: Option<CheckGap>,
}

/// The shell's own section ids (`sections.ts`, §2): the nine screens a target
/// tab has. Kept apart from Core's generic `Section<T>`, and spelled `apps` —
/// never an invented `applications`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum NavigationSection {
    Overview,
    Apps,
    Approvals,
    Backups,
    Data,
    Network,
    Platform,
    Nodes,
    Target,
}

/// What the window's visibility changed to (§4.12, B81). `minimized` is null
/// where the OS does not say — a distinct answer from either boolean.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct WindowVisibility {
    /// Whether the window is visible.
    pub visible: bool,
    /// Whether it is minimized, when the OS says; null when it does not.
    pub minimized: Option<bool>,
}

/// A navigation the shell should perform (§4.12): a target name and a section,
/// plain data for the shell's own reducer — no resolved pointer, no tab walk.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct Navigate {
    /// Which target's tab to navigate.
    pub target: String,
    /// Which section of that tab to show.
    pub section: NavigationSection,
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, BTreeSet};

    use apprafter_core::cluster::ClusterReach;
    use apprafter_core::status::Health;
    use apprafter_core::UiError;
    use serde::Serialize;
    use serde_json::{json, Value};

    use super::*;

    /// One Core refusal to carry verbatim: the cluster's own 403-shaped sentence.
    fn ui_error() -> UiError {
        UiError {
            code: Some("apprafter::cluster::kube_failed".into()),
            message: "the cluster API request failed (forbidden): the app list".into(),
            help: None,
            causes: vec![],
            fields: BTreeMap::new(),
        }
    }

    /// The same refusal on the wire: UiError's own five keys, nothing flattened.
    fn ui_error_json() -> Value {
        json!({
            "code": "apprafter::cluster::kube_failed",
            "message": "the cluster API request failed (forbidden): the app list",
            "help": null,
            "causes": [],
            "fields": {},
        })
    }

    /// A pulse with every reading known, typed field by field: the caller's own
    /// facts — nothing here reads, schedules or derives.
    fn known_pulse(target: &str) -> TargetPulse {
        TargetPulse {
            target: target.into(),
            health: Health::Ok,
            approvals: Some(2),
            approvals_unknown_reason: None,
            reach: Some(ClusterReach::Reached),
            platform_version: Some("v1.2.3".into()),
            checked_at: Some(1_770_000_000_000),
            last_contact: Some(1_769_999_940_000),
            next_check: Some(1_770_000_030_000),
            enabled: true,
        }
    }

    /// A pulse where every reading is unknown — what a target the notifier has
    /// never successfully read carries: keys stay, values null.
    fn unknown_pulse(target: &str) -> TargetPulse {
        TargetPulse {
            target: target.into(),
            health: Health::Unknown,
            approvals: None,
            approvals_unknown_reason: None,
            reach: None,
            platform_version: None,
            checked_at: None,
            last_contact: None,
            next_check: None,
            enabled: true,
        }
    }

    fn serialized<T: Serialize>(value: &T) -> Value {
        serde_json::to_value(value).expect("a contract type serializes")
    }

    const ALL_KINDS: &[InboxKind] = &[
        InboxKind::Approval,
        InboxKind::Degraded,
        InboxKind::Recovered,
        InboxKind::Platform,
        InboxKind::Pressure,
        InboxKind::Update,
        InboxKind::Backup,
        InboxKind::BackupFailed,
        InboxKind::IntegrityFailed,
        InboxKind::Warn,
        InboxKind::Offline,
        InboxKind::BackOnline,
        InboxKind::Gap,
    ];

    const ALL_GAP_REASONS: &[GapReason] = &[
        GapReason::Locked,
        GapReason::NotRunning,
        GapReason::StoreRefused,
        GapReason::TargetOff,
    ];

    const ALL_SECTIONS: &[NavigationSection] = &[
        NavigationSection::Overview,
        NavigationSection::Apps,
        NavigationSection::Approvals,
        NavigationSection::Backups,
        NavigationSection::Data,
        NavigationSection::Network,
        NavigationSection::Platform,
        NavigationSection::Nodes,
        NavigationSection::Target,
    ];

    #[test]
    fn a_notifier_state_wires_its_six_tags_and_payloads_exactly() {
        assert_eq!(
            serialized(&NotifierState::Running),
            json!({"status": "running"})
        );
        assert_eq!(
            serialized(&NotifierState::Paused {
                since: 1_770_000_000_000
            }),
            json!({"status": "paused", "since": 1_770_000_000_000_u64})
        );
        assert_eq!(
            serialized(&NotifierState::StoreRefused { reason: ui_error() }),
            json!({"status": "store_refused", "reason": ui_error_json()})
        );
        assert_eq!(
            serialized(&NotifierState::SettingsUnreadable),
            json!({"status": "settings_unreadable"})
        );
        assert_eq!(
            serialized(&NotifierState::SecondInstance),
            json!({"status": "second_instance"})
        );
        assert_eq!(
            serialized(&NotifierState::NoTargets),
            json!({"status": "no_targets"})
        );
    }

    #[test]
    fn a_store_refused_state_keeps_the_whole_error_as_its_reason() {
        let v = serialized(&NotifierState::StoreRefused { reason: ui_error() });
        // The reason is the whole Core error projection, an object of its own —
        // never flattened into the envelope, never reclassified by the desktop.
        assert_eq!(v.get("reason"), Some(&ui_error_json()), "{v}");
        let keys: BTreeSet<&str> = v.as_object().unwrap().keys().map(String::as_str).collect();
        assert_eq!(keys, BTreeSet::from(["status", "reason"]), "{v}");
        assert_eq!(v["status"], json!("store_refused"), "{v}");
    }

    #[test]
    fn given_times_wire_as_epoch_millisecond_numbers_not_strings() {
        let since = 1_770_000_000_000;
        let v = serialized(&NotifierState::Paused { since });
        assert_eq!(v["since"], json!(since), "{v}");
        assert!(v["since"].is_u64(), "a string, not a number: {v}");
        let v = serialized(&known_pulse("prod"));
        for key in ["checkedAt", "lastContact", "nextCheck"] {
            assert!(v[key].is_u64(), "{key}: {v}");
        }
    }

    #[test]
    fn an_unknown_pulse_keeps_every_optional_key_present_and_null() {
        // A target never successfully read: no fabricated reach, count or time —
        // the keys stay on the wire with null values, so absence never has to be
        // told from unknown.
        let v = serialized(&unknown_pulse("prod"));
        for key in [
            "approvals",
            "approvalsUnknownReason",
            "reach",
            "platformVersion",
            "checkedAt",
            "lastContact",
            "nextCheck",
        ] {
            assert_eq!(v.get(key), Some(&Value::Null), "{key}: {v}");
        }
        let keys: BTreeSet<&str> = v.as_object().unwrap().keys().map(String::as_str).collect();
        assert_eq!(
            keys,
            BTreeSet::from([
                "target",
                "health",
                "approvals",
                "approvalsUnknownReason",
                "reach",
                "platformVersion",
                "checkedAt",
                "lastContact",
                "nextCheck",
                "enabled",
            ]),
            "{v}"
        );
    }

    #[test]
    fn a_known_zero_count_is_not_unknown() {
        // Zero approvals is a reading, not a missing one.
        let v = serialized(&TargetPulse {
            approvals: Some(0),
            ..known_pulse("prod")
        });
        assert_eq!(v["approvals"], json!(0), "{v}");
    }

    #[test]
    fn a_pulse_carries_the_given_core_facts_and_derives_nothing() {
        // Failing health beside a reached cluster is Core's own verdict — the
        // pulse carries both verbatim, never health from a count or a reach from
        // the health.
        let v = serialized(&TargetPulse {
            health: Health::Failing,
            approvals: Some(2),
            reach: Some(ClusterReach::Reached),
            ..known_pulse("prod")
        });
        assert_eq!(v["health"], json!("failing"), "{v}");
        assert_eq!(v["approvals"], json!(2), "{v}");
        assert_eq!(v["reach"], json!({"status": "reached"}), "{v}");
        // A store refusal rides along exactly as Core classified it — the
        // reach's own camelCase payload name, not the notifier state's `reason`.
        let v = serialized(&TargetPulse {
            reach: Some(ClusterReach::StoreRefused { error: ui_error() }),
            ..known_pulse("prod")
        });
        assert_eq!(
            v["reach"],
            json!({"status": "store_refused", "error": ui_error_json()}),
            "{v}"
        );
        // The info composes the given state and pulses and adds nothing.
        let v = serialized(&NotifierInfo {
            state: NotifierState::Paused {
                since: 1_770_000_000_000,
            },
            targets: vec![known_pulse("prod")],
        });
        assert_eq!(
            v["state"],
            json!({"status": "paused", "since": 1_770_000_000_000_u64}),
            "{v}"
        );
        assert_eq!(
            v["targets"].as_array().expect("targets is an array").len(),
            1,
            "{v}"
        );
        let keys: BTreeSet<&str> = v.as_object().unwrap().keys().map(String::as_str).collect();
        assert_eq!(keys, BTreeSet::from(["state", "targets"]), "{v}");
    }

    #[test]
    fn an_inbox_id_round_trips_as_a_bare_string() {
        // An opaque id: the bare string both ways, no wrapper on the wire.
        let id = InboxId("inbox-0001".into());
        assert_eq!(serialized(&id), json!("inbox-0001"));
        let back: InboxId = serde_json::from_value(json!("inbox-0001")).unwrap();
        assert_eq!(back, id);
    }

    #[test]
    fn the_inbox_kinds_wire_their_thirteen_exact_tags() {
        // The overview's own table (§4.6), no invented kinds: all thirteen, each
        // its exact wire tag.
        assert_eq!(ALL_KINDS.len(), 13);
        let tags: BTreeSet<String> = ALL_KINDS
            .iter()
            .map(|kind| {
                serde_json::to_value(kind)
                    .expect("a unit enum serializes")
                    .as_str()
                    .expect("the tag is a string")
                    .to_string()
            })
            .collect();
        assert_eq!(
            tags,
            BTreeSet::from([
                "approval",
                "degraded",
                "recovered",
                "platform",
                "pressure",
                "update",
                "backup",
                "backup_failed",
                "integrity_failed",
                "warn",
                "offline",
                "back_online",
                "gap",
            ])
            .into_iter()
            .map(String::from)
            .collect::<BTreeSet<_>>()
        );
    }

    #[test]
    fn the_gap_reasons_wire_their_four_tags_and_the_span_its_epoch_milliseconds() {
        // B92's four reasons, each its exact wire tag.
        assert_eq!(ALL_GAP_REASONS.len(), 4);
        let tags: BTreeSet<String> = ALL_GAP_REASONS
            .iter()
            .map(|reason| {
                serde_json::to_value(reason)
                    .expect("a unit enum serializes")
                    .as_str()
                    .expect("the tag is a string")
                    .to_string()
            })
            .collect();
        assert_eq!(
            tags,
            BTreeSet::from(["locked", "not_running", "store_refused", "target_off"])
                .into_iter()
                .map(String::from)
                .collect::<BTreeSet<_>>()
        );
        // A gap's span is epoch milliseconds, carried as given.
        let gap = CheckGap {
            from: 1_770_000_000_000,
            to: 1_770_000_060_000,
            reason: GapReason::Locked,
        };
        assert_eq!(
            serialized(&gap),
            json!({"from": 1_770_000_000_000_u64, "to": 1_770_000_060_000_u64, "reason": "locked"})
        );
    }

    #[test]
    fn an_inbox_item_keeps_its_fields_and_its_gap_null_or_whole() {
        let item = InboxItem {
            id: InboxId("inbox-0001".into()),
            at: 1_770_000_090_000,
            target: "prod".into(),
            kind: InboxKind::Approval,
            title: "Approval needed on prod".into(),
            body: "app/name · ready to merge".into(),
            read: false,
            section: NavigationSection::Approvals,
            after_gap: None,
        };
        let v = serialized(&item);
        // No gap behind the item: the key stays present and null, so an absence
        // never has to be told from "no gap".
        assert_eq!(v.get("afterGap"), Some(&Value::Null), "{v}");
        let keys: BTreeSet<&str> = v.as_object().unwrap().keys().map(String::as_str).collect();
        assert_eq!(
            keys,
            BTreeSet::from([
                "id", "at", "target", "kind", "title", "body", "read", "section", "afterGap",
            ]),
            "{v}"
        );
        // With a gap, the span rides whole; title and body stay the desktop's own
        // Rust-built words, never reassembled from the event's fields.
        let v = serialized(&InboxItem {
            after_gap: Some(CheckGap {
                from: 1_770_000_000_000,
                to: 1_770_000_060_000,
                reason: GapReason::NotRunning,
            }),
            ..item
        });
        assert_eq!(
            v["afterGap"],
            json!({"from": 1_770_000_000_000_u64, "to": 1_770_000_060_000_u64, "reason": "not_running"}),
            "{v}"
        );
        assert_eq!(v["id"], json!("inbox-0001"), "{v}");
        assert_eq!(v["at"], json!(1_770_000_090_000_u64), "{v}");
        assert_eq!(v["target"], json!("prod"), "{v}");
        assert_eq!(v["kind"], json!("approval"), "{v}");
        assert_eq!(v["title"], json!("Approval needed on prod"), "{v}");
        assert_eq!(v["body"], json!("app/name · ready to merge"), "{v}");
        assert_eq!(v["read"], json!(false), "{v}");
        assert_eq!(v["section"], json!("approvals"), "{v}");
    }

    #[test]
    fn the_navigation_sections_wire_the_nine_actual_shell_ids() {
        // The shell's own ids (`sections.ts`), no invented `applications`.
        assert_eq!(ALL_SECTIONS.len(), 9);
        let ids: BTreeSet<String> = ALL_SECTIONS
            .iter()
            .map(|section| {
                serde_json::to_value(section)
                    .expect("a unit enum serializes")
                    .as_str()
                    .expect("the id is a string")
                    .to_string()
            })
            .collect();
        assert_eq!(
            ids,
            BTreeSet::from([
                "overview",
                "apps",
                "approvals",
                "backups",
                "data",
                "network",
                "platform",
                "nodes",
                "target",
            ])
            .into_iter()
            .map(String::from)
            .collect::<BTreeSet<_>>()
        );
        assert_eq!(serialized(&NavigationSection::Apps), json!("apps"));
    }

    #[test]
    fn window_visibility_wires_minimized_null_false_and_true_apart() {
        // Where the OS does not say, `minimized` is a present null — a distinct
        // answer from either boolean.
        let v = serialized(&WindowVisibility {
            visible: true,
            minimized: None,
        });
        assert_eq!(v.get("minimized"), Some(&Value::Null), "{v}");
        assert_eq!(v["visible"], json!(true), "{v}");
        assert_eq!(
            serialized(&WindowVisibility {
                visible: true,
                minimized: Some(false),
            }),
            json!({"visible": true, "minimized": false})
        );
        assert_eq!(
            serialized(&WindowVisibility {
                visible: false,
                minimized: Some(true),
            }),
            json!({"visible": false, "minimized": true})
        );
    }

    #[test]
    fn navigate_carries_the_target_and_section_as_plain_data() {
        // A target name and a section for the shell's own reducer: no resolved
        // pointer, no tab walk, nothing but the two fields.
        let v = serialized(&Navigate {
            target: "prod".into(),
            section: NavigationSection::Nodes,
        });
        assert_eq!(v, json!({"target": "prod", "section": "nodes"}));
        let keys: BTreeSet<&str> = v.as_object().unwrap().keys().map(String::as_str).collect();
        assert_eq!(keys, BTreeSet::from(["target", "section"]), "{v}");
    }

    #[test]
    fn the_four_event_names_are_unique_beside_the_existing_three() {
        // Frozen names only: nothing here emits, listens or carries a payload.
        // `pulse-changed`/`inbox-changed` stay payloadless hints like
        // `store-changed`; `window-visibility`/`navigate` will carry the typed
        // payloads declared above. There is no snapshot to pin and no emission to
        // assert, so the names are all the contract holds today.
        let names = [
            PULSE_CHANGED,
            INBOX_CHANGED,
            WINDOW_VISIBILITY,
            NAVIGATE,
            crate::STORE_CHANGED,
            crate::LOCK_CHANGED,
            crate::QUITTING,
        ];
        assert_eq!(PULSE_CHANGED, "pulse-changed");
        assert_eq!(INBOX_CHANGED, "inbox-changed");
        assert_eq!(WINDOW_VISIBILITY, "window-visibility");
        assert_eq!(NAVIGATE, "navigate");
        let unique: BTreeSet<&str> = names.iter().copied().collect();
        assert_eq!(unique.len(), names.len(), "{names:?}");
    }

    #[cfg(feature = "ts")]
    #[test]
    fn the_typescript_declarations_stay_numbers_nulls_and_exact_unions() {
        use ts_rs::TS;

        // Declarations only: `Config` with large ints as numbers, and no export
        // is invoked anywhere in this crate.
        let cfg = ts_rs::Config::new().with_large_int("number");

        // The pulse: times and nullable readings stay numbers/nulls, the reach a
        // nullable ClusterReach, the health a Health reference — never a bigint,
        // never an expanded guess at Core's types.
        let pulse = TargetPulse::decl(&cfg);
        for field in [
            "approvals: number | null",
            "approvalsUnknownReason: string | null",
            "reach: ClusterReach | null",
            "platformVersion: string | null",
            "checkedAt: number | null",
            "lastContact: number | null",
            "nextCheck: number | null",
        ] {
            assert!(pulse.contains(field), "{field}: {pulse}");
        }
        assert!(pulse.contains("health: Health"), "{pulse}");
        assert!(pulse.contains("enabled: boolean"), "{pulse}");

        // The state: exactly six branches, each its exact status tag, the two
        // payloads pinned to their single fields.
        let state = NotifierState::decl(&cfg);
        let branches: Vec<&str> = state.split('|').map(str::trim).collect();
        let expected: [(&str, usize); 6] = [
            ("running", 1),
            ("paused", 2),
            ("store_refused", 2),
            ("settings_unreadable", 1),
            ("second_instance", 1),
            ("no_targets", 1),
        ];
        assert_eq!(branches.len(), expected.len(), "{state}");
        for (branch, (tag, fields)) in branches.iter().zip(expected) {
            assert!(
                branch.contains(&format!("\"status\": \"{tag}\""))
                    || branch.contains(&format!("status: \"{tag}\"")),
                "{tag}: {state}"
            );
            assert_eq!(branch.matches(':').count(), fields, "{tag}: {state}");
        }
        assert!(state.contains("since: number"), "{state}");
        assert!(state.contains("reason: UiError"), "{state}");

        // The unit enums: the TypeScript union set equals the serialized tag set
        // exactly — a subset check would wave through a variant added later
        // without a wire decision.
        fn inline_tags(inline: &str) -> BTreeSet<String> {
            inline
                .split('|')
                .map(|tag| tag.trim().trim_matches('"').to_string())
                .collect()
        }
        fn serialized_tags<K: Serialize>(values: &[K]) -> BTreeSet<String> {
            values
                .iter()
                .map(|value| {
                    serde_json::to_value(value)
                        .expect("a unit enum serializes")
                        .as_str()
                        .expect("the tag is a string")
                        .to_string()
                })
                .collect()
        }
        assert_eq!(
            inline_tags(&InboxKind::inline(&cfg)),
            serialized_tags(ALL_KINDS)
        );
        assert_eq!(
            inline_tags(&GapReason::inline(&cfg)),
            serialized_tags(ALL_GAP_REASONS)
        );
        assert_eq!(
            inline_tags(&NavigationSection::inline(&cfg)),
            serialized_tags(ALL_SECTIONS)
        );

        // The shell-event payloads and the inbox keep their declared shapes.
        let item = InboxItem::decl(&cfg);
        assert!(item.contains("afterGap: CheckGap | null"), "{item}");
        let window = WindowVisibility::decl(&cfg);
        assert!(window.contains("minimized: boolean | null"), "{window}");
        let navigate = Navigate::decl(&cfg);
        assert!(
            navigate.contains("section: NavigationSection"),
            "{navigate}"
        );

        // Numbers everywhere: no 64-bit integer became a bigint.
        for decl in [&pulse, &state, &item, &window, &navigate] {
            assert!(!decl.contains("bigint"), "{decl}");
        }
    }
}
