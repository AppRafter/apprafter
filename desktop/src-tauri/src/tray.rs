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
