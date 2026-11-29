// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The application-open operation (D.6, WI-1070): the forward behind
//! `app open` as one operation the page follows (`op_subscribe`) and stops
//! (`op_cancel`), over the EXISTING operation lifecycle — the same
//! foreground-ticket rules as [`start_app_logs`](super::start_app_logs) and
//! [`start_node_status`](super::start_node_status), the one operation
//! manager, the one reporter, no second registry and no page-owned id.
//!
//! The real run is Core's own [`ClusterAccess::app_open`] over a named
//! target: the exact named managed registration in the desktop's fixed
//! `apps` visibility (the list's own scope), the CLI's refusal order and
//! Service/port rules unchanged, then a pinned loopback
//! `kubectl port-forward` child over THIS access's owned kubeconfig copy.
//! The child's output crosses as it arrives through the operation's one
//! reporter ([`OpEvent::Output`], distinct per stream) and stays text —
//! never parsed, never trusted. The ONE readiness fact crosses typed, as
//! [`OpEvent::Ready`] carrying Core's [`OpenReady`] whole: the numeric
//! loopback port the child actually bound and the namespace, Service,
//! workload and remote port it targets. No URL ever crosses IPC in either
//! direction — a page builds any address it wants from the typed fields,
//! and no opener permission is granted for it here. The fact is published
//! only through a gate that holds THIS operation's foreground admission:
//! at most one per run, only while the ticket still stands and the cancel
//! has not tripped, so a late callback can never attach a live-looking
//! link to a retired forward; the replay drops the fact the moment the
//! operation's terminal event lands, so a quick ready-then-exit leaves
//! nothing behind. A page that asked for the browser
//! (`openBrowser`, an explicit `true` — omitted or `false` is forward
//! only) has the ONE admitted fact open exactly its
//! [`ready_url`] — `http://localhost:<the validated numeric port>` —
//! through the injected launcher: a failed launch is one controlled
//! warning and the forward stays alive and ready; a suppressed fact
//! opens nothing, ever. The launcher is native
//! (`tauri-plugin-opener`, called from Rust — no webview URL argument,
//! no ACL change) and is injected, so no test starts a host browser.
//!
//! The typed answer decides the operation's own terminal state
//! ([`finish`]): a conditional refusal (missing registration, unhealthy
//! and uncovered, ambiguous Service, no port, no free local port, a
//! `0` local port) is a completed typed answer the page words — the
//! unhealthy arm names the fresh facts the page may acknowledge and
//! re-ask with ([`UnhealthyAck`], which Core re-checks against its own
//! fresh GET, so a stale ack cannot proceed); the cancel's kill (the
//! page's `op_cancel`, a lock, a quit) ends the operation CANCELLED and
//! the child's whole tree with it; the child's own nonzero exit or
//! signal — before readiness (the early failure) or after — FAILS the
//! operation through the existing kubectl mapping; and a readiness bound
//! that ran out on a child that readied nothing fails with its own
//! honest detail, distinct from both. Nothing here persists: no
//! snapshot, no notification record, no file but Core's own kubeconfig
//! copy, which lives and dies with the access.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use apprafter_core::apps::{AppOpen, ForwardEnd, OpenReady, UnhealthyAck};
use apprafter_core::cluster::ClusterAccess;
use apprafter_core::{CoreError, CoreResult, Event, Outcome, TargetRef, UiError};
use apprafter_desktop_ipc::OpId;

use crate::app::Shell;
use crate::ops::Executor;

/// The one `apps` AppProject this desktop reads (D.6): the CLI's own default —
/// `app list`'s fixed scope (`reads.rs`'s kind carries the same one, and
/// [`super::app_logs`] runs under it), never a caller-selectable filter.
const APPS_PROJECT: &str = "apps";

/// How long the forward's child has to name its loopback listener before the
/// watcher kills it (bounded readiness, WI-1070): generous for a cold cluster
/// reach, still finite — a silent child is killed, reaped and reported as the
/// typed `not_ready` end, never left running as a forward that might yet
/// happen. Core's probe window starts at the CLI default (8080) unless the
/// page named a `localPort` override; both are the caller's to override, and
/// Core refuses `0` and a full window itself.
const READY_TIMEOUT: Duration = Duration::from_secs(30);

/// What opens the ready session's browser: the ONE validated loopback URL in,
/// `false` when the launch failed. Injected — the production shell hands the
/// native opener plugin's launch; tests capture instead, and no OS browser is
/// ever started by a test (WI-1070, browser-on-ready).
pub type BrowserLaunch = Arc<dyn Fn(&str) -> bool + Send + Sync>;

/// The one fixed warning a failed launch reports: controlled text — the raw
/// launcher error stays out — and the forward it names is still alive, so the
/// typed ready fact's address remains usable by hand.
const BROWSER_OPEN_WARNING: &str = "The application's browser window could not be opened automatically. The forward is still running and its address stays usable.";

/// The ONE address a ready fact may launch: built from the validated numeric
/// loopback port alone — the port Core's own readiness rule confirmed bound —
/// never from tool output and never from an IPC argument.
fn ready_url(ready: &OpenReady) -> String {
    format!("http://localhost:{}", ready.local_port)
}

/// One ready callback's whole action (WI-1070, browser-on-ready): the gate
/// decides whether the fact crosses at all (the one fact, a live admission,
/// an untripped cancel); an admitted fact is reported typed first; and only
/// an operation that ASKED for the browser (`launch` present) then opens
/// exactly [`ready_url`] once — a failed launch is one controlled warning,
/// and the forward stays alive and ready either way. A suppressed fact
/// (second callback, retired admission, tripped cancel) launches nothing,
/// and a caller that never asked launches nothing — ever.
fn ready_arrived(
    gate: &ReadyGate,
    launch: Option<&BrowserLaunch>,
    reporter: &dyn apprafter_core::Reporter,
    ready: OpenReady,
) {
    let Some(ready) = gate.admits(ready) else {
        return;
    };
    reporter.report(Event::ForwardReady {
        ready: ready.clone(),
    });
    // Reporting can hand control to another thread that stops the forward or locks the
    // window. Admission for the event does not grant a later external browser launch.
    if let Some(launch) = launch.filter(|_| gate.still_live()) {
        let url = ready_url(&ready);
        if !launch(&url) {
            reporter.report(Event::Warning {
                message: BROWSER_OPEN_WARNING.into(),
            });
        }
    }
}

/// Open (forward) one exact named registration on the named target (D.6,
/// WI-1070). Called from the SYNCHRONOUS command wrapper (as
/// [`start_app_logs`](super::start_app_logs) is): the foreground admission
/// ticket is captured and the operation registered in this one synchronous
/// call — no async gap between capture and registration — while the executor
/// rechecks the captured ticket BEFORE the tool context materializes, resolves
/// the named target against the store as it is then, opens Core's own
/// [`ClusterAccess`] for it, and runs the real forward under the operation's
/// own cancellation.
///
/// `container_port` and `local_port` are the page's overrides, `None` meaning
/// the CLI's own defaults (the Service's first declared port; the 8080 probe
/// window) — Core decides, exactly as the CLI is held to. `ack` carries the
/// unhealthy facts a screen showed; Core honours it only if its own fresh GET
/// still reports exactly that pair.
///
/// `launch` is the browser-on-ready choice, made at the IPC boundary: `None`
/// (the page omitted or sent `false`) is forward only — the ready fact still
/// crosses typed and nothing is ever opened; `Some` is an explicit request,
/// and the one admitted ready fact then opens exactly its
/// [`ready_url`] once through the injected launcher, a failed launch reported
/// as one controlled warning with the forward left alive and ready. The
/// launcher never runs for a suppressed fact — a second callback, a retired
/// admission, a tripped cancel.
#[allow(clippy::too_many_arguments)]
pub fn start_app_open(
    shell: &Shell,
    target: String,
    registration: String,
    workload: Option<String>,
    container_port: Option<u16>,
    local_port: Option<u16>,
    ack: Option<UnhealthyAck>,
    launch: Option<BrowserLaunch>,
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
    let title = format!("App open · {registration}");
    let op_target = target.clone();
    let executor: Executor = Box::new(move |reporter, cancel| {
        // The captured ticket, rechecked BEFORE the tool context materializes
        // (as the logs operation rechecks it), then the operation's own
        // cancellation — a retired admission starts no child at all.
        if !reads.foreground_ticket_valid(stamp) {
            return Err(CoreError::Cancelled);
        }
        cancel.check()?;
        let ctx = context();
        cancel.check()?;
        // The named target, against the store as it is now — never the CLI's
        // default; a vanished one is Core's own TargetNotFound.
        let named = TargetRef::named(&ctx, &op_target)?;
        // Core's own open, B63's order, over an owned cleartext kubeconfig copy
        // that lives exactly as long as this access and is removed when the
        // last clone drops (the forward's end included).
        let access = ClusterAccess::open(&ctx, &named, cancel)?;
        // The readiness gate holds THIS operation's admission: the one ready
        // fact crosses only while the ticket still stands and the cancel has
        // not tripped — never after a lock retired the forward or the page
        // stopped it (WI-1070).
        let gate = ReadyGate::new(stamp, &reads, cancel);
        // The real run (WI-1069 round 2): the exact registration GET, the
        // CLI's refusal order, the pinned loopback argv, the child's pipes
        // relayed as they arrive, the typed ready fact at most once, bounded
        // readiness, the tree killed and reaped on the cancel. The one
        // admitted ready fact's whole action — typed report first, then the
        // requested browser on its validated loopback address, once — is
        // [`ready_arrived`]'s.
        let answer = access.app_open(
            &registration,
            APPS_PROJECT,
            false,
            workload.as_deref(),
            container_port,
            local_port,
            ack.as_ref(),
            READY_TIMEOUT,
            reporter,
            &|ready| ready_arrived(&gate, launch.as_ref(), reporter, ready),
            cancel,
        )?;
        finish(answer)
    });
    shell
        .start_read(title, Some(target), executor)
        .map_err(|e| e.to_ui())
}

/// The ONE readiness fact's gate (WI-1070): at most one publication per run,
/// and only while this operation's foreground admission still stands and its
/// cancel has not tripped. A callback that arrives after the lock retired the
/// forward, after the page stopped it, or twice for one run is dropped — a
/// retired forward is never revived with a live-looking link.
struct ReadyGate {
    readied: AtomicBool,
    stamp: u64,
    reads: Arc<crate::read_registry::Registry>,
    cancel: apprafter_core::CancellationToken,
}

impl ReadyGate {
    fn new(
        stamp: u64,
        reads: &Arc<crate::read_registry::Registry>,
        cancel: &apprafter_core::CancellationToken,
    ) -> Self {
        Self {
            readied: AtomicBool::new(false),
            stamp,
            reads: Arc::clone(reads),
            cancel: cancel.clone(),
        }
    }

    /// The fact to publish, if this callback is the one and the admission
    /// still stands; `None` for every later callback and every retired one.
    fn admits(&self, ready: OpenReady) -> Option<OpenReady> {
        if self.readied.swap(true, Ordering::SeqCst) {
            return None;
        }
        self.still_live().then_some(ready)
    }

    fn still_live(&self) -> bool {
        self.reads.foreground_ticket_valid(self.stamp) && !self.cancel.is_cancelled()
    }
}

/// What a readiness bound that found nothing says, as the terminal error's
/// own detail: the child was killed by the bound having readied nothing —
/// not stopped by the page, and never readied.
const NOT_READY_DETAIL: &str =
    "kubectl port-forward never named its loopback listener within the readiness bound";

/// The child's own end as the operation's failure, through the existing
/// kubectl mapping (`apprafter::cluster::kubectl_failed`): the exit (null for
/// a signal) and the first line of `stderr` — the relayed output is not
/// repeated here.
fn kubectl_forward_failed(service: &str, exit: Option<i32>, stderr: &str) -> CoreError {
    CoreError::from(cli_core::diagnose::kubectl_error(
        "port-forward",
        &format!("svc/{service}"),
        exit,
        stderr,
    ))
}

/// The typed answer as the operation's terminal state: the typed distinctions
/// survive, and none of them reads as a success it is not.
///
/// - A conditional refusal (`Refused`) is a COMPLETED typed answer — the typed
///   no-launch reason moves whole (`open: refused`, `why: …`), the unhealthy
///   arm carrying the fresh facts the page may acknowledge and re-ask with.
///   It is distinct from every run: nothing was launched, so no URL and no
///   ready fact ever existed for it.
/// - The cancel's own end (`Stopped`: the page's `op_cancel`, a lock, a quit)
///   ends the operation CANCELLED, exactly like every read — the child's whole
///   tree was killed, the port is closed, and a stop never reads as the
///   child's own end.
/// - The child's own nonzero exit — before readiness (the early failure) or
///   after — FAILS the operation through the existing kubectl mapping, the
///   exit in its fields; a signalled child fails the same way with a null
///   exit. Stderr has already crossed as `Output` events.
/// - The readiness bound ran out (`NotReady`): the child readied nothing and
///   was killed for it — FAILED with its own honest detail, distinct from
///   both the early exit and the stop.
/// - The child's own clean end after readiness (`Exited`, zero) completes the
///   operation with the typed facts whole (`open: forwarded`, the resolution,
///   the loopback port, the end) — the terminal event is the authority that
///   closes the link a ready fact once opened.
fn finish(answer: AppOpen) -> CoreResult<Outcome<serde_json::Value>> {
    match &answer {
        AppOpen::Forwarded {
            resolution, end, ..
        } => match end {
            ForwardEnd::Stopped { .. } => return Err(CoreError::Cancelled),
            ForwardEnd::Exited { exit, .. } if !exit.is_some_and(|code| code == 0) => {
                return Err(kubectl_forward_failed(&resolution.service.name, *exit, ""));
            }
            ForwardEnd::Failed { exit, .. } => {
                return Err(kubectl_forward_failed(&resolution.service.name, *exit, ""));
            }
            ForwardEnd::NotReady { .. } => {
                return Err(kubectl_forward_failed(
                    &resolution.service.name,
                    None,
                    NOT_READY_DETAIL,
                ));
            }
            _ => {}
        },
        _ => {}
    }
    Ok(Outcome::Completed {
        result: super::to_json(&answer),
    })
}

#[cfg(test)]
mod tests {
    use apprafter_core::apps::{LogsCounts, NoOpenRead, OpenResolution, ServiceInfo};
    use apprafter_core::error::UiError;
    use apprafter_core::CancellationToken;
    use std::sync::Arc;

    use super::*;

    /// The counts a test's relayed lines stand for (the forward's pipes).
    fn counts() -> LogsCounts {
        LogsCounts {
            stdout_events: 1,
            stderr_events: 1,
            stdout_bytes: 17,
            stderr_bytes: 15,
        }
    }

    /// The resolution a forwarded answer hangs off.
    fn resolution() -> OpenResolution {
        OpenResolution {
            namespace: "demo-prod-ns".into(),
            workload: "web".into(),
            service: ServiceInfo {
                name: "web".into(),
                ports: vec![80],
            },
            container_port: 80,
            sync: Some("Synced".into()),
            health: Some("Healthy".into()),
        }
    }

    fn forwarded(end: ForwardEnd) -> AppOpen {
        AppOpen::Forwarded {
            resolution: resolution(),
            local_port: 8080,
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

    /// The typed error a failed end carries, whole.
    fn ui_of(error: CoreError) -> UiError {
        UiError::from(&error)
    }

    #[test]
    fn a_conditional_refusal_is_a_completed_typed_answer() {
        let outcome = finish(AppOpen::Refused {
            why: NoOpenRead::Unhealthy {
                sync: Some("Synced".into()),
                health: Some("Degraded".into()),
            },
        })
        .unwrap();
        let result = result_of(outcome);
        assert_eq!(result["open"], "refused", "{result}");
        assert_eq!(result["why"]["why"], "unhealthy", "{result}");
        assert_eq!(result["why"]["health"], "Degraded", "{result}");
        // Nothing was launched: no local port, no end, no URL anywhere.
        assert!(
            result.get("localPort").is_none() && result.get("end").is_none(),
            "{result}"
        );
    }

    #[test]
    fn the_cancel_s_own_end_ends_the_operation_cancelled_not_failed() {
        let error = finish(forwarded(ForwardEnd::Stopped { counts: counts() })).unwrap_err();
        assert!(matches!(error, CoreError::Cancelled), "{error:?}");
    }

    /// A clean end after readiness completes with the typed facts whole: the
    /// terminal event — not the ready fact — is the authority on the link.
    #[test]
    fn a_zero_exit_after_readiness_completes_with_its_typed_facts() {
        let outcome = finish(forwarded(ForwardEnd::Exited {
            exit: Some(0),
            counts: counts(),
        }))
        .unwrap();
        let result = result_of(outcome);
        assert_eq!(result["open"], "forwarded", "{result}");
        assert_eq!(result["localPort"], 8080, "{result}");
        assert_eq!(
            result["resolution"]["namespace"], "demo-prod-ns",
            "{result}"
        );
        assert_eq!(result["resolution"]["service"]["name"], "web", "{result}");
        assert_eq!(result["end"]["end"], "exited", "{result}");
        assert_eq!(result["end"]["exit"], 0, "{result}");
    }

    #[test]
    fn a_nonzero_exit_after_readiness_fails_through_the_kubectl_mapping() {
        let error = finish(forwarded(ForwardEnd::Exited {
            exit: Some(7),
            counts: counts(),
        }))
        .unwrap_err();
        let ui = ui_of(error);
        assert_eq!(
            ui.code.as_deref(),
            Some("apprafter::cluster::kubectl_failed"),
            "{ui:?}"
        );
        assert!(ui.message.contains("exit Some(7)"), "{}", ui.message);
        assert_eq!(ui.fields["kind"], serde_json::json!("other"), "{ui:?}");
        assert_eq!(ui.fields.get("exit"), Some(&serde_json::json!(7)));
        assert_eq!(
            ui.fields["detail"],
            serde_json::json!("kubectl port-forward exited with code 7"),
            "{ui:?}"
        );
    }

    /// The early failure — the child's own end BEFORE any readiness — fails
    /// the operation the same way: the forward never existed, so no ready
    /// fact ever went out and no URL can be left behind.
    #[test]
    fn an_early_nonzero_exit_fails_the_operation_the_same_way() {
        let error = finish(forwarded(ForwardEnd::Failed {
            exit: Some(1),
            counts: counts(),
        }))
        .unwrap_err();
        let ui = ui_of(error);
        assert_eq!(
            ui.code.as_deref(),
            Some("apprafter::cluster::kubectl_failed"),
            "{ui:?}"
        );
        assert!(ui.message.contains("exit Some(1)"), "{}", ui.message);
        assert_eq!(
            ui.fields["detail"],
            serde_json::json!("kubectl port-forward exited with code 1"),
            "{ui:?}"
        );
    }

    #[test]
    fn a_signalled_child_fails_through_the_same_mapping() {
        let error = finish(forwarded(ForwardEnd::Failed {
            exit: None,
            counts: counts(),
        }))
        .unwrap_err();
        let ui = ui_of(error);
        assert_eq!(
            ui.code.as_deref(),
            Some("apprafter::cluster::kubectl_failed"),
            "{ui:?}"
        );
        assert!(ui.message.contains("exit None"), "{}", ui.message);
        assert_eq!(ui.fields.get("exit"), Some(&serde_json::Value::Null));
        assert_eq!(
            ui.fields["detail"],
            serde_json::json!("kubectl was stopped by a signal"),
            "{ui:?}"
        );
    }

    /// The readiness bound ran out on a child that readied nothing: FAILED,
    /// with its own honest detail — never the stop's answer, never an exit
    /// the child did not make.
    #[test]
    fn a_readiness_bound_that_found_nothing_fails_with_its_own_detail() {
        let error = finish(forwarded(ForwardEnd::NotReady { counts: counts() })).unwrap_err();
        let ui = ui_of(error);
        assert_eq!(
            ui.code.as_deref(),
            Some("apprafter::cluster::kubectl_failed"),
            "{ui:?}"
        );
        assert_eq!(
            ui.fields["detail"],
            serde_json::json!(NOT_READY_DETAIL),
            "{ui:?}"
        );
        assert!(
            !ui.message.contains("signal"),
            "the bound is not a signal: {ui:?}"
        );
    }

    // The readiness gate: the one fact crosses only for a live admission.

    /// A dispatcher the gate's registry never calls (the gate only reads
    /// admission and tickets, never starts a read).
    struct Refusing;

    impl crate::reads::Dispatcher for Refusing {
        fn read(
            &self,
            target: &str,
            _kind: crate::reads::ReadKind,
            _cancel: &CancellationToken,
        ) -> Result<crate::reads::ReadAnswer, Arc<CoreError>> {
            Err(Arc::new(CoreError::TargetNotFound {
                name: target.to_string(),
                available: Vec::new(),
            }))
        }
    }

    fn a_ready() -> OpenReady {
        OpenReady {
            local_port: 8080,
            namespace: "demo-prod-ns".into(),
            service: "web".into(),
            workload: "web".into(),
            container_port: 80,
        }
    }

    fn gate() -> (
        ReadyGate,
        Arc<crate::read_registry::Registry>,
        CancellationToken,
    ) {
        let reads = crate::read_registry::Registry::new(Arc::new(Refusing));
        let cancel = CancellationToken::new();
        let stamp = reads.foreground_ticket().unwrap();
        (ReadyGate::new(stamp, &reads, &cancel), reads, cancel)
    }

    #[test]
    fn the_first_ready_under_a_live_admission_is_admitted_exactly_once() {
        let (gate, _, _) = gate();
        assert!(gate.admits(a_ready()).is_some(), "the one fact crosses");
        assert!(
            gate.admits(a_ready()).is_none(),
            "a second callback is bounded out"
        );
    }

    /// A lock between the ready and its publication: the ticket the gate
    /// holds is rejected, and no live-looking link is attached to a forward
    /// the lock just retired (WI-1070).
    #[test]
    fn a_lock_that_closed_the_admission_refuses_the_ready_fact() {
        let (gate, reads, _) = gate();
        reads.close_foreground();
        assert!(
            gate.admits(a_ready()).is_none(),
            "a retired admission publishes nothing"
        );
        // Even reopened, the captured stamp is stale: still nothing.
        reads.resume_foreground();
        assert!(
            gate.admits(a_ready()).is_none(),
            "a stale stamp publishes nothing"
        );
    }

    #[test]
    fn a_cancelled_operation_refuses_the_ready_fact() {
        let (gate, _, cancel) = gate();
        cancel.cancel();
        assert!(
            gate.admits(a_ready()).is_none(),
            "a stopped forward publishes nothing"
        );
    }

    // Browser-on-ready (WI-1070 round 3): the one admitted fact's launch.

    /// What a launch was asked with: every URL, in order — even the calls a
    /// passing test forbids are recorded first.
    #[derive(Clone, Default)]
    struct Captured(Arc<std::sync::Mutex<Vec<(String, bool)>>>);

    impl Captured {
        /// A launcher that succeeds, recording what it was asked.
        fn launch(&self) -> BrowserLaunch {
            let seen = self.0.clone();
            Arc::new(move |url: &str| {
                seen.lock().unwrap().push((url.to_owned(), true));
                true
            })
        }

        /// A launcher that fails, recording that it was asked.
        fn failing(&self) -> BrowserLaunch {
            let seen = self.0.clone();
            Arc::new(move |url: &str| {
                seen.lock().unwrap().push((url.to_owned(), false));
                false
            })
        }

        fn asked(&self) -> Vec<String> {
            self.0
                .lock()
                .unwrap()
                .iter()
                .map(|(url, _)| url.clone())
                .collect()
        }
    }

    #[test]
    fn a_requested_ready_launches_its_validated_loopback_address_once() {
        let (gate, _, _) = gate();
        let reporter = apprafter_core::CollectReporter::new();
        let captured = Captured::default();
        let launch = captured.launch();
        ready_arrived(&gate, Some(&launch), &reporter, a_ready());
        // The address is the validated numeric port's alone — the whole URL,
        // nothing inferred from anywhere else.
        assert_eq!(captured.asked(), vec!["http://localhost:8080".to_string()]);
        // The typed fact crossed first and whole, and no warning followed.
        let events = reporter.take();
        assert!(
            matches!(
                events.as_slice(),
                [apprafter_core::Event::ForwardReady { .. }]
            ),
            "{events:?}"
        );
        // One callback, one launch: a second ready for the same run is
        // bounded out by the gate — nothing is opened again.
        ready_arrived(&gate, Some(&launch), &reporter, a_ready());
        assert_eq!(
            captured.asked(),
            vec!["http://localhost:8080".to_string()],
            "one ready opens only once"
        );
    }

    #[test]
    fn stop_during_ready_publication_suppresses_the_subsequent_browser_launch() {
        struct StopOnReady(CancellationToken);
        impl apprafter_core::Reporter for StopOnReady {
            fn report(&self, event: Event) {
                assert!(matches!(event, Event::ForwardReady { .. }));
                self.0.cancel();
            }
        }
        let (gate, _, cancel) = gate();
        let captured = Captured::default();
        ready_arrived(
            &gate,
            Some(&captured.launch()),
            &StopOnReady(cancel.clone()),
            a_ready(),
        );
        assert!(cancel.is_cancelled());
        assert!(captured.asked().is_empty());
    }

    /// Omitted or `false` (`launch: None`) reports the typed fact and never
    /// touches a browser: the forward is the whole answer.
    #[test]
    fn an_unrequested_ready_reports_the_typed_fact_and_launches_nothing() {
        let (gate, _, _) = gate();
        let reporter = apprafter_core::CollectReporter::new();
        let captured = Captured::default();
        ready_arrived(&gate, None, &reporter, a_ready());
        assert!(captured.asked().is_empty(), "{:?}", captured.asked());
        assert!(matches!(
            reporter.take().as_slice(),
            [apprafter_core::Event::ForwardReady { .. }]
        ));
    }

    /// A suppressed ready — a retired admission, a tripped cancel — neither
    /// reports nor launches: the browser can never ride a stale callback.
    #[test]
    fn a_suppressed_ready_never_launches() {
        let captured = Captured::default();
        // The admission retired before the fact arrived (a lock).
        {
            let (gate, reads, _) = gate();
            reads.close_foreground();
            let reporter = apprafter_core::CollectReporter::new();
            let launch = captured.launch();
            ready_arrived(&gate, Some(&launch), &reporter, a_ready());
            assert!(reporter.take().is_empty(), "the fact stays suppressed");
        }
        // The operation's own cancel tripped first (a stop).
        {
            let (gate, _, cancel) = gate();
            cancel.cancel();
            let reporter = apprafter_core::CollectReporter::new();
            let launch = captured.launch();
            ready_arrived(&gate, Some(&launch), &reporter, a_ready());
            assert!(reporter.take().is_empty(), "the fact stays suppressed");
        }
        assert!(
            captured.asked().is_empty(),
            "a suppressed fact opens nothing: {:?}",
            captured.asked()
        );
    }

    /// A failed launch is one controlled warning — no raw error, the ready
    /// fact standing — and the forward is untouched: the address stays
    /// usable by hand.
    #[test]
    fn a_failed_launch_warns_once_and_leaves_the_forward_alive() {
        let (gate, _, _) = gate();
        let reporter = apprafter_core::CollectReporter::new();
        let captured = Captured::default();
        let launch = captured.failing();
        ready_arrived(&gate, Some(&launch), &reporter, a_ready());
        assert_eq!(captured.asked().len(), 1, "the one launch attempt");
        let events = reporter.take();
        assert_eq!(events.len(), 2, "the typed fact, then the warning");
        assert!(matches!(
            events.first(),
            Some(apprafter_core::Event::ForwardReady { .. })
        ));
        let apprafter_core::Event::Warning { message } = &events[1] else {
            panic!("not a warning: {:?}", events[1])
        };
        assert_eq!(message, BROWSER_OPEN_WARNING, "{message}");
        // Controlled: the fixed sentence carries no raw launcher error.
        assert!(
            !message.contains("error") && !message.contains("Error"),
            "{message}"
        );
    }
}
