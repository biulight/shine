//! Env command dispatch.
use super::*;
use crate::commands::EnvWorkspaceExportFormat;
use anyhow::Context;

async fn execute_proxy(
    config: &Config,
    legacy_target: Option<&std::path::Path>,
    invocation: &[std::ffi::OsString],
) -> Result<()> {
    let (name, args) = invocation.split_first().context("missing proxy command")?;
    let command = name.to_str().context("proxy command name must be UTF-8")?;
    env::proxy::exec(config, legacy_target, command, args, |loaded| {
        warn_legacy_hooks(loaded);
        warn_runtime_schema(loaded);
    })
    .await
}

pub(super) async fn dispatch(config: &Config, command: EnvCommands) -> Result<()> {
    match command {
        EnvCommands::List { .. }
        | EnvCommands::Set { .. }
        | EnvCommands::Delete { .. }
        | EnvCommands::Explain { .. }
        | EnvCommands::Get { .. } => {
            unreachable!("env inspection and edits route before config loading")
        }
        EnvCommands::Run(cmd) => {
            if !cmd.file_groups.is_empty() {
                return env::workspace::file_groups::handle_run(config, &cmd).await;
            }
            anyhow::ensure!(!cmd.dry_run, "--dry-run requires --file-group");
            env::workspace::handle_run(
                config,
                cmd.workspace.as_deref(),
                cmd.mode.as_deref(),
                cmd.no_workspace,
                &cmd.with,
                cmd.secret_broker,
                &cmd.secret,
                &cmd.command,
            )
            .await
        }
        EnvCommands::Workspace(cmd) => match cmd.command {
            EnvWorkspaceSubcommand::Init(_) => {
                unreachable!("dotenv import routes before config loading")
            }
            EnvWorkspaceSubcommand::Export(cmd) => {
                if cmd.format == EnvWorkspaceExportFormat::Files {
                    return env::workspace::file_groups::handle_export(config, &cmd).await;
                }
                env::workspace::handle_export(
                    config,
                    cmd.format,
                    cmd.workspace.as_deref(),
                    &cmd.mode,
                    cmd.output
                        .as_deref()
                        .context("dotenv export requires --output")?,
                    cmd.include_secrets,
                    cmd.force,
                    cmd.dry_run,
                )
                .await
            }
        },
        EnvCommands::Broker(cmd) => match cmd.command {
            EnvBrokerSubcommand::Describe {
                file_groups,
                app,
                operation,
                workspace,
                mode,
                release,
                release_all_declared,
                command,
            } => {
                if !file_groups.is_empty() {
                    return crate::ssh::file_broker::describe(
                        config,
                        workspace.as_deref(),
                        &mode,
                        &file_groups,
                        app.as_deref(),
                        operation.as_deref(),
                    )
                    .await;
                }
                env::broker::handle_describe(
                    workspace.as_deref(),
                    &mode,
                    &release,
                    release_all_declared,
                    &command,
                )
                .await
            }
            EnvBrokerSubcommand::Policy(cmd) => match cmd.command {
                EnvBrokerPolicySubcommand::Add(input) => {
                    if !input.file_groups.is_empty() {
                        return crate::ssh::file_broker::save_policy(config, &input, false).await;
                    }
                    env::broker::handle_policy_add(
                        config,
                        &input.name,
                        &input.ssh_target,
                        &input.project,
                        &input.workspace,
                        input.remote_workspace.as_deref(),
                        &input.mode,
                        &input.release,
                        input.release_all_declared,
                        &input.command,
                    )
                    .await
                }
                EnvBrokerPolicySubcommand::Update(input) => {
                    if !input.file_groups.is_empty() {
                        return crate::ssh::file_broker::save_policy(config, &input, true).await;
                    }
                    env::broker::handle_policy_update(
                        config,
                        &input.name,
                        &input.ssh_target,
                        &input.project,
                        &input.workspace,
                        input.remote_workspace.as_deref(),
                        &input.mode,
                        &input.release,
                        input.release_all_declared,
                        &input.command,
                    )
                    .await
                }
                EnvBrokerPolicySubcommand::Diff {
                    file_groups,
                    app,
                    operation,
                    name,
                    workspace,
                    mode,
                    release,
                    release_all_declared,
                    command,
                } => {
                    if !file_groups.is_empty() {
                        return crate::ssh::file_broker::diff_policy(
                            config,
                            &name,
                            &workspace,
                            &mode,
                            &file_groups,
                            app.as_deref(),
                            operation.as_deref(),
                        )
                        .await;
                    }
                    env::broker::handle_policy_diff(
                        config,
                        &name,
                        &workspace,
                        &mode,
                        &release,
                        release_all_declared,
                        &command,
                    )
                    .await
                }
                EnvBrokerPolicySubcommand::List => env::broker::handle_policy_list(config).await,
                EnvBrokerPolicySubcommand::Info { name } => {
                    env::broker::handle_policy_info(config, &name).await
                }
                EnvBrokerPolicySubcommand::Remove { name } => {
                    env::broker::handle_policy_remove(config, &name).await
                }
            },
        },
        EnvCommands::Proxy(cmd) => match cmd.command {
            EnvProxySubcommand::Install {
                command,
                with,
                source,
                expect_target,
            } => {
                env::proxy::install(config, &command, &with, source, expect_target.as_deref()).await
            }
            EnvProxySubcommand::List => env::proxy::list(config).await,
            EnvProxySubcommand::Uninstall { command } => {
                env::proxy::uninstall(config, &command).await
            }
            EnvProxySubcommand::Enable { command, project } => {
                env::proxy::set_enabled(config, &command, true, project).await
            }
            EnvProxySubcommand::Disable { command, project } => {
                env::proxy::set_enabled(config, &command, false, project).await
            }
            EnvProxySubcommand::Exec(cmd) => {
                execute_proxy(config, Some(&cmd.target), &cmd.invocation).await
            }
            EnvProxySubcommand::Launch { invocation, .. } => {
                execute_proxy(config, None, &invocation).await
            }
        },
        EnvCommands::Secret(cmd) => match cmd.command {
            EnvSecretSubcommand::Decrypt { key } => {
                env::commands::handle_decrypt(config, &key).await
            }
            EnvSecretSubcommand::Export { key, alias } => {
                env::commands::handle_export(config, &key, alias.as_deref()).await
            }
            EnvSecretSubcommand::Encrypt(_) => {
                unreachable!("encryption loads its selected scope before dispatch")
            }
            EnvSecretSubcommand::Seal(cmd) => {
                if !cmd.file_groups.is_empty() {
                    return env::workspace::file_groups::handle_seal(config, &cmd).await;
                }
                anyhow::ensure!(
                    !cmd.dry_run && cmd.mode.is_none() && !cmd.remove_plaintext,
                    "--dry-run, --mode and --remove-plaintext require --file-group"
                );
                env::workspace::handle_seal(
                    config,
                    cmd.workspace.as_deref(),
                    cmd.file.as_deref(),
                    cmd.backend.as_deref(),
                    &cmd.recipients,
                )
                .await
            }
            EnvSecretSubcommand::Identity(cmd) => match cmd.command {
                EnvIdentitySubcommand::Init {
                    touch_id,
                    phone,
                    recipient_type,
                    label,
                    transport,
                    adb_serial,
                    access_control,
                    output,
                    force,
                } => {
                    if phone {
                        env::identity::handle_phone_identity_init(
                            config,
                            recipient_type.unwrap_or_default(),
                            label.as_deref(),
                            transport.unwrap_or_default().as_str(),
                            adb_serial.as_deref(),
                        )
                        .await
                    } else {
                        env::identity::handle_identity_init(
                            config,
                            touch_id,
                            access_control.as_deref(),
                            output.as_deref(),
                            force,
                        )
                        .await
                    }
                }
                EnvIdentitySubcommand::List => env::identity::handle_identity_list(config).await,
            },
        },
    }
}
