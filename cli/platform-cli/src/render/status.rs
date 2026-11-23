// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! How `apprafter status` shows the platform and backups sections (D.5 d2b, WI-1001 and
//! WI-1006): the one line naming the running release, the filtered warning table of the
//! conditions a reader of this surface should look at, and the short backup lines with
//! their retention warning. Everything renders from the core's [`PlatformStackView`] and
//! its derived [`BackupsView`] facts — the command converts the PlatformStack it read into
//! the view exactly once, the core derives the backup facts (enabled, Working/Failing/
//! NotKnown/NotReported, the retention `attention` decision) once from that view, and
//! nothing here parses raw JSON again or re-derives a warning — so the same functions
//! render a future ClusterHalf's `platform` and `backups` unchanged. What lives here is
//! the terminal's own: wording, styling and the pointer to `apprafter backup status`.
//!
//! The full, unfiltered table is `platform status`'s
//! ([`crate::render::platform`]); this surface answers "is anything wrong"
//! and borrows its row and table helpers from there, so the row and
//! version rules exist once.

use apprafter_core::platform::{ConditionPolarity, ConditionView, PlatformStackView, NAMESPACE};
use apprafter_core::status::{is_check_verdict, BackupHealth, BackupsView, RetentionFacts};
use chrono::{DateTime, Utc};

use crate::render::platform::{condition_row, render_conditions_table, ConditionRow};

/// What the PlatformStack read produced. Three outcomes, not two: an
/// unreachable cluster and a cluster with no PlatformStack are
/// different problems with different next steps, and collapsing them
/// into "not found" sends an operator whose network is down to
/// re-run `cluster-bootstrap`. `Found` carries the core's typed view,
/// which the command builds exactly once from the stack it read.
pub(crate) enum PlatformRead<'a> {
    Found(&'a PlatformStackView),
    /// The cluster answered and has no PlatformStack — bootstrap has
    /// not finished.
    Absent,
    /// The cluster could not be reached, or refused the read.
    Unreachable(String),
}

/// The platform's own line, plus any condition a reader should look at.
///
/// Only the UNHEALTHY conditions, unlike `platform status`, which prints
/// the whole table. This surface answers "is anything wrong", and a
/// healthy condition on it is a row the reader has to scan past to find
/// out that the answer is no.
pub(crate) fn platform_lines(read: PlatformRead<'_>) -> Vec<String> {
    match read {
        PlatformRead::Unreachable(why) => vec![cli_core::style::warn(&format!(
            "Platform: could not read the cluster ({why})"
        ))],
        PlatformRead::Absent => vec![cli_core::style::warn(&format!(
            "Platform: no PlatformStack in {NAMESPACE} — \
             run `apprafter cluster-bootstrap` to finish bringing the cluster up"
        ))],
        PlatformRead::Found(view) => {
            let mut lines = vec![version_summary_line(view)];
            let unhealthy = unhealthy_condition_rows(view);
            if !unhealthy.is_empty() {
                lines.push(cli_core::style::warn(&format!(
                    "  {} condition(s) not healthy:",
                    unhealthy.len()
                )));
                for row in render_conditions_table(&unhealthy).lines() {
                    lines.push(cli_core::style::warn(&format!("  {row}")));
                }
            }
            lines
        }
    }
}

/// Where every backup detail is: the one command the short lines below
/// point to.
const BACKUP_DETAIL_COMMAND: &str = "`apprafter backup status`";

/// The backup section of `apprafter status`, from the core's derived facts (WI-394,
/// WI-1006). Quiet on purpose: backups off is one plain line; a working backup is one line
/// — how long ago the last backup ran when the runner's own record says. Everything else,
/// the operator's own message, since when, what to run next, is `apprafter backup status`'s
/// job; what stays here is that something is wrong — a backup that cannot run still reads
/// as a problem, in plain words, on a line of its own that points at the detail: a limit
/// may be documented, never masked (WI-386).
///
/// Nothing here decides: `backups.enabled`/`health`/`retention.attention` are the core's
/// ([`apprafter_core::status::backups_view_with`]) — the same facts a ClusterHalf read
/// carries — so this cannot turn a failed or unreported backup into a healthy result, and
/// an `attention` retention fact is always said.
///
/// `healthy` is the typed `BackupHealthy` condition the facts were derived from (the
/// core's find on the same view). The wire's verdicts carry no message, so the typed
/// platform condition is the message's only home — and the naming of the run judged (the
/// backups' runner or the weekly check's, [`is_check_verdict`]) reads it, for a `NotKnown`
/// verdict as for a failing one, for any condition the status API can supply.
pub(crate) fn backup_lines(
    backups: &BackupsView,
    healthy: Option<&ConditionView>,
    now: DateTime<Utc>,
) -> Vec<String> {
    if !backups.enabled {
        return vec!["Backups: not enabled.".to_string()];
    }
    let Some(health) = &backups.health else {
        // The core never leaves an enabled backup without a verdict; this arm says so
        // loudly rather than reading as fine should that invariant ever slip.
        return vec![cli_core::style::warn(&format!(
            "Backups: not reported — this cluster's operator does not report on them. See \
             {BACKUP_DETAIL_COMMAND}."
        ))];
    };
    let mut lines = vec![backup_health_line(health, healthy, now)];
    if let Some(line) = backups
        .retention
        .as_ref()
        .and_then(|r| retention_summary_line(r, now))
    {
        lines.push(line);
    }
    lines
}

/// One line for the operator's verdict on the backups, in this surface's few words.
/// `healthy` — the typed `BackupHealthy` condition — names the run judged when the
/// verdict's own fact does not carry the message (`NotKnown`).
fn backup_health_line(
    health: &BackupHealth,
    healthy: Option<&ConditionView>,
    now: DateTime<Utc>,
) -> String {
    match health {
        BackupHealth::Working { last_success } => {
            match last_success.as_deref().and_then(|t| relative_to(t, now)) {
                Some(ago) => format!("Backups: working — last backup {ago}."),
                None => "Backups: working.".to_string(),
            }
        }
        BackupHealth::Failing {
            reason,
            since,
            check_verdict,
        } => {
            let span = since
                .as_deref()
                .and_then(|t| for_how_long(t, now))
                .map(|d| format!(" {d}"))
                .unwrap_or_default();
            let words =
                backup_reason_in_words(reason, *check_verdict).unwrap_or_else(|| reason.clone());
            cli_core::style::warn(&format!(
                "Backups: FAILING{span} — {words}. See {BACKUP_DETAIL_COMMAND}."
            ))
        }
        BackupHealth::NotKnown { reason } => {
            // The verdict the wire carries no message for: name the run judged from the
            // typed platform condition, exactly as a failing verdict's fact does.
            let check = healthy.is_some_and(|c| is_check_verdict(&c.message));
            let words = backup_reason_in_words(reason, check).unwrap_or_else(|| reason.clone());
            cli_core::style::warn(&format!(
                "Backups: not known to be working — {words}. See {BACKUP_DETAIL_COMMAND}."
            ))
        }
        BackupHealth::NotReported {
            predates,
            stale_left,
        } => match predates {
            Some(version) => {
                let left = if *stale_left {
                    ", and the conditions left on the stack are not current"
                } else {
                    ""
                };
                cli_core::style::warn(&format!(
                    "Backups: not reported — the operator of platform {version} does not \
                     report on them{left}. See {BACKUP_DETAIL_COMMAND}."
                ))
            }
            None => cli_core::style::warn(&format!(
                "Backups: not reported — this cluster's operator does not report on them. \
                 See {BACKUP_DETAIL_COMMAND}."
            )),
        },
    }
}

/// The `Retention:` line of `apprafter status`, without its pointer, or `None` when there
/// is nothing the reader needs to do. The decision is the fact's own (`attention`, the
/// core's — enforced retention, a stamp or verdict inside its grace, and a failed check
/// the Backups line already named are quiet); everything past it is wording, by the
/// reason's sentence shape.
fn retention_summary_line(retention: &RetentionFacts, now: DateTime<Utc>) -> Option<String> {
    if !retention.attention {
        return None;
    }
    let condition = &retention.condition;
    let headline = if condition.status == "False" {
        "Retention: NOT ENFORCED"
    } else {
        "Retention: not known"
    };
    let line = match retention_words(&condition.reason) {
        Some(RetentionWords::External { why }) => {
            // A prune run from outside the cluster enforces retention there; the stamp
            // says when it last ran against this cluster's own repository. An
            // unparseable one is a stamp that is no answer.
            match retention
                .last_prune
                .as_deref()
                .and_then(|t| relative_to(t, now))
            {
                Some(ago) => {
                    format!("{headline} — {why}, and `apprafter backup prune` last ran {ago}")
                }
                None => format!(
                    "{headline} — {why}, and `apprafter backup prune` has not run, so the \
                     repository keeps growing"
                ),
            }
        }
        Some(RetentionWords::Pending { what }) => format!(
            "Retention: not known{} — {what}",
            for_how_long(condition.last_transition.as_deref().unwrap_or(""), now)
                .map(|d| format!(" {d}"))
                .unwrap_or_default()
        ),
        Some(RetentionWords::Problem { words }) => format!("{headline} — {words}"),
        // A reason this build has never worded: named as it is, never suppressed — the
        // core would not have raised `attention` for a quiet cause.
        None => format!("{headline} — {}", condition.reason),
    };
    Some(cli_core::style::warn(&format!(
        "{line}. See {BACKUP_DETAIL_COMMAND}."
    )))
}

/// The sentence shape `apprafter status` gives each `BackupRetention` reason the operator
/// writes — the words, not the decision: whether the line is said at all is the fact's
/// `attention`. `Pruned` and `NothingToPrune` (enforced, never said) have no shape here;
/// an unknown reason falls back to its bare name, loud.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RetentionWords {
    /// Enforced, if at all, by `apprafter backup prune` from outside the cluster; the
    /// line carries the stamp of its last run.
    External { why: &'static str },
    /// Nothing has judged it yet; the line carries how long.
    Pending { what: &'static str },
    /// Not enforced; the line says so in these words.
    Problem { words: &'static str },
}

fn retention_words(reason: &str) -> Option<RetentionWords> {
    use RetentionWords::{External, Pending, Problem};
    Some(match reason {
        // `enforce: operator`: a choice, as long as someone makes it.
        "EnforcedOutsideCluster" => External {
            why: "nothing in the cluster prunes, by choice",
        },
        // The scoped key ADR 0050 recommends: pruning belongs outside.
        "PruneNotPermitted" => External {
            why: "the cluster's S3 key may not delete",
        },
        "NoCheckYet" => Pending {
            what: "no weekly check has recorded a result",
        },
        "NoPruneYet" => Pending {
            what: "no prune is recorded after the last check",
        },
        "PruneFailed" => Problem {
            words: "the last prune failed",
        },
        "CheckFailed" => Problem {
            words: "the weekly check did not pass, and only a check that passes prunes",
        },
        "CheckOff" => Problem {
            words: "the weekly check is off, and the prune runs after it",
        },
        "RecordUnreadable" => Problem {
            words: "the operator cannot read the backup runner's record, or does not \
                    understand it",
        },
        _ => return None,
    })
}

/// "3 hours ago", "just now": how long ago an RFC3339 time was, or `None`
/// when it does not parse. A time slightly ahead of this machine's clock
/// (the runner's node runs its own) reads as "just now", not "in 2 minutes".
fn relative_to(raw: &str, now: DateTime<Utc>) -> Option<String> {
    let at = DateTime::parse_from_rfc3339(raw).ok()?.with_timezone(&Utc);
    Some(cli_core::timefmt::humanise_relative(
        now.signed_duration_since(at).max(chrono::Duration::zero()),
    ))
}

/// "for 3 hours" since an RFC3339 time; "just now" for a moment ago; `None`
/// when it does not parse or lies in the future.
fn for_how_long(raw: &str, now: DateTime<Utc>) -> Option<String> {
    let at = DateTime::parse_from_rfc3339(raw).ok()?.with_timezone(&Utc);
    let ago = cli_core::timefmt::humanise_relative(now.signed_duration_since(at));
    match ago.strip_suffix(" ago") {
        Some(span) => Some(format!("for {span}")),
        None if ago == "just now" => Some(ago),
        None => None,
    }
}

/// Each `BackupHealthy` reason the operator writes, in the few words
/// `apprafter status` has room for, about the backups or the weekly check.
/// Every reason is named (a test reads them out of the operator's source,
/// from beside `backup status`'s next steps), so a new one is a decision
/// here rather than its bare CamelCase name on a reader's screen.
pub(crate) fn backup_reason_in_words(reason: &str, check: bool) -> Option<String> {
    let (runner, job, schedule) = if check {
        (
            "the weekly check's runner",
            "the weekly check Job",
            "the weekly check's schedule",
        )
    } else {
        ("the backup runner", "a backup Job", "the backup schedule")
    };
    Some(match reason {
        "RunnerUnschedulable" => format!("no node has room for {runner}"),
        "RunnerNotStarted" => format!("{runner}'s pod has not started"),
        "RunnerOOMKilled" => format!("{runner} was killed at its memory limit"),
        "RunnerEvicted" => format!("{runner} was evicted"),
        "RunnerPreempted" => format!("{runner} had to give its room to another pod"),
        "RunnerStopped" => format!("{runner} was stopped from outside"),
        "RunnerFailed" => "the last backup attempt failed".to_string(),
        "DeadlineExceeded" => format!("{job} ran into its deadline"),
        "BackoffLimitExceeded" => format!("{job} failed every attempt"),
        "Failed" => format!("{job} failed"),
        "RepositoryCheckFailed" => "the weekly repository check failed".to_string(),
        "ScheduleSuspended" => format!("{schedule} is suspended"),
        "NoRunYet" => "no backup has run yet".to_string(),
        "ScheduleNotDeployed" => "the backup schedule is not deployed yet".to_string(),
        "StateUnreadable" => "the operator cannot read the backup Jobs".to_string(),
        _ => return None,
    })
}

/// The conditions a reader of `apprafter status` should see, by
/// [`ConditionPolarity`]. An unclassified type is always kept: this
/// surface exists to answer "is anything wrong", and a condition this
/// build cannot interpret is the one case where guessing silently is
/// the worst available answer. Over the core's typed view (D.5 B12,
/// d2b): the same view `platform status` renders its full table from,
/// so neither command copies the other's rules.
pub(crate) fn unhealthy_condition_rows(view: &PlatformStackView) -> Vec<ConditionRow> {
    let running = view.versions.current.as_deref().unwrap_or_default();
    view.conditions
        .iter()
        .filter(|c| match c.polarity {
            Some(ConditionPolarity::Positive) => c.status != "True",
            Some(ConditionPolarity::Negative) => c.status == "True",
            Some(ConditionPolarity::ReportedElsewhere) => false,
            None => true,
        })
        .map(|c| condition_row(c, running))
        .collect()
}

/// One line naming the version the cluster is on, and the one it could
/// move to when that differs.
///
/// Deliberately silent in the steady state (`available == current`),
/// which is where a cluster spends nearly all of its life: a field that
/// renders "available: the version you are already running" teaches the
/// reader to skip it on the one day it says something.
///
/// The two are compared as semver, as the operator's `UpgradeAvailable`
/// compares them. Only a NEWER channel release is an upgrade. An older one
/// is what a cluster sees when its running version was yanked after it was
/// installed — the resolver skips yanked releases — and the line says that
/// when `YankedVersion` does; it used to read "upgrade available" for a
/// downgrade. A version that does not parse is named and not judged — and so
/// is the channel's release before anything is installed (`currentVersion`
/// unset): there is nothing to upgrade from. Build metadata does not order
/// releases.
pub(crate) fn version_summary_line(view: &PlatformStackView) -> String {
    let current = view.versions.current.as_deref().unwrap_or("(unset)");
    let available = view
        .versions
        .available
        .as_deref()
        .filter(|a| *a != current && *a != "(unset)");
    let yanked = view
        .conditions
        .iter()
        .any(|c| c.type_ == "YankedVersion" && c.status == "True");
    let semver = |v: &str| semver::Version::parse(v.trim_start_matches('v')).ok();

    let Some(available) = available else {
        return format!("Platform: {current}");
    };
    // Precedence, not `Ord`: build metadata does not order releases (SemVer
    // §10), so `0.2.80+build.1` and `0.2.80` are the same one; semver's `Ord`
    // orders by it and called one "older" than the other.
    let order = match (semver(current), semver(available)) {
        (Some(c), Some(a)) => a.cmp_precedence(&c),
        _ => return format!("Platform: {current} — the channel's newest release: {available}"),
    };
    match order {
        std::cmp::Ordering::Greater => {
            format!("Platform: {current} — upgrade available: {available}")
        }
        std::cmp::Ordering::Equal => format!("Platform: {current}"),
        std::cmp::Ordering::Less if yanked => format!(
            "Platform: {current} — yanked; the channel's newest release that is not yanked, \
             {available}, is older than this one, so there is no upgrade to take"
        ),
        std::cmp::Ordering::Less => format!(
            "Platform: {current} — no upgrade: the channel's newest release, {available}, is \
             older than this one"
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use apprafter_core::platform::{view, RECONCILE_STALLED_SINCE};
    use serde_json::{json, Value};

    /// `stack` as the command hands it over: the JSON the PlatformStack
    /// read returned, converted to the core's typed view exactly once.
    fn lines_for(stack: &Value) -> Vec<String> {
        platform_lines(PlatformRead::Found(&view(stack)))
    }

    /// The rows `status`'s filtered table shows for `stack`.
    fn rows_for(stack: &Value) -> Vec<ConditionRow> {
        unhealthy_condition_rows(&view(stack))
    }

    /// The version line `status` prints for `stack`.
    fn summary_for(stack: &Value) -> String {
        version_summary_line(&view(stack))
    }

    /// A stack whose `Synced` is healthy, with a `ReconcileStalled`
    /// condition of `stall`'s status (none when `None`), running `current`.
    fn stack_with_stall(current: &str, stall: Option<&str>) -> Value {
        let mut conditions =
            vec![json!({ "type": "Synced", "status": "True", "reason": "Ok", "message": "" })];
        if let Some(status) = stall {
            conditions.push(json!({
                "type": "ReconcileStalled", "status": status, "reason": "ReconcileTimedOut",
                "message": "the last reconcile did not finish within 120s and was abandoned; \
                            the other conditions are from the last reconcile that finished"
            }));
        }
        json!({ "status": {
            "currentVersion": current, "availableVersion": current,
            "conditions": conditions,
        }})
    }

    fn stalled_stack(current: &str) -> Value {
        json!({ "status": { "currentVersion": current, "conditions": [
            { "type": "Ready", "status": "True",
              "reason": "Healthy", "message": "parent platform Application reports Healthy" },
            { "type": "ReconcileStalled", "status": "True", "reason": "ReconcileTimedOut",
              "message": "the last reconcile did not finish within 120s and was abandoned; the \
                          other conditions are from the last reconcile that finished" },
        ]}})
    }

    #[test]
    fn an_unreachable_cluster_says_so_rather_than_reporting_health() {
        // The failure this defends against: rendering "could not read" as
        // anything a reader could mistake for "nothing is wrong".
        let lines = platform_lines(PlatformRead::Unreachable("i/o timeout".to_string()));
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert!(lines[0].contains("could not read"), "{lines:?}");
        assert!(lines[0].contains("i/o timeout"), "{lines:?}");
    }

    #[test]
    fn a_cluster_without_a_platformstack_is_told_apart_from_an_unreachable_one() {
        // Different problem, different next step. Collapsing the two sends an
        // operator whose network is down to re-run `cluster-bootstrap`.
        let lines = platform_lines(PlatformRead::Absent);
        assert!(lines[0].contains("cluster-bootstrap"), "{lines:?}");
        assert!(!lines[0].contains("could not read"), "{lines:?}");
    }

    #[test]
    fn a_healthy_platform_is_one_line() {
        let stack = json!({ "status": {
            "currentVersion": "0.2.59", "availableVersion": "0.2.59",
            "conditions": [
                { "type": "Synced", "status": "True", "reason": "Ok", "message": "" },
                { "type": "UpgradeAvailable", "status": "False", "reason": "", "message": "" },
            ]
        }});
        let lines = lines_for(&stack);
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert!(lines[0].contains("0.2.59"), "{lines:?}");
    }

    #[test]
    fn an_unhealthy_condition_reaches_the_reader() {
        let stack = json!({ "status": {
            "currentVersion": "0.2.19",
            "conditions": [
                { "type": "YankedVersion", "status": "True",
                  "reason": "Yanked", "message": "needs.redis is broken in 0.2.19" },
            ]
        }});
        let lines = lines_for(&stack);
        assert!(lines.len() > 1, "{lines:?}");
        let rendered = lines.join("\n");
        assert!(rendered.contains("YankedVersion"), "{rendered}");
        assert!(rendered.contains("not healthy"), "{rendered}");
    }

    /// WI-400, as `apprafter status` prints it. The row rules mark one an
    /// older release carried forward; these pin what of that reaches the
    /// reader through [`platform_lines`].
    #[test]
    fn a_stalled_platform_reconcile_reaches_the_reader() {
        let stack = stack_with_stall(RECONCILE_STALLED_SINCE, Some("True"));
        let rendered = lines_for(&stack).join("\n");
        assert!(
            rendered.contains("1 condition(s) not healthy"),
            "{rendered}"
        );
        assert!(rendered.contains("ReconcileStalled"), "{rendered}");
        assert!(rendered.contains("ReconcileTimedOut"), "{rendered}");
        assert!(!rendered.contains("NOT CURRENT"), "{rendered}");
    }

    #[test]
    fn a_platform_that_is_not_stalled_keeps_its_one_line() {
        // An operator older than WI-400 writes no such condition, a pass that
        // finishes removes it, and a `False` (a hand edit) is no stall either.
        for (current, stall) in [
            (RECONCILE_STALLED_SINCE, None),
            (RECONCILE_STALLED_SINCE, Some("False")),
            ("0.2.80", None),
        ] {
            let stack = stack_with_stall(current, stall);
            let lines = lines_for(&stack);
            assert_eq!(lines.len(), 1, "{current} {stall:?}: {lines:?}");
        }
    }

    #[test]
    fn a_stall_an_older_release_carried_forward_is_marked_not_current() {
        // 0.2.80 is published, and older than any `RECONCILE_STALLED_SINCE`.
        let stack = stack_with_stall("0.2.80", Some("True"));
        let rendered = lines_for(&stack).join("\n");
        assert!(
            rendered.contains("1 condition(s) not healthy"),
            "{rendered}"
        );
        assert!(rendered.contains("NOT CURRENT"), "{rendered}");
    }

    /// WI-400: a stack whose last reconcile was abandoned is a problem
    /// `apprafter status` names, and one where the condition is gone is not.
    #[test]
    fn a_stalled_reconcile_is_a_problem_until_its_condition_is_removed() {
        assert_eq!(
            apprafter_core::platform::condition_polarity("ReconcileStalled"),
            Some(ConditionPolarity::Negative)
        );
        let rows = rows_for(&stalled_stack("0.2.81"));
        assert_eq!(rows.len(), 1, "{rows:?}");
        assert_eq!(rows[0].type_, "ReconcileStalled");
        assert_eq!(rows[0].reason, "ReconcileTimedOut");
        assert!(
            rows[0].message.starts_with("the last reconcile"),
            "{rows:?}"
        );

        let recovered = json!({ "status": { "currentVersion": "0.2.81", "conditions": [
            { "type": "Ready", "status": "True",
              "reason": "Healthy", "message": "parent platform Application reports Healthy" },
        ]}});
        assert!(rows_for(&recovered).is_empty());

        let not_stalled = json!({ "status": { "currentVersion": "0.2.81", "conditions": [
            { "type": "Ready", "status": "True",
              "reason": "Healthy", "message": "parent platform Application reports Healthy" },
            { "type": "ReconcileStalled", "status": "False", "reason": "ReconcileTimedOut",
              "message": "the last reconcile did not finish within 120s and was abandoned" },
        ]}});
        assert!(rows_for(&not_stalled).is_empty());
    }

    /// After a rollback below [`RECONCILE_STALLED_SINCE`] while stalled, the
    /// older operator carries the `True` forward and never removes it: the
    /// row says it is not current instead of reporting a live stall.
    #[test]
    fn a_stall_left_by_a_newer_release_is_marked_not_current() {
        let rows = rows_for(&stalled_stack("0.2.80"));
        assert_eq!(rows.len(), 1, "{rows:?}");
        let message = &rows[0].message;
        assert!(message.starts_with("NOT CURRENT"), "{message}");
        assert!(message.contains("platform 0.2.80"), "{message}");
        assert!(
            message.ends_with(
                "It last said: the last reconcile did not finish within 120s and was abandoned; \
                 the other conditions are from the last reconcile that finished"
            ),
            "{message}"
        );
        let table = crate::render::platform::condition_rows(&view(&stalled_stack("0.2.80")));
        assert!(table[1].message.starts_with("NOT CURRENT"), "{table:?}");
        assert!(!table[0].message.starts_with("NOT CURRENT"), "{table:?}");

        for current in [
            RECONCILE_STALLED_SINCE,
            "0.2.82",
            "0.3.0",
            "v0.2.81",
            "main",
        ] {
            let rows = rows_for(&stalled_stack(current));
            assert!(
                !rows[0].message.starts_with("NOT CURRENT"),
                "{current}: {rows:?}"
            );
        }
    }

    #[test]
    fn version_summary_line_names_an_available_upgrade() {
        let stack = json!({
            "status": { "currentVersion": "0.2.53", "availableVersion": "0.2.59" }
        });
        let line = summary_for(&stack);
        assert!(line.contains("0.2.53"), "{line}");
        assert!(line.contains("0.2.59"), "{line}");
    }

    #[test]
    fn version_summary_line_is_quiet_when_there_is_nothing_to_upgrade_to() {
        // `availableVersion` equal to `currentVersion` is the steady state,
        // and it is the state a cluster is in almost all of the time. A line
        // that renders "available: <the version you are on>" trains the
        // reader to skip the field on the one day it differs.
        let stack = json!({
            "status": { "currentVersion": "0.2.59", "availableVersion": "0.2.59" }
        });
        let line = summary_for(&stack);
        assert!(line.contains("0.2.59"), "{line}");
        assert!(
            !line.contains("upgrade"),
            "steady state must not advertise an upgrade: {line}"
        );
    }

    /// FIRES (live walk, P5): a channel whose newest release is OLDER than
    /// the running one is no upgrade. The line used to compare the strings,
    /// so `0.2.80` with `availableVersion: 0.2.79` advertised a downgrade as
    /// "upgrade available", beside an `UpgradeAvailable=False/UpToDate`.
    #[test]
    fn version_summary_line_does_not_call_an_older_release_an_upgrade() {
        let stack = json!({ "status": {
            "currentVersion": "0.2.80", "availableVersion": "0.2.79",
            "conditions": [{ "type": "YankedVersion", "status": "False", "reason": "NotYanked",
                             "message": "currentVersion is not marked yanked" }]
        }});
        let line = summary_for(&stack);
        assert!(!line.contains("upgrade available"), "{line}");
        assert!(line.contains("no upgrade"), "{line}");
        assert!(line.contains("0.2.79"), "{line}");
        assert!(line.contains("older than this one"), "{line}");
        assert!(
            !line.contains("yanked"),
            "nothing says this one is yanked: {line}"
        );
    }

    /// Where an older channel release comes from in the field: the running
    /// version was yanked after it was installed, and the resolver skips
    /// yanked versions. The line says so when the operator's condition does.
    #[test]
    fn version_summary_line_says_the_running_version_is_yanked() {
        let stack = json!({ "status": {
            "currentVersion": "0.2.80", "availableVersion": "0.2.79",
            "conditions": [{ "type": "YankedVersion", "status": "True", "reason": "Yanked",
                             "message": "currentVersion 0.2.80 is yanked: the CRD does not apply" }]
        }});
        let line = summary_for(&stack);
        assert!(line.contains("0.2.80 — yanked"), "{line}");
        assert!(line.contains("not yanked, 0.2.79"), "{line}");
        assert!(!line.contains("upgrade available"), "{line}");
    }

    /// Semver, not string order: `0.2.100` is newer than `0.2.99`, and a
    /// leading `v` on one side is the same version.
    #[test]
    fn version_summary_line_compares_by_semver() {
        let newer = json!({
            "status": { "currentVersion": "0.2.99", "availableVersion": "0.2.100" }
        });
        assert!(
            summary_for(&newer).contains("upgrade available: 0.2.100"),
            "{}",
            summary_for(&newer)
        );
        let same = json!({
            "status": { "currentVersion": "v0.2.80", "availableVersion": "0.2.80" }
        });
        assert_eq!(summary_for(&same), "Platform: v0.2.80");
    }

    /// FIRES: build metadata is not part of a version's precedence (SemVer
    /// §10), so `0.2.80+build.1` and `0.2.80` are one release. semver's `Ord`
    /// orders by it anyway, and the line called the channel's `0.2.80`
    /// "older than this one". Pre-release still orders, as it must.
    #[test]
    fn version_summary_line_ignores_build_metadata() {
        for (current, available) in [
            ("0.2.80+build.1", "0.2.80"),
            ("0.2.80", "0.2.80+build.1"),
            ("0.2.80+a", "v0.2.80+b"),
        ] {
            let stack = json!({
                "status": { "currentVersion": current, "availableVersion": available }
            });
            assert_eq!(
                summary_for(&stack),
                format!("Platform: {current}"),
                "{current} vs {available}"
            );
        }
        let rc = json!({
            "status": { "currentVersion": "0.2.53-rc.1+build.7", "availableVersion": "0.2.53" }
        });
        assert!(
            summary_for(&rc).contains("upgrade available: 0.2.53"),
            "{}",
            summary_for(&rc)
        );
        let newer_build = json!({
            "status": { "currentVersion": "0.2.80", "availableVersion": "0.2.81+build.1" }
        });
        assert!(
            summary_for(&newer_build).contains("upgrade available"),
            "{}",
            summary_for(&newer_build)
        );
    }

    /// A PlatformStack with nothing installed yet — no `currentVersion` —
    /// has nothing to upgrade FROM: the line names what the channel offers
    /// and does not call it an upgrade. (It used to, by string inequality.)
    #[test]
    fn version_summary_line_before_anything_is_installed_names_the_channels_release() {
        let stack = json!({ "status": { "availableVersion": "0.2.80" } });
        assert_eq!(
            summary_for(&stack),
            "Platform: (unset) — the channel's newest release: 0.2.80"
        );
    }

    /// A version that does not parse is neither an upgrade nor a downgrade:
    /// the line names what the channel offers and claims nothing about it.
    #[test]
    fn version_summary_line_claims_nothing_about_a_version_it_cannot_read() {
        let stack = json!({
            "status": { "currentVersion": "0.2.80", "availableVersion": "next" }
        });
        let line = summary_for(&stack);
        assert!(!line.contains("upgrade"), "{line}");
        assert!(line.contains("next"), "{line}");
    }

    #[test]
    fn version_summary_line_survives_a_status_that_is_not_there_yet() {
        // A PlatformStack whose controller has not written status once —
        // real during bootstrap, and the moment a reader is most likely to
        // run `status`.
        let line = summary_for(&json!({}));
        assert!(!line.is_empty());
    }

    #[test]
    fn unhealthy_conditions_keep_a_positive_condition_that_is_not_true() {
        let stack = json!({ "status": { "conditions": [
            { "type": "Synced", "status": "False", "reason": "SyncError", "message": "boom" },
            { "type": "UpstreamReachable", "status": "True", "reason": "Ok", "message": "" },
        ]}});
        let rows = rows_for(&stack);
        assert_eq!(rows.len(), 1, "{rows:?}");
        assert_eq!(rows[0].type_, "Synced");
    }

    #[test]
    fn unhealthy_conditions_keep_a_negative_condition_that_is_true() {
        // The case a naive `status != "True"` filter gets exactly backwards:
        // both of these are bad news precisely BECAUSE they are True, and a
        // reader who sees neither concludes the cluster is fine.
        let stack = json!({ "status": { "conditions": [
            { "type": "YankedVersion", "status": "True", "reason": "Yanked", "message": "0.2.19" },
            { "type": "NodeDiskPressure", "status": "True", "reason": "Low", "message": "3% left" },
        ]}});
        let rows = rows_for(&stack);
        assert_eq!(rows.len(), 2, "{rows:?}");
    }

    #[test]
    fn unhealthy_conditions_drop_a_negative_condition_that_is_false() {
        let stack = json!({ "status": { "conditions": [
            { "type": "YankedVersion", "status": "False", "reason": "Clean", "message": "" },
            { "type": "NodeDiskPressure", "status": "False", "reason": "Ok", "message": "" },
        ]}});
        assert!(rows_for(&stack).is_empty());
    }

    #[test]
    fn unhealthy_conditions_leave_the_two_that_have_their_own_surface_alone() {
        // `UpgradeAvailable` is on the version line and `MigrationPending`
        // gets a section that NAMES the plans. Repeating either here is not
        // redundancy that costs nothing — it is a second, vaguer report of
        // the same fact one line above a better one.
        let stack = json!({ "status": { "conditions": [
            { "type": "UpgradeAvailable", "status": "True", "reason": "New", "message": "" },
            { "type": "MigrationPending", "status": "True", "reason": "Await", "message": "" },
        ]}});
        assert!(rows_for(&stack).is_empty());
    }

    #[test]
    fn an_unclassified_condition_is_always_surfaced() {
        // The failure this defends against is silence, not noise. A
        // condition type this build has never heard of may be bad news at
        // `True` or at `False`; guessing either way can hide it forever,
        // and a stale row a human has to classify is the cheaper mistake.
        for status in ["True", "False", "Unknown"] {
            let stack = json!({ "status": { "conditions": [
                { "type": "SomethingNewShipped", "status": status, "reason": "", "message": "" },
            ]}});
            let rows = rows_for(&stack);
            assert_eq!(rows.len(), 1, "status={status} rows={rows:?}");
        }
    }

    #[test]
    fn unhealthy_conditions_of_a_healthy_stack_are_empty() {
        let stack = json!({ "status": { "conditions": [
            { "type": "Synced", "status": "True", "reason": "Ok", "message": "" },
            { "type": "UpstreamReachable", "status": "True", "reason": "Ok", "message": "" },
            { "type": "YankedVersion", "status": "False", "reason": "Clean", "message": "" },
        ]}});
        assert!(rows_for(&stack).is_empty());
    }

    #[test]
    fn the_two_conditions_a_healthy_cluster_carries_are_not_problems() {
        // The live regression, as observed: a healthy cluster reported
        // "2 condition(s) not healthy" naming `Ready=True` (the parent
        // Application IS healthy) and `UnauthorizedSourceModification=False`
        // (no foreign writer HAS been detected). Both readings were
        // inverted, both by the same omission.
        let stack = json!({ "status": { "conditions": [
            { "type": "Ready", "status": "True",
              "reason": "Healthy", "message": "parent platform Application reports Healthy" },
            { "type": "UnauthorizedSourceModification", "status": "False",
              "reason": "Clean", "message": "no foreign writer detected on spec.source" },
        ]}});
        assert!(rows_for(&stack).is_empty());
    }

    #[test]
    fn the_same_two_conditions_are_problems_when_they_invert() {
        // The other half, which is what makes the test above a
        // classification and not a suppression.
        let stack = json!({ "status": { "conditions": [
            { "type": "Ready", "status": "False",
              "reason": "Degraded", "message": "parent platform Application is Degraded" },
            { "type": "UnauthorizedSourceModification", "status": "True",
              "reason": "ForeignWriter", "message": "spec.source was written by argocd" },
        ]}});
        assert_eq!(rows_for(&stack).len(), 2);
    }

    // ---- WI-386 / WI-394 / WI-1006: the backup section, from the core's facts ----

    use chrono::{DateTime, TimeZone, Utc};

    /// The day the backup conditions' test times are on, at noon UTC:
    /// `frozen_now()` predates them by four months.
    fn sep23_noon() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 9, 23, 12, 0, 0).unwrap()
    }

    /// A fixed reference moment so relative-date tests do not drift with
    /// the wall clock.
    fn frozen_now() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 5, 24, 14, 30, 0).unwrap()
    }

    fn with_backup(enabled: bool, condition: Option<Value>) -> Value {
        let mut conditions = vec![json!({ "type": "Ready", "status": "True" })];
        conditions.extend(condition);
        json!({
            "spec": { "backup": { "enabled": enabled } },
            "status": { "conditions": conditions },
        })
    }

    fn backup_condition(status: &str, reason: &str, message: &str) -> Value {
        json!({ "type": "BackupHealthy", "status": status, "reason": reason,
                "message": message, "lastTransitionTime": "2026-09-23T03:10:05Z" })
    }

    fn with_retention(health: Option<Value>, retention: Option<Value>) -> Value {
        let mut conditions = vec![json!({ "type": "Ready", "status": "True" })];
        conditions.extend(health);
        conditions.extend(retention);
        json!({
            "spec": { "backup": { "enabled": true } },
            "status": { "conditions": conditions },
        })
    }

    fn retention_condition(status: &str, reason: &str, message: &str) -> Value {
        json!({ "type": "BackupRetention", "status": status, "reason": reason,
                "message": message, "lastTransitionTime": "2026-09-20T06:00:41Z" })
    }

    const UNSCHEDULABLE_MESSAGE: &str = "backup Job apprafter-backup-29312340: its pod \
        apprafter-backup-29312340-x7k2q has not been scheduled since 2026-09-23T03:00:04Z: \
        0/1 nodes are available: 1 Insufficient memory.";

    const NOT_PERMITTED_MESSAGE: &str = "retention is not enforced: the cluster's S3 key may not \
        delete, and the prune after the weekly check at 2026-09-20T06:00:41+00:00 was not \
        permitted: the storage refused to delete snapshot ecd0be32 (Remove(<snapshot/ecd0be3219>) \
        failed: client.RemoveObject: Access Denied.), so nothing was deleted. Run `apprafter \
        backup prune` with full credentials. The repository held 1.2 GiB in 42 snapshot(s) and \
        310512 blob(s) at 2026-09-20T06:00:44+00:00; +155.1 MiB, +7 snapshot(s), +11020 blob(s) \
        since 2026-09-13T06:00:40+00:00.";

    /// The section as the command prints it: the stack JSON converted to the
    /// core's view once, the core's facts derived from that view (the one
    /// decision path), the lines rendered here. `last_success` is what the
    /// lazy ConfigMap read would have answered.
    fn backup_lines_for(
        stack: &Value,
        last_success: Option<&str>,
        now: DateTime<Utc>,
    ) -> Vec<String> {
        let view = view(stack);
        let healthy = view.conditions.iter().find(|c| c.type_ == "BackupHealthy");
        let backups = apprafter_core::status::backups_view_with(&view, now, || {
            Ok(last_success.map(str::to_string))
        })
        .expect("the callback is best-effort and never refuses");
        backup_lines(&backups, healthy, now)
    }

    /// WI-394, the owner's words: `apprafter status` says only that backups
    /// are configured and working, and how long ago the last one ran.
    #[test]
    fn a_working_backup_is_one_short_line_with_the_age_of_the_last_backup() {
        let stack = with_backup(
            true,
            Some(backup_condition(
                "True",
                "Succeeded",
                "the last backup, Job apprafter-backup-29312340, succeeded at 2026-09-23T03:01:02Z",
            )),
        );
        // sep23_noon() is 2026-09-23T12:00:00Z.
        let lines = backup_lines_for(&stack, Some("2026-09-23T02:02:13+00:00"), sep23_noon());
        assert_eq!(
            lines,
            vec!["Backups: working — last backup 10 hours ago.".to_string()]
        );
        // No record to date it: still one line, and still working.
        assert_eq!(
            backup_lines_for(&stack, None, sep23_noon()),
            vec!["Backups: working.".to_string()]
        );
        assert_eq!(
            backup_lines_for(&stack, Some("not a time"), sep23_noon()),
            vec!["Backups: working.".to_string()]
        );
        // The operator's message is `backup status`'s detail, not this line's.
        assert!(!lines[0].contains("apprafter-backup-29312340"), "{lines:?}");
    }

    #[test]
    fn a_last_backup_ahead_of_this_clock_reads_as_just_now() {
        let stack = with_backup(true, Some(backup_condition("True", "Succeeded", "ok")));
        assert_eq!(
            backup_lines_for(&stack, Some("2026-09-23T12:02:00Z"), sep23_noon()),
            vec!["Backups: working — last backup just now.".to_string()]
        );
    }

    #[test]
    fn a_cluster_without_backups_says_so_in_one_line() {
        let lines = backup_lines_for(
            &with_backup(false, None),
            Some("2026-09-23T02:02:13+00:00"),
            frozen_now(),
        );
        assert_eq!(lines, vec!["Backups: not enabled.".to_string()]);
    }

    /// A failure still reads as one — briefly, in plain words, and pointing
    /// at the detail — or the summary would mask exactly what WI-386 was
    /// about: a backup that silently never ran.
    #[test]
    fn a_failing_backup_is_one_loud_line_that_names_the_cause_in_words() {
        let stack = with_backup(
            true,
            Some(backup_condition(
                "False",
                "RunnerUnschedulable",
                UNSCHEDULABLE_MESSAGE,
            )),
        );
        // The condition turned False at 03:10:05, about 9 hours before. A last-success
        // stamp changes nothing here: the age is a Working line's courtesy alone.
        let lines = backup_lines_for(&stack, Some("2026-09-22T02:02:13Z"), sep23_noon());
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert!(
            lines[0].contains(
                "Backups: FAILING for 9 hours — no node has room for the backup runner. See \
                 `apprafter backup status`."
            ),
            "{lines:?}"
        );
        // The operator's message and the next steps stay in `backup status`.
        assert!(!lines[0].contains("Insufficient memory"), "{lines:?}");
        assert!(!lines[0].contains("Next:"), "{lines:?}");
        assert!(!lines[0].contains("last backup"), "{lines:?}");
    }

    #[test]
    fn a_failure_with_no_transition_time_still_reads_as_failing() {
        let mut condition = backup_condition("False", "RunnerFailed", "m");
        condition
            .as_object_mut()
            .unwrap()
            .remove("lastTransitionTime");
        let lines = backup_lines_for(&with_backup(true, Some(condition)), None, sep23_noon());
        assert!(
            lines[0].contains(
                "Backups: FAILING — the last backup attempt failed. See `apprafter backup status`."
            ),
            "{lines:?}"
        );
    }

    #[test]
    fn a_backup_not_known_to_work_is_never_rendered_as_working() {
        for (reason, words) in [
            ("NoRunYet", "no backup has run yet"),
            (
                "StateUnreadable",
                "the operator cannot read the backup Jobs",
            ),
            (
                "ScheduleNotDeployed",
                "the backup schedule is not deployed yet",
            ),
        ] {
            let stack = with_backup(true, Some(backup_condition("Unknown", reason, "why")));
            let summary = backup_lines_for(&stack, None, frozen_now());
            assert_eq!(summary.len(), 1, "{reason}: {summary:?}");
            assert!(
                summary[0].contains(&format!("Backups: not known to be working — {words}.")),
                "{reason}: {summary:?}"
            );
            assert!(
                summary[0].ends_with("See `apprafter backup status`."),
                "{reason}: {summary:?}"
            );
        }
    }

    /// Parity of the weekly-check vs backup wording, for BOTH legacy output
    /// variants of every verdict this surface words — at a failing status
    /// (the fact's own `check_verdict`) and at Unknown, whose message the
    /// typed verdict does not carry and whose words read the typed platform
    /// condition. The status API can supply any persisted condition,
    /// whether or not today's operator authors it: an Unknown verdict whose
    /// message names `repository check …` says the *weekly check's* runner,
    /// not the backups'.
    #[test]
    fn a_verdict_words_the_weekly_check_or_the_backups_by_its_message() {
        for (reason, backup_message, check_message, backup_words, check_words) in [
            (
                "RunnerOOMKilled",
                "Job apprafter-system/apprafter-backup-29871 was OOMKilled",
                "repository check Job apprafter-backup-check-29310000 was OOMKilled",
                "the backup runner was killed at its memory limit",
                "the weekly check's runner was killed at its memory limit",
            ),
            (
                "ScheduleSuspended",
                "CronJob apprafter-system/apprafter-backup is suspended: no scheduled backup \
                 runs until its spec.suspend is cleared",
                "CronJob apprafter-system/apprafter-backup-check is suspended: no scheduled \
                 repository check runs until its spec.suspend is cleared",
                "the backup schedule is suspended",
                "the weekly check's schedule is suspended",
            ),
            (
                "RunnerUnschedulable",
                "backup Job apprafter-backup-29312340: its pod has not been scheduled",
                "repository check Job apprafter-backup-check-29310000: its pod has not been \
                 scheduled",
                "no node has room for the backup runner",
                "no node has room for the weekly check's runner",
            ),
            (
                "DeadlineExceeded",
                "backup Job apprafter-backup-29312340: failed at 2026-09-21T06:12:00Z \
                 (DeadlineExceeded)",
                "repository check Job apprafter-backup-check-29310000: failed at \
                 2026-09-21T06:12:00Z (DeadlineExceeded)",
                "a backup Job ran into its deadline",
                "the weekly check Job ran into its deadline",
            ),
            (
                "Failed",
                "backup Job apprafter-backup-29312340: failed",
                "repository check Job apprafter-backup-check-29310000: failed",
                "a backup Job failed",
                "the weekly check Job failed",
            ),
        ] {
            for status in ["False", "Unknown"] {
                let backup =
                    with_backup(true, Some(backup_condition(status, reason, backup_message)));
                let lines = backup_lines_for(&backup, None, sep23_noon());
                assert!(
                    lines[0].contains(&format!("— {backup_words}.")),
                    "{status}/{reason} backup message: {lines:?}"
                );
                let check =
                    with_backup(true, Some(backup_condition(status, reason, check_message)));
                let lines = backup_lines_for(&check, None, sep23_noon());
                assert!(
                    lines[0].contains(&format!("— {check_words}.")),
                    "{status}/{reason} check message: {lines:?}"
                );
                // One message, one naming: neither line says both.
                assert!(
                    !lines[0].contains(&format!("— {backup_words}.")),
                    "{status}/{reason} check message must not word the backups: {lines:?}"
                );
            }
        }
    }

    #[test]
    fn a_reason_this_build_does_not_know_is_named_as_it_is_in_the_summary() {
        let stack = with_backup(true, Some(backup_condition("False", "SomethingNew", "why")));
        let lines = backup_lines_for(&stack, None, frozen_now());
        assert!(lines[0].contains("FAILING"), "{lines:?}");
        assert!(lines[0].contains("— SomethingNew."), "{lines:?}");
    }

    /// Found by review: the operator gives the weekly check's troubles the
    /// same reasons as the backups', so a suspended check read "the backup
    /// schedule is suspended" while the nightly backups ran.
    #[test]
    fn the_weekly_checks_troubles_are_not_called_the_backups() {
        for (reason, message, words) in [
            (
                "ScheduleSuspended",
                "CronJob apprafter-system/apprafter-backup-check is suspended: no scheduled \
                 repository check runs until its spec.suspend is cleared",
                "the weekly check's schedule is suspended",
            ),
            (
                "ScheduleSuspended",
                "CronJob apprafter-system/apprafter-backup is suspended: no scheduled backup \
                 runs until its spec.suspend is cleared",
                "the backup schedule is suspended",
            ),
            (
                "DeadlineExceeded",
                "repository check Job apprafter-backup-check-29310000: failed at \
                 2026-09-21T06:12:00Z (DeadlineExceeded)",
                "the weekly check Job ran into its deadline",
            ),
            (
                "RunnerUnschedulable",
                "repository check Job apprafter-backup-check-29310000: its pod has not been \
                 scheduled",
                "no node has room for the weekly check's runner",
            ),
            (
                "Failed",
                "backup Job apprafter-backup-29312340: failed",
                "a backup Job failed",
            ),
        ] {
            let stack = with_backup(true, Some(backup_condition("False", reason, message)));
            let lines = backup_lines_for(&stack, None, sep23_noon());
            assert!(
                lines[0].contains(&format!("— {words}. See")),
                "{reason}: {lines:?}"
            );
        }
    }

    #[test]
    fn enabled_backups_with_no_condition_do_not_read_as_fine() {
        // An operator from before the condition existed. Silence here would
        // be read as "nothing wrong".
        let lines = backup_lines_for(&with_backup(true, None), None, frozen_now());
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert!(lines[0].contains("does not report"), "{lines:?}");
        assert!(lines[0].contains("`apprafter backup status`"), "{lines:?}");
    }

    /// Found by review: after a rollback below the release whose operator
    /// writes these conditions, the older operator carries them forward
    /// untouched — it copies `status.conditions` and upserts only its own
    /// types — so the last `True` stayed on the stack, re-evaluated by
    /// nothing, and this printed "Backups: healthy" over a runner that no
    /// longer ran. (`backup status`'s side of this, and the platform table's,
    /// stay with the detail paths in `commands::platform`.)
    #[test]
    fn backup_conditions_left_by_a_newer_operator_are_not_read_as_current() {
        let mut stack = with_retention(
            Some(backup_condition(
                "True",
                "Succeeded",
                "the last backup, Job apprafter-backup-29312340, succeeded at 2026-09-23T03:01:02Z",
            )),
            Some(retention_condition(
                "True",
                "Pruned",
                "forgot 2 snapshot(s)",
            )),
        );
        stack["status"]["currentVersion"] = json!("0.2.79");
        let lines = backup_lines_for(&stack, Some("2026-09-23T02:02:13Z"), frozen_now());
        let text = lines.join("\n");
        assert_eq!(lines.len(), 1, "{text}");
        assert!(!text.contains("working"), "{text}");
        assert!(!text.contains("Retention"), "{text}");
        assert!(text.contains("does not report"), "{text}");
        assert!(text.contains("platform 0.2.79"), "{text}");
        assert!(text.contains("not current"), "{text}");
        assert!(text.contains("`apprafter backup status`"), "{text}");

        // From the release that writes them on, they are read as they are.
        for version in [
            apprafter_core::platform::BACKUP_CONDITIONS_SINCE,
            "0.2.81",
            "0.3.0",
            "v0.2.80",
        ] {
            stack["status"]["currentVersion"] = json!(version);
            assert_eq!(
                backup_lines_for(&stack, None, frozen_now()),
                vec!["Backups: working.".to_string()],
                "{version}"
            );
        }
        // A version that does not parse proves nothing either way: the
        // condition is read rather than hidden.
        for version in [json!("main"), json!(""), Value::Null] {
            stack["status"]["currentVersion"] = version.clone();
            assert_eq!(
                backup_lines_for(&stack, None, frozen_now()),
                vec!["Backups: working.".to_string()],
                "{version}"
            );
        }
    }

    #[test]
    fn an_old_release_with_no_condition_and_backups_off_says_the_usual() {
        let mut off = with_backup(false, None);
        off["status"]["currentVersion"] = json!("0.2.60");
        assert_eq!(
            backup_lines_for(&off, None, frozen_now()),
            vec!["Backups: not enabled.".to_string()]
        );
        let mut on = with_backup(true, None);
        on["status"]["currentVersion"] = json!("0.2.60");
        let text = backup_lines_for(&on, None, frozen_now()).join("\n");
        assert!(text.contains("does not report"), "{text}");
        assert!(!text.contains("not current"), "nothing was left: {text}");
    }

    // ---- WI-389: retention, under the same section ----

    /// The recommended setup: backups healthy, retention not enforced. Both
    /// say so, and the healthy line does not swallow the warning.
    #[test]
    fn a_key_that_may_not_delete_is_loud_beside_healthy_backups() {
        let stack = with_retention(
            Some(backup_condition(
                "True",
                "Succeeded",
                "the last backup succeeded",
            )),
            Some(retention_condition(
                "False",
                "PruneNotPermitted",
                NOT_PERMITTED_MESSAGE,
            )),
        );
        // `apprafter status`, before anyone prunes from outside: two short
        // lines, and the second is the warning.
        let summary = backup_lines_for(&stack, None, sep23_noon());
        assert_eq!(summary.len(), 2, "{summary:?}");
        assert_eq!(summary[0], "Backups: working.");
        assert!(
            summary[1].contains(
                "Retention: NOT ENFORCED — the cluster's S3 key may not delete, and `apprafter \
                 backup prune` has not run, so the repository keeps growing. See `apprafter \
                 backup status`."
            ),
            "{summary:?}"
        );
        assert!(!summary[1].contains("+155.1 MiB"), "{summary:?}");
        // The recommended setup once it is followed: the operator prunes from
        // outside on a weekly cadence, and `apprafter status` stays quiet.
        let mut pruned = stack.clone();
        pruned["metadata"] = json!({ "annotations": {
            "apprafter.io/last-prune": "2026-09-19T08:00:00Z" } });
        assert_eq!(
            backup_lines_for(&pruned, None, sep23_noon()),
            vec!["Backups: working.".to_string()]
        );
        // A prune that stopped happening is said, with when it last ran.
        pruned["metadata"]["annotations"]["apprafter.io/last-prune"] =
            json!("2026-09-01T08:00:00Z");
        let summary = backup_lines_for(&pruned, None, sep23_noon());
        assert!(
            summary[1].contains(
                "Retention: NOT ENFORCED — the cluster's S3 key may not delete, and `apprafter \
                 backup prune` last ran 22 days ago."
            ),
            "{summary:?}"
        );
    }

    /// The explicit opt-out is stated as a choice, not as a failure.
    #[test]
    fn retention_chosen_to_run_outside_the_cluster_is_not_called_failing() {
        let stack = with_retention(
            Some(backup_condition("True", "Succeeded", "ok")),
            Some(retention_condition(
                "False",
                "EnforcedOutsideCluster",
                "spec.backup.retention.enforce is operator",
            )),
        );
        // A choice, and not a problem while it is made: quiet in
        // `apprafter status` for as long as `apprafter backup prune` runs.
        let mut pruned = stack.clone();
        pruned["metadata"] = json!({ "annotations": {
            "apprafter.io/last-prune": "2026-09-22T08:00:00Z" } });
        assert_eq!(
            backup_lines_for(&pruned, None, sep23_noon()),
            vec!["Backups: working.".to_string()]
        );
        // Chosen, and then never done: nothing prunes, and that is said.
        let summary = backup_lines_for(&stack, None, sep23_noon());
        assert!(
            summary[1].contains(
                "Retention: NOT ENFORCED — nothing in the cluster prunes, by choice, and \
                 `apprafter backup prune` has not run, so the repository keeps growing."
            ),
            "{summary:?}"
        );
    }

    #[test]
    fn enforced_retention_adds_nothing_anywhere() {
        let stack = with_retention(
            Some(backup_condition("True", "Succeeded", "ok")),
            Some(retention_condition(
                "True",
                "Pruned",
                "the prune after the weekly check at t: forgot 2 snapshot(s)",
            )),
        );
        // `apprafter status`: the one Backups line, and no Retention line.
        assert_eq!(
            backup_lines_for(&stack, None, frozen_now()),
            vec!["Backups: working.".to_string()]
        );
    }

    #[test]
    fn every_retention_problem_reads_as_one_short_line() {
        for (status, reason, line) in [
            (
                "False",
                "PruneFailed",
                "Retention: NOT ENFORCED — the last prune failed.",
            ),
            (
                "False",
                "CheckOff",
                "Retention: NOT ENFORCED — the weekly check is off, and the prune runs after it.",
            ),
            (
                "False",
                "CheckFailed",
                "Retention: NOT ENFORCED — the weekly check did not pass, and only a check that \
                 passes prunes.",
            ),
            (
                "Unknown",
                "RecordUnreadable",
                "Retention: not known — the operator cannot read the backup runner's record, or \
                 does not understand it.",
            ),
            (
                "False",
                "SomethingNew",
                "Retention: NOT ENFORCED — SomethingNew.",
            ),
            (
                // A reason this build has never worded, at a status it
                // cannot judge either: still named as it is, never swallowed.
                "Unknown",
                "SomethingNew",
                "Retention: not known — SomethingNew.",
            ),
        ] {
            let stack = with_retention(
                Some(backup_condition("True", "Succeeded", "ok")),
                Some(retention_condition(
                    status,
                    reason,
                    "the operator's long message",
                )),
            );
            let lines = backup_lines_for(&stack, None, frozen_now());
            assert_eq!(lines.len(), 2, "{reason}: {lines:?}");
            assert!(
                lines[1].contains(&format!("{line} See `apprafter backup status`.")),
                "{reason}: {lines:?}"
            );
            assert!(
                !lines[1].contains("the operator's long message"),
                "{reason}: {lines:?}"
            );
        }
    }

    /// A check that did not pass is said once: the Backups line names it,
    /// and retention waits on that same check.
    #[test]
    fn a_failed_check_is_not_said_twice() {
        let stack = with_retention(
            Some(backup_condition("False", "RepositoryCheckFailed", "m")),
            Some(retention_condition("False", "CheckFailed", "m")),
        );
        let lines = backup_lines_for(&stack, None, sep23_noon());
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert!(
            lines[0].contains("the weekly repository check failed"),
            "{lines:?}"
        );
    }

    /// The operator builds both verdicts from one read; when it fails, the
    /// Backups line says so once.
    #[test]
    fn unreadable_backup_objects_are_not_said_twice() {
        let stack = with_retention(
            Some(backup_condition("Unknown", "StateUnreadable", "m")),
            Some(retention_condition("Unknown", "RecordUnreadable", "m")),
        );
        let lines = backup_lines_for(&stack, None, sep23_noon());
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert!(
            lines[0].contains("cannot read the backup Jobs"),
            "{lines:?}"
        );
    }

    /// Found by review: a check that never records, because its CronJob is
    /// gone or the runner cannot write its record, left retention "not known
    /// yet" for good while `apprafter status` said nothing.
    #[test]
    fn retention_not_judged_for_longer_than_a_week_is_said() {
        // The fixture's transition is 2026-09-20 06:00:41: three days before
        // sep23_noon() is the first week after enabling, and quiet.
        for (reason, what) in [
            ("NoCheckYet", "no weekly check has recorded a result"),
            ("NoPruneYet", "no prune is recorded after the last check"),
        ] {
            let stack = with_retention(
                Some(backup_condition("True", "Succeeded", "ok")),
                Some(retention_condition("Unknown", reason, "why")),
            );
            assert_eq!(
                backup_lines_for(&stack, None, sep23_noon()).len(),
                1,
                "{reason}"
            );
            let a_month_on = Utc.with_ymd_and_hms(2026, 10, 20, 12, 0, 0).unwrap();
            let lines = backup_lines_for(&stack, None, a_month_on);
            assert_eq!(lines.len(), 2, "{reason}: {lines:?}");
            assert!(
                lines[1].contains(&format!(
                    "Retention: not known for 1 month — {what}. See `apprafter backup status`."
                )),
                "{reason}: {lines:?}"
            );
            // No time to measure from: not assumed recent.
            let mut untimed = stack.clone();
            untimed["status"]["conditions"][2]
                .as_object_mut()
                .unwrap()
                .remove("lastTransitionTime");
            let lines = backup_lines_for(&untimed, None, sep23_noon());
            assert_eq!(lines.len(), 2, "{reason}: {lines:?}");
            assert!(
                lines[1].contains(&format!("Retention: not known — {what}.")),
                "{reason}: {lines:?}"
            );
        }
    }

    #[test]
    fn retention_not_known_yet_is_never_rendered_as_enforced() {
        // Before the first weekly check is the normal state after enabling
        // or upgrading, so `apprafter status` waits for it quietly; a record
        // the operator cannot read is a problem, and says so.
        for (reason, lines_expected) in [
            ("NoCheckYet", 1),
            ("NoPruneYet", 1),
            ("RecordUnreadable", 2),
        ] {
            let stack = with_retention(
                Some(backup_condition("True", "Succeeded", "ok")),
                Some(retention_condition("Unknown", reason, "why")),
            );
            let summary = backup_lines_for(&stack, None, frozen_now());
            assert_eq!(summary.len(), lines_expected, "{reason}: {summary:?}");
        }
    }

    #[test]
    fn an_operator_that_does_not_report_retention_is_named_once() {
        // An operator that reports neither condition is named once, by the
        // Backups line; retention adds nothing to it.
        let neither = with_retention(None, None);
        let lines = backup_lines_for(&neither, None, frozen_now());
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert!(lines[0].contains("does not report"), "{lines:?}");
    }

    /// Every `BackupRetention` reason the operator writes is decided —
    /// through the core's facts, not a table here: quiet only for the
    /// enforced pair, a line (pointing at the detail) for every other one,
    /// at an age past every grace. The operator is a separate workspace, so
    /// its reasons are read out of its source; a reason added there fails
    /// here until somebody decides.
    #[test]
    fn every_retention_reason_the_operator_writes_renders_a_line_when_attention() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../operator/operator-controllers/platform-stack/src/backup_retention.rs");
        let src =
            std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        let reasons: Vec<String> = src
            .lines()
            .filter_map(|l| l.trim().strip_prefix("pub const REASON_"))
            .filter_map(|l| l.split_once("= \""))
            .filter_map(|(_, rest)| rest.split_once('"'))
            .map(|(name, _)| name.to_string())
            .collect();
        assert!(
            reasons.len() >= 10,
            "only {reasons:?} parsed out of {} — the declaration shape changed",
            path.display()
        );
        let a_month_on = Utc.with_ymd_and_hms(2026, 10, 20, 12, 0, 0).unwrap();
        for reason in reasons
            .iter()
            .filter(|r| !matches!(r.as_str(), "Pruned" | "NothingToPrune"))
        {
            let stack = with_retention(
                Some(backup_condition("True", "Succeeded", "ok")),
                Some(retention_condition("Unknown", reason, "why")),
            );
            let lines = backup_lines_for(&stack, None, a_month_on);
            assert_eq!(lines.len(), 2, "{reason}: {lines:?}");
            assert!(lines[1].contains("Retention:"), "{reason}: {lines:?}");
            assert!(
                lines[1].ends_with("See `apprafter backup status`."),
                "{reason}: {lines:?}"
            );
        }
        // The enforced pair: decided quiet, at any age.
        for reason in ["Pruned", "NothingToPrune"] {
            let stack = with_retention(
                Some(backup_condition("True", "Succeeded", "ok")),
                Some(retention_condition("True", reason, "why")),
            );
            assert_eq!(
                backup_lines_for(&stack, None, a_month_on),
                vec!["Backups: working.".to_string()],
                "{reason}"
            );
        }
    }

    /// "for 3 hours", not "3 hours ago": the failing and pending lines speak
    /// of a span, not a moment.
    #[test]
    fn how_long_reads_as_a_span_not_as_a_moment() {
        let now = sep23_noon();
        assert_eq!(
            for_how_long("2026-09-23T09:00:00Z", now).as_deref(),
            Some("for 3 hours")
        );
        assert_eq!(
            for_how_long("2026-09-20T12:00:00Z", now).as_deref(),
            Some("for 3 days")
        );
        assert_eq!(
            for_how_long("2026-09-23T11:59:50Z", now).as_deref(),
            Some("just now")
        );
        // A clock ahead of this one, or a time that does not parse: no span.
        assert_eq!(for_how_long("2026-09-23T13:00:00Z", now), None);
        assert_eq!(for_how_long("yesterday", now), None);
    }
}
