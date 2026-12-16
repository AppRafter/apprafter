// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The tray's pure presentation producer (WI-918): one accepted
//! [`NotifierSnapshot`] — the notifier's own atomic info and fresh set
//! (WI-902) — beside the `tray_badge` setting, the caller's current
//! [`LockMenu`] truth and the owned RGBA emblem, composed into the portable
//! [`Presentation`] (WI-910) through the accepted [`model::view`] and
//! [`icon::render`] and nothing else.
//!
//! The producer adds no rule of its own. Freshness is whatever fresh set
//! the snapshot carries, judged at the caller's explicit `now_ms` — never a
//! TTL here; the owner's atomic snapshot and the instant both arrive as
//! arguments. Ownership appears nowhere in the signature: presentation
//! truth stays apart from permission to register (NOTE-2173), so a
//! starting or refusal view is valid pure data and only the caller decides
//! whether a [`Presentation`] may reach a tray at all. The Lock item's
//! words arrive ready-made and are carried verbatim — eligibility is
//! decided elsewhere and re-checked at dispatch; this module shows it, and
//! a protected pause or a files lock means exactly what the snapshot says,
//! never what a lock policy here would invent. [`model::view`]'s own
//! honest edges are preserved: a snapshot of `None` is the starting
//! unknown, and a `SecondInstance` answer has no view at all, so `None`
//! comes back. No clock, no store, no bus, no window, no Shell field, no
//! sink, no timer, no native work: types in, types out.

use std::collections::BTreeSet;
use std::sync::Arc;

use crate::notifier::cycle::freshness::NotifierSnapshot;
use crate::tray::contract::{LockMenu, Presentation};
use crate::tray::icon::{self, BaseImage};
use crate::tray::model;

/// The fresh set of a snapshot that does not exist yet: the starting view
/// admits no target, exactly as an unknown-freshness generation has none.
static NO_FRESH_TARGETS: BTreeSet<String> = BTreeSet::new();

/// Composes the tray's whole [`Presentation`] from authoritative inputs:
/// `snapshot` of `None` is the honest starting answer, `tray_badge` is the
/// setting as it stands, `now_ms` is the caller's instant, `lock` is the
/// Lock item's current truth carried verbatim, and `base` is the
/// caller-owned emblem the accepted renderer draws every [`icon::SIZES`]
/// size over. The view is [`model::view`]'s answer for exactly these
/// inputs, the icons are [`icon::render`]'s answer for exactly that view's
/// badge, and both keep their accepted meaning — the `9+` ceiling beside
/// the true word count, the partial `?` mark, target names with their
/// reasons, the disabled targets' own not-checked count, and whatever the
/// snapshot's files/protected truth says. `None` only where the accepted
/// model has no view at all (`NotifierState::SecondInstance`); every
/// refusal, pause and starting answer is a valid presentation.
pub fn compose(
    snapshot: Option<&NotifierSnapshot>,
    tray_badge: bool,
    now_ms: u64,
    lock: LockMenu,
    base: &BaseImage<'_>,
) -> Option<Presentation> {
    let (info, fresh) = match snapshot {
        Some(snapshot) => (Some(snapshot.info()), snapshot.fresh_targets()),
        None => (None, &NO_FRESH_TARGETS),
    };
    let view = model::view(info, tray_badge, now_ms, fresh)?;
    let icons = Arc::new(icon::render(base, &view.badge));
    Some(Presentation::new(view, icons, lock))
}

#[cfg(test)]
#[path = "presentation_tests.rs"]
mod tests;
