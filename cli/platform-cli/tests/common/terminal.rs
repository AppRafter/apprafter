// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! A conversation with `apprafter` at a pseudo-terminal that is its controlling terminal (D.4a
//! d; GOTCHA-179, GOTCHA-180). The child's stdin and stderr are the pty's slave, made its
//! controlling terminal by the spawn point ([`Spawn::std_at_terminal`]); stdout is a pipe. Each
//! step waits for the text the terminal must show before it types — a key typed earlier would
//! meet the terminal before the prompt made it raw — and the end reads back, through the
//! master, whether the terminal was put back (ECHO and ICANON set). Unix only. One
//! conversation may also hold the floor for a peer ([`converse_rendezvous`]): once a matched
//! prompt has been shown, a caller's callback runs while this conversation waits at it, the
//! way WI-1025's overtaken finisher meets the finisher that beats it. A window journey instead
//! runs a whole session of its own ([`converse_in_session`]): the session command's shell leads
//! the controlling terminal, so every command in the script shares its unlock window. Standard
//! output stays on a separate pipe unless the script explicitly redirects it.

use std::io::{Read, Write};
use std::os::fd::AsRawFd;
use std::process::{Command, ExitStatus, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use super::spawn::{open_pty, Spawn};

/// How long one step may wait: a plain build derives release keys (seconds per `lock on`).
pub const STEP_TIMEOUT: Duration = Duration::from_secs(120);

/// One step of a conversation.
pub enum Step {
    /// Wait until the terminal shows this text, after everything an earlier step matched.
    Expect(&'static str),
    /// Type these bytes.
    Type(Vec<u8>),
    /// Type what this makes of everything the terminal showed so far (a recovery key).
    TypeFrom(fn(&str) -> Vec<u8>),
    /// Send this signal to the child.
    Signal(libc::c_int),
}

/// `text`, then Enter.
pub fn line(text: &str) -> Step {
    Step::Type(format!("{text}\r").into_bytes())
}

/// How a conversation ended.
pub struct Ended {
    pub status: ExitStatus,
    pub stdout: String,
    /// Everything the terminal showed: the child's stderr and its prompts.
    pub terminal: String,
    /// ECHO and ICANON are set on the terminal again once the child ended.
    pub restored: bool,
}

fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

pub fn converse(sp: &Spawn, args: &[&str], steps: &[Step]) -> Ended {
    converse_with(sp, args, steps, |_| {})
}

/// [`converse`] with `wire` given the command before it starts (e.g. stderr to null).
pub fn converse_with(
    sp: &Spawn,
    args: &[&str],
    steps: &[Step],
    wire: impl FnOnce(&mut Command),
) -> Ended {
    converse_on(sp, Run::Args(args), steps, false, false, wire, None)
}

/// [`converse`] with stdout at the terminal too, as a shell runs a command: what asks only
/// where stdin and stdout are both terminals — the `target add` and `repo creds add` wizards —
/// asks here (WI-478). `Ended::stdout` is then empty: everything shows in `terminal`.
pub fn converse_at_terminal(sp: &Spawn, args: &[&str], steps: &[Step]) -> Ended {
    converse_on(sp, Run::Args(args), steps, true, false, |_| {}, None)
}

/// [`converse`] with everything the terminal shows held back from the steps until the
/// conversation has seen the child exit — the reader still reads the terminal as it goes, so a
/// child is never held by a terminal nobody reads (macOS). The harness's own test (GOTCHA-379):
/// the order the race leaves, the child reaped before its last output reached the steps, made
/// certain.
pub fn converse_holding_output(sp: &Spawn, args: &[&str], steps: &[Step]) -> Ended {
    converse_on(sp, Run::Args(args), steps, false, true, |_| {}, None)
}

/// [`converse`] that runs `at` once, the moment an [`Step::Expect`] of `steps` has matched
/// `at_prompt` — the after-match rendezvous two racing conversations need (WI-1025): this
/// conversation sits at that prompt while `at` drives its peer to the peer's own exit over
/// another PTY of the same [`Spawn`], then goes on answering. Bounded like every step: `at`
/// runs at most once per conversation, inside this conversation's own [`STEP_TIMEOUT`] bounds —
/// no clock of its own, no host probe, no sleep.
pub fn converse_rendezvous(
    sp: &Spawn,
    args: &[&str],
    steps: &[Step],
    at_prompt: &str,
    at: &mut dyn FnMut(),
) -> Ended {
    converse_on(
        sp,
        Run::Args(args),
        steps,
        false,
        false,
        |_| {},
        Some((at_prompt, at)),
    )
}

/// [`converse`] over a session of its own ([`Spawn::in_session`], test-only): the script's
/// `/bin/sh` leads that session at the pseudo-terminal, with stdout on a separate pipe, and
/// every command of the script is a member of the session — the one way a journey of several
/// commands shares this terminal's unlock window (D.4a T52, T48; WI-1030's six cells). The
/// bounded engine is [`converse_on`]'s, unchanged: one reader, one writer, every step under
/// [`STEP_TIMEOUT`], the session killed at the deadline — only the command differs.
pub fn converse_in_session(sp: &Spawn, script: &str, steps: &[Step]) -> Ended {
    converse_on(sp, Run::Session(script), steps, false, false, |_| {}, None)
}

/// What a conversation runs: one command by name, or a whole session script
/// ([`Spawn::in_session`]).
enum Run<'a> {
    Args(&'a [&'a str]),
    Session(&'a str),
}

/// Fires the conversation's rendezvous when the just-matched `want` is its prompt — once per
/// conversation, so a repeated match cannot re-run the peer.
fn fire_rendezvous(want: &str, rendezvous: Option<&mut (&str, &mut dyn FnMut())>, met: &mut bool) {
    if let Some((at_prompt, run)) = rendezvous {
        if !*met && want == *at_prompt {
            *met = true;
            run();
        }
    }
}

/// The conversation: stdin and stderr at the pty, and stdout too when `stdout_at_terminal`,
/// else a pipe read on its own thread. `hold_until_exit`: [`converse_holding_output`];
/// `rendezvous`: [`converse_rendezvous`]; `run`: one command or a session script
/// ([`converse_in_session`]).
fn converse_on(
    sp: &Spawn,
    run: Run<'_>,
    steps: &[Step],
    stdout_at_terminal: bool,
    hold_until_exit: bool,
    wire: impl FnOnce(&mut Command),
    mut rendezvous: Option<(&str, &mut dyn FnMut())>,
) -> Ended {
    let (master, slave) = open_pty();
    let out = stdout_at_terminal.then(|| slave.try_clone().expect("dup the slave"));
    let session = matches!(run, Run::Session(_));
    let mut cmd = match run {
        Run::Args(args) => sp.std_at_terminal(args, slave),
        Run::Session(script) => sp.in_session(script, Some(slave)),
    };
    match out {
        Some(slave) => cmd.stdout(Stdio::from(slave)),
        None => cmd.stdout(Stdio::piped()),
    };
    wire(&mut cmd);
    let mut child = cmd.spawn().expect("spawn apprafter");
    // The command holds the slave until it drops: the terminal must close with the child.
    drop(cmd);
    let out_reader = child.stdout.take().map(|mut stdout| {
        std::thread::spawn(move || {
            let mut out = String::new();
            let _ = stdout.read_to_string(&mut out);
            out
        })
    });
    let mut writer = std::fs::File::from(master.try_clone().expect("dup the master"));
    let mut reader = std::fs::File::from(master);
    let seen = Arc::new(Mutex::new(Vec::<u8>::new()));
    let sink = Arc::clone(&seen);
    let (closed, drained) = std::sync::mpsc::channel::<()>();
    let (exit_seen, exit_known) = std::sync::mpsc::channel::<()>();
    // Until the child's side closes (EIO on Linux, EOF elsewhere).
    std::thread::spawn(move || {
        let mut held = Vec::new();
        let mut buf = [0u8; 4096];
        while let Ok(n) = reader.read(&mut buf) {
            if n == 0 {
                break;
            }
            if hold_until_exit {
                held.extend_from_slice(&buf[..n]);
            } else {
                sink.lock().unwrap().extend_from_slice(&buf[..n]);
            }
        }
        if hold_until_exit {
            let _ = exit_known.recv();
            sink.lock().unwrap().extend_from_slice(&held);
        }
        let _ = closed.send(());
    });
    // The child's exit, once reaped; the held-back reader is told.
    let exited = |child: &mut std::process::Child| {
        let status = child.try_wait().expect("try_wait")?;
        let _ = exit_seen.send(());
        Some(status)
    };
    let text =
        |seen: &Arc<Mutex<Vec<u8>>>| String::from_utf8_lossy(&seen.lock().unwrap()).into_owned();
    let diagnostic = || {
        if session {
            "[private terminal]".to_owned()
        } else {
            text(&seen)
        }
    };
    let timeout = if session {
        Duration::from_secs(45)
    } else {
        STEP_TIMEOUT
    };
    let stop = |child: &mut std::process::Child| {
        if session {
            // SAFETY: in_session created a new session led by this still-unreaped child.
            unsafe { libc::killpg(child.id() as libc::pid_t, libc::SIGKILL) };
        }
        let _ = child.kill();
        let _ = child.wait();
    };
    // Where `want` shows after the first `matched` bytes, from that offset.
    let shown_at = |matched: usize, want: &str| {
        let shown = seen.lock().unwrap();
        shown
            .get(matched..)
            .and_then(|rest| find(rest, want.as_bytes()))
    };
    // `drained` delivers once: whether a step has had it, so the end waits only when none did.
    let mut terminal_closed = false;
    let mut matched = 0usize;
    // The rendezvous runs at most once, where its prompt matched (WI-1025).
    let mut met_rendezvous = false;
    for step in steps {
        match step {
            Step::Expect(want) => {
                let deadline = Instant::now() + timeout;
                loop {
                    if let Some(at) = shown_at(matched, want) {
                        matched += at + want.len();
                        fire_rendezvous(want, rendezvous.as_mut(), &mut met_rendezvous);
                        break;
                    }
                    if let Some(status) = exited(&mut child) {
                        // Reaped is not read: the child's last output can still be in the
                        // terminal, or in the reader's hands. Read the terminal to its close,
                        // then look once more (GOTCHA-379).
                        if !terminal_closed {
                            drained.recv_timeout(Duration::from_secs(10)).unwrap_or_else(|_| {
                                panic!(
                                    "the terminal did not close within 10 s after exit ({status}) waiting for {want:?}:\n{}",
                                    diagnostic()
                                )
                            });
                            terminal_closed = true;
                        }
                        if let Some(at) = shown_at(matched, want) {
                            matched += at + want.len();
                            fire_rendezvous(want, rendezvous.as_mut(), &mut met_rendezvous);
                            break;
                        }
                        panic!("exited {status} before showing {want:?}:\n{}", diagnostic());
                    }
                    if Instant::now() >= deadline {
                        stop(&mut child);
                        panic!("{want:?} not shown within {timeout:?}:\n{}", diagnostic());
                    }
                    std::thread::sleep(Duration::from_millis(20));
                }
            }
            Step::Type(bytes) => writer.write_all(bytes).expect("type"),
            Step::TypeFrom(make) => writer.write_all(&make(&text(&seen))).expect("type"),
            Step::Signal(sig) => {
                // SAFETY: a signal to our own child, by its pid.
                let sent = unsafe { libc::kill(child.id() as libc::pid_t, *sig) };
                assert_eq!(sent, 0, "kill: {}", std::io::Error::last_os_error());
            }
        }
    }
    let deadline = Instant::now() + timeout;
    let status = loop {
        if let Some(status) = exited(&mut child) {
            break status;
        }
        if Instant::now() >= deadline {
            stop(&mut child);
            panic!("no exit within {timeout:?}:\n{}", diagnostic());
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    let restored = {
        let mut t = std::mem::MaybeUninit::<libc::termios>::uninit();
        // Through the master, which reads the slave's termios on Linux and macOS alike. Not
        // through a handle on the slave: the child led the terminal's session, and on macOS a
        // session leader's exit revokes every handle on its controlling terminal, so a read
        // there fails once the child has ended, put back or not.
        // SAFETY: tcgetattr fills `t` when it returns 0; `writer` is our handle on the master.
        let read = unsafe { libc::tcgetattr(writer.as_raw_fd(), t.as_mut_ptr()) } == 0;
        // SAFETY: filled when `read` is true.
        read && {
            let flags = unsafe { t.assume_init() }.c_lflag;
            flags & (libc::ECHO | libc::ICANON) == (libc::ECHO | libc::ICANON)
        }
    };
    let stdout = out_reader
        .map(|r| r.join().expect("stdout reader"))
        .unwrap_or_default();
    if !terminal_closed {
        drained
            .recv_timeout(Duration::from_secs(10))
            .unwrap_or_else(|_| {
                panic!(
                    "the terminal did not close within 10 s after exit ({status}):\n{}",
                    diagnostic()
                )
            });
    }
    Ended {
        status,
        stdout,
        terminal: text(&seen),
        restored,
    }
}

/// The recovery key `lock on` showed, as a person types it back: its two lines, a space between.
pub fn shown_recovery_key(terminal: &str) -> String {
    let mut lines = terminal
        .lines()
        .map(str::trim)
        .skip_while(|l| !l.starts_with("APPRAFTER-RECOVERY-KEY-1"));
    let first = lines.next().expect("a recovery key was shown");
    let second = lines.find(|l| !l.is_empty()).expect("its second line");
    format!("{first} {second}")
}
