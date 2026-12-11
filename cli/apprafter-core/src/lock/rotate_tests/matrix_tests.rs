// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The G-ROT recovery matrix (WI-1014; the d4b-c2b plan's G-ROT Task 5) on owned synthetic
//! stores: nine durable cuts of a real key change crossed with the four endings an
//! interrupted change has — 36 cells, each run and identified on its own.
//!
//! The cuts are the forward path's own fault points ([`FaultPoint`]'s key-change variants):
//! a context armed with one makes the run fail there as if the process had died, and
//! nothing runs after a fault point (F5). The nine: R1's `rotating` marker over the old
//! vault, R2's new vault durable and unread, R2's read-back done, the three state-folder
//! boundaries of R3 — `archive`, the folder no target uses, then `prod`, then `staging`, in
//! name order — R4's retirement of the old store key, R4b's Windows Hello hand-over, and
//! R5's final `locked` marker, where the change is already complete and nothing may start
//! again.
//!
//! The endings, one matrix row each — (interrupted change, resume route, opener), the
//! checkout table's rows: a `lock rekey` that kept the recovery key it opened with,
//! resumed through the rekey verb under that key; a `lock rekey` that replaced the
//! recovery key on Enter, resumed through the recovery verb under this computer's account
//! password (the simulated account slot: the slot's own key check, never PAM, never the
//! OS); an authorized `lock off` from the interrupted `lock rekey` under the kept
//! recovery key; and a `lock recovery` that replaced the recovery key, resumed through the
//! recovery verb under the recovery key the vault on disk actually holds — the store's own
//! at the first cut, the replacement it showed after. Every finish route is planned through
//! `plan_key_change` with its verb and required to route to the `Finish` arm: over an
//! unfinished change the key-change commands plan the resume, never a new rotation. At the
//! last cut the store is already complete: the finish plans as the locked store's recovery
//! (`plan_key_change` would hand back the `Start` arm there — starting a new rotation over
//! a finished change is exactly what must not happen), refuses as having no unfinished key
//! change, and writes no byte.
//!
//! Every store is the kit's scratch store of the roamed shape under the fast KDF — the
//! recovery key, this computer's account password, another computer's, a Windows Hello slot
//! and a Touch ID slot — with two caches on `prod`, one on `staging` and one on the orphan
//! folder. Nothing here touches a real account, PAM, Hello, provider or cluster: the only
//! Windows Hello is the kit's recorder.
//!
//! Every cell proves its cut and its ending from the persisted bytes: the crashed run's
//! `store.yaml`, vault generation and caches as the cut left them; the interrupted store's
//! refusals of a secret read and a `lock on` plan, asked for no key; then the ending's own
//! outcome, the final `store.yaml` and vault generation, every cache opened under the
//! surviving store key and refused to the retired one, the surviving ways in opening and
//! the displaced ones refused, and the Hello recorder's hand-overs — exactly the dropped
//! slot, by id while `store.yaml` still listed it, never a live one. The last cut's store is
//! complete: the finish refuses it as having no unfinished key change and starts no new
//! rotation, and no byte of the store moves.
//!
//! The counts are kept separate: five `#[test]` functions run in this module (the manifest
//! plus the four row tests), and the matrix is their 36 inner cells. Each cell prints its
//! own `CELL n/36` evidence line (`cargo test -- --nocapture`) and fails, with a real test
//! exit, under its own `ending × cut` name. A cell that fails stays failing: the product,
//! never the expectation, gives.

use super::rotate::RotateKind;
use super::*;
use crate::error::CoreResult;
use crate::secrets::transfer::credentials;
use crate::vault::{SlotInput, VAULT_FILE};

/// The nine durable cuts, in protocol order (`rotate.rs`'s module docs). The three re-seal
/// boundaries walk the folders in name order — `archive` (the orphan), `prod`, `staging` —
/// so each boundary is one folder's caches moved, and the last leaves nothing for a finish
/// to re-seal.
const CUTS: [FaultPoint; 9] = [
    FaultPoint::AfterStoreFileRotating,
    FaultPoint::AfterVaultRotated,
    FaultPoint::AfterRotatedVerified,
    FaultPoint::AfterCachesRekeyed(0),
    FaultPoint::AfterCachesRekeyed(1),
    FaultPoint::AfterCachesRekeyed(2),
    FaultPoint::AfterRetiringDropped,
    FaultPoint::AfterHelloKeysHandedOver,
    FaultPoint::AfterRotated,
];

/// The four endings, one matrix row each, in [`cells`]'s order — the checkout table's
/// rows: (Rekey, Rekey, kept_recovery), (Rekey, Recovery, account), (Rekey, Off,
/// kept_recovery), (Recovery, Recovery, disk_recovery).
const ENDINGS: [Ending; 4] = [
    Ending::RekeyFinishWithKeptRecovery,
    Ending::RekeyFinishWithAccount,
    Ending::LockOffWithRecovery,
    Ending::RecoveryFinishWithDiskRecovery,
];

/// One ending of the matrix: the key change that was interrupted (`start`), the route its
/// resume takes (`finish`), and the secret the resume opens the vault on disk with
/// (`opener`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Ending {
    /// (Rekey, Rekey, kept_recovery): `lock rekey` keeping the recovery key it opened
    /// with, resumed through the rekey verb under that key.
    RekeyFinishWithKeptRecovery,
    /// (Rekey, Recovery, account): `lock rekey` that replaced the recovery key on Enter,
    /// resumed through the recovery verb under this computer's account password — the
    /// simulated account slot.
    RekeyFinishWithAccount,
    /// (Rekey, Off, kept_recovery): the authorized `lock off` from the interrupted
    /// `lock rekey`, under the kept recovery key.
    LockOffWithRecovery,
    /// (Recovery, Recovery, disk_recovery): `lock recovery` — the recovery key replaced —
    /// resumed through the recovery verb under the recovery key the vault on disk holds:
    /// the store's own at the first cut, the replacement it showed after.
    RecoveryFinishWithDiskRecovery,
}

impl Ending {
    /// The kind of the key change the matrix interrupts.
    fn start(self) -> RotateKind {
        match self {
            Ending::RecoveryFinishWithDiskRecovery => RotateKind::Recovery,
            _ => RotateKind::Rekey,
        }
    }

    /// The verb the resume is planned with, through `plan_key_change`: the rekey verb, the
    /// recovery verb — each required to route to the `Finish` arm — or none for the
    /// authorized `lock off`.
    fn resume_verb(self) -> Option<RotateKind> {
        match self {
            Ending::RekeyFinishWithKeptRecovery => Some(RotateKind::Rekey),
            Ending::RekeyFinishWithAccount | Ending::RecoveryFinishWithDiskRecovery => {
                Some(RotateKind::Recovery)
            }
            Ending::LockOffWithRecovery => None,
        }
    }

    /// Whether the interrupted change replaced the recovery key: a `lock recovery` always,
    /// and a `lock rekey` where the recovery question was answered with Enter.
    fn replaces_recovery(self) -> bool {
        matches!(
            self,
            Ending::RekeyFinishWithAccount | Ending::RecoveryFinishWithDiskRecovery
        )
    }

    /// The row's start, as the cell evidence line says it.
    fn start_label(self) -> &'static str {
        match self.start() {
            RotateKind::Rekey => "Rekey",
            RotateKind::Recovery => "Recovery",
        }
    }

    /// The row's resume route, as the cell evidence line says it.
    fn finish_label(self) -> &'static str {
        match self.resume_verb() {
            Some(RotateKind::Rekey) => "Rekey",
            Some(RotateKind::Recovery) => "Recovery",
            None => "Off",
        }
    }

    /// The row's resume opener, as the cell evidence line says it.
    fn opener_label(self) -> &'static str {
        match self {
            Ending::RekeyFinishWithKeptRecovery | Ending::LockOffWithRecovery => "kept_recovery",
            Ending::RekeyFinishWithAccount => "account",
            Ending::RecoveryFinishWithDiskRecovery => "disk_recovery",
        }
    }
}

/// The state folders the matrix seeds. `archive` is no target's: the orphan (B85) R3
/// re-seals and names all the same.
const FOLDERS: [&str; 3] = ["prod", "staging", "archive"];

/// The caches the matrix seeds, and their plaintext: two on `prod`, one on `staging`, one
/// on the orphan folder — the four caches R3's three boundaries move.
const SEEDED: [(&str, CachedSecret, &str); 4] = [
    ("prod", CachedSecret::Kubeconfig, YAML),
    ("prod", CachedSecret::ArgocdPassword, PW),
    ("staging", CachedSecret::Kubeconfig, YAML),
    ("archive", CachedSecret::Kubeconfig, YAML),
];

/// The matrix manifest: 36 cells, the nine cuts times the four endings, every cut in every
/// row, the three re-seal folder boundaries and the already-complete last point among them.
/// The claim "36/36" is about these cells — never about the number of `#[test]` functions,
/// which is this one plus the four row tests.
#[test]
fn the_matrix_manifest_is_nine_cuts_times_four_endings() {
    assert_eq!(CUTS.len(), 9, "the plan's nine durable cuts");
    assert_eq!(ENDINGS.len(), 4, "the plan's four endings");
    assert_eq!(cells().len(), 36);
    for cut in CUTS {
        for ending in ENDINGS {
            assert!(
                cells().contains(&(ending, cut)),
                "{ending:?} × {cut:?} missing"
            );
        }
    }
    // The three re-seal folder boundaries are three distinct folder positions, and the
    // last point is the final marker — the change already complete.
    assert!(matches!(CUTS[3], FaultPoint::AfterCachesRekeyed(0)));
    assert!(matches!(CUTS[4], FaultPoint::AfterCachesRekeyed(1)));
    assert!(matches!(CUTS[5], FaultPoint::AfterCachesRekeyed(2)));
    assert_eq!(CUTS[8], FaultPoint::AfterRotated);
    // The checkout table's four rows: (interrupted change, resume route, opener).
    for (ending, start, finish, opener) in [
        (
            Ending::RekeyFinishWithKeptRecovery,
            "Rekey",
            "Rekey",
            "kept_recovery",
        ),
        (
            Ending::RekeyFinishWithAccount,
            "Rekey",
            "Recovery",
            "account",
        ),
        (Ending::LockOffWithRecovery, "Rekey", "Off", "kept_recovery"),
        (
            Ending::RecoveryFinishWithDiskRecovery,
            "Recovery",
            "Recovery",
            "disk_recovery",
        ),
    ] {
        assert_eq!(ending.start_label(), start, "{ending:?}");
        assert_eq!(ending.finish_label(), finish, "{ending:?}");
        assert_eq!(ending.opener_label(), opener, "{ending:?}");
    }
}

/// The whole matrix, every ending against every cut, in [`ENDINGS`] order within a cut.
fn cells() -> Vec<(Ending, FaultPoint)> {
    let mut cells = Vec::with_capacity(36);
    for cut in CUTS {
        for ending in ENDINGS {
            cells.push((ending, cut));
        }
    }
    cells
}

/// The matrix's store: roamed shape (five ways in, one of them this computer's Windows
/// Hello slot, one another computer's account password), four caches over three state
/// folders, the third of which no target uses.
fn matrix_kit() -> Kit {
    let kit = Kit::new(Shape::Roamed);
    let to = kit.made.recipient();
    kit.seed(
        "prod",
        json!({
            "server_id": 1, "server_name": "p",
            "kubeconfig_age": sealed(to, YAML), "argocd_admin_password_age": sealed(to, PW),
        }),
    );
    kit.seed(
        "staging",
        json!({"server_id": 2, "server_name": "s", "kubeconfig_age": sealed(to, YAML)}),
    );
    kit.seed(
        "archive",
        json!({"server_id": 3, "server_name": "o", "kubeconfig_age": sealed(to, YAML)}),
    );
    kit
}

/// Row 1 — (Rekey, Rekey, kept_recovery): a `lock rekey` that kept the recovery key it
/// opened with, at every durable cut, resumed through the rekey verb under that key. Nine
/// cells.
#[test]
fn a_rekey_that_kept_its_recovery_key_finishes_under_it_at_every_cut() {
    run_row(Ending::RekeyFinishWithKeptRecovery);
}

/// Row 2 — (Rekey, Recovery, account): a `lock rekey` that replaced the recovery key on
/// Enter, at every durable cut, resumed through the recovery verb under this computer's
/// account password. Nine cells.
#[test]
fn a_rekey_that_replaced_the_key_resumes_through_the_recovery_verb_under_the_account_at_every_cut()
{
    run_row(Ending::RekeyFinishWithAccount);
}

/// Row 3 — (Rekey, Off, kept_recovery): the authorized `lock off` from the interrupted
/// `lock rekey`, at every durable cut, under the kept recovery key. Nine cells.
#[test]
fn an_interrupted_change_locks_off_under_the_kept_key_at_every_cut() {
    run_row(Ending::LockOffWithRecovery);
}

/// Row 4 — (Recovery, Recovery, disk_recovery): a `lock recovery` that replaced the
/// recovery key, at every durable cut, resumed through the recovery verb under the
/// recovery key the vault on disk holds — the store's own at the first cut, the
/// replacement it showed after. Nine cells.
#[test]
fn a_recovery_that_replaced_the_key_resumes_under_the_disk_recovery_at_every_cut() {
    run_row(Ending::RecoveryFinishWithDiskRecovery);
}

/// One matrix row: every cut of one ending, each cell numbered `row × 9 + cut + 1` over
/// the 36.
fn run_row(ending: Ending) {
    let (row, _) = ENDINGS
        .iter()
        .enumerate()
        .find(|(_, e)| **e == ending)
        .unwrap();
    for (at, cut) in CUTS.into_iter().enumerate() {
        cell(ending, cut, row * CUTS.len() + at + 1);
    }
}

/// A real key change of `kit` — `kind`, opened with `opener`, every question answered:
/// this computer's account password kept at its question, Enter at the recovery question
/// (the matrix's replacement row) — crashed at `cut`. A fault point is a crash: nothing
/// runs after it (F5). Returns the proposed vault id and the recovery key the run showed,
/// if it showed one.
fn stop(kit: &Kit, kind: RotateKind, opener: &str, cut: FaultPoint) -> (String, Option<String>) {
    let (plan, material, shown) = asked(kit, kind, &FixedFacts::on(b'a'), opener, |q| match q {
        RotateQuestion::Keep { .. } => ACCOUNT_A.into(),
        RotateQuestion::KeepRecoveryKey { .. } => String::new(),
        other => panic!("{other:?}"),
    });
    let new_id = plan.payload.new_vault_id();
    let crashing = kit.ctx.clone().with_fault(cut);
    let err = execute_rotate(
        &crashing,
        plan,
        material,
        &NullReporter,
        &CancellationToken::new(),
    )
    .unwrap_err();
    assert!(err.to_string().contains("injected fault"), "{cut:?}: {err}");
    let file = kit.store_file();
    if cut == FaultPoint::AfterRotated {
        // The last point is the change, complete: R5's final marker on disk (R6, the
        // outcome, never ran).
        assert_eq!(file.secrets, SecretsMode::Locked, "{cut:?}");
        assert_eq!(file.rotation, None, "{cut:?}");
    } else {
        assert_eq!(file.secrets, SecretsMode::Rotating, "{cut:?}");
        assert_eq!(
            file.rotation.as_ref().map(|r| r.to.to_string()),
            Some(new_id.clone()),
            "{cut:?}"
        );
        assert_eq!(
            file.rotation.as_ref().map(|r| r.hello_drop.clone()),
            Some(vec![HELLO_SLOT]),
            "{cut:?}"
        );
    }
    (new_id, shown)
}

/// The bytes of every seeded state file, in folder order — compared where the ending must
/// have moved nothing.
fn state_bytes(kit: &Kit) -> Vec<(String, Vec<u8>)> {
    FOLDERS
        .map(|folder| {
            (
                folder.to_string(),
                std::fs::read(StatePaths::for_active_target(&kit.ctx.store(), folder).state_file())
                    .unwrap(),
            )
        })
        .into_iter()
        .collect()
}

/// While the change is unfinished and its write lock free, a secret read and a `lock on`
/// plan refuse it as interrupted — asked for no key.
fn assert_refuses_while_interrupted(kit: &Kit, label: &str) {
    let err = kit.ctx.secrets().stored_token("prod").unwrap_err();
    assert!(
        matches!(
            err,
            CliError::LockIncomplete {
                phase: LockPhase::Rotating,
                ..
            }
        ),
        "{label}: a read of the interrupted store: {err:?}"
    );
    let err = plan_on(&kit.ctx, None, WayAsked::LockPassword).unwrap_err();
    assert!(
        matches!(
            err,
            CoreError::Cli(CliError::LockIncomplete {
                phase: LockPhase::Rotating,
                ..
            })
        ),
        "{label}: a `lock on` plan over the interrupted store: {err:?}"
    );
    assert_eq!(
        kit.asked.asked(),
        0,
        "{label}: the refusals asked for no key"
    );
}

/// Every seeded cache opens under `key` with its plaintext back and under none of `fails`;
/// `record`, when given, is what each cache records as its sealer.
fn assert_caches(
    kit: &Kit,
    label: &str,
    key: &Identity,
    fails: &[&Identity],
    record: Option<&SealedTo>,
) {
    for (folder, secret, plain) in SEEDED {
        let h = kit.hetzner(folder);
        let armored = cache(&h, secret);
        assert_eq!(
            decrypt_with_identity_reason(armored, key).ok().as_deref(),
            Some(plain),
            "{label}: {folder} {secret:?} under the surviving store key"
        );
        for other in fails {
            assert!(
                decrypt_with_identity_reason(armored, other).is_err(),
                "{label}: {folder} {secret:?} also opens under a key that must not"
            );
        }
        if let Some(record) = record {
            assert_eq!(h.sealed_to(secret), Some(record), "{label}: {folder}");
        }
    }
}

/// The Hello recorder's hand-overs: exactly the dropped Hello slot alone — the Touch ID
/// slot is dropped too and is never named — and exactly `by_id` and `by_record` say; each
/// entry carries whether `store.yaml` still listed the slot at the call, which the
/// callers pin per cut.
fn assert_hello(
    kit: &Kit,
    label: &str,
    by_id: Vec<(String, bool)>,
    by_record: Vec<(String, bool)>,
) {
    assert_eq!(kit.hello.id_calls(), by_id, "{label}: the by-id hand-overs");
    assert_eq!(
        kit.hello.calls(),
        by_record,
        "{label}: the record hand-overs"
    );
    for (id, _) in kit.hello.id_calls().iter().chain(kit.hello.calls().iter()) {
        assert_ne!(id, &TOUCH_SLOT.to_string(), "{label}: the Touch ID slot");
    }
}

/// One cell: one cut of one ending, crashed, refused while interrupted, ended, and proven
/// from the persisted bytes. `cell_no` runs 1..=36 over the whole matrix.
fn cell(ending: Ending, cut: FaultPoint, cell_no: usize) {
    let label = format!("cell {cell_no} {ending:?} × {cut:?}");
    let first = cut == FaultPoint::AfterStoreFileRotating;
    let last = cut == FaultPoint::AfterRotated;
    let kit = matrix_kit();
    let recovery = kit.recovery();
    let old_key = kit.store_key(recovery_secret(&recovery));
    let old_vault = vault::file::read(&vault_path(kit.root())).unwrap();
    let old_file = kit.store_file();
    let old_states = state_bytes(&kit);
    let account = |text: &str, which: u8| {
        SlotSecret::AccountPassword(SecretString::new(text), machine(which))
    };

    // 1. A real key change, crashed at the cut: the table row's interrupted change,
    //    opened with its opener (the kept recovery key, or this computer's account
    //    password where the change replaces the recovery key on Enter).
    let kind = ending.start();
    let opener = match ending {
        Ending::RekeyFinishWithAccount => ACCOUNT_A.to_string(),
        _ => recovery.clone(),
    };
    let (new_id, shown) = stop(&kit, kind, &opener, cut);
    let replaced = ending.replaces_recovery();
    assert_eq!(
        shown.is_some(),
        replaced,
        "{label}: only a change that replaces the recovery key shows one"
    );
    let shown = shown.unwrap_or_default();
    let stopped_file = kit.store_file();
    let stopped_vault = vault::file::read(&vault_path(kit.root())).unwrap();
    let stopped_states = state_bytes(&kit);

    // 2. The crash bytes say which generation stands: the store's own vault at the first
    //    cut — the change wrote nothing durable but its marker — its own vault after it.
    if first {
        assert_eq!(kit.header().vault_id, kit.made.vault_id, "{label}");
    } else {
        assert_eq!(kit.header().vault_id.to_string(), new_id, "{label}");
    }

    // 3. The ways in, from the vault the cut left: the survivors open, the displaced are
    //    refused — except at the first cut, where the change never landed.
    let surviving_key: &str = if replaced { &shown } else { &recovery };
    let opened_mid = kit
        .open(match ending {
            Ending::RekeyFinishWithAccount => account(ACCOUNT_A, b'a'),
            // The recovery key the disk actually honors: the store's own at the first
            // cut, the replacement shown after it.
            _ => recovery_secret(if first { &recovery } else { surviving_key }),
        })
        .unwrap_or_else(|e| panic!("{label}: the surviving secret does not open: {e:?}"));
    let retiring_key = opened_mid.payload().retiring_identity().unwrap();
    assert_eq!(
        retiring_key.is_some(),
        matches!(
            cut,
            FaultPoint::AfterVaultRotated
                | FaultPoint::AfterRotatedVerified
                | FaultPoint::AfterCachesRekeyed(_)
        ),
        "{label}: which cuts hold the retiring store key"
    );
    assert!(
        kit.open(account(ACCOUNT_A, b'a')).is_ok(),
        "{label}: computer a's kept way in"
    );
    assert_eq!(
        kit.open(account(ACCOUNT_B, b'b')).is_ok(),
        first,
        "{label}: computer b's dropped way in"
    );
    if replaced {
        assert_eq!(
            kit.open(recovery_secret(&recovery)).is_ok(),
            first,
            "{label}: the replaced recovery key"
        );
        assert_eq!(
            kit.open(recovery_secret(&shown)).is_ok(),
            !first,
            "{label}: the replacement recovery key the change showed"
        );
    }

    // 4. While interrupted: reads and `lock on` refuse, asked for no key; the last point
    //    is a whole locked store instead, and says so.
    if last {
        assert_eq!(
            kit.ctx.secrets().mode().unwrap(),
            SecretsMode::Locked,
            "{label}: the change is complete"
        );
    } else {
        assert_refuses_while_interrupted(&kit, &label);
    }

    // 5. The ending, through its own plan and execute.
    match ending {
        Ending::LockOffWithRecovery => off_ending(
            &kit,
            cut,
            &label,
            &recovery,
            &new_id,
            &old_key,
            retiring_key,
            last,
        ),
        _ => finish_ending(
            &kit,
            ending,
            cut,
            &label,
            &recovery,
            &shown,
            &new_id,
            &old_key,
            &old_vault,
            &old_file,
            &old_states,
            &stopped_file,
            &stopped_vault,
            &stopped_states,
            first,
            last,
            replaced,
        ),
    }

    assert_eq!(
        kit.asked.asked(),
        0,
        "{label}: no key was asked of the client anywhere in the cell"
    );
    println!(
        "CELL {cell_no}/36 ok start={} finish={} opener={} cut={cut:?}",
        ending.start_label(),
        ending.finish_label(),
        ending.opener_label()
    );
}

/// The finish endings' shared tail, cuts 2–9: the store is `locked` over the change's own
/// vault, every cache is under the new store key alone and records it, and the hand-overs
/// are exactly the cut's. Returns the store key the finished vault holds.
#[allow(clippy::too_many_arguments)]
fn assert_finished_store(
    kit: &Kit,
    ending: Ending,
    cut: FaultPoint,
    label: &str,
    recovery: &str,
    shown: &str,
    new_id: &str,
    old_key: &Identity,
) -> Identity {
    let file = kit.store_file();
    assert_eq!(
        (file.secrets, file.rotation),
        (SecretsMode::Locked, None),
        "{label}"
    );
    let want_kinds = match ending {
        Ending::RekeyFinishWithAccount | Ending::RecoveryFinishWithDiskRecovery => {
            vec![LockSlotKind::OsPassword, LockSlotKind::RecoveryKey]
        }
        _ => vec![LockSlotKind::RecoveryKey, LockSlotKind::OsPassword],
    };
    assert_eq!(
        file.slots.iter().map(|s| s.kind).collect::<Vec<_>>(),
        want_kinds,
        "{label}: the slots the vault holds, mirrored"
    );
    let surviving = match ending {
        Ending::RekeyFinishWithAccount => {
            SlotSecret::AccountPassword(SecretString::new(ACCOUNT_A), machine(b'a'))
        }
        _ => recovery_secret(if ending.replaces_recovery() {
            shown
        } else {
            recovery
        }),
    };
    let opened = kit.open(surviving).unwrap_or_else(|e| {
        panic!("{label}: the surviving key does not open the final vault: {e:?}")
    });
    assert!(
        opened.payload().retiring_identity().unwrap().is_none(),
        "{label}: the store key is retired"
    );
    let new_key = opened.payload().age_identity().unwrap();
    let record = SealedTo::StoreVault {
        store_id: kit.made.store_id.to_string(),
        vault_id: Some(new_id.to_string()),
    };
    assert_caches(kit, label, &new_key, &[old_key], Some(&record));
    assert!(
        kit.open(SlotSecret::AccountPassword(
            SecretString::new(ACCOUNT_B),
            machine(b'b')
        ))
        .is_err(),
        "{label}: computer b's dropped way in"
    );
    if matches!(
        ending,
        Ending::RekeyFinishWithAccount | Ending::RecoveryFinishWithDiskRecovery
    ) {
        assert!(
            kit.open(recovery_secret(recovery)).is_err(),
            "{label}: the replaced recovery key"
        );
    }
    // The hand-overs, by cut: the finish's own, by id, where the crash was before R4b —
    // and the crashed run's record hand-over where the crash was after it. Nothing
    // durable recorded a hand-over the process died before reporting, so at cut 8 the
    // finish says goodbye again: once per process, never twice in one, never a live slot.
    // At the last cut the refusing finish never hands anything over.
    match cut {
        FaultPoint::AfterHelloKeysHandedOver => assert_hello(
            kit,
            label,
            vec![(HELLO_SLOT.to_string(), true)],
            vec![(HELLO_SLOT.to_string(), true)],
        ),
        FaultPoint::AfterRotated => {
            assert_hello(kit, label, vec![], vec![(HELLO_SLOT.to_string(), true)])
        }
        _ => assert_hello(kit, label, vec![(HELLO_SLOT.to_string(), true)], vec![]),
    }
    new_key
}

/// What the finish re-seals, by the cut the crash left: only what was still under the
/// retiring key. The marker branch (cuts 7 and 8) re-seals nothing and names no folder.
fn finish_resealed(cut: FaultPoint) -> u32 {
    match cut {
        FaultPoint::AfterVaultRotated | FaultPoint::AfterRotatedVerified => 4,
        FaultPoint::AfterCachesRekeyed(0) => 3,
        FaultPoint::AfterCachesRekeyed(1) => 1,
        _ => 0,
    }
}

/// The finish endings: the plan's words, the execute's outcome, and the persisted bytes,
/// per cut.
#[allow(clippy::too_many_arguments)]
fn finish_ending(
    kit: &Kit,
    ending: Ending,
    cut: FaultPoint,
    label: &str,
    recovery: &str,
    shown: &str,
    new_id: &str,
    old_key: &Identity,
    old_vault: &[u8],
    old_file: &StoreFile,
    old_states: &[(String, Vec<u8>)],
    stopped_file: &StoreFile,
    stopped_vault: &[u8],
    stopped_states: &[(String, Vec<u8>)],
    first: bool,
    last: bool,
    replaced: bool,
) {
    let want_kind = match ending {
        Ending::RekeyFinishWithAccount => LockSlotKind::OsPassword,
        _ => LockSlotKind::RecoveryKey,
    };
    let opener: SlotInput = match ending {
        Ending::RekeyFinishWithAccount => {
            SlotInput::from_input(SecretString::new(ACCOUNT_A), Some(machine(b'a')))
        }
        // The first cut's vault is the store's own: only its earlier recovery key opens
        // it. After it, the recovery key the disk holds — the replacement where the
        // change replaced the recovery key, the kept one where it did not.
        _ => SlotInput::from_input(
            SecretString::new(if first || !replaced { recovery } else { shown }),
            None,
        ),
    };
    let plan = if last {
        // The store is already complete: the finish plans as the locked store's
        // recovery. `plan_key_change` would hand back the Start arm here — planning a new
        // rotation over a finished change is exactly what must not happen — so the last
        // cut plans the finish directly and accounts for itself.
        plan_finish_rotate(&kit.ctx)
            .unwrap_or_else(|e| panic!("{label}: the finish refused to plan: {e:?}"))
    } else {
        // The intended resume verb: over an unfinished change, the key-change command
        // plans that change's finish — never a new rotation. Required, never assumed.
        match plan_key_change(
            &kit.ctx,
            ending.resume_verb().unwrap(),
            &FixedFacts::on(b'a'),
        )
        .unwrap_or_else(|e| panic!("{label}: the resume verb refused to plan: {e:?}"))
        {
            KeyChangePlan::Finish(plan) => plan,
            KeyChangePlan::Start(_) => {
                panic!("{label}: a new rotation was planned over the unfinished key change")
            }
        }
    };
    if first {
        // The proposed keys never landed: the plan says the lock state goes back.
        assert!(
            plan.title.starts_with("Put back the lock state of"),
            "{label}: {}",
            plan.title
        );
        assert_ne!(
            plan.payload.proposed(),
            plan.payload.on_disk(),
            "{label}: the vault on disk is not the proposed one"
        );
        let done = run_finish(kit, plan, opener)
            .unwrap_or_else(|e| panic!("{label}: the finish failed: {e:?}"));
        assert_eq!(done.what, FinishWhat::NotWritten, "{label}");
        assert_eq!(done.vault_id, kit.made.vault_id.to_string(), "{label}");
        assert_eq!(done.caches_resealed, 0, "{label}");
        assert_eq!(done.opened_with.kind, want_kind, "{label}");
        assert_eq!(kit.store_file(), *old_file, "{label}: store.yaml as it was");
        assert_eq!(
            vault::file::read(&vault_path(kit.root())).unwrap(),
            old_vault,
            "{label}: no vault byte moved"
        );
        assert_eq!(state_bytes(kit), old_states, "{label}: no cache moved");
        // The store key never changed, and a key the stopped run showed — where it showed
        // one — opens nothing. The listed Hello slot is still live: nothing was handed
        // over, by id or by record.
        assert_caches(kit, label, old_key, &[], None);
        if replaced {
            assert!(
                kit.open(recovery_secret(shown)).is_err(),
                "{label}: a key the stopped run showed opens nothing"
            );
        }
        assert_hello(kit, label, vec![], vec![]);
        assert!(
            kit.header().slots.iter().any(|s| s.id == HELLO_SLOT),
            "{label}: the listed Hello slot is live, never handed over"
        );
    } else if last {
        // The change is already complete: the finish is the locked store's recovery plan,
        // it starts no new rotation, and refusing it writes no byte of anything.
        assert_eq!(plan.payload.from(), SecretsMode::Locked, "{label}");
        assert_eq!(plan.payload.proposed(), None, "{label}");
        assert!(
            plan.title
                .starts_with("Finish the interrupted key change of"),
            "{label}: {}",
            plan.title
        );
        let err = run_finish(kit, plan, opener).unwrap_err();
        let text = err.to_string();
        assert!(
            text.contains("retires no store key") && text.contains("nothing was written"),
            "{label}: the already-complete store, said truthfully: {text}"
        );
        assert_eq!(
            kit.store_file(),
            *stopped_file,
            "{label}: the marker untouched"
        );
        assert_eq!(
            vault::file::read(&vault_path(kit.root())).unwrap(),
            stopped_vault,
            "{label}: no new rotation, no vault byte moved"
        );
        assert_eq!(
            state_bytes(kit),
            stopped_states,
            "{label}: no cache touched"
        );
    } else {
        let done = run_finish(kit, plan, opener)
            .unwrap_or_else(|e| panic!("{label}: the finish failed: {e:?}"));
        assert_eq!(done.what, FinishWhat::Finished, "{label}");
        assert_eq!(done.vault_id, new_id, "{label}: never another generation");
        assert_eq!(done.caches_resealed, finish_resealed(cut), "{label}");
        assert_eq!(
            done.orphans.len(),
            usize::from(matches!(
                cut,
                FaultPoint::AfterVaultRotated
                    | FaultPoint::AfterRotatedVerified
                    | FaultPoint::AfterCachesRekeyed(_)
            )),
            "{label}: the orphan folder, named where the finish re-sealed it"
        );
        for line in &done.orphans {
            assert!(line.contains("archive"), "{label}: {}", line);
        }
        assert!(
            done.caches_left.is_empty() && done.set_aside.is_empty(),
            "{label}: {:?}",
            (done.caches_left, done.set_aside)
        );
        assert_eq!(done.opened_with.kind, want_kind, "{label}");
        assert_finished_store(kit, ending, cut, label, recovery, shown, new_id, old_key);
    }
}

/// The `lock off` ending: the plan's start, the run to files, and the persisted bytes —
/// the vault gone, the token in clear, every cache under the shared key and under neither
/// store key — per cut.
#[allow(clippy::too_many_arguments)]
fn off_ending(
    kit: &Kit,
    cut: FaultPoint,
    label: &str,
    recovery: &str,
    new_id: &str,
    old_key: &Identity,
    retiring_key: Option<Identity>,
    last: bool,
) {
    // A home of the off's own: the shared age key lands in the cell's temp dir.
    let off = kit
        .ctx
        .clone()
        .with_home_dir(Some(kit._dir.path().join("home")));
    // The store key the vault holds now, captured before the run deletes it.
    let vault_key = kit
        .open(recovery_secret(recovery))
        .unwrap_or_else(|e| panic!("{label}: the recovery key does not open: {e:?}"))
        .payload()
        .age_identity()
        .unwrap();
    let plan =
        plan_off(&off).unwrap_or_else(|e| panic!("{label}: `lock off` refused to plan: {e:?}"));
    match plan.payload.start() {
        LockOffStart::Rotate { to, .. } if !last => {
            assert_eq!(to.to_string(), new_id, "{label}");
            assert!(plan.payload.needs_secret(), "{label}");
        }
        LockOffStart::Unlock {
            from: SecretsMode::Locked,
            ..
        } if last => {}
        other => panic!("{label}: {other:?}"),
    }
    let done = run_off(&off, recovery);
    // The store is whole in files: no vault — so no store key opens anything — the token
    // in clear, every cache under the shared key.
    assert!(
        !off.config_root().join(VAULT_FILE).exists(),
        "{label}: the vault is gone"
    );
    assert_eq!(kit.store_file().secrets, SecretsMode::Files, "{label}");
    assert_eq!(done.caches_resealed, 4, "{label}: every cache back");
    assert!(
        done.caches_dropped.is_empty() && done.set_aside.is_empty(),
        "{label}: {:?}",
        (done.caches_dropped, done.set_aside)
    );
    assert_eq!(done.orphans.len(), 1, "{label}: the orphan folder, named");
    assert!(
        done.orphans[0].contains("archive"),
        "{label}: {}",
        done.orphans[0]
    );
    let crate::secrets::transfer::Credentials::Clear(token) =
        credentials(&off.store(), "prod").unwrap()
    else {
        panic!("{label}: prod's token is in clear")
    };
    assert_eq!(token.expose(), TOKEN, "{label}");
    let shared = cli_core::secrets::load_identity(off.age_key_path())
        .unwrap()
        .unwrap_or_else(|| panic!("{label}: the shared age key is on disk"));
    // No store key the deleted vault held opens a cache now.
    let mut fails: Vec<&Identity> = vec![&vault_key, old_key];
    if let Some(retiring) = &retiring_key {
        fails.push(retiring);
    }
    for (folder, secret, plain) in SEEDED {
        let h = kit.hetzner(folder);
        let armored = cache(&h, secret);
        assert_eq!(
            decrypt_with_identity_reason(armored, &shared)
                .ok()
                .as_deref(),
            Some(plain),
            "{label}: {folder} {secret:?} under the shared key"
        );
        for key in &fails {
            assert!(
                decrypt_with_identity_reason(armored, key).is_err(),
                "{label}: {folder} {secret:?} under a store key of the deleted vault"
            );
        }
    }
    // The hand-overs, by cut: by id while `store.yaml` listed the dropped slot and the
    // vault no longer holds it (cuts 2–8); at the first cut the slot is live in the vault
    // the run takes to files, so it is never handed by id — D.4a's own goodbye at the
    // vault's deletion says it, after the unlocking marker cleared the list; at cut 8 the
    // crashed run had already handed the key over (record API) before dying, and the off
    // says goodbye by id all the same — nothing durable recorded the first hand-over; at
    // the last cut the change was complete, the off was the ordinary one, and the vault
    // held no Hello slot left to say goodbye to.
    match cut {
        FaultPoint::AfterStoreFileRotating => {
            assert_hello(kit, label, vec![], vec![(HELLO_SLOT.to_string(), false)]);
        }
        FaultPoint::AfterHelloKeysHandedOver => assert_hello(
            kit,
            label,
            vec![(HELLO_SLOT.to_string(), true)],
            vec![(HELLO_SLOT.to_string(), true)],
        ),
        FaultPoint::AfterRotated => {
            assert_hello(kit, label, vec![], vec![(HELLO_SLOT.to_string(), true)])
        }
        _ => assert_hello(kit, label, vec![(HELLO_SLOT.to_string(), true)], vec![]),
    }
    assert_eq!(
        done.hello_keys.len(),
        usize::from(!last),
        "{label}: the hand-overs the off itself reported"
    );
}

/// `ctx`'s vault on disk opened with `secret`, as a client opens it for its ending.
fn open_with(ctx: &Context, secret: SlotInput) -> OpenedVault {
    let file = read_store_file(ctx.config_root()).unwrap().unwrap();
    open_at(
        ctx.config_root(),
        file.id.as_ref().unwrap(),
        secret,
        &KdfPolicy::INSECURE_FAST,
    )
    .unwrap()
}

/// A finish through the client's own three steps: the plan, the vault opened with one
/// fresh slot secret in this process, the execute.
fn run_finish(
    kit: &Kit,
    plan: Plan<FinishRotatePayload>,
    secret: SlotInput,
) -> CoreResult<KeyChangeFinished> {
    let opened = open_with(&kit.ctx, secret);
    match execute_finish_rotate(
        &kit.ctx,
        plan,
        opened,
        &NullReporter,
        &CancellationToken::new(),
    )? {
        Outcome::Completed { result } => Ok(result),
        other => panic!("{other:?}"),
    }
}

/// A `lock off` through the client's own three steps.
fn run_off(ctx: &Context, secret: &str) -> LockedOff {
    let plan = plan_off(ctx).unwrap();
    let opened = plan
        .payload
        .needs_secret()
        .then(|| open_with(ctx, SlotInput::from_input(SecretString::new(secret), None)));
    match execute_off(ctx, plan, opened, &NullReporter, &CancellationToken::new()).unwrap() {
        Outcome::Completed { result } => result,
        other => panic!("{other:?}"),
    }
}
