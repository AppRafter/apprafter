// SPDX-License-Identifier: FSL-1.1-Apache-2.0
#![allow(deprecated)]
//! A target store's lock state (D.4a c2): `store.yaml`, the credentials marker, and what the
//! secret store answers on a locked, a locking and an unlocking store, on scratch stores. The
//! vault itself is Task 3's (`secrets::testing::locked_store`): here no vault is ever opened.

use std::path::Path;
use std::sync::Arc;

use cli_core::secrets::{
    encrypt_for_recipient, load_or_create_identity, CacheKeyKind, Identity, UndecryptableWhy,
};
use cli_core::{DamageKind, RefusedInput, VaultProblem, VaultWriteProblem};
use cli_state::{HetznerCloudState, State, StatePaths};

use super::locked::VAULT_WRITER;
use super::testing::{locked_store, LockedTestStore};
use crate::vault::{DataKey, KdfPolicy, RecoveryKey, SlotSecret, VaultFile, VaultId};

use cli_core::secrets::CachedSecret;
use cli_core::{CliError, LockPhase, LockedWhy, SecretsModeKind, StoreLock};

use super::marker::{classify, write_marker, Marker, MARKER_COMMENT};
use super::*;
use crate::error::CoreError;
use crate::target::testkit::{store, LockAtRereads, TOKEN_A, TOKEN_B};
use crate::target::TokenPresence;
use crate::target_ref::TargetRef;
use crate::vault::{VaultError, VaultResult, VaultRng, VAULT_FILE};
use crate::Context;

const ID: &str = "0123456789abcdef";
const OTHER: &str = "fedcba9876543210";
const YAML: &str = "apiVersion: v1\nkind: Config\nclusters: []\n";

fn id(text: &str) -> StoreId {
    StoreId::parse(text).unwrap()
}

/// `store.yaml` saying `secrets`, with `with_id`, written as a lock flow writes it.
fn lock_state(ctx: &Context, secrets: SecretsMode, with_id: Option<&str>) {
    let held = StoreLock::exclusive(&ctx.store()).unwrap();
    write_store_file(
        ctx.config_root(),
        &StoreFile {
            format: STORE_FILE_FORMAT,
            secrets,
            id: with_id.map(id),
            slots: vec![SlotInfo {
                kind: LockSlotKind::RecoveryKey,
                label: "recovery key".into(),
            }],
            unlock_timeout_min: Some(5),
            rotation: None,
        },
        &held,
    )
    .unwrap();
}

/// F13: the record of a cache sealed to the vault of the store with `id`, as AppRafter
/// 0.2.80 wrote it: no vault id (B86).
fn vault_record(id: &str) -> cli_state::SealedTo {
    cli_state::SealedTo::StoreVault {
        store_id: id.to_string(),
        vault_id: None,
    }
}

fn hetzner(age: Option<&str>, yaml: Option<&str>) -> HetznerCloudState {
    serde_json::from_value(serde_json::json!({
        "server_id": 1, "server_name": "n", "kubeconfig_age": age, "kubeconfig_yaml": yaml,
    }))
    .unwrap()
}

#[cfg(unix)]
fn mode_of(path: &std::path::Path) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path).unwrap().permissions().mode() & 0o777
}

/// T31: the lock state round-trips, names nothing secret, warns against its deletion, 0644.
#[test]
fn the_lock_state_round_trips_and_says_never_to_delete_it() {
    let (_d, ctx) = store(&["prod"], None);
    lock_state(&ctx, SecretsMode::Locked, Some(ID));
    assert_eq!(
        read_store_file(ctx.config_root()).unwrap().unwrap(),
        StoreFile {
            format: 1,
            secrets: SecretsMode::Locked,
            id: Some(id(ID)),
            slots: vec![SlotInfo {
                kind: LockSlotKind::RecoveryKey,
                label: "recovery key".into()
            }],
            unlock_timeout_min: Some(5),
            rotation: None,
        }
    );
    let path = ctx.config_root().join(STORE_FILE);
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(
        text.starts_with("# The lock state of this AppRafter target store"),
        "{text}"
    );
    assert!(
        text.contains("secrets: locked\n") && text.contains(&format!("id: {ID}\n")),
        "{text}"
    );
    assert_eq!(ctx.secrets().mode().unwrap(), SecretsMode::Locked);
    #[cfg(unix)]
    assert_eq!(mode_of(&path), 0o644);
    lock_state(&ctx, SecretsMode::Files, None);
    assert!(!std::fs::read_to_string(&path).unwrap().contains("id:"));
    assert_eq!(ctx.secrets().mode().unwrap(), SecretsMode::Files);
}

/// T31: no `store.yaml` and no vault is a store in files, and reading it creates nothing.
#[test]
fn no_lock_state_is_files_and_creates_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = Context::for_desktop(dir.path().join("store"), "http://127.0.0.1:1")
        .with_home_dir(Some(dir.path().join("home")));
    assert_eq!(read_store_file(ctx.config_root()).unwrap(), None);
    assert_eq!(ctx.secrets().mode().unwrap(), SecretsMode::Files);
    assert!(std::fs::read_dir(dir.path()).unwrap().next().is_none());
}

/// T31: a vault beside no lock state, or beside one that says files, is never read as files:
/// deleting or editing `store.yaml` cannot turn a locked store into one that honours
/// `HCLOUD_TOKEN` or its clear files.
#[test]
fn a_vault_beside_no_lock_is_refused_never_files() {
    let (_d, ctx) = store(&["prod"], None);
    let path = ctx.config_root().join(STORE_FILE);
    std::fs::write(ctx.config_root().join(VAULT_FILE), b"x").unwrap();
    let unreadable =
        |e: CliError| matches!(e, CliError::StoreFileUnreadable { path: ref p, .. } if *p == path);
    assert!(unreadable(read_store_file(ctx.config_root()).unwrap_err()));
    assert!(unreadable(ctx.secrets().mode().unwrap_err()));
    assert!(unreadable(ctx.secrets().stored_token("prod").unwrap_err()));
    lock_state(&ctx, SecretsMode::Files, None);
    assert!(unreadable(read_store_file(ctx.config_root()).unwrap_err()));
    assert!(unreadable(
        ctx.secrets().token_presence("prod").unwrap_err()
    ));
}

/// T31: what no AppRafter writes is unreadable, and the store then gives no secret; only
/// `NotFound` is "no file".
#[test]
fn a_lock_state_that_cannot_be_read_is_refused() {
    let (_d, ctx) = store(&["prod"], None);
    let path = ctx.config_root().join(STORE_FILE);
    for (body, says) in [
        ("format: 1\nsecrets: [\n", None),
        ("secrets: files\n", Some("format")),
        (
            "format: 2\nsecrets: files\n",
            Some("format 2 is newer than this AppRafter reads (1)"),
        ),
        ("format: 0\nsecrets: files\n", Some("format 0 is no format")),
        (
            "format: 1\nsecrets: sealed\n",
            Some("\"sealed\"` is none of files, locking, locked, unlocking, rotating"),
        ),
        (
            "format: 1\nsecrets: locked\n",
            Some("it says the secrets are locked, and names no id"),
        ),
        (
            "format: 1\nsecrets: locking\nid: XYZ\n",
            Some("\"XYZ\"` is not 16 lowercase hex characters"),
        ),
    ] {
        std::fs::write(&path, body).unwrap();
        match read_store_file(ctx.config_root()) {
            Err(CliError::StoreFileUnreadable { path: p, detail }) => {
                assert_eq!(p, path);
                assert!(
                    says.is_none_or(|s| detail.contains(s)),
                    "{body:?}: {detail}"
                );
            }
            other => panic!("{body:?}: {other:?}"),
        }
        assert!(ctx.secrets().stored_token("prod").is_err(), "{body:?}");
    }
    std::fs::remove_file(&path).unwrap();
    std::fs::create_dir(&path).unwrap();
    assert!(
        matches!(
            read_store_file(ctx.config_root()),
            Err(CliError::StoreFileUnreadable { .. })
        ),
        "a store.yaml that is a directory is no store.yaml that is absent"
    );
}

/// T28: the lock state is written only under the held write lock; nothing is written without.
#[test]
fn the_lock_state_needs_the_held_write_lock() {
    let (_d, ctx) = store(&["prod"], None);
    let unheld = StoreLock::unheld();
    let file = StoreFile {
        format: STORE_FILE_FORMAT,
        secrets: SecretsMode::Locked,
        id: Some(id(ID)),
        slots: Vec::new(),
        unlock_timeout_min: None,
        rotation: None,
    };
    let err = write_store_file(ctx.config_root(), &file, &unheld).unwrap_err();
    assert!(
        matches!(&err, CliError::VaultNeedsWriteLock { store } if store == ctx.config_root()),
        "{err:?}"
    );
    assert!(!ctx.config_root().join(STORE_FILE).exists());
}

/// T31: the writer never makes a file its own reader refuses — a lock state without an id is a
/// caller's bug, refused with nothing written, never a store that then reads as unreadable.
#[test]
fn a_lock_state_without_an_id_is_never_written() {
    let (_d, ctx) = store(&["prod"], None);
    let held = StoreLock::exclusive(&ctx.store()).unwrap();
    for secrets in [
        SecretsMode::Locking,
        SecretsMode::Locked,
        SecretsMode::Unlocking,
    ] {
        let file = StoreFile {
            format: STORE_FILE_FORMAT,
            secrets,
            id: None,
            slots: Vec::new(),
            unlock_timeout_min: None,
            rotation: None,
        };
        let err = write_store_file(ctx.config_root(), &file, &held).unwrap_err();
        assert!(
            matches!(&err, CliError::Other(text) if text.contains("nothing was written")),
            "{err:?}"
        );
    }
    drop(held);
    assert!(!ctx.config_root().join(STORE_FILE).exists());
    assert_eq!(ctx.secrets().mode().unwrap(), SecretsMode::Files);
}

/// T32: an id is 16 lowercase hex characters from the generator it is given; a failing
/// generator is its own error, never a weaker id.
#[test]
fn a_store_id_is_sixteen_lowercase_hex_from_its_generator() {
    struct Fixed(u8);
    impl VaultRng for Fixed {
        fn fill(&mut self, buf: &mut [u8]) -> VaultResult<()> {
            buf.fill(self.0);
            Ok(())
        }
    }
    struct Broken;
    impl VaultRng for Broken {
        fn fill(&mut self, _: &mut [u8]) -> VaultResult<()> {
            Err(VaultError::RandomUnavailable {
                detail: "no entropy".into(),
            })
        }
    }
    assert_eq!(
        StoreId::generate(&mut Fixed(0xab)).unwrap().as_str(),
        "abababababababab"
    );
    assert!(matches!(
        StoreId::generate(&mut Broken),
        Err(VaultError::RandomUnavailable { .. })
    ));
    assert!(StoreId::parse(ID).is_some());
    for bad in [
        "",
        "0123456789abcde",
        "0123456789abcdef0",
        "0123456789ABCDEF",
        "0123456789abcdeg",
    ] {
        assert!(StoreId::parse(bad).is_none(), "{bad:?}");
    }
    let a = StoreId::generate(&mut crate::vault::OsRandom).unwrap();
    let b = StoreId::generate(&mut crate::vault::OsRandom).unwrap();
    assert_ne!(a, b);
}

/// T34, overview §8 risk 9 (UNVERIFIED until this runs): the marker names the store, reads back
/// as one, is 0600, and v0.2.79's reader — `TargetCredentials { hetzner_token: Option<String> }`
/// with `#[serde(default)]`, as `git show v0.2.79:cli/cli-core/src/target.rs` declares it —
/// fails on it, so a released CLI stops there with nothing written and nothing printed.
#[test]
fn the_marker_names_the_store_and_a_released_cli_stops_at_it() {
    #[derive(serde::Deserialize, Default)]
    #[serde(default)]
    struct V0279Credentials {
        #[allow(dead_code)]
        hetzner_token: Option<String>,
    }
    let (_d, ctx) = store(&["prod"], None);
    write_marker(&ctx.store(), "prod", &id(ID)).unwrap();
    let path = ctx.secrets().credentials_file("prod");
    let text = std::fs::read_to_string(&path).unwrap();
    assert_eq!(
        text,
        format!("{MARKER_COMMENT}hetzner_token:\n  vault: {ID}\n")
    );
    assert_eq!(classify(text.as_bytes()), Marker::Vault { id: id(ID) });
    let old = serde_yaml::from_str::<V0279Credentials>(&text)
        .err()
        .expect("a released CLI cannot read a marker");
    assert!(
        old.to_string()
            .contains("invalid type: map, expected a string"),
        "{old}"
    );
    let today = cli_core::target::load_target_credentials(&ctx.store(), "prod").unwrap_err();
    assert!(
        matches!(today, CliError::InvalidTargetConfig { .. }),
        "{today:?}"
    );
    #[cfg(unix)]
    assert_eq!(mode_of(&path), 0o600);
    #[cfg(windows)]
    cli_core::owner_only::testing::of_path(&path)
        .unwrap()
        .assert_owner_only_file("the marker");
    // An id YAML would read as a number is written so that it reads back as the id.
    write_marker(&ctx.store(), "prod", &id("1234567890123456")).unwrap();
    assert_eq!(
        classify(&std::fs::read(&path).unwrap()),
        Marker::Vault {
            id: id("1234567890123456")
        }
    );
}

/// T34: every shape a `credentials.yaml` takes, told apart without keeping a token.
#[test]
fn classify_tells_every_shape_apart() {
    let marker = format!("{MARKER_COMMENT}hetzner_token:\n  vault: {ID}\n");
    let cases: Vec<(String, Marker)> = vec![
        ("{}\n".into(), Marker::Absent),
        ("other: 1\n".into(), Marker::Absent),
        ("hetzner_token: null\n".into(), Marker::Absent),
        ("hetzner_token: abc\n".into(), Marker::ClearToken),
        // serde_yaml 0.9 reads any scalar as a string (`de.rs` `deserialize_str`): to the
        // files backend these are tokens, so on a locked store they are clear tokens (T42).
        ("hetzner_token: 5\n".into(), Marker::ClearToken),
        ("hetzner_token: true\n".into(), Marker::ClearToken),
        (marker, Marker::Vault { id: id(ID) }),
        ("hetzner_token:\n  vault: XYZ\n".into(), Marker::Unreadable),
        (
            format!("hetzner_token:\n  vault: {ID}\n  extra: 1\n"),
            Marker::Unreadable,
        ),
        (
            format!("hetzner_token:\n  store: {ID}\n"),
            Marker::Unreadable,
        ),
        ("hetzner_token: [1]\n".into(), Marker::Unreadable),
        ("- a\n".into(), Marker::Unreadable),
        ("a: [\n".into(), Marker::Unreadable),
    ];
    for (text, want) in cases {
        assert_eq!(classify(text.as_bytes()), want, "{text:?}");
    }
}

/// T34: a marker in a store in files names another store's vault (the target's directory came
/// from a locked store) and is never read as a token; the other targets read as before.
#[test]
fn a_marker_in_a_store_in_files_names_the_other_store() {
    let (_d, ctx) = store(&["prod", "staging"], None);
    write_marker(&ctx.store(), "prod", &id(OTHER)).unwrap();
    let s = ctx.secrets();
    assert_eq!(
        s.token_presence("prod").unwrap(),
        StoredToken::InAnotherVault { id: id(OTHER) }
    );
    assert!(matches!(s.stored_token("prod"),
        Err(CliError::TokenInAnotherVault { target, id }) if target == "prod" && id == OTHER));
    let t = TargetRef::named(&ctx, "prod").unwrap();
    assert!(matches!(
        crate::target::hetzner_token(&ctx, &t),
        Err(CoreError::Cli(CliError::TokenInAnotherVault { .. }))
    ));
    assert_eq!(
        s.stored_token("staging").unwrap().unwrap().expose(),
        TOKEN_A
    );
}

/// T34, T42: on a locked store each record is read from its marker alone — no vault exists here
/// at all.
#[test]
fn a_locked_store_reads_its_markers_without_a_vault() {
    let (_d, ctx) = store(&["prod", "bare", "copied", "none"], None);
    lock_state(&ctx, SecretsMode::Locked, Some(ID));
    write_marker(&ctx.store(), "prod", &id(ID)).unwrap();
    write_marker(&ctx.store(), "copied", &id(OTHER)).unwrap();
    std::fs::remove_file(ctx.secrets().credentials_file("none")).unwrap();
    let s = ctx.secrets();
    assert_eq!(s.token_presence("prod").unwrap(), StoredToken::InVault);
    assert_eq!(s.token_presence("bare").unwrap(), StoredToken::OutsideVault);
    assert_eq!(
        s.token_presence("copied").unwrap(),
        StoredToken::InAnotherVault { id: id(OTHER) }
    );
    assert_eq!(s.token_presence("none").unwrap(), StoredToken::None);
    assert!(!ctx.config_root().join(VAULT_FILE).exists());
}

/// T42, rule 3: a locked store hands out no token but its vault's — never the clear one planted
/// beside it, never another store's — and what needs the vault says the vault is missing, here
/// where `store.yaml` says locked and no vault exists.
#[test]
fn a_locked_store_never_hands_out_a_clear_token() {
    let (_d, ctx) = store(&["prod", "bare", "copied", "none"], None);
    lock_state(&ctx, SecretsMode::Locked, Some(ID));
    write_marker(&ctx.store(), "prod", &id(ID)).unwrap();
    write_marker(&ctx.store(), "copied", &id(OTHER)).unwrap();
    std::fs::remove_file(ctx.secrets().credentials_file("none")).unwrap();
    let s = ctx.secrets();
    let vault = ctx.config_root().join(VAULT_FILE);
    let missing = |e: CliError| {
        matches!(&e, CliError::VaultUnreadable { path, problem: VaultProblem::Missing, .. }
            if *path == vault)
    };
    assert!(missing(s.stored_token("prod").unwrap_err()));
    assert!(matches!(s.stored_token("bare"),
        Err(CliError::TokenOutsideVault { target, path })
            if target == "bare" && path == s.credentials_file("bare")));
    assert!(matches!(
        s.stored_token("copied"),
        Err(CliError::TokenInAnotherVault { .. })
    ));
    assert!(s.stored_token("none").unwrap().is_none());
    assert!(missing(s.cache_key("prod").unwrap_err()));
    assert!(missing(s.cache_key_for_new_secret("prod").unwrap_err()));
    assert!(missing(s.prepare_write().unwrap_err()));
    let t = TargetRef::named(&ctx, "bare").unwrap();
    assert!(matches!(
        crate::target::hetzner_token(&ctx, &t),
        Err(CoreError::Cli(CliError::TokenOutsideVault { .. }))
    ));
}

/// T31: an interrupted lock flow refuses every secret, and its mode says which.
#[test]
fn an_interrupted_lock_refuses_every_secret() {
    for (mode, phase) in [
        (SecretsMode::Locking, LockPhase::Locking),
        (SecretsMode::Unlocking, LockPhase::Unlocking),
    ] {
        let (_d, ctx) = store(&["prod"], None);
        lock_state(&ctx, mode, Some(ID));
        let s = ctx.secrets();
        assert_eq!(s.mode().unwrap(), mode);
        let incomplete =
            |e: CliError| matches!(e, CliError::LockIncomplete { phase: p, .. } if p == phase);
        assert!(incomplete(s.token_presence("prod").unwrap_err()));
        assert!(
            incomplete(s.stored_token("prod").unwrap_err()),
            "never the clear token beside it"
        );
        assert!(incomplete(s.cache_key("prod").unwrap_err()));
        assert!(incomplete(s.prepare_write().unwrap_err()));
        assert!(incomplete(
            s.cached_kubeconfig(&hetzner(None, Some(YAML)), "prod")
                .unwrap_err()
        ));
    }
}

/// T38: on a locked store a plaintext kubeconfig is refused, never used; none cached is none.
#[test]
fn a_plaintext_kubeconfig_on_a_locked_store_is_not_sealed() {
    let (_d, ctx) = store(&["prod"], None);
    lock_state(&ctx, SecretsMode::Locked, Some(ID));
    let s = ctx.secrets();
    assert!(
        matches!(s.cached_kubeconfig(&hetzner(None, Some(YAML)), "prod"),
        Err(CliError::CacheNotSealed { secret: CachedSecret::Kubeconfig, target }) if target == "prod")
    );
    assert!(s
        .cached_kubeconfig(&hetzner(None, None), "prod")
        .unwrap()
        .is_none());
}

/// T41, critic G3: a write prepared while the store was in files is refused once a `lock on`
/// finished under it — its clear token would land on the marker — and the marker stays.
#[test]
fn a_write_prepared_for_files_is_refused_once_the_store_is_locked() {
    let (_d, ctx) = store(&["prod"], None);
    let s = ctx.secrets();
    let key = s.prepare_write().unwrap();
    lock_state(&ctx, SecretsMode::Locked, Some(ID));
    write_marker(&ctx.store(), "prod", &id(ID)).unwrap();
    let held = StoreLock::exclusive(&ctx.store()).unwrap();
    let err = s
        .put_token(&key, &held, "prod", &SecretString::new(TOKEN_B))
        .unwrap_err();
    drop(held);
    assert!(
        matches!(
            &err,
            CliError::StoreChanged {
                prepared: SecretsModeKind::Files,
                now: SecretsModeKind::Locked,
                ..
            }
        ),
        "{err:?}"
    );
    assert_eq!(
        classify(&std::fs::read(s.credentials_file("prod")).unwrap()),
        Marker::Vault { id: id(ID) }
    );
}

/// `target show` on a locked store: a token in the vault is set, its length unknown; a clear or
/// another store's one is no token this store uses.
#[test]
fn show_says_a_vault_token_is_set_and_a_foreign_or_clear_one_is_not() {
    let (_d, ctx) = store(&["prod", "bare"], None);
    lock_state(&ctx, SecretsMode::Locked, Some(ID));
    write_marker(&ctx.store(), "prod", &id(ID)).unwrap();
    let token = |name: &str| {
        crate::target::show(&ctx, &TargetRef::named(&ctx, name).unwrap())
            .unwrap()
            .token
    };
    assert_eq!(
        token("prod"),
        TokenPresence {
            set: true,
            chars: None
        }
    );
    assert_eq!(
        token("bare"),
        TokenPresence {
            set: false,
            chars: None
        }
    );
}

/// c1's frozen v1 `store.yaml` (`tests/vault_vectors/v1/fast-params/`, its SHA-256 pinned by
/// `vault::vectors`) reads as the lock state it records: the reader and the frozen fixture
/// agree, so a reader change that would misread a released store fails here.
#[test]
fn the_frozen_v1_store_yaml_reads_as_its_lock_state() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join(STORE_FILE),
        include_bytes!("../../tests/vault_vectors/v1/fast-params/store.yaml"),
    )
    .unwrap();
    assert_eq!(
        read_store_file(dir.path()).unwrap().unwrap(),
        StoreFile {
            format: 1,
            secrets: SecretsMode::Locked,
            id: Some(id(ID)),
            slots: vec![
                SlotInfo {
                    kind: LockSlotKind::Password,
                    label: "lock password".into()
                },
                SlotInfo {
                    kind: LockSlotKind::RecoveryKey,
                    label: "recovery key".into()
                },
            ],
            unlock_timeout_min: Some(15),
            rotation: None,
        }
    );
}

// ---- The vault behind the markers (D.4a c2, the vault backend). ----

/// A locked store at a fresh root with `targets`, and a context that opens it with its key.
fn locked(targets: &[(&str, Option<&str>)]) -> (tempfile::TempDir, Context, LockedTestStore) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("store");
    let made = locked_store(&root, targets);
    let ctx = Context::for_desktop(root, "http://127.0.0.1:1")
        .with_home_dir(Some(dir.path().join("home")))
        .with_vault_access(made.access());
    (dir, ctx, made)
}

/// `ctx`'s store, with no way to open its vault: the default of every context.
fn without_access(ctx: &Context) -> Context {
    Context::for_desktop(ctx.config_root().to_path_buf(), "http://127.0.0.1:1")
        .with_home_dir(ctx.home_dir().map(Path::to_path_buf))
}

fn vault_bytes(ctx: &Context) -> Vec<u8> {
    std::fs::read(ctx.config_root().join(VAULT_FILE)).unwrap()
}

/// `target`'s token as the vault holds it now, read with the test store's key.
fn entry(ctx: &Context, made: &LockedTestStore, target: &str) -> Option<String> {
    VaultFile::parse(&vault_bytes(ctx))
        .unwrap()
        .open_with_key(made.data_key(), made.vault_id)
        .unwrap()
        .payload()
        .hetzner_token(target)
        .map(|token| token.expose().to_string())
}

/// Every file under `dir`.
fn walk(dir: &Path) -> Vec<std::path::PathBuf> {
    let mut out = Vec::new();
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            out.extend(walk(&path));
        } else {
            out.push(path);
        }
    }
    out
}

/// T12: a locked store's tokens open through the access its context was given.
#[test]
fn a_locked_store_opens_its_tokens_through_its_access() {
    let (_d, ctx, _made) = locked(&[("prod", Some(TOKEN_A)), ("bare", None)]);
    let s = ctx.secrets();
    assert_eq!(s.mode().unwrap(), SecretsMode::Locked);
    assert_eq!(s.token_presence("prod").unwrap(), StoredToken::InVault);
    assert_eq!(s.stored_token("prod").unwrap().unwrap().expose(), TOKEN_A);
    assert_eq!(s.token_presence("bare").unwrap(), StoredToken::None);
    assert!(s.stored_token("bare").unwrap().is_none());
    let t = TargetRef::named(&ctx, "prod").unwrap();
    assert_eq!(
        crate::target::hetzner_token(&ctx, &t).unwrap().expose(),
        TOKEN_A
    );
}

/// Rule 3: without a way to open it (`NoVaultAccess`, every context's default) a locked store
/// refuses `store_locked` — never an empty answer — and its markers still read.
#[test]
fn without_access_a_locked_store_refuses_and_never_reads_as_empty() {
    let (_d, ctx, _made) = locked(&[("prod", Some(TOKEN_A))]);
    let bare = without_access(&ctx);
    let s = bare.secrets();
    for e in [
        s.stored_token("prod").map(|_| ()).unwrap_err(),
        s.cache_key("prod").map(|_| ()).unwrap_err(),
        s.cache_key_for_new_secret("prod").map(|_| ()).unwrap_err(),
        s.prepare_write().map(|_| ()).unwrap_err(),
    ] {
        assert!(
            matches!(
                &e,
                CliError::StoreLocked {
                    reason: LockedWhy::NoTerminal,
                    stopped_before: None,
                    ..
                }
            ),
            "{e:?}"
        );
    }
    assert_eq!(s.token_presence("prod").unwrap(), StoredToken::InVault);
}

/// T7: reading a token record never opens the vault — here a directory any read would fail on —
/// and an unreadable vault is an error where the token is needed, never "no token".
#[test]
fn the_marker_read_never_opens_the_vault() {
    let (_d, ctx, _made) = locked(&[("prod", Some(TOKEN_A))]);
    let vault = ctx.config_root().join(VAULT_FILE);
    std::fs::remove_file(&vault).unwrap();
    std::fs::create_dir(&vault).unwrap();
    assert_eq!(
        ctx.secrets().token_presence("prod").unwrap(),
        StoredToken::InVault
    );
    let t = TargetRef::named(&ctx, "prod").unwrap();
    assert_eq!(
        crate::target::show(&ctx, &t).unwrap().token,
        TokenPresence {
            set: true,
            chars: None
        }
    );
    assert!(ctx.secrets().stored_token("prod").is_err());
}

/// Rule 3: a key that does not open the payload, for the right vault, is damage — never "no token".
#[test]
fn a_wrong_key_is_damage_and_never_an_absent_token() {
    let (_d, ctx, made) = locked(&[("prod", Some(TOKEN_A))]);
    let wrong = ctx
        .clone()
        .with_vault_access(Arc::new(FixedVaultAccess::new(
            Arc::new(DataKey::from_bytes(&[7; 32])),
            made.vault_id,
        )));
    let e = wrong.secrets().stored_token("prod").unwrap_err();
    assert!(
        matches!(
            &e,
            CliError::VaultUnreadable {
                problem: VaultProblem::Damaged {
                    what: DamageKind::Tampered
                },
                ..
            }
        ),
        "{e:?}"
    );
}

/// Rule 3, crypto §11: a key for another vault (the lock turned off and on meanwhile) is a
/// changed store, never damage.
#[test]
fn a_key_for_another_vault_is_a_changed_store_never_damage() {
    let (_d, ctx, made) = locked(&[("prod", Some(TOKEN_A))]);
    let stale = ctx
        .clone()
        .with_vault_access(Arc::new(FixedVaultAccess::new(
            made.data_key().clone(),
            VaultId([9; 16]),
        )));
    let e = stale.secrets().stored_token("prod").unwrap_err();
    assert!(
        matches!(
            &e,
            CliError::StoreChanged {
                prepared: SecretsModeKind::Locked,
                now: SecretsModeKind::Locked,
                ..
            }
        ),
        "{e:?}"
    );
}

/// T29: a vault naming another store, or none, is said so before any key is asked for.
#[test]
fn a_vault_of_another_store_or_none_is_said_so_before_any_key() {
    let (_d, ctx, _made) = locked(&[("prod", Some(TOKEN_A))]);
    let other = tempfile::tempdir().unwrap();
    locked_store(&other.path().join("store"), &[("prod", Some(TOKEN_B))]);
    std::fs::copy(
        other.path().join("store").join(VAULT_FILE),
        ctx.config_root().join(VAULT_FILE),
    )
    .unwrap();
    for c in [&ctx, &without_access(&ctx)] {
        let e = c.secrets().stored_token("prod").unwrap_err();
        assert!(
            matches!(
                &e,
                CliError::VaultUnreadable {
                    problem: VaultProblem::OtherStore,
                    ..
                }
            ),
            "{e:?}"
        );
    }
    std::fs::remove_file(ctx.config_root().join(VAULT_FILE)).unwrap();
    let e = ctx.secrets().stored_token("prod").unwrap_err();
    assert!(
        matches!(
            &e,
            CliError::VaultUnreadable {
                problem: VaultProblem::Missing,
                ..
            }
        ),
        "{e:?}"
    );
}

/// Rule 3: a vault in a format this build does not read is "newer" only when its number is
/// higher; a lower one (c1 refuses any version but 1) is damage, never "upgrade AppRafter".
#[test]
fn only_a_higher_vault_format_is_newer() {
    let (_d, ctx, _made) = locked(&[("prod", Some(TOKEN_A))]);
    let path = ctx.config_root().join(VAULT_FILE);
    let good = std::fs::read(&path).unwrap();
    // The format version: a little-endian u16 right after the 8-byte magic (c1's `format.rs`).
    assert_eq!(&good[8..10], &[1, 0]);
    for low_byte in [2u8, 0] {
        let mut bytes = good.clone();
        bytes[8] = low_byte;
        std::fs::write(&path, &bytes).unwrap();
        let e = ctx.secrets().stored_token("prod").unwrap_err();
        let expected = match low_byte {
            2 => VaultProblem::NewerFormat { version: 2 },
            _ => VaultProblem::Damaged {
                what: DamageKind::Malformed,
            },
        };
        assert!(
            matches!(&e, CliError::VaultUnreadable { problem, .. } if *problem == expected),
            "format {low_byte}: {e:?}"
        );
    }
}

/// Rule 3: one bit flipped in the payload is tampering.
#[test]
fn a_flipped_bit_in_the_vault_is_tampering() {
    let (_d, ctx, _made) = locked(&[("prod", Some(TOKEN_A))]);
    let path = ctx.config_root().join(VAULT_FILE);
    let mut bytes = std::fs::read(&path).unwrap();
    let last = bytes.len() - 1;
    bytes[last] ^= 0x01;
    std::fs::write(&path, &bytes).unwrap();
    let e = ctx.secrets().stored_token("prod").unwrap_err();
    assert!(
        matches!(
            &e,
            CliError::VaultUnreadable {
                problem: VaultProblem::Damaged {
                    what: DamageKind::Tampered
                },
                ..
            }
        ),
        "{e:?}"
    );
}

/// T43: a marker whose vault has no entry for its target is token_missing_from_vault.
#[test]
fn a_marker_without_an_entry_is_token_missing_from_vault() {
    let (_d, ctx, made) = locked(&[("prod", None)]);
    write_marker(&ctx.store(), "prod", &made.store_id).unwrap();
    let e = ctx.secrets().stored_token("prod").unwrap_err();
    assert!(
        matches!(&e, CliError::TokenMissingFromVault { target, .. } if target == "prod"),
        "{e:?}"
    );
}

/// T26, T38: the store's own identity opens its caches and gives new ones their recipient; a
/// cache under the shared age key — there, and readable — is never opened on a locked store.
#[test]
fn the_store_identity_opens_its_caches_and_the_shared_key_never_does() {
    let (_d, ctx, made) = locked(&[("prod", Some(TOKEN_A))]);
    let s = ctx.secrets();
    let key = s.cache_key("prod").unwrap();
    assert_eq!(key.kind(), CacheKeyView::StoreVault);
    assert_eq!(
        key.recipient().unwrap().to_string(),
        made.recipient().to_string()
    );
    let sealed = encrypt_for_recipient(YAML, &key.recipient().unwrap()).unwrap();
    let opened = s
        .cached_kubeconfig(&hetzner(Some(&sealed), Some("clusters: [stale]\n")), "prod")
        .unwrap()
        .unwrap();
    assert_eq!(opened.as_str(), YAML);
    let shared = load_or_create_identity(ctx.age_key_path()).unwrap();
    let foreign = encrypt_for_recipient(YAML, &shared.to_public()).unwrap();
    let e = s
        .cached_kubeconfig(&hetzner(Some(&foreign), None), "prod")
        .unwrap_err();
    assert!(
        matches!(
            &e,
            CliError::CacheUndecryptable {
                key: CacheKeyKind::StoreVault,
                reason: UndecryptableWhy::NotForThisKey,
                ..
            }
        ),
        "{e:?}"
    );
    assert!(matches!(s.cache_key_for_new_secret("prod").unwrap(),
        NewCacheKey::Ready(k) if k.kind() == CacheKeyView::StoreVault));
    let shown = format!("{key:?}");
    assert!(
        shown.contains("<in the vault>") && !shown.contains("AGE-SECRET-KEY"),
        "{shown}"
    );
}

/// D.4a T35: `APPRAFTER_AGE_KEY` set on a locked store is refused by every cache-key path,
/// before the access is asked anything; in files the same variable is the key path (R4).
#[test]
fn apprafter_age_key_is_refused_on_a_locked_store_before_any_prompt() {
    let (dir, ctx, _made) = locked(&[("prod", Some(TOKEN_A))]);
    let counting = Arc::new(super::testing::CountingAccess::default());
    let overridden = SecretStore::new(
        ctx.store(),
        dir.path().join("elsewhere").join("age.key"),
        counting.clone(),
        true,
    );
    let refused = |e: CliError| {
        assert!(
            matches!(&e, CliError::OverrideOnLockedStore { var, store }
                if *var == "APPRAFTER_AGE_KEY" && store == ctx.config_root()),
            "{e:?}"
        );
    };
    refused(overridden.cache_key("prod").unwrap_err());
    refused(overridden.cache_key_for_new_secret("prod").unwrap_err());
    refused(
        overridden
            .cached_kubeconfig(
                &hetzner(Some("-----BEGIN AGE ENCRYPTED FILE-----"), None),
                "prod",
            )
            .unwrap_err(),
    );
    assert_eq!(counting.asked(), 0, "refused before anything was asked");
    // The same variable on a store in files names the key the caches are read with.
    let (_d, files) = store(&["prod"], None);
    let in_files = SecretStore::new(
        files.store(),
        dir.path().join("elsewhere").join("age.key"),
        counting.clone(),
        true,
    );
    assert!(matches!(
        in_files.cache_key("prod").unwrap_err(),
        CliError::AgeKeyMissing { path, .. } if path.ends_with("age.key") && path.contains("elsewhere")
    ));
}

/// T28, T34, rule 2: a write goes into the vault under the held lock and leaves a 0600 marker;
/// no file of the store holds a token in clear, the vault included.
#[test]
fn writes_go_to_the_vault_and_leave_a_marker_and_no_clear_token() {
    let (_d, ctx, made) = locked(&[("prod", Some(TOKEN_A))]);
    let s = ctx.secrets();
    let key = s.prepare_write().unwrap();
    let held = StoreLock::exclusive(&ctx.store()).unwrap();
    s.put_token(&key, &held, "prod", &SecretString::new(TOKEN_B))
        .unwrap();
    s.put_token(&key, &held, "staging", &SecretString::new(TOKEN_A))
        .unwrap();
    drop(held);
    assert_eq!(s.stored_token("prod").unwrap().unwrap().expose(), TOKEN_B);
    assert_eq!(
        s.stored_token("staging").unwrap().unwrap().expose(),
        TOKEN_A
    );
    assert_eq!(
        classify(&std::fs::read(s.credentials_file("staging")).unwrap()),
        Marker::Vault {
            id: made.store_id.clone()
        }
    );
    for file in walk(ctx.config_root()) {
        let bytes = std::fs::read(&file).unwrap();
        for token in [TOKEN_A, TOKEN_B] {
            assert!(
                !bytes.windows(token.len()).any(|w| w == token.as_bytes()),
                "{} holds a token in clear",
                file.display()
            );
        }
    }
    #[cfg(unix)]
    assert_eq!(mode_of(&s.credentials_file("staging")), 0o600);
    // c2's writes are the first callers of c1's `replace`: the vault stays owner-only.
    #[cfg(unix)]
    assert_eq!(mode_of(&ctx.config_root().join(VAULT_FILE)), 0o600);
    #[cfg(windows)]
    for (file, what) in [
        (s.credentials_file("staging"), "the marker"),
        (ctx.config_root().join(VAULT_FILE), "the vault"),
    ] {
        cli_core::owner_only::testing::of_path(&file)
            .unwrap()
            .assert_owner_only_file(what);
    }
}

/// T28: a vault write without the held write lock is refused, and the vault is unchanged —
/// refused by the store before anything is read, even where the write would change nothing
/// (`absent` has no entry, so c1's own check in `replace` is never reached).
#[test]
fn a_vault_write_needs_the_held_write_lock() {
    let (_d, ctx, _made) = locked(&[("prod", Some(TOKEN_A))]);
    let s = ctx.secrets();
    let key = s.prepare_write().unwrap();
    let before = vault_bytes(&ctx);
    let unheld = StoreLock::unheld();
    let refused = |r: cli_core::Result<()>| matches!(r, Err(CliError::VaultNeedsWriteLock { .. }));
    assert!(refused(s.put_token(
        &key,
        &unheld,
        "prod",
        &SecretString::new(TOKEN_B)
    )));
    assert!(refused(s.remove_token(&key, &unheld, "prod").map(|_| ())));
    assert!(refused(s.remove_token(&key, &unheld, "absent").map(|_| ())));
    assert!(refused(s.copy_token(&key, &unheld, "prod", "next")));
    assert!(refused(s.rename_token(&key, &unheld, "prod", "next")));
    drop(unheld);
    assert_eq!(vault_bytes(&ctx), before);
}

/// §3.12: a value the vault cannot hold is this write's refusal — never "the vault is
/// damaged, restore it from a backup" — and nothing is written.
#[test]
fn a_token_the_vault_cannot_hold_is_refused_and_nothing_is_written() {
    let (_d, ctx, _made) = locked(&[("prod", Some(TOKEN_A))]);
    let s = ctx.secrets();
    let key = s.prepare_write().unwrap();
    let before = vault_bytes(&ctx);
    let held = StoreLock::exclusive(&ctx.store()).unwrap();
    for token in [String::new(), "x".repeat(16_385)] {
        let e = s
            .put_token(&key, &held, "prod", &SecretString::new(token))
            .unwrap_err();
        assert!(
            matches!(
                &e,
                CliError::VaultUnwritable {
                    problem: VaultWriteProblem::Refused {
                        what: RefusedInput::Token
                    },
                    ..
                }
            ),
            "{e:?}"
        );
    }
    drop(held);
    assert_eq!(vault_bytes(&ctx), before);
    assert_eq!(s.stored_token("prod").unwrap().unwrap().expose(), TOKEN_A);
}

/// Overview §8 risk 10: a marker is written only once the vault it points into is on disk
/// (c1's `replace` syncs the directory best effort): a failed fsync of the store root writes
/// no marker.
#[cfg(unix)]
#[test]
fn no_marker_is_written_before_the_vault_is_durable() {
    let (_d, ctx, _made) = locked(&[("prod", Some(TOKEN_A))]);
    let s = ctx.secrets();
    let key = s.prepare_write().unwrap();
    let held = StoreLock::exclusive(&ctx.store()).unwrap();
    super::locked::ROOT_SYNC_FAILS.with(|fail| fail.set(true));
    let e = s
        .put_token(&key, &held, "staging", &SecretString::new(TOKEN_B))
        .unwrap_err();
    drop(held);
    assert!(matches!(&e, CliError::Io(_)), "{e:?}");
    assert!(!s.credentials_file("staging").exists());
}

/// §3.7: a vault write records its client as the writer — the core's `apprafter <version>`
/// unless the client's access names itself, as the desktop's will (`apprafter-desktop
/// <version>`, d4a-g).
#[test]
fn a_vault_write_records_the_clients_writer() {
    #[derive(Debug)]
    struct Desktop(Arc<dyn VaultAccess>);
    impl VaultAccess for Desktop {
        fn session(&self, req: &VaultRequest<'_>) -> cli_core::Result<Arc<dyn VaultSession>> {
            self.0.session(req)
        }
        fn write_key(&self, req: &VaultRequest<'_>) -> cli_core::Result<KeySession> {
            self.0.write_key(req)
        }
        fn writer(&self) -> String {
            "apprafter-desktop 9.9.9".into()
        }
    }
    let (_d, ctx, made) = locked(&[("prod", Some(TOKEN_A))]);
    let writer = |c: &Context| {
        VaultFile::parse(&vault_bytes(c))
            .unwrap()
            .header()
            .writer
            .clone()
    };
    assert_eq!(writer(&ctx), VAULT_WRITER);
    let desktop = ctx
        .clone()
        .with_vault_access(Arc::new(Desktop(made.access())));
    let s = desktop.secrets();
    let key = s.prepare_write().unwrap();
    let held = StoreLock::exclusive(&desktop.store()).unwrap();
    s.put_token(&key, &held, "prod", &SecretString::new(TOKEN_B))
        .unwrap();
    drop(held);
    assert_eq!(writer(&desktop), "apprafter-desktop 9.9.9");
}

/// T41, critic G3: a write prepared for one vault is refused once the store was locked again
/// (a new store id) or put back in files under it.
#[test]
fn a_write_prepared_before_the_lock_changed_is_refused() {
    let (_d, ctx, _made) = locked(&[("prod", Some(TOKEN_A))]);
    let s = ctx.secrets();
    let key = s.prepare_write().unwrap();
    std::fs::remove_file(ctx.config_root().join(VAULT_FILE)).unwrap();
    let _again = locked_store(ctx.config_root(), &[("prod", Some(TOKEN_A))]);
    let held = StoreLock::exclusive(&ctx.store()).unwrap();
    let e = s
        .put_token(&key, &held, "prod", &SecretString::new(TOKEN_B))
        .unwrap_err();
    drop(held);
    assert!(
        matches!(
            &e,
            CliError::StoreChanged {
                prepared: SecretsModeKind::Locked,
                now: SecretsModeKind::Locked,
                ..
            }
        ),
        "{e:?}"
    );
    std::fs::remove_file(ctx.config_root().join(VAULT_FILE)).unwrap();
    lock_state(&ctx, SecretsMode::Files, None);
    let held = StoreLock::exclusive(&ctx.store()).unwrap();
    let e = s
        .put_token(&key, &held, "prod", &SecretString::new(TOKEN_B))
        .unwrap_err();
    drop(held);
    assert!(
        matches!(
            &e,
            CliError::StoreChanged {
                prepared: SecretsModeKind::Locked,
                now: SecretsModeKind::Files,
                ..
            }
        ),
        "{e:?}"
    );
}

/// T41, T43: a rename puts the new entry (`copy_token`), the caller moves the directories,
/// then the old entry goes (`rename_token`) — the store reads at every step, so a crash between
/// them leaves both names, harmless — and a vault an older AppRafter left with only the new
/// name's entry (it renamed the directories alone) is left as it is; remove deletes the entry
/// once.
#[test]
fn remove_and_rename_move_the_vault_entries_and_tolerate_an_older_rename() {
    let (_d, ctx, made) = locked(&[("prod", Some(TOKEN_A)), ("staging", Some(TOKEN_B))]);
    let s = ctx.secrets();
    let key = s.prepare_write().unwrap();
    let held = StoreLock::exclusive(&ctx.store()).unwrap();
    s.copy_token(&key, &held, "prod", "eu").unwrap();
    assert_eq!(entry(&ctx, &made, "eu").as_deref(), Some(TOKEN_A));
    assert_eq!(
        s.stored_token("prod").unwrap().unwrap().expose(),
        TOKEN_A,
        "a crash here: prod reads"
    );
    let copied = vault_bytes(&ctx);
    s.copy_token(&key, &held, "prod", "eu").unwrap();
    assert_eq!(
        vault_bytes(&ctx),
        copied,
        "copied already: a re-run writes nothing"
    );
    cli_core::rename_target(&ctx.store(), "prod", "eu").unwrap();
    assert_eq!(
        s.stored_token("eu").unwrap().unwrap().expose(),
        TOKEN_A,
        "a crash here: eu reads"
    );
    s.rename_token(&key, &held, "prod", "eu").unwrap();
    assert_eq!(s.stored_token("eu").unwrap().unwrap().expose(), TOKEN_A);
    assert_eq!(entry(&ctx, &made, "prod"), None);
    let before = vault_bytes(&ctx);
    s.copy_token(&key, &held, "prod", "eu").unwrap();
    s.rename_token(&key, &held, "prod", "eu").unwrap();
    assert_eq!(
        vault_bytes(&ctx),
        before,
        "already under the new name: nothing is written"
    );
    assert!(s.remove_token(&key, &held, "staging").unwrap());
    assert!(
        !s.remove_token(&key, &held, "staging").unwrap(),
        "nothing left to remove"
    );
    drop(held);
    assert!(matches!(
        s.stored_token("staging"),
        Err(CliError::TokenMissingFromVault { .. })
    ));
}

/// T43, §3.12: renaming onto a name an older AppRafter removed — its directory gone, its vault
/// entry left — replaces the leftover: never "the new name already has entries", never a
/// damaged vault.
#[test]
fn a_rename_onto_a_name_an_older_apprafter_removed_replaces_its_leftover() {
    let (_d, ctx, made) = locked(&[("prod", Some(TOKEN_A)), ("eu", Some(TOKEN_B))]);
    std::fs::remove_dir_all(ctx.store().target_dir("eu")).unwrap();
    let s = ctx.secrets();
    let key = s.prepare_write().unwrap();
    let held = StoreLock::exclusive(&ctx.store()).unwrap();
    s.copy_token(&key, &held, "prod", "eu").unwrap();
    cli_core::rename_target(&ctx.store(), "prod", "eu").unwrap();
    s.rename_token(&key, &held, "prod", "eu").unwrap();
    drop(held);
    assert_eq!(s.stored_token("eu").unwrap().unwrap().expose(), TOKEN_A);
    assert_eq!(entry(&ctx, &made, "prod"), None);
}

/// In files, remove and rename are the caller's directory moves: nothing for the store to do.
#[test]
fn in_files_remove_and_rename_leave_the_files_to_the_caller() {
    let (_d, ctx) = store(&["prod"], None);
    let s = ctx.secrets();
    let key = s.prepare_write().unwrap();
    let held = StoreLock::exclusive(&ctx.store()).unwrap();
    let before = std::fs::read(s.credentials_file("prod")).unwrap();
    assert!(!s.remove_token(&key, &held, "prod").unwrap());
    s.copy_token(&key, &held, "prod", "eu").unwrap();
    s.rename_token(&key, &held, "prod", "eu").unwrap();
    drop(held);
    assert_eq!(std::fs::read(s.credentials_file("prod")).unwrap(), before);
    assert!(!s.credentials_file("eu").exists());
}

/// The test store d4a-d's spawned tests open: one recovery-key slot, its key as shown opens it,
/// `store.yaml` mirrors it.
#[test]
fn the_test_store_opens_with_its_recovery_key() {
    let (_d, ctx, made) = locked(&[("prod", Some(TOKEN_A))]);
    let bytes = vault_bytes(&ctx);
    let parsed = VaultFile::parse(&bytes).unwrap();
    assert_eq!(parsed.header().slots.len(), 1);
    assert_eq!(parsed.header().store_id, made.store_id.as_str());
    let key = RecoveryKey::parse(made.recovery_key().expose()).unwrap();
    let opened = parsed
        .open(&SlotSecret::RecoveryKey(key), KdfPolicy::active())
        .unwrap();
    assert_eq!(
        opened.payload().hetzner_token("prod").unwrap().expose(),
        TOKEN_A
    );
    let file = read_store_file(ctx.config_root()).unwrap().unwrap();
    assert_eq!(file.id.as_ref(), Some(&made.store_id));
    assert_eq!(
        file.slots,
        vec![SlotInfo {
            kind: LockSlotKind::RecoveryKey,
            label: "recovery key".into()
        }]
    );
}

/// Rule 9: no Debug output shows the data key or the recovery key.
#[test]
fn no_key_shows_in_a_debug_output() {
    let (_d, ctx, made) = locked(&[("prod", Some(TOKEN_A))]);
    let hex: String = made
        .data_key()
        .expose()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let groups = made
        .recovery_key()
        .expose()
        .lines()
        .nth(1)
        .unwrap()
        .trim()
        .to_string();
    let session = KeySession::new(
        made.data_key().clone(),
        made.vault_id,
        ctx.config_root().to_path_buf(),
    );
    for shown in [
        format!("{session:?}"),
        format!(
            "{:?}",
            FixedVaultAccess::new(made.data_key().clone(), made.vault_id)
        ),
        format!("{made:?}"),
        format!("{:?}", ctx.secrets().prepare_write().unwrap()),
        format!("{:?}", ctx.secrets().cache_key("prod").unwrap()),
    ] {
        assert!(!shown.contains(&hex) && !shown.contains(&groups), "{shown}");
    }
}

/// T41: a rename on a locked store moves the target's vault entry with its directories.
#[test]
fn a_rename_on_a_locked_store_moves_its_vault_entry() {
    let (_d, ctx, made) = locked(&[("prod", Some(TOKEN_A))]);
    let from = TargetRef::named(&ctx, "prod").unwrap();
    let plan = crate::target::plan_rename(&ctx, &from, "staging").unwrap();
    crate::target::execute_rename(
        &ctx,
        plan,
        &crate::NullReporter,
        &crate::CancellationToken::new(),
    )
    .unwrap();
    assert_eq!(entry(&ctx, &made, "staging").as_deref(), Some(TOKEN_A));
    assert_eq!(entry(&ctx, &made, "prod"), None);
    assert_eq!(
        ctx.secrets()
            .stored_token("staging")
            .unwrap()
            .unwrap()
            .expose(),
        TOKEN_A
    );
}

/// T41: without the store's key a rename refuses before it moves anything.
#[test]
fn a_rename_on_a_locked_store_without_its_key_moves_nothing() {
    let (_d, ctx, made) = locked(&[("prod", Some(TOKEN_A))]);
    let bare = without_access(&ctx);
    let from = TargetRef::named(&bare, "prod").unwrap();
    let plan = crate::target::plan_rename(&bare, &from, "staging").unwrap();
    let e = crate::target::execute_rename(
        &bare,
        plan,
        &crate::NullReporter,
        &crate::CancellationToken::new(),
    )
    .unwrap_err();
    assert!(
        matches!(&e, CoreError::Cli(CliError::StoreLocked { .. })),
        "{e:?}"
    );
    assert!(ctx.store().target_dir("prod").exists());
    assert!(!ctx.store().target_dir("staging").exists());
    assert_eq!(entry(&ctx, &made, "prod").as_deref(), Some(TOKEN_A));
}

/// T41: a remove on a locked store deletes the target's vault entry after its directories.
#[test]
fn a_remove_on_a_locked_store_drops_its_vault_entry() {
    let (_d, ctx, made) = locked(&[("prod", Some(TOKEN_A)), ("staging", Some(TOKEN_B))]);
    let target = TargetRef::named(&ctx, "prod").unwrap();
    let plan = crate::target::plan_remove(&ctx, &target).unwrap();
    crate::target::execute_remove(
        &ctx,
        plan,
        &crate::NullReporter,
        &crate::CancellationToken::new(),
    )
    .unwrap();
    assert!(!ctx.store().target_dir("prod").exists());
    assert_eq!(entry(&ctx, &made, "prod"), None);
    assert_eq!(entry(&ctx, &made, "staging").as_deref(), Some(TOKEN_B));
}

/// T41: without the store's key a remove refuses before it deletes anything.
#[test]
fn a_remove_on_a_locked_store_without_its_key_deletes_nothing() {
    let (_d, ctx, made) = locked(&[("prod", Some(TOKEN_A))]);
    let bare = without_access(&ctx);
    let target = TargetRef::named(&bare, "prod").unwrap();
    let plan = crate::target::plan_remove(&bare, &target).unwrap();
    assert!(matches!(
        crate::target::execute_remove(
            &bare,
            plan,
            &crate::NullReporter,
            &crate::CancellationToken::new()
        )
        .unwrap_err(),
        CoreError::Cli(CliError::StoreLocked { .. })
    ));
    assert!(ctx.store().target_dir("prod").exists());
    assert_eq!(entry(&ctx, &made, "prod").as_deref(), Some(TOKEN_A));
}

/// A store in files with `prod` provisioned (no cache yet) and its context.
fn provisioned_in_files() -> (tempfile::TempDir, Context, StatePaths) {
    let (dir, ctx) = store(&["prod"], Some("prod"));
    let paths = StatePaths::for_active_target(&ctx.store(), "prod");
    State {
        hetzner_cloud: Some(hetzner(None, None)),
        ..Default::default()
    }
    .save(&paths)
    .unwrap();
    (dir, ctx, paths)
}

fn held(ctx: &Context) -> StoreLock {
    StoreLock::exclusive(&ctx.store()).unwrap()
}

/// A client access that records what it is asked to remember (D.4a: `remember_cache`).
#[derive(Debug)]
struct Remembering {
    inner: Arc<dyn VaultAccess>,
    kept: std::sync::Mutex<Vec<(String, String)>>,
}

impl VaultAccess for Remembering {
    fn session(&self, req: &VaultRequest<'_>) -> cli_core::Result<Arc<dyn VaultSession>> {
        self.inner.session(req)
    }
    fn write_key(&self, req: &VaultRequest<'_>) -> cli_core::Result<KeySession> {
        self.inner.write_key(req)
    }
    fn remember_cache(&self, armored: &str, plaintext: &str) {
        self.kept
            .lock()
            .unwrap()
            .push((armored.to_string(), plaintext.to_string()));
    }
}

/// In files: sealed to the shared key, the legacy plaintext slot cleared, the other slot kept
/// as another writer left it under the lock.
#[test]
fn a_cache_write_in_files_seals_to_the_shared_key_and_keeps_the_other_slot() {
    let (_d, ctx, paths) = provisioned_in_files();
    let shared = load_or_create_identity(ctx.age_key_path()).unwrap();
    let s = ctx.secrets();
    let new = s
        .new_cache("prod", CachedSecret::Kubeconfig, false)
        .unwrap();
    // Another writer, between the key and the lock: its slot must stay. F13: the kubeconfig's
    // record from a lock this store had once goes with the slot it replaces; the other slot's
    // record stays with it.
    let pw = encrypt_for_recipient("pw", &shared.to_public()).unwrap();
    State {
        hetzner_cloud: Some(HetznerCloudState {
            argocd_admin_password_age: Some(pw.clone()),
            argocd_admin_password_sealed_to: Some(vault_record("0123456789abcdef")),
            kubeconfig_yaml: Some("stale".into()),
            kubeconfig_sealed_to: Some(vault_record("0123456789abcdef")),
            ..hetzner(None, None)
        }),
        ..Default::default()
    }
    .save(&paths)
    .unwrap();
    let written = s
        .write_cache(&held(&ctx), &paths, new, YAML, false)
        .unwrap();
    assert!(!written.created_key);
    let h = State::load_or_default(&paths)
        .unwrap()
        .hetzner_cloud
        .unwrap();
    assert_eq!(
        h.kubeconfig_sealed_to, None,
        "the shared key records nothing"
    );
    assert_eq!(
        h.argocd_admin_password_sealed_to,
        Some(vault_record("0123456789abcdef")),
        "the other slot's record stays with it"
    );
    assert_eq!(h.argocd_admin_password_age.as_deref(), Some(pw.as_str()));
    assert!(h.kubeconfig_yaml.is_none(), "the plaintext slot is cleared");
    assert_eq!(
        s.cached_kubeconfig(&h, "prod").unwrap().unwrap().as_str(),
        YAML
    );
}

/// A key is created only where the caller allows it (a first use, or an agreed replacement).
#[test]
fn a_shared_key_is_created_only_when_allowed() {
    let (_d, ctx, paths) = provisioned_in_files();
    let s = ctx.secrets();
    assert!(matches!(
        s.new_cache("prod", CachedSecret::Kubeconfig, false)
            .unwrap_err(),
        CliError::AgeKeyMissing { .. }
    ));
    assert!(!ctx.age_key_path().exists());
    let new = s.new_cache("prod", CachedSecret::Kubeconfig, true).unwrap();
    assert!(ctx.age_key_path().exists());
    assert!(
        s.write_cache(&held(&ctx), &paths, new, YAML, false)
            .unwrap()
            .created_key
    );
}

/// F13, B86: a cache key says what a cache sealed to it records — the store vault its
/// identity is in, by the store's id and the vault's — and nothing for the shared age key.
#[test]
fn a_cache_key_records_the_vault_its_identity_is_in() {
    let (_d, ctx, made) = locked(&[("prod", Some(TOKEN_A))]);
    assert_eq!(
        ctx.secrets().cache_key("prod").unwrap().record().unwrap(),
        Some(cli_state::SealedTo::StoreVault {
            store_id: made.store_id.as_str().to_string(),
            vault_id: Some(made.vault_id.to_string()),
        })
    );
    let (_f, files, _paths) = provisioned_in_files();
    load_or_create_identity(files.age_key_path()).unwrap();
    assert_eq!(
        files.secrets().cache_key("prod").unwrap().record().unwrap(),
        None
    );
}

/// c2's hand-off: on a locked store the cache is sealed to the store's own key — a shared key
/// is never created — and this client keeps the plaintext for the rest of the command.
#[test]
fn a_locked_store_seals_to_its_own_key_and_remembers_the_plaintext() {
    let (dir, ctx, made) = locked(&[("prod", Some(TOKEN_A))]);
    let remembering = Arc::new(Remembering {
        inner: ctx.vault_access().clone(),
        kept: std::sync::Mutex::new(Vec::new()),
    });
    let ctx = ctx.with_vault_access(remembering.clone());
    let paths = StatePaths::for_active_target(&ctx.store(), "prod");
    State {
        hetzner_cloud: Some(hetzner(None, None)),
        ..Default::default()
    }
    .save(&paths)
    .unwrap();
    let s = ctx.secrets();
    let new = s.new_cache("prod", CachedSecret::Kubeconfig, true).unwrap();
    let written = s
        .write_cache(&held(&ctx), &paths, new, YAML, false)
        .unwrap();
    assert!(!written.created_key);
    assert!(
        !ctx.age_key_path().exists(),
        "no shared key for a locked store"
    );
    let h = State::load_or_default(&paths)
        .unwrap()
        .hetzner_cloud
        .unwrap();
    assert_eq!(
        s.cached_kubeconfig(&h, "prod").unwrap().unwrap().as_str(),
        YAML
    );
    let kept = remembering.kept.lock().unwrap().clone();
    assert_eq!(kept.len(), 1);
    assert_eq!(kept[0].0.as_str(), h.kubeconfig_age.as_deref().unwrap());
    assert_eq!(kept[0].1, YAML);
    // F13, B86: sealed to this store's vault, and recorded so, with the vault's id.
    assert_eq!(
        h.kubeconfig_sealed_to,
        Some(cli_state::SealedTo::StoreVault {
            store_id: made.store_id.as_str().to_string(),
            vault_id: Some(made.vault_id.to_string()),
        })
    );
    assert_eq!(h.argocd_admin_password_sealed_to, None);
    drop(dir);
}

/// D.4a: a cache write whose store was locked (or unlocked) after its key was settled writes
/// nothing (`store_changed`).
#[test]
fn a_cache_write_after_the_lock_state_changed_writes_nothing() {
    let (_d, ctx, paths) = provisioned_in_files();
    load_or_create_identity(ctx.age_key_path()).unwrap();
    let s = ctx.secrets();
    let new = s
        .new_cache("prod", CachedSecret::Kubeconfig, false)
        .unwrap();
    lock_state(&ctx, SecretsMode::Locked, Some(ID));
    assert!(matches!(
        s.write_cache(&held(&ctx), &paths, new, YAML, false)
            .unwrap_err(),
        CliError::StoreChanged { .. }
    ));
    let h = State::load_or_default(&paths)
        .unwrap()
        .hetzner_cloud
        .unwrap();
    assert!(h.kubeconfig_age.is_none());
}

/// T28: a locked store's cache write needs the held write lock.
#[test]
fn a_locked_cache_write_needs_the_held_lock() {
    let (_d, ctx, _made) = locked(&[("prod", Some(TOKEN_A))]);
    let paths = StatePaths::for_active_target(&ctx.store(), "prod");
    State {
        hetzner_cloud: Some(hetzner(None, None)),
        ..Default::default()
    }
    .save(&paths)
    .unwrap();
    let s = ctx.secrets();
    let new = s
        .new_cache("prod", CachedSecret::Kubeconfig, false)
        .unwrap();
    assert!(matches!(
        s.write_cache(&StoreLock::unheld(), &paths, new, YAML, false)
            .unwrap_err(),
        CliError::VaultNeedsWriteLock { .. }
    ));
}

/// T39 (critic finding 6): on a locked store a cache write drops the target's other cached
/// secret when the store's key cannot open it (an older AppRafter rewrote it under the shared
/// key, T43) — judged before the lock; one the key opens stays.
#[test]
fn a_locked_refresh_drops_a_password_cache_its_key_cannot_open() {
    for foreign in [true, false] {
        let (dir, ctx, made) = locked(&[("prod", Some(TOKEN_A))]);
        let paths = StatePaths::for_active_target(&ctx.store(), "prod");
        let to = if foreign {
            Identity::generate().to_public()
        } else {
            made.recipient().clone()
        };
        State {
            hetzner_cloud: Some(HetznerCloudState {
                argocd_admin_password_age: Some(encrypt_for_recipient("pw", &to).unwrap()),
                argocd_admin_password_sealed_to: Some(vault_record(made.store_id.as_str())),
                ..hetzner(None, None)
            }),
            ..Default::default()
        }
        .save(&paths)
        .unwrap();
        let s = ctx.secrets();
        let new = s
            .new_cache("prod", CachedSecret::Kubeconfig, false)
            .unwrap();
        s.write_cache(&held(&ctx), &paths, new, YAML, false)
            .unwrap();
        let h = State::load_or_default(&paths)
            .unwrap()
            .hetzner_cloud
            .unwrap();
        assert_eq!(
            h.argocd_admin_password_age.is_none(),
            foreign,
            "foreign: {foreign}"
        );
        // F13: a dropped slot takes its record with it; a kept one keeps it.
        assert_eq!(
            h.argocd_admin_password_sealed_to.is_none(),
            foreign,
            "foreign: {foreign}"
        );
        assert_eq!(
            s.cached_kubeconfig(&h, "prod").unwrap().unwrap().as_str(),
            YAML
        );
        drop(dir);
    }
}

/// WI-457's rule, moved: after a replaced key, the target's other cache the new key cannot
/// open is dropped; without one it stays.
#[test]
fn a_replaced_key_drops_the_other_cache_it_cannot_open() {
    for replaced in [true, false] {
        let (_d, ctx, paths) = provisioned_in_files();
        let lost = Identity::generate();
        State {
            hetzner_cloud: Some(HetznerCloudState {
                argocd_admin_password_age: Some(
                    encrypt_for_recipient("pw", &lost.to_public()).unwrap(),
                ),
                // F13: sealed to a vault no longer here (`#locked-store-lost`).
                argocd_admin_password_sealed_to: Some(vault_record("0123456789abcdef")),
                ..hetzner(None, None)
            }),
            ..Default::default()
        }
        .save(&paths)
        .unwrap();
        let s = ctx.secrets();
        let new = s.new_cache("prod", CachedSecret::Kubeconfig, true).unwrap();
        s.write_cache(&held(&ctx), &paths, new, YAML, replaced)
            .unwrap();
        let h = State::load_or_default(&paths)
            .unwrap()
            .hetzner_cloud
            .unwrap();
        assert_eq!(
            h.argocd_admin_password_age.is_none(),
            replaced,
            "replaced: {replaced}"
        );
        assert_eq!(
            h.argocd_admin_password_sealed_to.is_none(),
            replaced,
            "the dropped slot's record goes with it: replaced {replaced}"
        );
    }
}

/// D.4a T50 (d4a-e): a key session for one store refuses a vault whose header names another
/// store, before it opens anything, as `vault_unreadable{other_store}` — what a terminal's
/// holder needs, since it reads no vault through the secret store; a session for no store, and
/// one for this store, open it.
#[test]
fn a_key_session_for_a_store_refuses_another_stores_vault() {
    let dir = tempfile::tempdir().unwrap();
    let locked = locked_store(dir.path(), &[("prod", Some(TOKEN_A))]);
    let vault = std::fs::read(dir.path().join(VAULT_FILE)).unwrap();
    let key = || Arc::new(DataKey::from_bytes(locked.data_key().expose()));
    let root = dir.path().to_path_buf();
    let any = KeySession::new(key(), locked.vault_id, root.clone());
    assert_eq!(
        any.hetzner_token(&vault, "prod").unwrap().unwrap().expose(),
        TOKEN_A
    );
    let own = KeySession::for_store(
        key(),
        locked.vault_id,
        root.clone(),
        locked.store_id.to_string(),
    );
    assert_eq!(
        own.hetzner_token(&vault, "prod").unwrap().unwrap().expose(),
        TOKEN_A
    );
    let other = KeySession::for_store(key(), locked.vault_id, root, OTHER.to_string());
    match other.hetzner_token(&vault, "prod") {
        Err(CliError::VaultUnreadable {
            problem: VaultProblem::OtherStore,
            ..
        }) => {}
        other => panic!("{other:?}"),
    }
}

/// T66: `open_token` never asks. With nothing open a locked store's token is `Locked`; through
/// an open session (a key this process holds) it is the token; a target without one is
/// `None` either way; a store in files reads as `stored_token` does.
#[test]
fn open_token_never_asks_and_reads_through_an_open_session_only() {
    let dir = tempfile::tempdir().unwrap();
    let locked = locked_store(dir.path(), &[("prod", Some(TOKEN_A)), ("staging", None)]);
    let ctx = |access: Arc<dyn VaultAccess>| {
        Context::for_desktop(dir.path().to_path_buf(), "http://127.0.0.1:1")
            .with_vault_access(access)
    };
    let closed = ctx(Arc::new(super::testing::NeverAsks)).secrets();
    assert!(matches!(
        closed.open_token("prod").unwrap(),
        OpenToken::Locked
    ));
    assert!(matches!(
        closed.open_token("staging").unwrap(),
        OpenToken::Token(None)
    ));
    let open = ctx(locked.access()).secrets();
    match open.open_token("prod").unwrap() {
        OpenToken::Token(Some(t)) => assert_eq!(t.expose(), TOKEN_A),
        other => panic!("{other:?}"),
    }
    let (_files, files) = store(&["prod"], None);
    match files.secrets().open_token("prod").unwrap() {
        OpenToken::Token(Some(t)) => assert_eq!(t.expose(), TOKEN_A),
        other => panic!("{other:?}"),
    }
}

/// T66, T-lazy-2 (critic-d4a-e findings 5, 23): `open_token` reads the vault before it asks
/// the client anything — a missing vault fails with no question asked — and a session that
/// falls closed under it (a terminal's window that ended between its probe and the item) is
/// `Locked`, never a prompt and never an error.
#[test]
fn open_token_reads_the_vault_first_and_a_window_that_closes_is_locked() {
    #[derive(Debug)]
    struct Closes;
    impl VaultSession for Closes {
        fn hetzner_token(
            &self,
            _: &[u8],
            _: &str,
        ) -> cli_core::Result<Option<crate::SecretString>> {
            Err(CliError::StoreLocked {
                store: "/closed".into(),
                reason: LockedWhy::NoTerminal,
                stopped_before: None,
            })
        }
        fn open_cache(
            &self,
            _: &[u8],
            _: CachedSecret,
            _: &str,
            _: &str,
        ) -> cli_core::Result<crate::Zeroizing<String>> {
            unreachable!("open_token opens no cache")
        }
        fn recipient(&self, _: &[u8]) -> cli_core::Result<cli_core::secrets::Recipient> {
            unreachable!("open_token reads no recipient")
        }
    }
    /// `open_session` answers `Closes` when `.0`, and must not be asked at all otherwise.
    #[derive(Debug)]
    struct Window(bool);
    impl VaultAccess for Window {
        fn session(&self, _: &VaultRequest<'_>) -> cli_core::Result<Arc<dyn VaultSession>> {
            panic!("a diagnostic asked for the vault's key (D.4a T66)")
        }
        fn write_key(&self, _: &VaultRequest<'_>) -> cli_core::Result<KeySession> {
            panic!("a diagnostic asked for a write key (D.4a T66)")
        }
        fn open_session(
            &self,
            _: &VaultRequest<'_>,
        ) -> cli_core::Result<Option<Arc<dyn VaultSession>>> {
            assert!(
                self.0,
                "the client was asked before the vault was read (T-lazy-2)"
            );
            Ok(Some(Arc::new(Closes)))
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let _locked = locked_store(dir.path(), &[("prod", Some(TOKEN_A))]);
    let ctx = |w: Window| {
        Context::for_desktop(dir.path().to_path_buf(), "http://127.0.0.1:1")
            .with_vault_access(Arc::new(w))
    };
    assert!(matches!(
        ctx(Window(true)).secrets().open_token("prod").unwrap(),
        OpenToken::Locked
    ));
    std::fs::remove_file(dir.path().join(VAULT_FILE)).unwrap();
    match ctx(Window(false)).secrets().open_token("prod") {
        Err(CliError::VaultUnreadable {
            problem: VaultProblem::Missing,
            ..
        }) => {}
        other => panic!("{other:?}"),
    }
}

/// WI-487: a cache write goes through `State::update` — the state read again while the store
/// lock is held — and keeps every field it does not own: the provider's objects `apply`
/// recorded, the region `init` wrote.
#[test]
fn a_cache_write_reads_the_state_again_under_the_lock_and_keeps_the_rest() {
    let (_d, ctx, paths) = provisioned_in_files();
    let s = ctx.secrets();
    let new = s.new_cache("prod", CachedSecret::Kubeconfig, true).unwrap();
    // Written by `apply` and `init` after the key was settled, before the lock.
    State {
        region: Some("fsn1".into()),
        hetzner_cloud: Some(HetznerCloudState {
            server_type: Some("cx22".into()),
            ssh_key_ids: vec![7],
            network_id: Some(100),
            firewall_id: Some(200),
            floating_ip_ids: vec![300],
            ..hetzner(None, None)
        }),
        ..Default::default()
    }
    .save(&paths)
    .unwrap();
    let at = LockAtRereads::arm(&ctx.store());
    let lock = held(&ctx);
    s.write_cache(&lock, &paths, new, YAML, false).unwrap();
    drop(lock);
    assert_eq!(at.held(), vec![true], "one re-read, under the lock");
    let after = State::load_or_default(&paths).unwrap();
    assert_eq!(after.region.as_deref(), Some("fsn1"));
    let h = after.hetzner_cloud.unwrap();
    assert_eq!(
        (
            h.server_type.as_deref(),
            h.ssh_key_ids,
            h.network_id,
            h.firewall_id,
            h.floating_ip_ids
        ),
        (Some("cx22"), vec![7], Some(100), Some(200), vec![300])
    );
    assert!(h.kubeconfig_age.is_some(), "the cache was written");
}
