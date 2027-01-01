// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! Zero-downtime credential rotation trigger for `apprafter app rotate-credentials`
//! (WI-1253 / D.6). Shared prepare/execute seam so Desktop prepares a bounded review,
//! filters optional claim names, patches `apprafter.io/rotate-credentials` on matching
//! `ResourceClaim` objects, and reports per-claim receipts without claiming rollout
//! completion.

use std::collections::BTreeSet;

use serde::Serialize;
use serde_json::Value;

use crate::apps::{named_managed_registration, workload_refs};
use crate::cancel::CancellationToken;
use crate::cluster::ClusterAccess;
use crate::error::CoreResult;
use crate::kube::data::KubeDataApplied;
use crate::kube::rotate::{KubeRotateWrite, RESOURCECLAIM_RESOURCE, ROTATE_CREDENTIALS_ANNOTATION};
use crate::kube::{Kube, KubeErrorKind, KubeList, KubeScope};
use crate::op::{ChangeAction, Plan, PlanClass, PlannedChange};
use crate::report::{Event, Reporter};
use crate::target_ref::TargetRef;

const APPS_PROJECT: &str = "apps";

fn is_credential_bearing_claim_type(claim_type: &str) -> bool {
    matches!(claim_type, "pg" | "redis" | "jetstream")
}

fn claim_owned_by(claim: &Value, owner: &str) -> bool {
    claim
        .pointer("/metadata/ownerReferences")
        .and_then(Value::as_array)
        .map(|refs| {
            refs.iter().any(|r| {
                r.get("kind").and_then(Value::as_str) == Some("Application")
                    && r.get("name").and_then(Value::as_str) == Some(owner)
            })
        })
        .unwrap_or(false)
}

/// One credential-bearing `ResourceClaim` selected for rotation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct RotationClaimTarget {
    pub name: String,
    pub namespace: String,
    pub claim_type: String,
    pub current_phase: Option<String>,
    pub prev_generation: i64,
}

/// Typed refusal returned when rotation cannot be prepared.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "why",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum NoRotateCredentialsPlan {
    InvalidName {
        name: String,
    },
    Missing {
        selected: String,
    },
    NoObservedInventory {
        selected: String,
    },
    NoCredentialClaims {
        selected: String,
    },
    NoMatchingClaim {
        filter: String,
        available: Vec<String>,
    },
}

/// Rust-only plan payload held in `OperationManager` (never serialized across IPC).
#[derive(Debug, Clone)]
pub struct RotateCredentialsPlanPayload {
    pub target: TargetRef,
    pub registration: String,
    pub targets: Vec<RotationClaimTarget>,
}

/// Result of preparing a credential rotation review.
#[derive(Debug, Clone, Serialize)]
#[serde(
    tag = "prepare",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum RotateCredentialsPrepared {
    Ready {
        registration: String,
        targets: Vec<RotationClaimTarget>,
        plan: Box<Plan<RotateCredentialsPlanPayload>>,
    },
    Refused {
        why: NoRotateCredentialsPlan,
    },
}

/// Outcome of patching one `ResourceClaim` rotation annotation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum RotateClaimOutcome {
    Triggered,
    Refused { kind: KubeErrorKind },
    Unknown,
    NotAttempted,
}

/// Per-claim receipt returned after executing a rotation plan.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct RotateClaimReceipt {
    pub name: String,
    pub namespace: String,
    pub claim_type: String,
    pub outcome: RotateClaimOutcome,
}

/// Typed outcome returned after executing a held credential rotation plan.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "rotated",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum RotateCredentialsExecuted {
    Triggered {
        registration: String,
        requested_at: String,
        receipts: Vec<RotateClaimReceipt>,
    },
    Stopped {
        registration: String,
        requested_at: String,
        receipts: Vec<RotateClaimReceipt>,
        not_attempted: Vec<String>,
    },
    Refused {
        detail: String,
    },
}

/// Pure selector matching credential-bearing `ResourceClaim`s owned by `owners`
/// and optionally filtered by exact name, `<type>/<name>`, or `-<filter>` suffix.
pub fn select_rotation_targets(
    claims: &[Value],
    owners: &[(String, String)],
    filter: Option<&str>,
) -> Result<Vec<RotationClaimTarget>, NoRotateCredentialsPlan> {
    let mut seen = BTreeSet::new();
    let mut available = Vec::new();
    for item in claims {
        let Some(ns) = item.pointer("/metadata/namespace").and_then(Value::as_str) else {
            continue;
        };
        let owned = owners
            .iter()
            .any(|(owner_ns, owner_name)| ns == owner_ns && claim_owned_by(item, owner_name));
        if !owned {
            continue;
        }
        let claim_type = item
            .pointer("/spec/type")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if !is_credential_bearing_claim_type(claim_type) {
            continue;
        }
        let Some(name) = item.pointer("/metadata/name").and_then(Value::as_str) else {
            continue;
        };
        if !seen.insert((ns.to_string(), name.to_string())) {
            continue;
        }
        let current_phase = item
            .pointer("/status/credentials/phase")
            .and_then(Value::as_str)
            .map(ToOwned::to_owned);
        let prev_generation = item
            .pointer("/status/credentials/generation")
            .and_then(Value::as_i64)
            .unwrap_or(0);
        available.push(RotationClaimTarget {
            name: name.to_string(),
            namespace: ns.to_string(),
            claim_type: claim_type.to_string(),
            current_phase,
            prev_generation,
        });
    }

    available.sort_by(|a, b| a.namespace.cmp(&b.namespace).then(a.name.cmp(&b.name)));

    if available.is_empty() {
        return Err(NoRotateCredentialsPlan::NoCredentialClaims {
            selected: String::new(),
        });
    }

    let Some(raw_filter) = filter.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(available);
    };

    let matched: Vec<RotationClaimTarget> = available
        .iter()
        .filter(|t| {
            let typed = format!("{}/{}", t.claim_type, t.name);
            let suffix = format!("-{raw_filter}");
            t.name == raw_filter || typed == raw_filter || t.name.ends_with(&suffix)
        })
        .cloned()
        .collect();

    if matched.is_empty() {
        return Err(NoRotateCredentialsPlan::NoMatchingClaim {
            filter: raw_filter.to_string(),
            available: available
                .iter()
                .map(|t| format!("{} ({})", t.name, t.claim_type))
                .collect(),
        });
    }

    Ok(matched)
}

/// Prepare a bounded credential rotation review using an open [`ClusterAccess`].
pub fn rotate_credentials_prepare(
    access: &ClusterAccess,
    registration: &str,
    claim_filter: Option<&str>,
    cancel: &CancellationToken,
) -> CoreResult<RotateCredentialsPrepared> {
    prepare_with(
        access.kube(),
        access.target().clone(),
        registration,
        claim_filter,
        cancel,
    )
}

/// Prepare a bounded credential rotation review over any [`Kube`] implementation.
pub fn prepare_with(
    kube: &dyn Kube,
    target: TargetRef,
    registration: &str,
    claim_filter: Option<&str>,
    cancel: &CancellationToken,
) -> CoreResult<RotateCredentialsPrepared> {
    cancel.check()?;
    let selected = registration.trim();
    if selected.is_empty() {
        return Ok(RotateCredentialsPrepared::Refused {
            why: NoRotateCredentialsPlan::InvalidName {
                name: registration.to_string(),
            },
        });
    }

    let Some(reg) = named_managed_registration(kube, selected, APPS_PROJECT, false, cancel)? else {
        return Ok(RotateCredentialsPrepared::Refused {
            why: NoRotateCredentialsPlan::Missing {
                selected: selected.to_string(),
            },
        });
    };

    let refs = workload_refs(&reg);
    let mut namespaces = BTreeSet::new();
    let mut owners = Vec::new();
    for r in refs {
        if let Some(ns) = r.namespace {
            namespaces.insert(ns.clone());
            owners.push((ns, r.name));
        }
    }
    if namespaces.is_empty() {
        return Ok(RotateCredentialsPrepared::Refused {
            why: NoRotateCredentialsPlan::NoObservedInventory {
                selected: selected.to_string(),
            },
        });
    }

    let mut all_claims = Vec::new();
    for ns in &namespaces {
        cancel.check()?;
        let list = kube.list(
            &KubeList {
                resource: RESOURCECLAIM_RESOURCE,
                selector: "",
                scope: KubeScope::Namespace(ns),
            },
            cancel,
        )?;
        all_claims.extend(list);
    }

    let targets = match select_rotation_targets(&all_claims, &owners, claim_filter) {
        Ok(found) => found,
        Err(NoRotateCredentialsPlan::NoCredentialClaims { .. }) => {
            return Ok(RotateCredentialsPrepared::Refused {
                why: NoRotateCredentialsPlan::NoCredentialClaims {
                    selected: selected.to_string(),
                },
            });
        }
        Err(why) => return Ok(RotateCredentialsPrepared::Refused { why }),
    };

    let changes = targets
        .iter()
        .map(|t| {
            let phase = t.current_phase.as_deref().unwrap_or("unreported");
            PlannedChange {
                kind: "ResourceClaim".to_string(),
                object: format!("{}/{}", t.namespace, t.name),
                action: ChangeAction::Update,
                detail: Some(format!(
                    "{} claim (phase: {phase}) — set {ROTATE_CREDENTIALS_ANNOTATION} to start zero-downtime rotation",
                    t.claim_type
                )),
            }
        })
        .collect();

    let plan = Plan {
        class: PlanClass::Bounded,
        title: format!("Rotate credentials · {selected}"),
        changes,
        payload: RotateCredentialsPlanPayload {
            target,
            registration: selected.to_string(),
            targets: targets.clone(),
        },
    };

    Ok(RotateCredentialsPrepared::Ready {
        registration: selected.to_string(),
        targets,
        plan: Box::new(plan),
    })
}

/// Execute a held credential rotation plan using an open [`ClusterAccess`].
pub fn rotate_credentials_execute(
    access: &ClusterAccess,
    plan: Plan<RotateCredentialsPlanPayload>,
    reporter: &dyn Reporter,
    cancel: &CancellationToken,
) -> CoreResult<RotateCredentialsExecuted> {
    let Some(transport) = access.kube().rotate_transport() else {
        return Ok(RotateCredentialsExecuted::Refused {
            detail: "credential rotation transport is unavailable for this cluster access"
                .to_string(),
        });
    };
    let token = jiff::Timestamp::now().to_string();
    execute_with(transport, access.target(), plan, &token, reporter, cancel)
}

/// Execute a held credential rotation plan over any [`KubeRotateWrite`] transport.
pub fn execute_with(
    transport: &dyn KubeRotateWrite,
    expected_target: &TargetRef,
    plan: Plan<RotateCredentialsPlanPayload>,
    token: &str,
    reporter: &dyn Reporter,
    cancel: &CancellationToken,
) -> CoreResult<RotateCredentialsExecuted> {
    cancel.check()?;
    if plan.payload.target.name() != expected_target.name() {
        return Ok(RotateCredentialsExecuted::Refused {
            detail: format!(
                "plan target '{}' does not match active target '{}'",
                plan.payload.target.name(),
                expected_target.name()
            ),
        });
    }

    let total = plan.payload.targets.len() as u64;
    let mut receipts = Vec::with_capacity(plan.payload.targets.len());
    let mut not_attempted = Vec::new();
    let mut stopped = false;

    reporter.report(Event::Stage {
        index: 1,
        total: 1,
        title: format!(
            "Triggering credential rotation on {}",
            plan.payload.registration
        ),
    });

    for (idx, claim) in plan.payload.targets.iter().enumerate() {
        if stopped {
            not_attempted.push(format!("{}/{}", claim.namespace, claim.name));
            receipts.push(RotateClaimReceipt {
                name: claim.name.clone(),
                namespace: claim.namespace.clone(),
                claim_type: claim.claim_type.clone(),
                outcome: RotateClaimOutcome::NotAttempted,
            });
            continue;
        }
        cancel.check()?;
        let outcome = match transport.patch_resource_claim_rotation(
            &claim.namespace,
            &claim.name,
            token,
            cancel,
        )? {
            KubeDataApplied::Applied => RotateClaimOutcome::Triggered,
            KubeDataApplied::Refused { kind } => {
                stopped = true;
                RotateClaimOutcome::Refused { kind }
            }
            KubeDataApplied::Unknown => {
                stopped = true;
                RotateClaimOutcome::Unknown
            }
        };
        receipts.push(RotateClaimReceipt {
            name: claim.name.clone(),
            namespace: claim.namespace.clone(),
            claim_type: claim.claim_type.clone(),
            outcome,
        });
        reporter.report(Event::Progress {
            done: (idx + 1) as u64,
            total: Some(total),
            unit: "claims".to_string(),
        });
    }

    if stopped {
        Ok(RotateCredentialsExecuted::Stopped {
            registration: plan.payload.registration,
            requested_at: token.to_string(),
            receipts,
            not_attempted,
        })
    } else {
        Ok(RotateCredentialsExecuted::Triggered {
            registration: plan.payload.registration,
            requested_at: token.to_string(),
            receipts,
        })
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use serde_json::json;

    use super::*;
    use crate::kube::{FakeKube, FakeReply, KubeGet};
    use crate::report::NullReporter;
    use crate::rollup::ARGOCD_NAMESPACE;

    fn managed_reg(name: &str, ns: &str, workload: &str) -> Value {
        json!({
            "apiVersion": "argoproj.io/v1alpha1",
            "kind": "Application",
            "metadata": {
                "name": name,
                "namespace": ARGOCD_NAMESPACE,
                "labels": {
                    "apprafter.io/managed-by": "apprafter"
                }
            },
            "spec": {
                "project": "apps",
                "destination": { "namespace": ns }
            },
            "status": {
                "resources": [
                    {
                        "group": "apprafter.io",
                        "kind": "Application",
                        "namespace": ns,
                        "name": workload
                    }
                ]
            }
        })
    }

    fn claim(name: &str, ns: &str, owner: &str, claim_type: &str, phase: Option<&str>) -> Value {
        let mut status = json!({});
        if let Some(p) = phase {
            status["credentials"] = json!({ "phase": p, "generation": 2 });
        }
        json!({
            "metadata": {
                "name": name,
                "namespace": ns,
                "ownerReferences": [{ "kind": "Application", "name": owner }]
            },
            "spec": { "type": claim_type },
            "status": status
        })
    }

    struct RecordingRotate {
        calls: Mutex<Vec<(String, String, String)>>,
        replies: Mutex<Vec<KubeDataApplied>>,
    }

    impl KubeRotateWrite for RecordingRotate {
        fn patch_resource_claim_rotation(
            &self,
            namespace: &str,
            name: &str,
            token: &str,
            _cancel: &CancellationToken,
        ) -> CoreResult<KubeDataApplied> {
            self.calls.lock().unwrap().push((
                namespace.to_string(),
                name.to_string(),
                token.to_string(),
            ));
            let mut replies = self.replies.lock().unwrap();
            Ok(if replies.is_empty() {
                KubeDataApplied::Applied
            } else {
                replies.remove(0)
            })
        }
    }

    #[test]
    fn select_rotation_targets_filters_non_credentials_and_matches_filter_forms() {
        let owners = vec![("prod".to_string(), "web".to_string())];
        let claims = vec![
            claim("web-pg", "prod", "web", "pg", Some("Idle")),
            claim("web-redis", "prod", "web", "redis", None),
            claim("web-disk", "prod", "web", "disk", None),
            claim("other-pg", "prod", "other", "pg", None),
            claim("web-pg", "other-ns", "web", "pg", None),
        ];

        let all = select_rotation_targets(&claims, &owners, None).unwrap();
        assert_eq!(all.len(), 2);
        assert_eq!(all[0].name, "web-pg");
        assert_eq!(all[1].name, "web-redis");

        let by_suffix = select_rotation_targets(&claims, &owners, Some("pg")).unwrap();
        assert_eq!(by_suffix.len(), 1);
        assert_eq!(by_suffix[0].name, "web-pg");

        let by_typed = select_rotation_targets(&claims, &owners, Some("redis/web-redis")).unwrap();
        assert_eq!(by_typed.len(), 1);
        assert_eq!(by_typed[0].name, "web-redis");

        let miss = select_rotation_targets(&claims, &owners, Some("jetstream")).unwrap_err();
        assert_eq!(
            miss,
            NoRotateCredentialsPlan::NoMatchingClaim {
                filter: "jetstream".to_string(),
                available: vec!["web-pg (pg)".to_string(), "web-redis (redis)".to_string()],
            }
        );
    }

    #[test]
    fn prepare_with_handles_missing_no_claims_and_ready_plan() {
        let cancel = CancellationToken::new();
        let target = TargetRef::test_named("prod");

        let blank = prepare_with(&FakeKube::new(), target.clone(), "   ", None, &cancel).unwrap();
        assert!(matches!(
            blank,
            RotateCredentialsPrepared::Refused {
                why: NoRotateCredentialsPlan::InvalidName { .. }
            }
        ));

        let reg_q = KubeGet {
            resource: "application.argoproj.io",
            name: Some("web-prod"),
            scope: KubeScope::Namespace(ARGOCD_NAMESPACE),
        };
        let claims_q = KubeList {
            resource: RESOURCECLAIM_RESOURCE,
            selector: "",
            scope: KubeScope::Namespace("demo"),
        };

        let missing = prepare_with(
            &FakeKube::new().on_get(
                &reg_q,
                FakeReply::Fail {
                    exit: 1,
                    stderr: "Error from server (NotFound): applications.argoproj.io \"web-prod\" not found\n".into(),
                },
            ),
            target.clone(),
            "web-prod",
            None,
            &cancel,
        )
        .unwrap();
        assert!(matches!(
            missing,
            RotateCredentialsPrepared::Refused {
                why: NoRotateCredentialsPlan::Missing { .. }
            }
        ));

        let kube = FakeKube::new()
            .on_get(
                &reg_q,
                FakeReply::Out(managed_reg("web-prod", "demo", "web").to_string()),
            )
            .on_list(
                &claims_q,
                FakeReply::Out(
                    json!({
                        "items": [
                            claim("web-pg", "demo", "web", "pg", Some("Idle")),
                            claim("web-js", "demo", "web", "jetstream", None),
                        ]
                    })
                    .to_string(),
                ),
            );

        let prepared = prepare_with(&kube, target, "web-prod", None, &cancel).unwrap();
        let RotateCredentialsPrepared::Ready {
            registration,
            targets,
            plan,
        } = prepared
        else {
            panic!("expected ready plan");
        };
        assert_eq!(registration, "web-prod");
        assert_eq!(targets.len(), 2);
        assert_eq!(plan.class, PlanClass::Bounded);
        assert_eq!(plan.changes.len(), 2);
        kube.assert_all_answered();
    }

    #[test]
    fn execute_with_stops_on_first_failure_and_marks_tail_not_attempted() {
        let cancel = CancellationToken::new();
        let target = TargetRef::test_named("prod");
        let targets = vec![
            RotationClaimTarget {
                name: "web-pg".to_string(),
                namespace: "demo".to_string(),
                claim_type: "pg".to_string(),
                current_phase: Some("Idle".to_string()),
                prev_generation: 1,
            },
            RotationClaimTarget {
                name: "web-redis".to_string(),
                namespace: "demo".to_string(),
                claim_type: "redis".to_string(),
                current_phase: None,
                prev_generation: 0,
            },
            RotationClaimTarget {
                name: "web-js".to_string(),
                namespace: "demo".to_string(),
                claim_type: "jetstream".to_string(),
                current_phase: None,
                prev_generation: 0,
            },
        ];
        let plan = Plan {
            class: PlanClass::Bounded,
            title: "Rotate credentials · web-prod".to_string(),
            changes: vec![],
            payload: RotateCredentialsPlanPayload {
                target: target.clone(),
                registration: "web-prod".to_string(),
                targets: targets.clone(),
            },
        };

        let ok_transport = RecordingRotate {
            calls: Mutex::new(vec![]),
            replies: Mutex::new(vec![]),
        };
        let executed = execute_with(
            &ok_transport,
            &target,
            plan.clone(),
            "2027-01-01T16:00:00Z",
            &NullReporter,
            &cancel,
        )
        .unwrap();
        assert!(matches!(
            executed,
            RotateCredentialsExecuted::Triggered { ref receipts, .. } if receipts.len() == 3
        ));
        assert_eq!(ok_transport.calls.lock().unwrap().len(), 3);

        let partial_transport = RecordingRotate {
            calls: Mutex::new(vec![]),
            replies: Mutex::new(vec![
                KubeDataApplied::Applied,
                KubeDataApplied::Refused {
                    kind: KubeErrorKind::Forbidden,
                },
            ]),
        };
        let stopped = execute_with(
            &partial_transport,
            &target,
            plan,
            "2027-01-01T16:01:00Z",
            &NullReporter,
            &cancel,
        )
        .unwrap();
        match stopped {
            RotateCredentialsExecuted::Stopped {
                receipts,
                not_attempted,
                ..
            } => {
                assert_eq!(receipts[0].outcome, RotateClaimOutcome::Triggered);
                assert_eq!(
                    receipts[1].outcome,
                    RotateClaimOutcome::Refused {
                        kind: KubeErrorKind::Forbidden
                    }
                );
                assert_eq!(receipts[2].outcome, RotateClaimOutcome::NotAttempted);
                assert_eq!(not_attempted, vec!["demo/web-js".to_string()]);
            }
            other => panic!("expected Stopped, got {other:?}"),
        }
        assert_eq!(partial_transport.calls.lock().unwrap().len(), 2);
    }

    #[test]
    fn execute_with_refuses_mismatched_target() {
        let cancel = CancellationToken::new();
        let plan = Plan {
            class: PlanClass::Bounded,
            title: "Rotate credentials · web-prod".to_string(),
            changes: vec![],
            payload: RotateCredentialsPlanPayload {
                target: TargetRef::test_named("staging"),
                registration: "web-prod".to_string(),
                targets: vec![],
            },
        };
        let transport = RecordingRotate {
            calls: Mutex::new(vec![]),
            replies: Mutex::new(vec![]),
        };
        let out = execute_with(
            &transport,
            &TargetRef::test_named("prod"),
            plan,
            "2027-01-01T16:02:00Z",
            &NullReporter,
            &cancel,
        )
        .unwrap();
        assert!(matches!(out, RotateCredentialsExecuted::Refused { .. }));
        assert!(transport.calls.lock().unwrap().is_empty());
    }
}
