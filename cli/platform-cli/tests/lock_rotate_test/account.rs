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
#![cfg(unix)]

use crate::common::spawn::Spawn;
use crate::common::terminal::{converse, line, shown_recovery_key, Step};
use apprafter_core::lock::{
    execute_slot_add, open_at, plan_slot_add, MachineFact, SlotAddKind, SlotFacts, PASSWORD_LABEL,
};
use apprafter_core::vault::{
    KdfPolicy, MachineId, NewSlot, SlotInput, SlotKind, VaultFile, VAULT_FILE,
};
use apprafter_core::{CancellationToken, Context, NullReporter, Outcome, SecretString};

use super::{
    one_at_a_time, seeded, store_id, type_key, CONFIRM, NEW_PASSWORD, NEW_PROMPT, PASSWORD, REPEAT,
};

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
}
