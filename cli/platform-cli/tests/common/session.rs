// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! A person's terminal for the window tests (D.4a T48–T59, T61): a session of its own whose
//! controlling terminal is a pseudo-terminal the test reads and types into
//! (`Spawn::in_session`), running the real `apprafter` as a person would. Moved from
//! `lock_window_test.rs` in D.4b-e1b, unchanged but for `pub`, so the slot leaves' G-FRESH runs
//! in the same harness (GOTCHA-208, GOTCHA-221, GOTCHA-259 are its own). Unix.

use std::io::{BufRead, BufReader, Read, Write};
use std::process::{Child, Stdio};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

use super::spawn::{open_pty, Spawn};

/// How long a session may take to show what a test waits for: a hang guard, never a timing.
pub const LIMIT: Duration = Duration::from_secs(30);

/// A session the test drives as a person at a terminal: `/bin/sh -c <script>` leads it, with a
/// pseudo-terminal as its controlling terminal, stdin and stderr; the script's stdout is
/// read line by line (`step: <name> <exit>` marks each command's end).
pub struct Terminal {
    pub child: Child,
    keys: std::fs::File,
    screen: Arc<Mutex<String>>,
    /// Reads the terminal into `screen` until it closes.
    reader: std::thread::JoinHandle<()>,
    out: mpsc::Receiver<String>,
    stdout: Vec<String>,
}

impl Terminal {
    pub fn start(sp: &Spawn, script: &str) -> Terminal {
        Terminal::start_reading_late(sp, script, Duration::ZERO)
    }

    /// [`Terminal::start`] with the terminal's reader starting `late`: the harness's own test
    /// puts it behind a session that has already ended.
    pub fn start_reading_late(sp: &Spawn, script: &str, late: Duration) -> Terminal {
        let (master, slave) = open_pty();
        let mut c = sp.in_session(script, Some(slave));
        c.stdout(Stdio::piped());
        let mut child = c.spawn().expect("start the session");
        drop(c);
        let keys = std::fs::File::from(master);
        let mut from = keys.try_clone().unwrap();
        let screen = Arc::new(Mutex::new(String::new()));
        let shown = screen.clone();
        let reader = std::thread::spawn(move || {
            std::thread::sleep(late);
            let mut buf = [0u8; 4096];
            // EIO once no process has the terminal open any more: the session is over.
            while let Ok(n @ 1..) = from.read(&mut buf) {
                shown
                    .lock()
                    .unwrap()
                    .push_str(&String::from_utf8_lossy(&buf[..n]));
            }
        });
        let lines = BufReader::new(child.stdout.take().unwrap());
        let (tx, out) = mpsc::channel();
        std::thread::spawn(move || {
            for line in lines.lines().map_while(Result::ok) {
                if tx.send(line).is_err() {
                    break;
                }
            }
        });
        Terminal {
            child,
            keys,
            screen,
            reader,
            out,
            stdout: Vec::new(),
        }
    }

    pub fn screen(&self) -> String {
        self.screen.lock().unwrap().clone()
    }

    /// Wait until the terminal has shown `text` at least `n` times.
    pub fn shows(&self, text: &str, n: usize) {
        let until = Instant::now() + LIMIT;
        while Instant::now() < until {
            if self.screen().matches(text).count() >= n {
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!(
            "the terminal did not show {text:?} ×{n} within 30 s:\n{}",
            self.screen()
        );
    }

    /// Type a line, as a person does.
    pub fn type_line(&mut self, line: &str) {
        self.keys.write_all(format!("{line}\n").as_bytes()).unwrap();
    }

    /// The next `step:` line of the script — `<name> <exit code>` — keeping every line before it.
    pub fn step(&mut self) -> String {
        loop {
            let line = self.out.recv_timeout(LIMIT).unwrap_or_else(|_| {
                panic!(
                    "no step within 30 s; the terminal shows:\n{}",
                    self.screen()
                )
            });
            self.stdout.push(line.clone());
            if let Some(step) = line.strip_prefix("step: ") {
                return step.to_string();
            }
        }
    }

    pub fn stdout(&self) -> String {
        self.stdout.join("\n")
    }

    /// Wait for the shell's end, then for the reader to read the terminal until it closes (no
    /// process has it open any more): what the session wrote last can still be unread when the
    /// shell is reaped (GOTCHA-259). What the terminal showed.
    pub fn finish(self) -> String {
        let Terminal {
            mut child,
            screen,
            reader,
            ..
        } = self;
        child.wait().unwrap();
        let until = Instant::now() + LIMIT;
        while !reader.is_finished() {
            assert!(
                Instant::now() < until,
                "the terminal did not close within 30 s of the session's end:\n{}",
                screen.lock().unwrap()
            );
            std::thread::sleep(Duration::from_millis(20));
        }
        reader.join().expect("the terminal's reader");
        Arc::try_unwrap(screen)
            .expect("the reader has let go of the screen")
            .into_inner()
            .unwrap()
    }
}
