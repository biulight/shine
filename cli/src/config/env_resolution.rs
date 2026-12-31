//! One deterministic resolver for every env consumer. Raw layers never serialize.
use crate::output::escape_controls;
use anyhow::{Context, Result, bail};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

use super::{Config, EnvOverrideKind, EnvOverrideSource, default_env_map};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum EnvLayerKind {
    Builtin,
    Overlay,
    GlobalConfig,
    GlobalEnv,
    ProjectConfig,
    ProjectEnv,
}

impl EnvLayerKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Builtin => "builtin",
            Self::Overlay => "overlay",
            Self::GlobalConfig => "global config",
            Self::GlobalEnv => "global env file",
            Self::ProjectConfig => "project config",
            Self::ProjectEnv => "project env file",
        }
    }
    pub fn is_config(self) -> bool {
        matches!(self, Self::GlobalConfig | Self::ProjectConfig)
    }
    pub(crate) fn is_project(self) -> bool {
        matches!(self, Self::ProjectConfig | Self::ProjectEnv)
    }
}

#[derive(Clone, Debug)]
pub struct EnvLayer {
    pub kind: EnvLayerKind,
    pub path: Option<PathBuf>,
    pub values: BTreeMap<String, String>,
    pub descriptions: BTreeMap<String, String>,
}

/// Private preimage; never include file contents in diagnostics or public DTOs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConfigInput {
    pub path: PathBuf,
    pub contents: Option<String>,
}

impl ConfigInput {
    /// Only an absent entry permits discovery to continue to a lower-priority layer.
    pub(crate) fn is_present(path: &Path) -> Result<bool> {
        match std::fs::symlink_metadata(path) {
            Ok(meta) if !meta.is_file() || meta.file_type().is_symlink() => bail!(
                "{} must be a regular file, not a symlink or special file",
                escape_controls(&path.display().to_string())
            ),
            Ok(_) => Ok(true),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Err(e) => Err(e).with_context(|| {
                format!("checking {}", escape_controls(&path.display().to_string()))
            }),
        }
    }

    pub async fn capture(path: &Path) -> Result<Self> {
        let path = path.to_owned();
        tokio::task::spawn_blocking(move || Self::capture_sync(&path)).await?
    }

    // Dynamic completion runs before Tokio starts.
    pub(crate) fn capture_sync(read_path: &Path) -> Result<Self> {
        let contents = if Self::is_present(read_path)? {
            use std::io::Read;
            let mut options = std::fs::OpenOptions::new();
            options.read(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
            }
            #[cfg(windows)]
            {
                use std::os::windows::fs::OpenOptionsExt;
                // Inspect the link itself if an editor swaps it after metadata checking.
                options.custom_flags(0x0020_0000); // FILE_FLAG_OPEN_REPARSE_POINT
            }
            let mut file = options.open(read_path).with_context(|| {
                format!(
                    "opening {}",
                    escape_controls(&read_path.display().to_string())
                )
            })?;
            let metadata = file.metadata()?;
            if !metadata.is_file() || metadata.file_type().is_symlink() {
                bail!(
                    "{} must be a regular file",
                    escape_controls(&read_path.display().to_string())
                );
            }
            let mut contents = String::new();
            file.read_to_string(&mut contents).with_context(|| {
                format!(
                    "reading {}",
                    escape_controls(&read_path.display().to_string())
                )
            })?;
            Some(contents)
        } else {
            None
        };
        Ok(Self {
            path: read_path.to_path_buf(),
            contents,
        })
    }

    pub async fn verify(&self) -> Result<()> {
        self.compare(&Self::capture(&self.path).await?)
    }

    pub(crate) fn verify_sync(&self) -> Result<()> {
        self.compare(&Self::capture_sync(&self.path)?)
    }

    fn compare(&self, other: &Self) -> Result<()> {
        if self != other {
            bail!(
                "configuration changed at {}; retry the command",
                escape_controls(&self.path.display().to_string())
            );
        }
        Ok(())
    }
}

fn project_paths(config: &Path) -> [(EnvLayerKind, PathBuf); 2] {
    [
        (EnvLayerKind::ProjectConfig, config.to_owned()),
        (
            EnvLayerKind::ProjectEnv,
            config.with_file_name(super::PROJECT_ENV_FILE),
        ),
    ]
}

impl Config {
    pub(crate) async fn resolve_env_layers(&mut self) -> Result<()> {
        let project = self.is_project_config().then(|| self.config_path());
        let (layers, inputs) = self.capture_env_layers(project).await?;
        self.env_layers = layers;
        self.config_inputs = inputs;
        self.merge_env_layers();
        Ok(())
    }

    pub(crate) async fn capture_user_env(&self) -> Result<(Vec<EnvLayer>, Vec<ConfigInput>)> {
        self.capture_env_layers(None).await
    }

    /// Compare local origin and selector/commit evidence without spawning Git
    /// under launch locks. Only a present managed Env file needs a binding.
    pub(crate) fn managed_env_binding(&self) -> Result<Option<shine_core::plan::SnapshotDigestV1>> {
        let Some((_, _, dir)) = self.active_overlay_git_source() else {
            return Ok(None);
        };
        if self.checked_presets_overlay_dir()?.is_none()
            || !ConfigInput::is_present(&dir.join(super::PROJECT_ENV_FILE))?
        {
            return Ok(None);
        }
        crate::git_pull::local_source_evidence(dir).map(Some)
    }

    async fn capture_env_layers(
        &self,
        project: Option<&Path>,
    ) -> Result<(Vec<EnvLayer>, Vec<ConfigInput>)> {
        self.reject_removed_global_env_file().await?;
        let mut layers = vec![EnvLayer {
            kind: EnvLayerKind::Builtin,
            path: None,
            values: default_env_map(),
            descriptions: BTreeMap::new(),
        }];
        let mut inputs = vec![ConfigInput::capture(&self.shine_dir().join("env.toml")).await?];
        let mut paths = Vec::new();
        if let Some(overlay) = self.checked_presets_overlay_dir()? {
            let env = overlay.join(super::PROJECT_ENV_FILE);
            paths.push((EnvLayerKind::Overlay, env));
        }
        paths.push((EnvLayerKind::GlobalConfig, self.global_config_path()));
        paths.push((
            EnvLayerKind::GlobalEnv,
            self.shine_dir().join(super::PROJECT_ENV_FILE),
        ));
        if let Some(project) = project {
            paths.extend(project_paths(project));
        }
        for (kind, path) in paths {
            let (layer, input) = self.capture_env_layer(kind, path).await?;
            layers.push(layer);
            inputs.push(input);
        }
        Ok((layers, inputs))
    }

    /// Inspect project values separately after a user write. Never follow project
    /// preset links or import its policies into the user's saved configuration.
    pub(crate) async fn project_env_layers(&self) -> Result<Vec<EnvLayer>> {
        let Some(project) = super::find_project_config(&std::env::current_dir()?)? else {
            return Ok(Vec::new());
        };
        Ok(self.capture_project_env(&project.path).await?.0)
    }

    pub(crate) async fn capture_project_env(
        &self,
        project: &Path,
    ) -> Result<(Vec<EnvLayer>, Vec<ConfigInput>)> {
        let mut layers = Vec::new();
        let mut inputs = Vec::new();
        for (kind, path) in project_paths(project) {
            let (layer, input) = self.capture_env_layer(kind, path).await?;
            if kind == EnvLayerKind::ProjectConfig && input.contents.is_none() {
                bail!("project config disappeared; retry");
            }
            layers.push(layer);
            inputs.push(input);
        }
        Ok((layers, inputs))
    }

    pub(super) async fn capture_checked_input(&self, path: &Path) -> Result<ConfigInput> {
        let current = ConfigInput::capture(path).await?;
        if let Some(before) = self.config_inputs.iter().find(|i| i.path == path) {
            current.compare(before)?;
        }
        Ok(current)
    }

    async fn capture_env_layer(
        &self,
        kind: EnvLayerKind,
        path: PathBuf,
    ) -> Result<(EnvLayer, ConfigInput)> {
        let input = self.capture_checked_input(&path).await?;
        if kind == EnvLayerKind::Overlay
            && input.contents.is_some()
            && let Some((url, branch, dir)) = self.active_overlay_git_source()
        {
            crate::git_pull::verified_source(url, branch, dir).await?;
            crate::git_pull::recovery::check_pending(self.shine_dir())?;
            input.verify().await?;
        }
        let mut values = BTreeMap::new();
        let mut descriptions = BTreeMap::new();
        if let Some(contents) = &input.contents {
            let table: toml::Table = toml::from_str(contents)
                .map_err(super::config_parse_error)
                .with_context(|| {
                    format!("parsing {}", escape_controls(&path.display().to_string()))
                })?;
            let entries = if kind.is_config() {
                match table.get("env") {
                    Some(value) => value.as_table().context("[env] must be a table")?.clone(),
                    None => toml::Table::new(),
                }
            } else {
                table
            };
            for (key, value) in entries {
                let parsed: super::env_layer::EnvValue = value
                    .try_into()
                    .map_err(super::config_parse_error)
                    .with_context(|| {
                        format!(
                            "invalid env variable `{}` in {}",
                            escape_controls(&key),
                            escape_controls(&path.display().to_string())
                        )
                    })?;
                match parsed {
                    super::env_layer::EnvValue::Plain(value) => {
                        values.insert(key, value);
                    }
                    super::env_layer::EnvValue::Detailed { value, description } => {
                        values.insert(key.clone(), value);
                        if let Some(description) = description {
                            descriptions.insert(key, description);
                        }
                    }
                }
            }
        }
        Ok((
            EnvLayer {
                kind,
                path: Some(path),
                values,
                descriptions,
            },
            input,
        ))
    }

    fn merge_env_layers(&mut self) {
        self.env.clear();
        self.env_descriptions.clear();
        self.env_override_sources.clear();
        self.env_description_sources.clear();
        for layer in &self.env_layers {
            let kind = match layer.kind {
                EnvLayerKind::Builtin => EnvOverrideKind::Builtin,
                EnvLayerKind::Overlay => EnvOverrideKind::Overlay,
                EnvLayerKind::GlobalConfig => EnvOverrideKind::GlobalConfig,
                EnvLayerKind::GlobalEnv => EnvOverrideKind::Global,
                EnvLayerKind::ProjectConfig => EnvOverrideKind::ProjectConfig,
                EnvLayerKind::ProjectEnv => EnvOverrideKind::Project,
            };
            for key in layer.values.keys() {
                self.env_override_sources.insert(
                    key.clone(),
                    EnvOverrideSource {
                        path: layer.path.clone().unwrap_or_default(),
                        kind,
                        is_managed_overlay: layer.kind == EnvLayerKind::Overlay
                            && self.presets_overlay_dir_override.is_none(),
                    },
                );
            }
            for key in layer.descriptions.keys() {
                self.env_description_sources.insert(key.clone(), layer.kind);
            }
            self.env.extend(layer.values.clone());
            self.env_descriptions.extend(layer.descriptions.clone());
        }
    }

    pub fn env_value_layer(&self, key: &str) -> Option<&EnvLayer> {
        self.env_layers
            .iter()
            .rev()
            .find(|layer| layer.values.contains_key(key))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        config::{ConfigSaveState, EnvWriteOptions, EnvWritePlan},
        env::EnvConfig,
    };
    use tokio::fs;

    async fn loaded_config(dir: &Path) -> Config {
        let mut config = Config::new_for_test(dir);
        let original: toml::Table =
            toml::from_str(&fs::read_to_string(config.config_path()).await.unwrap()).unwrap();
        config.presets_overlay_dir_override = Some(dir.join("overlay"));
        config.resolve_env_layers().await.unwrap();
        let loaded = config.serialize_effective_table().unwrap();
        config.save_state = Some(ConfigSaveState { original, loaded });
        config
    }

    #[track_caller]
    fn assert_path_controls_escaped(text: &str) {
        assert!(!text.contains(['\r', '\t', '\u{1b}']), "{text:?}");
        assert!(!text.contains("\nFORGED"), "{text:?}");
    }

    #[tokio::test]
    async fn input_capture_errors_preserve_io_causes_and_encode_only_paths() {
        let dir = crate::test_support::make_temp_dir("config-input-display").await;
        let path = dir.join(if cfg!(unix) {
            "input\nFORGED\r\t\u{1b}"
        } else {
            "input中文"
        });
        assert!(
            ConfigInput::capture(&path)
                .await
                .unwrap()
                .contents
                .is_none()
        );
        fs::create_dir(&path).await.unwrap();
        let error = ConfigInput::capture(&path).await.unwrap_err().to_string();
        assert!(error.contains("must be a regular file"));
        assert_path_controls_escaped(&error);
        fs::remove_dir(&path).await.unwrap();
        fs::write(&path, b"PRIVATE_INPUT\xff").await.unwrap();
        let error = ConfigInput::capture(&path).await.unwrap_err();
        assert!(
            error
                .chain()
                .any(|cause| cause.downcast_ref::<std::io::Error>().is_some())
        );
        let text = format!("{error:#}");
        assert_path_controls_escaped(&text);
        assert!(!text.contains("PRIVATE_INPUT"));
        assert_eq!(fs::read(&path).await.unwrap(), b"PRIVATE_INPUT\xff");
        fs::remove_dir_all(dir).await.unwrap();
    }

    #[tokio::test]
    async fn unrelated_save_keeps_raw_env_and_explicit_equal_default_is_saved() {
        let dir = crate::test_support::make_temp_dir("env-save").await;
        fs::create_dir_all(dir.join("overlay")).await.unwrap();
        fs::write(dir.join("config.toml"), "# retained\n[env]\nHISTORICAL = '6152'\nCUSTOM = { value = 'local', description = 'keep' }\n").await.unwrap();
        fs::write(dir.join("overlay/shine.env.toml"), "BASELINE = 'overlay'\n")
            .await
            .unwrap();
        fs::write(dir.join("shine.env.toml"), "SIDECAR = 'sidecar'\n")
            .await
            .unwrap();
        let mut config = loaded_config(&dir).await;
        config.secret_backend = Some("age".into());
        config.save().await.unwrap();
        let saved = fs::read_to_string(config.config_path()).await.unwrap();
        assert!(saved.contains("# retained"));
        assert!(saved.contains("description = 'keep'"));
        let table: toml::Table = toml::from_str(&saved).unwrap();
        assert_eq!(table["env"].as_table().unwrap().len(), 2);
        assert_eq!(table["env"]["HISTORICAL"].as_str(), Some("6152"));
        let config = loaded_config(&dir).await;
        let mut env = EnvConfig::from_config(&config);
        env.set("HTTP_PROXY_PORT", "6152");
        env.save(&config).await.unwrap();
        let config = loaded_config(&dir).await;
        assert_eq!(
            config.env_value_layer("HTTP_PROXY_PORT").unwrap().kind,
            EnvLayerKind::GlobalConfig
        );
        assert_eq!(
            config.env_value_layer("SIDECAR").unwrap().kind,
            EnvLayerKind::GlobalEnv
        );
        fs::remove_dir_all(dir).await.unwrap();
    }

    #[tokio::test]
    #[allow(clippy::await_holding_lock)]
    async fn env_write_rejects_a_nearer_project_before_preflight_or_commit() {
        let guard = crate::test_support::env_lock();
        let root = crate::test_support::make_temp_dir("env-project-change").await;
        let child = root.join("child");
        fs::create_dir(&child).await.unwrap();
        let parent = root.join("shine.config.toml");
        let nearer = child.join("shine.config.toml");
        fs::write(&parent, "[env]\n").await.unwrap();
        // SAFETY: the shared guard restores the environment and cwd on drop.
        unsafe {
            std::env::set_var("SHINE_CONFIG_DIR", root.join("state"));
            std::env::remove_var("SHINE_PRESETS");
        }
        std::env::set_current_dir(&child).unwrap();
        let config = Config::load_read_only().await.unwrap();
        let options = EnvWriteOptions::default();
        let prepare = || EnvWritePlan::prepare(&config, "KEY", &options, false);
        let pending = prepare().await.unwrap();
        fs::write(&nearer, "[env]\n").await.unwrap();
        assert!(
            prepare()
                .await
                .unwrap_err()
                .to_string()
                .contains("context changed")
        );
        assert!(!root.join(".shine.config.toml.shine.lock").exists());
        let err = pending
            .commit(&config, "KEY", Some("new"))
            .await
            .unwrap_err();
        assert!(err.to_string().contains("context changed"));
        for path in [parent, nearer] {
            assert_eq!(fs::read(path).await.unwrap(), b"[env]\n");
        }
        drop(guard);
        fs::remove_dir_all(root).await.unwrap();
    }

    #[tokio::test]
    #[allow(clippy::await_holding_lock)]
    #[cfg(unix)]
    async fn env_write_rechecks_the_physical_target_after_waiting_for_a_lock() {
        use std::os::unix::fs::symlink;
        let _guard = crate::test_support::env_lock();
        let root = crate::test_support::make_temp_dir("env-lock-alias").await;
        let state = root.join("state");
        let mirror = state.join("overlay");
        let manual = root.join("manual");
        let alias = root.join("alias");
        fs::create_dir_all(&mirror).await.unwrap();
        fs::create_dir(&manual).await.unwrap();
        symlink(&manual, &alias).unwrap();
        let mut config = Config::new_for_test(&state);
        config.presets_overlay_dir_override = Some(alias.clone());
        config.resolve_env_layers().await.unwrap();
        let options = EnvWriteOptions {
            overlay: true,
            ..Default::default()
        };
        let plan = EnvWritePlan::prepare(&config, "KEY", &options, false)
            .await
            .unwrap();
        let lock = crate::config::lock_runtime(&state).await.unwrap();
        let commit = plan.commit(&config, "KEY", Some("new"));
        tokio::pin!(commit);
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(100), &mut commit)
                .await
                .is_err()
        );
        fs::remove_file(&alias).await.unwrap();
        symlink(&mirror, &alias).unwrap();
        drop(lock);
        assert!(commit.await.unwrap_err().to_string().contains("read-only"));
        assert_eq!(std::fs::read_dir(mirror).unwrap().count(), 0);
        assert_eq!(std::fs::read_dir(manual).unwrap().count(), 0);
        assert!(state.join("config-write.lock").is_file());
        fs::remove_dir_all(root).await.unwrap();
    }

    #[tokio::test]
    #[allow(clippy::await_holding_lock)]
    async fn env_write_rejects_a_mirror_that_appeared_between_load_and_preflight() {
        let _guard = crate::test_support::env_lock();
        let dir = crate::test_support::make_temp_dir("env-mirror-appearance").await;
        let mut config = Config::new_for_test(&dir);
        let mirror = dir.join("overlay");
        config.managed_overlay_dir = Some(mirror.clone());
        config.presets_overlay_git = Some("fixture".into());
        config.resolve_env_layers().await.unwrap();
        let options = EnvWriteOptions {
            global: true,
            ..Default::default()
        };
        let pending = EnvWritePlan::prepare(&config, "KEY", &options, false)
            .await
            .unwrap();
        fs::create_dir(&mirror).await.unwrap();
        fs::write(mirror.join("shine.env.toml"), "KEY='changed'")
            .await
            .unwrap();
        assert!(
            EnvWritePlan::prepare(&config, "KEY", &options, false)
                .await
                .unwrap_err()
                .to_string()
                .contains("context changed")
        );
        let error = pending
            .commit(&config, "KEY", Some("old"))
            .await
            .unwrap_err();
        assert!(error.to_string().contains("context changed"));
        assert!(!config.config_path().exists());
        fs::remove_dir_all(dir).await.unwrap();
    }

    #[tokio::test]
    #[allow(clippy::await_holding_lock)]
    async fn config_save_and_env_commit_share_snapshot_rejection() {
        let _guard = crate::test_support::env_lock();
        let dir = crate::test_support::make_temp_dir(if cfg!(unix) {
            "env-race\nFORGED\r\t\u{1b}"
        } else {
            "env-race中文"
        })
        .await;
        fs::write(dir.join("config.toml"), "[env]\nORIGINAL = 'retained'\n")
            .await
            .unwrap();
        let mut config = loaded_config(&dir).await;
        let options = EnvWriteOptions {
            global: true,
            ..Default::default()
        };
        let one = EnvWritePlan::prepare(&config, "ONE", &options, false)
            .await
            .unwrap();
        let two = EnvWritePlan::prepare(&config, "TWO", &options, false)
            .await
            .unwrap();
        one.commit(&config, "ONE", Some("new")).await.unwrap();
        let error = two.commit(&config, "TWO", Some("stale")).await.unwrap_err();
        config.secret_backend = Some("age".into());
        for error in [error, config.save().await.unwrap_err()] {
            let text = format!("{error:#}");
            assert!(text.contains("retry"));
            assert_path_controls_escaped(&text);
        }
        let contents = fs::read_to_string(config.config_path()).await.unwrap();
        assert!(contents.contains("ONE"));
        assert!(!contents.contains("TWO"));
        assert!(contents.contains("ORIGINAL"));
        assert!(!contents.contains("secret_backend"));
        fs::remove_dir_all(dir).await.unwrap();
    }
}
