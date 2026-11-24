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
//! over one kubeconfig. The reads run through the CLI's own kubectl helpers
//! ([`KubectlReads`]), so the argv and the error texts are the ones this
//! command has always had (B1, B2); what this module adds to them is the
//! order, the local half, and what to print when the cluster cannot be
//! reached. The facts the shared read derives — the reach (B70), the section
//! verdicts, `NotChecked` vs `NotRead` — are no longer re-derived here. The
//! platform section's and the backup section's typed rendering live in
//! [`crate::render::status`]; the application roll-ups in
//! [`crate::commands::app_rollup`]; the MigrationPlan rows in
//! [`crate::commands::migration`].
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

use apprafter_core::cluster::ClusterReach;
use apprafter_core::error::UiError;
use apprafter_core::kube::{Kube, KubeGet, KubeList, KubeScope, KubeVersion};
use apprafter_core::lock::limits::{LimitClient, SshFacts};
use apprafter_core::lock::{self, text, LockReport};
use apprafter_core::migration::PendingPlans;
use apprafter_core::secrets::SecretsMode;
use apprafter_core::status::{read_with, Section};
use apprafter_core::{CancellationToken, CoreError, CoreResult};
use cli_core::{CliError, Result};
use cli_state::State;
use serde_json::Value;
use tracing::debug;

use crate::commands::app_rollup::{
    print_pinned_applications, print_problem_applications, ClusterApplications,
};
use crate::commands::k8s_helpers::{
    ensure_kubeconfig_tempfile, kubectl_get_json, kubectl_get_json_by_selector,
    kubectl_get_json_cluster_wide,
};
use crate::commands::migration::plan_rows;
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
    // is touched. A pointer left naming a removed target cannot become a [`TargetRef`],
    // and keeps the header this command has always printed for it — read as absent,
    // unset fields and all — until WI-526's dangling-target diagnostics say otherwise
    // (their own deliberate commit).
    let ctx = crate::context::legacy_context()?;
    let header = match apprafter_core::TargetRef::named(&ctx, &resolved.target_name) {
        Ok(target) => {
            apprafter_core::status::header(&ctx, &target)
                .map_err(crate::context::into_cli_error)?
        }
        Err(_) => legacy_local_header(&resolved)?,
    };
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
    // ONE kubeconfig acquisition (D.4a T44), and its failure still ends the
    // report with the local half alone — the platform line, then the warning
    // that nothing else was checked. That ending is the behavior WI-526's
    // dangling-target diagnostics commit will re-shape; this slice keeps the
    // bytes (WI-1040).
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

    // The cluster half is the core's shared reader (WI-1040): ONE typed
    // [`apprafter_core::status::ClusterHalf`], the same `read_with` Desktop
    // renders, from one pass over the kubeconfig this command materialised.
    // The reads run through the CLI's own kubectl helpers ([`KubectlReads`])
    // — the argv and the error texts are the ones this command has always had
    // (B1, B2) — and `read_with` fails only on a cancellation.
    let now = chrono::Utc::now();
    let cancel = CancellationToken::new();
    let kube = KubectlReads {
        kubeconfig: kc.path().to_path_buf(),
    };
    let half = read_with(&kube, now, &cancel).map_err(crate::context::into_cli_error)?;

    println!();
    for line in platform_lines(platform_read(&half.platform)) {
        println!("{line}");
    }

    // Backups are facts on the read stack, carried by the same typed half:
    // the core asked the runner's record once, for the one verdict where the
    // age is said. The typed `BackupHealthy` condition — the message's home
    // the wire's verdicts do not carry — is found on the very view the
    // platform line above rendered from.
    if let (Some(backups), Section::Read { value: Some(view) }) =
        (&half.backups, &half.platform)
    {
        println!();
        let healthy = view.conditions.iter().find(|c| c.type_ == "BackupHealthy");
        for line in backup_lines(backups, healthy, now) {
            println!("{line}");
        }
    }

    // WI-526 compatibility, deleted by the unreachable-short-circuit commit:
    // B9 stops the shared read after an unreachable FIRST read, and the typed
    // sections it skipped say `NotChecked`. Today's report still asks each of
    // them and words its own failure — a cluster that answers nothing names
    // every section's error, and a cluster that answers late
    // (`unreachable_then_readable`) still shows what it answered. Until that
    // deliberate flip, keep asking what was skipped: the platform error above
    // is the shared read's own, and no read below happens twice.
    if matches!(half.reach, ClusterReach::Unreachable { .. }) {
        ask_skipped_sections(kc.path(), &now);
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
             and that case asked them above"
        ),
    }

    // The typed `PendingPlans`, filtered where they were read (WI-1010); the
    // renderer below sees that, never the raw list.
    let plans = match &half.plans {
        Section::Read { value } => Ok(value),
        Section::NotRead { error } => Err(error),
        Section::NotChecked => unreachable!(
            "read_with reads the plans whenever it reads the applications"
        ),
    };
    println!();
    for line in pending_plan_lines(plans) {
        println!("{line}");
    }

    Ok(())
}

/// The typed platform section's three speeches (B12), converted once for the
/// renderer this command has always used ([`platform_lines`], D.5 d2b): what
/// the shared read answered, a cluster with no stack, or the read's own
/// refusal — the `CliError` the read raised, byte for byte (B2).
///
/// `NotChecked` cannot reach this shape from
/// [`apprafter_core::status::read_with`]: it answers the platform read or
/// carries its refusal. The only `NotChecked` platform is a failed ACCESS
/// (`status::read_with_opener`), whose door this command's kubeconfig
/// acquisition still is until WI-526's separate commits move it — and that
/// failure ends the report above.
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

/// The sections an unreachable first read skipped, asked the way this command
/// asked them before the shared read (WI-1040's only compatibility shim, and
/// WI-526 deletes it): the applications' roll-up and the plans, ONE read of
/// each, each speaking its own failure. The renderers are the typed ones, so
/// a refusal rides as the same [`UiError`] projection the shared read carries
/// — same words, byte for byte.
fn ask_skipped_sections(kubeconfig: &std::path::Path, now: &chrono::DateTime<chrono::Utc>) {
    let apps = ClusterApplications::read(kubeconfig);
    match &apps.apps {
        Ok(items) => {
            let rollup = apprafter_core::rollup::roll_up(items, apps.argo.as_deref().ok(), *now);
            print_pinned_applications(&rollup.pinned);
            print_problem_applications(Ok(&rollup), now);
        }
        Err(e) => {
            let error = UiError::from_diagnostic(e);
            print_problem_applications(Err(&error), now);
        }
    }

    let pending = kubectl_get_json_cluster_wide("migrationplan", None, kubeconfig).map(|json| {
        let items = json
            .as_ref()
            .and_then(|v| v.get("items"))
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or_default();
        apprafter_core::migration::pending_plans(items)
    });
    println!();
    match pending.as_ref() {
        Ok(p) => {
            for line in pending_plan_lines(Ok(p)) {
                println!("{line}");
            }
        }
        Err(e) => {
            let error = UiError::from_diagnostic(e);
            for line in pending_plan_lines(Err(&error)) {
                println!("{line}");
            }
        }
    }
}

/// The cluster reads behind the shared half (WI-1040): the CLI's own kubectl
/// helpers ([`crate::commands::k8s_helpers`]) presented as the core's [`Kube`],
/// so [`apprafter_core::status::read_with`] — the reader Desktop uses —
/// derives the report while every call stays the argv those helpers have
/// always run and every failure stays the very [`CliError`] they have always
/// produced (B1, B2: passed through, so every line that quotes it stays byte
/// for byte). The kubeconfig is the file this command materialised; the
/// helpers keep their own no-cache marker, their own environment and their
/// post-signal refusal, exactly as every other CLI read does.
///
/// The CLI hands no cancellation token to its children; the token `read_with`
/// checks between reads never trips here.
struct KubectlReads {
    kubeconfig: std::path::PathBuf,
}

/// The core's read scope in the helpers' language: no `-n` is the kubeconfig's
/// own namespace ([`KubeScope::Default`]) and a named namespace is that
/// namespace; the cluster-wide shape belongs to the helper that passes `-A`.
fn scope_namespace(scope: KubeScope<'_>) -> Option<&str> {
    match scope {
        KubeScope::Default | KubeScope::AllNamespaces => None,
        KubeScope::Namespace(namespace) => Some(namespace),
    }
}

impl Kube for KubectlReads {
    fn get(&self, q: &KubeGet<'_>, _cancel: &CancellationToken) -> CoreResult<Option<Value>> {
        // A cluster-wide get is `-A`, never the kubeconfig's default namespace:
        // the plans read (`migration::PLANS`) asks every namespace. The named
        // and default shapes are the plain getter's.
        let read = match q.scope {
            KubeScope::AllNamespaces => {
                kubectl_get_json_cluster_wide(q.resource, None, &self.kubeconfig)
            }
            _ => kubectl_get_json(q.resource, q.name, scope_namespace(q.scope), &self.kubeconfig),
        };
        read.map_err(CoreError::Cli)
    }

    fn list(&self, q: &KubeList<'_>, _cancel: &CancellationToken) -> CoreResult<Vec<Value>> {
        kubectl_get_json_by_selector(
            q.resource,
            q.selector,
            scope_namespace(q.scope),
            &self.kubeconfig,
        )
        .map_err(CoreError::Cli)
    }

    // The report asks no /version and no raw path — those are `platform
    // status`'s detail and `top`'s screens. The trait is Desktop's whole API;
    // these arms name the seam rather than pretend to an answer.
    fn server_version(&self, _cancel: &CancellationToken) -> CoreResult<KubeVersion> {
        Err(CoreError::Cli(CliError::Other(
            "apprafter status reads no /version".into(),
        )))
    }

    fn raw(
        &self,
        _path: &str,
        _cancel: &CancellationToken,
    ) -> CoreResult<std::result::Result<Value, String>> {
        Err(CoreError::Cli(CliError::Other(
            "apprafter status reads no raw paths".into(),
        )))
    }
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

/// The local header for a pointer that names no target — the one shape the core's
/// [`TargetRef`] cannot carry (its constructors refuse it, B8 (5)), and the behavior
/// WI-526's dangling-target diagnostics will replace. Until then the bytes stand: the
/// state read as this command has always read it, the tier derived exactly as the
/// core's [`apprafter_core::status::header`] derives it (state first, the target
/// configuration's default best-effort). An ordinary target never reaches this — its
/// header is the core's one read.
fn legacy_local_header(
    resolved: &crate::commands::state_paths::ResolvedStatePaths,
) -> Result<apprafter_core::status::TargetHeader> {
    let state = State::load_or_default(&resolved.paths)?;
    let configured_tier =
        cli_core::target::load_target_config(&resolved.store, &resolved.target_name)
            .ok()
            .and_then(|c| c.default_tier);
    Ok(apprafter_core::status::TargetHeader {
        name: resolved.target_name.clone(),
        cluster_name: state.cluster_name.clone(),
        tier: state.tier.as_ref().map(|t| t.to_string()).or(configured_tier),
        provider: state.provider.clone(),
    })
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
