// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! WI-988's Windows route, over the parts that compile and run on every OS
//! (the pure contract: [`capability`], [`identity`], [`tracked`], and the
//! parent's fixed words), with OWNED stand-ins for the shared hook's
//! admission/permission branches — a recording transport and a fixed
//! preference reader, the same shape `runtime_tests` drives the shared
//! dispatch with. The concrete Windows readers are `#[cfg(windows)]` and
//! compiled for no target here; this file also holds the source-level
//! guards that keep the route honest where no Windows compiler can:
//! identity verified separately from the path veto and from the supplied
//! id's status, every send gated on a fresh read, no registry guess, no
//! permission prompt or poll, the plugin's constant `Granted` never
//! consulted, and no shell, SDK tool or desktop probe anywhere in the
//! route's sources.

use std::path::Path;
use std::sync::{Arc, Mutex};

use apprafter_desktop::notifier::runtime::{NoticeOutcome, NoticeTransport};
use apprafter_desktop::notifier::windows_notice::capability::{
    capability_of, hook_of, Capability, Denial, Setting, SettingReader,
};
use apprafter_desktop::notifier::windows_notice::identity::{
    identity_of, in_build_dir, paths_match, Identity,
};
use apprafter_desktop::notifier::windows_notice::tracked::Tracked;
use apprafter_desktop::notifier::windows_notice::{
    ACTIONS_REFUSED, DENIED, DEVELOPMENT_BINARY, INDETERMINATE, PLUGIN_ABSENT, ROUTE_UNBUILT,
    UNVERIFIED_IDENTITY,
};
use apprafter_desktop::notifier::words::ApprovalNotice;

fn notice() -> ApprovalNotice {
    ApprovalNotice {
        target: "prod-eu".into(),
        eligible: 2,
        title: "Approval needed".into(),
        body: "prod-eu: 2 changes wait for your approval".into(),
    }
}

/// The owned stand-in transport: records its notices, answers Queued —
/// never a delivery claim, the same typed unit the shared dispatch logs.
fn stand_in_transport() -> (Arc<Mutex<Vec<String>>>, NoticeTransport) {
    let calls = Arc::new(Mutex::new(Vec::new()));
    let recorder = Arc::clone(&calls);
    let transport = Arc::new(move |notice: &ApprovalNotice| {
        recorder
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(notice.target.clone());
        NoticeOutcome::Queued { id: 7 }
    });
    (calls, transport)
}

fn preference(on: bool) -> apprafter_desktop::notifier::runtime::NoticePreference {
    Arc::new(move || on)
}

/// The decision table itself: identity first — the veto and the
/// unverified verdict decide before and regardless of any status read —
/// then the OS's own answer for the supplied id.
#[test]
fn identity_decides_first_and_a_supplied_id_rescues_nothing() {
    let settings = [
        Setting::Enabled,
        Setting::Disabled(Denial::ForApplication),
        Setting::Failed,
    ];
    for setting in settings {
        assert_eq!(
            capability_of(Identity::Development, setting),
            Capability::Development,
            "the veto decides before any read: {setting:?}"
        );
        assert_eq!(
            capability_of(Identity::Unverified, setting),
            Capability::UnverifiedIdentity,
            "an unverified identity cannot be rescued by any status: {setting:?}"
        );
    }
    assert_eq!(
        capability_of(Identity::Installed, Setting::Enabled),
        Capability::Available
    );
    for denial in [
        Denial::ForApplication,
        Denial::ForUser,
        Denial::ByGroupPolicy,
        Denial::ByManifest,
    ] {
        assert_eq!(
            capability_of(Identity::Installed, Setting::Disabled(denial)),
            Capability::Denied,
            "{denial:?} is a denial, never a grant"
        );
    }
    assert_eq!(
        capability_of(Identity::Installed, Setting::Failed),
        Capability::Indeterminate,
        "a failed read grants nothing"
    );
    assert!(Capability::Available.is_available());
    for other in [
        Capability::Denied,
        Capability::Indeterminate,
        Capability::UnverifiedIdentity,
        Capability::Development,
    ] {
        assert!(!other.is_available());
        let word = other.refusal().expect("each refusal carries its word");
        assert!(
            !word.to_lowercase().contains("grant"),
            "{word} grants nothing"
        );
    }
    assert!(Capability::Available.refusal().is_none());
}

/// The words are distinct and each names its own refusal, so a log line
/// and the hook's capability word never blur two outcomes — and the
/// unverified word says exactly that, claiming neither a grant nor a
/// denial.
#[test]
fn every_refusal_carries_its_own_word() {
    let words = [
        DENIED,
        INDETERMINATE,
        DEVELOPMENT_BINARY,
        UNVERIFIED_IDENTITY,
        PLUGIN_ABSENT,
        ACTIONS_REFUSED,
        ROUTE_UNBUILT,
    ];
    let mut sorted = words;
    sorted.sort();
    let duplicates = sorted.windows(2).filter(|pair| pair[0] == pair[1]).count();
    assert_eq!(duplicates, 0, "the fixed words are distinct");
    assert_eq!(Capability::Denied.refusal(), Some(DENIED));
    assert_eq!(Capability::Indeterminate.refusal(), Some(INDETERMINATE));
    assert_eq!(
        Capability::UnverifiedIdentity.refusal(),
        Some(UNVERIFIED_IDENTITY)
    );
    assert_eq!(Capability::Development.refusal(), Some(DEVELOPMENT_BINARY));
    assert!(
        UNVERIFIED_IDENTITY.contains("could not be verified"),
        "the unverified word says exactly what is missing"
    );
}

/// The hook mapping: the transport rides ONLY an available capability, the
/// stand-in flows through it unchanged, and every other outcome binds the
/// explicit unavailable hook with its exact word — never "available".
#[test]
fn the_transport_rides_only_an_available_capability() {
    let (calls, transport) = stand_in_transport();
    let live = hook_of(
        Identity::Installed,
        Some(transport),
        Arc::new(|| Setting::Enabled),
        preference(true),
    );
    assert_eq!(live.capability(), "available");
    let carried = live
        .transport
        .expect("an available capability carries the transport");
    assert_eq!(carried(&notice()), NoticeOutcome::Queued { id: 7 });
    assert_eq!(
        *calls.lock().unwrap_or_else(|e| e.into_inner()),
        ["prod-eu"],
        "the stand-in rode the live hook unchanged"
    );
    // The preference reader rides too: off stays off, the shared
    // dispatch's own admission decides on it fresh — nothing here caches.
    let quiet = hook_of(
        Identity::Installed,
        Some(stand_in_transport().1),
        Arc::new(|| Setting::Enabled),
        preference(false),
    );
    assert!(
        quiet.transport.is_some(),
        "the hook carries the route; the shared dispatch gates it"
    );
    assert!(!(quiet.os_notify)());

    for (identity, word) in [
        (Identity::Unverified, UNVERIFIED_IDENTITY),
        (Identity::Development, DEVELOPMENT_BINARY),
    ] {
        let hook = hook_of(
            identity,
            Some(stand_in_transport().1),
            Arc::new(|| panic!("unverified identity")),
            preference(true),
        );
        assert!(hook.transport.is_none(), "{word}: nothing rides");
        assert_eq!(hook.capability(), word, "the exact fixed word");
    }
    let unbuilt = hook_of(
        Identity::Installed,
        None,
        Arc::new(|| Setting::Failed),
        preference(true),
    );
    assert!(unbuilt.transport.is_none());
    assert_eq!(unbuilt.capability(), ROUTE_UNBUILT);
}

/// Deny, allow and revoke on ONE bound sender: every send consults the
/// single injected reader fresh, the raw queue runs only under an
/// Enabled read, and a failed read answers its own word.
#[test]
fn one_bound_sender_gates_every_send_on_a_fresh_read() {
    let (calls, raw) = stand_in_transport();
    let state = Arc::new(Mutex::new(Setting::Disabled(Denial::ForApplication)));
    let reader_state = Arc::clone(&state);
    let reader: SettingReader =
        Arc::new(move || *reader_state.lock().unwrap_or_else(|e| e.into_inner()));
    let hook = hook_of(Identity::Installed, Some(raw), reader, preference(true));
    let sender = hook
        .transport
        .expect("a verified installation can receive permission later");

    // DENIED: no raw send, the exact word.
    assert_eq!(sender(&notice()), NoticeOutcome::Unavailable(DENIED));
    assert!(calls.lock().unwrap_or_else(|e| e.into_inner()).is_empty());

    // ALLOWED: the raw queue runs.
    *state.lock().unwrap_or_else(|e| e.into_inner()) = Setting::Enabled;
    assert_eq!(sender(&notice()), NoticeOutcome::Queued { id: 7 });
    assert_eq!(
        *calls.lock().unwrap_or_else(|e| e.into_inner()),
        ["prod-eu"]
    );

    // REVOKED: the fresh read refuses; no second raw send.
    *state.lock().unwrap_or_else(|e| e.into_inner()) = Setting::Disabled(Denial::ForUser);
    assert_eq!(sender(&notice()), NoticeOutcome::Unavailable(DENIED));
    assert_eq!(
        calls.lock().unwrap_or_else(|e| e.into_inner()).len(),
        1,
        "the revoked moment queues nothing"
    );

    // A failed read answers its own word, also without a send.
    *state.lock().unwrap_or_else(|e| e.into_inner()) = Setting::Failed;
    assert_eq!(sender(&notice()), NoticeOutcome::Unavailable(INDETERMINATE));
    assert_eq!(calls.lock().unwrap_or_else(|e| e.into_inner()).len(), 1);
}

/// The identity facts stay separate: the plugin's own path rule vetoes a
/// development binary; a shortcut naming the configured id must target
/// THIS exe; and none of it is decided by the supplied id's status.
#[test]
fn the_identity_splits_veto_verification_and_supplied_id() {
    // The veto (forward slashes: the rule reads path components, which
    // split on this OS's separator; Windows itself splits the backslash
    // spellings).
    for exe in [
        "/home/u/proj/desktop/target/debug/apprafter-desktop.exe",
        "/home/u/proj/desktop/target/release/apprafter-desktop.exe",
        "target/debug/apprafter-desktop",
        "/target/release/apprafter-desktop",
        "/x/Target/Debug/app.exe",
        "/x/TARGET/RELEASE/app.exe",
    ] {
        assert!(
            in_build_dir(Path::new(exe)),
            "{exe} is a development binary"
        );
        assert_eq!(
            identity_of(
                true,
                Some(Path::new("/mnt/c/Program Files/AppRafter/app.exe")),
                Path::new(exe)
            ),
            Identity::Development,
            "{exe}: the veto decides before any shortcut is consulted"
        );
    }
    for exe in [
        "/mnt/c/Program Files/AppRafter/apprafter-desktop.exe",
        "/usr/bin/apprafter-desktop",
        "/opt/apprafter/bin/apprafter-desktop.exe",
        "/x/target/debug-tools/app.exe",
        "/x/targets/debug/app.exe",
    ] {
        assert!(!in_build_dir(Path::new(exe)), "{exe} passes the veto");
    }

    // Verification against the current exe.
    let exe = Path::new("/mnt/c/Program Files/AppRafter/apprafter-desktop.exe");
    assert_eq!(
        identity_of(false, Some(exe), exe),
        Identity::Installed,
        "the shortcut that names the id targets this exe"
    );
    assert_eq!(
        identity_of(
            false,
            Some(Path::new("/mnt/c/Program Files/Other/app.exe")),
            exe
        ),
        Identity::Unverified,
        "a shortcut targeting another binary verifies nothing"
    );
    assert_eq!(
        identity_of(false, None, exe),
        Identity::Unverified,
        "no shortcut naming the id: unverified, said exactly"
    );

    // The match itself: case-insensitive, trailing separators ignored,
    // different locations stay different.
    assert!(paths_match(
        exe,
        Path::new("/mnt/c/PROGRAM FILES/APPRAFTER/APPRAFTER-DESKTOP.EXE")
    ));
    assert!(paths_match(
        exe,
        Path::new("/mnt/c/Program Files/AppRafter/apprafter-desktop.exe/")
    ));
    assert!(!paths_match(
        exe,
        Path::new("/mnt/c/Program Files/AppRafter/other.exe")
    ));
}

/// The click association, over the pure table the Windows bind uses:
/// bounded, consume-on-use, no remap of a spent id.
#[test]
fn the_click_association_is_bounded_and_consumed_once() {
    let mut held = Tracked::default();
    for n in 0..32 {
        held.track(n, &format!("target-{n}"));
    }
    held.track(32, "target-32");
    assert!(held.consume(0).is_none(), "the oldest identity was evicted");
    assert_eq!(held.consume(32).as_deref(), Some("target-32"));
    held.track(7, "prod");
    assert_eq!(
        held.consume(7).as_deref(),
        Some("target-7"),
        "the original mapping stands"
    );
    assert_eq!(held.consume(7), None, "a duplicate click navigates never");
    held.track(33, "prod");
    assert_eq!(
        held.consume(33).as_deref(),
        Some("prod"),
        "a freshly minted id maps once"
    );
}

/// The honesty guards no Windows compiler could check here, read from the
/// route's sources: the send gate consults the ONE injected reader, the
/// identity is verified through the Start Menu shortcut scan (not a query
/// for any supplied id), the plugin's constant-`Granted` permission APIs
/// are never consulted, there is no polling loop or sleep around the
/// reads, and no shell, SDK tool, download or host probe anywhere in the
/// route.
#[test]
fn the_route_s_sources_stay_honest() {
    let route = [
        (
            "windows_notice.rs",
            include_str!("../src/notifier/windows_notice.rs"),
        ),
        (
            "capability.rs",
            include_str!("../src/notifier/windows_notice/capability.rs"),
        ),
        (
            "identity.rs",
            include_str!("../src/notifier/windows_notice/identity.rs"),
        ),
        (
            "tracked.rs",
            include_str!("../src/notifier/windows_notice/tracked.rs"),
        ),
    ];
    // The positive reads: the real notifier property for the supplied id,
    // and the real shortcut scan that verifies the identity — the parent
    // names exactly those, and nothing else stands in for them.
    let parent = route[0].1;
    assert!(
        parent.contains("ToastNotificationManager::CreateToastNotifierWithId")
            && parent.contains(".Setting()"),
        "the parent reads the real ToastNotifier.Setting() for the id"
    );
    assert!(
        parent.contains("SHGetPropertyStoreFromParsingName")
            && parent.contains("PKEY_AppUserModel_ID"),
        "the parent verifies the identity through the shortcut's own property store"
    );
    assert!(
        parent.contains("capability::hook_of("),
        "the production binder uses the identity-verified hook exercised above"
    );
    for (file, src) in route {
        // The registry guess stays out: no registry API, no per-app
        // settings key, no global toasts switch.
        for banned in [
            "RegGetValueW",
            "RegOpenKeyExW",
            "windows_sys",
            "NOC_GLOBAL_SETTING_TOASTS_ENABLED",
            "Notifications\\\\Settings",
        ] {
            assert!(!src.contains(banned), "{file} contains {banned}");
        }
        // The plugin's desktop permission APIs answer a constant Granted on
        // every desktop OS: the route's docs NAME that fact, but its code
        // never consults them (no dotted call, no typed permission state).
        for banned in [
            ".permission_state",
            ".request_permission",
            "PermissionState",
        ] {
            assert!(!src.contains(banned), "{file} consults {banned}");
        }
        // The reads never wait: one query per gate, no poll, no sleep, no
        // retry.
        for banned in ["::sleep(", "loop {"] {
            assert!(!src.contains(banned), "{file} contains {banned}");
        }
        // No shell, no SDK tool, no download, no host OS probe.
        for banned in ["std::process", "Command::new", "powershell", "reg query"] {
            assert!(!src.contains(banned), "{file} names {banned}");
        }
    }
    // The parent names the plugin crate only as the pinned one it builds
    // itself (tests/plugin_guard.rs guards the rest of the tree).
    assert!(
        parent.contains("tauri_plugin_notification::init()"),
        "the parent builds the pinned 2.7 plugin itself"
    );
}
