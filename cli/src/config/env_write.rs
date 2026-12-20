//! Explicit, snapshot-checked single-key writes. Encryption happens outside locks.
use super::{Config, ConfigInput, EnvLayerKind};
use crate::output::escape_controls;
use anyhow::{Context, Result, bail};
use clap::Args;
use shine_core::runtime::{FileSystemHost, RealHost};
use std::path::{Path, PathBuf};

#[derive(Args, Clone, Debug, Default)]
pub struct EnvWriteOptions {
    /// Write to global configuration, even inside a project
    #[arg(long, conflicts_with_all = ["project", "overlay"])]
    pub global: bool,
    /// Write to the nearest existing project; never create a project
    #[arg(long, conflicts_with = "overlay")]
    pub project: bool,
    /// Write to the active manual overlay (managed mirrors are read-only)
    #[arg(long)]
    pub overlay: bool,
    /// Use shine.env.toml in the selected scope instead of [env]
    #[arg(long)]
    pub env_file: bool,
    /// Retired: use an explicit scope and file option
    #[arg(long, hide = true)]
    pub force: bool,
}

impl EnvWriteOptions {
    pub(crate) async fn load_config(&self) -> Result<Config> {
        // Retired --force diagnoses the former write target across all layers.
        if (self.global || self.overlay) && !self.force {
            Config::load_user_read_only().await
        } else {
            Config::load_read_only().await
        }
    }

    fn explicit(&self) -> bool {
        self.global || self.project || self.overlay || self.env_file
    }
}

#[derive(Debug)]
enum WriteScope {
    User,
    Current {
        cwd: PathBuf,
        project: Option<PathBuf>,
    },
}

impl WriteScope {
    fn verify(&self) -> Result<()> {
        if let Self::Current { cwd, project } = self
            && (std::env::current_dir()? != *cwd
                || super::find_project_config(cwd)?.map(|p| p.path) != *project)
        {
            bail!("configuration context changed; retry the command");
        }
        Ok(())
    }
}

#[derive(Debug)]
pub struct EnvWritePlan {
    pub kind: EnvLayerKind,
    pub target: ConfigInput,
    output: ConfigTarget,
    inputs: Vec<ConfigInput>,
    scope: WriteScope,
    context: Vec<Option<std::ffi::OsString>>,
    overlay_exists: bool,
    key: String,
    delete: bool,
}

fn context() -> Vec<Option<std::ffi::OsString>> {
    [
        "SHINE_CONFIG_DIR",
        "SHINE_PRESETS",
        "HOME",
        "SUDO_USER",
        "USERPROFILE",
        "APPDATA",
        "LOCALAPPDATA",
        "HOMEDRIVE",
        "HOMEPATH",
    ]
    .iter()
    .map(std::env::var_os)
    .collect()
}

fn lock_name(path: &Path) -> Result<std::ffi::OsString> {
    let name = path.file_name().context("write target has no filename")?;
    let mut lock = std::ffi::OsString::from(".");
    lock.push(name);
    lock.push(".shine.lock");
    Ok(lock)
}

#[derive(Debug, Clone)]
pub(crate) struct ConfigTarget(crate::persist::OutputPath);

impl ConfigTarget {
    pub(crate) fn new(state: &Path, path: &Path) -> Result<Self> {
        if path != state.join(super::GLOBAL_CONFIG_FILE) {
            return Self::env_target(state, path);
        }
        Self::checked(crate::persist::OutputPath::new(state, path)?)
    }

    pub(super) fn env_target(state: &Path, path: &Path) -> Result<Self> {
        let output = if path == state.join(super::PROJECT_ENV_FILE) {
            crate::persist::OutputPath::new(state, path)?
        } else {
            crate::persist::external_output(state, path)?
        };
        Self::checked(output)
    }

    fn checked(output: crate::persist::OutputPath) -> Result<Self> {
        let target = Self(output);
        target.check_lock()?;
        Ok(target)
    }

    fn check_lock(&self) -> Result<PathBuf> {
        let path = &self.0.resolved;
        let lock = path.with_file_name(lock_name(path)?);
        crate::persist::check_lock_file(&lock, "configuration")?;
        Ok(lock)
    }

    pub(crate) fn verify(&self) -> Result<()> {
        self.0.verify()?;
        self.check_lock()?;
        Ok(())
    }

    pub(crate) async fn lock(&self) -> Result<shine_core::runtime::PrivilegedOperationGuard> {
        self.0.verify()?;
        let guard = RealHost.acquire_operation_lock(&self.check_lock()?).await?;
        self.verify()?;
        Ok(guard)
    }

    pub(crate) async fn lock_tracked(
        &self,
        held: &shine_core::runtime::HeldLocks,
    ) -> Result<shine_core::runtime::PrivilegedOperationGuard> {
        self.0.verify()?;
        let guard = held.acquire(&RealHost, &self.check_lock()?).await?;
        self.verify()?;
        Ok(guard)
    }

    pub(crate) async fn write(&self, contents: Vec<u8>, replace: bool) -> Result<()> {
        let target = self.clone();
        crate::persist::write_checked(&self.0.resolved, contents, replace, true, move || {
            target.verify()
        })
        .await
    }
}

#[cfg(test)]
pub(crate) async fn lock_target(
    path: &Path,
) -> Result<shine_core::runtime::PrivilegedOperationGuard> {
    let parent = path.parent().context("write target has no parent")?;
    tokio::fs::create_dir_all(parent).await?;
    // Canonical parent makes directory aliases share the same persistent OS lock.
    let parent = tokio::fs::canonicalize(parent).await?;
    RealHost
        .acquire_operation_lock(&parent.join(lock_name(path)?))
        .await
}

impl EnvWritePlan {
    pub async fn prepare(
        config: &Config,
        key: &str,
        options: &EnvWriteOptions,
        delete: bool,
    ) -> Result<Self> {
        if [options.global, options.project, options.overlay]
            .into_iter()
            .filter(|v| *v)
            .count()
            > 1
        {
            bail!("--global, --project and --overlay are mutually exclusive");
        }
        let kind = if options.overlay {
            EnvLayerKind::Overlay
        } else if options.global {
            if options.env_file {
                EnvLayerKind::GlobalEnv
            } else {
                EnvLayerKind::GlobalConfig
            }
        } else if options.project || config.is_project_config() {
            if !config.is_project_config() {
                bail!("--project requires an existing shine.config.toml; no project was created");
            }
            if options.env_file {
                EnvLayerKind::ProjectEnv
            } else {
                EnvLayerKind::ProjectConfig
            }
        } else if options.env_file {
            EnvLayerKind::GlobalEnv
        } else {
            EnvLayerKind::GlobalConfig
        };
        let path = match kind {
            EnvLayerKind::GlobalConfig => config.global_config_path(),
            EnvLayerKind::GlobalEnv => config.shine_dir().join(super::PROJECT_ENV_FILE),
            EnvLayerKind::ProjectConfig => config.config_path().to_path_buf(),
            EnvLayerKind::ProjectEnv => {
                config.config_path().with_file_name(super::PROJECT_ENV_FILE)
            }
            EnvLayerKind::Overlay => {
                if config.presets_overlay_dir_override.is_none() {
                    bail!(
                        "--overlay requires a manual overlay; managed mirrors are read-only. Edit upstream, link a manual directory, or use --global --env-file"
                    );
                }
                let overlay = config
                    .active_presets_overlay_dir()
                    .context("no active overlay")?;
                overlay.join(super::PROJECT_ENV_FILE)
            }
            EnvLayerKind::Builtin => unreachable!(),
        };
        let flags = match kind {
            EnvLayerKind::Overlay => "--overlay",
            EnvLayerKind::GlobalEnv => "--global --env-file",
            EnvLayerKind::ProjectEnv => "--project --env-file",
            EnvLayerKind::GlobalConfig => "--global",
            _ => "--project",
        };
        let display_key = escape_controls(key);
        let example = |flags: &str| {
            if key.chars().any(char::is_control) {
                return "use the original storage key (control characters; copyable command omitted)".to_string();
            }
            let operand = crate::shell_quote::command_positionals(&[key]);
            if delete {
                format!("shine env delete {flags} {operand}")
            } else {
                format!("shine env set {flags} {operand} <VALUE>")
            }
        };
        if options.force {
            // Diagnose the file the retired redirection would have written.
            // This never computes an old effective value or changes runtime ordering.
            let former = [
                EnvLayerKind::ProjectEnv,
                EnvLayerKind::Overlay,
                EnvLayerKind::GlobalEnv,
            ]
            .into_iter()
            .find_map(|kind| {
                config
                    .env_layers
                    .iter()
                    .find(|layer| layer.kind == kind && layer.values.contains_key(key))
            })
            .or_else(|| {
                config.env_layers.iter().find(|layer| {
                    layer.kind
                        == if config.is_project_config() {
                            EnvLayerKind::ProjectConfig
                        } else {
                            EnvLayerKind::GlobalConfig
                        }
                })
            });
            let former_kind = former.map(|layer| layer.kind).unwrap_or(kind);
            let former_path = former
                .and_then(|layer| layer.path.as_deref())
                .unwrap_or(&path);
            if former_kind == EnvLayerKind::Overlay && config.presets_overlay_dir_override.is_none()
            {
                bail!(
                    "--force is retired; former target {} is a managed mirror and cannot be written. Edit upstream, use a manual --overlay, or select --global --env-file; nothing was written",
                    escape_controls(&former_path.display().to_string())
                );
            }
            let flags = match former_kind {
                EnvLayerKind::Overlay => "--overlay",
                EnvLayerKind::GlobalEnv => "--global --env-file",
                EnvLayerKind::ProjectEnv => "--project --env-file",
                EnvLayerKind::GlobalConfig => "--global",
                EnvLayerKind::ProjectConfig => "--project",
                EnvLayerKind::Builtin => flags,
            };
            let encryption = if key.chars().any(char::is_control) {
                "shine env secret encrypt with --set and the original storage key (copyable command omitted)".to_string()
            } else {
                format!(
                    "shine env secret encrypt --set={}",
                    crate::shell_quote::command_arg(key)
                )
            };
            bail!(
                "--force is retired; nothing was written. Former target: {}. Replace --force with {flags} for storage key {display_key}. Alternative: `{}`; for encryption use `{encryption}` with the same target options",
                escape_controls(&former_path.display().to_string()),
                example(flags)
            );
        }
        if !options.explicit()
            && let Some(winner) = config.env_value_layer(key)
            && winner.kind > kind
        {
            let winner_flags = match winner.kind {
                EnvLayerKind::ProjectEnv => "--project --env-file",
                EnvLayerKind::GlobalEnv => "--global --env-file",
                EnvLayerKind::ProjectConfig => "--project",
                _ => "--overlay",
            };
            bail!(
                "{display_key} in {} would be shadowed by {} at {}. Choose the target explicitly: add {flags} to maintain this layer, or {winner_flags} to modify the effective layer; nothing was written.\nAlternative: `{}` or `{}`",
                escape_controls(&path.display().to_string()),
                winner.kind.label(),
                escape_controls(&winner.path.as_ref().unwrap().display().to_string()),
                example(flags),
                example(winner_flags)
            );
        }
        let output = ConfigTarget::new(config.shine_dir(), &path)?;
        let overlay_exists = config
            .env_layers
            .iter()
            .any(|layer| layer.kind == EnvLayerKind::Overlay);
        anyhow::ensure!(
            config.checked_presets_overlay_dir()?.is_some() == overlay_exists,
            "configuration context changed; retry the command"
        );
        for input in &config.config_inputs {
            input.verify().await?;
        }
        let target = ConfigInput::capture(&path).await?;
        if let Ok(metadata) = tokio::fs::metadata(&path).await
            && metadata.permissions().readonly()
        {
            bail!(
                "{} is not writable",
                escape_controls(&path.display().to_string())
            );
        }
        let mut parent = path.parent();
        while let Some(directory) = parent {
            match tokio::fs::metadata(directory).await {
                Ok(metadata) => {
                    if !metadata.is_dir() || (cfg!(unix) && metadata.permissions().readonly()) {
                        bail!(
                            "{} is not a writable directory",
                            escape_controls(&directory.display().to_string())
                        );
                    }
                    break;
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    parent = directory.parent()
                }
                Err(error) => return Err(error).context("checking target directory"),
            }
        }
        let table: toml::Table = target
            .contents
            .as_deref()
            .map(|contents| toml::from_str(contents).map_err(super::config_parse_error))
            .transpose()
            .with_context(|| format!("parsing {}", escape_controls(&path.display().to_string())))?
            .unwrap_or_default();
        let entries = if kind.is_config() {
            table.get("env").and_then(toml::Value::as_table)
        } else {
            Some(&table)
        };
        if delete && !entries.is_some_and(|table| table.contains_key(key)) {
            bail!(
                "{display_key} has no local entry in {}; nothing was deleted",
                escape_controls(&path.display().to_string())
            );
        }
        let scope = if options.global || options.overlay {
            anyhow::ensure!(
                !config.is_project_config(),
                "user writes require user configuration"
            );
            WriteScope::User
        } else {
            WriteScope::Current {
                cwd: std::env::current_dir()?,
                project: config
                    .is_project_config()
                    .then(|| config.config_path().to_owned()),
            }
        };
        scope.verify()?;
        Ok(Self {
            kind,
            target,
            output,
            inputs: config.config_inputs.clone(),
            scope,
            context: context(),
            overlay_exists,
            key: key.to_string(),
            delete,
        })
    }

    pub(crate) fn user_only(&self) -> bool {
        matches!(self.scope, WriteScope::User)
    }

    pub(crate) async fn reload(&self) -> Result<Config> {
        self.scope.verify()?;
        let current = if self.user_only() {
            Config::load_user_read_only().await?
        } else {
            Config::load_read_only().await?
        };
        anyhow::ensure!(
            current
                .env_layers
                .iter()
                .any(|layer| layer.kind == self.kind
                    && layer.path.as_ref() == Some(&self.target.path))
                && current
                    .config_inputs
                    .iter()
                    .any(|input| input.path == self.target.path && input.contents.is_some()),
            "saved environment target changed or disappeared"
        );
        Ok(current)
    }

    pub async fn commit(&self, config: &Config, key: &str, value: Option<&str>) -> Result<()> {
        if key != self.key || value.is_none() != self.delete {
            bail!("env write request differs from preflight; retry the command");
        }
        let _guard = self.output.lock().await?;
        self.scope.verify()?;
        if context() != self.context
            || config.checked_presets_overlay_dir()?.is_some() != self.overlay_exists
        {
            bail!("configuration context changed; retry the command");
        }
        for input in &self.inputs {
            input.verify().await?;
        }
        self.target.verify().await?;
        let existing = self.target.contents.as_deref().unwrap_or_default();
        let mut doc: toml_edit::DocumentMut = existing
            .parse()
            .map_err(super::config_parse_error)
            .context("parsing env write target")?;
        if self.kind == EnvLayerKind::GlobalConfig && self.target.contents.is_none() {
            doc["schema_version"] =
                toml_edit::value(i64::from(super::CURRENT_RUNTIME_SCHEMA_VERSION));
        }
        let table = if self.kind.is_config() {
            if !doc.contains_key("env") {
                doc["env"] = toml_edit::Item::Table(toml_edit::Table::new());
            }
            doc["env"]
                .as_table_like_mut()
                .context("[env] must be a table")?
        } else {
            doc.as_table_mut() as &mut dyn toml_edit::TableLike
        };
        match value {
            None => {
                table.remove(key);
            }
            Some(value) => {
                if let Some(entry) = table
                    .get_mut(key)
                    .and_then(toml_edit::Item::as_table_like_mut)
                {
                    entry.insert("value", toml_edit::value(value));
                } else {
                    table.insert(key, toml_edit::value(value));
                }
            }
        }
        self.output.write(doc.to_string().into_bytes(), true).await
    }
}
