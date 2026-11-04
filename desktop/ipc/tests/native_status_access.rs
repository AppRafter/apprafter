// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! WI-799: the Core seam the desktop's status read goes through (B83), pinned from outside
//! the core crate, beside its accepted desktop siblings. The native pool/adapter that will
//! hold the shared access is the NEXT accepted integration slice — no src-tauri leaf exists
//! yet to mount — so this pins exactly the contract that leaf will call: the seam is public
//! on the shapes the desktop holds (owned and `Arc<ClusterAccess>`), the desktop's opener
//! runs only after a true header and an untripped token, a cancel that lands inside a
//! failing opener is a cancelled read (never an offline report), and an open refusal is the
//! one Core-assembled report. Every store is a directory this test created under
//! `tempfile`; no opener touches a real cluster, store opening or `kubectl`.

use std::sync::Arc;

use apprafter_core::cancel::CancellationToken;
use apprafter_core::cluster::{ClusterAccess, ClusterReach, NoClusterWhy};
use apprafter_core::context::Context;
use apprafter_core::error::{CoreError, CoreResult};
use apprafter_core::status::{self, Health, Section};
use apprafter_core::target_ref::TargetRef;
use chrono::{DateTime, Utc};
use cli_core::target::{
    GlobalConfig, Target, TargetConfig, TargetCredentials, TARGET_STORE_VERSION,
};

/// The fixtures' epoch: the seam's `now` is carried, never sampled — nothing here reads a
/// clock.
fn now() -> DateTime<Utc> {
    DateTime::parse_from_rfc3339("2026-10-16T12:00:00Z")
        .expect("a test time")
        .with_timezone(&Utc)
}

/// A scratch store with the one target `name` (no token, no state file, no lock), the way
/// the desktop's fixture stores are seeded — public `cli_core` saves over a root this test
/// owns.
fn store(name: &str) -> (tempfile::TempDir, Context) {
    let dir = tempfile::tempdir().unwrap();
    let ctx = Context::for_desktop(dir.path().join("store"), "http://127.0.0.1:1")
        .with_home_dir(Some(dir.path().join("home")));
    cli_core::save_target(
        &ctx.store(),
        &Target {
            name: name.to_string(),
            config: TargetConfig {
                provider: "hetzner-cloud".into(),
                ..Default::default()
            },
            credentials: TargetCredentials::default(),
        },
    )
    .unwrap();
    cli_core::save_global_config(
        &ctx.store(),
        &GlobalConfig {
            active_target: name.into(),
            version: TARGET_STORE_VERSION,
        },
    )
    .unwrap();
    (dir, ctx)
}

/// One controlled open refusal — the cached kubeconfig is gone. An open failure, never a
/// cancel: the desktop opener's own answer, whatever shape the caller holds.
fn refuse(target: &TargetRef) -> CoreError {
    CoreError::NoCluster {
        target: target.name().to_string(),
        why: NoClusterWhy::NotCached,
    }
}

/// The seam takes the shapes the desktop holds — an owned access now, the pooled
/// `Arc<ClusterAccess>` the next slice will share between overlapping reads — and keeps
/// one Core-assembled report: header true, the reach from the refusal, every cluster
/// section `NotChecked`, unknown counts, `unknown` health.
#[test]
fn the_seam_takes_the_desktops_shapes_and_keeps_one_report() {
    let (dir, ctx) = store("prod");
    let target = TargetRef::named(&ctx, "prod").unwrap();

    let owned = status::read_with_opener(
        &ctx,
        &target,
        now(),
        &CancellationToken::new(),
        |_, target: &TargetRef, _| -> CoreResult<ClusterAccess> { Err(refuse(target)) },
    )
    .unwrap();

    let shared = status::read_with_opener(
        &ctx,
        &target,
        now(),
        &CancellationToken::new(),
        |_, target: &TargetRef, _| -> CoreResult<Arc<ClusterAccess>> { Err(refuse(target)) },
    )
    .unwrap();

    assert_eq!(owned, shared, "one report, whatever shape the caller holds");
    assert_eq!(owned.target.name, "prod");
    assert_eq!(
        owned.reach,
        ClusterReach::NoCluster {
            why: NoClusterWhy::NotCached
        },
        "{:?}",
        owned.reach
    );
    assert_eq!(owned.platform, Section::NotChecked);
    assert_eq!(owned.apps, Section::NotChecked);
    assert_eq!(owned.plans, Section::NotChecked);
    assert_eq!(owned.backups, None);
    assert_eq!(owned.summary.health, Health::Unknown);
    assert_eq!(owned.summary.approvals, None);
    assert_eq!(owned.summary.problem_apps, None);
    drop(dir);
}

/// B84 from the desktop side: a cancel that landed before the read asks nothing — the
/// desktop's opener never runs, and the answer is `Cancelled`, never a report.
#[test]
fn a_precancelled_read_never_reaches_the_desktops_opener() {
    let (dir, ctx) = store("prod");
    let target = TargetRef::named(&ctx, "prod").unwrap();
    let cancel = CancellationToken::new();
    cancel.cancel();
    let calls = std::cell::Cell::new(0u32);
    let err = status::read_with_opener(
        &ctx,
        &target,
        now(),
        &cancel,
        |_, target: &TargetRef, _| -> CoreResult<Arc<ClusterAccess>> {
            calls.set(calls.get() + 1);
            Err(refuse(target))
        },
    )
    .expect_err("a cancelled read is an error");
    assert!(matches!(err, CoreError::Cancelled), "{err:?}");
    assert_eq!(calls.get(), 0, "B84: nothing is asked");
    drop(dir);
}

/// A cancel that lands inside the desktop's opener — while the pool is opening, say — is
/// the read's answer even when the opener then fails for its own, earlier reason:
/// `Cancelled` propagates, and the refusal is never projected into an offline report.
#[test]
fn a_cancel_landing_in_the_desktops_opener_is_cancelled_not_offline() {
    let (dir, ctx) = store("prod");
    let target = TargetRef::named(&ctx, "prod").unwrap();
    let cancel = CancellationToken::new();
    let err = status::read_with_opener(
        &ctx,
        &target,
        now(),
        &cancel,
        |_, target: &TargetRef, cancel: &CancellationToken| -> CoreResult<Arc<ClusterAccess>> {
            cancel.cancel();
            Err(refuse(target))
        },
    )
    .expect_err("a cancelled read is an error");
    assert!(matches!(err, CoreError::Cancelled), "{err:?}");
    drop(dir);
}
