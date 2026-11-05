// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The contact half's own gates (WI-817, B24): a real service on real files
//! at an owned root — the contact-only commit preserves a POPULATED frame
//! (checkpoint bytes, the checked-at stamp, the gap rows with their read
//! flags), a first contact stamps no actual check, an older stamp never
//! rewinds or rewrites, an observe merges the fresh durable contact under
//! the hold, concurrent records preserve the durable stamp, and the same
//! owned store reopens with the contact intact while another store stays
//! isolated.

use std::sync::Arc;

use apprafter_core::cluster::ClusterReach;
use apprafter_core::status::{Health, Section, StatusReport, StatusSummary, TargetHeader};

use super::super::super::engine::ObservationMode;
use super::super::super::inbox::StoreKey;
use super::super::super::reader::SampledReport;
use super::super::{NotifierService, ObserveInput};

const CADENCE: u64 = 60_000;
const KEY: [u8; 16] = *b"fedcba9876543210";

fn key() -> StoreKey {
    StoreKey::from_bytes(&KEY).expect("a valid store key")
}

/// One status sample, the shape the observation pipeline takes whole: the
/// header named, every cluster section not asked, the reach a test picks.
fn sample(target: &str, reach: ClusterReach, at: u64) -> SampledReport {
    let mut report = StatusReport {
        target: TargetHeader {
            name: target.to_string(),
            cluster_name: None,
            tier: None,
            provider: None,
        },
        reach,
        platform: Section::NotChecked,
        backups: None,
        apps: Section::NotChecked,
        plans: Section::NotChecked,
        summary: StatusSummary {
            health: Health::Unknown,
            approvals: None,
            problem_apps: None,
            platform_version: None,
            upgrade_available: None,
            node_disk_pressure: false,
        },
    };
    report.target.name = target.to_string();
    SampledReport {
        report,
        checked_at: at,
    }
}

fn unreachable_ui() -> apprafter_core::UiError {
    apprafter_core::UiError {
        code: Some("apprafter::cluster::kube_failed".into()),
        message: "no answer within the bound".into(),
        help: None,
        causes: Vec::new(),
        fields: Default::default(),
    }
}

fn observe(service: &Arc<NotifierService>, sampled: &SampledReport, last_contact: Option<u64>) {
    service
        .observe(
            "prod",
            ObserveInput {
                sampled,
                effective_cadence_ms: CADENCE,
                found_at: sampled.checked_at,
                mode: ObservationMode::ActualCheck {
                    effective_cadence_ms: CADENCE,
                },
                cause: None,
                last_contact,
            },
        )
        .expect("the observation commits");
}

#[test]
fn d5_b24_contact_only_commit_preserves_the_checkpoint_and_the_checked_at() {
    let root = cli_core::owner_only::temp_dir("b24-contact-preserve").expect("an owned root");
    let service = Arc::new(NotifierService::open(root.path(), key()).expect("the service"));
    // A POPULATED frame: two unreachable actual checks mint the target's
    // offline gap row — counters, gap causes and read flags all live.
    observe(
        &service,
        &sample(
            "prod",
            ClusterReach::Unreachable {
                error: unreachable_ui(),
            },
            1_700_000_000_000,
        ),
        None,
    );
    observe(
        &service,
        &sample(
            "prod",
            ClusterReach::Unreachable {
                error: unreachable_ui(),
            },
            1_700_000_060_000,
        ),
        None,
    );
    let populated = service.snapshot(1_700_001_000_000).expect("snapshot").items;
    assert!(!populated.is_empty(), "the gap rows exist");
    service
        .mark(&[populated[0].id.clone()], true, 1_700_000_090_000)
        .expect("marked read");
    let before = service.snapshot(1_700_001_000_000).expect("snapshot");
    let before_obs = service
        .observation("prod", CADENCE)
        .expect("readable")
        .expect("a frame");

    let stamp = 1_700_000_500_000u64;
    assert_eq!(
        service
            .record_contact("prod", CADENCE, stamp)
            .expect("recorded"),
        Some(stamp)
    );

    let after = service.snapshot(1_700_001_000_000).expect("snapshot");
    assert_eq!(
        after.items, before.items,
        "rows, read flags and gap state stand"
    );
    let after_obs = service
        .observation("prod", CADENCE)
        .expect("readable")
        .expect("a frame");
    assert_eq!(
        after_obs.checkpoint, before_obs.checkpoint,
        "the checkpoint is verbatim"
    );
    assert_eq!(
        after_obs.checked_at, before_obs.checked_at,
        "the actual-check stamp stands"
    );
    assert_eq!(after_obs.last_contact, Some(stamp));
    assert_eq!(
        after_obs.epoch,
        before_obs.epoch + 1,
        "one contact-only commit"
    );
}

#[test]
fn d5_b24_first_contact_without_a_frame_stamps_no_checked_at_and_reopens() {
    let root = cli_core::owner_only::temp_dir("b24-contact-first").expect("an owned root");
    let service = Arc::new(NotifierService::open(root.path(), key()).expect("the service"));
    assert_eq!(
        service
            .record_contact("prod", CADENCE, 5_000)
            .expect("recorded"),
        Some(5_000)
    );
    let saved = service
        .observation("prod", CADENCE)
        .expect("readable")
        .expect("a frame");
    assert_eq!(saved.last_contact, Some(5_000));
    assert_eq!(saved.checked_at, None, "no actual check was stamped");
    assert!(
        service.snapshot(6_000).expect("snapshot").items.is_empty(),
        "no events for a contact without a status"
    );

    // The same owned store reopens with the contact intact; another store
    // stays isolated.
    drop(service);
    let reopened = NotifierService::open(root.path(), key()).expect("the reopened service");
    let saved = reopened
        .observation("prod", CADENCE)
        .expect("readable")
        .expect("a frame");
    assert_eq!(saved.last_contact, Some(5_000));
    assert_eq!(saved.checked_at, None);
    let other_root = cli_core::owner_only::temp_dir("b24-contact-isolated").expect("an owned root");
    let other = NotifierService::open(other_root.path(), key()).expect("the other store");
    assert!(other
        .observation("prod", CADENCE)
        .expect("readable")
        .is_none());
}

#[test]
fn d5_b24_an_older_contact_stamp_never_rewinds_or_rewrites() {
    let root = cli_core::owner_only::temp_dir("b24-contact-monotone").expect("an owned root");
    let service = Arc::new(NotifierService::open(root.path(), key()).expect("the service"));
    service
        .record_contact("prod", CADENCE, 10_000)
        .expect("recorded");
    let before = service
        .observation("prod", CADENCE)
        .expect("readable")
        .expect("a frame");
    assert_eq!(
        service
            .record_contact("prod", CADENCE, 9_000)
            .expect("recorded"),
        Some(10_000),
        "the durable stamp stands"
    );
    let after = service
        .observation("prod", CADENCE)
        .expect("readable")
        .expect("a frame");
    assert_eq!(after.epoch, before.epoch, "an older stamp writes nothing");
    assert_eq!(after.last_contact, Some(10_000));
}

#[test]
fn d5_b24_observe_merges_the_fresh_durable_contact_under_the_hold() {
    let root = cli_core::owner_only::temp_dir("b24-contact-merge").expect("an owned root");
    let service = Arc::new(NotifierService::open(root.path(), key()).expect("the service"));
    service
        .record_contact("prod", CADENCE, 5_000)
        .expect("recorded");
    // A cycle observation whose own durable read predates the foreground
    // contact: its caller stamp is the older one and must not rewind.
    observe(
        &service,
        &sample("prod", ClusterReach::Reached, 2_000),
        Some(2_000),
    );
    let saved = service
        .observation("prod", CADENCE)
        .expect("readable")
        .expect("a frame");
    assert_eq!(
        saved.last_contact,
        Some(5_000),
        "the fresh durable contact wins"
    );
    assert_eq!(
        saved.checked_at,
        Some(2_000),
        "the actual check stamps itself"
    );
}

#[test]
fn d5_b24_concurrent_contact_records_preserve_the_durable_stamp() {
    let root = cli_core::owner_only::temp_dir("b24-contact-concurrent").expect("an owned root");
    let service = Arc::new(NotifierService::open(root.path(), key()).expect("the service"));
    let handles: Vec<_> = (0..8)
        .map(|i| {
            let service = Arc::clone(&service);
            std::thread::spawn(move || {
                service.record_contact("prod", CADENCE, 1_000 + i).unwrap();
            })
        })
        .collect();
    for handle in handles {
        handle.join().expect("no panic");
    }
    let saved = service
        .observation("prod", CADENCE)
        .expect("readable")
        .expect("a frame");
    assert_eq!(
        saved.last_contact,
        Some(1_007),
        "stamps 1_000 + i for 0..8: the max is 1_007"
    );
    // The frame still restores: the strict gate validates it whole.
    assert!(service.observation("prod", CADENCE).is_ok());
}
