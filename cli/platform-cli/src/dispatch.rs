// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The `Commands` -> handler dispatch table.
//!
//! Wiring only: every arm destructures one clap variant and forwards
//! it to the module under `commands/` that implements the verb. Kept
//! out of `lib.rs` so the crate root stays a readable statement of
//! the public surface.

use crate::cli::{
    AppCommand, AutoscaleCommand, BackupAction, Cli, Commands, EgressCommand, EnvCommand,
    MigrationCommand, OpenUi, PlatformCommand, RepoCommand, RepoCredsCommand, SecretCommand,
    TargetCommand,
};
use crate::commands;

/// Which of `target add`'s env-backed values were typed on the command line, as clap's
/// `value_source` tells it — read from the matches before `Cli::from_arg_matches_mut` takes the
/// values out. `--renew` treats a value typed here differently from one an environment variable
/// supplied (D.3d review #0/#3/#8): an env token or key never changes what an explicit command
/// means.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Typed {
    /// `--token`, not `HCLOUD_TOKEN`.
    pub token: bool,
    /// `--ssh-key`, not `APPRAFTER_SSH_PUBLIC_KEY_PATH`.
    pub ssh_key: bool,
}

impl Typed {
    pub(crate) fn of(matches: &clap::ArgMatches) -> Self {
        let add = matches
            .subcommand_matches("target")
            .and_then(|target| target.subcommand_matches("add"));
        let typed = |id: &str| {
            add.and_then(|m| m.value_source(id)) == Some(clap::parser::ValueSource::CommandLine)
        };
        Typed {
            token: typed("token"),
            ssh_key: typed("ssh_key"),
        }
    }
}

/// The command `matches` runs, as its subcommand names (`target add`, `up`) — what a secret
/// prompt names (D.4a T61). Never argv: a flag can hold a token.
pub(crate) fn command_path(matches: &clap::ArgMatches) -> String {
    let mut parts = Vec::new();
    let mut at = matches;
    while let Some((name, sub)) = at.subcommand() {
        parts.push(name.to_string());
        at = sub;
    }
    parts.join(" ")
}

/// Commands on `apprafter-core` convert their own errors at the arm boundary
/// (`crate::render::core_error::report`); every other command goes through [`dispatch_cli`],
/// mapped once. `typed` says which env-backed values of `target add` were typed.
pub(crate) fn dispatch(args: Cli, typed: Typed) -> miette::Result<()> {
    match args.command {
        Commands::Target { action } => match action {
            TargetCommand::Add {
                name,
                provider,
                token,
                ssh_key,
                region,
                tier,
                cluster_name,
                force,
                renew,
                no_interactive,
                no_ping,
                server_type,
            } => commands::target::add(commands::target::AddArgs {
                name,
                provider,
                token,
                ssh_key,
                region,
                tier,
                cluster_name,
                force,
                renew,
                no_interactive,
                no_ping,
                server_type,
                typed,
            }),
            TargetCommand::List => commands::target::list(),
            TargetCommand::Show { name } => commands::target::show(name.as_deref()),
            TargetCommand::Use { name } => commands::target::use_target(&name),
            TargetCommand::Rename { from, to } => commands::target::rename(&from, &to),
            TargetCommand::Remove { name, yes } => commands::target::remove(&name, yes),
            TargetCommand::Machine {
                target,
                server_type,
                no_ping,
            } => commands::target_machine::run_machine(commands::target_machine::MachineArgs {
                target,
                server_type,
                no_ping,
            }),
            // `cert`, `domain`, `firewall` and `ip`.
            other => commands::target::run(other),
        },
        Commands::Node { action } => commands::node_prep::run(action),
        Commands::Whoami { no_ping } => commands::whoami::run(no_ping),
        Commands::Doctor { target, no_ping } => commands::doctor::run(target.as_deref(), no_ping),
        Commands::Lock { action } => commands::lock::run(action),
        Commands::Unlock { timeout } => commands::lock::unlock(timeout),
        // D.5-c: the platform reads, on the core's access (their errors rendered by
        // `render::core_error`; their context the CLI's own, as before).
        Commands::Platform {
            action: PlatformCommand::Status { cached },
        } => commands::platform::status(cached),
        Commands::Platform {
            action: PlatformCommand::Env {
                action: EnvCommand::Show,
            },
        } => commands::platform::env_show(),
        Commands::Platform {
            action:
                PlatformCommand::Autoscale {
                    action: AutoscaleCommand::Show,
                },
        } => commands::platform::autoscale_show(),
        command => dispatch_cli(Cli { command }).map_err(miette::Report::new),
    }
}

/// The commands not on the core yet: pure dispatch over the parsed CLI, returning
/// `cli_core::Result` so the inner code keeps the original `?` ergonomics over
/// `cli_core::Result<T>` and the typed `CliError -> miette::Report` conversion happens once,
/// in [`dispatch`].
fn dispatch_cli(args: Cli) -> cli_core::Result<()> {
    match args.command {
        Commands::Target { .. }
        | Commands::Whoami { .. }
        | Commands::Doctor { .. }
        | Commands::Lock { .. }
        | Commands::Unlock { .. } => {
            unreachable!(
                "`dispatch` runs `target`, `whoami`, `doctor`, `lock` and `unlock` on the core"
            )
        }
        Commands::Auth { action } => commands::auth::run(action)?,
        Commands::Init {
            provider,
            tier,
            region,
        } => commands::init::run(&provider, &tier, &region)?,
        Commands::Plan => commands::plan::run()?,
        Commands::Apply {
            target,
            server_type,
        } => commands::apply::run(target.as_deref(), server_type.as_deref())?,
        Commands::Status => commands::status::run()?,
        Commands::Login => commands::login::run()?,
        Commands::UpgradeTier { to } => commands::upgrade_tier::run(&to)?,
        Commands::Destroy { yes, target } => commands::destroy::run(yes, target.as_deref())?,
        Commands::Import {
            force,
            dry_run,
            target,
        } => commands::import::run(force, dry_run, target.as_deref())?,
        Commands::Kubeconfig {
            refresh,
            yes,
            duration,
            static_bootstrap,
            target,
        } => commands::kubeconfig::run(
            refresh,
            yes,
            target.as_deref(),
            duration.as_deref(),
            static_bootstrap,
        )?,
        // `None`: the standalone subcommand carries no `--target` flag,
        // so it runs against the active target. The parameter exists
        // for `bootstrap-all --target X`, which must not fall back to
        // the active pointer at phase 3 (finding C1).
        Commands::ClusterBootstrap => commands::cluster_bootstrap::run(None)?,
        Commands::ArgocdPassword { refresh, target } => {
            commands::argocd_password::run(refresh, target.as_deref())?
        }
        Commands::BootstrapAll {
            target,
            dry_run,
            server_type,
        } => commands::bootstrap_all::run(
            target.as_deref(),
            dry_run,
            server_type.as_deref(),
            cli_core::ProvisionedBy::Up,
        )?,
        Commands::Platform { action } => match action {
            PlatformCommand::Status { .. } => {
                unreachable!("`dispatch` runs `platform status` on the core")
            }
            PlatformCommand::Upgrade { to, cached } => {
                commands::platform::upgrade(to.as_deref(), cached)?
            }
            PlatformCommand::Freeze { component, version } => {
                commands::platform::freeze(&component, version.as_deref())?
            }
            PlatformCommand::Unfreeze { component } => commands::platform::unfreeze(&component)?,
            PlatformCommand::Rescue { yes } => commands::platform::rescue(yes)?,
            PlatformCommand::Egress { action } => match action {
                EgressCommand::Show => commands::platform::egress_show()?,
                EgressCommand::Set { profile } => commands::platform::egress_set(&profile)?,
            },
            PlatformCommand::Env { action } => match action {
                EnvCommand::Show => unreachable!("`dispatch` runs `platform env show` on the core"),
                EnvCommand::Set { env } => commands::platform::env_set(&env)?,
            },
            PlatformCommand::Autoscale { action } => match action {
                AutoscaleCommand::Show => {
                    unreachable!("`dispatch` runs `platform autoscale show` on the core")
                }
                AutoscaleCommand::Set { mode } => commands::platform::autoscale_set(&mode)?,
            },
        },
        Commands::Migration { action } => match action {
            MigrationCommand::List => commands::migration::list()?,
            MigrationCommand::Show {
                name,
                namespace,
                json,
            } => commands::migration::show(&name, namespace.as_deref(), json)?,
            MigrationCommand::Approve { name, namespace } => {
                commands::migration::approve(&name, namespace.as_deref())?
            }
            MigrationCommand::Reject { name } => commands::migration::reject(&name)?,
        },
        Commands::Open { ui } => match ui {
            OpenUi::Argocd {
                project,
                all_projects,
            } => {
                let filter = if all_projects { None } else { Some(project) };
                commands::open::argocd(filter.as_deref())?
            }
        },
        Commands::App { action } => match action {
            AppCommand::Add {
                git_url,
                name,
                branch,
                path,
                project,
                namespace,
                remote,
                no_ping,
                coverage_gate,
                no_interactive,
                scaffold,
                env,
            } => commands::app::add(
                git_url,
                name,
                branch,
                &path,
                &project,
                &namespace,
                &remote,
                no_ping,
                coverage_gate,
                env,
                no_interactive,
                scaffold,
            )?,
            AppCommand::List {
                project,
                all_projects,
                all_managed,
            } => commands::app::list(&project, all_projects, all_managed)?,
            AppCommand::Status {
                name,
                resources,
                workload,
            } => commands::app::status(&name, resources, workload.as_deref())?,
            AppCommand::Logs {
                name,
                env,
                follow,
                tail,
                container,
                pod,
                workload,
            } => commands::app::logs(&name, env, follow, tail, container, pod, workload)?,
            AppCommand::Rollback {
                name,
                env,
                to,
                yes,
                workload,
            } => commands::app::rollback(&name, env, to, yes, workload)?,
            AppCommand::Unpin {
                name,
                env,
                yes,
                workload,
            } => commands::app::unpin(&name, env, yes, workload)?,
            AppCommand::Restart {
                name,
                env,
                yes,
                workload,
            } => commands::app_restart::restart(&name, env, yes, workload)?,
            AppCommand::RotateCredentials {
                name,
                claim,
                env,
                wait,
            } => commands::app::rotate_credentials(&name, claim, env, wait)?,
            AppCommand::Open {
                name,
                env,
                port,
                container_port,
                no_browser,
                workload,
            } => commands::app_open::open(&name, env, port, container_port, no_browser, workload)?,
            AppCommand::Scaffold {
                runtime,
                name,
                namespace,
                path,
                force,
                needs,
            } => {
                let resolved_runtime = match runtime {
                    Some(slug) => Some(
                        commands::app_scaffold::parse_runtime_slug(&slug).ok_or_else(|| {
                            cli_core::CliError::Other(format!(
                                "unknown runtime slug '{slug}'. Valid: bun, node-pnpm, \
                                 node-yarn, node-npm, python-poetry, python-uv, \
                                 python-pipenv, python-pip, rust, go, docker, blank."
                            ))
                        })?,
                    ),
                    None => None,
                };
                commands::app_scaffold::scaffold(commands::app_scaffold::ScaffoldOpts {
                    runtime: resolved_runtime,
                    name,
                    namespace,
                    path,
                    force,
                    needs,
                })?
            }
            AppCommand::Validate { manifest } => commands::app_validate::run_validate(manifest)?,
            AppCommand::Remove {
                name,
                yes,
                keep_data,
                env,
            } => commands::app::remove(&name, yes, keep_data, env)?,
        },
        Commands::Repo { action } => match action {
            RepoCommand::Creds { action } => match action {
                RepoCredsCommand::Add {
                    name,
                    url_prefix,
                    auth_type,
                    username,
                    token,
                    no_validate,
                    no_interactive,
                } => commands::repo_creds::add(
                    &name,
                    &url_prefix,
                    &auth_type,
                    &username,
                    token,
                    no_validate,
                    no_interactive,
                )?,
                RepoCredsCommand::List => commands::repo_creds::list()?,
                RepoCredsCommand::Show { name } => commands::repo_creds::show(&name)?,
                RepoCredsCommand::Rotate {
                    name,
                    token,
                    no_validate,
                } => commands::repo_creds::rotate(&name, token, no_validate)?,
                RepoCredsCommand::Remove { name, force, yes } => {
                    commands::repo_creds::remove(&name, force, yes)?
                }
            },
        },
        Commands::Secret { action } => match action {
            SecretCommand::Seal {
                name,
                from_literal,
                namespace,
                secret_type,
                stdout,
                yes,
            } => commands::secret::run_seal(
                &name,
                &namespace,
                &from_literal,
                &secret_type,
                stdout,
                yes,
            )?,
            SecretCommand::List { namespace } => commands::secret::run_list(namespace.as_deref())?,
            SecretCommand::Remove {
                name,
                namespace,
                yes,
            } => commands::secret::run_remove(&name, &namespace, yes)?,
        },
        Commands::Volume { action } => commands::volume::run(action)?,
        Commands::Db { action } => commands::db::run(action)?,
        Commands::Node { .. } => unreachable!("`dispatch` runs `node` itself"),
        Commands::Top => commands::top::run()?,
        Commands::Export {
            namespace,
            select,
            out,
        } => commands::backup::run_export(&namespace, select, out.as_deref())?,
        Commands::Backup { action } => match action {
            BackupAction::Create {
                namespace,
                select,
                repo,
                passphrase,
                staging_mode,
            } => commands::backup::run_backup(
                &namespace,
                select,
                repo.as_deref(),
                passphrase.as_deref(),
                staging_mode.as_deref(),
            )?,
            BackupAction::List {
                repo,
                passphrase,
                local,
                credential_file,
                details,
                all_clusters,
                raw,
            } => commands::backup::run_backup_list(
                repo.as_deref(),
                passphrase.as_deref(),
                local,
                credential_file.as_deref(),
                details,
                all_clusters,
                raw,
            )?,
            BackupAction::Show {
                snapshot,
                repo,
                credential_file,
            } => commands::backup::run_backup_show(
                snapshot.as_deref(),
                repo.as_deref(),
                credential_file.as_deref(),
            )?,
            BackupAction::Set { key, value } => commands::backup::run_backup_set(&key, &value)?,
            BackupAction::Run { no_wait, timeout } => {
                commands::backup::run_backup_trigger(!no_wait, timeout)?
            }
            BackupAction::Prune {
                repo,
                credential_file,
                keep_daily,
                keep_weekly,
                keep_monthly,
                cluster_uid,
                timezone,
            } => commands::backup::run_backup_prune(
                repo.as_deref(),
                credential_file.as_deref(),
                keep_daily,
                keep_weekly,
                keep_monthly,
                cluster_uid.as_deref(),
                timezone.as_deref(),
            )?,
            BackupAction::Check {
                repo,
                credential_file,
                read_data,
            } => commands::backup::run_backup_check(
                repo.as_deref(),
                credential_file.as_deref(),
                read_data,
            )?,
            BackupAction::Unlock {
                repo,
                credential_file,
            } => commands::backup::run_backup_unlock(repo.as_deref(), credential_file.as_deref())?,
            BackupAction::Enable {
                bucket,
                endpoint,
                prefix,
                credential,
                cluster_name,
                credential_file,
                at,
                timezone,
                keep_daily,
                keep_weekly,
                keep_monthly,
                enforce,
                staging_mode,
                check,
                failure_webhook,
                i_have_saved_credentials,
                no_initial_backup,
            } => commands::backup::run_backup_enable(
                commands::backup::EnableOpts {
                    bucket,
                    credential,
                    cluster_name,
                    at,
                    timezone,
                    keep_daily,
                    keep_weekly,
                    keep_monthly,
                    enforce,
                    staging_mode,
                    check,
                    failure_webhook,
                },
                endpoint.as_deref(),
                prefix.as_deref(),
                credential_file.as_deref(),
                i_have_saved_credentials,
                !no_initial_backup,
            )?,
            BackupAction::Disable => commands::backup::run_backup_disable()?,
            BackupAction::Status => commands::backup::run_backup_status()?,
        },
        Commands::Restore {
            repo,
            target,
            reprovision,
            snapshot,
            data_only,
            passphrase,
            credential_file,
            server_type,
            keep_backup_schedule,
            discard_backup_schedule,
        } => commands::restore::run_restore(
            &repo,
            target.as_deref(),
            reprovision,
            snapshot.as_deref(),
            data_only,
            passphrase.as_deref(),
            credential_file.as_deref(),
            server_type.as_deref(),
            keep_backup_schedule,
            discard_backup_schedule,
        )?,
        Commands::Completion { shell, install } => commands::completions::run(shell, install)?,
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use clap::CommandFactory;

    use super::command_path;
    use crate::cli::Cli;

    fn path_of(argv: &[&str]) -> String {
        let matches = Cli::command()
            .try_get_matches_from(std::iter::once("apprafter").chain(argv.iter().copied()))
            .unwrap();
        command_path(&matches)
    }

    /// T61: the prompt names the command by its clap path — never argv, whose flags can hold a
    /// token; an alias is the command's own name.
    #[test]
    fn the_command_path_is_the_subcommands_never_a_value() {
        assert_eq!(
            path_of(&["target", "add", "prod", "--token", "SECRET-VALUE"]),
            "target add"
        );
        assert_eq!(path_of(&["bootstrap-all", "--dry-run"]), "up");
        assert_eq!(path_of(&["kubeconfig", "--refresh"]), "kubeconfig");
        assert!(!path_of(&["target", "add", "prod", "--token", "SECRET-VALUE"]).contains("SECRET"));
    }
}
