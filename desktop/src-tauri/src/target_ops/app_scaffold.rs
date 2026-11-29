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
//! NOT here, by scope: the command wrappers and the command registry/TS (a later
//! integration item wires them over these bodies), the reachable registration-wizard
//! action and the source/folder fields of the wizard UI, and the post-generate
//! reinspection through the ordinary selected-manifest read. This module is the
//! native-only adapter those wrappers will call.

use std::sync::Arc;

use apprafter_core::apps::scaffold::{
    generate, plan, GitignorePlan, LocalScaffoldChoices, LocalScaffoldGenerated, LocalScaffoldPlan,
    LocalScaffoldPrepared, LocalScaffoldReview, NoLocalManifest,
};
use apprafter_core::apps::source::{checkout_source, CheckoutSource, GIT_READ_TIMEOUT};
use apprafter_core::{
    CancellationToken, ChangeAction, CoreError, CoreResult, Outcome, PlanClass, PlannedChange,
};
use apprafter_desktop_ipc::PlanView;
use cli_core::scaffold::{detect_runtimes, parse_runtime_slug, Detection, Runtime};
use serde::Serialize;

use crate::app::Shell;
use crate::errors::DesktopError;
use crate::ops::{Executor, PlanParts};

/// The Add wizard's local-scaffold request, as the page's wizard state holds it:
/// the selected folder plus CHOICES only. The manifest body, the destination paths
/// and the gitignore effect are never inputs — Core renders and binds them.
#[derive(Debug, Clone)]
pub struct LocalScaffoldArgs {
    /// The selected project folder, as the page holds it (`~/` allowed).
    pub folder: String,
    /// A runtime slug from the shared registry (the suggestions' slugs).
    pub runtime_slug: String,
    /// `metadata.name` — DNS-1123 (judged by Core, before anything renders).
    pub name: String,
    /// `metadata.namespace` — DNS-1123 (judged by Core).
    pub namespace: String,
    /// `--needs` kinds from the closed launch set (judged by Core).
    pub needs: Vec<String>,
}

/// The one `why` value only this adapter can refuse with: a slug the shared
/// registry does not know. Every other refusal is Core's own [`NoLocalManifest`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ExtraWhy {
    /// The runtime slug is not one the shared registry knows.
    UnknownRuntime,
}

/// Why no local plan exists, as the caller words each arm its own way. Shaped so
/// every arm carries the core's own `why` key: the adapter's one extra arm names
/// itself `unknown_runtime` (the page's choices must come from
/// [`scaffold_runtime_suggestions`]), the rest are Core's typed refusals moved whole.
#[derive(Debug, Clone, Serialize)]
#[serde(untagged)]
pub enum LocalScaffoldRefusal {
    /// The runtime slug is not one the shared registry knows. Nothing was read.
    UnknownRuntime {
        /// `unknown_runtime`.
        why: ExtraWhy,
        /// The slug that failed.
        slug: String,
        /// The slugs the shared registry knows.
        supported: Vec<String>,
    },
    /// Core's own typed refusal ([`NoLocalManifest`]): the identity, the destination's
    /// facts or the render. Nothing was written, and no plan was registered.
    Core(NoLocalManifest),
}

/// A READY local scaffold, held: the plan view whose `op_id` is the ONLY way to
/// generate, plus the typed review the confirm sheet shows (the exact bytes, the
/// runtime facts, the reviewed gitignore effect).
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HeldLocalScaffold {
    /// The held plan: `op_execute` once, on this id, or nothing is written.
    pub view: PlanView,
    /// The reviewed facts ([`LocalScaffoldReview`]): the project, the exact
    /// destination, the exact bytes, runtime/name/namespace/port and the reviewed
    /// `.gitignore` action.
    pub review: LocalScaffoldReview,
}

/// What planning answered: a held, inspectable plan — or a typed refusal, with no
/// plan registered and nothing touched.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "scaffold", rename_all = "snake_case")]
pub enum LocalScaffoldPlanned {
    /// Every check passed; the exact effects are inspectable; nothing is written
    /// until the view's `op_id` is executed.
    Ready {
        /// The held plan and its review.
        plan: Box<HeldLocalScaffold>,
    },
    /// Refused before any plan existed ([`LocalScaffoldRefusal`]); the project was
    /// not touched.
    Refused {
        /// The typed why.
        why: LocalScaffoldRefusal,
    },
}

/// True when the app locked — or locked and unlocked — since `fence` was
/// admitted at the door: the lock epoch moved on ([`crate::drafts`], every lock
/// moves it), so what the reads saw belongs to a lock period the caller is no
/// longer in. The answer is nobody's to keep (WI-1084's admission shape): the
/// caller re-plans after unlock.
fn consent_stale(drafts: &crate::drafts::DraftStore, fence: crate::drafts::DraftEpoch) -> bool {
    drafts.epoch() != fence
}

/// The runtime suggestions for the selected folder — the ONE shared detection
/// ([`detect_runtimes`]), the same facts `apprafter app scaffold` suggests from:
/// marker files → slugs → confidence, in the registry's stable order. Read-only
/// filesystem reads only: no shell-out, no network, no write. The consent fence
/// is admitted at the door, before any filesystem work: a lock during the
/// detection leaves the answer refused ([`DesktopError::Locked`]), never an
/// answer gathered in a lock period the caller has left. A folder that does not
/// exist (or holds nothing) suggests the blank fallback — planning it is the
/// step that refuses by name ([`NoLocalManifest::ProjectMissing`]); a relative
/// or non-absolute folder is refused before anything is read
/// ([`DesktopError::RelativePath`]).
pub fn scaffold_runtime_suggestions(
    shell: &Shell,
    folder: &str,
) -> Result<Vec<Detection>, DesktopError> {
    let fence = shell.drafts.epoch();
    let dir = super::typed_folder(shell, folder)?;
    let detected = detect_runtimes(&dir);
    if consent_stale(&shell.drafts, fence) {
        return Err(DesktopError::Locked);
    }
    Ok(detected)
}

/// Plan the local scaffold against ONE selected folder and HOLD it for `op_execute`
/// ([`plan_local_scaffold`]'s whole story): read-only, typed, and registered in the
/// existing manager so only its `op_id` can generate. A refusal registers nothing.
pub fn plan_local_scaffold(
    shell: &Shell,
    args: LocalScaffoldArgs,
) -> Result<LocalScaffoldPlanned, DesktopError> {
    // The consent fence, taken at the DOOR — before any git or filesystem work
    // reads a single fact. Every later check compares against THIS epoch: a
    // lock (or lock→unlock) during the reads must never be adopted as a fresh
    // one, or a plan made before a lock would survive it.
    let fence = shell.drafts.epoch();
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
    // The reads answered — for the lock period they were admitted in. A lock (or
    // lock→unlock) during the git and filesystem work makes this answer stale: it
    // is refused whole, no plan is made of it, and the caller re-plans after
    // unlock.
    if consent_stale(&shell.drafts, fence) {
        return Err(DesktopError::Locked);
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
    // The insert window: a lock that landed while the plan was being registered
    // leaves NO held executable id behind — the just-registered plan is discarded
    // (spent), the caller is told the app locked, and nothing is written.
    if consent_stale(&shell.drafts, fence) {
        shell.ops.cancel(view.op_id).ok();
        return Err(DesktopError::Locked);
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
