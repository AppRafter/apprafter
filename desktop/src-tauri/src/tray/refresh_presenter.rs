// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The tray's pure refresh presenter (WI-924, the WI-919 approved
//! scope's concern 2): one bounded semantic comparison cache over the
//! accepted pure composition (WI-918). [`RefreshPresenter::observe`]
//! takes the caller's own
//! [`NotifierSnapshot`][crate::notifier::cycle::freshness::NotifierSnapshot],
//! the caller's instant, the caller's `tray_badge` setting and the
//! caller's [`LockMenu`] truth — exactly the inputs the accepted
//! [`presentation::compose`] already takes — and answers with the one
//! current [`Presentation`] to queue, recomposed through the accepted
//! composition only when the semantic answer changed.
//!
//! The comparison is semantic by construction: [`model::view`] is
//! recomputed at EVERY observation for exactly the arrived inputs, so a
//! stamp that named a future instant at the last observation is seen
//! crossing into the presentable past — and a present stamp leaving the
//! snapshot's fresh set — even though the raw snapshot stayed the same.
//! Raw snapshots are never compared: the recomputed [`TrayView`] and the
//! arrived [`LockMenu`] are the truth, the snapshot's bytes are not.
//!
//! The cache is exactly one record — the last produced view, the menu it
//! carries and the presentation itself; there is no queue, no history,
//! no second slot. It stores only what this module itself produced and
//! returned: the caller queues the returned presentation through its own
//! seam, and this module never learns and never claims whether anything
//! was displayed — no delivered flag, no native acknowledgement. A view
//! the model does not give (a `SecondInstance` answer) produces nothing,
//! stores nothing and clears the record, so no absent handoff can be
//! remembered as delivered.
//!
//! The emblem is owned and validated once ([`Emblem::new`] refuses an
//! invalid one, so a presenter over a bad emblem never exists to cache
//! anything) and stays fixed for the presenter's whole life: with a
//! fixed emblem the recomputed view is a complete comparison key — the
//! rendered icons depend on the view's badge alone — and no replacement
//! path exists that could leave stale marks behind. No TTL, cadence,
//! deadline, capability, ownership, freshness or lock policy lives here:
//! the fresh set is whatever the snapshot carries, the menu is whatever
//! the caller carries, and every gate those need lives elsewhere. Pure:
//! types in, types out — no Shell field, no sink, no timer, no native
//! work, no lock of its own; the owner serializes observations.

use std::collections::BTreeSet;

use crate::notifier::cycle::freshness::NotifierSnapshot;
use crate::tray::contract::{LockMenu, Presentation};
use crate::tray::icon::{self, BaseImage, IconError};
use crate::tray::model::{self, TrayView};
use crate::tray::presentation;

/// The fresh set of a snapshot that does not exist yet: the starting view
/// admits no target, exactly as an unknown-freshness generation has none.
static NO_FRESH_TARGETS: BTreeSet<String> = BTreeSet::new();

/// The presenter's owned validated emblem: the RGBA bytes are checked by
/// the accepted renderer's own rules at construction and then never leave
/// this value — every render draws over exactly these bytes.
pub struct Emblem {
    width: u32,
    height: u32,
    rgba: Vec<u8>,
}

impl Emblem {
    /// Validates and takes ownership of an emblem: non-zero and bounded
    /// dimensions, an exact 4-bytes-per-pixel buffer — the accepted
    /// [`BaseImage`] refusal, decided before anything is stored. A
    /// missing emblem simply never constructs one; there is no partial
    /// state here that could poison a cache.
    pub fn new(width: u32, height: u32, rgba: Vec<u8>) -> Result<Self, IconError> {
        BaseImage::new(width, height, &rgba)?;
        Ok(Self {
            width,
            height,
            rgba,
        })
    }

    /// The borrowed view of the owned bytes. The exact invariant was
    /// checked at [`Emblem::new`] and neither the dimensions nor the
    /// bytes can change afterwards, so the refusal branch is
    /// structurally unreachable.
    fn base(&self) -> BaseImage<'_> {
        BaseImage::new(self.width, self.height, &self.rgba)
            .expect("the emblem was validated at construction and never changes")
    }
}

/// The one current comparison record: the semantic answer the current
/// presentation was composed from, the menu it carries, and the
/// presentation itself — what this module produced and last returned.
struct Current {
    view: TrayView,
    lock: LockMenu,
    presentation: Presentation,
}

/// The tray's pure presentation cache over the accepted composition; the
/// module doc carries the whole contract.
pub struct RefreshPresenter {
    emblem: Emblem,
    current: Option<Current>,
}

impl RefreshPresenter {
    /// Builds the presenter over its fixed validated emblem. Nothing is
    /// observed, produced or cached before the first
    /// [`RefreshPresenter::observe`].
    pub fn new(emblem: Emblem) -> Self {
        Self {
            emblem,
            current: None,
        }
    }

    /// Observes one instant: recomputes the semantic view for exactly the
    /// arrived inputs and answers with the presentation to queue —
    /// recomposed through the accepted [`presentation::compose`] when the
    /// view or the menu changed, otherwise the one already-produced
    /// presentation is handed back unchanged. `None` only where the
    /// accepted model has no view at all (a `SecondInstance` answer);
    /// that answer also clears the record. The caller queues what comes
    /// back; nothing here claims more than it produced.
    pub fn observe(
        &mut self,
        snapshot: Option<&NotifierSnapshot>,
        tray_badge: bool,
        now_ms: u64,
        lock: LockMenu,
    ) -> Option<Presentation> {
        let (info, fresh) = match snapshot {
            Some(snapshot) => (Some(snapshot.info()), snapshot.fresh_targets()),
            None => (None, &NO_FRESH_TARGETS),
        };
        // Every observation recomputes the view: the only honest way to
        // see a future stamp cross into the presentable past, or a
        // present stamp leave the fresh set, while the snapshot's bytes
        // stay the same.
        let Some(view) = model::view(info, tray_badge, now_ms, fresh) else {
            // No view exists: nothing to produce and nothing to keep —
            // a stale record must not stand behind a missing answer.
            self.current = None;
            return None;
        };
        if let Some(current) = &self.current {
            if current.view == view && current.lock == lock {
                return Some(current.presentation.clone());
            }
        }
        let presentation = presentation::compose(
            snapshot,
            tray_badge,
            now_ms,
            lock.clone(),
            &self.emblem.base(),
        )?;
        self.current = Some(Current {
            view,
            lock,
            presentation: presentation.clone(),
        });
        Some(presentation)
    }
}

#[cfg(test)]
#[path = "refresh_presenter_tests.rs"]
mod tests;
