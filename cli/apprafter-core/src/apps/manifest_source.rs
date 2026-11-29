// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The Add wizard's read of the SELECTED project's manifest (D.6, WI-1079):
//! whether the folder the user picked holds an AppRafter `Application`
//! manifest, and if so the two picker facts the wizard prefills from — the
//! declared namespace and environments — read by the CLI's OWN injected
//! CUE evaluation, never by a second parser, a regex, or a second client
//! policy.
//!
//! The contract, in the order a reviewer should check it:
//!
//! * **The selection is explicit.** The folder is the user's picked path,
//!   passed in — the process cwd is never consulted (`apprafter-core` cannot
//!   read it: [`crate::tests::guards`]). The rules are the CLI's
//!   `resolve_manifest_path` discovery (the `apprafter/` bundle directory,
//!   else the folder itself when it holds `*.cue`), minus the CLI's cwd and
//!   explicit-argument rules which a selection makes meaningless.
//! * **One evaluation.** The scratch workspace is laid by
//!   [`cli_core::app_workspace`] — the shipped schema bundle injected into
//!   `cue.mod/pkg/`, the two-pass generated `claim` binding, the same
//!   `cue export . --out json` argv `apprafter app validate` and the
//!   wizard's `parse_application_injected` run — and the typed workload
//!   picker is [`cli_core::manifest`]'s, so a Desktop prefill can never
//!   disagree with the CLI's on the same folder.
//! * **Typed and truthful.** [`SelectedManifestRead`] is the closed answer
//!   set: Missing, Unreadable (with a typed why), or Facts. An input that
//!   cannot be read or evaluated is NEVER Missing — the scaffold offer must
//!   not fire on a broken manifest (WI-1079 handoff). A bundle that
//!   evaluates cleanly but contains no `apprafter.io` Application document
//!   IS Missing: the evaluation answered the wizard's question — there is
//!   no manifest here.
//! * **The selection is not followed out of.** The CLI validates an
//!   explicitly passed path link-inclusive (its contract, unchanged); the
//!   Desktop read refuses a manifest file or bundle directory that is a
//!   symlink resolving OUTSIDE the selection
//!   ([`UnreadableWhy::LinkOutOfSelection`]) — a pick must not turn into a
//!   read of arbitrary paths.
//! * **Writes stay in owned scratch.** The only bytes this read puts on
//!   disk are the injected schema copies, the generated claim binding and
//!   the manifest copies inside a
//!   `<runtime dir>/manifest-read-<pid>-<n>/workspace/` scratch that
//!   removes itself when the read ends. Nothing is written into the
//!   selected project, nothing is scaffolded, and no cluster is touched.
//! * **Nothing arbitrary crosses the boundary.** The facts carry namespace
//!   and environment names — strings the manifest declared as those very
//!   fields — and the why is an enum. No raw manifest values, no cue
//!   stderr dump: diagnostics are the client's own words to write
//!   (the roll-up's rule, B5).
//! * **Bounded and cancellable as a whole read.** `cancel` is checked
//!   before each stage, and EVERY cue child the read starts — the claim
//!   binding's `cue def ./...` roster and its `needs` probes included —
//!   runs through the shared recipe's runner seam under
//!   [`CUE_EVAL_TIMEOUT`], killing the child on the timeout or the token
//!   ([`crate::process::run_bounded`]). A stopped probe aborts the whole
//!   read — it is never silently read as "no claims" — and a tripped token
//!   is the read's `Err(Cancelled)` (B84), never a fact. A cue that cannot
//!   be resolved at all is likewise the read's `Err`: a missing tool does
//!   not make a missing manifest.
//!
//! `cue` itself is resolved EXPLICITLY through [`Context::tools`] — the
//! desktop's search path, no environment read — while a cue that runs and
//! refuses the manifest is the typed [`UnreadableWhy::CueFailed`].

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use serde::Serialize;

use crate::cancel::CancellationToken;
use crate::context::Context;
use crate::error::{CoreError, CoreResult};
use crate::process::run_bounded;
use crate::tools::ToolId;

use cli_core::app_workspace as workspace;
use cli_core::manifest::ApplicationManifest;

/// How long one `cue export` of the scratch workspace may take. The
/// manifest packages this read evaluates are a handful of small `.cue`
/// files — the CLI's own exports of the same shape finish in milliseconds —
/// so the bound exists to stop a pathological manifest from hanging the
/// wizard, not to pace normal work.
pub const CUE_EVAL_TIMEOUT: Duration = Duration::from_secs(60);

/// What the read found in the selected folder. The whole answer, typed:
/// nothing here carries raw manifest values, exported JSON, or tool output.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "kind",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum SelectedManifestRead {
    /// The manifest source is ABSENT: the selection holds no `apprafter/`
    /// bundle directory and no top-level `*.cue` at all. This — and only
    /// this — is the verdict a client may offer a scaffold on.
    Missing,
    /// Something manifest-like is present but the read cannot answer
    /// truthfully from it. Never scaffold material: the wizard shows the
    /// why and leaves the pickers hidden.
    Unreadable {
        /// Why the manifest cannot be read or evaluated.
        why: UnreadableWhy,
    },
    /// A manifest/bundle EXISTS and evaluates cleanly, but contains no
    /// `apprafter.io` Application document — CUE answered, and the answer
    /// is "no AppRafter workload declared here". Deliberately distinct
    /// from [`SelectedManifestRead::Missing`] (the source is present, so
    /// this is not scaffold bait: scaffolding over an existing package
    /// would overwrite someone's CUE) and from [`SelectedManifestRead::Unreadable`]
    /// (nothing failed).
    NoWorkload,
    /// The shared parsed AppRafter workload's picker facts — the fields
    /// the Add wizard prefills, and nothing else.
    Facts(ManifestFacts),
}

/// Why a present manifest cannot be read or evaluated. Closed: each
/// variant is one step of the read that can fail, named for what failed —
/// never the tool's own words.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum UnreadableWhy {
    /// A manifest input is a symbolic link resolving outside the selected
    /// folder. The read refuses to follow it: a pick must not become a
    /// read of arbitrary paths.
    LinkOutOfSelection,
    /// A manifest input could not be read from disk (permissions, an
    /// unreadable entry).
    UnreadableInput,
    /// The `apprafter/` bundle directory holds no `*.cue` to evaluate.
    EmptyBundle,
    /// The resolved `cue` could not be run at all (exec failed).
    CueUnavailable,
    /// `cue` ran and refused the input — a non-zero exit, an unparseable
    /// export, or an AppRafter document that does not fit the typed
    /// reader. The manifest is broken as far as this evaluation can say.
    CueFailed,
    /// The evaluation exceeded [`CUE_EVAL_TIMEOUT`] and was killed.
    CueTimedOut,
}

/// The picker facts of the shared parsed AppRafter workload — the bundle's
/// first workload by `metadata.name`, exactly the document the CLI wizard's
/// `parse_application` reads, and only its two wizard fields.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct ManifestFacts {
    /// `metadata.namespace` of that workload, when it declares one — the
    /// namespace picker's preselect. `None` inherits the registration's
    /// destination namespace (agreement by definition, ADR 0062).
    pub namespace: Option<String>,
    /// `spec.environments` keys of that workload, sorted — the environment
    /// picker's options. EMPTY IS BASE-ONLY, a successful read (WI-1079
    /// handoff): it means "no environments declared", never "could not
    /// read".
    pub environments: Vec<String>,
}

/// The counter in a scratch workspace's name, so two reads in one process
/// never share a directory.
static NEXT_SCRATCH: AtomicU64 = AtomicU64::new(0);

/// The read's owned scratch directory, removed whole when it drops —
/// success, failure or cancel. The only place this read writes.
/// `pub(super)` so the Validate door (WI-1128) reuses the SAME owned,
/// self-removing scratch rather than growing a second cleanup path.
pub(super) struct ScratchWorkspace {
    root: PathBuf,
}

impl ScratchWorkspace {
    /// The workspace root `cue` runs in (a non-dot name: CUE's `./...`
    /// skips dot directories, the rule `apprafter app validate` works
    /// around with the same nested directory).
    pub(super) fn workspace(&self) -> PathBuf {
        self.root.join("workspace")
    }
}

impl Drop for ScratchWorkspace {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

/// Which directory of the selection holds the manifest package, and what
/// the discovery found instead when nothing usable is there.
/// `pub(super)`: the Validate door (WI-1128) applies the SAME canonical
/// folder scope — `apprafter/` bundle, else the folder's own top-level
/// `*.cue` — rather than a second discovery rule.
pub(super) enum Selection {
    /// The bundle directory: `<selected>/apprafter` when it is a real
    /// directory (or a link to one inside the selection), else the
    /// selection itself when it holds top-level `*.cue`.
    Bundle(PathBuf),
    /// Nothing manifest-like to read. The CLI's discovery answers the same
    /// for this folder shape ("no manifest found"), so the Desktop may
    /// offer a scaffold on it.
    Missing,
    /// A manifest entry is a link resolving OUT of the selection: refused,
    /// never followed.
    LinkEscapes,
}

/// The CLI's `resolve_manifest_path` discovery (its rules 2 + 3), run
/// against the SELECTION instead of the cwd, with the Desktop's link rule:
/// a `<selected>/apprafter` link is followed only while it stays inside
/// the selection. A plain file (or a link to one) named `apprafter` is not
/// a bundle — exactly the CLI's `PathKind::File`, which also falls through.
pub(super) fn select_bundle_dir(selected: &Path, selection_root: &Path) -> Selection {
    let entry = selected.join("apprafter");
    match fs::symlink_metadata(&entry) {
        // A real directory is the bundle, as for the CLI.
        Ok(meta) if meta.is_dir() => return Selection::Bundle(entry),
        Ok(meta) if meta.file_type().is_symlink() => match fs::canonicalize(&entry) {
            // A link to a directory inside the selection: usable.
            Ok(target) if target.is_dir() && target.starts_with(selection_root) => {
                return Selection::Bundle(target);
            }
            // A link to a plain file inside the selection falls through,
            // as the CLI treats a file at this name.
            Ok(target) if target.starts_with(selection_root) => {}
            // A link resolving out of the selection is refused, not
            // followed — the WI-1079 handoff's rule for the Desktop path.
            Ok(_) => return Selection::LinkEscapes,
            // An unresolvable link is "nothing there" to the CLI's
            // exists()-based probe; mirror that and fall through.
            Err(_) => {}
        },
        // A plain file named `apprafter`, or an unreadable entry: not a
        // bundle. (`symlink_metadata` errors read as absent, like the
        // CLI's probe.)
        _ => {}
    }

    if workspace::list_cue_files(selected).is_empty() {
        Selection::Missing
    } else {
        Selection::Bundle(selected.to_path_buf())
    }
}

/// Copy the bundle's top-level `*.cue` files into the scratch workspace,
/// refusing a link that resolves outside the selection instead of
/// following it, and return the copied FILE NAMES in enumeration order.
/// The CLI's copy follows links on an explicitly passed path; this is the
/// Desktop's divergence, and the reason the copy is this module's own
/// loop over the ONE shared enumeration ([`workspace::list_cue_files`]) —
/// the schema and module injection it feeds is still
/// [`workspace::inject_workspace`]'s single copy.
/// `pub(super)`: the Validate door reuses the same link-contained copy,
/// and reports the returned names as its scope facts — ONE listing stages
/// the sources AND names them, so the visible scope can never drift from
/// what was actually evaluated by enumerating the live folder twice. The
/// Add read ignores the names.
pub(super) fn copy_manifest_inputs(
    bundle: &Path,
    selection_root: &Path,
    workspace_dir: &Path,
) -> Result<Vec<String>, UnreadableWhy> {
    let files = workspace::list_cue_files(bundle);
    if files.is_empty() {
        return Err(UnreadableWhy::EmptyBundle);
    }
    let mut staged = Vec::with_capacity(files.len());
    for file in files {
        let Some(name) = file.file_name() else {
            return Err(UnreadableWhy::UnreadableInput);
        };
        let meta = fs::symlink_metadata(&file).map_err(|_| UnreadableWhy::UnreadableInput)?;
        if meta.file_type().is_symlink() {
            let target = fs::canonicalize(&file).map_err(|_| UnreadableWhy::UnreadableInput)?;
            if !target.starts_with(selection_root) {
                return Err(UnreadableWhy::LinkOutOfSelection);
            }
            // Copy through the resolved target: the link was just proven
            // contained, and this cannot re-resolve to anything else.
            fs::copy(&target, workspace_dir.join(name))
                .map_err(|_| UnreadableWhy::UnreadableInput)?;
        } else {
            fs::copy(&file, workspace_dir.join(name))
                .map_err(|_| UnreadableWhy::UnreadableInput)?;
        }
        staged.push(name.to_string_lossy().into_owned());
    }
    Ok(staged)
}

/// The read's scratch directory under the client's runtime dir:
/// `<run>/<prefix>-<pid>-<n>/workspace/`. The run dir is the client's
/// private directory; when this read creates it, its mode is tightened so
/// it stays that way (a no-op on an existing 0700 dir; on Windows the
/// protected DACL the client created the run dir with is inherited).
/// `prefix` separates the clients sharing this owned scratch — the Add
/// wizard's read (`manifest-read`) and the Validate door
/// (`manifest-validate`, WI-1128) — so a leftover check in either one's
/// tests sees only its own scratch.
pub(super) fn open_scratch(ctx: &Context, prefix: &str) -> CoreResult<ScratchWorkspace> {
    let run = ctx.runtime_dir();
    fs::create_dir_all(run).map_err(io_error)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(run, fs::Permissions::from_mode(0o700));
    }
    let n = NEXT_SCRATCH.fetch_add(1, Ordering::Relaxed);
    let root = run.join(format!("{prefix}-{}-{n}", std::process::id()));
    fs::create_dir(&root).map_err(io_error)?;
    fs::create_dir(root.join("workspace")).map_err(io_error)?;
    Ok(ScratchWorkspace { root })
}

/// The desktop's runner for the shared recipe: every cue child — the
/// claim binding's `cue def ./...` roster and `needs` probes included —
/// runs under `budget` and the read's cancel token through
/// [`run_bounded`], the same tree ownership every core child gets. A child
/// the token stopped aborts the recipe ([`workspace::StopReason::Cancelled`]),
/// a child that outlived the budget does too
/// ([`workspace::StopReason::TimedOut`]), and a spawn failure keeps the
/// recipe's best-effort arms, exactly as the CLI's plain child runs
/// behave.
pub(super) fn cue_runner<'a>(
    cancel: &'a CancellationToken,
    budget: Duration,
) -> impl Fn(
    &Path,
    &[&std::ffi::OsStr],
    &Path,
) -> std::result::Result<std::process::Output, workspace::CueRunError>
       + 'a {
    move |bin, args, cwd| {
        // A token that tripped between children stops the next one before
        // it spawns.
        if cancel.is_cancelled() {
            return Err(workspace::CueRunError::Stopped(
                workspace::StopReason::Cancelled,
            ));
        }
        let mut cmd = std::process::Command::new(bin);
        cmd.current_dir(cwd).args(args);
        let out = run_bounded(cmd, budget, cancel).map_err(workspace::CueRunError::Spawn)?;
        // A cancel is never a verdict about the manifest (B84): it wins
        // over a timeout that raced it.
        if cancel.is_cancelled() {
            return Err(workspace::CueRunError::Stopped(
                workspace::StopReason::Cancelled,
            ));
        }
        if out.timed_out {
            return Err(workspace::CueRunError::Stopped(
                workspace::StopReason::TimedOut,
            ));
        }
        let status = out.status.ok_or(workspace::CueRunError::Stopped(
            workspace::StopReason::TimedOut,
        ))?;
        Ok(std::process::Output {
            status,
            stdout: out.stdout,
            stderr: out.stderr,
        })
    }
}

/// The picker facts of the bundle's first workload — the document the CLI
/// wizard's `parse_application` reads. `parse_applications_from_value`
/// sorted them by `metadata.name` on the way in; the namespace filter is
/// the CLI's `get_manifest_namespace` rule (an empty string is no
/// declaration).
fn facts_of(mut apps: Vec<ApplicationManifest>) -> ManifestFacts {
    let app = apps.swap_remove(0);
    let namespace = app.metadata.namespace.filter(|n| !n.is_empty());
    let environments = app
        .spec
        .environments
        .map(|m| m.keys().cloned().collect())
        .unwrap_or_default();
    ManifestFacts {
        namespace,
        environments,
    }
}

/// `pub(super)` so the Validate door maps its IO errors the same way.
pub(super) fn io_error(e: std::io::Error) -> CoreError {
    CoreError::from(cli_core::CliError::Io(e))
}

/// Read the selected folder's manifest for the Add wizard, as
/// [`SelectedManifestRead`]. `selected` is the user's picked folder — an
/// absolute path to an existing directory; anything else is the caller's
/// error, a typed `Err`. `ctx` resolves `cue` (explicit tool resolution)
/// and names the runtime dir the scratch goes in; `cancel` ends the read.
///
/// `Err` is for what is NOT about the manifest: a cancelled read, a `cue`
/// this client cannot resolve — a missing tool never becomes a missing
/// manifest — and scratch the read cannot create. Everything about the
/// folder and its manifest is an `Ok` — the typed read.
pub fn read_selected_manifest(
    ctx: &Context,
    cancel: &CancellationToken,
    selected: &Path,
) -> CoreResult<SelectedManifestRead> {
    read_selected_manifest_with_budget(ctx, cancel, selected, CUE_EVAL_TIMEOUT)
}

/// [`read_selected_manifest`] with the per-cue-child budget named — the
/// seam the bounded-execution tests use to prove a hung child and a
/// cancel landed mid-probe end the whole read. Every cue child the read
/// starts (claim-binding roster and probes included) gets THIS budget.
pub(crate) fn read_selected_manifest_with_budget(
    ctx: &Context,
    cancel: &CancellationToken,
    selected: &Path,
    budget: Duration,
) -> CoreResult<SelectedManifestRead> {
    // B84: a cancel that already landed reads nothing and writes nothing.
    cancel.check()?;
    // The selection is the caller's input, not a manifest question: an
    // absolute path to an existing directory. Relative would silently
    // resolve against the process cwd, which this read never consults.
    if !selected.is_absolute() {
        return Err(CoreError::from(cli_core::CliError::Other(format!(
            "the selected folder '{}' must be an absolute path",
            selected.display()
        ))));
    }
    let meta = fs::metadata(selected).map_err(io_error)?;
    if !meta.is_dir() {
        return Err(CoreError::from(cli_core::CliError::Other(format!(
            "the selected folder '{}' is not a directory",
            selected.display()
        ))));
    }
    // The containment root: the selection as the filesystem resolves it,
    // so a link inside it is judged against where the selection really
    // is — the picker may hand over a path reached through a link.
    let selection_root = fs::canonicalize(selected).map_err(io_error)?;

    // Stage 1 — which directory holds the manifest package.
    let bundle = match select_bundle_dir(selected, &selection_root) {
        Selection::Bundle(bundle) => bundle,
        Selection::Missing => return Ok(SelectedManifestRead::Missing),
        Selection::LinkEscapes => {
            return Ok(SelectedManifestRead::Unreadable {
                why: UnreadableWhy::LinkOutOfSelection,
            });
        }
    };

    cancel.check()?;

    // Stage 2 — owned scratch, self-removing on every exit path.
    let scratch = open_scratch(ctx, "manifest-read")?;
    let workspace_dir = scratch.workspace().to_path_buf();

    // Stage 3 — the manifest inputs, link-contained. The copied names
    // come back with the staging; the Add read has no use for them (the
    // Validate door reports them as its scope facts) and drops them.
    if let Err(why) = copy_manifest_inputs(&bundle, &selection_root, &workspace_dir) {
        return Ok(SelectedManifestRead::Unreadable { why });
    }

    // Doctor's order, at the first step that needs the tool: cue is
    // resolved through the client's Context. A cue that cannot be
    // resolved is a toolchain condition — the read's Err (a missing tool
    // does not make a missing manifest) — never a fact about the
    // manifest.
    cancel.check()?;
    let cue = ctx.tools().resolve(ToolId::Cue)?;

    // Stage 4 — the CLI recipe: shipped schema injection, then the
    // two-pass claim binding, every child bounded by `budget` and the
    // cancel token. A probe the client stopped aborts the whole binding —
    // it is never silently read as "no claims".
    workspace::inject_workspace(&workspace_dir).map_err(CoreError::from)?;
    let runner = cue_runner(cancel, budget);
    if let Err(stopped) = workspace::generate_claim_binding(&workspace_dir, &cue, &runner) {
        return match stopped {
            workspace::StopReason::Cancelled => Err(crate::Cancelled.into()),
            workspace::StopReason::TimedOut => Ok(SelectedManifestRead::Unreadable {
                why: UnreadableWhy::CueTimedOut,
            }),
        };
    }

    // Stage 5 — the bounded evaluation, then the shared typed picker.
    cancel.check()?;
    let doc = match workspace::export_json_with(&cue, &workspace_dir, Path::new("."), &runner) {
        Ok(Ok(doc)) => doc,
        Ok(Err(cli_core::CliError::CueNotFound)) => {
            // The resolved binary vanished between resolve and exec — the
            // tool could not be run, which is not a verdict on the
            // manifest.
            return Ok(SelectedManifestRead::Unreadable {
                why: UnreadableWhy::CueUnavailable,
            });
        }
        Ok(Err(_)) => {
            return Ok(SelectedManifestRead::Unreadable {
                why: UnreadableWhy::CueFailed,
            });
        }
        Err(workspace::StopReason::Cancelled) => return Err(crate::Cancelled.into()),
        Err(workspace::StopReason::TimedOut) => {
            return Ok(SelectedManifestRead::Unreadable {
                why: UnreadableWhy::CueTimedOut,
            });
        }
    };

    match cli_core::manifest::parse_applications_from_value(&doc) {
        // `parse_applications_from_value` never returns an empty Ok —
        // asserted here so a future change to that invariant fails HERE
        // rather than as a panicked index.
        Ok(apps) if !apps.is_empty() => Ok(SelectedManifestRead::Facts(facts_of(apps))),
        Ok(_) => Ok(SelectedManifestRead::NoWorkload),
        // The evaluation ANSWERED; what it said decides the verdict. An
        // AppRafter document that exists but does not fit the typed reader
        // is a broken manifest (CueFailed). An evaluation with NO
        // AppRafter workload in it is a clean answer of "no AppRafter
        // workload declared here" — present source, evaluates, nothing to
        // prefill: the non-scaffoldable NoWorkload, never Missing.
        Err(_) if cli_core::manifest::contains_application_document(&doc) => {
            Ok(SelectedManifestRead::Unreadable {
                why: UnreadableWhy::CueFailed,
            })
        }
        Err(_) => Ok(SelectedManifestRead::NoWorkload),
    }
}

#[cfg(test)]
mod tests;
