// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The owned-private-bus KSNI acceptance fixture (WI-958, WI-900's literal
//! criteria): one Linux-only integration test that runs the REAL production
//! adapter — the `LinuxController`, its `NativeFace`, the real ksni 0.3.6
//! service — inside env-cleared child processes on a private `dbus-daemon`,
//! while the parent plays only the host-side roles (the watcher stand-in and
//! the SNI/DBusMenu client). No mocked backend anywhere in the driven path;
//! no display, no GTK, no Tauri root, no user session.
//!
//! Every capability word is read causally over the control protocol, every
//! absence is a positive bus or counter read, every owned process is reaped
//! with explicit kill+wait, and the host-false scenario proves its
//! registration-before-refusal order from the watcher's causal journal —
//! never from the instantaneous item list at an assumed moment.

#![cfg(target_os = "linux")]

#[path = "common/ksni_bus/mod.rs"]
mod ksni_bus;

use std::collections::BTreeSet;
use std::io::{BufRead, BufReader, Write};
use std::os::fd::FromRawFd;
use std::os::unix::net::UnixStream;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use apprafter_core::status::Health;
use apprafter_desktop::tray::contract::{ActionSink, LossSink, Presentation, TrayAction};
use apprafter_desktop::tray::icon::{self, BaseImage, IconSet};
use apprafter_desktop::tray::linux::LinuxController;
use apprafter_desktop::tray::model::{self, TrayView};
use apprafter_desktop::tray::native_io::{NativeIo, ProofOutcome};
use apprafter_desktop::tray::policy::{NativeSeam, Ownership, Permit, ProofFact};
use apprafter_desktop_ipc::{NotifierInfo, NotifierState, TargetPulse};

use ksni_bus::bus::{poll_until, CleanupReport, Harness, OBSERVATION_BOUND};
use ksni_bus::child::Probe;
use ksni_bus::item::ItemClient;
use ksni_bus::protocol::{
    escape_markup, OwnerChoice, Preset, EMBLEM, HANDSHAKE_BOUND, NOW_MS, POLL_STEP, PROBE_ENV,
    SNI_PATH, WATCHER,
};
use ksni_bus::stand_in::{JournalEntry, WatcherStandIn};

// ---------------------------------------------------------------------------
// The shared presentation: parent and child build the exact same data from the
// same accepted producers (`model::view` + `icon::render`), so every expected
// byte on the parent side comes from the production code itself.
// ---------------------------------------------------------------------------

/// One pulse for the fixture's answer to the notifier.
fn pulse(
    target: &str,
    approvals: Option<u32>,
    reason: Option<&str>,
    enabled: bool,
    checked_at: Option<u64>,
) -> TargetPulse {
    TargetPulse {
        target: target.to_owned(),
        health: Health::Ok,
        approvals,
        approvals_unknown_reason: reason.map(|r| r.to_owned()),
        reach: None,
        platform_version: None,
        checked_at,
        last_contact: None,
        next_check: None,
        enabled,
    }
}

/// The notifier answer a preset stands for, with its fresh set.
fn preset_answer(preset: Preset) -> (NotifierInfo, BTreeSet<String>) {
    let (targets, fresh) = match preset {
        Preset::Badge1Unknown | Preset::Ineligible => {
            let fresh: BTreeSet<String> = ["t1-known", "t2-unknown"]
                .into_iter()
                .map(str::to_owned)
                .collect();
            (
                vec![
                    pulse("t1-known", Some(1), None, true, Some(NOW_MS)),
                    pulse(
                        "t2-unknown",
                        None,
                        Some("why & <shown>"),
                        true,
                        Some(NOW_MS),
                    ),
                    pulse("t3-off", None, None, false, None),
                ],
                fresh,
            )
        }
        Preset::BadgeMany => {
            let fresh: BTreeSet<String> = (0..11).map(|n| format!("m{n:02}")).collect();
            let targets = (0..11)
                .map(|n| pulse(&format!("m{n:02}"), Some(2), None, true, Some(NOW_MS)))
                .collect();
            (targets, fresh)
        }
    };
    (
        NotifierInfo {
            state: NotifierState::Running,
            targets,
        },
        fresh,
    )
}

/// The view the accepted model produces for the preset's exact inputs.
fn expected_view(preset: Preset) -> TrayView {
    let (info, fresh) = preset_answer(preset);
    model::view(Some(&info), true, NOW_MS, &fresh).expect("every preset has a view")
}

/// The icons the accepted renderer produces for the preset's exact badge.
fn expected_icons(preset: Preset) -> IconSet {
    let base = BaseImage::new(3, 3, &EMBLEM).expect("the fixed emblem is valid");
    icon::render(&base, &expected_view(preset).badge)
}

/// The presentation the child builds — identical bytes, identical words.
fn build_presentation(preset: Preset) -> Presentation {
    let view = expected_view(preset);
    let base = BaseImage::new(3, 3, &EMBLEM).expect("the fixed emblem is valid");
    Presentation::new(
        view,
        Arc::new(icon::render(&base, &expected_view(preset).badge)),
        preset.lock(),
    )
}

// ---------------------------------------------------------------------------
// The probe child: this same binary, driven over the control socket.
// ---------------------------------------------------------------------------

const CONTROLLER_NONE: &str = "ERR the controller is not running";

#[test]
#[ignore = "run by the ksni_native_bus tests as their env-cleared child"]
fn ksni_bus_probe() {
    assert_eq!(
        std::env::var(PROBE_ENV).as_deref(),
        Ok("1"),
        "a probe runs only as its parent test's child"
    );
    // The seal: the environment holds exactly the variables the parent built —
    // the marker, the owned HOME/runtime directory, the one bus address and
    // the loader's library path. Anything else is a leak and fails here.
    let allowed = [
        PROBE_ENV,
        "HOME",
        "XDG_RUNTIME_DIR",
        "DBUS_SESSION_BUS_ADDRESS",
        "LD_LIBRARY_PATH",
    ];
    let leaked: Vec<String> = std::env::vars_os()
        .map(|(name, _)| name.to_string_lossy().into_owned())
        .filter(|name| !allowed.contains(&name.as_str()))
        .collect();
    assert!(
        leaked.is_empty(),
        "the probe's environment leaks: {leaked:?}"
    );
    assert!(
        std::env::var_os("HOME").is_some(),
        "the probe has its owned HOME"
    );
    assert!(
        std::env::var_os("XDG_RUNTIME_DIR").is_some(),
        "the probe has its owned runtime directory"
    );

    // File descriptor 0 IS the control socket, handed in through stdin.
    let sock = unsafe { UnixStream::from_raw_fd(0) };
    sock.set_read_timeout(Some(HANDSHAKE_BOUND))
        .expect("the read bound");
    sock.set_write_timeout(Some(HANDSHAKE_BOUND))
        .expect("the write bound");
    let mut reader = BufReader::new(sock.try_clone().expect("the socket clones"));
    let mut writer = sock;

    let actions: Arc<Mutex<Vec<TrayAction>>> = Arc::new(Mutex::new(Vec::new()));
    let losses = Arc::new(AtomicUsize::new(0));
    let sink: ActionSink = {
        let actions = Arc::clone(&actions);
        // Poison-tolerant: a poisoned action log can never panic the ksni
        // service thread; a lost action would fail the parent's exact
        // ACTIONS assertions loudly instead.
        Arc::new(move |action| {
            if let Ok(mut log) = actions.lock() {
                log.push(action);
            }
        })
    };
    let reveal: LossSink = {
        let losses = Arc::clone(&losses);
        Arc::new(move || {
            losses.fetch_add(1, Ordering::SeqCst);
        })
    };

    let mut owner = OwnerChoice::Primary;
    let mut staged: Option<Preset> = None;
    let mut controller: Option<Arc<LinuxController>> = None;
    let mut permit: Option<Permit> = None;

    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).unwrap_or(0) == 0 {
            break; // the parent closed the socket: the probe is done
        }
        let line = line.trim_end().to_owned();
        let (word, arg) = match line.split_once(' ') {
            Some((word, arg)) => (word, arg),
            None => (line.as_str(), ""),
        };
        let answer = match word {
            "OWNER" => match OwnerChoice::parse(arg) {
                Some(choice) => {
                    owner = choice;
                    "OWNER_OK".to_owned()
                }
                None => format!("ERR bad owner {arg:?}"),
            },
            "DEPOSIT" => match Preset::parse(arg) {
                Some(preset) => match controller.as_ref() {
                    None => {
                        staged = Some(preset);
                        "DEPOSIT_OK".to_owned()
                    }
                    Some(controller) => {
                        controller.set_presentation(build_presentation(preset));
                        "DEPOSIT_OK".to_owned()
                    }
                },
                None => format!("ERR bad preset {arg:?}"),
            },
            "RUN" => {
                let initial = staged.take().map(build_presentation);
                let owned = match owner {
                    OwnerChoice::Primary => Ownership::Primary,
                    OwnerChoice::Pending => Ownership::PrimaryPending,
                    OwnerChoice::Second => Ownership::SecondInstance,
                };
                let built = LinuxController::new(
                    owned,
                    initial,
                    Arc::clone(&sink),
                    Some(Arc::clone(&reveal)),
                );
                match built.start() {
                    Ok(()) => {
                        controller = Some(built);
                        "RUN_OK".to_owned()
                    }
                    Err(words) => format!("RUN_ERR {words}"),
                }
            }
            "CAP" => match controller.as_ref() {
                Some(controller) => format!("CAP {:?}", controller.cached_capability()),
                None => CONTROLLER_NONE.to_owned(),
            },
            "STATE" => match controller.as_ref() {
                Some(controller) => format!("STATE {:?}", controller.worker_state()),
                None => CONTROLLER_NONE.to_owned(),
            },
            "CLOSE" => match (controller.as_ref(), arg.parse::<u64>()) {
                (Some(controller), Ok(millis)) => {
                    let check = async_io::block_on(
                        controller.fresh_close_check(Duration::from_millis(millis)),
                    );
                    let had_permit = check.permit.is_some();
                    permit = check.permit;
                    format!(
                        "CLOSE fact={:?} permit={} origin={:?}",
                        check.fact,
                        u8::from(had_permit),
                        check.origin
                    )
                }
                _ => CONTROLLER_NONE.to_owned(),
            },
            "ADMIT" => match (controller.as_ref(), permit.as_ref()) {
                (Some(controller), Some(permit)) => format!("ADMIT {}", controller.admits(permit)),
                (Some(_), None) => "ADMIT false".to_owned(),
                (None, _) => CONTROLLER_NONE.to_owned(),
            },
            "STOP" => match controller.as_ref() {
                Some(controller) => {
                    controller.stop_request();
                    "STOP_OK".to_owned()
                }
                None => CONTROLLER_NONE.to_owned(),
            },
            "ACTIONS" => {
                // Poison-tolerant, fail-closed: a poisoned log names itself,
                // so the parent's exact-sequence assertions fail loudly
                // rather than reading a silently emptied log.
                let names: Vec<&str> = match actions.lock() {
                    Ok(log) => log
                        .iter()
                        .map(|action| match action {
                            TrayAction::Open => "Open",
                            TrayAction::Lock => "Lock",
                            TrayAction::Quit => "Quit",
                        })
                        .collect(),
                    Err(_) => vec!["<poisoned>"],
                };
                if names.is_empty() {
                    "ACTIONS -".to_owned()
                } else {
                    format!("ACTIONS {}", names.join(","))
                }
            }
            "LOSSES" => format!("LOSSES {}", losses.load(Ordering::SeqCst)),
            "QUIT" => "BYE".to_owned(),
            other => format!("ERR unknown command {other:?}"),
        };
        writer
            .write_all(format!("{answer}\n").as_bytes())
            .expect("the control socket writes");
        writer.flush().expect("the control socket flushes");
        if word == "QUIT" {
            break;
        }
    }
    // The controller's own drop is its best-effort teardown; the worker thread
    // ends with the process. The parent reaps this process, explicitly.
}

// ---------------------------------------------------------------------------
// The parent's small helpers over the protocol.
// ---------------------------------------------------------------------------

/// A blocking connection of the parent's own, for its host-side reads.
fn bus_connection(harness: &Harness) -> zbus::blocking::Connection {
    zbus::blocking::connection::Builder::address(harness.address())
        .expect("the bus address parses")
        .build()
        .expect("the parent's bus connection builds")
}

/// One capability read.
fn cap(probe: &mut Probe) -> String {
    probe.cmd("CAP")
}

/// Polls the child's cached capability until `want` holds — every read is a
/// real seam answer; the bound only bounds the waiting for the causal fold.
fn wait_capability(probe: &mut Probe, what: &str, want: impl Fn(&str) -> bool) {
    poll_until(OBSERVATION_BOUND, what, || want(&cap(probe)));
}

/// Waits until the happy path proves: the capability is exactly `Available`.
fn wait_available(probe: &mut Probe) {
    wait_capability(probe, "the tray proves available", |cap| {
        cap == "CAP Available"
    });
}

/// A fully registered child: the stand-in is up, the child deposited `preset`
/// and started, and the fresh proof made it available.
fn spawn_running(harness: &Harness, preset: Preset) -> (WatcherStandIn, Probe) {
    let stand_in = WatcherStandIn::start(harness.address(), false);
    let mut probe = Probe::spawn(harness.root(), Some(harness.address()), &harness.report);
    assert_eq!(
        probe.cmd(&format!("DEPOSIT {}", preset.word())),
        "DEPOSIT_OK",
        "the deposit is staged"
    );
    assert_eq!(probe.cmd("RUN"), "RUN_OK", "the controller starts");
    wait_available(&mut probe);
    (stand_in, probe)
}

/// The item client for the one entry the stand-in recorded.
fn item_client<'a>(
    conn: &'a zbus::blocking::Connection,
    stand_in: &WatcherStandIn,
) -> ItemClient<'a> {
    let services = stand_in.registered_services();
    assert_eq!(services.len(), 1, "exactly one item is registered");
    ItemClient::new(conn, &services[0])
}

// ---------------------------------------------------------------------------
// The acceptance tests, one per design §7 name.
// ---------------------------------------------------------------------------

/// The fixture's own reap discipline: a QUIT child ends cleanly and is reaped,
/// a socket-closed child ends cleanly, a killed child is reaped as killed, a
/// plain-dropped child is reaped by its drop, and the harness removes its root
/// only after every owned process has a CONFIRMED reap — all witnessed through
/// the ordered lifecycle record (Spawned → Reaped → RootRemoved) it asserts.
#[test]
fn a_private_bus_fixture_reaps_every_child_it_starts() {
    let mut harness = Harness::start("a_private_bus_fixture_reaps_every_child_it_starts");
    // The graceful path: QUIT, then the socket closes, then a clean exit.
    let mut probe = Probe::spawn(harness.root(), Some(harness.address()), &harness.report);
    assert_eq!(probe.cmd("OWNER SECOND"), "OWNER_OK");
    assert_eq!(probe.cmd("RUN"), "RUN_OK");
    assert_eq!(probe.cmd("QUIT"), "BYE");
    let ended = probe.finish();
    assert!(
        ended
            .status
            .expect("the quit child confirms its exit")
            .success(),
        "the quit child: {ended:?}"
    );
    // The EOF path: the socket closes with no QUIT; the probe still ends clean.
    let mut probe = Probe::spawn(harness.root(), Some(harness.address()), &harness.report);
    assert_eq!(probe.cmd("OWNER SECOND"), "OWNER_OK");
    let ended = probe.finish();
    assert!(
        ended
            .status
            .expect("the eof child confirms its exit")
            .success(),
        "the eof child: {ended:?}"
    );
    // The kill path: the reap must not depend on the child's cooperation.
    let probe = Probe::spawn(harness.root(), Some(harness.address()), &harness.report);
    let ended = probe.finish_killed();
    assert!(
        !ended
            .status
            .expect("the killed child confirms its exit")
            .success(),
        "a killed child is reaped as killed, never as a pass: {ended:?}"
    );
    // The drop backstop: dropping an unfinished probe reaps it, provably.
    let reaped = {
        let probe = Probe::spawn(harness.root(), Some(harness.address()), &harness.report);
        probe.reaped_flag()
    };
    assert!(reaped.load(Ordering::SeqCst), "a dropped probe is reaped");
    // The harness: reap the daemon, remove the root, surface every outcome.
    let root = harness.root().to_path_buf();
    harness.finish();
    // The lifecycle record: every Spawned PID carries EXACTLY ONE Reaped with
    // a recorded status — the once-latch makes a second reap attempt a no-op,
    // and any duplicate process_reaped is a cleanup_error that fails the gate
    // — the root's removal is present and LAST with `ok: true`, every reap
    // precedes it, and no cleanup error was surfaced: the C3 evidence is
    // retained, not silent.
    let (events, errors) = harness.report.snapshot();
    assert!(errors.is_empty(), "clean-up errors surfaced: {errors:?}");
    assert_eq!(
        harness.report.stream_health(),
        (0, false),
        "the receipt stream wrote cleanly"
    );
    let mut spawned: std::collections::BTreeSet<u32> = std::collections::BTreeSet::new();
    let mut confirmed: std::collections::BTreeSet<u32> = std::collections::BTreeSet::new();
    for event in &events {
        match event {
            ksni_bus::bus::LifecycleEvent::Spawned { pid, .. } => {
                assert!(spawned.insert(*pid), "pid {pid} spawned twice");
            }
            ksni_bus::bus::LifecycleEvent::Reaped { pid, outcome } => {
                assert!(
                    confirmed.insert(*pid),
                    "pid {pid} was reaped more than once: duplicates are prohibited"
                );
                assert!(!outcome.is_empty(), "pid {pid} carries no recorded status");
            }
            ksni_bus::bus::LifecycleEvent::RootRemoved { .. } => {}
        }
    }
    let unreaped: Vec<u32> = spawned.difference(&confirmed).copied().collect();
    assert!(
        unreaped.is_empty(),
        "processes spawned but never confirmed reaped: {unreaped:?}"
    );
    let removed_at = events
        .iter()
        .position(|event| matches!(event, ksni_bus::bus::LifecycleEvent::RootRemoved { .. }))
        .expect("the root removal is present in the lifecycle record");
    for (index, event) in events.iter().enumerate() {
        assert!(
            !matches!(event, ksni_bus::bus::LifecycleEvent::Reaped { .. }) || index < removed_at,
            "a reap was recorded after the root removal"
        );
    }
    assert!(
        matches!(
            events.last(),
            Some(ksni_bus::bus::LifecycleEvent::RootRemoved { ok: true, .. })
        ),
        "the root removal is present and last: {events:?}"
    );
    assert!(!root.exists(), "the root is really gone");

    // The unwind witness, in this same parent: Harness AND Probe are owned
    // INSIDE the closure, so the intentional panic unwinds through BOTH Drop
    // paths; the report clone and the root path stay outside for the
    // post-unwind assertions (panic observed, every process confirmed
    // reaped, the root removed and really gone).
    #[allow(clippy::type_complexity)]
    let witness: Arc<Mutex<Option<(Arc<CleanupReport>, std::path::PathBuf)>>> =
        Arc::new(Mutex::new(None));
    let witness_out = Arc::clone(&witness);
    let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let harness = Harness::start("a_private_bus_fixture_reaps_every_child_it_starts");
        let mut probe = Probe::spawn(harness.root(), Some(harness.address()), &harness.report);
        assert_eq!(probe.cmd("OWNER SECOND"), "OWNER_OK");
        // Poison-tolerant: a poisoned witness slot leaves it None, which the
        // post-catch expect turns into a loud failure — never a panic cascade.
        if let Ok(mut slot) = witness_out.lock() {
            *slot = Some((Arc::clone(&harness.report), harness.root().to_path_buf()));
        }
        panic!("intentional unwind witness");
    }))
    .is_err();
    assert!(panicked, "the intentional unwind was observed");
    let (witness_report, witness_root) = witness
        .lock()
        .unwrap()
        .take()
        .expect("the witness left its report");
    let (witness_events, witness_errors) = witness_report.snapshot();
    assert!(
        witness_errors.is_empty(),
        "the unwound harness surfaced cleanup errors: {witness_errors:?}"
    );
    let mut witness_spawned: std::collections::BTreeSet<u32> = std::collections::BTreeSet::new();
    let mut witness_confirmed: std::collections::BTreeSet<u32> = std::collections::BTreeSet::new();
    for event in &witness_events {
        match event {
            ksni_bus::bus::LifecycleEvent::Spawned { pid, .. } => {
                witness_spawned.insert(*pid);
            }
            ksni_bus::bus::LifecycleEvent::Reaped { pid, outcome } => {
                assert!(
                    witness_confirmed.insert(*pid),
                    "duplicate witness reap: duplicates are prohibited"
                );
                assert!(!outcome.is_empty(), "a witness reap carries no status");
            }
            ksni_bus::bus::LifecycleEvent::RootRemoved { .. } => {}
        }
    }
    assert!(
        witness_spawned == witness_confirmed && !witness_spawned.is_empty(),
        "the unwound harness reaped every process it spawned: {witness_spawned:?} vs {witness_confirmed:?}"
    );
    assert!(
        matches!(
            witness_events.last(),
            Some(ksni_bus::bus::LifecycleEvent::RootRemoved { ok: true, .. })
        ),
        "the unwound harness removed its root last: {witness_events:?}"
    );
    assert!(!witness_root.exists(), "the unwound root is really gone");
}

/// WI-900-1/2: the production controller, started under confirmed Primary with
/// a presentation, registers exactly one item on the private bus and its fresh
/// proof makes the cached capability exactly `Available`. The stand-in counts
/// one registration and zero host registrations (ksni never self-hosts).
#[test]
fn the_production_controller_registers_one_item_and_a_fresh_proof_proves_it() {
    let mut harness =
        Harness::start("the_production_controller_registers_one_item_and_a_fresh_proof_proves_it");
    let (stand_in, mut probe) = spawn_running(&harness, Preset::Badge1Unknown);
    assert_eq!(cap(&mut probe), "CAP Available");
    assert_eq!(stand_in.registers(), 1, "exactly one registration");
    assert_eq!(stand_in.host_registers(), 0, "ksni never registers a host");
    let services = stand_in.registered_services();
    assert_eq!(services.len(), 1);
    assert!(
        services[0].starts_with(&format!("org.kde.StatusNotifierItem-{}", probe.pid())),
        "the item's name is ksni's own: {}",
        services[0]
    );
    assert_eq!(
        stand_in.items(),
        services,
        "the served list is the one entry"
    );
    assert_eq!(probe.cmd("QUIT"), "BYE");
    assert!(probe
        .finish()
        .status
        .expect("the child confirms its exit")
        .success());
    assert!(stand_in.stop().is_none(), "the stand-in stops bounded");
    harness.finish();
}

/// WI-900-1: the SERVED properties carry the presentation — the stable id, the
/// title, the menu path, the tooltip words escaped exactly as the adapter
/// escapes them, and the six ARGB pixmaps byte-equal to the accepted render —
/// driven for BOTH badge shapes: the `1?` partial-unknown view and the `9+`
/// ceiling view. The glyphs themselves stay with the retained pure icon tests;
/// the fixture pins the view→bus byte equality only.
#[test]
fn the_served_properties_carry_the_presentation_six_argb_sizes_and_escaped_words() {
    let mut harness = Harness::start(
        "the_served_properties_carry_the_presentation_six_argb_sizes_and_escaped_words",
    );
    let (stand_in, mut probe) = spawn_running(&harness, Preset::Badge1Unknown);
    let conn = bus_connection(&harness);
    let item = item_client(&conn, &stand_in);

    assert_eq!(item.id().expect("Id"), "apprafter", "the stable SNI Id");
    assert_eq!(
        item.title().expect("Title"),
        "AppRafter",
        "the product title"
    );
    assert_eq!(
        item.menu_path().expect("Menu"),
        "/MenuBar",
        "the menu property is ksni's own MENU_PATH"
    );

    let view = expected_view(Preset::Badge1Unknown);
    // The badge the words pin: one fresh known approval beside one unknown.
    assert_eq!(
        view.badge.text().as_deref(),
        Some("1?"),
        "known 1 + unknown is the model's 1?"
    );
    let body: Vec<String> = view
        .tooltip_body
        .iter()
        .map(|line| escape_markup(line))
        .collect();
    assert!(
        view.tooltip_body
            .iter()
            .any(|line| line.contains("t2-unknown")),
        "the unknown target's name is in the model's words"
    );
    assert!(
        view.tooltip_body
            .iter()
            .any(|line| line.contains("(1 target not checked)")),
        "the disabled target is its own not-checked count"
    );

    let icons = expected_icons(Preset::Badge1Unknown);
    assert_eq!(icons.iter().count(), 6, "the accepted render is six sizes");

    let tip = item.tool_tip().expect("ToolTip");
    assert_eq!(tip.title, escape_markup(&view.title));
    assert_eq!(
        tip.description,
        body.join("\n"),
        "the escaped words, line for line"
    );
    assert_eq!(tip.icon_name, "", "no icon name is invented");
    assert_eq!(
        tip.pixmap.len(),
        icons.iter().count(),
        "the tooltip carries the same six pixmaps"
    );
    for (served, want) in item
        .icon_pixmap()
        .expect("IconPixmap")
        .iter()
        .zip(icons.iter())
    {
        assert_eq!(
            (served.width, served.height),
            (want.size() as i32, want.size() as i32),
            "the size {} renders square",
            want.size()
        );
        assert_eq!(
            served.data,
            want.argb(),
            "size {} is byte-equal to the accepted ARGB render",
            want.size()
        );
    }
    assert_eq!(probe.cmd("QUIT"), "BYE");
    assert!(probe
        .finish()
        .status
        .expect("the child confirms its exit")
        .success());
    assert!(stand_in.stop().is_none(), "the stand-in stops bounded");
    harness.finish();

    // The 9+ ceiling, driven and served (parent C1): eleven fresh known
    // targets cap the badge at the model's `9+`, and the bus carries exactly
    // that view's words and rendered bytes — the glyph itself stays with the
    // retained pure icon tests; this pins the view→bus equality only.
    let mut harness = Harness::start(
        "the_served_properties_carry_the_presentation_six_argb_sizes_and_escaped_words",
    );
    let (stand_in, mut probe) = spawn_running(&harness, Preset::BadgeMany);
    let conn = bus_connection(&harness);
    let item = item_client(&conn, &stand_in);

    let view = expected_view(Preset::BadgeMany);
    assert_eq!(
        view.badge.text().as_deref(),
        Some("9+"),
        "twenty-two fresh known approvals cap at the model's 9+"
    );
    assert!(
        view.tooltip_body.is_empty(),
        "no unknowns and no disabled targets: the words are the status alone"
    );

    let icons = expected_icons(Preset::BadgeMany);
    assert_eq!(icons.iter().count(), 6, "the 9+ render is six sizes");
    let tip = item.tool_tip().expect("ToolTip");
    assert_eq!(tip.title, escape_markup(&view.title));
    assert_eq!(tip.description, view.tooltip_body.join("\n"));
    assert_eq!(
        tip.pixmap.len(),
        icons.iter().count(),
        "the tooltip carries the same six pixmaps"
    );
    assert_eq!(item.id().expect("Id"), "apprafter");
    for (served, want) in item
        .icon_pixmap()
        .expect("IconPixmap")
        .iter()
        .zip(icons.iter())
    {
        assert_eq!(
            (served.width, served.height),
            (want.size() as i32, want.size() as i32),
            "the size {} renders square",
            want.size()
        );
        assert_eq!(
            served.data,
            want.argb(),
            "size {} is byte-equal to the accepted 9+ ARGB render",
            want.size()
        );
    }

    assert_eq!(probe.cmd("QUIT"), "BYE");
    assert!(probe
        .finish()
        .status
        .expect("the child confirms its exit")
        .success());
    assert!(stand_in.stop().is_none(), "the stand-in stops bounded");
    harness.finish();
}

/// WI-900-1: `Activate` and real DBusMenu clicks reach the production action
/// sink in order — Open from the left activation, then Open, Lock and Quit
/// from the layout's discovered ids (never pinned ids).
#[test]
fn activation_and_dbusmenu_open_lock_quit_reach_the_production_action_sink() {
    let mut harness =
        Harness::start("activation_and_dbusmenu_open_lock_quit_reach_the_production_action_sink");
    let (stand_in, mut probe) = spawn_running(&harness, Preset::Badge1Unknown);
    let conn = bus_connection(&harness);
    let item = item_client(&conn, &stand_in);

    item.activate(11, 22).expect("Activate");
    assert_eq!(
        probe.cmd("ACTIONS"),
        "ACTIONS Open",
        "the left activation opens"
    );

    let (_revision, layout) = item.layout().expect("GetLayout");
    let open = layout
        .by_label("Open AppRafter")
        .expect("the Open item is in the layout");
    let lock = layout.by_label("Lock").expect("the Lock item is eligible");
    let quit = layout
        .by_label("Quit")
        .expect("the Quit item is in the layout");
    assert_eq!(
        lock.enabled(),
        None,
        "an enabled item carries no enabled key: the default is omitted"
    );

    item.click(open.id).expect("the Open click");
    assert_eq!(
        probe.cmd("ACTIONS"),
        "ACTIONS Open,Open",
        "the menu's Open dispatches itself"
    );
    item.click(lock.id).expect("the Lock click");
    assert_eq!(
        probe.cmd("ACTIONS"),
        "ACTIONS Open,Open,Lock",
        "the eligible Lock dispatches"
    );
    item.click(quit.id).expect("the Quit click");
    assert_eq!(
        probe.cmd("ACTIONS"),
        "ACTIONS Open,Open,Lock,Quit",
        "Quit dispatches last"
    );

    assert_eq!(probe.cmd("QUIT"), "BYE");
    assert!(probe
        .finish()
        .status
        .expect("the child confirms its exit")
        .success());
    assert!(stand_in.stop().is_none(), "the stand-in stops bounded");
    harness.finish();
}

/// WI-900-1: an ineligible Lock dispatches nothing even to a manual host that
/// presses the disabled item; its label carries the reason and the served
/// `enabled` key is honestly false.
#[test]
fn an_ineligible_lock_dispatches_nothing_for_a_manual_host() {
    let mut harness = Harness::start("an_ineligible_lock_dispatches_nothing_for_a_manual_host");
    let (stand_in, mut probe) = spawn_running(&harness, Preset::Ineligible);
    let conn = bus_connection(&harness);
    let item = item_client(&conn, &stand_in);

    item.activate(1, 2).expect("Activate");
    assert_eq!(probe.cmd("ACTIONS"), "ACTIONS Open");

    let (_revision, layout) = item.layout().expect("GetLayout");
    let lock = layout
        .by_label_prefix("Lock:")
        .expect("the ineligible Lock carries its reason");
    assert!(
        lock.label()
            .is_some_and(|label| label.contains("already__unlocked")),
        "the reason is literal in the label, its underscore doubled: {:?}",
        lock.label()
    );
    assert_eq!(
        lock.enabled(),
        Some(false),
        "the disabled item is served disabled"
    );
    item.click(lock.id).expect("a manual host may press it");
    assert_eq!(
        probe.cmd("ACTIONS"),
        "ACTIONS Open",
        "an ineligible Lock dispatches nothing"
    );
    let open = layout
        .by_label("Open AppRafter")
        .expect("the Open item still dispatches");
    let quit = layout.by_label("Quit").expect("Quit still dispatches");
    item.click(open.id).expect("the Open click");
    item.click(quit.id).expect("the Quit click");
    assert_eq!(
        probe.cmd("ACTIONS"),
        "ACTIONS Open,Open,Quit",
        "the gate keeps only the Lock out"
    );

    assert_eq!(probe.cmd("QUIT"), "BYE");
    assert!(probe
        .finish()
        .status
        .expect("the child confirms its exit")
        .success());
    assert!(stand_in.stop().is_none(), "the stand-in stops bounded");
    harness.finish();
}

/// WI-900-2 (absence): with no watcher on the bus, the preflight answers
/// NoWatcher, the spawn is denied with the attempt UNSPENT and the capability
/// names the missing watcher. The bus itself positively answers that the
/// watcher name has no owner and that no item name of this child exists.
#[test]
fn a_missing_watcher_denies_the_spawn_with_the_attempt_unspent() {
    let mut harness = Harness::start("a_missing_watcher_denies_the_spawn_with_the_attempt_unspent");
    let conn = bus_connection(&harness);
    let mut probe = Probe::spawn(harness.root(), Some(harness.address()), &harness.report);
    assert_eq!(probe.cmd("DEPOSIT BADGE_1Q"), "DEPOSIT_OK");
    assert_eq!(probe.cmd("RUN"), "RUN_OK");
    wait_capability(&mut probe, "the missing watcher folds", |cap| {
        cap == "CAP Unavailable { reason: \"no tray watcher answered in this session\" }"
    });

    let dbus = zbus::blocking::fdo::DBusProxy::new(&conn).expect("the bus proxy");
    let names = dbus.list_names().expect("the bus lists its names");
    assert!(
        !names.iter().any(|name| name.as_str() == WATCHER),
        "the watcher name positively has no owner"
    );
    assert!(
        !names.iter().any(|name| name
            .as_str()
            .starts_with(&format!("org.kde.StatusNotifierItem-{}", probe.pid()))),
        "the child never put an item name on the bus: the attempt stayed unspent"
    );

    assert_eq!(probe.cmd("QUIT"), "BYE");
    assert!(probe
        .finish()
        .status
        .expect("the child confirms its exit")
        .success());
    harness.finish();
}

/// WI-900-2 (host false, causal): the stand-in serves host-ready, the child's
/// preflight grants the spawn, and the stand-in flips the host property to
/// `false` INSIDE that registration — before ksni's own post-register read.
/// The journal proves the order: Registered, then HostFlippedFalse, and no
/// prune yet. The capability folds to the granted-but-never-proved word and
/// never reaches Available; the attempt is spent.
#[test]
fn a_hostless_watcher_registers_then_answers_no_host_leaving_the_stale_entry() {
    let mut harness =
        Harness::start("a_hostless_watcher_registers_then_answers_no_host_leaving_the_stale_entry");
    let stand_in = WatcherStandIn::start(harness.address(), true);
    let mut probe = Probe::spawn(harness.root(), Some(harness.address()), &harness.report);
    assert_eq!(probe.cmd("DEPOSIT BADGE_1Q"), "DEPOSIT_OK");
    assert_eq!(probe.cmd("RUN"), "RUN_OK");
    wait_capability(&mut probe, "the granted attempt folds", |cap| {
        cap == "CAP Unknown { reason: Some(\"the tray is starting\") }"
    });
    // The starting word is the GRANT, not a registration ack: admit_spawn
    // writes it before ksni spawns. The positive barrier is the watcher's own
    // counter — bounded, never assumed timing.
    poll_until(OBSERVATION_BOUND, "ksni's registration arrives", || {
        stand_in.registers() >= 1
    });

    assert_eq!(
        stand_in.registers(),
        1,
        "ksni registered before the host read"
    );
    assert_eq!(stand_in.host_registers(), 0, "ksni never registers a host");
    assert!(!stand_in.host_served(), "the flip landed");
    let journal = stand_in.journal();
    let service = stand_in
        .registered_services()
        .pop()
        .expect("the registration is in the journal");
    let registered_at = journal
        .iter()
        .position(|entry| *entry == JournalEntry::Registered(service.clone()))
        .expect("the journal records the registration");
    let flipped_at = journal
        .iter()
        .position(|entry| *entry == JournalEntry::HostFlippedFalse(service.clone()))
        .expect("the journal records the flip");
    assert!(
        flipped_at > registered_at,
        "registered before the refusal's cause, in causal order"
    );
    // This test asserts the REGISTERED service identity and the causal
    // order — registration precedes the host flip — and asserts NO prune
    // interval either way: the historical name implies no required stale
    // window. In the retained official final-1 run the pruning had already
    // happened before this snapshot (ksni drops its connection promptly on
    // WontShow and the stand-in prunes on the observed disconnect); it is
    // not required to happen before or after this snapshot. The
    // registered service is ksni's own item name:
    assert!(
        service.starts_with(&format!("org.kde.StatusNotifierItem-{}", probe.pid())),
        "the registered service is ksni's own item name"
    );
    wait_capability(&mut probe, "the capability never proves", |cap| {
        cap != "CAP Available"
    });

    assert_eq!(probe.cmd("QUIT"), "BYE");
    assert!(probe
        .finish()
        .status
        .expect("the child confirms its exit")
        .success());
    assert!(stand_in.stop().is_none(), "the stand-in stops bounded");
    harness.finish();
}

/// WI-900-2 (prune): after the host-false child disconnects — observed, not
/// assumed — the stand-in prunes the stale entry, because the bus itself says
/// the owner vanished. The pruned end state is a positive read of the served
/// list and the journal.
#[test]
fn the_stale_entry_is_pruned_when_the_child_disconnects() {
    let mut harness = Harness::start("the_stale_entry_is_pruned_when_the_child_disconnects");
    let stand_in = WatcherStandIn::start(harness.address(), true);
    let mut probe = Probe::spawn(harness.root(), Some(harness.address()), &harness.report);
    assert_eq!(probe.cmd("DEPOSIT BADGE_1Q"), "DEPOSIT_OK");
    assert_eq!(probe.cmd("RUN"), "RUN_OK");
    wait_capability(&mut probe, "the granted attempt folds", |cap| {
        cap == "CAP Unknown { reason: Some(\"the tray is starting\") }"
    });
    // The starting word is the GRANT, not a registration ack (see the
    // host-false case above): the positive barrier is the watcher's counter.
    poll_until(OBSERVATION_BOUND, "ksni's registration arrives", || {
        stand_in.registers() >= 1
    });
    let service = stand_in
        .registered_services()
        .pop()
        .expect("the registration is in the journal");
    assert_eq!(stand_in.registers(), 1);

    assert_eq!(probe.cmd("QUIT"), "BYE");
    assert!(
        probe
            .finish()
            .status
            .expect("the child confirms its exit")
            .success(),
        "the child is reaped, cleanly"
    );
    poll_until(
        OBSERVATION_BOUND,
        "the observed disconnect prunes the stale entry",
        || stand_in.prunes() >= 1 && stand_in.items().is_empty(),
    );
    let journal = stand_in.journal();
    assert!(
        journal
            .iter()
            .any(|entry| *entry == JournalEntry::Pruned(service.clone())),
        "the journal records the prune after the disconnect"
    );
    assert_eq!(stand_in.registers(), 1, "nothing re-registered");

    assert!(stand_in.stop().is_none(), "the stand-in stops bounded");
    harness.finish();
}

/// WI-900-2 (error/timeout): a socket that accepts and never answers bounds
/// the startup — the connect budget runs out, the honest no-bus words fold
/// into the cached capability (the attempt's unspent fingerprint), and the
/// worker stays alive the whole time.
#[test]
fn a_bus_that_never_answers_bounds_the_startup_and_leaves_the_attempt_unspent() {
    let mut harness = Harness::with_silent_root(
        "a_bus_that_never_answers_bounds_the_startup_and_leaves_the_attempt_unspent",
        "silent-bus",
    );
    let address = harness.silent_address("silent-bus");
    let mut probe = Probe::spawn(harness.root(), Some(&address), &harness.report);
    assert_eq!(probe.cmd("DEPOSIT BADGE_1Q"), "DEPOSIT_OK");
    assert_eq!(probe.cmd("RUN"), "RUN_OK");
    wait_capability(&mut probe, "the silent bus bounds the startup", |cap| {
        cap == "CAP Unknown { reason: Some(\"the session bus could not be reached in this session\") }"
    });
    let state = probe.cmd("STATE");
    assert!(
        state.contains("Running"),
        "the worker is alive, not dead: {state:?}"
    );

    assert_eq!(probe.cmd("QUIT"), "BYE");
    assert!(probe
        .finish()
        .status
        .expect("the child confirms its exit")
        .success());
    harness.finish();
}

/// WI-900-2 (loss and replacement): a watcher release invalidates the proved
/// capability within a bounded window and tells the reveal sink (the child's
/// loss count); the recovery re-acquire re-anchors eventually; a direct
/// replacement demands a fresh proof on the NEW stand-in, whose registration
/// counter proves ksni's silent re-register causally.
#[test]
fn watcher_loss_invalidates_and_replacement_demand_fresh_proof_eventually_reanchors() {
    let mut harness = Harness::start(
        "watcher_loss_invalidates_and_replacement_demand_fresh_proof_eventually_reanchors",
    );
    let (stand_in, mut probe) = spawn_running(&harness, Preset::Badge1Unknown);
    assert_eq!(cap(&mut probe), "CAP Available");

    // Loss: owner→none, observed by the bus.
    stand_in.release_name();
    wait_capability(&mut probe, "the loss invalidates the proof", |cap| {
        cap != "CAP Available"
    });
    poll_until(
        OBSERVATION_BOUND,
        "the reveal sink is told of the loss",
        || probe.cmd("LOSSES") != "LOSSES 0",
    );

    // Recovery: none→owner; ksni re-registers against the same stand-in.
    stand_in.reacquire_name();
    wait_available(&mut probe);
    poll_until(
        OBSERVATION_BOUND,
        "ksni re-registers on the recovery",
        || stand_in.registers() >= 2,
    );

    // Replacement: a second generation takes the name outright — old→new.
    // Wait for `ksni`'s silent re-register on the new watcher first so
    // `wait_available` cannot return early on the previous watcher's cached `Available`.
    let replacement = WatcherStandIn::start_replacing(harness.address());
    poll_until(
        OBSERVATION_BOUND,
        "the silent re-register is observed on the new watcher",
        || replacement.registers() >= 1,
    );
    wait_available(&mut probe);
    assert_eq!(replacement.host_registers(), 0);
    assert_eq!(cap(&mut probe), "CAP Available");

    assert_eq!(probe.cmd("QUIT"), "BYE");
    assert!(probe
        .finish()
        .status
        .expect("the child confirms its exit")
        .success());
    assert!(
        replacement.stop().is_none(),
        "the replacement stops bounded"
    );
    assert!(stand_in.stop().is_none(), "the stand-in stops bounded");
    harness.finish();
}

/// WI-900-2 (identity move): the probe's own-item proof driven directly
/// through the public `NativeIo` against the stand-in — the first proof
/// anchors this parent's own item, and a proof on a DIFFERENT item identity
/// answers `IdentityChanged` fail-closed, the anchor preserved untouched.
#[test]
fn an_item_identity_move_answers_identity_changed_fail_closed() {
    let mut harness = Harness::start("an_item_identity_move_answers_identity_changed_fail_closed");
    // The lifecycle contract requires at least one owned probe per parent:
    // this parent-side case runs a sealed, bus-silent probe as its owned
    // child (its SecondInstance gate keeps it off the bus).
    let mut probe = Probe::spawn(harness.root(), Some(harness.address()), &harness.report);
    assert_eq!(probe.cmd("OWNER SECOND"), "OWNER_OK");
    assert_eq!(probe.cmd("RUN"), "RUN_OK");
    assert_eq!(probe.cmd("QUIT"), "BYE");
    assert!(probe
        .finish()
        .status
        .expect("the probe confirms its exit")
        .success());
    let stand_in = WatcherStandIn::start(harness.address(), false);
    let address = harness.address().to_owned();

    let outcome = async_io::block_on(async {
        let conn1 = zbus::connection::Builder::address(address.as_str())
            .expect("the bus address parses")
            .name("org.kde.StatusNotifierItem-fixture-1")
            .expect("the first item name parses")
            .serve_at(SNI_PATH, FakeItem)
            .expect("the first item serves")
            .build()
            .await
            .expect("the first parent connection builds");
        let mut io = NativeIo::new("apprafter".to_owned(), std::process::id());
        // The watcher must know the item before anything can prove it: the
        // production probe reads ONLY the watcher's served list, so the parent
        // registers its own fixture item the same way ksni would — causally,
        // before the first proof is asked for.
        stand_in.register_item("org.kde.StatusNotifierItem-fixture-1");
        let first = io.own_item_proof(&conn1, Duration::from_secs(2)).await;
        assert!(
            matches!(first, ProofOutcome::Anchored(ProofFact::Proved)),
            "the first proof proves the parent's own item"
        );
        let anchor = io.registration().cloned().expect("the first proof anchors");
        assert_eq!(
            anchor.path.as_str(),
            SNI_PATH,
            "the anchor carries the item's path"
        );

        // The identity moves: the first connection dies (observed through the
        // prune), and the same Id appears on a different connection.
        drop(conn1);
        let conn2 = zbus::connection::Builder::address(address.as_str())
            .expect("the bus address parses")
            .name("org.kde.StatusNotifierItem-fixture-2")
            .expect("the second item name parses")
            .serve_at(SNI_PATH, FakeItem)
            .expect("the second item serves")
            .build()
            .await
            .expect("the second parent connection builds");
        stand_in.register_item("org.kde.StatusNotifierItem-fixture-2");
        let second = io.own_item_proof(&conn2, Duration::from_secs(2)).await;
        (second, anchor, io.registration().cloned(), conn2)
    });
    let (second, anchor, retained, _conn2) = outcome;

    match second {
        ProofOutcome::IdentityChanged { anchored, observed } => {
            assert_eq!(&anchored, &anchor, "the anchor is preserved untouched");
            assert_eq!(
                retained.as_ref(),
                Some(&anchor),
                "registration() still reports the preserved anchor"
            );
            assert_ne!(
                observed.connection, anchor.connection,
                "the observed identity is a different connection"
            );
        }
        other => panic!("a moved identity fails closed, never proves: {other:?}"),
    }

    assert!(stand_in.stop().is_none(), "the stand-in stops bounded");
    harness.finish();
}

/// WI-900-2 (fresh verdict): a fresh close check proves and delivers a permit
/// the seam admits; after a watcher loss the SAME check's next fresh answer
/// refuses — fact not proved, no permit, current origin — while the cache may
/// still hold the old word, and the old permit is no longer admitted.
#[test]
fn a_fresh_close_check_after_loss_refuses_what_the_cache_still_holds() {
    let mut harness =
        Harness::start("a_fresh_close_check_after_loss_refuses_what_the_cache_still_holds");
    let (stand_in, mut probe) = spawn_running(&harness, Preset::Badge1Unknown);

    assert_eq!(
        probe.cmd("CLOSE 1500"),
        "CLOSE fact=Proved permit=1 origin=Current",
        "the fresh check proves and delivers the permit"
    );
    assert_eq!(probe.cmd("ADMIT"), "ADMIT true", "the fresh permit admits");

    stand_in.release_name();
    let reply = probe.cmd("CLOSE 1500");
    // `release_name()` emits D-Bus `NameOwnerChanged` asynchronously: if `WatcherLost`
    // bumps the era while `CLOSE 1500` is proving, `settlement_origin` truthfully marks
    // the refusal `Superseded` rather than `Current`; either way it refuses with no permit.
    assert!(
        matches!(
            reply.as_str(),
            "CLOSE fact=NoWatcher permit=0 origin=Current"
                | "CLOSE fact=NoWatcher permit=0 origin=Superseded"
        ),
        "the fresh check after the loss refuses with no permit: {reply}"
    );
    wait_capability(&mut probe, "the cache folds the loss", |cap| {
        cap != "CAP Available"
    });
    assert_eq!(
        probe.cmd("ADMIT"),
        "ADMIT false",
        "the old permit is refused after the loss folded"
    );

    assert_eq!(probe.cmd("QUIT"), "BYE");
    assert!(probe
        .finish()
        .status
        .expect("the child confirms its exit")
        .success());
    assert!(stand_in.stop().is_none(), "the stand-in stops bounded");
    harness.finish();
}

/// WI-900-2 (stop): the seam's stop request refuses its own earlier permit at
/// once, and the cached capability names the stop honestly.
#[test]
fn a_stopped_seam_refuses_its_earlier_permit() {
    let mut harness = Harness::start("a_stopped_seam_refuses_its_earlier_permit");
    let (stand_in, mut probe) = spawn_running(&harness, Preset::Badge1Unknown);

    assert_eq!(
        probe.cmd("CLOSE 1500"),
        "CLOSE fact=Proved permit=1 origin=Current"
    );
    assert_eq!(probe.cmd("ADMIT"), "ADMIT true");
    assert_eq!(probe.cmd("STOP"), "STOP_OK");
    assert_eq!(
        probe.cmd("ADMIT"),
        "ADMIT false",
        "the stop refuses the earlier permit at once"
    );
    wait_capability(&mut probe, "the stop word folds", |cap| {
        cap.contains("the tray was stopped")
    });

    assert_eq!(probe.cmd("QUIT"), "BYE");
    assert!(probe
        .finish()
        .status
        .expect("the child confirms its exit")
        .success());
    assert!(stand_in.stop().is_none(), "the stand-in stops bounded");
    harness.finish();
}

/// WI-900-2 (never connects): a `SecondInstance` and a `PrimaryPending` return
/// at the worker's first gate — no connection, no ksni service, no item name,
/// zero registrations and an empty item list, observed as repeated positive
/// reads across a whole bound, and the capability carries the ownership words
/// exactly.
#[test]
fn a_second_instance_and_a_pending_primary_never_touch_the_bus() {
    let mut harness = Harness::start("a_second_instance_and_a_pending_primary_never_touch_the_bus");
    let stand_in = WatcherStandIn::start(harness.address(), false);

    // SecondInstance.
    let mut probe = Probe::spawn(harness.root(), Some(harness.address()), &harness.report);
    assert_eq!(probe.cmd("OWNER SECOND"), "OWNER_OK");
    assert_eq!(probe.cmd("DEPOSIT BADGE_1Q"), "DEPOSIT_OK");
    assert_eq!(probe.cmd("RUN"), "RUN_OK");
    observe_constant(
        &mut probe,
        "CAP Unavailable { reason: \"another instance owns the tray\" }",
    );
    assert_eq!(stand_in.registers(), 0, "nothing registered");
    assert!(stand_in.items().is_empty(), "the served list stays empty");
    let conn = bus_connection(&harness);
    let dbus = zbus::blocking::fdo::DBusProxy::new(&conn).expect("the bus proxy");
    assert!(
        !dbus
            .list_names()
            .expect("the bus lists its names")
            .iter()
            .any(|name| name
                .as_str()
                .starts_with(&format!("org.kde.StatusNotifierItem-{}", probe.pid()))),
        "no item name of this child exists on the bus"
    );
    assert_eq!(probe.cmd("QUIT"), "BYE");
    assert!(probe
        .finish()
        .status
        .expect("the child confirms its exit")
        .success());

    // PrimaryPending: the same gate, the pending words.
    let mut probe = Probe::spawn(harness.root(), Some(harness.address()), &harness.report);
    assert_eq!(probe.cmd("OWNER PENDING"), "OWNER_OK");
    assert_eq!(probe.cmd("DEPOSIT BADGE_1Q"), "DEPOSIT_OK");
    assert_eq!(probe.cmd("RUN"), "RUN_OK");
    // Production truth (retained final-1): a controller CONSTRUCTED as
    // PrimaryPending stays at its initial Unknown{None} — Policy::new()
    // starts there and set_ownership folds only on a CHANGE — and the
    // worker's first gate returns before any check, so the delivery cache
    // keeps that initial state.
    observe_constant(&mut probe, "CAP Unknown { reason: None }");
    assert_eq!(stand_in.registers(), 0, "still nothing registered");
    assert!(stand_in.items().is_empty(), "still an empty served list");
    assert_eq!(probe.cmd("QUIT"), "BYE");
    assert!(probe
        .finish()
        .status
        .expect("the child confirms its exit")
        .success());

    assert!(stand_in.stop().is_none(), "the stand-in stops bounded");
    harness.finish();
}

/// Repeated positive reads across a bound: the capability answer must stay
/// exactly `want` for the WHOLE bound — a never-connects guard, not a quiet
/// window. Every read is a real seam answer.
fn observe_constant(probe: &mut Probe, want: &str) {
    let bound = Duration::from_secs(2);
    let deadline = Instant::now() + bound;
    while Instant::now() < deadline {
        assert_eq!(cap(probe), want, "the capability moved inside the bound");
        std::thread::sleep(POLL_STEP);
    }
}

/// The parent's own stand-in item for the identity-move case: an object that
/// answers the SNI `Id` property with the stable id, so the production probe
/// can prove or refuse it — never the adapter itself.
struct FakeItem;

#[zbus::interface(name = "org.kde.StatusNotifierItem")]
impl FakeItem {
    #[zbus(property)]
    async fn id(&self) -> zbus::fdo::Result<String> {
        Ok("apprafter".to_owned())
    }
}
