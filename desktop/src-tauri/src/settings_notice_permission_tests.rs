// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The first-unlock notification-permission introduction's own proofs (WI-997): the internal
//! `noticePermissionIntroductionOffered` this store keeps beside the frozen [`Settings`] wire
//! type, exactly like `closeToTrayNoticeSeen`. An old file without the field loads unoffered
//! and untouched; the one offer survives a real restart (a fresh [`SettingsStore::load`] over
//! the SAME data directory — what a new process does) and any settings save; a failed offer
//! marks nothing; and while the file in place is not the settings in use — newer, unreadable,
//! or unreadable at all — the offer refuses rather than replace those bytes. The store API
//! only, over owned tempdirs: no callers, no window, no OS service behind any of it.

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
fn an_old_file_loads_unoffered_and_loading_writes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join(FILE_NAME), OLD_FILE).unwrap();
    let store = load(dir.path());
    assert_eq!(store.get(), changed(), "the file's own preferences");
    assert!(!store.notice_permission_introduction_offered());
    assert_eq!(store.notice(), None, "a missing field is no corruption");
    assert_eq!(
        names(dir.path()),
        vec![FILE_NAME.to_string()],
        "no rewrite, no sidecar"
    );
}

/// The introduction is offered exactly once per installation: a fresh store over an empty
/// directory is unoffered, the offer writes the usual file with the mark beside untouched
/// preferences, a second offer writes nothing, and a fresh store over the SAME directory —
/// the restart — stays offered.
#[test]
fn the_introduction_is_offered_once_and_survives_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let store = load(dir.path());
    assert!(!store.notice_permission_introduction_offered());
    assert_eq!(
        names(dir.path()),
        Vec::<String>::new(),
        "loading writes nothing"
    );

    let claimed = store.offer_notice_permission_introduction().unwrap();
    assert!(claimed, "THIS call did the claiming");
    assert!(store.notice_permission_introduction_offered());
    assert_eq!(store.get(), Settings::default(), "preferences untouched");
    assert_eq!(
        store.get().os_notify,
        Settings::default().os_notify,
        "osNotify is not the offer's business"
    );
    assert_eq!(store.notice(), None);
    assert_eq!(
        fs::read_to_string(dir.path().join(FILE_NAME)).unwrap(),
        format!(
            "{}\n",
            serde_json::to_string_pretty(&Stored {
                settings: Settings::default(),
                close_to_tray_notice_seen: false,
                notice_permission_introduction_offered: true,
            })
            .unwrap()
        ),
        "pretty JSON with a trailing newline, the mark beside the settings"
    );

    let again = store.offer_notice_permission_introduction().unwrap();
    assert!(!again, "already offered: this call claims nothing");
    assert_eq!(
        fs::read_to_string(dir.path().join(FILE_NAME)).unwrap(),
        format!(
            "{}\n",
            serde_json::to_string_pretty(&Stored {
                settings: Settings::default(),
                close_to_tray_notice_seen: false,
                notice_permission_introduction_offered: true,
            })
            .unwrap()
        ),
        "byte for byte the same file"
    );
    assert_eq!(names(dir.path()), vec![FILE_NAME.to_string()]);

    // The restart: a fresh store over the same data directory, as a new process reads it.
    let reloaded = load(dir.path());
    assert!(
        reloaded.notice_permission_introduction_offered(),
        "the offer survived the restart"
    );
    assert_eq!(reloaded.get(), Settings::default());
    assert_eq!(reloaded.notice(), None);
}

/// No settings save can undo or re-arm the introduction: the webview's stale [`Settings`]
/// cannot carry the internal field, so the save keeps it — whatever `osNotify` it carries —
/// and the restart agrees.
#[test]
fn a_settings_save_never_undoes_or_re_arms_the_marker() {
    let dir = tempfile::tempdir().unwrap();
    let store = load(dir.path());
    store.offer_notice_permission_introduction().unwrap();

    let mut stale = changed();
    stale.os_notify = false;
    store.set(stale.clone()).unwrap();
    assert!(
        store.notice_permission_introduction_offered(),
        "the save did not undo the marker"
    );

    let reloaded = load(dir.path());
    assert!(reloaded.notice_permission_introduction_offered());
    assert_eq!(reloaded.get(), stale, "the save's own preferences took");
    assert_eq!(reloaded.notice(), None);
    // And the marker is one-way: no save, load or read ever claims it
    // again — the offer answers already-claimed, never a second claim.
    assert!(!reloaded.offer_notice_permission_introduction().unwrap());
}

/// The offer rides the same all-or-nothing rule as [`SettingsStore::set`]: a failed offer
/// is a settings error and marks nothing — neither memory nor disk says offered, so the
/// introduction stays due and may be offered again.
#[test]
fn a_failed_offer_is_a_settings_error_and_marks_nothing() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("dir");
    let store = load(&dir);
    assert!(!store.notice_permission_introduction_offered());
    // The directory the file goes in turns out to be a file: no save can succeed.
    fs::write(&dir, "x").unwrap();
    let err = store.offer_notice_permission_introduction().unwrap_err();
    assert!(matches!(err, DesktopError::SettingsIo(_)), "{err:?}");
    assert!(
        !store.notice_permission_introduction_offered(),
        "no success, no mark"
    );
    assert_eq!(store.get(), Settings::default(), "preferences untouched");
}

/// While the file in place is not the settings in use, the offer refuses rather than
/// replace those bytes — a newer file first: its bytes stay, the notice stands, the
/// introduction stays due.
#[test]
fn offering_a_newer_file_refuses_and_leaves_its_bytes_alone() {
    let dir = tempfile::tempdir().unwrap();
    let newer = r#"{"version":2,"theme":"sepia","lockEnabled":false}"#;
    fs::write(dir.path().join(FILE_NAME), newer).unwrap();
    let store = load(dir.path());
    let notice = store.notice().unwrap();
    let err = store.offer_notice_permission_introduction().unwrap_err();
    assert!(matches!(err, DesktopError::SettingsIo(_)), "{err:?}");
    assert!(!store.notice_permission_introduction_offered());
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

/// The offer refuses for every load that fell back to the defaults, and a successful
/// explicit change — the one thing that clears the notice — lets it through again; until
/// then the introduction stays due, and nothing on disk says offered.
#[test]
fn a_degraded_load_refuses_until_an_explicit_change_clears_the_notice() {
    // Unreadable, moved aside at load: the kept copy must stay the only extra file.
    {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join(FILE_NAME), "garbage").unwrap();
        let store = load(dir.path());
        assert!(store.notice().is_some());
        assert!(store.offer_notice_permission_introduction().is_err());
        assert_eq!(
            names(dir.path()),
            vec![corrupt_name()],
            "nothing written but the move"
        );
        store.set(changed()).unwrap();
        assert_eq!(store.notice(), None, "the explicit change cleared it");
        assert!(
            store.offer_notice_permission_introduction().unwrap(),
            "this call claimed it, once"
        );
        let reloaded = load(dir.path());
        assert!(reloaded.notice_permission_introduction_offered());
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
        assert!(store.offer_notice_permission_introduction().is_err());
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
        assert!(store.offer_notice_permission_introduction().is_err());
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            valid,
            "untouched by the refused offer"
        );
    }
}

/// The claim re-reads the CURRENT osNotify preference inside the writer
/// lock: a preference that is off — however it got there, a late save
/// included — refuses the claim without writing anything, and a
/// preference back on lets the one claim happen.
#[test]
fn an_os_notify_preference_that_is_off_refuses_the_claim_without_writing() {
    let dir = tempfile::tempdir().unwrap();
    let store = load(dir.path());
    let mut off = changed();
    off.os_notify = false;
    store.set(off.clone()).unwrap();
    assert!(
        !store.offer_notice_permission_introduction().unwrap(),
        "the preference is off: no claim"
    );
    assert!(
        !store.notice_permission_introduction_offered(),
        "nothing was written"
    );
    // The preference back on: the next offer claims, once.
    let mut on = changed();
    on.os_notify = true;
    store.set(on.clone()).unwrap();
    assert!(store.offer_notice_permission_introduction().unwrap());
    let reloaded = load(dir.path());
    assert!(reloaded.notice_permission_introduction_offered());
    assert_eq!(reloaded.get(), on);
}

/// Concurrent offers serialise on the writer lock, and exactly one of them does the
/// offering — no race lets two first unlocks both claim the introduction — while a
/// concurrent preference save loses nothing and the restart agrees with memory.
#[test]
fn concurrent_offers_exactly_one_offers_and_saves_lose_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let store = load(dir.path());
    let answers: Vec<Result<bool, DesktopError>> = std::thread::scope(|s| {
        let saver = s.spawn(|| {
            for _ in 0..25 {
                store.set(changed()).unwrap();
            }
        });
        let offers: Vec<_> = (0..8)
            .map(|_| s.spawn(|| store.offer_notice_permission_introduction()))
            .collect();
        saver.join().unwrap();
        offers
            .into_iter()
            .map(|h| h.join().unwrap())
            .collect::<Vec<_>>()
    });
    let firsts = answers
        .iter()
        .filter(|answer| matches!(answer, Ok(true)))
        .count();
    assert_eq!(firsts, 1, "exactly one offer did the claiming: {answers:?}");
    assert!(
        answers.iter().all(|a| a.is_ok()),
        "no offer failed: {answers:?}"
    );
    assert!(store.notice_permission_introduction_offered());
    assert_eq!(store.get(), changed(), "the saves were not lost");
    let reloaded = load(dir.path());
    assert!(reloaded.notice_permission_introduction_offered());
    assert_eq!(reloaded.get(), changed());
    assert_eq!(reloaded.notice(), None);
}
