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
    bind_root, gitignore_plan, gitignore_write, io_err, link_kind, GitignoreDone, GitignorePlan,
    LocalScaffoldChoices, RootBinding,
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
    /// The folder at `path` is no longer the reviewed project — it
    /// moved, was replaced by a different directory under the same
    /// name, or the path now resolves elsewhere. The generate is
    /// bound to the folder the review inspected (canonical path
    /// and, on Unix, device + inode); a changed world is refused,
    /// never written into.
    ProjectChanged {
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
    /// `Replace`, but what stands at the destination is no longer
    /// the reviewed file — its identity (a same-name swap) or its
    /// bytes (an edit, including a same-length one) changed after
    /// the review. Whatever stands there now is preserved exactly
    /// as the execute found it; a replacement the operator never
    /// reviewed never happens.
    ReplacementChanged {
        /// The destination that no longer matches the review.
        path: String,
        /// What the re-check saw instead of the reviewed bytes.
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
    /// The legacy module tree is no longer the reviewed tree — an
    /// entry appeared, vanished, was replaced or edited (identity
    /// or digest), or was reviewed as absent and now stands there.
    /// Nothing was written and no entry was removed: only the
    /// reviewed set may ever be touched, and this is not it.
    LegacyModuleChanged {
        /// The entry (or the module root) where the tree stopped
        /// matching the review.
        path: String,
        /// How the tree now differs from the review.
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
    #[cfg_attr(feature = "ts", ts(optional))]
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
    #[cfg_attr(feature = "ts", ts(optional))]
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

/// The confirmed standalone generate's receipt for the manifest —
/// the verified fact the caller reports. `content` is always the
/// reread that EQUALS the confirmed bytes (the Add path's verify
/// rule), never an arbitrary read of a file the world may have
/// touched underneath.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "manifest",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum ManifestDone {
    /// The reviewed Create: the manifest was created NEW (an
    /// appearing destination is a refusal, never an overwrite) and
    /// its bytes were reread and verified.
    Created {
        /// The destination written (display form).
        path: String,
        /// The verified bytes — the reread that equals the
        /// confirmed content.
        content: String,
    },
    /// The reviewed Replace: the old file stood untouched until the
    /// replacement bytes were fully prepared and verified in a
    /// scratch file beside it, then ONE rename swapped the
    /// directory entry. The old inode's data was never written
    /// through, so other hard links to the old manifest keep their
    /// bytes; the new content is a fresh inode.
    Replaced {
        /// The destination written (display form).
        path: String,
        /// The verified bytes — the reread that equals the
        /// confirmed content.
        content: String,
    },
}

/// The confirmed standalone generate's receipt for the legacy
/// module — every reviewed entry's fate, including a partial stop
/// that names what remains untouched.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "cleanup",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum LegacyCleanupDone {
    /// No legacy module was reviewed and none stood; nothing to
    /// clean.
    Absent,
    /// EVERY reviewed entry was removed, deepest first (children
    /// before parents, in removal order). Directories go through
    /// empty-`remove_dir` only — never a blanket recursive removal
    /// of the current tree — so an entry the review never saw
    /// cannot be swept away inside a reviewed directory.
    Removed {
        /// The relative paths removed, in removal order.
        removed: Vec<String>,
    },
    /// The cleanup stopped at the first entry that no longer
    /// matched the review or could not be removed: everything
    /// BEFORE it (in removal order) is gone, everything from it on
    /// — including any entry that changed after the review — stands
    /// untouched. A truthful partial, never folded into a full
    /// removal or a silent nothing.
    Partial {
        /// The relative paths removed so far, in removal order.
        removed: Vec<String>,
        /// The reviewed entries NOT removed, in review order —
        /// preserved exactly as this call last saw them.
        remained: Vec<String>,
        /// Why the cleanup stopped.
        detail: String,
    },
    /// The cleanup never ran — the manifest could not be verified,
    /// so no reviewed effect after it was carried out.
    NotAttempted {
        /// Why the cleanup did not run.
        detail: String,
    },
}

/// One successful, VERIFIED standalone generate: the manifest's
/// verified fact, the legacy cleanup's exact outcome (full, partial
/// or absent) and the `.gitignore` effect as it ended up — the same
/// reviewed-only step the Add generate runs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct StandaloneScaffoldOutcome {
    /// What happened to the manifest (created or replaced,
    /// verified).
    pub manifest: ManifestDone,
    /// What happened to the reviewed legacy module.
    pub cleanup: LegacyCleanupDone,
    /// What actually happened to `.gitignore` — the same typed
    /// effect the Add generate reports.
    pub gitignore: GitignoreDone,
}

/// The standalone generate outcome: done and verified (every effect
/// in the receipt), a TRUTHFUL PARTIAL (the manifest exists but
/// could not be verified — the cleanup and gitignore never ran),
/// or a typed refusal when a re-checked fact no longer holds — the
/// project was left as the refusal found it. A cancel before the
/// first effect is [`CoreError::Cancelled`] with zero writes; once
/// the manifest write begins the effects run to completion and
/// every ending is in the receipt — a cancel that lands after a
/// write never becomes a blanket "nothing changed".
#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "generate",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum StandaloneScaffoldGenerated {
    /// Written and verified; the cleanup and the gitignore are
    /// reported as they ended up.
    Done {
        /// The per-effect results.
        outcome: StandaloneScaffoldOutcome,
    },
    /// TRUTHFUL PARTIAL: the manifest WAS written at `path` (a
    /// Create's create-new, or a Replace whose rename already
    /// swapped the entry) but its content could not be verified as
    /// the confirmed bytes. The file is left exactly as this call
    /// last saw it; nothing is deleted; the cleanup and the
    /// gitignore never ran. The caller must report it.
    WrittenButUnverified {
        /// The destination that now exists.
        path: String,
        /// Why the content could not be verified.
        detail: String,
        /// The legacy cleanup (not attempted).
        cleanup: LegacyCleanupDone,
        /// The gitignore effect (not attempted).
        gitignore: GitignoreDone,
    },
    /// A re-checked fact changed or was missed — nothing was
    /// written, nothing was removed ([`NoStandaloneScaffold`]).
    Refused {
        /// The typed why.
        why: NoStandaloneScaffold,
    },
}

/// Whether a re-bound destination is STILL the reviewed
/// replacement: the same bytes and — on Unix — the same identity.
/// A same-name file swapped in after the review, or the reviewed
/// file edited in place (including a same-length rewrite), is not
/// the reviewed file.
fn replacement_still_held(held: &ReplacedManifestHeld, now: &ReplacedManifestHeld) -> bool {
    let same = held.size_bytes == now.size_bytes && held.content == now.content;
    #[cfg(unix)]
    let same = same && held.dev == now.dev && held.ino == now.ino;
    same
}

/// Compare the re-measured legacy tree against the reviewed one —
/// exact relative paths, kinds, identities and file digests. `None`
/// when it is the same tree; `Some((path, detail))` naming the
/// first difference (in review order) otherwise.
fn legacy_tree_difference(
    reviewed: &[LegacyModuleEntryHeld],
    now: &[LegacyModuleEntryHeld],
) -> Option<(String, String)> {
    for a in reviewed {
        match now.iter().find(|b| b.path == a.path) {
            None => {
                return Some((
                    a.path.clone(),
                    "the reviewed entry is gone".to_string(),
                ))
            }
            Some(b) if b != a => {
                return Some((
                    a.path.clone(),
                    "the reviewed entry changed after the review".to_string(),
                ))
            }
            Some(_) => {}
        }
    }
    for b in now {
        if !reviewed.iter().any(|a| a.path == b.path) {
            return Some((
                b.path.clone(),
                "an entry the review never saw".to_string(),
            ));
        }
    }
    None
}

/// Re-check one reviewed legacy entry on the disk AS IT IS, right
/// before its removal: it must still exist, be the reviewed kind,
/// — on Unix — be the reviewed identity, and — for a regular file —
/// still hash to its reviewed SHA-256. The identity alone cannot
/// see an in-place save (same inode, same length, different bytes)
/// that landed after the preflight — e.g. while the manifest was
/// being written — so the reviewed BYTES are re-hashed through the
/// actual file: a changed file stops the cleanup and keeps the
/// edit. A symlink is never followed and never removed in place of
/// the reviewed entry. (The hashing runs on a fresh never-tripped
/// token: once the manifest write has begun the effects run to
/// completion, so a cancel can never abort here into an unreported
/// half-state.)
fn entry_stands_as_reviewed(
    project: &Path,
    entry: &LegacyModuleEntryHeld,
) -> Result<PathBuf, String> {
    let path = project.join(&entry.path);
    let md = match std::fs::symlink_metadata(&path) {
        Ok(md) => md,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Err(format!(
                "{} vanished before it could be removed: {e}",
                path.display()
            ))
        }
        Err(e) => {
            return Err(format!(
                "{} could not be examined before its removal: {e}",
                path.display()
            ))
        }
    };
    if md.file_type().is_symlink() {
        return Err(format!(
            "{} is no longer the reviewed entry: it is now a symbolic link",
            path.display()
        ));
    }
    let kind_matches = match entry.kind {
        LegacyEntryKind::Dir => md.is_dir(),
        LegacyEntryKind::File => md.is_file(),
    };
    if !kind_matches {
        return Err(format!(
            "{} is no longer the reviewed entry: its kind changed",
            path.display()
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if md.dev() != entry.dev || md.ino() != entry.ino {
            return Err(format!(
                "{} is no longer the reviewed entry: a different entry stands there",
                path.display()
            ));
        }
    }
    // The reviewed bytes, re-hashed through the actual file right
    // before its removal — the check an identity cannot make.
    if let Some(expected) = entry.digest {
        let hashed = match hash_regular_file(&path, &md, &CancellationToken::new()) {
            Ok(FileDigest::Bound(digest)) => digest,
            Ok(FileDigest::Unmeasurable { detail }) => {
                return Err(format!(
                    "{} could not be re-hashed before its removal: {detail}",
                    path.display()
                ));
            }
            // Unreachable with a never-tripped token; kept defensive.
            Err(_) => {
                return Err(format!(
                    "{} could not be re-hashed before its removal",
                    path.display()
                ));
            }
        };
        if hashed != expected {
            return Err(format!(
                "{} no longer holds the reviewed bytes (changed after the review) — the edit is preserved",
                path.display()
            ));
        }
    }
    Ok(path)
}

/// Remove exactly the reviewed legacy entries — deepest first
/// (children before parents, the review order reversed), each
/// re-checked as the reviewed entry (kind, identity and — for a
/// regular file — its reviewed SHA-256 bytes) right before its
/// removal. Directories go through EMPTY-`remove_dir` only: a
/// reviewed directory an unreviewed entry appeared inside cannot be
/// swept, and the current tree is never blanket-removed. The first
/// entry that no longer matches the review — or that cannot be
/// removed — stops the cleanup; everything from it on stands
/// untouched, and the receipt is the truthful partial.
fn cleanup_reviewed_legacy(project: &Path, held: &LegacyModuleHeld) -> LegacyCleanupDone {
    let mut removed: Vec<String> = Vec::new();
    let mut stopped: Option<String> = None;
    for entry in held.entries.iter().rev() {
        let path = match entry_stands_as_reviewed(project, entry) {
            Ok(p) => p,
            Err(detail) => {
                stopped = Some(detail);
                break;
            }
        };
        let attempt = match entry.kind {
            LegacyEntryKind::Dir => std::fs::remove_dir(&path),
            LegacyEntryKind::File => std::fs::remove_file(&path),
        };
        if let Err(e) = attempt {
            stopped = Some(format!("{} could not be removed: {e}", path.display()));
            break;
        }
        removed.push(entry.path.clone());
    }
    if let Some(detail) = stopped {
        // Removal ran strictly in reverse review order, so the
        // entries that remain are exactly the review order's prefix.
        let remained_count = held.entries.len() - removed.len();
        let remained = held.entries[..remained_count]
            .iter()
            .map(|e| e.path.clone())
            .collect();
        LegacyCleanupDone::Partial {
            removed,
            remained,
            detail,
        }
    } else {
        LegacyCleanupDone::Removed { removed }
    }
}

/// The manifest→cleanup BOUNDARY recheck: the reviewed tree is
/// re-measured WHOLE right after the manifest effect, so a change
/// already present there — an entry added during the write, an
/// in-place save, a vanished entry, a tree that turned unreadable —
/// is discovered BEFORE any child is removed, instead of surfacing
/// only as the removal trips over it. `None` when the tree still is
/// the reviewed tree; `Some(detail)` names the difference for the
/// receipt's `NotAttempted` cleanup. This NARROWS the race window;
/// it is a recheck, NOT a cross-file transaction — a change landing
/// after it is still caught per-entry
/// ([`entry_stands_as_reviewed`]), and every ending is in the
/// receipt. Like the removal it guards, it runs on a fresh
/// never-tripped token: a cancel after a write can never abort this
/// into an unreported half-state.
fn legacy_boundary_mismatch(
    project: &Path,
    held: &LegacyModuleHeld,
    cue_mod: &Path,
) -> Option<String> {
    let measured =
        match measure_legacy_module(cue_mod, project, &CancellationToken::new()) {
            Ok(measured) => measured,
            // Unreachable with a never-tripped token; kept defensive.
            Err(_) => {
                return Some(
                    "the reviewed legacy tree could not be re-measured after the manifest was written — nothing was removed"
                        .to_string(),
                );
            }
        };
    match measured {
        LegacyFound::Held(entries) => {
            legacy_tree_difference(&held.entries, &entries).map(|(path, why)| {
                format!(
                    "the reviewed legacy tree changed after the manifest was written ({path}: {why}) — nothing was removed"
                )
            })
        }
        LegacyFound::Absent => Some(format!(
            "{} is gone after the manifest was written — nothing was removed",
            cue_mod.display()
        )),
        LegacyFound::Symlink { path } => Some(format!(
            "{path} is a symbolic link after the manifest was written — nothing was removed"
        )),
        LegacyFound::Unsupported { path, detail } => Some(format!(
            "{path} turned unsupported after the manifest was written ({detail}) — nothing was removed"
        )),
        LegacyFound::Unmeasurable { path, detail } => Some(format!(
            "{path} could not be re-measured after the manifest was written ({detail}) — nothing was removed"
        )),
    }
}

/// Generate the CONFIRMED standalone scaffold — the caller's
/// explicitly confirmed step over one plan [`prepare_standalone`]
/// returned; this function has no prompt and no re-ask, and ONLY
/// the held plan's facts are executed: no caller-supplied file
/// list, no caller-supplied bytes, no flag that widens the intent.
///
/// BEFORE any effect, every reviewed fact is re-checked on the disk
/// AS IT IS: the folder (bound — canonical path and, on Unix,
/// device + inode), the destination as the plan's closed intent
/// held it (a Create needs nothing standing there; a Replace needs
/// the reviewed file's identity AND bytes), and the COMPLETE
/// reviewed legacy tree (exact entries, identities and file
/// digests). A world that differs from the review is a typed
/// refusal — nothing is written, nothing is removed.
///
/// The effects then run in the CLI's own order: the manifest, the
/// legacy cleanup, the `.gitignore`. The manifest lands create-NEW
/// on a Create (an appearing destination is a refusal, never an
/// overwrite) and — on a Replace — through a fully prepared and
/// verified scratch file beside the destination, swapped in by ONE
/// rename: the old file stands until the replacement is ready, and
/// its data is never written through, so shared hard links keep
/// their bytes. The written bytes are reread-verified; a write that
/// cannot be verified is the truthful partial
/// [`StandaloneScaffoldGenerated::WrittenButUnverified`] — the
/// cleanup and the gitignore never ran. The cleanup re-checks the
/// reviewed set WHOLE at the manifest→cleanup boundary (so a tree
/// that already changed during the write is caught before any child
/// is removed), then removes ONLY the enumerated reviewed entries,
/// deepest first, each re-checked — identity and reviewed bytes —
/// right before its removal; the first mismatch or failed removal
/// stops it, every unreviewed entry is preserved, and the receipt
/// says exactly what was removed and what remains
/// ([`LegacyCleanupDone::Partial`]). The boundary recheck narrows
/// the race window; the effects are individually verified, not one
/// cross-file transaction. The `.gitignore` step is the Add path's
/// own reviewed-only append ([`super::gitignore_write`]).
///
/// A cancel that landed before the first effect is
/// [`CoreError::Cancelled`] with zero writes; once the manifest
/// write begins the effects run to completion and every ending is
/// in the receipt — a cancellation after a write never becomes a
/// blanket "nothing changed".
pub fn generate_standalone(
    plan: &StandaloneScaffoldPlan,
    cancel: &CancellationToken,
) -> CoreResult<StandaloneScaffoldGenerated> {
    cancel.check()?;

    let project: &Path = plan.payload.project.as_path();
    let review = &plan.review;

    // (1) The identity, re-checked by the SAME rules the prepare
    // judged — generate must never write under an identity its own
    // review would have refused.
    if !is_dns_label(&review.name) {
        return Ok(StandaloneScaffoldGenerated::Refused {
            why: NoStandaloneScaffold::InvalidName {
                name: review.name.clone(),
            },
        });
    }
    if !is_dns_label(&review.namespace) {
        return Ok(StandaloneScaffoldGenerated::Refused {
            why: NoStandaloneScaffold::InvalidNamespace {
                namespace: review.namespace.clone(),
            },
        });
    }
    for n in &review.needs {
        if !KNOWN_NEEDS.contains(&n.as_str()) {
            return Ok(StandaloneScaffoldGenerated::Refused {
                why: NoStandaloneScaffold::UnknownNeed {
                    value: n.clone(),
                    supported: KNOWN_NEEDS.iter().map(|s| s.to_string()).collect(),
                },
            });
        }
    }

    // (2) The folder, BOUND to what the review inspected.
    let root_now = match bind_root(project)? {
        Some(root) => root,
        None => {
            return Ok(StandaloneScaffoldGenerated::Refused {
                why: NoStandaloneScaffold::ProjectMissing {
                    path: project.display().to_string(),
                },
            })
        }
    };
    if root_now != plan.payload.root {
        return Ok(StandaloneScaffoldGenerated::Refused {
            why: NoStandaloneScaffold::ProjectChanged {
                path: project.display().to_string(),
            },
        });
    }

    let apprafter_dir = project.join("apprafter");
    let destination = apprafter_dir.join("Application.cue");
    let cue_mod = apprafter_dir.join("cue.mod");

    // (3) Escape before anything beneath `apprafter/`: a symlinked
    // component is never followed; a non-directory `apprafter/` is
    // never replaced.
    if link_kind(&apprafter_dir)?.is_some_and(|md| md.file_type().is_symlink()) {
        return Ok(StandaloneScaffoldGenerated::Refused {
            why: NoStandaloneScaffold::Escape {
                path: apprafter_dir.display().to_string(),
            },
        });
    }
    if apprafter_dir.exists() && !apprafter_dir.is_dir() {
        return Ok(StandaloneScaffoldGenerated::Refused {
            why: NoStandaloneScaffold::ManifestParentBlocked {
                path: apprafter_dir.display().to_string(),
            },
        });
    }

    // (4) The destination, as the plan's CLOSED intent held it. A
    // Create needs nothing standing there; a Replace needs the
    // reviewed file — same identity, same bytes — still standing.
    match plan.payload.replaces.as_ref() {
        None => {
            let exists = match destination.symlink_metadata() {
                Ok(_) => true,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => false,
                Err(e) => return Err(io_err(format!("read {}", destination.display()), e)),
            };
            if exists {
                return Ok(StandaloneScaffoldGenerated::Refused {
                    why: NoStandaloneScaffold::ManifestExists {
                        path: destination.display().to_string(),
                    },
                });
            }
        }
        Some(held) => match bind_replacement(&destination)? {
            ReplacementFound::Held(now) if replacement_still_held(held, &now) => {}
            ReplacementFound::Held(_) => {
                return Ok(StandaloneScaffoldGenerated::Refused {
                    why: NoStandaloneScaffold::ReplacementChanged {
                        path: destination.display().to_string(),
                        detail:
                            "the reviewed manifest's bytes or identity changed after the review"
                                .to_string(),
                    },
                })
            }
            ReplacementFound::Absent => {
                return Ok(StandaloneScaffoldGenerated::Refused {
                    why: NoStandaloneScaffold::NothingToReplace {
                        path: destination.display().to_string(),
                    },
                })
            }
            ReplacementFound::NotRegular { detail } => {
                return Ok(StandaloneScaffoldGenerated::Refused {
                    why: NoStandaloneScaffold::ManifestNotRegular {
                        path: destination.display().to_string(),
                        detail,
                    },
                })
            }
            ReplacementFound::NotBindably { detail } => {
                return Ok(StandaloneScaffoldGenerated::Refused {
                    why: NoStandaloneScaffold::ManifestUnreadable {
                        path: destination.display().to_string(),
                        detail,
                    },
                })
            }
        },
    }

    // (5) The legacy tree, re-measured COMPLETELY — exact entries,
    // identities and file digests — BEFORE any effect. A tree that
    // is not the reviewed tree is a refusal: only the reviewed set
    // may ever be removed, and an unreviewed entry is never swept.
    let legacy_now = match measure_legacy_module(&cue_mod, project, cancel)? {
        LegacyFound::Absent => None,
        LegacyFound::Held(entries) => Some(entries),
        LegacyFound::Symlink { path } => {
            return Ok(StandaloneScaffoldGenerated::Refused {
                why: NoStandaloneScaffold::LegacyModuleSymlink { path },
            })
        }
        LegacyFound::Unsupported { path, detail } => {
            return Ok(StandaloneScaffoldGenerated::Refused {
                why: NoStandaloneScaffold::LegacyModuleUnsupported { path, detail },
            })
        }
        LegacyFound::Unmeasurable { path, detail } => {
            return Ok(StandaloneScaffoldGenerated::Refused {
                why: NoStandaloneScaffold::LegacyModuleUnmeasurable { path, detail },
            })
        }
    };
    if let Some((path, detail)) =
        match (plan.payload.legacy_module.as_ref(), &legacy_now) {
            (None, None) => None,
            (Some(held), Some(entries)) => legacy_tree_difference(&held.entries, entries),
            (None, Some(_)) => Some((
                cue_mod.display().to_string(),
                "a legacy module appeared since the review".to_string(),
            )),
            (Some(_), None) => Some((
                cue_mod.display().to_string(),
                "the reviewed legacy module is gone".to_string(),
            )),
        }
    {
        return Ok(StandaloneScaffoldGenerated::Refused {
            why: NoStandaloneScaffold::LegacyModuleChanged { path, detail },
        });
    }

    // ── Effects ── From here on, every ending is IN THE RECEIPT.
    let gitignore_unattempted = || GitignoreDone::Failed {
        detail: "not attempted — the manifest could not be verified".to_string(),
    };

    // (6) The manifest — exactly the reviewed bytes, exactly the
    // reviewed intent.
    let manifest = match plan.payload.replaces.as_ref() {
        None => {
            // CREATE: create_dir_all, then a create-NEW open — the
            // syscall-level backstop against an overwrite. From the
            // moment the open succeeds the file EXISTS: every
            // ending after that is the truthful partial, never a
            // silent Err.
            std::fs::create_dir_all(&apprafter_dir)
                .map_err(|e| io_err(format!("create {}", apprafter_dir.display()), e))?;
            let mut file = match std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&destination)
            {
                Ok(f) => f,
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                    return Ok(StandaloneScaffoldGenerated::Refused {
                        why: NoStandaloneScaffold::ManifestExists {
                            path: destination.display().to_string(),
                        },
                    })
                }
                Err(e) => return Err(io_err(format!("open {}", destination.display()), e)),
            };
            use std::io::Write as _;
            if let Err(e) = file.write_all(review.content.as_bytes()) {
                return Ok(StandaloneScaffoldGenerated::WrittenButUnverified {
                    path: destination.display().to_string(),
                    detail: format!("write failed: {e}"),
                    cleanup: LegacyCleanupDone::NotAttempted {
                        detail: "not attempted — the manifest could not be verified".to_string(),
                    },
                    gitignore: gitignore_unattempted(),
                });
            }
            if let Err(e) = file.flush() {
                return Ok(StandaloneScaffoldGenerated::WrittenButUnverified {
                    path: destination.display().to_string(),
                    detail: format!("flush failed: {e}"),
                    cleanup: LegacyCleanupDone::NotAttempted {
                        detail: "not attempted — the manifest could not be verified".to_string(),
                    },
                    gitignore: gitignore_unattempted(),
                });
            }
            let verified = match std::fs::read_to_string(&destination) {
                Ok(c) => c,
                Err(e) => {
                    return Ok(StandaloneScaffoldGenerated::WrittenButUnverified {
                        path: destination.display().to_string(),
                        detail: format!("the written file could not be reread: {e}"),
                        cleanup: LegacyCleanupDone::NotAttempted {
                            detail: "not attempted — the manifest could not be verified"
                                .to_string(),
                        },
                        gitignore: gitignore_unattempted(),
                    })
                }
            };
            if verified != review.content {
                return Ok(StandaloneScaffoldGenerated::WrittenButUnverified {
                    path: destination.display().to_string(),
                    detail: "the file's content no longer matches the confirmed bytes"
                        .to_string(),
                    cleanup: LegacyCleanupDone::NotAttempted {
                        detail: "not attempted — the manifest could not be verified".to_string(),
                    },
                    gitignore: gitignore_unattempted(),
                });
            }
            ManifestDone::Created {
                path: destination.display().to_string(),
                content: verified,
            }
        }
        Some(held) => {
            // REPLACE: prepare the replacement bytes BESIDE the
            // destination (same directory, so the swap is one
            // same-filesystem rename), verify the scratch bytes,
            // re-bind the destination one last time, then ONE
            // rename. The reviewed file stands — byte for byte —
            // until the replacement is fully ready, and its inode's
            // data is never written through: other hard links to it
            // keep their bytes.
            let unique = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            let scratch = apprafter_dir.join(format!(
                ".Application.cue.apprafter-new-{}-{unique}",
                std::process::id()
            ));
            let discard_scratch = || {
                let _ = std::fs::remove_file(&scratch);
            };
            let mut scratch_file = match std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&scratch)
            {
                Ok(f) => f,
                Err(e) => {
                    // Nothing was touched: the reviewed file stands,
                    // no scratch file exists to clean up.
                    return Err(io_err(format!("open {}", scratch.display()), e));
                }
            };
            use std::io::Write as _;
            let prepared = scratch_file
                .write_all(review.content.as_bytes())
                .and_then(|()| scratch_file.flush());
            if let Err(e) = prepared {
                discard_scratch();
                return Err(io_err(format!("write {}", scratch.display()), e));
            }
            drop(scratch_file);
            let scratch_bytes = match std::fs::read_to_string(&scratch) {
                Ok(c) => c,
                Err(e) => {
                    discard_scratch();
                    return Err(io_err(format!("read {}", scratch.display()), e));
                }
            };
            if scratch_bytes != review.content {
                discard_scratch();
                return Err(io_err(
                    format!("verify {}", scratch.display()),
                    std::io::Error::other(
                        "the prepared replacement bytes do not match the confirmed content",
                    ),
                ));
            }
            // The last re-bind before the swap: whatever stands at
            // the destination now must still be the reviewed file.
            // (The rename itself is one atomic entry-swap; a world
            // that changes in the sliver between this check and the
            // rename is the same window every check-then-act write
            // here has.) An I/O error here lands AFTER the private
            // scratch is prepared: the scratch is best-effort
            // discarded and the ORIGINAL error propagates, exactly
            // like every refusal below.
            let rebound = match bind_replacement(&destination) {
                Ok(found) => found,
                Err(e) => {
                    discard_scratch();
                    return Err(e);
                }
            };
            match rebound {
                ReplacementFound::Held(now) if replacement_still_held(held, &now) => {}
                ReplacementFound::Held(_) => {
                    discard_scratch();
                    return Ok(StandaloneScaffoldGenerated::Refused {
                        why: NoStandaloneScaffold::ReplacementChanged {
                            path: destination.display().to_string(),
                            detail:
                                "the reviewed manifest's bytes or identity changed after the review"
                                    .to_string(),
                        },
                    });
                }
                ReplacementFound::Absent => {
                    discard_scratch();
                    return Ok(StandaloneScaffoldGenerated::Refused {
                        why: NoStandaloneScaffold::NothingToReplace {
                            path: destination.display().to_string(),
                        },
                    });
                }
                ReplacementFound::NotRegular { detail } => {
                    discard_scratch();
                    return Ok(StandaloneScaffoldGenerated::Refused {
                        why: NoStandaloneScaffold::ManifestNotRegular {
                            path: destination.display().to_string(),
                            detail,
                        },
                    });
                }
                ReplacementFound::NotBindably { detail } => {
                    discard_scratch();
                    return Ok(StandaloneScaffoldGenerated::Refused {
                        why: NoStandaloneScaffold::ManifestUnreadable {
                            path: destination.display().to_string(),
                            detail,
                        },
                    });
                }
            }
            if let Err(e) = std::fs::rename(&scratch, &destination) {
                discard_scratch();
                return Err(io_err(format!("replace {}", destination.display()), e));
            }
            let verified = match std::fs::read_to_string(&destination) {
                Ok(c) => c,
                Err(e) => {
                    return Ok(StandaloneScaffoldGenerated::WrittenButUnverified {
                        path: destination.display().to_string(),
                        detail: format!("the written file could not be reread: {e}"),
                        cleanup: LegacyCleanupDone::NotAttempted {
                            detail: "not attempted — the manifest could not be verified"
                                .to_string(),
                        },
                        gitignore: gitignore_unattempted(),
                    })
                }
            };
            if verified != review.content {
                return Ok(StandaloneScaffoldGenerated::WrittenButUnverified {
                    path: destination.display().to_string(),
                    detail: "the file's content no longer matches the confirmed bytes"
                        .to_string(),
                    cleanup: LegacyCleanupDone::NotAttempted {
                        detail: "not attempted — the manifest could not be verified".to_string(),
                    },
                    gitignore: gitignore_unattempted(),
                });
            }
            ManifestDone::Replaced {
                path: destination.display().to_string(),
                content: verified,
            }
        }
    };

    // (7) The legacy cleanup. First the manifest→cleanup BOUNDARY
    // recheck: the reviewed set is re-measured WHOLE right after the
    // manifest effect, so a tree that already changed during the
    // write — an added entry, an in-place save, a vanished entry —
    // is discovered BEFORE any child is removed. This narrows the
    // race window; it is a recheck, NOT a cross-file transaction:
    // changes landing after it are still caught per-entry below.
    // Then ONLY the reviewed entries, deepest first, each re-checked
    // (kind, identity and — for a file — its reviewed digest) right
    // before its removal; the first mismatch or failed removal stops
    // it and the receipt is the truthful partial.
    let cleanup = match plan.payload.legacy_module.as_ref() {
        Some(held_legacy) => match legacy_boundary_mismatch(project, held_legacy, &cue_mod) {
            Some(detail) => LegacyCleanupDone::NotAttempted { detail },
            None => cleanup_reviewed_legacy(project, held_legacy),
        },
        None => LegacyCleanupDone::Absent,
    };

    // (8) The `.gitignore` effect — the Add path's own
    // reviewed-only step: re-inspected, suffix-only, a drifted
    // state left untouched and reported.
    let gitignore = gitignore_write(project, &review.gitignore);

    Ok(StandaloneScaffoldGenerated::Done {
        outcome: StandaloneScaffoldOutcome {
            manifest,
            cleanup,
            gitignore,
        },
    })
}

#[cfg(test)]
mod tests;
