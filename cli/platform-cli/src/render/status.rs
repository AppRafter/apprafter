// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! How `apprafter status` shows the platform section (D.5 d2b, WI-1001): the one line naming
//! the running release, and the filtered warning table of the conditions a reader of this
//! surface should look at. Everything renders from the core's [`PlatformStackView`] — the
//! command converts the PlatformStack it read into the view exactly once, and nothing here
//! parses raw JSON again — so the same functions render a future ClusterHalf's `platform`
//! view unchanged.
//!
//! The full, unfiltered table is `platform status`'s
//! ([`crate::render::platform`]); this surface answers "is anything wrong"
//! and borrows its row and table helpers from there, so the row and
//! version rules exist once.

use apprafter_core::platform::{ConditionPolarity, NAMESPACE, PlatformStackView};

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
}
