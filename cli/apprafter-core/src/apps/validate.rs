// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The Validate door's local half (D.6, WI-1128): whether the SELECTED
//! project folder, package folder or single `.cue` file validates, as one
//! typed answer — print-free, cluster-free, writer-free. The CLI's
//! `apprafter app validate` keeps its discovery, its words and its exit
//! codes; Desktop calls THIS door and words its own screen from the typed
//! facts, exactly as it does for the Add read
//! ([`super::manifest_source`]).
//!
//! The contract, in the order a reviewer should check it:
//!
//! * **The selection is explicit.** An absolute path to an existing
//!   folder or `.cue` file — the process cwd is never consulted
//!   (relative is refused before the filesystem). A FOLDER is scoped by
//!   the SAME canonical discovery the Add read uses
//!   ([`super::manifest_source::select_bundle_dir`]): the selection's
//!   `apprafter/` bundle directory when there is one, else the folder
//!   itself when it holds top-level `*.cue`, else nothing
//!   ([`SelectedValidation::Missing`]). Only an explicitly selected FILE
//!   may omit its siblings — a file IS the whole scope, so nothing else
//!   is read and no sibling can sweep into the verdict.
//! * **One pipeline, shared with the CLI.** The scratch workspace is laid
//!   by [`cli_core::app_workspace`] (the shipped schema bundle, the
//!   two-pass generated `claim` binding), `cue vet -c ./...` runs FIRST,
//!   `cue export . --out json` runs ONLY on a clean vet, and the shared
//!   four consistency checks and workload roster read the ONE exported
//!   document. The vet/export argv and the diagnostic mapping are the
//!   CLI's, byte for byte, through the ONE `app_workspace` seam — a
//!   finding reads the same on the laptop and here, or it is a bug.
//! * **Exact diagnostics, never an enum over them.** [`SelectedValidation::Invalid`]
//!   carries the vet/export diagnostics as they were captured (one
//!   element per finding, original line breaks intact) and ONE bundle
//!   consistency refusal as the ONE multiline finding the CLI prints.
//!   The typed arms are the door's SHAPE, never a paraphrase of a
//!   diagnostic.
//! * **Honest at the edges.** A `cue` the client cannot resolve is the
//!   door's `Err` (the install hint rides on it) — a missing tool never
//!   becomes an invalid manifest. A cancel is the door's `Err` (B84):
//!   cancellation and a timed-out child ([`UnreadableWhy::CueTimedOut`])
//!   never claim a validation result. A valid package that declares no
//!   workload IS valid — an empty roster, the CLI's bare `✓ valid`.
//! * **Nothing writes outside owned scratch.** The only bytes this door
//!   puts on disk are the injected schemas, the generated claim binding
//!   and the selected sources' copies inside a
//!   `<runtime dir>/manifest-validate-<pid>-<n>/workspace/` scratch that
//!   removes itself when the door ends — success, failure, timeout or
//!   cancel. No source file, no repository, no cluster state.
//! * **The wire carries facts, not dumps.** A valid answer is the
//!   selected source's scope facts and the roster; an invalid answer is
//!   the scope and the findings. No exported JSON, no manifest text, no
//!   tool stderr beyond the findings themselves.
//! * **Bounded and cancellable as a whole run.** Every cue child — the
//!   claim binding's probes included — runs through
//!   [`super::manifest_source::cue_runner`] under the budget, killing the
//!   child on the timeout or the token, exactly as the Add read does.
//!
//! `cue` itself is resolved EXPLICITLY through [`Context::tools`] — the
//! desktop's search path, no environment read.

use std::fs;
use std::path::Path;
use std::time::Duration;

use serde::Serialize;

use crate::cancel::CancellationToken;
use crate::context::Context;
use crate::error::{CoreError, CoreResult};
use crate::tools::ToolId;

use cli_core::app_workspace as workspace;

use super::manifest_source::{
    copy_manifest_inputs, cue_runner, io_error, open_scratch, select_bundle_dir, Selection,
    UnreadableWhy, CUE_EVAL_TIMEOUT,
};

/// Which selected source shape a validation ran over — the canonical
/// folder-vs-explicit-file scope, as the selection resolved. A project
/// folder's `apprafter/` bundle and a package folder's own top-level
/// `*.cue` are DIFFERENT picks of the same files; the kind names which
/// one the caller made.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum ValidationScopeKind {
    /// The selection is a project folder: its `apprafter/` bundle
    /// directory was the package.
    ProjectPackage,
    /// The selection is a package folder itself: its top-level `*.cue`
    /// files were the package.
    PackageFolder,
    /// The selection is one explicit `.cue` file: exactly that file was
    /// the package, siblings omitted by the pick.
    SingleFile,
}

/// The selected source facts a validation answer carries — just what was
/// selected and evaluated, never a dump of it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct ValidationScope {
    /// How the selection was scoped.
    pub kind: ValidationScopeKind,
    /// The `*.cue` file names the scope evaluated, in the staging copy's
    /// enumeration order — the copy's OWN returned names, exactly what
    /// landed in the scratch workspace, never a second live-folder
    /// listing and never a generated sibling among them.
    pub files: Vec<String>,
}

/// One workload of a valid bundle's roster — the shared roster row
/// ([`workspace::BundleWorkload`], built by the same `bundle_rows` the
/// CLI's success output reads) projected into the serialisable shape.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct ValidationWorkload {
    /// Top-level CUE key, or `(package scope)` when unwrapped.
    pub key: String,
    /// `metadata.name` — empty string when not declared.
    pub name: String,
    /// `metadata.namespace` — empty string when not declared.
    pub namespace: String,
    /// `spec.environment` — empty string when not declared.
    pub environment: String,
    /// `spec.environments` keys, sorted; empty when none are declared.
    pub environments: Vec<String>,
}

/// The door's whole typed answer. Everything about the selection and its
/// manifest is an `Ok` of this enum — including every invalid verdict —
/// and the `Err`s are only what is NOT about the manifest: a cancelled
/// run, an unusable selection, a `cue` the client cannot resolve, scratch
/// the door cannot create.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "kind",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum SelectedValidation {
    /// A FOLDER selection holds nothing manifest-like: no `apprafter/`
    /// bundle directory and no top-level `*.cue` at all. The same verdict
    /// shape the Add read answers, so a client may offer the same
    /// scaffold on it. A missing or non-`.cue` explicit FILE is not this:
    /// it is the caller's input error, an `Err`.
    Missing,
    /// The selected source is present but the door cannot evaluate it
    /// honestly — a link out of the selection, an unreadable input, an
    /// empty bundle, or a cue child that outlived the budget. Never a
    /// validation verdict, and never scaffold bait. The why is the Add
    /// read's vocabulary, shared rather than forked.
    Unreadable {
        /// Why the source cannot be evaluated.
        why: UnreadableWhy,
    },
    /// `cue vet -c ./...` passed, `cue export . --out json` parsed, and
    /// the shared four consistency checks stayed silent. The roster may
    /// be EMPTY: a valid package that declares no AppRafter workload is
    /// valid (the CLI's bare `✓ valid`), never an error and never a
    /// [`SelectedValidation::Missing`].
    Valid {
        /// The selected source the verdict is about.
        scope: ValidationScope,
        /// The bundle's workloads, sorted by top-level key — the shared
        /// roster, exactly the rows the CLI's success output lists.
        roster: Vec<ValidationWorkload>,
    },
    /// The selected source FAILED: the exact diagnostics, one element per
    /// finding, each with its original line breaks intact — the vet
    /// errors, the export errors, or ONE bundle consistency refusal as
    /// the ONE multiline finding the CLI prints and the render sidecar
    /// answers with. The typed arm is the shape; the strings are the
    /// diagnostics, verbatim.
    Invalid {
        /// The selected source the findings are about.
        scope: ValidationScope,
        /// The diagnostics, as captured.
        findings: Vec<String>,
    },
}

/// The manifest sources the pipeline evaluates, after the scope is known.
enum Inputs<'a> {
    /// All top-level `*.cue` of a package folder, link-contained by the
    /// shared copy ([`copy_manifest_inputs`]).
    Folder {
        bundle: &'a Path,
        selection_root: &'a Path,
    },
    /// Exactly one explicitly selected file — the CLI's link-inclusive
    /// explicit-path contract. The file IS the whole scope: nothing else
    /// is read, so no sibling can enter the verdict through it.
    File { file: &'a Path },
}

/// Whether a diagnostics vector IS the spawn-time "the resolved binary
/// vanished" message. Both sides derive the string from the SAME
/// [`cli_core::CliError::CueNotFound`] `Display`, so this is exact — and
/// it can only fire when [`Context::tools`] had resolved a binary that no
/// longer executes, the race the Add read names
/// [`UnreadableWhy::CueUnavailable`] for.
fn is_cue_missing(findings: &[String]) -> bool {
    let missing = cli_core::CliError::CueNotFound.to_string();
    findings.len() == 1 && findings[0] == missing
}

/// The typed answer for a cue child the budget killed: present source,
/// no evaluation, no verdict.
fn timed_out() -> SelectedValidation {
    SelectedValidation::Unreadable {
        why: UnreadableWhy::CueTimedOut,
    }
}

/// Validate the selected local manifest source, as [`SelectedValidation`].
/// `selected` is the user's picked path — an absolute path to an existing
/// folder or `.cue` file; anything else is the caller's error, a typed
/// `Err`. `ctx` resolves `cue` (explicit tool resolution) and names the
/// runtime dir the scratch goes in; `cancel` ends the run.
///
/// `Err` is for what is NOT about the manifest: a cancelled run, a `cue`
/// this client cannot resolve — a missing tool never becomes an invalid
/// manifest — and scratch the door cannot create. Everything about the
/// selected source and its manifest is an `Ok` — the typed verdict.
pub fn validate_selected(
    ctx: &Context,
    cancel: &CancellationToken,
    selected: &Path,
) -> CoreResult<SelectedValidation> {
    validate_selected_with_budget(ctx, cancel, selected, CUE_EVAL_TIMEOUT)
}

/// [`validate_selected`] with the per-cue-child budget named — the seam
/// the bounded-execution tests use to prove a hung child ends the run
/// without a verdict. Every cue child the door starts (claim-binding
/// roster and probes included) gets THIS budget, and the vet and the
/// export are two of those children.
pub(crate) fn validate_selected_with_budget(
    ctx: &Context,
    cancel: &CancellationToken,
    selected: &Path,
    budget: Duration,
) -> CoreResult<SelectedValidation> {
    // B84: a cancel that already landed reads nothing and writes nothing.
    cancel.check()?;
    // The selection is the caller's input, not a manifest question: an
    // absolute path. Relative would silently resolve against the process
    // cwd, which this door never consults — there is no implicit scope.
    if !selected.is_absolute() {
        return Err(CoreError::from(cli_core::CliError::Other(format!(
            "the selected path '{}' must be an absolute path",
            selected.display()
        ))));
    }
    let meta = fs::metadata(selected).map_err(|e| {
        // An unusable selection is the caller's input, not a verdict: the
        // refusal names the path they picked, not a bare os error.
        CoreError::from(cli_core::CliError::Other(format!(
            "the selected path '{}' could not be read: {e}",
            selected.display()
        )))
    })?;
    if meta.is_file() {
        // The explicit single FILE scope — the only pick that may omit
        // siblings, because it names exactly one source. A non-`.cue`
        // selection is the caller's input error, before the filesystem
        // work: there is nothing manifest-like it could name.
        let is_cue = selected.extension().map(|e| e == "cue").unwrap_or(false);
        if !is_cue {
            return Err(CoreError::from(cli_core::CliError::Other(format!(
                "the selected file '{}' is not a `.cue` manifest",
                selected.display()
            ))));
        }
        if selected.file_name().is_none() {
            return Err(CoreError::from(cli_core::CliError::Other(format!(
                "the selected path '{}' does not name a file",
                selected.display()
            ))));
        }
        return evaluate(
            ctx,
            cancel,
            ValidationScopeKind::SingleFile,
            Inputs::File { file: selected },
            budget,
        );
    }
    if !meta.is_dir() {
        return Err(CoreError::from(cli_core::CliError::Other(format!(
            "the selected path '{}' is neither a directory nor a `.cue` file",
            selected.display()
        ))));
    }

    // The folder scope — the SAME canonical discovery the Add read uses,
    // and its containment rule: the selection as the filesystem resolves
    // it, so a link inside it is judged against where the selection
    // really is, and a link out of it is refused, never followed.
    let selection_root = fs::canonicalize(selected).map_err(io_error)?;
    let bundle = match select_bundle_dir(selected, &selection_root) {
        Selection::Bundle(bundle) => bundle,
        Selection::Missing => return Ok(SelectedValidation::Missing),
        Selection::LinkEscapes => {
            return Ok(SelectedValidation::Unreadable {
                why: UnreadableWhy::LinkOutOfSelection,
            });
        }
    };
    // The canonical folder-vs-package distinction: the `apprafter/`
    // bundle of a project, or the picked folder's own top-level sources.
    // The FILES the scope names come later, from the staging copy's own
    // return — never from enumerating the live folder a second time.
    let kind = if bundle == selected {
        ValidationScopeKind::PackageFolder
    } else {
        ValidationScopeKind::ProjectPackage
    };
    evaluate(
        ctx,
        cancel,
        kind,
        Inputs::Folder {
            bundle: &bundle,
            selection_root: &selection_root,
        },
        budget,
    )
}

/// The shared pipeline once the scope's KIND is known: owned scratch, the
/// selected sources copied in link-contained — and the scope's files are
/// then, and only then, whatever the staging copy says it copied — the
/// shipped schema bundle + two-pass claim binding, `cue vet -c ./...`
/// FIRST, the package export ONLY on a clean vet, then the shared four
/// checks and roster. Every cue child is bounded and cancellable; every
/// write lands in the self-removing scratch.
fn evaluate(
    ctx: &Context,
    cancel: &CancellationToken,
    kind: ValidationScopeKind,
    inputs: Inputs<'_>,
    budget: Duration,
) -> CoreResult<SelectedValidation> {
    cancel.check()?;

    // Owned scratch, self-removing on every exit path — the Add read's
    // drop guard, under this door's own prefix.
    let scratch = open_scratch(ctx, "manifest-validate")?;
    let workspace_dir = scratch.workspace().to_path_buf();

    // The selected sources, staged by the scope's own copy rule — and the
    // scope's file facts are whatever the staging says it copied. ONE
    // listing stages the sources AND names them: the visible scope can
    // never drift from what was actually evaluated, and the live folder
    // is never enumerated a second time.
    let staged: Vec<String> = match &inputs {
        Inputs::Folder {
            bundle,
            selection_root,
        } => match copy_manifest_inputs(bundle, selection_root, &workspace_dir) {
            Ok(staged) => staged,
            Err(why) => return Ok(SelectedValidation::Unreadable { why }),
        },
        Inputs::File { file } => {
            let Some(name) = file.file_name() else {
                return Ok(SelectedValidation::Unreadable {
                    why: UnreadableWhy::UnreadableInput,
                });
            };
            if fs::copy(file, workspace_dir.join(name)).is_err() {
                return Ok(SelectedValidation::Unreadable {
                    why: UnreadableWhy::UnreadableInput,
                });
            }
            vec![name.to_string_lossy().into_owned()]
        }
    };
    let scope = ValidationScope {
        kind,
        files: staged,
    };

    // Doctor's order, at the first step that needs the tool: cue is
    // resolved through the client's Context. A cue that cannot be
    // resolved is a toolchain condition — the door's Err (a missing tool
    // does not make an invalid manifest) — never a verdict.
    cancel.check()?;
    let cue = ctx.tools().resolve(ToolId::Cue)?;

    // The CLI recipe: shipped schema injection, then the two-pass claim
    // binding, every child bounded by `budget` and the cancel token.
    workspace::inject_workspace(&workspace_dir).map_err(CoreError::from)?;
    let runner = cue_runner(cancel, budget);
    if let Err(stopped) = workspace::generate_claim_binding(&workspace_dir, &cue, &runner) {
        return match stopped {
            workspace::StopReason::Cancelled => Err(crate::Cancelled.into()),
            workspace::StopReason::TimedOut => Ok(timed_out()),
        };
    }

    // `cue vet -c ./...` FIRST, and the ordering is load-bearing: a
    // package that does not compile has no workloads to compare, and its
    // real diagnostic is the compile error, not a derived complaint about
    // a table we could not build. The argv and the diagnostic mapping are
    // the CLI's, over the one shared seam.
    cancel.check()?;
    match workspace::vet_concrete_with(&cue, &workspace_dir, &runner) {
        Err(workspace::StopReason::Cancelled) => return Err(crate::Cancelled.into()),
        Err(workspace::StopReason::TimedOut) => return Ok(timed_out()),
        Ok(Err(findings)) => {
            if is_cue_missing(&findings) {
                return Ok(SelectedValidation::Unreadable {
                    why: UnreadableWhy::CueUnavailable,
                });
            }
            return Ok(SelectedValidation::Invalid { scope, findings });
        }
        Ok(Ok(())) => {}
    }

    // The whole package as ONE JSON document — the same shape the CLI's
    // `cue export .` produces and the render sidecar hands its `jq`
    // programs — and ONLY now: a package that failed the vet has no
    // coherent document to export, and its export error must not bury the
    // vet's.
    cancel.check()?;
    let doc = match workspace::export_package_json_with(&cue, &workspace_dir, &runner) {
        Ok(Ok(doc)) => doc,
        Ok(Err(findings)) => {
            if is_cue_missing(&findings) {
                return Ok(SelectedValidation::Unreadable {
                    why: UnreadableWhy::CueUnavailable,
                });
            }
            return Ok(SelectedValidation::Invalid { scope, findings });
        }
        Err(workspace::StopReason::Cancelled) => return Err(crate::Cancelled.into()),
        Err(workspace::StopReason::TimedOut) => return Ok(timed_out()),
    };

    // The shared four consistency checks, in the entrypoint's order — the
    // SAME ordered refusals the CLI answers and the render layer refuses.
    // One refusal is ONE finding, its original line breaks intact.
    if let Some(refusal) = workspace::check_bundle_consistency(&doc) {
        return Ok(SelectedValidation::Invalid {
            scope,
            findings: vec![refusal],
        });
    }

    // The shared roster, projected serialisable — the rows the CLI's
    // success output lists, in the same sorted-key order.
    let roster = workspace::bundle_rows(&doc)
        .into_iter()
        .map(|w| ValidationWorkload {
            key: w.key,
            name: w.name,
            namespace: w.namespace,
            environment: w.environment,
            environments: w.environments,
        })
        .collect();
    Ok(SelectedValidation::Valid { scope, roster })
}

#[cfg(test)]
mod tests;
