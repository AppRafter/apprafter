// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! `app restart`'s shared facts and annotation builders (D.6, WI-1102,
//! ADR 0064) — the pure half of the explicit roll, beside the other app
//! projections so the CLI and Desktop fold, annotate and review a restart
//! from ONE copy, never a second one.
//!
//! What moved here from `platform-cli`'s `commands::app_restart`
//! (unchanged in meaning): the per-workload fold ([`WorkloadRestart`] — the
//! rendered Deployment's ACTUAL replica count, the migration-pending pause
//! and the restore marker, never a count guessed off the Application's base
//! spec), the two partial annotation bodies ([`restart_roll_manifest`],
//! [`restart_record_manifest`]) under the one annotation key
//! ([`RESTARTED_AT_ANNOTATION`]), and the bounded review
//! ([`RestartReview`]). What deliberately did NOT move: every WORD. The
//! CLI's prompt, its zero/restore refusal and paused notice, its success
//! line, its kubectl argv and its field manager stay the CLI's own (the
//! roll-up's rule B5) — this module is the typed truth those words are
//! already true of, which a Desktop words its own way. Nothing here prints,
//! spawns, or issues a Kubernetes write: no new IO, and no second kubectl
//! transport.
//!
//! # The review is a request, never a report
//!
//! [`RestartReview`] is bounded on purpose. It names the exact registration
//! and every selected workload with its namespace and replica count; it
//! REFUSES truthfully when a selected workload would replace no pods —
//! scaled to zero, or a `restore --data-only` recorded its pre-restore
//! count and has not scaled back yet; it carries a paused migration's
//! message as a NOTICE on a review that still proceeds; and it has no
//! completion state at all. A `Proceed` is the roll REQUEST — the pods are
//! replaced by a controller over the seconds after the apply — so a client
//! that reported one as "restarted" would print the same false-success
//! shape the CLI's own wording refuses to print.

use serde::Serialize;
use serde_json::{json, Value};

/// The read-only prepare (WI-1103): this fold and review connected to a
/// real [`crate::kube::Kube`] read on one named target — the exact selected
/// registration, each selected workload's actual Deployment and Application
/// CR, and the bounded [`RestartReview`] over what the reads answered. Only
/// reads; the public door is
/// [`crate::cluster::ClusterAccess::app_restart_prepare`].
pub mod prepare;

/// The confirmed execute (WI-1105): the accepted prepare's ready plan,
/// carried out only on its original named target over the Restart
/// transport ([`crate::kube::restart::KubeRestart`]), with the reviewed
/// restart freshly re-verified before the first write, ONE RFC3339 UTC
/// timestamp per confirmed run, the roll apply before the record apply per
/// workload under the ONE dedicated manager, and a typed per-workload
/// receipt for every outcome. The public door is
/// [`crate::cluster::ClusterAccess::app_restart_execute`].
pub mod execute;

/// The annotation the restart writes, on both objects.
///
/// One key for both because they record the same fact at two
/// granularities — "this workload was restarted at T" — and a reader who
/// finds it on a pod template must be able to find the same string on the
/// CR without learning a second spelling.
///
/// Deliberately NOT `kubectl.kubernetes.io/restartedAt`: that key is
/// `kubectl rollout restart`'s, and reusing it would make an AppRafter
/// restart indistinguishable from a hand-run one in exactly the audit
/// that wants to tell them apart.
pub const RESTARTED_AT_ANNOTATION: &str = "apprafter.io/restarted-at";

/// The `status.phase` the operator writes while a MigrationPlan gates a
/// destructive edit (`operator_core::PHASE_AWAITING_MIGRATION_APPROVAL`).
///
/// Re-declared rather than imported: the core does not depend on the
/// operator crates, and this is read off a decoded CR as a plain string
/// either way. The tests below pin the literal directly.
const PHASE_AWAITING_MIGRATION_APPROVAL: &str = "AwaitingMigrationApproval";

/// The condition type carried alongside that phase; its `message` names
/// the gating plan and its namespace.
const COND_MIGRATION_PENDING: &str = "MigrationPending";

/// The annotation a `restore --data-only` writes to record the replica
/// count it scaled the application away from.
///
/// The same key `platform-cli`'s `commands::restore` writes and its
/// renderer quotes, re-declared rather than imported: the core does not
/// depend on the CLI crate, and this is read off a decoded CR as a plain
/// key either way. The CLI's own restart tests pin the two spellings
/// together — their fixtures write the key as a literal, so a drift here
/// would stop the CLI's restore-in-flight refusal from seeing the record
/// at all.
const PRE_RESTORE_REPLICAS_ANNOTATION: &str = "apprafter.io/pre-restore-replicas";

/// One workload, and everything the two reads say about restarting it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct WorkloadRestart {
    /// The AppRafter `Application` CR's name — the workload the roll
    /// addresses.
    pub name: String,
    /// The namespace the workload is placed in.
    pub namespace: String,
    /// The rendered Deployment's `spec.replicas`.
    ///
    /// Read off the DEPLOYMENT, not off the CR's `spec.base.replicas`.
    /// The CR's number is the declared one and has to be unified with
    /// `spec.environments[<env>]` before it means anything; the
    /// Deployment's is the resolved one, written by the operator out of
    /// whatever unification it performed, and it is the count of pods a
    /// restart actually replaces. Reimplementing the unification here to
    /// answer "how many pods" would be a second implementation of it,
    /// and the two would disagree on exactly the env-override manifests
    /// nobody tests by hand.
    pub replicas: i64,
    /// The `MigrationPending` condition's message when the workload is
    /// paused on a plan — surfaced verbatim rather than parsed, so a
    /// reworded operator message degrades to a less specific notice and
    /// never to a wrong one.
    pub paused_on: Option<String>,
    /// The raw [`PRE_RESTORE_REPLICAS_ANNOTATION`] value when a restore
    /// recorded one. Its presence means a `restore --data-only` is in
    /// flight: the annotation is written in the same patch as the
    /// scale-to-zero and removed by the resume.
    pub pre_restore_replicas: Option<String>,
}

impl WorkloadRestart {
    /// Whether restarting it would replace no pods.
    ///
    /// TWO conditions, because they are true at different moments and
    /// the window between them is exactly where a false success gets
    /// printed. `replicas == 0` is the settled state. The annotation
    /// covers the window BEFORE the operator has reconciled a
    /// scale-to-zero it has already been told about: the CR says zero,
    /// the Deployment still says three, and a restart issued there rolls
    /// pods that are about to be deleted out from under it.
    pub fn replaces_nothing(&self) -> bool {
        self.replicas == 0 || self.pre_restore_replicas.is_some()
    }
}

/// Pure — fold one workload's two objects into its restart plan.
///
/// `name` and `namespace` are the placed workload's identity, as the
/// caller's selection resolved them; everything else is read off the two
/// cluster objects.
pub fn plan_workload(
    name: &str,
    namespace: &str,
    deployment: &Value,
    cr: Option<&Value>,
) -> WorkloadRestart {
    WorkloadRestart {
        name: name.to_string(),
        namespace: namespace.to_string(),
        // `spec.replicas` is optional in the API and defaults to 1, so an
        // absent field is ONE pod, never zero. Defaulting the other way
        // would turn every Deployment written without the field into a
        // spurious refusal.
        replicas: deployment
            .pointer("/spec/replicas")
            .and_then(Value::as_i64)
            .unwrap_or(1),
        paused_on: cr.and_then(paused_on),
        pre_restore_replicas: cr.and_then(pre_restore_replicas),
    }
}

/// Pure — the gating plan a CR is paused on, if it is paused.
///
/// Gated on the PHASE, and only then enriched by the condition: the
/// phase is what the operator's early return keys on, so it is the fact
/// that matters, and a condition the operator has not yet rewritten
/// must not be able to report a pause that has ended.
fn paused_on(cr: &Value) -> Option<String> {
    if cr.pointer("/status/phase").and_then(Value::as_str)? != PHASE_AWAITING_MIGRATION_APPROVAL {
        return None;
    }
    let detail = cr
        .pointer("/status/conditions")
        .and_then(Value::as_array)
        .and_then(|cs| {
            cs.iter().find(|c| {
                c.get("type").and_then(Value::as_str) == Some(COND_MIGRATION_PENDING)
                    && c.get("status").and_then(Value::as_str) == Some("True")
            })
        })
        .and_then(|c| c.get("message").and_then(Value::as_str))
        .filter(|m| !m.trim().is_empty())
        .unwrap_or("a MigrationPlan is awaiting approval");
    Some(detail.to_string())
}

/// Pure — the replica count a `restore --data-only` recorded before it
/// scaled this application to zero.
///
/// Addressed key by key rather than by JSON pointer: the annotation key
/// holds a `/`, which a pointer reads as a path separator.
fn pre_restore_replicas(cr: &Value) -> Option<String> {
    let raw = cr
        .get("metadata")?
        .get("annotations")?
        .get(PRE_RESTORE_REPLICAS_ANNOTATION)?;
    // Annotations are `map[string]string`, so anything else did not come
    // from the API. Reported as its JSON rather than coerced, exactly as
    // `restore::recorded_replicas` reports the same shape.
    Some(match raw.as_str() {
        Some(text) => text.to_string(),
        None => raw.to_string(),
    })
}

/// Pure — the partial `Deployment` whose apply rolls the pods.
///
/// **It names the pod-template annotation and nothing else.** That is
/// what makes the write safe under server-side apply: the manager it is
/// applied by owns exactly `f:spec.f:template.f:metadata.f:annotations`
/// → one key, so the operator's `replicas` and image are neither claimed
/// nor contested. A body carrying a second field would make this manager
/// an owner of that field too, and the repository's "omission prunes"
/// lesson would then apply to it on the next write.
pub fn restart_roll_manifest(name: &str, namespace: &str, at: &str) -> Value {
    let mut annotations = serde_json::Map::new();
    annotations.insert(RESTARTED_AT_ANNOTATION.to_string(), json!(at));
    json!({
        "apiVersion": "apps/v1",
        "kind": "Deployment",
        "metadata": { "name": name, "namespace": namespace },
        "spec": {
            "template": {
                "metadata": { "annotations": Value::Object(annotations) }
            }
        },
    })
}

/// Pure — the partial `Application` CR carrying the durable record.
///
/// Same shape and same reasoning as ADR 0059's `pin_manifest`: nothing
/// but the annotation. It exists separately from the roll because the
/// operator's one-time selector delete-and-recreate drops the
/// Deployment's annotations — harmless for a roll that has already
/// happened, fatal for the only record that it did.
pub fn restart_record_manifest(name: &str, namespace: &str, at: &str) -> Value {
    let mut annotations = serde_json::Map::new();
    annotations.insert(RESTARTED_AT_ANNOTATION.to_string(), json!(at));
    json!({
        "apiVersion": "apprafter.io/v1alpha1",
        "kind": "Application",
        "metadata": {
            "name": name,
            "namespace": namespace,
            "annotations": Value::Object(annotations),
        },
    })
}

/// The bounded review of one restart request (ADR 0064): the exact
/// registration, every selected workload with its namespace and replica
/// count, and the truthful verdict over them.
///
/// There is no completed state here, by construction: the review is of
/// the REQUEST, and the pods are replaced by a controller afterwards. A
/// caller words the request its own way; the facts it may truthfully
/// word are exactly these.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(tag = "review", rename_all = "snake_case")]
pub enum RestartReview {
    /// Every selected workload replaces at least one pod: the roll may be
    /// issued. A workload whose [`WorkloadRestart::paused_on`] is `Some` is
    /// still here — the pause is a NOTICE, not a refusal, because the roll
    /// re-applies the pod template that is ALREADY applied and so cannot
    /// push the gated change through.
    Proceed {
        /// The registration the restart was asked for, as the caller named
        /// it.
        application: String,
        /// The selected workloads, in the order the selection answered —
        /// one entry for `--workload <name>`, every workload for a bundle.
        workloads: Vec<WorkloadRestart>,
    },
    /// At least one selected workload would replace no pods, so the WHOLE
    /// request is refused — a partial restart reported as "the application
    /// restarted" is the false claim the review exists to prevent, one
    /// level up.
    Refused {
        /// The registration the restart was asked for, as the caller named
        /// it.
        application: String,
        /// The workloads that would replace no pods, each still carrying
        /// its cause: `replicas == 0`, or a restore's
        /// `pre_restore_replicas` record (an in-flight `restore
        /// --data-only`, truthfully distinguished from a declared zero).
        idle: Vec<WorkloadRestart>,
        /// The live siblings, for a per-workload retry.
        live: Vec<WorkloadRestart>,
    },
}

/// Pure — the bounded review over a planned restart: the exact
/// registration, the selected workloads and their namespaces/replicas,
/// and the truthful verdict.
///
/// `application` is the registration as the caller named it; `planned` is
/// the fold ([`plan_workload`]) of every workload the selection chose, in
/// selection order. No IO, no clock, no write — and nothing here, in any
/// variant, represents rollout progress or completion.
pub fn restart_review(application: &str, planned: &[WorkloadRestart]) -> RestartReview {
    let idle: Vec<WorkloadRestart> = planned
        .iter()
        .filter(|w| w.replaces_nothing())
        .cloned()
        .collect();
    if idle.is_empty() {
        return RestartReview::Proceed {
            application: application.to_string(),
            workloads: planned.to_vec(),
        };
    }
    let live: Vec<WorkloadRestart> = planned
        .iter()
        .filter(|w| !w.replaces_nothing())
        .cloned()
        .collect();
    RestartReview::Refused {
        application: application.to_string(),
        idle,
        live,
    }
}

#[cfg(test)]
mod tests;
