// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The approved KSNI tray's native module root (WI-893, ADR-73, WI-535):
//! pure presentation beside the notifier it reads, the native lifecycle
//! still unwired. [`model`] turns the notifier's own
//! [`NotifierInfo`][apprafter_desktop_ipc::NotifierInfo] and the badge
//! setting into a typed [`TrayView`][model::TrayView]; [`icon`] renders a
//! view's [`Badge`][model::Badge] over an explicit emblem into the fixed
//! sizes' RGBA and ARGB rasters. Neither touches a KSNI surface, a menu,
//! the filesystem, a session bus or a clock, and no runtime task exists
//! here yet: the coming shell mounts the real tray itself, and menu
//! eligibility is later work.

pub mod icon;
pub mod model;

#[cfg(test)]
#[path = "tray/model_tests.rs"]
mod tests;

/// The Linux face of the same view: [`sni`] is the KSNI presentation
/// adapter (WI-903) — pixmaps, menu and activation only. ksni is a Linux
/// dependency, so nothing here exists on the other OSes yet.
#[cfg(target_os = "linux")]
pub mod sni;
