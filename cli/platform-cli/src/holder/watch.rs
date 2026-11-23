// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! A holder watches its store (D.4a T56; team decision 2026-10-13; D.4b B38). It serves only
//! while `<root>/store.yaml` says the store is `locked` with the id the holder was started for
//! and the vault on disk is the one its key opens — the vault id its init named, read from the
//! vault file's first bytes alone (`secrets::vault_id_on_disk`, D.4b B8: never opened, never
//! authenticated). Both are read through the core's own readers, never a parser of its own: at
//! every request (`serve::handle`) and, between requests, at once after it binds and then every
//! [`STORE_LOOK`], on the window's clock ([`HolderClock`]: HG1 keeps `Instant` out of
//! `holder/`). A `store.yaml` that is gone or cannot be read, any `secrets:` but `locked`,
//! another id, a vault of another id — a key change in any terminal, or `lock off` and `lock on`
//! again — a vault that is gone and a file whose first bytes are no vault's end the holder at
//! once. So `lock off` in any terminal (whose first step writes `unlocking`), a store copied
//! over, a deleted `store.yaml` and a key change close every window of that store within about
//! [`STORE_LOOK`], with no retired id kept anywhere and no request from one terminal to
//! another's holder. A look whose read of the vault's id failed with an I/O error — a read that
//! raced another process's rename on Windows, a transient `EIO` — cannot tell: it ends nothing,
//! the next look comes after [`LOOK_RETRY`], and [`UNSURE_LOOKS`] of them in a row end the
//! holder, so one ordinary vault write in another terminal never ends every idle window. Until
//! its next look a holder still holds the key of a store no longer locked with it, and serves
//! nothing: a request looks first.

use std::time::Duration;

use apprafter_core::secrets::{read_store_file, vault_id_on_disk, SecretsMode, StoreFile};
use apprafter_core::vault::VaultId;
use cli_core::CliError;

use super::protocol::StoreBinding;
use super::window::HolderClock;

/// How often a holder looks at its store between requests.
pub const STORE_LOOK: Duration = Duration::from_secs(5);
/// D.4b B38: how soon the next look comes after one that could not tell.
pub const LOOK_RETRY: Duration = Duration::from_secs(1);
/// D.4b B38: how many looks in a row that could not tell end the holder.
pub const UNSURE_LOOKS: u32 = 3;

/// What one look at the store found (D.4b B38).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Look {
    /// Still `locked` with the holder's id, its vault the one the holder's key opens.
    Holds,
    /// No longer so: the holder ends.
    Ends,
    /// The vault's id could not be read (an I/O error): looked at again soon.
    Unsure,
}

/// Whether `read` — `store.yaml` as the core read it — says the store is still `locked` with
/// `id`. A file that is gone (`None`) or cannot be read, `files`, `locking`, `unlocking` and
/// another id each say no.
pub fn still_locked(read: &cli_core::Result<Option<StoreFile>>, id: &str) -> bool {
    match read {
        Ok(Some(file)) => {
            file.secrets == SecretsMode::Locked
                && file.id.as_ref().is_some_and(|own| own.as_str() == id)
        }
        Ok(None) | Err(_) => false,
    }
}

/// What `read` — `secrets::vault_id_on_disk`'s answer — says of a holder whose key opens `own`
/// (D.4b B38): the same id holds; another id, no vault file, or a file whose first bytes are no
/// vault's (`vault_unreadable`) ends; an I/O error cannot tell.
pub fn vault_holds(read: &cli_core::Result<Option<VaultId>>, own: VaultId) -> Look {
    match read {
        Ok(Some(on_disk)) if *on_disk == own => Look::Holds,
        Ok(Some(_)) => Look::Ends,
        Ok(None) => Look::Ends,
        Err(CliError::Io(_)) => Look::Unsure,
        Err(_) => Look::Ends,
    }
}

/// A look at `store` now (D.4b B38): `store.yaml` first and, only while it says `locked` with
/// the store's id, the vault's id on disk against `own`, the one this holder's key opens.
pub fn look(store: &StoreBinding, own: VaultId) -> Look {
    if !still_locked(&read_store_file(&store.root), &store.id) {
        return Look::Ends;
    }
    vault_holds(&vault_id_on_disk(&store.root), own)
}

/// The holder loop's watch: [`look`] again once [`STORE_LOOK`] has passed since its last look —
/// [`LOOK_RETRY`] after one that could not tell — and at once the first time.
#[derive(Debug, Clone)]
pub struct StoreWatch {
    store: StoreBinding,
    /// The vault id the holder's key opens: its init's.
    vault_id: VaultId,
    /// The window clock's `with_sleep` at the last look; `None` before the first.
    last: Option<Duration>,
    /// Looks in a row that could not tell.
    unsure: u32,
    /// How a look is taken: [`look`]; this module's tests script their own.
    looker: fn(&StoreBinding, VaultId) -> Look,
}

impl StoreWatch {
    pub fn new(store: &StoreBinding, vault_id: VaultId) -> StoreWatch {
        StoreWatch {
            store: store.clone(),
            vault_id,
            last: None,
            unsure: 0,
            looker: look,
        }
    }

    /// How long the loop may wait before the next look is due: zero before the first one.
    pub fn until_next(&self, clock: &impl HolderClock) -> Duration {
        let every = if self.unsure > 0 {
            LOOK_RETRY
        } else {
            STORE_LOOK
        };
        match self.last {
            None => Duration::ZERO,
            Some(at) => every.saturating_sub(clock.with_sleep().saturating_sub(at)),
        }
    }

    /// The loop's look: the store looked at when a look is due; until then the last look's
    /// answer stands, and it was no end (an end ends the holder). Looks that cannot tell keep
    /// the holder until [`UNSURE_LOOKS`] of them come in a row.
    pub fn holds(&mut self, clock: &impl HolderClock) -> bool {
        if !self.until_next(clock).is_zero() {
            return true;
        }
        self.last = Some(clock.with_sleep());
        match (self.looker)(&self.store, self.vault_id) {
            Look::Holds => {
                self.unsure = 0;
                true
            }
            Look::Ends => false,
            Look::Unsure => {
                self.unsure += 1;
                self.unsure < UNSURE_LOOKS
            }
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::cell::{Cell, RefCell};
    use std::collections::VecDeque;
    use std::path::{Path, PathBuf};

    use apprafter_core::secrets::testing::locked_store;
    use apprafter_core::secrets::{write_store_file, StoreId, STORE_FILE, STORE_FILE_FORMAT};
    use apprafter_core::vault::{OsRandom, VAULT_FILE};
    use cli_core::error::VaultProblem;
    use cli_core::{CliError, StoreLock, TargetStorePaths};

    use super::*;

    const S: Duration = Duration::from_secs(1);
    const OWN: &str = "0123456789abcdef";
    const OTHER: &str = "fedcba9876543210";

    /// The window's clock, by hand: no sleep, so both readings move together.
    struct Fake(Cell<Duration>);

    impl HolderClock for Fake {
        fn with_sleep(&self) -> Duration {
            self.0.get()
        }
        fn awake_only(&self) -> Duration {
            self.0.get()
        }
    }

    impl Fake {
        fn pass(&self, d: Duration) {
            self.0.set(self.0.get() + d);
        }
    }

    /// `root`'s `store.yaml` as `change` leaves it (team decision 2026-10-13): `files` is `lock
    /// off`'s last two steps (the vault deleted, then `files`); `another id` another store's
    /// `store.yaml` copied over it; `removed` no file at all.
    pub(crate) fn change_store(root: &Path, change: &str) {
        if change == "removed" {
            std::fs::remove_file(root.join(STORE_FILE)).unwrap();
            return;
        }
        let mut file = read_store_file(root).unwrap().expect("a locked store");
        match change {
            "files" => {
                std::fs::remove_file(root.join(VAULT_FILE)).unwrap();
                file = StoreFile {
                    secrets: SecretsMode::Files,
                    id: None,
                    slots: Vec::new(),
                    unlock_timeout_min: None,
                    ..file
                };
            }
            "another id" => file.id = Some(StoreId::generate(&mut OsRandom).unwrap()),
            other => panic!("no change {other}"),
        }
        let held = StoreLock::exclusive(&TargetStorePaths::for_root(root.to_path_buf())).unwrap();
        write_store_file(root, &file, &held).unwrap();
    }

    fn read(secrets: SecretsMode, id: Option<&str>) -> cli_core::Result<Option<StoreFile>> {
        Ok(Some(StoreFile {
            format: STORE_FILE_FORMAT,
            secrets,
            id: id.map(|i| StoreId::parse(i).unwrap()),
            slots: Vec::new(),
            unlock_timeout_min: None,
            rotation: None,
        }))
    }

    thread_local! {
        /// The looks [`scripted`] gives, in order (D.4b B38's watch without a disk).
        static LOOKS: RefCell<VecDeque<Look>> = const { RefCell::new(VecDeque::new()) };
    }

    /// The looks the next calls of [`scripted`] give.
    fn script(looks: &[Look]) {
        LOOKS.with(|q| *q.borrow_mut() = looks.iter().copied().collect());
    }

    /// A look this test scripted.
    fn scripted(_: &StoreBinding, _: VaultId) -> Look {
        LOOKS
            .with(|q| q.borrow_mut().pop_front())
            .expect("a scripted look")
    }

    /// Team decision 2026-10-13: a holder serves only a store that `store.yaml` says is
    /// `locked` with the holder's own id — gone, unreadable, `files` (even one naming the id),
    /// `locking`, `unlocking` and another id each end it.
    #[test]
    fn still_locked_only_while_locked_with_its_own_id() {
        assert!(still_locked(&read(SecretsMode::Locked, Some(OWN)), OWN));
        for (store_yaml, why) in [
            (read(SecretsMode::Locked, Some(OTHER)), "another id"),
            (read(SecretsMode::Files, Some(OWN)), "files naming the id"),
            (read(SecretsMode::Files, None), "files"),
            (read(SecretsMode::Locking, Some(OWN)), "locking"),
            (read(SecretsMode::Unlocking, Some(OWN)), "unlocking"),
            (read(SecretsMode::Rotating, Some(OWN)), "rotating"),
            (Ok(None), "gone"),
            (Err(CliError::Other("unreadable".into())), "unreadable"),
        ] {
            assert!(!still_locked(&store_yaml, OWN), "{why}");
        }
    }

    /// The loop's look (team decision 2026-10-13): due at once, then every [`STORE_LOOK`] on
    /// the window's clock and never in between; the look that is due after the store changed
    /// sees it, through the core's reader.
    #[test]
    fn the_loop_looks_at_once_then_every_five_seconds() {
        for change in ["files", "another id", "removed"] {
            // No socket here, and these tests run on every OS (Windows has no `/tmp`): the
            // system's temporary directory.
            let dir = tempfile::tempdir().unwrap();
            let made = locked_store(dir.path(), &[("prod", None)]);
            let store = StoreBinding {
                id: made.store_id.as_str().into(),
                root: dir.path().to_path_buf(),
            };
            let c = Fake(Cell::new(Duration::from_secs(100)));
            let mut w = StoreWatch::new(&store, made.vault_id);
            assert_eq!(
                w.until_next(&c),
                Duration::ZERO,
                "the first look is due at once"
            );
            assert!(w.holds(&c), "{change}: locked with its id");
            assert_eq!(w.until_next(&c), STORE_LOOK);
            change_store(dir.path(), change);
            assert_eq!(
                look(&store, made.vault_id),
                Look::Ends,
                "{change}: a look now sees it"
            );
            c.pass(STORE_LOOK - S);
            assert_eq!(w.until_next(&c), S);
            assert!(w.holds(&c), "{change}: no look before one is due");
            c.pass(S);
            assert!(!w.holds(&c), "{change}: the look that is due sees it");
        }
    }

    /// D.4b B38: the vault id on disk decides beside `store.yaml` — the holder's own id holds;
    /// another id, no vault file and a file that is no vault end; an I/O error cannot tell.
    #[test]
    fn only_its_own_vault_on_disk_holds_and_an_io_error_cannot_tell() {
        let own = VaultId([1; 16]);
        assert_eq!(vault_holds(&Ok(Some(own)), own), Look::Holds);
        assert_eq!(vault_holds(&Ok(Some(VaultId([2; 16]))), own), Look::Ends);
        assert_eq!(vault_holds(&Ok(None), own), Look::Ends);
        let not_a_vault = Err(CliError::VaultUnreadable {
            path: "vault".into(),
            problem: VaultProblem::NotAVault,
            detail: "not a vault".into(),
        });
        assert_eq!(vault_holds(&not_a_vault, own), Look::Ends);
        let raced = Err(CliError::Io(std::io::Error::other(
            "a rename raced the read",
        )));
        assert_eq!(vault_holds(&raced, own), Look::Unsure);
    }

    /// D.4b B38 through the core's readers: a look holds on the store as it was locked, and on
    /// a vault file replaced in place that kept its vault id — a same-generation slot edit's
    /// replace — and ends once its vault is another store's (another vault id), once the vault
    /// is gone, and once the vault file is no vault — `store.yaml` still `locked` with the same
    /// id each time.
    #[test]
    fn a_look_reads_the_vault_id_on_disk() {
        for change in [
            "same-generation rewrite",
            "another vault",
            "no vault",
            "not a vault",
        ] {
            let dir = tempfile::tempdir().unwrap();
            let made = locked_store(dir.path(), &[("prod", None)]);
            let store = StoreBinding {
                id: made.store_id.as_str().into(),
                root: dir.path().to_path_buf(),
            };
            assert_eq!(look(&store, made.vault_id), Look::Holds, "{change}: before");
            let vault = dir.path().join(VAULT_FILE);
            match change {
                // A slot edit replaces the vault file (a rename over it) and keeps its vault
                // id: the look sees the same id through the fresh file and holds.
                "same-generation rewrite" => {
                    let tmp = dir.path().join("vault.rewritten");
                    std::fs::copy(&vault, &tmp).unwrap();
                    std::fs::rename(&tmp, &vault).unwrap();
                }
                "another vault" => {
                    let other = tempfile::tempdir().unwrap();
                    locked_store(other.path(), &[("prod", None)]);
                    std::fs::copy(other.path().join(VAULT_FILE), &vault).unwrap();
                }
                "no vault" => std::fs::remove_file(&vault).unwrap(),
                _ => std::fs::write(&vault, b"not a vault at all").unwrap(),
            }
            if change == "same-generation rewrite" {
                assert_eq!(look(&store, made.vault_id), Look::Holds, "{change}");
            } else {
                assert_eq!(look(&store, made.vault_id), Look::Ends, "{change}");
            }
        }
    }

    /// D.4b B38 (acceptance: the holder survives one injected transient read error): a look
    /// that cannot tell keeps the holder and brings the next look to [`LOOK_RETRY`]; a look that
    /// holds starts the count over; [`UNSURE_LOOKS`] of them in a row end it.
    #[test]
    fn looks_that_cannot_tell_are_retried_and_three_in_a_row_end_the_holder() {
        let store = StoreBinding {
            id: OWN.into(),
            root: PathBuf::from("not read: the looks are scripted"),
        };
        let c = Fake(Cell::new(Duration::from_secs(100)));
        let mut w = StoreWatch::new(&store, VaultId([1; 16]));
        w.looker = scripted;
        script(&[
            Look::Holds,
            Look::Unsure,
            Look::Holds,
            Look::Unsure,
            Look::Unsure,
            Look::Unsure,
        ]);
        assert!(w.holds(&c), "holds");
        assert_eq!(w.until_next(&c), STORE_LOOK);
        c.pass(STORE_LOOK);
        assert!(w.holds(&c), "one look that cannot tell keeps the holder");
        assert_eq!(
            w.until_next(&c),
            LOOK_RETRY,
            "and the next look comes sooner"
        );
        c.pass(LOOK_RETRY);
        assert!(w.holds(&c), "it holds again");
        assert_eq!(w.until_next(&c), STORE_LOOK, "and the count starts over");
        c.pass(STORE_LOOK);
        assert!(w.holds(&c), "1 of 3");
        c.pass(LOOK_RETRY);
        assert!(w.holds(&c), "2 of 3");
        c.pass(LOOK_RETRY);
        assert!(!w.holds(&c), "3 in a row end the holder");
        assert!(
            LOOKS.with(|q| q.borrow().is_empty()),
            "every scripted look was taken"
        );
    }

    /// D.4b B38 on a real file: a vault this account cannot read for the moment is a look that
    /// cannot tell — never an end — and holds again once it reads. The forced condition: the
    /// test does not run as root (root reads a file of mode 000).
    #[cfg(unix)]
    #[test]
    fn a_vault_that_cannot_be_read_for_a_moment_cannot_tell() {
        use std::os::unix::fs::PermissionsExt;
        // SAFETY: geteuid has no failure mode.
        assert_ne!(
            unsafe { libc::geteuid() },
            0,
            "as root, a vault of mode 000 still reads"
        );
        let dir = tempfile::tempdir().unwrap();
        let made = locked_store(dir.path(), &[("prod", None)]);
        let store = StoreBinding {
            id: made.store_id.as_str().into(),
            root: dir.path().to_path_buf(),
        };
        let vault = dir.path().join(VAULT_FILE);
        std::fs::set_permissions(&vault, std::fs::Permissions::from_mode(0o000)).unwrap();
        let unsure = look(&store, made.vault_id);
        std::fs::set_permissions(&vault, std::fs::Permissions::from_mode(0o600)).unwrap();
        assert_eq!(unsure, Look::Unsure);
        assert_eq!(look(&store, made.vault_id), Look::Holds);
    }
}
