// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! MigrationController reconcile loop.
//!
//! The controller watches `MigrationPlan` CRs cluster-wide
//! and walks each one through its phase FSM. External actors
//! (Backstage, Argo CD Lua action, `apprafter migration
//! approve|reject`) drive the `pending-approval → approved |
//! rejected` transitions; the controller owns everything
//! after that.
//!
//! Status writes use server-side apply with field manager
//! `migration-controller`. Step execution is idempotent —
//! `status.executedSteps[]` doubles as the controller's
//! progress marker, so a reconcile mid-step never re-runs
//! a step that already completed.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use futures::StreamExt;
use kube::api::{Api, ListParams, Patch, PatchParams};
use kube::runtime::controller::Action;
use kube::runtime::Controller;
use kube::{Client, Resource as _, ResourceExt};
use serde_json::{json, Value};
use thiserror::Error;
use tracing::{debug, info, warn};

use operator_core::{
    ExecutedStep, Metrics, MigrationError, MigrationPlan, MigrationPlanStatus, MigrationStrategy,
    StepOutcome, ANN_MIGRATION_ACTION,
};

use crate::strategy::{
    ApplicationMigrationStrategy, PlatformMigrationStrategy, SourceCredentialMigrationStrategy,
};

/// SSA field manager owning `MigrationPlan.status.*` writes.
/// Mirrors the operator's other field-manager constants
/// (`apprafter-operator` for Application status,
/// `platform-controller` for PlatformStack status).
pub const FIELD_MANAGER: &str = "migration-controller";

/// This controller's `kind` label on the shared reconcile metrics. It counts
/// one series, `apprafter_reconcile_timeouts_total` (WI-400).
const KIND: &str = "MigrationPlan";

/// `reportingController` of the controller's `ReconcileTimedOut` Events
/// (`events.k8s.io/v1`). Distinct from `FIELD_MANAGER`, pinned by CLI contract
/// tests (WI-418).
pub const REPORTER_CONTROLLER: &str = "apprafter-migration-controller";

const RECONCILE_REQUEUE_AFTER_PROGRESS: Duration = Duration::from_secs(1);
const MAX_PROGRESS_REQUEUE_AFTER: Duration = Duration::from_secs(60);
const ERROR_REQUEUE_AFTER: Duration = Duration::from_secs(15);

#[derive(Debug, Error)]
pub enum Error {
    #[error("kube API error: {0}")]
    Kube(#[from] kube::Error),
    #[error("strategy error: {0}")]
    Strategy(#[from] MigrationError),
    #[error("missing field {0:?} on plan status")]
    MissingField(String),
    #[error("unknown scope.type {0:?} — webhook should have rejected this")]
    UnknownScope(String),
    #[error("unknown phase {0:?} — webhook should have rejected this")]
    UnknownPhase(String),
    /// The pass ran past [`RECONCILE_DEADLINE`] and was abandoned (WI-400).
    #[error(transparent)]
    TimedOut(#[from] operator_core::deadline::ReconcileTimedOut),
}

/// How long one MigrationPlan pass may run before it is abandoned (WI-400).
///
/// A pass makes at most three sequential apiserver calls — the rejected arm of
/// a platform-scope plan reads `PlatformStack/default`, writes its `spec.pin`
/// back, then seals `status.rejectedAt`; every other arm makes one status
/// write or none — and a responsive apiserver answers or rejects each of them
/// within its own 60s request timeout. Three of those plus 10s of headroom is
/// 190s, so the deadline fires only once a call has outlived anything an
/// apiserver would allow it, and well before the client's 295s read timeout
/// would end even one stalled call.
///
/// `execute_step` is a no-op for every scope today. A real step runner must
/// not run inline under this deadline — drive it as a Job and poll it — or a
/// step longer than the deadline is cut at the same point on every attempt
/// and never completes.
///
/// Abandoning a pass is safe. `status.executedSteps` is the progress marker,
/// so a cut between a step and its record re-runs only that step, and a cut
/// between `strategy.reject` and the `rejectedAt` seal re-runs a reject that
/// short-circuits once the pin matches the snapshot — the same exposure a
/// crash at that point already has. A timeout writes nothing: `error_policy`
/// warns, counts it and requeues after `ERROR_REQUEUE_AFTER`.
pub const RECONCILE_DEADLINE: Duration = Duration::from_secs(190);

/// Reconciler context. Holds the kube client + both strategies
/// pre-built — the per-call dispatch picks one by inspecting
/// `plan.spec.scope.type`. Cheap clones: the strategies own
/// only an `Arc<Client>` and a static `ApiResource`.
pub struct Context {
    pub client: Client,
    /// The operator's shared metrics. This controller counts only a pass
    /// abandoned at [`RECONCILE_DEADLINE`].
    pub metrics: Arc<Metrics>,
    pub application_strategy: ApplicationMigrationStrategy,
    pub platform_strategy: PlatformMigrationStrategy,
    pub sourcecredential_strategy: SourceCredentialMigrationStrategy,
    /// Per-plan `(phase, executed_len, stall_count)` so a plan stuck repeating
    /// `approved`/`executing` without advancing steps backs off up to 60s instead
    /// of spinning every 1s (WI-296).
    progress_stalls: Mutex<ProgressStallsMap>,
}

type ProgressStallsMap = HashMap<(String, String), (String, usize, u32)>;

/// Exponential backoff for `approved` / `executing` MigrationPlans when no
/// step progress occurred between consecutive passes (WI-296).
fn progress_requeue_delay(stall_count: u32) -> Duration {
    match stall_count {
        0 => RECONCILE_REQUEUE_AFTER_PROGRESS,
        1 => Duration::from_secs(2),
        2 => Duration::from_secs(4),
        3 => Duration::from_secs(8),
        4 => Duration::from_secs(15),
        5 => Duration::from_secs(30),
        _ => MAX_PROGRESS_REQUEUE_AFTER,
    }
}

fn observe_progress_delay(
    ctx: &Context,
    namespace: &str,
    name: &str,
    phase: &str,
    executed_len: usize,
) -> Duration {
    let key = (namespace.to_string(), name.to_string());
    let mut guard = match ctx.progress_stalls.lock() {
        Ok(g) => g,
        Err(poisoned) => poisoned.into_inner(),
    };
    let stall_count = match guard.get(&key) {
        Some((prev_phase, prev_len, prev_stalls))
            if prev_phase == phase && *prev_len == executed_len =>
        {
            prev_stalls.saturating_add(1)
        }
        _ => 0,
    };
    guard.insert(key, (phase.to_string(), executed_len, stall_count));
    drop(guard);
    if stall_count == 3 {
        warn!(
            plan = %name, %namespace, %phase, executed_len,
            "MigrationPlan stalled in progress state — backing off requeue up to 60s"
        );
    }
    progress_requeue_delay(stall_count)
}

fn clear_progress_stalls(ctx: &Context, namespace: &str, name: &str) {
    let mut guard = match ctx.progress_stalls.lock() {
        Ok(g) => g,
        Err(poisoned) => poisoned.into_inner(),
    };
    guard.remove(&(namespace.to_string(), name.to_string()));
}

/// Spawn the controller. Returns when the underlying watcher
/// stream ends — under normal operation that means the leader
/// lease was lost and the process is about to exit.
pub async fn run(client: Client, metrics: Arc<Metrics>) -> Result<(), Error> {
    let ctx = Arc::new(Context {
        client: client.clone(),
        metrics,
        application_strategy: ApplicationMigrationStrategy,
        platform_strategy: PlatformMigrationStrategy::new(client.clone()),
        sourcecredential_strategy: SourceCredentialMigrationStrategy,
        progress_stalls: Mutex::new(HashMap::new()),
    });

    let api: Api<MigrationPlan> = Api::all(client);
    Controller::new(
        api,
        kube::runtime::watcher::Config::default().any_semantic(),
    )
    .shutdown_on_signal()
    .run(reconcile_with_deadline, error_policy, ctx)
    .for_each(|res| async move {
        match res {
            Ok((obj, _)) => debug!(plan = %obj.name, "migration reconcile completed"),
            Err(e) => warn!(error = %e, "migration reconcile error"),
        }
    })
    .await;
    Ok(())
}

/// [`reconcile`], abandoned once it runs past [`RECONCILE_DEADLINE`]. This —
/// never the unbounded reconcile — is what [`run`] hands kube-runtime, which
/// holds every later trigger for a plan while a pass for it is in flight
/// (WI-400), and publishes a `ReconcileTimedOut` Warning Event (WI-418).
async fn reconcile_with_deadline(
    plan: Arc<MigrationPlan>,
    ctx: Arc<Context>,
) -> Result<Action, Error> {
    let outcome =
        operator_core::deadline::within(RECONCILE_DEADLINE, reconcile(plan.clone(), ctx.clone()))
            .await;
    if let Err(Error::TimedOut(timed_out)) = &outcome {
        operator_core::deadline_event::publish(
            &ctx.client,
            REPORTER_CONTROLLER,
            plan.object_ref(&()),
            KIND,
            *timed_out,
        )
        .await;
    }
    outcome
}

/// Warn, count a pass abandoned at [`RECONCILE_DEADLINE`] on
/// `apprafter_reconcile_timeouts_total{kind="MigrationPlan"}`, and retry after
/// [`ERROR_REQUEUE_AFTER`]. Only the timeout is counted: this controller
/// records no other reconcile metric, before WI-400 or after it.
fn error_policy(_obj: Arc<MigrationPlan>, err: &Error, ctx: Arc<Context>) -> Action {
    warn!(error = %err, "MigrationController error_policy fired");
    if matches!(err, Error::TimedOut(_)) {
        ctx.metrics
            .reconcile_timeouts
            .with_label_values(&[KIND])
            .inc();
    }
    Action::requeue(ERROR_REQUEUE_AFTER)
}

async fn reconcile(plan: Arc<MigrationPlan>, ctx: Arc<Context>) -> Result<Action, Error> {
    let name = plan.name_any();
    let namespace = plan
        .metadata
        .namespace
        .clone()
        .unwrap_or_else(|| "apprafter-system".to_string());
    let raw_phase = plan
        .status
        .as_ref()
        .and_then(|s| s.phase.as_deref())
        .filter(|p| !p.is_empty());
    let phase = raw_phase.unwrap_or("pending-approval").to_string();
    let recent_rate =
        ctx.metrics
            .record_reconcile_object(KIND, &namespace, &name, jiff::Timestamp::now());
    if recent_rate > operator_core::metrics::RECONCILE_SPIN_THRESHOLD_PER_MIN
        && (recent_rate == operator_core::metrics::RECONCILE_SPIN_THRESHOLD_PER_MIN + 1
            || recent_rate.is_multiple_of(20))
    {
        warn!(
            plan = %name, %namespace,
            reconciles_per_min = recent_rate,
            "high reconcile frequency detected on MigrationPlan"
        );
    }
    debug!(plan = %name, %phase, "reconcile");

    let strategy = pick_strategy(&plan, &ctx)?;

    let pending_action = plan
        .metadata
        .annotations
        .as_ref()
        .and_then(|a| a.get(ANN_MIGRATION_ACTION))
        .map(|s| s.trim());

    if let Some(action) = pending_action {
        if phase == "pending-approval" {
            match action {
                "approve" => {
                    let new_status = with_phase(plan.status.as_ref(), "approved");
                    write_status(&ctx, &namespace, &name, &new_status).await?;
                    if let Err(e) = clear_migration_action_annotation(&ctx, &namespace, &name).await
                    {
                        warn!(
                            plan = %name,
                            %namespace,
                            error = %e,
                            "could not clear migration-action annotation after approval"
                        );
                    }
                    info!(plan = %name, %namespace, "approved MigrationPlan via Argo CD annotation");
                    return Ok(Action::requeue(RECONCILE_REQUEUE_AFTER_PROGRESS));
                }
                "reject" => {
                    if plan.spec.scope.type_ == "platform" {
                        let new_status = with_phase(plan.status.as_ref(), "rejected");
                        write_status(&ctx, &namespace, &name, &new_status).await?;
                        if let Err(e) =
                            clear_migration_action_annotation(&ctx, &namespace, &name).await
                        {
                            warn!(
                                plan = %name,
                                %namespace,
                                error = %e,
                                "could not clear migration-action annotation after rejection"
                            );
                        }
                        info!(plan = %name, %namespace, "rejected platform MigrationPlan via Argo CD annotation");
                        return Ok(Action::requeue(RECONCILE_REQUEUE_AFTER_PROGRESS));
                    }
                    warn!(
                        plan = %name,
                        %namespace,
                        scope = %plan.spec.scope.type_,
                        "ADR 0027 forbids rejecting non-platform MigrationPlan; clearing annotation"
                    );
                    clear_migration_action_annotation(&ctx, &namespace, &name).await?;
                    return Ok(Action::await_change());
                }
                other => {
                    warn!(
                        plan = %name,
                        %namespace,
                        action = %other,
                        "unrecognized migration-action annotation value; clearing"
                    );
                    clear_migration_action_annotation(&ctx, &namespace, &name).await?;
                    return Ok(Action::await_change());
                }
            }
        }
        debug!(
            plan = %name,
            %namespace,
            %phase,
            action = %action,
            "clearing stale migration-action annotation outside pending-approval"
        );
        if let Err(e) = clear_migration_action_annotation(&ctx, &namespace, &name).await {
            warn!(
                plan = %name,
                %namespace,
                error = %e,
                "could not clear stale migration-action annotation"
            );
        }
    }

    match phase.as_str() {
        // Awaiting external approval / reject — no work for
        // the controller. Future watch events (status patches)
        // trigger another reconcile.
        "pending-approval" => {
            clear_progress_stalls(&ctx, &namespace, &name);
            if raw_phase.is_none() {
                let new_status = with_phase(plan.status.as_ref(), "pending-approval");
                write_status(&ctx, &namespace, &name, &new_status).await?;
                info!(plan = %name, %namespace, "materialized initial pending-approval phase");
            }
            Ok(Action::await_change())
        }

        // External flip to `approved`. Move to `executing` so
        // step execution starts on the next reconcile cycle.
        "approved" => {
            let executed_len = plan
                .status
                .as_ref()
                .and_then(|s| s.executed_steps.as_ref())
                .map_or(0, Vec::len);
            let delay = observe_progress_delay(&ctx, &namespace, &name, "approved", executed_len);
            let new_status = with_phase(plan.status.as_ref(), "executing");
            write_status(&ctx, &namespace, &name, &new_status).await?;
            Ok(Action::requeue(delay))
        }

        "executing" => {
            execute_next_step(plan.as_ref(), strategy.as_ref(), &ctx, &namespace, &name).await
        }

        // External flip to `rejected`. Run strategy.reject
        // ONCE — `status.rejectedAt` marker prevents
        // re-invocation across operator pod restarts.
        //
        // Walk-fix #3 post-B.1.77: prior version called
        // `strategy.reject()` on every reconcile of a
        // rejected plan, which fires on cold-start cache
        // replay (operator restart, leader-election handoff,
        // etc.). For platform-scope plans the strategy SSA-
        // patches `PlatformStack.spec.pin` back to the
        // snapshot value, overriding ANY subsequent operator
        // action on pin — the rejected plan effectively pins
        // the platform forever. Marker-gated invocation
        // turns the call into a true one-shot.
        //
        // For application-scope plans `strategy.reject` is a
        // no-op per ADR 0027 (the webhook FSM also blocks
        // the transition); the marker still gets set so the
        // sealing behaviour is uniform across scopes.
        "rejected" => {
            clear_progress_stalls(&ctx, &namespace, &name);
            let already_applied = plan
                .status
                .as_ref()
                .and_then(|s| s.rejected_at.as_deref())
                .is_some();
            if already_applied {
                debug!(plan = %name, "rejected plan already sealed — skipping strategy.reject");
                return Ok(Action::await_change());
            }
            strategy.reject(plan.as_ref()).await?;
            let mut sealed = plan.status.clone().unwrap_or_default();
            sealed.rejected_at = Some(jiff::Timestamp::now().to_string());
            write_status(&ctx, &namespace, &name, &sealed).await?;
            info!(plan = %name, "rejected plan sealed");
            Ok(Action::await_change())
        }

        // Sealed states — no further action; controller awaits
        // external deletes / new plans.
        "completed" | "failed" => {
            clear_progress_stalls(&ctx, &namespace, &name);
            Ok(Action::await_change())
        }

        other => Err(Error::UnknownPhase(other.to_string())),
    }
}

/// Pure mapping of `scope.type` → `StrategyKey`. Pulled out
/// of `pick_strategy` so unit tests can exercise the scope
/// dispatch contract without constructing a kube `Client`
/// (which spawns tokio tasks at build time and was flaky under
/// `cargo test --workspace --all-features`).
fn pick_strategy_key(scope_type: &str) -> Result<StrategyKey, Error> {
    match scope_type {
        "application" => Ok(StrategyKey::Application),
        "platform" => Ok(StrategyKey::Platform),
        "sourcecredential" => Ok(StrategyKey::SourceCredential),
        other => Err(Error::UnknownScope(other.to_string())),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StrategyKey {
    Application,
    Platform,
    SourceCredential,
}

fn pick_strategy(plan: &MigrationPlan, ctx: &Context) -> Result<Arc<dyn MigrationStrategy>, Error> {
    match pick_strategy_key(&plan.spec.scope.type_)? {
        StrategyKey::Application => Ok(Arc::new(ctx.application_strategy.clone())),
        StrategyKey::Platform => Ok(Arc::new(ctx.platform_strategy.clone())),
        StrategyKey::SourceCredential => Ok(Arc::new(ctx.sourcecredential_strategy.clone())),
    }
}

async fn execute_next_step(
    plan: &MigrationPlan,
    strategy: &dyn MigrationStrategy,
    ctx: &Context,
    namespace: &str,
    name: &str,
) -> Result<Action, Error> {
    let executed = plan
        .status
        .as_ref()
        .and_then(|s| s.executed_steps.clone())
        .unwrap_or_default();
    let steps = plan.spec.plan.clone().unwrap_or_default();

    if executed.len() >= steps.len() {
        // All steps already run; transition to `completed`.
        // The empty-plan case (no steps) lands here on the
        // first reconcile after `approved` — also valid;
        // a zero-step migration completes immediately.
        let new_status = with_phase(plan.status.as_ref(), "completed");
        write_status(ctx, namespace, name, &new_status).await?;
        return Ok(Action::await_change());
    }

    let next_step = &steps[executed.len()];
    info!(plan = %name, step = next_step.step, "executing step");
    let started_at = jiff::Timestamp::now().to_string();
    let outcome = strategy.execute_step(plan, next_step).await?;
    let finished_at = jiff::Timestamp::now().to_string();

    let (outcome_str, message) = match &outcome {
        StepOutcome::Succeeded => ("succeeded".to_string(), None),
        StepOutcome::Failed { message } => ("failed".to_string(), Some(message.clone())),
        StepOutcome::Skipped { reason } => ("skipped".to_string(), Some(reason.clone())),
    };

    let mut new_executed = executed;
    new_executed.push(ExecutedStep {
        step: next_step.step,
        started_at,
        finished_at: Some(finished_at),
        outcome: outcome_str.clone(),
        message,
    });

    // If this step failed, seal the plan in `failed`. Otherwise
    // requeue immediately to run the next step (or transition
    // to `completed` when none remain).
    let next_phase = if matches!(outcome, StepOutcome::Failed { .. }) {
        "failed"
    } else if new_executed.len() >= steps.len() {
        "completed"
    } else {
        "executing"
    };

    let mut new_status = plan.status.clone().unwrap_or_default();
    new_status.phase = Some(next_phase.to_string());
    new_status.executed_steps = Some(new_executed);
    write_status(ctx, namespace, name, &new_status).await?;

    if next_phase == "executing" {
        let delay = observe_progress_delay(
            ctx,
            namespace,
            name,
            "executing",
            new_executed_len_for_delay(&new_status),
        );
        Ok(Action::requeue(delay))
    } else {
        clear_progress_stalls(ctx, namespace, name);
        Ok(Action::await_change())
    }
}

fn new_executed_len_for_delay(status: &MigrationPlanStatus) -> usize {
    status.executed_steps.as_ref().map_or(0, Vec::len)
}

fn with_phase(prior: Option<&MigrationPlanStatus>, phase: &str) -> MigrationPlanStatus {
    let mut status = prior.cloned().unwrap_or_default();
    status.phase = Some(phase.to_string());
    status
}

async fn write_status(
    ctx: &Context,
    namespace: &str,
    name: &str,
    new_status: &MigrationPlanStatus,
) -> Result<(), Error> {
    let api: Api<MigrationPlan> = Api::namespaced(ctx.client.clone(), namespace);
    let body = json!({
        "apiVersion": "apprafter.io/v1alpha1",
        "kind": "MigrationPlan",
        "metadata": { "name": name },
        "status": new_status,
    });
    // `force=true` is load-bearing here. External actors
    // (Backstage UI, `apprafter migration approve|reject`,
    // `kubectl patch --subresource=status`) write `status.phase`
    // and register their own SSA field manager
    // (`kubectl-patch` / `backstage` / etc.) as the owner of
    // that field. MigrationController's own SSA patch carrying
    // `phase=executing` (or `completed` / `failed`) without
    // `.force()` 409s with a managedFields conflict, the
    // reconcile error_policy retries forever on the same
    // conflict, and the plan freezes at `approved`.
    //
    // Walk-found bug v0.1.126 → v0.1.127. Application
    // controller's `apply_status` already uses `.force()` for
    // exactly this reason (operator-controllers/application).
    api.patch_status(
        name,
        &PatchParams::apply(FIELD_MANAGER).force(),
        &Patch::Apply(&body),
    )
    .await?;
    Ok(())
}

async fn clear_migration_action_annotation(
    ctx: &Context,
    namespace: &str,
    name: &str,
) -> Result<(), Error> {
    let api: Api<MigrationPlan> = Api::namespaced(ctx.client.clone(), namespace);
    let patch = json!({
        "metadata": {
            "annotations": {
                ANN_MIGRATION_ACTION: Value::Null,
            }
        }
    });
    api.patch(name, &PatchParams::default(), &Patch::Merge(&patch))
        .await?;
    Ok(())
}

// Public for callers that want to bound the controller's
// listing scope (smoke tests, scripted backfills). Default
// run() uses cluster-scoped listing — MigrationPlans live in
// apprafter-system today but we don't gate the controller on
// that namespace.
#[allow(dead_code)]
async fn list_all(client: &Client) -> Result<Vec<MigrationPlan>, Error> {
    let api: Api<MigrationPlan> = Api::all(client.clone());
    let lst = api.list(&ListParams::default()).await?;
    Ok(lst.items)
}

// Trait re-export to make trait-method dispatch ergonomic at
// call sites without `use operator_core::MigrationStrategy;`
// in every file.
#[async_trait]
pub trait MigrationDispatch: MigrationStrategy {}
#[async_trait]
impl<T: MigrationStrategy + ?Sized> MigrationDispatch for T {}

#[cfg(test)]
mod tests {
    use super::*;
    use operator_core::{
        MigrationApplicationRef, MigrationApplicationScope, MigrationPlanScope, MigrationPlanSpec,
        MigrationPlanStatus, MigrationStep, MigrationTrigger,
    };

    fn build_plan(
        scope_type: &str,
        steps: Vec<MigrationStep>,
        phase: Option<&str>,
    ) -> MigrationPlan {
        let spec = MigrationPlanSpec {
            scope: MigrationPlanScope {
                type_: scope_type.into(),
                application: Some(MigrationApplicationScope {
                    ref_: MigrationApplicationRef {
                        name: "parser".into(),
                        namespace: "demo".into(),
                    },
                    environment: "prod".into(),
                }),
                platform: None,
                sourcecredential: None,
            },
            trigger: MigrationTrigger {
                type_: "t".into(),
                field: "f".into(),
                from: None,
                to: None,
                approved_spec_hash: None,
            },
            risks: None,
            changes: None,
            plan: Some(steps),
            approvers: None,
            previous_spec_snapshot: None,
        };
        let mut plan = MigrationPlan::new("p", spec);
        if let Some(p) = phase {
            plan.status = Some(MigrationPlanStatus {
                phase: Some(p.into()),
                ..MigrationPlanStatus::default()
            });
        }
        plan
    }

    fn step(n: u32) -> MigrationStep {
        MigrationStep {
            step: n,
            action: format!("action-{n}"),
            estimated_duration: None,
            reversible: None,
        }
    }

    #[test]
    fn with_phase_carries_executed_steps_forward() {
        // The phase-update helper preserves the prior status's
        // executedSteps so a transition write doesn't blank
        // out the audit trail. Regression guard against a
        // future refactor that "clears" status on phase flip.
        let prior = MigrationPlanStatus {
            phase: Some("approved".into()),
            executed_steps: Some(vec![ExecutedStep {
                step: 1,
                started_at: "2026-05-22T12:00:00+00:00".into(),
                finished_at: Some("2026-05-22T12:00:30+00:00".into()),
                outcome: "succeeded".into(),
                message: None,
            }]),
            ..MigrationPlanStatus::default()
        };
        let next = with_phase(Some(&prior), "executing");
        assert_eq!(next.phase.as_deref(), Some("executing"));
        assert_eq!(next.executed_steps.as_ref().map(Vec::len), Some(1));
    }

    #[test]
    fn with_phase_starts_from_default_when_prior_is_none() {
        let next = with_phase(None, "approved");
        assert_eq!(next.phase.as_deref(), Some("approved"));
        assert!(next.executed_steps.is_none());
    }

    #[test]
    fn pick_strategy_key_application_scope_returns_application_key() {
        // Pure scope-dispatch contract. We test the pure
        // string→key mapping (no kube::Client construction)
        // because tokio runtime build flake when run under
        // `cargo test --workspace --all-features` made the
        // Client-based variant unreliable.
        assert_eq!(
            pick_strategy_key("application").unwrap(),
            StrategyKey::Application
        );
    }

    #[test]
    fn pick_strategy_key_platform_scope_returns_platform_key() {
        assert_eq!(
            pick_strategy_key("platform").unwrap(),
            StrategyKey::Platform
        );
    }

    #[test]
    fn pick_strategy_key_sourcecredential_scope_returns_sourcecredential_key() {
        // 2.16b-sc: a sourcecredential-scope plan routes to the
        // SourceCredential strategy.
        assert_eq!(
            pick_strategy_key("sourcecredential").unwrap(),
            StrategyKey::SourceCredential
        );
    }

    #[test]
    fn pick_strategy_key_unknown_scope_returns_error() {
        let err = pick_strategy_key("tenant").expect_err("must error on unknown scope");
        match err {
            Error::UnknownScope(s) => assert_eq!(s, "tenant"),
            other => panic!("expected UnknownScope, got {other:?}"),
        }
    }

    #[test]
    fn empty_plan_steps_signal_completion_immediately() {
        // The execute_next_step helper, given an empty
        // spec.plan vec, must transition to `completed` on
        // first call — zero-step plans are legal (a plan
        // whose execution is purely declarative / advisory).
        let plan = build_plan("application", vec![], Some("executing"));
        let executed = plan
            .status
            .as_ref()
            .and_then(|s| s.executed_steps.clone())
            .unwrap_or_default();
        let steps = plan.spec.plan.clone().unwrap_or_default();
        assert!(executed.len() >= steps.len());
    }

    #[test]
    fn step_index_tracks_executed_steps_length() {
        // The reconcile loop's "what step is next" reduces to
        // `executed_steps.len()`. Pin this so a refactor that
        // changes the marker semantics surfaces here.
        let mut plan = build_plan(
            "application",
            vec![step(1), step(2), step(3)],
            Some("executing"),
        );
        plan.status.as_mut().unwrap().executed_steps = Some(vec![ExecutedStep {
            step: 1,
            started_at: "t".into(),
            finished_at: Some("t".into()),
            outcome: "succeeded".into(),
            message: None,
        }]);
        let executed = plan
            .status
            .as_ref()
            .unwrap()
            .executed_steps
            .as_ref()
            .unwrap();
        assert_eq!(executed.len(), 1);
        // Next step index would be 1 (zero-based), pointing
        // at the second step in spec.plan[].
        let steps = plan.spec.plan.as_ref().unwrap();
        assert_eq!(steps[executed.len()].step, 2);
    }

    #[test]
    fn rejected_plan_with_rejected_at_marker_is_sealed() {
        // Walk-fix #3 contract: once `status.rejectedAt` is
        // set, the controller treats the rejected plan as
        // sealed. Encodes the helper logic the reconcile body
        // uses (`plan.status.as_ref().and_then(|s|
        // s.rejected_at.as_deref()).is_some()`); pin against
        // future refactors that might drop the marker check.
        let mut plan = build_plan("platform", vec![], Some("rejected"));
        plan.status.as_mut().unwrap().rejected_at = Some("2026-05-22T22:55:44+00:00".into());
        let sealed = plan
            .status
            .as_ref()
            .and_then(|s| s.rejected_at.as_deref())
            .is_some();
        assert!(sealed, "plan with rejectedAt marker must be sealed");
    }

    #[test]
    fn rejected_plan_without_rejected_at_marker_is_not_sealed() {
        // The complementary case: first time controller sees
        // phase=rejected, marker is absent → strategy.reject
        // must fire. Subsequent reconcile sets the marker
        // before write — so this branch is taken at most once
        // per plan lifetime.
        let plan = build_plan("platform", vec![], Some("rejected"));
        let sealed = plan
            .status
            .as_ref()
            .and_then(|s| s.rejected_at.as_deref())
            .is_some();
        assert!(
            !sealed,
            "freshly-rejected plan without rejectedAt marker must NOT be considered sealed"
        );
    }

    // ---- WI-400: the reconcile deadline ----

    /// The controller's context over an apiserver that accepts every request
    /// and never answers.
    fn stalled_context() -> Arc<Context> {
        let client = operator_core::testing::stalled_client();
        Arc::new(Context {
            client: client.clone(),
            metrics: Arc::new(operator_core::Metrics::new()),
            application_strategy: ApplicationMigrationStrategy,
            platform_strategy: PlatformMigrationStrategy::new(client),
            sourcecredential_strategy: SourceCredentialMigrationStrategy,
            progress_stalls: Mutex::new(HashMap::new()),
        })
    }

    /// The log is the only record of a cut pass that names the plan
    /// (`MigrationPlanStatus` has no condition to carry it, and the metric
    /// only counts it), so the timeout must read as a timeout, with its bound
    /// — not as "kube API error", which sends an operator after RBAC or the
    /// network.
    #[test]
    fn a_timed_out_migration_pass_names_the_deadline_it_ran_past() {
        let shown = Error::from(operator_core::deadline::ReconcileTimedOut {
            after: RECONCILE_DEADLINE,
        })
        .to_string();
        assert_eq!(shown, "reconcile did not finish within 190s");
    }

    /// The WI-400 hang on the FSM's own write: the `approved → executing`
    /// status apply is accepted and never answered. Unbounded, the plan sits
    /// at `approved` — and every later trigger for it is held — until the
    /// client's 295s read timeout, or forever above the socket. Bounded, the
    /// pass gives up at exactly [`RECONCILE_DEADLINE`] with this controller's
    /// own error.
    #[tokio::test(start_paused = true)]
    async fn an_approved_plan_whose_status_write_never_answers_is_abandoned_at_the_deadline() {
        let plan = Arc::new(build_plan("application", vec![step(1)], Some("approved")));
        let started = tokio::time::Instant::now();

        // Bounded from outside as well, so a pass that is no longer cut fails
        // this test instead of hanging it.
        let outcome = tokio::time::timeout(
            RECONCILE_DEADLINE * 2,
            reconcile_with_deadline(plan, stalled_context()),
        )
        .await
        .expect("the deadline must cut a pass whose status write never answers");

        assert_eq!(
            started.elapsed(),
            RECONCILE_DEADLINE + operator_core::deadline_event::PUBLISH_BOUND
        );
        match outcome {
            Err(Error::TimedOut(timed_out)) => assert_eq!(timed_out.after, RECONCILE_DEADLINE),
            other => panic!("expected Error::TimedOut, got {other:?}"),
        }
    }

    /// The same bound covers the strategy, which is where a future real step
    /// runner would hang: a rejected platform-scope plan reads
    /// `PlatformStack/default` before it can revert the pin, and that read is
    /// accepted and never answered.
    #[tokio::test(start_paused = true)]
    async fn a_rejected_plan_whose_pin_read_never_answers_is_abandoned_at_the_deadline() {
        let mut plan = build_plan("platform", vec![], Some("rejected"));
        plan.spec.previous_spec_snapshot = Some(json!({ "pin": "0.2.70" }));
        let started = tokio::time::Instant::now();

        let outcome = tokio::time::timeout(
            RECONCILE_DEADLINE * 2,
            reconcile_with_deadline(Arc::new(plan), stalled_context()),
        )
        .await
        .expect("the deadline must cut a pass whose strategy never answers");

        assert_eq!(
            started.elapsed(),
            RECONCILE_DEADLINE + operator_core::deadline_event::PUBLISH_BOUND
        );
        assert!(
            matches!(outcome, Err(Error::TimedOut(_))),
            "expected Error::TimedOut, got {outcome:?}"
        );
    }

    fn context_with(client: Client) -> Arc<Context> {
        Arc::new(Context {
            client: client.clone(),
            metrics: Arc::new(operator_core::Metrics::new()),
            application_strategy: ApplicationMigrationStrategy,
            platform_strategy: PlatformMigrationStrategy::new(client),
            sourcecredential_strategy: SourceCredentialMigrationStrategy,
            progress_stalls: Mutex::new(HashMap::new()),
        })
    }

    type RecordedCalls = Arc<std::sync::Mutex<Vec<(String, String, serde_json::Value)>>>;

    fn event_recording_client(stall_status: bool) -> (Client, RecordedCalls) {
        let log = Arc::new(std::sync::Mutex::new(Vec::new()));
        let sink = log.clone();
        let service = tower::service_fn(move |req: http::Request<kube::client::Body>| {
            let sink = sink.clone();
            async move {
                let method = req.method().to_string();
                let uri = req.uri().to_string();
                let bytes = req.into_body().collect_bytes().await.expect("request body");
                let body: serde_json::Value =
                    serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null);
                sink.lock()
                    .expect("log")
                    .push((method.clone(), uri.clone(), body));
                if stall_status && method == "PATCH" && uri.contains("/status") {
                    return std::future::pending().await;
                }
                let (status, payload) = if method == "POST" && uri.contains("/events") {
                    (
                        201,
                        json!({
                            "apiVersion": "events.k8s.io/v1", "kind": "Event",
                            "metadata": { "name": "p.1", "namespace": "apps" },
                        }),
                    )
                } else {
                    let mut p = build_plan("application", vec![step(1)], Some("executing"));
                    p.metadata.namespace = Some("apps".into());
                    (200, serde_json::to_value(&p).expect("plan json"))
                };
                Ok::<_, std::convert::Infallible>(
                    http::Response::builder()
                        .status(status)
                        .header("content-type", "application/json")
                        .body(kube::client::Body::from(
                            serde_json::to_vec(&payload).expect("json"),
                        ))
                        .expect("response"),
                )
            }
        });
        (Client::new(service, "apps"), log)
    }

    #[tokio::test(start_paused = true)]
    async fn a_timed_out_migration_pass_publishes_a_warning_event() {
        let (client, log) = event_recording_client(true);
        let mut plan = build_plan("application", vec![step(1)], Some("approved"));
        plan.metadata.namespace = Some("apps".into());
        plan.metadata.uid = Some("u-mp".into());

        let err = reconcile_with_deadline(Arc::new(plan), context_with(client))
            .await
            .expect_err("stalled status patch must time out");
        assert!(matches!(err, Error::TimedOut(_)), "{err:?}");

        let calls = log.lock().expect("log").clone();
        let events: Vec<_> = calls
            .iter()
            .filter(|(m, u, _)| m == "POST" && u.contains("/events"))
            .collect();
        assert_eq!(events.len(), 1, "{calls:#?}");
        let body = &events[0].2;
        assert_eq!(body["type"], json!("Warning"));
        assert_eq!(body["reason"], json!("ReconcileTimedOut"));
        assert_eq!(body["reportingController"], json!(REPORTER_CONTROLLER));
        assert_eq!(body["regarding"]["kind"], json!("MigrationPlan"));
        assert_eq!(body["regarding"]["name"], json!("p"));
        assert_eq!(body["regarding"]["namespace"], json!("apps"));
        assert_eq!(body["regarding"]["uid"], json!("u-mp"));
        assert!(
            body["note"].as_str().is_some_and(
                |n| n.starts_with("MigrationPlan reconcile did not finish within 190s:")
            ),
            "{body}"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_finishing_migration_pass_publishes_no_timeout_event() {
        let (client, log) = event_recording_client(false);
        let mut plan = build_plan("application", vec![step(1)], Some("approved"));
        plan.metadata.namespace = Some("apps".into());
        reconcile_with_deadline(Arc::new(plan), context_with(client))
            .await
            .expect("finishing pass succeeds");
        let calls = log.lock().expect("log").clone();
        assert!(
            !calls
                .iter()
                .any(|(m, u, _)| m == "POST" && u.contains("/events")),
            "a finishing pass must publish no timeout event: {calls:#?}"
        );
    }

    /// A pass abandoned at the deadline is counted on
    /// `apprafter_reconcile_timeouts_total{kind="MigrationPlan"}`, beside its
    /// WARN line, so a walk or an alert sees it without reading the log
    /// (WI-400). `stalled_client()` spawns its buffer task, hence the runtime.
    #[tokio::test]
    async fn error_policy_counts_a_timed_out_pass_on_the_timeout_counter() {
        let ctx = stalled_context();
        let plan = Arc::new(build_plan("application", vec![step(1)], Some("approved")));
        let err = Error::from(operator_core::deadline::ReconcileTimedOut {
            after: RECONCILE_DEADLINE,
        });

        let action = error_policy(plan, &err, ctx.clone());

        assert_eq!(
            ctx.metrics
                .reconcile_timeouts
                .with_label_values(&[KIND])
                .get(),
            1.0
        );
        assert_eq!(action, Action::requeue(ERROR_REQUEUE_AFTER));
    }

    /// Only a timeout is counted: any other error leaves the series at zero,
    /// which is what the metric promises on a healthy operator.
    #[tokio::test]
    async fn error_policy_counts_no_other_error_as_a_timeout() {
        let ctx = stalled_context();
        let plan = Arc::new(build_plan("application", vec![step(1)], Some("approved")));

        for err in [
            Error::UnknownPhase("paused".into()),
            Error::MissingField("executedSteps".into()),
        ] {
            let action = error_policy(plan.clone(), &err, ctx.clone());
            assert_eq!(action, Action::requeue(ERROR_REQUEUE_AFTER), "{err}");
        }

        assert_eq!(
            ctx.metrics
                .reconcile_timeouts
                .with_label_values(&[KIND])
                .get(),
            0.0
        );
    }

    /// The deadline only exists if `run` hands kube-runtime the BOUNDED
    /// reconcile; a `Controller` needs a live watch, so the run site is read
    /// instead. The needle is assembled with `concat!` so this test's own
    /// text can never satisfy it.
    #[test]
    fn the_migration_controller_runs_the_deadline_bounded_reconcile() {
        let production = include_str!("reconcile.rs")
            .split("#[cfg(test)]")
            .next()
            .expect("reconcile.rs has production code above its test module");
        let wired = concat!(".run(reconcile_with_", "deadline, error_policy, ctx)");
        assert!(
            production.contains(wired),
            "run() must drive reconcile_with_deadline, not the unbounded reconcile"
        );
    }

    #[tokio::test]
    async fn stuck_executing_plan_backs_off_to_60s_and_resets_on_progress() {
        assert_eq!(progress_requeue_delay(0), Duration::from_secs(1));
        assert_eq!(progress_requeue_delay(1), Duration::from_secs(2));
        assert_eq!(progress_requeue_delay(2), Duration::from_secs(4));
        assert_eq!(progress_requeue_delay(3), Duration::from_secs(8));
        assert_eq!(progress_requeue_delay(4), Duration::from_secs(15));
        assert_eq!(progress_requeue_delay(5), Duration::from_secs(30));
        assert_eq!(progress_requeue_delay(6), Duration::from_secs(60));
        assert_eq!(progress_requeue_delay(50), Duration::from_secs(60));

        let ctx = stalled_context();
        assert_eq!(
            observe_progress_delay(&ctx, "demo", "p1", "approved", 0),
            Duration::from_secs(1)
        );
        assert_eq!(
            observe_progress_delay(&ctx, "demo", "p1", "approved", 0),
            Duration::from_secs(2)
        );
        assert_eq!(
            observe_progress_delay(&ctx, "demo", "p1", "approved", 0),
            Duration::from_secs(4)
        );
        // Advancing phase or step resets the stall counter back to 1s.
        assert_eq!(
            observe_progress_delay(&ctx, "demo", "p1", "executing", 1),
            Duration::from_secs(1)
        );
        clear_progress_stalls(&ctx, "demo", "p1");
    }

    fn recording_plan_client(scope_type: &str, phase: &str) -> (Client, RecordedCalls) {
        let log = Arc::new(std::sync::Mutex::new(Vec::new()));
        let sink = log.clone();
        let scope_type = scope_type.to_string();
        let phase = phase.to_string();
        let service = tower::service_fn(move |req: http::Request<kube::client::Body>| {
            let sink = sink.clone();
            let scope_type = scope_type.clone();
            let phase = phase.clone();
            async move {
                let method = req.method().to_string();
                let uri = req.uri().to_string();
                let bytes = req.into_body().collect_bytes().await.expect("request body");
                let body: serde_json::Value =
                    serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null);
                sink.lock().expect("log").push((method, uri, body));
                let mut p = build_plan(&scope_type, vec![step(1)], Some(&phase));
                p.metadata.namespace = Some("apps".into());
                let payload = serde_json::to_value(&p).expect("plan json");
                Ok::<_, std::convert::Infallible>(
                    http::Response::builder()
                        .status(200)
                        .header("content-type", "application/json")
                        .body(kube::client::Body::from(
                            serde_json::to_vec(&payload).expect("json"),
                        ))
                        .expect("response"),
                )
            }
        });
        (Client::new(service, "apps"), log)
    }

    #[tokio::test]
    async fn migration_action_approve_patches_status_and_clears_annotation() {
        let (client, log) = recording_plan_client("application", "pending-approval");
        let mut plan = build_plan("application", vec![step(1)], Some("pending-approval"));
        plan.metadata.namespace = Some("apps".into());
        plan.metadata.annotations = Some(std::collections::BTreeMap::from([(
            ANN_MIGRATION_ACTION.to_string(),
            "approve".to_string(),
        )]));

        let action = reconcile(Arc::new(plan), context_with(client))
            .await
            .expect("approve action succeeds");
        assert_eq!(action, Action::requeue(RECONCILE_REQUEUE_AFTER_PROGRESS));

        let calls = log.lock().expect("log");
        assert!(
            calls.iter().any(|(m, u, b)| {
                m == "PATCH"
                    && u.contains("/migrationplans/p/status")
                    && b.pointer("/status/phase") == Some(&json!("approved"))
            }),
            "expected status.phase=approved patch in {calls:#?}"
        );
        assert!(
            calls.iter().any(|(m, u, b)| {
                m == "PATCH"
                    && !u.contains("/status")
                    && b.pointer("/metadata/annotations")
                        .and_then(|a| a.get(ANN_MIGRATION_ACTION))
                        == Some(&Value::Null)
            }),
            "expected annotation removal patch in {calls:#?}"
        );
    }

    #[tokio::test]
    async fn migration_action_reject_on_platform_patches_status_and_clears_annotation() {
        let (client, log) = recording_plan_client("platform", "pending-approval");
        let mut plan = build_plan("platform", vec![step(1)], Some("pending-approval"));
        plan.metadata.namespace = Some("apprafter-system".into());
        plan.metadata.annotations = Some(std::collections::BTreeMap::from([(
            ANN_MIGRATION_ACTION.to_string(),
            "reject".to_string(),
        )]));

        let action = reconcile(Arc::new(plan), context_with(client))
            .await
            .expect("platform reject action succeeds");
        assert_eq!(action, Action::requeue(RECONCILE_REQUEUE_AFTER_PROGRESS));

        let calls = log.lock().expect("log");
        assert!(
            calls.iter().any(|(m, u, b)| {
                m == "PATCH"
                    && u.contains("/migrationplans/p/status")
                    && b.pointer("/status/phase") == Some(&json!("rejected"))
            }),
            "expected status.phase=rejected patch in {calls:#?}"
        );
        assert!(
            calls
                .iter()
                .any(|(m, u, _)| m == "PATCH" && !u.contains("/status")),
            "expected annotation removal patch in {calls:#?}"
        );
    }

    #[tokio::test]
    async fn migration_action_reject_on_application_clears_annotation_without_rejecting() {
        let (client, log) = recording_plan_client("application", "pending-approval");
        let mut plan = build_plan("application", vec![step(1)], Some("pending-approval"));
        plan.metadata.namespace = Some("apps".into());
        plan.metadata.annotations = Some(std::collections::BTreeMap::from([(
            ANN_MIGRATION_ACTION.to_string(),
            "reject".to_string(),
        )]));

        let action = reconcile(Arc::new(plan), context_with(client))
            .await
            .expect("application reject clears annotation");
        assert_eq!(action, Action::await_change());

        let calls = log.lock().expect("log");
        assert!(
            !calls
                .iter()
                .any(|(m, u, _)| m == "PATCH" && u.contains("/status")),
            "application-scope reject must NOT patch status: {calls:#?}"
        );
        assert!(
            calls
                .iter()
                .any(|(m, u, _)| m == "PATCH" && !u.contains("/status")),
            "expected annotation removal patch in {calls:#?}"
        );
    }

    #[tokio::test]
    async fn stale_migration_action_on_completed_plan_is_cleared_without_status_patch() {
        let (client, log) = recording_plan_client("application", "completed");
        let mut plan = build_plan("application", vec![step(1)], Some("completed"));
        plan.metadata.namespace = Some("apps".into());
        plan.metadata.annotations = Some(std::collections::BTreeMap::from([(
            ANN_MIGRATION_ACTION.to_string(),
            "approve".to_string(),
        )]));

        let action = reconcile(Arc::new(plan), context_with(client))
            .await
            .expect("stale annotation cleared");
        assert_eq!(action, Action::await_change());

        let calls = log.lock().expect("log");
        assert!(
            !calls
                .iter()
                .any(|(m, u, _)| m == "PATCH" && u.contains("/status")),
            "completed plan must not patch status: {calls:#?}"
        );
        assert!(
            calls
                .iter()
                .any(|(m, u, _)| m == "PATCH" && !u.contains("/status")),
            "expected stale annotation removal patch in {calls:#?}"
        );
    }

    #[tokio::test]
    async fn unset_phase_materializes_pending_approval_once() {
        let (client, log) = recording_plan_client("platform", "pending-approval");
        let mut plan = build_plan("platform", vec![step(1)], None);
        plan.metadata.namespace = Some("apprafter-system".into());

        let action = reconcile(Arc::new(plan), context_with(client))
            .await
            .expect("initial phase materialization succeeds");
        assert_eq!(action, Action::await_change());

        let calls = log.lock().expect("log");
        let status_patches: Vec<_> = calls
            .iter()
            .filter(|(m, u, _)| m == "PATCH" && u.contains("/migrationplans/p/status"))
            .collect();
        assert_eq!(
            status_patches.len(),
            1,
            "expected exactly one status patch: {calls:#?}"
        );
        assert_eq!(
            status_patches[0].2.pointer("/status/phase"),
            Some(&json!("pending-approval"))
        );
    }

    #[tokio::test]
    async fn explicit_pending_approval_writes_no_status() {
        let (client, log) = recording_plan_client("platform", "pending-approval");
        let mut plan = build_plan("platform", vec![step(1)], Some("pending-approval"));
        plan.metadata.namespace = Some("apprafter-system".into());

        let action = reconcile(Arc::new(plan), context_with(client))
            .await
            .expect("explicit pending-approval succeeds");
        assert_eq!(action, Action::await_change());

        let calls = log.lock().expect("log");
        assert!(
            calls.is_empty(),
            "explicit pending-approval must not issue status writes: {calls:#?}"
        );
    }
}
