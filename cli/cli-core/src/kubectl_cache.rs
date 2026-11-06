// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! Where the shared, persistent kubectl no-cache marker lives (ADR 0072): a pure location
//! policy, independent of the `Context` runtime dir, of any session or host override, and of
//! the ambient environment. The resolver takes every input as a parameter — the resolved
//! configuration root, its override provenance, the caller-supplied Windows machine-local
//! data dir and a caller-supplied working directory for anchoring — and reads neither the
//! filesystem nor `std::env`. Marker creation, validation and migration are later steps
//! (ADR 0072): nothing here creates, deletes, inspects or spawns anything, and the resolved
//! value is an immutable, non-secret path (the store tag is a directory name, not an auth
//! identity).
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

use std::path::{Path, PathBuf};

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
/// migration are later steps (ADR 0072).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MarkerLocation {
    kind: MarkerRootKind,
    path: PathBuf,
}

impl MarkerLocation {
    fn new(kind: MarkerRootKind, root: PathBuf) -> Self {
        Self {
            kind,
            path: root.join(MARKER_FILE_NAME),
        }
    }

    /// Which policy chose the marker's root.
    pub fn kind(&self) -> MarkerRootKind {
        self.kind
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
            Ok(MarkerLocation::new(MarkerRootKind::WindowsLocalData, root))
        }
    }
}

/// The Unix policy — and the explicit-override/embedding branch on every platform: the
/// marker sits under the configuration root's `run` dir, relative roots anchored first.
pub(crate) fn marker_under_config_root(
    config_root: &Path,
    working_dir: Option<&Path>,
) -> Result<MarkerLocation, MarkerLocationError> {
    let root = anchored_root(config_root, working_dir)?.join(RUN_DIR_NAME);
    Ok(MarkerLocation::new(MarkerRootKind::ConfigRoot, root))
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
