// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The owned private bus and the fixture root: one `dbus-daemon` child with a
//! retained PID, its socket inside an owned temporary directory, no service or
//! activation directories in the configuration so nothing starts on demand.
//! The daemon's address read is bounded (a daemon that prints nothing is a
//! failure, not a hang). Every owned process is reaped with CHECKED kill and
//! BOUNDED try_wait polling — graceful mercy first, then a bounded
//! confirmation after the kill — and every outcome is recorded twice: into the
//! ordered in-memory lifecycle record the tests assert, and as one
//! `KSNI_LIFECYCLE `-prefixed JSON line per state transition on this
//! process's stderr — the externally emitted receipt the supervisor's parser
//! verifies (`root_created`, `process_spawned`, `process_signal`,
//! `process_reaped`, `cleanup_error`, `root_removed`, each carrying
//! `v`/`seq`/`test`/`root`). Nothing is discarded, no `wait()` blocks
//! forever, each child reaps exactly once (a once-latch makes any second
//! attempt a no-op), and the root is removed only after every owned process
//! has a CONFIRMED reap — an unconfirmed process names itself, the removal is
//! SKIPPED, and the root survives on disk as evidence. `Child`'s own drop
//! only detaches (GOTCHA-641), so nothing here relies on it.

use std::fs::OpenOptions;
use std::io::Write as _;
use std::os::unix::net::UnixListener;
use std::os::unix::process::ExitStatusExt as _;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// How long the daemon has to print its address before the start fails.
const ADDRESS_BOUND: Duration = Duration::from_secs(5);
/// How long a post-kill `try_wait` polling loop waits before it declares the
/// exit unconfirmed (surfaced, never waited past).
pub(crate) const REAP_BOUND: Duration = Duration::from_secs(5);
/// How often the bounded reap loops re-check for an exit.
pub(crate) const REAP_STEP: Duration = Duration::from_millis(20);

/// The process-lifecycle schema (C3), as the tests assert it: ordered spawn /
/// reap / root-removal records beside the surfaced errors, so every owned
/// process's PID, status and the root's removal outcome are RETAINED evidence.
/// The same transitions ride the externally emitted `KSNI_LIFECYCLE` stream.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LifecycleEvent {
    /// A child was spawned and its PID retained; `what` is its role.
    Spawned { pid: u32, what: &'static str },
    /// The child's reap was CONFIRMED; the outcome names the exit code or the
    /// terminating signal from the actual `ExitStatus`.
    Reaped { pid: u32, outcome: String },
    /// The root's removal outcome — present and last whenever the removal was
    /// attempted; `ok: false` names a skipped removal (unconfirmed reaps).
    RootRemoved { ok: bool, detail: String },
}

/// The report's whole mutable state under ONE poison-tolerant lock: the
/// stream's sequence, the in-memory lifecycle record, the surfaced errors,
/// the confirmed-reap set, and the receipt stream's write/poison health —
/// so no accessor (Drop included) can ever panic on a poisoned lock and no
/// outcome is ever discarded.
#[derive(Default)]
struct ReportState {
    next_seq: u64,
    reaped_emitted: std::collections::BTreeSet<u32>,
    signalled: std::collections::BTreeSet<u32>,
    events: Vec<LifecycleEvent>,
    errors: Vec<String>,
    stream_write_failures: usize,
    stream_poisoned: bool,
    mutex_poisoned: bool,
}

/// The ordered lifecycle record, the surfaced errors, and the externally
/// emitted `KSNI_LIFECYCLE` stream: one checked JSON line per state
/// transition on this process's stderr, serialized under the same
/// poison-tolerant lock that stamps and advances the per-root sequence, on
/// every path including `Drop`. A failed stream write is RETAINED as a
/// recorded error and poisons the stream's health (surfaced through
/// [`CleanupReport::stream_health`] and the errors) — it never panics, and
/// the in-memory record keeps every transition regardless.
pub struct CleanupReport {
    test: &'static str,
    root: std::path::PathBuf,
    state: Mutex<ReportState>,
}

impl CleanupReport {
    /// Builds the report for one owned root under one parent test name.
    pub fn new(test: &'static str, root: std::path::PathBuf) -> Self {
        Self {
            test,
            root,
            state: Mutex::new(ReportState::default()),
        }
    }

    /// The poison-tolerant state lock: a panic that poisoned the mutex (from
    /// any earlier holder, Drop paths included) can never cascade — the
    /// retained state is continued as it stands, and the poisoning itself is
    /// LATCHED (`mutex_poisoned`, once) and REPORTED (one retained error) by
    /// the recovery, without recursing through `cleanup_error`/`emit` while
    /// the mutex is held. The checked write path is untouched.
    fn lock_state(&self) -> std::sync::MutexGuard<'_, ReportState> {
        match self.state.lock() {
            Ok(guard) => guard,
            Err(poisoned) => {
                let mut guard = poisoned.into_inner();
                if !guard.mutex_poisoned {
                    guard.mutex_poisoned = true;
                    guard.errors.push(
                        "the lifecycle report mutex was poisoned; the retained state continued"
                            .to_string(),
                    );
                }
                guard
            }
        }
    }

    /// One checked receipt write: the sequence is stamped and advanced under
    /// the caller's state lock; a failed stderr write RETAINS the failure
    /// (error + stream health) and never panics — the in-memory record keeps
    /// the transition regardless, so the evidence survives a broken stream.
    fn emit(&self, state: &mut ReportState, mut event: serde_json::Value) {
        event["v"] = serde_json::json!(1);
        event["seq"] = serde_json::json!(state.next_seq);
        event["test"] = serde_json::json!(self.test);
        event["root"] = serde_json::json!(self.root.display().to_string());
        state.next_seq += 1;
        let line = format!("KSNI_LIFECYCLE {event}\n");
        if let Err(e) = std::io::stderr().write_all(line.as_bytes()) {
            state.stream_write_failures += 1;
            state.stream_poisoned = true;
            state
                .errors
                .push(format!("the KSNI_LIFECYCLE stream write failed: {e}"));
        }
    }

    /// `root_created`: the first event of a root, before any owned process.
    pub(crate) fn root_created(&self) {
        let mut state = self.lock_state();
        self.emit(&mut state, serde_json::json!({"event": "root_created"}));
    }

    /// `process_spawned`: a retained child with its role.
    pub(crate) fn process_spawned(&self, pid: u32, role: &'static str) {
        let mut state = self.lock_state();
        self.emit(
            &mut state,
            serde_json::json!({"event": "process_spawned", "pid": pid, "role": role}),
        );
        state
            .events
            .push(LifecycleEvent::Spawned { pid, what: role });
    }

    /// `process_signal`: a signal that was ACTUALLY delivered (`ok: true`,
    /// `error: null`); failed signalling is reported through
    /// [`CleanupReport::cleanup_error`] instead, as the contract requires.
    pub(crate) fn process_signal(&self, pid: u32, role: &'static str, signal: i32, reason: &str) {
        let mut state = self.lock_state();
        // A repeated delivered signal for an already-signalled PID (a retry
        // after an unconfirmed reap) is a real delivery but is not re-sent to
        // the receipt: the first successful signal record stands.
        if !state.signalled.insert(pid) {
            return;
        }
        self.emit(
            &mut state,
            serde_json::json!({
                "event": "process_signal",
                "pid": pid,
                "role": role,
                "signal": signal,
                "reason": reason,
                "ok": true,
                "error": null,
            }),
        );
    }

    /// `process_reaped`: the confirmed exit, decoded from the actual
    /// `ExitStatus` — exactly one of `code`/`signal` is an integer. A second
    /// record for the same PID is a mechanism bug and fails the gate loudly.
    pub(crate) fn process_reaped(&self, pid: u32, role: &'static str, status: &ExitStatus) {
        let mut state = self.lock_state();
        if !state.reaped_emitted.insert(pid) {
            let message = format!("duplicate process_reaped for pid {pid} ({role})");
            self.emit(
                &mut state,
                serde_json::json!({"event": "cleanup_error", "message": message}),
            );
            state.errors.push(message);
            return;
        }
        let code = status.code();
        // ExitStatusExt::signal() already returns Option<i32>: use it
        // directly, explicitly typed so the misunderstanding cannot recur.
        // Never unwrap or fabricate a signal.
        let signal: Option<i32> = if code.is_none() {
            status.signal()
        } else {
            None
        };
        let outcome = match (code, signal) {
            (Some(code), _) => format!("exit {code}"),
            (None, Some(signal)) => format!("signal {signal}"),
            _ => format!("{status:?}"),
        };
        self.emit(
            &mut state,
            serde_json::json!({
                "event": "process_reaped",
                "pid": pid,
                "role": role,
                "reaped": true,
                "code": code,
                "signal": signal,
            }),
        );
        state.events.push(LifecycleEvent::Reaped { pid, outcome });
    }

    /// `cleanup_error`: surfaced and externally visible; always disqualifies
    /// acceptance, as the contract requires.
    pub(crate) fn cleanup_error(&self, message: &str) {
        let mut state = self.lock_state();
        self.emit(
            &mut state,
            serde_json::json!({"event": "cleanup_error", "message": message}),
        );
        state.errors.push(message.to_string());
    }

    /// `root_removed`: the removal outcome, after every spawned process is
    /// confirmed reaped (or, on the skip path, with the failure named).
    pub(crate) fn root_removed(&self, ok: bool, error: Option<&str>) {
        let mut state = self.lock_state();
        self.emit(
            &mut state,
            serde_json::json!({"event": "root_removed", "ok": ok, "error": error}),
        );
        state.events.push(LifecycleEvent::RootRemoved {
            ok,
            detail: error.unwrap_or("removed").to_string(),
        });
    }

    /// The whole ordered lifecycle record and the surfaced errors — the
    /// receipt stream's write failures ride the errors, so a broken stream
    /// fails the tests loudly instead of silently.
    /// Whether this PID's kill was already successfully DELIVERED and
    /// recorded: persistent successful-delivery state, consulted BEFORE any
    /// `child.kill()` so repeated cleanup invocations can never resend a
    /// delivered kill (the receipt suppression alone is not the mechanism).
    pub(crate) fn delivered_kill(&self, pid: u32) -> bool {
        let state = self.lock_state();
        state.signalled.contains(&pid)
    }

    pub fn snapshot(&self) -> (Vec<LifecycleEvent>, Vec<String>) {
        let state = self.lock_state();
        (state.events.clone(), state.errors.clone())
    }

    /// The receipt stream's retained health: how many writes failed and
    /// whether the stream is poisoned. `(0, false)` is the only clean state.
    pub fn stream_health(&self) -> (usize, bool) {
        let state = self.lock_state();
        (state.stream_write_failures, state.stream_poisoned)
    }

    /// Every PID that was spawned but has no confirmed reap yet.
    pub(crate) fn unconfirmed_pids(&self) -> Vec<u32> {
        let state = self.lock_state();
        let mut spawned: Vec<u32> = state
            .events
            .iter()
            .filter_map(|event| match event {
                LifecycleEvent::Spawned { pid, .. } => Some(*pid),
                _ => None,
            })
            .collect();
        for event in state.events.iter() {
            if let LifecycleEvent::Reaped { pid, .. } = event {
                spawned.retain(|open| open != pid);
            }
        }
        spawned.sort_unstable();
        spawned.dedup();
        spawned
    }
}

/// The bounded reap: CHECKED kill (a successful delivery is emitted as
/// `process_signal`; a failure falls back to a re-check and is surfaced as a
/// `cleanup_error`), then a bounded `try_wait` loop. The confirmed status is
/// recorded exactly once and returned; `None` names an unconfirmed exit —
/// recorded too, never fabricated and never waited past.
pub(crate) fn reap_bounded(
    child: &mut Child,
    pid: u32,
    role: &'static str,
    what: &'static str,
    report: &Arc<CleanupReport>,
) -> Option<ExitStatus> {
    // The PRE-KILL check comes first, before any child.kill(): an
    // already-exited child is reaped from its actual status — recorded once,
    // with NO kill and NO signal receipt — while a failed check leaves the
    // PID pending with the error surfaced and root removal still gated.
    match child.try_wait() {
        Ok(Some(status)) => {
            report.process_reaped(pid, role, &status);
            return Some(status);
        }
        Ok(None) => {}
        Err(wait_error) => {
            report.cleanup_error(&format!("{what}: the exit check failed: {wait_error}"));
            return None;
        }
    }
    // The child is alive: persistent successful-delivery state is consulted
    // BEFORE the kill — a PID whose first kill was delivered and recorded is
    // NEVER signalled again (any later cleanup invocation only performs
    // bounded try_wait polling; a failed kill never marks delivery).
    let already_delivered = report.delivered_kill(pid);
    if !already_delivered {
        match child.kill() {
            Ok(()) => {
                report.process_signal(
                    pid,
                    role,
                    9,
                    &format!("{what}: the bounded reap killed the process"),
                );
            }
            Err(kill_error) => {
                // The POST-KILL FAILURE-RACE RECHECK (not a pre-kill check):
                // the child may have exited between the pre-kill check and
                // the signal delivery; its three outcomes are distinguished
                // explicitly — none of them hides the kill error.
                match child.try_wait() {
                    Ok(Some(status)) => {
                        // The confirmed exit is recorded AFTER the observed
                        // kill error; recording it does not erase that error,
                        // and the receipt still carries one real ExitStatus.
                        report.cleanup_error(&format!(
                            "{what}: the kill failed, but the child had already exited: {kill_error}"
                        ));
                        report.process_reaped(pid, role, &status);
                        return Some(status);
                    }
                    Ok(None) => {
                        // The child is alive and could not be signalled: the
                        // PID stays PENDING and root gating keeps the removal
                        // skipped.
                        report.cleanup_error(&format!("{what}: could not be killed: {kill_error}"));
                        return None;
                    }
                    Err(wait_error) => {
                        report.cleanup_error(&format!("{what}: could not be killed: {kill_error}"));
                        report.cleanup_error(&format!(
                            "{what}: the exit check also failed: {wait_error}"
                        ));
                        return None;
                    }
                }
            }
        }
    }
    // Kill-free bounded polling: only a real Ok(Some(ExitStatus)) marks the
    // process reaped; a failed wait stays pending. All loops stay bounded.
    let deadline = std::time::Instant::now() + REAP_BOUND;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                report.process_reaped(pid, role, &status);
                return Some(status);
            }
            Ok(None) => {}
            Err(wait_error) => {
                report.cleanup_error(&format!("{what}: the exit check failed: {wait_error}"));
                return None;
            }
        }
        if std::time::Instant::now() >= deadline {
            report.cleanup_error(&format!(
                "{what}: the exit was not confirmed after the bounded kill (pid {pid})"
            ));
            return None;
        }
        std::thread::sleep(REAP_STEP);
    }
}

/// The patient reap: a mercy window for a voluntary exit first, then the
/// bounded checked-kill confirmation.
pub(crate) fn reap_patient(
    child: &mut Child,
    pid: u32,
    role: &'static str,
    what: &'static str,
    report: &Arc<CleanupReport>,
) -> Option<ExitStatus> {
    let deadline = std::time::Instant::now() + crate::ksni_bus::protocol::PATIENCE;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                report.process_reaped(pid, role, &status);
                return Some(status);
            }
            Ok(None) => {}
            Err(e) => {
                report.cleanup_error(&format!("{what}: the exit check failed: {e}"));
                return None;
            }
        }
        if std::time::Instant::now() >= deadline {
            break;
        }
        std::thread::sleep(REAP_STEP);
    }
    reap_bounded(child, pid, role, what, report)
}

/// One private bus: the daemon child (its PID retained in the harness and the
/// lifecycle stream) and the address it printed. The struct exists from the
/// spawn onward, so its own bounded reaping `Drop` covers every failure path,
/// and a once-latch keeps the reap (and its receipt line) exactly-once.
pub struct PrivateBus {
    daemon: Child,
    pid: u32,
    reaped_latch: bool,
    pub address: String,
    report: Arc<CleanupReport>,
}

impl PrivateBus {
    /// Starts a daemon from the harness root: its socket lives there, nothing
    /// else on the machine is reached or activated. The daemon sees no host
    /// environment (`env_clear`).
    fn start(root: &std::path::Path, report: &Arc<CleanupReport>) -> Self {
        let config = root.join("bus.conf");
        let xml = format!(
            "<busconfig>\n  <type>session</type>\n  <listen>unix:dir={}</listen>\n  \
             <auth>EXTERNAL</auth>\n  <policy context=\"default\">\n    \
             <allow send_destination=\"*\" eavesdrop=\"true\"/>\n    \
             <allow eavesdrop=\"true\"/>\n    <allow own=\"*\"/>\n  </policy>\n</busconfig>\n",
            root.display()
        );
        std::fs::write(&config, xml).expect("the bus config writes");
        // The daemon's output is owned regular files, created BEFORE the spawn:
        // no reader thread, no unread pipe, and the address is polled from the
        // file with every read error surfaced. The stderr file RETAINS the
        // daemon's own diagnostics instead of discarding them.
        let stdout_path = root.join("daemon-stdout");
        let stderr_path = root.join("daemon-stderr");
        let stdout = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .open(&stdout_path)
            .expect("the daemon's owned stdout file opens");
        let stderr = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .open(&stderr_path)
            .expect("the daemon's owned stderr file opens");
        let mut daemon = Command::new("dbus-daemon")
            .arg(format!("--config-file={}", config.display()))
            .args(["--nofork", "--print-address=1"])
            .stdout(Stdio::from(stdout))
            .stderr(Stdio::from(stderr))
            // Sealed: no host environment; HOME and the runtime directory are
            // the owned root. No activation/service directories exist in the
            // configuration, and no host bus or display is reachable.
            .env_clear()
            .env("HOME", root)
            .env("XDG_RUNTIME_DIR", root)
            .spawn()
            .unwrap_or_else(|e| {
                panic!("these tests need dbus-daemon on PATH (the nix desktop shell has it): {e}")
            });
        let pid = daemon.id();
        // The RAII owner is installed IMMEDIATELY after the spawn — before any
        // reporting — so every fallible step below reaps through its bounded
        // Drop. The retained report rides after the owner stands.
        let mut bus = PrivateBus {
            daemon,
            pid,
            reaped_latch: false,
            address: String::new(),
            report: Arc::clone(report),
        };
        report.process_spawned(pid, "daemon");
        // The address is polled from the owned stdout file with a bounded
        // deadline; read errors are surfaced once, empty reads keep polling.
        let deadline = std::time::Instant::now() + ADDRESS_BOUND;
        let mut read_error_reported = false;
        let address = loop {
            match std::fs::read_to_string(&stdout_path) {
                Ok(text) => {
                    if let Some(line) = text.lines().next() {
                        let candidate = line.trim().to_owned();
                        if candidate.starts_with("unix:") {
                            break candidate;
                        }
                    }
                }
                Err(e) => {
                    if !read_error_reported {
                        read_error_reported = true;
                        bus.report.cleanup_error(&format!(
                            "the daemon address file could not be read: {e}"
                        ));
                    }
                }
            }
            if std::time::Instant::now() >= deadline {
                panic!("dbus-daemon printed no bus address within {ADDRESS_BOUND:?}");
            }
            std::thread::sleep(REAP_STEP);
        };
        bus.address = address;
        bus
    }

    /// The daemon's PID, retained for the lifecycle record.
    pub fn pid(&self) -> u32 {
        self.pid
    }

    /// The bounded checked-kill reap; `true` only on a CONFIRMED exit. The
    /// completed latch is set ONLY on success: a failed attempt leaves the
    /// PID pending (root removal stays skipped) and this owner's single Drop
    /// still gets its own last-resort attempt.
    fn reap(&mut self) -> bool {
        if self.reaped_latch {
            return false;
        }
        let confirmed = reap_bounded(
            &mut self.daemon,
            self.pid,
            "daemon",
            "the bus daemon",
            &self.report,
        )
        .is_some();
        if confirmed {
            self.reaped_latch = true;
        }
        confirmed
    }
}

impl Drop for PrivateBus {
    fn drop(&mut self) {
        // The unwind backstop: the same bounded checked reap. The latch is
        // claimed only on success; a failed attempt is already recorded, and
        // this drop runs once, so no receipt line can duplicate.
        if self.reaped_latch {
            return;
        }
        if reap_bounded(
            &mut self.daemon,
            self.pid,
            "daemon",
            "the bus daemon",
            &self.report,
        )
        .is_some()
        {
            self.reaped_latch = true;
        }
    }
}

/// The fixture's owned world: the private bus (or, for the never-answers cases,
/// no bus at all), its root directory, and the ordered lifecycle report.
pub struct Harness {
    bus: Option<PrivateBus>,
    root: std::path::PathBuf,
    pub report: Arc<CleanupReport>,
    /// A socket that accepts connections and never answers, for the
    /// startup-bound cases; the connection waits in its backlog.
    pub silent_listener: Option<UnixListener>,
    /// The root's own handle, kept alive so a failure BEFORE the harness is
    /// fully built still removes the directory (a `forget`-ed root would leak).
    _dir: Option<tempfile::TempDir>,
    finished: bool,
}

impl Harness {
    /// The full world for `test`: a fresh root (a direct child of the
    /// invocation's TMPDIR), a private bus on it, and the `root_created`
    /// receipt before any owned process exists.
    pub fn start(test: &'static str) -> Self {
        let dir = tempfile::tempdir().expect("a temporary root exists");
        // The harness owns the root from the first instant, so a panic in
        // `PrivateBus::start` still removes it.
        let mut harness = Harness {
            bus: None,
            root: dir.path().to_path_buf(),
            report: Arc::new(CleanupReport::new(test, dir.path().to_path_buf())),
            silent_listener: None,
            _dir: Some(dir),
            finished: false,
        };
        harness.report.root_created();
        harness.bus = Some(PrivateBus::start(&harness.root, &harness.report));
        harness
    }

    /// A root without a bus: for a case that names a socket with no listener
    /// behind it, or a socket that never answers (its listener is owned here).
    pub fn with_silent_root(test: &'static str, socket_name: &str) -> Self {
        let dir = tempfile::tempdir().expect("a temporary root exists");
        let mut harness = Harness {
            bus: None,
            root: dir.path().to_path_buf(),
            report: Arc::new(CleanupReport::new(test, dir.path().to_path_buf())),
            silent_listener: None,
            _dir: Some(dir),
            finished: false,
        };
        harness.report.root_created();
        harness.silent_listener = Some(
            UnixListener::bind(harness.root.join(socket_name))
                .expect("the silent socket binds (never accepted)"),
        );
        harness
    }

    /// The bus address; absent only in the no-bus cases, which never ask for it.
    pub fn address(&self) -> &str {
        self.bus
            .as_ref()
            .expect("this case has no bus")
            .address
            .as_str()
    }

    /// The owned root, for the probe's HOME and runtime directory.
    pub fn root(&self) -> &std::path::Path {
        &self.root
    }

    /// The address of the owned socket that never answers.
    pub fn silent_address(&self, socket_name: &str) -> String {
        format!("unix:path={}", self.root.join(socket_name).display())
    }

    /// Reaps the daemon with a bounded checked kill, then removes the root —
    /// but ONLY if every owned process (the daemon and every probe) has a
    /// CONFIRMED reap in the lifecycle record. An unconfirmed process names
    /// itself, the removal is SKIPPED (a live daemon's root is never silently
    /// deleted, and the root survives on disk as evidence), and the skip is
    /// surfaced both as a cleanup error and as a failed `root_removed`.
    /// Idempotent, and exactly ONE checked removal attempt: the `TempDir`
    /// handle is defused either way, so its automatic Drop can never silently
    /// retry a failed removal.
    pub fn finish(&mut self) {
        if self.finished {
            return;
        }
        self.finished = true;
        let mut unconfirmed: Vec<u32> = Vec::new();
        if let Some(bus) = self.bus.as_mut() {
            if !bus.reap() {
                unconfirmed.push(bus.pid());
            }
        }
        self.bus = None;
        unconfirmed.extend(self.report.unconfirmed_pids());
        if unconfirmed.is_empty() {
            let outcome = std::fs::remove_dir_all(&self.root);
            match outcome {
                Ok(()) => {
                    self.report.root_removed(true, None);
                    // The root is gone; the handle defuses quietly.
                    self._dir = None;
                }
                Err(e) => {
                    // The failure is claimed as a failure; the root survives
                    // as evidence and no automatic retry can run.
                    self.report
                        .root_removed(false, Some(&format!("removal failed: {e}")));
                    if let Some(dir) = self._dir.take() {
                        std::mem::forget(dir);
                    }
                }
            }
        } else {
            let detail = format!("skipped: unconfirmed reaps {unconfirmed:?}");
            self.report
                .cleanup_error(&format!("the owned root is not removed: {detail}"));
            self.report.root_removed(false, Some(&detail));
            if let Some(dir) = self._dir.take() {
                std::mem::forget(dir);
            }
        }
    }
}

impl Drop for Harness {
    fn drop(&mut self) {
        self.finish();
    }
}

/// One bounded causal poll: re-reads `read` until it answers `true` or the bound
/// runs out. Every read is a real command/answer (or a real bus read), never a
/// quiet window; the bound only bounds the waiting for a causal event.
pub fn poll_until(bound: Duration, what: &str, mut read: impl FnMut() -> bool) {
    let deadline = std::time::Instant::now() + bound;
    loop {
        if read() {
            return;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "{what} was not observed within {bound:?}"
        );
        std::thread::sleep(crate::ksni_bus::protocol::POLL_STEP);
    }
}

/// The bound a capability/loss poll runs against: longer than the worker's own
/// connect budget and retry base, shorter than anything a hang would need.
pub const OBSERVATION_BOUND: Duration = Duration::from_secs(20);

/// The probe spawn sequence counter, for unique owned output files.
pub(crate) fn next_probe_index() -> usize {
    static PROBE_SEQ: AtomicUsize = AtomicUsize::new(0);
    PROBE_SEQ.fetch_add(1, Ordering::SeqCst)
}
