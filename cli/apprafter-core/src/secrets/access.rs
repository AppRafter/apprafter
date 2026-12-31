// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! Where a locked store's secrets open (ADR 0068 §5; D.4a T12, T41, T48, §3.4). The core never
//! prompts (ADR 0067 §2): each client injects a [`VaultAccess`] into its `Context`, which
//! decides how a locked store opens there — a key this process holds, a prompt, a terminal's
//! unlock window, or a refusal.
//!
//! A [`VaultSession`] opens items of the vault bytes its caller read (lockless, R3): it never
//! reads a file and never takes the store lock, so what it answers is what the caller read.
//! Vault writes never go through a session (T41, O11): they take a [`KeySession`] from
//! [`VaultAccess::write_key`] — a key this process holds — and write under the held write lock.

use std::any::Any;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

#[allow(deprecated)]
use cli_core::secrets::{
    decrypt_with_identity_reason, CacheKeyKind, CachedSecret, Identity, Recipient,
};
use cli_core::CliError;
use zeroize::Zeroizing;

use super::locked::{vault_error, vault_path, VAULT_WRITER};
use super::store_file::{SlotInfo, StoreId};
use super::store_locked;
use crate::context::SecretString;
use crate::vault::{DataKey, UnlockedVault, VaultFile, VaultId};

/// What a client is asked to open: the store, by its root and its id, and its slots as
/// `store.yaml` mirrors them (for a prompt to name).
#[derive(Debug, Clone, Copy)]
pub struct VaultRequest<'a> {
    pub store_root: &'a Path,
    pub store_id: &'a StoreId,
    pub slots: &'a [SlotInfo],
}

/// How a locked store opens in this client. A refusal is `store_locked`, `unlock_failed` or the
/// vault's own problem — never an empty session (rule 3).
pub trait VaultAccess: Send + Sync + fmt::Debug {
    /// A read session for `req`'s store. A CLI asks at most once per process and keeps it
    /// (d4a-d).
    fn session(&self, req: &VaultRequest<'_>) -> cli_core::Result<Arc<dyn VaultSession>>;

    /// A read session only when one is open without asking — a terminal's unlock window, a key
    /// this process holds — never a prompt (D.4a T66: diagnostics never ask). `Ok(None)`:
    /// nothing is open, and the caller reports the store as locked.
    fn open_session(
        &self,
        req: &VaultRequest<'_>,
    ) -> cli_core::Result<Option<Arc<dyn VaultSession>>> {
        let _ = req;
        Ok(None)
    }

    /// The key a vault write uses, never a holder's (T41): the CLI's from a prompt in this
    /// process, the desktop's while it is unlocked.
    fn write_key(&self, req: &VaultRequest<'_>) -> cli_core::Result<KeySession>;

    /// What a vault write records as its writer (§3.7: printable ASCII, at most 64 bytes):
    /// the core's `apprafter <version>` unless the client names itself — the desktop's access
    /// returns `apprafter-desktop <version>` (d4a-g). The core cannot know which client links
    /// it.
    fn writer(&self) -> String {
        VAULT_WRITER.to_string()
    }

    /// The command's secret phase ended: zeroize an in-process key, keep the items opened
    /// (d4a-d; T46, critic S5).
    fn end_phase(&self) {}

    /// Drop whatever this process holds (the desktop's app lock, d4a-g).
    fn forget(&self) {}

    /// How a change that holds a key from this client waits for the target store's lock
    /// (d4a-g; the final verifier's finding 12). `None`, the default: as long as another
    /// process holds it — the CLI's key is its own command's, and Ctrl-C ends the wait — with
    /// the blocking wait it always had. `Some(slice)`: the wait is cut into slices, and after
    /// each one the store is still held [`VaultAccess::keep_waiting`] decides.
    fn store_wait_slice(&self) -> Option<std::time::Duration> {
        None
    }

    /// Asked after each [`store_wait_slice`](VaultAccess::store_wait_slice) the store's lock
    /// is still another process's: an `Err` abandons the change, which has written nothing
    /// yet, with that error (the desktop's: its app locked meanwhile). Never asked when the
    /// slice is `None`.
    fn keep_waiting(&self, store: &Path) -> cli_core::Result<()> {
        let _ = store;
        Ok(())
    }

    /// A cache this command wrote on a locked store, sealed as `armored` from `plaintext`
    /// (D.4a): a client that keeps opened items for the command's lifetime (the CLI, T46) keeps
    /// it, so reading it back asks nothing. By default nothing is kept.
    fn remember_cache(&self, armored: &str, plaintext: &str) {
        let _ = (armored, plaintext);
    }
}

/// Items of one vault, opened from bytes the caller read.
pub trait VaultSession: Send + Sync + fmt::Debug {
    /// `target`'s token; `None` only once the vault authenticated and holds none for it.
    fn hetzner_token(&self, vault: &[u8], target: &str) -> cli_core::Result<Option<SecretString>>;

    /// `armored`, `target`'s cached `secret`, opened with the store's identity, which never
    /// leaves the session. A failure names the secret and the target (`cache_undecryptable`).
    fn open_cache(
        &self,
        vault: &[u8],
        secret: CachedSecret,
        target: &str,
        armored: &str,
    ) -> cli_core::Result<Zeroizing<String>>;

    /// The recipient of the store's identity, derived from the authenticated identity, for
    /// new caches (T26: written nowhere).
    #[allow(deprecated)]
    fn recipient(&self, vault: &[u8]) -> cli_core::Result<Recipient>;
}

/// A session over a data key this process holds — the CLI's after a prompt, the desktop's while
/// unlocked, a test's — for the vault it came from (`vault_id`): a key for another vault is
/// `store_changed`, never damage (rule 3). Its `Debug` never shows the key.
#[derive(Clone)]
pub struct KeySession {
    /// Dropped with the last clone of this session and **before** its key (fields drop in
    /// order): what a client keeps alive exactly as long as the session — the desktop's pin
    /// on the key's page while a write uses it (d4a-g). `None` from every core path.
    guard: Option<Arc<dyn Any + Send + Sync>>,
    key: Arc<DataKey>,
    vault_id: VaultId,
    root: PathBuf,
    /// The store whose vault alone this session opens ([`KeySession::for_store`]); `None`: the
    /// caller read the vault through the secret store, which checked it (`locked::read_vault`).
    store_id: Option<String>,
}

impl KeySession {
    /// What `key` opens: the vault `vault_id` of the store at `root`.
    pub fn new(key: Arc<DataKey>, vault_id: VaultId, root: PathBuf) -> Self {
        KeySession {
            guard: None,
            key,
            vault_id,
            root,
            store_id: None,
        }
    }

    /// As [`KeySession::new`], for the store `store_id` only: a vault whose header names another
    /// store is `vault_unreadable{other_store}`, checked before anything is opened (D.4a T50). A
    /// terminal's holder reads no vault through the secret store, so it asks the core for this
    /// check rather than parsing the vault itself.
    pub fn for_store(
        key: Arc<DataKey>,
        vault_id: VaultId,
        root: PathBuf,
        store_id: String,
    ) -> Self {
        KeySession {
            store_id: Some(store_id),
            ..KeySession::new(key, vault_id, root)
        }
    }

    /// The vault this key opens.
    pub fn vault_id(&self) -> VaultId {
        self.vault_id
    }

    /// This session, holding `guard` until its last clone goes, before the key (d4a-g: the
    /// desktop's write pin).
    pub fn with_guard(mut self, guard: Arc<dyn Any + Send + Sync>) -> Self {
        self.guard = Some(guard);
        self
    }

    /// `vault`, authenticated with this key.
    pub(super) fn open(&self, vault: &[u8]) -> cli_core::Result<UnlockedVault> {
        VaultFile::parse(vault)
            .and_then(|parsed| {
                if let Some(id) = &self.store_id {
                    parsed.header().check_store_id(id)?;
                }
                parsed.open_with_key(&self.key, self.vault_id)
            })
            .map_err(|e| vault_error(&self.root, e))
    }

    /// The store's own age identity, from the authenticated payload.
    fn identity(&self, vault: &[u8]) -> cli_core::Result<Identity> {
        self.open(vault)?
            .payload()
            .age_identity()
            .map_err(|e| vault_error(&self.root, e))
    }
}

impl fmt::Debug for KeySession {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("KeySession")
            .field("vault_id", &hex(&self.vault_id.0))
            .field("root", &self.root)
            .field("key", &"<redacted>")
            .finish()
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

impl VaultSession for KeySession {
    fn hetzner_token(&self, vault: &[u8], target: &str) -> cli_core::Result<Option<SecretString>> {
        // c1's `hetzner_token` hands out an owned, zeroed copy (its Deviation 12).
        Ok(self.open(vault)?.payload().hetzner_token(target))
    }

    fn open_cache(
        &self,
        vault: &[u8],
        secret: CachedSecret,
        target: &str,
        armored: &str,
    ) -> cli_core::Result<Zeroizing<String>> {
        let identity = self.identity(vault)?;
        decrypt_with_identity_reason(armored, &identity)
            .map(Zeroizing::new)
            .map_err(|u| CliError::CacheUndecryptable {
                secret,
                target: target.to_string(),
                path: vault_path(&self.root).display().to_string(),
                detail: u.detail,
                key: CacheKeyKind::StoreVault,
                reason: u.why,
            })
    }

    #[allow(deprecated)]
    fn recipient(&self, vault: &[u8]) -> cli_core::Result<Recipient> {
        Ok(self.identity(vault)?.to_public())
    }
}

/// Every context's default: no key, and nothing here can ask for one. Each locked-store secret
/// refuses `store_locked{no_terminal}`, so a locked-store test without a key fails closed.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoVaultAccess;

impl VaultAccess for NoVaultAccess {
    fn session(&self, req: &VaultRequest<'_>) -> cli_core::Result<Arc<dyn VaultSession>> {
        Err(store_locked(req.store_root))
    }

    fn write_key(&self, req: &VaultRequest<'_>) -> cli_core::Result<KeySession> {
        Err(store_locked(req.store_root))
    }
}

/// A fixed data key, for a locked store's tests (`secrets::testing::locked_store` hands one
/// out). Never in a shipped build. Its `Debug` never shows the key.
#[cfg(any(test, feature = "test-support"))]
#[derive(Clone)]
pub struct FixedVaultAccess {
    key: Arc<DataKey>,
    vault_id: VaultId,
}

#[cfg(any(test, feature = "test-support"))]
impl FixedVaultAccess {
    /// `key`, which opens the vault `vault_id`.
    pub fn new(key: Arc<DataKey>, vault_id: VaultId) -> Self {
        FixedVaultAccess { key, vault_id }
    }

    fn key_session(&self, root: &Path) -> KeySession {
        KeySession::new(self.key.clone(), self.vault_id, root.to_path_buf())
    }
}

#[cfg(any(test, feature = "test-support"))]
impl fmt::Debug for FixedVaultAccess {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FixedVaultAccess")
            .field("vault_id", &hex(&self.vault_id.0))
            .field("key", &"<redacted>")
            .finish()
    }
}

#[cfg(any(test, feature = "test-support"))]
impl VaultAccess for FixedVaultAccess {
    fn session(&self, req: &VaultRequest<'_>) -> cli_core::Result<Arc<dyn VaultSession>> {
        Ok(Arc::new(self.key_session(req.store_root)))
    }

    fn open_session(
        &self,
        req: &VaultRequest<'_>,
    ) -> cli_core::Result<Option<Arc<dyn VaultSession>>> {
        self.session(req).map(Some)
    }

    fn write_key(&self, req: &VaultRequest<'_>) -> cli_core::Result<KeySession> {
        Ok(self.key_session(req.store_root))
    }
}

/// A client's access as a diagnostic uses it (D.4a T66): a locked store opens only through a
/// session the client already has open — a terminal's unlock window, a key the app holds —
/// and every other read is `store_locked`, never a prompt; a vault write through it is always
/// refused. It holds nothing of its own. A read it serves through a terminal's window is a
/// served item like any other, and restarts the window (T56): a diagnostic's ping uses the
/// window, as T66 allows, and keeps it open as any command's read does — nothing here makes
/// a read that does not count.
#[derive(Debug, Clone)]
pub struct DiagnosticAccess(Arc<dyn VaultAccess>);

impl DiagnosticAccess {
    /// `inner`, asked only for what it has open.
    pub fn over(inner: Arc<dyn VaultAccess>) -> Self {
        DiagnosticAccess(inner)
    }
}

impl VaultAccess for DiagnosticAccess {
    fn session(&self, req: &VaultRequest<'_>) -> cli_core::Result<Arc<dyn VaultSession>> {
        self.0
            .open_session(req)?
            .ok_or_else(|| store_locked(req.store_root))
    }

    fn write_key(&self, req: &VaultRequest<'_>) -> cli_core::Result<KeySession> {
        Err(store_locked(req.store_root))
    }

    fn open_session(
        &self,
        req: &VaultRequest<'_>,
    ) -> cli_core::Result<Option<Arc<dyn VaultSession>>> {
        self.0.open_session(req)
    }

    fn writer(&self) -> String {
        self.0.writer()
    }
}

#[cfg(test)]
mod diagnostic_tests {
    use super::*;
    use crate::context::Context;
    use crate::secrets::testing::{locked_store, NeverAsks};
    use crate::secrets::OpenToken;

    const TOKEN: &str = "abababababababababababababababababababababababababababababababab";

    fn over(dir: &Path, inner: Arc<dyn VaultAccess>) -> Context {
        Context::for_desktop(dir.to_path_buf(), "http://127.0.0.1:1")
            .with_vault_access(Arc::new(DiagnosticAccess::over(inner)))
    }

    /// T66: over a client with nothing open, a read is `store_locked`, the never-asking read
    /// (`open_token`, `whoami`'s) is `Locked`, and a write key is refused — and the client is
    /// never asked for a session or a write key (`NeverAsks` panics if it is).
    #[test]
    fn with_nothing_open_a_read_is_store_locked_and_the_client_is_never_asked() {
        let dir = tempfile::tempdir().unwrap();
        locked_store(dir.path(), &[("prod", Some(TOKEN))]);
        let s = over(dir.path(), Arc::new(NeverAsks)).secrets();
        assert!(matches!(s.open_token("prod").unwrap(), OpenToken::Locked));
        assert!(matches!(
            s.stored_token("prod"),
            Err(CliError::StoreLocked { .. })
        ));
        assert!(matches!(
            s.cache_key("prod"),
            Err(CliError::StoreLocked { .. })
        ));
        assert!(matches!(
            s.prepare_write(),
            Err(CliError::StoreLocked { .. })
        ));
    }

    /// T66: over a client with a session open, a read goes through it; a write never does.
    #[test]
    fn an_open_session_serves_reads_and_never_a_write() {
        let dir = tempfile::tempdir().unwrap();
        let locked = locked_store(dir.path(), &[("prod", Some(TOKEN))]);
        let s = over(dir.path(), locked.access()).secrets();
        assert!(matches!(
            s.open_token("prod").unwrap(),
            OpenToken::Token(Some(_))
        ));
        assert_eq!(s.stored_token("prod").unwrap().unwrap().expose(), TOKEN);
        assert!(matches!(
            s.prepare_write(),
            Err(CliError::StoreLocked { .. })
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// D.4a (d4a-g; the final verifier's finding 12): a session's guard lives exactly as long
    /// as its last clone, and goes before the session's key does — the desktop unpins the
    /// key's page in it while the key is still there.
    #[test]
    fn a_session_s_guard_goes_with_its_last_clone_before_its_key() {
        struct Probe {
            key: std::sync::Weak<DataKey>,
            saw: Arc<std::sync::Mutex<Option<bool>>>,
        }
        impl Drop for Probe {
            fn drop(&mut self) {
                *self.saw.lock().unwrap() = Some(self.key.upgrade().is_some());
            }
        }
        let key = Arc::new(DataKey::from_bytes(&[7; 32]));
        let saw = Arc::new(std::sync::Mutex::new(None));
        let probe = Probe {
            key: Arc::downgrade(&key),
            saw: saw.clone(),
        };
        let session =
            KeySession::new(key, VaultId([1; 16]), PathBuf::from("/s")).with_guard(Arc::new(probe));
        let copy = session.clone();
        drop(session);
        assert_eq!(*saw.lock().unwrap(), None, "a clone still holds it");
        drop(copy);
        assert_eq!(
            *saw.lock().unwrap(),
            Some(true),
            "the key went before the guard"
        );
    }
}
