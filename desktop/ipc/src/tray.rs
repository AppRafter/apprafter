// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The native tray's wire contracts (WI-898): the capability answer, the
//! first-close notice and the invalidation hint the tray pushes. Declarations
//! only: no probe runs here, no tray icon exists yet, and no command is
//! registered — [`crate::COMMANDS`] stays exactly as it is until the handlers
//! land (`tray_info` will read cache only; `tray_notice_reply` will accept only
//! a native-created, still-pending request). The wire shape of each type is the
//! contract; each test pins it.

use serde::{Deserialize, Serialize};

/// The tray's cached state changed: no payload — the page asks `tray_info` when
/// its handler lands, the same payloadless invalidation hint as
/// [`crate::STORE_CHANGED`]. Dormant: the name is frozen; no publisher exists
/// yet.
pub const TRAY_CHANGED: &str = "tray-changed";

/// Whether this desktop can show a tray icon, and why not when it cannot.
/// Tagged `status` on the wire, state-for-state the accepted pure Settings view
/// contract (WI-901's `TraySettings.TrayCapability`). A probe that has not
/// answered, or is not in place yet, is [`TrayCapability::Unknown`] — never
/// [`TrayCapability::Unsupported`]: "not checked" is a different answer from
/// "this platform cannot". Every `reason` is the engine's own safe words, shown
/// as given — a sentence about the session, desktop or platform, never a raw
/// error, path, store or target datum. A missing reason serializes as `null`,
/// the crate's Option convention; the TS component adapter maps it to the view's
/// absent `reason`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "status",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum TrayCapability {
    /// The tray icon is shown and working.
    Available,
    /// Not checked yet: no probe has answered (or none is running).
    Unknown {
        /// The engine's safe words for why, when it says any.
        reason: Option<String>,
    },
    /// Checked: this desktop cannot show it right now (session or desktop).
    Unavailable {
        /// The engine's safe words.
        reason: String,
    },
    /// Checked: this platform has no tray to show, ever.
    Unsupported {
        /// The engine's safe words.
        reason: String,
    },
}

/// The tray's whole answer to the future `tray_info` read (WI-898): the cached
/// capability and, while one exists, the first-close notice's pending request.
/// The read answers the cache only — it never starts a probe — so it returns in
/// every state, locked or not. The lock/settings copy lives in `lock_status`,
/// `settings_get` and `app_info`; none of it is duplicated here.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct TrayInfo {
    /// What the last probe said about the tray, or [`TrayCapability::Unknown`].
    pub capability: TrayCapability,
    /// The pending first-close request, while one exists; `null` otherwise.
    pub close_notice: Option<TrayCloseNotice>,
}

/// One first-close notice's pending request, as the page receives it (WI-898).
/// The native shell mints `request_id` as a monotonic token of a request it
/// created itself — the user pressed close on a real window; the page never
/// invents, parses or mints one, and the future `tray_notice_reply` accepts
/// only such a still-pending token. A `u32` stays far under JavaScript's safe
/// integer bound (2^53), so the TS `number` carries it exactly.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct TrayCloseNotice {
    /// The request's monotonic native token, unique while the app runs.
    pub request_id: u32,
}

/// The user's answer to a first-close notice, as the future
/// `tray_notice_reply(request_id, choice)` receives it. An acknowledgement is
/// not a capability proof and never a hide permission:
/// [`TrayNoticeChoice::Continue`] means the user wants close-to-tray, and the
/// engine must re-probe before hiding — it hides only if the fresh probe says
/// [`TrayCapability::Available`]. [`TrayNoticeChoice::Cancel`] dismisses only
/// this one pending request; the window stays where it is. Neither choice
/// touches settings, lock state or any store datum.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub enum TrayNoticeChoice {
    /// Close into the tray is wanted; the engine re-probes before hiding.
    Continue,
    /// Take the close back; only the current request is dismissed.
    Cancel,
}

/// The native shell's opaque identity of one readiness registration
/// (WI-953): minted monotonically, never reused across page generations,
/// handed to the page by `tray_notice_prepare` and echoed back by
/// `tray_notice_ready` / `tray_notice_revoke`. A `u32` stays far under
/// JavaScript's safe integer bound (2^53), so the TS `number` carries it
/// exactly. The page never invents, parses or mints one; zero and stale
/// ids grant no authority — the native shell remains the sole authority
/// over which registration is current, and every id-bearing call is
/// matched against the one current registration of the current page
/// generation under the close leaf's guard.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct TrayNoticeRegistration(pub u32);

#[cfg(test)]
mod tests {
    use super::{
        TrayCapability, TrayCloseNotice, TrayInfo, TrayNoticeChoice, TrayNoticeRegistration,
        TRAY_CHANGED,
    };

    #[test]
    fn the_invalidation_hint_is_the_frozen_payloadless_name() {
        assert_eq!(TRAY_CHANGED, "tray-changed");
    }

    #[test]
    fn the_readiness_registration_is_a_bare_wire_number() {
        // The newtype is the whole wire shape: a bare number both ways,
        // exactly as ReadId and SubscriptionId travel, so the TS side is
        // a plain `number` and the page can echo the id untouched.
        assert_eq!(
            serde_json::to_string(&TrayNoticeRegistration(7)).unwrap(),
            "7"
        );
        assert_eq!(
            serde_json::from_str::<TrayNoticeRegistration>("7").unwrap(),
            TrayNoticeRegistration(7)
        );
        assert!(serde_json::from_str::<TrayNoticeRegistration>("\"7\"").is_err());
    }

    #[test]
    fn every_capability_state_has_its_wire_shape() {
        for (capability, wire) in [
            (TrayCapability::Available, r#"{"status":"available"}"#),
            (
                TrayCapability::Unknown { reason: None },
                r#"{"status":"unknown","reason":null}"#,
            ),
            (
                TrayCapability::Unknown {
                    reason: Some("no probe has run yet".into()),
                },
                r#"{"status":"unknown","reason":"no probe has run yet"}"#,
            ),
            (
                TrayCapability::Unavailable {
                    reason: "no system tray in this session".into(),
                },
                r#"{"status":"unavailable","reason":"no system tray in this session"}"#,
            ),
            (
                TrayCapability::Unsupported {
                    reason: "this platform has no tray".into(),
                },
                r#"{"status":"unsupported","reason":"this platform has no tray"}"#,
            ),
        ] {
            assert_eq!(
                serde_json::to_string(&capability).unwrap(),
                wire,
                "{capability:?}"
            );
            assert_eq!(
                serde_json::from_str::<TrayCapability>(wire).unwrap(),
                capability,
                "{wire}"
            );
        }
    }

    #[test]
    fn unknown_is_its_own_answer_never_unsupported() {
        // The same reason text under two states stays two different answers:
        // "not checked" must not degrade into "cannot".
        let unknown = TrayCapability::Unknown {
            reason: Some("no probe has run yet".into()),
        };
        let unsupported = TrayCapability::Unsupported {
            reason: "no probe has run yet".into(),
        };
        assert_ne!(unknown, unsupported);
        assert_ne!(
            serde_json::to_string(&unknown).unwrap(),
            serde_json::to_string(&unsupported).unwrap(),
        );
        // Unknown's status tag never reads as unsupported's.
        assert_eq!(
            serde_json::from_str::<TrayCapability>(r#"{"status":"unknown"}"#).unwrap(),
            TrayCapability::Unknown { reason: None },
        );
    }

    #[test]
    fn a_close_notice_carries_only_the_request_token() {
        let notice = TrayCloseNotice { request_id: 7 };
        let wire = serde_json::to_string(&notice).unwrap();
        assert_eq!(wire, r#"{"requestId":7}"#);
        let json: serde_json::Value = serde_json::to_value(&notice).unwrap();
        let fields = json.as_object().unwrap();
        assert_eq!(fields.len(), 1, "{json}");
        assert!(fields.contains_key("requestId"), "{json}");
        assert_eq!(
            serde_json::from_str::<TrayCloseNotice>(&wire).unwrap(),
            notice
        );
    }

    #[test]
    fn a_request_id_always_stays_within_the_js_safe_integers() {
        // TS renders this u32 as `number`; 2^53 is the bound beyond which
        // JavaScript doubles lose exactness. The largest id must stay under it.
        assert!(u64::from(u32::MAX) < 9_007_199_254_740_993);
        let wire = serde_json::to_string(&TrayCloseNotice {
            request_id: u32::MAX,
        })
        .unwrap();
        assert_eq!(wire, r#"{"requestId":4294967295}"#);
    }

    #[test]
    fn every_choice_has_its_wire_word_and_nothing_else() {
        for (choice, wire) in [
            (TrayNoticeChoice::Continue, r#""continue""#),
            (TrayNoticeChoice::Cancel, r#""cancel""#),
        ] {
            assert_eq!(serde_json::to_string(&choice).unwrap(), wire, "{choice:?}");
            assert_eq!(
                serde_json::from_str::<TrayNoticeChoice>(wire).unwrap(),
                choice
            );
            // A bare word on the wire: no payload that could read as a hide
            // permission or carry anything sensitive.
            assert!(serde_json::to_value(&choice).unwrap().is_string());
        }
    }

    #[test]
    fn tray_info_carries_the_capability_and_an_optional_notice() {
        let without = TrayInfo {
            capability: TrayCapability::Unknown { reason: None },
            close_notice: None,
        };
        let wire = serde_json::to_string(&without).unwrap();
        assert_eq!(
            wire,
            r#"{"capability":{"status":"unknown","reason":null},"closeNotice":null}"#
        );
        assert_eq!(serde_json::from_str::<TrayInfo>(&wire).unwrap(), without);

        let with = TrayInfo {
            capability: TrayCapability::Available,
            close_notice: Some(TrayCloseNotice { request_id: 1 }),
        };
        let wire = serde_json::to_string(&with).unwrap();
        assert_eq!(
            wire,
            r#"{"capability":{"status":"available"},"closeNotice":{"requestId":1}}"#
        );
        assert_eq!(serde_json::from_str::<TrayInfo>(&wire).unwrap(), with);
    }
}
