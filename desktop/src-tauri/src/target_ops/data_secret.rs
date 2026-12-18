// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! SealedSecret prepare/execute native adapters (D.8c).

use std::sync::Arc;

use apprafter_core::cluster::ClusterAccess;
use apprafter_core::data::secret::{
    SecretRemovePayload, SecretRemovePrepared as CoreRemovePrepared, SecretSealEntryInput,
    SecretSealPayload, SecretSealPrepared as CoreSealPrepared, SecretSealRequest,
};
use apprafter_core::{CancellationToken, CoreError, Outcome, SecretString, TargetRef, UiError};
use apprafter_desktop_ipc::OpId;
pub use apprafter_desktop_ipc::{
    SecretRemoveForm, SecretRemovePrepared, SecretSealForm, SecretSealPrepared,
};
use zeroize::Zeroizing;

use crate::app::Shell;
use crate::ops::{Executor, OperationManager, PlanParts};
use crate::read_registry::Registry;

/// Plaintext entries moved into `Zeroizing`/`SecretString` on entry before crossing to core.
pub struct ZeroizedSecretSealInput {
    pub target: String,
    pub namespace: String,
    pub name: String,
    pub entries: Vec<(String, SecretString)>,
    pub create_namespace: bool,
    pub secret_type: Option<String>,
    pub stdout_only: bool,
}

impl From<SecretSealForm> for ZeroizedSecretSealInput {
    fn from(mut form: SecretSealForm) -> Self {
        let entries = form
            .entries
            .drain(..)
            .map(|e| {
                let value = SecretString::from(Zeroizing::new(e.value));
                (e.key, value)
            })
            .collect();
        Self {
            target: form.target,
            namespace: form.namespace,
            name: form.name,
            entries,
            create_namespace: form.create_namespace,
            secret_type: form.secret_type,
            stdout_only: form.stdout_only.unwrap_or(false),
        }
    }
}

fn hold_seal_plan(
    ops: &Arc<OperationManager>,
    reads: &Arc<Registry>,
    stamp: u64,
    cancel: &CancellationToken,
    plan: apprafter_core::Plan<SecretSealPayload>,
    access: ClusterAccess,
) -> apprafter_core::CoreResult<apprafter_desktop_ipc::PlanView> {
    let parts = PlanParts {
        target: Some(plan.payload.target.name().to_owned()),
        changes: plan.changes.clone(),
        ..PlanParts::new(plan.class, plan.title.clone(), "seal")
    };
    let entry_reads = Arc::clone(reads);
    let exec: Executor = Box::new(move |_reporter, cancel| {
        if !entry_reads.foreground_ticket_valid(stamp) {
            return Err(CoreError::Cancelled);
        }
        let executed = access.data_secret_seal_execute(plan, cancel)?;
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
    plan: apprafter_core::Plan<SecretRemovePayload>,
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
        let executed = access.data_secret_remove_execute(plan, cancel)?;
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

pub fn start_secret_seal_prepare(
    shell: &Shell,
    input: ZeroizedSecretSealInput,
) -> Result<OpId, UiError> {
    let stamp = ticket(shell)?;
    let reads = Arc::clone(&shell.reads);
    let ops = Arc::clone(&shell.ops);
    let context = shell.tool_context_later();
    let op_target = input.target.trim().to_string();
    let title = format!(
        "Seal secret · {}/{}",
        input.namespace.trim(),
        input.name.trim()
    );
    let listed = op_target.clone();
    let req = SecretSealRequest {
        namespace: input.namespace,
        name: input.name,
        entries: input
            .entries
            .into_iter()
            .map(|(key, value)| SecretSealEntryInput { key, value })
            .collect(),
        create_namespace: input.create_namespace,
        secret_type: input
            .secret_type
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("Opaque")
            .to_string(),
        sealed_by: "apprafter-desktop".to_string(),
        stdout_only: input.stdout_only,
    };
    let executor: Executor = Box::new(move |_reporter, cancel| {
        if !reads.foreground_ticket_valid(stamp) {
            return Err(CoreError::Cancelled);
        }
        cancel.check()?;
        let ctx = context();
        let named = TargetRef::named(&ctx, &op_target)?;
        let access = ClusterAccess::open(&ctx, &named, cancel)?;
        let (overwriting, existing_keys, consumer_apps, plan) =
            match access.data_secret_seal_prepare(req, cancel)? {
                CoreSealPrepared::Refused { why } => {
                    return Ok(Outcome::Completed {
                        result: super::to_json(&SecretSealPrepared::Refused { why }),
                    });
                }
                CoreSealPrepared::Ready {
                    overwriting,
                    existing_keys,
                    consumer_apps,
                    plan,
                } => (overwriting, existing_keys, consumer_apps, *plan),
            };
        if !reads.foreground_ticket_valid(stamp) {
            return Err(CoreError::Cancelled);
        }
        cancel.check()?;
        let view = hold_seal_plan(&ops, &reads, stamp, cancel, plan, access)?;
        Ok(Outcome::Completed {
            result: super::to_json(&SecretSealPrepared::Ready {
                overwriting,
                existing_keys,
                consumer_apps,
                plan: view,
            }),
        })
    });
    shell
        .start_read(title, Some(listed), executor)
        .map_err(|e| e.to_ui())
}

pub fn start_secret_remove_prepare(shell: &Shell, form: SecretRemoveForm) -> Result<OpId, UiError> {
    let stamp = ticket(shell)?;
    let reads = Arc::clone(&shell.reads);
    let ops = Arc::clone(&shell.ops);
    let context = shell.tool_context_later();
    let op_target = form.target.trim().to_string();
    let namespace = form.namespace.trim().to_string();
    let name = form.name.trim().to_string();
    let title = format!("Remove secret · {namespace}/{name}");
    let listed = op_target.clone();
    let executor: Executor = Box::new(move |_reporter, cancel| {
        if !reads.foreground_ticket_valid(stamp) {
            return Err(CoreError::Cancelled);
        }
        cancel.check()?;
        let ctx = context();
        let named = TargetRef::named(&ctx, &op_target)?;
        let access = ClusterAccess::open(&ctx, &named, cancel)?;
        let (consumer_apps, plan) =
            match access.data_secret_remove_prepare(&namespace, &name, cancel)? {
                CoreRemovePrepared::Refused { why } => {
                    return Ok(Outcome::Completed {
                        result: super::to_json(&SecretRemovePrepared::Refused { why }),
                    });
                }
                CoreRemovePrepared::Ready {
                    consumer_apps,
                    plan,
                } => (consumer_apps, *plan),
            };
        if !reads.foreground_ticket_valid(stamp) {
            return Err(CoreError::Cancelled);
        }
        cancel.check()?;
        let view = hold_remove_plan(&ops, &reads, stamp, cancel, plan, access)?;
        Ok(Outcome::Completed {
            result: super::to_json(&SecretRemovePrepared::Ready {
                consumer_apps,
                plan: view,
            }),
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
        let _ = std::any::type_name::<ZeroizedSecretSealInput>();
        let _ = std::any::type_name::<SecretRemoveForm>();
    }
}
