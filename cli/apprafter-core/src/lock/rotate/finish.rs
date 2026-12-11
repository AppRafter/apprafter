// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! Finishing an interrupted key change (WI-502 Task 3, WI-1008; ADR 0069 §7, §11; D.4b
//! overview §5.4, B63, B84): on a store whose `store.yaml` still reads `secrets: rotating`
//! — or whose vault still retires a store key behind a `locked` file (§4.5, F13) — the
//! change is completed with the established forward steps (R3's re-seal, R4's retire, R4b,
//! R5's marker) on the vault that is actually on disk, never a second protocol and never
//! another generation: no id is minted, no slot re-made, no key drawn that the interrupted
//! run did not draw.
//!
//! Two phases, like every flow: a read-only plan ([`plan_finish_rotate`]) that asks no
//! secret, then [`execute_finish_rotate`] under the store's write lock, taken without
//! waiting (B84 c): a key change another process is running right now is answered typed
//! `key_change_running` while its holder still holds, and never waited out. The opener is
//! a fresh secret of the vault on disk, opened in this process (`lock::open_at` — never a
//! holder's key, B19). Under the lock the run re-reads the store file and re-opens the
//! vault with the opener's data key, and the opened payload decides (§5.4):
//!
//! - the vault retires a store key → the steps resume forward: on a `locked` store the
//!   forward path's own R1 marker (`secrets: rotating`, durable) comes first, then R3
//!   re-encrypts every cache still under the retiring key, R4 retires it, R4b hands over
//!   the Windows Hello keys of the slots the change dropped — only ids the authenticated
//!   vault no longer holds — and R5 marks `locked`;
//! - it retires none, and it is the vault `rotating_to` names → R3 and R4 had run: only
//!   the Windows Hello hand-over and the marker were missing, and only they are done;
//! - it retires none, and it is not the proposed one → the proposed keys were never
//!   written (a crash after R1, or a back-out that failed its own write): `store.yaml` goes
//!   back to `locked` over the vault on disk, and the outcome says `not_written` — never
//!   `finished`;
//! - a planned finish overtaken by another finisher (`store.yaml` already `locked` under
//!   the lock) writes nothing and says so.
//!
//! A step that fails leaves the change exactly as finishable as it was
//! (`key_change_stopped`, the forward path's own durability), and every refusal names the
//! exact observed state. Nothing here prompts or calls the OS; a key change another
//! process is running right now is not an interrupted one (B84 c, WI-1005): its write lock
//! is probed without waiting, and the probe's own refusals pass through as themselves.

use std::path::Path;

use serde::Serialize;

use super::faults::{self, FaultPoint};
use super::{
    back_out, mark, misused, plan_rotate, reseal_all, retire, retire_failed, slot_infos, stopped,
    unfinished, RotateKind, RotatePayload, Run, SlotRef,
};
use crate::context::Context;
use crate::error::{CoreError, CoreResult};
use crate::lock::facts::{HelloKeys, SlotFacts};
use crate::lock::kdf_policy;
use crate::lock::off::HelloKeyGone;
use crate::lock::on::{change, title, vault_err, DroppedCache};
use crate::lock::open::OpenedVault;
use crate::lock::reseal::{orphan_line, set_aside_line};
use crate::lock::slots::{cancelled, incomplete, key_change_refusal};
use crate::op::{ChangeAction, Outcome, Plan, PlanClass};
use crate::report::{Event, Reporter};
use crate::secrets::{
    read_store_file, read_vault, vault_id_on_disk, vault_path, LockSlotKind, Rotation, SecretsMode,
    SlotInfo, StoreFile, StoreId, STORE_FILE,
};
use crate::vault::{SlotId, VaultFile, VaultHeader, VaultId};
use crate::CancellationToken;
use cli_core::{CliError, KeyChangeLeft, LockPhase, VaultProblem};

/// What [`execute_finish_rotate`] carries out. It never crosses IPC (`Plan::payload`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FinishRotatePayload {
    id: StoreId,
    /// The state the plan read: `Rotating` — an interrupted key change — or `Locked`, the
    /// recovery of a store whose vault still retires a key behind a `locked` file (§4.5,
    /// F13).
    from: SecretsMode,
    /// The vault the interrupted change proposed (`rotating_to`), when the plan read
    /// `rotating`.
    to: Option<VaultId>,
    /// The vault id on disk as the plan read it, keylessly and unauthenticated (B8): the
    /// plan's words compare it with [`FinishRotatePayload::proposed`], and the run decides
    /// from the opened vault under the lock.
    on_disk: Option<VaultId>,
    /// The Windows Hello slots the interrupted change dropped (`hello_drop`), whose keys
    /// on this computer are handed to the client (R4b, B84 a).
    hello_drop: Vec<SlotId>,
}

impl FinishRotatePayload {
    /// The store whose key change is finished.
    pub fn store_id(&self) -> &StoreId {
        &self.id
    }

    /// The state the plan read: `rotating`, or `locked` for the §4.5 recovery.
    pub fn from(&self) -> SecretsMode {
        self.from
    }

    /// The vault the interrupted change proposed, when the plan read `rotating`.
    pub fn proposed(&self) -> Option<VaultId> {
        self.to
    }

    /// The vault id on disk as the plan read it (B8, unauthenticated).
    pub fn on_disk(&self) -> Option<VaultId> {
        self.on_disk
    }

    /// How many Windows Hello keys this computer hands over (R4b).
    pub fn hello_drop(&self) -> usize {
        self.hello_drop.len()
    }
}

/// What a run of the finish did, named honestly on the wire: `finished` completes the
/// interrupted change; `not_written` says the proposed keys were never written and the
/// store went back as it was; `already_finished` writes nothing — another finisher
/// completed the change after this one planned.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum FinishWhat {
    Finished,
    NotWritten,
    AlreadyFinished,
    /// The planned change was backed out by another run before this one locked: the
    /// proposed keys were never written and the store's own vault survived. This run
    /// wrote nothing, and reports the vault that survives — never the proposed id.
    AlreadyBackedOut,
}

/// What a finish of an interrupted key change did. `Serialize` for the desktop's flow (its
/// TypeScript export is d4b-c4's); the CLI words it (d4b-e2).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct KeyChangeFinished {
    pub store: String,
    pub store_id: String,
    pub what: FinishWhat,
    /// The vault on disk this run left, 32 hex characters.
    pub vault_id: String,
    /// The slot whose fresh secret opened it (B60).
    pub opened_with: SlotRef,
    pub caches_resealed: u32,
    /// Caches no key of the change opened, or kubeconfigs in clear: left as they were,
    /// each named (B85).
    pub caches_left: Vec<DroppedCache>,
    /// B85's line for each state folder of no target the finish re-sealed.
    pub orphans: Vec<String>,
    /// B79's line for each state file that did not parse, renamed aside.
    pub set_aside: Vec<String>,
    /// This computer's Windows Hello keys of the dropped slots, handed to the client
    /// (R4b).
    pub hello_keys: Vec<HelloKeyGone>,
}

/// The plan of a finish (read-only; ADR 0069 §11's Bounded class): it asks no secret and
/// derives nothing. Refused before anything is asked: a store in files, or with no
/// `store.yaml` — nothing locked to finish; one whose `lock on` or `lock off` was
/// interrupted instead — `lock_incomplete`, those flows' own refusals; a `rotating` store
/// whose key change another process is running right now — the store's write lock probed
/// without waiting (B84 c, WI-1005), the probe's own refusals passing through as
/// themselves; and a vault file that cannot be read for its id (B8), or is gone. On a
/// `rotating` store the plan's words compare the vault id on disk with the one
/// `rotating_to` names; whether the vault still retires the previous store key only the
/// opened payload tells, under the lock (§5.4).
pub fn plan_finish_rotate(ctx: &Context) -> CoreResult<Plan<FinishRotatePayload>> {
    let root = ctx.config_root();
    let store = ctx.store();
    let Some(file) = read_store_file(root)? else {
        return Err(nothing_locked(root));
    };
    if file.secrets == SecretsMode::Files {
        return Err(nothing_locked(root));
    }
    // WI-475, as every flow's plan: a store another account can change is refused before
    // its secret would be asked.
    cli_core::store_privacy::ensure_private(&store)?;
    let targets = cli_core::list_target_names(&store)?;
    let id = file.id.clone().ok_or_else(|| {
        CoreError::Cli(CliError::StoreFileUnreadable {
            path: root.join(STORE_FILE),
            detail: "it names no id".to_string(),
        })
    })?;
    match file.secrets {
        // Those are `lock on`'s and `lock off`'s interrupted states, not a key change's:
        // their own flows finish them (d4b-c2b keeps them distinct).
        SecretsMode::Locking => Err(incomplete(root, LockPhase::Locking)),
        SecretsMode::Unlocking => Err(incomplete(root, LockPhase::Unlocking)),
        SecretsMode::Files => unreachable!("refused above"),
        SecretsMode::Rotating => {
            let refusal = key_change_refusal(&store);
            if !matches!(
                refusal,
                CliError::LockIncomplete {
                    phase: LockPhase::Rotating,
                    ..
                }
            ) {
                // A key change another process is running, or the probe's own refusal —
                // neither is an interrupted key change to plan a finish over.
                return Err(CoreError::Cli(refusal));
            }
            let rotation = file.rotation.clone().ok_or_else(|| {
                CoreError::Cli(CliError::StoreFileUnreadable {
                    path: root.join(STORE_FILE),
                    detail: "it says `secrets: rotating` and names no key change".to_string(),
                })
            })?;
            let on_disk = match vault_id_on_disk(root).map_err(CoreError::Cli)? {
                Some(id) => id,
                None => {
                    return Err(CoreError::Cli(CliError::VaultUnreadable {
                        path: vault_path(root),
                        problem: VaultProblem::Missing,
                        detail: "`store.yaml` says a key change was under way, and there is \
                                 no vault on disk to finish or to put back"
                            .to_string(),
                    }))
                }
            };
            let mut changes = Vec::new();
            let lead = if on_disk == rotation.to {
                changes.push(change(
                    "Vault",
                    "the vault on disk",
                    ChangeAction::Keep,
                    "the one the key change wrote: nothing in it is re-made, and no key is \
                     minted",
                ));
                changes.push(change(
                    "Cache",
                    "cached secrets",
                    ChangeAction::Update,
                    "any still sealed to the store key the change retires are re-encrypted \
                     to the new one",
                ));
                if !rotation.hello_drop.is_empty() {
                    changes.push(change(
                        "HelloKeys",
                        "Windows Hello",
                        ChangeAction::Update,
                        "this computer's keys of the ways in the change dropped, handed to \
                         you to delete",
                    ));
                }
                changes.push(change(
                    "StoreFile",
                    STORE_FILE,
                    ChangeAction::Update,
                    "`secrets: locked`: the interrupted key change marked done",
                ));
                "Finish the interrupted key change of"
            } else {
                changes.push(change(
                    "Vault",
                    "the vault on disk",
                    ChangeAction::Keep,
                    "not the one the key change proposed: its proposed keys were never \
                     written",
                ));
                changes.push(change(
                    "StoreFile",
                    STORE_FILE,
                    ChangeAction::Update,
                    "back to `secrets: locked` over the vault on disk, whose slots it \
                     mirrors",
                ));
                "Put back the lock state of"
            };
            Ok(Plan {
                class: PlanClass::Bounded,
                title: title(lead, root, &targets),
                changes,
                payload: FinishRotatePayload {
                    id,
                    from: SecretsMode::Rotating,
                    to: Some(rotation.to),
                    on_disk: Some(on_disk),
                    hello_drop: rotation.hello_drop,
                },
            })
        }
        // §4.5, F13: a `locked` store whose vault still retires the previous store key is
        // an unfinished key change; only the opened payload tells, under the lock — a
        // vault that retires none has nothing to finish, and the run says so without
        // writing.
        SecretsMode::Locked => Ok(Plan {
            class: PlanClass::Bounded,
            title: title("Finish the interrupted key change of", root, &targets),
            changes: vec![
                change(
                    "Vault",
                    "the vault on disk",
                    ChangeAction::Keep,
                    "nothing in it is re-made, and no key is minted; a vault that retires \
                     no store key has nothing to finish",
                ),
                change(
                    "Cache",
                    "cached secrets",
                    ChangeAction::Update,
                    "any still sealed to the store key the vault retires are re-encrypted \
                     to its current one",
                ),
                change(
                    "StoreFile",
                    STORE_FILE,
                    ChangeAction::Update,
                    "`secrets: rotating` while the caches are re-encrypted and the retiring \
                     key leaves the vault, then `secrets: locked`: the interrupted key \
                     change marked done",
                ),
            ],
            payload: FinishRotatePayload {
                id,
                from: SecretsMode::Locked,
                to: None,
                on_disk: vault_id_on_disk(root).map_err(CoreError::Cli)?,
                hello_drop: Vec::new(),
            },
        }),
    }
}

/// The plan a key-change command runs, routed by the store's own state (ADR 0069 §7): on
/// a `locked` store, `kind`'s new rotation starts — `plan_rotate`'s own plan, fates and
/// minted ids and all; on a `rotating` store whose change was interrupted — its write
/// lock free, B84 c — that change is finished, never minted again (`plan_finish_rotate`).
/// A key change another process is running is `key_change_running` here too, asked for no
/// key; every other refusal is the underlying plan's own, passed through. The payloads
/// never cross IPC; each arm executes with its own plan (`execute_rotate`,
/// `execute_finish_rotate`). A `locked` store whose vault retires a key behind the file
/// (§4.5) reads as `locked` here and is refused at the questions — `plan_finish_rotate`
/// is its reentry, as the refusal says.
#[derive(Debug)]
pub enum KeyChangePlan {
    /// `kind`'s new rotation of a `locked` store.
    Start(Plan<RotatePayload>),
    /// The interrupted change of a `rotating` store, completed as it is.
    Finish(Plan<FinishRotatePayload>),
}

/// Routes one key-change command (`kind`) to its plan (module docs).
pub fn plan_key_change(
    ctx: &Context,
    kind: RotateKind,
    facts: &dyn SlotFacts,
) -> CoreResult<KeyChangePlan> {
    match plan_rotate(ctx, kind, facts) {
        Ok(plan) => Ok(KeyChangePlan::Start(plan)),
        Err(CoreError::Cli(CliError::LockIncomplete {
            phase: LockPhase::Rotating,
            ..
        })) => Ok(KeyChangePlan::Finish(plan_finish_rotate(ctx)?)),
        Err(e) => Err(e),
    }
}

/// Carries out a finish plan (module docs): `opened` is the vault on disk opened with one
/// fresh slot secret in this process (`lock::open_at`). Everything it decides it decides
/// again under the store's held lock, from the file and the vault as they are there; a
/// step that fails leaves the change as finishable as it was.
pub fn execute_finish_rotate(
    ctx: &Context,
    plan: Plan<FinishRotatePayload>,
    opened: OpenedVault,
    reporter: &dyn Reporter,
    cancel: &CancellationToken,
) -> CoreResult<Outcome<KeyChangeFinished>> {
    if cancel.is_cancelled() {
        return Ok(cancelled());
    }
    let payload = plan.payload;
    let root = ctx.config_root();
    let store = ctx.store();
    // The standard flow's fence before any work (T23), as execute_rotate's: a key change's
    // finish derives under the store's key settings and runs only where this build permits
    // them.
    super::super::permit(ctx)?;
    // B84 c, after planning too: on a store that reads `rotating`, a write lock another
    // process holds is a key change running right now — never an interrupted one to
    // finish. The lock is taken without waiting, one attempt, and the two refusals stay
    // distinct: `Ok(None)` is a holder (contended); `Ok(Some(_))` holding nothing is a
    // filesystem that gives no locks — `vault_needs_write_lock` on a `rotating` store
    // too, never a key change running (B84 c's probe answers that question separately).
    // No write happens unless this process holds the lock, and no outcome waits for a
    // holder's release. A `locked` store's holder is some other writer in flight.
    let held =
        match cli_core::StoreLock::try_exclusive_for(&store, std::time::Duration::ZERO, |_| {}) {
            Ok(Some(held)) if held.is_held() => held,
            Ok(Some(_)) => {
                return Err(CoreError::Cli(CliError::VaultNeedsWriteLock {
                    store: root.to_path_buf(),
                }))
            }
            Ok(None) => {
                return Err(CoreError::Cli(if payload.from == SecretsMode::Rotating {
                    CliError::KeyChangeRunning {
                        store: store.root().to_path_buf(),
                    }
                } else {
                    CliError::VaultNeedsWriteLock {
                        store: root.to_path_buf(),
                    }
                }))
            }
            Err(e) => return Err(CoreError::Cli(e)),
        };
    if cancel.is_cancelled() {
        return Ok(cancelled());
    }
    let writer = ctx.vault_access().writer();
    let policy = kdf_policy(ctx);
    // Under the lock, the store file and the vault on disk decide — never what the plan
    // read (B19): another finisher may have completed the change in between.
    let Some(file) = read_store_file(root)? else {
        return Err(store_changed(root, payload.from, SecretsMode::Files));
    };
    if file.id.as_ref() != Some(&payload.id) {
        return Err(store_changed(root, payload.from, file.secrets));
    }
    if let SecretsMode::Rotating = payload.from {
        // Overtaken: another finisher marked the store `locked` after this one planned.
        // Nothing is this run's to write — and what it reports is the vault that
        // survives on disk, never the proposed id of a change that never landed.
        if file.secrets == SecretsMode::Locked {
            let to = payload
                .to
                .ok_or_else(|| misused("a rotating key change's finish names no target vault"))?;
            let on_disk = vault_id_on_disk(root).map_err(CoreError::Cli)?;
            let Some(on_disk) = on_disk else {
                return Err(CoreError::Cli(CliError::VaultUnreadable {
                    path: vault_path(root),
                    problem: VaultProblem::Missing,
                    detail: "`store.yaml` says the store is locked, and there is no vault \
                             on disk"
                        .to_string(),
                }));
            };
            // The generation on disk decides, against the two ids this plan knows: the
            // proposed vault (`to`) — another finisher completed the change; the vault
            // the plan saw on disk (`on_disk`) — the store's own vault, and the change
            // was put back. Anything else is a later generation this finish never saw —
            // the change completed and a further rotation finished too, or the disk moved
            // another way — and is never read as either outcome: the neutral refusal says
            // the store changed under this plan, and nothing was written.
            let what = if on_disk == to {
                FinishWhat::AlreadyFinished
            } else if payload.on_disk == Some(on_disk) {
                FinishWhat::AlreadyBackedOut
            } else {
                return Err(store_changed(root, payload.from, file.secrets));
            };
            return Ok(Outcome::Completed {
                result: KeyChangeFinished {
                    store: root.display().to_string(),
                    store_id: payload.id.to_string(),
                    what,
                    vault_id: on_disk.to_string(),
                    opened_with: opened.opened_with().clone(),
                    caches_resealed: 0,
                    caches_left: Vec::new(),
                    orphans: Vec::new(),
                    set_aside: Vec::new(),
                    hello_keys: Vec::new(),
                },
            });
        }
    }
    if file.secrets != payload.from {
        return Err(store_changed(root, payload.from, file.secrets));
    }
    // The vault on disk, opened with the opener's data key: a parse failure is the vault's
    // own refusal; a vault that will not open with the opener's key was replaced since —
    // `store_changed`, nothing written.
    let disk = read_vault(&store, &payload.id)?;
    let parsed = VaultFile::parse(&disk).map_err(|e| vault_err(root, e))?;
    let current = parsed
        .open_with_key(&opened.key, opened.vault_id)
        .map_err(|_| store_changed(root, payload.from, file.secrets))?;
    let retiring = current
        .payload()
        .retiring_identity()
        .map_err(|e| vault_err(root, e))?;
    // The forward steps, the faults they had, under this lock.
    let run = Run {
        ctx,
        root,
        store: &store,
        held: &held,
        id: &payload.id,
        before: &file,
        old: current.header(),
        new_vault: current.header().vault_id,
        policy,
        current: &current,
        writer: &writer,
    };
    if let SecretsMode::Rotating = payload.from {
        let to = payload
            .to
            .ok_or_else(|| misused("a rotating key change's finish names no target vault"))?;
        match &file.rotation {
            Some(rotation) if rotation.to == to => {}
            _ => {
                return Err(CoreError::Cli(CliError::Other(
                    "store.yaml no longer names the key change this finish planned; nothing \
                     was written"
                        .to_string(),
                )))
            }
        }
        if current.header().vault_id != to {
            // The vault on disk is not the one the change proposed.
            if retiring.is_some() {
                return Err(CoreError::Cli(CliError::Other(format!(
                    "the vault on disk ({}) is neither the one the interrupted key change \
                     proposed ({to}) nor a finished one: this finish would vouch for \
                     neither, so nothing was written",
                    current.header().vault_id
                ))));
            }
            // The vault that was never replaced is the one `store.yaml`'s slot list still
            // mirrors (B42): anything else is refused, never blessed.
            if !same_mirror(&file.slots, current.header()) {
                return Err(CoreError::Cli(CliError::Other(format!(
                    "the vault on disk ({}) is not the one the interrupted key change \
                     proposed ({to}), and `store.yaml` does not mirror it either: this \
                     finish would vouch for neither, so nothing was written",
                    current.header().vault_id
                ))));
            }
            // The proposed keys were never written: only `store.yaml` was left saying
            // `rotating` over the store's own vault (B84 b's crash after R1, or a back-out
            // that failed its own write). Put it back, and say not written — never
            // finished.
            if let Err(cause) = back_out(&run) {
                return Err(stopped(
                    &run,
                    KeyChangeLeft::BackOutFailed,
                    &format!("putting the lock state back failed: {cause}"),
                ));
            }
            return Ok(Outcome::Completed {
                result: KeyChangeFinished {
                    store: root.display().to_string(),
                    store_id: payload.id.to_string(),
                    what: FinishWhat::NotWritten,
                    vault_id: current.header().vault_id.to_string(),
                    opened_with: opened.opened_with().clone(),
                    caches_resealed: 0,
                    caches_left: Vec::new(),
                    orphans: Vec::new(),
                    set_aside: Vec::new(),
                    hello_keys: Vec::new(),
                },
            });
        }
    }
    // The drop list as the store file reads under this lock (B84 a) — never the plan's
    // copy: the finish hands over what the store says now. On a `locked` store there is
    // none until this run's own marker writes it, empty.
    let hello_drop: &[SlotId] = file
        .rotation
        .as_ref()
        .map(|rotation| rotation.hello_drop.as_slice())
        .unwrap_or(&[]);
    if retiring.is_some() {
        // §5.4, forward: the vault on disk is the change's own and still retires the
        // previous store key. On a `locked` store the forward path's own R1 marker comes
        // first (B63): `secrets: rotating`, durable and the root synced before any cache
        // moves, so every reader refuses a change mid-flight and a crash here leaves
        // exactly the state the rotating protocol describes — `rotating_to` naming the
        // vault on disk, still finishable. A `rotating` store carries the marker of the
        // interrupted run already.
        let marked = payload.from == SecretsMode::Locked;
        let (first, total) = if marked { (2, 5) } else { (1, 4) };
        if marked {
            stage(reporter, 1, total, "Marking the interrupted key change");
            let rotating = StoreFile {
                secrets: SecretsMode::Rotating,
                rotation: Some(Rotation {
                    to: current.header().vault_id,
                    hello_drop: Vec::new(),
                }),
                ..file.clone()
            };
            mark(&run, &rotating).map_err(|cause| unfinished(&run, cause))?;
            faults::hit(ctx, FaultPoint::AfterStoreFileRotating)?;
        }
        stage(
            reporter,
            first,
            total,
            "Re-encrypting the cached secrets left",
        );
        let resealed = reseal_all(&run, &current, disk).map_err(|cause| unfinished(&run, cause))?;
        stage(
            reporter,
            first + 1,
            total,
            "Retiring the store key the change replaced",
        );
        let retired = retire(&run, &current, &writer)
            .map_err(|cause| retire_failed(&run, &current, cause))?;
        faults::hit(ctx, FaultPoint::AfterRetiringDropped)?;
        stage(
            reporter,
            first + 2,
            total,
            "Handing over the Windows Hello keys dropped",
        );
        let hello_keys = hand_over_by_id(ctx, &payload.id, hello_drop, retired.header());
        faults::hit(ctx, FaultPoint::AfterHelloKeysHandedOver)?;
        stage(reporter, first + 3, total, "Finishing");
        let locked = StoreFile {
            secrets: SecretsMode::Locked,
            rotation: None,
            slots: slot_infos(retired.header()),
            ..file.clone()
        };
        mark(&run, &locked).map_err(|cause| unfinished(&run, cause))?;
        faults::hit(ctx, FaultPoint::AfterRotated)?;
        return Ok(Outcome::Completed {
            result: KeyChangeFinished {
                store: root.display().to_string(),
                store_id: payload.id.to_string(),
                what: FinishWhat::Finished,
                vault_id: retired.header().vault_id.to_string(),
                opened_with: opened.opened_with().clone(),
                caches_resealed: resealed.resealed,
                caches_left: resealed.left,
                orphans: resealed
                    .orphans
                    .iter()
                    .map(|path| orphan_line(path.as_path()))
                    .collect(),
                set_aside: resealed.set_aside.iter().map(set_aside_line).collect(),
                hello_keys,
            },
        });
    }
    if let SecretsMode::Rotating = payload.from {
        // §5.4, the marker: the vault on disk is the proposed one and retires nothing —
        // R3 and R4 had run; only the Windows Hello hand-over and `locked` were missing.
        stage(
            reporter,
            1,
            2,
            "Handing over the Windows Hello keys dropped",
        );
        let hello_keys = hand_over_by_id(ctx, &payload.id, hello_drop, current.header());
        faults::hit(ctx, FaultPoint::AfterHelloKeysHandedOver)?;
        stage(reporter, 2, 2, "Finishing");
        let locked = StoreFile {
            secrets: SecretsMode::Locked,
            rotation: None,
            slots: slot_infos(current.header()),
            ..file.clone()
        };
        mark(&run, &locked).map_err(|cause| unfinished(&run, cause))?;
        faults::hit(ctx, FaultPoint::AfterRotated)?;
        return Ok(Outcome::Completed {
            result: KeyChangeFinished {
                store: root.display().to_string(),
                store_id: payload.id.to_string(),
                what: FinishWhat::Finished,
                vault_id: current.header().vault_id.to_string(),
                opened_with: opened.opened_with().clone(),
                caches_resealed: 0,
                caches_left: Vec::new(),
                orphans: Vec::new(),
                set_aside: Vec::new(),
                hello_keys,
            },
        });
    }
    // A `locked` store whose vault retires nothing: no unfinished key change here.
    Err(no_unfinished_change(root))
}

/// R4b on a finish (B84 a, B25): this computer's Windows Hello key of each slot the
/// interrupted change dropped, handed to the client before `store.yaml` forgets them. A
/// listed id the authenticated vault on disk still holds is a live way in and is never
/// deleted (the forward path's own rule, by id). The rotated vault replaced the old
/// records, so the deletion is by id alone — `HelloKeys::delete_by_id`; no slot record is
/// invented here — and the key's name is the client's, from the id (d4b-w1). A client
/// without the native operation keeps the key, and the outcome says so; the label is the
/// display kind, the only name this run has for it.
fn hand_over_by_id(
    ctx: &Context,
    store_id: &StoreId,
    hello_drop: &[SlotId],
    now: &VaultHeader,
) -> Vec<HelloKeyGone> {
    hello_drop
        .iter()
        .filter(|dropped| now.slots.iter().all(|slot| slot.id != **dropped))
        .map(|id| HelloKeyGone {
            slot: id.to_string(),
            label: "Windows Hello".into(),
            deleted: HelloKeys::delete_by_id(&**ctx.hello_keys(), store_id, id),
        })
        .collect()
}

/// Whether `slots` — `store.yaml`'s display mirror (B42) — is `header`'s slot list: the
/// kinds and labels, in its order.
fn same_mirror(slots: &[SlotInfo], header: &VaultHeader) -> bool {
    slots.len() == header.slots.len()
        && slots.iter().zip(&header.slots).all(|(mirror, slot)| {
            mirror.kind == LockSlotKind::from(slot.kind) && mirror.label == slot.label
        })
}

fn store_changed(root: &Path, prepared: SecretsMode, now: SecretsMode) -> CoreError {
    CoreError::Cli(CliError::StoreChanged {
        store: root.to_path_buf(),
        prepared: prepared.into(),
        now: now.into(),
    })
}

/// A store in files, or with no `store.yaml`, has no key change to finish.
fn nothing_locked(root: &Path) -> CoreError {
    CoreError::Cli(CliError::UsageRefused {
        message: format!(
            "the target store at {} keeps no locked secrets, so it has no interrupted key \
             change to finish",
            root.display()
        ),
        help: "A store whose key change did not finish refuses every read and says so; \
               `apprafter lock on` protects a store that is in files."
            .to_string(),
    })
}

/// A `locked` store whose vault retires no store key: nothing unfinished.
fn no_unfinished_change(root: &Path) -> CoreError {
    CoreError::Cli(CliError::Other(format!(
        "the vault of the target store at {} retires no store key: there is no unfinished \
         key change here, and nothing was written",
        root.display()
    )))
}

fn stage(reporter: &dyn Reporter, index: u32, total: u32, what: &str) {
    reporter.report(Event::Stage {
        index,
        total,
        title: what.to_string(),
    });
}
