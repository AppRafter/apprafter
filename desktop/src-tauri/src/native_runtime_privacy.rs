// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! WI-804: the privacy and cache-tree helpers the startup chain runs on, extracted
//! whole so each leaf stays readable. Every judge here asks the same questions in the
//! same order, and never follows a name it has not cleared: the entry's own metadata
//! (`symlink_metadata`, and on Windows the reparse attribute — a planted link or
//! junction refuses, is never canonicalized through), its type (a directory where a
//! directory is required), then its privacy ([`cli_core::owner_only::control`], which
//! follows links and is therefore only asked about cleared names): this account's, not
//! writable by others — and at the strict boundaries this slice owns (the runtime dir
//! and the cache root) owner-only outright, Unix mode `077` clear, Windows the
//! owner-only DACL read by path, the accepted notifier precheck's shape (`inbox_io`).
//! The cache tree is preflighted before deletion, and the sweep checks links again before
//! each traversal. Same-account replacements between a check and use remain possible;
//! a later refusal or IO error can leave a partially swept cache. Nothing is tightened.

use std::io;
use std::path::{Path, PathBuf};

/// `FILE_ATTRIBUTE_REPARSE_POINT` (winnt.h), as std reports it. Shared, narrowly, with the
/// retirement checks' Windows file judgement (the same no-follow attribute read).
#[cfg(windows)]
pub(crate) const REPARSE_POINT: u32 = 0x0000_0400;

/// Which part of the chain a refusal names: the Tauri base, the app's own child of it,
/// the runtime dir, or the cache root.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChainPart {
    Base,
    AppChild,
    Runtime,
    CacheRoot,
}

/// Why an existing path was refused: it cannot be guaranteed to be the intended
/// directory, or a cache descendant is not this account's plain file or directory.
/// No permissions are tightened; a refusal during the sweep can follow earlier deletions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChainRefusal {
    /// The session base is missing: the start is refused, the base is never conjured.
    MissingBase,
    /// A symlink/reparse, or an existing non-directory, at this part of the chain.
    NotADirectory(ChainPart),
    /// This part of the chain is another account's, or others may write it (the mode,
    /// where the OS reports it). Never tightened here.
    NotPrivate { part: ChainPart, mode: Option<u32> },
    /// A strict boundary is this account's but wider than owner-only.
    NotOwnerOnly { part: ChainPart, mode: Option<u32> },
    /// A cache descendant (named) is a link, a special file, or not this account's.
    NotOurs { path: PathBuf },
}

/// Why the chain could not be prepared: refused (typed, nothing deleted) or the OS's
/// own.
pub enum PrivacyStop {
    Refused(ChainRefusal),
    Io(io::Error),
}

impl From<io::Error> for PrivacyStop {
    fn from(e: io::Error) -> Self {
        PrivacyStop::Io(e)
    }
}

/// What a chain component must prove.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Boundary {
    /// A Tauri base that must already be there (the session's): missing is a refusal,
    /// never a creation.
    RigidBase,
    /// Ours to make when missing (the app's child, a first-launch local-data base),
    /// judged this account's and not writable by others when there — a normal `0755`
    /// parent only this account can write passes.
    Ours,
    /// The runtime dir and the cache root: made owner-only, judged owner-only.
    OwnerOnly,
}

/// Whether the metadata carries a link: a symlink on every platform, a reparse point
/// added on Windows — all from the entry's own metadata, before any helper follows it.
/// Shared, narrowly, with the retirement sibling (`native_kube_cache_retirement`),
/// whose judgements are the same no-follow ones.
pub(crate) fn carries_link(meta: &std::fs::Metadata) -> bool {
    if meta.file_type().is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & REPARSE_POINT != 0 {
            return true;
        }
    }
    false
}

/// One directory of the chain, judged — or made and then judged, whatever its boundary
/// allows: missing [`Boundary::RigidBase`] refuses; missing [`Boundary::Ours`] and
/// [`Boundary::OwnerOnly`] parts are made owner-only through the existing
/// [`cli_core::owner_only::create_dir`] and validated as every component is. Present: a
/// link (never followed) or a non-directory is [`ChainRefusal::NotADirectory`]; another
/// account's, or one others may write, is [`ChainRefusal::NotPrivate`]; an
/// [`Boundary::OwnerOnly`] part is additionally [`ChainRefusal::NotOwnerOnly`] at any
/// mode wider than owner-only (Unix) or without the owner-only DACL (Windows).
pub fn judge(path: &Path, part: ChainPart, boundary: Boundary) -> Result<(), PrivacyStop> {
    let present = match std::fs::symlink_metadata(path) {
        Ok(meta) => Some(meta),
        Err(e) if e.kind() == io::ErrorKind::NotFound => match boundary {
            Boundary::RigidBase => {
                return Err(PrivacyStop::Refused(ChainRefusal::MissingBase));
            }
            _ => {
                cli_core::owner_only::create_dir(path).map_err(PrivacyStop::Io)?;
                None
            }
        },
        Err(e) => return Err(PrivacyStop::Io(e)),
    };
    let meta = match present {
        Some(meta) => meta,
        None => std::fs::symlink_metadata(path).map_err(PrivacyStop::Io)?,
    };
    if carries_link(&meta) || !meta.is_dir() {
        return Err(PrivacyStop::Refused(ChainRefusal::NotADirectory(part)));
    }
    let control = cli_core::owner_only::control(path)?;
    if !control.is_private() {
        return Err(PrivacyStop::Refused(ChainRefusal::NotPrivate {
            part,
            mode: control.mode,
        }));
    }
    if boundary == Boundary::OwnerOnly {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = meta.permissions().mode() & 0o7777;
            if mode & 0o077 != 0 {
                return Err(PrivacyStop::Refused(ChainRefusal::NotOwnerOnly {
                    part,
                    mode: Some(mode),
                }));
            }
        }
        #[cfg(windows)]
        if !cli_core::owner_only::dacl_of_path(path)
            .map_err(PrivacyStop::Io)?
            .is_owner_only()
        {
            return Err(PrivacyStop::Refused(ChainRefusal::NotOwnerOnly {
                part,
                mode: None,
            }));
        }
    }
    Ok(())
}

/// The local-data base of a first launch, made owner-only from the nearest existing
/// ancestor: the walk up is read-only (a link anywhere in the missing region refuses —
/// it is never canonicalized through), the nearest existing ancestor is judged this
/// account's and not writable by others ([`Boundary::Ours`]), and every missing
/// component down to `base` is made owner-only and validated as it is made. Nothing is
/// created above the nearest existing ancestor, and nothing outside `base`'s own chain.
pub fn firstlaunch_base(base: &Path) -> Result<(), PrivacyStop> {
    let mut missing = Vec::new();
    let mut anchor = base.to_path_buf();
    let anchor = loop {
        match std::fs::symlink_metadata(&anchor) {
            Ok(_) => break anchor,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                missing.push(anchor.clone());
                anchor = anchor.parent().map(Path::to_path_buf).ok_or_else(|| {
                    PrivacyStop::Io(io::Error::new(
                        io::ErrorKind::NotFound,
                        format!("{} has no existing ancestor", base.display()),
                    ))
                })?;
            }
            Err(e) => return Err(PrivacyStop::Io(e)),
        }
    };
    judge(&anchor, ChainPart::Base, Boundary::Ours)?;
    for path in missing.iter().rev() {
        cli_core::owner_only::create_dir(path).map_err(PrivacyStop::Io)?;
        judge(path, ChainPart::Base, Boundary::Ours)?;
    }
    Ok(())
}

/// The missing tail of `dir`, made owner-only through the existing
/// [`cli_core::owner_only::create_dir`], one component at a time in the path's own
/// spelling. The data-directory preparation's narrower sibling of
/// [`firstlaunch_base`]: it never judges an existing entry, because an override's
/// spelling may legitimately go through an EXISTING symlinked parent — the OS resolves
/// every name as spelled, so the created tail lands privately under the parent's
/// canonical destination, and no `..` is ever collapsed lexically. What already exists
/// is never touched — an existing name answers `AlreadyExists` and is left exactly as
/// it stands, `0755` included; nothing is tightened, healed, chmodded or deleted here,
/// and no mode is widened for a moment. The volume and the root are never created, and
/// the caller re-resolves the path afterwards: a non-directory, a broken link or a
/// race in the chain surfaces as the mkdir error it causes, never as a repair.
pub fn create_missing_tail_private(dir: &Path) -> io::Result<()> {
    use std::path::Component;
    let mut built = PathBuf::new();
    for component in dir.components() {
        built.push(component.as_os_str());
        match component {
            // The volume and the root exist by definition; a `.` is its parent.
            Component::Prefix(_) | Component::RootDir | Component::CurDir => continue,
            _ => {}
        }
        if let Err(e) = cli_core::owner_only::create_dir(&built) {
            if e.kind() != io::ErrorKind::AlreadyExists {
                return Err(e);
            }
        }
    }
    Ok(())
}

/// The cache is judged whole before anything of it is deleted: every entry, to the last
/// nested directory, must be a plain file or plain directory of this account, judged
/// from its own metadata — a link or reparse point refuses before
/// [`cli_core::owner_only::control`], which follows links, is ever asked. kubectl makes
/// its nested directories plain `0755` ones behind the owner-only root, and their modes
/// are not ours to tighten — only each entry's kind and privacy.
pub fn preflight_cache(dir: &Path) -> Result<(), PrivacyStop> {
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let meta = entry.metadata()?;
        let path = entry.path();
        let ours = !carries_link(&meta)
            && (meta.is_file() || meta.is_dir())
            && cli_core::owner_only::control(&path)?.is_private();
        if !ours {
            return Err(PrivacyStop::Refused(ChainRefusal::NotOurs { path }));
        }
        if meta.is_dir() {
            preflight_cache(&path)?;
        }
    }
    Ok(())
}

/// The swept half, run only after [`preflight_cache`] refused nothing: this account's
/// regular files go, the nested directories they emptied go with them (`remove_dir`
/// refuses a directory that is not empty, so anything a race added since the preflight
/// keeps its directory), and the cache root stays. Nothing outside the cache is named.
pub fn sweep_cache(dir: &Path, removed: &mut usize) -> Result<(), PrivacyStop> {
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let meta = entry.metadata()?;
        let path = entry.path();
        if carries_link(&meta) {
            return Err(PrivacyStop::Refused(ChainRefusal::NotOurs { path }));
        }
        if meta.is_dir() {
            sweep_cache(&path, removed)?;
            // Best effort: the directory is already judged ours and empty; a leftover
            // empty one is harmless and kubectl recreates its own.
            let _ = std::fs::remove_dir(&path);
        } else if meta.is_file() {
            match std::fs::remove_file(&path) {
                Ok(()) => *removed += 1,
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(e) => return Err(PrivacyStop::Io(e)),
            }
        } else {
            // A special entry appeared since preflight: stop the remaining sweep.
            return Err(PrivacyStop::Refused(ChainRefusal::NotOurs { path }));
        }
    }
    Ok(())
}
