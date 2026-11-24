// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! `apprafter status` — the one command that answers "is anything wrong
//! with my cluster?".
//!
//! # What this is, and what it replaced (2.23a)
//!
//! Until 2.23a this command was a skeleton from the original
//! six-subcommand clap tree: it read the local state file and printed
//! `would show status …`. The real cluster roll-up had accumulated
//! under `apprafter platform status`, which is a command named for the
//! PlatformStack. `platform` manages the platform; the health of the
//! workloads running on it is a different question, and it now has its
//! own answer. ADR 0057 carries the retraction of the paragraph that
//! decided otherwise.
//!
//! # It composes, it does not compute
//!
//! Every signal here already had a reader: the PlatformStack fetch lives
//! in [`crate::commands::platform`], the platform section's and the backup
//! section's typed rendering in [`crate::render::status`], over the core's
//! derived facts ([`apprafter_core::status::backups_view_with`], WI-1006),
//! the application roll-ups in [`crate::commands::app_rollup`], the
//! MigrationPlan rows in [`crate::commands::migration`]. This module
//! orders them and owns exactly one thing they did not need: what to
//! print when the cluster cannot be reached.
//!
//! # Degradation is the point, not a fallback
//!
//! An operator runs this command *because* something looks wrong, and a
//! cluster that has stopped answering is one of the things that can be
//! wrong. Erroring out on the first unreachable read would make the
//! command useless in exactly that case, so every cluster-side section
//! degrades to a labelled line and the local half always prints. The
//! precedent is `node status`, which labels each field `[api]` or
//! `[ssh]` by the source that answered.
//!
//! Exit status stays 0 even when sections are unhealthy. `doctor` owns
//! the "exit non-zero on FAIL" contract; a second, differently-shaped
//! failing contract on a command people put in a shell prompt is a
//! promise this does not make.

use apprafter_core::lock::limits::{LimitClient, SshFacts};
use apprafter_core::lock::{self, text, LockReport};
use apprafter_core::migration::PendingPlans;
use apprafter_core::secrets::SecretsMode;
use cli_core::{CliError, Result, Tier};
use cli_state::State;
use serde_json::Value;
use tracing::debug;

use crate::commands::app_rollup::{
    print_pinned_applications, print_problem_applications, ClusterApplications,
};
use crate::commands::k8s_helpers::{
    ensure_kubeconfig_tempfile, kubectl_get_json, kubectl_get_json_cluster_wide,
};
use crate::commands::migration::plan_rows;
use crate::commands::platform::{PLATFORMSTACK_NAME, PLATFORMSTACK_NAMESPACE};
use crate::commands::state_paths::resolve_state_paths_to_report;
use crate::render::status::{backup_lines, platform_lines, PlatformRead};

pub fn run() -> Result<()> {
    // A report: a store other accounts can change is not refused here (WI-481); the cluster
    // half below reads the kubeconfig as every cluster command does, and is refused there.
    let resolved = resolve_state_paths_to_report(None)?;
    let state = State::load_or_default(&resolved.paths)?;
    // The target NAME, never the state. `?state` was inherited from the
    // skeleton this command replaced, where the whole struct was the
    // output; here it prints the entire store — cluster name, tier,
    // provider, the Hetzner block — above a report that says all of it
    // again, more legibly. At `debug` rather than `info` for the same
    // reason: this is a read-only command whose output IS the answer.
    debug!(target = %resolved.target_name, "status invoked");

    // The target's own configuration, for the fields the state file does
    // not carry. Best-effort: an unreadable target is not a reason to
    // withhold the rest of the report. config.yaml only (D.4a b).
    let configured_tier =
        cli_core::target::load_target_config(&resolved.store, &resolved.target_name)
            .ok()
            .and_then(|c| c.default_tier);

    for line in target_header_lines(&resolved.target_name, &state, configured_tier.as_deref()) {
        println!("{line}");
    }
    // D.4a T66, T73: where this store keeps its secrets, and this terminal's window. Never a
    // prompt; the cluster half below asks as every cluster command does. Beside the report,
    // one typed observation of the lock when the store reads `secrets: rotating` (WI-1024):
    // the same zero-wait probe the refusals classify, never a wait, never a secret.
    let report = read_lock_report();
    let key_change = match &report {
        Ok(r) => apprafter_core::lock::key_change_state(r, &resolved.store),
        Err(_) => None,
    };
    println!("{}", secrets_line(report, key_change.as_ref()));

    // The local half is already on screen, so from here every failure is
    // reported in place rather than returned. `?` on any of these would
    // throw away output the reader can act on.
    let kc = match ensure_kubeconfig_tempfile() {
        Ok(kc) => kc,
        Err(e) => {
            println!();
            for line in platform_lines(PlatformRead::Unreachable(e.to_string())) {
                println!("{line}");
            }
            println!(
                "{}",
                cli_core::style::warn(
                    "  applications and migration plans not checked — no cluster connection"
                )
            );
            return Ok(());
        }
    };

    let stack = kubectl_get_json(
        "platformstack",
        Some(PLATFORMSTACK_NAME),
        Some(PLATFORMSTACK_NAMESPACE),
        kc.path(),
    );
    println!();
    // D.5 d2b (WI-1001): a Found stack becomes the core's typed view exactly
    // once, here; the platform line and its filtered warning table render
    // from that view, and nothing downstream re-parses the raw JSON.
    let stack_view = stack
        .as_ref()
        .ok()
        .and_then(|s| s.as_ref())
        .map(apprafter_core::platform::view);
    let read = match (&stack, stack_view.as_ref()) {
        (Err(e), _) => PlatformRead::Unreachable(e.to_string()),
        (Ok(None), _) => PlatformRead::Absent,
        (Ok(Some(_)), Some(view)) => PlatformRead::Found(view),
        (Ok(Some(_)), None) => unreachable!("a stack that was read has a view"),
    };
    for line in platform_lines(read) {
        println!("{line}");
    }
    let now = chrono::Utc::now();

    // Backups get their own line, off the same PlatformStack read: a backup
    // that cannot run is the failure nobody notices until the day they need
    // the backup, so it is never folded into the condition table. One line
    // when all is well; the detail is `apprafter backup status` (WI-394).
    //
    // The facts are the core's (WI-1006), derived from the view built above —
    // FAILING vs not known to be working, pre-reporting operators, grace
    // windows, retention attention — and the renderer words them. The
    // ConfigMap read stays as lazy as it was: the callback is asked only for
    // a Working verdict, best-effort, so a failed read costs the line its
    // age and nothing else.
    if let Some(view) = stack_view.as_ref() {
        println!();
        let last_success = || Ok(runner_last_success(kc.path()));
        // The typed `BackupHealthy` condition the facts were derived from: the
        // verdicts carry no message, and the wording names the run judged from
        // this — a not-known verdict as much as a failing one.
        let healthy = view.conditions.iter().find(|c| c.type_ == "BackupHealthy");
        // The only error the facts could carry is a cancellation from the
        // callback, and this best-effort read raises none.
        if let Ok(backups) = apprafter_core::status::backups_view_with(view, now, last_success) {
            for line in backup_lines(&backups, healthy, now) {
                println!("{line}");
            }
        }
    }

    // ONE cluster-wide application read, and the typed roll-up derived from it ONCE
    // (WI-1010): pins, problem rows and the checked count come off the same list at
    // the same `now`, so the two sections describe one instant. The pinned section
    // is decorative and stays silent when the read failed; the problem section is
    // the one that must speak.
    let apps = ClusterApplications::read(kc.path());
    match &apps.apps {
        Ok(items) => {
            let rollup = apprafter_core::rollup::roll_up(items, apps.argo.as_deref().ok(), now);
            print_pinned_applications(&rollup.pinned);
            print_problem_applications(Ok(&rollup), &now);
        }
        Err(e) => print_problem_applications(Err(e), &now),
    }

    // ONE read and ONE derivation (WI-1010): the list is filtered into the core's
    // typed `PendingPlans` where it was read; the renderer below sees that, never
    // the raw list.
    let pending = kubectl_get_json_cluster_wide("migrationplan", None, kc.path()).map(|json| {
        let items = json
            .as_ref()
            .and_then(|v| v.get("items"))
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or_default();
        apprafter_core::migration::pending_plans(items)
    });
    println!();
    for line in pending_plan_lines(pending.as_ref()) {
        println!("{line}");
    }

    Ok(())
}

/// The local half: which target this is and what the CLI last recorded
/// about its cluster. Printed unconditionally and first, because it is
/// the only part that is true even when nothing else can be read — and
/// because an operator with several targets needs to know which one the
/// rest of the output is about before reading it.
pub(crate) fn target_header_lines(
    target: &str,
    state: &State,
    configured_tier: Option<&str>,
) -> Vec<String> {
    let text = |v: Option<String>| v.unwrap_or_else(|| "(unset)".to_string());
    // The tier lives in TWO places and the state file is the one that is
    // usually empty. `State.tier` is written by `apprafter init`; a
    // cluster stood up the documented way — `target add` then `up` —
    // never goes through `init`, so its state carries no tier while its
    // target config carries `default_tier` and `platform status` prints
    // "tier 1" off the PlatformStack. Reading only the state reported
    // `(unset)` for a cluster whose tier three other surfaces knew.
    let tier = state
        .tier
        .as_ref()
        .map(Tier::to_string)
        .or_else(|| configured_tier.map(str::to_string));
    vec![
        format!("Target: {target}"),
        format!("  cluster:  {}", text(state.cluster_name.clone())),
        format!("  tier:     {}", text(tier)),
        format!("  provider: {}", text(state.provider.clone())),
    ]
}

/// The store's lock report for the `secrets:` line: this terminal's window as its holder says
/// (`Status`, which restarts nothing), no limit asked for (so no ssh-agent is queried), and the
/// error's own words when the store cannot be read. Never a prompt, never the vault opened.
fn read_lock_report() -> std::result::Result<LockReport, String> {
    let ctx = crate::context::diagnostic_context().map_err(|e| e.to_string())?;
    let terminal = crate::holder_window::terminal_present();
    let place = crate::holder_window::HolderPlace::of(&ctx);
    let window =
        crate::holder_window::window_state(&ctx, &place, terminal).map_err(|e| e.to_string())?;
    let quiet = LimitClient::Cli {
        terminal: None,
        ssh: SshFacts::default(),
    };
    lock::status(&ctx, window, &quiet, &*crate::vault_access::slot_facts())
        .map_err(|e| e.to_string())
}

/// The `secrets:` line under the header (D.4a §3.13): files, locked with its slots and this
/// terminal's window, an interrupted lock (warn-styled), or why it cannot be read — a failed
/// read never reads as a state. A `secrets: rotating` store says what its lock observes
/// (WI-1024): a key change running right now gets retry words only, an interrupted one the
/// recovery advice as before, and an observation that could not be made carries its own
/// refusal — never read as either state.
pub(crate) fn secrets_line(
    report: std::result::Result<LockReport, String>,
    key_change: Option<&apprafter_core::lock::KeyChangeState>,
) -> String {
    match report {
        Ok(r) => match r.mode {
            SecretsMode::Files => {
                "  secrets:  in files (readable by any program running as you)".to_string()
            }
            SecretsMode::Locked => format!(
                "  secrets:  locked ({}) · {}",
                text::slot_kinds(&r.slots),
                text::window_words(&r.window)
            ),
            SecretsMode::Locking => cli_core::style::warn(
                "  secrets:  an earlier `apprafter lock on` did not finish — run it again, or \
                 `apprafter lock off` to back out",
            ),
            SecretsMode::Unlocking => cli_core::style::warn(
                "  secrets:  an earlier `apprafter lock off` did not finish — run it again",
            ),
            SecretsMode::Rotating => match key_change {
                Some(apprafter_core::lock::KeyChangeState::Running) => cli_core::style::warn(
                    "  secrets:  a key change is running right now — check again once it ends",
                ),
                Some(apprafter_core::lock::KeyChangeState::Interrupted) => cli_core::style::warn(
                    "  secrets:  an earlier key change (`apprafter lock rekey` or \
                     `apprafter lock recovery`) did not finish — run either again, or \
                     `apprafter lock off` to return the secrets to files",
                ),
                other => {
                    let why = match other {
                        Some(apprafter_core::lock::KeyChangeState::Uncheckable(e)) => {
                            format!(" ({e})")
                        }
                        _ => String::new(),
                    };
                    cli_core::style::warn(&format!(
                        "  secrets:  cannot tell whether a key change is running{why} — \
                         `apprafter doctor` says more"
                    ))
                }
            },
        },
        Err(why) => cannot_be_read(&why),
    }
}

/// A lock state that cannot be read, as the `secrets:` line says it (never as a state).
fn cannot_be_read(why: &str) -> String {
    cli_core::style::warn(&format!(
        "  secrets:  cannot be read ({why}) — `apprafter doctor` says more"
    ))
}

/// The MigrationPlans still waiting for a human, rendered from the core's typed
/// [`PendingPlans`] (WI-1010): the one derivation happened where the list was read,
/// and no raw Kubernetes list reaches this renderer.
///
/// Speaks on a read failure, and speaks when there is nothing pending,
/// for the reason the problem roll-up does: this section is part of the
/// answer to "is anything wrong", and an absent section cannot be told
/// apart from a check that did not run.
pub(crate) fn pending_plan_lines(
    plans: std::result::Result<&PendingPlans, &CliError>,
) -> Vec<String> {
    let pending = match plans {
        Ok(p) => p,
        Err(e) => {
            return vec![cli_core::style::warn(&format!(
                "Migration plans: could not read ({e}) — approval state unknown."
            ))]
        }
    };
    let rows = plan_rows(pending);
    if rows.is_empty() {
        return vec!["Migration plans: none awaiting approval.".to_string()];
    }
    let mut lines = vec![cli_core::style::warn(&format!(
        "Migration plans awaiting approval ({}) — rollouts are paused until each is decided:",
        rows.len()
    ))];
    lines.extend(
        rows.iter()
            .map(|r| cli_core::style::warn(&format!("  {r}"))),
    );
    lines.push("  run `apprafter migration approve <name>` to let one through".to_string());
    lines
}

/// The runner's record of its last successful backup (`lastSuccess` in the
/// `apprafter-backup-status` ConfigMap), for "last backup 3 hours ago".
///
/// Asked only for the core's Working verdict — the facts derivation gates
/// it ([`apprafter_core::status::backups_view_with`]) — and best-effort: the
/// age is a courtesy on a line that stands without it, so a failed read
/// leaves it out rather than failing `apprafter status`.
fn runner_last_success(kubeconfig: &std::path::Path) -> Option<String> {
    let cm = kubectl_get_json(
        "configmap",
        Some("apprafter-backup-status"),
        Some(PLATFORMSTACK_NAMESPACE),
        kubeconfig,
    )
    .ok()
    .flatten()?;
    cm.pointer("/data/lastSuccess")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .map(str::to_string)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn state() -> State {
        State {
            cluster_name: Some("apprafter-prod".to_string()),
            tier: Some(Tier::Solo),
            provider: Some("hetzner-cloud".to_string()),
            ..Default::default()
        }
    }

    #[test]
    fn the_header_names_the_target_the_rest_of_the_output_is_about() {
        let lines = target_header_lines("prod", &state(), None);
        assert!(lines[0].contains("prod"), "{lines:?}");
        assert!(
            lines.iter().any(|l| l.contains("apprafter-prod")),
            "{lines:?}"
        );
        assert!(
            lines.iter().any(|l| l.contains("hetzner-cloud")),
            "{lines:?}"
        );
    }

    #[test]
    fn the_header_renders_a_target_that_has_never_been_applied() {
        // `target add` writes a target long before `apply` writes a cluster
        // name. The header must still render — this is the state a reader is
        // in the first time they run the command.
        let lines = target_header_lines("fresh", &State::default(), None);
        assert_eq!(lines.len(), 4, "{lines:?}");
        assert!(lines.iter().any(|l| l.contains("(unset)")), "{lines:?}");
    }

    #[test]
    fn the_tier_falls_back_to_the_target_when_the_state_file_has_none() {
        // The live regression. `State.tier` is written by `apprafter
        // init`; a cluster stood up the documented way — `target add`
        // then `up` — never runs it, so the header read `(unset)` on a
        // cluster whose tier `target show` and `platform status` both
        // printed.
        let lines = target_header_lines("dev", &State::default(), Some("solo"));
        let tier = lines.iter().find(|l| l.contains("tier:")).unwrap();
        assert!(tier.contains("solo"), "{lines:?}");
    }

    #[test]
    fn the_state_file_still_wins_when_it_has_a_tier() {
        // The target's is a DEFAULT for the next provision; the state's
        // is what was actually provisioned. When they disagree, the
        // header must report what is running.
        let lines = target_header_lines("dev", &state(), Some("prod"));
        let tier = lines.iter().find(|l| l.contains("tier:")).unwrap();
        assert!(tier.contains("solo"), "{lines:?}");
        assert!(!tier.contains("prod"), "{lines:?}");
    }

    // The platform section's pure tests — versions and conditions — moved
    // with the typed renderer to `render::status` (D.5 d2b, WI-1001).

    #[test]
    fn no_pending_plans_still_prints_a_line() {
        // Same asymmetry the problem roll-up documents: an absent section
        // cannot be told apart from a check that did not run, and this
        // section is part of the answer to "is anything wrong".
        let lines = pending_plan_lines(Ok(&PendingPlans::default()));
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert!(lines[0].contains("none awaiting approval"), "{lines:?}");
    }

    #[test]
    fn a_pending_plan_is_named_and_says_what_it_is_blocking() {
        // As the command builds it (WI-1010): the core's one derivation off the
        // raw list, with this renderer seeing only the typed plans.
        let pending = apprafter_core::migration::pending_plans(&[json!({
            "metadata": { "name": "web-9f2", "namespace": "demo" },
            "spec": { "risks": { "classification": "data-migration" } }
        })]);
        let lines = pending_plan_lines(Ok(&pending));
        let rendered = lines.join("\n");
        assert!(rendered.contains("demo/web-9f2"), "{rendered}");
        assert!(rendered.contains("paused"), "{rendered}");
        assert!(rendered.contains("migration approve"), "{rendered}");
    }

    #[test]
    fn an_unreadable_plan_list_is_loud_not_silent() {
        let err = CliError::Other("forbidden".to_string());
        let lines = pending_plan_lines(Err(&err));
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert!(lines[0].contains("could not read"), "{lines:?}");
        assert!(
            !lines[0].contains("none"),
            "a failed read must never render as nothing pending: {lines:?}"
        );
    }

    use apprafter_core::lock::UnlockWindow;

    fn report(mode: apprafter_core::secrets::SecretsMode, window: UnlockWindow) -> LockReport {
        use apprafter_core::lock::SlotView;
        use apprafter_core::secrets::LockSlotKind;
        LockReport {
            store: "~/.config/apprafter".into(),
            store_id: Some("3f9c0a1b7d2e4c56".into()),
            targets: vec!["prod".into()],
            mode,
            slots: vec![
                SlotView {
                    id: None,
                    kind: LockSlotKind::Password,
                    label: "lock password".into(),
                    refused: None,
                    notes: Vec::new(),
                },
                SlotView {
                    id: None,
                    kind: LockSlotKind::RecoveryKey,
                    label: "recovery key".into(),
                    refused: None,
                    notes: Vec::new(),
                },
            ],
            window_minutes: 5,
            window,
            limits: vec![],
        }
    }

    /// D.4a §3.13: the `secrets:` line in every state; never a secret, never the vault.
    /// A rotating store says what its lock observes (WI-1024): held writer — retry words
    /// only; confirmed free — the interrupted advice; a refused probe — the refusal itself,
    /// never either state.
    #[test]
    fn the_secrets_line_says_where_the_secrets_are() {
        use apprafter_core::lock::HolderHardening;
        use apprafter_core::lock::KeyChangeState;
        use apprafter_core::secrets::SecretsMode as M;
        let open = UnlockWindow::Open {
            left_secs: 170,
            minutes: 5,
            holder_version: "0".into(),
            hardening: HolderHardening {
                non_dumpable: Some(true),
                deny_attach: None,
                core_off: true,
                memory_locked: true,
                process_dacl: None,
            },
        };
        let line = |mode, key_change: Option<&KeyChangeState>| {
            secrets_line(Ok(report(mode, UnlockWindow::Closed)), key_change)
        };
        assert_eq!(
            secrets_line(
                Ok(report(M::Files, UnlockWindow::NoTerminal)),
                None
            ),
            "  secrets:  in files (readable by any program running as you)"
        );
        assert_eq!(
            secrets_line(Ok(report(M::Locked, open)), None),
            "  secrets:  locked (password, recovery key) · unlocked in this terminal, 3 min left"
        );
        assert_eq!(
            line(M::Locked, None),
            "  secrets:  locked (password, recovery key) · no unlock window in this terminal"
        );
        assert!(line(M::Locking, None)
            .contains("an earlier `apprafter lock on` did not finish — run it again, or `apprafter lock off` to back out"));
        assert!(line(M::Unlocking, None)
            .contains("an earlier `apprafter lock off` did not finish — run it again"));
        assert!(
            line(M::Rotating, Some(&KeyChangeState::Interrupted)).contains(
                "an earlier key change (`apprafter lock rekey` or `apprafter lock recovery`) did \
             not finish — run either again, or `apprafter lock off` to return the secrets to \
             files"
            )
        );
        let running = line(M::Rotating, Some(&KeyChangeState::Running));
        assert_eq!(
            running,
            "  secrets:  a key change is running right now — check again once it ends"
        );
        assert!(
            !running.contains("did not finish") && !running.contains("lock off"),
            "a running change is never given recovery advice: {running}"
        );
        let uncheckable = line(
            M::Rotating,
            Some(&KeyChangeState::Uncheckable(CliError::Other(
                "the store is not private".into(),
            ))),
        );
        assert_eq!(
            uncheckable,
            "  secrets:  cannot tell whether a key change is running (the store is not \
             private) — `apprafter doctor` says more"
        );
        assert!(
            !uncheckable.contains("did not finish") && !uncheckable.contains("running right now"),
            "an uncheckable store is never read as either state: {uncheckable}"
        );
        let unobserved = line(M::Rotating, None);
        assert_eq!(
            unobserved,
            "  secrets:  cannot tell whether a key change is running — `apprafter doctor` says more"
        );
        let unreadable = secrets_line(
            Err("the vault /s/vault is damaged: x".into()),
            None,
        );
        assert!(
            unreadable.contains("cannot be read (the vault /s/vault is damaged: x)"),
            "{unreadable}"
        );
        assert!(
            !unreadable.contains("none") && !unreadable.contains("in files"),
            "a failed read never reads as a state"
        );
    }
}
