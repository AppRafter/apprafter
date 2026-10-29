// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! `node status` (D.5 overview B15, B16, B66–B69): a node's swap posture, read over the
//! cluster's API and over SSH. The shell seam: what one remote command gives back, and why
//! there was no session (B69); [`RemoteShellFactory`], which builds the shell for the node
//! `status` found (B67); and [`SshShells`], the production factory — the resolver's `ssh`
//! under the client's policy from [`crate::context::Context`] (B68, `shell.rs`).

use std::path::Path;

use serde::Serialize;

use crate::cancel::CancellationToken;
use crate::error::UiError;

mod shell;

pub use shell::SshShells;

/// Why `ssh` gave no session, from facts (B69): the `[ssh]` group's reason, never one generic
/// "unknown". The CLI prints `unknown` as before; the desktop words each.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "kind",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum SshUnread {
    /// No `ssh` on the tool path, or only a shim that cannot be run.
    ToolMissing { error: UiError },
    /// No key file at the identity path.
    KeyMissing { path: String },
    /// The node refused the connection and the key file is encrypted: it needs its passphrase,
    /// which AppRafter Desktop does not ask for and no agent of its own holds (owner answer
    /// O-d3, until D.12).
    KeyNeedsPassphrase { path: String },
    /// The node refused the key.
    KeyRefused,
    /// The target's known_hosts records no host key for the node (the desktop accepts only a
    /// recorded one).
    HostUnknown,
    /// The node's host key is not the one recorded: a rebuilt server, or someone in between.
    HostKeyChanged,
    /// No connection: ssh's own line ("ssh: connect to host … port 22: Connection refused").
    Unreachable { line: String },
    /// Connected, and no answer within `secs` (the request timeout and a grace).
    NoAnswer { secs: u64 },
    /// Anything else: how ssh ended, and its first line when it said one.
    Failed {
        exit: Option<i32>,
        line: Option<String>,
    },
}

/// Why one remote command gave no output.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RemoteFailure {
    /// It ran on the node and exited non-zero (ssh passes the remote status through): its
    /// code and the first line of its stderr.
    Exit {
        code: Option<i32>,
        line: Option<String>,
    },
    /// ssh opened no session — its own exit 255, no `ssh`, our bound: why.
    NoSession(SshUnread),
    /// The read was cancelled while the command ran.
    Cancelled,
}

/// "Run this on the node": one method, so the read is tested against a script (B67).
pub trait RemoteShell {
    /// `command` on the node; its stdout when it exits 0.
    fn run_remote(&self, command: &str) -> Result<String, RemoteFailure>;
}

/// Where a shell connects: the node's address, and the target's known_hosts file — whose keys
/// the desktop's policy accepts, and into which the CLI's records a first one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ShellTarget<'a> {
    pub host: &'a str,
    pub known_hosts: &'a Path,
}

/// Builds the shell for the node `status` found (B67): its address is known only once the
/// provider answered. Production: [`SshShells`]; tests: a recorder.
pub trait RemoteShellFactory {
    fn shell<'a>(
        &'a self,
        to: ShellTarget<'a>,
        cancel: &'a CancellationToken,
    ) -> Box<dyn RemoteShell + 'a>;
}
