// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! `platform egress {show,set}` (D.9): reads `PlatformStack/default` with managedFields and
//! server-side-applies `spec.network.egress.profile` under `apprafter-cli-egress`.

use cli_providers::k8s::kubectl::APPRAFTER_CLI_EGRESS_FIELD_MANAGER;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::cancel::CancellationToken;
use crate::cluster::ClusterAccess;
use crate::error::{CoreError, CoreResult};
use crate::kube::data::KubeDataApplied;
use crate::kube::{Kube, KubeErrorKind};
use crate::networking::{PLATFORMSTACK_NAME, PLATFORMSTACK_NAMESPACE};
use crate::op::{ChangeAction, Plan, PlanClass, PlannedChange};
use crate::target_ref::TargetRef;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum EgressProfile {
    Internet,
    Internal,
    Strict,
}

impl EgressProfile {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Internet => "internet",
            Self::Internal => "internal",
            Self::Strict => "strict",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim() {
            "internet" => Some(Self::Internet),
            "internal" => Some(Self::Internal),
            "strict" => Some(Self::Strict),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct EgressStatus {
    pub platform_stack_missing: bool,
    pub profile: EgressProfile,
    pub explicit: bool,
    pub git_managed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EgressSetPayload {
    pub target: TargetRef,
    pub profile: EgressProfile,
    pub git_managed: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(
    tag = "prepare",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum EgressSetPrepared {
    Ready {
        profile: EgressProfile,
        git_managed: bool,
        plan: Box<Plan<EgressSetPayload>>,
    },
    PlatformStackMissing,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "outcome",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum EgressSetExecuted {
    Applied {
        profile: EgressProfile,
        git_managed: bool,
    },
    Refused {
        kind: KubeErrorKind,
    },
    Unknown,
    WrongTarget {
        expected: String,
        carried: String,
    },
}

/// Detect Argo CD / Git ownership of `spec.network.egress` from `metadata.managedFields`.
pub fn egress_field_appears_git_managed(stack: &Value) -> bool {
    let Some(entries) = stack
        .pointer("/metadata/managedFields")
        .and_then(Value::as_array)
    else {
        return false;
    };
    entries.iter().any(|e| {
        let manager = e.get("manager").and_then(Value::as_str).unwrap_or("");
        let is_argo = manager.contains("argocd")
            || manager.contains("argo-cd")
            || manager.contains("application-controller");
        if !is_argo {
            return false;
        }
        e.pointer("/fieldsV1/f:spec/f:network/f:egress").is_some()
    })
}

fn read_egress_stack(kube: &dyn Kube, cancel: &CancellationToken) -> CoreResult<Option<Value>> {
    match kube.networking_reads() {
        Some(reads) => reads.get_platformstack_with_managed_fields(cancel),
        None => Err(CoreError::Kube {
            kind: KubeErrorKind::Other,
            detail: "kube implementation does not support managedFields reads".into(),
        }),
    }
}

pub fn show_with(kube: &dyn Kube, cancel: &CancellationToken) -> CoreResult<EgressStatus> {
    let Some(stack) = read_egress_stack(kube, cancel)? else {
        return Ok(EgressStatus {
            platform_stack_missing: true,
            profile: EgressProfile::Internet,
            explicit: false,
            git_managed: false,
        });
    };
    let explicit_str = stack
        .pointer("/spec/network/egress/profile")
        .and_then(Value::as_str);
    let profile = explicit_str
        .and_then(EgressProfile::parse)
        .unwrap_or(EgressProfile::Internet);
    Ok(EgressStatus {
        platform_stack_missing: false,
        profile,
        explicit: explicit_str.is_some(),
        git_managed: egress_field_appears_git_managed(&stack),
    })
}

pub fn set_prepare_with(
    kube: &dyn Kube,
    target: TargetRef,
    profile: EgressProfile,
    cancel: &CancellationToken,
) -> CoreResult<EgressSetPrepared> {
    cancel.check()?;
    let Some(stack) = read_egress_stack(kube, cancel)? else {
        return Ok(EgressSetPrepared::PlatformStackMissing);
    };
    let git_managed = egress_field_appears_git_managed(&stack);
    let git_note = if git_managed {
        " Warning: Argo CD owns spec.network.egress and will revert this on next sync."
    } else {
        ""
    };
    let plan = Box::new(Plan {
        class: PlanClass::Bounded,
        title: format!("Set egress profile · {}", profile.as_str()),
        changes: vec![PlannedChange {
            kind: "PlatformStack".to_string(),
            object: format!("{PLATFORMSTACK_NAMESPACE}/{PLATFORMSTACK_NAME}"),
            action: ChangeAction::Update,
            detail: Some(format!(
                "Server-side apply spec.network.egress.profile={} with field manager '{}'.{git_note}",
                profile.as_str(),
                APPRAFTER_CLI_EGRESS_FIELD_MANAGER
            )),
        }],
        payload: EgressSetPayload {
            target,
            profile,
            git_managed,
        },
    });
    Ok(EgressSetPrepared::Ready {
        profile,
        git_managed,
        plan,
    })
}

pub fn set_execute_with(
    access: &ClusterAccess,
    plan: Plan<EgressSetPayload>,
    cancel: &CancellationToken,
) -> CoreResult<EgressSetExecuted> {
    cancel.check()?;
    let payload = plan.payload;
    if access.target().name() != payload.target.name() {
        return Ok(EgressSetExecuted::WrongTarget {
            expected: access.target().name().to_string(),
            carried: payload.target.name().to_string(),
        });
    }
    let manifest = json!({
        "apiVersion": "apprafter.io/v1alpha1",
        "kind": "PlatformStack",
        "metadata": {
            "name": PLATFORMSTACK_NAME,
            "namespace": PLATFORMSTACK_NAMESPACE,
        },
        "spec": {
            "network": {
                "egress": {
                    "profile": payload.profile.as_str(),
                }
            }
        }
    });
    let writes = access
        .kube()
        .networking_writes()
        .expect("ClusterAccess opens KubectlKube which implements KubeNetworkingWrite");
    match writes.apply_server_side(&manifest, APPRAFTER_CLI_EGRESS_FIELD_MANAGER, cancel)? {
        KubeDataApplied::Applied => Ok(EgressSetExecuted::Applied {
            profile: payload.profile,
            git_managed: payload.git_managed,
        }),
        KubeDataApplied::Refused { kind } => Ok(EgressSetExecuted::Refused { kind }),
        KubeDataApplied::Unknown => Ok(EgressSetExecuted::Unknown),
    }
}

impl ClusterAccess {
    pub fn network_egress_show(&self, cancel: &CancellationToken) -> CoreResult<EgressStatus> {
        show_with(self.kube(), cancel)
    }

    pub fn network_egress_set_prepare(
        &self,
        profile: EgressProfile,
        cancel: &CancellationToken,
    ) -> CoreResult<EgressSetPrepared> {
        set_prepare_with(self.kube(), self.target().clone(), profile, cancel)
    }

    pub fn network_egress_set_execute(
        &self,
        plan: Plan<EgressSetPayload>,
        cancel: &CancellationToken,
    ) -> CoreResult<EgressSetExecuted> {
        set_execute_with(self, plan, cancel)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kube::{platformstack_managed_fields_args, FakeKube, FakeReply};

    #[test]
    fn show_with_detects_unset_default_and_git_managed_fields() {
        let kube_unset = FakeKube::new().on(
            platformstack_managed_fields_args(),
            FakeReply::Out(
                json!({
                    "metadata": {
                        "name": "default",
                        "namespace": "apprafter-system",
                        "managedFields": [
                            {
                                "manager": "apprafter-cli-egress",
                                "fieldsV1": { "f:spec": { "f:network": { "f:egress": {} } } }
                            }
                        ]
                    },
                    "spec": {}
                })
                .to_string(),
            ),
        );
        let status = show_with(&kube_unset, &CancellationToken::new()).unwrap();
        assert!(!status.platform_stack_missing);
        assert_eq!(status.profile, EgressProfile::Internet);
        assert!(!status.explicit);
        assert!(!status.git_managed);

        let kube_argo = FakeKube::new().on(
            platformstack_managed_fields_args(),
            FakeReply::Out(
                json!({
                    "metadata": {
                        "name": "default",
                        "namespace": "apprafter-system",
                        "managedFields": [
                            {
                                "manager": "argocd-controller",
                                "fieldsV1": { "f:spec": { "f:network": { "f:egress": {} } } }
                            }
                        ]
                    },
                    "spec": { "network": { "egress": { "profile": "strict" } } }
                })
                .to_string(),
            ),
        );
        let status_argo = show_with(&kube_argo, &CancellationToken::new()).unwrap();
        assert_eq!(status_argo.profile, EgressProfile::Strict);
        assert!(status_argo.explicit);
        assert!(status_argo.git_managed);
    }
}
