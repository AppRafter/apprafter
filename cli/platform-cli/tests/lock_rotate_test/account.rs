// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The key-change verbs over a store with this computer's account slot AND a lock password
//! (D.4b-e2's mixed store, WI-1023's final slice): the scripted account-password stand-in
//! (B15, B16) enrolls a default store under a synthetic machine id, a lock-password slot is
//! added with the core's own slot-add flow opened by the recovery key, and the real CLI at
//! a pseudo-terminal then runs the change. Synthetic ids only — the stand-in's script names
//! the machine id, and the in-process facts the slot-add takes are built from the same
//! synthetic hex — so nothing here reaches PAM, Windows Hello, this computer's machine id
//! or any holder. Unix, and only under the dev-only `test-os-slots` feature (the stand-in's
//! own gate); a plain build has no such target.
//!
//! * `recovery_on_a_mixed_store_drops_the_typed_password_and_keeps_the_account_way_in` —
//!   `lock recovery` opened by the account password: the lock-password slot's question is
//!   answered `drop`, the new recovery key's display names the retained account way in
//!   ("where your account password does not" — never recovery-only), the account slot is
//!   kept without a question (the opener's proof), the dropped slot is named with its own
//!   reason, the header holds account + recovery, both still open the persisted vault, the
//!   dropped lock password does not, and the stand-in's log shows no system check beyond
//!   the enrollment's own.
//! * `a_moved_store_rekeys_by_the_retained_recovery_key_and_drops_the_other_machines_account`
//!   — the same owned store moved by changing only the script's machine id: `lock rekey`
//!   opened by the retained recovery key plans the account slot as another computer's and
//!   drops it, sets the new lock password (asked twice), keeps the recovery key without a
//!   question, bounds the run at three password derivations on the terminal (the
//!   elsewhere-made slot is never tried), and the surviving recovery key and the new
//!   password both open the actual persisted vault bytes.
//! * `rekey_keeps_both_default_ways_without_adding_a_lock_password` — the enrolled default
//!   store itself (account + recovery, no lock-password slot ever added): `lock rekey`
//!   opened by the account password, the existing recovery key typed whole to keep it. The
//!   plan itself promises no lock password is added and none is asked; both slots survive
//!   under their own ids, the vault on disk is a new generation, both ways in still open
//!   it, the cache seeded before the change decrypts with the winning generation, and the
//!   system was asked for nothing beyond the enrollment's one check.
//! * `recovery_reasks_on_enter_and_keeps_the_default_account_slot` — `lock recovery` on
//!   the same default store, opened by the existing recovery key: Enter at the account
//!   slot's keep question re-asks once instead of dropping it (B87), the account password
//!   then keeps it, and the new key's words name the retained account way in. The account
//!   slot keeps its id, the recovery key's slot id is new, the old key opens nothing, and
//!   the seeded cache decrypts with the winning generation.
#![cfg(unix)]

use std::sync::Arc;

use crate::common::spawn::Spawn;
use crate::common::terminal::{converse, line, shown_recovery_key, Step};
use crate::common::transcript::check_transcript;
use apprafter_core::lock::{
    execute_slot_add, open_at, plan_slot_add, MachineFact, SlotAddKind, SlotFacts, PASSWORD_LABEL,
};
use apprafter_core::secrets::FixedVaultAccess;
use apprafter_core::vault::{
    KdfPolicy, MachineId, NewSlot, SlotInput, SlotKind, VaultFile, VAULT_FILE,
};
use apprafter_core::{CancellationToken, Context, NullReporter, Outcome, SecretString};

use super::{
    is_locked, no_file_carries, one_at_a_time, seeded, store_id, type_key, CACHE_YAML, CONFIRM,
    NEW_PASSWORD, NEW_PROMPT, PASSWORD, REPEAT,
};

/// G-FRESH over every way in (WI-1030): the six verb×opener cells in an open window. This
/// file is reached by `#[path]` itself, so the child's own path is spelled here.
#[path = "account/fresh.rs"]
mod fresh;

/// The account password the stand-in's system takes (25 characters: no short-password
/// question).
const ACCOUNT: &str = "walker-account-password-1";
/// Every case's script starts so: Linux, `walker` on `box-a`, a usable password.
const DEFAULTS: &str = "os linux\naccount walker\nhost box-a\nstatus usable\n";
/// The system takes ACCOUNT.
const VERIFIED: &str = "check verified-if walker-account-password-1\n";
/// The synthetic machine id the store is enrolled under — the script names it in hex and
/// the in-process facts carry the very same bytes.
const MACHINE_A_HEX: &str = "0102030405060708090a0b0c0d0e0f10";
/// A different synthetic machine id: the store, after the move.
const MACHINE_B_HEX: &str = "f0f1f2f3f4f5f6f7f8f9fafbfcfdfeff";

/// The slot-add flow's facts: this computer's machine id is the synthetic hex the script
/// names — never an unknown (F12: an account-slot vault is never guessed at).
#[derive(Debug)]
struct ScriptFacts(MachineId);

impl SlotFacts for ScriptFacts {
    fn machine_id(&self) -> MachineFact {
        MachineFact::Id(self.0.clone())
    }
}

/// A scratch machine whose children read the stand-in's script — DEFAULTS, the machine id
/// `hex` names, then VERIFIED — holding `prod` in a store in files; and the script's path.
fn scripted(hex: &str) -> (Spawn, std::path::PathBuf) {
    let sp = Spawn::new();
    let script = sp.path("os-slots.script");
    std::fs::write(&script, format!("{DEFAULTS}machine-id {hex}\n{VERIFIED}")).unwrap();
    let sp = sp.with_env("APPRAFTER_TEST_OS_SLOTS", &script);
    seeded(&sp);
    (sp, script)
}

/// The enrollment: `lock on` under the script's machine id — the account password checked
/// once, the recovery key shown and typed back; returns that key's typed form.
fn enrolled(sp: &Spawn) -> String {
    let end = converse(
        sp,
        &["lock", "on"],
        &[
            Step::Expect("It will open with your account password on this computer"),
            Step::Expect("Account password of walker: "),
            line(ACCOUNT),
            Step::Expect(CONFIRM),
            Step::TypeFrom(type_key),
        ],
    );
    assert!(end.status.success(), "lock on exited {}", end.status);
    assert!(end.restored);
    shown_recovery_key(&end.terminal)
}

/// A lock-password slot added with the core's own slot-add flow, opened by the recovery
/// key, under the same synthetic machine id the enrollment used.
fn add_lock_password_slot(sp: &Spawn, recovery_key: &str) {
    let root = sp.store();
    let ctx = Context::for_desktop(root.clone(), "http://127.0.0.1:1")
        .with_home_dir(Some(sp.path("home")))
        .with_insecure_kdf_root(sp.path(""));
    let facts = ScriptFacts(
        MachineId::new(MACHINE_A_HEX.as_bytes()).expect("a synthetic Linux machine id"),
    );
    let plan = plan_slot_add(&ctx, SlotAddKind::Password, &facts).expect("the slot add plans");
    let opened = open_at(
        &root,
        &store_id(&root),
        SlotInput::from_input(SecretString::new(recovery_key), None),
        KdfPolicy::active(),
    )
    .expect("the recovery key opens the vault for the slot add");
    match execute_slot_add(
        &ctx,
        plan,
        opened,
        NewSlot::Password {
            secret: SecretString::new(PASSWORD),
            label: PASSWORD_LABEL.to_string(),
        },
        &NullReporter,
        &CancellationToken::new(),
    ) {
        Ok(Outcome::Completed { .. }) => {}
        _ => panic!("the temporary store's slot add did not complete"),
    }
}

/// What the stand-in was asked, in order (its `<script>.calls`, without its first line).
fn calls(script: &std::path::Path) -> Vec<String> {
    let mut log = script.as_os_str().to_owned();
    log.push(".calls");
    match std::fs::read_to_string(std::path::PathBuf::from(log)) {
        Ok(text) => text
            .lines()
            .filter(|line| !line.starts_with('#'))
            .map(str::to_owned)
            .collect(),
        Err(_) => Vec::new(),
    }
}

/// How many checks the system was asked to make.
fn checks(script: &std::path::Path) -> usize {
    calls(script)
        .iter()
        .filter(|call| call.starts_with("Check"))
        .count()
}

/// The kinds of the slots of `sp`'s vault, in its header's order.
fn slot_kinds(sp: &Spawn) -> Vec<SlotKind> {
    let bytes = std::fs::read(sp.store().join(VAULT_FILE)).unwrap();
    let vault = VaultFile::parse(&bytes).unwrap();
    vault.header().slots.iter().map(|slot| slot.kind).collect()
}

/// Whether the header holds exactly the kinds named, in any order.
fn header_is(sp: &Spawn, kinds: &[SlotKind]) -> bool {
    let got = slot_kinds(sp);
    got.len() == kinds.len() && kinds.iter().all(|kind| got.contains(kind))
}

/// Whether the secret opens the persisted vault when tried on the original synthetic machine.
/// Testing a removed account way here proves it is actually gone, not merely unavailable on B.
fn opens_with(sp: &Spawn, secret: &str) -> bool {
    let root = sp.store();
    open_at(
        &root,
        &store_id(&root),
        SlotInput::from_input(
            SecretString::new(secret),
            Some(MachineId::new(MACHINE_A_HEX.as_bytes()).unwrap()),
        ),
        KdfPolicy::active(),
    )
    .is_ok()
}

/// This computer's machine id as the enrollment's script named it, for the in-process opens.
fn machine_a() -> MachineId {
    MachineId::new(MACHINE_A_HEX.as_bytes()).expect("a synthetic Linux machine id")
}

/// The vault file's bytes, whole: a change that rotated is proved by inequality.
fn vault_bytes(sp: &Spawn) -> Vec<u8> {
    std::fs::read(sp.store().join(VAULT_FILE)).unwrap()
}

/// The vault's slots as sorted (kind, slot id) pairs — the durable slot identity, compared
/// whatever order the header keeps.
fn slot_ids(sp: &Spawn) -> Vec<(String, String)> {
    let bytes = std::fs::read(sp.store().join(VAULT_FILE)).unwrap();
    let vault = VaultFile::parse(&bytes).unwrap();
    let mut ids: Vec<(String, String)> = vault
        .header()
        .slots
        .iter()
        .map(|slot| (format!("{:?}", slot.kind), slot.id.to_string()))
        .collect();
    ids.sort();
    ids
}

/// `prod`'s kubeconfig cached under the store key the account way in opens on the original
/// synthetic machine, as a change's re-seal will find it — the parent's `seal_cache` cannot
/// open an account-protected vault, for its opener carries no machine id.
fn seal_cache_as(sp: &Spawn, secret: &str) {
    let root = sp.store();
    let opened = open_at(
        &root,
        &store_id(&root),
        SlotInput::from_input(SecretString::new(secret), Some(machine_a())),
        KdfPolicy::active(),
    )
    .expect("the vault on disk opens");
    let ctx = Context::for_desktop(root.clone(), "http://127.0.0.1:1").with_vault_access(Arc::new(
        FixedVaultAccess::new(opened.key.clone(), opened.vault_id),
    ));
    let store = cli_core::TargetStorePaths::for_root(root);
    let paths = cli_state::StatePaths::for_active_target(&store, "prod");
    // Match a provisioned target: the real cache writer refuses to invent provider state.
    std::fs::create_dir_all(paths.state_dir()).unwrap();
    std::fs::write(
        paths.state_file(),
        r#"{"hetzner_cloud":{"server_id":7,"server_name":"test-node"}}"#,
    )
    .unwrap();
    let new = ctx
        .secrets()
        .new_cache("prod", cli_core::secrets::CachedSecret::Kubeconfig, true)
        .expect("a cache key");
    let held = cli_core::StoreLock::exclusive(&store).expect("the store's write lock");
    ctx.secrets()
        .write_cache(&held, &paths, new, CACHE_YAML, false)
        .expect("the cache written");
}

/// `prod`'s kubeconfig cached in the state on disk, opened with the store key of the vault
/// the account way in opens — the persisted proof that a change re-sealed the cache under
/// the winning generation.
fn cached_kubeconfig_as(sp: &Spawn, secret: &str) -> Option<String> {
    let root = sp.store();
    let opened = open_at(
        &root,
        &store_id(&root),
        SlotInput::from_input(SecretString::new(secret), Some(machine_a())),
        KdfPolicy::active(),
    )
    .expect("the vault on disk opens");
    let ctx = Context::for_desktop(root.clone(), "http://127.0.0.1:1").with_vault_access(Arc::new(
        FixedVaultAccess::new(opened.key.clone(), opened.vault_id),
    ));
    let store = cli_core::TargetStorePaths::for_root(root);
    let paths = cli_state::StatePaths::for_active_target(&store, "prod");
    let state = cli_state::State::load_or_default(&paths).ok()?;
    ctx.secrets()
        .cached_kubeconfig(&state.hetzner_cloud?, "prod")
        .ok()?
        .map(|yaml| yaml.as_str().to_string())
}

/// `lock recovery` on the mixed store, opened by the account password: the lock-password
/// slot is dropped by its word, the account way in survives — and the new key's display
/// says so, never recovery-only. The kept account slot and the new key open the persisted
/// vault; the dropped lock password does not; the system was asked for nothing beyond the
/// enrollment's one check.
#[test]
fn recovery_on_a_mixed_store_drops_the_typed_password_and_keeps_the_account_way_in() {
    let _one = one_at_a_time();
    let (sp, script) = scripted(MACHINE_A_HEX);
    let recovery_key = enrolled(&sp);
    add_lock_password_slot(&sp, &recovery_key);
    assert!(
        header_is(
            &sp,
            &[
                SlotKind::OsPassword,
                SlotKind::RecoveryKey,
                SlotKind::Password
            ]
        ),
        "the mixed store: account, recovery, lock password"
    );
    let end = converse(
        &sp,
        &["lock", "recovery"],
        &[
            Step::Expect("Make a new recovery key for the target store at "),
            Step::Expect(", to start: "),
            line(ACCOUNT),
            Step::Expect("Type it to keep it, or type `drop` to drop it."),
            Step::Expect("lock password (slot "),
            line("drop"),
            Step::Expect("This recovery key opens the store only when AppRafter says Done"),
            Step::Expect(CONFIRM),
            Step::TypeFrom(type_key),
            Step::Expect("Rotating..."),
        ],
    );
    assert!(end.status.success(), "recovery exited {}", end.status);
    assert!(end.restored);
    let shown = shown_recovery_key(&end.terminal);
    // The retained account way in is named where the new key opens without it — never
    // recovery-only (the survived-by-slot-id notice).
    assert!(end
        .terminal
        .contains("It opens this store where your account password does not"));
    assert!(!end.terminal.contains("nothing else opens it"));
    assert!(end.stdout.contains("Recovered:"));
    assert!(
        end.stdout.contains("you typed `drop`"),
        "the dropped slot was not named with its own reason"
    );
    assert!(end.stdout.contains(") kept"));
    assert!(
        header_is(&sp, &[SlotKind::OsPassword, SlotKind::RecoveryKey]),
        "the dropped lock password is out of the header"
    );
    assert!(opens_with(&sp, ACCOUNT), "the account way in survives");
    assert!(opens_with(&sp, &shown), "the new recovery key opens");
    assert!(
        !opens_with(&sp, PASSWORD),
        "the dropped lock password opens nothing"
    );
    assert_eq!(
        checks(&script),
        1,
        "no system check beyond the enrollment's own"
    );
}

/// The same owned store moved by its machine id alone: `lock rekey` opened by the retained
/// recovery key plans the account slot as another computer's and drops it, sets the new
/// lock password (asked twice), keeps the recovery key without a question — and the
/// surviving recovery key and the new password both open the actual persisted vault bytes.
#[test]
fn a_moved_store_rekeys_by_the_retained_recovery_key_and_drops_the_other_machines_account() {
    let _one = one_at_a_time();
    let (sp, _script) = scripted(MACHINE_A_HEX);
    let recovery_key = enrolled(&sp);
    add_lock_password_slot(&sp, &recovery_key);
    // The move: the script's machine id alone changes — the account slot is now another
    // computer's; the recovery key never cared.
    std::fs::write(
        sp.path("os-slots.script"),
        format!("{DEFAULTS}machine-id {MACHINE_B_HEX}\n{VERIFIED}"),
    )
    .unwrap();
    let end = converse(
        &sp,
        &["lock", "rekey"],
        &[
            Step::Expect("Replace the keys of the target store at "),
            Step::Expect("made on another computer, whose machine id this one does not have"),
            Step::Expect(", to start: "),
            line(&recovery_key),
            Step::Expect(NEW_PROMPT),
            line(NEW_PASSWORD),
            Step::Expect(REPEAT),
            line(NEW_PASSWORD),
            Step::Expect("Rotating..."),
        ],
    );
    assert!(end.status.success(), "rekey exited {}", end.status);
    assert!(end.restored);
    assert!(
        end.terminal.contains("at most 3 times"),
        "the elsewhere-made account slot is never tried"
    );
    assert!(
        end.stdout.contains("made on another computer"),
        "the moved account slot's drop was not named"
    );
    assert!(end.stdout.contains("Rekeyed:"));
    assert!(
        header_is(&sp, &[SlotKind::Password, SlotKind::RecoveryKey]),
        "the moved account slot is out of the header"
    );
    assert!(
        opens_with(&sp, &recovery_key),
        "the surviving recovery key opens the persisted bytes"
    );
    assert!(opens_with(&sp, NEW_PASSWORD), "the new password opens");
    assert!(
        !opens_with(&sp, ACCOUNT),
        "the moved account slot opens nothing here"
    );
    // The whole dialogue, byte for byte (E2 Task 9's canonical PTY golden).
    check_transcript("lock/rekey_roamed_store", &sp, &end);
}

/// `lock rekey` on the default store — the account way in and the recovery key, no lock
/// password slot ever added: opened by the account password (whose proof keeps the account
/// slot without a question), the existing recovery key typed whole keeps it. The plan
/// itself promises no lock password is added, none is asked, both slots survive under
/// their own ids, the vault on disk is a new generation, both ways in still open it, the
/// cache seeded before the change decrypts with the winning generation, and the system was
/// asked for nothing beyond the enrollment's own check.
#[test]
fn rekey_keeps_both_default_ways_without_adding_a_lock_password() {
    let _one = one_at_a_time();
    let (sp, script) = scripted(MACHINE_A_HEX);
    let recovery_key = enrolled(&sp);
    assert!(
        header_is(&sp, &[SlotKind::OsPassword, SlotKind::RecoveryKey]),
        "the default store: account and recovery alone, no lock password"
    );
    seal_cache_as(&sp, ACCOUNT);
    let before = slot_ids(&sp);
    let vault_before = vault_bytes(&sp);
    let end = converse(
        &sp,
        &["lock", "rekey"],
        &[
            Step::Expect("Replace the keys of the target store at "),
            Step::Expect("Account password or recovery key of "),
            Step::Expect(", to start: "),
            line(ACCOUNT),
            Step::Expect("The recovery key of "),
            Step::Expect("or press Enter to have a new one made: "),
            line(&recovery_key),
            Step::Expect("Rotating..."),
        ],
    );
    assert!(end.status.success(), "rekey exited {}", end.status);
    assert!(end.restored);
    assert!(
        !end.terminal.contains(ACCOUNT) && !end.terminal.contains(&recovery_key),
        "a typed secret was echoed"
    );
    assert!(
        end.terminal
            .contains("This store has no lock password; the change will not add one."),
        "the plan did not promise to leave the lock password out"
    );
    assert!(
        !end.terminal.contains(NEW_PROMPT),
        "a new lock password was asked on a store without one"
    );
    assert!(
        end.terminal.contains("at most 4 times"),
        "the derivation bound did not name the opener and the kept way in"
    );
    assert!(end.stdout.contains("Rekeyed:"));
    assert_eq!(
        end.stdout.matches(") kept").count(),
        2,
        "both ways in were not each named kept"
    );
    assert!(
        !end.stdout.contains(") replaced") && !end.stdout.contains(") added"),
        "a slot was named replaced or added where both were kept"
    );
    assert!(
        end.stdout
            .contains("opened with account password of walker on box-a (slot "),
        "the result did not name the account slot the change started with"
    );
    let after = slot_ids(&sp);
    assert_eq!(after, before, "a keeping change changed a slot id");
    assert!(
        !after.iter().any(|(kind, _)| kind == "Password"),
        "a lock password slot appeared"
    );
    assert_ne!(
        vault_bytes(&sp),
        vault_before,
        "the vault generation did not change on disk"
    );
    assert!(is_locked(&sp));
    assert!(
        opens_with(&sp, ACCOUNT),
        "the account way in does not open after the change it started"
    );
    assert!(
        opens_with(&sp, &recovery_key),
        "the kept recovery key does not open"
    );
    assert_eq!(
        checks(&script),
        1,
        "no system check beyond the enrollment's own"
    );
    assert_eq!(
        cached_kubeconfig_as(&sp, ACCOUNT).as_deref(),
        Some(CACHE_YAML),
        "the re-sealed cache does not decrypt with the account way in"
    );
    // The whole dialogue, byte for byte (E2 Task 9's canonical PTY golden).
    check_transcript("lock/rekey_default_store", &sp, &end);
}

/// `lock recovery` on the default store, opened by the existing recovery key: the account
/// slot's keep question is answered with Enter — which re-asks once instead of dropping
/// the way in (B87) — and the account password then keeps it, proved by the core. The new
/// key's words name the retained account way in; the account slot keeps its id, the
/// recovery key's slot id is new, the replaced key opens nothing, the vault on disk is a
/// new generation, and the seeded cache decrypts with the winning generation.
#[test]
fn recovery_reasks_on_enter_and_keeps_the_default_account_slot() {
    let _one = one_at_a_time();
    let (sp, script) = scripted(MACHINE_A_HEX);
    let old_key = enrolled(&sp);
    seal_cache_as(&sp, ACCOUNT);
    let before = slot_ids(&sp);
    let vault_before = vault_bytes(&sp);
    let end = converse(
        &sp,
        &["lock", "recovery"],
        &[
            Step::Expect("Make a new recovery key for the target store at "),
            Step::Expect("Account password or recovery key of "),
            Step::Expect(", to start: "),
            line(&old_key),
            Step::Expect("Type it to keep it, or type `drop` to drop it."),
            Step::Expect("account password of walker on box-a (slot "),
            line(""),
            Step::Expect("Enter does not keep account password"),
            Step::Expect("account password of walker on box-a (slot "),
            line(ACCOUNT),
            Step::Expect("This recovery key opens the store only when AppRafter says Done"),
            Step::Expect(CONFIRM),
            Step::TypeFrom(type_key),
            Step::Expect("Rotating..."),
        ],
    );
    assert!(end.status.success(), "recovery exited {}", end.status);
    assert!(end.restored);
    let shown = shown_recovery_key(&end.terminal);
    let groups = shown.split_once(' ').expect("the shown key's groups").1;
    assert!(
        !end.terminal.contains(ACCOUNT) && !end.terminal.contains(&old_key),
        "a typed secret was echoed"
    );
    assert_eq!(
        end.terminal.matches("Enter does not keep").count(),
        1,
        "the empty answer was not met by exactly one re-ask"
    );
    assert_eq!(
        end.terminal
            .matches("Type it to keep it, or type `drop` to drop it.")
            .count(),
        1,
        "the keep-or-drop line was said again at the re-ask"
    );
    assert_eq!(
        end.terminal.matches(groups).count(),
        1,
        "the shown key's groups appeared at the terminal more than once — an echo"
    );
    assert!(
        end.terminal
            .contains("It opens this store where your account password does not"),
        "the new key's words did not name the kept account way in"
    );
    assert!(
        !end.terminal.contains("nothing else opens it"),
        "the new key was shown as recovery-only where the account way in survives"
    );
    assert!(
        !end.stdout.contains("APPRAFTER-RECOVERY-KEY-1") && !end.stdout.contains(groups),
        "the shown key reached the stdout pipe"
    );
    assert!(
        no_file_carries(&sp.store(), groups),
        "the shown key reached a store file"
    );
    assert!(end.stdout.contains("Recovered:"));
    assert_eq!(
        end.stdout.matches(") kept").count(),
        1,
        "the account slot was not the one kept slot"
    );
    assert!(
        end.stdout.contains(") replaced") && end.stdout.contains(") added"),
        "the recovery key's replacement was not named"
    );
    assert!(end.stdout.contains("Keep the previous recovery key"));
    let after = slot_ids(&sp);
    assert_eq!(
        after.len(),
        2,
        "the header is not the account slot and the recovery key alone"
    );
    assert_eq!(
        after.iter().find(|(kind, _)| kind == "OsPassword"),
        before.iter().find(|(kind, _)| kind == "OsPassword"),
        "the kept account slot changed its id"
    );
    assert_ne!(
        after.iter().find(|(kind, _)| kind == "RecoveryKey"),
        before.iter().find(|(kind, _)| kind == "RecoveryKey"),
        "the replaced recovery key kept its slot id"
    );
    assert_ne!(
        vault_bytes(&sp),
        vault_before,
        "the vault generation did not change on disk"
    );
    assert!(is_locked(&sp));
    assert!(
        opens_with(&sp, ACCOUNT),
        "the kept account way in does not open"
    );
    assert!(
        opens_with(&sp, &shown),
        "the shown recovery key does not open"
    );
    assert!(
        !opens_with(&sp, &old_key),
        "the replaced recovery key still opens the store"
    );
    assert_eq!(
        checks(&script),
        1,
        "no system check beyond the enrollment's own"
    );
    assert_eq!(
        cached_kubeconfig_as(&sp, ACCOUNT).as_deref(),
        Some(CACHE_YAML),
        "the re-sealed cache does not decrypt with the account way in"
    );
    // The whole dialogue, byte for byte (E2 Task 9's canonical PTY golden).
    check_transcript("lock/recovery_default_store", &sp, &end);
}
