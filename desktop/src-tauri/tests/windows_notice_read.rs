// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! WI-998's Windows Settings read, over the parts that compile and run
//! on every OS — the pure mapping ([`windows_setting_permission`], the
//! production fn itself, linked here against the pinned production
//! types: the route's [`capability::Setting`]/[`capability::Denial`] and
//! the wire union) — plus the source-level guards that keep the
//! Windows-only halves honest where no Windows compiler can: the read
//! command's Windows branch answers from the send route's own
//! identity-before-setting capability, the ask and the introduction stay
//! the macOS route's alone, the mapping can never produce a
//! not-determined state for the request flow to arm, and the native read
//! creates no toast, consults no constant permission API, makes no
//! registry guess and runs no poll, shell tool or download. No native
//! host, no external download and no SDK substitute stands in for the
//! Windows target; the owner-side target check is reported separately.

use apprafter_desktop::notice_permission::windows_setting_permission;
use apprafter_desktop::notifier::windows_notice::capability::{Denial, Setting};
use apprafter_desktop_ipc::NoticePermission;

/// The mapping itself, over the pinned production types: the OS's own
/// answer decides — enabled is authorized, every typed denial is denied,
/// a failed read is unknown.
#[test]
fn the_windows_setting_maps_to_the_honest_union() {
    assert_eq!(
        windows_setting_permission(Setting::Enabled),
        NoticePermission::Authorized,
        "the OS's own enabled answer, and only it, is the grant"
    );
    for denial in [
        Denial::ForApplication,
        Denial::ForUser,
        Denial::ByGroupPolicy,
        Denial::ByManifest,
    ] {
        assert_eq!(
            windows_setting_permission(Setting::Disabled(denial)),
            NoticePermission::Denied,
            "{denial:?} is a denial, never a grant and never an override promise"
        );
    }
    assert_eq!(
        windows_setting_permission(Setting::Failed),
        NoticePermission::Unknown,
        "a failed read grants nothing and denies nothing"
    );
}

/// No setting maps to a state the Windows read does not produce: there
/// is no `not_determined` on Windows (no ask stands behind the read, so
/// no read can arm the macOS request flow), no `quiet`, and
/// `unsupported` comes only from the identity refusals — never from a
/// setting answer. Denied and unknown claim no grant.
#[test]
fn no_setting_ever_arms_the_ask_or_claims_an_unproduced_state() {
    let settings = [
        Setting::Enabled,
        Setting::Disabled(Denial::ForApplication),
        Setting::Disabled(Denial::ForUser),
        Setting::Disabled(Denial::ByGroupPolicy),
        Setting::Disabled(Denial::ByManifest),
        Setting::Failed,
    ];
    for setting in settings {
        let state = windows_setting_permission(setting);
        assert_ne!(state, NoticePermission::NotDetermined, "{setting:?}");
        assert_ne!(state, NoticePermission::Quiet, "{setting:?}");
        assert_ne!(state, NoticePermission::Unsupported, "{setting:?}");
        if state != NoticePermission::Authorized {
            assert_ne!(state, NoticePermission::Authorized, "{setting:?}");
        }
    }
}

/// The pure mapping is compiled on every OS — this test links to it on a
/// Linux host — and its text carries no target gate and no state the
/// Windows read cannot produce: exactly three arms, each the OS's own
/// answer.
#[test]
fn the_mapping_is_pure_total_and_target_free() {
    let bridge = include_str!("../src/notice_permission.rs");
    let start = bridge
        .find("/// The Windows read's honest mapping")
        .expect("the mapping's docs exist");
    let end = bridge[start..]
        .find("\n/// The request command's body")
        .map(|end| start + end)
        .unwrap_or(bridge.len());
    let mapping = &bridge[start..end];
    assert!(
        !mapping.contains("#[cfg("),
        "the mapping compiles on every OS, gated by nothing"
    );
    for named in [
        "Setting::Enabled => NoticePermission::Authorized",
        "Setting::Disabled(_) => NoticePermission::Denied",
        "Setting::Failed => NoticePermission::Unknown",
    ] {
        assert_eq!(
            mapping.matches(named).count(),
            1,
            "the mapping names {named} exactly once"
        );
    }
    for banned in [
        "NoticePermission::NotDetermined",
        "NoticePermission::Quiet",
        "NoticePermission::Unsupported",
    ] {
        assert!(
            !mapping.contains(banned),
            "the mapping produces {banned} for no setting"
        );
    }
}

/// The read command's body (WI-998): on Windows it answers from the send
/// route's own wired capability, asked fresh; the macOS-and-elsewhere
/// branch keeps the bridge and the ask-route gate it always had; and no
/// branch of the read reaches the ask or the introduction — Windows's
/// unlock and toggle can request nothing and consume no marker.
#[test]
fn the_read_command_routes_windows_to_the_route_and_keeps_the_ask_gated() {
    let bridge = include_str!("../src/notice_permission.rs");
    let start = bridge
        .find("pub fn read_foreground<R: Runtime>")
        .expect("the read body exists");
    let end = bridge[start..]
        .find("/// The Windows read's honest mapping")
        .map(|end| start + end)
        .expect("the read body ends at the mapping");
    let read = &bridge[start..end];
    assert!(
        read.contains("#[cfg(target_os = \"windows\")]")
            && read.contains("#[cfg(not(target_os = \"windows\"))]",),
        "the read has exactly the Windows and the everywhere-else branch"
    );
    let windows_start = read
        .find("#[cfg(target_os = \"windows\")]")
        .expect("the Windows branch exists");
    let windows_end = read[windows_start..]
        .find("#[cfg(not(target_os = \"windows\"))]")
        .map(|end| windows_start + end)
        .expect("the Windows branch ends where the other begins");
    let windows = &read[windows_start..windows_end];
    assert!(
        windows.contains("crate::notifier::windows_notice::read_status(app)"),
        "Windows answers from the send route's own capability"
    );
    assert!(
        !windows.contains("route_eligible"),
        "the Windows read is not gated by the macOS ask route"
    );
    assert!(
        !windows.contains("request") && !windows.contains("introduction"),
        "the Windows read reaches no ask and no marker"
    );
    let elsewhere = &read[windows_end..];
    assert!(
        elsewhere.contains("route_eligible(app)") && elsewhere.contains("bridge.read()"),
        "the everywhere-else branch keeps the gate and the bridge it always had"
    );
    assert!(
        !read.contains("request_foreground") && !read.contains("take_introduction"),
        "the read command's body reaches no ask and no take"
    );

    // The ask route stays macOS's alone: the non-macOS arm of the gate
    // still refuses before anything is read, so a Windows unlock, toggle
    // or Settings open that reached the request or the take would be
    // refused unsupported, with no marker write.
    let gate = bridge
        .find("#[cfg(not(target_os = \"macos\"))]\nfn route_eligible<R: Runtime>")
        .expect("the non-macOS ask gate exists");
    let gate_body = &bridge[gate..gate + 220];
    assert!(
        gate_body.contains("Err(UNSUPPORTED_PLATFORM)"),
        "the ask gate refuses on every platform but macOS"
    );
}

/// The native Windows read (WI-998), read from the route's sources: the
/// ONE canonical identity resolution first — and only for a verified
/// identity the single setting query, mapped by the pure table — with no
/// prompt, no toast creation, no constant permission API, no registry,
/// no poll, no sleep and no shell tool anywhere in the read's own text.
#[test]
fn the_native_read_keeps_the_identity_before_setting_order_and_touches_nothing_else() {
    let route = include_str!("../src/notifier/windows_notice.rs");
    let start = route
        .find("pub fn read_status<R: Runtime>")
        .expect("the native read exists");
    let end = route[start..]
        .find("fn setting_reader")
        .map(|end| start + end)
        .expect("the native read ends at the next fn");
    let read = &route[start..end];
    // The read defers to the sender's canonical resolution before it
    // touches Windows for the id's status, then queries once.
    let resolver_at = read
        .find("resolved_identity(app)")
        .unwrap_or_else(|| panic!("the read consults the canonical resolver"));
    let query_at = read
        .find("read_setting(")
        .unwrap_or_else(|| panic!("the read names its one query"));
    assert!(
        resolver_at < query_at,
        "identity resolves first; the status is read only for a verified install"
    );
    assert_eq!(
        read.matches("read_setting(").count(),
        1,
        "the read makes exactly ONE setting query"
    );
    assert!(
        read.contains("crate::notice_permission::windows_setting_permission(read_setting("),
        "the one query is answered by the pure mapping"
    );
    assert!(
        read.contains("NoticePermission::Unsupported"),
        "every identity refusal answers the typed unsupported"
    );
    // The read is read-only: it creates no toast, consults no constant
    // permission API, makes no registry guess, never waits, and starts
    // no process.
    for banned in [
        ".show()",
        "builder()",
        ".permission_state",
        "PermissionState",
        "request_permission",
        "request(",
        "RegGetValueW",
        "RegOpenKeyExW",
        "NOC_GLOBAL_SETTING_TOASTS_ENABLED",
        "::sleep(",
        "loop {",
        "std::process",
        "Command::new",
        "set_application",
        "get_bundle_identifier",
    ] {
        assert!(!read.contains(banned), "the native read names {banned}");
    }
}

/// The sender and the read share ONE canonical identity resolution
/// (WI-998 review): exactly one definition, both callers using it, and
/// no second copy of the veto or the shortcut scan anywhere in the
/// route — the read cannot drift from the sender's verified identity,
/// and an unclaimed exe is refused before Windows is touched for the
/// id's status.
#[test]
fn the_sender_and_the_read_share_one_canonical_identity_resolution() {
    let route = include_str!("../src/notifier/windows_notice.rs");
    assert_eq!(
        route.matches("fn resolved_identity<R: Runtime>").count(),
        1,
        "one canonical resolver"
    );
    assert_eq!(
        route.matches("resolved_identity(app)").count(),
        2,
        "the bind and the read both ask the one resolver"
    );
    // The route facts live only inside the resolver now: the plugin
    // check, the veto and the identity verdict each appear exactly once,
    // and the shortcut scan only as its own definition plus the
    // resolver's one call — bind and the read carry no second copy.
    for (once, expected) in [
        ("try_state::<Notification<R>>()", 1),
        ("in_build_dir(&exe)", 1),
        ("shortcut_target_for(", 2),
        ("identity_of(", 1),
    ] {
        assert_eq!(
            route.matches(once).count(),
            expected,
            "{once} exists only in the canonical resolver (plus its own definition, where one)"
        );
    }
    // The resolver's own order: plugin, veto, scan, identity verdict.
    let start = route
        .find("fn resolved_identity<R: Runtime>")
        .expect("the resolver exists");
    let end = route[start..]
        .find("\n    /// Binds the Windows route")
        .map(|end| start + end)
        .expect("the resolver ends at bind");
    let resolver = &route[start..end];
    let at = |needle: &str| {
        resolver
            .find(needle)
            .unwrap_or_else(|| panic!("the resolver names {needle}"))
    };
    assert!(
        at("try_state::<Notification<R>>()") < at("in_build_dir(&exe)")
            && at("in_build_dir(&exe)") < at("shortcut_target_for(")
            && at("shortcut_target_for(") < at("identity_of("),
        "plugin, veto, scan, identity — in that order, before any status"
    );
    assert!(
        resolver.contains("Err(PLUGIN_ABSENT)")
            && resolver.contains("DEVELOPMENT_BINARY")
            && resolver.contains("UNVERIFIED_IDENTITY"),
        "each refusal carries the route's own word"
    );
}
