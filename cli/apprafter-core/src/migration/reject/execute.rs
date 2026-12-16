// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! Confirmed execute for platform-scope MigrationPlan rejection (D.7, WI-1182):
//! re-verifies target, address, pending phase, platform scope, and held identity,
//! then dispatches at most ONE guarded status-subresource patch (`phase = "rejected"`).

use serde::Serialize;

use crate::cancel::CancellationToken;
use crate::cluster::ClusterAccess;
use crate::error::{CoreError, CoreResult};
use crate::kube::migration::KubeRejectionPatched;
use crate::kube::{KubeErrorKind, KubeMigrationWrite};
use crate::migration::approve::execute::readback_phase;
use crate::op::Plan;
use crate::target_ref::TargetRef;

use super::{
    read_reviewed_for_reject, NoMigrationRejection, RejectPlanPayload, ReviewedRejectPlan,
};

#[cfg(test)]
mod tests;

/// What the ONE guarded rejection patch answered (WI-1182).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "rejection",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum MigrationRejectionFact {
    /// Apiserver accepted `status.phase = rejected` with the reviewed identity guards.
    Recorded,
    /// Apiserver 409 — object was replaced or rewritten before the patch committed.
    Conflict,
    /// Pre-commit apiserver/webhook refusal (`Forbidden`, `Invalid`, `Unauthorized`, etc.).
    Refused { kind: KubeErrorKind },
    /// Dispatched with no definitive verdict; read back once without retrying.
    Unknown {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "ts", ts(optional))]
        observed_phase: Option<String>,
    },
    /// Transport refused before dispatch (cancel, tempfile/marker error); zero writes sent.
    NotAttempted,
}

/// Terminal outcome of a confirmed platform-scope rejection execute.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "reject",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum MigrationRejectExecuted {
    Patched {
        #[serde(default)]
        #[cfg_attr(feature = "ts", ts(optional))]
        target: Option<String>,
        namespace: String,
        name: String,
        rejection: MigrationRejectionFact,
    },
    Refused {
        why: NoMigrationRejectionExecution,
    },
}

/// Why rejection execute refused before dispatching any patch.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "refused",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum NoMigrationRejectionExecution {
    WrongTarget { expected: String, carried: String },
    ReviewRefused { why: NoMigrationRejection },
    NoLongerAsReviewed { namespace: String, name: String },
}

pub(crate) fn execute_migration_rejection(
    kube: &dyn KubeMigrationWrite,
    target: &TargetRef,
    plan: Plan<RejectPlanPayload>,
    cancel: &CancellationToken,
) -> CoreResult<MigrationRejectExecuted> {
    cancel.check()?;
    let payload = plan.payload;
    let namespace = payload.namespace.as_str();
    let name = payload.name.as_str();
    if payload.target != *target {
        return Ok(MigrationRejectExecuted::Refused {
            why: NoMigrationRejectionExecution::WrongTarget {
                expected: target.name().to_string(),
                carried: payload.target.name().to_string(),
            },
        });
    }
    let fresh = match read_reviewed_for_reject(kube, namespace, name, cancel)? {
        ReviewedRejectPlan::Ready { identity, .. } => identity,
        ReviewedRejectPlan::Missing => {
            return Ok(MigrationRejectExecuted::Refused {
                why: NoMigrationRejectionExecution::ReviewRefused {
                    why: NoMigrationRejection::Missing {
                        namespace: namespace.to_string(),
                        name: name.to_string(),
                    },
                },
            });
        }
        ReviewedRejectPlan::NotPending { observed } => {
            return Ok(MigrationRejectExecuted::Refused {
                why: NoMigrationRejectionExecution::ReviewRefused {
                    why: NoMigrationRejection::NotPending {
                        namespace: namespace.to_string(),
                        name: name.to_string(),
                        observed,
                    },
                },
            });
        }
        ReviewedRejectPlan::UnsupportedScope { observed_scope } => {
            return Ok(MigrationRejectExecuted::Refused {
                why: NoMigrationRejectionExecution::ReviewRefused {
                    why: NoMigrationRejection::UnsupportedScope {
                        namespace: namespace.to_string(),
                        name: name.to_string(),
                        observed_scope,
                    },
                },
            });
        }
        ReviewedRejectPlan::Unholdable => {
            return Ok(MigrationRejectExecuted::Refused {
                why: NoMigrationRejectionExecution::ReviewRefused {
                    why: NoMigrationRejection::UnholdableIdentity {
                        namespace: namespace.to_string(),
                        name: name.to_string(),
                    },
                },
            });
        }
    };
    if fresh.uid != payload.identity.uid
        || fresh.resource_version != payload.identity.resource_version
    {
        return Ok(MigrationRejectExecuted::Refused {
            why: NoMigrationRejectionExecution::NoLongerAsReviewed {
                namespace: namespace.to_string(),
                name: name.to_string(),
            },
        });
    }
    cancel.check()?;
    let rejection = match kube.patch_plan_rejection(
        name,
        namespace,
        &fresh.uid,
        &fresh.resource_version,
        cancel,
    ) {
        Ok(KubeRejectionPatched::Recorded) => MigrationRejectionFact::Recorded,
        Ok(KubeRejectionPatched::Conflict) => MigrationRejectionFact::Conflict,
        Ok(KubeRejectionPatched::Refused { kind }) => MigrationRejectionFact::Refused { kind },
        Ok(KubeRejectionPatched::Unknown) => MigrationRejectionFact::Unknown {
            observed_phase: readback_phase(kube, namespace, name, &fresh.uid, cancel),
        },
        Err(_) => MigrationRejectionFact::NotAttempted,
    };
    Ok(MigrationRejectExecuted::Patched {
        target: Some(target.name().to_string()),
        namespace: namespace.to_string(),
        name: name.to_string(),
        rejection,
    })
}

impl ClusterAccess {
    /// Confirmed platform-scope MigrationPlan rejection execute (WI-1182).
    pub fn migration_reject_execute(
        &self,
        plan: Plan<RejectPlanPayload>,
        cancel: &CancellationToken,
    ) -> CoreResult<MigrationRejectExecuted> {
        let Some(kube) = self.kube().migration_writes() else {
            return Err(CoreError::Kube {
                kind: KubeErrorKind::Other,
                detail:
                    "the rejection execute door found no migration write transport on this access"
                        .to_string(),
            });
        };
        execute_migration_rejection(kube, self.target(), plan, cancel)
    }
}
