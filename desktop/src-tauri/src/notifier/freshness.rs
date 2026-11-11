// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The notifier's private presentation freshness (WI-902): the metadata the
//! actual publication path carries beside the frozen IPC info — never part
//! of it — and the pure projection the tray reads as one atomic snapshot.
//!
//! What is honest here is exactly what the cycle itself observed: for every
//! enabled target it sampled (a fresh read or a young/deferred cached
//! re-observation), the generation knows the observation's own effective
//! cadence — the ordinary 60 s, or the armed 300 s backoff. A generation is
//! [`Freshness::Unknown`] whenever it is not numeric-current at all: the
//! pre-protected-lock paused answer, a `StoreRefused`, `SettingsUnreadable`
//! or `SecondInstance` refusal, or a report a protected pause overtook
//! after its sampling. Nothing infers a cadence from `next_check` minus
//! `checked_at` (a slow cycle makes that wrong), nothing guesses a backoff
//! from an age, and no clock is copied: the projection takes the caller's
//! explicit `now_ms` and judges the published generation's own stamps.
//!
//! The rule is the D.5 overview's §4.5 presentation validity: a stamp
//! expires only strictly AFTER three of its own cadences (`B23`/`B87`'s
//! age<30 s skip is a read-admission fact here, never a presentation
//! fact), and an absent or future stamp is never fresh.

use std::collections::{BTreeMap, BTreeSet};

use apprafter_desktop_ipc::NotifierInfo;

/// One published generation's freshness, stored atomically beside the
/// published info under the control's one guard, so info and fresh set
/// always answer from the SAME generation. Native-only presentation
/// metadata (WI-902): the frozen IPC shape is untouched.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Freshness {
    /// Not numeric-current: no answer yet, the paused (pre-protected-lock)
    /// answer, a refusal word, or a report a protected pause overtook. The
    /// fresh set is empty; nothing is claimed.
    Unknown,
    /// The generation's own observations: per sampled enabled target, the
    /// target's own effective cadence at the publication (60_000, or
    /// 300_000 while its backoff stands).
    Current(BTreeMap<String, u64>),
}

impl Freshness {
    /// The generation's fresh target names at the caller's explicit
    /// `now_ms`: enabled targets whose published `checked_at` exists, is
    /// not in the future, and is at most three of their OWN cadences old —
    /// expiry is strict, so exactly `3 × cadence` is still fresh. A target
    /// without metadata (nothing sampled this generation), without a
    /// stamp, or disabled is never fresh; an [`Freshness::Unknown`]
    /// generation has no fresh target at all. Pure: no IO, no poll, no
    /// clock read, no registry or store touch.
    pub fn fresh_targets(&self, info: &NotifierInfo, now_ms: u64) -> BTreeSet<String> {
        let Freshness::Current(cadences) = self else {
            return BTreeSet::new();
        };
        info.targets
            .iter()
            .filter_map(|row| {
                if !row.enabled {
                    return None;
                }
                let cadence = cadences.get(&row.target)?;
                let stamp = row.checked_at?;
                let age = now_ms.checked_sub(stamp)?;
                (age <= cadence.saturating_mul(3)).then(|| row.target.clone())
            })
            .collect()
    }
}

/// The tray's native snapshot: the published info and the fresh target
/// names of that very same generation, answered under one guard. Native
/// only — the frozen IPC shape is untouched; the view consumes the fresh
/// set explicitly (WI-893).
#[derive(Debug, Clone, PartialEq)]
pub struct NotifierSnapshot {
    pub(crate) info: NotifierInfo,
    pub(crate) fresh_targets: BTreeSet<String>,
}

impl NotifierSnapshot {
    /// The published info this snapshot's fresh set belongs to.
    pub fn info(&self) -> &NotifierInfo {
        &self.info
    }

    /// The fresh target names of the very same published generation.
    pub fn fresh_targets(&self) -> &BTreeSet<String> {
        &self.fresh_targets
    }
}

#[cfg(test)]
mod tests {
    use super::Freshness;
    use apprafter_core::status::Health;
    use apprafter_desktop_ipc::{NotifierInfo, NotifierState, TargetPulse};

    /// One target's pulse with only the fields the projection reads.
    fn pulse(target: &str, enabled: bool, checked_at: Option<u64>) -> TargetPulse {
        TargetPulse {
            target: target.to_string(),
            health: Health::Unknown,
            approvals: None,
            approvals_unknown_reason: None,
            reach: None,
            platform_version: None,
            checked_at,
            last_contact: None,
            next_check: None,
            enabled,
        }
    }

    fn info(rows: Vec<TargetPulse>) -> NotifierInfo {
        NotifierInfo {
            state: NotifierState::Running,
            targets: rows,
        }
    }

    fn current(entries: &[(&str, u64)]) -> Freshness {
        Freshness::Current(entries.iter().map(|(n, c)| (n.to_string(), *c)).collect())
    }

    #[test]
    fn freshness_a_normal_cadence_stays_fresh_at_31_and_61s_and_expires_strictly_after_three() {
        let info = info(vec![pulse("prod", true, Some(1_000))]);
        let fresh = current(&[("prod", 60_000)]);
        let one = fresh.fresh_targets(&info, 1_000 + 31_000);
        assert_eq!(one.len(), 1, "31 s stays fresh: {one:?}");
        let two = fresh.fresh_targets(&info, 1_000 + 61_000);
        assert_eq!(two.len(), 1, "61 s is still fresh: {two:?}");
        let exact = fresh.fresh_targets(&info, 1_000 + 180_000);
        assert_eq!(exact.len(), 1, "exactly 3 cadences is not yet expired");
        let past = fresh.fresh_targets(&info, 1_000 + 180_001);
        assert!(
            past.is_empty(),
            "strictly past 3 cadences expires: {past:?}"
        );
    }

    #[test]
    fn freshness_a_real_backoff_cadence_maps_to_300s_not_a_next_check_guess() {
        // The published next_check sits 40 s ahead — a guessed duration
        // would expire the stamp long before its own cadence does.
        let mut row = pulse("prod", true, Some(5_000));
        row.next_check = Some(5_000 + 40_000);
        let info = info(vec![row]);
        let fresh = current(&[("prod", 300_000)]);
        assert_eq!(
            fresh.fresh_targets(&info, 5_000 + 310_000).len(),
            1,
            "the backoff cadence keeps 310 s fresh"
        );
        assert_eq!(
            fresh.fresh_targets(&info, 5_000 + 900_000).len(),
            1,
            "exactly 3 × 300 s is still fresh"
        );
        assert!(
            fresh.fresh_targets(&info, 5_000 + 900_001).is_empty(),
            "strictly past 3 × 300 s expires"
        );
    }

    #[test]
    fn freshness_absent_future_and_unsampled_are_never_fresh() {
        let info = info(vec![
            pulse("later", true, Some(10_000)),
            pulse("absent", true, None),
            pulse("disabled", false, Some(1_000)),
            pulse("sampled", true, Some(1_000)),
        ]);
        let fresh = current(&[
            ("later", 60_000),
            ("absent", 60_000),
            ("disabled", 60_000),
            ("sampled", 60_000),
        ]);
        // Asked before the later stamp: it lies ahead of now — never fresh.
        let now = fresh.fresh_targets(&info, 9_000);
        assert_eq!(now.iter().next().map(String::as_str), Some("sampled"));
        // Past its own stamp the later stamp runs its own window: at
        // 181_000 the sampled stamp sits exactly at its 3-cadence boundary
        // (still fresh) beside the later one, still inside its own.
        assert_eq!(fresh.fresh_targets(&info, 181_000).len(), 2);
        // One ms later the sampled stamp is out; the later one runs to
        // 190_000, strictly out one ms after.
        let out = fresh.fresh_targets(&info, 181_001);
        assert_eq!(out.iter().next().map(String::as_str), Some("later"));
        assert!(
            fresh.fresh_targets(&info, 190_001).is_empty(),
            "aged-out stamps and the rest stay out"
        );
        // No metadata at all: nothing is claimed, whatever the rows say.
        assert!(Freshness::Unknown.fresh_targets(&info, 2_000).is_empty());
    }
}
