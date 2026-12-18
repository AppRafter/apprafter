// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The tool-path seam the mounted `reads.rs` leaf expects (WI-1081): the production
//! type is `crate::env::ToolSearchPath` in the desktop crate, where it lives beside
//! the whole process-environment allow-list it belongs to. This harness fixture
//! reproduces exactly the contract `reads.rs` consumes — `ToolSearchPath::known`
//! (path, source) and `get() -> (path, source)` — over an owned pair, so the
//! mounted adapter compiles against the real two-value seam and its one local read
//! resolves tools through it, reading no process environment of its own. The
//! production type's extra behavior (the macOS login-shell probe, the search bound)
//! never runs here: these harnesses exercise the registry and the cluster reads,
//! whose answers never touch a tool.

use std::ffi::OsString;
use std::sync::Arc;

use apprafter_core::PathSource;

/// The shell's tool search path, as `reads.rs` holds it: the resolved search path
/// and the source it came from, owned once and cloned per read.
#[derive(Clone, Debug)]
pub struct ToolSearchPath(Arc<(OsString, PathSource)>);

impl ToolSearchPath {
    /// [`crate::env::ToolSearchPath::known`]'s exact signature: a known path and
    /// the source that names it.
    pub fn known(path: OsString, source: PathSource) -> Self {
        Self(Arc::new((path, source)))
    }

    /// The search path and its source, exactly what the Add-source inspection
    /// hands Core's context.
    pub fn get(&self) -> (OsString, PathSource) {
        self.0.as_ref().clone()
    }
}
