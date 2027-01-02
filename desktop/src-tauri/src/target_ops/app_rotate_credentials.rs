// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! Native operation adapter for `app rotate-credentials` (WI-1253 / D.6).

use std::sync::Arc;

use apprafter_core::apps::rotate_credentials::{
    rotate_credentials_execute, rotate_credentials_prepare, RotateCredentialsPlanPayload,
    RotateCredentialsPrepared,
};
use apprafter_core::cluster::ClusterAccess;
use apprafter_core::{CancellationToken, CoreError, CoreResult, Outcome, Plan, TargetRef, UiError};
pub use apprafter_desktop_ipc::{AppRotateCredentialsForm, AppRotateCredentialsPrepared};
use apprafter_desktop_ipc::{OpId, PlanView};

use crate::app::Shell;
use crate::ops::{Executor, OperationManager, PlanParts};
use crate::read_registry::Registry;

const CONFIRM_VERB: &str = "rotate";

fn hold_plan(
    ops: &Arc<OperationManager>,
    reads: &Arc<Registry>,
    stamp: u64,
    cancel: &CancellationToken,
    plan: Plan<RotateCredentialsPlanPayload>,
    access: ClusterAccess,
) -> CoreResult<PlanView> {
    let parts = PlanParts {
        target: Some(plan.payload.target.name().to_owned()),
        changes: plan.changes.clone(),
        ..PlanParts::new(plan.class, plan.title.clone(), CONFIRM_VERB)
    };
    let entry_reads = Arc::clone(reads);
    let exec: Executor = Box::new(move |reporter, cancel| {
        if !entry_reads.foreground_ticket_valid(stamp) {
            return Err(CoreError::Cancelled);
        }
        let applied = rotate_credentials_execute(&access, plan, reporter, cancel)?;
        Ok(Outcome::Completed {
            result: super::to_json(&applied),
        })
    });
    let view = ops.register_plan(parts, exec);
    if !reads.foreground_ticket_valid(stamp) || cancel.check().is_err() {
        ops.discard(view.op_id);
        return Err(CoreError::Cancelled);
    }
    Ok(view)
}

pub fn start_app_rotate_credentials_prepare(
    shell: &Shell,
    form: AppRotateCredentialsForm,
) -> Result<OpId, UiError> {
    let stamp = shell.reads.foreground_ticket().map_err(|why| match why {
        crate::read_registry::JoinError::Refused(refused) => refused,
        crate::read_registry::JoinError::Closed | crate::read_registry::JoinError::Stale => {
            crate::read_commands::closed(shell)
        }
    })?;
    let reads = Arc::clone(&shell.reads);
    let ops = Arc::clone(&shell.ops);
    let context = shell.tool_context_later();
    let op_target = form.target.trim().to_string();
    let selected = form.registration.trim().to_string();
    let claim_filter = form
        .claim
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let listed = op_target.clone();
    let title = format!("Rotate credentials · {selected}");
    let executor: Executor = Box::new(move |_reporter, cancel| {
        if !reads.foreground_ticket_valid(stamp) {
            return Err(CoreError::Cancelled);
        }
        cancel.check()?;
        let ctx = context();
        cancel.check()?;
        let named = TargetRef::named(&ctx, &op_target)?;
        let access = ClusterAccess::open(&ctx, &named, cancel)?;
        let prepared =
            rotate_credentials_prepare(&access, &selected, claim_filter.as_deref(), cancel)?;
        let (registration, targets, plan) = match prepared {
            RotateCredentialsPrepared::Refused { why } => {
                return Ok(Outcome::Completed {
                    result: super::to_json(&AppRotateCredentialsPrepared::Refused { why }),
                });
            }
            RotateCredentialsPrepared::Ready {
                registration,
                targets,
                plan,
            } => (registration, targets, *plan),
        };
        if !reads.foreground_ticket_valid(stamp) {
            return Err(CoreError::Cancelled);
        }
        cancel.check()?;
        let view = hold_plan(&ops, &reads, stamp, cancel, plan, access)?;
        Ok(Outcome::Completed {
            result: super::to_json(&AppRotateCredentialsPrepared::Ready {
                registration,
                targets,
                plan: view,
            }),
        })
    });
    shell
        .start_read(title, Some(listed), executor)
        .map_err(|e| e.to_ui())
}
