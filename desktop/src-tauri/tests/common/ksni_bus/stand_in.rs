// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The SNI watcher stand-in: parent-side only, never the adapter. It owns
//! `org.kde.StatusNotifierWatcher` on the private bus, serves the two properties
//! the production probe reads, counts every registration (and every host
//! registration attempt — ksni never makes one), appends the registered services
//! to its served item list, and prunes an entry only when the bus itself says
//! its owner vanished (`NameOwnerChanged`, new owner none) — what real watchers
//! do, so later assertions cannot lie.
//!
//! The causal journal is the fixture's memory: every registration, the
//! host-property flip and every prune are recorded in order with the service
//! they concern. The host-false scenario proves registration-before-refusal
//! from this journal and the counters — never from reading the instantaneous
//! list at an assumed moment — and the prune is asserted only after the child's
//! disconnect was observed, never by waiting for no message.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_lite::StreamExt;
use zbus::names::WellKnownName;
use zbus::Connection;

use crate::ksni_bus::protocol::{WATCHER, WATCHER_IFACE, WATCHER_PATH};

/// How long `start` waits for the stand-in to own its name before failing.
const READY_BOUND: Duration = Duration::from_secs(10);
/// How often the prune loop re-checks its stop flag between signals.
const PRUNE_TICK: Duration = Duration::from_millis(200);
/// How long `stop` waits for the stand-in thread to have finished.
const STOP_BOUND: Duration = Duration::from_secs(5);

/// One causal journal entry: what happened, and to which service.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JournalEntry {
    /// `RegisterStatusNotifierItem(service)` was served; the service is in the
    /// served list from this entry onward.
    Registered(String),
    /// The host property flipped to `false` — the host-false control, fired
    /// inside the registration it was armed for, before ksni's own host read.
    HostFlippedFalse(String),
    /// The bus said the service's owner vanished; the entry was pruned. This is
    /// the ONLY way an entry leaves the list.
    Pruned(String),
}

/// The stand-in's shared state: the journal, the served list and the counters.
struct StandInState {
    journal: Mutex<Vec<JournalEntry>>,
    items: Mutex<Vec<String>>,
    host: AtomicBool,
    deny_after_register: AtomicBool,
    deny_fired: AtomicBool,
    registers: AtomicUsize,
    host_registers: AtomicUsize,
    prunes: AtomicUsize,
}

impl StandInState {
    fn new(deny_after_register: bool) -> Arc<Self> {
        Arc::new(Self {
            journal: Mutex::new(Vec::new()),
            items: Mutex::new(Vec::new()),
            host: AtomicBool::new(true),
            deny_after_register: AtomicBool::new(deny_after_register),
            deny_fired: AtomicBool::new(false),
            registers: AtomicUsize::new(0),
            host_registers: AtomicUsize::new(0),
            prunes: AtomicUsize::new(0),
        })
    }

    fn journal(&self) -> Vec<JournalEntry> {
        self.journal.lock().unwrap().clone()
    }

    fn items(&self) -> Vec<String> {
        self.items.lock().unwrap().clone()
    }
}

/// The SNI watcher interface, served at [`WATCHER_PATH`].
struct WatcherIface {
    state: Arc<StandInState>,
    conn: Connection,
}

#[zbus::interface(name = "org.kde.StatusNotifierWatcher")]
impl WatcherIface {
    #[zbus(property)]
    async fn is_status_notifier_host_registered(&self) -> zbus::fdo::Result<bool> {
        Ok(self.state.host.load(Ordering::SeqCst))
    }

    #[zbus(property)]
    async fn registered_status_notifier_items(&self) -> zbus::fdo::Result<Vec<String>> {
        Ok(self.state.items())
    }

    async fn register_status_notifier_item(&self, service: &str) -> zbus::fdo::Result<()> {
        {
            let mut items = self.state.items.lock().unwrap();
            // Real watchers dedup by service: ksni's silent re-register after
            // a watcher recovery re-delivers the SAME service, and a
            // duplicate listing would make the production proof fail closed
            // (probe.rs: registration_verdict answers
            // Unknown{AmbiguousMatches} for two proven matches). The call
            // counter and the journal still record EVERY delivered
            // registration call, so registers() semantics are unchanged.
            if !items.iter().any(|item| item == service) {
                items.push(service.to_owned());
            }
            self.state.registers.fetch_add(1, Ordering::SeqCst);
            self.state
                .journal
                .lock()
                .unwrap()
                .push(JournalEntry::Registered(service.to_owned()));
        }
        // The host-false control: exactly one flip, INSIDE the registration it
        // was armed for — after the application's preflight answered ready and
        // before ksni's own post-registration host read.
        if self.state.deny_after_register.load(Ordering::SeqCst)
            && !self.state.deny_fired.swap(true, Ordering::SeqCst)
        {
            self.state.host.store(false, Ordering::SeqCst);
            self.state
                .journal
                .lock()
                .unwrap()
                .push(JournalEntry::HostFlippedFalse(service.to_owned()));
        }
        // A real watcher announces the item; best-effort, nothing subscribes.
        std::mem::drop(self.conn.emit_signal(
            None::<&str>,
            WATCHER_PATH,
            WATCHER_IFACE,
            "StatusNotifierItemRegistered",
            &(service,),
        ));
        Ok(())
    }

    async fn register_status_notifier_host(&self, _service: &str) -> zbus::fdo::Result<()> {
        // ksni never calls this (no call site exists in its source); the count
        // is the positive witness of that.
        self.state.host_registers.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
}

/// The stand-in thread's whole life, under its own async-io block-on: build the
/// connection, serve the interface, take the name, then prune on every observed
/// owner vanish until stopped or the bus is gone. `Ok` carries the connection
/// out to the parent's handle.
async fn serve(
    state: Arc<StandInState>,
    address: String,
    replacing: bool,
    stop: Arc<AtomicBool>,
    ready: Sender<Result<Connection, String>>,
) {
    let conn = match zbus::connection::Builder::address(address.as_str())
        .expect("the bus address parses")
        .build()
        .await
    {
        Ok(conn) => conn,
        Err(e) => {
            let _ = ready.send(Err(format!("the stand-in's connection failed: {e}")));
            return;
        }
    };
    // The interface serves before the name is taken, so no registration can
    // arrive at a name with nothing behind it. (zbus 5.19: `ObjectServer::at`.)
    if let Err(e) = conn
        .object_server()
        .at(
            WATCHER_PATH,
            WatcherIface {
                state: Arc::clone(&state),
                conn: conn.clone(),
            },
        )
        .await
    {
        let _ = ready.send(Err(format!("the watcher interface did not serve: {e}")));
        return;
    }
    let dbus = match zbus::fdo::DBusProxy::new(&conn).await {
        Ok(dbus) => dbus,
        Err(e) => {
            let _ = ready.send(Err(format!("the stand-in's bus proxy failed: {e}")));
            return;
        }
    };
    let name = WellKnownName::try_from(WATCHER).expect("the watcher name parses");
    let flags = if replacing {
        zbus::fdo::RequestNameFlags::ReplaceExisting | zbus::fdo::RequestNameFlags::AllowReplacement
    } else {
        zbus::fdo::RequestNameFlags::AllowReplacement.into()
    };
    match dbus.request_name(name, flags).await {
        Ok(zbus::fdo::RequestNameReply::PrimaryOwner) => {}
        Ok(other) => {
            let _ = ready.send(Err(format!(
                "the watcher name was not taken outright: {other:?}"
            )));
            return;
        }
        Err(e) => {
            let _ = ready.send(Err(format!("the watcher name request failed: {e}")));
            return;
        }
    }
    let mut vanished = match dbus.receive_name_owner_changed().await {
        Ok(stream) => stream,
        Err(e) => {
            let _ = ready.send(Err(format!("the owner watch failed: {e}")));
            return;
        }
    };
    let _ = ready.send(Ok(conn.clone()));
    loop {
        let next = futures_lite::future::or(async { vanished.next().await }, async {
            async_io::Timer::after(PRUNE_TICK).await;
            None
        })
        .await;
        if stop.load(Ordering::SeqCst) || conn.is_closed() {
            break;
        }
        let Some(signal) = next else { continue };
        let Ok(args) = signal.args() else { continue };
        if args.new_owner.is_none() {
            let name = args.name.to_string();
            let mut items = state.items.lock().unwrap();
            if let Some(at) = items.iter().position(|item| *item == name) {
                items.swap_remove(at);
                drop(items);
                state.prunes.fetch_add(1, Ordering::SeqCst);
                state
                    .journal
                    .lock()
                    .unwrap()
                    .push(JournalEntry::Pruned(name.clone()));
                std::mem::drop(conn.emit_signal(
                    None::<&str>,
                    WATCHER_PATH,
                    WATCHER_IFACE,
                    "StatusNotifierItemUnregistered",
                    &(name.as_str(),),
                ));
            }
        }
    }
}

/// The parent's handle on the running stand-in.
pub struct WatcherStandIn {
    state: Arc<StandInState>,
    conn: Connection,
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
    unfinished: Mutex<Option<String>>,
}

impl WatcherStandIn {
    /// Starts the stand-in on `address`, owning the watcher name with
    /// replacement allowed. With `deny_after_register`, the first registration
    /// flips the host property to `false` inside itself (the host-false case).
    pub fn start(address: &str, deny_after_register: bool) -> Self {
        Self::run(address, false, deny_after_register)
    }

    /// Starts a second-generation stand-in that takes the watcher name from
    /// its current owner outright: the bus reports a direct old→new owner
    /// move, which the production monitor classifies as a replacement.
    pub fn start_replacing(address: &str) -> Self {
        Self::run(address, true, false)
    }

    fn run(address: &str, replacing: bool, deny_after_register: bool) -> Self {
        let state = StandInState::new(deny_after_register);
        let (ready_tx, ready_rx) = mpsc::channel::<Result<Connection, String>>();
        let stop = Arc::new(AtomicBool::new(false));
        let thread_address = address.to_owned();
        let thread_state = Arc::clone(&state);
        let thread_stop = Arc::clone(&stop);
        let thread = std::thread::Builder::new()
            .name("ksni-bus-watcher-stand-in".into())
            .spawn(move || {
                async_io::block_on(serve(
                    thread_state,
                    thread_address,
                    replacing,
                    thread_stop,
                    ready_tx,
                ));
            })
            .expect("the stand-in thread spawns");
        let conn = match ready_rx.recv_timeout(READY_BOUND) {
            Ok(Ok(conn)) => conn,
            Ok(Err(failure)) => panic!("the watcher stand-in failed to start: {failure}"),
            Err(_) => panic!("the watcher stand-in did not start within {READY_BOUND:?}"),
        };
        WatcherStandIn {
            state,
            conn,
            stop,
            thread: Some(thread),
            unfinished: Mutex::new(None),
        }
    }

    /// How many `RegisterStatusNotifierItem` calls were served.
    pub fn registers(&self) -> usize {
        self.state.registers.load(Ordering::SeqCst)
    }

    /// How many `RegisterStatusNotifierHost` calls were served (ksni: zero).
    pub fn host_registers(&self) -> usize {
        self.state.host_registers.load(Ordering::SeqCst)
    }

    /// How many entries were pruned by an observed owner vanish.
    pub fn prunes(&self) -> usize {
        self.state.prunes.load(Ordering::SeqCst)
    }

    /// The host property as the stand-in serves it right now.
    pub fn host_served(&self) -> bool {
        self.state.host.load(Ordering::SeqCst)
    }

    /// The served `RegisteredStatusNotifierItems` list right now. Only the
    /// pruned-empty end state is asserted from this list; WHEN an entry leaves
    /// is a journal fact, not an instantaneous-list fact.
    pub fn items(&self) -> Vec<String> {
        self.state.items()
    }

    /// The causal journal, oldest first.
    pub fn journal(&self) -> Vec<JournalEntry> {
        self.state.journal()
    }

    /// The registered item services, in journal order of registration.
    pub fn registered_services(&self) -> Vec<String> {
        self.journal()
            .into_iter()
            .filter_map(|entry| match entry {
                JournalEntry::Registered(service) => Some(service),
                _ => None,
            })
            .collect()
    }

    /// Registers `service` the way ksni would — a real bus method call, so the
    /// journal and the counters see exactly what a registration sees.
    pub fn register_item(&self, service: &str) {
        let conn = zbus::blocking::Connection::from(self.conn.clone());
        conn.call_method(
            Some(WATCHER),
            WATCHER_PATH,
            Some(WATCHER_IFACE),
            "RegisterStatusNotifierItem",
            &(service,),
        )
        .expect("the stand-in answers the registration");
    }

    /// Releases the watcher name: the bus reports owner→none. The loss case.
    pub fn release_name(&self) {
        let conn = zbus::blocking::Connection::from(self.conn.clone());
        let dbus = zbus::blocking::fdo::DBusProxy::new(&conn).expect("the bus proxy");
        let name = WellKnownName::try_from(WATCHER).expect("the watcher name parses");
        dbus.release_name(name).expect("the name releases");
    }

    /// Re-acquires the watcher name: the bus reports none→owner. The recovery
    /// hint; ksni re-registers against the same stand-in.
    pub fn reacquire_name(&self) {
        let conn = zbus::blocking::Connection::from(self.conn.clone());
        let dbus = zbus::blocking::fdo::DBusProxy::new(&conn).expect("the bus proxy");
        let name = WellKnownName::try_from(WATCHER).expect("the watcher name parses");
        let reply = dbus
            .request_name(name, zbus::fdo::RequestNameFlags::AllowReplacement.into())
            .expect("the name re-acquires");
        assert_eq!(
            reply,
            zbus::fdo::RequestNameReply::PrimaryOwner,
            "the stand-in owns the watcher name again"
        );
    }

    /// Ends the stand-in bounded: the loop sees the flag within one tick, the
    /// thread's closure runs to its end and the handle is detached — never
    /// `join`ed, because a finished flag can still precede TLS destructors
    /// (GOTCHA-699) and a panicking destructor would abort the whole test
    /// process. Returns whatever went wrong, `None` on a clean bounded stop.
    pub fn stop(mut self) -> Option<String> {
        self.stop.store(true, Ordering::SeqCst);
        let deadline = std::time::Instant::now() + STOP_BOUND;
        let thread = self.thread.take();
        while let Some(handle) = thread.as_ref() {
            if handle.is_finished() {
                break;
            }
            if std::time::Instant::now() > deadline {
                let unfinished =
                    Some("the stand-in thread did not finish within its bound".to_owned());
                *self.unfinished.lock().unwrap() = unfinished.clone();
                return unfinished;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        // Detached on purpose: the closure has ended; see GOTCHA-699 above.
        self.unfinished.lock().unwrap().clone()
    }
}

impl Drop for WatcherStandIn {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
    }
}
