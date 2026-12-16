// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! `apprafter status`'s report — the one answer to "is anything wrong with my cluster?"
//! (D.5 overview §3.3, §3.4; B9, B60, B62, B64, B70), composed from the landed reads
//! ([`platform::view_with`], [`rollup::read_with`], [`migration::read_with`]) over one
//! `&dyn Kube`.
//!
//! The layering is B60/B64: [`header`] is the fallible local half (state load errors stay
//! errors; the tier falls back to the target configuration best-effort), [`read_with`] fails
//! only on a cancellation, and [`read`] = header + one [`ClusterAccess::open`] + `read_with`,
//! where a non-cancellation open failure degrades into the report's `reach` with every
//! cluster section `NotChecked` — never an error that withholds the local half, and never a
//! cancellation projected as a reach. The open itself runs through [`read_with_opener`]:
//! `read` delegates to it with [`ClusterAccess::open`] itself, and B83's desktop hands the
//! same steps its own, already-shared access instead.
//!
//! The reach comes from the first request only (B70): a first 403 is the platform section's
//! `NotRead` and the read continues (`Reached`), a first 401 is `Unauthorized` and the read
//! still continues (B9's short-circuit is about a cluster that cannot answer, not one that
//! said no), absence is `NotBootstrapped`, and **only** an unreachable first read stops the
//! read with everything else `NotChecked` (B9). Later section failures never reclassify it.
//!
//! [`Health`] is computed once, in the core (B10): Unknown reach, then Failing reach or a
//! failing backup, then Attention, then Ok. It never ranks a count it could not read as 0 —
//! unknown counts are `None`.
//!
//! Two refinements of the overview's field sketch, deliberate and recorded (d5-g freezes the
//! shape): `platform` is a `Section<Option<PlatformStackView>>`, so a successful read of an
//! absent stack is honestly `Read { value: None }` with reach `not_bootstrapped` — no
//! fictional stack, no skipped request, no invented error code; and [`BackupsView::health`]
//! is `None` only when backups are disabled (an enabled backup is always Working, Failing,
//! NotKnown or NotReported), while [`RetentionFacts`] carries the raw condition, the raw
//! last-prune stamp and a derived `attention` flag — whether the CLI would print its
//! retention warning — instead of a rendered sentence (B5).

use std::borrow::Borrow;
use std::cmp::Ordering;

use chrono::{DateTime, Utc};
use serde::Serialize;
use serde_json::Value;

use crate::cancel::CancellationToken;
use crate::cluster::{ClusterAccess, ClusterReach};
use crate::context::Context;
use crate::error::{CoreError, CoreResult, UiError};
use crate::kube::{kube_error_kind, Kube, KubeErrorKind, KubeGet, KubeScope};
use crate::migration::{self, PendingPlans};
use crate::platform::{self, ConditionPolarity, ConditionView, PlatformStackView};
use crate::rollup::{self, AppRollup};
use crate::target_ref::TargetRef;
use cli_state::{State, StatePaths};

#[cfg(test)]
mod tests;

#[cfg(test)]
mod shared_access_tests;

/// The backup runner's own record (the CLI's courtesy age lookup): `kubectl get configmap
/// apprafter-backup-status -n apprafter-system -o json`, read only for the "working" line,
/// best-effort except for a cancellation.
pub const BACKUP_RECORD: KubeGet<'static> = KubeGet {
    resource: "configmap",
    name: Some("apprafter-backup-status"),
    scope: KubeScope::Namespace(platform::NAMESPACE),
};

/// How long retention may go unjudged, or unenforced from outside the cluster, before the
/// CLI says so: the weekly check's period plus a day (whole days, so a stamp 8 days 23
/// hours old is still quiet and 9 days is not).
const RETENTION_GRACE_DAYS: i64 = 8;

/// The local half of the report (B64): which target this is about and what was last
/// recorded about its cluster. No secrets line — the CLI prints its own under this.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct TargetHeader {
    pub name: String,
    pub cluster_name: Option<String>,
    /// `State.tier` first — what was provisioned — then the target configuration's
    /// `default_tier` best-effort: a config that cannot be read never withholds the header.
    pub tier: Option<String>,
    pub provider: Option<String>,
}

/// One section of the cluster half: read, tried and refused, or never asked (skipped by
/// B9's short-circuit, or no cluster at all). A 403 is `not_read` (B70), never `not_checked`.
/// Internally tagged, so the wire carries `status` plus `value` or `error`, without
/// flattening `T`.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "status",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum Section<T> {
    Read { value: T },
    NotRead { error: UiError },
    NotChecked,
}

/// What one target's status says: the local header plus the cluster half.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct StatusReport {
    pub target: TargetHeader,
    pub reach: ClusterReach,
    pub platform: Section<Option<PlatformStackView>>,
    /// `None` when no stack was read: backups are facts on the stack, and a missing or
    /// unread stack has none to report.
    pub backups: Option<BackupsView>,
    pub apps: Section<AppRollup>,
    pub plans: Section<PendingPlans>,
    pub summary: StatusSummary,
}

/// The cluster half alone (B64): what [`read_with`] answers, and what the CLI arm prints
/// after its own header and `secrets:` line.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct ClusterHalf {
    pub reach: ClusterReach,
    pub platform: Section<Option<PlatformStackView>>,
    pub backups: Option<BackupsView>,
    pub apps: Section<AppRollup>,
    pub plans: Section<PendingPlans>,
    pub summary: StatusSummary,
}

/// The verdict and the counts a reader's eye lands on first (§3.4). A `None` count was not
/// read; it is never a 0.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct StatusSummary {
    pub health: Health,
    /// Pending approvals; `None` when the plans were not read (B26).
    pub approvals: Option<u32>,
    /// Applications held or reporting a problem; `None` when the roll-up was not read.
    pub problem_apps: Option<u32>,
    /// The release the cluster runs; `None` when no stack was read.
    pub platform_version: Option<String>,
    /// The channel's release to move to, when it is one; `None` otherwise.
    pub upgrade_available: Option<String>,
    /// A measured `NodeDiskPressure=True`. `false` under an unavailable platform is no
    /// claim that the node is fine.
    pub node_disk_pressure: bool,
}

/// The health verdict (§3.4, B10): computed once, in the core, as a pure function of the
/// report; TypeScript never re-derives it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum Health {
    /// Nothing was measured: no cluster to read, a store that refused, no `kubectl`.
    Unknown,
    /// Reached, and none of the warning rules fired. Pinned rows and an available newer
    /// release are not attention.
    Ok,
    /// Something the CLI would print as a warning: an unread section, an unhealthy or
    /// unclassified condition, a problem or held application, a pending approval, backups
    /// not known to be working, a retention line.
    Attention,
    /// Not reached where reaching was the point, or an enabled backup is failing.
    Failing,
}

/// The backup half of a read stack (§3.3). `health` is `None` only when backups are
/// disabled — disabled does not claim a working backup, and the CLI's line is quiet.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct BackupsView {
    pub enabled: bool,
    pub health: Option<BackupHealth>,
    /// Present only where the CLI reaches it: backups enabled, an operator that reports,
    /// a `BackupHealthy` verdict, and a `BackupRetention` condition on the stack.
    pub retention: Option<RetentionFacts>,
}

/// The operator's backup verdict — raw fields, never a sentence; the terminal's words are
/// the reader's own (the CLI renderer's).
#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "status",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum BackupHealth {
    /// `BackupHealthy=True`; the runner's own last-success stamp when its record answered.
    Working { last_success: Option<String> },
    /// `BackupHealthy=False`. `check_verdict`: the operator's message judges the weekly
    /// check rather than the backups ([`is_check_verdict`] on the condition's message).
    Failing {
        reason: String,
        since: Option<String>,
        check_verdict: bool,
    },
    /// Any other `BackupHealthy` status.
    NotKnown { reason: String },
    /// No verdict to read: an operator too old to report (its release names the stamp it
    /// left behind, `stale_left` whether one is there), or none written at all.
    NotReported {
        predates: Option<String>,
        stale_left: bool,
    },
}

/// Retention, as facts (B5): the raw `BackupRetention` condition, the raw
/// `apprafter.io/last-prune` stamp, and the one derived decision — whether the CLI would
/// print its retention warning. The wording stays the CLI's.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct RetentionFacts {
    pub condition: ConditionView,
    pub last_prune: Option<String>,
    pub attention: bool,
}

/// B64: the local half. State load errors stay errors; the tier is `State.tier` first and
/// the target configuration's `default_tier` best-effort, exactly as `target_header_lines`
/// reads them; the active target is never resolved again (it arrived as `target`), and no
/// secret is touched.
pub fn header(ctx: &Context, target: &TargetRef) -> CoreResult<TargetHeader> {
    let paths = StatePaths::for_active_target(&ctx.store(), target.name());
    let state = State::load_or_default(&paths)?;
    let configured_tier = cli_core::target::load_target_config(&ctx.store(), target.name())
        .ok()
        .and_then(|c| c.default_tier);
    Ok(TargetHeader {
        name: target.name().to_string(),
        cluster_name: state.cluster_name.clone(),
        tier: state
            .tier
            .as_ref()
            .map(|t| t.to_string())
            .or(configured_tier),
        provider: state.provider.clone(),
    })
}

/// B60/B64: the cluster half over an open access. Fails only on a cancellation — a cancel
/// is checked before the first read and after every reply, including the optional
/// backup-record get, and a `Cancelled` answer propagates even when the token itself never
/// tripped: it is never projected as a section error or a reach.
pub fn read_with(
    kube: &dyn Kube,
    now: DateTime<Utc>,
    cancel: &CancellationToken,
) -> CoreResult<ClusterHalf> {
    cancel.check()?;
    // B11/B60: the one PlatformStack read — through `platform::view_with`, the shared
    // part `status` composes — is the first network request, and B70: it alone decides
    // the reach.
    let stack = platform::view_with(kube, cancel);
    cancel.check()?;
    let (reach, view, platform) = match stack {
        Ok(Some(view)) => {
            let section = Section::Read {
                value: Some(view.clone()),
            };
            (ClusterReach::Reached, Some(view), section)
        }
        // The cluster answered and holds no stack: an honest Read of `None`, not a
        // fabricated one (B78 names it on the desktop).
        Ok(None) => (
            ClusterReach::NotBootstrapped,
            None,
            Section::Read { value: None },
        ),
        Err(e) => {
            if matches!(e, CoreError::Cancelled) {
                return Err(e);
            }
            let section = Section::NotRead {
                error: UiError::from(&e),
            };
            if kube_error_kind(&e) == Some(KubeErrorKind::Unreachable) {
                // B9: a cluster with no answer stops the read here. One request timeout,
                // then the sections say they were not checked.
                let reach = ClusterReach::from_error(&e);
                let summary = summary(
                    &reach,
                    &Section::NotChecked,
                    None,
                    &Section::NotChecked,
                    &Section::NotChecked,
                );
                return Ok(ClusterHalf {
                    reach,
                    platform: section,
                    backups: None,
                    apps: Section::NotChecked,
                    plans: Section::NotChecked,
                    summary,
                });
            }
            // A first 403 is one kind's RBAC, not the cluster's: that section's NotRead
            // (B70) and the read continues with reach `Reached`. A first 401 is
            // `Unauthorized` (B70) and still continues — B9 bounds a dead cluster, not a
            // refused credential. Anything else keeps the classification it already has.
            let reach = match kube_error_kind(&e) {
                Some(KubeErrorKind::Forbidden) => ClusterReach::Reached,
                _ => ClusterReach::from_error(&e),
            };
            (reach, None, section)
        }
    };

    // Backups are facts on the stack, so only a read stack has them — before the workload
    // reads, as the CLI reads them.
    let backups = match &view {
        Some(view) => Some(backups_view(kube, view, now, cancel)?),
        None => None,
    };

    // The workload reads, unchanged — the roll-up's own order and error precedence, then
    // the plans. A section's failure is that section's NotRead and never reclassifies the
    // reach the first request decided.
    let apps = match rollup::read_with(kube, now, cancel) {
        Ok(rollup) => Section::Read { value: rollup },
        Err(e @ CoreError::Cancelled) => return Err(e),
        Err(e) => Section::NotRead {
            error: UiError::from(&e),
        },
    };
    // The roll-up reads both lists even when the first fails; a cancel that landed inside
    // it surfaces here, as it reads.
    cancel.check()?;
    let plans = match migration::read_with(kube, cancel) {
        Ok(plans) => Section::Read { value: plans },
        Err(e @ CoreError::Cancelled) => return Err(e),
        Err(e) => Section::NotRead {
            error: UiError::from(&e),
        },
    };
    cancel.check()?;

    let summary = summary(&reach, &platform, backups.as_ref(), &apps, &plans);
    Ok(ClusterHalf {
        reach,
        platform,
        backups,
        apps,
        plans,
        summary,
    })
}

/// B60/B64: header, one access, [`read_with`]. A failed open degrades into the report's
/// reach with every cluster section `NotChecked` and unknown counts — the local half is
/// already true, and the reach table says what it means. Header errors and any
/// cancellation propagate: a cancelled read is an error, never an offline report.
pub fn read(
    ctx: &Context,
    target: &TargetRef,
    now: DateTime<Utc>,
    cancel: &CancellationToken,
) -> CoreResult<StatusReport> {
    read_with_opener(ctx, target, now, cancel, ClusterAccess::open)
}

/// [`read`] with the one [`ClusterAccess`] coming from the caller's `open` instead of a
/// fresh [`ClusterAccess::open`] — B83: the desktop hands its pooled access (whose clones
/// share the one materialised kubeconfig) to the same steps, and no report logic leaves
/// the core. The order is [`read`]'s, unchanged: the [`header`] runs before the opener; a
/// cancel is checked before it and again after it, on success or failure alike (B84: one
/// that lands while the access opens is the error, never a report that projects the
/// refusal offline); a non-cancellation open failure degrades into the report's
/// [`ClusterReach`] with every cluster section `NotChecked` and unknown counts; a
/// successful opener's access goes to [`read_with`], which assembles the one report. `A`
/// is borrowed, not consumed: an owned [`ClusterAccess`] and a shared `Arc<ClusterAccess>`
/// are both openers. The opener's error rides as `E: Borrow<CoreError>` — the desktop's
/// open is coalesced across overlapping reads, so its failure is shared as
/// `Arc<CoreError>` and must reach this seam with its identity and payload whole, never
/// cloned or rebuilt (WI-801).
pub fn read_with_opener<A, E, F>(
    ctx: &Context,
    target: &TargetRef,
    now: DateTime<Utc>,
    cancel: &CancellationToken,
    open: F,
) -> CoreResult<StatusReport>
where
    A: Borrow<ClusterAccess>,
    E: Borrow<CoreError>,
    F: FnOnce(&Context, &TargetRef, &CancellationToken) -> Result<A, E>,
{
    let header = header(ctx, target)?;
    // B64 keeps the header first; B84 keeps a cancel louder than any refusal: one that
    // lands after the local half is a cancelled read, even when the open is about to
    // fail for its own, earlier reason (no server, no tool, a closed store).
    cancel.check()?;
    let opened = open(ctx, target, cancel);
    // ... and one that lands while the access opened gets no report either: no failure
    // is projected into a reach before the cancel has had its say.
    cancel.check()?;
    let half = match opened {
        Ok(access) => read_with(access.borrow().kube(), now, cancel)?,
        Err(e) => {
            if matches!(e.borrow(), CoreError::Cancelled) {
                return Err(CoreError::Cancelled);
            }
            let reach = ClusterReach::from_error(e.borrow());
            ClusterHalf {
                summary: summary(
                    &reach,
                    &Section::NotChecked,
                    None,
                    &Section::NotChecked,
                    &Section::NotChecked,
                ),
                reach,
                platform: Section::NotChecked,
                backups: None,
                apps: Section::NotChecked,
                plans: Section::NotChecked,
            }
        }
    };
    Ok(StatusReport {
        target: header,
        reach: half.reach,
        platform: half.platform,
        backups: half.backups,
        apps: half.apps,
        plans: half.plans,
        summary: half.summary,
    })
}

/// The backup facts of one read stack, in the renderer's order: disabled is quiet and
/// claims nothing; an operator too old to report is NotReported with the stamp it left;
/// a missing verdict is NotReported; True is Working — the one case where the runner's
/// own record is asked, best-effort; False is Failing; anything else NotKnown.
fn backups_view(
    kube: &dyn Kube,
    view: &PlatformStackView,
    now: DateTime<Utc>,
    cancel: &CancellationToken,
) -> CoreResult<BackupsView> {
    backups_view_with(view, now, || runner_last_success(kube, cancel))
}

/// [`backups_view`] with the runner's last-success record coming from the caller's
/// `last_success` instead of a [`Kube`] — the seam the legacy CLI reads through (it has no
/// [`ClusterAccess`], only `kubectl`), so the facts exist once and no client re-derives
/// them. The callback is lazy: it is called at most once, and only for a `Working` verdict
/// — the age is a courtesy on a line that stands without it — and its error is the read's,
/// so a cancellation inside it still cancels [`read_with`].
pub fn backups_view_with(
    view: &PlatformStackView,
    now: DateTime<Utc>,
    last_success: impl FnOnce() -> CoreResult<Option<String>>,
) -> CoreResult<BackupsView> {
    let facts = &view.backups;
    if !facts.enabled {
        return Ok(BackupsView {
            enabled: false,
            health: None,
            retention: None,
        });
    }
    // First `BackupHealthy` on the stack, as the CLI reads the conditions.
    let healthy = view.conditions.iter().find(|c| c.type_ == "BackupHealthy");
    let health = if !facts.operator_reports {
        // The running release's operator predates the backup conditions: whatever sits on
        // the stack was left by a newer one and is not current.
        Some(BackupHealth::NotReported {
            predates: view.versions.current.clone(),
            stale_left: healthy.is_some(),
        })
    } else {
        match healthy {
            None => Some(BackupHealth::NotReported {
                predates: None,
                stale_left: false,
            }),
            Some(condition) => match condition.status.as_str() {
                "True" => Some(BackupHealth::Working {
                    last_success: last_success()?,
                }),
                "False" => Some(BackupHealth::Failing {
                    reason: condition.reason.clone(),
                    since: condition.last_transition.clone(),
                    check_verdict: is_check_verdict(&condition.message),
                }),
                _ => Some(BackupHealth::NotKnown {
                    reason: condition.reason.clone(),
                }),
            },
        }
    };
    // The CLI reaches retention only past the same gates: an operator that reports, and a
    // health verdict to sit beside.
    let retention = match (facts.operator_reports, healthy) {
        (true, Some(healthy)) => view
            .conditions
            .iter()
            .find(|c| c.type_ == "BackupRetention")
            .map(|condition| RetentionFacts {
                attention: retention_attention(
                    condition,
                    &healthy.reason,
                    facts.last_prune.as_deref(),
                    now,
                ),
                condition: condition.clone(),
                last_prune: facts.last_prune.clone(),
            }),
        _ => None,
    };
    Ok(BackupsView {
        enabled: true,
        health,
        retention,
    })
}

/// The runner's record of its last successful backup, best-effort except for a
/// cancellation: the age is a courtesy on a line that stands without it.
fn runner_last_success(kube: &dyn Kube, cancel: &CancellationToken) -> CoreResult<Option<String>> {
    let record = kube.get(&BACKUP_RECORD, cancel);
    // A cancel that landed while the record was asked is a cancelled read, never a
    // recordless one — even when the answer itself carried an ordinary error.
    cancel.check()?;
    let record = match record {
        Ok(record) => record,
        Err(e @ CoreError::Cancelled) => return Err(e),
        // Best-effort except for a cancellation: the age is a courtesy on a line that
        // stands without it.
        Err(_) => return Ok(None),
    };
    Ok(record
        .as_ref()
        .and_then(|cm| cm.pointer("/data/lastSuccess"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .map(str::to_string))
}

/// Whether a `BackupHealthy` verdict is about the weekly check rather than the backups:
/// the operator names the run it judges first. The one predicate naming the run judged:
/// it derives the [`BackupHealth::Failing`] fact's `check_verdict`, and a client words a
/// `NotKnown` verdict by it against the typed platform condition — the verdict the wire
/// carries no message for.
pub fn is_check_verdict(message: &str) -> bool {
    message.starts_with("repository check ")
        || message.starts_with("CronJob apprafter-system/apprafter-backup-check ")
}

/// Whether the CLI would print its retention warning for this `BackupRetention`
/// condition: the pure decisions behind the CLI renderer's `retention_summary_line`, not
/// its words. `True` is
/// enforced; `Pruned` and `NothingToPrune` are; outside-the-cluster enforcement and a
/// first check still to come are quiet for [`RETENTION_GRACE_DAYS`] whole days; a failed
/// check or unreadable record the health line already named is not said twice; everything
/// else — including a reason this build has never seen — warns.
fn retention_attention(
    retention: &ConditionView,
    health_reason: &str,
    last_prune: Option<&str>,
    now: DateTime<Utc>,
) -> bool {
    if retention.status == "True" {
        return false;
    }
    match retention_class(&retention.reason) {
        Some(RetentionClass::Enforced) => false,
        // A prune run from outside the cluster enforces retention there, on its own cadence.
        Some(RetentionClass::External) => !matches!(
            last_prune.and_then(|t| age_days(t, now)),
            Some(days) if days <= RETENTION_GRACE_DAYS
        ),
        // Nothing to judge yet: normal right after enabling or upgrading, for as long as
        // the weekly check takes to come round.
        Some(RetentionClass::Pending) => !matches!(
            retention
                .last_transition
                .as_deref()
                .and_then(|t| age_days(t, now)),
            Some(days) if days <= RETENTION_GRACE_DAYS
        ),
        // One cause, said once: the Backups line names the failed check, or the unreadable
        // objects both verdicts are built from.
        Some(RetentionClass::Problem) => {
            !((retention.reason == "CheckFailed" && health_reason == "RepositoryCheckFailed")
                || (retention.reason == "RecordUnreadable" && health_reason == "StateUnreadable"))
        }
        None => true,
    }
}

/// How the CLI treats a `BackupRetention` reason. Every reason the operator writes is
/// named (its own test reads them out of the operator's source); the words stay the CLI's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RetentionClass {
    /// Enforced: nothing to say.
    Enforced,
    /// Enforced, if at all, by `apprafter backup prune` from outside the cluster; quiet
    /// while its stamp is recent.
    External,
    /// Nothing to judge yet; quiet for [`RETENTION_GRACE_DAYS`].
    Pending,
    /// Not enforced: a line of its own.
    Problem,
}

fn retention_class(reason: &str) -> Option<RetentionClass> {
    Some(match reason {
        "Pruned" | "NothingToPrune" => RetentionClass::Enforced,
        // `enforce: operator`, and the scoped key ADR 0050 recommends.
        "EnforcedOutsideCluster" | "PruneNotPermitted" => RetentionClass::External,
        "NoCheckYet" | "NoPruneYet" => RetentionClass::Pending,
        "PruneFailed" | "CheckFailed" | "CheckOff" | "RecordUnreadable" => RetentionClass::Problem,
        _ => return None,
    })
}

/// Whole days since an RFC 3339 time; `None` when it does not parse. A future stamp (a
/// node with its own clock) reads as not yet `RETENTION_GRACE_DAYS` old, as the CLI reads it.
fn age_days(raw: &str, now: DateTime<Utc>) -> Option<i64> {
    let at = DateTime::parse_from_rfc3339(raw).ok()?.with_timezone(&Utc);
    Some(now.signed_duration_since(at).num_days())
}

/// The channel's release to move to, when it is one (§3.4; `version_summary_line`'s
/// comparison): a successfully parsed semver strictly newer by precedence — build
/// metadata does not order releases, the same `v` prefix is stripped — never an older,
/// equal or uninterpretable one. The raw string is carried; the CLI words it.
fn upgrade_available(view: &PlatformStackView) -> Option<String> {
    let current = view.versions.current.as_deref()?;
    let available = view
        .versions
        .available
        .as_deref()
        .filter(|a| *a != current && *a != "(unset)")?;
    let parse = |v: &str| semver::Version::parse(v.trim_start_matches('v'));
    match (parse(current), parse(available)) {
        (Ok(current), Ok(candidate)) if candidate.cmp_precedence(&current) == Ordering::Greater => {
            Some(available.to_string())
        }
        _ => None,
    }
}

/// The conditions the CLI displays as unhealthy, or cannot classify
/// (`unhealthy_condition_rows`' predicate): positive `True` is healthy, negative `True` is
/// the problem, a condition reported elsewhere is said there, and an unknown type is
/// always shown. `not_current` rides as a fact, not a new warning rule.
fn displayed_as_unhealthy(condition: &ConditionView) -> bool {
    match condition.polarity {
        Some(ConditionPolarity::Positive) => condition.status != "True",
        Some(ConditionPolarity::Negative) => condition.status == "True",
        Some(ConditionPolarity::ReportedElsewhere) => false,
        None => true,
    }
}

/// The verdict and the counts, from the read pieces (§3.4). Unknown reach, then Failing
/// reach or backup, then Attention, then Ok — and a count that was not read stays `None`.
fn summary(
    reach: &ClusterReach,
    platform: &Section<Option<PlatformStackView>>,
    backups: Option<&BackupsView>,
    apps: &Section<AppRollup>,
    plans: &Section<PendingPlans>,
) -> StatusSummary {
    let view = match platform {
        Section::Read { value: Some(view) } => Some(view),
        _ => None,
    };
    let approvals = match plans {
        Section::Read { value: plans } => {
            Some(u32::try_from(plans.plans.len()).unwrap_or(u32::MAX))
        }
        _ => None,
    };
    let problem_apps = match apps {
        Section::Read { value: rollup } => {
            Some(u32::try_from(rollup.problems.len()).unwrap_or(u32::MAX))
        }
        _ => None,
    };
    StatusSummary {
        health: verdict(reach, platform, backups, apps, plans),
        approvals,
        problem_apps,
        platform_version: view.and_then(|v| v.versions.current.clone()),
        upgrade_available: view.and_then(upgrade_available),
        node_disk_pressure: view.is_some_and(|v| {
            v.conditions
                .iter()
                .any(|c| c.type_ == "NodeDiskPressure" && c.status == "True")
        }),
    }
}

/// The health verdict (§3.4, B10): Unknown when nothing was measured, Failing when the
/// cluster was not reached or an enabled backup says False, Attention for anything else
/// the CLI would warn about, Ok when reached and none of that fired.
fn verdict(
    reach: &ClusterReach,
    platform: &Section<Option<PlatformStackView>>,
    backups: Option<&BackupsView>,
    apps: &Section<AppRollup>,
    plans: &Section<PendingPlans>,
) -> Health {
    match reach {
        ClusterReach::NoCluster { .. }
        | ClusterReach::StoreRefused { .. }
        | ClusterReach::ToolMissing { .. } => Health::Unknown,
        ClusterReach::Unreachable { .. }
        | ClusterReach::Unauthorized { .. }
        | ClusterReach::NotBootstrapped
        | ClusterReach::Failed { .. } => Health::Failing,
        ClusterReach::Reached => {
            // `BackupHealth::Failing` arises only from an enabled, currently reported
            // `BackupHealthy=False` — the one backup that is failing, never quiet.
            let backup_failing = backups
                .and_then(|b| b.health.as_ref())
                .is_some_and(|h| matches!(h, BackupHealth::Failing { .. }));
            if backup_failing {
                return Health::Failing;
            }
            if attention(platform, backups, apps, plans) {
                return Health::Attention;
            }
            Health::Ok
        }
    }
}

/// What the CLI would print as a warning, past the Failing gates: an unread section (a
/// 403 included, B70), an unhealthy or unclassified condition, a problem or held
/// application, a pending approval, backups not known to be working, a retention line.
/// Pinned rows, a name that could not be resolved and an available newer release are not
/// attention — the CLI prints no warning for any of them alone.
fn attention(
    platform: &Section<Option<PlatformStackView>>,
    backups: Option<&BackupsView>,
    apps: &Section<AppRollup>,
    plans: &Section<PendingPlans>,
) -> bool {
    if matches!(platform, Section::NotRead { .. })
        || matches!(apps, Section::NotRead { .. })
        || matches!(plans, Section::NotRead { .. })
    {
        return true;
    }
    let Section::Read { value: Some(view) } = platform else {
        return false;
    };
    if view.conditions.iter().any(displayed_as_unhealthy) {
        return true;
    }
    let Section::Read { value: rollup } = apps else {
        return false;
    };
    let Section::Read { value: plans } = plans else {
        return false;
    };
    if !rollup.problems.is_empty() || !plans.plans.is_empty() {
        return true;
    }
    match backups {
        Some(backups) => {
            matches!(
                backups.health.as_ref(),
                Some(BackupHealth::NotKnown { .. } | BackupHealth::NotReported { .. })
            ) || backups.retention.as_ref().is_some_and(|r| r.attention)
        }
        None => false,
    }
}
