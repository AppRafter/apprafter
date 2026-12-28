// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The platform-scope MigrationPlan rejection prepare (D.7, WI-1182): the
//! read-only review of ONE exact plan before OS confirmation, gated on BOTH
//! literal `status.phase == "pending-approval"` AND literal
//! `spec.scope.type == "platform"`.
//!
//! # Namespace never proves scope
//!
//! Application-scope and SourceCredential-scope plans are never rejected
//! through this path (ADR 0027 / ADR 0039) — even when an object happens to
//! sit inside `apprafter-system`. `read_reviewed_for_reject` checks the
//! object's actual `spec.scope.type` directly and refuses anything other
//! than `"platform"` with [`NoMigrationRejection::UnsupportedScope`],
//! holding no runnable plan and issuing zero write calls. Unset/empty
//! `status.phase` is waiting for approval (matching `MigrationController`,
//! admission webhook, and CLI), while any explicit non-pending phase
//! refuses with [`NoMigrationRejection::NotPending`].

use serde::Serialize;
use serde_json::Value;

use crate::apps::restart::prepare::ObjectIdentity;
use crate::apps::rollback::prepare::object_identity;
use crate::apps::{is_dns_label, is_dns_subdomain};
use crate::cancel::CancellationToken;
use crate::cluster::ClusterAccess;
use crate::error::CoreResult;
use crate::kube::Kube;
use crate::op::{ChangeAction, Plan, PlanClass, PlannedChange};
use crate::target_ref::TargetRef;

use super::{plan_detail, plan_point_get, text, MigrationPlanDetail, PHASE_PENDING_APPROVAL};

/// Confirmed execute half for platform-scope MigrationPlan rejection (WI-1182).
pub mod execute;

/// The only scope permitted to reach `status.phase = "rejected"`.
pub const SCOPE_PLATFORM: &str = "platform";

/// Outcome of preparing a platform-scope MigrationPlan rejection review.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(
    tag = "prepare",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum RejectPrepared {
    /// The exact plan is pending-approval, declares `spec.scope.type == "platform"`,
    /// carries holdable `uid` + `resourceVersion`, and is ready for OS confirmation.
    Ready {
        detail: Box<MigrationPlanDetail>,
        plan: Box<Plan<RejectPlanPayload>>,
    },
    /// Refused before holding any runnable plan.
    Refused { why: NoMigrationRejection },
}

/// Why no rejection plan was prepared (WI-1182).
#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "why",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum NoMigrationRejection {
    /// Address is malformed, missing, or answered by a non-matching object.
    Missing { namespace: String, name: String },
    /// Plan's recorded `status.phase` is not the literal `pending-approval`.
    NotPending {
        namespace: String,
        name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "ts", ts(optional))]
        observed: Option<String>,
    },
    /// Plan's `spec.scope.type` is not `"platform"` (e.g. `"application"`,
    /// `"sourcecredential"`, unknown string, or omitted `None`), regardless of namespace.
    UnsupportedScope {
        namespace: String,
        name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "ts", ts(optional))]
        observed_scope: Option<String>,
    },
    /// Plan cannot be identity-guarded (`uid` or `resourceVersion` missing/blank/whitespace).
    UnholdableIdentity { namespace: String, name: String },
}

/// Rust-only held payload binding the exact target, address, and object identity.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RejectPlanPayload {
    pub target: TargetRef,
    pub namespace: String,
    pub name: String,
    pub identity: ObjectIdentity,
}

impl ClusterAccess {
    /// Read-only rejection prepare (WI-1182) for ONE exact MigrationPlan on this
    /// access's own target. Refuses non-platform scopes (`UnsupportedScope`) before
    /// holding any plan or dispatching any write.
    pub fn migration_reject_prepare(
        &self,
        namespace: &str,
        name: &str,
        cancel: &CancellationToken,
    ) -> CoreResult<RejectPrepared> {
        prepare_migration_rejection(self.kube(), self.target(), namespace, name, cancel)
    }
}

pub(crate) fn prepare_migration_rejection(
    kube: &dyn Kube,
    target: &TargetRef,
    namespace: &str,
    name: &str,
    cancel: &CancellationToken,
) -> CoreResult<RejectPrepared> {
    let review = read_reviewed_for_reject(kube, namespace, name, cancel)?;
    Ok(match review {
        ReviewedRejectPlan::Missing => RejectPrepared::Refused {
            why: NoMigrationRejection::Missing {
                namespace: namespace.to_string(),
                name: name.to_string(),
            },
        },
        ReviewedRejectPlan::NotPending { observed } => RejectPrepared::Refused {
            why: NoMigrationRejection::NotPending {
                namespace: namespace.to_string(),
                name: name.to_string(),
                observed,
            },
        },
        ReviewedRejectPlan::UnsupportedScope { observed_scope } => RejectPrepared::Refused {
            why: NoMigrationRejection::UnsupportedScope {
                namespace: namespace.to_string(),
                name: name.to_string(),
                observed_scope,
            },
        },
        ReviewedRejectPlan::Unholdable => RejectPrepared::Refused {
            why: NoMigrationRejection::UnholdableIdentity {
                namespace: namespace.to_string(),
                name: name.to_string(),
            },
        },
        ReviewedRejectPlan::Ready { object, identity } => {
            let detail = Box::new(plan_detail(&object));
            let plan = Box::new(Plan {
                class: PlanClass::Bounded,
                title: format!("Reject migration plan '{name}' in '{namespace}'"),
                changes: vec![PlannedChange {
                    kind: "MigrationPlan".into(),
                    object: detail
                        .name
                        .clone()
                        .unwrap_or_else(|| name.to_string()),
                    action: ChangeAction::Update,
                    detail: Some(
                        "Writes status.phase = rejected on this reviewed platform MigrationPlan; the admission webhook or controller may still refuse external status writes."
                            .to_string(),
                    ),
                }],
                payload: RejectPlanPayload {
                    target: target.clone(),
                    namespace: namespace.to_string(),
                    name: name.to_string(),
                    identity,
                },
            });
            RejectPrepared::Ready { detail, plan }
        }
    })
}

pub(crate) enum ReviewedRejectPlan {
    Missing,
    NotPending {
        observed: Option<String>,
    },
    UnsupportedScope {
        observed_scope: Option<String>,
    },
    Unholdable,
    Ready {
        object: Value,
        identity: ObjectIdentity,
    },
}

/// Shared exact-address read and gates for both prepare and execute re-verification.
pub(crate) fn read_reviewed_for_reject(
    kube: &dyn Kube,
    namespace: &str,
    name: &str,
    cancel: &CancellationToken,
) -> CoreResult<ReviewedRejectPlan> {
    if !is_dns_label(namespace) || !is_dns_subdomain(name) {
        return Ok(ReviewedRejectPlan::Missing);
    }
    let get = plan_point_get(namespace, name);
    let Some(object) = kube.get(&get, cancel)? else {
        return Ok(ReviewedRejectPlan::Missing);
    };
    if text(&object, "/metadata/namespace").as_deref() != Some(namespace)
        || text(&object, "/metadata/name").as_deref() != Some(name)
    {
        return Ok(ReviewedRejectPlan::Missing);
    }
    let observed = text(&object, "/status/phase").filter(|p| !p.is_empty());
    if let Some(ref phase) = observed {
        if phase != PHASE_PENDING_APPROVAL {
            return Ok(ReviewedRejectPlan::NotPending { observed });
        }
    }
    // Check `spec.scope.type` directly — never assume platform scope from namespace.
    let observed_scope = text(&object, "/spec/scope/type").filter(|s| !s.is_empty());
    if observed_scope.as_deref() != Some(SCOPE_PLATFORM) {
        return Ok(ReviewedRejectPlan::UnsupportedScope { observed_scope });
    }
    let Some(identity) = object_identity(&object) else {
        return Ok(ReviewedRejectPlan::Unholdable);
    };
    if identity.uid.chars().any(char::is_whitespace)
        || identity.resource_version.chars().any(char::is_whitespace)
    {
        return Ok(ReviewedRejectPlan::Unholdable);
    }
    Ok(ReviewedRejectPlan::Ready { object, identity })
}

#[cfg(test)]
mod tests;
