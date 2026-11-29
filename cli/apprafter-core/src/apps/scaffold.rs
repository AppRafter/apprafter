// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The Add wizard's separately confirmed LOCAL scaffold (D.6,
//! WI-1080): when the selected project lacks `apprafter/
//! Application.cue`, a client may offer to generate it — as its own
//! consent step, entirely separate from the cluster registration
//! (WI-1077's prepare/apply lives in [`super::register`]).
//!
//! The rules this module enforces, so no client can get them wrong
//! independently:
//!
//! * The selected project is the ONLY write target: exactly
//!   `<project>/apprafter/Application.cue` and, at most, an append
//!   of [`GITIGNORE_LOCAL_LINE`] to `<project>/.gitignore`. There is
//!   no ambient cwd — the caller hands the explicit folder — and no
//!   real store, cluster or network touch anywhere.
//! * NOTHING is written before explicit consent: [`plan`] only reads
//!   and renders; the exact bytes land in the plan for the review
//!   sheet, and only [`generate`] writes, once, per confirmed plan.
//! * An existing manifest is never replaced on this path — no
//!   `--force` exists here ([`NoLocalManifest::ManifestExists`]), so
//!   refusing the local action leaves the project byte-identical.
//! * An existing `apprafter/cue.mod` — the pre-2.12 vendored schema
//!   tree — is a typed refusal ([`NoLocalManifest::VendoredModule`]),
//!   NEVER a silent erase. The CLI's standalone `app scaffold` still
//!   removes it by its own ADR 0046 policy; this path refuses
//!   instead, so the operator sees the legacy-module impact and
//!   decides, rather than losing files behind a wizard.
//! * No write goes through a symlink: a symlinked `apprafter/`
//!   component refuses ([`NoLocalManifest::Escape`]) rather than
//!   following it outside the chosen directory; a symlinked
//!   `.gitignore` is never followed — the append is skipped and the
//!   skip is reported ([`GitignorePlan::SkippedSymlink`]).
//! * Existing `.gitignore` entries are preserved: the effect is
//!   append-only — the required suffix (a leading newline when the
//!   file does not end with one, then the line) appended to the
//!   inspected regular file's end, its existing content never
//!   rewritten or truncated — and reported truthfully: appended,
//!   already-present, absent-file, unreadable-at-plan or
//!   skipped-symlink ([`GitignorePlan`], [`GitignoreDone`]). The
//!   write-time step re-inspects and only carries out the REVIEWED
//!   effect: a drifted state is left untouched
//!   ([`GitignoreDone::StateChanged`]), never an unreviewed append,
//!   and an inspection failure is never reported as an absent file.
//! * The generate is BOUND to the reviewed folder — canonical path
//!   and, on Unix, device + inode. A directory that moved, was
//!   replaced or is re-pointed across consent is a typed refusal
//!   ([`NoLocalManifest::ProjectChanged`]), never a write target.
//! * After a successful generate the manifest is reread and
//!   VERIFIED to equal the confirmed content before anything else
//!   runs ([`LocalScaffoldOutcome::manifest_content`] is that
//!   verified fact); a write that cannot be verified is the
//!   truthful partial [`LocalScaffoldGenerated::WrittenButUnverified`]
//!   — the file exists, the caller must say so, nothing is deleted.
//!   If the caller then cancels the registration, the generated
//!   file stays — the outcome is the caller's to report.
//!
//! The rendering reuses the CLI's ONE copy of the presets and the
//! template engine ([`cli_core::scaffold`]) — the desktop generates
//! byte-identically to `apprafter app scaffold`, including the
//! git-origin image derivation the caller passes in.
//!
//! Refusals are typed ([`NoLocalManifest`]) so the wizard words each
//! arm its own way; a cancellation is the read/write's error
//! ([`CoreError::Cancelled`]), never an arm. The plan's payload keeps
//! the typed [`Runtime`] and the raw project [`Path`] Rust-side only;
//! the serialised review carries slugs and display paths, and
//! nothing here has a `Deserialize` — nothing outside Rust can hand
//! a plan back.
//!
//! WI-1130 adds the STANDALONE scaffold's read-only prepare beside
//! this Add surface ([`standalone`], re-exported below): the same
//! render, rules and bindings, its own closed intent for create vs
//! an explicitly reviewed replacement, and a reviewed listing of a
//! stale vendored `apprafter/cue.mod`. The Add types, wire shape
//! and plan/generate are unchanged.
//!
//! WI-1133 adds the standalone generate beside the Add generate
//! ([`generate_standalone`], re-exported below): ONLY the held plan
//! executes — no caller-supplied file list, no caller-supplied
//! bytes. The reviewed root, target, old bytes and the COMPLETE
//! legacy tree (identities and digests) are re-verified BEFORE any
//! effect; the manifest lands create-new on a Create and, on a
//! Replace, through a fully prepared scratch file and one rename
//! (the old file stands until the replacement is ready, and shared
//! hard links never change data); only the enumerated legacy
//! entries are removed, deepest first — the reviewed set re-checked
//! whole at the manifest→cleanup boundary and every entry
//! re-checked (identity and bytes) right before its removal, never
//! a blanket recursive removal; and the typed receipt reports the
//! manifest, the cleanup (including a partial stop that preserves
//! every unreviewed entry) and the gitignore.

use std::path::{Path, PathBuf};

use serde::Serialize;

use cli_core::scaffold::{
    defaults_for, render_application, Runtime, GITIGNORE_LOCAL_LINE, KNOWN_NEEDS,
};

use crate::apps::is_dns_label;
use crate::cancel::CancellationToken;
use crate::error::{CoreError, CoreResult};
use cli_core::CliError;

// WI-1130: the STANDALONE scaffold's read-only prepare — its own
// closed intent (create vs explicitly reviewed replacement) over
// the SAME render, DNS/needs rules, project binding and
// `.gitignore` review this module already uses for Add. Kept as
// its own submodule so the Add surface above — every wire type,
// `plan` and `generate` — stays exactly as accepted: no flag leaks
// into the Add generate from it.
mod standalone;

pub use standalone::{
    generate_standalone, prepare_standalone, LegacyCleanupDone, LegacyEntryKind,
    LegacyModuleCleanup, LegacyModuleEntryHeld, LegacyModuleHeld, ManifestDone,
    NoStandaloneScaffold, ReplacedManifest, ReplacedManifestHeld, StandaloneIntent,
    StandaloneScaffoldGenerated, StandaloneScaffoldOutcome, StandaloneScaffoldPlan,
    StandaloneScaffoldPayload, StandaloneScaffoldPrepared, StandaloneScaffoldReview,
};

/// One filesystem failure at the read/write door: the core's error
/// shape ([`CoreError::Cli`]) around the CLI's [`CliError::Io`], with
/// the exact path and step prefixed so the operator's screen names
/// the one destination that failed.
/// The lstat fact for one path: `None` when it does not exist (the
/// destination usually does not, yet), the read's error when the OS
/// cannot answer for any other reason.
fn link_kind(path: &Path) -> CoreResult<Option<std::fs::Metadata>> {
    match std::fs::symlink_metadata(path) {
        Ok(md) => Ok(Some(md)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(io_err(format!("read {}", path.display()), e)),
    }
}

fn io_err(context: impl std::fmt::Display, e: std::io::Error) -> CoreError {
    CoreError::from(CliError::Io(std::io::Error::other(format!(
        "{context}: {e}"
    ))))
}

/// The Add wizard's local-scaffold input set, typed and closed —
/// every field the render and the review need and nothing else (the
/// desktop fills it from its own wizard answers; the CLI's step 0
/// fills it from its prompts). The git origin is the caller's
/// already-read fact ([`super::source`]'s world): this module spawns
/// no process of its own.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalScaffoldChoices {
    /// The preset to render ([`Runtime`], the CLI's registry key).
    pub runtime: Runtime,
    /// `metadata.name` and the CUE binding stem — DNS-1123.
    pub name: String,
    /// `metadata.namespace` — DNS-1123.
    pub namespace: String,
    /// Validated `--needs` kinds ([`KNOWN_NEEDS`]); rendered into
    /// `spec.base.needs`.
    pub needs: Vec<String>,
    /// The selected project's git origin, when one is known —
    /// drives the derived-vs-placeholder image ref exactly as the
    /// CLI's scaffold derives it. `None` is an absent fact, not a
    /// guess.
    pub git_origin: Option<String>,
}

/// Why no local plan exists. Every arm is a typed `Ok` answer the
/// caller words its own way; a cancellation is the read's `Err`.
/// Paths are display forms of the exact local destinations.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(tag = "why", rename_all = "snake_case")]
pub enum NoLocalManifest {
    /// The selected folder does not exist or is not a directory —
    /// the explicit folder is the only write target, so there is
    /// nothing to scaffold into.
    ProjectMissing {
        /// The folder as given.
        path: String,
    },
    /// The folder at `path` is no longer the reviewed project — it
    /// moved, was replaced by a different directory under the same
    /// name, or the path now resolves elsewhere. Generate is bound
    /// to the folder the review inspected (canonical path and, on
    /// Unix, device + inode); a changed world is refused, never
    /// written into.
    ProjectChanged {
        /// The folder as given.
        path: String,
    },
    /// `apprafter/Application.cue` already exists (any file kind).
    /// The Add path has no overwrite — the operator edits the
    /// existing manifest in place, or runs the CLI's standalone
    /// `app scaffold --force` on their own decision.
    ManifestExists {
        /// The exact existing destination.
        path: String,
    },
    /// `apprafter/cue.mod` exists (directory, file or symlink): the
    /// pre-2.12 vendored schema tree the CLI's standalone scaffold
    /// would silently remove. This path REFUSES instead — the
    /// operator keeps their files and decides what to do with the
    /// legacy module; nothing was touched.
    VendoredModule {
        /// The exact `apprafter/cue.mod` found.
        path: String,
    },
    /// `apprafter/` exists but is a symlink. Never followed: its
    /// target may leave the chosen directory, and the one rule here
    /// is that no write escapes the selected project.
    Escape {
        /// The symlinked component.
        path: String,
    },
    /// `apprafter/` exists but is not a directory, so the manifest
    /// cannot be created under it — and this path never deletes or
    /// replaces whatever stands there.
    ManifestParentBlocked {
        /// The blocking path.
        path: String,
    },
    /// The app name is not a DNS-1123 label — refused before
    /// anything is rendered (the CLI's own rule).
    InvalidName {
        /// The name that failed.
        name: String,
    },
    /// The namespace is not a DNS-1123 label — refused before
    /// anything is rendered.
    InvalidNamespace {
        /// The namespace that failed.
        namespace: String,
    },
    /// A `needs` kind outside the closed launch set
    /// ([`KNOWN_NEEDS`]).
    UnknownNeed {
        /// The offending value.
        value: String,
        /// The supported set.
        supported: Vec<String>,
    },
    /// The template engine refused (an unsubstituted placeholder —
    /// a template/registry drift, an internal bug, never operator
    /// input). Nothing was written.
    Render {
        /// The engine's own reason.
        detail: String,
    },
}

/// The planned `.gitignore` effect — the PREVIEW the review shows.
/// What actually happens is [`GitignoreDone`], re-verified from disk
/// at write time; a file that changed between plan and generate is
/// reported as it ended up, not as it was previewed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(tag = "gitignore", rename_all = "snake_case")]
pub enum GitignorePlan {
    /// `.gitignore` exists as a regular file and does not list the
    /// line yet: generate appends ONLY the required suffix (a
    /// leading newline when the file does not end with one, then the
    /// line) to that file's end — existing content is never
    /// rewritten, truncated or re-created.
    Append,
    /// The line is already there (whitespace-trimmed match, the
    /// CLI's rule): nothing is written.
    Keep,
    /// No `.gitignore` in the project: none is created — the CLI's
    /// standalone scaffold behaves the same way.
    Absent,
    /// `.gitignore` is a symlink: never followed (its target may
    /// leave the chosen directory), so the append is skipped and
    /// the skip is reported. The manifest itself still generates.
    SkippedSymlink,
    /// `.gitignore` exists but could not be inspected — a read
    /// error, or it is not a regular file. DISTINCT from absent on
    /// purpose: the review never guesses an effect it could not
    /// see. The manifest itself still generates; the write-time
    /// step re-inspects and only ever carries out an effect this
    /// review named.
    Unreadable {
        /// Why the inspection could not answer.
        detail: String,
    },
}

/// What generate ACTUALLY did to `.gitignore` — the review's effect,
/// re-verified on the disk AS IT IS before any append. A `.gitignore`
/// whose state no longer matches the reviewed effect is left alone
/// ([`GitignoreDone::StateChanged`]): no append the operator never
/// reviewed. What happened is always distinguishable — a failed
/// inspection ([`GitignoreDone::Failed`]) is never reported as an
/// absent file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(tag = "gitignore", rename_all = "snake_case")]
pub enum GitignoreDone {
    /// The reviewed append happened: ONLY the required suffix (a
    /// leading newline when the file did not end with one, then the
    /// line) was appended to the inspected regular file's end.
    /// Existing content was never rewritten, truncated or replaced.
    Appended,
    /// The line was already present, as reviewed; nothing written.
    Keep,
    /// No `.gitignore` existed, as reviewed; none was created.
    Absent,
    /// Symlinked `.gitignore`, as reviewed; not followed, nothing
    /// written.
    SkippedSymlink,
    /// The reviewed effect could not be carried out — the append
    /// itself failed, or the inspection the review could not make
    /// still cannot be made. `detail` carries the OS's own words.
    Failed {
        /// Why the effect did not happen.
        detail: String,
    },
    /// The `.gitignore`'s state changed between the review and the
    /// execute. NOTHING was appended — the operator never reviewed
    /// this state's effect — and the file is left exactly as the
    /// execute found it. `planned` and `current` are the two effect
    /// summaries (`append`, `keep`, `absent`, `skipped symlink`,
    /// `unreadable`).
    StateChanged {
        /// The effect the review showed.
        planned: String,
        /// The effect the disk now presents.
        current: String,
    },
}

/// The serialisable review of one confirmed-in-advance local
/// scaffold: the exact destination, the exact bytes, the runtime
/// facts and the planned gitignore effect. Crosses IPC — it names
/// only the caller's own selected folder and the content their repo
/// is about to gain.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct LocalScaffoldReview {
    /// The explicit folder the writes are scoped to (display form).
    pub project: String,
    /// `<project>/apprafter/` (display form) — created when absent.
    pub apprafter_dir: String,
    /// `<project>/apprafter/Application.cue` (display form) — the
    /// exact, inspectable destination.
    pub destination: String,
    /// The EXACT bytes generate will write. The operator confirms
    /// this content, and this content is what lands.
    pub content: String,
    /// The preset's slug (the `--runtime` spelling).
    pub runtime_slug: String,
    /// The preset's display name (the CLI's registry wording).
    pub runtime_display: String,
    /// The preset's primary port, baked into the template.
    pub port: u16,
    /// `metadata.name`, as validated.
    pub name: String,
    /// `metadata.namespace`, as validated.
    pub namespace: String,
    /// The validated `needs` kinds (de-duplicated, first-seen
    /// order — the render's own rule).
    pub needs: Vec<String>,
    /// The planned `.gitignore` effect.
    pub gitignore: GitignorePlan,
}

/// The Rust-side payload a READY plan carries — never serialised
/// (`#[serde(skip)]`): the typed preset and the ROOT BINDING the
/// generate re-checks and writes against. With no `Deserialize` on
/// the plan, nothing outside Rust can hand one back, and generate
/// can only ever execute the exact facts the review showed, on the
/// exact folder the review inspected.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalScaffoldPayload {
    /// The explicit folder, raw (the caller's spelling).
    pub project: PathBuf,
    /// The folder the review inspected, bound ([`RootBinding`]).
    /// Generate refuses unless the folder at `project` is STILL this
    /// directory — a moved, replaced or re-pointed path is a changed
    /// world, never a write target.
    pub root: RootBinding,
    /// The typed preset (the review carries only its slug/display).
    pub runtime: Runtime,
}

/// One reviewed project folder's identity: its canonical path and —
/// on Unix — the directory's device and inode, so a same-named
/// REPLACEMENT directory is also refused, not just a moved path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RootBinding {
    /// `canonicalize(project)` at plan time.
    pub canonical: PathBuf,
    /// The directory's device id (Unix only; the comparison is
    /// canonical-path-only elsewhere).
    #[cfg(unix)]
    pub dev: u64,
    /// The directory's inode number (Unix only).
    #[cfg(unix)]
    pub ino: u64,
}

/// Bind the folder at `project` for a plan or a generate. `None`
/// when the path does not resolve (the caller words its own
/// ProjectMissing); a read failure other than absence is the read's
/// error.
fn bind_root(project: &Path) -> CoreResult<Option<RootBinding>> {
    let canonical = match project.canonicalize() {
        Ok(c) => c,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(io_err(format!("resolve {}", project.display()), e)),
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let md = std::fs::metadata(&canonical)
            .map_err(|e| io_err(format!("read {}", project.display()), e))?;
        Ok(Some(RootBinding {
            canonical,
            dev: md.dev(),
            ino: md.ino(),
        }))
    }
    #[cfg(not(unix))]
    Ok(Some(RootBinding { canonical }))
}

/// One planned local scaffold: the review the caller confirms plus
/// the Rust-side payload it is bound to.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct LocalScaffoldPlan {
    /// The serialisable review.
    pub review: LocalScaffoldReview,
    /// Rust-side only; never on the wire.
    #[serde(skip)]
    pub payload: LocalScaffoldPayload,
}

/// The plan outcome: a ready, inspectable plan — or a typed refusal.
/// Serialisation shows the review or the `why`; the payload never
/// crosses.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(
    tag = "local",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum LocalScaffoldPrepared {
    /// Every check passed; the exact effects are inspectable. No
    /// write has happened.
    Ready {
        /// The plan to confirm. Boxed: beside `Refused`'s nothing,
        /// the review's exact content is clippy's `large_enum_
        /// variant`.
        plan: Box<LocalScaffoldPlan>,
    },
    /// Refused before any plan existed ([`NoLocalManifest`]); the
    /// project was not touched.
    Refused {
        /// The typed why.
        why: NoLocalManifest,
    },
}

/// One successful, VERIFIED local generate. The manifest was written
/// ONCE (create-new — an appearing destination is a refusal, never
/// an overwrite), its bytes were reread and verified to equal the
/// confirmed content before anything else ran, and the gitignore
/// effect is reported as it ended up. `manifest_content` is that
/// verified fact — never an arbitrary reread of a file that may
/// have changed underneath (see [`LocalScaffoldGenerated::
/// WrittenButUnverified`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct LocalScaffoldOutcome {
    /// The exact destination written (display form).
    pub manifest_path: String,
    /// The verified bytes — the reread that EQUALS the confirmed
    /// content, the fact the caller reports and the registration
    /// review builds on.
    pub manifest_content: String,
    /// What actually happened to `.gitignore`.
    pub gitignore: GitignoreDone,
}

/// The generate outcome: done and verified (every effect reported),
/// a TRUTHFUL PARTIAL (the manifest exists but could not be
/// verified — reported, never silently swallowed), or a typed
/// refusal when a re-checked fact no longer holds — the project was
/// left as the refusal found it.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "generate",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum LocalScaffoldGenerated {
    /// Written and verified: the reread equals the confirmed
    /// content; every effect is reported.
    Done {
        /// The per-effect results.
        outcome: LocalScaffoldOutcome,
    },
    /// TRUTHFUL PARTIAL: the manifest WAS created at `path` —
    /// create-new succeeded — but its content could not be verified
    /// as the confirmed bytes (a mid-write failure, or a reread
    /// that differs). The file is left exactly as this call last
    /// saw it; nothing is deleted; the caller must report it. The
    /// gitignore never ran in this state.
    WrittenButUnverified {
        /// The destination that now exists.
        path: String,
        /// Why the content could not be verified.
        detail: String,
        /// The gitignore effect at that moment (not attempted).
        gitignore: GitignoreDone,
    },
    /// A re-checked fact changed or was missed — nothing was
    /// written ([`NoLocalManifest`]).
    Refused {
        /// The typed why.
        why: NoLocalManifest,
    },
}

/// Plan the Add wizard's local scaffold against ONE explicit
/// project folder — read-only. Detection is the caller's suggestion
/// surface (`cli_core::scaffold::detect_runtimes` over the same
/// folder); this function judges the caller's already-chosen
/// [`LocalScaffoldChoices`]: the identity validated BEFORE anything
/// renders (the CLI's own DNS-1123 rules via
/// [`is_dns_label`], the closed [`KNOWN_NEEDS`] set), the
/// destination's facts checked on the real file system, the content
/// rendered through the CLI's ONE template copy. A cancel before or
/// during the read is [`CoreError::Cancelled`]; every refusal is
/// typed and nothing was written.
pub fn plan(
    project: &Path,
    choices: &LocalScaffoldChoices,
    cancel: &CancellationToken,
) -> CoreResult<LocalScaffoldPrepared> {
    cancel.check()?;

    // (1) The identity, before any path is probed and before
    // anything renders — the CLI's own rules.
    if !is_dns_label(&choices.name) {
        return Ok(LocalScaffoldPrepared::Refused {
            why: NoLocalManifest::InvalidName {
                name: choices.name.clone(),
            },
        });
    }
    if !is_dns_label(&choices.namespace) {
        return Ok(LocalScaffoldPrepared::Refused {
            why: NoLocalManifest::InvalidNamespace {
                namespace: choices.namespace.clone(),
            },
        });
    }
    for n in &choices.needs {
        if !KNOWN_NEEDS.contains(&n.as_str()) {
            return Ok(LocalScaffoldPrepared::Refused {
                why: NoLocalManifest::UnknownNeed {
                    value: n.clone(),
                    supported: KNOWN_NEEDS.iter().map(|s| s.to_string()).collect(),
                },
            });
        }
    }

    // (2) The folder itself: it must exist as a directory, and the
    // plan BINDS it — canonical path and, on Unix, device + inode —
    // so generate can refuse a path that no longer names the
    // reviewed directory. A symlinked root is the caller's own
    // explicit choice (and is often the truth — /tmp on macOS);
    // only components INSIDE the chosen directory must never be
    // symlinks.
    if !project.is_dir() {
        return Ok(LocalScaffoldPrepared::Refused {
            why: NoLocalManifest::ProjectMissing {
                path: project.display().to_string(),
            },
        });
    }
    let root = match bind_root(project)? {
        Some(root) => root,
        None => {
            return Ok(LocalScaffoldPrepared::Refused {
                why: NoLocalManifest::ProjectMissing {
                    path: project.display().to_string(),
                },
            })
        }
    };

    let apprafter_dir = project.join("apprafter");
    let destination = apprafter_dir.join("Application.cue");

    // (3) The destination's facts, in the order they matter:
    // a symlinked component FIRST (escape before existence), then
    // the legacy vendored module (refuse, never erase), then the
    // existing manifest (never replaced on this path).
    if link_kind(&apprafter_dir)?.is_some_and(|md| md.file_type().is_symlink()) {
        return Ok(LocalScaffoldPrepared::Refused {
            why: NoLocalManifest::Escape {
                path: apprafter_dir.display().to_string(),
            },
        });
    }
    let cue_mod = apprafter_dir.join("cue.mod");
    if cue_mod.symlink_metadata().is_ok() {
        return Ok(LocalScaffoldPrepared::Refused {
            why: NoLocalManifest::VendoredModule {
                path: cue_mod.display().to_string(),
            },
        });
    }
    if destination.symlink_metadata().is_ok() {
        return Ok(LocalScaffoldPrepared::Refused {
            why: NoLocalManifest::ManifestExists {
                path: destination.display().to_string(),
            },
        });
    }
    if apprafter_dir.exists() && !apprafter_dir.is_dir() {
        return Ok(LocalScaffoldPrepared::Refused {
            why: NoLocalManifest::ManifestParentBlocked {
                path: apprafter_dir.display().to_string(),
            },
        });
    }

    // (4) The `.gitignore` PREVIEW — re-derived again at write
    // time; the outcome reports what actually ended up true.
    let gitignore = gitignore_plan(project);

    // (5) The render — the CLI's ONE copy, byte-identical to
    // `apprafter app scaffold` for the same inputs.
    let content = match render_application(
        choices.runtime,
        &choices.name,
        &choices.namespace,
        choices.git_origin.as_deref(),
        &choices.needs,
    ) {
        Ok(c) => c,
        Err(e) => {
            return Ok(LocalScaffoldPrepared::Refused {
                why: NoLocalManifest::Render {
                    detail: e.to_string(),
                },
            })
        }
    };

    // (6) A cancel that landed while the read ran gets no ready
    // plan (B84's shape at this read's door).
    cancel.check()?;

    let defaults = defaults_for(choices.runtime);
    Ok(LocalScaffoldPrepared::Ready {
        plan: Box::new(LocalScaffoldPlan {
            review: LocalScaffoldReview {
                project: project.display().to_string(),
                apprafter_dir: apprafter_dir.display().to_string(),
                destination: destination.display().to_string(),
                content,
                runtime_slug: defaults.slug.to_string(),
                runtime_display: defaults.display.to_string(),
                port: defaults.primary_port,
                name: choices.name.clone(),
                namespace: choices.namespace.clone(),
                needs: choices.needs.clone(),
                gitignore,
            },
            payload: LocalScaffoldPayload {
                project: project.to_path_buf(),
                root,
                runtime: choices.runtime,
            },
        }),
    })
}

/// One `.gitignore` inspection — the state fact the plan preview and
/// the write-time decision SHARE, so the review and the execute can
/// never disagree about WHAT they saw. An inspection failure is its
/// own fact, never folded into `Absent` (a missing binary of a
/// reason would otherwise read as "no file").
enum GitignoreNow {
    /// A regular file lacking the line; `suffix` is EXACTLY what an
    /// append must add — a leading newline when the file does not
    /// end with one, then the line. Nothing else is ever written.
    Append { suffix: String },
    /// The line is already there.
    Keep,
    /// No `.gitignore` at all.
    Absent,
    /// A symlink — never followed, never opened.
    SkipSymlink,
    /// Present but not inspectable (a read error, or not a regular
    /// file) — distinct from absent, never guessed into an effect.
    Uninspectable { detail: String },
}

fn inspect_gitignore(project: &Path) -> GitignoreNow {
    let path = project.join(".gitignore");
    let md = match std::fs::symlink_metadata(&path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return GitignoreNow::Absent,
        Err(e) => {
            return GitignoreNow::Uninspectable {
                detail: format!("{} could not be examined: {e}", path.display()),
            }
        }
        Ok(md) => md,
    };
    // Lstat first: a symlink is never followed — a read (and worse,
    // an append) through it would land on whatever target it names,
    // possibly outside the chosen directory.
    if md.file_type().is_symlink() {
        return GitignoreNow::SkipSymlink;
    }
    if !md.is_file() {
        return GitignoreNow::Uninspectable {
            detail: format!("{} is not a regular file", path.display()),
        };
    }
    let content = match std::fs::read_to_string(&path) {
        Err(e) => {
            return GitignoreNow::Uninspectable {
                detail: format!("{} could not be read: {e}", path.display()),
            }
        }
        Ok(c) => c,
    };
    if content.lines().any(|l| l.trim() == GITIGNORE_LOCAL_LINE) {
        return GitignoreNow::Keep;
    }
    let lead = if content.ends_with('\n') { "" } else { "\n" };
    GitignoreNow::Append {
        suffix: format!("{lead}{GITIGNORE_LOCAL_LINE}\n"),
    }
}

/// The one-word summary of a state, shared by the review side and
/// the execute side of [`GitignoreDone::StateChanged`].
fn gitignore_now_label(now: &GitignoreNow) -> &'static str {
    match now {
        GitignoreNow::Append { .. } => "append",
        GitignoreNow::Keep => "keep",
        GitignoreNow::Absent => "absent",
        GitignoreNow::SkipSymlink => "skipped symlink",
        GitignoreNow::Uninspectable { .. } => "unreadable",
    }
}

fn gitignore_plan_label(reviewed: &GitignorePlan) -> &'static str {
    match reviewed {
        GitignorePlan::Append => "append",
        GitignorePlan::Keep => "keep",
        GitignorePlan::Absent => "absent",
        GitignorePlan::SkippedSymlink => "skipped symlink",
        GitignorePlan::Unreadable { .. } => "unreadable",
    }
}

/// The `.gitignore` PREVIEW for ONE project folder — read-only, the
/// same inspection the write re-runs.
fn gitignore_plan(project: &Path) -> GitignorePlan {
    match inspect_gitignore(project) {
        GitignoreNow::Append { .. } => GitignorePlan::Append,
        GitignoreNow::Keep => GitignorePlan::Keep,
        GitignoreNow::Absent => GitignorePlan::Absent,
        GitignoreNow::SkipSymlink => GitignorePlan::SkippedSymlink,
        GitignoreNow::Uninspectable { detail } => GitignorePlan::Unreadable { detail },
    }
}

/// The write-time `.gitignore` effect: the REVIEWED effect is
/// re-inspected on the disk as it is, and only a match is carried
/// out. A state that differs from the review — including a file the
/// review could not inspect suddenly being appendable — is left
/// untouched ([`GitignoreDone::StateChanged`]): no append the
/// operator never reviewed. The append itself opens the inspected
/// regular file append-only (no create, no truncate) and writes
/// ONLY the required suffix — existing content is never rewritten.
/// Symlinks and non-regular files are never opened (the lstat gate,
/// plus the opened handle's own fstat — [`std::fs::File::metadata`]
/// answers for the very inode the append would hit).
fn gitignore_write(project: &Path, reviewed: &GitignorePlan) -> GitignoreDone {
    let now = inspect_gitignore(project);
    match (reviewed, &now) {
        (GitignorePlan::Append, GitignoreNow::Append { suffix }) => {
            append_gitignore_suffix(&project.join(".gitignore"), suffix)
        }
        (GitignorePlan::Keep, GitignoreNow::Keep) => GitignoreDone::Keep,
        (GitignorePlan::Absent, GitignoreNow::Absent) => GitignoreDone::Absent,
        (GitignorePlan::SkippedSymlink, GitignoreNow::SkipSymlink) => {
            GitignoreDone::SkippedSymlink
        }
        (GitignorePlan::Unreadable { .. }, GitignoreNow::Uninspectable { detail }) => {
            GitignoreDone::Failed {
                detail: detail.clone(),
            }
        }
        (reviewed_effect, now_seen) => GitignoreDone::StateChanged {
            planned: gitignore_plan_label(reviewed_effect).to_string(),
            current: gitignore_now_label(now_seen).to_string(),
        },
    }
}

/// Append ONLY `suffix` to the regular file at `path` — append-mode
/// open (no create: a file that vanished since the inspection is a
/// reported failure, never a re-creation), an fstat re-check of the
/// opened handle, then the suffix bytes. No existing byte is read
/// back, rewritten or truncated.
fn append_gitignore_suffix(path: &Path, suffix: &str) -> GitignoreDone {
    use std::io::Write as _;
    let mut file = match std::fs::OpenOptions::new().append(true).open(path) {
        Ok(f) => f,
        Err(e) => {
            return GitignoreDone::Failed {
                detail: format!("{} could not be opened for append: {e}", path.display()),
            }
        }
    };
    // The opened handle IS what the append hits — verify it is
    // still a regular file before any byte leaves this process.
    match file.metadata() {
        Ok(md) if md.is_file() => {}
        Ok(_) => {
            return GitignoreDone::Failed {
                detail: format!("{} is not a regular file", path.display()),
            }
        }
        Err(e) => {
            return GitignoreDone::Failed {
                detail: format!(
                    "{} could not be verified before append: {e}",
                    path.display()
                ),
            }
        }
    }
    match file
        .write_all(suffix.as_bytes())
        .and_then(|()| file.flush())
    {
        Ok(()) => GitignoreDone::Appended,
        Err(e) => GitignoreDone::Failed {
            detail: format!("{} could not be appended: {e}", path.display()),
        },
    }
}

/// Generate the planned local manifest — the caller's explicitly
/// confirmed step; this function has no prompt and no re-ask, it
/// only writes what the given plan's review showed, where the plan
/// says, under the refusals re-checked on the disk AS IT IS.
///
/// The folder is BOUND first: canonical path and, on Unix, device +
/// inode must still name the reviewed directory, else the typed
/// [`NoLocalManifest::ProjectChanged`] refusal — a moved, replaced
/// or re-pointed path is never written into.
///
/// The manifest then goes once, create-NEW (an appearing
/// destination is [`NoLocalManifest::ManifestExists`], never an
/// overwrite), is flushed and REREAD-VERIFIED against the confirmed
/// content BEFORE anything else runs; a write that cannot be
/// verified is [`LocalScaffoldGenerated::WrittenButUnverified`] —
/// the truthful partial (the file exists, the caller must say so),
/// never a silent Err. A `cue.mod` is never touched: its appearance
/// since the plan is [`NoLocalManifest::VendoredModule`], the same
/// typed refusal as at plan time. The `.gitignore` step LAST
/// re-inspects and only carries out the REVIEWED effect — a state
/// that drifted is left untouched and reported
/// ([`GitignoreDone::StateChanged`]), never an unreviewed append. A
/// cancel that landed before the call is
/// [`CoreError::Cancelled`]; once the manifest write starts the
/// effects run to completion and every ending is in the outcome.
pub fn generate(
    plan: &LocalScaffoldPlan,
    cancel: &CancellationToken,
) -> CoreResult<LocalScaffoldGenerated> {
    cancel.check()?;

    let project: &Path = plan.payload.project.as_path();
    let review = &plan.review;

    // Re-validate the identity — cheap, and generate must never
    // write under an identity its own review would have refused.
    if !is_dns_label(&review.name) {
        return Ok(LocalScaffoldGenerated::Refused {
            why: NoLocalManifest::InvalidName {
                name: review.name.clone(),
            },
        });
    }
    if !is_dns_label(&review.namespace) {
        return Ok(LocalScaffoldGenerated::Refused {
            why: NoLocalManifest::InvalidNamespace {
                namespace: review.namespace.clone(),
            },
        });
    }
    for n in &review.needs {
        if !KNOWN_NEEDS.contains(&n.as_str()) {
            return Ok(LocalScaffoldGenerated::Refused {
                why: NoLocalManifest::UnknownNeed {
                    value: n.clone(),
                    supported: KNOWN_NEEDS.iter().map(|s| s.to_string()).collect(),
                },
            });
        }
    }

    // Re-check the folder — BOUND to what the review inspected.
    // The canonical path AND (on Unix) the device + inode must
    // still be the reviewed directory: a moved, replaced or
    // re-pointed path is a changed world, refused, never written
    // into.
    let root_now = match bind_root(project)? {
        Some(root) => root,
        None => {
            return Ok(LocalScaffoldGenerated::Refused {
                why: NoLocalManifest::ProjectMissing {
                    path: project.display().to_string(),
                },
            })
        }
    };
    if root_now != plan.payload.root {
        return Ok(LocalScaffoldGenerated::Refused {
            why: NoLocalManifest::ProjectChanged {
                path: project.display().to_string(),
            },
        });
    }
    let apprafter_dir = project.join("apprafter");
    let destination = apprafter_dir.join("Application.cue");
    if link_kind(&apprafter_dir)?.is_some_and(|md| md.file_type().is_symlink()) {
        return Ok(LocalScaffoldGenerated::Refused {
            why: NoLocalManifest::Escape {
                path: apprafter_dir.display().to_string(),
            },
        });
    }
    let cue_mod = apprafter_dir.join("cue.mod");
    if cue_mod.symlink_metadata().is_ok() {
        return Ok(LocalScaffoldGenerated::Refused {
            why: NoLocalManifest::VendoredModule {
                path: cue_mod.display().to_string(),
            },
        });
    }
    if destination.symlink_metadata().is_ok() {
        return Ok(LocalScaffoldGenerated::Refused {
            why: NoLocalManifest::ManifestExists {
                path: destination.display().to_string(),
            },
        });
    }
    if apprafter_dir.exists() && !apprafter_dir.is_dir() {
        return Ok(LocalScaffoldGenerated::Refused {
            why: NoLocalManifest::ManifestParentBlocked {
                path: apprafter_dir.display().to_string(),
            },
        });
    }

    // (a) The manifest, create-new: `create_new(true)` is the
    // syscall-level backstop against an overwrite — a destination
    // that appeared between the re-check and the open is a refusal,
    // never a replacement. From the moment the open succeeds the
    // file EXISTS: every ending after that is REPORTED (the
    // truthful-partial arm), never a silent Err the caller cannot
    // explain to the operator.
    std::fs::create_dir_all(&apprafter_dir)
        .map_err(|e| io_err(format!("create {}", apprafter_dir.display()), e))?;
    let mut file = match std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&destination)
    {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            return Ok(LocalScaffoldGenerated::Refused {
                why: NoLocalManifest::ManifestExists {
                    path: destination.display().to_string(),
                },
            })
        }
        Err(e) => return Err(io_err(format!("open {}", destination.display()), e)),
    };
    let gitignore_unattempted = || GitignoreDone::Failed {
        detail: "not attempted — the manifest could not be verified".to_string(),
    };
    use std::io::Write as _;
    if let Err(e) = file.write_all(review.content.as_bytes()) {
        return Ok(LocalScaffoldGenerated::WrittenButUnverified {
            path: destination.display().to_string(),
            detail: format!("write failed: {e}"),
            gitignore: gitignore_unattempted(),
        });
    }
    if let Err(e) = file.flush() {
        return Ok(LocalScaffoldGenerated::WrittenButUnverified {
            path: destination.display().to_string(),
            detail: format!("flush failed: {e}"),
            gitignore: gitignore_unattempted(),
        });
    }

    // (b) VERIFY before anything else runs: reread what landed and
    // require it to be the confirmed content. The caller's next
    // view — the registration review — must build on the verified
    // bytes, never an arbitrary reread of a file the world may have
    // touched underneath.
    let verified = match std::fs::read_to_string(&destination) {
        Ok(c) => c,
        Err(e) => {
            return Ok(LocalScaffoldGenerated::WrittenButUnverified {
                path: destination.display().to_string(),
                detail: format!("the written file could not be reread: {e}"),
                gitignore: gitignore_unattempted(),
            })
        }
    };
    if verified != review.content {
        return Ok(LocalScaffoldGenerated::WrittenButUnverified {
            path: destination.display().to_string(),
            detail: "the file's content no longer matches the confirmed bytes".to_string(),
            gitignore: gitignore_unattempted(),
        });
    }

    // (c) The `.gitignore` effect — reviewed-only, suffix-only: the
    // state is re-inspected and only a match with the review's own
    // effect is carried out; anything else is left untouched and
    // reported.
    let gitignore = gitignore_write(project, &review.gitignore);

    Ok(LocalScaffoldGenerated::Done {
        outcome: LocalScaffoldOutcome {
            manifest_path: destination.display().to_string(),
            manifest_content: verified,
            gitignore,
        },
    })
}
