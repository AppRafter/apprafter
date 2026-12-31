// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The application-restart prepare (D.6, WI-1106): the Restart
//! confirmation's reviewed roll HELD over the exact selected target and RUN
//! once — the native adapter over the shipped WI-1103/WI-1105 core doors,
//! with no second plan system and no page-side payload.
//!
//! The page names only the three user-facing choices ([`AppRestartForm`]):
//! the explicitly selected target, the selected row's exact `metadata.name`
//! and the REQUIRED every-vs-one workload choice. Everything that must not
//! drift is derived in Rust and in the core: the workload set from the
//! registration's OWN `status.resources[]` (never a view-supplied array),
//! the fixed apps visibility (pinned in the core's prepare), and every
//! selected object's held identity (uid, resourceVersion) — bound inside the
//! core plan's `#[serde(skip)]` payload that never crosses IPC. The wire
//! shows the bounded review ([`AppRestartPrepared::Ready`]'s [`PlanView`])
//! and the typed refusals, nothing else.
//!
//! Preparing is a READ the page follows (`op_subscribe`) and can dismiss
//! (`op_cancel`), over this operation's own foreground admission (the
//! app-add pattern): the ticket is captured synchronously at start, the
//! executor rechecks it before anything runs — and AGAIN after Core and
//! before the plan is held, so a lock (or a cancel) that retired the ticket
//! while the prepare reads ran holds nothing. Nothing writes on the way:
//! the prepare is the WI-1103 read-only review, its exact typed refusals
//! ([`NoRestartPlan`]) crossing verbatim as [`AppRestartPrepared::Refused`].
//!
//! Only the normal `op_execute`, given the held [`OpId`], can dispatch the
//! restart: the bounded plan sits in the existing operation manager (the one
//! plan system) and is consumed by ONE dispatch — a second is
//! `plan_not_found` — invalidated by dismiss, cancel, a lock or the quit
//! exactly like every plan. A bounded restart replaces pods and loses
//! nothing, so confirming it asks NO destructive owner gesture
//! (`PlanView::gesture` is `none`): there is deliberately no second
//! lifecycle and no owner password for it. The dispatch confirms no new
//! payload: its executor closure holds the [`ClusterAccess`] the prepare
//! opened (the wire never sees it) and hands the accepted WI-1105 execute
//! door the very plan the prepare returned — the door re-verifies the
//! reviewed restart freshly on THIS access's target, then writes the roll
//! and record applies per workload in the held order under the ONE
//! dedicated manager. Its typed answer crosses whole as the operation's
//! result: `Applied`, `Stopped` (the attempted receipts and the untouched
//! remainder — a requested roll beside a refused record, and every
//! not-attempted tail workload, stay visible as the partial change they
//! are) or `Refused`; a cancel that lands BEFORE any write is the operation
//! cancelled, provably writeless.

use std::sync::Arc;

use apprafter_core::apps::restart::prepare::{
    RestartPlanPayload, RestartPrepared, RestartWorkloadChoice,
};
use apprafter_core::cluster::ClusterAccess;
use apprafter_core::{CancellationToken, CoreError, CoreResult, Outcome, Plan, TargetRef, UiError};
pub use apprafter_desktop_ipc::{AppRestartForm, AppRestartPrepared, AppRestartScope};
use apprafter_desktop_ipc::{OpId, PlanView};

use crate::app::Shell;
use crate::ops::{Executor, OperationManager, PlanParts};
use crate::read_registry::Registry;

/// What confirming the held review says it does (`AuthPurpose::Confirm`'s
/// verb). A bounded restart asks no gesture today; the verb names the change
/// should that ever change, as `target add`'s "add" does.
const CONFIRM_VERB: &str = "restart";

/// The insert→re-check window's seam (the app-add pattern): what runs once
/// between the held plan's insertion and its admission re-check. Production
/// passes a no-op; the narrow deterministic coverage injects the admission
/// retirement into exactly that window.
pub(crate) type WindowHook = Arc<dyn Fn() + Send + Sync>;

/// Hold the ready bounded plan in the ONE operation manager: the review is
/// what the page sees; what runs once, exactly once, is the WI-1105 execute
/// door over the access the prepare opened — no new payload, no workload
/// array, no second operation system. The ORIGINAL admission is re-validated
/// around the insertion on both sides: a retirement that lands inside the
/// insert window makes the just-held id discarded at once, so the caller is
/// answered cancelled and no id that no longer exists is ever answered.
/// Dismissed, cancelled, locked and quit plans go the way every plan goes.
fn hold_plan(
    ops: &Arc<OperationManager>,
    reads: &Arc<Registry>,
    stamp: u64,
    cancel: &CancellationToken,
    plan: Plan<RestartPlanPayload>,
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
    // still exist. A bounded plan asks no gesture; the WI-1105 door
    // re-verifies the reviewed restart freshly and writes nothing it did not
    // re-review.
    let entry_reads = Arc::clone(reads);
    let exec: Executor = Box::new(move |_reporter, cancel| {
        if !entry_reads.foreground_ticket_valid(stamp) {
            return Err(CoreError::Cancelled);
        }
        let applied = access.app_restart_execute(plan, cancel)?;
        Ok(Outcome::Completed {
            result: super::to_json(&applied),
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

/// Prepare the Restart confirmation's reviewed roll on the named target
/// (D.6, WI-1106). Called from the SYNCHRONOUS command wrapper: the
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
/// WI-1103 read-only review, verbatim: the fixed apps visibility, the
/// workload set resolved against the registration's own refs only, every
/// selected object held whole, its exact typed refusals — no widening
/// argument exists on the wire to move any of it, and the every/one choice
/// is REQUIRED, never defaulted.
pub fn start_app_restart_prepare(shell: &Shell, form: AppRestartForm) -> Result<OpId, UiError> {
    start_app_restart_prepare_with(shell, form, Arc::new(|| {}))
}

/// [`start_app_restart_prepare`], the insert→re-check window's hook
/// injected — the narrow deterministic coverage fires the admission
/// retirement inside exactly that window; production passes the no-op.
fn start_app_restart_prepare_with(
    shell: &Shell,
    form: AppRestartForm,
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
    let title = format!("Restart application · {}", selected);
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
        // The user's explicit every-vs-one choice, typed on the wire and
        // REQUIRED — never a default. The workload set itself is the
        // core's own resolution against the registration's refs.
        let choice = match form.scope {
            AppRestartScope::Every {} => RestartWorkloadChoice::Every,
            AppRestartScope::One { workload } => RestartWorkloadChoice::One(workload),
        };
        // The WI-1103 prepare, verbatim: the exact visible read at the
        // pinned apps visibility, the workloads resolved against the
        // registration's OWN refs, every selected object held whole — and
        // the ready plan with the payload bound in Rust, never serialised.
        // A cancelled, denied or unreachable read is the read's own error.
        let prepared = access.app_restart_prepare(&selected, choice, cancel)?;
        let plan = match prepared {
            RestartPrepared::Refused { why } => {
                return completed(AppRestartPrepared::Refused { why });
            }
            RestartPrepared::Ready { plan, .. } => *plan,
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
        completed(AppRestartPrepared::Ready { plan: view })
    });
    shell
        .start_read(title, Some(listed), executor)
        .map_err(|e| e.to_ui())
}

/// The prepared answer as the operation's terminal state: a completed typed
/// answer the page words — both arms, including every refusal, are truths
/// about the preparation, and none of them is an error.
fn completed(prepared: AppRestartPrepared) -> CoreResult<Outcome<serde_json::Value>> {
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

    use super::super::start_app_restart_prepare;
    use super::{AppRestartForm, AppRestartScope, WindowHook};
    use crate::app::{Shell, ShellExtras};
    use crate::auth::FakeAuthenticator;
    use crate::env::ToolSearchPath;
    use crate::ops::{EventSink, SystemClock};
    use crate::settings::SettingsStore;

    /// How long a test waits for anything that must happen.
    const LONG: Duration = Duration::from_secs(20);

    /// The form every test starts from: the selected target `prod`, the row
    /// `web-prod`, exactly the one workload `web`.
    fn form() -> AppRestartForm {
        AppRestartForm {
            target: "prod".into(),
            registration: "web-prod".into(),
            scope: AppRestartScope::One {
                workload: "web".into(),
            },
        }
    }

    /// The form asking for EVERY workload the registration tracks.
    fn every_form() -> AppRestartForm {
        let mut form = form();
        form.scope = AppRestartScope::Every {};
        form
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
    /// visibility, tracking TWO `apprafter.io` workloads (`web`, `jobs`) in
    /// `web-ns` — so the every choice has a real bundle to resolve.
    const WEB_PROD: &str = r#"{"apiVersion":"argoproj.io/v1alpha1","kind":"Application","metadata":{"name":"web-prod","namespace":"argocd","uid":"uid-web-prod","resourceVersion":"42","labels":{"apprafter.io/managed-by":"apprafter"}},"spec":{"project":"apps","destination":{"namespace":"web-ns"}},"status":{"resources":[{"group":"apprafter.io","kind":"Application","name":"web","namespace":"web-ns"},{"group":"apprafter.io","kind":"Application","name":"jobs","namespace":"web-ns"}]}}"#;

    /// The rendered Deployments the two workloads' reads answer — REAL
    /// replica counts (3 and 1), held identities.
    const WEB_DEPLOYMENT: &str = r#"{"apiVersion":"apps/v1","kind":"Deployment","metadata":{"name":"web","namespace":"web-ns","uid":"uid-web-dep","resourceVersion":"100"},"spec":{"replicas":3}}"#;
    const JOBS_DEPLOYMENT: &str = r#"{"apiVersion":"apps/v1","kind":"Deployment","metadata":{"name":"jobs","namespace":"web-ns","uid":"uid-jobs-dep","resourceVersion":"101"},"spec":{"replicas":1}}"#;

    /// The workload CRs the two reads answer.
    const WEB_CR: &str = r#"{"apiVersion":"apprafter.io/v1alpha1","kind":"Application","metadata":{"name":"web","namespace":"web-ns","uid":"uid-web-cr","resourceVersion":"200"}}"#;
    const JOBS_CR: &str = r#"{"apiVersion":"apprafter.io/v1alpha1","kind":"Application","metadata":{"name":"jobs","namespace":"web-ns","uid":"uid-jobs-cr","resourceVersion":"201"}}"#;

    /// The exact GET answers the registration and both workloads' objects;
    /// the roll and record applies exit 0. No default arm: a script that
    /// adds its own arm is never swallowed by a catch-all exit.
    const READY: &str = r#"case "$*" in
      *get\ application.argoproj.io\ web-prod*) echo '{WEB_PROD}' ;;
      *get\ deployment\ web\ -n\ web-ns*) echo '{WEB_DEPLOYMENT}' ;;
      *get\ application.apprafter.io\ web\ -n\ web-ns*) echo '{WEB_CR}' ;;
      *get\ deployment\ jobs\ -n\ web-ns*) echo '{JOBS_DEPLOYMENT}' ;;
      *get\ application.apprafter.io\ jobs\ -n\ web-ns*) echo '{JOBS_CR}' ;;
      *apply\ --server-side*) exit 0 ;;
    esac"#;

    /// An owned fixture: a temp store with the target `prod` provisioned and
    /// a kubeconfig cached in clear, an owned fake `kubectl` whose answers
    /// are `script`'s, and an unlocked shell whose tool search path is that
    /// bin dir. The script's `{run_log}` receives one line per kubectl
    /// invocation; `{counter}` is a persistent counter file; `{extra}` is
    /// where a script may leave facts.
    struct Fixture {
        _root: cli_core::owner_only::TempDir,
        shell: Arc<Shell>,
        auth: Arc<FakeAuthenticator>,
        run_log: PathBuf,
        #[allow(dead_code)]
        counter: PathBuf,
        #[allow(dead_code)]
        extra: PathBuf,
    }

    impl Fixture {
        fn with_script(script: &str) -> Self {
            use std::os::unix::ffi::OsStrExt;

            let root = cli_core::owner_only::temp_dir("d6-app-restart-").unwrap();
            let bin = root.path().join("bin");
            std::fs::create_dir(&bin).unwrap();
            let hold = bin.join("hold");
            let hold_c = std::ffi::CString::new(hold.as_os_str().as_bytes()).unwrap();
            // SAFETY: live NUL-terminated path in this test's owned directory.
            assert_eq!(unsafe { libc::mkfifo(hold_c.as_ptr(), 0o600) }, 0);
            let run_log = root.path().join("kubectl-runs.log");
            let counter = root.path().join("get-count");
            let extra = root.path().join("kubectl-seen.txt");
            let kubectl = bin.join("kubectl");
            let body = script
                .replace("{run_log}", &run_log.display().to_string())
                .replace("{counter}", &counter.display().to_string())
                .replace("{extra}", &extra.display().to_string())
                .replace("{hold}", &hold.display().to_string())
                .replace("{WEB_PROD}", WEB_PROD)
                .replace("{WEB_DEPLOYMENT}", WEB_DEPLOYMENT)
                .replace("{JOBS_DEPLOYMENT}", JOBS_DEPLOYMENT)
                .replace("{WEB_CR}", WEB_CR)
                .replace("{JOBS_CR}", JOBS_CR);
            let body = format!(
                "#!/bin/sh\nprintf '%s\\n' \"$*\" >> '{run_log}'\n{body}\n",
                run_log = run_log.display()
            );
            cli_core::fsutil::testing::executable_with(&kubectl, body.as_bytes());
            // The scripts use only `cat`; link the few utilities beside the
            // fake kubectl so a script's utilities resolve from THIS test
            // process's own PATH.
            // Resolve the utilities without reading process env via AllowListEnv (core_guard G3).
            for name in ["sleep", "cat"] {
                if let Ok(out) = std::process::Command::new("/bin/sh")
                    .args(["-c", r#"command -v "$1""#, "sh", name])
                    .output()
                {
                    let resolved = String::from_utf8_lossy(&out.stdout).trim().to_string();
                    let found = std::path::Path::new(&resolved);
                    if !resolved.is_empty() && found.is_file() {
                        let _ = std::os::unix::fs::symlink(found, bin.join(name));
                    }
                }
            }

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
                // The live-read fence's test seam (as the app-add fixture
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
                counter,
                extra,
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

        /// Wait until the fixture's kubectl has run at least `n` times.
        fn await_runs(&self, n: usize) {
            await_bounded("kubectl runs", || self.runs().len() >= n);
        }

        /// Whether any kubectl call carried `needle` in its argv.
        #[allow(dead_code)]
        fn ran(&self, needle: &str) -> bool {
            self.runs().iter().any(|line| line.contains(needle))
        }

        /// How many kubectl calls were server-side applies (the only writes
        /// this surface can make).
        fn applies(&self) -> usize {
            self.runs()
                .iter()
                .filter(|line| line.contains("apply --server-side"))
                .count()
        }
    }

    /// The ready answer, asserted to be the BOUNDED review of the selected
    /// restart over the exact target — the wire shape the page reads, as
    /// JSON, with nothing private on it. `workloads` is how many workloads
    /// the form's choice resolved (1 for the one choice, 2 for every).
    fn prepared_view(fx: &Fixture, id: OpId, sink: &Arc<Recorder>, workloads: usize) -> Value {
        let view = result_of(terminal(&fx.shell, id, sink));
        assert_eq!(view["prepare"], "ready", "{view}");
        let plan = &view["plan"];
        assert_eq!(plan["class"], "bounded", "{view}");
        let expected_title = if workloads == 1 {
            "Restart application 'web-prod'".to_string()
        } else {
            format!("Restart application 'web-prod' ({workloads} workloads)")
        };
        assert_eq!(plan["title"], expected_title, "{view}");
        assert_eq!(plan["target"], "prod", "{view}");
        // A bounded restart asks NO destructive owner gesture.
        assert_eq!(plan["gesture"], "none", "{view}");
        assert!(plan["opId"].as_u64().unwrap() > 0, "{view}");
        assert!(plan["expiresAtMs"].as_u64().unwrap() > 0, "{view}");
        // The review's rows: one roll row and one record row per workload,
        // with the REAL replica counts visible at confirmation — and NO
        // identity fact anywhere on the answer.
        let changes = plan["changes"].as_array().unwrap();
        assert_eq!(changes.len(), workloads * 2, "{view}");
        assert_eq!(changes[0]["kind"], json!("Deployment"), "{view}");
        assert_eq!(changes[0]["object"], json!("web"), "{view}");
        assert!(
            changes[0]["detail"]
                .as_str()
                .unwrap()
                .contains("3 desired replica"),
            "{view}"
        );
        assert_eq!(changes[1]["kind"], json!("Application"), "{view}");
        let body = serde_json::to_string(&view).unwrap();
        assert!(
            !body.contains("resourceVersion") && !body.contains("uid-web-prod"),
            "no held identity rides the answer: {body}"
        );
        view
    }

    /// Preparing over actual Core holds the BOUNDED review of the exact
    /// target's plan: the typed ready answer and no write of any kind — the
    /// prepare is read-only end to end, and no owner gesture is asked (a
    /// bounded restart has none) (AC 1).
    #[test]
    fn preparing_holds_the_bounded_review_over_the_exact_target() {
        let fx = Fixture::with_script(READY);
        let sink = Arc::new(Recorder::default());
        let id = start_app_restart_prepare(&fx.shell, form()).unwrap();
        let view = prepared_view(&fx, id, &sink, 1);
        // The held plan answers with its OWN id — the next one the manager
        // gave it, never the prepare read's id.
        assert!(op_id_of(&view).0 != id.0, "the plan holds its own id");
        // Exactly the three reads the choice names: the exact visible GET of
        // the selected row, then the workload's Deployment and CR. No
        // bundle list, no apply — nothing wrote, nobody was asked.
        let runs = fx.runs();
        assert_eq!(runs.len(), 3, "{runs:?}");
        assert!(
            runs[0].contains("get application.argoproj.io web-prod -n argocd"),
            "{runs:?}"
        );
        assert!(runs[1].contains("get deployment web -n web-ns"), "{runs:?}");
        assert!(
            runs[2].contains("get application.apprafter.io web -n web-ns"),
            "{runs:?}"
        );
        assert_eq!(fx.applies(), 0, "{runs:?}");
        assert!(fx.auth.asked().is_empty(), "a bounded prepare asks nobody");
    }

    /// Only the normal op_execute dispatches; ONE approved execution (no
    /// gesture: bounded) answers the typed per-workload receipt, the writes
    /// are the TWO server-side applies under the ONE dedicated restart
    /// manager, and a second dispatch is `plan_not_found` (AC 1/2, one
    /// shot).
    #[test]
    fn op_execute_confirms_once_and_answers_the_typed_receipt() {
        let fx = Fixture::with_script(READY);
        let sink = Arc::new(Recorder::default());
        let id = start_app_restart_prepare(&fx.shell, form()).unwrap();
        let view = prepared_view(&fx, id, &sink, 1);
        let op_id = op_id_of(&view);
        let run_sink = Arc::new(Recorder::default());
        fx.shell.execute(op_id, run_sink.clone()).unwrap();
        let result = result_of(terminal(&fx.shell, op_id, &run_sink));
        // The WI-1105 receipt, whole: every held workload reached its
        // definitive facts — the roll REQUESTED (never "pods replaced"), the
        // record recorded — under the ONE timestamp of this run.
        assert_eq!(result["restarted"], "applied", "{result}");
        let receipts = result["receipts"].as_array().unwrap();
        assert_eq!(receipts.len(), 1, "{result}");
        assert_eq!(receipts[0]["workload"], json!("web"), "{result}");
        assert_eq!(receipts[0]["namespace"], json!("web-ns"), "{result}");
        assert_eq!(
            receipts[0]["roll"],
            json!({ "roll": "requested" }),
            "{result}"
        );
        assert_eq!(
            receipts[0]["record"],
            json!({ "record": "recorded" }),
            "{result}"
        );
        assert!(result["at"].as_str().is_some(), "{result}");
        // NO owner gesture was asked: a bounded restart confirms without one.
        assert!(fx.auth.asked().is_empty(), "a bounded confirm asks nobody");
        // The execute's own re-verification re-read the registration and the
        // workload first; the writes are exactly the two applies, both under
        // the ONE dedicated restart manager.
        let runs = fx.runs();
        let applies: Vec<&String> = runs
            .iter()
            .filter(|line| line.contains("apply --server-side"))
            .collect();
        assert_eq!(applies.len(), 2, "{runs:?}");
        for apply in &applies {
            assert!(
                apply.contains("--field-manager=apprafter-cli-restart"),
                "{apply}"
            );
        }
        // One shot: the plan was spent; a second dispatch is refused, and
        // nothing further runs.
        let again = fx.shell.execute(op_id, Arc::new(Recorder::default()));
        assert!(
            matches!(&again,
                Err(crate::errors::DesktopError::PlanNotFound { op_id: again_id }) if again_id.0 == op_id.0),
            "{again:?}"
        );
        assert_eq!(fx.applies(), 2, "a second dispatch writes nothing");
    }

    /// A requested roll beside a refused record returns the ACTUAL typed
    /// partial result (AC 2): the first workload's roll apply is accepted,
    /// its record apply is refused by the apiserver, the run stops there —
    /// the receipt stays visible as the partial change it is, and the second
    /// workload is the not-attempted tail, never attempted, never claimed.
    #[test]
    fn a_requested_roll_beside_a_refused_record_returns_the_typed_partial_result() {
        // The exact GET answers as READY; the FIRST apply (web's roll) is
        // accepted and every later apply is refused with the apiserver's own
        // reason on stderr (its 403 verdict), so web's record refuses and the
        // run stops.
        let script = r#"case "$*" in
  *get\ application.argoproj.io\ web-prod*) echo '{WEB_PROD}' ;;
  *get\ deployment\ web\ -n\ web-ns*) echo '{WEB_DEPLOYMENT}' ;;
  *get\ application.apprafter.io\ web\ -n\ web-ns*) echo '{WEB_CR}' ;;
  *get\ deployment\ jobs\ -n\ web-ns*) echo '{JOBS_DEPLOYMENT}' ;;
  *get\ application.apprafter.io\ jobs\ -n\ web-ns*) echo '{JOBS_CR}' ;;
  *apply\ --server-side*)
    n=$(cat '{counter}' 2>/dev/null || echo 0)
    n=$((n+1))
    echo "$n" > '{counter}'
    if [ "$n" = "1" ]; then exit 0; fi
    echo 'Error from server (Forbidden): applications.apprafter.io "web" is forbidden' >&2
    exit 1 ;;
esac"#;
        let fx = Fixture::with_script(script);
        let sink = Arc::new(Recorder::default());
        let id = start_app_restart_prepare(&fx.shell, every_form()).unwrap();
        let view = prepared_view(&fx, id, &sink, 2);
        let op_id = op_id_of(&view);
        let run_sink = Arc::new(Recorder::default());
        fx.shell.execute(op_id, run_sink.clone()).unwrap();
        let result = result_of(terminal(&fx.shell, op_id, &run_sink));
        // The run STOPPED: the receipts carry the attempted workload in
        // held order — its roll REQUESTED, its record REFUSED — and the
        // untouched remainder is named, never attempted.
        assert_eq!(result["restarted"], "stopped", "{result}");
        let receipts = result["receipts"].as_array().unwrap();
        assert_eq!(receipts.len(), 1, "{result}");
        assert_eq!(receipts[0]["workload"], json!("web"), "{result}");
        assert_eq!(receipts[0]["namespace"], json!("web-ns"), "{result}");
        // The receipt names the run's own target (WI-1168).
        assert_eq!(receipts[0]["target"], json!("prod"), "{result}");
        assert_eq!(
            receipts[0]["roll"],
            json!({ "roll": "requested" }),
            "{result}"
        );
        assert_eq!(
            receipts[0]["record"],
            json!({ "record": "refused", "kind": "forbidden" }),
            "{result}"
        );
        assert_eq!(
            result["notAttempted"],
            json!(["jobs"]),
            "the tail is named, never attempted: {result}"
        );
        // Exactly the two applies ran (the roll accepted, the record
        // refused); jobs's writes were never dispatched.
        assert_eq!(fx.applies(), 2, "{runs:?}", runs = fx.runs());
    }

    /// `op_discard` and cancel leave nothing runnable: a discarded or
    /// cancelled plan's execute is `plan_not_found`, and no apply ever ran
    /// (AC 2, without writes).
    #[test]
    fn discard_and_cancel_leave_nothing_runnable() {
        let fx = Fixture::with_script(READY);
        // Dismissed: the sheet closed without confirming.
        let id = start_app_restart_prepare(&fx.shell, form()).unwrap();
        let op_id = op_id_of(&prepared_view(&fx, id, &Arc::new(Recorder::default()), 1));
        fx.shell.ops.discard(op_id);
        assert!(matches!(
            fx.shell.execute(op_id, Arc::new(Recorder::default())),
            Err(crate::errors::DesktopError::PlanNotFound { .. })
        ));
        // Cancelled: the owner said no.
        let id = start_app_restart_prepare(&fx.shell, form()).unwrap();
        let op_id = op_id_of(&prepared_view(&fx, id, &Arc::new(Recorder::default()), 1));
        fx.shell.ops.cancel(op_id).unwrap();
        assert!(matches!(
            fx.shell.execute(op_id, Arc::new(Recorder::default())),
            Err(crate::errors::DesktopError::PlanNotFound { .. })
        ));
        assert_eq!(fx.applies(), 0, "{runs:?}", runs = fx.runs());
    }

    /// A lock while the prepare reads run ends the read cancelled and holds
    /// no plan: a late ready review cannot outlive the lock (AC 2, without
    /// writes).
    #[test]
    fn a_lock_while_preparing_holds_no_plan() {
        let fx = Fixture::with_script(
            r#"case "$*" in
              *get\ application.argoproj.io*) read _ < '{hold}' ;;
              *apply\ --server-side*) exit 0 ;;
            esac"#,
        );
        let sink = Arc::new(Recorder::default());
        let id = start_app_restart_prepare(&fx.shell, form()).unwrap();
        fx.await_runs(1);
        fx.shell.lock_now();
        let event = terminal(&fx.shell, id, &sink);
        assert!(
            matches!(
                &event,
                OpEvent::Finished {
                    outcome: Outcome::Cancelled { .. }
                }
            ),
            "{event:?}"
        );
        assert_eq!(fx.applies(), 0, "{runs:?}", runs = fx.runs());
    }

    /// A retirement that lands inside the insert window discards the
    /// just-held id at once: the prepare ends cancelled and no runnable plan
    /// outlives its world (the app-add pattern's window, this surface's
    /// own).
    #[test]
    fn a_retirement_inside_the_insert_window_holds_nothing() {
        let fx = Fixture::with_script(READY);
        let sink = Arc::new(Recorder::default());
        let reads = Arc::clone(&fx.shell.reads);
        let hook: WindowHook = Arc::new(move || reads.close_foreground());
        let id = super::start_app_restart_prepare_with(&fx.shell, form(), hook).unwrap();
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
        // Held and discarded inside the window: only the exact GETs ran, so
        // no write was ever possible.
        assert_eq!(fx.runs().len(), 3, "{runs:?}", runs = fx.runs());
        assert_eq!(fx.applies(), 0);
    }

    /// A registration nothing visible answers is the core's own typed
    /// refusal — no lookalike is reviewed, no plan is held, and no write is
    /// ever asked (AC 1).
    #[test]
    fn a_missing_registration_answers_the_typed_refusal_and_holds_nothing() {
        let fx = Fixture::with_script(
            r#"case "$*" in
              *get\ application.argoproj.io*)
                echo "Error from server (NotFound): applications.argoproj.io \"web-prod\" not found" >&2
                exit 1 ;;
              *apply\ --server-side*) exit 0 ;;
            esac"#,
        );
        let sink = Arc::new(Recorder::default());
        let id = start_app_restart_prepare(&fx.shell, form()).unwrap();
        let result = result_of(terminal(&fx.shell, id, &sink));
        assert_eq!(result["prepare"], "refused", "{result}");
        assert_eq!(result["why"]["why"], "missing", "{result}");
        assert_eq!(result["why"]["selected"], "web-prod", "{result}");
        assert_eq!(fx.runs().len(), 1, "{runs:?}", runs = fx.runs());
        assert_eq!(fx.applies(), 0, "{runs:?}", runs = fx.runs());
    }

    /// The two-target native command check: the store holds TWO targets and
    /// the command acts on EXACTLY the named one — `prod` reviews ready over
    /// its own cluster, `lab` (saved but never provisioned) fails with ITS
    /// OWN no-cluster verdict naming `lab`, and no read or write ever
    /// substitutes the other target (AC 1, `TargetRef::named` only).
    #[test]
    fn the_named_target_is_the_only_target_the_command_acts_on() {
        let fx = Fixture::with_script(READY);
        // A SECOND saved target with no provisioned cluster behind it.
        cli_core::save_target(
            &fx.shell.context.store(),
            &cli_core::Target {
                name: "lab".into(),
                config: cli_core::TargetConfig {
                    provider: "hetzner-cloud".into(),
                    ..Default::default()
                },
                credentials: cli_core::TargetCredentials::default(),
            },
        )
        .unwrap();
        // The named target `prod` reviews ready over its own cluster.
        let sink = Arc::new(Recorder::default());
        let id = start_app_restart_prepare(&fx.shell, form()).unwrap();
        prepared_view(&fx, id, &sink, 1);
        // The same form against `lab` is refused by LAB's own verdict —
        // never prod's reads, never a substitution.
        let mut lab = form();
        lab.target = "lab".into();
        let sink = Arc::new(Recorder::default());
        let id = start_app_restart_prepare(&fx.shell, lab).unwrap();
        match terminal(&fx.shell, id, &sink) {
            OpEvent::Failed { error } => {
                assert_eq!(
                    error.code.as_deref(),
                    Some("apprafter::cluster::no_cluster"),
                    "{error:?}"
                );
                assert_eq!(error.fields["target"], json!("lab"), "{error:?}");
                assert_eq!(error.fields["why"], json!("not_provisioned"), "{error:?}");
            }
            other => panic!("lab answered something other than its own verdict: {other:?}"),
        }
        // Nothing about lab's ask touched a cluster, and prod's held plan is
        // untouched: the reads are still exactly prod's three.
        assert_eq!(fx.runs().len(), 3, "{runs:?}", runs = fx.runs());
        assert_eq!(fx.applies(), 0);
    }
}
