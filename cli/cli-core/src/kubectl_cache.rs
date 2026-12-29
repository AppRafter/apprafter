// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! Where the shared, persistent kubectl no-cache marker lives (ADR 0072): a pure location
//! policy, independent of the `Context` runtime dir, of any session or host override, and of
//! the ambient environment. The resolver takes every input as a parameter — the resolved
//! configuration root, its override provenance, the caller-supplied Windows machine-local
//! data dir and a caller-supplied working directory for anchoring — and reads neither the
//! filesystem nor `std::env`. The resolved value is an immutable, non-secret path (the store
//! tag is a directory name, not an auth identity).
//!
//! On top of that location policy sits the preparation layer (ADR 0072, "Strict validation of
//! an existing marker" and "Coverage of every managed launch"): [`prepare_marker`] creates or
//! validates the retained marker — an empty, ordinary, owner-only, singly linked file under
//! safe managed parents anchored at the location's declared managed base — refusing every
//! unsafe entry without repair, replacement or unlink, and [`PreparedMarker`] decorates the
//! caller's configured `std::process::Command`s in place (exactly one explicit `--cache-dir`,
//! typed refusals — read from the command as it stands — for a duplicate flag or a stray
//! `--`) while leaving the chosen executable and everything else about the command to the
//! caller. A preparation failure yields no command at all: there is no fallback launch.
//! Nothing here ever deletes: the marker has no unlink on drop, on command building, at a lock
//! transition or at quit — keeping the file is what keeps the path closed. The validation
//! ([`validate_existing_marker`]) is shared: the legacy tombstone migration reuses it.
//! Migration itself is a later step.
//!
//! The policy (ADR 0072, "A fixed, persistent marker location"):
//!
//! - Unix: `<config-root>/run/kubectl-no-cache` — provenance is irrelevant there.
//! - Windows, non-empty `APPRAFTER_CONFIG_DIR` override or an explicit-root embedding:
//!   `<supplied-root>/run/kubectl-no-cache`.
//! - Windows, absent or empty override (callers collapse both to
//!   [`ConfigRootProvenance::PlatformDefault`] exactly as `config_root_from_override` does):
//!   `<LocalAppData>/apprafter/run/<store-tag>/kubectl-no-cache`, where the store tag is the
//!   first four SHA-256 bytes of the configuration root's OS string, lossily encoded, as
//!   eight lowercase hex characters — the CLI's existing runtime-dir convention, computed
//!   with the workspace `sha2` crate. Failing to resolve the machine-local data dir, or
//!   being handed one that is empty or relative, is a typed failure; there is no session,
//!   temp or roamed fallback. The Known Folder is absolute, and caller input may not be
//!   allowed to reintroduce a `Command::current_dir` dependency through the back door.
//!
//! A relative explicit root is anchored against the caller-supplied working directory before
//! use, so a later `Command::current_dir` cannot silently redirect the marker; an unanchored
//! relative root is refused. No command consumer wires this in yet: integration snapshots the
//! choice from the environment at context creation in a later step.
//!
//! The location policy and the environment-input API in this file are free of environment
//! reads; the preparation layer performs the marker's filesystem work. The one door to the
//! ambient process environment on the marker's behalf — the snapshot of the legacy inputs
//! and the prepared-command factory a legacy kubectl site calls — lives in [`process_env`],
//! which resolves its locations only through the functions here and never re-reads what it
//! has snapshotted. `apprafter-core/tests/guards.rs` forbids the shared core from naming it
//! — permanently, after any consumer integration too: consumers reach the marker through
//! `Context`, and the legacy CLI sites are the boundary's intended callers.

/// The explicit legacy acquisition boundary (WI-866, ADR 0072): the snapshot
/// ([`process_env::snapshot_location`]) and the prepared-command factory
/// ([`process_env::command`]) a legacy kubectl site may call. Impure by design — one
/// `APPRAFTER_CONFIG_DIR` read, the working-directory capture and the Windows machine-local
/// lookup — with every failure typed and every location resolved through this module's pure
/// policy. Not re-exported; the core may never name it — before or after consumer
/// integration.
pub mod process_env;

use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;

/// The marker file name inside the marker root (ADR 0072): an empty, ordinary, owner-only
/// file — once a later step creates it — at which kubectl's cache construction refuses to
/// build a disk cache.
pub const MARKER_FILE_NAME: &str = "kubectl-no-cache";

/// The fixed `run` segment under any marker root.
const RUN_DIR_NAME: &str = "run";

/// The `apprafter` segment between the Windows machine-local data dir and its `run` tree,
/// mirroring the CLI's existing runtime-dir layout.
const APPRAFTER_DIR_NAME: &str = "apprafter";

/// Why the resolved configuration root exists — the provenance the caller already knows when
/// it resolves the root, collapsed the same way `config_root_from_override` collapses it:
/// no override, or an empty one, is [`ConfigRootProvenance::PlatformDefault`]; a non-empty
/// override is [`ConfigRootProvenance::NonEmptyOverride`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConfigRootProvenance {
    /// The platform default: no `APPRAFTER_CONFIG_DIR`, or an empty one. On Windows the
    /// marker moves to the machine-local data dir under the root's store tag; on Unix the
    /// provenance does not matter.
    PlatformDefault,
    /// A non-empty explicit override, used verbatim as the configuration root. The marker
    /// stays under the supplied root on every platform.
    NonEmptyOverride,
}

/// Which policy chose the marker's root. The distinction is the point (ADR 0072): an
/// explicit root keeps the marker under itself, while the Windows default moves it to the
/// machine-local data dir so the marker outlives session cleanup and a target rename —
/// neither touches the store root, so the tag, and with it the location, stays fixed. An
/// arbitrary config-root move is deliberately not survived: the tag is derived from the root
/// itself, so a moved store selects a different marker location.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MarkerRootKind {
    /// `<config-root>/run` — the Unix policy, and the explicit-override/embedding branch on
    /// every platform.
    ConfigRoot,
    /// `<LocalAppData>/apprafter/run/<store-tag>` — the Windows machine-local default.
    WindowsLocalData,
}

/// The resolved marker location: an immutable, non-secret path decided without touching the
/// filesystem or the environment. Nothing exists at the path yet; creation, validation and
/// migration are later steps (ADR 0072). The location also names its **declared managed
/// base**: the caller-owned anchor the managed chain hangs from, which every preparation
/// judges — even when the whole chain below it already exists.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MarkerLocation {
    kind: MarkerRootKind,
    /// The declared managed base: the configuration root (or the explicit root an embedding
    /// or test supplied) on the [`MarkerRootKind::ConfigRoot`] policy, the supplied Windows
    /// machine-local data dir on the [`MarkerRootKind::WindowsLocalData`] policy. An
    /// existing base is the trust boundary: it is validated no-follow and for privacy, then
    /// each declared component below it down to the marker's parent is checked or created —
    /// nothing above an existing base is ever inspected. A missing base is anchored at the
    /// nearest existing entry above it, judged once, and the missing tail is created
    /// privately beneath it; nothing above that anchor is inspected either.
    base: PathBuf,
    path: PathBuf,
}

impl MarkerLocation {
    fn new(kind: MarkerRootKind, base: PathBuf, root: PathBuf) -> Self {
        Self {
            kind,
            base,
            path: root.join(MARKER_FILE_NAME),
        }
    }

    /// Which policy chose the marker's root.
    pub fn kind(&self) -> MarkerRootKind {
        self.kind
    }

    /// The declared managed base: the caller-owned anchor above the managed chain. Every
    /// preparation judges it — even when the root and everything below it already exist —
    /// because an existing component of the chain is never a trust boundary merely because
    /// it exists.
    pub fn base(&self) -> &Path {
        &self.base
    }

    /// The marker's parent directory: `<config-root>/run`, or the Windows
    /// `<LocalAppData>/apprafter/run/<store-tag>`.
    pub fn root(&self) -> &Path {
        self.path
            .parent()
            .expect("a marker path is always a file name joined below a root")
    }

    /// The marker file path itself — an empty ordinary file once a later step creates it.
    pub fn path(&self) -> &Path {
        &self.path
    }
}

/// Why a marker location could not be resolved. Every refusal is typed: there is no
/// fallback, silent or otherwise (ADR 0072).
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum MarkerLocationError {
    /// The Windows machine-local data dir (LocalAppData) could not be resolved and the
    /// platform-default marker needs it. There is no session, temp or roamed fallback.
    #[error(
        "cannot resolve the Windows machine-local data directory (LocalAppData); \
         the kubectl no-cache marker has no fallback location"
    )]
    WindowsLocalDataUnavailable,
    /// The supplied Windows machine-local data dir is empty or relative. The Known Folder
    /// is absolute; caller input that is not is refused rather than turned into a
    /// current-dir-dependent marker.
    #[error(
        "supplied Windows machine-local data directory `{dir}` is empty or relative; \
         the kubectl no-cache marker refuses it without fallback"
    )]
    UnusableWindowsLocalData {
        /// The empty or relative dir that was refused.
        dir: PathBuf,
    },
    /// A relative configuration root arrived with no working directory to anchor against;
    /// refusing keeps a later `Command::current_dir` from silently redirecting the marker.
    #[error(
        "relative configuration root `{root}` has no working directory to anchor against; \
         the kubectl no-cache marker refuses an unanchored root"
    )]
    RelativeRootUnanchored {
        /// The relative root that was refused.
        root: PathBuf,
    },
    /// The working directory offered for anchoring is itself relative, so it cannot anchor
    /// a relative root to an absolute path.
    #[error(
        "working directory `{dir}` is relative; it cannot anchor a relative configuration root"
    )]
    RelativeWorkingDirectory {
        /// The relative working directory that was refused.
        dir: PathBuf,
    },
    /// The anchored root is still not absolute: a Windows drive-prefixed, non-rooted root
    /// (`C:relative`) replaces the join base instead of appending to it, so anchoring
    /// cannot bind it and it would keep depending on that drive's current directory.
    #[error(
        "configuration root `{root}` is still not absolute after anchoring against `{dir}`; \
         a drive-relative root replaces the base instead of joining, so it cannot be anchored"
    )]
    RootNotAbsoluteAfterAnchoring {
        /// The root that stayed non-absolute after the join.
        root: PathBuf,
        /// The absolute working directory the root was joined against.
        dir: PathBuf,
    },
}

/// Resolve the shared, persistent kubectl no-cache marker location (ADR 0072). Pure: every
/// input is a parameter, nothing is read from the filesystem or the environment.
///
/// - `config_root` — the caller-resolved configuration root (the platform default, or the
///   verbatim non-empty `APPRAFTER_CONFIG_DIR` value).
/// - `provenance` — how `config_root` came to be; see [`ConfigRootProvenance`].
/// - `windows_local_data_dir` — the caller-supplied Windows machine-local data dir; needed
///   only by the Windows platform-default branch, ignored elsewhere. An empty or relative
///   value is refused rather than used.
/// - `working_dir` — the caller-supplied working directory a relative explicit root is
///   anchored against; ignored for absolute roots.
pub fn resolve_marker_location(
    config_root: &Path,
    provenance: ConfigRootProvenance,
    windows_local_data_dir: Option<&Path>,
    working_dir: Option<&Path>,
) -> Result<MarkerLocation, MarkerLocationError> {
    // Both policy branches are compiled on every target so the Windows policy is exercisable
    // in-process on any development platform; the dispatch below is the only per-target pick.
    // Platform-policy tests run against the policy functions, not against this dispatch, so
    // they are not native-Windows runtime proof.
    if cfg!(windows) {
        marker_for_windows(config_root, provenance, windows_local_data_dir, working_dir)
    } else {
        marker_under_config_root(config_root, working_dir)
    }
}

/// The explicit-root constructor (tests, embeddings): the marker for a root supplied
/// outright, with no ambient lookups of any kind — `<root>/run/kubectl-no-cache`, relative
/// roots anchored against the given working directory.
pub fn marker_location_for_explicit_root(
    root: &Path,
    working_dir: Option<&Path>,
) -> Result<MarkerLocation, MarkerLocationError> {
    marker_under_config_root(root, working_dir)
}

/// The Windows policy: a non-empty override (or explicit embedding) keeps the marker under
/// the supplied root; the platform default moves it under the machine-local data dir's store
/// tag, refusing a missing, empty or relative data dir without fallback.
pub(crate) fn marker_for_windows(
    config_root: &Path,
    provenance: ConfigRootProvenance,
    windows_local_data_dir: Option<&Path>,
    working_dir: Option<&Path>,
) -> Result<MarkerLocation, MarkerLocationError> {
    match provenance {
        ConfigRootProvenance::NonEmptyOverride => {
            marker_under_config_root(config_root, working_dir)
        }
        ConfigRootProvenance::PlatformDefault => {
            let local =
                windows_local_data_dir.ok_or(MarkerLocationError::WindowsLocalDataUnavailable)?;
            if !local.is_absolute() {
                return Err(MarkerLocationError::UnusableWindowsLocalData {
                    dir: local.to_path_buf(),
                });
            }
            let root = local
                .join(APPRAFTER_DIR_NAME)
                .join(RUN_DIR_NAME)
                .join(marker_store_tag(config_root));
            // The supplied machine-local data dir — the Known Folder — is the declared
            // managed base: judged at every preparation, `apprafter`, `run` and the tag
            // below it are the managed chain.
            Ok(MarkerLocation::new(
                MarkerRootKind::WindowsLocalData,
                local.to_path_buf(),
                root,
            ))
        }
    }
}

/// The Unix policy — and the explicit-override/embedding branch on every platform: the
/// marker sits under the configuration root's `run` dir, relative roots anchored first. The
/// configuration root itself is the declared managed base.
pub(crate) fn marker_under_config_root(
    config_root: &Path,
    working_dir: Option<&Path>,
) -> Result<MarkerLocation, MarkerLocationError> {
    let base = anchored_root(config_root, working_dir)?;
    let root = base.join(RUN_DIR_NAME);
    Ok(MarkerLocation::new(MarkerRootKind::ConfigRoot, base, root))
}

/// `root` itself when absolute; otherwise `working_dir.join(root)`, refusing a relative root
/// without an anchor and a relative anchor. The join is not assumed absolute: a Windows
/// drive-prefixed root (`C:relative`) replaces the base instead of appending, so the result
/// is checked and refused unless it came out absolute — every successful location is
/// absolute by construction, with no normalization, fallback or current-dir lookup.
fn anchored_root(root: &Path, working_dir: Option<&Path>) -> Result<PathBuf, MarkerLocationError> {
    if root.is_absolute() {
        return Ok(root.to_path_buf());
    }
    let working_dir = working_dir.ok_or_else(|| MarkerLocationError::RelativeRootUnanchored {
        root: root.to_path_buf(),
    })?;
    if !working_dir.is_absolute() {
        return Err(MarkerLocationError::RelativeWorkingDirectory {
            dir: working_dir.to_path_buf(),
        });
    }
    let anchored = working_dir.join(root);
    if !anchored.is_absolute() {
        return Err(MarkerLocationError::RootNotAbsoluteAfterAnchoring {
            root: root.to_path_buf(),
            dir: working_dir.to_path_buf(),
        });
    }
    Ok(anchored)
}

/// The store tag: the first four SHA-256 bytes of the configuration root's OS string,
/// lossily encoded, as eight lowercase hex characters — the CLI's existing runtime-dir
/// convention, byte for byte, applied to a non-secret marker path (ADR 0072).
fn marker_store_tag(config_root: &Path) -> String {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(config_root.as_os_str().to_string_lossy().as_bytes());
    digest[..4].iter().map(|b| format!("{b:02x}")).collect()
}

// -------------------------------------------------------------------------
// The preparation layer (ADR 0072): guarded marker preparation, shared
// validation and the prepared-command factory.
// -------------------------------------------------------------------------

/// Why a command's arguments are refused before the cache stamp is appended. The refusal is
/// typed and total: nothing is built, nothing is appended, nothing is changed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CommandDecorationError {
    /// The arguments already carry the cache flag — `--cache-dir` on its own or the
    /// `--cache-dir=…` equals spelling — so stamping again would leave two of them.
    #[error("the command already carries a cache flag `{arg}`; the marker stamps exactly one")]
    DuplicateCacheFlag {
        /// The offending argument, as it was given.
        arg: String,
    },
    /// The arguments contain a standalone `--`: everything after it is positional payload,
    /// so a stamp appended there would reach kubectl as payload, not as a global flag.
    #[error(
        "the command's arguments contain `--`; the explicit cache path is stamped \
             before any positional separator, so such a command is refused"
    )]
    PositionalSeparator,
}

/// The arguments a decoration refuses, read narrowly off the command as it stands: the
/// cache flag in either spelling, and the positional separator. No general kubectl argument
/// parser — an unknown argument is none of the marker's business.
fn refuse_unsafe_arguments<'a>(
    args: impl IntoIterator<Item = &'a std::ffi::OsStr>,
) -> Result<(), CommandDecorationError> {
    for arg in args {
        let text = arg.to_string_lossy();
        if text == "--cache-dir" || text.starts_with("--cache-dir=") {
            return Err(CommandDecorationError::DuplicateCacheFlag {
                arg: text.into_owned(),
            });
        }
        if text == "--" {
            return Err(CommandDecorationError::PositionalSeparator);
        }
    }
    Ok(())
}

/// The prepared shared no-cache marker (ADR 0072): a retained, empty, ordinary, owner-only,
/// singly linked file at the resolved location, under safe managed parents, revalidated at
/// preparation time. The handle owns nothing but the non-secret stable path — there is no
/// temporary guard, and dropping it, like every other moment of the marker's life, never
/// unlinks the file.
///
/// Every command hangs off this type, so nothing launches without a preparation that
/// succeeded: a failure yields an error, never a fallback command. [`Self::decorate`]
/// decorates the caller's already-configured command in place, validating it first —
/// typed, before anything is appended — against a duplicate cache flag in either spelling
/// or a standalone `--`; [`Self::command`] is the fresh-command form. The command remains
/// caller-owned: nothing here can stop a *later* caller from adding a conflicting flag
/// itself — the guard is this decoration, called before the command is handed on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreparedMarker {
    location: MarkerLocation,
}

impl PreparedMarker {
    /// The marker file path — the explicit, nonempty cache path every prepared command
    /// carries.
    pub fn path(&self) -> &Path {
        self.location.path()
    }

    /// The marker's parent directory.
    pub fn root(&self) -> &Path {
        self.location.root()
    }

    /// The declared managed base the marker's chain hangs from — the boundary every
    /// preparation judges, existing chain or not.
    pub fn base(&self) -> &Path {
        self.location.base()
    }

    /// Which policy chose the marker's root.
    pub fn kind(&self) -> MarkerRootKind {
        self.location.kind()
    }

    /// Decorates the caller's command in place with the mandatory explicit cache path:
    /// appends exactly one nonempty `--cache-dir <marker path>` pair after the arguments
    /// already there. The command is validated first, as it stands ([`CommandDecorationError`]):
    /// a duplicate cache flag (`--cache-dir` or the `--cache-dir=…` equals spelling) or a
    /// standalone `--` is refused and nothing is appended — the same configured command
    /// keeps its program, arguments, environment (the Core Tools `PATH` among them),
    /// working directory and streams exactly as the caller set them. The stamped path is
    /// absolute by construction, so a later `current_dir` cannot redirect it. The command
    /// remains caller-owned: nothing here can stop a later caller from adding a
    /// conflicting flag itself — the guard is this decoration, called before the command
    /// is handed on.
    pub fn decorate(&self, command: &mut Command) -> Result<(), CommandDecorationError> {
        // Read the command as it stands, refuse before any append: a refused decoration
        // leaves it byte-for-byte as the caller configured it.
        refuse_unsafe_arguments(command.get_args())?;
        self.stamp(command);
        Ok(())
    }

    /// A fresh stamped command for the caller-chosen binary — literal or custom-resolved —
    /// with no further arguments: nothing can be refused, so this is infallible. For the
    /// legacy sites that build their command from scratch and configure it afterwards; the
    /// command is caller-owned.
    pub fn command(&self, program: impl AsRef<std::ffi::OsStr>) -> Command {
        let mut command = Command::new(program);
        self.stamp(&mut command);
        command
    }

    /// The one stamp: exactly one nonempty explicit `--cache-dir` pair, appended.
    fn stamp(&self, command: &mut Command) {
        command.arg("--cache-dir").arg(self.location.path());
    }
}

/// Why an entry of the managed chain is refused as a parent (no-follow: every judgement here
/// is made on the entry itself, before anything follows it).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ManagedEntryProblem {
    /// The entry is there but is not a directory (a file, a FIFO, a socket, a device).
    #[error("not a directory")]
    NotADirectory,
    /// A symbolic link: the chain would run through a name someone else can retarget.
    #[error("a symbolic link")]
    Symlink,
    /// A Windows reparse point (a junction or another tagged reparse): refused as a link is.
    #[error("a reparse point")]
    ReparsePoint,
    /// The directory is not this account's alone: another account owns it or may write it,
    /// as the existing [`crate::owner_only::Control`] predicates say. Never healed.
    #[error("not this account's alone: {control:?}")]
    NotPrivate {
        /// What the control predicates read.
        control: crate::owner_only::Control,
    },
}

/// Why an existing entry is refused as the marker itself. Every refusal is terminal: the
/// entry is left exactly as it is — never truncated, never chmod-repaired, never replaced,
/// never unlinked (ADR 0072).
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum MarkerProblem {
    /// A directory: kubectl would happily cache into it.
    #[error("a directory")]
    Directory,
    /// A symbolic link (to anything at all).
    #[error("a symbolic link")]
    Symlink,
    /// A Windows reparse point (a junction or another tagged reparse).
    #[error("a reparse point")]
    ReparsePoint,
    /// A special file (a FIFO, a socket, a device) rather than an ordinary file.
    #[error("a special file, not an ordinary file")]
    SpecialFile,
    /// Not zero bytes: content state the marker must never be truncated out of.
    #[error("{len} bytes long, not empty")]
    NotEmpty {
        /// The length that was refused.
        len: u64,
    },
    /// More than one link: another name somewhere could outlive a deletion of this one.
    #[error("{links} links, not one")]
    MultipleLinks {
        /// The link count that was refused.
        links: u64,
    },
    /// Another account owns it, as [`crate::owner_only::Control`] reads the owner.
    #[error("owned by another account")]
    ForeignOwner,
    /// Another account may write it, as [`crate::owner_only::Control`] reads the DACL or mode.
    #[error("writable by another account")]
    WritableByOthers,
}

/// Why an existing marker could not be validated: it could not be read at all, or it was
/// read and refused as one of [`MarkerProblem`].
#[derive(Debug, thiserror::Error)]
pub enum MarkerValidateError {
    /// The entry (or its metadata, security descriptor, or handle information) could not be
    /// read: an error, never a silent pass.
    #[error("cannot read the entry at `{path}`: {source}")]
    Unreadable {
        /// The path that could not be read.
        path: PathBuf,
        /// The read error.
        #[source]
        source: io::Error,
    },
    /// The entry was read and is not a valid marker.
    #[error("the entry at `{path}` is refused as the no-cache marker: {problem}")]
    Refused {
        /// The path that was refused.
        path: PathBuf,
        /// Why it was refused.
        problem: MarkerProblem,
    },
}

/// Why preparation failed. Every variant is a typed refusal; none of them carries a
/// fallback (ADR 0072).
#[derive(Debug, thiserror::Error)]
pub enum MarkerPrepareError {
    /// The marker location itself could not be resolved.
    #[error("the marker location could not be resolved: {0}")]
    Location(#[from] MarkerLocationError),
    /// The managed chain contains a `..` component. There is no lexical collapse of `..`
    /// through symlinks, so such a chain is refused outright.
    #[error("`{path}` contains a `..` component; the managed chain refuses it without a lexical collapse")]
    ParentDirComponent {
        /// The root that was refused.
        path: PathBuf,
    },
    /// An entry of the managed chain — the trusted base above the missing tail, or a
    /// component raced into existence by another creator — is refused.
    #[error("`{path}` is refused as a managed parent: {problem}")]
    UnsafeManagedEntry {
        /// The entry that was refused.
        path: PathBuf,
        /// Why it was refused.
        problem: ManagedEntryProblem,
    },
    /// An entry of the managed chain could not be inspected or created.
    #[error("`{path}` cannot be inspected or created as a managed parent: {source}")]
    ManagedParentIo {
        /// The path that failed.
        path: PathBuf,
        /// The error.
        #[source]
        source: io::Error,
    },
    /// The marker file could not be created (`create_new` failed with something other than
    /// `AlreadyExists`).
    #[error("cannot create the marker file `{path}`: {source}")]
    CreateMarker {
        /// The path that failed.
        path: PathBuf,
        /// The creation error.
        #[source]
        source: io::Error,
    },
    /// The entry at the marker path could not be read.
    #[error("cannot read the marker entry at `{path}`: {source}")]
    ReadMarker {
        /// The path that failed.
        path: PathBuf,
        /// The read error.
        #[source]
        source: io::Error,
    },
    /// An existing entry at the marker path is refused: unsafe, and left exactly as it was.
    #[error("the entry at `{path}` is refused as the no-cache marker: {problem}")]
    InvalidMarker {
        /// The path that was refused.
        path: PathBuf,
        /// Why it was refused.
        problem: MarkerProblem,
    },
}

/// Prepares the shared, persistent no-cache marker at `location` (ADR 0072): creates it
/// atomically as an empty, owner-only ordinary file, missing managed parents first created
/// privately under the existing trusted-base rules — or validates an existing entry under
/// the strict shared predicate. An unsafe existing entry is refused without repair,
/// replacement or unlink; an `AlreadyExists` race validates whatever safely appeared and
/// never removes or replaces it. The returned handle owns only the non-secret stable path.
/// (On Windows, [`crate::owner_only::create_new`] removes the file *it just created* when it
/// cannot secure it — a never-secured artifact of this very call, never a pre-existing
/// entry.)
pub fn prepare_marker(location: &MarkerLocation) -> Result<PreparedMarker, MarkerPrepareError> {
    prepare_managed_root(location)?;
    let path = location.path().to_path_buf();
    match crate::owner_only::create_new(&path) {
        // The creation handle is dropped at once: closing it is fine (ADR 0072). The file
        // keeps its owner-only mode (0600 at open on Unix) or DACL (set on the handle before
        // any byte on Windows), and it is empty by construction.
        Ok(_) => {}
        // Another creator won the race: whatever appeared must still validate. It is never
        // removed or replaced.
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
        // On Windows, `CreateFileW(..., CREATE_NEW, ...)` returns `ERROR_ACCESS_DENIED`
        // (`PermissionDenied`) rather than `ERROR_FILE_EXISTS` when a directory already
        // stands at `path`. Fall through to `validate_existing_marker` when an entry
        // already exists there so it refuses with its typed `MarkerProblem` (such as
        // `Directory`), without hiding real unwritable-parent errors.
        #[cfg(windows)]
        Err(e)
            if e.kind() == io::ErrorKind::PermissionDenied
                && std::fs::symlink_metadata(&path).is_ok() => {}
        Err(source) => return Err(MarkerPrepareError::CreateMarker { path, source }),
    }
    match validate_prepared_marker(&path) {
        Ok(()) => {}
        Err(MarkerValidateError::Unreadable { path, source }) => {
            return Err(MarkerPrepareError::ReadMarker { path, source });
        }
        Err(MarkerValidateError::Refused { path, problem }) => {
            return Err(MarkerPrepareError::InvalidMarker { path, problem });
        }
    }
    Ok(PreparedMarker {
        location: location.clone(),
    })
}

#[cfg(not(windows))]
fn validate_prepared_marker(path: &Path) -> Result<(), MarkerValidateError> {
    validate_existing_marker(path)
}

/// On Windows, a concurrent first creator holds `owner_only::create_new`'s handle without
/// `FILE_SHARE_READ` until `restrict_file` completes and drops the handle. A racing caller
/// opening the newly-created marker for `GetFileInformationByHandle` hits
/// `ERROR_SHARING_VIOLATION` during that window; retry briefly until the creator closes its
/// handle, then return the exact OS error if the file remains exclusively held.
#[cfg(windows)]
fn validate_prepared_marker(path: &Path) -> Result<(), MarkerValidateError> {
    use windows_sys::Win32::Foundation::ERROR_SHARING_VIOLATION;

    let mut attempts = 0u32;
    loop {
        match validate_existing_marker(path) {
            Err(MarkerValidateError::Unreadable { ref source, .. })
                if source.raw_os_error() == Some(ERROR_SHARING_VIOLATION as i32)
                    && attempts < 40 =>
            {
                attempts += 1;
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            outcome => break outcome,
        }
    }
}

/// [`prepare_marker`] for the explicit-root constructor (tests, embeddings): the marker at
/// `<root>/run/kubectl-no-cache`, relative roots anchored against the given working
/// directory, no ambient lookups of any kind.
pub fn prepare_marker_for_explicit_root(
    root: &Path,
    working_dir: Option<&Path>,
) -> Result<PreparedMarker, MarkerPrepareError> {
    let location = marker_location_for_explicit_root(root, working_dir)?;
    prepare_marker(&location)
}

/// The legacy process-env adapter: the marker location for a CLI whose configuration root
/// and override come from the process environment, resolving the same policy
/// `config_root_from_override` resolves — a non-empty override is used verbatim, an absent
/// or empty one falls to the platform default (whose Windows marker moves under the
/// machine-local data dir's store tag).
///
/// The environment itself is read by the caller, once, at context creation (ADR 0072: the
/// choice is snapshotted from the environment): this crate's production env reads are
/// ratcheted exact (`apprafter-core/tests/guards.rs`), so the adapter takes every
/// environment-derived value as a parameter instead of re-reading anything —
/// `default_config_root` is the caller's `crate::target::default_config_root()` resolution,
/// `override_value` the raw `APPRAFTER_CONFIG_DIR` string (`None` when unset),
/// `windows_local_data_dir` the caller's `crate::paths::local_data_dir()` on Windows, and
/// `working_dir` the anchor for a relative root.
pub fn marker_location_for_legacy_process_env(
    default_config_root: &Path,
    override_value: Option<&str>,
    windows_local_data_dir: Option<&Path>,
    working_dir: Option<&Path>,
) -> Result<MarkerLocation, MarkerLocationError> {
    let overridden = override_value.is_some_and(|value| !value.is_empty());
    let config_root = match override_value.filter(|value| !value.is_empty()) {
        Some(value) => PathBuf::from(value),
        None => default_config_root.to_path_buf(),
    };
    let provenance = if overridden {
        ConfigRootProvenance::NonEmptyOverride
    } else {
        ConfigRootProvenance::PlatformDefault
    };
    resolve_marker_location(
        &config_root,
        provenance,
        windows_local_data_dir,
        working_dir,
    )
}

/// Validates an existing entry as the retained no-cache marker (ADR 0072), without creating,
/// changing or deleting anything: it must be an ordinary non-link non-reparse file of zero
/// bytes, singly linked, owned by this account and not writable by any other account, as the
/// existing [`crate::owner_only::Control`] predicates read the metadata or DACL. Shared with
/// the legacy tombstone migration, which validates the tombstone it found with this same
/// predicate. The type and link checks read the entry itself (`symlink_metadata`, and on
/// Windows a reparse-point handle open) before anything follows it.
pub fn validate_existing_marker(path: &Path) -> Result<(), MarkerValidateError> {
    let refused = |problem| MarkerValidateError::Refused {
        path: path.to_path_buf(),
        problem,
    };
    let meta =
        std::fs::symlink_metadata(path).map_err(|source| MarkerValidateError::Unreadable {
            path: path.to_path_buf(),
            source,
        })?;
    let file_type = meta.file_type();
    if file_type.is_symlink() {
        return Err(refused(MarkerProblem::Symlink));
    }
    if file_type.is_dir() {
        return Err(refused(MarkerProblem::Directory));
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes()
            & windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT
            != 0
        {
            return Err(refused(MarkerProblem::ReparsePoint));
        }
    }
    if !file_type.is_file() {
        return Err(refused(MarkerProblem::SpecialFile));
    }
    let len = meta.len();
    if len != 0 {
        return Err(refused(MarkerProblem::NotEmpty { len }));
    }
    // Singly linked. Unix: `nlink` straight off the metadata. Windows: std has no stable
    // link-count field, so the count comes from the stable windows-sys FileSystem handle
    // information, opened at the entry itself (`FILE_FLAG_OPEN_REPARSE_POINT`) — the
    // attributes read back through that handle re-check the reparse refusal too.
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let links = meta.nlink();
        if links != 1 {
            return Err(refused(MarkerProblem::MultipleLinks { links }));
        }
    }
    #[cfg(windows)]
    {
        let (links, attributes) = windows_entry_links_and_attributes(path).map_err(|source| {
            MarkerValidateError::Unreadable {
                path: path.to_path_buf(),
                source,
            }
        })?;
        if attributes & windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(refused(MarkerProblem::ReparsePoint));
        }
        if links != 1 {
            return Err(refused(MarkerProblem::MultipleLinks { links }));
        }
    }
    // Same account, and no other account may write it. `control` follows the entry; every
    // link and reparse refusal above has already been made without following it.
    let control =
        crate::owner_only::control(path).map_err(|source| MarkerValidateError::Unreadable {
            path: path.to_path_buf(),
            source,
        })?;
    if control.foreign_owner {
        return Err(refused(MarkerProblem::ForeignOwner));
    }
    if control.writable_by_others {
        return Err(refused(MarkerProblem::WritableByOthers));
    }
    Ok(())
}

/// Windows: the link count and the file attributes of the entry at `path`, read through a
/// handle opened at the entry itself (a reparse point is not followed), via the stable
/// windows-sys FileSystem `GetFileInformationByHandle` — std's metadata has no stable link
/// count there. The count is widened to `u64` at the boundary, losslessly: `nNumberOfLinks`
/// is a `u32` while the refusal's `MultipleLinks.links` is the Unix `nlink` width.
/// Shared, narrowly, with the desktop legacy-cache sweep's file judgement (ADR 0072),
/// whose hardlink and reparse refusals read the same probe the tombstone validator reads,
/// so the two never drift apart. Windows-only; there is no non-Windows fallback.
#[cfg(windows)]
pub fn windows_entry_links_and_attributes(path: &Path) -> io::Result<(u64, u32)> {
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Foundation::HANDLE;
    use windows_sys::Win32::Storage::FileSystem::{
        GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION, FILE_FLAG_OPEN_REPARSE_POINT,
    };
    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: `info` is a valid `BY_HANDLE_FILE_INFORMATION` out-parameter, and the raw
    // handle outlives the call.
    let ok = unsafe { GetFileInformationByHandle(file.as_raw_handle() as HANDLE, &mut info) };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok((u64::from(info.nNumberOfLinks), info.dwFileAttributes))
}

/// The managed chain: the marker's parent directories. `..` is refused outright (no lexical
/// collapse through symlinks). The declared managed base ([`MarkerLocation::base`]) is the
/// trust boundary: when it exists it is validated no-follow and for privacy, and each
/// declared component below it down to the marker's parent is then checked in turn — an
/// existing one re-validated, a missing one created privately — never walking above the
/// existing base. An existing `run` (or tag) is never reinterpreted as a new boundary
/// merely because it exists: an unsafe base, or an unsafe interior component, refuses even
/// when everything below it is private. When the base itself is missing, the anchor is the
/// nearest existing entry above it, judged once, and the missing tail — the base included —
/// is created privately beneath it. Whatever sits above an existing declared base, or above
/// that anchor, is outside the managed chain and is never inspected.
fn prepare_managed_root(location: &MarkerLocation) -> Result<(), MarkerPrepareError> {
    let root = location.root();
    if root
        .components()
        .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return Err(MarkerPrepareError::ParentDirComponent {
            path: root.to_path_buf(),
        });
    }
    let base = location.base();
    let declared_tail = root.strip_prefix(base).unwrap_or_else(|_| {
        panic!(
            "{} hangs from the declared base {}",
            root.display(),
            base.display()
        )
    });
    match std::fs::symlink_metadata(base) {
        Ok(base_meta) => {
            // The declared base exists: it is the boundary. Judge it, then every declared
            // component below it — existing ones re-validated, never skipped.
            check_managed_dir(base, &base_meta)?;
            check_entry_private(base)?;
            let mut at = base.to_path_buf();
            for part in declared_tail.components() {
                at.push(part);
                ensure_declared_dir(&at)?;
            }
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            // The declared base is missing: the anchor is the nearest existing entry above
            // it, judged once; the missing tail — the base included — is created privately
            // beneath it. The walk never goes above that anchor.
            let (anchor, anchor_meta) = walk_above_missing_base(base)?;
            check_managed_dir(&anchor, &anchor_meta)?;
            check_entry_private(&anchor)?;
            let mut at = anchor;
            let tail = root.strip_prefix(&at).unwrap_or_else(|_| {
                panic!("{} hangs from the anchor {}", root.display(), at.display())
            });
            for part in tail.components() {
                at.push(part);
                create_private_dir(&at)?;
            }
        }
        Err(source) => {
            return Err(MarkerPrepareError::ManagedParentIo {
                path: base.to_path_buf(),
                source,
            });
        }
    }
    Ok(())
}

/// Walks from a missing declared base upward to the nearest existing entry — the anchor the
/// missing tail will hang from — reading each probe without following it. Only ever used
/// for a base that is missing; an existing base is judged in place and never walked past.
fn walk_above_missing_base(
    base: &Path,
) -> Result<(PathBuf, std::fs::Metadata), MarkerPrepareError> {
    let mut probe = base.to_path_buf();
    loop {
        match std::fs::symlink_metadata(&probe) {
            Ok(meta) => return Ok((probe, meta)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(source) => {
                return Err(MarkerPrepareError::ManagedParentIo {
                    path: probe,
                    source,
                });
            }
        }
        match probe.parent() {
            Some(parent) if !parent.as_os_str().is_empty() => probe = parent.to_path_buf(),
            _ => {
                return Err(MarkerPrepareError::ManagedParentIo {
                    path: probe,
                    source: io::Error::new(io::ErrorKind::NotFound, "no existing ancestor"),
                });
            }
        }
    }
}

/// One declared managed component below an existing base: an existing entry is re-validated
/// — no-follow shape first, then privacy — even though it exists; a missing one is created
/// privately and rechecked. Existence is not trust.
fn ensure_declared_dir(path: &Path) -> Result<(), MarkerPrepareError> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) => {
            check_managed_dir(path, &meta)?;
            check_entry_private(path)
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => create_private_dir(path),
        Err(source) => Err(MarkerPrepareError::ManagedParentIo {
            path: path.to_path_buf(),
            source,
        }),
    }
}

/// Creates one missing managed directory privately ([`crate::owner_only::create_dir`]) and
/// rechecks what is there afterwards — the no-follow shape and the privacy predicates
/// alike, on a fresh creation just as on a raced `AlreadyExists`. Never adopted blindly,
/// never replaced.
fn create_private_dir(path: &Path) -> Result<(), MarkerPrepareError> {
    match crate::owner_only::create_dir(path) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
        Err(source) => {
            return Err(MarkerPrepareError::ManagedParentIo {
                path: path.to_path_buf(),
                source,
            });
        }
    }
    let meta =
        std::fs::symlink_metadata(path).map_err(|source| MarkerPrepareError::ManagedParentIo {
            path: path.to_path_buf(),
            source,
        })?;
    check_managed_dir(path, &meta)?;
    check_entry_private(path)
}

/// An ordinary directory, read without following: a link or reparse point is refused, and so
/// is anything that is not a directory.
fn check_managed_dir(path: &Path, meta: &std::fs::Metadata) -> Result<(), MarkerPrepareError> {
    let refused = |problem| MarkerPrepareError::UnsafeManagedEntry {
        path: path.to_path_buf(),
        problem,
    };
    let file_type = meta.file_type();
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if file_type.is_symlink()
            || meta.file_attributes()
                & windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT
                != 0
        {
            return Err(refused(ManagedEntryProblem::ReparsePoint));
        }
    }
    #[cfg(not(windows))]
    if file_type.is_symlink() {
        return Err(refused(ManagedEntryProblem::Symlink));
    }
    if !file_type.is_dir() {
        return Err(refused(ManagedEntryProblem::NotADirectory));
    }
    Ok(())
}

/// The entry is this account's alone, as the existing control predicates read it. Never
/// healed: a wide or foreign entry is refused as it stands.
fn check_entry_private(path: &Path) -> Result<(), MarkerPrepareError> {
    let control =
        crate::owner_only::control(path).map_err(|source| MarkerPrepareError::ManagedParentIo {
            path: path.to_path_buf(),
            source,
        })?;
    if !control.is_private() {
        return Err(MarkerPrepareError::UnsafeManagedEntry {
            path: path.to_path_buf(),
            problem: ManagedEntryProblem::NotPrivate { control },
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Native-absolute synthetic fixtures: `/stores/alpha` is absolute only on Unix, and a
    /// Windows fixture needs a drive-letter path to be absolute there (`Path::is_absolute`
    /// is the exact predicate the resolver applies). The store tag digests the exact OS
    /// string, so each platform carries its own roots, local-data dir and expected tags.
    /// The Windows-layout tests below exercise the compiled-everywhere policy functions with
    /// these valid inputs; passing on Linux is not native-Windows runtime proof.
    #[cfg(not(windows))]
    const ALPHA_ROOT: &str = "/stores/alpha";
    #[cfg(windows)]
    const ALPHA_ROOT: &str = r"C:\stores\alpha";
    #[cfg(not(windows))]
    const ALPHA_TAG: &str = "cac022c2";
    #[cfg(windows)]
    const ALPHA_TAG: &str = "f361d9e4";
    #[cfg(not(windows))]
    const BETA_ROOT: &str = "/stores/beta";
    #[cfg(windows)]
    const BETA_ROOT: &str = r"C:\stores\beta";
    #[cfg(not(windows))]
    const BETA_TAG: &str = "4e327c73";
    #[cfg(windows)]
    const BETA_TAG: &str = "db5114f8";
    #[cfg(not(windows))]
    const SYNTHETIC_LOCAL: &str = "/synth/local";
    #[cfg(windows)]
    const SYNTHETIC_LOCAL: &str = r"C:\synth\local";
    #[cfg(not(windows))]
    const WORK_DIR: &str = "/work/dir";
    #[cfg(windows)]
    const WORK_DIR: &str = r"C:\work\dir";
    #[cfg(not(windows))]
    const REL_ROOT: &str = "rel/store";
    #[cfg(windows)]
    const REL_ROOT: &str = r"rel\store";
    #[cfg(not(windows))]
    const REL_WD: &str = "also/relative";
    #[cfg(windows)]
    const REL_WD: &str = r"also\relative";
    #[cfg(not(windows))]
    const EMBED_ROOT: &str = "/embed/root";
    #[cfg(windows)]
    const EMBED_ROOT: &str = r"C:\embed\root";
    #[cfg(not(windows))]
    const ABS_ROOT: &str = "/abs/root";
    #[cfg(windows)]
    const ABS_ROOT: &str = r"C:\abs\root";
    #[cfg(not(windows))]
    const OTHER_ABS_WD: &str = "/elsewhere/entirely";
    #[cfg(windows)]
    const OTHER_ABS_WD: &str = r"C:\elsewhere\entirely";

    /// The expected marker path under a configuration root's `run` dir.
    fn config_root_marker(root: &str) -> PathBuf {
        Path::new(root).join(RUN_DIR_NAME).join(MARKER_FILE_NAME)
    }

    /// The expected marker path under a machine-local data dir's store tag.
    fn local_data_marker(local: &str, tag: &str) -> PathBuf {
        Path::new(local)
            .join(APPRAFTER_DIR_NAME)
            .join(RUN_DIR_NAME)
            .join(tag)
            .join(MARKER_FILE_NAME)
    }

    #[test]
    fn the_unix_policy_places_the_marker_under_the_config_root() {
        let marker = marker_under_config_root(Path::new(ALPHA_ROOT), None).unwrap();
        assert_eq!(marker.kind(), MarkerRootKind::ConfigRoot);
        assert_eq!(marker.root(), Path::new(ALPHA_ROOT).join(RUN_DIR_NAME));
        assert_eq!(marker.path(), config_root_marker(ALPHA_ROOT));
    }

    #[cfg(not(windows))]
    #[test]
    fn the_dispatch_picks_the_unix_policy_here() {
        let marker = resolve_marker_location(
            Path::new(ALPHA_ROOT),
            ConfigRootProvenance::PlatformDefault,
            None,
            None,
        )
        .unwrap();
        assert_eq!(
            marker,
            marker_under_config_root(Path::new(ALPHA_ROOT), None).unwrap()
        );
    }

    #[cfg(windows)]
    #[test]
    fn the_dispatch_picks_the_windows_policy_here() {
        let marker = resolve_marker_location(
            Path::new(ALPHA_ROOT),
            ConfigRootProvenance::PlatformDefault,
            Some(Path::new(SYNTHETIC_LOCAL)),
            None,
        )
        .unwrap();
        assert_eq!(
            marker,
            marker_for_windows(
                Path::new(ALPHA_ROOT),
                ConfigRootProvenance::PlatformDefault,
                Some(Path::new(SYNTHETIC_LOCAL)),
                None,
            )
            .unwrap()
        );
    }

    /// A non-empty override keeps the marker under the supplied root; the Windows local data
    /// dir is not even consulted there (it is passed as `None` and ignored).
    #[test]
    fn a_nonempty_windows_override_stays_under_the_supplied_root() {
        for local in [None, Some(Path::new(SYNTHETIC_LOCAL))] {
            let marker = marker_for_windows(
                Path::new(ALPHA_ROOT),
                ConfigRootProvenance::NonEmptyOverride,
                local,
                None,
            )
            .unwrap();
            assert_eq!(marker.kind(), MarkerRootKind::ConfigRoot);
            assert_eq!(marker.path(), config_root_marker(ALPHA_ROOT));
        }
    }

    #[test]
    fn the_windows_default_lands_under_the_local_data_dir_store_tag() {
        let marker = marker_for_windows(
            Path::new(ALPHA_ROOT),
            ConfigRootProvenance::PlatformDefault,
            Some(Path::new(SYNTHETIC_LOCAL)),
            None,
        )
        .unwrap();
        assert_eq!(marker.kind(), MarkerRootKind::WindowsLocalData);
        assert_eq!(
            marker.root(),
            Path::new(SYNTHETIC_LOCAL)
                .join(APPRAFTER_DIR_NAME)
                .join(RUN_DIR_NAME)
                .join(ALPHA_TAG),
        );
        assert_eq!(marker.path(), local_data_marker(SYNTHETIC_LOCAL, ALPHA_TAG),);
    }

    /// The tag convention: the first four SHA-256 bytes of the configuration root's lossy OS
    /// string, eight lowercase hex characters — exactly what the existing runtime-dir
    /// convention (apprafter-core's context builder, via the workspace `sha2` crate)
    /// digests.
    #[test]
    fn the_store_tag_matches_the_existing_runtime_dir_convention() {
        assert_eq!(marker_store_tag(Path::new(ALPHA_ROOT)), ALPHA_TAG);
        assert_eq!(marker_store_tag(Path::new(BETA_ROOT)), BETA_TAG);
        let tag = marker_store_tag(Path::new(ALPHA_ROOT));
        assert_eq!(tag.len(), 8);
        assert!(tag
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()));
    }

    /// Separate stores select separate machine-local marker dirs; the tag is fixed for a
    /// root, so the same store always finds the same marker.
    #[test]
    fn store_tags_separate_roots_and_stay_fixed() {
        let alpha = marker_store_tag(Path::new(ALPHA_ROOT));
        let beta = marker_store_tag(Path::new(BETA_ROOT));
        assert_ne!(alpha, beta);
        assert_eq!(alpha, marker_store_tag(Path::new(ALPHA_ROOT)));
        let run_parent = Path::new(SYNTHETIC_LOCAL)
            .join(APPRAFTER_DIR_NAME)
            .join(RUN_DIR_NAME);
        assert_eq!(
            marker_for_windows(
                Path::new(ALPHA_ROOT),
                ConfigRootProvenance::PlatformDefault,
                Some(Path::new(SYNTHETIC_LOCAL)),
                None,
            )
            .unwrap()
            .root(),
            run_parent.join(ALPHA_TAG),
        );
        assert_eq!(
            marker_for_windows(
                Path::new(BETA_ROOT),
                ConfigRootProvenance::PlatformDefault,
                Some(Path::new(SYNTHETIC_LOCAL)),
                None,
            )
            .unwrap()
            .root(),
            run_parent.join(BETA_TAG),
        );
    }

    /// The platform-default marker without a resolvable machine-local data dir is a typed
    /// refusal: no session, temp or roamed fallback exists.
    #[test]
    fn a_missing_windows_local_data_dir_refuses_without_fallback() {
        let error = marker_for_windows(
            Path::new(ALPHA_ROOT),
            ConfigRootProvenance::PlatformDefault,
            None,
            None,
        )
        .unwrap_err();
        assert_eq!(error, MarkerLocationError::WindowsLocalDataUnavailable);
    }

    /// A supplied machine-local data dir that is empty or relative is refused too: the
    /// Known Folder is absolute, and a relative value would smuggle a `current_dir`
    /// dependency back into the marker path.
    #[test]
    fn a_relative_or_empty_windows_local_data_dir_is_refused() {
        for local in ["", REL_WD] {
            let error = marker_for_windows(
                Path::new(ALPHA_ROOT),
                ConfigRootProvenance::PlatformDefault,
                Some(Path::new(local)),
                None,
            )
            .unwrap_err();
            assert_eq!(
                error,
                MarkerLocationError::UnusableWindowsLocalData {
                    dir: PathBuf::from(local),
                }
            );
        }
    }

    /// The distinction the policy turns on: an empty override resolves like an absent one
    /// (`config_root_from_override` collapses both to the platform default), while an
    /// explicit root keeps its marker under itself.
    #[test]
    fn an_empty_override_lands_like_an_absent_one_but_an_explicit_root_stays_put() {
        let defaulted = marker_for_windows(
            Path::new(ALPHA_ROOT),
            ConfigRootProvenance::PlatformDefault,
            Some(Path::new(SYNTHETIC_LOCAL)),
            None,
        )
        .unwrap();
        assert_eq!(defaulted.kind(), MarkerRootKind::WindowsLocalData);
        let explicit = marker_for_windows(
            Path::new(ALPHA_ROOT),
            ConfigRootProvenance::NonEmptyOverride,
            Some(Path::new(SYNTHETIC_LOCAL)),
            None,
        )
        .unwrap();
        assert_eq!(explicit.kind(), MarkerRootKind::ConfigRoot);
        assert_ne!(defaulted, explicit);
    }

    /// The explicit-root constructor (tests, embeddings): the given root, no ambient
    /// lookups — the Windows local data dir is never consulted for it.
    #[test]
    fn the_explicit_root_constructor_embeds_the_given_root_without_lookups() {
        let marker = marker_location_for_explicit_root(Path::new(EMBED_ROOT), None).unwrap();
        assert_eq!(marker.kind(), MarkerRootKind::ConfigRoot);
        assert_eq!(marker.path(), config_root_marker(EMBED_ROOT));
        assert_eq!(
            marker,
            marker_for_windows(
                Path::new(EMBED_ROOT),
                ConfigRootProvenance::NonEmptyOverride,
                None,
                None,
            )
            .unwrap()
        );
    }

    #[test]
    fn a_relative_explicit_root_is_anchored_to_the_supplied_working_directory() {
        let marker =
            marker_location_for_explicit_root(Path::new(REL_ROOT), Some(Path::new(WORK_DIR)))
                .unwrap();
        assert_eq!(marker.kind(), MarkerRootKind::ConfigRoot);
        assert_eq!(
            marker.path(),
            Path::new(WORK_DIR)
                .join(REL_ROOT)
                .join(RUN_DIR_NAME)
                .join(MARKER_FILE_NAME),
        );
        // The Unix policy anchors the same way.
        let unix =
            marker_under_config_root(Path::new(REL_ROOT), Some(Path::new(WORK_DIR))).unwrap();
        assert_eq!(unix, marker);
        // Every successful location is absolute by construction.
        assert!(marker.path().is_absolute());
    }

    /// A Windows drive-relative root (`C:store`) carries its own drive prefix: joining it
    /// replaces the base instead of appending, so even an explicit absolute working
    /// directory cannot bind it and it would keep depending on that drive's current
    /// directory. The post-join guard refuses it. Compiled only on Windows — unrun in this
    /// Linux sandbox (disclosed in the WI notes; not a native runtime proof).
    #[cfg(windows)]
    #[test]
    fn a_drive_relative_windows_root_is_refused_even_with_an_absolute_anchor() {
        let error = marker_location_for_explicit_root(
            Path::new(r"C:store"),
            Some(Path::new(r"C:\work\dir")),
        )
        .unwrap_err();
        assert_eq!(
            error,
            MarkerLocationError::RootNotAbsoluteAfterAnchoring {
                root: PathBuf::from(r"C:store"),
                dir: PathBuf::from(r"C:\work\dir"),
            }
        );
    }

    /// A rooted-without-drive root (`\store`) has std's join anchor it onto the supplied
    /// drive (`C:\work\dir` + `\store` → `C:\store`): the result is absolute, so it is
    /// accepted — the narrow statement of the guard, which only refuses results that are
    /// still relative. Compiled only on Windows — unrun in this Linux sandbox.
    #[cfg(windows)]
    #[test]
    fn a_rooted_windows_root_anchors_onto_the_supplied_drive_and_stays_absolute() {
        let marker = marker_location_for_explicit_root(
            Path::new(r"\store"),
            Some(Path::new(r"C:\work\dir")),
        )
        .unwrap();
        assert_eq!(marker.kind(), MarkerRootKind::ConfigRoot);
        assert_eq!(
            marker.path(),
            Path::new(r"C:\store")
                .join(RUN_DIR_NAME)
                .join(MARKER_FILE_NAME)
        );
        assert!(marker.path().is_absolute());
    }

    #[test]
    fn a_relative_root_without_a_working_directory_is_refused() {
        let error = marker_location_for_explicit_root(Path::new(REL_ROOT), None).unwrap_err();
        assert_eq!(
            error,
            MarkerLocationError::RelativeRootUnanchored {
                root: PathBuf::from(REL_ROOT),
            }
        );
    }

    #[test]
    fn a_relative_working_directory_cannot_anchor_a_relative_root() {
        let error = marker_location_for_explicit_root(Path::new(REL_ROOT), Some(Path::new(REL_WD)))
            .unwrap_err();
        assert_eq!(
            error,
            MarkerLocationError::RelativeWorkingDirectory {
                dir: PathBuf::from(REL_WD),
            }
        );
    }

    /// An absolute root is used as-is: the working directory is not spliced into it, so the
    /// caller's process cwd cannot influence the location either way.
    #[test]
    fn an_absolute_root_ignores_the_working_directory() {
        let marker =
            marker_location_for_explicit_root(Path::new(ABS_ROOT), Some(Path::new(OTHER_ABS_WD)))
                .unwrap();
        assert_eq!(marker.path(), config_root_marker(ABS_ROOT));
    }

    /// The location depends on the parameters alone: ambient store, runtime and temp
    /// variables change nothing. (The resolver holds the crate's env-test mutex because this
    /// probe mutates process state.)
    #[test]
    fn the_resolver_reads_no_ambient_environment() {
        let _lock = crate::TEST_ENV_MUTEX.lock().unwrap();
        let prior = (
            std::env::var(crate::CONFIG_DIR_ENV).ok(),
            std::env::var("XDG_RUNTIME_DIR").ok(),
            std::env::var("TMPDIR").ok(),
        );
        std::env::set_var(crate::CONFIG_DIR_ENV, "/ambient/config");
        std::env::set_var("XDG_RUNTIME_DIR", "/ambient/runtime");
        std::env::set_var("TMPDIR", "/ambient/tmp");
        let marker = resolve_marker_location(
            Path::new(ALPHA_ROOT),
            ConfigRootProvenance::NonEmptyOverride,
            None,
            None,
        );
        let windows_default = marker_for_windows(
            Path::new(ALPHA_ROOT),
            ConfigRootProvenance::PlatformDefault,
            Some(Path::new(SYNTHETIC_LOCAL)),
            None,
        );
        let (config_dir, runtime_dir, tmpdir) = prior;
        match config_dir {
            Some(v) => std::env::set_var(crate::CONFIG_DIR_ENV, v),
            None => std::env::remove_var(crate::CONFIG_DIR_ENV),
        }
        match runtime_dir {
            Some(v) => std::env::set_var("XDG_RUNTIME_DIR", v),
            None => std::env::remove_var("XDG_RUNTIME_DIR"),
        }
        match tmpdir {
            Some(v) => std::env::set_var("TMPDIR", v),
            None => std::env::remove_var("TMPDIR"),
        }
        assert_eq!(
            marker.unwrap(),
            marker_under_config_root(Path::new(ALPHA_ROOT), None).unwrap()
        );
        assert_eq!(
            windows_default.unwrap().kind(),
            MarkerRootKind::WindowsLocalData
        );
    }

    #[test]
    fn marker_locations_expose_their_root_file_name_and_kind() {
        let marker = marker_location_for_explicit_root(Path::new(EMBED_ROOT), None).unwrap();
        assert_eq!(
            marker.path().file_name(),
            Some(std::ffi::OsStr::new(MARKER_FILE_NAME))
        );
        assert_eq!(Some(marker.root()), marker.path().parent());
        assert_eq!(marker.kind(), MarkerRootKind::ConfigRoot);
    }
}

/// The preparation layer's tests: every fixture is a temp directory this test created, every
/// foreign-ownership or shared-group judgement comes from the existing
/// `owner_only::pretend` seams (never a host account or group probe), and the argv proof is
/// a fake child the test wrote into its own fixture. Nothing here reaches a live cluster,
/// store or host directory.
#[cfg(test)]
mod prepare_tests {
    use super::*;

    /// A fresh fixture: an owned temp dir whose `run/kubectl-no-cache` marker does not exist
    /// yet, resolved with the explicit-root constructor — no ambient lookups.
    fn fixture() -> (tempfile::TempDir, MarkerLocation) {
        let dir = tempfile::tempdir().unwrap();
        let location = marker_location_for_explicit_root(dir.path(), None).unwrap();
        (dir, location)
    }

    /// The mode of an existing entry, where a mode exists.
    #[cfg(unix)]
    fn unix_mode(path: &Path) -> u32 {
        use std::os::unix::fs::PermissionsExt;
        std::fs::symlink_metadata(path)
            .unwrap()
            .permissions()
            .mode()
            & 0o7777
    }

    /// A fake child the test wrote into its own fixture: a shell script that prints every
    /// argument, then the `PATH` it was given, into `$ARGV_OUT`.
    #[cfg(unix)]
    fn write_argv_fake_child(dir: &Path, name: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let path = dir.join(name);
        std::fs::write(
            &path,
            "#!/bin/sh\n{\n  for a in \"$@\"; do printf '%s\\n' \"$a\"; done\n  \
             printf '%s\\n' \"PATH=$PATH\"\n} > \"$ARGV_OUT\"\nprintf '%s\\n' \
             \"fake-child-stderr\" >&2\n",
        )
        .unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    /// Retry transient `ETXTBSY` (`ExecutableFileBusy`) when spawning a freshly
    /// written shell-script fixture under parallel Linux test execution.
    #[cfg(unix)]
    fn run_fake_child(command: &mut std::process::Command) -> std::process::Output {
        for attempt in 0..25 {
            match command.output() {
                Ok(output) => return output,
                Err(err)
                    if err.kind() == std::io::ErrorKind::ExecutableFileBusy && attempt < 24 =>
                {
                    std::thread::sleep(std::time::Duration::from_millis(5));
                }
                Err(err) => panic!("the fake child runs: {err}"),
            }
        }
        unreachable!("loop returns or panics on attempt 24")
    }

    /// A fresh preparation creates the marker: an empty, owner-only, singly linked ordinary
    /// file under a private root — and closes its creation handle.
    #[test]
    fn a_fresh_marker_is_created_empty_private_and_singly_linked() {
        let (_dir, location) = fixture();
        let prepared = prepare_marker(&location).unwrap();
        assert_eq!(prepared.path(), location.path());
        let meta = std::fs::symlink_metadata(prepared.path()).unwrap();
        assert!(meta.file_type().is_file(), "an ordinary file");
        assert_eq!(meta.len(), 0, "empty");
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            assert_eq!(meta.nlink(), 1, "singly linked");
            assert_eq!(unix_mode(prepared.path()), 0o600, "owner-only");
            assert_eq!(unix_mode(prepared.root()), 0o700, "a private root");
        }
        validate_existing_marker(prepared.path()).unwrap();
    }

    /// A second preparation validates the marker that is already there — the same file,
    /// byte for byte and (Unix) the same inode — never a replacement.
    #[test]
    fn a_second_prepare_validates_the_same_file() {
        let (_dir, location) = fixture();
        let first = prepare_marker(&location).unwrap();
        #[cfg(unix)]
        let before = {
            use std::os::unix::fs::MetadataExt;
            let meta = std::fs::symlink_metadata(first.path()).unwrap();
            (meta.dev(), meta.ino())
        };
        drop(first);
        let second = prepare_marker(&location).unwrap();
        assert_eq!(second.path(), location.path());
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let meta = std::fs::symlink_metadata(second.path()).unwrap();
            assert_eq!(
                (meta.dev(), meta.ino()),
                before,
                "the same file, not a new one"
            );
        }
        assert_eq!(std::fs::read(second.path()).unwrap(), b"");
    }

    /// The marker is retained: dropping the prepared handle (and the creation handle before
    /// it) leaves the file there, empty and private. There is no cleanup path at all.
    #[test]
    fn the_marker_outlives_the_prepared_handle_and_the_creation_handle() {
        let (_dir, location) = fixture();
        let path = location.path().to_path_buf();
        drop(prepare_marker(&location).unwrap());
        let meta = std::fs::symlink_metadata(&path).unwrap();
        assert!(meta.file_type().is_file());
        assert_eq!(meta.len(), 0);
        #[cfg(unix)]
        assert_eq!(unix_mode(&path), 0o600);
        validate_existing_marker(&path).unwrap();
    }

    /// Every directory missing below the trusted base is created privately — 0700 on Unix,
    /// the owner-only DACL on Windows — and rechecked.
    #[test]
    fn the_missing_managed_chain_is_created_private() {
        let (dir, _) = fixture();
        let location =
            marker_location_for_explicit_root(dir.path().join("a").join("b").as_path(), None)
                .unwrap();
        let prepared = prepare_marker(&location).unwrap();
        let mut at = dir.path().to_path_buf();
        for part in ["a", "b", "run"] {
            at.push(part);
            let meta = std::fs::symlink_metadata(&at).unwrap();
            assert!(meta.is_dir(), "{at:?}");
            #[cfg(unix)]
            assert_eq!(unix_mode(&at), 0o700, "{at:?}");
            assert!(
                crate::owner_only::control(&at).unwrap().is_private(),
                "{at:?} is this account's alone"
            );
        }
        assert!(prepared.path().is_file());
    }

    /// An existing root is accepted as it stands when the control predicates read it as this
    /// account's alone — even when others may read it — and left untouched.
    #[test]
    fn an_existing_readable_root_this_account_owns_is_accepted_unchanged() {
        let (dir, _) = fixture();
        let root = dir.path().join("run");
        std::fs::create_dir(&root).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let location = marker_location_for_explicit_root(dir.path(), None).unwrap();
        assert_eq!(location.root(), root);
        prepare_marker(&location).unwrap();
        assert!(location.path().is_file());
        #[cfg(unix)]
        assert_eq!(unix_mode(&root), 0o755, "never repaired, never tightened");
    }

    /// A file at the marker path is refused: a directory must never be created through it,
    /// and the file must never be replaced. (`--cache-dir` points at an ordinary file, so
    /// the refusal is what keeps the cache closed.)
    #[test]
    fn a_nonempty_file_at_the_marker_path_is_refused_unreplaced() {
        let (_dir, location) = fixture();
        std::fs::create_dir(location.root()).unwrap();
        std::fs::write(location.path(), b"legacy bytes").unwrap();
        let error = prepare_marker(&location).unwrap_err();
        assert!(matches!(
            error,
            MarkerPrepareError::InvalidMarker {
                problem: MarkerProblem::NotEmpty { len: 12 },
                ..
            }
        ));
        assert_eq!(
            std::fs::read(location.path()).unwrap(),
            b"legacy bytes",
            "never truncated, never replaced"
        );
        assert!(!location.root().join("kubectl-no-cache").is_dir());
    }

    /// A directory at the marker path is refused as it stands: never removed, never replaced
    /// by the file.
    #[test]
    fn a_directory_at_the_marker_path_is_refused_unremoved() {
        let (_dir, location) = fixture();
        std::fs::create_dir(location.root()).unwrap();
        std::fs::create_dir(location.path()).unwrap();
        let error = prepare_marker(&location).unwrap_err();
        assert!(matches!(
            error,
            MarkerPrepareError::InvalidMarker {
                problem: MarkerProblem::Directory,
                ..
            }
        ));
        assert!(location.path().is_dir(), "still a directory, untouched");
        assert_eq!(
            std::fs::read_dir(location.path()).unwrap().count(),
            0,
            "nothing was written into it"
        );
    }

    /// A hard link anywhere makes the entry refuse: another name could outlive a deletion of
    /// this one. Both entries are left exactly as they were.
    #[test]
    fn a_multiply_linked_marker_is_refused_unreplaced() {
        let (_dir, location) = fixture();
        std::fs::create_dir(location.root()).unwrap();
        std::fs::write(location.path(), b"").unwrap();
        let twin = location.root().join("twin");
        std::fs::hard_link(location.path(), &twin).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            assert_eq!(
                std::fs::symlink_metadata(location.path()).unwrap().nlink(),
                2,
                "the test's premise"
            );
        }
        let error = prepare_marker(&location).unwrap_err();
        assert!(matches!(
            error,
            MarkerPrepareError::InvalidMarker {
                problem: MarkerProblem::MultipleLinks { links: 2 },
                ..
            }
        ));
        assert!(location.path().is_file());
        assert!(twin.is_file(), "neither entry was touched");
    }

    /// A symlink at the marker path is refused without being followed, and left in place:
    /// its target is not touched and no file is created anywhere.
    #[cfg(unix)]
    #[test]
    fn a_symlink_marker_is_refused_without_following() {
        let (dir, location) = fixture();
        std::fs::create_dir(location.root()).unwrap();
        let target = dir.path().join("target");
        std::fs::write(&target, b"").unwrap();
        {
            use std::os::unix::fs::symlink;
            symlink(&target, location.path()).unwrap();
        }
        let error = prepare_marker(&location).unwrap_err();
        assert!(matches!(
            error,
            MarkerPrepareError::InvalidMarker {
                problem: MarkerProblem::Symlink,
                ..
            }
        ));
        assert!(
            std::fs::symlink_metadata(location.path())
                .unwrap()
                .file_type()
                .is_symlink(),
            "the link is still the link"
        );
        assert_eq!(
            std::fs::read(&target).unwrap(),
            b"",
            "the target is untouched"
        );
    }

    /// A special file (a FIFO) is refused as it stands.
    #[cfg(unix)]
    #[test]
    fn a_fifo_marker_is_refused_unremoved() {
        use std::ffi::CString;
        use std::os::unix::ffi::OsStrExt;
        use std::os::unix::fs::FileTypeExt;
        let (_dir, location) = fixture();
        std::fs::create_dir(location.root()).unwrap();
        let path = location.path().to_path_buf();
        // mkfifo takes a NUL-terminated C string: the fixture path is checked and owned
        // for the whole call, and the raw pointer is used only inside it.
        let c_path = CString::new(path.as_os_str().as_bytes())
            .expect("a fixture path holds no interior NUL");
        // SAFETY: `c_path` is a valid NUL-terminated path into this test's own fixture and
        // outlives the call; mkfifo itself has no preconditions and creates the FIFO.
        let made = unsafe { libc::mkfifo(c_path.as_ptr(), 0o600) };
        assert_eq!(made, 0, "mkfifo in the fixture");
        let error = prepare_marker(&location).unwrap_err();
        assert!(matches!(
            error,
            MarkerPrepareError::InvalidMarker {
                problem: MarkerProblem::SpecialFile,
                ..
            }
        ));
        assert!(
            std::fs::symlink_metadata(&path)
                .unwrap()
                .file_type()
                .is_fifo(),
            "still the FIFO it was"
        );
    }

    /// Another account's marker (the existing test seam, on the test's own file) is refused
    /// as it stands.
    #[test]
    fn a_foreign_owned_marker_is_refused_by_the_seam() {
        let (_dir, location) = fixture();
        std::fs::create_dir(location.root()).unwrap();
        std::fs::write(location.path(), b"").unwrap();
        let _foreign = crate::owner_only::pretend::foreign_owner(location.path());
        let error = prepare_marker(&location).unwrap_err();
        assert!(matches!(
            error,
            MarkerPrepareError::InvalidMarker {
                problem: MarkerProblem::ForeignOwner,
                ..
            }
        ));
        assert!(location.path().is_file(), "untouched");
    }

    /// A group-writable marker counts as written-by-others exactly when the group is not
    /// this account's own private group — a judgement that reads the account database, so
    /// the fixture pins it with the existing pretend-group seam and no host probe.
    #[cfg(unix)]
    #[test]
    fn a_group_writable_marker_is_refused_unless_the_group_is_this_accounts_own() {
        use std::os::unix::fs::PermissionsExt;
        let (_dir, location) = fixture();
        std::fs::create_dir(location.root()).unwrap();
        std::fs::write(location.path(), b"").unwrap();
        std::fs::set_permissions(location.path(), std::fs::Permissions::from_mode(0o660)).unwrap();
        {
            let _shared = crate::owner_only::pretend::group_alone(false);
            let error = prepare_marker(&location).unwrap_err();
            assert!(matches!(
                error,
                MarkerPrepareError::InvalidMarker {
                    problem: MarkerProblem::WritableByOthers,
                    ..
                }
            ));
            assert_eq!(unix_mode(location.path()), 0o660, "never chmod-repaired");
        }
        {
            let _alone = crate::owner_only::pretend::group_alone(true);
            prepare_marker(&location).unwrap();
            assert_eq!(unix_mode(location.path()), 0o660, "accepted as it stands");
        }
        std::fs::set_permissions(location.path(), std::fs::Permissions::from_mode(0o602)).unwrap();
        {
            let _alone = crate::owner_only::pretend::group_alone(true);
            let error = prepare_marker(&location).unwrap_err();
            assert!(matches!(
                error,
                MarkerPrepareError::InvalidMarker {
                    problem: MarkerProblem::WritableByOthers,
                    ..
                }
            ));
            assert_eq!(
                unix_mode(location.path()),
                0o602,
                "others' write bit, whatever the group"
            );
        }
    }

    /// A symlink at any managed chain component is refused without being followed, and the
    /// link is left in place.
    #[cfg(unix)]
    #[test]
    fn a_symlinked_chain_component_is_refused_without_following() {
        let (dir, _) = fixture();
        let real = dir.path().join("real");
        std::fs::create_dir(&real).unwrap();
        let link = dir.path().join("link");
        {
            use std::os::unix::fs::symlink;
            symlink(&real, &link).unwrap();
        }
        let location =
            marker_location_for_explicit_root(dir.path().join("link").as_path(), None).unwrap();
        let error = prepare_marker(&location).unwrap_err();
        assert!(matches!(
            error,
            MarkerPrepareError::UnsafeManagedEntry {
                problem: ManagedEntryProblem::Symlink,
                ..
            }
        ));
        assert!(
            std::fs::symlink_metadata(&link)
                .unwrap()
                .file_type()
                .is_symlink(),
            "the link is still the link"
        );
        assert!(!location.path().exists(), "nothing was created through it");
    }

    /// A trusted base another account owns (the test seam, on the test's own fixture) is
    /// refused, and nothing is created under it.
    #[test]
    fn a_foreign_trusted_base_is_refused_and_nothing_is_created_under_it() {
        let (dir, _) = fixture();
        let _foreign = crate::owner_only::pretend::foreign_owner(dir.path());
        let location = marker_location_for_explicit_root(dir.path(), None).unwrap();
        let error = prepare_marker(&location).unwrap_err();
        assert!(matches!(
            error,
            MarkerPrepareError::UnsafeManagedEntry {
                problem: ManagedEntryProblem::NotPrivate { .. },
                ..
            }
        ));
        assert!(
            !location.root().exists(),
            "nothing created under the refused base"
        );
    }

    /// A group-writable trusted base is refused exactly when the group is shared (the
    /// pretend-group seam), and its mode is left as it was.
    #[cfg(unix)]
    #[test]
    fn a_shared_group_writable_trusted_base_is_refused_unhealed() {
        use std::os::unix::fs::PermissionsExt;
        let (dir, _) = fixture();
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o770)).unwrap();
        let location = marker_location_for_explicit_root(dir.path(), None).unwrap();
        {
            let _shared = crate::owner_only::pretend::group_alone(false);
            let error = prepare_marker(&location).unwrap_err();
            assert!(matches!(
                error,
                MarkerPrepareError::UnsafeManagedEntry {
                    problem: ManagedEntryProblem::NotPrivate { .. },
                    ..
                }
            ));
        }
        assert_eq!(unix_mode(dir.path()), 0o770, "never healed");
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    }

    /// A `..` in the managed chain is refused outright — there is no lexical collapse of
    /// `..` through symlinks — and nothing at all is touched.
    #[test]
    fn a_parent_dir_component_in_the_chain_is_refused_untouched() {
        let (dir, _) = fixture();
        let root = dir.path().join("sub").join("..").join("run");
        let location = marker_location_for_explicit_root(root.parent().unwrap(), None).unwrap();
        let error = prepare_marker(&location).unwrap_err();
        assert!(matches!(
            error,
            MarkerPrepareError::ParentDirComponent { .. }
        ));
        assert_eq!(
            std::fs::read_dir(dir.path()).unwrap().count(),
            0,
            "the fixture is untouched: no `sub`, no `run`, nothing"
        );
    }

    /// A file sitting where a managed root belongs is refused, and the marker is never
    /// created anywhere.
    #[test]
    fn a_file_at_a_managed_root_is_refused() {
        let (dir, _) = fixture();
        let root = dir.path().join("run");
        std::fs::write(&root, b"occupied").unwrap();
        let location = marker_location_for_explicit_root(dir.path(), None).unwrap();
        assert_eq!(location.root(), root);
        let error = prepare_marker(&location).unwrap_err();
        assert!(matches!(
            error,
            MarkerPrepareError::UnsafeManagedEntry {
                problem: ManagedEntryProblem::NotADirectory,
                ..
            }
        ));
        assert_eq!(std::fs::read(&root).unwrap(), b"occupied", "untouched");
    }

    /// A root this account can no longer write into refuses the marker's creation — the
    /// error is typed, and the root is left exactly as it was.
    #[cfg(unix)]
    #[test]
    fn an_unwritable_root_refuses_creation_without_mutation() {
        let (_dir, location) = fixture();
        std::fs::create_dir(location.root()).unwrap();
        let _locked = crate::owner_only::testing::ModeGuard::set(location.root(), 0o555);
        let error = prepare_marker(&location).unwrap_err();
        assert!(matches!(
            error,
            MarkerPrepareError::CreateMarker { source, .. }
                if source.kind() == std::io::ErrorKind::PermissionDenied
        ));
        assert_eq!(unix_mode(location.root()), 0o555, "unchanged");
        assert!(!location.path().exists(), "nothing appeared");
    }

    /// Concurrent first creators leave exactly one valid marker: every creator validates
    /// whatever safely appeared, and none removes or replaces it.
    #[test]
    fn concurrent_first_creators_leave_one_valid_marker() {
        let (_dir, location) = fixture();
        let path = location.path().to_path_buf();
        let results: Vec<Result<PreparedMarker, MarkerPrepareError>> =
            std::thread::scope(|scope| {
                let handles: Vec<_> = (0..8)
                    .map(|_| scope.spawn(|| prepare_marker(&location)))
                    .collect();
                handles.into_iter().map(|h| h.join().unwrap()).collect()
            });
        for prepared in results {
            assert_eq!(prepared.unwrap().path(), path);
        }
        validate_existing_marker(&path).unwrap();
        assert_eq!(std::fs::metadata(&path).unwrap().len(), 0);
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let meta = std::fs::symlink_metadata(&path).unwrap();
            assert_eq!(meta.nlink(), 1);
            assert_eq!(unix_mode(&path), 0o600);
        }
        // The settled marker keeps validating under the same race: eight more prepares all
        // reuse the file that is there.
        let again: Vec<Result<PreparedMarker, MarkerPrepareError>> = std::thread::scope(|scope| {
            let handles: Vec<_> = (0..8)
                .map(|_| scope.spawn(|| prepare_marker(&location)))
                .collect();
            handles.into_iter().map(|h| h.join().unwrap()).collect()
        });
        for prepared in again {
            assert_eq!(prepared.unwrap().path(), path);
        }
        assert_eq!(std::fs::metadata(&path).unwrap().len(), 0);
    }

    /// The prepared handle is only the non-secret stable path: absolute and nonempty, from
    /// the explicit root, independent of any ambient environment — and it names the declared
    /// managed base it hangs from.
    #[test]
    fn a_prepared_marker_exposes_one_absolute_nonempty_path() {
        let (dir, location) = fixture();
        assert_eq!(
            location.base(),
            dir.path(),
            "the declared base is the explicit root"
        );
        let prepared = prepare_marker(&location).unwrap();
        assert!(prepared.path().is_absolute());
        assert!(!prepared.path().as_os_str().is_empty());
        assert_eq!(prepared.root(), dir.path().join("run"));
        assert_eq!(prepared.base(), dir.path());
        assert_eq!(prepared.kind(), MarkerRootKind::ConfigRoot);
    }

    /// When the declared base itself is missing, the anchor is the nearest existing entry
    /// above it — judged once — and the missing tail, the base included, is created privately
    /// beneath it. Nothing above that anchor is ever inspected.
    #[test]
    fn a_missing_declared_base_creates_its_tail_under_the_nearest_existing_anchor() {
        let (dir, _) = fixture();
        let location =
            marker_location_for_explicit_root(dir.path().join("cfg").as_path(), None).unwrap();
        assert_eq!(location.base(), dir.path().join("cfg"));
        let prepared = prepare_marker(&location).unwrap();
        assert_eq!(prepared.base(), dir.path().join("cfg"));
        assert!(prepared.path().is_file());
        #[cfg(unix)]
        assert_eq!(
            unix_mode(&dir.path().join("cfg")),
            0o700,
            "the base was created privately"
        );
    }

    /// The decorator keeps the SAME configured command: args, a `PATH` sentinel, the
    /// working directory and piped streams are all configured BEFORE the decoration, and
    /// the child gains exactly one explicit, nonempty `--cache-dir` pair with the marker's
    /// absolute path. The proof is a fake child's own argv, printed from the fixture.
    #[cfg(unix)]
    #[test]
    fn a_preconfigured_command_is_decorated_in_place_keeping_everything() {
        let (dir, location) = fixture();
        let prepared = prepare_marker(&location).unwrap();
        let child = write_argv_fake_child(dir.path(), "fake-child");
        let out = dir.path().join("argv.out");
        let elsewhere = tempfile::tempdir().unwrap();
        // Everything is configured BEFORE the decoration: args, a PATH sentinel, the working
        // directory, piped streams. The decoration may only add the stamp.
        let mut command = std::process::Command::new(&child);
        command
            .args(["--kubeconfig", "k.yaml"])
            .env("ARGV_OUT", &out)
            .env("PATH", "/core-tools/bin")
            .current_dir(elsewhere.path())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());
        prepared
            .decorate(&mut command)
            .expect("clean arguments decorate");
        let output = run_fake_child(&mut command);
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let argv = std::fs::read_to_string(&out).unwrap();
        let lines: Vec<&str> = argv.lines().collect();
        assert_eq!(
            lines,
            vec![
                "--kubeconfig",
                "k.yaml",
                "--cache-dir",
                prepared.path().to_str().unwrap(),
                "PATH=/core-tools/bin",
            ],
            "args, env sentinel and cwd survive; exactly one explicit cache pair added"
        );
        assert_eq!(lines.iter().filter(|l| **l == "--cache-dir").count(), 1);
        // The piped stderr configured before the decoration carried the child's output:
        // the preconfigured stream setting was honored, not rebuilt.
        assert!(
            String::from_utf8_lossy(&output.stderr).contains("fake-child-stderr"),
            "{:?}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    /// The same configured command cannot be stamped twice: the second decoration reads the
    /// first stamp off the command as it stands and refuses, typed, appending nothing — the
    /// child later runs with exactly one stamp and otherwise unchanged argv.
    #[cfg(unix)]
    #[test]
    fn the_same_command_cannot_be_decorated_twice_and_a_refusal_appends_nothing() {
        let (dir, location) = fixture();
        let prepared = prepare_marker(&location).unwrap();
        let child = write_argv_fake_child(dir.path(), "fake-child");
        let out = dir.path().join("argv.out");
        let mut command = std::process::Command::new(&child);
        command
            .args(["--kubeconfig", "k.yaml"])
            .env("ARGV_OUT", &out)
            .env("PATH", "/core-tools/bin");
        prepared
            .decorate(&mut command)
            .expect("the first decoration is clean");
        let error = prepared.decorate(&mut command).unwrap_err();
        assert!(matches!(
            error,
            CommandDecorationError::DuplicateCacheFlag { .. }
        ));
        let output = run_fake_child(&mut command);
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let argv = std::fs::read_to_string(&out).unwrap();
        let lines: Vec<&str> = argv.lines().collect();
        assert_eq!(
            lines,
            vec![
                "--kubeconfig",
                "k.yaml",
                "--cache-dir",
                prepared.path().to_str().unwrap(),
                "PATH=/core-tools/bin",
            ],
            "the refused second stamp appended nothing"
        );
        assert_eq!(lines.iter().filter(|l| **l == "--cache-dir").count(), 1);
    }

    /// The factory builds the stamped command for the caller-chosen binary — here the
    /// fixture's fake child standing in for a custom-resolved kubectl.
    #[cfg(unix)]
    #[test]
    fn the_factory_builds_the_stamped_command_for_a_chosen_binary() {
        let (dir, location) = fixture();
        let prepared = prepare_marker(&location).unwrap();
        let child = write_argv_fake_child(dir.path(), "fake-child");
        let out = dir.path().join("argv.out");
        let mut command = prepared.command(&child);
        command.env("ARGV_OUT", &out).env("PATH", "/core-tools/bin");
        let output = run_fake_child(&mut command);
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let argv = std::fs::read_to_string(&out).unwrap();
        let lines: Vec<&str> = argv.lines().collect();
        assert_eq!(
            lines,
            vec![
                "--cache-dir",
                prepared.path().to_str().unwrap(),
                "PATH=/core-tools/bin",
            ],
            "exactly the stamp: no fallback arguments, no empty cache path"
        );
    }

    /// A relative explicit root is anchored to its working directory before any command
    /// exists, so the stamped path stays the absolute anchored one even when the command
    /// runs with another `current_dir`.
    #[cfg(unix)]
    #[test]
    fn a_stamped_cache_dir_does_not_depend_on_the_commands_current_dir() {
        let dir = tempfile::tempdir().unwrap();
        let work = tempfile::tempdir().unwrap();
        let elsewhere = tempfile::tempdir().unwrap();
        let location =
            marker_location_for_explicit_root(Path::new("stores/rel"), Some(work.path())).unwrap();
        let prepared = prepare_marker(&location).unwrap();
        assert_eq!(
            prepared.path(),
            work.path()
                .join("stores")
                .join("rel")
                .join("run")
                .join("kubectl-no-cache"),
            "anchored at preparation, before any command exists"
        );
        let child = write_argv_fake_child(dir.path(), "fake-child");
        let out = dir.path().join("argv.out");
        // The command's working directory is configured BEFORE the decoration: the stamp
        // must not depend on it.
        let mut command = std::process::Command::new(&child);
        command.env("ARGV_OUT", &out).current_dir(elsewhere.path());
        prepared
            .decorate(&mut command)
            .expect("clean arguments decorate");
        let output = run_fake_child(&mut command);
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let argv = std::fs::read_to_string(&out).unwrap();
        let lines: Vec<&str> = argv.lines().collect();
        assert!(
            lines.contains(&prepared.path().to_str().unwrap()),
            "the child saw the absolute anchored path, current_dir notwithstanding: {lines:?}"
        );
        assert!(
            !lines.contains(&elsewhere.path().to_str().unwrap()),
            "no path resolved against the command's own current_dir: {lines:?}"
        );
    }

    /// The only command construction sits behind a preparation that succeeded: an unsafe
    /// entry at the marker path refuses, and nothing spawns — the fake child never runs.
    #[cfg(unix)]
    #[test]
    fn a_preparation_failure_launches_nothing() {
        let (dir, location) = fixture();
        std::fs::create_dir(location.root()).unwrap();
        std::fs::create_dir(location.path()).unwrap();
        // The launch helper a managed site would write: prepare, then build and run — the
        // `?` is the whole fail-closed story.
        let launch =
            |location: &MarkerLocation| -> Result<std::process::Output, MarkerPrepareError> {
                let prepared = prepare_marker(location)?;
                let child = write_argv_fake_child(dir.path(), "fake-child");
                let mut command = prepared.command(&child);
                command.env("ARGV_OUT", dir.path().join("argv.out"));
                Ok(run_fake_child(&mut command))
            };
        let error = launch(&location).unwrap_err();
        assert!(matches!(
            error,
            MarkerPrepareError::InvalidMarker {
                problem: MarkerProblem::Directory,
                ..
            }
        ));
        assert!(!dir.path().join("argv.out").exists(), "the child never ran");
        assert!(location.path().is_dir(), "the unsafe entry is untouched");
        assert_eq!(std::fs::read_dir(location.path()).unwrap().count(), 0);
    }

    /// The legacy process-env adapter collapses an absent and an empty `APPRAFTER_CONFIG_DIR`
    /// exactly like `config_root_from_override` does, and uses a non-empty one verbatim.
    /// (The platform-default branch is the Unix one here; the Windows policy's own adapter
    /// run is identified separately below.)
    #[cfg(not(windows))]
    #[test]
    fn the_legacy_adapter_collapses_the_override_like_the_cli() {
        let default_root = Path::new("/stores/alpha");
        let absent =
            marker_location_for_legacy_process_env(default_root, None, None, None).unwrap();
        let empty =
            marker_location_for_legacy_process_env(default_root, Some(""), None, None).unwrap();
        assert_eq!(
            absent, empty,
            "an empty override resolves like an absent one"
        );
        assert_eq!(
            absent.path(),
            Path::new("/stores/alpha/run/kubectl-no-cache")
        );
        let overridden = marker_location_for_legacy_process_env(
            default_root,
            Some("/stores/custom"),
            None,
            None,
        )
        .unwrap();
        assert_eq!(
            overridden.path(),
            Path::new("/stores/custom/run/kubectl-no-cache")
        );
        // A relative override is anchored to the given working directory, not to the
        // process's current directory.
        let anchored = marker_location_for_legacy_process_env(
            default_root,
            Some("stores/rel"),
            None,
            Some(Path::new("/work/dir")),
        )
        .unwrap();
        assert_eq!(
            anchored.path(),
            Path::new("/work/dir/stores/rel/run/kubectl-no-cache"),
        );
    }

    /// The decorator refuses, typed and before any append, a command that already carries
    /// the cache flag — `--cache-dir` or its `=` spelling — or a standalone `--` (after
    /// which kubectl reads payload, not global flags). The SAME preconfigured command —
    /// env sentinel and working directory included — is run after each refused decoration:
    /// its argv shows exactly what the caller configured and no stamp, the proof that the
    /// refusal appended and rebuilt nothing. A clean command still decorates, and the
    /// marker is untouched by the refusals.
    #[cfg(unix)]
    #[test]
    fn the_decorator_refuses_duplicate_equal_syntax_and_delimiter_commands_in_place() {
        let (dir, location) = fixture();
        let prepared = prepare_marker(&location).unwrap();
        let child = write_argv_fake_child(dir.path(), "fake-child");
        let out = dir.path().join("argv.out");
        let expected_without_stamp = |extra: &[&'static str]| -> Vec<&'static str> {
            let mut lines: Vec<&'static str> = extra.to_vec();
            lines.push("PATH=/core-tools/bin");
            lines
        };
        for bad in ["--cache-dir", "--cache-dir=/somewhere/else"] {
            let mut command = std::process::Command::new(&child);
            command
                .arg(bad)
                .env("ARGV_OUT", &out)
                .env("PATH", "/core-tools/bin")
                .current_dir(dir.path());
            let error = prepared.decorate(&mut command).unwrap_err();
            assert!(matches!(
                error,
                CommandDecorationError::DuplicateCacheFlag { .. }
            ));
            // The refused decoration appended nothing: the same command runs exactly as
            // the caller configured it, stamp-free.
            let output = run_fake_child(&mut command);
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
            let argv = std::fs::read_to_string(&out).unwrap();
            assert_eq!(
                argv.lines().collect::<Vec<_>>(),
                expected_without_stamp(&[bad]),
                "no stamp was appended by the refused decoration"
            );
        }
        let mut command = std::process::Command::new(&child);
        command
            .args(["get", "pods", "--"])
            .env("ARGV_OUT", &out)
            .env("PATH", "/core-tools/bin")
            .current_dir(dir.path());
        let error = prepared.decorate(&mut command).unwrap_err();
        assert!(matches!(error, CommandDecorationError::PositionalSeparator));
        let output = run_fake_child(&mut command);
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let argv = std::fs::read_to_string(&out).unwrap();
        assert_eq!(
            argv.lines().collect::<Vec<_>>(),
            expected_without_stamp(&["get", "pods", "--"]),
            "no stamp was appended by the refused decoration"
        );
        // A clean command still decorates, and the retained marker is untouched throughout.
        let mut clean = std::process::Command::new(&child);
        clean
            .args(["get", "pods"])
            .env("ARGV_OUT", &out)
            .env("PATH", "/core-tools/bin");
        prepared
            .decorate(&mut clean)
            .expect("clean arguments decorate");
        let output = run_fake_child(&mut clean);
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let argv = std::fs::read_to_string(&out).unwrap();
        let lines: Vec<&str> = argv.lines().collect();
        assert_eq!(
            lines,
            vec![
                "get",
                "pods",
                "--cache-dir",
                prepared.path().to_str().unwrap(),
                "PATH=/core-tools/bin",
            ],
        );
        assert_eq!(std::fs::read(location.path()).unwrap(), b"");
    }

    /// The declared base is the boundary: a world-writable configuration root is refused
    /// even though a private `run` — and the marker itself — already exist below it. Nothing
    /// is changed by the refusal, and the loose base is never healed.
    #[cfg(unix)]
    #[test]
    fn a_world_writable_base_is_refused_even_when_the_run_and_marker_already_exist() {
        let (dir, location) = fixture();
        crate::owner_only::create_dir(location.root()).unwrap();
        drop(prepare_marker(&location).unwrap());
        let _loose = crate::owner_only::testing::ModeGuard::set(dir.path(), 0o706);
        let error = prepare_marker(&location).unwrap_err();
        assert!(matches!(
            error,
            MarkerPrepareError::UnsafeManagedEntry {
                problem: ManagedEntryProblem::NotPrivate { .. },
                ..
            }
        ));
        assert_eq!(unix_mode(location.root()), 0o700, "the run is untouched");
        assert_eq!(
            std::fs::read(location.path()).unwrap(),
            b"",
            "the marker is untouched"
        );
        assert_eq!(unix_mode(dir.path()), 0o706, "never healed");
    }

    /// A symlinked configuration root is a refused base even when its `run` directory
    /// already exists below the target: the base is judged as it stands, never followed,
    /// and nothing above an existing declared base is inspected.
    #[cfg(unix)]
    #[test]
    fn a_symlinked_base_is_refused_even_when_its_run_already_exists() {
        let (dir, _) = fixture();
        let real = dir.path().join("real");
        std::fs::create_dir(&real).unwrap();
        let link = dir.path().join("link");
        {
            use std::os::unix::fs::symlink;
            symlink(&real, &link).unwrap();
        }
        let location = marker_location_for_explicit_root(link.as_path(), None).unwrap();
        assert_eq!(location.base(), link);
        crate::owner_only::create_dir(location.root()).unwrap();
        let error = prepare_marker(&location).unwrap_err();
        assert!(matches!(
            error,
            MarkerPrepareError::UnsafeManagedEntry {
                problem: ManagedEntryProblem::Symlink,
                ..
            }
        ));
        assert!(
            std::fs::symlink_metadata(&link)
                .unwrap()
                .file_type()
                .is_symlink(),
            "the link is still the link"
        );
        assert!(location.root().is_dir(), "the target's run is untouched");
    }

    /// The Windows-shaped managed chain (`<base>/apprafter/run/<tag>`), exercised through
    /// the compiled-everywhere policy function: an interior component that exists but is
    /// unsafe is refused even though the final tag directory below it is private —
    /// existence is not trust, and the declared base is the boundary, not the nearest
    /// private directory.
    #[cfg(unix)]
    #[test]
    fn an_interior_windows_shaped_component_is_refused_despite_a_private_final_tag() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let local = dir.path().join("local");
        crate::owner_only::create_dir(&local).unwrap();
        let location = marker_for_windows(
            Path::new("/stores/alpha"),
            ConfigRootProvenance::PlatformDefault,
            Some(local.as_path()),
            None,
        )
        .unwrap();
        assert_eq!(location.kind(), MarkerRootKind::WindowsLocalData);
        assert_eq!(
            location.base(),
            local,
            "the known folder is the declared base"
        );
        // The whole declared chain exists for real, all of it private.
        let base = location.base().to_path_buf();
        let mut at = base.clone();
        for part in location.root().strip_prefix(&base).unwrap().components() {
            at.push(part);
            crate::owner_only::create_dir(&at).unwrap();
        }
        // The interior `apprafter` segment turns world-writable; the final tag stays private.
        let apprafter = base.join("apprafter");
        std::fs::set_permissions(&apprafter, std::fs::Permissions::from_mode(0o702)).unwrap();
        let error = prepare_marker(&location).unwrap_err();
        assert!(matches!(
            error,
            MarkerPrepareError::UnsafeManagedEntry {
                problem: ManagedEntryProblem::NotPrivate { .. },
                ..
            }
        ));
        assert_eq!(
            unix_mode(&at),
            0o700,
            "the private tag was never reinterpreted as the boundary"
        );
        assert!(!location.path().exists(), "no marker appeared through it");
        std::fs::set_permissions(&apprafter, std::fs::Permissions::from_mode(0o700)).unwrap();

        // The same holds for a link planted at the interior `run` segment, tag and all.
        let run = base.join("apprafter").join("run");
        std::fs::remove_dir(&at).unwrap(); // the tag, the test's own fixture
        std::fs::remove_dir(&run).unwrap();
        let elsewhere = dir.path().join("elsewhere");
        std::fs::create_dir(&elsewhere).unwrap();
        {
            use std::os::unix::fs::symlink;
            symlink(&elsewhere, &run).unwrap();
        }
        let error = prepare_marker(&location).unwrap_err();
        assert!(matches!(
            error,
            MarkerPrepareError::UnsafeManagedEntry {
                problem: ManagedEntryProblem::Symlink,
                ..
            }
        ));
        assert!(
            std::fs::symlink_metadata(&run)
                .unwrap()
                .file_type()
                .is_symlink(),
            "the link is still the link"
        );
        assert!(!location.path().exists());
    }

    /// A base others can read but not write is this account's alone by the existing control
    /// predicates: it passes as it stands, and the declared chain below it is still checked.
    #[test]
    fn an_existing_0755_base_that_nobody_else_can_write_still_passes() {
        #[cfg_attr(not(unix), allow(unused_variables))]
        let (dir, location) = fixture();
        std::fs::create_dir(location.root()).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let prepared = prepare_marker(&location).unwrap();
        assert_eq!(prepared.path(), location.path());
        #[cfg(unix)]
        assert_eq!(
            unix_mode(dir.path()),
            0o755,
            "accepted as it stands, never tightened"
        );
    }

    /// The adapter's Windows platform-default policy: the marker under the machine-local
    /// data dir's store tag; a non-empty override keeps it under the supplied root. Compiled
    /// and run only on Windows — unrun in this Linux sandbox (disclosed, not runtime proof).
    #[cfg(windows)]
    #[test]
    fn the_legacy_adapter_windows_policy_lands_under_the_local_data_dir_or_the_root() {
        let default_root = Path::new(r"C:\stores\alpha");
        let local = Path::new(r"C:\synth\local");
        let defaulted =
            marker_location_for_legacy_process_env(default_root, None, Some(local), None).unwrap();
        assert_eq!(defaulted.kind(), MarkerRootKind::WindowsLocalData);
        // The Known Folder is the declared managed base on the Windows default policy — the
        // boundary every preparation judges — and `apprafter/run/<tag>` hangs below it.
        assert_eq!(
            defaulted.base(),
            Path::new(r"C:\synth\local"),
            "the known folder is the test parent of the managed chain"
        );
        assert_eq!(
            defaulted.root(),
            Path::new(r"C:\synth\local")
                .join("apprafter")
                .join("run")
                .join("f361d9e4"),
        );
        assert_eq!(
            defaulted.path(),
            Path::new(r"C:\synth\local")
                .join("apprafter")
                .join("run")
                .join("f361d9e4")
                .join("kubectl-no-cache"),
        );
        let empty =
            marker_location_for_legacy_process_env(default_root, Some(""), Some(local), None)
                .unwrap();
        assert_eq!(
            empty, defaulted,
            "an empty override collapses to the platform default"
        );
        let overridden = marker_location_for_legacy_process_env(
            default_root,
            Some(r"C:\stores\custom"),
            Some(local),
            None,
        )
        .unwrap();
        assert_eq!(overridden.kind(), MarkerRootKind::ConfigRoot);
        assert_eq!(
            overridden.base(),
            Path::new(r"C:\stores\custom"),
            "a non-empty override's root is its own declared base"
        );
        assert_eq!(
            overridden.path(),
            Path::new(r"C:\stores\custom\run\kubectl-no-cache"),
        );
        let missing_local =
            marker_location_for_legacy_process_env(default_root, None, None, None).unwrap_err();
        assert_eq!(
            missing_local,
            MarkerLocationError::WindowsLocalDataUnavailable,
            "no session, temp or roamed fallback"
        );
    }

    /// Windows twins of the entry refusals that need no privilege to stage: a hard-linked
    /// marker and a directory at the marker path. (Symlink and reparse-point fixtures need
    /// privileges the sandbox cannot grant — identified, not proven here.)
    #[cfg(windows)]
    #[test]
    fn a_multiply_linked_or_directory_marker_is_refused() {
        let (_dir, location) = fixture();
        std::fs::create_dir(location.root()).unwrap();
        std::fs::write(location.path(), b"").unwrap();
        let twin = location.root().join("twin");
        std::fs::hard_link(location.path(), &twin).unwrap();
        let error = prepare_marker(&location).unwrap_err();
        assert!(matches!(
            error,
            MarkerPrepareError::InvalidMarker {
                problem: MarkerProblem::MultipleLinks { links: 2 },
                ..
            }
        ));
        assert!(twin.is_file());

        let (_dir, location) = fixture();
        std::fs::create_dir(location.root()).unwrap();
        std::fs::create_dir(location.path()).unwrap();
        let error = prepare_marker(&location).unwrap_err();
        assert!(matches!(
            error,
            MarkerPrepareError::InvalidMarker {
                problem: MarkerProblem::Directory,
                ..
            }
        ));
        assert!(location.path().is_dir());
    }

    /// The decorated command carries exactly one explicit `--cache-dir` on Windows too, and
    /// the chosen binary is whatever the caller named. Compiled and run only on Windows —
    /// unrun in this Linux sandbox.
    #[cfg(windows)]
    #[test]
    fn a_decorated_command_stamps_the_cache_dir_once() {
        let (_dir, location) = fixture();
        let prepared = prepare_marker(&location).unwrap();
        let mut command = std::process::Command::new("cmd");
        command.args(["/d", "/q", "/c", "echo", "marker-stamp"]);
        prepared
            .decorate(&mut command)
            .expect("plain arguments decorate");
        command.stdout(std::process::Stdio::piped());
        let output = command.output().expect("cmd runs");
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert_eq!(stdout.matches("--cache-dir").count(), 1, "{stdout}");
        assert!(
            stdout.contains(prepared.path().to_str().unwrap()),
            "{stdout}"
        );
    }
}
