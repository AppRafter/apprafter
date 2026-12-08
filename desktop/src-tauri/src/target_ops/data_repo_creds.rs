// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! SourceCredential prepare/execute native adapters (D.8d / WI-1197).

use std::sync::Arc;

use apprafter_core::cluster::ClusterAccess;
use apprafter_core::data::repo_creds::{
    RepoCredsAddPayload, RepoCredsAddPrepared as CoreAddPrepared, RepoCredsAddRequest,
    RepoCredsRemovePayload, RepoCredsRemovePrepared as CoreRemovePrepared,
    RepoCredsRotatePayload, RepoCredsRotatePrepared as CoreRotatePrepared,
    RepoCredsRotateRequest,
};
use apprafter_core::{CancellationToken, CoreError, Outcome, SecretString, TargetRef, UiError};
use apprafter_desktop_ipc::OpId;
pub use apprafter_desktop_ipc::{
    RepoCredsAddForm, RepoCredsAddPrepared, RepoCredsRemoveForm, RepoCredsRemovePrepared,
    RepoCredsRotateForm, RepoCredsRotatePrepared,
};
use zeroize::Zeroizing;

use crate::app::Shell;
use crate::ops::{Executor, OperationManager, PlanParts};
use crate::read_registry::Registry;

/// Plaintext token moved into `Zeroizing`/`SecretString` on entry before crossing to core.
pub struct ZeroizedRepoCredsAddInput {
    pub target: String,
    pub name: String,
    pub url_prefix: String,
    pub auth_type: String,
    pub username: String,
    pub token: SecretString,
    pub skip_validation: bool,
}

impl From<(RepoCredsAddForm, Zeroizing<String>)> for ZeroizedRepoCredsAddInput {
    fn from((form, token): (RepoCredsAddForm, Zeroizing<String>)) -> Self {
        Self {
            target: form.target,
            name: form.name,
            url_prefix: form.url_prefix,
            auth_type: form.auth_type,
            username: form.username,
            token: SecretString::from(token),
            skip_validation: form.skip_validation,
        }
    }
}

/// Plaintext rotated token moved into `Zeroizing`/`SecretString` on entry.
pub struct ZeroizedRepoCredsRotateInput {
    pub target: String,
    pub name: String,
    pub token: SecretString,
    pub skip_validation: bool,
}

impl From<(RepoCredsRotateForm, Zeroizing<String>)> for ZeroizedRepoCredsRotateInput {
    fn from((form, token): (RepoCredsRotateForm, Zeroizing<String>)) -> Self {
        Self {
            target: form.target,
            name: form.name,
            token: SecretString::from(token),
            skip_validation: form.skip_validation,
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

fn hold_add_plan(
    ops: &Arc<OperationManager>,
    reads: &Arc<Registry>,
    stamp: u64,
    cancel: &CancellationToken,
    plan: apprafter_core::Plan<RepoCredsAddPayload>,
    access: ClusterAccess,
) -> apprafter_core::CoreResult<apprafter_desktop_ipc::PlanView> {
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
        let executed = access.data_repo_creds_add_execute(plan, cancel)?;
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

fn hold_rotate_plan(
    ops: &Arc<OperationManager>,
    reads: &Arc<Registry>,
    stamp: u64,
    cancel: &CancellationToken,
    plan: apprafter_core::Plan<RepoCredsRotatePayload>,
    access: ClusterAccess,
) -> apprafter_core::CoreResult<apprafter_desktop_ipc::PlanView> {
    let parts = PlanParts {
        target: Some(plan.payload.target.name().to_owned()),
        changes: plan.changes.clone(),
        ..PlanParts::new(plan.class, plan.title.clone(), "rotate")
    };
    let entry_reads = Arc::clone(reads);
    let exec: Executor = Box::new(move |_reporter, cancel| {
        if !entry_reads.foreground_ticket_valid(stamp) {
            return Err(CoreError::Cancelled);
        }
        let executed = access.data_repo_creds_rotate_execute(plan, cancel)?;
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
    plan: apprafter_core::Plan<RepoCredsRemovePayload>,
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
        let executed = access.data_repo_creds_remove_execute(plan, cancel)?;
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

pub fn start_repo_creds_add_prepare(
    shell: &Shell,
    input: ZeroizedRepoCredsAddInput,
) -> Result<OpId, UiError> {
    let stamp = ticket(shell)?;
    let reads = Arc::clone(&shell.reads);
    let ops = Arc::clone(&shell.ops);
    let context = shell.tool_context_later();
    let op_target = input.target.trim().to_string();
    let title = format!("Add source credential · {}", input.name.trim());
    let listed = op_target.clone();
    let req = RepoCredsAddRequest {
        name: input.name,
        url_prefix: input.url_prefix,
        auth_type: input.auth_type,
        username: input.username,
        token: input.token,
        skip_validation: input.skip_validation,
    };
    let executor: Executor = Box::new(move |_reporter, cancel| {
        if !reads.foreground_ticket_valid(stamp) {
            return Err(CoreError::Cancelled);
        }
        cancel.check()?;
        let ctx = context();
        let named = TargetRef::named(&ctx, &op_target)?;
        let access = ClusterAccess::open(&ctx, &named, cancel)?;
        let (git_prefix, inferred_registry_host, plan) =
            match access.data_repo_creds_add_prepare(req, cancel)? {
                CoreAddPrepared::Refused { why } => {
                    return Ok(Outcome::Completed {
                        result: super::to_json(&RepoCredsAddPrepared::Refused { why }),
                    });
                }
                CoreAddPrepared::Ready {
                    git_prefix,
                    inferred_registry_host,
                    plan,
                } => (git_prefix, inferred_registry_host, *plan),
            };
        if !reads.foreground_ticket_valid(stamp) {
            return Err(CoreError::Cancelled);
        }
        cancel.check()?;
        let view = hold_add_plan(&ops, &reads, stamp, cancel, plan, access)?;
        Ok(Outcome::Completed {
            result: super::to_json(&RepoCredsAddPrepared::Ready {
                git_prefix,
                inferred_registry_host,
                plan: view,
            }),
        })
    });
    shell
        .start_read(title, Some(listed), executor)
        .map_err(|e| e.to_ui())
}

pub fn start_repo_creds_rotate_prepare(
    shell: &Shell,
    input: ZeroizedRepoCredsRotateInput,
) -> Result<OpId, UiError> {
    let stamp = ticket(shell)?;
    let reads = Arc::clone(&shell.reads);
    let ops = Arc::clone(&shell.ops);
    let context = shell.tool_context_later();
    let op_target = input.target.trim().to_string();
    let title = format!("Rotate source credential · {}", input.name.trim());
    let listed = op_target.clone();
    let req = RepoCredsRotateRequest {
        name: input.name,
        token: input.token,
        skip_validation: input.skip_validation,
    };
    let executor: Executor = Box::new(move |_reporter, cancel| {
        if !reads.foreground_ticket_valid(stamp) {
            return Err(CoreError::Cancelled);
        }
        cancel.check()?;
        let ctx = context();
        let named = TargetRef::named(&ctx, &op_target)?;
        let access = ClusterAccess::open(&ctx, &named, cancel)?;
        let plan = match access.data_repo_creds_rotate_prepare(req, cancel)? {
            CoreRotatePrepared::Refused { why } => {
                return Ok(Outcome::Completed {
                    result: super::to_json(&RepoCredsRotatePrepared::Refused { why }),
                });
            }
            CoreRotatePrepared::Ready { plan } => *plan,
        };
        if !reads.foreground_ticket_valid(stamp) {
            return Err(CoreError::Cancelled);
        }
        cancel.check()?;
        let view = hold_rotate_plan(&ops, &reads, stamp, cancel, plan, access)?;
        Ok(Outcome::Completed {
            result: super::to_json(&RepoCredsRotatePrepared::Ready { plan: view }),
        })
    });
    shell
        .start_read(title, Some(listed), executor)
        .map_err(|e| e.to_ui())
}

pub fn start_repo_creds_remove_prepare(
    shell: &Shell,
    form: RepoCredsRemoveForm,
) -> Result<OpId, UiError> {
    let stamp = ticket(shell)?;
    let reads = Arc::clone(&shell.reads);
    let ops = Arc::clone(&shell.ops);
    let context = shell.tool_context_later();
    let op_target = form.target.trim().to_string();
    let name = form.name.trim().to_string();
    let title = format!("Remove source credential · {name}");
    let listed = op_target.clone();
    let executor: Executor = Box::new(move |_reporter, cancel| {
        if !reads.foreground_ticket_valid(stamp) {
            return Err(CoreError::Cancelled);
        }
        cancel.check()?;
        let ctx = context();
        let named = TargetRef::named(&ctx, &op_target)?;
        let access = ClusterAccess::open(&ctx, &named, cancel)?;
        let plan = match access.data_repo_creds_remove_prepare(&name, form.force, cancel)? {
            CoreRemovePrepared::Refused { why } => {
                return Ok(Outcome::Completed {
                    result: super::to_json(&RepoCredsRemovePrepared::Refused { why }),
                });
            }
            CoreRemovePrepared::Ready { plan } => *plan,
        };
        if !reads.foreground_ticket_valid(stamp) {
            return Err(CoreError::Cancelled);
        }
        cancel.check()?;
        let view = hold_remove_plan(&ops, &reads, stamp, cancel, plan, access)?;
        Ok(Outcome::Completed {
            result: super::to_json(&RepoCredsRemovePrepared::Ready { plan: view }),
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
        let _ = std::any::type_name::<ZeroizedRepoCredsAddInput>();
        let _ = std::any::type_name::<ZeroizedRepoCredsRotateInput>();
        let _ = std::any::type_name::<RepoCredsRemoveForm>();
    }
}
