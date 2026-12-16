// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! Networking prepare/execute native adapters (D.9 / WI-1200):
//! `target domain {add,remove}`, `target cert import`, `target firewall cloudflare-origin`,
//! and `platform egress set`.

use std::sync::Arc;

use apprafter_core::cluster::ClusterAccess;
use apprafter_core::networking::{
    execute_cloudflare_origin, prepare_cloudflare_origin, CertImportPayload,
    CertImportPrepared as CoreCertImportPrepared, CertImportRequest, DomainAddPayload,
    DomainAddPrepared as CoreDomainAddPrepared, DomainAddRequest, DomainRemovePayload,
    DomainRemovePrepared as CoreDomainRemovePrepared, EgressSetPayload,
    EgressSetPrepared as CoreEgressSetPrepared, FirewallTogglePayload,
    FirewallTogglePrepared as CoreFirewallTogglePrepared,
};
use apprafter_core::{CancellationToken, CoreError, Outcome, SecretString, TargetRef, UiError};
use apprafter_desktop_ipc::{
    CertImportForm, CertImportPrepared, DomainAddForm, DomainAddPrepared, DomainRemoveForm,
    DomainRemovePrepared, EgressSetForm, EgressSetPrepared, FirewallToggleForm,
    FirewallTogglePrepared, OpId,
};
use zeroize::Zeroizing;

use crate::app::Shell;
use crate::ops::{Executor, OperationManager, PlanParts};
use crate::read_registry::Registry;

/// PEM cert + private key moved out of raw IPC Strings on entry; `key_pem` enters a
/// `SecretString` before crossing into `apprafter-core` and both are zeroized on drop.
pub struct ZeroizedCertImportInput {
    pub target: String,
    pub name: String,
    pub namespace: String,
    pub replace: bool,
    pub cert_pem: Zeroizing<String>,
    pub key_pem: SecretString,
}

impl From<(CertImportForm, Zeroizing<String>, Zeroizing<String>)> for ZeroizedCertImportInput {
    fn from(
        (form, cert_pem, key_pem): (CertImportForm, Zeroizing<String>, Zeroizing<String>),
    ) -> Self {
        Self {
            target: form.target,
            name: form.name,
            namespace: form.namespace,
            replace: form.replace,
            cert_pem,
            key_pem: SecretString::from(key_pem),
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

fn hold_domain_add_plan(
    ops: &Arc<OperationManager>,
    reads: &Arc<Registry>,
    stamp: u64,
    cancel: &CancellationToken,
    plan: apprafter_core::Plan<DomainAddPayload>,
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
        let executed = access.network_domain_add_execute(plan, cancel)?;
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

fn hold_domain_remove_plan(
    ops: &Arc<OperationManager>,
    reads: &Arc<Registry>,
    stamp: u64,
    cancel: &CancellationToken,
    plan: apprafter_core::Plan<DomainRemovePayload>,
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
        let executed = access.network_domain_remove_execute(plan, cancel)?;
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

fn hold_cert_import_plan(
    ops: &Arc<OperationManager>,
    reads: &Arc<Registry>,
    stamp: u64,
    cancel: &CancellationToken,
    plan: apprafter_core::Plan<CertImportPayload>,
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
        let executed = access.network_cert_import_execute(plan, cancel)?;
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

fn hold_firewall_toggle_plan(
    ops: &Arc<OperationManager>,
    reads: &Arc<Registry>,
    stamp: u64,
    cancel: &CancellationToken,
    plan: apprafter_core::Plan<FirewallTogglePayload>,
    ctx: apprafter_core::Context,
    target: TargetRef,
) -> apprafter_core::CoreResult<apprafter_desktop_ipc::PlanView> {
    let parts = PlanParts {
        target: Some(target.name().to_owned()),
        changes: plan.changes.clone(),
        ..PlanParts::new(plan.class, plan.title.clone(), "apply")
    };
    let entry_reads = Arc::clone(reads);
    let exec: Executor = Box::new(move |_reporter, cancel| {
        if !entry_reads.foreground_ticket_valid(stamp) {
            return Err(CoreError::Cancelled);
        }
        let outcome = execute_cloudflare_origin(&ctx, &target, plan, cancel)?;
        Ok(Outcome::Completed {
            result: super::to_json(&outcome),
        })
    });
    let view = ops.register_plan(parts, exec);
    if !reads.foreground_ticket_valid(stamp) || cancel.check().is_err() {
        ops.discard(view.op_id);
        return Err(CoreError::Cancelled);
    }
    Ok(view)
}

fn hold_egress_set_plan(
    ops: &Arc<OperationManager>,
    reads: &Arc<Registry>,
    stamp: u64,
    cancel: &CancellationToken,
    plan: apprafter_core::Plan<EgressSetPayload>,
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
        let executed = access.network_egress_set_execute(plan, cancel)?;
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

pub fn start_domain_add_prepare(shell: &Shell, form: DomainAddForm) -> Result<OpId, UiError> {
    let stamp = ticket(shell)?;
    let reads = Arc::clone(&shell.reads);
    let ops = Arc::clone(&shell.ops);
    let context = shell.tool_context_later();
    let op_target = form.target.trim().to_string();
    let title = format!("Add domain · {}", form.domain.trim());
    let listed = op_target.clone();
    let req = DomainAddRequest {
        domain: form.domain,
        cert: form.cert,
        added_by: form
            .added_by
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .or_else(|| Some("desktop".to_string())),
    };
    let executor: Executor = Box::new(move |_reporter, cancel| {
        if !reads.foreground_ticket_valid(stamp) {
            return Err(CoreError::Cancelled);
        }
        cancel.check()?;
        let ctx = context();
        let named = TargetRef::named(&ctx, &op_target)?;
        let access = ClusterAccess::open(&ctx, &named, cancel)?;
        let (domain, cert, plan) = match access.network_domain_add_prepare(&req, cancel)? {
            CoreDomainAddPrepared::Refused { why } => {
                return Ok(Outcome::Completed {
                    result: super::to_json(&DomainAddPrepared::Refused { why }),
                });
            }
            CoreDomainAddPrepared::Ready { domain, cert, plan } => (domain, cert, *plan),
        };
        if !reads.foreground_ticket_valid(stamp) {
            return Err(CoreError::Cancelled);
        }
        cancel.check()?;
        let view = hold_domain_add_plan(&ops, &reads, stamp, cancel, plan, access)?;
        Ok(Outcome::Completed {
            result: super::to_json(&DomainAddPrepared::Ready {
                domain,
                cert,
                plan: view,
            }),
        })
    });
    shell
        .start_read(title, Some(listed), executor)
        .map_err(|e| e.to_ui())
}

pub fn start_domain_remove_prepare(shell: &Shell, form: DomainRemoveForm) -> Result<OpId, UiError> {
    let stamp = ticket(shell)?;
    let reads = Arc::clone(&shell.reads);
    let ops = Arc::clone(&shell.ops);
    let context = shell.tool_context_later();
    let op_target = form.target.trim().to_string();
    let domain = form.domain.trim().to_string();
    let title = format!("Remove domain · {domain}");
    let listed = op_target.clone();
    let force = form.force;
    let executor: Executor = Box::new(move |_reporter, cancel| {
        if !reads.foreground_ticket_valid(stamp) {
            return Err(CoreError::Cancelled);
        }
        cancel.check()?;
        let ctx = context();
        let named = TargetRef::named(&ctx, &op_target)?;
        let access = ClusterAccess::open(&ctx, &named, cancel)?;
        let (dependent_apps, plan) =
            match access.network_domain_remove_prepare(&domain, force, cancel)? {
                CoreDomainRemovePrepared::Refused { why } => {
                    return Ok(Outcome::Completed {
                        result: super::to_json(&DomainRemovePrepared::Refused { why }),
                    });
                }
                CoreDomainRemovePrepared::Ready {
                    dependent_apps,
                    plan,
                } => (dependent_apps, *plan),
            };
        if !reads.foreground_ticket_valid(stamp) {
            return Err(CoreError::Cancelled);
        }
        cancel.check()?;
        let view = hold_domain_remove_plan(&ops, &reads, stamp, cancel, plan, access)?;
        Ok(Outcome::Completed {
            result: super::to_json(&DomainRemovePrepared::Ready {
                dependent_apps,
                plan: view,
            }),
        })
    });
    shell
        .start_read(title, Some(listed), executor)
        .map_err(|e| e.to_ui())
}

pub fn start_cert_import_prepare(
    shell: &Shell,
    input: ZeroizedCertImportInput,
) -> Result<OpId, UiError> {
    let stamp = ticket(shell)?;
    let reads = Arc::clone(&shell.reads);
    let ops = Arc::clone(&shell.ops);
    let context = shell.tool_context_later();
    let op_target = input.target.trim().to_string();
    let verb = if input.replace { "Replace" } else { "Import" };
    let title = format!("{verb} certificate · {}", input.name.trim());
    let listed = op_target.clone();
    let req = CertImportRequest {
        name: input.name,
        namespace: input.namespace,
        cert_pem: (*input.cert_pem).clone(),
        key_pem: input.key_pem,
        replace: input.replace,
    };
    let executor: Executor = Box::new(move |_reporter, cancel| {
        if !reads.foreground_ticket_valid(stamp) {
            return Err(CoreError::Cancelled);
        }
        cancel.check()?;
        let ctx = context();
        let named = TargetRef::named(&ctx, &op_target)?;
        let access = ClusterAccess::open(&ctx, &named, cancel)?;
        let (sans, not_after, expiry_warning, plan) =
            match access.network_cert_import_prepare(req, cancel)? {
                CoreCertImportPrepared::Refused { why } => {
                    return Ok(Outcome::Completed {
                        result: super::to_json(&CertImportPrepared::Refused { why }),
                    });
                }
                CoreCertImportPrepared::Ready {
                    sans,
                    not_after,
                    expiry_warning,
                    plan,
                } => (sans, not_after, expiry_warning, *plan),
            };
        if !reads.foreground_ticket_valid(stamp) {
            return Err(CoreError::Cancelled);
        }
        cancel.check()?;
        let view = hold_cert_import_plan(&ops, &reads, stamp, cancel, plan, access)?;
        Ok(Outcome::Completed {
            result: super::to_json(&CertImportPrepared::Ready {
                sans,
                not_after,
                expiry_warning,
                plan: view,
            }),
        })
    });
    shell
        .start_read(title, Some(listed), executor)
        .map_err(|e| e.to_ui())
}

pub fn start_firewall_toggle_prepare(
    shell: &Shell,
    form: FirewallToggleForm,
) -> Result<OpId, UiError> {
    let stamp = ticket(shell)?;
    let reads = Arc::clone(&shell.reads);
    let ops = Arc::clone(&shell.ops);
    let context = shell.tool_context_later();
    let op_target = form.target.trim().to_string();
    let enable = form.enable;
    let title = if enable {
        "Restrict 80/443 to Cloudflare".to_string()
    } else {
        "Open 80/443 to internet".to_string()
    };
    let listed = op_target.clone();
    let executor: Executor = Box::new(move |_reporter, cancel| {
        if !reads.foreground_ticket_valid(stamp) {
            return Err(CoreError::Cancelled);
        }
        cancel.check()?;
        let ctx = context();
        let named = TargetRef::named(&ctx, &op_target)?;
        let (enable, cluster_name, plan) =
            match prepare_cloudflare_origin(&ctx, &named, enable, cancel)? {
                CoreFirewallTogglePrepared::Refused { why } => {
                    return Ok(Outcome::Completed {
                        result: super::to_json(&FirewallTogglePrepared::Refused { why }),
                    });
                }
                CoreFirewallTogglePrepared::Ready {
                    enable,
                    cluster_name,
                    plan,
                } => (enable, cluster_name, *plan),
            };
        if !reads.foreground_ticket_valid(stamp) {
            return Err(CoreError::Cancelled);
        }
        cancel.check()?;
        let view = hold_firewall_toggle_plan(&ops, &reads, stamp, cancel, plan, ctx, named)?;
        Ok(Outcome::Completed {
            result: super::to_json(&FirewallTogglePrepared::Ready {
                enable,
                cluster_name,
                plan: view,
            }),
        })
    });
    shell
        .start_read(title, Some(listed), executor)
        .map_err(|e| e.to_ui())
}

pub fn start_egress_set_prepare(shell: &Shell, form: EgressSetForm) -> Result<OpId, UiError> {
    let stamp = ticket(shell)?;
    let reads = Arc::clone(&shell.reads);
    let ops = Arc::clone(&shell.ops);
    let context = shell.tool_context_later();
    let op_target = form.target.trim().to_string();
    let profile = form.profile;
    let title = format!("Set egress profile · {}", profile.as_str());
    let listed = op_target.clone();
    let executor: Executor = Box::new(move |_reporter, cancel| {
        if !reads.foreground_ticket_valid(stamp) {
            return Err(CoreError::Cancelled);
        }
        cancel.check()?;
        let ctx = context();
        let named = TargetRef::named(&ctx, &op_target)?;
        let access = ClusterAccess::open(&ctx, &named, cancel)?;
        let (profile, git_managed, plan) =
            match access.network_egress_set_prepare(profile, cancel)? {
                CoreEgressSetPrepared::PlatformStackMissing => {
                    return Ok(Outcome::Completed {
                        result: super::to_json(&EgressSetPrepared::PlatformStackMissing),
                    });
                }
                CoreEgressSetPrepared::Ready {
                    profile,
                    git_managed,
                    plan,
                } => (profile, git_managed, *plan),
            };
        if !reads.foreground_ticket_valid(stamp) {
            return Err(CoreError::Cancelled);
        }
        cancel.check()?;
        let view = hold_egress_set_plan(&ops, &reads, stamp, cancel, plan, access)?;
        Ok(Outcome::Completed {
            result: super::to_json(&EgressSetPrepared::Ready {
                profile,
                git_managed,
                plan: view,
            }),
        })
    });
    shell
        .start_read(title, Some(listed), executor)
        .map_err(|e| e.to_ui())
}
