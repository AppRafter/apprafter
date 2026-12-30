// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The MigrationPlan approval prepare (D.7, WI-1185): the approval's
//! reviewed content HELD over the exact selected target and RUN once — the
//! native adapter over the accepted WI-1185 core doors, the Unpin hold
//! path adapted, with no second plan system and no page-side payload.
//!
//! The page names only the three user-facing choices
//! ([`MigrationApproveForm`]): the explicitly selected target and the
//! selected row's exact `namespace` + `name` — the identity the list row
//! carried whole. Everything that must not drift is derived in Rust and in
//! the core: the exact point GET, the literal-pending phase gate (the
//! list's pending default never applies to the write), the whole typed
//! detail as the reviewed content, and the holdable identity. No spec, no
//! phase, no approvedSpecHash, no UID, no resourceVersion, no patch or
//! subresource crosses in; the payload ([`ApprovePlanPayload`],
//! `#[serde(skip)]`) binds the target, the exact address and the held
//! identity in Rust and never serialises. The wire shows the review — the
//! plan's whole typed detail (its `spec.trigger.approvedSpecHash` present
//! or explicitly absent) and the bounded held plan view — and the typed
//! refusals, nothing else; a refusal holds NO runnable plan, so no op id
//! is published for one.
//!
//! Preparing is a READ the page follows (`op_subscribe`) and can dismiss
//! (`op_cancel`), over this operation's own foreground admission (the
//! Unpin pattern): the ticket is captured synchronously at start, the
//! executor rechecks it before anything runs — and AGAIN after Core and
//! before the plan is held, so a lock (or a cancel) that retired the ticket
//! while the prepare read ran holds nothing. Nothing writes on the way.
//!
//! Only the normal `op_execute`, given the held [`OpId`], can dispatch the
//! approval: the bounded plan sits in the existing operation manager (the
//! ONE plan system), is consumed by ONE dispatch — a second is
//! `plan_not_found` — and is invalidated by dismiss, cancel, a lock or the
//! quit exactly like every plan. THE APPROVAL ASKS THE OS: the plan is
//! registered with the approval's own `requires_gesture`, so its
//! `gesture` is `os` and the device owner is verified even when the store's
//! secret is offered (the manager's own rule) — an approval is one user
//! decision, never a key-stroke, and there is deliberately no store-secret
//! fallback and no headless hook. The dispatch confirms no new payload:
//! its executor closure holds the [`ClusterAccess`] the prepare opened
//! (the wire never sees it) and hands the accepted core execute door the
//! very plan the prepare returned — the door re-verifies the reviewed
//! approval freshly on THIS access's target (the same address, the same
//! identity, the literal pending phase), then sends the ONE guarded
//! status-subresource patch under the apiserver's own uid/resourceVersion
//! preconditions. Its typed answer crosses whole as the operation's
//! result: `patched` (its verdict the apiserver's recorded/conflicted/
//! refused verdict, or the honest `unknown` for a lost reply — answered
//! by ONE exact readback, never retried), or `refused` (a stale review) —
//! and nothing here ever claims the MigrationPlan controller executed the
//! changes: the acceptance is the phase write's, the execution is the
//! controller's.

use std::sync::Arc;

use apprafter_core::cluster::ClusterAccess;
use apprafter_core::migration::{ApprovePlanPayload, ApprovePrepared};
use apprafter_core::{CancellationToken, CoreError, CoreResult, Outcome, Plan, TargetRef, UiError};
pub use apprafter_desktop_ipc::{MigrationApproveForm, MigrationApprovePrepared};
use apprafter_desktop_ipc::{OpId, PlanView};

use crate::app::Shell;
use crate::ops::{Executor, OperationManager, PlanParts};
use crate::read_registry::Registry;

/// The insert→re-check window's seam (the Unpin pattern): what runs once
/// between the held plan's insertion and its admission re-check.
/// Production passes a no-op; the narrow deterministic coverage injects the
/// admission retirement into exactly that window.
pub(crate) type WindowHook = Arc<dyn Fn() + Send + Sync>;

/// What confirming the held review says it does (`AuthPurpose::Confirm`'s
/// verb). The plan's own `requires_gesture` keeps the OS's gesture even
/// when a store secret is offered — the manager's approval rule.
const CONFIRM_VERB: &str = "approve";

/// Hold the ready bounded plan in the ONE operation manager, WITH the
/// approval's own gesture: the review is what the page sees; what runs
/// once, exactly once, is the WI-1185 core execute door over the access
/// the prepare opened — no new payload, no address opinion, no second
/// operation system, no store-secret fallback. The ORIGINAL admission is
/// re-validated around the insertion on both sides: a retirement that
/// lands inside the insert window makes the just-held id discarded at
/// once, so the caller is answered cancelled and no id that no longer
/// exists is ever answered. Dismissed, cancelled, locked and quit plans go
/// the way every plan goes.
fn hold_plan(
    ops: &Arc<OperationManager>,
    reads: &Arc<Registry>,
    stamp: u64,
    cancel: &CancellationToken,
    plan: Plan<ApprovePlanPayload>,
    access: ClusterAccess,
    between_insert_and_check: &WindowHook,
) -> CoreResult<PlanView> {
    let parts = PlanParts {
        target: Some(plan.payload.target.name().to_owned()),
        changes: plan.changes.clone(),
        // THE approval's gesture: one user decision, the OS asked even
        // when the store's secret is offered (the manager's own rule).
        requires_gesture: true,
        ..PlanParts::new(plan.class, plan.title.clone(), CONFIRM_VERB)
    };
    // The held execution re-proves the ORIGINAL admission at its own entry:
    // a stale id cannot be dispatched after lock→unlock however it came to
    // still exist.
    let entry_reads = Arc::clone(reads);
    let exec: Executor = Box::new(move |_reporter, cancel| {
        if !entry_reads.foreground_ticket_valid(stamp) {
            return Err(CoreError::Cancelled);
        }
        let executed = access.migration_approve_execute(plan, cancel)?;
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

/// Prepare the MigrationPlan approval's reviewed content on the named
/// target (D.7, WI-1185). Called from the SYNCHRONOUS command wrapper: the
/// foreground admission ticket is captured here, before any operation
/// exists, and the executor — on the operation's own thread — rechecks it
/// before anything runs and again after the core's prepare, on both sides
/// of the plan's insertion (a retirement inside the insert window discards
/// the just-held id at once), and once more at the held execution's own
/// entry, so a stale id cannot be executed after lock→unlock. A lock (or
/// quit) that retired the ticket between capture and execution ends the
/// read cancelled and holds nothing; a cancel that lands mid-prepare does
/// the same.
///
/// The exact selected target is resolved against the store as it is then
/// ([`TargetRef::named`]; a vanished one is the core's own
/// `TargetNotFound`) and [`ClusterAccess::open`] materialises its
/// kubeconfig copy, which lives exactly as long as the access — for the
/// held plan, until it is executed, dropped by dismiss/cancel/lock/quit,
/// or swept. The prepare is the core's WI-1185 read-only review, verbatim:
/// the exact `namespace/name` point GET, the literal-pending phase gate,
/// the whole typed detail as the reviewed content, the holdable identity —
/// no widening argument exists on the wire to move any of it.
pub fn start_migration_approve_prepare(
    shell: &Shell,
    form: MigrationApproveForm,
) -> Result<OpId, UiError> {
    start_migration_approve_prepare_with(shell, form, Arc::new(|| {}))
}

/// [`start_migration_approve_prepare`], the insert→re-check window's hook
/// injected — the narrow deterministic coverage fires the admission
/// retirement inside exactly that window; production passes the no-op.
fn start_migration_approve_prepare_with(
    shell: &Shell,
    form: MigrationApproveForm,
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
    let namespace = form.namespace.trim().to_string();
    let name = form.name.trim().to_string();
    let title = format!("Approve migration plan · {name}");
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
        // The page's exact row address, passed whole — the core point-GETs
        // exactly this namespace/name, and a blank or ill-formed half is
        // the core prepare's own typed refusal (`missing`), never a search.
        let prepared = access.migration_approve_prepare(&namespace, &name, cancel)?;
        let (detail, plan) = match prepared {
            ApprovePrepared::Refused { why } => {
                return completed(MigrationApprovePrepared::Refused { why });
            }
            ApprovePrepared::Ready { detail, plan } => (*detail, *plan),
        };
        // Admission re-proven AFTER Core and BEFORE the plan is held: a
        // lock that retired the ticket, or a cancel that tripped, while
        // the prepare read ran holds nothing — a late ready review cannot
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
        completed(MigrationApprovePrepared::Ready { detail, plan: view })
    });
    shell
        .start_read(title, Some(listed), executor)
        .map_err(|e| e.to_ui())
}

/// The prepared answer as the operation's terminal state: a completed typed
/// answer the page words — every arm, including every refusal, is a truth
/// about the preparation, and none of them but `ready` holds a runnable
/// plan.
fn completed(prepared: MigrationApprovePrepared) -> CoreResult<Outcome<serde_json::Value>> {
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

    use super::super::start_migration_approve_prepare;
    use super::{MigrationApproveForm, WindowHook};
    use crate::app::{Shell, ShellExtras};
    use crate::auth::FakeAuthenticator;
    use crate::env::ToolSearchPath;
    use crate::ops::{EventSink, SystemClock};
    use crate::settings::SettingsStore;

    /// How long a test waits for anything that must happen.
    const LONG: Duration = Duration::from_secs(20);

    /// The plan every test starts from: the selected target `prod`, the row
    /// `shop/shop-1`.
    fn form() -> MigrationApproveForm {
        MigrationApproveForm {
            target: "prod".into(),
            namespace: "shop".into(),
            name: "shop-1".into(),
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

    /// The exact MigrationPlan the fixture cluster answers with: held whole,
    /// PENDING, its approval content hash, risks and changes the review
    /// reads off it verbatim.
    const SHOP_1: &str = r#"{"apiVersion":"apprafter.io/v1alpha1","kind":"MigrationPlan","metadata":{"name":"shop-1","namespace":"shop","uid":"uid-shop-1","resourceVersion":"420","creationTimestamp":"2026-10-16T09:00:00Z"},"spec":{"scope":{"type":"app"},"trigger":{"type":"spec-change","field":"spec.needs","from":{"db":"pg16"},"to":{"db":"pg17"},"approvedSpecHash":"sha256:abc123"},"risks":{"classification":"data-migration","classifications":["data-migration","requires-restart"]},"changes":[{"type":"needs-change","field":"needs.db","classification":"data-migration","severity":3,"from":"pg16","to":"pg17"}],"plan":[{"step":1,"action":"backup","estimatedDuration":"5m","reversible":false}],"approvers":["alice@company.com"]},"status":{"phase":"pending-approval"}}"#;

    /// The same plan with NO recorded phase — the list would DISPLAY it as
    /// pending, but the write gate must refuse it: no actual recorded
    /// phase, no approval.
    const SHOP_1_NO_PHASE: &str = r#"{"apiVersion":"apprafter.io/v1alpha1","kind":"MigrationPlan","metadata":{"name":"shop-1","namespace":"shop","uid":"uid-shop-1","resourceVersion":"420"},"spec":{"scope":{"type":"app"},"risks":{"classification":"data-migration"}}}"#;

    /// The exact GET answers the plan; the ONE status patch exits 0. A
    /// migrationplan GET nothing answers by its exact name is the
    /// apiserver's own NotFound. No default arm: a script that adds its own
    /// arm is never swallowed by a catch-all exit.
    const READY: &str = r#"case "$*" in
      *get\ migrationplan\ shop-1\ -n\ shop*) echo '{SHOP_1}' ;;
      *get\ migrationplan*) echo 'Error from server (NotFound): migrationplans.apprafter.io "gone" not found' >&2
        exit 1 ;;
      *patch\ migrationplan.apprafter.io*) exit 0 ;;
    esac"#;

    /// The moved world: the SAME address and uid, a rewritten
    /// resourceVersion, its phase now `approved` — answered at the
    /// lost reply's readback (after a write) or when a plan was decided
    /// between review and confirm.
    const SHOP_1_MOVED: &str = r#"{"apiVersion":"apprafter.io/v1alpha1","kind":"MigrationPlan","metadata":{"name":"shop-1","namespace":"shop","uid":"uid-shop-1","resourceVersion":"421","creationTimestamp":"2026-10-16T09:00:00Z"},"spec":{"scope":{"type":"app"},"risks":{"classification":"data-migration"}},"status":{"phase":"approved"}}"#;

    /// A pending rewrite: the SAME address, uid, and literal
    /// `pending-approval` phase, but a moved `resourceVersion` — answered
    /// when a plan stays pending yet changed between review and confirm.
    const SHOP_1_REWRITTEN: &str = r#"{"apiVersion":"apprafter.io/v1alpha1","kind":"MigrationPlan","metadata":{"name":"shop-1","namespace":"shop","uid":"uid-shop-1","resourceVersion":"421","creationTimestamp":"2026-10-16T09:00:00Z"},"spec":{"scope":{"type":"app"},"risks":{"classification":"data-migration"}},"status":{"phase":"pending-approval"}}"#;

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

            let root = cli_core::owner_only::temp_dir("d7-approve-").unwrap();
            let bin = root.path().join("bin");
            std::fs::create_dir(&bin).unwrap();
            let hold = bin.join("hold");
            let hold_c = std::ffi::CString::new(hold.as_os_str().as_bytes()).unwrap();
            // SAFETY: live NUL-terminated path in this test's owned directory.
            assert_eq!(unsafe { libc::mkfifo(hold_c.as_ptr(), 0o600) }, 0);
            let run_log = root.path().join("kubectl-runs.log");
            let kubectl = bin.join("kubectl");
            let body = script
                .replace("{SHOP_1}", SHOP_1)
                .replace("{SHOP_1_MOVED}", SHOP_1_MOVED)
                .replace("{SHOP_1_REWRITTEN}", SHOP_1_REWRITTEN)
                .replace("{SHOP_1_NO_PHASE}", SHOP_1_NO_PHASE)
                .replace("{state}", &bin.join("get-count").display().to_string())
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
                // The live-read fence's test seam (as the Unpin fixture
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

        /// How many kubectl calls were migrationplan status patches (the
        /// only writes this surface can make).
        fn patches(&self) -> usize {
            self.runs()
                .iter()
                .filter(|line| line.contains("patch migrationplan.apprafter.io"))
                .count()
        }
    }

    /// The ready answer, asserted to be the APPROVAL review over the exact
    /// target — the wire shape the page reads, as JSON, with nothing
    /// private on it, and the OS gesture on the plan.
    fn prepared_view(fx: &Fixture, id: OpId, sink: &Arc<Recorder>) -> Value {
        let view = result_of(terminal(&fx.shell, id, sink));
        assert_eq!(view["prepare"], "ready", "{view}");
        let detail = &view["detail"];
        assert_eq!(detail["namespace"], json!("shop"), "{view}");
        assert_eq!(detail["name"], json!("shop-1"), "{view}");
        assert_eq!(detail["phase"], json!("pending-approval"), "{view}");
        assert_eq!(
            detail["trigger"]["approvedSpecHash"],
            json!("sha256:abc123"),
            "{view}"
        );
        let plan = &view["plan"];
        assert_eq!(plan["class"], "bounded", "{view}");
        assert_eq!(plan["target"], "prod", "{view}");
        // THE approval asks the OS: the gesture is the OS's, never a
        // store-secret fallback, never none.
        assert_eq!(plan["gesture"], "os", "{view}");
        assert!(plan["opId"].as_u64().unwrap() > 0, "{view}");
        assert!(plan["expiresAtMs"].as_u64().unwrap() > 0, "{view}");
        let body = serde_json::to_string(&view).unwrap();
        assert!(
            !body.contains("resourceVersion") && !body.contains("uid-shop-1"),
            "no held identity rides the answer: {body}"
        );
        view
    }

    /// Preparing over actual Core holds the APPROVAL review of the exact
    /// address: the ACTUAL pending phase and the approval content hash on
    /// the review, and no write of any kind — the prepare is read-only end
    /// to end, and nobody is asked on the way (AC 1).
    #[test]
    fn preparing_holds_the_approval_review_over_the_exact_target() {
        let fx = Fixture::with_script(READY);
        let sink = Arc::new(Recorder::default());
        let id = start_migration_approve_prepare(&fx.shell, form()).unwrap();
        let view = prepared_view(&fx, id, &sink);
        // The held plan answers with its OWN id — the next one the manager
        // gave it, never the prepare read's id.
        assert!(op_id_of(&view).0 != id.0, "the plan holds its own id");
        assert_eq!(
            view["plan"]["title"],
            json!("Approve migration plan 'shop-1' in 'shop'"),
            "{view}"
        );
        // The review row: ONE row, the approval this plan holds — only
        // status.phase moves, the controller executes afterwards.
        let changes = view["plan"]["changes"].as_array().unwrap();
        assert_eq!(changes.len(), 1, "{view}");
        assert_eq!(changes[0]["kind"], json!("MigrationPlan"), "{view}");
        assert_eq!(changes[0]["object"], json!("shop-1"), "{view}");
        let detail = changes[0]["detail"].as_str().unwrap();
        assert!(
            detail.contains("status.phase") && detail.contains("controller"),
            "{detail}"
        );
        // Exactly the ONE read the review needs: the exact point GET. No
        // patch — nothing wrote, nobody was asked.
        let runs = fx.runs();
        assert_eq!(runs.len(), 1, "{runs:?}");
        assert!(
            runs[0].contains("get migrationplan shop-1 -n shop"),
            "{runs:?}"
        );
        assert_eq!(fx.patches(), 0, "{runs:?}");
        assert!(fx.auth.asked().is_empty(), "a prepare asks nobody");
    }

    /// Only the normal op_execute dispatches, and THE approval asks the OS
    /// first: ONE verified execution answers the typed receipt — the
    /// approval RECORDED, never claimed executed — and a second dispatch is
    /// `plan_not_found`, nothing further patched (AC 2, one shot; AC 1, the
    /// OS gesture even when a store secret exists).
    #[test]
    fn op_execute_asks_the_os_once_and_records_the_approval() {
        let fx = Fixture::with_script(READY);
        let sink = Arc::new(Recorder::default());
        let id = start_migration_approve_prepare(&fx.shell, form()).unwrap();
        let view = prepared_view(&fx, id, &sink);
        let op_id = op_id_of(&view);
        let run_sink = Arc::new(Recorder::default());
        fx.shell.execute(op_id, run_sink.clone()).unwrap();
        let result = result_of(terminal(&fx.shell, op_id, &run_sink));
        // The WI-1185 receipt, whole: the approval's fact is the
        // apiserver's own acceptance — RECORDED, with the reviewed address
        // and the run's own target on it — and nowhere a claim that the
        // controller executed the changes.
        assert_eq!(result["approve"], json!("patched"), "{result}");
        assert_eq!(result["namespace"], json!("shop"), "{result}");
        assert_eq!(result["name"], json!("shop-1"), "{result}");
        assert_eq!(result["target"], json!("prod"), "{result}");
        assert_eq!(
            result["approval"],
            json!({ "approval": "recorded" }),
            "{result}"
        );
        // THE OS was asked, exactly once: the approval is one user decision.
        assert_eq!(fx.auth.asked().len(), 1, "the OS gesture is the approval's");
        // The execute's own re-verification re-read the plan first; the ONE
        // write is exactly the guarded status-subresource patch.
        let runs = fx.runs();
        assert_eq!(fx.patches(), 1, "{runs:?}");
        let patch = runs
            .iter()
            .find(|line| line.contains("patch migrationplan.apprafter.io"))
            .unwrap();
        assert!(
            patch.contains("--subresource=status")
                && patch.contains("--type=merge")
                && patch.contains("--patch-file")
                && patch.contains("shop-1 -n shop"),
            "{patch}"
        );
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

    /// A DEFINITIVE denied patch (the apiserver's own 403 Status reason):
    /// the receipt's fact is the refused write DENIAL with its classified
    /// kind alone, and the run never re-sends it (AC 2, denied not
    /// mislabeled).
    #[test]
    fn a_denied_patch_answers_the_refused_receipt_with_its_kind_and_no_resend() {
        let fx = Fixture::with_script(
            r#"case "$*" in
              *get\ migrationplan\ shop-1\ -n\ shop*) echo '{SHOP_1}' ;;
              *patch\ migrationplan.apprafter.io*)
                echo 'Error from server (Forbidden): migrationplans.apprafter.io "shop-1" is forbidden: User "u" cannot patch resource "migrationplans" in the namespace "shop"' >&2
                exit 1 ;;
            esac"#,
        );
        let sink = Arc::new(Recorder::default());
        let id = start_migration_approve_prepare(&fx.shell, form()).unwrap();
        let view = prepared_view(&fx, id, &sink);
        let op_id = op_id_of(&view);
        let run_sink = Arc::new(Recorder::default());
        fx.shell.execute(op_id, run_sink.clone()).unwrap();
        let result = result_of(terminal(&fx.shell, op_id, &run_sink));
        assert_eq!(result["approve"], json!("patched"), "{result}");
        assert_eq!(result["name"], json!("shop-1"), "{result}");
        assert_eq!(
            result["approval"],
            json!({ "approval": "refused", "kind": "forbidden" }),
            "{result}"
        );
        // The re-verification read, the ONE denied patch, and no re-send.
        let runs = fx.runs();
        assert_eq!(fx.patches(), 1, "{runs:?}");
        assert_eq!(runs.len(), 3, "{runs:?}");
    }

    /// A lost patch reply is the honest uncertain receipt, answered by ONE
    /// exact readback: the plan as it stands now rides as the observation
    /// (`approved` — the write DID land), the observation is never folded
    /// into the verdict, and the patch is NEVER re-sent (AC 2, uncertainty
    /// without retry).
    #[test]
    fn a_lost_reply_answers_uncertain_with_one_exact_readback_and_no_resend() {
        let fx = Fixture::with_script(
            r#"n=0
[ -f '{state}' ] && read -r n < '{state}'
n=$((n+1))
echo "$n" > '{state}'
case "$*" in
  *get\ migrationplan\ shop-1\ -n\ shop*)
    if [ "$n" -le 2 ]; then echo '{SHOP_1}'; else echo '{SHOP_1_MOVED}'; fi ;;
  *patch\ migrationplan.apprafter.io*)
    echo 'error: the connection was closed by the remote end' >&2
    exit 1 ;;
esac"#,
        );
        let sink = Arc::new(Recorder::default());
        let id = start_migration_approve_prepare(&fx.shell, form()).unwrap();
        let view = prepared_view(&fx, id, &sink);
        let op_id = op_id_of(&view);
        let run_sink = Arc::new(Recorder::default());
        fx.shell.execute(op_id, run_sink.clone()).unwrap();
        let result = result_of(terminal(&fx.shell, op_id, &run_sink));
        assert_eq!(result["approve"], json!("patched"), "{result}");
        assert_eq!(
            result["approval"],
            json!({ "approval": "unknown", "observedPhase": "approved" }),
            "{result} runs={runs:?} the lost reply stays uncertain, the readback is the later observation",
            runs = fx.runs()
        );
        // Dispatched once: the re-verification read, the patch, the ONE
        // readback. No retry, no second write.
        assert_eq!(fx.patches(), 1, "{runs:?}", runs = fx.runs());
        assert_eq!(fx.runs().len(), 4, "{runs:?}", runs = fx.runs());
    }

    /// A same-name rewrite between the review and the confirm — the same
    /// address, uid, and literal pending phase, with a moved
    /// resourceVersion — is refused at the write's door with
    /// `no_longer_as_reviewed`: zero patches, nothing approved (AC 2,
    /// concurrent change; the replaced-plan case is the core's own uid
    /// gate, tested there).
    #[test]
    fn a_plan_rewritten_between_review_and_confirm_writes_nothing() {
        let fx = Fixture::with_script(
            r#"n=0
[ -f '{state}' ] && read -r n < '{state}'
n=$((n+1))
echo "$n" > '{state}'
case "$*" in
  *get\ migrationplan\ shop-1\ -n\ shop*)
    if [ "$n" -eq 1 ]; then echo '{SHOP_1}'; else echo '{SHOP_1_REWRITTEN}'; fi ;;
  *patch\ migrationplan.apprafter.io*) exit 0 ;;
esac"#,
        );
        let sink = Arc::new(Recorder::default());
        let id = start_migration_approve_prepare(&fx.shell, form()).unwrap();
        let view = prepared_view(&fx, id, &sink);
        let op_id = op_id_of(&view);
        let run_sink = Arc::new(Recorder::default());
        fx.shell.execute(op_id, run_sink.clone()).unwrap();
        let result = result_of(terminal(&fx.shell, op_id, &run_sink));
        // The stale review is refused whole: the typed stale-review why,
        // zero writes.
        assert_eq!(
            result["approve"],
            json!("refused"),
            "{result} runs={runs:?}",
            runs = fx.runs()
        );
        assert_eq!(
            result["why"],
            json!({ "refused": "no_longer_as_reviewed", "namespace": "shop", "name": "shop-1" }),
            "{result}"
        );
        assert_eq!(fx.patches(), 0, "{runs:?}", runs = fx.runs());
        // The re-verification read ran; the write never did.
        assert_eq!(fx.runs().len(), 2, "{runs:?}", runs = fx.runs());
    }

    /// A plan decided (`approved`) between the review and the confirm is
    /// refused at the write's door with `review_refused` (`not_pending` +
    /// verbatim `observed`), zero patches.
    #[test]
    fn a_plan_decided_between_review_and_confirm_writes_nothing() {
        let fx = Fixture::with_script(
            r#"n=0
[ -f '{state}' ] && read -r n < '{state}'
n=$((n+1))
echo "$n" > '{state}'
case "$*" in
  *get\ migrationplan\ shop-1\ -n\ shop*)
    if [ "$n" -eq 1 ]; then echo '{SHOP_1}'; else echo '{SHOP_1_MOVED}'; fi ;;
  *patch\ migrationplan.apprafter.io*) exit 0 ;;
esac"#,
        );
        let sink = Arc::new(Recorder::default());
        let id = start_migration_approve_prepare(&fx.shell, form()).unwrap();
        let view = prepared_view(&fx, id, &sink);
        let op_id = op_id_of(&view);
        let run_sink = Arc::new(Recorder::default());
        fx.shell.execute(op_id, run_sink.clone()).unwrap();
        let result = result_of(terminal(&fx.shell, op_id, &run_sink));
        assert_eq!(result["approve"], json!("refused"), "{result}");
        assert_eq!(
            result["why"],
            json!({
                "refused": "review_refused",
                "why": {
                    "why": "not_pending",
                    "namespace": "shop",
                    "name": "shop-1",
                    "observed": "approved"
                }
            }),
            "{result}"
        );
        assert_eq!(fx.patches(), 0, "{runs:?}", runs = fx.runs());
        assert_eq!(fx.runs().len(), 2, "{runs:?}", runs = fx.runs());
    }

    /// A plan with NO recorded phase is waiting for approval (matching
    /// MigrationController, admission webhook, and CLI), so prepare returns
    /// `ready` with `detail.phase == null` and holds the runnable plan.
    #[test]
    fn a_plan_with_no_recorded_phase_prepares_ready_and_holds_plan() {
        let fx = Fixture::with_script(
            r#"case "$*" in
              *get\ migrationplan\ shop-1\ -n\ shop*) echo '{SHOP_1_NO_PHASE}' ;;
              *patch\ migrationplan.apprafter.io*) exit 0 ;;
            esac"#,
        );
        let sink = Arc::new(Recorder::default());
        let id = start_migration_approve_prepare(&fx.shell, form()).unwrap();
        let view = result_of(terminal(&fx.shell, id, &sink));
        assert_eq!(view["prepare"], "ready", "{view}");
        assert!(view["detail"]["phase"].is_null(), "{view}");
        assert_eq!(view["plan"]["gesture"], "os", "{view}");
        assert!(view.get("plan").is_some(), "{view}");
        let body = serde_json::to_string(&view).unwrap();
        assert!(
            !body.contains("resourceVersion") && !body.contains("uid-shop-1"),
            "no held identity rides the wire: {body}"
        );
        assert_eq!(fx.patches(), 0, "{runs:?}", runs = fx.runs());
    }

    /// A vanished plan publishes NO runnable plan: the typed `missing`
    /// refusal names the requested address only, and nothing wrote (AC 1,
    /// refusal holds nothing; AC 2, missing not mislabeled).
    #[test]
    fn a_missing_plan_refuses_and_holds_nothing() {
        let fx = Fixture::with_script(
            r#"case "$*" in
              *get\ migrationplan*) echo 'Error from server (NotFound): migrationplans.apprafter.io "shop-1" not found' >&2
                exit 1 ;;
              *patch\ migrationplan.apprafter.io*) exit 0 ;;
            esac"#,
        );
        let sink = Arc::new(Recorder::default());
        let id = start_migration_approve_prepare(&fx.shell, form()).unwrap();
        let result = result_of(terminal(&fx.shell, id, &sink));
        assert_eq!(result["prepare"], "refused", "{result}");
        assert_eq!(
            result["why"],
            json!({ "why": "missing", "namespace": "shop", "name": "shop-1" }),
            "{result}"
        );
        assert!(result.get("plan").is_none(), "{result}");
        assert_eq!(fx.patches(), 0, "{runs:?}", runs = fx.runs());
    }

    /// `op_discard` leaves nothing runnable: a dismissed plan's execute is
    /// `plan_not_found`, and no patch ever ran (AC 1, without writes).
    #[test]
    fn discard_leaves_nothing_runnable() {
        let fx = Fixture::with_script(READY);
        let id = start_migration_approve_prepare(&fx.shell, form()).unwrap();
        let op_id = op_id_of(&prepared_view(&fx, id, &Arc::new(Recorder::default())));
        fx.shell.ops.discard(op_id);
        assert!(matches!(
            fx.shell.execute(op_id, Arc::new(Recorder::default())),
            Err(crate::errors::DesktopError::PlanNotFound { .. })
        ));
        assert_eq!(fx.patches(), 0, "{runs:?}", runs = fx.runs());
    }

    /// A retirement that lands inside the insert window discards the
    /// just-held id at once: the prepare ends cancelled and no runnable
    /// plan outlives its world (the Unpin pattern's window, this surface's
    /// own) (AC 1, retired ticket cannot execute).
    #[test]
    fn a_retirement_inside_the_insert_window_holds_nothing() {
        let fx = Fixture::with_script(READY);
        let sink = Arc::new(Recorder::default());
        let reads = Arc::clone(&fx.shell.reads);
        let hook: WindowHook = Arc::new(move || reads.close_foreground());
        let id = super::start_migration_approve_prepare_with(&fx.shell, form(), hook).unwrap();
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
    }

    /// A lock while the prepare reads run ends the read cancelled and holds
    /// no plan: a late ready review cannot outlive the lock (AC 1, locked
    /// ticket cannot create a runnable approval).
    #[test]
    fn a_lock_while_preparing_holds_no_plan() {
        let fx = Fixture::with_script(
            r#"case "$*" in
              *get\ migrationplan*) read _ < '{hold}' ;;
              *patch\ migrationplan.apprafter.io*) exit 0 ;;
            esac"#,
        );
        let sink = Arc::new(Recorder::default());
        let id = start_migration_approve_prepare(&fx.shell, form()).unwrap();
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
        assert_eq!(fx.patches(), 0, "{runs:?}", runs = fx.runs());
    }
}
