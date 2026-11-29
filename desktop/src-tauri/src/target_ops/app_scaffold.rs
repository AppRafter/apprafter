// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The Add wizard's LOCAL scaffold confirmation at the desktop (D.6, WI-1087): Core's
//! own [`apps::scaffold`] plan/generate held as ONE plan in the EXISTING operation
//! manager — the same lifecycle as every target plan. No second registry, no
//! page-owned write path: the review is registered ([`Shell::register_plan`]) and its
//! [`PlanView::op_id`] is the only way a byte is written (`op_execute` consumes the
//! plan exactly once and runs [`apps::scaffold::generate`] on the manager's own
//! thread). A cancel, a lock, a quit or the plan TTL drops the held plan before
//! anything runs — the manager's own rules, proved for this plan in
//! `app_scaffold_tests.rs`.
//!
//! Native-only, local-only, and independent from the cluster registration:
//!
//! * The write target is the caller's ONE selected folder, resolved through the
//!   page's typed-path rule ([`typed_folder`]): `~/` expanded against the context's
//!   home, a relative path refused by name — never resolved against the app's working
//!   directory. Every path inside stays under that folder by Core's own rules
//!   (no symlink escape, create-new manifest, reviewed-only gitignore suffix).
//! * The choices the page sends are CHOICES only — runtime slug, name, namespace,
//!   needs — judged by the shared registry ([`cli_core::scaffold`], the ONE copy the
//!   CLI's wizard reads). The manifest BODY is always Core's render: nothing outside
//!   Rust can hand a plan or content back (no `Deserialize` on the core's plan), and
//!   no arbitrary manifest body is accepted from the webview.
//! * The git origin is NOT taken from the webview: it is the selected checkout's
//!   OWN fact, read by the shipped bounded checkout-source read
//!   ([`checkout_source`]: three local, timeout-bounded `git` children, no network,
//!   the shell's learned tool search path) exactly where the page selected the
//!   project. A checkout that names no origin — or a git that cannot run — leaves
//!   the origin genuinely `None`, so the review's image ref is the placeholder,
//!   never a guess; the presentable form crosses, with no embedded login.
//! * Stale consent cannot run a late plan: a lock between the review and the
//!   execute drops the held plan in the manager's transition, and the executor
//!   rechecks the lock epoch it was planned in at entry (the [`crate::drafts`]
//!   epoch, WI-1084's shape) — a consent that went stale ends cancelled, never a
//!   write.
//! * No cluster anywhere: no `ClusterAccess`, no target, no store touch — the plan's
//!   `target` is `None` and the class is [`PlanClass::Bounded`] (a reviewed, bounded,
//!   create-new local change; no gesture, nothing destructive). A cancelled
//!   registration step leaves the generated file exactly as this step's outcome
//!   reported it: the two confirmations are separate.
//!
//! The outcomes are faithful and specific: the execute's answer is Core's own
//! [`LocalScaffoldGenerated`] as typed JSON — `done` (with the verified
//! `manifestContent` and the actual gitignore effect), `writtenButUnverified` (the
//! truthful partial: the file exists, nothing is deleted, the gitignore not
//! attempted) and `refused` (a re-checked fact changed: nothing was written). A
//! refusal at plan time is a typed [`LocalScaffoldRefusal`], and no plan is
//! registered at all; a cancel that landed before the generate is the operation's
//! own `Err(CoreError::Cancelled)`.
//!
//! NOT here, by scope: the command wrappers (a later integration step wires
//! them over these bodies), the reachable registration-wizard action and the
//! source/folder fields of the wizard UI, and the post-generate reinspection
//! through the ordinary selected-manifest read. The wire types this module
//! answers with live in desktop-ipc (WI-1089,
//! `apprafter_desktop_ipc::app_scaffold`) — the request, the held ready
//! answer, the typed refusals and the runtime-suggestions DTO, exported for
//! the TypeScript client there — re-used here under the same names, so this
//! module stays the native-only adapter those wrappers call.

use std::sync::Arc;

use apprafter_core::apps::scaffold::{
    generate, plan, GitignorePlan, LocalScaffoldChoices, LocalScaffoldGenerated, LocalScaffoldPlan,
    LocalScaffoldPrepared, LocalScaffoldReview,
};
use apprafter_core::apps::source::{checkout_source, CheckoutSource, GIT_READ_TIMEOUT};
use apprafter_core::{
    CancellationToken, ChangeAction, CoreError, CoreResult, Outcome, PlanClass, PlannedChange,
};
pub use apprafter_desktop_ipc::{
    ExtraWhy, HeldLocalScaffold, LocalScaffoldArgs, LocalScaffoldConfidence,
    LocalScaffoldDetection, LocalScaffoldPlanned, LocalScaffoldRefusal, LocalScaffoldRuntimeChoice,
    LocalScaffoldSuggestions,
};
use cli_core::scaffold::{
    defaults_for, detect_runtimes, parse_runtime_slug, Confidence, Runtime, KNOWN_NEEDS,
};

use crate::app::Shell;
use crate::errors::DesktopError;
use crate::ops::{Executor, PlanParts};

// The wire types — the request, the shell's one extra refusal arm, the whole
// refusal, the held ready answer and the planning answer — are owned by
// desktop-ipc (WI-1089, `apprafter_desktop_ipc::app_scaffold`), where the
// TypeScript export generates them, and re-used here under the same names
// (`pub use` above). Core's own `LocalScaffoldReview` is the wire's review and
// Core's own `LocalScaffoldGenerated` the execute's terminal answer: the
// review the confirm sheet shows and the bytes that land are the SAME type.

/// The consent fence, passed in by the caller: the command's dispatch
/// boundary captured it synchronously — before any blocking work was
/// scheduled — and every check below compares against THAT epoch, never a
/// freshly read one (the capture's own rules).
fn consent_stale(drafts: &crate::drafts::DraftStore, fence: crate::drafts::DraftEpoch) -> bool {
    drafts.epoch() != fence
}

/// The dispatch's original read admission, re-proven at every boundary the
/// answer crosses: the reservation the dispatch made for this id has not been
/// tripped (a `read_cancel`, a quit, a lock transition or a page reload
/// retires it), the ORIGINAL foreground stamp it captured still stands, and
/// the consent fence has not moved. A retired request is nobody's to answer —
/// the caller gives it up, and a plan it can no longer deliver is cancelled.
fn admission_retired(
    shell: &Shell,
    guard: &crate::read_requests::ReadGuard,
    fence: crate::drafts::DraftEpoch,
) -> bool {
    guard.cancelled()
        || !shell.reads.foreground_ticket_valid(guard.stamp())
        || consent_stale(&shell.drafts, fence)
}

/// A retired request's exact answer: a tripped reservation is the cancelled
/// end the page's own give-up is; a retired admission or a moved consent
/// fence is the lock's own refusal.
fn retired_answer(guard: &crate::read_requests::ReadGuard) -> DesktopError {
    if guard.cancelled() {
        CoreError::Cancelled.into()
    } else {
        DesktopError::Locked
    }
}

/// The dispatch's own claim on this id: `guard` is the proof the reservation
/// exists and is still the caller's. A claim without a reservation is an
/// honest internal refusal — the command owns nothing.
fn claimed(
    shell: &Shell,
    read_id: apprafter_desktop_ipc::ReadId,
) -> Result<crate::read_requests::ReadGuard, DesktopError> {
    shell
        .page_reads
        .guard(read_id)
        .ok_or_else(|| DesktopError::Internal("the read id is not an owned read".into()))
}

/// The selected folder must EXIST and be readable AS A DIRECTORY before the
/// detection means anything: `metadata().is_dir()` alone does not demonstrate
/// readability — the detection opens the directory and reads its entries, and
/// a permission wall or any other read failure is the same typed refusal —
/// Core's own `apprafter::io::error`, the OS's own kind and words — never the
/// blank fallback standing in for a folder that cannot actually be listed. A
/// real, readable directory is the only thing the blank fallback answers for.
fn readable_folder(dir: &std::path::Path) -> Result<(), DesktopError> {
    let refuse = |e: std::io::Error| {
        DesktopError::from(CoreError::Cli(cli_core::CliError::Io(std::io::Error::new(
            e.kind(),
            format!("the selected folder could not be read: {} ({e})", dir.display()),
        ))))
    };
    if !std::fs::metadata(dir).map_err(refuse)?.is_dir() {
        return Err(CoreError::Cli(cli_core::CliError::Io(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!("the selected folder is not a directory: {}", dir.display()),
        )))
        .into());
    }
    std::fs::read_dir(dir)
        .map_err(refuse)?
        .next()
        .transpose()
        .map_err(refuse)?;
    Ok(())
}

/// The runtime suggestions for the selected folder — the ONE shared detection
/// ([`detect_runtimes`]), the same facts `apprafter app scaffold` suggests from:
/// marker files → slugs → confidence, in the registry's stable order. Read-only
/// filesystem reads only: no shell-out, no network, no write. `fence` is the
/// consent epoch and `read_id` the page's owner id the command's dispatch
/// boundary captured and reserved synchronously, before this work was
/// scheduled: the original admission is re-proven at the entry and again
/// after the read — a `read_cancel`, a quit, a lock transition or a reload
/// that retired it, or a lock at any point since the dispatch, leaves the
/// answer refused, never an answer gathered in a period the caller has left.
/// A NONEXISTENT or unreadable folder is refused by name — the core's own
/// `apprafter::io::error`, distinctly from a real, readable directory that
/// holds nothing, which suggests the blank fallback (planning that is the
/// step that refuses by name
/// ([`NoLocalManifest::ProjectMissing`](apprafter_core::apps::scaffold::NoLocalManifest::ProjectMissing)));
/// a relative
/// or non-absolute folder is refused before anything is read
/// ([`DesktopError::RelativePath`]). Each answer is the wire DTO of the
/// detection's own facts — the slug the form sends back, the confidence as the
/// CLI's wizard words it, the marker that matched.
pub fn scaffold_runtime_suggestions(
    shell: &Shell,
    fence: crate::drafts::DraftEpoch,
    read_id: apprafter_desktop_ipc::ReadId,
    folder: &str,
) -> Result<Vec<LocalScaffoldDetection>, DesktopError> {
    let guard = claimed(shell, read_id)?;
    if admission_retired(shell, &guard, fence) {
        return Err(retired_answer(&guard));
    }
    let dir = super::typed_folder(shell, folder)?;
    readable_folder(&dir)?;
    let detected = detect_runtimes(&dir);
    if admission_retired(shell, &guard, fence) {
        return Err(retired_answer(&guard));
    }
    Ok(detected
        .into_iter()
        .map(|d| LocalScaffoldDetection {
            runtime: d.runtime.slug().to_string(),
            confidence: match d.confidence {
                Confidence::Fallback => LocalScaffoldConfidence::Fallback,
                Confidence::Low => LocalScaffoldConfidence::Low,
                Confidence::Medium => LocalScaffoldConfidence::Medium,
                Confidence::High => LocalScaffoldConfidence::High,
            },
            marker: d.marker,
        })
        .collect())
}

/// The source step's suggestions answer (WI-1089): the ONE shared detection of
/// the selected folder ([`scaffold_runtime_suggestions`]) beside the shared
/// registry's closed choices — every preset's slug and display wording, in the
/// picker's stable order ([`Runtime::ALL`] / [`defaults_for`]), and the closed
/// `--needs` set ([`KNOWN_NEEDS`]) — so the page's choices and the detection
/// come from one answer and can never drift apart. The same dispatch-captured
/// consent fence and read admission as the detection it wraps: a retired
/// request or a lock since the command arrived is refused, never a partial
/// answer.
pub fn local_scaffold_suggestions(
    shell: &Shell,
    fence: crate::drafts::DraftEpoch,
    read_id: apprafter_desktop_ipc::ReadId,
    folder: &str,
) -> Result<LocalScaffoldSuggestions, DesktopError> {
    let detected = scaffold_runtime_suggestions(shell, fence, read_id, folder)?;
    Ok(LocalScaffoldSuggestions {
        detected,
        runtimes: Runtime::ALL
            .iter()
            .map(|runtime| LocalScaffoldRuntimeChoice {
                runtime: runtime.slug().to_string(),
                display: defaults_for(*runtime).display.to_string(),
            })
            .collect(),
        needs: KNOWN_NEEDS.iter().map(|need| (*need).to_string()).collect(),
    })
}

/// Plan the local scaffold against ONE selected folder and HOLD it for `op_execute`
/// ([`plan_local_scaffold`]'s whole story): read-only, typed, and registered in the
/// existing manager so only its `op_id` can generate. A refusal registers nothing.
/// `fence` is the consent epoch and `read_id` the page's owner id the command's
/// dispatch boundary captured and reserved synchronously, before the prepare was
/// scheduled — the original admission is re-proven at the entry, after the git and
/// filesystem work, and after the plan's insertion (a plan it can no longer
/// deliver is cancelled, never left behind), and every check below — the
/// executor's entry check included — compares against THAT epoch.
pub fn plan_local_scaffold(
    shell: &Shell,
    fence: crate::drafts::DraftEpoch,
    read_id: apprafter_desktop_ipc::ReadId,
    args: LocalScaffoldArgs,
) -> Result<LocalScaffoldPlanned, DesktopError> {
    // The dispatch's own admission, re-proven before anything is read: a
    // request retired while it queued (a read_cancel, a quit, a lock
    // transition, a reload) is the cancelled end, a retired admission or a
    // moved consent fence the lock's own refusal.
    let guard = claimed(shell, read_id)?;
    if admission_retired(shell, &guard, fence) {
        return Err(retired_answer(&guard));
    }
    // The folder: the page's typed-path rule — `~/` expanded against the context's
    // home, a relative path refused by name. The selected project is the ONLY write
    // target; a relative path would resolve against the app's working directory,
    // which no window shows.
    let folder = super::typed_folder(shell, &args.folder)?;
    // The runtime: a slug the shared registry knows — the choices the page sends are
    // meant to come from this shell's own suggestions. Anything else is refused
    // before anything is read or probed.
    let runtime = match parse_runtime_slug(&args.runtime_slug) {
        Some(runtime) => runtime,
        None => {
            return Ok(LocalScaffoldPlanned::Refused {
                why: LocalScaffoldRefusal::UnknownRuntime {
                    why: ExtraWhy::UnknownRuntime,
                    slug: args.runtime_slug,
                    supported: Runtime::ALL.iter().map(|r| r.slug().to_string()).collect(),
                },
            })
        }
    };
    // The selected project's OWN origin, read by the shipped bounded checkout-source
    // read: three local, timeout-bounded `git` children over the tool context the
    // shell learned — no network, no shell-out of our own, and never a webview
    // input. An origin the checkout does not name (no git, no such remote, a blank
    // or ambiguous one) stays genuinely `None`: the review's image ref is the
    // placeholder, not a guess.
    let git_origin = match checkout_source(
        &shell.tool_context(),
        &folder,
        "origin",
        GIT_READ_TIMEOUT,
        &CancellationToken::new(),
    )? {
        CheckoutSource::Suggestion(said) => said.repo_url,
        CheckoutSource::Unavailable(_) => None,
    };
    // The choices, with that origin: the image ref derives exactly as the CLI's
    // scaffold derives it for the same checkout, and nothing else about the origin
    // crosses (the presentable form carries no embedded login).
    let choices = LocalScaffoldChoices {
        runtime,
        name: args.name,
        namespace: args.namespace,
        needs: args.needs,
        git_origin,
    };
    // Core's own read-only plan: the identity judged first, the destination's real
    // facts checked, the exact bytes rendered through the CLI's one template copy.
    // Nothing is written here; a cancel has nothing to cancel (no operation yet);
    // every refusal is a typed answer.
    let prepared = plan(&folder, &choices, &CancellationToken::new())?;
    // The reads answered — for the lock period they were admitted in. A retired
    // request (a read_cancel, a quit, a lock transition, a reload) or a moved
    // consent fence makes this answer nobody's: it is refused whole, no plan is
    // made of it, and the caller re-plans after unlock.
    if admission_retired(shell, &guard, fence) {
        return Err(retired_answer(&guard));
    }
    let held = match prepared {
        LocalScaffoldPrepared::Ready { plan } => *plan,
        LocalScaffoldPrepared::Refused { why } => {
            return Ok(LocalScaffoldPlanned::Refused {
                why: LocalScaffoldRefusal::Core(why),
            })
        }
    };
    let review = held.review.clone();
    let title = format!("Generate the local manifest of {}", review.name);
    let changes = vec![
        PlannedChange {
            kind: "LocalManifest".into(),
            object: review.destination.clone(),
            action: ChangeAction::Create,
            detail: Some(format!(
                "{} · port {} · app {} · namespace {}",
                review.runtime_display, review.port, review.name, review.namespace
            )),
        },
        gitignore_change(&review),
    ];
    // The held plan: Bounded (a reviewed create-new local change), no target (no
    // cluster anywhere), and the executor runs Core's `generate` ONCE — bound to
    // the reviewed folder, create-new at the reviewed destination, the
    // reviewed-only gitignore suffix — under the manager's cancellation. Its
    // first act is the consent fence, bound to the ORIGINAL admitted epoch (never
    // a freshly read one): a lock between the review and the execute drops the
    // held plan in the manager's transition, and this entry check closes the race
    // where the plan was registered while that transition was still in flight —
    // a stale consent ends cancelled, never a write.
    let payload: LocalScaffoldPlan = held;
    let drafts = Arc::clone(&shell.drafts);
    let executor: Executor = Box::new(move |_reporter, cancel| {
        if consent_stale(&drafts, fence) {
            return Err(CoreError::Cancelled);
        }
        finish(generate(&payload, cancel)?)
    });
    let mut parts = PlanParts::new(PlanClass::Bounded, title, "generate");
    parts.changes = changes;
    let view = shell.register_plan(parts, executor);
    // The insert window: a lock (or lock→unlock), a quit, a reload or a
    // read_cancel that landed while the plan was being registered leaves NO
    // held executable id behind — the just-registered plan is cancelled (it
    // cannot be delivered), spent, and the caller is told the truth: the
    // cancelled end for its own give-up, the lock's refusal for the rest. A
    // plan that IS delivered is bound to the consent fence alone: the
    // executor re-checks the epoch at entry and never the (by then dropped)
    // read guard, so the delivered preview stays confirmable on its own.
    if admission_retired(shell, &guard, fence) {
        shell.ops.cancel(view.op_id).ok();
        return Err(retired_answer(&guard));
    }
    Ok(LocalScaffoldPlanned::Ready {
        plan: Box::new(HeldLocalScaffold { view, review }),
    })
}

/// The reviewed `.gitignore` action as one plan row: the effect is named as it was
/// reviewed — an append only ever appends the one line to the file's end — and every
/// other state is named as the leave-it-alone fact it is.
fn gitignore_change(review: &LocalScaffoldReview) -> PlannedChange {
    let (action, detail) = match &review.gitignore {
        GitignorePlan::Append => (
            ChangeAction::Update,
            "append the one apprafter local line".to_string(),
        ),
        GitignorePlan::Keep => (
            ChangeAction::Keep,
            "the line is already there; nothing written".to_string(),
        ),
        GitignorePlan::Absent => (
            ChangeAction::Keep,
            "no .gitignore; none is created".to_string(),
        ),
        GitignorePlan::SkippedSymlink => (
            ChangeAction::Keep,
            "a symlink; not followed, nothing appended".to_string(),
        ),
        GitignorePlan::Unreadable { detail } => (
            ChangeAction::Keep,
            format!("could not be inspected ({detail}); nothing appended unreviewed"),
        ),
    };
    PlannedChange {
        kind: "Gitignore".into(),
        object: std::path::Path::new(&review.project)
            .join(".gitignore")
            .display()
            .to_string(),
        action,
        detail: Some(detail),
    }
}

/// The generate outcome as the operation's terminal answer, every arm faithful: a
/// completed typed result — `done`, `writtenButUnverified` or `refused` — so the
/// page reads the partial truth from the replay; the only `Err` is the cancel that
/// landed before any write, which ends the operation cancelled.
fn finish(generated: LocalScaffoldGenerated) -> CoreResult<Outcome<serde_json::Value>> {
    Ok(Outcome::Completed {
        result: super::to_json(&generated),
    })
}

#[cfg(test)]
#[path = "app_scaffold_tests.rs"]
mod tests;
