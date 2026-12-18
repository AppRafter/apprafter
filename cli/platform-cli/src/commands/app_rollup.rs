// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The cluster-wide application roll-up: which applications are
//! reporting problems, and which are held at an image digest.
//!
//! # Why this is its own module (2.23a)
//!
//! Both roll-ups were built in `commands::platform` because
//! `platform status` was, at the time, the only command with a
//! cluster-wide view. That is a reason to have built them, and never
//! was a reason to file them under the `platform` verb: neither reads
//! the PlatformStack. They are driven by a cluster-wide
//! `application.apprafter.io` list and an Argo CD list, and they answer
//! a question about workloads.
//!
//! `apprafter platform status` now describes the platform stack and
//! nothing else; `apprafter status` composes this module with the
//! platform's version and condition summary into the one place a reader
//! asks "is anything wrong?".
//!
//! Nothing here renders differently from the way it rendered under
//! `platform status`. The move is a move.
//!
//! # Facts in the core, words here (D.5-d1)
//!
//! What the roll-ups know — which applications are held or report problems,
//! the registration that names each, which are pinned, how many were checked —
//! is `apprafter_core::rollup`'s: facts keyed by the AppRafter Application
//! (D.5 overview B90), read at the caller's `now` (B62) and shared with
//! AppRafter Desktop. This module owns the words: the order (most recent
//! first, ties by the rendered row), the cap, the headings and every sentence
//! (B5, B61). The lists are read by the core's shared reader (WI-1040,
//! WI-1045) — `apprafter_core::rollup::read_with` inside
//! `apprafter_core::status::read_with` — and the print entry points here
//! consume that typed roll-up, never the raw lists.
//!
//! Nothing here renders differently from the way it rendered under
//! `platform status`. The move is a move.

use apprafter_core::error::UiError;
use apprafter_core::rollup::{age_secs, AppRegistration, AppRollup, PinnedApp, ProblemApp};
use chrono::{DateTime, Utc};

use crate::commands::app::{problem_times, problem_when};

/// Most problem rows printed before the tail is summarised. A roll-up that
/// scrolls the terminal at exactly the moment something is wrong is one the
/// reader stops using.
const PROBLEM_ROW_CAP: usize = 10;

/// The cluster's application-health verdict (2.22h / D16), printed LAST.
///
/// Placed after everything else because it is the answer to "is anything
/// wrong?", and the tail of the output is what a terminal leaves on screen.
///
/// `apps` is the roll-up the caller derived ONCE from its single cluster-wide
/// read — the very [`AppRollup`] [`print_pinned_applications`] rendered the
/// pins from (WI-1010) — or the read's own refusal, the typed section's
/// `NotRead` error ([`UiError`], whose message is the `CliError` the read
/// raised, byte for byte — B2). Deriving it here would compute the pins twice
/// and let the two sections describe two instants.
///
/// THREE DELIBERATE INVERSIONS of the pinned roll-up this sits next to. That
/// one is decorative and says so; this one is a health signal, and a health
/// signal has the opposite failure asymmetry:
///
///  1. It prints when there is nothing to report. `app status` deliberately
///     prints no problem section for a healthy application, because there the
///     surrounding output already proves the command ran. Here it does not:
///     an absent section is indistinguishable from "the check did not run",
///     "this CLI is too old to have the check", and "everything is fine". The
///     question being asked is whether anything is wrong, and to that question
///     silence is not an answer.
///  2. It is LOUD on a read failure. Copying the precedent's silent
///     `else { return; }` would render an RBAC denial, an apiserver timeout or
///     a missing CRD as a clean bill of health — the one output this section
///     must never produce.
///  3. It names applications the way the READER must type them: the logical
///     name `app status` takes, not the CR's `metadata.name`. An application
///     the roll-up cannot resolve that way is still listed, and labelled as
///     unresolvable, rather than dropped.
pub(crate) fn print_problem_applications(
    apps: std::result::Result<&AppRollup, &UiError>,
    now: &DateTime<Utc>,
) {
    println!();
    // The only error this can carry is the APPLICATION read's: the problem
    // facts live on the AppRafter CRs. A failed Argo CD name lookup is not an
    // error here at all — it reached the roll-up as `naming_failed`, so the
    // rows below keep printing, named by their CRs, with a note that says why
    // — rather than a complete problem list being discarded because its
    // NAMING lookup failed.
    let apps = match apps {
        Ok(a) => a,
        Err(e) => {
            println!(
                "{}",
                cli_core::style::warn(&format!(
                    "Applications: could not read ({}) — problem state unknown.",
                    e.message
                ))
            );
            return;
        }
    };
    for line in problem_lines(apps, now) {
        println!("{line}");
    }
}

/// Pure: the problem section under its blank line, for a roll-up that was read — the core's
/// facts in this module's words (B61). [`print_problem_applications`] prints it.
pub(crate) fn problem_lines(apps: &AppRollup, now: &DateTime<Utc>) -> Vec<String> {
    let rows = problem_rows(&apps.problems, now);
    if rows.is_empty() {
        // Two sources, two scopes, and the line says so. A held reconcile is
        // reported however old it is; the ledger is windowed, and a bare
        // "none reporting problems (last 24h)" would leave a reader unsure
        // whether an application stuck since Tuesday had simply aged out.
        return vec![format!(
            "Applications: {} checked, none held, none reporting problems ({}).",
            apps.checked,
            problem_window_label(apps.window_hours)
        )];
    }

    let shown = rows.len().min(PROBLEM_ROW_CAP);
    let mut lines = vec![cli_core::style::warn(&problem_heading(
        apps.checked,
        rows.len(),
        PROBLEM_ROW_CAP,
    ))];
    for row in rows.iter().take(PROBLEM_ROW_CAP) {
        lines.push(cli_core::style::warn(&format!("  {row}")));
    }
    if rows.len() > shown {
        lines.push(cli_core::style::warn(&format!(
            "  … and {} more",
            rows.len() - shown
        )));
    }
    if apps.naming_failed {
        lines.push(cli_core::style::warn(
            "  note: could not read Argo CD registrations — applications are named by their CR",
        ));
    }
    // Printed ONCE, not per row — `format_problem_lines` appends its own
    // advisory per call, which is right for one application and a wall for N.
    lines.push("  run `apprafter app status <name>` for the full ledger".to_string());
    lines
}

/// How the ledger's horizon reads to a human; the number is the core's (B62), so it lives in
/// exactly one place.
fn problem_window_label(hours: u32) -> String {
    format!("last {hours}h")
}

/// List every application currently held at an image digest (ADR 0059).
///
/// Best-effort and silent on failure: this is a decorative section beside a
/// health signal, and an unreadable application list must not turn the
/// command into an error. The health signal it sits next to is the one that
/// speaks up about a failed read — and that is also why this takes the pins
/// the caller already derived ([`AppRollup::pinned`], WI-1010) and never
/// touches the cluster itself: when the application read failed, the roll-up
/// was never built and this section is not printed at all.
///
/// It exists because a pin is invisible to a reader of the Git repository, so
/// without a cluster-wide view an operator would have to run `app status` per
/// application to discover which ones have stopped receiving builds.
pub(crate) fn print_pinned_applications(pinned: &[PinnedApp]) {
    // `pinned` is the caller's roll-up of the ONE cluster-wide read (`-A`, empty
    // selector — `kubectl_get_json` with no namespace does NOT pass `-A` and would
    // silently list only the kubeconfig's default namespace, which reads as
    // "nothing is pinned") shared with the problem roll-up, so both sections
    // describe one instant.
    let lines = pinned_lines(pinned);
    if lines.is_empty() {
        return;
    }
    println!();
    for line in lines {
        println!("{line}");
    }
}

/// Pure: the pinned section's lines — a heading with the count and a row each — or none when
/// nothing is pinned.
pub(crate) fn pinned_lines(pinned: &[PinnedApp]) -> Vec<String> {
    let rows = pinned_rows(pinned);
    if rows.is_empty() {
        return Vec::new();
    }
    let mut lines = vec![cli_core::style::warn(&format!(
        "Pinned applications ({}) — held at a digest, NOT following their tag:",
        rows.len()
    ))];
    lines.extend(
        rows.iter()
            .map(|row| cli_core::style::warn(&format!("  {row}"))),
    );
    lines
}

/// Pure: the heading above the problem rows.
///
/// States the TRUE total, never the number of lines about to be printed. The
/// cap governs display only, and a heading that silently reports the cap both
/// contradicts the "… and N more" line directly beneath it and understates the
/// blast radius at exactly the moment the number gets quoted into an incident
/// channel.
pub(crate) fn problem_heading(checked: u32, total: usize, cap: usize) -> String {
    let scope = if total > cap {
        format!(" (showing the {cap} most recent)")
    } else {
        " (most recent first)".to_string()
    };
    format!("Applications: {checked} checked, {total} reporting problems{scope}:")
}

/// Pure: one row per application the core reports, most recent first.
///
/// Each row names its application the way the READER must type it: the
/// registration's logical name and environment, which `app status` takes —
/// never the CR's `metadata.name`, which is author-chosen CUE and not that
/// argument. An application no registration claims is still listed, by its
/// CR and marked unclaimed: dropping it would hide exactly the applications
/// most likely to be broken, and no positional argument reaches those —
/// saying so is the honest output. (The join itself — every workload of a
/// bundle, ADR 0062 — is the core's.)
pub(crate) fn problem_rows(problems: &[ProblemApp], now: &DateTime<Utc>) -> Vec<String> {
    let mut rows: Vec<(i64, String)> = problems
        .iter()
        .filter_map(|app| problem_row(app, now))
        .collect();
    // Most recent first; ties broken by the rendered text so the order is
    // stable across runs rather than dependent on map iteration.
    rows.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    rows.into_iter().map(|(_, r)| r).collect()
}

/// One application's row and the age it sorts by; `None` only for a fact with neither a
/// hold nor a live ledger entry, which the core never reports.
fn problem_row(app: &ProblemApp, now: &DateTime<Utc>) -> Option<(i64, String)> {
    let (identity, suffix) = match &app.registration {
        Some(registration) => (registration_name(registration), String::new()),
        // Deliberately not "not registered with Argo CD": an application
        // that IS registered but has not synced yet has an empty
        // `status.resources[]`, so the join misses it too. Say what is
        // actually known — no registration claims it — rather than
        // asserting a cause that may be false.
        //
        // The old wording, "`app status` may not find it under this
        // name", was a statement about the COMMAND and it went stale:
        // since 2.27b `app status <registration>` finds every workload
        // of a bundle, so for the far commoner case that reached here
        // before — a bundle's second workload — it was simply wrong.
        // What remains true of the rows that still reach here is that
        // nothing claims them, and no positional argument names them.
        None => (
            format!(
                "{}/{}",
                app.namespace.as_deref().unwrap_or("<unknown>"),
                app.name.as_deref().unwrap_or("<unknown>")
            ),
            " — claimed by no registered application (it may not have synced yet)".to_string(),
        ),
    };
    // A HELD reconcile outranks anything in the ledger, and is not merely
    // added beside it. The ledger describes a running application hitting
    // something; a hold means the operator never applied the workload at
    // all, so nothing in the ledger can be the thing to fix first. The
    // ledger's entries are still counted, never dropped.
    if let Some(hold) = &app.held {
        let more = if app.ledger_count == 0 {
            String::new()
        } else {
            format!(" (+{} more)", app.ledger_count)
        };
        // The message can be several joined diagnostics; a roll-up row is
        // one line per application by construction, so it carries the
        // first and sends the reader to `app status` for the rest — which
        // is the line already printed under every roll-up.
        let message = hold.message.as_str();
        let head = message.split("; ").next().unwrap_or(message).trim();
        // An unparseable `lastTransitionTime` sorts first: a reason to look,
        // never a reason to hide a held application.
        let age = hold
            .since
            .as_deref()
            .and_then(|since| age_secs(since, *now))
            .unwrap_or(0);
        return Some((
            age,
            format!("{identity}  {} (held): {head}{more}{suffix}", hold.reason),
        ));
    }
    let newest = app.newest.as_ref()?;
    // The newest surviving entry carries the row; the rest are counted.
    // A row per entry would put five lines on one application and bury
    // the other applications that are also broken.
    let more = if app.ledger_count > 1 {
        format!(" (+{} more)", app.ledger_count - 1)
    } else {
        String::new()
    };
    let age = age_secs(&newest.last_seen, *now).unwrap_or(0);
    Some((
        age,
        format!(
            "{identity}  {} ({}{}): {}{more}{suffix}",
            newest.reason,
            problem_when(newest, now),
            problem_times(newest),
            newest.message
        ),
    ))
}

/// The name a reader types into `app status`: `logical (env)`, or the logical name alone.
fn registration_name(registration: &AppRegistration) -> String {
    let logical = registration.application.as_deref().unwrap_or("<unknown>");
    match &registration.environment {
        Some(env) => format!("{logical} ({env})"),
        None => logical.to_string(),
    }
}

/// Pure: one line per pinned application, `namespace/name  reference` — only pins the
/// operator HONOURED (the core reads `status.image.pinned`): a rejected pin must not appear
/// here, or an operator would chase an application still following its tag.
pub(crate) fn pinned_rows(pinned: &[PinnedApp]) -> Vec<String> {
    pinned
        .iter()
        .map(|app| {
            format!(
                "{}/{}  {}",
                app.namespace.as_deref().unwrap_or("<unknown>"),
                app.name.as_deref().unwrap_or("<unknown>"),
                app.reference
            )
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use apprafter_core::rollup;
    use apprafter_core::rollup::live_applications;
    use serde_json::{json, Value};

    /// B61: the rows `apprafter status` prints for these CRs — the core's facts at `now`
    /// (`rollup::problems`), then [`problem_rows`]. The tests below keep their fixtures and
    /// their assertions; only the function under them changed (D.5-d1).
    fn problem_app_rows(crs: &[&Value], argo: &[Value], now: &DateTime<Utc>) -> Vec<String> {
        problem_rows(&rollup::problems(crs, argo, *now), now)
    }

    /// B61: as [`problem_app_rows`], for the pinned rows: `rollup::pinned`, then
    /// [`pinned_rows`].
    fn pinned_app_rows(items: &[Value]) -> Vec<String> {
        pinned_rows(&rollup::pinned(items))
    }

    // ---- ADR 0059: pinned-application roll-up ----

    #[test]
    fn pinned_app_rows_lists_only_honoured_pins() {
        // The middle app carries a pin ANNOTATION the operator rejected, so
        // it has no `status.image.pinned` and is still following its tag.
        // Listing it would send an operator chasing an application that is
        // not actually held.
        let items = vec![
            json!({ "metadata": { "name": "web", "namespace": "demo" },
                    "status": { "image": { "pinned": { "resolved": "ghcr.io/acme/web@sha256:aaa" }}}}),
            json!({ "metadata": { "name": "api", "namespace": "demo" },
                    "status": { "image": { "tag": "ghcr.io/acme/api:latest" }}}),
            json!({ "metadata": { "name": "worker", "namespace": "other" },
                    "status": { "image": { "pinned": { "resolved": "ghcr.io/acme/worker@sha256:bbb" }}}}),
        ];
        let rows = pinned_app_rows(&items);
        assert_eq!(rows.len(), 2);
        assert!(rows[0].contains("demo/web"), "{:?}", rows);
        assert!(rows[0].contains("sha256:aaa"), "{:?}", rows);
        assert!(rows[1].contains("other/worker"), "{:?}", rows);
    }

    #[test]
    fn pinned_app_rows_is_empty_when_nothing_is_pinned() {
        assert!(pinned_app_rows(&[]).is_empty());
        assert!(pinned_app_rows(&[json!({ "metadata": { "name": "x" }})]).is_empty());
    }

    // ---- 2.22h / D16: the cluster-wide problem roll-up ----

    fn t(s: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(s).unwrap().with_timezone(&Utc)
    }

    /// An AppRafter CR carrying `n` problem entries, all at `last_seen`.
    fn cr_with_problems(ns: &str, name: &str, reasons: &[&str], last_seen: &str) -> Value {
        let entries: Vec<Value> = reasons
            .iter()
            .map(|r| {
                json!({ "reason": r, "message": "forbidden: cannot delete resourceclaims",
                        "firstSeen": "2026-09-01T10:00:00+00:00",
                        "lastSeen": last_seen, "count": 7 })
            })
            .collect();
        json!({
            "metadata": { "namespace": ns, "name": name },
            "status": { "recentProblems": entries }
        })
    }

    /// The Argo CD Application that registers `ns/cr_name` as logical `logical`.
    fn argo_app(logical: &str, env: &str, ns: &str, cr_name: &str) -> Value {
        json!({
            "metadata": {
                "name": format!("{logical}-{env}"),
                "labels": { "apprafter.io/application": logical,
                            "apprafter.io/environment": env }
            },
            "spec": { "destination": { "namespace": ns } },
            "status": { "resources": [
                { "group": "apprafter.io", "kind": "Application",
                  "name": cr_name, "namespace": ns, "version": "v1alpha1" }
            ]}
        })
    }

    #[test]
    fn problem_roll_up_names_the_application_the_way_app_status_takes_it() {
        // The row must be typeable into the command it points at. The CR's
        // own metadata.name is author-chosen CUE and is NOT that argument —
        // printing it would send the reader to a command that errors.
        let cr = cr_with_problems(
            "demo",
            "parser-cr",
            &["ClaimPruneFailed"],
            "2026-09-01T10:05:00+00:00",
        );
        let argo = vec![argo_app("parser", "prod", "demo", "parser-cr")];
        let rows = problem_app_rows(&[&cr], &argo, &t("2026-09-01T10:06:00+00:00"));
        assert_eq!(rows.len(), 1, "{rows:?}");
        assert!(rows[0].starts_with("parser (prod)"), "{rows:?}");
        assert!(rows[0].contains("ClaimPruneFailed"), "{rows:?}");
        assert!(rows[0].contains("(now, 7x)"), "{rows:?}");
    }

    #[test]
    fn an_unregistered_application_is_listed_and_labelled_rather_than_dropped() {
        // These are the ones most likely to be broken. Dropping them would
        // make the roll-up quietest exactly where it should be loudest.
        let cr = cr_with_problems(
            "demo",
            "orphan",
            &["ReconcileFailed"],
            "2026-09-01T10:05:00+00:00",
        );
        let rows = problem_app_rows(&[&cr], &[], &t("2026-09-01T10:06:00+00:00"));
        assert_eq!(rows.len(), 1, "{rows:?}");
        assert!(rows[0].starts_with("demo/orphan"), "{rows:?}");
        assert!(
            rows[0].contains("claimed by no registered application"),
            "{rows:?}"
        );
    }

    #[test]
    fn every_workload_of_a_bundle_resolves_to_the_application_that_deploys_it() {
        // ADR 0062. The index was built from `find_apprafter_app_name` —
        // the FIRST workload of a registration — so a bundle's second and
        // later workloads fell to the unclaimed row and rendered as
        // `shop/worker — logical name unresolved; 'app status' may not find
        // it under this name`. Every clause of that was wrong by 2.27b: the
        // name resolves, and `app status shop` does find it.
        //
        // The worker is the one carrying problems here precisely because
        // that is the row a reader is being asked to act on.
        let api = cr_with_problems(
            "shop",
            "api",
            &["ReconcileFailed"],
            "2026-09-01T10:05:00+00:00",
        );
        let worker = cr_with_problems(
            "shop",
            "worker",
            &["ClaimPruneFailed"],
            "2026-09-01T10:05:00+00:00",
        );
        let bundle = json!({
            "metadata": {
                "name": "shop-prod",
                "labels": { "apprafter.io/application": "shop",
                            "apprafter.io/environment": "prod" }
            },
            "spec": { "destination": { "namespace": "shop" } },
            "status": { "resources": [
                { "group": "apprafter.io", "kind": "Application",
                  "name": "api", "namespace": "shop", "version": "v1alpha1" },
                { "group": "apprafter.io", "kind": "Application",
                  "name": "worker", "namespace": "shop", "version": "v1alpha1" }
            ]}
        });

        let rows = problem_app_rows(
            &[&api, &worker],
            std::slice::from_ref(&bundle),
            &t("2026-09-01T10:06:00+00:00"),
        );
        assert_eq!(rows.len(), 2, "{rows:?}");
        for row in &rows {
            assert!(row.starts_with("shop (prod)"), "{rows:?}");
            assert!(
                !row.contains("claimed by no registered application"),
                "{rows:?}"
            );
            assert!(!row.contains("unresolved"), "{rows:?}");
        }
    }

    /// A CR carrying two entries with DIFFERENT `lastSeen`, in the order the
    /// operator actually writes them: sorted by `firstSeen` ascending, so the
    /// entry that started earliest comes first regardless of what is burning.
    fn cr_two_problems(ns: &str, name: &str) -> Value {
        json!({
            "metadata": { "namespace": ns, "name": name },
            "status": { "recentProblems": [
                { "reason": "StoppedAgesAgo", "message": "this one ended",
                  "firstSeen": "2026-09-01T09:00:00+00:00",
                  "lastSeen": "2026-09-01T09:10:00+00:00", "count": 4 },
                { "reason": "BurningNow", "message": "this one is live",
                  "firstSeen": "2026-09-01T11:30:00+00:00",
                  "lastSeen": "2026-09-01T12:00:00+00:00", "count": 2 }
            ]}
        })
    }

    #[test]
    fn the_row_names_the_live_failure_not_the_one_that_started_first() {
        // The operator writes `recentProblems` sorted by firstSeen ASCENDING
        // (`ProblemLedger::snapshot`), so taking element 0 names whatever
        // broke earliest — here a failure that stopped three hours ago —
        // and buries the live one behind "(+1 more)".
        let cr = cr_two_problems("demo", "web");
        let rows = problem_app_rows(&[&cr], &[], &t("2026-09-01T12:00:00+00:00"));
        assert_eq!(rows.len(), 1, "{rows:?}");
        assert!(rows[0].contains("BurningNow"), "{rows:?}");
        assert!(!rows[0].contains("StoppedAgesAgo"), "{rows:?}");
        assert!(rows[0].contains("(now, 2x)"), "{rows:?}");
    }

    #[test]
    fn ordering_ranks_applications_by_their_freshest_failure() {
        // Same trap one level up: `web` must outrank `other` on the strength
        // of its LIVE entry, not be filed under its oldest one.
        let web = cr_two_problems("demo", "web");
        let other = cr_with_problems("demo", "other", &["X"], "2026-09-01T11:00:00+00:00");
        let rows = problem_app_rows(&[&other, &web], &[], &t("2026-09-01T12:00:00+00:00"));
        assert_eq!(rows.len(), 2, "{rows:?}");
        assert!(rows[0].starts_with("demo/web"), "{rows:?}");
    }

    #[test]
    fn an_application_being_deleted_is_neither_counted_nor_listed() {
        // Its ledger can never be flushed again — the controller evicts and
        // returns before the flush — so any entry it still carries would be a
        // permanent phantom.
        let mut dying = cr_with_problems("demo", "dying", &["X"], "2026-09-01T11:55:00+00:00");
        dying["metadata"]["deletionTimestamp"] = json!("2026-09-01T11:00:00+00:00");
        let healthy = json!({ "metadata": { "namespace": "demo", "name": "ok" }});
        let all = vec![dying, healthy];
        let live = live_applications(&all);
        assert_eq!(live.len(), 1);
        assert!(problem_app_rows(&live, &[], &t("2026-09-01T12:00:00+00:00")).is_empty());
    }

    #[test]
    fn the_heading_states_the_true_total_not_the_number_of_lines_shown() {
        // 13 broken applications, 10 rows printed, "… and 3 more" beneath.
        // A heading saying "10 reporting problems" contradicts that line and
        // understates the incident by three applications.
        let capped = problem_heading(40, 13, 10);
        assert!(capped.contains("13 reporting problems"), "{capped}");
        assert!(capped.contains("showing the 10 most recent"), "{capped}");
        let uncapped = problem_heading(40, 3, 10);
        assert!(uncapped.contains("3 reporting problems"), "{uncapped}");
        assert!(uncapped.contains("most recent first"), "{uncapped}");
    }

    #[test]
    fn many_problems_on_one_application_collapse_to_one_row() {
        // Five reasons on one app must not bury the four other apps that are
        // also broken. The count rides the row; the detail is one command away.
        let cr = cr_with_problems(
            "demo",
            "parser-cr",
            &["A", "B", "C"],
            "2026-09-01T10:05:00+00:00",
        );
        let argo = vec![argo_app("parser", "prod", "demo", "parser-cr")];
        let rows = problem_app_rows(&[&cr], &argo, &t("2026-09-01T10:06:00+00:00"));
        assert_eq!(rows.len(), 1, "{rows:?}");
        assert!(rows[0].contains("(+2 more)"), "{rows:?}");
    }

    /// An AppRafter CR the operator is deliberately holding: the shape every
    /// held phase writes — `Ready=False`, `reason` = the phase, `message`
    /// naming what is missing.
    fn cr_held(ns: &str, name: &str, reason: &str, message: &str, since: &str) -> Value {
        json!({
            "metadata": { "namespace": ns, "name": name },
            "status": {
                "phase": reason,
                "conditions": [
                    { "type": "Ready", "status": "False", "reason": reason,
                      "message": message, "lastTransitionTime": since }
                ]
            }
        })
    }

    #[test]
    fn a_held_application_is_a_problem_row() {
        // The defect this covers: `recentProblems` is DELIBERATELY only the
        // undesigned failures (`operator-core/src/problems.rs` says so in its
        // first paragraph), so a roll-up reading the ledger alone answered
        // "is anything wrong with this cluster?" with `none reporting
        // problems` while five applications sat unstarted on a claim that
        // never provisioned. Held states are the ones the platform models
        // best and they were the ones it would not mention.
        let cr = cr_held(
            "atm",
            "atm-api",
            "ResourceClaimPending",
            "paused awaiting ResourceClaim provisioning: atm-api-jetstream",
            "2026-09-01T10:00:00+00:00",
        );
        let rows = problem_app_rows(&[&cr], &[], &t("2026-09-01T10:06:00+00:00"));
        assert_eq!(rows.len(), 1, "{rows:?}");
        assert!(rows[0].contains("ResourceClaimPending"), "{rows:?}");
        assert!(rows[0].contains("atm-api-jetstream"), "{rows:?}");
        assert!(rows[0].contains("(held)"), "{rows:?}");
    }

    #[test]
    fn a_hold_outranks_the_ledger_and_still_counts_it() {
        // A hold means the workload was never applied, so nothing in the
        // ledger can be the first thing to fix. The ledger is counted, not
        // dropped — one row per application is the roll-up's whole shape.
        let mut cr = cr_held(
            "atm",
            "atm-api",
            "EnvSecretMissing",
            "env GITHUB_APP_ID -> Secret atm/github-app-id: not found",
            "2026-09-01T10:00:00+00:00",
        );
        cr["status"]["recentProblems"] = json!([
            { "reason": "ClaimPruneForbidden", "message": "forbidden",
              "firstSeen": "2026-09-01T09:00:00+00:00",
              "lastSeen": "2026-09-01T10:05:00+00:00", "count": 3 }
        ]);
        let rows = problem_app_rows(&[&cr], &[], &t("2026-09-01T10:06:00+00:00"));
        assert_eq!(rows.len(), 1, "{rows:?}");
        assert!(rows[0].contains("EnvSecretMissing"), "{rows:?}");
        assert!(rows[0].contains("(+1 more)"), "{rows:?}");
        assert!(
            !rows[0].contains("ClaimPruneForbidden"),
            "the hold carries the row: {rows:?}"
        );
    }

    #[test]
    fn a_long_standing_hold_never_ages_out() {
        // The ledger's 24h horizon is what keeps it readable: a failure that
        // STOPPED should disappear. A hold does not stop. Ageing it out would
        // rebuild exactly the silence this row exists to break — and an
        // application stuck since last week is the one most worth naming.
        let cr = cr_held(
            "atm",
            "atm-api",
            "ResourceClaimPending",
            "paused awaiting ResourceClaim provisioning: atm-api-jetstream",
            "2026-08-20T10:00:00+00:00",
        );
        let rows = problem_app_rows(&[&cr], &[], &t("2026-09-01T10:06:00+00:00"));
        assert_eq!(
            rows.len(),
            1,
            "a twelve-day hold must still be named: {rows:?}"
        );
    }

    #[test]
    fn a_held_row_is_named_the_way_the_reader_must_type_it() {
        // Same rule the ledger rows follow: the logical name `app status`
        // takes, not the CR's author-chosen metadata.name.
        let cr = cr_held(
            "demo",
            "parser-cr",
            "AwaitingMigrationApproval",
            "paused awaiting approval of MigrationPlan parser-abc",
            "2026-09-01T10:00:00+00:00",
        );
        let argo = vec![argo_app("parser", "prod", "demo", "parser-cr")];
        let rows = problem_app_rows(&[&cr], &argo, &t("2026-09-01T10:06:00+00:00"));
        assert!(rows[0].contains("parser (prod)"), "{rows:?}");
        assert!(!rows[0].contains("parser-cr"), "{rows:?}");
    }

    #[test]
    fn a_ready_true_condition_is_not_a_hold() {
        let cr = json!({
            "metadata": { "namespace": "demo", "name": "web" },
            "status": { "phase": "Ready", "conditions": [
                { "type": "Ready", "status": "True", "reason": "Reconciled",
                  "lastTransitionTime": "2026-09-01T10:00:00+00:00" }
            ]}
        });
        assert!(problem_app_rows(&[&cr], &[], &t("2026-09-01T10:06:00+00:00")).is_empty());
    }

    #[test]
    fn a_healthy_cluster_yields_no_rows() {
        assert!(problem_app_rows(&[], &[], &t("2026-09-01T10:06:00+00:00")).is_empty());
        let healthy = json!({ "metadata": { "namespace": "demo", "name": "web" }});
        assert!(problem_app_rows(&[&healthy], &[], &t("2026-09-01T10:06:00+00:00")).is_empty());
    }

    #[test]
    fn rows_are_ordered_most_recent_first() {
        let old = cr_with_problems("demo", "old", &["X"], "2026-09-01T08:00:00+00:00");
        let fresh = cr_with_problems("demo", "fresh", &["Y"], "2026-09-01T10:05:00+00:00");
        let rows = problem_app_rows(&[&old, &fresh], &[], &t("2026-09-01T10:06:00+00:00"));
        assert_eq!(rows.len(), 2, "{rows:?}");
        assert!(rows[0].starts_with("demo/fresh"), "{rows:?}");
    }

    #[test]
    fn the_roll_up_and_app_status_never_disagree() {
        // THE invariant. A roll-up whose whole job is to send the reader to
        // `app status` must never name an application whose `app status`
        // prints nothing, and must never stay silent about one that would.
        // Both surfaces share `live_problems`; this asserts the sharing holds
        // through both renderings, across every filter rule.
        //
        // It moved here from `commands::platform` with the code it guards
        // (2.23a). The guarantee is unchanged: what it proves is that the
        // roll-up and `app status` read the same filter, and that is a
        // property of these two renderings, not of the module they sit in.
        let now = t("2026-09-01T12:00:00+00:00");
        let cases = vec![
            // live
            cr_with_problems("demo", "a", &["R"], "2026-09-01T11:55:00+00:00"),
            // past the 24h render horizon
            cr_with_problems("demo", "b", &["R"], "2026-08-30T10:00:00+00:00"),
            // unparseable lastSeen
            cr_with_problems("demo", "c", &["R"], "not-a-timestamp"),
            // no problems array at all
            json!({ "metadata": { "namespace": "demo", "name": "d" }}),
            // present but empty
            json!({ "metadata": { "namespace": "demo", "name": "e" },
                    "status": { "recentProblems": [] }}),
        ];
        for cr in &cases {
            let in_app_status = !crate::commands::app::format_problem_lines(cr, &now).is_empty();
            let in_roll_up = !problem_app_rows(&[cr], &[], &now).is_empty();
            assert_eq!(
                in_app_status,
                in_roll_up,
                "surfaces disagree for {:?}",
                cr.pointer("/metadata/name")
            );
        }
    }

    // ---- D.5-d1: the sections' lines over the core's facts (B61) ----

    /// A clean roll-up still answers (the first inversion of `print_problem_applications`):
    /// the count checked, both scopes, and the window in the core's hours.
    #[test]
    fn problem_lines_say_none_held_and_the_window_when_nothing_is_wrong() {
        let now = t("2026-09-01T10:06:00+00:00");
        let apps = vec![
            json!({ "metadata": { "namespace": "demo", "name": "web" }}),
            json!({ "metadata": { "namespace": "demo", "name": "api" }}),
        ];
        let lines = problem_lines(&rollup::roll_up(&apps, Some(&[][..]), now), &now);
        assert_eq!(
            lines,
            [
                "Applications: 2 checked, none held, none reporting problems (last 24h)."
                    .to_string()
            ]
        );
    }

    /// The cap is display only: the true total in the heading, ten rows, how many more, then
    /// where the full ledger is.
    #[test]
    fn problem_lines_cap_the_rows_and_count_the_rest() {
        let now = t("2026-09-01T10:30:00+00:00");
        let apps: Vec<Value> = (1..=11)
            .map(|n| {
                let seen = format!("2026-09-01T10:{n:02}:00+00:00");
                cr_with_problems("demo", &format!("app-{n:02}"), &["X"], &seen)
            })
            .collect();
        let lines = problem_lines(&rollup::roll_up(&apps, Some(&[][..]), now), &now);
        assert_eq!(
            lines.len(),
            13,
            "heading, ten rows, the rest, the hint: {lines:?}"
        );
        assert_eq!(
            lines[0],
            cli_core::style::warn(&problem_heading(11, 11, PROBLEM_ROW_CAP))
        );
        assert!(
            lines[1].contains("demo/app-11"),
            "the newest first: {lines:?}"
        );
        assert_eq!(lines[11], cli_core::style::warn("  … and 1 more"));
        assert_eq!(
            lines[12],
            "  run `apprafter app status <name>` for the full ledger"
        );
    }

    /// The naming note rides the rows only when the registrations could not be read.
    #[test]
    fn the_naming_note_follows_the_rows_only_when_registrations_failed() {
        let now = t("2026-09-01T10:06:00+00:00");
        let apps = vec![cr_with_problems(
            "demo",
            "web",
            &["X"],
            "2026-09-01T10:05:00+00:00",
        )];
        let note = cli_core::style::warn(
            "  note: could not read Argo CD registrations — applications are named by their CR",
        );
        let unnamed = problem_lines(&rollup::roll_up(&apps, None, now), &now);
        assert!(unnamed.contains(&note), "{unnamed:?}");
        let named = problem_lines(&rollup::roll_up(&apps, Some(&[][..]), now), &now);
        assert!(!named.contains(&note), "{named:?}");
    }

    /// F10 of d5-a2: two applications last seen at the same second sort by their rows'
    /// text, so the order never depends on the order of the list.
    #[test]
    fn rows_tied_in_age_are_ordered_by_their_text() {
        let now = t("2026-09-01T10:06:00+00:00");
        let b = cr_with_problems("demo", "b", &["X"], "2026-09-01T10:05:00+00:00");
        let a = cr_with_problems("demo", "a", &["X"], "2026-09-01T10:05:00+00:00");
        let rows = problem_app_rows(&[&b, &a], &[], &now);
        assert!(rows[0].starts_with("demo/a"), "{rows:?}");
        assert!(rows[1].starts_with("demo/b"), "{rows:?}");
    }

    /// The exact words of two rows: one sighting with nothing more (no count, no "(+N
    /// more)"), and a hold whose message joins two diagnostics (the first only, no ledger
    /// beside it).
    #[test]
    fn a_row_says_exactly_what_it_carries() {
        let now = t("2026-09-01T10:06:00+00:00");
        let mut once = cr_with_problems("demo", "web", &["X"], "2026-09-01T10:05:00+00:00");
        once["status"]["recentProblems"][0]["count"] = json!(1);
        let held = cr_held(
            "demo",
            "api",
            "EnvSecretMissing",
            "secret demo/a not found; secret demo/b not found",
            "2026-09-01T10:00:00+00:00",
        );
        let unclaimed = " — claimed by no registered application (it may not have synced yet)";
        assert_eq!(
            problem_app_rows(&[&once, &held], &[], &now),
            [
                format!("demo/web  X (now): forbidden: cannot delete resourceclaims{unclaimed}"),
                format!("demo/api  EnvSecretMissing (held): secret demo/a not found{unclaimed}"),
            ]
        );
    }

    /// A hold whose time will not parse sorts first: a malformed timestamp is a reason to
    /// look, never a reason to hide it (`held_reconcile`'s rule, kept by the renderer).
    #[test]
    fn an_undateable_hold_sorts_first() {
        let now = t("2026-09-01T10:06:00+00:00");
        let fresh = cr_with_problems("demo", "web", &["X"], "2026-09-01T10:05:00+00:00");
        let held = cr_held(
            "demo",
            "api",
            "ResourceClaimPending",
            "paused",
            "not-a-time",
        );
        let rows = problem_app_rows(&[&fresh, &held], &[], &now);
        assert!(rows[0].starts_with("demo/api"), "{rows:?}");
    }

    /// The pinned section: nothing at all when none is pinned (it is decorative), else a
    /// heading with the count and a row each.
    #[test]
    fn pinned_lines_head_the_rows_and_are_empty_when_nothing_is_pinned() {
        assert!(pinned_lines(&[]).is_empty());
        let items = vec![json!({
            "metadata": { "name": "web", "namespace": "demo" },
            "status": { "image": { "pinned": { "resolved": "ghcr.io/acme/web@sha256:aaa" } } }
        })];
        assert_eq!(
            pinned_lines(&rollup::pinned(&items)),
            [
                cli_core::style::warn(
                    "Pinned applications (1) — held at a digest, NOT following their tag:"
                ),
                cli_core::style::warn("  demo/web  ghcr.io/acme/web@sha256:aaa"),
            ]
        );
    }

    #[test]
    fn a_crashlooping_application_surfaces_as_a_problem_row() {
        let now = t("2026-09-01T10:06:00+00:00");
        let cr = json!({
            "metadata": { "namespace": "demo", "name": "crash-app" },
            "status": {
                "phase": "Degraded",
                "conditions": [
                    {
                        "type": "Ready",
                        "status": "False",
                        "reason": "CrashLoopBackOff",
                        "message": "pod crash-app-7b9 Container app CrashLoopBackOff (4 restarts)",
                        "lastTransitionTime": "2026-09-01T10:00:00+00:00"
                    },
                    {
                        "type": "WorkloadHealthy",
                        "status": "False",
                        "reason": "CrashLoopBackOff",
                        "message": "pod crash-app-7b9 container app CrashLoopBackOff (4 restarts)",
                        "lastTransitionTime": "2026-09-01T10:00:00+00:00"
                    }
                ],
                "recentProblems": [
                    {
                        "reason": "CrashLoopBackOff",
                        "message": "pod crash-app-7b9 container app CrashLoopBackOff (4 restarts)",
                        "firstSeen": "2026-09-01T10:00:00+00:00",
                        "lastSeen": "2026-09-01T10:05:00+00:00",
                        "count": 3
                    }
                ]
            }
        });
        let argo = vec![argo_app("crash-app", "prod", "demo", "crash-app")];
        let rows = problem_app_rows(&[&cr], &argo, &now);
        assert_eq!(rows.len(), 1, "{rows:?}");
        assert!(rows[0].contains("crash-app (prod)"), "{rows:?}");
        assert!(rows[0].contains("CrashLoopBackOff"), "{rows:?}");
        assert!(rows[0].contains("4 restarts"), "{rows:?}");
    }

    #[test]
    fn wi821_crashlooping_bundle_workload_surfaces_in_status_rollup() {
        let now = t("2026-11-05T13:55:00+00:00");
        let atm_api = json!({
            "metadata": { "namespace": "atm", "name": "atm-api" },
            "status": { "phase": "Ready" }
        });
        let atm_worker = json!({
            "metadata": { "namespace": "atm", "name": "atm-worker" },
            "status": {
                "phase": "Degraded",
                "conditions": [
                    {
                        "type": "Ready",
                        "status": "False",
                        "reason": "CrashLoopBackOff",
                        "message": "pod atm-worker-fb947dd4f-wdjfh container atm-worker CrashLoopBackOff (31 restarts): back-off 5m0s restarting failed container=atm-worker",
                        "lastTransitionTime": "2026-11-05T11:37:00+00:00"
                    },
                    {
                        "type": "WorkloadHealthy",
                        "status": "False",
                        "reason": "CrashLoopBackOff",
                        "message": "pod atm-worker-fb947dd4f-wdjfh container atm-worker CrashLoopBackOff (31 restarts): back-off 5m0s restarting failed container=atm-worker",
                        "lastTransitionTime": "2026-11-05T11:37:00+00:00"
                    }
                ],
                "recentProblems": [
                    {
                        "reason": "CrashLoopBackOff",
                        "message": "pod atm-worker-fb947dd4f-wdjfh container atm-worker CrashLoopBackOff (31 restarts)",
                        "firstSeen": "2026-11-05T11:37:00+00:00",
                        "lastSeen": "2026-11-05T13:54:00+00:00",
                        "count": 31
                    }
                ]
            }
        });
        let bundle = json!({
            "metadata": {
                "name": "atm",
                "labels": { "apprafter.io/application": "atm" }
            },
            "spec": { "destination": { "namespace": "atm" } },
            "status": { "resources": [
                { "group": "apprafter.io", "kind": "Application",
                  "name": "atm-api", "namespace": "atm", "version": "v1alpha1" },
                { "group": "apprafter.io", "kind": "Application",
                  "name": "atm-worker", "namespace": "atm", "version": "v1alpha1" }
            ]}
        });

        let rows = problem_app_rows(&[&atm_api, &atm_worker], &[bundle], &now);
        assert_eq!(rows.len(), 1, "{rows:?}");
        assert!(rows[0].starts_with("atm"), "{rows:?}");
        assert!(
            !rows[0].contains("claimed by no registered application"),
            "{rows:?}"
        );
        assert!(rows[0].contains("CrashLoopBackOff"), "{rows:?}");
        assert!(rows[0].contains("31 restarts"), "{rows:?}");
    }
}
