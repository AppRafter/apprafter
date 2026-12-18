// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! [`read_with_opener`], the shared-access seam B83's desktop reads go through, on owned
//! fixtures and controlled openers: the opener never runs when the header fails or the read
//! is already cancelled (B84 asks nothing), a cancel that lands inside a failing opener
//! stays a cancelled read (never an offline report), and an actual open failure degrades
//! into exactly the report [`read`] itself produces — for the owned [`ClusterAccess`] and
//! the shared `Arc<ClusterAccess>` shape alike. No real cluster, store opening or
//! `kubectl` run: every opener here refuses before any of that.

use std::sync::Arc;

use super::*;
use crate::cluster::NoClusterWhy;
use crate::target::testkit;

/// d5-a2's fixtures' epoch, as [`tests`](super::tests) reads it: the seam's `now` is
/// carried, never sampled — nothing here reads a clock.
fn now() -> DateTime<Utc> {
    DateTime::parse_from_rfc3339("2026-10-16T12:00:00Z")
        .expect("a test time")
        .with_timezone(&Utc)
}

/// One controlled open refusal: the target's cached kubeconfig is gone. An open failure,
/// never a cancel — the opener's own answer, whatever shape the caller holds.
fn refuse(target: &TargetRef, why: NoClusterWhy) -> CoreError {
    CoreError::NoCluster {
        target: target.name().to_string(),
        why,
    }
}

/// B64's order: the header runs before the opener. A state the header cannot read is the
/// read's error, and the opener never ran — not even to refuse.
#[test]
fn a_failed_header_means_the_opener_never_ran() {
    let (dir, ctx) = testkit::store(&["prod"], Some("prod"));
    testkit::seed_state_raw(&ctx, "prod", "{ not json");
    let target = TargetRef::named(&ctx, "prod").unwrap();
    let mut calls = 0;
    let err = read_with_opener(
        &ctx,
        &target,
        now(),
        &CancellationToken::new(),
        |_, _, _| -> CoreResult<ClusterAccess> {
            calls += 1;
            Err(refuse(&target, NoClusterWhy::NotCached))
        },
    )
    .expect_err("the header's error");
    assert_eq!(
        calls, 0,
        "the opener must not run before the header is true"
    );
    // The answer is the header's, not the opener's sentinel refusal.
    assert!(
        !matches!(err, CoreError::NoCluster { .. }),
        "the opener's refusal, not the header's: {err:?}"
    );
    drop(dir);
}

/// B84: a cancel that landed before the open asks nothing. The read is `Cancelled`, and
/// the opener never ran.
#[test]
fn a_precancelled_read_never_calls_the_opener() {
    let (dir, ctx) = testkit::store(&["prod"], Some("prod"));
    let target = TargetRef::named(&ctx, "prod").unwrap();
    let cancel = CancellationToken::new();
    cancel.cancel();
    let mut calls = 0;
    let err = read_with_opener(
        &ctx,
        &target,
        now(),
        &cancel,
        |_, _, _| -> CoreResult<ClusterAccess> {
            calls += 1;
            Err(refuse(&target, NoClusterWhy::NotCached))
        },
    )
    .expect_err("a cancelled read is an error");
    assert!(matches!(err, CoreError::Cancelled), "{err:?}");
    assert_eq!(calls, 0, "nothing was asked");
    drop(dir);
}

/// B84, inside the opener: a cancel that lands while it runs is the read's answer even
/// when the opener then fails for its own, earlier reason — `Cancelled` propagates, and
/// the refusal is never projected into an offline report.
#[test]
fn a_cancel_landing_in_a_failing_opener_stays_cancelled() {
    let (dir, ctx) = testkit::store(&["prod"], Some("prod"));
    let target = TargetRef::named(&ctx, "prod").unwrap();
    let cancel = CancellationToken::new();
    let err = read_with_opener(
        &ctx,
        &target,
        now(),
        &cancel,
        |_, target, cancel: &CancellationToken| -> CoreResult<ClusterAccess> {
            cancel.cancel();
            Err(refuse(target, NoClusterWhy::NotCached))
        },
    )
    .expect_err("a cancelled read is an error");
    assert!(matches!(err, CoreError::Cancelled), "{err:?}");
    drop(dir);
}

/// An actual opening failure is [`read`]'s own report — the seam is read's path, not a
/// second degradation. `read`'s opener refuses an unprovisioned target; an opener
/// refusing the same way through the seam produces the equal report, and the shared shape
/// the desktop holds (`Arc<ClusterAccess>`) produces it too: header true, the reach from
/// the error, every cluster section `NotChecked`, unknown counts (`None`, never 0).
#[test]
fn an_open_failure_is_reads_own_report_for_owned_and_shared_access() {
    let (dir, ctx) = testkit::store(&["prod"], Some("prod"));
    let target = TargetRef::named(&ctx, "prod").unwrap();

    // `read` itself, on the same target: its open refuses at the state read.
    let via_read = read(&ctx, &target, now(), &CancellationToken::new()).unwrap();

    // The owned shape through the seam, refusing exactly as `read`'s open does.
    let via_owned = read_with_opener(
        &ctx,
        &target,
        now(),
        &CancellationToken::new(),
        |_, target: &TargetRef, _| -> CoreResult<ClusterAccess> {
            Err(refuse(target, NoClusterWhy::NotProvisioned))
        },
    )
    .unwrap();
    assert_eq!(via_owned, via_read, "the seam is read's path");

    // The desktop's shape: one access behind an `Arc`, shared with the pool's other reads.
    let via_shared = read_with_opener(
        &ctx,
        &target,
        now(),
        &CancellationToken::new(),
        |_, target: &TargetRef, _| -> CoreResult<Arc<ClusterAccess>> {
            Err(refuse(target, NoClusterWhy::NotProvisioned))
        },
    )
    .unwrap();
    assert_eq!(via_shared, via_read, "shared shape, one report");

    // And the report itself is the degraded one (B64).
    assert_eq!(
        via_read.reach,
        ClusterReach::NoCluster {
            why: NoClusterWhy::NotProvisioned
        },
        "{:?}",
        via_read.reach
    );
    assert_eq!(via_read.platform, Section::NotChecked);
    assert_eq!(via_read.apps, Section::NotChecked);
    assert_eq!(via_read.plans, Section::NotChecked);
    assert_eq!(via_read.backups, None);
    assert_eq!(via_read.summary.health, Health::Unknown);
    assert_eq!(via_read.summary.approvals, None, "not read is None, not 0");
    assert_eq!(
        via_read.summary.problem_apps, None,
        "not read is None, not 0"
    );
    drop(dir);
}

/// The desktop's open is coalesced, so its failure reaches the seam shared
/// (`Arc<CoreError>`), not owned. The seam takes it by `Borrow<CoreError>`: the same
/// degradation as the owned error, byte for byte — identity and payload whole, never
/// cloned or rebuilt — and a shared `Cancelled` is still a cancelled read, never an
/// offline report.
#[test]
fn a_shared_arc_open_error_degrades_like_an_owned_one() {
    let (dir, ctx) = testkit::store(&["prod"], Some("prod"));
    let target = TargetRef::named(&ctx, "prod").unwrap();

    let via_owned = read_with_opener(
        &ctx,
        &target,
        now(),
        &CancellationToken::new(),
        |_, target: &TargetRef, _| -> CoreResult<Arc<ClusterAccess>> {
            Err(refuse(target, NoClusterWhy::NotCached))
        },
    )
    .unwrap();

    let shared: Arc<CoreError> = Arc::new(refuse(&target, NoClusterWhy::NotCached));
    let via_shared = read_with_opener(
        &ctx,
        &target,
        now(),
        &CancellationToken::new(),
        |_, _, _| -> Result<Arc<ClusterAccess>, Arc<CoreError>> { Err(Arc::clone(&shared)) },
    )
    .unwrap();
    assert_eq!(via_shared, via_owned, "one degradation, either error shape");

    let cancelled: Arc<CoreError> = Arc::new(CoreError::Cancelled);
    let err = read_with_opener(
        &ctx,
        &target,
        now(),
        &CancellationToken::new(),
        |_, _, _| -> Result<Arc<ClusterAccess>, Arc<CoreError>> { Err(Arc::clone(&cancelled)) },
    )
    .expect_err("a cancelled read is an error");
    assert!(matches!(err, CoreError::Cancelled), "{err:?}");
    drop(dir);
}
