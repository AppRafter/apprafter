// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The tray's bounded single-handle native IO (WI-913, ADR 0073): the
//! Linux-only operations layer between the controller and the accepted
//! pieces — the [`sni`] presentation face and the [`probe`]'s typed
//! verdicts — composed into the portable [`policy`] facts. It is not a
//! second policy and not a controller: it runs exactly the one operation
//! it is asked for, races it against the caller's whole-operation
//! budget, and answers with a typed outcome that never claims more
//! than what was actually observed.
//!
//! The lifetime rules are the parent's, enforced here. The single spawn
//! attempt is marked before the spawn begins and is terminal: after one
//! ask — success, error, timeout or shutdown — every later
//! [`NativeIo::spawn`] answers [`SpawnOutcome::AttemptSpent`] without
//! touching ksni. At most one ksni handle is retained for the whole
//! run; a watcher loss does not consume it (the accepted face keeps the
//! service up and waits), and only [`NativeIo::shutdown`] takes it,
//! once. Every operation is bounded as a whole — the handed-in budget,
//! clamped to this module's caps, races the entire operation — so a
//! silent bus or a service lock stalled by a watcher holds the caller
//! no longer than the bound, and a dropped future is reported as an
//! unknown outcome, never a success.
//!
//! The honesty rules are the parent's too. ksni swallows the update
//! acknowledgement inside its own handle and its shutdown awaiter
//! resolves on any channel readiness, so no answer here proves
//! bus-side registration or definitive teardown: a proved registration
//! is always the [`probe`]'s own-item proof on the caller-supplied
//! connection, remembered as [`Registration`] for the controller to
//! re-check; update and shutdown outcomes report only what this one
//! operation saw. The remembered proof is an anchor, not a rolling
//! latest: the first proved identity stands, a fresh proof refreshes
//! it only on the same item identity, and a proof on a different item
//! identity fails closed — [`ProofOutcome::IdentityChanged`] — with
//! the original anchor preserved for the caller's continuity.
//! Nothing here spawns tasks, queues per-change
//! updates, reads the environment or derives ksni's private instance
//! name: the stable SNI `Id` and this process's pid are the caller's
//! explicit inputs, and the constructors do no I/O.

use std::sync::Arc;
use std::time::Duration;

use ksni::TrayMethods;
use zbus::names::OwnedUniqueName;
use zbus::zvariant::OwnedObjectPath;
use zbus::Connection;

use crate::tray::contract::{ActionSink, LossSink, Presentation};
use crate::tray::policy::{PreflightFact, ProofFact};
use crate::tray::{probe, sni};

/// The whole-spawn bound: asking ksni to start the service races this
/// cap, whatever budget the caller handed in.
pub const SPAWN_BUDGET: Duration = Duration::from_secs(2);
/// The whole-update bound: one in-flight mutation, acknowledgement
/// included, never holds the caller past this.
pub const UPDATE_BUDGET: Duration = Duration::from_secs(10);
/// The whole-shutdown bound: awaiting the service's exit races this cap.
pub const SHUTDOWN_BUDGET: Duration = Duration::from_secs(2);

/// Why the one spawn ask answered as it did. A spawn outcome is a
/// report, never a proof: [`SpawnOutcome::Spawned`] says ksni returned
/// a handle without an error — the controller still proves the
/// registration with [`NativeIo::own_item_proof`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpawnOutcome {
    /// ksni returned a handle and it is retained. Not a registration
    /// proof; availability truth stays with the policy.
    Spawned,
    /// ksni's watcher answer said the watcher name has no owner.
    NoWatcher,
    /// ksni refused to show: the watcher reports no registered host.
    NoHost,
    /// The whole-operation budget expired and the spawn future was
    /// dropped: whether the service exists is unknown, the attempt is
    /// spent either way. Truthful, never an invented failure.
    Timeout,
    /// Any other ksni or bus failure. The error's own words are never
    /// surfaced.
    Unknown,
    /// The single attempt is already spent: nothing was done, nothing
    /// will be — no respawn for any reason.
    AttemptSpent,
}

/// What one bounded update saw. An acknowledgement is a report of this
/// operation only: ksni swallows the service's own reply, so nothing
/// here proves the bus re-served the item — the controller's proof and
/// monitor carry that truth.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpdateOutcome {
    /// The mutation ran and the service acknowledged the queued
    /// re-serve. Best-effort applied, not a bus proof.
    Acked,
    /// ksni reported the service gone: the retained handle can no
    /// longer update anything.
    ServiceGone,
    /// The budget expired mid-update: whether the mutation ran is
    /// unknown (it takes the service lock), never claimed as applied.
    Uncertain,
    /// No usable handle is retained: nothing was sent.
    MissingHandle,
}

/// What one bounded shutdown saw. No variant proves definitive
/// teardown: the awaiter resolves on any channel readiness and the
/// loop's own close result is swallowed inside ksni, so the controller
/// keeps proving on the bus.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShutdownOutcome {
    /// No handle was retained: nothing was asked of ksni.
    NotRunning,
    /// The request's sender was already dead — the service loop has
    /// dropped its receiver. What happened to the item on the bus
    /// stays unproven.
    SenderDead,
    /// The awaiter resolved within the budget. Resolution alone proves
    /// nothing definitive (a cancelled request also resolves).
    AwaiterResolved,
    /// The awaiter did not resolve within the budget.
    Timeout,
}

/// The one proved registration, remembered from the first
/// [`NativeIo::own_item_proof`] that proved and kept as the anchor for
/// the caller's continuity: the actual unique names the bus answered
/// with — the watcher's owner and the connection behind this
/// process's own item — plus the item's object path. Only a fresh
/// proof of the SAME item identity updates it (the watcher's owner may
/// move between proofs; the item's connection and path may not), and
/// a proof on a different item identity never overwrites it —
/// [`ProofOutcome::IdentityChanged`] reports the discontinuity and
/// this anchor is preserved untouched, so continuity can only be
/// established by the caller's comparison, never by retention. The
/// controller compares these on later checks; retention is history,
/// not a current claim.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Registration {
    /// The watcher's unique owner at proof time.
    pub watcher: OwnedUniqueName,
    /// The unique connection owning the proved item.
    pub connection: OwnedUniqueName,
    /// The proved item's object path.
    pub path: OwnedObjectPath,
}

/// What one own-item proof recorded against the anchor ([`NativeIo::registration`]).
/// A proved answer anchors only while the item's identity holds; this
/// is the typed signal WI-915's controller consumes — an
/// [`ProofOutcome::Anchored`] proven fact is the only availability
/// truth, and an [`ProofOutcome::IdentityChanged`] must fail closed:
/// the anchor kept is the first proved identity, the observed proof
/// must never be fed to the policy as a plain standing proof, and the
/// honest portable translation for the cache is an Unknown fact with
/// the caller's own fixed words for a moved item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProofOutcome {
    /// The proof answered and the anchor reflects it: the first proof
    /// anchored a new identity, a negative or unknown answer kept the
    /// anchor exactly as it was, or a fresh proof of the same item
    /// identity refreshed it (only the watcher's owner may have moved).
    Anchored(ProofFact),
    /// The probe proved this process's own item on a DIFFERENT item
    /// identity (another unique connection, or another object path on
    /// the anchored connection) than the anchor carries. The anchor is
    /// preserved untouched — fail closed on the continuity.
    IdentityChanged {
        /// The anchor as it stood, still the one [`NativeIo::registration`] reports.
        anchored: Registration,
        /// What the probe actually proved this time.
        observed: Registration,
    },
}

/// The sinks a spawned face dispatches through, retained so updates can
/// rebuild the accepted face without a second constructor path.
#[derive(Clone)]
struct Face {
    sink: ActionSink,
    on_loss: Option<LossSink>,
}

/// The bounded single-handle IO: one spent attempt, at most one
/// retained handle, one remembered registration. The single writer the
/// parent prescribes calls it; every method is one operation.
pub struct NativeIo {
    expected_id: String,
    own_pid: u32,
    attempt_spent: bool,
    handle: Option<ksni::Handle<sni::SniTray>>,
    face: Option<Face>,
    registration: Option<Registration>,
}

impl NativeIo {
    /// Builds the IO over its explicit inputs — the stable SNI `Id` the
    /// accepted face serves and this process's own pid, both the
    /// caller's, never read from an environment. No bus, no task, no
    /// probe, no start: nothing happens until an operation is asked
    /// for.
    pub fn new(expected_id: String, own_pid: u32) -> Self {
        Self {
            expected_id,
            own_pid,
            attempt_spent: false,
            handle: None,
            face: None,
            registration: None,
        }
    }

    /// Whether the single spawn attempt is spent — after the first
    /// [`NativeIo::spawn`], whatever it answered.
    pub fn attempt_spent(&self) -> bool {
        self.attempt_spent
    }

    /// Whether a usable handle is retained right now.
    pub fn has_handle(&self) -> bool {
        self.handle.is_some()
    }

    /// The preserved registration anchor: the first proved identity,
    /// refreshed only by fresh proofs of the SAME item identity (a
    /// watcher owner may move). A proof on a different item identity
    /// never changes it — see [`ProofOutcome::IdentityChanged`].
    /// History for the controller's comparisons, never a current claim.
    pub fn registration(&self) -> Option<&Registration> {
        self.registration.as_ref()
    }

    /// The attempt seam: `true` grants the one attempt and marks it
    /// spent before anything begins; `false` refuses forever after.
    /// Pure, so the single-attempt gate stays testable with no bus.
    fn begin_attempt(&mut self) -> bool {
        if self.attempt_spent {
            return false;
        }
        self.attempt_spent = true;
        true
    }

    /// Observe the watcher and host on the caller-supplied connection,
    /// before any spawn, as a portable fact. The accepted probe bounds
    /// the whole observation; the budget is clamped to its own cap.
    pub async fn preflight(&self, connection: &Connection, budget: Duration) -> PreflightFact {
        let verdict = probe::preflight(connection, budget.min(probe::PROBE_TIMEOUT)).await;
        preflight_fact(verdict)
    }

    /// Prove this process's own item on the caller-supplied connection
    /// and fold the verdict against the anchor, as a [`ProofOutcome`]:
    /// a proved same-identity answer refreshes the anchor (a watcher
    /// owner may move), a negative or unknown answer keeps it, and a
    /// proved DIFFERENT item identity fails closed — the anchor is
    /// preserved and [`ProofOutcome::IdentityChanged`] names both
    /// sides for the caller. The attempt gate is not touched: proofs
    /// ride the caller's connection and prove nothing about the
    /// retained handle.
    pub async fn own_item_proof(
        &mut self,
        connection: &Connection,
        budget: Duration,
    ) -> ProofOutcome {
        let verdict = probe::own_item_proof(
            connection,
            budget.min(probe::PROBE_TIMEOUT),
            &self.expected_id,
            self.own_pid,
        )
        .await;
        self.record(verdict)
    }

    /// The one spawn ask. The attempt is spent by this call itself,
    /// whatever it answers; ksni is driven with
    /// `assume_sni_available(false)` — never the optimistic soft-fail —
    /// and the whole operation races the clamped budget. The sinks are
    /// retained so updates rebuild the same face; the sinks stay
    /// send-and-return, and nothing here touches windows or stores.
    pub async fn spawn(
        &mut self,
        presentation: Presentation,
        sink: ActionSink,
        on_loss: Option<LossSink>,
        budget: Duration,
    ) -> SpawnOutcome {
        if !self.begin_attempt() {
            return SpawnOutcome::AttemptSpent;
        }
        let face = Face { sink, on_loss };
        let tray = tray_face(&presentation, &face);
        self.face = Some(face);
        let attempt = tray.assume_sni_available(false).spawn();
        match bounded(budget.min(SPAWN_BUDGET), attempt).await {
            Timed::Reply(Ok(handle)) => {
                self.handle = Some(handle);
                SpawnOutcome::Spawned
            }
            Timed::Reply(Err(error)) => spawn_outcome(error),
            // The spawn future is dropped mid-flight: the service may
            // still have come up after we stopped watching. The attempt
            // stays spent and the truthful answer is unknown — the
            // controller's proof decides what the session saw.
            Timed::TimedOut => SpawnOutcome::Timeout,
        }
    }

    /// One in-flight bounded update: the owned presentation is rendered
    /// through the accepted face's own public constructor and swapped
    /// in under ksni's update, raced against the clamped budget. No
    /// queue, no per-change spawning — the single writer coalesces
    /// before calling.
    pub async fn update(&self, presentation: Presentation, budget: Duration) -> UpdateOutcome {
        let Some(handle) = self.handle.as_ref() else {
            return UpdateOutcome::MissingHandle;
        };
        let Some(face) = self.face.as_ref() else {
            return UpdateOutcome::MissingHandle;
        };
        let replacement = tray_face(&presentation, face);
        // The mutation runs under the service lock, so a stalled
        // watcher can hold it — the budget bounds the wait and a
        // dropped mutation is reported as unknown, never as applied.
        let applied = bounded(
            budget.min(UPDATE_BUDGET),
            handle.update(move |tray: &mut sni::SniTray| {
                *tray = replacement;
            }),
        )
        .await;
        match applied {
            Timed::Reply(Some(())) => UpdateOutcome::Acked,
            Timed::Reply(None) => UpdateOutcome::ServiceGone,
            Timed::TimedOut => UpdateOutcome::Uncertain,
        }
    }

    /// The one shutdown ask: the handle is taken and consumed — never
    /// reused, never respawned — whatever the answer. `is_closed` is
    /// consulted only to tell a dead sender from a live one, never as
    /// proof; the awaiter's resolution and a timeout are equally
    /// unproven outcomes.
    pub async fn shutdown(&mut self, budget: Duration) -> ShutdownOutcome {
        let Some(handle) = self.handle.take() else {
            return ShutdownOutcome::NotRunning;
        };
        self.face = None;
        let awaiter = handle.shutdown();
        if handle.is_closed() {
            // The dead sender's empty awaiter resolves Ready on its
            // FIRST poll (ksni's ShutdownAwaiter::empty sets done only
            // in poll), so awaiting it would look like completion while
            // proving nothing about teardown. The answer comes now:
            // the request was never queued, and what the loop did with
            // its own connection stays swallowed inside ksni (G654).
            return ShutdownOutcome::SenderDead;
        }
        match bounded(budget.min(SHUTDOWN_BUDGET), awaiter).await {
            Timed::Reply(()) => ShutdownOutcome::AwaiterResolved,
            Timed::TimedOut => ShutdownOutcome::Timeout,
        }
    }

    /// Folds a registration verdict against the anchor. Pure, so the
    /// continuity rule stays testable with no bus: a proved verdict
    /// anchors when there is none yet; a proved verdict on the SAME
    /// item identity (same connection and path) refreshes the anchor
    /// with the fresh watcher owner; a proved verdict on a DIFFERENT
    /// item identity never overwrites the anchor — it fails closed,
    /// preserving the original for the caller's continuity and
    /// reporting both registrations. Negative and unknown answers keep
    /// the anchor exactly as it was.
    fn record(&mut self, verdict: probe::Registered) -> ProofOutcome {
        let (fact, proved) = proof_fact(verdict);
        let Some(observed) = proved else {
            return ProofOutcome::Anchored(fact);
        };
        match self.registration.take() {
            // The first proof starts the anchor.
            None => {
                self.registration = Some(observed);
                ProofOutcome::Anchored(fact)
            }
            // Same item identity: only the watcher's owner may have
            // moved between proofs — the anchor takes just that.
            Some(anchor)
                if anchor.connection == observed.connection && anchor.path == observed.path =>
            {
                self.registration = Some(Registration {
                    watcher: observed.watcher,
                    ..anchor
                });
                ProofOutcome::Anchored(fact)
            }
            // A different item identity proved: fail closed — the
            // anchor goes back exactly as it stood, and the caller
            // sees the discontinuity whole, both sides named.
            Some(anchor) => {
                self.registration = Some(anchor.clone());
                ProofOutcome::IdentityChanged {
                    anchored: anchor,
                    observed,
                }
            }
        }
    }
}

/// The racer's two answers: the operation's own reply, or the budget
/// won. A timeout drops the operation future — cancellation is always
/// reported, never papered over.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Timed<T> {
    Reply(T),
    TimedOut,
}

/// The probe's own bound-race pattern: the whole operation races the
/// remaining budget, so a silent bus holds the caller no longer than
/// the one bound in total.
async fn bounded<F>(budget: Duration, fut: F) -> Timed<F::Output>
where
    F: std::future::Future,
{
    let attempt = async {
        let reply = fut.await;
        Some(reply)
    };
    let deadline = async {
        async_io::Timer::after(budget).await;
        None::<F::Output>
    };
    match futures_lite::future::or(attempt, deadline).await {
        Some(reply) => Timed::Reply(reply),
        None => Timed::TimedOut,
    }
}

/// The spawn failure folded honestly: the watcher's ServiceUnknown is
/// the watcher's honest absence, WontShow is the missing host, and
/// every other shape stays unknown. Pure, so the mapping stays
/// testable with no bus. The error's own words are never surfaced.
fn spawn_outcome(error: ksni::Error) -> SpawnOutcome {
    match error {
        ksni::Error::Watcher(zbus::fdo::Error::ServiceUnknown(_)) => SpawnOutcome::NoWatcher,
        ksni::Error::WontShow => SpawnOutcome::NoHost,
        _ => SpawnOutcome::Unknown,
    }
}

/// The preflight verdict folded into its portable fact: the unique
/// watcher names the probe carries are observations, not policy
/// inputs, and stop here; the unknown reason keeps its fixed words.
fn preflight_fact(verdict: probe::Preflight) -> PreflightFact {
    match verdict {
        probe::Preflight::HostReady { .. } => PreflightFact::HostReady,
        probe::Preflight::NoWatcher => PreflightFact::NoWatcher,
        probe::Preflight::NoHost { .. } => PreflightFact::NoHost,
        probe::Preflight::Unknown { reason } => PreflightFact::Unknown {
            reason: reason.reason(),
        },
    }
}

/// The registration verdict folded into its portable fact and, for a
/// proof only, the remembered unique identity. Pure, so the shapes
/// stay testable with no bus.
fn proof_fact(verdict: probe::Registered) -> (ProofFact, Option<Registration>) {
    match verdict {
        probe::Registered::Proved {
            watcher,
            connection,
            path,
        } => (
            ProofFact::Proved,
            Some(Registration {
                watcher,
                connection,
                path,
            }),
        ),
        probe::Registered::NoWatcher => (ProofFact::NoWatcher, None),
        probe::Registered::NoHost { .. } => (ProofFact::NoHost, None),
        probe::Registered::ItemMissing { .. } => (ProofFact::ItemMissing, None),
        probe::Registered::Unknown { reason } => (
            ProofFact::Unknown {
                reason: reason.reason(),
            },
            None,
        ),
    }
}

/// The accepted face built from the owned presentation through the
/// existing public constructor: every rendered size becomes its KSNI
/// icon, and the caller's sinks ride unchanged — send-and-return,
/// nothing else.
fn tray_face(presentation: &Presentation, face: &Face) -> sni::SniTray {
    let icons: Vec<ksni::Icon> = presentation
        .icons()
        .iter()
        .map(|bitmap| ksni::Icon {
            width: bitmap.size() as i32,
            height: bitmap.size() as i32,
            data: bitmap.argb(),
        })
        .collect();
    sni::SniTray::new(
        presentation.view().clone(),
        icons,
        presentation.lock().clone(),
        Arc::clone(&face.sink),
        face.on_loss.clone(),
    )
}

#[cfg(test)]
#[path = "native_io_tests.rs"]
mod tests;
