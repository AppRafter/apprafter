// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! Platform-scope MigrationPlan rejection prepare/execute (D.7, WI-1182):
//! native adapter over Core's `migration_reject_prepare` and
//! `migration_reject_execute`, requiring the OS gesture (`requires_gesture: true`)
//! and strictly refusing non-platform scopes even inside `apprafter-system`.

use std::sync::Arc;

use apprafter_core::cluster::ClusterAccess;
use apprafter_core::migration::{RejectPlanPayload, RejectPrepared};
use apprafter_core::{CancellationToken, CoreError, CoreResult, Outcome, Plan, TargetRef, UiError};
pub use apprafter_desktop_ipc::{MigrationRejectForm, MigrationRejectPrepared};
use apprafter_desktop_ipc::{OpId, PlanView};

use crate::app::Shell;
use crate::ops::{Executor, OperationManager, PlanParts};
use crate::read_registry::Registry;

pub(crate) type WindowHook = Arc<dyn Fn() + Send + Sync>;

const CONFIRM_VERB: &str = "reject";

fn hold_plan(
    ops: &Arc<OperationManager>,
    reads: &Arc<Registry>,
    stamp: u64,
    cancel: &CancellationToken,
    plan: Plan<RejectPlanPayload>,
    access: ClusterAccess,
    between_insert_and_check: &WindowHook,
) -> CoreResult<PlanView> {
    let parts = PlanParts {
        target: Some(plan.payload.target.name().to_owned()),
        changes: plan.changes.clone(),
        requires_gesture: true,
        ..PlanParts::new(plan.class, plan.title.clone(), CONFIRM_VERB)
    };
    let entry_reads = Arc::clone(reads);
    let exec: Executor = Box::new(move |_reporter, cancel| {
        if !entry_reads.foreground_ticket_valid(stamp) {
            return Err(CoreError::Cancelled);
        }
        let executed = access.migration_reject_execute(plan, cancel)?;
        Ok(Outcome::Completed {
            result: super::to_json(&executed),
        })
    });
    let view = ops.register_plan(parts, exec);
    between_insert_and_check();
    if !reads.foreground_ticket_valid(stamp) || cancel.check().is_err() {
        ops.discard(view.op_id);
        return Err(CoreError::Cancelled);
    }
    Ok(view)
}

/// Prepare a platform-scope MigrationPlan rejection review on the named target (WI-1182).
pub fn start_migration_reject_prepare(
    shell: &Shell,
    form: MigrationRejectForm,
) -> Result<OpId, UiError> {
    start_migration_reject_prepare_with(shell, form, Arc::new(|| {}))
}

fn start_migration_reject_prepare_with(
    shell: &Shell,
    form: MigrationRejectForm,
    between_insert_and_check: WindowHook,
) -> Result<OpId, UiError> {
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
    let title = format!("Reject migration plan · {name}");
    let listed = op_target.clone();
    let executor: Executor = Box::new(move |_reporter, cancel| {
        if !reads.foreground_ticket_valid(stamp) {
            return Err(CoreError::Cancelled);
        }
        cancel.check()?;
        let ctx = context();
        cancel.check()?;
        let named = TargetRef::named(&ctx, &op_target)?;
        let access = ClusterAccess::open(&ctx, &named, cancel)?;
        let prepared = access.migration_reject_prepare(&namespace, &name, cancel)?;
        let (detail, plan) = match prepared {
            RejectPrepared::Refused { why } => {
                return completed(MigrationRejectPrepared::Refused { why });
            }
            RejectPrepared::Ready { detail, plan } => (*detail, *plan),
        };
        if !reads.foreground_ticket_valid(stamp) {
            return Err(CoreError::Cancelled);
        }
        cancel.check()?;
        let view = hold_plan(
            &ops,
            &reads,
            stamp,
            cancel,
            plan,
            access,
            &between_insert_and_check,
        )?;
        completed(MigrationRejectPrepared::Ready { detail, plan: view })
    });
    shell
        .start_read(title, Some(listed), executor)
        .map_err(|e| e.to_ui())
}

fn completed(prepared: MigrationRejectPrepared) -> CoreResult<Outcome<serde_json::Value>> {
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

    use super::super::start_migration_reject_prepare;
    use super::{start_migration_reject_prepare_with, MigrationRejectForm, WindowHook};
    use crate::app::{Shell, ShellExtras};
    use crate::auth::FakeAuthenticator;
    use crate::env::ToolSearchPath;
    use crate::ops::{EventSink, SystemClock};
    use crate::settings::SettingsStore;

    const LONG: Duration = Duration::from_secs(20);

    fn form(ns: &str, name: &str) -> MigrationRejectForm {
        MigrationRejectForm {
            target: "prod".into(),
            namespace: ns.into(),
            name: name.into(),
        }
    }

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

    fn await_bounded(what: &str, ready: impl Fn() -> bool) {
        let deadline = Instant::now() + LONG;
        while !ready() {
            assert!(Instant::now() < deadline, "{what} never happened");
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    fn terminal(shell: &Shell, id: OpId, sink: &Arc<Recorder>) -> OpEvent {
        let replay = shell.ops.subscribe(id, sink.clone()).unwrap().replay;
        sink.0.lock().unwrap().splice(0..0, replay);
        await_bounded("operation ends", || {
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

    fn result_of(event: OpEvent) -> Value {
        match event {
            OpEvent::Finished {
                outcome: Outcome::Completed { result },
            } => result,
            other => panic!("not a completed end: {other:?}"),
        }
    }

    fn op_id_of(view: &Value) -> OpId {
        OpId(view["plan"]["opId"].as_u64().expect("plan opId"))
    }

    const PLAT_PLAN: &str = r#"{"apiVersion":"apprafter.io/v1alpha1","kind":"MigrationPlan","metadata":{"name":"platform-bump","namespace":"apprafter-system","uid":"uid-plat-1","resourceVersion":"420","creationTimestamp":"2026-10-16T09:00:00Z"},"spec":{"scope":{"type":"platform","platform":{"components":["cilium","cert-manager"]}},"trigger":{"type":"platform-upgrade","field":"spec.version","from":"0.2.1","to":"0.2.2","approvedSpecHash":"sha256:plat123"},"risks":{"classification":"requires-restart","classifications":["requires-restart"]},"changes":[{"type":"version-bump","field":"spec.version","classification":"requires-restart","severity":2,"from":"0.2.1","to":"0.2.2"}],"plan":[{"step":1,"action":"Drain and roll components","estimatedDuration":"3m","reversible":true}]},"status":{"phase":"pending-approval"}}"#;
    const APP_IN_SYSTEM: &str = r#"{"apiVersion":"apprafter.io/v1alpha1","kind":"MigrationPlan","metadata":{"name":"app-in-system","namespace":"apprafter-system","uid":"uid-app-sys","resourceVersion":"100","creationTimestamp":"2026-10-16T09:00:00Z"},"spec":{"scope":{"type":"application","application":{"ref":{"name":"shop","namespace":"shop"},"environment":"prod"}},"risks":{"classification":"breaking"}},"status":{"phase":"pending-approval"}}"#;
    const SC_IN_SYSTEM: &str = r#"{"apiVersion":"apprafter.io/v1alpha1","kind":"MigrationPlan","metadata":{"name":"sc-in-system","namespace":"apprafter-system","uid":"uid-sc-sys","resourceVersion":"101","creationTimestamp":"2026-10-16T09:00:00Z"},"spec":{"scope":{"type":"sourcecredential","sourceCredential":{"ref":{"name":"git-cred","namespace":"apprafter-system"}}},"risks":{"classification":"security-boundary"}},"status":{"phase":"pending-approval"}}"#;
    const UNNAMED_IN_SYSTEM: &str = r#"{"apiVersion":"apprafter.io/v1alpha1","kind":"MigrationPlan","metadata":{"name":"unnamed-in-system","namespace":"apprafter-system","uid":"uid-un-sys","resourceVersion":"102"},"spec":{"scope":{},"risks":{"classification":"breaking"}},"status":{"phase":"pending-approval"}}"#;
    const PLAT_REWRITTEN: &str = r#"{"apiVersion":"apprafter.io/v1alpha1","kind":"MigrationPlan","metadata":{"name":"platform-bump","namespace":"apprafter-system","uid":"uid-plat-1","resourceVersion":"421","creationTimestamp":"2026-10-16T09:00:00Z"},"spec":{"scope":{"type":"platform","platform":{"components":["cilium","cert-manager"]}},"risks":{"classification":"requires-restart"}},"status":{"phase":"pending-approval"}}"#;
    const PLAT_REJECTED: &str = r#"{"apiVersion":"apprafter.io/v1alpha1","kind":"MigrationPlan","metadata":{"name":"platform-bump","namespace":"apprafter-system","uid":"uid-plat-1","resourceVersion":"425","creationTimestamp":"2026-10-16T09:00:00Z"},"spec":{"scope":{"type":"platform","platform":{"components":["cilium","cert-manager"]}},"risks":{"classification":"requires-restart"}},"status":{"phase":"rejected"}}"#;

    const SCRIPT_ALL: &str = r#"case "$*" in
      *get\ migrationplan\ platform-bump\ -n\ apprafter-system*) echo '{PLAT_PLAN}' ;;
      *get\ migrationplan\ app-in-system\ -n\ apprafter-system*) echo '{APP_IN_SYSTEM}' ;;
      *get\ migrationplan\ sc-in-system\ -n\ apprafter-system*) echo '{SC_IN_SYSTEM}' ;;
      *get\ migrationplan\ unnamed-in-system\ -n\ apprafter-system*) echo '{UNNAMED_IN_SYSTEM}' ;;
      *get\ migrationplan*) echo 'Error from server (NotFound): migrationplans.apprafter.io "gone" not found' >&2
        exit 1 ;;
      *patch\ migrationplan.apprafter.io*) exit 0 ;;
    esac"#;

    struct Fixture {
        _root: cli_core::owner_only::TempDir,
        shell: Arc<Shell>,
        auth: Arc<FakeAuthenticator>,
        run_log: PathBuf,
    }

    impl Fixture {
        fn with_script(script: &str) -> Self {
            use std::os::unix::fs::PermissionsExt;

            let root = cli_core::owner_only::temp_dir("d7-reject-").unwrap();
            let bin = root.path().join("bin");
            std::fs::create_dir(&bin).unwrap();
            let run_log = root.path().join("kubectl-runs.log");
            let kubectl = bin.join("kubectl");
            let body = script
                .replace("{PLAT_PLAN}", PLAT_PLAN)
                .replace("{APP_IN_SYSTEM}", APP_IN_SYSTEM)
                .replace("{SC_IN_SYSTEM}", SC_IN_SYSTEM)
                .replace("{UNNAMED_IN_SYSTEM}", UNNAMED_IN_SYSTEM)
                .replace("{PLAT_REWRITTEN}", PLAT_REWRITTEN)
                .replace("{PLAT_REJECTED}", PLAT_REJECTED)
                .replace("{state}", &bin.join("get-count").display().to_string());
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

        fn patches(&self) -> usize {
            std::fs::read_to_string(&self.run_log)
                .unwrap_or_default()
                .lines()
                .filter(|line| line.contains("patch migrationplan.apprafter.io"))
                .count()
        }
    }

    #[test]
    fn platform_plan_rejects_after_os_gesture_and_surfaces_recorded() {
        let fix = Fixture::with_script(SCRIPT_ALL);
        let prep_sink = Arc::new(Recorder::default());
        let prep_id =
            start_migration_reject_prepare(&fix.shell, form("apprafter-system", "platform-bump"))
                .unwrap();
        let prep = result_of(terminal(&fix.shell, prep_id, &prep_sink));
        assert_eq!(prep["prepare"], json!("ready"), "{prep}");
        assert_eq!(prep["plan"]["gesture"], json!("os"), "{prep}");
        assert_eq!(fix.patches(), 0);

        let held_id = op_id_of(&prep);
        let exec_sink = Arc::new(Recorder::default());
        fix.shell.execute(held_id, exec_sink.clone()).unwrap();
        let out = result_of(terminal(&fix.shell, held_id, &exec_sink));
        assert_eq!(fix.auth.asked().len(), 1);
        assert_eq!(
            out,
            json!({
                "reject": "patched",
                "target": "prod",
                "namespace": "apprafter-system",
                "name": "platform-bump",
                "rejection": { "rejection": "recorded" },
            })
        );
        assert_eq!(fix.patches(), 1);
    }

    #[test]
    fn app_sourcecredential_and_unnamed_scopes_in_apprafter_system_hold_nothing_and_patch_zero() {
        let fix = Fixture::with_script(SCRIPT_ALL);
        for (name, expected_scope) in [
            ("app-in-system", Some("application")),
            ("sc-in-system", Some("sourcecredential")),
            ("unnamed-in-system", None),
        ] {
            let prep_sink = Arc::new(Recorder::default());
            let prep_id =
                start_migration_reject_prepare(&fix.shell, form("apprafter-system", name)).unwrap();
            let prep = result_of(terminal(&fix.shell, prep_id, &prep_sink));
            assert_eq!(prep["prepare"], json!("refused"), "{name}: {prep}");
            assert_eq!(prep["why"]["why"], json!("unsupported_scope"), "{prep}");
            if let Some(scope) = expected_scope {
                assert_eq!(prep["why"]["observedScope"], json!(scope));
            } else {
                assert!(prep["why"].get("observedScope").is_none(), "{prep}");
            }
            assert!(prep.get("plan").is_none());
        }
        assert_eq!(fix.patches(), 0);
    }

    #[test]
    fn forbidden_patch_denial_surfaces_kind_without_stderr_leak() {
        let script = r#"case "$*" in
          *get\ migrationplan\ platform-bump\ -n\ apprafter-system*) echo '{PLAT_PLAN}' ;;
          *patch\ migrationplan.apprafter.io*)
            echo 'Error from server (Forbidden): secret-raw-webhook-token-leak-test' >&2
            exit 1 ;;
        esac"#;
        let fix = Fixture::with_script(script);
        let prep_sink = Arc::new(Recorder::default());
        let prep_id =
            start_migration_reject_prepare(&fix.shell, form("apprafter-system", "platform-bump"))
                .unwrap();
        let prep = result_of(terminal(&fix.shell, prep_id, &prep_sink));
        let held_id = op_id_of(&prep);
        let exec_sink = Arc::new(Recorder::default());
        fix.shell.execute(held_id, exec_sink.clone()).unwrap();
        let out = result_of(terminal(&fix.shell, held_id, &exec_sink));
        assert_eq!(fix.auth.asked().len(), 1);
        assert_eq!(
            out,
            json!({
                "reject": "patched",
                "target": "prod",
                "namespace": "apprafter-system",
                "name": "platform-bump",
                "rejection": { "rejection": "refused", "kind": "forbidden" },
            })
        );
        assert!(!out
            .to_string()
            .contains("secret-raw-webhook-token-leak-test"));
        assert_eq!(fix.patches(), 1);
    }

    #[test]
    fn moved_rv_between_review_and_confirm_refuses_no_longer_as_reviewed_with_zero_patches() {
        let script = r#"
count=0
[ -f '{state}' ] && read -r count < '{state}'
case "$*" in
  *get\ migrationplan\ platform-bump\ -n\ apprafter-system*)
    count=$((count + 1))
    printf '%s\n' "$count" > '{state}'
    if [ "$count" -eq 1 ]; then echo '{PLAT_PLAN}'; else echo '{PLAT_REWRITTEN}'; fi
    ;;
  *patch\ migrationplan.apprafter.io*) exit 0 ;;
esac"#;
        let fix = Fixture::with_script(script);
        let prep_sink = Arc::new(Recorder::default());
        let prep_id =
            start_migration_reject_prepare(&fix.shell, form("apprafter-system", "platform-bump"))
                .unwrap();
        let prep = result_of(terminal(&fix.shell, prep_id, &prep_sink));
        let held_id = op_id_of(&prep);
        let exec_sink = Arc::new(Recorder::default());
        fix.shell.execute(held_id, exec_sink.clone()).unwrap();
        let out = result_of(terminal(&fix.shell, held_id, &exec_sink));
        assert_eq!(fix.auth.asked().len(), 1);
        assert_eq!(
            out,
            json!({
                "reject": "refused",
                "why": {
                    "refused": "no_longer_as_reviewed",
                    "namespace": "apprafter-system",
                    "name": "platform-bump",
                },
            })
        );
        assert_eq!(fix.patches(), 0);
    }

    #[test]
    fn lost_reply_reads_back_once_and_lock_window_discards_plan() {
        let script = r#"
count=0
[ -f '{state}' ] && read -r count < '{state}'
case "$*" in
  *get\ migrationplan\ platform-bump\ -n\ apprafter-system*)
    count=$((count + 1))
    printf '%s\n' "$count" > '{state}'
    if [ "$count" -le 2 ]; then echo '{PLAT_PLAN}'; else echo '{PLAT_REJECTED}'; fi
    ;;
  *patch\ migrationplan.apprafter.io*)
    echo 'error: connection reset by peer' >&2
    exit 1 ;;
esac"#;
        let fix = Fixture::with_script(script);
        let prep_sink = Arc::new(Recorder::default());
        let prep_id =
            start_migration_reject_prepare(&fix.shell, form("apprafter-system", "platform-bump"))
                .unwrap();
        let prep = result_of(terminal(&fix.shell, prep_id, &prep_sink));
        let held_id = op_id_of(&prep);
        let exec_sink = Arc::new(Recorder::default());
        fix.shell.execute(held_id, exec_sink.clone()).unwrap();
        let out = result_of(terminal(&fix.shell, held_id, &exec_sink));
        assert_eq!(fix.auth.asked().len(), 1);
        assert_eq!(
            out,
            json!({
                "reject": "patched",
                "target": "prod",
                "namespace": "apprafter-system",
                "name": "platform-bump",
                "rejection": { "rejection": "unknown", "observedPhase": "rejected" },
            })
        );
        assert_eq!(fix.patches(), 1);

        // Lock window between insert and re-check discards the just-held plan.
        let fix2 = Fixture::with_script(SCRIPT_ALL);
        let reads = Arc::clone(&fix2.shell.reads);
        let hook: WindowHook = Arc::new(move || {
            reads.close_foreground();
        });
        let prep_sink2 = Arc::new(Recorder::default());
        let prep_id2 = start_migration_reject_prepare_with(
            &fix2.shell,
            form("apprafter-system", "platform-bump"),
            hook,
        )
        .unwrap();
        let ev = terminal(&fix2.shell, prep_id2, &prep_sink2);
        assert!(
            matches!(
                ev,
                OpEvent::Finished {
                    outcome: Outcome::Cancelled { .. }
                }
            ),
            "{ev:?}"
        );
        assert!(matches!(
            fix2.shell
                .execute(OpId(prep_id2.0 + 1), Arc::new(Recorder::default())),
            Err(crate::errors::DesktopError::PlanNotFound { .. })
        ));
        assert_eq!(fix2.patches(), 0);
    }
}
