// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The tray's pure capability policy (WI-910, ADR 0073) — portable by
//! construction: no Linux probe types are imported here and nothing is
//! platform-gated. Every ask and every answer crosses this module as a
//! portable typed fact ([`PreflightFact`], [`ProofFact`]); the WI-896
//! Linux adapter converts the WI-904 probe's verdicts into facts, and the
//! Shell injects the dyn-compatible [`NativeSeam`] (`Arc<dyn NativeSeam>`,
//! ordinary boxed futures — no `async_trait`, no new dependency; defined
//! in [`crate::tray::policy_seam`], re-exported here).
//!
//! The accepted rules, verbatim. Ownership is explicit —
//! [`Ownership::PrimaryPending`] and [`Ownership::SecondInstance`] can
//! never spend the single spawn attempt nor obtain a check ticket, and a
//! missing watcher or host may be retried only *before* the spawn: once
//! the attempt is spent, no timeout, failure, close or shutdown ever
//! respawns. Each check ticket binds the controller's minted identity to
//! a unique request sequence and is consumed once — a foreign, obsolete,
//! superseded or replayed answer is rejected whole, and a proof is only
//! accepted in the eligible lifecycle state (confirmed primary, attempt
//! spent, not stopped) on the same era its ticket was minted in. Only a
//! fresh requested close check's proved fact delivers the opaque permit —
//! at most once per check, never from cached success — and immediate
//! same-generation validation is what the hide must call. Every current
//! negative or unknown proof, every loss, stop, ownership change and
//! unimplemented-platform fact invalidates proof, tickets and permits at
//! once, updates the published capability honestly, and demands the
//! window's reveal whenever a live tray was lost — after every fresh
//! recovery, never one-shot. A platform whose backend has not landed maps
//! to [`TrayCapability::Unknown`] with an honest reason, never
//! `Unsupported`: "not implemented" is not "impossible", and a proved
//! `Available` is a protocol proof, not a visual or focus certification.

use std::mem;
use std::sync::atomic::{AtomicU64, Ordering};

use apprafter_desktop_ipc::TrayCapability;

// The Shell-facing seam lives in its own module along the corrections'
// boundary — Shell-facing there, backend-internal here — and these
// re-exports keep every existing path (tests, the Shell, WI-896) stable.
pub use crate::tray::policy_seam::{CloseCheck, NativeSeam, UnimplementedSeam};

/// The fixed honest words each state publishes — sentences about the
/// session, the tray or the platform, never a raw error, path or datum
/// (the WI-898 wire contract for reasons).
const WORDS_LOST: &str = "the tray watcher was lost";
const WORDS_STOPPED: &str = "the tray was stopped";
const WORDS_STARTING: &str = "the tray is starting";
const WORDS_NO_WATCHER: &str = "no tray watcher answered in this session";
const WORDS_NO_HOST: &str = "no tray host is registered in this session";
const WORDS_WATCHER_GONE: &str = "the tray watcher is gone";
const WORDS_HOST_GONE: &str = "the tray host is gone";
const WORDS_ITEM_MISSING: &str = "the tray item did not prove registration";
const WORDS_OTHER_INSTANCE: &str = "another instance owns the tray";
const WORDS_OWNERSHIP_UNCONFIRMED: &str = "sole ownership of the tray is not confirmed yet";

/// The process-wide identity source: every [`Policy`] mints the next
/// value, so identities stay unique for the process's whole life and a
/// cross-controller ticket or permit can only fail.
static NEXT_CONTROLLER: AtomicU64 = AtomicU64::new(1);

/// One controller's identity, minted by its own [`Policy::new`] — never
/// caller-supplied, so two controllers cannot share one. Private:
/// nothing outside this module can forge, name or compare one.
#[derive(Debug, Clone, PartialEq, Eq)]
struct ControllerId(u64);

/// The permit to hide into a live tray: opaque, generation-bound, and
/// delivered only by a fresh requested close check's proved fact. A
/// holder may carry it, lose it or present it to validation — nothing
/// else: the fields are unreachable outside this module and even `Debug`
/// shows no insides, so neither the identity nor the generation leaks
/// through a log.
pub struct Permit {
    controller: ControllerId,
    generation: u64,
}

impl std::fmt::Debug for Permit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Permit")
    }
}

/// Which check a ticket authorizes: the coalesced availability refresh,
/// or the one fresh close check that alone can deliver a permit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CheckKind {
    Refresh,
    CloseCheck,
}

/// One check's authorization: the minting controller, a unique request
/// sequence and the check's kind. Move-only — a ticket cannot be
/// duplicated, so a replayed answer cannot even be handed back twice.
#[derive(Debug)]
pub struct Ticket {
    controller: ControllerId,
    sequence: u64,
    kind: CheckKind,
}

/// The policy's own record of the one outstanding check: its sequence,
/// kind and the era (generation) it was minted in. An answer from another
/// era is superseded, whatever its fact says.
struct PendingCheck {
    sequence: u64,
    kind: CheckKind,
    generation: u64,
}

/// Whose tray this controller owes: explicit, never inferred, and never
/// probed for (the constructor takes no probe and reads nothing).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ownership {
    /// This process should own the tray, but its sole ownership is not
    /// confirmed yet: no spawn attempt may be spent, no check ticket
    /// minted.
    PrimaryPending,
    /// The confirmed primary: the only state a spawn or a check may
    /// happen in.
    Primary,
    /// Another instance owns the tray: this one never probes, never
    /// spawns, never checks.
    SecondInstance,
}

/// The single spawn attempt's state, spent exactly once per lifetime.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Spawn {
    /// No KSNI service has been asked for yet.
    NotAttempted,
    /// The one attempt was made; no verdict on it respawns.
    AttemptSpent,
}

/// Whether a spawn may begin now: [`SpawnPermit::Granted`] spends the
/// attempt inside the same call, [`SpawnPermit::Retry`] spends nothing
/// (pre-spawn absence only), [`SpawnPermit::Denied`] never will.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpawnPermit {
    Granted,
    Retry,
    Denied,
}

/// The portable preflight fact (WI-896 converts the Linux probe's
/// verdict into this): what the session offered before the spawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PreflightFact {
    /// A watcher owns its name and reports a registered host.
    HostReady,
    /// The watcher's name has no owner right now.
    NoWatcher,
    /// A watcher owns its name but reports no registered host.
    NoHost,
    /// Neither absence nor availability may be claimed; the fixed words
    /// say why.
    Unknown {
        /// The honest fixed words for the inability to say.
        reason: &'static str,
    },
}

/// The portable registration fact (WI-896 converts the Linux probe's
/// post-spawn verdict into this): what the check observed about this
/// process's own item.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProofFact {
    /// The watcher plus this process's own registered item were proved.
    Proved,
    /// The watcher's name has no owner.
    NoWatcher,
    /// A watcher owns its name but reports no registered host.
    NoHost,
    /// Watcher and host are there, but the own item did not prove.
    ItemMissing,
    /// Neither proof nor absence may be claimed; the fixed words say why.
    Unknown {
        /// The honest fixed words for the inability to say.
        reason: &'static str,
    },
}

impl ProofFact {
    /// Whether the fact claims a proved registration.
    fn proved(self) -> bool {
        matches!(self, ProofFact::Proved)
    }
}

/// What a proof answer did: whether it was accepted as this controller's
/// current answer, and the opaque permit a fresh close check's proved
/// fact delivers — at most once, carried here and nowhere else.
#[derive(Debug)]
pub struct ProofReply {
    /// Accepted as current: the lifecycle was eligible and the ticket was
    /// the one outstanding, same-era authorization.
    pub accepted: bool,
    /// The close permit this fresh check delivered, if any.
    pub permit: Option<Permit>,
}

/// The one controller's whole capability state.
pub struct Policy {
    controller: ControllerId,
    generation: u64,
    ownership: Ownership,
    spawn: Spawn,
    stopped: bool,
    refresh_pending: bool,
    reveal_pending: bool,
    proof_generation: Option<u64>,
    pending_check: Option<PendingCheck>,
    next_sequence: u64,
    capability: TrayCapability,
}

impl Default for Policy {
    fn default() -> Self {
        Self::new()
    }
}

impl Policy {
    /// Builds the state, minting its own controller identity — no probe,
    /// no read, no clock, no caller-supplied name: the first honest
    /// capability is [`TrayCapability::Unknown`], "not checked", never an
    /// invented answer, and every construction is one distinct controller.
    pub fn new() -> Self {
        let controller = ControllerId(NEXT_CONTROLLER.fetch_add(1, Ordering::Relaxed));
        Self {
            controller,
            generation: 0,
            ownership: Ownership::PrimaryPending,
            spawn: Spawn::NotAttempted,
            stopped: false,
            refresh_pending: false,
            reveal_pending: false,
            proof_generation: None,
            pending_check: None,
            next_sequence: 0,
            capability: TrayCapability::Unknown { reason: None },
        }
    }

    /// Whether a current registration proof stands right now — the only
    /// truth availability has here, never the IPC cache's word.
    fn available(&self) -> bool {
        self.proof_generation == Some(self.generation)
    }

    /// Whether this controller may spawn or check at all: the confirmed
    /// primary, its attempt spent, never stopped.
    fn eligible(&self) -> bool {
        self.ownership == Ownership::Primary && self.spawn == Spawn::AttemptSpent && !self.stopped
    }

    /// Mints the one outstanding check's ticket and records its era.
    fn mint(&mut self, kind: CheckKind) -> Ticket {
        let sequence = self.next_sequence;
        self.next_sequence += 1;
        self.pending_check = Some(PendingCheck {
            sequence,
            kind,
            generation: self.generation,
        });
        Ticket {
            controller: self.controller.clone(),
            sequence,
            kind,
        }
    }

    /// Sets the confirmed ownership; any change invalidates proof, the
    /// outstanding check ticket and every permit at once, drops any
    /// retained refresh ask (an ineligible-era request must never
    /// bypass eligibility), updates the cached capability honestly for
    /// the new owner, and demands the reveal when a live tray was lost.
    pub fn set_ownership(&mut self, ownership: Ownership) {
        if ownership == self.ownership {
            return;
        }
        let was = self.available();
        self.ownership = ownership;
        self.generation += 1;
        self.proof_generation = None;
        self.pending_check = None;
        self.refresh_pending = false;
        if was {
            self.reveal_pending = true;
        }
        self.capability = match ownership {
            Ownership::SecondInstance => TrayCapability::Unavailable {
                reason: WORDS_OTHER_INSTANCE.into(),
            },
            Ownership::PrimaryPending => TrayCapability::Unknown {
                reason: Some(WORDS_OWNERSHIP_UNCONFIRMED.into()),
            },
            Ownership::Primary => self.capability.clone(),
        };
    }

    /// The current ownership.
    pub fn ownership(&self) -> Ownership {
        self.ownership
    }

    /// The single attempt's state.
    pub fn spawn(&self) -> Spawn {
        self.spawn
    }

    /// A non-blocking stop request, terminal: answered at once, and it
    /// invalidates proof, the outstanding ticket and every permit, drops
    /// retained asks, publishes its honest words, and no spawn or check
    /// is ever granted afterwards.
    pub fn stop_requested(&mut self) {
        let was = self.available();
        self.stopped = true;
        self.generation += 1;
        self.proof_generation = None;
        self.pending_check = None;
        self.refresh_pending = false;
        if was {
            self.reveal_pending = true;
        }
        self.capability = TrayCapability::Unavailable {
            reason: WORDS_STOPPED.into(),
        };
    }

    /// A refresh was asked for — the page's invalidation hint or the
    /// shell's own wish. Requests coalesce: many asks, one check.
    pub fn refresh_requested(&mut self) {
        self.refresh_pending = true;
    }

    /// Whether a coalesced refresh request is currently queued.
    pub fn has_refresh_pending(&self) -> bool {
        self.refresh_pending
    }

    /// The one ticket a coalesced refresh batch earns. Only the eligible
    /// lifecycle may check: a pending or second instance and a stopped
    /// controller get nothing, and a retained ask is consumed here so it
    /// can never bypass eligibility later. A refresh while another check
    /// is outstanding coalesces into that check: one check runs at a
    /// time, and the ask is consumed either way.
    pub fn take_refresh(&mut self) -> Option<Ticket> {
        let wanted = mem::take(&mut self.refresh_pending);
        if wanted && self.eligible() && self.pending_check.is_none() {
            Some(self.mint(CheckKind::Refresh))
        } else {
            None
        }
    }

    /// Requests the one fresh close check — the only path to a permit.
    /// Same eligibility as any check. It supersedes an outstanding
    /// ticket: the latest request is the only active one, and the older
    /// ticket's late answer is rejected by its sequence, so a check
    /// whose reply never came can wedge nothing.
    pub fn close_check_requested(&mut self) -> Option<Ticket> {
        if self.eligible() {
            Some(self.mint(CheckKind::CloseCheck))
        } else {
            None
        }
    }

    /// Decides the spawn from a portable preflight fact. Only the
    /// confirmed primary with its attempt unspent may be granted, and
    /// only on a host-ready fact; a missing watcher or host — or an
    /// unknown fact — may retry before the spawn, spending nothing.
    /// After the attempt, every ask is a plain denial, forever.
    pub fn admit_spawn(&mut self, fact: &PreflightFact) -> SpawnPermit {
        if self.ownership != Ownership::Primary || self.spawn == Spawn::AttemptSpent || self.stopped
        {
            return SpawnPermit::Denied;
        }
        match *fact {
            PreflightFact::HostReady => {
                self.spawn = Spawn::AttemptSpent;
                self.capability = TrayCapability::Unknown {
                    reason: Some(WORDS_STARTING.into()),
                };
                SpawnPermit::Granted
            }
            PreflightFact::NoWatcher => {
                self.capability = TrayCapability::Unavailable {
                    reason: WORDS_NO_WATCHER.into(),
                };
                SpawnPermit::Retry
            }
            PreflightFact::NoHost => {
                self.capability = TrayCapability::Unavailable {
                    reason: WORDS_NO_HOST.into(),
                };
                SpawnPermit::Retry
            }
            PreflightFact::Unknown { reason } => {
                self.capability = TrayCapability::Unknown {
                    reason: Some(reason.into()),
                };
                SpawnPermit::Retry
            }
        }
    }

    /// Takes a registration answer in, bound to its ticket. A ticket
    /// from another controller, a superseded or replayed sequence, or an
    /// era other than the one its check was minted in is rejected whole:
    /// nothing restores, nothing is destroyed. An accepted answer must
    /// additionally find the eligible lifecycle (a stop between mint and
    /// reply is terminal). A proved fact makes the tray available — and
    /// delivers the opaque permit only for the fresh close check, once.
    /// Every accepted negative or unknown fact invalidates the standing
    /// proof and permits immediately (the generation moves), publishes
    /// its honest words, and demands the reveal when a live tray was
    /// lost.
    pub fn proof(&mut self, ticket: Ticket, fact: ProofFact) -> ProofReply {
        let foreign_or_replayed = ticket.controller != self.controller
            || !matches!(
                &self.pending_check,
                Some(pending)
                    if pending.sequence == ticket.sequence && pending.kind == ticket.kind
            );
        if foreign_or_replayed {
            return ProofReply {
                accepted: false,
                permit: None,
            };
        }
        let mint_generation = match self.pending_check.take() {
            Some(pending) => pending.generation,
            None => {
                return ProofReply {
                    accepted: false,
                    permit: None,
                }
            }
        };
        // The era moved (a loss, stop or ownership change since mint) or
        // the lifecycle is no longer eligible: the answer is superseded,
        // and — the cache already saying so honestly — changes nothing.
        if mint_generation != self.generation || !self.eligible() {
            return ProofReply {
                accepted: false,
                permit: None,
            };
        }
        if fact.proved() {
            self.proof_generation = Some(self.generation);
            self.capability = TrayCapability::Available;
            let permit = (ticket.kind == CheckKind::CloseCheck).then(|| Permit {
                controller: self.controller.clone(),
                generation: self.generation,
            });
            ProofReply {
                accepted: true,
                permit,
            }
        } else {
            let was = self.available();
            self.generation += 1;
            self.proof_generation = None;
            if was {
                self.reveal_pending = true;
            }
            self.capability = match fact {
                ProofFact::Proved => unreachable!("proved handled above"),
                ProofFact::NoWatcher => TrayCapability::Unavailable {
                    reason: WORDS_WATCHER_GONE.into(),
                },
                ProofFact::NoHost => TrayCapability::Unavailable {
                    reason: WORDS_HOST_GONE.into(),
                },
                ProofFact::ItemMissing => TrayCapability::Unavailable {
                    reason: WORDS_ITEM_MISSING.into(),
                },
                ProofFact::Unknown { reason } => TrayCapability::Unknown {
                    reason: Some(reason.into()),
                },
            };
            ProofReply {
                accepted: true,
                permit: None,
            }
        }
    }

    /// The watcher was lost: proof, the outstanding ticket and every
    /// permit die now, the cache says so honestly, and a tray that was
    /// live demands the window's reveal — after a fresh recovery the
    /// next loss demands it just the same, never one-shot.
    pub fn loss(&mut self) {
        let was = self.available();
        self.generation += 1;
        self.proof_generation = None;
        if was {
            self.reveal_pending = true;
            self.capability = TrayCapability::Unavailable {
                reason: WORDS_LOST.into(),
            };
        }
    }

    /// A platform whose tray backend has not landed: honestly not
    /// implemented — [`TrayCapability::Unknown`], never `Unsupported` —
    /// and a terminal fact like any other: proof, tickets and permits
    /// die, the era moves, a live tray demands the reveal.
    pub fn platform_unimplemented(&mut self, os: &'static str) {
        let was = self.available();
        self.generation += 1;
        self.proof_generation = None;
        self.pending_check = None;
        self.refresh_pending = false;
        if was {
            self.reveal_pending = true;
        }
        self.capability = TrayCapability::Unknown {
            reason: Some(format!("the tray backend for {os} is not implemented yet")),
        };
    }

    /// The policy's own published capability answer: exactly what the
    /// last honest input said, ready for the IPC cache's `tray_info`.
    pub fn capability(&self) -> &TrayCapability {
        &self.capability
    }

    /// Validates a permit immediately before the window hides: the same
    /// controller, the same era, and the proof still standing. A permit
    /// queued for hide dies here if a loss moved the era first.
    pub fn admits(&self, permit: &Permit) -> bool {
        permit.controller == self.controller
            && permit.generation == self.generation
            && self.available()
    }

    /// Takes the reveal demand a relevant loss left, if any: every loss
    /// of a live tray demands it again.
    pub fn take_reveal(&mut self) -> bool {
        mem::take(&mut self.reveal_pending)
    }
}

#[cfg(test)]
#[path = "policy_tests.rs"]
mod tests;
