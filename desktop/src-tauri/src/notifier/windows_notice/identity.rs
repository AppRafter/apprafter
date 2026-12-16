// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The installed-toast identity facts (WI-988), kept SEPARATE — three
//! different questions the Windows route must not blur:
//!
//! 1. **The path veto** ([`in_build_dir`]): the pinned plugin names the
//!    toast's `System.AppUserModel.ID` (the configured identifier) only
//!    when the running executable is NOT under a `target\debug` or
//!    `target\release` directory (the plugin's own desktop.rs guard).
//!    Inside one, the plugin would not even name the id, so the route
//!    refuses before anything is read.
//! 2. **The installed identity of the CURRENT exe**: a path outside those
//!    build directories only means the plugin WILL name the configured
//!    id — it does not mean this binary is the app that id is registered
//!    for (a copied portable binary passes the same rule). The real
//!    registration for an unpackaged app is the Start Menu shortcut that
//!    CARRIES the id: the concrete Windows reader walks those shortcuts'
//!    own property stores and hands this module the target of the one
//!    that names the configured id, if any. [`identity_of`] matches that
//!    target against the current executable ([`paths_match`]): a match is
//!    [`Identity::Installed`]; none found, an unreadable scan, a
//!    different target, or an exhausted read bound is
//!    [`Identity::Unverified`] — said exactly, never a grant and never a
//!    denial.
//! 3. **The supplied id's status** is a different fact again
//!    ([`super::capability`]): the OS's `ToastNotifier.Setting()` answer
//!    for the configured id, fresh at every gate. A query for ANY
//!    supplied id is not identity proof — a notifier is creatable for any
//!    string — so it never stands in for fact 2.
//!
//! Pure and platform-free: the caller (the parent's Windows-only bind)
//! injects the facts; these tests run on every OS the workspace builds.

use std::path::Path;

/// The identity facts for the running binary.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Identity {
    /// A development binary (`target\debug`/`target\release`): the plugin
    /// would not name the configured id, so the route never claims it and
    /// reads nothing else.
    Development,
    /// Not refused by the path rule, but no verification came back: no
    /// Start Menu shortcut naming the configured id was found (or the
    /// scan could not complete, or its target is not this exe). The id
    /// stays unclaimed — said exactly, never granted.
    Unverified,
    /// A Start Menu shortcut carrying the configured id targets THIS
    /// executable: the installed identity is verified for the running
    /// binary.
    Installed,
}

/// The plugin's own path rule, mirrored: whether a binary at `exe` sits
/// directly in a `target\debug` or `target\release` build directory (the
/// case-insensitive check is one step stricter than the plugin's
/// case-sensitive `ends_with`, in the safe direction: a false positive
/// only stays quiet, it never claims an identity).
pub fn in_build_dir(exe: &Path) -> bool {
    let mut reversed = exe.components().rev();
    // The executable's own file name; the two components before it are the
    // marker the plugin refuses to name an app id under.
    let _file = reversed.next();
    let dir = reversed.next().map(component_word);
    let parent = reversed.next().map(component_word);
    matches!(
        (parent.as_deref(), dir.as_deref()),
        (Some(parent), Some(dir))
            if parent.eq_ignore_ascii_case("target")
                && (dir.eq_ignore_ascii_case("debug") || dir.eq_ignore_ascii_case("release"))
    )
}

/// The identity decision: the path veto first, then the shortcut
/// evidence. A development binary never consults the shortcut scan.
pub fn identity_of(in_build_dir: bool, shortcut_target: Option<&Path>, exe: &Path) -> Identity {
    if in_build_dir {
        return Identity::Development;
    }
    match shortcut_target {
        Some(target) if paths_match(target, exe) => Identity::Installed,
        _ => Identity::Unverified,
    }
}

/// Whether two absolute paths name the same location, compared
/// case-insensitively (Windows filesystems) after trimming trailing
/// separators. The concrete caller canonicalizes both sides first
/// (`dunce::canonicalize`, which also strips the `\\?\` prefix), so this
/// comparison stays pure and testable on every OS; canonicalization
/// failing on either side is the caller's `None` — unverified, never a
/// guessed match.
pub fn paths_match(a: &Path, b: &Path) -> bool {
    let trimmed = |p: &Path| {
        let text = p.to_string_lossy();
        text.trim_end_matches(['/', '\\']).to_owned()
    };
    trimmed(a).eq_ignore_ascii_case(&trimmed(b))
}

/// One path component as the word to compare; a non-UTF-8 component
/// compares lossily, which only ever errs toward the stricter verdict.
fn component_word(component: std::path::Component<'_>) -> String {
    component.as_os_str().to_string_lossy().into_owned()
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::{identity_of, in_build_dir, paths_match, Identity};

    /// The plugin's own rule, mirrored: a binary under target/debug or
    /// target/release is vetoed. (Forward slashes here:
    /// `Path::components` splits on this OS's separator; Windows itself
    /// splits the backslash spellings.)
    #[test]
    fn a_development_binary_is_vetoed() {
        for exe in [
            "/home/u/proj/desktop/target/debug/apprafter-desktop.exe",
            "/home/u/proj/desktop/target/release/apprafter-desktop.exe",
            "target/debug/apprafter-desktop",
            "/target/release/apprafter-desktop",
            "/x/Target/Debug/app.exe",
            "/x/TARGET/RELEASE/app.exe",
        ] {
            assert!(
                in_build_dir(Path::new(exe)),
                "{exe} is a development binary"
            );
        }
    }

    /// Everything else passes the veto: the installed app, a plain path,
    /// and names that merely contain the words.
    #[test]
    fn other_paths_pass_the_veto() {
        for exe in [
            "/mnt/c/Program Files/AppRafter/apprafter-desktop.exe",
            "/usr/bin/apprafter-desktop",
            "/opt/apprafter/bin/apprafter-desktop.exe",
            "/x/target/debug-tools/app.exe",
            "/x/targets/debug/app.exe",
            "/x/target/debug",
        ] {
            assert!(!in_build_dir(Path::new(exe)), "{exe} passes the veto");
        }
    }

    /// The three-way identity split: the veto decides first and alone; a
    /// shortcut naming the id must target THIS exe; anything else — no
    /// shortcut, another target, an unreadable scan (None) — is exactly
    /// unverified, never a grant.
    #[test]
    fn the_identity_splits_veto_verification_and_supplied_id() {
        let exe = Path::new("/mnt/c/Program Files/AppRafter/apprafter-desktop.exe");
        for build_exe in ["/x/target/debug/app.exe", "/x/target/release/app.exe"] {
            assert_eq!(
                identity_of(true, Some(exe), Path::new(build_exe)),
                Identity::Development,
                "the veto decides before any shortcut is consulted: {build_exe}"
            );
        }
        assert_eq!(
            identity_of(false, Some(exe), exe),
            Identity::Installed,
            "the shortcut that names the id targets this exe"
        );
        assert_eq!(
            identity_of(
                false,
                Some(Path::new("/mnt/c/Program Files/Other/app.exe")),
                exe
            ),
            Identity::Unverified,
            "a shortcut targeting another binary verifies nothing"
        );
        assert_eq!(
            identity_of(false, None, exe),
            Identity::Unverified,
            "no shortcut naming the id: unverified, said exactly"
        );
    }

    /// The path comparison: case-insensitive, trailing separators
    /// ignored, and different locations stay different.
    #[test]
    fn the_path_match_is_exact_but_case_and_slash_tolerant() {
        let exe = Path::new("/mnt/c/Program Files/AppRafter/apprafter-desktop.exe");
        assert!(paths_match(
            exe,
            Path::new("/mnt/c/Program Files/AppRafter/apprafter-desktop.exe")
        ));
        assert!(paths_match(
            exe,
            Path::new("/mnt/c/PROGRAM FILES/APPRAFTER/APPRAFTER-DESKTOP.EXE")
        ));
        assert!(paths_match(
            exe,
            Path::new("/mnt/c/Program Files/AppRafter/apprafter-desktop.exe/")
        ));
        assert!(!paths_match(
            exe,
            Path::new("/mnt/c/Program Files/AppRafter/other.exe")
        ));
        assert!(!paths_match(
            exe,
            Path::new("/mnt/c/Program Files/AppRafter")
        ));
    }
}
