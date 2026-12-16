// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! Cluster & node lifecycle Tauri operation handlers (D.12 / WI-440).
//!
//! Secret material (`kubeconfig` YAML and Argo CD initial admin password) NEVER crosses IPC in
//! either direction: native handlers copy fetched/cached secrets directly into [`SecretClipboard`]
//! (`copy_since` with 60s concealed auto-clear + clear on lock/quit) and return only typed source
//! and host metadata.

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use apprafter_core::apps::OpenReady;
use apprafter_core::cluster::ClusterAccess;
use apprafter_core::lifecycle::{
    apply_execute, apply_prepare, argocd_password_fetch, build_argocd_url_with_project,
    cluster_access_status, cluster_bootstrap_execute, cluster_bootstrap_prepare, destroy_execute,
    destroy_prepare, import_execute, import_prepare, kubeconfig_fetch, node_prep_execute,
    node_prep_prepare, open_argocd, up_execute, up_prepare, ApplyPrepared as CoreApplyPrepared,
    ApplyRequest, ClusterAccessStatus, ClusterBootstrapOptions,
    ClusterBootstrapPrepared as CoreBootstrapPrepared, DestroyPrepared as CoreDestroyPrepared,
    ImportPrepared as CoreImportPrepared, ImportRequest, KubeconfigFetchResult, KubeconfigRequest,
    NodePrepPrepared as CoreNodePrepPrepared, UpOptions, UpPrepared as CoreUpPrepared,
};
use apprafter_core::{
    CancellationToken, CoreError, Event, Outcome, Plan, Reporter, SecretString, TargetRef, UiError,
};
use apprafter_desktop_ipc::{
    LifecycleApplyForm, LifecycleApplyPrepared, LifecycleArgocdCredsForm,
    LifecycleArgocdCredsOutcome, LifecycleBootstrapForm, LifecycleBootstrapPrepared,
    LifecycleDestroyForm, LifecycleDestroyPrepared, LifecycleImportForm, LifecycleImportPrepared,
    LifecycleKubeconfigForm, LifecycleKubeconfigOutcome, LifecycleOpenArgocdForm, LifecycleUpForm,
    LifecycleUpPrepared, NodePrepForm, NodePrepPrepared, OpId, PlanView, TargetAccessForm,
};
use cli_core::CliError;

use crate::app::Shell;
use crate::errors::DesktopError;
use crate::ops::{Executor, OperationManager, PlanParts};
use crate::read_registry::Registry;
use crate::secret_clip::{SecretClipboard, CLEAR_AFTER};
use crate::target_ops::app_open::BrowserLaunch;

const ARGOCD_READY_TIMEOUT: Duration = Duration::from_secs(30);
const ARGOCD_USERNAME: &str = "admin";
const BROWSER_OPEN_WARNING: &str = "Argo CD's browser window could not be opened automatically. The port-forward tunnel stays active at its loopback port.";

struct TargetBusyGuard {
    set: Arc<Mutex<HashSet<String>>>,
    target: String,
}

impl TargetBusyGuard {
    fn acquire(set: &Arc<Mutex<HashSet<String>>>, target: &str) -> Result<Self, CoreError> {
        let mut guard = set
            .lock()
            .map_err(|_| CoreError::Cli(CliError::Other("lifecycle lock poisoned".into())))?;
        if guard.contains(target) {
            return Err(CoreError::Cli(CliError::Other(format!(
                "another lifecycle operation is already running on target `{target}`"
            ))));
        }
        guard.insert(target.to_string());
        Ok(Self {
            set: Arc::clone(set),
            target: target.to_string(),
        })
    }
}

impl Drop for TargetBusyGuard {
    fn drop(&mut self) {
        if let Ok(mut guard) = self.set.lock() {
            guard.remove(&self.target);
        }
    }
}

struct ReadyGate {
    readied: AtomicBool,
    stamp: u64,
    reads: Arc<Registry>,
    cancel: CancellationToken,
}

impl ReadyGate {
    fn new(stamp: u64, reads: &Arc<Registry>, cancel: &CancellationToken) -> Self {
        Self {
            readied: AtomicBool::new(false),
            stamp,
            reads: Arc::clone(reads),
            cancel: cancel.clone(),
        }
    }

    fn admits(&self, ready: OpenReady) -> Option<OpenReady> {
        if self.readied.swap(true, Ordering::SeqCst) {
            return None;
        }
        self.still_live().then_some(ready)
    }

    fn still_live(&self) -> bool {
        self.reads.foreground_ticket_valid(self.stamp) && !self.cancel.is_cancelled()
    }
}

fn ready_arrived(
    gate: &ReadyGate,
    launch: Option<&BrowserLaunch>,
    all_projects: bool,
    project: Option<&str>,
    reporter: &dyn Reporter,
    ready: OpenReady,
) {
    let Some(ready) = gate.admits(ready) else {
        return;
    };
    reporter.report(Event::ForwardReady {
        ready: ready.clone(),
    });
    if let Some(launch) = launch.filter(|_| gate.still_live()) {
        let url = build_argocd_url_with_project(ready.local_port, all_projects, project);
        if !launch(&url) {
            reporter.report(Event::Warning {
                message: BROWSER_OPEN_WARNING.into(),
            });
        }
    }
}

fn ticket(shell: &Shell) -> Result<u64, UiError> {
    shell.reads.foreground_ticket().map_err(|why| match why {
        crate::read_registry::JoinError::Refused(refused) => refused,
        crate::read_registry::JoinError::Closed | crate::read_registry::JoinError::Stale => {
            crate::read_commands::closed(shell)
        }
    })
}

#[allow(clippy::too_many_arguments)]
fn hold_lifecycle_plan<P, T>(
    ops: &Arc<OperationManager>,
    reads: &Arc<Registry>,
    busy: &Arc<Mutex<HashSet<String>>>,
    stamp: u64,
    cancel: &CancellationToken,
    target: String,
    verb: &str,
    plan: Plan<P>,
    ctx: apprafter_core::Context,
    execute: impl FnOnce(
            &apprafter_core::Context,
            &TargetRef,
            Plan<P>,
            &dyn Reporter,
            &CancellationToken,
        ) -> apprafter_core::CoreResult<T>
        + Send
        + 'static,
) -> apprafter_core::CoreResult<PlanView>
where
    P: Send + 'static,
    T: serde::Serialize,
{
    let parts = PlanParts {
        target: Some(target.clone()),
        changes: plan.changes.clone(),
        ..PlanParts::new(plan.class, plan.title.clone(), verb)
    };
    let entry_reads = Arc::clone(reads);
    let busy_set = Arc::clone(busy);
    let exec_target_name = target.clone();
    let exec: Executor = Box::new(move |reporter, cancel| {
        if !entry_reads.foreground_ticket_valid(stamp) {
            return Err(CoreError::Cancelled);
        }
        cancel.check()?;
        let _guard = TargetBusyGuard::acquire(&busy_set, &exec_target_name)?;
        let named = TargetRef::named(&ctx, &exec_target_name)?;
        let executed = execute(&ctx, &named, plan, reporter, cancel)?;
        Ok(Outcome::Completed {
            result: super::to_json(&executed),
        })
    });
    let view = ops.register_plan(parts, exec);
    if !reads.foreground_ticket_valid(stamp) || cancel.check().is_err() {
        ops.discard(view.op_id);
        return Err(CoreError::Cancelled);
    }
    Ok(view)
}

/// Synchronous read-only metadata summary for a target's provisioning and cached-access state.
pub fn target_access_status(
    shell: &Shell,
    form: TargetAccessForm,
) -> Result<ClusterAccessStatus, DesktopError> {
    let op_target = form.target.trim().to_string();
    let named = TargetRef::named(&shell.context, &op_target)?;
    Ok(cluster_access_status(&shell.context, &named)?)
}

/// Immediately clear any secret placed on the clipboard by AppRafter (`clear_secret_clipboard`).
pub fn clear_secret_clipboard(shell: &Shell) {
    shell.clipboard.clear_now();
}

pub fn start_lifecycle_up_prepare(shell: &Shell, form: LifecycleUpForm) -> Result<OpId, UiError> {
    let stamp = ticket(shell)?;
    let reads = Arc::clone(&shell.reads);
    let ops = Arc::clone(&shell.ops);
    let busy = Arc::clone(&shell.lifecycle_busy);
    let context = shell.tool_context_later();
    let op_target = form.target.trim().to_string();
    let options = UpOptions {
        server_type: form.server_type,
        ..UpOptions::default()
    };
    let title = format!("Provision & bootstrap cluster · {op_target}");
    let listed = op_target.clone();
    let executor: Executor = Box::new(move |_reporter, cancel| {
        if !reads.foreground_ticket_valid(stamp) {
            return Err(CoreError::Cancelled);
        }
        cancel.check()?;
        let ctx = context();
        let named = TargetRef::named(&ctx, &op_target)?;
        let (target, cluster_name, region, server_type, tier, already_provisioned, plan) =
            match up_prepare(&ctx, &named, options, cancel)? {
                CoreUpPrepared::Refused { why } => {
                    return Ok(Outcome::Completed {
                        result: super::to_json(&LifecycleUpPrepared::Refused { why }),
                    });
                }
                CoreUpPrepared::Ready {
                    target,
                    cluster_name,
                    region,
                    server_type,
                    tier,
                    already_provisioned,
                    plan,
                } => (
                    target,
                    cluster_name,
                    region,
                    server_type,
                    tier,
                    already_provisioned,
                    *plan,
                ),
            };
        if !reads.foreground_ticket_valid(stamp) {
            return Err(CoreError::Cancelled);
        }
        cancel.check()?;
        let view = hold_lifecycle_plan(
            &ops, &reads, &busy, stamp, cancel, op_target, "apply", plan, ctx, up_execute,
        )?;
        Ok(Outcome::Completed {
            result: super::to_json(&LifecycleUpPrepared::Ready {
                target,
                cluster_name,
                region,
                server_type,
                tier,
                already_provisioned,
                plan: view,
            }),
        })
    });
    shell
        .start_read(title, Some(listed), executor)
        .map_err(|e| e.to_ui())
}

pub fn start_lifecycle_apply_prepare(
    shell: &Shell,
    form: LifecycleApplyForm,
) -> Result<OpId, UiError> {
    let stamp = ticket(shell)?;
    let reads = Arc::clone(&shell.reads);
    let ops = Arc::clone(&shell.ops);
    let busy = Arc::clone(&shell.lifecycle_busy);
    let context = shell.tool_context_later();
    let op_target = form.target.trim().to_string();
    let req = ApplyRequest {
        server_type: form.server_type,
    };
    let title = format!("Apply infrastructure · {op_target}");
    let listed = op_target.clone();
    let executor: Executor = Box::new(move |_reporter, cancel| {
        if !reads.foreground_ticket_valid(stamp) {
            return Err(CoreError::Cancelled);
        }
        cancel.check()?;
        let ctx = context();
        let named = TargetRef::named(&ctx, &op_target)?;
        let (
            target,
            cluster_name,
            region,
            server_type,
            cloudflare_origin,
            already_provisioned,
            plan,
        ) = match apply_prepare(&ctx, &named, req, cancel)? {
            CoreApplyPrepared::Refused { why } => {
                return Ok(Outcome::Completed {
                    result: super::to_json(&LifecycleApplyPrepared::Refused { why }),
                });
            }
            CoreApplyPrepared::Ready {
                target,
                cluster_name,
                region,
                server_type,
                cloudflare_origin,
                already_provisioned,
                plan,
            } => (
                target,
                cluster_name,
                region,
                server_type,
                cloudflare_origin,
                already_provisioned,
                *plan,
            ),
        };
        if !reads.foreground_ticket_valid(stamp) {
            return Err(CoreError::Cancelled);
        }
        cancel.check()?;
        let view = hold_lifecycle_plan(
            &ops,
            &reads,
            &busy,
            stamp,
            cancel,
            op_target,
            "apply",
            plan,
            ctx,
            apply_execute,
        )?;
        Ok(Outcome::Completed {
            result: super::to_json(&LifecycleApplyPrepared::Ready {
                target,
                cluster_name,
                region,
                server_type,
                cloudflare_origin,
                already_provisioned,
                plan: view,
            }),
        })
    });
    shell
        .start_read(title, Some(listed), executor)
        .map_err(|e| e.to_ui())
}

pub fn start_lifecycle_destroy_prepare(
    shell: &Shell,
    form: LifecycleDestroyForm,
) -> Result<OpId, UiError> {
    let stamp = ticket(shell)?;
    let reads = Arc::clone(&shell.reads);
    let ops = Arc::clone(&shell.ops);
    let busy = Arc::clone(&shell.lifecycle_busy);
    let context = shell.tool_context_later();
    let op_target = form.target.trim().to_string();
    let title = format!("Destroy infrastructure · {op_target}");
    let listed = op_target.clone();
    let executor: Executor = Box::new(move |_reporter, cancel| {
        if !reads.foreground_ticket_valid(stamp) {
            return Err(CoreError::Cancelled);
        }
        cancel.check()?;
        let ctx = context();
        let named = TargetRef::named(&ctx, &op_target)?;
        let (target, cluster_name, resources, clears_local_state, plan) =
            match destroy_prepare(&ctx, &named, cancel)? {
                CoreDestroyPrepared::Refused { why } => {
                    return Ok(Outcome::Completed {
                        result: super::to_json(&LifecycleDestroyPrepared::Refused { why }),
                    });
                }
                CoreDestroyPrepared::NothingToDestroy { target } => {
                    return Ok(Outcome::Completed {
                        result: super::to_json(&LifecycleDestroyPrepared::NothingToDestroy {
                            target,
                        }),
                    });
                }
                CoreDestroyPrepared::Ready {
                    target,
                    cluster_name,
                    resources,
                    clears_local_state,
                    plan,
                } => (target, cluster_name, resources, clears_local_state, *plan),
            };
        if !reads.foreground_ticket_valid(stamp) {
            return Err(CoreError::Cancelled);
        }
        cancel.check()?;
        let resource_count = resources.len();
        let view = hold_lifecycle_plan(
            &ops,
            &reads,
            &busy,
            stamp,
            cancel,
            op_target,
            "destroy",
            plan,
            ctx,
            destroy_execute,
        )?;
        Ok(Outcome::Completed {
            result: super::to_json(&LifecycleDestroyPrepared::Ready {
                target,
                cluster_name,
                resource_count,
                clears_local_state,
                plan: view,
            }),
        })
    });
    shell
        .start_read(title, Some(listed), executor)
        .map_err(|e| e.to_ui())
}

pub fn start_lifecycle_import_prepare(
    shell: &Shell,
    form: LifecycleImportForm,
) -> Result<OpId, UiError> {
    let stamp = ticket(shell)?;
    let reads = Arc::clone(&shell.reads);
    let ops = Arc::clone(&shell.ops);
    let busy = Arc::clone(&shell.lifecycle_busy);
    let context = shell.tool_context_later();
    let op_target = form.target.trim().to_string();
    let req = ImportRequest { force: form.force };
    let title = format!("Import cluster state · {op_target}");
    let listed = op_target.clone();
    let executor: Executor = Box::new(move |_reporter, cancel| {
        if !reads.foreground_ticket_valid(stamp) {
            return Err(CoreError::Cancelled);
        }
        cancel.check()?;
        let ctx = context();
        let named = TargetRef::named(&ctx, &op_target)?;
        let (
            target,
            cluster_name,
            server_id,
            server_name,
            server_type,
            network_id,
            firewall_id,
            ssh_key_count,
            floating_ip_count,
            replacing_existing,
            unreadable_state,
            plan,
        ) = match import_prepare(&ctx, &named, req, cancel)? {
            CoreImportPrepared::Refused { why } => {
                return Ok(Outcome::Completed {
                    result: super::to_json(&LifecycleImportPrepared::Refused { why }),
                });
            }
            CoreImportPrepared::NothingFound { cluster_name } => {
                return Ok(Outcome::Completed {
                    result: super::to_json(&LifecycleImportPrepared::NothingFound { cluster_name }),
                });
            }
            CoreImportPrepared::Ready {
                target,
                cluster_name,
                server_id,
                server_name,
                server_type,
                network_id,
                firewall_id,
                ssh_key_count,
                floating_ip_count,
                replacing_existing,
                unreadable_state,
                plan,
            } => (
                target,
                cluster_name,
                server_id,
                server_name,
                server_type,
                network_id,
                firewall_id,
                ssh_key_count,
                floating_ip_count,
                replacing_existing,
                unreadable_state,
                *plan,
            ),
        };
        if !reads.foreground_ticket_valid(stamp) {
            return Err(CoreError::Cancelled);
        }
        cancel.check()?;
        let view = hold_lifecycle_plan(
            &ops,
            &reads,
            &busy,
            stamp,
            cancel,
            op_target,
            "import",
            plan,
            ctx,
            import_execute,
        )?;
        Ok(Outcome::Completed {
            result: super::to_json(&LifecycleImportPrepared::Ready {
                target,
                cluster_name,
                server_id,
                server_name,
                server_type,
                network_id,
                firewall_id,
                ssh_key_count,
                floating_ip_count,
                replacing_existing,
                unreadable_state,
                plan: view,
            }),
        })
    });
    shell
        .start_read(title, Some(listed), executor)
        .map_err(|e| e.to_ui())
}

pub fn start_lifecycle_bootstrap_prepare(
    shell: &Shell,
    form: LifecycleBootstrapForm,
) -> Result<OpId, UiError> {
    let stamp = ticket(shell)?;
    let reads = Arc::clone(&shell.reads);
    let ops = Arc::clone(&shell.ops);
    let busy = Arc::clone(&shell.lifecycle_busy);
    let context = shell.tool_context_later();
    let op_target = form.target.trim().to_string();
    let options = ClusterBootstrapOptions {
        skip_cilium: form.skip_cilium.unwrap_or(false),
        cilium_ipv4_only: form.cilium_ipv4_only.unwrap_or(false),
        platform_version: form
            .platform_version
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty()),
    };
    let title = format!("Bootstrap cluster · {op_target}");
    let listed = op_target.clone();
    let executor: Executor = Box::new(move |_reporter, cancel| {
        if !reads.foreground_ticket_valid(stamp) {
            return Err(CoreError::Cancelled);
        }
        cancel.check()?;
        let ctx = context();
        let named = TargetRef::named(&ctx, &op_target)?;
        let CoreBootstrapPrepared::Ready { target, tier, plan } =
            cluster_bootstrap_prepare(&ctx, &named, options, cancel)?;
        if !reads.foreground_ticket_valid(stamp) {
            return Err(CoreError::Cancelled);
        }
        cancel.check()?;
        let view = hold_lifecycle_plan(
            &ops,
            &reads,
            &busy,
            stamp,
            cancel,
            op_target,
            "bootstrap",
            *plan,
            ctx,
            cluster_bootstrap_execute,
        )?;
        Ok(Outcome::Completed {
            result: super::to_json(&LifecycleBootstrapPrepared::Ready {
                target,
                tier,
                plan: view,
            }),
        })
    });
    shell
        .start_read(title, Some(listed), executor)
        .map_err(|e| e.to_ui())
}

pub fn start_lifecycle_kubeconfig(
    shell: &Shell,
    form: LifecycleKubeconfigForm,
) -> Result<OpId, UiError> {
    let stamp = ticket(shell)?;
    let clip_locks = shell.clipboard.locks();
    let clipboard: Arc<SecretClipboard> = Arc::clone(&shell.clipboard);
    let reads = Arc::clone(&shell.reads);
    let context = shell.tool_context_later();
    let op_target = form.target.trim().to_string();
    let req = KubeconfigRequest {
        refresh: form.refresh,
        replace_lost_key: form.replace_lost_key,
    };
    let title = if req.refresh {
        format!("Refresh & copy kubeconfig · {op_target}")
    } else {
        format!("Copy kubeconfig · {op_target}")
    };
    let listed = op_target.clone();
    let executor: Executor = Box::new(move |reporter, cancel| {
        if !reads.foreground_ticket_valid(stamp) {
            return Err(CoreError::Cancelled);
        }
        cancel.check()?;
        let ctx = context();
        let named = TargetRef::named(&ctx, &op_target)?;
        match kubeconfig_fetch(&ctx, &named, req, reporter, cancel)? {
            KubeconfigFetchResult::Ready {
                yaml,
                source,
                server_host,
                created_new_key,
            } => {
                if !reads.foreground_ticket_valid(stamp) {
                    return Err(CoreError::Cancelled);
                }
                clipboard
                    .copy_since(&SecretString::from(yaml), clip_locks)
                    .map_err(|e| CoreError::Cli(CliError::Other(e.to_string())))?;
                Ok(Outcome::Completed {
                    result: super::to_json(&LifecycleKubeconfigOutcome::Copied {
                        source,
                        clear_after_secs: CLEAR_AFTER.as_secs(),
                        server_host,
                        created_new_key,
                    }),
                })
            }
            KubeconfigFetchResult::LostAgeKey {
                key_path,
                affected_targets,
            } => Ok(Outcome::Completed {
                result: super::to_json(&LifecycleKubeconfigOutcome::LostAgeKey {
                    key_path,
                    affected_targets,
                }),
            }),
        }
    });
    shell
        .start_read(title, Some(listed), executor)
        .map_err(|e| e.to_ui())
}

pub fn start_lifecycle_argocd_creds(
    shell: &Shell,
    form: LifecycleArgocdCredsForm,
) -> Result<OpId, UiError> {
    let stamp = ticket(shell)?;
    let clip_locks = shell.clipboard.locks();
    let clipboard: Arc<SecretClipboard> = Arc::clone(&shell.clipboard);
    let reads = Arc::clone(&shell.reads);
    let context = shell.tool_context_later();
    let op_target = form.target.trim().to_string();
    let refresh = form.refresh;
    let title = if refresh {
        format!("Refresh & copy Argo CD password · {op_target}")
    } else {
        format!("Copy Argo CD password · {op_target}")
    };
    let listed = op_target.clone();
    let executor: Executor = Box::new(move |reporter, cancel| {
        if !reads.foreground_ticket_valid(stamp) {
            return Err(CoreError::Cancelled);
        }
        cancel.check()?;
        let ctx = context();
        let named = TargetRef::named(&ctx, &op_target)?;
        let fetched = argocd_password_fetch(&ctx, &named, refresh, reporter, cancel)?;
        if !reads.foreground_ticket_valid(stamp) {
            return Err(CoreError::Cancelled);
        }
        clipboard
            .copy_since(&SecretString::from(fetched.value), clip_locks)
            .map_err(|e| CoreError::Cli(CliError::Other(e.to_string())))?;
        Ok(Outcome::Completed {
            result: super::to_json(&LifecycleArgocdCredsOutcome::Copied {
                source: fetched.source,
                clear_after_secs: CLEAR_AFTER.as_secs(),
                username: ARGOCD_USERNAME.into(),
            }),
        })
    });
    shell
        .start_read(title, Some(listed), executor)
        .map_err(|e| e.to_ui())
}

pub fn start_lifecycle_open_argocd(
    shell: &Shell,
    form: LifecycleOpenArgocdForm,
    launch: Option<BrowserLaunch>,
) -> Result<OpId, UiError> {
    let stamp = ticket(shell)?;
    let clip_locks = shell.clipboard.locks();
    let clipboard: Arc<SecretClipboard> = Arc::clone(&shell.clipboard);
    let reads = Arc::clone(&shell.reads);
    let context = shell.tool_context_later();
    let op_target = form.target.trim().to_string();
    let all_projects = form.all_projects;
    let project = form
        .project
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let local_port = form.local_port;
    let copy_credentials = form.copy_credentials.unwrap_or(false);
    let title = format!("Open Argo CD · {op_target}");
    let listed = op_target.clone();
    let executor: Executor = Box::new(move |reporter, cancel| {
        if !reads.foreground_ticket_valid(stamp) {
            return Err(CoreError::Cancelled);
        }
        cancel.check()?;
        let ctx = context();
        cancel.check()?;
        let named = TargetRef::named(&ctx, &op_target)?;
        if copy_credentials {
            match argocd_password_fetch(&ctx, &named, false, reporter, cancel) {
                Ok(fetched) => {
                    if let Err(err) =
                        clipboard.copy_since(&SecretString::from(fetched.value), clip_locks)
                    {
                        reporter.report(Event::Warning {
                            message: format!("Could not copy Argo CD admin password: {err}"),
                        });
                    } else {
                        reporter.report(Event::Notice {
                            message: format!(
                                "Argo CD admin password for user `{ARGOCD_USERNAME}` copied to clipboard (clears in {}s).",
                                CLEAR_AFTER.as_secs()
                            ),
                        });
                    }
                }
                Err(CoreError::Cancelled) => return Err(CoreError::Cancelled),
                Err(err) => {
                    reporter.report(Event::Warning {
                        message: format!("Could not fetch Argo CD admin password: {err}"),
                    });
                }
            }
        }
        let access = ClusterAccess::open(&ctx, &named, cancel)?;
        let gate = ReadyGate::new(stamp, &reads, cancel);
        let outcome = open_argocd(
            &access,
            local_port,
            ARGOCD_READY_TIMEOUT,
            reporter,
            &|ready| {
                ready_arrived(
                    &gate,
                    launch.as_ref(),
                    all_projects,
                    project.as_deref(),
                    reporter,
                    ready,
                )
            },
            cancel,
        )?;
        Ok(Outcome::Completed {
            result: super::to_json(&outcome),
        })
    });
    shell
        .start_read(title, Some(listed), executor)
        .map_err(|e| e.to_ui())
}

pub fn start_node_prep_prepare(shell: &Shell, form: NodePrepForm) -> Result<OpId, UiError> {
    let stamp = ticket(shell)?;
    let reads = Arc::clone(&shell.reads);
    let ops = Arc::clone(&shell.ops);
    let busy = Arc::clone(&shell.lifecycle_busy);
    let context = shell.tool_context_later();
    let op_target = form.target.trim().to_string();
    let title = format!("Prepare node · {op_target}");
    let listed = op_target.clone();
    let executor: Executor = Box::new(move |_reporter, cancel| {
        if !reads.foreground_ticket_valid(stamp) {
            return Err(CoreError::Cancelled);
        }
        cancel.check()?;
        let ctx = context();
        let named = TargetRef::named(&ctx, &op_target)?;
        let (target, host, plan) = match node_prep_prepare(&ctx, &named, cancel)? {
            CoreNodePrepPrepared::Refused { why } => {
                return Ok(Outcome::Completed {
                    result: super::to_json(&NodePrepPrepared::Refused { why }),
                });
            }
            CoreNodePrepPrepared::Ready { target, host, plan } => (target, host, *plan),
        };
        if !reads.foreground_ticket_valid(stamp) {
            return Err(CoreError::Cancelled);
        }
        cancel.check()?;
        let view = hold_lifecycle_plan(
            &ops,
            &reads,
            &busy,
            stamp,
            cancel,
            op_target,
            "apply",
            plan,
            ctx,
            node_prep_execute,
        )?;
        Ok(Outcome::Completed {
            result: super::to_json(&NodePrepPrepared::Ready {
                target,
                host,
                plan: view,
            }),
        })
    });
    shell
        .start_read(title, Some(listed), executor)
        .map_err(|e| e.to_ui())
}
