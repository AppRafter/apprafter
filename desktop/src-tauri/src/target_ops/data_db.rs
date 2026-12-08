// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! SharedDatabase prepare/execute native adapters (D.8a).

use std::sync::Arc;

use apprafter_core::cluster::ClusterAccess;
use apprafter_core::data::db::{
    DbCreatePayload, DbCreatePrepared as CoreCreatePrepared, DbCreateRequest, DbRemovePayload,
    DbRemovePrepared as CoreRemovePrepared,
};
use apprafter_core::{CancellationToken, CoreError, Outcome, TargetRef, UiError};
use apprafter_desktop_ipc::OpId;
pub use apprafter_desktop_ipc::{DbCreateForm, DbCreatePrepared, DbRemoveForm, DbRemovePrepared};

use crate::app::Shell;
use crate::ops::{Executor, OperationManager, PlanParts};
use crate::read_registry::Registry;

fn hold_create_plan(
    ops: &Arc<OperationManager>,
    reads: &Arc<Registry>,
    stamp: u64,
    cancel: &CancellationToken,
    plan: apprafter_core::Plan<DbCreatePayload>,
    access: ClusterAccess,
) -> apprafter_core::CoreResult<apprafter_desktop_ipc::PlanView> {
    let parts = PlanParts {
        target: Some(plan.payload.target.name().to_owned()),
        changes: plan.changes.clone(),
        ..PlanParts::new(plan.class, plan.title.clone(), "create")
    };
    let entry_reads = Arc::clone(reads);
    let exec: Executor = Box::new(move |_reporter, cancel| {
        if !entry_reads.foreground_ticket_valid(stamp) {
            return Err(CoreError::Cancelled);
        }
        let executed = access.data_db_create_execute(plan, cancel)?;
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

fn hold_remove_plan(
    ops: &Arc<OperationManager>,
    reads: &Arc<Registry>,
    stamp: u64,
    cancel: &CancellationToken,
    plan: apprafter_core::Plan<DbRemovePayload>,
    access: ClusterAccess,
) -> apprafter_core::CoreResult<apprafter_desktop_ipc::PlanView> {
    let parts = PlanParts {
        target: Some(plan.payload.target.name().to_owned()),
        changes: plan.changes.clone(),
        requires_gesture: true,
        ..PlanParts::new(plan.class, plan.title.clone(), "remove")
    };
    let entry_reads = Arc::clone(reads);
    let exec: Executor = Box::new(move |_reporter, cancel| {
        if !entry_reads.foreground_ticket_valid(stamp) {
            return Err(CoreError::Cancelled);
        }
        let executed = access.data_db_remove_execute(plan, cancel)?;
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

fn ticket(shell: &Shell) -> Result<u64, UiError> {
    shell.reads.foreground_ticket().map_err(|why| match why {
        crate::read_registry::JoinError::Refused(refused) => refused,
        crate::read_registry::JoinError::Closed | crate::read_registry::JoinError::Stale => {
            crate::read_commands::closed(shell)
        }
    })
}

pub fn start_db_create_prepare(shell: &Shell, form: DbCreateForm) -> Result<OpId, UiError> {
    let stamp = ticket(shell)?;
    let reads = Arc::clone(&shell.reads);
    let ops = Arc::clone(&shell.ops);
    let context = shell.tool_context_later();
    let op_target = form.target.trim().to_string();
    let title = format!(
        "Create shared database · {}/{}",
        form.namespace.trim(),
        form.name.trim()
    );
    let listed = op_target.clone();
    let req = DbCreateRequest {
        name: form.name,
        namespace: form.namespace,
        db_type: form.db_type,
        size: form.size,
        extensions: form.extensions,
        persistent: form.persistent,
    };
    let executor: Executor = Box::new(move |_reporter, cancel| {
        if !reads.foreground_ticket_valid(stamp) {
            return Err(CoreError::Cancelled);
        }
        cancel.check()?;
        let ctx = context();
        let named = TargetRef::named(&ctx, &op_target)?;
        let access = ClusterAccess::open(&ctx, &named, cancel)?;
        let plan = match access.data_db_create_prepare(&req, cancel)? {
            CoreCreatePrepared::Refused { why } => {
                return Ok(Outcome::Completed {
                    result: super::to_json(&DbCreatePrepared::Refused { why }),
                });
            }
            CoreCreatePrepared::Ready { plan } => *plan,
        };
        if !reads.foreground_ticket_valid(stamp) {
            return Err(CoreError::Cancelled);
        }
        cancel.check()?;
        let view = hold_create_plan(&ops, &reads, stamp, cancel, plan, access)?;
        Ok(Outcome::Completed {
            result: super::to_json(&DbCreatePrepared::Ready { plan: view }),
        })
    });
    shell
        .start_read(title, Some(listed), executor)
        .map_err(|e| e.to_ui())
}

pub fn start_db_remove_prepare(shell: &Shell, form: DbRemoveForm) -> Result<OpId, UiError> {
    let stamp = ticket(shell)?;
    let reads = Arc::clone(&shell.reads);
    let ops = Arc::clone(&shell.ops);
    let context = shell.tool_context_later();
    let op_target = form.target.trim().to_string();
    let namespace = form.namespace.trim().to_string();
    let name = form.name.trim().to_string();
    let title = format!("Remove shared database · {namespace}/{name}");
    let listed = op_target.clone();
    let executor: Executor = Box::new(move |_reporter, cancel| {
        if !reads.foreground_ticket_valid(stamp) {
            return Err(CoreError::Cancelled);
        }
        cancel.check()?;
        let ctx = context();
        let named = TargetRef::named(&ctx, &op_target)?;
        let access = ClusterAccess::open(&ctx, &named, cancel)?;
        let (detail, plan) = match access.data_db_remove_prepare(&namespace, &name, cancel)? {
            CoreRemovePrepared::Refused { why } => {
                return Ok(Outcome::Completed {
                    result: super::to_json(&DbRemovePrepared::Refused { why }),
                });
            }
            CoreRemovePrepared::Ready { detail, plan } => (*detail, *plan),
        };
        if !reads.foreground_ticket_valid(stamp) {
            return Err(CoreError::Cancelled);
        }
        cancel.check()?;
        let view = hold_remove_plan(&ops, &reads, stamp, cancel, plan, access)?;
        Ok(Outcome::Completed {
            result: super::to_json(&DbRemovePrepared::Ready { detail, plan: view }),
        })
    });
    shell
        .start_read(title, Some(listed), executor)
        .map_err(|e| e.to_ui())
}

#[cfg(all(test, unix))]
mod native_tests {
    use super::*;

    #[test]
    fn ticket_helper_compiles_with_expected_signatures() {
        let _ = std::any::type_name::<DbCreateForm>();
        let _ = std::any::type_name::<DbRemoveForm>();
    }
}
