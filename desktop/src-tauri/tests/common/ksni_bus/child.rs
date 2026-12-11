// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The env-cleared probe child: this same test binary run again with a marker
//! variable, an owned `HOME`/`XDG_RUNTIME_DIR`, exactly one bus address and the
//! loader's library path — and nothing else. The parent and the child speak a
//! line protocol over a `UnixStream::pair` whose child end rides in as the
//! child's standard input; the timeouts on both ends are FAILURE bounds.
//!
//! Output ownership is pipe-wedge-proof: the child's stdout and stderr are
//! owned FILES inside the harness root (never pipes), so a chatty child can
//! never wedge a full pipe, the drain completes boundedly by construction, and
//! the text is read back from disk after the confirmed reap. Every reap is a
//! bounded checked-kill polling loop whose kill/wait outcomes are recorded
//! into the ordered lifecycle report — graceful finish, kill finish and plain
//! drop alike — because `Child`'s own drop only detaches (GOTCHA-641).

use std::fs::OpenOptions;
use std::io::{BufRead, BufReader, Write};
use std::net::Shutdown;
use std::os::fd::{FromRawFd, IntoRawFd};
use std::os::unix::net::UnixStream;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use crate::ksni_bus::bus::{reap_bounded, reap_patient, CleanupReport};
use crate::ksni_bus::protocol::{HANDSHAKE_BOUND, PROBE_ENV};

/// How a child ended: its confirmed status (None names an UNCONFIRMED reap —
/// recorded in the report, never fabricated), and everything it wrote.
#[derive(Debug)]
pub struct Ended {
    pub status: Option<ExitStatus>,
    #[allow(dead_code)]
    pub stdout: String,
    #[allow(dead_code)]
    pub stderr: String,
}

/// The parent's half of the control socket and the child's process handle.
pub struct Probe {
    child: Child,
    pid: u32,
    reaped_latch: bool,
    writer: UnixStream,
    reader: BufReader<UnixStream>,
    reaped: Arc<AtomicBool>,
    report: Arc<CleanupReport>,
    stdout_path: std::path::PathBuf,
    stderr_path: std::path::PathBuf,
}

impl Probe {
    /// Starts the probe: the environment is cleared down to the sealed set, the
    /// child end of a fresh `UnixStream::pair` becomes its stdin, and stdout
    /// and stderr are owned files in the harness root (drained by the OS, read
    /// back after the confirmed reap — never a wedgeable pipe). `address`,
    /// when given, is the ONLY bus the child can ever reach.
    pub fn spawn(
        root: &std::path::Path,
        address: Option<&str>,
        report: &Arc<CleanupReport>,
    ) -> Self {
        let (parent_end, child_end) = UnixStream::pair().expect("the control socketpair");
        for end in [&parent_end, &child_end] {
            end.set_read_timeout(Some(HANDSHAKE_BOUND))
                .expect("the read bound");
            end.set_write_timeout(Some(HANDSHAKE_BOUND))
                .expect("the write bound");
        }
        // The child's end leaves as its stdin: the raw fd is consumed by the
        // `Stdio`, the parent's copy stays right here.
        let stdin = unsafe { Stdio::from(std::fs::File::from_raw_fd(child_end.into_raw_fd())) };
        let index = crate::ksni_bus::bus::next_probe_index();
        let stdout_path = root.join(format!("probe-{index}-stdout"));
        let stderr_path = root.join(format!("probe-{index}-stderr"));
        let stdout = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .open(&stdout_path)
            .expect("the probe's owned stdout file opens");
        let stderr = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .open(&stderr_path)
            .expect("the probe's owned stderr file opens");
        let mut command = Command::new(std::env::current_exe().expect("this test binary resolves"));
        command
            .args([
                "--exact",
                "ksni_bus_probe",
                "--ignored",
                "--nocapture",
                "--test-threads=1",
            ])
            .env_clear()
            .env(PROBE_ENV, "1")
            .env("HOME", root)
            .env("XDG_RUNTIME_DIR", root)
            .stdin(stdin)
            .stdout(Stdio::from(stdout))
            .stderr(Stdio::from(stderr));
        if let Some(address) = address {
            command.env("DBUS_SESSION_BUS_ADDRESS", address);
        }
        // Where the loader finds the binary's libraries (GTK's, in a nix shell):
        // it reaches no bus of its own.
        if let Some(path) = std::env::var_os("LD_LIBRARY_PATH") {
            command.env("LD_LIBRARY_PATH", path);
        }
        // Every fallible piece of state exists BEFORE the spawn: the parent's
        // reader clone is taken here, so nothing fallible can sit between the
        // spawn and the RAII owner.
        let reader = BufReader::new(parent_end.try_clone().expect("the socket clones"));
        let child = command.spawn().expect("the probe child spawns");
        let pid = child.id();
        // The RAII owner is installed IMMEDIATELY after the spawn — before any
        // reporting or handshake — so every post-spawn error path reaches the
        // owned bounded cleanup through this Drop.
        let probe = Probe {
            child,
            pid,
            reaped_latch: false,
            writer: parent_end,
            reader,
            reaped: Arc::new(AtomicBool::new(false)),
            report: Arc::clone(report),
            stdout_path,
            stderr_path,
        };
        // The retained report rides after the owner stands.
        probe.report.process_spawned(pid, "probe");
        probe
    }

    /// The child's PID, retained for the lifecycle record.
    pub fn pid(&self) -> u32 {
        self.pid
    }

    /// Whether this probe has been reaped, however it ended.
    pub fn reaped_flag(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.reaped)
    }

    /// One command, one reply line; both bounds are the socket's failure bounds.
    pub fn cmd(&mut self, request: &str) -> String {
        self.writer
            .write_all(format!("{request}\n").as_bytes())
            .expect("the control socket writes");
        self.writer.flush().expect("the control socket flushes");
        let mut reply = String::new();
        self.reader
            .read_line(&mut reply)
            .expect("the probe answers within the bound");
        reply.trim_end().to_owned()
    }

    /// Closes the control socket (the child reads EOF and ends on its own),
    /// waits within [`PATIENCE`], then the bounded checked kill confirms the
    /// exit. The owned output files are read back only after the reap, so the
    /// text is complete whatever the child printed.
    pub fn finish(mut self) -> Ended {
        self.shutdown_control_socket();
        let status = self.reap_patient();
        self.reaped.store(status.is_some(), Ordering::SeqCst);
        // The output files are read only AFTER the confirmed exit, and a read
        // error is surfaced as a cleanup error — never hidden behind a
        // default.
        let stdout = self.read_output("stdout", &self.stdout_path);
        let stderr = self.read_output("stderr", &self.stderr_path);
        Ended {
            status,
            stdout,
            stderr,
        }
    }

    /// Kills the child at once and waits boundedly; the reap mechanics are the
    /// same, only the mercy window is skipped. For the reap-everything case.
    pub fn finish_killed(mut self) -> Ended {
        self.shutdown_control_socket();
        let status = self.reap_bounded();
        self.reaped.store(status.is_some(), Ordering::SeqCst);
        let stdout = self.read_output("stdout", &self.stdout_path);
        let stderr = self.read_output("stderr", &self.stderr_path);
        Ended {
            status,
            stdout,
            stderr,
        }
    }

    /// The control socket's shutdown: a peer that is already gone answers
    /// `NotConnected`, which is benign by design (the child exited or was
    /// reaped before the shutdown ran); every other clone or shutdown error
    /// is surfaced as a cleanup error, never discarded. The clone and
    /// shutdown layers are matched FLAT — no nested `Result` — so both real
    /// error kinds are retained and distinguished.
    fn shutdown_control_socket(&mut self) {
        let sockets = [self.writer.try_clone(), self.reader.get_ref().try_clone()];
        for socket in sockets {
            // Layer one: the clone for the shutdown handle.
            let stream = match socket {
                Ok(stream) => stream,
                Err(clone_error) => {
                    self.report.cleanup_error(&format!(
                        "the probe control socket could not be cloned for shutdown: {clone_error}"
                    ));
                    continue;
                }
            };
            // Layer two: the checked shutdown itself.
            if let Err(shutdown_error) = stream.shutdown(Shutdown::Both) {
                if shutdown_error.kind() == std::io::ErrorKind::NotConnected {
                    // Benign: nothing is connected anymore.
                } else {
                    self.report.cleanup_error(&format!(
                        "the probe control socket shutdown failed: {shutdown_error}"
                    ));
                }
            }
        }
    }

    /// One owned output file, read after the confirmed exit; a read error is
    /// surfaced as a cleanup error and the text degrades to empty — never
    /// silently.
    fn read_output(&self, what: &str, path: &std::path::Path) -> String {
        match std::fs::read_to_string(path) {
            Ok(text) => text,
            Err(e) => {
                self.report
                    .cleanup_error(&format!("the probe's {what} file could not be read: {e}"));
                String::new()
            }
        }
    }
}

impl Drop for Probe {
    fn drop(&mut self) {
        // The panic/cancellation backstop: the same bounded checked reap.
        // The witness flag is set ONLY on a confirmed exit (Some) — a real
        // reaped witness, never a failed attempt — and the once-latch keeps
        // an explicit finish's reap exactly-once.
        let status = self.reap_bounded();
        self.reaped.store(status.is_some(), Ordering::SeqCst);
    }
}

impl Probe {
    /// The patient bounded reap: the completed latch is claimed only on a
    /// confirmed exit; a failed attempt leaves the PID pending for the root
    /// gate, and this owner's single Drop still gets its own last resort.
    fn reap_patient(&mut self) -> Option<ExitStatus> {
        if self.reaped_latch {
            return None;
        }
        let status = reap_patient(
            &mut self.child,
            self.pid,
            "probe",
            "the probe",
            &self.report,
        );
        if status.is_some() {
            self.reaped_latch = true;
        }
        status
    }

    /// The immediate bounded reap: the same success-only latch.
    fn reap_bounded(&mut self) -> Option<ExitStatus> {
        if self.reaped_latch {
            return None;
        }
        let status = reap_bounded(
            &mut self.child,
            self.pid,
            "probe",
            "the probe",
            &self.report,
        );
        if status.is_some() {
            self.reaped_latch = true;
        }
        status
    }
}
