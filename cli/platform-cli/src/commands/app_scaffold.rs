// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! `apprafter app scaffold` — generate a starter
//! `apprafter/Application.cue` based on the cwd's runtime
//! markers. Track B.1.79b Part 3.
//!
//! The pure surface — the runtime presets, the `{{name}}`
//! template engine, the CUE binding-name derivation, the
//! image-reference derivation, the `spec.base.needs` block
//! and the two templates — is the ONE shared copy in
//! `cli-core::scaffold` (D.6, WI-1080), re-exported below so
//! the CLI's module path (`commands::app_scaffold::*`) keeps
//! compiling and the Desktop twin renders the exact same
//! bytes. This module keeps only what is the CLI's own: the
//! `--path`/`--force`/`--needs` flag surface
//! ([`ScaffoldOpts`]), runtime/name resolution over it, and
//! the IO-bearing [`scaffold`] entry with its console output.

use std::io::{self, IsTerminal};
use std::path::{Path, PathBuf};

use cli_core::{CliError, Result};

use crate::commands::runtime_detect::{detect_runtimes, Runtime};

pub use cli_core::scaffold::{
    defaults_for, derive_image_ref, parse_runtime_slug, render_application, DEFAULT_NAMESPACE,
    GITIGNORE_LOCAL_LINE,
};

/// Probe `git -C <path> remote get-url <remote>` non-fatally —
/// returns the normalised HTTPS origin URL, or `None` outside a
/// git repo / with git missing / when the remote isn't
/// configured. Path-aware sibling of `app_wizard::
/// detect_git_origin` so scaffold can resolve the origin of an
/// arbitrary `--path`, not just cwd.
fn detect_git_origin_in(path: &Path, remote: &str) -> Option<String> {
    let out = std::process::Command::new("git")
        .arg("-C")
        .arg(path)
        .args(["remote", "get-url", remote])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let raw = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if raw.is_empty() {
        return None;
    }
    Some(crate::commands::app::normalise_git_url(&raw))
}

/// Options surface for `apprafter app scaffold`. Mirrors the
/// clap arg shape in `cli::AppCommand::Scaffold`.
#[derive(Debug, Clone)]
pub struct ScaffoldOpts {
    /// Force-pick a runtime instead of detecting from cwd
    /// markers. `Runtime::slug` round-trip — `--runtime bun`
    /// resolves to `Runtime::Bun`.
    pub runtime: Option<Runtime>,

    /// Application name. Default = cwd basename (validated
    /// DNS-1123).
    pub name: Option<String>,

    /// Destination namespace for `metadata.namespace`.
    /// Default = `DEFAULT_NAMESPACE`.
    pub namespace: Option<String>,

    /// Working directory the scaffold writes into. Resolves
    /// the `apprafter/Application.cue` path under it.
    pub path: PathBuf,

    /// Overwrite an existing `apprafter/Application.cue`
    /// (without — refuse and exit error).
    pub force: bool,

    /// Workload dependencies to scaffold (repeatable
    /// `--needs <type>`). Closed launch set: `pg`, `redis`,
    /// `disk`. Rendered into the `spec.base.needs` block;
    /// empty → no block.
    pub needs: Vec<String>,
}

/// Resolve runtime from explicit override OR detection.
/// Three-way fork:
///
///   1. `--runtime <slug>` passed → use it verbatim.
///   2. Detection finds exactly one High match → use it.
///   3. Otherwise (zero Highs, multiple Highs, only Medium /
///      Low / Fallback): drop into the interactive picker
///      via `scaffold_wizard::pick_runtime_interactive`
///      when both stdio ends are TTYs. Non-TTY surfaces the
///      original error with a pointer to `--runtime <slug>`.
///
/// Walk-fix Part 3b — pre-Part-3b every inconclusive case
/// errored. Standalone `app scaffold` now feels natural on
/// a TTY (no need to memorise slugs) while staying
/// scriptable in CI.
fn resolve_runtime(opts: &ScaffoldOpts) -> Result<Runtime> {
    if let Some(r) = opts.runtime {
        return Ok(r);
    }
    let detections = detect_runtimes(&opts.path);
    let highs: Vec<Runtime> = detections
        .iter()
        .filter(|d| d.confidence == crate::commands::runtime_detect::Confidence::High)
        .map(|d| d.runtime)
        .collect();

    if let [single] = highs.as_slice() {
        return Ok(*single);
    }

    if io::stdin().is_terminal() && io::stdout().is_terminal() {
        return crate::commands::scaffold_wizard::pick_runtime_interactive(&detections);
    }

    if highs.is_empty() {
        let detected = detections
            .iter()
            .map(|d| format!("{} ({:?})", d.runtime.slug(), d.confidence))
            .collect::<Vec<_>>()
            .join(", ");
        Err(CliError::Other(format!(
            "Runtime auto-detection was inconclusive (matches: {detected}). \
             Pass `--runtime <slug>` to pick one explicitly. Available slugs: \
             bun, node-pnpm, node-yarn, node-npm, python-poetry, python-uv, \
             python-pipenv, python-pip, rust, go, docker, blank."
        )))
    } else {
        let slugs: Vec<&'static str> = highs.iter().map(|r| r.slug()).collect();
        Err(CliError::Other(format!(
            "Multiple runtimes detected at high confidence ({}). Pass \
             `--runtime <slug>` to pick one explicitly.",
            slugs.join(", ")
        )))
    }
}

/// Resolve app name from explicit override OR cwd basename.
/// DNS-1123 validation applies to both paths.
fn resolve_app_name(opts: &ScaffoldOpts) -> Result<String> {
    let name = if let Some(n) = &opts.name {
        n.clone()
    } else {
        opts.path
            .canonicalize()
            .ok()
            .and_then(|p| p.file_name().map(|s| s.to_string_lossy().into_owned()))
            .unwrap_or_else(|| "app".to_string())
    };
    validate_dns_1123(&name)?;
    Ok(name)
}

fn validate_dns_1123(name: &str) -> Result<()> {
    if name.is_empty() {
        return Err(CliError::Other("app name must not be empty".into()));
    }
    if name.len() > 63 {
        return Err(CliError::Other(
            "app name must be 1-63 characters (DNS-1123)".into(),
        ));
    }
    let ok = name
        .chars()
        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        && !name.starts_with('-')
        && !name.ends_with('-');
    if !ok {
        return Err(CliError::Other(format!(
            "app name '{name}' is not DNS-1123 (lower-case [a-z0-9-], no \
             leading/trailing dash). Pass `--name <name>` to override the \
             cwd-derived default."
        )));
    }
    Ok(())
}

/// Entry point for `apprafter app scaffold`. Resolves the
/// runtime and app name, renders the template, writes to the
/// target `apprafter/Application.cue` file, and appends a
/// `.apprafter/local/` ignore line to the repo's `.gitignore`
/// when it isn't already listed (best-effort).
pub fn scaffold(opts: ScaffoldOpts) -> Result<()> {
    let runtime = resolve_runtime(&opts)?;
    let name = resolve_app_name(&opts)?;
    let namespace = opts
        .namespace
        .clone()
        .unwrap_or_else(|| DEFAULT_NAMESPACE.to_string());

    let apprafter_dir = opts.path.join("apprafter");
    let target_file = apprafter_dir.join("Application.cue");

    if target_file.exists() && !opts.force {
        return Err(CliError::Other(format!(
            "{} already exists. Pass `--force` to overwrite, or edit the \
             existing manifest in place.",
            target_file.display()
        )));
    }

    std::fs::create_dir_all(&apprafter_dir)
        .map_err(|e| CliError::Other(format!("create {}: {e}", apprafter_dir.display())))?;

    let git_origin = detect_git_origin_in(&opts.path, "origin");
    let image_derived = derive_image_ref(git_origin.as_deref(), &name).is_derived();
    let rendered = render_application(
        runtime,
        &name,
        &namespace,
        git_origin.as_deref(),
        &opts.needs,
    )?;
    std::fs::write(&target_file, &rendered)
        .map_err(|e| CliError::Other(format!("write {}: {e}", target_file.display())))?;

    // 2.12g (ADR 0046 Decision #7): scaffold NO LONGER vendors the
    // schema (cue.mod/pkg/) into the user's repo. The schema +
    // generated `claim` binding are injected at render time by the
    // cue-cmp and at validate time by `apprafter app validate`, so
    // a vendored copy is pure clutter AND a version-drift vector.
    // A stale pre-2.12 vendored cue.mod/ left over from an earlier
    // scaffold would shadow the injected schema with `inject-wins`
    // anyway, but we proactively remove it so the repo stays clean.
    remove_stale_vendored_module(&apprafter_dir);

    let gitignore_updated = append_to_gitignore(&opts.path, GITIGNORE_LOCAL_LINE).unwrap_or(false);

    println!("✓ Scaffolded {}", target_file.display());
    println!(
        "  Runtime:   {} ({})",
        defaults_for(runtime).display,
        runtime.slug()
    );
    println!("  Name:      {name}");
    println!("  Namespace: {namespace}");
    if gitignore_updated {
        println!("  .gitignore: appended `.apprafter/local/`");
    }
    println!();
    println!("Next steps:");
    if image_derived {
        println!(
            "  1. Verify the derived image ref in {} matches what your",
            target_file.display()
        );
        println!("     CI publishes (host + name); tune ports.");
    } else {
        println!(
            "  1. Edit {} — replace `REPLACE-ME` in the image ref, tune ports.",
            target_file.display()
        );
    }
    println!("  2. Validate locally — `apprafter app validate`");
    println!("     (reproduces the cluster's render-time `cue` check, so");
    println!("     `claim.<type>.<field>` / `secret: \"name/key\"` refs resolve");
    println!("     exactly as they will at sync time; requires `cue` on PATH).");
    println!("  3. Commit + push to your git remote.");
    println!("  4. `apprafter app add` to register with Argo CD (from the same directory).");

    Ok(())
}

/// Remove a stale vendored `cue.mod/` directory left by a
/// pre-2.12 scaffold (when scaffold vendored the AppRafter
/// schema under `apprafter/cue.mod/pkg/apprafter.io/schemas/
/// v1alpha1/`). ADR 0046 Decision #7 stopped that: the schema
/// is now injected at render time (cue-cmp) and validate time
/// (`apprafter app validate`), so the vendored copy is clutter
/// and a version-drift vector. Best-effort — failure to remove
/// (read-only fs, missing dir) is non-fatal: scaffold's primary
/// job is writing Application.cue, and a leftover cue.mod/ does
/// not break rendering (the cue-cmp injects inject-wins).
///
/// CLI-only convenience: the Add wizard's separately confirmed
/// local scaffold (`apprafter-core::apps::scaffold`) NEVER
/// removes anything — an existing `cue.mod` there is a typed
/// refusal, never a silent erase.
fn remove_stale_vendored_module(apprafter_dir: &Path) {
    let cue_mod_dir = apprafter_dir.join("cue.mod");
    if cue_mod_dir.is_dir() {
        let _ = std::fs::remove_dir_all(&cue_mod_dir);
    }
}

/// Append `line` to `<dir>/.gitignore` if the file exists AND
/// doesn't already contain that line. Returns Ok(true) when
/// the file was modified, Ok(false) when the entry was
/// already present OR no .gitignore exists. Errors return
/// `false` to the caller (non-fatal — scaffold should still
/// succeed even if .gitignore is read-only).
fn append_to_gitignore(dir: &Path, line: &str) -> std::io::Result<bool> {
    let path = dir.join(".gitignore");
    if !path.exists() {
        return Ok(false);
    }
    let content = std::fs::read_to_string(&path)?;
    if content.lines().any(|l| l.trim() == line) {
        return Ok(false);
    }
    let suffix = if content.ends_with('\n') { "" } else { "\n" };
    let new = format!("{content}{suffix}{line}\n");
    std::fs::write(&path, new)?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use cli_core::scaffold::{
        derive_image_from_url, kebab_to_camel, needs_block, render_application,
    };
    use std::fs;
    use tempfile::tempdir;

    #[test]
    fn scaffold_writes_application_cue_and_creates_apprafter_dir() {
        let dir = tempdir().unwrap();
        fs::write(dir.path().join("Cargo.toml"), "[package]\n").unwrap();

        let opts = ScaffoldOpts {
            runtime: None, // detect should pick Rust
            name: Some("my-rust-app".to_string()),
            namespace: None,
            path: dir.path().to_path_buf(),
            force: false,
            needs: Vec::new(),
        };
        scaffold(opts).unwrap();

        let target = dir.path().join("apprafter").join("Application.cue");
        assert!(target.is_file(), "scaffold should create the target file");
        let content = fs::read_to_string(&target).unwrap();
        assert!(content.contains("my-rust-app"));
        assert!(content.contains("port: 8080")); // rust default
        assert!(content.contains("Rust"));
        // Walk-fix #5: typed import constraint replaces inline schema.
        assert!(content.contains("import v1alpha1 \"apprafter.io/schemas/v1alpha1\""));
        assert!(content.contains("v1alpha1.#Application & {"));
    }

    #[test]
    fn scaffold_does_not_vendor_cue_mod() {
        // 2.12g (ADR 0046 Decision #7): scaffold stops vendoring the
        // schema. The user's repo carries ONLY apprafter/Application.cue
        // — no cue.mod/ tree. The schema + claim binding are injected at
        // render time (cue-cmp) and validate time (`apprafter app
        // validate`), so a vendored copy is both clutter and a
        // version-drift vector.
        let dir = tempdir().unwrap();
        fs::write(dir.path().join("Cargo.toml"), "[package]\n").unwrap();

        scaffold(ScaffoldOpts {
            runtime: Some(Runtime::Rust),
            name: Some("clean".to_string()),
            namespace: None,
            path: dir.path().to_path_buf(),
            force: false,
            needs: Vec::new(),
        })
        .unwrap();

        let apprafter = dir.path().join("apprafter");
        assert!(
            apprafter.join("Application.cue").is_file(),
            "Application.cue must still be written"
        );
        assert!(
            !apprafter.join("cue.mod").exists(),
            "scaffold must NOT vendor a cue.mod/ tree (ADR 0046 Decision #7)"
        );
    }

    #[test]
    fn scaffold_removes_stale_pre_2_12_vendored_cue_mod() {
        // Migration: a repo scaffolded before 2.12 carries a vendored
        // apprafter/cue.mod/. Re-running scaffold (e.g. --force) removes
        // it so the repo converges to the clean, no-vendor layout.
        let dir = tempdir().unwrap();
        fs::write(dir.path().join("Cargo.toml"), "[package]\n").unwrap();
        let apprafter = dir.path().join("apprafter");
        let stale_pkg = apprafter
            .join("cue.mod")
            .join("pkg")
            .join("apprafter.io")
            .join("schemas")
            .join("v1alpha1");
        fs::create_dir_all(&stale_pkg).unwrap();
        fs::write(stale_pkg.join("types.cue"), "// stale vendored\n").unwrap();
        fs::write(apprafter.join("Application.cue"), "// old manifest\n").unwrap();

        scaffold(ScaffoldOpts {
            runtime: Some(Runtime::Rust),
            name: Some("migrated".to_string()),
            namespace: None,
            path: dir.path().to_path_buf(),
            force: true,
            needs: Vec::new(),
        })
        .unwrap();

        assert!(
            !apprafter.join("cue.mod").exists(),
            "re-scaffold must remove a stale vendored cue.mod/"
        );
        // The manifest was refreshed.
        let content = fs::read_to_string(apprafter.join("Application.cue")).unwrap();
        assert!(content.contains("\"migrated\""));
    }

    #[test]
    fn scaffold_refuses_overwrite_without_force() {
        let dir = tempdir().unwrap();
        fs::write(dir.path().join("Cargo.toml"), "[package]\n").unwrap();
        fs::create_dir(dir.path().join("apprafter")).unwrap();
        fs::write(
            dir.path().join("apprafter").join("Application.cue"),
            "existing\n",
        )
        .unwrap();

        let opts = ScaffoldOpts {
            runtime: Some(Runtime::Rust),
            name: Some("x".to_string()),
            namespace: None,
            path: dir.path().to_path_buf(),
            force: false,
            needs: Vec::new(),
        };
        let err = scaffold(opts).unwrap_err();
        assert!(err.to_string().contains("already exists"));
        // Existing file untouched.
        let content =
            fs::read_to_string(dir.path().join("apprafter").join("Application.cue")).unwrap();
        assert_eq!(content, "existing\n");
    }

    #[test]
    fn scaffold_force_overwrites_existing() {
        let dir = tempdir().unwrap();
        fs::write(dir.path().join("Cargo.toml"), "[package]\n").unwrap();
        fs::create_dir(dir.path().join("apprafter")).unwrap();
        fs::write(
            dir.path().join("apprafter").join("Application.cue"),
            "existing\n",
        )
        .unwrap();

        let opts = ScaffoldOpts {
            runtime: Some(Runtime::Rust),
            name: Some("x".to_string()),
            namespace: None,
            path: dir.path().to_path_buf(),
            force: true,
            needs: Vec::new(),
        };
        scaffold(opts).unwrap();
        let content =
            fs::read_to_string(dir.path().join("apprafter").join("Application.cue")).unwrap();
        assert!(!content.starts_with("existing"));
        assert!(content.contains("\"x\""));
    }

    #[test]
    fn scaffold_appends_gitignore_entry_when_absent() {
        let dir = tempdir().unwrap();
        fs::write(dir.path().join("Cargo.toml"), "[package]\n").unwrap();
        fs::write(dir.path().join(".gitignore"), "target/\nnode_modules/\n").unwrap();

        let opts = ScaffoldOpts {
            runtime: Some(Runtime::Rust),
            name: Some("x".to_string()),
            namespace: None,
            path: dir.path().to_path_buf(),
            force: false,
            needs: Vec::new(),
        };
        scaffold(opts).unwrap();
        let content = fs::read_to_string(dir.path().join(".gitignore")).unwrap();
        assert!(
            content.contains(".apprafter/local/"),
            "scaffold should append the local-state ignore; got:\n{content}"
        );
        // Original entries still there.
        assert!(content.contains("target/"));
        assert!(content.contains("node_modules/"));
    }

    #[test]
    fn scaffold_does_not_double_append_existing_gitignore_entry() {
        let dir = tempdir().unwrap();
        fs::write(dir.path().join("Cargo.toml"), "[package]\n").unwrap();
        fs::write(
            dir.path().join(".gitignore"),
            "target/\n.apprafter/local/\n",
        )
        .unwrap();

        let opts = ScaffoldOpts {
            runtime: Some(Runtime::Rust),
            name: Some("x".to_string()),
            namespace: None,
            path: dir.path().to_path_buf(),
            force: false,
            needs: Vec::new(),
        };
        scaffold(opts).unwrap();
        let content = fs::read_to_string(dir.path().join(".gitignore")).unwrap();
        let count = content.matches(".apprafter/local/").count();
        assert_eq!(count, 1, "scaffold should not duplicate gitignore entries");
    }

    #[test]
    fn scaffold_errors_on_inconclusive_runtime_detection_without_override() {
        // Empty dir → only Blank/Fallback. No High match;
        // requires explicit --runtime for standalone scaffold
        // (Part 3b's wizard will prompt).
        let dir = tempdir().unwrap();
        let opts = ScaffoldOpts {
            runtime: None,
            name: Some("x".to_string()),
            namespace: None,
            path: dir.path().to_path_buf(),
            force: false,
            needs: Vec::new(),
        };
        let err = scaffold(opts).unwrap_err();
        let msg = err.to_string();
        assert!(
            msg.contains("--runtime <slug>"),
            "error must point to the override flag; got: {msg}"
        );
    }

    #[test]
    fn scaffold_errors_on_multi_high_runtime_detection_without_override() {
        // bun + Cargo.toml → two Highs. Refuses to pick for
        // the operator; requires explicit --runtime.
        let dir = tempdir().unwrap();
        fs::write(dir.path().join("bun.lock"), "").unwrap();
        fs::write(dir.path().join("Cargo.toml"), "[package]\n").unwrap();

        let opts = ScaffoldOpts {
            runtime: None,
            name: Some("x".to_string()),
            namespace: None,
            path: dir.path().to_path_buf(),
            force: false,
            needs: Vec::new(),
        };
        let err = scaffold(opts).unwrap_err();
        let msg = err.to_string();
        assert!(msg.contains("Multiple runtimes"), "error: {msg}");
        assert!(msg.contains("bun"));
        assert!(msg.contains("rust"));
    }

    // ── CLI-only validation (the shared render/detect rules
    // ── and their tests live in cli-core::scaffold now).

    #[test]
    fn validate_dns_1123_accepts_well_formed() {
        assert!(validate_dns_1123("my-app").is_ok());
        assert!(validate_dns_1123("payments").is_ok());
        assert!(validate_dns_1123("a").is_ok());
        assert!(validate_dns_1123("app1").is_ok());
    }

    #[test]
    fn validate_dns_1123_rejects_uppercase_underscore_dashes() {
        assert!(validate_dns_1123("MyApp").is_err());
        assert!(validate_dns_1123("my_app").is_err());
        assert!(validate_dns_1123("-leading").is_err());
        assert!(validate_dns_1123("trailing-").is_err());
        assert!(validate_dns_1123("").is_err());
    }

    #[test]
    fn shared_render_surface_round_trips_through_this_module() {
        // The re-exports must stay the shared copy's surface:
        // a render through the CLI module's path equals one
        // through cli-core directly, so the CLI and the core's
        // Add-wizard local scaffold can never drift apart.
        assert_eq!(parse_runtime_slug("rust"), Some(Runtime::Rust));
        let via_cli = render_application(Runtime::Rust, "twin", "apprafter", None, &[]).unwrap();
        assert!(via_cli.contains("\"twin\""));
        assert_eq!(kebab_to_camel("my-app"), "myApp");
        assert_eq!(
            derive_image_from_url("https://github.com/Acme/Web").as_deref(),
            Some("ghcr.io/acme/web:latest")
        );
        assert!(needs_block(&[]).unwrap().is_empty());
        assert!(!derive_image_ref(None, "x").is_derived());
    }
}
