// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The application-unpin prepare (D.6, WI-1123): the Unpin confirmation's
//! reviewed release HELD over the exact selected target and RUN once — the
//! native adapter over the shipped WI-1119/WI-1121 core doors, the accepted
//! bounded Restart/Rollback hold path adapted, with no second plan system
//! and no page-side payload.
//!
//! The page names only the three user-facing choices ([`AppUnpinForm`]): the
//! explicitly selected target, the selected row's exact `metadata.name`, and
//! the REQUIRED workload the row's drill-in named (a placed sole choice
//! included). Everything that must not drift is derived in Rust and in the
//! core: the workload is answered as `Some(explicit)` against the
//! registration's OWN `status.resources[]` — never re-resolved as a sole
//! default here, so an omitted, null or blank child can never widen into a
//! default selection — and the fixed apps visibility is pinned in the core's
//! prepare. No namespace, no manager, no old pin, no annotations, no UID, no
//! resourceVersion and no resolved mode crosses in: the ready plan's payload
//! ([`UnpinPlanPayload`], `#[serde(skip)]`) binds the target, the original
//! pick and every held identity in Rust and never serialises. The wire shows
//! the bounded review ([`AppUnpinPrepared::Ready`]'s [`PlanView`]), the
//! measured `already_unpinned` answer and the typed refusals, nothing else —
//! and a no-op or refusal holds NO runnable plan, so no op id is published
//! for one.
//!
//! Preparing is a READ the page follows (`op_subscribe`) and can dismiss
//! (`op_cancel`), over this operation's own foreground admission (the
//! Restart pattern): the ticket is captured synchronously at start, the
//! executor rechecks it before anything runs — and AGAIN after Core and
//! before the plan is held, so a lock (or a cancel) that retired the ticket
//! while the prepare reads ran holds nothing. Nothing writes on the way:
//! the prepare is the WI-1119 read-only review, its exact typed refusals
//! ([`NoUnpinPlan`]) crossing verbatim as [`AppUnpinPrepared::Refused`], its
//! measured absence crossing as [`AppUnpinPrepared::AlreadyUnpinned`].
//!
//! Only the normal `op_execute`, given the held [`OpId`], can dispatch the
//! release: the bounded plan sits in the existing operation manager (the one
//! plan system) and is consumed by ONE dispatch — a second is
//! `plan_not_found` — invalidated by dismiss, cancel, a lock or the quit
//! exactly like every plan. A release is ONE identity-guarded sparse apply,
//! so confirming it asks NO destructive owner gesture (`PlanView::gesture`
//! is `none`): there is deliberately no second lifecycle and no owner
//! password for it. The dispatch confirms no new payload: its executor
//! closure holds the [`ClusterAccess`] the prepare opened (the wire never
//! sees it) and hands the accepted WI-1121 execute door the very plan the
//! prepare returned — the door re-verifies the reviewed release freshly on
//! THIS access's target (the same registration object, the same workload and
//! namespace, the same CR, the same pin and tag and measured ownership), then
//! sends the ONE guarded sparse apply under the ONE pin manager. Its typed
//! answer crosses whole as the operation's result: `Released` (its nested
//! release fact the apiserver's requested/conflicted/refused verdict, or the
//! honest `unknown` for a lost reply — never retried, never claimed
//! pruned-or-reconciled), `AlreadyUnpinned` (the fresh read's measured
//! no-pin) or `Refused` (a stale review); a cancel that lands BEFORE any
//! write is the operation cancelled, provably writeless.

use std::sync::Arc;

use apprafter_core::apps::unpin::{UnpinPlanPayload, UnpinPrepared};
use apprafter_core::cluster::ClusterAccess;
use apprafter_core::{CancellationToken, CoreError, CoreResult, Outcome, Plan, TargetRef, UiError};
pub use apprafter_desktop_ipc::{AppUnpinForm, AppUnpinPrepared};
use apprafter_desktop_ipc::{OpId, PlanView};

use crate::app::Shell;
use crate::ops::{Executor, OperationManager, PlanParts};
use crate::read_registry::Registry;

/// What confirming the held review says it does (`AuthPurpose::Confirm`'s
/// verb). A bounded release asks no gesture today; the verb names the change
/// should that ever change, as `target add`'s "add" does.
const CONFIRM_VERB: &str = "unpin";

/// The insert→re-check window's seam (the Restart pattern): what runs once
/// between the held plan's insertion and its admission re-check. Production
/// passes a no-op; the narrow deterministic coverage injects the admission
/// retirement into exactly that window.
pub(crate) type WindowHook = Arc<dyn Fn() + Send + Sync>;

/// Hold the ready bounded plan in the ONE operation manager: the review is
/// what the page sees; what runs once, exactly once, is the WI-1121 execute
/// door over the access the prepare opened — no new payload, no workload
/// opinion, no second operation system. The ORIGINAL admission is
/// re-validated around the insertion on both sides: a retirement that lands
/// inside the insert window makes the just-held id discarded at once, so the
/// caller is answered cancelled and no id that no longer exists is ever
/// answered. Dismissed, cancelled, locked and quit plans go the way every
/// plan goes.
fn hold_plan(
    ops: &Arc<OperationManager>,
    reads: &Arc<Registry>,
    stamp: u64,
    cancel: &CancellationToken,
    plan: Plan<UnpinPlanPayload>,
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
    // still exist. A bounded plan asks no gesture; the WI-1121 door
    // re-verifies the reviewed release freshly and writes nothing it did not
    // re-review.
    let entry_reads = Arc::clone(reads);
    let exec: Executor = Box::new(move |_reporter, cancel| {
        if !entry_reads.foreground_ticket_valid(stamp) {
            return Err(CoreError::Cancelled);
        }
        let executed = access.app_unpin_execute(plan, cancel)?;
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

/// Prepare the Unpin confirmation's reviewed release on the named target
/// (D.6, WI-1123). Called from the SYNCHRONOUS command wrapper: the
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
/// WI-1119 read-only review, verbatim: the fixed apps visibility, the
/// explicit workload answered against the registration's own placed refs,
/// the ONE managed-fields CR read that answers both the pin and its
/// ownership, every selected object held whole, its exact typed refusals —
/// no widening argument exists on the wire to move any of it, and the
/// workload is REQUIRED, never defaulted.
pub fn start_app_unpin_prepare(shell: &Shell, form: AppUnpinForm) -> Result<OpId, UiError> {
    start_app_unpin_prepare_with(shell, form, Arc::new(|| {}))
}

/// [`start_app_unpin_prepare`], the insert→re-check window's hook
/// injected — the narrow deterministic coverage fires the admission
/// retirement inside exactly that window; production passes the no-op.
fn start_app_unpin_prepare_with(
    shell: &Shell,
    form: AppUnpinForm,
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
    let title = format!("Un-pin workload · {}", form.workload);
    let workload = form.workload;
    let listed = op_target.clone();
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
        // The page's explicit workload, REQUIRED on the wire and passed as
        // `Some` — the core resolves it against the registration's own
        // placed refs, and a blank or unknown name is the core's own typed
        // refusal, never a defaulted sole pick made here.
        let prepared = access.app_unpin_prepare(&selected, Some(workload), cancel)?;
        let plan = match prepared {
            UnpinPrepared::Refused { why } => {
                return completed(AppUnpinPrepared::Refused { why });
            }
            // The measured no-op: nothing to release, nothing held, no op
            // id published — the checked workload and namespace are the
            // whole answer.
            UnpinPrepared::AlreadyUnpinned {
                workload,
                namespace,
            } => {
                return completed(AppUnpinPrepared::AlreadyUnpinned {
                    workload,
                    namespace,
                });
            }
            UnpinPrepared::Ready { plan, .. } => *plan,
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
        completed(AppUnpinPrepared::Ready { plan: view })
    });
    shell
        .start_read(title, Some(listed), executor)
        .map_err(|e| e.to_ui())
}

/// The prepared answer as the operation's terminal state: a completed typed
/// answer the page words — every arm, including the measured no-op and every
/// refusal, is a truth about the preparation, none of them is an error, and
/// none of them but `ready` holds a runnable plan.
fn completed(prepared: AppUnpinPrepared) -> CoreResult<Outcome<serde_json::Value>> {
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

    use super::super::start_app_unpin_prepare;
    use super::{AppUnpinForm, WindowHook};
    use crate::app::{Shell, ShellExtras};
    use crate::auth::FakeAuthenticator;
    use crate::env::ToolSearchPath;
    use crate::ops::{EventSink, SystemClock};
    use crate::settings::SettingsStore;

    /// How long a test waits for anything that must happen.
    const LONG: Duration = Duration::from_secs(20);

    /// The pin the fixture CR holds: the composed reference shape the review
    /// reads off the annotation verbatim.
    const PIN: &str = "registry.example/app@sha256:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

    /// The tag the workload resumes following once unpinned, as the CR's
    /// `status.image.tag` records it.
    const TAG: &str = "1.2.3";

    /// The form every test starts from: the selected target `prod`, the row
    /// `web-prod`, the workload `web` the drill-in named.
    fn form() -> AppUnpinForm {
        AppUnpinForm {
            target: "prod".into(),
            registration: "web-prod".into(),
            workload: "web".into(),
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
    /// visibility, tracking ONE `apprafter.io` workload (`web`) in `web-ns`
    /// — the workload the form names, which the explicit choice answers
    /// against.
    const WEB_PROD: &str = r#"{"apiVersion":"argoproj.io/v1alpha1","kind":"Application","metadata":{"name":"web-prod","namespace":"argocd","uid":"uid-web-prod","resourceVersion":"42","labels":{"apprafter.io/managed-by":"apprafter"}},"spec":{"project":"apps","destination":{"namespace":"web-ns"}},"status":{"resources":[{"group":"apprafter.io","kind":"Application","name":"web","namespace":"web-ns"}]}}"#;

    /// The workload CR the managed-fields read answers — PINNED (the two pin
    /// annotations) and its managedFields proving the pin manager's MAIN
    /// `Apply` ownership of exactly those two keys (the empty `.` self
    /// markers on the maps the sparse release document names cost nothing),
    /// beside a dedicated `/status` Update entry that proves nothing the
    /// main apply needs and owns nothing of the pin.
    const WEB_CR: &str = r#"{"apiVersion":"apprafter.io/v1alpha1","kind":"Application","metadata":{"name":"web","namespace":"web-ns","uid":"uid-web-cr","resourceVersion":"200","annotations":{"apprafter.io/image-pin":"{PIN}","apprafter.io/image-pinned-at":"2026-11-28T00:00:00Z"},"managedFields":[{"manager":"apprafter-cli-pin","operation":"Apply","fieldsV1":{".":{},"f:metadata":{".":{},"f:annotations":{".":{},"f:apprafter.io/image-pin":{},"f:apprafter.io/image-pinned-at":{}}}}},{"manager":"kube-controller-manager","operation":"Update","subresource":"status","fieldsV1":{"f:status":{".":{},"f:image":{}}}}]},"status":{"image":{"resolved":"registry.example/app:1.2.3","tag":"{TAG}"}}}"#;

    /// The same workload CR with NO pin annotation — the measured absence
    /// the review answers `already_unpinned` from (ownership still judged:
    /// the pin manager's entry names no pin key, so nothing is owned).
    const WEB_CR_UNPINNED: &str = r#"{"apiVersion":"apprafter.io/v1alpha1","kind":"Application","metadata":{"name":"web","namespace":"web-ns","uid":"uid-web-cr","resourceVersion":"200","managedFields":[{"manager":"kube-controller-manager","operation":"Update","subresource":"status","fieldsV1":{"f:status":{".":{},"f:image":{}}}}]},"status":{"image":{"resolved":"registry.example/app:1.2.3","tag":"1.2.3"}}}"#;

    /// The exact GET answers the registration and the workload CR; the ONE
    /// release apply exits 0. A registration no arm answers by its exact
    /// name is the apiserver's own NotFound. No default arm: a script that
    /// adds its own arm is never swallowed by a catch-all exit.
    const READY: &str = r#"case "$*" in
      *get\ application.argoproj.io\ web-prod*) echo '{WEB_PROD}' ;;
      *get\ application.argoproj.io*)
        echo 'Error from server (NotFound): applications.argoproj.io "gone" not found' >&2
        exit 1 ;;
      *get\ application.apprafter.io*) echo '{WEB_CR}' ;;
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
            use std::os::unix::ffi::OsStrExt;

            let root = cli_core::owner_only::temp_dir("d6-app-unpin-").unwrap();
            let bin = root.path().join("bin");
            std::fs::create_dir(&bin).unwrap();
            let hold = bin.join("hold");
            let hold_c = std::ffi::CString::new(hold.as_os_str().as_bytes()).unwrap();
            // SAFETY: live NUL-terminated path in this test's owned directory.
            assert_eq!(unsafe { libc::mkfifo(hold_c.as_ptr(), 0o600) }, 0);
            let run_log = root.path().join("kubectl-runs.log");
            let kubectl = bin.join("kubectl");
            let body = script
                .replace("{WEB_PROD}", WEB_PROD)
                .replace("{WEB_CR}", WEB_CR)
                .replace("{WEB_CR_UNPINNED}", WEB_CR_UNPINNED)
                .replace("{PIN}", PIN)
                .replace("{TAG}", TAG)
                .replace("{hold}", &hold.display().to_string());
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

        /// How many kubectl calls were server-side applies (the only writes
        /// this surface can make).
        fn applies(&self) -> usize {
            self.runs()
                .iter()
                .filter(|line| line.contains("apply --server-side"))
                .count()
        }
    }

    /// The ready answer, asserted to be the BOUNDED release review over the
    /// exact target — the wire shape the page reads, as JSON, with nothing
    /// private on it.
    fn prepared_view(fx: &Fixture, id: OpId, sink: &Arc<Recorder>) -> Value {
        let view = result_of(terminal(&fx.shell, id, sink));
        assert_eq!(view["prepare"], "ready", "{view}");
        let plan = &view["plan"];
        assert_eq!(plan["class"], "bounded", "{view}");
        assert_eq!(plan["target"], "prod", "{view}");
        // A bounded release asks NO destructive owner gesture.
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

    /// Preparing over actual Core holds the BOUNDED release review of the
    /// exact target's plan: the ACTUAL pin and the tag it resumes following
    /// with the roll-forward warning on the review row, and no write of any
    /// kind — the prepare is read-only end to end, and no owner gesture is
    /// asked (a bounded release has none) (AC 1).
    #[test]
    fn preparing_holds_the_bounded_release_review_over_the_exact_target() {
        let fx = Fixture::with_script(READY);
        let sink = Arc::new(Recorder::default());
        let id = start_app_unpin_prepare(&fx.shell, form()).unwrap();
        let view = prepared_view(&fx, id, &sink);
        // The held plan answers with its OWN id — the next one the manager
        // gave it, never the prepare read's id.
        assert!(op_id_of(&view).0 != id.0, "the plan holds its own id");
        assert_eq!(
            view["plan"]["title"],
            json!("Un-pin workload 'web' of application 'web-prod'"),
            "{view}"
        );
        // The review row: ONE row, the workload CR's release, the actual pin
        // and the tag-following it gains named.
        let changes = view["plan"]["changes"].as_array().unwrap();
        assert_eq!(changes.len(), 1, "{view}");
        assert_eq!(changes[0]["kind"], json!("Application"), "{view}");
        assert_eq!(changes[0]["object"], json!("web"), "{view}");
        let detail = changes[0]["detail"].as_str().unwrap();
        assert!(
            detail.contains("web-ns") && detail.contains(PIN) && detail.contains(TAG),
            "{detail}"
        );
        assert!(detail.contains("roll forward"), "{detail}");
        // Exactly the TWO reads the review needs: the exact visible GET of
        // the selected row, then the ONE managed-fields CR GET. No apply —
        // nothing wrote, nobody was asked.
        let runs = fx.runs();
        assert_eq!(runs.len(), 2, "{runs:?}");
        assert!(
            runs[0].contains("get application.argoproj.io web-prod -n argocd"),
            "{runs:?}"
        );
        assert!(
            runs[1].contains("get application.apprafter.io --show-managed-fields web -n web-ns"),
            "{runs:?}"
        );
        assert_eq!(fx.applies(), 0, "{runs:?}");
        assert!(fx.auth.asked().is_empty(), "a bounded prepare asks nobody");
    }

    /// Only the normal op_execute dispatches; ONE approved execution (no
    /// gesture: bounded) answers the typed receipt — the release REQUESTED,
    /// never claimed pruned or reconciled — and a second dispatch is
    /// `plan_not_found`, nothing further applied (AC 2, one shot).
    #[test]
    fn op_execute_confirms_once_and_answers_the_typed_receipt() {
        let fx = Fixture::with_script(READY);
        let sink = Arc::new(Recorder::default());
        let id = start_app_unpin_prepare(&fx.shell, form()).unwrap();
        let view = prepared_view(&fx, id, &sink);
        let op_id = op_id_of(&view);
        let run_sink = Arc::new(Recorder::default());
        fx.shell.execute(op_id, run_sink.clone()).unwrap();
        let result = result_of(terminal(&fx.shell, op_id, &run_sink));
        // The WI-1121 receipt, whole: the release apply's fact is the
        // apiserver's own acceptance — REQUESTED, with the nested verdict
        // the page words — and the names are the reviewed ones.
        assert_eq!(result["unpin"], json!("released"), "{result}");
        assert_eq!(result["application"], json!("web-prod"), "{result}");
        assert_eq!(result["workload"], json!("web"), "{result}");
        assert_eq!(result["namespace"], json!("web-ns"), "{result}");
        // The receipt names the run's own target (WI-1168).
        assert_eq!(result["target"], json!("prod"), "{result}");
        assert_eq!(
            result["release"],
            json!({ "release": "requested" }),
            "{result}"
        );
        // NO owner gesture was asked: a bounded release confirms without one.
        assert!(fx.auth.asked().is_empty(), "a bounded confirm asks nobody");
        // The execute's own re-verification re-read the registration and the
        // pinned CR first; the ONE write is exactly the guarded release
        // apply under the ONE pin manager.
        let runs = fx.runs();
        assert_eq!(fx.applies(), 1, "{runs:?}");
        let apply = runs
            .iter()
            .find(|line| line.contains("apply --server-side"))
            .unwrap();
        assert!(
            apply.contains("--field-manager=apprafter-cli-pin") && apply.contains("--server-side"),
            "{apply}"
        );
        // One shot: the plan was spent; a second dispatch is refused, and
        // nothing further runs.
        let again = fx.shell.execute(op_id, Arc::new(Recorder::default()));
        assert!(
            matches!(&again,
                Err(crate::errors::DesktopError::PlanNotFound { op_id: again_id }) if again_id.0 == op_id.0),
            "{again:?}"
        );
        assert_eq!(fx.applies(), 1, "a second dispatch writes nothing");
    }

    /// A lost apply reply is the honest typed receipt: dispatched, no
    /// definitive verdict, `release: unknown` — never claimed requested,
    /// never retried, never folded into a success (AC 2, the uncertainty
    /// preserved whole).
    #[test]
    fn a_lost_apply_reply_answers_the_honest_unknown_receipt() {
        let fx = Fixture::with_script(
            r#"case "$*" in
              *get\ application.argoproj.io\ web-prod*) echo '{WEB_PROD}' ;;
              *get\ application.apprafter.io*) echo '{WEB_CR}' ;;
              *apply\ --server-side*)
                echo 'error: the connection was closed by the remote end' >&2
                exit 1 ;;
            esac"#,
        );
        let sink = Arc::new(Recorder::default());
        let id = start_app_unpin_prepare(&fx.shell, form()).unwrap();
        let view = prepared_view(&fx, id, &sink);
        let op_id = op_id_of(&view);
        let run_sink = Arc::new(Recorder::default());
        fx.shell.execute(op_id, run_sink.clone()).unwrap();
        let result = result_of(terminal(&fx.shell, op_id, &run_sink));
        assert_eq!(result["unpin"], json!("released"), "{result}");
        assert_eq!(
            result["release"],
            json!({ "release": "unknown" }),
            "{result}: the lost reply stays the honest unknown"
        );
        // Dispatched once, no retry, no second write.
        assert_eq!(fx.applies(), 1, "{runs:?}", runs = fx.runs());
    }

    /// A DEFINITIVE denied release apply (WI-1168): the apiserver's own 403
    /// Status reason is the refused receipt — the classified kind alone,
    /// beside the reviewed namespace — and the run never re-sends it.
    #[test]
    fn a_denied_release_answers_the_refused_receipt_with_its_scope() {
        let fx = Fixture::with_script(
            r#"case "$*" in
              *get\ application.argoproj.io\ web-prod*) echo '{WEB_PROD}' ;;
              *get\ application.apprafter.io*) echo '{WEB_CR}' ;;
              *apply\ --server-side*)
                echo 'Error from server (Forbidden): applications.apprafter.io "web" is forbidden: User "u" cannot patch resource "applications" in API group "apprafter.io" in the namespace "web-ns"' >&2
                exit 1 ;;
            esac"#,
        );
        let sink = Arc::new(Recorder::default());
        let id = start_app_unpin_prepare(&fx.shell, form()).unwrap();
        let view = prepared_view(&fx, id, &sink);
        let op_id = op_id_of(&view);
        let run_sink = Arc::new(Recorder::default());
        fx.shell.execute(op_id, run_sink.clone()).unwrap();
        let result = result_of(terminal(&fx.shell, op_id, &run_sink));
        assert_eq!(result["unpin"], json!("released"), "{result}");
        assert_eq!(result["workload"], json!("web"), "{result}");
        assert_eq!(result["namespace"], json!("web-ns"), "{result}");
        // The receipt names the run's own target (WI-1168).
        assert_eq!(result["target"], json!("prod"), "{result}");
        assert_eq!(
            result["release"],
            json!({ "release": "refused", "kind": "forbidden" }),
            "{result}"
        );
        // Dispatched once, no retry, no second write.
        assert_eq!(fx.applies(), 1, "{runs:?}", runs = fx.runs());
    }

    /// The measured no-op publishes NO runnable plan: the CR carries no pin
    /// annotation, the typed answer is `already_unpinned` with the checked
    /// workload and namespace, no plan is held and no apply ever ran (AC 1,
    /// no-pin never writes).
    #[test]
    fn an_already_unpinned_cr_answers_the_no_op_and_holds_nothing() {
        let fx = Fixture::with_script(
            r#"case "$*" in
              *get\ application.argoproj.io\ web-prod*) echo '{WEB_PROD}' ;;
              *get\ application.apprafter.io*) echo '{WEB_CR_UNPINNED}' ;;
              *apply\ --server-side*) exit 0 ;;
            esac"#,
        );
        let sink = Arc::new(Recorder::default());
        let id = start_app_unpin_prepare(&fx.shell, form()).unwrap();
        let result = result_of(terminal(&fx.shell, id, &sink));
        assert_eq!(result["prepare"], "already_unpinned", "{result}");
        assert_eq!(result["workload"], json!("web"), "{result}");
        assert_eq!(result["namespace"], json!("web-ns"), "{result}");
        // No op id for a no-op: the answer holds no plan to confirm.
        assert!(result.get("plan").is_none(), "{result}");
        // The reads ran; the write never did, and nothing is held.
        assert_eq!(fx.runs().len(), 2, "{runs:?}", runs = fx.runs());
        assert_eq!(fx.applies(), 0, "{runs:?}", runs = fx.runs());
    }

    /// A typed refusal publishes NO runnable plan: a workload the
    /// registration does not track (a blank child answers as typed — never
    /// a defaulted sole pick), and a registration nothing visible answers.
    /// No plan, no write (AC 1).
    #[test]
    fn a_refusal_answers_the_typed_why_and_holds_nothing() {
        let fx = Fixture::with_script(READY);
        // The blank child: the core's own unknown_workload, asked as typed.
        let mut blank = form();
        blank.workload = "   ".into();
        let sink = Arc::new(Recorder::default());
        let id = start_app_unpin_prepare(&fx.shell, blank).unwrap();
        let result = result_of(terminal(&fx.shell, id, &sink));
        assert_eq!(result["prepare"], "refused", "{result}");
        assert_eq!(result["why"]["why"], json!("unknown_workload"), "{result}");
        assert_eq!(result["why"]["asked"], json!("   "), "{result}");
        assert_eq!(result["why"]["available"], json!(["web"]), "{result}");
        assert!(result.get("plan").is_none(), "{result}");
        // A registration nothing visible answers is the core's own typed
        // refusal — no lookalike is reviewed, no plan is held.
        let mut ghost = form();
        ghost.registration = "gone-prod".into();
        let sink = Arc::new(Recorder::default());
        let id = start_app_unpin_prepare(&fx.shell, ghost).unwrap();
        let result = result_of(terminal(&fx.shell, id, &sink));
        assert_eq!(result["prepare"], "refused", "{result}");
        assert_eq!(result["why"]["why"], json!("missing"), "{result}");
        assert_eq!(result["why"]["selected"], json!("gone-prod"), "{result}");
        assert!(result.get("plan").is_none(), "{result}");
        // Nothing wrote anywhere, and only the two registration GETs ran.
        assert_eq!(fx.applies(), 0, "{runs:?}", runs = fx.runs());
        assert_eq!(fx.runs().len(), 2, "{runs:?}", runs = fx.runs());
    }

    /// `op_discard` leaves nothing runnable: a dismissed plan's execute is
    /// `plan_not_found`, and no apply ever ran (AC 2, without writes).
    #[test]
    fn discard_leaves_nothing_runnable() {
        let fx = Fixture::with_script(READY);
        let id = start_app_unpin_prepare(&fx.shell, form()).unwrap();
        let op_id = op_id_of(&prepared_view(&fx, id, &Arc::new(Recorder::default())));
        fx.shell.ops.discard(op_id);
        assert!(matches!(
            fx.shell.execute(op_id, Arc::new(Recorder::default())),
            Err(crate::errors::DesktopError::PlanNotFound { .. })
        ));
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
        let id = super::start_app_unpin_prepare_with(&fx.shell, form(), hook).unwrap();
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
        assert_eq!(fx.runs().len(), 2, "{runs:?}", runs = fx.runs());
        assert_eq!(fx.applies(), 0);
    }

    /// A lock while the prepare reads run ends the read cancelled and holds
    /// no plan: a late ready review cannot outlive the lock (AC 1, locked
    /// ticket cannot create a runnable release).
    #[test]
    fn a_lock_while_preparing_holds_no_plan() {
        let fx = Fixture::with_script(
            r#"case "$*" in
              *get\ application.argoproj.io*) read _ < '{hold}' ;;
              *apply\ --server-side*) exit 0 ;;
            esac"#,
        );
        let sink = Arc::new(Recorder::default());
        let id = start_app_unpin_prepare(&fx.shell, form()).unwrap();
        await_bounded("kubectl ran", || !fx.runs().is_empty());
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
}
