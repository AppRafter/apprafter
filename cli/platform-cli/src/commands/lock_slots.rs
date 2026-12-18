// SPDX-License-Identifier: FSL-1.1-Apache-2.0

//! `apprafter lock slot list|add|remove` (D.4b-e1b; overview B18–B21, B26, B30, B60, B61,
//! B76, B77; ADR 0069 §6, §10): the ways a locked target store opens. `list` is a diagnostic
//! — it asks nothing, opens nothing and asks no holder (S7, T66); `add` and `remove` plan
//! without a secret and refuse before anything is asked, then ask a fresh secret of any slot
//! at this terminal — never an unlock window's key (B19, B60, O11) — and write the vault once
//! (`lock::slots`). The rows here are `lock status`'s too.

use std::path::Path;

use apprafter_core::lock::limits::{LimitClient, SshFacts};
use apprafter_core::lock::{self, text, LockReport, PromptSlots, SlotNote, SlotRefusalView};
use apprafter_core::lock::{AccountChecked, AccountPasswordCheck, BackoffFact, CheckBackend};
use apprafter_core::lock::{MachineFact, PasswordAdvice, PasswordFact, SlotAddKind};
use apprafter_core::lock::{SlotAddPayload, SlotAdded, SlotFacts, SlotRef, WayFacts};
use apprafter_core::lock::{SlotRemovePayload, SlotRemoved};
use apprafter_core::lock::{SlotView, UnlockWindow};
use apprafter_core::secrets::{LockSlotKind, SecretsMode};
use apprafter_core::vault::{KdfPolicy, NewSlot};
use apprafter_core::{CancellationToken, ChangeAction, CoreError, Plan, PlannedChange};
use cli_core::{AccountCheckUnavailable, AccountPasswordRefusal, CliError};

use super::lock::{account_prompt, confirm_question, named, new_password};
use super::lock::{short_account_password, Progress, ACCOUNT_CHECK_NOTE, ADD_ANYWAY};
use crate::cli::{SlotCommand, SlotKindArg};
use crate::commands::target::completed;
use crate::context::{cli_context, diagnostic_context, into_cli_error};
use crate::os_slots::OsSlots;
use crate::prompt::printable;
use crate::prompt::words::SecretWords;
use crate::prompt::{Asker, Terminal};
use crate::render::core_error::report;
use crate::sandbox::OsAuthFenced;
use crate::vault_access::{ask_and_open, prompt_refusal, sentence};

/// A row of `store.yaml`'s mirror has no id to show (an interrupted lock flow, no vault).
const NO_ID: &str = "--------";
/// "slot 3a4b5c6d  ": a row's refusal and notes stand beneath its label.
const UNDER: usize = 15;
/// B76, after the rows: the store has ways in, and only its recovery key opens it here.
const ONLY_KEY_LISTED: &str = "On this computer only the recovery key opens this store: none \
     of its other slots opens here.\n";
/// O-b8 (B60), at the end of every slot plan.
const ANY_SECRET_CONFIRMS: &str = "Any one of this store's secrets confirms it, asked now even \
      in an unlocked terminal.\n";
/// B61: the way to a separate lock password, said before anything is asked.
const ADD_LOCK_PASSWORD_INSTEAD: &str = "To add a separate lock password instead, press Ctrl-C \
      now and run `apprafter lock slot add password`.\n";
/// Deviation 8: an empty entry at the account-password prompt is asked again.
const EMPTY_ACCOUNT_PASSWORD: &str = "An account-password slot needs your account password: \
      type it, or press Ctrl-C — `apprafter lock slot add password` adds a separate lock \
      password instead.\n";
/// B2: a short account password declined after the check.
const NOT_ADDED: &str = "Nothing was written: the store opens as before.\n";
/// B77 (B65's spirit): after this computer's account-password slot was replaced.
const REKEY_AFTER_CHANGE: &str = "A copy of the vault made before this still opens with the \
      previous account password. If you changed it because someone may know it, run \
      `apprafter lock rekey`.\n";
/// No key changed: the windows other terminals hold still open this vault.
const WINDOWS_STAY: &str = "Unlock windows open in other terminals stay open: no key changed.\n";
/// B21: after a removal, what it did not change.
const REMOVED_KEEPS: &str = "Its keys did not change: a copy of the vault made before this still \
      opens with the removed slot's secret, and unlock windows open in other terminals stay open. \
      `apprafter lock rekey` replaces the keys.\n";

pub(crate) fn run(action: SlotCommand) -> miette::Result<()> {
    match action {
        SlotCommand::List => list(),
        SlotCommand::Add { kind } => add(&Terminal, slot_add_kind(kind)),
        SlotCommand::Remove { slot } => remove(&Terminal, &slot),
    }
}

fn slot_add_kind(kind: SlotKindArg) -> SlotAddKind {
    match kind {
        SlotKindArg::Password => SlotAddKind::Password,
        SlotKindArg::OsPassword => SlotAddKind::OsPassword,
    }
}

/// `apprafter lock slot add <KIND>` (module docs; overview B18, B20, B26, B54, B60, B61, B77,
/// B88): the account-password fence before anything reads the store (B16, B82); the plan,
/// which refuses before anything is asked; this computer's answers for the account password,
/// in B88's order; the plan's text with its costs; a fresh secret of any slot (B60) — even
/// inside an unlock window, never the window's key (O11); the new slot's secret; one write.
fn add(asker: &dyn Asker, kind: SlotAddKind) -> miette::Result<()> {
    crate::vault_access::insecure_kdf_note();
    let slots = crate::os_slots::process();
    if let Some(fenced) = fence_refusal(kind, &slots) {
        return Err(miette::Report::new(fenced));
    }
    let ctx = cli_context()?;
    let root = ctx.config_root().to_path_buf();
    let (shown, targets) = named(&ctx);
    let plan = lock::plan_slot_add(&ctx, kind, &*slots).map_err(report)?;
    if kind == SlotAddKind::OsPassword {
        account_facts(&*slots).map_err(miette::Report::new)?;
    }
    show(asker, &root, &add_plan_text(&plan, &shown, &targets))?;
    let id = plan.payload.store_id().clone();
    let opened = ask_and_open(
        asker,
        &root,
        &id,
        "",
        &|words: &SecretWords| confirm_question(words, &shown),
        KdfPolicy::active(),
    )
    .map_err(miette::Report::new)?;
    let new = match kind {
        SlotAddKind::Password => NewSlot::Password {
            secret: new_password(asker, &shown)
                .map_err(|e| miette::Report::new(prompt_refusal(&root)(e)))?,
            label: lock::PASSWORD_LABEL.to_string(),
        },
        SlotAddKind::OsPassword => {
            account_password_slot(asker, &slots, &root).map_err(miette::Report::new)?
        }
    };
    eprintln!("Adding...");
    let done = completed(
        lock::execute_slot_add(
            &ctx,
            plan,
            opened,
            new,
            &Progress,
            &CancellationToken::new(),
        )
        .map_err(report)?,
    )?;
    print!("{}", added_text(&done, &shown));
    Ok(())
}

/// B16, B82 (G-OS5): under `APPRAFTER_SANDBOX` the glue holds no real backend for an account
/// the fence refuses, so an account-password slot is refused before anything reads the store —
/// `apprafter::sandbox::os_auth`, in the fence's words. A lock password needs no backend.
fn fence_refusal(kind: SlotAddKind, slots: &OsSlots) -> Option<OsAuthFenced> {
    (kind == SlotAddKind::OsPassword && slots.fenced())
        .then(|| OsAuthFenced::slot_add(slots.fenced_by()))
}

/// What this computer says before its account password is asked (B88 after the plan's machine
/// id, Deviation 7): no check here, no place for the back-off's record, a back-off in force,
/// no password on this account — each `account_password_refused`, each fact asked only when
/// every earlier one was clear.
fn account_facts(slots: &dyn WayFacts) -> Result<(), CliError> {
    let refused = |reason| CliError::AccountPasswordRefused {
        reason,
        messages: Vec::new(),
    };
    let unavailable = |what| refused(AccountPasswordRefusal::Unavailable { what });
    match slots.account_check() {
        CheckBackend::Ready => {}
        CheckBackend::NoLibpam => return Err(unavailable(AccountCheckUnavailable::NoLibpam)),
        CheckBackend::NoService => return Err(unavailable(AccountCheckUnavailable::NoService)),
        CheckBackend::NoCheckRoute => {
            return Err(unavailable(AccountCheckUnavailable::NoCheckRoute))
        }
        CheckBackend::NoAccount => return Err(unavailable(AccountCheckUnavailable::NoAccount)),
        // WI-545: with no_new_privs the system's set-uid helper cannot check, and may count
        // the typed password — an add spends no check on it (B88 (3), a refusal here too).
        CheckBackend::NoNewPrivs => return Err(unavailable(AccountCheckUnavailable::NoNewPrivs)),
    }
    match slots.backoff() {
        BackoffFact::Clear => {}
        BackoffFact::NoRecord => return Err(unavailable(AccountCheckUnavailable::NoBackoffRecord)),
        BackoffFact::Wait { wait_secs } => {
            return Err(refused(AccountPasswordRefusal::Backoff { wait_secs }))
        }
    }
    if slots.password_status() == PasswordFact::NoPassword {
        return Err(refused(AccountPasswordRefusal::NoPassword));
    }
    Ok(())
}

/// This computer's account password as a new slot (B10, B11, B54, B75, B77; G-OS6): the
/// check said first; an empty entry, or one no slot could hold, said and asked again before the
/// system is asked anything; the system's one check; a short password the system took kept
/// only on `y` (B2). Only the glue builds the slot, bound to this computer's machine id —
/// the one the plan named (c1 refuses a slot bound to another).
fn account_password_slot(
    asker: &dyn Asker,
    slots: &OsSlots,
    root: &Path,
) -> Result<NewSlot, CliError> {
    let refused = prompt_refusal(root);
    let MachineFact::Id(machine) = slots.machine_id() else {
        return Err(no_machine_id());
    };
    asker.tell(ACCOUNT_CHECK_NOTE).map_err(&refused)?;
    let question = account_prompt(slots.account_name().as_deref(), false);
    let (typed, advice) = loop {
        let typed = asker.ask(&question).map_err(&refused)?;
        if typed.expose().is_empty() {
            asker.tell(EMPTY_ACCOUNT_PASSWORD).map_err(&refused)?;
            continue;
        }
        match lock::check_account_password(&typed) {
            Ok(advice) => break (typed, advice),
            Err(CoreError::Cli(e @ CliError::AccountPasswordRefused { .. })) => asker
                .tell(&format!("{}.\n", sentence(&e.to_string())))
                .map_err(&refused)?,
            Err(e) => return Err(into_cli_error(e)),
        }
    };
    let new = match slots.check(&typed, &machine) {
        AccountChecked::Verified(new) => new,
        AccountChecked::Refused { reason, messages } => {
            return Err(CliError::AccountPasswordRefused { reason, messages })
        }
    };
    if let Some(PasswordAdvice::Short { chars, recommended }) = advice {
        asker
            .tell(&short_account_password(chars, recommended))
            .map_err(&refused)?;
        let answer = asker.answer(ADD_ANYWAY).map_err(&refused)?;
        if !matches!(answer.trim().to_ascii_lowercase().as_str(), "y" | "yes") {
            asker.tell(NOT_ADDED).map_err(&refused)?;
            return Err(CliError::Cancelled);
        }
    }
    Ok(new)
}

fn no_machine_id() -> CliError {
    CliError::AccountPasswordRefused {
        reason: AccountPasswordRefusal::Unavailable {
            what: AccountCheckUnavailable::NoMachineId,
        },
        messages: Vec::new(),
    }
}

/// `apprafter lock slot remove <SLOT>` (module docs; overview B21, B60): the plan, which refuses
/// before anything is asked — the last recovery key, a removal that leaves no slot this build
/// opens, a slot it cannot name; its text, which says the keys stay as they are and what the
/// store then opens with here; a fresh secret of any slot, the removed one's own included
/// (O-b8), even inside an unlock window; one write.
fn remove(asker: &dyn Asker, given: &str) -> miette::Result<()> {
    crate::vault_access::insecure_kdf_note();
    let ctx = cli_context()?;
    let root = ctx.config_root().to_path_buf();
    let (shown, targets) = named(&ctx);
    let facts = crate::vault_access::slot_facts();
    let plan = lock::plan_slot_remove(&ctx, given, &*facts).map_err(report)?;
    show(asker, &root, &remove_plan_text(&plan, &shown, &targets))?;
    let id = plan.payload.store_id().clone();
    let opened = ask_and_open(
        asker,
        &root,
        &id,
        "",
        &|words: &SecretWords| confirm_question(words, &shown),
        KdfPolicy::active(),
    )
    .map_err(miette::Report::new)?;
    eprintln!("Removing...");
    let done = completed(
        lock::execute_slot_remove(&ctx, plan, opened, &Progress, &CancellationToken::new())
            .map_err(report)?,
    )?;
    print!("{}", removed_text(&done, &shown));
    Ok(())
}

/// `lock slot remove`'s plan (B21, B68, B76): the slot that stops opening the vault, what the
/// removal keeps as it was, what the store then opens with on this computer; that any one of
/// the store's secrets confirms it (O-b8). Printable only.
fn remove_plan_text(plan: &Plan<SlotRemovePayload>, shown: &str, targets: &str) -> String {
    let mut out = format!("Remove a way to open the target store at {shown} ({targets}):\n");
    for change in &plan.changes {
        out.push_str(&plan_line(change));
    }
    out.push_str(ANY_SECRET_CONFIRMS);
    printable(&out)
}

/// What a removal did (B21, B60): the slot removed, by its short id; what the store opens with
/// now; the slot whose secret allowed it; that its keys did not change.
fn removed_text(done: &SlotRemoved, shown: &str) -> String {
    let remains = done
        .remains
        .iter()
        .map(|slot| format!("{} (slot {})", slot.label, text::short_id(&slot.id)))
        .collect::<Vec<_>>()
        .join(", ");
    printable(&format!(
        "Removed from the target store at {shown}: {} (slot {}).\nIt opens with: {remains}.\n\
             Allowed by {} (slot {}).\n{REMOVED_KEEPS}",
        done.removed.label,
        text::short_id(&done.removed.id),
        slot_name(&done.opened_with),
        text::short_id(&done.opened_with.id),
    ))
}

/// A plan's text where a person reads it: at the terminal when one asks, else on stderr.
fn show(asker: &dyn Asker, root: &Path, text: &str) -> miette::Result<()> {
    if asker.present() {
        asker
            .tell(text)
            .map_err(|e| miette::Report::new(prompt_refusal(root)(e)))
    } else {
        eprint!("{text}");
        Ok(())
    }
}

/// `lock slot add`'s plan (B20, B61, B70, B76, B77): what it adds and replaces; what the new
/// slot costs, each cost in full, before any secret is asked; the way to a lock password
/// instead; that any one of the store's secrets confirms it (O-b8). Printable only: labels
/// and paths come from files.
fn add_plan_text(plan: &Plan<SlotAddPayload>, shown: &str, targets: &str) -> String {
    let payload = &plan.payload;
    add_plan_words(
        &plan.changes,
        payload.kind(),
        payload.notes(),
        shown,
        targets,
    )
}

/// [`add_plan_text`] from its parts — c1's payload cannot be built without a store, so the
/// unit test calls this (critic finding 7).
fn add_plan_words(
    changes: &[PlannedChange],
    kind: SlotAddKind,
    notes: &[SlotNote],
    shown: &str,
    targets: &str,
) -> String {
    let mut out = format!("Add a way to open the target store at {shown} ({targets}):\n");
    for change in changes {
        out.push_str(&plan_line(change));
    }
    let kind = match kind {
        SlotAddKind::Password => LockSlotKind::Password,
        SlotAddKind::OsPassword => LockSlotKind::OsPassword,
    };
    for note in notes {
        out.push_str(text::plan_note_line(note, kind));
        out.push('\n');
    }
    if kind == LockSlotKind::OsPassword {
        out.push_str(ADD_LOCK_PASSWORD_INSTEAD);
    }
    out.push_str(ANY_SECRET_CONFIRMS);
    printable(&out)
}

/// One change of a slot plan: what happens, to which slot, and why; a removal's "after this"
/// row says what the store then opens with.
fn plan_line(c: &PlannedChange) -> String {
    let action = match c.action {
        ChangeAction::Create => "add",
        ChangeAction::Replace => "replace",
        ChangeAction::Delete => "remove",
        _ if c.kind == "Slots" => "then",
        _ => "keep",
    };
    match c.detail.as_deref() {
        Some(detail) if c.kind == "Slots" => format!("  {action:<8}{detail}\n"),
        Some(detail) => format!("  {action:<8}{}: {detail}\n", c.object),
        None => format!("  {action:<8}{}\n", c.object),
    }
}

/// What an add did (B20, B60, B77): the slot added, by its short id; this computer's slot it
/// replaced; the slot whose fresh secret allowed it; after a replacement, that the previous
/// account password still opens copies made before; that windows elsewhere stay open.
fn added_text(done: &SlotAdded, shown: &str) -> String {
    let mut out = format!(
        "Added to the target store at {shown}: {} (slot {}).\n",
        done.added.label,
        text::short_id(&done.added.id)
    );
    for old in &done.replaced {
        out.push_str(&format!(
            "It replaces {} (slot {}).\n",
            old.label,
            text::short_id(&old.id)
        ));
    }
    out.push_str(&format!(
        "Allowed by {} (slot {}).\n",
        slot_name(&done.opened_with),
        text::short_id(&done.opened_with.id)
    ));
    if !done.replaced.is_empty() {
        out.push_str(REKEY_AFTER_CHANGE);
    }
    out.push_str(WINDOWS_STAY);
    printable(&out)
}

/// A slot as a sentence names it.
fn slot_name(slot: &SlotRef) -> String {
    match slot.kind {
        LockSlotKind::Password => "the lock password".to_string(),
        LockSlotKind::RecoveryKey => "the recovery key".to_string(),
        LockSlotKind::OsPassword => "your account password".to_string(),
        _ => slot.label.clone(),
    }
}

/// `apprafter lock slot list` (B30; S7, T66): stdout, exit 0. A diagnostic, so it takes the
/// diagnostic context: nothing it reads can reach a prompt or a holder. It prints no limit —
/// `lock status` says those — so its client gives no terminal, SSH key or agent facts (the
/// report still computes the static ones, unprinted).
fn list() -> miette::Result<()> {
    let ctx = diagnostic_context()?;
    crate::holder_window::fast_kdf_note();
    let quiet = LimitClient::Cli {
        terminal: None,
        ssh: SshFacts::default(),
    };
    let facts = crate::vault_access::slot_facts();
    let r = lock::status(&ctx, UnlockWindow::NoTerminal, &quiet, &*facts).map_err(report)?;
    // One typed observation beside the read-only report (WI-1024): the lock is asked only
    // where the store reads `secrets: rotating`, zero-wait, never a secret.
    let key_change = lock::key_change_state(&r, &ctx.store());
    print!("{}", list_text(&r, key_change.as_ref()));
    Ok(())
}

/// What `lock slot list` prints (B30, B76): the store's state, each slot's rows, and — where
/// the store has ways in and only its recovery key opens it here — that line. A store whose
/// lock state is not settled (a change in progress, or one that did not finish) is said to be
/// just that: what was writing it, and when it will end, is not known here. A rotating store
/// says what its lock observes (WI-1024): a key change running right now gets retry words
/// only; a confirmed-free one that the earlier change did not finish, and what finishes it;
/// an observation that could not be made carries its own refusal — never read as either
/// state.
fn list_text(r: &LockReport, key_change: Option<&apprafter_core::lock::KeyChangeState>) -> String {
    use apprafter_core::lock::KeyChangeState;
    let store = printable(&r.store);
    let mut out = match r.mode {
        SecretsMode::Files => {
            return format!(
                "The target store at {store} is not locked: its secrets are in files, so it \
                 has no slots. `apprafter lock on` protects them.\n"
            );
        }
        SecretsMode::Locked => format!("Slots of the target store at {store}:\n"),
        SecretsMode::Locking => format!(
            "Slots of the target store at {store} — a lock change is in progress or did not \
             finish: try again once it ends, or `apprafter lock off` to back it out:\n"
        ),
        SecretsMode::Unlocking => format!(
            "Slots of the target store at {store} — an unlock is in progress or did not \
             finish: try again once it ends, or `apprafter lock off` to put the secrets back \
             in files:\n"
        ),
        SecretsMode::Rotating => match key_change {
            Some(KeyChangeState::Running) => format!(
                "Slots of the target store at {store} — a key change is running right now: \
                 check again once it ends:\n"
            ),
            Some(KeyChangeState::Interrupted) => format!(
                "Slots of the target store at {store} — an earlier key change (`apprafter \
                 lock rekey` or `apprafter lock recovery`) did not finish: run either \
                 again, or `apprafter lock off` to return the secrets to files:\n"
            ),
            other => {
                let why = match other {
                    Some(KeyChangeState::Uncheckable(e)) => format!(" ({e})"),
                    _ => String::new(),
                };
                format!(
                    "Slots of the target store at {store} — cannot tell whether a key change \
                     is running{why}:\n"
                )
            }
        },
    };
    for row in slot_rows(&r.slots, "  ") {
        out.push_str(&row);
        out.push('\n');
    }
    if PromptSlots::of(&r.slots).only_the_recovery_key_here() {
        out.push_str(ONLY_KEY_LISTED);
    }
    out
}

/// Each slot as `lock slot list` and `lock status` list it (B30, B61, B70, B76; rule 1):
/// `indent`, `slot` and the first 8 characters of its id, its label — every control character
/// shown as `?` — then beneath the label, one per line, this build's refusal in words and
/// every note.
pub(crate) fn slot_rows(slots: &[SlotView], indent: &str) -> Vec<String> {
    let under = format!("{indent}{}", " ".repeat(UNDER));
    let mut rows = Vec::new();
    for s in slots {
        let id = s.id.as_deref().map_or(NO_ID, text::short_id);
        rows.push(format!("{indent}slot {id}  {}", printable(&s.label)));
        if let Some(line) = refusal_line(s) {
            rows.push(format!("{under}{line}"));
        }
        for note in &s.notes {
            rows.push(format!("{under}{}", text::note_line(note)));
        }
    }
    rows
}

/// This build's refusal of `s`, in words (B18, B30, B36, B77) — none where a note already says
/// why it does not open here. The wire names stay on `lock status`'s `Slots:` line (L3).
fn refusal_line(s: &SlotView) -> Option<&'static str> {
    let said = s.notes.iter().any(|n| {
        matches!(
            n,
            SlotNote::OsPasswordOtherComputer
                | SlotNote::NoMachineId
                | SlotNote::HelloOtherComputer
        )
    });
    Some(match s.refused? {
        SlotRefusalView::GestureNotHere if said => return None,
        SlotRefusalView::GestureNotHere => "does not open here: this OS has no slot of its kind",
        SlotRefusalView::KdfTooWeak => {
            "not opened by this AppRafter: its key derivation is weaker than this build \
             accepts"
        }
        SlotRefusalView::KdfOutOfRange => {
            "not opened by this AppRafter: its key derivation is outside what this build runs"
        }
        SlotRefusalView::NewerKind => "made by a newer AppRafter: kept, and not opened by this one",
        SlotRefusalView::SecondOfKind => {
            "a second slot of its kind, which no prompt tries: kept, never opened"
        }
    })
}

#[cfg(test)]
mod tests {
    use apprafter_core::secrets::LockSlotKind;
    use apprafter_os_slots::stand_in::Call;

    use super::*;
    use crate::os_slots::{scripted, OsSlots};
    use crate::prompt::Script;

    const ACCOUNT_ID: &str = "3a4b5c6d00000000000000000000000a";
    const KEY_ID: &str = "7e8f9a0b00000000000000000000000b";

    fn view(id: Option<&str>, kind: LockSlotKind, label: &str) -> SlotView {
        SlotView {
            id: id.map(str::to_string),
            kind,
            label: label.into(),
            refused: None,
            notes: Vec::new(),
        }
    }

    fn account(notes: Vec<SlotNote>, refused: Option<SlotRefusalView>) -> SlotView {
        SlotView {
            notes,
            refused,
            ..view(
                Some(ACCOUNT_ID),
                LockSlotKind::OsPassword,
                "account password of walker on box-a",
            )
        }
    }

    fn key() -> SlotView {
        view(Some(KEY_ID), LockSlotKind::RecoveryKey, "recovery key")
    }

    fn report(mode: SecretsMode, slots: Vec<SlotView>) -> LockReport {
        LockReport {
            store: "~/.config/apprafter".into(),
            store_id: Some("3f9c0a1b7d2e4c56".into()),
            targets: vec!["prod".into()],
            mode,
            slots,
            window_minutes: 5,
            window: UnlockWindow::NoTerminal,
            limits: Vec::new(),
        }
    }

    /// B30, B61 (rule 1): each slot by `slot` and its short id, its label, then beneath it its
    /// refusal in words and every note; a row of `store.yaml`'s mirror has no id.
    #[test]
    fn each_slot_is_listed_by_its_short_id_with_its_costs() {
        let slots = vec![
            account(
                vec![SlotNote::AccountPasswordOffline, SlotNote::ManagesStore],
                None,
            ),
            SlotView {
                refused: Some(SlotRefusalView::KdfTooWeak),
                ..view(
                    Some("0011223344556677"),
                    LockSlotKind::Password,
                    "lock password",
                )
            },
            key(),
            view(None, LockSlotKind::RecoveryKey, "recovery key"),
        ];
        let under = format!("  {}", " ".repeat(15));
        assert_eq!(
            slot_rows(&slots, "  "),
            vec![
                "  slot 3a4b5c6d  account password of walker on box-a".to_string(),
                format!(
                    "{under}{}",
                    text::note_line(&SlotNote::AccountPasswordOffline)
                ),
                format!("{under}{}", text::note_line(&SlotNote::ManagesStore)),
                "  slot 00112233  lock password".to_string(),
                format!("{under}{}", refusal_line(&slots[1]).unwrap()),
                "  slot 7e8f9a0b  recovery key".to_string(),
                "  slot --------  recovery key".to_string(),
            ]
        );
        assert!(
            !refusal_line(&slots[1]).unwrap().contains("kdf_too_weak"),
            "the wire name stays on lock status's Slots line, which L3 reads"
        );
    }

    /// B70, B76: a slot that does not open here is said once — by its note when one says why,
    /// else by its refusal; a label's control characters are shown as `?`.
    #[test]
    fn a_slot_that_does_not_open_here_is_said_once() {
        let elsewhere = account(
            vec![
                SlotNote::AccountPasswordOffline,
                SlotNote::ManagesStore,
                SlotNote::OsPasswordOtherComputer,
            ],
            Some(SlotRefusalView::GestureNotHere),
        );
        assert_eq!(refusal_line(&elsewhere), None);
        let rows = slot_rows(&[elsewhere], "");
        assert_eq!(rows.len(), 4, "{rows:#?}");
        // WI-1032: the missing identity says its own reason once — not the other
        // computer's note, and not the refusal it explains.
        let idless = account(
            vec![
                SlotNote::AccountPasswordOffline,
                SlotNote::ManagesStore,
                SlotNote::NoMachineId,
            ],
            Some(SlotRefusalView::GestureNotHere),
        );
        assert_eq!(refusal_line(&idless), None);
        let rows = slot_rows(&[idless], "");
        assert_eq!(rows.len(), 4, "{rows:#?}");
        assert!(
            !rows.iter().any(|r| r.contains("made on another computer")),
            "{rows:#?}"
        );
        let not_this_os = account(Vec::new(), Some(SlotRefusalView::GestureNotHere));
        assert_eq!(
            refusal_line(&not_this_os),
            Some("does not open here: this OS has no slot of its kind")
        );
        let mut forged = key();
        forged.label = "recovery\u{1b}[2Jkey".into();
        assert_eq!(
            slot_rows(&[forged], ""),
            vec!["slot 7e8f9a0b  recovery?[2Jkey"]
        );
    }

    /// B30, B76: the list says the store's state first, without saying what wrote it or that
    /// it ended; a store only its recovery key opens here says so after its rows; a store in
    /// files has no slots.
    #[test]
    fn the_list_says_the_state_and_when_only_the_recovery_key_opens_here() {
        let open_here = list_text(
            &report(SecretsMode::Locked, vec![account(Vec::new(), None), key()]),
            None,
        );
        assert!(
            open_here.starts_with("Slots of the target store at ~/.config/apprafter:\n"),
            "{open_here}"
        );
        assert!(!open_here.contains(ONLY_KEY_LISTED), "{open_here}");
        let elsewhere = list_text(
            &report(
                SecretsMode::Locked,
                vec![
                    account(
                        vec![SlotNote::OsPasswordOtherComputer],
                        Some(SlotRefusalView::GestureNotHere),
                    ),
                    key(),
                ],
            ),
            None,
        );
        assert!(elsewhere.ends_with(ONLY_KEY_LISTED), "{elsewhere}");
        // WI-1032: the same when the computer has no machine id — its own reason on the
        // row, the only-the-recovery-key line after the rows.
        let idless = list_text(
            &report(
                SecretsMode::Locked,
                vec![
                    account(
                        vec![SlotNote::NoMachineId],
                        Some(SlotRefusalView::GestureNotHere),
                    ),
                    key(),
                ],
            ),
            None,
        );
        assert!(
            idless.contains("this computer has no machine id"),
            "{idless}"
        );
        assert!(!idless.contains("made on another computer"), "{idless}");
        assert!(idless.ends_with(ONLY_KEY_LISTED), "{idless}");
        let files = list_text(&report(SecretsMode::Files, Vec::new()), None);
        assert_eq!(
            files,
            "The target store at ~/.config/apprafter is not locked: its secrets are in files, \
             so it has no slots. `apprafter lock on` protects them.\n"
        );
        let locking = list_text(&report(SecretsMode::Locking, vec![key()]), None);
        assert!(
            locking.contains("a lock change is in progress or did not finish"),
            "{locking}"
        );
        assert!(
            !locking.contains("an earlier"),
            "an unsettled state is never attributed to an earlier run: {locking}"
        );
        let unlocking = list_text(&report(SecretsMode::Unlocking, vec![key()]), None);
        assert!(
            unlocking.contains("an unlock is in progress or did not finish"),
            "{unlocking}"
        );
    }

    /// A rotating store says what its lock observes (WI-1024) — a held writer retry words
    /// only, a confirmed-free store that the earlier change did not finish and what
    /// finishes it, a refused probe its own refusal and never either state — then its
    /// rows.
    #[test]
    fn a_rotating_store_names_its_state_then_its_rows() {
        use apprafter_core::lock::KeyChangeState;
        let interrupted = list_text(
            &report(
                SecretsMode::Rotating,
                vec![account(Vec::new(), None), key()],
            ),
            Some(&KeyChangeState::Interrupted),
        );
        assert!(
            interrupted.starts_with(
                "Slots of the target store at ~/.config/apprafter — an earlier key change \
                 (`apprafter lock rekey` or `apprafter lock recovery`) did not finish: run \
                 either again, or `apprafter lock off` to return the secrets to files:\n"
            ),
            "{interrupted}"
        );
        assert!(interrupted.contains("slot 3a4b5c6d  account password of walker on box-a\n"));
        assert!(interrupted.ends_with("slot 7e8f9a0b  recovery key\n"));
        let running = list_text(
            &report(
                SecretsMode::Rotating,
                vec![account(Vec::new(), None), key()],
            ),
            Some(&KeyChangeState::Running),
        );
        assert!(
            running.starts_with(
                "Slots of the target store at ~/.config/apprafter — a key change is running \
                 right now: check again once it ends:\n"
            ),
            "{running}"
        );
        assert!(
            !running.contains("did not finish") && !running.contains("lock off"),
            "a running change is never given repair advice: {running}"
        );
        let uncheckable = list_text(
            &report(
                SecretsMode::Rotating,
                vec![account(Vec::new(), None), key()],
            ),
            Some(&KeyChangeState::Uncheckable(
                cli_core::CliError::StoreNotPrivate {
                    path: "/s".into(),
                    problem: cli_core::error::StoreFolderProblem::WritableByOthers,
                },
            )),
        );
        assert!(
            uncheckable.starts_with(
                "Slots of the target store at ~/.config/apprafter — cannot tell whether a key \
                 change is running (other accounts can write to /s"
            ),
            "{uncheckable}"
        );
        assert!(
            !uncheckable.contains("did not finish") && !uncheckable.contains("running right now"),
            "an uncheckable store is never read as either state: {uncheckable}"
        );
        let unobserved = list_text(
            &report(
                SecretsMode::Rotating,
                vec![account(Vec::new(), None), key()],
            ),
            None,
        );
        assert!(
            unobserved.starts_with(
                "Slots of the target store at ~/.config/apprafter — cannot tell whether a key \
                 change is running:\n"
            ),
            "{unobserved}"
        );
    }

    const ACCOUNT: &str = "walker-account-password-1";
    const VERIFIED: &str = "check verified-if walker-account-password-1\n";

    fn checks(stand: &apprafter_os_slots::stand_in::ScriptedAccountPassword) -> usize {
        stand
            .calls()
            .iter()
            .filter(|c| matches!(c, Call::Check { .. }))
            .count()
    }

    /// B88 (Deviation 7): this computer is asked in B88's order after the plan's machine id —
    /// the check, the back-off's record and wait, the password's status — and the first that
    /// refuses ends it, asking nothing past it.
    #[test]
    fn account_facts_refuse_in_their_order() {
        let refusal = |script: &str| {
            let (slots, stand) = scripted(script);
            let reason = match account_facts(&slots) {
                Ok(()) => None,
                Err(CliError::AccountPasswordRefused { reason, .. }) => Some(reason),
                Err(other) => panic!("{other:?}"),
            };
            (reason, stand.calls())
        };
        let unavailable = |what| Some(AccountPasswordRefusal::Unavailable { what });
        let all = vec![Call::Backend, Call::Backoff, Call::Status];
        assert_eq!(refusal(""), (None, all.clone()));
        assert_eq!(
            refusal("backend no-libpam\n"),
            (
                unavailable(AccountCheckUnavailable::NoLibpam),
                vec![Call::Backend]
            )
        );
        assert_eq!(
            refusal("backoff no-record\n"),
            (
                unavailable(AccountCheckUnavailable::NoBackoffRecord),
                vec![Call::Backend, Call::Backoff]
            )
        );
        assert_eq!(
            refusal("backoff wait 600 recent-failure\n"),
            (
                Some(AccountPasswordRefusal::Backoff {
                    wait_secs: Some(600)
                }),
                vec![Call::Backend, Call::Backoff]
            )
        );
        assert_eq!(
            refusal("status empty\n"),
            (Some(AccountPasswordRefusal::NoPassword), all)
        );
        assert_eq!(
            refusal("backend no-new-privs\n"),
            (
                unavailable(AccountCheckUnavailable::NoNewPrivs),
                vec![Call::Backend]
            )
        );
    }

    /// B10, B11, B75 (Deviation 8): the check is said first; an empty entry is said and asked
    /// again before the system is asked anything; the system checks once; the glue builds the
    /// slot.
    #[test]
    fn an_empty_entry_is_asked_again_and_the_system_checks_once() {
        let (slots, stand) = scripted(VERIFIED);
        let script = Script::new(vec![Ok(""), Ok(ACCOUNT)]);
        let new = account_password_slot(&script, &slots, Path::new("/s")).unwrap();
        assert!(matches!(new, NewSlot::OsPassword { .. }), "{new:?}");
        let told = script.told();
        assert!(told.starts_with(ACCOUNT_CHECK_NOTE), "{told}");
        assert!(told.contains(EMPTY_ACCOUNT_PASSWORD), "{told}");
        assert_eq!(
            script.asked(),
            vec!["Account password of walker: ".to_string(); 2]
        );
        assert_eq!(checks(&stand), 1);
    }

    /// O2 (B75): a password no slot could hold is said and asked again, and costs no check.
    #[test]
    fn a_password_no_slot_holds_costs_no_check() {
        let (slots, stand) = scripted(VERIFIED);
        let long = "x".repeat(2000);
        let script = Script::new(vec![Ok(&long), Ok(ACCOUNT)]);
        account_password_slot(&script, &slots, Path::new("/s")).unwrap();
        assert_eq!(script.asked().len(), 2);
        assert_eq!(checks(&stand), 1);
    }

    /// B2 (Deviation 9): a short account password the system took is kept only on `y`; on
    /// anything else nothing is added, and the run is cancelled.
    #[test]
    fn a_short_account_password_is_kept_only_on_yes() {
        let (slots, _) = scripted("check verified-if short-pw\n");
        let script = Script::new(vec![Ok("short-pw"), Ok("n")]);
        let got = account_password_slot(&script, &slots, Path::new("/s"));
        assert!(matches!(got, Err(CliError::Cancelled)), "{got:?}");
        assert!(script.told().contains(NOT_ADDED), "{}", script.told());
        assert_eq!(script.asked().last().map(String::as_str), Some(ADD_ANYWAY));
        let (slots, _) = scripted("check verified-if short-pw\n");
        let script = Script::new(vec![Ok("short-pw"), Ok("y")]);
        assert!(account_password_slot(&script, &slots, Path::new("/s")).is_ok());
    }

    /// B11, B74: a check the system refused ends it with the system's reason; nothing is
    /// asked again.
    #[test]
    fn a_refused_check_ends_it_with_its_reason() {
        let (slots, stand) = scripted("check wrong\n");
        let script = Script::new(vec![Ok(ACCOUNT)]);
        let got = account_password_slot(&script, &slots, Path::new("/s"));
        assert!(
            matches!(
                got,
                Err(CliError::AccountPasswordRefused {
                    reason: AccountPasswordRefusal::Wrong,
                    ..
                })
            ),
            "{got:?}"
        );
        assert_eq!(script.asked().len(), 1);
        assert_eq!(checks(&stand), 1);
    }

    /// B16, B82 (G-OS5): without a backend only an account-password slot is refused, and
    /// under the fence's code; a lock password needs no backend.
    #[test]
    fn the_fence_refuses_only_the_account_password() {
        let absent = OsSlots::absent();
        let refused = fence_refusal(SlotAddKind::OsPassword, &absent).expect("refused");
        assert_eq!(
            miette::Diagnostic::code(&refused)
                .map(|c| c.to_string())
                .as_deref(),
            Some("apprafter::sandbox::os_auth")
        );
        assert!(fence_refusal(SlotAddKind::Password, &absent).is_none());
        let (ready, _) = scripted("");
        assert!(fence_refusal(SlotAddKind::OsPassword, &ready).is_none());
    }

    /// B20, B60, B77: what an add did — the slot added by its short id, the slot it replaced,
    /// the slot whose secret allowed it — and, after a replacement, that the previous account
    /// password still opens copies made before.
    #[test]
    fn an_add_names_what_it_added_replaced_and_was_allowed_by() {
        let slot = |id: &str, kind, label: &str| SlotRef {
            id: id.into(),
            kind,
            label: label.into(),
        };
        let account = "account password of walker on box-a";
        let done = SlotAdded {
            store: "/s".into(),
            store_id: "3f9c0a1b7d2e4c56".into(),
            added: slot("1111aaaa00000000", LockSlotKind::OsPassword, account),
            replaced: vec![slot("2222bbbb00000000", LockSlotKind::OsPassword, account)],
            opened_with: slot("2222bbbb00000000", LockSlotKind::OsPassword, account),
        };
        let text = added_text(&done, "~/.config/apprafter");
        assert!(
            text.starts_with(
                "Added to the target store at ~/.config/apprafter: account password of \
                 walker on box-a (slot 1111aaaa).\nIt replaces account password of walker on \
                 box-a (slot 2222bbbb).\nAllowed by your account password (slot 2222bbbb).\n"
            ),
            "{text}"
        );
        assert!(text.contains(REKEY_AFTER_CHANGE), "{text}");
        assert!(text.ends_with(WINDOWS_STAY), "{text}");
        let plain = SlotAdded {
            replaced: Vec::new(),
            opened_with: slot(
                "3333cccc00000000",
                LockSlotKind::RecoveryKey,
                "recovery key",
            ),
            ..done
        };
        let text = added_text(&plain, "~/.config/apprafter");
        assert!(
            text.contains("Allowed by the recovery key (slot 3333cccc).\n"),
            "{text}"
        );
        assert!(!text.contains(REKEY_AFTER_CHANGE), "{text}");
    }

    /// B61, Q1, B70 (rule 1; critic finding 7): an account-password add says each cost in
    /// full before any secret is asked, then the way to a separate lock password and that any
    /// one secret confirms it; a lock password's add has neither cost nor that way.
    #[test]
    fn the_add_plan_says_every_cost_in_full() {
        let notes = [SlotNote::AccountPasswordOffline, SlotNote::ManagesStore];
        let said = add_plan_words(&[], SlotAddKind::OsPassword, &notes, "~/s", "targets: prod");
        for note in &notes {
            let cost = text::plan_note_line(note, LockSlotKind::OsPassword);
            assert!(said.contains(cost), "{said}");
        }
        assert!(
            said.ends_with(&format!("{ADD_LOCK_PASSWORD_INSTEAD}{ANY_SECRET_CONFIRMS}")),
            "{said}"
        );
        let password = add_plan_words(&[], SlotAddKind::Password, &[], "~/s", "targets: prod");
        assert!(!password.contains(ADD_LOCK_PASSWORD_INSTEAD), "{password}");
        assert!(password.ends_with(ANY_SECRET_CONFIRMS), "{password}");
    }

    /// B21, B60: what a removal did — the slot removed, by its short id, what the store opens
    /// with now, the slot whose secret allowed it (here the removed one's own, O-b8) — and that
    /// its keys did not change.
    #[test]
    fn a_removal_names_what_remains_and_that_the_keys_stay() {
        let slot = |id: &str, kind, label: &str| SlotRef {
            id: id.into(),
            kind,
            label: label.into(),
        };
        let password = slot("1111aaaa00000000", LockSlotKind::Password, "lock password");
        let done = SlotRemoved {
            store: "/s".into(),
            store_id: "3f9c0a1b7d2e4c56".into(),
            removed: password.clone(),
            remains: vec![
                slot(
                    "2222bbbb00000000",
                    LockSlotKind::OsPassword,
                    "account password of walker on box-a",
                ),
                slot(
                    "3333cccc00000000",
                    LockSlotKind::RecoveryKey,
                    "recovery key",
                ),
            ],
            opened_with: password,
        };
        assert_eq!(
            removed_text(&done, "~/.config/apprafter"),
            format!(
                "Removed from the target store at ~/.config/apprafter: lock password (slot \
                     1111aaaa).\nIt opens with: account password of walker on box-a (slot \
                     2222bbbb), recovery key (slot 3333cccc).\nAllowed by the lock password (slot \
                     1111aaaa).\n{REMOVED_KEEPS}"
            )
        );
    }
}
