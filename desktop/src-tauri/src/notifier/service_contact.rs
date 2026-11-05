// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The service's contact half (WI-817, B24): one narrow durable last-contact
//! record over the SAME combined v2 frame — the fresh durable stamp read
//! under the service's one hold, the monotone max (an older stamp never
//! rewinds), and ONE events-empty commit that preserves the checkpoint
//! bytes verbatim and, with them, every counter, gap cause and hysteresis
//! state, plus the checked-at stamp, every inbox row and every read flag.
//! A target with no saved frame yet gets the genuine empty engine
//! checkpoint — a contact without a fake status observation and without an
//! actual-check stamp — and the caller's positive cadence stays the restore
//! gate (the engine adopts the exact restored state whatever positive
//! cadence its keys carry; the configured cadence is never history). No
//! retry, no swallow: a refused commit answers the typed refusal and the
//! caller keeps its genuine Core result.

#[cfg(test)]
#[path = "service_contact_tests.rs"]
mod tests;

use super::super::engine::TargetEngine;
use super::super::inbox::ObservationCommit;
use super::{NotifierService, ServiceError};

impl NotifierService {
    /// Records one genuine cluster contact for `target` at `at_ms` (the
    /// caller's explicit app-clock receipt or accepted read stamp) and
    /// answers the durable stamp after the commit — monotone with whatever
    /// was already persisted, so an older stamp writes nothing at all.
    pub fn record_contact(
        &self,
        target: &str,
        effective_cadence_ms: u64,
        at_ms: u64,
    ) -> Result<Option<u64>, ServiceError> {
        let inner = self.hold();
        let saved = inner
            .inbox
            .observation(target, effective_cadence_ms)
            .map_err(ServiceError::Store)?;
        let durable = saved.as_ref().and_then(|saved| saved.last_contact);
        let contact = Some(match durable {
            Some(durable) => durable.max(at_ms),
            None => at_ms,
        });
        match &saved {
            // Already covered: byte-for-byte the same frame, nothing written.
            Some(saved) if saved.last_contact == contact => {}
            Some(saved) => {
                let commit = ObservationCommit {
                    target,
                    effective_cadence_ms,
                    checkpoint: &saved.checkpoint,
                    checked_at: saved.checked_at,
                    last_contact: contact,
                    expected_epoch: Some(saved.epoch),
                };
                inner
                    .inbox
                    .commit(&[], &commit, at_ms)
                    .map_err(ServiceError::Store)?;
            }
            // No frame yet: the genuine empty checkpoint — a contact, no
            // fake status observation, no actual-check stamp.
            None => {
                let engine = TargetEngine::new(target, effective_cadence_ms)
                    .map_err(ServiceError::Engine)?;
                let checkpoint = engine.checkpoint().map_err(ServiceError::Checkpoint)?;
                let commit = ObservationCommit {
                    target,
                    effective_cadence_ms,
                    checkpoint: &checkpoint,
                    checked_at: None,
                    last_contact: contact,
                    expected_epoch: None,
                };
                inner
                    .inbox
                    .commit(&[], &commit, at_ms)
                    .map_err(ServiceError::Store)?;
            }
        }
        Ok(contact)
    }
}
