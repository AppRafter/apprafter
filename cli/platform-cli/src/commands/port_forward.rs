// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! Shared kubectl port-forward + browser-open helpers.
//!
//! Two callers consume this module:
//!
//!   * `commands::open::argocd` — `apprafter open argocd`
//!     (well-known target svc/argocd-server in `argocd`
//!     namespace).
//!   * `commands::app_open::open` — `apprafter app open <name>`
//!     (dynamic target resolved from the Application CR's
//!     destination namespace and child Service).
//!
//! Walk-fix #1 post-B.1.79 is baked into `wait_ready`:
//! kubectl is a Go binary, and Go's default SIGPIPE handler
//! terminates the process on the next write to a closed
//! stdout pipe. The drainer threads must outlive
//! `wait_ready`'s return and keep reading until the child
//! exits naturally — closing the read end too early kills
//! the port-forward.
//!
//! All helpers are blocking; the caller's main thread is
//! expected to `child.wait()` after `wait_ready` returns,
//! tearing down on Ctrl+C through the process group.

use std::ffi::OsStr;
use std::io::{BufRead, BufReader, Read};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::{mpsc, Arc, Mutex};
use std::thread;
use std::time::Duration;

use cli_core::kubectl_cache::process_env;
use cli_core::{CliError, Result};

/// Cap on captured stderr lines in `spawn_capturing_drainer`.
/// kubectl typically emits 1–3 stderr lines on the failure
/// paths we care about (no Endpoints, unauthorized,
/// unreachable kubeconfig); a small buffer keeps memory
/// bounded for long-running success paths where stderr might
/// stream forever.
const STDERR_CAPTURE_LIMIT: usize = 20;

/// Brief wait after `rx.recv()` resolves Err — gives the
/// stderr drainer thread time to push its last line into the
/// shared buffer before we read it. kubectl is already
/// exiting when we get the Err, the drainer is just finishing
/// its read syscall. 100ms is plenty in practice.
const STDERR_FLUSH_GRACE_MS: u64 = 100;

/// The exact `kubectl port-forward` command [`spawn_kubectl_port_forward`] spawns: the
/// shared no-cache factory (ADR 0072) stamps the retained marker first — a preparation
/// failure builds no command and nothing is spawned — then the site's arguments, its
/// `KUBECONFIG` environment and its piped streams are configured on the same command.
/// `chosen_exe` is the site's literal `kubectl` in production; the private no-cache access
/// harness (WI-862) passes an owned absolute fake so the spawn path and the returned child's
/// lifetime are proven against a real child with no `PATH` change.
pub(crate) fn kubectl_port_forward_command(
    chosen_exe: &OsStr,
    target: &str,
    namespace: &str,
    local_port: u16,
    remote_port: u16,
    kubeconfig_path: &Path,
) -> Result<Command> {
    let mut command = process_env::command(chosen_exe)
        .map_err(|e| CliError::Other(format!("prepare kubectl no-cache marker: {e}")))?;
    command
        .arg("port-forward")
        .arg(target)
        .arg("-n")
        .arg(namespace)
        .arg(format!("{local_port}:{remote_port}"))
        .env("KUBECONFIG", kubeconfig_path)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    Ok(command)
}

/// Spawn `kubectl port-forward <target> -n <namespace>
/// <local>:<remote>` with piped stdout/stderr (the drainer
/// threads in `wait_ready` consume both).
///
/// `target` is the kubectl resource selector verbatim — e.g.
/// `"svc/argocd-server"`, `"svc/landing-web"`,
/// `"deployment/foo"`. The caller composes the right shape;
/// this helper just shells out.
pub fn spawn_kubectl_port_forward(
    target: &str,
    namespace: &str,
    local_port: u16,
    remote_port: u16,
    kubeconfig_path: &Path,
) -> Result<Child> {
    kubectl_port_forward_command(
        OsStr::new("kubectl"),
        target,
        namespace,
        local_port,
        remote_port,
        kubeconfig_path,
    )?
    .spawn()
    .map_err(|e| CliError::Other(format!("spawn kubectl port-forward: {e}")))
}

/// Wait for kubectl's `Forwarding from …` ready banner on
/// stdout AND keep both pipes drained for the lifetime of
/// the child.
///
/// **Walk-fix #1 post-B.1.79.** The first implementation
/// closed stdout the moment it saw the ready line (BufReader
/// dropped + ChildStdout dropped + read-end of the pipe
/// closed). kubectl is a Go binary; Go's default SIGPIPE
/// handler terminates the process on the next write to a
/// closed stdout pipe, so kubectl exited within milliseconds
/// — well before the operator could use the forward.
///
/// Fix: spawn one drainer thread per pipe. The stdout drainer
/// signals readiness through a one-shot channel when it sees
/// the banner and continues reading until EOF, throwing the
/// bytes away. The stderr drainer just reads and discards.
/// Both threads outlive this function's return; they exit
/// naturally when the child closes its pipes on shutdown.
pub fn wait_ready(child: &mut Child) -> Result<()> {
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| CliError::Other("kubectl port-forward has no stdout".into()))?;
    let stderr = child
        .stderr
        .take()
        .ok_or_else(|| CliError::Other("kubectl port-forward has no stderr".into()))?;

    let rx = spawn_ready_drainer(stdout);
    let stderr_buf = spawn_capturing_drainer(stderr);

    match rx.recv() {
        Ok(()) => Ok(()),
        Err(_) => {
            thread::sleep(Duration::from_millis(STDERR_FLUSH_GRACE_MS));
            Err(format_early_exit_error(&stderr_buf))
        }
    }
}

/// Pure helper — render the "kubectl exited early" error
/// message, attaching captured stderr lines when available.
/// Walk-fix #2 post-B.1.79b: previous silent drainer
/// swallowed kubectl's diagnostic stderr, leaving operators
/// staring at a generic "exited before binding local port"
/// with no clue why (image pull error? RBAC? no Endpoints?).
fn format_early_exit_error(stderr_buf: &Arc<Mutex<Vec<String>>>) -> CliError {
    let captured = stderr_buf.lock().unwrap();
    if captured.is_empty() {
        CliError::Other(
            "kubectl port-forward exited before binding local port — and \
             kubectl produced no stderr output. This is unusual; kubectl may \
             have been killed by the OS, or the binary is broken. Try \
             `kubectl port-forward svc/<name> -n <ns> 8080:80` manually to see \
             the raw error."
                .into(),
        )
    } else {
        let text = captured.join("\n");
        CliError::Other(format!(
            "kubectl port-forward exited before binding local port. \
             kubectl stderr:\n  {}",
            text.replace('\n', "\n  ")
        ))
    }
}

/// Spawn a thread that reads stdout line-by-line, signals
/// readiness on the first `Forwarding from …` line, then
/// keeps draining silently until EOF.
fn spawn_ready_drainer<R: Read + Send + 'static>(reader: R) -> mpsc::Receiver<()> {
    let (tx, rx) = mpsc::sync_channel::<()>(1);
    thread::spawn(move || {
        let buf = BufReader::new(reader);
        let mut signaled = false;
        for line in buf.lines() {
            let Ok(line) = line else { break };
            if !signaled && line.contains("Forwarding from") {
                let _ = tx.send(());
                signaled = true;
            }
        }
    });
    rx
}

/// Spawn a thread that drains a pipe to EOF AND captures
/// the last `STDERR_CAPTURE_LIMIT` lines in a shared buffer.
/// Walk-fix #2 post-B.1.79b — replaced the silent drainer
/// whose only job was "keep the pipe alive"; we now also
/// remember what was on it, so `wait_ready` can surface
/// kubectl's actual error when the ready banner never lands.
///
/// The buffer is bounded by a ring-eviction rule: when full,
/// the oldest line is dropped on each new push. Practical
/// memory ceiling: `STDERR_CAPTURE_LIMIT × longest-stderr-
/// line ≈ 20 × 256 bytes = 5 KiB`. Effectively zero for a
/// command that spends most of its time blocked on
/// `child.wait()`.
fn spawn_capturing_drainer<R: Read + Send + 'static>(reader: R) -> Arc<Mutex<Vec<String>>> {
    let buf = Arc::new(Mutex::new(Vec::with_capacity(STDERR_CAPTURE_LIMIT)));
    let buf_clone = Arc::clone(&buf);
    thread::spawn(move || {
        let reader = BufReader::new(reader);
        for line in reader.lines() {
            let Ok(line) = line else { break };
            let mut guard = buf_clone.lock().unwrap();
            if guard.len() >= STDERR_CAPTURE_LIMIT {
                guard.remove(0);
            }
            guard.push(line);
        }
    });
    buf
}

/// The program and arguments that open `url` in the default browser on
/// `os` (a [`std::env::consts::OS`] value): `open` on macOS,
/// `rundll32 url.dll,FileProtocolHandler` on Windows, `xdg-open`
/// everywhere else.
///
/// Windows deliberately avoids `cmd /c start <url>`: that hands the URL
/// to cmd's parser, which ends the command at the first `&` of a query
/// string. rundll32 runs no shell, so the URL arrives as one argument.
fn browser_command(url: &str, os: &str) -> (String, Vec<String>) {
    match os {
        "macos" => ("open".to_string(), vec![url.to_string()]),
        "windows" => (
            "rundll32".to_string(),
            vec!["url.dll,FileProtocolHandler".to_string(), url.to_string()],
        ),
        _ => ("xdg-open".to_string(), vec![url.to_string()]),
    }
}

/// Whether `url` is a web URL: `http://` or `https://`, the scheme in any
/// case. Pure.
fn is_web_url(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    lower.starts_with("http://") || lower.starts_with("https://")
}

/// Open `url` in the operator's default browser, through the platform
/// opener [`browser_command`] picks. Failures fall through quietly: the
/// URL is already printed to stdout, so the operator can paste it
/// manually.
///
/// Anything but an `http://` or `https://` URL is refused before an opener
/// is spawned: `rundll32 url.dll,FileProtocolHandler` on Windows (and
/// `open`, `xdg-open` elsewhere) opens a file path or any registered scheme
/// as readily as a web page, and the CLI only ever means a page.
pub fn open_in_browser(url: &str) -> Result<()> {
    if !is_web_url(url) {
        return Err(CliError::Other(format!(
            "refusing to open `{url}` in a browser: only http:// and https:// URLs are opened"
        )));
    }
    let (program, args) = browser_command(url, std::env::consts::OS);
    Command::new(program)
        .args(&args)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| CliError::Other(format!("spawn browser: {e}")))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    fn strings(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn browser_command_uses_each_platforms_opener() {
        let url = "https://localhost:8080/";
        assert_eq!(
            browser_command(url, "macos"),
            ("open".to_string(), strings(&[url]))
        );
        assert_eq!(
            browser_command(url, "linux"),
            ("xdg-open".to_string(), strings(&[url]))
        );
        // Any other Unix keeps the freedesktop opener, as before.
        assert_eq!(
            browser_command(url, "freebsd"),
            ("xdg-open".to_string(), strings(&[url]))
        );
    }

    #[test]
    fn browser_command_on_windows_passes_the_url_as_one_unparsed_argument() {
        // `cmd /c start <url>` hands the URL to cmd's parser, which ends
        // the command at the first `&`, and `start` takes a leading
        // quoted argument for a window title. rundll32 runs no shell: the
        // URL reaches the protocol handler as one argument, byte for byte.
        let url = "https://localhost:8080/?a=1&b=2";
        assert_eq!(
            browser_command(url, "windows"),
            (
                "rundll32".to_string(),
                strings(&["url.dll,FileProtocolHandler", url])
            )
        );
    }

    /// The Windows opener hands its argument to the shell's protocol
    /// handler, which opens a path or any registered scheme as readily as a
    /// web page, so only a web URL is ever passed to an opener — on every
    /// platform, before anything is spawned.
    #[test]
    fn only_an_http_or_https_url_is_opened() {
        for url in [
            "http://localhost:8080",
            "https://localhost:8443/?a=1&b=2",
            "HTTPS://LOCALHOST/",
        ] {
            assert!(is_web_url(url), "{url}");
        }
        for url in [
            "file:///C:/Windows/System32/calc.exe",
            "C:\\Windows\\System32\\calc.exe",
            "javascript:alert(1)",
            "ms-settings:",
            "httpx://localhost",
            "http:/localhost",
            "",
        ] {
            assert!(!is_web_url(url), "{url}");
            let refused = open_in_browser(url).expect_err("refused before any spawn");
            assert!(
                refused.to_string().contains("only http:// and https://"),
                "{refused}"
            );
        }
    }

    #[test]
    fn ready_drainer_signals_on_forwarding_line() {
        let stream = b"Forwarding from 127.0.0.1:8080 -> 443\n".to_vec();
        let rx = spawn_ready_drainer(Cursor::new(stream));
        rx.recv_timeout(Duration::from_secs(1))
            .expect("ready signal must arrive");
    }

    #[test]
    fn ready_drainer_continues_draining_after_signal() {
        // Real kubectl emits stdout after the ready banner
        // (IPv6 binding line, per-connection lines). If we
        // close the pipe right after signaling, kubectl
        // SIGPIPEs and exits. Test asserts the drainer reads
        // ALL bytes — guards against future "close on first
        // match" regressions.
        struct Tracker {
            inner: Cursor<Vec<u8>>,
            consumed: Arc<Mutex<usize>>,
        }
        impl Read for Tracker {
            fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
                let n = self.inner.read(buf)?;
                *self.consumed.lock().unwrap() += n;
                Ok(n)
            }
        }

        let stream = b"Forwarding from 127.0.0.1:8080 -> 443\n\
                       Forwarding from [::1]:8080 -> 443\n\
                       Handling connection for 8080\n"
            .to_vec();
        let total = stream.len();
        let consumed = Arc::new(Mutex::new(0usize));
        let tracker = Tracker {
            inner: Cursor::new(stream),
            consumed: Arc::clone(&consumed),
        };

        let rx = spawn_ready_drainer(tracker);
        rx.recv_timeout(Duration::from_secs(1))
            .expect("ready signal must arrive");

        for _ in 0..100 {
            if *consumed.lock().unwrap() >= total {
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(
            *consumed.lock().unwrap(),
            total,
            "drainer must read ALL bytes (including those after the ready banner) \
             to keep kubectl's stdout pipe alive — otherwise Go SIGPIPE-exits"
        );
    }

    #[test]
    fn ready_drainer_yields_recv_err_when_eof_before_banner() {
        let stream = b"error: unable to forward port because pod is not running\n".to_vec();
        let rx = spawn_ready_drainer(Cursor::new(stream));
        let err = rx.recv_timeout(Duration::from_secs(1));
        assert!(
            err.is_err(),
            "recv must Err when EOF arrives before the ready banner; got Ok"
        );
    }

    #[test]
    fn capturing_drainer_records_all_lines_under_limit() {
        // Three lines, well under STDERR_CAPTURE_LIMIT (20).
        // Buffer must end up with all three in order.
        let stream = b"error: foo\nerror: bar\nerror: baz\n".to_vec();
        let buf = spawn_capturing_drainer(Cursor::new(stream));

        // Wait for the drainer thread to finish reading EOF.
        for _ in 0..100 {
            if buf.lock().unwrap().len() >= 3 {
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
        let captured = buf.lock().unwrap().clone();
        assert_eq!(captured.len(), 3);
        assert_eq!(captured[0], "error: foo");
        assert_eq!(captured[1], "error: bar");
        assert_eq!(captured[2], "error: baz");
    }

    #[test]
    fn capturing_drainer_evicts_oldest_when_over_limit() {
        // Feed STDERR_CAPTURE_LIMIT + 3 lines; buffer keeps
        // the last STDERR_CAPTURE_LIMIT — oldest 3 dropped.
        let mut stream = Vec::new();
        for i in 0..(STDERR_CAPTURE_LIMIT + 3) {
            stream.extend(format!("line {i}\n").bytes());
        }
        let buf = spawn_capturing_drainer(Cursor::new(stream));

        for _ in 0..100 {
            if buf.lock().unwrap().len() >= STDERR_CAPTURE_LIMIT {
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
        // Drainer may briefly hold more than limit during
        // push-then-evict; give it a moment to settle.
        thread::sleep(Duration::from_millis(50));

        let captured = buf.lock().unwrap().clone();
        assert_eq!(
            captured.len(),
            STDERR_CAPTURE_LIMIT,
            "buffer must stay bounded; got {} lines",
            captured.len()
        );
        // Oldest line ("line 0") dropped; newest must be
        // present.
        assert_eq!(captured.first().unwrap(), "line 3");
        assert_eq!(
            captured.last().unwrap(),
            &format!("line {}", STDERR_CAPTURE_LIMIT + 2)
        );
    }

    #[test]
    fn format_early_exit_error_uses_no_output_message_when_buffer_empty() {
        // No stderr captured — operator sees the generic
        // hint pointing to manual port-forward. Walk-fix #2
        // covers the case where the buffer carries content;
        // this test pins the empty path so future refactors
        // don't conflate it.
        let buf = Arc::new(Mutex::new(Vec::<String>::new()));
        let err = format_early_exit_error(&buf);
        let msg = err.to_string();
        assert!(
            msg.contains("no stderr output"),
            "empty-buffer error must say so explicitly; got: {msg}"
        );
        assert!(
            msg.contains("kubectl port-forward svc/"),
            "must hint at manual repro command; got: {msg}"
        );
    }

    #[test]
    fn format_early_exit_error_includes_captured_stderr() {
        // Walk-fix #2 regression guard. The diagnostic must
        // surface kubectl's actual error verbatim — operator
        // shouldn't have to rerun manually to find out why.
        let buf = Arc::new(Mutex::new(vec![
            "error: unable to forward port because pod is not running".to_string(),
            "current status=ContainerCreating".to_string(),
        ]));
        let err = format_early_exit_error(&buf);
        let msg = err.to_string();
        assert!(
            msg.contains("pod is not running"),
            "captured first stderr line must appear in error; got: {msg}"
        );
        assert!(
            msg.contains("ContainerCreating"),
            "captured second stderr line must appear in error; got: {msg}"
        );
        // Indented continuation lines are easier to scan when
        // the error renders in multi-line `miette` format.
        assert!(
            msg.contains("\n  "),
            "multi-line error should indent continuation lines for readability; \
             got: {msg}"
        );
    }
}

/// The no-cache access proof for this module's spawn site (WI-862, ADR 0072): the production
/// builder with the harness's owned absolute fake in the private executable seam — production
/// itself always passes the exact literal `kubectl` — so the real spawn path, the exact argv,
/// the piped streams and the retained marker across the returned child's lifetime are proven
/// against a bounded owned child, with no `PATH` change and no real kubectl.
#[cfg(all(test, unix))]
mod no_cache_access_tests {
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::path::PathBuf;

    use crate::commands::app::no_cache_access_harness::{run, HARNESS_FAKE};

    /// An owned fixture: the child's whole configuration root, a kubeconfig to name, and the
    /// absolute fake the seam runs. The fake is shell BUILTINS alone (no descendant, no
    /// `PATH` dependence): it records its whole argv, then parks on a builtin `read` from
    /// its stdin — the harness's owned pipe — so the proof can observe the child actually
    /// running and release it deterministically by writing a line and closing the pipe.
    fn fixture() -> (tempfile::TempDir, PathBuf, PathBuf) {
        let dir = tempfile::tempdir().expect("owned fixture");
        fs::write(dir.path().join("kubeconfig"), "").expect("owned kubeconfig");
        let argv_out = dir.path().join("port-forward-argv.log");
        let fake = dir.path().join("port-forward-fake");
        fs::write(
            &fake,
            format!(
                "#!/bin/sh\n{{\n  for a in \"$@\"; do printf '%s\\n' \"$a\"; done\n}} > '{}'\n\
                 # Parked on stdin (builtin read); the harness's release line or EOF ends it.\n\
                 while IFS= read -r line; do :; done\n",
                argv_out.display()
            ),
        )
        .expect("the owned fake");
        fs::set_permissions(&fake, fs::Permissions::from_mode(0o755)).expect("executable fake");
        (dir, fake, argv_out)
    }

    #[test]
    fn the_spawn_path_runs_an_owned_child_stamped_with_the_retained_marker() {
        let (dir, fake, argv_out) = fixture();
        let marker = dir.path().join("run").join("kubectl-no-cache");
        let lines = run(
            "port_forward",
            dir.path(),
            &[(HARNESS_FAKE, fake.as_path())],
        );
        // The fake logs its arguments — argv[0] is the fake's own path, implied by exec.
        let expected = vec![
            "argv --cache-dir".to_string(),
            format!("argv {}", marker.display()),
            "argv port-forward".to_string(),
            "argv svc/web".to_string(),
            "argv -n".to_string(),
            "argv web".to_string(),
            "argv 8080:8443".to_string(),
            // The drainer threads' pipes, as before (stdin is the test's control channel).
            "child_piped true".to_string(),
            // Confirmed actually running — `try_wait()` returned Ok(None) while the fake
            // sat parked on the handshake pipe — not inferred from any clock.
            "child_running true".to_string(),
            // The retained marker was no-follow ordinary-empty at that moment, and the
            // same shape again after the child exited: it outlives the child's lifetime.
            "alive_marker true".to_string(),
            "exit 0".to_string(),
            "after_marker true".to_string(),
        ];
        assert_eq!(
            lines, expected,
            "the spawn path against the owned absolute fake"
        );
        assert!(
            crate::commands::app::no_cache_access_harness::empty_ordinary(&marker),
            "the marker stays after the child exited"
        );
        assert!(argv_out.exists());
    }

    /// A directory squats the marker path: the production builder refuses, and —
    /// source-checked, not runtime-executed here — `?` in
    /// [`super::spawn_kubectl_port_forward`] sits before `.spawn()`, so no child exists.
    #[test]
    fn an_unsafe_marker_refuses_the_spawn_before_any_child() {
        let (dir, fake, argv_out) = fixture();
        let squat = dir.path().join("run").join("kubectl-no-cache");
        fs::create_dir_all(&squat).expect("the unsafe squatter");
        let lines = run(
            "port_forward_refused",
            dir.path(),
            &[(HARNESS_FAKE, fake.as_path())],
        );
        assert!(
            lines[0].starts_with("error ") && lines[0].contains("kubectl no-cache marker"),
            "the refusal names the marker: {lines:?}"
        );
        assert_eq!(
            lines[1], "squat_intact true",
            "the unsafe entry is left as it was"
        );
        // The builder refused before any spawn: the fake never ran, so it left no argv
        // file behind.
        assert!(
            !argv_out.exists(),
            "the fake's argv file must be absent when the spawn is refused"
        );
    }
}
