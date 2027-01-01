// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! Backups, export, and restore native operation adapters (D.11 / WI-1207).
//!
//! Secret strings from [`BackupCredsInput`] enter [`ZeroizedBackupCreds`] and
//! [`BackupCredentials`] (`SecretString`) on entry, are zeroized on drop, and are
//! never serialized back in any prepared view or operation summary.

use std::path::PathBuf;
use std::sync::Arc;

use apprafter_core::backup::{
    check_execute, check_prepare, create_execute, create_prepare, disable_execute, disable_prepare,
    enable_execute, enable_prepare, export_execute, export_prepare, list_snapshots, prune_execute,
    prune_prepare, restore_execute_with_context, restore_prepare_with_context, run_execute,
    run_prepare, set_execute, set_prepare, show_snapshot, unlock_execute, unlock_prepare,
    BackupCheckPayload, BackupCheckPrepared as CoreCheckPrepared, BackupCreatePayload,
    BackupCreatePrepared as CoreCreatePrepared, BackupCreateRequest, BackupCredentials,
    BackupDisablePayload, BackupDisablePrepared as CoreDisablePrepared, BackupEnablePayload,
    BackupEnablePrepared as CoreEnablePrepared, BackupEnableRequest, BackupExportPayload,
    BackupExportPrepared as CoreExportPrepared, BackupExportRequest, BackupListRequest,
    BackupPrunePayload, BackupPrunePrepared as CorePrunePrepared, BackupPruneRequest,
    BackupRestorePayload, BackupRestorePrepared as CoreRestorePrepared, BackupRestoreRequest,
    BackupRunPayload, BackupRunPrepared as CoreRunPrepared, BackupRunRequest, BackupSetPayload,
    BackupSetPrepared as CoreSetPrepared, BackupUnlockPayload,
    BackupUnlockPrepared as CoreUnlockPrepared,
};
use apprafter_core::cluster::ClusterAccess;
use apprafter_core::{
    CancellationToken, CoreError, Outcome, Plan, SecretString, TargetRef, UiError,
};
use apprafter_desktop_ipc::{
    BackupCheckForm, BackupCheckPrepared, BackupCreateForm, BackupCreatePrepared, BackupCredsInput,
    BackupDisableForm, BackupDisablePrepared, BackupEnableForm, BackupEnablePrepared,
    BackupExportForm, BackupExportPrepared, BackupListForm, BackupPruneForm, BackupPrunePrepared,
    BackupRestoreForm, BackupRestorePrepared, BackupRunForm, BackupRunPrepared, BackupSetForm,
    BackupSetPrepared, BackupShowForm, BackupUnlockForm, BackupUnlockPrepared, OpId, PlanView,
};
use zeroize::Zeroizing;

use crate::app::Shell;
use crate::ops::{Executor, OperationManager, PlanParts};
use crate::read_registry::Registry;

/// Zeroized native holder converting raw IPC [`BackupCredsInput`] into [`BackupCredentials`].
#[derive(Default)]
pub struct ZeroizedBackupCreds {
    passphrase: Option<Zeroizing<String>>,
    s3_access_key_id: Option<Zeroizing<String>>,
    s3_secret_access_key: Option<Zeroizing<String>>,
    s3_region: Option<Zeroizing<String>>,
    credential_file: Option<PathBuf>,
}

impl ZeroizedBackupCreds {
    pub fn from_input(input: BackupCredsInput) -> Self {
        fn clean_secret(s: Option<String>) -> Option<Zeroizing<String>> {
            s.map(Zeroizing::new).filter(|z| !z.trim().is_empty())
        }
        Self {
            passphrase: clean_secret(input.passphrase),
            s3_access_key_id: clean_secret(input.s3_access_key_id),
            s3_secret_access_key: clean_secret(input.s3_secret_access_key),
            s3_region: clean_secret(input.s3_region),
            credential_file: input
                .credential_file
                .map(|p| p.trim().to_string())
                .filter(|p| !p.is_empty())
                .map(PathBuf::from),
        }
    }

    pub fn into_core(self) -> BackupCredentials {
        BackupCredentials {
            passphrase: self.passphrase.map(SecretString::from),
            s3_access_key_id: self.s3_access_key_id.map(SecretString::from),
            s3_secret_access_key: self.s3_secret_access_key.map(SecretString::from),
            s3_region: self.s3_region.map(SecretString::from),
            credential_file: self.credential_file,
        }
    }
}

fn convert_creds(input: Option<BackupCredsInput>) -> Option<BackupCredentials> {
    input.map(|raw| ZeroizedBackupCreds::from_input(raw).into_core())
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
fn hold_plan<P, T>(
    ops: &Arc<OperationManager>,
    reads: &Arc<Registry>,
    stamp: u64,
    cancel: &CancellationToken,
    plan: Plan<P>,
    target: String,
    access: ClusterAccess,
    execute: impl FnOnce(
            &ClusterAccess,
            Plan<P>,
            &dyn apprafter_core::Reporter,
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
        target: Some(target),
        changes: plan.changes.clone(),
        ..PlanParts::new(plan.class, plan.title.clone(), "apply")
    };
    let entry_reads = Arc::clone(reads);
    let exec: Executor = Box::new(move |reporter, cancel| {
        if !entry_reads.foreground_ticket_valid(stamp) {
            return Err(CoreError::Cancelled);
        }
        let executed = execute(&access, plan, reporter, cancel)?;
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

fn hold_restore_plan(
    ops: &Arc<OperationManager>,
    reads: &Arc<Registry>,
    stamp: u64,
    cancel: &CancellationToken,
    plan: Plan<BackupRestorePayload>,
    dest_target: String,
    exec_ctx: apprafter_core::Context,
) -> apprafter_core::CoreResult<PlanView> {
    let parts = PlanParts {
        target: Some(dest_target),
        changes: plan.changes.clone(),
        requires_gesture: true,
        ..PlanParts::new(plan.class, plan.title.clone(), "restore")
    };
    let entry_reads = Arc::clone(reads);
    let exec: Executor = Box::new(move |reporter, cancel| {
        if !entry_reads.foreground_ticket_valid(stamp) {
            return Err(CoreError::Cancelled);
        }
        let executed = restore_execute_with_context(&exec_ctx, plan, reporter, cancel)?;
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

pub fn start_backup_list(
    shell: &Shell,
    form: BackupListForm,
    creds: Option<BackupCredsInput>,
) -> Result<OpId, UiError> {
    let stamp = ticket(shell)?;
    let reads = Arc::clone(&shell.reads);
    let context = shell.tool_context_later();
    let op_target = form.target.trim().to_string();
    let req = BackupListRequest {
        source: form.source,
        details: form.details,
        all_clusters: form.all_clusters,
        raw: false,
    };
    let creds = convert_creds(creds);
    let title = format!("List backup snapshots · {op_target}");
    let listed = op_target.clone();
    let executor: Executor = Box::new(move |reporter, cancel| {
        if !reads.foreground_ticket_valid(stamp) {
            return Err(CoreError::Cancelled);
        }
        cancel.check()?;
        let ctx = context();
        let named = TargetRef::named(&ctx, &op_target)?;
        let access = ClusterAccess::open(&ctx, &named, cancel)?;
        let report = list_snapshots(&access, &req, creds.as_ref(), reporter, cancel)?;
        Ok(Outcome::Completed {
            result: super::to_json(&report),
        })
    });
    shell
        .start_read(title, Some(listed), executor)
        .map_err(|e| e.to_ui())
}

pub fn start_backup_show(
    shell: &Shell,
    form: BackupShowForm,
    creds: Option<BackupCredsInput>,
) -> Result<OpId, UiError> {
    let stamp = ticket(shell)?;
    let reads = Arc::clone(&shell.reads);
    let context = shell.tool_context_later();
    let op_target = form.target.trim().to_string();
    let source = form.source;
    let snapshot = form.snapshot;
    let creds = convert_creds(creds);
    let snap_label = snapshot
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("latest")
        .to_string();
    let title = format!("Inspect snapshot {snap_label} · {op_target}");
    let listed = op_target.clone();
    let executor: Executor = Box::new(move |reporter, cancel| {
        if !reads.foreground_ticket_valid(stamp) {
            return Err(CoreError::Cancelled);
        }
        cancel.check()?;
        let ctx = context();
        let named = TargetRef::named(&ctx, &op_target)?;
        let access = ClusterAccess::open(&ctx, &named, cancel)?;
        let detail = show_snapshot(
            &access,
            &source,
            snapshot.as_deref(),
            creds.as_ref(),
            reporter,
            cancel,
        )?;
        Ok(Outcome::Completed {
            result: super::to_json(&detail),
        })
    });
    shell
        .start_read(title, Some(listed), executor)
        .map_err(|e| e.to_ui())
}

pub fn start_backup_enable_prepare(
    shell: &Shell,
    form: BackupEnableForm,
    creds: Option<BackupCredsInput>,
) -> Result<OpId, UiError> {
    let stamp = ticket(shell)?;
    let reads = Arc::clone(&shell.reads);
    let ops = Arc::clone(&shell.ops);
    let context = shell.tool_context_later();
    let op_target = form.target.trim().to_string();
    let creds = convert_creds(creds);
    let req = BackupEnableRequest {
        bucket: form.bucket,
        endpoint: form.endpoint,
        prefix: form.prefix,
        credential_name: form.credential_name,
        cluster_name: form.cluster_name,
        at: form.at,
        check: form.check,
        timezone: form.timezone,
        keep_daily: form.keep_daily,
        keep_weekly: form.keep_weekly,
        keep_monthly: form.keep_monthly,
        enforce: form.enforce,
        staging_mode: form.staging_mode,
        failure_webhook: form.failure_webhook,
        i_have_saved_credentials: form.i_have_saved_credentials,
        run_initial_backup: form.run_initial_backup,
    };
    let title = format!("Enable scheduled backups · {op_target}");
    let listed = op_target.clone();
    let executor: Executor = Box::new(move |_reporter, cancel| {
        if !reads.foreground_ticket_valid(stamp) {
            return Err(CoreError::Cancelled);
        }
        cancel.check()?;
        let ctx = context();
        let named = TargetRef::named(&ctx, &op_target)?;
        let access = ClusterAccess::open(&ctx, &named, cancel)?;
        let out = match enable_prepare(&access, &req, creds.as_ref(), cancel)? {
            CoreEnablePrepared::Refused { why } => BackupEnablePrepared::Refused { why },
            CoreEnablePrepared::Ready {
                bucket,
                credential_secret,
                will_seal_secret,
                schedule_human,
                check_schedule_human,
                plan,
            } => {
                if !reads.foreground_ticket_valid(stamp) {
                    return Err(CoreError::Cancelled);
                }
                cancel.check()?;
                let p: Box<Plan<BackupEnablePayload>> = plan;
                let target_name = p.payload.target.name().to_owned();
                let view = hold_plan(
                    &ops,
                    &reads,
                    stamp,
                    cancel,
                    *p,
                    target_name,
                    access,
                    enable_execute,
                )?;
                BackupEnablePrepared::Ready {
                    bucket,
                    credential_secret,
                    will_seal_secret,
                    schedule_human,
                    check_schedule_human,
                    plan: view,
                }
            }
        };
        Ok(Outcome::Completed {
            result: super::to_json(&out),
        })
    });
    shell
        .start_read(title, Some(listed), executor)
        .map_err(|e| e.to_ui())
}

pub fn start_backup_disable_prepare(
    shell: &Shell,
    form: BackupDisableForm,
) -> Result<OpId, UiError> {
    let stamp = ticket(shell)?;
    let reads = Arc::clone(&shell.reads);
    let ops = Arc::clone(&shell.ops);
    let context = shell.tool_context_later();
    let op_target = form.target.trim().to_string();
    let title = format!("Disable scheduled backups · {op_target}");
    let listed = op_target.clone();
    let executor: Executor = Box::new(move |_reporter, cancel| {
        if !reads.foreground_ticket_valid(stamp) {
            return Err(CoreError::Cancelled);
        }
        cancel.check()?;
        let ctx = context();
        let named = TargetRef::named(&ctx, &op_target)?;
        let access = ClusterAccess::open(&ctx, &named, cancel)?;
        let out = match disable_prepare(&access, cancel)? {
            CoreDisablePrepared::Refused { why } => BackupDisablePrepared::Refused { why },
            CoreDisablePrepared::Ready { bucket, plan } => {
                if !reads.foreground_ticket_valid(stamp) {
                    return Err(CoreError::Cancelled);
                }
                cancel.check()?;
                let p: Box<Plan<BackupDisablePayload>> = plan;
                let target_name = p.payload.target.name().to_owned();
                let view = hold_plan(
                    &ops,
                    &reads,
                    stamp,
                    cancel,
                    *p,
                    target_name,
                    access,
                    |acc, pl, _rep, c| disable_execute(acc, pl, c),
                )?;
                BackupDisablePrepared::Ready { bucket, plan: view }
            }
        };
        Ok(Outcome::Completed {
            result: super::to_json(&out),
        })
    });
    shell
        .start_read(title, Some(listed), executor)
        .map_err(|e| e.to_ui())
}

pub fn start_backup_set_prepare(shell: &Shell, form: BackupSetForm) -> Result<OpId, UiError> {
    let stamp = ticket(shell)?;
    let reads = Arc::clone(&shell.reads);
    let ops = Arc::clone(&shell.ops);
    let context = shell.tool_context_later();
    let op_target = form.target.trim().to_string();
    let key = form.key;
    let value = form.value;
    let title = format!("Update backup setting {key} · {op_target}");
    let listed = op_target.clone();
    let executor: Executor = Box::new(move |_reporter, cancel| {
        if !reads.foreground_ticket_valid(stamp) {
            return Err(CoreError::Cancelled);
        }
        cancel.check()?;
        let ctx = context();
        let named = TargetRef::named(&ctx, &op_target)?;
        let access = ClusterAccess::open(&ctx, &named, cancel)?;
        let out = match set_prepare(&access, &key, &value, cancel)? {
            CoreSetPrepared::Refused { why } => BackupSetPrepared::Refused { why },
            CoreSetPrepared::Ready { key, value, plan } => {
                if !reads.foreground_ticket_valid(stamp) {
                    return Err(CoreError::Cancelled);
                }
                cancel.check()?;
                let p: Box<Plan<BackupSetPayload>> = plan;
                let target_name = p.payload.target.name().to_owned();
                let view = hold_plan(
                    &ops,
                    &reads,
                    stamp,
                    cancel,
                    *p,
                    target_name,
                    access,
                    |acc, pl, _rep, c| set_execute(acc, pl, c),
                )?;
                BackupSetPrepared::Ready {
                    key,
                    value,
                    plan: view,
                }
            }
        };
        Ok(Outcome::Completed {
            result: super::to_json(&out),
        })
    });
    shell
        .start_read(title, Some(listed), executor)
        .map_err(|e| e.to_ui())
}

pub fn start_backup_run_prepare(shell: &Shell, form: BackupRunForm) -> Result<OpId, UiError> {
    let stamp = ticket(shell)?;
    let reads = Arc::clone(&shell.reads);
    let ops = Arc::clone(&shell.ops);
    let context = shell.tool_context_later();
    let op_target = form.target.trim().to_string();
    let req = BackupRunRequest {
        wait: form.wait,
        timeout_minutes: form.timeout_minutes,
    };
    let title = format!("Run scheduled backup now · {op_target}");
    let listed = op_target.clone();
    let executor: Executor = Box::new(move |_reporter, cancel| {
        if !reads.foreground_ticket_valid(stamp) {
            return Err(CoreError::Cancelled);
        }
        cancel.check()?;
        let ctx = context();
        let named = TargetRef::named(&ctx, &op_target)?;
        let access = ClusterAccess::open(&ctx, &named, cancel)?;
        let out = match run_prepare(&access, &req, cancel)? {
            CoreRunPrepared::Refused { why } => BackupRunPrepared::Refused { why },
            CoreRunPrepared::Ready {
                suspended_schedule,
                wait,
                timeout_minutes,
                plan,
            } => {
                if !reads.foreground_ticket_valid(stamp) {
                    return Err(CoreError::Cancelled);
                }
                cancel.check()?;
                let p: Box<Plan<BackupRunPayload>> = plan;
                let target_name = p.payload.target.name().to_owned();
                let view = hold_plan(
                    &ops,
                    &reads,
                    stamp,
                    cancel,
                    *p,
                    target_name,
                    access,
                    run_execute,
                )?;
                BackupRunPrepared::Ready {
                    suspended_schedule,
                    wait,
                    timeout_minutes,
                    plan: view,
                }
            }
        };
        Ok(Outcome::Completed {
            result: super::to_json(&out),
        })
    });
    shell
        .start_read(title, Some(listed), executor)
        .map_err(|e| e.to_ui())
}

pub fn start_backup_create_prepare(
    shell: &Shell,
    form: BackupCreateForm,
    creds: Option<BackupCredsInput>,
) -> Result<OpId, UiError> {
    let stamp = ticket(shell)?;
    let reads = Arc::clone(&shell.reads);
    let ops = Arc::clone(&shell.ops);
    let context = shell.tool_context_later();
    let op_target = form.target.trim().to_string();
    let creds = convert_creds(creds);
    let req = BackupCreateRequest {
        namespaces: form.namespaces,
        select: form.select,
        repo: form.repo,
        staging_mode: form.staging_mode,
    };
    let title = format!("Create on-demand backup · {op_target}");
    let listed = op_target.clone();
    let executor: Executor = Box::new(move |_reporter, cancel| {
        if !reads.foreground_ticket_valid(stamp) {
            return Err(CoreError::Cancelled);
        }
        cancel.check()?;
        let ctx = context();
        let named = TargetRef::named(&ctx, &op_target)?;
        let access = ClusterAccess::open(&ctx, &named, cancel)?;
        let out = match create_prepare(&access, &req, creds.as_ref(), cancel)? {
            CoreCreatePrepared::Refused { why } => BackupCreatePrepared::Refused { why },
            CoreCreatePrepared::Ready {
                repo,
                namespaces,
                plan,
            } => {
                if !reads.foreground_ticket_valid(stamp) {
                    return Err(CoreError::Cancelled);
                }
                cancel.check()?;
                let p: Box<Plan<BackupCreatePayload>> = plan;
                let target_name = p.payload.target.name().to_owned();
                let view = hold_plan(
                    &ops,
                    &reads,
                    stamp,
                    cancel,
                    *p,
                    target_name,
                    access,
                    create_execute,
                )?;
                BackupCreatePrepared::Ready {
                    repo,
                    namespaces,
                    plan: view,
                }
            }
        };
        Ok(Outcome::Completed {
            result: super::to_json(&out),
        })
    });
    shell
        .start_read(title, Some(listed), executor)
        .map_err(|e| e.to_ui())
}

pub fn start_backup_export_prepare(shell: &Shell, form: BackupExportForm) -> Result<OpId, UiError> {
    let stamp = ticket(shell)?;
    let reads = Arc::clone(&shell.reads);
    let ops = Arc::clone(&shell.ops);
    let context = shell.tool_context_later();
    let op_target = form.target.trim().to_string();
    let req = BackupExportRequest {
        namespaces: form.namespaces,
        select: form.select,
        out_dir: form.out_dir,
    };
    let title = format!("Export unencrypted snapshot · {op_target}");
    let listed = op_target.clone();
    let executor: Executor = Box::new(move |_reporter, cancel| {
        if !reads.foreground_ticket_valid(stamp) {
            return Err(CoreError::Cancelled);
        }
        cancel.check()?;
        let ctx = context();
        let named = TargetRef::named(&ctx, &op_target)?;
        let access = ClusterAccess::open(&ctx, &named, cancel)?;
        let out = match export_prepare(&access, &req, cancel)? {
            CoreExportPrepared::Refused { why } => BackupExportPrepared::Refused { why },
            CoreExportPrepared::Ready {
                out_dir,
                namespaces,
                plan,
            } => {
                if !reads.foreground_ticket_valid(stamp) {
                    return Err(CoreError::Cancelled);
                }
                cancel.check()?;
                let p: Box<Plan<BackupExportPayload>> = plan;
                let target_name = p.payload.target.name().to_owned();
                let view = hold_plan(
                    &ops,
                    &reads,
                    stamp,
                    cancel,
                    *p,
                    target_name,
                    access,
                    export_execute,
                )?;
                BackupExportPrepared::Ready {
                    out_dir,
                    namespaces,
                    plan: view,
                }
            }
        };
        Ok(Outcome::Completed {
            result: super::to_json(&out),
        })
    });
    shell
        .start_read(title, Some(listed), executor)
        .map_err(|e| e.to_ui())
}

pub fn start_backup_check_prepare(
    shell: &Shell,
    form: BackupCheckForm,
    creds: Option<BackupCredsInput>,
) -> Result<OpId, UiError> {
    let stamp = ticket(shell)?;
    let reads = Arc::clone(&shell.reads);
    let ops = Arc::clone(&shell.ops);
    let context = shell.tool_context_later();
    let op_target = form.target.trim().to_string();
    let source = form.source;
    let read_data = form.read_data;
    let creds = convert_creds(creds);
    let title = format!("Verify backup repository · {op_target}");
    let listed = op_target.clone();
    let executor: Executor = Box::new(move |_reporter, cancel| {
        if !reads.foreground_ticket_valid(stamp) {
            return Err(CoreError::Cancelled);
        }
        cancel.check()?;
        let ctx = context();
        let named = TargetRef::named(&ctx, &op_target)?;
        let access = ClusterAccess::open(&ctx, &named, cancel)?;
        let out = match check_prepare(&access, &source, read_data, creds.as_ref(), cancel)? {
            CoreCheckPrepared::Refused { why } => BackupCheckPrepared::Refused { why },
            CoreCheckPrepared::Ready {
                repo,
                read_data,
                plan,
            } => {
                if !reads.foreground_ticket_valid(stamp) {
                    return Err(CoreError::Cancelled);
                }
                cancel.check()?;
                let p: Box<Plan<BackupCheckPayload>> = plan;
                let target_name = p.payload.target.name().to_owned();
                let view = hold_plan(
                    &ops,
                    &reads,
                    stamp,
                    cancel,
                    *p,
                    target_name,
                    access,
                    check_execute,
                )?;
                BackupCheckPrepared::Ready {
                    repo,
                    read_data,
                    plan: view,
                }
            }
        };
        Ok(Outcome::Completed {
            result: super::to_json(&out),
        })
    });
    shell
        .start_read(title, Some(listed), executor)
        .map_err(|e| e.to_ui())
}

pub fn start_backup_unlock_prepare(
    shell: &Shell,
    form: BackupUnlockForm,
    creds: Option<BackupCredsInput>,
) -> Result<OpId, UiError> {
    let stamp = ticket(shell)?;
    let reads = Arc::clone(&shell.reads);
    let ops = Arc::clone(&shell.ops);
    let context = shell.tool_context_later();
    let op_target = form.target.trim().to_string();
    let source = form.source;
    let creds = convert_creds(creds);
    let title = format!("Remove stale restic locks · {op_target}");
    let listed = op_target.clone();
    let executor: Executor = Box::new(move |_reporter, cancel| {
        if !reads.foreground_ticket_valid(stamp) {
            return Err(CoreError::Cancelled);
        }
        cancel.check()?;
        let ctx = context();
        let named = TargetRef::named(&ctx, &op_target)?;
        let access = ClusterAccess::open(&ctx, &named, cancel)?;
        let out = match unlock_prepare(&access, &source, creds.as_ref(), cancel)? {
            CoreUnlockPrepared::Refused { why } => BackupUnlockPrepared::Refused { why },
            CoreUnlockPrepared::Ready { repo, plan } => {
                if !reads.foreground_ticket_valid(stamp) {
                    return Err(CoreError::Cancelled);
                }
                cancel.check()?;
                let p: Box<Plan<BackupUnlockPayload>> = plan;
                let target_name = p.payload.target.name().to_owned();
                let view = hold_plan(
                    &ops,
                    &reads,
                    stamp,
                    cancel,
                    *p,
                    target_name,
                    access,
                    |acc, pl, _rep, c| unlock_execute(acc, pl, c),
                )?;
                BackupUnlockPrepared::Ready { repo, plan: view }
            }
        };
        Ok(Outcome::Completed {
            result: super::to_json(&out),
        })
    });
    shell
        .start_read(title, Some(listed), executor)
        .map_err(|e| e.to_ui())
}

pub fn start_backup_prune_prepare(
    shell: &Shell,
    form: BackupPruneForm,
    creds: Option<BackupCredsInput>,
) -> Result<OpId, UiError> {
    let stamp = ticket(shell)?;
    let reads = Arc::clone(&shell.reads);
    let ops = Arc::clone(&shell.ops);
    let context = shell.tool_context_later();
    let op_target = form.target.trim().to_string();
    let creds = convert_creds(creds);
    let req = BackupPruneRequest {
        source: form.source,
        keep_daily: form.keep_daily,
        keep_weekly: form.keep_weekly,
        keep_monthly: form.keep_monthly,
        timezone: form.timezone,
        cluster_uid_override: form.cluster_uid_override,
    };
    let title = format!("Prune old backups · {op_target}");
    let listed = op_target.clone();
    let executor: Executor = Box::new(move |_reporter, cancel| {
        if !reads.foreground_ticket_valid(stamp) {
            return Err(CoreError::Cancelled);
        }
        cancel.check()?;
        let ctx = context();
        let named = TargetRef::named(&ctx, &op_target)?;
        let access = ClusterAccess::open(&ctx, &named, cancel)?;
        let out = match prune_prepare(&access, &req, creds.as_ref(), cancel)? {
            CorePrunePrepared::Refused { why } => BackupPrunePrepared::Refused { why },
            CorePrunePrepared::Ready {
                repo,
                kept_runs,
                forget_runs,
                forget_snapshots,
                unfinished_runs,
                keep_daily,
                keep_weekly,
                keep_monthly,
                timezone,
                plan,
            } => {
                if !reads.foreground_ticket_valid(stamp) {
                    return Err(CoreError::Cancelled);
                }
                cancel.check()?;
                let p: Box<Plan<BackupPrunePayload>> = plan;
                let target_name = p.payload.target.name().to_owned();
                let view = hold_plan(
                    &ops,
                    &reads,
                    stamp,
                    cancel,
                    *p,
                    target_name,
                    access,
                    prune_execute,
                )?;
                BackupPrunePrepared::Ready {
                    repo,
                    kept_runs,
                    forget_runs,
                    forget_snapshots,
                    unfinished_runs,
                    keep_daily,
                    keep_weekly,
                    keep_monthly,
                    timezone,
                    plan: view,
                }
            }
        };
        Ok(Outcome::Completed {
            result: super::to_json(&out),
        })
    });
    shell
        .start_read(title, Some(listed), executor)
        .map_err(|e| e.to_ui())
}

pub fn start_backup_restore_prepare(
    shell: &Shell,
    form: BackupRestoreForm,
    creds: Option<BackupCredsInput>,
) -> Result<OpId, UiError> {
    let stamp = ticket(shell)?;
    let reads = Arc::clone(&shell.reads);
    let ops = Arc::clone(&shell.ops);
    let context = shell.tool_context_later();
    let exec_context = shell.tool_context_later();
    let source_target = form.target.trim().to_string();
    let dest_target = form
        .dest_target
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&source_target)
        .to_string();
    let creds = convert_creds(creds);
    let req = BackupRestoreRequest {
        source: form.source,
        snapshot: form.snapshot,
        data_only: form.data_only,
        reprovision: form.reprovision,
        schedule_policy: form.schedule_policy,
        server_type: form.server_type,
    };
    let title = format!("Restore backup · {dest_target}");
    let listed = dest_target.clone();
    let executor: Executor = Box::new(move |_reporter, cancel| {
        if !reads.foreground_ticket_valid(stamp) {
            return Err(CoreError::Cancelled);
        }
        cancel.check()?;
        let ctx = context();
        let source_named = TargetRef::named(&ctx, &source_target)?;
        let dest_named = TargetRef::named(&ctx, &dest_target)?;
        let out = match restore_prepare_with_context(
            &ctx,
            &source_named,
            &dest_named,
            &req,
            creds.as_ref(),
            cancel,
        )? {
            CoreRestorePrepared::Refused { why } => BackupRestorePrepared::Refused { why },
            CoreRestorePrepared::Ready {
                repo,
                snapshot,
                data_only,
                schedule_policy,
                steps,
                plan,
            } => {
                if !reads.foreground_ticket_valid(stamp) {
                    return Err(CoreError::Cancelled);
                }
                cancel.check()?;
                let p: Box<Plan<BackupRestorePayload>> = plan;
                let dest_name = p.payload.target.name().to_owned();
                let view =
                    hold_restore_plan(&ops, &reads, stamp, cancel, *p, dest_name, exec_context())?;
                BackupRestorePrepared::Ready {
                    repo,
                    snapshot,
                    data_only,
                    schedule_policy,
                    steps,
                    plan: view,
                }
            }
        };
        Ok(Outcome::Completed {
            result: super::to_json(&out),
        })
    });
    shell
        .start_read(title, Some(listed), executor)
        .map_err(|e| e.to_ui())
}
