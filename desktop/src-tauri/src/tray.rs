// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The approved KSNI tray's native module root (WI-893, ADR-73, WI-535):
//! pure presentation beside the notifier it reads, the native lifecycle
//! still unwired. [`model`] turns the notifier's own
//! [`NotifierInfo`][apprafter_desktop_ipc::NotifierInfo] and the badge
//! setting into a typed [`TrayView`][model::TrayView]; [`icon`] renders a
//! view's [`Badge`][model::Badge] over an explicit emblem into the fixed
//! sizes' RGBA and ARGB rasters. On Linux the [`probe`] module reads
//! honest typed verdicts about the StatusNotifierWatcher and this
//! process's own registered item on a caller-provided connection. The probe
//! reads the bus and a monotonic clock for its deadline only when awaited;
//! it starts no KSNI service or runtime task of its own. The model and icon
//! modules are pure; the coming shell owns the real tray's lifecycle. On
//! Linux [`native_io`] adds the bounded single-handle operations layer the
//! controller calls over that face and probe — one marked spawn attempt,
//! bounded updates, honest proofs — no policy and no controller itself.
//! [`contract`] holds the portable shared types (WI-910) every backend
//! hangs off, and [`policy`] adds the portable capability policy —
//! explicit ownership, the single spawn attempt, sequenced check tickets
//! and the opaque close permits — over portable typed facts, with the
//! Shell-facing [`policy::NativeSeam`] seam and its honest default in
//! [`policy_seam`].
//! On Linux [`monitor`] watches the watcher's owner, host property and
//! host signals on a caller-owned connection, feeding losses, direct
//! replacements and stream ends to the lifecycle as typed events —
//! subscribe first, trust proofs only after.

pub mod icon;
pub mod model;

/// The Linux loss monitor (WI-914, NOTE 2213): on a caller-owned
/// connection it subscribes to the watcher's owner changes, its host
/// property and its host signals *before* any proof may be trusted,
/// then feeds every loss, direct replacement, host change and stream
/// end to its owner as a typed event — a recovery hint never reads as a
/// registration, and no generation policy lives here. The bus
/// subscriptions and their shaping live in [`monitor_bus`]. Linux only,
/// as KSNI is.
#[cfg(target_os = "linux")]
pub mod monitor;

/// The Linux monitor's bus adaptation (WI-914 continuation): the
/// subscription and stream-shaping half of [`monitor`], internal to the
/// tray — the monitor's public paths are unchanged. Linux only, as KSNI
/// is.
#[cfg(target_os = "linux")]
pub(crate) mod monitor_bus;

/// The Linux registration probe (WI-904, ADR 0073): typed preflight and
/// own-item proof for the single-handle controller, never a tray start.
/// Linux only, as KSNI is (ADR 0073).
#[cfg(target_os = "linux")]
pub mod probe;

/// The Shell-facing tray seam (WI-910): the dyn-compatible
/// [`policy_seam::NativeSeam`] contract the Shell injects, the
/// permit-carrying [`policy_seam::CloseCheck`] result and the honest
/// no-I/O [`policy_seam::UnimplementedSeam`] default — split from the
/// policy along the Shell-facing/backend-internal boundary, and
/// re-exported from [`policy`] so every existing path stays stable.
pub mod policy_seam;

/// The portable contract (WI-910): the shared action, menu-eligibility,
/// sink and presentation types every backend hangs off, ksni-free — the
/// KSNI adapter re-exports its extracted types.
pub mod contract;

/// The pure presentation producer (WI-918): one accepted
/// [`NotifierSnapshot`][crate::notifier::cycle::freshness::NotifierSnapshot]
/// beside the tray-badge setting, the caller's current
/// [`LockMenu`][contract::LockMenu] and the owned emblem, composed into the
/// portable [`Presentation`][contract::Presentation] through the accepted
/// [`model::view`] and [`icon::render`] alone — no freshness TTL, ownership
/// or lock policy of its own, no Shell field, no sink, no timer and no
/// native work: the caller supplies the atomic snapshot and the instant,
/// and a `SecondInstance` answer keeps the model's honest absence.
pub mod presentation;

/// The pure refresh presenter (WI-924): one bounded semantic comparison
/// cache over the accepted [`presentation::compose`] — the caller's own
/// snapshot, instant, badge setting and [`contract::LockMenu`] arrive at
/// every observation, the semantic view is recomputed for exactly those
/// inputs and compared with the carried menu, and the one current
/// produced presentation is recomposed only when that answer changed.
/// Owned validated emblem, fixed for the instance; only produced data is
/// ever cached (never a native acknowledgement), and no freshness,
/// ownership or lock policy lives here.
pub mod refresh_presenter;

/// The owned coalesced wake loop (WI-925 Slice A): one non-`Clone`
/// [`runner::LoopOwner`] owning a single spawned thread, a retained
/// [`JoinHandle`], one coalesced ask bit behind the clonable leaf-only
/// [`runner::TrayWake`], a fixed 5-second monotonic backstop, an
/// exactly-once terminal callback fired outside every guard, and a
/// bounded completion observation that distinguishes stop, drain stop,
/// panic, loop end, terminal completion and the actual joined thread —
/// portable, with no Shell, native backend or delivery of its own.
pub mod runner;

/// The tray delivery over that runner (WI-925 Slice B, WI-928): one
/// non-`Clone` [`delivery::TrayDelivery`] owning a [`runner::LoopOwner`]
/// and a shared state whose drain/terminal callbacks capture only the
/// state — callback → state → leaf, no cycle. Facts are bound exactly
/// once at an explicit start and sampled on EVERY admitted drain;
/// `SourceGone` stops the loop; the occupied one-time descriptor (seam,
/// hint, temporarily-taken presenter) is the install marker and keeps
/// the seam stoppable even mid-sample; the exposed capability is
/// terminal-honest `Unknown { reason: None }` at admission close,
/// commits require non-terminal core AND open leaf admission, and the
/// clonable [`delivery::DeliveryHandle`] reads capability, installs and
/// hands out the owned seam without borrowing the mutable owner. No
/// TTL, no menu policy, no native factory here.
pub mod delivery;

/// The portable capability policy (WI-910): explicit ownership, the
/// single spawn attempt, monotonic generations, sequenced one-use check
/// tickets and the opaque close permits, over portable typed facts — no
/// Linux probe types here; WI-896 converts the probe's verdicts into
/// facts and implements the dyn-compatible [`policy::NativeSeam`] the
/// Shell injects (`Arc<dyn NativeSeam>`, boxed futures, no
/// `async_trait`, no new dependency), with the honest no-I/O
/// [`policy::UnimplementedSeam`] as the unimplemented platforms' default.
pub mod policy;

#[cfg(test)]
#[path = "tray/model_tests.rs"]
mod tests;

/// The Linux face of the same view: [`sni`] is the KSNI presentation
/// adapter (WI-903) — pixmaps, menu and activation only. ksni is a Linux
/// dependency, so nothing here exists on the other OSes yet.
#[cfg(target_os = "linux")]
pub mod sni;

/// The bounded single-handle KSNI native IO (WI-913, ADR 0073): the
/// Linux operations layer the controller calls — the one marked spawn
/// attempt, bounded coalesced updates, honest preflights and own-item
/// proofs on a caller-supplied connection — composing the accepted
/// [`sni`] face and [`probe`] verdicts into the portable [`policy`]
/// facts. One operation per call, at most one retained handle, typed
/// outcomes that never claim more than was observed.
#[cfg(target_os = "linux")]
pub mod native_io;

/// The serialized KSNI controller (WI-915, ADR 0073): the production
/// Linux [`policy::NativeSeam`] — a pure constructor, an explicit one-shot
/// start with a one-start guard, and one Primary-gated worker thread
/// owning the one retained connection, the one spawn attempt and every
/// native ask; loss invalidated at callback receipt, fresh same-identity
/// proofs before each close permit, immediate policy-plus-watch-plus-
/// worker-liveness validation, coalesced one-bit wakeups with no
/// unbounded backlog, slice-raced busy-IO liveness, a genuinely
/// nonblocking close future, and a stop that answers at once while the
/// bounded cleanup certifies nothing. Linux only, as KSNI is.
#[cfg(target_os = "linux")]
pub mod linux;

/// The controller's bridge to the accepted siblings (WI-915): the
/// [`linux_native::Face`] contract every serialized native ask rides,
/// the [`linux_native::Observer`] watch-liveness contract, the
/// production [`linux_native::NativeFace`] over the accepted
/// [`native_io`] and one owned connection, and the whole-operation
/// slice-racer. Internal to the controller; Linux only.
/// The controller's shared core (WI-915): the portable-policy truth
/// holder, the latest-wins presentation slot, the watch slot, the
/// coalesced one-bit mailbox with its one absolute-deadline close
/// request, the close answer slot and the worker's terminal cell — one
/// lock at a time, never external code under a held lock. Internal to
/// the controller; Linux only.
#[cfg(target_os = "linux")]
pub(crate) mod linux_core;

#[cfg(target_os = "linux")]
pub(crate) mod linux_native;

/// The controller worker's serialized IO driver and control scheduling
/// (WI-915): coalesced sweeps, guarded operation boundaries, slice-raced
/// bounded awaits with a liveness guard during busy IO, and the worker's
/// own sink-free terminal record. Internal to the controller; Linux only.
#[cfg(target_os = "linux")]
pub(crate) mod linux_worker;

/// The macOS and Windows tray controller (WI-982, ADR 0073): the Tauri
/// `tray-icon` backend the ADR plans for these platforms, hung off the
/// same accepted contracts the KSNI controller serves — the portable
/// [`policy`] facts, the [`policy_seam::NativeSeam`] the Shell injects
/// and the pure [`contract::Presentation`]. The controller drives an
/// injected [`tauri::NativeExec`] face (typed specs in, typed outcomes
/// out; the production executor, [`tauri::native::TauriNative`], hops
/// each ask to the main thread), so the owned fixtures drive a recording
/// stand-in and no mock rides a production path. Production mounts the
/// module on macOS and Windows only — on Linux the KSNI backend is the
/// tray (ADR 0073) and the `tray-icon` Tauri feature stays off. On
/// Linux the module is mounted for TESTS ONLY: the pure controller and
/// its owned fixtures carry no Tauri type and touch no OS resource, so
/// they run on the Linux host, while the native executor submodule
/// stays macOS/Windows-only there too and nothing is on any Linux
/// production path.
#[cfg(any(target_os = "macos", target_os = "windows", test))]
pub mod tauri;

/// The dormant close identity/deadline core (WI-938, S1a1): one
/// mutex-guarded private leaf of checked counters, terminal latch,
/// retained notice token and the expected operation's full identity with
/// its once-stamped deadline — pure data outcomes; S1a2 extends the same
/// leaf with physical slots and WI-937 owns the policy above it.
pub(crate) mod close_core;

/// The tray-side native producers' route into the close leaf and the
/// recovery actor (WI-949): the zero-arg external-loss and reveal sinks
/// the hook-bearing controller construction carries — the loss
/// invalidates the same leaf synchronously and then arms recovery, the
/// reveal arms the same one demand. No tauri, no Shell, no lock, no
/// wait: owned handles only.
pub(crate) mod native;

/// The tray's hidden-window recovery (WI-920 M2 R4/R5, installed by
/// WI-949): one pure leaf, one serialized actor and the portable window
/// contract — retained demand, complete episode/job/demand identity,
/// one physically owning reservation kept until real completion or
/// disposal, immediate/250ms/750ms attempts under a 2 s observation
/// budget and a non-resetting 10 s episode cap whose expiry requests
/// quit rather than pretending a freed slot. Portable: the production
/// window and dispatch live in [`crate::native_ui`].
pub(crate) mod recovery;
