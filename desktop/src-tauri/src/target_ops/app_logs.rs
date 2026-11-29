// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The application-logs operation (D.6, WI-1065): `app logs` as one operation the
//! page follows (`op_subscribe`) and stops (`op_cancel`), over the EXISTING
//! operation lifecycle — the same foreground-ticket rules as
//! [`start_node_status`](super::start_node_status), the one operation manager, the
//! one reporter, no second registry and no page-owned read id.
//!
//! The real read is Core's own [`ClusterAccess::app_logs`] over a named target: the
//! exact named managed registration in the desktop's fixed `apps` visibility (the
//! list's own scope), the shared resolution and argv, the streamed `kubectl logs`
//! child. Its bytes cross as they arrive through the operation's one reporter
//! ([`OpEvent::Output`](apprafter_desktop_ipc::OpEvent::Output), distinct per
//! stream); the typed answer decides the operation's own terminal state — a typed
//! no-launch reason is a completed answer, distinct from a successful run that
//! streamed nothing; the child's own nonzero exit (or a signal) is the operation
//! FAILED, through the existing kubectl mapping (`apprafter::cluster::kubectl_failed`,
//! class and exit in the fields) — never a completed success; and a stop (the
//! page's `op_cancel`, a lock, a quit) ends the operation cancelled, the way every
//! read ends. Nothing here persists: no snapshot, no notification record, no file
//! but Core's own kubeconfig copy, which lives and dies with the access.
//!
//! The kubeconfig copy: Core's own [`ClusterAccess::open`] materialises it
//! owner-only in the runtime dir for THIS operation alone (a log stream may run
//! long; it borrows nothing from the shared pool), and the last clone's drop
//! removes it — the end of the operation is the end of the access.

use std::sync::Arc;

use apprafter_core::apps::{AppLogs, LogsEnd};
use apprafter_core::cluster::ClusterAccess;
use apprafter_core::{CoreError, CoreResult, Outcome, TargetRef, UiError};
use apprafter_desktop_ipc::OpId;

use crate::app::Shell;
use crate::ops::Executor;

/// The one `apps` AppProject this desktop reads (D.6): the CLI's own default —
/// `app list`'s fixed scope (`reads.rs`'s kind carries the same one), never a
/// caller-selectable filter.
const APPS_PROJECT: &str = "apps";

/// Stream the logs of one exact named registration on the named target (D.6,
/// WI-1065). Called from the SYNCHRONOUS command wrapper (as
/// [`start_node_status`](super::start_node_status) is): the foreground admission
/// ticket is captured and the operation registered in this one synchronous call —
/// no async gap between capture and registration — while the executor rechecks the
/// captured ticket BEFORE the tool context materializes, resolves the named target
/// against the store as it is then, opens Core's own [`ClusterAccess`] for it, and
/// runs the real read under the operation's own cancellation.
///
/// The typed answer's arms, as the operation's terminal facts ([`finish`]): a
/// refused start is a completed typed refusal; a finite child's own end is
/// completed only on a zero exit — a nonzero code or a signal fails the operation
/// through the existing kubectl mapping; the cancel's own end is the operation
/// cancelled. Every other Core error — a vanished target, no cluster, a missing
/// kubectl, a child that could not start — is the operation's terminal error,
/// whole.
#[allow(clippy::too_many_arguments)]
pub fn start_app_logs(
    shell: &Shell,
    target: String,
    registration: String,
    workload: Option<String>,
    pod: Option<String>,
    follow: bool,
    tail: i64,
    container: Option<String>,
) -> Result<OpId, UiError> {
    // The foreground admission ticket, captured synchronously (WI-813's
    // correction pass): a lock that closed and, if it reopened, reopened between
    // capture and execution rejects its own ticket in the executor; the startup
    // fence's exact refusal answers here, before any operation exists.
    let stamp = shell.reads.foreground_ticket().map_err(|why| match why {
        crate::read_registry::JoinError::Refused(refused) => refused,
        crate::read_registry::JoinError::Closed | crate::read_registry::JoinError::Stale => {
            crate::read_commands::closed(shell)
        }
    })?;
    let reads = Arc::clone(&shell.reads);
    let context = shell.tool_context_later();
    let title = format!("App logs · {registration}");
    let op_target = target.clone();
    let executor: Executor = Box::new(move |reporter, cancel| {
        // The captured ticket, rechecked BEFORE the tool context materializes
        // (as node status rechecks it), then the operation's own cancellation.
        if !reads.foreground_ticket_valid(stamp) {
            return Err(CoreError::Cancelled);
        }
        cancel.check()?;
        let ctx = context();
        cancel.check()?;
        // The named target, against the store as it is now — never the CLI's
        // default; a vanished one is Core's own TargetNotFound.
        let named = TargetRef::named(&ctx, &op_target)?;
        // Core's own open, B63's order: the store's privacy, the target's server,
        // kubectl, the cached kubeconfig — over an owned cleartext copy that lives
        // exactly as long as this access and is removed when the last clone drops
        // (the stream's end included). A cancel that landed while the store opened
        // gets no copy (B84).
        let access = ClusterAccess::open(&ctx, &named, cancel)?;
        // The real read (WI-1064): the exact registration GET, the shared
        // resolution and argv with every identity check BEFORE any child, the
        // streamed kubectl child over THIS access's copy — its bytes relayed as
        // they arrive, distinct per stream, nothing kept.
        let answer = access.app_logs(
            &registration,
            APPS_PROJECT,
            false,
            workload.as_deref(),
            pod.as_deref(),
            follow,
            tail,
            container.as_deref(),
            reporter,
            cancel,
        )?;
        finish(answer)
    });
    shell
        .start_read(title, Some(target), executor)
        .map_err(|e| e.to_ui())
}

/// The typed answer as the operation's terminal state: the typed distinctions
/// survive, and none of them reads as a success it is not.
///
/// - A refused start (`Refused`) is a COMPLETED typed answer — the typed no-launch
///   reason moves whole (`logs: refused`, `why: …`), distinct from a run that
///   streamed nothing: a successful empty stream is `logs: ran` with zero counts.
/// - The cancel's own end (`Stopped`: the page's `op_cancel`, a lock, a quit)
///   ends the operation CANCELLED, exactly like every read — the bytes it did
///   deliver were already relayed, and a stop never reads as the child's own end.
/// - The child's own nonzero exit — or a signal — FAILS the operation, through
///   the existing kubectl mapping (`cli_core::diagnose::kubectl_error`): the same
///   `apprafter::cluster::kubectl_failed` code, a nullable `exit`, and a `detail`
///   describing the exit or signal. Stderr has already crossed as `Output` events,
///   so the terminal error need not retain a second copy.
fn finish(answer: AppLogs) -> CoreResult<Outcome<serde_json::Value>> {
    match &answer {
        AppLogs::Ran {
            end: LogsEnd::Stopped { .. },
            ..
        } => return Err(CoreError::Cancelled),
        AppLogs::Ran {
            end: LogsEnd::Exited { exit, .. },
            workloads,
            ..
        } if !exit.is_some_and(|code| code == 0) => {
            let resource = workloads.join(", ");
            return Err(CoreError::from(cli_core::diagnose::kubectl_error(
                "logs", &resource, *exit, "",
            )));
        }
        _ => {}
    }
    Ok(Outcome::Completed {
        result: super::to_json(&answer),
    })
}

#[cfg(test)]
mod tests {
    use apprafter_core::apps::{LogsCounts, NoLogsRead};
    use apprafter_core::error::UiError;

    use super::*;

    /// The counts a test's two relayed lines stand for.
    fn counts() -> LogsCounts {
        LogsCounts {
            stdout_events: 1,
            stderr_events: 1,
            stdout_bytes: 17,
            stderr_bytes: 15,
        }
    }

    fn ran(end: LogsEnd) -> AppLogs {
        AppLogs::Ran {
            namespace: "demo-prod-ns".into(),
            workloads: vec!["web".into()],
            end,
        }
    }

    /// The completed answer's wire shape.
    fn result_of(outcome: Outcome<serde_json::Value>) -> serde_json::Value {
        match outcome {
            Outcome::Completed { result } => result,
            Outcome::Cancelled { .. } => panic!("a cancelled outcome has no result"),
        }
    }

    /// The typed error a failed child exit carries, whole.
    fn ui_of(error: CoreError) -> UiError {
        UiError::from(&error)
    }

    #[test]
    fn a_typed_no_launch_reason_is_a_completed_typed_answer() {
        let outcome = finish(AppLogs::Refused {
            why: NoLogsRead::Missing,
        })
        .unwrap();
        let result = result_of(outcome);
        assert_eq!(result["logs"], "refused", "{result}");
        assert_eq!(result["why"]["why"], "missing", "{result}");
    }

    #[test]
    fn a_zero_exit_is_completed_with_its_typed_facts() {
        let outcome = finish(ran(LogsEnd::Exited {
            exit: Some(0),
            counts: counts(),
        }))
        .unwrap();
        let result = result_of(outcome);
        // A successful run that streamed nothing is `ran` with its counts — never
        // the refusal's shape: the two completed answers stay distinct.
        assert_eq!(result["logs"], "ran", "{result}");
        assert_eq!(result["namespace"], "demo-prod-ns", "{result}");
        assert_eq!(result["workloads"], serde_json::json!(["web"]), "{result}");
        assert_eq!(result["end"]["end"], "exited", "{result}");
        assert_eq!(result["end"]["exit"], 0, "{result}");
        assert_eq!(result["end"]["counts"]["stdoutEvents"], 1, "{result}");
        assert_eq!(result["end"]["counts"]["stderrEvents"], 1, "{result}");
    }

    #[test]
    fn a_nonzero_exit_fails_the_operation_through_the_kubectl_mapping() {
        let error = finish(ran(LogsEnd::Exited {
            exit: Some(7),
            counts: counts(),
        }))
        .unwrap_err();
        // The operation FAILED — never a completed success: the existing
        // kubectl mapping's own code, with the exit code in its message.
        let ui = ui_of(error);
        assert_eq!(
            ui.code.as_deref(),
            Some("apprafter::cluster::kubectl_failed"),
            "{ui:?}"
        );
        assert!(ui.message.contains("exit Some(7)"), "{}", ui.message);
        // The mapping's fields: the class and the capped first line — no stderr
        // was held back from the stream, so the detail is the mapping's own end.
        assert_eq!(ui.fields["kind"], serde_json::json!("other"), "{ui:?}");
        assert_eq!(ui.fields.get("exit"), Some(&serde_json::json!(7)));
        assert_eq!(
            ui.fields["detail"],
            serde_json::json!("kubectl logs exited with code 7"),
            "{ui:?}"
        );
    }

    #[test]
    fn a_signalled_child_fails_the_operation_through_the_same_mapping() {
        let error = finish(ran(LogsEnd::Exited {
            exit: None,
            counts: counts(),
        }))
        .unwrap_err();
        let ui = ui_of(error);
        assert_eq!(ui.fields.get("exit"), Some(&serde_json::Value::Null));
        assert_eq!(
            ui.code.as_deref(),
            Some("apprafter::cluster::kubectl_failed"),
            "{ui:?}"
        );
        assert_eq!(
            ui.fields["detail"],
            serde_json::json!("kubectl was stopped by a signal"),
            "{ui:?}"
        );
    }

    #[test]
    fn the_cancel_s_own_end_ends_the_operation_cancelled_not_failed() {
        let stopped = ran(LogsEnd::Stopped {
            counts: counts(),
        });
        let error = finish(stopped).unwrap_err();
        assert!(matches!(error, CoreError::Cancelled), "{error:?}");
    }
}
