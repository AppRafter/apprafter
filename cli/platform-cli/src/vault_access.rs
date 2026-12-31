// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! How a locked target store opens in the CLI (D.4a T41, T46, T61, T62; §3.4): `CliVaultAccess`,
//! the `VaultAccess` every CLI context carries (`crate::context`). A read on a locked store is
//! served by this terminal's unlock window when one is open (`crate::holder_window`, hook A at
//! the top of `session`; never in a process that prompted or holds a key, rule 9); otherwise the
//! command asks for one of the store's secrets — in words over the kinds it tries on this
//! computer (D.4b B27, `prompt::words`) — at its controlling terminal, once, and its answer opens
//! this terminal's window (hook B in `Inner::key_for`, D.4a T56).
//!
//! - **Where it asks.** Only at the controlling terminal (`crate::prompt`); anywhere else a
//!   locked store is `store_locked{no_terminal}`. The prompt names the store, its targets, the
//!   command (its clap path, never argv) and who started it. Three wrong secrets are
//!   `unlock_failed`; Ctrl-C is `op::cancelled`; five silent minutes are
//!   `store_locked{timed_out}`.
//! - **Once per command.** The key a prompt opened stays in this process for the command's secret
//!   phase; every item it opened — a token, a decrypted cache, the store's recipient — for the
//!   command's lifetime, a token and a recipient keyed by the vault bytes they came from (R3), a
//!   cache by its ciphertext — and a cache the key does not open, refused again in the same
//!   words. [`VaultAccess::end_phase`] drops the key (zeroed: `DataKey`'s drop) and keeps the
//!   items; a need that arises after it asks again — never a holder (rule 9). The end of
//!   `run()` forgets both ([`forget_all`]): the access lives in a static, which is never
//!   dropped.
//! - **Writes** take the key this process opened, else ask (T41); never a kept item.

use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};

use apprafter_core::lock::{self, OpenedVault, SlotFacts};
use apprafter_core::secrets::{KeySession, StoreId, VaultAccess, VaultRequest, VaultSession};
use apprafter_core::vault::MachineId;
use apprafter_core::vault::{KdfPolicy, SlotInput};
use apprafter_core::{CoreError, CoreResult, SecretString, Zeroizing};
#[allow(deprecated)]
use cli_core::secrets::{CacheKeyKind, CachedSecret, Recipient, UndecryptableWhy};
use cli_core::{CliError, LockedWhy};

use crate::context::into_cli_error;
use crate::prompt::words::SecretWords;
use crate::prompt::{Asker, PromptError, Terminal};

/// How many wrong secrets one prompt takes (sudo's `passwd_tries`).
pub(crate) const ATTEMPTS: u32 = 3;

/// The process's access, which every CLI context carries.
pub(crate) fn process() -> Arc<CliVaultAccess> {
    static PROCESS: OnceLock<Arc<CliVaultAccess>> = OnceLock::new();
    PROCESS
        .get_or_init(|| Arc::new(CliVaultAccess::new(Box::new(Terminal), KdfPolicy::active())))
        .clone()
}

/// What this computer tells the lock (D.4b B30): the os-slots glue's facts
/// (`crate::os_slots`) — this computer's machine id among them, so typed text also tries its
/// account-password slot (B27) — every one unknown where APPRAFTER_SANDBOX's fence refuses the
/// account (B82).
pub(crate) fn slot_facts() -> Arc<dyn SlotFacts> {
    crate::os_slots::process()
}

/// The command this process runs, as its prompt names it (`run()` records its clap path).
pub(crate) fn set_command(path: &str) {
    process().set_command(path);
}

/// The command's secret phase is over (T46): the in-process data key goes, the items stay.
pub(crate) fn end_secret_phase() {
    process().end_phase();
}

/// The command is over (T46: "or at exit"; critic finding 13): the key and every item go,
/// zeroed by their drops — the process's access is a static, and a static is never dropped.
pub(crate) fn forget_all() {
    process().forget();
}

/// A prompt that gave no answer, as the store at `root` refuses.
pub(crate) fn prompt_refusal(root: &Path) -> impl Fn(PromptError) -> CliError + '_ {
    move |e| match e {
        PromptError::NoTerminal => locked(root, LockedWhy::NoTerminal),
        PromptError::TimedOut => locked(root, LockedWhy::TimedOut),
        PromptError::Cancelled => CliError::Cancelled,
        PromptError::Io(e) => CliError::Io(e),
    }
}

fn locked(root: &Path, reason: LockedWhy) -> CliError {
    CliError::StoreLocked {
        store: root.to_path_buf(),
        reason,
        stopped_before: None,
    }
}

/// Asks at `asker`, up to [`ATTEMPTS`] times, for a secret that opens the vault of the store at
/// `root` (`id`), in words over the kinds typed text tries on this computer (D.4b B27,
/// [`SecretWords`]): `intro` once (when not empty), with the store's own line when only its
/// recovery key can open it here (B76), then `question`'s words per attempt. A wrong secret and
/// a mistyped recovery key are told and cost one attempt; after the last, what to do if this
/// computer's account password changed (B69); anything else the vault says ends it. Nothing is
/// said after an unsuccessful opening. A store whose vault cannot be read is refused before
/// anything is asked: no secret would open it.
pub(crate) fn ask_and_open(
    asker: &dyn Asker,
    root: &Path,
    id: &StoreId,
    intro: &str,
    question: &dyn Fn(&SecretWords) -> String,
    policy: &'static KdfPolicy,
) -> cli_core::Result<OpenedVault> {
    ask_and_open_saying(asker, root, id, intro, question, "", policy)
}

/// Open the vault at the terminal, optionally telling the caller's retry hint after a
/// rejected secret. The vault and its eligible opening methods are the ordinary ones.
pub(crate) fn ask_and_open_saying(
    asker: &dyn Asker,
    root: &Path,
    id: &StoreId,
    intro: &str,
    question: &dyn Fn(&SecretWords) -> String,
    after_wrong: &str,
    policy: &'static KdfPolicy,
) -> cli_core::Result<OpenedVault> {
    if !asker.present() {
        return Err(prompt_refusal(root)(PromptError::NoTerminal));
    }
    let (words, machine, account) = asking_parts(root, id, policy)?;
    let asked = question(&words);
    let asking = Asking {
        intro,
        question: &asked,
        words: &words,
        machine,
        account: account.as_deref(),
        policy,
    };
    ask_until(asker, root, &asking, after_wrong, &mut |secret| {
        lock::open_at(
            root,
            id,
            SlotInput::from_input(secret, asking.machine.clone()),
            asking.policy,
        )
    })
}

/// The words and facts every [`Asking`] is built from for the store at `root` (`id`) on this
/// computer: the prompt's kinds ([`SecretWords`], D.4b B27), this computer's machine id (B27,
/// typed text reaches its account-password slot only with it) and the account B69's hint
/// names, as the os-slots glue knows it.
pub(crate) fn asking_parts(
    root: &Path,
    id: &StoreId,
    policy: &KdfPolicy,
) -> cli_core::Result<(SecretWords, Option<MachineId>, Option<String>)> {
    let facts = slot_facts();
    let words = store_words(root, id, policy, &*facts)?;
    let account = crate::os_slots::process().account_name();
    Ok((words, facts.machine_id().id().cloned(), account))
}

/// The words of a prompt for the store at `root` (`id`) on this computer (D.4b B27, B76): what
/// its vault's header and `facts` say typed text tries here.
pub(crate) fn store_words(
    root: &Path,
    id: &StoreId,
    policy: &KdfPolicy,
    facts: &dyn SlotFacts,
) -> cli_core::Result<SecretWords> {
    lock::prompt_slots(root, id, policy, facts)
        .map(SecretWords::of)
        .map_err(into_cli_error)
}

/// One prompt for a store's secret, its words settled ([`ask_and_open`]).
pub(crate) struct Asking<'a> {
    pub(crate) intro: &'a str,
    pub(crate) question: &'a str,
    pub(crate) words: &'a SecretWords,
    /// This computer's machine id: typed text reaches this computer's account-password slot
    /// only with it (B27).
    pub(crate) machine: Option<MachineId>,
    /// The account B69's hint names, as the os-slots glue knows it.
    pub(crate) account: Option<&'a str>,
    pub(crate) policy: &'static KdfPolicy,
}

/// The one retry loop of every typed prompt (d4b-e2 Task 2, as corrected for Task 6's shared
/// use — the actual signature is the plan's: `ask_until<T>(asker, root, asking, after_wrong,
/// open: &mut dyn FnMut(SecretString) -> CoreResult<T>) -> Result<T>`): asks `asking.question`
/// at `asker`, up to [`ATTEMPTS`] times, and hands what was typed whole to `open`, which tries
/// it and returns whatever the caller's flow needs (`T` — `lock off`'s opened vault, a key
/// change's material). `asking` carries the words: its `intro` once, with the store's own line
/// when only its recovery key can open it here (B76), `wrong()`'s kinds per failed attempt,
/// the B69 hint after the last. `after_wrong` is said after an unsuccessful opening, before
/// the question again — `""` says nothing, as every prompt but the interrupted rotation's
/// `lock off` does. A mistyped recovery key keeps its own error and costs one attempt; a wrong
/// answer costs one of the same three; anything else the opening says stops at once; the last
/// failure ends `unlock_failed`. Nothing typed is logged or kept.
pub(crate) fn ask_until<T>(
    asker: &dyn Asker,
    root: &Path,
    asking: &Asking<'_>,
    after_wrong: &str,
    open: &mut dyn FnMut(SecretString) -> CoreResult<T>,
) -> cli_core::Result<T> {
    let refused = prompt_refusal(root);
    let mut intro = asking.intro.to_string();
    if let Some(line) = asking.words.first() {
        intro.push_str(line);
    }
    if !intro.is_empty() {
        asker.tell(&intro).map_err(&refused)?;
    }
    for _ in 0..ATTEMPTS {
        let input = asker.ask(asking.question).map_err(&refused)?;
        match open(input) {
            Ok(opened) => return Ok(opened),
            Err(CoreError::Cli(CliError::UnlockFailed { .. })) => {
                asker.tell(asking.words.wrong()).map_err(&refused)?
            }
            Err(CoreError::RecoveryKeyInvalid { reason }) => asker
                .tell(&format!("{}.\n", sentence(&reason.message())))
                .map_err(&refused)?,
            Err(e) => return Err(into_cli_error(e)),
        }
        if !after_wrong.is_empty() {
            asker.tell(after_wrong).map_err(&refused)?;
        }
    }
    if let Some(hint) = asking.words.last_hint(asking.account) {
        asker.tell(&hint).map_err(&refused)?;
    }
    Err(CliError::UnlockFailed {
        store: root.to_path_buf(),
        attempts: ATTEMPTS,
        stopped_before: None,
    })
}

/// `text` with its first letter capitalised: a refusal's message as a sentence.
pub(crate) fn sentence(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

/// T23 (critic finding 18): a test build (`insecure-fast-kdf`) says so on stderr — on `lock
/// on` here, on `unlock` and `lock status` with d4a-e — in the overview's exact words, the line
/// the golden harness drops. A release build prints nothing.
pub(crate) fn insecure_kdf_note() {
    if !KdfPolicy::active().is_release() {
        eprintln!("INSECURE-FAST-KDF: this test build derives keys with weak parameters");
    }
}

/// The CLI's `VaultAccess` (module docs).
pub(crate) struct CliVaultAccess {
    inner: Arc<Inner>,
}

struct Inner {
    asker: Box<dyn Asker>,
    policy: &'static KdfPolicy,
    held: Mutex<Held>,
    /// One prompt at a time: a second thread waits, then finds the key the first one opened.
    asking: Mutex<()>,
    home: OnceLock<Option<PathBuf>>,
    command: OnceLock<String>,
    /// Tests: the data key the last prompt opened, observed without keeping it alive — the
    /// key itself, not only its slot (critic finding 11: a clone kept elsewhere is caught).
    #[cfg(test)]
    last_key: Mutex<std::sync::Weak<apprafter_core::vault::DataKey>>,
}

#[derive(Default)]
struct Held {
    key: Option<(PathBuf, KeySession)>,
    tokens: Vec<(Arc<[u8]>, String, Option<SecretString>)>,
    caches: Vec<(String, Zeroizing<String>)>,
    unopened: Vec<Unopened>,
    #[allow(deprecated)]
    recipients: Vec<(Arc<[u8]>, Recipient)>,
}

/// A cached secret the store's key did not open (`cache_undecryptable`), by its ciphertext:
/// refused again with the same words, without asking (T46).
struct Unopened {
    armored: String,
    path: String,
    detail: String,
    key: CacheKeyKind,
    reason: UndecryptableWhy,
}

impl Unopened {
    fn refusal(&self, secret: CachedSecret, target: &str) -> CliError {
        CliError::CacheUndecryptable {
            secret,
            target: target.to_string(),
            path: self.path.clone(),
            detail: self.detail.clone(),
            key: self.key,
            reason: self.reason,
        }
    }
}

impl CliVaultAccess {
    pub(crate) fn new(asker: Box<dyn Asker>, policy: &'static KdfPolicy) -> Self {
        CliVaultAccess {
            inner: Arc::new(Inner {
                asker,
                policy,
                held: Mutex::new(Held::default()),
                asking: Mutex::new(()),
                home: OnceLock::new(),
                command: OnceLock::new(),
                #[cfg(test)]
                last_key: Mutex::new(std::sync::Weak::new()),
            }),
        }
    }

    /// The home the prompt abbreviates the store's path with (`~/…`); the first one set wins.
    pub(crate) fn set_home(&self, home: Option<&Path>) {
        let _ = self.inner.home.set(home.map(Path::to_path_buf));
    }

    pub(crate) fn set_command(&self, path: &str) {
        let _ = self.inner.command.set(path.to_string());
    }

    /// D4: this process's own read session for `req`'s store — d's `CliSession`: each item
    /// from this command's kept items, else through this process's key, which may prompt
    /// once (`Inner::key_for`). Never a holder (rule 9).
    pub(crate) fn own_session(
        &self,
        req: &VaultRequest<'_>,
    ) -> cli_core::Result<Arc<dyn VaultSession>> {
        Ok(Arc::new(CliSession {
            inner: self.inner.clone(),
            root: req.store_root.to_path_buf(),
            id: req.store_id.clone(),
        }))
    }

    /// Tests: whether the data key the last prompt opened is still alive anywhere — in the
    /// slot, or in a clone something kept.
    #[cfg(test)]
    pub(crate) fn holds_key(&self) -> bool {
        self.inner
            .last_key
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .upgrade()
            .is_some()
    }
}

impl Inner {
    fn held(&self) -> MutexGuard<'_, Held> {
        self.held.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn current(&self, root: &Path) -> Option<KeySession> {
        self.held()
            .key
            .as_ref()
            .filter(|(r, _)| r == root)
            .map(|(_, key)| key.clone())
    }

    /// The key this process opened for the store at `root`, else one a prompt opens now.
    fn key_for(&self, root: &Path, id: &StoreId) -> cli_core::Result<KeySession> {
        if let Some(key) = self.current(root) {
            return Ok(key);
        }
        let _one = self.asking.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(key) = self.current(root) {
            return Ok(key);
        }
        // The window shapes the question — and asks this terminal's holder for it (d4a-h F3) —
        // only once a question is shown: with no terminal, `ask_and_open` refuses before it asks
        // or reads anything, and a holder looked for by this command's session is not looked for
        // again (T-lazy-2). The question's words follow the store's slots (D.4b B27).
        let opened = ask_and_open(
            &*self.asker,
            root,
            id,
            &self.intro(root),
            &|words: &SecretWords| crate::holder_window::inline_prompt(root, id, words),
            self.policy,
        )?;
        crate::holder_window::after_prompt(
            root,
            id,
            &opened.key,
            opened.vault_id,
            opened.unlock_timeout_min,
        );
        #[cfg(test)]
        {
            *self.last_key.lock().unwrap_or_else(PoisonError::into_inner) =
                Arc::downgrade(&opened.key);
        }
        let key = KeySession::new(opened.key, opened.vault_id, root.to_path_buf());
        self.held().key = Some((root.to_path_buf(), key.clone()));
        Ok(key)
    }

    /// The lines before the inline prompt (surface C28, critic S10).
    fn intro(&self, root: &Path) -> String {
        let home = self.home.get().and_then(|h| h.as_deref());
        let shown = cli_core::paths::abbreviate_home(root, home);
        let names =
            cli_core::list_target_names(&cli_core::TargetStorePaths::for_root(root.to_path_buf()))
                .unwrap_or_default();
        let targets = if names.is_empty() {
            "no targets".to_string()
        } else {
            format!("targets: {}", names.join(", "))
        };
        let command = match self.command.get() {
            Some(path) if !path.is_empty() => format!("apprafter {path}"),
            _ => "apprafter".to_string(),
        };
        let who = match crate::prompt::secret::parent_process() {
            Some(p) => match p.exe {
                Some(exe) => format!("started by `{}` ({}, pid {})", p.name, exe.display(), p.pid),
                None => format!("started by `{}` (pid {})", p.name, p.pid),
            },
            None => "started by a program this computer does not name".to_string(),
        };
        // Shown through `prompt::printable` by the terminal (critic finding 14): a target
        // directory, the store's path or the parent's name cannot rewrite these lines.
        format!(
            "The target store at {shown} ({targets}) is locked, and `{command}` needs its \
             secrets.\nAsked by `{command}`, {who}.\n"
        )
    }
}

impl fmt::Debug for CliVaultAccess {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.inner.fmt(f)
    }
}

impl fmt::Debug for Inner {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let held = self.held();
        f.debug_struct("CliVaultAccess")
            .field("key", &held.key.as_ref().map(|_| "<held>"))
            .field(
                "items",
                &(held.tokens.len()
                    + held.caches.len()
                    + held.unopened.len()
                    + held.recipients.len()),
            )
            .finish()
    }
}

impl VaultAccess for CliVaultAccess {
    fn session(&self, req: &VaultRequest<'_>) -> cli_core::Result<Arc<dyn VaultSession>> {
        // D.4a T48, rule 9: a process that holds a key of its own never asks a holder.
        if self.inner.current(req.store_root).is_none() {
            if let Some(window) = crate::holder_window::window_session(req) {
                return Ok(window);
            }
        }
        self.own_session(req)
    }

    /// T66: a diagnostic's read — this terminal's window with no own path, never a prompt.
    fn open_session(
        &self,
        req: &VaultRequest<'_>,
    ) -> cli_core::Result<Option<Arc<dyn VaultSession>>> {
        Ok(crate::holder_window::diagnostic_session(req))
    }

    fn write_key(&self, req: &VaultRequest<'_>) -> cli_core::Result<KeySession> {
        self.inner.key_for(req.store_root, req.store_id)
    }

    fn end_phase(&self) {
        self.inner.held().key = None;
    }

    fn forget(&self) {
        *self.inner.held() = Held::default();
    }

    fn remember_cache(&self, armored: &str, plaintext: &str) {
        self.inner
            .held()
            .caches
            .push((armored.to_string(), Zeroizing::new(plaintext.to_string())));
    }
}

/// A read session: each item from this command's kept items, else through the key (which may
/// ask, once).
#[derive(Debug)]
struct CliSession {
    inner: Arc<Inner>,
    root: PathBuf,
    id: StoreId,
}

impl VaultSession for CliSession {
    fn hetzner_token(&self, vault: &[u8], target: &str) -> cli_core::Result<Option<SecretString>> {
        let kept = self
            .inner
            .held()
            .tokens
            .iter()
            .find(|(v, t, _)| v.as_ref() == vault && t == target)
            .map(|(_, _, token)| token.clone());
        if let Some(token) = kept {
            return Ok(token);
        }
        let token = self
            .inner
            .key_for(&self.root, &self.id)?
            .hetzner_token(vault, target)?;
        self.inner
            .held()
            .tokens
            .push((Arc::from(vault), target.to_string(), token.clone()));
        Ok(token)
    }

    fn open_cache(
        &self,
        vault: &[u8],
        secret: CachedSecret,
        target: &str,
        armored: &str,
    ) -> cli_core::Result<Zeroizing<String>> {
        let (kept, refused) = {
            let held = self.inner.held();
            (
                held.caches
                    .iter()
                    .find(|(a, _)| a == armored)
                    .map(|(_, plain)| plain.clone()),
                held.unopened
                    .iter()
                    .find(|u| u.armored == armored)
                    .map(|u| u.refusal(secret, target)),
            )
        };
        if let Some(plain) = kept {
            return Ok(plain);
        }
        if let Some(refusal) = refused {
            return Err(refusal);
        }
        match self
            .inner
            .key_for(&self.root, &self.id)?
            .open_cache(vault, secret, target, armored)
        {
            Ok(plain) => {
                self.inner
                    .held()
                    .caches
                    .push((armored.to_string(), plain.clone()));
                Ok(plain)
            }
            Err(CliError::CacheUndecryptable {
                secret,
                target,
                path,
                detail,
                key,
                reason,
            }) => {
                let unopened = Unopened {
                    armored: armored.to_string(),
                    path,
                    detail,
                    key,
                    reason,
                };
                let refusal = unopened.refusal(secret, &target);
                self.inner.held().unopened.push(unopened);
                Err(refusal)
            }
            Err(e) => Err(e),
        }
    }

    #[allow(deprecated)]
    fn recipient(&self, vault: &[u8]) -> cli_core::Result<Recipient> {
        let kept = self
            .inner
            .held()
            .recipients
            .iter()
            .find(|(v, _)| v.as_ref() == vault)
            .map(|(_, r)| r.clone());
        if let Some(recipient) = kept {
            return Ok(recipient);
        }
        let recipient = self.inner.key_for(&self.root, &self.id)?.recipient(vault)?;
        self.inner
            .held()
            .recipients
            .push((Arc::from(vault), recipient.clone()));
        Ok(recipient)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use apprafter_core::lock::{PromptSlots, RecoveryKeyProblem};
    use apprafter_core::secrets::testing::{locked_store, LockedTestStore};
    use apprafter_core::Context;

    use super::*;
    use crate::prompt::Script;

    const TOKEN: &str = "cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc";
    const YAML: &str = "apiVersion: v1\nkind: Config\nclusters: []\n";

    /// A locked store holding `prod` (its kubeconfig cached under the store's key).
    struct Store {
        dir: tempfile::TempDir,
        made: LockedTestStore,
        hetzner: cli_state::HetznerCloudState,
    }

    fn store() -> Store {
        let dir = tempfile::tempdir().unwrap();
        let made = locked_store(&dir.path().join("store"), &[("prod", Some(TOKEN))]);
        let sealed = cli_core::secrets::encrypt_for_recipient(YAML, made.recipient()).unwrap();
        let hetzner = serde_json::from_value(serde_json::json!({
            "server_id": 1, "server_name": "n", "kubeconfig_age": sealed,
        }))
        .unwrap();
        Store { dir, made, hetzner }
    }

    /// D.4b B27: the store these tests ask opens with its recovery key alone
    /// (`locked_store`), so a prompt asks for that and nothing else.
    const KEY_ASKED: &str = "Recovery key (asked again by the next command): ";
    /// What a wrong answer at that prompt is told.
    const NOT_THE_KEY: &str = "That is not the recovery key of this store.\n";

    /// D.4b B76: a store only whose recovery key opens it here is said so before the first
    /// question, and asked for its recovery key alone.
    #[test]
    fn a_store_only_its_recovery_key_opens_here_says_so_first() {
        let s = store();
        let words = SecretWords::of(PromptSlots {
            account_password_elsewhere: true,
            others_not_tried: true,
            ..PromptSlots::default()
        });
        let script = Script::new(vec![Ok(&key(&s))]);
        let root = s.dir.path().join("store");
        let asked = words.inline();
        let asking = Asking {
            intro: "",
            question: &asked,
            words: &words,
            machine: None,
            account: None,
            policy: KdfPolicy::active(),
        };
        let id = s.made.store_id.clone();
        let mut open = |secret: SecretString| {
            lock::open_at(
                &root,
                &id,
                SlotInput::from_input(secret, None),
                KdfPolicy::active(),
            )
        };
        let opened = ask_until(&script, &root, &asking, "", &mut open).unwrap();
        assert_eq!(opened.vault_id, s.made.vault_id);
        assert!(
            script
                .told()
                .starts_with("Only the recovery key opens this store on this computer: "),
            "{}",
            script.told()
        );
        assert_eq!(script.asked(), vec![KEY_ASKED.to_string()]);
    }

    /// D.4b B69: three wrong answers at a prompt that tries this computer's account password
    /// end `unlock_failed`, each told in its kinds, and then what still opens the store if
    /// that password changed, naming the account.
    #[test]
    fn three_wrong_answers_end_with_what_still_opens_after_a_password_change() {
        let s = store();
        let words = SecretWords::of(PromptSlots {
            account_password: true,
            ..PromptSlots::default()
        });
        let script = Script::new(vec![Ok("one"), Ok("two"), Ok("three")]);
        let root = s.dir.path().join("store");
        let asked = words.inline();
        let asking = Asking {
            intro: "",
            question: &asked,
            words: &words,
            machine: None,
            account: Some("walker"),
            policy: KdfPolicy::active(),
        };
        let id = s.made.store_id.clone();
        let mut open = |secret: SecretString| {
            lock::open_at(
                &root,
                &id,
                SlotInput::from_input(secret, None),
                KdfPolicy::active(),
            )
        };
        let got = ask_until(&script, &root, &asking, "", &mut open);
        assert!(matches!(got, Err(CliError::UnlockFailed { .. })), "{got:?}");
        let told = script.told();
        assert_eq!(
            told.matches(
                "That is neither the account password nor the recovery key of this store.\n"
            )
            .count(),
            3,
            "{told}"
        );
        assert!(
            told.contains("If the password of account `walker` changed since its slot was added"),
            "{told}"
        );
        assert!(told.ends_with("or the recovery key.\n"), "{told}");
    }

    /// A line a caller hands [`ask_until`] to say after an unsuccessful opening — here, what
    /// `lock off` of an interrupted key change says (d4b-e2 Task 2). The loop's own tests pin
    /// where it is said; `commands/lock.rs` pins its words.
    const THE_LINE: &str = "Earlier secrets may still open this vault.\n";

    /// The line is said only after an unsuccessful opening: a wrong secret is told in its
    /// kinds, the line follows, and the next answer opens — one of the same three attempts
    /// per answer, the opening taken fresh each time (the caller's opening here refuses once,
    /// then opens the real store).
    #[test]
    fn a_callers_line_follows_a_wrong_secret_and_the_next_answer_opens() {
        let s = store();
        let words = SecretWords::of(PromptSlots::default());
        let root = s.dir.path().join("store");
        let id = s.made.store_id.clone();
        let script = Script::new(vec![Ok("the earlier secret"), Ok(&key(&s))]);
        let asked = words.inline();
        let asking = Asking {
            intro: "",
            question: &asked,
            words: &words,
            machine: None,
            account: None,
            policy: KdfPolicy::active(),
        };
        let mut state = 0u32;
        let mut open = |secret: SecretString| -> CoreResult<OpenedVault> {
            state += 1;
            if state == 1 {
                Err(CoreError::Cli(CliError::UnlockFailed {
                    store: root.clone(),
                    attempts: 1,
                    stopped_before: None,
                }))
            } else {
                lock::open_at(
                    &root,
                    &id,
                    SlotInput::from_input(secret, None),
                    KdfPolicy::active(),
                )
            }
        };
        let opened = ask_until(&script, &root, &asking, THE_LINE, &mut open).unwrap();
        assert_eq!(opened.vault_id, s.made.vault_id, "the retry opened");
        assert_eq!(state, 2, "a fresh opening per attempt");
        assert_eq!(script.asked(), vec![asked.clone(), asked]);
        assert_eq!(script.told(), format!("{NOT_THE_KEY}{THE_LINE}"));
    }

    /// The loop is generic in what an attempt returns and hands the typed secret over whole:
    /// a synthetic callback of its own result type, keeping mutable attempt state behind the
    /// `&mut`, is accepted and driven — no `SlotInput -> OpenedVault` hook could be (d4b-e2
    /// Task 2 as corrected; the shipping caller opens a vault, a key change takes its own).
    #[test]
    fn ask_until_returns_the_callbacks_own_type_through_mutable_state() {
        let s = store();
        let words = SecretWords::of(PromptSlots::default());
        let root = s.dir.path().join("store");
        let script = Script::new(vec![Ok("first typed"), Ok("second typed")]);
        let asked = words.inline();
        let asking = Asking {
            intro: "",
            question: &asked,
            words: &words,
            machine: None,
            account: None,
            policy: KdfPolicy::active(),
        };
        let mut attempts = 0u32;
        let mut open = |secret: SecretString| -> CoreResult<u32> {
            attempts += 1;
            if attempts == 1 {
                assert!(secret.expose() == "first typed");
                Err(CoreError::Cli(CliError::UnlockFailed {
                    store: root.clone(),
                    attempts: 1,
                    stopped_before: None,
                }))
            } else {
                assert!(secret.expose() == "second typed");
                Ok(attempts)
            }
        };
        let got = ask_until(&script, &root, &asking, THE_LINE, &mut open).unwrap();
        assert_eq!(got, 2, "the callback returned its own result");
        assert_eq!(attempts, 2);
        assert_eq!(script.told(), format!("{NOT_THE_KEY}{THE_LINE}"));
        assert_eq!(script.asked(), vec![asked.clone(), asked]);
    }

    /// The line is never said when the opening itself is refused for a reason no secret
    /// fixes: the refusal comes back at once — the first attempt spent, no question asked
    /// again, nothing said of it.
    #[test]
    fn a_rejected_opening_is_returned_at_once_and_no_line_is_said() {
        let s = store();
        let words = SecretWords::of(PromptSlots::default());
        let root = s.dir.path().join("store");
        let script = Script::new(vec![Ok(&key(&s))]);
        let asked = words.inline();
        let asking = Asking {
            intro: "",
            question: &asked,
            words: &words,
            machine: None,
            account: None,
            policy: KdfPolicy::active(),
        };
        let mut tries = 0u32;
        let mut open = |_secret: SecretString| -> CoreResult<OpenedVault> {
            tries += 1;
            Err(CoreError::NoActiveTarget)
        };
        let got = ask_until(&script, &root, &asking, THE_LINE, &mut open);
        assert!(matches!(got, Err(CliError::NoActiveTarget)), "{got:?}");
        assert_eq!(tries, 1, "no attempt follows a refusal");
        assert_eq!(script.asked(), vec![asked], "one attempt, no retry");
        assert_eq!(script.told(), "", "a refusal is not told either");
    }

    /// Without a line — every prompt but the interrupted rotation's `lock off` — a wrong
    /// secret is told alone, word for word as before the loop took a caller's line, and the
    /// next answer opens.
    #[test]
    fn without_a_line_a_wrong_secret_is_told_alone_as_before() {
        let s = store();
        let words = SecretWords::of(PromptSlots::default());
        let root = s.dir.path().join("store");
        let id = s.made.store_id.clone();
        let script = Script::new(vec![Ok("the earlier secret"), Ok(&key(&s))]);
        let asked = words.inline();
        let asking = Asking {
            intro: "",
            question: &asked,
            words: &words,
            machine: None,
            account: None,
            policy: KdfPolicy::active(),
        };
        let mut open = |secret: SecretString| {
            lock::open_at(
                &root,
                &id,
                SlotInput::from_input(secret, None),
                KdfPolicy::active(),
            )
        };
        let opened = ask_until(&script, &root, &asking, "", &mut open).unwrap();
        assert_eq!(opened.vault_id, s.made.vault_id);
        assert_eq!(script.told(), NOT_THE_KEY);
        assert_eq!(script.asked(), vec![asked.clone(), asked]);
    }

    /// A mistyped recovery key keeps its own error, word for word, and costs one of the same
    /// attempts; the caller's line follows it too, for it was an unsuccessful opening.
    #[test]
    fn a_mistyped_keys_own_error_is_kept_and_the_line_follows_it() {
        let s = store();
        let words = SecretWords::of(PromptSlots::default());
        let root = s.dir.path().join("store");
        let id = s.made.store_id.clone();
        let script = Script::new(vec![
            Ok("APPRAFTER-RECOVERY-KEY-1 with a slip"),
            Ok(&key(&s)),
        ]);
        let asked = words.inline();
        let asking = Asking {
            intro: "",
            question: &asked,
            words: &words,
            machine: None,
            account: None,
            policy: KdfPolicy::active(),
        };
        let mut state = 0u32;
        let mut open = |secret: SecretString| -> CoreResult<OpenedVault> {
            state += 1;
            if state == 1 {
                Err(CoreError::RecoveryKeyInvalid {
                    reason: RecoveryKeyProblem::Checksum { group: Some(2) },
                })
            } else {
                lock::open_at(
                    &root,
                    &id,
                    SlotInput::from_input(secret, None),
                    KdfPolicy::active(),
                )
            }
        };
        let opened = ask_until(&script, &root, &asking, THE_LINE, &mut open).unwrap();
        assert_eq!(opened.vault_id, s.made.vault_id);
        let told = script.told();
        let error = "The recovery key is mistyped near group 2.\n";
        assert!(told.starts_with(error), "{told}");
        assert_eq!(told.find(THE_LINE), Some(error.len()), "{told}");
        assert_eq!(script.asked(), vec![asked.clone(), asked]);
        assert_eq!(state, 2, "the mistyped key spent one attempt");
    }

    /// D.4b (F15): a store whose vault cannot be read is refused before anything is asked —
    /// no secret would open it.
    #[test]
    fn a_vault_that_cannot_be_read_is_refused_before_anything_is_asked() {
        let s = store();
        let root = s.dir.path().join("store");
        std::fs::write(root.join("vault"), b"not a vault at all").unwrap();
        let script = Script::new(vec![Ok(&key(&s))]);
        let got = ask_and_open(
            &script,
            &root,
            &s.made.store_id,
            "",
            &|words: &SecretWords| words.inline(),
            KdfPolicy::active(),
        );
        assert!(
            matches!(got, Err(CliError::VaultUnreadable { .. })),
            "{got:?}"
        );
        assert!(script.asked().is_empty(), "asked: {:?}", script.asked());
    }

    /// The store's recovery key as typed: its two lines.
    fn key(s: &Store) -> String {
        s.made.recovery_key().expose().to_string()
    }

    /// A context over `s` whose access asks `answers` as the command `kubeconfig`.
    fn context(s: &Store, script: Script) -> (Context, Arc<CliVaultAccess>, Arc<Script>) {
        let script = Arc::new(script);
        let access = Arc::new(CliVaultAccess::new(
            Box::new(Shared(script.clone())),
            apprafter_core::vault::KdfPolicy::active(),
        ));
        access.set_command("kubeconfig");
        access.set_home(Some(s.dir.path()));
        let ctx = Context::for_desktop(s.dir.path().join("store"), "http://127.0.0.1:1")
            .with_home_dir(Some(s.dir.path().join("home")))
            .with_vault_access(access.clone());
        (ctx, access, script)
    }

    /// An `Asker` the test keeps a handle on.
    struct Shared(Arc<Script>);

    impl Asker for Shared {
        fn present(&self) -> bool {
            self.0.present()
        }
        fn tell(&self, text: &str) -> Result<(), PromptError> {
            self.0.tell(text)
        }
        fn ask(&self, prompt: &str) -> Result<SecretString, PromptError> {
            self.0.ask(prompt)
        }
        fn answer(&self, prompt: &str) -> Result<String, PromptError> {
            self.0.answer(prompt)
        }
    }

    /// T46: one prompt opens every item a command needs; the prompt names the store, its
    /// targets, the command and who started it (T61, S10).
    #[test]
    fn one_prompt_opens_every_item_of_a_command() {
        let s = store();
        let (ctx, _, script) = context(&s, Script::new(vec![Ok(&key(&s))]));
        let secrets = ctx.secrets();
        assert_eq!(
            secrets.stored_token("prod").unwrap().unwrap().expose(),
            TOKEN
        );
        assert_eq!(
            secrets
                .cached_kubeconfig(&s.hetzner, "prod")
                .unwrap()
                .unwrap()
                .as_str(),
            YAML
        );
        assert_eq!(
            secrets
                .cache_key("prod")
                .unwrap()
                .recipient()
                .unwrap()
                .to_string(),
            s.made.recipient().to_string()
        );
        assert_eq!(script.asked(), vec![KEY_ASKED.to_string()]);
        let told = script.told();
        assert!(
            told.contains(
                "(targets: prod) is locked, and `apprafter kubeconfig` needs its secrets.\n"
            ),
            "{told}"
        );
        assert!(
            told.contains("Asked by `apprafter kubeconfig`, started by `"),
            "{told}"
        );
    }

    /// T61: three wrong secrets are `unlock_failed`, each one told.
    #[test]
    fn three_wrong_secrets_are_unlock_failed() {
        let s = store();
        let (ctx, _, script) = context(&s, Script::new(vec![Ok("one"), Ok("two"), Ok("three")]));
        match ctx.secrets().stored_token("prod").unwrap_err() {
            CliError::UnlockFailed { attempts, .. } => assert_eq!(attempts, ATTEMPTS),
            e => panic!("expected unlock_failed, got {e:?}"),
        }
        assert_eq!(script.told().matches(NOT_THE_KEY).count(), 3);
    }

    /// T62: a mistyped recovery key names its group and costs one attempt.
    #[test]
    fn a_mistyped_recovery_key_names_its_group() {
        let s = store();
        let right = key(&s);
        let (prefix, data) = right.split_at(right.find('\n').unwrap() + 1);
        let mut chars: Vec<char> = data.chars().collect();
        chars[0] = if chars[0] == 'Q' { 'P' } else { 'Q' };
        let wrong = format!("{prefix}{}", chars.into_iter().collect::<String>());
        let (ctx, _, script) = context(&s, Script::new(vec![Ok(&wrong), Ok(&right)]));
        assert_eq!(
            ctx.secrets()
                .stored_token("prod")
                .unwrap()
                .unwrap()
                .expose(),
            TOKEN
        );
        assert!(
            script
                .told()
                .contains("The recovery key is mistyped near group"),
            "{}",
            script.told()
        );
    }

    /// T61: no terminal, a cancel and a silent prompt are the store's refusals.
    #[test]
    fn no_answer_is_the_stores_refusal() {
        let s = store();
        let (ctx, _, _) = context(&s, Script::absent());
        assert!(matches!(
            ctx.secrets().stored_token("prod").unwrap_err(),
            CliError::StoreLocked {
                reason: LockedWhy::NoTerminal,
                stopped_before: None,
                ..
            }
        ));
        let (ctx, _, _) = context(&s, Script::new(vec![Err(PromptError::Cancelled)]));
        assert!(matches!(
            ctx.secrets().stored_token("prod").unwrap_err(),
            CliError::Cancelled
        ));
        let (ctx, _, _) = context(&s, Script::new(vec![Err(PromptError::TimedOut)]));
        assert!(matches!(
            ctx.secrets().stored_token("prod").unwrap_err(),
            CliError::StoreLocked {
                reason: LockedWhy::TimedOut,
                ..
            }
        ));
    }

    /// T46 (critic S5): the end of the secret phase drops the key and keeps the items; an item
    /// needed after it asks again.
    #[test]
    fn the_end_of_the_phase_drops_the_key_and_keeps_the_items() {
        let s = store();
        let (ctx, access, script) = context(&s, Script::new(vec![Ok(&key(&s)), Ok(&key(&s))]));
        let secrets = ctx.secrets();
        assert_eq!(
            secrets.stored_token("prod").unwrap().unwrap().expose(),
            TOKEN
        );
        assert!(access.holds_key());
        access.end_phase();
        assert!(!access.holds_key(), "the data key is gone");
        assert_eq!(
            secrets.stored_token("prod").unwrap().unwrap().expose(),
            TOKEN
        );
        assert_eq!(script.asked().len(), 1, "a kept item asks nothing");
        assert_eq!(
            secrets
                .cached_kubeconfig(&s.hetzner, "prod")
                .unwrap()
                .unwrap()
                .as_str(),
            YAML
        );
        assert_eq!(script.asked().len(), 2, "a new item asks again");
    }

    /// T41: a vault write takes the key this process opened, else asks; never a kept item.
    #[test]
    fn a_write_takes_the_key_this_process_opened_else_asks() {
        let s = store();
        let (ctx, access, script) = context(&s, Script::new(vec![Ok(&key(&s)), Ok(&key(&s))]));
        let secrets = ctx.secrets();
        secrets.stored_token("prod").unwrap();
        secrets.prepare_write().unwrap();
        assert_eq!(script.asked().len(), 1);
        access.end_phase();
        secrets.prepare_write().unwrap();
        assert_eq!(script.asked().len(), 2);
    }

    #[test]
    fn forget_drops_the_items_too() {
        let s = store();
        let (ctx, access, script) = context(&s, Script::new(vec![Ok(&key(&s)), Ok(&key(&s))]));
        ctx.secrets().stored_token("prod").unwrap();
        access.forget();
        ctx.secrets().stored_token("prod").unwrap();
        assert_eq!(script.asked().len(), 2);
    }

    /// T46: a cache the store's key does not open is an item too — refused again in the same
    /// words, after the phase, without asking (a later step judging it, T39, costs no prompt).
    #[test]
    fn a_cache_its_key_cannot_open_is_refused_again_without_asking() {
        let s = store();
        #[allow(deprecated)]
        let foreign = cli_core::secrets::encrypt_for_recipient(
            YAML,
            &cli_core::secrets::Identity::generate().to_public(),
        )
        .unwrap();
        let (ctx, access, script) = context(&s, Script::new(vec![Ok(&key(&s))]));
        let secrets = ctx.secrets();
        let refused = |e: CliError| match e {
            CliError::CacheUndecryptable { secret, target, .. } => assert_eq!(
                (secret, target.as_str()),
                (CachedSecret::ArgocdPassword, "prod")
            ),
            e => panic!("expected cache_undecryptable, got {e:?}"),
        };
        let key = secrets.cache_key("prod").unwrap();
        refused(
            secrets
                .open_cache(&key, CachedSecret::ArgocdPassword, "prod", &foreign)
                .unwrap_err(),
        );
        access.end_phase();
        refused(
            secrets
                .open_cache(&key, CachedSecret::ArgocdPassword, "prod", &foreign)
                .unwrap_err(),
        );
        assert_eq!(script.asked().len(), 1, "a kept refusal asks nothing");
    }

    /// D.4a: a cache this command wrote on a locked store is read back from the kept items,
    /// with no key held and nothing asked.
    #[test]
    fn a_cache_this_command_wrote_is_read_back_without_asking() {
        let dir = tempfile::tempdir().unwrap();
        let made = locked_store(&dir.path().join("store"), &[("prod", None)]);
        let access = CliVaultAccess::new(Box::new(Script::absent()), KdfPolicy::active());
        access.remember_cache("ARMORED", "apiVersion: v1\n");
        let session = access
            .session(&VaultRequest {
                store_root: &dir.path().join("store"),
                store_id: &made.store_id,
                slots: &[],
            })
            .unwrap();
        let plain = session
            .open_cache(b"vault", CachedSecret::Kubeconfig, "prod", "ARMORED")
            .unwrap();
        assert_eq!(plain.as_str(), "apiVersion: v1\n");
        assert!(!access.holds_key());
    }

    /// T46 (critic finding 11): `up` on a locked store asks once, in phase 0, and nothing
    /// after: the token again, the kubeconfig it caches (judging the Argo CD password cached
    /// before, T39), the read back and that password — although the data key itself is gone
    /// at the phase's end.
    #[test]
    fn up_asks_once_through_its_phases() {
        const PW: &str = "argocd-admin-password";
        const NEW_YAML: &str = "apiVersion: v1\nkind: Config\nclusters: [new]\n";
        let s = store();
        let (ctx, access, script) = context(&s, Script::new(vec![Ok(&key(&s))]));
        let paths = cli_state::StatePaths::for_active_target(&ctx.store(), "prod");
        let mut hetzner = s.hetzner.clone();
        hetzner.argocd_admin_password_age =
            Some(cli_core::secrets::encrypt_for_recipient(PW, s.made.recipient()).unwrap());
        cli_state::State {
            hetzner_cloud: Some(hetzner),
            ..Default::default()
        }
        .save(&paths)
        .unwrap();
        // Phase 0, then the phase's end (Task 13's `end_secret_phase` after it).
        crate::commands::age_cache::check_before_provisioning(
            &ctx,
            "prod",
            cli_core::ProvisionedBy::Up,
        )
        .unwrap();
        access.end_phase();
        assert!(
            !access.holds_key(),
            "the data key itself is gone, not only its slot"
        );
        let secrets = ctx.secrets();
        // Phase 1 needs the token again.
        assert_eq!(
            secrets.stored_token("prod").unwrap().unwrap().expose(),
            TOKEN
        );
        // Phase 2 caches the new kubeconfig under the store's key.
        let new = secrets
            .new_cache("prod", CachedSecret::Kubeconfig, true)
            .unwrap();
        let held = cli_core::StoreLock::exclusive(&ctx.store()).unwrap();
        secrets
            .write_cache(&held, &paths, new, NEW_YAML, false)
            .unwrap();
        drop(held);
        // Phase 3 reads it back, and the Argo CD password.
        let h = cli_state::State::load_or_default(&paths)
            .unwrap()
            .hetzner_cloud
            .unwrap();
        assert_eq!(
            secrets
                .cached_kubeconfig(&h, "prod")
                .unwrap()
                .unwrap()
                .as_str(),
            NEW_YAML
        );
        let pw = h.argocd_admin_password_age.as_deref().unwrap();
        let cache_key = secrets.cache_key("prod").unwrap();
        assert_eq!(
            secrets
                .open_cache(&cache_key, CachedSecret::ArgocdPassword, "prod", pw)
                .unwrap()
                .as_str(),
            PW
        );
        assert_eq!(script.asked().len(), 1, "one prompt for the whole run");
    }
}
