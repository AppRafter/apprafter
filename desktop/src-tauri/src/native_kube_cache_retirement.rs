// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! WI-864: the bounded retirement of ONE legacy app-owned kubectl cache path (ADR 0072,
//! "Desktop migration is explicit and bounded"), ahead of the startup wiring the original
//! WI-846 writer owns. The caller supplies the trusted managed base it already prepared
//! and the exact legacy root under it — the current runtime's `kube-cache`, or the known
//! persistent local-data fallback's. This leaf never scans, globs, reads the environment
//! or touches the shared home cache: startup names the paths, this leaf only retires the
//! one it is given.
//!
//! The order is the ADR's. The declared managed chain — the base and every component
//! below it down to the legacy root — is judged first, no-follow, even when the legacy
//! root exists (existence is never trust; the nearest existing child is never adopted as
//! a replacement boundary); nothing above the base is ever inspected, and retirement
//! never creates directories — the retained tombstone is its only creation — so a
//! missing chain is an absent path ([`MissingLegacyPath`]
//! chooses whether the exact path's tombstone is then ensured — the current runtime — or
//! left absent — an unused fallback; a missing path at the INITIAL lookup is the
//! legitimate absent case, never confused with a late cleanup collision). An existing
//! valid tombstone ([`cli_core::kubectl_cache::validate_existing_marker`], the strict
//! shared validator) is accepted untouched. A directory is preflighted whole — every
//! descendant a private owner-only directory, every regular file same-account, singly
//! linked and not world-writable (kubectl's native `0660` inside those private parents
//! passes; a link, reparse point, special entry, foreign owner, hard link or wider mode
//! refuses) — BEFORE any unlink, and the sweep rechecks every entry again before
//! deleting it, and every directory's own freshly-read metadata immediately before its
//! removal. In the destructive phase NOTHING is tolerated: a removal that fails for any
//! reason — an entry or directory that vanished at the moment of its removal included —
//! is an explicit typed stop at that exact path, and no tombstone is created after any
//! removal error. The emptied root is removed and the retained empty owner-only
//! tombstone is created EXCLUSIVELY at the same path: a late collision after that
//! destructive cleanup is an explicit failure, never validated away and never retried —
//! hence [`cli_core::owner_only::create_new`] here, never the accepting `prepare_marker`.
//! Every stop says how far it got ([`RetirementStop`]): a preflight stop deletes
//! nothing (an `EnsureTombstone` call may have created its own file, left as created),
//! and a swept stop carries the exact removed-file count beside a refusal or failure
//! that leaves the tombstone unconfirmed. Modes are never healed; the only mutations
//! are the sweep's deletions and the tombstone's own creation.

#[path = "native_kube_cache_retirement/checks.rs"]
mod checks;
/// The verdict/error types and the no-follow checks are leaves of this module, each
/// declaring its own file so the test harness's `#[path]` mount assembles the same tree
/// the native crate does (GOTCHA-543's parent-proven sibling aliases).
#[path = "native_kube_cache_retirement/types.rs"]
pub mod types;

pub use types::{EntryRefusal, MissingLegacyPath, Retirement, RetirementStop, StopReason};

use std::ffi::OsString;
use std::fs::Metadata;
use std::io;
use std::path::{Component, Path};

use cli_core::kubectl_cache::validate_existing_marker;
use cli_core::owner_only::create_new;

use crate::native_runtime_privacy::carries_link;

use checks::{judge_dir, judge_file, link_reason, remove_one, walk_entries};
use types::{refused, stopped, tombstone_stop};

/// Retires the ONE exact app-owned legacy cache at `legacy_root`, hanging from the
/// caller's trusted managed `base` (the module docs carry the ADR's order).
pub fn retire_legacy_cache(
    base: &Path,
    legacy_root: &Path,
    missing: MissingLegacyPath,
) -> Result<Retirement, RetirementStop> {
    let tail = declared_tail(base, legacy_root).map_err(RetirementStop::Preflight)?;
    // The declared chain, judged top down: the base itself, then every component below it
    // down to the legacy root's parent — never walking above the base.
    let mut at = base.to_path_buf();
    if !judge_chain_step(&at, missing)? {
        return Ok(Retirement::Absent);
    }
    for name in &tail[..tail.len() - 1] {
        at.push(name);
        if !judge_chain_step(&at, missing)? {
            return Ok(Retirement::Absent);
        }
    }
    at.push(tail.last().expect("a declared tail is never empty"));
    let meta = match std::fs::symlink_metadata(&at) {
        Ok(meta) => meta,
        // The path itself missing at the initial lookup is the legitimate absent case
        // ([`MissingLegacyPath`] decides between leaving it and ensuring the tombstone),
        // never a cleanup collision — nothing has been touched yet.
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            return match missing {
                MissingLegacyPath::LeaveAbsent => Ok(Retirement::Absent),
                MissingLegacyPath::EnsureTombstone => {
                    ensure_tombstone(&at).map(|_| Retirement::TombstoneEnsured)
                }
            }
            .map_err(RetirementStop::Preflight)
        }
        Err(source) => return Err(RetirementStop::Preflight(stopped(&at, source))),
    };
    present_entry(&at, &meta)
}

/// One declared-chain component: `Ok(true)` clean, or missing — everything below it is
/// absent too, left absent or failing the ensure explicitly (never conjured).
fn judge_chain_step(at: &Path, missing: MissingLegacyPath) -> Result<bool, RetirementStop> {
    let absent = |at: &Path| match missing {
        MissingLegacyPath::LeaveAbsent => Ok(false),
        MissingLegacyPath::EnsureTombstone => Err(RetirementStop::Preflight(stopped(
            at,
            io::Error::new(
                io::ErrorKind::NotFound,
                "the managed chain above the legacy path is missing; retirement never \
                 creates directories, so the tombstone cannot be ensured",
            ),
        ))),
    };
    match std::fs::symlink_metadata(at) {
        Ok(meta) => judge_dir(at, &meta, false)
            .map(|()| true)
            .map_err(RetirementStop::Preflight),
        Err(e) if e.kind() == io::ErrorKind::NotFound => absent(at),
        Err(source) => Err(RetirementStop::Preflight(stopped(at, source))),
    }
}

/// What is at the exact path decides the rest: a link refuses, a directory retires,
/// anything else is the tombstone question on the shared strict validator — a valid one
/// is already the retained tombstone; anything else refuses, never replaced or healed.
fn present_entry(path: &Path, meta: &Metadata) -> Result<Retirement, RetirementStop> {
    if carries_link(meta) {
        return Err(RetirementStop::Preflight(refused(path, link_reason(meta))));
    }
    if meta.is_dir() {
        // The whole tree, this directory included, judged before anything is deleted.
        preflight_tree(path).map_err(RetirementStop::Preflight)?;
        return retire_directory(path);
    }
    validate_existing_marker(path)
        .map(|()| Retirement::AlreadyRetired)
        .map_err(|error| RetirementStop::Preflight(tombstone_stop(error)))
}

/// The whole cache tree, judged before anything of it is deleted: every directory a
/// private owner-only one, every regular file same-account, singly linked, not
/// world-writable — no deletion yet.
fn preflight_tree(dir: &Path) -> Result<(), StopReason> {
    walk_entries(dir, false, &mut |path, meta| {
        if meta.is_dir() {
            judge_dir(path, meta, true)
        } else {
            judge_file(path, meta)
        }
    })
}

/// The retirement's second half: the sweep, the emptied root's removal and the exclusive
/// tombstone — every stop from here on reports the files already gone and leaves the
/// tombstone unconfirmed. There is no tolerated failure in this phase: a root that
/// vanished (or entries that reappeared) before its removal, and any removal error at
/// all, stop the retirement explicitly at the exact path, and no tombstone follows.
fn retire_directory(path: &Path) -> Result<Retirement, RetirementStop> {
    let mut removed = 0usize;
    #[cfg(test)]
    testing::fire_after_preflight();
    if let Err(reason) = sweep(path, &mut removed) {
        return Err(RetirementStop::Swept { removed, reason });
    }
    #[cfg(test)]
    testing::fire_before_root_removal();
    // The root's own judgement is stale now that its children are processed: freshly
    // rechecked — shape, privacy, strictness — immediately before its removal.
    let fresh = std::fs::symlink_metadata(path);
    match fresh {
        Ok(meta) => judge_dir(path, &meta, true)
            .map_err(|reason| RetirementStop::Swept { removed, reason })?,
        Err(source) => {
            return Err(RetirementStop::Swept {
                removed,
                reason: stopped(path, source),
            })
        }
    }
    if let Err(source) = std::fs::remove_dir(path) {
        // DirectoryNotEmpty is the concurrent repopulation the ADR names; any other
        // failure — the root vanishing at its own removal included — is the same
        // explicit cleanup stop. No tombstone is created after a removal error.
        let reason = if source.kind() == io::ErrorKind::DirectoryNotEmpty {
            refused(path, EntryRefusal::RootRepopulated)
        } else {
            stopped(path, source)
        };
        return Err(RetirementStop::Swept { removed, reason });
    }
    #[cfg(test)]
    testing::fire_before_tombstone();
    match ensure_tombstone(path) {
        Ok(()) => Ok(Retirement::Retired { removed }),
        Err(reason) => Err(RetirementStop::Swept { removed, reason }),
    }
}

/// The sweep: the preflight's judgements again, fresh, with the deletions — every file
/// judged then removed, every directory judged, freshly rechecked, walked and removed
/// once its contents are gone. The root itself is `retire_directory`'s.
fn sweep(dir: &Path, removed: &mut usize) -> Result<(), StopReason> {
    walk_entries(dir, true, &mut |path, meta| {
        if meta.is_dir() {
            judge_dir(path, meta, true)
        } else {
            judge_file(path, meta)?;
            remove_one(true, path).map_err(|source| stopped(path, source))?;
            *removed += 1;
            Ok(())
        }
    })
}

/// The retained tombstone, created EXCLUSIVELY at `path` and revalidated on the shared
/// strict validator. An `AlreadyExists` here is the ADR's late collision — something
/// took the path after the destructive cleanup — and fails explicitly: never validated
/// away, never replaced, never retried. Hence [`create_new`] here, never `prepare_marker`.
fn ensure_tombstone(path: &Path) -> Result<(), StopReason> {
    match create_new(path) {
        // The handle is closed at once; closing it is fine (ADR 0072).
        Ok(_) => {}
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
            return Err(refused(path, EntryRefusal::LateCollision));
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            // A NotFound from the exclusive create names a parent chain that vanished
            // inside the cleanup window, not the tombstone's own name: the stop is
            // attributed to the closest piece that is actually missing.
            let parent = path.parent().unwrap_or(path);
            return Err(stopped(parent, e));
        }
        Err(source) => return Err(stopped(path, source)),
    }
    validate_existing_marker(path).map_err(tombstone_stop)
}

/// The exact declared boundary below `base`, checked before any filesystem read: both
/// paths absolute, the base free of `..` components (a lexical climb would alias the
/// trusted anchor), the legacy root strictly below the base and free of `..` in its own
/// tail — equality with the base, `..` anywhere it can be seen, and anything the base
/// does not prefix refuse. (Rust's components normalize interior `.` segments away, so
/// `.`-spellings never reach this leaf and are not claimed as refusals.)
fn declared_tail(base: &Path, legacy_root: &Path) -> Result<Vec<OsString>, StopReason> {
    let not_root = |at: &Path, why| refused(at, why);
    if !base.is_absolute() {
        return Err(not_root(base, EntryRefusal::NotUnderBase));
    }
    if !legacy_root.is_absolute() {
        return Err(not_root(legacy_root, EntryRefusal::NotUnderBase));
    }
    if base.components().any(|c| matches!(c, Component::ParentDir)) {
        return Err(not_root(base, EntryRefusal::NotUnderBase));
    }
    let tail = legacy_root
        .strip_prefix(base)
        .map_err(|_| not_root(legacy_root, EntryRefusal::NotUnderBase))?;
    let mut names = Vec::new();
    for component in tail.components() {
        match component {
            Component::Normal(name) => names.push(name.to_os_string()),
            // A `..` in the root's own tail never spells an exact intended legacy root.
            _ => return Err(not_root(legacy_root, EntryRefusal::NotUnderBase)),
        }
    }
    if names.is_empty() {
        // The base itself never retires.
        return Err(not_root(legacy_root, EntryRefusal::NotUnderBase));
    }
    Ok(names)
}

/// The tests' narrow seams for the windows this leaf cannot reach from the outside:
/// one-shot hooks around the preflight→sweep, root-removal and tombstone phases, plus
/// an injected removal failure (of a chosen kind, so a vanished entry or directory at
/// its removal is reproducible). Owned fixtures only; never a shipped binary.
#[cfg(test)]
pub(crate) mod testing {
    use std::cell::RefCell;
    use std::io;

    type Hook = Box<dyn Fn()>;

    thread_local! {
        static HOOKS: RefCell<[Option<Hook>; 3]> = const { RefCell::new([None, None, None]) };
        static FAIL_REMOVAL_AFTER: RefCell<Option<(usize, io::ErrorKind)>> =
            const { RefCell::new(None) };
        static REMOVALS_DONE: RefCell<usize> = const { RefCell::new(0) };
    }

    const AFTER_PREFLIGHT: usize = 0;
    const BEFORE_ROOT_REMOVAL: usize = 1;
    const BEFORE_TOMBSTONE: usize = 2;

    /// Runs once between the preflight and the sweep — the controlled race window.
    #[allow(dead_code)]
    pub fn once_after_preflight(hook: impl Fn() + 'static) {
        set(AFTER_PREFLIGHT, hook);
    }

    /// Runs once after the sweep, before the emptied root's removal.
    #[allow(dead_code)]
    pub fn once_before_root_removal(hook: impl Fn() + 'static) {
        set(BEFORE_ROOT_REMOVAL, hook);
    }

    /// Runs once after the root's removal, before the tombstone's exclusive creation.
    #[allow(dead_code)]
    pub fn once_before_tombstone(hook: impl Fn() + 'static) {
        set(BEFORE_TOMBSTONE, hook);
    }

    /// The (`successes` + 1)-th removal fails with an error of the given kind, so a
    /// test can stop a sweep mid-flight — with an honest partial count, or with the
    /// NotFound of an entry that vanished at its own removal.
    #[allow(dead_code)]
    pub fn fail_removal_after(successes: usize, kind: io::ErrorKind) {
        FAIL_REMOVAL_AFTER.with(|cell| *cell.borrow_mut() = Some((successes, kind)));
        REMOVALS_DONE.with(|cell| *cell.borrow_mut() = 0);
    }

    #[allow(dead_code)]
    fn set(phase: usize, hook: impl Fn() + 'static) {
        HOOKS.with(|slots| slots.borrow_mut()[phase] = Some(Box::new(hook)));
    }

    pub(super) fn fire(phase: usize) {
        HOOKS.with(|slots| {
            if let Some(hook) = slots.borrow_mut()[phase].take() {
                hook();
            }
        });
    }

    pub(super) fn fire_after_preflight() {
        fire(AFTER_PREFLIGHT);
    }

    pub(super) fn fire_before_root_removal() {
        fire(BEFORE_ROOT_REMOVAL);
    }

    pub(super) fn fire_before_tombstone() {
        fire(BEFORE_TOMBSTONE);
    }

    pub(super) fn removal_failure() -> Option<io::Error> {
        let (fail, kind) = FAIL_REMOVAL_AFTER.with(|cell| *cell.borrow())?;
        let done = REMOVALS_DONE.with(|cell| {
            *cell.borrow_mut() += 1;
            *cell.borrow()
        });
        (done > fail).then(|| {
            if kind == io::ErrorKind::Other {
                io::Error::other("injected legacy-cache removal failure")
            } else {
                io::Error::from(kind)
            }
        })
    }
}
