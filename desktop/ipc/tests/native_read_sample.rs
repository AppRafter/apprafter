// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! WI-807: the actual status sample instant, carried through the REAL coalesced
//! adapter. Unlike the scripted-dispatcher harnesses, this mounts the real
//! [`CoreReads`] — Core's own `status::read_with_opener` over the pool's shared
//! open — inside the real class-aware [`Registry`], over a store fixture this
//! test owns: one saved target with no credentials and no state, whose shared
//! open refuses (`NotProvisioned`) before any tool, secret or network is asked.
//! The answer is Core's own degraded [`StatusReport`] — no desktop-side rebuild.
//!
//! What the tests prove, one line each:
//! - the adapter samples its clock exactly once per status read, BEFORE it, and
//!   every coalesced consumer — foreground and notifier alike, plus a late
//!   joiner of the retained run — receives the same report and the same
//!   carried instant, though any fresh sample would answer later;
//! - a refused read (a target the store does not contain) answers the guard's
//!   own error and never samples the clock: no success is fabricated;
//! - the internal conversion into the notifier's [`SampledReport`] is a plain
//!   destructure of the carried fields — the report moves whole, the instant
//!   stays the read's sample even when the consumer's own clock moves on after
//!   receipt (no stamping at receipt).
//!
//! Mounted whole, publicly, the same way the accepted harnesses mount their
//! leaves (GOTCHA-524): the registry chain beside the adapter, and the pure
//! notifier sampling leaf its `SampledReport` comes from.

use std::sync::atomic::{AtomicU64, Ordering::SeqCst};
use std::sync::Arc;

use apprafter_core::cancel::CancellationToken;
use apprafter_core::cluster::{ClusterReach, NoClusterWhy};
use apprafter_core::context::Context;
use apprafter_core::error::CoreError;
use apprafter_core::fixtures::report::FIXED_EPOCH_MS;
use apprafter_core::status::{Health, Section, StatusReport};
use cli_core::target::{
    GlobalConfig, Target, TargetConfig, TargetCredentials, TARGET_STORE_VERSION,
};
use tempfile::TempDir;

#[path = "../../src-tauri/src/access_cell.rs"]
pub mod access_cell;
#[path = "../../src-tauri/src/access_pool.rs"]
pub mod access_pool;
#[path = "../../src-tauri/src/read_admission.rs"]
pub mod read_admission;
#[path = "../../src-tauri/src/read_interest.rs"]
pub mod read_interest;
#[path = "../../src-tauri/src/read_registry.rs"]
pub mod read_registry;
#[path = "../../src-tauri/src/read_runtime.rs"]
pub mod read_runtime;
#[path = "../../src-tauri/src/notifier/reader.rs"]
pub mod reader;
// The tool-path seam the mounted `reads.rs` consumes (`crate::env`, WI-1081): the
// real production type lives in the desktop crate's process-environment module;
// this fixture is its exact two-value contract, reading no environment.
#[path = "support/env_fixture.rs"]
pub mod env;
#[path = "../../src-tauri/src/reads.rs"]
pub mod reads;
#[path = "../../src-tauri/src/shared_access.rs"]
pub mod shared_access;
#[path = "../../src-tauri/src/shared_access_worker.rs"]
pub mod shared_access_worker;

use read_interest::InterestClass;
use read_registry::Registry;
use read_runtime::{Answer, Outcome};
use reader::SampledReport;
use reads::{CoreReads, Dispatcher, ReadAnswer, ReadKind};

/// The clock's first answer: the fixtures' own fixed epoch (d5-a2's B76), a
/// literal — no clock, no environment.
const T0: u64 = FIXED_EPOCH_MS;

/// A counting clock: its FIRST sample answers T0, every later sample would
/// answer a full minute later — so a resample can never impersonate the first
/// one, and the sample count is an honest bound on sampling.
struct Sampler {
    calls: AtomicU64,
}

impl Sampler {
    fn new() -> Self {
        Sampler {
            calls: AtomicU64::new(0),
        }
    }

    fn now(&self) -> u64 {
        T0 + self.calls.fetch_add(1, SeqCst) * 60_000
    }

    fn count(&self) -> u64 {
        self.calls.load(SeqCst)
    }
}

/// The adapter's clock: the sampler behind the `Fn` seam [`CoreReads`] holds.
fn clock(sampler: &Arc<Sampler>) -> Arc<dyn Fn() -> u64 + Send + Sync> {
    let sampler = Arc::clone(sampler);
    Arc::new(move || sampler.now())
}

/// A scratch store with the one target `name` (no token, no state file, no
/// lock), the way the desktop's fixture stores are seeded — public `cli_core`
/// saves over a root this test owns. Its shared open refuses before anything
/// external: no provisioned server, so no tool, no secret, no network.
fn store(name: &str) -> (TempDir, Context) {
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

/// The real adapter over the owned store fixture, inside the real registry,
/// with the sampler returned beside them. `dir` must outlive every wait — it
/// is the store the reads name their target against.
fn sample_registry(name: &str) -> (TempDir, Arc<Registry>, Arc<Sampler>) {
    let (dir, ctx) = store(name);
    let sampler = Arc::new(Sampler::new());
    let reads = CoreReads::new(ctx, clock(&sampler));
    (
        dir,
        Registry::new(Arc::new(reads) as Arc<dyn Dispatcher>),
        sampler,
    )
}

/// One status read's made answer, destructured for the assertions.
fn made_status(answer: Answer) -> (Box<StatusReport>, u64) {
    let Answer::Made(Outcome::Made(Ok(ReadAnswer::Status { report, checked_at }))) = answer else {
        panic!("the coalesced read answers with its status report");
    };
    (report, checked_at)
}

/// The real adapter samples ONCE, before the read; both classes and the late
/// joiner of the retained run share that one report and instant.
#[test]
fn the_real_adapter_samples_once_and_every_coalesced_consumer_shares_report_and_instant() {
    let (_dir, registry, sampler) = sample_registry("prod");
    let a = registry
        .join("prod", ReadKind::Status)
        .expect("the foreground joins");
    let b = registry
        .join_class(InterestClass::Notifier, "prod", ReadKind::Status)
        .expect("the notifier joins the same key");
    let (left, at_left) = made_status(a.wait());
    let (right, at_right) = made_status(b.wait());
    // One sample — the read's own, taken before it. Neither class restamped.
    assert_eq!(
        sampler.count(),
        1,
        "one status sample through the whole read"
    );
    assert_eq!(at_left, T0, "the foreground carries the read's own sample");
    assert_eq!(at_right, T0, "the notifier carries the very same sample");
    assert_eq!(left, right, "one report, shared whole");
    // Core's own degraded report — the real shared open refused before anything
    // external, and the report moved back whole from Core's own seam.
    assert_eq!(left.target.name, "prod");
    assert_eq!(
        left.reach,
        ClusterReach::NoCluster {
            why: NoClusterWhy::NotProvisioned
        },
        "{:?}",
        left.reach
    );
    assert_eq!(left.platform, Section::NotChecked);
    assert_eq!(left.apps, Section::NotChecked);
    assert_eq!(left.plans, Section::NotChecked);
    assert_eq!(left.backups, None);
    assert_eq!(left.summary.health, Health::Unknown);
    // A consumer joining the retained run shares the answer — the carried
    // instant with it — though any fresh sample would answer a minute later.
    let c = registry
        .join("prod", ReadKind::Status)
        .expect("the retained run admits a joiner");
    let (again, at_again) = made_status(c.wait());
    assert_eq!(
        sampler.count(),
        1,
        "the late joiner started no second read, no resample"
    );
    assert_eq!(at_again, T0, "the retained answer's instant, not a restamp");
    assert_eq!(again, right, "the retained answer, whole");
    drop(a);
    drop(b);
    drop(c);
}

/// A refused read answers the guard's own error and never samples: the clock
/// count proves no instant was taken into a success that does not exist — and
/// the same adapter's real read then carries its own single sample.
#[test]
fn a_refused_read_answers_its_error_and_never_a_sample() {
    let (dir, ctx) = store("prod");
    let sampler = Arc::new(Sampler::new());
    let reads = Arc::new(CoreReads::new(ctx, clock(&sampler)));
    let registry = Registry::new(Arc::clone(&reads) as Arc<dyn Dispatcher>);
    // The ghost target is refused by the named-target guard before anything
    // else runs — the clock count proves the guard precedes the sample.
    let error = reads
        .read("ghost", ReadKind::Status, &CancellationToken::new())
        .expect_err("a target the store does not contain is refused");
    let CoreError::TargetNotFound { name, available } = &*error else {
        panic!("the named-target guard answers, not anything else");
    };
    assert_eq!(name, "ghost");
    assert_eq!(
        available.len(),
        1,
        "the store names what it has: {available:?}"
    );
    assert_eq!(available[0], "prod");
    assert_eq!(sampler.count(), 0, "nothing sampled into a refusal");
    // The same adapter's real read: one sample, carried whole.
    let a = registry
        .join("prod", ReadKind::Status)
        .expect("the foreground joins");
    let (_report, at) = made_status(a.wait());
    assert_eq!(at, T0, "the real read carries its own single sample");
    assert_eq!(sampler.count(), 1, "still exactly one sample");
    drop(a);
    drop(dir);
}

/// The internal conversion into the notifier's sampled report: a plain
/// destructure of the carried fields — whole report, the read's instant — and
/// no stamping at receipt even when the consumer's clock moves on.
#[test]
fn a_status_answer_becomes_the_notifiers_sample_without_a_restamp() {
    let (_dir, registry, sampler) = sample_registry("prod");
    let a = registry
        .join("prod", ReadKind::Status)
        .expect("the foreground joins");
    let answer = a.wait();
    assert_eq!(sampler.count(), 1, "the read sampled once");
    // The conversion is straightforward: the carried fields move into the
    // existing `SampledReport` shape — no second sampler, no rebuild.
    let Answer::Made(Outcome::Made(Ok(ReadAnswer::Status { report, checked_at }))) = answer else {
        panic!("the read answers with its status report");
    };
    let sampled = SampledReport {
        report: *report,
        checked_at,
    };
    assert_eq!(sampled.checked_at, T0, "the read's own sample");
    assert_eq!(sampled.report.target.name, "prod", "the report moved whole");
    // The consumer's own clock moves on after receipt — the sample does not.
    let later = sampler.now();
    assert_ne!(
        later, sampled.checked_at,
        "a receipt-time stamp would answer the later value"
    );
    assert_eq!(
        sampled.checked_at, T0,
        "the carried instant is the read's, not the receipt's"
    );
    assert_eq!(
        sampler.count(),
        2,
        "the read's sample plus this deliberate consumer tick, nothing more"
    );
    drop(a);
}
