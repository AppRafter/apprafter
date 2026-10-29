// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! `apprafter top`: the CLI's arm (plan §2.27e). The report is the core's
//! (`apprafter_core::top`, D.5-e): the arm reads the cluster through the core's one access
//! (`ClusterAccess`, overview B60), and the CLI's renderer (`render::top`) prints it in the
//! words `top` has always printed.

use apprafter_core::cluster::ClusterAccess;
use apprafter_core::top as report;
use apprafter_core::{CancellationToken, TargetRef};
use cli_core::Result;

use crate::commands::state_paths::resolve_state_paths;
use crate::context::{into_cli_error, into_cli_error_for};

/// `apprafter top`. Read-only throughout.
pub fn run() -> Result<()> {
    // D.5 B65 (B8 (5)): today's resolution — the store's privacy first, then the active
    // pointer — and a pointer that names a removed target is refused as such
    // (`target_not_found`), never read as a target with no cluster.
    let resolved = resolve_state_paths(None)?;
    let ctx = crate::context::legacy_context()?;
    let target = TargetRef::named(&ctx, &resolved.target_name).map_err(into_cli_error)?;
    let cancel = CancellationToken::new();
    // B63: the store's privacy, the server, kubectl, then the cache: a missing kubectl is said
    // before anything is decrypted or asked (B8 (3)). A lost age key keeps the CLI's own words,
    // its target and lost vault included (F16).
    let access =
        ClusterAccess::open(&ctx, &target, &cancel).map_err(into_cli_error_for(&ctx, &target))?;
    // D.4a T46: everything this command reads of the store is in hand; the store's key goes.
    crate::vault_access::end_secret_phase();
    let read = report::read_with(access.kube(), &cancel).map_err(into_cli_error)?;
    print!("{}", crate::render::top::screen(&read)?);
    Ok(())
}
