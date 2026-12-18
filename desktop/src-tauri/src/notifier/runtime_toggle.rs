// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The toggle write's acknowledgement leaf (WI-819, NOTE-1492): after a
//! durable preference persisted, its verdict is read fresh from the ACTUAL
//! toggles and the CURRENT local inventory — the same enumeration and the
//! same resolution the cycle applies — and applied to whatever info is
//! published RIGHT NOW under the control's one guard. No whole-info clone
//! crosses the boundary: a concurrent cycle's newer health, reach, check
//! times or state word can never be rewound, because only the resolved
//! `enabled` flags (and the word's Running/NoTargets/SettingsUnreadable
//! recomputation) move, in place. Ordering is the service's own write
//! sequence: a successful durable write carries its sequence to the control,
//! and a commit whose sequence a later write has already passed is dropped —
//! two concurrent writers publish in durable order even when their
//! acknowledgements race. Every ordered commit also advances the toggle
//! epoch, so a cycle report still in flight was computed under an older
//! verdict and is refused whole at its own publication. The write's
//! acknowledgement runs no read: the existing scheduler wakes for its own
//! catch-up, and the events go through the actual sink outside every guard.
//! No second store, no duplicate writer, no invented target: the verdict
//! names only what the inventory lists.

use apprafter_core::context::Context;

use crate::notifier::cycle::enumerate;
use crate::notifier::service::NotifierService;

/// The verdict one durable write acknowledges: the whole inventory's
/// resolved enabled flags plus the toggles' availability, read fresh.
pub(crate) struct ToggleVerdict {
    pub(super) settings_unreadable: bool,
    pub(super) enabled: Vec<(String, bool)>,
}

/// The fresh verdict for the write's acknowledgement. `None` is the honest
/// skip — an inventory this write cannot re-derive (a refused store) — the
/// write still orders, and the woken cycle publishes its own refusal's
/// verdict; never a fabricated list.
pub(crate) fn toggle_verdict(ctx: &Context, service: &NotifierService) -> Option<ToggleVerdict> {
    let toggles = service.toggle_snapshot();
    let found = enumerate(ctx, &toggles).ok()?;
    Some(ToggleVerdict {
        settings_unreadable: found.settings_unreadable,
        enabled: found
            .targets
            .into_iter()
            .map(|row| (row.name, row.enabled))
            .collect(),
    })
}

impl super::NotifierRuntime {
    /// The handler's acknowledgement (WI-819): order the durable write's
    /// sequence, apply its verdict to the current published info as the
    /// control's one atomic step — an older concurrent cycle cannot
    /// overwrite it, and a racing writer cannot publish out of durable
    /// order — then wake the existing scheduler for its own catch-up.
    pub(crate) fn refresh_toggles(&self, seq: u64, verdict: Option<ToggleVerdict>) {
        for event in self.control.commit_toggle(seq, verdict.as_ref()) {
            self.emit(event);
        }
        self.wake();
    }
}
