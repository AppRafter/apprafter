// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The key-change verbs' refusals (WI-1026; D.4b-e2): `lock rekey` without a controlling
//! terminal — on a recovery-only and on a lock-password store — and the plan's account
//! refusal where the `APPRAFTER_SANDBOX` fence is why the OS backend is absent, refused as
//! the fence's own `apprafter::sandbox::os_auth` diagnostic. Every run is the real
//! `apprafter` binary over one `common::spawn::Spawn` per case, the `APPRAFTER_SANDBOX`
//! variable set, no cluster, no provider: a refusal happens before any question is asked
//! and before anything is written, and the durable bytes prove it.
//!
//! The account slot is synthetic-only: the scripted stand-in (dev-only `test-os-slots`)
//! enrolls an account on a synthetic machine id, and the refused run itself has no stand-in
//! override — the fence refuses its backend, no system account check happens, the refused
//! run meets no terminal, and no secret reaches an assertion message. Every failure message
//! here is a count or a yes/no: no run's output is embedded in an assertion. The no-terminal
//! cases need no account at all: a plain build runs them.

#![cfg(unix)]

mod common;

use std::path::Path;
use std::sync::{Mutex, MutexGuard, PoisonError};

use apprafter_core::secrets::testing::locked_store;
use common::spawn::Spawn;
use common::terminal::{converse, line, shown_recovery_key, Step};

const TOKEN: &str = "eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee";
const PASSWORD: &str = "correct horse battery staple";
const NEW_PROMPT: &str = "New lock password for ";
const REPEAT: &str = "Repeat the lock password: ";
const CONFIRM: &str = "Type the recovery key to confirm you saved it";

/// The exact refusal `lock rekey` gives with no terminal (WI-1026's correction): short
/// truthful words — the terminal is always needed for the fresh secret, and a new
/// recovery key is only ever a may — true on a recovery-only and on a lock-password store
/// alike, with no enumeration of the questions a store may bring.
const REKEY_NO_TERMINAL: &str = "`apprafter lock rekey` needs a terminal to confirm a fresh \
     store secret and may show a new recovery key: run it in a terminal";
/// What the refusal must never say again: a new lock password stated flat, which a
/// recovery-only or account-only store is never asked and never given (the plan says so
/// itself).
const OLD_REKEY_NO_TERMINAL: &str =
    "asks for a fresh secret of the store, a new lock password and a recovery key shown once";
/// The conditional enumeration the correction retired: a noninteractive refusal need not
/// walk the questions a store may or may not bring.
const RETIRED_ENUMERATION: &str = "each kept way in";

/// One derivation-heavy case at a time: a plain build derives release keys.
fn one_at_a_time() -> MutexGuard<'static, ()> {
    static ONE: Mutex<()> = Mutex::new(());
    ONE.lock().unwrap_or_else(PoisonError::into_inner)
}

/// `prod` (TOKEN), the CLI default, in a store in files.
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

/// The typed form of the recovery key shown: its two lines, a space between.
fn type_key(terminal: &str) -> Vec<u8> {
    format!("{}\r", shown_recovery_key(terminal)).into_bytes()
}

/// One run without a terminal: its exit and its two pipes.
fn run(sp: &Spawn, args: &[&str]) -> (Option<i32>, String, String) {
    let out = sp.cmd(args).output().unwrap();
    (
        out.status.code(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

/// The bytes a refusal must leave alone: `store.yaml`, the vault, the target's marker.
fn frozen(root: &Path) -> Vec<(String, Option<Vec<u8>>)> {
    [
        root.join("store.yaml"),
        root.join("vault"),
        root.join("targets").join("prod").join("credentials.yaml"),
    ]
    .into_iter()
    .map(|p| (p.display().to_string(), std::fs::read(&p).ok()))
    .collect()
}

/// miette wraps a diagnostic to the width it finds; the words survive the wrap in order
/// (a word is never split), so an exact assertion reads them back with the wrap's own
/// glyphs gone and every whitespace run collapsed to one space.
fn squashed(text: &str) -> String {
    text.replace('│', " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// `lock on --lock-password` with PASSWORD, the recovery key typed back; returns the key
/// shown, for the cases that keep or retire it.
fn lock_on(sp: &Spawn) -> String {
    let end = converse(
        sp,
        &["lock", "on", "--lock-password"],
        &[
            Step::Expect(NEW_PROMPT),
            line(PASSWORD),
            Step::Expect(REPEAT),
            line(PASSWORD),
            Step::Expect(CONFIRM),
            Step::TypeFrom(type_key),
        ],
    );
    assert!(end.status.success(), "lock on exited {}", end.status);
    assert!(end.restored);
    shown_recovery_key(&end.terminal)
}

/// `lock rekey` with no terminal, refused before asking or writing, in the same short
/// truthful words on both store shapes — and on the recovery-only store the printed plan
/// itself says no lock password is added, which the refusal never contradicts.
#[test]
fn rekey_without_a_terminal_describes_only_askable_questions_on_a_recovery_only_and_a_lock_password_store(
) {
    let _one = one_at_a_time();
    // The lock-password store: the change would ask a new lock password, and the refusal
    // stays short and truthful about it.
    let sp = Spawn::new();
    seeded(&sp);
    lock_on(&sp);
    let before = frozen(&sp.store());
    let (code, stdout, stderr) = run(&sp, &["lock", "rekey"]);
    let said = squashed(&stderr);
    assert_eq!(code, Some(1), "the refusal did not exit 1");
    assert!(stdout.is_empty(), "the plan reached the stdout pipe");
    assert!(
        stderr.contains("apprafter::cli::usage_refused"),
        "the refusal was not the usage refusal"
    );
    assert!(
        said.contains(&squashed(REKEY_NO_TERMINAL)),
        "the refusal did not say the short truthful words"
    );
    assert!(
        !said.contains(OLD_REKEY_NO_TERMINAL),
        "the refusal still claims a flat new lock password"
    );
    assert!(
        !said.contains(RETIRED_ENUMERATION),
        "the refusal still enumerates the questions a store may bring"
    );
    assert!(frozen(&sp.store()) == before, "the refused run wrote");

    // The recovery-only store: the plan says itself that no lock password is added, so a
    // flat "a new lock password" would send its person looking for a question never asked.
    let sp = Spawn::new();
    let _made = locked_store(&sp.store(), &[("prod", Some(TOKEN))]);
    let before = frozen(&sp.store());
    let (code, stdout, stderr) = run(&sp, &["lock", "rekey"]);
    let said = squashed(&stderr);
    assert_eq!(code, Some(1), "the refusal did not exit 1");
    assert!(stdout.is_empty(), "the plan reached the stdout pipe");
    assert!(
        stderr.contains("This store has no lock password; the change will not add one."),
        "the plan did not say no lock password is added"
    );
    assert!(
        stderr.contains("apprafter::cli::usage_refused"),
        "the refusal was not the usage refusal"
    );
    assert!(
        said.contains(&squashed(REKEY_NO_TERMINAL)),
        "the refusal did not say the short truthful words"
    );
    assert!(
        !said.contains(OLD_REKEY_NO_TERMINAL),
        "the refusal still claims a flat new lock password"
    );
    assert!(
        !said.contains(RETIRED_ENUMERATION),
        "the refusal still enumerates the questions a store may bring"
    );
    assert!(frozen(&sp.store()) == before, "the refused run wrote");
}

/// The fenced account store (WI-1026), where the plan's refusal must name the sandbox
/// boundary instead of the machine. The stand-in (dev-only `test-os-slots`) enrolls the
/// account slot synthetically; the refused run itself has no stand-in override, so the
/// fence — never the machine — is why its backend is absent.
#[cfg(feature = "test-os-slots")]
mod fenced {
    use tempfile::TempDir;

    use crate::common::spawn::{Spawn, SANDBOX_PARENT};
    use crate::common::terminal::{converse, line, Step};
    use crate::{frozen, one_at_a_time, run, seeded, squashed, type_key, CONFIRM};

    /// The account password the stand-in's system takes (25 characters: no short-password
    /// question). Asserted over by yes/no only, never shown in a failure message.
    const ACCOUNT: &str = "walker-account-password-1";
    /// Every case's script starts so: Linux, `walker` on `box-a`, a usable password.
    const DEFAULTS: &str = "os linux\naccount walker\nhost box-a\nstatus usable\n";
    /// The system takes ACCOUNT.
    const VERIFIED: &str = "check verified-if walker-account-password-1\n";
    /// The synthetic machine id the store is enrolled under — the script names it in hex.
    const MACHINE_A_HEX: &str = "0102030405060708090a0b0c0d0e0f10";
    /// The fence's own diagnostic the plan refusal must carry (WI-1026's correction) —
    /// never the usage refusal, never the account refusal.
    const OS_AUTH_CODE: &str = "apprafter::sandbox::os_auth";
    /// The fence's words the refusal must carry (WI-1026).
    const FENCE_SAYS: &str = "the APPRAFTER_SANDBOX fence deliberately withholds this \
         computer's OS facts: the change is not planned inside the fence";
    /// The machine diagnosis the fence's words must never make.
    const MACHINE_DIAGNOSIS: &str = "machine id cannot be read";
    /// Advice the fence's words must never give: leaving the fence.
    const FENCE_OFF_ADVICE: &str = "outside `APPRAFTER_SANDBOX`";

    #[test]
    fn a_fenced_backend_names_the_sandbox_fence_when_the_plan_refuses_an_account_store() {
        let _one = one_at_a_time();
        // The scratch store two Spawn roots share; each fences it in.
        let scratch = TempDir::new_in(SANDBOX_PARENT).expect("scratch store root");
        let store = scratch.path().join("account-store");
        std::fs::create_dir_all(&store).expect("the store dir");
        let script = scratch.path().join("os-slots.script");
        std::fs::write(
            &script,
            format!("{DEFAULTS}machine-id {MACHINE_A_HEX}\n{VERIFIED}"),
        )
        .expect("the stand-in's script");

        // The synthetic enrollment: `lock on` checks the account password once — against
        // the stand-in, the only system-shaped call in this test, and it is scripted.
        let maker = Spawn::new()
            .with_store(&store)
            .with_env("APPRAFTER_TEST_OS_SLOTS", script.to_str().unwrap());
        seeded(&maker);
        let end = converse(
            &maker,
            &["lock", "on"],
            &[
                Step::Expect("It will open with your account password on this computer"),
                Step::Expect("Account password of walker: "),
                line(ACCOUNT),
                Step::Expect(CONFIRM),
                Step::TypeFrom(type_key),
            ],
        );
        assert!(end.status.success(), "the enrollment did not succeed");
        assert!(end.restored, "the enrollment left the terminal raw");
        drop(maker);

        // The refused run: the same isolated sandbox, no stand-in override, no terminal —
        // the fence refuses the real backend, and the plan refuses as the fence's own
        // os_auth diagnostic, never a machine diagnosis and never with leave-the-fence
        // advice.
        let refused = Spawn::new().with_store(&store);
        let before = frozen(&store);
        let (code, stdout, stderr) = run(&refused, &["lock", "rekey"]);
        let said = squashed(&stderr);
        assert_eq!(code, Some(1), "the refusal did not exit 1");
        assert!(stdout.is_empty(), "the plan reached the stdout pipe");
        assert!(
            stderr.contains(OS_AUTH_CODE),
            "the refusal was not the fence's os_auth diagnostic"
        );
        assert!(
            !stderr.contains("apprafter::cli::usage_refused"),
            "the refusal was the usage refusal, not the fence's own"
        );
        assert!(
            !stderr.contains("apprafter::secrets::account_password_refused"),
            "the refusal was the account refusal, not the fence's own"
        );
        assert!(
            said.contains(FENCE_SAYS),
            "the refusal did not name the fence's boundary"
        );
        assert!(
            !said.contains(MACHINE_DIAGNOSIS),
            "the refusal diagnosed this computer's machine"
        );
        assert!(
            said.contains("not a fault of this computer"),
            "the refusal did not say the boundary is not this computer's fault"
        );
        assert!(
            !said.contains(FENCE_OFF_ADVICE) && !said.contains("unset "),
            "the refusal advises leaving the fence"
        );
        assert!(frozen(&store) == before, "the refused run wrote");
        assert!(
            !stdout.contains(ACCOUNT) && !stderr.contains(ACCOUNT),
            "the typed account secret reached a pipe"
        );
    }
}
