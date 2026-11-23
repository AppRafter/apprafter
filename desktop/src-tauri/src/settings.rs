// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The desktop's preferences in `settings.json` (design spec §4.6), owned by Rust because the
//! lock, the tray and the notifier read them too.
//!
//! Loading never fails the app. A missing file reads as the defaults. Every other way it falls
//! back to the defaults leaves a [`notice`](SettingsStore::notice) for the owner that says
//! what happened to the file:
//!
//! - unreadable as settings — not JSON, not an object, a value this build does not know, a
//!   `version` that is no number: moved aside to `settings.json.corrupt-<ms>`, so the next save
//!   does not overwrite it (when it cannot be moved, it is left in place, and the notice says
//!   the next change overwrites it);
//! - not readable at all (an I/O error, such as a permission): left in place, since the
//!   settings in it may be fine, and the notice names the error and says the next change
//!   overwrites it;
//! - written by a newer AppRafter (a higher `version`): left as it is until the owner's next
//!   explicit [`set`](SettingsStore::set) replaces it, which the notice says.
//!
//! [`set`](SettingsStore::set) writes the whole file through [`cli_core::atomic_replace`] (a
//! reader sees the old file or the new one, never a partial write) with mode 0600, as pretty
//! JSON with a trailing newline, always under [`Settings::CURRENT_VERSION`].
//!
//! Beside those settings the file carries two fields of this store's own. `closeToTrayNoticeSeen`
//! (default false): the first-close explanation was acknowledged. It is internal on purpose —
//! no user preference, no part of the frozen [`Settings`] wire type, never sent to or read from
//! the webview; see [`Stored`]. [`set`](SettingsStore::set) keeps the flag it already holds,
//! and [`acknowledge_close_to_tray_notice`](SettingsStore::acknowledge_close_to_tray_notice)
//! turns it on with the same lock, the same atomic replace and the same all-or-nothing rule as
//! a preference save. While the load left a [`notice`](SettingsStore::notice) — a newer, an
//! unreadable or an unreadable-at-all file — the file in place is not the settings in use, so
//! the mark refuses rather than replace those bytes; an explicit [`set`](SettingsStore::set),
//! which replaces the file and clears the notice, is what lets it through again.
//!
//! `noticePermissionIntroductionOffered` (default false) is the second internal field
//! (WI-997): the first-unlock notification-permission introduction was offered on this
//! installation. It lives beside the settings exactly like `closeToTrayNoticeSeen` — no
//! user preference, no part of the frozen [`Settings`] wire type, never sent to or read
//! from the webview — so a stale settings save cannot undo it, an ordinary read cannot
//! re-arm it, and only
//! [`offer_notice_permission_introduction`](SettingsStore::offer_notice_permission_introduction)
//! turns it on, with the same lock, the same atomic replace, the same refuse-while-the-notice-
//! stands rule and the same all-or-nothing rule; a file that cannot be read as the settings
//! reads as unoffered — nothing suppresses the introduction that the disk does not plainly
//! say was offered.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use apprafter_desktop_ipc::Settings;
use serde::{Deserialize, Serialize};

use crate::errors::DesktopError;
use crate::ops::Clock;

/// The file's name inside the data directory.
pub const FILE_NAME: &str = "settings.json";

/// What the file holds: the settings the webview knows, flattened at the top level exactly as
/// [`Settings`] writes them, plus two fields of this store's own.
///
/// `closeToTrayNoticeSeen` and `noticePermissionIntroductionOffered` are internal — no user
/// preference, no part of the frozen wire type, never sent to or read from the webview. A file
/// without either is simply unmarked (the default), which is why an older `settings.json`
/// loads without a notice and without a write.
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Stored {
    #[serde(flatten)]
    settings: Settings,
    /// The first-close explanation was acknowledged; kept beside the settings, so it survives
    /// restarts and preference saves without widening [`Settings`].
    #[serde(default)]
    close_to_tray_notice_seen: bool,
    /// The first-unlock notification-permission introduction was offered (WI-997); kept
    /// beside the settings like `closeToTrayNoticeSeen`, so it survives restarts, and
    /// [`SettingsStore::set`] writes it back unchanged, whatever the webview's stale
    /// [`Settings`] say.
    #[serde(default)]
    notice_permission_introduction_offered: bool,
}

/// The two tray close facts, one coherent copy: whether close-to-tray is on, and whether
/// the first-close explanation was acknowledged. Rust-only — nothing on the wire; the
/// tray reads it without the store's mutex, the file or an allocation.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct TrayCloseSettings {
    /// Close hides the window instead of quitting (the `closeToTray` preference).
    pub enabled: bool,
    /// The first-close explanation was acknowledged.
    pub notice_seen: bool,
}

/// Bit 0 of the store's packed projection: close-to-tray is on.
const TRAY_ENABLED: u8 = 1;
/// Bit 1: the first-close explanation was acknowledged.
const TRAY_NOTICE_SEEN: u8 = 2;
/// Bit 2 (WI-980): the `osNotify` preference is on — the native approval
/// notice's gate, read fresh at dispatch time without the store's mutex.
const NOTIFY_ENABLED: u8 = 4;

/// The three bits as the store's packed projection keeps them.
fn packed(enabled: bool, notice_seen: bool, notify: bool) -> u8 {
    u8::from(enabled) & TRAY_ENABLED | u8::from(notice_seen) << 1 | u8::from(notify) << 2
}

pub struct SettingsStore {
    path: PathBuf,
    inner: Mutex<Inner>,
    /// The packed projection of `inner`, published only by committed writes under the
    /// writer mutex; [`SettingsStore::tray_close_snapshot`] and the notice hook's
    /// `osNotify` reader (WI-980) read it without the lock. An `Arc` so the notice
    /// hook's reader can own the projection — never the store — for the app's life.
    projection: Arc<AtomicU8>,
}

struct Inner {
    current: Settings,
    /// Internal only: the first-close explanation was acknowledged. Kept beside `current`,
    /// which cannot carry it: [`SettingsStore::set`] writes it back unchanged, whatever the
    /// webview's stale [`Settings`] say.
    notice_seen: bool,
    /// Internal only (WI-997): the first-unlock notification-permission
    /// introduction was offered on this installation. Kept beside `current` in
    /// [`Stored`], which cannot carry it: [`SettingsStore::set`] writes it back
    /// unchanged, whatever the webview's stale [`Settings`] say, and no load or
    /// read ever changes it — nothing can silently re-arm or silently clear the
    /// introduction.
    introduction_offered: bool,
    /// What the owner should know about the file as it was loaded; cleared once a change
    /// has replaced that file.
    notice: Option<String>,
}

/// What reading the file found.
enum Read {
    Missing,
    Loaded(Stored),
    Newer(u64),
    /// Read, but not as settings: why.
    Unreadable(String),
    /// Not read: the I/O error.
    Inaccessible(String),
}

impl SettingsStore {
    /// Read `<dir>/settings.json`. `clock` names the file an unreadable one is moved to.
    pub fn load(dir: &Path, clock: &dyn Clock) -> Self {
        let path = dir.join(FILE_NAME);
        let (current, notice_seen, introduction_offered, notice) = match read(&path) {
            Read::Missing => (Settings::default(), false, false, None),
            Read::Loaded(stored) => (
                stored.settings,
                stored.close_to_tray_notice_seen,
                stored.notice_permission_introduction_offered,
                None,
            ),
            Read::Newer(version) => (
                Settings::default(),
                false,
                false,
                Some(format!(
                    "{FILE_NAME} is version {version}, newer than this AppRafter reads \
                     (version {}); defaults are in use and the file is left as it is until \
                     the next change replaces it",
                    Settings::CURRENT_VERSION
                )),
            ),
            Read::Unreadable(reason) => {
                let aside = format!("{FILE_NAME}.corrupt-{}", clock.now_ms());
                let notice = match std::fs::rename(&path, dir.join(&aside)) {
                    Ok(()) => format!(
                        "{FILE_NAME} was unreadable ({reason}); defaults are in use, and the \
                         file was moved to {aside}."
                    ),
                    Err(e) => format!(
                        "{FILE_NAME} was unreadable ({reason}); defaults are in use. Moving it \
                         to {aside} failed ({e}), so it was left in place and the next change \
                         overwrites it."
                    ),
                };
                (Settings::default(), false, false, Some(notice))
            }
            // Not moved: nothing says the settings in it are bad.
            Read::Inaccessible(error) => (
                Settings::default(),
                false,
                false,
                Some(format!(
                    "{FILE_NAME} could not be read ({error}); defaults are in use. The file was \
                     left in place, and the next change overwrites it."
                )),
            ),
        };
        // The projection starts as what this load actually found, before the fields move
        // into the guarded `Inner`.
        let projection = Arc::new(AtomicU8::new(packed(
            current.close_to_tray,
            notice_seen,
            current.os_notify,
        )));
        Self {
            path,
            inner: Mutex::new(Inner {
                current,
                notice_seen,
                introduction_offered,
                notice,
            }),
            projection,
        }
    }

    pub fn get(&self) -> Settings {
        self.lock().current.clone()
    }

    /// Save `settings` and make them current; on an error neither the file nor the current
    /// settings change. The `version` given is ignored: this build writes its own. The
    /// internal `closeToTrayNoticeSeen` and `noticePermissionIntroductionOffered` are the
    /// ones the store already holds — a `Settings` cannot carry them — so the webview's
    /// stale copy never clears either acknowledgement or re-arms the introduction.
    pub fn set(&self, settings: Settings) -> Result<(), DesktopError> {
        let settings = Settings {
            version: Settings::CURRENT_VERSION,
            ..settings
        };
        // Held across the serialise and the write, so the file and `current` always agree,
        // and a concurrent mark cannot be lost between reading the flag and writing.
        let mut inner = self.lock();
        let stored = Stored {
            settings,
            close_to_tray_notice_seen: inner.notice_seen,
            notice_permission_introduction_offered: inner.introduction_offered,
        };
        let mut bytes = serde_json::to_vec_pretty(&stored)
            .map_err(|e| DesktopError::Internal(format!("settings did not serialise: {e}")))?;
        bytes.push(b'\n');
        save(&self.path, &bytes)
            .map_err(|e| DesktopError::SettingsIo(format!("{}: {e}", self.path.display())))?;
        inner.current = stored.settings;
        inner.notice = None;
        // The one publication of this committed save, still inside the writer mutex: the
        // last writer to leave the section is the one whose projection stays published.
        self.projection.store(
            packed(
                inner.current.close_to_tray,
                inner.notice_seen,
                inner.current.os_notify,
            ),
            Ordering::Release,
        );
        Ok(())
    }

    /// Whether the first-close explanation has been acknowledged; false until
    /// [`acknowledge_close_to_tray_notice`](Self::acknowledge_close_to_tray_notice) has
    /// succeeded, or a file that said so was loaded.
    pub fn close_to_tray_notice_seen(&self) -> bool {
        self.lock().notice_seen
    }

    /// Whether the first-unlock notification-permission introduction has been offered on
    /// this installation (WI-997); false until
    /// [`offer_notice_permission_introduction`](Self::offer_notice_permission_introduction)
    /// has succeeded, or a file that said so was loaded. Only the offer ever sets it, and
    /// no preference save, load or read ever clears it — nothing can silently re-arm or
    /// silently clear the introduction.
    pub fn notice_permission_introduction_offered(&self) -> bool {
        self.lock().introduction_offered
    }

    /// The first-unlock introduction's one offer (WI-997): claims the
    /// introduction for this installation — `noticePermissionIntroductionOffered:
    /// true` beside the settings as they are now, written through the same
    /// atomic replace, under the same lock and with the same rule as
    /// [`set`](Self::set) — on an error neither the file nor the flag
    /// change, so a failed offer never marks anything in memory. The
    /// answer is the claim's own fact: `Ok(true)` only when THIS call did
    /// the claiming (the marker was unset and is now durably set);
    /// `Ok(false)` when the marker was already set (this call claims
    /// nothing, nothing is written) or when the CURRENT `osNotify`
    /// preference is off — re-read INSIDE this writer lock, so a save that
    /// landed between the caller's fact and this lock refuses the claim
    /// without writing. While the load left a [`notice`](Self::notice),
    /// the file in place is not the settings in use (a newer, an
    /// unreadable or an unreadable-at-all file): the offer refuses rather
    /// than replace those bytes, and stays an error until an explicit
    /// [`set`](Self::set) — which replaces the file and clears the notice
    /// — has happened. No preference save, load or read ever clears the
    /// marker, so nothing can silently re-arm the introduction.
    pub fn offer_notice_permission_introduction(&self) -> Result<bool, DesktopError> {
        let mut inner = self.lock();
        if inner.introduction_offered {
            return Ok(false);
        }
        // The CURRENT osNotify preference, read inside this writer lock:
        // the offer belongs to the notice-permission introduction, and a
        // preference that has gone off — however recently — is no ground
        // to claim it. The read and the write share this lock with
        // [`set`](Self::set), so the fact and the marker it guards are
        // always one committed state.
        if !inner.current.os_notify {
            return Ok(false);
        }
        if let Some(notice) = inner.notice.as_ref() {
            return Err(DesktopError::SettingsIo(format!(
                "the first-unlock introduction was not marked: {notice}"
            )));
        }
        let stored = Stored {
            settings: inner.current.clone(),
            close_to_tray_notice_seen: inner.notice_seen,
            notice_permission_introduction_offered: true,
        };
        let mut bytes = serde_json::to_vec_pretty(&stored)
            .map_err(|e| DesktopError::Internal(format!("settings did not serialise: {e}")))?;
        bytes.push(b'\n');
        save(&self.path, &bytes)
            .map_err(|e| DesktopError::SettingsIo(format!("{}: {e}", self.path.display())))?;
        inner.introduction_offered = true;
        Ok(true)
    }

    /// The tray's close facts as one coherent read — the projection the load found or
    /// the last committed write published. No mutex, no file, no allocation: a close
    /// handler may call it while a save holds the writer lock, and it still answers,
    /// with a complete older-or-newer pair, never a mix of two commits — every
    /// publication happens inside the writer's critical section, so the mutex orders
    /// the publications and this acquire load reads one of them whole.
    pub fn tray_close_snapshot(&self) -> TrayCloseSettings {
        let bits = self.projection.load(Ordering::Acquire);
        TrayCloseSettings {
            enabled: bits & TRAY_ENABLED != 0,
            notice_seen: bits & TRAY_NOTICE_SEEN != 0,
        }
    }

    /// Whether the `osNotify` preference is on — the projection the load
    /// found or the last committed write published, read without the
    /// store's mutex (the same coherent-read contract as
    /// [`Self::tray_close_snapshot`]).
    pub fn os_notify_enabled(&self) -> bool {
        self.projection.load(Ordering::Acquire) & NOTIFY_ENABLED != 0
    }

    /// The notice hook's fresh `osNotify` reader (WI-980): an owned clone
    /// of the packed projection behind the same read contract as
    /// [`Self::os_notify_enabled`], so the hook — which the notifier's
    /// thread calls for the app's whole life — owns only the projection,
    /// never the store, and every dispatch reads the CURRENT preference,
    /// outside every lock.
    pub fn os_notify_reader(&self) -> Arc<dyn Fn() -> bool + Send + Sync> {
        let projection = Arc::clone(&self.projection);
        Arc::new(move || projection.load(Ordering::Acquire) & NOTIFY_ENABLED != 0)
    }

    /// Mark the first-close explanation as acknowledged: `closeToTrayNoticeSeen: true`
    /// beside the settings as they are now, written through the same atomic replace, under
    /// the same lock and with the same rule as [`set`](Self::set) — on an error neither the
    /// file nor the flag change, so a failed save never marks anything in memory.
    ///
    /// While the load left a [`notice`](Self::notice), the file in place is not the settings
    /// in use (a newer, an unreadable or an unreadable-at-all file): the mark refuses rather
    /// than replace those bytes, and stays an error until an explicit [`set`](Self::set) —
    /// which replaces the file and clears the notice — has happened.
    pub fn acknowledge_close_to_tray_notice(&self) -> Result<(), DesktopError> {
        let mut inner = self.lock();
        if let Some(notice) = inner.notice.as_ref() {
            return Err(DesktopError::SettingsIo(format!(
                "the first-close notice was not marked: {notice}"
            )));
        }
        let stored = Stored {
            settings: inner.current.clone(),
            close_to_tray_notice_seen: true,
            notice_permission_introduction_offered: inner.introduction_offered,
        };
        let mut bytes = serde_json::to_vec_pretty(&stored)
            .map_err(|e| DesktopError::Internal(format!("settings did not serialise: {e}")))?;
        bytes.push(b'\n');
        save(&self.path, &bytes)
            .map_err(|e| DesktopError::SettingsIo(format!("{}: {e}", self.path.display())))?;
        inner.notice_seen = true;
        // The one publication of this committed mark, under the same writer mutex as
        // [`SettingsStore::set`]'s: a refused or failed mark never reaches here.
        self.projection.store(
            packed(
                inner.current.close_to_tray,
                inner.notice_seen,
                inner.current.os_notify,
            ),
            Ordering::Release,
        );
        Ok(())
    }

    /// Why the settings in use are not the ones in the file, if they are not.
    pub fn notice(&self) -> Option<String> {
        self.lock().notice.clone()
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|p| p.into_inner())
    }
}

fn read(path: &Path) -> Read {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Read::Missing,
        Err(e) => return Read::Inaccessible(e.to_string()),
    };
    let value: serde_json::Value = match serde_json::from_slice(&bytes) {
        Ok(value) => value,
        Err(e) => return Read::Unreadable(e.to_string()),
    };
    // Not an object: serde would read `[]` as a struct of defaults.
    let Some(object) = value.as_object() else {
        return Read::Unreadable("not a JSON object".into());
    };
    // Before the values: a newer file may hold values this build has never heard of.
    if let Some(version) = object.get("version").and_then(serde_json::Value::as_u64) {
        if version > u64::from(Settings::CURRENT_VERSION) {
            return Read::Newer(version);
        }
    }
    match Stored::deserialize(&value) {
        // There is no older format: what this build reads is the current one.
        Ok(stored) => Read::Loaded(Stored {
            settings: Settings {
                version: Settings::CURRENT_VERSION,
                ..stored.settings
            },
            close_to_tray_notice_seen: stored.close_to_tray_notice_seen,
            notice_permission_introduction_offered: stored.notice_permission_introduction_offered,
        }),
        Err(e) => Read::Unreadable(e.to_string()),
    }
}

fn save(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    cli_core::atomic_replace(path, bytes, ".settings.json.", Some(0o600))
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::{Path, PathBuf};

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

    #[test]
    fn a_missing_file_reads_as_the_defaults_without_a_notice() {
        let dir = tempfile::tempdir().unwrap();
        let store = load(dir.path());
        assert_eq!(store.get(), Settings::default());
        assert_eq!(store.notice(), None);
        assert!(names(dir.path()).is_empty(), "loading writes nothing");
    }

    /// WI-980: the `osNotify` projection answers without the store's
    /// mutex, the load's default is on, and a committed save flips the
    /// fresh reader's answer at once — the notice hook's gate reads the
    /// CURRENT preference, never a stale snapshot.
    #[test]
    fn the_os_notify_projection_reads_the_current_preference() {
        let dir = tempfile::tempdir().unwrap();
        let store = load(dir.path());
        assert!(store.os_notify_enabled(), "the default is on");
        let reader = store.os_notify_reader();
        assert!(reader(), "the reader owns the same projection");
        let mut off = changed();
        off.os_notify = false;
        store.set(off).expect("the save commits");
        assert!(!store.os_notify_enabled(), "the save publishes the bit");
        assert!(!reader(), "the fresh reader sees the save");
        let mut on = changed();
        on.os_notify = true;
        store.set(on).expect("the save commits");
        assert!(reader(), "the reader flips back with the store");
    }

    #[test]
    fn a_valid_file_is_loaded() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(
            dir.path().join(FILE_NAME),
            r#"{"version":1,"theme":"light","lockOnStart":false,"autoLock":"30"}"#,
        )
        .unwrap();
        let store = load(dir.path());
        assert_eq!(store.get(), changed());
        assert_eq!(store.notice(), None);
    }

    #[test]
    fn a_corrupt_file_reads_as_the_defaults_and_is_moved_aside() {
        for (what, content, reason) in [
            ("not JSON", "{\"theme\": ", "EOF while parsing"),
            ("an unknown value", r#"{"theme":"sepia"}"#, "sepia"),
            ("not an object", "[]", "not a JSON object"),
            ("a version that is no number", r#"{"version":"two"}"#, "two"),
        ] {
            let dir = tempfile::tempdir().unwrap();
            fs::write(dir.path().join(FILE_NAME), content).unwrap();
            let store = load(dir.path());
            assert_eq!(store.get(), Settings::default(), "{what}");
            let notice = store
                .notice()
                .unwrap_or_else(|| panic!("{what}: no notice"));
            assert!(
                notice.starts_with("settings.json was unreadable ("),
                "{what}: {notice}"
            );
            assert!(notice.contains(reason), "{what}: {notice}");
            // It says what happened, and only that: the file is out of the way, not replaced.
            assert!(
                notice.ends_with(
                    "); defaults are in use, and the file was moved to \
                     settings.json.corrupt-1700000000000."
                ),
                "{what}: {notice}"
            );
            // Kept for the owner, byte for byte, and out of the way of the next save.
            assert_eq!(names(dir.path()), vec![corrupt_name()], "{what}");
            assert_eq!(
                fs::read_to_string(dir.path().join(corrupt_name())).unwrap(),
                content,
                "{what}"
            );
            store.set(changed()).unwrap();
            assert_eq!(
                names(dir.path()),
                vec![FILE_NAME.to_string(), corrupt_name()],
                "{what}"
            );
            assert_eq!(
                fs::read_to_string(dir.path().join(corrupt_name())).unwrap(),
                content,
                "{what}: the next save must not touch the kept file"
            );
        }
    }

    #[test]
    fn an_unreadable_file_that_cannot_be_moved_aside_says_the_next_change_overwrites_it() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join(FILE_NAME), "garbage").unwrap();
        // A non-empty directory under the name it would be moved to: every OS refuses that.
        let occupied = dir.path().join(corrupt_name());
        fs::create_dir(&occupied).unwrap();
        fs::write(occupied.join("inside"), "x").unwrap();
        let store = load(dir.path());
        assert_eq!(store.get(), Settings::default());
        let notice = store.notice().unwrap();
        assert!(
            notice.starts_with("settings.json was unreadable ("),
            "{notice}"
        );
        assert!(
            notice.contains(
                "); defaults are in use. Moving it to settings.json.corrupt-1700000000000 \
                 failed ("
            ),
            "{notice}"
        );
        assert!(
            notice.ends_with("), so it was left in place and the next change overwrites it."),
            "{notice}"
        );
        assert_eq!(
            fs::read_to_string(dir.path().join(FILE_NAME)).unwrap(),
            "garbage",
            "left where it was"
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_file_that_cannot_be_read_is_left_in_place_for_the_next_change_to_overwrite() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE_NAME);
        // Settings the owner may want back: an error reading them says nothing about them.
        let valid = r#"{"version":1,"theme":"light"}"#;
        fs::write(&path, valid).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o000)).unwrap();
        assert!(
            fs::read(&path).is_err(),
            "this test cannot run as root: root reads a mode-000 file, so there is no read \
             error to test"
        );
        let store = load(dir.path());
        assert_eq!(store.get(), Settings::default());
        let notice = store.notice().expect("a notice");
        assert!(
            notice.starts_with("settings.json could not be read ("),
            "{notice}"
        );
        assert!(
            notice.contains("Permission denied"),
            "names the error: {notice}"
        );
        assert!(
            notice.ends_with(
                "); defaults are in use. The file was left in place, and the next change \
                 overwrites it."
            ),
            "{notice}"
        );
        assert_eq!(
            names(dir.path()),
            vec![FILE_NAME.to_string()],
            "not moved aside"
        );
        // As the notice says.
        store.set(changed()).unwrap();
        assert_eq!(store.notice(), None);
        assert_eq!(load(dir.path()).get(), changed());
        assert_eq!(names(dir.path()), vec![FILE_NAME.to_string()]);
    }

    #[test]
    fn a_newer_file_reads_as_the_defaults_and_is_left_alone_until_the_next_change() {
        let dir = tempfile::tempdir().unwrap();
        // Version 2 may have values this build cannot parse: it must not be called corrupt.
        let newer = r#"{"version":2,"theme":"sepia","lockEnabled":false}"#;
        fs::write(dir.path().join(FILE_NAME), newer).unwrap();
        let store = load(dir.path());
        assert_eq!(store.get(), Settings::default());
        assert_eq!(
            store.notice().as_deref(),
            Some(
                "settings.json is version 2, newer than this AppRafter reads (version 1); \
                 defaults are in use and the file is left as it is until the next change \
                 replaces it"
            )
        );
        assert_eq!(names(dir.path()), vec![FILE_NAME.to_string()]);
        assert_eq!(
            fs::read_to_string(dir.path().join(FILE_NAME)).unwrap(),
            newer,
            "neither renamed nor rewritten by loading"
        );
        store.set(changed()).unwrap();
        assert_eq!(load(dir.path()).get(), changed(), "the change replaced it");
    }

    #[test]
    fn set_saves_atomically_into_a_new_directory_and_a_reload_reads_it_back() {
        let root = tempfile::tempdir().unwrap();
        let dir: PathBuf = root.path().join("not").join("yet");
        let store = load(&dir);
        store.set(changed()).unwrap();
        assert_eq!(store.get(), changed());
        assert_eq!(
            names(&dir),
            vec![FILE_NAME.to_string()],
            "no temp file left"
        );
        let text = fs::read_to_string(dir.join(FILE_NAME)).unwrap();
        assert_eq!(
            text,
            format!(
                "{}\n",
                serde_json::to_string_pretty(&Stored {
                    settings: changed(),
                    close_to_tray_notice_seen: false,
                    notice_permission_introduction_offered: false,
                })
                .unwrap()
            ),
            "pretty JSON with a trailing newline"
        );
        let reloaded = load(&dir);
        assert_eq!(reloaded.get(), changed());
        assert_eq!(reloaded.notice(), None);
    }

    #[cfg(unix)]
    #[test]
    fn the_saved_file_is_owner_only() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let store = load(dir.path());
        store.set(changed()).unwrap();
        let mode = fs::metadata(dir.path().join(FILE_NAME))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    #[test]
    fn set_writes_the_current_version_whatever_it_was_given() {
        let dir = tempfile::tempdir().unwrap();
        let store = load(dir.path());
        store
            .set(Settings {
                version: 9,
                ..changed()
            })
            .unwrap();
        assert_eq!(store.get().version, Settings::CURRENT_VERSION);
        assert_eq!(load(dir.path()).get(), changed());
    }

    #[test]
    fn a_successful_change_clears_the_notice() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join(FILE_NAME), "garbage").unwrap();
        let store = load(dir.path());
        assert!(store.notice().is_some());
        store.set(changed()).unwrap();
        assert_eq!(store.notice(), None, "the file it described is gone");
    }

    #[test]
    fn a_failed_save_is_a_settings_error_and_changes_nothing() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("dir");
        let store = load(&dir);
        // The directory the file goes in turns out to be a file: neither creating it nor
        // writing into it works, on any OS.
        fs::write(&dir, "x").unwrap();
        let err = store.set(changed()).unwrap_err();
        assert!(matches!(err, DesktopError::SettingsIo(_)), "{err:?}");
        assert_eq!(store.get(), Settings::default());
    }
}

#[cfg(test)]
#[path = "settings_tray_notice_tests.rs"]
mod settings_tray_notice_tests;

#[cfg(test)]
#[path = "settings_notice_permission_tests.rs"]
mod settings_notice_permission_tests;

#[cfg(test)]
#[path = "settings_tray_snapshot_tests.rs"]
mod settings_tray_snapshot_tests;
