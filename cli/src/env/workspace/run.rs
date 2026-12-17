//! Run for workspace environments.
use super::{
    BTreeMap, Config, Context, OsString, Path, Result, SensitiveValues, Zeroize, bail, cache_path,
    capture_sources, command_builder, compile_captured_sources, find_workspace_optional,
    finish_command_status, local_cache, merge_broker_values, parse_workspace, preflight_sources,
    read_valid_cache, resolve_seal_encryption, resolve_sources, secret, snapshot_for_broker,
    snapshot_input_hash, validate_mode, write_cache,
};
use crate::env::{StoredValue, parse_env_specs, stored_value_from_map};

#[allow(clippy::too_many_arguments)] // Command handler keeps independent Clap options explicit.
pub async fn handle_run(
    config: &Config,
    workspace_arg: Option<&Path>,
    mode_arg: Option<&str>,
    no_workspace: bool,
    with: &[String],
    secret_broker: bool,
    broker_secrets: &[String],
    command: &[OsString],
) -> Result<()> {
    // Old ordinary launchers and an identical manual invocation have the same argv.
    let bun_paths = if no_workspace
        && !secret_broker
        && !with.is_empty()
        && command.len() >= 3
        && command[0] == "bun"
        && (command[1] == "--no-install" || command[1] == "--install=fallback")
    {
        check_declared_bun(config, with)?;
        let installation = crate::lifecycle_plan::RuntimeDirectory::capture(
            config.shine_dir(),
            Default::default(),
        )?;
        Some(crate::env::live_bun::BunLaunchPaths::capture(
            installation,
            Path::new(&command[2]),
        )?)
    } else {
        None
    };
    let selected = select_explicit_values(config, with)?;
    review_explicit_identities(config, &selected)?;
    if !secret_broker && !broker_secrets.is_empty() {
        bail!("--secret requires --secret-broker");
    }
    if secret_broker {
        let explicit = materialize_explicit_values(config, selected).await?;
        let argv = broker_command_argv(command)?;
        if no_workspace {
            if broker_secrets.is_empty() {
                bail!("--no-workspace --secret-broker requires at least one --secret");
            }
            let values = crate::ssh::request_direct_secrets(broker_secrets, &argv).await?;
            return run_command(
                command,
                SensitiveValues::default(),
                false,
                merge_explicit(explicit, values)?,
            )
            .await;
        }
        if !broker_secrets.is_empty() {
            bail!(
                "workspace broker requests derive release keys from policy; do not pass --secret"
            );
        }
        let mode = mode_arg.context("workspace --secret-broker requires --mode")?;
        let snapshot = snapshot_for_broker(workspace_arg, mode).await?;
        let secrets = crate::ssh::request_workspace_secrets(snapshot.clone(), &argv).await?;
        let values = merge_broker_values(&snapshot, secrets)?;
        return run_command(command, values, snapshot.override_process_env, explicit).await;
    }
    // `--no-workspace` disables discovery entirely: only explicit `--with` values
    // and the inherited process environment reach the command. Generated Bun
    // launchers rely on this so a nearby shine.workspace.toml can never hijack them.
    let workspace_path = if no_workspace {
        None
    } else {
        find_workspace_optional(workspace_arg)?
    };
    let (values, override_process_env) = if let Some(workspace_path) = workspace_path {
        load_run_values(config, &workspace_path, mode_arg, false).await?
    } else {
        if !no_workspace && selected.is_empty() {
            bail!("shine.workspace.toml was not found; pass --workspace or --no-workspace");
        }
        if mode_arg.is_some() {
            bail!("--mode requires a shine.workspace.toml");
        }
        (SensitiveValues::default(), false)
    };

    let explicit = materialize_explicit_values(config, selected).await?;
    // Resolving declared values can wait for decryption. The script path
    // must still belong to the same installation when Bun starts.
    if let Some(paths) = bun_paths {
        paths.verify()?;
    }
    run_command(command, values, override_process_env, explicit).await
}

pub(super) async fn load_run_values(
    config: &Config,
    workspace_path: &Path,
    mode_arg: Option<&str>,
    allow_file_only: bool,
) -> Result<(SensitiveValues, bool)> {
    let local_config = local_cache::load_config(config, workspace_path).await?;
    let config = &local_config;
    load_run_values_effective(config, workspace_path, mode_arg, allow_file_only).await
}

pub(super) async fn load_run_values_effective(
    config: &Config,
    workspace_path: &Path,
    mode_arg: Option<&str>,
    allow_file_only: bool,
) -> Result<(SensitiveValues, bool)> {
    let workspace_bytes = tokio::fs::read_to_string(workspace_path).await?;
    let workspace = parse_workspace(workspace_path, &workspace_bytes)?;
    let mode = mode_arg
        .or(workspace.env.default_mode.as_deref())
        .context("environment mode is required; pass --mode or set env.default_mode")?;
    validate_mode(mode)?;
    if workspace.env.files.is_empty() {
        if allow_file_only {
            return Ok((
                SensitiveValues::default(),
                workspace.env.override_process_env,
            ));
        }
        bail!("file-only workspace requires --file-group");
    }
    let sources = resolve_sources(workspace_path, &workspace.env.files, mode)?;
    let captured = capture_sources(&sources).await?;
    let input_hash = snapshot_input_hash(workspace_path, &workspace_bytes, mode, &captured);
    let hybrid = preflight_sources(config, &workspace.env.encryption, &captured)?;
    let values = if hybrid {
        local_cache::compile(
            config,
            workspace_path,
            mode,
            &input_hash,
            &workspace.env.encryption,
            &captured,
        )
        .await?
    } else {
        let encryption =
            resolve_seal_encryption(None, &[], Some(&workspace.env.encryption), config)?;
        let cache_path = cache_path(workspace_path, mode)?;
        match read_valid_cache(&cache_path, mode, &input_hash, config).await {
            Ok(Some(values)) => values,
            Ok(None) => {
                let values = compile_captured_sources(&captured, config).await?;
                if let Some(encryption) = &encryption
                    && let Err(error) = write_cache(
                        config.shine_dir(),
                        &cache_path,
                        workspace_path,
                        mode,
                        &input_hash,
                        &values,
                        encryption,
                    )
                    .await
                {
                    eprintln!(
                        "Warning: could not update environment cache: {}",
                        crate::output::escape_controls(&format!("{error:#}"))
                    );
                }
                values
            }
            Err(error) if Config::is_identity_selection_error(&error) => return Err(error),
            Err(error) => {
                eprintln!(
                    "Warning: ignoring unreadable environment cache: {}",
                    crate::output::escape_controls(&format!("{error:#}"))
                );
                compile_captured_sources(&captured, config).await?
            }
        }
    };
    Ok((values, workspace.env.override_process_env))
}

pub(super) fn broker_command_argv(command: &[OsString]) -> Result<Vec<String>> {
    command
        .iter()
        .map(|arg| {
            arg.to_str()
                .map(str::to_string)
                .context("secret broker command arguments must be valid UTF-8")
        })
        .collect()
}

pub(super) fn merge_explicit(
    mut explicit: SensitiveValues,
    broker: BTreeMap<String, String>,
) -> Result<SensitiveValues> {
    for (key, mut value) in SensitiveValues::from(broker) {
        if explicit.contains_key(&key) {
            value.zeroize();
            bail!("broker target {key} conflicts with an explicit --with target");
        }
        explicit.insert(key, value);
    }
    Ok(explicit)
}

pub(in crate::env) fn check_declared_bun(config: &Config, specs: &[String]) -> Result<()> {
    use crate::config::EnvLayerKind::{ProjectConfig, ProjectEnv};
    let parsed = parse_env_specs(specs)?;
    shine_core::env::validate_shell_env_targets(
        &parsed,
        shine_core::runtime::RuntimePlatform::current(),
    )?;
    if config.legacy_project.overlay {
        for spec in parsed {
            let encrypted = crate::env::secret_key(&spec.source);
            let winner = config
                .env_value_layer(&encrypted)
                .or_else(|| config.env_value_layer(&spec.source));
            anyhow::ensure!(
                winner.is_some_and(|layer| matches!(layer.kind, ProjectConfig | ProjectEnv)),
                "legacy project overlay may change the source of a declared Bun value; review the project value and its _SECRET counterpart before migration"
            );
        }
    }
    Ok(())
}

pub(in crate::env) async fn resolve_explicit_values(
    config: &Config,
    specs: &[String],
) -> Result<SensitiveValues> {
    let selected = select_explicit_values(config, specs)?;
    review_explicit_identities(config, &selected)?;
    materialize_explicit_values(config, selected).await
}

pub(super) fn review_explicit_identities(
    config: &Config,
    selected: &[(String, StoredValue<'_>)],
) -> Result<()> {
    secret::review_identities(
        config,
        selected.iter().filter_map(|(_, stored)| match stored {
            StoredValue::Secret { value, .. } => Some(*value),
            StoredValue::Plaintext(_) => None,
        }),
    )
}

pub(super) fn select_explicit_values<'a>(
    config: &'a Config,
    specs: &[String],
) -> Result<Vec<(String, StoredValue<'a>)>> {
    parse_env_specs(specs)?
        .into_iter()
        .map(|spec| {
            Ok((
                spec.target,
                stored_value_from_map(&config.env, &spec.source)?,
            ))
        })
        .collect()
}

pub(super) async fn materialize_explicit_values(
    config: &Config,
    selected: Vec<(String, StoredValue<'_>)>,
) -> Result<SensitiveValues> {
    let mut values = SensitiveValues::default();
    // Point later aliases at the first target. SensitiveValues owns all decrypted copies.
    let mut first_target_by_secret = BTreeMap::<String, String>::new();
    for (target, stored) in selected {
        let value = match stored {
            StoredValue::Secret {
                key: secret_key,
                value: ciphertext,
            } => {
                if let Some(first_target) = first_target_by_secret.get(&secret_key) {
                    values[first_target].clone()
                } else {
                    let value = secret::decrypt_with_config(ciphertext, config)
                        .await
                        .with_context(|| format!("decrypting {secret_key}"))?;
                    first_target_by_secret.insert(secret_key, target.clone());
                    value
                }
            }
            StoredValue::Plaintext(value) => value.to_string(),
        };
        values.insert(target, value);
    }
    Ok(values)
}

pub(super) async fn run_command(
    command: &[OsString],
    values: SensitiveValues,
    override_process_env: bool,
    explicit: SensitiveValues,
) -> Result<()> {
    let status = command_status(command, &values, override_process_env, &explicit).await;
    drop(values);
    drop(explicit);
    finish_command_status(status?)
}

pub(super) async fn command_status(
    command: &[OsString],
    values: &BTreeMap<String, String>,
    override_process_env: bool,
    explicit: &BTreeMap<String, String>,
) -> Result<std::process::ExitStatus> {
    command_builder(command, values, override_process_env, explicit)?
        .status()
        .await
        .with_context(|| format!("running {}", command[0].to_string_lossy()))
}
