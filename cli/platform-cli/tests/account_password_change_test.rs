// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! d4b-f Task 1 (WI-1031): the account-password-change note (`SlotNote::AccountPasswordChanged`,
//! B41) as the real `lock status` and `lock slot list` show it, over a synthetic prepared store
//! in an isolated sandbox — one `common::spawn::Spawn` per case, and the scripted
//! account-password stand-in (`APPRAFTER_TEST_OS_SLOTS`, B15, B16) playing the system: Linux's
//! day clock and macOS's whole-second clock among its answers. No case here reaches PAM, this
//! computer's machine id or any real account, and no secret is in what these tests print: the
//! fixture's password is a never-real literal and the asserts name only the note's words. The
//! full report is the one reader of the typed change time, so the last case proves a
//! prompt-opening `lock off` — the prompt path — spends no `Status` call at all, and says no
//! change. WI-1043 closes the doctor gap with the same facts: a real `doctor --no-ping` on the
//! enrolled (locked) store says the change once, from the report's typed date — a confirmed
//! later day only, never on the same day or another computer — with no account-password check
//! and no prompt; the tool rows doctor probes are GOTCHA-66 stand-ins. Unix, as the stand-in's
//! spawns are. Built only with the dev-only feature
//! `test-os-slots` (`cargo test --all-features`, every CI leg); a plain build compiles this
//! target empty.
#![cfg(all(unix, feature = "test-os-slots"))]

mod common;

use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

use apprafter_core::vault::{SlotBody, SlotKind, VaultFile};
use common::spawn::Spawn;
use common::terminal::{converse, line, shown_recovery_key, Ended, Step};

const TOKEN: &str = "dddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddd";
/// The account password the stand-in's system takes (25 characters: no short-password
/// question). A fixture, never a real secret.
const ACCOUNT: &str = "walker-account-password-1";
/// The variable that names the stand-in's script (`src/os_slots.rs`).
const STAND_IN: &str = "APPRAFTER_TEST_OS_SLOTS";
/// Every case's script starts so: Linux, `walker` on `box-a`, a usable password, the stand-in's
/// own machine id.
const DEFAULTS: &str = "os linux\naccount walker\nhost box-a\nstatus usable\n";
/// The system takes ACCOUNT.
const VERIFIED: &str = "check verified-if walker-account-password-1\n";
/// A machine id that is not the stand-in's: a slot made with the default one is another
/// computer's here (B70, B76).
const OTHER_MACHINE: &str = "machine-id 8888888888888888888888888888888f\n";
/// The note's words (`apprafter_core::lock::text::note_line`), as both commands print it.
const CHANGED_NOTE: &str =
    "your account password changed after it was added: it still opens with the previous one";
const CONFIRM: &str = "Type the recovery key to confirm you saved it";

/// One run that derives keys at a time.
fn one_at_a_time() -> MutexGuard<'static, ()> {
    static ONE: Mutex<()> = Mutex::new(());
    ONE.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A scratch machine whose children read the stand-in's script — DEFAULTS, then `lines`, the
/// last line of a keyword winning — holding `prod` (TOKEN) in a store in files; and the script's
/// path.
fn scripted(lines: &str) -> (Spawn, PathBuf) {
    let sp = Spawn::new();
    let script = sp.path("os-slots.script");
    std::fs::write(&script, format!("{DEFAULTS}{lines}")).unwrap();
    let sp = sp.with_env(STAND_IN, &script);
    seeded(&sp);
    (sp, script)
}

/// `prod` (TOKEN), the CLI default, in a store in files (as `lock_slots_test.rs` seeds it).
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

/// The default run: the account password, then the recovery key typed back — the store that
/// opens with this computer's account password here (the stand-in's synthetic check, never the
/// runner's OS).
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

fn type_key(terminal: &str) -> Vec<u8> {
    format!("{}\r", shown_recovery_key(terminal)).into_bytes()
}

/// The prepared store's account-password slot's `enrolled_at`, read from the vault's header
/// alone — the enrolment time every case sets the typed change time against.
fn enrolled_at(sp: &Spawn) -> i64 {
    let bytes = std::fs::read(sp.store().join("vault")).unwrap();
    let vault = VaultFile::parse(&bytes).unwrap();
    let slot = vault
        .header()
        .slots
        .iter()
        .find(|slot| slot.kind == SlotKind::OsPassword)
        .expect("the prepared store's account-password slot");
    match &slot.body {
        SlotBody::OsPassword {
            enrolled_at: at, ..
        } => i64::try_from(*at).expect("an enrolment time in seconds"),
        body => panic!("the account slot's body: {body:?}"),
    }
}

/// An id as a row shows it: its first 8 characters (`apprafter_core::lock::text::short_id`).
fn short(id: &str) -> &str {
    &id[..8]
}

/// The ids of the vault's slots, in its header's order.
fn slot_ids(sp: &Spawn) -> Vec<String> {
    let bytes = std::fs::read(sp.store().join("vault")).unwrap();
    VaultFile::parse(&bytes)
        .unwrap()
        .header()
        .slots
        .iter()
        .map(|slot| slot.id.to_string())
        .collect()
}

/// The stand-in's call log beside `script` (d4b-d: `<script>.calls`), without its first line.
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

/// The command without a terminal: its exit, its stdout, its stderr squeezed.
fn run(sp: &Spawn, args: &[&str]) -> (Option<i32>, String, String) {
    let out = sp.cmd(args).output().expect("run apprafter");
    (
        out.status.code(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

/// How many account-password checks the system was asked to make.
fn checks(script: &Path) -> usize {
    calls(script)
        .iter()
        .filter(|c| c.starts_with("Check"))
        .count()
}

/// A `status` line telling the password changed on `days` — Linux's coarse clock.
fn day_line(days: i64) -> String {
    let date = jiff::Timestamp::from_second(days * 86_400)
        .unwrap()
        .strftime("%Y-%m-%d");
    format!("status usable day {date}\n")
}

/// The account slot's rows as `lock slot list` prints them, ending with `last`.
fn account_rows(sp: &Spawn, last: &str) -> String {
    let under = " ".repeat(17); // "  " + the 15 columns a label starts under
    let id = slot_ids(sp)[0][..8].to_owned();
    format!(
        "  slot {id}  account password of walker on box-a\n{under}opens the store only on the \
         computer that made it; anyone with a copy of the vault and that computer's id can try \
         to guess it offline\n{under}whoever knows it can also change how the store opens\n\
         {under}{last}",
    )
}

/// WI-1031 acceptance 2: a confirmed later day — Linux's day clock — has the real
/// `lock slot list` say the change under this computer's account-password row alone, exit 0
/// without a terminal, having spent no account-password check and left the store's bytes as
/// they were.
#[test]
fn a_later_day_is_said_by_lock_slot_list() {
    let _one = one_at_a_time();
    let (sp, script) = scripted(VERIFIED);
    let end = default_run(&sp);
    assert!(end.status.success(), "enrollment exited {}", end.status);
    let enrolled_at = enrolled_at(&sp);
    rewrite(&script, &day_line(enrolled_at / 86_400 + 1));
    let vault = std::fs::read(sp.store().join("vault")).unwrap();
    let store_yaml = std::fs::read(sp.store().join("store.yaml")).unwrap();
    let (code, out, err) = run(&sp, &["lock", "slot", "list"]);
    assert_eq!(code, Some(0), "{err}");
    assert!(out.contains(&account_rows(&sp, CHANGED_NOTE)), "{out}");
    assert_eq!(out.matches(CHANGED_NOTE).count(), 1, "{out}");
    let under = " ".repeat(17);
    assert!(
        !out.contains(&format!(
            "  slot {}  recovery key\n{under}",
            short(&slot_ids(&sp)[1])
        )),
        "the recovery key's row stays bare: {out}"
    );
    // The full report is the one reader of the typed change time: it was consulted, and no
    // account-password check was spent — no OS authentication (B13).
    assert!(
        calls(&script).iter().any(|c| c.starts_with("Status")),
        "{:?}",
        calls(&script)
    );
    assert_eq!(
        checks(&script),
        0,
        "the list spent no account-password check"
    );
    assert!(
        std::fs::read(sp.store().join("vault")).unwrap() == vault,
        "the report changed the vault"
    );
    assert_eq!(
        std::fs::read(sp.store().join("store.yaml")).unwrap(),
        store_yaml
    );
}

/// WI-1031 acceptance 2: the same note on a real `lock status`.
#[test]
fn a_later_day_is_said_by_lock_status() {
    let _one = one_at_a_time();
    let (sp, script) = scripted(VERIFIED);
    let end = default_run(&sp);
    assert!(end.status.success(), "enrollment exited {}", end.status);
    rewrite(&script, &day_line(enrolled_at(&sp) / 86_400 + 1));
    let (code, out, err) = run(&sp, &["lock", "status"]);
    assert_eq!(code, Some(0), "{err}");
    assert!(out.contains("Slots:"), "{out}");
    assert_eq!(out.matches(CHANGED_NOTE).count(), 1, "{out}");
}

/// WI-1031 acceptance 1, 2: a confirmed later second — macOS's clock — is said; the equal
/// second, an earlier one, the same day, a pre-epoch day and no answer at all are not, though
/// the full report asked each time.
#[test]
fn only_a_confirmed_later_change_is_said() {
    let _one = one_at_a_time();
    let (sp, script) = scripted(VERIFIED);
    let end = default_run(&sp);
    assert!(end.status.success(), "enrollment exited {}", end.status);
    let enrolled_at = enrolled_at(&sp);
    let says = |lines: &str| {
        rewrite(&script, lines);
        let (code, out, err) = run(&sp, &["lock", "slot", "list"]);
        assert_eq!(code, Some(0), "{err}");
        out
    };
    let at = |secs: i64| format!("status usable at {secs}\n");
    assert!(
        says(&at(enrolled_at + 1)).contains(CHANGED_NOTE),
        "a later second is said"
    );
    for (name, lines) in [
        ("the equal second", at(enrolled_at)),
        ("an earlier second", at(enrolled_at - 1)),
        ("a time before the epoch", at(0)),
        ("the same day", day_line(enrolled_at / 86_400)),
        ("a pre-epoch day", day_line(1)),
        ("no answer", String::new()),
    ] {
        let out = says(&lines);
        assert!(
            !out.contains(CHANGED_NOTE),
            "{name} must say no change: {out}"
        );
        assert!(
            calls(&script).iter().any(|c| c.starts_with("Status")),
            "{name}: the report still asked, and earned nothing"
        );
    }
}

/// WI-1031 acceptance 1: a later change cannot be invented for another computer's slot, nor
/// where this AppRafter could not ask this computer at all — the stand-in's machine id
/// replaced, then the backend fenced away — while the same script says the change on the
/// computer that made the slot.
#[test]
fn another_computer_and_a_fenced_client_cannot_invent_it() {
    let _one = one_at_a_time();
    let (sp, script) = scripted(VERIFIED);
    let end = default_run(&sp);
    assert!(end.status.success(), "enrollment exited {}", end.status);
    let later_day = day_line(enrolled_at(&sp) / 86_400 + 1);
    // Another computer: the slot does not open here, and no change is said of it.
    rewrite(&script, &format!("{OTHER_MACHINE}{later_day}"));
    let (code, out, err) = run(&sp, &["lock", "slot", "list"]);
    assert_eq!(code, Some(0), "{err}");
    assert!(
        out.contains("made on another computer, or before this computer's id changed"),
        "{out}"
    );
    assert!(!out.contains(CHANGED_NOTE), "{out}");
    assert!(
        !calls(&script).iter().any(|c| c.starts_with("Status")),
        "an unrelated computer queried password status"
    );
    // The fence: no backend at all — the same script, its variable gone — says "not checked
    // here", never a change.
    let done = sp
        .cmd(&["lock", "slot", "list"])
        .env_remove(STAND_IN)
        .output()
        .expect("run apprafter");
    assert_eq!(done.status.code(), Some(0));
    let out = String::from_utf8_lossy(&done.stdout).into_owned();
    assert!(
        out.contains(
            "not checked here: this AppRafter could not ask this computer whether it opens here"
        ),
        "{out}"
    );
    assert!(!out.contains(CHANGED_NOTE), "{out}");
}

/// WI-1031 acceptance 1: the change time is the full report's question alone. A prompt that
/// opens the store — `lock off` at its terminal, the script answering a change the report
/// would say — asks the system for no `Status` at all, opens with the account password as
/// ever, and never says the change.
#[test]
fn the_prompt_path_asks_no_change_time() {
    let _one = one_at_a_time();
    let (sp, script) = scripted(VERIFIED);
    let prepared = default_run(&sp);
    assert!(
        prepared.status.success(),
        "enrollment exited {}",
        prepared.status
    );
    let enrolled_at = enrolled_at(&sp);
    // A confirmed later second, as macOS would tell it — what the report would say and a
    // prompt must not ask.
    rewrite(
        &script,
        &format!("status usable at {}\n", enrolled_at + 1_000_000),
    );
    let end = converse(
        &sp,
        &["lock", "off"],
        &[
            Step::Expect("Account password or recovery key of "),
            line(ACCOUNT),
        ],
    );
    assert!(end.status.success(), "lock off exited {}", end.status);
    let log = calls(&script);
    assert!(
        log.iter().any(|c| c.starts_with("MachineId")),
        "the prompt judged which slots it tries: {log:?}"
    );
    assert!(
        !log.iter().any(|c| c.starts_with("Status")),
        "the prompt path asked the change time: {log:?}"
    );
    assert!(!end.terminal.contains(CHANGED_NOTE));
}

/// The doctor row for the changed slot (`apprafter_core::doctor::account_password_rows`), for
/// the prepared store's account-password slot — the label `DEFAULTS` names.
const DOCTOR_CHANGED_TITLE: &str =
    "The account password changed after the `account password of walker on box-a` slot was added";
/// That row's fix (`CHANGED_ACCOUNT_PASSWORD_FIX` in `apprafter_core::doctor`): the previous
/// password or the recovery key, and the shipped command that lists the store's slots.
const DOCTOR_CHANGED_ADVICE: &str = "Changing your account password does not update this slot. \
     Use the previous password or the recovery key. `apprafter lock slot list` shows which \
     methods can open the store on this computer.";

/// WI-1043 acceptance 1: the date fact carries through `SlotView` into a real
/// `doctor --no-ping` on the enrolled (still locked) store — exactly one changed-password
/// warning, with the previous-password/recovery-key advice — read from the report's typed
/// change time, having spent no account-password check (no OS authentication, B13), asking no
/// password and no provider (`--no-ping`, and the spawn's closed Hetzner port), and writing no
/// vault byte. The tool rows stand in for the real ones (GOTCHA-66); the machine-limit rows
/// doctor also shows on a locked store depend on the host running the suite, so nothing here
/// asserts them (as `locked_doctor_test.rs` does), and the store is never opened.
#[test]
fn doctor_warns_once_on_a_confirmed_later_day() {
    let _one = one_at_a_time();
    let tools = common::stand_in::tool_stand_ins(cli_core::tools::ALL);
    let (sp, script) = scripted(VERIFIED);
    let sp = sp.with_path(tools.path().to_path_buf());
    let end = default_run(&sp);
    assert!(end.status.success(), "enrollment exited {}", end.status);
    let enrolled_at = enrolled_at(&sp);
    rewrite(&script, &day_line(enrolled_at / 86_400 + 1));
    let vault = std::fs::read(sp.store().join("vault")).unwrap();
    let (code, out, err) = run(&sp, &["doctor", "--no-ping"]);
    assert_eq!(code, Some(0), "{err}");
    assert_eq!(out.matches(DOCTOR_CHANGED_TITLE).count(), 1, "{out}");
    assert_eq!(out.matches(DOCTOR_CHANGED_ADVICE).count(), 1, "{out}");
    // The report was consulted (the typed change time), and it cost no OS authentication.
    assert!(
        calls(&script).iter().any(|c| c.starts_with("Status")),
        "{:?}",
        calls(&script)
    );
    assert_eq!(
        checks(&script),
        0,
        "doctor spent an account-password check: {:?}",
        calls(&script)
    );
    // doctor never opens the store: no account-password prompt, in either stream.
    assert!(!out.contains("Account password of walker"), "{out}");
    assert!(!err.contains("Account password of walker"), "{err}");
    assert!(
        std::fs::read(sp.store().join("vault")).unwrap() == vault,
        "doctor changed the vault"
    );
}

/// WI-1043 acceptance 1: the doctor warning needs the confirmed later date on the computer
/// that made the slot — the same day says none though the report asked, and another
/// computer's slot cannot invent one and is not asked about the change at all (as WI-1031's
/// `lock slot list` shows the same facts); neither run spends an account-password check.
#[test]
fn doctor_says_no_change_on_the_same_day_or_another_computer() {
    let _one = one_at_a_time();
    let tools = common::stand_in::tool_stand_ins(cli_core::tools::ALL);
    let (sp, script) = scripted(VERIFIED);
    let sp = sp.with_path(tools.path().to_path_buf());
    let end = default_run(&sp);
    assert!(end.status.success(), "enrollment exited {}", end.status);
    let enrolled_at = enrolled_at(&sp);
    // The same day: the change is not confirmed, though the report asked.
    rewrite(&script, &day_line(enrolled_at / 86_400));
    let (code, out, err) = run(&sp, &["doctor", "--no-ping"]);
    assert_eq!(code, Some(0), "{err}");
    assert!(
        !out.contains(DOCTOR_CHANGED_TITLE) && !out.contains(DOCTOR_CHANGED_ADVICE),
        "{out}"
    );
    assert_eq!(
        checks(&script),
        0,
        "doctor spent an account-password check: {:?}",
        calls(&script)
    );
    assert!(
        calls(&script).iter().any(|c| c.starts_with("Status")),
        "the report still asked, and earned nothing: {:?}",
        calls(&script)
    );
    assert!(!out.contains("Account password of walker"), "{out}");
    // Another computer: the slot does not open here — doctor says so — and no change is said,
    // nor asked of the stand-in's system.
    rewrite(
        &script,
        &format!("{OTHER_MACHINE}{}", day_line(enrolled_at / 86_400 + 1)),
    );
    let (code, out, err) = run(&sp, &["doctor", "--no-ping"]);
    assert_eq!(code, Some(0), "{err}");
    assert!(
        out.contains("slot does not open on this computer"),
        "the other computer's slot is a fact of its own: {out}"
    );
    assert!(
        !out.contains(DOCTOR_CHANGED_TITLE) && !out.contains(DOCTOR_CHANGED_ADVICE),
        "{out}"
    );
    assert_eq!(checks(&script), 0, "{:?}", calls(&script));
    assert!(
        !calls(&script).iter().any(|c| c.starts_with("Status")),
        "an unrelated computer was queried for password status: {:?}",
        calls(&script)
    );
}
