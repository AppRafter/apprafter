// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The owned-input producers (WI-688): the desktop's two disk-backed reads, done for real
//! over a target store this module seeds itself. The fixture families above answer reader
//! questions with typed fakes; these two cases are the opposite shape — no fake at all,
//! just a scratch root of our own ([`tempfile::TempDir`]), a desktop-shaped [`Context`]
//! over the store inside it, and one typed target config seeded through `cli_core`'s own
//! config-only save (no credentials file written) — so [`crate::status::read`] and
//! [`crate::target::show`] run their whole disk path: the header from the store, the
//! access open over the state file, the report from whatever the inputs honestly support.
//!
//! Ownership: every path the reads touch is under the one `TempDir` — the store and the
//! context's home and runtime dirs included. No default HOME, config root, user store,
//! credentials, provider, kube cluster or tool is named, read or launched — the seed's
//! config-only save writes no credentials file at all — and the unprovisioned target
//! refuses the access open before any kube is built, `target show` being disk-only. The
//! `TempDir`'s RAII removes exactly its own directory.
//!
//! Honesty: nothing is built, patched or normalized after a read. The failed-open status
//! is the reader's own `Ok` offline report untouched (`NoCluster`/`NotProvisioned`, every
//! cluster section `NotChecked`, the counts unknown, no backups); the shown server type
//! is the typed config fact the seed put on the target (`Some("cx22")`), carried out as
//! the report's own `server_type` field — never a status machine SKU.
//!
//! Determinism: the reads run at the fixtures' fixed epoch ([`super::FIXED_EPOCH_MS`] —
//! the one time seam the status read's `now` input supports), over fixed fictitious
//! names, and both public answers are portable across roots: the offline `StatusReport`
//! names no path, and the `target show` case projects exactly one Rust field — the
//! report's `server_type`, the report (and the two store paths it honestly carries)
//! dropped whole, never normalized. The private [`target_show`] helper keeps the full
//! report for the ownership assertions; the tests pin both facts. No environment, clock
//! or store outside the root is read or written.

use crate::cancel::CancellationToken;
use crate::error::CoreResult;
use crate::status::StatusReport;
use crate::target::TargetReport;
use crate::{Context, TargetRef};

/// The one target name the seed stores — a fixed fictitious `config.yaml` entry, never a
/// real target.
const TARGET_NAME: &str = "fixture-solo";
/// The seed's provider, as every fixture target's is.
const PROVIDER: &str = "hetzner-cloud";
/// The seed's region (Hetzner Nuremberg), fixed so the shown `region` is a constant.
const REGION: &str = "nbg1";
/// The seed's tier, fixed so the header's fallback tier and the shown tier level are.
const TIER: &str = "solo";
/// The seed's machine SKU: the typed config fact the `target show` case exists to show.
const SERVER_TYPE: &str = "cx22";

/// One scratch root, owned outright: the fixture's [`tempfile::TempDir`], the
/// desktop-shaped [`Context`] over the store inside it, and the one typed target
/// config (no credentials file) — no
/// token, no state file, no active pointer, no lock. Everything the reads below touch is
/// under the root; its removal stays with the `TempDir`'s RAII.
struct OwnedStore {
    /// The scratch root itself, kept for its `Drop`: its removal is the fixture's whole
    /// cleanup. Nothing in a feature build reads it — the tests below walk it directly
    /// (this scoped allow is exactly that, not a blanket).
    #[allow(dead_code)]
    root: tempfile::TempDir,
    ctx: Context,
}

impl OwnedStore {
    /// Seed the store with [`TARGET_NAME`]'s typed config through `cli_core`'s own
    /// config-only save: no raw state JSON, no business report written by hand — the seed
    /// is an *input* config, and every output below is a reader's own answer to it. The
    /// reads below need only this config, so no credentials file is written (or read).
    fn seed() -> Self {
        let root = tempfile::tempdir().expect("a scratch root of our own");
        let ctx = Context::for_desktop(root.path().join("store"), "http://127.0.0.1:1")
            .with_home_dir(Some(root.path().join("home")));
        cli_core::save_target_config(
            &ctx.store(),
            TARGET_NAME,
            &cli_core::TargetConfig {
                provider: PROVIDER.to_string(),
                region: Some(REGION.to_string()),
                default_tier: Some(TIER.to_string()),
                server_type: Some(SERVER_TYPE.to_string()),
                ..Default::default()
            },
        )
        .expect("the typed seed target config saves");
        Self { root, ctx }
    }

    /// The seeded target, resolved the way a desktop tab binds one.
    fn target(&self) -> TargetRef {
        TargetRef::named(&self.ctx, TARGET_NAME).expect("the seeded target exists")
    }
}

/// The real [`crate::status::read`] over this store, at the fixtures' fixed epoch — the
/// read's one time input, pinned where the caller's `now` seam is.
fn status_read(owned: &OwnedStore) -> CoreResult<StatusReport> {
    let target = owned.target();
    crate::status::read(
        &owned.ctx,
        &target,
        super::fixed_now(),
        &CancellationToken::new(),
    )
}

/// The real [`crate::target::show`] over this store.
fn target_show(owned: &OwnedStore) -> CoreResult<TargetReport> {
    let target = owned.target();
    crate::target::show(&owned.ctx, &target)
}

/// The failed-open `status` read, case `status-open-not-provisioned`: the real
/// [`crate::status::read`] over an owned store whose target is configured but
/// unprovisioned — its state records no server, so the access open refuses
/// `NoCluster { NotProvisioned }` before any kube is built — and the read answers the
/// honest offline report: `Ok`, every cluster section `NotChecked`, the counts unknown,
/// no backups. Never an error, and never a fabricated `Reached` report.
pub fn status_open_not_provisioned() -> CoreResult<StatusReport> {
    let owned = OwnedStore::seed();
    status_read(&owned)
}

/// The typed `target show` read, case `target-show-server-type`: the real
/// [`crate::target::show`] over the same owned seed, whose config carries the machine
/// SKU, projected to the one field the case is about — the report's own `server_type`
/// (`Some("cx22")` here), never a status machine SKU and never written after the read.
/// The projection is the whole answer: the dropped report keeps its two store paths (it
/// named its own root, honestly), so this value serializes byte-identically across fresh
/// roots; the private [`target_show`] keeps the full report for the ownership tests.
pub fn target_show_server_type() -> CoreResult<Option<String>> {
    let owned = OwnedStore::seed();
    target_show(&owned).map(|report| report.server_type)
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use serde_json::{json, Value};

    use super::*;
    use crate::cluster::{ClusterReach, NoClusterWhy};
    use crate::status::{Health, Section};
    use crate::target::{ProvisionedState, TokenPresence};

    /// This catalog, whole: the only two new names (the old 15 + 17 + 22 are untouched).
    const CATALOG: [&str; 2] = ["status-open-not-provisioned", "target-show-server-type"];

    /// Every file under `root`, sorted — what the seed made and the reads left alone.
    fn files_under(root: &Path) -> Vec<std::path::PathBuf> {
        let mut stack = vec![root.to_path_buf()];
        let mut found = Vec::new();
        while let Some(dir) = stack.pop() {
            for entry in std::fs::read_dir(&dir).expect("the owned root reads") {
                let path = entry.expect("a directory entry").path();
                if path.is_dir() {
                    stack.push(path);
                } else {
                    found.push(path);
                }
            }
        }
        found.sort();
        found
    }

    /// A producer result as the wire sees it.
    fn as_wire<T: serde::Serialize>(read: CoreResult<T>) -> Value {
        serde_json::to_value(read.expect("a fixture read")).expect("the wire value")
    }

    /// The failed-open report is the reader's own offline shape: the exact reach tag,
    /// every cluster section `NotChecked`, no backups, and the unknown-everything summary.
    #[test]
    fn open_not_provisioned_is_the_honest_offline_report() {
        let report = status_open_not_provisioned().expect("a failed-open read is Ok");
        assert_eq!(report.target.name, TARGET_NAME);
        assert!(matches!(
            report.reach,
            ClusterReach::NoCluster {
                why: NoClusterWhy::NotProvisioned
            }
        ));
        assert!(matches!(report.platform, Section::NotChecked));
        assert!(matches!(report.apps, Section::NotChecked));
        assert!(matches!(report.plans, Section::NotChecked));
        assert!(report.backups.is_none());
        assert_eq!(report.summary.health, Health::Unknown);
        assert_eq!(report.summary.problem_apps, None);
        assert_eq!(report.summary.approvals, None);
        assert_eq!(report.summary.platform_version, None);
        assert_eq!(report.summary.upgrade_available, None);
        assert!(!report.summary.node_disk_pressure);
    }

    /// The wire names the exact tags the desktop keys its access states on:
    /// `no_cluster`/`not_provisioned`, `not_checked`, null backups, the unknown summary —
    /// and a header that invents nothing the state does not say.
    #[test]
    fn the_failed_open_wire_names_the_exact_tags() {
        let owned = OwnedStore::seed();
        let wire = as_wire(status_read(&owned));
        assert_eq!(
            wire["reach"],
            json!({ "status": "no_cluster", "why": "not_provisioned" })
        );
        for section in ["platform", "apps", "plans"] {
            assert_eq!(wire[section], json!({ "status": "not_checked" }));
        }
        assert_eq!(wire["backups"], Value::Null);
        assert_eq!(wire["summary"]["health"], "unknown");
        assert_eq!(wire["summary"]["problemApps"], Value::Null);
        assert_eq!(wire["summary"]["approvals"], Value::Null);
        assert_eq!(wire["target"]["tier"], json!(TIER), "the config's tier");
        assert_eq!(
            wire["target"]["provider"],
            Value::Null,
            "the state says nothing; the header invents nothing"
        );
    }

    /// The ownership proof behind the projection (not the portable fixture claim): the
    /// shown target carries the seed's typed config facts — the machine SKU among them,
    /// exactly as `target show` reports it, with the two paths it honestly names being
    /// this root's own files.
    #[test]
    fn target_show_carries_the_typed_machine_sku() {
        let owned = OwnedStore::seed();
        let report = target_show(&owned).expect("a target show");
        assert_eq!(report.name, TARGET_NAME);
        assert_eq!(report.provider, PROVIDER);
        assert_eq!(report.region.as_deref(), Some(REGION));
        assert_eq!(report.default_tier.as_deref(), Some(TIER));
        assert_eq!(report.tier_level, Some(1));
        assert_eq!(report.server_type.as_deref(), Some(SERVER_TYPE));
        assert!(!report.is_cli_default, "no pointer was seeded");
        assert_eq!(
            report.token,
            TokenPresence {
                set: false,
                chars: None
            },
            "no token was seeded"
        );
        assert!(report.ssh_key.is_none());
        assert!(matches!(
            report.provisioned,
            ProvisionedState::NotProvisioned
        ));
        let store = owned.ctx.store();
        assert_eq!(
            report.config_file,
            store.target_config_file(TARGET_NAME).display().to_string(),
            "the config path is the owned root's own"
        );
        assert_eq!(
            report.credentials_file,
            store
                .target_credentials_file(TARGET_NAME)
                .display()
                .to_string()
        );
    }

    /// The seed owns only its scratch root: exactly what a typed config-only save
    /// writes — the target's `config.yaml` plus the store's `auth/.keep`
    /// sentinel; no state file, no global pointer, no lock, and no credentials file at
    /// all — and a refused open writes
    /// nothing and materialises no kubeconfig copy.
    #[test]
    fn the_seed_owns_its_root_and_a_refused_open_writes_nothing() {
        let owned = OwnedStore::seed();
        let store = owned.ctx.store();
        let credentials = store.target_credentials_file(TARGET_NAME);
        assert!(
            !credentials.exists(),
            "the config-only seed writes no credentials file: {credentials:?}"
        );
        let mut expected = vec![
            store.auth_keep_file(),
            store.target_config_file(TARGET_NAME),
        ];
        expected.sort();
        assert_eq!(
            files_under(owned.root.path()),
            expected,
            "exactly the typed seed"
        );
        let before = files_under(owned.root.path());
        let _ = status_read(&owned).expect("the honest report");
        assert_eq!(
            files_under(owned.root.path()),
            before,
            "the refused open left the store byte-for-byte alone"
        );
        assert!(
            !owned.ctx.runtime_dir().exists(),
            "no kubeconfig copy was materialised"
        );
    }

    /// The two public answers as the wire sees them, each from a fresh owned root: the
    /// offline report whole, and the target case's projected `server_type`.
    fn catalog() -> Vec<(&'static str, Value)> {
        vec![
            (
                "status-open-not-provisioned",
                as_wire(status_open_not_provisioned()),
            ),
            (
                "target-show-server-type",
                as_wire(target_show_server_type()),
            ),
        ]
    }

    /// Both portable answers serialize byte-identically across fresh roots: every call
    /// seeds its own scratch root, so equal bytes across calls are equal bytes across
    /// roots — and the projected field is the seeded typed config fact, whole.
    #[test]
    fn the_two_portable_cases_regenerate_byte_identical_across_fresh_roots() {
        assert_eq!(
            target_show_server_type().expect("a target show").as_deref(),
            Some(SERVER_TYPE),
            "the projection is the seeded typed config fact"
        );
        let once = catalog();
        let names: Vec<&str> = once.iter().map(|(name, _)| *name).collect();
        assert_eq!(names, CATALOG);
        for ((name, first), (_, second)) in once.into_iter().zip(catalog()) {
            let first = serde_json::to_vec(&first).expect("wire bytes");
            let second = serde_json::to_vec(&second).expect("wire bytes");
            assert_eq!(first, second, "{name} regenerated differently");
        }
    }
}
