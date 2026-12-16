// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! Where the target store keeps its secrets, as the app reads it (D.4a T74, §3.14):
//! `store.yaml`, and whether the vault beside it exists — its directory entry only, never its
//! bytes, and no key is asked for (T-lazy-3). Read again on every `app_info`, on window focus,
//! before `lock_info` and doctor, and when a secret read finds no key (the shell's `recheck`).
//!
//! **Protected** — the app's unlock opens the store's vault, and the lock's settings are pinned
//! (O7) — means `store.yaml` says the secrets are not in files and names the store's id, and
//! the vault is there. A store whose interrupted `lock on` wrote no vault has nothing to open:
//! its app lock stays D.2's, and the Security page offers to finish or back out. A `store.yaml`
//! that cannot be read is reported `locked` and counts as protected with no id, as the core
//! treats it (none of its secrets is used; fail closed, overview rule 3): the app stays locked
//! until it is repaired, and `problem` says why. A lock whose vault is gone (O8) is not protected
//! — nothing opens it — and `problem` says that too. Neither is ever shown as "encrypted".
//!
//! WI-476 (critic M7; WI-475): a folder of the store another account owns or can write is a
//! problem too, said in the core's words (`store_not_private`) in place of any other: the core
//! then neither uses nor writes any of the store's secrets, and whoever can change the store could
//! have changed its `store.yaml` or removed its vault. It is read from the folders' owners and
//! permissions only (`store_privacy::ensure_private`: nothing is opened, asked or tightened), and
//! it changes nothing else of the read: a protected store stays protected, pins and all.

use std::io;
use std::path::Path;

use apprafter_core::lock::{probe_key_change_state, prompt_slots, KeyChangeState};
use apprafter_core::secrets::{
    read_store_file, vault_id_on_disk, LockSlotKind, SecretsMode, StoreId,
};
use apprafter_core::vault::{KdfPolicy, VaultId, VAULT_FILE};
use apprafter_core::{CoreError, UiError};
use apprafter_desktop_ipc::SecretsInfo;
use cli_core::{store_privacy, CliError, TargetStorePaths, VaultProblem};

/// Result of peeking at the on-disk `vault` file's header for generation matching (D.4b F16).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VaultHeaderId {
    /// No vault file was found (or the store is not protected).
    Absent,
    /// Valid vault header naming its generation id.
    Known(VaultId),
    /// A vault file exists on disk, but its header could not be parsed (corrupt/unreadable).
    /// `recheck` must not prematurely lock the app so `lock_info` surfaces the vault error.
    Unreadable,
}

/// The store's state, as one read found it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Protection {
    pub mode: SecretsMode,
    pub slots: Vec<LockSlotKind>,
    /// The app's unlock opens the vault (see the module docs).
    pub protected: bool,
    /// The id the vault must name, when it can be read.
    pub id: Option<StoreId>,
    /// The vault's own generation id state (D.4b F16).
    pub vault_id: VaultHeaderId,
    /// True while only the recovery key can open this store on this computer (D.4b B76).
    pub only_recovery_here: bool,
    /// True while `mode` is `rotating` and another AppRafter process holds the store write lock.
    pub rotation_running: bool,
    /// The root, home-abbreviated.
    pub store: String,
    /// Why the lock state cannot be used (see the module docs); `None` otherwise.
    pub problem: Option<UiError>,
}

impl Protection {
    /// Reads `root`'s `store.yaml`, the vault's directory entry and who else can change the
    /// store's folders; `home` abbreviates the root as the app shows paths.
    pub fn read(root: &Path, home: Option<&Path>) -> Protection {
        let mut now = Self::read_lock_state(root, home);
        // A store another account can change (see the module docs): said in place of any other
        // problem, and nothing else of the read moves (fail closed).
        if let Err(e) = store_privacy::ensure_private(&TargetStorePaths::for_root(root.into())) {
            now.problem = Some(UiError::from(&CoreError::Cli(e)));
        }
        now
    }

    /// `store.yaml` and the vault's directory entry, as [`read`](Self::read) reports them.
    fn read_lock_state(root: &Path, home: Option<&Path>) -> Protection {
        let store = cli_core::paths::abbreviate_home(root, home);
        match read_store_file(root) {
            Ok(None) => Protection {
                mode: SecretsMode::Files,
                slots: Vec::new(),
                protected: false,
                id: None,
                vault_id: VaultHeaderId::Absent,
                only_recovery_here: false,
                rotation_running: false,
                store,
                problem: None,
            },
            Ok(Some(file)) => {
                let vault = match std::fs::symlink_metadata(root.join(VAULT_FILE)) {
                    Ok(_) => true,
                    Err(e) => e.kind() != io::ErrorKind::NotFound,
                };
                let id = file
                    .id
                    .clone()
                    .filter(|_| file.secrets != SecretsMode::Files && vault);
                let vault_id = match id.as_ref() {
                    Some(_) => match vault_id_on_disk(root) {
                        Ok(Some(vid)) => VaultHeaderId::Known(vid),
                        Ok(None) => VaultHeaderId::Absent,
                        Err(_) => VaultHeaderId::Unreadable,
                    },
                    None => VaultHeaderId::Absent,
                };
                // O8's lost vault: a lock nothing opens, said in the core's words. An
                // interrupted run without its vault (`locking`, `unlocking`) is no problem.
                let lost = file.secrets == SecretsMode::Locked && !vault;
                let mut problem = lost.then(|| {
                    UiError::from(&CoreError::Cli(CliError::VaultUnreadable {
                        path: root.join(VAULT_FILE),
                        problem: VaultProblem::Missing,
                        detail: String::new(),
                    }))
                });
                let rotation_running = if file.secrets == SecretsMode::Rotating {
                    match probe_key_change_state(&TargetStorePaths::for_root(root.into())) {
                        KeyChangeState::Running => true,
                        KeyChangeState::Interrupted => false,
                        KeyChangeState::Uncheckable(e) => {
                            if problem.is_none() {
                                problem = Some(UiError::from(&CoreError::Cli(e)));
                            }
                            false
                        }
                    }
                } else {
                    false
                };
                let only_recovery_here =
                    if file.secrets == SecretsMode::Locked && vault && problem.is_none() {
                        id.as_ref().is_some_and(|store_id| {
                            let facts = crate::vault_access::slot_facts();
                            prompt_slots(root, store_id, KdfPolicy::active(), &*facts)
                                .map(|ps| ps.only_the_recovery_key_here())
                                .unwrap_or(false)
                        })
                    } else {
                        false
                    };
                Protection {
                    mode: file.secrets,
                    slots: file.slots.iter().map(|s| s.kind).collect(),
                    protected: id.is_some(),
                    id,
                    vault_id,
                    only_recovery_here,
                    rotation_running,
                    store,
                    problem,
                }
            }
            Err(e) => {
                tracing::warn!("the target store's store.yaml cannot be read: {e}");
                Protection {
                    mode: SecretsMode::Locked,
                    slots: Vec::new(),
                    protected: true,
                    id: None,
                    vault_id: VaultHeaderId::Absent,
                    only_recovery_here: false,
                    rotation_running: false,
                    store,
                    problem: Some(UiError::from(&CoreError::from(e))),
                }
            }
        }
    }

    /// As `AppInfo.secrets` carries it.
    pub fn info(&self) -> SecretsInfo {
        SecretsInfo {
            mode: self.mode,
            slots: self.slots.clone(),
            protected: self.protected,
            store: self.store.clone(),
            problem: self.problem.clone(),
            hello_here: false,
            only_recovery_here: self.only_recovery_here,
            rotation_running: self.rotation_running,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use apprafter_core::error::codes;
    use apprafter_core::secrets::testing::locked_store;
    use apprafter_core::secrets::{LockSlotKind, SecretsMode};
    use apprafter_core::vault::VAULT_FILE;
    use cli_core::owner_only::pretend;

    use super::Protection;

    #[test]
    fn a_store_in_files_is_not_protected() {
        let dir = tempfile::tempdir().unwrap();
        let p = Protection::read(dir.path(), None);
        assert_eq!(p.mode, SecretsMode::Files);
        assert!(p.slots.is_empty() && !p.protected && p.id.is_none() && p.problem.is_none());
        assert_eq!(p.store, dir.path().display().to_string());
    }

    #[test]
    fn a_locked_store_with_its_vault_is_protected_under_its_id() {
        let dir = tempfile::tempdir().unwrap();
        let store = locked_store(dir.path(), &[("prod", None)]);
        let p = Protection::read(dir.path(), None);
        assert_eq!(p.mode, SecretsMode::Locked);
        assert_eq!(p.slots, vec![LockSlotKind::RecoveryKey]);
        assert!(p.protected && p.problem.is_none());
        assert_eq!(p.id.as_ref(), Some(&store.store_id));
        assert_eq!(p.vault_id, super::VaultHeaderId::Known(store.vault_id));
        let info = p.info();
        assert!(info.protected && info.mode == SecretsMode::Locked && info.problem.is_none());
    }

    /// A lock whose vault is gone (O8's lost vault): nothing opens it, so it is not
    /// protected, and the read says why in the core's words — never "encrypted" (rule 1).
    #[test]
    fn a_locked_store_whose_vault_is_gone_is_a_problem_and_not_protected() {
        let dir = tempfile::tempdir().unwrap();
        locked_store(dir.path(), &[]);
        std::fs::remove_file(dir.path().join(VAULT_FILE)).unwrap();
        let p = Protection::read(dir.path(), None);
        assert_eq!(p.mode, SecretsMode::Locked);
        assert!(!p.protected && p.id.is_none());
        let problem = p.problem.expect("a lost vault is said");
        assert_eq!(problem.code.as_deref(), Some(codes::VAULT_UNREADABLE));
        assert_eq!(problem.fields["problem"], "missing");
    }

    /// An interrupted `lock on` that wrote no vault: nothing to open, so the app lock stays
    /// D.2's, and the Security page offers to finish or back out — a state, not a problem.
    #[test]
    fn an_interrupted_protect_without_its_vault_is_not_protected_and_no_problem() {
        let dir = tempfile::tempdir().unwrap();
        locked_store(dir.path(), &[]);
        std::fs::remove_file(dir.path().join(VAULT_FILE)).unwrap();
        let file = dir.path().join("store.yaml");
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(text.contains("secrets: locked"), "{text}");
        std::fs::write(&file, text.replace("secrets: locked", "secrets: locking")).unwrap();
        let p = Protection::read(dir.path(), None);
        assert_eq!(p.mode, SecretsMode::Locking);
        assert!(!p.protected && p.id.is_none() && p.problem.is_none());
    }

    /// The core treats an unreadable store.yaml as locked and uses none of its secrets: so
    /// does the app (fail closed: overview rule 3, §3.5), with no id to open, and it says why.
    #[test]
    fn an_unreadable_store_file_reads_as_locked_and_protected_and_says_why() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("store.yaml"),
            "format: 1\nsecrets: sideways\n",
        )
        .unwrap();
        let p = Protection::read(dir.path(), None);
        assert_eq!(p.mode, SecretsMode::Locked);
        assert!(p.protected && p.id.is_none() && p.slots.is_empty());
        let problem = p.problem.expect("an unreadable store.yaml is said");
        assert_eq!(problem.code.as_deref(), Some(codes::STORE_FILE_UNREADABLE));
    }

    /// WI-476 (critic M7; WI-475): a folder of the store another account owns — pretended, in
    /// a temp dir — is said in the core's words (`store_not_private`, naming the folder), in
    /// files and on a protected store alike, and the lock state stays as read: a protected store
    /// keeps its id and its pins (fail closed). Owned again, the problem is gone.
    #[test]
    fn a_store_another_account_can_change_is_said_and_keeps_its_lock_state() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("targets").join("prod")).unwrap();
        let targets = dir.path().join("targets");
        {
            let _foreign = pretend::foreign_owner(&targets);
            let p = Protection::read(dir.path(), None);
            assert_eq!(p.mode, SecretsMode::Files);
            assert!(!p.protected && p.id.is_none());
            let problem = p
                .problem
                .expect("a store another account can change is said");
            assert_eq!(problem.code.as_deref(), Some(codes::STORE_NOT_PRIVATE));
            assert_eq!(problem.fields["problem"], "foreign_owner");
            assert_eq!(problem.fields["path"], targets.display().to_string());
        }
        assert!(Protection::read(dir.path(), None).problem.is_none());

        let dir = tempfile::tempdir().unwrap();
        let store = locked_store(dir.path(), &[("prod", None)]);
        let _foreign = pretend::foreign_owner(dir.path());
        let p = Protection::read(dir.path(), None);
        assert_eq!(p.mode, SecretsMode::Locked);
        assert!(p.protected);
        assert_eq!(p.id.as_ref(), Some(&store.store_id));
        assert_eq!(p.vault_id, super::VaultHeaderId::Known(store.vault_id));
        assert_eq!(p.slots, vec![LockSlotKind::RecoveryKey]);
        let problem = p
            .problem
            .expect("a protected store another account can change is said");
        assert_eq!(problem.code.as_deref(), Some(codes::STORE_NOT_PRIVATE));
    }

    /// It is said in place of a lost vault: whoever can change the store could have removed
    /// the vault, and the fix comes first.
    #[test]
    fn a_store_another_account_can_change_is_said_before_its_lost_vault() {
        let dir = tempfile::tempdir().unwrap();
        locked_store(dir.path(), &[]);
        std::fs::remove_file(dir.path().join(VAULT_FILE)).unwrap();
        let _foreign = pretend::foreign_owner(dir.path());
        let p = Protection::read(dir.path(), None);
        assert!(!p.protected && p.id.is_none());
        let problem = p.problem.expect("said");
        assert_eq!(problem.code.as_deref(), Some(codes::STORE_NOT_PRIVATE));
    }

    /// Unix, with no seam: a store folder others can write, as its real mode says, is said;
    /// its mode put back, the problem is gone.
    #[cfg(unix)]
    #[test]
    fn a_store_folder_others_can_write_is_said() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let targets = dir.path().join("targets");
        std::fs::create_dir_all(&targets).unwrap();
        std::fs::set_permissions(&targets, std::fs::Permissions::from_mode(0o777)).unwrap();
        let problem = Protection::read(dir.path(), None)
            .problem
            .expect("a folder others can write is said");
        assert_eq!(problem.code.as_deref(), Some(codes::STORE_NOT_PRIVATE));
        assert_eq!(problem.fields["problem"], "writable_by_others");
        std::fs::set_permissions(&targets, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert!(Protection::read(dir.path(), None).problem.is_none());
    }

    #[test]
    fn the_store_is_shown_under_the_home_as_paths_are() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("cfg").join("apprafter");
        std::fs::create_dir_all(&root).unwrap();
        let p = Protection::read(&root, Some(dir.path()));
        assert_eq!(
            p.store,
            format!("~/{}", Path::new("cfg").join("apprafter").display())
        );
    }

    fn rotating(root: &Path) {
        let file = root.join("store.yaml");
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(text.contains("secrets: locked"), "{text}");
        std::fs::write(
            &file,
            text.replace(
                "secrets: locked",
                "secrets: rotating\nrotating_to: a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5",
            ),
        )
        .unwrap();
    }

    #[test]
    fn a_key_change_another_process_runs_is_told_from_one_that_did_not_finish() {
        use cli_core::{StoreLock, TargetStorePaths};

        let dir = tempfile::tempdir().unwrap();
        locked_store(dir.path(), &[]);
        assert!(
            !Protection::read(dir.path(), None).rotation_running,
            "locked"
        );
        rotating(dir.path());
        let free = Protection::read(dir.path(), None);
        assert_eq!(free.mode, SecretsMode::Rotating);
        assert!(free.protected && free.problem.is_none(), "{free:?}");
        assert!(!free.rotation_running && !free.info().rotation_running);

        let (held_tx, held_rx) = std::sync::mpsc::channel();
        let (end_tx, end_rx) = std::sync::mpsc::channel::<()>();
        let root = dir.path().to_path_buf();
        let holder = std::thread::spawn(move || {
            let lock = StoreLock::exclusive(&TargetStorePaths::for_root(root)).unwrap();
            held_tx.send(()).unwrap();
            end_rx.recv().unwrap();
            drop(lock);
        });
        held_rx.recv().unwrap();
        let running = Protection::read(dir.path(), None);
        assert!(running.rotation_running && running.problem.is_none());
        assert!(running.info().rotation_running);
        end_tx.send(()).unwrap();
        holder.join().unwrap();
        assert!(!Protection::read(dir.path(), None).rotation_running);
    }

    #[cfg(unix)]
    #[test]
    fn a_rotating_store_whose_lock_cannot_be_probed_surfaces_a_problem() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        locked_store(dir.path(), &[]);
        rotating(dir.path());
        let lock_file = dir.path().join(".lock");
        std::fs::set_permissions(&lock_file, std::fs::Permissions::from_mode(0o000)).unwrap();
        let p = Protection::read(dir.path(), None);
        let _ = std::fs::set_permissions(&lock_file, std::fs::Permissions::from_mode(0o600));
        assert!(!p.rotation_running);
        assert!(p.problem.is_some());
    }
}
