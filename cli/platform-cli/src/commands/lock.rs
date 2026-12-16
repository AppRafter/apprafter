// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! `apprafter lock on` and `apprafter lock off` (ADR 0068 §5; D.4a T36, T37, T60; overview
//! §3.11; D.4b B55, B56): the two leaves over `apprafter_core::lock`. The core plans and
//! executes; this module shows the plan, holds the dialogue at the controlling terminal and
//! prints the result. Every secret is asked, and the recovery key shown, at the terminal itself
//! ([`Asker`]) — never on stdout or stderr, which a log or a pipe may keep: by default this
//! computer's account password, checked with the system once (`crate::os_slots`), or a new lock
//! password twice (O2) where this computer cannot check it or `--lock-password` asks for one;
//! the recovery key once and typed back whole (O12); the everyday slot's secret and the
//! recovery key for a resume, each opening its own slot (rule 4; team decision 2026-10-13); one
//! slot's secret for `lock off` (asked fresh, O11).

use std::path::Path;
use std::sync::Arc;

use apprafter_core::lock::text;
use apprafter_core::lock::{
    self, check_password, HelloKeyDeleted, HolderUnavailableReason, LockOffPayload, LockOffStart,
    LockOnInput, LockOnPayload, LockOnStart, LockReport, LockedOff, LockedOn, MachineLimit,
    PasswordAdvice, PasswordProblem, RecoveryKeyProblem, SlotOpened, SlotView, UnlockWindow,
};
use apprafter_core::lock::{FirstSecret, FirstStep};
use apprafter_core::lock::{HostOs, LockOnWay, SlotFacts, WayFallback};
use apprafter_core::secrets::{LockSlotKind, SecretsMode, StoreId, STORE_FILE};
use apprafter_core::vault::{
    ConfirmedRecoveryKey, KdfPolicy, RecoveryKey, DEFAULT_UNLOCK_TIMEOUT_MIN,
};
use apprafter_core::{
    CancellationToken, ChangeAction, Context, CoreError, CoreResult, Event, Plan, PlannedChange,
    Reporter, SecretString, Zeroizing,
};
use cli_core::{CliError, LockPhase, LockedWhy};

use crate::cli::LockCommand;
use crate::commands::target::completed;
use crate::context::{cli_context, diagnostic_context, ProcessEnv};
use crate::holder::protocol::HolderUnavailable;
use crate::holder::spawn::HolderStarted;
use crate::os_slots::OsSlots;
use crate::prompt::words::SecretWords;
use crate::prompt::{Asker, PromptError, Terminal};
use crate::render::core_error::{report, report_with_help};
use crate::render::reporter::CliReporter;
use crate::vault_access::{ask_and_open_saying, prompt_refusal, sentence, ATTEMPTS};
use crate::{holder_window, limits_client};

/// C11.
pub(crate) const REPEAT: &str = "Repeat the lock password: ";
/// C12.
pub(crate) const DIFFER: &str = "The two passwords differ. Try again.\n";
/// O2: the two refusals that replace a minimum.
pub(crate) const EMPTY: &str = "The lock password cannot be empty.\n";
const KEY_SHAPED_REFUSED: &str = "That has the shape of a recovery key, so it would never be \
                                  tried as a password. Choose another.\n";
/// O2: after C13.
const ANYWAY: &str = "Use it anyway? [y/N] ";
/// C15, as §3.11 amends it (O12).
pub(crate) const CONFIRM: &str = "Type the recovery key to confirm you saved it (the \
                       `APPRAFTER-RECOVERY-KEY-1` prefix is optional): ";
/// A resume's answer that is not the slot's secret (C29's resume form).
pub(crate) const NOT_THE_PASSWORD: &str = "That is not the lock password of this store.\n";
pub(crate) const NOT_THE_KEY: &str = "That is not the recovery key of this store.\n";
pub(crate) const NOT_THE_ACCOUNT_PASSWORD: &str =
    "That is not the account password this store's slot on this computer was made with.\n";
/// D.4b B55, B56 (d4b-e1a): the account password's check, said before its prompt.
pub(super) const ACCOUNT_CHECK_NOTE: &str =
    "Your account password is checked with the system once, now. \
                                  Type it at the prompt — a fingerprint reader does not count — \
                                  and know that a wrong one may count as a failed login on \
                                  systems that lock an account after failed logins.\n";
/// B75 (2): an empty entry where this account's password status could not be read.
const EMPTY_ENTRY_FELL_BACK: &str = "You pressed Enter on an empty line, so this account has no \
                                     password: the store gets a separate lock password instead.\n";
/// c3's Deviation 7: an empty entry where the account has a password is asked again.
const HAS_A_PASSWORD: &str = "This account has a password: type it, or press Ctrl-C and run \
                              `apprafter lock on --lock-password` for a separate lock \
                              password.\n";
/// B55: what the default way is, in the plan, before its costs (B61, B70, B76).
const ACCOUNT_WAY: &str = "It will open with your account password on this computer — checked \
                           with the system once, now — and with a recovery key you keep away \
                           from this computer.\n";
/// B55, B61 (F7): the way back to a separate lock password, said before anything is asked.
const LOCK_PASSWORD_INSTEAD: &str = "To protect it with a separate lock password instead, press \
                                     Ctrl-C now and run `apprafter lock on --lock-password`.\n";
/// B2: after a short account password the system took.
pub(super) const ADD_ANYWAY: &str = "Add it anyway? [y/N] ";
/// B2: a short account password declined, after the check and before any recovery key.
const NOT_ADDED: &str = "Nothing was written. `apprafter lock on --lock-password` protects the \
                         store with a separate lock password instead.\n";
/// D.4b B80: before a new recovery key is shown, when it starts to open the store.
const KEY_VALID_WHEN: &str = "This recovery key opens the store only when AppRafter says Locked.\n";
/// C14 for a lock password: where the recovery key opens the store.
const OPENS_WITHOUT_LOCK_PASSWORD: &str = "It opens this store if the lock password is lost. \
                                           AppRafter cannot open a locked store without its \
                                           lock password or its recovery key.";
/// C14 for this computer's account password (D.4b B70).
const OPENS_WITHOUT_ACCOUNT_PASSWORD: &str = "It opens this store where your account password \
                                              does not: on another computer, after you \
                                              reinstall the system, or once this computer's \
                                              id changes. AppRafter cannot open a locked \
                                              store without one of its secrets.";
/// B80, for a store of nothing but its recovery key (a key change on one): what the new key
/// opens, where no typed way in remains.
const OPENS_WITHOUT_ANYTHING_TYPED: &str = "It opens this store by itself: nothing else opens \
     it. AppRafter cannot open a locked store without its recovery key.";
/// D.4b (d4b-c3's Deviation 10, d4b-e1a): an interrupted run this AppRafter cannot finish, and
/// its one way out.
const CANNOT_FINISH: &str = "This AppRafter cannot finish that run: besides the recovery key, its \
                             vault has no slot this AppRafter opens (a Windows Hello slot that a \
                             newer AppRafter made, say). `apprafter lock off` backs it out with \
                             the recovery key, and a new `apprafter lock on` then makes a new \
                             vault and a new recovery key. Until then commands that need the \
                             store's secrets refuse, because some may be only in the vault.";
/// C8.
const AGENT_NOTE: &str = "This stops an AI agent that runs AppRafter as you from reading \
                          these secrets or using them without you. It does not stop a program \
                          that sets out to capture what you type: for that, run agents under a \
                          separate OS account or in a sandbox (guide: Protecting secrets from \
                          agents).\n";
/// C23.
const CLEAR_AGAIN: &str = "The secrets will be on disk in clear again: any program running \
                           as you, an AI agent included, can read them.\n";
/// D.4b-e2 Task 6: what `lock off` says after a wrong opener at an interrupted key change's
/// store — earlier secrets may still open its vault, and which recovery key is valid depends
/// on whether the change wrote its replacement — so the person tries the earlier secret they
/// may still have. Said, never promised: no way in is named that a prompt does not try, no
/// question added, nothing typed logged or kept.
const ROTATE_RETRY: &str =
    "An earlier secret of this store may still open its vault: the interrupted key change \
     may not have written its replacement, and which recovery key is valid depends on \
     whether it did. If you still have an earlier lock password, account password or \
     recovery key, try it.\n";

pub(crate) fn run(action: LockCommand) -> miette::Result<()> {
    match action {
        LockCommand::On {
            timeout,
            lock_password,
        } => on(&Terminal, timeout, lock_password),
        LockCommand::Off => off(&Terminal),
        LockCommand::Rekey => super::lock_rotate::rotate(&Terminal, lock::RotateKind::Rekey),
        LockCommand::Recovery => super::lock_rotate::rotate(&Terminal, lock::RotateKind::Recovery),
        LockCommand::Now => now(),
        LockCommand::Status => status(),
        LockCommand::Slot { action } => super::lock_slots::run(action),
    }
}

/// The store root as the person reads it, and its targets in words.
pub(crate) fn named(ctx: &Context) -> (String, String) {
    let shown = cli_core::paths::abbreviate_home(ctx.config_root(), ctx.home_dir());
    let names = cli_core::list_target_names(&ctx.store()).unwrap_or_default();
    let targets = if names.is_empty() {
        "no targets".to_string()
    } else {
        format!("targets: {}", names.join(", "))
    };
    (shown, targets)
}

/// The progress of a lock flow (surface C16): each stage as it starts, on stderr; notices and
/// warnings as every command prints them.
pub(crate) struct Progress;

impl Reporter for Progress {
    fn report(&self, event: Event) {
        match &event {
            Event::Stage { title, .. } => eprintln!("  {title}"),
            _ => CliReporter.report(event),
        }
    }
}

/// `lock on`'s plan refused (D.4b, d4b-c3's Deviation 10): an interrupted run whose vault this
/// AppRafter cannot finish is `lock_incomplete` when it is planned, with help that names `lock
/// off` alone — `lock_incomplete`'s own help also names `lock on` again, which refuses it the
/// same way. An interrupted `lock off` keeps its own help.
fn plan_refused(e: CoreError) -> miette::Report {
    if matches!(
        e,
        CoreError::Cli(CliError::LockIncomplete {
            phase: LockPhase::Locking,
            ..
        })
    ) {
        return report_with_help(e, CANNOT_FINISH);
    }
    report(e)
}

fn on(asker: &dyn Asker, timeout: Option<u32>, lock_password: bool) -> miette::Result<()> {
    crate::vault_access::insecure_kdf_note();
    let ctx = crate::context::cli_context()?;
    let root = ctx.config_root().to_path_buf();
    let (shown, targets) = named(&ctx);
    // D.4b B55, B88 (d4b-e1a): this computer's everyday way unless `--lock-password` asks for
    // a separate lock password; its facts come from the os-slots glue, one call each in B88's
    // order — under APPRAFTER_SANDBOX's fence none at all (B82). `--lock-password` makes no
    // backend at all: it reads no fact (critic round, finding 6).
    let slots = if lock_password {
        Arc::new(OsSlots::absent())
    } else {
        crate::os_slots::process()
    };
    let asked = if lock_password {
        lock::WayAsked::LockPassword
    } else {
        lock::WayAsked::Everyday(&*slots)
    };
    let mut plan = lock::plan_on(&ctx, timeout, asked).map_err(plan_refused)?;
    if let LockOnStart::AlreadyLocked = plan.payload.start() {
        match timeout {
            None => println!("The target store at {shown} is already locked."),
            Some(minutes) => {
                let set = lock::set_unlock_timeout(&ctx, minutes, &CliReporter).map_err(report)?;
                println!("Unlock windows of {shown} now last {set} min (0: every command asks).");
            }
        }
        return Ok(());
    }
    let os = slots.os();
    if !asker.present() {
        // D.4b B55 (F4): why this run would take a lock password, first — as `lock off` shows
        // its plan without a terminal; target names and paths, so printable only.
        if let Some(head) = fallback_head(plan.payload.fallback(), os) {
            eprint!("{}", crate::prompt::printable(&head));
        }
        return Err(miette::Report::new(no_terminal(plan.payload.way())));
    }
    let refused = prompt_refusal(&root);
    asker
        .tell(&on_plan_text(&ctx, &plan, &shown, &targets, os))
        .map_err(|e| miette::Report::new(refused(e)))?;
    let input = match plan.payload.start().clone() {
        LockOnStart::Resume { id, everyday } => {
            asker
                .tell(&resume_intro(&shown, everyday, lock_password))
                .map_err(|e| miette::Report::new(refused(e)))?;
            let opened = ask_slot(asker, &root, &id, everyday, everyday, &shown)
                .map_err(miette::Report::new)?;
            let recovery = ask_slot(
                asker,
                &root,
                &id,
                LockSlotKind::RecoveryKey,
                everyday,
                &shown,
            )
            .map_err(miette::Report::new)?;
            LockOnInput::Resume {
                everyday: opened,
                recovery,
            }
        }
        LockOnStart::New { restart } => {
            if restart {
                asker
                    .tell(&format!(
                        "An earlier `apprafter lock on` on {shown} stopped before it wrote the \
                         vault: the recovery key shown then is not valid; a new one follows.\n"
                    ))
                    .map_err(|e| miette::Report::new(refused(e)))?;
            }
            let vault_shown = cli_core::paths::abbreviate_home(
                &root.join(apprafter_core::vault::VAULT_FILE),
                ctx.home_dir(),
            );
            new_input(asker, &mut plan, &slots, &shown, &vault_shown, &root)
                .map_err(miette::Report::new)?
        }
        LockOnStart::AlreadyLocked => unreachable!("answered above"),
    };
    // After the first slot's step: an empty entry may have moved a new run to a lock password.
    let everyday = everyday_of(&plan);
    let shown_slot = recovery_slot(&plan);
    eprintln!("Locking...");
    let done = completed(
        lock::execute_on(&ctx, plan, input, &Progress, &CancellationToken::new())
            .map_err(report)?,
    )?;
    print!(
        "{}",
        on_result(&done, &shown, everyday, shown_slot.as_deref())
    );
    Ok(())
}

fn off(asker: &dyn Asker) -> miette::Result<()> {
    let ctx = crate::context::cli_context()?;
    let root = ctx.config_root().to_path_buf();
    let (shown, _) = named(&ctx);
    let plan = lock::plan_off(&ctx).map_err(report)?;
    if let LockOffStart::NotLocked = plan.payload.start() {
        println!("The target store at {shown} is not locked: its secrets are already in files.");
        return Ok(());
    }
    let text = off_plan_text(&plan, &shown);
    if asker.present() {
        asker
            .tell(&text)
            .map_err(|e| miette::Report::new(prompt_refusal(&root)(e)))?;
    } else {
        // Target names and paths, shown where a person may read them: printable only.
        eprint!("{}", crate::prompt::printable(&text));
    }
    let opened = match plan.payload.store_id() {
        Some(id) if plan.payload.needs_secret() => Some(
            ask_and_open_saying(
                asker,
                &root,
                id,
                "",
                &|words| confirm_question(words, &shown),
                off_retry_line(plan.payload.start()).unwrap_or(""),
                KdfPolicy::active(),
            )
            .map_err(miette::Report::new)?,
        ),
        _ => None,
    };
    // D.4a T56: this terminal's window ends before the vault goes, so no holder of it keeps
    // serving a copy of the vault (critic-d4a-e finding 14); one that does not answer and could
    // not be ended is named, and never stops `lock off` (rule 1).
    if let Some(said) = off_window_said(holder_window::end_window(&ctx)) {
        eprintln!("{said}");
    }
    eprintln!("Unlocking...");
    let done = completed(
        lock::execute_off(&ctx, plan, opened, &Progress, &CancellationToken::new())
            .map_err(report)?,
    )?;
    print!("{}", off_result(&done, &shown));
    Ok(())
}

/// What `lock off` says of this terminal's window, ended before the vault goes (D.4a T56): that
/// it closed; or, rule 1, that its holder does not answer and could not be ended — the store
/// goes back to files while that holder keeps the store's key until it is stopped. Never a
/// reason to stop `lock off`: a holder that hung must not keep a person from leaving the lock.
/// A key change's arms say the same after their vault has changed (B38).
pub(crate) fn off_window_said(ended: CoreResult<holder_window::Ended>) -> Option<String> {
    use holder_window::Ended;
    match ended {
        Ok(Ended::Closed | Ended::Stopped) => {
            Some("The unlock window in this terminal is closed.".to_string())
        }
        Ok(Ended::StillOpen { pid: Some(pid) }) => {
            let stop = if cfg!(windows) {
                format!("taskkill /F /PID {pid}")
            } else {
                format!("kill -9 {pid}")
            };
            Some(format!(
                "The unlock window in this terminal could not be ended: its holder (pid {pid}) \
                 does not answer, and keeps this store's key until it is stopped (`{stop}`)."
            ))
        }
        Ok(Ended::StillOpen { pid: None }) => Some(
            "The unlock window in this terminal could not be ended: its holder (an `apprafter` \
             process) does not answer, and keeps this store's key until it is stopped."
                .to_string(),
        ),
        Ok(Ended::None) | Err(_) => None,
    }
}

/// The question of a leaf that changes how the store opens or puts it back in files — `lock
/// off`, `lock slot add`, `lock slot remove` — over the kinds `words` names (D.4b B27, B60): any
/// one of the store's secrets confirms it. A store of a lock password and its recovery key keeps
/// D.4a's line byte for byte.
pub(super) fn confirm_question(words: &SecretWords, shown: &str) -> String {
    format!("{} of {shown}, to confirm: ", words.head())
}

/// The new lock password (O2; surface C10–C13 as §3.11 amends them): asked, refused only when
/// empty, too long or recovery-key shaped (asked again), repeated, and — under 15 characters
/// — kept only on `y` / `yes` after C13's warning.
pub(super) fn new_password(asker: &dyn Asker, shown: &str) -> Result<SecretString, PromptError> {
    loop {
        let password = asker.ask(&new_password_prompt(shown))?;
        let advice = match check_password(&password) {
            Ok(advice) => advice,
            Err(CoreError::LockPasswordRefused { reason }) => {
                asker.tell(password_problem_line(&reason))?;
                continue;
            }
            Err(other) => {
                asker.tell(&format!("{other}\n"))?;
                continue;
            }
        };
        let again = asker.ask(REPEAT)?;
        if again.expose() != password.expose() {
            asker.tell(DIFFER)?;
            continue;
        }
        if let Some(PasswordAdvice::Short { chars, recommended }) = advice {
            asker.tell(&short_password_line(chars, recommended))?;
            let answer = asker.answer(ANYWAY)?;
            if !matches!(answer.trim().to_ascii_lowercase().as_str(), "y" | "yes") {
                continue;
            }
        }
        return Ok(password);
    }
}

/// O2's question for a new lock password, naming the store (`lock on` here, `lock rekey`
/// the same way).
pub(crate) fn new_password_prompt(shown: &str) -> String {
    format!("New lock password for {shown}: ")
}

/// What the vault refuses a new lock password for (O2, T62): the words `lock on` says and
/// `lock rekey` says before it asks again.
pub(crate) fn password_problem_line(problem: &PasswordProblem) -> &'static str {
    match problem {
        PasswordProblem::Empty => EMPTY,
        PasswordProblem::RecoveryKeyShape => KEY_SHAPED_REFUSED,
        PasswordProblem::TooLong { .. } => {
            "A lock password can be at most 1024 bytes long. Choose a shorter one.\n"
        }
    }
}

/// O2's advice for a short lock password the run keeps (C13): `lock on` says it before
/// `Use it anyway?`; `lock rekey` says it and keeps (S21 — said, never refused).
pub(crate) fn short_password_line(chars: u32, recommended: u32) -> String {
    format!(
        "This lock password has {chars} characters; {recommended} or more is recommended. \
         Anyone who copies this store's vault file, an AI agent running as you included, \
         can try passwords against it offline, as fast as their hardware allows. A long \
         phrase is easier to type and harder to guess.\n"
    )
}

/// C14 with O8's sentences: the key, shown once with its slot's id after `head`'s words, and
/// what it opens — where the everyday way in does not (D.4b B70, B80). `everyday` `None`:
/// nothing typed remains, and the key opens the store by itself. `lock on` says
/// [`KEY_VALID_WHEN`]; a key change says the core's valid-when-done notice.
pub(crate) fn key_text(
    head: &str,
    shown: &str,
    vault_shown: &str,
    key: &SecretString,
    everyday: Option<LockSlotKind>,
    slot: &str,
) -> Zeroizing<String> {
    let mut text = Zeroizing::new(String::from(head));
    text.push_str(&format!(
        "Recovery key for {shown} · slot {slot} — shown only now; write the id on the paper \
         too:\n\n"
    ));
    for line in key.expose().lines() {
        text.push_str("    ");
        text.push_str(line);
        text.push('\n');
    }
    let opens = match everyday {
        Some(LockSlotKind::OsPassword) => OPENS_WITHOUT_ACCOUNT_PASSWORD,
        Some(_) => OPENS_WITHOUT_LOCK_PASSWORD,
        None => OPENS_WITHOUT_ANYTHING_TYPED,
    };
    text.push_str(&format!(
        "\n{opens} Keep the recovery key somewhere other than this computer. The recovery key \
         opens nothing without the vault file: include {vault_shown} in your backups; it is \
         encrypted. Clear this screen once it is saved.\n"
    ));
    text
}

/// `lock on`'s recovery-key text: [`key_text`] under its own notice (C14).
fn recovery_text(
    shown: &str,
    vault_shown: &str,
    key: &SecretString,
    everyday: LockSlotKind,
    slot: &str,
) -> Zeroizing<String> {
    key_text(
        KEY_VALID_WHEN,
        shown,
        vault_shown,
        key,
        Some(everyday),
        slot,
    )
}

/// The recovery key shown at the terminal, then typed back whole until it matches (T25, O12):
/// a mistake is told, never what was typed.
fn show_and_confirm(
    asker: &dyn Asker,
    key: RecoveryKey,
    shown: &str,
    vault_shown: &str,
    everyday: LockSlotKind,
    slot: &str,
) -> Result<ConfirmedRecoveryKey, PromptError> {
    let text = recovery_text(shown, vault_shown, &key.to_display(), everyday, slot);
    asker.tell(&text)?;
    let mut key = key;
    loop {
        let typed = asker.ask(CONFIRM)?;
        match key.confirm(typed.expose()) {
            Ok(confirmed) => return Ok(confirmed),
            Err((back, error)) => {
                key = back;
                asker.tell(&format!(
                    "{}. Type it again, or press Ctrl-C to stop (nothing has been changed).\n",
                    sentence(&RecoveryKeyProblem::from(error).message())
                ))?;
            }
        }
    }
}

/// A new run's secrets (D.4b B55, B56, B75): its first slot's — this computer's account
/// password, checked with the system once, or a new lock password — and only then the recovery
/// key that slot's step drew, shown and typed back (nothing is written before both). An empty
/// account password where the plan says it means "no password" moves the run to a lock
/// password; a password no slot holds is said and asked again; a check the system refused ends
/// the run. B2: a short account password the system took is kept only on `y`.
fn new_input(
    asker: &dyn Asker,
    plan: &mut Plan<LockOnPayload>,
    slots: &OsSlots,
    shown: &str,
    vault_shown: &str,
    root: &Path,
) -> Result<LockOnInput, CliError> {
    let refused = prompt_refusal(root);
    if plan.payload.way() == Some(LockOnWay::AccountPassword) {
        asker.tell(ACCOUNT_CHECK_NOTE).map_err(&refused)?;
    }
    let (first, key) = loop {
        let step = if plan.payload.way() == Some(LockOnWay::AccountPassword) {
            let question = account_prompt(
                slots.account_name().as_deref(),
                plan.payload.empty_entry_falls_back(),
            );
            let typed = asker.ask(&question).map_err(&refused)?;
            let empty = typed.expose().is_empty();
            let secret = FirstSecret::AccountPassword {
                typed,
                check: slots,
            };
            match lock::first_slot(plan, secret).map_err(crate::context::into_cli_error)? {
                // c3's Deviation 7: Enter where this account has a password is a slip.
                FirstStep::Mistake(_) if empty => {
                    asker.tell(HAS_A_PASSWORD).map_err(&refused)?;
                    continue;
                }
                step => step,
            }
        } else {
            let password = new_password(asker, shown).map_err(&refused)?;
            lock::first_slot(plan, FirstSecret::LockPassword(password))
                .map_err(crate::context::into_cli_error)?
        };
        match step {
            FirstStep::Ready { first, recovery } => break (first, recovery),
            FirstStep::FellBack => asker.tell(EMPTY_ENTRY_FELL_BACK).map_err(&refused)?,
            FirstStep::Mistake(e) => asker
                .tell(&format!("{}.\n", sentence(&e.to_string())))
                .map_err(&refused)?,
        }
    };
    if first.way() == LockOnWay::AccountPassword {
        if let Some(PasswordAdvice::Short { chars, recommended }) = first.advice() {
            asker
                .tell(&short_account_password(chars, recommended))
                .map_err(&refused)?;
            let answer = asker.answer(ADD_ANYWAY).map_err(&refused)?;
            if !matches!(answer.trim().to_ascii_lowercase().as_str(), "y" | "yes") {
                asker.tell(NOT_ADDED).map_err(&refused)?;
                return Err(CliError::Cancelled);
            }
        }
    }
    let everyday = everyday_of(plan);
    // D.4b B80: the key is shown with its slot's id, minted when the run was planned.
    let slot = recovery_slot(plan).ok_or_else(|| {
        CliError::Other("a new `lock on` run's plan holds no recovery slot id".to_string())
    })?;
    let recovery =
        show_and_confirm(asker, key, shown, vault_shown, everyday, &slot).map_err(&refused)?;
    Ok(LockOnInput::New { first, recovery })
}

/// A resume's question for the secret of a `kind` slot of the store `shown` (rule 4).
fn resume_question(kind: LockSlotKind, shown: &str) -> String {
    let what = match kind {
        LockSlotKind::Password => "Lock password",
        LockSlotKind::OsPassword => "Account password",
        _ => "Recovery key",
    };
    format!("{what} of {shown} (Enter alone if you no longer have it): ")
}

/// What a resume opens its everyday slot with, as its lines say it (D.4b B56).
fn opener_words(everyday: LockSlotKind) -> &'static str {
    match everyday {
        LockSlotKind::OsPassword => "your account password",
        LockSlotKind::WindowsHello => "Windows Hello",
        _ => "the lock password",
    }
}

/// A resume without one of its two secrets: the way out (team decision 2026-10-13), naming the
/// run's everyday slot (D.4b B56).
fn way_out(everyday: LockSlotKind) -> String {
    format!(
        "This `apprafter lock on` finishes only with both {} and the recovery key. Without one \
         of them, `apprafter lock off` backs out of it with the other, and a new `apprafter lock \
         on` makes a new vault and a new recovery key.\n",
        opener_words(everyday)
    )
}

/// A resume's first words (C20; D.4b B56): the vault it finishes opens with the everyday slot's
/// secret and the recovery key — and, with `--lock-password` on a run that chose another way,
/// that the flag is a new run's.
fn resume_intro(shown: &str, everyday: LockSlotKind, lock_password: bool) -> String {
    let opener = opener_words(everyday);
    let mut out = format!(
        "An earlier `apprafter lock on` on {shown} did not finish; finishing it. Before any \
         secret leaves the files, the vault it wrote is opened with {opener} and with the \
         recovery key.\n"
    );
    if lock_password && everyday != LockSlotKind::Password {
        out.push_str(&format!(
            "That run chose {opener}: `--lock-password` applies to a new `apprafter lock on`, \
             once `apprafter lock off` has backed this one out.\n"
        ));
    }
    out
}

/// One slot's secret for a resume (rule 4; team decision 2026-10-13): asked up to
/// [`ATTEMPTS`] times by its own question and opened for that slot alone
/// (`lock::open_slot_at`). A wrong secret or a mistyped key is told and costs one attempt.
/// Enter alone — the person no longer has it — or a third wrong answer ends the resume: the
/// way out ([`way_out`], naming `everyday`, the run's everyday slot) at the terminal, then
/// `lock_incomplete`, whose help says the same.
fn ask_slot(
    asker: &dyn Asker,
    root: &Path,
    id: &StoreId,
    kind: LockSlotKind,
    everyday: LockSlotKind,
    shown: &str,
) -> Result<SlotOpened, CliError> {
    let refused = prompt_refusal(root);
    let question = resume_question(kind, shown);
    // D.4b B56: an account-password slot opens only with this computer's machine id.
    let machine = crate::vault_access::slot_facts().machine_id().id().cloned();
    for _ in 0..ATTEMPTS {
        let secret = asker.ask(&question).map_err(&refused)?;
        if secret.expose().trim().is_empty() {
            break;
        }
        match lock::open_slot_at(root, id, kind, secret, machine.clone(), KdfPolicy::active()) {
            Ok(opened) => return Ok(opened),
            Err(CoreError::Cli(CliError::UnlockFailed { .. })) => asker
                .tell(match kind {
                    LockSlotKind::Password => NOT_THE_PASSWORD,
                    LockSlotKind::OsPassword => NOT_THE_ACCOUNT_PASSWORD,
                    _ => NOT_THE_KEY,
                })
                .map_err(&refused)?,
            Err(CoreError::RecoveryKeyInvalid { reason }) => asker
                .tell(&format!("{}.\n", sentence(&reason.message())))
                .map_err(&refused)?,
            Err(e) => return Err(crate::context::into_cli_error(e)),
        }
    }
    asker.tell(&way_out(everyday)).map_err(&refused)?;
    Err(CliError::LockIncomplete {
        store: root.to_path_buf(),
        phase: LockPhase::Locking,
    })
}

/// One plan line (surface C2–C6, C22; a key change's fates, B68): the action, what it acts
/// on, the detail.
pub(crate) fn plan_line(c: &PlannedChange) -> String {
    let action = match c.action {
        ChangeAction::Move => "move",
        ChangeAction::Create => "create",
        ChangeAction::Update => "update",
        ChangeAction::Delete => "delete",
        ChangeAction::Keep => "keep",
        ChangeAction::Replace => "replace",
        _ => "change",
    };
    let what = match c.kind.as_str() {
        "Credentials" => format!("Hetzner token of `{}`", c.object),
        // A key change's row for the caches as a whole (B65): the core's own words, not a
        // target's name to wrap in quotes.
        "Cache" if c.object == "cached secrets" => "cached secrets".to_string(),
        "Cache" => format!("cached secrets of `{}`", c.object),
        "AgeKey" if c.object == "this store" => "age key of this store".to_string(),
        "AgeKey" => format!("shared age key {}", c.object),
        _ => c.object.clone(),
    };
    let line = format!(
        "  {action:<7} {what:<34} {}",
        c.detail.as_deref().unwrap_or("")
    );
    format!("{}\n", line.trim_end())
}

/// `lock on`'s plan (C1–C9, O1's two notes; C7 without the window a later step opens), after
/// why it takes a lock password when it fell back (D.4b B55, B88), and — for this computer's
/// account password — what that way is and costs, before anything is asked (B61, B70, B76). A
/// test build said so on stderr already (`insecure_kdf_note`, T23).
fn on_plan_text(
    ctx: &Context,
    plan: &Plan<LockOnPayload>,
    shown: &str,
    targets: &str,
    os: HostOs,
) -> String {
    let mut out = fallback_head(plan.payload.fallback(), os).unwrap_or_default();
    out.push_str(&format!(
        "Lock the secrets of the target store at {shown} ({targets}):\n"
    ));
    for change in &plan.changes {
        out.push_str(&plan_line(change));
    }
    out.push_str(&format!(
        "  note    the SSH key {} that fetches kubeconfigs stays outside the vault: a program \
         running as you can use it to reach the nodes\n",
        cli_providers::hetzner_cloud::default_ssh_identity_path().display()
    ));
    out.push_str(
        "  note    while a command or the app uses a secret, it is in that process's memory \
         and, for a kubeconfig, in a file programs running as you can read\n",
    );
    // D.4a f Task 3: a plan that reads no shared key (no cache to move) names none.
    let reads_key = !plan.payload.keys().is_empty();
    if let (Some(path), true) = (&ctx.overrides().age_key, reads_key) {
        out.push_str(&format!(
            "The cached secrets are read with the age key at {} (APPRAFTER_AGE_KEY), and not \
             with the default one; once the store is locked the variable no longer applies.\n",
            path.display()
        ));
    }
    if plan.payload.way() == Some(LockOnWay::AccountPassword) {
        out.push_str(ACCOUNT_WAY);
        for note in plan.payload.notes() {
            out.push_str(text::plan_note_line(note, LockSlotKind::OsPassword));
            out.push('\n');
        }
        out.push_str(LOCK_PASSWORD_INSTEAD);
    }
    out.push_str(&format!(
        "Unlock window: {} min (`--timeout` changes it). Once locked, a command that needs \
         these secrets asks for {} in its terminal, and a command with no terminal is refused. \
         HCLOUD_TOKEN and APPRAFTER_AGE_KEY no longer stand in for the store's secrets.\n",
        plan.payload.timeout_min(),
        secret_words(everyday_of(plan))
    ));
    out.push_str(AGENT_NOTE);
    out
}

/// The slot a store opens with every day, as a plan says it (D.4b B55, B56): the resumed
/// vault's, or the new run's way — a lock password when it fell back.
fn everyday_of(plan: &Plan<LockOnPayload>) -> LockSlotKind {
    match (plan.payload.start(), plan.payload.way()) {
        (LockOnStart::Resume { everyday, .. }, _) => *everyday,
        (_, Some(LockOnWay::AccountPassword)) => LockSlotKind::OsPassword,
        (_, Some(LockOnWay::WindowsHello)) => LockSlotKind::WindowsHello,
        _ => LockSlotKind::Password,
    }
}

/// The recovery key's slot id as surfaces show it — its first 8 hex characters (D.4b B80) —
/// minted when a new run was planned; `None` for a resume or a store locked already.
fn recovery_slot(plan: &Plan<LockOnPayload>) -> Option<String> {
    let id = plan.payload.recovery_slot_id()?;
    Some(text::short_id(&id.to_string()).to_owned())
}

/// What a command of a locked store asks for, by its everyday slot (C7, C16; D.4b B55; a
/// key change's outcome says the same, B68 — the recovery key where nothing typed remains).
pub(crate) fn secret_words(everyday: LockSlotKind) -> &'static str {
    match everyday {
        LockSlotKind::OsPassword => "your account password or the recovery key",
        LockSlotKind::WindowsHello => "Windows Hello or the recovery key",
        LockSlotKind::RecoveryKey => "the recovery key",
        _ => "the lock password or the recovery key",
    }
}

/// What a locked store opens with, by its everyday slot (C16; D.4b B55; a key change's
/// outcome says the same — the recovery key where nothing typed remains).
pub(crate) fn opened_by_words(everyday: LockSlotKind) -> &'static str {
    match everyday {
        LockSlotKind::OsPassword => "your account password on this computer or the recovery key",
        LockSlotKind::WindowsHello => "Windows Hello on this computer or the recovery key",
        LockSlotKind::RecoveryKey => "the recovery key",
        _ => "the lock password or the recovery key",
    }
}

/// The interrupted key change's retry line — the upstream private `ROTATE_RETRY` const of
/// the integrated base (D.4b-e2 Task 6), handed here so the key change's finish prompt can
/// say it after a rejected opener: an earlier secret may still open the store's vault. A
/// function, not a re-export: the const itself stays private where it landed.
pub(super) fn rotate_retry_line() -> &'static str {
    ROTATE_RETRY
}

/// Why a plan takes a separate lock password, as its first lines say it (D.4b B55, B88): the
/// reason, then what the store gets instead; `None` when it did not fall back.
fn fallback_head(fallback: Option<WayFallback>, os: HostOs) -> Option<String> {
    let reason = fallback?;
    Some(format!(
        "{}\nThe store gets a separate lock password instead.\n",
        fallback_reason(reason, os)
    ))
}

/// One fallback reason in words (B55, B88): c1's refusal words where a refusal says the same.
fn fallback_reason(reason: WayFallback, os: HostOs) -> &'static str {
    match reason {
        WayFallback::Sandbox if os == HostOs::Windows => {
            "AppRafter does not ask Windows Hello while APPRAFTER_SANDBOX is set: the variable \
             fences tests and agents away from it."
        }
        WayFallback::Sandbox => {
            "AppRafter does not check your account password while APPRAFTER_SANDBOX is set: \
             the variable fences tests and agents away from it."
        }
        WayFallback::HelloNotBuilt => "This AppRafter cannot open a store with Windows Hello yet.",
        WayFallback::NoLibpam => {
            "This computer cannot check your account password: libpam is not installed."
        }
        WayFallback::NoService => {
            "This computer cannot check your account password: none of the sign-in services \
             AppRafter uses (common-auth, system-auth, login) is set up."
        }
        WayFallback::NoCheckRoute => {
            "This computer cannot check your account password: the system offers no check \
             that sees what was typed."
        }
        WayFallback::NoAccount => {
            "This computer cannot check your account password: the user running AppRafter has \
             no account entry."
        }
        WayFallback::NoNewPrivs => {
            "AppRafter cannot check your account password safely here: it runs with \
             no_new_privs (a sandbox such as Flatpak or bubblewrap, or a service started with \
             NoNewPrivileges=), under which the system may refuse even the right password and \
             count it as a failed login."
        }
        WayFallback::HelloNotSupported => "Windows Hello is not available on this computer.",
        WayFallback::HelloNotSetUp => "Windows Hello is not set up for this account.",
        WayFallback::RemoteSession => "Windows Hello cannot be asked in a remote session.",
        WayFallback::NoMachineId => {
            "This computer has no machine id to bind an account-password slot to (on Linux, \
             /etc/machine-id is missing or not valid)."
        }
        WayFallback::NoBackoffRecord => {
            "AppRafter cannot check your account password safely here: there is no folder of \
             yours for the record that spaces out failed checks (on Linux, /run/user/<uid>, \
             which a login session makes)."
        }
        WayFallback::NoPassword => {
            "This account has no password the system can check (none, an empty one, or a \
             locked one)."
        }
    }
}

/// The account-password prompt (D.4b B55; B75 (2): Enter on an empty line means "no password"
/// only where this account's password status could not be read).
pub(super) fn account_prompt(account: Option<&str>, empty_entry_falls_back: bool) -> String {
    let whose = match account {
        Some(name) => format!("Account password of {name}"),
        None => "Your account password".to_string(),
    };
    if empty_entry_falls_back {
        format!("{whose} (Enter on an empty line if it has none): ")
    } else {
        format!("{whose}: ")
    }
}

/// B2 with O2's sentence, for an account password the system took: short, and a copy of the
/// vault with this computer's id lets anyone guess it offline.
pub(super) fn short_account_password(chars: u32, recommended: u32) -> String {
    format!(
        "Your account password has {chars} characters; {recommended} or more is recommended. \
         Anyone with a copy of this store's vault and this computer's id — any program running \
         as you — can try passwords against it offline, as fast as their hardware allows.\n"
    )
}

/// `lock on` with no terminal (C38; D.4b B55): refused, naming what it would ask.
fn no_terminal(way: Option<LockOnWay>) -> CliError {
    let (asks, help) = match way {
        Some(LockOnWay::AccountPassword) => (
            "asks for your account password",
            "It cannot be scripted: whoever owns the account types its password. `apprafter \
             lock on --lock-password` asks for a separate lock password instead, also in a \
             terminal.",
        ),
        Some(LockOnWay::WindowsHello) => (
            "asks Windows Hello",
            "It cannot be scripted: whoever owns the account approves Windows Hello. \
             `apprafter lock on --lock-password` asks for a separate lock password instead, \
             also in a terminal.",
        ),
        _ => (
            "asks for a new lock password",
            "It cannot be scripted: whoever runs it chooses the password.",
        ),
    };
    CliError::UsageRefused {
        message: format!(
            "`apprafter lock on` {asks} and shows a recovery key: run it in a terminal"
        ),
        help: help.to_string(),
    }
}

/// `lock off`'s plan (C21–C23).
fn off_plan_text(plan: &Plan<LockOffPayload>, shown: &str) -> String {
    let mut out = off_plan_head(plan.payload.start(), shown);
    for change in &plan.changes {
        out.push_str(&plan_line(change));
    }
    if plan.payload.needs_secret() {
        out.push_str(CLEAR_AGAIN);
    }
    out
}

/// The head of `lock off`'s plan, as the state it starts from says it (C21–C23): an
/// interrupted `lock on` backed out, an interrupted `lock off` finished, the ordinary unlock
/// — and, the interrupted key change's lead (d4b-e2 Task 6, AC3), a neutral line that says an
/// earlier key change did not finish, naming no mutation leaf this branch has not shipped.
/// Every other start keeps D.4a's line byte for byte.
fn off_plan_head(start: &LockOffStart, shown: &str) -> String {
    match start {
        LockOffStart::Rotate { .. } => format!(
            "An earlier key change did not finish: put the secrets of the target store at \
             {shown} back in files:\n"
        ),
        LockOffStart::BackOutNoVault
        | LockOffStart::Unlock {
            from: SecretsMode::Locking,
            ..
        } => format!(
            "Back out of the interrupted `apprafter lock on` of the target store at {shown}:\n"
        ),
        LockOffStart::FinishNoVault { .. }
        | LockOffStart::Unlock {
            from: SecretsMode::Unlocking,
            ..
        } => format!(
            "Finish the interrupted `apprafter lock off`: put the secrets of the target store \
             at {shown} back in files:\n"
        ),
        _ => format!("Put the secrets of the target store at {shown} back in files:\n"),
    }
}

/// The line [`off`]'s prompt says after an unsuccessful opening — the interrupted key
/// change's alone ([`ROTATE_RETRY`]); every other start prompts as it shipped, saying
/// nothing.
fn off_retry_line(start: &LockOffStart) -> Option<&'static str> {
    match start {
        LockOffStart::Rotate { .. } => Some(ROTATE_RETRY),
        _ => None,
    }
}

/// A cached secret's wire name, as a sentence names it.
pub(crate) fn noun(secret: &str) -> &str {
    match secret {
        "argocd_password" => "Argo CD admin password",
        other => other,
    }
}

/// C16, C17 (no window yet), G2's and G13's lines, naming the everyday slot (D.4b B55).
fn on_result(
    done: &LockedOn,
    shown: &str,
    everyday: LockSlotKind,
    recovery_slot: Option<&str>,
) -> String {
    if done.already_locked {
        return format!(
            "The target store at {shown} was locked by another `apprafter lock on` meanwhile; \
             the recovery key shown here is not valid.\n"
        );
    }
    let mut out = format!(
        "Locked: the secrets of {shown} are in its vault (opened by {}).\nA command that needs \
         them asks for {} in its terminal; a command with no terminal is refused.\n  ✓ {} \
         token(s) moved into the vault\n  ✓ {} cached secret(s) re-encrypted\n",
        opened_by_words(everyday),
        secret_words(everyday),
        done.tokens_moved.len(),
        done.caches_resealed
    );
    // D.4b B80: the key shown at the start opens the store from now on.
    if let Some(slot) = recovery_slot {
        out.push_str(&format!(
            "  ✓ the recovery key of slot {slot} opens it from now on\n"
        ));
    }
    for d in &done.caches_dropped {
        out.push_str(&format!(
            "  dropped the cached {} of `{}`: {}\n",
            noun(&d.secret),
            d.target,
            d.why
        ));
    }
    for d in &done.caches_left {
        out.push_str(&format!(
            "  left the cached {} of `{}`: {}\n",
            noun(&d.secret),
            d.target,
            d.why
        ));
    }
    for t in &done.tokens_left {
        out.push_str(&format!(
            "  `{t}`: its credentials file holds a token in clear that is not the vault's, \
             written while this ran; it is not used. `apprafter target add {t} --renew` stores \
             a token in the vault (at a terminal it asks for the new token without showing it; \
             in a script, `--token`).\n"
        ));
    }
    out
}

/// C25, C26, and the back-out's line.
fn off_result(done: &LockedOff, shown: &str) -> String {
    let mut out = if done.not_locked {
        format!("The target store at {shown} is not locked: its secrets are already in files.\n")
    } else if done.backed_out {
        format!("Backed out: the secrets of {shown} are in files, as before `apprafter lock on`.\n")
    } else {
        format!(
            "Unlocked for good: the secrets of {shown} are in files again, and its vault is \
             deleted.\n"
        )
    };
    if let (true, Some(key)) = (done.age_key_created, &done.age_key) {
        out.push_str(&format!(
            "Created the shared age key at {key}: the cached secrets are encrypted to it.\n"
        ));
    }
    for t in &done.tokens_kept {
        out.push_str(&format!(
            "  `{t}`: its credentials file held a token written while the store was locked, \
             which differs from the vault's; that token was kept.\n"
        ));
    }
    for d in &done.caches_dropped {
        out.push_str(&format!(
            "  dropped the cached {} of `{}`: {}\n",
            noun(&d.secret),
            d.target,
            d.why
        ));
    }
    for d in &done.caches_left {
        out.push_str(&format!(
            "  left the cached {} of `{}`: {}\n",
            noun(&d.secret),
            d.target,
            d.why
        ));
    }
    // B79/B85 (WI-1011's fields): a `state.json` the run could not read is preserved
    // losslessly under the named name, never decrypted — so its lead-in says "preserved, not
    // recovered" where the lines above say what came back in clear — and a folder no target
    // uses is named with its notice. The lines are the core's own words (B79/B85), and their
    // paths come from the file system: printable only (critic finding 14), and an embedded LF
    // too — a notice is one row, so a planted newline cannot rewrite it. Empty lists add
    // nothing: the ordinary result is byte for byte as before.
    for line in &done.set_aside {
        let line = crate::prompt::printable(line).replace('\n', "?");
        out.push_str(&format!("  preserved, not recovered: {line}\n"));
    }
    for line in &done.orphans {
        let line = crate::prompt::printable(line).replace('\n', "?");
        out.push_str(&format!("  orphan folder: {line}\n"));
    }
    // B25 (WI-1020): what became of this computer's Windows Hello key of each slot this run
    // said goodbye to, exactly as the core's typed result carries it — the slot's own name,
    // its id as surfaces show it, and, where a key was kept, the core's reason. Nothing here
    // claims a native operation of this build: every result arrived from the core's client
    // hook, and a kept key is said so. A notice is one row, and names are printable only, as
    // the lines above. Empty lists add nothing: the ordinary result is byte for byte as
    // before.
    for gone in &done.hello_keys {
        let label = crate::prompt::printable(&gone.label).replace('\n', "?");
        let slot = crate::prompt::printable(text::short_id(&gone.slot)).replace('\n', "?");
        let became = match &gone.deleted {
            HelloKeyDeleted::Deleted => "deleted from this computer".to_string(),
            HelloKeyDeleted::OtherComputer => {
                "stays on the computer its slot was made on".to_string()
            }
            HelloKeyDeleted::NotHere => "was not on this computer".to_string(),
            HelloKeyDeleted::Kept { why } => {
                format!("kept on this computer: {}", crate::prompt::printable(why))
            }
        }
        .replace('\n', "?");
        out.push_str(&format!(
            "  Windows Hello key of `{label}` (slot {slot}): {became}\n"
        ));
    }
    out
}

/// `apprafter lock status` (D.4a §3.13, T66, T72, T73): stdout, exit 0; never a prompt, never
/// the vault opened. A diagnostic (T66), so it takes the diagnostic context: no read it makes,
/// today's or a later one, can reach a prompt.
pub(crate) fn status() -> miette::Result<()> {
    let ctx = diagnostic_context()?;
    let terminal = holder_window::terminal_present();
    holder_window::fast_kdf_note();
    let place = holder_window::HolderPlace::of(&ctx);
    let window = holder_window::window_state(&ctx, &place, terminal).map_err(report)?;
    let client = limits_client::cli_limit_client(&ProcessEnv, terminal);
    let facts = crate::vault_access::slot_facts();
    let lock_report =
        apprafter_core::lock::status(&ctx, window, &client, &*facts).map_err(report)?;
    // One typed observation beside the read-only report (WI-1024): the lock is asked only
    // where the store reads `secrets: rotating`, zero-wait, never a secret.
    let key_change = apprafter_core::lock::key_change_state(&lock_report, &ctx.store());
    print!("{}", render_status(&lock_report, key_change.as_ref()));
    Ok(())
}

/// `apprafter lock now` (T56, T59, T65, S9): `End` to this terminal's holder; one that does not
/// answer is ended through its connection, and no other process. One that could not be ended
/// is an error naming it, never "no window" (rule 1).
pub(crate) fn now() -> miette::Result<()> {
    let ctx = cli_context()?;
    let said =
        now_said(holder_window::end_window(&ctx).map_err(report)?).map_err(miette::Report::new)?;
    eprintln!("{said}");
    Ok(())
}

/// What `lock now` says of how ending the window went.
fn now_said(ended: holder_window::Ended) -> Result<&'static str, NotEnded> {
    Ok(match ended {
        holder_window::Ended::Closed => "The unlock window in this terminal is closed.",
        holder_window::Ended::Stopped => {
            "The unlock window in this terminal is closed (its holder did not answer and was stopped)."
        }
        holder_window::Ended::StillOpen { pid } => return Err(NotEnded::new(pid)),
        holder_window::Ended::None => "No unlock window is open in this terminal.",
    })
}

/// `apprafter unlock [--timeout M]` (T56, T65, O3, O11): always asks, then replaces this
/// terminal's holder.
pub(crate) fn unlock(timeout: Option<u32>) -> miette::Result<()> {
    let ctx = cli_context()?;
    let root = cli_core::paths::abbreviate_home(ctx.config_root(), ctx.home_dir());
    let incomplete = match ctx.secrets().mode().map_err(miette::Report::new)? {
        SecretsMode::Files => {
            eprintln!(
                "The target store at {root} is not locked: its secrets are in files, readable \
                 by any program running as you. `apprafter lock on` protects them."
            );
            return Ok(());
        }
        SecretsMode::Locking => Some(LockPhase::Locking),
        SecretsMode::Unlocking => Some(LockPhase::Unlocking),
        SecretsMode::Rotating => Some(LockPhase::Rotating),
        SecretsMode::Locked => None,
    };
    // WI-478 (d4a-h F1's class): a store other accounts can change is refused before its lock
    // password is asked, as `lock off` refuses it when planned, once it knows the store is not
    // in files: the window would open a vault whose every secret is then refused. Read only.
    cli_core::store_privacy::ensure_private(&ctx.store()).map_err(miette::Report::new)?;
    if let Some(phase) = incomplete {
        // B84 c (WI-1005, WI-1020) through the core's own reader (`lock::key_change_refusal`,
        // never a lock probe here): a `rotating` store whose write lock another process holds
        // is a key change running right now — typed, retry when it ends, never the
        // interrupted refusal; with the lock free it stays the interrupted one. The probe's
        // own refusals pass through as themselves. Every other phase keeps the interrupted
        // refusal, as before.
        let refused = if phase == LockPhase::Rotating {
            apprafter_core::lock::key_change_refusal(&ctx.store())
        } else {
            CliError::LockIncomplete {
                store: ctx.config_root().to_path_buf(),
                phase,
            }
        };
        return Err(miette::Report::new(refused));
    }
    // T61, T69: nothing can be asked here, so nothing else is looked at.
    if !holder_window::terminal_present() {
        return Err(miette::Report::new(CliError::StoreLocked {
            store: ctx.config_root().to_path_buf(),
            reason: LockedWhy::NoTerminal,
            stopped_before: None,
        }));
    }
    holder_window::fast_kdf_note();
    let file = ctx.secrets().store_file().map_err(miette::Report::new)?;
    let Some(id) = file.as_ref().and_then(|f| f.id.clone()) else {
        return Err(miette::Report::new(CliError::StoreFileUnreadable {
            path: ctx.config_root().join(STORE_FILE),
            detail: "it says the secrets are locked, and names no id".into(),
        }));
    };
    let store = holder_window::binding(ctx.config_root(), id.as_str());
    let place = holder_window::HolderPlace::of(&ctx);
    place
        .possible(&store)
        .map_err(|u| miette::Report::new(NoWindow::from(&u)))?;
    let mirror = file.as_ref().and_then(|f| f.unlock_timeout_min);
    let zero = || {
        eprintln!(
            "The target store at {root} opens no unlock window: its window is 0 min, so every \
             command asks. `apprafter unlock --timeout 5` opens one for 5 min."
        );
    };
    if timeout.is_none() && mirror == Some(0) {
        zero();
        return Ok(());
    }
    let shown = timeout.or(mirror).unwrap_or(DEFAULT_UNLOCK_TIMEOUT_MIN);
    let targets = cli_core::list_target_names(&ctx.store())
        .map_err(miette::Report::new)?
        .join(", ");
    let intro = unlock_intro(&root, &targets, shown, holder_window::leads_own_session());
    let opened = holder_window::ask_and_open(&ctx, &id, &intro)?;
    // T56: a new window replaces this terminal's old one — an older install's too (finding 13).
    if let Ok(Some(mut old)) = place.find_to_end(&store) {
        let _ = old.end();
    }
    // The vault's own default, which `store.yaml` only mirrors.
    let minutes = timeout.unwrap_or(opened.default_minutes);
    if minutes == 0 {
        zero();
        return Ok(());
    }
    match holder_window::start_window(&place, &store, &opened.key, opened.vault_id, minutes) {
        Ok(HolderStarted::Started { .. }) => {}
        Ok(HolderStarted::AlreadyRunning { pid }) => {
            return Err(miette::Report::new(NoWindow::from(
                &HolderUnavailable::NotResponding { pid: Some(pid) },
            )))
        }
        Err(u) => return Err(miette::Report::new(NoWindow::from(&u))),
    }
    eprintln!(
        "{}",
        unlock_said(minutes, holder_window::leads_own_session())
    );
    Ok(())
}

/// What `unlock` says before it asks (T52): the store, its targets and the window it opens; or,
/// when this CLI leads its own session (`exec apprafter unlock`, `ssh -t host apprafter unlock`),
/// that the window ends with this command — the way [`unlock_said`] chooses its closing line, so
/// the window is never promised "in this terminal for <n> min" first and taken back after the
/// answer (d4a-h N1, F16's residue).
fn unlock_intro(root: &str, targets: &str, minutes: u32, leads_session: bool) -> String {
    if leads_session {
        format!(
            "Unlock the target store at {root} (targets: {targets}) for this command only: it \
             leads its own session, so the window it opens ends with it.\n"
        )
    } else {
        format!(
            "Unlock the target store at {root} (targets: {targets}) in this terminal for {minutes} \
             min.\n"
        )
    }
}

/// What `unlock` says once its window started (T52, C30): C30's line; or, when this CLI leads
/// its own session (`exec apprafter unlock`, `ssh -t host apprafter unlock`), that the window
/// ends with it — this CLI is still running as it says so, and no window is left for the next
/// command (d4a-h F16: never C30's "Unlocked in this terminal for <n> min" after it).
fn unlock_said(minutes: u32, leads_session: bool) -> String {
    if leads_session {
        "This command leads its own session, so the unlock window it opened ends with it: the \
         next command asks again (run `apprafter unlock` from a shell to keep a window)."
            .to_string()
    } else {
        holder_window::opened_note(minutes)
    }
}

/// No unlock window is possible in this terminal (T49–T52, T59): `unlock`'s refusal. A CLI-local
/// diagnostic, as the sandbox's are: the desktop has no terminal window to refuse
/// (**Deviations** 15).
#[derive(Debug, miette::Diagnostic)]
#[diagnostic(
    code(apprafter::lock::no_window),
    help(
        "every command in this terminal asks for the lock password instead; `apprafter lock \
         status` says why"
    )
)]
pub(crate) struct NoWindow {
    why: String,
}

impl From<&HolderUnavailable> for NoWindow {
    fn from(u: &HolderUnavailable) -> Self {
        NoWindow { why: u.describe() }
    }
}

impl std::fmt::Display for NoWindow {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "no unlock window is possible in this terminal: {}",
            self.why
        )
    }
}

impl std::error::Error for NoWindow {}

/// `lock now` met this terminal's holder and could not end it: it does not answer, and takes no
/// connection or could not be stopped (T59; rule 1: the window is still open, never "no
/// window"). A CLI-local diagnostic, as `no_window` is.
#[derive(Debug, miette::Diagnostic)]
#[diagnostic(code(apprafter::lock::not_ended))]
pub(crate) struct NotEnded {
    pid: Option<u32>,
    #[help]
    help: String,
}

impl NotEnded {
    fn new(pid: Option<u32>) -> NotEnded {
        let help = match pid {
            Some(pid) if cfg!(windows) => format!(
                "Stop that process (`taskkill /F /PID {pid}`): until it ends it keeps this \
                 store's key. Meanwhile every command asks at its prompt."
            ),
            Some(pid) => format!(
                "Stop that process (`kill -9 {pid}`): until it ends it keeps this store's key. \
                 Meanwhile every command asks at its prompt."
            ),
            None => "Stop this terminal's holder (an `apprafter` process): until it ends it \
                     keeps this store's key. Meanwhile every command asks at its prompt."
                .to_string(),
        };
        NotEnded { pid, help }
    }
}

impl std::fmt::Display for NotEnded {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.pid {
            Some(pid) => write!(
                f,
                "the unlock window in this terminal is still open: its holder (pid {pid}) does \
                 not answer and could not be ended from here"
            ),
            None => write!(
                f,
                "the unlock window in this terminal is still open: its holder does not answer \
                 and could not be ended from here"
            ),
        }
    }
}

impl std::error::Error for NotEnded {}

/// O1's sentence: what the lock covers and what it does not.
const AT_REST: &str = "The lock protects secrets at rest. While a command or the app uses one, it \
     is in that process's memory and, for a kubeconfig, in a file programs running as you can \
     read; the SSH key that fetches kubeconfigs stays outside the lock.";

/// Where `lock status`'s slot rows start: under the values of its labelled lines.
const STATUS_INDENT: &str = "                ";

/// The `lock status` text (§3.13). `key_change` is the lock's one typed observation beside
/// the report (WI-1024): asked by the caller only where the report says `secrets: rotating`,
/// `None` for every other mode.
pub(crate) fn render_status(
    r: &LockReport,
    key_change: Option<&apprafter_core::lock::KeyChangeState>,
) -> String {
    let mut lines = Vec::new();
    let targets = if r.targets.is_empty() {
        "no targets".to_string()
    } else {
        format!("targets: {}", r.targets.join(", "))
    };
    lines.push(match &r.store_id {
        Some(id) => format!("Target store:   {} (id {id}; {targets})", r.store),
        None => format!("Target store:   {} ({targets})", r.store),
    });
    lines.push(format!("Secrets:        {}", secrets_text(r, key_change)));
    if r.mode != SecretsMode::Files {
        let slots: Vec<String> = r.slots.iter().map(slot_text).collect();
        lines.push(format!("Slots:          {}", slots.join(" · ")));
        // D.4b B30 (F2): each slot by its short id, its refusal in words and its costs,
        // beneath the line L3 reads.
        lines.extend(super::lock_slots::slot_rows(&r.slots, STATUS_INDENT));
    }
    lines.push(format!("This terminal:  {}", terminal_text(r)));
    let mut rows: Vec<(bool, String)> = Vec::new();
    if let UnlockWindow::Open { hardening, .. } = &r.window {
        if let Some(line) = text::hardening_line(hardening) {
            rows.push((true, line));
        }
    }
    rows.extend(
        r.limits
            .iter()
            .filter_map(text::limit_line)
            .map(|l| (l.warn, l.text)),
    );
    // §3.13: the warnings first, each kind in the report's order (a stable sort).
    rows.sort_by_key(|(warn, _)| !*warn);
    if rows.is_empty() {
        lines.push("This computer:  nothing to report".into());
    } else {
        lines.push("This computer:".into());
        for (warn, text) in rows {
            lines.push(format!("  {} {text}", if warn { "⚠" } else { "ℹ" }));
        }
    }
    if r.mode != SecretsMode::Files {
        lines.push(AT_REST.into());
    }
    lines.iter().map(|l| format!("{l}\n")).collect()
}

fn secrets_text(
    r: &LockReport,
    key_change: Option<&apprafter_core::lock::KeyChangeState>,
) -> String {
    match r.mode {
        SecretsMode::Files => {
            "in files — readable by any program running as you; `apprafter lock on` protects them"
                .into()
        }
        SecretsMode::Locked => format!("locked — in the vault, opened by {}", opened_by(&r.slots)),
        SecretsMode::Locking => "locking — an earlier `apprafter lock on` did not finish: run it \
                                 again, or `apprafter lock off` to back out"
            .into(),
        SecretsMode::Unlocking => {
            "unlocking — an earlier `apprafter lock off` did not finish: run it again".into()
        }
        SecretsMode::Rotating => match key_change {
            Some(apprafter_core::lock::KeyChangeState::Running) => {
                "rotating — a key change is running right now: check again once it ends".into()
            }
            Some(apprafter_core::lock::KeyChangeState::Interrupted) => {
                "rotating — an earlier key change (`apprafter lock rekey` or `apprafter lock \
                 recovery`) did not finish: run either again, or `apprafter lock off` to \
                 return the secrets to files"
                    .into()
            }
            other => {
                let why = match other {
                    Some(apprafter_core::lock::KeyChangeState::Uncheckable(e)) => format!(" ({e})"),
                    _ => String::new(),
                };
                format!("rotating — cannot tell whether a key change is running{why}")
            }
        },
    }
}

/// "a password or the recovery key": each kind of slot once, in the vault's order.
fn opened_by(slots: &[SlotView]) -> String {
    let mut kinds: Vec<&str> = Vec::new();
    for s in slots {
        let kind = match s.kind {
            LockSlotKind::Password => "a password",
            LockSlotKind::RecoveryKey => "the recovery key",
            LockSlotKind::OsPassword => "your account password",
            LockSlotKind::WindowsHello => "Windows Hello",
            LockSlotKind::TouchId => "Touch ID",
            LockSlotKind::Unknown => continue,
        };
        if !kinds.contains(&kind) {
            kinds.push(kind);
        }
    }
    kinds.join(" or ")
}

fn slot_text(s: &SlotView) -> String {
    match s.refused {
        Some(refused) => format!("{} (refused by this build: {})", s.label, refused.as_str()),
        None => s.label.clone(),
    }
}

fn terminal_text(r: &LockReport) -> String {
    let mut line = match &r.window {
        UnlockWindow::Open {
            left_secs,
            minutes,
            holder_version,
            ..
        } => {
            let left = if *left_secs < 60 {
                format!("{left_secs} s")
            } else {
                format!("{} min", left_secs.div_ceil(60))
            };
            let mut line = format!(
                "unlocked, {left} left (a window lasts {minutes} min, restarted by each command \
                 that uses it)"
            );
            if holder_version != env!("CARGO_PKG_VERSION") {
                line.push_str(&format!("; its holder is apprafter {holder_version}"));
            }
            line
        }
        UnlockWindow::Closed => "no unlock window".into(),
        UnlockWindow::NoTerminal => "not run from a terminal".into(),
        UnlockWindow::EveryCommand => "every command asks (the store's window is 0 min)".into(),
        // A holder that does not answer still holds the key: an open window, never "no window"
        // (rule 1), and not one a command can use.
        UnlockWindow::Unavailable {
            reason: HolderUnavailableReason::NotResponding,
        } => "open, but its holder does not answer: every command asks; `apprafter lock now` \
              ends it, or names the process to stop"
            .into(),
        UnlockWindow::Unavailable { reason } => {
            format!("no window possible here ({})", unavailable_text(*reason))
        }
        UnlockWindow::App => "unlocked in this app".into(),
    };
    let fallback = r.limits.iter().find_map(|l| match l {
        MachineLimit::RuntimeDirFallback { path } => Some(path),
        _ => None,
    });
    if let Some(path) = fallback {
        line.push_str(&format!(
            " (holder base: {path}, XDG_RUNTIME_DIR is not set)"
        ));
    }
    line
}

fn unavailable_text(r: HolderUnavailableReason) -> &'static str {
    match r {
        HolderUnavailableReason::NoRuntimeDir => "no directory to keep it in",
        HolderUnavailableReason::UnsafeRuntimeDir => "its directory is not private to you",
        HolderUnavailableReason::PathTooLong => "its socket path would be too long for this OS",
        HolderUnavailableReason::NoSessionLeader => "this terminal's session has no leader",
        HolderUnavailableReason::NoConsole => "there is no console to bind it to",
        HolderUnavailableReason::NotResponding => {
            "its holder does not answer; `apprafter lock now` ends it"
        }
        HolderUnavailableReason::Timeout => "the holder did not start in time",
    }
}

#[cfg(test)]
mod tests {
    use apprafter_core::vault::{OsRandom, RecoveryKey};
    use apprafter_core::{ChangeAction, PlannedChange};

    use super::*;
    use crate::prompt::{PromptError, Script};
    use apprafter_core::lock::{SlotNote, WayFallback};
    use apprafter_os_slots::stand_in::Call;
    use cli_core::AccountPasswordRefusal;

    use crate::commands::state_paths::testing::Scratch;
    use crate::os_slots::scripted;

    const PW: &str = "correct horse battery staple";
    /// 58 characters of the Bech32 set: the shape of a recovery key without its prefix.
    const KEY_SHAPED: &str = "qqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqq";
    const NEW: &str = "New lock password for ~/store: ";

    /// d4a-h F16 (matrix L-8): a CLI that leads its own session says only that the window it
    /// opened ends with it — never C30's "Unlocked in this terminal for 5 min" right after it;
    /// any other `unlock` says C30's line.
    #[test]
    fn an_unlock_that_leads_its_session_promises_no_window() {
        let led = unlock_said(5, true);
        assert_eq!(
            led,
            "This command leads its own session, so the unlock window it opened ends with it: \
             the next command asks again (run `apprafter unlock` from a shell to keep a window)."
        );
        assert!(!led.contains("Unlocked in this terminal"), "{led}");
        assert_eq!(unlock_said(5, false), holder_window::opened_note(5));
        assert_eq!(unlock_said(15, false), holder_window::opened_note(15));
    }

    /// d4a-h N1 (F16's residue): the line before the prompt chooses as the closing line does —
    /// a CLI that leads its own session never promises a window "in this terminal for 5 min"
    /// first, to take it back after the answer.
    #[test]
    fn an_unlock_that_leads_its_session_never_promises_a_window_before_it_asks() {
        let led = unlock_intro("~/store", "prod, lab", 5, true);
        assert_eq!(
            led,
            "Unlock the target store at ~/store (targets: prod, lab) for this command only: it \
             leads its own session, so the window it opens ends with it.\n"
        );
        assert!(!led.contains("in this terminal for"), "{led}");
        assert_eq!(
            unlock_intro("~/store", "prod, lab", 15, false),
            "Unlock the target store at ~/store (targets: prod, lab) in this terminal for 15 min.\n"
        );
    }

    #[test]
    fn a_password_is_asked_twice_and_kept() {
        let s = Script::new(vec![Ok(PW), Ok(PW)]);
        assert_eq!(new_password(&s, "~/store").unwrap().expose(), PW);
        assert_eq!(s.asked(), vec![NEW.to_string(), REPEAT.to_string()]);
        assert_eq!(s.told(), "");
    }

    #[test]
    fn two_passwords_that_differ_start_again() {
        let s = Script::new(vec![
            Ok(PW),
            Ok("correct horse battery stapel"),
            Ok(PW),
            Ok(PW),
        ]);
        assert_eq!(new_password(&s, "~/store").unwrap().expose(), PW);
        assert_eq!(s.told(), DIFFER);
        assert_eq!(s.asked().len(), 4);
    }

    /// O2, T62: empty and recovery-key-shaped are asked again, before the repeat.
    #[test]
    fn empty_and_key_shaped_passwords_are_asked_again() {
        let s = Script::new(vec![Ok(""), Ok(KEY_SHAPED), Ok(PW), Ok(PW)]);
        assert_eq!(new_password(&s, "~/store").unwrap().expose(), PW);
        assert_eq!(s.told(), format!("{EMPTY}{KEY_SHAPED_REFUSED}"));
        assert_eq!(
            s.asked(),
            vec![
                NEW.to_string(),
                NEW.to_string(),
                NEW.to_string(),
                REPEAT.to_string()
            ]
        );
    }

    /// O2: under 15 characters is advice — C13 and `Use it anyway? [y/N]`; only `y` / `yes`
    /// (any case) keeps it, anything else starts again.
    #[test]
    fn a_short_password_is_kept_only_on_yes() {
        let s = Script::new(vec![
            Ok("short pw"),
            Ok("short pw"),
            Ok("n"),
            Ok("short pw2"),
            Ok("short pw2"),
            Ok(" YES "),
        ]);
        assert_eq!(new_password(&s, "~/store").unwrap().expose(), "short pw2");
        let told = s.told();
        assert!(
            told.contains("This lock password has 8 characters; 15 or more is recommended."),
            "{told}"
        );
        assert!(
            told.contains("This lock password has 9 characters;"),
            "{told}"
        );
        assert!(
            told.contains("can try passwords against it offline"),
            "{told}"
        );
        assert_eq!(s.asked().iter().filter(|a| a.as_str() == ANYWAY).count(), 2);
    }

    #[test]
    fn a_cancel_at_any_prompt_stops_the_dialogue() {
        let s = Script::new(vec![Ok(PW), Err(PromptError::Cancelled)]);
        assert!(matches!(
            new_password(&s, "~/store"),
            Err(PromptError::Cancelled)
        ));
    }

    /// O12, T25: the recovery key is shown at the terminal and taken back whole; a mistake is
    /// told and asked again, and the key is never anywhere else.
    #[test]
    fn the_recovery_key_is_shown_once_and_taken_back_whole() {
        let key = RecoveryKey::generate(&mut OsRandom).unwrap();
        let shown = key.to_display().expose().to_string();
        let typed = shown.replace('\n', " ");
        let other = RecoveryKey::generate(&mut OsRandom)
            .unwrap()
            .to_display()
            .expose()
            .replace('\n', " ");
        let s = Script::new(vec![Ok(other.as_str()), Ok(typed.as_str())]);
        let confirmed = show_and_confirm(
            &s,
            key,
            "~/store",
            "~/store/vault",
            LockSlotKind::Password,
            "3a4b5c6d",
        )
        .unwrap();
        assert_eq!(confirmed.to_display().expose(), shown);
        let told = s.told();
        let groups = shown.lines().nth(1).unwrap();
        assert!(told.contains(&format!("    {groups}\n")), "{told}");
        assert!(
            told.contains("include ~/store/vault in your backups"),
            "{told}"
        );
        assert!(
            told.contains("That is not the recovery key shown. Type it again"),
            "{told}"
        );
        assert_eq!(s.asked(), vec![CONFIRM.to_string(), CONFIRM.to_string()]);
    }

    #[test]
    fn plan_lines_name_what_they_act_on() {
        let line = |kind: &str, object: &str, action, detail: &str| {
            plan_line(&PlannedChange {
                kind: kind.into(),
                object: object.into(),
                action,
                detail: Some(detail.into()),
            })
        };
        assert!(line(
            "Credentials",
            "prod",
            ChangeAction::Move,
            "credentials.yaml → vault"
        )
        .starts_with("  move    Hetzner token of `prod`"));
        assert!(line("Cache", "prod", ChangeAction::Delete, "x")
            .starts_with("  delete  cached secrets of `prod`"));
        assert!(line("AgeKey", "this store", ChangeAction::Create, "x")
            .starts_with("  create  age key of this store"));
        assert!(
            line("Vault", "/s/vault", ChangeAction::Delete, "x").starts_with("  delete  /s/vault")
        );
        assert!(line(
            "Credentials",
            "prod",
            ChangeAction::Move,
            "credentials.yaml → vault"
        )
        .ends_with("credentials.yaml → vault\n"));
    }

    /// d4a-d Task 13b: a token left in clear while `lock on` ran is named with the renewal
    /// that replaces it — no token on the command line at a terminal.
    #[test]
    fn a_token_left_in_clear_names_a_renewal_that_asks() {
        let done = LockedOn {
            store: "/s".into(),
            store_id: Some("0123456789abcdef".into()),
            already_locked: false,
            restarted: false,
            tokens_moved: Vec::new(),
            tokens_left: vec!["prod".into()],
            caches_resealed: 0,
            caches_dropped: Vec::new(),
            caches_left: Vec::new(),
            unlock_timeout_min: 5,
        };
        let out = on_result(&done, "/s", LockSlotKind::Password, None);
        assert!(
            out.contains(
                "`apprafter target add prod --renew` stores a token in the vault (at a terminal \
                 it asks for the new token without showing it; in a script, `--token`).\n"
            ),
            "{out}"
        );
        assert!(!out.contains("--renew --token"), "{out}");
    }

    /// Rule 4 (team decision 2026-10-13): a resume asks each slot by its own question and opens
    /// that slot alone; a mistyped key is told and asked again. Enter alone is the person
    /// saying the secret is gone: the way out is told at once and the resume refused as the
    /// interrupted lock it leaves. (A recovery-key slot only: no key derivation.)
    #[test]
    fn a_resume_asks_each_slot_and_enter_alone_names_the_way_out() {
        let dir = tempfile::tempdir().unwrap();
        let made = apprafter_core::secrets::testing::locked_store(dir.path(), &[("prod", None)]);
        let key = made.recovery_key().expose().replace('\n', " ");
        let question = resume_question(LockSlotKind::RecoveryKey, "~/store");
        assert_eq!(
            question,
            "Recovery key of ~/store (Enter alone if you no longer have it): "
        );
        let s = Script::new(vec![Ok("not a recovery key"), Ok(key.as_str())]);
        let opened = ask_slot(
            &s,
            dir.path(),
            &made.store_id,
            LockSlotKind::RecoveryKey,
            LockSlotKind::Password,
            "~/store",
        )
        .unwrap();
        assert_eq!(opened.kind(), LockSlotKind::RecoveryKey);
        assert_eq!(s.asked(), vec![question.clone(), question.clone()]);
        assert!(
            !s.told().is_empty() && !s.told().contains(&way_out(LockSlotKind::Password)),
            "{}",
            s.told()
        );
        let s = Script::new(vec![Ok("")]);
        assert!(matches!(
            ask_slot(
                &s,
                dir.path(),
                &made.store_id,
                LockSlotKind::RecoveryKey,
                LockSlotKind::Password,
                "~/store"
            ),
            Err(CliError::LockIncomplete {
                phase: cli_core::LockPhase::Locking,
                ..
            })
        ));
        assert_eq!(s.told(), way_out(LockSlotKind::Password));
        assert_eq!(s.asked(), vec![question]);
    }

    /// D.4b B56 (F8): a resume asks its everyday slot by the slot's own name — the account
    /// password of a run that made one (d4b-e1a writes such vaults), never as a lock password.
    #[test]
    fn a_resume_asks_the_everyday_slot_by_its_own_name() {
        assert_eq!(
            resume_question(LockSlotKind::OsPassword, "~/store"),
            "Account password of ~/store (Enter alone if you no longer have it): "
        );
        assert_eq!(
            resume_question(LockSlotKind::Password, "~/store"),
            "Lock password of ~/store (Enter alone if you no longer have it): "
        );
    }

    /// D.4b-e1a: the stand-in's script for this computer's account password — usable, taken
    /// by the system when it is ACCOUNT (25 characters: no short-password question).
    const VERIFIED: &str = "os linux\naccount walker\nhost box-a\nstatus usable\n\
                            check verified-if walker-account-password-1\n";
    const ACCOUNT: &str = "walker-account-password-1";
    const ACCOUNT_PROMPT: &str = "Account password of walker: ";
    const ACCOUNT_PROMPT_EMPTY: &str =
        "Account password of walker (Enter on an empty line if it has none): ";

    /// What `new_input` did with a plan of this computer's account password (D.4b B55, B56).
    struct AccountRun {
        input: Result<LockOnInput, CliError>,
        asked: Vec<String>,
        told: String,
        calls: Vec<Call>,
        fallback: Option<WayFallback>,
    }

    /// `new_input` over a plan of this computer's account password on a scratch store — the
    /// stand-in playing `script` (B15), a person giving `answers` — ending, where a run gets
    /// that far, with a cancel at the recovery key's confirmation: the key was shown, nothing
    /// was written (the dialogue writes nothing; `execute_on` would).
    fn account_run(script: &str, answers: Vec<Result<&str, PromptError>>) -> AccountRun {
        let s = Scratch::new();
        let (slots, stand) = scripted(script);
        let mut plan = lock::plan_on(&s.ctx, None, lock::WayAsked::Everyday(&slots))
            .expect("the lock on plan");
        let asker = Script::new(answers);
        let input = new_input(
            &asker,
            &mut plan,
            &slots,
            "~/store",
            "~/store/vault",
            s.ctx.config_root(),
        );
        AccountRun {
            input,
            asked: asker.asked(),
            told: asker.told(),
            calls: stand.calls(),
            fallback: plan.payload.fallback(),
        }
    }

    /// How many times the system was asked to check.
    fn checks(calls: &[Call]) -> usize {
        calls
            .iter()
            .filter(|c| matches!(c, Call::Check { .. }))
            .count()
    }

    /// D.4b B55, B56 (d4b-e1a): the default's first secret is the account password — the
    /// check's note first, one check — and only then is the recovery key shown, with words of
    /// where it opens the store that the account password does not (B70).
    #[test]
    fn the_account_password_is_checked_once_before_the_recovery_key_is_shown() {
        let run = account_run(VERIFIED, vec![Ok(ACCOUNT), Err(PromptError::Cancelled)]);
        assert!(
            matches!(run.input, Err(CliError::Cancelled)),
            "{:?}",
            run.input.as_ref().err()
        );
        assert_eq!(
            run.asked,
            vec![ACCOUNT_PROMPT.to_string(), CONFIRM.to_string()]
        );
        let note = run.told.find(ACCOUNT_CHECK_NOTE).expect("the check's note");
        let key = run
            .told
            .find("Recovery key for ~/store")
            .expect("the recovery key shown");
        assert!(note < key, "{}", run.told);
        assert!(
            run.told
                .contains("It opens this store where your account password does not"),
            "{}",
            run.told
        );
        assert_eq!(checks(&run.calls), 1);
        assert_eq!(run.calls.last(), Some(&Call::Check { chars: 25 }));
    }

    /// B75 (2): where this account's password status could not be read, the prompt says that
    /// Enter means no password; an empty entry then moves the run to a separate lock password
    /// — said, and asked twice — and the system is asked nothing.
    #[test]
    fn an_empty_entry_where_the_status_is_unknown_takes_a_lock_password() {
        let script = format!("{VERIFIED}status unknown\n");
        let run = account_run(
            &script,
            vec![Ok(""), Ok(PW), Ok(PW), Err(PromptError::Cancelled)],
        );
        assert!(
            matches!(run.input, Err(CliError::Cancelled)),
            "{:?}",
            run.input.as_ref().err()
        );
        assert_eq!(
            run.asked,
            vec![
                ACCOUNT_PROMPT_EMPTY.to_string(),
                NEW.to_string(),
                REPEAT.to_string(),
                CONFIRM.to_string()
            ]
        );
        assert!(run.told.contains(EMPTY_ENTRY_FELL_BACK), "{}", run.told);
        assert!(
            run.told
                .contains("It opens this store if the lock password is lost."),
            "{}",
            run.told
        );
        assert_eq!(checks(&run.calls), 0, "an empty entry reaches no check");
        assert_eq!(run.fallback, Some(WayFallback::NoPassword));
    }

    /// c3's Deviation 7 (revisit after use): where the account has a password, Enter is a
    /// slip — said in words of its own and asked again; the system is asked once, for the
    /// password typed after it.
    #[test]
    fn an_empty_entry_where_the_account_has_a_password_is_asked_again() {
        let run = account_run(
            VERIFIED,
            vec![Ok(""), Ok(ACCOUNT), Err(PromptError::Cancelled)],
        );
        assert_eq!(
            run.asked,
            vec![
                ACCOUNT_PROMPT.to_string(),
                ACCOUNT_PROMPT.to_string(),
                CONFIRM.to_string()
            ]
        );
        assert!(run.told.contains(HAS_A_PASSWORD), "{}", run.told);
        assert_eq!(checks(&run.calls), 1);
        assert_eq!(run.fallback, None);
    }

    /// c3's Deviation 13 (d4b-d's hand-off): a password no slot holds is said and asked
    /// again before the system is asked anything.
    #[test]
    fn a_password_no_slot_holds_is_said_and_asked_again() {
        let long = "a".repeat(1025);
        let run = account_run(
            VERIFIED,
            vec![Ok(long.as_str()), Ok(ACCOUNT), Err(PromptError::Cancelled)],
        );
        assert!(
            run.told.contains(
                "That account password is longer than 1024 bytes, which no slot holds.\n"
            ),
            "{}",
            run.told
        );
        assert_eq!(
            run.asked,
            vec![
                ACCOUNT_PROMPT.to_string(),
                ACCOUNT_PROMPT.to_string(),
                CONFIRM.to_string()
            ]
        );
        assert_eq!(checks(&run.calls), 1);
    }

    /// B55, B75 (3) (acceptance 2): a wrong password and a check that did not see the typed
    /// text end the run with c1's refusal — before any recovery key exists.
    #[test]
    fn a_refused_check_ends_the_run_before_any_recovery_key() {
        for (line, reason) in [
            ("check wrong", AccountPasswordRefusal::Wrong),
            (
                "check not-checked no-password-asked",
                AccountPasswordRefusal::NotChecked,
            ),
        ] {
            let script = format!("os linux\naccount walker\nhost box-a\nstatus usable\n{line}\n");
            let run = account_run(&script, vec![Ok(ACCOUNT)]);
            match &run.input {
                Err(CliError::AccountPasswordRefused { reason: said, .. }) => {
                    assert_eq!(said, &reason, "{line}")
                }
                other => panic!("{line}: {:?}", other.as_ref().err()),
            }
            assert_eq!(run.asked, vec![ACCOUNT_PROMPT.to_string()], "{line}");
            assert!(
                !run.told.contains("Recovery key for"),
                "{line}: {}",
                run.told
            );
        }
    }

    /// B2: a short account password the system took asks "Add it anyway? [y/N]" before any
    /// recovery key: no ends the run with nothing written, yes goes on.
    #[test]
    fn a_short_account_password_asks_before_the_recovery_key() {
        let script =
            "os linux\naccount walker\nhost box-a\nstatus usable\ncheck verified-if short pass\n";
        let declined = account_run(script, vec![Ok("short pass"), Ok("n")]);
        assert!(
            matches!(declined.input, Err(CliError::Cancelled)),
            "{:?}",
            declined.input.as_ref().err()
        );
        assert_eq!(
            declined.asked,
            vec![ACCOUNT_PROMPT.to_string(), ADD_ANYWAY.to_string()]
        );
        assert!(
            declined
                .told
                .contains("Your account password has 10 characters; 15 or more is recommended."),
            "{}",
            declined.told
        );
        assert!(
            declined.told.contains(NOT_ADDED) && !declined.told.contains("Recovery key for"),
            "{}",
            declined.told
        );
        let added = account_run(
            script,
            vec![Ok("short pass"), Ok("y"), Err(PromptError::Cancelled)],
        );
        assert_eq!(
            added.asked,
            vec![
                ACCOUNT_PROMPT.to_string(),
                ADD_ANYWAY.to_string(),
                CONFIRM.to_string()
            ]
        );
        assert!(
            added.told.contains("Recovery key for ~/store"),
            "{}",
            added.told
        );
    }

    /// B61, B70, B76, F7: a plan of the account password says what that way is, what it
    /// costs and how to take a lock password instead, in that order, before the window line
    /// — which names the account password; in a container also that its id may change.
    #[test]
    fn the_account_password_plan_says_what_it_costs_before_anything_is_asked() {
        let s = Scratch::new();
        let (slots, _) = scripted(VERIFIED);
        let plan = lock::plan_on(&s.ctx, None, lock::WayAsked::Everyday(&slots)).unwrap();
        let said = on_plan_text(&s.ctx, &plan, "~/store", "targets: prod", HostOs::Linux);
        let at = |what: &str| said.find(what).unwrap_or_else(|| panic!("{what}:\n{said}"));
        let way = at(ACCOUNT_WAY);
        let offline = at(text::plan_note_line(
            &SlotNote::AccountPasswordOffline,
            LockSlotKind::OsPassword,
        ));
        let manages = at(text::plan_note_line(
            &SlotNote::ManagesStore,
            LockSlotKind::OsPassword,
        ));
        let instead = at(LOCK_PASSWORD_INSTEAD);
        let window = at("asks for your account password or the recovery key in its terminal");
        assert!(
            way < offline && offline < manages && manages < instead && instead < window,
            "{said}"
        );
        assert!(
            !said.contains("The store gets a separate lock password instead."),
            "{said}"
        );
        let (container, _) = scripted(&format!("{VERIFIED}environment container\n"));
        let plan = lock::plan_on(&s.ctx, None, lock::WayAsked::Everyday(&container)).unwrap();
        let said = on_plan_text(&s.ctx, &plan, "~/store", "targets: prod", HostOs::Linux);
        assert!(
            said.contains(text::plan_note_line(
                &SlotNote::MachineIdMayChange,
                LockSlotKind::OsPassword
            )),
            "{said}"
        );
    }

    /// B55, B88: a plan that fell back says why in its first two lines, then is the lock
    /// password's plan word for word.
    #[test]
    fn a_fallback_plan_says_why_first_then_the_lock_password_plan() {
        let s = Scratch::new();
        let (slots, _) = scripted("backend no-libpam\n");
        let fell = lock::plan_on(&s.ctx, None, lock::WayAsked::Everyday(&slots)).unwrap();
        assert_eq!(fell.payload.fallback(), Some(WayFallback::NoLibpam));
        let chosen = lock::plan_on(&s.ctx, None, lock::WayAsked::LockPassword).unwrap();
        let head = "This computer cannot check your account password: libpam is not \
                    installed.\nThe store gets a separate lock password instead.\n";
        let d4a = on_plan_text(&s.ctx, &chosen, "~/store", "targets: prod", HostOs::Linux);
        assert!(
            d4a.starts_with("Lock the secrets of the target store at ~/store (targets: prod):\n"),
            "{d4a}"
        );
        assert_eq!(
            on_plan_text(&s.ctx, &fell, "~/store", "targets: prod", HostOs::Linux),
            format!("{head}{d4a}")
        );
    }

    /// B55, B88: every fallback reason has its words on every OS — two lines, the second
    /// what the store gets — and the fence's name Windows Hello on Windows only. The Windows
    /// golden is these words (`lock_on_fallback_sandbox_windows`, F10).
    #[test]
    fn every_fallback_reason_says_why_in_two_lines() {
        use apprafter_core::lock::WayFallback as F;
        let every = [
            F::Sandbox,
            F::HelloNotBuilt,
            F::NoLibpam,
            F::NoService,
            F::NoCheckRoute,
            F::NoAccount,
            F::NoNewPrivs,
            F::HelloNotSupported,
            F::HelloNotSetUp,
            F::RemoteSession,
            F::NoMachineId,
            F::NoBackoffRecord,
            F::NoPassword,
        ];
        for reason in every {
            for os in [HostOs::Linux, HostOs::Macos, HostOs::Windows] {
                let head = fallback_head(Some(reason), os).unwrap();
                assert_eq!(head.lines().count(), 2, "{reason:?} {os:?}: {head}");
                assert!(
                    head.ends_with("\nThe store gets a separate lock password instead.\n"),
                    "{reason:?}"
                );
            }
        }
        assert_eq!(fallback_head(None, HostOs::Linux), None);
        let unix = "AppRafter does not check your account password while APPRAFTER_SANDBOX \
                    is set: the variable fences tests and agents away from it.\nThe store \
                    gets a separate lock password instead.\n";
        for os in [HostOs::Linux, HostOs::Macos] {
            assert_eq!(fallback_head(Some(F::Sandbox), os).as_deref(), Some(unix));
        }
        assert_eq!(
            fallback_head(Some(F::Sandbox), HostOs::Windows).as_deref(),
            Some(include_str!(
                "../../tests/golden/lock/lock_on_fallback_sandbox_windows.golden"
            ))
        );
    }

    /// C38, B55: with no terminal the refusal names what the run would ask — D.4a's words for
    /// a lock password, whether asked for or fallen back to.
    #[test]
    fn without_a_terminal_the_refusal_names_the_way() {
        let message = |way| match no_terminal(way) {
            CliError::UsageRefused { message, .. } => message,
            other => panic!("{other:?}"),
        };
        assert!(message(Some(LockOnWay::AccountPassword))
            .contains("asks for your account password and shows a recovery key"));
        for way in [None, Some(LockOnWay::LockPassword)] {
            assert_eq!(
                message(way),
                "`apprafter lock on` asks for a new lock password and shows a recovery key: \
                 run it in a terminal"
            );
        }
    }

    /// B56: a resume's first words, the result and the recovery key's text name the everyday
    /// slot — D.4a's words for a lock password; `--lock-password` at a resume of another way
    /// says it is a new run's.
    #[test]
    fn the_resume_the_result_and_the_key_name_the_everyday_slot() {
        let d4a = "An earlier `apprafter lock on` on ~/store did not finish; finishing it. Before \
                   any secret leaves the files, the vault it wrote is opened with the lock \
                   password and with the recovery key.\n";
        assert_eq!(resume_intro("~/store", LockSlotKind::Password, false), d4a);
        assert_eq!(resume_intro("~/store", LockSlotKind::Password, true), d4a);
        let account = resume_intro("~/store", LockSlotKind::OsPassword, false);
        assert!(
            account.contains("opened with your account password and with the recovery key"),
            "{account}"
        );
        assert!(!account.contains("--lock-password"), "{account}");
        assert!(resume_intro("~/store", LockSlotKind::OsPassword, true)
            .contains("`--lock-password` applies to a new `apprafter lock on`"));
        let done = LockedOn {
            store: "/s".into(),
            store_id: Some("0123456789abcdef".into()),
            already_locked: false,
            restarted: false,
            tokens_moved: Vec::new(),
            tokens_left: Vec::new(),
            caches_resealed: 0,
            caches_dropped: Vec::new(),
            caches_left: Vec::new(),
            unlock_timeout_min: 5,
        };
        assert!(
            on_result(&done, "/s", LockSlotKind::Password, None).starts_with(
                "Locked: the secrets of /s are in its vault (opened by the lock password or the \
             recovery key).\nA command that needs them asks for the lock password or the \
             recovery key in its terminal;"
            )
        );
        let account = on_result(&done, "/s", LockSlotKind::OsPassword, None);
        assert!(
            account
                .contains("(opened by your account password on this computer or the recovery key)")
                && account.contains("asks for your account password or the recovery key"),
            "{account}"
        );
        let key = RecoveryKey::generate(&mut OsRandom).unwrap().to_display();
        assert!(recovery_text(
            "~/store",
            "~/store/vault",
            &key,
            LockSlotKind::OsPassword,
            "3a4b5c6d"
        )
        .contains("It opens this store where your account password does not"));
        assert!(recovery_text(
            "~/store",
            "~/store/vault",
            &key,
            LockSlotKind::Password,
            "3a4b5c6d"
        )
        .contains("It opens this store if the lock password is lost."));
    }

    /// B56: a resume of an account-password run without one of its secrets names its own way
    /// out.
    #[test]
    fn a_resume_without_its_account_password_names_its_own_way_out() {
        let dir = tempfile::tempdir().unwrap();
        let made = apprafter_core::secrets::testing::locked_store(dir.path(), &[("prod", None)]);
        let s = Script::new(vec![Ok("")]);
        let ended = ask_slot(
            &s,
            dir.path(),
            &made.store_id,
            LockSlotKind::RecoveryKey,
            LockSlotKind::OsPassword,
            "~/store",
        )
        .err();
        assert!(
            matches!(ended, Some(CliError::LockIncomplete { .. })),
            "{ended:?}"
        );
        assert_eq!(s.told(), way_out(LockSlotKind::OsPassword));
        assert!(
            s.told()
                .contains("finishes only with both your account password and the recovery key"),
            "{}",
            s.told()
        );
        assert!(way_out(LockSlotKind::Password)
            .contains("finishes only with both the lock password and the recovery key"));
    }

    /// D.4b B80: a new recovery key is shown after the words that it opens the store only once
    /// AppRafter says Locked, with its slot's id; the result names the id it now opens with.
    #[test]
    fn the_recovery_key_is_shown_with_its_slot_id() {
        let key = RecoveryKey::generate(&mut OsRandom).unwrap().to_display();
        let said = recovery_text(
            "~/store",
            "~/store/vault",
            &key,
            LockSlotKind::Password,
            "3a4b5c6d",
        );
        assert!(
            said.starts_with(
                "This recovery key opens the store only when AppRafter says Locked.\nRecovery \
                 key for ~/store · slot 3a4b5c6d — shown only now; write the id on the paper \
                 too:\n\n"
            ),
            "{}",
            said.as_str()
        );
        let done = LockedOn {
            store: "/s".into(),
            store_id: Some("0123456789abcdef".into()),
            already_locked: false,
            restarted: false,
            tokens_moved: Vec::new(),
            tokens_left: Vec::new(),
            caches_resealed: 0,
            caches_dropped: Vec::new(),
            caches_left: Vec::new(),
            unlock_timeout_min: 5,
        };
        assert!(
            on_result(&done, "/s", LockSlotKind::Password, Some("3a4b5c6d"))
                .contains("  ✓ the recovery key of slot 3a4b5c6d opens it from now on\n")
        );
        assert!(
            !on_result(&done, "/s", LockSlotKind::Password, None).contains("opens it from now on")
        );
    }
}

#[cfg(test)]
mod status_render_tests {
    use apprafter_core::lock::{
        HolderHardening, HolderUnavailableReason, KeyChangeState, LockReport, MachineLimit,
        SlotRefusalView, SlotView, UnlockWindow,
    };
    use apprafter_core::secrets::{LockSlotKind, SecretsMode};

    use super::render_status;

    /// A slot of the vault: an id, as every vault slot has (D.4b B30).
    fn slot(kind: LockSlotKind, label: &str) -> SlotView {
        let id = match kind {
            LockSlotKind::Password => "3a4b5c6d00000000000000000000000a",
            _ => "7e8f9a0b00000000000000000000000b",
        };
        SlotView {
            id: Some(id.into()),
            kind,
            label: label.into(),
            refused: None,
            notes: Vec::new(),
        }
    }

    fn hardening(memory_locked: bool) -> HolderHardening {
        HolderHardening {
            non_dumpable: Some(true),
            deny_attach: None,
            core_off: true,
            memory_locked,
            process_dacl: None,
        }
    }

    fn open(left_secs: u64, minutes: u32, version: &str, memory_locked: bool) -> UnlockWindow {
        UnlockWindow::Open {
            left_secs,
            minutes,
            holder_version: version.into(),
            hardening: hardening(memory_locked),
        }
    }

    fn locked(window: UnlockWindow, limits: Vec<MachineLimit>) -> LockReport {
        LockReport {
            store: "~/.config/apprafter".into(),
            store_id: Some("3f9c0a1b7d2e4c56".into()),
            targets: vec!["prod".into(), "staging".into()],
            mode: SecretsMode::Locked,
            slots: vec![
                slot(LockSlotKind::Password, "lock password"),
                slot(LockSlotKind::RecoveryKey, "recovery key"),
            ],
            window_minutes: 5,
            window,
            limits,
        }
    }

    fn text(lines: &[&str]) -> String {
        lines.iter().map(|l| format!("{l}\n")).collect()
    }

    /// D.4a §3.13: the sample, line for line — from a report whose limits come in another
    /// order than the sample's (a warning after two infos): the warnings are listed first.
    #[test]
    fn a_locked_store_with_an_open_window_reads_as_the_sample() {
        let r = locked(
            open(170, 5, env!("CARGO_PKG_VERSION"), true),
            vec![
                MachineLimit::X11Session,
                MachineLimit::PtraceScope { value: Some(0) },
                MachineLimit::Multiplexer {
                    name: "tmux".into(),
                },
                MachineLimit::InheritedWindow,
                MachineLimit::SshKeyUsable {
                    path: "~/.ssh/id_ed25519".into(),
                    unencrypted: true,
                    in_agent: Some(false),
                },
                MachineLimit::SecretsInUse,
                MachineLimit::Hibernation,
            ],
        );
        assert_eq!(
            render_status(&r, None),
            text(&[
                "Target store:   ~/.config/apprafter (id 3f9c0a1b7d2e4c56; targets: prod, staging)",
                "Secrets:        locked — in the vault, opened by a password or the recovery key",
                "Slots:          lock password · recovery key",
                "                slot 3a4b5c6d  lock password",
                "                slot 7e8f9a0b  recovery key",
                "This terminal:  unlocked, 3 min left (a window lasts 5 min, restarted by each command that uses it)",
                "This computer:",
                "  ⚠ X11 session: any program running as you sees what you type, the lock password included",
                "  ⚠ Yama ptrace_scope is 0: programs running as you can attach to your shell",
                "  ⚠ The SSH key ~/.ssh/id_ed25519 that reaches your nodes has no passphrase",
                "  ℹ This terminal runs inside tmux: programs running as you can type into it",
                "  ℹ Everything started from this terminal can use its window, an AI agent included",
                "  ℹ While a command talks to a cluster, its kubeconfig is a file programs running as you can read",
                "  ℹ Hibernation writes memory to disk, an open window's key included",
                "The lock protects secrets at rest. While a command or the app uses one, it is in that process's memory and, for a kubeconfig, in a file programs running as you can read; the SSH key that fetches kubeconfigs stays outside the lock.",
            ])
        );
    }

    /// §3.13's variants of the window line; a holder of another version; a holder whose key is
    /// less protected than usual (T72, `window_hardening`); a slot this build refuses (L3 greps
    /// `kdf_too_weak`); nothing to report; the fallback holder base.
    #[test]
    fn every_window_variant_has_its_line() {
        for (window, line) in [
            (UnlockWindow::Closed, "This terminal:  no unlock window\n"),
            (UnlockWindow::NoTerminal, "This terminal:  not run from a terminal\n"),
            (
                UnlockWindow::EveryCommand,
                "This terminal:  every command asks (the store's window is 0 min)\n",
            ),
            (
                UnlockWindow::Unavailable {
                    reason: HolderUnavailableReason::PathTooLong,
                },
                "This terminal:  no window possible here (its socket path would be too long for this OS)\n",
            ),
            (
                UnlockWindow::Unavailable {
                    reason: HolderUnavailableReason::NotResponding,
                },
                "This terminal:  open, but its holder does not answer: every command asks; `apprafter lock now` ends it, or names the process to stop\n",
            ),
            (
                open(42, 1, "0.0.1", true),
                "This terminal:  unlocked, 42 s left (a window lasts 1 min, restarted by each command that uses it); its holder is apprafter 0.0.1\n",
            ),
        ] {
            let got = render_status(&locked(window.clone(), vec![]), None);
            assert!(got.contains(line), "{window:?}:\n{got}");
        }
        let weak = render_status(
            &locked(open(60, 5, env!("CARGO_PKG_VERSION"), false), vec![]),
            None,
        );
        assert!(
            weak.contains(
                "  ⚠ The unlock window's key is less protected than usual: its memory is not locked against paging\n"
            ),
            "{weak}"
        );
        let mut refused = locked(UnlockWindow::Closed, vec![]);
        refused.slots[0].refused = Some(SlotRefusalView::KdfTooWeak);
        assert!(render_status(&refused, None).contains(
            "Slots:          lock password (refused by this build: kdf_too_weak) · recovery key\n"
        ));
        assert!(render_status(&locked(UnlockWindow::Closed, vec![]), None)
            .contains("This computer:  nothing to report\n"));
        let fallback = render_status(
            &locked(
                UnlockWindow::Closed,
                vec![MachineLimit::RuntimeDirFallback {
                    path: "/s/run".into(),
                }],
            ),
            None,
        );
        assert!(
            fallback.contains(
                "This terminal:  no unlock window (holder base: /s/run, XDG_RUNTIME_DIR is not set)\n"
            ),
            "{fallback}"
        );
        assert!(
            fallback.contains("This computer:  nothing to report\n"),
            "{fallback}"
        );
    }

    /// D.4b B30 (F2): each slot by its short id beneath the `Slots:` line, which keeps its
    /// established wording (L3 reads the wire names there), with this build's refusal in words
    /// and every note said once beneath it.
    #[test]
    fn each_slot_is_listed_beneath_the_slots_line() {
        let mut r = locked(UnlockWindow::Closed, vec![]);
        r.slots[0].refused = Some(SlotRefusalView::KdfTooWeak);
        r.slots[0].notes = vec![apprafter_core::lock::SlotNote::ManagesStore];
        let got = render_status(&r, None);
        assert!(
            got.contains(
                "Slots:          lock password (refused by this build: kdf_too_weak) · recovery \
                 key\n                slot 3a4b5c6d  lock password\n"
            ),
            "{got}"
        );
        assert!(
            got.contains(
                "                               whoever knows it can also change how the store \
                 opens\n                slot 7e8f9a0b  recovery key\nThis terminal:"
            ),
            "{got}"
        );
    }

    /// A store in files: no id, no slots, no promise; an interrupted lock names its state.
    #[test]
    fn a_store_in_files_and_an_interrupted_one_say_so() {
        let mut files = locked(UnlockWindow::NoTerminal, vec![]);
        files.mode = SecretsMode::Files;
        files.store_id = None;
        files.slots = vec![];
        let got = render_status(&files, None);
        assert!(
            got.starts_with("Target store:   ~/.config/apprafter (targets: prod, staging)\n"),
            "{got}"
        );
        assert!(got.contains(
            "Secrets:        in files — readable by any program running as you; `apprafter lock on` protects them\n"
        ));
        assert!(
            !got.contains("Slots:") && !got.contains("The lock protects"),
            "{got}"
        );
        let mut locking = locked(UnlockWindow::Closed, vec![]);
        locking.mode = SecretsMode::Locking;
        assert!(render_status(&locking, None).contains(
            "Secrets:        locking — an earlier `apprafter lock on` did not finish: run it again, or `apprafter lock off` to back out\n"
        ));
        let mut unlocking = locked(UnlockWindow::Closed, vec![]);
        unlocking.mode = SecretsMode::Unlocking;
        assert!(render_status(&unlocking, None).contains(
            "Secrets:        unlocking — an earlier `apprafter lock off` did not finish: run it again\n"
        ));
        let mut rotating = locked(UnlockWindow::Closed, vec![]);
        rotating.mode = SecretsMode::Rotating;
        // The observation the report carried (WI-1024): held writer — retry words only,
        // never the interrupted repair advice; confirmed free — the interrupted line, as
        // before; an observation that could not be made — its own refusal, never either
        // state. Without an observation nothing is inferred either.
        assert!(render_status(&rotating, Some(&KeyChangeState::Interrupted)).contains(
            "Secrets:        rotating — an earlier key change (`apprafter lock rekey` or `apprafter lock recovery`) did not finish: run either again, or `apprafter lock off` to return the secrets to files\n"
        ));
        let running = render_status(&rotating, Some(&KeyChangeState::Running));
        assert!(
            running.contains(
                "Secrets:        rotating — a key change is running right now: check again once it ends\n"
            ),
            "{running}"
        );
        assert!(
            !running.contains("did not finish") && !running.contains("lock off"),
            "a running change is never given recovery advice: {running}"
        );
        let uncheckable = render_status(
            &rotating,
            Some(&KeyChangeState::Uncheckable(
                cli_core::CliError::StoreNotPrivate {
                    path: "/s".into(),
                    problem: cli_core::error::StoreFolderProblem::WritableByOthers,
                },
            )),
        );
        assert!(
            uncheckable.contains(
                "Secrets:        rotating — cannot tell whether a key change is running (other accounts can write to /s"
            )
                && uncheckable.contains("until that is fixed)\n"),
            "{uncheckable}"
        );
        assert!(
            !uncheckable.contains("did not finish") && !uncheckable.contains("running right now"),
            "an uncheckable store is never read as either state: {uncheckable}"
        );
        let unobserved = render_status(&rotating, None);
        assert!(
            unobserved.contains(
                "Secrets:        rotating — cannot tell whether a key change is running\n"
            ),
            "{unobserved}"
        );
    }
}

#[cfg(test)]
mod now_tests {
    use apprafter_core::CoreError;

    use super::{now_said, off_window_said};
    use crate::holder_window::Ended;

    /// T65, T59, rule 1: `lock now` says what came of the window, and a holder it could not end
    /// is an error that names it — never "no unlock window is open".
    #[test]
    fn lock_now_never_reads_a_window_it_could_not_end_as_none() {
        assert_eq!(
            now_said(Ended::None).unwrap(),
            "No unlock window is open in this terminal."
        );
        assert_eq!(
            now_said(Ended::Closed).unwrap(),
            "The unlock window in this terminal is closed."
        );
        let e = now_said(Ended::StillOpen { pid: Some(4242) }).unwrap_err();
        let said = e.to_string();
        assert!(
            said.contains("still open") && said.contains("pid 4242"),
            "{said}"
        );
        assert!(e.help.contains("4242"), "{}", e.help);
        assert!(now_said(Ended::StillOpen { pid: None }).is_err());
    }

    /// T56, rule 1: `lock off` says it ended this terminal's window, and names a holder
    /// it could not end — the store goes back to files while that holder keeps the key until it
    /// is stopped — and never stops for it (`off_window_said` only says).
    #[test]
    fn lock_off_names_a_window_it_could_not_end() {
        let closed = Some("The unlock window in this terminal is closed.".to_string());
        assert_eq!(off_window_said(Ok(Ended::Closed)), closed);
        assert_eq!(off_window_said(Ok(Ended::Stopped)), closed);
        assert_eq!(off_window_said(Ok(Ended::None)), None);
        assert_eq!(off_window_said(Err(CoreError::NoActiveTarget)), None);
        let said = off_window_said(Ok(Ended::StillOpen { pid: Some(4242) })).unwrap();
        let stop = if cfg!(windows) {
            "`taskkill /F /PID 4242`"
        } else {
            "`kill -9 4242`"
        };
        assert!(
            said.contains("could not be ended") && said.contains("pid 4242") && said.contains(stop),
            "{said}"
        );
        let said = off_window_said(Ok(Ended::StillOpen { pid: None })).unwrap();
        assert!(said.contains("could not be ended"), "{said}");
    }
}

/// WI-1016: what `lock off` says of the state WI-1011's outcome preserved and the folders no
/// target uses it re-sealed (B79/B85). The lines arrive as the core's own words —
/// `apprafter_core::lock::reseal`'s `set_aside_line`/`orphan_line`, `pub(crate)` there — so
/// each test pins them exactly as a real run returns them, and the renderer may add only its
/// lead-in. Pure string work: no store, no key, no process.
#[cfg(test)]
mod off_result_tests {
    use apprafter_core::lock::{DroppedCache, HelloKeyDeleted, HelloKeyGone, LockedOff};

    use super::off_result;

    /// An authenticated run's plain success: the secrets came back, nothing was set aside,
    /// no folder of no target was touched.
    fn unlocked() -> LockedOff {
        LockedOff {
            store: "/root".to_string(),
            store_id: Some("store-id".to_string()),
            not_locked: false,
            backed_out: false,
            tokens_restored: vec!["prod".to_string()],
            tokens_kept: Vec::new(),
            caches_resealed: 1,
            caches_dropped: Vec::new(),
            caches_left: Vec::new(),
            age_key: None,
            age_key_created: false,
            hello_keys: Vec::new(),
            set_aside: Vec::new(),
            orphans: Vec::new(),
        }
    }

    /// AC: empty lists add nothing — the ordinary success result is byte for byte as before.
    #[test]
    fn an_ordinary_unlock_says_no_more_than_before() {
        assert_eq!(
            off_result(&unlocked(), "~/store"),
            "Unlocked for good: the secrets of ~/store are in files again, and its vault is \
             deleted.\n"
        );
    }

    /// AC: a set-aside state is named where its preserved bytes stand, marked preserved but
    /// never claimed recovered, after the lines that say what came back in clear; an orphan
    /// folder is named with the core's B85 notice. The words are the core's own; the
    /// renderer adds only the lead-ins.
    #[test]
    fn set_aside_and_orphan_folders_are_named_after_what_came_back() {
        let mut done = unlocked();
        done.tokens_kept = vec!["prod".to_string()];
        done.caches_dropped = vec![DroppedCache {
            target: "staging".to_string(),
            secret: "kubeconfig".to_string(),
            why: "it is damaged; `--refresh` fetches it again".to_string(),
        }];
        done.caches_left = vec![DroppedCache {
            target: "staging".to_string(),
            secret: "argocd_password".to_string(),
            why: "left as it was".to_string(),
        }];
        // B79's words for a target's `state.json` renamed aside, and B85's for a folder no
        // target uses, as `lock off` returns them.
        done.set_aside = vec![String::from(
            "the state file of target `prod` did not parse and was renamed to \
             /root/state/prod/state.json.b79-1: `apprafter import --force --target prod` \
             rebuilds it, then `apprafter kubeconfig --refresh --target prod` and \
             `apprafter argocd-password --refresh --target prod` fetch its cached secrets \
             again — they were sealed to the store key this key change retired",
        )];
        done.orphans = vec![String::from(
            "a state folder left by an earlier target remove or rename: /root/state/old — \
             delete it unless a target will use that name",
        )];
        let expected = [
            "Unlocked for good: the secrets of ~/store are in files again, and its vault is \
             deleted.",
            "  `prod`: its credentials file held a token written while the store was locked, \
             which differs from the vault's; that token was kept.",
            "  dropped the cached kubeconfig of `staging`: it is damaged; `--refresh` fetches \
             it again",
            "  left the cached Argo CD admin password of `staging`: left as it was",
            "  preserved, not recovered: the state file of target `prod` did not parse and \
             was renamed to /root/state/prod/state.json.b79-1: `apprafter import --force \
             --target prod` rebuilds it, then `apprafter kubeconfig --refresh --target prod` \
             and `apprafter argocd-password --refresh --target prod` fetch its cached \
             secrets again — they were sealed to the store key this key change retired",
            "  orphan folder: a state folder left by an earlier target remove or rename: \
             /root/state/old — delete it unless a target will use that name",
        ]
        .join("\n");
        assert_eq!(off_result(&done, "~/store"), expected + "\n");
    }

    /// AC: the paths come from the file system and can carry escape bytes — the CLI's
    /// established `printable` presentation shows each as `?`, and a planted LF is masked
    /// too (a notice is one row), so neither rewrites the lines; no other byte of the
    /// core's words changes. Each notice adds exactly one row to the ordinary output.
    #[test]
    fn control_bytes_in_untrusted_paths_are_shown_as_placeholders() {
        let mut done = unlocked();
        let baseline = off_result(&done, "~/store");
        done.set_aside = vec![String::from(
            "a state file in a folder no target uses did not parse and was renamed to \
             /root/state/\u{1b}[31mold/state.json.b79-1\nand a planted second line",
        )];
        done.orphans = vec![String::from(
            "a state folder left by an earlier target remove or rename: /root/state/\u{7}old — \
             delete it unless a target will use that name\na second orphan line",
        )];
        let got = off_result(&done, "~/store");
        assert!(!got.chars().any(|c| c.is_control() && c != '\n'), "{got:?}");
        let notices = got
            .strip_prefix(&baseline)
            .expect("ordinary success header");
        assert_eq!(notices.lines().count(), 2, "{got:?}");
        assert!(
            got.contains(
                "  preserved, not recovered: a state file in a folder no target uses did not \
                 parse and was renamed to /root/state/?[31mold/state.json.b79-1?and a planted \
                 second line\n"
            ),
            "{got}"
        );
        assert!(
            got.contains(
                "  orphan folder: a state folder left by an earlier target remove or rename: \
                  /root/state/?old — delete it unless a target will use that name?a second \
                  orphan line\n"
            ),
            "{got}"
        );
        let aside = got.find("preserved, not recovered").unwrap();
        let orphan = got.find("orphan folder:").unwrap();
        assert!(aside < orphan, "{got}");
    }

    /// WI-1020: each Windows Hello result the core returned is one row naming the slot's
    /// own name and id (its first 8 characters, as surfaces show ids), and what became of
    /// the key — the core's typed result, a kept key with its own reason — after the
    /// notices, and never a claim of a native operation of this build.
    #[test]
    fn hello_goodbyes_name_each_slot_and_what_became_of_its_key() {
        let mut done = unlocked();
        done.hello_keys = vec![
            HelloKeyGone {
                slot: "0123456789abcdef0123456789abcdef".to_string(),
                label: "Windows Hello of walker on box-a".to_string(),
                deleted: HelloKeyDeleted::Deleted,
            },
            HelloKeyGone {
                slot: "fedcba9876543210fedcba9876543210".to_string(),
                label: "Windows Hello".to_string(),
                deleted: HelloKeyDeleted::OtherComputer,
            },
            HelloKeyGone {
                slot: "11111111111111111111111111111111".to_string(),
                label: "Windows Hello of walker on box-a".to_string(),
                deleted: HelloKeyDeleted::NotHere,
            },
            HelloKeyGone {
                slot: "22222222222222222222222222222222".to_string(),
                label: "Windows Hello of walker on box-a".to_string(),
                deleted: HelloKeyDeleted::Kept {
                    why: "this AppRafter cannot reach Windows Hello".to_string(),
                },
            },
        ];
        let expected = [
            "Unlocked for good: the secrets of ~/store are in files again, and its vault is \
             deleted.",
            "  Windows Hello key of `Windows Hello of walker on box-a` (slot 01234567): \
             deleted from this computer",
            "  Windows Hello key of `Windows Hello` (slot fedcba98): stays on the computer \
             its slot was made on",
            "  Windows Hello key of `Windows Hello of walker on box-a` (slot 11111111): was \
             not on this computer",
            "  Windows Hello key of `Windows Hello of walker on box-a` (slot 22222222): kept \
             on this computer: this AppRafter cannot reach Windows Hello",
        ]
        .join("\n");
        assert_eq!(off_result(&done, "~/store"), expected + "\n");
    }

    /// WI-1020: a kept key's reason is the core's own words, shown whole but on one row: a
    /// control byte or a planted LF in an untrusted name, id or reason is masked, never the
    /// truth around it, and no row claims a deletion that did not happen.
    #[test]
    fn a_kept_hello_key_says_its_reason_whole_on_one_row() {
        let mut done = unlocked();
        done.hello_keys = vec![HelloKeyGone {
            slot: "33333333\n4444".to_string(),
            label: "Windows Hello of wal\u{7}ker".to_string(),
            deleted: HelloKeyDeleted::Kept {
                why: "the system refused the deletion\nand the key still signs".to_string(),
            },
        }];
        let got = off_result(&done, "~/store");
        assert!(!got.chars().any(|c| c.is_control() && c != '\n'), "{got:?}");
        let notices = got
            .strip_prefix(&off_result(&unlocked(), "~/store"))
            .expect("ordinary success header");
        assert_eq!(notices.lines().count(), 1, "{got:?}");
        assert!(
            got.contains(
                "  Windows Hello key of `Windows Hello of wal?ker` (slot 33333333): kept on \
                 this computer: the system refused the deletion?and the key still signs\n"
            ),
            "{got}"
        );
    }
}

/// WI-1021: the interrupted rotation's `lock off` — its plan head, the line its prompt says
/// only after a wrong opener, and the factored loop driving both against a real store (the
/// prompt engine's `Script`; the real `lock::open_at` opens). The genuine interrupted-change
/// path — the cut, the PTTY, the decryption walk — is the parent WI-1020's.
#[cfg(test)]
mod rotate_off_tests {
    use apprafter_core::lock::{LockOffStart, OpenedVault, PromptSlots};
    use apprafter_core::secrets::testing::locked_store;
    use apprafter_core::secrets::{SecretsMode, StoreId};
    use apprafter_core::vault::{KdfPolicy, SlotInput, VaultId};
    use apprafter_core::{CoreResult, SecretString};

    use super::{off_plan_head, off_retry_line, NOT_THE_KEY, ROTATE_RETRY};
    use crate::prompt::words::SecretWords;
    use crate::prompt::Script;
    use crate::vault_access::{ask_until, Asking};

    /// A rotation start: the store id the tests use, the vault the change proposed (its
    /// bytes matter to no word here).
    fn rotate() -> LockOffStart {
        LockOffStart::Rotate {
            id: StoreId::parse("0123456789abcdef").unwrap(),
            to: VaultId([0; 16]),
        }
    }

    /// The id the other starts carry.
    fn id() -> StoreId {
        StoreId::parse("0123456789abcdef").unwrap()
    }

    /// The interrupted rotation's plan says what it does, in a lead that names no leaf this
    /// branch has not shipped: an earlier key change did not finish, and its secrets go back
    /// to files.
    #[test]
    fn the_rotations_plan_says_its_secrets_go_back_to_files() {
        assert_eq!(
            off_plan_head(&rotate(), "~/store"),
            "An earlier key change did not finish: put the secrets of the target store at \
             ~/store back in files:\n"
        );
    }

    /// Every other start's head is byte for byte what shipped before the rotation had its
    /// own: the ordinary unlock, the back-out of an interrupted `lock on`, the finish of an
    /// interrupted `lock off`.
    #[test]
    fn every_other_head_is_unchanged() {
        let shown = "~/store";
        let ordinary = "Put the secrets of the target store at ~/store back in files:\n";
        assert_eq!(off_plan_head(&LockOffStart::NotLocked, shown), ordinary);
        assert_eq!(
            off_plan_head(
                &LockOffStart::Unlock {
                    id: id(),
                    from: SecretsMode::Locked
                },
                shown
            ),
            ordinary
        );
        let back_out =
            "Back out of the interrupted `apprafter lock on` of the target store at ~/store:\n";
        assert_eq!(
            off_plan_head(&LockOffStart::BackOutNoVault, shown),
            back_out
        );
        assert_eq!(
            off_plan_head(
                &LockOffStart::Unlock {
                    id: id(),
                    from: SecretsMode::Locking
                },
                shown
            ),
            back_out
        );
        let finish = "Finish the interrupted `apprafter lock off`: put the secrets of the \
                      target store at ~/store back in files:\n";
        assert_eq!(
            off_plan_head(&LockOffStart::FinishNoVault { id: id() }, shown),
            finish
        );
        assert_eq!(
            off_plan_head(
                &LockOffStart::Unlock {
                    id: id(),
                    from: SecretsMode::Unlocking
                },
                shown
            ),
            finish
        );
    }

    /// The line about earlier secrets is the rotation's alone: no other start of `lock off`
    /// says anything after a wrong opener.
    #[test]
    fn only_the_rotation_says_what_earlier_secrets_may_do() {
        assert_eq!(off_retry_line(&rotate()), Some(ROTATE_RETRY));
        for start in [
            LockOffStart::NotLocked,
            LockOffStart::BackOutNoVault,
            LockOffStart::FinishNoVault { id: id() },
            LockOffStart::Unlock {
                id: id(),
                from: SecretsMode::Locked,
            },
            LockOffStart::Unlock {
                id: id(),
                from: SecretsMode::Locking,
            },
            LockOffStart::Unlock {
                id: id(),
                from: SecretsMode::Unlocking,
            },
        ] {
            assert_eq!(off_retry_line(&start), None, "{start:?}");
        }
    }

    /// The line says what an earlier secret may still open — and nothing more: no promise it
    /// works, no reason why not (that walk is the parent's), no command this branch does not
    /// ship, and no new question asked.
    #[test]
    fn the_line_about_earlier_secrets_promises_nothing() {
        assert!(ROTATE_RETRY.contains("may still open"), "{ROTATE_RETRY}");
        assert!(
            ROTATE_RETRY.contains(
                "which recovery key is valid depends on whether the interrupted key \
                 change wrote its replacement"
            ) || ROTATE_RETRY.contains("which recovery key is valid depends on whether it did"),
            "{ROTATE_RETRY}"
        );
        assert!(!ROTATE_RETRY.contains("will open"), "{ROTATE_RETRY}");
        assert!(!ROTATE_RETRY.contains("always"), "{ROTATE_RETRY}");
        for not_shipped in ["lock rekey", "lock recovery", "lock slot add"] {
            assert!(
                !ROTATE_RETRY.contains(not_shipped),
                "`{not_shipped}` is not this branch's: {ROTATE_RETRY}"
            );
        }
        assert!(!ROTATE_RETRY.contains("[y/N]"), "{ROTATE_RETRY}");
        assert!(ROTATE_RETRY.ends_with('\n'), "{ROTATE_RETRY}");
    }

    /// The words the test's prompt uses: the store opens with its recovery key alone, so the
    /// question names that and nothing else, as `confirm_question` shapes it.
    fn asked(words: &SecretWords) -> String {
        format!("{} of ~/store, to confirm: ", words.head())
    }

    /// The store's recovery key as typed: its two lines.
    fn key_of(made: &apprafter_core::secrets::testing::LockedTestStore) -> String {
        made.recovery_key().expose().to_string()
    }

    /// A recovery key with one character of its first group flipped: the shape of a real
    /// key, a checksum that refuses it.
    fn mistyped(right: &str) -> String {
        let (prefix, data) = right.split_at(right.find('\n').unwrap() + 1);
        let mut chars: Vec<char> = data.chars().collect();
        chars[0] = if chars[0] == 'Q' { 'P' } else { 'Q' };
        format!("{prefix}{}", chars.into_iter().collect::<String>())
    }

    /// The interrupted rotation's `lock off` at the prompt, through the factored loop with
    /// its real opening and its real line: a wrong opener is told in its kinds, then what an
    /// earlier secret may still open — and the recovery key typed next opens the real store,
    /// one of the same three attempts per answer.
    #[test]
    fn the_rotations_prompt_tells_what_an_earlier_secret_may_do_and_the_retry_opens() {
        let dir = tempfile::tempdir().unwrap();
        let made = locked_store(dir.path(), &[("prod", None)]);
        let words = SecretWords::of(PromptSlots::default());
        let root = dir.path().to_path_buf();
        let key = key_of(&made);
        let script = Script::new(vec![Ok("the earlier secret"), Ok(key.as_str())]);
        let asked = asked(&words);
        let asking = Asking {
            intro: "",
            question: &asked,
            words: &words,
            machine: None,
            account: None,
            policy: KdfPolicy::active(),
        };
        let id = made.store_id.clone();
        let mut open = |secret: SecretString| -> CoreResult<OpenedVault> {
            apprafter_core::lock::open_at(
                &root,
                &id,
                SlotInput::from_input(secret, None),
                KdfPolicy::active(),
            )
        };
        let opened = ask_until(
            &script,
            &root,
            &asking,
            off_retry_line(&rotate()).unwrap_or(""),
            &mut open,
        )
        .unwrap();
        assert_eq!(opened.vault_id, made.vault_id, "the retry opened");
        assert_eq!(script.asked(), vec![asked.clone(), asked]);
        assert_eq!(script.told(), format!("{NOT_THE_KEY}{ROTATE_RETRY}"));
    }

    /// A mistyped recovery key at the rotation's prompt keeps its own error, word for word,
    /// and costs one of the same attempts; the line about earlier secrets follows it, and
    /// the key typed right next opens the real store.
    #[test]
    fn the_rotations_mistyped_key_keeps_its_error_and_the_line_follows() {
        let dir = tempfile::tempdir().unwrap();
        let made = locked_store(dir.path(), &[("prod", None)]);
        let words = SecretWords::of(PromptSlots::default());
        let root = dir.path().to_path_buf();
        let key = key_of(&made);
        let slip = mistyped(&key);
        let script = Script::new(vec![Ok(slip.as_str()), Ok(key.as_str())]);
        let asked = asked(&words);
        let asking = Asking {
            intro: "",
            question: &asked,
            words: &words,
            machine: None,
            account: None,
            policy: KdfPolicy::active(),
        };
        let id = made.store_id.clone();
        let mut open = |secret: SecretString| -> CoreResult<OpenedVault> {
            apprafter_core::lock::open_at(
                &root,
                &id,
                SlotInput::from_input(secret, None),
                KdfPolicy::active(),
            )
        };
        let opened = ask_until(
            &script,
            &root,
            &asking,
            off_retry_line(&rotate()).unwrap_or(""),
            &mut open,
        )
        .unwrap();
        assert_eq!(opened.vault_id, made.vault_id);
        let told = script.told();
        let error_end = told.find('\n').unwrap();
        assert!(
            told.starts_with("The recovery key is mistyped near group"),
            "{told}"
        );
        assert!(told[error_end + 1..].starts_with(ROTATE_RETRY), "{told}");
        assert_eq!(script.asked(), vec![asked.clone(), asked]);
    }
}
