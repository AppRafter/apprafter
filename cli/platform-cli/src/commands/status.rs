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
//! # It is read, not composed (WI-1040)
//!
//! Every signal here already had a reader, and the cluster half now has ONE:
//! [`apprafter_core::status::read_with`], the same shared reader Desktop
//! renders — the typed platform, backups, applications and plans of one pass
//! over one kubeconfig. The reads run through the one [`ClusterAccess`] this
//! command opens for the target the header named — the core's `KubectlKube`,
//! the guarded launch every D.5 reader uses, carrying the client's own flags
//! beside the mandatory no-cache marker (WI-1045): the explicit materialised
//! kubeconfig and the context's standard request timeout. What this module
//! adds to them is the order, the local half, and what to print when the
//! cluster cannot be reached: the access's ONE refusal — a missing `kubectl`
//! among them (WI-1046) — ends the report with the local half alone, the
//! diagnosis said once, never a "spawn kubectl" per section. The facts the
//! shared read derives — the reach (B70), the section verdicts, `NotChecked`
//! vs `NotRead` — are no longer re-derived here. The platform section's and
//! the backup section's typed rendering live in [`crate::render::status`];
//! the application roll-ups in [`crate::commands::app_rollup`]; the
//! MigrationPlan rows in [`crate::commands::migration`].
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

use apprafter_core::cluster::{ClusterAccess, ClusterReach};
use apprafter_core::error::UiError;
use apprafter_core::lock::limits::{LimitClient, SshFacts};
use apprafter_core::lock::{self, text, LockReport};
use apprafter_core::migration::PendingPlans;
use apprafter_core::secrets::SecretsMode;
use apprafter_core::status::{read_with, Section};
use apprafter_core::{CancellationToken, CoreError};
use cli_core::Result;
use tracing::debug;

use crate::commands::app_rollup::{print_pinned_applications, print_problem_applications};
use crate::commands::k8s_helpers::kubectl_get_json_cluster_wide;
use crate::commands::migration::plan_rows;
use crate::commands::reconcile_timeout::{self, ReconcileTimeout, RETAINED_CLAIM_KIND};
use crate::commands::state_paths::resolve_state_paths_to_report;
use crate::render::status::{backup_lines, platform_lines, PlatformRead};

pub fn run() -> Result<()> {
    // A report: a store other accounts can change is not refused here (WI-481); the cluster
    // half below reads the kubeconfig as every cluster command does, and is refused there.
    let resolved = resolve_state_paths_to_report(None)?;
    // The target NAME, never the state — the state itself is the core header's one read
    // (WI-1040), not this command's. `?state` was inherited from the skeleton this
    // command replaced, where the whole struct was the output; here it would print the
    // entire store above a report that says all of it again, more legibly. At `debug`
    // rather than `info` for the same reason: this is a read-only command whose output
    // IS the answer.
    debug!(target = %resolved.target_name, "status invoked");

    // The local header is the core's (WI-1040): [`apprafter_core::status::header`] — the
    // half Desktop renders — makes the ONE read of the target's state and of its
    // configuration, with the tier rule the CLI used to re-derive (B64), and no secret
    // is touched. The target resolved here is also the one the cluster half opens below:
    // never a second resolution of the active pointer, which could name another target
    // by the time it runs. A pointer left naming a removed target refuses before
    // anything is printed, as `top` does (B65, B8 (5)): the typed `target_not_found`
    // with its own way forward (`apprafter target list`, `apprafter target add`) and
    // exit 1 — never a header for a target that is not there, and never the cluster
    // half's no-server words, which would send the operator to `apply` against a
    // deleted target. The store's own I/O error on the same read propagates as itself;
    // only the typed missing target is the refusal.
    let ctx = crate::context::legacy_context()?;
    let target = apprafter_core::TargetRef::named(&ctx, &resolved.target_name)
        .map_err(crate::context::into_cli_error)?;
    let header =
        apprafter_core::status::header(&ctx, &target).map_err(crate::context::into_cli_error)?;
    for line in target_header_lines(&header) {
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
    //
    // ONE cluster access (D.5 B60, B63): [`ClusterAccess::open`] for the very
    // target the header named — the store's privacy, the server, `kubectl`
    // before anything is decrypted or asked, then the cached secret. Its one
    // refusal ends the report with the local half alone: a missing `kubectl`
    // is one typed diagnosis with its install hint (WI-1046), never a "spawn
    // kubectl" per section and never a server timeout. A pointer that names
    // no target never reaches here — it was refused above (B65) — and this
    // command never re-resolves the active pointer to read some other cluster.
    let now = chrono::Utc::now();
    let cancel = CancellationToken::new();
    let access = match ClusterAccess::open(&ctx, &target, &cancel) {
        Ok(access) => access,
        Err(e) => {
            print_access_refusal(&ctx, &target, e);
            return Ok(());
        }
    };

    // The cluster half is the core's shared reader (WI-1040): ONE typed
    // [`apprafter_core::status::ClusterHalf`], the same `read_with` Desktop
    // renders, over the access opened above — its `KubectlKube` gives every
    // read the client's own flags (the explicit materialised kubeconfig and
    // the context's standard request timeout, WI-1045) beside the mandatory
    // no-cache marker, so a cluster with no answer costs one timed read per
    // attempt, and `read_with` fails only on a cancellation.
    let half = read_with(access.kube(), now, &cancel).map_err(crate::context::into_cli_error)?;

    println!();
    for line in platform_lines(platform_read(&half.platform)) {
        println!("{line}");
    }

    // Backups are facts on the read stack, carried by the same typed half:
    // the core asked the runner's record once, for the one verdict where the
    // age is said. The typed `BackupHealthy` condition — the message's home
    // the wire's verdicts do not carry — is found on the very view the
    // platform line above rendered from.
    if let (Some(backups), Section::Read { value: Some(view) }) = (&half.backups, &half.platform) {
        println!();
        let healthy = view.conditions.iter().find(|c| c.type_ == "BackupHealthy");
        for line in backup_lines(backups, healthy, now) {
            println!("{line}");
        }
    }

    // B9, decided where it belongs — in the shared read (WI-1045): a first
    // request that could not reach the server is the only cluster contact
    // this report makes. `read_with` stopped there; the sections it skipped
    // are the typed `NotChecked`, and the report says so in place of counts
    // it does not have — an absent section would read as "nothing wrong" or
    // as a check that never ran. No further read asks a cluster that gave no
    // answer: not the workloads, not the Argo CD registrations, not the
    // migration plans.
    if matches!(half.reach, ClusterReach::Unreachable { .. }) {
        debug_assert!(
            matches!(half.apps, Section::NotChecked) && matches!(half.plans, Section::NotChecked),
            "an unreachable first read leaves every skipped section NotChecked"
        );
        println!(
            "{}",
            cli_core::style::warn(
                "  applications and migration plans not checked — the cluster did not answer"
            )
        );
        return Ok(());
    }

    // The typed roll-up, read and derived once — inside `read_with` (WI-1010):
    // the pinned section is decorative and silent, the problem section speaks.
    match &half.apps {
        Section::Read { value: rollup } => {
            print_pinned_applications(&rollup.pinned);
            print_problem_applications(Ok(rollup), &now);
        }
        Section::NotRead { error } => print_problem_applications(Err(error), &now),
        Section::NotChecked => unreachable!(
            "read_with reads the applications whenever the first read was not unreachable, \
             and an unreachable first read ended the report above"
        ),
    }

    // The typed `PendingPlans`, filtered where they were read (WI-1010); the
    // renderer below sees that, never the raw list.
    let plans = match &half.plans {
        Section::Read { value } => Ok(value),
        Section::NotRead { error } => Err(error),
        Section::NotChecked => {
            unreachable!("read_with reads the plans whenever it reads the applications")
        }
    };
    println!();
    for line in pending_plan_lines(plans) {
        println!("{line}");
    }

    if matches!(half.reach, ClusterReach::Reached) {
        let rc_events = reconcile_timeout::read_events(
            "apprafter-system",
            RETAINED_CLAIM_KIND,
            None,
            access.kubeconfig_path(),
        );
        let timeouts = reconcile_timeout::latest_by_name(&rc_events, RETAINED_CLAIM_KIND);
        if !timeouts.is_empty() {
            let live_retained = kubectl_get_json_cluster_wide(
                "retainedclaim.apprafter.io",
                Some("apprafter-system"),
                access.kubeconfig_path(),
            )
            .ok()
            .flatten()
            .and_then(|v| {
                v.get("items")
                    .and_then(serde_json::Value::as_array)
                    .cloned()
            });
            let lines = retained_claim_timeout_lines(&timeouts, live_retained.as_deref(), now);
            if !lines.is_empty() {
                println!();
                for (idx, line) in lines.iter().enumerate() {
                    if idx == 0 {
                        println!("{line}");
                    } else {
                        println!("{}", cli_core::style::warn(line));
                    }
                }
            }
        }
    }

    Ok(())
}

/// Format active `ReconcileTimedOut` events on `RetainedClaim` objects (`WI-418`).
///
/// A `RetainedClaim` has no status subresource, so `status_written_since` cannot
/// clear its timeout; instead, if `retained_items` is `Some(items)`, any
/// snapshot absent from live items (or carrying a different `uid`) has already
/// been deleted by GC and is suppressed. If `retained_items` is `None` (for
/// example, RBAC forbids listing `retainedclaim.apprafter.io`), warnings stay
/// visible rather than silently masking an abandoned GC pass.
pub(crate) fn retained_claim_timeout_lines(
    timeouts: &std::collections::BTreeMap<String, ReconcileTimeout>,
    retained_items: Option<&[serde_json::Value]>,
    now: chrono::DateTime<chrono::Utc>,
) -> Vec<String> {
    let mut entries = Vec::new();
    for (rc_name, timeout) in timeouts {
        let matched = if let Some(items) = retained_items {
            let Some(item) = items.iter().find(|it| {
                it.pointer("/metadata/name")
                    .and_then(serde_json::Value::as_str)
                    == Some(rc_name.as_str())
            }) else {
                continue;
            };
            let item_uid = item
                .pointer("/metadata/uid")
                .and_then(serde_json::Value::as_str);
            if timeout
                .uid
                .as_deref()
                .zip(item_uid)
                .is_some_and(|(theirs, ours)| theirs != ours)
            {
                continue;
            }
            Some(item)
        } else {
            None
        };
        let ago = cli_core::timefmt::humanise_relative(
            now.signed_duration_since(timeout.at)
                .max(chrono::Duration::zero()),
        );
        let within = timeout
            .deadline_secs
            .map(|n| format!(" (did not finish within {n}s)"))
            .unwrap_or_default();
        let summary = format!("last timed out {ago}{within}; the operator retries on its own");
        let label = matched
            .and_then(|it| {
                let claim_ns = it
                    .pointer("/spec/claimRef/namespace")
                    .and_then(serde_json::Value::as_str);
                let claim_name = it
                    .pointer("/spec/claimRef/name")
                    .and_then(serde_json::Value::as_str);
                claim_ns
                    .zip(claim_name)
                    .map(|(ns, n)| format!("{rc_name} (claim {ns}/{n})"))
            })
            .unwrap_or_else(|| rc_name.clone());
        entries.push(format!("  {label}: {summary}"));
    }
    if entries.is_empty() {
        return Vec::new();
    }
    let mut out = vec!["Retained claim cleanup:".to_string()];
    out.extend(entries);
    out
}

/// The typed platform section's three speeches (B12), converted once for the
/// renderer this command has always used ([`platform_lines`], D.5 d2b): what
/// the shared read answered, a cluster with no stack, or the read's own
/// refusal — the `UiError` the read raised, byte for byte (B2).
///
/// `NotChecked` cannot reach this shape at all: this command calls
/// [`apprafter_core::status::read_with`] only on an opened
/// [`ClusterAccess`], and a refused access ends the report before the read
/// starts.
fn platform_read(
    section: &Section<Option<apprafter_core::platform::PlatformStackView>>,
) -> PlatformRead<'_> {
    match section {
        Section::Read { value: Some(view) } => PlatformRead::Found(view),
        Section::Read { value: None } => PlatformRead::Absent,
        Section::NotRead { error } => PlatformRead::Unreachable(error.message.clone()),
        Section::NotChecked => {
            unreachable!("read_with answers the platform read or carries its refusal")
        }
    }
}

/// The report when the ONE cluster access is refused (`ClusterReach::from_error` decides
/// what it is), in place and with exit 0 — `doctor` owns the failing contract: the platform
/// line carries the refusal's own words (B2), a missing `kubectl` is followed by the typed
/// error's own install hint (WI-1046) — said once, instead of one "spawn kubectl" per
/// section — and the warning says which cluster sections were not checked. No read follows
/// a refused access.
fn print_access_refusal(
    ctx: &apprafter_core::Context,
    target: &apprafter_core::TargetRef,
    e: CoreError,
) {
    println!();
    let hint = tool_missing_install_hint(&e);
    // The words are the CLI's for this access's error: a lost age key keeps its target and
    // lost vault (D.5-e F16), everything else renders as it always did.
    let cli = crate::context::into_cli_error_for(ctx, target)(e);
    for line in platform_lines(PlatformRead::Unreachable(cli.to_string())) {
        println!("{line}");
    }
    for line in hint {
        println!("{line}");
    }
    println!(
        "{}",
        cli_core::style::warn(
            "  applications and migration plans not checked — no cluster connection"
        )
    );
}

/// The install hint for a refusal whose typed condition is [`ClusterReach::ToolMissing`]:
/// the typed error's own hint — the same words `top`'s report shows — each line indented as
/// this report's lines are. Empty for every other refusal (its line already says the way),
/// so a missing tool is never confused with a cluster that did not answer.
fn tool_missing_install_hint(e: &CoreError) -> Vec<String> {
    if !matches!(
        ClusterReach::from_error(e),
        ClusterReach::ToolMissing { .. }
    ) {
        return Vec::new();
    }
    let hint = match e {
        CoreError::Cli(cli_core::CliError::ExternalToolNotFound { install, .. }) => install.clone(),
        CoreError::ToolUnsupported { .. } => {
            crate::render::core_error::cli_help(e).unwrap_or_default()
        }
        // The reach's shape is one of the two above; a new one must be given its hint here
        // rather than silently losing it.
        _ => return Vec::new(),
    };
    hint.lines().map(|l| format!("  {l}")).collect()
}

/// The local half: which target this is and what the CLI last recorded
/// about its cluster. Printed unconditionally and first, because it is
/// the only part that is true even when nothing else can be read — and
/// because an operator with several targets needs to know which one the
/// rest of the output is about before reading it.
///
/// The facts are the core header's ([`apprafter_core::status::TargetHeader`],
/// WI-1040) — name, cluster, tier (state first, the target configuration's
/// default second, B64), provider — and the wording is this terminal's.
pub(crate) fn target_header_lines(header: &apprafter_core::status::TargetHeader) -> Vec<String> {
    let text = |v: Option<String>| v.unwrap_or_else(|| "(unset)".to_string());
    vec![
        format!("Target: {}", header.name),
        format!("  cluster:  {}", text(header.cluster_name.clone())),
        format!("  tier:     {}", text(header.tier.clone())),
        format!("  provider: {}", text(header.provider.clone())),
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
/// and no raw Kubernetes list reaches this renderer. A refusal is the typed section's
/// `NotRead` error — the read's own words (B2).
///
/// Speaks on a read failure, and speaks when there is nothing pending,
/// for the reason the problem roll-up does: this section is part of the
/// answer to "is anything wrong", and an absent section cannot be told
/// apart from a check that did not run.
pub(crate) fn pending_plan_lines(
    plans: std::result::Result<&PendingPlans, &UiError>,
) -> Vec<String> {
    let pending = match plans {
        Ok(p) => p,
        Err(e) => {
            return vec![cli_core::style::warn(&format!(
                "Migration plans: could not read ({}) — approval state unknown.",
                e.message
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

#[cfg(test)]
mod tests {
    use super::*;
    use cli_core::CliError;
    use serde_json::json;

    /// The header facts as the core's [`apprafter_core::status::header`] derives them
    /// (WI-1040): the tier rule — state first, the target configuration's default second —
    /// is the core's own, tested there; what this command owns is the rendering.
    fn typed_header(
        name: &str,
        cluster_name: Option<&str>,
        tier: Option<&str>,
        provider: Option<&str>,
    ) -> apprafter_core::status::TargetHeader {
        apprafter_core::status::TargetHeader {
            name: name.to_string(),
            cluster_name: cluster_name.map(str::to_string),
            tier: tier.map(str::to_string),
            provider: provider.map(str::to_string),
        }
    }

    #[test]
    fn the_header_names_the_target_the_rest_of_the_output_is_about() {
        let lines = target_header_lines(&typed_header(
            "prod",
            Some("apprafter-prod"),
            Some("solo"),
            Some("hetzner-cloud"),
        ));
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
        let lines = target_header_lines(&typed_header("fresh", None, None, None));
        assert_eq!(lines.len(), 4, "{lines:?}");
        assert!(lines.iter().any(|l| l.contains("(unset)")), "{lines:?}");
    }

    // The tier rule — `State.tier` first, the target configuration's `default_tier`
    // second, the state winning when they disagree — is the core header's (B64), and its
    // tests live with it in `apprafter_core::status`; the rendering above takes the
    // derived facts as they come.

    // The platform section's pure tests — versions and conditions — moved
    // with the typed renderer to `render::status` (D.5 d2b, WI-1001).

    // ---- WI-1046: the refused access's one diagnosis ----

    fn tool_not_found() -> CoreError {
        CoreError::from(CliError::ExternalToolNotFound {
            tool: "kubectl".into(),
            needed_by: "apprafter".into(),
            purpose: "talking to the cluster".into(),
            install: "Install kubectl:\n  • macOS      brew install kubectl".into(),
        })
    }

    /// The typed missing-tool error earns the error's own install hint, line for line and
    /// indented as this report's lines are: which tool is missing is said once in the
    /// platform line, the hint says how to get it — the same words `top`'s report shows.
    /// Nothing here spawns kubectl to find out.
    #[test]
    fn a_missing_kubectl_carries_the_typed_install_hint() {
        let e = tool_not_found();
        assert!(
            matches!(
                ClusterReach::from_error(&e),
                ClusterReach::ToolMissing { .. }
            ),
            "the typed missing tool is the ToolMissing reach"
        );
        let hint = tool_missing_install_hint(&e);
        assert_eq!(hint.len(), 2, "{hint:?}");
        assert!(hint[0].contains("Install kubectl:"), "{hint:?}");
        assert!(hint[1].contains("brew install kubectl"), "{hint:?}");
        assert!(hint.iter().all(|l| l.starts_with("  ")), "{hint:?}");
        // The real table's hint carries every platform's way in, whole.
        let real = tool_missing_install_hint(&CoreError::from(CliError::ExternalToolNotFound {
            tool: "kubectl".into(),
            needed_by: "apprafter".into(),
            purpose: "talking to the cluster".into(),
            install: cli_core::tools::KUBECTL.install.to_string(),
        }));
        assert!(real.len() >= 5, "{real:?}");
        assert!(
            real.iter().any(|l| l.contains("apt install kubectl")),
            "{real:?}"
        );
        assert!(
            real.iter().any(|l| l.contains("nix profile install")),
            "{real:?}"
        );
    }

    /// The other ToolMissing shape — a shim that cannot be run — takes the typed error's
    /// own CLI help as its hint; every refusal that is NOT a missing tool takes none, its
    /// platform line already saying the way: no second diagnosis, no hint where the words
    /// are not. A no-server target stays its own reach, before any tool question.
    #[test]
    fn only_a_missing_tool_carries_an_install_hint() {
        let shim = CoreError::ToolUnsupported {
            tool: "kubectl".into(),
            path: "C:\\bin\\kubectl.cmd".into(),
        };
        let hint = tool_missing_install_hint(&shim);
        assert!(!hint.is_empty(), "{hint:?}");
        assert!(hint.join(" ").contains(".exe"), "{hint:?}");

        let no_server = CoreError::NoCluster {
            target: "prod".into(),
            why: apprafter_core::cluster::NoClusterWhy::NotProvisioned,
        };
        assert!(
            matches!(
                ClusterReach::from_error(&no_server),
                ClusterReach::NoCluster { .. }
            ),
            "no server is its own reach, decided before any tool question"
        );
        assert!(tool_missing_install_hint(&no_server).is_empty());
        assert!(tool_missing_install_hint(&CoreError::from(CliError::Other(
            "the target store is locked".into()
        )))
        .is_empty());
    }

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
        let err = UiError::from(&CoreError::from(CliError::Other("forbidden".to_string())));
        let lines = pending_plan_lines(Err(&err));
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert!(lines[0].contains("could not read"), "{lines:?}");
        assert!(
            !lines[0].contains("none"),
            "a failed read must never render as nothing pending: {lines:?}"
        );
    }

    // ---- WI-1040: the shared read's typed platform section feeds the renderer this
    // ---- command has always used (D.5 d2b moved the three speeches there).

    #[test]
    fn the_typed_platform_section_keeps_its_three_speeches() {
        // A read stack renders as what it is: the version line off the view.
        let view = apprafter_core::platform::view(&json!({
            "status": { "currentVersion": "0.2.80" }
        }));
        let lines = platform_lines(platform_read(&Section::Read { value: Some(view) }));
        assert!(lines[0].contains("0.2.80"), "{lines:?}");

        // An answered absence says bootstrap is unfinished, not that the cluster failed.
        let absent = platform_lines(platform_read(&Section::Read { value: None }));
        assert!(absent[0].contains("cluster-bootstrap"), "{absent:?}");
        assert!(!absent[0].contains("could not read"), "{absent:?}");

        // A refusal carries the read's own words (B2), never a verdict on the cluster.
        let error = UiError::from(&CoreError::from(CliError::Other("boom".to_string())));
        let unread = platform_lines(platform_read(&Section::NotRead { error }));
        assert_eq!(unread.len(), 1, "{unread:?}");
        assert!(
            unread[0].contains("could not read the cluster (boom)"),
            "{unread:?}"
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
            secrets_line(Ok(report(M::Files, UnlockWindow::NoTerminal)), None),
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
        let unreadable = secrets_line(Err("the vault /s/vault is damaged: x".into()), None);
        assert!(
            unreadable.contains("cannot be read (the vault /s/vault is damaged: x)"),
            "{unreadable}"
        );
        assert!(
            !unreadable.contains("none") && !unreadable.contains("in files"),
            "a failed read never reads as a state"
        );
    }

    #[test]
    fn retained_claim_timeout_lines_clear_when_snapshot_gone_and_keep_when_list_unreadable() {
        use chrono::TimeZone;
        let now = chrono::Utc.with_ymd_and_hms(2026, 10, 2, 12, 0, 0).unwrap();
        let mut timeouts = std::collections::BTreeMap::new();
        timeouts.insert(
            "claim-apps-web-pg".to_string(),
            ReconcileTimeout {
                at: now - chrono::Duration::minutes(2),
                deadline_secs: Some(120),
                uid: Some("u-rc-1".to_string()),
                reporter: Some("apprafter-retainedclaim-gc".to_string()),
            },
        );
        let live = serde_json::json!([{
            "metadata": { "name": "claim-apps-web-pg", "namespace": "apprafter-system", "uid": "u-rc-1" },
            "spec": { "claimRef": { "namespace": "apps", "name": "web-pg" } }
        }]);
        assert_eq!(
            retained_claim_timeout_lines(&timeouts, Some(live.as_array().unwrap()), now),
            vec![
                "Retained claim cleanup:".to_string(),
                "  claim-apps-web-pg (claim apps/web-pg): last timed out 2 minutes ago (did not finish within 120s); the operator retries on its own".to_string(),
            ]
        );
        // Gone from live list -> suppressed.
        assert!(retained_claim_timeout_lines(&timeouts, Some(&[]), now).is_empty());
        // Live list unreadable (None) -> still surfaced (never mask).
        assert_eq!(
            retained_claim_timeout_lines(&timeouts, None, now),
            vec![
                "Retained claim cleanup:".to_string(),
                "  claim-apps-web-pg: last timed out 2 minutes ago (did not finish within 120s); the operator retries on its own".to_string(),
            ]
        );
    }
}
