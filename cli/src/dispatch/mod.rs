//! CLI dispatch with explicit pre-initialization and configured phases.
mod app;
mod before_config;
mod environment;
mod preset;
mod shell;
mod system;

use anyhow::{Result, bail};
#[cfg(test)]
use clap::Parser;

use crate as cli;
use crate::{
    apps, colors, commands, config, env, git_pull, info, list, shells, ssh, state, sys, task,
    theme, update_check,
};

use commands::{
    AppArtifactCommands, AppCommands, ClearCommands, Cli, Commands, CompletionCommands,
    EnvBrokerPolicySubcommand, EnvBrokerSubcommand, EnvCommands, EnvIdentitySubcommand,
    EnvProxySubcommand, EnvSecretSubcommand, EnvWorkspaceSubcommand, LocalCommands,
    OverlayCommands, PresetCommands, PresetTemplateKind, ResourceKind, SelfCommands, ShellCommands,
    StateCommands, SysCommands, TaskCommands, ThemeCommands, TrustCommands,
};
#[cfg(test)]
use commands::{
    InitCommand, OverlayLinkCommand, RemoteShell, StateMigrateCommand, UpdateCommand,
    UpgradeCommand,
};
use config::Config;
#[cfg(test)]
use update_check::ReleaseChannel;

use cli::preset_commands::{
    handle_overlay_info, handle_overlay_link, handle_overlay_unlink, handle_preset_copy,
    handle_preset_export, handle_preset_link, handle_preset_unlink,
};
use cli::self_install::{
    handle_config_upgrade, handle_self_install, handle_self_upgrade, handle_update,
};
use cli::shim::{handle_install_shim, handle_uninstall_shim_approved};

pub async fn run(cli: Cli) -> Result<()> {
    cli::with_full_upgrade_plan(
        cli.command.full_upgrade_plan(),
        cli::with_security_plan_verbosity(cli.command.security_plan_verbose(), run_command(cli)),
    )
    .await
}

async fn run_command(cli: Cli) -> Result<()> {
    if let std::ops::ControlFlow::Break(()) = before_config::dispatch(&cli).await? {
        return Ok(());
    }

    if let Commands::Sys {
        command: SysCommands::Detach { dry_run, yes, .. },
    } = &cli.command
    {
        return sys::handle_detach(*dry_run, *yes).await;
    }
    let inspect = cli.command.is_inspection();
    if !inspect {
        cli::maintenance::maybe_notify(&cli.command).await;
    }

    let pull_before_load = match &cli.command {
        Commands::Update(cmd) if cmd.pull => Some(cmd.verbose),
        Commands::Upgrade(cmd) if cmd.pull => Some(cmd.verbose),
        _ => None,
    };
    let config = if let Some(verbose) = pull_before_load {
        let sources = Box::pin(Config::load_global_runtime_for_dry_run()).await?;
        git_pull::handle_pull(&sources, verbose).await?;
        if matches!(cli.command, Commands::Update(_)) {
            Box::pin(Config::load_user_read_only()).await?
        } else {
            Box::pin(Config::load_or_init()).await?
        }
    } else {
        match &cli.command {
            Commands::Task { .. } | Commands::Run(_) | Commands::Local { .. } => {
                Config::for_user_registry()
            }
            Commands::Self_ {
                command: command @ (SelfCommands::Install { .. } | SelfCommands::Upgrade { .. }),
            } => Box::pin(cli::self_install::load_settings(command)).await?,
            Commands::App {
                command: AppCommands::Recover { .. },
            }
            | Commands::Shell {
                command: ShellCommands::Recover { .. },
            }
            | Commands::Sys {
                command: SysCommands::Recover { .. },
            }
            | Commands::Preset { .. }
            | Commands::Trust { .. }
            | Commands::Env {
                command:
                    EnvCommands::Broker(_)
                    | EnvCommands::Secret(commands::EnvSecretCommand {
                        command: EnvSecretSubcommand::Identity(_),
                    }),
            } => Box::pin(Config::load_global_runtime_for_dry_run()).await?,
            Commands::Ssh {
                with,
                with_secret,
                allow_secret,
                secret_broker,
                ..
            } => {
                if !with.is_empty() || !with_secret.is_empty() || !allow_secret.is_empty() {
                    Box::pin(Config::load_read_only()).await?
                } else if *secret_broker {
                    // Workspace and file requests can use local identities even
                    // without direct mappings. Keep the historical override signal.
                    Box::pin(Config::load_read_only_without_env()).await?
                } else {
                    Box::pin(Config::load_global_runtime_for_dry_run()).await?
                }
            }
            Commands::Env {
                command: EnvCommands::Proxy(proxy),
            } => match &proxy.command {
                // Proxy execution reads user settings under the lifecycle and configuration locks.
                EnvProxySubcommand::Exec(_) => Config::for_user_registry(),
                EnvProxySubcommand::Launch { .. } => {
                    let runtime = Config::for_user_registry();
                    anyhow::ensure!(
                        cli.startup_config_dir()?.is_some_and(|path| {
                            let path = std::path::Path::new(path);
                            path.is_absolute()
                                && path.as_os_str() == runtime.shine_dir().as_os_str()
                        }),
                        "proxy __launch requires the explicit absolute installation --config-dir"
                    );
                    runtime
                }
                EnvProxySubcommand::Install { .. }
                | EnvProxySubcommand::Uninstall { .. }
                | EnvProxySubcommand::Enable { project: false, .. }
                | EnvProxySubcommand::Disable { project: false, .. } => {
                    Box::pin(Config::load_global_runtime_for_dry_run()).await?
                }
                _ => Box::pin(Config::load_read_only_without_env()).await?,
            },
            // Local handlers discover the project from the selected workspace
            // or file. Only explicit --with mappings need the cwd Env layers.
            Commands::Env {
                command: EnvCommands::Run(cmd),
            } if cmd.with.is_empty() => {
                if cmd.no_workspace || cmd.secret_broker || cmd.dry_run {
                    Config::for_user_registry()
                } else {
                    Box::pin(Config::load_global_runtime_for_dry_run()).await?
                }
            }
            Commands::Env {
                command:
                    EnvCommands::Workspace(commands::EnvWorkspaceCommand {
                        command: EnvWorkspaceSubcommand::Export(cmd),
                    }),
            } => {
                if cmd.dry_run
                    || cmd.secret_broker
                    || (cmd.format == commands::EnvWorkspaceExportFormat::Dotenv
                        && !cmd.include_secrets)
                {
                    Config::for_user_registry()
                } else {
                    Box::pin(Config::load_global_runtime_for_dry_run()).await?
                }
            }
            Commands::Env {
                command:
                    EnvCommands::Secret(commands::EnvSecretCommand {
                        command: EnvSecretSubcommand::Seal(cmd),
                    }),
            } => {
                if cmd.dry_run {
                    Config::for_user_registry()
                } else {
                    Box::pin(Config::load_global_runtime_for_dry_run()).await?
                }
            }
            Commands::Env { .. } => Box::pin(Config::load_read_only()).await?,
            // Disabling recorded state must not initialize a retired presets directory.
            Commands::Sys {
                command: SysCommands::Disable { .. },
            }
            | Commands::ShellLaunch { .. }
            | Commands::ShellRender { .. }
            | Commands::Update(_) => Box::pin(Config::load_user_read_only()).await?,
            _ if inspect => Box::pin(Config::load_user_read_only()).await?,
            _ => Box::pin(Config::load_or_init()).await?,
        }
    };

    warn_legacy_hooks(&config);

    if let Commands::ShellLaunch { target, args } = &cli.command {
        return shells::handle_launch_live(&config, target, args).await;
    }

    if let Commands::ShellRender {
        target,
        source_command,
    } = &cli.command
    {
        if *source_command {
            return shells::handle_source_live(&config, target).await;
        }
        return shells::handle_render_live(&config, target).await;
    }

    // Registry-only commands have no configuration input to inspect.
    if should_warn_runtime_schema(&cli.command) {
        warn_runtime_schema(&config);
    }

    update_check::maybe_notify(&config, &cli.command).await?;

    match cli.command {
        Commands::MaintenanceWorker { .. } => {
            unreachable!("maintenance worker routes before config loading")
        }
        Commands::Clear { .. } => unreachable!("legacy cleanup routes before config loading"),
        Commands::ShellRender { .. } | Commands::ShellLaunch { .. } => unreachable!(),
        Commands::Init(_) => unreachable!(),
        Commands::Completions {
            command: CompletionCommands::Install,
        } => Box::pin(shells::handle_completion_install(&config)).await,
        Commands::Completions { .. } => unreachable!(),
        Commands::State { .. } => unreachable!(),
        Commands::Theme { .. } => unreachable!(),
        Commands::Trust { command } => match command {
            TrustCommands::List { .. } | TrustCommands::Revoke { .. } => {
                unreachable!("stored grants route before initialization")
            }
            TrustCommands::Inspect { target } => cli::trust::handle_inspect(&config, &target).await,
            TrustCommands::Grant {
                target,
                yes,
                development,
            } => cli::trust::handle_grant(&config, &target, yes, development).await,
        },
        Commands::Install {
            target,
            dry_run,
            replace_managed,
            yes,
            ..
        } => handle_install_shim(&config, &target, dry_run, replace_managed, yes).await,
        Commands::Uninstall {
            target,
            force,
            dry_run,
            yes,
            ..
        } => handle_uninstall_shim_approved(&config, &target, force, dry_run, yes).await,
        Commands::App { command } => app::dispatch(&config, command).await,
        Commands::Update(cmd) => {
            handle_update(
                &config,
                cmd.target.as_deref(),
                cmd.diff,
                cmd.verbose,
                cmd.refresh_release,
                cmd.run_generators,
            )
            .await
        }
        Commands::Upgrade(cmd) => handle_config_upgrade(
            &config,
            cmd.target.as_deref(),
            cmd.verbose,
            cmd.prune_stale,
            cmd.yes,
            cmd.review_keys,
            cmd.skip_admin,
        )
        .await
        .map_err(|error| {
            if !cmd.skip_admin
                && error.chain().any(|e| {
                    let cause = e.to_string().to_ascii_lowercase();
                    ["administrator", "elevation", "sudo", "permission denied"]
                        .iter()
                        .any(|s| cause.contains(s))
                })
            {
                error.context(
                    "Run shine upgrade --skip-admin to upgrade without administrator access.",
                )
            } else {
                error
            }
        }),
        Commands::Preset { command } => preset::dispatch(&config, command).await,
        Commands::List { available, kind } => {
            if available {
                Box::pin(handle_available_list(&config, kind)).await
            } else {
                Box::pin(list::handle_list(&config)).await
            }
        }
        Commands::Info {
            target,
            diff,
            verbose,
            run_generators,
        } => {
            if let Some(item) = system_info_item(&target, verbose)? {
                if run_generators {
                    anyhow::bail!("--run-generators requires an App target");
                }
                Box::pin(sys::handle_info(&config, item, diff)).await
            } else {
                Box::pin(info::handle_info(
                    &config,
                    &target,
                    diff,
                    verbose,
                    run_generators,
                ))
                .await
            }
        }
        Commands::Self_ { command } => match command {
            SelfCommands::Uninstall { .. } => {
                unreachable!("self uninstall routes before initialization")
            }
            SelfCommands::Install { dest } => handle_self_install(config.clone(), dest).await,
            SelfCommands::Upgrade { channel } => handle_self_upgrade(&config, channel).await,
        },
        Commands::Shell { command } => shell::dispatch(&config, command).await,
        Commands::Env { command } => environment::dispatch(&config, command).await,
        Commands::Sys { command } => system::dispatch(&config, command).await,
        Commands::Ssh {
            remote_shell,
            with,
            with_secret,
            secret_broker,
            secret_broker_policy,
            allow_secret,
            trust_remote_session,
            secret_broker_inspect,
            secret_broker_enroll,
            trust_remote_metadata,
            secret_broker_update_policy,
            args,
        } => {
            ssh::handle_ssh(
                &config,
                remote_shell,
                &with,
                &with_secret,
                secret_broker,
                &secret_broker_policy,
                &allow_secret,
                trust_remote_session,
                secret_broker_inspect,
                secret_broker_enroll,
                trust_remote_metadata,
                secret_broker_update_policy.as_deref(),
                &args,
            )
            .await
        }
        Commands::Local { command } => match command {
            LocalCommands::Download(cmd) => {
                ssh::handle_local_download(
                    &cmd.source,
                    cmd.destination.as_deref(),
                    cmd.force,
                    cmd.dry_run,
                    cmd.scp,
                )
                .await
            }
            LocalCommands::Upload(cmd) => {
                ssh::handle_local_upload(
                    &cmd.source,
                    cmd.destination.as_deref(),
                    cmd.force,
                    cmd.dry_run,
                    cmd.scp,
                )
                .await
            }
            LocalCommands::Status => unreachable!("session status routes before config loading"),
        },
        Commands::Task { command } => match command {
            TaskCommands::Save {
                name,
                force,
                cwd,
                command,
            } => task::handle_save(&config, &name, force, cwd.as_deref(), command).await,
            TaskCommands::Run(cmd) => task::handle_run(&config, &cmd.name, &cmd.extra).await,
            TaskCommands::List => task::handle_list(&config).await,
            TaskCommands::Info { name } => task::handle_info(&config, &name).await,
            TaskCommands::Delete { name } => task::handle_delete(&config, &name).await,
        },
        // Top-level alias for `shine task run`; no independent semantics.
        Commands::Run(cmd) => task::handle_run(&config, &cmd.name, &cmd.extra).await,
    }
}

async fn handle_available_list(config: &Config, kind: Option<ResourceKind>) -> Result<()> {
    match kind {
        Some(ResourceKind::App) => Box::pin(apps::handle_list(config)).await,
        Some(ResourceKind::Shell) => Box::pin(shells::handle_list(config)).await,
        Some(ResourceKind::Sys) => Box::pin(sys::handle_list(config, false)).await,
        None => {
            let overlay = config::print_presets_note_and_get_overlay(config)?;
            let runtime = cli::core_runtime::for_shell_catalog(config, overlay).await?;
            shells::print_categories(runtime.shell_categories(None)?);
            println!();
            let runtime = cli::core_runtime::into_configured_catalog(config, runtime).await?;
            apps::print_categories(&runtime.app_categories(None)?);
            println!();
            sys::print_list(config, &runtime, false).await
        }
    }
}

fn system_info_item(target: &str, verbose: bool) -> Result<Option<&str>> {
    let Some(item) = target.strip_prefix("sys/") else {
        return Ok(None);
    };
    if item.is_empty() {
        bail!("system info target must not be empty; use `shine info sys/<ITEM>`");
    }
    if verbose {
        bail!("`--verbose` applies only to installed app and shell targets");
    }
    Ok(Some(item))
}

fn warn_legacy_hooks(config: &Config) {
    if config.legacy_allow_app_hooks || config.legacy_allow_sys_code {
        eprintln!(
            "Warning: allow_app_hooks/allow_sys_code are retired and ignored; review current external code with `shine trust inspect <TARGET>` and enroll it with `shine trust grant <TARGET>`."
        );
    }
}

fn warn_runtime_schema(config: &Config) {
    if let Some(warning) = state::pending_schema_warning(config.schema_version) {
        eprintln!("{}", colors::yellow_stderr(&warning));
    }
}

fn should_warn_runtime_schema(command: &Commands) -> bool {
    !command.is_recovery()
        && !matches!(
            command,
            Commands::Init(_) | Commands::Completions { .. } | Commands::State { .. }
        )
}

#[cfg(test)]
mod tests;
