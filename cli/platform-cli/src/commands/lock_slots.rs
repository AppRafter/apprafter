// SPDX-License-Identifier: FSL-1.1-Apache-2.0

//! `apprafter lock slot list` (D.4b-e1b; overview B30; ADR 0069 §6): the ways a locked target
//! store opens, as a diagnostic — it asks nothing, opens nothing and asks no holder (S7, T66).
//! It reads the vault's header and this computer's facts, never a secret, and prints no limit —
//! `lock status` says those. Its rows are `lock status`'s too. Only `list` is wired: adding and
//! removing a slot arrive with their own work.

use apprafter_core::lock::limits::{LimitClient, SshFacts};
use apprafter_core::lock::text;
use apprafter_core::lock::{
    self, LockReport, PromptSlots, SlotNote, SlotRefusalView, SlotView, UnlockWindow,
};
use apprafter_core::secrets::SecretsMode;

use crate::context::diagnostic_context;
use crate::prompt::printable;
use crate::render::core_error::report;

/// A row of `store.yaml`'s mirror has no id to show (an interrupted lock flow, no vault).
const NO_ID: &str = "--------";
/// "slot 3a4b5c6d  ": a row's refusal and notes stand beneath its label.
const UNDER: usize = 15;
/// B76, after the rows: the store has ways in, and only its recovery key opens it here.
const ONLY_KEY_LISTED: &str = "On this computer only the recovery key opens this store: none \
     of its other slots opens here.\n";

pub(crate) fn run(action: crate::cli::SlotCommand) -> miette::Result<()> {
    match action {
        crate::cli::SlotCommand::List => list(),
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

    use super::*;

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
            &report(
                SecretsMode::Locked,
                vec![account(Vec::new(), None), key()],
            ),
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
        assert!(idless.contains("this computer has no machine id"), "{idless}");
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
        let store = "~/.config/apprafter";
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
            Some(&KeyChangeState::Uncheckable(cli_core::CliError::StoreNotPrivate {
                path: "/s".into(),
                problem: cli_core::error::StoreFolderProblem::WritableByOthers,
            })),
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
}
