// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! Restic and Kubernetes execution adapters for `backup-core` inside `apprafter-core`.
//!
//! * [`CoreResticRunner`] routes every `restic` invocation through `Context::tools()`,
//!   [`crate::process::run_bounded`] and [`CancellationToken`], injects
//!   `RESTIC_PASSWORD` and `AWS_*` via env only, maps exit 130 / cancel to
//!   [`CoreError::Cancelled`], and ensures local repo parents cleanly (including
//!   Windows drive paths).
//! * [`CoreKubeExec`] implements [`backup_core::KubeExec`] over [`KubeBackup`],
//!   tracks every helper pod created, and cleans them up on drop or cancellation.

use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use backup_core::{KubeExec, KubeRestoreExec, ResticOutput, ResticRunner};
use cli_core::{CliError, Result as CliResult};
use serde_json::Value;

use crate::cancel::CancellationToken;
use crate::cluster::ClusterAccess;
use crate::context::{Context, SecretString};
use crate::error::{CoreError, CoreResult};
use crate::kube::{KubeGet, KubeScope};
use crate::process::run_bounded;
use crate::redact::redact_diagnostic;
use crate::tools::ToolId;

const RESTIC_DEFAULT_TIMEOUT: Duration = Duration::from_secs(3600 * 6);
const RESTIC_PROBE_TIMEOUT: Duration = Duration::from_secs(60);
const MIN_RESTIC_VERSION: (u64, u64, u64) = (0, 14, 0);

const REMOTE_PREFIXES: &[&str] = &[
    "s3:", "b2:", "gs:", "azure:", "swift:", "sftp:", "rest:", "rclone:",
];

/// Returns true if `repo` uses a remote restic backend scheme rather than a
/// local filesystem path (never misclassifying Windows drive letters `D:\...`).
pub fn is_remote_repo(repo: &str) -> bool {
    REMOTE_PREFIXES.iter().any(|p| repo.starts_with(p))
}

/// Local repository parent directory if `repo` is a filesystem path rather than
/// a remote restic backend (`s3:`, `b2:`, `gs:`, `azure:`, `swift:`, `sftp:`,
/// `rest:`, `rclone:`). Handles Windows drive letters (`D:\...`) cleanly.
pub fn local_repo_parent(repo: &str) -> Option<&Path> {
    if is_remote_repo(repo) {
        return None;
    }
    let p = Path::new(repo);
    p.parent().filter(|parent| !parent.as_os_str().is_empty())
}

pub fn ensure_local_repo_parent(repo: &str) -> CoreResult<()> {
    if let Some(parent) = local_repo_parent(repo) {
        std::fs::create_dir_all(parent).map_err(|e| {
            CoreError::from(CliError::Other(format!(
                "create parent directory {}: {e}",
                parent.display()
            )))
        })?;
    }
    Ok(())
}

/// Restic subprocess adapter backed by `ToolResolver` + `run_bounded` + `CancellationToken`.
#[derive(Clone)]
pub struct CoreResticRunner<'a> {
    ctx: &'a Context,
    env: BTreeMap<String, SecretString>,
    cancel: &'a CancellationToken,
}

impl<'a> CoreResticRunner<'a> {
    pub fn new(
        ctx: &'a Context,
        env: BTreeMap<String, SecretString>,
        cancel: &'a CancellationToken,
    ) -> Self {
        Self { ctx, env, cancel }
    }

    pub fn ensure_restic_present(&self) -> CoreResult<()> {
        self.ctx.tools().resolve(ToolId::Restic)?;
        Ok(())
    }

    pub fn preflight_version(&self) -> CoreResult<Option<(u64, u64, u64)>> {
        self.ensure_restic_present()?;
        let out = self.exec_restic(&["version".to_string()], None, RESTIC_PROBE_TIMEOUT)?;
        if !out.success {
            return Ok(None);
        }
        let parsed = parse_restic_version(&out.stdout);
        if let Some(v) = parsed {
            if v < MIN_RESTIC_VERSION {
                return Err(CoreError::from(CliError::Other(format!(
                    "restic version {}.{}.{} is older than required {}.{}.{}",
                    v.0, v.1, v.2, MIN_RESTIC_VERSION.0, MIN_RESTIC_VERSION.1, MIN_RESTIC_VERSION.2
                ))));
            }
        }
        Ok(parsed)
    }

    pub fn probe_or_init_repo(&self, repo: &str, pass: &str) -> CoreResult<bool> {
        ensure_local_repo_parent(repo)?;
        let cat_args = vec![
            "-r".to_string(),
            repo.to_string(),
            "cat".to_string(),
            "config".to_string(),
        ];
        let cat = self.exec_restic(&cat_args, Some(pass), RESTIC_PROBE_TIMEOUT)?;
        if cat.success {
            return Ok(false);
        }
        let lower = cat.stderr.to_lowercase();
        let needs_init = lower.contains("is there a repository at the following location")
            || lower.contains("config does not exist")
            || lower.contains("does not exist");
        if !needs_init {
            return Err(CoreError::from(restic_cli_error(
                &cat_args,
                cat.exit,
                cat.stderr.as_bytes(),
                &self.secrets_to_redact(pass),
            )));
        }

        let init_args = vec!["-r".to_string(), repo.to_string(), "init".to_string()];
        let init = self.exec_restic(&init_args, Some(pass), RESTIC_PROBE_TIMEOUT)?;
        if init.success {
            return Ok(true);
        }
        let mut msg = restic_cli_error(
            &init_args,
            init.exit,
            init.stderr.as_bytes(),
            &self.secrets_to_redact(pass),
        )
        .to_string();
        if let Some(note) = init_leftover_note(&init.stderr) {
            msg.push_str("\n  ");
            msg.push_str(note);
        }
        Err(CoreError::from(CliError::Other(msg)))
    }

    pub fn run_core(
        &self,
        argv: &[String],
        pass: &str,
        timeout: Duration,
    ) -> CoreResult<ResticOutput> {
        self.cancel.check()?;
        let out = self.exec_restic(argv, Some(pass), timeout)?;
        if !out.success {
            if self.cancel.is_cancelled() || out.exit == Some(130) {
                return Err(CoreError::Cancelled);
            }
            return Err(CoreError::from(restic_cli_error(
                argv,
                out.exit,
                out.stderr.as_bytes(),
                &self.secrets_to_redact(pass),
            )));
        }
        Ok(ResticOutput {
            stdout: out.stdout,
            stderr: redact_secrets(&out.stderr, &self.secrets_to_redact(pass)),
        })
    }

    fn secrets_to_redact<'b>(&'b self, pass: &'b str) -> Vec<&'b str> {
        let mut items: Vec<&str> = self
            .env
            .values()
            .map(|v| v.expose())
            .filter(|s| !s.is_empty())
            .collect();
        if !pass.is_empty() {
            items.push(pass);
        }
        items
    }

    fn exec_restic(
        &self,
        argv: &[String],
        pass: Option<&str>,
        timeout: Duration,
    ) -> CoreResult<RawRestic> {
        self.cancel.check()?;
        let mut cmd = self.ctx.tools().command(ToolId::Restic)?;
        cmd.args(argv);
        for (k, v) in &self.env {
            cmd.env(k, v.expose());
        }
        if let Some(p) = pass {
            cmd.env("RESTIC_PASSWORD", p);
        }
        let out = match run_bounded(cmd, timeout, self.cancel) {
            Ok(out) => out,
            Err(e) => {
                if e.kind() == io::ErrorKind::NotFound {
                    self.ctx.tools().resolve(ToolId::Restic)?;
                }
                return Err(CoreError::from(CliError::Other(format!(
                    "spawn restic: {e}"
                ))));
            }
        };
        if self.cancel.is_cancelled() {
            return Err(CoreError::Cancelled);
        }
        if out.timed_out {
            return Err(CoreError::from(CliError::Other(format!(
                "restic timed out after {}s",
                timeout.as_secs()
            ))));
        }
        let exit = out.status.and_then(|s| s.code());
        if exit == Some(130) && self.cancel.is_cancelled() {
            return Err(CoreError::Cancelled);
        }
        Ok(RawRestic {
            success: out.status.is_some_and(|s| s.success()),
            exit,
            stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
        })
    }
}

struct RawRestic {
    success: bool,
    exit: Option<i32>,
    stdout: String,
    stderr: String,
}

impl ResticRunner for CoreResticRunner<'_> {
    fn run(&self, argv: &[String], passphrase: &str) -> CliResult<()> {
        self.run_core(argv, passphrase, RESTIC_DEFAULT_TIMEOUT)
            .map(|_| ())
            .map_err(core_to_cli_error)
    }

    fn run_stdout(&self, argv: &[String], passphrase: &str) -> CliResult<String> {
        self.run_core(argv, passphrase, RESTIC_DEFAULT_TIMEOUT)
            .map(|o| o.stdout)
            .map_err(core_to_cli_error)
    }

    fn run_backup(&self, argv: &[String], passphrase: &str) -> CliResult<Option<String>> {
        let stdout = self.run_stdout(argv, passphrase)?;
        Ok(backup_core::restic_runner::backup_summary_snapshot_id(
            &stdout,
        ))
    }

    fn run_capture(&self, argv: &[String], passphrase: &str) -> CliResult<ResticOutput> {
        self.run_core(argv, passphrase, RESTIC_DEFAULT_TIMEOUT)
            .map_err(core_to_cli_error)
    }
}

pub(crate) fn core_to_cli_error(err: CoreError) -> CliError {
    match err {
        CoreError::Cancelled => CliError::Other("operation cancelled".to_string()),
        CoreError::Cli(cli) => cli,
        other => CliError::Other(other.to_string()),
    }
}

fn restic_cli_error(
    argv: &[String],
    exit: Option<i32>,
    stderr: &[u8],
    secrets: &[&str],
) -> CliError {
    let raw_stderr = String::from_utf8_lossy(stderr);
    let safe_stderr = redact_secrets(&raw_stderr, secrets);
    let hint = cli_core::diagnose::classify_restic(&safe_stderr)
        .hint()
        .unwrap_or_default()
        .to_string();
    CliError::Restic {
        verb: argv.first().map(String::as_str).unwrap_or("?").to_string(),
        exit,
        stderr: safe_stderr,
        hint,
    }
}

pub(crate) fn redact_secrets(text: &str, secrets: &[&str]) -> String {
    let mut out = redact_diagnostic(text);
    for secret in secrets {
        if !secret.is_empty() && out.contains(secret) {
            out = out.replace(secret, "[REDACTED]");
        }
    }
    out
}

fn parse_restic_version(stdout: &str) -> Option<(u64, u64, u64)> {
    for tok in stdout.split_whitespace() {
        let t = tok.strip_prefix('v').unwrap_or(tok);
        let mut parts = t.split('.');
        let (Some(a), Some(b), Some(c)) = (parts.next(), parts.next(), parts.next()) else {
            continue;
        };
        if let (Ok(major), Ok(minor)) = (a.parse::<u64>(), b.parse::<u64>()) {
            let patch_digits: String = c.chars().take_while(|ch| ch.is_ascii_digit()).collect();
            if let Ok(patch) = patch_digits.parse::<u64>() {
                return Some((major, minor, patch));
            }
        }
    }
    None
}

fn init_leftover_note(init_stderr: &str) -> Option<&'static str> {
    let s = init_stderr.to_lowercase();
    if s.contains("save(<config/") {
        Some(
            "This run left a key file behind in the repository. Delete the `keys/` prefix under the repository path before retrying.",
        )
    } else if s.contains("save(<key/") {
        Some("Nothing was written: the failure occurred while saving the master key.")
    } else {
        None
    }
}

/// [`backup_core::KubeExec`] adapter backed by [`ClusterAccess`], routing
/// every operation through [`KubeBackup`] and cleaning up tracked helper pods
/// on drop or cancellation.
pub struct CoreKubeExec<'a> {
    access: &'a ClusterAccess,
    cancel: &'a CancellationToken,
    tracked_helpers: Mutex<Vec<(String, String)>>,
    cleaned: Mutex<Vec<String>>,
    failed_cleanups: Mutex<Vec<String>>,
}

impl<'a> CoreKubeExec<'a> {
    pub fn new(access: &'a ClusterAccess, cancel: &'a CancellationToken) -> Self {
        Self {
            access,
            cancel,
            tracked_helpers: Mutex::new(Vec::new()),
            cleaned: Mutex::new(Vec::new()),
            failed_cleanups: Mutex::new(Vec::new()),
        }
    }

    pub fn cleanup_helpers(&self) -> (Vec<String>, Vec<String>) {
        let list = {
            let mut guard = self
                .tracked_helpers
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            std::mem::take(&mut *guard)
        };
        if let Some(transport) = self.access.kube().backup_transport() {
            let mut cleaned = self.cleaned.lock().unwrap_or_else(|p| p.into_inner());
            for (ns, name) in list {
                transport.delete_pod_best_effort(&name, &ns);
                let label = format!("pod/{ns}/{name}");
                if !cleaned.contains(&label) {
                    cleaned.push(label);
                }
            }
        }
        (
            self.cleaned
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .clone(),
            self.failed_cleanups
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .clone(),
        )
    }

    fn record_helper(&self, ns: &str, name: &str) {
        let mut guard = self
            .tracked_helpers
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let entry = (ns.to_string(), name.to_string());
        if !guard.contains(&entry) {
            guard.push(entry);
        }
    }

    fn forget_helper(&self, ns: &str, name: &str) {
        let mut guard = self
            .tracked_helpers
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        guard.retain(|(n, p)| !(n == ns && p == name));
    }
}

impl Drop for CoreKubeExec<'_> {
    fn drop(&mut self) {
        let _ = self.cleanup_helpers();
    }
}

impl KubeExec for CoreKubeExec<'_> {
    fn apply_and_wait_pod_ready(&self, spec: &Value) -> CliResult<()> {
        self.cancel
            .check()
            .map_err(|_| CliError::Other("cancelled".into()))?;
        let ns = spec
            .pointer("/metadata/namespace")
            .and_then(Value::as_str)
            .unwrap_or("default");
        let name = spec
            .pointer("/metadata/name")
            .and_then(Value::as_str)
            .unwrap_or("");
        if !name.is_empty() {
            self.record_helper(ns, name);
        }
        let transport = self.access.kube().backup_transport().ok_or_else(|| {
            CliError::Other("kubernetes backup transport is unavailable".to_string())
        })?;
        transport
            .create_or_replace_helper_pod(spec, self.cancel)
            .map_err(core_to_cli_error)
    }

    fn exec_stream_to_file(
        &self,
        pod: &str,
        ns: &str,
        argv: &[&str],
        out: &Path,
        first_output_within: Option<Duration>,
    ) -> CliResult<()> {
        let transport = self.access.kube().backup_transport().ok_or_else(|| {
            CliError::Other("kubernetes backup transport is unavailable".to_string())
        })?;
        transport
            .exec_stream_to_file(pod, ns, argv, out, first_output_within, self.cancel)
            .map_err(core_to_cli_error)
    }

    fn delete_pod_best_effort(&self, name: &str, ns: &str) {
        if let Some(transport) = self.access.kube().backup_transport() {
            transport.delete_pod_best_effort(name, ns);
            self.forget_helper(ns, name);
        }
    }

    fn get_secret_key(&self, secret: &str, ns: &str, key: &str) -> CliResult<String> {
        let transport = self.access.kube().backup_transport().ok_or_else(|| {
            CliError::Other("kubernetes backup transport is unavailable".to_string())
        })?;
        transport
            .get_secret_key(secret, ns, key, self.cancel)
            .map_err(core_to_cli_error)
    }

    fn get_json(&self, args: &[&str]) -> CliResult<Option<Value>> {
        self.cancel
            .check()
            .map_err(|_| CliError::Other("cancelled".into()))?;
        let parsed = parse_get_args(args).ok_or_else(|| {
            CliError::Other(format!(
                "unsupported get_json argv in CoreKubeExec: {args:?}"
            ))
        })?;
        match parsed {
            ParsedGet::One { resource, name, ns } => {
                let scope = match ns.as_deref() {
                    Some(n) => KubeScope::Namespace(n),
                    None => KubeScope::Default,
                };
                self.access
                    .kube()
                    .get(
                        &KubeGet {
                            resource: &resource,
                            name: Some(&name),
                            scope,
                        },
                        self.cancel,
                    )
                    .map_err(core_to_cli_error)
            }
            ParsedGet::List { resource, ns, all } => {
                let scope = if all {
                    KubeScope::AllNamespaces
                } else if let Some(n) = ns.as_deref() {
                    KubeScope::Namespace(n)
                } else {
                    KubeScope::Default
                };
                let items = self
                    .access
                    .kube()
                    .list(
                        &crate::kube::KubeList {
                            resource: &resource,
                            selector: "",
                            scope,
                        },
                        self.cancel,
                    )
                    .map_err(core_to_cli_error)?;
                Ok(Some(serde_json::json!({ "items": items })))
            }
        }
    }
}

impl KubeRestoreExec for CoreKubeExec<'_> {
    fn exec_stream_from_file(
        &self,
        pod: &str,
        ns: &str,
        argv: &[&str],
        input: &Path,
    ) -> CliResult<()> {
        let transport = self.access.kube().backup_transport().ok_or_else(|| {
            CliError::Other("kubernetes backup transport is unavailable".to_string())
        })?;
        transport
            .exec_stream_from_file(pod, ns, argv, input, self.cancel)
            .map_err(core_to_cli_error)
    }
}

enum ParsedGet {
    One {
        resource: String,
        name: String,
        ns: Option<String>,
    },
    List {
        resource: String,
        ns: Option<String>,
        all: bool,
    },
}

fn parse_get_args(args: &[&str]) -> Option<ParsedGet> {
    if args.first().copied() != Some("get") {
        return None;
    }
    let mut positionals: Vec<String> = Vec::new();
    let mut ns: Option<String> = None;
    let mut all = false;
    let mut i = 1;
    while i < args.len() {
        match args[i] {
            "-n" | "--namespace" => {
                ns = args.get(i + 1).map(|s| (*s).to_string());
                i += 2;
            }
            "-A" | "--all-namespaces" => {
                all = true;
                i += 1;
            }
            "-o" | "--output" => {
                i += 2;
            }
            flag if flag.starts_with('-') => {
                i += 1;
            }
            pos => {
                positionals.push(pos.to_string());
                i += 1;
            }
        }
    }
    match positionals.len() {
        1 => Some(ParsedGet::List {
            resource: positionals.remove(0),
            ns,
            all,
        }),
        2 => Some(ParsedGet::One {
            resource: positionals.remove(0),
            name: positionals.remove(0),
            ns,
        }),
        _ => None,
    }
}

pub(crate) fn write_json_file(path: &PathBuf, value: &Value) -> CoreResult<()> {
    let bytes = serde_json::to_vec_pretty(value).map_err(|e| {
        CoreError::from(CliError::Other(format!(
            "serialise JSON {}: {e}",
            path.display()
        )))
    })?;
    std::fs::write(path, bytes)
        .map_err(|e| CoreError::from(CliError::Other(format!("write {}: {e}", path.display()))))
}
