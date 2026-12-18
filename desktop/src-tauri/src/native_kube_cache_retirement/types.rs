// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The retirement's verdict and refusal types (WI-864, ADR 0072): what one call did,
//! why an entry was refused, and how far a stopped call got. The failure contracts are
//! the honest ones the ADR demands: a preflight stop means nothing was DELETED (an
//! `EnsureTombstone` call may nonetheless have created its own file before failing, and
//! that file stands — never removed), and a swept stop means the removed count is exact
//! while retirement did NOT confirm a valid retained tombstone (the path may hold the
//! file a late collision left, or the unconfirmed marker this call created — neither is
//! ever cleaned up or replaced by this leaf). Modes are never healed anywhere.

use std::io;
use std::path::{Path, PathBuf};

use cli_core::kubectl_cache::{MarkerProblem, MarkerValidateError};

/// What the caller wants when the exact legacy path has nothing on it: an unused
/// fallback need not be created; the current runtime's path may still get its tombstone
/// once its prepared chain is judged.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MissingLegacyPath {
    /// Leave it absent: nothing is created, nothing is touched.
    LeaveAbsent,
    /// Ensure the retained tombstone exclusively; a missing managed chain fails
    /// explicitly — retirement never conjures directories.
    EnsureTombstone,
}

/// What one retirement call did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Retirement {
    /// A valid tombstone was already at the path: accepted untouched (idempotent).
    AlreadyRetired,
    /// Nothing was at the path and nothing was created ([`MissingLegacyPath::LeaveAbsent`]).
    Absent,
    /// The cache was swept (`removed` files, the exact count), the emptied root removed,
    /// and the retained empty owner-only tombstone created at the same path.
    Retired { removed: usize },
    /// Nothing was at the path and the tombstone was ensured ([`MissingLegacyPath::EnsureTombstone`]).
    TombstoneEnsured,
}

/// Why an entry was refused, typed: every judgement is no-follow, nothing healed — the
/// entry stands exactly as it was, whatever its kinds and modes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EntryRefusal {
    /// Not the exact declared boundary: relative, a `..` component in the base or the
    /// root, the base itself, or anything the base does not prefix. (Rust's components
    /// normalize interior `.` segments away, so such spellings never reach this leaf.)
    NotUnderBase,
    /// A symbolic link: never followed, never canonicalized through.
    Symlink,
    /// A Windows reparse point (a junction or another tagged reparse).
    ReparsePoint,
    /// A directory was required; the entry is something else.
    NotADirectory,
    /// A special file (a FIFO, a socket, a device), not an ordinary file.
    SpecialFile,
    /// Another account owns it, as [`cli_core::owner_only::control`] reads the owner.
    ForeignOwner,
    /// Another account may write it, as `control` reads the mode or DACL.
    WritableByOthers,
    /// A legacy-tree directory is this account's but wider than owner-only (Unix mode
    /// with group/other bits, or a Windows DACL that is not owner-only).
    WiderThanOwnerOnly { mode: Option<u32> },
    /// A regular file carries more than one link: another name could outlive the sweep.
    MultipleLinks { links: u64 },
    /// A regular file is world-writable (Unix other-write bits); kubectl's native `0660`
    /// group-write inside a private owner-only parent is not this.
    #[cfg_attr(not(unix), allow(dead_code))] // the mode reading is std-Unix
    WorldWritable { mode: Option<u32> },
    /// Entries reappeared in the emptied directory before its removal — the concurrent
    /// repopulation the ADR names. It stands; nothing is retried.
    RootRepopulated,
    /// Something took the path between the emptied root's removal and the tombstone's
    /// exclusive creation — the late collision the ADR names: never validated away,
    /// replaced or retried.
    LateCollision,
}

/// Why a retirement stopped, naming the path that stopped it. A refused entry stands
/// exactly as it was. Every sweep-phase stop — a refusal, an OS failure, a vanished
/// entry or directory included — means retirement did not confirm a valid retained
/// tombstone at the path.
#[derive(Debug)]
pub enum StopReason {
    /// An entry was refused ([`EntryRefusal`]).
    Refused { path: PathBuf, why: EntryRefusal },
    /// The OS failed the call at this path — an entry or directory that vanished inside
    /// the destructive phase names itself here, exactly.
    Io { path: PathBuf, source: io::Error },
    /// The tombstone created here did not revalidate (it should be impossible); the
    /// file at the path stands as created, never repaired, truncated or removed.
    InvalidTombstone {
        path: PathBuf,
        problem: MarkerProblem,
    },
}

/// How far a retirement got before it stopped: a preflight stop deletes nothing; a
/// swept stop reports the exact `removed` file count. A valid retained tombstone is
/// confirmed by [`Retirement::AlreadyRetired`] (the strict validator accepted the one
/// that was already there), [`Retirement::Retired`] and
/// [`Retirement::TombstoneEnsured`] — no other outcome does.
#[derive(Debug)]
pub enum RetirementStop {
    /// Refused or failed at or before the preflight: nothing was deleted anywhere. (An
    /// `EnsureTombstone` call may have created its own file before failing — that file
    /// stands exactly as created, never removed.)
    Preflight(StopReason),
    /// The sweep or a later phase stopped; `removed` files were already gone, and
    /// retirement did not confirm a valid retained tombstone — the path may hold the
    /// file a late collision left, or the unconfirmed marker this call created; neither
    /// is ever removed or replaced here.
    Swept { removed: usize, reason: StopReason },
}

/// `StopReason::Refused` at `path`, the entry left exactly as it was.
pub(crate) fn refused(path: &Path, why: EntryRefusal) -> StopReason {
    StopReason::Refused {
        path: path.to_path_buf(),
        why,
    }
}

/// `StopReason::Io` at `path`.
pub(crate) fn stopped(path: &Path, source: io::Error) -> StopReason {
    StopReason::Io {
        path: path.to_path_buf(),
        source,
    }
}

/// The shared strict validator's verdict as a stop: never created, repaired or replaced.
pub(crate) fn tombstone_stop(error: MarkerValidateError) -> StopReason {
    match error {
        MarkerValidateError::Refused { path, problem } => {
            StopReason::InvalidTombstone { path, problem }
        }
        MarkerValidateError::Unreadable { path, source } => stopped(&path, source),
    }
}
