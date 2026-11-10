// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The approved KSNI tray's native module root (WI-893, ADR-73, WI-535):
//! one pure view model beside the notifier it reads. [`model`] turns the
//! notifier's own [`NotifierInfo`][apprafter_desktop_ipc::NotifierInfo] and
//! the badge setting into a typed [`TrayView`][model::TrayView] — no KSNI
//! surface, no menu, no icon, no IO, no clock, no runtime task. No runtime
//! wiring exists here: the coming shell mounts the real tray itself, and
//! menu eligibility is later work.

pub mod model;

#[cfg(test)]
#[path = "tray/model_tests.rs"]
mod tests;
