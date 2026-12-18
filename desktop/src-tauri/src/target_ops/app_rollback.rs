// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The application-rollback prepare (D.6, WI-1115): the Rollback
//! confirmation's reviewed Git-or-pin plan HELD over the exact selected
//! target and RUN once — the native adapter over the shipped WI-1112/WI-1114
//! core doors, the accepted bounded Restart hold path
//! (`target_ops/app_restart.rs`) adapted, with no second plan system and no
//! page-side payload.
//!
//! The page names only the four user-facing choices ([`AppRollbackForm`]):
//! the explicitly selected target, the selected row's exact `metadata.name`,
//! the REQUIRED registration-vs-one-workload choice and the REQUIRED
//! previous-vs-explicit destination. Everything that must not drift is
//! derived in Rust and in the core: the target request
//! ([`RollbackRequest`]) from the destination choice — `previous` is the
//! cluster's own retained-digest-or-previous-revision, `explicit` is judged
//! by the ONE shared classifier exactly as the CLI's `--to` is — and the
//! workload choice against the registration's OWN `status.resources[]`. No
//! namespace, no manager, no manifest, no UID, no resourceVersion, no pin
//! reference and no resolved mode crosses in: the ready plan's payload
//! ([`RollbackPlanPayload`], `#[serde(skip)]`) binds the target, the
//! original request and every held identity in Rust and never serialises.
//! The wire shows the bounded review ([`AppRollbackPrepared::Ready`]'s
//! [`PlanView`]: the current → desired Git revision with the known-or-unknown
//! affected workloads, or the actual composed pin reference with the
//! tag-following it loses) and the typed refusals, nothing else.
//!
//! Preparing is a READ the page follows (`op_subscribe`) and can dismiss
//! (`op_cancel`), over this operation's own foreground admission (the
//! Restart pattern): the ticket is captured synchronously at start, the
//! executor rechecks it before anything runs — and AGAIN after Core and
//! before the plan is held, so a lock (or a cancel) that retired the ticket
//! while the prepare reads ran holds nothing. Nothing writes on the way:
//! the prepare is the WI-1112 read-only review, its exact typed refusals
//! ([`NoRollbackPlan`]) crossing verbatim as [`AppRollbackPrepared::Refused`].
//!
//! Only the normal `op_execute`, given the held [`OpId`], can dispatch the
//! rollback: the bounded plan sits in the existing operation manager (the
//! one plan system) and is consumed by ONE dispatch — a second is
//! `plan_not_found` — invalidated by dismiss, cancel, a lock or the quit
//! exactly like every plan. A rollback is ONE conditional patch or ONE pin
//! apply, so confirming it asks NO destructive owner gesture
//! (`PlanView::gesture` is `none`): there is deliberately no second
//! lifecycle and no owner password for it. The dispatch confirms no new
//! payload: its executor closure holds the [`ClusterAccess`] the prepare
//! opened (the wire never sees it) and hands the accepted WI-1114 execute
//! door the very plan the prepare returned — the door re-verifies the
//! reviewed rollback freshly on THIS access's target, then sends the ONE
//! write the reviewed arm names (the registration's conditional
//! `targetRevision` merge patch, or the workload CR's guarded pin apply
//! under the ONE pin manager). Its typed answer crosses whole as the
//! operation's result: the Git arm's requested/conflicted/refused/unknown
//! patch fact or the pin arm's pinned/… apply fact, `Refused` — a lost
//! reply is the truthful `Unknown`, never a claimed sync — and a cancel
//! that lands BEFORE any write is the operation cancelled, provably
//! writeless.

use std::sync::Arc;

use apprafter_core::apps::rollback::prepare::{
    RollbackPlanPayload, RollbackPrepared, RollbackRequest,
};
use apprafter_core::cluster::ClusterAccess;
use apprafter_core::{CancellationToken, CoreError, CoreResult, Outcome, Plan, TargetRef, UiError};
pub use apprafter_desktop_ipc::{
    AppRollbackDestination, AppRollbackForm, AppRollbackPrepared, AppRollbackScope,
};
use apprafter_desktop_ipc::{OpId, PlanView};

use crate::app::Shell;
use crate::ops::{Executor, OperationManager, PlanParts};
use crate::read_registry::Registry;

/// What confirming the held review says it does (`AuthPurpose::Confirm`'s
/// verb). A bounded rollback asks no gesture today; the verb names the change
/// should that ever change, as `target add`'s "add" does.
const CONFIRM_VERB: &str = "rollback";

/// The insert→re-check window's seam (the Restart pattern): what runs once
/// between the held plan's insertion and its admission re-check. Production
/// passes a no-op; the narrow deterministic coverage injects the admission
/// retirement into exactly that window.
pub(crate) type WindowHook = Arc<dyn Fn() + Send + Sync>;

/// Hold the ready bounded plan in the ONE operation manager: the review is
/// what the page sees; what runs once, exactly once, is the WI-1114 execute
/// door over the access the prepare opened — no new payload, no resolved
/// mode, no second operation system. The ORIGINAL admission is re-validated
/// around the insertion on both sides: a retirement that lands inside the
/// insert window makes the just-held id discarded at once, so the caller is
/// answered cancelled and no id that no longer exists is ever answered.
/// Dismissed, cancelled, locked and quit plans go the way every plan goes.
fn hold_plan(
    ops: &Arc<OperationManager>,
    reads: &Arc<Registry>,
    stamp: u64,
    cancel: &CancellationToken,
    plan: Plan<RollbackPlanPayload>,
    access: ClusterAccess,
    between_insert_and_check: &WindowHook,
) -> CoreResult<PlanView> {
    let parts = PlanParts {
        target: Some(plan.payload.target.name().to_owned()),
        changes: plan.changes.clone(),
        ..PlanParts::new(plan.class, plan.title.clone(), CONFIRM_VERB)
    };
    // The held execution re-proves the ORIGINAL admission at its own entry:
    // a stale id cannot be dispatched after lock→unlock however it came to
    // still exist. A bounded plan asks no gesture; the WI-1114 door
    // re-verifies the reviewed rollback freshly and writes nothing it did
    // not re-review.
    let entry_reads = Arc::clone(reads);
    let exec: Executor = Box::new(move |_reporter, cancel| {
        if !entry_reads.foreground_ticket_valid(stamp) {
            return Err(CoreError::Cancelled);
        }
        let executed = access.app_rollback_execute(plan, cancel)?;
        Ok(Outcome::Completed {
            result: super::to_json(&executed),
        })
    });
    let view = ops.register_plan(parts, exec);
    between_insert_and_check();
    // The original admission, re-validated AFTER the insertion too: a
    // retirement (or a cancel) that landed inside the insert window means
    // the plan is held past its world — it is DISCARDED at once, and this
    // prepare ends cancelled with the wire never learning an id.
    if !reads.foreground_ticket_valid(stamp) || cancel.check().is_err() {
        ops.discard(view.op_id);
        return Err(CoreError::Cancelled);
    }
    Ok(view)
}

/// Prepare the Rollback confirmation's reviewed plan on the named target
/// (D.6, WI-1115). Called from the SYNCHRONOUS command wrapper: the
/// foreground admission ticket is captured here, before any operation
/// exists, and the executor — on the operation's own thread — rechecks it
/// before anything runs and again after the core's prepare, on both sides of
/// the plan's insertion (a retirement inside the insert window discards the
/// just-held id at once), and once more at the held execution's own entry,
/// so a stale id cannot be executed after lock→unlock. A lock (or quit) that
/// retired the ticket between capture and execution ends the read cancelled
/// and holds nothing; a cancel that lands mid-prepare does the same.
///
/// The exact selected target is resolved against the store as it is then
/// ([`TargetRef::named`]; a vanished one is the core's own `TargetNotFound`)
/// and [`ClusterAccess::open`] materialises its kubeconfig copy, which lives
/// exactly as long as the access — for the held plan, until it is executed,
/// dropped by dismiss/cancel/lock/quit, or swept. The prepare is the core's
/// WI-1112 read-only review, verbatim: the fixed apps visibility, the
/// destination judged by the ONE shared classifier, the workload resolved
/// against the registration's own refs only, every selected object held
/// whole, its exact typed refusals — no widening argument exists on the wire
/// to move any of it, and both closed choices are REQUIRED, never defaulted.
pub fn start_app_rollback_prepare(shell: &Shell, form: AppRollbackForm) -> Result<OpId, UiError> {
    start_app_rollback_prepare_with(shell, form, Arc::new(|| {}))
}

/// [`start_app_rollback_prepare`], the insert→re-check window's hook
/// injected — the narrow deterministic coverage fires the admission
/// retirement inside exactly that window; production passes the no-op.
fn start_app_rollback_prepare_with(
    shell: &Shell,
    form: AppRollbackForm,
    between_insert_and_check: WindowHook,
) -> Result<OpId, UiError> {
    // The foreground admission ticket, captured synchronously: a lock that
    // closed between capture and execution rejects its own ticket in the
    // executor; the startup fence's exact refusal answers here.
    let stamp = shell.reads.foreground_ticket().map_err(|why| match why {
        crate::read_registry::JoinError::Refused(refused) => refused,
        crate::read_registry::JoinError::Closed | crate::read_registry::JoinError::Stale => {
            crate::read_commands::closed(shell)
        }
    })?;
    let reads = Arc::clone(&shell.reads);
    let ops = Arc::clone(&shell.ops);
    let context = shell.tool_context_later();
    let op_target = form.target.trim().to_string();
    let selected = form.registration.trim().to_string();
    let listed = op_target.clone();
    let title = format!("Roll back application · {}", selected);
    let executor: Executor = Box::new(move |_reporter, cancel| {
        // The captured ticket, rechecked BEFORE anything runs, then the
        // operation's own cancellation.
        if !reads.foreground_ticket_valid(stamp) {
            return Err(CoreError::Cancelled);
        }
        cancel.check()?;
        let ctx = context();
        cancel.check()?;
        // The exact named target, against the store as it is now — never
        // the CLI's default, never substituted.
        let named = TargetRef::named(&ctx, &op_target)?;
        // Core's own open, over an owned cleartext kubeconfig copy that
        // lives exactly as long as this access.
        let access = ClusterAccess::open(&ctx, &named, cancel)?;
        // The user's two explicit closed choices, typed on the wire and
        // REQUIRED — never a default. The target request is derived HERE
        // and nowhere else: `previous` is the cluster's own choice, an
        // explicit value is judged by the ONE shared classifier; the
        // workload the registration's own refs resolve.
        let request = RollbackRequest {
            to: match form.destination {
                AppRollbackDestination::Previous {} => None,
                AppRollbackDestination::Explicit { value } => Some(value),
            },
            workload: match form.scope {
                AppRollbackScope::Registration {} => None,
                AppRollbackScope::Workload { workload } => Some(workload),
            },
        };
        // The WI-1112 prepare, verbatim: the exact visible read at the
        // pinned apps visibility, the destination classified from the
        // cluster's OWN answers, every selected object held whole — and
        // the ready plan with the payload bound in Rust, never serialised.
        // A cancelled, denied or unreachable read is the read's own error.
        let prepared = access.app_rollback_prepare(&selected, request, cancel)?;
        let plan = match prepared {
            RollbackPrepared::Refused { why } => {
                return completed(AppRollbackPrepared::Refused { why });
            }
            RollbackPrepared::Ready { plan, .. } => *plan,
        };
        // Admission re-proven AFTER Core and BEFORE the plan is held: a
        // lock that retired the ticket, or a cancel that tripped, while the
        // prepare reads ran holds nothing — a late ready review cannot
        // outlive the world it was read in.
        if !reads.foreground_ticket_valid(stamp) {
            return Err(CoreError::Cancelled);
        }
        cancel.check()?;
        // Held between the SAME two admission re-checks the insertion sits
        // between: a retirement that lands inside the insert window makes
        // the just-held id discarded at once and this read cancelled.
        let view = hold_plan(
            &ops,
            &reads,
            stamp,
            cancel,
            plan,
            access,
            &between_insert_and_check,
        )?;
        completed(AppRollbackPrepared::Ready { plan: view })
    });
    shell
        .start_read(title, Some(listed), executor)
        .map_err(|e| e.to_ui())
}

/// The prepared answer as the operation's terminal state: a completed typed
/// answer the page words — both arms, including every refusal, are truths
/// about the preparation, and none of them is an error.
fn completed(prepared: AppRollbackPrepared) -> CoreResult<Outcome<serde_json::Value>> {
    Ok(Outcome::Completed {
        result: super::to_json(&prepared),
    })
}

#[cfg(all(test, unix))]
mod native_tests {
    use std::path::PathBuf;
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    use apprafter_core::{Context, Outcome};
    use apprafter_desktop_ipc::{OpEvent, OpId};
    use serde_json::{json, Value};

    use super::super::start_app_rollback_prepare;
    use super::{AppRollbackDestination, AppRollbackForm, AppRollbackScope, WindowHook};
    use crate::app::{Shell, ShellExtras};
    use crate::auth::FakeAuthenticator;
    use crate::env::ToolSearchPath;
    use crate::ops::{EventSink, SystemClock};
    use crate::settings::SettingsStore;

    /// How long a test waits for anything that must happen.
    const LONG: Duration = Duration::from_secs(20);

    /// The digest the pin branch pins to: exactly the classifier's own
    /// well-formed shape (`sha256:` + 64 lowercase hex).
    const DIGEST: &str = "sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

    /// The form every test starts from: the selected target `prod`, the row
    /// `web-prod`, the WHOLE registration, explicitly to revision `v1.2.2`.
    fn form() -> AppRollbackForm {
        AppRollbackForm {
            target: "prod".into(),
            registration: "web-prod".into(),
            scope: AppRollbackScope::Registration {},
            destination: AppRollbackDestination::Explicit {
                value: "v1.2.2".into(),
            },
        }
    }

    /// The form asking for the ONE workload `web`'s image pin, explicitly
    /// to the well-formed digest.
    fn pin_form() -> AppRollbackForm {
        AppRollbackForm {
            scope: AppRollbackScope::Workload {
                workload: "web".into(),
            },
            destination: AppRollbackDestination::Explicit {
                value: DIGEST.into(),
            },
            ..form()
        }
    }

    /// An event sink a test reads after the fact.
    #[derive(Default)]
    struct Recorder(Mutex<Vec<OpEvent>>);

    impl EventSink for Recorder {
        fn send(&self, event: &OpEvent) -> bool {
            self.0.lock().unwrap().push(event.clone());
            true
        }
        fn webview(&self) -> &str {
            "test"
        }
    }

    /// Bounded readiness — a wait that outlives `LONG` is the test's failure.
    fn await_bounded(what: &str, ready: impl Fn() -> bool) {
        let deadline = Instant::now() + LONG;
        while !ready() {
            assert!(Instant::now() < deadline, "{what} never happened");
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    /// The op's terminal event (Finished/Failed), via a subscription that
    /// replays the whole buffer and then follows it live.
    fn terminal(shell: &crate::app::Shell, id: OpId, sink: &Arc<Recorder>) -> OpEvent {
        let replay = shell.ops.subscribe(id, sink.clone()).unwrap().replay;
        sink.0.lock().unwrap().splice(0..0, replay);
        await_bounded("the operation ends", || {
            let events = sink.0.lock().unwrap();
            events
                .iter()
                .any(|e| matches!(e, OpEvent::Finished { .. } | OpEvent::Failed { .. }))
        });
        sink.0
            .lock()
            .unwrap()
            .iter()
            .find(|e| matches!(e, OpEvent::Finished { .. } | OpEvent::Failed { .. }))
            .unwrap()
            .clone()
    }

    /// The completed result of a terminal `Finished` event.
    fn result_of(event: OpEvent) -> Value {
        match event {
            OpEvent::Finished {
                outcome: Outcome::Completed { result },
            } => result,
            other => panic!("not a completed end: {other:?}"),
        }
    }

    /// The held plan's OpId, read off the ready answer (`plan.opId`, a bare
    /// number — the plan holds the NEXT id after the prepare read's own).
    /// No `Deserialize` on `PlanView` — the tests read the wire shape as
    /// JSON, the same thing the page reads.
    fn op_id_of(view: &Value) -> OpId {
        OpId(view["plan"]["opId"].as_u64().expect("plan opId"))
    }

    /// The visible managed registration the fixture cluster answers with:
    /// the exact row (`web-prod`), held whole, inside the fixed apps
    /// visibility, at Git revision `v1.2.3`, tracking TWO `apprafter.io`
    /// workloads (`web`, `jobs`) in `web-ns` — so the Git review names the
    /// current → desired revision and the workloads it is KNOWN to move.
    const WEB_PROD: &str = r#"{"apiVersion":"argoproj.io/v1alpha1","kind":"Application","metadata":{"name":"web-prod","namespace":"argocd","uid":"uid-web-prod","resourceVersion":"42","labels":{"apprafter.io/managed-by":"apprafter"}},"spec":{"project":"apps","source":{"targetRevision":"v1.2.3"},"destination":{"namespace":"web-ns"}},"status":{"resources":[{"group":"apprafter.io","kind":"Application","name":"web","namespace":"web-ns"},{"group":"apprafter.io","kind":"Application","name":"jobs","namespace":"web-ns"}]}}"#;

    /// The workload CR the managed-fields read answers — WITH its actual
    /// `metadata.managedFields` (a manager owning `f:status` only, neither
    /// pin annotation, so nothing is owned, foreign or Argo-shaped) and the
    /// image it records as running, whose repository the pin composes onto.
    const WEB_CR: &str = r#"{"apiVersion":"apprafter.io/v1alpha1","kind":"Application","metadata":{"name":"web","namespace":"web-ns","uid":"uid-web-cr","resourceVersion":"200","managedFields":[{"manager":"kube-controller-manager","operation":"Update","fieldsV1":{"f:status":{".":{},"f:image":{}}}}]},"status":{"image":{"resolved":"registry.example/app:1.2.3"}}}"#;

    /// The exact GET answers the registration and the workload CR; the
    /// conditional patch and the pin apply exit 0. A registration no arm
    /// answers by its exact name is the apiserver's own NotFound. No default
    /// arm: a script that adds its own arm is never swallowed by a catch-all
    /// exit.
    const READY: &str = r#"case "$*" in
      *get\ application.argoproj.io\ web-prod*) echo '{WEB_PROD}' ;;
      *get\ application.argoproj.io*)
        echo 'Error from server (NotFound): applications.argoproj.io "gone" not found' >&2
        exit 1 ;;
      *get\ application.apprafter.io*) echo '{WEB_CR}' ;;
      *patch\ application.argoproj.io*) exit 0 ;;
      *apply\ --server-side*) exit 0 ;;
    esac"#;

    /// An owned fixture: a temp store with the target `prod` provisioned and
    /// a kubeconfig cached in clear, an owned fake `kubectl` whose answers
    /// are `script`'s, and an unlocked shell whose tool search path is that
    /// bin dir. The script's `{run_log}` receives one line per kubectl
    /// invocation.
    struct Fixture {
        _root: cli_core::owner_only::TempDir,
        shell: Arc<Shell>,
        auth: Arc<FakeAuthenticator>,
        run_log: PathBuf,
    }

    impl Fixture {
        fn with_script(script: &str) -> Self {
            use std::os::unix::fs::PermissionsExt;

            let root = cli_core::owner_only::temp_dir("d6-app-rollback-").unwrap();
            let bin = root.path().join("bin");
            std::fs::create_dir(&bin).unwrap();
            let run_log = root.path().join("kubectl-runs.log");
            let kubectl = bin.join("kubectl");
            let body = script
                .replace("{WEB_PROD}", WEB_PROD)
                .replace("{WEB_CR}", WEB_CR);
            let body = format!(
                "#!/bin/sh\nprintf '%s\\n' \"$*\" >> '{run_log}'\n{body}\n",
                run_log = run_log.display()
            );
            std::fs::write(&kubectl, body).unwrap();
            std::fs::set_permissions(&kubectl, std::fs::Permissions::from_mode(0o700)).unwrap();

            let context = Context::for_desktop(root.path().join("store"), "http://127.0.0.1:9")
                .with_home_dir(Some(root.path().join("home")))
                .with_request_timeout(Duration::from_secs(60));
            cli_core::save_target(
                &context.store(),
                &cli_core::Target {
                    name: "prod".into(),
                    config: cli_core::TargetConfig {
                        provider: "hetzner-cloud".into(),
                        ..Default::default()
                    },
                    credentials: cli_core::TargetCredentials::default(),
                },
            )
            .unwrap();
            // The target's provisioned state, its kubeconfig cached IN CLEAR:
            // the files store opens it with no key, and the kube half answers
            // through the owned kubectl. Nothing here touches a host store or
            // a host credential.
            let state = root.path().join("store/state/prod/.apprafter");
            std::fs::create_dir_all(&state).unwrap();
            std::fs::write(
                state.join("state.json"),
                r#"{"hetzner_cloud":{"server_id":42,"server_name":"prod-node","kubeconfig_yaml":"apiVersion: v1\nkind: Config\nclusters:\n- name: c\n  cluster:\n    server: http://127.0.0.1:9\nusers:\n- name: u\n  user:\n    token: t\ncontexts:\n- name: c\n  context:\n    cluster: c\n    user: u\ncurrent-context: c\n"}}"#,
            )
            .unwrap();
            let settings = SettingsStore::load(root.path(), &SystemClock);
            settings
                .set(apprafter_desktop_ipc::Settings {
                    lock_on_start: false,
                    ..apprafter_desktop_ipc::Settings::default()
                })
                .unwrap();
            let auth = Arc::new(FakeAuthenticator::new());
            let shell = Shell::new_with(
                settings,
                auth.clone(),
                Arc::new(SystemClock),
                context,
                ToolSearchPath::known(bin.into_os_string(), apprafter_core::PathSource::Explicit),
                false,
                // The live-read fence's test seam (as the Restart fixture
                // uses): this owned sandbox store passes, so the foreground
                // admission opens without APPRAFTER_SANDBOX.
                ShellExtras {
                    live_read_permission: Some(Ok(())),
                    ..ShellExtras::default()
                },
                |_| {},
            );
            Fixture {
                _root: root,
                shell,
                auth,
                run_log,
            }
        }

        /// Every kubectl invocation so far, one line each.
        fn runs(&self) -> Vec<String> {
            std::fs::read_to_string(&self.run_log)
                .unwrap_or_default()
                .lines()
                .map(str::to_string)
                .collect()
        }

        /// How many kubectl calls were the ONE conditional patch.
        fn patches(&self) -> usize {
            self.runs()
                .iter()
                .filter(|line| line.contains("patch application.argoproj.io"))
                .count()
        }

        /// How many kubectl calls were server-side applies (the pin's, or
        /// any write this surface could make).
        fn applies(&self) -> usize {
            self.runs()
                .iter()
                .filter(|line| line.contains("apply --server-side"))
                .count()
        }
    }

    /// The ready Git answer, asserted to be the BOUNDED review of the
    /// selected rollback over the exact target — the wire shape the page
    /// reads, as JSON, with nothing private on it.
    fn prepared_view(fx: &Fixture, id: OpId, sink: &Arc<Recorder>) -> Value {
        let view = result_of(terminal(&fx.shell, id, sink));
        assert_eq!(view["prepare"], "ready", "{view}");
        let plan = &view["plan"];
        assert_eq!(plan["class"], "bounded", "{view}");
        assert_eq!(plan["target"], "prod", "{view}");
        // A bounded rollback asks NO destructive owner gesture.
        assert_eq!(plan["gesture"], "none", "{view}");
        assert!(plan["opId"].as_u64().unwrap() > 0, "{view}");
        assert!(plan["expiresAtMs"].as_u64().unwrap() > 0, "{view}");
        let body = serde_json::to_string(&view).unwrap();
        assert!(
            !body.contains("resourceVersion") && !body.contains("uid-web-prod"),
            "no held identity rides the answer: {body}"
        );
        view
    }

    /// Preparing the Git rollback over actual Core holds the BOUNDED review
    /// of the exact target's plan: the current → desired revision with the
    /// KNOWN affected workloads named on the review rows, and no write of
    /// any kind — the prepare is read-only end to end, an explicit Git
    /// revision never even reads a workload CR, and no owner gesture is
    /// asked (a bounded rollback has none) (AC 1).
    #[test]
    fn preparing_holds_the_bounded_git_review_over_the_exact_target() {
        let fx = Fixture::with_script(READY);
        let sink = Arc::new(Recorder::default());
        let id = start_app_rollback_prepare(&fx.shell, form()).unwrap();
        let view = prepared_view(&fx, id, &sink);
        // The held plan answers with its OWN id — the next one the manager
        // gave it, never the prepare read's id.
        assert!(op_id_of(&view).0 != id.0, "the plan holds its own id");
        assert_eq!(
            view["plan"]["title"],
            json!("Roll back application 'web-prod' to revision 'v1.2.2'"),
            "{view}"
        );
        // The review rows: the registration's current → desired revision
        // FIRST, then every workload KNOWN to move with it.
        let changes = view["plan"]["changes"].as_array().unwrap();
        assert_eq!(changes.len(), 3, "{view}");
        assert_eq!(changes[0]["kind"], json!("ArgoApplication"), "{view}");
        assert_eq!(changes[0]["object"], json!("web-prod"), "{view}");
        assert!(
            changes[0]["detail"]
                .as_str()
                .unwrap()
                .contains("Git revision v1.2.3 → v1.2.2"),
            "{view}"
        );
        assert_eq!(changes[1]["kind"], json!("Application"), "{view}");
        assert_eq!(changes[1]["object"], json!("web"), "{view}");
        assert_eq!(changes[2]["object"], json!("jobs"), "{view}");
        // Exactly the ONE read the explicit Git revision needs — the exact
        // visible GET of the selected row. No workload CR, no patch —
        // nothing wrote, nobody was asked.
        let runs = fx.runs();
        assert_eq!(runs.len(), 1, "{runs:?}");
        assert!(
            runs[0].contains("get application.argoproj.io web-prod -n argocd"),
            "{runs:?}"
        );
        assert_eq!(fx.patches(), 0, "{runs:?}");
        assert_eq!(fx.applies(), 0, "{runs:?}");
        assert!(fx.auth.asked().is_empty(), "a bounded prepare asks nobody");
    }

    /// Only the normal op_execute dispatches; ONE approved execution (no
    /// gesture: bounded) answers the typed Git receipt — the revision
    /// change REQUESTED, never claimed synced — and a second dispatch is
    /// `plan_not_found`, nothing further patched (AC 2, one shot).
    #[test]
    fn op_execute_confirms_once_and_answers_the_typed_git_receipt() {
        let fx = Fixture::with_script(READY);
        let sink = Arc::new(Recorder::default());
        let id = start_app_rollback_prepare(&fx.shell, form()).unwrap();
        let view = prepared_view(&fx, id, &sink);
        let op_id = op_id_of(&view);
        let run_sink = Arc::new(Recorder::default());
        fx.shell.execute(op_id, run_sink.clone()).unwrap();
        let result = result_of(terminal(&fx.shell, op_id, &run_sink));
        // The WI-1114 receipt, whole: the Git arm's ONE write, its fact the
        // apiserver's own acceptance — REQUESTED, under the ONE timestamp.
        // The receipt names the run's own scope (WI-1168): this target, and
        // the one fixed namespace the patch addresses.
        assert_eq!(result["rollback"], json!("git_revision"), "{result}");
        assert_eq!(result["application"], json!("web-prod"), "{result}");
        assert_eq!(result["target"], json!("prod"), "{result}");
        assert_eq!(result["namespace"], json!("argocd"), "{result}");
        assert_eq!(result["from"], json!("v1.2.3"), "{result}");
        assert_eq!(result["to"], json!("v1.2.2"), "{result}");
        assert_eq!(result["patch"], json!({ "patch": "requested" }), "{result}");
        assert!(result["at"].as_str().is_some(), "{result}");
        // NO owner gesture was asked: a bounded rollback confirms without one.
        assert!(fx.auth.asked().is_empty(), "a bounded confirm asks nobody");
        // The execute's own re-verification re-read the registration first;
        // the ONE write is exactly the conditional merge patch.
        let runs = fx.runs();
        assert_eq!(runs.len(), 3, "{runs:?}");
        assert_eq!(fx.patches(), 1, "{runs:?}");
        assert_eq!(fx.applies(), 0, "{runs:?}");
        let patch = runs
            .iter()
            .find(|line| line.contains("patch application.argoproj.io"))
            .unwrap();
        assert!(patch.contains("--type=merge --patch-file"), "{patch}");
        // One shot: the plan was spent; a second dispatch is refused, and
        // nothing further runs.
        let again = fx.shell.execute(op_id, Arc::new(Recorder::default()));
        assert!(
            matches!(&again,
                Err(crate::errors::DesktopError::PlanNotFound { op_id: again_id }) if again_id.0 == op_id.0),
            "{again:?}"
        );
        assert_eq!(fx.patches(), 1, "a second dispatch writes nothing");
    }

    /// The pin branch, over the same fixture facility: the ONE workload's
    /// managed-fields CR read answers ownership, the review shows the
    /// ACTUAL composed `repo@sha256:…` reference and the tag-following it
    /// loses, and the confirmed run answers the typed pin receipt — the
    /// pin PLACED under the ONE pin manager, never claimed moved (AC 2).
    #[test]
    fn the_pin_branch_reviews_the_composed_reference_and_answers_the_pin_receipt() {
        let fx = Fixture::with_script(READY);
        let sink = Arc::new(Recorder::default());
        let id = start_app_rollback_prepare(&fx.shell, pin_form()).unwrap();
        let view = prepared_view(&fx, id, &sink);
        // The pin review: ONE row, the workload's current image → the
        // composed reference, the persistent tag-following effect named.
        assert_eq!(
            view["plan"]["title"],
            json!("Roll back workload 'web' of application 'web-prod' to a pinned digest"),
            "{view}"
        );
        let changes = view["plan"]["changes"].as_array().unwrap();
        assert_eq!(changes.len(), 1, "{view}");
        assert_eq!(changes[0]["kind"], json!("Application"), "{view}");
        assert_eq!(changes[0]["object"], json!("web"), "{view}");
        let detail = changes[0]["detail"].as_str().unwrap();
        assert!(
            detail.contains("registry.example/app:1.2.3 → pinned registry.example/app@")
                && detail.contains(DIGEST),
            "{detail}"
        );
        assert!(
            detail.contains("stops following its tag until Unpin"),
            "{detail}"
        );
        // Exactly the TWO reads the pin review needs: the registration,
        // then the ONE managed-fields CR GET.
        let runs = fx.runs();
        assert_eq!(runs.len(), 2, "{runs:?}");
        assert!(
            runs[1].contains("get application.apprafter.io --show-managed-fields web -n web-ns"),
            "{runs:?}"
        );
        assert_eq!(fx.applies(), 0, "{runs:?}");
        // The confirmed run answers the pin receipt, whole.
        let op_id = op_id_of(&view);
        let run_sink = Arc::new(Recorder::default());
        fx.shell.execute(op_id, run_sink.clone()).unwrap();
        let result = result_of(terminal(&fx.shell, op_id, &run_sink));
        assert_eq!(result["rollback"], json!("image_pin"), "{result}");
        assert_eq!(result["application"], json!("web-prod"), "{result}");
        // The receipt names the run's own target (WI-1168).
        assert_eq!(result["target"], json!("prod"), "{result}");
        assert_eq!(result["workload"], json!("web"), "{result}");
        assert_eq!(result["namespace"], json!("web-ns"), "{result}");
        assert_eq!(
            result["current"],
            json!("registry.example/app:1.2.3"),
            "{result}"
        );
        assert_eq!(
            result["reference"],
            json!(format!("registry.example/app@{DIGEST}")),
            "{result}"
        );
        assert_eq!(result["pin"], json!({ "pin": "pinned" }), "{result}");
        assert!(result["at"].as_str().is_some(), "{result}");
        // The ONE write is the guarded pin apply under the ONE pin manager.
        let runs = fx.runs();
        assert_eq!(fx.applies(), 1, "{runs:?}");
        let apply = runs
            .iter()
            .find(|line| line.contains("apply --server-side"))
            .unwrap();
        assert!(
            apply.contains("--field-manager=apprafter-cli-pin"),
            "{apply}"
        );
        // One shot here too.
        let again = fx.shell.execute(op_id, Arc::new(Recorder::default()));
        assert!(matches!(
            again,
            Err(crate::errors::DesktopError::PlanNotFound { .. })
        ));
        assert_eq!(fx.applies(), 1, "a second dispatch writes nothing");
    }

    /// A lost patch reply is the honest typed receipt: dispatched, no
    /// definitive verdict, the run stops and reports `patch: unknown` —
    /// never claimed requested-or-failed, never retried (AC 2).
    #[test]
    fn a_lost_patch_reply_answers_the_honest_unknown_receipt() {
        let fx = Fixture::with_script(
            r#"case "$*" in
              *get\ application.argoproj.io\ web-prod*) echo '{WEB_PROD}' ;;
              *patch\ application.argoproj.io*)
                echo 'error: the connection was closed by the remote end' >&2
                exit 1 ;;
            esac"#,
        );
        let sink = Arc::new(Recorder::default());
        let id = start_app_rollback_prepare(&fx.shell, form()).unwrap();
        let view = prepared_view(&fx, id, &sink);
        let op_id = op_id_of(&view);
        let run_sink = Arc::new(Recorder::default());
        fx.shell.execute(op_id, run_sink.clone()).unwrap();
        let result = result_of(terminal(&fx.shell, op_id, &run_sink));
        assert_eq!(result["rollback"], json!("git_revision"), "{result}");
        assert_eq!(result["patch"], json!({ "patch": "unknown" }), "{result}");
        // Dispatched once, no retry, no second write.
        assert_eq!(fx.patches(), 1, "{runs:?}", runs = fx.runs());
    }

    /// A DEFINITIVE denied patch (WI-1168): the apiserver's own 403 Status
    /// reason is the refused receipt — the classified kind alone, beside
    /// the receipt's own scope (the target, Argo CD's namespace) — and the
    /// run never re-sends it.
    #[test]
    fn a_denied_patch_answers_the_refused_receipt_with_its_scope() {
        let fx = Fixture::with_script(
            r#"case "$*" in
              *get\ application.argoproj.io\ web-prod*) echo '{WEB_PROD}' ;;
              *patch\ application.argoproj.io*)
                echo 'Error from server (Forbidden): applications.argoproj.io "web-prod" is forbidden: User "u" cannot patch resource "applications" in API group "argoproj.io" in the namespace "argocd"' >&2
                exit 1 ;;
            esac"#,
        );
        let sink = Arc::new(Recorder::default());
        let id = start_app_rollback_prepare(&fx.shell, form()).unwrap();
        let view = prepared_view(&fx, id, &sink);
        let op_id = op_id_of(&view);
        let run_sink = Arc::new(Recorder::default());
        fx.shell.execute(op_id, run_sink.clone()).unwrap();
        let result = result_of(terminal(&fx.shell, op_id, &run_sink));
        assert_eq!(result["rollback"], json!("git_revision"), "{result}");
        assert_eq!(result["target"], json!("prod"), "{result}");
        assert_eq!(result["namespace"], json!("argocd"), "{result}");
        assert_eq!(
            result["patch"],
            json!({ "patch": "refused", "kind": "forbidden" }),
            "{result}"
        );
        // Dispatched once, no retry, no second write.
        assert_eq!(fx.patches(), 1, "{runs:?}", runs = fx.runs());
    }

    /// `op_discard` leaves nothing runnable: a dismissed plan's execute is
    /// `plan_not_found`, and no write ever ran (AC 1, without writes).
    #[test]
    fn discard_leaves_nothing_runnable() {
        let fx = Fixture::with_script(READY);
        // Dismissed: the sheet closed without confirming.
        let id = start_app_rollback_prepare(&fx.shell, form()).unwrap();
        let op_id = op_id_of(&prepared_view(&fx, id, &Arc::new(Recorder::default())));
        fx.shell.ops.discard(op_id);
        assert!(matches!(
            fx.shell.execute(op_id, Arc::new(Recorder::default())),
            Err(crate::errors::DesktopError::PlanNotFound { .. })
        ));
        // A registration nothing visible answers is the core's own typed
        // refusal — no lookalike is reviewed, no plan is held, and no write
        // is ever asked (AC 1).
        let mut ghost = form();
        ghost.registration = "gone-prod".into();
        let id = start_app_rollback_prepare(&fx.shell, ghost).unwrap();
        let result = result_of(terminal(&fx.shell, id, &Arc::new(Recorder::default())));
        assert_eq!(result["prepare"], "refused", "{result}");
        assert_eq!(result["why"]["why"], json!("missing"), "{result}");
        assert_eq!(result["why"]["selected"], json!("gone-prod"), "{result}");
        assert_eq!(fx.patches(), 0, "{runs:?}", runs = fx.runs());
        assert_eq!(fx.applies(), 0, "{runs:?}", runs = fx.runs());
    }

    /// A retirement that lands inside the insert window discards the
    /// just-held id at once: the prepare ends cancelled and no runnable plan
    /// outlives its world (the Restart pattern's window, this surface's
    /// own) (AC 1, retired ticket cannot execute).
    #[test]
    fn a_retirement_inside_the_insert_window_holds_nothing() {
        let fx = Fixture::with_script(READY);
        let sink = Arc::new(Recorder::default());
        let reads = Arc::clone(&fx.shell.reads);
        let hook: WindowHook = Arc::new(move || reads.close_foreground());
        let id = super::start_app_rollback_prepare_with(&fx.shell, form(), hook).unwrap();
        let event = terminal(&fx.shell, id, &sink);
        assert!(
            matches!(
                &event,
                OpEvent::Finished {
                    outcome: Outcome::Cancelled { .. }
                }
            ),
            "a plan held past its world is never answered: {event:?}"
        );
        // Held and discarded inside the window: only the exact GET ran, so
        // no write was ever possible.
        assert_eq!(fx.runs().len(), 1, "{runs:?}", runs = fx.runs());
        assert_eq!(fx.patches(), 0);
        assert_eq!(fx.applies(), 0);
    }
}
