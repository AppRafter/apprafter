// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! `lock off` (ADR 0068 §5; D.4a T37, §3.9). A locked store's secrets go back to files — each
//! target's token into its `credentials.yaml`, its caches re-sealed to the shared age key at
//! `Context::age_key_path` (`APPRAFTER_AGE_KEY`, else the default: O13) — in two phases: a
//! read-only plan ([`plan_off`]) that needs no secret, then six steps ([`execute_off`]) with
//! the vault opened from one prompt's input, every write under the store's held lock:
//!
//! 1. `store.yaml` says `unlocking` (after a re-read under the lock: a run that won the race
//!    finished meanwhile, and this one writes nothing);
//! 2. when a target has a cache to write back, the shared age key is there — loaded, or
//!    created when there is none, never replaced; a store with no cache gets none (D.4a f
//!    Task 3);
//! 3. per target, the vault's token written in clear where the file holds no clear token (a
//!    marker of this store, or no token) — a clear token is never overwritten (critic G2):
//!    one that differs from the vault's is kept, and named — and each cache re-sealed to the
//!    shared key and checked;
//! 4. every token written is read back from its file, and no marker of this store is left;
//!    then this computer's key of each Windows Hello slot of the vault is handed to the
//!    client to delete (D.4b B25), while the vault still names it;
//! 5. the vault is deleted, the directory synced;
//! 6. `store.yaml` says `files`.
//!
//! No vault datum is deleted before the files that replace it were read back (rule 4). A run
//! interrupted with the vault on disk finishes with one slot's secret; one interrupted after
//! step 5 finishes without one. `lock off` also backs out of an interrupted `lock on` (critic
//! G5): with no vault only `store.yaml` changes (a marker of the store then stops it:
//! `vault_gone`); with one, the steps above undo whatever it had moved, and a cache it had
//! not re-sealed is left as it was. Readers in between refuse (`lock_incomplete`). The plan is
//! Destructive, names each cache the destination key does not open (read without a secret),
//! and on a `locked` store refuses while a `credentials.yaml` holds a clear token (T42). On an
//! unlock a cache neither key opens is dropped and listed; a damaged one is said to be. A
//! marker of this store whose token the vault does not hold stops the run before anything is
//! written (`token_missing_from_vault`). Cancel is honoured until step 3: `store.yaml` is put
//! back.
//!
//! An interrupted key change (`secrets: rotating`, d4b-c2b Task 4) is finished by the same
//! six steps: while another process runs the change the store is answered
//! `key_change_running` (B84 c — the lock is taken without waiting, never waited out); with
//! the lock free the change is provably interrupted, and the plan asks a fresh secret of the
//! vault on disk as any unlock does. Under the lock the opened payload — never the plan's
//! words — decides which generation is there: one still retiring the previous store key, the
//! change's own already retired, or the store's own when the proposed keys never landed.
//! Every state folder is re-sealed to the shared age key with the vault's current and
//! retiring keys (each state write durable, B78), and state that does not parse — already
//! before the plan, on any interrupted start, or since — is set aside losslessly and named
//! (B79): a recovery is never refused for state it can preserve. The keys of the Windows
//! Hello slots the change dropped go to the client by id (B84 a, B25) while `store.yaml`
//! still lists them — before the unlocking marker clears the list. A crash after that marker
//! is an ordinary interrupted `lock off`, and its resume re-reads both store keys from the
//! vault it opens, so no cache either key holds is lost. The vault — and with it both keys —
//! is deleted only after every file was read back.

use std::path::{Path, PathBuf};

use cli_core::secrets::{CachedSecret, Identity};
use cli_core::target::TargetStorePaths;
use cli_core::{CliError, LockPhase, StoreLock, VaultProblem};
use cli_state::{DurableWrite, State, StatePaths, Write};
use serde::Serialize;

use super::facts::{HelloKeyDeleted, HelloKeys};
use super::faults::{self, FaultPoint};
use super::on::{change, dropped, refresh, sealed_and_checked, title, vault_err, DroppedCache};
use super::open::OpenedVault;
use super::reseal::{orphan_line, set_aside_line, state_folders, SetAside};
use crate::context::{Context, SecretString};
use crate::error::{CoreError, CoreResult};
use crate::op::{ChangeAction, Outcome, Plan, PlanClass, PlannedChange};
use crate::report::{Event, Reporter};
use crate::secrets::transfer::{self, Credentials, Opened};
use crate::secrets::{
    read_store_file, read_vault, sync_root, vault_on_disk, vault_path, write_store_file, CacheKey,
    KeySession, SecretsMode, StoreFile, StoreId, STORE_FILE, STORE_FILE_FORMAT,
};
use crate::vault::SlotKind;
use crate::vault::{SlotId, UnlockedVault, VaultFile, VaultHeader, VaultId};
use crate::CancellationToken;

/// Tests: what [`AFTER_FILES_WRITE`] runs on the store.
#[cfg(test)]
pub(super) type FilesHook = Box<dyn Fn(&TargetStorePaths)>;

#[cfg(test)]
thread_local! {
    /// Tests: runs on the store right after step 3 wrote the files, standing in for a file
    /// that does not hold what was written (step 4 must catch it).
    pub(super) static AFTER_FILES_WRITE: std::cell::RefCell<Option<FilesHook>> =
        const { std::cell::RefCell::new(None) };
}

/// What a plan of `lock off` starts from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LockOffStart {
    /// The store is in files: nothing to do.
    NotLocked,
    /// An interrupted `lock on` that wrote no vault: only `store.yaml` goes back to files.
    BackOutNoVault,
    /// The vault's secrets go back to files, with one slot's secret. `from` is the state the
    /// plan read: `Locked`; `Locking` (an interrupted `lock on`, backed out); `Unlocking` (an
    /// interrupted `lock off`, finished).
    Unlock { id: StoreId, from: SecretsMode },
    /// An interrupted `lock off` past its vault's deletion: every secret is in files already.
    FinishNoVault { id: StoreId },
    /// An interrupted key change (d4b-c2b Task 4): the store reads `secrets: rotating`, its
    /// write lock free (B84 c — the change is provably not running). The vault on disk — the
    /// change's own, or the store's own when the proposed keys never landed, which the opened
    /// payload decides under the lock — goes back to files with one fresh slot's secret. `to`
    /// is the vault the change proposed (`rotating_to`), still named by the file the run
    /// re-reads under the lock.
    Rotate { id: StoreId, to: VaultId },
}

/// What [`execute_off`] carries out. It never crosses IPC (`Plan::payload`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LockOffPayload {
    start: LockOffStart,
    dest: PathBuf,
    dest_exists: bool,
    needs_key: bool,
}

impl LockOffPayload {
    pub fn start(&self) -> &LockOffStart {
        &self.start
    }

    /// The shared age key the caches go to (O13).
    pub fn dest(&self) -> &Path {
        &self.dest
    }

    /// Whether a key is at [`LockOffPayload::dest`] already; else a run that needs one
    /// ([`LockOffPayload::needs_key`]) creates it.
    pub fn dest_exists(&self) -> bool {
        self.dest_exists
    }

    /// Whether the plan found a cache to write back under the shared key (D.4a f Task 3):
    /// only then is the key at [`LockOffPayload::dest`] read, created or named — the run
    /// decides again under the store's lock. [`LockOffPayload::dest_exists`] is `false` when
    /// it was not read.
    pub fn needs_key(&self) -> bool {
        self.needs_key
    }

    /// Whether the run needs the vault opened with one slot's secret (`lock::open_at`).
    pub fn needs_secret(&self) -> bool {
        matches!(
            self.start,
            LockOffStart::Unlock { .. } | LockOffStart::Rotate { .. }
        )
    }

    /// The store whose vault the secret opens.
    pub fn store_id(&self) -> Option<&StoreId> {
        match &self.start {
            LockOffStart::Unlock { id, .. }
            | LockOffStart::FinishNoVault { id }
            | LockOffStart::Rotate { id, .. } => Some(id),
            LockOffStart::NotLocked | LockOffStart::BackOutNoVault => None,
        }
    }
}

/// What a run of `lock off` did. `Serialize` for the desktop's flow (d4a-g), which adds its
/// TypeScript export; the CLI prints text (T60: no `--json` in D.4a).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LockedOff {
    pub store: String,
    pub store_id: Option<String>,
    /// The store was in files, or another run finished first: nothing was written.
    pub not_locked: bool,
    /// An interrupted `lock on` was backed out.
    pub backed_out: bool,
    /// Targets whose token was written back in clear.
    pub tokens_restored: Vec<String>,
    /// Targets whose clear token, written while a run was interrupted, differs from the
    /// vault's: the clear one was kept (critic G2's mirror rule).
    pub tokens_kept: Vec<String>,
    pub caches_resealed: u32,
    /// Caches neither the vault's key nor the shared one could open, on an unlock: dropped
    /// (`--refresh` fetches them again).
    pub caches_dropped: Vec<DroppedCache>,
    /// The same, on a back-out of `lock on`, which had not touched them: left as they were
    /// (critic finding 10).
    pub caches_left: Vec<DroppedCache>,
    /// The shared age key the caches are sealed to now; `None` when the run moved no cache,
    /// and so loaded and created no key (D.4a f Task 3).
    pub age_key: Option<String>,
    pub age_key_created: bool,
    /// This computer's key of each Windows Hello slot of the vault, handed to the client
    /// before the vault went (D.4b B25). Left out of the JSON when there were none, so the
    /// desktop reads D.4a's outcome byte for byte (F7).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub hello_keys: Vec<HelloKeyGone>,
    /// B79's line for each `state.json` that did not parse and was renamed aside — never
    /// deleted, lossless — where a key change was under way. Left out of the JSON when there
    /// were none (F7).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub set_aside: Vec<String>,
    /// B85's line for each state folder no target uses that the run re-sealed. Left out of
    /// the JSON when there were none (F7).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub orphans: Vec<String>,
}

impl LockedOff {
    fn empty(ctx: &Context) -> LockedOff {
        LockedOff {
            store: ctx.config_root().display().to_string(),
            store_id: None,
            not_locked: false,
            backed_out: false,
            tokens_restored: Vec::new(),
            tokens_kept: Vec::new(),
            caches_resealed: 0,
            caches_dropped: Vec::new(),
            caches_left: Vec::new(),
            age_key: None,
            age_key_created: false,
            hello_keys: Vec::new(),
            set_aside: Vec::new(),
            orphans: Vec::new(),
        }
    }
}

/// What `lock off` did with this computer's key of one Windows Hello slot (D.4b B25).
/// `Serialize` with `LockedOff`; its TypeScript export is d4b-c4's.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct HelloKeyGone {
    /// The slot's id, 32 hex characters (surfaces show the first 8).
    pub slot: String,
    pub label: String,
    pub deleted: HelloKeyDeleted,
}

fn stage(reporter: &dyn Reporter, index: u32, title: &str) {
    reporter.report(Event::Stage {
        index,
        total: 4,
        title: title.to_string(),
    });
}

/// The first target whose credentials file is a marker of store `id`.
fn marked(
    store: &TargetStorePaths,
    targets: &[String],
    id: &StoreId,
) -> CoreResult<Option<String>> {
    for target in targets {
        if let Credentials::Marker(m) = transfer::credentials(store, target)? {
            if &m == id {
                return Ok(Some(target.clone()));
            }
        }
    }
    Ok(None)
}

/// No vault, yet `target`'s credentials file names it: its token went with the vault. `phase`
/// is what `store.yaml` says.
fn vault_gone(root: &Path, target: &str, phase: SecretsMode) -> CoreError {
    let detail = match phase {
        SecretsMode::Locking => format!(
            "`store.yaml` says a `lock on` was interrupted, and there is no vault, yet the \
             credentials file of `{target}` names it"
        ),
        _ => format!(
            "`store.yaml` says an earlier `lock off` deleted it, and the credentials file of \
             `{target}` still names it"
        ),
    };
    CoreError::Cli(CliError::VaultUnreadable {
        path: vault_path(root),
        problem: VaultProblem::Missing,
        detail,
    })
}

fn store_changed(root: &Path, prepared: SecretsMode, now: SecretsMode) -> CoreError {
    CoreError::Cli(CliError::StoreChanged {
        store: root.to_path_buf(),
        prepared: prepared.into(),
        now: now.into(),
    })
}

fn files_not_kept(store: &TargetStorePaths, what: &str) -> CoreError {
    CoreError::Cli(CliError::FilesNotKept {
        what: what.to_string(),
        vault: vault_path(store.root()),
    })
}

/// The store lock, held: every write of `lock off` needs it (T28).
fn held_lock(ctx: &Context, reporter: &dyn Reporter) -> CoreResult<StoreLock> {
    let held = crate::target::lock_store(ctx, reporter)?;
    if held.is_held() {
        Ok(held)
    } else {
        Err(CoreError::Cli(CliError::VaultNeedsWriteLock {
            store: ctx.config_root().to_path_buf(),
        }))
    }
}

/// `store.yaml` says files, on disk.
fn write_files(store: &TargetStorePaths, held: &StoreLock) -> CoreResult<()> {
    write_store_file(
        store.root(),
        &StoreFile {
            format: STORE_FILE_FORMAT,
            secrets: SecretsMode::Files,
            id: None,
            slots: Vec::new(),
            unlock_timeout_min: None,
            rotation: None,
        },
        held,
    )?;
    sync_root(store)?;
    Ok(())
}

/// The plan of `lock off` (Destructive, T37): read-only, and without a secret — `store.yaml`,
/// every target's credentials and state, the key at the destination when a cache goes back
/// under it (read, never created), and which caches it does not open. A key there that does
/// not load stops such a plan: it is never replaced.
pub fn plan_off(ctx: &Context) -> CoreResult<Plan<LockOffPayload>> {
    let store = ctx.store();
    let root = ctx.config_root();
    let dest = ctx.age_key_path().to_path_buf();
    let targets = cli_core::list_target_names(&store)?;
    // D.4a f Task 3: only an unlock moves caches; the other starts read no key and no state.
    let plan = |start, title: String, changes, dest_keys: &[Identity], needs_key| Plan {
        class: PlanClass::Destructive,
        title,
        changes,
        payload: LockOffPayload {
            start,
            dest: dest.clone(),
            dest_exists: !dest_keys.is_empty(),
            needs_key,
        },
    };
    let Some(file) = read_store_file(root)?.filter(|f| f.secrets != SecretsMode::Files) else {
        return Ok(plan(
            LockOffStart::NotLocked,
            format!("The target store at {} is not locked", root.display()),
            Vec::new(),
            &[],
            false,
        ));
    };
    // WI-475's refusal, when the change is planned (d4a-h F1): a locked store another account
    // can change is refused before its lock password is asked. Read only, as the plan is.
    cli_core::store_privacy::ensure_private(&store)?;
    let Some(id) = file.id.clone() else {
        return Err(CoreError::Cli(CliError::StoreFileUnreadable {
            path: root.join(STORE_FILE),
            detail: "it names no id".to_string(),
        }));
    };
    // D.4b B63, F2: `lock off` from an unfinished key change opens each cache with either
    // store key the vault holds (d4b-c2b Task 4 brings `lock off` from `rotating`). While
    // another process runs the change the store is answered `key_change_running` (B84 c,
    // WI-1005) — retried when it ends, never treated as interrupted; the probe's own
    // refusals pass through as themselves. With the lock free the interrupted change is
    // provable, and the unlock below plans over the vault on disk.
    let mut interrupted_change = None;
    if file.secrets == SecretsMode::Rotating {
        match super::slots::key_change_refusal(&store) {
            CliError::LockIncomplete {
                phase: LockPhase::Rotating,
                ..
            } => {}
            refusal => return Err(CoreError::Cli(refusal)),
        }
        let rotation = file.rotation.clone().ok_or_else(|| {
            CoreError::Cli(CliError::StoreFileUnreadable {
                path: root.join(STORE_FILE),
                detail: "it says `secrets: rotating` and names no key change".to_string(),
            })
        })?;
        // No vault, no opener and no tokens: the keys the caches are sealed to went with it.
        // The finish refuses the same store; this flow never calls it recoverable.
        if !vault_on_disk(root)? {
            return Err(CoreError::Cli(CliError::VaultUnreadable {
                path: vault_path(root),
                problem: VaultProblem::Missing,
                detail: "`store.yaml` says a key change was under way, and there is no vault \
                         on disk to unlock"
                    .to_string(),
            }));
        }
        interrupted_change = Some(rotation);
    }
    let vault = vault_on_disk(root)?;
    match file.secrets {
        SecretsMode::Locking if !vault => {
            // Critic finding 16 (b): a marker of this store with no vault — its token went
            // with the vault — is never called files.
            if let Some(target) = marked(&store, &targets, &id)? {
                return Err(vault_gone(root, &target, SecretsMode::Locking));
            }
            Ok(plan(
                LockOffStart::BackOutNoVault,
                title("Back out of the interrupted `lock on` of", root, &targets),
                vec![change(
                    "StoreFile",
                    STORE_FILE,
                    ChangeAction::Update,
                    "back to `secrets: files`: the interrupted `lock on` had moved nothing",
                )],
                &[],
                false,
            ))
        }
        SecretsMode::Unlocking if !vault => {
            if let Some(target) = marked(&store, &targets, &id)? {
                return Err(vault_gone(root, &target, SecretsMode::Unlocking));
            }
            Ok(plan(
                LockOffStart::FinishNoVault { id },
                title("Finish unlocking the secrets of", root, &targets),
                vec![change(
                    "StoreFile",
                    STORE_FILE,
                    ChangeAction::Update,
                    "`secrets: files`: every secret is in files already",
                )],
                &[],
                false,
            ))
        }
        from => {
            let lead = match from {
                SecretsMode::Locking => "Back out of locking the secrets of",
                SecretsMode::Unlocking => "Finish unlocking the secrets of",
                SecretsMode::Rotating => {
                    "Finish the interrupted key change and unlock the secrets of"
                }
                _ => "Unlock the secrets of",
            };
            // B79, d4b-c2b Task 4: every state folder the run will read — a target's, and
            // one no target uses (B85) — is discovered now: its caches named where the run
            // moves them, an unparsable file named for the set-aside that preserves its
            // bytes, never a refusal of an interrupted start's recovery. A `locked` store
            // reads strictly, and keeps its shipped refusal of state that does not parse.
            let tolerant = from != SecretsMode::Locked;
            let rotating = from == SecretsMode::Rotating;
            let orphans = orphan_folders(&store, tolerant)?;
            let needs_key = targets_have_caches(&store, &targets, tolerant)?
                || orphans.iter().any(|(_, caches, _)| *caches);
            let dest_keys = if needs_key {
                transfer::shared_identities(std::slice::from_ref(&dest))?
            } else {
                Vec::new()
            };
            let mut changes = survey(
                &store, root, &targets, &id, from, &dest, &dest_keys, needs_key,
            )?;
            for (folder, caches, corrupt) in &orphans {
                if *caches {
                    let otherwise = match from {
                        SecretsMode::Locking => {
                            "left as it is if the vault's age key cannot \
                         open it: the interrupted `lock on` had not re-sealed it"
                        }
                        SecretsMode::Rotating => {
                            "dropped if none of the vault's age keys — \
                         its own and the one an interrupted key change retires — can open \
                         it; no target uses its folder"
                        }
                        _ => {
                            "dropped if the vault's age key cannot open it; no target uses \
                         its folder, so nothing fetches it again"
                        }
                    };
                    changes.push(change(
                        "Cache",
                        folder,
                        ChangeAction::Update,
                        &format!(
                            "cached secrets of a state folder no target uses: re-sealed to \
                             the shared age key at {}; {otherwise}",
                            dest.display()
                        ),
                    ));
                }
                if tolerant && *corrupt {
                    changes.push(change(
                        "State",
                        folder,
                        ChangeAction::Update,
                        "its state file does not parse: renamed aside on this run, \
                         never deleted, and named",
                    ));
                }
            }
            let dropped = interrupted_change
                .as_ref()
                .map(|rotation| rotation.hello_drop.as_slice())
                .unwrap_or_default();
            if rotating && !dropped.is_empty() {
                changes.push(change(
                    "HelloKeys",
                    "Windows Hello",
                    ChangeAction::Update,
                    "this computer's keys of the ways in the interrupted key change \
                     dropped, handed to you to delete",
                ));
            }
            let start = match interrupted_change {
                Some(rotation) => LockOffStart::Rotate {
                    id,
                    to: rotation.to,
                },
                None => LockOffStart::Unlock { id, from },
            };
            Ok(plan(
                start,
                title(lead, root, &targets),
                changes,
                &dest_keys,
                needs_key,
            ))
        }
    }
}

/// What an unlock will move (§3.11's `lock off` strings). On a `locked` store a clear token
/// stops the plan (T37, T42). Each cache the destination key (`dest_keys`, empty when none is
/// there yet) does not open is named with what may become of it (critic finding 10): on an
/// unlock dropped when the vault's key cannot open it either; on a back-out left as it was.
/// The shared key is named only when a cache goes back under it (`needs_key`).
#[allow(clippy::too_many_arguments)]
fn survey(
    store: &TargetStorePaths,
    root: &Path,
    targets: &[String],
    id: &StoreId,
    from: SecretsMode,
    dest: &Path,
    dest_keys: &[Identity],
    needs_key: bool,
) -> CoreResult<Vec<PlannedChange>> {
    let dest_exists = !dest_keys.is_empty();
    let mut changes = Vec::new();
    for target in targets {
        changes.push(match transfer::credentials(store, target)? {
            Credentials::Marker(m) if &m == id => change(
                "Credentials",
                target,
                ChangeAction::Move,
                "vault → credentials.yaml",
            ),
            Credentials::Marker(m) => change(
                "Credentials",
                target,
                ChangeAction::Keep,
                &format!(
                    "its token is in the vault of another target store ({m}), and stays there"
                ),
            ),
            Credentials::Clear(_) if from == SecretsMode::Locked => {
                return Err(CoreError::Cli(transfer::outside_vault(store, target)))
            }
            Credentials::Clear(_) => change(
                "Credentials",
                target,
                ChangeAction::Keep,
                "a token in clear in credentials.yaml: kept, never replaced by the vault's",
            ),
            Credentials::Absent => change(
                "Credentials",
                target,
                ChangeAction::Move,
                "vault → credentials.yaml, when the vault holds a token for it",
            ),
        });
        let state = match State::load_or_default(&StatePaths::for_active_target(store, target)) {
            Ok(state) => Some(state),
            // B79, d4b-c2b Task 4: an interrupted start's recovery is never stranded by
            // state that stopped parsing before it — the plan names the set-aside that
            // preserves the bytes, and the run renames the file aside. A `locked` store
            // keeps its shipped refusal; any other read error is the store's own.
            Err(cli_core::CliError::InvalidState { .. }) if from != SecretsMode::Locked => {
                changes.push(change(
                    "State",
                    target,
                    ChangeAction::Update,
                    &format!(
                        "its state file does not parse: renamed aside on this run, never \
                         deleted, and named — `apprafter import --force --target {target}` \
                         rebuilds it"
                    ),
                ));
                None
            }
            Err(e) => return Err(e.into()),
        };
        let Some(h) = state.and_then(|s| s.hetzner_cloud) else {
            continue;
        };
        for (secret, armored) in [
            (CachedSecret::Kubeconfig, &h.kubeconfig_age),
            (CachedSecret::ArgocdPassword, &h.argocd_admin_password_age),
        ] {
            let Some(armored) = armored else {
                continue;
            };
            if transfer::open_with_any(armored, dest_keys).is_some() {
                continue;
            }
            let otherwise = if from == SecretsMode::Locking {
                "left as it is if the vault's age key cannot open it either: the interrupted \
                 `lock on` had not re-sealed it"
                    .to_string()
            } else if from == SecretsMode::Rotating {
                format!(
                    "dropped if none of the vault's age keys — its own and the one an \
                     interrupted key change retires — can open it, and `{}` fetches it again",
                    refresh(secret, target)
                )
            } else {
                format!(
                    "dropped if the vault's age key cannot open it either, and `{}` fetches \
                     it again",
                    refresh(secret, target)
                )
            };
            changes.push(change(
                "Cache",
                target,
                ChangeAction::Update,
                &format!(
                    "its cached {}: re-sealed from the vault to the shared age key at {}; \
                     {otherwise}",
                    secret.noun(),
                    dest.display()
                ),
            ));
        }
    }
    // D.4a f Task 3: a run that writes no cache back loads and creates no key: none is named.
    if needs_key {
        changes.push(if dest_exists {
            change(
                "AgeKey",
                &dest.display().to_string(),
                ChangeAction::Keep,
                "used as it is: every target store in files shares it",
            )
        } else {
            change(
                "AgeKey",
                &dest.display().to_string(),
                ChangeAction::Create,
                "created: the key every target store in files shares",
            )
        });
    }
    changes.push(change(
        "Vault",
        &vault_path(root).display().to_string(),
        ChangeAction::Delete,
        "after every token and cache written to files was read back",
    ));
    Ok(changes)
}

/// Carries out `plan` (module docs); `opened` is the vault opened with one slot's secret when
/// [`LockOffPayload::needs_secret`]. `Completed { not_locked }` when another run finished
/// first; `Cancelled` before step 3, with `store.yaml` put back.
pub fn execute_off(
    ctx: &Context,
    plan: Plan<LockOffPayload>,
    opened: Option<OpenedVault>,
    reporter: &dyn Reporter,
    cancel: &CancellationToken,
) -> CoreResult<Outcome<LockedOff>> {
    if cancel.is_cancelled() {
        return Ok(Outcome::Cancelled {
            cleaned: Vec::new(),
            left: Vec::new(),
        });
    }
    let payload = plan.payload;
    let store = ctx.store();
    let root = ctx.config_root();
    let mut done = LockedOff::empty(ctx);
    match payload.start.clone() {
        LockOffStart::NotLocked => done.not_locked = true,
        LockOffStart::BackOutNoVault => {
            let held = held_lock(ctx, reporter)?;
            match read_store_file(root)? {
                Some(f) if f.secrets == SecretsMode::Locking && !vault_on_disk(root)? => {
                    // Re-read under the lock, as the finish below: a marker of this store
                    // with no vault stops it (critic finding 16 (b)).
                    if let Some(id) = f.id.as_ref() {
                        let targets = cli_core::list_target_names(&store)?;
                        if let Some(left) = marked(&store, &targets, id)? {
                            return Err(vault_gone(root, &left, SecretsMode::Locking));
                        }
                    }
                    write_files(&store, &held)?;
                    done.backed_out = true;
                    done.store_id = f.id.map(|i| i.to_string());
                }
                Some(f) if f.secrets != SecretsMode::Files => {
                    return Err(store_changed(root, SecretsMode::Locking, f.secrets))
                }
                _ => done.not_locked = true,
            }
        }
        LockOffStart::FinishNoVault { id } => {
            let held = held_lock(ctx, reporter)?;
            match read_store_file(root)? {
                Some(f)
                    if f.secrets == SecretsMode::Unlocking
                        && f.id.as_ref() == Some(&id)
                        && !vault_on_disk(root)? =>
                {
                    let targets = cli_core::list_target_names(&store)?;
                    if let Some(left) = marked(&store, &targets, &id)? {
                        return Err(vault_gone(root, &left, SecretsMode::Unlocking));
                    }
                    write_files(&store, &held)?;
                    faults::hit(ctx, FaultPoint::AfterFiles)?;
                    done.store_id = Some(id.to_string());
                }
                Some(f) if f.secrets != SecretsMode::Files => {
                    return Err(store_changed(root, SecretsMode::Unlocking, f.secrets))
                }
                _ => done.not_locked = true,
            }
        }
        LockOffStart::Unlock { id, from } => {
            let Some(opened) = opened else {
                return Err(CoreError::Cli(CliError::Other(
                    "`lock off` needs the store's lock password or recovery key to open its \
                     vault; nothing was written"
                        .to_string(),
                )));
            };
            return unlock(ctx, &payload, &id, from, opened, reporter, cancel, done);
        }
        LockOffStart::Rotate { id, to } => {
            let Some(opened) = opened else {
                return Err(CoreError::Cli(CliError::Other(
                    "`lock off` needs the store's lock password or recovery key to open its \
                     vault; nothing was written"
                        .to_string(),
                )));
            };
            return unlock_rotating(ctx, &payload, &id, to, opened, reporter, cancel, done);
        }
    }
    Ok(Outcome::Completed { result: done })
}

/// Steps 1–6 with the vault open.
#[allow(clippy::too_many_arguments)]
fn unlock(
    ctx: &Context,
    payload: &LockOffPayload,
    id: &StoreId,
    from: SecretsMode,
    opened: OpenedVault,
    reporter: &dyn Reporter,
    cancel: &CancellationToken,
    mut done: LockedOff,
) -> CoreResult<Outcome<LockedOff>> {
    let store = ctx.store();
    let root = ctx.config_root();
    stage(reporter, 1, "Opening the vault");
    let held = held_lock(ctx, reporter)?;
    let file = match read_store_file(root)? {
        Some(f) if f.secrets != SecretsMode::Files => f,
        _ => {
            done.not_locked = true;
            return Ok(Outcome::Completed { result: done });
        }
    };
    // D.4b B63, F2: a key change that stopped after this `lock off` was planned is
    // finished first (d4b-c2b brings `lock off` from `rotating`); D.4a's steps never run
    // over it — whose `unlocking` write would carry the key change's fields on.
    if matches!(file.secrets, SecretsMode::Rotating) {
        return Err(CoreError::Cli(CliError::LockIncomplete {
            store: root.to_path_buf(),
            phase: cli_core::LockPhase::Rotating,
        }));
    }
    if file.id.as_ref() != Some(id) || !vault_on_disk(root)? {
        return Err(store_changed(root, from, file.secrets));
    }
    let disk = read_vault(&store, id)?;
    let vault = VaultFile::parse(&disk)
        .and_then(|parsed| parsed.open_with_key(&opened.key, opened.vault_id))
        .map_err(|e| vault_err(root, e))?;
    // The store key an interrupted key change may still retire (§4.5 behind a `locked` file,
    // or a `lock off` whose store read `rotating` when its marker went): caches under it are
    // opened with it too, never dropped as unreadable (d4b-c2b).
    let retiring = vault
        .payload()
        .retiring_identity()
        .map_err(|e| vault_err(root, e))?;
    let targets = cli_core::list_target_names(&store)?;
    // Before any write: every marker of this store has its token in the vault (T43).
    for target in &targets {
        if let Credentials::Marker(m) = transfer::credentials(&store, target)? {
            if &m == id && vault.payload().hetzner_token(target).is_none() {
                return Err(CoreError::Cli(CliError::TokenMissingFromVault {
                    target: target.clone(),
                    store: root.to_path_buf(),
                }));
            }
        }
    }
    // Step 1: unlocking.
    let unlocking = StoreFile {
        secrets: SecretsMode::Unlocking,
        ..file.clone()
    };
    write_store_file(root, &unlocking, &held)?;
    sync_root(&store)?;
    faults::hit(ctx, FaultPoint::AfterStoreFileUnlocking)?;
    // Step 2: the shared key, never replaced — and only when a cache goes back under it,
    // decided here under the held lock (D.4a f Task 3) from every folder the run reads: a
    // target's, and an orphan folder's alike (B85), read the way the run reads state (B79:
    // a file that does not parse holds none that can move — its set-aside preserves the
    // bytes and is named; the `locked` store's own refusal stood at the plan).
    let shared = if key_needed(&store, &targets)? {
        let (identity, created) = transfer::shared_identity_at(&payload.dest)?;
        done.age_key = Some(payload.dest.display().to_string());
        done.age_key_created = created;
        Some(transfer::shared_key(identity, payload.dest.clone()))
    } else {
        None
    };
    faults::hit(ctx, FaultPoint::AfterSharedKey)?;
    if cancel.is_cancelled() {
        write_store_file(root, &file, &held)?;
        sync_root(&store)?;
        let left = if done.age_key_created {
            vec![payload.dest.display().to_string()]
        } else {
            Vec::new()
        };
        return Ok(Outcome::Cancelled {
            cleaned: vec![root.join(STORE_FILE).display().to_string()],
            left,
        });
    }
    // Step 3: tokens and caches into files — every state write durable (B78), a file that
    // stopped parsing set aside losslessly and named (B79), the folders no target uses
    // re-sealed with the rest (B85), and both store keys the opened vault holds opening
    // what they sealed (d4b-c2b).
    let vault_key = transfer::store_key(
        root,
        KeySession::new(opened.key.clone(), opened.vault_id, root.to_path_buf()),
        disk,
    );
    write_files_and_check(
        ctx,
        reporter,
        &store,
        &held,
        &payload.dest,
        &targets,
        id,
        &vault,
        &vault_key,
        retiring.as_ref(),
        shared.as_ref(),
        from,
        &mut done,
    )?;
    // D.4b B25: this computer's Windows Hello keys of the vault's Hello slots are handed
    // over while the vault still names them — after the files' read-back, before the
    // vault is deleted. A key the client could not delete is listed, never a reason to
    // keep the store from files.
    done.hello_keys = hello_keys_gone(ctx, id, vault.header());
    remove_vault_and_write_files(ctx, &store, root, &held, reporter, id, &mut done)?;
    done.backed_out = from == SecretsMode::Locking;
    Ok(Outcome::Completed { result: done })
}

/// D.4b B25: each Windows Hello slot of the vault (its header authenticated by the data
/// key), its key on this computer handed to the client (`Context::hello_keys`); what
/// became of each, for the outcome.
fn hello_keys_gone(ctx: &Context, id: &StoreId, header: &VaultHeader) -> Vec<HelloKeyGone> {
    header
        .slots
        .iter()
        .filter(|slot| slot.kind == SlotKind::WindowsHello)
        .map(|slot| HelloKeyGone {
            slot: slot.id.to_string(),
            label: slot.label.clone(),
            deleted: HelloKeys::delete(&**ctx.hello_keys(), id, slot),
        })
        .collect()
}

/// Step 3's caches for one folder — a target's, or one no target uses: one the shared key
/// opens already skipped (a resume, or never re-sealed by an interrupted `lock on`); one the
/// vault's key — or, with `retiring`, the store key an interrupted key change still retires
/// — opens re-sealed to the shared key and checked; one neither opens dropped and listed on
/// an unlock (T37, as the plan said), but left and listed on a back-out of `lock on`
/// (`phase` locking), which had not touched it (critic G5, finding 10). A damaged one is
/// named so (rule 3). F13: a cache the shared key opens — re-sealed or skipped — records
/// nothing (the shared key is the unrecorded default); a dropped one loses its record; a
/// left one keeps whatever it had. The state is read again under the held lock and only its
/// caches change (WI-487), the write durable before it returns (B78).
#[allow(clippy::too_many_arguments)]
fn reseal(
    store: &TargetStorePaths,
    held: &StoreLock,
    target: &str,
    orphan: bool,
    vault_key: &CacheKey,
    retiring: Option<&Identity>,
    shared: &CacheKey,
    phase: SecretsMode,
    done: &mut LockedOff,
) -> CoreResult<()> {
    let paths = StatePaths::for_active_target(store, target);
    // B78, B79: the file durable before the step goes on; one that stopped parsing is
    // renamed aside, never deleted, and named — the run says what was set aside, never
    // that it was recovered.
    let change = |state: &mut State| -> CoreResult<Write> {
        reseal_caches(
            store, target, orphan, vault_key, retiring, shared, phase, state, done,
        )
    };
    if let DurableWrite::SetAside(to) = State::update_durable::<CoreError>(&paths, held, change)? {
        done.set_aside.push(set_aside_line(&SetAside {
            folder: super::reseal::StateFolder::target(target),
            to,
        }));
    }
    Ok(())
}

/// [`reseal`]'s change to the state read again under the lock.
#[allow(clippy::too_many_arguments)]
fn reseal_caches(
    store: &TargetStorePaths,
    target: &str,
    orphan: bool,
    vault_key: &CacheKey,
    retiring: Option<&Identity>,
    shared: &CacheKey,
    phase: SecretsMode,
    state: &mut State,
    done: &mut LockedOff,
) -> CoreResult<Write> {
    let Some(mut h) = state.hetzner_cloud.clone() else {
        return Ok(Write::Leave);
    };
    let mut changed = false;
    for secret in [CachedSecret::Kubeconfig, CachedSecret::ArgocdPassword] {
        let (slot, record) = h.cache_mut(secret);
        let Some(armored) = slot.clone() else {
            continue;
        };
        let under_shared = transfer::opened_by(shared, secret, &armored)?;
        if let Opened::Plain(_) = under_shared {
            if record.take().is_some() {
                changed = true;
            }
            continue;
        }
        let under_vault = transfer::opened_by(vault_key, secret, &armored)?;
        if let Opened::Plain(plain) = &under_vault {
            *slot = Some(sealed_and_checked(store, shared, secret, target, plain)?);
            *record = None;
            changed = true;
            done.caches_resealed += 1;
            continue;
        }
        // d4b-c2b: the store key an interrupted key change retires may hold a cache the new
        // one does not — it opens the cache, and the cache is re-sealed, never dropped.
        if let Some(plain) =
            retiring.and_then(|key| transfer::open_with_any(&armored, std::slice::from_ref(key)))
        {
            *slot = Some(sealed_and_checked(store, shared, secret, target, &plain)?);
            *record = None;
            changed = true;
            done.caches_resealed += 1;
            continue;
        }
        let damaged =
            matches!(under_vault, Opened::Damaged) || matches!(under_shared, Opened::Damaged);
        let why = if damaged {
            "it is damaged: the age key it was sealed to does not decrypt it".to_string()
        } else if retiring.is_some() {
            "neither of the vault's two age keys — its own and the one the interrupted key \
             change retires — decrypts it"
                .to_string()
        } else {
            "neither the vault's age key nor the shared one decrypts it".to_string()
        };
        if phase == SecretsMode::Locking {
            done.caches_left.push(dropped(
                target,
                secret,
                &format!("{why}; the interrupted `lock on` had not re-sealed it, so it stays"),
            ));
        } else {
            *slot = None;
            *record = None;
            changed = true;
            let what = if orphan {
                "no target uses its folder, so nothing fetches it again"
            } else {
                "`--refresh` fetches it again"
            };
            done.caches_dropped
                .push(dropped(target, secret, &format!("{why}; {what}")));
        }
    }
    if !changed {
        return Ok(Write::Leave);
    }
    state.hetzner_cloud = Some(h);
    Ok(Write::Save)
}

/// What the flow reads of one folder's `state.json`: whether it holds a sealed cache to
/// move, and whether it does not parse. `tolerant` is an interrupted start's read (B79,
/// d4b-c2b Task 4): a file that does not parse holds none that can move — the run preserves
/// its bytes by the named set-aside, and the plan names that. A `locked` store reads
/// strictly: a file that does not parse refuses, naming itself.
fn folder_facts(store: &TargetStorePaths, name: &str, tolerant: bool) -> CoreResult<(bool, bool)> {
    let paths = StatePaths::for_active_target(store, name);
    match State::load_or_default(&paths) {
        Ok(state) => {
            let caches = state.hetzner_cloud.is_some_and(|h| {
                h.kubeconfig_age.is_some() || h.argocd_admin_password_age.is_some()
            });
            Ok((caches, false))
        }
        Err(cli_core::CliError::InvalidState { .. }) if tolerant => Ok((false, true)),
        Err(e) => Err(e.into()),
    }
}

/// The state folders no target uses (B85), by name, with what the run finds in each: a
/// sealed cache to re-seal, and whether its `state.json` does not parse. Read at
/// [`folder_facts`]' tolerance — strictly for a `locked` store, tolerantly for an
/// interrupted start's recovery.
fn orphan_folders(
    store: &TargetStorePaths,
    tolerant: bool,
) -> CoreResult<Vec<(String, bool, bool)>> {
    let mut out = Vec::new();
    for folder in state_folders(store)? {
        if !folder.orphan {
            continue;
        }
        let (caches, corrupt) = folder_facts(store, &folder.name, tolerant)?;
        out.push((folder.name, caches, corrupt));
    }
    Ok(out)
}

/// Whether any of `targets` holds a sealed cache, read at [`folder_facts`]' tolerance.
fn targets_have_caches(
    store: &TargetStorePaths,
    targets: &[String],
    tolerant: bool,
) -> CoreResult<bool> {
    for target in targets {
        if folder_facts(store, target, tolerant)?.0 {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Whether a cache goes back under the shared age key (D.4a f Task 3), decided under the
/// held lock from the folders as they are there: a target's, and an orphan folder's alike
/// (B85) — read the way the run reads state (B79: a file that does not parse holds none
/// that can move; its set-aside preserves the bytes and is named).
fn key_needed(store: &TargetStorePaths, targets: &[String]) -> CoreResult<bool> {
    Ok(targets_have_caches(store, targets, true)?
        || orphan_folders(store, true)?
            .iter()
            .any(|(_, caches, _)| *caches))
}

/// `folder`'s `state.json`, read durably: an unparsable file is renamed aside — never
/// deleted — and named (B79); a file that parses is put back byte for byte.
fn set_aside_if_corrupt(
    store: &TargetStorePaths,
    held: &StoreLock,
    folder: &super::reseal::StateFolder,
    done: &mut LockedOff,
) -> CoreResult<()> {
    let paths = StatePaths::for_active_target(store, &folder.name);
    let wrote = State::update_durable::<CoreError>(&paths, held, |_: &mut State| Ok(Write::Leave))?;
    if let DurableWrite::SetAside(to) = wrote {
        done.set_aside.push(set_aside_line(&SetAside {
            folder: folder.clone(),
            to,
        }));
    }
    Ok(())
}

/// Every state folder no target uses, read durably: an unparsable file renamed aside and
/// named (B79) — the preservation promised when no cache moves at all.
fn preserve_all_folders(
    store: &TargetStorePaths,
    held: &StoreLock,
    targets: &[String],
    done: &mut LockedOff,
) -> CoreResult<()> {
    let mut folders: Vec<super::reseal::StateFolder> = targets
        .iter()
        .map(|t| super::reseal::StateFolder::target(t))
        .collect();
    folders.extend(state_folders(store)?.into_iter().filter(|f| f.orphan));
    for folder in &folders {
        set_aside_if_corrupt(store, held, folder, done)?;
    }
    Ok(())
}

/// Step 3's folders no target uses (B85): each one's caches re-sealed to the shared key with
/// the vault's keys, its `state.json` durable before the next (B78) — one that stopped
/// parsing renamed aside, never deleted, and named (B79) — and the folder named in the
/// outcome.
fn reseal_orphans(
    store: &TargetStorePaths,
    held: &StoreLock,
    vault_key: &CacheKey,
    retiring: Option<&Identity>,
    shared: &CacheKey,
    phase: SecretsMode,
    done: &mut LockedOff,
) -> CoreResult<()> {
    for folder in state_folders(store)? {
        if !folder.orphan {
            continue;
        }
        let paths = StatePaths::for_active_target(store, &folder.name);
        let wrote = State::update_durable::<CoreError>(&paths, held, |state| {
            reseal_caches(
                store,
                &folder.name,
                true,
                vault_key,
                retiring,
                shared,
                phase,
                state,
                done,
            )
        })?;
        if let DurableWrite::SetAside(to) = wrote {
            done.set_aside.push(set_aside_line(&SetAside {
                folder: folder.clone(),
                to,
            }));
        }
        done.orphans
            .push(orphan_line(&store.state_dir(&folder.name)));
    }
    Ok(())
}

/// Steps 3 and 4 with the vault open: each target's token restored in clear — one a clear
/// file already holds is kept and named (critic G2's mirror) — and each cache re-sealed to
/// the shared key, the folders no target uses with the rest (B85); with `retiring`, the
/// store key an interrupted key change still retires opens what the new one does not.
/// Every state write is durable (B78), and a file that stopped parsing — one the plan named,
/// or one that stopped since — is set aside losslessly and named (B79), whether or not a
/// cache moves. Then the read-back (rule 4): every token written, no marker of this store,
/// and the shared key on disk the one the caches were sealed to.
#[allow(clippy::too_many_arguments)]
fn write_files_and_check(
    ctx: &Context,
    reporter: &dyn Reporter,
    store: &TargetStorePaths,
    held: &StoreLock,
    dest: &PathBuf,
    targets: &[String],
    id: &StoreId,
    vault: &UnlockedVault,
    vault_key: &CacheKey,
    retiring: Option<&Identity>,
    shared: Option<&CacheKey>,
    phase: SecretsMode,
    done: &mut LockedOff,
) -> CoreResult<()> {
    stage(reporter, 2, "Writing the secrets to files");
    let mut written: Vec<(String, SecretString)> = Vec::new();
    for (n, target) in targets.iter().enumerate() {
        let vaulted = vault.payload().hetzner_token(target);
        let restore = match transfer::credentials(store, target)? {
            Credentials::Marker(m) => &m == id,
            Credentials::Absent => true,
            Credentials::Clear(clear) => {
                if vaulted
                    .as_ref()
                    .is_some_and(|t| t.expose() != clear.expose())
                {
                    done.tokens_kept.push(target.clone());
                }
                false
            }
        };
        if let (true, Some(token)) = (restore, vaulted) {
            transfer::write_clear_token(store, target, &token)?;
            done.tokens_restored.push(target.clone());
            written.push((target.clone(), token));
        }
        if let Some(shared) = &shared {
            reseal(
                store, held, target, false, vault_key, retiring, shared, phase, done,
            )?;
        }
        faults::hit(ctx, FaultPoint::AfterFilesTarget(n))?;
    }
    #[cfg(test)]
    AFTER_FILES_WRITE.with(|hook| {
        if let Some(spoil) = hook.borrow().as_ref() {
            spoil(store);
        }
    });
    // The folders no target uses go with the rest (B85): their caches re-sealed with the
    // vault's keys, each write durable, an unparsable file set aside and named. Where no
    // cache moves at all, every folder — a target's and an orphan's alike — is still read
    // durably, so one that stopped parsing is preserved and named, never left to strand the
    // run or to outlive its vault unreadable.
    match &shared {
        Some(shared) => {
            reseal_orphans(store, held, vault_key, retiring, shared, phase, done)?;
        }
        None => preserve_all_folders(store, held, targets, done)?,
    }
    // Step 4: read back.
    stage(reporter, 3, "Checking the files");
    for (target, token) in &written {
        match transfer::credentials(store, target)? {
            Credentials::Clear(back) if back.expose() == token.expose() => {}
            _ => {
                return Err(files_not_kept(
                    store,
                    &format!("the credentials file of `{target}`"),
                ))
            }
        }
    }
    if let Some(target) = marked(store, targets, id)? {
        return Err(files_not_kept(
            store,
            &format!("the credentials file of `{target}`"),
        ));
    }
    if let Some(shared) = &shared {
        let reloaded = transfer::shared_identities(std::slice::from_ref(dest))?;
        if reloaded.first().map(|k| k.to_public().to_string())
            != Some(shared.recipient()?.to_string())
        {
            return Err(files_not_kept(store, &dest.display().to_string()));
        }
    }
    faults::hit(ctx, FaultPoint::AfterFilesVerified)?;
    Ok(())
}

/// Steps 5 and 6: the vault goes — every file that replaces it was read back — and
/// `store.yaml` says files.
fn remove_vault_and_write_files(
    ctx: &Context,
    store: &TargetStorePaths,
    root: &Path,
    held: &StoreLock,
    reporter: &dyn Reporter,
    id: &StoreId,
    done: &mut LockedOff,
) -> CoreResult<()> {
    stage(reporter, 4, "Removing the vault");
    std::fs::remove_file(vault_path(root)).map_err(|e| CoreError::Cli(CliError::Io(e)))?;
    sync_root(store)?;
    faults::hit(ctx, FaultPoint::AfterVaultDeleted)?;
    write_files(store, held)?;
    faults::hit(ctx, FaultPoint::AfterFiles)?;
    done.store_id = Some(id.to_string());
    Ok(())
}

/// Steps 1–6 over an interrupted key change (d4b-c2b Task 4, module docs): the lock is taken
/// without waiting — a holder is a key change running right now, answered `key_change_running`
/// and never waited out (B84 c) — the store file and the vault are re-read under it, and the
/// opened payload decides which generation is on disk. The keys of the Windows Hello slots
/// the change dropped go to the client by id while `store.yaml` still lists them (B84 a),
/// before the unlocking marker clears the list; from there the run is D.4a's own, with both
/// store keys the vault holds opening the caches (d4b-c2b).
#[allow(clippy::too_many_arguments)]
fn unlock_rotating(
    ctx: &Context,
    payload: &LockOffPayload,
    id: &StoreId,
    to: VaultId,
    opened: OpenedVault,
    reporter: &dyn Reporter,
    cancel: &CancellationToken,
    mut done: LockedOff,
) -> CoreResult<Outcome<LockedOff>> {
    let store = ctx.store();
    let root = ctx.config_root();
    stage(reporter, 1, "Opening the vault");
    // B84 c, as the finish's execute: one attempt at the lock, never a wait — on a store
    // that reads `rotating` a holder is a key change running right now. A filesystem that
    // gives no locks is its own refusal, never a running key change.
    let held =
        match cli_core::StoreLock::try_exclusive_for(&store, std::time::Duration::ZERO, |_| {}) {
            Ok(Some(held)) if held.is_held() => held,
            Ok(Some(_)) => {
                return Err(CoreError::Cli(CliError::VaultNeedsWriteLock {
                    store: root.to_path_buf(),
                }))
            }
            Ok(None) => {
                return Err(CoreError::Cli(CliError::KeyChangeRunning {
                    store: store.root().to_path_buf(),
                }))
            }
            Err(e) => return Err(CoreError::Cli(e)),
        };
    // Under the lock, the file decides — never what the plan read (B19): another run may
    // have finished the change or moved the store meanwhile, and is never overwritten.
    let file = match read_store_file(root)? {
        Some(f) if f.secrets == SecretsMode::Rotating && f.id.as_ref() == Some(id) => f,
        Some(f) => return Err(store_changed(root, SecretsMode::Rotating, f.secrets)),
        None => {
            return Err(store_changed(
                root,
                SecretsMode::Rotating,
                SecretsMode::Files,
            ))
        }
    };
    match &file.rotation {
        Some(rotation) if rotation.to == to => {}
        _ => {
            return Err(CoreError::Cli(CliError::Other(
                "store.yaml no longer names the key change this `lock off` planned; nothing \
                 was written"
                    .to_string(),
            )))
        }
    }
    // The vault on disk, opened with the opener's data key: a parse failure is the vault's
    // own refusal; a vault that will not open with the opener's key was replaced since —
    // `store_changed`, nothing written.
    let disk = read_vault(&store, id)?;
    let parsed = VaultFile::parse(&disk).map_err(|e| vault_err(root, e))?;
    let vault = parsed
        .open_with_key(&opened.key, opened.vault_id)
        .map_err(|_| store_changed(root, SecretsMode::Rotating, file.secrets))?;
    let targets = cli_core::list_target_names(&store)?;
    // Before any write: every marker of this store has its token in the vault (T43).
    for target in &targets {
        if let Credentials::Marker(m) = transfer::credentials(&store, target)? {
            if &m == id && vault.payload().hetzner_token(target).is_none() {
                return Err(CoreError::Cli(CliError::TokenMissingFromVault {
                    target: target.clone(),
                    store: root.to_path_buf(),
                }));
            }
        }
    }
    // B84 a, B25: the keys of the Windows Hello slots the change dropped go to the client by
    // their ids alone (the rotated vault replaced the slot records), while `store.yaml` still
    // lists them — before the unlocking marker clears the list — and only ids the
    // authenticated vault no longer holds: a listed id the vault still has is a live way in,
    // never deleted here, and D.4a's own hand-over says goodbye to it later.
    let dropped = file
        .rotation
        .as_ref()
        .map(|rotation| rotation.hello_drop.as_slice())
        .unwrap_or_default();
    done.hello_keys = hello_dropped_gone(ctx, id, dropped, vault.header());
    // Step 1: unlocking — D.4a's own marker; the key change's fields go with it (B63: only
    // `rotating` carries them), the by-id hand-over above having said its goodbye.
    let unlocking = StoreFile {
        secrets: SecretsMode::Unlocking,
        rotation: None,
        ..file.clone()
    };
    write_store_file(root, &unlocking, &held)?;
    sync_root(&store)?;
    faults::hit(ctx, FaultPoint::AfterStoreFileUnlocking)?;
    // Step 2: the shared key, decided again under the held lock (D.4a f Task 3) from every
    // folder the run reads — a target's, and an orphan folder's alike (B85), read the way
    // the run reads state (B79: an unparsable file holds none that can move; its set-aside
    // preserves the bytes and is named).
    let shared = if key_needed(&store, &targets)? {
        let (identity, created) = transfer::shared_identity_at(&payload.dest)?;
        done.age_key = Some(payload.dest.display().to_string());
        done.age_key_created = created;
        Some(transfer::shared_key(identity, payload.dest.clone()))
    } else {
        None
    };
    faults::hit(ctx, FaultPoint::AfterSharedKey)?;
    if cancel.is_cancelled() {
        // Cancel before any secret moved: `store.yaml` back to `rotating` as it was — the
        // key change stays as finishable as it was, and `lock off` plans again.
        write_store_file(root, &file, &held)?;
        sync_root(&store)?;
        let left = if done.age_key_created {
            vec![payload.dest.display().to_string()]
        } else {
            Vec::new()
        };
        return Ok(Outcome::Cancelled {
            cleaned: vec![root.join(STORE_FILE).display().to_string()],
            left,
        });
    }
    // Steps 3 and 4: every state write durable (B78), a file that stopped parsing set aside
    // losslessly and named (B79), the folders no target uses re-sealed with the rest (B85),
    // and both store keys the opened vault holds opening what they sealed (d4b-c2b).
    let vault_key = transfer::store_key(
        root,
        KeySession::new(opened.key.clone(), opened.vault_id, root.to_path_buf()),
        disk,
    );
    let retiring = vault
        .payload()
        .retiring_identity()
        .map_err(|e| vault_err(root, e))?;
    write_files_and_check(
        ctx,
        reporter,
        &store,
        &held,
        &payload.dest,
        &targets,
        id,
        &vault,
        &vault_key,
        retiring.as_ref(),
        shared.as_ref(),
        SecretsMode::Rotating,
        &mut done,
    )?;
    // The vault's own Windows Hello slots: D.4a's hand-over, before the vault goes (B25).
    done.hello_keys
        .extend(hello_keys_gone(ctx, id, vault.header()));
    remove_vault_and_write_files(ctx, &store, root, &held, reporter, id, &mut done)?;
    Ok(Outcome::Completed { result: done })
}

/// B84 a, B25: this computer's key of each Windows Hello slot the interrupted change
/// dropped, handed to the client by its id alone (WI-1008's interface — the rotated vault
/// replaced the slot records) while `store.yaml` still lists the id. A listed id the
/// authenticated vault still holds is a live way in and is never deleted here; a client
/// without the native operation keeps the key, and the outcome says so.
fn hello_dropped_gone(
    ctx: &Context,
    id: &StoreId,
    dropped: &[SlotId],
    now: &VaultHeader,
) -> Vec<HelloKeyGone> {
    dropped
        .iter()
        .filter(|dropped| now.slots.iter().all(|slot| slot.id != **dropped))
        .map(|dropped| HelloKeyGone {
            slot: dropped.to_string(),
            label: "Windows Hello".into(),
            deleted: HelloKeys::delete_by_id(&**ctx.hello_keys(), id, dropped),
        })
        .collect()
}
