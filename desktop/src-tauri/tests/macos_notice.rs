// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! WI-990's macOS route, over the parts that compile and run on every OS
//! (the small contract: [`Authorization`], [`gated_transport`], the fixed
//! words, and the ONE shared click table), with OWNED stand-ins for the
//! shared hook's admission/authorization branches — a recording transport
//! and a stateful reader, the same shape `tests/windows_notice.rs` drives
//! the Windows gate with. THE pinned sequence below runs denied →
//! authorized → revoked on the ONE production binding without a restart.
//! The concrete Apple readers are `#[cfg(target_os = "macos")]` and
//! compiled for no target here; this file also holds the source-level
//! guards that keep the route honest where no macOS compiler can: the
//! development build vetoed before anything is read (the plugin would
//! borrow `com.apple.Terminal`'s permission), the main bundle verified
//! separately, no authorization ever requested (the foreground prompt is
//! WI-991's), no prompt, poll or sleep around the reads, the plugin's
//! constant permission never consulted, and no shell, SDK tool or desktop
//! probe anywhere in the route's sources. No SDK substitute stands in for
//! a real macOS compile; the owner-side target check is reported
//! separately.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use apprafter_desktop::notifier::macos_notice::{
    gated_transport, Authorization, AuthorizationReader, ACTIONS_REFUSED, DENIED,
    DEVELOPMENT_BINARY, INDETERMINATE, PLUGIN_ABSENT, QUIET_AUTHORIZATION, UNDETERMINED,
    UNVERIFIED_IDENTITY,
};
use apprafter_desktop::notifier::notice_routes::Tracked;
use apprafter_desktop::notifier::runtime::{NoticeOutcome, NoticeTransport};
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

/// THE pinned binding decision, driven through the ONE production gate
/// ([`gated_transport`] — exactly the closure the macOS bind wires around
/// its raw queue): denied → already authorized → revoked, on one bound
/// sender, without a restart; then the conservative reads — undetermined,
/// quiet, failed — each refusing with its own word and never sending.
#[test]
fn one_binding_gates_denied_authorized_and_revoked_without_a_restart() {
    let (calls, raw) = stand_in_transport();
    let state = Arc::new(Mutex::new(Authorization::Denied));
    let reader_state = Arc::clone(&state);
    let reader: AuthorizationReader =
        Arc::new(move || *reader_state.lock().unwrap_or_else(|e| e.into_inner()));
    let sender = gated_transport(reader, raw);

    // DENIED: no raw send, the exact word.
    assert_eq!(sender(&notice()), NoticeOutcome::Unavailable(DENIED));
    assert!(calls.lock().unwrap_or_else(|e| e.into_inner()).is_empty());

    // ALREADY AUTHORIZED: the SAME binding delivers now; the raw queue runs.
    *state.lock().unwrap_or_else(|e| e.into_inner()) = Authorization::Authorized;
    assert_eq!(sender(&notice()), NoticeOutcome::Queued { id: 7 });
    assert_eq!(
        *calls.lock().unwrap_or_else(|e| e.into_inner()),
        ["prod-eu"]
    );

    // REVOKED: the fresh read refuses on the SAME binding; no second send,
    // no restart in between.
    *state.lock().unwrap_or_else(|e| e.into_inner()) = Authorization::Denied;
    assert_eq!(sender(&notice()), NoticeOutcome::Unavailable(DENIED));
    assert_eq!(
        calls.lock().unwrap_or_else(|e| e.into_inner()).len(),
        1,
        "the revoked moment queues nothing"
    );

    // UNDETERMINED: the user has not decided — its own word, never a grant
    // and never a denial, and the route never asks.
    *state.lock().unwrap_or_else(|e| e.into_inner()) = Authorization::NotDetermined;
    assert_eq!(sender(&notice()), NoticeOutcome::Unavailable(UNDETERMINED));

    // QUIET: provisional or ephemeral authorization is not the standing
    // banner grant; the conservative read refuses it too.
    *state.lock().unwrap_or_else(|e| e.into_inner()) = Authorization::Quiet;
    assert_eq!(
        sender(&notice()),
        NoticeOutcome::Unavailable(QUIET_AUTHORIZATION)
    );

    // A failed read answers its own word, also without a send.
    *state.lock().unwrap_or_else(|e| e.into_inner()) = Authorization::Failed;
    assert_eq!(sender(&notice()), NoticeOutcome::Unavailable(INDETERMINATE));
    assert_eq!(
        calls.lock().unwrap_or_else(|e| e.into_inner()).len(),
        1,
        "nothing after the one authorized send"
    );
}

/// One send, one fresh read: the gate consults the reader exactly once per
/// send attempt — never a poll, never a cached grant, never a read when no
/// send is attempted.
#[test]
fn each_send_reads_fresh_exactly_once() {
    let reads = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&reads);
    let reader: AuthorizationReader = Arc::new(move || {
        counter.fetch_add(1, Ordering::SeqCst);
        Authorization::Authorized
    });
    let sender = gated_transport(reader, stand_in_transport().1);
    assert_eq!(
        reads.load(Ordering::SeqCst),
        0,
        "no send attempted, no read taken"
    );
    assert_eq!(sender(&notice()), NoticeOutcome::Queued { id: 7 });
    assert_eq!(sender(&notice()), NoticeOutcome::Queued { id: 7 });
    assert_eq!(
        reads.load(Ordering::SeqCst),
        2,
        "exactly one fresh read per send"
    );
}

/// Every non-authorized read carries its own fixed word; the words are
/// distinct and none of them claims a grant — only the authorized state
/// carries the transport.
#[test]
fn every_refusal_has_its_own_word_that_claims_nothing() {
    assert_eq!(Authorization::Authorized.refusal(), None);
    let words = [
        Authorization::Denied.refusal().unwrap(),
        Authorization::NotDetermined.refusal().unwrap(),
        Authorization::Quiet.refusal().unwrap(),
        Authorization::Failed.refusal().unwrap(),
        DEVELOPMENT_BINARY,
        UNVERIFIED_IDENTITY,
        PLUGIN_ABSENT,
        ACTIONS_REFUSED,
    ];
    for word in &words {
        assert!(!word.is_empty(), "a refusal says something");
        assert!(
            !word.to_lowercase().contains("grant"),
            "{word} grants nothing"
        );
    }
    let mut sorted = words;
    sorted.sort();
    let duplicates = sorted.windows(2).filter(|pair| pair[0] == pair[1]).count();
    assert_eq!(duplicates, 0, "the fixed words are distinct");
}

/// The words say exactly what they refuse: the development veto names the
/// Terminal borrow, the undetermined word names the never-prompting rule,
/// the unverified word names the main bundle, the quiet word says banners
/// are not authorized.
#[test]
fn the_words_say_exactly_what_they_refuse() {
    assert!(
        DEVELOPMENT_BINARY.contains("com.apple.Terminal") && DEVELOPMENT_BINARY.contains("borrow"),
        "the development veto names the Terminal borrow: {DEVELOPMENT_BINARY}"
    );
    assert!(
        UNDETERMINED.contains("never") && UNDETERMINED.contains("prompts"),
        "the undetermined word says the route never prompts: {UNDETERMINED}"
    );
    assert!(
        UNVERIFIED_IDENTITY.contains("main bundle"),
        "the unverified word names the main bundle: {UNVERIFIED_IDENTITY}"
    );
    assert!(
        QUIET_AUTHORIZATION.contains("quiet") && QUIET_AUTHORIZATION.contains("not authorized"),
        "the quiet word claims no banner grant: {QUIET_AUTHORIZATION}"
    );
    assert!(
        DENIED.contains("denied"),
        "the denied word says the OS's record denies: {DENIED}"
    );
    assert!(
        INDETERMINATE.contains("could not be read"),
        "the failed read says so: {INDETERMINATE}"
    );
}

/// The ONE shared click table the macOS bind uses (and Windows re-exports):
/// bounded, consume-on-use, no remap of a spent id — the same contract as
/// the other routes.
#[test]
fn the_shared_click_table_is_bounded_and_consumed_once() {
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
}

/// The honesty guards no macOS compiler could check here, read from the
/// route's sources: the real Apple APIs are the ones the production reader
/// names, the bind wires the production gate and the shared table, no
/// authorization request or prompt exists anywhere in the route, the
/// plugin's constant permission APIs are never consulted, there is no
/// polling loop, sleep, shell, SDK tool or Terminal borrowing, `lib.rs`
/// registers and binds the route on its own cfg with the fallback no
/// longer covering macOS, the manifest enables the pinned plugin and the
/// real UN features for the macOS target, and the plugin guard names the
/// route an app file.
#[test]
fn the_route_s_sources_stay_honest() {
    let route = [
        (
            "macos_notice.rs",
            include_str!("../src/notifier/macos_notice.rs"),
        ),
        (
            "notice_routes.rs",
            include_str!("../src/notifier/notice_routes.rs"),
        ),
    ];
    let parent = route[0].1;
    // The positive reads: the real non-prompting UNUserNotificationCenter
    // settings query for the real authorization status, and the real
    // NSBundle identity scan — nothing else stands in for them.
    assert!(
        parent.contains("UNUserNotificationCenter::currentNotificationCenter")
            && parent.contains("getNotificationSettingsWithCompletionHandler"),
        "the parent reads the real UNUserNotificationCenter settings"
    );
    assert!(
        parent.contains("UNAuthorizationStatus::Authorized")
            && parent.contains("UNAuthorizationStatus::Denied")
            && parent.contains("UNAuthorizationStatus::NotDetermined")
            && parent.contains("UNAuthorizationStatus::Provisional")
            && parent.contains("UNAuthorizationStatus::Ephemeral"),
        "the parent decodes the real authorization status values"
    );
    assert!(
        parent.contains("NSBundle::mainBundle")
            && parent.contains("bundleIdentifier")
            && parent.contains("CFBundlePackageType")
            && parent.contains("executablePath"),
        "the parent verifies the identity through the main bundle's own facts"
    );
    assert!(
        parent.contains("tauri_plugin_notification::init()"),
        "the parent builds the pinned 2.7 plugin itself"
    );
    assert!(
        parent.contains("tauri::is_dev()"),
        "the development veto mirrors the plugin's own rule"
    );
    assert!(
        parent.contains("gated_transport(reader"),
        "the bind wires the production gate this file drives"
    );
    assert!(
        parent.contains("notice_routes::Tracked"),
        "the bind uses the ONE shared click table, not a copy"
    );
    for (file, src) in route {
        // No authorization is ever requested: the background cycle must not
        // prompt (WI-991 owns the foreground ask), and neither the plugin's
        // constant permission answer nor the macOS borrow helpers are ever
        // consulted.
        for banned in [
            "requestAuthorizationWithOptions",
            ".requestAuthorization",
            "UNAuthorizationOption",
            "set_application",
            "get_bundle_identifier",
            ".permission_state",
            "PermissionState",
        ] {
            assert!(!src.contains(banned), "{file} consults {banned}");
        }
        // The reads never wait: one query per gate, no poll, no sleep, no
        // retry.
        for banned in ["::sleep(", "loop {"] {
            assert!(!src.contains(banned), "{file} contains {banned}");
        }
        // No shell, no SDK tool, no desktop probe.
        for banned in [
            "std::process",
            "Command::new",
            "xcrun",
            "osascript",
            "codesign",
            "pluginkit",
        ] {
            assert!(!src.contains(banned), "{file} names {banned}");
        }
    }
    // `lib.rs` wires the route exactly like the other two.
    let lib = include_str!("../src/lib.rs");
    assert!(
        lib.contains("crate::notifier::macos_notice::plugin()")
            && lib.contains("crate::notifier::macos_notice::bind("),
        "run registers and binds the macOS route"
    );
    assert!(
        lib.contains(
            "not(any(target_os = \"linux\", target_os = \"windows\", target_os = \"macos\"))"
        ),
        "the platforms-without-a-route fallback no longer covers macOS"
    );
    // The manifest enables the pinned plugin and the real UN features for
    // the macOS target.
    let manifest = include_str!("../Cargo.toml");
    let macos = manifest
        .split("[target.'cfg(target_os = \"macos\")'.dependencies]")
        .nth(1)
        .expect("the manifest has a macOS target section")
        .split("[target.")
        .next()
        .expect("the macOS section ends at the next target");
    assert!(
        macos.contains("tauri-plugin-notification = \"~2.7\""),
        "the macOS target enables the pinned notification plugin"
    );
    assert!(
        macos.contains("objc2-user-notifications")
            && macos.contains("\"UNUserNotificationCenter\"")
            && macos.contains("\"UNNotificationSettings\"")
            && macos.contains("\"block2\""),
        "the macOS target enables the real UNUserNotificationCenter features"
    );
    assert!(
        macos.contains("\"NSBundle\""),
        "the macOS target enables the NSBundle identity check"
    );
    // The plugin guard names the route an app file.
    let guard = include_str!("plugin_guard.rs");
    assert!(
        guard.contains("\"src/notifier/macos_notice.rs\""),
        "the plugin guard guards the macOS route"
    );
    // The Windows route's own public path to the shared table is preserved.
    let tracked = include_str!("../src/notifier/windows_notice/tracked.rs");
    assert!(
        tracked.contains("pub use crate::notifier::notice_routes::Tracked"),
        "the Windows interface rides the shared table, unchanged"
    );
}
