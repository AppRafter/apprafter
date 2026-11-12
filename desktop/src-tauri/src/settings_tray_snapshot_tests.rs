// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The tray close snapshot's own proofs (WI-931): the nonblocking [`TrayCloseSettings`]
//! projection this store publishes beside the guarded [`Inner`]. Defaults and every
//! loaded combination of the two bits land in it; only a committed save or mark
//! publishes; a failed or refused write leaves the previous projection standing; a
//! restart reads what the file says; concurrent writers serialize on the last commit;
//! and the read answers while a writer holds the real inner mutex. The store API only,
//! over owned tempdirs: no callers, no window, no tray.

use std::fs;
use std::path::Path;
use std::sync::mpsc;
use std::time::Duration;

use apprafter_desktop_ipc::{AutoLock, Settings, Theme};

use super::{SettingsStore, TrayCloseSettings, FILE_NAME};
use crate::errors::DesktopError;
use crate::ops::test_clock::ManualClock;

const T0: u64 = 1_700_000_000_000;

/// The bound on the blocked reader's wait, not a pause: a snapshot that waited on the
/// writer mutex would answer long after this, and fail the test instead of hanging it.
const SNAPSHOT_BUDGET: Duration = Duration::from_secs(10);

fn load(dir: &Path) -> SettingsStore {
    SettingsStore::load(dir, &ManualClock::at(T0))
}

fn changed() -> Settings {
    Settings {
        theme: Theme::Light,
        lock_on_start: false,
        auto_lock: AutoLock::Min30,
        // Unlike the default, so a committed save visibly moves the projection's bit.
        close_to_tray: false,
        ..Settings::default()
    }
}

/// Every load outcome lands in the snapshot: the defaults, each combination of the two
/// bits a file may carry, and the defaults again where the load fell back to them.
#[test]
fn every_load_outcome_reads_into_the_snapshot() {
    // Defaults: close-to-tray on, nothing acknowledged, and nothing written by loading.
    let dir = tempfile::tempdir().unwrap();
    let store = load(dir.path());
    assert_eq!(
        store.tray_close_snapshot(),
        TrayCloseSettings {
            enabled: true,
            notice_seen: false,
        }
    );
    assert_eq!(store.get(), Settings::default());
    assert_eq!(store.notice(), None);

    // Each loaded combination of the preference and the acknowledgement, byte for byte
    // as a version-1 file may hold them.
    for (enabled, seen) in [(false, false), (true, true), (false, true)] {
        let dir = tempfile::tempdir().unwrap();
        fs::write(
            dir.path().join(FILE_NAME),
            format!(r#"{{"version":1,"closeToTray":{enabled},"closeToTrayNoticeSeen":{seen}}}"#),
        )
        .unwrap();
        let store = load(dir.path());
        assert_eq!(
            store.tray_close_snapshot(),
            TrayCloseSettings {
                enabled,
                notice_seen: seen
            },
            "closeToTray={enabled}, closeToTrayNoticeSeen={seen}"
        );
        assert_eq!(store.notice(), None, "a known file is no corruption");
    }

    // A newer file is left alone and the defaults it fell back to are what the snapshot
    // says — not the bytes it could not adopt.
    let dir = tempfile::tempdir().unwrap();
    let newer = r#"{"version":2,"closeToTray":false,"closeToTrayNoticeSeen":true}"#;
    fs::write(dir.path().join(FILE_NAME), newer).unwrap();
    let store = load(dir.path());
    assert!(store.notice().is_some());
    assert_eq!(
        store.tray_close_snapshot(),
        TrayCloseSettings {
            enabled: true,
            notice_seen: false,
        }
    );
    assert_eq!(
        fs::read_to_string(dir.path().join(FILE_NAME)).unwrap(),
        newer,
        "neither renamed nor rewritten by loading"
    );
}

/// A committed save and a committed mark each publish their own bit; the snapshot, the
/// locked reads and the file agree at every step, and a later save keeps the mark.
#[test]
fn a_committed_save_and_mark_publish_a_coherent_snapshot() {
    let dir = tempfile::tempdir().unwrap();
    let store = load(dir.path());
    store.set(changed()).unwrap();
    assert_eq!(
        store.tray_close_snapshot(),
        TrayCloseSettings {
            enabled: false,
            notice_seen: false,
        },
        "the save published its own bit"
    );
    store.acknowledge_close_to_tray_notice().unwrap();
    assert_eq!(
        store.tray_close_snapshot(),
        TrayCloseSettings {
            enabled: false,
            notice_seen: true,
        },
        "the mark published its bit beside the save's"
    );

    // A later save keeps the acknowledgement it holds and publishes both bits together.
    store
        .set(Settings {
            close_to_tray: true,
            ..changed()
        })
        .unwrap();
    let snapshot = store.tray_close_snapshot();
    assert_eq!(
        snapshot,
        TrayCloseSettings {
            enabled: true,
            notice_seen: true,
        }
    );
    assert_eq!(
        snapshot.notice_seen,
        store.close_to_tray_notice_seen(),
        "the snapshot agrees with the locked flag"
    );
    assert_eq!(
        snapshot.enabled,
        store.get().close_to_tray,
        "the snapshot agrees with the locked settings"
    );
    let reloaded = load(dir.path());
    assert_eq!(reloaded.tray_close_snapshot(), snapshot);
}

/// A save and a mark that cannot touch the file change neither the file nor the
/// published projection. The directory the file goes in turns out to be a file, which
/// every OS refuses.
#[test]
fn failed_saves_and_marks_leave_the_snapshot_unchanged() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("dir");
    fs::write(&dir, "x").unwrap();
    let store = load(&dir);
    let before = store.tray_close_snapshot();
    assert_eq!(
        before,
        TrayCloseSettings {
            enabled: true,
            notice_seen: false,
        },
        "the loaded defaults stand"
    );

    let err = store.set(changed()).unwrap_err();
    assert!(matches!(err, DesktopError::SettingsIo(_)), "{err:?}");
    let err = store.acknowledge_close_to_tray_notice().unwrap_err();
    assert!(matches!(err, DesktopError::SettingsIo(_)), "{err:?}");
    assert_eq!(
        store.tray_close_snapshot(),
        before,
        "neither failure published anything"
    );
    assert_eq!(store.get(), Settings::default(), "preferences untouched");
    assert!(!store.close_to_tray_notice_seen());
    assert_eq!(
        fs::read_to_string(&dir).unwrap(),
        "x",
        "the blocker was never written through"
    );
}

/// The same two failures with a projection already published: the bit the store holds
/// survives a save and a mark it could not commit. The write refusal comes from the
/// store directory's own mode; a drop guard restores it, so a failed assertion cannot
/// leave the fixture unremovable.
#[cfg(unix)]
#[test]
fn a_directory_that_refuses_writes_keeps_the_published_projection() {
    use std::os::unix::fs::PermissionsExt;

    // Restores the directory's mode on every path out of the scope, failure included.
    struct Writable<'a>(&'a Path);
    impl Drop for Writable<'_> {
        fn drop(&mut self) {
            let _ = fs::set_permissions(self.0, fs::Permissions::from_mode(0o755));
        }
    }

    let dir = tempfile::tempdir().unwrap();
    let store = load(dir.path());
    store.set(changed()).unwrap();
    store.acknowledge_close_to_tray_notice().unwrap();
    let before = store.tray_close_snapshot();

    fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o500)).unwrap();
    let _restore = Writable(dir.path());
    // A probe write must fail, or this test cannot say the saves were refused: root
    // writes into a mode-500 directory, so there is no refusal to test.
    assert!(
        fs::write(dir.path().join(".probe"), "x").is_err(),
        "this test cannot run as root: root writes into a mode-500 directory, so there \
         is no write refusal to test"
    );

    let err = store.set(changed()).unwrap_err();
    assert!(matches!(err, DesktopError::SettingsIo(_)), "{err:?}");
    let err = store.acknowledge_close_to_tray_notice().unwrap_err();
    assert!(matches!(err, DesktopError::SettingsIo(_)), "{err:?}");
    assert_eq!(
        store.tray_close_snapshot(),
        before,
        "the refused writes published nothing"
    );
    assert_eq!(store.get(), changed(), "preferences untouched");
    assert!(store.close_to_tray_notice_seen(), "the mark still stands");

    // Writable again, the same writers publish again — the projection was retained, not
    // stuck.
    drop(_restore);
    store
        .set(Settings {
            close_to_tray: true,
            ..changed()
        })
        .unwrap();
    assert_eq!(
        store.tray_close_snapshot(),
        TrayCloseSettings {
            enabled: true,
            notice_seen: true,
        }
    );
}

/// A mark that is refused on a file the store cannot adopt publishes nothing: the
/// loaded projection stands, the notice stands, the file stands.
#[test]
fn a_refused_mark_on_a_degraded_file_publishes_nothing() {
    // A newer file, left where it is.
    let dir = tempfile::tempdir().unwrap();
    let newer = r#"{"version":2,"closeToTray":false,"closeToTrayNoticeSeen":true}"#;
    fs::write(dir.path().join(FILE_NAME), newer).unwrap();
    let store = load(dir.path());
    let notice = store.notice().unwrap();
    let err = store.acknowledge_close_to_tray_notice().unwrap_err();
    assert!(matches!(err, DesktopError::SettingsIo(_)), "{err:?}");
    assert_eq!(
        store.tray_close_snapshot(),
        TrayCloseSettings {
            enabled: true,
            notice_seen: false,
        },
        "the defaults the load fell back to, not the file's own bits"
    );
    assert_eq!(store.notice().as_deref(), Some(notice.as_str()));
    assert_eq!(
        fs::read_to_string(dir.path().join(FILE_NAME)).unwrap(),
        newer,
        "byte for byte"
    );

    // An unreadable file, moved aside at load.
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join(FILE_NAME), "garbage").unwrap();
    let store = load(dir.path());
    assert!(store.notice().is_some());
    let err = store.acknowledge_close_to_tray_notice().unwrap_err();
    assert!(matches!(err, DesktopError::SettingsIo(_)), "{err:?}");
    assert_eq!(
        store.tray_close_snapshot(),
        TrayCloseSettings {
            enabled: true,
            notice_seen: false,
        }
    );
    assert!(!store.close_to_tray_notice_seen());
    assert_eq!(
        fs::read_to_string(dir.path().join(format!("{FILE_NAME}.corrupt-{T0}"))).unwrap(),
        "garbage",
        "the kept copy is the only file"
    );
}

/// What a committed save and mark wrote is what a restart reads back: the persisted
/// projection, the persisted settings, the persisted mark.
#[test]
fn a_restart_reads_the_persisted_projection() {
    let dir = tempfile::tempdir().unwrap();
    let store = load(dir.path());
    store.set(changed()).unwrap();
    store.acknowledge_close_to_tray_notice().unwrap();
    let before = store.tray_close_snapshot();
    assert_eq!(
        before,
        TrayCloseSettings {
            enabled: false,
            notice_seen: true,
        }
    );

    let reloaded = load(dir.path());
    assert_eq!(
        reloaded.tray_close_snapshot(),
        before,
        "the restart reads the projection the writes persisted"
    );
    assert_eq!(reloaded.get(), store.get());
    assert!(reloaded.close_to_tray_notice_seen());
    assert_eq!(reloaded.notice(), None);
    // And a plain loaded file restarts the same way it loaded.
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join(FILE_NAME),
        r#"{"version":1,"closeToTray":false}"#,
    )
    .unwrap();
    let loaded = load(dir.path());
    let restarted = load(dir.path());
    assert_eq!(
        restarted.tray_close_snapshot(),
        loaded.tray_close_snapshot()
    );
}

/// Concurrent saves and marks serialize: nothing committed is lost, and at the end the
/// snapshot equals the store's locked reads and the file's contents.
#[test]
fn concurrent_writers_keep_the_snapshot_on_the_last_commit() {
    let dir = tempfile::tempdir().unwrap();
    let store = load(dir.path());
    std::thread::scope(|s| {
        let saver = s.spawn(|| {
            for _ in 0..25 {
                store.set(changed()).unwrap();
            }
        });
        let marker = s.spawn(|| {
            for _ in 0..25 {
                store.acknowledge_close_to_tray_notice().unwrap();
            }
        });
        saver.join().unwrap();
        marker.join().unwrap();
    });

    let snapshot = store.tray_close_snapshot();
    assert_eq!(snapshot.enabled, store.get().close_to_tray);
    assert_eq!(snapshot.notice_seen, store.close_to_tray_notice_seen());
    assert!(snapshot.notice_seen, "the marks were not lost");
    assert_eq!(
        snapshot.enabled,
        changed().close_to_tray,
        "the saves were not lost"
    );
    let reloaded = load(dir.path());
    assert_eq!(
        reloaded.tray_close_snapshot(),
        snapshot,
        "the last committed state is what the file holds"
    );
    assert_eq!(reloaded.get(), store.get());
    assert_eq!(reloaded.notice(), None);
}

/// The critical regression: with the real writer mutex held, a separate reader must
/// still answer. The wait is a bounded channel receive; the guard is dropped before any
/// assertion or the join, so a failure here cannot hang the suite.
#[test]
fn the_snapshot_reads_while_a_writer_holds_the_inner_mutex() {
    let dir = tempfile::tempdir().unwrap();
    let store = load(dir.path());
    store.set(changed()).unwrap();
    store.acknowledge_close_to_tray_notice().unwrap();
    let expected = store.tray_close_snapshot();

    std::thread::scope(|s| {
        // The real writer mutex, held: a snapshot that took it could not answer.
        let guard = store.inner.lock().unwrap_or_else(|p| p.into_inner());
        let (tx, rx) = mpsc::channel();
        // The reader takes the store as a shared reference and owns the sender: the
        // guard's borrow of `store` is untouched, and nothing but the channel crosses
        // the thread boundary.
        let reader_store = &store;
        s.spawn(move || {
            let _ = tx.send(reader_store.tray_close_snapshot());
        });
        let answered = rx.recv_timeout(SNAPSHOT_BUDGET).ok();
        // The guard goes before the assertions and the scope's join: nothing above can
        // leave a writer blocked behind this test.
        drop(guard);
        assert_eq!(
            answered,
            Some(expected),
            "the snapshot answered while the writer mutex was held"
        );
    });
}
