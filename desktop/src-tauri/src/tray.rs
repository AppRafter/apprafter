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
//! modules are pure; the coming shell owns the real tray's lifecycle.

pub mod icon;
pub mod model;

/// The Linux registration probe (WI-904, ADR 0073): typed preflight and
/// own-item proof for the single-handle controller, never a tray start.
/// Linux only, as KSNI is (ADR 0073).
#[cfg(target_os = "linux")]
pub mod probe;

#[cfg(test)]
#[path = "tray/model_tests.rs"]
mod tests;

/// The Linux face of the same view: [`sni`] is the KSNI presentation
/// adapter (WI-903) — pixmaps, menu and activation only. ksni is a Linux
/// dependency, so nothing here exists on the other OSes yet.
#[cfg(target_os = "linux")]
pub mod sni;
