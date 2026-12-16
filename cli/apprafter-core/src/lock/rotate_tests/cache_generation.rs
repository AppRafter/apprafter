// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! Cache writes across a key change (WI-1003): a write settled before a key change runs is
//! refused under the store's write lock (`store_changed`), because the store keeps its id
//! when its vault is replaced (B63) and its caches were re-sealed to the new key (R3) — the
//! settled key's ciphertext would overwrite a cache nothing opens any more. A fresh settle
//! after the change writes under the new key, and a store never rotated behaves as before —
//! on a locked store and in files. The real rotation machinery runs throughout (the kit's
//! shapes, `rotated`), on scratch stores only.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use cli_core::secrets::CachedSecret;
use cli_core::{CliError, SecretsModeKind, StoreLock};
use cli_state::{HetznerCloudState, SealedTo, State, StatePaths};
use serde_json::json;

use crate::secrets::STORE_FILE;
use crate::secrets::{FixedVaultAccess, KeySession, VaultAccess, VaultRequest, VaultSession};

use super::facts::FixedFacts;
use super::rotate::{RotateKind, RotateQuestion};
use super::{recovery_secret, rotated, sealed, Kit, Shape, LOCK_PASSWORD, NEW_LOCK_PASSWORD};

const OLD_YAML: &str = "apiVersion: v1\nkind: Config\nclusters: [old]\n";
const NEW_YAML: &str = "apiVersion: v1\nkind: Config\nclusters: [new]\n";

/// The store's key as a client holds it, counting every ask: the refused write must ask
/// nothing under the lock.
#[derive(Debug)]
struct CountedFixed {
    fixed: FixedVaultAccess,
    asked: AtomicUsize,
}

impl CountedFixed {
    fn over(fixed: FixedVaultAccess) -> CountedFixed {
        CountedFixed {
            fixed,
            asked: AtomicUsize::new(0),
        }
    }

    fn asked(&self) -> usize {
        self.asked.load(Ordering::SeqCst)
    }
}

impl VaultAccess for CountedFixed {
    fn session(&self, req: &VaultRequest<'_>) -> cli_core::Result<Arc<dyn VaultSession>> {
        self.asked.fetch_add(1, Ordering::SeqCst);
        self.fixed.session(req)
    }

    fn open_session(
        &self,
        req: &VaultRequest<'_>,
    ) -> cli_core::Result<Option<Arc<dyn VaultSession>>> {
        self.asked.fetch_add(1, Ordering::SeqCst);
        self.fixed.open_session(req)
    }

    fn write_key(&self, req: &VaultRequest<'_>) -> cli_core::Result<KeySession> {
        self.asked.fetch_add(1, Ordering::SeqCst);
        self.fixed.write_key(req)
    }
}

/// The kit store's context with a client that holds the store's current key, the paths of
/// `prod`'s state, and how often that client was asked.
fn counted_ctx(kit: &Kit) -> (crate::Context, Arc<CountedFixed>, StatePaths) {
    let counted = Arc::new(CountedFixed::over(FixedVaultAccess::new(
        kit.made.data_key().clone(),
        kit.made.vault_id,
    )));
    let ctx = kit.ctx.clone().with_vault_access(counted.clone());
    let paths = StatePaths::for_active_target(&ctx.store(), "prod");
    (ctx, counted, paths)
}

/// A context whose client holds the store's current key, as `lock recovery` leaves it: the
/// kept recovery key opens the vault on disk now.
fn ctx_of_current_key(kit: &Kit, recovery: &str) -> crate::Context {
    let opened = kit.open(recovery_secret(recovery)).unwrap();
    let access = FixedVaultAccess::new(opened.data_key().clone(), kit.header().vault_id);
    kit.ctx.clone().with_vault_access(Arc::new(access))
}

/// WI-1003 (D.4b B63, B65, B86): a kubeconfig write settled before a key change is refused
/// under the store's write lock once the change ran — `store_changed`, typed, with the state
/// file exactly as the change left it, its re-sealed cache still readable under the current
/// key, nothing asked under the lock, `store.yaml` untouched. A write settled after the
/// change succeeds and is readable with the new key, its record naming the new vault.
#[test]
fn a_write_settled_before_a_key_change_is_refused_after_it() {
    let kit = Kit::new(Shape::V0280);
    let recovery = kit.recovery();

    // An existing cache, as a kubeconfig refresh left it: sealed to the store's key.
    kit.seed(
        "prod",
        json!({
            "server_id": 1, "server_name": "p",
            "kubeconfig_age": sealed(kit.made.recipient(), OLD_YAML),
        }),
    );
    let (ctx, counted, paths) = counted_ctx(&kit);

    // The refresh's write, settled before the key change: the client was asked for its key
    // once, at the settle.
    let settled = ctx
        .secrets()
        .new_cache("prod", CachedSecret::Kubeconfig, false)
        .unwrap();
    assert_eq!(counted.asked(), 1, "the settle asked for the key once");

    // The key change runs for real: a new vault id under the same store id, prod's cache
    // re-sealed to the new key.
    let (done, shown) = rotated(
        &kit,
        RotateKind::Rekey,
        &FixedFacts::on(b'a'),
        LOCK_PASSWORD,
        |q| match q {
            RotateQuestion::NewLockPassword => NEW_LOCK_PASSWORD.into(),
            RotateQuestion::KeepRecoveryKey { .. } => recovery.clone(),
            other => panic!("{other:?}"),
        },
    );
    assert!(shown.is_none(), "the recovery key was kept");
    assert_eq!(done.caches_resealed, 1);
    let header = kit.header();
    assert_eq!(header.store_id.to_string(), kit.made.store_id.to_string());
    assert_ne!(header.vault_id, kit.made.vault_id);
    assert_eq!(
        crate::secrets::vault_id_on_disk(kit.root()).unwrap(),
        Some(header.vault_id),
        "the bounded read names the replaced vault"
    );
    let hetzner = kit.hetzner("prod");
    let state_bytes = std::fs::read(paths.state_file()).unwrap();
    let store_file_bytes = std::fs::read(kit.root().join(STORE_FILE)).unwrap();

    // The settled write, now, under the store's write lock: refused, nothing asked, nothing
    // written.
    let asked_before = counted.asked();
    let held = StoreLock::exclusive(&ctx.store()).unwrap();
    let err = ctx
        .secrets()
        .write_cache(&held, &paths, settled, NEW_YAML, false)
        .unwrap_err();
    drop(held);
    assert!(
        matches!(
            err,
            CliError::StoreChanged {
                prepared: SecretsModeKind::Locked,
                now: SecretsModeKind::Locked,
                ..
            }
        ),
        "{err:?}"
    );
    assert_eq!(counted.asked(), asked_before, "the refusal asked nothing");
    assert_eq!(
        std::fs::read(paths.state_file()).unwrap(),
        state_bytes,
        "the state file is as the key change left it"
    );
    assert_eq!(
        std::fs::read(kit.root().join(STORE_FILE)).unwrap(),
        store_file_bytes,
        "store.yaml is untouched"
    );

    // The cache the change re-sealed is still readable under the current key.
    let now = ctx_of_current_key(&kit, &recovery);
    assert_eq!(
        now.secrets()
            .cached_kubeconfig(&hetzner, "prod")
            .unwrap()
            .unwrap()
            .as_str(),
        OLD_YAML
    );

    // A fresh write settled after the change succeeds, and is readable with the new key,
    // its record naming the vault the key is in.
    let fresh = now
        .secrets()
        .new_cache("prod", CachedSecret::Kubeconfig, false)
        .unwrap();
    let held = StoreLock::exclusive(&now.store()).unwrap();
    now.secrets()
        .write_cache(&held, &paths, fresh, NEW_YAML, false)
        .unwrap();
    drop(held);
    let hetzner = kit.hetzner("prod");
    assert_eq!(
        now.secrets()
            .cached_kubeconfig(&hetzner, "prod")
            .unwrap()
            .unwrap()
            .as_str(),
        NEW_YAML
    );
    assert_eq!(
        hetzner.sealed_to(CachedSecret::Kubeconfig),
        Some(&SealedTo::StoreVault {
            store_id: kit.made.store_id.to_string(),
            vault_id: Some(done.vault_id.clone()),
        })
    );
}

/// The control on a locked store: the same settle-then-write with no key change in between
/// writes, is readable with the store's key, and its record names the vault on disk.
#[test]
fn a_write_settled_and_written_without_a_key_change_succeeds() {
    let kit = Kit::new(Shape::V0280);
    kit.seed(
        "prod",
        json!({
            "server_id": 1, "server_name": "p",
            "kubeconfig_age": sealed(kit.made.recipient(), OLD_YAML),
        }),
    );
    let (ctx, _counted, paths) = counted_ctx(&kit);
    let settled = ctx
        .secrets()
        .new_cache("prod", CachedSecret::Kubeconfig, false)
        .unwrap();
    let held = StoreLock::exclusive(&ctx.store()).unwrap();
    ctx.secrets()
        .write_cache(&held, &paths, settled, NEW_YAML, false)
        .unwrap();
    drop(held);
    let hetzner = kit.hetzner("prod");
    assert_eq!(
        ctx.secrets()
            .cached_kubeconfig(&hetzner, "prod")
            .unwrap()
            .unwrap()
            .as_str(),
        NEW_YAML
    );
    assert_eq!(
        hetzner.sealed_to(CachedSecret::Kubeconfig),
        Some(&SealedTo::StoreVault {
            store_id: kit.made.store_id.to_string(),
            vault_id: Some(kit.made.vault_id.to_string()),
        })
    );
}

/// The control in files: no vault, no vault id to bind — the settle and the write are as
/// they were, the shared key created on a first use, the cache readable back.
#[test]
fn a_files_store_settles_and_writes_as_before() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = crate::Context::for_desktop(dir.path().join("store"), "http://127.0.0.1:1")
        .with_home_dir(Some(dir.path().join("home")));
    let paths = StatePaths::for_active_target(&ctx.store(), "prod");
    State {
        hetzner_cloud: Some(
            serde_json::from_value::<HetznerCloudState>(json!({
                "server_id": 1, "server_name": "p",
            }))
            .unwrap(),
        ),
        ..Default::default()
    }
    .save(&paths)
    .unwrap();

    let secrets = ctx.secrets();
    let settled = secrets
        .new_cache("prod", CachedSecret::Kubeconfig, true)
        .unwrap();
    let held = StoreLock::exclusive(&ctx.store()).unwrap();
    let written = secrets
        .write_cache(&held, &paths, settled, NEW_YAML, false)
        .unwrap();
    drop(held);
    assert!(written.created_key, "the first use created the shared key");
    let h = State::load_or_default(&paths)
        .unwrap()
        .hetzner_cloud
        .unwrap();
    assert_eq!(
        ctx.secrets()
            .cached_kubeconfig(&h, "prod")
            .unwrap()
            .unwrap()
            .as_str(),
        NEW_YAML
    );
    assert!(
        h.kubeconfig_sealed_to.is_none(),
        "the shared key records no vault"
    );
}
