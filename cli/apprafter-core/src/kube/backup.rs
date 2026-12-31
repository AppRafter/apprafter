// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! Narrow Kubernetes transport for D.11 backup, export, and restore operations.
//!
//! * Helper-pod lifecycle (`create_or_replace_helper_pod`, `delete_pod_best_effort`)
//!   with stale-pod detection via `backup_core::helper_pod` and `ConfigErrorWatch`.
//! * Bounded/cancellable stream execution (`exec_stream_to_file`,
//!   `exec_stream_from_file`, `exec_probe`) routed through `ToolId::Kubectl`,
//!   ADR 0072 `--cache-dir`, and `child_umask`.
//! * Narrow write seams for restore (`apply_server_side_restore` under
//!   `apprafter-restore`, and `merge_patch_namespaced` allow-listed to
//!   `applications.apprafter.io` and `applications.argoproj.io`).

use std::ffi::OsString;
use std::fs::File;
use std::io::{self, Read, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::{mpsc, Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use base64::Engine as _;
use cli_core::diagnose::classify_kubectl;
use serde_json::Value;

use super::data::{applied_of, refused_before_dispatch, KubeDataApplied};
use super::{
    child_umask, get_of, io_error, Kube, KubeCreate, KubeErrorKind, KubeGet, KubeScope,
    KubectlKube, KUBECTL_GRACE,
};
use crate::apps::is_dns_subdomain;
use crate::cancel::CancellationToken;
use crate::error::{CoreError, CoreResult};
use crate::process::run_bounded;
use crate::tools::ToolId;

pub const RESTORE_FIELD_MANAGER: &str = "apprafter-restore";
const POD_READY_POLL: Duration = Duration::from_secs(2);
const STALE_DELETE_GRACE_BUFFER: Duration = Duration::from_secs(10);
const BEST_EFFORT_DELETE_TIMEOUT: Duration = Duration::from_secs(15);
const STREAM_POLL: Duration = Duration::from_millis(50);

/// Narrow backup/export/restore cluster operations over [`Kube`].
pub trait KubeBackup: Kube {
    fn context(&self) -> &crate::context::Context;

    fn create_or_replace_helper_pod(
        &self,
        spec: &Value,
        cancel: &CancellationToken,
    ) -> CoreResult<()>;

    fn exec_stream_to_file(
        &self,
        pod: &str,
        ns: &str,
        argv: &[&str],
        out_path: &Path,
        first_output_within: Option<Duration>,
        cancel: &CancellationToken,
    ) -> CoreResult<()>;

    fn exec_stream_from_file(
        &self,
        pod: &str,
        ns: &str,
        argv: &[&str],
        input_path: &Path,
        cancel: &CancellationToken,
    ) -> CoreResult<()>;

    fn exec_probe(
        &self,
        pod: &str,
        ns: &str,
        argv: &[&str],
        cancel: &CancellationToken,
    ) -> CoreResult<Result<(), String>>;

    fn delete_pod_best_effort(&self, name: &str, ns: &str);

    fn get_secret_key(
        &self,
        secret: &str,
        ns: &str,
        key: &str,
        cancel: &CancellationToken,
    ) -> CoreResult<String>;

    fn merge_patch_namespaced(
        &self,
        resource: &str,
        namespace: &str,
        name: &str,
        patch: &Value,
        cancel: &CancellationToken,
    ) -> CoreResult<KubeDataApplied>;

    fn apply_server_side_restore(
        &self,
        manifest: &Value,
        cancel: &CancellationToken,
    ) -> CoreResult<KubeDataApplied>;
}

impl KubectlKube {
    fn configured_no_timeout_command(&self, args: &[String]) -> CoreResult<Command> {
        let mut cmd = self.ctx.tools().command(ToolId::Kubectl)?;
        cmd.arg(OsString::from("--kubeconfig"))
            .arg(self.kubeconfig.clone().into_os_string())
            .args(args)
            .env("KUBECONFIG", &self.kubeconfig)
            .stdin(Stdio::null());
        Ok(cmd)
    }

    fn delete_pod_wait_gone(
        &self,
        name: &str,
        ns: &str,
        cancel: &CancellationToken,
    ) -> CoreResult<()> {
        cancel.check()?;
        let bound = backup_core::helper_pod::STALE_POD_GONE_WITHIN.as_secs();
        let args = vec![
            "delete".to_string(),
            "pod".to_string(),
            name.to_string(),
            "-n".to_string(),
            ns.to_string(),
            "--ignore-not-found".to_string(),
            format!(
                "--grace-period={}",
                backup_core::helper_pod::STALE_POD_DELETE_GRACE_SECONDS
            ),
            "--wait=true".to_string(),
            format!("--timeout={bound}s"),
        ];
        let mut cmd = self.configured_no_timeout_command(&args)?;
        self.no_cache_marker(&mut cmd)?;
        child_umask(&mut cmd);
        let out = run_bounded(
            cmd,
            backup_core::helper_pod::STALE_POD_GONE_WITHIN + STALE_DELETE_GRACE_BUFFER,
            cancel,
        )
        .map_err(|e| {
            if e.kind() == io::ErrorKind::NotFound {
                let _ = self.ctx.tools().resolve(ToolId::Kubectl);
            }
            io_error(e)
        })?;
        cancel.check()?;
        if out.timed_out || !out.status.is_some_and(|s| s.success()) {
            let stderr = String::from_utf8_lossy(&out.stderr);
            return Err(CoreError::Kube {
                kind: classify_kubectl(&stderr).into(),
                detail: format!(
                    "stale helper pod {ns}/{name} could not be removed within {bound}s: {}",
                    stderr.trim()
                ),
            });
        }
        Ok(())
    }

    fn apply_helper_pod(
        &self,
        spec: &Value,
        cancel: &CancellationToken,
    ) -> CoreResult<KubeDataApplied> {
        cancel.check()?;
        let body = serde_json::to_vec(spec).map_err(|e| CoreError::Kube {
            kind: KubeErrorKind::Other,
            detail: format!("serialise helper pod spec: {e}"),
        })?;
        let file = cli_core::owner_only::write_temp_file("apprafter-helper-pod-", ".json", &body)
            .map_err(io_error)?;
        let args = vec![
            "apply".to_string(),
            "-f".to_string(),
            file.path().display().to_string(),
        ];
        let finished = match self.run_write_args(&args, cancel) {
            Ok(Some(out)) => out,
            Ok(None) => {
                drop(file);
                return Ok(KubeDataApplied::Unknown);
            }
            Err(e) => {
                drop(file);
                return Err(e);
            }
        };
        drop(file);
        if finished.success {
            return Ok(KubeDataApplied::Applied);
        }
        Err(CoreError::Kube {
            kind: classify_kubectl(&finished.stderr).into(),
            detail: finished.stderr.trim().to_string(),
        })
    }
}

impl KubeBackup for KubectlKube {
    fn context(&self) -> &crate::context::Context {
        &self.ctx
    }

    fn create_or_replace_helper_pod(
        &self,
        spec: &Value,
        cancel: &CancellationToken,
    ) -> CoreResult<()> {
        cancel.check()?;
        let name = spec
            .pointer("/metadata/name")
            .and_then(Value::as_str)
            .ok_or_else(|| refused_before_dispatch("helper pod spec missing metadata.name"))?;
        let ns = spec
            .pointer("/metadata/namespace")
            .and_then(Value::as_str)
            .ok_or_else(|| refused_before_dispatch("helper pod spec missing metadata.namespace"))?;
        if !is_dns_subdomain(name) || !is_dns_subdomain(ns) {
            return Err(refused_before_dispatch(
                "helper pod namespace or name is not a valid DNS-1123 name",
            ));
        }

        let pod_q = KubeGet {
            resource: "pod",
            name: Some(name),
            scope: KubeScope::Namespace(ns),
        };
        if let Some(existing) = self.get(&pod_q, cancel)? {
            if backup_core::helper_pod::stale_helper_reason(&existing, spec, jiff::Timestamp::now())
                .is_some()
            {
                self.delete_pod_wait_gone(name, ns, cancel)?;
                match KubeCreate::create(self, spec, cancel)? {
                    super::KubeCreated::Created | super::KubeCreated::AlreadyExists => {}
                    super::KubeCreated::Refused { kind } => {
                        return Err(CoreError::Kube {
                            kind,
                            detail: format!("refused creating helper pod {ns}/{name}"),
                        });
                    }
                    super::KubeCreated::Unknown => {
                        return Err(CoreError::Kube {
                            kind: KubeErrorKind::Other,
                            detail: format!("helper pod {ns}/{name} create outcome unknown"),
                        });
                    }
                }
            } else {
                match self.apply_helper_pod(spec, cancel) {
                    Ok(KubeDataApplied::Applied) => {}
                    Ok(_) => {
                        return Err(CoreError::Kube {
                            kind: KubeErrorKind::Other,
                            detail: format!("could not apply helper pod {ns}/{name}"),
                        });
                    }
                    Err(CoreError::Kube { detail, .. })
                        if backup_core::helper_pod::is_immutable_pod_update(&detail) =>
                    {
                        self.delete_pod_wait_gone(name, ns, cancel)?;
                        match KubeCreate::create(self, spec, cancel)? {
                            super::KubeCreated::Created => {}
                            super::KubeCreated::AlreadyExists => {}
                            super::KubeCreated::Refused { kind } => {
                                return Err(CoreError::Kube {
                                    kind,
                                    detail: format!("refused creating helper pod {ns}/{name}"),
                                });
                            }
                            super::KubeCreated::Unknown => {
                                return Err(CoreError::Kube {
                                    kind: KubeErrorKind::Other,
                                    detail: format!(
                                        "helper pod {ns}/{name} create outcome unknown"
                                    ),
                                });
                            }
                        }
                    }
                    Err(e) => return Err(e),
                }
            }
        } else {
            match KubeCreate::create(self, spec, cancel)? {
                super::KubeCreated::Created | super::KubeCreated::AlreadyExists => {}
                super::KubeCreated::Refused { kind } => {
                    return Err(CoreError::Kube {
                        kind,
                        detail: format!("refused creating helper pod {ns}/{name}"),
                    });
                }
                super::KubeCreated::Unknown => {
                    return Err(CoreError::Kube {
                        kind: KubeErrorKind::Other,
                        detail: format!("helper pod {ns}/{name} create outcome unknown"),
                    });
                }
            }
        }

        let timeout = backup_core::helper_pod::POD_READY_TIMEOUT;
        let grace = backup_core::helper_pod::CONTAINER_CONFIG_ERROR_GRACE;
        let deadline = Instant::now() + timeout;
        let mut config_error = backup_core::helper_pod::ConfigErrorWatch::default();
        loop {
            cancel.check()?;
            let out = self.run(&pod_q.args(), cancel)?.map_err(io_error)?;
            let pod = get_of("pod", &out)?.ok_or_else(|| CoreError::Kube {
                kind: KubeErrorKind::ObjectNotFound,
                detail: format!(
                    "helper pod {ns}/{name} was deleted while waiting for it to be Ready"
                ),
            })?;
            if backup_core::helper_pod::pod_is_ready(&pod) {
                return Ok(());
            }
            if let Some(why) = config_error.observe(&pod, Instant::now(), grace) {
                return Err(CoreError::from(
                    backup_core::helper_pod::container_config_error_message(ns, name, &why),
                ));
            }
            if Instant::now() >= deadline {
                return Err(CoreError::Kube {
                    kind: KubeErrorKind::Unreachable,
                    detail: format!(
                        "helper pod {ns}/{name} did not become Ready within {}s",
                        timeout.as_secs()
                    ),
                });
            }
            thread::sleep(POD_READY_POLL);
        }
    }

    fn exec_stream_to_file(
        &self,
        pod: &str,
        ns: &str,
        argv: &[&str],
        out_path: &Path,
        first_output_within: Option<Duration>,
        cancel: &CancellationToken,
    ) -> CoreResult<()> {
        cancel.check()?;
        let pre_dash_args = vec![
            "exec".to_string(),
            pod.to_string(),
            "-n".to_string(),
            ns.to_string(),
        ];
        let mut cmd = self.configured_no_timeout_command(&pre_dash_args)?;
        self.no_cache_marker(&mut cmd)?;
        cmd.arg("--").args(argv);
        child_umask(&mut cmd);
        cmd.stdout(Stdio::piped()).stderr(Stdio::piped());

        let mut child = cmd.spawn().map_err(|e| {
            if e.kind() == io::ErrorKind::NotFound {
                let _ = self.ctx.tools().resolve(ToolId::Kubectl);
            }
            io_error(e)
        })?;

        let mut stdout = child
            .stdout
            .take()
            .ok_or_else(|| io_error(io::Error::other("kubectl exec has no stdout pipe")))?;
        let stderr = child
            .stderr
            .take()
            .ok_or_else(|| io_error(io::Error::other("kubectl exec has no stderr pipe")))?;

        let stderr_buf = spawn_stderr_collector(stderr);
        let mut out_file = File::create(out_path).map_err(io_error)?;
        let (first_tx, first_rx) = mpsc::channel::<()>();
        let copier = thread::spawn(move || -> io::Result<()> {
            let mut buf = [0u8; 64 * 1024];
            let mut signaled = false;
            loop {
                let n = stdout.read(&mut buf)?;
                if n == 0 {
                    break;
                }
                if !signaled {
                    let _ = first_tx.send(());
                    signaled = true;
                }
                out_file.write_all(&buf[..n])?;
            }
            out_file.flush()?;
            Ok(())
        });

        let started = Instant::now();
        let mut first_seen = false;
        let status = loop {
            if let Some(status) = child.try_wait().map_err(io_error)? {
                break status;
            }
            if cancel.is_cancelled() {
                let _ = child.kill();
                let _ = child.wait();
                return Err(CoreError::Cancelled);
            }
            if !first_seen {
                if first_rx.try_recv().is_ok() {
                    first_seen = true;
                } else if let Some(bound) = first_output_within {
                    if started.elapsed() >= bound {
                        let _ = child.kill();
                        let _ = child.wait();
                        return Err(CoreError::from(backup_core::kube::no_output_error(
                            "exec_stream_to_file",
                            argv,
                            ns,
                            pod,
                            bound,
                        )));
                    }
                }
            }
            thread::sleep(STREAM_POLL);
        };

        cancel.check()?;
        let copy_res = copier
            .join()
            .map_err(|_| io_error(io::Error::other("stdout copy thread panicked")))?;
        copy_res.map_err(io_error)?;

        let stderr_bytes = stderr_buf.lock().map(|b| b.clone()).unwrap_or_default();
        if !status.success() {
            let err_text = String::from_utf8_lossy(&stderr_bytes);
            return Err(CoreError::Kube {
                kind: classify_kubectl(&err_text).into(),
                detail: format!(
                    "kubectl exec {ns}/{pod} {:?} failed ({status}): {}",
                    argv,
                    err_text.trim()
                ),
            });
        }
        Ok(())
    }

    fn exec_stream_from_file(
        &self,
        pod: &str,
        ns: &str,
        argv: &[&str],
        input_path: &Path,
        cancel: &CancellationToken,
    ) -> CoreResult<()> {
        cancel.check()?;
        let input_file = File::open(input_path).map_err(io_error)?;
        let pre_dash_args = vec![
            "exec".to_string(),
            "-i".to_string(),
            pod.to_string(),
            "-n".to_string(),
            ns.to_string(),
        ];
        let mut cmd = self.configured_no_timeout_command(&pre_dash_args)?;
        self.no_cache_marker(&mut cmd)?;
        cmd.arg("--").args(argv);
        child_umask(&mut cmd);
        cmd.stdin(Stdio::from(input_file))
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        let mut child = cmd.spawn().map_err(|e| {
            if e.kind() == io::ErrorKind::NotFound {
                let _ = self.ctx.tools().resolve(ToolId::Kubectl);
            }
            io_error(e)
        })?;
        let stderr = child
            .stderr
            .take()
            .ok_or_else(|| io_error(io::Error::other("kubectl exec -i has no stderr pipe")))?;
        let stdout = child.stdout.take();
        if let Some(mut out) = stdout {
            thread::spawn(move || {
                let _ = io::copy(&mut out, &mut io::sink());
            });
        }
        let stderr_buf = spawn_stderr_collector(stderr);

        let status = loop {
            if let Some(status) = child.try_wait().map_err(io_error)? {
                break status;
            }
            if cancel.is_cancelled() {
                let _ = child.kill();
                let _ = child.wait();
                return Err(CoreError::Cancelled);
            }
            thread::sleep(STREAM_POLL);
        };

        cancel.check()?;
        let stderr_bytes = stderr_buf.lock().map(|b| b.clone()).unwrap_or_default();
        if !status.success() {
            let err_text = String::from_utf8_lossy(&stderr_bytes);
            return Err(CoreError::Kube {
                kind: classify_kubectl(&err_text).into(),
                detail: format!(
                    "kubectl exec -i {ns}/{pod} {:?} failed ({status}): {}",
                    argv,
                    err_text.trim()
                ),
            });
        }
        Ok(())
    }

    fn exec_probe(
        &self,
        pod: &str,
        ns: &str,
        argv: &[&str],
        cancel: &CancellationToken,
    ) -> CoreResult<Result<(), String>> {
        cancel.check()?;
        let pre_dash_args = vec![
            "exec".to_string(),
            pod.to_string(),
            "-n".to_string(),
            ns.to_string(),
        ];
        let mut cmd = self.configured_command(&pre_dash_args)?;
        self.no_cache_marker(&mut cmd)?;
        cmd.arg("--").args(argv);
        child_umask(&mut cmd);
        let deadline = self.ctx.request_timeout() + KUBECTL_GRACE;
        let out = match run_bounded(cmd, deadline, cancel) {
            Ok(out) => out,
            Err(e) => {
                if e.kind() == io::ErrorKind::NotFound {
                    self.ctx.tools().resolve(ToolId::Kubectl)?;
                }
                return Ok(Err(format!("spawn kubectl exec probe: {e}")));
            }
        };
        cancel.check()?;
        if out.timed_out {
            return Err(super::no_answer(deadline));
        }
        if out.status.is_some_and(|s| s.success()) {
            Ok(Ok(()))
        } else {
            Ok(Err(format!(
                "{}{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            )))
        }
    }

    fn delete_pod_best_effort(&self, name: &str, ns: &str) {
        if !is_dns_subdomain(name) || !is_dns_subdomain(ns) {
            return;
        }
        let args = vec![
            "delete".to_string(),
            "pod".to_string(),
            name.to_string(),
            "-n".to_string(),
            ns.to_string(),
            "--ignore-not-found".to_string(),
            "--wait=false".to_string(),
        ];
        let fresh = CancellationToken::new();
        if let Ok(mut cmd) = self.configured_command(&args) {
            if self.no_cache_marker(&mut cmd).is_ok() {
                child_umask(&mut cmd);
                let _ = run_bounded(cmd, BEST_EFFORT_DELETE_TIMEOUT, &fresh);
            }
        }
    }

    fn get_secret_key(
        &self,
        secret: &str,
        ns: &str,
        key: &str,
        cancel: &CancellationToken,
    ) -> CoreResult<String> {
        let Some(obj) = self.get(
            &KubeGet {
                resource: "secret",
                name: Some(secret),
                scope: KubeScope::Namespace(ns),
            },
            cancel,
        )?
        else {
            return Err(CoreError::Kube {
                kind: KubeErrorKind::ObjectNotFound,
                detail: format!("Secret {ns}/{secret} not found"),
            });
        };
        let b64 = obj
            .pointer("/data")
            .and_then(Value::as_object)
            .and_then(|d| d.get(key))
            .and_then(Value::as_str)
            .ok_or_else(|| CoreError::Kube {
                kind: KubeErrorKind::Other,
                detail: format!("Secret {ns}/{secret} missing key '{key}'"),
            })?;
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(b64.trim())
            .map_err(|e| CoreError::Kube {
                kind: KubeErrorKind::Other,
                detail: format!("decode Secret {ns}/{secret} key '{key}': {e}"),
            })?;
        String::from_utf8(bytes).map_err(|e| CoreError::Kube {
            kind: KubeErrorKind::Other,
            detail: format!("Secret {ns}/{secret} key '{key}' is not UTF-8: {e}"),
        })
    }

    fn merge_patch_namespaced(
        &self,
        resource: &str,
        namespace: &str,
        name: &str,
        patch: &Value,
        cancel: &CancellationToken,
    ) -> CoreResult<KubeDataApplied> {
        cancel.check()?;
        if !matches!(
            resource,
            "applications.apprafter.io" | "applications.argoproj.io"
        ) {
            return Err(refused_before_dispatch(
                "unsupported resource for backup/restore merge patch",
            ));
        }
        if !is_dns_subdomain(namespace) || !is_dns_subdomain(name) {
            return Err(refused_before_dispatch(
                "namespace or resource name is not a valid DNS-1123 name",
            ));
        }
        let body = serde_json::to_vec(patch).map_err(|e| CoreError::Kube {
            kind: KubeErrorKind::Other,
            detail: format!("serialise merge patch: {e}"),
        })?;
        let file = cli_core::owner_only::write_temp_file("apprafter-bk-patch-", ".json", &body)
            .map_err(io_error)?;
        let args = vec![
            "patch".to_string(),
            resource.to_string(),
            name.to_string(),
            "-n".to_string(),
            namespace.to_string(),
            "--type=merge".to_string(),
            "--patch-file".to_string(),
            file.path().display().to_string(),
        ];
        let finished = match self.run_write_args(&args, cancel) {
            Ok(Some(out)) => out,
            Ok(None) => {
                drop(file);
                return Ok(KubeDataApplied::Unknown);
            }
            Err(e) => {
                drop(file);
                return Err(e);
            }
        };
        drop(file);
        Ok(applied_of(&finished))
    }

    fn apply_server_side_restore(
        &self,
        manifest: &Value,
        cancel: &CancellationToken,
    ) -> CoreResult<KubeDataApplied> {
        cancel.check()?;
        let body = serde_json::to_vec_pretty(manifest).map_err(|e| CoreError::Kube {
            kind: KubeErrorKind::Other,
            detail: format!("serialise restore SSA manifest: {e}"),
        })?;
        let file = cli_core::owner_only::write_temp_file("apprafter-restore-ssa-", ".json", &body)
            .map_err(io_error)?;
        let args = vec![
            "apply".to_string(),
            "--server-side".to_string(),
            "--field-manager".to_string(),
            RESTORE_FIELD_MANAGER.to_string(),
            "-f".to_string(),
            file.path().display().to_string(),
        ];
        let finished = match self.run_write_args(&args, cancel) {
            Ok(Some(out)) => out,
            Ok(None) => {
                drop(file);
                return Ok(KubeDataApplied::Unknown);
            }
            Err(e) => {
                drop(file);
                return Err(e);
            }
        };
        drop(file);
        Ok(applied_of(&finished))
    }
}

fn spawn_stderr_collector(mut stderr: impl Read + Send + 'static) -> Arc<Mutex<Vec<u8>>> {
    let buf = Arc::new(Mutex::new(Vec::new()));
    let cloned = Arc::clone(&buf);
    thread::spawn(move || {
        let mut chunk = [0u8; 8192];
        loop {
            match stderr.read(&mut chunk) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    if let Ok(mut guard) = cloned.lock() {
                        if guard.len() < 128 * 1024 {
                            guard.extend_from_slice(&chunk[..n]);
                        }
                    }
                }
            }
        }
    });
    buf
}

#[cfg(all(test, unix))]
mod tests {
    use std::fs;
    use std::os::unix::fs::PermissionsExt;

    use serde_json::json;

    use super::*;
    use crate::kube::tests::{setup, Setup};

    fn script_kubectl(s: &Setup, body: &str) {
        let path = s.bin.join("kubectl");
        let full = format!("#!/bin/sh\n{body}\n");
        fs::write(&path, full).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
    }

    #[test]
    fn merge_patch_namespaced_enforces_resource_allowlist() {
        let s = setup(Duration::from_secs(5));
        script_kubectl(&s, "exit 0");
        let access =
            crate::cluster::ClusterAccess::open(&s.ctx, &s.target, &CancellationToken::new())
                .unwrap();
        let b = access.kube().backup_transport().unwrap();
        assert!(b
            .merge_patch_namespaced(
                "secrets",
                "demo",
                "x",
                &json!({}),
                &CancellationToken::new()
            )
            .is_err());
        assert_eq!(
            b.merge_patch_namespaced(
                "applications.apprafter.io",
                "demo",
                "api",
                &json!({"spec":{"base":{"replicas":0}}}),
                &CancellationToken::new()
            )
            .unwrap(),
            KubeDataApplied::Applied
        );
    }

    #[test]
    fn exec_probe_and_stream_place_cache_dir_before_double_dash() {
        let s = setup(Duration::from_secs(5));
        let argv_file = s.bin.join("argv");
        script_kubectl(
            &s,
            &format!(
                r#"if [ "$1" = "--kubeconfig" ]; then shift 2; fi
case "$1" in --request-timeout=*) shift;; esac
for a in "$@"; do printf '%s\n' "$a" >> '{}'; done
printf 'ok'"#,
                argv_file.display(),
            ),
        );
        let access =
            crate::cluster::ClusterAccess::open(&s.ctx, &s.target, &CancellationToken::new())
                .unwrap();
        let b = access.kube().backup_transport().unwrap();
        assert!(b
            .exec_probe(
                "pg-pod",
                "demo",
                &["psql", "-c", "SELECT 1"],
                &CancellationToken::new()
            )
            .unwrap()
            .is_ok());

        let out_file = s.bin.join("stream.out");
        b.exec_stream_to_file(
            "pg-pod",
            "demo",
            &["pg_dump", "-Fc"],
            &out_file,
            Some(Duration::from_secs(5)),
            &CancellationToken::new(),
        )
        .unwrap();
        assert_eq!(fs::read_to_string(&out_file).unwrap(), "ok");

        let logged = fs::read_to_string(&argv_file).unwrap();
        let lines: Vec<&str> = logged.lines().collect();
        let cache_pos = lines.iter().position(|l| *l == "--cache-dir").unwrap();
        let dash_pos = lines.iter().position(|l| *l == "--").unwrap();
        assert!(cache_pos < dash_pos, "lines: {lines:?}");
    }

    #[test]
    fn create_or_replace_helper_pod_recreates_stale_pods() {
        let s = setup(Duration::from_secs(5));
        let log_file = s.bin.join("ops.log");
        script_kubectl(
            &s,
            &format!(
                r#"if [ "$1" = "--kubeconfig" ]; then shift 2; fi
case "$1" in --request-timeout=*) shift;; esac
if [ "$1" = "get" ] && [ "$2" = "pod" ]; then
  if [ -f "{}/recreated" ]; then
    printf '%s' '{{"apiVersion":"v1","kind":"Pod","metadata":{{"name":"bk-pg-db","namespace":"demo"}},"status":{{"phase":"Running","conditions":[{{"type":"Ready","status":"True"}}]}}}}'
  else
    printf '%s' '{{"apiVersion":"v1","kind":"Pod","metadata":{{"name":"bk-pg-db","namespace":"demo"}},"status":{{"phase":"Succeeded"}}}}'
  fi
  exit 0
fi
if [ "$1" = "delete" ] && [ "$2" = "pod" ]; then
  printf 'deleted\n' >> '{}'
  exit 0
fi
if [ "$1" = "create" ]; then
  printf 'created\n' >> '{}'
  : > "{}/recreated"
  exit 0
fi
exit 0"#,
                s.bin.display(),
                log_file.display(),
                log_file.display(),
                s.bin.display(),
            ),
        );
        let access =
            crate::cluster::ClusterAccess::open(&s.ctx, &s.target, &CancellationToken::new())
                .unwrap();
        let b = access.kube().backup_transport().unwrap();
        let spec = json!({
            "apiVersion": "v1",
            "kind": "Pod",
            "metadata": { "name": "bk-pg-db", "namespace": "demo" },
            "spec": { "restartPolicy": "Never", "containers": [{ "name": "h", "image": "postgres:16-alpine", "command": ["sleep", "21600"] }] }
        });
        b.create_or_replace_helper_pod(&spec, &CancellationToken::new())
            .unwrap();
        let ops = fs::read_to_string(&log_file).unwrap();
        assert_eq!(ops.lines().collect::<Vec<_>>(), ["deleted", "created"]);
    }
}
