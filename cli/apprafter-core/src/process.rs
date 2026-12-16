// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! Child processes with a deadline (D.3 overview §3.4): every pipe drained on its own thread,
//! the child polled, and on timeout or cancellation killed with everything it started.
//!
//! The child gets a process tree of its own, so a kill reaches the grandchildren too (a login
//! profile's hung network call, a tool's shim):
//! - Unix: a new session (`setsid` before exec), whose process group the kill signals. A new
//!   session rather than only a new process group (`process_group(0)`), because a session has
//!   no controlling terminal: an interactive shell (the macOS login-shell probe runs `-i`)
//!   started in a background process group of the terminal the app was launched from takes
//!   that terminal's foreground away from the app (zsh) or stops itself on SIGTTIN until the
//!   timeout (bash). Without one, it has no terminal to take, and a tool that would prompt on
//!   `/dev/tty` fails at once instead of waiting out the timeout.
//! - Windows: a Job Object, the child assigned while still suspended so nothing it starts can
//!   escape, then `TerminateJobObject`. `CREATE_NO_WINDOW` too, so the desktop (a GUI-subsystem
//!   process with no console) never flashes a console window per console tool it runs. The job
//!   is KILL_ON_JOB_CLOSE while the child runs: a process that ends without unwinding (Windows
//!   ending it once its console-close handler returns, End task, a crash) closes its handle to
//!   the job as it dies, and the tree dies with it instead of outliving it.
//!
//! A child that exits leaves its tree alone: only a timeout, a cancellation or (Windows) the end
//! of the process running it kills it.
//!
//! WI-1064 adds the streaming shape beside it: the same tree ownership, with each pipe
//! forwarded as [`Event::Output`] the moment it arrives — through a finite queue, so a fast
//! child is throttled by the reporter instead of growing core, and the whole stream is never
//! retained — and no deadline at all: a follow stream runs until the child exits or the cancel
//! trips ([`run_streaming`]).

use std::io::{self, Read};
use std::process::{Command, ExitStatus, Stdio};
use std::sync::{mpsc, Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use crate::report::{Event, Reporter, Stream};
use crate::CancellationToken;

const POLL: Duration = Duration::from_millis(50);
/// How long the pipes may stay open after the child is gone (something it started can hold
/// them): one deadline for both pipes, after which whatever arrived is returned.
const DRAIN_GRACE: Duration = Duration::from_secs(1);

/// What a bounded child left behind.
#[derive(Debug)]
pub struct BoundedOutput {
    /// `None` when the child was killed (timeout or cancellation).
    pub status: Option<ExitStatus>,
    /// Everything read from the pipe by the end of the drain grace, even when something the
    /// child started still holds it open.
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    /// Killed because the timeout passed (not because `cancel` tripped).
    pub timed_out: bool,
}

/// Spawn `cmd` (stdin null, both outputs piped) in a process tree of its own (module docs),
/// wait at most `timeout`, and kill the tree on timeout or when `cancel` trips (`status: None`;
/// `timed_out` only for the timeout). A missing program is the spawn's `ErrorKind::NotFound`,
/// for the caller to type.
///
/// `run_bounded` owns how the child is started: on Unix it runs `setsid` before exec (a
/// `process_group` set on `cmd` makes that fail), on Windows it sets the creation flags,
/// replacing any set on `cmd`.
pub fn run_bounded(
    mut cmd: Command,
    timeout: Duration,
    cancel: &CancellationToken,
) -> io::Result<BoundedOutput> {
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    tree::isolate(&mut cmd);
    let mut child = cmd.spawn()?;
    let tree = tree::Tree::adopt(&mut child)?;
    let (done, finished) = mpsc::channel();
    let stdout = drain(child.stdout.take(), &done);
    let stderr = drain(child.stderr.take(), &done);
    drop(done);
    let deadline = Instant::now() + timeout;
    let (status, timed_out) = loop {
        if let Some(status) = child.try_wait()? {
            tree.release();
            break (Some(status), false);
        }
        if cancel.is_cancelled() || Instant::now() >= deadline {
            tree.kill(&mut child);
            let _ = child.wait();
            break (None, !cancel.is_cancelled());
        }
        std::thread::sleep(POLL);
    };
    // One grace for both pipes: each drain reports its end of file, or the deadline passes.
    let grace = Instant::now() + DRAIN_GRACE;
    for _ in 0..2 {
        let left = grace.saturating_duration_since(Instant::now());
        if finished.recv_timeout(left).is_err() {
            break;
        }
    }
    Ok(BoundedOutput {
        status,
        stdout: take(&stdout),
        stderr: take(&stderr),
        timed_out,
    })
}

// -------------------------------------------------------------------------------------------
// Streaming children (WI-1064): the tree ownership of `run_bounded` with the pipes
// forwarded as they arrive — the shape a log follow needs. No deadline: the cancel alone
// ends a stream, a silent child with it.
// -------------------------------------------------------------------------------------------

/// How many chunks may sit unread between a drain and the reporter (WI-1064): a finite
/// queue whose backpressure throttles the reader instead of retaining the whole stream
/// in core. 64 × 8 KiB.
const STREAM_QUEUE: usize = 64;

/// The longest stdout line the detector will ever see (WI-1069 round 3): a child that
/// streams without newlines never grows the pre-ready accumulator past this. An
/// oversized line is abandoned WHOLE — no suffix of it is parsed, not even at end of
/// pipe — parsing resumes at the next newline, and the raw bytes keep relaying
/// regardless.
const DETECT_LINE_CAP: usize = 64 * 1024;

/// What a streamed child left behind.
#[derive(Debug)]
pub struct StreamedOutput {
    /// `None` when the child was killed (the cancel; there is no deadline to time out on).
    pub status: Option<ExitStatus>,
    /// Killed because `cancel` tripped, not the child's own end.
    pub cancelled: bool,
    /// [`Event::Output`] events reported for each stream before this value was returned.
    /// Both pipes are drained to their end (one [`DRAIN_GRACE`] when something the child
    /// started still holds one open) first: the exit status is never returned ahead of
    /// either stream's last byte.
    pub stdout_events: u64,
    pub stderr_events: u64,
    /// The bytes those events carried.
    pub stdout_bytes: u64,
    pub stderr_bytes: u64,
}

/// One packet between a pipe's drain and the reporter's loop: a chunk just read, or a
/// pipe's end. The ends ride the same finite queue, so a chunk read before an end can
/// never be reported after it.
enum Packet {
    Chunk(Stream, Vec<u8>),
    Ended,
}

/// Per-stream totals, counted where the events are reported — and how many pipes have
/// reported their end, which decides when the outcome may be returned.
#[derive(Debug, Default)]
struct Streamed {
    stdout_events: u64,
    stderr_events: u64,
    stdout_bytes: u64,
    stderr_bytes: u64,
    ends: usize,
}

impl Streamed {
    /// Report one packet, count it, and say whether it was a pipe's end.
    fn relay(&mut self, packet: Packet, reporter: &dyn Reporter) -> bool {
        match packet {
            Packet::Chunk(stream, bytes) => {
                let (events, total) = match stream {
                    Stream::Stdout => (&mut self.stdout_events, &mut self.stdout_bytes),
                    Stream::Stderr => (&mut self.stderr_events, &mut self.stderr_bytes),
                };
                *events += 1;
                *total += u64::try_from(bytes.len()).unwrap_or(u64::MAX);
                reporter.report(Event::Output { stream, bytes });
                false
            }
            Packet::Ended => true,
        }
    }
}

/// Spawn `cmd` (stdin null, both outputs piped) in a process tree of its own (module
/// docs) and forward what it writes as [`Event::Output`] the moment it arrives, stdout
/// and stderr alike, through one queue of at most [`STREAM_QUEUE`] chunks (WI-1064): a
/// child that floods its output is throttled by the reporter's loop — the whole stream
/// is never retained, only counted.
///
/// There is no deadline (a follow stream must not be cut short): the call returns when
/// the child exits and both pipes have ended, or when `cancel` trips — the whole tree is
/// killed, the child reaped (`wait`ed), and one drain grace ([`DRAIN_GRACE`], as
/// `run_bounded`'s) lets both pipes report their end, so both streams are reported
/// before the outcome is returned even when something the child started still holds a
/// pipe. A missing program is the spawn's `ErrorKind::NotFound`, as `run_bounded`'s.
pub fn run_streaming(
    mut cmd: Command,
    reporter: &dyn Reporter,
    cancel: &CancellationToken,
) -> io::Result<StreamedOutput> {
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    tree::isolate(&mut cmd);
    let mut child = cmd.spawn()?;
    let tree = tree::Tree::adopt(&mut child)?;
    let (packets, incoming) = mpsc::sync_channel::<Packet>(STREAM_QUEUE);
    stream_drain(child.stdout.take(), Stream::Stdout, &packets);
    stream_drain(child.stderr.take(), Stream::Stderr, &packets);
    drop(packets);
    let mut streamed = Streamed::default();
    let (mut status, mut cancelled) = (None, false);
    // Watch the child and relay what the pipes deliver until it is accounted for: its
    // own end, or the cancel's tree kill. The queue is drained non-blocking first, so a
    // flood of output never delays the watches; the watches check at [`POLL`]'s cadence,
    // as `run_bounded`'s do.
    loop {
        loop {
            match incoming.try_recv() {
                Ok(packet) => {
                    if streamed.relay(packet, reporter) {
                        streamed.ends += 1;
                    }
                }
                Err(mpsc::TryRecvError::Empty) => break,
                // Both drains are done — each queues its end before dropping its
                // sender, so both ends were received above.
                Err(mpsc::TryRecvError::Disconnected) => {
                    streamed.ends = 2;
                    break;
                }
            }
        }
        if cancelled || status.is_some() {
            break;
        }
        // The cancel first: a silent child must not wait out anything.
        if cancel.is_cancelled() {
            tree.kill(&mut child);
            let _ = child.wait();
            cancelled = true;
            break;
        }
        if let Some(s) = child.try_wait()? {
            tree.release();
            status = Some(s);
            break;
        }
        std::thread::sleep(POLL);
    }
    // One grace for both pipes (as `run_bounded`'s): report what they still deliver and
    // wait for both ends, so the last byte read is reported before the outcome is
    // returned — a status never outruns its streams.
    let grace = Instant::now() + DRAIN_GRACE;
    while streamed.ends < 2 {
        match incoming.recv_timeout(grace.saturating_duration_since(Instant::now())) {
            Ok(packet) => {
                if streamed.relay(packet, reporter) {
                    streamed.ends += 1;
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => break,
            Err(mpsc::RecvTimeoutError::Disconnected) => streamed.ends = 2,
        }
    }
    // Whatever landed in the drains' blocked sends before the reader stopped.
    while let Ok(packet) = incoming.try_recv() {
        if streamed.relay(packet, reporter) {
            streamed.ends += 1;
        }
    }
    Ok(StreamedOutput {
        status,
        cancelled,
        stdout_events: streamed.stdout_events,
        stderr_events: streamed.stderr_events,
        stdout_bytes: streamed.stdout_bytes,
        stderr_bytes: streamed.stderr_bytes,
    })
}

/// Read `pipe` chunk by chunk into the bounded queue on a thread of its own (module
/// docs): the queue's backpressure, never a whole-stream buffer, is what bounds core.
/// The pipe's end is queued on the same queue, after its last chunk. A missing pipe ends
/// at once; a queue whose reader has gone (the call returned) fails the blocked send and
/// ends the drain, leaving nothing behind.
fn stream_drain(
    pipe: Option<impl Read + Send + 'static>,
    stream: Stream,
    packets: &mpsc::SyncSender<Packet>,
) {
    let packets = packets.clone();
    let Some(mut pipe) = pipe else {
        let _ = packets.send(Packet::Ended);
        return;
    };
    std::thread::spawn(move || {
        let mut chunk = [0u8; 8192];
        loop {
            match pipe.read(&mut chunk) {
                Ok(0) => break,
                Ok(n) => {
                    // A full queue blocks here until the reader's loop drains it; a
                    // returned call fails it here. Either way nothing is retained.
                    if packets
                        .send(Packet::Chunk(stream, chunk[..n].to_vec()))
                        .is_err()
                    {
                        break;
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(_) => break,
            }
        }
        let _ = packets.send(Packet::Ended);
    });
}

// -------------------------------------------------------------------------------------------
// Watched children (WI-1069 round 2): the streaming shape with a bounded readiness phase.
// A port-forward must keep running long after its caller has moved on, so the call cannot
// end at readiness — but it must also refuse to wait unbounded for a child that never
// readies. One watch: the pipes relayed as they arrive (never buffered whole), the
// detector consulted per complete stdout LINE until it answers once, `on_ready` fired
// once on the watching thread, the readiness deadline lifted from that moment, and the
// tree killed and reaped on the cancel or — pre-readiness only — at the deadline.
// -------------------------------------------------------------------------------------------

/// What a watched child left behind.
#[derive(Debug)]
pub struct WatchedOutput {
    /// Whether the detector answered while the child was alive: `on_ready` fired exactly
    /// once for that answer, and the readiness deadline was lifted from that moment. The
    /// answer itself went to the callback — a caller that wants to keep it captures it
    /// there.
    pub readied: bool,
    /// The child's own exit (`None` when it was killed — the cancel, or a readiness
    /// deadline that passed).
    pub status: Option<ExitStatus>,
    /// Killed because the cancel tripped, not the child's own end.
    pub cancelled: bool,
    /// Killed because the readiness deadline passed on a child that never readied.
    pub timed_out: bool,
    /// [`Event::Output`] events reported per stream before this value was returned — both
    /// pipes drained to their end first (one [`DRAIN_GRACE`]), so a status never outruns
    /// its streams.
    pub stdout_events: u64,
    pub stderr_events: u64,
    pub stdout_bytes: u64,
    pub stderr_bytes: u64,
}

/// Spawn `cmd` (stdin null, both outputs piped) in a process tree of its own (module
/// docs) and watch it for readiness: `detect` is called for every COMPLETE stdout line
/// (the last, unterminated one included) until it answers — at most one answer, the
/// FIRST line it accepts. On that answer `on_ready` fires once, on the watching thread,
/// and the readiness deadline is lifted: the watch continues — output relayed as it
/// arrives through one bounded queue, exactly as [`run_streaming`]'s — until the child
/// exits or `cancel` trips. Before readiness the deadline bounds the watch: a SILENT
/// child (no line it accepts) is killed with its tree and reaped at the deadline
/// (`timed_out`), as is one that only ever answers lines `detect` rejects.
///
/// The stdout drainer is line-reassembling for the detector only; the bytes are relayed
/// in arrival order regardless of line boundaries, so a reporter sees what the child
/// wrote, not what the detector asked about. `on_ready` may fire while the child is
/// already on its way out — its own end is still the outcome (`Exited`), never a
/// retroactive un-readying.
pub fn run_watched<T, D, F>(
    mut cmd: Command,
    reporter: &dyn Reporter,
    detect: D,
    on_ready: F,
    ready_timeout: Duration,
    cancel: &CancellationToken,
) -> io::Result<WatchedOutput>
where
    T: Send + 'static,
    D: FnMut(&str) -> Option<T> + Send + 'static,
    F: FnOnce(T),
{
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    tree::isolate(&mut cmd);
    let mut child = cmd.spawn()?;
    let tree = tree::Tree::adopt(&mut child)?;
    let (packets, incoming) = mpsc::sync_channel::<Packet>(STREAM_QUEUE);
    let (ready_tx, ready_rx) = mpsc::channel::<T>();
    watched_stdout_drain(child.stdout.take(), detect, ready_tx, &packets);
    stream_drain(child.stderr.take(), Stream::Stderr, &packets);
    drop(packets);
    let mut streamed = Streamed::default();
    let deadline = Instant::now() + ready_timeout;
    // Whether the detector answered (and `on_ready` fired): the readiness deadline is
    // lifted from that moment.
    let mut readied = false;
    // `FnOnce` by contract: the callback fires at most once, so the loop takes it.
    let mut on_ready = Some(on_ready);
    // The detector answers at most once; once the answer is in (or the drainer is gone
    // without one) the readiness channel is never consulted again.
    let mut detector_done = false;
    let (mut status, mut cancelled, mut timed_out) = (None, false, false);
    loop {
        // Relay at most one queue-batch per watch: a flooding child cannot delay the
        // cancel, exit and bound checks past the batch.
        for _ in 0..STREAM_QUEUE {
            match incoming.try_recv() {
                Ok(packet) => {
                    if streamed.relay(packet, reporter) {
                        streamed.ends += 1;
                    }
                }
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => {
                    streamed.ends = 2;
                    break;
                }
            }
        }
        if cancelled || status.is_some() {
            break;
        }
        // The cancel, the child's own end and the readiness bound are all checked BEFORE
        // any queued ready fact is delivered (WI-1069 round 3): a cancelled, expired or
        // already exited forward must not fire the caller's callback — the one that
        // opens a browser. The cancel first: a silent child must not wait out anything.
        if cancel.is_cancelled() {
            tree.kill(&mut child);
            let _ = child.wait();
            cancelled = true;
            break;
        }
        if let Some(s) = child.try_wait()? {
            tree.release();
            status = Some(s);
            break;
        }
        // Bounded readiness only: once `on_ready` fired, no deadline applies.
        if !readied && Instant::now() >= deadline {
            tree.kill(&mut child);
            let _ = child.wait();
            timed_out = true;
            break;
        }
        if !detector_done {
            match ready_rx.try_recv() {
                Ok(t) => {
                    detector_done = true;
                    readied = true;
                    // Delivered only after this iteration found the child alive, the
                    // cancel quiet and the bound unexpired; the deadline is lifted from
                    // this moment: a ready forward is watched to its own end or the
                    // cancel, never cut short.
                    if let Some(fire) = on_ready.take() {
                        fire(t);
                    }
                }
                // The stdout drainer is gone and never answered: no readiness is coming.
                Err(mpsc::TryRecvError::Disconnected) => detector_done = true,
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
        std::thread::sleep(POLL);
    }
    // One grace for both pipes (as `run_streaming`'s), bounded by WALL CLOCK even when
    // packets keep arriving: whatever is relayed within the grace is what the outcome
    // carries, and the loop cannot outlive it.
    let grace_end = Instant::now() + DRAIN_GRACE;
    while streamed.ends < 2 && Instant::now() < grace_end {
        match incoming.recv_timeout(grace_end.saturating_duration_since(Instant::now())) {
            Ok(packet) => {
                if streamed.relay(packet, reporter) {
                    streamed.ends += 1;
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => break,
            Err(mpsc::RecvTimeoutError::Disconnected) => streamed.ends = 2,
        }
    }
    // Whatever landed in the drains' blocked sends before the reader stopped — the same
    // wall-clock bound applies while a flood keeps the queue non-empty.
    while streamed.ends < 2 && Instant::now() < grace_end {
        match incoming.try_recv() {
            Ok(packet) => {
                if streamed.relay(packet, reporter) {
                    streamed.ends += 1;
                }
            }
            Err(mpsc::TryRecvError::Empty) => break,
            Err(mpsc::TryRecvError::Disconnected) => streamed.ends = 2,
        }
    }
    Ok(WatchedOutput {
        readied,
        status,
        cancelled,
        timed_out,
        stdout_events: streamed.stdout_events,
        stderr_events: streamed.stderr_events,
        stdout_bytes: streamed.stdout_bytes,
        stderr_bytes: streamed.stderr_bytes,
    })
}

/// Complete every line the chunk completes, hand each one to `detect` (until it answers
/// once), and drop the consumed prefix — a partial tail stays in `line` for the next
/// chunk. The bytes themselves are queued by the caller, in arrival order.
fn feed_lines<T, D>(
    bytes: &[u8],
    line: &mut Vec<u8>,
    signaled: &mut bool,
    detect: &mut D,
    ready: &mpsc::Sender<T>,
) where
    T: Send + 'static,
    D: FnMut(&str) -> Option<T>,
{
    line.extend_from_slice(bytes);
    let mut consumed = 0usize;
    while let Some(pos) = line[consumed..].iter().position(|&b| b == b'\n') {
        let end = consumed + pos;
        if !*signaled {
            let text = String::from_utf8_lossy(&line[consumed..end]).into_owned();
            if let Some(t) = detect(&text) {
                *signaled = true;
                let _ = ready.send(t);
            }
        }
        consumed = end + 1;
    }
    line.drain(..consumed);
}

/// stdout's drain for [`run_watched`]: the bytes are queued chunk by chunk in arrival
/// order (as [`stream_drain`]'s), while complete lines — reassembled across chunks, the
/// final unterminated one included — are handed to `detect` until it answers once; the
/// answer rides its own channel to the watching thread.
fn watched_stdout_drain<T, D>(
    pipe: Option<impl Read + Send + 'static>,
    mut detect: D,
    ready: mpsc::Sender<T>,
    packets: &mpsc::SyncSender<Packet>,
) where
    T: Send + 'static,
    D: FnMut(&str) -> Option<T> + Send + 'static,
{
    let packets = packets.clone();
    let Some(mut pipe) = pipe else {
        let _ = packets.send(Packet::Ended);
        return;
    };
    std::thread::spawn(move || {
        let mut chunk = [0u8; 8192];
        // The line being reassembled across chunks; empty at line boundaries.
        let mut line = Vec::new();
        let mut signaled = false;
        // Whether the accumulator is mid-abandonment: an oversized line is discarded
        // whole until its newline ends it (WI-1069 round 3).
        let mut overflow = false;
        loop {
            match pipe.read(&mut chunk) {
                Ok(0) => break,
                Ok(n) => {
                    let mut rest: &[u8] = &chunk[..n];
                    if overflow {
                        // Scan ONLY for the newline that ends the abandoned line:
                        // nothing before it is parsed, however long it runs.
                        match rest.iter().position(|&b| b == b'\n') {
                            Some(pos) => {
                                overflow = false;
                                line.clear();
                                rest = &rest[pos + 1..];
                            }
                            None => rest = &[],
                        }
                    }
                    if signaled {
                        // Readiness answered: line assembly is skipped entirely — the
                        // raw bytes still relay below.
                        line.clear();
                    } else if !rest.is_empty() {
                        feed_lines(rest, &mut line, &mut signaled, &mut detect, &ready);
                    }
                    if !signaled && line.len() >= DETECT_LINE_CAP {
                        // Over the cap with no newline: the line is abandoned whole —
                        // the accumulator drops it and stays bounded; a suffix is never
                        // parsed, not even at end of pipe.
                        overflow = true;
                        line.clear();
                    }
                    // The bytes go out in arrival order, whatever the detector asked.
                    if packets
                        .send(Packet::Chunk(Stream::Stdout, chunk[..n].to_vec()))
                        .is_err()
                    {
                        break;
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(_) => break,
            }
        }
        // A last line without its newline still counts (kubectl's banner is terminated,
        // but a truncated pipe must not hide what it did say) — unless it was abandoned
        // as oversized or cleared after readiness: no suffix is ever parsed.
        if !line.is_empty() && !signaled && !overflow {
            let text = String::from_utf8_lossy(&line).into_owned();
            if let Some(t) = detect(&text) {
                let _ = ready.send(t);
            }
        }
        let _ = packets.send(Packet::Ended);
    });
}

type Buffer = Arc<Mutex<Vec<u8>>>;

/// Read `pipe` chunk by chunk into a shared buffer on a thread of its own; `done` hears when it
/// reaches end of file. A missing pipe is an empty buffer, done at once.
fn drain(pipe: Option<impl Read + Send + 'static>, done: &mpsc::Sender<()>) -> Buffer {
    let buf = Buffer::default();
    let done = done.clone();
    let Some(mut pipe) = pipe else {
        let _ = done.send(());
        return buf;
    };
    let sink = Arc::clone(&buf);
    std::thread::spawn(move || {
        let mut chunk = [0u8; 8192];
        loop {
            match pipe.read(&mut chunk) {
                Ok(0) => break,
                Ok(n) => sink
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .extend_from_slice(&chunk[..n]),
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(_) => break,
            }
        }
        let _ = done.send(());
    });
    buf
}

/// What `buf` holds now; a drain still reading appends to the emptied buffer, unseen.
fn take(buf: &Buffer) -> Vec<u8> {
    std::mem::take(&mut *buf.lock().unwrap_or_else(PoisonError::into_inner))
}

#[cfg(unix)]
mod tree {
    use std::io;
    use std::os::unix::process::CommandExt;
    use std::process::{Child, Command};

    /// A new session (module docs), so the child leads a process group of its own.
    pub(super) fn isolate(cmd: &mut Command) {
        // SAFETY: `setsid` is async-signal-safe and touches no memory of this process.
        unsafe {
            cmd.pre_exec(|| {
                if libc::setsid() == -1 {
                    return Err(io::Error::last_os_error());
                }
                Ok(())
            });
        }
    }

    /// The child's process group: its pid, as the session leader.
    pub(super) struct Tree {
        group: libc::pid_t,
    }

    impl Tree {
        pub(super) fn adopt(child: &mut Child) -> io::Result<Tree> {
            let group = libc::pid_t::try_from(child.id())
                .map_err(|_| io::Error::other("child pid out of range"))?;
            Ok(Tree { group })
        }

        /// SIGKILL to the whole group. The child is not reaped yet, so its pid (the group id)
        /// cannot have been reused.
        pub(super) fn kill(&self, child: &mut Child) {
            // SAFETY: a plain signal to a process group this call created.
            unsafe { libc::kill(-self.group, libc::SIGKILL) };
            let _ = child.kill();
        }

        /// The child exited on its own. Nothing to do: a session outlives this process anyway.
        pub(super) fn release(&self) {}
    }
}

#[cfg(windows)]
mod tree {
    use std::io;
    use std::os::windows::io::AsRawHandle;
    use std::os::windows::process::CommandExt;
    use std::process::{Child, Command};

    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Thread32First, Thread32Next, TH32CS_SNAPTHREAD, THREADENTRY32,
    };
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
        SetInformationJobObject, TerminateJobObject, JOBOBJECT_BASIC_LIMIT_INFORMATION,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JOB_OBJECT_LIMIT, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    };
    use windows_sys::Win32::System::Threading::{
        OpenThread, ResumeThread, CREATE_NO_WINDOW, CREATE_SUSPENDED, THREAD_SUSPEND_RESUME,
    };

    /// No console window; suspended until it is in the job ([`Tree::adopt`]).
    pub(super) fn isolate(cmd: &mut Command) {
        cmd.creation_flags(CREATE_NO_WINDOW | CREATE_SUSPENDED);
    }

    /// The Job Object the child (and everything it starts) belongs to; `None` when Windows
    /// would not make or assign one, and then a kill reaches the child alone.
    pub(super) struct Tree {
        job: Option<HANDLE>,
    }

    impl Tree {
        /// Put the suspended child in a new job, then resume it. A child that cannot be
        /// resumed is killed: it would only wait out the timeout.
        pub(super) fn adopt(child: &mut Child) -> io::Result<Tree> {
            let tree = Tree { job: assign(child) };
            if let Err(e) = resume(child.id()) {
                tree.kill(child);
                let _ = child.wait();
                return Err(e);
            }
            Ok(tree)
        }

        pub(super) fn kill(&self, child: &mut Child) {
            if let Some(job) = self.job {
                // SAFETY: `job` is a live job handle this tree owns.
                unsafe { TerminateJobObject(job, 1) };
            }
            let _ = child.kill();
        }

        /// The child exited on its own: what it left running stays running (module docs), so
        /// the job stops killing its processes when its handle closes.
        pub(super) fn release(&self) {
            if let Some(job) = self.job {
                limit(job, 0);
            }
        }
    }

    impl Drop for Tree {
        fn drop(&mut self) {
            if let Some(job) = self.job {
                // SAFETY: closed once, here. The job lives on while processes are in it; this
                // is its only handle, so closing it kills them unless `release` ran first.
                unsafe { CloseHandle(job) };
            }
        }
    }

    fn assign(child: &Child) -> Option<HANDLE> {
        // SAFETY: an unnamed job with default security; no pointer outlives the call. Its
        // handle is not inheritable, so no child holds the job open past this process.
        let job = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
        if job.is_null() {
            return None;
        }
        // Kill-on-close (module docs), set before the child is in the job.
        limit(job, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE);
        // SAFETY: both handles are live; the child's is borrowed from `child`.
        if unsafe { AssignProcessToJobObject(job, child.as_raw_handle() as HANDLE) } == 0 {
            // SAFETY: the job was made above and is closed once.
            unsafe { CloseHandle(job) };
            return None;
        }
        Some(job)
    }

    /// Set `job`'s limits to `flags` alone. Windows refuses only a bad handle or a malformed
    /// struct, and this module passes neither.
    fn limit(job: HANDLE, flags: JOB_OBJECT_LIMIT) {
        let info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION {
            BasicLimitInformation: JOBOBJECT_BASIC_LIMIT_INFORMATION {
                LimitFlags: flags,
                ..Default::default()
            },
            ..Default::default()
        };
        // SAFETY: `job` is a live job handle; `info` is a correctly sized struct of this frame,
        // read during the call only.
        unsafe {
            SetInformationJobObject(
                job,
                JobObjectExtendedLimitInformation,
                (&info as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
                std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            );
        }
    }

    /// Resume every thread of the suspended process `pid` (std keeps no thread handle).
    fn resume(pid: u32) -> io::Result<()> {
        // SAFETY: a snapshot of the system's threads, closed below.
        let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0) };
        if snapshot == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        let mut entry = THREADENTRY32 {
            dwSize: std::mem::size_of::<THREADENTRY32>() as u32,
            cntUsage: 0,
            th32ThreadID: 0,
            th32OwnerProcessID: 0,
            tpBasePri: 0,
            tpDeltaPri: 0,
            dwFlags: 0,
        };
        let mut resumed = 0;
        // SAFETY: `entry` is a correctly sized THREADENTRY32 owned by this frame.
        let mut more = unsafe { Thread32First(snapshot, &mut entry) } != 0;
        while more {
            if entry.th32OwnerProcessID == pid {
                // SAFETY: a handle opened, used and closed right here.
                unsafe {
                    let thread = OpenThread(THREAD_SUSPEND_RESUME, 0, entry.th32ThreadID);
                    if !thread.is_null() {
                        if ResumeThread(thread) != u32::MAX {
                            resumed += 1;
                        }
                        CloseHandle(thread);
                    }
                }
            }
            // SAFETY: as for Thread32First.
            more = unsafe { Thread32Next(snapshot, &mut entry) } != 0;
        }
        // SAFETY: the snapshot is closed once.
        unsafe { CloseHandle(snapshot) };
        if resumed == 0 {
            return Err(io::Error::other(format!(
                "could not resume the suspended child process {pid}"
            )));
        }
        Ok(())
    }
}

/// `#[cfg(unix)]`: they need `sh` (listed in the plan's Gate for the Windows check).
/// Whether process `pid` exists now (D.4a T44): `Some(false)` only when the OS says there is no
/// such process; `None` when it cannot say — or for pid 0 and below `i32::MAX`'s complement,
/// which `kill` reads as process groups.
#[cfg(unix)]
pub(crate) fn alive(pid: u32) -> Option<bool> {
    let pid = libc::pid_t::try_from(pid).ok().filter(|p| *p > 0)?;
    // SAFETY: signal 0 delivers nothing; it only asks whether `pid` exists.
    if unsafe { libc::kill(pid, 0) } == 0 {
        return Some(true);
    }
    match std::io::Error::last_os_error().raw_os_error() {
        Some(libc::ESRCH) => Some(false),
        Some(libc::EPERM) => Some(true),
        _ => None,
    }
}

#[cfg(windows)]
pub(crate) fn alive(pid: u32) -> Option<bool> {
    use windows_sys::Win32::Foundation::{
        CloseHandle, GetLastError, ERROR_INVALID_PARAMETER, STILL_ACTIVE,
    };
    use windows_sys::Win32::System::Threading::{
        GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    };
    // SAFETY: plain values in; the handle is closed below.
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if handle.is_null() {
        // SAFETY: this thread's last error. Access denied means the process exists.
        return match unsafe { GetLastError() } {
            ERROR_INVALID_PARAMETER => Some(false),
            _ => Some(true),
        };
    }
    let mut code = 0u32;
    // SAFETY: `handle` is open; `code` is a valid out pointer.
    let read = unsafe { GetExitCodeProcess(handle, &mut code) } != 0;
    // SAFETY: opened above, closed once.
    unsafe { CloseHandle(handle) };
    read.then_some(code == STILL_ACTIVE as u32)
}

/// When a process started, as the OS records it, unconverted: the Linux `starttime` field of
/// `/proc/<pid>/stat` (clock ticks after boot), macOS `proc_pidinfo`'s start in microseconds,
/// Windows the creation `FILETIME`. Only ever compared for equality with another reading of
/// the same pid — a pid whose start moved is another process (pid reuse; sudo's rule) — and
/// never turned into wall time: Linux's boot time moves with the clock, so a converted start
/// would move with a clock step while a file's mtime stays (D.4a T44, critic finding 7).
/// Shared by the runtime dir's sweep (T44) and a terminal holder's session binding (d4a-e,
/// T51; its D7).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ProcStart(u64);

impl ProcStart {
    /// The reading itself, as a kubeconfig copy's name records it (T44).
    pub(crate) fn raw(self) -> u64 {
        self.0
    }
}

/// `pid`'s start, or `None` when no such process exists or it cannot be read.
pub fn started(pid: u32) -> Option<ProcStart> {
    os_start(pid).map(ProcStart)
}

#[cfg(target_os = "linux")]
fn os_start(pid: u32) -> Option<u64> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    // `comm` (field 2) may hold spaces and parentheses: the fields after it start past the
    // last `)`. Field 22, `starttime`, is the 20th of those (field 3, `state`, is the first).
    let rest = &stat[stat.rfind(')')? + 1..];
    rest.split_whitespace().nth(19)?.parse().ok()
}

#[cfg(target_os = "macos")]
fn os_start(pid: u32) -> Option<u64> {
    let pid = libc::c_int::try_from(pid).ok().filter(|p| *p > 0)?;
    let size = libc::c_int::try_from(std::mem::size_of::<libc::proc_bsdinfo>()).ok()?;
    let mut info = std::mem::MaybeUninit::<libc::proc_bsdinfo>::zeroed();
    // SAFETY: proc_pidinfo writes at most `size` bytes into `info`.
    let got = unsafe {
        libc::proc_pidinfo(
            pid,
            libc::PROC_PIDTBSDINFO,
            0,
            info.as_mut_ptr().cast(),
            size,
        )
    };
    if got != size {
        return None;
    }
    // SAFETY: all `size` bytes were written.
    let info = unsafe { info.assume_init() };
    info.pbi_start_tvsec
        .checked_mul(1_000_000)?
        .checked_add(info.pbi_start_tvusec)
}

#[cfg(all(unix, not(any(target_os = "linux", target_os = "macos"))))]
fn os_start(_pid: u32) -> Option<u64> {
    None
}

#[cfg(windows)]
fn os_start(pid: u32) -> Option<u64> {
    use windows_sys::Win32::Foundation::{CloseHandle, FILETIME};
    use windows_sys::Win32::System::Threading::{
        GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    };
    // SAFETY: plain values in; the handle is closed below.
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if handle.is_null() {
        return None;
    }
    let zero = FILETIME {
        dwLowDateTime: 0,
        dwHighDateTime: 0,
    };
    let (mut created, mut exited, mut kernel, mut user) = (zero, zero, zero, zero);
    // SAFETY: `handle` is open; the four are valid out pointers.
    let read =
        unsafe { GetProcessTimes(handle, &mut created, &mut exited, &mut kernel, &mut user) } != 0;
    // SAFETY: opened above, closed once.
    unsafe { CloseHandle(handle) };
    read.then(|| (u64::from(created.dwHighDateTime) << 32) | u64::from(created.dwLowDateTime))
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::io;
    use std::process::Command;
    use std::time::{Duration, Instant};

    use crate::CancellationToken;

    fn sh(script: &str) -> Command {
        let mut c = Command::new("sh");
        c.args(["-c", script]);
        c
    }

    #[test]
    fn output_and_status_are_captured() {
        let out = run_bounded(
            sh("printf out; printf err >&2; exit 3"),
            Duration::from_secs(5),
            &CancellationToken::new(),
        )
        .unwrap();
        assert_eq!(
            (out.stdout.as_slice(), out.stderr.as_slice()),
            (&b"out"[..], &b"err"[..])
        );
        assert_eq!(out.status.and_then(|s| s.code()), Some(3));
        assert!(!out.timed_out);
    }

    #[test]
    fn a_child_past_the_timeout_is_killed() {
        let started = Instant::now();
        let out = run_bounded(
            sh("sleep 10"),
            Duration::from_millis(200),
            &CancellationToken::new(),
        )
        .unwrap();
        assert!(out.timed_out && out.status.is_none());
        assert!(
            started.elapsed() < Duration::from_secs(3),
            "{:?}",
            started.elapsed()
        );
    }

    #[test]
    fn a_cancelled_child_is_killed_and_not_timed_out() {
        let cancel = CancellationToken::new();
        let trip = cancel.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(100));
            trip.cancel();
        });
        let out = run_bounded(sh("sleep 10"), Duration::from_secs(10), &cancel).unwrap();
        assert!(!out.timed_out && out.status.is_none());
    }

    /// (a) A background job keeps the pipes open after the child exits (a login profile's
    /// `x &`): the bytes the child wrote before are kept, and the call ends after one grace.
    #[test]
    fn output_written_before_a_background_job_holds_the_pipe_is_kept() {
        let started = Instant::now();
        let out = run_bounded(
            sh("printf out; sleep 5 &"),
            Duration::from_secs(5),
            &CancellationToken::new(),
        )
        .unwrap();
        let took = started.elapsed();
        assert_eq!(out.stdout, b"out");
        assert_eq!(out.status.and_then(|s| s.code()), Some(0));
        assert!(took < DRAIN_GRACE + Duration::from_millis(700), "{took:?}");
    }

    /// (b) A timeout kills the child's whole session: a hung grandchild does not outlive it.
    #[test]
    fn a_timeout_kills_the_grandchildren_too() {
        let dir = tempfile::tempdir().unwrap();
        let pid_file = dir.path().join("grandchild.pid");
        let mut cmd = sh(r#"sleep 30 & echo $! > "$0"; wait"#);
        cmd.arg(&pid_file);
        let timeout = Duration::from_millis(500);
        let started = Instant::now();
        let out = run_bounded(cmd, timeout, &CancellationToken::new()).unwrap();
        let took = started.elapsed();
        assert!(out.timed_out && out.status.is_none());
        let pid: libc::pid_t = std::fs::read_to_string(&pid_file)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        // Killed, then reaped by init: give the reaper a moment.
        let gone = (0..60).any(|_| {
            // SAFETY: signal 0 only checks that `pid` exists.
            let alive = unsafe { libc::kill(pid, 0) } == 0;
            if alive {
                std::thread::sleep(Duration::from_millis(50));
            }
            !alive
        });
        if !gone {
            // SAFETY: the grandchild this test started; do not leave it running.
            unsafe { libc::kill(pid, libc::SIGKILL) };
        }
        assert!(gone, "grandchild {pid} outlived the timeout");
        assert!(took < timeout + DRAIN_GRACE, "{took:?}");
    }

    /// (c) Both pipes held open after the child is gone wait out ONE shared grace, not one each.
    #[test]
    fn both_held_pipes_share_one_grace() {
        let started = Instant::now();
        let out = run_bounded(
            sh("printf out; printf err >&2; sleep 5 &"),
            Duration::from_secs(5),
            &CancellationToken::new(),
        )
        .unwrap();
        let took = started.elapsed();
        assert!(took < DRAIN_GRACE + DRAIN_GRACE / 2, "{took:?}");
        assert_eq!(
            (out.stdout.as_slice(), out.stderr.as_slice()),
            (&b"out"[..], &b"err"[..])
        );
    }

    #[test]
    fn a_missing_program_is_not_found() {
        let err = run_bounded(
            Command::new("definitely-not-a-binary-9f3a"),
            Duration::from_secs(1),
            &CancellationToken::new(),
        )
        .unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::NotFound);
    }

    // -----------------------------------------------------------------------------------
    // The watched child (WI-1069 round 3): the oversized/unterminated-line rule and the
    // ready-delivery order. Real `sh` children, bounded outcomes (GOTCHA-332), every OS
    // where `sh` exists — the same Gate as the rest of this module.
    // -----------------------------------------------------------------------------------

    use std::sync::atomic::{AtomicUsize, Ordering as AtomicOrdering};
    use std::sync::Arc;

    use crate::report::NullReporter;

    /// A counting detector: how many lines it accepted, shared with the test.
    fn counting(seen: Arc<AtomicUsize>) -> impl FnMut(&str) -> Option<()> + Send + 'static {
        move |line: &str| {
            if line.trim_end() == "READY" {
                seen.fetch_add(1, AtomicOrdering::SeqCst);
                Some(())
            } else {
                None
            }
        }
    }

    /// An oversized, UNTERMINATED line is abandoned whole, and parsing resumes at the
    /// next newline: the flood is never parsed, the READY line that follows the
    /// newline-ending flood is — exactly once.
    #[test]
    fn an_oversized_line_is_ignored_whole_and_parsing_resumes_at_the_next_newline() {
        let seen = Arc::new(AtomicUsize::new(0));
        let out = run_watched(
            // Once READY is parsed the deadline is lifted (a ready watch runs until its
            // own end or the cancel), so the child ends ITSELF shortly after reading —
            // alive well past the delivery cadence (the exit check must find it alive at
            // least once), then its own exit ends the run.
            sh("printf 'A%.0s' $(seq 1 70000); printf '\\nREADY\\n'; sleep 0.3"),
            &NullReporter,
            counting(Arc::clone(&seen)),
            |_: ()| {},
            Duration::from_secs(3),
            &CancellationToken::new(),
        )
        .unwrap();
        assert_eq!(
            seen.load(AtomicOrdering::SeqCst),
            1,
            "the READY line after the oversized one must be parsed exactly once"
        );
        assert!(out.readied && !out.timed_out && !out.cancelled, "{out:?}");
        assert_eq!(out.status.and_then(|s| s.code()), Some(0), "{out:?}");
    }

    /// The suffix of an abandoned oversized line is NEVER parsed — not even at end of
    /// pipe: the same flood followed by `READY` without a newline readies nothing, and
    /// the bound kills the child.
    #[test]
    fn an_oversized_line_suffix_is_never_parsed_even_at_end_of_pipe() {
        let seen = Arc::new(AtomicUsize::new(0));
        let out = run_watched(
            sh("printf 'A%.0s' $(seq 1 70000); printf 'READY'; sleep 30"),
            &NullReporter,
            counting(Arc::clone(&seen)),
            |_: ()| {},
            Duration::from_millis(500),
            &CancellationToken::new(),
        )
        .unwrap();
        assert_eq!(
            seen.load(AtomicOrdering::SeqCst),
            0,
            "a suffix of an oversized line was parsed"
        );
        assert!(!out.readied && out.timed_out, "{out:?}");
    }

    /// After the first match, line assembly is skipped entirely (the detector is
    /// consulted exactly once) while the raw bytes still relay.
    #[test]
    fn after_the_first_match_assembly_is_skipped_but_raw_output_still_relays() {
        let seen = Arc::new(AtomicUsize::new(0));
        let out = run_watched(
            // After readiness the deadline is lifted, so the child ends ITSELF shortly
            // after its three lines — alive well past the delivery cadence, then its own
            // exit ends the run.
            sh("printf 'READY\\nREADY\\nREADY\\n'; sleep 0.3"),
            &NullReporter,
            counting(Arc::clone(&seen)),
            |_: ()| {},
            Duration::from_secs(3),
            &CancellationToken::new(),
        )
        .unwrap();
        assert_eq!(
            seen.load(AtomicOrdering::SeqCst),
            1,
            "the detector ran more than once after its first match"
        );
        assert!(out.readied, "{out:?}");
        assert!(
            out.stdout_bytes >= "READY\nREADY\nREADY\n".len() as u64,
            "raw output stopped relaying after readiness: {out:?}"
        );
        assert_eq!(out.status.and_then(|s| s.code()), Some(0), "{out:?}");
    }

    /// A cancel that is ALREADY tripped is checked before any queued ready fact is
    /// delivered: even a child that says READY at once cannot fire the callback (the
    /// browser opener) for a cancelled forward.
    #[test]
    fn a_pre_cancelled_watch_delivers_no_ready_callback() {
        let fired = Arc::new(AtomicUsize::new(0));
        let fired_t = Arc::clone(&fired);
        let cancel = CancellationToken::new();
        cancel.cancel();
        let out = run_watched(
            sh("seq 1 1 >/dev/null; printf 'READY\\n'; sleep 30"),
            &NullReporter,
            move |line: &str| {
                if line.trim_end() == "READY" {
                    fired_t.fetch_add(1, AtomicOrdering::SeqCst);
                    Some(())
                } else {
                    None
                }
            },
            |_: ()| {},
            Duration::from_secs(3),
            &cancel,
        )
        .unwrap();
        assert!(out.cancelled && !out.readied, "{out:?}");
        assert_eq!(
            fired.load(AtomicOrdering::SeqCst),
            0,
            "a cancelled forward fired the ready callback"
        );
    }

    /// An already-expired bound is checked before any queued ready fact: the same
    /// READY-now child readies nothing under a zero bound, and the callback never fires.
    #[test]
    fn an_expired_bound_delivers_no_ready_callback() {
        let fired = Arc::new(AtomicUsize::new(0));
        let fired_t = Arc::clone(&fired);
        let out = run_watched(
            sh("seq 1 1 >/dev/null; printf 'READY\\n'; sleep 30"),
            &NullReporter,
            move |line: &str| {
                if line.trim_end() == "READY" {
                    fired_t.fetch_add(1, AtomicOrdering::SeqCst);
                    Some(())
                } else {
                    None
                }
            },
            |_: ()| {},
            Duration::ZERO,
            &CancellationToken::new(),
        )
        .unwrap();
        assert!(out.timed_out && !out.readied, "{out:?}");
        assert_eq!(
            fired.load(AtomicOrdering::SeqCst),
            0,
            "an expired forward fired the ready callback"
        );
    }

    /// A child that says READY and exits at once ends its own way: the exit is checked
    /// before delivery, so the callback fires at most once — only if it was delivered
    /// while the child was still alive — and the outcome is never a kill.
    #[test]
    fn an_exited_child_delivers_at_most_one_queued_ready_and_ends_its_own_way() {
        let fired = Arc::new(AtomicUsize::new(0));
        let fired_t = Arc::clone(&fired);
        let out = run_watched(
            sh("seq 1 1 >/dev/null; printf 'READY\\n'"),
            &NullReporter,
            move |line: &str| {
                if line.trim_end() == "READY" {
                    fired_t.fetch_add(1, AtomicOrdering::SeqCst);
                    Some(())
                } else {
                    None
                }
            },
            |_: ()| {},
            Duration::from_secs(3),
            &CancellationToken::new(),
        )
        .unwrap();
        assert!(!out.cancelled && !out.timed_out, "{out:?}");
        assert_eq!(out.status.and_then(|s| s.code()), Some(0), "{out:?}");
        assert!(
            fired.load(AtomicOrdering::SeqCst) <= 1,
            "the callback fired more than once"
        );
    }
}

/// The streaming round's real-child tests (WI-1064, round 1); they need `sh`, a fifo and
/// pids (the plan's Gate for the Windows check).
#[cfg(all(test, unix))]
mod streaming_tests;

/// Windows: the child's Job Object. The helper processes are this test binary started again
/// (no shell needed, so the test runs under wine too); a helper does nothing unless a test
/// started it, so `--ignored` runs stay quick.
#[cfg(all(test, windows))]
mod windows_tests {
    use super::*;
    use std::io::Write;
    use std::process::Stdio;

    use windows_sys::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0};
    use windows_sys::Win32::System::Threading::{
        OpenProcess, TerminateProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE,
    };

    use crate::CancellationToken;

    const HELPER: &str = "APPRAFTER_PROCESS_TEST_HELPER";

    fn helper(name: &str) -> Command {
        let mut c = Command::new(std::env::current_exe().unwrap());
        c.args([
            "--exact",
            &format!("process::windows_tests::{name}"),
            "--ignored",
            "--nocapture",
            "--test-threads=1",
        ])
        .env(HELPER, "1");
        c
    }

    #[test]
    #[ignore = "a helper process of a_timeout_kills_the_grandchildren_too"]
    fn helper_sleeps() {
        if std::env::var_os(HELPER).is_some() {
            std::thread::sleep(Duration::from_secs(60));
        }
    }

    #[test]
    #[ignore = "a helper process of a_timeout_kills_the_grandchildren_too"]
    fn helper_starts_a_sleeper_and_hangs() {
        if std::env::var_os(HELPER).is_none() {
            return;
        }
        let mut sleeper = helper("helper_sleeps")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let mut out = std::io::stdout();
        writeln!(out, "grandchild {}", sleeper.id()).unwrap();
        out.flush().unwrap();
        let _ = sleeper.wait();
    }

    /// Where `helper_records_and_hangs` writes its pid and its sleeper's.
    const PIDS: &str = "APPRAFTER_PROCESS_TEST_PIDS";

    #[test]
    #[ignore = "a helper process of a_tree_dies_with_the_process_that_started_it"]
    fn helper_runs_a_hanging_tree() {
        if std::env::var_os(HELPER).is_none() {
            return;
        }
        let _ = run_bounded(
            helper("helper_records_and_hangs"),
            Duration::from_secs(60),
            &CancellationToken::new(),
        );
    }

    #[test]
    #[ignore = "a helper process of a_tree_dies_with_the_process_that_started_it"]
    fn helper_records_and_hangs() {
        let Some(pids) = std::env::var_os(PIDS) else {
            return;
        };
        let mut sleeper = helper("helper_sleeps")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let partial = std::path::PathBuf::from(&pids).with_extension("partial");
        std::fs::write(&partial, format!("{} {}", std::process::id(), sleeper.id())).unwrap();
        std::fs::rename(&partial, &pids).unwrap();
        let _ = sleeper.wait();
    }

    /// Leaving the sleeper unwaited is the point: it must outlive this helper. Windows keeps no
    /// zombie of it.
    #[test]
    #[ignore = "a helper process of a_child_that_exits_leaves_what_it_started_running"]
    #[allow(clippy::zombie_processes)]
    fn helper_starts_a_sleeper_and_exits() {
        if std::env::var_os(HELPER).is_none() {
            return;
        }
        let sleeper = helper("helper_sleeps")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let mut out = std::io::stdout();
        writeln!(out, "grandchild {}", sleeper.id()).unwrap();
        out.flush().unwrap();
    }

    /// Wait at most `bound` for process `pid` to end; `None` when it has no process to wait on
    /// (gone, its pid released). A process still running at the bound is left running.
    fn ended_within(pid: u32, bound: Duration) -> Option<bool> {
        // SAFETY: a handle opened, waited on and closed here.
        unsafe {
            let process = OpenProcess(PROCESS_SYNCHRONIZE | PROCESS_TERMINATE, 0, pid);
            if process.is_null() {
                return None;
            }
            let ended = WaitForSingleObject(process, bound.as_millis() as u32) == WAIT_OBJECT_0;
            CloseHandle(process);
            Some(ended)
        }
    }

    fn terminate(pid: u32) {
        // SAFETY: a handle opened, used and closed here, on a helper this test started.
        unsafe {
            let process = OpenProcess(PROCESS_TERMINATE, 0, pid);
            if !process.is_null() {
                TerminateProcess(process, 1);
                CloseHandle(process);
            }
        }
    }

    /// Review findings 1 and 6: a process that ends without unwinding — Windows ending it once
    /// its console-close handler returns, End task, a crash — takes the trees it was running
    /// with it (KILL_ON_JOB_CLOSE: its handle to each job closes as it dies). Without that, a
    /// probe and everything it started outlived doctor.
    #[test]
    fn a_tree_dies_with_the_process_that_started_it() {
        let dir = tempfile::tempdir().unwrap();
        let pids = dir.path().join("pids");
        let mut runner = helper("helper_runs_a_hanging_tree")
            .env(PIDS, &pids)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let until = Instant::now() + Duration::from_secs(30);
        let (child, grandchild) = loop {
            if let Ok(text) = std::fs::read_to_string(&pids) {
                let mut it = text.split_whitespace().map(|p| p.parse::<u32>().unwrap());
                break (it.next().unwrap(), it.next().unwrap());
            }
            assert!(Instant::now() < until, "the tree never started");
            std::thread::sleep(Duration::from_millis(20));
        };
        // Ended as Windows ends a process: nothing in it runs again, no destructor included.
        runner.kill().unwrap();
        let _ = runner.wait();
        let child_ended = ended_within(child, Duration::from_secs(5)) != Some(false);
        let grandchild_ended = ended_within(grandchild, Duration::from_secs(5)) != Some(false);
        terminate(child); // do not leave them running
        terminate(grandchild);
        assert!(
            child_ended && grandchild_ended,
            "outlived the process that started them: child {child} ended {child_ended}, \
             grandchild {grandchild} ended {grandchild_ended}"
        );
    }

    /// What the module docs promise and the kill-on-close must not break: a child that exits on
    /// its own leaves what it started running, after its job's handle is gone too.
    #[test]
    fn a_child_that_exits_leaves_what_it_started_running() {
        let out = run_bounded(
            helper("helper_starts_a_sleeper_and_exits"),
            Duration::from_secs(30),
            &CancellationToken::new(),
        )
        .unwrap();
        assert!(out.status.is_some_and(|s| s.success()), "{out:?}");
        let text = String::from_utf8_lossy(&out.stdout);
        let pid: u32 = text
            .split_once("grandchild ")
            .and_then(|(_, rest)| rest.split_whitespace().next())
            .unwrap_or_else(|| panic!("no grandchild pid in {text:?}"))
            .parse()
            .unwrap();
        let ended = ended_within(pid, Duration::from_millis(1000));
        terminate(pid); // do not leave it running
        assert_eq!(
            ended,
            Some(false),
            "the grandchild {pid} died with its parent's job"
        );
    }

    /// The timeout terminates the job: the grandchild the child started dies with it.
    #[test]
    fn a_timeout_kills_the_grandchildren_too() {
        let out = run_bounded(
            helper("helper_starts_a_sleeper_and_hangs"),
            Duration::from_secs(5),
            &CancellationToken::new(),
        )
        .unwrap();
        assert!(out.timed_out && out.status.is_none());
        let text = String::from_utf8_lossy(&out.stdout);
        // libtest prints the test's name on the same line, before the helper's own output.
        let pid: u32 = text
            .split_once("grandchild ")
            .and_then(|(_, rest)| rest.split_whitespace().next())
            .unwrap_or_else(|| panic!("no grandchild pid in {text:?}"))
            .parse()
            .unwrap();
        // SAFETY: a handle to the grandchild, waited on and closed here.
        let gone = unsafe {
            let process = OpenProcess(PROCESS_SYNCHRONIZE | PROCESS_TERMINATE, 0, pid);
            if process.is_null() {
                true // already gone, its pid released
            } else {
                let gone = WaitForSingleObject(process, 3000) == WAIT_OBJECT_0;
                if !gone {
                    TerminateProcess(process, 1); // do not leave it running
                }
                CloseHandle(process);
                gone
            }
        };
        assert!(gone, "grandchild {pid} outlived the timeout");
    }
}

/// The owner tests; `pub(crate)` so `runtime.rs`'s tests can name [`NO_SUCH_PID`] (a private
/// module's items are not reachable from a sibling, whatever their own visibility: E0603).
#[cfg(test)]
pub(crate) mod owner_tests {
    use super::{alive, started};

    /// A pid far above every OS's limit (Linux 2^22, macOS 99 999), and a multiple of 4 as
    /// Windows pids are: no process has it.
    pub(crate) const NO_SUCH_PID: u32 = 0x3FFF_FFF0;

    /// D.4a T44, T51: a living process has one start, the same at every reading, never 0.
    #[test]
    fn this_process_is_alive_and_has_one_start() {
        let me = std::process::id();
        assert_eq!(alive(me), Some(true));
        let first = started(me).expect("Linux, macOS and Windows say when a process started");
        assert_ne!(first.raw(), 0, "Linux: clock ticks after boot; never 0");
        assert_eq!(started(me), Some(first));
    }

    #[test]
    fn a_pid_no_process_has_is_dead() {
        assert_eq!(alive(NO_SUCH_PID), Some(false));
        assert_eq!(started(NO_SUCH_PID), None);
    }

    /// `kill(0, 0)` and a negative pid would ask about whole process groups: never asked.
    #[cfg(unix)]
    #[test]
    fn pid_zero_is_never_asked_about() {
        assert_eq!(alive(0), None);
    }
}
