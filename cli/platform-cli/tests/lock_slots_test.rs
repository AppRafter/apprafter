// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! `apprafter lock slot list` and the slot rows `lock status` gained (D.4b-e1b; overview B30,
//! B76) as the real CLI prints them, over a synthetic prepared store in an isolated sandbox:
//! one `common::spawn::Spawn` per case — its own HOME, its own store, `APPRAFTER_SANDBOX` set,
//! the startup checks off, no cluster, no provider — and, where this computer's account
//! password plays a part, the scripted account-password stand-in (`APPRAFTER_TEST_OS_SLOTS`,
//! B15, B16), so nothing here reaches PAM, Windows Hello, this computer's machine id or any
//! holder. Every `lock slot list` case runs the command without a terminal, as a script or an
//! agent would; that it prints and exits 0 there is the proof that it asked nothing. The
//! goldens pin `lock slot list`'s bytes (`common::golden`, one case per test, named whole so
//! `golden.rs`'s orphan guard finds them) and the prompts of a locked store's commands
//! (`common::transcript`, same); `lock status`'s established lines are asserted, not
//! re-golden. Unix, as the stand-in's spawns are.
#![cfg(unix)]

mod common;

use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

use apprafter_core::secrets::testing::locked_store;
use apprafter_core::secrets::{read_store_file, write_store_file, Rotation, SecretsMode};
use apprafter_core::vault::{SlotKind, VaultFile, VaultId};
use common::golden::check;
use common::session::Terminal;
use common::spawn::Spawn;
use common::terminal::{converse, line, shown_recovery_key, Ended, Step};
use common::transcript::{check_transcript, normalize};

const TOKEN: &str = "dddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddd";
/// The account password the stand-in's system takes (25 characters: no short-password
/// question).
const ACCOUNT: &str = "walker-account-password-1";
/// This computer's account password after a change (22 characters).
const NEW_ACCOUNT: &str = "walker-new-password-22";
/// A lock password long enough for no short-password question.
const PASSWORD: &str = "correct horse battery staple";
/// The variable that names the stand-in's script (`src/os_slots.rs`).
const STAND_IN: &str = "APPRAFTER_TEST_OS_SLOTS";
/// Every case's script starts so: Linux, `walker` on `box-a`, a usable password, the stand-in's
/// own machine id.
const DEFAULTS: &str = "os linux\naccount walker\nhost box-a\nstatus usable\n";
/// The system takes ACCOUNT.
const VERIFIED: &str = "check verified-if walker-account-password-1\n";
/// A machine id that is not the stand-in's: a slot made with the default one must not open
/// here (B70, B76).
const OTHER_MACHINE: &str = "machine-id 8888888888888888888888888888888f\n";
/// A machine id that is not the stand-in's own (for raw `machine-id` script lines).
const ELSEWHERE: &str = "0123456789abcdef0123456789abcdef";
/// This computer positively has no machine id (WI-1032): the stand-in answers as the Linux
/// reader does when `/etc/machine-id` is missing.
const NO_MACHINE: &str = "machine-id missing\n";
const CONFIRM: &str = "Type the recovery key to confirm you saved it";
/// The end of every slot leaf's question for one of the store's secrets
/// (`commands::lock::confirm_question`).
const TO_CONFIRM: &str = ", to confirm: ";
/// e1a's account-password prompt for `walker`.
const ACCOUNT_ASKED: &str = "Account password of walker: ";
const SLOT_REFUSED: &str = "apprafter::secrets::slot_refused";
const ACCOUNT_REFUSED: &str = "apprafter::secrets::account_password_refused";

/// One run that derives keys at a time.
fn one_at_a_time() -> MutexGuard<'static, ()> {
    static ONE: Mutex<()> = Mutex::new(());
    ONE.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A scratch machine whose children read the stand-in's script — DEFAULTS, then `lines`, the
/// last line of a keyword winning — holding `prod` in a store in files; and the script's path.
fn scripted(lines: &str) -> (Spawn, PathBuf) {
    let sp = Spawn::new();
    let script = sp.path("os-slots.script");
    std::fs::write(&script, format!("{DEFAULTS}{lines}")).unwrap();
    let sp = sp.with_env(STAND_IN, &script);
    seeded(&sp);
    (sp, script)
}

/// `prod` (TOKEN), the CLI default, in a store in files (as `lock_on_ways_test.rs` seeds it).
fn seeded(sp: &Spawn) {
    let store = cli_core::TargetStorePaths::for_root(sp.store());
    cli_core::save_target(
        &store,
        &cli_core::Target {
            name: "prod".into(),
            config: cli_core::TargetConfig {
                provider: "hetzner-cloud".into(),
                region: Some("nbg1".into()),
                ..Default::default()
            },
            credentials: cli_core::TargetCredentials {
                hetzner_token: Some(TOKEN.into()),
            },
        },
    )
    .unwrap();
    cli_core::save_global_config(
        &store,
        &cli_core::GlobalConfig {
            active_target: "prod".into(),
            version: cli_core::TARGET_STORE_VERSION,
        },
    )
    .unwrap();
}

/// `prod` in a locked store whose only slot is its recovery key — `locked_store`'s fixture, the
/// one `lock_commands_test.rs` reads `lock status` through; the diagnostic reads the header
/// alone, so it needs no OS machinery.
fn locked(sp: &Spawn) -> apprafter_core::secrets::testing::LockedTestStore {
    locked_store(&sp.store(), &[("prod", Some(TOKEN))])
}

/// An id as a row shows it: its first 8 characters (`apprafter_core::lock::text::short_id`).
fn short(id: &str) -> &str {
    &id[..8]
}

/// What the stand-in was asked, in order (its `<script>.calls`, without its first line).
fn calls(script: &Path) -> Vec<String> {
    let mut log = script.as_os_str().to_owned();
    log.push(".calls");
    match std::fs::read_to_string(PathBuf::from(log)) {
        Ok(text) => text
            .lines()
            .filter(|l| !l.starts_with('#'))
            .map(str::to_owned)
            .collect(),
        Err(_) => Vec::new(),
    }
}

/// How many account-password checks the system was asked to make.
fn checks(script: &Path) -> usize {
    calls(script)
        .iter()
        .filter(|c| c.starts_with("Check"))
        .count()
}

/// The ids of the vault's slots, in its header's order.
fn slot_ids(sp: &Spawn) -> Vec<String> {
    let bytes = std::fs::read(sp.store().join("vault")).unwrap();
    let vault = VaultFile::parse(&bytes).unwrap();
    vault
        .header()
        .slots
        .iter()
        .map(|slot| slot.id.to_string())
        .collect()
}

/// `sp`'s locked store as an unfinished lock flow's `store.yaml` leaves it: the mode written,
/// the vault kept (as `lock_on_ways_test.rs` makes a resume of one). `rotating` is written
/// only with its key change's fields (B63): the synthetic change targets the vault the store
/// already has.
fn flip_mode(sp: &Spawn, mode: SecretsMode, rotating_to: Option<VaultId>) {
    let root = sp.store();
    let held = cli_core::StoreLock::exclusive(&cli_core::TargetStorePaths::for_root(root.clone()))
        .unwrap();
    let mut file = read_store_file(&root).unwrap().unwrap();
    file.secrets = mode;
    file.rotation = rotating_to.map(|to| Rotation {
        to,
        hello_drop: Vec::new(),
    });
    write_store_file(&root, &file, &held).unwrap();
}

/// The command without a terminal: its exit, its stdout, its stderr squeezed.
fn run(sp: &Spawn, args: &[&str]) -> (Option<i32>, String, String) {
    let out = sp.cmd(args).output().expect("run apprafter");
    (
        out.status.code(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

/// `code` and `out` as a golden body: `[exit n]` and the masked stdout section — the shape
/// `common::transcript` gives a conversation, without a terminal section, for a command run
/// with none.
fn check_stdout(case: &str, sp: &Spawn, code: Option<i32>, out: &str) {
    let doc = format!(
        "[exit {}]\n[stdout]\n{}",
        code.map(|c| c.to_string())
            .unwrap_or_else(|| "signal".into()),
        normalize(sp, out)
    );
    let name = sp
        .root()
        .file_name()
        .expect("the root's name")
        .to_string_lossy();
    assert!(
        !doc.contains(name.as_ref()),
        "golden `{case}`: the sandbox root survived normalisation:\n{doc}"
    );
    check(case, &doc);
}

fn type_key(terminal: &str) -> Vec<u8> {
    format!("{}\r", shown_recovery_key(terminal)).into_bytes()
}

/// The default run: the account password, then the recovery key typed back — the store that
/// opens with this computer's account password here (as `lock_on_ways_test.rs` makes one).
fn default_run(sp: &Spawn) -> Ended {
    converse(
        sp,
        &["lock", "on"],
        &[
            Step::Expect("It will open with your account password on this computer"),
            Step::Expect("Account password of walker: "),
            line(ACCOUNT),
            Step::Expect(CONFIRM),
            Step::TypeFrom(type_key),
        ],
    )
}

/// The stand-in's call log beside `script` (d4b-d: `<script>.calls`).
fn calls_log(script: &Path) -> PathBuf {
    let mut log = script.as_os_str().to_owned();
    log.push(".calls");
    PathBuf::from(log)
}

/// Rewrites the stand-in's script to `lines` over [`DEFAULTS`] and forgets its calls: the next
/// command is judged by other facts than the one that locked the store.
fn rewrite(script: &Path, lines: &str) {
    std::fs::write(script, format!("{DEFAULTS}{lines}")).unwrap();
    let _ = std::fs::remove_file(calls_log(script));
}

/// The store [`default_run`] leaves, its recovery key as a person types it back: locked with
/// this computer's account password (the stand-in's synthetic check, never the runner's OS).
fn default_store(sp: &Spawn) -> String {
    let end = default_run(sp);
    assert!(end.status.success(), "{}", end.terminal);
    shown_recovery_key(&end.terminal)
}

/// B30 (acceptance 1, 2): a locked store whose account-password slot this computer made lists
/// both slots by their short ids, the account one with its costs beneath its label, and no
/// only-the-recovery-key line; it ran without a terminal, exit 0, and it left the store's
/// bytes as they were.
#[test]
fn a_locked_store_lists_each_slot_by_its_short_id_with_its_costs() {
    let _one = one_at_a_time();
    let (sp, script) = scripted(VERIFIED);
    let end = default_run(&sp);
    assert!(end.status.success(), "{}", end.terminal);
    let vault = std::fs::read(sp.store().join("vault")).unwrap();
    let store_yaml = std::fs::read(sp.store().join("store.yaml")).unwrap();
    let asked = checks(&script);
    let (code, out, err) = run(&sp, &["lock", "slot", "list"]);
    assert_eq!(code, Some(0), "{err}");
    assert!(out.starts_with("Slots of the target store at "), "{out}");
    let ids = slot_ids(&sp);
    assert_eq!(ids.len(), 2, "{out}");
    let under = " ".repeat(17); // "  " + the 15 columns a label starts under
    assert!(
        out.contains(&format!(
            "  slot {}  account password of walker on box-a\n",
            short(&ids[0])
        )),
        "{out}"
    );
    assert!(
        out.contains(&format!(
            "{under}opens the store only on the computer that made it; anyone with a copy of \
             the vault and that computer's id can try to guess it offline\n"
        )),
        "{out}"
    );
    assert!(
        out.contains(&format!(
            "{under}whoever knows it can also change how the store opens\n"
        )),
        "{out}"
    );
    assert!(
        out.contains(&format!("  slot {}  recovery key\n", short(&ids[1]))),
        "{out}"
    );
    assert!(
        !out.contains("only the recovery key opens this store"),
        "{out}"
    );
    assert!(
        !out.contains("This computer"),
        "`lock slot list` prints no limit: {out}"
    );
    // The eligibility judgement may read this computer's facts (B27: its machine id), but it
    // spends no account-password check — no OS authentication (the `Check` the stand-in logs).
    assert_eq!(
        checks(&script),
        asked,
        "the list spent no account-password check"
    );
    assert_eq!(std::fs::read(sp.store().join("vault")).unwrap(), vault);
    assert_eq!(
        std::fs::read(sp.store().join("store.yaml")).unwrap(),
        store_yaml
    );
    check_stdout("lock/slot_list", &sp, code, &out);
}

/// B70, B76 (acceptance 2): the same store, listed by a computer whose machine id differs —
/// its account-password slot does not open here, said once by its note; after the rows the
/// list says only the recovery key opens the store here.
#[test]
fn a_store_only_its_recovery_key_opens_here_says_so() {
    let _one = one_at_a_time();
    let (sp, script) = scripted(VERIFIED);
    let end = default_run(&sp);
    assert!(end.status.success(), "{}", end.terminal);
    let asked = checks(&script);
    // The listing computer: the stand-in's words, another machine id — the last `machine-id`
    // line wins.
    let other = sp.path("os-slots-other.script");
    std::fs::write(&other, format!("{DEFAULTS}{OTHER_MACHINE}")).unwrap();
    let done = sp
        .cmd(&["lock", "slot", "list"])
        .env(STAND_IN, &other)
        .output()
        .expect("run apprafter");
    let code = done.status.code();
    let out = String::from_utf8_lossy(&done.stdout).into_owned();
    let err = String::from_utf8_lossy(&done.stderr).into_owned();
    assert_eq!(code, Some(0), "{err}");
    let ids = slot_ids(&sp);
    let under = " ".repeat(17); // "  " + the 15 columns a label starts under
    assert!(
        out.contains(&format!(
            "  slot {}  account password of walker on box-a\n",
            short(&ids[0])
        )),
        "{out}"
    );
    assert!(
        out.contains(&format!(
            "{under}made on another computer, or before this computer's id changed: it does \
             not open here\n"
        )),
        "{out}"
    );
    assert!(out.ends_with(
        "On this computer only the recovery key opens this store: none of its other slots \
         opens here.\n"
    ));
    assert_eq!(
        checks(&script),
        asked,
        "the list spent no account-password check"
    );
    check_stdout("lock/slot_list_recovery_only", &sp, code, &out);
}

/// B76, WI-1032: the same store, listed by a computer that positively has no machine id —
/// the stand-in answers `machine-id missing` — names the actual reason on the slot's row,
/// once, and never "made on another computer"; after the rows it says only the recovery
/// key opens the store here.
#[test]
fn a_computer_with_no_machine_id_lists_its_own_reason() {
    let _one = one_at_a_time();
    let (sp, script) = scripted(VERIFIED);
    let end = default_run(&sp);
    assert!(end.status.success(), "{}", end.terminal);
    rewrite(&script, NO_MACHINE);
    // `rewrite` forgot the stand-in's call log: the count starts at 0 here, and the list
    // must spend none of the account-password checks it may read.
    let asked = checks(&script);
    let (code, out, err) = run(&sp, &["lock", "slot", "list"]);
    assert_eq!(code, Some(0), "{err}");
    let ids = slot_ids(&sp);
    let under = " ".repeat(17); // "  " + the 15 columns a label starts under
    assert!(
        out.contains(&format!(
            "  slot {}  account password of walker on box-a\n",
            short(&ids[0])
        )),
        "{out}"
    );
    assert!(
        out.contains(&format!(
            "{under}this computer has no machine id: an account-password slot cannot open \
             here, wherever it was made\n"
        )),
        "{out}"
    );
    assert!(!out.contains("made on another computer"), "{out}");
    assert!(
        !out.contains("does not open here: this OS has no slot of its kind"),
        "the note says why; the refusal is not repeated: {out}"
    );
    assert!(out.ends_with(
        "On this computer only the recovery key opens this store: none of its other slots \
         opens here.\n"
    ));
    assert_eq!(
        checks(&script),
        asked,
        "the list spent no account-password check"
    );
    check_stdout("lock/slot_list_no_machine_id", &sp, code, &out);
}

/// B30 (acceptance 2, the honest no-slots case): a store in files says it has no slots and
/// what protects them, and nothing else.
#[test]
fn a_store_in_files_says_it_has_no_slots() {
    let sp = Spawn::new();
    seeded(&sp);
    let (code, out, err) = run(&sp, &["lock", "slot", "list"]);
    assert_eq!(code, Some(0), "{err}");
    assert_eq!(out.lines().count(), 1, "one line, no slot rows: {out}");
    check_stdout("lock/slot_list_files", &sp, code, &out);
}

/// An unfinished `lock on`'s store: the state said first, as a change in progress or one that
/// did not finish — never attributed to an earlier run — then the vault's rows.
#[test]
fn an_unfinished_lock_change_is_said_without_saying_what_wrote_it() {
    let sp = Spawn::new();
    locked(&sp);
    flip_mode(&sp, SecretsMode::Locking, None);
    let (code, out, err) = run(&sp, &["lock", "slot", "list"]);
    assert_eq!(code, Some(0), "{err}");
    assert!(
        out.contains("a lock change is in progress or did not finish"),
        "{out}"
    );
    assert!(
        !out.contains("an earlier"),
        "an unsettled state is never attributed: {out}"
    );
    let ids = slot_ids(&sp);
    assert!(
        out.contains(&format!("  slot {}  recovery key\n", short(&ids[0]))),
        "{out}"
    );
    check_stdout("lock/slot_list_locking", &sp, code, &out);
}

/// An interrupted key change's store: the state said first — what did not finish, and the
/// commands that finish it or return the secrets to files — then the vault's rows.
#[test]
fn an_interrupted_key_change_says_what_did_not_finish_and_what_finishes_it() {
    let sp = Spawn::new();
    let made = locked(&sp);
    flip_mode(&sp, SecretsMode::Rotating, Some(made.vault_id));
    let (code, out, err) = run(&sp, &["lock", "slot", "list"]);
    assert_eq!(code, Some(0), "{err}");
    assert!(
        out.contains(
            "an earlier key change (`apprafter lock rekey` or `apprafter lock recovery`) \
             did not finish: run either again, or `apprafter lock off` to return the \
             secrets to files"
        ),
        "{out}"
    );
    assert!(
        !out.contains("is in progress"),
        "the lock is free, so no change is in progress: {out}"
    );
    check_stdout("lock/slot_list_rotating", &sp, code, &out);
}

/// Acceptance 1: `lock status` shows the same rows beneath its `Slots:` line — short ids and
/// notes — while its established lines stay as they were: the wire-name line, the summary, no
/// only-the-recovery-key line. A store in files still has no `Slots:` line at all.
#[test]
fn lock_status_shows_the_rows_and_keeps_its_established_lines() {
    let sp = Spawn::new();
    locked(&sp);
    let (code, out, err) = run(&sp, &["lock", "status"]);
    assert_eq!(code, Some(0), "{err}");
    assert!(
        out.contains("Secrets:        locked — in the vault, opened by the recovery key\n"),
        "{out}"
    );
    assert!(out.contains("Slots:          recovery key\n"), "{out}");
    let id = slot_ids(&sp).remove(0);
    assert!(
        out.contains(&format!(
            "                slot {}  recovery key\n",
            short(&id)
        )),
        "{out}"
    );
    assert!(
        !out.contains("only the recovery key opens this store"),
        "{out}"
    );
    let files = Spawn::new();
    seeded(&files);
    let (code, out, err) = run(&files, &["lock", "status"]);
    assert_eq!(code, Some(0), "{err}");
    assert!(!out.contains("Slots:") && !out.contains("slot "), "{out}");
}

/// B27 (acceptance: the prompt over the kinds typed text tries, one prompt per command): a
/// store locked with this computer's account password asks for it by name, and that password
/// opens it — at `lock off`'s prompt, asked once; opening a slot asks the system nothing
/// (B13). Synthetic account fixture only: the stand-in plays the system's check, so no OS
/// authentication of the runner takes part.
#[test]
fn the_prompt_names_the_account_password_and_takes_it() {
    let _one = one_at_a_time();
    let (sp, script) = scripted(VERIFIED);
    default_store(&sp);
    let end = converse(
        &sp,
        &["lock", "off"],
        &[
            Step::Expect("Account password or recovery key of "),
            line(ACCOUNT),
        ],
    );
    assert!(end.status.success(), "{}", end.terminal);
    assert_eq!(
        end.terminal
            .matches("Account password or recovery key of ")
            .count(),
        1,
        "{}",
        end.terminal
    );
    assert_eq!(
        checks(&script),
        1,
        "opening a slot asks the system nothing (B13)"
    );
    check_transcript("lock/prompt_account_password", &sp, &end);
}

/// B69 (acceptance: the after-a-change hint): three wrong answers at a prompt that tries this
/// computer's account password end `unlock_failed`, after what still opens the store if that
/// password changed — no command this AppRafter does not ship among it.
#[test]
fn three_wrong_answers_say_what_still_opens_after_a_password_change() {
    let _one = one_at_a_time();
    let (sp, _) = scripted(VERIFIED);
    default_store(&sp);
    let asked = "Account password or recovery key: ";
    let wrong = "That is neither the account password nor the recovery key of this store.";
    let end = converse(
        &sp,
        &["unlock"],
        &[
            Step::Expect(asked),
            line("not it, 1"),
            Step::Expect(wrong),
            Step::Expect(asked),
            line("not it, 2"),
            Step::Expect(wrong),
            Step::Expect(asked),
            line("not it, 3"),
            Step::Expect("If the password of account `walker` changed since its slot was added"),
        ],
    );
    assert_eq!(end.status.code(), Some(1), "{}", end.terminal);
    assert!(
        end.terminal.contains("apprafter::secrets::unlock_failed"),
        "{}",
        end.terminal
    );
    let plain = end.terminal.replace('\r', "");
    for not_shipped in ["lock slot add", "lock rekey", "lock recovery"] {
        assert!(
            !plain.contains(not_shipped),
            "`{not_shipped}` is not this branch's: {}",
            end.terminal
        );
    }
    check_transcript("lock/prompt_after_a_password_change", &sp, &end);
}

/// B76: a store whose account-password slot was made on another machine id — the stand-in now
/// plays a computer of another id — says first that only the recovery key opens it here, asks
/// for it, and the recovery key opens it.
#[test]
fn only_the_recovery_key_opens_a_store_whose_account_password_slot_is_another_computers() {
    let _one = one_at_a_time();
    let (sp, script) = scripted(VERIFIED);
    let key = default_store(&sp);
    rewrite(&script, OTHER_MACHINE);
    let end = converse(
        &sp,
        &["lock", "off"],
        &[
            Step::Expect("Only the recovery key opens this store on this computer: "),
            Step::Expect("Recovery key of "),
            Step::Type(format!("{key}\r").into_bytes()),
        ],
    );
    assert!(end.status.success(), "{}", end.terminal);
    check_transcript("lock/prompt_only_recovery_key_here", &sp, &end);
}

/// B76, WI-1032: a computer that positively has no machine id says its own reason first —
/// not "made on another computer" — asks for the recovery key, and the recovery key opens
/// the store.
#[test]
fn only_the_recovery_key_opens_a_store_on_a_computer_with_no_machine_id() {
    let _one = one_at_a_time();
    let (sp, script) = scripted(VERIFIED);
    let key = default_store(&sp);
    rewrite(&script, NO_MACHINE);
    let end = converse(
        &sp,
        &["lock", "off"],
        &[
            Step::Expect(
                "Only the recovery key opens this store on this computer: it has no \
                 machine id, so its account-password slot cannot open here.",
            ),
            Step::Expect("Recovery key of "),
            Step::Type(format!("{key}\r").into_bytes()),
        ],
    );
    assert!(end.status.success(), "{}", end.terminal);
    let plain = end.terminal.replace('\r', "");
    assert!(!plain.contains("made on another computer"), "{plain}");
    for not_shipped in ["lock slot add", "lock rekey", "lock recovery"] {
        assert!(
            !plain.contains(not_shipped),
            "`{not_shipped}` is not this branch's: {}",
            end.terminal
        );
    }
}

/// B30, B76: without the stand-in — this build's real backend behind the `APPRAFTER_SANDBOX`
/// fence — the machine id is not asked, the store's account-password slot is not tried, and
/// the prompt says so first and asks for the recovery key, which opens it. The runner's OS is
/// asked nothing: the fence refuses the backend before any fact (B82).
#[test]
fn under_the_fence_the_account_password_slot_is_not_tried_and_the_prompt_says_so() {
    let _one = one_at_a_time();
    let (sp, _) = scripted(VERIFIED);
    let key = default_store(&sp);
    let sp = sp.without_env(STAND_IN);
    let end = converse(
        &sp,
        &["lock", "off"],
        &[
            Step::Expect("Only the recovery key can be tried here: "),
            Step::Expect("Recovery key of "),
            Step::Type(format!("{key}\r").into_bytes()),
        ],
    );
    assert!(end.status.success(), "{}", end.terminal);
    check_transcript("lock/prompt_account_password_not_tried", &sp, &end);
}

/// The bytes of `sp`'s vault.
fn vault_bytes(sp: &Spawn) -> Vec<u8> {
    std::fs::read(sp.store().join("vault")).unwrap()
}

/// The kinds of the slots of `sp`'s vault, in its header's order.
fn slot_kinds(sp: &Spawn) -> Vec<SlotKind> {
    let vault = VaultFile::parse(&vault_bytes(sp)).unwrap();
    vault.header().slots.iter().map(|slot| slot.kind).collect()
}

/// `sp`'s store, already seeded, locked with a separate lock password (PASSWORD) and a recovery
/// key — `lock on --lock-password`, D.4a's dialogue.
fn lock_password_store(sp: &Spawn) {
    let end = converse(
        sp,
        &["lock", "on", "--lock-password"],
        &[
            Step::Expect("New lock password for "),
            line(PASSWORD),
            Step::Expect("Repeat the lock password: "),
            line(PASSWORD),
            Step::Expect(CONFIRM),
            Step::TypeFrom(type_key),
        ],
    );
    assert!(end.status.success(), "{}", end.terminal);
}

/// A lock password (PASSWORD) added to `sp`'s default store, confirmed with ACCOUNT.
fn add_lock_password(sp: &Spawn) {
    let end = converse(
        sp,
        &["lock", "slot", "add", "password"],
        &[
            Step::Expect(TO_CONFIRM),
            line(ACCOUNT),
            Step::Expect("New lock password for "),
            line(PASSWORD),
            Step::Expect("Repeat the lock password: "),
            line(PASSWORD),
        ],
    );
    assert!(end.status.success(), "{}", end.terminal);
}

/// The first 8 characters of the id of `sp`'s account-password slot.
fn account_slot_id(sp: &Spawn) -> String {
    let vault = VaultFile::parse(&vault_bytes(sp)).unwrap();
    let slot = vault
        .header()
        .slots
        .iter()
        .find(|slot| slot.kind == SlotKind::OsPassword)
        .expect("an account-password slot");
    slot.id.to_string()[..8].to_string()
}

/// B18, B20, B60 (acceptance 1): a lock password added to a default store — confirmed with
/// this computer's account password (any slot's secret, O-b8), then typed twice — is a third
/// slot; no check is asked of the system (B13).
#[test]
fn slot_add_password_to_a_default_store() {
    let _one = one_at_a_time();
    let (sp, script) = scripted(VERIFIED);
    default_store(&sp);
    rewrite(&script, VERIFIED);
    let end = converse(
        &sp,
        &["lock", "slot", "add", "password"],
        &[
            Step::Expect("Account password or recovery key of "),
            Step::Expect(TO_CONFIRM),
            line(ACCOUNT),
            Step::Expect("New lock password for "),
            line(PASSWORD),
            Step::Expect("Repeat the lock password: "),
            line(PASSWORD),
        ],
    );
    assert!(end.status.success(), "{}", end.terminal);
    let kinds = slot_kinds(&sp);
    assert_eq!(kinds.len(), 3, "{kinds:?}");
    for kind in [
        SlotKind::Password,
        SlotKind::RecoveryKey,
        SlotKind::OsPassword,
    ] {
        assert!(kinds.contains(&kind), "{kinds:?}");
    }
    assert!(
        end.stdout
            .contains("Allowed by your account password (slot "),
        "{}",
        end.stdout
    );
    assert_eq!(
        checks(&script),
        0,
        "opening a slot asks the system nothing (B13)"
    );
    check_transcript("lock/slot_add_password", &sp, &end);
}

/// B77 (acceptance 1): after an account-password change, re-adding it — confirmed with the
/// previous one, which still opens its slot — replaces this computer's slot in the same write;
/// the new password then opens the store, checked once.
#[test]
fn slot_add_os_password_again_replaces_this_computers_slot() {
    let _one = one_at_a_time();
    let (sp, script) = scripted(VERIFIED);
    default_store(&sp);
    rewrite(&script, &format!("check verified-if {NEW_ACCOUNT}\n"));
    let end = converse(
        &sp,
        &["lock", "slot", "add", "os-password"],
        &[
            Step::Expect("Anyone who can open this store with your account password"),
            Step::Expect(TO_CONFIRM),
            line(ACCOUNT),
            Step::Expect(ACCOUNT_ASKED),
            line(NEW_ACCOUNT),
        ],
    );
    assert!(end.status.success(), "{}", end.terminal);
    assert!(end
        .stdout
        .contains("It replaces account password of walker on box-a (slot "));
    let accounts = slot_kinds(&sp)
        .into_iter()
        .filter(|k| *k == SlotKind::OsPassword)
        .count();
    assert_eq!(accounts, 1, "one account-password slot per computer (B77)");
    assert_eq!(checks(&script), 1, "one check, for the new password");
    check_transcript("lock/slot_add_os_password_again", &sp, &end);
    let off = converse(
        &sp,
        &["lock", "off"],
        &[
            Step::Expect("Account password or recovery key of "),
            line(NEW_ACCOUNT),
        ],
    );
    assert!(off.status.success(), "{}", off.terminal);
}

/// B88 (Deviation 7), rule 4: `lock slot add <kind>` on `sp`'s store ends with `code` before
/// anything is asked — no question, the vault unchanged — after the stand-in was asked exactly
/// `asked` (its log since the last `rewrite`); the transcript is `golden`.
fn refused_before_asking(
    sp: &Spawn,
    script: &Path,
    kind: &str,
    code: &str,
    asked: &[&str],
    golden: &str,
) {
    let before = vault_bytes(sp);
    let end = converse(sp, &["lock", "slot", "add", kind], &[]);
    assert_eq!(end.status.code(), Some(1), "{}", end.terminal);
    assert!(end.terminal.contains(code), "{code} in:\n{}", end.terminal);
    assert!(!end.terminal.contains(TO_CONFIRM), "{}", end.terminal);
    assert!(!end.terminal.contains(ACCOUNT_ASKED), "{}", end.terminal);
    assert_eq!(vault_bytes(sp), before, "nothing written");
    assert_eq!(calls(script), asked);
    check_transcript(golden, sp, &end);
}

/// A default store, then the stand-in playing `lines`: `lock slot add os-password` refused
/// before anything is asked.
fn os_password_refused_before_asking(lines: &str, code: &str, asked: &[&str], golden: &str) {
    let _one = one_at_a_time();
    let (sp, script) = scripted(VERIFIED);
    default_store(&sp);
    rewrite(&script, lines);
    refused_before_asking(&sp, &script, "os-password", code, asked, golden);
}

/// B18: a store has at most one lock password; asked of nothing.
#[test]
fn slot_add_refused_already_has_password() {
    let _one = one_at_a_time();
    let (sp, script) = scripted(VERIFIED);
    lock_password_store(&sp);
    rewrite(&script, VERIFIED);
    let golden = "lock/slot_add_refused_already_has_password";
    refused_before_asking(&sp, &script, "password", SLOT_REFUSED, &[], golden);
}

/// S3, B15: the OS the stand-in plays has no account-password slot.
#[test]
fn slot_add_refused_not_on_this_os() {
    let golden = "lock/slot_add_refused_not_on_this_os";
    os_password_refused_before_asking("os windows\n", SLOT_REFUSED, &[], golden);
}

/// B54: no machine id to bind the slot to.
#[test]
fn slot_add_refused_no_machine_id() {
    let golden = "lock/slot_add_refused_no_machine_id";
    let asked = &["MachineId"];
    os_password_refused_before_asking("machine-id missing\n", ACCOUNT_REFUSED, asked, golden);
}

/// B88 (3): no check on this system.
#[test]
fn slot_add_refused_no_libpam() {
    let golden = "lock/slot_add_refused_no_libpam";
    let asked = &["MachineId", "Backend"];
    os_password_refused_before_asking("backend no-libpam\n", ACCOUNT_REFUSED, asked, golden);
}

/// WI-545, B88 (3): AppRafter runs with no_new_privs, under which the system may refuse even
/// the right password and count it — a refusal here too, after the machine id, before anything
/// else is asked and before any check is spent.
#[test]
fn slot_add_refused_no_new_privs() {
    let golden = "lock/slot_add_refused_no_new_privs";
    let asked = &["MachineId", "Backend"];
    os_password_refused_before_asking("backend no-new-privs\n", ACCOUNT_REFUSED, asked, golden);
}

/// B88 (5): no place for the back-off's record.
#[test]
fn slot_add_refused_no_backoff_record() {
    let golden = "lock/slot_add_refused_no_backoff_record";
    let asked = &["MachineId", "Backend", "Backoff"];
    os_password_refused_before_asking("backoff no-record\n", ACCOUNT_REFUSED, asked, golden);
}

/// B74: a back-off in force refuses, naming its wait.
#[test]
fn slot_add_refused_backoff() {
    let golden = "lock/slot_add_refused_backoff";
    let asked = &["MachineId", "Backend", "Backoff"];
    let lines = "backoff wait 600 recent-failure\n";
    os_password_refused_before_asking(lines, ACCOUNT_REFUSED, asked, golden);
}

/// B75: no password on this account.
#[test]
fn slot_add_refused_no_password() {
    let golden = "lock/slot_add_refused_no_password";
    let asked = &["MachineId", "Backend", "Backoff", "Status"];
    os_password_refused_before_asking("status empty\n", ACCOUNT_REFUSED, asked, golden);
}

/// B11, B74 (rule 4): the store opened with ACCOUNT at the confirm question, NEW_ACCOUNT typed
/// and checked once, the check refused as the stand-in plays `lines`: nothing written.
fn refused_after_the_check(lines: &str, golden: &str) {
    let _one = one_at_a_time();
    let (sp, script) = scripted(VERIFIED);
    default_store(&sp);
    rewrite(&script, lines);
    let before = vault_bytes(&sp);
    let end = converse(
        &sp,
        &["lock", "slot", "add", "os-password"],
        &[
            Step::Expect(TO_CONFIRM),
            line(ACCOUNT),
            Step::Expect(ACCOUNT_ASKED),
            line(NEW_ACCOUNT),
        ],
    );
    assert_eq!(end.status.code(), Some(1), "{}", end.terminal);
    assert!(end.terminal.contains(ACCOUNT_REFUSED), "{}", end.terminal);
    assert_eq!(vault_bytes(&sp), before, "nothing written");
    assert_eq!(checks(&script), 1);
    check_transcript(golden, &sp, &end);
}

/// B11: the system refused the password.
#[test]
fn slot_add_refused_wrong() {
    refused_after_the_check("check wrong\n", "lock/slot_add_refused_wrong");
}

/// B11: the system answered without checking what was typed.
#[test]
fn slot_add_refused_not_checked() {
    let golden = "lock/slot_add_refused_not_checked";
    refused_after_the_check("check not-checked other-prompt\n", golden);
}

/// G-OS5 (B16, B82; acceptance 2): without the stand-in — a test build whose real backend the
/// APPRAFTER_SANDBOX fence refuses for the account running the tests — `lock slot add
/// os-password` ends `apprafter::sandbox::os_auth` before anything is read or asked, with or
/// without a terminal; the store is unchanged.
#[test]
fn slot_add_os_password_meets_the_fence_without_the_stand_in() {
    let sp = Spawn::new();
    locked_store(&sp.store(), &[("prod", Some(TOKEN))]);
    let before = vault_bytes(&sp);
    let out = sp
        .cmd(&["lock", "slot", "add", "os-password"])
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "{stderr}");
    assert!(
        stderr.contains("apprafter::sandbox::os_auth") && stderr.contains("APPRAFTER_SANDBOX"),
        "{stderr}"
    );
    let end = converse(&sp, &["lock", "slot", "add", "os-password"], &[]);
    assert_eq!(end.status.code(), Some(1), "{}", end.terminal);
    assert!(
        end.terminal.contains("apprafter::sandbox::os_auth"),
        "{}",
        end.terminal
    );
    assert!(
        !end.terminal.contains(TO_CONFIRM) && !end.terminal.contains("Account password of"),
        "{}",
        end.terminal
    );
    assert_eq!(vault_bytes(&sp), before, "nothing written");
}

/// B21, B60 (acceptance 1): the lock password removed by its kind, confirmed with that lock
/// password itself — any slot's secret, its own included (O-b8) — at the prompt over the three
/// typed kinds; the store then opens with the account password and the recovery key.
#[test]
fn slot_remove_password_by_its_kind() {
    let _one = one_at_a_time();
    let (sp, script) = scripted(VERIFIED);
    default_store(&sp);
    add_lock_password(&sp);
    rewrite(&script, VERIFIED);
    let end = converse(
        &sp,
        &["lock", "slot", "remove", "password"],
        &[
            Step::Expect("its keys stay as they are"),
            Step::Expect("Account password, lock password or recovery key of "),
            Step::Expect(TO_CONFIRM),
            line(PASSWORD),
        ],
    );
    assert!(end.status.success(), "{}", end.terminal);
    assert!(!slot_kinds(&sp).contains(&SlotKind::Password));
    assert!(
        end.stdout.contains("Allowed by the lock password (slot "),
        "{}",
        end.stdout
    );
    assert_eq!(checks(&script), 0, "removing asks the system nothing");
    check_transcript("lock/slot_remove_password", &sp, &end);
}

/// B21, Q1: this computer's account-password slot removed by 4+ characters of its id,
/// confirmed with the lock password; the plan says copies made before still let someone test
/// guesses of that password.
#[test]
fn slot_remove_os_password_by_its_id() {
    let _one = one_at_a_time();
    let (sp, script) = scripted(VERIFIED);
    default_store(&sp);
    add_lock_password(&sp);
    rewrite(&script, VERIFIED);
    let id = account_slot_id(&sp);
    let end = converse(
        &sp,
        &["lock", "slot", "remove", id.as_str()],
        &[
            Step::Expect("test guesses of that account password"),
            Step::Expect(TO_CONFIRM),
            line(PASSWORD),
        ],
    );
    assert!(end.status.success(), "{}", end.terminal);
    assert!(!slot_kinds(&sp).contains(&SlotKind::OsPassword));
    assert!(
        end.stdout
            .contains(&format!("account password of walker on box-a (slot {id})")),
        "{}",
        end.stdout
    );
    check_transcript("lock/slot_remove_os_password", &sp, &end);
}

/// `lock slot remove <given>` on `sp`'s default store, refused with `code` before anything is
/// asked; the vault unchanged; the transcript is `golden`.
fn remove_refused(given: &str, code: &str, golden: &str) {
    let _one = one_at_a_time();
    let (sp, _) = scripted(VERIFIED);
    default_store(&sp);
    let before = vault_bytes(&sp);
    let end = converse(&sp, &["lock", "slot", "remove", given], &[]);
    assert_eq!(end.status.code(), Some(1), "{}", end.terminal);
    assert!(end.terminal.contains(code), "{code} in:\n{}", end.terminal);
    assert!(!end.terminal.contains(TO_CONFIRM), "{}", end.terminal);
    assert_eq!(vault_bytes(&sp), before, "nothing written");
    check_transcript(golden, &sp, &end);
}

/// ADR 0068 §3: the store's last recovery key is never removed.
#[test]
fn slot_remove_refused_recovery_key() {
    let golden = "lock/slot_remove_refused_recovery_key";
    remove_refused("recovery-key", SLOT_REFUSED, golden);
}

/// B21: a slot the given text does not name is `slot_not_found`.
#[test]
fn slot_remove_refused_not_found() {
    let golden = "lock/slot_remove_refused_not_found";
    remove_refused(
        "lock-password",
        "apprafter::secrets::slot_not_found",
        golden,
    );
}

/// B21, B76: removing the lock password on a computer where the store's account-password slot
/// does not open — the stand-in now plays a computer of another machine id — is allowed (the
/// recovery key stays), and its plan says that on this computer only the recovery key would
/// then open the store. Confirmed with that lock password.
#[test]
fn slot_remove_password_where_only_the_recovery_key_would_remain_here() {
    let _one = one_at_a_time();
    let (sp, script) = scripted(VERIFIED);
    default_store(&sp);
    add_lock_password(&sp);
    rewrite(&script, &format!("machine-id {ELSEWHERE}\n"));
    let end = converse(
        &sp,
        &["lock", "slot", "remove", "password"],
        &[
            Step::Expect("Lock password or recovery key of "),
            Step::Expect(TO_CONFIRM),
            line(PASSWORD),
        ],
    );
    assert!(end.status.success(), "{}", end.terminal);
    assert!(
        end.terminal
            .contains("on this computer the store then opens only with the recovery key"),
        "{}",
        end.terminal
    );
    let kinds = slot_kinds(&sp);
    assert!(!kinds.contains(&SlotKind::Password), "{kinds:?}");
    assert!(
        kinds.contains(&SlotKind::OsPassword),
        "the account-password slot stays"
    );
}

/// The slot whose secret opens the window and confirms each leaf (G-FRESH's kinds).
#[derive(Clone, Copy, Debug)]
enum Opener {
    AccountPassword,
    LockPassword,
    RecoveryKey,
}

/// G-FRESH (B60, B71; acceptance 2): a default store given a lock password, then one terminal:
/// `unlock` with `opener`'s secret opens its window; inside it `lock slot add os-password` and
/// `lock slot remove password` each still ask a fresh secret — `opener`'s is taken — and the
/// window is still open after both (no key changed); `lock now` closes it.
fn fresh_inside_a_window(opener: Opener) {
    let _one = one_at_a_time();
    let (sp, script) = scripted(VERIFIED);
    let key = default_store(&sp);
    add_lock_password(&sp);
    rewrite(&script, VERIFIED);
    let secret = match opener {
        Opener::AccountPassword => ACCOUNT.to_string(),
        Opener::LockPassword => PASSWORD.to_string(),
        Opener::RecoveryKey => key,
    };
    let mut t = Terminal::start(
        &sp,
        r#""$1" unlock; echo "step: unlock $?"
"$1" lock slot add os-password; echo "step: add $?"
"$1" lock slot remove password; echo "step: remove $?"
"$1" lock status; echo "step: status $?"
"$1" lock now; echo "step: now $?""#,
    );
    t.shows("Account password, lock password or recovery key: ", 1);
    t.type_line(&secret);
    assert_eq!(t.step(), "unlock 0", "{opener:?}: {}", t.screen());
    t.shows(TO_CONFIRM, 1);
    t.type_line(&secret);
    t.shows(ACCOUNT_ASKED, 1);
    t.type_line(ACCOUNT);
    assert_eq!(t.step(), "add 0", "{opener:?}: {}", t.screen());
    t.shows(TO_CONFIRM, 2);
    t.type_line(&secret);
    assert_eq!(t.step(), "remove 0", "{opener:?}: {}", t.screen());
    assert_eq!(t.step(), "status 0", "{opener:?}: {}", t.screen());
    assert!(
        t.stdout().contains("This terminal:  unlocked"),
        "{opener:?}: the window ended:\n{}",
        t.stdout()
    );
    assert_eq!(t.step(), "now 0", "{opener:?}: {}", t.screen());
    let screen = t.finish();
    assert_eq!(
        screen.matches(TO_CONFIRM).count(),
        2,
        "{opener:?}: each leaf asked once, inside the window:\n{screen}"
    );
    assert!(!slot_kinds(&sp).contains(&SlotKind::Password), "{opener:?}");
    assert_eq!(checks(&script), 1, "{opener:?}: the add's one check");
}

#[test]
fn g_fresh_with_the_account_password() {
    fresh_inside_a_window(Opener::AccountPassword);
}

#[test]
fn g_fresh_with_the_lock_password() {
    fresh_inside_a_window(Opener::LockPassword);
}

#[test]
fn g_fresh_with_the_recovery_key() {
    fresh_inside_a_window(Opener::RecoveryKey);
}
