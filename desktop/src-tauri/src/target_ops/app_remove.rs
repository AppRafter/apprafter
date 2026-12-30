// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The application-remove prepare (D.6, WI-1099): the Remove confirmation's
//! reviewed removal HELD over the exact selected target and RUN once — the
//! native adapter over the shipped WI-1097 core, with no second plan system
//! and no page-side payload.
//!
//! The page names only the four user-facing choices ([`AppRemoveForm`]): the
//! explicitly selected target, the selected row's exact `metadata.name`, the
//! single-vs-group choice and the retention choice. Everything that must not
//! drift is derived in Rust and in the core: the logical group from the ROW's
//! actual `apprafter.io/application` label (never from a view-supplied
//! string), the fixed apps visibility (pinned in the core's prepare), and
//! every member's held identity (name, UID, resourceVersion, finalizers) —
//! bound inside the core plan's `#[serde(skip)]` payload that never crosses
//! IPC. The wire shows the destructive review ([`AppRemovePrepared::Ready`]'s
//! [`PlanView`]) and the typed refusals, nothing else.
//!
//! Preparing is a READ the page follows (`op_subscribe`) and can dismiss
//! (`op_cancel`), over this operation's own foreground admission (the
//! app-add pattern): the ticket is captured synchronously at start, the
//! executor rechecks it before anything runs — and AGAIN after Core and
//! before the plan is held, so a lock (or a cancel) that retired the ticket
//! while the prepare reads ran holds nothing. Nothing writes on the way: the
//! prepare is the WI-1096 read-only review, its exact typed refusals
//! ([`NoRemovePlan`]) crossing verbatim as [`AppRemovePrepared::Refused`].
//!
//! Only the normal `op_execute`, given the held [`OpId`], can dispatch the
//! removal: the destructive plan sits in the existing operation manager (the
//! one plan system) with the OS/store gesture asked inside `op_execute`
//! (D.4a T76) — a declined or cancelled gesture confirms nothing and keeps
//! the plan for another try, `op_discard`/cancel/lock/quit leave nothing
//! runnable, and a second dispatch is `plan_not_found` (one shot). The
//! dispatch confirms no new payload: its executor closure holds the
//! [`ClusterAccess`] the prepare opened (the wire never sees it) and hands
//! the accepted WI-1097 execute door the very plan the prepare returned —
//! the door re-verifies the reviewed set freshly, then writes conditionally
//! in the held order, stopping at the first member without a definitive
//! answer. Its typed answer crosses whole as the operation's result:
//! `Applied`, `Stopped` (the attempted receipts and the untouched remainder
//! — a cancel that lands after an acknowledged write stays visible as the
//! partial change it is) or `Refused`; a cancel that lands BEFORE any write
//! is the operation cancelled, provably writeless.

use std::sync::Arc;

use apprafter_core::apps::remove::prepare::{RemovePlanPayload, RemovePrepared, RemoveScopeChoice};
use apprafter_core::cluster::ClusterAccess;
use apprafter_core::{CancellationToken, CoreError, CoreResult, Outcome, Plan, TargetRef, UiError};
pub use apprafter_desktop_ipc::{AppRemoveForm, AppRemovePrepared, AppRemoveScope};
use apprafter_desktop_ipc::{OpId, PlanView};

use crate::app::Shell;
use crate::ops::{Executor, OperationManager, PlanParts};
use crate::read_registry::Registry;

/// What confirming the held review says it does (`AuthPurpose::Confirm`'s
/// verb). The destructive review asks the gesture in `op_execute`; the verb
/// names the change there, as `target remove`'s "remove" does.
const CONFIRM_VERB: &str = "remove";

/// The insert→re-check window's seam (the app-add pattern): what runs once
/// between the held plan's insertion and its admission re-check. Production
/// passes a no-op; the narrow deterministic coverage injects the admission
/// retirement into exactly that window.
pub(crate) type WindowHook = Arc<dyn Fn() + Send + Sync>;

/// Hold the ready destructive plan in the ONE operation manager: the review
/// is what the page sees; what runs once, exactly once, is the WI-1097
/// execute door over the access the prepare opened — no new payload, no
/// identity, no second operation system. The ORIGINAL admission is
/// re-validated around the insertion on both sides: a retirement that lands
/// inside the insert window makes the just-held id discarded at once, so the
/// caller is answered cancelled and no id that no longer exists is ever
/// answered. Dismissed, cancelled, locked and quit plans go the way every
/// plan goes.
#[allow(clippy::too_many_arguments)]
fn hold_plan(
    ops: &Arc<OperationManager>,
    reads: &Arc<Registry>,
    stamp: u64,
    cancel: &CancellationToken,
    plan: Plan<RemovePlanPayload>,
    access: ClusterAccess,
    secret: Option<Arc<dyn crate::ops::SecretGesture>>,
    between_insert_and_check: &WindowHook,
) -> CoreResult<PlanView> {
    let parts = PlanParts {
        target: Some(plan.payload.target.name().to_owned()),
        changes: plan.changes.clone(),
        ..PlanParts::new(plan.class, plan.title.clone(), CONFIRM_VERB)
    };
    // The held execution re-proves the ORIGINAL admission at its own entry:
    // a stale id cannot be dispatched after lock→unlock however it came to
    // still exist. The gesture itself is the manager's, asked before the
    // executor runs; the WI-1097 door re-verifies the reviewed set freshly
    // and writes nothing it did not re-review.
    let entry_reads = Arc::clone(reads);
    let exec: Executor = Box::new(move |_reporter, cancel| {
        if !entry_reads.foreground_ticket_valid(stamp) {
            return Err(CoreError::Cancelled);
        }
        let applied = access.app_remove_execute(plan, cancel)?;
        Ok(Outcome::Completed {
            result: super::to_json(&applied),
        })
    });
    let view = ops.register_plan_with(parts, exec, secret);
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

/// Prepare the Remove confirmation's reviewed removal on the named target
/// (D.6, WI-1099). Called from the SYNCHRONOUS command wrapper: the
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
/// WI-1096 read-only review, verbatim: the fixed apps visibility, the group
/// derived from the row's actual label, every member held whole, its exact
/// typed refusals — no widening argument exists on the wire to move any of
/// it.
pub fn start_app_remove_prepare(shell: &Shell, form: AppRemoveForm) -> Result<OpId, UiError> {
    start_app_remove_prepare_with(shell, form, Arc::new(|| {}))
}

/// [`start_app_remove_prepare`], the insert→re-check window's hook injected —
/// the narrow deterministic coverage fires the admission retirement inside
/// exactly that window; production passes the no-op.
fn start_app_remove_prepare_with(
    shell: &Shell,
    form: AppRemoveForm,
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
    let secret = shell.destructive_secret_gesture();
    let context = shell.tool_context_later();
    let op_target = form.target.trim().to_string();
    let selected = form.registration.trim().to_string();
    let listed = op_target.clone();
    let title = format!("Remove application · {}", selected);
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
        // The user's two explicit choices, typed on the wire; the group's
        // identity is the core's own derivation from the ROW, never a
        // view-supplied label.
        let choice = match form.scope {
            AppRemoveScope::ThisRegistration => RemoveScopeChoice::ThisRegistration,
            AppRemoveScope::LogicalGroup => RemoveScopeChoice::LogicalGroup,
        };
        // The WI-1096 prepare, verbatim: the exact visible read at the
        // pinned apps visibility, the scope resolved against the ACTUAL
        // objects, every member held whole — and the ready plan with the
        // payload bound in Rust, never serialised. A cancelled, denied or
        // unreachable read is the read's own error.
        let prepared = access.app_remove_prepare(&selected, choice, form.keep_data, cancel)?;
        let plan = match prepared {
            RemovePrepared::Refused { why } => {
                return completed(AppRemovePrepared::Refused { why });
            }
            RemovePrepared::Ready { plan } => plan,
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
            secret,
            &between_insert_and_check,
        )?;
        completed(AppRemovePrepared::Ready { plan: view })
    });
    shell
        .start_read(title, Some(listed), executor)
        .map_err(|e| e.to_ui())
}

/// The prepared answer as the operation's terminal state: a completed typed
/// answer the page words — both arms, including every refusal, are truths
/// about the preparation, and none of them is an error.
fn completed(prepared: AppRemovePrepared) -> CoreResult<Outcome<serde_json::Value>> {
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
    use apprafter_desktop_ipc::{AuthOutcome, CancelledBy, OpEvent, OpId};
    use serde_json::{json, Value};

    use super::super::start_app_remove_prepare;
    use super::{AppRemoveForm, AppRemoveScope, WindowHook};
    use crate::app::{Shell, ShellExtras};
    use crate::auth::FakeAuthenticator;
    use crate::env::ToolSearchPath;
    use crate::ops::{EventSink, SystemClock};
    use crate::settings::SettingsStore;

    /// How long a test waits for anything that must happen.
    const LONG: Duration = Duration::from_secs(20);

    /// The form every test starts from: the selected target `prod`, the row
    /// `web-prod`, only that row, the plain (cascading) remove.
    fn form() -> AppRemoveForm {
        AppRemoveForm {
            target: "prod".into(),
            registration: "web-prod".into(),
            scope: AppRemoveScope::ThisRegistration,
            keep_data: false,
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
    /// the exact row (`web-prod`), held whole, carrying the logical label
    /// `web` inside the fixed apps visibility.
    const WEB_PROD: &str = r#"{"metadata":{"name":"web-prod","namespace":"argocd","uid":"uid-web-prod","resourceVersion":"42","labels":{"apprafter.io/managed-by":"apprafter","apprafter.io/application":"web"},"finalizers":["resources-finalizer.argocd.argoproj.io"]},"spec":{"project":"apps","destination":{"namespace":"web-prod-ns"}},"status":{"resources":[{"group":"apps","kind":"Deployment","name":"web","namespace":"web-prod-ns"}]}}"#;

    /// The exact GET answers the managed registration; the conditional
    /// delete (and the keep-data patch, when one is ever asked) exit 0. No
    /// default arm: a script that adds its own arm is never swallowed by a
    /// catch-all exit.
    const READY: &str = r#"case "$*" in
      *get\ application.argoproj.io\ web-prod*) echo '{WEB_PROD}' ;;
      *patch*) exit 0 ;;
      *delete\ --raw*) exit 0 ;;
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

            let root = cli_core::owner_only::temp_dir("d6-app-remove-").unwrap();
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
                .replace("{WEB_PROD}", WEB_PROD);
            let body = format!(
                "#!/bin/sh\nprintf '%s\\n' \"$*\" >> '{run_log}'\n{body}\n",
                run_log = run_log.display()
            );
            cli_core::fsutil::testing::executable_with(&kubectl, body.as_bytes());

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
        fn ran(&self, needle: &str) -> bool {
            self.runs().iter().any(|line| line.contains(needle))
        }
    }

    /// The ready answer, asserted to be the DESTRUCTIVE review of the
    /// selected row over the exact target — the wire shape the page reads,
    /// as JSON, with nothing private on it.
    fn prepared_view(fx: &Fixture, id: OpId, sink: &Arc<Recorder>) -> Value {
        let view = result_of(terminal(&fx.shell, id, sink));
        assert_eq!(view["prepare"], "ready", "{view}");
        let plan = &view["plan"];
        assert_eq!(plan["class"], "destructive", "{view}");
        assert_eq!(
            plan["title"], "Remove Argo CD Application 'web-prod'",
            "{view}"
        );
        assert_eq!(plan["target"], "prod", "{view}");
        assert_eq!(plan["gesture"], "os", "{view}");
        assert!(plan["opId"].as_u64().unwrap() > 0, "{view}");
        assert!(plan["expiresAtMs"].as_u64().unwrap() > 0, "{view}");
        // The review's rows: the registration's own Delete row, one
        // DataAtRisk row after it (a cascade review), the cleanup
        // consequence last — and NO identity fact anywhere on the answer.
        let changes = plan["changes"].as_array().unwrap();
        assert_eq!(changes.len(), 3, "{view}");
        assert_eq!(changes[0]["kind"], json!("ArgoApplication"), "{view}");
        assert_eq!(changes[0]["object"], json!("web-prod"), "{view}");
        assert_eq!(changes[0]["action"], json!("delete"), "{view}");
        assert_eq!(changes[1]["kind"], json!("DataAtRisk"), "{view}");
        assert_eq!(changes[2]["kind"], json!("SyncedResources"), "{view}");
        let body = serde_json::to_string(&view).unwrap();
        assert!(
            !body.contains("resourceVersion") && !body.contains("uid-web-prod"),
            "no held identity rides the answer: {body}"
        );
        view
    }

    /// Preparing over actual Core holds the DESTRUCTIVE review of the exact
    /// target's plan: the typed ready answer and no write of any kind — the
    /// prepare is read-only end to end (AC 1).
    #[test]
    fn preparing_holds_the_destructive_review_over_the_exact_target() {
        let fx = Fixture::with_script(READY);
        let sink = Arc::new(Recorder::default());
        let id = start_app_remove_prepare(&fx.shell, form()).unwrap();
        let view = prepared_view(&fx, id, &sink);
        // The held plan answers with its OWN id — the next one the manager
        // gave it, never the prepare read's id.
        assert!(op_id_of(&view).0 != id.0, "the plan holds its own id");
        // Exactly ONE cluster read: the exact visible GET of the selected
        // row. No group list, no patch, no delete — nothing wrote.
        let runs = fx.runs();
        assert_eq!(runs.len(), 1, "{runs:?}");
        assert!(
            runs[0].contains("get application.argoproj.io web-prod"),
            "{runs:?}"
        );
        assert!(!fx.ran("delete"), "{runs:?}");
        assert!(!fx.ran("patch"), "{runs:?}");
        assert!(fx.auth.asked().is_empty(), "a prepare asks nobody");
    }

    /// Bug 4 regression: preparing `app_remove` on a protected store when the
    /// OS has no authenticator registers a `StoreSecret` gesture rather than
    /// falling back to `Os`.
    #[test]
    fn preparing_on_protected_store_without_os_auth_requires_store_secret() {
        let fx = Fixture::with_script(READY);
        let store_root = fx.shell.context.config_root().to_path_buf();
        let store = apprafter_core::secrets::testing::locked_store(&store_root, &[]);
        let armored = cli_core::secrets::encrypt_for_recipient(
            "apiVersion: v1\nkind: Config\nclusters:\n- name: c\n  cluster:\n    server: http://127.0.0.1:9\nusers:\n- name: u\n  user:\n    token: t\ncontexts:\n- name: c\n  context:\n    cluster: c\n    user: u\ncurrent-context: c\n",
            store.recipient(),
        )
        .unwrap();
        std::fs::write(
            store_root.join("state/prod/.apprafter/state.json"),
            serde_json::json!({
                "hetzner_cloud": {
                    "server_id": 42,
                    "server_name": "prod-node",
                    "kubeconfig_age": armored,
                }
            })
            .to_string(),
        )
        .unwrap();
        let clock = Arc::new(crate::ops::SystemClock);
        let settings_dir = fx._root.path().join("no-auth-settings");
        std::fs::create_dir(&settings_dir).unwrap();
        let settings = crate::settings::SettingsStore::load(&settings_dir, &*clock);
        settings
            .set(apprafter_desktop_ipc::Settings::default())
            .unwrap();
        let shell = Shell::new_with(
            settings,
            Arc::new(crate::auth::NoAuthenticator),
            clock,
            apprafter_core::Context::for_desktop(store_root, "http://127.0.0.1:9")
                .with_home_dir(Some(fx._root.path().join("home")))
                .with_request_timeout(Duration::from_secs(60)),
            crate::env::ToolSearchPath::known(
                fx._root.path().join("bin").into_os_string(),
                apprafter_core::PathSource::Explicit,
            ),
            false,
            crate::app::ShellExtras {
                live_read_permission: Some(Ok(())),
                ..crate::app::ShellExtras::default()
            },
            |_| {},
        );
        let _ = shell.app_info();
        shell
            .unlock_with_password(zeroize::Zeroizing::new(
                store.recovery_key().expose().to_string(),
            ))
            .unwrap();

        let sink = Arc::new(Recorder::default());
        let id = start_app_remove_prepare(&shell, form()).unwrap();
        let view = result_of(terminal(&shell, id, &sink));
        assert_eq!(view["prepare"], "ready", "{view}");
        assert_eq!(view["plan"]["gesture"], "store_secret", "{view}");
    }

    /// Only the normal op_execute dispatches; the destructive gesture is
    /// asked with THIS target and the remove verb, ONE approved execution
    /// answers the typed per-member receipt, and a second dispatch is
    /// `plan_not_found` (AC 1/2, one shot).
    #[test]
    fn op_execute_confirms_once_through_the_gesture_and_answers_typed_receipts() {
        let fx = Fixture::with_script(READY);
        let sink = Arc::new(Recorder::default());
        let id = start_app_remove_prepare(&fx.shell, form()).unwrap();
        let view = prepared_view(&fx, id, &sink);
        let op_id = op_id_of(&view);
        let run_sink = Arc::new(Recorder::default());
        fx.shell.execute(op_id, run_sink.clone()).unwrap();
        let result = result_of(terminal(&fx.shell, op_id, &run_sink));
        // The WI-1097 receipt, whole: one member, its conditional delete
        // accepted — an accepted request, never a claimed disappearance; no
        // finalizer change was asked for (a plain remove). The receipt names
        // the run's own scope (WI-1168): this target, Argo CD's namespace.
        assert_eq!(result["removed"], "applied", "{result}");
        let receipts = result["receipts"].as_array().unwrap();
        assert_eq!(receipts.len(), 1, "{result}");
        assert_eq!(receipts[0]["registration"], json!("web-prod"), "{result}");
        assert_eq!(receipts[0]["target"], json!("prod"), "{result}");
        assert_eq!(receipts[0]["namespace"], json!("argocd"), "{result}");
        assert_eq!(receipts[0]["finalizers"], Value::Null, "{result}");
        assert_eq!(
            receipts[0]["delete"],
            json!({ "outcome": "requested" }),
            "{result}"
        );
        // The gesture was the destructive confirm, for this target, named
        // `remove`; the write was the ONE conditional delete, and the
        // execute's own re-verification re-read the row first.
        assert_eq!(
            fx.auth.asked(),
            vec![crate::auth::AuthPurpose::Confirm {
                target: Some("prod".into()),
                verb: "remove".into()
            }]
        );
        let runs = fx.runs();
        assert_eq!(runs.len(), 3, "{runs:?}");
        assert_eq!(
            runs.iter().filter(|l| l.contains("delete --raw")).count(),
            1,
            "{runs:?}"
        );
        assert!(!fx.ran("patch"), "{runs:?}");
        // One shot: the plan was spent; a second dispatch is refused.
        let again = fx.shell.execute(op_id, Arc::new(Recorder::default()));
        assert!(
            matches!(&again,
                Err(crate::errors::DesktopError::PlanNotFound { op_id: again_id }) if again_id.0 == op_id.0),
            "{again:?}"
        );
    }

    /// A declined gesture confirms NOTHING and leaves nothing runnable: the
    /// cancelled confirm refuses the plan whole — no delete is ever
    /// dispatched, and the spent id cannot be dispatched again (AC 1, the
    /// incorrect/declined gesture arm; the approved confirm is the test
    /// above).
    #[test]
    fn a_declined_gesture_confirms_nothing_and_leaves_nothing_runnable() {
        let fx = Fixture::with_script(READY);
        fx.auth.then(AuthOutcome::Cancelled {
            by: CancelledBy::User,
        });
        let sink = Arc::new(Recorder::default());
        let id = start_app_remove_prepare(&fx.shell, form()).unwrap();
        let op_id = op_id_of(&prepared_view(&fx, id, &sink));
        let run_sink = Arc::new(Recorder::default());
        assert!(
            fx.shell.execute(op_id, run_sink.clone()).is_err(),
            "a declined gesture refuses the confirm"
        );
        await_bounded("the declined prompt settles", || fx.auth.asked().len() == 1);
        assert!(
            !fx.runs().iter().any(|l| l.contains("delete --raw")),
            "a declined gesture never wrote: {runs:?}",
            runs = fx.runs()
        );
        // The refused plan is gone: no second try, no way past the declined
        // confirm.
        assert!(matches!(
            fx.shell.execute(op_id, Arc::new(Recorder::default())),
            Err(crate::errors::DesktopError::PlanNotFound { .. })
        ));
    }

    /// `op_discard` and cancel leave nothing runnable: a discarded or
    /// cancelled plan's execute is `plan_not_found` (AC 1).
    #[test]
    fn discard_and_cancel_leave_nothing_runnable() {
        let fx = Fixture::with_script(READY);
        // Dismissed: the sheet closed without confirming.
        let id = start_app_remove_prepare(&fx.shell, form()).unwrap();
        let op_id = op_id_of(&prepared_view(&fx, id, &Arc::new(Recorder::default())));
        fx.shell.ops.discard(op_id);
        assert!(matches!(
            fx.shell.execute(op_id, Arc::new(Recorder::default())),
            Err(crate::errors::DesktopError::PlanNotFound { .. })
        ));
        // Cancelled: the owner said no.
        let id = start_app_remove_prepare(&fx.shell, form()).unwrap();
        let op_id = op_id_of(&prepared_view(&fx, id, &Arc::new(Recorder::default())));
        fx.shell.ops.cancel(op_id).unwrap();
        assert!(matches!(
            fx.shell.execute(op_id, Arc::new(Recorder::default())),
            Err(crate::errors::DesktopError::PlanNotFound { .. })
        ));
        assert!(!fx.ran("delete --raw"), "{runs:?}", runs = fx.runs());
    }

    /// A lock while the prepare reads run ends the read cancelled and holds
    /// no plan: a late ready review cannot outlive the lock (AC 1).
    #[test]
    fn a_lock_while_preparing_holds_no_plan() {
        let fx = Fixture::with_script(
            r#"case "$*" in
              *get\ application.argoproj.io*) read _ < '{hold}' ;;
              *delete\ --raw*) exit 0 ;;
            esac"#,
        );
        let sink = Arc::new(Recorder::default());
        let id = start_app_remove_prepare(&fx.shell, form()).unwrap();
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
        assert!(!fx.ran("delete --raw"), "{runs:?}", runs = fx.runs());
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
        let id = super::start_app_remove_prepare_with(&fx.shell, form(), hook).unwrap();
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
        let runs = fx.runs();
        assert_eq!(runs.len(), 1, "{runs:?}");
        assert!(!fx.ran("delete --raw"), "{runs:?}");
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
              *delete\ --raw*) exit 0 ;;
            esac"#,
        );
        let sink = Arc::new(Recorder::default());
        let id = start_app_remove_prepare(&fx.shell, form()).unwrap();
        let result = result_of(terminal(&fx.shell, id, &sink));
        assert_eq!(result["prepare"], "refused", "{result}");
        assert_eq!(result["why"]["why"], "missing", "{result}");
        assert_eq!(result["why"]["selected"], "web-prod", "{result}");
        let runs = fx.runs();
        assert_eq!(runs.len(), 1, "{runs:?}");
        assert!(!fx.ran("delete --raw"), "{runs:?}");
    }

    /// A DEFINITIVE denied DELETE (WI-1168): the apiserver's own 403 Status
    /// reason on the conditional delete is the refused receipt — the
    /// classified kind alone, beside the receipt's own scope (the target,
    /// Argo CD's namespace). The run stops: no retry, no second delete, no
    /// patch, and the refused arm never claims a disappearance.
    #[test]
    fn a_denied_delete_answers_the_refused_receipt_with_its_scope() {
        let fx = Fixture::with_script(
            r#"case "$*" in
              *get\ application.argoproj.io\ web-prod*) echo '{WEB_PROD}' ;;
              *delete\ --raw*)
                echo 'Error from server (Forbidden): applications.argoproj.io "web-prod" is forbidden: User "u" cannot delete resource "applications" in API group "argoproj.io" in the namespace "argocd"' >&2
                exit 1 ;;
              *patch*) exit 0 ;;
            esac"#,
        );
        let sink = Arc::new(Recorder::default());
        let id = start_app_remove_prepare(&fx.shell, form()).unwrap();
        let op_id = op_id_of(&prepared_view(&fx, id, &sink));
        let run_sink = Arc::new(Recorder::default());
        fx.shell.execute(op_id, run_sink.clone()).unwrap();
        let result = result_of(terminal(&fx.shell, op_id, &run_sink));
        // The refused receipt: the classified kind alone, with the run's own
        // scope — never the server's text, never a claimed disappearance.
        assert_eq!(result["removed"], "stopped", "{result}");
        let receipts = result["receipts"].as_array().unwrap();
        assert_eq!(receipts.len(), 1, "{result}");
        assert_eq!(receipts[0]["registration"], json!("web-prod"), "{result}");
        assert_eq!(receipts[0]["target"], json!("prod"), "{result}");
        assert_eq!(receipts[0]["namespace"], json!("argocd"), "{result}");
        assert_eq!(receipts[0]["finalizers"], Value::Null, "{result}");
        assert_eq!(
            receipts[0]["delete"],
            json!({ "outcome": "refused", "kind": "forbidden" }),
            "{result}"
        );
        assert_eq!(result["notAttempted"], json!([]), "{result}");
        // One delete, dispatched once: no retry, no name-only fallback, no
        // patch. The two GETs are the review and the execute's own
        // re-verification.
        let runs = fx.runs();
        assert_eq!(runs.len(), 3, "{runs:?}");
        assert_eq!(
            runs.iter().filter(|l| l.contains("delete --raw")).count(),
            1,
            "{runs:?}"
        );
        assert!(!fx.ran("patch"), "{runs:?}");
    }

    /// A PARTIAL multi-member run (WI-1168): ONE actually ACCEPTED delete,
    /// THEN a denied one — the receipts keep both in held order (the
    /// accepted request is never folded into the refusal), the untouched
    /// third member is the named, never-attempted tail, and no write is
    /// retried or re-sent.
    #[test]
    fn an_accepted_delete_beside_a_denied_one_is_the_partial_receipt() {
        let web_dev = r#"{"metadata":{"name":"web-dev","namespace":"argocd","uid":"uid-web-dev","resourceVersion":"43","labels":{"apprafter.io/managed-by":"apprafter","apprafter.io/application":"web"},"finalizers":["resources-finalizer.argocd.argoproj.io"]},"spec":{"project":"apps","destination":{"namespace":"web-dev-ns"}},"status":{"resources":[{"group":"apps","kind":"Deployment","name":"web","namespace":"web-dev-ns"}]}}"#;
        let web_stage = r#"{"metadata":{"name":"web-stage","namespace":"argocd","uid":"uid-web-stage","resourceVersion":"44","labels":{"apprafter.io/managed-by":"apprafter","apprafter.io/application":"web"},"finalizers":["resources-finalizer.argocd.argoproj.io"]},"spec":{"project":"apps","destination":{"namespace":"web-stage-ns"}},"status":{"resources":[{"group":"apps","kind":"Deployment","name":"web","namespace":"web-stage-ns"}]}}"#;
        let script = format!(
            r#"case "$*" in
              *get\ application.argoproj.io\ web-prod*) echo '{WEB_PROD}' ;;
              *"-l apprafter.io/application=web"*) echo '{{"items":[{WEB_PROD},{web_dev},{web_stage}]}}' ;;
              *delete\ --raw\ *web-prod*) exit 0 ;;
              *delete\ --raw\ *web-dev*)
                echo 'Error from server (Forbidden): applications.argoproj.io "web-dev" is forbidden: User "u" cannot delete resource "applications" in API group "argoproj.io" in the namespace "argocd"' >&2
                exit 1 ;;
              *delete\ --raw*) echo 'never dispatched' >&2; exit 1 ;;
            esac"#
        );
        let fx = Fixture::with_script(&script);
        let mut group = form();
        group.scope = AppRemoveScope::LogicalGroup;
        let sink = Arc::new(Recorder::default());
        let id = start_app_remove_prepare(&fx.shell, group).unwrap();
        // The group review's own ready answer (its title and rows differ from
        // the single-row review; only the held id is needed here).
        let view = result_of(terminal(&fx.shell, id, &sink));
        assert_eq!(view["prepare"], "ready", "{view}");
        let op_id = op_id_of(&view);
        let run_sink = Arc::new(Recorder::default());
        fx.shell.execute(op_id, run_sink.clone()).unwrap();
        let result = result_of(terminal(&fx.shell, op_id, &run_sink));
        // The stopped run carries BOTH facts: the accepted delete (an actual
        // write the server took) and the denied one beside it, each with the
        // run's own scope — then the named, never-attempted tail.
        assert_eq!(result["removed"], "stopped", "{result}");
        let receipts = result["receipts"].as_array().unwrap();
        assert_eq!(receipts.len(), 2, "{result}");
        assert_eq!(receipts[0]["registration"], json!("web-prod"), "{result}");
        assert_eq!(receipts[0]["target"], json!("prod"), "{result}");
        assert_eq!(receipts[0]["namespace"], json!("argocd"), "{result}");
        assert_eq!(
            receipts[0]["delete"],
            json!({ "outcome": "requested" }),
            "{result}"
        );
        assert_eq!(receipts[1]["registration"], json!("web-dev"), "{result}");
        assert_eq!(receipts[1]["target"], json!("prod"), "{result}");
        assert_eq!(receipts[1]["namespace"], json!("argocd"), "{result}");
        assert_eq!(
            receipts[1]["delete"],
            json!({ "outcome": "refused", "kind": "forbidden" }),
            "{result}"
        );
        assert_eq!(result["notAttempted"], json!(["web-stage"]), "{result}");
        // Exactly the two deletes: web-prod's accepted one, web-dev's denied
        // one — web-stage was never dispatched, and neither delete ran twice.
        let runs = fx.runs();
        let deletes: Vec<&String> = runs.iter().filter(|l| l.contains("delete --raw")).collect();
        assert_eq!(deletes.len(), 2, "{runs:?}");
        assert!(
            deletes
                .iter()
                .all(|l| l.contains("web-prod") || l.contains("web-dev")),
            "{deletes:?}"
        );
    }

    /// The group scope is derived from the ROW's actual label, listed by
    /// that exact validated label: two same-label members make ONE review of
    /// both, each with its data-consequence row, the cleanup consequence
    /// last (AC 2, the resolved scope).
    #[test]
    fn the_group_scope_reviews_the_label_s_whole_answer() {
        let web_dev = r#"{"metadata":{"name":"web-dev","namespace":"argocd","uid":"uid-web-dev","resourceVersion":"43","labels":{"apprafter.io/managed-by":"apprafter","apprafter.io/application":"web"},"finalizers":["resources-finalizer.argocd.argoproj.io"]},"spec":{"project":"apps","destination":{"namespace":"web-dev-ns"}},"status":{"resources":[{"group":"apps","kind":"Deployment","name":"web","namespace":"web-dev-ns"}]}}"#;
        let script = format!(
            r#"case "$*" in
              *get\ application.argoproj.io\ web-prod*) echo '{WEB_PROD}' ;;
              *"-l apprafter.io/application=web"*) echo '{{"items":[{WEB_PROD},{web_dev}]}}' ;;
              *delete\ --raw*) exit 0 ;;
            esac"#
        );
        let fx = Fixture::with_script(&script);
        let mut group = form();
        group.scope = AppRemoveScope::LogicalGroup;
        let sink = Arc::new(Recorder::default());
        let id = start_app_remove_prepare(&fx.shell, group).unwrap();
        let view = result_of(terminal(&fx.shell, id, &sink));
        assert_eq!(view["prepare"], "ready", "{view}");
        let plan = &view["plan"];
        assert_eq!(plan["class"], "destructive", "{view}");
        assert_eq!(
            plan["title"], "Remove application 'web' (2 registrations)",
            "{view}"
        );
        let changes = plan["changes"].as_array().unwrap();
        // Two registration rows (the label's whole answer, list order), one
        // DataAtRisk row after each (a cascade review), the cleanup last.
        assert_eq!(changes.len(), 5, "{view}");
        assert_eq!(changes[0]["object"], json!("web-prod"), "{view}");
        assert_eq!(changes[2]["object"], json!("web-dev"), "{view}");
        assert_eq!(changes[1]["kind"], json!("DataAtRisk"), "{view}");
        assert_eq!(changes[3]["kind"], json!("DataAtRisk"), "{view}");
        assert_eq!(changes[4]["kind"], json!("SyncedResources"), "{view}");
        // The reads: the exact GET first, then the ONE group list by the
        // derived label. Nothing wrote.
        let runs = fx.runs();
        assert_eq!(runs.len(), 2, "{runs:?}");
        assert!(
            runs[1].contains("-l apprafter.io/application=web"),
            "{runs:?}"
        );
        assert!(!fx.ran("delete --raw"), "{runs:?}");
    }
}
