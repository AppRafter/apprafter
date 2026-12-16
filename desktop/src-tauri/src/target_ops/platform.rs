// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! Platform control-plane Tauri operation handlers (D.10 / WI-1203):
//!
//! * `op_start_platform_recheck` — upstream chart index recheck (`RECHECK_REQUESTED_ANNOTATION` + poll)
//! * `op_start_platform_upgrade_prepare` — pin or auto-upgrade `PlatformStack/default`
//! * `op_start_platform_freeze_prepare` — freeze a platform component version
//! * `op_start_platform_unfreeze_prepare` — remove a component pin
//! * `op_start_platform_rescue_prepare` — destructive 6-step control-plane re-bootstrap (requires OS gesture)
//! * `op_start_platform_autoscale_set_prepare` — set autoscale mode (`full` / `up-only` / `off`)
//! * `op_start_platform_env_set_prepare` — set `spec.defaultEnvironment`

use std::sync::Arc;

use apprafter_core::cluster::ClusterAccess;
use apprafter_core::platform::{
    autoscale_set_execute, autoscale_set_prepare, env_set_execute, env_set_prepare, freeze_execute,
    freeze_prepare, recheck_upstream, rescue_execute, rescue_prepare, unfreeze_execute,
    unfreeze_prepare, upgrade_execute, upgrade_prepare, PlatformAutoscalePayload,
    PlatformAutoscalePrepared as CoreAutoscalePrepared, PlatformEnvPayload,
    PlatformEnvPrepared as CoreEnvPrepared, PlatformFreezePayload,
    PlatformFreezePrepared as CoreFreezePrepared, PlatformUnfreezePayload,
    PlatformUnfreezePrepared as CoreUnfreezePrepared, PlatformUpgradePayload,
    PlatformUpgradePrepared as CoreUpgradePrepared, RescueOptions, RescuePayload,
    RescuePrepared as CoreRescuePrepared,
};
use apprafter_core::{CancellationToken, CoreError, Outcome, Plan, TargetRef, UiError};
use apprafter_desktop_ipc::{
    OpId, PlanView, PlatformAutoscaleSetForm, PlatformAutoscaleSetPrepared, PlatformEnvSetForm,
    PlatformEnvSetPrepared, PlatformFreezeForm, PlatformFreezePrepared, PlatformRecheckArgs,
    PlatformRescueForm, PlatformRescuePrepared, PlatformUnfreezeForm, PlatformUnfreezePrepared,
    PlatformUpgradeForm, PlatformUpgradePrepared,
};

use crate::app::Shell;
use crate::ops::{Executor, OperationManager, PlanParts};
use crate::read_registry::Registry;

fn ticket(shell: &Shell) -> Result<u64, UiError> {
    shell.reads.foreground_ticket().map_err(|why| match why {
        crate::read_registry::JoinError::Refused(refused) => refused,
        crate::read_registry::JoinError::Closed | crate::read_registry::JoinError::Stale => {
            crate::read_commands::closed(shell)
        }
    })
}

pub fn start_platform_recheck(shell: &Shell, args: PlatformRecheckArgs) -> Result<OpId, UiError> {
    let stamp = ticket(shell)?;
    let reads = Arc::clone(&shell.reads);
    let context = shell.tool_context_later();
    let op_target = args.target.trim().to_string();
    let title = format!("Check platform updates · {op_target}");
    let listed = op_target.clone();
    let executor: Executor = Box::new(move |reporter, cancel| {
        if !reads.foreground_ticket_valid(stamp) {
            return Err(CoreError::Cancelled);
        }
        cancel.check()?;
        let ctx = context();
        let named = TargetRef::named(&ctx, &op_target)?;
        let access = ClusterAccess::open(&ctx, &named, cancel)?;
        let executed = recheck_upstream(&access, reporter, cancel)?;
        Ok(Outcome::Completed {
            result: super::to_json(&executed),
        })
    });
    shell
        .start_read(title, Some(listed), executor)
        .map_err(|e| e.to_ui())
}

fn hold_autoscale_plan(
    ops: &Arc<OperationManager>,
    reads: &Arc<Registry>,
    stamp: u64,
    cancel: &CancellationToken,
    plan: Plan<PlatformAutoscalePayload>,
    access: ClusterAccess,
) -> apprafter_core::CoreResult<PlanView> {
    let parts = PlanParts {
        target: Some(plan.payload.target.name().to_owned()),
        changes: plan.changes.clone(),
        ..PlanParts::new(plan.class, plan.title.clone(), "apply")
    };
    let entry_reads = Arc::clone(reads);
    let exec: Executor = Box::new(move |_reporter, cancel| {
        if !entry_reads.foreground_ticket_valid(stamp) {
            return Err(CoreError::Cancelled);
        }
        let executed = autoscale_set_execute(&access, plan, cancel)?;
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

pub fn start_platform_autoscale_set_prepare(
    shell: &Shell,
    form: PlatformAutoscaleSetForm,
) -> Result<OpId, UiError> {
    let stamp = ticket(shell)?;
    let reads = Arc::clone(&shell.reads);
    let ops = Arc::clone(&shell.ops);
    let context = shell.tool_context_later();
    let op_target = form.target.trim().to_string();
    let mode = form.mode;
    let title = format!("Set platform autoscale · {}", mode.as_str());
    let listed = op_target.clone();
    let executor: Executor = Box::new(move |_reporter, cancel| {
        if !reads.foreground_ticket_valid(stamp) {
            return Err(CoreError::Cancelled);
        }
        cancel.check()?;
        let ctx = context();
        let named = TargetRef::named(&ctx, &op_target)?;
        let access = ClusterAccess::open(&ctx, &named, cancel)?;
        let (mode, current_mode, plan) = match autoscale_set_prepare(&access, mode, cancel)? {
            CoreAutoscalePrepared::PlatformStackMissing => {
                return Ok(Outcome::Completed {
                    result: super::to_json(&PlatformAutoscaleSetPrepared::PlatformStackMissing),
                });
            }
            CoreAutoscalePrepared::Ready {
                mode,
                current_mode,
                plan,
            } => (mode, current_mode, *plan),
        };
        if !reads.foreground_ticket_valid(stamp) {
            return Err(CoreError::Cancelled);
        }
        cancel.check()?;
        let view = hold_autoscale_plan(&ops, &reads, stamp, cancel, plan, access)?;
        Ok(Outcome::Completed {
            result: super::to_json(&PlatformAutoscaleSetPrepared::Ready {
                mode,
                current_mode,
                plan: view,
            }),
        })
    });
    shell
        .start_read(title, Some(listed), executor)
        .map_err(|e| e.to_ui())
}

fn hold_env_plan(
    ops: &Arc<OperationManager>,
    reads: &Arc<Registry>,
    stamp: u64,
    cancel: &CancellationToken,
    plan: Plan<PlatformEnvPayload>,
    access: ClusterAccess,
) -> apprafter_core::CoreResult<PlanView> {
    let parts = PlanParts {
        target: Some(plan.payload.target.name().to_owned()),
        changes: plan.changes.clone(),
        ..PlanParts::new(plan.class, plan.title.clone(), "apply")
    };
    let entry_reads = Arc::clone(reads);
    let exec: Executor = Box::new(move |_reporter, cancel| {
        if !entry_reads.foreground_ticket_valid(stamp) {
            return Err(CoreError::Cancelled);
        }
        let executed = env_set_execute(&access, plan, cancel)?;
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

pub fn start_platform_env_set_prepare(
    shell: &Shell,
    form: PlatformEnvSetForm,
) -> Result<OpId, UiError> {
    let stamp = ticket(shell)?;
    let reads = Arc::clone(&shell.reads);
    let ops = Arc::clone(&shell.ops);
    let context = shell.tool_context_later();
    let op_target = form.target.trim().to_string();
    let env = form.env;
    let title = format!("Set default environment · {}", env.trim());
    let listed = op_target.clone();
    let executor: Executor = Box::new(move |_reporter, cancel| {
        if !reads.foreground_ticket_valid(stamp) {
            return Err(CoreError::Cancelled);
        }
        cancel.check()?;
        let ctx = context();
        let named = TargetRef::named(&ctx, &op_target)?;
        let access = ClusterAccess::open(&ctx, &named, cancel)?;
        let (env, current_env, plan) = match env_set_prepare(&access, &env, cancel)? {
            CoreEnvPrepared::InvalidInput { detail } => {
                return Ok(Outcome::Completed {
                    result: super::to_json(&PlatformEnvSetPrepared::InvalidInput { detail }),
                });
            }
            CoreEnvPrepared::PlatformStackMissing => {
                return Ok(Outcome::Completed {
                    result: super::to_json(&PlatformEnvSetPrepared::PlatformStackMissing),
                });
            }
            CoreEnvPrepared::Ready {
                env,
                current_env,
                plan,
            } => (env, current_env, *plan),
        };
        if !reads.foreground_ticket_valid(stamp) {
            return Err(CoreError::Cancelled);
        }
        cancel.check()?;
        let view = hold_env_plan(&ops, &reads, stamp, cancel, plan, access)?;
        Ok(Outcome::Completed {
            result: super::to_json(&PlatformEnvSetPrepared::Ready {
                env,
                current_env,
                plan: view,
            }),
        })
    });
    shell
        .start_read(title, Some(listed), executor)
        .map_err(|e| e.to_ui())
}

fn hold_freeze_plan(
    ops: &Arc<OperationManager>,
    reads: &Arc<Registry>,
    stamp: u64,
    cancel: &CancellationToken,
    plan: Plan<PlatformFreezePayload>,
    access: ClusterAccess,
) -> apprafter_core::CoreResult<PlanView> {
    let parts = PlanParts {
        target: Some(plan.payload.target.name().to_owned()),
        changes: plan.changes.clone(),
        ..PlanParts::new(plan.class, plan.title.clone(), "freeze")
    };
    let entry_reads = Arc::clone(reads);
    let exec: Executor = Box::new(move |_reporter, cancel| {
        if !entry_reads.foreground_ticket_valid(stamp) {
            return Err(CoreError::Cancelled);
        }
        let executed = freeze_execute(&access, plan, cancel)?;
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

pub fn start_platform_freeze_prepare(
    shell: &Shell,
    form: PlatformFreezeForm,
) -> Result<OpId, UiError> {
    let stamp = ticket(shell)?;
    let reads = Arc::clone(&shell.reads);
    let ops = Arc::clone(&shell.ops);
    let context = shell.tool_context_later();
    let op_target = form.target.trim().to_string();
    let component = form.component;
    let version = form.version;
    let title = format!("Freeze component · {}", component.trim());
    let listed = op_target.clone();
    let executor: Executor = Box::new(move |_reporter, cancel| {
        if !reads.foreground_ticket_valid(stamp) {
            return Err(CoreError::Cancelled);
        }
        cancel.check()?;
        let ctx = context();
        let named = TargetRef::named(&ctx, &op_target)?;
        let access = ClusterAccess::open(&ctx, &named, cancel)?;
        let (component, version, resolved_from_cluster, plan) =
            match freeze_prepare(&access, &component, version.as_deref(), cancel)? {
                CoreFreezePrepared::InvalidInput { detail } => {
                    return Ok(Outcome::Completed {
                        result: super::to_json(&PlatformFreezePrepared::InvalidInput { detail }),
                    });
                }
                CoreFreezePrepared::PlatformStackMissing => {
                    return Ok(Outcome::Completed {
                        result: super::to_json(&PlatformFreezePrepared::PlatformStackMissing),
                    });
                }
                CoreFreezePrepared::VersionUnknown { component } => {
                    return Ok(Outcome::Completed {
                        result: super::to_json(&PlatformFreezePrepared::VersionUnknown {
                            component,
                        }),
                    });
                }
                CoreFreezePrepared::Ready {
                    component,
                    version,
                    resolved_from_cluster,
                    plan,
                } => (component, version, resolved_from_cluster, *plan),
            };
        if !reads.foreground_ticket_valid(stamp) {
            return Err(CoreError::Cancelled);
        }
        cancel.check()?;
        let view = hold_freeze_plan(&ops, &reads, stamp, cancel, plan, access)?;
        Ok(Outcome::Completed {
            result: super::to_json(&PlatformFreezePrepared::Ready {
                component,
                version,
                resolved_from_cluster,
                plan: view,
            }),
        })
    });
    shell
        .start_read(title, Some(listed), executor)
        .map_err(|e| e.to_ui())
}

fn hold_unfreeze_plan(
    ops: &Arc<OperationManager>,
    reads: &Arc<Registry>,
    stamp: u64,
    cancel: &CancellationToken,
    plan: Plan<PlatformUnfreezePayload>,
    access: ClusterAccess,
) -> apprafter_core::CoreResult<PlanView> {
    let parts = PlanParts {
        target: Some(plan.payload.target.name().to_owned()),
        changes: plan.changes.clone(),
        ..PlanParts::new(plan.class, plan.title.clone(), "unfreeze")
    };
    let entry_reads = Arc::clone(reads);
    let exec: Executor = Box::new(move |_reporter, cancel| {
        if !entry_reads.foreground_ticket_valid(stamp) {
            return Err(CoreError::Cancelled);
        }
        let executed = unfreeze_execute(&access, plan, cancel)?;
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

pub fn start_platform_unfreeze_prepare(
    shell: &Shell,
    form: PlatformUnfreezeForm,
) -> Result<OpId, UiError> {
    let stamp = ticket(shell)?;
    let reads = Arc::clone(&shell.reads);
    let ops = Arc::clone(&shell.ops);
    let context = shell.tool_context_later();
    let op_target = form.target.trim().to_string();
    let component = form.component;
    let title = format!("Unfreeze component · {}", component.trim());
    let listed = op_target.clone();
    let executor: Executor = Box::new(move |_reporter, cancel| {
        if !reads.foreground_ticket_valid(stamp) {
            return Err(CoreError::Cancelled);
        }
        cancel.check()?;
        let ctx = context();
        let named = TargetRef::named(&ctx, &op_target)?;
        let access = ClusterAccess::open(&ctx, &named, cancel)?;
        let (component, previous_pin, plan) = match unfreeze_prepare(&access, &component, cancel)? {
            CoreUnfreezePrepared::InvalidInput { detail } => {
                return Ok(Outcome::Completed {
                    result: super::to_json(&PlatformUnfreezePrepared::InvalidInput { detail }),
                });
            }
            CoreUnfreezePrepared::PlatformStackMissing => {
                return Ok(Outcome::Completed {
                    result: super::to_json(&PlatformUnfreezePrepared::PlatformStackMissing),
                });
            }
            CoreUnfreezePrepared::Ready {
                component,
                previous_pin,
                plan,
            } => (component, previous_pin, *plan),
        };
        if !reads.foreground_ticket_valid(stamp) {
            return Err(CoreError::Cancelled);
        }
        cancel.check()?;
        let view = hold_unfreeze_plan(&ops, &reads, stamp, cancel, plan, access)?;
        Ok(Outcome::Completed {
            result: super::to_json(&PlatformUnfreezePrepared::Ready {
                component,
                previous_pin,
                plan: view,
            }),
        })
    });
    shell
        .start_read(title, Some(listed), executor)
        .map_err(|e| e.to_ui())
}

fn hold_upgrade_plan(
    ops: &Arc<OperationManager>,
    reads: &Arc<Registry>,
    stamp: u64,
    cancel: &CancellationToken,
    plan: Plan<PlatformUpgradePayload>,
    access: ClusterAccess,
) -> apprafter_core::CoreResult<PlanView> {
    let parts = PlanParts {
        target: Some(plan.payload.target.name().to_owned()),
        changes: plan.changes.clone(),
        ..PlanParts::new(plan.class, plan.title.clone(), "upgrade")
    };
    let entry_reads = Arc::clone(reads);
    let exec: Executor = Box::new(move |reporter, cancel| {
        if !entry_reads.foreground_ticket_valid(stamp) {
            return Err(CoreError::Cancelled);
        }
        let executed = upgrade_execute(&access, plan, reporter, cancel)?;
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

pub fn start_platform_upgrade_prepare(
    shell: &Shell,
    form: PlatformUpgradeForm,
) -> Result<OpId, UiError> {
    let stamp = ticket(shell)?;
    let reads = Arc::clone(&shell.reads);
    let ops = Arc::clone(&shell.ops);
    let context = shell.tool_context_later();
    let op_target = form.target.trim().to_string();
    let to = form.to;
    let cached = form.cached;
    let title = match &to {
        Some(v) => format!("Upgrade platform · pin {}", v.trim()),
        None => "Upgrade platform · channel latest".to_string(),
    };
    let listed = op_target.clone();
    let executor: Executor = Box::new(move |_reporter, cancel| {
        if !reads.foreground_ticket_valid(stamp) {
            return Err(CoreError::Cancelled);
        }
        cancel.check()?;
        let ctx = context();
        let named = TargetRef::named(&ctx, &op_target)?;
        let access = ClusterAccess::open(&ctx, &named, cancel)?;
        let (to, cached, current_version, current_pin, plan) =
            match upgrade_prepare(&access, to.as_deref(), cached, cancel)? {
                CoreUpgradePrepared::InvalidInput { detail } => {
                    return Ok(Outcome::Completed {
                        result: super::to_json(&PlatformUpgradePrepared::InvalidInput { detail }),
                    });
                }
                CoreUpgradePrepared::PlatformStackMissing => {
                    return Ok(Outcome::Completed {
                        result: super::to_json(&PlatformUpgradePrepared::PlatformStackMissing),
                    });
                }
                CoreUpgradePrepared::Ready {
                    to,
                    cached,
                    current_version,
                    current_pin,
                    plan,
                } => (to, cached, current_version, current_pin, *plan),
            };
        if !reads.foreground_ticket_valid(stamp) {
            return Err(CoreError::Cancelled);
        }
        cancel.check()?;
        let view = hold_upgrade_plan(&ops, &reads, stamp, cancel, plan, access)?;
        Ok(Outcome::Completed {
            result: super::to_json(&PlatformUpgradePrepared::Ready {
                to,
                cached,
                current_version,
                current_pin,
                plan: view,
            }),
        })
    });
    shell
        .start_read(title, Some(listed), executor)
        .map_err(|e| e.to_ui())
}

fn hold_rescue_plan(
    ops: &Arc<OperationManager>,
    reads: &Arc<Registry>,
    stamp: u64,
    cancel: &CancellationToken,
    plan: Plan<RescuePayload>,
    ctx: apprafter_core::Context,
    access: ClusterAccess,
) -> apprafter_core::CoreResult<PlanView> {
    let parts = PlanParts {
        target: Some(plan.payload.target.name().to_owned()),
        changes: plan.changes.clone(),
        ..PlanParts::new(plan.class, plan.title.clone(), "rescue")
    };
    let entry_reads = Arc::clone(reads);
    let exec: Executor = Box::new(move |reporter, cancel| {
        if !entry_reads.foreground_ticket_valid(stamp) {
            return Err(CoreError::Cancelled);
        }
        let executed = rescue_execute(&ctx, &access, plan, reporter, cancel)?;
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

pub fn start_platform_rescue_prepare(
    shell: &Shell,
    form: PlatformRescueForm,
) -> Result<OpId, UiError> {
    let stamp = ticket(shell)?;
    let reads = Arc::clone(&shell.reads);
    let ops = Arc::clone(&shell.ops);
    let context = shell.tool_context_later();
    let op_target = form.target.trim().to_string();
    let title = format!("Rescue platform · {op_target}");
    let listed = op_target.clone();
    let executor: Executor = Box::new(move |_reporter, cancel| {
        if !reads.foreground_ticket_valid(stamp) {
            return Err(CoreError::Cancelled);
        }
        cancel.check()?;
        let ctx = context();
        let named = TargetRef::named(&ctx, &op_target)?;
        let access = ClusterAccess::open(&ctx, &named, cancel)?;
        let CoreRescuePrepared::Ready { target, tier, plan } =
            rescue_prepare(&ctx, &access, RescueOptions::default(), cancel)?;
        if !reads.foreground_ticket_valid(stamp) {
            return Err(CoreError::Cancelled);
        }
        cancel.check()?;
        let view = hold_rescue_plan(&ops, &reads, stamp, cancel, *plan, ctx, access)?;
        Ok(Outcome::Completed {
            result: super::to_json(&PlatformRescuePrepared::Ready {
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
