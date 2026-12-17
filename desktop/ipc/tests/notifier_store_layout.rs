// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! WI-968: the notifier store's own APP-DATA LAYOUT fixtures — the store
//! opens and refuses on the directory layouts an ordinary desktop actually
//! has. The accepted [`notifier_service.rs`](self::service_harness) mounting
//! pattern is repeated here: the `notifier_record.rs` harness rides along
//! whole and the production leaves (`inbox`, `instance_lock`,
//! `target_toggles`, `service`) are mounted exactly the way production
//! wiring mounts them, so every `super::` sibling route lands on this
//! file's root re-exports. Every test this file adds is named `layout_`,
//! so the harness's own tests stay distinguishable.
//!
//! The reported failure (WI-968): an ordinary owner-controlled app-data
//! root — the platform-created directory, 0755 on Unix, an inherited
//! non-protected DACL on Windows — refused the strict precheck, so the
//! native runtime answered "the notifier store could not be opened"
//! forever and never produced a pulse or an inbox. These fixtures pin the
//! SUPPORTED ordinary layouts (a real directory, this account's, not
//! writable by any other account — traversable and listable is fine,
//! because the confidential content lives in the app-owned private
//! notifier child beneath it), the reopen-with-old-data path, and every
//! genuinely unsafe shape's DISTINCT refusal with the disk left exactly
//! as it stood. Fixtures are owned temp dirs with ordinary subdirectories;
//! hostile shapes are installed with the existing `owner_only::pretend`
//! seam and literal chmods on owned paths only; bytes are compared before
//! and after every refused call. No host probe, no live resource, no wall
//! clock, no real store, home, SSH, OS auth or cluster, and no Cyrillic.

#[path = "notifier_record.rs"]
pub mod record_harness;

// The mounted leaves' `super::`/`super::super` sibling routes land HERE,
// so this root re-exports exactly the modules the production tree names.
pub use record_harness::identity;
pub use record_harness::items_pipeline::{approvals, engine, gaps, inputs, items, reader};
pub use record_harness::record;
pub use record_harness::words;

#[path = "../../src-tauri/src/notifier/inbox.rs"]
pub mod inbox;

#[path = "../../src-tauri/src/notifier/instance_lock.rs"]
pub mod instance_lock;

#[path = "../../src-tauri/src/notifier/target_toggles.rs"]
pub mod target_toggles;

#[path = "../../src-tauri/src/notifier/service.rs"]
pub mod service;

use std::convert::Infallible;
use std::path::PathBuf;

#[cfg(unix)]
use std::os::unix::fs::symlink;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
#[cfg(unix)]
use std::path::Path;

use apprafter_core::fixtures::report::{fixed_now, status as fixture_status, StatusCase};

use cli_core::owner_only;

use inbox::StoreKey;
use service::{NotifierService, ObserveInput, ServiceError};

/// The accepted pipeline's own declared target.
const TARGET: &str = "layout-fixture";
/// The standard effective own cadence: 60 s.
const CADENCE: u64 = 60_000;
/// A snapshot instant above every fixture stamp and far inside retention.
const SNAP_NOW: u64 = 1_000_000;
/// The store's validated key bytes (ASCII lower hex).
const KEY: [u8; 16] = *b"0123456789abcdef";

// ── Producer helpers: every fact through the real seams ────────────────

/// The scripted clock: answers one declared instant.
struct ScriptedClock(u64);

impl reader::Clock for ScriptedClock {
    fn now_millis(&mut self) -> u64 {
        self.0
    }
}

/// The scripted reader: answers its one fixture report.
struct ScriptedReader {
    report: Box<apprafter_core::status::StatusReport>,
}

impl reader::ClusterReader for ScriptedReader {
    type Error = Infallible;

    fn read(
        &mut self,
        _target: &str,
        _at: u64,
    ) -> Result<apprafter_core::status::StatusReport, Infallible> {
        Ok((*self.report).clone())
    }
}

/// The declared fixture read for the target at the fixture instant.
fn sample(case: StatusCase, at: u64) -> reader::SampledReport {
    let mut report = fixture_status(case, fixed_now()).expect("a pure core fixture read");
    report.target.name = TARGET.to_string();
    let mut clock = ScriptedClock(at);
    let mut scripted = ScriptedReader {
        report: Box::new(report),
    };
    reader::read_sampled(&mut scripted, &mut clock, TARGET)
        .expect("the scripted reader answers for its target")
}

/// One actual-check observation through the service at the instant.
fn observe(
    svc: &NotifierService,
    case: StatusCase,
    at: u64,
) -> Result<service::ObserveOutcome, ServiceError> {
    let sampled = sample(case, at);
    svc.observe(
        TARGET,
        ObserveInput {
            sampled: &sampled,
            effective_cadence_ms: CADENCE,
            found_at: at,
            mode: engine::ObservationMode::ActualCheck {
                effective_cadence_ms: CADENCE,
            },
            cause: None,
            last_contact: Some(at),
        },
    )
}

// ── Layout fixtures ─────────────────────────────────────────────────────

/// An owned outer dir, and inside it an ORDINARY app-data root: created by
/// the plain platform creator (`std::fs::create_dir`), as Tauri and older
/// releases do — default mode on Unix (tightened to exactly `0755`), the
/// inherited folder ACL on Windows. Nothing owner-only about it.
fn ordinary_root() -> (owner_only::TempDir, PathBuf) {
    let outer = owner_only::temp_dir("apprafter-wi968-").expect("an owned fixture outer dir");
    let root = outer.path().join("appdata");
    std::fs::create_dir(&root).expect("the ordinary app-data root is created");
    #[cfg(unix)]
    std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o755))
        .expect("the ordinary root is exactly 0755");
    (outer, root)
}

/// The validated store key.
fn key() -> StoreKey {
    StoreKey::from_bytes(&KEY).expect("a declared ASCII lower-hex key")
}

/// The notifier child's path under a root.
#[cfg(unix)]
fn notifier_dir(root: &Path) -> PathBuf {
    root.join("notifier")
}

/// The inbox file's exact path for the key (the documented layout).
#[cfg(unix)]
fn inbox_file(root: &Path) -> PathBuf {
    notifier_dir(root).join(format!("inbox-{}.json", key().hex()))
}

/// The mode of an owned path, when the platform has modes.
#[cfg(unix)]
fn mode_of(path: &Path) -> u32 {
    std::fs::symlink_metadata(path)
        .expect("the path exists")
        .permissions()
        .mode()
}

// ── 1: the ordinary supported layout opens, produces, and reopens ──────

/// WI-968's reported failure: an ordinary owner-controlled app-data root
/// (0755, this account's, not writable by any other account) establishes a
/// PRIVATE notifier store — the child owner-only from its creation —
/// produces a real history row and a persisted toggle, and a REOPEN keeps
/// both. The root itself is never chmodded, healed or deleted.
#[test]
fn layout_service_opens_produces_and_reopens_on_an_ordinary_root() {
    let (_outer, root) = ordinary_root();

    // First launch: the store opens on the ordinary root and the private
    // child appears with the strict protection the app gives its own data.
    let svc = NotifierService::open(&root, key()).expect("the ordinary root opens the store");
    #[cfg(unix)]
    assert_eq!(
        mode_of(&notifier_dir(&root)) & 0o777,
        0o700,
        "the app's notifier child is owner-only from its creation"
    );
    let _root_mode_before: Option<u32> = {
        #[cfg(unix)]
        {
            Some(mode_of(&root) & 0o777)
        }
        #[cfg(not(unix))]
        {
            None
        }
    };

    // A real failing-backup read commits a real unread history row.
    let outcome = observe(&svc, StatusCase::BackupsFailing, 1_000).expect("the check commits");
    assert!(
        !outcome.commit.events.is_empty(),
        "the failing backup emits its row: {outcome:?}"
    );
    let snap = svc.snapshot(SNAP_NOW).expect("the snapshot answers");
    assert_eq!(snap.items.len(), 1, "the history row is there");
    assert_eq!(snap.unread, 1);
    // One explicit toggle persists beside the history.
    svc.toggle_set(TARGET, None, false)
        .expect("the toggle persists");
    drop(svc);

    // The ordinary root stood untouched the whole time.
    #[cfg(unix)]
    assert_eq!(
        mode_of(&root) & 0o777,
        _root_mode_before.expect("a unix mode"),
        "the root's own mode is never chmodded"
    );
    assert!(root.is_dir(), "the root still stands");

    // Reopen: the legitimate old data is the store's starting state.
    let again = NotifierService::open(&root, key()).expect("the reopen answers");
    let snap = again.snapshot(SNAP_NOW).expect("the reopened snapshot");
    assert_eq!(snap.items.len(), 1, "the history row survived the reopen");
    assert_eq!(snap.unread, 1);
    let toggles = again.toggle_snapshot();
    assert!(
        !toggles.enabled(TARGET, None),
        "the explicit toggle survived the reopen"
    );
    let frame = again
        .observation(TARGET, CADENCE)
        .expect("the observation read answers")
        .expect("the saved observation survived the reopen");
    assert_eq!(frame.checked_at, Some(1_000), "the stamp survived");
    #[cfg(unix)]
    assert_eq!(
        mode_of(&inbox_file(&root)) & 0o777,
        0o600,
        "the store file stays owner-only"
    );
}

// ── 2: the genuinely unsafe roots still refuse, distinctly ─────────────

/// A world-writable root, a group-shared root, a foreign-owned root and a
/// symlinked root leaf each refuse with the SAME DISTINCT coded unit
/// (`NotConfidential`) — and leave the root exactly as they found it: no
/// chmod, no created child, no deleted data. Unix fixtures (the mode and
/// link levers).
#[cfg(unix)]
#[test]
fn layout_unsafe_roots_refuse_distinctly_and_leave_the_disk_standing() {
    use cli_core::owner_only::pretend;

    use instance_lock::{LockError, WriterLock};

    // World-writable: any account could plant or swap the notifier child.
    let (_outer, root) = ordinary_root();
    std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o777)).expect("the wide root");
    let error = WriterLock::acquire(&root).expect_err("a world-writable root refuses");
    assert_eq!(
        error,
        LockError::Refused(inbox::InboxError::NotConfidential),
        "the distinct coded refusal, never a generic IO error"
    );
    assert_eq!(mode_of(&root) & 0o777, 0o777, "no chmod");
    assert!(
        !notifier_dir(&root).exists(),
        "no notifier child was created under the refusal"
    );

    // Group-writable where the group is not this account's own private
    // group (the seam decides the group question, no host database).
    let (_outer, root) = ordinary_root();
    std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o775))
        .expect("the group-shared root");
    let _alone = pretend::group_alone(false);
    let error = WriterLock::acquire(&root).expect_err("a group-shared root refuses");
    assert_eq!(
        error,
        LockError::Refused(inbox::InboxError::NotConfidential),
        "the same distinct coded refusal for the other wide shape"
    );
    assert_eq!(mode_of(&root) & 0o777, 0o775, "no chmod");
    assert!(!notifier_dir(&root).exists(), "nothing was created");
    drop(_alone);

    // Foreign-owned: another account owns the container and can change it.
    let (_outer, root) = ordinary_root();
    let _foreign = pretend::foreign_owner(&root);
    let error = WriterLock::acquire(&root).expect_err("a foreign-owned root refuses");
    assert_eq!(
        error,
        LockError::Refused(inbox::InboxError::NotConfidential),
        "the distinct coded refusal for a foreign owner"
    );
    assert!(!notifier_dir(&root).exists(), "nothing was created");
    drop(_foreign);

    // A symlinked root leaf is refused before anything follows it.
    let outer = owner_only::temp_dir("apprafter-wi968-link-").expect("an owned outer dir");
    let real = outer.path().join("real");
    std::fs::create_dir(&real).expect("the real dir");
    let link = outer.path().join("appdata");
    symlink(&real, &link).expect("the root leaf is a symlink");
    let error = WriterLock::acquire(&link).expect_err("a symlinked root refuses");
    assert_eq!(
        error,
        LockError::Refused(inbox::InboxError::NotConfidential),
        "the distinct coded refusal for a link leaf"
    );
    assert!(
        !real.join("notifier").exists(),
        "the link was never followed into the real directory"
    );
}

/// A missing app-data root refuses with its own typed IO kind — distinct
/// from a privacy refusal — and nothing is created on the way (portable:
/// every platform refuses a missing root).
#[test]
fn layout_a_missing_root_refuses_distinctly_without_creating_it() {
    use instance_lock::{LockError, WriterLock};

    let outer = owner_only::temp_dir("apprafter-wi968-missing-").expect("an owned outer dir");
    let root = outer.path().join("never-created");
    let error = WriterLock::acquire(&root).expect_err("a missing root refuses");
    assert_eq!(
        error,
        LockError::Refused(inbox::InboxError::Io(std::io::ErrorKind::NotFound)),
        "the missing root's own typed refusal"
    );
    assert!(!root.exists(), "the missing root stays missing");
}

/// The strict precheck still governs what the APP OWNS under an ordinary
/// root: an existing wide notifier child refuses, is never chmodded or
/// healed, and opens once the account itself narrows it.
#[cfg(unix)]
#[test]
fn layout_a_wide_notifier_child_under_an_ordinary_root_still_refuses() {
    use instance_lock::{LockError, WriterLock};

    let (_outer, root) = ordinary_root();
    std::fs::create_dir(notifier_dir(&root)).expect("the wide child");
    std::fs::set_permissions(notifier_dir(&root), std::fs::Permissions::from_mode(0o755))
        .expect("the wide child is exactly 0755");
    let error = WriterLock::acquire(&root).expect_err("a wide notifier child refuses");
    assert_eq!(
        error,
        LockError::Refused(inbox::InboxError::NotConfidential),
        "the strict child check is unchanged"
    );
    assert_eq!(
        mode_of(&notifier_dir(&root)) & 0o777,
        0o755,
        "the wide child was never chmodded by the app"
    );

    // The account narrows it itself; the store then opens on the same root.
    std::fs::set_permissions(notifier_dir(&root), std::fs::Permissions::from_mode(0o700))
        .expect("the account narrows the child");
    NotifierService::open(&root, key()).expect("the narrowed child opens the store");
}

/// Existing sensitive data under a refusing root is left byte-identical:
/// an owner-only store file under a wide root survives every refused open
/// with its bytes, its mode and its directory's mode exactly as they were.
#[cfg(unix)]
#[test]
fn layout_a_refusal_mutates_no_existing_sensitive_data() {
    use cli_core::owner_only::pretend;

    use instance_lock::{LockError, WriterLock};

    let (_outer, root) = ordinary_root();
    std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o777)).expect("the wide root");
    std::fs::create_dir(notifier_dir(&root)).expect("the private child");
    std::fs::set_permissions(notifier_dir(&root), std::fs::Permissions::from_mode(0o700))
        .expect("the private child is narrowed");
    let bytes: &[u8] = b"{\"wi968\":true}";
    std::fs::write(inbox_file(&root), bytes).expect("the declared store bytes");
    std::fs::set_permissions(inbox_file(&root), std::fs::Permissions::from_mode(0o600))
        .expect("the store file is owner-only");
    let before = std::fs::read(inbox_file(&root)).expect("the bytes read back");

    for what in ["wide-root", "foreign-root"] {
        let guard = match what {
            "foreign-root" => Some(pretend::foreign_owner(&root)),
            _ => None,
        };
        let error = WriterLock::acquire(&root).expect_err("the unsafe root refuses");
        assert_eq!(
            error,
            LockError::Refused(inbox::InboxError::NotConfidential),
            "{what}: the distinct coded refusal"
        );
        assert_eq!(
            std::fs::read(inbox_file(&root)).expect("the bytes read back"),
            before,
            "{what}: the store file's bytes are untouched"
        );
        drop(guard);
    }
    assert_eq!(mode_of(&root) & 0o777, 0o777, "the root was never chmodded");
    assert_eq!(
        mode_of(&notifier_dir(&root)) & 0o777,
        0o700,
        "the child was never chmodded"
    );
    assert_eq!(
        mode_of(&inbox_file(&root)) & 0o777,
        0o600,
        "the store file was never touched"
    );
}

// ── 3: the second writer stays a typed busy state ───────────────────────

/// On an ordinary root, a held exclusive service makes a second open answer
/// the typed BUSY state — the second-instance verdict, distinct from every
/// privacy or IO refusal.
#[test]
fn layout_a_second_writer_on_an_ordinary_root_answers_busy() {
    let (_outer, root) = ordinary_root();
    let first = NotifierService::open(&root, key()).expect("the first writer opens");
    let error = match NotifierService::open(&root, key()) {
        Err(error) => error,
        Ok(_) => panic!("the second open must answer the busy state, never a second writer"),
    };
    assert!(
        matches!(error, ServiceError::Lock(instance_lock::LockError::Busy)),
        "the typed busy state, never a refusal: {error:?}"
    );
    drop(first);
    NotifierService::open(&root, key()).expect("the released lock opens again");
}
