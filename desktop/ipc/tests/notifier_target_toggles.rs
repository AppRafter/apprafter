// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! WI-792: the per-store target-toggle store's own integration tests,
//! over the ACTUAL owned filesystem only. The accepted WI-791 harness is
//! mounted whole as a PUBLIC child module — its one hundred sixteen
//! existing tests ride along and stay distinguishable because every test
//! this file adds is named `toggle_*` — and the new production leaf is
//! mounted the same way production wiring will mount it: its
//! `super::inbox` sibling route lands on this file's root re-export.
//!
//! Fixtures are owned: hostile file shapes are installed as declared
//! literal JSON texts at strict owner-only protection through the
//! accepted durable helper, never through a serde round-trip of the
//! value under test, and bytes are compared before and after every
//! refused call. Missing and unreadable states are exercised on real
//! paths; the Unix-only mode, symlink and directory-sync parts are
//! guarded so the common tests stay portable. Foreign ownership uses the
//! existing `owner_only::pretend` seam on owned paths only; no wall
//! clock, live cluster, credential, host account or system path is read,
//! no Cyrillic appears anywhere, and the native rename hook (j2), the
//! writer lock (B97) and the reach collapse (B89) are NOT claimed here.

#[path = "notifier_inbox_store.rs"]
pub mod inbox_harness;

// The mounted leaf's `super::inbox` sibling route lands HERE.
pub use inbox_harness::inbox;

#[path = "../../src-tauri/src/notifier/target_toggles.rs"]
pub mod target_toggles;

#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use cli_core::{fsutil, owner_only};

use inbox::{InboxError, StoreKey};
use target_toggles::{RenameOutcome, TargetToggleStore, ToggleAvailability};

/// The first store's validated key bytes (ASCII lower hex).
const KEY_A: [u8; 16] = *b"0123456789abcdef";
/// The second store's validated key bytes.
const KEY_B: [u8; 16] = *b"fedcba9876543210";

/// The first store's validated key.
fn key_a() -> StoreKey {
    key_of(&KEY_A)
}

/// The second store's validated key.
fn key_b() -> StoreKey {
    key_of(&KEY_B)
}

fn key_of(bytes: &[u8; 16]) -> StoreKey {
    StoreKey::from_bytes(bytes).expect("a declared ASCII lower-hex key")
}

/// An owned fixture root, made through the existing owner-only helper:
/// owner-only from its creation on every platform.
fn owned_root() -> owner_only::TempDir {
    owner_only::temp_dir("apprafter-wi792-").expect("an owned fixture root")
}

/// The toggle file's exact path for the key (the documented layout).
fn file_of(root: &Path, hex: &str) -> PathBuf {
    root.join("notifier").join(format!("targets-{hex}.json"))
}

/// The toggle file's bytes, read test-side.
fn file_bytes(root: &Path, hex: &str) -> Vec<u8> {
    std::fs::read(file_of(root, hex)).expect("the owned toggle file exists")
}

/// Installs a declared fixture file at strict owner-only protection (an
/// owner-only notifier child made through the existing helper, the bytes
/// through the accepted durable helper), returning the exact bytes.
fn install_fixture(root: &Path, hex: &str, fixture: &str) -> Vec<u8> {
    let path = file_of(root, hex);
    let parent = path.parent().expect("the file has a parent");
    match owner_only::create_dir(parent) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(e) => panic!("the owned notifier folder: {e}"),
    }
    fsutil::atomic_replace(&path, fixture.as_bytes(), ".targets", None)
        .expect("the declared fixture is written");
    fixture.as_bytes().to_vec()
}

/// Structural counterfactuals have valid JSON and a working positive
/// base in this same owned file. Malformed-byte cases use install_fixture
/// directly instead; neither helper normalizes the original SUT bytes.
fn install_structural_fixture(root: &Path, hex: &str, fixture: &str) -> Vec<u8> {
    let _: serde_json::Value =
        serde_json::from_str(fixture).expect("the structural fixture must be valid JSON");
    let key = StoreKey::from_bytes(hex.as_bytes().try_into().expect("a 16-byte fixture key"))
        .expect("the fixture key is lower hex");
    install_fixture(root, hex, &frame(hex, &[row_text("alpha", Some(7), true)]));
    let base = TargetToggleStore::new(root, key).snapshot();
    assert_eq!(base.availability(), ToggleAvailability::Loaded);
    assert!(base.enabled("alpha", Some(7)), "the positive base is on");
    install_fixture(root, hex, fixture)
}

/// The file's permission mode (Unix-specific guard territory).
#[cfg(unix)]
fn mode_of(path: &Path) -> u32 {
    std::fs::metadata(path)
        .expect("the path exists")
        .permissions()
        .mode()
        & 0o777
}

/// One fixture row's ORIGINAL text from explicit scalar inputs, not a
/// production DTO: exact escaped name, required-nullable hint and flag.
fn row_text(name: &str, server_id: Option<u64>, enabled: bool) -> String {
    let name = serde_json::to_string(name).expect("the fixture name escapes");
    let id = match server_id {
        Some(id) => id.to_string(),
        None => "null".to_string(),
    };
    format!(r#"{{"name":{name},"serverId":{id},"enabled":{enabled}}}"#)
}

/// A declared V1 frame over the given ORIGINAL row texts, each carried
/// the way the file format stores them: JSON strings preserving each
/// original row text, including quotes, backslashes and newlines.
fn frame(store_key: &str, rows: &[String]) -> String {
    let key = serde_json::to_string(store_key).expect("the fixture store key escapes");
    let texts = serde_json::to_string(rows).expect("the original row texts escape as strings");
    format!(r#"{{"version":1,"storeKey":{key},"targets":{texts}}}"#)
}

// ── 1: missing states default on, and no read creates anything ─────────

/// A fresh confidential root with neither notifier child nor file: every
/// target answers ON with the explicit Missing availability and no
/// settings-unreadable marker, and the snapshot created nothing.
#[test]
fn toggle_missing_notifier_and_file_defaults_on_without_creating() {
    let dir = owned_root();
    let store = TargetToggleStore::new(dir.path(), key_a());
    let snap = store.snapshot();
    assert_eq!(snap.availability(), ToggleAvailability::Missing);
    assert!(!snap.settings_unreadable());
    assert!(snap.enabled("anything", None), "defaults on");
    assert!(snap.enabled("anything", Some(9)), "defaults on");
    assert!(
        !dir.path().join("notifier").exists(),
        "a snapshot need not create anything"
    );
}

/// A missing FILE under an existing confidential notifier child is the
/// same legitimate Missing state, and an ordinary set then works.
#[test]
fn toggle_missing_file_under_existing_notifier_defaults_on() {
    let dir = owned_root();
    owner_only::create_dir(&dir.path().join("notifier")).expect("the owned child");
    let store = TargetToggleStore::new(dir.path(), key_a());
    let snap = store.snapshot();
    assert_eq!(snap.availability(), ToggleAvailability::Missing);
    assert!(snap.enabled("seed", Some(1)));
    store
        .set_target("seed", Some(1), false)
        .expect("the set writes into the existing child");
    assert_eq!(store.snapshot().availability(), ToggleAvailability::Loaded);
    assert!(!store.snapshot().enabled("seed", Some(1)));
}

/// An explicit empty `targets` array decodes as the Loaded no-preference
/// store: everything on, nothing unreadable.
#[test]
fn toggle_loaded_empty_file_answers_on() {
    let dir = owned_root();
    let key = key_a();
    install_fixture(dir.path(), key.hex(), &frame(key.hex(), &[]));
    let store = TargetToggleStore::new(dir.path(), key);
    let snap = store.snapshot();
    assert_eq!(snap.availability(), ToggleAvailability::Loaded);
    assert!(!snap.settings_unreadable());
    assert!(snap.enabled("any", None));
    assert!(snap.enabled("any", Some(7)));
}

// ── 2: the strict positive base and the structural refusals ───────────

/// The otherwise-valid full base: exact rows answer their flags, an
/// unmatched name falls back only to a saved OFF hint, and a different
/// id stays on.
#[test]
fn toggle_valid_full_file_loads_and_resolves() {
    let dir = owned_root();
    let key = key_a();
    install_fixture(
        dir.path(),
        key.hex(),
        &frame(
            key.hex(),
            &[
                row_text("alpha", Some(7), true),
                row_text("beta", Some(9), false),
            ],
        ),
    );
    let store = TargetToggleStore::new(dir.path(), key.clone());
    let snap = store.snapshot();
    assert_eq!(snap.availability(), ToggleAvailability::Loaded);
    assert!(snap.enabled("alpha", Some(7)), "the exact row");
    assert!(snap.enabled("alpha", Some(9)), "exact name wins over hint");
    assert!(snap.enabled("alpha", None), "exact name wins over none");
    assert!(!snap.enabled("beta", Some(9)));
    assert!(!snap.enabled("beta", None), "exact name wins over none");
    assert!(snap.enabled("gamma", None), "unlisted defaults on");
    assert!(snap.enabled("gamma", Some(8)), "no matching saved OFF hint");
    assert!(!snap.enabled("gamma", Some(9)), "beta's OFF hint fallback");
}

/// Literal malformed bytes turn EVERY target off — including a prefix
/// row explicitly ON and a name never listed — with the coded cause and
/// no error marker leak, after the same root proved a Loaded base first.
#[test]
fn toggle_malformed_bytes_all_off_no_prefix_on() {
    let dir = owned_root();
    let key = key_a();
    install_fixture(
        dir.path(),
        key.hex(),
        &frame(key.hex(), &[row_text("alpha", Some(7), true)]),
    );
    let store = TargetToggleStore::new(dir.path(), key.clone());
    let snap = store.snapshot();
    assert_eq!(snap.availability(), ToggleAvailability::Loaded);
    assert!(snap.enabled("alpha", Some(7)), "the positive base");

    let before = install_fixture(dir.path(), key.hex(), "{ not json");
    let snap = store.snapshot();
    assert_eq!(
        snap.availability(),
        ToggleAvailability::Unreadable(InboxError::InvalidEncoding)
    );
    assert!(snap.settings_unreadable());
    assert!(!snap.enabled("alpha", Some(7)), "the ON prefix is off");
    assert!(!snap.enabled("unlisted", None), "everything is off");
    assert_eq!(file_bytes(dir.path(), key.hex()), before, "bytes kept");
}

/// Another store's exact key refuses the whole file as StoreMismatch:
/// the bytes are never displayed as this store's.
#[test]
fn toggle_foreign_key_all_off() {
    let dir = owned_root();
    let key = key_a();
    install_structural_fixture(
        dir.path(),
        key.hex(),
        &frame(key_b().hex(), &[row_text("alpha", Some(7), true)]),
    );
    let store = TargetToggleStore::new(dir.path(), key);
    let snap = store.snapshot();
    assert_eq!(
        snap.availability(),
        ToggleAvailability::Unreadable(InboxError::StoreMismatch)
    );
    assert!(snap.settings_unreadable());
    assert!(!snap.enabled("alpha", Some(7)));
}

/// A foreign format version refuses the whole file.
#[test]
fn toggle_unsupported_version_all_off() {
    let dir = owned_root();
    let key = key_a();
    let frame = format!(r#"{{"version":2,"storeKey":"{}","targets":[]}}"#, key.hex());
    install_structural_fixture(dir.path(), key.hex(), &frame);
    let store = TargetToggleStore::new(dir.path(), key);
    let snap = store.snapshot();
    assert_eq!(
        snap.availability(),
        ToggleAvailability::Unreadable(InboxError::UnsupportedVersion)
    );
    assert!(!snap.enabled("alpha", None));
}

/// Duplicate NAME rows are corrupt even though duplicate ids are
/// legitimate aliases: the whole file refuses as invalid state.
#[test]
fn toggle_duplicate_name_rows_all_off() {
    let dir = owned_root();
    let key = key_a();
    install_structural_fixture(
        dir.path(),
        key.hex(),
        &frame(
            key.hex(),
            &[
                row_text("alpha", Some(7), true),
                row_text("alpha", Some(8), false),
            ],
        ),
    );
    let store = TargetToggleStore::new(dir.path(), key);
    let snap = store.snapshot();
    assert_eq!(
        snap.availability(),
        ToggleAvailability::Unreadable(InboxError::InvalidState)
    );
    assert!(!snap.enabled("alpha", Some(7)));
    assert!(!snap.enabled("alpha", Some(8)));
}

/// A row whose required-nullable `serverId` key is MISSING (absent, not
/// null) refuses the whole file.
#[test]
fn toggle_missing_server_id_key_all_off() {
    let dir = owned_root();
    let key = key_a();
    let frame = frame(
        key.hex(),
        &[r#"{"name":"alpha","enabled":true}"#.to_string()],
    );
    install_structural_fixture(dir.path(), key.hex(), &frame);
    let store = TargetToggleStore::new(dir.path(), key);
    let snap = store.snapshot();
    assert_eq!(
        snap.availability(),
        ToggleAvailability::Unreadable(InboxError::InvalidEncoding)
    );
    assert!(!snap.enabled("alpha", Some(7)));
}

/// A wrong-typed `serverId` refuses the whole file.
#[test]
fn toggle_wrong_typed_server_id_all_off() {
    let dir = owned_root();
    let key = key_a();
    for wrong_hint in [r#""7""#, "7.0", "-1", "true", "{}", "[]"] {
        let row = format!(r#"{{"name":"alpha","serverId":{wrong_hint},"enabled":true}}"#);
        let fixture = frame(key.hex(), &[row]);
        let installed = install_structural_fixture(dir.path(), key.hex(), &fixture);
        let store = TargetToggleStore::new(dir.path(), key.clone());
        assert_eq!(
            store.snapshot().availability(),
            ToggleAvailability::Unreadable(InboxError::InvalidEncoding)
        );
        assert_eq!(file_bytes(dir.path(), key.hex()), installed);
    }
}

/// A positional root refuses: serde's alternate struct-array spelling is
/// not a map, and this store never decodes it.
#[test]
fn toggle_positional_root_all_off() {
    let dir = owned_root();
    let key = key_a();
    let targets = serde_json::to_string(&vec![row_text("alpha", Some(7), true)])
        .expect("the otherwise-valid row texts escape");
    let fixture = format!(r#"[1,"{}",{targets}]"#, key.hex());
    let oracle: serde_json::Value =
        serde_json::from_str(&fixture).expect("the full positional root is valid JSON");
    assert_eq!(oracle.as_array().expect("a positional root").len(), 3);
    let installed = install_structural_fixture(dir.path(), key.hex(), &fixture);
    assert_eq!(file_bytes(dir.path(), key.hex()), installed);
    let store = TargetToggleStore::new(dir.path(), key);
    assert_eq!(
        store.snapshot().availability(),
        ToggleAvailability::Unreadable(InboxError::InvalidEncoding)
    );
}

/// A positional row inside an otherwise valid root refuses.
#[test]
fn toggle_positional_row_all_off() {
    let dir = owned_root();
    let key = key_a();
    let row = r#"["alpha",7,true]"#;
    let oracle: serde_json::Value =
        serde_json::from_str(row).expect("the full positional row is valid JSON");
    assert_eq!(oracle.as_array().expect("a positional row").len(), 3);
    install_structural_fixture(dir.path(), key.hex(), &frame(key.hex(), &[row.to_string()]));
    let store = TargetToggleStore::new(dir.path(), key);
    assert_eq!(
        store.snapshot().availability(),
        ToggleAvailability::Unreadable(InboxError::InvalidEncoding)
    );
}

/// An unknown root key refuses, and the actual coded failure echoes
/// neither the unknown key nor its synthetic value anywhere.
#[test]
fn toggle_unknown_root_key_refused_without_echo() {
    const KEY_MARKER: &str = "wi792-unknown-key-marker";
    const MARKER: &str = "wi792-unknown-echo-marker";
    let dir = owned_root();
    let key = key_a();
    let base = frame(key.hex(), &[row_text("alpha", Some(7), true)]);
    let mut fixture_text = base.clone();
    fixture_text.insert_str(
        fixture_text.len() - 1,
        &format!(
            ",{}:{}",
            serde_json::to_string(KEY_MARKER).expect("the synthetic key escapes"),
            serde_json::to_string(MARKER).expect("the synthetic value escapes")
        ),
    );
    let mut fixture: serde_json::Value =
        serde_json::from_str(&fixture_text).expect("the unknown-key fixture is valid JSON");
    assert!(
        fixture["targets"]
            .as_array()
            .expect("the target rows")
            .iter()
            .all(serde_json::Value::is_string),
        "the unknown-key fixture must contain row JSON strings"
    );
    assert_eq!(
        fixture
            .as_object_mut()
            .expect("a named root")
            .remove(KEY_MARKER),
        Some(serde_json::Value::String(MARKER.to_string())),
        "the actual fixture carries the synthetic key and value"
    );
    assert_eq!(
        fixture,
        serde_json::from_str::<serde_json::Value>(&base).expect("the base is valid JSON"),
        "all ordinary fields stay unchanged"
    );
    let installed = install_structural_fixture(dir.path(), key.hex(), &fixture_text);
    let store = TargetToggleStore::new(dir.path(), key.clone());
    let snap = store.snapshot();
    assert_eq!(
        snap.availability(),
        ToggleAvailability::Unreadable(InboxError::InvalidEncoding)
    );
    let rendered = format!("{snap:?}");
    assert!(!rendered.contains(MARKER), "no value echo: {rendered}");
    assert!(!rendered.contains(KEY_MARKER), "no key echo: {rendered}");
    assert_eq!(file_bytes(dir.path(), key.hex()), installed);

    // Every duplicated root field has two otherwise-valid values. Keep
    // the raw duplicate text intact, even though the JSON oracle itself
    // would collapse equal duplicates when parsing it.
    let root_fields = [
        ("version", "1".to_string()),
        (
            "storeKey",
            serde_json::to_string(key.hex()).expect("key JSON"),
        ),
        (
            "targets",
            serde_json::to_string(&vec![row_text("alpha", Some(7), true)])
                .expect("row-text array JSON"),
        ),
    ];
    for (field, value) in root_fields {
        let mut duplicated = base.clone();
        duplicated.insert_str(duplicated.len() - 1, &format!(",\"{field}\":{value}"));
        assert_eq!(duplicated.matches(&format!("\"{field}\":")).count(), 2);
        let installed = install_structural_fixture(dir.path(), key.hex(), &duplicated);
        let snap = store.snapshot();
        assert_eq!(
            snap.availability(),
            ToggleAvailability::Unreadable(InboxError::InvalidEncoding)
        );
        assert!(!snap.enabled("alpha", Some(7)), "no ON prefix");
        assert!(!snap.enabled("unlisted", None), "all targets off");
        assert_eq!(file_bytes(dir.path(), key.hex()), installed);
    }
}

/// Unknown and duplicated fields inside otherwise valid rows refuse
/// the file. The original row text, not the parsed oracle, reaches SUT.
#[test]
fn toggle_unknown_row_field_refused() {
    let dir = owned_root();
    let key = key_a();
    let store = TargetToggleStore::new(dir.path(), key.clone());
    let base = row_text("alpha", Some(7), true);
    for (field, value) in [
        ("extra", "1"),
        ("name", r#""alpha""#),
        ("serverId", "7"),
        ("enabled", "true"),
    ] {
        let mut row = base.clone();
        row.insert_str(row.len() - 1, &format!(",\"{field}\":{value}"));
        let mut oracle: serde_json::Value =
            serde_json::from_str(&row).expect("the row counterfactual is valid JSON");
        if field == "extra" {
            assert_eq!(
                oracle.as_object_mut().expect("a row").remove(field),
                Some(1.into())
            );
        } else {
            assert_eq!(row.matches(&format!("\"{field}\":")).count(), 2);
        }
        assert_eq!(
            oracle,
            serde_json::from_str::<serde_json::Value>(&base).expect("the base row is valid"),
            "all ordinary row values stay unchanged"
        );
        let installed =
            install_structural_fixture(dir.path(), key.hex(), &frame(key.hex(), &[row]));
        let snap = store.snapshot();
        assert_eq!(
            snap.availability(),
            ToggleAvailability::Unreadable(InboxError::InvalidEncoding)
        );
        assert!(!snap.enabled("alpha", Some(7)), "no ON prefix");
        assert!(!snap.enabled("unlisted", None));
        assert_eq!(file_bytes(dir.path(), key.hex()), installed);
    }
}

/// An empty SAVED name is state no store could produce: the coded
/// invalid state, never a row that could match a mutation's emptiness.
#[test]
fn toggle_empty_saved_name_all_off() {
    let dir = owned_root();
    let key = key_a();
    install_structural_fixture(
        dir.path(),
        key.hex(),
        &frame(key.hex(), &[row_text("", None, true)]),
    );
    let store = TargetToggleStore::new(dir.path(), key);
    let snap = store.snapshot();
    assert_eq!(
        snap.availability(),
        ToggleAvailability::Unreadable(InboxError::InvalidState)
    );
    assert!(!snap.enabled("alpha", None));
}

/// A valid ON prefix followed by an invalid row keeps nothing ON: the
/// whole file is unreadable, every target off.
#[test]
fn toggle_invalid_later_row_kills_prefix_on() {
    let dir = owned_root();
    let key = key_a();
    install_structural_fixture(
        dir.path(),
        key.hex(),
        &frame(
            key.hex(),
            &[row_text("alpha", Some(7), true), "not-json".to_string()],
        ),
    );
    let store = TargetToggleStore::new(dir.path(), key);
    let snap = store.snapshot();
    assert_eq!(
        snap.availability(),
        ToggleAvailability::Unreadable(InboxError::InvalidEncoding)
    );
    assert!(!snap.enabled("alpha", Some(7)), "no partial ON prefix");
    assert!(!snap.enabled("unlisted", None));
}

// ── 3: the resolution policy over loaded rows ──────────────────────────

/// The exact-name preference wins whether the current hint changed or is
/// unknown: an explicit OFF never flips because the provisioned id did.
#[test]
fn toggle_exact_name_pref_wins_over_hint_drift() {
    let dir = owned_root();
    let key = key_a();
    install_fixture(
        dir.path(),
        key.hex(),
        &frame(
            key.hex(),
            &[
                row_text("alpha", Some(7), false),
                row_text("on-target", Some(1), true),
            ],
        ),
    );
    let store = TargetToggleStore::new(dir.path(), key);
    assert!(!store.snapshot().enabled("alpha", Some(7)), "saved exact");
    assert!(!store.snapshot().enabled("alpha", Some(9)), "changed id");
    assert!(!store.snapshot().enabled("alpha", None), "unknown id");
    assert!(store.snapshot().enabled("on-target", Some(2)), "ON stays");
    assert!(store.snapshot().enabled("on-target", None));
}

/// Without an exact row, a current known id matching ANY saved OFF hint
/// answers off; an unknown or different id, or no id, stays on.
#[test]
fn toggle_off_hint_fallback_needs_known_match() {
    let dir = owned_root();
    let key = key_a();
    install_fixture(
        dir.path(),
        key.hex(),
        &frame(key.hex(), &[row_text("old", Some(7), false)]),
    );
    let store = TargetToggleStore::new(dir.path(), key);
    assert!(!store.snapshot().enabled("new", Some(7)), "hint fallback");
    assert!(store.snapshot().enabled("new", Some(8)), "different id");
    assert!(store.snapshot().enabled("new", None), "no id, no fallback");
}

/// A saved ON alias never cancels another row's OFF-hint fallback: the
/// fallback stays conservative.
#[test]
fn toggle_on_alias_does_not_cancel_off_fallback() {
    let dir = owned_root();
    let key = key_a();
    install_fixture(
        dir.path(),
        key.hex(),
        &frame(
            key.hex(),
            &[
                row_text("on-alias", Some(7), true),
                row_text("off-alias", Some(7), false),
            ],
        ),
    );
    let store = TargetToggleStore::new(dir.path(), key);
    assert!(!store.snapshot().enabled("current", Some(7)));
}

/// `serverId: null` rows load as legitimate no-hint rows beside hinted
/// ones; the hinted OFF row still answers the fallback for its id.
#[test]
fn toggle_null_server_id_rows_load() {
    let dir = owned_root();
    let key = key_a();
    install_fixture(
        dir.path(),
        key.hex(),
        &frame(
            key.hex(),
            &[
                row_text("plain", None, true),
                row_text("hinted", Some(7), false),
            ],
        ),
    );
    let store = TargetToggleStore::new(dir.path(), key);
    assert!(store.snapshot().enabled("plain", Some(7)));
    assert!(store.snapshot().enabled("plain", None));
    assert!(!store.snapshot().enabled("hinted", Some(7)));
    assert!(!store.snapshot().enabled("other", Some(7)), "fallback");
    assert!(store.snapshot().enabled("other", None));
}

// ── 4: mutations — persistence, no-ops, refusals ───────────────────────

/// A real set writes the deterministic canonical bytes at owner-only
/// protection, sorted by raw name, and a NEW store reloads the same
/// choice statelessly.
#[test]
fn toggle_set_persists_deterministic_bytes_owner_only() {
    let dir = owned_root();
    let key = key_a();
    let store = TargetToggleStore::new(dir.path(), key.clone());
    store
        .set_target("beta", Some(3), false)
        .expect("the first set writes");
    store
        .set_target("alpha", Some(7), true)
        .expect("the second set writes");
    assert_eq!(
        file_bytes(dir.path(), key.hex()),
        br#"{"version":1,"storeKey":"0123456789abcdef","targets":["{\"name\":\"alpha\",\"serverId\":7,\"enabled\":true}","{\"name\":\"beta\",\"serverId\":3,\"enabled\":false}"]}"#,
        "canonical V1 bytes, row texts sorted by raw name"
    );
    #[cfg(unix)]
    {
        assert_eq!(mode_of(dir.path()), 0o700, "the root stayed 0700");
        assert_eq!(
            mode_of(&dir.path().join("notifier")),
            0o700,
            "the notifier child is owner-only"
        );
        assert_eq!(
            mode_of(&file_of(dir.path(), key.hex())),
            0o600,
            "the file is owner-only"
        );
    }
    let reloaded = TargetToggleStore::new(dir.path(), key.clone());
    let snap = reloaded.snapshot();
    assert_eq!(snap.availability(), ToggleAvailability::Loaded);
    assert!(snap.enabled("alpha", Some(7)));
    assert!(!snap.enabled("beta", Some(3)));
}

/// Explicit ON rows persist beside OFF rows even though defaults are on,
/// and an explicit current-name ON overrides an old alias's OFF-hint
/// fallback after the write.
#[test]
fn toggle_set_explicit_on_overrides_old_off_alias() {
    let dir = owned_root();
    let key = key_a();
    install_fixture(
        dir.path(),
        key.hex(),
        &frame(key.hex(), &[row_text("old", Some(7), false)]),
    );
    let store = TargetToggleStore::new(dir.path(), key.clone());
    store
        .set_target("new", Some(7), true)
        .expect("the explicit ON writes");
    let snap = store.snapshot();
    assert!(snap.enabled("new", Some(7)), "the ON override");
    assert!(!snap.enabled("old", Some(7)), "the saved alias row stays");
    let text = String::from_utf8(file_bytes(dir.path(), key.hex())).expect("owned bytes are utf-8");
    assert!(text.contains(r#"\"name\":\"old\""#), "the old row kept");
    assert!(
        text.contains(r#"{\"name\":\"new\",\"serverId\":7,\"enabled\":true}"#),
        "the explicit ON row persisted: {text}"
    );
}

/// A repeated identical set — flag and hint both exact, including a
/// `None` that only keeps the saved hint — is a no-op with unchanged
/// bytes, while a fresh `Some` replaces the hint.
#[test]
fn toggle_set_noop_exact_and_none_keeps_hint_some_replaces() {
    let dir = owned_root();
    let key = key_a();
    let store = TargetToggleStore::new(dir.path(), key.clone());
    store
        .set_target("alpha", Some(7), false)
        .expect("the seed set writes");
    let seeded = file_bytes(dir.path(), key.hex());
    store
        .set_target("alpha", Some(7), false)
        .expect("the identical set is a no-op");
    assert_eq!(
        file_bytes(dir.path(), key.hex()),
        seeded,
        "nothing was rewritten"
    );
    store
        .set_target("alpha", None, false)
        .expect("None keeps the saved hint");
    assert_eq!(file_bytes(dir.path(), key.hex()), seeded, "still a no-op");
    store
        .set_target("alpha", Some(8), false)
        .expect("a fresh id replaces the hint");
    let replaced = file_bytes(dir.path(), key.hex());
    assert_ne!(replaced, seeded, "the hint was rewritten");
    assert!(String::from_utf8(replaced.clone())
        .expect("owned bytes")
        .contains(r#"serverId\":8"#));
    store
        .set_target("alpha", None, false)
        .expect("None keeps the replaced hint");
    assert_eq!(
        file_bytes(dir.path(), key.hex()),
        replaced,
        "no further write"
    );
    assert!(!store.snapshot().enabled("alpha", Some(8)));
}

/// Two stores over the same root are disjoint by key, and bytes swapped
/// across stores refuse as this store's unreadable file — never display
/// another store's rows.
#[test]
fn toggle_two_stores_disjoint_and_swapped_bytes_refuse() {
    let dir = owned_root();
    let key = key_a();
    let other = key_b();
    let store = TargetToggleStore::new(dir.path(), key.clone());
    let foreign = TargetToggleStore::new(dir.path(), other.clone());
    store
        .set_target("alpha", Some(7), false)
        .expect("the first store's row");
    foreign
        .set_target("alpha", Some(7), true)
        .expect("the second store's own row");
    assert!(!store.snapshot().enabled("alpha", Some(7)));
    assert!(foreign.snapshot().enabled("alpha", Some(7)));

    let own = file_bytes(dir.path(), key.hex());
    let swapped = file_bytes(dir.path(), other.hex());
    fsutil::atomic_replace(&file_of(dir.path(), key.hex()), &swapped, ".targets", None)
        .expect("the test swaps its own owned bytes");
    let snap = store.snapshot();
    assert_eq!(
        snap.availability(),
        ToggleAvailability::Unreadable(InboxError::StoreMismatch),
        "the swapped file refuses whole"
    );
    assert!(!snap.enabled("alpha", Some(7)), "never the foreign choice");
    fsutil::atomic_replace(&file_of(dir.path(), key.hex()), &own, ".targets", None)
        .expect("the test restores its own bytes");
    assert!(!store.snapshot().enabled("alpha", Some(7)), "restored");
}

/// Names, flags and ids are stored verbatim: raw unicode, case pairs and
/// a quoted name come back byte-for-byte through a fresh reload.
#[test]
fn toggle_names_flags_and_ids_stay_verbatim() {
    let dir = owned_root();
    let key = key_a();
    let store = TargetToggleStore::new(dir.path(), key.clone());
    store
        .set_target("café", Some(5), false)
        .expect("the unicode name writes");
    store
        .set_target("TARGET", None, true)
        .expect("the upper-case name writes");
    store
        .set_target("target", None, false)
        .expect("the lower-case name writes");
    store
        .set_target("q\"x", Some(1), true)
        .expect("the quoted name writes");
    let text = String::from_utf8(file_bytes(dir.path(), key.hex())).expect("owned bytes are utf-8");
    assert!(text.contains("café"), "raw unicode is not escaped: {text}");
    assert!(
        text.contains(r#"q\\\"x"#),
        "the quote survives both JSON layers: {text}"
    );
    let fresh = TargetToggleStore::new(dir.path(), key);
    let snap = fresh.snapshot();
    assert_eq!(snap.availability(), ToggleAvailability::Loaded);
    assert!(!snap.enabled("café", Some(5)));
    assert!(snap.enabled("TARGET", None), "case-distinct row");
    assert!(!snap.enabled("target", None), "the other case row");
    assert!(snap.enabled("q\"x", Some(1)));
}

/// An existing unreadable file refuses an ordinary set with its bytes
/// unchanged — corrupt bytes are never healed, replaced or reset.
#[test]
fn toggle_set_refuses_unreadable_bytes_unchanged() {
    let dir = owned_root();
    let key = key_a();
    let before = install_fixture(dir.path(), key.hex(), "{ not json");
    let store = TargetToggleStore::new(dir.path(), key.clone());
    let err = store
        .set_target("alpha", Some(7), true)
        .expect_err("a corrupt file refuses the set");
    assert_eq!(err, InboxError::InvalidEncoding, "the coded refusal");
    assert_eq!(
        file_bytes(dir.path(), key.hex()),
        before,
        "bytes unchanged, nothing healed"
    );
    let err = store
        .rename_override("alpha", "other")
        .expect_err("a corrupt file refuses the rename too");
    assert_eq!(err, InboxError::InvalidEncoding);
    assert_eq!(file_bytes(dir.path(), key.hex()), before, "still unchanged");
}

/// A wide file refuses an ordinary set and the read answers all-off,
/// although `is_private` alone would call the file private; narrowing
/// restores the loaded state. (Unix modes; the group lookup is guarded.)
#[cfg(unix)]
#[test]
fn toggle_set_refuses_wide_file_bytes_unchanged() {
    let dir = owned_root();
    let key = key_a();
    let store = TargetToggleStore::new(dir.path(), key.clone());
    store
        .set_target("alpha", Some(7), false)
        .expect("the seed set writes");
    let path = file_of(dir.path(), key.hex());
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644))
        .expect("the test widens the owned file");
    let before = file_bytes(dir.path(), key.hex());
    {
        let _shared_group = owner_only::pretend::group_alone(false);
        let control = owner_only::control(&path).expect("the control reads");
        assert!(
            control.is_private(),
            "the test's premise: is_private says true at 0644"
        );
        let err = store
            .set_target("alpha", Some(7), true)
            .expect_err("a wide file refuses the set");
        assert_eq!(err, InboxError::NotConfidential, "the coded refusal");
        assert_eq!(file_bytes(dir.path(), key.hex()), before, "bytes unchanged");
    }
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))
        .expect("the test restores the mode");
    let snap = store.snapshot();
    assert_eq!(snap.availability(), ToggleAvailability::Loaded);
    assert!(!snap.enabled("alpha", Some(7)));
}

// ── 5: the logical rename ──────────────────────────────────────────────

/// A rename moves the row: flag and known hint preserved, old name gone,
/// and the old name falls back to the default state.
#[test]
fn toggle_rename_moves_flag_and_hint_removes_old() {
    let dir = owned_root();
    let key = key_a();
    let store = TargetToggleStore::new(dir.path(), key.clone());
    store
        .set_target("old", Some(7), false)
        .expect("the seed set writes");
    let outcome = store
        .rename_override("old", "new")
        .expect("the rename writes");
    assert_eq!(outcome, RenameOutcome::Renamed);
    let snap = store.snapshot();
    assert!(!snap.enabled("new", Some(7)), "the OFF moved");
    assert!(snap.enabled("old", Some(8)), "the old name is gone");
    assert!(snap.enabled("old", None), "the old name is gone");
    assert!(
        !snap.enabled("old", Some(7)),
        "the moved row's OFF hint still answers the documented fallback"
    );
    let text = String::from_utf8(file_bytes(dir.path(), key.hex())).expect("owned bytes are utf-8");
    assert!(text.contains(r#"{\"name\":\"new\",\"serverId\":7,\"enabled\":false}"#));
    assert!(!text.contains(r#"\"name\":\"old\""#), "the old row removed");
}

/// A rename without a known id keeps the saved OFF under the new name:
/// the exact-name row still answers off for any later id.
#[test]
fn toggle_rename_without_id_keeps_off() {
    let dir = owned_root();
    let key = key_a();
    let store = TargetToggleStore::new(dir.path(), key.clone());
    store
        .set_target("src", None, false)
        .expect("the seed set writes");
    assert_eq!(
        store
            .rename_override("src", "dst")
            .expect("the rename writes"),
        RenameOutcome::Renamed
    );
    let snap = store.snapshot();
    assert!(!snap.enabled("dst", Some(9)), "the OFF survived");
    assert!(!snap.enabled("dst", None));
    assert!(snap.enabled("src", Some(9)), "the old name is gone");
}

/// Self-renames and absent sources are no-ops with unchanged bytes,
/// missing files rename as a no-op without creating anything, and empty
/// mutation names refuse structurally.
#[test]
fn toggle_rename_self_absent_and_missing_file_noops() {
    let dir = owned_root();
    let key = key_a();
    let store = TargetToggleStore::new(dir.path(), key.clone());
    store
        .set_target("kept", Some(7), false)
        .expect("the seed set writes");
    let seeded = file_bytes(dir.path(), key.hex());
    assert_eq!(
        store.rename_override("kept", "kept").expect("self rename"),
        RenameOutcome::Unchanged
    );
    assert_eq!(file_bytes(dir.path(), key.hex()), seeded, "no rewrite");
    assert_eq!(
        store
            .rename_override("absent", "fresh")
            .expect("absent source"),
        RenameOutcome::Unchanged
    );
    assert_eq!(
        file_bytes(dir.path(), key.hex()),
        seeded,
        "still no rewrite"
    );

    let fresh = owned_root();
    let no_file = TargetToggleStore::new(fresh.path(), key.clone());
    assert_eq!(
        no_file.rename_override("a", "b").expect("nothing exists"),
        RenameOutcome::Unchanged
    );
    assert!(
        !fresh.path().join("notifier").exists(),
        "a no-op rename created nothing"
    );
    let err = store
        .rename_override("", "b")
        .expect_err("an empty source name refuses");
    assert_eq!(err, InboxError::InvalidInput);
    let err = store
        .rename_override("a", "")
        .expect_err("an empty destination name refuses");
    assert_eq!(err, InboxError::InvalidInput);
}

/// A destination that already carries an explicit preference conflicts:
/// the unknown choice is never overwritten and the bytes stay untouched.
#[test]
fn toggle_rename_conflict_bytes_unchanged() {
    let dir = owned_root();
    let key = key_a();
    let store = TargetToggleStore::new(dir.path(), key.clone());
    store
        .set_target("a", Some(7), false)
        .expect("the first row writes");
    store
        .set_target("b", Some(9), true)
        .expect("the second row writes");
    let seeded = file_bytes(dir.path(), key.hex());
    let outcome = store.rename_override("a", "b").expect("the rename answers");
    assert_eq!(outcome, RenameOutcome::RenameConflict);
    assert_eq!(file_bytes(dir.path(), key.hex()), seeded, "no write");
    let snap = store.snapshot();
    assert!(!snap.enabled("a", Some(7)), "the source row untouched");
    assert!(snap.enabled("b", Some(9)), "the destination row untouched");
}

/// A removed trusted ROOT fails the read closed — every target off with
/// the typed missing-root cause — and refuses the mutations; it is never
/// a missing-file default.
#[test]
fn toggle_removed_root_fails_closed_all_off() {
    let dir = owned_root();
    let key = key_a();
    let store = TargetToggleStore::new(dir.path(), key.clone());
    store
        .set_target("alpha", Some(7), false)
        .expect("the seed set writes");
    assert_eq!(store.snapshot().availability(), ToggleAvailability::Loaded);
    std::fs::remove_dir_all(dir.path()).expect("the test removes its own root");
    let snap = store.snapshot();
    assert_eq!(
        snap.availability(),
        ToggleAvailability::Unreadable(InboxError::Io(std::io::ErrorKind::NotFound))
    );
    assert!(snap.settings_unreadable());
    assert!(!snap.enabled("alpha", Some(7)));
    let err = store
        .set_target("alpha", Some(7), true)
        .expect_err("a removed root refuses the set");
    assert!(
        matches!(err, InboxError::Io(std::io::ErrorKind::NotFound)),
        "the typed refusal: {err:?}"
    );
    let err = store
        .rename_override("alpha", "beta")
        .expect_err("a removed root refuses the rename");
    assert!(matches!(err, InboxError::Io(std::io::ErrorKind::NotFound)));
}

/// Removing ONLY the owned toggle file — the user's documented reset —
/// makes the next snapshot Missing-on again, and the API itself never
/// deletes or recreates it.
#[test]
fn toggle_user_file_removal_resets_to_missing_on() {
    let dir = owned_root();
    let key = key_a();
    let store = TargetToggleStore::new(dir.path(), key.clone());
    store
        .set_target("alpha", Some(7), false)
        .expect("the seed set writes");
    let path = file_of(dir.path(), key.hex());
    std::fs::remove_file(&path).expect("the test resets its own fixture file");
    let snap = store.snapshot();
    assert_eq!(snap.availability(), ToggleAvailability::Missing);
    assert!(!snap.settings_unreadable());
    assert!(snap.enabled("alpha", Some(7)), "the reset defaults on");
    assert!(!path.exists(), "the snapshot did not recreate the file");
    assert!(
        dir.path().join("notifier").exists(),
        "the notifier child stayed"
    );
}

/// A wrong-typed notifier child and a wrong-typed trusted root refuse
/// the read as unreadable — never a missing-file default. (Portable.)
#[test]
fn toggle_wrong_typed_paths_refuse_all_off() {
    let dir = owned_root();
    std::fs::write(dir.path().join("notifier"), b"a plain file")
        .expect("the test's own fixture file");
    let store = TargetToggleStore::new(dir.path(), key_a());
    let snap = store.snapshot();
    assert_eq!(
        snap.availability(),
        ToggleAvailability::Unreadable(InboxError::NotConfidential)
    );
    assert!(!snap.enabled("alpha", None));

    let base = tempfile::tempdir().expect("a plain fixture base");
    std::fs::write(base.path().join("as-root"), b"a file")
        .expect("the plain file in the root's place");
    let store = TargetToggleStore::new(&base.path().join("as-root"), key_a());
    assert_eq!(
        store.snapshot().availability(),
        ToggleAvailability::Unreadable(InboxError::NotConfidential)
    );
}

/// A wide notifier child refuses the read and is never tightened.
/// (Unix modes; no account or group database is consulted.)
#[cfg(unix)]
#[test]
fn toggle_wide_notifier_child_refuses_all_off() {
    let dir = owned_root();
    let child = dir.path().join("notifier");
    std::fs::create_dir(&child).expect("the test's own wide child");
    std::fs::set_permissions(&child, std::fs::Permissions::from_mode(0o755))
        .expect("the test widens its own child");
    let store = TargetToggleStore::new(dir.path(), key_a());
    let _shared_group = owner_only::pretend::group_alone(false);
    let snap = store.snapshot();
    assert_eq!(
        snap.availability(),
        ToggleAvailability::Unreadable(InboxError::NotConfidential)
    );
    assert_eq!(mode_of(&child), 0o755, "nothing was tightened or deleted");
}

/// A symlinked notifier child refuses before any helper follows the
/// name, and the pointed-at owned directory is never read or changed.
/// (Unix; the symlink target stays under the owned fixture tree.)
#[cfg(unix)]
#[test]
fn toggle_symlinked_notifier_refuses() {
    let dir = owned_root();
    let decoy = dir.path().join("decoy");
    owner_only::create_dir(&decoy).expect("the owned decoy child");
    std::os::unix::fs::symlink(&decoy, dir.path().join("notifier")).expect("the owned symlink");
    let store = TargetToggleStore::new(dir.path(), key_a());
    let snap = store.snapshot();
    assert_eq!(
        snap.availability(),
        ToggleAvailability::Unreadable(InboxError::NotConfidential)
    );
    assert_eq!(
        std::fs::read_dir(&decoy)
            .expect("the decoy is still readable")
            .count(),
        0,
        "the decoy stayed empty and untouched"
    );
}

/// The existing directory-sync seam fails an actual set AFTER the rename
/// published the bytes: the typed error answers, a fresh reload sees the
/// valid published preference, and the retry dedupes to a no-op with no
/// stale cache. (The seam is Unix-only.)
#[cfg(unix)]
#[test]
fn toggle_post_rename_sync_error_publishes_then_retry_dedupes() {
    let dir = owned_root();
    let key = key_a();
    let store = TargetToggleStore::new(dir.path(), key.clone());
    store
        .set_target("alpha", Some(7), false)
        .expect("the seed set writes");
    fsutil::testing::fail_next_dir_sync();
    let err = store
        .set_target("beta", Some(3), false)
        .expect_err("the injected directory-sync failure");
    assert!(
        matches!(err, InboxError::Io(std::io::ErrorKind::Other)),
        "the typed helper error: {err:?}"
    );
    let snap = store.snapshot();
    assert_eq!(snap.availability(), ToggleAvailability::Loaded);
    assert!(!snap.enabled("alpha", Some(7)), "the earlier row");
    assert!(
        !snap.enabled("beta", Some(3)),
        "the failed set's published bytes are the disk truth"
    );
    let published = file_bytes(dir.path(), key.hex());
    store
        .set_target("beta", Some(3), false)
        .expect("the retry dedupes to a no-op");
    assert_eq!(
        file_bytes(dir.path(), key.hex()),
        published,
        "the retry wrote nothing new"
    );
    let text = String::from_utf8(published).expect("owned bytes are utf-8");
    assert_eq!(
        text.matches(r#"{\"name\":\"beta\""#).count(),
        1,
        "exactly one beta row: {text}"
    );
}
