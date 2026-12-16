// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! Focused execute tests for guarded platform-scope MigrationPlan rejection (D.7, WI-1182).

use std::collections::VecDeque;
use std::sync::Mutex;

use serde_json::{json, Value};

use super::super::{
    prepare_migration_rejection, NoMigrationRejection, RejectPlanPayload, RejectPrepared,
    SCOPE_PLATFORM,
};
use super::{
    execute_migration_rejection, MigrationRejectExecuted, MigrationRejectionFact,
    NoMigrationRejectionExecution,
};
use crate::cancel::CancellationToken;
use crate::error::{CoreError, CoreResult};
use crate::kube::{
    FakeKube, FakeReply, KubeApprovalPatched, KubeErrorKind, KubeGet, KubeList, KubeMigrationWrite,
    KubeRejectionPatched, KubeScope, KubeVersion,
};
use crate::migration::PHASE_PENDING_APPROVAL;
use crate::op::{Plan, PlanClass};
use crate::target_ref::TargetRef;

fn target_ref(name: &str) -> TargetRef {
    let dir = tempfile::tempdir().unwrap();
    let ctx = crate::context::Context::for_desktop(dir.path().to_path_buf(), "http://127.0.0.1:1");
    let t = cli_core::target::Target {
        name: name.into(),
        config: cli_core::target::TargetConfig {
            provider: "hetzner-cloud".into(),
            ..Default::default()
        },
        credentials: cli_core::TargetCredentials::default(),
    };
    cli_core::save_target(&ctx.store(), &t).unwrap();
    TargetRef::named(&ctx, name).unwrap()
}

fn plan_get(namespace: &'static str, name: &'static str) -> KubeGet<'static> {
    KubeGet {
        resource: "migrationplan",
        name: Some(name),
        scope: KubeScope::Namespace(namespace),
    }
}

fn plan_object(
    namespace: &str,
    name: &str,
    uid: &str,
    rv: &str,
    scope_type: &str,
    phase: Option<&str>,
) -> Value {
    let mut plan = json!({
        "apiVersion": "apprafter.io/v1alpha1",
        "kind": "MigrationPlan",
        "metadata": {
            "name": name,
            "namespace": namespace,
            "uid": uid,
            "resourceVersion": rv,
            "creationTimestamp": "2026-10-16T09:00:00Z"
        },
        "spec": {
            "scope": { "type": scope_type },
            "risks": { "classification": "requires-restart" }
        }
    });
    if scope_type == SCOPE_PLATFORM {
        plan["spec"]["scope"]["platform"] = json!({ "components": ["cilium"] });
    }
    if let Some(phase) = phase {
        plan["status"]["phase"] = json!(phase);
    }
    plan
}

fn out(value: &Value) -> FakeReply {
    FakeReply::Out(serde_json::to_string(value).unwrap())
}

fn prepared_platform(reads: &FakeKube, target: &TargetRef) -> RejectPlanPayload {
    match prepare_migration_rejection(
        reads,
        target,
        "apprafter-system",
        "platform-bump",
        &CancellationToken::new(),
    )
    .expect("prepare failed")
    {
        RejectPrepared::Ready { plan, .. } => plan.payload,
        other => panic!("expected Ready, got {other:?}"),
    }
}

fn into_plan(payload: RejectPlanPayload) -> Plan<RejectPlanPayload> {
    Plan {
        class: PlanClass::Bounded,
        title: "test".to_string(),
        changes: Vec::new(),
        payload,
    }
}

#[derive(Debug, Clone)]
struct PatchCall {
    name: String,
    namespace: String,
    uid: String,
    resource_version: String,
}

struct RejectionRig {
    reads: FakeKube,
    patches: Mutex<Vec<PatchCall>>,
    verdicts: Mutex<VecDeque<CoreResult<KubeRejectionPatched>>>,
    readbacks: Mutex<VecDeque<CoreResult<Option<Value>>>>,
    cancel_after_read: Mutex<Option<(usize, CancellationToken)>>,
    read_count: Mutex<usize>,
}

impl RejectionRig {
    fn new(reads: FakeKube) -> Self {
        Self {
            reads,
            patches: Mutex::new(Vec::new()),
            verdicts: Mutex::new(VecDeque::new()),
            readbacks: Mutex::new(VecDeque::new()),
            cancel_after_read: Mutex::new(None),
            read_count: Mutex::new(0),
        }
    }

    fn queue(&self, verdict: CoreResult<KubeRejectionPatched>) {
        self.verdicts.lock().unwrap().push_back(verdict);
    }

    fn stage_readback(&self, answer: CoreResult<Option<Value>>) {
        self.readbacks.lock().unwrap().push_back(answer);
    }
}

impl crate::kube::Kube for RejectionRig {
    fn server_version(&self, cancel: &CancellationToken) -> CoreResult<KubeVersion> {
        self.reads.server_version(cancel)
    }

    fn get(&self, what: &KubeGet<'_>, cancel: &CancellationToken) -> CoreResult<Option<Value>> {
        if !self.patches.lock().unwrap().is_empty() {
            if let Some(readback) = self.readbacks.lock().unwrap().pop_front() {
                return readback;
            }
        }
        let ans = self.reads.get(what, cancel);
        let mut count = self.read_count.lock().unwrap();
        *count += 1;
        if let Some((after, ref tok)) = *self.cancel_after_read.lock().unwrap() {
            if *count >= after {
                tok.cancel();
            }
        }
        ans
    }

    fn list(&self, what: &KubeList<'_>, cancel: &CancellationToken) -> CoreResult<Vec<Value>> {
        self.reads.list(what, cancel)
    }

    fn raw(&self, path: &str, cancel: &CancellationToken) -> CoreResult<Result<Value, String>> {
        self.reads.raw(path, cancel)
    }
}

impl KubeMigrationWrite for RejectionRig {
    fn patch_plan_approval(
        &self,
        _name: &str,
        _namespace: &str,
        _uid: &str,
        _resource_version: &str,
        _cancel: &CancellationToken,
    ) -> CoreResult<KubeApprovalPatched> {
        unreachable!("unexpected approval patch on RejectionRig")
    }

    fn patch_plan_rejection(
        &self,
        name: &str,
        namespace: &str,
        uid: &str,
        resource_version: &str,
        _cancel: &CancellationToken,
    ) -> CoreResult<KubeRejectionPatched> {
        self.patches.lock().unwrap().push(PatchCall {
            name: name.to_string(),
            namespace: namespace.to_string(),
            uid: uid.to_string(),
            resource_version: resource_version.to_string(),
        });
        self.verdicts
            .lock()
            .unwrap()
            .pop_front()
            .expect("unscripted rejection patch")
    }
}

#[test]
fn valid_confirm_sends_one_guarded_patch_and_returns_recorded() {
    let target = target_ref("prod-eu");
    let get = plan_get("apprafter-system", "platform-bump");
    let obj = plan_object(
        "apprafter-system",
        "platform-bump",
        "uid-p1",
        "420",
        SCOPE_PLATFORM,
        Some(PHASE_PENDING_APPROVAL),
    );
    let prep_reads = FakeKube::new().on_get(&get, out(&obj));
    let payload = prepared_platform(&prep_reads, &target);

    let rig = RejectionRig::new(FakeKube::new().on_get(&get, out(&obj)));
    rig.queue(Ok(KubeRejectionPatched::Recorded));

    let res =
        execute_migration_rejection(&rig, &target, into_plan(payload), &CancellationToken::new())
            .expect("execute failed");
    assert_eq!(
        res,
        MigrationRejectExecuted::Patched {
            target: Some("prod-eu".into()),
            namespace: "apprafter-system".into(),
            name: "platform-bump".into(),
            rejection: MigrationRejectionFact::Recorded,
        }
    );
    let patches = rig.patches.lock().unwrap();
    assert_eq!(patches.len(), 1);
    assert_eq!(patches[0].namespace, "apprafter-system");
    assert_eq!(patches[0].name, "platform-bump");
    assert_eq!(patches[0].uid, "uid-p1");
    assert_eq!(patches[0].resource_version, "420");
}

#[test]
fn scope_changed_or_app_scope_never_patches_and_wrong_target_refuses_before_read() {
    let prod = target_ref("prod-eu");
    let staging = target_ref("staging");
    let get = plan_get("apprafter-system", "platform-bump");
    let orig = plan_object(
        "apprafter-system",
        "platform-bump",
        "uid-p1",
        "420",
        SCOPE_PLATFORM,
        Some(PHASE_PENDING_APPROVAL),
    );
    let payload = prepared_platform(&FakeKube::new().on_get(&get, out(&orig)), &prod);

    // Wrong target refuses before reading.
    let rig_wrong = RejectionRig::new(FakeKube::new());
    let res_wrong = execute_migration_rejection(
        &rig_wrong,
        &staging,
        into_plan(payload.clone()),
        &CancellationToken::new(),
    )
    .unwrap();
    assert_eq!(
        res_wrong,
        MigrationRejectExecuted::Refused {
            why: NoMigrationRejectionExecution::WrongTarget {
                expected: "staging".into(),
                carried: "prod-eu".into(),
            }
        }
    );
    assert!(rig_wrong.patches.lock().unwrap().is_empty());

    // Replaced with application-scope object in apprafter-system -> Refused(UnsupportedScope), zero patches.
    let app_obj = plan_object(
        "apprafter-system",
        "platform-bump",
        "uid-p1",
        "421",
        "application",
        Some(PHASE_PENDING_APPROVAL),
    );
    let rig_app = RejectionRig::new(FakeKube::new().on_get(&get, out(&app_obj)));
    let res_app = execute_migration_rejection(
        &rig_app,
        &prod,
        into_plan(payload.clone()),
        &CancellationToken::new(),
    )
    .unwrap();
    assert_eq!(
        res_app,
        MigrationRejectExecuted::Refused {
            why: NoMigrationRejectionExecution::ReviewRefused {
                why: NoMigrationRejection::UnsupportedScope {
                    namespace: "apprafter-system".into(),
                    name: "platform-bump".into(),
                    observed_scope: Some("application".into()),
                }
            }
        }
    );
    assert!(rig_app.patches.lock().unwrap().is_empty());

    // Moved resourceVersion -> NoLongerAsReviewed, zero patches.
    let moved_obj = plan_object(
        "apprafter-system",
        "platform-bump",
        "uid-p1",
        "421",
        SCOPE_PLATFORM,
        Some(PHASE_PENDING_APPROVAL),
    );
    let rig_moved = RejectionRig::new(FakeKube::new().on_get(&get, out(&moved_obj)));
    let res_moved = execute_migration_rejection(
        &rig_moved,
        &prod,
        into_plan(payload),
        &CancellationToken::new(),
    )
    .unwrap();
    assert_eq!(
        res_moved,
        MigrationRejectExecuted::Refused {
            why: NoMigrationRejectionExecution::NoLongerAsReviewed {
                namespace: "apprafter-system".into(),
                name: "platform-bump".into(),
            }
        }
    );
    assert!(rig_moved.patches.lock().unwrap().is_empty());
}

#[test]
fn conflict_forbidden_unknown_readback_not_attempted_and_cancel() {
    let target = target_ref("prod-eu");
    let get = plan_get("apprafter-system", "platform-bump");
    let orig = plan_object(
        "apprafter-system",
        "platform-bump",
        "uid-p1",
        "420",
        SCOPE_PLATFORM,
        Some(PHASE_PENDING_APPROVAL),
    );
    let payload = prepared_platform(&FakeKube::new().on_get(&get, out(&orig)), &target);

    // 409 Conflict
    let rig = RejectionRig::new(FakeKube::new().on_get(&get, out(&orig)));
    rig.queue(Ok(KubeRejectionPatched::Conflict));
    assert_eq!(
        execute_migration_rejection(
            &rig,
            &target,
            into_plan(payload.clone()),
            &CancellationToken::new()
        )
        .unwrap(),
        MigrationRejectExecuted::Patched {
            target: Some("prod-eu".into()),
            namespace: "apprafter-system".into(),
            name: "platform-bump".into(),
            rejection: MigrationRejectionFact::Conflict,
        }
    );

    // 403 Forbidden (webhook/RBAC denial)
    let rig_403 = RejectionRig::new(FakeKube::new().on_get(&get, out(&orig)));
    rig_403.queue(Ok(KubeRejectionPatched::Refused {
        kind: KubeErrorKind::Forbidden,
    }));
    assert_eq!(
        execute_migration_rejection(
            &rig_403,
            &target,
            into_plan(payload.clone()),
            &CancellationToken::new()
        )
        .unwrap(),
        MigrationRejectExecuted::Patched {
            target: Some("prod-eu".into()),
            namespace: "apprafter-system".into(),
            name: "platform-bump".into(),
            rejection: MigrationRejectionFact::Refused {
                kind: KubeErrorKind::Forbidden
            },
        }
    );

    // Unknown -> one exact readback without retry
    let rig_unknown = RejectionRig::new(FakeKube::new().on_get(&get, out(&orig)));
    rig_unknown.queue(Ok(KubeRejectionPatched::Unknown));
    rig_unknown.stage_readback(Ok(Some(plan_object(
        "apprafter-system",
        "platform-bump",
        "uid-p1",
        "425",
        SCOPE_PLATFORM,
        Some("rejected"),
    ))));
    assert_eq!(
        execute_migration_rejection(
            &rig_unknown,
            &target,
            into_plan(payload.clone()),
            &CancellationToken::new()
        )
        .unwrap(),
        MigrationRejectExecuted::Patched {
            target: Some("prod-eu".into()),
            namespace: "apprafter-system".into(),
            name: "platform-bump".into(),
            rejection: MigrationRejectionFact::Unknown {
                observed_phase: Some("rejected".into())
            },
        }
    );
    assert_eq!(rig_unknown.patches.lock().unwrap().len(), 1);

    // Cancel right after re-verification read sends ZERO writes.
    let cancel = CancellationToken::new();
    let rig_cancel = RejectionRig::new(FakeKube::new().on_get(&get, out(&orig)));
    *rig_cancel.cancel_after_read.lock().unwrap() = Some((1, cancel.clone()));
    let err = execute_migration_rejection(&rig_cancel, &target, into_plan(payload), &cancel)
        .expect_err("mid cancel must fail closed");
    assert!(matches!(err, CoreError::Cancelled));
    assert!(rig_cancel.patches.lock().unwrap().is_empty());
}
