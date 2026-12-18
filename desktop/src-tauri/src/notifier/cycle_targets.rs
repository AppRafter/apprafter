// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The notifier cycle's per-target half (WI-810): enumerating from Core's
//! own local reads and the durable toggles, pulsing through the accepted
//! constructor, and the read-and-observe half (a bounded read over the
//! shared registry, then the service's atomic observation). Enumeration
//! names every unreadable store entry and keeps the toggle snapshot's
//! exact-name/server-id conservative OFF fallback; server-id hints come
//! only from Core `target::provisioned` — local state files, never
//! `target::show`, never a provider call. The COMMON observation boundary
//! classifies Core's own store/tool refusal — an executed or CACHED
//! sample alike — so a refusal can never commit: it keeps Core's original
//! error and stops the cycle. No cancelled, discarded, failed or
//! non-status answer is a report: a moved world is an honest skip, a
//! failed read a named failure, and only an actual checked outcome moves
//! the unreachable streak. The mode is the durable stamps' decision: an
//! executed read is always an actual check; a cached sample with no
//! durable stamp or a newer one is its first observation; an accounted
//! or older one is a ProvidedView and a backwards clock is never
//! restamped. `found_at` is the observation instant; the durable last
//! contact is preserved and only a Reached sample advances it (B24); a
//! failed commit keeps the first pending cause; a successful actual check
//! consumes only its own cause window, preserving the next window.
use super::super::engine::ObservationMode;
use super::super::gaps::CapturedCause;
use super::super::pulse::{project_pulse, EngineFacts};
use super::super::reader::SampledReport;
use super::super::service::{ObserveInput, ServiceError};
use super::super::target_toggles::TargetTogglesSnapshot;
use super::super::words::ApprovalNotice;
use crate::read_interest::InterestClass;
use crate::read_runtime::{Answer, Outcome};
use crate::reads::{ReadAnswer, ReadKind};
use apprafter_core::cluster::ClusterReach;
use apprafter_core::status::{Health, Section, StatusReport};
use apprafter_core::target;
use apprafter_core::{Context, CoreError, TargetRef, UiError};
use apprafter_desktop_ipc::TargetPulse;
pub(super) const BACKOFF_MS: u64 = 300_000;
pub(crate) struct EnumeratedTarget {
    pub(crate) name: String,
    pub(crate) enabled: bool,
}
pub(crate) struct Enumerated {
    pub(crate) settings_unreadable: bool,
    pub(crate) targets: Vec<EnumeratedTarget>,
}
#[derive(Debug)]
pub(super) enum WorkFailure {
    Read,
    Moved,
    Engine,
    CoreRefused(Box<UiError>),
    Store,
}
pub(crate) fn enumerate(
    ctx: &Context,
    toggles: &TargetTogglesSnapshot,
) -> Result<Enumerated, CoreError> {
    let report = target::list(ctx)?;
    let settings_unreadable = toggles.settings_unreadable();
    let mut targets: Vec<EnumeratedTarget> = report
        .targets
        .iter()
        .map(|summary| EnumeratedTarget {
            name: summary.name.clone(),
            enabled: resolved_enabled(ctx, toggles, &summary.name),
        })
        .collect();
    targets.extend(report.unreadable.iter().map(|row| EnumeratedTarget {
        name: row.name.clone(),
        enabled: false,
    }));
    Ok(Enumerated {
        settings_unreadable,
        targets,
    })
}
/// One target's resolved enabled verdict (WI-819): the exact rule the
/// enumeration applies — unreadable settings answer off for any name; the
/// local provisioned id is the rename hint — shared by the pause's row
/// refresh and the toggle write's own refresh, so every verdict comes from
/// ONE resolution and none is re-derived.
pub(super) fn resolved_enabled(ctx: &Context, toggles: &TargetTogglesSnapshot, name: &str) -> bool {
    if toggles.settings_unreadable() {
        return false;
    }
    let hint = TargetRef::named(ctx, name)
        .ok()
        .and_then(|reference| target::provisioned(ctx, &reference).ok().flatten())
        .map(|server| server.server_id);
    toggles.enabled(name, hint)
}
pub(super) fn pulse(
    name: &str,
    enabled: bool,
    next_check: Option<u64>,
    last_contact: Option<u64>,
    sample: Option<&SampledReport>,
) -> TargetPulse {
    let Some(sample) = sample else {
        return TargetPulse {
            target: name.to_string(),
            health: Health::Unknown,
            approvals: None,
            approvals_unknown_reason: None,
            reach: None,
            platform_version: None,
            checked_at: None,
            last_contact,
            next_check,
            enabled,
        };
    };
    let facts = EngineFacts {
        approvals_unknown_reason: approvals_reason(&sample.report),
        last_contact,
        next_check,
        enabled,
    };
    project_pulse(sample, &facts)
}
fn approvals_reason(report: &StatusReport) -> Option<String> {
    if report.summary.approvals.is_some() {
        return None;
    }
    match &report.plans {
        Section::NotRead { error } => Some(error.message.clone()),
        _ => None,
    }
}
pub(super) struct ReadWork {
    pub(super) target: String,
    pub(super) cadence_ms: u64,
}
impl super::NotifierCycle {
    #[allow(clippy::type_complexity)]
    pub(super) fn read_and_observe(
        &self,
        work: &ReadWork,
    ) -> Result<(String, SampledReport, Option<u64>, Option<ApprovalNotice>), (String, WorkFailure)>
    {
        let cause = self.begin_check(&work.target);
        let observed = self.read_sample(work).and_then(|sample| {
            self.observe_sample(&work.target, sample, true, cause, work.cadence_ms)
        });
        self.finish_check(
            &work.target,
            observed.as_ref().is_ok_and(|(_, _, actual, _)| *actual),
        );
        observed.map(|(sample, contact, _, notice)| (work.target.clone(), sample, contact, notice))
    }
    fn read_sample(&self, work: &ReadWork) -> Result<SampledReport, (String, WorkFailure)> {
        let name = work.target.clone();
        let Ok(interest) =
            self.registry
                .join_class(InterestClass::Notifier, &work.target, ReadKind::Status)
        else {
            return Err((name, WorkFailure::Moved));
        };
        let answer = interest.wait();
        drop(interest);
        let sample = match answer {
            Answer::Made(Outcome::Made(Ok(ReadAnswer::Status { report, checked_at }))) => {
                SampledReport {
                    report: *report,
                    checked_at,
                }
            }
            Answer::Made(Outcome::Made(Err(shared))) => {
                return Err((name, core_refused(&ClusterReach::from_error(&shared))));
            }
            Answer::Made(Outcome::Failed(_)) => return Err((name, WorkFailure::Read)),
            _ => return Err((name, WorkFailure::Moved)),
        };
        Ok(sample)
    }
    #[allow(clippy::type_complexity)]
    pub(super) fn observe_sample(
        &self,
        name: &str,
        sample: SampledReport,
        executed: bool,
        cause: Option<CapturedCause>,
        cadence_ms: u64,
    ) -> Result<(SampledReport, Option<u64>, bool, Option<ApprovalNotice>), (String, WorkFailure)>
    {
        match core_refused(&sample.report.reach) {
            WorkFailure::Read => {}
            refused => return Err((name.to_string(), refused)),
        }
        let durable = match self.service.observation(name, cadence_ms) {
            Ok(durable) => durable,
            Err(error) => return Err((name.to_string(), self.refused(error))),
        };
        let found_at = self.now();
        let last_contact = if matches!(sample.report.reach, ClusterReach::Reached) {
            Some(sample.checked_at)
        } else {
            durable.as_ref().and_then(|d| d.last_contact)
        };
        let actual = ObservationMode::ActualCheck {
            effective_cadence_ms: cadence_ms,
        };
        let mode = if executed {
            actual
        } else {
            match durable.as_ref().and_then(|d| d.checked_at) {
                None => actual,
                Some(stamp) if sample.checked_at > stamp => actual,
                _ => ObservationMode::ProvidedView,
            }
        };
        let outcome = match self.service.observe(
            name,
            ObserveInput {
                sampled: &sample,
                effective_cadence_ms: cadence_ms,
                found_at,
                mode,
                cause,
                last_contact,
            },
        ) {
            Ok(outcome) => outcome,
            Err(error) => return Err((name.to_string(), self.refused(error))),
        };
        if matches!(mode, ObservationMode::ActualCheck { .. }) {
            let mut state = self.hold();
            if let Some(entry) = state.targets.get_mut(name) {
                if matches!(sample.report.reach, ClusterReach::Unreachable { .. }) {
                    entry.unreachable += 1;
                    if entry.unreachable > super::UNREACHABLE_LIMIT {
                        entry.backoff_until = Some(super::plus(found_at, BACKOFF_MS));
                    }
                } else {
                    entry.unreachable = 0;
                    entry.backoff_until = None;
                }
            }
        }
        Ok((
            sample,
            last_contact,
            matches!(mode, ObservationMode::ActualCheck { .. }),
            outcome.approval_notice,
        ))
    }
    fn refused(&self, error: ServiceError) -> WorkFailure {
        if matches!(error, ServiceError::Store(_)) {
            WorkFailure::Store
        } else {
            WorkFailure::Engine
        }
    }
}
fn core_refused(reach: &ClusterReach) -> WorkFailure {
    match reach {
        ClusterReach::StoreRefused { error } | ClusterReach::ToolMissing { error } => {
            WorkFailure::CoreRefused(Box::new(error.clone()))
        }
        _ => WorkFailure::Read,
    }
}
