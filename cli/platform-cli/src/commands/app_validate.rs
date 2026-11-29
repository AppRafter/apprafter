// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! `apprafter app validate [manifest]` — local pre-commit
//! validation of an AppRafter `Application.cue` manifest
//! (subphase 2.12g, ADR 0046 Decisions #6 + #7).
//!
//! Why a dedicated command (and not a plain `cue vet`): the
//! manifest's `env` block uses BARE `claim.<type>.<field>`
//! selectors (and the named `claim.<type>.<name>.<field>`
//! form). `claim` is a CUE lexical reference that resolves
//! against a top-level `claim` binding the user does NOT
//! vendor — it is generated at RENDER time by the cue-cmp
//! (`argocd-cue-cmp/entrypoint.sh`) into Argo CD's ephemeral
//! checkout, never committed. A raw `cue vet` on the user's
//! repo therefore fails "reference claim not found".
//!
//! `apprafter app validate` reproduces EXACTLY the cue-cmp's
//! render-time pipeline in a temp dir so local validation
//! matches the cluster verdict byte-for-byte:
//!
//!   1. lay the CURRENT schema this CLI ships with into
//!      `cue.mod/pkg/apprafter.io/schemas/v1alpha1/`
//!      (the same `include_str!`'d sources scaffold used to
//!      vendor — inject-wins, no version drift),
//!   2. write a `cue.mod/module.cue` render-workspace module,
//!   3. copy the user's manifest in,
//!   4. TWO-PASS generate the `apprafter_claim_gen.cue`
//!      sibling (pass-1 permissive stub → extract the
//!      env-agnostic union of `needs` from base + every
//!      `environments[*]` → pass-2 emit the concrete `claim`
//!      binding running the comprehension IN the manifest's
//!      package against the cross-package `#ClaimFieldsFor`
//!      table),
//!   5. run `cue vet ./...` and map a non-zero exit to a
//!      list of error messages.
//!
//! This is the SAME mechanism as `entrypoint.sh` (T6 /
//! commit c0abc78) — the bash cue-cmp and this Rust CLI feed
//! `cue` identical inputs so the two NEVER disagree.
//!
//! Steps 1–4 are `cli_core::app_workspace` (WI-1079): the recipe moved
//! there so the Add wizard's selected-project read in `apprafter-core`
//! evaluates the SAME workspace rather than growing a second schema copy
//! or a second claim generator. This command owns the parts a second
//! client must not inherit: the manifest-path discovery rules, the
//! `cue vet -c` run, and the words printed around the shared intra-bundle
//! checks' findings (the checks themselves live in
//! `cli_core::app_workspace::bundle` since WI-1127).

use std::path::{Path, PathBuf};
use std::process::Command;

use cli_core::app_workspace as workspace;
use cli_core::app_workspace::{bundle_rows, check_bundle_consistency, BundleWorkload};
use cli_core::{CliError, Result};

pub use cli_core::app_workspace::{WORKSPACE_MODULE_CUE, WORKSPACE_SCHEMAS};

/// What the injected filesystem probe reports about one path — the
/// whole of what the discovery rules need to know about it.
///
/// A plain `exists` predicate cannot express the rule below, because
/// "`<cwd>/apprafter` is there" and "`<cwd>/apprafter` is a directory"
/// are different questions and only the second one resolves a BUNDLE.
/// Answering the first for the second is how a package gets half-read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PathKind {
    /// Nothing at this path.
    Missing,
    /// Something that is not a directory.
    File,
    /// A directory — for `apprafter/`, the whole bundle.
    Dir,
}

/// The real filesystem probe, and the one [`run_validate`] passes.
///
/// Both `is_dir` and `exists` follow symlinks, which is what
/// `std::fs::read_dir` and `std::fs::copy` will do to the same path
/// further down [`lay_out_workspace`] — so a symlinked bundle directory
/// is classified the way it is later treated.
pub fn fs_path_kind(p: &Path) -> PathKind {
    if p.is_dir() {
        PathKind::Dir
    } else if p.exists() {
        PathKind::File
    } else {
        PathKind::Missing
    }
}

/// Resolve which manifest directory (or file) to validate, given the
/// optional CLI argument and the cwd. Pure — filesystem
/// presence is injected via `probe` so the discovery rules are
/// unit-testable without touching disk.
///
/// Rules (ADR 0046 Decision #6, corrected for ADR 0062's bundle):
///   1. explicit `arg` always wins — error if it doesn't exist.
///   2. else the bundle DIRECTORY `<cwd>/apprafter` when it is one
///      (the `apprafter app scaffold` convention).
///   3. else `cwd` itself when it holds any `*.cue` — cwd IS the
///      package directory, which is what `cd apprafter` produces.
///   4. else error, telling the user to pass a manifest path.
///
/// **Rules 2 and 3 resolve a DIRECTORY, and that is the whole point.**
/// A CUE package is a directory; a manifest package is a bundle (ADR
/// 0062); and the render layer this command is the local twin of
/// evaluates the package instance in a directory (`cue export .`,
/// `entrypoint.sh`). Resolving one FILE of it instead — which rule 2
/// did until 2.27b, by naming `apprafter/Application.cue` — makes
/// [`lay_out_workspace`] copy that file alone, so every sibling
/// disappears before [`check_bundle_consistency`] runs, all four
/// cross-workload checks see N=1, and none of them can fire. The local
/// twin then returns the OPPOSITE verdict from the layer it twins, on
/// the command's default invocation. This repository's own
/// `landing/web/apprafter/` is exactly such a bundle.
///
/// Neither rule 3 nor the error below tells the reader to "pass the
/// manifest explicitly", and that is deliberate: at N files, naming one
/// of them reproduces the half-read this function exists to stop.
///
/// A `<cwd>/apprafter` that is a directory wins even when it holds no
/// `*.cue` — [`lay_out_workspace`] then names it and says it is empty,
/// which is the accurate answer. Falling through to a stray `.cue` in
/// cwd would validate something the reader never pointed at.
pub fn resolve_manifest_path(
    arg: Option<&Path>,
    cwd: &Path,
    probe: &dyn Fn(&Path) -> PathKind,
) -> Result<PathBuf> {
    if let Some(arg) = arg {
        let p = if arg.is_absolute() {
            arg.to_path_buf()
        } else {
            cwd.join(arg)
        };
        if probe(&p) != PathKind::Missing {
            return Ok(p);
        }
        return Err(CliError::Other(format!(
            "manifest path '{}' does not exist.",
            arg.display()
        )));
    }

    let bundle_dir = cwd.join("apprafter");
    if probe(&bundle_dir) == PathKind::Dir {
        return Ok(bundle_dir);
    }

    if !workspace::list_cue_files(cwd).is_empty() {
        return Ok(cwd.to_path_buf());
    }

    Err(CliError::Other(format!(
        "no manifest found. Looked for the bundle directory '{}' and for `*.cue` files \
         in '{}'. Pass the directory holding the manifests: \
         `apprafter app validate <dir>`.",
        bundle_dir.display(),
        cwd.display()
    )))
}

/// Validate the manifest at `manifest` (a file path or a
/// directory holding `*.cue`). Reproduces the cue-cmp's
/// render-time injection in a fresh temp dir, runs `cue vet`, and
/// then applies the four intra-bundle consistency checks the
/// render layer refuses on (ADR 0063 §Decision 5).
///
/// On success → `Ok(())`. On a non-zero `cue` exit → `Err` with
/// the captured stderr split into lines (each a diagnostic). If
/// `cue` is absent → `Err` carrying [`CliError::CueNotFound`]'s
/// message so the caller can surface the install hint.
pub fn validate_manifest(manifest: &Path) -> std::result::Result<(), Vec<String>> {
    validate_manifest_workloads(manifest).map(|_| ())
}

/// [`validate_manifest`] plus the bundle's workload roster.
///
/// Split out rather than folded in because `validate_manifest` is a
/// `docs_api` export with a `Result<(), Vec<String>>` contract that
/// `lib_surface_test.rs` pins, and because the roster is a *presentation*
/// need of `run_validate` alone — nothing else should have to skip past
/// it.
///
/// Returned SORTED BY TOP-LEVEL KEY — the same rule
/// `entrypoint.sh`'s `jq to_entries | sort_by(.key)` applies, so a
/// finding reads as one finding in the roster and on the Argo CD tile.
///
/// Sorted rather than "in the order the sidecar reads", which is what
/// this did until the two layers were measured against each other: both
/// derived their sequence from `cue export . --out json`'s own key
/// order, and that order is an evaluator detail. Over
/// `argocd-cue-cmp/testdata/bundle-key-order/`'s four keys, cue v0.10.0
/// and cue v0.16.0 export two different sequences and neither is
/// sorted. The layers cannot share an observation like that: this one
/// runs whatever `cue` the developer has, the sidecar runs the version
/// baked into its image, so agreement on the export order is agreement
/// by coincidence. A sort is a rule both can hold.
///
/// `cue def` — which [`top_level_names`] reads, for the claim-binding
/// scopes — follows FILE order and is a third sequence again; it is not
/// a substitute for either.
fn validate_manifest_workloads(
    manifest: &Path,
) -> std::result::Result<Vec<BundleWorkload>, Vec<String>> {
    let workdir =
        tempfile::tempdir().map_err(|e| vec![format!("could not create temp workspace: {e}")])?;
    // CUE's `./...` SKIPS any directory whose name begins with `.`
    // (the same rule that hides `_`/`.` files). `tempfile::tempdir()`
    // names its dir with a `.tmp…` prefix, so running cue from there
    // matches NO packages. Run inside a non-dot subdirectory instead.
    let root = workdir.path().join("workspace");
    std::fs::create_dir_all(&root).map_err(|e| vec![format!("create workspace dir: {e}")])?;
    let root = root.as_path();

    workspace::lay_out_workspace(root, manifest).map_err(|e| vec![e.to_string()])?;

    // The two-pass `claim` binding generation (mirrors
    // entrypoint.sh's inject_schema_and_claim). A failure to
    // detect the package / read needs is non-fatal here — we
    // still run `cue vet`, which surfaces the real error.
    // The CLI's runner is the plain blocking child run the recipe
    // always used; it never reports a stopped child.
    workspace::generate_claim_binding(root, Path::new(&cue_bin()), &workspace::blocking_run)
        .expect("the CLI's blocking runner never stops a child");

    // `cue vet` FIRST, and the ordering is load-bearing: a package that
    // does not compile has no workloads to compare, and its real
    // diagnostic is the compile error, not a derived complaint about a
    // table we could not build.
    run_cue_vet(root)?;

    // The whole package as ONE JSON document — the same shape
    // `entrypoint.sh:644` hands its `jq` programs, and the only point in
    // either pipeline where every workload of a bundle is visible at
    // once. No extra `cue` concept: `cue export .` evaluates exactly the
    // package instance in cwd, which is what the sidecar renders.
    let doc = cue_export_package(root)?;

    if let Some(refusal) = check_bundle_consistency(&doc) {
        return Err(vec![refusal]);
    }
    Ok(bundle_rows(&doc))
}

/// Parse the manifest's Application doc with the CURRENT shipped schema
/// injected — the `cue export` counterpart of [`validate_manifest`].
///
/// A post-2.12 manifest does NOT vendor the schema (`apprafter app
/// scaffold` stopped vendoring — ADR 0046 Decision #7), so a bare
/// `cue export` of the manifest directory fails with "imports are
/// unavailable because there is no cue.mod/module.cue file". Laying the
/// embedded schema into a temp workspace's `cue.mod/pkg/` lets the
/// manifest's `import "apprafter.io/schemas/v1alpha1"` resolve without a
/// vendored copy (mirrors the cue-cmp sidecar + `validate_manifest`).
///
/// Used by the `app add` wizard's environment picker and `--env`
/// validation (via `get_manifest_environments`): both need the
/// manifest's declared `spec.environments`, which a bare parse could no
/// longer read. `manifest` is the `apprafter/` directory (or a single
/// `.cue` file).
pub(crate) fn parse_application_injected(
    manifest: &Path,
) -> Result<cli_core::manifest::ApplicationManifest> {
    let workdir = tempfile::tempdir()
        .map_err(|e| CliError::Other(format!("could not create temp workspace: {e}")))?;
    let root = workdir.path().join("workspace");
    std::fs::create_dir_all(&root)
        .map_err(|e| CliError::Other(format!("create workspace dir: {e}")))?;
    let root = root.as_path();
    workspace::lay_out_workspace(root, manifest)?;
    // Mirror validate's two-pass claim binding so a manifest using bare
    // `claim.<type>.<field>` env refs (2.12) still exports.
    workspace::generate_claim_binding(root, Path::new(&cue_bin()), &workspace::blocking_run)
        .expect("the CLI's blocking runner never stops a child");
    cli_core::manifest::parse_application(root, std::path::Path::new("."))
}

/// Run `cue vet -c ./...` in `root`, mapping a non-zero exit to
/// the captured stderr (split into non-empty lines). A missing
/// `cue` binary surfaces the install hint.
///
/// `-c` (concrete) is load-bearing: without it `cue vet` reports
/// only the unhelpful "some instances are incomplete; use the -c
/// flag…" on an unresolved `claim.*` selector. `-c` surfaces the
/// precise diagnostic the user needs — e.g.
/// `app.spec.base.env.REDIS_URL: undefined field: redis:
/// ./Application.cue:5:67` — which is exactly the render-time
/// error the cue-cmp would hit.
fn run_cue_vet(root: &Path) -> std::result::Result<(), Vec<String>> {
    let out = match Command::new(cue_bin())
        .current_dir(root)
        .args(["vet", "-c", "./..."])
        .output()
    {
        Ok(out) => out,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Err(vec![CliError::CueNotFound.to_string()]);
        }
        Err(e) => return Err(vec![format!("running cue: {e}")]),
    };
    if out.status.success() {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&out.stderr);
    let msgs: Vec<String> = stderr
        .lines()
        .map(|l| l.trim_end())
        .filter(|l| !l.is_empty())
        .map(String::from)
        .collect();
    Err(if msgs.is_empty() {
        vec![format!(
            "cue vet failed (exit {})",
            out.status.code().unwrap_or(-1)
        )]
    } else {
        msgs
    })
}

/// `cue` binary path — honours `CUE_BIN` (as cli-core's
/// `cue::export` does) for custom installs / tests.
fn cue_bin() -> String {
    std::env::var("CUE_BIN").unwrap_or_else(|_| "cue".to_string())
}

// ─────────────────────────────────────────────────────────────
// Intra-bundle consistency — the LOCAL TWIN of the render layer
// (ADR 0063 §Decision 5) — now SHARED (WI-1127)
// ─────────────────────────────────────────────────────────────
//
// The four ordered checks, their row table and the refusal prose live in
// `cli_core::app_workspace::bundle`, shared with the Desktop. This command
// keeps the parts a second client must not inherit: the manifest-path
// discovery rules, the `cue vet -c` run, the `cue export .` that produces
// the ONE JSON document [`check_bundle_consistency`] and [`bundle_rows`]
// read, and the words [`format_roster`] and [`run_validate`] print.

/// Export the WHOLE package as one JSON document.
///
/// `.`, not `./...`, mirroring `entrypoint.sh:644` — `./...` matches
/// every package instance BELOW cwd as well, which would emit two
/// concatenated JSON documents for a package holding a helper
/// sub-package and leave this parse failing on trailing input. The temp
/// workspace is flat today (`lay_out_workspace` copies only top-level
/// `.cue` files), so the two are equivalent here; `.` is the request
/// that stays correct if that ever changes.
///
/// The document's own key order is deliberately NOT carried out of here.
/// It used to be — read off the raw text, since `serde_json` sorts into
/// a `BTreeMap` — on the belief that it was the sequence the sidecar
/// reads. It is not a sequence anything can rely on: see the sort rule
/// `bundle_rows` applies in `cli_core::app_workspace::bundle`.
///
/// A failure is an ERROR, never a silent skip. `cue vet -c ./...` has
/// already passed by the time this runs, so an export that then fails is
/// a genuine anomaly — and swallowing it would turn the four checks into
/// a guard that quietly stops guarding, which is the failure mode the
/// whole subphase is about.
fn cue_export_package(root: &Path) -> std::result::Result<serde_json::Value, Vec<String>> {
    let out = match Command::new(cue_bin())
        .current_dir(root)
        .args(["export", ".", "--out", "json"])
        .output()
    {
        Ok(out) => out,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Err(vec![CliError::CueNotFound.to_string()]);
        }
        Err(e) => return Err(vec![format!("running cue export: {e}")]),
    };
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        let mut msgs: Vec<String> = stderr
            .lines()
            .map(|l| l.trim_end())
            .filter(|l| !l.is_empty())
            .map(String::from)
            .collect();
        if msgs.is_empty() {
            msgs.push(format!(
                "cue export failed (exit {})",
                out.status.code().unwrap_or(-1)
            ));
        }
        return Err(msgs);
    }
    let raw = String::from_utf8_lossy(&out.stdout);
    let doc: serde_json::Value = serde_json::from_str(&raw)
        .map_err(|e| vec![format!("could not read the exported package as JSON: {e}")])?;
    Ok(doc)
}

/// The success output: `✓ valid` plus the bundle's roster.
///
/// A bare `✓ valid` cannot answer "how many workloads is this?", which
/// is the first question a bundle raises and the one that makes "my
/// workload never appeared" answerable — a wrapper whose `apiVersion` is
/// mistyped is not a workload, it is an inert struct, and the only
/// visible symptom is a roster one line shorter than expected.
///
/// The roster DOES appear at N=1, and that is the decision: one workload
/// prints two lines, which is still terse, and the count is exactly as
/// load-bearing there — a two-workload package whose second workload
/// silently failed to parse as one reports `1 workload`, and printing
/// nothing in that case would hide the only evidence. N=0 stays the bare
/// `✓ valid`: a package with no workloads at all is supporting CUE, and
/// an empty bulleted list under a "0 workloads" header says less than
/// the line above it.
fn format_roster(workloads: &[BundleWorkload]) -> Vec<String> {
    if workloads.is_empty() {
        return vec!["✓ valid".to_string()];
    }
    let mut out = vec![format!(
        "✓ valid — {} workload{}",
        workloads.len(),
        if workloads.len() == 1 { "" } else { "s" }
    )];
    for w in workloads {
        let name = if w.name.is_empty() {
            "(no metadata.name)"
        } else {
            &w.name
        };
        let ns = if w.namespace.is_empty() {
            "(not declared)"
        } else {
            &w.namespace
        };
        let mut line = format!("  • {name}  namespace {ns}");
        if !w.environments.is_empty() {
            line.push_str(&format!("  envs: {}", w.environments.join(", ")));
        }
        out.push(line);
    }
    out
}

/// Entry point for `apprafter app validate [manifest]`. Resolves
/// the manifest path, runs the cue-cmp-equivalent validation,
/// and prints the roster or the diagnostics. Returns `Err` (so
/// the process exits non-zero) on validation failure.
pub fn run_validate(arg: Option<PathBuf>) -> Result<()> {
    let cwd = std::env::current_dir()?;
    let manifest = resolve_manifest_path(arg.as_deref(), &cwd, &fs_path_kind)?;

    println!("Validating {} …", manifest.display());
    match validate_manifest_workloads(&manifest) {
        Ok(workloads) => {
            for line in format_roster(&workloads) {
                println!("{line}");
            }
            Ok(())
        }
        Err(msgs) => {
            eprintln!("✗ validation failed:");
            // One element is ONE finding, and a bundle refusal is a
            // multi-line one — so indent per LINE rather than per
            // element, and leave blank lines bare rather than emitting
            // two trailing spaces. The count below then reports findings
            // (a refusal is 1), not the lines it happens to occupy.
            for m in &msgs {
                for line in m.lines() {
                    if line.is_empty() {
                        eprintln!();
                    } else {
                        eprintln!("  {line}");
                    }
                }
            }
            Err(CliError::Other(format!(
                "manifest {} failed validation ({} error{}).",
                manifest.display(),
                msgs.len(),
                if msgs.len() == 1 { "" } else { "s" }
            )))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cli_core::app_workspace::PACKAGE_SCOPE_KEY;
    use std::collections::HashSet;
    use std::fs;
    use tempfile::tempdir;

    // ── resolve_manifest_path — pure discovery rules ──────────

    /// A probe that reports every listed path as a FILE and everything
    /// else as missing.
    fn files(paths: &[&str]) -> impl Fn(&Path) -> PathKind {
        let present: HashSet<PathBuf> = paths.iter().map(PathBuf::from).collect();
        move |p: &Path| {
            if present.contains(p) {
                PathKind::File
            } else {
                PathKind::Missing
            }
        }
    }

    /// A probe that reports every listed path as a DIRECTORY.
    fn dirs(paths: &[&str]) -> impl Fn(&Path) -> PathKind {
        let present: HashSet<PathBuf> = paths.iter().map(PathBuf::from).collect();
        move |p: &Path| {
            if present.contains(p) {
                PathKind::Dir
            } else {
                PathKind::Missing
            }
        }
    }

    #[test]
    fn resolve_explicit_arg_wins_when_present() {
        let cwd = Path::new("/work");
        let arg = Path::new("custom/My.cue");
        let got = resolve_manifest_path(Some(arg), cwd, &files(&["/work/custom/My.cue"])).unwrap();
        assert_eq!(got, PathBuf::from("/work/custom/My.cue"));
    }

    #[test]
    fn resolve_explicit_absolute_arg_used_verbatim() {
        let cwd = Path::new("/work");
        let arg = Path::new("/elsewhere/App.cue");
        let got = resolve_manifest_path(Some(arg), cwd, &files(&["/elsewhere/App.cue"])).unwrap();
        assert_eq!(got, PathBuf::from("/elsewhere/App.cue"));
    }

    #[test]
    fn resolve_explicit_directory_arg_is_the_bundle() {
        // `apprafter app validate .` and `… apprafter/` are the forms
        // that always read the WHOLE package; a directory argument must
        // survive rule 1 unchanged.
        let cwd = Path::new("/work");
        let got = resolve_manifest_path(
            Some(Path::new("apprafter")),
            cwd,
            &dirs(&["/work/apprafter"]),
        )
        .unwrap();
        assert_eq!(got, PathBuf::from("/work/apprafter"));
    }

    #[test]
    fn resolve_explicit_missing_arg_errors() {
        let cwd = Path::new("/work");
        let arg = Path::new("nope.cue");
        let err = resolve_manifest_path(Some(arg), cwd, &|_| PathKind::Missing).unwrap_err();
        assert!(
            err.to_string().contains("does not exist"),
            "missing explicit arg must error with 'does not exist'; got: {err}"
        );
    }

    // THE BUG THIS FILE SHIPPED: rule 2 resolved the FILE
    // `apprafter/Application.cue`, so `lay_out_workspace` copied that
    // one file and every sibling of a multi-file bundle was dropped
    // before any check could see it. A bundle is a PACKAGE — the
    // directory is the answer.
    #[test]
    fn resolve_defaults_to_the_apprafter_bundle_directory() {
        let cwd = Path::new("/work");
        let got = resolve_manifest_path(None, cwd, &dirs(&["/work/apprafter"])).unwrap();
        assert_eq!(
            got,
            PathBuf::from("/work/apprafter"),
            "the default must be the bundle DIRECTORY; resolving one file of it makes every \
             cross-workload check see N=1 and silently pass"
        );
    }

    #[test]
    fn resolve_single_cue_in_cwd_when_no_bundle_directory() {
        // No apprafter/ directory, but cwd itself holds *.cue — cwd IS
        // the package.
        let dir = tempdir().unwrap();
        fs::write(dir.path().join("App.cue"), "package x\n").unwrap();
        let got = resolve_manifest_path(None, dir.path(), &fs_path_kind).unwrap();
        assert_eq!(got, dir.path());
    }

    #[test]
    fn resolve_errors_when_no_manifest_found() {
        // Empty dir, no bundle directory, no *.cue.
        let dir = tempdir().unwrap();
        let err = resolve_manifest_path(None, dir.path(), &fs_path_kind).unwrap_err();
        let msg = err.to_string();
        assert!(
            msg.contains("no manifest found") && msg.contains("apprafter app validate"),
            "empty cwd must error pointing at an explicit path; got: {msg}"
        );
    }

    // Running from INSIDE the bundle directory used to be the second
    // half of the same defect: N `*.cue` read as "ambiguous, pass the
    // manifest explicitly", and following that advice literally named
    // one file — i.e. the error's own remedy reproduced the
    // half-validation. cwd holding `*.cue` means cwd is the package.
    #[test]
    fn resolve_from_inside_the_bundle_directory_takes_the_whole_package() {
        let dir = tempdir().unwrap();
        fs::write(dir.path().join("Application.cue"), "package x\n").unwrap();
        fs::write(dir.path().join("Application-preview.cue"), "package x\n").unwrap();
        let got = resolve_manifest_path(None, dir.path(), &fs_path_kind).unwrap();
        assert_eq!(
            got,
            dir.path(),
            "two `*.cue` in cwd is a two-file package, not an ambiguity to push back to the user"
        );
    }

    #[test]
    fn resolve_bundle_directory_preferred_over_a_cwd_cue() {
        // Both an apprafter/ directory AND a cwd *.cue exist — the
        // convention directory must win.
        let cwd = Path::new("/work");
        let got = resolve_manifest_path(None, cwd, &dirs(&["/work/apprafter"])).unwrap();
        assert_eq!(got, PathBuf::from("/work/apprafter"));
    }

    // ── WORKSPACE_SCHEMAS / union_needs — moved with the recipe to
    //    cli-core::app_workspace (WI-1079); the mirror and the pure-union
    //    gates run over the ONE copy there. ──────────────────────
    //
    // ── sorted_keys / the four checks / the roster rows — moved to
    //    cli-core::app_workspace::bundle (WI-1127); the pure gates over
    //    those run there too, and the cue-driven twin cases below still
    //    exercise THIS command's composition end to end. ──────────────

    // ── validate_manifest — real cue accept/reject ────────────
    //
    // These exercise the full cue-cmp-equivalent pipeline against
    // the `cue` binary. `cue` is provided by the repo's `nix
    // develop` shell (or `~/bin/cue` → `nix run nixpkgs#cue`), so
    // the gate command runs them with `cue` on PATH. If `cue` is
    // genuinely unavailable the test FAILS LOUDLY (no silent skip)
    // — local validation parity is load-bearing and an absent cue
    // must be visible, not swept under a green run.

    fn cue_available() -> bool {
        Command::new(cue_bin())
            .arg("version")
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false)
    }

    /// Write a manifest into `<dir>/apprafter/Application.cue`
    /// (the scaffold convention) and return that file path.
    fn write_manifest(dir: &Path, body: &str) -> PathBuf {
        let app_dir = dir.join("apprafter");
        fs::create_dir_all(&app_dir).unwrap();
        let f = app_dir.join("Application.cue");
        fs::write(&f, body).unwrap();
        f
    }

    const VALID_MANIFEST: &str = r#"package apprafter

import v1alpha1 "apprafter.io/schemas/v1alpha1"

app: v1alpha1.#Application & {
	metadata: {
		name:      "demo"
		namespace: "apprafter"
	}
	spec: base: {
		image: "nginxdemos/hello:plain-text"
		needs: {
			pg: {}
		}
		env: {
			DATABASE_URL: claim.pg.url
			STRIPE_KEY: secret: "stripe/api-key"
		}
	}
}
"#;

    // Undeclared need: references claim.redis.url but only pg is
    // declared → the generated `claim` binding has no `redis` key
    // → bare selector fails to resolve → cue error.
    const UNDECLARED_NEED_MANIFEST: &str = r#"package apprafter

import v1alpha1 "apprafter.io/schemas/v1alpha1"

app: v1alpha1.#Application & {
	metadata: {
		name:      "demo"
		namespace: "apprafter"
	}
	spec: base: {
		image: "nginxdemos/hello:plain-text"
		needs: {
			pg: {}
		}
		env: {
			REDIS_URL: claim.redis.url
		}
	}
}
"#;

    #[test]
    fn validate_accepts_valid_claim_and_secret_manifest() {
        assert!(
            cue_available(),
            "`cue` not runnable — local validation parity is load-bearing; \
             run under `nix develop` (or ensure ~/bin/cue shim is present). \
             Refusing to silently pass."
        );
        let dir = tempdir().unwrap();
        let manifest = write_manifest(dir.path(), VALID_MANIFEST);
        let res = validate_manifest(&manifest);
        assert!(
            res.is_ok(),
            "valid manifest (needs.pg + claim.pg.url + secret) must pass; got: {:?}",
            res.unwrap_err()
        );
    }

    #[test]
    fn validate_rejects_undeclared_claim_reference() {
        assert!(
            cue_available(),
            "`cue` not runnable — refusing to silently pass (see sibling test)."
        );
        let dir = tempdir().unwrap();
        let manifest = write_manifest(dir.path(), UNDECLARED_NEED_MANIFEST);
        let res = validate_manifest(&manifest);
        assert!(
            res.is_err(),
            "claim.redis.url with only needs.pg declared must FAIL validation"
        );
    }

    #[test]
    fn validate_accepts_manifest_passed_as_directory() {
        // The CLI may resolve to either the file or the holding dir;
        // validate_manifest accepts both. Directory form copies every
        // *.cue in.
        assert!(
            cue_available(),
            "`cue` not runnable — refusing to silently pass."
        );
        let dir = tempdir().unwrap();
        write_manifest(dir.path(), VALID_MANIFEST);
        let app_dir = dir.path().join("apprafter");
        let res = validate_manifest(&app_dir);
        assert!(
            res.is_ok(),
            "directory form must validate; got: {:?}",
            res.err()
        );
    }

    // Manifest with declared `spec.environments` and NO vendored
    // `cue.mod` (write_manifest writes only Application.cue) — exactly
    // the post-2.12 layout that silently emptied the wizard env picker
    // because a bare `cue export` can't resolve the schema import.
    const ENV_MANIFEST: &str = r#"package apprafter

import v1alpha1 "apprafter.io/schemas/v1alpha1"

landing: v1alpha1.#Application & {
	metadata: {
		name:      "landing"
		namespace: "procvue"
	}
	spec: base: {
		image: "ghcr.io/procvue/landing:latest"
		expose: {
			port:     8080
			network:  "public"
			hostname: "procvue.com"
		}
	}
	spec: environments: {
		dev: expose: {
			port:    8080
			network: "internal"
		}
		prod: replicas: 2
	}
}
"#;

    #[test]
    fn parse_application_injected_reads_environments_without_vendored_schema() {
        assert!(
            cue_available(),
            "`cue` not runnable — local schema injection is load-bearing; \
             run under `nix develop` (or ensure ~/bin/cue shim is present). \
             Refusing to silently pass."
        );
        let dir = tempdir().unwrap();
        write_manifest(dir.path(), ENV_MANIFEST);
        let app_dir = dir.path().join("apprafter");
        // No cue.mod was written — the injected workspace must supply
        // the schema so `import "apprafter.io/schemas/v1alpha1"` resolves.
        let manifest = parse_application_injected(&app_dir)
            .expect("injected parse must resolve the schema import without a vendored cue.mod");
        let mut envs: Vec<String> = manifest
            .spec
            .environments
            .map(|m| m.keys().cloned().collect())
            .unwrap_or_default();
        envs.sort();
        assert_eq!(
            envs,
            vec!["dev".to_string(), "prod".to_string()],
            "wizard env picker (via get_manifest_environments) must see the declared envs"
        );
    }

    // ── Intra-bundle consistency: the LOCAL TWIN of the render-layer
    //    guards (ADR 0063 §Decision 5, subphase 2.27b) ──────────────
    //
    // 2.27a taught `argocd-cue-cmp/entrypoint.sh` to REFUSE four ways a
    // manifest package can contradict itself. ADR 0063 §Decision 5 puts
    // `apprafter app validate` on the same row of its enforcement table
    // ("cue-cmp `exit 1` + `validate`"), so a bundle the sidecar refuses
    // at sync must be refused here, on the laptop, first.
    //
    // These tests drive `validate_manifest` from the SIDECAR'S OWN
    // FIXTURES — `argocd-cue-cmp/testdata/bundle-*`, built and
    // mutation-tested in 2.27a — rather than from private copies. That is
    // the whole point: two layers asserting the same rule against two
    // sets of fixtures drift silently, and the drift shows up as a
    // manifest that validates clean and then reddens an Argo CD tile,
    // which is exactly the inverted promise 2.27b exists to restore.
    // The sidecar half of the pair asserts the same directories in
    // `argocd-cue-cmp/test-inject.sh` §5; sharing the fixtures is what
    // makes the two halves one gate rather than two.

    /// Repository root, derived from this crate's manifest directory.
    fn repo_root() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .ancestors()
            .nth(2)
            .expect("cli/platform-cli is two levels below the repo root")
            .to_path_buf()
    }

    /// Copy `argocd-cue-cmp/testdata/<name>/apprafter/` into a fresh
    /// temp dir and return the guard plus the copied directory.
    ///
    /// COPIED, never validated in place. `validate_manifest` itself only
    /// reads, but its sibling layer — the real `entrypoint.sh` the parity
    /// script runs over these same directories — writes `cue.mod/` and
    /// `apprafter_claim_gen.cue` into whatever it renders, and these
    /// fixtures are committed. One rule for both layers is cheaper than
    /// remembering which one is safe.
    ///
    /// Only top-level files are copied, which is what `lay_out_workspace`
    /// would have taken anyway — `inject-fixture-multi/` ships a
    /// `cue.mod/` of its own and the temp workspace supplies that.
    fn sidecar_fixture(name: &str) -> (tempfile::TempDir, PathBuf) {
        let src = repo_root()
            .join("argocd-cue-cmp")
            .join("testdata")
            .join(name)
            .join("apprafter");
        assert!(
            src.is_dir(),
            "cue-cmp fixture '{name}' is missing at {} — the CLI checks and the \
             sidecar checks share these fixtures on purpose; do not fork a copy",
            src.display()
        );
        let tmp = tempdir().unwrap();
        let dst = tmp.path().join("apprafter");
        fs::create_dir_all(&dst).unwrap();
        for entry in fs::read_dir(&src).unwrap() {
            let p = entry.unwrap().path();
            if p.is_file() {
                fs::copy(&p, dst.join(p.file_name().unwrap())).unwrap();
            }
        }
        (tmp, dst)
    }

    const CUE_REQUIRED: &str = "`cue` not runnable — the intra-bundle checks ARE the local twin \
         of the render layer and a skipped run is a silently missing guard; \
         run under `nix develop` (or ensure the ~/bin/cue shim is present).";

    /// Validate a sidecar fixture and return the refusal, joined.
    fn refuse(name: &str) -> String {
        assert!(cue_available(), "{CUE_REQUIRED}");
        let (_guard, dir) = sidecar_fixture(name);
        let Err(err) = validate_manifest(&dir) else {
            panic!(
                "ADR 0063 §5: the cue-cmp sidecar REFUSES fixture '{name}' at render; \
                 `app validate` is its local twin and must refuse it too, not answer `✓ valid`"
            )
        };
        err.join("\n")
    }

    /// Validate a sidecar fixture that must stay VALID.
    fn accept(name: &str) {
        assert!(cue_available(), "{CUE_REQUIRED}");
        let (_guard, dir) = sidecar_fixture(name);
        if let Err(msgs) = validate_manifest(&dir) {
            panic!(
                "ADR 0063 §5: the cue-cmp sidecar renders fixture '{name}' at rc=0; \
                 `app validate` must not refuse what the cluster accepts. Got:\n{}",
                msgs.join("\n")
            );
        }
    }

    // (1) Style A mixed with Style B.
    #[test]
    fn validate_refuses_a_bundle_mixing_package_scope_with_named_wrappers() {
        let msg = refuse("bundle-mixed-style");
        assert!(
            msg.contains("bundle is inconsistent"),
            "the refusal must carry the sidecar's own marker so one finding reads as \
             one finding in both places; got:\n{msg}"
        );
        assert!(
            msg.contains("package-scope manifest mixed with named wrapper"),
            "mixed style — the summary must name the finding in the sidecar's words; got:\n{msg}"
        );
        assert!(
            msg.contains("wrapped"),
            "mixed style — the summary must name the wrapper that would be dropped; got:\n{msg}"
        );
    }

    // (2) Divergent metadata.namespace.
    #[test]
    fn validate_refuses_a_bundle_whose_workloads_declare_two_namespaces() {
        let msg = refuse("bundle-split-ns");
        assert!(
            msg.contains("2 different namespaces"),
            "namespaces — the summary must name the divergence; got:\n{msg}"
        );
        assert!(
            msg.contains(r#"nsOne -> "one""#) && msg.contains(r#"nsTwo -> "two""#),
            "namespaces — the summary must name BOTH workloads and their values; got:\n{msg}"
        );
        assert!(
            !msg.contains("spec.environment:"),
            "namespaces — the environment check must not also fire; got:\n{msg}"
        );
    }

    // (3) Duplicate (namespace, name).
    #[test]
    fn validate_refuses_a_bundle_with_a_duplicate_namespace_name_pair() {
        let msg = refuse("bundle-dup-name");
        assert!(
            msg.contains("share one (namespace, name)"),
            "identity — the summary must name the rule; got:\n{msg}"
        );
        assert!(
            msg.contains("dup-demo/dup-app"),
            "identity — the summary must name the colliding identity; got:\n{msg}"
        );
        assert!(
            msg.contains("dupOne, dupTwo"),
            "identity — the summary must name both workloads that declared it; got:\n{msg}"
        );
    }

    // (4) Divergent spec.environment — both declared.
    #[test]
    fn validate_refuses_a_bundle_whose_workloads_declare_two_environments() {
        let msg = refuse("bundle-split-env");
        assert!(
            msg.contains("2 different environments"),
            "environments — the summary must name the divergence; got:\n{msg}"
        );
        assert!(
            msg.contains(r#"envOne -> "dev""#) && msg.contains(r#"envTwo -> "prod""#),
            "environments — the summary must name BOTH workloads and their values; got:\n{msg}"
        );
    }

    // (4) Divergent spec.environment — the PARTIAL form. The sidecar
    // counts an ABSENT `spec.environment` as its own distinct value
    // (`entrypoint.sh` check (4)): absent is not "unspecified pending a
    // default", it is the BASE-ONLY deploy, and unlike a namespace there
    // is no `destination.environment` on the registration to fill it in.
    // The two layers must agree on that or the local twin is a different
    // rule wearing the same name.
    #[test]
    fn validate_counts_an_absent_environment_as_its_own_value() {
        let msg = refuse("bundle-env-partial");
        assert!(
            msg.contains("2 different environments"),
            "declared-vs-absent — absent must count as its own value; got:\n{msg}"
        );
        assert!(
            msg.contains("(not declared)"),
            "declared-vs-absent — the summary must spell out the absent side; got:\n{msg}"
        );
        assert!(
            msg.contains("partialDeclared") && msg.contains("partialAbsent"),
            "declared-vs-absent — the summary must name both workloads; got:\n{msg}"
        );
    }

    // NEGATIVE: the row filter carries an apiVersion predicate, never
    // `kind == "Application"` alone. Argo CD's own CRD is
    // `argoproj.io/v1alpha1, kind: Application` — the one foreign
    // apiVersion that collides exactly with ours — and it lives in
    // `argocd` with no `spec.environment`, so a kind-only filter reads
    // this package as two namespaces AND two environments and refuses a
    // bundle that is not inconsistent at all.
    #[test]
    fn validate_accepts_a_foreign_application_kind_beside_a_workload() {
        accept("bundle-foreign-kind");
    }

    // NEGATIVE: the strongest non-regression signal available locally —
    // two workloads that agree on everything the checks look at must
    // still validate clean and silently.
    #[test]
    fn validate_accepts_a_consistent_two_workload_bundle() {
        accept("inject-fixture-multi");
    }

    // ── The DEFAULT invocation, over a MULTI-FILE bundle ───────────
    //
    // Every check above hands `validate_manifest` the fixture DIRECTORY,
    // which is the one form that always read the whole package. The bare
    // `apprafter app validate` does not: it goes through
    // `resolve_manifest_path` first, and that is where a bundle used to
    // be reduced to one file of itself.
    //
    // All seven fixtures those checks share are a single `.cue` file, so
    // none of them could tell the two apart — a one-file package is the
    // same package whether you name the file or the directory. The two
    // fixtures below are the ones that can, and they are modelled on
    // this repository's own `landing/web/apprafter/`, the only
    // multi-file bundle that exists today.
    //
    // These drive resolution and validation TOGETHER, deliberately.
    // Splitting them would leave each half green while the command they
    // compose stays wrong, which is exactly the state that shipped.

    /// Run the bare `apprafter app validate` — no argument, from the
    /// directory that HOLDS the fixture's `apprafter/` — and return what
    /// the command would have reported.
    ///
    /// The `TempDir` guard rides along in the return so the caller keeps
    /// the fixture alive for the length of the assertion.
    fn bare_validate(
        name: &str,
    ) -> (
        tempfile::TempDir,
        PathBuf,
        std::result::Result<Vec<BundleWorkload>, Vec<String>>,
    ) {
        assert!(cue_available(), "{CUE_REQUIRED}");
        let (guard, dir) = sidecar_fixture(name);
        let cwd = dir
            .parent()
            .expect("the fixture's apprafter/ has a parent")
            .to_path_buf();
        let resolved = resolve_manifest_path(None, &cwd, &fs_path_kind)
            .unwrap_or_else(|e| panic!("the bare command must resolve fixture '{name}': {e}"));
        let outcome = validate_manifest_workloads(&resolved);
        (guard, resolved, outcome)
    }

    #[test]
    fn validate_reads_every_file_of_a_multi_file_bundle_by_default() {
        let (_guard, resolved, outcome) = bare_validate("bundle-multi-file");
        assert!(
            resolved.is_dir(),
            "the bare command must resolve the bundle DIRECTORY, not one file of it; got {}",
            resolved.display()
        );
        let workloads = outcome.unwrap_or_else(|msgs| {
            panic!(
                "the consistent multi-file bundle must validate; got:\n{}",
                msgs.join("\n")
            )
        });
        // The SET, not the sequence — `validate_orders_workloads_the_way_the_sidecar_does`
        // owns the order, so each defect keeps a test of its own.
        let mut names: Vec<&str> = workloads.iter().map(|w| w.name.as_str()).collect();
        names.sort_unstable();
        assert_eq!(
            names,
            vec!["multi-file-web", "multi-file-web-preview"],
            "a two-FILE bundle is two workloads. Reporting one is the shape that shipped: the \
             sibling file was dropped at resolution, so all four cross-workload checks saw N=1 \
             and none of them could fire"
        );
    }

    #[test]
    fn validate_refuses_a_multi_file_bundle_that_contradicts_itself_by_default() {
        let (_guard, _resolved, outcome) = bare_validate("bundle-multi-file-split-ns");
        let Err(msgs) = outcome else {
            panic!(
                "the cue-cmp sidecar REFUSES this bundle at render (`bundle is inconsistent: \
                 workloads declare 2 different namespaces`); the bare `app validate` answering \
                 `✓ valid` is the local twin returning the OPPOSITE verdict"
            )
        };
        let msg = msgs.join("\n");
        assert!(
            msg.contains("2 different namespaces"),
            "the refusal must name the divergence in the sidecar's words; got:\n{msg}"
        );
        assert!(
            msg.contains(r#"splitFileWeb -> "prod""#)
                && msg.contains(r#"splitFileWebPreview -> "preview""#),
            "the refusal must name BOTH workloads and their values, across the file boundary; \
             got:\n{msg}"
        );
    }

    // Workload ORDER on the fixture shaped like this repository's own
    // `landing/web/apprafter/` — prod in `Application.cue`, preview in
    // `Application-preview.cue`. Both layers sort by top-level key, so
    // `multiFileWeb` leads `multiFileWebPreview` here whatever cue each
    // end is running. `cue def ./...` — which `top_level_names` reads —
    // follows FILE order and puts the preview first, which is the
    // reverse sequence the CLI printed until 2.27b.
    //
    // The rule itself is pinned by
    // `validate_orders_workloads_by_top_level_key`; this case is the
    // real-world shape it has to hold on.
    #[test]
    fn validate_orders_workloads_the_way_the_sidecar_does() {
        let (_guard, _resolved, outcome) = bare_validate("bundle-multi-file");
        let workloads = outcome.expect("the consistent multi-file bundle must validate");
        assert_eq!(
            format_roster(&workloads),
            vec![
                "✓ valid — 2 workloads".to_string(),
                "  • multi-file-web  namespace multi-file".to_string(),
                "  • multi-file-web-preview  namespace multi-file".to_string(),
            ],
            "the roster must follow the sorted key order — the sequence the sidecar's `jq \
             to_entries | sort_by(.key)` walks — so one finding reads as one finding in both \
             places"
        );

        // And the same order in a REFUSAL, which is the line Argo CD
        // truncates onto the Application tile.
        let (_g2, _r2, refused) = bare_validate("bundle-multi-file-split-ns");
        let msg = refused
            .expect_err("the split-namespace bundle must be refused")
            .join("\n");
        let web = msg
            .find("splitFileWeb ->")
            .expect("summary names the prod workload");
        let preview = msg
            .find("splitFileWebPreview ->")
            .expect("summary names the preview workload");
        assert!(
            web < preview,
            "the refusal must list the workloads in the sidecar's order; got:\n{msg}"
        );
    }

    // The ORDER RULE itself, on the fixture built to break every other
    // candidate rule.
    //
    // `validate_orders_workloads_the_way_the_sidecar_does` above is
    // satisfied by anything that happens to put `multiFileWeb` first, and
    // `cue export`'s own key order is one such rule on SOME cue versions.
    // That is how it became the rule here: measured on a developer
    // shell's cue v0.16.0, asserted, and then red in CI, which installs
    // the v0.10.0 the sidecar image pins. The export order is an
    // evaluator detail, not a CUE contract — and the two layers do not
    // even run the same binary, since this one uses whatever `cue` the
    // developer has and the sidecar uses the one baked into its image.
    //
    // `bundle-key-order/` pins the rule instead of an observation: over
    // its four keys the sorted sequence, cue v0.10.0's export and cue
    // v0.16.0's export are three different sequences, and `metadata.name`
    // runs opposite to the key order, so sorting by what is printed is
    // red too.
    #[test]
    fn validate_orders_workloads_by_top_level_key() {
        let (_guard, _resolved, outcome) = bare_validate("bundle-key-order");
        let workloads = outcome.unwrap_or_else(|msgs| {
            panic!(
                "the four-workload order fixture is consistent and must validate; got:\n{}",
                msgs.join("\n")
            )
        });
        assert_eq!(
            workloads.iter().map(|w| w.key.as_str()).collect::<Vec<_>>(),
            vec!["apiTier", "cacheTier", "jobsTier", "webTier"],
            "workloads are ordered by TOP-LEVEL KEY — the one sequence no cue version gets to \
             move, and therefore the only one this layer and the sidecar can both hold"
        );
        assert_eq!(
            format_roster(&workloads),
            vec![
                "✓ valid — 4 workloads".to_string(),
                "  • keyorder-zulu  namespace keyorder".to_string(),
                "  • keyorder-yankee  namespace keyorder".to_string(),
                "  • keyorder-xray  namespace keyorder".to_string(),
                "  • keyorder-whiskey  namespace keyorder".to_string(),
            ],
            "the printed roster carries that order through — the names run opposite to it on \
             purpose, so a roster sorted by what it displays fails here"
        );

        // And the same order in a REFUSAL, which is the line Argo CD
        // truncates onto the Application tile.
        let (_g2, _r2, refused) = bare_validate("bundle-key-order-split-ns");
        let msg = refused
            .expect_err("the split-namespace order fixture must be refused")
            .join("\n");
        let mut prev = 0usize;
        for key in ["apiTier ->", "cacheTier ->", "jobsTier ->", "webTier ->"] {
            let at = msg
                .find(key)
                .unwrap_or_else(|| panic!("the refusal must name '{key}'; got:\n{msg}"));
            assert!(
                at >= prev,
                "the refusal summary must be sorted by key — '{key}' came too early; got:\n{msg}"
            );
            prev = at;
        }
    }

    // A Style-A (unwrapped) package renders exactly ONE row into the
    // table, so all three cross-workload checks are no-ops on it. That
    // is what keeps every pre-bundle single-manifest layout working;
    // assert it rather than assume it.
    #[test]
    fn validate_still_accepts_an_unwrapped_style_a_manifest() {
        assert!(cue_available(), "{CUE_REQUIRED}");
        let dir = tempdir().unwrap();
        let manifest = write_manifest(
            dir.path(),
            "package apprafter\n\
             \n\
             apiVersion: \"apprafter.io/v1alpha1\"\n\
             kind:       \"Application\"\n\
             metadata: {\n\
             \tname:      \"style-a\"\n\
             \tnamespace: \"apprafter\"\n\
             }\n\
             spec: base: image: \"nginxdemos/hello:plain-text\"\n",
        );
        let workloads = validate_manifest_workloads(&manifest)
            .expect("an unwrapped Style-A manifest must still validate");
        assert_eq!(
            workloads.len(),
            1,
            "Style A is exactly one row — got {workloads:?}"
        );
        assert_eq!(workloads[0].key, PACKAGE_SCOPE_KEY);
        assert_eq!(workloads[0].name, "style-a");
    }

    // ── the success roster ────────────────────────────────────

    fn wl(key: &str, name: &str, ns: &str, envs: &[&str]) -> BundleWorkload {
        BundleWorkload {
            key: key.to_string(),
            namespace: ns.to_string(),
            name: name.to_string(),
            environment: String::new(),
            environments: envs.iter().map(|e| e.to_string()).collect(),
        }
    }

    #[test]
    fn validate_roster_names_every_workload_of_a_bundle() {
        let ws = vec![
            wl("api", "acme-api", "acme", &["dev", "prod"]),
            wl("web", "acme-web", "acme", &["dev", "prod"]),
        ];
        assert_eq!(
            format_roster(&ws),
            vec![
                "✓ valid — 2 workloads".to_string(),
                "  • acme-api  namespace acme  envs: dev, prod".to_string(),
                "  • acme-web  namespace acme  envs: dev, prod".to_string(),
            ],
            "the roster answers 'how many workloads is this?', which a bare `✓ valid` cannot"
        );
    }

    #[test]
    fn validate_roster_at_one_workload_is_two_lines() {
        // The decision, pinned: the roster DOES appear at N=1. The count
        // is as load-bearing there as anywhere — a package whose second
        // workload silently failed to parse as one reports `1 workload`,
        // and printing nothing would hide the only evidence of that.
        assert_eq!(
            format_roster(&[wl("app", "solo", "apprafter", &[])]),
            vec![
                "✓ valid — 1 workload".to_string(),
                "  • solo  namespace apprafter".to_string(),
            ],
            "N=1 prints the count and one bullet — and NO `envs:` segment when none are declared"
        );
    }

    #[test]
    fn validate_roster_with_no_workloads_stays_bare() {
        assert_eq!(
            format_roster(&[]),
            vec!["✓ valid".to_string()],
            "a package with no workloads is supporting CUE; a '0 workloads' header plus an \
             empty list says less than the line above it"
        );
    }

    #[test]
    fn validate_roster_spells_out_an_undeclared_namespace() {
        assert_eq!(
            format_roster(&[wl("app", "nsless", "", &[])]),
            vec![
                "✓ valid — 1 workload".to_string(),
                "  • nsless  namespace (not declared)".to_string(),
            ],
            "an absent namespace is filled in by the registration's destination.namespace, \
             which this layer cannot see — say so rather than print an empty field"
        );
    }

    #[test]
    fn validate_roster_reads_a_real_two_workload_fixture() {
        // End-to-end: the roster comes off the SAME filtered row set the
        // checks use, against the sidecar's own consistent fixture.
        assert!(cue_available(), "{CUE_REQUIRED}");
        let (_guard, dir) = sidecar_fixture("inject-fixture-multi");
        let workloads =
            validate_manifest_workloads(&dir).expect("the consistent bundle must validate");
        assert_eq!(
            format_roster(&workloads),
            vec![
                "✓ valid — 2 workloads".to_string(),
                "  • inject-multi-one  namespace (not declared)".to_string(),
                "  • inject-multi-two  namespace (not declared)".to_string(),
            ],
            "declaration order, both workloads, no invented namespace"
        );
    }

    #[test]
    fn validate_roster_omits_the_foreign_kind_object() {
        // The roster is a roster of WORKLOADS. `bundle-foreign-kind`
        // ships an `argoproj.io` Application beside one, and the row
        // filter's apiVersion predicate is what keeps it out of both the
        // checks and this list.
        assert!(cue_available(), "{CUE_REQUIRED}");
        let (_guard, dir) = sidecar_fixture("bundle-foreign-kind");
        let workloads =
            validate_manifest_workloads(&dir).expect("the foreign-kind fixture must validate");
        assert_eq!(
            workloads
                .iter()
                .map(|w| w.name.as_str())
                .collect::<Vec<_>>(),
            vec!["foreign-web"],
            "only the apprafter.io workload is a workload of this bundle"
        );
    }
}
