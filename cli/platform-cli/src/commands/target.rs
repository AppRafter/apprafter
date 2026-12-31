// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! `apprafter target …` subcommand handlers.
//!
//! `add` (with `--force` and `--renew`), `list`, `show`, `use`, `rename`, `remove` and `ip` run
//! on apprafter-core (`apprafter_core::target`); `machine` lives in `target_machine.rs`, the
//! wizard in `target_wizard.rs`. The core does the work: the checks, the provider calls and
//! the store edits, each mutation as a plan, then its execution under the store lock. This
//! module keeps the CLI's part: the wizard and the inputs it requires, the CLI-only refusals,
//! the confirmation prompt, the `info!` lines, and the output. Every core error is rendered
//! through [`crate::render::core_error::report`], which adds the CLI's help.
//!
//! `cert`, `domain` and `firewall` are still the CLI's own code.

use std::io::IsTerminal;
use std::path::PathBuf;

use apprafter_core::secrets::{SecretsMode, StoredToken};
use apprafter_core::target::{
    self as core_target, CliDefaultPointer, SkuCheck, TargetRemoved, TargetReport,
};
use apprafter_core::{
    ActivePointerChange, CancellationToken, Context, CoreError, CoreResult, Outcome, SecretString,
    TargetRef,
};
use cli_core::target::TargetStorePaths;
use cli_core::{CliError, Result};
use tabled::{settings::Style, Table, Tabled};
use tracing::info;

use crate::cli::{TargetCertCommand, TargetCommand};
use crate::commands::k8s_helpers::{
    ensure_kubeconfig_tempfile, kubectl_apply_server_side, kubectl_get_json,
};
use cli_providers::cert::{
    build_tls_secret, expiry_status, parse_and_validate, validate_cert_name, ExpiryStatus,
};

use crate::commands::state_paths::resolve_state_paths;
use crate::render::core_error::report;
use crate::render::reporter::CliReporter;

/// `apprafter target …` for the sub-commands `dispatch` does not route to a core-backed arm.
/// `ip` runs on apprafter-core and renders its own errors
/// ([`crate::render::core_error::report`]); every other sub-command here is today's code, its
/// `CliError` mapped at this boundary.
pub fn run(action: TargetCommand) -> miette::Result<()> {
    match action {
        TargetCommand::Cert { action } => run_cert(action).map_err(miette::Report::new),
        TargetCommand::Domain { action } => {
            crate::commands::target_domain::run(action).map_err(miette::Report::new)
        }
        TargetCommand::Firewall { action } => {
            crate::commands::target_firewall::run(action).map_err(miette::Report::new)
        }
        TargetCommand::Ip => run_ip(),
        TargetCommand::Add { .. }
        | TargetCommand::List
        | TargetCommand::Show { .. }
        | TargetCommand::Use { .. }
        | TargetCommand::Rename { .. }
        | TargetCommand::Remove { .. }
        | TargetCommand::Machine { .. } => {
            unreachable!("`dispatch` runs this sub-command on the core")
        }
    }
}

/// Plain bundle so the orchestration body below has one parameter
/// to thread instead of eleven. Field shapes mirror the clap flags
/// exactly; keep the rename pressure low by not introducing
/// intermediate types.
pub struct AddArgs {
    /// Optional because the wizard prompts for it. Mandatory at
    /// the save step — `run_add` errors with a clear message if
    /// we reach save with `name == None`.
    pub name: Option<String>,
    pub provider: Option<String>,
    pub token: Option<String>,
    pub ssh_key: Option<PathBuf>,
    pub region: Option<String>,
    pub tier: Option<String>,
    pub cluster_name: Option<String>,
    pub force: bool,
    pub renew: bool,
    pub no_interactive: bool,
    pub no_ping: bool,
    /// 2.16h: preferred server type SKU to persist in the target store.
    pub server_type: Option<String>,
    /// Which of `token` / `ssh_key` were typed, not taken from `HCLOUD_TOKEN` /
    /// `APPRAFTER_SSH_PUBLIC_KEY_PATH` ([`renew_token`]).
    pub typed: crate::dispatch::Typed,
}

/// `target add` (and `--renew`) on the core. The CLI keeps the wizard, the inputs it requires
/// (name, `--provider`, `--token`) with today's texts and in today's order, the `info!` line
/// and the output; the checks, the ping, the SKU check and the save are the core's
/// (`plan_add` / `execute_add`). The save-time ping runs even after the wizard verified the
/// token (R2).
pub(crate) fn add(mut args: AddArgs) -> miette::Result<()> {
    // Decide before validating: the wizard is allowed to fill the missing inputs, so `apprafter
    // target add` (no name) is not rejected up front on a TTY. The wizard always fires on a TTY
    // so the optional fields get prompted too; pre-supplied fields are silent through
    // per-prompt prefill checks.
    let want_wizard = crate::commands::target_wizard::should_use_wizard(
        args.no_interactive,
        std::io::stdin().is_terminal(),
        std::io::stdout().is_terminal(),
    );
    // The context is built before the wizard only when the wizard runs, so the flag-driven
    // order (the `info!` line, then the context) is unchanged.
    let early = if want_wizard {
        Some(crate::context::cli_context()?)
    } else {
        None
    };
    if let Some(ctx) = &early {
        // WI-478 (d4a-h F1's class): the wizard asks for a token, and the save refuses a store
        // other accounts can change (`store_not_private`, under the store lock); so it is
        // refused here, before the wizard asks anything. Read only.
        cli_core::store_privacy::ensure_private(&ctx.store())
            .map_err(|e| report(CoreError::from(e)))?;
        run_wizard_into_args(ctx, &mut args).map_err(report)?;
    }

    let name = args.name.clone().ok_or_else(name_required)?;
    info!(target = %name, renew = args.renew, force = args.force, "target add invoked");
    core_target::validate_name(&name).map_err(|problem| {
        report(CoreError::InvalidTargetName {
            name: name.clone(),
            problem,
        })
    })?;
    let ctx = match early {
        // Checked before the wizard.
        Some(c) => c,
        None => {
            let ctx = crate::context::cli_context()?;
            // WI-481: the flag-driven path too refuses a store other accounts can change before
            // it reads a file of it — a renewal reads the target's files first — so a target
            // folder another account owns is refused by name, never a bare "Permission denied".
            cli_core::store_privacy::ensure_private(&ctx.store())
                .map_err(|e| report(CoreError::from(e)))?;
            ctx
        }
    }
    .with_no_ping(args.no_ping);

    if args.renew {
        return renew(&ctx, args, &name);
    }

    let provider = args.provider.clone().ok_or_else(provider_required)?;
    // Today's order: the provider is refused before the token is asked for.
    check_provider(&provider).map_err(report)?;
    let token = args
        .token
        .clone()
        .ok_or_else(|| token_required(&provider))?;
    let plan = core_target::plan_add(
        &ctx,
        core_target::AddArgs {
            name: name.clone(),
            provider,
            token: SecretString::new(token.clone()),
            ssh_key: args.ssh_key,
            region: args.region,
            tier: args.tier,
            cluster_name: args.cluster_name,
            server_type: args.server_type,
            force: args.force,
        },
    )
    .map_err(report)?;
    // What a forced overwrite changes and keeps, as planned (an edit made during the ping is
    // merged too, but these lines describe the plan).
    let fields = force_lines(&plan.changes);
    let added = completed(
        core_target::execute_add(&ctx, plan, &CliReporter, &CancellationToken::new())
            .map_err(report)?,
    )?;

    if let Some(check) = &added.sku {
        println!("{}", sku_line(check));
    }
    println!(
        "{}",
        add_saved_line(&added, add_verified_suffix(args.no_ping))
    );
    for line in fields {
        println!("{line}");
    }
    Ok(())
}

/// The line `target add` ends with, for each way the CLI default can stand after the save
/// (bug 1: re-adding the active target with `--force` used to advise switching to it):
/// - it moved to this target (a fresh store): "saved and set as active";
/// - it already named this target, which was overwritten: "overwritten (it stays the active
///   target)";
/// - it already named this target, which did not exist until now: "saved (it is the active
///   target)";
/// - it names another target, or none: today's advice to `target use` it.
pub(crate) fn add_saved_line(a: &core_target::TargetAdded, suffix: &str) -> String {
    let name = &a.name;
    match (&a.cli_default, a.is_cli_default, a.replaced) {
        (Some(_), _, _) => {
            format!("target `{name}` saved and set as active (first target on fresh store){suffix}")
        }
        (None, true, true) => {
            format!("target `{name}` overwritten (it stays the active target){suffix}")
        }
        (None, true, false) => format!("target `{name}` saved (it is the active target){suffix}"),
        (None, false, _) => format!(
            "target `{name}` saved (active target unchanged — use `apprafter target use {name}` \
             to switch){suffix}"
        ),
    }
}

/// One line per field of a forced overwrite, in plan order, so no field changes without the
/// CLI saying so (bug 8): `  updated <field>: <old> → <new>` for the plan's `Update Target`
/// changes (a flag, or a wizard answer, that differs from the stored value), `  kept <field>:
/// <value>` for its `Keep Target` ones (the fields not passed or passed unchanged, and the
/// firewall toggle, which no flag sets).
pub(crate) fn force_lines(changes: &[apprafter_core::PlannedChange]) -> Vec<String> {
    use apprafter_core::ChangeAction;
    changes
        .iter()
        .filter(|c| c.kind == "Target")
        .filter_map(|c| {
            let verb = match c.action {
                ChangeAction::Update => "updated",
                ChangeAction::Keep => "kept",
                _ => return None,
            };
            c.detail.as_deref().map(|d| format!("  {verb} {d}"))
        })
        .collect()
}

/// `provider` is one of the core's supported providers (the one list,
/// `apprafter_core::provider::SUPPORTED_PROVIDERS`); else the core's
/// [`CoreError::UnknownProvider`]. The `add` arm and the wizard's provider prompt both ask it.
pub(crate) fn check_provider(provider: &str) -> CoreResult<()> {
    let supported = apprafter_core::provider::SUPPORTED_PROVIDERS;
    if supported.contains(&provider) {
        Ok(())
    } else {
        Err(CoreError::UnknownProvider {
            provider: provider.to_string(),
            supported: supported.iter().map(|p| p.to_string()).collect(),
        })
    }
}

/// A command line that cannot work as given — CLI-input policy, never a domain refusal (those
/// are the core's): today's message, with the way forward as its help.
pub(crate) fn usage(message: impl Into<String>, help: impl Into<String>) -> miette::Report {
    miette::Report::new(CliError::UsageRefused {
        message: message.into(),
        help: help.into(),
    })
}

/// `target add` with no name, and no wizard to ask for one.
pub(crate) fn name_required() -> miette::Report {
    usage(
        "target name required — pass it as a positional argument (`apprafter target add <name>`) \
         or run on a TTY to enter the wizard",
        "Pass the name as the first argument (`apprafter target add <name> …`), or run the \
         command in a terminal without `--no-interactive` to use the wizard.",
    )
}

/// `target add` with no `--provider`, and no wizard to ask for one.
pub(crate) fn provider_required() -> miette::Report {
    let supported = apprafter_core::provider::SUPPORTED_PROVIDERS.join(", ");
    usage(
        format!("`--provider` is required (supported: {supported})"),
        format!(
            "Pass `--provider <provider>`, one of: {supported}. Or run the command in a terminal \
             without `--no-interactive` to use the wizard."
        ),
    )
}

/// `target add` (or `--renew`) with no token, and no wizard to ask for one.
pub(crate) fn token_required(provider: &str) -> miette::Report {
    usage(
        format!("`--token` is required for provider `{provider}` (or set `HCLOUD_TOKEN` env var)"),
        format!(
            "Pass `--token <64 characters>` or set `HCLOUD_TOKEN`; create a token in {}.",
            cli_core::target::HETZNER_API_TOKENS_PAGE
        ),
    )
}

/// `--renew`'s errors: a target that does not exist is the not-found error with renew's way
/// forward (drop `--renew`); anything else renders as [`report`] does.
pub(crate) fn renew_missing(e: CoreError) -> miette::Report {
    let help = match &e {
        CoreError::TargetNotFound { name, .. } => format!(
            "There is no target `{name}` to renew: drop `--renew` to create it fresh \
             (`apprafter target add {name} --provider hetzner-cloud …`)."
        ),
        _ => return report(e),
    };
    crate::render::core_error::report_with_help(e, &help)
}

/// `target rename`'s errors: a destination that is taken gets rename's way forward (`target
/// add`'s help names `--force` and `--renew`, which rename does not have); anything else renders
/// as [`report`] does.
pub(crate) fn rename_refused(e: CoreError) -> miette::Report {
    let help = match &e {
        CoreError::TargetExists { name } => format!(
            "Pick another name, or remove the existing `{name}` first (`apprafter target remove \
             {name}`); nothing was renamed."
        ),
        _ => return report(e),
    };
    crate::render::core_error::report_with_help(e, &help)
}

/// `target remove` with neither `--yes` nor a terminal to ask in.
pub(crate) fn removal_needs_yes(name: &str) -> miette::Report {
    miette::Report::new(CliError::ConfirmationRequired {
        action: format!("removing target `{name}`"),
    })
}

/// Same idea as [`add_verified_suffix`], for the `--renew` path — a rotation
/// that never touched the API has not proved the NEW token works.
pub(crate) fn renew_verified_suffix(no_ping: bool) -> &'static str {
    if no_ping {
        " (token NOT verified — `--no-ping` was passed)"
    } else {
        " (token verified against Hetzner Cloud)"
    }
}

/// What the SKU check of `target add --server-type` found, printed after the save (bug 7: a
/// validated type used to print nothing). A validated type names the region it was checked in,
/// and says when that was the default region (no `--region` was passed, so the target stores
/// none); an unchecked one is [`sku_not_validated_line`].
pub(crate) fn sku_line(check: &SkuCheck) -> String {
    match check {
        SkuCheck::Validated {
            sku,
            region,
            region_was_default,
        } => format!(
            "server type `{sku}` validated against Hetzner Cloud for region `{region}`{}",
            if *region_was_default {
                " (the default region; `--region` was not passed)"
            } else {
                ""
            }
        ),
        SkuCheck::NotValidated { sku } => sku_not_validated_line(sku),
    }
}

/// Notice printed when `--no-ping` skipped the SKU check. It has to be loud:
/// the value lands in the target store either way, and only the next `apply`
/// will find out it does not exist.
pub(crate) fn sku_not_validated_line(sku: &str) -> String {
    format!("server type `{sku}` NOT validated against the Hetzner API (`--no-ping` was passed)")
}

/// Suffix on the `target add` confirmation stating whether the token was
/// actually authenticated. `--no-ping` saves an UNVERIFIED credential, and the
/// operator has to be told rather than left assuming a green run means a
/// working token.
pub(crate) fn add_verified_suffix(no_ping: bool) -> &'static str {
    if no_ping {
        " (token NOT verified against the API — `--no-ping` was passed)"
    } else {
        " (token verified against Hetzner Cloud)"
    }
}

/// Fill `args` from wizard prompts for whatever fields aren't
/// already supplied, reading through `ctx` (the core's token ping,
/// machine catalogue, region latencies and SSH key candidates).
/// Split out so the main `add` body reads linearly.
fn run_wizard_into_args(ctx: &Context, args: &mut AddArgs) -> CoreResult<()> {
    use crate::commands::target_wizard;
    if args.renew {
        // Renew wizard needs the existing target's provider, so
        // prompt for the name first (if missing) and load the
        // target so we know what provider's validator to wire.
        if args.name.is_none() {
            let n = inquire::Text::new("Target name to rotate credentials for:")
                .with_validator(|v: &str| match core_target::validate_name(v) {
                    Ok(()) => Ok(inquire::validator::Validation::Valid),
                    Err(problem) => Ok(inquire::validator::Validation::Invalid(
                        problem.reason(v).into(),
                    )),
                })
                .prompt()
                .map_err(map_wizard_prompt_error)?;
            args.name = Some(n);
        }
        // Both of the target's files, as before: a missing target is the raw `TargetNotFound`,
        // an unreadable one its file's error — the token record through the core's secret
        // store, never the token.
        let existing = core_target::readable_config(ctx, args.name.as_deref().unwrap())?;
        if renew_wizard_asks(args.typed) {
            let (token, _verified) =
                target_wizard::run_renew_wizard(ctx, &existing.provider, args.no_ping)?;
            args.token = Some(token);
        }
    } else {
        let out = target_wizard::run_add_wizard(ctx, args)?;
        merge_wizard_output(args, out);
    }
    Ok(())
}

/// Fold the wizard's answers into `args`.
///
/// Name / provider / token always come from the wizard (it prefills them from
/// the flags and re-emits whatever the operator confirmed). Every OPTIONAL
/// field is flag-wins: an explicitly-passed `--region` / `--tier` /
/// `--ssh-key` / `--server-type` must survive a wizard run that defaulted it,
/// or the flag silently does nothing.
pub(crate) fn merge_wizard_output(
    args: &mut AddArgs,
    out: crate::commands::target_wizard::WizardOutput,
) {
    args.name = Some(out.name);
    args.provider = Some(out.provider);
    args.token = Some(out.token);
    if args.ssh_key.is_none() {
        args.ssh_key = out.ssh_key;
    }
    if args.region.is_none() {
        args.region = out.region;
    }
    if args.tier.is_none() {
        args.tier = out.tier;
    }
    // Merge the wizard's machine-matrix choice for server_type.
    // The flag (`--server-type`) takes precedence; the matrix
    // result fills the field only when the flag was absent.
    if args.server_type.is_none() {
        args.server_type = out.server_type;
    }
    // `out.token_already_verified` is collected but currently
    // unused — the save-time ping below re-verifies (~200ms)
    // to keep the on-save check authoritative. A future
    // optimisation can short-circuit when the wizard's ping
    // already succeeded within the same invocation.
    let _ = out.token_already_verified;
}

/// Translate an `inquire` prompt failure raised inside the wizard.
///
/// A Ctrl-C / Esc is a deliberate abort and must read like one — `apprafter::op::cancelled`,
/// as at the lock prompt, never the catch-all that asks to file an issue (d4a-h F8); anything
/// else keeps its underlying detail so a broken terminal is diagnosable.
pub(crate) fn map_wizard_prompt_error(err: inquire::InquireError) -> CliError {
    match err {
        inquire::InquireError::OperationCanceled | inquire::InquireError::OperationInterrupted => {
            CliError::Cancelled
        }
        other => CliError::Other(format!("wizard prompt failed: {other}")),
    }
}

/// `target add --renew` on the core, in today's order: the target (both of its files, as
/// `load_renewable` read them), the config-flag refusal, the token [`renew_token`] picks, then
/// `plan_renew` (format, SSH key, "does anything change") and `execute_renew` (ping a new token,
/// then the patch under the lock). Renew changes what differs from what is stored: a typed
/// `--ssh-key` with no typed `--token` changes only the key and leaves the credentials as they
/// are — an `HCLOUD_TOKEN` is not used then, and a note says so when it holds another token. A
/// key from `APPRAFTER_SSH_PUBLIC_KEY_PATH` is applied only beside a new token.
fn renew(ctx: &Context, args: AddArgs, name: &str) -> miette::Result<()> {
    let tref = TargetRef::named(ctx, name).map_err(renew_missing)?;
    // Both of the target's files, as `load_renewable` read them: the config, then the stored
    // token as the core's renewal reads it (`stored_for_renewal`, D.4a T42, T34, T43): a
    // record this store never uses — a token in clear on a locked store, another store's
    // marker, a marker without a vault entry — is no stored token, so the renewal every
    // refusal of those three names replaces it instead of refusing again.
    let provider = cli_core::target::load_target_config(&ctx.store(), name)
        .map_err(|e| renew_missing(e.into()))?
        .provider;
    let stored_token = core_target::stored_for_renewal(ctx, name).map_err(renew_missing)?;
    let stored_token = stored_token.as_ref().map(SecretString::expose);
    // `--renew` deliberately ignores the config flags; refusing them up front beats silently
    // dropping a value the operator passed.
    reject_config_flags_on_renew(
        args.provider.as_deref(),
        args.region.as_deref(),
        args.tier.as_deref(),
        args.cluster_name.as_deref(),
        args.server_type.as_deref(),
    )
    .map_err(miette::Report::new)?;
    let mut token = args.token;
    // A key-only renewal: `HCLOUD_TOKEN` is not this command's token. Kept for the note.
    let unused_env_token = match renew_token(args.typed) {
        RenewToken::KeyOnly => token
            .take()
            .filter(|env| stored_token != Some(env.as_str())),
        RenewToken::Typed | RenewToken::AskOrEnv => None,
    };
    if token.is_none() && renew_token(args.typed) != RenewToken::KeyOnly {
        return Err(token_required(&provider));
    }
    // Rule 3: a key from `APPRAFTER_SSH_PUBLIC_KEY_PATH` rides only beside a real rotation. The
    // core counts the stored token as no token, so beside one the env key alone would make the
    // renewal key-only; without it the core refuses "token unchanged", as before key-only
    // renewals existed. A typed `--ssh-key` is always applied (`--token <stored> --ssh-key
    // <new>` is key-only on purpose).
    let rotates = token
        .as_ref()
        .is_some_and(|t| stored_token != Some(t.as_str()));
    let ssh_key = if args.typed.ssh_key || rotates {
        args.ssh_key
    } else {
        None
    };
    let plan = core_target::plan_renew(
        ctx,
        &tref,
        core_target::RenewArgs {
            token: token.map(SecretString::new),
            ssh_key,
        },
    )
    .map_err(renew_missing)?;
    let replaces = plan.payload.replaces();
    let renewed = completed(
        core_target::execute_renew(ctx, plan, &CliReporter, &CancellationToken::new())
            .map_err(renew_missing)?,
    )?;
    if unused_env_token.is_some() {
        eprintln!("{}", unused_env_token_note(name));
    }
    // A record the store never used is never replaced unseen (D.4a T42, T34, T43).
    if let (Some(what), Some(_)) = (replaces, &renewed.token) {
        eprintln!("note: the new token of `{name}` replaces {what}.");
    }
    println!("{}", renewed_line(&renewed));
    Ok(())
}

/// The note a key-only renewal prints when `HCLOUD_TOKEN` holds a token other than the stored
/// one: it was not used, and how to rotate as well.
pub(crate) fn unused_env_token_note(name: &str) -> String {
    format!(
        "note: `HCLOUD_TOKEN` holds a token other than the one stored for `{name}` and was not \
         used: `--ssh-key` without `--token` changes only the key. Pass `--token <X>` to rotate \
         the token as well."
    )
}

/// The line `target add --renew` ends with: what changed, read off the outcome. A saved token
/// says how it was checked ([`renew_verified_suffix`]); a key-only renewal says the credentials
/// were kept.
pub(crate) fn renewed_line(r: &core_target::TargetRenewed) -> String {
    use apprafter_core::provider::Verification;
    let name = &r.name;
    match (&r.token, r.ssh_key_changed) {
        (Some(v), key) => format!(
            "target `{name}` credentials rotated{}{}",
            if key { " and SSH key updated" } else { "" },
            renew_verified_suffix(matches!(v, Verification::Skipped { .. }))
        ),
        (None, true) => format!("target `{name}` SSH key updated (credentials unchanged)"),
        // The core refuses a renewal that changes nothing; said plainly all the same.
        (None, false) => format!("target `{name}` unchanged"),
    }
}

/// Where `--renew` takes its token from (D.3d review #0/#3/#8). An environment variable never
/// changes what an explicit command means: `HCLOUD_TOKEN` is the standard variable of the
/// hcloud CLI and may hold another project's token, and `APPRAFTER_SSH_PUBLIC_KEY_PATH` may be
/// set for every command.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RenewToken {
    /// `--token` typed: that token, and no wizard.
    Typed,
    /// `--ssh-key` typed and no `--token`: the key alone. `HCLOUD_TOKEN` is not used and no
    /// wizard asks; the credentials stay as they are.
    KeyOnly,
    /// Neither typed: as before WI-452 — on a terminal the renew wizard asks (it ignores
    /// `HCLOUD_TOKEN`, which may hold the old token), elsewhere `HCLOUD_TOKEN` or today's
    /// refusal. A key from `APPRAFTER_SSH_PUBLIC_KEY_PATH` is applied alongside, and never
    /// makes the renewal key-only by itself.
    AskOrEnv,
}

pub(crate) fn renew_token(typed: crate::dispatch::Typed) -> RenewToken {
    match (typed.token, typed.ssh_key) {
        (true, _) => RenewToken::Typed,
        (false, true) => RenewToken::KeyOnly,
        (false, false) => RenewToken::AskOrEnv,
    }
}

/// Whether the renew wizard asks for a token on a terminal: only when neither `--token` nor
/// `--ssh-key` was typed. A typed token is the token; a typed key alone is a key-only renewal;
/// a key from `APPRAFTER_SSH_PUBLIC_KEY_PATH` still asks.
pub(crate) fn renew_wizard_asks(typed: crate::dispatch::Typed) -> bool {
    renew_token(typed) == RenewToken::AskOrEnv
}

// ---------------------------------------------------------------
// Pure validators
// ---------------------------------------------------------------

/// `--renew` rotates credentials and nothing else. Refusing the config flags
/// up front beats silently dropping a value the operator clearly meant to
/// change (R5: `--server-type` was dropped that way).
pub(crate) fn reject_config_flags_on_renew(
    provider: Option<&str>,
    region: Option<&str>,
    tier: Option<&str>,
    cluster_name: Option<&str>,
    server_type: Option<&str>,
) -> Result<()> {
    if provider.is_some()
        || region.is_some()
        || tier.is_some()
        || cluster_name.is_some()
        || server_type.is_some()
    {
        return Err(CliError::UsageRefused {
            message: "`--renew` only updates credentials — `--provider`, `--region`, `--tier`, \
                      `--cluster-name`, `--server-type` are not allowed alongside it. Drop \
                      `--renew` if you want to change config too."
                .to_string(),
            help: "`--renew` rotates the token (and `--ssh-key`). To change other fields, run \
                   `apprafter target add <name> --force --provider hetzner-cloud --token <X>` \
                   with the flags to change (the fields you do not pass are kept), or \
                   `apprafter target machine --target <name>` for the server type."
                .to_string(),
        });
    }
    Ok(())
}

/// The store lock, or none when there is no store yet: a command that
/// will fail on a missing store must not create one by locking it.
pub(crate) fn store_lock_if_present(
    paths: &TargetStorePaths,
) -> Result<Option<cli_core::StoreLock>> {
    if paths.root().exists() {
        store_lock(paths).map(Some)
    } else {
        Ok(None)
    }
}

/// The store lock for a CLI edit of the store. While another AppRafter
/// process holds it the command waits, and says so once on stderr — a
/// silent wait reads as a hang. Where the store cannot be locked at all
/// (read-only, a filesystem without locks) it warns and the edit goes
/// ahead unlocked.
pub(crate) fn store_lock(paths: &TargetStorePaths) -> Result<cli_core::StoreLock> {
    cli_core::StoreLock::exclusive_or_wait(paths, report_store_lock_event)
}

/// Print what taking the store lock reported, one stderr line per event.
pub(crate) fn report_store_lock_event(event: cli_core::StoreLockEvent<'_>) {
    eprintln!("{}", store_lock_event_line(&event));
}

/// The stderr line for a store-lock event: the core's event as the CLI's reporter prints it,
/// so the commands still on the old code (`apply`, `target firewall`) and the core-backed ones
/// word a wait and a lock-less store the same way.
pub(crate) fn store_lock_event_line(event: &cli_core::StoreLockEvent<'_>) -> String {
    crate::render::reporter::CliReporter::line(&apprafter_core::target::store_lock_event(event))
        .unwrap_or_default()
}

/// Every backticked `apprafter …` command in `text` parses with the CLI's clap tree, once each
/// `<placeholder>` gets a sample value and a `…` is dropped; returns how many it checked. A help
/// text may only send the reader to a command that exists.
#[cfg(test)]
pub(crate) fn assert_commands_parse(text: &str) -> usize {
    use clap::Parser as _;
    let mut checked = 0;
    for span in text.split('`').skip(1).step_by(2) {
        if !span.starts_with("apprafter ") {
            continue;
        }
        let mut sample = String::new();
        let mut in_placeholder = false;
        for c in span.chars() {
            match c {
                '<' => in_placeholder = true,
                '>' if in_placeholder => {
                    in_placeholder = false;
                    sample.push('x');
                }
                _ if in_placeholder => {}
                c => sample.push(c),
            }
        }
        let argv: Vec<&str> = sample.split_whitespace().filter(|w| *w != "…").collect();
        if let Err(e) = crate::cli::Cli::try_parse_from(&argv) {
            panic!("`{span}` does not parse: {e}");
        }
        checked += 1;
    }
    checked
}

// ---------------------------------------------------------------
// Unit tests for pure validators
// ---------------------------------------------------------------
//
// `run_add` itself goes through cli_core::target IO and is
// covered end-to-end by tests/target_test.rs (integration suite).

#[cfg(test)]
mod tests {
    use super::*;
    use apprafter_core::target::{ProvisionedState, TokenPresence};
    use std::path::Path;

    // ── the store lock: what a wait and a lock-less store print ──────────

    #[test]
    fn a_wait_for_the_store_lock_names_the_sentinel() {
        let sentinel = Path::new("/s/.lock");
        let line = store_lock_event_line(&cli_core::StoreLockEvent::Waiting { sentinel });
        assert_eq!(
            line,
            "waiting for another AppRafter process to finish writing the target store (/s/.lock)…"
        );
    }

    #[test]
    fn a_store_that_cannot_be_locked_is_a_warning_naming_the_cause() {
        let sentinel = Path::new("/s/.lock");
        let error = std::io::Error::other("Read-only file system");
        let line = store_lock_event_line(&cli_core::StoreLockEvent::Unlocked {
            sentinel,
            error: &error,
        });
        assert_eq!(
            line,
            "warning: cannot take the target store's write lock (/s/.lock): Read-only file system; \
             continuing without it"
        );
    }

    #[test]
    fn the_lock_lines_come_from_the_core_event_and_the_cli_reporter() {
        let sentinel = std::path::Path::new("/s/.lock");
        let waiting = cli_core::StoreLockEvent::Waiting { sentinel };
        assert_eq!(
            store_lock_event_line(&waiting),
            crate::render::reporter::CliReporter::line(&apprafter_core::target::store_lock_event(
                &waiting
            ))
            .unwrap(),
        );
    }

    // ── the name rule (the core's `validate_name`) ───────────────────────

    #[test]
    fn the_name_rule_accepts_kebab_names_and_refuses_the_rest() {
        for n in ["default", "work", "prod-eu", "team-2", "alpha9", "A-B-C"] {
            assert_eq!(
                core_target::validate_name(n),
                Ok(()),
                "`{n}` should be valid"
            );
        }
        let long = "a".repeat(core_target::TARGET_NAME_MAX_LEN + 1);
        for n in [
            "",
            "foo.bar",
            "with space",
            "slash/path",
            "under_score",
            "@home",
            "-leading",
            "trailing-",
            "--",
            long.as_str(),
        ] {
            assert!(
                core_target::validate_name(n).is_err(),
                "`{n}` should be refused"
            );
        }
    }

    // ── renew guards ─────────────────────────────────────────────────────

    /// Each config flag on its own is enough to refuse: `--renew` silently
    /// dropping a `--region` the operator passed is exactly the failure this
    /// guard exists to prevent.
    #[test]
    fn every_config_flag_is_refused_alongside_renew() {
        assert!(reject_config_flags_on_renew(None, None, None, None, None).is_ok());
        for (p, r, t, c, s) in [
            (Some("hetzner-cloud"), None, None, None, None),
            (None, Some("hel1"), None, None, None),
            (None, None, Some("1"), None, None),
            (None, None, None, Some("platform-2"), None),
            // R5: `--server-type` was silently dropped.
            (None, None, None, None, Some("cx32")),
        ] {
            let err = reject_config_flags_on_renew(p, r, t, c, s)
                .expect_err("a config flag alongside --renew must be refused");
            let msg = format!("{err}");
            assert!(msg.contains("only updates credentials"), "{msg}");
            assert!(
                msg.contains("`--server-type`"),
                "the refusal lists every refused flag: {msg}"
            );
        }
    }

    // ── bug 2: deliberate refusals have their own codes and help ─────────

    fn help(r: &miette::Report) -> String {
        r.help().map(|h| h.to_string()).unwrap_or_default()
    }
    fn code(r: &miette::Report) -> String {
        r.code().map(|c| c.to_string()).unwrap_or_default()
    }

    #[test]
    fn every_target_refusal_has_its_code_and_none_says_file_an_issue() {
        let cases: Vec<(miette::Report, &str)> = vec![
            (
                report(CoreError::TargetExists { name: "p".into() }),
                "apprafter::target::exists",
            ),
            (
                report(CoreError::RenewTokenUnchanged { name: "p".into() }),
                "apprafter::target::renew_token_unchanged",
            ),
            (
                report(CoreError::RenewNothingToChange { name: "p".into() }),
                "apprafter::target::renew_nothing_to_change",
            ),
            (
                report(CoreError::InvalidTargetName {
                    name: "a_b".into(),
                    problem: core_target::validate_name("a_b").unwrap_err(),
                }),
                "apprafter::target::invalid_name",
            ),
            (
                report(CoreError::SameTargetName { name: "p".into() }),
                "apprafter::target::same_name",
            ),
            (
                report(CoreError::TargetProvisioned {
                    name: "p".into(),
                    server_id: 1,
                    server_name: "s".into(),
                }),
                "apprafter::target::provisioned",
            ),
            (
                renew_missing(CoreError::TargetNotFound {
                    name: "g".into(),
                    available: vec![],
                }),
                "apprafter::target::not_found",
            ),
            (name_required(), "apprafter::cli::usage_refused"),
            (provider_required(), "apprafter::cli::usage_refused"),
            (
                token_required("hetzner-cloud"),
                "apprafter::cli::usage_refused",
            ),
            (
                miette::Report::new(
                    reject_config_flags_on_renew(Some("x"), None, None, None, None).unwrap_err(),
                ),
                "apprafter::cli::usage_refused",
            ),
            (
                removal_needs_yes("p"),
                "apprafter::cli::confirmation_required",
            ),
        ];
        for (r, want) in cases {
            assert_eq!(code(&r), want);
            let h = help(&r);
            assert!(!h.is_empty() && !h.contains("file an issue"), "{want}: {h}");
            assert_commands_parse(&h);
        }
    }

    /// The CLI-input refusals keep today's messages; only the code and the help are new.
    #[test]
    fn the_usage_refusals_keep_todays_messages() {
        assert_eq!(
            name_required().to_string(),
            "target name required — pass it as a positional argument (`apprafter target add \
             <name>`) or run on a TTY to enter the wizard"
        );
        assert_eq!(
            provider_required().to_string(),
            "`--provider` is required (supported: hetzner-cloud)"
        );
        assert_eq!(
            token_required("hetzner-cloud").to_string(),
            "`--token` is required for provider `hetzner-cloud` (or set `HCLOUD_TOKEN` env var)"
        );
        assert_eq!(
            removal_needs_yes("prod").to_string(),
            "non-interactive invocation: pass `--yes` to confirm removing target `prod` \
             (refusing silent destruction)"
        );
    }

    /// No token and no wizard to ask for one: the help says where a token is created, in the
    /// one shared wording (WI-454).
    #[test]
    fn a_missing_token_points_at_the_token_page() {
        let h = help(&token_required("hetzner-cloud"));
        assert!(
            h.contains(&format!(
                "create a token in {}",
                cli_core::target::HETZNER_API_TOKENS_PAGE
            )),
            "{h}"
        );
    }

    #[test]
    fn renew_on_a_missing_target_says_drop_renew() {
        let r = renew_missing(CoreError::TargetNotFound {
            name: "g".into(),
            available: vec![],
        });
        assert!(help(&r).contains("drop `--renew`"), "{}", help(&r));
        assert_eq!(r.to_string(), "target `g` not found (available: )");
        // Anything else renders as `report` does.
        let other = renew_missing(CoreError::RenewTokenUnchanged { name: "g".into() });
        assert_eq!(
            help(&other),
            help(&report(CoreError::RenewTokenUnchanged { name: "g".into() }))
        );
    }

    /// `target rename` has no `--force` or `--renew`: its taken-name refusal says what rename
    /// can do instead of `target add`'s way forward.
    #[test]
    fn a_rename_onto_a_taken_name_offers_what_rename_can_do() {
        let r = rename_refused(CoreError::TargetExists {
            name: "staging".into(),
        });
        assert_eq!(code(&r), "apprafter::target::exists");
        let h = help(&r);
        assert!(!h.contains("--force") && !h.contains("--renew"), "{h}");
        assert!(h.contains("`apprafter target remove staging`"), "{h}");
        assert_eq!(assert_commands_parse(&h), 1, "{h}");
        // Anything else renders as `report` does.
        let other = rename_refused(CoreError::SameTargetName { name: "p".into() });
        assert_eq!(
            help(&other),
            help(&report(CoreError::SameTargetName { name: "p".into() }))
        );
    }

    #[test]
    fn the_provisioned_refusal_hands_over_the_rebuild_recipe() {
        let h = help(&report(CoreError::TargetProvisioned {
            name: "p".into(),
            server_id: 1,
            server_name: "s".into(),
        }));
        // D.3a (WI-449 finding 3) fixed the recipe: `restore <repo> --reprovision`, after `destroy`.
        assert!(
            h.contains("apprafter backup create") && h.contains("restore <repo> --reprovision"),
            "{h}"
        );
    }

    // ── bug 1: the saved line tells the pointer outcomes apart ───────────

    fn added(
        cli_default: Option<ActivePointerChange>,
        is_cli_default: bool,
        replaced: bool,
    ) -> core_target::TargetAdded {
        core_target::TargetAdded {
            name: "prod".into(),
            replaced,
            is_cli_default,
            cli_default,
            token: apprafter_core::provider::Verification::Skipped {
                reason: apprafter_core::provider::SkipReason::NoPing,
            },
            sku: None,
        }
    }

    #[test]
    fn the_saved_line_tells_the_four_pointer_outcomes_apart() {
        let s = "";
        let became = Some(ActivePointerChange {
            from: None,
            to: Some("prod".into()),
        });
        assert_eq!(
            add_saved_line(&added(became, true, false), s),
            "target `prod` saved and set as active (first target on fresh store)"
        );
        assert_eq!(
            add_saved_line(&added(None, true, true), s),
            "target `prod` overwritten (it stays the active target)"
        );
        assert_eq!(
            add_saved_line(&added(None, true, false), s),
            "target `prod` saved (it is the active target)"
        );
        let other = add_saved_line(&added(None, false, true), s);
        assert!(
            other.contains("use `apprafter target use prod` to switch"),
            "{other}"
        );
        assert!(!add_saved_line(&added(None, true, true), s).contains("target use"));
        assert!(add_saved_line(&added(None, true, true), " (x)").ends_with("target) (x)"));
    }

    // ── --force: what it keeps ───────────────────────────────────────────

    /// The texts that describe `--force` name only commands that exist.
    #[test]
    fn the_force_texts_name_commands_that_exist() {
        let yaml = CliError::Yaml(serde_saphyr::from_str::<u8>("[").unwrap_err().to_string());
        let help = miette::Diagnostic::help(&yaml).unwrap().to_string();
        // `target remove <name>` (WI-458), then `target add <name> …`, then `import --target
        // <name>`, which rebuilds the state the removal deletes (WI-458 review #0/#2).
        assert_eq!(assert_commands_parse(&help), 3, "{help}");
        let cli = <crate::cli::Cli as clap::CommandFactory>::command();
        let force_doc = cli
            .find_subcommand("target")
            .and_then(|t| t.find_subcommand("add"))
            .and_then(|a| a.get_arguments().find(|x| x.get_id() == "force"))
            .and_then(|f| f.get_long_help().or(f.get_help()))
            .map(|h| h.to_string())
            .expect("`target add --force` is documented");
        assert!(force_doc.contains("keeps its stored value"), "{force_doc}");
        assert_eq!(assert_commands_parse(&force_doc), 2, "{force_doc}");
    }

    /// Bug 8: no field of a forced overwrite changes without the CLI saying so — the plan's
    /// `Update Target` lines print beside its `Keep` lines, in plan order; nothing else does.
    #[test]
    fn force_lines_are_the_plans_kept_and_updated_target_fields_in_order() {
        use apprafter_core::{ChangeAction, PlannedChange};
        let c = |kind: &str, action, detail: &str| PlannedChange {
            kind: kind.into(),
            object: "prod".into(),
            action,
            detail: Some(detail.into()),
        };
        let changes = [
            c("Target", ChangeAction::Update, "region: nbg1 → hel1"),
            c("Target", ChangeAction::Keep, "tier: solo"),
            c(
                "Target",
                ChangeAction::Keep,
                "firewall: Cloudflare origin on",
            ),
            c("Credentials", ChangeAction::Replace, "API token"),
            c("CliDefault", ChangeAction::Keep, "not a target field"),
        ];
        assert_eq!(
            force_lines(&changes),
            [
                "  updated region: nbg1 → hel1",
                "  kept tier: solo",
                "  kept firewall: Cloudflare origin on"
            ]
        );
    }

    // ── verification suffixes ────────────────────────────────────────────

    /// A `--no-ping` save must say the token was NOT verified. Rendering it
    /// like a checked one lets a typo'd credential sit in the store until the
    /// first `apply` fails.
    #[test]
    fn the_unverified_suffixes_say_so_on_both_add_and_renew() {
        assert!(add_verified_suffix(true).contains("NOT verified"));
        assert!(!add_verified_suffix(false).contains("NOT"));
        assert!(add_verified_suffix(false).contains("verified against Hetzner Cloud"));

        assert!(renew_verified_suffix(true).contains("NOT verified"));
        assert!(!renew_verified_suffix(false).contains("NOT"));
    }

    /// WI-452: the renew line says what changed — the token (and how it was checked), the SSH
    /// key, or both — and, when no token was saved, that the credentials were kept.
    #[test]
    fn the_renew_line_says_what_changed_and_what_was_kept() {
        use apprafter_core::provider::{SkipReason, Verification};
        let r = |token, ssh_key_changed| core_target::TargetRenewed {
            name: "prod".into(),
            token,
            ssh_key_changed,
        };
        let verified = || Some(Verification::Verified { elapsed_ms: 9 });
        let skipped = || {
            Some(Verification::Skipped {
                reason: SkipReason::NoPing,
            })
        };
        assert_eq!(
            renewed_line(&r(verified(), false)),
            "target `prod` credentials rotated (token verified against Hetzner Cloud)"
        );
        assert_eq!(
            renewed_line(&r(skipped(), false)),
            "target `prod` credentials rotated (token NOT verified — `--no-ping` was passed)"
        );
        assert_eq!(
            renewed_line(&r(verified(), true)),
            "target `prod` credentials rotated and SSH key updated (token verified against \
             Hetzner Cloud)"
        );
        assert_eq!(
            renewed_line(&r(None, true)),
            "target `prod` SSH key updated (credentials unchanged)"
        );
    }

    /// D.3d review #0/#3/#8: what a renewal's token is follows what was typed. A typed
    /// `--token` is the token (no wizard); a typed `--ssh-key` alone is the key alone (no
    /// wizard, `HCLOUD_TOKEN` unused); neither typed is today's flow — the wizard on a terminal
    /// (it ignores `HCLOUD_TOKEN`), else the env token — whatever key the env names.
    #[test]
    fn a_renewals_token_follows_what_was_typed_never_the_environment() {
        use crate::dispatch::Typed;
        let typed = |token, ssh_key| renew_token(Typed { token, ssh_key });
        assert_eq!(typed(true, false), RenewToken::Typed);
        assert_eq!(typed(true, true), RenewToken::Typed);
        assert_eq!(typed(false, true), RenewToken::KeyOnly);
        assert_eq!(typed(false, false), RenewToken::AskOrEnv);
        // On a terminal the wizard asks only then: never over a typed token or a typed key.
        let asks = |token, ssh_key| renew_wizard_asks(Typed { token, ssh_key });
        assert!(asks(false, false));
        assert!(!asks(true, false) && !asks(true, true) && !asks(false, true));
    }

    /// The flags `Typed::of` reads off the matches: typed on the command line, or not.
    #[test]
    fn typed_reads_the_command_line_sources_of_target_add() {
        use clap::CommandFactory;
        let typed = |args: &[&str]| {
            let matches = crate::cli::Cli::command()
                .try_get_matches_from(std::iter::once("apprafter").chain(args.iter().copied()))
                .unwrap();
            crate::dispatch::Typed::of(&matches)
        };
        let both = typed(&[
            "target",
            "add",
            "prod",
            "--renew",
            "--token",
            "t",
            "--ssh-key",
            "/k.pub",
        ]);
        assert_eq!((both.token, both.ssh_key), (true, true));
        let key = typed(&["target", "add", "prod", "--renew", "--ssh-key", "/k.pub"]);
        assert!(key.ssh_key && !key.token);
        assert_eq!(
            typed(&["target", "list"]),
            crate::dispatch::Typed::default()
        );
    }

    #[test]
    fn the_unused_env_token_note_names_the_target_and_the_way_to_rotate() {
        let note = unused_env_token_note("prod");
        assert!(note.starts_with("note: `HCLOUD_TOKEN`"), "{note}");
        assert!(
            note.contains("`prod`") && note.contains("--token <X>"),
            "{note}"
        );
        assert!(!note.contains('\n'), "one line: {note}");
    }

    /// Bug 7: a server type checked against the API says so, and in which region — flagging
    /// the default one, which the target does not store.
    #[test]
    fn the_sku_line_names_the_region_and_flags_the_default() {
        let v = |d| SkuCheck::Validated {
            sku: "cx32".into(),
            region: "nbg1".into(),
            region_was_default: d,
        };
        assert_eq!(
            sku_line(&v(false)),
            "server type `cx32` validated against Hetzner Cloud for region `nbg1`"
        );
        assert_eq!(
            sku_line(&v(true)),
            "server type `cx32` validated against Hetzner Cloud for region `nbg1` (the default \
             region; `--region` was not passed)"
        );
        assert_eq!(
            sku_line(&SkuCheck::NotValidated { sku: "cx32".into() }),
            sku_not_validated_line("cx32")
        );
        assert!(!sku_line(&v(true)).contains("NOT"));
    }

    /// Same contract for the unvalidated SKU notice.
    #[test]
    fn the_unvalidated_sku_notice_names_the_sku_and_the_flag() {
        let line = sku_not_validated_line("cx42");
        assert!(line.contains("cx42"), "{line}");
        assert!(line.contains("NOT validated"), "{line}");
        assert!(line.contains("--no-ping"), "{line}");
    }

    // ── list / show over the core's reports ──────────────────────────────

    fn report_with(name: &str, active: bool) -> TargetReport {
        TargetReport {
            name: name.into(),
            is_cli_default: active,
            provider: "hetzner-cloud".into(),
            region: Some("nbg1".into()),
            server_type: None,
            default_tier: Some("solo".into()),
            tier_level: Some(1),
            cluster_name: None,
            ssh_key: None,
            token: TokenPresence {
                set: true,
                chars: Some(64),
            },
            config_file: "/s/targets/p/config.yaml".into(),
            credentials_file: "/s/targets/p/credentials.yaml".into(),
            provisioned: ProvisionedState::NotProvisioned,
        }
    }

    /// Today's `target show` layout, line by line. The report carries the token's length, never
    /// its bytes, so the summary cannot echo it.
    #[test]
    fn show_lines_match_todays_layout() {
        let lines = show_lines(&report_with("prod", true), &TokenPlace::Files);
        assert_eq!(lines[0], "Target: prod (active)");
        assert_eq!(lines[1], "  Provider:    hetzner-cloud");
        assert_eq!(lines[2], "  Region:      nbg1");
        assert_eq!(lines[3], "  Server type: not set");
        assert_eq!(lines[4], "  Default tier: solo");
        assert_eq!(lines[5], "  Cluster name: not set");
        assert_eq!(lines[6], "  SSH key:     not set");
        assert_eq!(
            lines[7],
            "  Hetzner token: set (64 chars; read credentials.yaml for the raw value)"
        );
        assert_eq!(lines[8], "");
        assert_eq!(lines[9], "Config:      /s/targets/p/config.yaml");
        assert_eq!(
            lines.last().unwrap(),
            "Credentials: /s/targets/p/credentials.yaml (mode 0600)"
        );
        assert_eq!(lines.len(), 11);

        let inactive = TargetReport {
            ssh_key: Some(apprafter_core::ssh::SshKeyInfo {
                path: "/h/.ssh/k.pub".into(),
                display: "~/.ssh/k.pub".into(),
                exists: true,
                algo: Some("ssh-ed25519".into()),
                problem: None,
            }),
            token: TokenPresence {
                set: false,
                chars: None,
            },
            ..report_with("other", false)
        };
        let lines = show_lines(&inactive, &TokenPlace::Files);
        assert_eq!(lines[0], "Target: other");
        assert_eq!(lines[6], "  SSH key:     /h/.ssh/k.pub");
        assert_eq!(lines[7], "  Hetzner token: not set");
    }

    /// R6: `show` names the server the target's state records, and says when that state
    /// cannot be read; nothing when there is none.
    #[test]
    fn show_names_a_recorded_server_and_an_unreadable_state() {
        use apprafter_core::target::ProvisionedServer;
        let mut r = report_with("prod", true);
        r.provisioned = ProvisionedState::Provisioned {
            server: ProvisionedServer {
                server_id: 42,
                server_name: "platform-1".into(),
                server_type: Some("cx22".into()),
            },
        };
        let lines = show_lines(&r, &TokenPlace::Files);
        assert_eq!(lines[8], "  Server:      platform-1 (id 42, type cx22)");
        assert_eq!(lines.len(), 12);
        r.provisioned = ProvisionedState::Provisioned {
            server: ProvisionedServer {
                server_id: 42,
                server_name: "platform-1".into(),
                server_type: None,
            },
        };
        assert!(show_lines(&r, &TokenPlace::Files)
            .contains(&"  Server:      platform-1 (id 42)".to_string()));
        r.provisioned = ProvisionedState::Unreadable {
            error: apprafter_core::UiError::from(&CoreError::Cli(CliError::InvalidState {
                path: "/s/state.json".into(),
                message: "expected value".into(),
            })),
        };
        assert!(show_lines(&r, &TokenPlace::Files).contains(
            &"  Server:      unknown — the state file cannot be read: state file at \
              /s/state.json: expected value"
                .to_string()
        ));
        r.provisioned = ProvisionedState::NotProvisioned;
        assert!(!show_lines(&r, &TokenPlace::Files)
            .iter()
            .any(|l| l.starts_with("  Server:")));
    }

    /// R6: `remove` of a target whose state records a server warns that the server keeps
    /// running, and hands over the teardown with `destroy`'s real scope.
    #[test]
    fn the_remove_warning_names_the_server_and_the_destroy_scope() {
        let w = orphaned_server_warning(
            "prod",
            &apprafter_core::target::ProvisionedServer {
                server_id: 42,
                server_name: "platform-1".into(),
                server_type: None,
            },
            true,
        );
        assert_eq!(
            w,
            "warning: target `prod` records server `platform-1` (id 42); removing the target \
             does not delete it, and it keeps running (and billing) at the provider. To delete \
             it first, run `apprafter destroy --target prod`, which deletes every \
             `apprafter=true` resource in the token's Hetzner project, not only this cluster; \
             or delete server 42 in the Hetzner Console."
        );
        assert_eq!(assert_commands_parse(&w), 1, "{w}");
        let u = unreadable_state_warning("prod", "state file at /s: expected value");
        assert!(u.starts_with("warning: "), "{u}");
        assert!(
            u.contains("cannot be read") && u.contains("expected value"),
            "{u}"
        );
    }

    /// WI-458: removing a target whose files cannot be read says which cannot, and that its
    /// files go as they are; a server its state records keeps running, nothing here can check
    /// it, and `destroy --target` cannot read its token until the files are fixed — the
    /// commands it names exist.
    #[test]
    fn the_unreadable_remove_warnings_say_what_cannot_be_read_or_checked() {
        let w = unreadable_target_warning(
            "prod",
            &[
                "config.yaml cannot be read: expected a mapping",
                "credentials.yaml cannot be read: not a valid target credentials map (line 1, column 1)",
            ],
        );
        assert_eq!(
            w,
            "warning: target `prod` cannot be read (config.yaml cannot be read: expected a \
             mapping; credentials.yaml cannot be read: not a valid target credentials map (line \
             1, column 1)); removing it deletes its files without reading them."
        );
        let s = orphaned_server_warning(
            "prod",
            &apprafter_core::target::ProvisionedServer {
                server_id: 42,
                server_name: "platform-1".into(),
                server_type: None,
            },
            false,
        );
        assert_eq!(
            s,
            "warning: target `prod` records server `platform-1` (id 42); removing the target \
             does not delete it, and it keeps running (and billing) at the provider. The \
             target's files cannot be read, so nothing here can check the server, and \
             `apprafter destroy --target prod` cannot read its token. To delete it first, fix \
             or restore those files and run that command, which deletes every `apprafter=true` \
             resource in the token's Hetzner project, not only this cluster; or delete server 42 \
             in the Hetzner Console."
        );
        assert_eq!(assert_commands_parse(&s), 1, "{s}");
    }

    /// The files the plan cannot read are its `Target` and `Credentials` details; a readable
    /// target's plan has none (its other lines' details are not about its files).
    #[test]
    fn the_unreadable_files_are_the_plans_target_and_credentials_details() {
        use apprafter_core::{ChangeAction, PlannedChange};
        let line = |kind: &str, detail: Option<&str>| PlannedChange {
            kind: kind.into(),
            object: "prod".into(),
            action: ChangeAction::Delete,
            detail: detail.map(str::to_string),
        };
        let readable = [
            line("Target", None),
            line("Credentials", None),
            line("LocalState", Some("cached state")),
            line("CliDefault", Some("prod → staging")),
        ];
        assert!(unreadable_files(&readable).is_empty());
        let unreadable = [
            line("Target", Some("config.yaml is missing")),
            line("Credentials", Some("credentials.yaml cannot be read: x")),
            line("LocalState", Some("cached state")),
        ];
        assert_eq!(
            unreadable_files(&unreadable),
            [
                "config.yaml is missing",
                "credentials.yaml cannot be read: x"
            ]
        );
    }

    /// The help for a target file that cannot be read, and for a YAML error, sends the reader to
    /// commands that exist: `target remove` (WI-458), then `target add`, then `import --target`,
    /// which rebuilds the state the removal deletes (WI-458 review #0/#2).
    #[test]
    fn the_unreadable_target_helps_name_commands_that_exist() {
        let config = CliError::InvalidTargetConfig {
            path: "/s/targets/prod/config.yaml".into(),
            message: "m".into(),
            target: Some("prod".into()),
        };
        let yaml = CliError::Yaml(serde_saphyr::from_str::<u8>("[").unwrap_err().to_string());
        for (e, commands) in [(config, 3), (yaml, 3)] {
            let h = miette::Diagnostic::help(&e).unwrap().to_string();
            assert!(h.contains("target remove"), "{h}");
            assert_eq!(assert_commands_parse(&h), commands, "{h}");
        }
    }

    /// R6 after the removal: the server the core found under the lock is warned about unless
    /// the warning before the prompt already named it — a server recorded in between, or a
    /// different one, is not left unmentioned; no server, no warning.
    #[test]
    fn the_late_remove_warning_names_only_a_server_not_warned_about_yet() {
        let done = |id: Option<u64>| TargetRemoved {
            name: "prod".into(),
            state_removed: true,
            orphaned_server: id.map(|server_id| apprafter_core::target::ProvisionedServer {
                server_id,
                server_name: "platform-1".into(),
                server_type: None,
            }),
            cli_default: None,
            skipped_unreadable: Vec::new(),
        };
        let late = |warned, id| late_orphaned_server_warning("prod", warned, &done(id), true);
        assert_eq!(
            late(None, Some(42)),
            Some(orphaned_server_warning(
                "prod",
                done(Some(42)).orphaned_server.as_ref().unwrap(),
                true
            ))
        );
        // WI-458: the late warning says what the early one would of a target it cannot read.
        assert_eq!(
            late_orphaned_server_warning("prod", None, &done(Some(42)), false),
            Some(orphaned_server_warning(
                "prod",
                done(Some(42)).orphaned_server.as_ref().unwrap(),
                false
            ))
        );
        assert_eq!(late(Some(42), Some(42)), None, "already warned");
        assert!(late(Some(42), Some(43)).is_some_and(|w| w.contains("(id 43)")));
        assert_eq!(late(None, None), None);
        assert_eq!(late(Some(42), None), None);
    }

    #[test]
    fn the_list_footer_uses_the_pointer_even_when_it_dangles() {
        assert_eq!(
            list_pointer_name(&CliDefaultPointer::Missing {
                name: "gone".into()
            }),
            "gone"
        );
        assert_eq!(
            list_pointer_name(&CliDefaultPointer::Set {
                name: "prod".into()
            }),
            "prod"
        );
        assert_eq!(list_pointer_name(&CliDefaultPointer::Unset), "");
    }

    // ── merge_wizard_output ──────────────────────────────────────────────

    fn wizard_output() -> crate::commands::target_wizard::WizardOutput {
        crate::commands::target_wizard::WizardOutput {
            name: "from-wizard".to_string(),
            provider: "hetzner-cloud".to_string(),
            token: "wizard-token".to_string(),
            ssh_key: Some(PathBuf::from("/wizard/id.pub")),
            region: Some("wizard-region".to_string()),
            tier: Some("2".to_string()),
            server_type: Some("wizard-sku".to_string()),
            token_already_verified: true,
        }
    }

    fn empty_args() -> AddArgs {
        AddArgs {
            name: None,
            provider: None,
            token: None,
            ssh_key: None,
            region: None,
            tier: None,
            cluster_name: None,
            force: false,
            renew: false,
            no_interactive: false,
            no_ping: false,
            server_type: None,
            typed: crate::dispatch::Typed::default(),
        }
    }

    /// Every OPTIONAL field is flag-wins. A `--region` / `--tier` /
    /// `--ssh-key` / `--server-type` the operator passed explicitly must
    /// survive a wizard run that defaulted it — otherwise the flag silently
    /// does nothing.
    #[test]
    fn explicit_flags_survive_the_wizard_merge() {
        let mut args = AddArgs {
            ssh_key: Some(PathBuf::from("/flag/id.pub")),
            region: Some("flag-region".to_string()),
            tier: Some("1".to_string()),
            server_type: Some("flag-sku".to_string()),
            ..empty_args()
        };
        merge_wizard_output(&mut args, wizard_output());
        assert_eq!(args.ssh_key, Some(PathBuf::from("/flag/id.pub")));
        assert_eq!(args.region.as_deref(), Some("flag-region"));
        assert_eq!(args.tier.as_deref(), Some("1"));
        assert_eq!(args.server_type.as_deref(), Some("flag-sku"));
    }

    /// Unset optional fields DO take the wizard's answers — otherwise every
    /// prompt the operator just answered would be thrown away.
    #[test]
    fn unset_fields_take_the_wizards_answers() {
        let mut args = empty_args();
        merge_wizard_output(&mut args, wizard_output());
        assert_eq!(args.ssh_key, Some(PathBuf::from("/wizard/id.pub")));
        assert_eq!(args.region.as_deref(), Some("wizard-region"));
        assert_eq!(args.tier.as_deref(), Some("2"));
        assert_eq!(args.server_type.as_deref(), Some("wizard-sku"));
    }

    /// Name / provider / token always come from the wizard: it prefills them
    /// from the flags and re-emits whatever the operator actually confirmed,
    /// so keeping a stale flag value here would ignore a correction.
    #[test]
    fn the_wizard_owns_name_provider_and_token() {
        let mut args = AddArgs {
            name: Some("typo".to_string()),
            provider: Some("stale".to_string()),
            token: Some("stale-token".to_string()),
            ..empty_args()
        };
        merge_wizard_output(&mut args, wizard_output());
        assert_eq!(args.name.as_deref(), Some("from-wizard"));
        assert_eq!(args.provider.as_deref(), Some("hetzner-cloud"));
        assert_eq!(args.token.as_deref(), Some("wizard-token"));
    }

    // ── prompt error mapping ─────────────────────────────────────────────

    /// Ctrl-C / Esc is a deliberate abort in both prompts and must read as
    /// one — the typed `apprafter::op::cancelled`, as Ctrl-C at the lock
    /// prompt reads (d4a-h F8), never the catch-all that asks to file an
    /// issue; a genuine terminal fault keeps its detail.
    #[test]
    fn cancelling_a_prompt_reads_as_an_abort_in_both_flows() {
        for cancel in [
            inquire::InquireError::OperationCanceled,
            inquire::InquireError::OperationInterrupted,
        ] {
            let wizard = map_wizard_prompt_error(cancel);
            assert_eq!(
                miette::Diagnostic::code(&wizard).map(|c| c.to_string()),
                Some("apprafter::op::cancelled".to_string()),
                "{wizard:?}"
            );
            assert!(matches!(wizard, CliError::Cancelled), "{wizard:?}");
        }
        for cancel in [
            inquire::InquireError::OperationCanceled,
            inquire::InquireError::OperationInterrupted,
        ] {
            let remove = map_remove_prompt_error(cancel);
            assert_eq!(
                miette::Diagnostic::code(&remove).map(|c| c.to_string()),
                Some("apprafter::op::cancelled".to_string()),
                "{remove:?}"
            );
            assert!(matches!(remove, CliError::Cancelled), "{remove:?}");
        }
    }

    #[test]
    fn a_genuine_prompt_fault_keeps_its_cause_in_both_flows() {
        let wizard = format!(
            "{}",
            map_wizard_prompt_error(inquire::InquireError::InvalidConfiguration(
                "no tty".to_string()
            ))
        );
        assert!(wizard.contains("wizard prompt failed"), "{wizard}");
        assert!(wizard.contains("no tty"), "{wizard}");

        let remove = format!(
            "{}",
            map_remove_prompt_error(inquire::InquireError::InvalidConfiguration(
                "no tty".to_string()
            ))
        );
        assert!(remove.contains("confirmation prompt failed"), "{remove}");
        assert!(remove.contains("no tty"), "{remove}");
    }

    // ── destructive-command copy ─────────────────────────────────────────

    /// The removal prompt must enumerate WHAT is destroyed — an operator who
    /// reads "remove target" alone does not expect the cached kubeconfig and
    /// credentials to go with it.
    #[test]
    fn the_removal_prompt_spells_out_what_is_destroyed() {
        let p = remove_prompt("prod-eu");
        assert!(p.contains("prod-eu"), "{p}");
        assert!(p.contains("credentials"), "{p}");
        assert!(p.contains("state"), "{p}");
    }

    #[test]
    fn declining_a_removal_says_the_target_survived() {
        let line = remove_aborted_line("prod-eu");
        assert!(line.contains("prod-eu"), "{line}");
        assert!(line.contains("left intact"), "{line}");
    }

    // ── show / rename decisions ──────────────────────────────────────────

    /// `target show` falls back to the active target, and an explicit name
    /// always wins over it — otherwise `target show other` would silently
    /// print the active target's credentials summary instead.
    #[test]
    fn show_prefers_an_explicit_name_over_the_active_target() {
        assert_eq!(resolve_show_target(Some("other"), "work").unwrap(), "other");
        assert_eq!(resolve_show_target(None, "work").unwrap(), "work");
        // An explicit name works even on a store with no active pointer.
        assert_eq!(resolve_show_target(Some("other"), "").unwrap(), "other");
    }

    /// On a fresh store there is nothing to show: the typed no-active-target
    /// error, whose message and help name the ways out — an operator cannot
    /// guess "add one first" from a bare "not found".
    #[test]
    fn show_without_a_name_or_an_active_target_is_the_no_active_target_error() {
        let err = resolve_show_target(None, "").expect_err("nothing to show");
        assert!(matches!(err, CliError::NoActiveTarget), "{err:?}");
        let msg = format!("{err}");
        assert!(msg.contains("apprafter target add"), "{msg}");
        let help = miette::Diagnostic::help(&err)
            .map(|h| h.to_string())
            .unwrap_or_default();
        assert!(help.contains("apprafter target list"), "{help}");
    }

    /// Bug 3: the not-found help, as every target arm renders it, sends the reader only to
    /// commands that exist.
    #[test]
    fn the_not_found_help_names_commands_that_exist() {
        let r = report(CoreError::TargetNotFound {
            name: "ghost".into(),
            available: vec!["dev".into()],
        });
        let help = r.help().map(|h| h.to_string()).unwrap_or_default();
        assert_eq!(assert_commands_parse(&help), 3, "{help}");
    }

    /// Bug 5: the unknown-provider refusal has its own code, names the provider and the one
    /// supported list, and dates nothing.
    #[test]
    fn the_unknown_provider_refusal_has_its_code_and_no_version() {
        assert!(check_provider("hetzner-cloud").is_ok());
        let r = report(check_provider("aws").expect_err("aws is not supported"));
        assert_eq!(
            r.code().map(|c| c.to_string()).as_deref(),
            Some("apprafter::target::unknown_provider")
        );
        let text = format!("{r}");
        assert!(
            text.contains("aws") && text.contains("hetzner-cloud"),
            "{text}"
        );
        let help = r.help().map(|h| h.to_string()).unwrap_or_default();
        for s in [&text, &help] {
            assert!(!has_version_number(s), "{s}");
        }
        assert!(has_version_number("not supported in v0.1.73 (x)"));
    }

    /// A `v<d>.<d>.<d>` anywhere in `s`.
    fn has_version_number(s: &str) -> bool {
        s.split(|c: char| !(c.is_ascii_alphanumeric() || c == '.'))
            .any(|w| {
                w.strip_prefix('v').is_some_and(|r| {
                    let p: Vec<_> = r.split('.').collect();
                    p.len() == 3
                        && p.iter()
                            .all(|x| !x.is_empty() && x.bytes().all(|b| b.is_ascii_digit()))
                })
            })
    }

    /// Bugs 6 + 10: each server-type refusal's help sends the reader to commands that exist.
    #[test]
    fn every_server_type_help_names_commands_that_exist() {
        use cli_core::{SkuCheckFor, UnavailableKind};
        for context in [
            SkuCheckFor::Provision,
            SkuCheckFor::TargetAdd { name: "p".into() },
            SkuCheckFor::TargetMachine { name: "p".into() },
        ] {
            let e = CliError::ServerTypeUnavailable {
                requested: "cx99".into(),
                location: "nbg1".into(),
                kind: UnavailableKind::Unknown,
                alternatives: String::new(),
                context: context.clone(),
            };
            let h = miette::Diagnostic::help(&e).unwrap().to_string();
            assert!(assert_commands_parse(&h) >= 1, "{context:?}: {h}");
        }
    }

    #[test]
    fn the_command_check_refuses_a_command_that_does_not_exist() {
        assert_eq!(assert_commands_parse("run `apprafter target list`"), 1);
        let bad = std::panic::catch_unwind(|| assert_commands_parse("`apprafter target nope`"));
        assert!(bad.is_err(), "a command clap rejects must fail the check");
    }

    /// `target remove`'s last line, for each way the CLI default can move.
    #[test]
    fn the_removal_line_says_where_the_cli_default_went() {
        let removed = |cli_default| TargetRemoved {
            name: "prod".into(),
            state_removed: false,
            orphaned_server: None,
            cli_default,
            skipped_unreadable: Vec::new(),
        };
        assert_eq!(remove_done_line(&removed(None)), "target `prod` removed");
        assert_eq!(
            remove_done_line(&removed(Some(ActivePointerChange {
                from: Some("prod".into()),
                to: Some("staging".into()),
            }))),
            "target `prod` removed; active switched to `staging` (alphabetically next)"
        );
        assert_eq!(
            remove_done_line(&removed(Some(ActivePointerChange {
                from: Some("prod".into()),
                to: None,
            }))),
            "target `prod` removed; no targets left, active pointer cleared"
        );
        // WI-458: the default passes over targets that cannot be read, and says so.
        let passed_over = |to: Option<&str>| TargetRemoved {
            skipped_unreadable: vec!["alpha".into(), "beta".into()],
            ..removed(Some(ActivePointerChange {
                from: Some("prod".into()),
                to: to.map(str::to_string),
            }))
        };
        assert_eq!(
            remove_done_line(&passed_over(Some("staging"))),
            "target `prod` removed; active switched to `staging` (alphabetically next that can \
             be read; `alpha`, `beta` cannot be read)"
        );
        assert_eq!(
            remove_done_line(&passed_over(None)),
            "target `prod` removed; no target that can be read is left (`alpha`, `beta` cannot \
             be read), active pointer cleared"
        );
    }

    // ── list / use readouts ──────────────────────────────────────────────

    /// With no active target the footer must SAY so and name the command that
    /// sets one; an empty `Active:` field reads like a corrupted store.
    #[test]
    fn the_list_footer_distinguishes_no_active_target_from_one() {
        let none = list_summary_line(3, "");
        assert!(none.contains('3'), "{none}");
        assert!(none.contains("No active target"), "{none}");
        assert!(none.contains("apprafter target use"), "{none}");

        let some = list_summary_line(3, "work");
        assert!(some.contains("work"), "{some}");
        assert!(!some.contains("No active target"), "{some}");
    }

    /// Bug 9: one target is "1 target", in both branches of the footer.
    #[test]
    fn the_list_footer_counts_one_target_in_the_singular() {
        assert_eq!(
            list_summary_line(1, ""),
            "1 target configured. No active target — run `apprafter target use <name>` to pick one."
        );
        assert_eq!(
            list_summary_line(1, "staging"),
            "1 target configured. Active: 'staging'."
        );
        assert!(list_summary_line(2, "a").starts_with("2 targets configured."));
        assert!(list_summary_line(0, "").starts_with("0 targets configured."));
    }

    /// Switching away names the target being left behind — walking off a
    /// production target by accident is exactly what this readout catches.
    #[test]
    fn switching_the_active_target_names_the_one_left_behind() {
        let switched = switched_active_line("prod-eu", "work");
        assert!(switched.contains("prod-eu"), "{switched}");
        assert!(switched.contains("work"), "{switched}");

        let first = switched_active_line("", "work");
        assert!(first.contains("work"), "{first}");
        assert!(!first.contains("switched"), "{first}");
    }

    // ── target ip readout ────────────────────────────────────────────────

    /// The IPv4 line is ALWAYS emitted — as a record when Hetzner reported one
    /// and as an explicit "none reported" otherwise. A silently absent A line
    /// is indistinguishable from a rendering bug.
    #[test]
    fn the_ip_readout_always_accounts_for_ipv4() {
        let both = ip_report_lines(Some("203.0.113.7"), Some("2a01:db8::1")).join("\n");
        assert!(both.contains("A    record → 203.0.113.7"), "{both}");
        assert!(both.contains("AAAA record → 2a01:db8::1"), "{both}");

        let v4_only = ip_report_lines(Some("203.0.113.7"), None).join("\n");
        assert!(v4_only.contains("203.0.113.7"), "{v4_only}");
        assert!(!v4_only.contains("AAAA"), "{v4_only}");

        let neither = ip_report_lines(None, None).join("\n");
        assert!(neither.contains("no IPv4 reported"), "{neither}");
    }

    /// A node with IPv6 only still gets its AAAA record printed alongside the
    /// explicit "no IPv4" note — dropping either would leave the operator
    /// unable to point DNS anywhere.
    #[test]
    fn an_ipv6_only_node_still_reports_its_aaaa_record() {
        let text = ip_report_lines(None, Some("2a01:db8::1")).join("\n");
        assert!(text.contains("no IPv4 reported"), "{text}");
        assert!(text.contains("AAAA record → 2a01:db8::1"), "{text}");
    }

    /// The readout ends by naming the next command — the records are useless
    /// until a zone is registered against them.
    #[test]
    fn the_ip_readout_points_at_the_domain_command() {
        let text = ip_report_lines(Some("203.0.113.7"), None).join("\n");
        assert!(text.contains("apprafter target domain add"), "{text}");
    }

    // ── cert import ──────────────────────────────────────────────────────

    fn at(secs: i64) -> chrono::DateTime<chrono::Utc> {
        chrono::DateTime::from_timestamp(secs, 0).expect("valid timestamp")
    }

    /// An expired or not-yet-valid cert is refused outright: importing it
    /// would wire the Gateway to a listener every browser rejects. The error
    /// carries the offending boundary so the operator can see WHY.
    #[test]
    fn an_out_of_window_certificate_is_refused_with_its_boundary() {
        let expired = check_cert_validity("cf", ExpiryStatus::Expired, at(0), at(1_000))
            .expect_err("an expired cert must not import");
        let msg = format!("{expired}");
        assert!(msg.contains("expired"), "{msg}");
        assert!(msg.contains(&at(1_000).to_rfc3339()), "{msg}");

        let early = check_cert_validity("cf", ExpiryStatus::NotYetValid, at(2_000), at(9_000))
            .expect_err("a not-yet-valid cert must not import");
        let msg = format!("{early}");
        assert!(msg.contains("not yet valid"), "{msg}");
        assert!(msg.contains(&at(2_000).to_rfc3339()), "{msg}");
    }

    /// A near-expiry cert still imports — refusing it would strand an operator
    /// rotating late — but it must warn, naming the cert and the days left.
    #[test]
    fn a_near_expiry_certificate_imports_with_a_warning() {
        let warning = check_cert_validity(
            "cf-cert",
            ExpiryStatus::NearExpiry { days: 5 },
            at(0),
            at(9_000),
        )
        .expect("a near-expiry cert must still import")
        .expect("and must warn");
        assert!(warning.contains("cf-cert"), "{warning}");
        assert!(warning.contains('5'), "{warning}");

        assert_eq!(
            check_cert_validity("cf-cert", ExpiryStatus::Ok, at(0), at(9_000)).unwrap(),
            None,
            "a healthy cert must not warn"
        );
    }

    /// Overwriting a live cert is opt-in, and the refusal names the flag.
    #[test]
    fn the_existing_secret_refusal_names_the_replace_flag() {
        let msg = secret_exists_error("cf-cert", "apprafter-system");
        assert!(msg.contains("cf-cert"), "{msg}");
        assert!(msg.contains("apprafter-system"), "{msg}");
        assert!(msg.contains("--replace"), "{msg}");
    }

    /// The confirmation echoes the SANs and the expiry: a cert whose SANs do
    /// not cover the apex fails at handshake time, and this readout is the
    /// operator's only chance to catch that before registering the zone.
    #[test]
    fn the_import_confirmation_echoes_the_sans_and_the_expiry() {
        let text = cert_import_lines(
            "cf-cert",
            "apprafter-system",
            &["apprafter.dev".to_string(), "*.apprafter.dev".to_string()],
            at(1_800_000_000),
        )
        .join("\n");
        assert!(text.contains("cf-cert"), "{text}");
        assert!(text.contains("apprafter-system"), "{text}");
        assert!(text.contains("apprafter.dev, *.apprafter.dev"), "{text}");
        assert!(
            text.contains(&at(1_800_000_000).format("%Y-%m-%d").to_string()),
            "{text}"
        );
        assert!(text.contains("apprafter target domain add"), "{text}");
    }

    /// D.4a T66, §3.13 (d4a-f): on a locked store the token line names the vault, or what the
    /// target's file holds instead; a store in files reads as before.
    #[test]
    fn a_locked_store_names_its_vault() {
        use apprafter_core::secrets::{StoreId, StoredToken};
        let r = report_with("prod", true);
        let vault = "/s/vault".to_string();
        let lines = |stored| {
            show_lines(
                &r,
                &TokenPlace::Locked {
                    stored,
                    vault: vault.clone(),
                },
            )
        };
        let in_vault = lines(StoredToken::InVault);
        assert!(
            in_vault.contains(&"  Hetzner token: in the vault (/s/vault)".to_string()),
            "{in_vault:?}"
        );
        assert!(
            in_vault.contains(&"Credentials: in the vault (/s/vault)".to_string()),
            "{in_vault:?}"
        );
        let clear = lines(StoredToken::OutsideVault);
        assert!(
            clear.iter().any(|l| l
                .starts_with("  Hetzner token: not used — credentials.yaml holds one in clear")),
            "{clear:?}"
        );
        assert!(
            clear
                .iter()
                .any(|l| l.starts_with("Credentials: ") && l.ends_with("(mode 0600)")),
            "{clear:?}"
        );
        let other = lines(StoredToken::InAnotherVault {
            id: StoreId::parse("0123456789abcdef").unwrap(),
        });
        assert!(
            other.iter().any(|l| l.starts_with(
                "  Hetzner token: not used — credentials.yaml names another target store's vault"
            )),
            "{other:?}"
        );
        assert!(lines(StoredToken::None).contains(&"  Hetzner token: not set".to_string()));
        // O8's way back: a store in files, a target file that is another store's marker.
        let foreign = show_lines(&r, &TokenPlace::FilesForeign);
        assert!(
            foreign.iter().any(|l| l.starts_with(
                "  Hetzner token: not used — credentials.yaml names another target store's vault"
            )),
            "{foreign:?}"
        );
        assert!(
            foreign
                .iter()
                .any(|l| l.starts_with("Credentials: ") && l.ends_with("(mode 0600)")),
            "{foreign:?}"
        );
    }
}

// ---------------------------------------------------------------
// CRUD subcommands (Track A.5 / v0.1.79) — `list / use / show /
// rename / remove`. Built on top of the existing target store
// from Track A.2; CLI surface mirrors the kubectl-style verbs.
// ---------------------------------------------------------------

/// One row of `apprafter target list`. `tabled` derives the
/// header text from the field names + `#[tabled(rename = "...")]`
/// attributes; the `Active` column is a single `*` for the active
/// target and blank otherwise so the marker scans visually.
#[derive(Tabled)]
struct TargetListRow {
    #[tabled(rename = "Active")]
    active: String,
    #[tabled(rename = "Name")]
    name: String,
    #[tabled(rename = "Provider")]
    provider: String,
    #[tabled(rename = "Region")]
    region: String,
    #[tabled(rename = "Tier")]
    tier: String,
}

/// `target ip` on apprafter-core (D.3a): the active target's server, read by id.
fn run_ip() -> miette::Result<()> {
    // The legacy `<cwd>/.apprafter/state.json` migration stays CLI-only (spec §3.1); it runs
    // before the core reads state, and it answers "no active target" exactly as before.
    resolve_state_paths(None).map_err(miette::Report::new)?;
    let ctx = crate::context::cli_context()?;
    let target = TargetRef::active(&ctx).map_err(report)?;
    let address = apprafter_core::target::public_address(&ctx, &target, &CancellationToken::new())
        .map_err(report)?;
    for line in ip_report_lines(address.ipv4.as_deref(), address.ipv6.as_deref()) {
        println!("{line}");
    }
    Ok(())
}

/// Render the DNS records for `target ip`.
///
/// The IPv4 line is ALWAYS emitted — as a record when Hetzner reported one and
/// as an explicit "none reported" otherwise, because a silently missing A
/// record is the difference between "no IPv4" and "we forgot to print it".
/// IPv6 is genuinely optional, so its line only appears when there is one.
pub(crate) fn ip_report_lines(v4: Option<&str>, v6: Option<&str>) -> Vec<String> {
    let mut lines = vec![match v4 {
        Some(ip) => format!("  A    record → {ip}"),
        None => "  (no IPv4 reported by Hetzner)".to_string(),
    }];
    if let Some(ip6) = v6 {
        lines.push(format!("  AAAA record → {ip6}"));
    }
    lines.push(String::new());
    lines.push(
        "Set these as your domain's DNS records (proxied through Cloudflare), then:".to_string(),
    );
    lines.push("  apprafter target domain add <zone> --cert <name>".to_string());
    lines
}

/// `target list` on the core's report. A target whose `config.yaml` cannot be read stays a
/// tracing warning here (R7) — the desktop shows it as a row.
pub(crate) fn list() -> miette::Result<()> {
    info!("target list invoked");
    let ctx = crate::context::cli_context()?;
    let r = core_target::list(&ctx).map_err(report)?;
    for u in &r.unreadable {
        tracing::warn!(target = %u.name, error = %u.error.message, "skipping unreadable target in list");
    }
    if r.targets.is_empty() && r.unreadable.is_empty() {
        println!(
            "No targets configured. Run `apprafter target add` to create one — or `apprafter target add <name>` to skip the wizard's name prompt."
        );
        return Ok(());
    }
    let rows: Vec<TargetListRow> = r
        .targets
        .iter()
        .map(|t| TargetListRow {
            active: if t.is_cli_default {
                "*".into()
            } else {
                String::new()
            },
            name: t.name.clone(),
            provider: t.provider.clone(),
            region: t.region.clone().unwrap_or_else(|| "-".into()),
            tier: t.default_tier.clone().unwrap_or_else(|| "-".into()),
        })
        .collect();
    let mut table = Table::new(&rows);
    table.with(Style::sharp());
    println!("{table}");
    println!();
    println!(
        "{}",
        list_summary_line(rows.len(), list_pointer_name(&r.cli_default))
    );
    Ok(())
}

/// The name the list footer shows as active: the pointer's value even when it dangles (today's
/// footer), empty when there is none.
pub(crate) fn list_pointer_name(p: &CliDefaultPointer) -> &str {
    match p {
        CliDefaultPointer::Unset => "",
        CliDefaultPointer::Set { name } | CliDefaultPointer::Missing { name } => name,
    }
}

/// Footer under `target list`.
///
/// With no active target the line has to say so AND name the command that sets
/// one — an empty `Active:` field reads like a corrupted store.
pub(crate) fn list_summary_line(count: usize, active: &str) -> String {
    let count = target_count(count);
    if active.is_empty() {
        format!(
            "{count} configured. No active target — run `apprafter target use <name>` to pick one."
        )
    } else {
        format!("{count} configured. Active: '{active}'.")
    }
}

/// "1 target", "2 targets".
fn target_count(n: usize) -> String {
    if n == 1 {
        "1 target".into()
    } else {
        format!("{n} targets")
    }
}

/// `target use` on the core: plan, then execute (which re-reads the pointer under the lock).
pub(crate) fn use_target(name: &str) -> miette::Result<()> {
    info!(target = %name, "target use invoked");
    let ctx = crate::context::cli_context()?;
    let tref = TargetRef::named(&ctx, name).map_err(report)?;
    let plan = core_target::plan_use(&ctx, &tref).map_err(report)?;
    let used = completed(
        core_target::execute_use(&ctx, plan, &CliReporter, &CancellationToken::new())
            .map_err(report)?,
    )?;
    match used.pointer {
        None => println!("target `{name}` was already the active target"),
        Some(p) => println!(
            "{}",
            switched_active_line(p.from.as_deref().unwrap_or(""), name)
        ),
    }
    Ok(())
}

/// Today's `target machine` found the target with `load_target`, which reads both of its files: a
/// target whose `config.yaml` or `credentials.yaml` cannot be read is refused as before
/// (`readable_config`; the token record through the core's secret store). The core's machine
/// plan checks only that the target exists. `use` gets the same refusal from the core's plan
/// (WI-458 review #4), and `remove` takes such a target (WI-458).
pub(crate) fn require_loadable(ctx: &Context, name: &str) -> miette::Result<()> {
    core_target::readable_config(ctx, name)
        .map(drop)
        .map_err(miette::Report::new)
}

/// An outcome the CLI's never-tripped token cannot cancel; `Cancelled` still renders as the
/// error, as an `Err(CoreError::Cancelled)` from the same call does.
pub(crate) fn completed<T>(o: Outcome<T>) -> miette::Result<T> {
    match o {
        Outcome::Completed { result } => Ok(result),
        Outcome::Cancelled { .. } => Err(report(CoreError::Cancelled)),
    }
}

/// Confirmation for `target use`.
///
/// When there WAS a previous active target the line names it: switching away
/// from a production target by accident is exactly the mistake this readout
/// exists to catch.
pub(crate) fn switched_active_line(previous: &str, name: &str) -> String {
    if previous.is_empty() {
        format!("active target set to `{name}`")
    } else {
        format!("active target switched: `{previous}` → `{name}`")
    }
}

/// `target show` on the core's report. The name is resolved here first, for the `info!` line
/// (decision 5): the explicit one, else the CLI default.
pub(crate) fn show(name: Option<&str>) -> miette::Result<()> {
    let ctx = crate::context::cli_context()?;
    let pointer =
        cli_core::resolve_active_target_name(&ctx.store(), None).map_err(miette::Report::new)?;
    let resolved =
        resolve_show_target(name, pointer.as_deref().unwrap_or("")).map_err(miette::Report::new)?;
    info!(target = %resolved, "target show invoked");
    let tref = TargetRef::named(&ctx, &resolved).map_err(report)?;
    let place = token_place(&ctx, &resolved).map_err(miette::Report::new)?;
    for line in show_lines(&core_target::show(&ctx, &tref).map_err(report)?, &place) {
        println!("{line}");
    }
    Ok(())
}

/// Where a target's token is, as `target show` words it (D.4a T66): a store in files keeps its
/// lines, unless the target's file is another store's marker (O8's way back); a locked store
/// names its vault, or what the target's file holds instead.
pub(crate) enum TokenPlace {
    Files,
    FilesForeign,
    Locked { stored: StoredToken, vault: String },
}

/// A clear token beside a locked store (T42).
const CLEAR_TOKEN_WORDS: &str = "not used — credentials.yaml holds one in clear, which a locked \
     store never uses (`apprafter doctor` says how to replace it)";
/// Another store's marker, on a locked store or on one back in files (T34, O8).
const FOREIGN_MARKER_WORDS: &str = "not used — credentials.yaml names another target store's \
     vault (`apprafter doctor` says how to replace it)";

/// Read from `store.yaml` and the target's file; the vault is never opened (T7). An
/// interrupted lock is the core's `show` to refuse (`lock_incomplete`); on a store in files, a
/// file that cannot be read is `show`'s to report, as before.
fn token_place(ctx: &apprafter_core::Context, name: &str) -> cli_core::Result<TokenPlace> {
    let secrets = ctx.secrets();
    Ok(match secrets.mode()? {
        SecretsMode::Locked => TokenPlace::Locked {
            stored: secrets.token_presence(name)?,
            vault: ctx
                .config_root()
                .join(apprafter_core::vault::VAULT_FILE)
                .display()
                .to_string(),
        },
        _ => match secrets.token_presence(name) {
            Ok(StoredToken::InAnotherVault { .. }) => TokenPlace::FilesForeign,
            _ => TokenPlace::Files,
        },
    })
}

/// The lines `target show` prints. The token is summarised by its length — the report never
/// carries its bytes; read `credentials.yaml` for the raw value. A server the target's state
/// records gets a `Server:` line after the token (R6), as does a state that cannot be read; no
/// server, no line.
pub(crate) fn show_lines(r: &TargetReport, place: &TokenPlace) -> Vec<String> {
    let or = |v: &Option<String>| v.clone().unwrap_or_else(|| "not set".into());
    let server = match &r.provisioned {
        core_target::ProvisionedState::NotProvisioned => None,
        core_target::ProvisionedState::Provisioned { server } => Some(format!(
            "  Server:      {} (id {}{})",
            server.server_name,
            server.server_id,
            server
                .server_type
                .as_deref()
                .map(|t| format!(", type {t}"))
                .unwrap_or_default()
        )),
        core_target::ProvisionedState::Unreadable { error } => Some(format!(
            "  Server:      unknown — the state file cannot be read: {}",
            error.message
        )),
    };
    let mut lines = vec![
        format!(
            "Target: {}{}",
            r.name,
            if r.is_cli_default { " (active)" } else { "" }
        ),
        format!("  Provider:    {}", r.provider),
        format!("  Region:      {}", or(&r.region)),
        format!("  Server type: {}", or(&r.server_type)),
        format!("  Default tier: {}", or(&r.default_tier)),
        format!("  Cluster name: {}", or(&r.cluster_name)),
        format!(
            "  SSH key:     {}",
            r.ssh_key
                .as_ref()
                .map_or_else(|| "not set".into(), |k| k.path.clone())
        ),
        format!("  Hetzner token: {}", token_words(r, place)),
    ];
    lines.extend(server);
    lines.extend([
        String::new(),
        format!("Config:      {}", r.config_file),
        match place {
            TokenPlace::Locked {
                stored: StoredToken::InVault,
                vault,
            } => format!("Credentials: in the vault ({vault})"),
            _ => format!("Credentials: {} (mode 0600)", r.credentials_file),
        },
    ]);
    lines
}

/// The token line's words: a store in files as before; a locked store's vault, or why the
/// target's file holds no token this store uses (T42, T34).
fn token_words(r: &TargetReport, place: &TokenPlace) -> String {
    match place {
        TokenPlace::Files => match r.token.chars {
            Some(n) if r.token.set => {
                format!("set ({n} chars; read credentials.yaml for the raw value)")
            }
            _ => "not set".into(),
        },
        TokenPlace::FilesForeign => FOREIGN_MARKER_WORDS.into(),
        TokenPlace::Locked { stored, vault } => match stored {
            StoredToken::InVault => format!("in the vault ({vault})"),
            StoredToken::OutsideVault => CLEAR_TOKEN_WORDS.into(),
            StoredToken::InAnotherVault { .. } => FOREIGN_MARKER_WORDS.into(),
            StoredToken::None | StoredToken::InFile { .. } => "not set".into(),
        },
    }
}

/// Which target `target show` displays: the explicit name, else the active
/// one. With neither, it is the typed no-active-target error every other
/// command gives (`apprafter::target::no_active`), whose message and help
/// name the ways out — `target add`, `target list`, `target use` — an
/// operator on a fresh store cannot guess from "not found".
pub(crate) fn resolve_show_target(name: Option<&str>, active: &str) -> Result<String> {
    match name {
        Some(n) => Ok(n.to_string()),
        None if active.is_empty() => Err(CliError::NoActiveTarget),
        None => Ok(active.to_string()),
    }
}

/// `target rename` on the core; its refusals are the core's, with the CLI's help.
pub(crate) fn rename(from: &str, to: &str) -> miette::Result<()> {
    info!(from = %from, to = %to, "target rename invoked");
    let ctx = crate::context::cli_context()?;
    let tref = TargetRef::named(&ctx, from).map_err(report)?;
    let plan = core_target::plan_rename(&ctx, &tref, to).map_err(rename_refused)?;
    let done = completed(
        core_target::execute_rename(&ctx, plan, &CliReporter, &CancellationToken::new())
            .map_err(rename_refused)?,
    )?;
    let suffix = if done.cli_default.is_some() {
        " (active pointer updated)"
    } else {
        ""
    };
    println!("target renamed: `{from}` → `{to}`{suffix}");
    Ok(())
}

/// `target remove` on the core. The confirmation stays the CLI's: `--yes`, else a TTY prompt
/// (never a lock held across it — `execute_remove` takes the lock after it). A target whose files
/// cannot be read is removed too (WI-458): the warnings say what the plan cannot read or check.
pub(crate) fn remove(name: &str, yes: bool) -> miette::Result<()> {
    info!(target = %name, yes, "target remove invoked");
    let ctx = crate::context::cli_context()?;
    let tref = TargetRef::named(&ctx, name).map_err(report)?;
    let plan = core_target::plan_remove(&ctx, &tref).map_err(report)?;
    // R6: before any confirmation, so a terminal user reads it before answering.
    let unreadable = unreadable_files(&plan.changes);
    if !unreadable.is_empty() {
        eprintln!("{}", unreadable_target_warning(name, &unreadable));
    }
    let readable = unreadable.is_empty();
    let warned = match core_target::provisioned(&ctx, &tref) {
        Ok(Some(server)) => {
            eprintln!("{}", orphaned_server_warning(name, &server, readable));
            Some(server.server_id)
        }
        Ok(None) => None,
        Err(e) => {
            eprintln!("{}", unreadable_state_warning(name, &e.to_string()));
            None
        }
    };
    if !yes {
        let stdin_tty = std::io::stdin().is_terminal();
        let stdout_tty = std::io::stdout().is_terminal();
        if !(stdin_tty && stdout_tty) {
            return Err(removal_needs_yes(name));
        }
        let confirmed = inquire::Confirm::new(&remove_prompt(name))
            .with_default(false)
            .prompt()
            .map_err(|e| miette::Report::new(map_remove_prompt_error(e)))?;
        if !confirmed {
            println!("{}", remove_aborted_line(name));
            return Ok(());
        }
    }
    let done = completed(
        core_target::execute_remove(&ctx, plan, &CliReporter, &CancellationToken::new())
            .map_err(report)?,
    )?;
    if let Some(w) = late_orphaned_server_warning(name, warned, &done, readable) {
        eprintln!("{w}");
    }
    println!("{}", remove_done_line(&done));
    Ok(())
}

/// What the remove plan says cannot be read of a target's own files: its `Target` and
/// `Credentials` lines carry a detail only then (WI-458). Empty for a target that can be read.
pub(crate) fn unreadable_files(changes: &[apprafter_core::PlannedChange]) -> Vec<&str> {
    changes
        .iter()
        .filter(|c| matches!(c.kind.as_str(), "Target" | "Credentials"))
        .filter_map(|c| c.detail.as_deref())
        .collect()
}

/// `target remove` of a target whose files cannot be read (WI-458): which, and that the removal
/// deletes them as they are. A credentials file is never quoted (its text is the token): the
/// core gives only where it stopped parsing.
pub(crate) fn unreadable_target_warning(name: &str, problems: &[&str]) -> String {
    format!(
        "warning: target `{name}` cannot be read ({}); removing it deletes its files without \
         reading them.",
        problems.join("; ")
    )
}

/// R6 after the removal: the warning for the server `execute_remove` found under the lock, unless
/// the warning printed before the prompt already named it. A server recorded in between — an
/// `apply` in another terminal writes the state without the lock — would otherwise go unmentioned
/// while its only local record is deleted.
pub(crate) fn late_orphaned_server_warning(
    name: &str,
    warned: Option<u64>,
    done: &TargetRemoved,
    readable: bool,
) -> Option<String> {
    done.orphaned_server
        .as_ref()
        .filter(|s| Some(s.server_id) != warned)
        .map(|s| orphaned_server_warning(name, s, readable))
}

/// `target remove` of a target whose state records a server (R6): the server is not deleted
/// and keeps running. `destroy` is the teardown, with its real scope — the token's whole Hetzner
/// project, not only this cluster (operator guide, target store: the destroy scope). When the
/// target's files cannot be read (`readable: false`, WI-458) nothing here can check the server,
/// and `destroy --target` cannot read the token either: the files are fixed or restored first.
pub(crate) fn orphaned_server_warning(
    name: &str,
    server: &apprafter_core::target::ProvisionedServer,
    readable: bool,
) -> String {
    let (id, server_name) = (server.server_id, &server.server_name);
    let left = format!(
        "warning: target `{name}` records server `{server_name}` (id {id}); removing the target \
         does not delete it, and it keeps running (and billing) at the provider."
    );
    let scope = "which deletes every `apprafter=true` resource in the token's Hetzner project, \
                 not only this cluster";
    if readable {
        format!(
            "{left} To delete it first, run `apprafter destroy --target {name}`, {scope}; or \
             delete server {id} in the Hetzner Console."
        )
    } else {
        format!(
            "{left} The target's files cannot be read, so nothing here can check the server, \
             and `apprafter destroy --target {name}` cannot read its token. To delete it first, \
             fix or restore those files and run that command, {scope}; or delete server {id} in \
             the Hetzner Console."
        )
    }
}

/// `target remove` of a target whose state cannot be read: whether it records a server is
/// unknown, so the reader is told rather than left to assume there is none.
pub(crate) fn unreadable_state_warning(name: &str, error: &str) -> String {
    format!(
        "warning: the state of target `{name}` cannot be read ({error}); if it records a \
         server, removing the target does not delete it, and it keeps running at the provider."
    )
}

/// The line `target remove` ends with: where the CLI default went, when it named the target —
/// the alphabetically next target that can be read, naming those it passed over (WI-458).
pub(crate) fn remove_done_line(r: &TargetRemoved) -> String {
    let skipped = r
        .skipped_unreadable
        .iter()
        .map(|n| format!("`{n}`"))
        .collect::<Vec<_>>()
        .join(", ");
    match &r.cli_default {
        Some(ActivePointerChange { to: Some(next), .. }) if skipped.is_empty() => format!(
            "target `{}` removed; active switched to `{next}` (alphabetically next)",
            r.name
        ),
        Some(ActivePointerChange { to: Some(next), .. }) => format!(
            "target `{}` removed; active switched to `{next}` (alphabetically next that can be \
             read; {skipped} cannot be read)",
            r.name
        ),
        Some(ActivePointerChange { to: None, .. }) if skipped.is_empty() => format!(
            "target `{}` removed; no targets left, active pointer cleared",
            r.name
        ),
        Some(ActivePointerChange { to: None, .. }) => format!(
            "target `{}` removed; no target that can be read is left ({skipped} cannot be \
             read), active pointer cleared",
            r.name
        ),
        None => format!("target `{}` removed", r.name),
    }
}

/// The removal confirmation. It has to enumerate WHAT is destroyed: an
/// operator who reads "remove target" alone does not expect the cached
/// kubeconfig and credentials to go with it.
pub(crate) fn remove_prompt(name: &str) -> String {
    format!("Remove target `{name}`? This deletes config + credentials + cached state.")
}

/// Line printed when the operator declines the removal — it must state that
/// the target survived intact.
pub(crate) fn remove_aborted_line(name: &str) -> String {
    format!("aborted; target `{name}` left intact")
}

/// Translate an `inquire` failure raised by the removal confirmation. A
/// Ctrl-C is an abort, not a terminal fault: `apprafter::op::cancelled` (d4a-h F8).
pub(crate) fn map_remove_prompt_error(err: inquire::InquireError) -> CliError {
    match err {
        inquire::InquireError::OperationCanceled | inquire::InquireError::OperationInterrupted => {
            CliError::Cancelled
        }
        other => CliError::Other(format!("confirmation prompt failed: {other}")),
    }
}

fn run_cert(action: TargetCertCommand) -> Result<()> {
    match action {
        TargetCertCommand::Import {
            name,
            cert,
            key,
            namespace,
            replace,
        } => run_cert_import(&name, &cert, &key, &namespace, replace),
    }
}

// Command fn fans out cert path, key path, namespace, and the replace
// flag — five inputs is intrinsic to the subcommand surface.
#[allow(clippy::too_many_arguments)]
fn run_cert_import(
    name: &str,
    cert_path: &std::path::Path,
    key_path: &std::path::Path,
    namespace: &str,
    replace: bool,
) -> Result<()> {
    validate_cert_name(name)?;

    let cert_pem = std::fs::read_to_string(cert_path)
        .map_err(|e| CliError::Other(format!("read cert {}: {e}", cert_path.display())))?;
    let key_pem = std::fs::read_to_string(key_path)
        .map_err(|e| CliError::Other(format!("read key {}: {e}", key_path.display())))?;

    let imported = parse_and_validate(&cert_pem, &key_pem)?;

    if let Some(warning) = check_cert_validity(
        name,
        expiry_status(imported.not_before, imported.not_after, chrono::Utc::now()),
        imported.not_before,
        imported.not_after,
    )? {
        eprintln!("{}", cli_core::style::warn(&warning));
    }

    let kc = ensure_kubeconfig_tempfile()?;

    if !replace && kubectl_get_json("secret", Some(name), Some(namespace), kc.path())?.is_some() {
        return Err(CliError::Other(secret_exists_error(name, namespace)));
    }

    let secret = build_tls_secret(name, namespace, &imported);
    let manifest = serde_json::to_string(&secret)
        .map_err(|e| CliError::Other(format!("serialize Secret: {e}")))?;
    // "apprafter-cli" == cli_providers::k8s::kubectl::APPRAFTER_CLI_FIELD_MANAGER.
    kubectl_apply_server_side(&manifest, "apprafter-cli", kc.path())?;

    for line in cert_import_lines(name, namespace, &imported.sans, imported.not_after) {
        println!("{line}");
    }
    Ok(())
}

/// Gate an import on the certificate's validity window.
///
/// An expired or not-yet-valid cert is refused outright — importing it would
/// wire the Gateway to a listener browsers reject. A near-expiry one still
/// imports but returns a warning, because refusing it would strand an operator
/// who is deliberately rotating late.
pub(crate) fn check_cert_validity(
    name: &str,
    status: ExpiryStatus,
    not_before: chrono::DateTime<chrono::Utc>,
    not_after: chrono::DateTime<chrono::Utc>,
) -> Result<Option<String>> {
    match status {
        ExpiryStatus::Expired => Err(CliError::Other(format!(
            "certificate expired (notAfter {})",
            not_after.to_rfc3339()
        ))),
        ExpiryStatus::NotYetValid => Err(CliError::Other(format!(
            "certificate not yet valid (notBefore {})",
            not_before.to_rfc3339()
        ))),
        ExpiryStatus::NearExpiry { days } => Ok(Some(format!(
            "certificate '{name}' expires in {days} days — import proceeding"
        ))),
        ExpiryStatus::Ok => Ok(None),
    }
}

/// Refusal for an import that would clobber an existing Secret. It names the
/// flag that opts in, because the safe default is to leave the live cert alone.
pub(crate) fn secret_exists_error(name: &str, namespace: &str) -> String {
    format!(
        "Secret '{name}' already exists in {namespace}. \
         Re-run with --replace to update it in place."
    )
}

/// Lines printed after a successful cert import.
///
/// The SANs and the expiry are echoed back because they are what the operator
/// must cross-check against the zone they are about to register — a cert whose
/// SANs do not cover the apex silently fails at TLS handshake time.
pub(crate) fn cert_import_lines(
    name: &str,
    namespace: &str,
    sans: &[String],
    not_after: chrono::DateTime<chrono::Utc>,
) -> Vec<String> {
    vec![
        format!("✓ Certificate '{name}' imported to {namespace}"),
        format!("  SANs:        {}", sans.join(", ")),
        format!("  Valid until: {}", not_after.format("%Y-%m-%d %H:%M UTC")),
        String::new(),
        "Register a domain that uses it:".to_string(),
        format!("  apprafter target domain add <zone> --cert {name}"),
        "(How to mint a Cloudflare Origin CA cert: docs → Public ingress → Cloudflare Origin CA cert.)"
            .to_string(),
    ]
}
