// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The one door to a target store's secrets (ADR 0068 §5; D.4a overview §3.4).
//!
//! Every Hetzner token and every cached secret a core operation or a CLI arm reaches goes
//! through a [`SecretStore`], which [`Context::secrets`](crate::Context::secrets) builds per
//! call and which touches nothing until one of its methods runs.
//!
//! Each method first reads `<root>/store.yaml` ([`store_file`]), so a `lock on` in another
//! terminal is seen by the next call (D.4a T12, T31). A store without one keeps its secrets in
//! files: each target's `targets/<t>/credentials.yaml`, and the one shared age key
//! (`APPRAFTER_AGE_KEY`, else `<home>/.config/apprafter/age.key`) the caches in `state.json` are
//! encrypted to. A `locked` store keeps them in its vault (`crate::vault`): each
//! `credentials.yaml` that held a token is a [`marker`], read without opening anything; the
//! tokens and the store's own age identity open through the [`VaultAccess`] the client gave its
//! `Context` — a held key, a prompt, a terminal's window, or `store_locked` — and every vault
//! write runs under the store's held write lock, after re-reading the lock state its
//! [`WriteKey`] was prepared for (T28, T41). A `locking` or `unlocking` store refuses every
//! secret (`lock_incomplete`).
//!
//! Rules: no core code outside this module reads or writes a credentials file, reads the age
//! key, or opens or seals a cache, and nothing here seals a cache to a recipient that did not
//! come from a [`CacheKey`] (`tests/guards.rs`, D.4a T16); a read never creates the age key
//! (GOTCHA-120); a failure to decrypt is an error naming the key, never "none cached"; a locked
//! store takes no token from a clear file or another store's marker (T42, T34), and its caches
//! open only with its own identity (T26, T38); and no secret is handed out, or settled for a
//! write, from a store a folder of which another account owns or can write (WI-475,
//! `cli_core::store_privacy`).

use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

#[allow(deprecated)]
use cli_core::secrets::{encrypt_for_recipient, CacheKeyKind, CachedSecret, Identity, Recipient};
use cli_core::{CliError, LockPhase, LockedWhy, SecretsModeKind, StoreLock, TargetStorePaths};
use cli_state::{HetznerCloudState, SealedTo, State, StatePaths, Write};
use serde::Serialize;
use zeroize::Zeroizing;

use crate::context::SecretString;
use crate::vault::{VaultFile, VaultId};

mod access;
mod cache;
mod files;
#[cfg(test)]
mod lazy_tests;
mod locked;
#[cfg(test)]
mod locked_tests;
pub mod marker;
pub mod store_file;
#[cfg(any(test, feature = "test-support"))]
pub mod testing;
#[cfg(test)]
mod tests;
pub(crate) mod transfer;

#[cfg(any(test, feature = "test-support"))]
pub use access::FixedVaultAccess;
pub use access::{
    DiagnosticAccess, KeySession, NoVaultAccess, VaultAccess, VaultRequest, VaultSession,
};
pub use files::{lost_vaults, Held, Holding};
pub use store_file::Rotation;
pub use store_file::{
    read_store_file, write_store_file, LockSlotKind, SlotInfo, StoreFile, StoreId, STORE_FILE,
    STORE_FILE_FORMAT,
};

/// A vault's id from its first bytes, for a holder's watch and the desktop's re-read (D.4b B8).
pub use locked::vault_id_on_disk;
/// Tests: the next fsync of the store root fails (B51: every write's last step before its
/// outcome; the lock's slot flows test it too).
#[cfg(all(test, unix))]
pub(crate) use locked::ROOT_SYNC_FAILS;
/// The vault boundary the lock flows share with the store (D.4a d).
pub(crate) use locked::{
    not_kept, read_vault, sync_root, vault_error, vault_path, vault_write_error,
};
pub(crate) use store_file::vault_exists as vault_on_disk;

/// Where a store's secrets are; read from `<root>/store.yaml` on every call, never cached. No
/// `store.yaml` is `Files` (D.4a T31).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum SecretsMode {
    /// Each target's `credentials.yaml` and the shared age key.
    Files,
    /// An earlier `lock on` did not finish: every secret read refuses.
    Locking,
    /// In the store's vault, opened by a slot's secret.
    Locked,
    /// An earlier `lock off` did not finish: every secret read refuses.
    Unlocking,
    /// An earlier key change (`lock rekey`, `lock recovery`) did not finish (D.4b B63):
    /// every secret read refuses until it is finished, or `lock off` returns the secrets to
    /// files.
    Rotating,
}

impl SecretsMode {
    /// Its name in `store.yaml` and on the wire.
    pub fn as_str(self) -> &'static str {
        match self {
            SecretsMode::Files => "files",
            SecretsMode::Locking => "locking",
            SecretsMode::Locked => "locked",
            SecretsMode::Unlocking => "unlocking",
            SecretsMode::Rotating => "rotating",
        }
    }

    /// `text` as `store.yaml` spells it; `None` for anything else.
    pub fn parse(text: &str) -> Option<SecretsMode> {
        match text {
            "files" => Some(SecretsMode::Files),
            "locking" => Some(SecretsMode::Locking),
            "locked" => Some(SecretsMode::Locked),
            "unlocking" => Some(SecretsMode::Unlocking),
            "rotating" => Some(SecretsMode::Rotating),
            _ => None,
        }
    }
}

impl From<SecretsMode> for SecretsModeKind {
    fn from(mode: SecretsMode) -> Self {
        match mode {
            SecretsMode::Files => SecretsModeKind::Files,
            SecretsMode::Locking => SecretsModeKind::Locking,
            SecretsMode::Locked => SecretsModeKind::Locked,
            SecretsMode::Unlocking => SecretsModeKind::Unlocking,
            SecretsMode::Rotating => SecretsModeKind::Rotating,
        }
    }
}

/// What a target's token record says, read without handing out the token or opening a vault.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StoredToken {
    /// No token: no credentials file, or one without `hetzner_token`.
    None,
    /// A token in the target's `credentials.yaml`, `chars` bytes long (tokens are ASCII).
    InFile { chars: u32 },
    /// A locked store's marker for its own vault.
    InVault,
    /// A token in clear in a locked store's `credentials.yaml`: never used (T42).
    OutsideVault,
    /// A marker for another store's vault: the target's directory came from it (T34).
    InAnotherVault { id: StoreId },
}

/// What a diagnostic gets for a target's token without asking for it (D.4a T66).
#[derive(Debug)]
pub enum OpenToken {
    /// The token, or `None` when none is stored.
    Token(Option<SecretString>),
    /// The store is locked, and nothing open here holds its key.
    Locked,
}

/// The key a target's cached secrets are read with, and new ones sealed to (D.4a T26): the
/// shared age identity and its file, or a locked store's session over the vault bytes read,
/// whose identity never leaves it. Its `Debug` shows neither.
pub struct CacheKey(KeyOf);

enum KeyOf {
    SharedFile {
        identity: Identity,
        path: PathBuf,
    },
    StoreVault {
        session: Arc<dyn VaultSession>,
        vault: Arc<[u8]>,
        path: PathBuf,
    },
}

impl CacheKey {
    /// The recipient a new cache under this key is encrypted to — the only kind of recipient a
    /// cache may be sealed to (`tests/guards.rs`).
    #[allow(deprecated)]
    pub fn recipient(&self) -> cli_core::Result<Recipient> {
        match &self.0 {
            KeyOf::SharedFile { identity, .. } => Ok(identity.to_public()),
            KeyOf::StoreVault { session, vault, .. } => session.recipient(vault),
        }
    }

    /// Which key it is, for display (doctor, IPC).
    pub fn kind(&self) -> CacheKeyView {
        match &self.0 {
            KeyOf::SharedFile { .. } => CacheKeyView::SharedFile,
            KeyOf::StoreVault { .. } => CacheKeyView::StoreVault,
        }
    }

    /// The id of the vault whose bytes this key holds (WI-1003): its header, from the very
    /// bytes read for the key — the vault this key's identity is in. The bounded read of a
    /// vault id that [`vault_id_on_disk`] does is a watch's; a settle parses what it already
    /// holds. `None` for the shared age key, which is no vault's.
    fn vault_id(&self) -> cli_core::Result<Option<VaultId>> {
        match &self.0 {
            KeyOf::SharedFile { .. } => Ok(None),
            KeyOf::StoreVault { vault, path, .. } => {
                let root = path.parent().unwrap_or(path.as_path());
                let parsed = VaultFile::parse(vault).map_err(|e| vault_error(root, e))?;
                Ok(Some(parsed.header().vault_id))
            }
        }
    }

    /// What a cache sealed to this key records (F13, D.4b B86): the target store vault this
    /// key's identity is in — the store's id and the vault's, from that vault's header — and
    /// nothing for the shared age key. A vault id names one store key (both change together,
    /// at `lock on` and at every key change), so the record tells a store key a key change
    /// retired from a damaged cache, and can never name a vault the key is not in.
    pub(crate) fn record(&self) -> cli_core::Result<Option<SealedTo>> {
        match &self.0 {
            KeyOf::SharedFile { .. } => Ok(None),
            KeyOf::StoreVault { vault, path, .. } => {
                let root = path.parent().unwrap_or(path.as_path());
                let parsed = VaultFile::parse(vault).map_err(|e| vault_error(root, e))?;
                let header = parsed.header();
                Ok(Some(SealedTo::StoreVault {
                    store_id: header.store_id.clone(),
                    vault_id: Some(header.vault_id.to_string()),
                }))
            }
        }
    }
}

impl fmt::Debug for CacheKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.0 {
            KeyOf::SharedFile { path, .. } => f
                .debug_struct("CacheKey")
                .field("path", path)
                .field("identity", &"<redacted>")
                .finish(),
            KeyOf::StoreVault { path, vault, .. } => f
                .debug_struct("CacheKey")
                .field("path", path)
                .field("vault_bytes", &vault.len())
                .field("identity", &"<in the vault>")
                .finish(),
        }
    }
}

/// Which key a cache opens with, as IPC shows it: the twin of cli-core's `CacheKeyKind`
/// (D.4a §3.4, §3.12), one to one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum CacheKeyView {
    SharedFile,
    StoreVault,
}

impl From<CacheKeyKind> for CacheKeyView {
    fn from(kind: CacheKeyKind) -> Self {
        match kind {
            CacheKeyKind::SharedFile => CacheKeyView::SharedFile,
            CacheKeyKind::StoreVault => CacheKeyView::StoreVault,
        }
    }
}

/// The key a new cached secret of a target is written under.
#[derive(Debug)]
pub enum NewCacheKey {
    /// The key there is.
    Ready(CacheKey),
    /// No key, and nothing is cached anywhere: a first use. The key at `path` is created only
    /// once there is something to cache, by [`SecretStore::new_cache`] when its caller allows
    /// it; a read never creates one.
    FirstUse { path: PathBuf },
}

/// What a token write needs, from [`SecretStore::prepare_write`], called BEFORE the store lock
/// is taken: a slow step (a prompt) never runs under the lock. It records the lock state it was
/// prepared for — on a locked store the store id and the key — and a write re-reads
/// `store.yaml` under the lock and refuses another (`store_changed`, D.4a T41, critic G3).
#[derive(Debug)]
pub struct WriteKey(WriteFor);

#[derive(Debug)]
enum WriteFor {
    Files,
    Locked { id: StoreId, key: KeySession },
}

impl WriteFor {
    fn kind(&self) -> SecretsModeKind {
        match self {
            WriteFor::Files => SecretsModeKind::Files,
            WriteFor::Locked { .. } => SecretsModeKind::Locked,
        }
    }
}

/// A cache write's key, settled by [`SecretStore::new_cache`] BEFORE the store lock is taken
/// (a prompt for a locked store's key never runs under the lock), with the lock state it was
/// settled for: [`SecretStore::write_cache`] refuses another (`store_changed`). On a locked
/// store the settle names the store id and the vault id of the key itself (WI-1003), and the
/// write refuses a vault replaced under the same store id — a key change between the settle
/// and the write.
pub struct NewCache {
    target: String,
    secret: CachedSecret,
    key: CacheKey,
    settled: Settled,
    created_key: bool,
    /// T39: the target's other cached secret as `new_cache` found it, when the store's key
    /// could not open it — dropped by the write if the slot still holds this very ciphertext.
    drop_other: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Settled {
    Files,
    /// The store's id and the vault id of the key settled (WI-1003): a store keeps its id
    /// when a key change replaces its vault (B63), so the id alone binds nothing.
    Locked {
        id: StoreId,
        vault: VaultId,
    },
}

impl Settled {
    fn kind(&self) -> SecretsModeKind {
        match self {
            Settled::Files => SecretsModeKind::Files,
            Settled::Locked { .. } => SecretsModeKind::Locked,
        }
    }
}

impl fmt::Debug for NewCache {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NewCache")
            .field("target", &self.target)
            .field("secret", &self.secret)
            .field("key", &self.key)
            .field("settled", &self.settled)
            .field("drop_other", &self.drop_other.is_some())
            .finish()
    }
}

/// What [`SecretStore::write_cache`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CacheWritten {
    /// The write created the shared age key (a first use, or an agreed replacement).
    pub created_key: bool,
}

/// `store.yaml` as one call read it.
enum StoreState {
    Files,
    Locked { file: StoreFile, id: StoreId },
    Incomplete(LockPhase),
}

impl StoreState {
    fn kind(&self) -> SecretsModeKind {
        match self {
            StoreState::Files => SecretsModeKind::Files,
            StoreState::Locked { .. } => SecretsModeKind::Locked,
            StoreState::Incomplete(LockPhase::Locking) => SecretsModeKind::Locking,
            StoreState::Incomplete(LockPhase::Unlocking) => SecretsModeKind::Unlocking,
            StoreState::Incomplete(LockPhase::Rotating) => SecretsModeKind::Rotating,
        }
    }
}

/// The vault bytes one call read, and the session that opens items of exactly those bytes (R3).
type Opened = (Arc<[u8]>, Arc<dyn VaultSession>);

/// `store_locked` for the store at `root`: nothing in this process can open its vault.
pub(crate) fn store_locked(root: &Path) -> CliError {
    CliError::StoreLocked {
        store: root.to_path_buf(),
        reason: LockedWhy::NoTerminal,
        stopped_before: None,
    }
}

/// The one door to a target store's secrets. Cheap to build and to clone; it touches nothing
/// until a method runs, and every method reads the files again (nothing is cached).
#[derive(Debug, Clone)]
pub struct SecretStore {
    store: TargetStorePaths,
    age_key_path: PathBuf,
    /// `APPRAFTER_AGE_KEY` is set (the CLI): refused on a locked store (T35).
    age_key_overridden: bool,
    access: Arc<dyn VaultAccess>,
}

impl SecretStore {
    pub(crate) fn new(
        store: TargetStorePaths,
        age_key_path: PathBuf,
        access: Arc<dyn VaultAccess>,
        age_key_overridden: bool,
    ) -> Self {
        SecretStore {
            store,
            age_key_path,
            age_key_overridden,
            access,
        }
    }

    /// D.4a T35: `APPRAFTER_AGE_KEY` on a locked store, refused before anything is asked.
    fn age_key_refused(&self) -> CliError {
        CliError::OverrideOnLockedStore {
            var: cli_core::secrets::AGE_KEY_ENV,
            store: self.store.root().to_path_buf(),
        }
    }

    /// WI-475: before a secret of the store is handed out, or one is settled for a write, every
    /// folder of the store must be this account's alone (`cli_core::store_privacy`): an account
    /// that owns one, or may write to it, could have put its own token, kubeconfig or vault
    /// there for this one to use. Changes are refused the same way under the store lock
    /// (`StoreLock`).
    fn ensure_private(&self) -> cli_core::Result<()> {
        cli_core::store_privacy::ensure_private(&self.store)
    }

    /// `store.yaml`, read now.
    fn state(&self) -> cli_core::Result<StoreState> {
        let Some(file) = read_store_file(self.store.root())? else {
            return Ok(StoreState::Files);
        };
        Ok(match file.secrets {
            SecretsMode::Files => StoreState::Files,
            SecretsMode::Locking => StoreState::Incomplete(LockPhase::Locking),
            SecretsMode::Unlocking => StoreState::Incomplete(LockPhase::Unlocking),
            SecretsMode::Rotating => StoreState::Incomplete(LockPhase::Rotating),
            SecretsMode::Locked => match file.id.clone() {
                Some(id) => StoreState::Locked { file, id },
                // `read_store_file` refuses this; the same refusal, should it ever not.
                None => {
                    return Err(CliError::StoreFileUnreadable {
                        path: self.store.root().join(STORE_FILE),
                        detail: "it says the secrets are locked, and names no id".into(),
                    })
                }
            },
        })
    }

    /// What a client is asked to open.
    fn request<'a>(&'a self, file: &'a StoreFile, id: &'a StoreId) -> VaultRequest<'a> {
        VaultRequest {
            store_root: self.store.root(),
            store_id: id,
            slots: &file.slots,
        }
    }

    /// The vault as it is now, and a session to open it with: the vault is read and checked
    /// first, so a broken or foreign one is said so before anyone is asked for a key.
    fn session(&self, file: &StoreFile, id: &StoreId) -> cli_core::Result<Opened> {
        let vault = locked::read_vault(&self.store, id)?;
        let session = self.access.session(&self.request(file, id))?;
        Ok((vault, session))
    }

    fn incomplete(&self, phase: LockPhase) -> CliError {
        // B84 c (WI-1005): a `rotating` store whose write lock another process holds is a
        // key change running — retry when it ends, no recovery advice; with the lock free
        // it is the interrupted one. The probe's own refusals — a store another account
        // can change, or a sentinel that cannot be asked — pass through as themselves,
        // never as either diagnosis. Every other phase keeps the interrupted refusal.
        if phase == LockPhase::Rotating {
            return crate::lock::slots::key_change_refusal(&self.store);
        }
        CliError::LockIncomplete {
            store: self.store.root().to_path_buf(),
            phase,
        }
    }

    /// Where this store's secrets are, read from `store.yaml` now.
    pub fn mode(&self) -> cli_core::Result<SecretsMode> {
        Ok(match self.state()? {
            StoreState::Files => SecretsMode::Files,
            StoreState::Locked { .. } => SecretsMode::Locked,
            StoreState::Incomplete(LockPhase::Locking) => SecretsMode::Locking,
            StoreState::Incomplete(LockPhase::Unlocking) => SecretsMode::Unlocking,
            StoreState::Incomplete(LockPhase::Rotating) => SecretsMode::Rotating,
        })
    }

    /// `store.yaml`, read and checked; `None` for a store in files.
    pub fn store_file(&self) -> cli_core::Result<Option<StoreFile>> {
        read_store_file(self.store.root())
    }

    /// The file that records `target`'s token, for display and file checks (`target show`,
    /// doctor's credentials row). Nothing is read through this path.
    pub fn credentials_file(&self, target: &str) -> PathBuf {
        self.store.target_credentials_file(target)
    }

    /// What is stored for `target`, without the token and without the vault: in files, the
    /// record and its length; on a locked store, what its marker says (T7: no vault is opened).
    /// A record that cannot be read is that file's error (`InvalidTargetConfig`, which never
    /// quotes it, or `TargetFileIo`).
    pub fn token_presence(&self, target: &str) -> cli_core::Result<StoredToken> {
        match self.state()? {
            StoreState::Files => files::token_presence(&self.store, target),
            StoreState::Locked { id, .. } => Ok(match locked::placed(&self.store, &id, target)? {
                locked::Placed::Absent => StoredToken::None,
                locked::Placed::Own => StoredToken::InVault,
                locked::Placed::Clear => StoredToken::OutsideVault,
                locked::Placed::Other(id) => StoredToken::InAnotherVault { id },
            }),
            StoreState::Incomplete(phase) => Err(self.incomplete(phase)),
        }
    }

    /// The token stored for `target` — never an override: whether `HCLOUD_TOKEN` outranks it
    /// is the caller's rule (`target::hetzner_token`, R4). `None`: no token stored. On a locked
    /// store, through a session (which may prompt, in the CLI); never a clear token (T42) nor
    /// another store's; a marker with no vault entry is `token_missing_from_vault` (T43).
    pub fn stored_token(&self, target: &str) -> cli_core::Result<Option<SecretString>> {
        self.ensure_private()?;
        match self.state()? {
            StoreState::Files => files::stored_token(&self.store, target),
            StoreState::Locked { file, id } => match locked::placed(&self.store, &id, target)? {
                locked::Placed::Absent => Ok(None),
                locked::Placed::Own => {
                    let (vault, session) = self.session(&file, &id)?;
                    match session.hetzner_token(&vault, target)? {
                        Some(token) => Ok(Some(token)),
                        None => Err(CliError::TokenMissingFromVault {
                            target: target.to_string(),
                            store: self.store.root().to_path_buf(),
                        }),
                    }
                }
                locked::Placed::Clear => Err(CliError::TokenOutsideVault {
                    target: target.to_string(),
                    path: self.credentials_file(target),
                }),
                locked::Placed::Other(id) => Err(CliError::TokenInAnotherVault {
                    target: target.to_string(),
                    id: id.to_string(),
                }),
            },
            StoreState::Incomplete(phase) => Err(self.incomplete(phase)),
        }
    }

    /// `target`'s stored token if it can be had without asking (D.4a T66): in files as
    /// [`SecretStore::stored_token`] reads it; on a locked store the vault is read first (as
    /// `stored_token` and `session()` do, T-lazy-2), then the token only through a session
    /// already open — a terminal's window, a key this process holds — else
    /// [`OpenToken::Locked`]; a session that falls closed under it (`store_locked`: the window
    /// ended, refused or fell silent between its probe and the item) is `Locked` too. The same
    /// refusals as `stored_token` for a clear token, another store's marker and an unfinished
    /// lock. Never a prompt.
    pub fn open_token(&self, target: &str) -> cli_core::Result<OpenToken> {
        self.ensure_private()?;
        match self.state()? {
            StoreState::Files => files::stored_token(&self.store, target).map(OpenToken::Token),
            StoreState::Locked { file, id } => match locked::placed(&self.store, &id, target)? {
                locked::Placed::Absent => Ok(OpenToken::Token(None)),
                locked::Placed::Own => {
                    let vault = locked::read_vault(&self.store, &id)?;
                    let Some(session) = self.access.open_session(&self.request(&file, &id))? else {
                        return Ok(OpenToken::Locked);
                    };
                    match session.hetzner_token(&vault, target) {
                        Ok(Some(token)) => Ok(OpenToken::Token(Some(token))),
                        Ok(None) => Err(CliError::TokenMissingFromVault {
                            target: target.to_string(),
                            store: self.store.root().to_path_buf(),
                        }),
                        Err(CliError::StoreLocked { .. }) => Ok(OpenToken::Locked),
                        Err(e) => Err(e),
                    }
                }
                locked::Placed::Clear => Err(CliError::TokenOutsideVault {
                    target: target.to_string(),
                    path: self.credentials_file(target),
                }),
                locked::Placed::Other(id) => Err(CliError::TokenInAnotherVault {
                    target: target.to_string(),
                    id: id.to_string(),
                }),
            },
            StoreState::Incomplete(phase) => Err(self.incomplete(phase)),
        }
    }

    /// What a token write needs. Call it BEFORE taking the store lock: on a locked store it
    /// asks the client for the key (which may prompt), after checking that the vault reads.
    pub fn prepare_write(&self) -> cli_core::Result<WriteKey> {
        self.ensure_private()?;
        match self.state()? {
            StoreState::Files => Ok(WriteKey(WriteFor::Files)),
            StoreState::Locked { file, id } => {
                locked::read_vault(&self.store, &id)?;
                let key = self.access.write_key(&self.request(&file, &id))?;
                Ok(WriteKey(WriteFor::Locked { id, key }))
            }
            StoreState::Incomplete(phase) => Err(self.incomplete(phase)),
        }
    }

    /// Store `token` for `target` under the store lock `held`. In files: `credentials.yaml`,
    /// mode 0600, written atomically, the bytes `cli_core::save_target` wrote; on a locked
    /// store: the vault (`held` must hold the lock), then the marker. `config.yaml` is the
    /// caller's to write.
    pub fn put_token(
        &self,
        key: &WriteKey,
        held: &StoreLock,
        target: &str,
        token: &SecretString,
    ) -> cli_core::Result<()> {
        self.recheck(key, held)?;
        match &key.0 {
            WriteFor::Files => files::put_token(&self.store, target, token),
            WriteFor::Locked { id, key } => {
                let writer = self.access.writer();
                locked::put_token(&self.store, id, key, held, &writer, target, token)
            }
        }
    }

    /// Remove `target`'s token, after the caller removed the target's directory (T41). In
    /// files it is the target's credentials file, which that removal deleted: `false`, nothing
    /// done. On a locked store every vault entry of the target goes; `false` when there was
    /// none.
    pub fn remove_token(
        &self,
        key: &WriteKey,
        held: &StoreLock,
        target: &str,
    ) -> cli_core::Result<bool> {
        self.recheck(key, held)?;
        match &key.0 {
            WriteFor::Files => Ok(false),
            WriteFor::Locked { id, key } => {
                let writer = self.access.writer();
                locked::remove_token(&self.store, id, key, held, &writer, target)
            }
        }
    }

    /// A rename's first step (T41), before the caller moves the directories
    /// (`cli_core::rename_target`), which it does only after refusing an existing `to` under
    /// the same held lock: on a locked store `from`'s token also under `to`, `from`'s kept, on
    /// disk before the move. In files the token moves with the directory: nothing to do.
    pub fn copy_token(
        &self,
        key: &WriteKey,
        held: &StoreLock,
        from: &str,
        to: &str,
    ) -> cli_core::Result<()> {
        self.recheck(key, held)?;
        match &key.0 {
            WriteFor::Files => Ok(()),
            WriteFor::Locked { id, key } => {
                let writer = self.access.writer();
                locked::copy_token(&self.store, id, key, held, &writer, from, to)
            }
        }
    }

    /// A rename's last step (T41), after the caller moved the directories: on a locked store
    /// `from`'s entries replace `to`'s, so a crash between the steps leaves both names,
    /// harmless; a vault an older AppRafter left with `to`'s entry only (it renamed the
    /// directories alone, T43) is left as it is. In files: nothing to do.
    pub fn rename_token(
        &self,
        key: &WriteKey,
        held: &StoreLock,
        from: &str,
        to: &str,
    ) -> cli_core::Result<()> {
        self.recheck(key, held)?;
        match &key.0 {
            WriteFor::Files => Ok(()),
            WriteFor::Locked { id, key } => {
                let writer = self.access.writer();
                locked::rename_token(&self.store, id, key, held, &writer, from, to)
            }
        }
    }

    /// The store's default unlock window, in its vault (authoritative, T33) and `store.yaml`'s
    /// display copy: a vault write, with the key [`SecretStore::prepare_write`] gave.
    pub fn set_unlock_timeout(
        &self,
        key: &WriteKey,
        held: &StoreLock,
        minutes: u32,
    ) -> cli_core::Result<()> {
        self.recheck(key, held)?;
        match &key.0 {
            WriteFor::Files => Err(CliError::Other(format!(
                "the target store at {} is not locked: `apprafter lock on --timeout <minutes>` \
                 sets its window as it locks it; nothing was written",
                self.store.root().display()
            ))),
            WriteFor::Locked { id, key } => {
                let writer = self.access.writer();
                locked::set_unlock_timeout(&self.store, id, key, held, &writer, minutes)
            }
        }
    }

    /// Before any write: a vault write needs the held write lock (T28), and every write the lock
    /// state its key was prepared for, read again now, under that lock (T41, critic G3).
    fn recheck(&self, key: &WriteKey, held: &StoreLock) -> cli_core::Result<()> {
        if matches!(key.0, WriteFor::Locked { .. }) && !held.is_held() {
            return Err(CliError::VaultNeedsWriteLock {
                store: self.store.root().to_path_buf(),
            });
        }
        let now = self.state()?;
        let same = match (&key.0, &now) {
            (WriteFor::Files, StoreState::Files) => true,
            (WriteFor::Locked { id, .. }, StoreState::Locked { id: now_id, .. }) => id == now_id,
            _ => false,
        };
        if same {
            return Ok(());
        }
        Err(CliError::StoreChanged {
            store: self.store.root().to_path_buf(),
            prepared: key.0.kind(),
            now: now.kind(),
        })
    }

    /// The key `target`'s cached secrets are read with. Never creates one (GOTCHA-120). In
    /// files: the shared key, and no key is `CliError::AgeKeyMissing` naming its path and the
    /// target. On a locked store: its own identity, through a session — never the shared key:
    /// `APPRAFTER_AGE_KEY` set is `override_refused`, before any prompt (T35).
    pub fn cache_key(&self, target: &str) -> cli_core::Result<CacheKey> {
        self.ensure_private()?;
        match self.state()? {
            StoreState::Files => files::cache_key(&self.age_key_path, target)
                .map_err(|e| files::name_lost_vault(&self.store, e)),
            StoreState::Locked { file, id } => {
                if self.age_key_overridden {
                    return Err(self.age_key_refused());
                }
                let (vault, session) = self.session(&file, &id)?;
                Ok(CacheKey(KeyOf::StoreVault {
                    session,
                    vault,
                    path: locked::vault_path(self.store.root()),
                }))
            }
            StoreState::Incomplete(phase) => Err(self.incomplete(phase)),
        }
    }

    /// The key a NEW cached secret of `target` is written under, settled before the secret is
    /// read so that a refusal costs no read. In files: the key there is; else, with nothing
    /// cached anywhere, a first use ([`NewCacheKey::FirstUse`]); else the key everything was
    /// cached under is lost, which is `CliError::AgeKeyMissing` — only `apprafter kubeconfig
    /// --refresh` replaces a lost key, after it asks (WI-457). On a locked store: always the
    /// store's own key (T26) — through [`SecretStore::cache_key`], so `APPRAFTER_AGE_KEY` set is
    /// `override_refused` there too, before any prompt (T35).
    pub fn cache_key_for_new_secret(&self, target: &str) -> cli_core::Result<NewCacheKey> {
        self.ensure_private()?;
        match self.state()? {
            StoreState::Files => {
                files::cache_key_for_new_secret(&self.store, &self.age_key_path, target)
            }
            StoreState::Locked { .. } => self.cache_key(target).map(NewCacheKey::Ready),
            StoreState::Incomplete(phase) => Err(self.incomplete(phase)),
        }
    }

    /// `target`'s cached kubeconfig from its state's `hetzner_cloud`; `Ok(None)` when none is
    /// cached. PRECEDENCE IS LOAD-BEARING: the encrypted slot wins over the legacy plaintext
    /// one, which an older state may still carry beside a fresh encrypted one (preferring it
    /// would hand back a stale kubeconfig). The plaintext one needs no key in files, and is
    /// refused on a locked store (`cache_not_sealed`, T38: an older AppRafter's write, or a
    /// forgery; never sealed later).
    pub fn cached_kubeconfig(
        &self,
        hetzner: &HetznerCloudState,
        target: &str,
    ) -> cli_core::Result<Option<Zeroizing<String>>> {
        self.ensure_private()?;
        match (
            hetzner.kubeconfig_age.as_deref(),
            hetzner.kubeconfig_yaml.as_deref(),
        ) {
            (None, None) => Ok(None),
            (Some(armored), _) => {
                let key = self.cache_key(target)?;
                // B86: a cache sealed to a store key a key change retired says so.
                let record = hetzner.sealed_to(CachedSecret::Kubeconfig);
                self.open_cache(&key, CachedSecret::Kubeconfig, target, armored)
                    .map(Some)
                    .map_err(|e| cache::retired(e, record, &key))
            }
            (None, Some(plain)) => match self.state()? {
                StoreState::Files => Ok(Some(Zeroizing::new(plain.to_string()))),
                StoreState::Locked { .. } => Err(CliError::CacheNotSealed {
                    secret: CachedSecret::Kubeconfig,
                    target: target.to_string(),
                }),
                StoreState::Incomplete(phase) => Err(self.incomplete(phase)),
            },
        }
    }

    /// `target`'s cached Argo CD admin password from its state's `hetzner_cloud`, opened with
    /// its key; `Ok(None)` when none is cached. A key that does not open it is
    /// `cache_undecryptable` naming the secret, the target and the key — in the words of a
    /// store key a key change retired when the state records one (D.4b B86).
    pub fn cached_argocd_password(
        &self,
        hetzner: &HetznerCloudState,
        target: &str,
    ) -> cli_core::Result<Option<Zeroizing<String>>> {
        let Some(armored) = hetzner.argocd_admin_password_age.as_deref() else {
            return Ok(None);
        };
        let key = self.cache_key(target)?;
        // B86: a cache sealed to a store key a key change retired says so.
        let record = hetzner.sealed_to(CachedSecret::ArgocdPassword);
        self.open_cache(&key, CachedSecret::ArgocdPassword, target, armored)
            .map(Some)
            .map_err(|e| cache::retired(e, record, &key))
    }

    /// `armored`, `target`'s cached `secret`, opened with `key`. A key that does not open it
    /// is `CliError::CacheUndecryptable` naming the secret, the target and the key.
    pub fn open_cache(
        &self,
        key: &CacheKey,
        secret: CachedSecret,
        target: &str,
        armored: &str,
    ) -> cli_core::Result<Zeroizing<String>> {
        cache::open(key, secret, target, armored)
    }

    /// The key a new cached `secret` of `target` is sealed to, settled before the store lock
    /// is taken. In files: the shared key at the path now; with none there, `create_key`
    /// creates it — a first use, or a lost key's replacement the caller agreed to — and
    /// otherwise it is `age_key_missing`. On a locked store: the store's own key, its
    /// recipient settled now (through this client's access, which may ask — here, never under
    /// the lock); a shared key is never created for it, and `APPRAFTER_AGE_KEY` is refused
    /// (T35). There the target's other cached secret is opened now too, and remembered for
    /// the write to drop when the store's key cannot open it (T39).
    pub fn new_cache(
        &self,
        target: &str,
        secret: CachedSecret,
        create_key: bool,
    ) -> cli_core::Result<NewCache> {
        self.ensure_private()?;
        let (key, settled, created_key, drop_other) = match self.state()? {
            StoreState::Files => match files::cache_key(&self.age_key_path, target) {
                Ok(key) => (key, Settled::Files, false, None),
                Err(CliError::AgeKeyMissing { .. }) if create_key => {
                    let created = files::create_shared_key(&self.age_key_path)?;
                    let key = files::cache_key(&self.age_key_path, target)?;
                    (key, Settled::Files, created, None)
                }
                Err(e) => return Err(files::name_lost_vault(&self.store, e)),
            },
            StoreState::Locked { id, .. } => {
                let key = self.cache_key(target)?;
                key.recipient()?;
                let drop_other = self.unopenable_other(&key, target, secret)?;
                // WI-1003: the write is bound to the vault id of the key just settled —
                // the header of the very bytes this key holds. A store keeps its id when a
                // key change replaces its vault (B63), so the store id alone let a write
                // settled before the change overwrite the re-sealed caches with data the
                // new key cannot open.
                let Some(vault) = key.vault_id()? else {
                    return Err(CliError::Other(format!(
                        "the cache key of the locked store at {} is not the store vault's",
                        self.store.root().display()
                    )));
                };
                (key, Settled::Locked { id, vault }, false, drop_other)
            }
            StoreState::Incomplete(phase) => return Err(self.incomplete(phase)),
        };
        Ok(NewCache {
            target: target.to_string(),
            secret,
            key,
            settled,
            created_key,
            drop_other,
        })
    }

    /// `target`'s other cached secret (beside `secret`) when `key` cannot open it: its
    /// ciphertext (T39). A state that cannot be read, or a failure that is not the cache's
    /// own, is the error (rule 3).
    fn unopenable_other(
        &self,
        key: &CacheKey,
        target: &str,
        secret: CachedSecret,
    ) -> cli_core::Result<Option<String>> {
        let other = match secret {
            CachedSecret::Kubeconfig => CachedSecret::ArgocdPassword,
            CachedSecret::ArgocdPassword => CachedSecret::Kubeconfig,
        };
        let state = State::load_or_default(&StatePaths::for_active_target(&self.store, target))?;
        let Some(armored) = state.hetzner_cloud.and_then(|h| match other {
            CachedSecret::Kubeconfig => h.kubeconfig_age,
            CachedSecret::ArgocdPassword => h.argocd_admin_password_age,
        }) else {
            return Ok(None);
        };
        match cache::open(key, other, target, &armored) {
            Ok(_) => Ok(None),
            Err(CliError::CacheUndecryptable { .. }) => Ok(Some(armored)),
            Err(e) => Err(e),
        }
    }

    /// `plaintext`, sealed to `new`'s key, written as `new`'s target's cached secret into the
    /// state at `paths`, under the store lock `held` (D.4a: cache writers take the lock, so no
    /// `lock on` or `lock off` runs between a seal and its write). The lock state is read again
    /// under the lock — another than `new` was settled for is `store_changed`, nothing written
    /// — and on a locked store so is the vault id the settled key named (WI-1003): a key
    /// change replaced the vault under the same store id is `store_changed` too, before
    /// anything is written. A locked store's write needs `held` held (T28). The state is read
    /// again too, so
    /// what another writer put in the other slot stays; a kubeconfig clears the legacy
    /// plaintext slot. `replaced_key` (the shared key was lost and replaced): the other cached
    /// secret is dropped when this key cannot open it (WI-457). On a locked store this
    /// client's access keeps the plaintext for the rest of the command (`remember_cache`).
    pub fn write_cache(
        &self,
        held: &StoreLock,
        paths: &StatePaths,
        new: NewCache,
        plaintext: &str,
        replaced_key: bool,
    ) -> cli_core::Result<CacheWritten> {
        let now = self.state()?;
        let same = match (&new.settled, &now) {
            (Settled::Files, StoreState::Files) => true,
            (Settled::Locked { id, .. }, StoreState::Locked { id: now_id, .. }) => id == now_id,
            _ => false,
        };
        if !same {
            return Err(CliError::StoreChanged {
                store: self.store.root().to_path_buf(),
                prepared: new.settled.kind(),
                now: now.kind(),
            });
        }
        let settled_vault = match new.settled {
            Settled::Files => None,
            Settled::Locked { vault, .. } => Some(vault),
        };
        if let Some(vault) = settled_vault {
            if !held.is_held() {
                return Err(CliError::VaultNeedsWriteLock {
                    store: self.store.root().to_path_buf(),
                });
            }
            // WI-1003: under the write lock, before any modification, the vault id the
            // settled key named is still the vault on disk's. A key change between the
            // settle and this write replaced it under the same store id (B63) and re-sealed
            // every cache to the new key (R3): this write's ciphertext, sealed to the
            // settled key, would overwrite one nothing opens any more. The same typed
            // refusal as a replaced `store.yaml`: the caller settles again, and a fresh
            // settle after the change writes under the new key.
            if vault_id_on_disk(self.store.root())?.as_ref() != Some(&vault) {
                return Err(CliError::StoreChanged {
                    store: self.store.root().to_path_buf(),
                    prepared: SecretsModeKind::Locked,
                    now: SecretsModeKind::Locked,
                });
            }
        }
        // WI-487: the state is read again under the lock and only this cache's slots change.
        let mut written = None;
        State::update(paths, held, |state| {
            let mut hetzner = state.hetzner_cloud.clone().ok_or_else(|| {
                CliError::Other(
                    "state has no hetzner_cloud section; run `apprafter apply` first".to_string(),
                )
            })?;
            let sealed = encrypt_for_recipient(plaintext, &new.key.recipient()?)?;
            // F13, B86: what sealed it goes with it — on a locked store the store's vault, by
            // its store id and vault id (the vault this key's identity is in); else nothing
            // (the shared key).
            let sealed_to = new.key.record()?;
            let (slot, record) = hetzner.cache_mut(new.secret);
            *slot = Some(sealed.clone());
            *record = sealed_to;
            let other = match new.secret {
                CachedSecret::Kubeconfig => {
                    hetzner.kubeconfig_yaml = None;
                    CachedSecret::ArgocdPassword
                }
                CachedSecret::ArgocdPassword => CachedSecret::Kubeconfig,
            };
            let (slot, record) = hetzner.cache_mut(other);
            if replaced_key {
                let opens =
                    |armored: &str| cache::open(&new.key, other, &new.target, armored).is_ok();
                if slot.as_deref().is_some_and(|armored| !opens(armored)) {
                    *slot = None;
                }
            }
            // T39: what `new_cache` found the store's key cannot open, if it is still there.
            if new.drop_other.is_some() && *slot == new.drop_other {
                *slot = None;
            }
            // A dropped slot takes its record with it (F13).
            if slot.is_none() {
                *record = None;
            }
            state.hetzner_cloud = Some(hetzner);
            written = Some(sealed);
            Ok::<_, CliError>(Write::Save)
        })?;
        if settled_vault.is_some() {
            if let Some(sealed) = written {
                self.access.remember_cache(&sealed, plaintext);
            }
        }
        Ok(CacheWritten {
            created_key: new.created_key,
        })
    }

    /// Everything the store's targets cache under the shared age key, by target name, the
    /// kubeconfig before the password; a state that cannot be read counts as holding
    /// something. Read-only. What the CLI lists before it replaces a lost key (WI-457).
    pub fn held(&self) -> cli_core::Result<Vec<Held>> {
        files::held(&self.store)
    }

    /// `e` with the target store vaults this store's caches were sealed to named, when it is an
    /// `age_key_missing` that names none — the rule [`SecretStore::cache_key`] applies (d4a-h
    /// F13). For a client holding the core's `AgeKeyMissing`, which carries no target, that
    /// rebuilds its own error (the CLI's cluster reads, D.5-c). Read-only; any other error is
    /// left as it is.
    pub fn name_lost_vault(&self, e: CliError) -> CliError {
        files::name_lost_vault(&self.store, e)
    }
}
