// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! WI-1130 — the STANDALONE scaffold's read-only prepare: the one
//! review a client shows before a standalone
//! `apprafter/Application.cue` scaffold on an explicitly chosen
//! folder, independent of any cluster registration (the desktop
//! twin of the CLI's `app scaffold`, built on the SAME facts this
//! module's Add path already uses — [`super::plan`]).
//!
//! What is reused, so the standalone can never drift from Add:
//! the ONE template render ([`cli_core::scaffold::render_
//! application`], byte-identical to `apprafter app scaffold` for
//! the same inputs), the SAME input choices
//! ([`super::LocalScaffoldChoices`]) and DNS-1123 / closed-needs
//! rules, the SAME project folder binding ([`super::RootBinding`]
//! — canonical path and, on Unix, device + inode), and the SAME
//! `.gitignore` review ([`super::GitignorePlan`]).
//!
//! What is standalone's OWN — a closed intent, never a force flag:
//!
//! * [`StandaloneIntent`] names the caller's choice, and nothing
//!   else can widen it. `Create` is the default posture: an
//!   existing destination refuses without a plan
//!   ([`NoStandaloneScaffold::ManifestExists`]). `Replace` is the
//!   one explicit exception — without an existing regular manifest
//!   it refuses too ([`NoStandaloneScaffold::NothingToReplace`]),
//!   so an intent can never silently become the other one. The
//!   Add path gains no flag from this: its wire types, its plan
//!   and its generate are exactly as accepted.
//! * A reviewed replacement shows the CONCRETE path, the existing
//!   file's size in bytes and the EXACT new bytes — and privately
//!   binds the reviewed file itself (path, identity — on Unix
//!   device + inode — and content) on the `#[serde(skip)]` slot,
//!   so a future execute can refuse a same-name file that was
//!   changed or swapped after the review. The binding is read
//!   through an opened handle whose fstat must match the lstat
//!   facts: the held identity always belongs to the bytes that
//!   were read, and a symlink at the destination is never
//!   followed ([`NoStandaloneScaffold::ManifestNotRegular`]).
//! * A stale vendored `apprafter/cue.mod` — the pre-2.12 schema
//!   tree the CLI's standalone scaffold removes by its own ADR
//!   0046 policy — is REVIEWED here, not refused and not touched:
//!   every affected file and directory is named by its exact
//!   relative path, in a deterministic order, and the observed
//!   tree (relative paths, kinds, identities) is held privately
//!   for the execute to re-verify. Every regular file's BYTES are
//!   bound too: a streaming SHA-256 digest taken through an opened
//!   regular-file handle whose fstat must match the walk's
//!   measured identity — so an in-place edit (same inode, same
//!   length, different bytes) cannot ride the same file past the
//!   review as if it were the reviewed bytes. The digest is held
//!   Rust-side only and never crosses the wire. If the tree
//!   cannot be measured completely — an unreadable entry, a
//!   special file, a file that cannot be opened or hashed against
//!   its measured identity, or ANY symlink (which would make the
//!   removal's reach unknowable without following it) — the
//!   prepare refuses outright
//!   ([`NoStandaloneScaffold::LegacyModuleSymlink`],
//!   [`NoStandaloneScaffold::LegacyModuleUnsupported`],
//!   [`NoStandaloneScaffold::LegacyModuleUnmeasurable`]): it
//!   never shows a review with fewer facts than it saw, and
//!   never shows zero for a tree it could not see.
//! * NOTHING is written, renamed, removed or cleaned up here —
//!   prepare only reads, and every read stays inside the selected
//!   project. The git origin is the caller's already-read choice
//!   (carried in the choices, never re-derived here): this module
//!   spawns no process of its own, so no Git remote credential or
//!   URL crosses anything.
//! * The wire carries the review only: exact destinations, exact
//!   NEW bytes, sizes, relative legacy paths. No old-file bytes,
//!   no identities, no tree snapshot — the payload is
//!   `#[serde(skip)]`, and nothing here has a `Deserialize`, so
//!   nothing outside Rust can hand a plan back.

use std::io::Read as _;
use std::path::{Path, PathBuf};

use serde::Serialize;
use sha2::{Digest, Sha256};

use cli_core::scaffold::{defaults_for, render_application, KNOWN_NEEDS, Runtime};

use crate::apps::is_dns_label;
use crate::cancel::CancellationToken;
use crate::error::CoreResult;

use super::{
    bind_root, gitignore_plan, io_err, link_kind, GitignorePlan, LocalScaffoldChoices, RootBinding,
};

/// The caller's closed intent for one standalone scaffold prepare.
/// There is no force flag and no widening knob: the intent is
/// either a fresh create or an explicitly permitted replacement
/// review, and each refuses the world the other one describes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StandaloneIntent {
    /// Create fresh — the default posture. Any file standing at
    /// the destination refuses without a plan; nothing standing
    /// there is ever replaced by this intent.
    Create,
    /// Explicitly permit REVIEWING the replacement of an existing
    /// `apprafter/Application.cue`. The review names the file and
    /// its size; the actual replacement is a later, separately
    /// confirmed execute bound to the file this prepare held.
    Replace,
}

/// Why no standalone scaffold plan exists. Every arm is a typed
/// `Ok` answer the caller words its own way; a cancellation is the
/// read's `Err`. Paths are display forms of the exact local facts,
/// and no arm ever carries old-file bytes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(tag = "why", rename_all = "snake_case")]
pub enum NoStandaloneScaffold {
    /// The selected folder does not exist or is not a directory.
    ProjectMissing {
        /// The folder as given.
        path: String,
    },
    /// `Create` intent, but a file (of any kind) already stands at
    /// the destination. Replacement needs the caller's explicit
    /// [`StandaloneIntent::Replace`]; nothing was read past this.
    ManifestExists {
        /// The exact existing destination.
        path: String,
    },
    /// `Replace` intent, but nothing stands at the destination —
    /// there is nothing to replace, and this intent never silently
    /// becomes a create.
    NothingToReplace {
        /// The destination that does not exist.
        path: String,
    },
    /// `Replace` intent, but what stands at the destination is not
    /// a regular file (a symlink, a directory, a special file): its
    /// content cannot be bound honestly, so no replacement review
    /// is offered. Whatever stands there was not touched.
    ManifestNotRegular {
        /// The destination that is not a regular file.
        path: String,
        /// What the lstat (or the opened handle's fstat) saw.
        detail: String,
    },
    /// The existing manifest could not be bound as reviewed bytes —
    /// it is not valid UTF-8, or it changed while being read. A
    /// replacement review would be a guess, so there is none.
    ManifestUnreadable {
        /// The destination that could not be bound.
        path: String,
        /// Why the bytes could not be bound.
        detail: String,
    },
    /// `apprafter/` is a symlink — never followed (its target may
    /// leave the chosen directory), the same rule as the Add path.
    Escape {
        /// The symlinked component.
        path: String,
    },
    /// `apprafter/` exists but is not a directory, so the manifest
    /// cannot be created under it — and nothing standing there is
    /// ever removed or replaced.
    ManifestParentBlocked {
        /// The blocking path.
        path: String,
    },
    /// `apprafter/cue.mod` — or an entry beneath it — is a symlink.
    /// The legacy module's removal reach cannot be known without
    /// following links, and no read here follows one: the prepare
    /// refuses rather than review a tree it did not fully see.
    LegacyModuleSymlink {
        /// The symlinked path (display form).
        path: String,
    },
    /// An entry of the legacy module tree is neither a regular file
    /// nor a directory (a socket, a fifo, a device). Its removal is
    /// not a fact this review can state, so it refuses.
    LegacyModuleUnsupported {
        /// The unsupported entry (display form).
        path: String,
        /// What the entry turned out to be.
        detail: String,
    },
    /// The legacy module tree could not be measured completely — a
    /// directory beneath it could not be listed, or an entry
    /// vanished, could not be examined, or could not be opened and
    /// hashed against its measured identity mid-walk. Refused
    /// rather than reviewed as zero or partial.
    LegacyModuleUnmeasurable {
        /// The path where the measurement stopped (display form).
        path: String,
        /// The OS's own words.
        detail: String,
    },
    /// The app name is not a DNS-1123 label — refused before
    /// anything is probed or rendered (the CLI's own rule).
    InvalidName {
        /// The name that failed.
        name: String,
    },
    /// The namespace is not a DNS-1123 label — refused before
    /// anything is probed or rendered.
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

/// The reviewed existing manifest of a replacement — the facts the
/// operator confirms: the concrete file and its size in bytes. Its
/// CONTENT never crosses the wire.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct ReplacedManifest {
    /// The exact existing destination (display form).
    pub path: String,
    /// The existing file's size in bytes, as the bound bytes
    /// measured.
    pub size_bytes: u64,
}

/// The reviewed legacy vendored module: every affected file and
/// directory beneath `apprafter/cue.mod` (the root included), by
/// exact relative path, in a deterministic order. Only paths — no
/// raw old-file contents.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct LegacyModuleCleanup {
    /// Relative `/`-separated paths (to the selected project),
    /// parents before children, sorted.
    pub paths: Vec<String>,
}

/// The serialisable review of one standalone scaffold prepare: the
/// exact destinations, the EXACT new bytes, the runtime facts, the
/// planned `.gitignore` effect, the reviewed replacement (if any)
/// and the reviewed legacy module (if any). Crosses IPC — nothing
/// here is older than the review itself except the sizes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct StandaloneScaffoldReview {
    /// The explicit folder the writes are scoped to (display form).
    pub project: String,
    /// `<project>/apprafter/` (display form) — created when absent.
    pub apprafter_dir: String,
    /// `<project>/apprafter/Application.cue` (display form) — the
    /// exact, inspectable destination.
    pub destination: String,
    /// The EXACT bytes the execute would write. The operator
    /// confirms this content, and this content is what lands.
    pub content: String,
    /// The reviewed replacement, when the intent was
    /// [`StandaloneIntent::Replace`] and a regular manifest stood
    /// at the destination. Absent on a create.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub replaces: Option<ReplacedManifest>,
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
    /// The planned `.gitignore` effect — the SAME review the Add
    /// path shows.
    pub gitignore: GitignorePlan,
    /// The reviewed legacy vendored module, when one exists beneath
    /// the selection. Absent when there is none.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub legacy_module: Option<LegacyModuleCleanup>,
}

/// The reviewed replacement, held Rust-side only: the file's exact
/// path, its size, its identity (so a swapped same-name file is
/// caught) and its CONTENT (so an edited-in-place file is caught
/// too). Never serialised — the execute re-checks these facts
/// before it would touch the file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReplacedManifestHeld {
    /// The exact destination, raw.
    pub path: PathBuf,
    /// The reviewed bytes' size.
    pub size_bytes: u64,
    /// The file's device id (Unix only; the content binding is the
    /// guard elsewhere).
    #[cfg(unix)]
    pub dev: u64,
    /// The file's inode number (Unix only).
    #[cfg(unix)]
    pub ino: u64,
    /// The reviewed OLD bytes — the execute compares them before
    /// replacing, so a same-name file changed after the review is
    /// refused, not overwritten.
    pub content: String,
}

/// One entry of the observed legacy module tree: its path relative
/// to the selected project, its kind, its identity and — for a
/// regular file — the SHA-256 of the reviewed bytes. Never
/// serialised — the execute re-measures against these facts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LegacyModuleEntryHeld {
    /// Relative `/`-separated path (to the project) — the same
    /// string the review shows.
    pub path: String,
    /// Directory or regular file (symlinks and special files
    /// refuse the whole prepare).
    pub kind: LegacyEntryKind,
    /// The entry's device id (Unix only).
    #[cfg(unix)]
    pub dev: u64,
    /// The entry's inode number (Unix only).
    #[cfg(unix)]
    pub ino: u64,
    /// A regular file's reviewed bytes, bound as a SHA-256 digest:
    /// an in-place edit (same inode, same length, different bytes)
    /// changes it where an identity check cannot see. `None` for a
    /// directory. Never serialised — content and digest stay off
    /// the wire.
    pub digest: Option<[u8; 32]>,
}

/// The observed kind of one legacy module entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LegacyEntryKind {
    /// A directory.
    Dir,
    /// A regular file.
    File,
}

/// The observed legacy module tree, held Rust-side only, in the
/// review's deterministic order. Never serialised.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LegacyModuleHeld {
    /// Every affected entry, root first.
    pub entries: Vec<LegacyModuleEntryHeld>,
}

/// The Rust-side payload a READY standalone plan carries — never
/// serialised (`#[serde(skip)]`): the folder binding, the typed
/// preset and the privately held replacement / legacy facts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StandaloneScaffoldPayload {
    /// The explicit folder, raw (the caller's spelling).
    pub project: PathBuf,
    /// The folder the prepare inspected, bound
    /// ([`RootBinding`] — the SAME binding the Add generate
    /// re-checks).
    pub root: RootBinding,
    /// The typed preset (the review carries only its slug/display).
    pub runtime: Runtime,
    /// The held replacement, when the plan reviews one.
    pub replaces: Option<ReplacedManifestHeld>,
    /// The held legacy tree, when one was measured.
    pub legacy_module: Option<LegacyModuleHeld>,
}

/// One planned standalone scaffold: the review the caller confirms
/// plus the Rust-side payload it is bound to.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct StandaloneScaffoldPlan {
    /// The serialisable review.
    pub review: StandaloneScaffoldReview,
    /// Rust-side only; never on the wire.
    #[serde(skip)]
    pub payload: StandaloneScaffoldPayload,
}

/// The standalone prepare outcome: a ready, inspectable plan — or
/// a typed refusal. Serialisation shows the review or the `why`;
/// the payload never crosses.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(
    tag = "standalone",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum StandaloneScaffoldPrepared {
    /// Every check passed; the exact effects are inspectable. No
    /// write, rename, removal or cleanup has happened.
    Ready {
        /// The plan to confirm. Boxed: beside `Refused`'s nothing,
        /// the review's exact content is clippy's `large_enum_
        /// variant`.
        plan: Box<StandaloneScaffoldPlan>,
    },
    /// Refused before any plan existed ([`NoStandaloneScaffold`]);
    /// the project was not touched.
    Refused {
        /// The typed why.
        why: NoStandaloneScaffold,
    },
}

/// What `apprafter/cue.mod` turned out to be when measured.
enum LegacyFound {
    /// Nothing stands there.
    Absent,
    /// A symlink — the root itself or an entry beneath.
    Symlink { path: String },
    /// An entry that is neither a regular file nor a directory.
    Unsupported { path: String, detail: String },
    /// The tree could not be measured completely.
    Unmeasurable { path: String, detail: String },
    /// The complete observed tree, in deterministic order.
    Held(Vec<LegacyModuleEntryHeld>),
}

/// What the existing destination turned out to be when bound.
enum ReplacementFound {
    /// Nothing stands there.
    Absent,
    /// Not a regular file — never followed, never bound.
    NotRegular { detail: String },
    /// Regular, but the bytes are not reviewable as UTF-8, or the
    /// file changed while being read.
    NotBindably { detail: String },
    /// Bound: identity and content belong to the same read.
    Held(ReplacedManifestHeld),
}

/// What hashing one measured regular file turned out to be.
enum FileDigest {
    /// The bound bytes' digest.
    Bound([u8; 32]),
    /// The file could not be opened/read/hashed against the
    /// measured identity — the tree cannot be stated as facts.
    Unmeasurable { detail: String },
}

/// Measure the legacy vendored module at `root`
/// (`<project>/apprafter/cue.mod`) — read-only, lstat-only, never
/// following a symlink, never reading outside the project, honouring
/// `cancel` between entries and between hashed chunks. Every
/// regular file's bytes are bound by a streaming SHA-256 taken
/// through an opened regular-file handle whose fstat must match the
/// walk's measured identity. The complete observed tree comes back
/// in a deterministic order (sorted by relative path, parents
/// before children); anything short of complete measurement is its
/// own arm — never an empty tree presented as a fact.
fn measure_legacy_module(
    root: &Path,
    project: &Path,
    cancel: &CancellationToken,
) -> CoreResult<LegacyFound> {
    let root_md = match std::fs::symlink_metadata(root) {
        Ok(md) => md,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(LegacyFound::Absent),
        Err(e) => {
            return Ok(LegacyFound::Unmeasurable {
                path: root.display().to_string(),
                detail: e.to_string(),
            })
        }
    };
    if root_md.file_type().is_symlink() {
        return Ok(LegacyFound::Symlink {
            path: root.display().to_string(),
        });
    }
    if !root_md.is_dir() {
        return Ok(LegacyFound::Unsupported {
            path: root.display().to_string(),
            detail: "the vendored module is a directory tree; this is not a directory".to_string(),
        });
    }

    let mut entries: Vec<LegacyModuleEntryHeld> = Vec::new();
    entries.push(held_entry(root, project, LegacyEntryKind::Dir, &root_md, None));
    let mut stack: Vec<PathBuf> = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        cancel.check()?;
        let read = match std::fs::read_dir(&dir) {
            Ok(r) => r,
            Err(e) => {
                return Ok(LegacyFound::Unmeasurable {
                    path: dir.display().to_string(),
                    detail: e.to_string(),
                })
            }
        };
        for entry in read {
            let entry = match entry {
                Ok(e) => e,
                Err(e) => {
                    return Ok(LegacyFound::Unmeasurable {
                        path: dir.display().to_string(),
                        detail: e.to_string(),
                    })
                }
            };
            let path = entry.path();
            let md = match std::fs::symlink_metadata(&path) {
                Ok(md) => md,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    return Ok(LegacyFound::Unmeasurable {
                        path: path.display().to_string(),
                        detail: format!("vanished while being measured: {e}"),
                    })
                }
                Err(e) => {
                    return Ok(LegacyFound::Unmeasurable {
                        path: path.display().to_string(),
                        detail: e.to_string(),
                    })
                }
            };
            let ft = md.file_type();
            if ft.is_symlink() {
                return Ok(LegacyFound::Symlink {
                    path: path.display().to_string(),
                });
            }
            if ft.is_dir() {
                entries.push(held_entry(&path, project, LegacyEntryKind::Dir, &md, None));
                stack.push(path);
            } else if ft.is_file() {
                let digest = match hash_regular_file(&path, &md, cancel)? {
                    FileDigest::Bound(digest) => digest,
                    FileDigest::Unmeasurable { detail } => {
                        return Ok(LegacyFound::Unmeasurable {
                            path: path.display().to_string(),
                            detail,
                        })
                    }
                };
                entries.push(held_entry(
                    &path,
                    project,
                    LegacyEntryKind::File,
                    &md,
                    Some(digest),
                ));
            } else {
                return Ok(LegacyFound::Unsupported {
                    path: path.display().to_string(),
                    detail: "neither a regular file nor a directory".to_string(),
                });
            }
        }
    }
    entries.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(LegacyFound::Held(entries))
}

/// One held entry from an lstat answer: the path relative to the
/// project (the walk never leaves it), the kind, the identity and,
/// for a regular file, the bound bytes' digest.
fn held_entry(
    path: &Path,
    project: &Path,
    kind: LegacyEntryKind,
    md: &std::fs::Metadata,
    digest: Option<[u8; 32]>,
) -> LegacyModuleEntryHeld {
    let rel = relative_display(path, project);
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        LegacyModuleEntryHeld {
            path: rel,
            kind,
            dev: md.dev(),
            ino: md.ino(),
            digest,
        }
    }
    #[cfg(not(unix))]
    {
        let _ = md;
        LegacyModuleEntryHeld {
            path: rel,
            kind,
            digest,
        }
    }
}

/// Bind one measured regular file's bytes: the file is OPENED as a
/// regular file — on Unix with `O_NONBLOCK`, so a raced fifo or
/// socket cannot park the read — whose own fstat must MATCH the
/// walk's measured identity, and the bytes are hashed with a
/// streaming SHA-256 that honours `cancel` between chunks. A file
/// that cannot be opened (unreadable), that is no longer a regular
/// file, that was replaced under the same name, or that changed
/// while being read is not bound and not guessed: the caller gets
/// [`FileDigest::Unmeasurable`] and the prepare refuses rather
/// than review bytes it did not see.
fn hash_regular_file(
    path: &Path,
    measured: &std::fs::Metadata,
    cancel: &CancellationToken,
) -> CoreResult<FileDigest> {
    let opened = {
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            std::fs::OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_NONBLOCK)
                .open(path)
        }
        #[cfg(not(unix))]
        std::fs::File::open(path)
    };
    let file = match opened {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Ok(FileDigest::Unmeasurable {
                detail: format!("vanished while its bytes were being bound: {e}"),
            })
        }
        Err(e) => {
            return Ok(FileDigest::Unmeasurable {
                detail: format!("could not be opened for hashing: {e}"),
            })
        }
    };
    let md = match file.metadata() {
        Ok(md) => md,
        Err(e) => {
            return Ok(FileDigest::Unmeasurable {
                detail: format!("could not be verified before hashing: {e}"),
            })
        }
    };
    if !md.is_file() {
        return Ok(FileDigest::Unmeasurable {
            detail: "changed to a non-regular file while being measured".to_string(),
        });
    }
    let same_file = md.len() == measured.len();
    #[cfg(unix)]
    let same_file = {
        use std::os::unix::fs::MetadataExt;
        same_file && md.dev() == measured.dev() && md.ino() == measured.ino()
    };
    if !same_file {
        return Ok(FileDigest::Unmeasurable {
            detail: "was replaced while its bytes were being bound".to_string(),
        });
    }

    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    let mut read_len: u64 = 0;
    loop {
        cancel.check()?;
        let n = match (&file).read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) => {
                return Ok(FileDigest::Unmeasurable {
                    detail: format!("could not be read while its bytes were being bound: {e}"),
                })
            }
        };
        hasher.update(&buf[..n]);
        read_len += n as u64;
    }
    if read_len != md.len() {
        return Ok(FileDigest::Unmeasurable {
            detail: "changed while its bytes were being bound".to_string(),
        });
    }
    Ok(FileDigest::Bound(hasher.finalize().into()))
}

/// The `/`-separated path relative to the project root, for the
/// review and the held tree alike. The walk never leaves the
/// project, so the prefix always strips.
fn relative_display(path: &Path, project: &Path) -> String {
    let rel = path
        .strip_prefix(project)
        .expect("the legacy walk never leaves the project");
    rel.components()
        .map(|c| c.as_os_str().to_string_lossy())
        .collect::<Vec<_>>()
        .join("/")
}

/// Bind the existing destination as a reviewed replacement. The
/// lstat gate refuses a symlink (never followed) and any
/// non-regular file BEFORE anything is opened; the opened handle's
/// own fstat must then agree with the lstat facts, so the held
/// identity and the held bytes always belong to the same read, and
/// a same-name swap mid-bind is refused, not silently bound.
fn bind_replacement(destination: &Path) -> CoreResult<ReplacementFound> {
    let lstat = match std::fs::symlink_metadata(destination) {
        Ok(md) => md,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(ReplacementFound::Absent),
        Err(e) => return Err(io_err(format!("read {}", destination.display()), e)),
    };
    if lstat.file_type().is_symlink() {
        return Ok(ReplacementFound::NotRegular {
            detail: format!("{} is a symbolic link", destination.display()),
        });
    }
    if !lstat.is_file() {
        return Ok(ReplacementFound::NotRegular {
            detail: format!("{} is not a regular file", destination.display()),
        });
    }

    let file = match std::fs::File::open(destination) {
        Ok(f) => f,
        // The destination vanished between the lstat and the open:
        // the honest current fact is that there is nothing to
        // replace.
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(ReplacementFound::Absent),
        Err(e) => return Err(io_err(format!("read {}", destination.display()), e)),
    };
    let md = match file.metadata() {
        Ok(md) => md,
        Err(e) => return Err(io_err(format!("read {}", destination.display()), e)),
    };
    if !md.is_file() {
        return Ok(ReplacementFound::NotRegular {
            detail: format!(
                "{} changed to a non-regular file while being read",
                destination.display()
            ),
        });
    }
    let same_file = md.len() == lstat.len();
    #[cfg(unix)]
    let same_file = {
        use std::os::unix::fs::MetadataExt;
        same_file && md.dev() == lstat.dev() && md.ino() == lstat.ino()
    };
    if !same_file {
        return Ok(ReplacementFound::NotBindably {
            detail: format!(
                "{} was replaced by a different file while being read",
                destination.display()
            ),
        });
    }

    let mut content = String::new();
    match (&file).read_to_string(&mut content) {
        Ok(_) => {}
        Err(e) if e.kind() == std::io::ErrorKind::InvalidData => {
            return Ok(ReplacementFound::NotBindably {
                detail: format!("{} is not valid UTF-8", destination.display()),
            })
        }
        Err(e) => return Err(io_err(format!("read {}", destination.display()), e)),
    }

    Ok(ReplacementFound::Held(ReplacedManifestHeld {
        path: destination.to_path_buf(),
        size_bytes: content.len() as u64,
        #[cfg(unix)]
        dev: {
            use std::os::unix::fs::MetadataExt;
            md.dev()
        },
        #[cfg(unix)]
        ino: {
            use std::os::unix::fs::MetadataExt;
            md.ino()
        },
        content,
    }))
}

/// Prepare the STANDALONE scaffold for ONE explicit project folder
/// — read-only. The caller's already-chosen choices are judged by
/// the SAME identity rules the Add plan applies
/// ([`is_dns_label`], [`KNOWN_NEEDS`]) before any path is probed;
/// the folder is bound the SAME way ([`bind_root`]); the
/// destination, the stale vendored module and the `.gitignore` are
/// read; the content is rendered by the ONE shared engine. The
/// intent decides what an existing destination means: `Create`
/// refuses it without a plan, `Replace` reviews it explicitly.
/// Nothing is written, renamed, removed or cleaned up; a cancel
/// before or during the read — including between the legacy walk's
/// entries and between its hashed chunks — is [`crate::error::
/// CoreError::Cancelled`]; every refusal is typed.
pub fn prepare_standalone(
    project: &Path,
    intent: StandaloneIntent,
    choices: &LocalScaffoldChoices,
    cancel: &CancellationToken,
) -> CoreResult<StandaloneScaffoldPrepared> {
    cancel.check()?;

    // (1) The identity, before any path is probed and before
    // anything renders — the CLI's own rules, shared with Add.
    if !is_dns_label(&choices.name) {
        return Ok(StandaloneScaffoldPrepared::Refused {
            why: NoStandaloneScaffold::InvalidName {
                name: choices.name.clone(),
            },
        });
    }
    if !is_dns_label(&choices.namespace) {
        return Ok(StandaloneScaffoldPrepared::Refused {
            why: NoStandaloneScaffold::InvalidNamespace {
                namespace: choices.namespace.clone(),
            },
        });
    }
    for n in &choices.needs {
        if !KNOWN_NEEDS.contains(&n.as_str()) {
            return Ok(StandaloneScaffoldPrepared::Refused {
                why: NoStandaloneScaffold::UnknownNeed {
                    value: n.clone(),
                    supported: KNOWN_NEEDS.iter().map(|s| s.to_string()).collect(),
                },
            });
        }
    }

    // (2) The folder itself, bound the same way the Add plan binds
    // it — canonical path and, on Unix, device + inode.
    if !project.is_dir() {
        return Ok(StandaloneScaffoldPrepared::Refused {
            why: NoStandaloneScaffold::ProjectMissing {
                path: project.display().to_string(),
            },
        });
    }
    let root = match bind_root(project)? {
        Some(root) => root,
        None => {
            return Ok(StandaloneScaffoldPrepared::Refused {
                why: NoStandaloneScaffold::ProjectMissing {
                    path: project.display().to_string(),
                },
            })
        }
    };

    let apprafter_dir = project.join("apprafter");
    let destination = apprafter_dir.join("Application.cue");

    // (3) Escape before anything else beneath `apprafter/`: a
    // symlinked component is never followed, and a non-directory
    // `apprafter/` is never replaced by this path.
    if link_kind(&apprafter_dir)?.is_some_and(|md| md.file_type().is_symlink()) {
        return Ok(StandaloneScaffoldPrepared::Refused {
            why: NoStandaloneScaffold::Escape {
                path: apprafter_dir.display().to_string(),
            },
        });
    }
    if apprafter_dir.exists() && !apprafter_dir.is_dir() {
        return Ok(StandaloneScaffoldPrepared::Refused {
            why: NoStandaloneScaffold::ManifestParentBlocked {
                path: apprafter_dir.display().to_string(),
            },
        });
    }

    // (4) The destination, as the intent names it. `Create` needs
    // nothing to stand there; `Replace` needs a regular manifest
    // whose bytes it can bind honestly.
    let replacement = match intent {
        StandaloneIntent::Create => {
            let exists = match destination.symlink_metadata() {
                Ok(_) => true,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => false,
                Err(e) => return Err(io_err(format!("read {}", destination.display()), e)),
            };
            if exists {
                return Ok(StandaloneScaffoldPrepared::Refused {
                    why: NoStandaloneScaffold::ManifestExists {
                        path: destination.display().to_string(),
                    },
                });
            }
            None
        }
        StandaloneIntent::Replace => match bind_replacement(&destination)? {
            ReplacementFound::Absent => {
                return Ok(StandaloneScaffoldPrepared::Refused {
                    why: NoStandaloneScaffold::NothingToReplace {
                        path: destination.display().to_string(),
                    },
                })
            }
            ReplacementFound::NotRegular { detail } => {
                return Ok(StandaloneScaffoldPrepared::Refused {
                    why: NoStandaloneScaffold::ManifestNotRegular {
                        path: destination.display().to_string(),
                        detail,
                    },
                })
            }
            ReplacementFound::NotBindably { detail } => {
                return Ok(StandaloneScaffoldPrepared::Refused {
                    why: NoStandaloneScaffold::ManifestUnreadable {
                        path: destination.display().to_string(),
                        detail,
                    },
                })
            }
            ReplacementFound::Held(held) => Some(held),
        },
    };

    // (5) The stale vendored module beneath the selection — every
    // affected path named, the observed tree held, and any shortfall
    // a refusal rather than a smaller review.
    let legacy = match measure_legacy_module(&apprafter_dir.join("cue.mod"), project, cancel)? {
        LegacyFound::Absent => None,
        LegacyFound::Held(entries) => {
            let paths = entries.iter().map(|e| e.path.clone()).collect();
            Some((LegacyModuleCleanup { paths }, LegacyModuleHeld { entries }))
        }
        LegacyFound::Symlink { path } => {
            return Ok(StandaloneScaffoldPrepared::Refused {
                why: NoStandaloneScaffold::LegacyModuleSymlink { path },
            })
        }
        LegacyFound::Unsupported { path, detail } => {
            return Ok(StandaloneScaffoldPrepared::Refused {
                why: NoStandaloneScaffold::LegacyModuleUnsupported { path, detail },
            })
        }
        LegacyFound::Unmeasurable { path, detail } => {
            return Ok(StandaloneScaffoldPrepared::Refused {
                why: NoStandaloneScaffold::LegacyModuleUnmeasurable { path, detail },
            })
        }
    };

    // (6) The `.gitignore` PREVIEW — the same inspection the Add
    // plan shows and the write re-runs.
    let gitignore = gitignore_plan(project);

    // (7) The render — the CLI's ONE copy, byte-identical to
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
            return Ok(StandaloneScaffoldPrepared::Refused {
                why: NoStandaloneScaffold::Render {
                    detail: e.to_string(),
                },
            })
        }
    };

    // (8) A cancel that landed while the read ran gets no ready
    // plan.
    cancel.check()?;

    let defaults = defaults_for(choices.runtime);
    let (legacy_review, legacy_held) = match legacy {
        Some((review, held)) => (Some(review), Some(held)),
        None => (None, None),
    };
    Ok(StandaloneScaffoldPrepared::Ready {
        plan: Box::new(StandaloneScaffoldPlan {
            review: StandaloneScaffoldReview {
                project: project.display().to_string(),
                apprafter_dir: apprafter_dir.display().to_string(),
                destination: destination.display().to_string(),
                content,
                replaces: replacement.as_ref().map(|held| ReplacedManifest {
                    path: destination.display().to_string(),
                    size_bytes: held.size_bytes,
                }),
                runtime_slug: defaults.slug.to_string(),
                runtime_display: defaults.display.to_string(),
                port: defaults.primary_port,
                name: choices.name.clone(),
                namespace: choices.namespace.clone(),
                needs: choices.needs.clone(),
                gitignore,
                legacy_module: legacy_review,
            },
            payload: StandaloneScaffoldPayload {
                project: project.to_path_buf(),
                root,
                runtime: choices.runtime,
                replaces: replacement,
                legacy_module: legacy_held,
            },
        }),
    })
}
