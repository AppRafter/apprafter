// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The retirement's no-follow checks (WI-864, ADR 0072): how one declared-chain
//! component, one legacy-tree directory, and one legacy file are judged — and how the
//! destructive walk rechecks everything it removes. Every judgement reads the entry's
//! own metadata first (a link or Windows reparse point refuses before anything follows
//! it); directories are this account's alone and, inside the legacy tree, owner-only
//! outright (Unix mode `077` clear, Windows owner-only DACL); files are same-account,
//! singly linked ordinary files that are never world-writable — kubectl's native `0660`
//! group-write inside those private parents passes. Nothing is ever healed, created or
//! tightened here, and a directory's own metadata is freshly rechecked immediately
//! before its removal: no assumption that it stayed valid while its children were
//! processed. Every removal in the destructive phase is explicit — a vanished entry or
//! directory is an `Io` stop at its exact path, never a silent success.

use std::fs::Metadata;
use std::io;
use std::path::Path;

use cli_core::owner_only::control;

#[cfg(windows)]
use cli_core::kubectl_cache::windows_entry_links_and_attributes;
#[cfg(windows)]
use cli_core::owner_only::dacl_of_path;

use super::types::{refused, stopped, EntryRefusal, StopReason};
use crate::native_runtime_privacy::carries_link;

/// Which kind of link the entry's own metadata carries (Unix: always the symlink).
pub(super) fn link_reason(meta: &Metadata) -> EntryRefusal {
    if meta.file_type().is_symlink() {
        EntryRefusal::Symlink
    } else {
        EntryRefusal::ReparsePoint
    }
}

/// A directory, judged from its own metadata: a plain directory of this account alone,
/// no link — and, in the legacy tree (`strict`), owner-only outright: Unix mode `077`
/// clear, Windows owner-only DACL. Never healed, never created, never tightened.
pub(super) fn judge_dir(path: &Path, meta: &Metadata, strict: bool) -> Result<(), StopReason> {
    if carries_link(meta) {
        return Err(refused(path, link_reason(meta)));
    }
    if !meta.is_dir() {
        return Err(refused(path, EntryRefusal::NotADirectory));
    }
    let control = control(path).map_err(|source| stopped(path, source))?;
    if !control.is_private() {
        let why = if control.foreign_owner {
            EntryRefusal::ForeignOwner
        } else {
            EntryRefusal::WritableByOthers
        };
        return Err(refused(path, why));
    }
    if strict {
        owner_only(path, meta)?;
    }
    Ok(())
}

/// The owner-only strictness for a legacy-tree directory: Unix reads the mode bits off
/// the directory's own metadata; Windows reads the owner-only DACL by path.
fn owner_only(path: &Path, meta: &Metadata) -> Result<(), StopReason> {
    #[cfg(windows)]
    // Explicit, not suppressed: the Windows strictness reads the DACL by path and has
    // no use for the Unix mode bits this parameter carries on Unix.
    let _ = meta;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = meta.permissions().mode() & 0o7777;
        if mode & 0o077 != 0 {
            return Err(refused(
                path,
                EntryRefusal::WiderThanOwnerOnly { mode: Some(mode) },
            ));
        }
    }
    #[cfg(windows)]
    if !dacl_of_path(path)
        .map_err(|source| stopped(path, source))?
        .is_owner_only()
    {
        return Err(refused(
            path,
            EntryRefusal::WiderThanOwnerOnly { mode: None },
        ));
    }
    Ok(())
}

/// A regular file of the legacy cache, judged for deletion (ADR 0072's migration rules):
/// same account, singly linked, never world-writable — kubectl's native `0660`
/// group-write inside the private owner-only parents passes. Nothing healed. The
/// multiply-linked and reparse refusals read the same Windows probe the tombstone
/// validator reads, so the platforms never drift apart; a probe failure is an `Io`
/// stop at the file's exact path.
pub(super) fn judge_file(path: &Path, meta: &Metadata) -> Result<(), StopReason> {
    if !meta.is_file() {
        return Err(refused(path, EntryRefusal::SpecialFile));
    }
    let control = control(path).map_err(|source| stopped(path, source))?;
    if control.foreign_owner {
        return Err(refused(path, EntryRefusal::ForeignOwner));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        let links = meta.nlink();
        if links != 1 {
            return Err(refused(path, EntryRefusal::MultipleLinks { links }));
        }
        let mode = meta.permissions().mode() & 0o7777;
        if mode & 0o002 != 0 {
            return Err(refused(
                path,
                EntryRefusal::WorldWritable { mode: Some(mode) },
            ));
        }
    }
    #[cfg(windows)]
    {
        let (links, attributes) =
            windows_entry_links_and_attributes(path).map_err(|source| stopped(path, source))?;
        if attributes & crate::native_runtime_privacy::REPARSE_POINT != 0 {
            return Err(refused(path, EntryRefusal::ReparsePoint));
        }
        if links != 1 {
            return Err(refused(path, EntryRefusal::MultipleLinks { links }));
        }
        if control.writable_by_others {
            return Err(refused(path, EntryRefusal::WritableByOthers));
        }
    }
    Ok(())
}

/// Walks `dir` as a legacy-tree directory — judged HERE, unconditionally, from its own
/// fresh metadata, before any callback runs (a walked root swapped for a file, or any
/// other non-directory, refuses `NotADirectory` at this exact spot and is never walked
/// or removed as content) — and then judges each entry the same no-follow way; with
/// `remove`, each judged directory goes once its contents are gone, after a fresh
/// recheck of its own metadata, immediately before its removal. The shared body of the
/// whole-tree preflight and the sweep's rechecks; a removed entry that vanishes before
/// its removal is an explicit `Io` stop at its exact path, never a success.
pub(super) fn walk_entries(
    dir: &Path,
    remove: bool,
    judge: &mut dyn FnMut(&Path, &Metadata) -> Result<(), StopReason>,
) -> Result<(), StopReason> {
    let meta = std::fs::symlink_metadata(dir).map_err(|source| stopped(dir, source))?;
    // The walked directory's own shape and strict privacy, checked HERE — never left to
    // the generic callback, whose sweep arm deletes non-directory entries as content.
    judge_dir(dir, &meta, true)?;
    judge(dir, &meta)?;
    let entries = std::fs::read_dir(dir).map_err(|source| stopped(dir, source))?;
    for entry in entries {
        let entry = entry.map_err(|source| stopped(dir, source))?;
        let path = entry.path();
        let meta = entry.metadata().map_err(|source| stopped(&path, source))?;
        if carries_link(&meta) {
            return Err(refused(&path, link_reason(&meta)));
        }
        if meta.is_dir() {
            walk_entries(&path, remove, judge)?;
            if remove {
                // This directory's own judgement is stale the moment its children have
                // been processed: freshly rechecked, immediately before its removal.
                let fresh =
                    std::fs::symlink_metadata(&path).map_err(|source| stopped(&path, source))?;
                judge_dir(&path, &fresh, true)?;
                remove_one(false, &path).map_err(|source| stopped(&path, source))?;
            }
        } else if meta.is_file() {
            judge(&path, &meta)?;
        } else {
            return Err(refused(&path, EntryRefusal::SpecialFile));
        }
    }
    Ok(())
}

/// One removal, routed through the tests' failure seam (`#[cfg(test)]` only).
pub(super) fn remove_one(file: bool, path: &Path) -> io::Result<()> {
    #[cfg(test)]
    {
        if let Some(injected) = super::testing::removal_failure() {
            return Err(injected);
        }
    }
    if file {
        std::fs::remove_file(path)
    } else {
        std::fs::remove_dir(path)
    }
}
