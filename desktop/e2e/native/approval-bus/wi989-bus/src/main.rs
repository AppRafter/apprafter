// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! WI-989's owned-bus helper — the two D-Bus roles the approval journey needs
//! on the ONE private session bus the journey's launcher creates:
//!
//! * `notify-recorder`: owns `org.freedesktop.Notifications` on the given
//!   address ONLY, records every `Notify` verbatim (plus `CloseNotification`)
//!   as JSONL evidence, answers like a real server (a fresh id, the
//!   tracked-show contract left to the sender), answers the two queries a
//!   notification server carries (`GetCapabilities`,
//!   `GetServerInformation`), and turns a `click <id>` line in its click
//!   file into the REAL `ActionInvoked(id, "default")` signal — the very
//!   wire a desktop notification server sends when the user clicks a
//!   notice's body (the WI-980 owned-bus proof's click shape). The D-Bus
//!   daemon itself stamps the sender's unique name on the message, so the
//!   app-side signal match sees exactly what a real server's click is.
//! * `tray-watcher`: owns `org.kde.StatusNotifierWatcher`, records every
//!   `RegisterStatusNotifierItem` and emits the spec's
//!   `StatusNotifierItemRegistered` signal, then reads the registered
//!   item's REAL StatusNotifierItem properties (`Id`, `Title`, `Status`,
//!   `IconName`, `IconPixmap`, `ToolTip`, …) over `Properties.Get` — the
//!   production KSNI output, recorded as evidence. While running it re-reads
//!   `Title`/`IconPixmap`/`ToolTip` every few seconds and appends a line only
//!   when a value CHANGED, so the journey sees what the tray showed before
//!   and after approvals arrived. It answers `IsStatusNotifierHostRegistered`
//!   `true` (the one answer an item side may ask for) and announces the host
//!   on the spec's signal.
//!
//! Honesty rules: the address comes from `--address` and nowhere else (no
//! ambient `DBUS_SESSION_BUS_ADDRESS` read, no session fallback — a refused
//! address exits 2 before any connection); every delivered fact goes to the
//! JSONL evidence file line-by-line, flushed per line, so a later kill loses
//! nothing already recorded. The process exits 0 when its stop file appears.
//! The journey owns the lifecycle; this helper owns only its two bus names
//! and its evidence.
use std::collections::HashMap;
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::os::unix::fs::FileTypeExt;
use std::path::{Path, PathBuf};
use std::process::exit;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::sleep;
use std::time::Duration;

use zbus::blocking::Connection;
use zbus::message::Header;
use zbus::zvariant::OwnedValue;

const POLL: Duration = Duration::from_millis(100);
/// The re-read cadence and cap (10 minutes of watching at most).
const REREAD_EVERY: Duration = Duration::from_secs(5);
const REREAD_MAX_ROUNDS: u32 = 120;

/// The append-only JSONL evidence writer: one line per fact, flushed at once.
/// Every line carries `at`, UNIX millis, so the journey can order wire facts
/// against its own timeline (flip instants, read instants).
struct Evidence(Mutex<File>);

impl Evidence {
    fn open(path: &Path) -> Evidence {
        let file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .unwrap_or_else(|e| die(1, &format!("evidence file {}: {e}", path.display())));
        Evidence(Mutex::new(file))
    }

    fn write(&self, mut value: serde_json::Value) {
        let at = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);
        if let Some(map) = value.as_object_mut() {
            map.insert("at".to_owned(), serde_json::json!(at));
        }
        let mut file = self.0.lock().expect("the evidence lock");
        let _ = writeln!(file, "{value}");
        let _ = file.flush();
    }
}

fn die(code: i32, message: &str) -> ! {
    eprintln!("wi989-bus: {message}");
    exit(code)
}

/// The owned address contract, checked BEFORE any connection: exactly one
/// `unix:path=<socket>,guid=<32 hex>` line, the socket a real socket file.
/// This is the WI-980 launcher's shape; the journey re-checks it independently.
fn check_address(address: &str) {
    if address.contains(';') {
        die(2, "multiple addresses are not the owned contract");
    }
    let rest = address.strip_prefix("unix:path=").unwrap_or_else(|| {
        die(
            2,
            &format!("the owned address must be a unix:path, got {address:?}"),
        )
    });
    let (socket, keys) = rest
        .split_once(',')
        .unwrap_or_else(|| die(2, "the owned address carries no guid"));
    let guid = keys
        .strip_prefix("guid=")
        .unwrap_or_else(|| die(2, "the owned address's only extra key must be guid="));
    if guid.len() != 32 || !guid.chars().all(|c| c.is_ascii_hexdigit()) {
        die(2, "the owned guid is not 32 hex characters");
    }
    let path = Path::new(socket);
    if !path.is_absolute() {
        die(2, &format!("the owned socket {socket:?} is not absolute"));
    }
    match fs::metadata(path) {
        Ok(meta) if meta.file_type().is_socket() => {}
        Ok(_) => die(2, &format!("the owned socket {socket:?} is not a socket")),
        Err(e) => die(2, &format!("the owned socket {socket:?} is not there: {e}")),
    }
}

struct Args {
    address: String,
    evidence: PathBuf,
    ready: PathBuf,
    click: Option<PathBuf>,
    stop: PathBuf,
}

fn parse_args(role: &str, usage: &str) -> Args {
    let mut address = None;
    let mut evidence = None;
    let mut ready = None;
    let mut click = None;
    let mut stop = None;
    // argv[0] is the program, argv[1] the role — flags start at 2.
    let mut argv = std::env::args().skip(2);
    while let Some(arg) = argv.next() {
        let mut parts = arg.splitn(2, '=');
        let flag = parts.next().unwrap_or_default().to_owned();
        let inline = parts.next().map(str::to_owned);
        let mut take = |slot: &mut Option<String>| {
            let value = inline.clone().or_else(|| argv.next());
            match value {
                Some(value) => *slot = Some(value),
                None => die(2, &format!("missing value after {flag}")),
            }
        };
        match flag.as_str() {
            "--address" => take(&mut address),
            "--evidence" => take(&mut evidence),
            "--ready" => take(&mut ready),
            "--click" => take(&mut click),
            "--stop" => take(&mut stop),
            _ => die(2, &format!("unknown argument for {role}: {arg}")),
        }
    }
    let (address, evidence, ready, stop) = match (address, evidence, ready, stop) {
        (Some(a), Some(e), Some(r), Some(s)) => {
            (a, PathBuf::from(e), PathBuf::from(r), PathBuf::from(s))
        }
        _ => die(2, usage),
    };
    check_address(&address);
    Args {
        address,
        evidence,
        ready,
        click: click.map(PathBuf::from),
        stop,
    }
}

/// Drive the connection's executor forever on a thread of our own. zbus's
/// internal executor thread exits as soon as its queue is briefly empty
/// (`while !executor.is_empty()`), which strands a pure SERVER connection:
/// incoming method calls are never dispatched and every caller answers
/// NoReply (probe-verified). One `tick()` per loop iteration parks on the
/// executor's own event until a task exists, so an always-ticking thread is
/// the reliable server shape.
fn drive_executor(connection: &Connection) {
    let executor = connection.inner().executor().clone();
    std::thread::Builder::new()
        .name("wi989-bus executor".into())
        .spawn(move || {
            async_io::block_on(async move {
                loop {
                    executor.tick().await;
                }
            })
        })
        .expect("the executor thread spawns");
}

/// Connect AND serve the role's object at build time (the WI-980 recorder's
/// shape: an interface registered by the builder dispatches from the start —
/// a post-build `object_server().at()` missed incoming calls in the probe).
fn connect_serving(args: &Args, well_known: &str, path: &str, iface: impl zbus::object_server::Interface) -> Connection {
    zbus::blocking::connection::Builder::address(args.address.as_str())
        .and_then(|builder| builder.name(well_known))
        .and_then(|builder| builder.serve_at(path, iface))
        .and_then(|builder| builder.build())
        .unwrap_or_else(|e| die(1, &format!("could not own {well_known} on the owned bus: {e}")))
}

fn mark_ready(path: &Path, connection: &Connection) {
    let unique = connection
        .unique_name()
        .map(|name| name.to_string())
        .unwrap_or_default();
    if let Err(e) = fs::write(path, format!("{unique}\n")) {
        die(1, &format!("the ready file {}: {e}", path.display()));
    }
}

fn stop_present(path: &Path) -> bool {
    path.exists()
}

/// The recorded server: answers `Notify` with a fresh id (the WI-980
/// proof's 41-up shape), records every call verbatim, trusts no words.
struct Recorder {
    evidence: Arc<Evidence>,
    next_id: AtomicU32,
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
        hints: HashMap<String, OwnedValue>,
        timeout: i32,
    ) -> u32 {
        let id = self.next_id.fetch_add(1, Ordering::SeqCst);
        let hint_keys: Vec<&String> = hints.keys().collect();
        self.evidence.write(serde_json::json!({
            "kind": "notify",
            "id": id,
            "sender": header.sender().map(|s| s.to_string()).unwrap_or_default(),
            "app_name": app_name,
            "app_icon": app_icon,
            "replaces_id": replaces_id,
            "summary": summary,
            "body": body,
            "actions": actions,
            "hint_keys": hint_keys,
            "timeout": timeout,
        }));
        id
    }

    fn close_notification(&self, id: u32) {
        self.evidence
            .write(serde_json::json!({ "kind": "close", "id": id }));
    }

    fn get_capabilities(&self) -> Vec<String> {
        vec!["actions".to_owned()]
    }

    fn get_server_information(&self) -> (String, String, String, String) {
        (
            "AppRafter owned recorder (WI-989)".to_owned(),
            "apprafter".to_owned(),
            "0.1.0".to_owned(),
            "1.2".to_owned(),
        )
    }
}

/// The click thread: `click <id>` in the click file becomes the REAL
/// `ActionInvoked(id, "default")` signal on the owned bus — a user's click,
/// never a fabricated navigation event. Consumed lines are truncated, and
/// every emission is evidence, success or refusal.
fn run_clicks(connection: &Connection, evidence: &Arc<Evidence>, click: &Path, stop: &Path) {
    let connection = connection.clone();
    let evidence = Arc::clone(evidence);
    let click = click.to_path_buf();
    let stop = stop.to_path_buf();
    std::thread::spawn(move || loop {
        if stop_present(&stop) {
            exit(0);
        }
        if let Ok(text) = fs::read_to_string(&click) {
            if let Some(line) = text.lines().find(|line| line.starts_with("click")) {
                let id = line
                    .split_whitespace()
                    .nth(1)
                    .and_then(|word| word.parse::<u32>().ok());
                match id {
                    Some(id) => {
                        let emitted = connection.emit_signal(
                            None::<&str>,
                            "/org/freedesktop/Notifications",
                            "org.freedesktop.Notifications",
                            "ActionInvoked",
                            &(id, "default"),
                        );
                        match emitted {
                            Ok(()) => evidence.write(serde_json::json!({
                                "kind": "action-invoked", "id": id, "action": "default",
                            })),
                            Err(error) => evidence.write(serde_json::json!({
                                "kind": "action-invoked-error", "id": id,
                                "error": error.to_string(),
                            })),
                        }
                        let _ = fs::write(&click, "");
                    }
                    None => {
                        evidence.write(serde_json::json!({
                            "kind": "click-refused", "line": line,
                            "error": "no numeric id",
                        }));
                        let _ = fs::write(&click, "");
                    }
                }
            }
        }
        sleep(POLL);
    });
}

fn notify_recorder(args: Args) -> i32 {
    fs::create_dir_all(&args.evidence)
        .unwrap_or_else(|e| die(1, &format!("the evidence dir {}: {e}", args.evidence.display())));
    let evidence = Arc::new(Evidence::open(&args.evidence.join("notify-recorder.jsonl")));
    let click = args
        .click
        .clone()
        .unwrap_or_else(|| die(2, "notify-recorder requires --click"));
    let recorder = Recorder {
        evidence: Arc::clone(&evidence),
        next_id: AtomicU32::new(41), // the WI-980 proof's answer shape
    };
    let connection = connect_serving(&args, "org.freedesktop.Notifications", "/org/freedesktop/Notifications", recorder);
    evidence.write(serde_json::json!({
        "kind": "ready", "own": "org.freedesktop.Notifications",
    }));
    mark_ready(&args.ready, &connection);
    drive_executor(&connection);
    run_clicks(&connection, &evidence, &click, &args.stop);
    while !stop_present(&args.stop) {
        sleep(POLL);
    }
    evidence.write(serde_json::json!({ "kind": "stopped" }));
    0
}

/// The `com.canonical.dbusmenu.GetLayout` reply's exact wire shapes: the
/// layout struct recurses through variants, so the children ride `OwnedValue`
/// and only the Debug text of the whole tree is ever recorded (the labels the
/// oracle greps live inside it, verbatim).
#[derive(serde::Deserialize, zvariant::Type, Debug)]
#[zvariant(signature = "(u(ia{sv}av))")]
struct MenuLayoutReply {
    revision: u32,
    layout: MenuNode,
}

#[derive(serde::Deserialize, zvariant::Type, Debug)]
#[zvariant(signature = "(ia{sv}av)")]
struct MenuNode {
    id: i32,
    props: HashMap<String, OwnedValue>,
    children: Vec<OwnedValue>,
}

/// Read the tray menu's layout over `com.canonical.dbusmenu.GetLayout` — the
/// real production menu wire. The layout's Debug text carries the items'
/// labels verbatim, among them the tray's disabled HEADER item, whose words
/// are the model's own status line ("the notifier has not answered yet" /
/// "no pending approvals" / "1 approval pending").
fn read_menu_layout(connection: &Connection, service: &str) -> serde_json::Value {
    let proxy = zbus::blocking::Proxy::new(connection, service, "/MenuBar", "com.canonical.dbusmenu");
    match proxy {
        Ok(proxy) => match proxy.call::<_, _, MenuLayoutReply>(
            "GetLayout",
            &(0i32, 1i32, Vec::<String>::new()),
        ) {
            Ok(reply) => serde_json::json!({
                "ok": true,
                "revision": reply.revision,
                "text": format!("{:?}", reply.layout),
            }),
            Err(error) => serde_json::json!({ "ok": false, "error": error.to_string() }),
        },
        Err(error) => serde_json::json!({ "ok": false, "error": error.to_string() }),
    }
}

/// Read ONE StatusNotifierItem property over `Properties.Get` — the real
/// production output, recorded as Debug text (pixmap bytes stay opaque here;
/// their change IS the observable, not their pixels).
fn read_item_prop(connection: &Connection, service: &str, property: &str) -> serde_json::Value {
    let proxy = zbus::blocking::Proxy::new(
        connection,
        service,
        "/StatusNotifierItem",
        "org.freedesktop.DBus.Properties",
    );
    match proxy {
        Ok(proxy) => {
            match proxy.call::<_, _, OwnedValue>("Get", &("org.kde.StatusNotifierItem", property)) {
                Ok(value) => serde_json::json!({ "ok": true, "text": format!("{value:?}") }),
                Err(error) => serde_json::json!({ "ok": false, "error": error.to_string() }),
            }
        }
        Err(error) => serde_json::json!({ "ok": false, "error": error.to_string() }),
    }
}

/// The item-change watcher outside the interface: every few seconds, the
/// known items' `Title`/`IconPixmap`/`ToolTip` again — a line ONLY when a
/// value changed, so the journey sees exactly what the tray showed before
/// and after approvals arrived.
fn run_rereads(
    items: Arc<Mutex<Vec<String>>>,
    evidence: Arc<Evidence>,
    connection: Connection,
    stop: PathBuf,
) {
    std::thread::spawn(move || {
        let mut last: HashMap<(String, String), String> = HashMap::new();
        let mut rounds = 0;
        loop {
            if stop_present(&stop) || rounds >= REREAD_MAX_ROUNDS {
                return;
            }
            sleep(REREAD_EVERY);
            rounds += 1;
            let snapshot = items.lock().expect("the item list").clone();
            for service in snapshot {
                for property in ["Title", "IconPixmap", "ToolTip"] {
                    let value = read_item_prop(&connection, &service, property);
                    let text = value["ok"]
                        .as_bool()
                        .unwrap_or(false)
                        .then(|| value["text"].as_str().unwrap_or_default().to_owned());
                    if let Some(text) = text {
                        let key = (service.clone(), property.to_owned());
                        let fresh = last.get(&key).is_none_or(|seen| *seen != text);
                        if fresh {
                            evidence.write(serde_json::json!({
                                "kind": "item-changed",
                                "service": service,
                                "prop": property,
                                "value": text,
                            }));
                            last.insert(key, text);
                        }
                    }
                }
                // The menu's layout again: the header's words move with the
                // tray's status (starting → no pending approvals → N pending),
                // the journey's discriminating oracle.
                let layout = read_menu_layout(&connection, &service);
                let text = layout["ok"]
                    .as_bool()
                    .unwrap_or(false)
                    .then(|| layout["text"].as_str().unwrap_or_default().to_owned());
                if let Some(text) = text {
                    let key = (service.clone(), "__menu__".to_owned());
                    let fresh = last.get(&key).is_none_or(|seen| *seen != text);
                    if fresh {
                        evidence.write(serde_json::json!({
                            "kind": "menu-layout",
                            "service": service,
                            "value": text,
                        }));
                        last.insert(key, text);
                    }
                }
            }
        }
    });
}

struct Watcher {
    evidence: Arc<Evidence>,
    items: Arc<Mutex<Vec<String>>>,
    registrations: Arc<Mutex<std::sync::mpsc::Sender<String>>>,
}

#[zbus::interface(name = "org.kde.StatusNotifierWatcher")]
impl Watcher {
    fn register_status_notifier_item(&self, service: String) {
        {
            let mut items = self.items.lock().expect("the item list");
            if !items.contains(&service) {
                items.push(service.clone());
            }
        }
        self.evidence
            .write(serde_json::json!({ "kind": "register", "service": service }));
        // The wire work (the spec's signal, then the item's real properties)
        // happens on the connected main loop — see tray_watcher.
        let _ = self
            .registrations
            .lock()
            .expect("the registration sender")
            .send(service);
    }

    fn register_status_notifier_host(&self, service: String) {
        self.evidence
            .write(serde_json::json!({ "kind": "register-host", "service": service }));
    }

    #[zbus(property)]
    fn registered_status_notifier_items(&self) -> Vec<String> {
        self.items.lock().expect("the item list").clone()
    }

    #[zbus(property)]
    fn is_status_notifier_host_registered(&self) -> bool {
        true
    }

    #[zbus(property)]
    fn protocol_version(&self) -> i32 {
        0
    }
}

/// The wire work for one registered item: the spec's registration signal
/// (the daemon stamps this connection's unique name as the sender, so an
/// app-side match sees exactly what a real watcher sends), then the item's
/// real properties — the production KSNI output.
fn announce_item(connection: &Connection, evidence: &Arc<Evidence>, service: &str) {
    let _ = connection.emit_signal(
        None::<&str>,
        "/StatusNotifierWatcher",
        "org.kde.StatusNotifierWatcher",
        "StatusNotifierItemRegistered",
        &(service,),
    );
    let evidence = Arc::clone(evidence);
    let service = service.to_owned();
    let owned = connection.clone();
    std::thread::spawn(move || {
        for property in [
            "Id",
            "Category",
            "Title",
            "Status",
            "IconName",
            "IconPixmap",
            "ToolTip",
            "ItemIsMenu",
            "Menu",
            "XAyatanaLabel",
        ] {
            let value = read_item_prop(&owned, &service, property);
            evidence.write(serde_json::json!({
                "kind": "item-prop",
                "service": service,
                "prop": property,
                "value": value,
            }));
        }
        // The menu's layout at registration: the header's words are the
        // tray's status line, the most discriminating wire fact the item
        // carries.
        let layout = read_menu_layout(&owned, &service);
        evidence.write(serde_json::json!({
            "kind": "menu-layout",
            "service": service,
            "value": layout,
        }));
    });
}

fn tray_watcher(args: Args) -> i32 {
    fs::create_dir_all(&args.evidence)
        .unwrap_or_else(|e| die(1, &format!("the evidence dir {}: {e}", args.evidence.display())));
    let evidence = Arc::new(Evidence::open(&args.evidence.join("tray-watcher.jsonl")));
    let items = Arc::new(Mutex::new(Vec::new()));
    // The interface object exists before the connection does (it is served
    // BY the builder), so registrations flow out through a channel and the
    // connected main loop does the wire work.
    let (tx, rx) = std::sync::mpsc::channel::<String>();
    let watcher = Watcher {
        evidence: Arc::clone(&evidence),
        items: Arc::clone(&items),
        registrations: Arc::new(Mutex::new(tx)),
    };
    let connection = connect_serving(&args, "org.kde.StatusNotifierWatcher", "/StatusNotifierWatcher", watcher);
    // A host is here: the spec's signal, once, before anything registers.
    let _ = connection.emit_signal(
        None::<&str>,
        "/StatusNotifierWatcher",
        "org.kde.StatusNotifierWatcher",
        "StatusNotifierHostRegistered",
        &(),
    );
    evidence.write(serde_json::json!({
        "kind": "ready", "own": "org.kde.StatusNotifierWatcher",
    }));
    mark_ready(&args.ready, &connection);
    drive_executor(&connection);
    run_rereads(items, evidence.clone(), connection.clone(), args.stop.clone());
    // The registration loop: one registered item at a time, the spec's
    // signal plus its real properties on the wire.
    while !stop_present(&args.stop) {
        match rx.try_recv() {
            Ok(service) => announce_item(&connection, &evidence, &service),
            Err(std::sync::mpsc::TryRecvError::Empty) => sleep(POLL),
            Err(std::sync::mpsc::TryRecvError::Disconnected) => break,
        }
    }
    evidence.write(serde_json::json!({ "kind": "stopped" }));
    0
}

fn main() {
    let mut argv = std::env::args().skip(1);
    let role = argv.next().unwrap_or_default();
    let usage = |role: &str| {
        format!(
            "usage: wi989-bus {role} --address <unix:path=…,guid=…> --evidence <dir> \
             --ready <file> --stop <file>[ --click <file>]"
        )
    };
    match role.as_str() {
        "notify-recorder" => exit(notify_recorder(parse_args(&role, &usage(&role)))),
        "tray-watcher" => exit(tray_watcher(parse_args(&role, &usage(&role)))),
        other => die(2, &format!("unknown role {other:?}; {}", usage("<role>"))),
    }
}
