// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! WI-1105's focused execute cases over the ONE recording rig: the
//! confirmed run's order (fresh reads BEFORE any write, roll before
//! record, held order across workloads), the ONE timestamp every write of
//! a run carries, every refusal before any write (wrong target, replaced
//! registration, replaced Deployment, moved material facts, changed
//! selected set, a stale review), the stop rules (a lost roll suppresses
//! its record and the remaining workloads; a requested roll beside a
//! refused or lost record stays accurately partial), the reviewed
//! absent-CR arm (the roll still runs, no record is ever dispatched), and
//! the deterministic mid-run cancel — no timing, no polling, no cluster,
//! no subprocess. An unscripted write PANICS: an unexpected write must
//! fail the case loudly, never silently.

use std::collections::VecDeque;
use std::sync::Mutex;

use serde_json::{json, Value};

use super::{execute_restart, NoRestartExecution, RecordFact, RestartApplied, RollFact};
use crate::apps::restart::prepare::{prepare_restart, RestartPlanPayload, RestartWorkloadChoice};
use crate::cancel::CancellationToken;
use crate::error::{CoreError, CoreResult};
use crate::kube::{
    FakeKube, FakeReply, KubeErrorKind, KubeGet, KubeRestart, KubeRestartRecorded,
    KubeRestartRolled, KubeScope,
};
use crate::op::Plan;
use crate::rollup::ARGOCD_NAMESPACE;
use crate::target_ref::TargetRef;

/// A target that exists in a scratch store at resolution time — exactly how
/// a desktop tab binds its target. A second name below is the OTHER
/// target, for the wrong-target refusal.
fn target_ref(name: &str) -> TargetRef {
    let dir = tempfile::tempdir().unwrap();
    let ctx = crate::context::Context::for_desktop(dir.path().to_path_buf(), "http://127.0.0.1:1");
    let t = cli_core::target::Target {
        name: name.into(),
        config: cli_core::target::TargetConfig {
            provider: "hetzner-cloud".into(),
            ..Default::default()
        },
        credentials: cli_core::target::TargetCredentials::default(),
    };
    cli_core::save_target(&ctx.store(), &t).unwrap();
    TargetRef::named(&ctx, name).unwrap()
}

/// The visible managed registration the desktop's selected row names.
fn registration(resources: Value) -> Value {
    json!({
        "apiVersion": "argoproj.io/v1alpha1",
        "kind": "Application",
        "metadata": {
            "name": "shop-prod",
            "namespace": "argocd",
            "uid": "argocd-uid-shop-prod",
            "resourceVersion": "101",
            "labels": { "apprafter.io/managed-by": "apprafter" }
        },
        "spec": {
            "project": "apps",
            "destination": { "namespace": "shop", "server": "https://cluster.example" }
        },
        "status": { "resources": resources }
    })
}

/// One `apprafter.io/Application` workload entry of `status.resources[]`.
fn workload_entry(name: &str) -> Value {
    json!({
        "group": "apprafter.io",
        "kind": "Application",
        "name": name,
        "namespace": "shop",
        "version": "v1alpha1"
    })
}

/// A rendered Deployment as the apiserver returns it.
fn deployment(name: &str, uid: &str, replicas: i64) -> Value {
    json!({
        "apiVersion": "apps/v1",
        "kind": "Deployment",
        "metadata": {
            "name": name,
            "namespace": "shop",
            "uid": uid,
            "resourceVersion": format!("rv-{name}")
        },
        "spec": { "replicas": replicas }
    })
}

/// The workload's AppRafter Application CR.
fn workload_cr(name: &str, uid: &str) -> Value {
    json!({
        "apiVersion": "apprafter.io/v1alpha1",
        "kind": "Application",
        "metadata": {
            "name": name,
            "namespace": "shop",
            "uid": uid,
            "resourceVersion": format!("cr-rv-{name}")
        },
        "status": { "phase": "Ready" }
    })
}

fn out(value: &Value) -> FakeReply {
    FakeReply::Out(serde_json::to_string(value).unwrap())
}

fn not_found(kind: &str, name: &str) -> FakeReply {
    FakeReply::Fail {
        exit: 1,
        stderr: format!("Error from server (NotFound): {kind} \"{name}\" not found"),
    }
}

fn reg_get() -> KubeGet<'static> {
    KubeGet {
        resource: "application.argoproj.io",
        name: Some("shop-prod"),
        scope: KubeScope::Namespace(ARGOCD_NAMESPACE),
    }
}

fn dep_get(name: &'static str) -> KubeGet<'static> {
    KubeGet {
        resource: "deployment",
        name: Some(name),
        scope: KubeScope::Namespace("shop"),
    }
}

fn cr_get(name: &'static str) -> KubeGet<'static> {
    KubeGet {
        resource: "application.apprafter.io",
        name: Some(name),
        scope: KubeScope::Namespace("shop"),
    }
}

/// The two-workload bundle's reads: `api` at 3 and `web` at 1, both in
/// `shop`, each with its CR. `cr_web` may be swapped for the optional-CR
/// arm's absence.
fn two_workload_reads() -> FakeKube {
    FakeKube::new()
        .on_get(
            &reg_get(),
            out(&registration(json!([
                workload_entry("api"),
                workload_entry("web"),
            ]))),
        )
        .on_get(
            &dep_get("api"),
            out(&deployment("api", "deploy-uid-api", 3)),
        )
        .on_get(&cr_get("api"), out(&workload_cr("api", "cr-uid-api")))
        .on_get(
            &dep_get("web"),
            out(&deployment("web", "deploy-uid-web", 1)),
        )
        .on_get(&cr_get("web"), out(&workload_cr("web", "cr-uid-web")))
}

/// One recorded write: the exact identity the executor carried — the
/// document's `metadata.uid` / `metadata.resourceVersion` guards, plus the
/// annotation's timestamp.
#[derive(Debug, Clone)]
struct WriteCall {
    name: String,
    namespace: String,
    uid: String,
    resource_version: String,
    at: String,
}

/// The recording substitute of the [`KubeRestart`] seam — the ONE narrow
/// DI seam this slice keeps, never a parallel manager: the READS go to a
/// real [`FakeKube`], so a re-verification answers exactly the GETs the
/// prepare builds; every WRITE is recorded with its full requested
/// identity before the queued verdict answers, and an unscripted write
/// PANICS. A plan is prepared on one rig and executed on another: two
/// instances ARE the world moving between the review and the confirm.
struct RestartRig {
    reads: FakeKube,
    journal: Mutex<Vec<String>>,
    rolls: Mutex<Vec<WriteCall>>,
    records: Mutex<Vec<WriteCall>>,
    roll_verdicts: Mutex<VecDeque<CoreResult<KubeRestartRolled>>>,
    record_verdicts: Mutex<VecDeque<CoreResult<KubeRestartRecorded>>>,
    /// The token to cancel during this workload's record — the
    /// deterministic mid-run cancel (no timing, no polling).
    trip_cancel_on_record: Mutex<Option<(String, CancellationToken)>>,
}

impl RestartRig {
    fn new(reads: FakeKube) -> Self {
        Self {
            reads,
            journal: Mutex::new(Vec::new()),
            rolls: Mutex::new(Vec::new()),
            records: Mutex::new(Vec::new()),
            roll_verdicts: Mutex::new(VecDeque::new()),
            record_verdicts: Mutex::new(VecDeque::new()),
            trip_cancel_on_record: Mutex::new(None),
        }
    }

    fn queue_roll(&self, verdict: CoreResult<KubeRestartRolled>) {
        self.roll_verdicts.lock().unwrap().push_back(verdict);
    }

    fn queue_record(&self, verdict: CoreResult<KubeRestartRecorded>) {
        self.record_verdicts.lock().unwrap().push_back(verdict);
    }

    fn rolls(&self) -> Vec<WriteCall> {
        self.rolls.lock().unwrap().clone()
    }

    fn records(&self) -> Vec<WriteCall> {
        self.records.lock().unwrap().clone()
    }

    fn trace(&self) -> Vec<String> {
        self.journal.lock().unwrap().clone()
    }

    /// The confirmed plan, prepared FOR REAL over this rig's own reads —
    /// never hand-built, so the payload is exactly what a caller holds.
    fn prepared(
        &self,
        target: &TargetRef,
        choice: RestartWorkloadChoice,
    ) -> Plan<RestartPlanPayload> {
        match prepare_restart(self, target, "shop-prod", choice, &CancellationToken::new())
            .expect("the prepare read failed")
        {
            crate::apps::restart::prepare::RestartPrepared::Ready { plan, .. } => *plan,
            other => panic!("expected a ready plan, got {other:?}"),
        }
    }

    fn executed(
        &self,
        target: &TargetRef,
        plan: Plan<RestartPlanPayload>,
        cancel: &CancellationToken,
    ) -> CoreResult<RestartApplied> {
        execute_restart(self, target, plan, cancel)
    }
}

impl crate::kube::Kube for RestartRig {
    fn server_version(&self, cancel: &CancellationToken) -> CoreResult<crate::kube::KubeVersion> {
        let v = self.reads.server_version(cancel);
        self.journal.lock().unwrap().push("read".to_string());
        v
    }

    fn get(&self, q: &KubeGet<'_>, cancel: &CancellationToken) -> CoreResult<Option<Value>> {
        let v = self.reads.get(q, cancel);
        self.journal.lock().unwrap().push("read".to_string());
        v
    }

    fn list(
        &self,
        q: &crate::kube::KubeList<'_>,
        cancel: &CancellationToken,
    ) -> CoreResult<Vec<Value>> {
        let v = self.reads.list(q, cancel);
        self.journal.lock().unwrap().push("read".to_string());
        v
    }

    fn raw(&self, path: &str, cancel: &CancellationToken) -> CoreResult<Result<Value, String>> {
        let v = self.reads.raw(path, cancel);
        self.journal.lock().unwrap().push("read".to_string());
        v
    }
}

impl KubeRestart for RestartRig {
    fn restart_roll(
        &self,
        name: &str,
        namespace: &str,
        uid: &str,
        resource_version: &str,
        at: &str,
        _cancel: &CancellationToken,
    ) -> CoreResult<KubeRestartRolled> {
        self.rolls.lock().unwrap().push(WriteCall {
            name: name.to_string(),
            namespace: namespace.to_string(),
            uid: uid.to_string(),
            resource_version: resource_version.to_string(),
            at: at.to_string(),
        });
        self.journal.lock().unwrap().push(format!("roll {name}"));
        self.roll_verdicts
            .lock()
            .unwrap()
            .pop_front()
            .expect("a roll was dispatched with no scripted verdict")
    }

    fn restart_record(
        &self,
        name: &str,
        namespace: &str,
        uid: &str,
        resource_version: &str,
        at: &str,
        _cancel: &CancellationToken,
    ) -> CoreResult<KubeRestartRecorded> {
        self.records.lock().unwrap().push(WriteCall {
            name: name.to_string(),
            namespace: namespace.to_string(),
            uid: uid.to_string(),
            resource_version: resource_version.to_string(),
            at: at.to_string(),
        });
        self.journal.lock().unwrap().push(format!("record {name}"));
        if let Some((trip, token)) = self.trip_cancel_on_record.lock().unwrap().clone() {
            if trip == name {
                token.cancel();
            }
        }
        self.record_verdicts
            .lock()
            .unwrap()
            .pop_front()
            .expect("a record was dispatched with no scripted verdict")
    }
}

fn requested() -> CoreResult<KubeRestartRolled> {
    Ok(KubeRestartRolled::Requested)
}

fn recorded() -> CoreResult<KubeRestartRecorded> {
    Ok(KubeRestartRecorded::Recorded)
}

/// Queue one full happy workload's two verdicts.
fn rig_queue_two(rig: &RestartRig) {
    rig.queue_roll(requested());
    rig.queue_record(recorded());
}

fn applied(outcome: CoreResult<RestartApplied>) -> RestartApplied {
    outcome.expect("the execute failed")
}

fn refused(outcome: RestartApplied) -> NoRestartExecution {
    match outcome {
        RestartApplied::Refused { why } => why,
        other => panic!("expected a refusal, got {other:?}"),
    }
}

fn receipts(outcome: &RestartApplied) -> Vec<super::RestartReceipt> {
    match outcome {
        RestartApplied::Applied { receipts, .. } | RestartApplied::Stopped { receipts, .. } => {
            receipts.clone()
        }
        other => panic!("expected receipts, got {other:?}"),
    }
}

/// The happy bundle: the fresh re-verification's FIVE reads (the same GETs
/// the confirm's prepare made) run BEFORE the first write, then each
/// workload rolls before it records, in the held order — and every write
/// of the run carries the ONE RFC3339 UTC timestamp the outcome reports.
#[test]
fn a_confirmed_run_reverifies_reads_then_rolls_and_records_under_one_timestamp() {
    let target = target_ref("cluster-x");
    let rig = RestartRig::new(two_workload_reads());
    for _ in 0..2 {
        rig.queue_roll(requested());
        rig.queue_record(recorded());
    }
    let plan = rig.prepared(&target, RestartWorkloadChoice::Every);
    let outcome = applied(rig.executed(&target, plan, &CancellationToken::new()));
    let at = match &outcome {
        RestartApplied::Applied { at, receipts } => {
            assert_eq!(receipts.len(), 2);
            assert_eq!(receipts[0].workload, "api");
            assert_eq!(receipts[1].workload, "web");
            for r in receipts {
                assert_eq!(r.namespace, "shop");
                assert_eq!(r.roll, RollFact::Requested);
                assert_eq!(r.record, RecordFact::Recorded);
            }
            at.clone()
        }
        other => panic!("expected Applied, got {other:?}"),
    };
    // ONE RFC3339 UTC timestamp on every object of the run.
    let stamp =
        chrono::DateTime::parse_from_rfc3339(&at).expect("the run timestamp parses as RFC3339");
    assert_eq!(stamp.offset().local_minus_utc(), 0, "the stamp is UTC");
    let rolls = rig.rolls();
    let records = rig.records();
    let mut stamps = rolls.iter().chain(records.iter()).map(|c| c.at.as_str());
    assert_eq!(stamps.next(), Some(at.as_str()));
    assert!(stamps.all(|s| s == at.as_str()), "one timestamp per run");
    // Identities: the held names and namespaces, nothing re-derived —
    // and BOTH outgoing guards on every write: the JUST-REVERIFIED
    // Deployment identity on the roll, the just-reverified CR identity on
    // the record (matched by namespace/name+confirmed uid, never by
    // position).
    assert_eq!(
        rig.rolls()
            .iter()
            .map(|c| (
                c.name.as_str(),
                c.namespace.as_str(),
                c.uid.as_str(),
                c.resource_version.as_str()
            ))
            .collect::<Vec<_>>(),
        [
            ("api", "shop", "deploy-uid-api", "rv-api"),
            ("web", "shop", "deploy-uid-web", "rv-web")
        ]
    );
    assert_eq!(
        rig.records()
            .iter()
            .map(|c| (
                c.name.as_str(),
                c.namespace.as_str(),
                c.uid.as_str(),
                c.resource_version.as_str()
            ))
            .collect::<Vec<_>>(),
        [
            ("api", "shop", "cr-uid-api", "cr-rv-api"),
            ("web", "shop", "cr-uid-web", "cr-rv-web")
        ]
    );
    // Order: the fresh re-verification's reads first (the prepare's five,
    // then the re-verify's five), then roll before record per workload, in
    // the held order.
    assert_eq!(
        rig.trace(),
        vec![
            "read",
            "read",
            "read",
            "read",
            "read", // the confirming prepare
            "read",
            "read",
            "read",
            "read",
            "read", // the re-verification
            "roll api",
            "record api",
            "roll web",
            "record web",
        ]
    );
}

/// A single-workload choice stays single even inside a grown bundle: only
/// the held workload's two writes are dispatched, never the siblings'.
#[test]
fn a_single_choice_stays_single_even_inside_a_bundle() {
    let target = target_ref("cluster-x");
    let rig = RestartRig::new(two_workload_reads());
    rig.queue_roll(requested());
    rig.queue_record(recorded());
    let plan = rig.prepared(&target, RestartWorkloadChoice::One("web".to_string()));
    let outcome = applied(rig.executed(&target, plan, &CancellationToken::new()));
    let receipts = receipts(&outcome);
    assert_eq!(receipts.len(), 1);
    assert_eq!(receipts[0].workload, "web");
    assert_eq!(
        rig.rolls()
            .iter()
            .map(|c| c.name.as_str())
            .collect::<Vec<_>>(),
        ["web"]
    );
    assert_eq!(
        rig.records()
            .iter()
            .map(|c| c.name.as_str())
            .collect::<Vec<_>>(),
        ["web"]
    );
}

/// A cancel that landed before the execute is the typed error: nothing was
/// read, nothing dispatched — by the execute (the confirming prepare's own
/// reads, before it, are not its doing).
#[test]
fn a_pre_cancel_reads_nothing_and_writes_nothing() {
    let target = target_ref("cluster-x");
    let rig = RestartRig::new(two_workload_reads());
    let plan = rig.prepared(&target, RestartWorkloadChoice::Every);
    let reads_before = rig.trace().len();
    let cancel = CancellationToken::new();
    cancel.cancel();
    let outcome = rig.executed(&target, plan, &cancel);
    match outcome {
        Err(CoreError::Cancelled) => {}
        other => panic!("expected Cancelled, got {other:?}"),
    }
    assert_eq!(rig.trace().len(), reads_before, "no read ran");
    assert!(rig.rolls().is_empty() && rig.records().is_empty());
}

/// A plan carried from another connection is refused before any read.
#[test]
fn a_plan_from_another_target_is_refused_before_any_read() {
    let target = target_ref("cluster-x");
    let rig = RestartRig::new(two_workload_reads());
    let plan = rig.prepared(&target, RestartWorkloadChoice::Every);
    let reads_before = rig.trace().len();
    let other = target_ref("cluster-y");
    let outcome = applied(rig.executed(&other, plan, &CancellationToken::new()));
    match refused(outcome) {
        NoRestartExecution::WrongTarget { expected, carried } => {
            assert_eq!(expected, "cluster-y", "the access the execute ran on");
            assert_eq!(carried, "cluster-x", "the target the plan was prepared on");
        }
        other => panic!("expected WrongTarget, got {other:?}"),
    }
    assert_eq!(rig.trace().len(), reads_before, "no read ran");
    assert!(rig.rolls().is_empty() && rig.records().is_empty());
}

/// A same-named RECREATED registration (new uid) authorizes rolling
/// nothing: the re-verification's own world answers everything else the
/// same, and the execute refuses after its reads, before any write.
#[test]
fn a_replaced_registration_is_refused_with_zero_writes() {
    let target = target_ref("cluster-x");
    let replaced = registration(json!([workload_entry("api"), workload_entry("web")]));
    let mut replaced = replaced;
    replaced["metadata"]["uid"] = json!("argocd-uid-REPLACED");
    replaced["metadata"]["resourceVersion"] = json!("999");
    let moved = RestartRig::new(two_workload_reads().on_get(&reg_get(), out(&replaced)));
    let rig = RestartRig::new(two_workload_reads());
    let plan = rig.prepared(&target, RestartWorkloadChoice::Every);
    let outcome = applied(moved.executed(&target, plan, &CancellationToken::new()));
    match refused(outcome) {
        NoRestartExecution::NoLongerAsReviewed { about } => assert_eq!(about, "shop-prod"),
        other => panic!("expected NoLongerAsReviewed, got {other:?}"),
    }
    assert!(moved.rolls().is_empty() && moved.records().is_empty());
    assert!(!moved.trace().is_empty(), "the re-verification did read");
}

/// A same-name replacement Deployment is refused, never patched: the uid
/// the confirmation was about is not the object under the name any more.
#[test]
fn a_replaced_deployment_is_refused_rather_than_patched() {
    let target = target_ref("cluster-x");
    let moved = RestartRig::new(two_workload_reads().on_get(
        &dep_get("api"),
        out(&deployment("api", "deploy-uid-REPLACED", 3)),
    ));
    let rig = RestartRig::new(two_workload_reads());
    let plan = rig.prepared(&target, RestartWorkloadChoice::Every);
    let outcome = applied(moved.executed(&target, plan, &CancellationToken::new()));
    match refused(outcome) {
        NoRestartExecution::NoLongerAsReviewed { about } => assert_eq!(about, "api"),
        other => panic!("expected NoLongerAsReviewed, got {other:?}"),
    }
    assert!(moved.rolls().is_empty() && moved.records().is_empty());
}

/// A resourceVersion that moved WITHOUT the uid or any material fact
/// moving is not a divergence — and the write then carries the
/// JUST-REVERIFIED resourceVersion as the document's precondition guard,
/// not the confirmation-time one: any replacement racing in after the
/// freshness reads hits the server's precondition and is refused there,
/// not rolled or recorded here.
#[test]
fn the_write_carries_the_fresh_resource_version_as_the_outgoing_guard() {
    let target = target_ref("cluster-x");
    let mut bumped = deployment("api", "deploy-uid-api", 3);
    bumped["metadata"]["resourceVersion"] = json!("rv-api-NEW");
    let moved = RestartRig::new(two_workload_reads().on_get(&dep_get("api"), out(&bumped)));
    rig_queue_two(&moved);
    rig_queue_two(&moved);
    let rig = RestartRig::new(two_workload_reads());
    let plan = rig.prepared(&target, RestartWorkloadChoice::Every);
    let outcome = applied(moved.executed(&target, plan, &CancellationToken::new()));
    assert!(matches!(outcome, RestartApplied::Applied { .. }));
    let rolls = moved.rolls();
    assert_eq!(rolls.len(), 2);
    assert_eq!(rolls[0].uid, "deploy-uid-api");
    assert_eq!(
        rolls[0].resource_version, "rv-api-NEW",
        "the fresh rv rides"
    );
    assert_eq!(
        rolls[1].resource_version, "rv-web",
        "the others keep theirs"
    );
    let records = moved.records();
    assert_eq!(records[0].resource_version, "cr-rv-api");
}

/// The CR replaced under its own name after the reads: the fresh answer's
/// uid no longer matches the confirmed one, so NOTHING is rolled or
/// recorded — the run refuses whole, before any write.
#[test]
fn a_replaced_cr_is_refused_before_any_write() {
    let target = target_ref("cluster-x");
    let moved = RestartRig::new(
        two_workload_reads().on_get(&cr_get("api"), out(&workload_cr("api", "cr-uid-REPLACED"))),
    );
    let rig = RestartRig::new(two_workload_reads());
    let plan = rig.prepared(&target, RestartWorkloadChoice::Every);
    let outcome = applied(moved.executed(&target, plan, &CancellationToken::new()));
    match refused(outcome) {
        NoRestartExecution::NoLongerAsReviewed { about } => assert_eq!(about, "api"),
        other => panic!("expected NoLongerAsReviewed, got {other:?}"),
    }
    assert!(moved.rolls().is_empty() && moved.records().is_empty());
}

/// A moved material fact the review showed — here the Deployment's ACTUAL
/// replica count — refuses the execute: the confirmation was about "these
/// pods", and the pods to be replaced changed under the same uid.
#[test]
fn a_moved_replica_count_refuses_the_execute() {
    let target = target_ref("cluster-x");
    let moved = RestartRig::new(two_workload_reads().on_get(
        &dep_get("api"),
        out(&deployment("api", "deploy-uid-api", 2)),
    ));
    let rig = RestartRig::new(two_workload_reads());
    let plan = rig.prepared(&target, RestartWorkloadChoice::Every);
    let outcome = applied(moved.executed(&target, plan, &CancellationToken::new()));
    match refused(outcome) {
        NoRestartExecution::NoLongerAsReviewed { about } => assert_eq!(about, "api"),
        other => panic!("expected NoLongerAsReviewed, got {other:?}"),
    }
    assert!(moved.rolls().is_empty() && moved.records().is_empty());
}

/// A restore marker that appeared since the confirm — a `restore
/// --data-only` in flight — is a stale material fact: the FRESH review
/// itself now refuses the whole request (the workload would replace no
/// pods), which is the typed refusal the door carries before any write.
#[test]
fn a_restore_marker_that_appeared_refuses_the_execute() {
    let target = target_ref("cluster-x");
    let restored_cr = {
        let mut cr = workload_cr("api", "cr-uid-api");
        cr["metadata"]["annotations"] = json!({
            "apprafter.io/pre-restore-replicas": "3"
        });
        cr
    };
    let moved = RestartRig::new(two_workload_reads().on_get(&cr_get("api"), out(&restored_cr)));
    let rig = RestartRig::new(two_workload_reads());
    let plan = rig.prepared(&target, RestartWorkloadChoice::Every);
    let outcome = applied(moved.executed(&target, plan, &CancellationToken::new()));
    match refused(outcome) {
        NoRestartExecution::ReviewRefused { .. } => {}
        other => panic!("expected ReviewRefused, got {other:?}"),
    }
    assert!(moved.rolls().is_empty() && moved.records().is_empty());
}

/// A selected set that changed shape — here the bundle shrank — refuses:
/// the fresh review holds one workload where the confirmed one held two.
#[test]
fn a_changed_selected_set_refuses_the_execute() {
    let target = target_ref("cluster-x");
    let moved = RestartRig::new(two_workload_reads().on_get(
        &reg_get(),
        out(&registration(json!([workload_entry("api")]))),
    ));
    let rig = RestartRig::new(two_workload_reads());
    let plan = rig.prepared(&target, RestartWorkloadChoice::Every);
    let outcome = applied(moved.executed(&target, plan, &CancellationToken::new()));
    match refused(outcome) {
        NoRestartExecution::NoLongerAsReviewed { about } => assert_eq!(about, "shop-prod"),
        other => panic!("expected NoLongerAsReviewed, got {other:?}"),
    }
    assert!(moved.rolls().is_empty() && moved.records().is_empty());
}

/// A registration that no longer answers at all is the prepare's own typed
/// refusal at the write's door — no plan exists to execute, zero writes.
#[test]
fn a_vanished_registration_is_the_fresh_prepare_refusal() {
    let target = target_ref("cluster-x");
    let moved =
        RestartRig::new(FakeKube::new().on_get(&reg_get(), not_found("applications", "shop-prod")));
    let rig = RestartRig::new(two_workload_reads());
    let plan = rig.prepared(&target, RestartWorkloadChoice::Every);
    let outcome = applied(moved.executed(&target, plan, &CancellationToken::new()));
    match refused(outcome) {
        NoRestartExecution::ReviewRefused { .. } => {}
        other => panic!("expected ReviewRefused, got {other:?}"),
    }
    assert!(moved.rolls().is_empty() && moved.records().is_empty());
}

/// The reviewed optional-CR arm: the roll still runs — that is what was
/// reviewed — and the receipt says `Absent` while NO record write is ever
/// dispatched: applying the partial record body to an absent CR would
/// CREATE one, and inventing a restart record is exactly what this slice
/// refuses. The run is Applied: the arm is the reviewed shape, not a
/// failure.
#[test]
fn an_absent_cr_keeps_its_roll_and_never_creates_a_record() {
    let target = target_ref("cluster-x");
    let rig = RestartRig::new(
        two_workload_reads().on_get(&cr_get("web"), not_found("application.apprafter.io", "web")),
    );
    rig.queue_roll(requested()); // api
    rig.queue_record(recorded());
    rig.queue_roll(requested()); // web
    let plan = rig.prepared(&target, RestartWorkloadChoice::Every);
    let outcome = applied(rig.executed(&target, plan, &CancellationToken::new()));
    let receipts = receipts(&outcome);
    assert_eq!(receipts.len(), 2);
    assert_eq!(receipts[0].record, RecordFact::Recorded);
    assert_eq!(receipts[1].roll, RollFact::Requested);
    assert_eq!(receipts[1].record, RecordFact::Absent);
    assert!(matches!(outcome, RestartApplied::Applied { .. }));
    assert_eq!(rig.rolls().len(), 2);
    assert_eq!(rig.records().len(), 1, "no record write for the absent CR");
    assert_eq!(rig.records()[0].name, "api");
}

/// A lost Deployment response is Unknown: its record and every remaining
/// workload are suppressed — a roll that may not have landed must not be
/// followed by records claiming what it did.
#[test]
fn a_lost_roll_suppresses_its_record_and_the_remaining_workloads() {
    let target = target_ref("cluster-x");
    let rig = RestartRig::new(two_workload_reads());
    rig.queue_roll(Ok(KubeRestartRolled::Unknown));
    let plan = rig.prepared(&target, RestartWorkloadChoice::Every);
    let outcome = applied(rig.executed(&target, plan, &CancellationToken::new()));
    match &outcome {
        RestartApplied::Stopped {
            at,
            receipts,
            not_attempted,
        } => {
            assert!(!at.is_empty());
            assert_eq!(receipts.len(), 1);
            assert_eq!(receipts[0].roll, RollFact::Unknown);
            assert_eq!(receipts[0].record, RecordFact::NotAttempted);
            assert_eq!(not_attempted, &["web".to_string()]);
        }
        other => panic!("expected Stopped, got {other:?}"),
    }
    assert!(
        rig.records().is_empty(),
        "the lost roll's record is suppressed"
    );
    assert_eq!(
        rig.rolls().len(),
        1,
        "the remaining workload is never attempted"
    );
}

/// A refused roll stops before its record and before the remaining
/// workloads.
#[test]
fn a_refused_roll_stops_before_the_record() {
    let target = target_ref("cluster-x");
    let rig = RestartRig::new(two_workload_reads());
    rig.queue_roll(Ok(KubeRestartRolled::Refused {
        kind: KubeErrorKind::Forbidden,
    }));
    let plan = rig.prepared(&target, RestartWorkloadChoice::Every);
    let outcome = applied(rig.executed(&target, plan, &CancellationToken::new()));
    let receipts = receipts(&outcome);
    assert_eq!(receipts.len(), 1);
    assert_eq!(
        receipts[0].roll,
        RollFact::Refused {
            kind: KubeErrorKind::Forbidden
        }
    );
    assert_eq!(receipts[0].record, RecordFact::NotAttempted);
    assert!(rig.records().is_empty());
    assert!(matches!(outcome, RestartApplied::Stopped { .. }));
}

/// A requested roll beside a refused record stays accurately partial: the
/// receipt carries both facts independently and the run stops — the
/// partial change is never undone and never collapsed into "nothing
/// happened".
#[test]
fn a_requested_roll_beside_a_refused_record_stays_accurately_partial() {
    let target = target_ref("cluster-x");
    let rig = RestartRig::new(two_workload_reads());
    rig.queue_roll(requested());
    rig.queue_record(Ok(KubeRestartRecorded::Refused {
        kind: KubeErrorKind::Forbidden,
    }));
    let plan = rig.prepared(&target, RestartWorkloadChoice::Every);
    let outcome = applied(rig.executed(&target, plan, &CancellationToken::new()));
    match &outcome {
        RestartApplied::Stopped {
            receipts,
            not_attempted,
            ..
        } => {
            assert_eq!(receipts.len(), 1);
            assert_eq!(receipts[0].roll, RollFact::Requested);
            assert_eq!(
                receipts[0].record,
                RecordFact::Refused {
                    kind: KubeErrorKind::Forbidden
                }
            );
            assert_eq!(not_attempted, &["web".to_string()]);
        }
        other => panic!("expected Stopped, got {other:?}"),
    }
    assert_eq!(rig.rolls().len(), 1);
    assert_eq!(rig.records().len(), 1);
}

/// A lost record response is Unknown and stops the run — a record that may
/// or may not exist is never claimed either way.
#[test]
fn a_lost_record_is_unknown_and_stops() {
    let target = target_ref("cluster-x");
    let rig = RestartRig::new(two_workload_reads());
    rig.queue_roll(requested());
    rig.queue_record(Ok(KubeRestartRecorded::Unknown));
    let plan = rig.prepared(&target, RestartWorkloadChoice::Every);
    let outcome = applied(rig.executed(&target, plan, &CancellationToken::new()));
    let receipts = receipts(&outcome);
    assert_eq!(receipts.len(), 1);
    assert_eq!(receipts[0].roll, RollFact::Requested);
    assert_eq!(receipts[0].record, RecordFact::Unknown);
    assert!(matches!(outcome, RestartApplied::Stopped { .. }));
}

/// The deterministic mid-run cancel: the token trips during `api`'s record
/// (the write itself answered), and `web` is never attempted.
#[test]
fn a_cancel_between_workloads_stops_with_the_attempted_receipts() {
    let target = target_ref("cluster-x");
    let rig = RestartRig::new(two_workload_reads());
    rig.queue_roll(requested());
    rig.queue_record(recorded());
    let cancel = CancellationToken::new();
    *rig.trip_cancel_on_record.lock().unwrap() = Some(("api".to_string(), cancel.clone()));
    let plan = rig.prepared(&target, RestartWorkloadChoice::Every);
    let outcome = applied(rig.executed(&target, plan, &cancel));
    match &outcome {
        RestartApplied::Stopped {
            receipts,
            not_attempted,
            ..
        } => {
            assert_eq!(receipts.len(), 1);
            assert_eq!(receipts[0].workload, "api");
            assert_eq!(receipts[0].roll, RollFact::Requested);
            assert_eq!(receipts[0].record, RecordFact::Recorded);
            assert_eq!(not_attempted, &["web".to_string()]);
        }
        other => panic!("expected Stopped, got {other:?}"),
    }
    assert_eq!(rig.rolls().len(), 1);
    assert_eq!(rig.records().len(), 1);
}

/// The wire the receipts put on the IPC: names, namespaces and the typed
/// facts — no uid, no resourceVersion, no manifest value, no server text,
/// nothing that could read as "pods replaced".
#[test]
fn the_wire_carries_facts_and_no_object_bodies() {
    let target = target_ref("cluster-x");
    let rig = RestartRig::new(two_workload_reads());
    for _ in 0..2 {
        rig.queue_roll(requested());
        rig.queue_record(recorded());
    }
    let plan = rig.prepared(&target, RestartWorkloadChoice::Every);
    let outcome = applied(rig.executed(&target, plan, &CancellationToken::new()));
    let wire = serde_json::to_value(&outcome).unwrap();
    assert_eq!(wire["restarted"], "applied");
    assert!(wire["at"].is_string());
    assert_eq!(wire["receipts"][0]["workload"], "api");
    assert_eq!(wire["receipts"][0]["namespace"], "shop");
    assert_eq!(wire["receipts"][0]["roll"]["roll"], "requested");
    assert_eq!(wire["receipts"][0]["record"]["record"], "recorded");
    let text = serde_json::to_string(&wire).unwrap();
    for leak in [
        "uid",
        "resourceVersion",
        "annotations",
        "Deployment",
        "replicas",
    ] {
        assert!(!text.contains(leak), "the wire carries {leak}");
    }
}
