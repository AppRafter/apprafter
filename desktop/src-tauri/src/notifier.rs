// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The desktop notifier's native module root (D.5-i, WI-802): one real mount
//! of the accepted notifier source tree inside the app crate, so the engine →
//! record → inbox → toggles → pulse graph compiles natively and the coming
//! service/runtime wiring can consume it — instead of the tree compiling only
//! through the IPC test harnesses.
//!
//! Every child here is the exact accepted production leaf, declared under the
//! sibling name its own `use super::…` paths and the proven harness mounts
//! use; no copies, no generated code, no harness mount in production. The
//! leaves assemble their own subtrees with the accepted `#[path]` children
//! (`engine`'s checkpoint and its error, `record`'s capture, render and
//! key-only codec, `inbox`'s model, policy, codec, entry codec, flap and io,
//! the per-tracker `*_checkpoint` codecs, `gaps`' cursor, `words`' notice),
//! so this root is module glue only.
//!
//! Compile-only integration: no thread, start, command handler or other
//! activation is wired here; the runtime task mounts the pieces itself. The
//! only test imports stay `#[cfg(test)]` (`redact`'s tests, `inbox::io`'s
//! read-bound tests), so the production build imports no test code.
//! WI-805 mounts the exclusive one-writer primitive (`instance_lock`) and
//! its concrete consumer (`service`) beside the leaves they own; the
//! service stays unactivated — no runtime task, scheduler or command
//! handler exists yet. WI-810 mounts the concrete cycle (`cycle`) beside
//! them: the coordinator the later runtime thread calls, still activated
//! by nothing. WI-812 mounts the runtime (`runtime`) beside them: the
//! concrete handle and the one scheduler thread the shell's start launches,
//! which opens the exclusive service and drives the cycle — still started
//! by nothing here.

pub mod applications;
pub mod approvals;
pub mod backup_completion;
pub mod backup_health;
pub mod backup_integrity;
pub mod cycle;
pub mod engine;
pub mod gaps;
pub mod identity;
pub mod inbox;
pub mod inputs;
pub mod instance_lock;
pub mod items;
/// WI-990's macOS route: the same pinned app-owned notification plugin
/// (2.7.*) as `native_notice` and `windows_notice`, as the macOS sender
/// over the SAME generic post-commit hook and B100 words — refusing the
/// development build (the plugin would borrow `com.apple.Terminal`'s
/// permission there), requiring the running MAIN BUNDLE to identify
/// AppRafter, and reading the real `UNUserNotificationCenter`
/// authorization fresh for every send (never the desktop plugin's constant,
/// never a prompt: the foreground ask is WI-991's). Kept beside them, not
/// merged into them: each route owns its platform facts, and this one is a
/// small module over the ONE shared bounded click table (`notice_routes`).
pub mod macos_notice;
/// WI-980's app-owned native adapter: the one file beside the app's own
/// that may name the real notification plugin (`tests/plugin_guard.rs`'s
/// APP list) — bound by the shell's wiring before the notifier starts,
/// proven end to end on an owned private bus by
/// `tests/notifier_native_bus.rs`.
pub mod native_notice;
/// WI-983's activation bridge: the one consumer of a VALIDATED activation
/// — the target the adapter's own association mapped — turned into the
/// reveal-first commit and the frozen `navigate` event, only for an
/// unlocked shell. No plugin name here (`tests/plugin_guard.rs`); the
/// adapter alone owns it.
pub mod notice_actions;
/// WI-987's cutoff helper (supervisor cutoff cf10b32d): the issuance
/// ledger behind the lock's withdrawal — intervals of checked monotonic
/// ids, bounded close batches, one single-flight runner that later lock
/// episodes coalesce into. Pure arithmetic; no plugin name here
/// (`tests/plugin_guard.rs`).
pub mod notice_cutoff;
/// WI-990's extraction: the ONE bounded consume-on-use click table both
/// native routes share — neutral, pure memory, no plugin name here
/// (`tests/plugin_guard.rs`). The Windows route keeps its own public path
/// (`windows_notice::tracked::Tracked`); the macOS route uses this path.
pub mod notice_routes;
/// WI-987's withdrawal gate: the lock transition's one seam between the
/// shell's lock hook and the adapter's withdrawal — at most one withdrawal
/// per lock episode, a duplicate lock fact repeats nothing, the unlock
/// re-arms. No plugin name here (`tests/plugin_guard.rs`); the adapter
/// alone owns it.
pub mod notice_withdraw;
pub mod platform;
pub mod pulse;
pub mod reach;
pub mod reach_gap_checkpoint;
pub mod reader;
pub mod record;
pub mod redact;
pub mod runtime;
pub mod service;
pub mod target_toggles;
pub mod time;
/// WI-988's Windows route: the same pinned app-owned notification plugin
/// (2.7.*) as `native_notice`, as the Windows toast sender over the SAME
/// generic post-commit hook and B100 words — with the honest capability
/// decided from path eligibility plus the OS's own `ToastNotifier.Setting()`
/// answer for the installed app's identity (never the desktop plugin's
/// constant `Granted`, never a registry guess), the toast identity never
/// claimed from a `target\debug`/`target\release` binary, and no claim
/// for what a real Windows desktop displays until an owner-side run says
/// so. Kept beside `native_notice`, not merged into it: WI-987 owns that
/// slice, and this module's Linux surface is only these words.
pub mod windows_notice;
pub mod words;
