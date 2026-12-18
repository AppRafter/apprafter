// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The explicit legacy kubectl acquisition boundary (ADR 0072, WI-866): the one impure
//! module of the marker stack, and the one place a legacy kubectl site — a pre-`Context`
//! banner included — may read the ambient process environment on the marker's behalf.
//!
//! Every input the pure location policy ([`super`]) needs is snapshotted here, once,
//! eagerly, into an immutable [`MarkerLocation`]: the raw `APPRAFTER_CONFIG_DIR` override —
//! exactly one `std::env::var` read, with the same Unicode/empty semantics
//! [`crate::target::default_config_root`] applies — the configuration root resolved through
//! [`crate::target::config_root_from_override`] (the raw value is retained as provenance for
//! that same policy), the working directory, captured through
//! [`crate::paths::current_dir`] **only when the resolved root is relative** and refused as
//! a typed failure when it cannot be read (there is no ambient fallback), and — on Windows,
//! for the platform-default branch only — the machine-local data dir through
//! [`crate::paths::local_data_dir`], whose absence or unusability the pure policy refuses
//! without fallback. The snapshot is short-lived and total: no lazy initialisation, no
//! static, no singleton, and no environment re-read after it returns. Because every
//! successful location is absolute by construction (a relative root is anchored at snapshot
//! time or refused), a later `Command::current_dir` cannot change the resolved location or
//! the stamp any prepared command carries.
//!
//! [`command`] is the legacy sites' factory: it snapshots, prepares the retained marker
//! through the shared [`prepare_marker`], and only then builds the caller's
//! [`std::process::Command`] — exactly one nonempty `--cache-dir <marker path>` pair
//! appended, the program kept exactly as given (a literal or a caller-resolved binary; no
//! `ToolResolver`, no preflight, no `PATH` lookup, and no argv, stdio or environment beyond
//! the mandatory pair), and **no command at all** when the snapshot or the preparation
//! fails: there is no fallback launch. [`command_from_location`] is the seam the factory is
//! built on — the identical prepared-factory path under a [`MarkerLocation`] a caller or
//! test has already resolved, so the two cannot drift apart.
//!
//! Nothing consumes this boundary yet: wiring the provider/CLI kubectl sites is a later
//! step, and `apprafter-core/tests/guards.rs` forbids the shared core from naming either
//! impure function — permanently, integration included. Consumers reach the marker through
//! `Context`; the legacy CLI sites are this boundary's intended callers.

use std::ffi::OsStr;
use std::process::Command;

use super::{
    marker_location_for_legacy_process_env, prepare_marker, MarkerLocation, MarkerLocationError,
    MarkerPrepareError,
};
use crate::error::CliError;
use crate::target::config_root_from_override;

/// Why the legacy acquisition could not produce a prepared command. Every variant keeps its
/// typed cause — the configuration root's [`CliError`], the working directory's `io` error,
/// the location or preparation error — and none of them offers a fallback (ADR 0072).
#[derive(Debug, thiserror::Error)]
pub enum ProcessEnvError {
    /// The configuration root could not be resolved: [`config_root_from_override`] found
    /// neither a usable `APPRAFTER_CONFIG_DIR` nor a platform configuration directory.
    #[error("cannot resolve the configuration root for the kubectl no-cache marker: {source}")]
    ConfigRoot {
        /// The resolver's typed error.
        #[source]
        source: CliError,
    },
    /// A relative configuration root needed the working directory as its anchor and the
    /// lookup failed (a since-removed working directory, a permission). No default or
    /// ambient substitute exists.
    #[error(
        "cannot read the working directory to anchor the relative configuration root: {source}"
    )]
    CurrentDir {
        /// The read error.
        #[source]
        source: std::io::Error,
    },
    /// The marker location could not be resolved under the pure policy: a missing or
    /// unusable Windows machine-local data dir, an unanchorable relative root.
    #[error("the kubectl no-cache marker location could not be resolved: {0}")]
    Location(#[from] MarkerLocationError),
    /// The marker could not be prepared at the resolved location (an unsafe managed chain
    /// or an unsafe existing entry, left exactly as it was).
    #[error("the kubectl no-cache marker could not be prepared: {0}")]
    Prepare(#[from] MarkerPrepareError),
}

/// Snapshots the marker's inputs from the ambient process environment once (ADR 0072) and
/// resolves the immutable [`MarkerLocation`] under the already-landed pure policy.
///
/// The override is read with one `std::env::var` — the one authorized ambient read of this
/// boundary (`apprafter-core/tests/guards.rs`, exact 49 → 51) — and takes the same shape
/// [`crate::target::default_config_root`] reads with, so a non-UTF-8 value counts as absent
/// and an empty one collapses to the platform default, exactly as
/// [`config_root_from_override`] collapses it. The working directory is captured only when
/// the resolved root is relative: an already-absolute root — the platform default, or an
/// explicit override that is itself absolute — never consults it, so a failing lookup
/// cannot sink an acquisition that does not need one, while a relative explicit root is
/// anchored against the captured directory or refused. The Windows machine-local data dir
/// is looked up only for the platform-default branch there (a non-empty override on
/// Windows, and the whole Unix dispatch, skip the lookup). The pure policy then resolves
/// the location from the already-resolved root —
/// [`crate::target::default_config_root`] is never called again.
pub fn snapshot_location() -> Result<MarkerLocation, ProcessEnvError> {
    let raw = std::env::var(crate::target::CONFIG_DIR_ENV).ok();
    let config_root = config_root_from_override(raw.clone())
        .map_err(|source| ProcessEnvError::ConfigRoot { source })?;
    let working_dir = if config_root.is_relative() {
        Some(crate::paths::current_dir().map_err(|source| ProcessEnvError::CurrentDir { source })?)
    } else {
        None
    };
    let windows_local_data_dir = if cfg!(windows) && raw.as_deref().is_none_or(str::is_empty) {
        crate::paths::local_data_dir()
    } else {
        None
    };
    marker_location_for_legacy_process_env(
        &config_root,
        raw.as_deref(),
        windows_local_data_dir.as_deref(),
        working_dir.as_deref(),
    )
    .map_err(Into::into)
}

/// The legacy command factory (ADR 0072): snapshot the ambient inputs, prepare the retained
/// marker at the resolved location, then — and only then — hand back the caller's command
/// stamped with exactly one nonempty `--cache-dir <marker path>` pair. The program is kept
/// exactly as given. A snapshot or preparation failure returns the typed
/// [`ProcessEnvError`] and builds no command at all: nothing is launched, there is no
/// fallback.
pub fn command(program: impl AsRef<OsStr>) -> Result<Command, ProcessEnvError> {
    let location = snapshot_location()?;
    command_from_location(&location, program)
}

/// [`command`] for an already-resolved [`MarkerLocation`]: the seam the factory itself runs
/// through, so a caller (and a test) that resolved the location some other way — an
/// explicit-root embedding, a fixture — exercises the identical prepared-factory path
/// ([`prepare_marker`] first, whose failure yields no command, then
/// `PreparedMarker::command`). The policy is spelled here once, never duplicated.
pub fn command_from_location(
    location: &MarkerLocation,
    program: impl AsRef<OsStr>,
) -> Result<Command, ProcessEnvError> {
    let prepared = prepare_marker(location)?;
    Ok(prepared.command(program))
}
