// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The first-close notice's own proofs (WI-906): the internal `closeToTrayNoticeSeen`
//! this store keeps beside the frozen [`Settings`] wire type. An old file without the
//! field loads unseen and untouched; a mark survives a restart and an unrelated
//! preference save; a failed save marks nothing; and while the file in place is not the
//! settings in use — newer, unreadable, or unreadable at all — the mark refuses rather
//! than replace those bytes, until an explicit [`SettingsStore::set`] has replaced the
//! file. The store API only, over owned tempdirs: no callers, no window, no tray.

use std::fs;
use std::path::Path;

use apprafter_desktop_ipc::{AutoLock, Settings, Theme};

use super::{SettingsStore, Stored, FILE_NAME};
use crate::errors::DesktopError;
use crate::ops::test_clock::ManualClock;

const T0: u64 = 1_700_000_000_000;

fn load(dir: &Path) -> SettingsStore {
    SettingsStore::load(dir, &ManualClock::at(T0))
}

/// Every name in `dir`, sorted.
fn names(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

fn changed() -> Settings {
    Settings {
        theme: Theme::Light,
        lock_on_start: false,
        auto_lock: AutoLock::Min30,
        ..Settings::default()
    }
}

fn corrupt_name() -> String {
    format!("{FILE_NAME}.corrupt-{T0}")
}

/// The wire exactly as a version-1 build wrote it: no internal field.
const OLD_FILE: &str = r#"{"version":1,"theme":"light","lockOnStart":false,"autoLock":"30"}"#;

#[test]
fn an_old_file_loads_unseen_and_loading_writes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join(FILE_NAME), OLD_FILE).unwrap();
    let store = load(dir.path());
    assert_eq!(store.get(), changed(), "the file's own preferences");
    assert!(!store.close_to_tray_notice_seen());
    assert_eq!(store.notice(), None, "a missing field is no corruption");
    assert_eq!(
        names(dir.path()),
        vec![FILE_NAME.to_string()],
        "no rewrite, no sidecar"
    );
}

#[test]
fn a_mark_survives_a_restart_and_writes_the_usual_file() {
    let dir = tempfile::tempdir().unwrap();
    let store = load(dir.path());
    assert!(!store.close_to_tray_notice_seen());
    store.acknowledge_close_to_tray_notice().unwrap();
    assert!(store.close_to_tray_notice_seen());
    assert_eq!(store.get(), Settings::default(), "preferences untouched");
    let text = fs::read_to_string(dir.path().join(FILE_NAME)).unwrap();
    assert_eq!(
        text,
        format!(
            "{}\n",
            serde_json::to_string_pretty(&Stored {
                settings: Settings::default(),
                close_to_tray_notice_seen: true,
                notice_permission_introduction_offered: false,
            })
            .unwrap()
        ),
        "pretty JSON with a trailing newline, the mark beside the settings"
    );
    let reloaded = load(dir.path());
    assert!(reloaded.close_to_tray_notice_seen(), "survives the restart");
    assert_eq!(reloaded.get(), Settings::default());
    assert_eq!(reloaded.notice(), None);
}

#[test]
fn a_preference_update_preserves_the_mark() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join(FILE_NAME),
        r#"{"version":1,"theme":"light","closeToTrayNoticeSeen":true}"#,
    )
    .unwrap();
    let store = load(dir.path());
    assert!(store.close_to_tray_notice_seen());
    // The webview's stale Settings cannot carry the internal field; the save keeps it.
    store.set(changed()).unwrap();
    assert_eq!(store.get(), changed());
    let reloaded = load(dir.path());
    assert_eq!(reloaded.get(), changed());
    assert!(reloaded.close_to_tray_notice_seen(), "the mark rode along");
    assert_eq!(reloaded.notice(), None);
}

#[test]
fn a_failed_mark_is_a_settings_error_and_marks_nothing() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("dir");
    let store = load(&dir);
    assert!(!store.close_to_tray_notice_seen());
    // The directory the file goes in turns out to be a file: no save can succeed.
    fs::write(&dir, "x").unwrap();
    let err = store.acknowledge_close_to_tray_notice().unwrap_err();
    assert!(matches!(err, DesktopError::SettingsIo(_)), "{err:?}");
    assert!(!store.close_to_tray_notice_seen(), "no success, no mark");
    assert_eq!(store.get(), Settings::default(), "preferences untouched");
}

#[test]
fn marking_a_newer_file_refuses_and_leaves_its_bytes_alone() {
    let dir = tempfile::tempdir().unwrap();
    let newer = r#"{"version":2,"theme":"sepia","lockEnabled":false}"#;
    fs::write(dir.path().join(FILE_NAME), newer).unwrap();
    let store = load(dir.path());
    let notice = store.notice().unwrap();
    let err = store.acknowledge_close_to_tray_notice().unwrap_err();
    assert!(matches!(err, DesktopError::SettingsIo(_)), "{err:?}");
    assert!(!store.close_to_tray_notice_seen());
    assert_eq!(
        store.notice().as_deref(),
        Some(notice.as_str()),
        "the notice stands"
    );
    assert_eq!(
        fs::read_to_string(dir.path().join(FILE_NAME)).unwrap(),
        newer,
        "byte for byte"
    );
    assert_eq!(names(dir.path()), vec![FILE_NAME.to_string()]);
}

/// The mark refuses for every load that fell back to the defaults, and a successful
/// explicit change — the one thing that clears the notice — lets it through again.
#[test]
fn a_degraded_load_refuses_until_an_explicit_change_clears_the_notice() {
    // Unreadable, moved aside at load: the kept copy must stay the only file.
    {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join(FILE_NAME), "garbage").unwrap();
        let store = load(dir.path());
        assert!(store.notice().is_some());
        assert!(store.acknowledge_close_to_tray_notice().is_err());
        assert_eq!(names(dir.path()), vec![corrupt_name()], "nothing written");
        store.set(changed()).unwrap();
        assert_eq!(store.notice(), None, "the explicit change cleared it");
        store.acknowledge_close_to_tray_notice().unwrap();
        let reloaded = load(dir.path());
        assert!(reloaded.close_to_tray_notice_seen());
        assert_eq!(reloaded.get(), changed());
    }
    // Unreadable where it is: the bytes the owner may want back stay as they are.
    {
        let dir = tempfile::tempdir().unwrap();
        let occupied = dir.path().join(corrupt_name());
        fs::create_dir(&occupied).unwrap();
        fs::write(occupied.join("inside"), "x").unwrap();
        fs::write(dir.path().join(FILE_NAME), "garbage").unwrap();
        let store = load(dir.path());
        assert!(store.notice().is_some());
        assert!(store.acknowledge_close_to_tray_notice().is_err());
        assert_eq!(
            fs::read_to_string(dir.path().join(FILE_NAME)).unwrap(),
            "garbage",
            "left where it was"
        );
    }
    // Unreadable at all: the same refusal, and the file it could not read stays.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE_NAME);
        let valid = r#"{"version":1,"theme":"light"}"#;
        fs::write(&path, valid).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o000)).unwrap();
        assert!(
            fs::read(&path).is_err(),
            "this test cannot run as root: root reads a mode-000 file, so there is no read \
             error to test"
        );
        let store = load(dir.path());
        assert!(store.notice().is_some());
        assert!(store.acknowledge_close_to_tray_notice().is_err());
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            valid,
            "untouched by the refused mark"
        );
    }
}

#[test]
fn concurrent_saves_and_marks_serialise_and_lose_no_field() {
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
    assert!(store.close_to_tray_notice_seen(), "the marks were not lost");
    assert_eq!(store.get(), changed(), "the saves were not lost");
    // File and memory agree: whichever write came last wrote both kinds of field.
    let reloaded = load(dir.path());
    assert_eq!(reloaded.get(), store.get());
    assert_eq!(
        reloaded.close_to_tray_notice_seen(),
        store.close_to_tray_notice_seen()
    );
    assert!(reloaded.close_to_tray_notice_seen());
    assert_eq!(reloaded.notice(), None);
}
