// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! [`SshShells`]: the resolver's `ssh`, one bounded run per remote command, under the client's
//! policy (B68). The CLI's argv is today's exactly — the person's agent and SSH configuration,
//! a first host key recorded in the target's known_hosts. The desktop's reads no configuration
//! file (`-F none`), uses no agent (`IdentityAgent=none`, no `SSH_AUTH_SOCK`), accepts only a
//! host key already recorded and writes none, and keeps no connection — all on the command
//! line, where a test sees it (owner answer O-d3). The desktop's inspection connects with the
//! named target's own key — the private half of the target's configured public key, resolved
//! from facts before any ssh runs, never a scan of the person's keys and never a fallback to
//! another identity (WI-974). Why a run opened no session is read from what ssh said and from
//! the key file (B69).

use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use cli_providers::hetzner_cloud::known_hosts_option;

use super::{RemoteFailure, RemoteShell, RemoteShellFactory, ShellTarget, SshUnread};
use crate::cancel::CancellationToken;
use crate::context::{Context, HostKeyPolicy, SshAgentPolicy};
use crate::error::{CoreError, UiError};
use crate::process::run_bounded;
use crate::ssh::{private_identity_for_configured, PrivateIdentityRefusal};
use crate::tools::ToolId;

/// How long a probe may run past the request timeout: ssh's `ConnectTimeout=5` bounds the
/// connection; this bounds a node that accepts it and never answers.
const PROBE_GRACE: Duration = Duration::from_secs(2);

/// ssh's own exit status when it could not run the command (ssh(1), EXIT STATUS).
const SSH_ERROR_EXIT: i32 = 255;

/// The production [`RemoteShellFactory`]: `ssh` from the context's tool path, with the
/// client's key — the context's for the CLI; for the desktop, the named target's own
/// private half ([`inspection_identity`]) — and policies.
pub struct SshShells<'c> {
    ctx: &'c Context,
}

impl<'c> SshShells<'c> {
    pub fn new(ctx: &'c Context) -> Self {
        SshShells { ctx }
    }
}

impl RemoteShellFactory for SshShells<'_> {
    fn shell<'a>(
        &'a self,
        to: ShellTarget<'a>,
        cancel: &'a CancellationToken,
    ) -> Box<dyn RemoteShell + 'a> {
        // The CLI's own ssh (Inherit) is today's, byte for byte: the context's key. The
        // desktop's inspection (Withhold) connects with the named target's configured
        // pair when the target names one, else the context's default (WI-974).
        let identity = if self.ctx.ssh_agent() == SshAgentPolicy::Withhold {
            inspection_identity(self.ctx, to.configured_key)
        } else {
            Ok(self.ctx.ssh_identity())
        };
        Box::new(SshShell {
            ctx: self.ctx,
            identity,
            to,
            cancel,
        })
    }
}

/// The identity the desktop's inspection offers for `to` (WI-974): the private half of
/// the target's configured public key when the target names one — resolved from the
/// pair's files, never a scan of the person's keys — and the context's own default when
/// it names none. An explicit pair that cannot be resolved safely refuses with its
/// reason before any ssh runs: no fallback to the default or to any other identity, so
/// a key-selection problem is never confused with the node's answer.
fn inspection_identity(ctx: &Context, configured_key: Option<&Path>) -> Result<PathBuf, SshUnread> {
    let Some(pub_path) = configured_key else {
        return Ok(ctx.ssh_identity());
    };
    match private_identity_for_configured(pub_path) {
        Ok(identity) => Ok(identity),
        Err(PrivateIdentityRefusal::PrivateMissing { path }) => Err(SshUnread::KeyMissing {
            path: path.display().to_string(),
        }),
        Err(PrivateIdentityRefusal::PrivateEncrypted { path }) => {
            Err(SshUnread::KeyNeedsPassphrase {
                path: path.display().to_string(),
            })
        }
        Err(why) => Err(SshUnread::Failed {
            exit: None,
            line: Some(why.message()),
        }),
    }
}

/// One node, over ssh. `identity` is the key this shell offers, or — before any ssh
/// runs — why the target's own pair is unusable (WI-974).
struct SshShell<'a> {
    ctx: &'a Context,
    identity: Result<PathBuf, SshUnread>,
    to: ShellTarget<'a>,
    cancel: &'a CancellationToken,
}

impl RemoteShell for SshShell<'_> {
    fn run_remote(&self, command: &str) -> Result<String, RemoteFailure> {
        // An unusable pair is refused before anything is asked of the tool path or the
        // node: every probe loses its session with the same reason (WI-974).
        let identity = match &self.identity {
            Ok(identity) => identity,
            Err(why) => return Err(RemoteFailure::NoSession(why.clone())),
        };
        let base = match self.ctx.tools().command(ToolId::Ssh) {
            Ok(base) => base,
            Err(e) => return Err(tool_missing(&e)),
        };
        let args = SshArgs {
            agent: self.ctx.ssh_agent(),
            host_keys: self.ctx.host_keys(),
            identity,
            known_hosts: self.to.known_hosts,
            host: self.to.host,
            remote: command,
        };
        let deadline = self.ctx.request_timeout() + PROBE_GRACE;
        let out = match run_bounded(ssh_command(base, &args), deadline, self.cancel) {
            Ok(out) => out,
            // A program gone since the resolve is the resolver's typed tool_not_found (spec
            // §3.1); an ssh that is there and did not start is the OS's words.
            Err(e) => {
                if e.kind() == io::ErrorKind::NotFound {
                    if let Err(missing) = self.ctx.tools().resolve(ToolId::Ssh) {
                        return Err(tool_missing(&missing));
                    }
                }
                return Err(RemoteFailure::NoSession(SshUnread::Failed {
                    exit: None,
                    line: Some(e.to_string()),
                }));
            }
        };
        // `run_bounded` returns a cancelled child as killed: this is what makes it a cancel.
        if self.cancel.is_cancelled() {
            return Err(RemoteFailure::Cancelled);
        }
        if out.timed_out {
            return Err(RemoteFailure::NoSession(SshUnread::NoAnswer {
                secs: deadline.as_secs(),
            }));
        }
        let stderr = String::from_utf8_lossy(&out.stderr);
        let code = out.status.and_then(|status| status.code());
        match code {
            Some(0) => Ok(String::from_utf8_lossy(&out.stdout).into_owned()),
            Some(SSH_ERROR_EXIT) | None => Err(RemoteFailure::NoSession(no_session(
                &stderr, identity, code,
            ))),
            Some(_) => Err(RemoteFailure::Exit {
                code,
                line: first_line(&stderr),
            }),
        }
    }
}

fn tool_missing(e: &CoreError) -> RemoteFailure {
    RemoteFailure::NoSession(SshUnread::ToolMissing {
        error: UiError::from(e),
    })
}

/// One ssh run's inputs (B68).
pub(super) struct SshArgs<'a> {
    pub agent: SshAgentPolicy,
    pub host_keys: HostKeyPolicy,
    pub identity: &'a Path,
    pub known_hosts: &'a Path,
    pub host: &'a str,
    pub remote: &'a str,
}

/// `Withhold` (B68): no SSH configuration file — the person's or the system's, so no
/// `IdentityAgent`, `ControlMaster` or `ProxyJump` of theirs — and no agent.
const WITHHOLD_AGENT: [&str; 4] = ["-F", "none", "-o", "IdentityAgent=none"];
/// `KnownOnly` (B68): no host-key update written, no master connection made or used.
const KNOWN_HOSTS_ONLY: [&str; 6] = [
    "-o",
    "UpdateHostKeys=no",
    "-o",
    "ControlMaster=no",
    "-o",
    "ControlPath=none",
];
/// Both clients, today's: no prompt, only the given key, a 5 s connection bound.
const COMMON: [&str; 6] = [
    "-o",
    "BatchMode=yes",
    "-o",
    "IdentitiesOnly=yes",
    "-o",
    "ConnectTimeout=5",
];

/// `cmd` — the resolver's `ssh` — with the client's options, then `root@<host>` and the remote
/// command as one argument, which the node's login shell parses (B68). `Inherit` + `AcceptNew`
/// give the CLI's argv byte for byte; `Withhold` adds [`WITHHOLD_AGENT`] and removes
/// `SSH_AUTH_SOCK` from the child's environment; `KnownOnly` adds [`KNOWN_HOSTS_ONLY`], pins
/// the global host-key database to the target's file too (no system entries), and checks the
/// host key strictly.
pub(super) fn ssh_command(mut cmd: Command, a: &SshArgs<'_>) -> Command {
    if a.agent == SshAgentPolicy::Withhold {
        cmd.args(WITHHOLD_AGENT);
        cmd.env_remove("SSH_AUTH_SOCK");
    }
    if a.host_keys == HostKeyPolicy::KnownOnly {
        cmd.args(KNOWN_HOSTS_ONLY);
        // Only the target's file is trusted: the same quoted path as the user database, so
        // OpenSSH's default global list (`/etc/ssh/ssh_known_hosts`, …) reads nothing.
        let global = known_hosts_option(a.known_hosts).replacen(
            "UserKnownHostsFile=",
            "GlobalKnownHostsFile=",
            1,
        );
        cmd.arg("-o").arg(global);
    }
    let strict = match a.host_keys {
        HostKeyPolicy::AcceptNew => "StrictHostKeyChecking=accept-new",
        HostKeyPolicy::KnownOnly => "StrictHostKeyChecking=yes",
    };
    cmd.arg("-o")
        .arg(strict)
        .arg("-o")
        .arg(known_hosts_option(a.known_hosts))
        .args(COMMON)
        .arg("-i")
        .arg(a.identity)
        .arg(format!("root@{}", a.host))
        .arg(a.remote);
    cmd
}

/// What ssh says when it reached no sshd on the node.
const CONNECTION_FAILURES: [&str; 4] = [
    "ssh: connect to host",
    "Could not resolve hostname",
    "Connection closed by",
    "Connection timed out during banner exchange",
];

/// Why ssh opened no session, from what it said and the key file (B69). The phrases are
/// OpenSSH's own, the same on every system it ships for. `exit` is how it ended.
pub(super) fn no_session(stderr: &str, identity: &Path, exit: Option<i32>) -> SshUnread {
    if stderr.contains("REMOTE HOST IDENTIFICATION HAS CHANGED")
        || stderr.contains("has changed and you have requested strict checking")
    {
        return SshUnread::HostKeyChanged;
    }
    if stderr.contains("host key is known for") {
        return SshUnread::HostUnknown;
    }
    if stderr.contains("Permission denied") {
        return key_refusal(identity);
    }
    let connection = stderr
        .lines()
        .map(str::trim)
        .find(|l| CONNECTION_FAILURES.iter().any(|p| l.contains(p)));
    match connection {
        Some(line) => SshUnread::Unreachable {
            line: line.to_string(),
        },
        None => SshUnread::Failed {
            exit,
            line: first_line(stderr),
        },
    }
}

/// A refused key, read from the key file (B69): absent, encrypted — it needs its passphrase —
/// or a key the node does not take.
fn key_refusal(identity: &Path) -> SshUnread {
    let path = identity.display().to_string();
    match std::fs::symlink_metadata(identity) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => SshUnread::KeyMissing { path },
        _ => match crate::lock::limits::ssh_key_facts(identity) {
            Ok(Some(facts)) if !facts.unencrypted => SshUnread::KeyNeedsPassphrase { path },
            _ => SshUnread::KeyRefused,
        },
    }
}

/// The first non-empty line, trimmed.
fn first_line(text: &str) -> Option<String> {
    text.lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .map(str::to_string)
}

#[cfg(test)]
mod tests {
    use std::ffi::OsStr;

    use super::*;
    // Only the `rig` tests (Unix) name these: unconditional, the Windows cross-clippy and CI
    // leg reads unused imports under `-D warnings` (critic round, finding 3).
    #[cfg(unix)]
    use crate::context::PathSource;
    #[cfg(unix)]
    use crate::target_ref::TargetRef;

    const HOST: &str = "203.0.113.10";

    fn args<'a>(
        agent: SshAgentPolicy,
        host_keys: HostKeyPolicy,
        identity: &'a Path,
        known_hosts: &'a Path,
    ) -> SshArgs<'a> {
        SshArgs {
            agent,
            host_keys,
            identity,
            known_hosts,
            host: HOST,
            remote: "hostname",
        }
    }

    /// The argv of `cmd` after the program.
    fn argv(cmd: &Command) -> Vec<String> {
        cmd.get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect()
    }

    /// What `cmd` does to `SSH_AUTH_SOCK`: `None` untouched, `Some(None)` removed.
    fn agent_env(cmd: &Command) -> Option<Option<String>> {
        cmd.get_envs()
            .find(|(k, _)| *k == OsStr::new("SSH_AUTH_SOCK"))
            .map(|(_, v)| v.map(|v| v.to_string_lossy().into_owned()))
    }

    /// A base command whose environment holds an agent socket, so a removal is observable.
    fn base() -> Command {
        let mut cmd = Command::new("ssh");
        cmd.env("SSH_AUTH_SOCK", "/tmp/agent.sock");
        cmd
    }

    /// B68: the CLI's argv is today's, byte for byte (a2's `node::status_swap_active` golden logs
    /// the same through the fake ssh), and the agent's socket passes through untouched.
    #[test]
    fn the_clis_argv_is_todays_and_keeps_the_agent() {
        let (id, kh) = (
            Path::new("/h/.ssh/id_ed25519"),
            Path::new("/s/state/prod/.apprafter/known_hosts"),
        );
        let cmd = ssh_command(
            base(),
            &args(SshAgentPolicy::Inherit, HostKeyPolicy::AcceptNew, id, kh),
        );
        assert_eq!(
            argv(&cmd),
            [
                "-o",
                "StrictHostKeyChecking=accept-new",
                "-o",
                "UserKnownHostsFile=/s/state/prod/.apprafter/known_hosts",
                "-o",
                "BatchMode=yes",
                "-o",
                "IdentitiesOnly=yes",
                "-o",
                "ConnectTimeout=5",
                "-i",
                "/h/.ssh/id_ed25519",
                "root@203.0.113.10",
                "hostname",
            ]
        );
        assert_eq!(agent_env(&cmd), Some(Some("/tmp/agent.sock".to_string())));
    }

    /// B68, O-d3: the desktop's argv reads no SSH configuration, uses no agent, accepts only a
    /// recorded host key, writes none and keeps no connection; `SSH_AUTH_SOCK` is removed from
    /// the child's environment.
    #[test]
    fn the_desktops_argv_withholds_the_agent_and_writes_no_host_key() {
        let (id, kh) = (
            Path::new("/h/.ssh/id_ed25519"),
            Path::new("/s/state/prod/.apprafter/known_hosts"),
        );
        let cmd = ssh_command(
            base(),
            &args(SshAgentPolicy::Withhold, HostKeyPolicy::KnownOnly, id, kh),
        );
        assert_eq!(
            argv(&cmd),
            [
                "-F",
                "none",
                "-o",
                "IdentityAgent=none",
                "-o",
                "UpdateHostKeys=no",
                "-o",
                "ControlMaster=no",
                "-o",
                "ControlPath=none",
                "-o",
                "GlobalKnownHostsFile=/s/state/prod/.apprafter/known_hosts",
                "-o",
                "StrictHostKeyChecking=yes",
                "-o",
                "UserKnownHostsFile=/s/state/prod/.apprafter/known_hosts",
                "-o",
                "BatchMode=yes",
                "-o",
                "IdentitiesOnly=yes",
                "-o",
                "ConnectTimeout=5",
                "-i",
                "/h/.ssh/id_ed25519",
                "root@203.0.113.10",
                "hostname",
            ]
        );
        assert_eq!(agent_env(&cmd), Some(None), "SSH_AUTH_SOCK is removed");
    }

    /// F1: a store path with a space is one quoted value, for both clients — the user database,
    /// and under KnownOnly the global database pinned to the same target file.
    #[test]
    fn a_known_hosts_path_with_a_space_stays_one_value() {
        let kh = Path::new(
            "/Users/me/Library/Application Support/apprafter/state/prod/.apprafter/known_hosts",
        );
        for (agent, keys) in [
            (SshAgentPolicy::Inherit, HostKeyPolicy::AcceptNew),
            (SshAgentPolicy::Withhold, HostKeyPolicy::KnownOnly),
        ] {
            let got = argv(&ssh_command(
                base(),
                &args(agent, keys, Path::new("/k"), kh),
            ));
            let want = format!("UserKnownHostsFile=\"{}\"", kh.display());
            assert!(got.contains(&want), "{got:?}");
            if keys == HostKeyPolicy::KnownOnly {
                let global = format!("GlobalKnownHostsFile=\"{}\"", kh.display());
                assert!(got.contains(&global), "{got:?}");
            } else {
                assert!(
                    !got.iter().any(|a| a.starts_with("GlobalKnownHostsFile")),
                    "{got:?}"
                );
            }
        }
    }

    /// B69: why ssh opened no session, from what it said — and, for a refused key, from the key
    /// file: absent, encrypted (it needs its passphrase), or a key the node does not take.
    #[test]
    fn no_session_names_the_reason_from_the_facts() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("id_missing");
        let encrypted = dir.path().join("id_encrypted");
        std::fs::write(
            &encrypted,
            "-----BEGIN RSA PRIVATE KEY-----\nProc-Type: 4,ENCRYPTED\nDEK-Info: AES-128-CBC,00\n\nAAAA\n-----END RSA PRIVATE KEY-----\n",
        )
        .unwrap();
        let plain = dir.path().join("id_plain");
        std::fs::write(
            &plain,
            "-----BEGIN PRIVATE KEY-----\nMII\n-----END PRIVATE KEY-----\n",
        )
        .unwrap();
        let denied = "root@203.0.113.10: Permission denied (publickey).\n";
        let shown = |p: &Path| p.display().to_string();
        let refused = "ssh: connect to host 203.0.113.10 port 22: Connection refused";
        let cases: Vec<(String, &Path, SshUnread)> = vec![
            (
                "@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@\n\
                 @    WARNING: REMOTE HOST IDENTIFICATION HAS CHANGED!     @\n"
                    .into(),
                plain.as_path(),
                SshUnread::HostKeyChanged,
            ),
            (
                "Host key for 203.0.113.10 has changed and you have requested strict checking.\n".into(),
                plain.as_path(),
                SshUnread::HostKeyChanged,
            ),
            (
                "No ED25519 host key is known for 203.0.113.10 and you have requested strict checking.\nHost key verification failed.\n".into(),
                plain.as_path(),
                SshUnread::HostUnknown,
            ),
            (denied.into(), missing.as_path(), SshUnread::KeyMissing { path: shown(&missing) }),
            (denied.into(), encrypted.as_path(), SshUnread::KeyNeedsPassphrase { path: shown(&encrypted) }),
            (denied.into(), plain.as_path(), SshUnread::KeyRefused),
            (
                format!("Warning: Identity file /k not accessible: No such file or directory.\n{refused}\n"),
                plain.as_path(),
                SshUnread::Unreachable { line: refused.into() },
            ),
            (
                "ssh: Could not resolve hostname node: Name or service not known\n".into(),
                plain.as_path(),
                SshUnread::Unreachable {
                    line: "ssh: Could not resolve hostname node: Name or service not known".into(),
                },
            ),
            (
                "kex_exchange_identification: read: Connection reset by peer\n".into(),
                plain.as_path(),
                SshUnread::Failed {
                    exit: Some(255),
                    line: Some("kex_exchange_identification: read: Connection reset by peer".into()),
                },
            ),
            (String::new(), plain.as_path(), SshUnread::Failed { exit: Some(255), line: None }),
        ];
        for (stderr, key, want) in cases {
            assert_eq!(no_session(&stderr, key, Some(255)), want, "{stderr:?}");
        }
    }

    /// No `ssh` on the context's tool path: no session, `tool_missing` (every OS).
    #[test]
    fn no_ssh_on_the_tool_path_is_tool_missing() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = Context::for_desktop(dir.path().to_path_buf(), "http://127.0.0.1:1");
        let shells = SshShells::new(&ctx);
        let cancel = CancellationToken::new();
        let kh = dir.path().join("known_hosts");
        let shell = shells.shell(
            ShellTarget {
                host: HOST,
                known_hosts: &kh,
                configured_key: None,
            },
            &cancel,
        );
        match shell.run_remote("hostname") {
            Err(RemoteFailure::NoSession(SshUnread::ToolMissing { error })) => {
                assert!(error.message.contains("ssh"), "{error:?}")
            }
            other => panic!("{other:?}"),
        }
    }

    /// U10 (B68): the desktop's argv as the installed OpenSSH client resolves it. `ssh -G`
    /// prints the options ssh would use and connects to nothing; `-F none` reads no file. On
    /// every CI leg (Linux, macOS, Windows): no agent, no host-key update, no master socket,
    /// strict host keys, and a known_hosts path with two spaces in a row kept whole. OpenSSH
    /// spells a yes/no option `yes`/`no` or `true`/`false` by version, and prints nothing for a
    /// control path it holds as none: each is read as the same value (Deviation 10). Needs an
    /// OpenSSH client on PATH: a missing one fails here (every CI leg has one).
    #[test]
    fn the_installed_ssh_resolves_the_desktops_argv_as_asked() {
        let dir = tempfile::tempdir().unwrap();
        let kh = dir.path().join("known  hosts").join("known_hosts");
        let id = dir.path().join("id_ed25519");
        let path = std::env::var_os("PATH").unwrap_or_default();
        let ssh = crate::tools::ToolResolver::new(&path, None, cfg!(windows))
            .resolve(ToolId::Ssh)
            .expect("U10 needs an OpenSSH client on PATH (every CI leg has one)");
        let mut base = Command::new(ssh);
        base.arg("-G");
        let cmd = ssh_command(
            base,
            &args(SshAgentPolicy::Withhold, HostKeyPolicy::KnownOnly, &id, &kh),
        );
        let out = run_bounded(cmd, Duration::from_secs(60), &CancellationToken::new()).unwrap();
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(
            out.status.is_some_and(|s| s.success()),
            "ssh -G refused the argv: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let option = |name: &str| {
            stdout
                .lines()
                .find_map(|l| l.strip_prefix(name).and_then(|rest| rest.strip_prefix(' ')))
                .map(|v| v.trim_matches('"').to_string())
        };
        assert_eq!(option("identityagent").as_deref(), Some("none"), "{stdout}");
        assert!(
            matches!(option("updatehostkeys").as_deref(), Some("no" | "false")),
            "{stdout}"
        );
        assert!(
            matches!(option("controlmaster").as_deref(), Some("no" | "false")),
            "{stdout}"
        );
        assert!(
            matches!(option("controlpath").as_deref(), None | Some("none")),
            "{stdout}"
        );
        assert!(
            matches!(
                option("stricthostkeychecking").as_deref(),
                Some("yes" | "true")
            ),
            "{stdout}"
        );
        assert_eq!(option("batchmode").as_deref(), Some("yes"), "{stdout}");
        assert_eq!(option("identitiesonly").as_deref(), Some("yes"), "{stdout}");
        let slash = |s: &str| s.replace("\\\\", "\\").replace('\\', "/");
        assert_eq!(
            option("userknownhostsfile").map(|v| slash(&v)),
            Some(slash(&kh.display().to_string())),
            "{stdout}"
        );
        assert_eq!(
            option("globalknownhostsfile").map(|v| slash(&v)),
            Some(slash(&kh.display().to_string())),
            "{stdout}"
        );
    }

    /// A `/bin/sh` `ssh` in `dir`, builtins only, with `kube::tests::fake_kubectl`'s ETXTBSY
    /// drain; it logs its argv, one argument a line, to `argv` and its `PATH` to `path-env`.
    #[cfg(unix)]
    fn fake_ssh(dir: &Path, body: &str) {
        use std::os::unix::fs::PermissionsExt;
        let path = dir.join("ssh");
        std::fs::write(
            &path,
            format!(
                "#!/bin/sh\ncase \"$1\" in __probe) exit 0;; esac\n\
                 for a in \"$@\"; do printf '%s\\n' \"$a\"; done > \"${{0%/*}}/argv\"\n\
                 printf '%s' \"$PATH\" > \"${{0%/*}}/path-env\"\n{body}\n"
            ),
        )
        .unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        for _ in 0..200 {
            match Command::new(&path).arg("__probe").status() {
                Err(e) if e.raw_os_error() == Some(26) => {
                    std::thread::sleep(Duration::from_millis(5))
                }
                _ => break,
            }
        }
    }

    /// A FIFO nobody writes: a fake that reads it blocks until it is killed (no load).
    #[cfg(unix)]
    fn fifo(path: &Path) {
        use std::os::unix::ffi::OsStrExt;
        let c = std::ffi::CString::new(path.as_os_str().as_bytes()).unwrap();
        // SAFETY: `c` is a NUL-terminated path that outlives the call.
        assert_eq!(
            unsafe { libc::mkfifo(c.as_ptr(), 0o600) },
            0,
            "mkfifo {}",
            path.display()
        );
    }

    /// Waits until `path` exists: a 60 s hang guard that turns a hang into a failure, never a
    /// timing.
    #[cfg(unix)]
    fn wait_for(path: &Path) {
        for _ in 0..12_000 {
            if path.exists() {
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        panic!("{} never appeared", path.display());
    }

    /// A scratch root with a `bin` holding the fake and a `home`; the context's tool path is the
    /// `bin` alone, its home the `home`, its request timeout `timeout`.
    #[cfg(unix)]
    fn rig(body: &str, timeout: Duration) -> (tempfile::TempDir, Context, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("bin");
        std::fs::create_dir(&bin).unwrap();
        fake_ssh(&bin, body);
        let ctx = Context::for_desktop(dir.path().join("store"), "http://127.0.0.1:1")
            .with_tool_search_path(bin.clone().into_os_string(), PathSource::Explicit)
            .with_home_dir(Some(dir.path().join("home")))
            .with_request_timeout(timeout);
        (dir, ctx, bin)
    }

    /// B67, B68: the factory runs the resolver's `ssh` (its tool path as `PATH`) with the
    /// context's key and policy — the desktop's for a desktop context, today's argv for the
    /// CLI's — and a command's stdout comes back.
    #[cfg(unix)]
    #[test]
    fn the_factory_runs_ssh_under_the_contexts_key_and_policy() {
        let (dir, desk, bin) = rig("printf 'solo-1\\n'", Duration::from_secs(10));
        let kh = dir.path().join("known_hosts");
        let id = dir.path().join("home").join(".ssh").join("id_ed25519");
        let cancel = CancellationToken::new();
        let cli = desk
            .clone()
            .with_ssh_policy(SshAgentPolicy::Inherit, HostKeyPolicy::AcceptNew);
        for (ctx, policy) in [
            (&desk, (SshAgentPolicy::Withhold, HostKeyPolicy::KnownOnly)),
            (&cli, (SshAgentPolicy::Inherit, HostKeyPolicy::AcceptNew)),
        ] {
            let shells = SshShells::new(ctx);
            let shell = shells.shell(
                ShellTarget {
                    host: HOST,
                    known_hosts: &kh,
                    configured_key: None,
                },
                &cancel,
            );
            assert_eq!(shell.run_remote("hostname"), Ok("solo-1\n".to_string()));
            let logged = std::fs::read_to_string(bin.join("argv")).unwrap();
            let want = argv(&ssh_command(
                Command::new("ssh"),
                &args(policy.0, policy.1, &id, &kh),
            ));
            assert_eq!(logged.lines().collect::<Vec<_>>(), want, "{policy:?}");
            assert_eq!(
                std::fs::read_to_string(bin.join("path-env")).unwrap(),
                bin.display().to_string()
            );
        }
    }

    /// A remote command that ran and failed is its exit and first line, not a lost session.
    #[cfg(unix)]
    #[test]
    fn a_remote_command_that_fails_is_its_exit_and_first_line() {
        let (dir, ctx, _) = rig(
            "printf 'cat: /x: No such file\\n' >&2; exit 1",
            Duration::from_secs(10),
        );
        let (cancel, kh) = (CancellationToken::new(), dir.path().join("known_hosts"));
        let shells = SshShells::new(&ctx);
        let shell = shells.shell(
            ShellTarget {
                host: HOST,
                known_hosts: &kh,
                configured_key: None,
            },
            &cancel,
        );
        assert_eq!(
            shell.run_remote("cat /x"),
            Err(RemoteFailure::Exit {
                code: Some(1),
                line: Some("cat: /x: No such file".into())
            })
        );
    }

    /// ssh's own exit 255 is no session, its reason read from what it said (B69).
    #[cfg(unix)]
    #[test]
    fn ssh_s_own_failure_is_no_session_with_its_reason() {
        let line = "ssh: connect to host 203.0.113.10 port 22: Connection refused";
        let (dir, ctx, _) = rig(
            &format!("printf '%s\\n' '{line}' >&2; exit 255"),
            Duration::from_secs(10),
        );
        let (cancel, kh) = (CancellationToken::new(), dir.path().join("known_hosts"));
        let shells = SshShells::new(&ctx);
        let shell = shells.shell(
            ShellTarget {
                host: HOST,
                known_hosts: &kh,
                configured_key: None,
            },
            &cancel,
        );
        assert_eq!(
            shell.run_remote("hostname"),
            Err(RemoteFailure::NoSession(SshUnread::Unreachable {
                line: line.into()
            }))
        );
    }

    /// A node that accepts and never answers is no session at our own bound — the request
    /// timeout (1 s here) and the 2 s grace — waited for once, its words asserted, never a time.
    #[cfg(unix)]
    #[test]
    fn a_node_that_never_answers_is_no_answer_at_the_bound() {
        let (dir, ctx, bin) = rig("read x < \"${0%/*}/fifo\"", Duration::from_secs(1));
        fifo(&bin.join("fifo"));
        let (cancel, kh) = (CancellationToken::new(), dir.path().join("known_hosts"));
        let shells = SshShells::new(&ctx);
        let shell = shells.shell(
            ShellTarget {
                host: HOST,
                known_hosts: &kh,
                configured_key: None,
            },
            &cancel,
        );
        assert_eq!(
            shell.run_remote("hostname"),
            Err(RemoteFailure::NoSession(SshUnread::NoAnswer { secs: 3 }))
        );
    }

    /// A cancel while ssh runs kills it and reads `Cancelled`: under a one-minute timeout a
    /// cancel that did not stop it would read `no_answer`, failing on the kind.
    #[cfg(unix)]
    #[test]
    fn a_cancel_while_ssh_runs_is_cancelled() {
        let (dir, ctx, bin) = rig(
            ": > \"${0%/*}/started\"; read x < \"${0%/*}/fifo\"",
            Duration::from_secs(60),
        );
        fifo(&bin.join("fifo"));
        let (cancel, kh) = (CancellationToken::new(), dir.path().join("known_hosts"));
        let trip = cancel.clone();
        let started = bin.join("started");
        let waiter = std::thread::spawn(move || {
            wait_for(&started);
            trip.cancel();
        });
        let shells = SshShells::new(&ctx);
        let shell = shells.shell(
            ShellTarget {
                host: HOST,
                known_hosts: &kh,
                configured_key: None,
            },
            &cancel,
        );
        assert_eq!(shell.run_remote("hostname"), Err(RemoteFailure::Cancelled));
        waiter.join().unwrap();
    }

    // ---- WI-974: the named target's own key pair for the desktop's inspection ----

    // Synthetic fixtures shared with the crate's tests (see
    // `crate::lock::limits::key_fixtures`): no real key material.
    #[cfg(unix)]
    use crate::lock::limits::key_fixtures::{
        ALPHA_PRIVATE, ALPHA_PUBLIC, BETA_PRIVATE, BETA_PUBLIC, ENCRYPTED_PRIVATE,
        PKCS8_PLAIN_PRIVATE,
    };

    /// The `-i` value of a logged argv.
    #[cfg(unix)]
    fn identity_of(argv: &[String]) -> String {
        let i = argv.iter().position(|a| a == "-i").expect("-i in the argv");
        argv[i + 1].clone()
    }

    /// WI-974, acceptance 1: two targets with different non-default `*.pub` pairs each
    /// select their own private half for the desktop's inspection — the real production
    /// resolution and SSH argv (`node::status` over [`SshShells`], the fake ssh logging
    /// what it was given), exercised offline: no real key, agent or cluster. `prod` is
    /// the store's CLI default; `lab` is inspected anyway, so the named target decides.
    #[cfg(unix)]
    #[test]
    fn each_target_inspects_with_its_own_private_half() {
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("bin");
        std::fs::create_dir(&bin).unwrap();
        fake_ssh(&bin, "printf 'solo-1\\n'");
        let mut server = mockito::Server::new();
        let server_body = |id: u64, ip: &str| {
            format!(
                r#"{{"server":{{"id":{id},"name":"node","status":"running","labels":{{}},"public_net":{{"ipv4":{{"ip":"{ip}"}},"ipv6":{{"ip":"2001:db8:1::/64"}}}}}}}}"#
            )
        };
        let prod_route = server
            .mock("GET", "/v1/servers/42")
            .match_header("authorization", "Bearer tok")
            .with_status(200)
            .with_body(server_body(42, "203.0.113.10"))
            .create();
        let lab_route = server
            .mock("GET", "/v1/servers/43")
            .match_header("authorization", "Bearer tok")
            .with_status(200)
            .with_body(server_body(43, "203.0.113.11"))
            .create();
        let ctx = Context::for_desktop(dir.path().join("store"), server.url())
            .with_tool_search_path(bin.clone().into_os_string(), PathSource::Explicit)
            .with_home_dir(Some(dir.path().join("home")))
            .with_request_timeout(Duration::from_secs(10));
        let store = ctx.store();
        let keys = dir.path().join("keys");
        std::fs::create_dir(&keys).unwrap();
        std::fs::write(keys.join("node-alpha.pub"), ALPHA_PUBLIC).unwrap();
        std::fs::write(keys.join("node-alpha"), ALPHA_PRIVATE).unwrap();
        std::fs::write(keys.join("node-beta.pub"), BETA_PUBLIC).unwrap();
        std::fs::write(keys.join("node-beta"), BETA_PRIVATE).unwrap();
        for (name, key, id) in [
            ("prod", keys.join("node-alpha.pub"), 42u64),
            ("lab", keys.join("node-beta.pub"), 43),
        ] {
            cli_core::save_target(
                &store,
                &cli_core::Target {
                    name: name.into(),
                    config: cli_core::TargetConfig {
                        provider: "hetzner-cloud".into(),
                        ssh_key_path: Some(key),
                        ..Default::default()
                    },
                    credentials: cli_core::TargetCredentials {
                        hetzner_token: Some("tok".into()),
                    },
                },
            )
            .unwrap();
            let state = store.state_dir(name).join(".apprafter");
            std::fs::create_dir_all(&state).unwrap();
            std::fs::write(
                state.join("state.json"),
                format!(r#"{{"hetzner_cloud":{{"server_id":{id},"server_name":"{name}-node"}}}}"#),
            )
            .unwrap();
        }
        // `prod` is the CLI default; the desktop still follows the named target.
        cli_core::save_global_config(
            &store,
            &cli_core::GlobalConfig {
                active_target: "prod".into(),
                version: cli_core::TARGET_STORE_VERSION,
            },
        )
        .unwrap();
        let known_hosts =
            |name: &str| cli_state::StatePaths::for_active_target(&store, name).known_hosts_file();
        let inspect = |name: &str, cancel: &CancellationToken| -> Vec<String> {
            let target = TargetRef::named(&ctx, name).unwrap();
            let shells = SshShells::new(&ctx);
            let got = crate::node::status(&ctx, &target, &shells, cancel).unwrap();
            let crate::node::NodeStatus::Read { report } = got else {
                panic!("{name}: {got:?}")
            };
            assert_eq!(report.ssh_unread, None, "{name}: {report:?}");
            std::fs::read_to_string(bin.join("argv"))
                .unwrap()
                .lines()
                .map(str::to_string)
                .collect()
        };
        let cancel = CancellationToken::new();
        let prod_argv = inspect("prod", &cancel);
        let lab_argv = inspect("lab", &cancel);
        prod_route.assert();
        lab_route.assert();
        assert_eq!(
            identity_of(&prod_argv),
            keys.join("node-alpha").display().to_string()
        );
        assert_eq!(
            identity_of(&lab_argv),
            keys.join("node-beta").display().to_string()
        );
        // The whole desktop argv is intact with the pair's key: no configuration file,
        // no agent, KnownOnly — the pair changes only the identity (B68). The fake logs
        // each probe's argv; the read's last probe is the breadcrumb cat, so everything
        // before the remote command is compared.
        let want_prod = argv(&ssh_command(
            Command::new("ssh"),
            &args(
                SshAgentPolicy::Withhold,
                HostKeyPolicy::KnownOnly,
                &keys.join("node-alpha"),
                &known_hosts("prod"),
            ),
        ));
        let without_remote = |a: &[String]| a[..a.len() - 1].to_vec();
        assert_eq!(without_remote(&prod_argv), without_remote(&want_prod));
        assert_eq!(
            prod_argv.last().map(String::as_str),
            Some("cat /var/lib/apprafter/swap-provision.status")
        );
    }

    /// WI-974, acceptance 2: a target whose configured pair is unusable refuses the
    /// desktop's inspection with the pair's own reason — the private half's path, not
    /// the default's — before any ssh runs: the fake ssh logs nothing, and the refusal
    /// is the SSH group's reason, never the node's answer.
    #[cfg(unix)]
    #[test]
    fn an_unusable_pair_refuses_before_any_ssh_runs() {
        let (dir, _ctx, bin) = rig("", Duration::from_secs(10));
        let mut server = mockito::Server::new();
        let route = server
            .mock("GET", "/v1/servers/42")
            .match_header("authorization", "Bearer tok")
            .with_status(200)
            .with_body(
                r#"{"server":{"id":42,"name":"node","status":"running","labels":{},"public_net":{"ipv4":{"ip":"203.0.113.10"},"ipv6":{"ip":"2001:db8:1::/64"}}}}"#,
            )
            .create();
        let keys = dir.path().join("keys");
        std::fs::create_dir(&keys).unwrap();
        std::fs::write(keys.join("node-alpha.pub"), ALPHA_PUBLIC).unwrap();
        // the private half is missing on this computer
        let ctx = Context::for_desktop(dir.path().join("store"), server.url())
            .with_tool_search_path(bin.clone().into_os_string(), PathSource::Explicit)
            .with_home_dir(Some(dir.path().join("home")))
            .with_request_timeout(Duration::from_secs(10));
        let store = ctx.store();
        cli_core::save_target(
            &store,
            &cli_core::Target {
                name: "prod".into(),
                config: cli_core::TargetConfig {
                    provider: "hetzner-cloud".into(),
                    ssh_key_path: Some(keys.join("node-alpha.pub")),
                    ..Default::default()
                },
                credentials: cli_core::TargetCredentials {
                    hetzner_token: Some("tok".into()),
                },
            },
        )
        .unwrap();
        let state = store.state_dir("prod").join(".apprafter");
        std::fs::create_dir_all(&state).unwrap();
        std::fs::write(
            state.join("state.json"),
            r#"{"hetzner_cloud":{"server_id":42,"server_name":"prod-node"}}"#,
        )
        .unwrap();
        let cancel = CancellationToken::new();
        let target = TargetRef::named(&ctx, "prod").unwrap();
        let shells = SshShells::new(&ctx);
        let got = crate::node::status(&ctx, &target, &shells, &cancel).unwrap();
        let crate::node::NodeStatus::Read { report } = got else {
            panic!("{got:?}")
        };
        route.assert();
        assert_eq!(
            report.ssh_unread,
            Some(SshUnread::KeyMissing {
                path: keys.join("node-alpha").display().to_string()
            }),
            "the refusal names the pair's own private half"
        );
        assert!(!report.swap.ssh_available);
        // No ssh ran: the fake logged nothing, and the default identity was not tried.
        assert!(!bin.join("argv").exists(), "no ssh ran for a refused pair");
    }

    /// WI-974, acceptance 2, tightened by the correction: every unusable pair refuses
    /// with its own reason — an encrypted half needs a passphrase the desktop never
    /// asks for, a mismatched half is not this target's pair, a half embedding no
    /// public key proves no pair (never accepted by comparing the `.pub` to itself), a
    /// non-`*.pub` path has no conventional half — never the default tried, never a
    /// server refusal.
    #[cfg(unix)]
    #[test]
    fn each_unusable_pair_refuses_with_its_own_reason() {
        let (dir, ctx, bin) = rig("", Duration::from_secs(10));
        let keys = dir.path().join("keys");
        std::fs::create_dir(&keys).unwrap();
        std::fs::write(keys.join("encrypted.pub"), ALPHA_PUBLIC).unwrap();
        std::fs::write(keys.join("encrypted"), ENCRYPTED_PRIVATE).unwrap();
        std::fs::write(keys.join("mismatched.pub"), BETA_PUBLIC).unwrap();
        std::fs::write(keys.join("mismatched"), ALPHA_PRIVATE).unwrap();
        std::fs::write(keys.join("unprovable.pub"), ALPHA_PUBLIC).unwrap();
        std::fs::write(keys.join("unprovable"), PKCS8_PLAIN_PRIVATE).unwrap();
        std::fs::write(keys.join("odd"), ALPHA_PUBLIC).unwrap();
        let private = |name: &str| keys.join(name).display().to_string();
        let mismatch = crate::ssh::PrivateIdentityRefusal::PairMismatch {
            path: keys.join("mismatched"),
        };
        let unprovable = crate::ssh::PrivateIdentityRefusal::PairUnprovable {
            path: keys.join("unprovable"),
        };
        let unsupported = crate::ssh::PrivateIdentityRefusal::NoConventionalPair {
            path: keys.join("odd"),
        };
        let cases: Vec<(PathBuf, SshUnread)> = vec![
            (
                keys.join("encrypted.pub"),
                SshUnread::KeyNeedsPassphrase {
                    path: private("encrypted"),
                },
            ),
            (
                keys.join("mismatched.pub"),
                SshUnread::Failed {
                    exit: None,
                    line: Some(mismatch.message()),
                },
            ),
            (
                keys.join("unprovable.pub"),
                SshUnread::Failed {
                    exit: None,
                    line: Some(unprovable.message()),
                },
            ),
            (
                keys.join("odd"),
                SshUnread::Failed {
                    exit: None,
                    line: Some(unsupported.message()),
                },
            ),
        ];
        let cancel = CancellationToken::new();
        let kh = dir.path().join("known_hosts");
        for (configured, want) in cases {
            let shells = SshShells::new(&ctx);
            let shell = shells.shell(
                ShellTarget {
                    host: HOST,
                    known_hosts: &kh,
                    configured_key: Some(&configured),
                },
                &cancel,
            );
            assert_eq!(
                shell.run_remote("hostname"),
                Err(RemoteFailure::NoSession(want)),
                "{}",
                configured.display()
            );
        }
        assert!(!bin.join("argv").exists(), "no ssh ran for a refused pair");
    }

    /// WI-974: a CLI-policy ssh keeps today's identity — the context's `ssh_identity()`,
    /// whose explicit `APPRAFTER_SSH_PRIVATE_KEY` override and home default
    /// `Context::from_cli_env` reads are pinned in `context.rs`
    /// (`cli_env_reads_the_ssh_key_and_the_node_swap_skip`) — even when the target
    /// configures a key pair: resolving the pair is the desktop policy's move, so the
    /// CLI-policy factory hands its context key to ssh verbatim.
    #[cfg(unix)]
    #[test]
    fn the_cli_keeps_its_own_identity_when_the_target_configures_a_pair() {
        let (dir, desk, bin) = rig("printf 'solo-1\\n'", Duration::from_secs(10));
        let keys = dir.path().join("keys");
        std::fs::create_dir(&keys).unwrap();
        std::fs::write(keys.join("node-alpha.pub"), ALPHA_PUBLIC).unwrap();
        std::fs::write(keys.join("node-alpha"), ALPHA_PRIVATE).unwrap();
        let alpha_pub = keys.join("node-alpha.pub");
        let cli = desk
            .clone()
            .with_ssh_policy(SshAgentPolicy::Inherit, HostKeyPolicy::AcceptNew);
        let cancel = CancellationToken::new();
        let kh = dir.path().join("known_hosts");
        let shells = SshShells::new(&cli);
        let shell = shells.shell(
            ShellTarget {
                host: HOST,
                known_hosts: &kh,
                configured_key: Some(&alpha_pub),
            },
            &cancel,
        );
        assert_eq!(shell.run_remote("hostname"), Ok("solo-1\n".into()));
        let logged: Vec<String> = std::fs::read_to_string(bin.join("argv"))
            .unwrap()
            .lines()
            .map(str::to_string)
            .collect();
        let want_identity = dir.path().join("home").join(".ssh").join("id_ed25519");
        let want = argv(&ssh_command(
            Command::new("ssh"),
            &args(
                SshAgentPolicy::Inherit,
                HostKeyPolicy::AcceptNew,
                &want_identity,
                &kh,
            ),
        ));
        assert_eq!(logged, want);
        // `ssh_identity()` is where the CLI's explicit override surfaces; the target's
        // pair changed nothing about which key a CLI-policy shell is handed.
        assert_eq!(cli.ssh_identity(), want_identity);
    }
}
