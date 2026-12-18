// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! WI-980's owned-private-bus acceptance gate: one Linux-only integration
//! test that drives the REAL notifier path — the real `NotifierService`
//! commit, the real `NotifierRuntime` publication and dispatch, the real
//! app-owned adapter (`notifier::native_notice` over the pinned
//! tauri-plugin-notification 2.7 plugin) — inside an env-cleared child on a
//! private `dbus-daemon`, while the parent owns the bus, the temp root, the
//! evidence dir and the child's lifecycle, and itself plays only the
//! notification-server role (the `Notify` recorder, answering `41`).
//!
//! The proof is the RECORDED ARRIVAL on the owned bus — never the queued
//! `show()` return (WI-888): two genuinely new approvals for one target in
//! one cycle cause EXACTLY ONE actual generic `Notify` carrying exactly the
//! carried B100 words, and the tracked-show marker (the `default` action
//! the plugin adds only when action handling stood before the show, so the
//! delivered id stays in its tracker — GOTCHA-646) is asserted on the wire.
//! No display, no GTK, no window, no `app.run`, no host session bus, no
//! credentials; the child's environment is the parent's sealed set and
//! nothing else, and the mock runtime is the proven shape (GOTCHA-643).
//!
//! Sources reused verbatim in spirit from the staged WI-888/889 fixtures
//! (`desktop/target/wi980-reference/`): the owned-arguments contract (one
//! `unix:path=…,guid=…` address, a real socket under the owned bus dir),
//! the recorder, and the launcher's lifecycle discipline (owned files for
//! output, bounded waits, explicit kills, confirmed reaps, root removed
//! last and gone).

#![cfg(target_os = "linux")]

use std::collections::HashMap;
use std::env;
use std::fs;
use std::io::Write;
use std::os::unix::fs::FileTypeExt;
use std::path::{Component, Path};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use apprafter_core::fixtures::report::{fixed_now, status as fixture_status, StatusCase};
use apprafter_core::migration::{PendingPlan, PendingPlans};
use apprafter_core::status::Section;
use apprafter_core::{CancellationToken, Context, CoreError};
use apprafter_desktop::notifier::native_notice::{CutoffDrive, CutoffJob};
use apprafter_desktop::notifier::runtime::{NoticeHook, NotifierRuntime, RuntimeStart};
use apprafter_desktop::notifier::service::NotifierService;
use apprafter_desktop::ops::{Clock, SystemClock};
use apprafter_desktop::read_registry::Registry;
use apprafter_desktop::reads::{Dispatcher, ReadAnswer, ReadKind};
use serde_json::{json, Value as Json};
use zbus::message::Header;
use zbus::zvariant::OwnedValue;

/// The parent's marker in the sealed child environment.
const PROBE_ENV: &str = "APPRAFTER_NOTIFIER_BUS_PROBE";
/// The environment the child may hold — exactly, in this order of honesty:
/// anything else is a leak and fails the child before any work. The owned
/// contract rides the environment (libtest owns the child's argv): the
/// child still re-verifies every value against the strict owned shape.
const ALLOWED_ENV: [&str; 8] = [
    PROBE_ENV,
    "HOME",
    "XDG_RUNTIME_DIR",
    "DBUS_SESSION_BUS_ADDRESS",
    "LD_LIBRARY_PATH",
    "OWNED_ROOT",
    "OWNED_ADDRESS",
    "EVIDENCE_DIR",
];
/// Bounds: the daemon's address and the child's whole life.
const ADDRESS_BOUND: Duration = Duration::from_secs(10);
const CHILD_BOUND: Duration = Duration::from_secs(90);
/// How long a recorded arrival may take; a queued `show()` is not a delivery.
const ARRIVAL_BOUND: Duration = Duration::from_secs(15);
const POLL_STEP: Duration = Duration::from_millis(50);

// ---------------------------------------------------------------------------
// The parent's half: the owned private bus and the sealed child.
// ---------------------------------------------------------------------------

/// None if `line` is the one connectable owned address, else why it is not
/// (NOTE-2111's proven form: `unix:path=<socket>,guid=<32 hex>`, the socket
/// a real socket under the owned bus dir, resolved without an escape).
fn check_address(line: &str, bus_dir: &Path) -> Result<(), String> {
    if line.contains(';') {
        return Err(format!(
            "multiple addresses are not the owned contract: {line:?}"
        ));
    }
    let rest = line
        .strip_prefix("unix:path=")
        .ok_or_else(|| format!("owned address must be a connectable unix:path, got {line:?}"))?;
    let (socket, keys) = rest
        .split_once(',')
        .ok_or_else(|| format!("owned address carries no guid: {line:?}"))?;
    let guid = keys
        .strip_prefix("guid=")
        .ok_or_else(|| format!("owned address's only extra key is guid=, got {keys:?}"))?;
    if guid.len() != 32 || !guid.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err(format!("owned guid is not 32 hex characters: {guid:?}"));
    }
    let socket_path = Path::new(socket);
    if !socket_path.is_absolute() {
        return Err(format!("owned socket is not absolute: {socket:?}"));
    }
    if socket_path
        .components()
        .any(|c| matches!(c, Component::CurDir | Component::ParentDir))
    {
        return Err(format!("owned socket contains . or ..: {socket:?}"));
    }
    let file = fs::metadata(socket_path)
        .map_err(|e| format!("owned socket {socket:?} is not there: {e}"))?;
    if !file.file_type().is_socket() {
        return Err(format!("owned socket {socket:?} is not a socket"));
    }
    let resolved = fs::canonicalize(socket_path)
        .map_err(|e| format!("owned socket {socket:?} cannot be resolved: {e}"))?;
    let owned_bus =
        fs::canonicalize(bus_dir).map_err(|e| format!("owned bus dir cannot be resolved: {e}"))?;
    if resolved == owned_bus || !resolved.starts_with(&owned_bus) {
        return Err(format!(
            "owned socket {socket:?} resolves to {resolved:?}, not a file under {owned_bus:?}"
        ));
    }
    Ok(())
}

/// The owned private bus: one `dbus-daemon` on a `unix:dir=` socket inside a
/// 0700 root, its output in owned files, its address read with the strict
/// shape check. Stopped and reaped explicitly; nothing ambient is reached.
struct PrivateBus {
    daemon: std::process::Child,
    stdout_path: std::path::PathBuf,
    stderr_path: std::path::PathBuf,
    address: String,
}

impl PrivateBus {
    fn start(root: &Path) -> PrivateBus {
        let bus_dir = root.join("bus");
        fs::create_dir_all(&bus_dir).expect("the owned bus dir exists");
        let conf = bus_dir.join("bus.conf");
        fs::write(
            &conf,
            format!(
                "<busconfig>\n  <type>session</type>\n  <listen>unix:dir={0}</listen>\n\
                 \x20 <auth>EXTERNAL</auth>\n  <policy context=\"default\">\n\
                 \x20   <allow send_destination=\"*\" eavesdrop=\"true\"/>\n\
                 \x20   <allow eavesdrop=\"true\"/>\n    <allow own=\"*\"/>\n\
                 \x20 </policy>\n</busconfig>\n",
                bus_dir.display()
            ),
        )
        .expect("the bus config writes");
        let stdout_path = bus_dir.join("daemon.out");
        let stderr_path = bus_dir.join("daemon.err");
        let stdout = fs::OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .open(&stdout_path)
            .expect("the daemon's owned stdout file opens");
        let stderr = fs::OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .open(&stderr_path)
            .expect("the daemon's owned stderr file opens");
        let mut daemon = Command::new("dbus-daemon")
            .arg(format!("--config-file={}", conf.display()))
            .args(["--nofork", "--print-address=1"])
            .stdout(Stdio::from(stdout))
            .stderr(Stdio::from(stderr))
            // Sealed: no host environment; the owned root is HOME and the
            // runtime dir. No activation directories exist in the config.
            .env_clear()
            .env("HOME", root)
            .env("XDG_RUNTIME_DIR", root)
            .spawn()
            .expect("dbus-daemon is on PATH (the nix desktop shell has it)");
        let deadline = Instant::now() + ADDRESS_BOUND;
        let address = loop {
            if let Ok(text) = fs::read_to_string(&stdout_path) {
                if let Some(line) = text.lines().next() {
                    let candidate = line.trim();
                    if candidate.starts_with("unix:") {
                        check_address(candidate, &bus_dir)
                            .expect("the daemon printed the owned contract");
                        break candidate.to_owned();
                    }
                }
            }
            assert!(
                daemon.try_wait().expect("the daemon polls").is_none(),
                "dbus-daemon exited before printing its address"
            );
            assert!(
                Instant::now() < deadline,
                "dbus-daemon printed no bus address within {ADDRESS_BOUND:?}"
            );
            std::thread::sleep(POLL_STEP);
        };
        PrivateBus {
            daemon,
            stdout_path,
            stderr_path,
            address,
        }
    }

    /// Terminate → bounded wait → kill, then a confirmed reap: `true` is
    /// the wait's own answer, whatever exit code the daemon carried.
    fn stop(&mut self) -> bool {
        if self.daemon.try_wait().expect("the daemon polls").is_some() {
            return true;
        }
        let _ = self.daemon.kill();
        self.daemon.wait().is_ok()
    }
}

/// The sealed child: this same test binary, the probe test selected, its
/// environment exactly [`ALLOWED_ENV`] and its owned arguments.
fn spawn_probe(
    root: &Path,
    bus: &PrivateBus,
    evidence: &Path,
) -> (std::process::Child, std::path::PathBuf, std::path::PathBuf) {
    let stdout_path = evidence.join("child.stdout");
    let stderr_path = evidence.join("child.stderr");
    let stdout = fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .open(&stdout_path)
        .expect("the child's owned stdout file opens");
    let stderr = fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .open(&stderr_path)
        .expect("the child's owned stderr file opens");
    let mut child = Command::new(env::current_exe().expect("this test binary resolves"));
    child
        .args([
            "--exact",
            "notifier_bus_probe",
            "--ignored",
            "--nocapture",
            "--test-threads=1",
        ])
        .env_clear()
        .env(PROBE_ENV, "1")
        .env("HOME", root)
        .env("XDG_RUNTIME_DIR", root)
        .env("DBUS_SESSION_BUS_ADDRESS", &bus.address)
        // The owned contract: the child re-verifies all three against the
        // strict owned shape before anything else happens.
        .env("OWNED_ROOT", root)
        .env("OWNED_ADDRESS", &bus.address)
        .env("EVIDENCE_DIR", evidence)
        .stdin(Stdio::null())
        .stdout(Stdio::from(stdout))
        .stderr(Stdio::from(stderr));
    if let Some(path) = env::var_os("LD_LIBRARY_PATH") {
        child.env("LD_LIBRARY_PATH", path);
    }
    (
        child.spawn().expect("the probe child spawns"),
        stdout_path,
        stderr_path,
    )
}

fn read_tail(path: &Path) -> String {
    fs::read_to_string(path).unwrap_or_default()
}

/// The positive delivery proof, end to end on the real service → runtime →
/// native adapter path, on an owned private bus.
#[test]
fn the_native_adapter_delivers_one_generic_notice_on_an_owned_private_bus() {
    let root = tempfile::tempdir().expect("an owned 0700 root");
    let evidence = tempfile::tempdir().expect("an owned evidence dir");
    let mut bus = PrivateBus::start(root.path());
    let (mut child, stdout_path, stderr_path) = spawn_probe(root.path(), &bus, evidence.path());

    let deadline = Instant::now() + CHILD_BOUND;
    let mut status = child.try_wait().expect("the probe polls");
    while status.is_none() {
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            panic!(
                "the probe exceeded {CHILD_BOUND:?}; killed. stdout:\n{}\nstderr:\n{}",
                read_tail(&stdout_path),
                read_tail(&stderr_path)
            );
        }
        std::thread::sleep(POLL_STEP);
        status = child.try_wait().expect("the probe polls");
    }
    let status = status.expect("the probe's exit status");
    assert!(
        status.success(),
        "the probe failed ({}):\n--- stdout ---\n{}\n--- stderr ---\n{}",
        status,
        read_tail(&stdout_path),
        read_tail(&stderr_path)
    );

    // The evidence: the child's own recorded checks, re-read by the parent.
    let result: Json = serde_json::from_str(
        &fs::read_to_string(evidence.path().join("result.json"))
            .expect("the probe wrote its result"),
    )
    .expect("the probe's result parses");
    assert_eq!(result["ok"], json!(true), "the probe's checks: {result}");
    assert_eq!(result["notify_count"], json!(1), "exactly one delivery");
    assert_eq!(
        result["checks"]["title_exact"],
        json!(true),
        "the exact B100 title rode the wire"
    );
    assert_eq!(
        result["checks"]["body_exact"],
        json!(true),
        "the exact generic target/count body rode the wire"
    );
    assert_eq!(
        result["checks"]["tracked_show"],
        json!(true),
        "action handling stood before the show: the tracked-show marker is on the wire"
    );
    // WI-987: the lock-time withdrawal is proven the same way — the
    // recorder captured the actual CloseNotification pair for BOTH pre-lock
    // server ids (the tapped one included) and nothing else; a successful
    // API return never counts.
    assert_eq!(
        result["checks"]["withdrawal_closed_both_pre_lock_notices"],
        json!(true),
        "the withdrawal asked the owned server to close exactly the pre-lock notifications"
    );

    // The bus itself: the daemon stops, is reaped confirmed, and the root
    // (with its socket) is gone — resource cleanup is measured, not assumed.
    let daemon_out = fs::read_to_string(&bus.stdout_path).unwrap_or_default();
    let daemon_err = fs::read_to_string(&bus.stderr_path).unwrap_or_default();
    assert!(
        bus.stop(),
        "the daemon did not stop cleanly:\n{daemon_out}\n{daemon_err}"
    );
    drop(bus);
    let root_path = root.path().to_path_buf();
    drop(root);
    assert!(
        !root_path.exists(),
        "the owned root (the bus socket's home) is really gone"
    );
}

// ---------------------------------------------------------------------------
// The probe child: the real path, on the parent's owned bus only.
// ---------------------------------------------------------------------------

/// One recorded `Notify`, verbatim as the wire carried it.
#[derive(Clone)]
struct Call {
    sender: String,
    app_name: String,
    app_icon: String,
    replaces_id: u32,
    summary: String,
    body: String,
    actions: Vec<String>,
    timeout: i32,
}

/// One recorded `CloseNotification`, verbatim: who asked, which server id.
#[derive(Clone)]
struct CloseCall {
    sender: String,
    id: u32,
}

/// The recorder: owns `org.freedesktop.Notifications` on the OWNED bus,
/// answers every `Notify` with the next server id starting at `41` like a
/// real server, keeps every `Notify` and every `CloseNotification` — the
/// withdrawal's proof is the recorded close, never the API's queued `Ok`.
/// The `hold` knob parks each `Notify` BEFORE it is answered, so a show's
/// REGISTRATION can be held after its queueing — the delayed-show-vs-lock
/// window, made deterministic.
struct Recorder {
    calls: Arc<Mutex<Vec<Call>>>,
    closes: Arc<Mutex<Vec<CloseCall>>>,
    next_id: AtomicU32,
    hold: Arc<AtomicBool>,
}

#[zbus::interface(name = "org.freedesktop.Notifications")]
impl Recorder {
    #[allow(clippy::too_many_arguments)]
    fn notify(
        &self,
        #[zbus(header)] header: Header<'_>,
        app_name: String,
        replaces_id: u32,
        app_icon: String,
        summary: String,
        body: String,
        actions: Vec<String>,
        _hints: HashMap<String, OwnedValue>,
        timeout: i32,
    ) -> u32 {
        // Parked before the call is even recorded: while held, nothing is
        // answered, so nothing is registered (the plugin inserts into its
        // tracker only once the server's id has arrived).
        while self.hold.load(Ordering::SeqCst) {
            std::thread::park_timeout(Duration::from_millis(20));
        }
        self.calls.lock().expect("the recorder's calls").push(Call {
            sender: header.sender().map(|s| s.to_string()).unwrap_or_default(),
            app_name,
            app_icon,
            replaces_id,
            summary,
            body,
            actions,
            timeout,
        });
        self.next_id.fetch_add(1, Ordering::SeqCst)
    }

    fn close_notification(&self, #[zbus(header)] header: Header<'_>, id: u32) {
        self.closes
            .lock()
            .expect("the recorder's closes")
            .push(CloseCall {
                sender: header.sender().map(|s| s.to_string()).unwrap_or_default(),
                id,
            });
    }
}

/// The probe's half: refuse to run unless the parent sealed this process —
/// the marker, and an environment that is exactly the sealed set, so the
/// only bus this child can ever reach is the parent's owned one.
fn sealed() {
    assert_eq!(
        env::var(PROBE_ENV).as_deref(),
        Ok("1"),
        "the probe runs only as the parent test's child, in the environment it builds"
    );
    let leaked: Vec<String> = env::vars_os()
        .map(|(name, _)| name.to_string_lossy().into_owned())
        .filter(|name| !ALLOWED_ENV.contains(&name.as_str()))
        .collect();
    assert!(
        leaked.is_empty(),
        "the probe's environment leaks: {leaked:?}"
    );
}

/// The launcher's three owned arguments, checked before anything else
/// happens (the staged WI-888 fixture's contract, verbatim in spirit).
struct Owned {
    address: String,
    evidence: String,
}

fn owned_args() -> Result<Owned, String> {
    let root = env::var("OWNED_ROOT").map_err(|_| "missing OWNED_ROOT".to_owned())?;
    let address = env::var("OWNED_ADDRESS").map_err(|_| "missing OWNED_ADDRESS".to_owned())?;
    let evidence = env::var("EVIDENCE_DIR").map_err(|_| "missing EVIDENCE_DIR".to_owned())?;
    check_address(&address, &Path::new(&root).join("bus"))
        .map_err(|e| format!("the owned address is not the owned contract: {e}"))?;
    if env::var("DBUS_SESSION_BUS_ADDRESS").as_deref() != Ok(address.as_str()) {
        return Err("DBUS_SESSION_BUS_ADDRESS is not the launcher's owned address".to_owned());
    }
    Ok(Owned { address, evidence })
}

/// The scripted dispatcher: one fixture target whose report carries the
/// probe's exact plan set — the cycle's real registry joins drive it; only
/// the cluster read is scripted.
struct Scripted {
    clock: Arc<ShiftClock>,
    calls: Mutex<Vec<String>>,
    plans: Mutex<Vec<String>>,
}

impl Scripted {
    fn set_plan_set(&self, names: &[&str]) {
        *self.plans.lock().expect("the plan set") =
            names.iter().map(|name| (*name).to_owned()).collect();
    }

    fn call_count(&self) -> usize {
        self.calls.lock().expect("the scripted calls").len()
    }
}

impl Dispatcher for Scripted {
    fn read(
        &self,
        target: &str,
        _kind: ReadKind,
        _cancel: &CancellationToken,
    ) -> Result<ReadAnswer, Arc<CoreError>> {
        self.calls
            .lock()
            .expect("the scripted calls")
            .push(target.to_owned());
        let mut report =
            fixture_status(StatusCase::Healthy, fixed_now()).expect("a pure core fixture read");
        report.target.name = target.to_owned();
        let names = self.plans.lock().expect("the plan set").clone();
        if !names.is_empty() {
            report.plans = Section::Read {
                value: PendingPlans {
                    plans: names
                        .into_iter()
                        .map(|name| PendingPlan {
                            namespace: Some("fixture".into()),
                            name: Some(name),
                            classification: Some("critical".into()),
                            created: Some("2026-11-05T00:00:00Z".into()),
                        })
                        .collect(),
                },
            };
        }
        Ok(ReadAnswer::Status {
            report: Box::new(report),
            checked_at: self.clock.now_ms(),
        })
    }
}

/// The probe's clock: real time plus a test-controlled shift, so a cadence
/// can be aged without any pass waiting on a clock.
struct ShiftClock(AtomicU64);

impl ShiftClock {
    fn new() -> Arc<Self> {
        Arc::new(Self(AtomicU64::new(0)))
    }

    fn advance(&self, ms: u64) {
        self.0.fetch_add(ms, Ordering::SeqCst);
    }
}

impl Clock for ShiftClock {
    fn now_ms(&self) -> u64 {
        SystemClock.now_ms() + self.0.load(Ordering::SeqCst)
    }

    fn monotonic_ms(&self) -> u64 {
        SystemClock.monotonic_ms()
    }

    fn with_sleep_ms(&self) -> u64 {
        SystemClock.with_sleep_ms()
    }

    fn awake_ms(&self) -> u64 {
        SystemClock.awake_ms()
    }
}

/// Poll a condition with a strike guard: the condition decides, the guard
/// only names a stuck run.
fn await_condition(what: &str, mut ready: impl FnMut() -> bool) {
    let deadline = Instant::now() + ARRIVAL_BOUND;
    let mut strikes = 0;
    while !ready() {
        assert!(
            Instant::now() < deadline,
            "{what} never happened — deadlock or silence?"
        );
        std::thread::park_timeout(POLL_STEP);
        strikes += 1;
    }
    let _ = strikes;
}

fn emit(evidence: &str, result: &Json) {
    let text = serde_json::to_string_pretty(result).unwrap_or_else(|_| result.to_string());
    println!("{text}");
    let mut file = fs::File::create(format!("{evidence}/result.json"))
        .expect("the evidence dir holds the result");
    file.write_all(text.as_bytes()).expect("the result writes");
}

fn run() -> i32 {
    // The refusal happens here, before the recorder's connection and before
    // any plugin work: the seal is the owned arguments and the owned env.
    let owned = match owned_args() {
        Ok(owned) => owned,
        Err(msg) => {
            eprintln!("refused before any connection or plugin work: {msg}");
            return 2;
        }
    };
    let _ = fs::create_dir_all(&owned.evidence);

    let calls = Arc::new(Mutex::new(Vec::<Call>::new()));
    let closes = Arc::new(Mutex::new(Vec::<CloseCall>::new()));
    let hold = Arc::new(AtomicBool::new(false));
    let recorder = match zbus::blocking::connection::Builder::address(owned.address.as_str())
        .and_then(|b| b.name("org.freedesktop.Notifications"))
        .and_then(|b| {
            b.serve_at(
                "/org/freedesktop/Notifications",
                Recorder {
                    calls: calls.clone(),
                    closes: closes.clone(),
                    // The first server id is 41, the proven fixture's; each
                    // later Notify answers the next one, so a cutoff can be
                    // pinned to the exact expected ids on the wire.
                    next_id: AtomicU32::new(41),
                    hold: Arc::clone(&hold),
                },
            )
        })
        .and_then(|b| b.build())
    {
        Ok(connection) => connection,
        Err(e) => {
            eprintln!("the recorder could not own the bus: {e}");
            return 1;
        }
    };
    let recorder_name = recorder
        .unique_name()
        .map(|n| n.to_string())
        .unwrap_or_default();

    // The mock app carries the REAL app-owned plugin (via the adapter's
    // `plugin()`, never a direct crate name here): no GTK, no window, no
    // `app.run` (GOTCHA-643). WI-983: the click's activation sink is this
    // probe's recording stand-in for the real bridge — the validated
    // targets it is called with, in order.
    let activated = Arc::new(Mutex::new(Vec::<String>::new()));
    let app = match tauri::test::mock_builder()
        .plugin(apprafter_desktop::notifier::native_notice::NativeNotices::plugin())
        .build(tauri::generate_context!(test = true))
    {
        Ok(app) => app,
        Err(e) => {
            eprintln!("the mock app with the real plugin failed: {e}");
            return 1;
        }
    };

    // The adapter binds on the app that owns the plugin: action handling is
    // registered HERE, before any show ever happens, so the delivered ids
    // stay in the plugin's tracker and the wire shows the tracked show. The
    // activation sink records what a validated click carries.
    let adapter = {
        let activated = Arc::clone(&activated);
        match apprafter_desktop::notifier::native_notice::NativeNotices::bind(
            app.handle(),
            Arc::new(move |target: &str| {
                activated
                    .lock()
                    .expect("the activation record")
                    .push(target.to_owned());
            }),
        ) {
            Ok(adapter) => adapter,
            Err(reason) => {
                eprintln!("the adapter refused to bind: {reason}");
                return 1;
            }
        }
    };

    // WI-987 (cutoff cf10b32d): the shell-side withdrawal gate, bound
    // exactly as the start's wiring binds it (`lib.rs`) — the adapter's
    // withdrawal sink — over the production shape's ONE difference: the
    // drive is this probe's HELD one. Every runner job waits in the hold
    // until the probe releases it, and every spawn is counted, so the
    // close's timing against later shows and later lock EPISODES is
    // decided, not raced, and single-flight coalescing is proven, not
    // assumed.
    let held_jobs: Arc<Mutex<Vec<CutoffJob>>> = Arc::new(Mutex::new(Vec::new()));
    let drives = Arc::new(Mutex::new(0usize));
    let hold_drive: CutoffDrive = {
        let held_jobs = Arc::clone(&held_jobs);
        let drives = Arc::clone(&drives);
        Arc::new(move |job| {
            *drives.lock().expect("the drive count") += 1;
            held_jobs.lock().expect("the held jobs").push(job);
        })
    };
    let gate = apprafter_desktop::notifier::notice_withdraw::WithdrawGate::new();
    gate.bind(adapter.withdrawal_with(Arc::clone(&hold_drive)))
        .expect("the withdrawal binds once");
    let release_one = |what: &'static str| {
        let job = held_jobs
            .lock()
            .expect("the held jobs")
            .pop()
            .unwrap_or_else(|| panic!("{what}: no held runner job"));
        job.run();
    };

    // Positive control: a lock with NOTHING issued prepares nothing — no
    // runner job, and the wire stays silent. The unlock re-arms the gate.
    gate.on_lock_state(true, true);
    assert_eq!(
        *drives.lock().expect("the drive count"),
        0,
        "a lock with nothing issued starts no runner"
    );
    gate.on_lock_state(false, true);

    // The real notifier: an owned store under an owned CONFIG root, the
    // real registry joins over the scripted cluster, the real runtime with
    // the adapter's transport and an on preference.
    let dir = tempfile::tempdir().expect("an owned fixture root");
    let config_root = dir.path().join("store");
    let app_data = dir.path().join("appdata");
    fs::create_dir(&config_root).expect("the config root exists");
    fs::create_dir_all(&app_data).expect("the app-data root exists");
    let ctx = Context::for_desktop(config_root.clone(), "http://127.0.0.1:9");
    {
        let store = ctx.store();
        cli_core::save_target(
            &store,
            &cli_core::target::Target {
                name: "prod".to_owned(),
                config: cli_core::target::TargetConfig {
                    provider: "hetzner-cloud".into(),
                    region: Some("nbg1".into()),
                    default_tier: Some("solo".into()),
                    ..Default::default()
                },
                credentials: cli_core::target::TargetCredentials::default(),
            },
        )
        .expect("the fixture target saves");
    }

    let clock = ShiftClock::new();
    let scripted = Arc::new(Scripted {
        clock: Arc::clone(&clock),
        calls: Mutex::new(Vec::new()),
        plans: Mutex::new(Vec::new()),
    });
    let runtime = Arc::new(NotifierRuntime::new());
    assert!(
        runtime.set_notice_hook(NoticeHook::live(adapter.transport(), Arc::new(|| true))),
        "the hook wires"
    );
    runtime
        .start(RuntimeStart {
            context: Context::for_desktop(config_root, "http://127.0.0.1:9"),
            registry: Registry::new(Arc::clone(&scripted) as Arc<dyn Dispatcher>),
            app_data_root: app_data,
            clock: Arc::clone(&clock) as Arc<dyn Clock>,
            sink: Box::new(|_| {}),
        })
        .expect("the runtime starts");

    // Cycle 1: the baseline read carries one plan, so it persists as an
    // initial marker — inbox-only, no notice, no delivery.
    scripted.set_plan_set(&["plan-1"]);
    await_condition("the baseline cycle reads", || scripted.call_count() >= 1);
    let service = await_service("the service opens", &runtime);

    // Cycle 2: plan-1 repeats (a duplicate), plan-2 and plan-3 are NEW —
    // two genuinely new approvals for ONE target, ONE carried notice.
    scripted.set_plan_set(&["plan-1", "plan-2", "plan-3"]);
    clock.advance(61_000);
    runtime.wake();
    await_condition("the second cycle reads", || scripted.call_count() >= 2);
    await_condition("exactly one Notify arrives", || {
        calls.lock().expect("the recorder's calls").len() == 1
    });

    // Cycle 3: the same plans — nothing is genuinely new, nothing delivers.
    clock.advance(61_000);
    runtime.wake();
    await_condition("the duplicate cycle reads", || scripted.call_count() >= 3);
    std::thread::park_timeout(Duration::from_millis(300));

    // WI-983: the click. The owned bus's server reports the notification's
    // click as the REAL `ActionInvoked` signal — the very wire a desktop
    // notification server sends — and the adapter's validated activation is
    // the sink's own record: exactly the target the notice was issued for,
    // exactly once. The duplicate second: the plugin still tracks the notice
    // (nothing reported it closed), but the identity was consumed ON USE, so
    // the same signal again may not activate anything.
    let click = |what: &'static str| {
        recorder
            .emit_signal(
                None::<&str>,
                "/org/freedesktop/Notifications",
                "org.freedesktop.Notifications",
                "ActionInvoked",
                &(41u32, "default".to_string()),
            )
            .unwrap_or_else(|e| panic!("{what}: the owned bus refused the signal: {e}"));
    };
    click("the click signal");
    await_condition("the native action activates", || {
        !activated.lock().expect("the activation record").is_empty()
    });
    click("the duplicate signal");
    std::thread::park_timeout(Duration::from_millis(300));

    let snapshot_calls = calls.lock().expect("the recorder's calls").clone();
    let mut checks = serde_json::Map::new();
    let insert = |checks: &mut serde_json::Map<String, Json>, key: &str, ok: bool| {
        checks.insert(key.to_owned(), Json::Bool(ok));
    };
    insert(&mut checks, "exactly_one_notify", snapshot_calls.len() == 1);
    insert(
        &mut checks,
        "duplicate_cycle_delivered_nothing",
        snapshot_calls.len() == 1,
    );
    insert(
        &mut checks,
        "baseline_delivered_nothing",
        snapshot_calls.len() == 1,
    );
    let wire = match snapshot_calls.first() {
        Some(call) => {
            insert(
                &mut checks,
                "title_exact",
                call.summary == "Approval needed",
            );
            insert(
                &mut checks,
                "body_exact",
                call.body == "prod: 2 changes wait for your approval",
            );
            insert(&mut checks, "replaces_id_zero", call.replaces_id == 0);
            insert(&mut checks, "timeout_minus_one", call.timeout == -1);
            insert(
                &mut checks,
                "tracked_show",
                call.actions == vec!["default".to_owned(), String::new()],
            );
            insert(
                &mut checks,
                "sender_distinct",
                !call.sender.is_empty() && call.sender != recorder_name,
            );
            json!({
                "app_name": call.app_name,
                "app_icon": call.app_icon,
                "replaces_id": call.replaces_id,
                "summary": call.summary,
                "body": call.body,
                "actions": call.actions,
                "timeout": call.timeout,
            })
        }
        None => Json::Null,
    };

    // The inbox stayed durable across the queued show: the baseline's
    // initial marker and both new approvals are all still there. The
    // adapter keeps no delivered-id history of its own — the ids are the
    // plugin tracker's (the tracked-show check above proves the show was
    // tracked), and nothing here closes, retires or remembers notices.
    let approvals = service
        .snapshot(4_000_000)
        .expect("the snapshot answers")
        .items
        .into_iter()
        .filter(|item| item.kind == apprafter_desktop_ipc::InboxKind::Approval)
        .count();
    insert(&mut checks, "inbox_durable", approvals == 3);

    // WI-983: the click's own evidence — the sink's record is the whole
    // activation story. Exactly one activation, exactly the carried target;
    // the duplicate signal after it answered nothing.
    let activations = activated.lock().expect("the activation record").clone();
    insert(
        &mut checks,
        "native_action_activates_exact_target",
        activations == vec!["prod".to_owned()],
    );
    insert(
        &mut checks,
        "duplicate_identity_cannot_navigate",
        activations.len() == 1,
    );

    // WI-987 (cutoff cf10b32d): the lock-time withdrawal, on the REAL wire.
    // Cycle 4 adds one more genuinely new approval — the second PRE-LOCK
    // notice (its server id will be 42), so the first lock's cut covers one
    // TAPPED id (41: its click identity was consumed by the WI-983 click
    // above) and one untouched one (42). Both are still tracked by the
    // server: a tap spent the route, not the notice.
    scripted.set_plan_set(&["plan-1", "plan-2", "plan-3", "plan-4"]);
    clock.advance(61_000);
    runtime.wake();
    await_condition("the fourth cycle reads", || scripted.call_count() >= 4);
    await_condition("the second pre-lock notice arrives", || {
        calls.lock().expect("the recorder's calls").len() == 2
    });
    std::thread::park_timeout(Duration::from_millis(300));

    let click_id = |what: &'static str, id: u32| {
        recorder
            .emit_signal(
                None::<&str>,
                "/org/freedesktop/Notifications",
                "org.freedesktop.Notifications",
                "ActionInvoked",
                &(id, "default".to_string()),
            )
            .unwrap_or_else(|e| panic!("{what}: the owned bus refused the signal: {e}"));
    };
    // The fixture's direct shows: the SAME production transport (reserve
    // before show, checked monotonic ids), one generic B100 notice per
    // call, each queued to the owned server.
    let transport = adapter.transport();
    let direct_show =
        |what: &'static str| match transport(&apprafter_desktop::notifier::words::ApprovalNotice {
            target: "prod".to_owned(),
            eligible: 2,
            title: "Approval needed".to_owned(),
            body: "prod: 2 changes wait for your approval".to_owned(),
        }) {
            apprafter_desktop::notifier::runtime::NoticeOutcome::Queued { id } => id,
            other => panic!("{what}: the direct show did not queue: {other:?}"),
        };

    // The lock transition, exactly as the shell's hook drives it: the gate
    // forwards once; the click routes die SYNCHRONOUSLY, on this thread;
    // the cut spans every issued id; the runner job itself is HELD — the
    // recorder has been asked nothing.
    gate.on_lock_state(true, true);
    assert_eq!(
        *drives.lock().expect("the drive count"),
        1,
        "exactly one runner job started, held"
    );
    assert!(
        closes.lock().expect("the recorder's closes").is_empty(),
        "the held runner asked the server nothing yet"
    );
    insert(
        &mut checks,
        "the_lock_held_the_withdrawal",
        closes.lock().expect("the recorder's closes").is_empty(),
    );

    // The routes died at the lock, before any close: a late click for
    // either pre-lock id answers nothing ALREADY.
    click_id("the tapped id's late click while the runner is held", 41);
    std::thread::park_timeout(Duration::from_millis(300));
    click_id("the untouched id's late click while the runner is held", 42);
    std::thread::park_timeout(Duration::from_millis(300));
    insert(
        &mut checks,
        "routes_invalidated_before_the_close_ran",
        activated.lock().expect("the activation record").len() == 1,
    );

    // While the runner is HELD, the FILES store's cycle is still admitted:
    // one more genuinely new approval shows (its id 3 is issued AFTER the
    // cut, beyond it) — it must never be touched by this episode's close.
    scripted.set_plan_set(&["plan-1", "plan-2", "plan-3", "plan-4", "plan-5"]);
    clock.advance(61_000);
    runtime.wake();
    await_condition("the fifth cycle reads", || scripted.call_count() >= 5);
    await_condition("the post-lock notice arrives", || {
        calls.lock().expect("the recorder's calls").len() == 3
    });
    std::thread::park_timeout(Duration::from_millis(300));

    // The release: the runner drains the cut ids in bounded batches
    // outside every guard. The proof is the RECORDED CloseNotification
    // pair with the expected server ids — both pre-lock ids, the tapped
    // one included — never the queued API `Ok` (GOTCHA-646).
    release_one("the first episode's runner");
    await_condition("both pre-lock closes are recorded", || {
        closes.lock().expect("the recorder's closes").len() == 2
    });
    let recorded_closes = closes.lock().expect("the recorder's closes").clone();
    let mut closed_ids = recorded_closes
        .iter()
        .map(|close| close.id)
        .collect::<Vec<_>>();
    closed_ids.sort_unstable();
    insert(
        &mut checks,
        "withdrawal_closed_both_pre_lock_notices",
        closed_ids == vec![41, 42],
    );
    insert(
        &mut checks,
        "close_senders_are_the_plugin_s_connection",
        recorded_closes
            .iter()
            .all(|close| !close.sender.is_empty() && close.sender != recorder_name),
    );
    insert(
        &mut checks,
        "held_close_left_the_post_lock_notice_alone",
        !closed_ids.contains(&43),
    );

    // Duplicate lock notification: the same episode repeats nothing — no
    // runner job, no close, and the post-lock notice stays unharmed.
    gate.on_lock_state(true, true);
    assert_eq!(
        *drives.lock().expect("the drive count"),
        1,
        "the duplicate started no runner"
    );
    assert_eq!(
        closes.lock().expect("the recorder's closes").len(),
        2,
        "the duplicate closed nothing further"
    );
    insert(
        &mut checks,
        "duplicate_lock_repeated_nothing",
        closed_ids == vec![41, 42],
    );

    // Post-lock normal behavior: the notice the lock let through is still
    // tracked, and its click still activates.
    click_id("the post-lock notice's click", 43);
    await_condition("the post-lock notice still activates", || {
        activated.lock().expect("the activation record").len() == 2
    });
    insert(
        &mut checks,
        "post_lock_click_still_activates",
        *activated.lock().expect("the activation record")
            == vec!["prod".to_owned(), "prod".to_owned()],
    );

    // TWO EPISODES vs the HELD runner: a direct show (server id 44) after
    // this episode's unlock, a lock whose job is HELD again, another
    // direct show (45), and a further lock — which must COALESCE into the
    // still-held runner, spawning nothing.
    assert_eq!(direct_show("the two-episode show X"), 4, "checked ids");
    await_condition("show X arrives", || {
        calls.lock().expect("the recorder's calls").len() == 4
    });
    std::thread::park_timeout(Duration::from_millis(300));
    gate.on_lock_state(false, true);
    gate.on_lock_state(true, true);
    assert_eq!(
        *drives.lock().expect("the drive count"),
        2,
        "episode two's job"
    );
    assert_eq!(direct_show("the two-episode show Y"), 5, "checked ids");
    await_condition("show Y arrives", || {
        calls.lock().expect("the recorder's calls").len() == 5
    });
    std::thread::park_timeout(Duration::from_millis(300));
    gate.on_lock_state(false, true);
    gate.on_lock_state(true, true);
    assert_eq!(
        *drives.lock().expect("the drive count"),
        2,
        "the third episode coalesced into the held runner: no third spawn"
    );
    insert(
        &mut checks,
        "two_episodes_coalesced_into_one_runner",
        *drives.lock().expect("the drive count") == 2,
    );
    // The release drains BOTH episodes' cut ids — the earlier episode's
    // 43 included: a later lock withdraws what the earlier one let
    // through, and each id closes exactly once.
    release_one("the coalesced runner");
    await_condition("both episodes' closes are recorded", || {
        closes.lock().expect("the recorder's closes").len() == 5
    });
    let mut coalesced_ids = closes
        .lock()
        .expect("the recorder's closes")
        .iter()
        .map(|close| close.id)
        .collect::<Vec<_>>();
    coalesced_ids.sort_unstable();
    insert(
        &mut checks,
        "later_episodes_close_their_own_shows",
        coalesced_ids == (41..=45).collect::<Vec<_>>(),
    );

    // MORE THAN 32 outstanding: 33 direct shows (ids 6..=38, server ids
    // 46..=78) — the click table holds only the last 32 routes, but the
    // cut covers EVERY issued id. One episode, held, then released: all
    // 33 must be closed, none omitted.
    for _ in 0..33 {
        direct_show("an over-32 show");
    }
    await_condition("all 33 over-32 shows arrive", || {
        calls.lock().expect("the recorder's calls").len() == 38
    });
    std::thread::park_timeout(Duration::from_millis(300));
    gate.on_lock_state(false, true);
    gate.on_lock_state(true, true);
    assert_eq!(
        *drives.lock().expect("the drive count"),
        3,
        "episode four's job"
    );
    release_one("the over-32 runner");
    await_condition("all 33 over-32 closes are recorded", || {
        closes.lock().expect("the recorder's closes").len() == 38
    });
    let mut over32_ids = closes
        .lock()
        .expect("the recorder's closes")
        .iter()
        .map(|close| close.id)
        .collect::<Vec<_>>();
    over32_ids.sort_unstable();
    insert(
        &mut checks,
        "cutoff_covered_more_than_active_32",
        over32_ids == (41..=78).collect::<Vec<_>>(),
    );

    // DELAYED SHOW vs LOCK: the recorder's hold parks a queued show BEFORE
    // it is answered, so its registration is still pending at the lock —
    // its id 39 is reserved (route + ledger) and cut, the routes die, and
    // only then does registration complete. The close FOLLOWS the
    // registration here, so it still finds the notice and closes it — and
    // the late-registered notice's route is dead: its click navigates
    // nothing. The honest bound (said in the adapter's docs and logs, not
    // claimed away): a show not yet REGISTERED when its batch closes can
    // still miss its close.
    hold.store(true, Ordering::SeqCst);
    assert_eq!(direct_show("the delayed show"), 39, "queued while held");
    gate.on_lock_state(false, true);
    gate.on_lock_state(true, true);
    assert_eq!(
        *drives.lock().expect("the drive count"),
        4,
        "episode five's job"
    );
    hold.store(false, Ordering::SeqCst);
    await_condition("the delayed show registers", || {
        calls.lock().expect("the recorder's calls").len() == 39
    });
    std::thread::park_timeout(Duration::from_millis(300));
    release_one("the delayed-show runner");
    await_condition("the delayed show's close is recorded", || {
        closes.lock().expect("the recorder's closes").len() == 39
    });
    let mut final_ids = closes
        .lock()
        .expect("the recorder's closes")
        .iter()
        .map(|close| close.id)
        .collect::<Vec<_>>();
    final_ids.sort_unstable();
    insert(
        &mut checks,
        "delayed_registration_closed_when_the_close_follows",
        final_ids == (41..=79).collect::<Vec<_>>(),
    );
    click_id("the late-registered show's click", 79);
    std::thread::park_timeout(Duration::from_millis(300));
    insert(
        &mut checks,
        "a_late_registered_show_has_no_post_lock_route",
        *activated.lock().expect("the activation record")
            == vec!["prod".to_owned(), "prod".to_owned()],
    );

    let ok = checks.values().all(|v| v.as_bool() == Some(true));
    emit(
        &owned.evidence,
        &json!({
            "ok": ok,
            "server": "org.freedesktop.Notifications (owned private bus)",
            "backend": "tauri-plugin-notification 2.7 (notify-rust/zbus) via notifier::native_notice",
            "recorder_unique_name": recorder_name,
            "notify_count": snapshot_calls.len(),
            "checks": checks,
            "payload": wire,
            "activations": activations,
            "final_activations": activated.lock().expect("the activation record").clone(),
            "close_calls": final_ids,
            "runner_spawns": *drives.lock().expect("the drive count"),
            "synthetic_only": true,
        }),
    );
    runtime.quit();
    drop(app);
    if ok {
        0
    } else {
        1
    }
}

/// The env-cleared probe child's entry: `sealed();` FIRST — the guard
/// grants this exact function its plugin names on exactly this shape —
/// then the owned arguments, then everything else.
#[test]
#[ignore = "run by the_native_adapter_delivers_one_generic_notice_on_an_owned_private_bus as its sealed child"]
fn notifier_bus_probe() {
    sealed();
    std::process::exit(run());
}

/// The probe awaits the runtime's real service handle through the same
/// bounded condition shape.
fn await_service(what: &str, runtime: &Arc<NotifierRuntime>) -> Arc<NotifierService> {
    let deadline = Instant::now() + ARRIVAL_BOUND;
    loop {
        if let Ok(service) = runtime.service() {
            return service;
        }
        assert!(
            Instant::now() < deadline,
            "{what} never happened — deadlock or silence?"
        );
        std::thread::park_timeout(POLL_STEP);
    }
}
