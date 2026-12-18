// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! `node prep` in `apprafter-core` (D.12 / ADR 0055): node reservations + conditional host swap
//! retrofit with single k3s restart and atomic rollback (`failSwapOn:false` removed LAST).

use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};

use cli_core::target::load_target_config;
use cli_core::CliError;
use cli_providers::extract_public_ips;
use cli_providers::hetzner_cloud::user_data::{
    k3s_reservation_config, swap_enable_script, swap_kubelet_dropin, K3S_CONFIG_PATH,
    K3S_OOM_DROPIN, K3S_OOM_DROPIN_PATH, SWAP_KUBELET_DROPIN_PATH, SWAP_PROVISION_STATUS_PATH,
};
use cli_state::{State, StatePaths};
use serde::Serialize;

use crate::cancel::CancellationToken;
use crate::context::Context;
use crate::error::{CoreError, CoreResult};
use crate::node::{
    fstab_has_swap_entry, k8s_ge_134, orphan_swapfile, swap_already_active,
    swapfile_exists_command, RemoteFailure, RemoteShell, RemoteShellFactory, ShellTarget,
    SshShells, SshUnread, READ_FSTAB_COMMAND, SWAPFILE_PATH, SWAPON_SHOW_COMMAND,
};
use crate::op::{ChangeAction, Plan, PlanClass, PlannedChange};
use crate::report::{Event, Reporter};
use crate::target::hetzner_token;
use crate::target_ref::TargetRef;
use crate::tools::ToolId;

const RECOVERY_TIMEOUT: Duration = Duration::from_secs(180);
const RECOVERY_INTERVAL: Duration = Duration::from_secs(5);
const SWAP_MAX_MIB: u64 = 8192;
const RESTART_K3S_COMMAND: &str = "systemctl daemon-reload && systemctl restart k3s";
const KUBELET_VERSION_PROBE_COMMAND: &str =
    "k3s kubectl get node \"$(hostname)\" -o jsonpath='{.status.nodeInfo.kubeletVersion}'";

pub const SWAPOFF_FAILED_RUNBOOK: &str = "\
apprafter: ROLLBACK PARTIAL — `swapoff /swapfile` failed (likely under memory pressure). \
Swap is LEFT ACTIVE and the kubelet drop-in KEEPS `failSwapOn:false` (removing it now while \
swap is on would brick the kubelet on restart). /swapfile was NOT removed. \
To finish by hand once the node has headroom: `swapoff /swapfile && rm -f /swapfile`, then \
remove the fstab entry. To roll workloads off swap WITHOUT deleting stateful pods: annotate \
CNPG clusters `cnpg.io/restart` (or `kubectl cnpg restart <cluster>`), use the Dragonfly \
operator's restart path, and `kubectl rollout restart deployment <name>` for app Deployments. \
NEVER `kubectl delete pod` a CNPG or Dragonfly pod.";

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "why",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum NoNodePrep {
    NotProvisioned { target: String },
    ServerMissing { target: String, server_id: u64 },
    NoPublicIpv4 { target: String },
    MissingCredentials { target: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SwapGate {
    Eligible { k8s_ge_134: bool },
    Refuse { hint: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RollbackOutcome {
    Recovered,
    SwapoffFailedSwapLeft,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NodePrepPayload {
    pub target: TargetRef,
    pub host: String,
    pub known_hosts: std::path::PathBuf,
    pub configured_key: Option<std::path::PathBuf>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(
    tag = "prepare",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum NodePrepPrepared {
    Ready {
        target: String,
        host: String,
        plan: Box<Plan<NodePrepPayload>>,
    },
    Refused {
        why: NoNodePrep,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "outcome",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum NodePrepExecuted {
    Completed {
        host: String,
        swap_applied: bool,
        swap_already_active: bool,
        orphan_reused: bool,
    },
    ReservationsOnly {
        host: String,
        reason: String,
    },
    RolledBack {
        host: String,
        swapoff_succeeded: bool,
        runbook: Option<String>,
    },
}

pub fn swap_eligibility(kubelet_version: &str, cgroup_fs_type: &str) -> SwapGate {
    let ge = k8s_ge_134(kubelet_version);
    if !ge {
        return SwapGate::Refuse {
            hint: format!(
                "node kubelet is {} (<1.34) — the NoSwap GA gate needs Kubernetes >=1.34. \
                 Upgrade k3s to >=1.34 first, then re-run `node prep`. (Node reservations were still applied.)",
                kubelet_version.trim()
            ),
        };
    }
    if cgroup_fs_type.trim() != "cgroup2fs" {
        return SwapGate::Refuse {
            hint: format!(
                "node /sys/fs/cgroup is {} (not cgroup2fs) — `memory.swap.max` is a cgroup v2 \
                 only knob, so the NoSwap swap step cannot be applied. (Node reservations were still applied.)",
                cgroup_fs_type.trim()
            ),
        };
    }
    SwapGate::Eligible { k8s_ge_134: ge }
}

pub trait NodePrepOps {
    fn write_swap_dropin(&mut self, k8s_ge_134: bool) -> CoreResult<()>;
    fn remove_swap_dropin(&mut self) -> CoreResult<()>;
    fn swapoff_with_timeout(&mut self) -> CoreResult<()>;
    fn remove_fstab_and_sysctl(&mut self) -> CoreResult<()>;
    fn restart_k3s_and_wait(&mut self) -> CoreResult<()>;
    fn remove_swapfile(&mut self) -> CoreResult<()>;
    fn emit_runbook(&mut self, message: &str) -> CoreResult<()>;
}

/// Whole-step rollback state machine (`failSwapOn:false` removed LAST and never while swap is on).
pub fn rollback<N: NodePrepOps>(ops: &mut N) -> CoreResult<RollbackOutcome> {
    ops.write_swap_dropin(false)?;
    let swapoff_ok = ops.swapoff_with_timeout().is_ok();
    ops.remove_fstab_and_sysctl()?;
    ops.restart_k3s_and_wait()?;
    if swapoff_ok {
        ops.remove_swap_dropin()?;
        ops.remove_swapfile()?;
        Ok(RollbackOutcome::Recovered)
    } else {
        ops.emit_runbook(SWAPOFF_FAILED_RUNBOOK)?;
        Ok(RollbackOutcome::SwapoffFailedSwapLeft)
    }
}

pub fn node_prep_prepare(
    ctx: &Context,
    target: &TargetRef,
    cancel: &CancellationToken,
) -> CoreResult<NodePrepPrepared> {
    cancel.check()?;
    cli_core::store_privacy::ensure_private(&ctx.store())?;
    ctx.tools().resolve(ToolId::Ssh)?;

    let paths = StatePaths::for_active_target(&ctx.store(), target.name());
    let state = State::load_or_default(&paths)?;
    let Some(hetzner) = state.hetzner_cloud else {
        return Ok(NodePrepPrepared::Refused {
            why: NoNodePrep::NotProvisioned {
                target: target.name().to_string(),
            },
        });
    };
    let Ok(token) = hetzner_token(ctx, target) else {
        return Ok(NodePrepPrepared::Refused {
            why: NoNodePrep::MissingCredentials {
                target: target.name().to_string(),
            },
        });
    };
    let endpoint = format!("GET /v1/servers/{}", hetzner.server_id);
    let server = match ctx.hetzner_client(&token).get_server(hetzner.server_id) {
        Ok(Some(s)) => s,
        Ok(None) => {
            return Ok(NodePrepPrepared::Refused {
                why: NoNodePrep::ServerMissing {
                    target: target.name().to_string(),
                    server_id: hetzner.server_id,
                },
            })
        }
        Err(e) => return Err(crate::provider::read_error(e, &endpoint)),
    };
    let (ipv4, _ipv6) = extract_public_ips(std::slice::from_ref(&server), server.id);
    let Some(host) = ipv4 else {
        return Ok(NodePrepPrepared::Refused {
            why: NoNodePrep::NoPublicIpv4 {
                target: target.name().to_string(),
            },
        });
    };
    let cfg = load_target_config(&ctx.store(), target.name())?;
    let configured_key = cfg.ssh_key_path;

    let plan = Plan {
        class: PlanClass::Bounded,
        title: format!("Prepare node on {} ({host})", target.name()),
        changes: vec![
            PlannedChange {
                kind: "K3sConfig".into(),
                object: format!("{K3S_CONFIG_PATH} + {K3S_OOM_DROPIN_PATH}"),
                action: ChangeAction::Update,
                detail: Some("apply kubelet reservations and OOM protection".into()),
            },
            PlannedChange {
                kind: "HostSwap".into(),
                object: format!("{SWAPFILE_PATH} + {SWAP_KUBELET_DROPIN_PATH}"),
                action: ChangeAction::Update,
                detail: Some("when Kubernetes >=1.34 + cgroup v2: enable NoSwap host swap".into()),
            },
            PlannedChange {
                kind: "Service".into(),
                object: "k3s.service".into(),
                action: ChangeAction::Replace,
                detail: Some(
                    "single k3s restart (~30s API interruption; automatic rollback on timeout)"
                        .into(),
                ),
            },
        ],
        payload: NodePrepPayload {
            target: target.clone(),
            host: host.clone(),
            known_hosts: paths.known_hosts_file(),
            configured_key,
        },
    };

    Ok(NodePrepPrepared::Ready {
        target: target.name().to_string(),
        host,
        plan: Box::new(plan),
    })
}

pub fn node_prep_execute(
    ctx: &Context,
    target: &TargetRef,
    plan: Plan<NodePrepPayload>,
    reporter: &dyn Reporter,
    cancel: &CancellationToken,
) -> CoreResult<NodePrepExecuted> {
    node_prep_execute_with(
        ctx,
        target,
        plan,
        &SshShells::new(ctx),
        RECOVERY_TIMEOUT,
        RECOVERY_INTERVAL,
        reporter,
        cancel,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn node_prep_execute_with(
    _ctx: &Context,
    target: &TargetRef,
    plan: Plan<NodePrepPayload>,
    shells: &dyn RemoteShellFactory,
    recovery_timeout: Duration,
    recovery_interval: Duration,
    reporter: &dyn Reporter,
    cancel: &CancellationToken,
) -> CoreResult<NodePrepExecuted> {
    if &plan.payload.target != target {
        return Err(CoreError::Cli(CliError::Other(format!(
            "node prep plan belongs to target `{}`, not `{}`",
            plan.payload.target.name(),
            target.name()
        ))));
    }
    cancel.check()?;
    let NodePrepPayload {
        target: _,
        host,
        known_hosts,
        configured_key,
    } = plan.payload;

    let host_owned = host.clone();
    let shell = shells.shell(
        ShellTarget {
            host: &host_owned,
            known_hosts: &known_hosts,
            configured_key: configured_key.as_deref(),
        },
        cancel,
    );

    reporter.report(Event::Stage {
        index: 1,
        total: 4,
        title: format!("Probing Kubernetes version and cgroup v2 on {host}"),
    });
    let kubelet_version = run_ssh(&*shell, KUBELET_VERSION_PROBE_COMMAND)?
        .trim()
        .to_string();
    if kubelet_version.is_empty() {
        return Err(CoreError::Cli(CliError::Other(
            "could not read the node's kubeletVersion (empty jsonpath result)".into(),
        )));
    }
    let cgroup_fs = shell
        .run_remote("stat -fc %T /sys/fs/cgroup")
        .unwrap_or_default();

    match swap_eligibility(&kubelet_version, &cgroup_fs) {
        SwapGate::Refuse { hint } => {
            reporter.report(Event::Stage {
                index: 2,
                total: 4,
                title: "Applying kubelet reservations (swap gate refused)".into(),
            });
            let mut script = reservation_files_script();
            script.push_str(&format!("{RESTART_K3S_COMMAND}\n"));
            run_ssh(&*shell, &script)?;
            reporter.report(Event::Stage {
                index: 4,
                total: 4,
                title: "Waiting for k3s API recovery".into(),
            });
            wait_for_recovery(&*shell, recovery_timeout, recovery_interval, cancel)?;
            Ok(NodePrepExecuted::ReservationsOnly { host, reason: hint })
        }
        SwapGate::Eligible { k8s_ge_134 } => {
            reporter.report(Event::Stage {
                index: 2,
                total: 4,
                title: "Probing existing swap posture and writing configs".into(),
            });
            let swapon_show = shell.run_remote(SWAPON_SHOW_COMMAND).unwrap_or_default();
            let fstab = shell.run_remote(READ_FSTAB_COMMAND).unwrap_or_default();
            let swapfile_exists = shell.run_remote(&swapfile_exists_command()).is_ok();

            let already = swap_already_active(&swapon_show) && fstab_has_swap_entry(&fstab);
            let removed_orphan =
                if !already && orphan_swapfile(swapfile_exists, &swapon_show, &fstab) {
                    reporter.report(Event::Warning {
                        message: format!(
                            "Removing orphan {SWAPFILE_PATH} on {host} before provisioning swap."
                        ),
                    });
                    run_ssh(
                        &*shell,
                        &format!("swapoff {SWAPFILE_PATH} 2>/dev/null; rm -f {SWAPFILE_PATH}"),
                    )?;
                    true
                } else {
                    false
                };

            run_ssh(&*shell, &reservation_files_script())?;
            run_ssh(&*shell, &swap_dropin_write_script(k8s_ge_134))?;

            let mem_raw = run_ssh(&*shell, "awk '/^MemTotal:/ {print $2}' /proc/meminfo")?;
            let mem_total_kib: u64 = mem_raw.trim().parse().map_err(|e| {
                CoreError::Cli(CliError::Other(format!(
                    "could not parse MemTotal from /proc/meminfo ('{}'): {e}",
                    mem_raw.trim()
                )))
            })?;
            let swap_count_mib = (mem_total_kib / 1024).min(SWAP_MAX_MIB);
            let swap_steps =
                swap_enable_script(mem_total_kib, k8s_ge_134, true).ok_or_else(|| {
                    CoreError::Cli(CliError::Other(
                        "internal: swap builder returned None despite passing eligibility gate"
                            .into(),
                    ))
                })?;
            run_ssh(&*shell, &swap_steps)?;

            reporter.report(Event::Stage {
                index: 3,
                total: 4,
                title: "Restarting k3s and waiting for /readyz + kubelet configz".into(),
            });
            run_ssh(&*shell, RESTART_K3S_COMMAND)?;

            reporter.report(Event::Stage {
                index: 4,
                total: 4,
                title: "Verifying cluster API recovery".into(),
            });
            match wait_for_recovery(&*shell, recovery_timeout, recovery_interval, cancel) {
                Ok(()) => {
                    let state = format!("applied (retrofit): swap {swap_count_mib} MiB");
                    let _ = shell.run_remote(&provision_breadcrumb_write_script(&state));
                    Ok(NodePrepExecuted::Completed {
                        host,
                        swap_applied: true,
                        swap_already_active: already,
                        orphan_reused: removed_orphan,
                    })
                }
                Err(recovery_err) => {
                    if matches!(recovery_err, CoreError::Cancelled) {
                        return Err(recovery_err);
                    }
                    reporter.report(Event::Warning {
                        message: format!(
                            "k3s did not recover ({recovery_err}); rolling swap step back…"
                        ),
                    });
                    let mut ops = ShellNodeOps {
                        shell: &*shell,
                        timeout: recovery_timeout,
                        interval: recovery_interval,
                        cancel,
                        reporter,
                    };
                    match rollback(&mut ops)? {
                        RollbackOutcome::Recovered => {
                            let _ = shell.run_remote(&provision_breadcrumb_write_script(
                                "rolled-back: swap removed",
                            ));
                            Ok(NodePrepExecuted::RolledBack {
                                host,
                                swapoff_succeeded: true,
                                runbook: None,
                            })
                        }
                        RollbackOutcome::SwapoffFailedSwapLeft => {
                            let _ = shell.run_remote(&provision_breadcrumb_write_script(
                                "rolled-back-partial: swap left active",
                            ));
                            Ok(NodePrepExecuted::RolledBack {
                                host,
                                swapoff_succeeded: false,
                                runbook: Some(SWAPOFF_FAILED_RUNBOOK.to_string()),
                            })
                        }
                    }
                }
            }
        }
    }
}

struct ShellNodeOps<'a> {
    shell: &'a dyn RemoteShell,
    timeout: Duration,
    interval: Duration,
    cancel: &'a CancellationToken,
    reporter: &'a dyn Reporter,
}

impl NodePrepOps for ShellNodeOps<'_> {
    fn write_swap_dropin(&mut self, k8s_ge_134: bool) -> CoreResult<()> {
        run_ssh(self.shell, &swap_dropin_write_script(k8s_ge_134)).map(|_| ())
    }
    fn remove_swap_dropin(&mut self) -> CoreResult<()> {
        run_ssh(self.shell, &format!("rm -f {SWAP_KUBELET_DROPIN_PATH}")).map(|_| ())
    }
    fn swapoff_with_timeout(&mut self) -> CoreResult<()> {
        run_ssh(self.shell, &format!("timeout 60 swapoff {SWAPFILE_PATH}")).map(|_| ())
    }
    fn remove_fstab_and_sysctl(&mut self) -> CoreResult<()> {
        run_ssh(
            self.shell,
            &format!(
                "sed -i '\\#^{SWAPFILE_PATH} #d' /etc/fstab; rm -f /etc/sysctl.d/99-apprafter-swap.conf"
            ),
        )
        .map(|_| ())
    }
    fn restart_k3s_and_wait(&mut self) -> CoreResult<()> {
        run_ssh(self.shell, RESTART_K3S_COMMAND)?;
        wait_for_recovery(self.shell, self.timeout, self.interval, self.cancel)
    }
    fn remove_swapfile(&mut self) -> CoreResult<()> {
        run_ssh(self.shell, &format!("rm -f {SWAPFILE_PATH}")).map(|_| ())
    }
    fn emit_runbook(&mut self, message: &str) -> CoreResult<()> {
        self.reporter.report(Event::Warning {
            message: message.to_string(),
        });
        let quoted = format!("'{}'", message.replace('\'', "'\\''"));
        let _ = self
            .shell
            .run_remote(&format!("logger -t apprafter-node-prep {quoted}"));
        Ok(())
    }
}

pub fn reservation_files_script() -> String {
    let config_body = k3s_reservation_config();
    let oom_dir = Path::new(K3S_OOM_DROPIN_PATH)
        .parent()
        .and_then(|p| p.to_str())
        .unwrap_or("/etc/systemd/system/k3s.service.d");
    let config_dir = Path::new(K3S_CONFIG_PATH)
        .parent()
        .and_then(|p| p.to_str())
        .unwrap_or("/etc/rancher/k3s");
    format!(
        "set -e\nmkdir -p {config_dir} {oom_dir}\ncat > {K3S_CONFIG_PATH} <<'APPRAFTER_K3S_CFG_EOF'\n{config_body}APPRAFTER_K3S_CFG_EOF\ncat > {K3S_OOM_DROPIN_PATH} <<'APPRAFTER_K3S_OOM_EOF'\n{K3S_OOM_DROPIN}APPRAFTER_K3S_OOM_EOF\n"
    )
}

pub fn swap_dropin_write_script(k8s_ge_134: bool) -> String {
    let body = swap_kubelet_dropin(k8s_ge_134);
    format!(
        "set -e\nmkdir -p \"$(dirname {SWAP_KUBELET_DROPIN_PATH})\"\ncat > {SWAP_KUBELET_DROPIN_PATH} <<'APPRAFTER_KUBELET_EOF'\n{body}APPRAFTER_KUBELET_EOF\n"
    )
}

fn provision_breadcrumb_write_script(state: &str) -> String {
    format!(
        "mkdir -p /var/lib/apprafter 2>/dev/null || true; echo \"{state}\" > {SWAP_PROVISION_STATUS_PATH} 2>/dev/null || true"
    )
}

fn run_ssh(shell: &dyn RemoteShell, cmd: &str) -> CoreResult<String> {
    match shell.run_remote(cmd) {
        Ok(out) => Ok(out),
        Err(RemoteFailure::Cancelled) => Err(CoreError::Cancelled),
        Err(RemoteFailure::Exit { code, line }) => Err(CoreError::Cli(CliError::Other(format!(
            "remote node command failed ({}): {}",
            code.map_or_else(|| "signal".into(), |c| format!("exit {c}")),
            line.unwrap_or_else(|| "no stderr".into())
        )))),
        Err(RemoteFailure::NoSession(unread)) => {
            Err(CoreError::Cli(CliError::Other(ssh_unread_message(&unread))))
        }
    }
}

fn ssh_unread_message(u: &SshUnread) -> String {
    match u {
        SshUnread::ToolMissing { error } => error.message.clone(),
        SshUnread::KeyMissing { path } => format!("SSH identity `{path}` is missing"),
        SshUnread::KeyNeedsPassphrase { path } => {
            format!("SSH identity `{path}` requires a passphrase")
        }
        SshUnread::KeyRefused => "SSH identity was refused by the node".into(),
        SshUnread::HostUnknown => "SSH host key is not recorded in known_hosts".into(),
        SshUnread::HostKeyChanged => "SSH host key has changed".into(),
        SshUnread::Unreachable { line } => format!("SSH unreachable: {line}"),
        SshUnread::NoAnswer { secs } => format!("SSH timed out after {secs}s"),
        SshUnread::Failed { exit, line } => format!(
            "SSH session failed ({:?}): {}",
            exit,
            line.as_deref().unwrap_or("unknown error")
        ),
    }
}

fn wait_for_recovery(
    shell: &dyn RemoteShell,
    timeout: Duration,
    interval: Duration,
    cancel: &CancellationToken,
) -> CoreResult<()> {
    let deadline = Instant::now() + timeout;
    let mut attempt = 0u32;
    let probe = "k3s kubectl get --raw='/readyz' >/dev/null && k3s kubectl get --raw=\"/api/v1/nodes/$(hostname)/proxy/configz\" >/dev/null";
    loop {
        cancel.check()?;
        attempt += 1;
        match run_ssh(shell, probe) {
            Ok(_) => return Ok(()),
            Err(CoreError::Cancelled) => return Err(CoreError::Cancelled),
            Err(e) => {
                if Instant::now() >= deadline {
                    return Err(CoreError::Cli(CliError::Other(format!(
                        "k3s API did not recover within {}s after {attempt} attempt(s): {e}",
                        timeout.as_secs()
                    ))));
                }
                thread::sleep(interval.min(Duration::from_millis(50)));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::report::CollectReporter;
    use crate::target::testkit;
    use mockito::Server as MockServer;

    struct ScriptShell {
        commands: std::sync::Mutex<Vec<String>>,
        fail_recovery: bool,
        fail_swapoff: bool,
    }

    impl ScriptShell {
        fn new(fail_recovery: bool, fail_swapoff: bool) -> Self {
            Self {
                commands: std::sync::Mutex::new(Vec::new()),
                fail_recovery,
                fail_swapoff,
            }
        }
    }

    impl RemoteShell for ScriptShell {
        fn run_remote(&self, command: &str) -> Result<String, RemoteFailure> {
            self.commands.lock().unwrap().push(command.to_string());
            if command.contains("kubeletVersion") {
                return Ok("v1.35.1+k3s1\n".into());
            }
            if command.contains("stat -fc %T /sys/fs/cgroup") {
                return Ok("cgroup2fs\n".into());
            }
            if command.contains("MemTotal") {
                return Ok("4096000\n".into());
            }
            if command.contains("/readyz") && self.fail_recovery {
                return Err(RemoteFailure::Exit {
                    code: Some(1),
                    line: Some("kubelet configz unavailable".into()),
                });
            }
            if command.contains("swapoff") && self.fail_swapoff {
                return Err(RemoteFailure::Exit {
                    code: Some(124),
                    line: Some("swapoff timed out".into()),
                });
            }
            Ok(String::new())
        }
    }

    struct ScriptFactory {
        shell: std::sync::Arc<ScriptShell>,
    }

    struct SharedShell(std::sync::Arc<ScriptShell>);
    impl RemoteShell for SharedShell {
        fn run_remote(&self, command: &str) -> Result<String, RemoteFailure> {
            self.0.run_remote(command)
        }
    }

    impl RemoteShellFactory for ScriptFactory {
        fn shell<'a>(
            &'a self,
            _to: ShellTarget<'a>,
            _cancel: &'a CancellationToken,
        ) -> Box<dyn RemoteShell + 'a> {
            Box::new(SharedShell(self.shell.clone()))
        }
    }

    #[test]
    fn rollback_removes_fail_swap_on_last_and_keeps_on_swapoff_failure() {
        #[derive(Default)]
        struct Rec {
            calls: Vec<&'static str>,
            fail_swapoff: bool,
        }
        impl NodePrepOps for Rec {
            fn write_swap_dropin(&mut self, ge: bool) -> CoreResult<()> {
                assert!(!ge, "rollback must strip swapBehavior first");
                self.calls.push("write_swap_dropin(false)");
                Ok(())
            }
            fn remove_swap_dropin(&mut self) -> CoreResult<()> {
                self.calls.push("remove_swap_dropin");
                Ok(())
            }
            fn swapoff_with_timeout(&mut self) -> CoreResult<()> {
                self.calls.push("swapoff_with_timeout");
                if self.fail_swapoff {
                    Err(CoreError::Cancelled)
                } else {
                    Ok(())
                }
            }
            fn remove_fstab_and_sysctl(&mut self) -> CoreResult<()> {
                self.calls.push("remove_fstab_and_sysctl");
                Ok(())
            }
            fn restart_k3s_and_wait(&mut self) -> CoreResult<()> {
                self.calls.push("restart_k3s_and_wait");
                Ok(())
            }
            fn remove_swapfile(&mut self) -> CoreResult<()> {
                self.calls.push("remove_swapfile");
                Ok(())
            }
            fn emit_runbook(&mut self, _: &str) -> CoreResult<()> {
                self.calls.push("emit_runbook");
                Ok(())
            }
        }

        let mut clean = Rec::default();
        assert_eq!(rollback(&mut clean).unwrap(), RollbackOutcome::Recovered);
        assert_eq!(
            clean.calls,
            vec![
                "write_swap_dropin(false)",
                "swapoff_with_timeout",
                "remove_fstab_and_sysctl",
                "restart_k3s_and_wait",
                "remove_swap_dropin",
                "remove_swapfile"
            ]
        );

        let mut partial = Rec {
            fail_swapoff: true,
            ..Default::default()
        };
        assert_eq!(
            rollback(&mut partial).unwrap(),
            RollbackOutcome::SwapoffFailedSwapLeft
        );
        assert!(!partial.calls.contains(&"remove_swap_dropin"));
        assert!(!partial.calls.contains(&"remove_swapfile"));
        assert!(partial.calls.contains(&"emit_runbook"));
    }

    #[test]
    fn node_prep_execute_completes_against_fake_ssh_factory() {
        let mut s = MockServer::new();
        let _m = testkit::route(
            &mut s,
            "/v1/servers/42",
            200,
            r#"{"server":{"id":42,"name":"platform-1","status":"running","public_net":{"ipv4":{"ip":"1.2.3.4"},"ipv6":null},"labels":{"apprafter":"true"}}}"#,
            testkit::TOKEN_A,
        )
        .create();
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let ssh = if cfg!(windows) {
            bin.join("ssh.exe")
        } else {
            bin.join("ssh")
        };
        std::fs::write(&ssh, "#!/bin/sh\necho ok\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&ssh, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let (_sd, ctx_base) = testkit::store_at(&["prod"], Some("prod"), &s.url());
        testkit::seed_server(&ctx_base, "prod", 42, "platform-1", Some("cx22"));
        let ctx = ctx_base.with_tool_search_path(bin.into_os_string(), crate::PathSource::Explicit);
        let target = TargetRef::named(&ctx, "prod").unwrap();

        let NodePrepPrepared::Ready { plan, .. } =
            node_prep_prepare(&ctx, &target, &CancellationToken::new()).unwrap()
        else {
            panic!("expected ready node prep plan");
        };
        let factory = ScriptFactory {
            shell: std::sync::Arc::new(ScriptShell::new(false, false)),
        };
        let res = node_prep_execute_with(
            &ctx,
            &target,
            *plan,
            &factory,
            Duration::from_millis(20),
            Duration::from_millis(5),
            &CollectReporter::new(),
            &CancellationToken::new(),
        )
        .unwrap();
        assert!(matches!(
            res,
            NodePrepExecuted::Completed {
                swap_applied: true,
                ..
            }
        ));
    }
}
