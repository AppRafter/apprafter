// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The owned private-bus KSNI acceptance rig (WI-958): the shared harness the
//! single integration test `tests/ksni_native_bus.rs` compiles through
//! `#[path = "common/ksni_bus/mod.rs"] mod ksni_bus;`, so `tests/common/mod.rs`
//! stays untouched. Everything here is test-only fixture machinery: a private
//! `dbus-daemon` child, an env-cleared probe child runner over a `UnixStream::pair`
//! control socket, the SNI watcher stand-in with its causal journal, and the
//! parent-side SNI/DBusMenu drivers. No production behavior lives here.

pub mod bus;
pub mod child;
pub mod item;
pub mod protocol;
pub mod stand_in;
