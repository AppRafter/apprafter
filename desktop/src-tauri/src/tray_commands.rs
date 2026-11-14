// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The tray IPC commands' bodies (WI-951): `tray_info`'s cache-only
//! answer and `tray_notice_reply`'s truthful settlement.
//!
//! `tray_info` reads the delivery's exposed capability and the bound
//! coordinator's Notice-stage request — cached facts only, no probe, no
//! store, no filesystem; an absent backend answers the truthful
//! `Unknown`, an absent coordinator answers no notice.
//!
//! `tray_notice_reply` never fabricates authority: the raw wire id
//! converts to a token only through the coordinator's current-retention
//! match, a Continue reserves synchronously (before any IO) and then its
//! reply observes the ONE admitted write's actual outcome guard-free —
//! success answers, a failed write is a retryable safe error, and a
//! request that lost currency (cancelled, invalidated, stopped) is
//! refused without claiming a rollback or a success. A Cancel stays
//! callable the whole time the first reply waits, including inside the
//! Persisting window where the cached read is absent. Every state change
//! a reply drives publishes the payloadless hint through the app's
//! existing emit, outside all guards. No raw error, path, store or
//! target datum ever reaches these answers.

use apprafter_core::UiError;
use apprafter_desktop_ipc::errors;
use apprafter_desktop_ipc::{TrayCloseNotice, TrayInfo, TrayNoticeChoice, TrayNoticeRegistration};
use tauri::{AppHandle, Runtime};

use crate::app::{self, Shell};
use crate::tray::close_core::policy::runtime::{ContinueReceipt, ReplyAdmission, WriteOutcome};

/// The cache-only tray answer (WI-951): the delivery's exposed capability
/// plus the bound coordinator's pending request. Both are cached reads
/// under their own brief guards — nonblocking in every state, locked or
/// not; an unbound coordinator means the close flow never activated, and
/// the truthful answer is no notice.
pub(crate) fn tray_info(shell: &Shell) -> TrayInfo {
    TrayInfo {
        capability: shell.tray_handle().capability(),
        close_notice: shell
            .close_coordinator()
            .as_ref()
            .and_then(|coordinator| coordinator.pending_request())
            .map(|request_id| TrayCloseNotice { request_id }),
    }
}

/// A request that matches nothing the leaf currently retains: the notice
/// is gone (answered, cancelled, invalidated or never existed). Codeless
/// on purpose: there is no action to map — the page re-reads `tray_info`
/// and drops its local state.
fn no_longer_pending() -> UiError {
    UiError {
        code: None,
        message: "this close notice is no longer pending".to_string(),
        help: None,
        causes: Vec::new(),
        fields: Default::default(),
    }
}

/// The close flow cannot take an answer here: no coordinator is bound,
/// its executor is not running, or the admitted submission was lost
/// before the job could run. The request's fate is unchanged.
fn not_active() -> UiError {
    UiError {
        code: None,
        message: "the close notice flow is not active; the request was left unchanged".to_string(),
        help: None,
        causes: Vec::new(),
        fields: Default::default(),
    }
}

/// The acknowledged write failed: the same-token notice is retryable, and
/// the existing settings-IO code is exactly what the wire already means
/// by "the settings could not be written".
fn save_failed() -> UiError {
    UiError {
        code: Some(errors::SETTINGS_IO.to_string()),
        message: "the close-to-tray preference was not saved; try again".to_string(),
        help: None,
        causes: Vec::new(),
        fields: Default::default(),
    }
}

/// The one admitted write is still settling: nothing was submitted for
/// this duplicate, and the honest answer is to retry later, not to claim
/// an outcome.
fn still_settling() -> UiError {
    UiError {
        code: None,
        message: "another close notice reply is still settling; try again".to_string(),
        help: None,
        causes: Vec::new(),
        fields: Default::default(),
    }
}

/// The readiness handshake belongs to the MAIN page only (WI-953): the
/// mounted Notice consumer lives in the main window, so a readiness call
/// from any other webview is refused before the leaf is asked anything.
pub(crate) fn main_only() -> UiError {
    UiError {
        code: None,
        message: "the close-notice readiness belongs to the main window".to_string(),
        help: None,
        causes: Vec::new(),
        fields: Default::default(),
    }
}

/// A terminal leaf (the app's quit, or a checked counter's exhaustion)
/// refuses readiness fail-closed (WI-953); the same codeless safe words
/// cover the whole refusal class — there is no action to map, and the
/// page never learns whether the shell quit or a counter ran out.
fn readiness_unavailable() -> UiError {
    UiError {
        code: None,
        message: "close-notice readiness is not available; try again".to_string(),
        help: None,
        causes: Vec::new(),
        fields: Default::default(),
    }
}

/// The named registration cannot become ready: it is not the one current
/// registration of the current page generation, or the leaf is terminal
/// (WI-953). Nothing changed; a stale or foreign id grants no authority.
fn readiness_not_accepted() -> UiError {
    UiError {
        code: None,
        message: "the readiness announcement was not accepted".to_string(),
        help: None,
        causes: Vec::new(),
        fields: Default::default(),
    }
}

/// The mounted Notice consumer asks for its readiness registration
/// (WI-953): the shell's ONE close leaf mints the fresh, never-reused id
/// and — atomically under the same guard — retires any earlier
/// registration's outstanding close authority. The payloadless hint is
/// emitted outside every guard only when a live pipeline was really
/// killed. No wait, no IO, nothing foreign under the leaf's guard.
pub(crate) fn prepare<R: Runtime>(
    app: &AppHandle<R>,
    shell: &Shell,
) -> Result<TrayNoticeRegistration, UiError> {
    let (registration, transition) = shell
        .close_leaf()
        .prepare_registration()
        .map_err(|_| readiness_unavailable())?;
    if transition.pipeline_killed {
        app::emit_tray_changed(app);
    }
    Ok(TrayNoticeRegistration(registration))
}

/// The mounted consumer announces readiness (WI-953): only the one
/// current registration of the current generation can become ready; a
/// stale, revoked, retired or terminal id is refused without mutation
/// and without ever altering a successor. Answered while locked: the
/// consumer lives outside the lock gate.
pub(crate) fn ready(shell: &Shell, registration: u32) -> Result<(), UiError> {
    if shell.close_leaf().ready_registration(registration) {
        Ok(())
    } else {
        Err(readiness_not_accepted())
    }
}

/// Retires the named registration's readiness episode (WI-953): a match
/// with the current id removes it and invalidates the outstanding close
/// pipeline under the same guard; any other id is a truthful no-op that
/// cannot harm a successor. Idempotently `Ok` in both cases; the hint is
/// emitted outside every guard only for an actual pipeline invalidation.
pub(crate) fn revoke<R: Runtime>(app: &AppHandle<R>, shell: &Shell, registration: u32) {
    let transition = shell.close_leaf().revoke_registration(registration);
    if transition.pipeline_killed {
        app::emit_tray_changed(app);
    }
}

/// One reply's whole truthful settlement (WI-951). Runs on the async
/// runtime's blocking pool: the wait for the admitted write's outcome
/// parks this pool thread on the slot's condvar with no deadline — a real
/// settings write carries no invented wall-time promise — and holds no
/// leaf, coordinator or mailbox guard while it waits, so Cancel, settings
/// loss and Quit stay reachable and the UI thread never blocks.
pub(crate) fn reply<R: Runtime>(
    app: &AppHandle<R>,
    shell: &Shell,
    request_id: u32,
    choice: TrayNoticeChoice,
) -> Result<(), UiError> {
    let Some(coordinator) = shell.close_coordinator() else {
        return Err(not_active());
    };
    let Some(token) = coordinator.notice_for_request(request_id) else {
        return Err(no_longer_pending());
    };
    match choice {
        TrayNoticeChoice::Cancel => {
            if coordinator.cancel(token) {
                // The request is dismissed: the page hears the payloadless
                // hint outside every guard and re-reads tray_info. A
                // cancelled but already-admitted write is not claimed as
                // rolled back — the core owns that truth, not this answer.
                app::emit_tray_changed(app);
                Ok(())
            } else {
                Err(no_longer_pending())
            }
        }
        TrayNoticeChoice::Continue => match coordinator.continue_reply(request_id) {
            ReplyAdmission::Admitted(slot) | ReplyAdmission::Duplicate(slot) => {
                // The guard-free wait for the ONE admitted write's actual
                // outcome: admission alone never dismisses the page's
                // notice, and an asynchronous store failure is never lost.
                let outcome = slot.wait();
                // The notice's lifecycle settled — consumed, retried or
                // carried into the hide path: the page hears it once,
                // outside every guard.
                app::emit_tray_changed(app);
                match outcome {
                    WriteOutcome::Succeeded => Ok(()),
                    WriteOutcome::Failed => Err(save_failed()),
                    // The request lost currency before or at the write's
                    // settlement, or the flow stopped underneath it: no
                    // rollback is claimed for an admitted write, and no
                    // success for a write that never ran.
                    WriteOutcome::Superseded | WriteOutcome::Detached => Err(no_longer_pending()),
                }
            }
            ReplyAdmission::Refused(receipt) => Err(match receipt {
                ContinueReceipt::Busy => still_settling(),
                ContinueReceipt::Lost | ContinueReceipt::NotRunning => not_active(),
                // Dead: stale, foreign, cancelled, terminal or already
                // carried past the Notice stage. AlreadyAccepted without
                // its slot: the write settled long ago. Quit: the flow
                // granted its quit. In every case the request is no
                // longer pending.
                _ => no_longer_pending(),
            }),
        },
    }
}

#[cfg(test)]
#[path = "tray_commands_tests.rs"]
mod tests;
