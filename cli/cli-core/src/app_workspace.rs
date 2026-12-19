// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The injected render workspace (D.6, WI-1079): the ONE recipe that lays a
//! manifest package into a scratch directory with the CURRENT shipped schema
//! and the generated `claim` binding, so `cue` evaluates it exactly as the
//! cue-cmp sidecar does at render time.
//!
//! Why a scratch workspace at all (subphase 2.12g, ADR 0046 Decisions #6 +
//! #7): the manifest's `env` block uses BARE `claim.<type>.<field>`
//! selectors (and the named `claim.<type>.<name>.<field>` form). `claim` is
//! a CUE lexical reference that resolves against a top-level `claim` binding
//! the user does NOT vendor — it is generated at RENDER time by the cue-cmp
//! (`argocd-cue-cmp/entrypoint.sh`) into Argo CD's ephemeral checkout, never
//! committed. A raw `cue vet` / `cue export` on the user's repo fails
//! "reference claim not found", and post-2.12 manifests don't vendor the
//! schema either, so a bare export fails "no cue.mod/module.cue file".
//!
//! The recipe reproduces EXACTLY the cue-cmp's render-time pipeline:
//!
//!   1. [`lay_out_workspace`] lays the CURRENT schema this CLI ships with
//!      into `cue.mod/pkg/apprafter.io/schemas/v1alpha1/` (the same
//!      `include_str!`'d sources scaffold used to vendor — inject-wins, no
//!      version drift), writes a `cue.mod/module.cue` render-workspace
//!      module, and copies the user's manifest in,
//!   2. [`generate_claim_binding`] TWO-PASS generates the
//!      `apprafter_claim_gen.cue` sibling (pass-1 permissive stub → extract
//!      the env-agnostic union of `needs` from base + every
//!      `environments[*]` → pass-2 emit the concrete `claim` binding running
//!      the comprehension IN the manifest's package against the
//!      cross-package `#ClaimFieldsFor` table),
//!   3. the caller runs `cue` — `vet -c ./...` (validate) or `export .`
//!      ([`crate::manifest`]'s typed parse) — and both never disagree with
//!      the sidecar, because the inputs are identical.
//!
//! Every cue child the recipe starts runs through a RUNNER
//! ([`CueRun`]): the CLI's [`blocking_run`] is exactly the plain blocking
//! `output()` calls the recipe made when it lived in `app_validate` (same
//! spawn, same captured streams, argv verbatim — CLI parity), and a bounded
//! client supplies its own runner that runs each child under a timeout and
//! a cancel token, reporting [`CueRunError::Stopped`] to abort the whole
//! recipe (WI-1079: the desktop's read is bounded and cancellable as a
//! whole, claim-binding `def`/`export` probes included — a stopped probe
//! is never silently read as "no claims").
//!
//! This moved here (WI-1079) from `platform-cli`'s `commands::app_validate`
//! so the Add wizard's selected-project read in `apprafter-core` evaluates
//! the SAME workspace recipe rather than growing a second schema copy, a
//! second claim generator or a regex parser. Everything here is
//! env-free on purpose: the caller names the `cue` binary explicitly — the
//! CLI from its `CUE_BIN`-aware helper, the desktop from its Context's tool
//! resolution — so the recipe runs under either client's sandbox rules and
//! the CUE argv never changes.

use std::path::Path;
use std::process::Command;

use serde_json::Value;

use crate::{CliError, Result};

mod bundle;

/// The pure intra-bundle analysis (`app_workspace::bundle`, WI-1127): the
/// four consistency refusals and the workload roster, as functions over the
/// ONE JSON document `cue export . --out json` produces. `pub` so the
/// CLI's `app validate` and a desktop client consume the SAME ordered
/// checks and the SAME row type rather than forking either; the module
/// itself stays private — this re-export list is the whole shared surface.
pub use bundle::{bundle_rows, check_bundle_consistency, BundleWorkload, PACKAGE_SCOPE_KEY};

/// Every AppRafter `v1alpha1` schema file, embedded at compile time. The
/// recipe lays these into the scratch workspace's `cue.mod/pkg/`
/// (inject-wins) so the manifest's
/// `import "apprafter.io/schemas/v1alpha1"` resolves against the schema THIS
/// CLI ships with (no vendored-copy drift — ADR 0046 Decision #7).
///
/// The WHOLE package, not just `types` + `application`: the import is of the
/// package, so a manifest naming any other kind in it (`#SharedVolume`,
/// `#SourceCredential`, …) previously hit "undefined field" from a *partial*
/// injection — an error about our workspace, not about the user's file.
/// Every file here is `package v1alpha1` with no imports of its own, so
/// laying all fourteen unifies exactly as the real `schemas/v1alpha1/`
/// directory does; measured cost is ~2 ms.
macro_rules! workspace_schemas {
    ($($file:literal),+ $(,)?) => {
        &[$(($file, include_str!(concat!("../../../schemas/v1alpha1/", $file)))),+]
    };
}

/// Schema files written into the scratch workspace's
/// `cue.mod/pkg/apprafter.io/schemas/v1alpha1/`, mirroring the repository
/// directory of the same name one-for-one.
///
/// `pub` because `docsgen`'s CUE-document check lays the SAME bundle (through
/// the CLI's `docs_api`) to vet the manifests printed in the documentation.
/// Two embeddings of the same files would be two things to keep in step; one
/// is one.
///
/// The list is hand-written and the directory is not, so
/// [`the_workspace_bundle_mirrors_the_schema_directory`] below asserts they
/// match. A file missing here is not a missing file: the bundle still lays,
/// `cue vet` still runs, and it fails with an unresolved-reference error
/// about OUR workspace that reads like a problem with the user's manifest.
pub const WORKSPACE_SCHEMAS: &[(&str, &str)] = workspace_schemas![
    "accessgrant.cue",
    "application.cue",
    "externalsurface.cue",
    "infrastructure.cue",
    "infrastructureproviderplugin.cue",
    "migrationplan.cue",
    "platformstack.cue",
    "resourceclaim.cue",
    "retainedclaim.cue",
    "serviceprovider.cue",
    "serviceproviderplugin.cue",
    "shareddatabase.cue",
    "sharedvolume.cue",
    "sourcecredential.cue",
    "types.cue",
];

/// Minimal render-workspace module file. Mirrors the
/// `entrypoint.sh` `inject_schema_and_claim` module: the module
/// path is irrelevant to resolving the bundled `pkg/`, but cue
/// requires the file to exist. A cwd-local `cue.mod` shadows any
/// parent module so the import resolves unambiguously through
/// our injected bundle.
///
/// `language.version` is the load-bearing field, and `pub` for the
/// same reason [`WORKSPACE_SCHEMAS`] is: it pins which CUE language
/// semantics the evaluation runs under, so a workspace built by
/// `docsgen` reaches the same verdict as this one even when the two
/// run against different `cue` binaries.
/// `language.version` declared by [`WORKSPACE_MODULE_CUE`] — the single
/// source of truth shared with `cli_core::tools::CUE.min_version` so an
/// older `cue` binary is warned about before `app validate` hits a hard
/// language-version refusal.
pub const WORKSPACE_CUE_LANGUAGE_VERSION: crate::tools::ToolVersion =
    crate::tools::ToolVersion::new(0, 10, 0);

pub const WORKSPACE_MODULE_CUE: &str = "module: \"apprafter.io/render-workspace\"

language: {
\tversion: \"v0.10.0\"
}
";

/// The generated claim-binding filename. NO leading underscore:
/// cue IGNORES files whose name begins with `_` (or `.`), so
/// `_apprafter_claim_gen.cue` would silently never load. Same
/// name the cue-cmp's `entrypoint.sh` writes (`CLAIM_GEN`).
const CLAIM_GEN_FILE: &str = "apprafter_claim_gen.cue";

/// Why a client's runner stopped a cue child before it answered: the
/// client's bound (a timeout) or its cancel token — never a verdict `cue`
/// gave about the manifest. The recipe propagates this to abort the WHOLE
/// read; a child that merely fails is handled in place, as it always was.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StopReason {
    /// The client's cancel token tripped (or tripped between spawns).
    Cancelled,
    /// The child outlived the client's per-child budget and was killed.
    TimedOut,
}

/// Why a runner did not hand back a finished child: the spawn itself
/// failed ([`CueRunError::Spawn`] — the recipe's best-effort arms treat it
/// exactly like the child failing, as the plain `output()` calls always
/// did), or the client stopped it ([`CueRunError::Stopped`] — the recipe
/// aborts, so a bounded read cannot keep probing after its budget or
/// cancel said stop).
#[derive(Debug)]
pub enum CueRunError {
    Spawn(std::io::Error),
    Stopped(StopReason),
}

/// One `cue` child for the recipe to run: the binary, the exact argv (as
/// `OsStr`s — what `Command` would have been handed verbatim), the working
/// directory. The RUNNER decides how the child executes — the CLI's
/// [`blocking_run`] is today's plain blocking `output()`, and a bounded
/// client (the desktop) runs each child under its own timeout and cancel
/// token — so the recipe's inputs, and therefore the child's argv, are
/// byte-identical for both.
pub type CueRun<'a> = dyn Fn(&Path, &[&std::ffi::OsStr], &Path) -> std::result::Result<std::process::Output, CueRunError>
    + 'a;

/// The CLI's runner: start `bin` with `args` in `cwd` and block until it
/// exits. Exactly what the recipe's own `Command … .output()` calls did
/// before the runner existed — same spawn, same captured streams, no
/// bound, no cancellation — so a CLI call through the recipe behaves
/// byte-identically.
pub fn blocking_run(
    bin: &Path,
    args: &[&std::ffi::OsStr],
    cwd: &Path,
) -> std::result::Result<std::process::Output, CueRunError> {
    Command::new(bin)
        .current_dir(cwd)
        .args(args)
        .output()
        .map_err(CueRunError::Spawn)
}

/// A literal argv word as an `OsStr`, for the recipe's fixed words.
fn arg(word: &str) -> &std::ffi::OsStr {
    std::ffi::OsStr::new(word)
}

/// Run `cue export <path> --out json` from `workdir`, with the cue binary
/// named EXPLICITLY — the env-free [`crate::cue::export_in`] twin. Same argv,
/// same stdout parse, same [`CliError::CueNotFound`] / [`CliError::CueExport`]
/// mapping; only where the binary comes from differs, so a client that
/// resolves its tools itself (the desktop's `Context`, ADR 0067) evaluates
/// byte-identically with the CLI.
pub fn export_json(bin: &Path, workdir: &Path, path: &Path) -> Result<Value> {
    match export_json_with(bin, workdir, path, &blocking_run) {
        Ok(result) => result,
        // The blocking runner never stops a child; the exhaustive match
        // makes that a compile-time property instead of a panic path.
        Err(StopReason::Cancelled | StopReason::TimedOut) => {
            unreachable!("blocking_run never reports a stopped child")
        }
    }
}

/// [`export_json`] through a caller's runner — the same argv and error
/// mapping, run however the client runs its cue children (the desktop's
/// bounded/cancellable runner). The outer `Err` is the client's
/// stop ([`StopReason`]); the inner is the evaluation's own verdict.
pub fn export_json_with(
    bin: &Path,
    workdir: &Path,
    path: &Path,
    run: &CueRun<'_>,
) -> std::result::Result<Result<Value>, StopReason> {
    let args = [arg("export"), path.as_os_str(), arg("--out"), arg("json")];
    let output = match run(bin, &args, workdir) {
        Ok(out) => out,
        Err(CueRunError::Spawn(err)) if err.kind() == std::io::ErrorKind::NotFound => {
            return Ok(Err(CliError::CueNotFound));
        }
        Err(CueRunError::Spawn(err)) => return Ok(Err(CliError::from(err))),
        Err(CueRunError::Stopped(stopped)) => return Err(stopped),
    };

    if !output.status.success() {
        return Ok(Err(CliError::CueExport {
            exit: output.status.code().unwrap_or(-1),
            stderr: String::from_utf8_lossy(&output.stderr).trim().to_string(),
        }));
    }

    let value: Value = match serde_json::from_slice(&output.stdout) {
        Ok(value) => value,
        Err(e) => return Ok(Err(CliError::from(e))),
    };
    Ok(Ok(value))
}

// ── the validate argv + diagnostic mapping (WI-1128) ─────────
//
// `apprafter app validate`'s two cue children — `cue vet -c ./...` and
// `cue export . --out json` — used to live as private fns of the CLI's
// command module. The Desktop's local validate door
// (`apprafter_core::apps::validate`, WI-1128) must run the SAME argv and
// answer with the SAME diagnostics — a finding that reads one way on the
// laptop and another on the Desktop is the second-implementation bug the
// roll-up exists to stop — so both moved here over the ONE [`CueRun`]
// seam, exactly as the workspace recipe itself did (WI-1079). The CLI's
// command now delegates; its discovery, its formatting and its exit
// behaviour are unchanged, and its byte-for-byte test oracle pins that.

/// Run `cue vet -c ./...` in `workdir` through a caller's runner — the
/// CLI's exact argv and diagnostic mapping, byte for byte.
///
/// `-c` (concrete) is load-bearing, as the CLI documents: without it
/// `cue vet` reports only the unhelpful "some instances are incomplete;
/// use the -c flag…" on an unresolved `claim.*` selector. `-c` surfaces
/// the precise diagnostic the render would hit.
///
/// `Ok(Ok(()))` is a clean vet. `Ok(Err(diagnostics))` is the vet's OWN
/// verdict: each element is one finding (the captured stderr split into
/// non-empty lines, trailing whitespace trimmed), a missing binary reads
/// as [`CliError::CueNotFound`]'s message so the caller surfaces the
/// install hint, and an empty stderr falls back to the exit-code line.
/// `Err(stopped)` is the client's own stop — never a verdict about the
/// manifest.
pub fn vet_concrete_with(
    bin: &Path,
    workdir: &Path,
    run: &CueRun<'_>,
) -> std::result::Result<std::result::Result<(), Vec<String>>, StopReason> {
    let args = [arg("vet"), arg("-c"), arg("./...")];
    let output = match run(bin, &args, workdir) {
        Ok(out) => out,
        Err(CueRunError::Spawn(err)) if err.kind() == std::io::ErrorKind::NotFound => {
            return Ok(Err(vec![CliError::CueNotFound.to_string()]));
        }
        Err(CueRunError::Spawn(err)) => return Ok(Err(vec![format!("running cue: {err}")])),
        Err(CueRunError::Stopped(stopped)) => return Err(stopped),
    };
    if output.status.success() {
        return Ok(Ok(()));
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    let msgs: Vec<String> = stderr
        .lines()
        .map(|l| l.trim_end())
        .filter(|l| !l.is_empty())
        .map(String::from)
        .collect();
    Ok(Err(if msgs.is_empty() {
        vec![format!(
            "cue vet failed (exit {})",
            output.status.code().unwrap_or(-1)
        )]
    } else {
        msgs
    }))
}

/// Export the WHOLE package as ONE JSON document (`cue export . --out
/// json`) through a caller's runner — the CLI's exact argv and diagnostic
/// mapping, byte for byte.
///
/// `.`, not `./...`, mirroring `entrypoint.sh:644` — `./...` matches every
/// package instance BELOW cwd as well, which would emit two concatenated
/// JSON documents for a package holding a helper sub-package and leave
/// this parse failing on trailing input. The scratch workspace is flat
/// today, so the two are equivalent; `.` is the request that stays correct
/// if that ever changes.
///
/// The error arms mirror [`vet_concrete_with`]: the captured stderr split
/// into non-empty lines, [`CliError::CueNotFound`]'s message for a missing
/// binary, an exit-code fallback when the stderr is empty, and
/// `could not read the exported package as JSON` when the stdout does not
/// parse. An export failure is an ERROR, never a silent skip: the caller
/// runs this only after a clean vet, so a failure here is a genuine
/// anomaly, and swallowing it would turn the caller's downstream checks
/// into a guard that quietly stops guarding.
pub fn export_package_json_with(
    bin: &Path,
    workdir: &Path,
    run: &CueRun<'_>,
) -> std::result::Result<std::result::Result<Value, Vec<String>>, StopReason> {
    let args = [arg("export"), arg("."), arg("--out"), arg("json")];
    let output = match run(bin, &args, workdir) {
        Ok(out) => out,
        Err(CueRunError::Spawn(err)) if err.kind() == std::io::ErrorKind::NotFound => {
            return Ok(Err(vec![CliError::CueNotFound.to_string()]));
        }
        Err(CueRunError::Spawn(err)) => return Ok(Err(vec![format!("running cue export: {err}")])),
        Err(CueRunError::Stopped(stopped)) => return Err(stopped),
    };
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let mut msgs: Vec<String> = stderr
            .lines()
            .map(|l| l.trim_end())
            .filter(|l| !l.is_empty())
            .map(String::from)
            .collect();
        if msgs.is_empty() {
            msgs.push(format!(
                "cue export failed (exit {})",
                output.status.code().unwrap_or(-1)
            ));
        }
        return Ok(Err(msgs));
    }
    let raw = String::from_utf8_lossy(&output.stdout);
    let doc: Value = match serde_json::from_str(&raw) {
        Ok(doc) => doc,
        Err(e) => {
            return Ok(Err(vec![format!(
                "could not read the exported package as JSON: {e}"
            )]))
        }
    };
    Ok(Ok(doc))
}

/// Enumerate top-level `*.cue` files directly under `dir`
/// (non-recursive), sorted for determinism. Returns an empty
/// vec when the directory can't be read.
///
/// The ONE enumeration rule for a manifest package: `validate`'s
/// cwd-has-*.cue discovery and the desktop's selected-folder read both count
/// the same files, so a bundle neither client can miss is a bundle neither
/// client can double-count.
pub fn list_cue_files(dir: &Path) -> Vec<std::path::PathBuf> {
    let mut out: Vec<std::path::PathBuf> = match std::fs::read_dir(dir) {
        Ok(rd) => rd
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .filter(|p| p.is_file() && p.extension().map(|x| x == "cue").unwrap_or(false))
            .collect(),
        Err(_) => Vec::new(),
    };
    out.sort();
    out
}

/// The injected half of [`lay_out_workspace`], without any user manifest:
/// `cue.mod/module.cue` plus the shipped schema bundle laid into
/// `cue.mod/pkg/apprafter.io/schemas/v1alpha1/`.
///
/// Split out for a client whose copy policy differs from the CLI's: the
/// Add wizard's selected-project read copies the manifest itself so it can
/// REFUSE a manifest file that is a link out of the user's selection (the
/// CLI follows links on an explicitly passed path — its contract, unchanged),
/// while the schema and module injection stays this one shared copy.
pub fn inject_workspace(root: &Path) -> Result<()> {
    let mod_dir = root.join("cue.mod");
    let pkg_dir = mod_dir
        .join("pkg")
        .join("apprafter.io")
        .join("schemas")
        .join("v1alpha1");
    std::fs::create_dir_all(&pkg_dir)
        .map_err(|e| CliError::Other(format!("create {}: {e}", pkg_dir.display())))?;
    std::fs::write(mod_dir.join("module.cue"), WORKSPACE_MODULE_CUE)
        .map_err(|e| CliError::Other(format!("write module.cue: {e}")))?;
    for (name, content) in WORKSPACE_SCHEMAS {
        std::fs::write(pkg_dir.join(name), content)
            .map_err(|e| CliError::Other(format!("write schema {name}: {e}")))?;
    }
    Ok(())
}

/// Lay the injected render workspace into `root` for the manifest at
/// `manifest` (a file path or a directory holding `*.cue`): the schema
/// bundle, the module file, and the user manifest. The manifest may be a
/// single `.cue` FILE (copied verbatim, keeping its filename) or a DIRECTORY
/// (all its top-level `.cue` files copied in).
pub fn lay_out_workspace(root: &Path, manifest: &Path) -> Result<()> {
    inject_workspace(root)?;

    // The user manifest(s).
    if manifest.is_dir() {
        let mut copied = 0usize;
        for entry in std::fs::read_dir(manifest)
            .map_err(|e| CliError::Other(format!("read {}: {e}", manifest.display())))?
        {
            let entry = entry.map_err(CliError::from)?;
            let path = entry.path();
            if path.is_file() && path.extension().map(|x| x == "cue").unwrap_or(false) {
                let name = path.file_name().expect("file has a name");
                std::fs::copy(&path, root.join(name))
                    .map_err(|e| CliError::Other(format!("copy {}: {e}", path.display())))?;
                copied += 1;
            }
        }
        if copied == 0 {
            return Err(CliError::Other(format!(
                "no `*.cue` files in '{}' to validate.",
                manifest.display()
            )));
        }
    } else {
        let name = manifest.file_name().ok_or_else(|| {
            CliError::Other(format!("invalid manifest path '{}'", manifest.display()))
        })?;
        std::fs::copy(manifest, root.join(name))
            .map_err(|e| CliError::Other(format!("copy {}: {e}", manifest.display())))?;
    }

    Ok(())
}

/// Two-pass `claim` binding generation, faithfully mirroring
/// `entrypoint.sh`'s `inject_schema_and_claim`:
///
///   * PASS 1 — write a permissive recursive stub under which
///     any `claim.*` selector resolves, so the manifest
///     evaluates and its `needs` can be read.
///   * collect the per-type `{unnamed, names[]}` union across
///     every manifest's `base.needs` AND every
///     `environments[*].needs` (env-agnostic on purpose: a
///     `cue vet ./...` evaluates every env block, so a claim
///     ref in a non-active env must resolve too).
///   * PASS 2 — overwrite the stub with the concrete `claim`
///     binding whose comprehension runs in the manifest's
///     package, referencing the cross-package `#ClaimFieldsFor`
///     table.
///
/// Best-effort: any cue failure leaves the pass-1 stub (or
/// no binding) in place; the caller's `cue vet` / export then surfaces the
/// real error. Never panics. `bin` is the cue binary to drive — named
/// explicitly, see the module docs — and `run` decides HOW each child
/// executes: a client whose runner reports [`CueRunError::Stopped`] aborts
/// the whole binding with that [`StopReason`], so a bounded read never
/// keeps probing past its cancel token; a client's spawn failures stay
/// best-effort, exactly as the plain `output()` calls always were.
pub fn generate_claim_binding(
    root: &Path,
    bin: &Path,
    run: &CueRun<'_>,
) -> std::result::Result<(), StopReason> {
    let Some(pkg) = detect_package(root) else {
        // No detectable package — a stub with an unresolved
        // package name would itself break the vet, so bail
        // (matches entrypoint.sh's `pkg=$(detect_package) ||
        // return 0`). cue vet will report the real issue.
        return Ok(());
    };

    // PASS 1 — permissive stub.
    let stub = format!(
        "package {pkg}\n\
         // 2.12g pass-1 extraction stub (overwritten in pass 2).\n\
         _N: {{claim: string}} & {{[!=\"claim\"]: _N}}\n\
         claim: _N\n"
    );
    if std::fs::write(root.join(CLAIM_GEN_FILE), &stub).is_err() {
        return Ok(());
    }

    // Build the list of spec SCOPES (bare `spec` for Style A
    // unwrapped manifests, `<name>.spec` for Style B named
    // wrappers). Mirrors entrypoint.sh step 3.
    let mut scopes: Vec<String> = vec!["spec".to_string()];
    for name in top_level_names(root, bin, run)? {
        scopes.push(format!("{name}.spec"));
    }

    // Collect the per-type union across base.needs + every
    // environments[*].needs of every scope (entrypoint.sh
    // step 4).
    let mut state = serde_json::json!({});
    for scope in &scopes {
        let base = cue_export_json(root, bin, &format!("{scope}.base.needs"), run)?
            .unwrap_or_else(|| serde_json::json!({}));
        union_needs(&mut state, &base);

        // Env keys — list lazily via a comprehension (does not
        // force the env values concrete, whose `claim.*` refs
        // are still the pass-1 stub).
        if let Some(keys) = cue_export_json(
            root,
            bin,
            &format!("[for k, _ in {scope}.environments {{k}}]"),
            run,
        )? {
            if let Some(arr) = keys.as_array() {
                for k in arr {
                    if let Some(envkey) = k.as_str() {
                        let en = cue_export_json(
                            root,
                            bin,
                            &format!("{scope}.environments.{envkey}.needs"),
                            run,
                        )?
                        .unwrap_or_else(|| serde_json::json!({}));
                        union_needs(&mut state, &en);
                    }
                }
            }
        }
    }

    // PASS 2 — emit the concrete binding. `state` is embedded
    // as `_apprafterClaimState` and the comprehension runs over
    // it, referencing the cross-package `#ClaimFieldsFor` table.
    let state_cue = serde_json::to_string(&state).unwrap_or_else(|_| "{}".to_string());
    let binding = format!(
        "package {pkg}\n\
         \n\
         import v1alpha1 \"apprafter.io/schemas/v1alpha1\"\n\
         \n\
         // 2.12g generated claim binding (ADR 0046) — runtime artifact.\n\
         _apprafterClaimState: {state_cue}\n\
         \n\
         claim: {{\n\
         \tfor type, st in _apprafterClaimState if (v1alpha1.#ClaimFieldsFor[type] != _|_) {{\n\
         \t\t(type): {{\n\
         \t\t\tif st.unnamed {{\n\
         \t\t\t\tfor f in v1alpha1.#ClaimFieldsFor[type] {{(f): {{claim: \"\\(type).\\(f)\"}}}}\n\
         \t\t\t}}\n\
         \t\t\tfor nm in st.names {{\n\
         \t\t\t\t(nm): {{for f in v1alpha1.#ClaimFieldsFor[type] {{(f): {{claim: \"\\(type).\\(nm).\\(f)\"}}}}}}\n\
         \t\t\t}}\n\
         \t\t}}\n\
         \t}}\n\
         }}\n"
    );
    let _ = std::fs::write(root.join(CLAIM_GEN_FILE), binding);
    Ok(())
}

/// Detect the `package <name>` clause from the first user
/// `.cue` file in `root` (skipping our generated sibling and the
/// `_`/`.` files cue ignores). The generated sibling MUST match
/// it or cue treats them as different packages and the lexical
/// `claim` binding is invisible.
fn detect_package(root: &Path) -> Option<String> {
    let mut files = list_cue_files(root);
    files.sort();
    for path in files {
        let name = path.file_name()?.to_string_lossy().into_owned();
        if name == CLAIM_GEN_FILE || name.starts_with('_') || name.starts_with('.') {
            continue;
        }
        let content = std::fs::read_to_string(&path).ok()?;
        for line in content.lines() {
            let t = line.trim_start();
            if let Some(rest) = t.strip_prefix("package ") {
                let pkg: String = rest
                    .chars()
                    .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                    .collect();
                if !pkg.is_empty() {
                    return Some(pkg);
                }
            }
        }
    }
    None
}

/// List top-level field names via `cue def ./...`, stripping our
/// own helpers and the literal scalars apiVersion/kind/etc.
/// Mirrors entrypoint.sh's `cue def | sed | grep -v`. A child the client's
/// runner stopped aborts the call with that [`StopReason`]; a spawn
/// failure or a failing child yields no names, as before.
fn top_level_names(
    root: &Path,
    bin: &Path,
    run: &CueRun<'_>,
) -> std::result::Result<Vec<String>, StopReason> {
    let args = [arg("def"), arg("./...")];
    let out = match run(bin, &args, root) {
        Ok(out) if out.status.success() => out.stdout,
        Ok(_) => return Ok(Vec::new()),
        Err(CueRunError::Spawn(_)) => return Ok(Vec::new()),
        Err(CueRunError::Stopped(stopped)) => return Err(stopped),
    };
    let text = String::from_utf8_lossy(&out);
    let skip = ["_N", "claim", "apiVersion", "kind", "metadata", "spec"];
    let mut names = Vec::new();
    for line in text.lines() {
        // Top-level field declarations look like `name: …` with
        // no leading whitespace.
        if line.starts_with(char::is_whitespace) {
            continue;
        }
        let Some((ident, _)) = line.split_once(':') else {
            continue;
        };
        let ident = ident.trim();
        if ident.is_empty()
            || skip.contains(&ident)
            || !ident.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
            || ident.starts_with(|c: char| c.is_ascii_digit())
        {
            continue;
        }
        if !names.contains(&ident.to_string()) {
            names.push(ident.to_string());
        }
    }
    Ok(names)
}

/// Run `cue export ./... -e <expr> --out json` in `root`,
/// returning the parsed JSON value or `None` on any failure
/// (the caller treats `None` as `{}`, matching entrypoint.sh's
/// `|| echo '{}'`). A child the client's runner stopped aborts
/// the call with that [`StopReason`].
fn cue_export_json(
    root: &Path,
    bin: &Path,
    expr: &str,
    run: &CueRun<'_>,
) -> std::result::Result<Option<serde_json::Value>, StopReason> {
    let args = [
        arg("export"),
        arg("./..."),
        arg("-e"),
        std::ffi::OsStr::new(expr),
        arg("--out"),
        arg("json"),
    ];
    let out = match run(bin, &args, root) {
        Ok(out) => out,
        Err(CueRunError::Spawn(_)) => return Ok(None),
        Err(CueRunError::Stopped(stopped)) => return Err(stopped),
    };
    if !out.status.success() {
        return Ok(None);
    }
    Ok(serde_json::from_slice(&out.stdout).ok())
}

/// Fold one `needs` JSON object into the running `{type:
/// {unnamed, names[]}}` state. Pure — operates on serde_json.
/// Mirrors entrypoint.sh's `norm1` + `union` jq programs.
fn union_needs(state: &mut serde_json::Value, incoming: &serde_json::Value) {
    let Some(obj) = incoming.as_object() else {
        return;
    };
    let map = state.as_object_mut().expect("state is an object");
    for (ty, val) in obj {
        let (mut unnamed, mut names): (bool, Vec<String>) = match map.get(ty) {
            Some(existing) => (
                existing
                    .get("unnamed")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false),
                existing
                    .get("names")
                    .and_then(|v| v.as_array())
                    .map(|a| {
                        a.iter()
                            .filter_map(|n| n.as_str().map(String::from))
                            .collect()
                    })
                    .unwrap_or_default(),
            ),
            None => (false, Vec::new()),
        };

        if let Some(arr) = val.as_array() {
            // Array of named/unnamed entries.
            for entry in arr {
                match entry.get("name").and_then(|n| n.as_str()) {
                    Some(nm) => {
                        if !names.contains(&nm.to_string()) {
                            names.push(nm.to_string());
                        }
                    }
                    None => unnamed = true,
                }
            }
        } else {
            // Scalar struct → the unnamed default claim.
            unnamed = true;
        }

        names.sort();
        names.dedup();
        map.insert(
            ty.clone(),
            serde_json::json!({ "unnamed": unnamed, "names": names }),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::tempdir;

    #[test]
    fn the_workspace_bundle_mirrors_the_schema_directory() {
        // WORKSPACE_SCHEMAS is hand-written; `schemas/v1alpha1/` is not. A
        // file added there and forgotten here does NOT fail to build — the
        // bundle lays, `cue vet` runs, and it reports an unresolved reference
        // that reads like a problem with the user's manifest rather than with
        // our workspace. (Measured: adding `shareddatabase.cue` without this
        // line broke the docs gate with `reference "#PgExtension" not found`
        // pointing at our own injected copy.)
        //
        // Read from disk rather than from the include_str! list, because the
        // list is the thing under test.
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/v1alpha1");
        let mut on_disk: Vec<String> = fs::read_dir(&dir)
            .unwrap_or_else(|e| panic!("{}: {e}", dir.display()))
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.ends_with(".cue"))
            .collect();
        on_disk.sort();
        let mut bundled: Vec<String> = WORKSPACE_SCHEMAS
            .iter()
            .map(|(n, _)| (*n).to_string())
            .collect();
        bundled.sort();
        assert_eq!(
            bundled, on_disk,
            "WORKSPACE_SCHEMAS has drifted from schemas/v1alpha1/. Every file in that \
             directory must be laid into the render workspace"
        );
        let mut injected: Vec<&str> = WORKSPACE_SCHEMAS.iter().map(|(n, _)| *n).collect();
        injected.sort_unstable();
        assert_eq!(
            injected, on_disk,
            "WORKSPACE_SCHEMAS must list every schemas/v1alpha1/*.cue file"
        );
    }

    // ── union_needs — pure needs union (no cue) ───────────────

    #[test]
    fn union_needs_scalar_marks_unnamed() {
        let mut state = serde_json::json!({});
        union_needs(&mut state, &serde_json::json!({ "pg": {} }));
        assert_eq!(state["pg"]["unnamed"], serde_json::json!(true));
        assert_eq!(state["pg"]["names"], serde_json::json!([]));
    }

    #[test]
    fn union_needs_array_collects_names_and_unnamed() {
        let mut state = serde_json::json!({});
        union_needs(
            &mut state,
            &serde_json::json!({ "pg": [{}, { "name": "main" }] }),
        );
        assert_eq!(state["pg"]["unnamed"], serde_json::json!(true));
        assert_eq!(state["pg"]["names"], serde_json::json!(["main"]));
    }

    #[test]
    fn union_needs_merges_across_calls() {
        let mut state = serde_json::json!({});
        union_needs(&mut state, &serde_json::json!({ "pg": {} }));
        union_needs(&mut state, &serde_json::json!({ "redis": {} }));
        assert_eq!(state["pg"]["unnamed"], serde_json::json!(true));
        assert_eq!(state["redis"]["unnamed"], serde_json::json!(true));
    }

    // ── the runner seam — a stopped client aborts the whole recipe ──

    /// A workspace with a manifest package, for the runner-contract tests.
    fn claim_bundle_workspace(dir: &Path) -> std::path::PathBuf {
        let root = dir.join("workspace");
        let app_dir = dir.join("apprafter");
        fs::create_dir_all(&app_dir).unwrap();
        fs::write(
            app_dir.join("Application.cue"),
            concat!(
                "package apprafter\n\n",
                "import v1alpha1 \"apprafter.io/schemas/v1alpha1\"\n\n",
                "landing: v1alpha1.#Application & {\n",
                "\tmetadata: name: \"landing\"\n",
                "\tspec: base: {\n",
                "\t\timage: \"ghcr.io/shop/landing:latest\"\n",
                "\t\tneeds: { pg: {} }\n",
                "\t\tenv: DATABASE_URL: claim.pg.url\n",
                "\t}\n",
                "\tspec: environments: dev: replicas: 1\n",
                "}\n",
            ),
        )
        .unwrap();
        lay_out_workspace(&root, &app_dir).expect("scratch layout must succeed");
        root
    }

    #[test]
    fn a_stopped_probe_aborts_the_claim_binding() {
        // WI-1079: a bounded read must not keep probing after its client
        // said stop — and a stopped probe must NOT be read as "no claims"
        // (which would silently emit a wrong pass-2 binding). The runner
        // reports Stopped on the FIRST child (the `cue def` roster); the
        // recipe must come back Err(Cancelled), not Ok.
        let dir = tempdir().unwrap();
        let root = claim_bundle_workspace(dir.path());
        let run = |_bin: &Path, _args: &[&std::ffi::OsStr], _cwd: &Path| {
            Err(CueRunError::Stopped(StopReason::Cancelled))
        };
        let err = generate_claim_binding(&root, Path::new("cue"), &run)
            .expect_err("a cancelled runner must abort the binding");
        assert_eq!(err, StopReason::Cancelled);
    }

    #[test]
    fn a_spawn_failure_stays_best_effort() {
        // CLI parity: the plain `output()` calls treated a spawn failure
        // like a failing child — no names, `{}` needs — and the recipe
        // still emitted its binding from whatever it could read. The
        // runner's Spawn arm preserves that; only Stopped aborts.
        let dir = tempdir().unwrap();
        let root = claim_bundle_workspace(dir.path());
        let run = |_bin: &Path, _args: &[&std::ffi::OsStr], _cwd: &Path| {
            Err(CueRunError::Spawn(std::io::Error::other("no such file")))
        };
        generate_claim_binding(&root, Path::new("cue"), &run)
            .expect("a spawn failure is best-effort, not an abort");
        // The pass-1 stub (or the concrete binding, from `{}` needs) was
        // still written into the workspace.
        assert!(root.join("apprafter_claim_gen.cue").is_file());
    }

    // ── The shared evaluation slice, over REAL pinned cue ─────
    //
    // WI-1079's acceptance criterion: the recipe exercises the real
    // injected CUE module/schema/claim evaluation on a disposable fixture —
    // an UNVENDORED bundle (no cue.mod: post-2.12 scaffolds stopped
    // vendoring), MULTIPLE .cue files, and a CLAIMED dependency/env ref —
    // and the typed parse that reads it is exactly the CLI's
    // [`crate::manifest`] picker. `cue` comes from the repo's `nix develop`
    // shell (`CUE_BIN` or PATH), so the gate runs it with the pinned
    // binary; if `cue` is genuinely unavailable the test FAILS LOUDLY (no
    // silent skip — same rule as the CLI's sibling tests).
    //
    // The fixture is disposable scratch: nothing outside the tempdir is
    // written, and the schema injection never touches the user's checkout.

    /// `cue` from `CUE_BIN`, else PATH — as [`crate::cue`] resolves it.
    fn test_cue_bin() -> std::path::PathBuf {
        std::path::PathBuf::from(
            std::env::var(crate::cue::CUE_BIN_ENV).unwrap_or_else(|_| "cue".to_string()),
        )
    }

    fn cue_available() -> bool {
        Command::new(test_cue_bin())
            .arg("version")
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false)
    }

    /// A two-file, unvendored bundle whose `DATABASE_URL` is a bare
    /// `claim.pg.url` selector (2.12 / ADR 0046) with `needs: pg` declared,
    /// plus a per-environment override file — exactly the shapes a bare
    /// `cue export` cannot evaluate without this recipe.
    fn write_claim_bundle(dir: &Path) -> std::path::PathBuf {
        let app_dir = dir.join("apprafter");
        fs::create_dir_all(&app_dir).unwrap();
        fs::write(
            app_dir.join("Application.cue"),
            r#"package apprafter

import v1alpha1 "apprafter.io/schemas/v1alpha1"

landing: v1alpha1.#Application & {
	metadata: {
		name:      "landing"
		namespace: "shop"
	}
	spec: base: {
		image: "ghcr.io/shop/landing:latest"
		needs: {
			pg: {}
		}
		env: DATABASE_URL: claim.pg.url
	}
}
"#,
        )
        .unwrap();
        fs::write(
            app_dir.join("environments.cue"),
            r#"package apprafter

landing: spec: environments: {
	dev:  replicas: 1
	prod: replicas: 3
}
"#,
        )
        .unwrap();
        app_dir
    }

    #[test]
    fn injected_recipe_evaluates_an_unvendored_multi_file_claim_bundle() {
        assert!(
            cue_available(),
            "`cue` not runnable — the injected CUE evaluation is load-bearing; \
             run under `nix develop` (or point CUE_BIN at the pinned binary). \
             Refusing to silently pass."
        );
        let bin = test_cue_bin();
        let dir = tempdir().unwrap();
        let app_dir = write_claim_bundle(dir.path());

        let root = dir.path().join("workspace");
        lay_out_workspace(&root, &app_dir).expect("scratch layout must succeed");
        generate_claim_binding(&root, &bin, &blocking_run)
            .expect("the CLI's blocking runner never stops a child");

        let apps = crate::manifest::parse_applications_with(&bin, &root, Path::new("."))
            .expect("the injected workspace must make the unvendored claim bundle evaluate");
        assert_eq!(apps.len(), 1, "one workload across the two files");
        let app = &apps[0];
        assert_eq!(app.metadata.name, "landing");
        assert_eq!(app.metadata.namespace.as_deref(), Some("shop"));
        let envs: Vec<String> = app
            .spec
            .environments
            .as_ref()
            .expect("the override file declares dev and prod")
            .keys()
            .cloned()
            .collect();
        assert_eq!(envs, vec!["dev".to_string(), "prod".to_string()]);
        // The claimed env ref survived evaluation as a structured reference,
        // not a literal: the claim binding resolved it, the parse keeps the
        // marker shape ([`crate::manifest::EnvValue::Reference`]).
        let base = app.spec.base.as_ref().unwrap();
        assert!(matches!(
            base.env.as_ref().unwrap().get("DATABASE_URL"),
            Some(crate::manifest::EnvValue::Reference(_))
        ));
    }

    #[test]
    fn injected_recipe_surfaces_a_render_error_as_an_error_not_a_parse_miss() {
        // "If CUE input cannot be read or evaluated, that is not 'no
        // manifest'": an invalid manifest must come back as Err (the typed
        // render-error bucket downstream), never as a silent empty parse.
        assert!(
            cue_available(),
            "`cue` not runnable — the injected CUE evaluation is load-bearing; \
             run under `nix develop` (or point CUE_BIN at the pinned binary). \
             Refusing to silently pass."
        );
        let bin = test_cue_bin();
        let dir = tempdir().unwrap();
        let app_dir = dir.path().join("apprafter");
        fs::create_dir_all(&app_dir).unwrap();
        fs::write(
            app_dir.join("Application.cue"),
            r#"package apprafter

import v1alpha1 "apprafter.io/schemas/v1alpha1"

broken: v1alpha1.#Application & {
	metadata: name: "broken"
	spec: base: needs: nonexistent: _
	env: X: claim.nonexistent.field
}
"#,
        )
        .unwrap();

        let root = dir.path().join("workspace");
        lay_out_workspace(&root, &app_dir).expect("scratch layout must succeed");
        generate_claim_binding(&root, &bin, &blocking_run)
            .expect("the CLI's blocking runner never stops a child");

        // The generated claim binding has no `nonexistent` row, so the
        // selector stays unresolved and cue must refuse the export.
        let err = crate::manifest::parse_applications_with(&bin, &root, Path::new("."))
            .expect_err("an unresolved claim ref is a render error");
        assert!(
            !err.to_string().is_empty(),
            "the error carries the evaluation failure"
        );
    }

    #[test]
    fn workspace_cue_language_version_matches_module_cue() {
        let needle = format!("version: \"v{}\"", WORKSPACE_CUE_LANGUAGE_VERSION);
        assert!(
            WORKSPACE_MODULE_CUE.contains(&needle),
            "WORKSPACE_MODULE_CUE must contain `{needle}`:\n{WORKSPACE_MODULE_CUE}"
        );
    }
}
