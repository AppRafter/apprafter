// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The macOS notification-authorization answers as the webview sees them
//! (WI-993): what the OS records for this app's notifications, read
//! without asking, and what one explicit in-app ask answered. Declarations
//! only: nothing here reads a clock, a file, a store or a window, and no
//! command or listener exists yet. The wire shape of each type is the
//! contract; each test pins it.

use serde::{Deserialize, Serialize};

/// What the OS records about this app's notification authorization, as
/// the honest non-prompting settings read answered — or why no honest
/// record exists here. A failed read is `unknown`, never a grant and
/// never a denial; a platform (or a start) that cannot own the ask at all
/// is `unsupported`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum NoticePermission {
    /// The OS's record lets this app deliver notifications.
    Authorized,
    /// The OS's record denies them.
    Denied,
    /// The user has not decided yet.
    NotDetermined,
    /// A quiet or temporary authorization (provisional, ephemeral) — not
    /// the standing banner grant.
    Quiet,
    /// The authorization could not be read (a failed query, a bound
    /// exceeded, a value this build does not know): the OS said nothing
    /// usable.
    Unknown,
    /// This app, this start or this platform cannot own the ask: a
    /// development build (the pinned macOS plugin would borrow another
    /// bundle's permission there), an unverified bundle, or no macOS
    /// route at all.
    Unsupported,
}

/// What one explicit in-app request answered (WI-993): whether the OS
/// prompt was actually issued, and the honest state the OS records now.
/// A request the app's own policy refused (`asked: false`) carries the
/// actual state it then read — the reason it refused is not hidden: the
/// caller's own facts (the lock, the setting, the window, the platform)
/// say it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct NoticePermissionOutcome {
    /// Whether the OS prompt went out — `true` only for the one ask that
    /// passed every guard and reached the OS.
    pub asked: bool,
    /// What the OS records now: the ask's own answer, or the fresh read a
    /// refused request answers instead.
    pub state: NoticePermission,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};

    const ALL_STATES: &[NoticePermission] = &[
        NoticePermission::Authorized,
        NoticePermission::Denied,
        NoticePermission::NotDetermined,
        NoticePermission::Quiet,
        NoticePermission::Unknown,
        NoticePermission::Unsupported,
    ];

    fn serialized<T: serde::Serialize>(value: &T) -> Value {
        serde_json::to_value(value).expect("a contract type serializes")
    }

    #[test]
    fn the_six_states_wire_their_exact_snake_case_tags() {
        assert_eq!(ALL_STATES.len(), 6);
        let tags: Vec<String> = ALL_STATES
            .iter()
            .map(|state| {
                serialized(state)
                    .as_str()
                    .expect("a unit variant serializes as a string")
                    .to_string()
            })
            .collect();
        assert_eq!(
            tags,
            [
                "authorized",
                "denied",
                "not_determined",
                "quiet",
                "unknown",
                "unsupported",
            ]
        );
        // The wire also reads back: the read's answer round-trips.
        for (state, tag) in ALL_STATES.iter().zip(&tags) {
            let back: NoticePermission = serde_json::from_value(json!(tag)).unwrap();
            assert_eq!(back, *state, "{tag}");
        }
    }

    #[test]
    fn an_outcome_wires_asked_and_state_in_camel_case() {
        let v = serialized(&NoticePermissionOutcome {
            asked: true,
            state: NoticePermission::Authorized,
        });
        assert_eq!(v, json!({"asked": true, "state": "authorized"}));
        let keys: std::collections::BTreeSet<&str> =
            v.as_object().unwrap().keys().map(String::as_str).collect();
        assert_eq!(
            keys,
            std::collections::BTreeSet::from(["asked", "state"]),
            "{v}"
        );
        let refused = serialized(&NoticePermissionOutcome {
            asked: false,
            state: NoticePermission::Denied,
        });
        assert_eq!(refused, json!({"asked": false, "state": "denied"}));
    }

    #[cfg(feature = "ts")]
    #[test]
    fn the_typescript_declarations_stay_exact() {
        use ts_rs::TS;
        let cfg = ts_rs::Config::new().with_large_int("number");

        let state = NoticePermission::decl(&cfg);
        // A string union renders on one line, after its declaration head
        // (and the carried doc comment): take what follows the head's
        // `=`, drop the terminator, and keep the bare tags.
        let body = state
            .split_once('=')
            .map(|(_, body)| body.trim().trim_end_matches(';'))
            .expect("a union declaration renders a `=` head");
        let inline = body
            .split('|')
            .map(|tag| tag.trim().trim_matches('"').to_string())
            .collect::<Vec<_>>();
        let serialized_tags: Vec<String> = ALL_STATES
            .iter()
            .map(|state| {
                serde_json::to_value(state)
                    .unwrap()
                    .as_str()
                    .unwrap()
                    .to_string()
            })
            .collect();
        // Set equality refuses a variant added later without a wire decision.
        let mut inline_sorted = inline.clone();
        inline_sorted.sort();
        let mut serialized_sorted = serialized_tags.clone();
        serialized_sorted.sort();
        assert_eq!(inline_sorted, serialized_sorted, "{state}");
        assert!(
            state.contains(r#""not_determined""#) && state.contains(r#""unsupported""#),
            "{state}"
        );

        let outcome = NoticePermissionOutcome::decl(&cfg);
        assert!(outcome.contains("asked: boolean"), "{outcome}");
        assert!(outcome.contains("state: NoticePermission"), "{outcome}");
    }
}
