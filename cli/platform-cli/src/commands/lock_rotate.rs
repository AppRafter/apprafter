// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! `apprafter lock rekey` and `apprafter lock recovery` (ADR 0069 §7; D.4b-e2; overview
//! §5.3–§5.4; B60–B68, B78–B87, O2, O12, S21, T25): the two leaves over the core's key
//! change ([`apprafter_core::lock::plan_key_change`]). The core plans and executes; this
//! module shows the plan, holds the dialogue at the controlling terminal and prints the
//! result. The two verbs share one path with two arms: on a `locked` store the change
//! starts; on a store whose key change was interrupted — `secrets: rotating`, or a
//! `locked` vault that still retires a store key (§4.5) — the same verb finishes it as it
//! stands, never a second rotation (`plan_key_change` routes; a change another process is
//! running right now refuses before anything is asked, B84 c).
//!
//! Every secret is typed at the terminal itself ([`crate::prompt::Asker`]) — never on
//! stdout, stderr or argv — and always fresh: the opener is asked even where this terminal
//! holds an unlock window, because the core opens the vault in this process and never
//! borrows a holder's key (B19, B60). Then, driven by [`RotateMaterial::question`] and
//! [`RotateMaterial::answer`]: a new lock password asked twice (O2), a short one said and
//! kept (S21 — never refused); every way in to keep typed at its own question, Enter asking
//! again and only the word `drop` dropping it (B87), with the only-recovery-key warning said
//! before the last non-recovery way in's question (B68); a kept recovery key typed whole, or
//! Enter making a new one — shown solely at the controlling terminal with its slot's short
//! id and the valid-when-done notice, then typed back in full (B80, T25, O12). Wrong and
//! malformed answers are bounded to [`ATTEMPTS`] per question; a cancel or an exhausted
//! bound ends the run before the store lock: nothing has been written, and a recovery key
//! the run showed opens nothing (B80) — and the result never says Done. The promise is kept
//! only where it falls due: after the durable write, the result says `Done` on stdout — the
//! shown key named where this run showed one — and a real generation change says what
//! happens to the unlock windows of other terminals and how to unlock there again
//! (`apprafter lock on`), as a current holder's watcher normally behaves, never a
//! wall-clock promise. This terminal's unlock window is ended only on an
//! actual success (the vault changed; the holder follows it, B38) — never on a refusal or a
//! finish that wrote nothing.
//!
//! WI-1021's shared ask-until loop ([`crate::vault_access::ask_until`], over the original
//! [`crate::vault_access::Asking`] fields) is this module's one opener loop: the Start arm
//! attempts [`lock::begin_rotate`] with each typed secret — saying nothing after a wrong
//! one — and the Finish arm opens the vault on disk through
//! [`crate::vault_access::ask_and_open_saying`], which after a rejected secret says
//! [`super::lock::rotate_retry_line()`] — the integrated base's own retry line: an earlier
//! secret may still open the store's vault. Both loops landed with WI-1021; nothing here
//! edits `vault_access.rs` or keeps a retry loop of its own.

use std::path::Path;

use apprafter_core::lock::{
    self, text, Again, Answered, FinishRotatePayload, FinishWhat, HelloKeyGone, KeyChangeFinished,
    KeyChangePlan, KeysRotated, OpenedVault, PasswordAdvice, RotateAnswer, RotateKind,
    RotateMaterial, RotatePayload, RotateQuestion, RotateRow, SlotFate, SlotNote, SlotRef,
    WayFacts,
};
use apprafter_core::secrets::{LockSlotKind, SecretsMode};
use apprafter_core::vault::{KdfPolicy, SlotInput};
use apprafter_core::{CancellationToken, Context, CoreError, CoreResult, Plan, SecretString};
use cli_core::{AccountCheckUnavailable, AccountPasswordRefusal, CliError, LockPhase};

use crate::commands::target::completed;
use crate::context::into_cli_error;
use crate::prompt::words::SecretWords;
use crate::prompt::Asker;
use crate::render::core_error::report;
use crate::vault_access::{prompt_refusal, sentence, ATTEMPTS};

/// `apprafter lock rekey` and `apprafter lock recovery`, in one typed path (module docs).
pub(crate) fn rotate(asker: &dyn Asker, kind: RotateKind) -> miette::Result<()> {
    crate::vault_access::insecure_kdf_note();
    let ctx = crate::context::cli_context()?;
    let facts = crate::vault_access::slot_facts();
    // The same backend `facts` is (`vault_access::slot_facts` is this process's `OsSlots`,
    // made once): whether the fence refused it — known before anything is asked of this
    // computer.
    let backend_fenced = crate::os_slots::process().fenced();
    let (shown, targets) = super::lock::named(&ctx);
    let (shown, targets) = (one_line(&shown), one_line(&targets));
    let planned = match lock::plan_key_change(&ctx, kind, &*facts) {
        Err(e) if is_the_fenced_machine_id_plan_refusal(&e, backend_fenced) => {
            return Err(miette::Report::new(crate::sandbox::OsAuthFenced::new(
                match kind {
                    RotateKind::Rekey => "rekey",
                    RotateKind::Recovery => "recovery",
                },
            )));
        }
        planned => planned,
    };
    match planned.map_err(report)? {
        KeyChangePlan::Start(plan) => start(asker, &ctx, plan, &shown, &targets),
        KeyChangePlan::Finish(plan) => finish(asker, &ctx, plan, &shown, &targets),
    }
}

/// The Start arm (module docs): on a `locked` store, the change itself.
fn start(
    asker: &dyn Asker,
    ctx: &Context,
    plan: Plan<RotatePayload>,
    shown: &str,
    targets: &str,
) -> miette::Result<()> {
    let root = ctx.config_root().to_path_buf();
    let refused = prompt_refusal(&root);
    let plan_text = start_plan_text(&plan, shown, targets);
    if !asker.present() {
        // The plan names targets and paths only: printable where a person may read it.
        eprint!("{}", crate::prompt::printable(&plan_text));
        return Err(miette::Report::new(no_terminal(plan.payload.kind())));
    }
    asker
        .tell(&plan_text)
        .map_err(|e| miette::Report::new(refused(e)))?;
    let vault_shown = vault_shown(ctx);
    match ask_begin(asker, ctx, &plan, shown).map_err(miette::Report::new)? {
        Opener::Start(material) => {
            let material = ask_questions(asker, &root, &plan, shown, &vault_shown, *material)
                .map_err(miette::Report::new)?;
            eprintln!("Rotating...");
            let done = completed(
                lock::execute_rotate(
                    ctx,
                    plan,
                    material,
                    &super::lock::Progress,
                    &CancellationToken::new(),
                )
                .map_err(report)?,
            )?;
            // The vault changed: this terminal's holder holds the old vault's key, so the
            // window ends here, as `lock off`'s does (B38; rule 1: a holder that cannot be
            // ended is named, and never stops the change).
            if let Some(said) = super::lock::off_window_said(crate::holder_window::end_window(ctx))
            {
                eprintln!("{said}");
            }
            print!("{}", start_result(&done, shown));
            Ok(())
        }
        Opener::Retiring(finish) => {
            let (finish_plan, opened) = *finish;
            // §4.5 (F13): the store reads `locked` and its vault still retires a store key —
            // an unfinished change the keyless plan could not see. The plan on screen
            // described a start the vault on disk cannot take, so the finish plan is said
            // now, with the news that the opener already typed is the one it opens the
            // vault with — the same secret, asked nothing more — before the execution
            // begins.
            asker
                .tell(&finish_plan_text(&finish_plan, shown, targets))
                .map_err(|e| miette::Report::new(refused(e)))?;
            asker
                .tell(RETIRING_REUSED)
                .map_err(|e| miette::Report::new(refused(e)))?;
            run_finish(ctx, finish_plan, opened, shown)
        }
    }
}

/// What asking the fresh opener led to.
enum Opener {
    /// The change's material: its questions are still to be asked.
    Start(Box<RotateMaterial>),
    /// A nominally locked vault that still retires a store key (§4.5): the finish plan over
    /// it, and the vault on disk opened with the opener already typed.
    Retiring(Box<(Plan<FinishRotatePayload>, OpenedVault)>),
}

/// The fresh opener (B19, B60), asked at the controlling terminal through WI-1021's
/// ask-until loop with the store's own words ([`crate::vault_access::asking_parts`]): the
/// words' first line once, the question, a wrong secret told and asked again, the hint
/// after the last, bounded attempts — nothing said after a wrong one, as every prompt but
/// the interrupted rotation's `lock off`. [`lock::begin_rotate`] opens the vault in this
/// process with what was typed — never a holder's key, never the app's; where that vault
/// turns out to still retire a store key (§4.5), the same attempt plans the finish and
/// opens the vault on disk with the typed secret before it is dropped.
fn ask_begin(
    asker: &dyn Asker,
    ctx: &Context,
    plan: &Plan<RotatePayload>,
    shown: &str,
) -> Result<Opener, CliError> {
    let root = ctx.config_root().to_path_buf();
    let (words, machine, account) =
        crate::vault_access::asking_parts(&root, plan.payload.store_id(), KdfPolicy::active())?;
    let question = format!("{} of {shown}, to start: ", words.head());
    let asking = crate::vault_access::Asking {
        intro: "",
        question: &question,
        words: &words,
        machine: machine.clone(),
        account: account.as_deref(),
        policy: KdfPolicy::active(),
    };
    let mut attempt = |secret: SecretString| -> CoreResult<Opener> {
        // A transient protected copy rides into `begin_rotate`; the run's own value stays
        // here, is reused for the §4.5 opening, and is dropped with it — nothing typed is
        // logged or kept, and no second prompt is made.
        match lock::begin_rotate(ctx, plan, secret.clone()) {
            Ok(material) => Ok(Opener::Start(Box::new(material))),
            Err(CoreError::Cli(CliError::LockIncomplete {
                phase: LockPhase::Rotating,
                ..
            })) => {
                let finish_plan = lock::plan_finish_rotate(ctx)?;
                let opened = lock::open_at(
                    ctx.config_root(),
                    finish_plan.payload.store_id(),
                    SlotInput::from_input(secret, machine.clone()),
                    KdfPolicy::active(),
                )?;
                Ok(Opener::Retiring(Box::new((finish_plan, opened))))
            }
            Err(e) => Err(e),
        }
    };
    crate::vault_access::ask_until(asker, &root, &asking, "", &mut attempt)
}

/// The questions (rule 4: every one before the store lock), driven one answer at a time:
/// [`RotateMaterial::question`] says what to ask, [`RotateMaterial::answer`] checks the
/// answer against its slot at once. Wrong and malformed answers are told and bounded to
/// [`ATTEMPTS`] per question; Ctrl-C ends the run — nothing has been written. [`Survivors`]
/// tracks the typed ways in by slot id as the answers settle them, for the new recovery
/// key's words (B68): it may say nothing else opens the store only when none survives — a
/// kept way in counts even after another was dropped, and the opener's slot counts from
/// the plan, proved without a question.
fn ask_questions(
    asker: &dyn Asker,
    root: &Path,
    plan: &Plan<RotatePayload>,
    shown: &str,
    vault_shown: &str,
    mut material: RotateMaterial,
) -> Result<RotateMaterial, CliError> {
    let mut survivors = Survivors::of(plan.payload.rows());
    while let Some(question) = material.question() {
        match question {
            RotateQuestion::NewLockPassword => {
                answer_password(asker, root, shown, &mut material)?;
                survivors.password_set();
            }
            RotateQuestion::Keep {
                slot,
                only_recovery_after_drop,
            } => {
                if answer_keep(
                    asker,
                    root,
                    shown,
                    &slot,
                    only_recovery_after_drop,
                    &mut material,
                )? == Kept::Kept
                {
                    survivors.kept(&slot.id, slot.kind);
                } else {
                    survivors.dropped(&slot.id);
                }
            }
            RotateQuestion::KeepRecoveryKey { slot } => {
                answer_keep_key(asker, root, shown, &slot, &mut material)?;
            }
            RotateQuestion::NewRecoveryKey {
                shown: key,
                slot_id,
            } => {
                answer_new_key(
                    asker,
                    root,
                    shown,
                    vault_shown,
                    &key,
                    &slot_id,
                    survivors.everyday(),
                    &mut material,
                )?;
            }
        }
    }
    Ok(material)
}

/// The typed ways in that survive the change, as the answers settle them, keyed by the
/// vault slot id each row names — including the opener's slot, which its own proof keeps
/// without a question ever being asked (B68). The new recovery key's words read this: they
/// may say nothing else opens the store only when no typed way survives.
#[derive(Debug, Default)]
struct Survivors {
    /// Typed slots the plan says survive: kept-if-given (pending until its question or the
    /// opener's proof) and replaced (a new secret keeps the slot under its own id).
    slots: Vec<(String, LockSlotKind)>,
    /// The change sets a new lock password (O2 answered): the store keeps a lock password
    /// whatever the questions did.
    new_password: bool,
}

impl Survivors {
    /// From the plan's rows: every typed slot kept or replaced. The opener's slot is here
    /// from the start — [`lock::begin_rotate`] proves it without asking (B68).
    fn of(rows: &[RotateRow]) -> Survivors {
        Survivors {
            slots: rows
                .iter()
                .filter(|row| {
                    matches!(
                        row.slot.kind,
                        LockSlotKind::Password | LockSlotKind::OsPassword
                    ) && matches!(row.fate, SlotFate::KeptIfGiven | SlotFate::Replaced)
                })
                .map(|row| (row.slot.id.clone(), row.slot.kind))
                .collect(),
            new_password: false,
        }
    }

    /// Its question kept it: counted, whether or not the plan named it.
    fn kept(&mut self, id: &str, kind: LockSlotKind) {
        if !self.slots.iter().any(|(known, _)| known == id) {
            self.slots.push((id.to_string(), kind));
        }
    }

    /// The word [`lock::DROP`] dropped it: out, by its own id.
    fn dropped(&mut self, id: &str) {
        self.slots.retain(|(known, _)| known != id);
    }

    /// The new lock password was taken (O2, S21 — said and kept).
    fn password_set(&mut self) {
        self.new_password = true;
    }

    /// The store's everyday typed way in as the answers leave it: a lock password first,
    /// this computer's account password second. `None`: nothing typed survives, and the
    /// recovery key alone opens the store (B68).
    fn everyday(&self) -> Option<LockSlotKind> {
        let has = |kind| self.slots.iter().any(|(_, known)| *known == kind);
        if has(LockSlotKind::Password) || self.new_password {
            Some(LockSlotKind::Password)
        } else if has(LockSlotKind::OsPassword) {
            Some(LockSlotKind::OsPassword)
        } else {
            None
        }
    }
}

/// How a keep question ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kept {
    /// Its secret opened its slot: kept (the core proved it).
    Kept,
    /// The word `drop`: dropped.
    Dropped,
}

/// The new lock password (O2), asked twice here: differing answers start again. The core
/// refuses an empty, too long or recovery-key-shaped one (asked again) and says a short one
/// (S21 — kept, never refused). Bounded to [`ATTEMPTS`] answers; the last ends the run with
/// nothing written.
fn answer_password(
    asker: &dyn Asker,
    root: &Path,
    shown: &str,
    material: &mut RotateMaterial,
) -> Result<(), CliError> {
    let refused = prompt_refusal(root);
    for _ in 0..ATTEMPTS {
        let first = asker
            .ask(&super::lock::new_password_prompt(shown))
            .map_err(&refused)?;
        let again = asker.ask(super::lock::REPEAT).map_err(&refused)?;
        if again.expose() != first.expose() {
            asker.tell(super::lock::DIFFER).map_err(&refused)?;
            continue;
        }
        match material.answer(RotateAnswer::Typed(first)) {
            Ok(Answered::Taken) => return Ok(()),
            Ok(Answered::TakenShort(PasswordAdvice::Short { chars, recommended })) => {
                asker
                    .tell(&super::lock::short_password_line(chars, recommended))
                    .map_err(&refused)?;
                return Ok(());
            }
            Ok(Answered::Again(why)) => asker.tell(&again_line(&why, None)).map_err(&refused)?,
            Err(e) => return Err(into_cli_error(e)),
        }
    }
    Err(exhausted("a new lock password that passes was not given"))
}

/// A typed way in to keep (B87), at its own question: typed, it is kept — checked against
/// its slot at once; the word [`lock::DROP`] drops it; Enter asks again. Where dropping it
/// would leave only the recovery key, that is said before the question (B68).
fn answer_keep(
    asker: &dyn Asker,
    root: &Path,
    shown: &str,
    slot: &SlotRef,
    only_recovery_after_drop: bool,
    material: &mut RotateMaterial,
) -> Result<Kept, CliError> {
    let refused = prompt_refusal(root);
    if only_recovery_after_drop {
        asker
            .tell(&format!("{}\n", text::ONLY_RECOVERY_AFTER_DROP))
            .map_err(&refused)?;
    }
    asker
        .tell(&format!("{}\n", text::KEEP_OR_DROP))
        .map_err(&refused)?;
    let question = format!("{} of {shown}: ", slot_named(slot));
    for _ in 0..ATTEMPTS {
        let answer = asker.ask(&question).map_err(&refused)?;
        // The word that drops a typed way in (B87), as the core takes it: read here only to
        // say the outcome's everyday slot honestly — the core decides kept or dropped.
        let dropped = answer.expose() == lock::DROP;
        match material.answer(RotateAnswer::Typed(answer)) {
            Ok(Answered::Taken) => return Ok(if dropped { Kept::Dropped } else { Kept::Kept }),
            Ok(Answered::Again(why)) => asker
                .tell(&again_line(&why, Some(slot)))
                .map_err(&refused)?,
            Ok(other) => return Err(misuse(&slot_named(slot), &other)),
            Err(e) => return Err(into_cli_error(e)),
        }
    }
    Err(exhausted(&format!(
        "the secret of {} was not given",
        slot_named(slot)
    )))
}

/// `lock rekey`'s recovery key (B68): typed, it is kept; Enter makes a new one, shown next.
fn answer_keep_key(
    asker: &dyn Asker,
    root: &Path,
    shown: &str,
    slot: &SlotRef,
    material: &mut RotateMaterial,
) -> Result<(), CliError> {
    let refused = prompt_refusal(root);
    let question = format!(
        "The recovery key of {shown} (slot {}): type it to keep it, or press Enter to have a \
         new one made: ",
        text::short_id(&slot.id)
    );
    for _ in 0..ATTEMPTS {
        let answer = asker.ask(&question).map_err(&refused)?;
        match material.answer(RotateAnswer::Typed(answer)) {
            Ok(Answered::Taken) => return Ok(()),
            Ok(Answered::Again(why)) => asker
                .tell(&again_line(&why, Some(slot)))
                .map_err(&refused)?,
            Ok(other) => return Err(misuse("the recovery key", &other)),
            Err(e) => return Err(into_cli_error(e)),
        }
    }
    Err(exhausted("the recovery key was not given"))
}

/// A new recovery key (B80): the notice that it opens the store only when AppRafter says
/// Done, then the key — shown only now, at the controlling terminal, with its slot's short
/// id — typed back whole until it matches (T25, O12).
#[allow(clippy::too_many_arguments)]
fn answer_new_key(
    asker: &dyn Asker,
    root: &Path,
    shown: &str,
    vault_shown: &str,
    key: &SecretString,
    slot_id: &str,
    everyday: Option<LockSlotKind>,
    material: &mut RotateMaterial,
) -> Result<(), CliError> {
    let refused = prompt_refusal(root);
    asker
        .tell(&super::lock::key_text(
            text::NEW_KEY_VALID_WHEN_DONE,
            shown,
            vault_shown,
            key,
            everyday,
            text::short_id(slot_id),
        ))
        .map_err(&refused)?;
    for _ in 0..ATTEMPTS {
        let typed = asker.ask(super::lock::CONFIRM).map_err(&refused)?;
        match material.answer(RotateAnswer::Typed(typed)) {
            Ok(Answered::Taken) => return Ok(()),
            Ok(Answered::Again(why)) => asker.tell(&again_line(&why, None)).map_err(&refused)?,
            Ok(other) => return Err(misuse("the new recovery key", &other)),
            Err(e) => return Err(into_cli_error(e)),
        }
    }
    Err(exhausted("the new recovery key was not typed back"))
}

/// Why a question is asked again, in words — the same words `lock on`'s dialogue says where
/// it says the same thing (B87; O2; T25).
fn again_line(why: &Again, slot: Option<&SlotRef>) -> String {
    match why {
        Again::Empty => match slot {
            Some(slot) => format!(
                "Enter does not keep {} or drop it: type its secret, or type `drop`.\n",
                slot_named(slot)
            ),
            None => "Enter does not settle it: type it.\n".to_string(),
        },
        Again::Wrong => match slot.map(|s| s.kind) {
            Some(LockSlotKind::Password) => super::lock::NOT_THE_PASSWORD.to_string(),
            Some(LockSlotKind::OsPassword) => super::lock::NOT_THE_ACCOUNT_PASSWORD.to_string(),
            _ => super::lock::NOT_THE_KEY.to_string(),
        },
        Again::TypeDrop => format!(
            "Typing `drop` drops {}; anything else keeps it.\n",
            slot.map(slot_named)
                .unwrap_or_else(|| "the way in".to_string())
        ),
        Again::PasswordRefused(problem) => super::lock::password_problem_line(problem).to_string(),
        Again::NotARecoveryKey(problem) => format!("{}.\n", sentence(&problem.message())),
        Again::NotTheKeyShown(problem) => format!(
            "{}. Type it again, or press Ctrl-C to stop (nothing has been changed).\n",
            sentence(&problem.message())
        ),
    }
}

/// The bound reached on one question: refused before the store lock — nothing has been
/// written, and the change simply has not started.
fn exhausted(what: &str) -> CliError {
    CliError::UsageRefused {
        message: format!("{what} in {ATTEMPTS} attempts"),
        help: "Nothing has been changed: a key change writes only once every question is \
               answered. Run the command again to start it over."
            .to_string(),
    }
}

/// The core answered a question nothing in its contract says it answers: refused, nothing
/// written (the core's own guard, in the CLI's words).
fn misuse(what: &str, answered: &Answered) -> CliError {
    CliError::Other(format!(
        "{what} was answered {answered:?}, which asks nothing; nothing was written"
    ))
}

/// One slot of a question or an outcome, as a line names it: its label and its short id.
fn slot_named(slot: &SlotRef) -> String {
    format!(
        "{} (slot {})",
        one_line(&slot.label),
        one_line(text::short_id(&slot.id))
    )
}

/// The Finish arm (module docs): on an interrupted change, its completion. The plan already
/// refused a change another process is running (B84 c); the plan is shown, one fresh secret
/// opens the vault on disk — through [`crate::vault_access::ask_and_open_saying`], which
/// after a rejected opener says [`super::lock::rotate_retry_line()`], the integrated base's
/// own previous-secret line — and the core completes the change with the generation on
/// disk.
fn finish(
    asker: &dyn Asker,
    ctx: &Context,
    plan: Plan<FinishRotatePayload>,
    shown: &str,
    targets: &str,
) -> miette::Result<()> {
    let root = ctx.config_root().to_path_buf();
    let plan_text = finish_plan_text(&plan, shown, targets);
    if !asker.present() {
        eprint!("{}", crate::prompt::printable(&plan_text));
        return Err(miette::Report::new(no_terminal_finish()));
    }
    let refused = prompt_refusal(&root);
    asker
        .tell(&plan_text)
        .map_err(|e| miette::Report::new(refused(e)))?;
    let opened = crate::vault_access::ask_and_open_saying(
        asker,
        &root,
        plan.payload.store_id(),
        "",
        &|words: &SecretWords| format!("{} of {shown}, to finish: ", words.head()),
        super::lock::rotate_retry_line(),
        KdfPolicy::active(),
    )
    .map_err(miette::Report::new)?;
    run_finish(ctx, plan, opened, shown)
}

/// The finish itself: the core's authenticated finish with the vault on disk — the
/// generation the plan read, decided again under the store's write lock. Close this
/// terminal's window when this run completed the change or restored the previous state.
fn run_finish(
    ctx: &Context,
    plan: Plan<FinishRotatePayload>,
    opened: OpenedVault,
    shown: &str,
) -> miette::Result<()> {
    eprintln!("Finishing...");
    let done = completed(
        lock::execute_finish_rotate(
            ctx,
            plan,
            opened,
            &super::lock::Progress,
            &CancellationToken::new(),
        )
        .map_err(report)?,
    )?;
    if matches!(done.what, FinishWhat::Finished | FinishWhat::NotWritten) {
        if let Some(said) = super::lock::off_window_said(crate::holder_window::end_window(ctx)) {
            eprintln!("{said}");
        }
    }
    print!("{}", finish_result(&done, shown));
    Ok(())
}

/// The vault file's path, as the person reads it.
fn vault_shown(ctx: &Context) -> String {
    one_line(&cli_core::paths::abbreviate_home(
        &ctx.config_root().join(apprafter_core::vault::VAULT_FILE),
        ctx.home_dir(),
    ))
}

/// The Start plan's total, bounded password-derivation count for a run whose every answer
/// is right — wrong answers can only add: the typed slots the opener is tried against, then
/// three derivations for every way in kept by typing (its check, the slot re-made under the
/// new store key, the vault read back with it), and two for a new lock password (made, then
/// the vault read back with it). A recovery key is no derivation; a store with no typed way
/// in and no new password needs none.
fn derivation_bound_line(rows: &[RotateRow], sets_password: bool) -> String {
    let opener = rows.iter().filter(|row| eligible(row)).count();
    let kept = rows
        .iter()
        .filter(|row| {
            row.fate == SlotFate::KeptIfGiven
                && matches!(
                    row.slot.kind,
                    LockSlotKind::Password | LockSlotKind::OsPassword
                )
        })
        .count();
    let total = opener + 3 * kept + usize::from(sets_password) * 2;
    if total == 0 {
        return "  note    this store opens with its recovery key alone: no password-based \
                key derivations are needed.\n"
            .to_string();
    }
    {
        let times = if total == 1 {
            "once".to_string()
        } else {
            format!("{total} times")
        };
        let mut parts = vec![format!("{opener} to open the store")];
        if kept > 0 {
            parts.push(format!(
                "3 for each of the {kept} way{} in kept by typing",
                if kept == 1 { "" } else { "s" }
            ));
        }
        if sets_password {
            parts.push("2 for the new lock password".to_string());
        }
        format!(
            "  note    with every answer right, password-based key derivation runs at most \
             {times} starting this change — {}. Wrong answers can add more work.\n",
            parts.join(", ")
        )
    }
}

/// Whether the opener's typed text is tried against a row's slot: a lock password always;
/// an account password only where the slot was made on this computer and is one this build
/// opens — a slot made on another computer, or an opaque newer one, is never tried and so
/// costs no derivation.
fn eligible(row: &RotateRow) -> bool {
    match row.slot.kind {
        LockSlotKind::Password => !matches!(row.fate, SlotFate::Dropped { .. }),
        LockSlotKind::OsPassword => row.fate == SlotFate::KeptIfGiven,
        _ => false,
    }
}

/// The Start plan (B65, B68): the change, every slot's fate in words — with the
/// confirmation cost of every way in kept by typing and the total bounded derivations of a
/// fully correct run — what the store key's re-encryption covers, what a kept
/// account-password slot costs and manages (B61, B54), and what the change leaves exposed.
/// A test build said so on stderr already (`insecure_kdf_note`).
fn start_plan_text(plan: &Plan<RotatePayload>, shown: &str, targets: &str) -> String {
    let lead = match plan.payload.kind() {
        RotateKind::Rekey => "Replace the keys of",
        RotateKind::Recovery => "Make a new recovery key for",
    };
    let mut out = format!("{lead} the target store at {shown} ({targets}):\n");
    for change in &plan.changes {
        out.push_str(&change_line(change));
    }
    out.push_str(&cost_notes(plan.payload.rows()));
    out.push_str(&derivation_bound_line(
        plan.payload.rows(),
        plan.payload.new_lock_password(),
    ));
    out.push_str(&format!("{}\n", text::KEY_CHANGE_LEAVES));
    if plan.payload.kind() == RotateKind::Rekey && !plan.payload.new_lock_password() {
        out.push_str("This store has no lock password; the change will not add one.\n");
    }
    out.push_str("Confirm with a secret that opens this store on this computer.\n");
    out
}

/// The confirmation cost of a way in kept by typing (F3's one more derivation), under its
/// plan row: the vault checks the secret against its slot once more before the change
/// keeps it. An account-password slot adds what it manages and what it costs offline
/// (B61, B54).
fn cost_notes(rows: &[RotateRow]) -> String {
    let mut out = String::new();
    for row in rows {
        if row.fate != SlotFate::KeptIfGiven {
            continue;
        }
        match row.slot.kind {
            LockSlotKind::Password | LockSlotKind::OsPassword => {
                out.push_str(KEPT_CHECK_COST_LINE);
            }
            _ => continue,
        }
        if row.slot.kind == LockSlotKind::OsPassword {
            out.push_str(text::plan_note_line(
                &SlotNote::ManagesStore,
                LockSlotKind::OsPassword,
            ));
            out.push('\n');
            out.push_str(text::plan_note_line(
                &SlotNote::AccountPasswordOffline,
                LockSlotKind::OsPassword,
            ));
            out.push('\n');
        }
    }
    out
}

/// What keeping a typed way in by typing it costs, bounded and truthful: the check that
/// keeps it is one more derivation of that slot's key.
const KEPT_CHECK_COST_LINE: &str = "  note    kept by typing it here: the vault checks the \
     secret against its slot once more — one more derivation of that slot's key\n";

/// The finish's own cost, where its plan rows say what is re-made: nothing is minted, and
/// the caches re-seal without a secret of their own; the opener's cost depends on what it
/// is — a recovery key is no derivation, typed text is tried against the lock password and
/// the local account password, two derivations at most.
const FINISH_COST_LINE: &str = "  note    no key is minted, and the caches re-seal without \
     a secret of their own; the opener you give opens the vault on disk — a recovery key \
     without a derivation, typed text with up to two (the lock password and the local \
     account password it is tried against)\n";

/// Said where the nominally locked vault turned out to still retire a store key (§4.5):
/// the opener already typed opened the vault on disk — the finish reuses it, and no
/// question is asked again.
const RETIRING_REUSED: &str = "The secret you typed opened the store's vault, which an \
     interrupted key change left unfinished: it finishes with the same secret, and you are \
     not asked again.\n";

/// B80's promise kept, where it falls due: a result line on stdout said only after the
/// change is durably written — never on a cancel, a back-out or a no-op. Where this run
/// showed the new recovery key, the cue names that key; otherwise the change itself.
const DONE_SHOWN_KEY_LINE: &str = "Done: the new recovery key now opens this store.\n";

const DONE_LINE: &str = "Done: the store key has been replaced.\n";

/// The same for a finish that completed the interrupted change: the earlier run's work is
/// this store's now, and the promise that run made at its terminal falls due here.
const DONE_FINISH_LINE: &str = "Done: the interrupted key change is complete.\n";

/// After a real generation change (B38): what happens to the unlock windows of other
/// terminals, and the way back in. What a current holder's watcher normally does — it
/// re-checks the store every few seconds (`holder::watch`'s `STORE_LOOK`) and ends on a
/// changed vault — said as the normal course, never a wall-clock promise: an unsure read
/// retries first, and a window held by an older AppRafter without the watcher does not end
/// by itself.
const OTHER_WINDOWS_LINE: &str = "In other terminals, this store's unlock windows normally \
     close within a few seconds. An older version may keep its window until the next use \
     or timeout. To reopen a window, run `apprafter unlock` in that terminal.\n";

/// The back-out's truth about a key an interrupted run may have shown (B80): it was never
/// written, so it opens nothing. Hedged — this run cannot know whether the interrupted run
/// got as far as showing one — and said of no other terminal's windows.
const NOT_WRITTEN_KEY_LINE: &str = "If the interrupted change showed a new recovery key, \
     that key cannot open this store.\n";

/// The Finish plan: what is finished — the change as it stands, or its lock state put back
/// where its proposed keys were never written — its own cost (one derivation for the
/// opener, nothing minted), and what the change leaves exposed (B65).
fn finish_plan_text(plan: &Plan<FinishRotatePayload>, shown: &str, targets: &str) -> String {
    let lead = match plan.payload.from() {
        SecretsMode::Rotating if plan.payload.proposed() == plan.payload.on_disk() => {
            "Finish the interrupted key change of"
        }
        SecretsMode::Rotating => "Put back the lock state of",
        _ => "Finish the interrupted key change of",
    };
    let mut out = format!("{lead} the target store at {shown} ({targets}):\n");
    for change in &plan.changes {
        out.push_str(&change_line(change));
    }
    out.push_str(FINISH_COST_LINE);
    out.push_str(&format!("{}\n", text::KEY_CHANGE_LEAVES));
    out
}

/// What a key change did (B65, B51): every slot's fate as it ended, what the caches and
/// folders did, this computer's Windows Hello hand-over — then B80's promise kept, the
/// `Done` cue for the key where this run showed one and for the change otherwise, with the
/// other terminals' windows and the way back in — then what the change leaves exposed, and
/// the previous recovery key's keep-until line last.
fn start_result(done: &KeysRotated, shown: &str) -> String {
    let everyday = everyday_of_outcome(done);
    let shown_key = done
        .added
        .iter()
        .any(|slot| slot.kind == LockSlotKind::RecoveryKey);
    let mut out = format!(
        "{}: the secrets of {shown} are in its vault, opened by {}.\nA command that needs \
         them asks for {} in its terminal; a command with no terminal is refused.\n",
        match done.kind {
            RotateKind::Rekey => "Rekeyed",
            RotateKind::Recovery => "Recovered",
        },
        super::lock::opened_by_words(everyday),
        super::lock::secret_words(everyday),
    );
    out.push_str(&format!(
        "  ✓ opened with {} — its fresh secret started this change\n",
        slot_named(&done.opened_with)
    ));
    for slot in &done.kept {
        out.push_str(&format!("  ✓ {} kept\n", slot_named(slot)));
    }
    for slot in &done.replaced {
        out.push_str(&format!("  ✓ {} replaced\n", slot_named(slot)));
    }
    for slot in &done.added {
        out.push_str(&format!("  ✓ {} added\n", slot_named(slot)));
    }
    for d in &done.dropped {
        out.push_str(&format!(
            "  dropped {}: {}\n",
            slot_named(&d.slot),
            text::drop_line(d.why)
        ));
    }
    out.push_str(&format!(
        "  ✓ {} cached secret(s) re-encrypted\n",
        done.caches_resealed
    ));
    out.push_str(&leftover_lines(
        &done.caches_left,
        &done.set_aside,
        &done.orphans,
        &done.hello_keys,
    ));
    if shown_key {
        // B80's promise falls due to the key this run showed and had typed back.
        out.push_str(DONE_SHOWN_KEY_LINE);
    } else {
        out.push_str(DONE_LINE);
    }
    out.push_str(OTHER_WINDOWS_LINE);
    out.push_str(&format!("{}\n", text::KEY_CHANGE_LEAVES));
    if shown_key {
        out.push_str(&format!("{}\n", text::KEEP_PREVIOUS_RECOVERY_KEY));
    }
    out
}

/// What a finish did, named honestly (§5.4): finished, or its proposed keys never written,
/// or nothing this run's to write — each in its own words. A finished change says what its
/// steps did, then B80's promise kept for the resumed change with the other terminals'
/// windows and the way back in, then what the change leaves exposed (B65) and that this
/// run generated no keys. The back-out alone adds the shown-but-never-written key's truth
/// (B80); the two no-ops say neither Done nor anything of a rotation.
fn finish_result(done: &KeyChangeFinished, shown: &str) -> String {
    let mut out = match done.what {
        FinishWhat::Finished => format!(
            "Finished: the interrupted key change of {shown} is complete, and the store is \
             locked as the change left it.\n"
        ),
        FinishWhat::NotWritten => format!(
            "Restored: the proposed keys were never written. The store at {shown} is \
             locked again with its previous vault.\n"
        ),
        FinishWhat::AlreadyFinished => format!(
            "Nothing to do: another run finished this key change of {shown} already; this \
             run wrote nothing.\n"
        ),
        FinishWhat::AlreadyBackedOut => format!(
            "Nothing to do: another run backed this key change of {shown} out already; \
             this run wrote nothing, and the store's own vault is on disk.\n"
        ),
    };
    if done.what == FinishWhat::Finished {
        out.push_str(&format!(
            "  ✓ opened with {}\n",
            slot_named(&done.opened_with)
        ));
        out.push_str(&format!(
            "  ✓ {} cached secret(s) re-encrypted\n",
            done.caches_resealed
        ));
        out.push_str(&leftover_lines(
            &done.caches_left,
            &done.set_aside,
            &done.orphans,
            &done.hello_keys,
        ));
        out.push_str(DONE_FINISH_LINE);
        out.push_str(OTHER_WINDOWS_LINE);
        out.push_str(&format!("{}\n", text::KEY_CHANGE_LEAVES));
        out.push_str("This run completed the earlier change; it did not generate new keys.\n");
    } else if done.what == FinishWhat::NotWritten {
        // B80: the key an interrupted run may have shown opens nothing — and no word here
        // implies a rotation or an ended window.
        out.push_str(NOT_WRITTEN_KEY_LINE);
    }
    out
}

/// The lines a key change's outcome says of what it did not move (B79, B85, B25): caches
/// left as they were, state files preserved aside, folders no target uses, Windows Hello
/// keys handed over — or kept, said with why.
fn leftover_lines(
    caches_left: &[apprafter_core::lock::DroppedCache],
    set_aside: &[String],
    orphans: &[String],
    hello_keys: &[HelloKeyGone],
) -> String {
    let mut out = String::new();
    for d in caches_left {
        out.push_str(&format!(
            "  left the cached {} of `{}`: {}\n",
            super::lock::noun(&d.secret),
            one_line(&d.target),
            one_line(&d.why)
        ));
    }
    for line in set_aside {
        out.push_str(&format!("  preserved, not recovered: {}\n", one_line(line)));
    }
    for line in orphans {
        out.push_str(&format!("  orphan folder: {}\n", one_line(line)));
    }
    for k in hello_keys {
        out.push_str(&hello_line(k));
    }
    out
}

/// A notice is one row: printable, and an embedded newline cannot rewrite it (critic
/// finding 14).
fn one_line(line: &str) -> String {
    crate::prompt::printable(line).replace('\n', "?")
}

fn change_line(change: &apprafter_core::PlannedChange) -> String {
    let line = super::lock::plan_line(change);
    format!("{}\n", one_line(line.trim_end_matches('\n')))
}

/// One Windows Hello hand-over in words (B25): deleted, gone, staying where it was made, or
/// kept — with why, never a reason the change failed.
fn hello_line(k: &HelloKeyGone) -> String {
    let whose = format!(
        "the Windows Hello key of {}",
        slot_named(&SlotRef {
            id: k.slot.clone(),
            kind: LockSlotKind::WindowsHello,
            label: k.label.clone(),
        })
    );
    match &k.deleted {
        apprafter_core::lock::HelloKeyDeleted::Deleted => {
            format!("  ✓ {whose} is deleted from this computer\n")
        }
        apprafter_core::lock::HelloKeyDeleted::NotHere => {
            format!("  {whose} was gone from this computer already\n")
        }
        apprafter_core::lock::HelloKeyDeleted::OtherComputer => {
            format!("  {whose} stays on the computer that made the slot; it is not on this one\n")
        }
        apprafter_core::lock::HelloKeyDeleted::Kept { why } => format!(
            "  not deleted: {whose} stays on this computer and still signs for copies of \
             the vault made while its slot existed — {}\n",
            one_line(why)
        ),
    }
}

/// The store's everyday way in as a finished change leaves it (B68): a typed slot kept,
/// replaced or added — a lock password first, this computer's account password second; the
/// recovery key where nothing typed remains.
fn everyday_of_outcome(done: &KeysRotated) -> LockSlotKind {
    let has = |kind| {
        done.kept
            .iter()
            .chain(&done.replaced)
            .chain(&done.added)
            .any(|slot| slot.kind == kind)
    };
    if has(LockSlotKind::Password) {
        LockSlotKind::Password
    } else if has(LockSlotKind::OsPassword) {
        LockSlotKind::OsPassword
    } else if has(LockSlotKind::WindowsHello) {
        LockSlotKind::WindowsHello
    } else {
        LockSlotKind::RecoveryKey
    }
}

/// With no terminal the verb is refused before anything is asked (C38's class): short
/// truthful words (WI-1026's correction) — no enumeration of the questions a store may or
/// may not bring. The plan has run already — a store in files, an unsupported shape or a
/// change running right now refuses before this.
fn no_terminal(kind: RotateKind) -> CliError {
    let (verb, asks) = match kind {
        RotateKind::Rekey => (
            "rekey",
            "needs a terminal to confirm a fresh store secret and may show a new recovery \
             key",
        ),
        RotateKind::Recovery => (
            "recovery",
            "asks for a fresh secret of the store and shows a new recovery key",
        ),
    };
    CliError::UsageRefused {
        message: format!("`apprafter lock {verb}` {asks}: run it in a terminal"),
        help: "It cannot be scripted: whoever owns the secrets types them at the terminal."
            .to_string(),
    }
}

/// Whether `e` is exactly the plan's account refusal a fenced backend's unknown machine id
/// causes (WI-1026): the core refuses to plan a key change over a store with an
/// account-password way in when it did not read this computer's machine id (F12 — never a
/// guess that drops the way in), and under the fence that id is unknown because the backend
/// is deliberately absent (B16, B82), not because this computer has none. Only that typed
/// error, and only when the backend really is fenced: an ordinary missing id is no error
/// (the plan names the slot's drop), a change running right now and every other refusal
/// keep their own words. The refusal becomes the fence's own `os_auth` diagnostic
/// ([`crate::sandbox::OsAuthFenced`]) — the precise typed match is the whole mapping.
fn is_the_fenced_machine_id_plan_refusal(e: &CoreError, backend_fenced: bool) -> bool {
    backend_fenced
        && matches!(
            e,
            CoreError::Cli(CliError::AccountPasswordRefused {
                reason: AccountPasswordRefusal::Unavailable {
                    what: AccountCheckUnavailable::NoMachineId,
                },
                ..
            })
        )
}

/// The same for a finish, which asks only the store's fresh secret.
fn no_terminal_finish() -> CliError {
    CliError::UsageRefused {
        message: "`apprafter lock rekey` and `apprafter lock recovery` ask for a fresh \
                  secret of the store to finish its interrupted key change: run either in \
                  a terminal"
            .to_string(),
        help: "It cannot be scripted: whoever owns the secrets types them at the terminal."
            .to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use apprafter_core::lock::DropWhy;

    /// A plan row the survivor and cost tests shape: slot `id` of `kind`, `fate`.
    fn row(id: &str, kind: LockSlotKind, fate: SlotFate) -> RotateRow {
        RotateRow {
            slot: SlotRef {
                id: id.to_string(),
                kind,
                label: "x".into(),
            },
            fate,
        }
    }

    /// Survivors are kept and dropped by their own slot ids, count the opener's slot from
    /// the plan before any question, and a new lock password counts as a lock password
    /// surviving — so the new recovery key's words never claim recovery alone where a kept
    /// way in stands (B68).
    #[test]
    fn survivors_track_kept_and_dropped_by_slot_id() {
        let mut survivors = Survivors::of(&[
            row("password0", LockSlotKind::Password, SlotFate::Replaced),
            row("account1", LockSlotKind::OsPassword, SlotFate::KeptIfGiven),
        ]);
        assert_eq!(survivors.everyday(), Some(LockSlotKind::Password));
        survivors.dropped("password0");
        assert_eq!(
            survivors.everyday(),
            Some(LockSlotKind::OsPassword),
            "the dropped lock password does not leave recovery alone"
        );
        survivors.kept("account1", LockSlotKind::OsPassword);
        assert_eq!(survivors.everyday(), Some(LockSlotKind::OsPassword));
        survivors.dropped("account1");
        assert_eq!(survivors.everyday(), None);
        survivors.password_set();
        assert_eq!(survivors.everyday(), Some(LockSlotKind::Password));
        let opener_only = Survivors::of(&[row(
            "account1",
            LockSlotKind::OsPassword,
            SlotFate::KeptIfGiven,
        )]);
        assert_eq!(
            opener_only.everyday(),
            Some(LockSlotKind::OsPassword),
            "the opener's slot survives, proved without a question"
        );
    }

    /// Only a way in kept by typing costs its confirmation derivation, said under its row;
    /// a replaced slot takes a new secret, not a check; an account-password slot adds what
    /// it manages and what it costs offline (B61, B54).
    #[test]
    fn the_start_plan_costs_a_kept_way_in_its_confirmation_derivation() {
        let notes = cost_notes(&[
            row("password0", LockSlotKind::Password, SlotFate::Replaced),
            row("account1", LockSlotKind::OsPassword, SlotFate::KeptIfGiven),
        ]);
        assert!(
            cost_notes(&[row("password0", LockSlotKind::Password, SlotFate::Replaced)]).is_empty(),
            "a replaced password does not incur a keep check"
        );
        assert!(
            notes.matches(KEPT_CHECK_COST_LINE).count() == 1
                && notes.contains(text::plan_note_line(
                    &SlotNote::ManagesStore,
                    LockSlotKind::OsPassword
                )),
            "{notes}"
        );
        assert_eq!(
            cost_notes(&[row(
                "password1",
                LockSlotKind::Password,
                SlotFate::KeptIfGiven
            )]),
            KEPT_CHECK_COST_LINE
        );
        assert_eq!(
            cost_notes(&[row(
                "account2",
                LockSlotKind::OsPassword,
                SlotFate::KeptIfGiven
            )])
            .lines()
            .count(),
            3,
            "the cost and the two account notes: {notes}"
        );
        assert_eq!(
            cost_notes(&[row("key1", LockSlotKind::RecoveryKey, SlotFate::KeptOrNew)]),
            ""
        );
    }

    /// The finish's plan names its own bounded cost and never claims a single derivation:
    /// a recovery-key opener derives nothing, typed text can try the lock password and the
    /// local account password, and the caches add no secret of their own.
    #[test]
    fn the_finish_plan_names_its_bounded_opener_and_mints_nothing() {
        assert!(
            !FINISH_COST_LINE.contains("derived once"),
            "the opener's cost depends on what it is: {FINISH_COST_LINE}"
        );
        assert!(FINISH_COST_LINE.contains("no key is minted"));
        assert!(FINISH_COST_LINE.contains("a recovery key without a derivation"));
        assert!(FINISH_COST_LINE.contains("up to two"));
        assert!(FINISH_COST_LINE.contains("without a secret of their own"));
    }

    /// The Start plan's bound is a total over correct answers, with meaningful boundaries:
    /// a recovery-only store needs zero; a rekey of a password store is one opener attempt
    /// plus the new password's two; a recovery on a store of a lock password and a local
    /// account slot is two opener attempts plus three per kept way in; an account slot
    /// made on another computer is never tried and adds no opener attempt.
    #[test]
    fn the_start_plan_bounds_the_correct_answer_derivations() {
        assert_eq!(
            derivation_bound_line(
                &[row("key1", LockSlotKind::RecoveryKey, SlotFate::KeptOrNew)],
                false
            ),
            "  note    this store opens with its recovery key alone: no password-based \
              key derivations are needed.\n"
        );
        let line = derivation_bound_line(
            &[
                row("pw", LockSlotKind::Password, SlotFate::Replaced),
                row("key1", LockSlotKind::RecoveryKey, SlotFate::KeptOrNew),
            ],
            true,
        );
        assert!(line.contains("at most 3 times"), "{line}");
        assert!(line.contains("1 to open the store"), "{line}");
        assert!(line.contains("2 for the new lock password"), "{line}");
        assert!(!line.contains("kept by typing"), "{line}");
        let line = derivation_bound_line(
            &[
                row("pw", LockSlotKind::Password, SlotFate::KeptIfGiven),
                row("acct", LockSlotKind::OsPassword, SlotFate::KeptIfGiven),
                row("key1", LockSlotKind::RecoveryKey, SlotFate::Replaced),
            ],
            false,
        );
        assert!(line.contains("at most 8 times"), "{line}");
        assert!(line.contains("2 to open the store"), "{line}");
        assert!(
            line.contains("3 for each of the 2 ways in kept by typing"),
            "{line}"
        );
        let line = derivation_bound_line(
            &[
                row("pw", LockSlotKind::Password, SlotFate::KeptIfGiven),
                row(
                    "far",
                    LockSlotKind::OsPassword,
                    SlotFate::Dropped {
                        why: DropWhy::OtherComputer,
                    },
                ),
                row("key1", LockSlotKind::RecoveryKey, SlotFate::Replaced),
            ],
            false,
        );
        assert!(
            line.contains("at most 4 times"),
            "an elsewhere-made account slot is never tried: {line}"
        );
        assert!(!line.contains("2 to open the store"), "{line}");
    }

    /// The §4.5 pivot says the finish runs with the same secret and asks nothing more.
    #[test]
    fn the_retiring_pivot_says_the_same_secret_finishes() {
        assert!(
            RETIRING_REUSED.contains("the same secret"),
            "{RETIRING_REUSED}"
        );
        assert!(RETIRING_REUSED.contains("not asked again"));
    }

    /// B80's cue is the result's own line, gated to durable success: a run shown the new
    /// key is told Done about that key, with the retention advice still the result's last
    /// word; a run that kept the old key is told Done about the change. A finished resume
    /// says its own Done with the other terminals' windows and the way back in; the
    /// back-out alone names the shown-but-never-written key — never Done, never other
    /// terminals' windows — and the no-ops say neither.
    #[test]
    fn the_done_cues_are_exact_lines_gated_to_durable_success() {
        let key = SlotRef {
            id: "k".into(),
            kind: LockSlotKind::RecoveryKey,
            label: "x".into(),
        };
        let password = SlotRef {
            id: "p".into(),
            kind: LockSlotKind::Password,
            label: "x".into(),
        };
        let rotated = |added: Vec<SlotRef>| KeysRotated {
            store: "prod".into(),
            store_id: "s".into(),
            kind: RotateKind::Recovery,
            vault_id: "v".into(),
            opened_with: password.clone(),
            kept: Vec::new(),
            replaced: Vec::new(),
            added,
            dropped: Vec::new(),
            caches_resealed: 0,
            caches_left: Vec::new(),
            orphans: Vec::new(),
            set_aside: Vec::new(),
            hello_keys: Vec::new(),
        };
        let shown = start_result(&rotated(vec![key.clone()]), "prod");
        assert!(shown.contains(DONE_SHOWN_KEY_LINE), "{shown}");
        assert!(
            !shown.contains(DONE_LINE),
            "the generic cue where this run showed the key"
        );
        assert!(shown.contains(OTHER_WINDOWS_LINE), "{shown}");
        assert!(
            shown.ends_with(&format!("{}\n", text::KEEP_PREVIOUS_RECOVERY_KEY)),
            "the retention advice is still the result's last word: {shown}"
        );
        let kept = start_result(&rotated(Vec::new()), "prod");
        assert!(kept.contains(DONE_LINE), "{kept}");
        assert!(
            !kept.contains(DONE_SHOWN_KEY_LINE),
            "a run that kept the old key cannot cue about a shown key"
        );
        assert!(
            !kept.contains(text::KEEP_PREVIOUS_RECOVERY_KEY),
            "no key was issued this run"
        );
        let finished = KeyChangeFinished {
            store: "prod".into(),
            store_id: "s".into(),
            what: FinishWhat::Finished,
            vault_id: "v".into(),
            opened_with: key.clone(),
            caches_resealed: 0,
            caches_left: Vec::new(),
            orphans: Vec::new(),
            set_aside: Vec::new(),
            hello_keys: Vec::new(),
        };
        let done = finish_result(&finished, "prod");
        assert!(done.contains(DONE_FINISH_LINE), "{done}");
        assert!(done.contains(OTHER_WINDOWS_LINE), "{done}");
        assert!(
            done.ends_with(
                "This run completed the earlier change; it did not generate new keys.\n"
            ),
            "{done}"
        );
        let restored = finish_result(
            &KeyChangeFinished {
                what: FinishWhat::NotWritten,
                ..finished.clone()
            },
            "prod",
        );
        assert!(restored.contains(NOT_WRITTEN_KEY_LINE), "{restored}");
        assert!(
            !restored.contains("Done"),
            "a back-out said Done: {restored}"
        );
        assert!(
            !restored.contains(OTHER_WINDOWS_LINE),
            "a back-out claimed other terminals' windows"
        );
        for noop in [FinishWhat::AlreadyFinished, FinishWhat::AlreadyBackedOut] {
            let out = finish_result(
                &KeyChangeFinished {
                    what: noop,
                    ..finished.clone()
                },
                "prod",
            );
            assert!(
                !out.contains("Done"),
                "{noop:?} implied a fresh rotation: {out}"
            );
            assert!(
                !out.contains("unlock windows"),
                "{noop:?} claimed other terminals' windows"
            );
            assert!(
                !out.contains("recovery key"),
                "{noop:?} spoke of a shown key"
            );
        }
    }

    /// WI-1026 (correction): with no terminal the rekey refusal is short truthful words —
    /// no enumeration of the questions a store may bring — while `lock recovery` and the
    /// interrupted-Finish refusal keep their own distinct words; and the plan's account
    /// refusal becomes the fence's own `os_auth` diagnostic only for that one typed error
    /// and only behind a fence — an open backend's same error, a wrong password, a change
    /// running right now and any other error keep their own words.
    #[test]
    fn the_fence_mapping_is_scoped_and_the_no_terminal_words_name_askable_questions() {
        use miette::Diagnostic as _;
        let message = |kind| match no_terminal(kind) {
            CliError::UsageRefused { message, .. } => message,
            other => panic!("{other:?}"),
        };
        assert_eq!(
            message(RotateKind::Rekey),
            "`apprafter lock rekey` needs a terminal to confirm a fresh store secret and \
             may show a new recovery key: run it in a terminal"
        );
        assert_eq!(
            message(RotateKind::Recovery),
            "`apprafter lock recovery` asks for a fresh secret of the store and shows a new \
             recovery key: run it in a terminal"
        );
        let finish = match no_terminal_finish() {
            CliError::UsageRefused { message, .. } => message,
            other => panic!("{other:?}"),
        };
        assert!(
            finish.contains("to finish its interrupted key change"),
            "{finish}"
        );
        assert!(
            !finish.contains("a new lock password only where"),
            "{finish}"
        );
        let machine_id_refusal = || {
            CoreError::Cli(CliError::AccountPasswordRefused {
                reason: AccountPasswordRefusal::Unavailable {
                    what: AccountCheckUnavailable::NoMachineId,
                },
                messages: Vec::new(),
            })
        };
        assert!(is_the_fenced_machine_id_plan_refusal(
            &machine_id_refusal(),
            true
        ));
        assert!(
            !is_the_fenced_machine_id_plan_refusal(&machine_id_refusal(), false),
            "an open backend's unknown machine id keeps the core's own machine words"
        );
        let others = [
            CoreError::Cli(CliError::AccountPasswordRefused {
                reason: AccountPasswordRefusal::Wrong,
                messages: Vec::new(),
            }),
            CoreError::Cli(CliError::KeyChangeRunning {
                store: std::path::PathBuf::from("/s"),
            }),
            CoreError::NoActiveTarget,
        ];
        for other in &others {
            assert!(
                !is_the_fenced_machine_id_plan_refusal(other, true),
                "{other:?} is not the fence's to name"
            );
        }
        let fence = crate::sandbox::OsAuthFenced::new("rekey");
        assert_eq!(
            fence.code().map(|c| c.to_string()).as_deref(),
            Some("apprafter::sandbox::os_auth")
        );
        let said = fence.to_string();
        assert!(
            said.contains("APPRAFTER_SANDBOX fence")
                && said.contains("not planned inside the fence"),
            "{said}"
        );
        assert!(
            !said.contains("machine id cannot be read"),
            "the fence's words never diagnose the machine: {said}"
        );
        let help = fence.help().map(|h| h.to_string()).unwrap_or_default();
        assert_eq!(
            help,
            "This is the fence's boundary, not a fault of this computer: the plan keeps or \
             drops the account-password way in only where the machine id may be read."
        );
        assert!(
            !help.contains("outside") && !help.contains("unset"),
            "the fence's help never suggests leaving the fence: {help}"
        );
    }
}
