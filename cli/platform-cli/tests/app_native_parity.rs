// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! WI-1146 — a process-level D.6 app-parity entry point that runs on every OS the
//! `cargo test cli/` matrix has (Linux, macOS, Windows), through the repository's one
//! portable spawn point (`tests/common/spawn.rs`). No `#![cfg(unix)]` gate: the gate is
//! what made the golden harness (`golden.rs`, `fake_kube`, `terminal`) a silent no-op on
//! Windows, where a leg could report zero tests while claiming app coverage
//! (GOTCHA-977). Each case asserts the exit code, the exact stdout/stderr and the exact
//! file effects of the SHIPPED `apprafter` binary — never `--help`, never a source-text
//! scan, never an unconditional pass.
//!
//! How the stderr compares. The reference is a FORWARD RENDER: the test drives the same
//! `miette` engine the CLI installs (`MietteHandlerOpts`: unicode characters, no colour,
//! links on, cause chain on, two context lines) with the width the detached child always
//! resolves to — it has no terminal to measure, so 80 — and a test-owned diagnostic
//! carrying the independently pinned code, message and help (wording pinned from the
//! historical recordings below, never read out of product code or out of the child's
//! stderr). Fixture paths go into the message through the same std `join`/`display` the
//! product performs on the same bases, so the reference carries the exact native
//! separator spelling — backslashes and mixes included — and wraps where the child
//! wraps. The comparison is then RAW BYTES against RAW BYTES: no masking, no unrolling
//! of wraps, no hand-drawn wrap points (GOTCHA-100: the wrapper hard-splits long tokens
//! mid-path, so where a break falls is the engine's business, not a heuristic's).
//!
//! What keeps the reference from drifting with the engine: the anchor test renders the
//! RECORDED messages with the recorded paths and demands the historical Linux stderr
//! bytes back, wraps and trailing newlines included. A wrapping or style change in
//! `miette` fails the anchor loudly; a wording, path or ordering regression in the CLI
//! fails the process cases; a mutation of the pinned wording fails by construction (one
//! case asserts a one-word mutation against real child output must differ).
//!
//! Isolation and honesty of the guards: every child runs on a fresh scratch root
//! (`Spawn`), its `PATH` is the root's empty `bin` directory, so `git` and `cue` are
//! absent BY CONSTRUCTION on every OS — the scaffold falls into the recorded
//! `REPLACE-ME` image branch (the recording's `git remote get-url` probe found no
//! origin) and validate reports the recorded missing-`cue` refusal. Nothing reads user
//! state, contacts a cluster, a store or the network; nothing here passes or skips
//! because a native tool happens to be missing — absence is the asserted, deterministic
//! condition. No `cue` on the host is needed to build or run this file.
//!
//! Scope, stated plainly. Verified here: standalone `app scaffold` (success effect and
//! two refusals) and `app validate` (discovery refusal, missing-`cue` refusal) — the
//! offline, non-interactive slice of D.6. NOT covered, and not claimed: the
//! cluster-facing verbs (add/list/status/logs/open/remove/restart/rollback/unpin), the
//! interactive scaffold wizard, validate's `cue`-present success path, anything at a
//! pseudo-terminal, and any native Windows/macOS execution OBSERVED by this author —
//! this file was written and verified on Linux; the matrix's macOS and Windows legs are
//! where the first native evidence will appear, and the broader D.6 native-parity
//! criterion stays open until those results exist.

mod common;

use std::fmt;
use std::path::Path;

use common::spawn::Spawn;
use miette::GraphicalReportHandler;
use miette::GraphicalTheme;

/// The catch-all `CliError::Other` help text, as the recordings carry it under miette's
/// `help:` label (`cli-core/src/error.rs` is its origin; the bytes here are the
/// recordings').
const CATCH_ALL_HELP: &str = "This is the catch-all CLI error. The message above is the only context. If you see this often with the same wording, please file an issue — recurring messages should be promoted to a typed `CliError` variant with its own help text.";

/// Recorded `bad-name` message (replayed-original.json). The anchor renders it with the
/// recorded path-free wording; the process case reuses the same pinned wording.
const BAD_NAME_MESSAGE: &str = "app name 'Not_a_Name' is not DNS-1123 (lower-case [a-z0-9-], no leading/trailing dash). Pass `--name <name>` to override the cwd-derived default.";

/// Recorded `explicit-bun` stdout (replayed-original.json), with each occurrence of the
/// scaffolded manifest's path replaced by `<TARGET>`; the process case substitutes the
/// path spelled the way the product spells it (std join/display of the passed `--path`).
/// `println!` output is never wrapped, so this compares exactly on every host.
const SCAFFOLD_STDOUT: &str = "✓ Scaffolded <TARGET>\n  Runtime:   Bun (bun)\n  Name:      web\n  Namespace: team\n  .gitignore: appended `.apprafter/local/`\n\nNext steps:\n  1. Edit <TARGET> — replace `REPLACE-ME` in the image ref, tune ports.\n  2. Validate locally — `apprafter app validate`\n     (reproduces the cluster's render-time `cue` check, so\n     `claim.<type>.<field>` / `secret: \"name/key\"` refs resolve\n     exactly as they will at sync time; requires `cue` on PATH).\n  3. Commit + push to your git remote.\n  4. `apprafter app add` to register with Argo CD (from the same directory).\n";

/// Recorded `explicit-bun` file effect (replayed-original.json, `after`): the exact
/// bytes `app scaffold --runtime bun --name web --namespace team --needs redis --needs pg`
/// writes to `<repo>/apprafter/Application.cue`. Contains no path, so it compares
/// byte-for-byte on every OS.
const SCAFFOLDED_MANIFEST: &str = r##"// AppRafter Application manifest scaffolded by `apprafter
// app scaffold` (runtime preset: Bun).
//
// This is your code under your license — feel free to add
// your own SPDX-License-Identifier header on top. The CMP
// plugin renders this file at sync time. Check it locally with
// `apprafter app validate`, which lays out a workspace and
// injects the AppRafter v1alpha1 schemas for you — a bare
// `cue vet` here fails, because nothing is vendored beside this
// file. Argo CD's apiserver validates the rendered CR against
// the AppRafter CRD on apply.

package apprafter

import v1alpha1 "apprafter.io/schemas/v1alpha1"

web: v1alpha1.#Application & {
	metadata: {
		// DNS-1123 lowercase. Free to rename — the scaffold
		// pulls this from the directory you ran `apprafter
		// app scaffold` in.
		name: "web"

		// Target namespace where Argo CD applies the rendered Deployment +
		// Service. The AppRafter operator reconciles Applications in ANY
		// namespace; `apprafter` is only the CLI default — prefer one
		// namespace per product or repository bundle, matching `apprafter
		// app add --namespace`.
		namespace: "team"

		labels: {
			"apprafter.io/runtime":   "bun"
			"apprafter.io/component": "user-app"
		}
	}

	spec: base: {
		// TODO: replace `REPLACE-ME` with your registry owner / org and
		// pin a concrete tag. The CMP plugin doesn't pull the image —
		// that's kubelet's job; the tag must already exist in the
		// registry by the time Argo CD syncs, or pods land in
		// `ImagePullBackOff`.
		image: "ghcr.io/REPLACE-ME/web:latest"

		// Start with a single replica; scale once you have
		// observed load. The operator handles rolling
		// updates automatically.
		replicas: 1

		// Leave `resources` unset by default — the platform supplies
		// starting values and VPA right-sizes the running pod
		// automatically. Uncomment only after measuring actual usage
		// (writing any `resources` block opts this app out of VPA):
		//
		// resources: {
		//     requests: { cpu: "100m", memory: "128Mi" }
		//     limits:   { memory: "512Mi" }
		// }

		expose: {
			// Container port the Bun app
			// listens on. Defaults to 3000 for
			// Bun apps; override if your
			// process binds elsewhere.
			port: 3000

			// Internal-only by default (a ClusterIP Service). To
			// expose publicly, uncomment `network: "public"` and add
			// a `hostname` (a single host or a list) under one of the
			// cluster's registered allowedDomains zones; the operator
			// then renders the Gateway-API HTTPRoute automatically.
			// network:  "public"           // also "internal" (default) / "vpn"
			// hostname: "app.example.com"  // required when network: public
		}

		// Health checks. Without a `readiness` block the platform
		// still waits for something to accept a TCP connection on
		// the port above before sending traffic — point these at
		// your own endpoints to check more than that. Every timing
		// has a default (10s period, 2s timeout, 3 failures), so a
		// path is enough to start.
		//
		// probes: {
		//     readiness: path: "/health"
		//     liveness:  path: "/health"
		// }

		needs: {
			redis: { selector: { tier: "integrated" } }
			pg: { selector: { tier: "integrated" }, size: "small" }
		}

		// Environment variables. A value is a literal string, a
		// reference to a declared dependency's connection secret
		// (`claim.<type>.<field>`), or a reference to a secret you
		// sealed yourself (`secret: "<name>/<key>"`). Uncomment and
		// replace placeholders when needed:
		//
		// env: {
		//     "LOG_LEVEL":    "info"
		//     "APP_PORT":     "3000"
		//     "DATABASE_URL": claim.pg.url
		// }
	}

	// Per-environment overrides. The environment is chosen at
	// deploy time (`apprafter app add --env dev`) and its block
	// deep-merges onto `spec.base`, field by field — so an
	// environment carries only its diff and inherits the rest.
	// Uncomment and tune as you grow beyond a single environment:
	//
	// spec: environments: {
	//     dev: {
	//         replicas: 1
	//         probes: readiness: periodSeconds: 3
	//     }
	//     prod: {
	//         replicas: 3
	//         // expose: network: "public"
	//     }
	// }
}
"##;

/// Recorded `missing-cue` fixture (cli-package.json, `before`): the manifest the
/// validate-without-`cue` case finds, refuses to have no `cue` for, and leaves unchanged.
const VALIDATE_FIXTURE_MANIFEST: &str = r##"// SPDX-License-Identifier: MIT
//
// AppRafter Application manifest for the bun-http-starter.
// Vets against schemas/v1alpha1/application.cue. Operators
// replace the placeholder `image` with their registry/tag and
// commit the file into their bootstrap repo (Argo CD picks it
// up via spec.argocd.bootstrapRepo from cluster-bootstrap).

package apprafter

import v1alpha1 "apprafter.io/schemas/v1alpha1"

bunHttpStarter: v1alpha1.#Application & {
	metadata: {
		name:      "bun-http-starter"
		namespace: "default"
	}
	spec: {
		base: {
			image: "ghcr.io/your-org/bun-http-starter:0.1.0"
			// push->deploy default (ADR 0040): the operator resolves
			// this tag to a registry digest each reconcile, so a fresh
			// push to a mutable tag rolls the Deployment automatically.
			// `digest` is also the default when imagePolicy is omitted.
			// Set resolve: "off" to opt out for hand-pinned, reviewed
			// releases — the operator then renders the reference verbatim
			// and never polls the registry.
			imagePolicy: {resolve: "digest"}
			replicas: 1
			expose: {
				port:    3000
				network: "internal"
			}
			env: {
				LOG_LEVEL: "info"
			}
		}
		environments: {
			prod: {
				replicas: 3
			}
		}
	}
}
"##;

/// The recorded `missing` case's stderr, byte for byte (cli-package.json): the anchor
/// for the reference renderer — the wrap points, the solidus break inside the bundle
/// path, the help block and the two trailing newlines are the historical facts the
/// renderer must reproduce.
const RECORDED_MISSING_STDERR: &str = "Error: apprafter::cli::other\n\n  × no manifest found. Looked for the bundle directory '/tmp/fixture/missing/\n  │ apprafter' and for `*.cue` files in '/tmp/fixture/missing'. Pass the\n  │ directory holding the manifests: `apprafter app validate <dir>`.\n  help: This is the catch-all CLI error. The message above is the only\n        context. If you see this often with the same wording, please file an\n        issue — recurring messages should be promoted to a typed `CliError`\n        variant with its own help text.\n\n";

/// The recorded `bad-name` case's stderr, byte for byte (replayed-original.json): the
/// second anchor, carrying the OTHER miette break kind — a hard wrap after a solidus
/// mid-word (`no leading/` ⏎ `trailing dash`).
const RECORDED_BAD_NAME_STDERR: &str = "Error: apprafter::cli::other\n\n  × app name 'Not_a_Name' is not DNS-1123 (lower-case [a-z0-9-], no leading/\n  │ trailing dash). Pass `--name <name>` to override the cwd-derived default.\n  help: This is the catch-all CLI error. The message above is the only\n        context. If you see this often with the same wording, please file an\n        issue — recurring messages should be promoted to a typed `CliError`\n        variant with its own help text.\n\n";

/// The renderer the CLI installs (platform-cli/src/lib.rs `MietteHandlerOpts`:
/// unicode characters, links, cause chain, two context lines), with the one knob the
/// child resolves implicitly pinned: it has no terminal to measure, so the width is 80
/// on every OS. Unicode-no-colour is what those settings resolve to for a child on
/// pipes — the recorded bytes carry `×`/`│` and no escape sequences.
fn reference_renderer() -> GraphicalReportHandler {
    GraphicalReportHandler::new_themed(GraphicalTheme::unicode_nocolor())
        .with_width(80)
        .with_links(true)
        .with_cause_chain()
        .with_context_lines(2)
}

/// A test-owned diagnostic with only what the pinned wording needs: the typed code, the
/// message and the help. Nothing is read back from the product's error types.
#[derive(Debug)]
struct Pinned {
    code: &'static str,
    message: String,
    help: &'static str,
}

impl fmt::Display for Pinned {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for Pinned {}

impl miette::Diagnostic for Pinned {
    fn code<'a>(&'a self) -> Option<Box<dyn fmt::Display + 'a>> {
        Some(Box::new(self.code))
    }

    fn help<'a>(&'a self) -> Option<Box<dyn fmt::Display + 'a>> {
        Some(Box::new(self.help))
    }
}

/// The full stderr a `CliError::Other` refusal renders for `message`: `main`'s
/// `Error: {:?}` of the report — the code header, the wrapped message, the help block —
/// as the reference renderer draws it. `message` must already spell its fixture path
/// exactly as the product does (the wording helpers below build it with std
/// join/display on the same bases), so the reference wraps byte-for-byte where the
/// child wraps, hard splits included.
fn refusal_stderr(message: String) -> String {
    let diagnostic = Pinned {
        code: "apprafter::cli::other",
        message,
        help: CATCH_ALL_HELP,
    };
    let mut rendered = String::new();
    let report = miette::Report::new(diagnostic);
    reference_renderer()
        .render_report(&mut rendered, &*report)
        .expect("render a pinned diagnostic");
    format!("Error: {rendered}\n")
}

/// The refusal messages below are the recordings' wording, pinned here once each; the
/// paths enter through std join/display of the SAME bases the product joins and
/// displays, so each host sees its own separator spelling in both the child's output
/// and the reference.
///
/// The recorded `missing` case's message, for a bundle directory and cwd.
fn no_manifest_found_message(bundle: &Path, cwd: &Path) -> String {
    format!(
        "no manifest found. Looked for the bundle directory '{}' and for `*.cue` files \
         in '{}'. Pass the directory holding the manifests: \
         `apprafter app validate <dir>`.",
        bundle.display(),
        cwd.display()
    )
}

/// The recorded `existing` case's message, for the scaffold's target file.
fn manifest_exists_message(target: &Path) -> String {
    format!(
        "{} already exists. Pass `--force` to overwrite, or edit the existing manifest \
         in place.",
        target.display()
    )
}

/// The recorded `missing-cue` case's typed message, for the resolved bundle.
fn validation_failed_message(bundle: &Path) -> String {
    format!("manifest {} failed validation (1 error).", bundle.display())
}

/// The spelling the child's `std::env::current_dir()` returns for `dir`: on Unix, getcwd
/// resolves symlinked ancestors exactly as `canonicalize` does (macOS `/tmp` →
/// `/private/tmp`). On Windows, `CreateProcessW` / `GetCurrentDirectoryW` normalizes
/// separators like `GetFullPathNameW` (`std::path::absolute`) without expanding 8.3 short
/// names such as `%TEMP%`'s `RUNNER~1` (unlike `canonicalize`, which calls
/// `GetFinalPathNameByHandleW` and expands them).
fn child_cwd_spelling(dir: &Path) -> String {
    #[cfg(windows)]
    {
        std::path::absolute(dir)
            .expect("fixture dir exists")
            .to_string_lossy()
            .into_owned()
    }
    #[cfg(not(windows))]
    {
        dir.canonicalize()
            .expect("fixture dir exists")
            .to_string_lossy()
            .into_owned()
    }
}

#[test]
fn the_reference_renderer_reproduces_the_recorded_linux_stderr_byte_for_byte() {
    // Two recordings, both break kinds miette emits: a wrap at a space (the missing
    // case, which also wraps a path right after a solidus) and a hard wrap mid-word
    // after a solidus (`no leading/` ⏎ `trailing dash`, the bad-name case). The
    // renderer must reproduce the historical bytes — wrap points, header, help block
    // and trailing newlines — or the engine or the settings below drifted.
    assert_eq!(
        refusal_stderr(no_manifest_found_message(
            Path::new("/tmp/fixture/missing/apprafter"),
            Path::new("/tmp/fixture/missing"),
        )),
        RECORDED_MISSING_STDERR,
        "the reference renderer must reproduce the recorded missing-manifest stderr \
         byte for byte"
    );
    assert_eq!(
        refusal_stderr(BAD_NAME_MESSAGE.to_string()),
        RECORDED_BAD_NAME_STDERR,
        "the reference renderer must reproduce the recorded bad-name stderr byte for \
         byte"
    );
}

#[test]
fn scaffold_with_explicit_runtime_writes_the_recorded_manifest_stdout_and_gitignore() {
    let sp = Spawn::new();
    let repo = sp.path("fixture/explicit-bun");
    std::fs::create_dir_all(&repo).expect("fixture repo");
    std::fs::write(repo.join(".gitignore"), "target/\n").expect("fixture .gitignore");
    // The same std expression the product renders into its stdout and refusals.
    let target = repo.join("apprafter").join("Application.cue");

    // The child's PATH is the Spawn's empty `bin`, so the recording's
    // `git remote get-url origin` probe finds no origin here and the image stays the
    // recorded REPLACE-ME placeholder — on Linux, macOS and Windows alike.
    let out = sp
        .cmd(&[
            "app",
            "scaffold",
            "--runtime",
            "bun",
            "--name",
            "web",
            "--namespace",
            "team",
            "--needs",
            "redis",
            "--needs",
            "pg",
            "--path",
            repo.to_str().expect("utf-8 sandbox path"),
        ])
        .output()
        .expect("run apprafter app scaffold");

    assert_eq!(
        out.status.code(),
        Some(0),
        "scaffold exited {:?}; stderr: {}",
        out.status.code(),
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        SCAFFOLD_STDOUT.replace("<TARGET>", &target.display().to_string()),
        "scaffold stdout differs from the recorded explicit-bun run"
    );
    assert!(
        out.stderr.is_empty(),
        "scaffold printed to stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    // The file effect, byte for byte against the recording.
    let manifest = std::fs::read_to_string(&target).expect("manifest");
    assert_eq!(manifest, SCAFFOLDED_MANIFEST, "scaffolded manifest bytes");
    let gitignore = std::fs::read_to_string(repo.join(".gitignore")).expect(".gitignore");
    assert_eq!(
        gitignore, "target/\n.apprafter/local/\n",
        "the recorded .gitignore append"
    );
}

#[test]
fn scaffold_refuses_to_overwrite_an_existing_manifest_without_force() {
    let sp = Spawn::new();
    let repo = sp.path("fixture/existing");
    std::fs::create_dir_all(repo.join("apprafter")).expect("fixture apprafter dir");
    std::fs::write(
        repo.join("apprafter").join("Application.cue"),
        "package existing\n",
    )
    .expect("existing manifest");
    std::fs::write(repo.join(".gitignore"), "target/\n").expect("fixture .gitignore");
    let target = repo.join("apprafter").join("Application.cue");

    let out = sp
        .cmd(&[
            "app",
            "scaffold",
            "--runtime",
            "bun",
            "--name",
            "web",
            "--namespace",
            "team",
            "--path",
            repo.to_str().expect("utf-8 sandbox path"),
        ])
        .output()
        .expect("run apprafter app scaffold");

    assert_eq!(out.status.code(), Some(1), "a refusal exits 1");
    assert!(out.stdout.is_empty(), "a refusal prints nothing to stdout");
    assert_eq!(
        String::from_utf8_lossy(&out.stderr),
        refusal_stderr(manifest_exists_message(&target)),
        "the recorded already-exists refusal, rendered at the native path spelling"
    );
    // Nothing was written: the refusal names the file and stops before it.
    assert_eq!(
        std::fs::read_to_string(&target).expect("manifest"),
        "package existing\n",
        "the existing manifest must be untouched"
    );
    assert_eq!(
        std::fs::read_to_string(repo.join(".gitignore")).expect(".gitignore"),
        "target/\n",
        "the .gitignore must be untouched"
    );
}

#[test]
fn scaffold_refuses_a_cwd_derived_name_that_is_not_dns1123_and_writes_nothing() {
    let sp = Spawn::new();
    let repo = sp.path("fixture/Not_a_Name");
    std::fs::create_dir_all(&repo).expect("fixture repo");
    std::fs::write(repo.join(".gitignore"), "target/\n").expect("fixture .gitignore");

    // No `--name`: the app name derives from the directory, as the recording's bad-name
    // case ran.
    let out = sp
        .cmd(&[
            "app",
            "scaffold",
            "--runtime",
            "bun",
            "--path",
            repo.to_str().expect("utf-8 sandbox path"),
        ])
        .output()
        .expect("run apprafter app scaffold");

    assert_eq!(out.status.code(), Some(1), "a refusal exits 1");
    assert!(out.stdout.is_empty(), "a refusal prints nothing to stdout");
    assert_eq!(
        String::from_utf8_lossy(&out.stderr),
        refusal_stderr(BAD_NAME_MESSAGE.to_string()),
        "the recorded bad-name refusal"
    );
    assert!(
        !repo.join("apprafter").exists(),
        "a refused scaffold must not create the apprafter/ directory"
    );
    assert_eq!(
        std::fs::read_to_string(repo.join(".gitignore")).expect(".gitignore"),
        "target/\n",
        "the .gitignore must be untouched"
    );
}

#[test]
fn validate_with_no_manifest_anywhere_refuses_and_names_both_discovery_paths() {
    let sp = Spawn::new();
    let cwd = sp.path("fixture/missing");
    std::fs::create_dir_all(&cwd).expect("fixture cwd");
    let sp = sp.current_dir(&cwd);
    // The child's cwd, spelled as the child itself spells it when the discovery
    // refusal prints it — and the bundle path joined the way the product joins it.
    let native = child_cwd_spelling(&cwd);
    let bundle = Path::new(&native).join("apprafter");

    let out = sp
        .cmd(&["app", "validate"])
        .output()
        .expect("run apprafter app validate");

    assert_eq!(out.status.code(), Some(1), "a refusal exits 1");
    assert!(out.stdout.is_empty(), "a refusal prints nothing to stdout");
    assert_eq!(
        String::from_utf8_lossy(&out.stderr),
        refusal_stderr(no_manifest_found_message(&bundle, Path::new(&native))),
        "the recorded no-manifest refusal, rendered at the native path spelling"
    );
}

#[test]
fn validate_without_cue_on_the_childs_path_reports_the_missing_binary_and_leaves_the_manifest() {
    let sp = Spawn::new();
    let cwd = sp.path("fixture/missing-cue");
    std::fs::create_dir_all(cwd.join("apprafter")).expect("fixture bundle dir");
    std::fs::write(
        cwd.join("apprafter").join("Application.cue"),
        VALIDATE_FIXTURE_MANIFEST,
    )
    .expect("fixture manifest");
    let sp = sp.current_dir(&cwd);
    let native = child_cwd_spelling(&cwd);
    let bundle = Path::new(&native).join("apprafter");

    // The child's PATH is the Spawn's empty `bin` and `CUE_BIN` is unset, so the
    // binary `validate` needs is deterministically absent on every OS — the refusal is
    // the assertion, never a skip.
    let out = sp
        .cmd(&["app", "validate"])
        .output()
        .expect("run apprafter app validate");

    assert_eq!(out.status.code(), Some(1), "a failed validation exits 1");
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        format!("Validating {} …\n", bundle.display()),
        "validate names the bundle it resolved before refusing"
    );
    assert_eq!(
        String::from_utf8_lossy(&out.stderr),
        format!(
            "✗ validation failed:\n  `cue` binary not found on PATH\n{}",
            refusal_stderr(validation_failed_message(&bundle))
        ),
        "the recorded missing-cue refusal, rendered at the native path spelling"
    );
    assert_eq!(
        std::fs::read_to_string(cwd.join("apprafter").join("Application.cue")).expect("manifest"),
        VALIDATE_FIXTURE_MANIFEST,
        "the refused validation must leave the manifest untouched"
    );
}

#[test]
fn an_oversized_single_component_cwd_hard_splits_inside_the_token_and_still_matches_the_render() {
    // GOTCHA-100, exercised against the real child: one long directory component puts
    // the bundle path inside ONE unbreakable token far past the width, so miette must
    // hard-split it mid-path. The reference renderer runs the same engine at the same
    // width over the same native spelling, so the split it draws must be the split the
    // child drew — byte for byte.
    let sp = Spawn::new();
    let long = "L".repeat(72);
    let cwd = sp.path(&long);
    std::fs::create_dir_all(&cwd).expect("fixture cwd");
    let sp = sp.current_dir(&cwd);
    let native = child_cwd_spelling(&cwd);
    let bundle = Path::new(&native).join("apprafter");

    let out = sp
        .cmd(&["app", "validate"])
        .output()
        .expect("run apprafter app validate");

    assert_eq!(out.status.code(), Some(1), "a refusal exits 1");
    assert!(out.stdout.is_empty(), "a refusal prints nothing to stdout");
    let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
    assert!(
        stderr.contains("  │ "),
        "the oversized path token cannot fit the width: the wrapper must have \
         hard-split it, and the raw stderr must show the wrap"
    );
    assert_eq!(
        stderr,
        refusal_stderr(no_manifest_found_message(&bundle, Path::new(&native))),
        "the rendered reference must reproduce the hard-split refusal byte for byte"
    );
}

#[test]
fn a_windows_separated_long_path_matches_the_render_and_a_one_word_mutation_fails() {
    // A path component spelled the way Windows separates: backslashes are filename
    // characters on Linux (one owned component, so the path stays inside the sandbox)
    // and separators on Windows (nested components) — either way, both sides build the
    // same std path from the same argv string, and the product prints the path bytes
    // verbatim. Separators inside the token, a hard split through them, and the bytes
    // around them must all come back unchanged.
    let sp = Spawn::new();
    let repo = sp.path(r"Users\runneradmin\AppData\Local\Temp\.tmpWI1146");
    std::fs::create_dir_all(repo.join("apprafter")).expect("fixture apprafter dir");
    std::fs::write(
        repo.join("apprafter").join("Application.cue"),
        "package existing\n",
    )
    .expect("existing manifest");
    let target = repo.join("apprafter").join("Application.cue");

    let out = sp
        .cmd(&[
            "app",
            "scaffold",
            "--runtime",
            "bun",
            "--name",
            "web",
            "--namespace",
            "team",
            "--path",
            repo.to_str().expect("utf-8 sandbox path"),
        ])
        .output()
        .expect("run apprafter app scaffold");

    assert_eq!(out.status.code(), Some(1), "a refusal exits 1");
    assert!(out.stdout.is_empty(), "a refusal prints nothing to stdout");
    let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
    assert!(
        stderr.contains("  │ "),
        "the separator-rich path cannot fit the width: the wrapper must have \
         hard-split it, and the raw stderr must show the wrap"
    );
    assert_eq!(
        stderr,
        refusal_stderr(manifest_exists_message(&target)),
        "the rendered reference must reproduce the backslash-separator refusal byte \
         for byte"
    );

    // Under the real renderer alone: a realistic drive path, short enough to fit one
    // line, must come out with its bytes verbatim — the renderer never rewrites path
    // separators.
    let drive_target = r"C:\Temp\.tmpWI1146\fixture\existing\apprafter\Application.cue".to_string();
    let rendered = refusal_stderr(format!(
        "{drive_target} already exists. Pass `--force` to overwrite, or edit the \
         existing manifest in place."
    ));
    assert!(
        rendered.contains(drive_target.as_str()),
        "the renderer must keep the drive-path bytes verbatim, separators included"
    );

    // And the comparison is live: one word off the pinned wording, rendered the same
    // way, must fail against the real child's stderr.
    let mutated = manifest_exists_message(&target).replacen("already exists", "already existed", 1);
    assert_ne!(
        refusal_stderr(mutated),
        stderr,
        "a one-word mutation of the pinned message must fail against the real child's \
         stderr"
    );
}
