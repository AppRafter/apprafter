// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! One access to a target's cluster (D.5 overview §3.2; B3 as ordered by B63, B70, B83, B84):
//! the one door every D.5 read goes through, in the CLI and the desktop alike.
//!
//! [`ClusterAccess::open`] checks, in doctor's order, that the store is this account's alone
//! (WI-475, GOTCHA-302: before any of it is read), that the target has a server, and that
//! `kubectl` resolves (before anything is decrypted or asked); then it opens the cached
//! kubeconfig through the secret store (on a locked store the client's `VaultAccess` decides),
//! writes it owner-only into the runtime dir, and checks its cancel last: a cancel that landed
//! while the store opened gets no copy (B84). Clones share that one copy (the desktop's
//! overlapping reads of one target, B83); the last one dropped removes it.
//!
//! [`ClusterReach`] is the one classification of a failure to open or read a cluster.

use std::path::Path;
use std::sync::Arc;

use cli_state::{State, StatePaths};
use miette::Diagnostic;
use serde::Serialize;

use crate::cancel::CancellationToken;
use crate::context::Context;
use crate::error::UiError;
use crate::error::{CoreError, CoreResult};
use crate::kube::{kube_error_kind, KubeErrorKind};
use crate::kube::{Kube, KubectlKube};
use crate::runtime::{materialise, MaterialisedKubeconfig};
use crate::target_ref::TargetRef;
use crate::tools::ToolId;

#[cfg(test)]
mod tests;

/// Why a target has no cluster to read (B3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum NoClusterWhy {
    /// Its state records no server: never provisioned, or destroyed.
    NotProvisioned,
    /// A server, and no kubeconfig cached for it.
    NotCached,
}

impl NoClusterWhy {
    /// The snake_case name the desktop's error fields carry.
    pub fn as_str(self) -> &'static str {
        match self {
            NoClusterWhy::NotProvisioned => "not_provisioned",
            NoClusterWhy::NotCached => "not_cached",
        }
    }

    /// The reason in the core's message; the CLI keeps its own two texts (B5, B71).
    pub(crate) fn reason(self) -> &'static str {
        match self {
            NoClusterWhy::NotProvisioned => "no server is provisioned for it",
            NoClusterWhy::NotCached => "no kubeconfig is cached for its server",
        }
    }
}

/// A target's cluster, opened ([`ClusterAccess::open`]): `kubectl` over a copy of the target's
/// kubeconfig that only this account can read, in the runtime dir. Clones share the copy (B83:
/// the desktop's overlapping reads of one target); the last one dropped removes it.
#[derive(Debug, Clone)]
pub struct ClusterAccess {
    kube: KubectlKube,
    file: Arc<MaterialisedKubeconfig>,
}

impl ClusterAccess {
    /// B63's order, each step before anything the next one reads or asks:
    /// 1. the store is this account's alone (`store_not_private`, WI-475);
    /// 2. the target's state records a server (`NoCluster { NotProvisioned }`: a target with no
    ///    cluster is told so before anything about tools);
    /// 3. `kubectl` resolves (`tool_not_found` / `tool_unsupported`), before any decryption or
    ///    prompt; a cancel that already landed refuses here, before the store is asked;
    /// 4. the secret store opens the cached kubeconfig — on a locked store the client's
    ///    `VaultAccess` decides: a held key, a terminal's window, a prompt or `store_locked` —
    ///    or there is none (`NoCluster { NotCached }`);
    /// 5. the copy is written owner-only in `ctx.runtime_dir()`;
    /// 6. `cancel` is checked: a cancel that landed meanwhile removes the copy and returns
    ///    `Cancelled` (B84).
    pub fn open(
        ctx: &Context,
        target: &TargetRef,
        cancel: &CancellationToken,
    ) -> CoreResult<ClusterAccess> {
        // (1) WI-475, GOTCHA-302: before any of the store is read — a state.json under a folder
        // another account owns could name its own cluster, and one it keeps closed reads as
        // absent (F1).
        cli_core::store_privacy::ensure_private(&ctx.store())?;
        // (2) The state. `State::load_or_default` reads a state file it cannot reach as absent
        // (`exists()` is false on EACCES, GOTCHA-173): one this account cannot reach is an
        // error naming it here, never a target with no cluster.
        let paths = StatePaths::for_active_target(&ctx.store(), target.name());
        let state_file = paths.state_file();
        if let Err(source) = state_file.try_exists() {
            return Err(cli_core::CliError::StorePathIo {
                path: state_file,
                source,
            }
            .into());
        }
        let Some(server) = State::load_or_default(&paths)?.hetzner_cloud else {
            return Err(no_cluster(target, NoClusterWhy::NotProvisioned));
        };
        // (3) Doctor's order: kubectl before anything is decrypted or asked.
        ctx.tools().resolve(ToolId::Kubectl)?;
        // B84, ADR 0068 §8: a cancel that landed before the store is asked (the app's lock
        // between a read's check and its open) asks nothing and decrypts nothing.
        cancel.check()?;
        // (4) The cache, through the secret store: its privacy check, its lock, its key.
        let Some(body) = ctx.secrets().cached_kubeconfig(&server, target.name())? else {
            return Err(no_cluster(target, NoClusterWhy::NotCached));
        };
        // (5) Owner-only, in the runtime dir; the clear text in memory goes with `body`.
        let file = materialise(ctx, &body)?;
        drop(body);
        // (6) B84: a cancel that landed while the store opened (the app's lock) gets no copy.
        if let Err(cancelled) = cancel.check() {
            drop(file);
            return Err(cancelled.into());
        }
        let kube = KubectlKube::new(ctx, &file)?;
        Ok(ClusterAccess {
            kube,
            file: Arc::new(file),
        })
    }

    /// The cluster API over this access's copy.
    pub fn kube(&self) -> &dyn Kube {
        &self.kube
    }

    /// The copy's path: the CLI's `platform status` re-check borrows it until D.10 (B14, B60).
    pub fn kubeconfig_path(&self) -> &Path {
        self.file.path()
    }
}

fn no_cluster(target: &TargetRef, why: NoClusterWhy) -> CoreError {
    CoreError::NoCluster {
        target: target.name().to_string(),
        why,
    }
}

/// How a read reached — or did not reach — a target's cluster (§3.2; B25 as changed by B70):
/// what the desktop's screens key their access state on. Decided by the access and the first
/// request only: a 403 on one kind is that section's "could not read" (B70), never a reach.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "status",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum ClusterReach {
    /// The cluster answered.
    Reached,
    /// Nothing to read: no server, or no kubeconfig cached for it.
    NoCluster { why: NoClusterWhy },
    /// The target store refused its secrets — locked with no key here, not private, a lock
    /// unfinished, a key missing, a cache that does not open, … (every
    /// `apprafter::secrets::` code): the store's own sentence, never "can't reach".
    StoreRefused { error: UiError },
    /// `kubectl` is not installed, or only as a shim that cannot be run.
    ToolMissing { error: UiError },
    /// The cluster's API did not answer: a refused connection, our own deadline.
    Unreachable { error: UiError },
    /// A 401: the cached credentials no longer open the cluster (B70).
    Unauthorized { error: UiError },
    /// The cluster answered and has no PlatformStack yet (the report's caller says so, B78).
    NotBootstrapped,
    /// Anything else — a 403 among them, and a cancel the caller did not drop first.
    Failed { error: UiError },
}

/// The codes of the target store's refusals — cli-core's lock refusals and the core's
/// `AgeKeyMissing`: one family, one reach.
const STORE_CODES: &str = "apprafter::secrets::";

impl ClusterReach {
    /// The one classification of a failure to open or read a cluster (doctor's Cluster rows
    /// are the template): what the desktop shows for a read that did not answer (§4.12), and
    /// what `status` records as its own reach (d5-d2a). A 401 is `Unauthorized`, no answer
    /// `Unreachable`; a 403 is `Failed` — on the first request the caller makes it that
    /// section's `NotRead` instead (B70). A cancel is the caller's to drop before it
    /// classifies (B20); here it is `Failed` too.
    pub fn from_error(e: &CoreError) -> ClusterReach {
        let error = || UiError::from(e);
        if let CoreError::NoCluster { why, .. } = e {
            return ClusterReach::NoCluster { why: *why };
        }
        if matches!(
            e,
            CoreError::Cli(cli_core::CliError::ExternalToolNotFound { .. })
                | CoreError::ToolUnsupported { .. }
        ) {
            return ClusterReach::ToolMissing { error: error() };
        }
        if e.code()
            .is_some_and(|code| code.to_string().starts_with(STORE_CODES))
        {
            return ClusterReach::StoreRefused { error: error() };
        }
        match kube_error_kind(e) {
            Some(KubeErrorKind::Unreachable) => ClusterReach::Unreachable { error: error() },
            Some(KubeErrorKind::Unauthorized) => ClusterReach::Unauthorized { error: error() },
            _ => ClusterReach::Failed { error: error() },
        }
    }
}
