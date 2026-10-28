// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! How the CLI shows the core's platform report (D.5 overview B5, B11): `platform status`'s
//! detail view, `platform autoscale show`, `platform env show`, and the condition table
//! `status` borrows. Every word the CLI prints about the PlatformStack is here; the report holds
//! facts only, and the output is what it was before D.5 (d5-a2's goldens).

use apprafter_core::platform::Components;
use apprafter_core::platform::{
    ClusterDefaults, ConditionView, HistoryEntry, PlatformDetail, PlatformStackView, NAME,
    NAMESPACE,
};
use chrono::{DateTime, Utc};
use cli_core::timefmt::format_timestamp_with_relative;
use tabled::settings::{object::Columns, Modify, Width};
use tabled::{Table, Tabled};

/// Shown after every `platform env` output so operators aren't misled: the default env is a CLI
/// convenience, not a rendering gate (ADR 0044).
pub(crate) const SOFT_ENV_NOTE: &str =
    "(soft default — preselects the `apprafter app add` env picker; it does NOT \
     change rendering. An app added without `--env` is still base-only.)";

/// What `platform autoscale show` prints under the mode it read.
const AUTOSCALE_MODES: &str = "\nModes:\n\
     \u{2022} full      VPA applies both CPU and memory recommendations (up and down)\n\
     \u{2022} up-only   VPA scales resources up but never below the platform seed\n\
     \u{2022} off       VPA recommendations recorded but NOT applied to pods\n\
     \n\
     Set with: apprafter platform autoscale set <full|up-only|off>";

/// What the Components section says when the operator named no version (B13): an empty
/// table would read as "no components".
const COMPONENTS_NOT_REPORTED: &str = "component versions not reported by the operator";
/// A component the operator named no version for.
const NOT_REPORTED: &str = "not reported";

/// One row of a condition table: the operator's words, a row the running release's operator no
/// longer re-evaluates marked as such.
#[derive(Tabled, Debug)]
pub(crate) struct ConditionRow {
    #[tabled(rename = "TYPE")]
    pub(crate) type_: String,
    #[tabled(rename = "STATUS")]
    pub(crate) status: String,
    #[tabled(rename = "REASON")]
    pub(crate) reason: String,
    #[tabled(rename = "MESSAGE")]
    pub(crate) message: String,
}

#[derive(Tabled)]
struct HistoryRow {
    #[tabled(rename = "APPLIED AT")]
    applied_at: String,
    #[tabled(rename = "VERSION")]
    version: String,
    #[tabled(rename = "OUTCOME")]
    outcome: String,
}

/// `platform status`'s detail view of `detail`, one entry per printed line (a table is one
/// entry); `now` ages its times.
pub(crate) fn status_lines(detail: &PlatformDetail, now: DateTime<Utc>) -> Vec<String> {
    let versions = &detail.view.versions;
    let or_unset = |v: &Option<String>| v.clone().unwrap_or_else(|| "(unset)".to_string());
    let last_check = versions
        .last_upstream_check
        .as_deref()
        .map(|s| format_timestamp_with_relative(s, now))
        .unwrap_or_else(|| "(never)".to_string());
    let mut lines = vec![
        format!(
            "PlatformStack {NAMESPACE}/{NAME} — tier {}",
            detail.tier.unwrap_or(0)
        ),
        format!(
            "  channel:     {}",
            detail.channel.as_deref().unwrap_or("stable")
        ),
        format!(
            "  pin:         {}",
            detail.pin.as_deref().unwrap_or("(unpinned)")
        ),
        format!("  autoUpgrade: {}", detail.auto_upgrade.unwrap_or(false)),
        String::new(),
        "Versions:".to_string(),
        format!("  current:   {}", or_unset(&versions.current)),
        format!("  target:    {}", or_unset(&versions.target)),
        format!("  available: {}", or_unset(&versions.available)),
        format!("  lastCheck: {last_check}"),
        String::new(),
    ];
    // The full table, unfiltered: this command is the detail view, and an operator reading it
    // wants to see a condition sitting at `True` as much as one that is not. `apprafter status`
    // takes the filtered view off the same conditions. Backups are two of these rows and
    // nothing more: the detail, and what to run next, is `apprafter backup status` (WI-394).
    let conditions = condition_rows(&detail.view);
    if conditions.is_empty() {
        lines.push("Conditions: (none)".to_string());
    } else {
        lines.push("Conditions:".to_string());
        lines.push(render_conditions_table(&conditions));
    }
    lines.push(String::new());
    lines.extend(components_lines(&detail.components));
    lines.push(String::new());
    let history = history_rows(&detail.history, now, 5);
    if history.is_empty() {
        lines.push("Recent history: (none)".to_string());
    } else {
        lines.push(format!("Recent history (last {}):", history.len()));
        lines.push(Table::new(&history).to_string());
    }
    lines
}

/// B13: the Components section — a heading that says when the operator named no version,
/// then one row per component: its name, its version or "not reported", and "Frozen at
/// <pin>" when `platform freeze` holds it.
pub(crate) fn components_lines(c: &Components) -> Vec<String> {
    let mut lines = vec![if c.versions_reported {
        "Components:".to_string()
    } else {
        format!("Components: {COMPONENTS_NOT_REPORTED}")
    }];
    let name_w = widest(c.rows.iter().map(|r| r.name.as_str()));
    let version_w = widest(
        c.rows
            .iter()
            .map(|r| r.version.as_deref().unwrap_or(NOT_REPORTED)),
    );
    for row in &c.rows {
        let version = row.version.as_deref().unwrap_or(NOT_REPORTED);
        lines.push(match row.frozen_at.as_deref() {
            Some(pin) => {
                format!(
                    "  {:<name_w$}  {version:<version_w$}  Frozen at {pin}",
                    row.name
                )
            }
            None => format!("  {:<name_w$}  {version}", row.name),
        });
    }
    lines
}

/// The widest of `texts`, in characters (the columns' alignment).
fn widest<'a>(texts: impl Iterator<Item = &'a str>) -> usize {
    texts.map(|t| t.chars().count()).max().unwrap_or(0)
}

/// Every condition of `view` as a row, the not-current ones marked.
pub(crate) fn condition_rows(view: &PlatformStackView) -> Vec<ConditionRow> {
    let running = view.versions.current.as_deref().unwrap_or_default();
    view.conditions
        .iter()
        .map(|c| condition_row(c, running))
        .collect()
}

/// One condition as a row; `running` is the release a not-current mark names.
pub(crate) fn condition_row(c: &ConditionView, running: &str) -> ConditionRow {
    let message = if c.not_current {
        let what = if c.type_ == "ReconcileStalled" {
            "stalled reconciles"
        } else {
            "on backups"
        };
        format!(
            "NOT CURRENT: left by a newer release; the operator of platform {running} does not \
             report {what}. It last said: {}",
            c.message
        )
    } else {
        c.message.clone()
    };
    ConditionRow {
        type_: c.type_.clone(),
        status: c.status.clone(),
        reason: c.reason.clone(),
        message,
    }
}

/// Render the conditions table sized to the operator's terminal. Without sizing the `MESSAGE`
/// column dominates (some operator-controller messages run hundreds of characters); a flat
/// 60-column wrap blew out narrow terminals. The budget subtracts the other three columns'
/// widths plus the frame, then wraps MESSAGE to it. Off a terminal (CI, pipes) the width is
/// 100 columns.
pub(crate) fn render_conditions_table(conditions: &[ConditionRow]) -> String {
    let terminal_width = terminal_width_or_default();
    // Compute the visible width each non-message column will
    // claim: max(header, cells). Plus 3 separators (` | `) of
    // 3 chars each × column gaps.
    let type_w = column_width(conditions, |r| &r.type_, "TYPE");
    let status_w = column_width(conditions, |r| &r.status, "STATUS");
    let reason_w = column_width(conditions, |r| &r.reason, "REASON");
    // Tabled adds borders / paddings; budget 12 char overhead
    // empirically (4 columns × 3-char gap + outer borders).
    let overhead = 12usize;
    let used = type_w + status_w + reason_w + overhead;
    let message_budget = terminal_width.saturating_sub(used).max(20);
    let mut t = Table::new(conditions);
    t.with(Modify::new(Columns::one(3)).with(Width::wrap(message_budget)));
    t.to_string()
}

fn column_width<F: Fn(&ConditionRow) -> &str>(
    rows: &[ConditionRow],
    field: F,
    header: &str,
) -> usize {
    rows.iter()
        .map(|r| field(r).len())
        .max()
        .unwrap_or(0)
        .max(header.len())
}

/// Look up the operator's terminal width with sane fallbacks
/// — `terminal_size` for TTYs, 100 when stdout is piped or
/// the lookup fails. 100 keeps tables readable on common CI
/// log capture without surprising sprawl.
fn terminal_width_or_default() -> usize {
    match terminal_size::terminal_size() {
        Some((terminal_size::Width(w), _)) => w as usize,
        None => 100,
    }
}

/// The first `take` history entries (the core keeps them newest first), their times aged at
/// `now`; an entry with no time, or an empty one, shows none.
fn history_rows(history: &[HistoryEntry], now: DateTime<Utc>, take: usize) -> Vec<HistoryRow> {
    history
        .iter()
        .take(take)
        .map(|e| HistoryRow {
            applied_at: match e.applied_at.as_deref() {
                None | Some("") => String::new(),
                Some(raw) => format_timestamp_with_relative(raw, now),
            },
            version: e.version.clone(),
            outcome: e.outcome.clone(),
        })
        .collect()
}

/// `platform autoscale show`: the mode, or the operator's default, and the modes.
pub(crate) fn autoscale_lines(defaults: &ClusterDefaults) -> Vec<String> {
    vec![
        format!(
            "Autoscale mode: {}",
            defaults.autoscale.as_deref().unwrap_or("full (default)")
        ),
        AUTOSCALE_MODES.to_string(),
    ]
}

/// `platform env show`: the default environment, or that there is none, and the note.
pub(crate) fn env_lines(defaults: &ClusterDefaults) -> Vec<String> {
    vec![
        match defaults.default_environment.as_deref() {
            Some(env) => format!("Default environment: {env}"),
            None => "Default environment: (unset)".to_string(),
        },
        SOFT_ENV_NOTE.to_string(),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use apprafter_core::platform::{detail, view};
    use apprafter_core::platform::{Component, Components};
    use chrono::TimeZone;
    use serde_json::json;

    fn frozen_now() -> DateTime<Utc> {
        // A fixed reference moment so relative-date tests
        // don't drift with wall-clock — picks a known
        // RFC3339 timestamp the helpers can subtract from.
        Utc.with_ymd_and_hms(2026, 5, 24, 14, 30, 0).unwrap()
    }

    /// A not-current row names the release whose operator does not report it, and what.
    #[test]
    fn a_not_current_row_says_which_release_does_not_report_it() {
        let stack = json!({ "status": { "currentVersion": "0.2.9", "conditions": [
            { "type": "BackupHealthy", "status": "True",
              "reason": "BackupSucceeded", "message": "ok" },
            { "type": "ReconcileStalled", "status": "True",
              "reason": "ReconcileTimedOut", "message": "abandoned" },
            { "type": "Ready", "status": "True", "reason": "Healthy", "message": "fine" },
        ]}});
        let rows = condition_rows(&view(&stack));
        let messages: Vec<&str> = rows.iter().map(|r| r.message.as_str()).collect();
        assert_eq!(
            messages,
            [
                "NOT CURRENT: left by a newer release; the operator of platform 0.2.9 does not \
                 report on backups. It last said: ok",
                "NOT CURRENT: left by a newer release; the operator of platform 0.2.9 does not \
                 report stalled reconciles. It last said: abandoned",
                "fine",
            ]
        );
    }

    /// B13: no version from the operator is said in words — never an empty table — and a frozen
    /// component is still a row.
    #[test]
    fn components_say_not_reported_never_an_empty_table() {
        let none = Components {
            versions_reported: false,
            rows: vec![],
        };
        assert_eq!(
            components_lines(&none),
            ["Components: component versions not reported by the operator"]
        );
        let frozen = Components {
            versions_reported: false,
            rows: vec![Component {
                name: "cert-manager".into(),
                version: None,
                frozen_at: Some("1.16.2".into()),
            }],
        };
        assert_eq!(
            components_lines(&frozen),
            [
                "Components: component versions not reported by the operator",
                "  cert-manager  not reported  Frozen at 1.16.2",
            ]
        );
    }

    /// B13: one row per component, names and versions aligned, each pin named.
    #[test]
    fn components_align_and_name_their_pins() {
        let row = |name: &str, version: Option<&str>, pin: Option<&str>| Component {
            name: name.into(),
            version: version.map(str::to_string),
            frozen_at: pin.map(str::to_string),
        };
        let c = Components {
            versions_reported: true,
            rows: vec![
                row("apprafter-operator", Some("0.2.51"), None),
                row("argocd", Some("7.7.7"), None),
                row("cert-manager", Some("1.16.2"), Some("1.16.2")),
                row("traefik", None, Some("2.11.0")),
            ],
        };
        assert_eq!(
            components_lines(&c),
            [
                "Components:",
                "  apprafter-operator  0.2.51",
                "  argocd              7.7.7",
                "  cert-manager        1.16.2        Frozen at 1.16.2",
                "  traefik             not reported  Frozen at 2.11.0",
            ]
        );
    }

    #[test]
    fn print_status_handles_minimal_object() {
        // PlatformStack with only spec, no status (fresh CR).
        // Must not panic; should gracefully print "(unset)" /
        // "(none)" placeholders.
        let obj = json!({
            "spec": { "channel": "stable", "values": { "tier": 1 } }
        });
        let _ = status_lines(&detail(&obj), frozen_now());
    }

    #[test]
    fn print_status_renders_full_object() {
        // Smoke test for the happy path — all sections populated.
        let obj = json!({
            "spec": {
                "channel": "stable",
                "autoUpgrade": true,
                "pin": "0.1.35",
                "values": { "tier": 1 }
            },
            "status": {
                "currentVersion": "0.1.35",
                "targetVersion": "0.1.35",
                "availableVersion": "0.1.38",
                "lastUpstreamCheck": "2026-05-23T22:30:00Z",
                "conditions": [
                    { "type": "Ready", "status": "True", "reason": "Healthy", "message": "ok" }
                ],
                "versionHistory": [
                    { "appliedAt": "2026-05-23T21:00:00Z", "version": "0.1.34", "outcome": "succeeded" }
                ]
            }
        });
        let _ = status_lines(&detail(&obj), frozen_now());
    }

    #[test]
    fn collect_history_rows_sorts_by_applied_at_desc() {
        // Source data deliberately out-of-order to assert the
        // sort actually fires (instead of merely preserving
        // declaration order which happens to be sorted).
        let status = json!({
            "versionHistory": [
                { "appliedAt": "2026-05-20T10:00:00Z", "version": "0.1.30", "outcome": "succeeded" },
                { "appliedAt": "2026-05-24T10:00:00Z", "version": "0.1.40", "outcome": "succeeded" },
                { "appliedAt": "2026-05-22T10:00:00Z", "version": "0.1.35", "outcome": "succeeded" }
            ]
        });
        let rows = history_rows(
            &detail(&json!({ "status": status })).history,
            frozen_now(),
            10,
        );
        let versions: Vec<&str> = rows.iter().map(|r| r.version.as_str()).collect();
        assert_eq!(versions, vec!["0.1.40", "0.1.35", "0.1.30"]);
    }

    #[test]
    fn collect_history_rows_puts_unparseable_timestamps_last() {
        // Corrupt / mid-write CRs (timestamp not yet stamped)
        // shouldn't dominate the visible head of the table.
        let status = json!({
            "versionHistory": [
                { "appliedAt": "garbage", "version": "0.0.0", "outcome": "succeeded" },
                { "appliedAt": "2026-05-24T10:00:00Z", "version": "0.1.40", "outcome": "succeeded" }
            ]
        });
        let rows = history_rows(
            &detail(&json!({ "status": status })).history,
            frozen_now(),
            10,
        );
        // First row must be the parseable one; the unparseable
        // entry sinks to the bottom.
        assert_eq!(rows.first().map(|r| r.version.as_str()), Some("0.1.40"));
        assert_eq!(rows.get(1).map(|r| r.version.as_str()), Some("0.0.0"));
    }

    #[test]
    fn collect_history_rows_caps_at_take() {
        let entries: Vec<_> = (0..10)
            .map(|i| {
                json!({
                    "appliedAt": format!("2026-05-{:02}T10:00:00Z", 10 + i),
                    "version": format!("0.1.{i}"),
                    "outcome": "succeeded"
                })
            })
            .collect();
        let status = json!({ "versionHistory": entries });
        let rows = history_rows(
            &detail(&json!({ "status": status })).history,
            frozen_now(),
            3,
        );
        assert_eq!(rows.len(), 3);
    }
}
