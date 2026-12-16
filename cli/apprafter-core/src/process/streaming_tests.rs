// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! WI-1064 round 1's real-child tests: genuinely incremental output, a prompt Stop of a
//! silent child with eventual reaping, a finite child's own distinct nonzero exit, and a
//! flood relayed whole through the bounded queue. `#[cfg(unix)]`: they need `sh`, a fifo
//! and pids (the plan's Gate for the Windows check).

use std::io;
use std::path::Path;
use std::process::Command;
use std::sync::mpsc;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use super::{alive, run_streaming, StreamedOutput};
use crate::report::{Event, Reporter, Stream};
use crate::CancellationToken;

/// A hang guard only (GOTCHA-332): every wait below is for an EVENT — a chunk on the
/// reporter, a pid on a file, a return on the channel — and the bounds exist to turn a
/// hang into a failure, never to pass on time.
const HANG_GUARD: Duration = Duration::from_secs(30);

/// What `seq 100 102` writes to stdout.
const OUT_MARKER: &[u8] = b"100\n101\n102\n";
/// What `seq 200 202 1>&2` writes to stderr.
const ERR_MARKER: &[u8] = b"200\n201\n202\n";

/// `sh -c 'script' ARG0 ARG1`: `sh` and its arguments, as the sibling tests build them.
fn sh(script: &str) -> Command {
    let mut c = Command::new("sh");
    c.args(["-c", script]);
    c
}

/// A FIFO named `fifo` in `dir`: a child that reads it blocks without spinning until the
/// test ends it — nobody ever writes it (as `kube`'s tests).
fn fifo(dir: &Path) {
    use std::os::unix::ffi::OsStrExt;
    let path = std::ffi::CString::new(dir.join("fifo").as_os_str().as_bytes()).unwrap();
    // SAFETY: a NUL-terminated path in the test's own temp dir.
    assert_eq!(unsafe { libc::mkfifo(path.as_ptr(), 0o600) }, 0);
}

/// Wait until `path` holds a pid and return it: the event a test waits for (GOTCHA-332).
/// The redirection that creates the file precedes the writer, so existence alone is not
/// the fact — the pid written into it is.
fn wait_pid(path: &Path) -> u32 {
    for _ in 0..60_000 {
        if let Ok(text) = std::fs::read_to_string(path) {
            if let Ok(pid) = text.trim().parse::<u32>() {
                return pid;
            }
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    panic!("{} never held a pid", path.display());
}

/// The child was reaped: its pid is gone, within a bound (the reaper may need a moment).
fn assert_reaped(pid: u32) {
    for _ in 0..200 {
        if alive(pid) == Some(false) {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("pid {pid} outlived the stop");
}

/// What the reporter heard: per-stream events and the bytes they carried — the test's
/// own copy, so a marker split across chunks is still found — with a one-shot signal for
/// "both streams have reported something", the mid-run evidence the first test asserts.
#[derive(Debug)]
struct Heard {
    stats: Mutex<Stats>,
    both_seen: mpsc::Sender<()>,
}

#[derive(Debug, Clone, Default)]
struct Stats {
    stdout_events: u64,
    stderr_events: u64,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
    announced: bool,
}

impl Heard {
    /// A fresh listener and the channel its one-shot signal arrives on.
    fn shared() -> (Arc<Self>, mpsc::Receiver<()>) {
        let (tx, rx) = mpsc::channel();
        (
            Arc::new(Self {
                stats: Mutex::new(Stats::default()),
                both_seen: tx,
            }),
            rx,
        )
    }

    fn stats(&self) -> Stats {
        self.stats
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

impl Reporter for Heard {
    fn report(&self, event: Event) {
        let Event::Output { stream, bytes } = event else {
            return;
        };
        let first_both = {
            let mut s = self.stats.lock().unwrap_or_else(PoisonError::into_inner);
            match stream {
                Stream::Stdout => {
                    s.stdout_events += 1;
                    s.stdout.extend_from_slice(&bytes);
                }
                Stream::Stderr => {
                    s.stderr_events += 1;
                    s.stderr.extend_from_slice(&bytes);
                }
            }
            let both = s.stdout_events > 0 && s.stderr_events > 0;
            let first = both && !s.announced;
            s.announced |= both;
            first
        };
        if first_both {
            let _ = self.both_seen.send(());
        }
    }
}

/// Run `run_streaming` on a thread of its own; the outcome arrives on a channel whose
/// `recv_timeout` is the hang guard (GOTCHA-332): a stuck call fails the test instead of
/// wedging it. An empty channel is the proof the call is STILL running.
fn streamed(
    cmd: Command,
    heard: &Arc<Heard>,
    cancel: &CancellationToken,
) -> mpsc::Receiver<io::Result<StreamedOutput>> {
    let (tx, rx) = mpsc::channel();
    let heard = Arc::clone(heard);
    let cancel = cancel.clone();
    std::thread::spawn(move || {
        let _ = tx.send(run_streaming(cmd, heard.as_ref(), &cancel));
    });
    rx
}

/// `seq` is an external writer and the pid file is written by one too
/// (`seq "$$" "$$" > file`), so no shell's builtin buffering can hold a byte back: the
/// markers reach the pipes the moment the writers exit, whatever `/bin/sh` is.
fn marker_child() -> Command {
    sh("seq 100 102; seq 200 202 1>&2; seq \"$$\" \"$$\" > \"$0\"; read line < \"$1\"")
}

/// The round's core claim: the marker bytes are REPORTED while the child still runs —
/// not after its exit. The child writes both markers, records its pid, then blocks on a
/// fifo forever; both markers are seen (a) before the streaming call has returned and
/// (b) while the child's pid is alive. Only the test's Stop ends it, the outcome is the
/// cancel's, and the child is reaped.
#[test]
fn a_marker_is_reported_while_the_child_still_runs() {
    let dir = tempfile::tempdir().unwrap();
    fifo(dir.path());
    let (heard, both_seen) = Heard::shared();
    let cancel = CancellationToken::new();
    let mut cmd = marker_child();
    cmd.arg(dir.path().join("pid")).arg(dir.path().join("fifo"));
    let outcome = streamed(cmd, &heard, &cancel);
    // The event: both streams reported something while the child had not been stopped.
    both_seen
        .recv_timeout(HANG_GUARD)
        .expect("no output arrived from both streams while the child ran");
    let pid = wait_pid(&dir.path().join("pid"));
    // Mid-run, on both counts: the child is alive, and the call it runs in has not
    // returned.
    assert_eq!(
        alive(pid),
        Some(true),
        "the child was gone before its markers were reported"
    );
    assert!(
        outcome.try_recv().is_err(),
        "the streaming call returned before the child was stopped"
    );
    let stats = heard.stats();
    assert!(
        stats.stdout_events >= 1 && stats.stderr_events >= 1,
        "{stats:?}"
    );
    assert!(
        stats
            .stdout
            .windows(OUT_MARKER.len())
            .any(|w| w == OUT_MARKER),
        "{stats:?}"
    );
    assert!(
        stats
            .stderr
            .windows(ERR_MARKER.len())
            .any(|w| w == ERR_MARKER),
        "{stats:?}"
    );
    // Stop: the silent remainder (a fifo read that would never return) ends at once.
    cancel.cancel();
    let outcome = outcome
        .recv_timeout(HANG_GUARD)
        .expect("the stop never returned")
        .expect("the child run failed");
    assert!(outcome.cancelled && outcome.status.is_none(), "{outcome:?}");
    assert_reaped(pid);
}

/// The Stop half of the claim, with a child that never writes a byte to either pipe: the
/// cancel ends it promptly, the outcome is the cancel's — not a timeout, not an error,
/// not output — and the child is reaped, not left as a zombie or a runaway.
#[test]
fn a_silent_child_is_stopped_and_reaped() {
    let dir = tempfile::tempdir().unwrap();
    fifo(dir.path());
    let (heard, _both_seen) = Heard::shared();
    let cancel = CancellationToken::new();
    // The pid goes to a FILE, so the pipes never see a byte, and the fifo read never
    // returns.
    let mut cmd = sh("seq \"$$\" \"$$\" > \"$0\"; read line < \"$1\"");
    cmd.arg(dir.path().join("pid")).arg(dir.path().join("fifo"));
    let outcome = streamed(cmd, &heard, &cancel);
    let pid = wait_pid(&dir.path().join("pid"));
    cancel.cancel();
    let outcome = outcome
        .recv_timeout(HANG_GUARD)
        .expect("the stop never returned")
        .expect("the silent child run failed");
    assert!(outcome.cancelled && outcome.status.is_none(), "{outcome:?}");
    assert_eq!(
        (outcome.stdout_events, outcome.stderr_events),
        (0, 0),
        "a silent child reported output: {outcome:?}"
    );
    assert_reaped(pid);
}

/// An ordinary end stays ordinary and distinct from a stop: both markers are reported
/// before the outcome, and the child's own nonzero exit is that outcome — never a
/// cancel, never a kill.
#[test]
fn a_finite_child_reports_both_streams_and_its_own_nonzero_exit() {
    let (heard, _both_seen) = Heard::shared();
    let cancel = CancellationToken::new();
    let outcome = streamed(sh("seq 100 102; seq 200 202 1>&2; exit 7"), &heard, &cancel);
    let outcome = outcome
        .recv_timeout(HANG_GUARD)
        .expect("the finite child never ended")
        .expect("the finite child run failed");
    assert!(!outcome.cancelled, "{outcome:?}");
    assert_eq!(
        outcome.status.and_then(|s| s.code()),
        Some(7),
        "{outcome:?}"
    );
    assert!(
        outcome.stdout_events >= 1 && outcome.stderr_events >= 1,
        "{outcome:?}"
    );
    let stats = heard.stats();
    assert!(
        stats
            .stdout
            .windows(OUT_MARKER.len())
            .any(|w| w == OUT_MARKER),
        "{stats:?}"
    );
    assert!(
        stats
            .stderr
            .windows(ERR_MARKER.len())
            .any(|w| w == ERR_MARKER),
        "{stats:?}"
    );
}

/// A flood through the bounded queue is relayed whole: one mebibyte — several times the
/// queue's worst-case content — arrives byte for byte, and the child's success is the
/// outcome. The call retains no stream: it counts the chunks and moves them on, so the
/// queue's bound, not the child's output, is what core holds.
#[test]
fn a_flood_through_the_bounded_queue_is_relayed_whole() {
    let (heard, _both_seen) = Heard::shared();
    let cancel = CancellationToken::new();
    const FLOOD: u64 = 1 << 20;
    let outcome = streamed(
        sh(&format!("yes | head -c {FLOOD}; exit 0")),
        &heard,
        &cancel,
    );
    let outcome = outcome
        .recv_timeout(HANG_GUARD)
        .expect("the flood never ended")
        .expect("the flood run failed");
    assert!(!outcome.cancelled, "{outcome:?}");
    assert_eq!(
        outcome.status.and_then(|s| s.code()),
        Some(0),
        "{outcome:?}"
    );
    assert_eq!(outcome.stdout_bytes, FLOOD, "{outcome:?}");
    assert_eq!(outcome.stderr_events, 0, "{outcome:?}");
    assert_eq!(heard.stats().stdout.len() as u64, FLOOD);
}

/// A child that exits but leaves a background job holding the pipes (a login profile's
/// `x &`) does not wedge the stream: one grace bounds the wait, the child's own exit is
/// still the outcome, and what it wrote before is reported.
#[test]
fn a_background_job_does_not_hold_the_stream_past_one_grace() {
    let (heard, _both_seen) = Heard::shared();
    let cancel = CancellationToken::new();
    let outcome = streamed(sh("seq 100 102; sleep 2 &"), &heard, &cancel);
    let outcome = outcome
        .recv_timeout(HANG_GUARD)
        .expect("the child never ended")
        .expect("the run failed");
    assert!(!outcome.cancelled, "{outcome:?}");
    assert_eq!(
        outcome.status.and_then(|s| s.code()),
        Some(0),
        "{outcome:?}"
    );
    assert!(outcome.stdout_events >= 1, "{outcome:?}");
}
