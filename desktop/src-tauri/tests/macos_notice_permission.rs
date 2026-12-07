// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! WI-993's foreground authorization bridge, over the parts that compile
//! and run on every OS (the guard sequence, the single flight, and the
//! honest answers), driven with OWNED stand-ins for the injected read and
//! ask — the same shape `tests/macos_notice.rs` drives the send gate
//! with. The pinned sequence below runs denied → authorized → unknown on
//! the ONE production bridge, and the guard table proves no ask from a
//! locked-off-route, hidden, preference-off, or already-answered call,
//! exactly one OS ask across competing explicit requests (a dialog
//! actually held open mid-test), the transition refusal that releases the
//! flight, and honest post-ask states — a failure never becomes a grant.
//! The concrete Apple ask is `#[cfg(target_os = "macos")]` and compiled
//! for no target here; this file also holds the source-level guards that
//! keep the bridge honest where no macOS compiler can: the real ask named
//! exactly once, in the bridge's own macOS wiring — never in the send
//! route or the command wrappers; the read command's path free of any
//! ask; the pair registered MAIN-only and never on the locked allowlist;
//! the bridge managed by the app's builder; and no constant permission
//! answer, no Terminal borrowing, no shell, SDK tool, desktop probe, poll
//! or sleep anywhere in the bridge's sources. No SDK substitute stands in
//! for a real macOS compile; the owner-side target check is reported
//! separately.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::channel;
use std::sync::{Arc, Mutex};
use std::thread;

use apprafter_desktop::notice_permission::{take_decision, Facts, Foreground};
use apprafter_desktop::ops::SystemClock;
use apprafter_desktop::settings::SettingsStore;
use apprafter_desktop_ipc::{
    NoticePermission, NoticePermissionIntroduction, NoticePermissionOutcome, Settings,
    ALLOWED_WHILE_LOCKED, COMMANDS,
};

fn facts(eligible: bool, visible: bool, os_notify: bool) -> Facts {
    Facts {
        eligible,
        visible,
        os_notify,
    }
}

fn passing_facts() -> Facts {
    facts(true, true, true)
}

/// The stand-in bridge: a stateful reader and a scripted asker, each with
/// its own call counter — the reader answers the shared state, the asker
/// pops its script (an empty script panics: an unexpected ask is the
/// test's failure, never an invented answer).
fn stand_in(
    initial: NoticePermission,
    script: Vec<NoticePermission>,
) -> (
    Foreground,
    Arc<Mutex<NoticePermission>>,
    Arc<AtomicUsize>,
    Arc<AtomicUsize>,
) {
    let state = Arc::new(Mutex::new(initial));
    let script = Arc::new(Mutex::new(script));
    let reads = Arc::new(AtomicUsize::new(0));
    let asks = Arc::new(AtomicUsize::new(0));
    let reader_state = Arc::clone(&state);
    let reader_reads = Arc::clone(&reads);
    let asker_script = Arc::clone(&script);
    let asker_asks = Arc::clone(&asks);
    let bridge = Foreground::new(
        Arc::new(move || {
            reader_reads.fetch_add(1, Ordering::SeqCst);
            *reader_state.lock().unwrap_or_else(|e| e.into_inner())
        }),
        Arc::new(move || {
            asker_asks.fetch_add(1, Ordering::SeqCst);
            let mut held = asker_script.lock().unwrap_or_else(|e| e.into_inner());
            if held.is_empty() {
                panic!("the OS was asked with no scripted answer");
            }
            held.remove(0)
        }),
    );
    (bridge, state, reads, asks)
}

/// THE read contract: fresh per call, every state answered as it is, and
/// never an ask — not for denied, not for authorized, not for an
/// unreadable state, on any input.
#[test]
fn the_read_answers_fresh_and_never_asks() {
    let (bridge, state, _reads, asks) = stand_in(NoticePermission::Denied, Vec::new());
    assert_eq!(bridge.read(), NoticePermission::Denied);
    *state.lock().unwrap_or_else(|e| e.into_inner()) = NoticePermission::Authorized;
    assert_eq!(bridge.read(), NoticePermission::Authorized);
    *state.lock().unwrap_or_else(|e| e.into_inner()) = NoticePermission::Unknown;
    assert_eq!(bridge.read(), NoticePermission::Unknown);
    *state.lock().unwrap_or_else(|e| e.into_inner()) = NoticePermission::Quiet;
    assert_eq!(bridge.read(), NoticePermission::Quiet);
    assert_eq!(
        asks.load(Ordering::SeqCst),
        0,
        "a read never asks, for any state"
    );
}

/// THE guard table: each refused request answers `asked: false` with the
/// actual state, and the OS is never asked. An ineligible route answers
/// `unsupported` without even reading — the same refuse-before-anything-
/// is-read order the send route binds with; a hidden window, a
/// preference-off call, and every already-answered state answer the state
/// they then read.
#[test]
fn each_refused_request_answers_asked_false_with_the_actual_state() {
    let cases: [(
        &str,
        Facts,
        NoticePermission,
        NoticePermissionOutcome,
        usize,
    ); 7] = [
        (
            "an ineligible route",
            facts(false, true, true),
            NoticePermission::NotDetermined,
            NoticePermissionOutcome {
                asked: false,
                state: NoticePermission::Unsupported,
            },
            0,
        ),
        (
            "a hidden window",
            facts(true, false, true),
            NoticePermission::NotDetermined,
            NoticePermissionOutcome {
                asked: false,
                state: NoticePermission::NotDetermined,
            },
            1,
        ),
        (
            "the preference off",
            facts(true, true, false),
            NoticePermission::NotDetermined,
            NoticePermissionOutcome {
                asked: false,
                state: NoticePermission::NotDetermined,
            },
            1,
        ),
        (
            "the OS records denied",
            passing_facts(),
            NoticePermission::Denied,
            NoticePermissionOutcome {
                asked: false,
                state: NoticePermission::Denied,
            },
            1,
        ),
        (
            "already authorized",
            passing_facts(),
            NoticePermission::Authorized,
            NoticePermissionOutcome {
                asked: false,
                state: NoticePermission::Authorized,
            },
            1,
        ),
        (
            "a quiet authorization",
            passing_facts(),
            NoticePermission::Quiet,
            NoticePermissionOutcome {
                asked: false,
                state: NoticePermission::Quiet,
            },
            1,
        ),
        (
            "an unreadable state",
            passing_facts(),
            NoticePermission::Unknown,
            NoticePermissionOutcome {
                asked: false,
                state: NoticePermission::Unknown,
            },
            1,
        ),
    ];
    for (name, facts, state, expected, expected_reads) in cases {
        let (bridge, holder, reads, asks) = stand_in(state, Vec::new());
        *holder.lock().unwrap_or_else(|e| e.into_inner()) = state;
        let outcome = bridge.request(facts, || false);
        assert_eq!(outcome, expected, "{name}");
        assert_eq!(
            asks.load(Ordering::SeqCst),
            0,
            "{name}: the OS was asked over a refusal"
        );
        assert_eq!(
            reads.load(Ordering::SeqCst),
            expected_reads,
            "{name}: the reads taken for this refusal"
        );
    }
}

/// The one call that asks: eligible, visible, preference on, state
/// undetermined — asked once per explicit call, and the OS's own answer
/// carried honestly: authorized, denied, and a failed ask as `unknown`,
/// never converted to a grant.
#[test]
fn the_eligible_undetermined_call_asks_once_and_answers_honestly() {
    for answer in [
        NoticePermission::Authorized,
        NoticePermission::Denied,
        NoticePermission::Unknown,
    ] {
        let (bridge, state, _reads, asks) = stand_in(NoticePermission::NotDetermined, vec![answer]);
        *state.lock().unwrap_or_else(|e| e.into_inner()) = NoticePermission::NotDetermined;
        let outcome = bridge.request(passing_facts(), || false);
        assert_eq!(
            outcome,
            NoticePermissionOutcome {
                asked: true,
                state: answer
            },
            "{answer:?}: the ask's own answer, honestly carried"
        );
        assert_eq!(
            asks.load(Ordering::SeqCst),
            1,
            "{answer:?}: exactly one ask"
        );
    }
}

/// Competing explicit requests ask the OS exactly once: the first ask's
/// dialog is held open mid-test, and every competitor that arrives while
/// it is up answers `asked: false` with the state the OS records
/// meanwhile (still undetermined — the user has not answered), never a
/// prompt of its own and never a fabricated answer. The released first
/// ask carries its own honest answer.
#[test]
fn competing_explicit_requests_ask_the_os_once() {
    let state = Arc::new(Mutex::new(NoticePermission::NotDetermined));
    let asks = Arc::new(AtomicUsize::new(0));
    let reads = Arc::new(AtomicUsize::new(0));
    let (dialog_up, dialog_up_rx) = channel::<()>();
    let (release, release_rx) = channel::<()>();
    // The asker must be `Send + Sync`; a bare receiver is not — the
    // dialog's release rides a mutex-guarded one.
    let release_rx = Mutex::new(release_rx);
    let asker_asks = Arc::clone(&asks);
    let reader_state = Arc::clone(&state);
    let reader_reads = Arc::clone(&reads);
    let bridge = Arc::new(Foreground::new(
        Arc::new(move || {
            reader_reads.fetch_add(1, Ordering::SeqCst);
            *reader_state.lock().unwrap_or_else(|e| e.into_inner())
        }),
        Arc::new(move || {
            asker_asks.fetch_add(1, Ordering::SeqCst);
            let _ = dialog_up.send(());
            release_rx
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .recv()
                .expect("the test releasing the OS dialog");
            NoticePermission::Authorized
        }),
    ));
    let first = {
        let bridge = Arc::clone(&bridge);
        thread::spawn(move || bridge.request(passing_facts(), || false))
    };
    dialog_up_rx
        .recv()
        .expect("the first ask reached the OS and held its dialog open");
    // Two competitors arrive while the dialog is up: both refused without
    // asking, both honest.
    let mut competitors = Vec::new();
    for _ in 0..2 {
        let bridge = Arc::clone(&bridge);
        competitors.push(thread::spawn(move || {
            bridge.request(passing_facts(), || false)
        }));
    }
    for competitor in competitors {
        assert_eq!(
            competitor.join().unwrap(),
            NoticePermissionOutcome {
                asked: false,
                state: NoticePermission::NotDetermined,
            },
            "a competitor waits for nothing and answers the actual state"
        );
    }
    // The flight was reserved BEFORE the permission read: the winner read
    // once to decide, and each competitor read once after failing to
    // reserve — no read ahead of the flight, no second ask.
    assert_eq!(
        reads.load(Ordering::SeqCst),
        3,
        "one deciding read for the flight, one honest read per competitor"
    );
    assert_eq!(
        asks.load(Ordering::SeqCst),
        1,
        "exactly one OS ask across the three competing explicit requests"
    );
    release.send(()).expect("the test releasing the OS dialog");
    assert_eq!(
        first.join().unwrap(),
        NoticePermissionOutcome {
            asked: true,
            state: NoticePermission::Authorized,
        },
        "the first ask carries its own answer"
    );
}

/// A lock or settings transition between the guards and the ask refuses
/// without asking — and RELEASES the single flight, so the refusal's
/// leftover locks out no later honest request: the next request reaches
/// the OS and carries its answer.
#[test]
fn a_refused_transition_leaves_the_flight_free_for_the_next_request() {
    let (bridge, state, _reads, asks) = stand_in(
        NoticePermission::NotDetermined,
        vec![NoticePermission::Authorized],
    );
    *state.lock().unwrap_or_else(|e| e.into_inner()) = NoticePermission::NotDetermined;
    assert!(
        !bridge.request(passing_facts(), || true).asked,
        "the transition refuses the ask"
    );
    assert_eq!(
        asks.load(Ordering::SeqCst),
        0,
        "no OS ask over a transition"
    );
    let outcome = bridge.request(passing_facts(), || false);
    assert_eq!(
        outcome,
        NoticePermissionOutcome {
            asked: true,
            state: NoticePermission::Authorized,
        },
        "the next request asks — the flight was released"
    );
    assert_eq!(asks.load(Ordering::SeqCst), 1);
}

/// A stale read never wins: the flight's own read said `not_determined`,
/// but the OS recorded a decision while the ask was being prepared (the
/// stand-in reader flips the state to denied AFTER answering) — the ask
/// still goes out (the read was honest at its moment), and the answer
/// carried is the ASK's own, `denied`: never the stale read, never a
/// duplicate ask, never a grant.
#[test]
fn a_read_stale_by_ask_time_trusts_the_ask_s_own_answer() {
    let state = Arc::new(Mutex::new(NoticePermission::NotDetermined));
    let asks = Arc::new(AtomicUsize::new(0));
    let asker_asks = Arc::clone(&asks);
    let reader_state = Arc::clone(&state);
    let bridge = Foreground::new(
        Arc::new(move || {
            let current = *reader_state.lock().unwrap_or_else(|e| e.into_inner());
            // The OS recorded its decision right after this read: the
            // answer is stale the moment it is returned.
            *reader_state.lock().unwrap_or_else(|e| e.into_inner()) = NoticePermission::Denied;
            current
        }),
        Arc::new(move || {
            asker_asks.fetch_add(1, Ordering::SeqCst);
            // An already-determined request is answered at once, with no
            // dialog: the OS's own record, denied.
            NoticePermission::Denied
        }),
    );
    let outcome = bridge.request(passing_facts(), || false);
    assert_eq!(
        outcome,
        NoticePermissionOutcome {
            asked: true,
            state: NoticePermission::Denied,
        },
        "the ask's own answer, carried whole over the stale read"
    );
    assert_eq!(
        asks.load(Ordering::SeqCst),
        1,
        "exactly one ask, no duplicate"
    );
}

/// The window's visibility is re-asked at the last check, alongside the
/// lock and the preference: a window that hid while the permission read
/// ran refuses the ask — honestly, without asking the OS, and with the
/// flight released for the next honest request.
#[test]
fn a_late_visibility_loss_refuses_the_ask_and_releases_the_flight() {
    let (bridge, state, reads, asks) = stand_in(
        NoticePermission::NotDetermined,
        vec![NoticePermission::Authorized],
    );
    *state.lock().unwrap_or_else(|e| e.into_inner()) = NoticePermission::NotDetermined;
    // The read passed; the window hid before the ask: no prompt.
    let outcome = bridge.request(passing_facts(), || true);
    assert_eq!(
        outcome,
        NoticePermissionOutcome {
            asked: false,
            state: NoticePermission::NotDetermined,
        },
        "the late visibility loss answers the actual state"
    );
    assert_eq!(
        asks.load(Ordering::SeqCst),
        0,
        "no OS ask over a hidden window"
    );
    // The flight was released: the next honest request asks.
    let outcome = bridge.request(passing_facts(), || false);
    assert_eq!(
        outcome,
        NoticePermissionOutcome {
            asked: true,
            state: NoticePermission::Authorized,
        },
        "the next request asks — the flight was released"
    );
    assert_eq!(asks.load(Ordering::SeqCst), 1);
    // Reads: each request's deciding read, plus the refusal's own honest
    // answer read (the second request's deciding read is its only one).
    assert_eq!(reads.load(Ordering::SeqCst), 3);
}

/// The WI-997 take's real native decision, over the stand-in bridge and a
/// REAL store in an owned tempdir — the very [`take_decision`] the
/// command body runs, with stand-ins standing in for the OS read only.
/// No webview, no React: the shell itself refuses an ineligible route, a
/// hidden main window, the preference off, any OS state but
/// `not_determined`, and a fact that moves after the delayed read —
/// and claims the offer, once per installation, only when everything
/// holds, with the osNotify fact re-read inside the store's writer lock.

/// A fresh store over an owned directory: the settings the decision
/// claims into (`osNotify` on by default), and the file a restart reads.
fn fresh_store() -> (tempfile::TempDir, SettingsStore) {
    let dir = tempfile::tempdir().unwrap();
    let store = SettingsStore::load(dir.path(), &SystemClock);
    (dir, store)
}

#[test]
fn the_take_claims_once_for_an_eligible_not_determined_unlock_and_persists_the_claim() {
    let (_dir, store) = fresh_store();
    let (bridge, _state, reads, asks) = stand_in(NoticePermission::NotDetermined, Vec::new());
    let answer = take_decision(
        &bridge,
        passing_facts(),
        || store.offer_notice_permission_introduction(),
        || false,
    )
    .unwrap();
    assert_eq!(
        answer,
        NoticePermissionIntroduction {
            show_introduction: true
        },
        "THIS call durably claimed the offer"
    );
    assert!(store.notice_permission_introduction_offered());
    assert_eq!(store.get().os_notify, true, "osNotify untouched");
    // The restart: a fresh store over the same directory keeps the claim,
    // and the next take — same eligible facts — claims nothing.
    let reloaded = SettingsStore::load(_dir.path(), &SystemClock);
    assert!(reloaded.notice_permission_introduction_offered());
    let answer = take_decision(
        &bridge,
        passing_facts(),
        || reloaded.offer_notice_permission_introduction(),
        || false,
    )
    .unwrap();
    assert_eq!(
        answer,
        NoticePermissionIntroduction {
            show_introduction: false
        },
        "already claimed: the webview introduces nothing"
    );
    // One deciding read per take; the OS was never asked — the stand-in's
    // empty ask script would have panicked.
    assert_eq!(reads.load(Ordering::SeqCst), 2);
    assert_eq!(asks.load(Ordering::SeqCst), 0);
}

#[test]
fn the_take_refuses_a_hidden_main_the_preference_off_or_an_ineligible_route_before_anything_is_read(
) {
    for (what, these_facts) in [
        ("a hidden main window", facts(true, false, true)),
        ("the preference off", facts(true, true, false)),
        ("an unsupported route or bundle", facts(false, true, true)),
    ] {
        let (_dir, store) = fresh_store();
        let (bridge, _state, reads, asks) = stand_in(NoticePermission::NotDetermined, Vec::new());
        let answer = take_decision(
            &bridge,
            these_facts,
            || store.offer_notice_permission_introduction(),
            || false,
        )
        .unwrap();
        assert_eq!(
            answer,
            NoticePermissionIntroduction {
                show_introduction: false
            },
            "{what}"
        );
        assert!(
            !store.notice_permission_introduction_offered(),
            "{what}: nothing was written"
        );
        assert_eq!(
            reads.load(Ordering::SeqCst),
            0,
            "{what}: refused before anything was read"
        );
        assert_eq!(asks.load(Ordering::SeqCst), 0, "{what}: never asked");
    }
}

#[test]
fn the_take_refuses_any_os_state_but_not_determined_and_never_asks() {
    for state in [
        NoticePermission::Denied,
        NoticePermission::Authorized,
        NoticePermission::Quiet,
        NoticePermission::Unknown,
        NoticePermission::Unsupported,
    ] {
        let (_dir, store) = fresh_store();
        let (bridge, _state, reads, asks) = stand_in(state, Vec::new());
        let answer = take_decision(
            &bridge,
            passing_facts(),
            || store.offer_notice_permission_introduction(),
            || false,
        )
        .unwrap();
        assert_eq!(
            answer,
            NoticePermissionIntroduction {
                show_introduction: false
            },
            "{state:?}: already answered — no introduction, no claim"
        );
        assert!(!store.notice_permission_introduction_offered(), "{state:?}");
        assert_eq!(
            reads.load(Ordering::SeqCst),
            1,
            "{state:?}: the deciding read"
        );
        assert_eq!(
            asks.load(Ordering::SeqCst),
            0,
            "{state:?}: the OS was never asked"
        );
    }
}

/// The mutable facts are re-asked after the possibly delayed read: a
/// window that hid or a lock refuses the claim — the claim closure never
/// runs at all.
#[test]
fn a_fact_that_moves_after_the_delayed_read_refuses_the_claim() {
    let (_dir, store) = fresh_store();
    let (bridge, _state, reads, asks) = stand_in(NoticePermission::NotDetermined, Vec::new());
    let answer = take_decision(
        &bridge,
        passing_facts(),
        || panic!("the claim ran past a refused transition"),
        || true,
    )
    .unwrap();
    assert_eq!(
        answer,
        NoticePermissionIntroduction {
            show_introduction: false
        }
    );
    assert!(!store.notice_permission_introduction_offered());
    assert_eq!(reads.load(Ordering::SeqCst), 1);
    assert_eq!(asks.load(Ordering::SeqCst), 0);
}

/// The osNotify fact is re-read INSIDE the store's writer lock: a save
/// that lands while the read ran — the preference off by the time the
/// claim's lock holds — refuses the claim without writing anything.
#[test]
fn a_preference_that_turns_off_before_the_claim_refuses_inside_the_writer_lock() {
    let (_dir, store) = fresh_store();
    let (bridge, _state, _reads, asks) = stand_in(NoticePermission::NotDetermined, Vec::new());
    let answer = take_decision(
        &bridge,
        passing_facts(),
        || {
            // The save that lands "while the read ran".
            store
                .set(Settings {
                    os_notify: false,
                    ..Settings::default()
                })
                .unwrap();
            store.offer_notice_permission_introduction()
        },
        || false,
    )
    .unwrap();
    assert_eq!(
        answer,
        NoticePermissionIntroduction {
            show_introduction: false
        },
        "the in-lock osNotify re-read refused the claim"
    );
    assert!(!store.notice_permission_introduction_offered(), "no marker");
    assert!(!store.get().os_notify);
    assert_eq!(asks.load(Ordering::SeqCst), 0);
}

/// An erroring claim stays the error it is — a degraded settings file
/// refuses to be written over — and nothing is marked: the caller stays
/// silent, and no false positive is possible.
#[test]
fn an_erroring_claim_stays_the_error_and_marks_nothing() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("dir");
    std::fs::write(&dir, "x").unwrap();
    let store = SettingsStore::load(&dir, &SystemClock);
    let (bridge, _state, _reads, asks) = stand_in(NoticePermission::NotDetermined, Vec::new());
    let result = take_decision(
        &bridge,
        passing_facts(),
        || store.offer_notice_permission_introduction(),
        || false,
    );
    assert!(result.is_err(), "{result:?}");
    assert!(!store.notice_permission_introduction_offered());
    assert_eq!(asks.load(Ordering::SeqCst), 0);
}

/// The honesty guards no macOS compiler could check here, read from the
/// bridge's sources: the real ask named exactly once, in the bridge's own
/// macOS wiring — never in the send route the background cycle drives,
/// never in the command wrappers; the read command's body free of any
/// ask; the pair registered on the app's handler and the bridge managed
/// by the builder; the registry holds both commands and the locked
/// allowlist holds neither; and no constant permission answer, no
/// Terminal borrowing helper, no shell, SDK tool or desktop probe, no
/// poll or sleep anywhere in the bridge's sources.
#[test]
fn the_bridge_s_sources_stay_honest() {
    let bridge = include_str!("../src/notice_permission.rs");
    let commands = include_str!("../src/commands.rs");
    let app = include_str!("../src/app.rs");
    let send_route = include_str!("../src/notifier/macos_notice.rs");

    // The real ask lives exactly once, in the bridge's macOS wiring.
    assert_eq!(
        bridge
            .matches("requestAuthorizationWithOptions_completionHandler")
            .count(),
        1,
        "the real ask is named exactly once, in the bridge's own wiring"
    );
    for (file, src) in [("commands.rs", commands), ("macos_notice.rs", send_route)] {
        assert!(
            !src.contains("requestAuthorizationWithOptions"),
            "{file} names the real ask"
        );
        assert!(
            !src.contains(".requestAuthorization"),
            "{file} names an ask"
        );
    }

    // The read command's body never reaches the ask: it calls the read,
    // not the request, and its wrapper holds no ask path.
    let read_start = commands
        .find("pub async fn notice_permission_read")
        .expect("the read command is registered in commands.rs");
    let request_start = commands
        .find("pub async fn notice_permission_request")
        .expect("the request command is registered in commands.rs");
    assert!(read_start < request_start, "the read precedes the request");
    let read_body = &commands[read_start..request_start];
    assert!(
        !read_body.contains("request_foreground"),
        "the read command's body reaches the ask"
    );
    assert!(
        read_body.contains("read_foreground"),
        "the read command's body calls the read"
    );

    // The wrapper trio, MAIN-only by the same label check the tray
    // handshake uses — the pair (WI-993) and the introduction take beside
    // them (WI-997), which answers the store's own marker and must never
    // reach the read or the ask.
    for command in [
        "notice_permission_read",
        "notice_permission_request",
        "notice_permission_introduction_take",
    ] {
        let start = commands
            .find(&format!("pub async fn {command}"))
            .expect("the command wrapper exists");
        let body_end = commands[start..]
            .find("}")
            .map(|end| start + end)
            .expect("the wrapper's body ends");
        let body = &commands[start..body_end];
        assert!(
            body.contains("crate::window::MAIN"),
            "{command} is MAIN-only"
        );
        assert!(
            body.contains("main_only()"),
            "{command} refuses a foreign webview with the codeless safe word"
        );
    }
    // The take's body reaches only the store: no read, no ask, no OS
    // service — the marker is persistence alone.
    let take_start = commands
        .find("pub async fn notice_permission_introduction_take")
        .expect("the take command is registered in commands.rs");
    let take_end = commands[take_start..]
        .find("\n#[cfg(test)]")
        .map(|end| take_start + end)
        .unwrap_or(commands.len());
    let take_body = &commands[take_start..take_end];
    assert!(
        take_body.contains("take_introduction"),
        "the take command's body calls the store's offer"
    );
    assert!(
        !take_body.contains("request_foreground") && !take_body.contains("read_foreground"),
        "the take command's body reaches the read or the ask"
    );

    // The app registers the pair and manages the bridge.
    assert!(
        app.contains("commands::notice_permission_read")
            && app.contains("commands::notice_permission_request"),
        "the app registers the pair"
    );
    assert!(
        app.contains("Foreground::platform()"),
        "the app's builder manages the platform bridge"
    );

    // The registry holds the pair; the locked allowlist holds neither.
    assert!(COMMANDS.contains(&"notice_permission_read"));
    assert!(COMMANDS.contains(&"notice_permission_request"));
    assert!(!ALLOWED_WHILE_LOCKED.contains(&"notice_permission_read"));
    assert!(!ALLOWED_WHILE_LOCKED.contains(&"notice_permission_request"));
    // The introduction take (WI-997) rides the same registry: registered,
    // and never answered while locked — the offer belongs to the same
    // mounted, unlocked window as the pair.
    assert!(COMMANDS.contains(&"notice_permission_introduction_take"));
    assert!(!ALLOWED_WHILE_LOCKED.contains(&"notice_permission_introduction_take"));

    // No constant permission answer, no Terminal borrowing, no shell, no
    // SDK tool, no desktop probe, no poll, no sleep: the bridge asks the
    // OS through its own callbacks and reads through the route's.
    for banned in [
        ".permission_state",
        "PermissionState",
        "set_application",
        "get_bundle_identifier",
        "std::process",
        "Command::new",
        "osascript",
        "xcrun",
        "codesign",
        "pluginkit",
        "::sleep(",
        "loop {",
    ] {
        assert!(!bridge.contains(banned), "the bridge names {banned}");
    }
}
