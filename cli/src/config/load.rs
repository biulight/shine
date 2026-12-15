//! Config loading: global runtime config, project-layer discovery and merge.

use crate::output::escape_controls;
use anyhow::{Context, Result, bail};
use serde::Deserialize;
use std::collections::BTreeMap;
use std::path::PathBuf;
use tokio::fs;

use super::discovery::{
    PresetRoot, find_project_config, preliminary_shine_dir_from_env, read_minimal_config,
    resolve_config_path, resolve_runtime_config_dirs,
};
use super::env_layer::{deserialize_env_values, parse_env_descriptions};
use super::{
    Config, ConfigSaveState, EnvProxyRule, ExternalShellMode, GLOBAL_CONFIG_FILE,
    PROJECT_CONFIG_FILE,
};
use crate::home::{default_config_and_presets_dir, effective_home_dir};

#[derive(Default, Deserialize)]
struct ProjectOverrides {
    #[serde(default)]
    presets_dir: Option<PathBuf>,
    #[serde(default)]
    external_shell_mode: Option<ExternalShellMode>,
    #[serde(default)]
    presets_overlay_dir: Option<PathBuf>,
    #[serde(default)]
    app_default_dest_root: Option<PathBuf>,
    #[serde(default)]
    gpg_recipients: Vec<String>,
    #[serde(rename = "gpg_key_id")]
    legacy_gpg_key_id: Option<String>,
    #[serde(default)]
    secret_backend: Option<String>,
    #[serde(default)]
    age_recipients: Vec<String>,
    #[serde(default)]
    age_identity: Option<String>,
    age_identities: Option<Vec<String>>,
    #[serde(default, deserialize_with = "deserialize_env_values")]
    env: BTreeMap<String, String>,
    #[serde(default)]
    env_proxy: Option<Vec<EnvProxyRule>>,
}

#[derive(Clone, Copy)]
enum LoadMode<'a> {
    Initialize,
    InitializeWithoutEnv,
    ReadOnlyWithoutEnv,
    ReadOnly,
    UserReadOnly,
    ProxyExec(&'a str),
}

enum Initialization {
    Ready,
    Created(super::ConfigInput),
    Reload,
}

impl Config {
    pub async fn init_current_dir_config() -> Result<PathBuf> {
        let current_dir = std::env::current_dir().context("resolving current directory")?;
        let (default_shine_dir, _) = default_config_and_presets_dir()?;
        let preliminary_shine_dir = preliminary_shine_dir_from_env(&default_shine_dir);
        if let Some(project_config) = find_project_config(&current_dir)? {
            bail!(
                "{} already exists; current directory is already under a shine project at {}",
                escape_controls(&project_config.path.display().to_string()),
                escape_controls(&project_config.root.display().to_string())
            );
        }

        let config_path = current_dir.join(PROJECT_CONFIG_FILE);

        let presets_dir = tokio::fs::canonicalize(&current_dir)
            .await
            .unwrap_or_else(|_| current_dir.clone());
        let shine_dir = preliminary_shine_dir;

        let config = Config {
            config_path: config_path.clone(),
            is_project_config: true,
            save_state: None,
            shine_dir: shine_dir.clone(),
            presets_dir: presets_dir.clone(),
            bin_dir: shine_dir.join("bin"),
            home_dir: effective_home_dir(),
            presets_dir_override: Some(PathBuf::from(".")),
            presets_overlay_dir_override: None,
            is_external_presets: true,
            ..Config::default()
        };

        let _guard = super::env_write::lock_target(&config_path).await?;
        let initial = toml::to_string_pretty(&config.serialize_table_for_save()?)?;
        crate::persist::atomic_write_private_new(&config_path, initial.as_bytes())
            .await
            .with_context(|| {
                format!(
                    "creating project config {}",
                    escape_controls(&config_path.display().to_string())
                )
            })?;
        Ok(config_path)
    }

    /// Registry operations need just the selected runtime and effective home.
    pub(crate) fn for_user_registry() -> Self {
        let defaults = Self::default();
        let shine_dir = preliminary_shine_dir_from_env(defaults.shine_dir());
        Self {
            config_path: shine_dir.join(GLOBAL_CONFIG_FILE),
            presets_dir: shine_dir.join("presets"),
            bin_dir: shine_dir.join("bin"),
            shine_dir,
            ..defaults
        }
    }

    /// Initialize the user runtime for management without consulting cwd projects.
    pub async fn load_or_init() -> Result<Self> {
        Self::load_runtime(LoadMode::Initialize).await
    }

    pub(crate) async fn initialize_user_settings() -> Result<Self> {
        Self::load_runtime(LoadMode::InitializeWithoutEnv).await
    }

    pub(crate) async fn load_read_only_without_env() -> Result<Self> {
        Self::load_runtime(LoadMode::ReadOnlyWithoutEnv).await
    }

    /// Resolve execution values, including the nearest project, without initializing state.
    pub async fn load_read_only() -> Result<Self> {
        Self::load_runtime(LoadMode::ReadOnly).await
    }

    /// Resolve the user's settings, overlay and Env inputs without consulting cwd.
    pub(crate) async fn load_user_read_only() -> Result<Self> {
        Self::load_runtime(LoadMode::UserReadOnly).await
    }

    pub(crate) async fn load_for_proxy_exec(command: &str) -> Result<Self> {
        Self::load_runtime(LoadMode::ProxyExec(command)).await
    }

    /// Keep the legacy project entry separate from user authorization. Resolve
    /// conflicts before opening any Env sidecar or calling a secret backend.
    pub(crate) fn proxy_rule(&self, command: &str) -> Result<Option<&EnvProxyRule>> {
        let user = EnvProxyRule::unique(&self.env_proxy, command)?;
        let project = EnvProxyRule::unique(&self.project_env_proxy, command)?;
        if let Some(rule) = user {
            anyhow::ensure!(
                rule.command == command,
                "proxy command case differs from the user rule; use the recorded spelling"
            );
            if !rule.enabled {
                return Ok(Some(rule));
            }
        }
        if let Some(rule) = project {
            if rule.enabled {
                bail!(
                    "legacy project proxy mapping cannot authorize injection; review the target and user mapping before migration"
                );
            }
            return Ok(Some(rule));
        }
        if user.is_some() && self.project_overrides_overlay {
            bail!(
                "legacy project overlay may change the credential source; review the project values and target before migration"
            );
        }
        Ok(user)
    }

    pub(crate) fn enabled_proxy_rule(&self, command: &str) -> Result<Option<&EnvProxyRule>> {
        Ok(self.proxy_rule(command)?.filter(|rule| rule.enabled))
    }

    async fn load_runtime(mode: LoadMode<'_>) -> Result<Self> {
        let mut config = Self::load_global_runtime_base().await?;
        let needs_project = match mode {
            LoadMode::Initialize | LoadMode::InitializeWithoutEnv | LoadMode::UserReadOnly => false,
            LoadMode::ReadOnly | LoadMode::ReadOnlyWithoutEnv => true,
            // Only an unambiguous user disable permits bypassing project discovery.
            // Missing user rules still need the legacy project authorization check.
            LoadMode::ProxyExec(command) => {
                config.proxy_rule(command)?.is_none_or(|rule| rule.enabled)
            }
        };
        if needs_project {
            config.apply_current_project().await?;
        }
        if matches!(mode, LoadMode::Initialize | LoadMode::InitializeWithoutEnv) {
            if matches!(mode, LoadMode::Initialize) {
                config.reject_removed_global_env_file().await?;
            }
            match config.initialize_runtime_files().await? {
                Initialization::Ready => {}
                Initialization::Created(input) => {
                    config.config_inputs.retain(|i| i.path != input.path);
                    config.config_inputs.push(input);
                }
                Initialization::Reload => {
                    config = Self::load_global_runtime_base().await?;
                    config.require_published_global()?;
                    config.initialize_runtime_dirs().await?;
                }
            }
        }
        let resolve_env = match mode {
            LoadMode::Initialize | LoadMode::ReadOnly | LoadMode::UserReadOnly => true,
            LoadMode::InitializeWithoutEnv | LoadMode::ReadOnlyWithoutEnv => false,
            LoadMode::ProxyExec(command) => config.enabled_proxy_rule(command)?.is_some(),
        };
        if resolve_env {
            config.resolve_env_layers().await?;
        }
        let original = config
            .config_inputs
            .iter()
            .find(|input| input.path == config.config_path())
            .and_then(|input| input.contents.as_deref())
            .map(|contents| toml::from_str(contents).map_err(super::config_parse_error))
            .transpose()?
            .unwrap_or_default();
        let loaded = config.serialize_effective_table()?;
        config.save_state = Some(ConfigSaveState { original, loaded });
        Ok(config)
    }

    async fn apply_current_project(&mut self) -> Result<()> {
        let current_dir = std::env::current_dir().context("resolving current directory")?;
        let Some(project_config) = find_project_config(&current_dir)? else {
            return Ok(());
        };
        let (default_shine_dir, default_presets_dir) = default_config_and_presets_dir()?;
        let project_input = super::ConfigInput::capture(&project_config.path).await?;
        let contents = project_input
            .contents
            .as_deref()
            .context("project config disappeared; retry")?;
        let overrides: ProjectOverrides = toml::from_str(contents)
            .map_err(super::config_parse_error)
            .with_context(|| {
                format!(
                    "Failed to parse project config file {}",
                    escape_controls(&project_config.path.display().to_string())
                )
            })?;

        let project_presets = overrides
            .presets_dir
            .map(|path| resolve_config_path(&path, &project_config.root));
        if let Some(path) = overrides.presets_overlay_dir {
            self.project_overrides_overlay = true;
            self.presets_overlay_dir_override =
                Some(resolve_config_path(&path, &project_config.root));
        }
        if let Some(mode) = overrides.external_shell_mode {
            self.external_shell_mode = mode;
        }
        if let Some(path) = overrides.app_default_dest_root {
            self.app_default_dest_root_override =
                Some(resolve_config_path(&path, &project_config.root));
        }
        if !overrides.gpg_recipients.is_empty() {
            self.gpg_recipients = overrides.gpg_recipients;
        }
        if overrides.legacy_gpg_key_id.is_some() {
            self.legacy_gpg_key_id = overrides.legacy_gpg_key_id;
        }
        if overrides.secret_backend.is_some() {
            self.secret_backend = overrides.secret_backend;
        }
        if !overrides.age_recipients.is_empty() {
            self.age_recipients = overrides.age_recipients;
        }
        let project_overrides_age_identities =
            overrides.age_identity.is_some() || overrides.age_identities.is_some();
        if project_overrides_age_identities {
            self.age_identity = overrides.age_identity;
            self.age_identities = overrides.age_identities.unwrap_or_default();
        }
        let _ = overrides.env; // Parsed for validation; the shared resolver merges env layers.
        self.project_env_proxy = overrides.env_proxy.unwrap_or_default();
        self.env_descriptions
            .extend(parse_env_descriptions(contents));
        self.config_inputs.push(project_input);

        let effective_presets = project_presets.clone().or_else(|| {
            self.is_external_presets
                .then(|| self.presets_dir().to_path_buf())
        });
        if let Some(path) = &effective_presets {
            self.presets_dir_override = Some(path.clone());
        }
        // SHINE_CONFIG_DIR's presets default outranks an inherited global setting,
        // while an explicit project setting keeps the established local override behavior.
        let runtime_presets = if project_presets.is_none()
            && std::env::var("SHINE_CONFIG_DIR").is_ok_and(|value| !value.trim().is_empty())
        {
            None
        } else {
            effective_presets.clone()
        };
        let (shine_dir, presets_dir, root_selection) = resolve_runtime_config_dirs(
            &default_shine_dir,
            &default_presets_dir,
            runtime_presets.as_deref(),
            true,
        );
        self.config_path = project_config.path.clone();
        self.is_project_config = true;
        self.project_overrides_age_identities = project_overrides_age_identities;
        self.shine_dir = shine_dir;
        self.presets_dir = presets_dir;
        self.bin_dir = self.shine_dir.join("bin");
        self.is_external_presets = root_selection != PresetRoot::Embedded;
        self.allow_missing_presets_root = root_selection == PresetRoot::StateDefault;

        Ok(())
    }

    fn require_published_global(&self) -> Result<()> {
        let path = self.global_config_path();
        anyhow::ensure!(
            self.config_inputs
                .iter()
                .any(|i| i.path == path && i.contents.is_some()),
            "global config disappeared during initialization; retry"
        );
        Ok(())
    }

    async fn initialize_runtime_files(&self) -> Result<Initialization> {
        let path = self.global_config_path();
        let observed = self.config_inputs.iter().find(|i| i.path == path);
        if observed.is_some_and(|i| i.contents.is_some()) {
            self.initialize_runtime_dirs().await?;
            return Ok(Initialization::Ready);
        }

        let _guard = super::env_write::lock_target(&path).await?;
        if super::ConfigInput::capture(&path).await?.contents.is_some() {
            if observed.is_some() {
                return Ok(Initialization::Reload);
            }
            self.initialize_runtime_dirs().await?;
            return Ok(Initialization::Ready);
        }
        // A blocked bin or preset directory must fail before publishing defaults.
        self.initialize_runtime_dirs().await?;
        let initial = toml::to_string_pretty(&Self::default().serialize_table_for_save()?)?;
        match crate::persist::atomic_write_private_new(&path, initial.as_bytes()).await {
            Ok(()) => Ok(Initialization::Created(super::ConfigInput {
                path,
                contents: Some(initial),
            })),
            Err(error)
                if error
                    .downcast_ref::<std::io::Error>()
                    .is_some_and(|e| e.kind() == std::io::ErrorKind::AlreadyExists) =>
            {
                Ok(Initialization::Reload)
            }
            Err(error) => Err(error),
        }
    }

    /// A concurrent first writer can change the preflighted overlay or destination.
    pub(crate) async fn initialize_after_export_preflight(&self) -> Result<Option<Self>> {
        if matches!(
            self.initialize_runtime_files().await?,
            Initialization::Reload
        ) {
            let published = Self::load_global_runtime_for_dry_run().await?;
            published.require_published_global()?;
            return Ok(Some(published));
        }
        Ok(None)
    }

    async fn initialize_runtime_dirs(&self) -> Result<()> {
        fs::create_dir_all(self.shine_dir()).await?;
        if !self.is_external_presets || self.allow_missing_presets_root {
            fs::create_dir_all(self.presets_dir()).await?;
        }
        fs::create_dir_all(self.bin_dir()).await?;
        Ok(())
    }

    // Recovery/theme/identity settings only: deliberately does not resolve env.
    pub async fn load_global_runtime_for_dry_run() -> Result<Self> {
        Self::load_global_runtime_base().await
    }

    /// Select user policy or catalog for values already captured in a project.
    pub(crate) async fn matching_user_settings(&self) -> Result<Self> {
        let user = Self::load_global_runtime_base().await?;
        anyhow::ensure!(
            user.config_inputs
                .iter()
                .all(|input| self.config_inputs.contains(input)),
            "user settings changed during configuration loading; retry"
        );
        Ok(user)
    }

    async fn load_global_runtime_base() -> Result<Self> {
        let home_dir = effective_home_dir();
        let (default_shine_dir, default_presets_dir) = default_config_and_presets_dir()?;
        let preliminary_shine_dir = preliminary_shine_dir_from_env(&default_shine_dir);
        let config_path = preliminary_shine_dir.join(GLOBAL_CONFIG_FILE);
        let global_input = super::ConfigInput::capture(&config_path).await?;
        let config_dir = config_path
            .parent()
            .context("Config path must have a parent directory")?
            .to_path_buf();
        let toml_presets = global_input
            .contents
            .as_deref()
            .map(|contents| {
                read_minimal_config(contents).with_context(|| {
                    format!(
                        "Failed to parse {}",
                        escape_controls(&config_path.display().to_string())
                    )
                })
            })
            .transpose()?
            .and_then(|config| config.presets_dir);
        let toml_presets = toml_presets
            .as_deref()
            .map(|path| resolve_config_path(path, &config_dir));

        let (shine_dir, presets_dir, root_selection) = resolve_runtime_config_dirs(
            &default_shine_dir,
            &default_presets_dir,
            toml_presets.as_deref(),
            false,
        );
        let bin_dir = shine_dir.join("bin");

        if let Some(contents) = &global_input.contents {
            let mut config: Config = toml::from_str(contents)
                .map_err(super::config_parse_error)
                .with_context(|| {
                    format!(
                        "Failed to parse global config file {}",
                        escape_controls(&config_path.display().to_string())
                    )
                })?;
            if config
                .secret_backend
                .as_deref()
                .is_some_and(|b| b.trim().eq_ignore_ascii_case("hybrid"))
            {
                bail!("global secret_backend cannot be hybrid; use workspace access lists");
            }
            if let Some(value) = &config.hybrid_decrypt_backend {
                match value.parse::<crate::secret::BackendKind>()? {
                    crate::secret::BackendKind::Gpg | crate::secret::BackendKind::Age => {}
                    _ => bail!("hybrid_decrypt_backend must be gpg or age"),
                }
            }
            config.env_descriptions = parse_env_descriptions(contents);
            config.config_inputs.push(global_input.clone());
            config.config_path = config_path.clone();
            config.is_project_config = false;
            config.shine_dir = shine_dir;
            config.presets_dir = presets_dir;
            config.bin_dir = bin_dir;
            config.home_dir = home_dir;
            config.is_external_presets = root_selection != PresetRoot::Embedded;
            config.allow_missing_presets_root = root_selection == PresetRoot::StateDefault;
            config.resolve_presets_overlay_dir(&config_dir);
            config.resolve_managed_overlay_dir();
            if let Some(path) = config.app_default_dest_root_override.as_deref() {
                config.app_default_dest_root_override =
                    Some(resolve_config_path(path, &config_dir));
            }
            if let Some(path) = config.self_install_dest.as_deref() {
                config.self_install_dest = Some(resolve_config_path(path, &config_dir));
            }
            // Recovery/settings-only loaders also preserve raw unrelated fields.
            config.save_state = Some(ConfigSaveState {
                original: toml::from_str(contents).map_err(super::config_parse_error)?,
                loaded: config.serialize_effective_table()?,
            });
            Ok(config)
        } else {
            let config = Config {
                config_path: config_path.clone(),
                is_project_config: false,
                save_state: None,
                shine_dir,
                presets_dir,
                bin_dir,
                home_dir,
                is_external_presets: root_selection != PresetRoot::Embedded,
                allow_missing_presets_root: root_selection == PresetRoot::StateDefault,
                config_inputs: vec![global_input],
                ..Config::default()
            };
            Ok(config)
        }
    }

    pub async fn read_global_runtime_schema_version() -> Result<u32> {
        let (default_shine_dir, _) = default_config_and_presets_dir()?;
        let config_path =
            preliminary_shine_dir_from_env(&default_shine_dir).join(GLOBAL_CONFIG_FILE);
        let content = match fs::read_to_string(&config_path).await {
            Ok(content) => content,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Ok(super::CURRENT_RUNTIME_SCHEMA_VERSION);
            }
            Err(e) => {
                return Err(e).with_context(|| {
                    format!(
                        "Failed to read {}",
                        escape_controls(&config_path.display().to_string())
                    )
                });
            }
        };

        read_minimal_config(&content)
            .map(|config| config.schema_version)
            .with_context(|| {
                format!(
                    "Failed to parse {}",
                    escape_controls(&config_path.display().to_string())
                )
            })
    }
}

#[cfg(test)]
mod tests {
    use super::super::test_util::make_temp_dir;
    use super::*;
    use crate::config::CURRENT_RUNTIME_SCHEMA_VERSION;
    use crate::test_support::{TestEnvironmentGuard, env_lock};
    use std::path::Path;

    fn set_config_dir(_guard: &TestEnvironmentGuard, path: &Path) {
        // SAFETY: the caller holds the environment lock until the test environment is restored.
        unsafe { std::env::set_var("SHINE_CONFIG_DIR", path) };
    }

    fn enter_project(guard: &TestEnvironmentGuard, state: &Path, cwd: &Path) {
        set_config_dir(guard, state);
        // SAFETY: the guard restores the environment and cwd before releasing the lock.
        unsafe { std::env::remove_var("SHINE_PRESETS") };
        std::env::set_current_dir(cwd).unwrap();
    }

    async fn assert_same_path(actual: &Path, expected: impl AsRef<Path>) {
        assert_eq!(
            fs::canonicalize(actual).await.unwrap(),
            fs::canonicalize(expected).await.unwrap()
        );
    }

    #[tokio::test(flavor = "current_thread")]
    async fn load_or_init_creates_bin_dir_and_default_env_table() {
        let guard = env_lock();
        let dir = make_temp_dir().await;
        set_config_dir(&guard, &dir);

        let config = Config::load_or_init().await.unwrap();
        assert!(config.bin_dir().exists(), "bin dir should be created");
        assert_eq!(config.bin_dir(), dir.join("bin"));

        assert_eq!(
            config.env.get("HTTP_PROXY_PORT").map(String::as_str),
            Some("6152")
        );
        let content = fs::read_to_string(dir.join("config.toml")).await.unwrap();
        let parsed: toml::Table = toml::from_str(&content).unwrap();
        assert_eq!(
            parsed["schema_version"].as_integer(),
            Some(CURRENT_RUNTIME_SCHEMA_VERSION.into())
        );
        assert!(parsed["env"].as_table().unwrap().is_empty());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let metadata = fs::metadata(config.config_path()).await.unwrap();
            assert_eq!(metadata.permissions().mode() & 0o777, 0o600);
        }
        let snapshot = config
            .config_inputs
            .iter()
            .find(|input| input.path == config.config_path())
            .unwrap();
        assert_eq!(snapshot.contents.as_deref(), Some(content.as_str()));
        Config::load_or_init().await.unwrap();
        assert_eq!(
            fs::read_to_string(config.config_path()).await.unwrap(),
            content
        );

        fs::remove_dir_all(&dir).await.unwrap();
    }

    #[tokio::test(flavor = "current_thread")]
    async fn first_load_does_not_publish_config_when_runtime_directories_are_blocked() {
        let guard = env_lock();
        for blocked in ["bin", "presets"] {
            let dir = make_temp_dir().await;
            set_config_dir(&guard, &dir);
            fs::write(dir.join(blocked), "occupied").await.unwrap();
            assert!(Config::load_or_init().await.is_err());
            assert!(!dir.join("config.toml").exists());
            assert_eq!(fs::read(dir.join(blocked)).await.unwrap(), b"occupied");
            fs::remove_dir_all(dir).await.unwrap();
        }
    }

    #[tokio::test(flavor = "current_thread")]
    async fn first_load_uses_the_configuration_published_while_waiting() {
        let guard = env_lock();
        let home = make_temp_dir().await;
        let state = home.join(".shine");
        let path = state.join("config.toml");
        // SAFETY: env_lock restores the isolated home, discovery overrides and cwd.
        unsafe {
            std::env::set_var("HOME", &home);
            std::env::remove_var("SUDO_USER");
            std::env::remove_var("SHINE_CONFIG_DIR");
            std::env::remove_var("SHINE_PRESETS");
        }
        std::env::set_current_dir(&home).unwrap();
        let original = "# concurrent writer\nschema_version = 2\npresets_dir = 'source'\n[env]\nFROM_WRITER = 'yes'\n";
        for (project, contents) in [
            (false, original),
            (true, original),
            (true, "schema_version = 'invalid'\n"),
        ] {
            if project {
                fs::write(home.join("shine.config.toml"), "[env]\nPROJECT = 'yes'\n")
                    .await
                    .unwrap();
            }
            let writer = super::super::env_write::lock_target(&path).await.unwrap();
            let load = Config::load_or_init();
            tokio::pin!(load);
            assert!(
                tokio::time::timeout(std::time::Duration::from_millis(100), &mut load)
                    .await
                    .is_err()
            );
            fs::write(&path, contents).await.unwrap();
            drop(writer);
            let result = load.await;
            if contents == original {
                let config = result.unwrap();
                assert_eq!(config.presets_dir(), state.join("source"));
                assert_eq!(config.env["FROM_WRITER"], "yes");
                assert!(!config.env.contains_key("PROJECT"));
                assert!(
                    config
                        .config_inputs
                        .iter()
                        .all(|input| input.path.starts_with(&state))
                );
                let execution = Config::load_read_only().await.unwrap();
                assert_eq!(execution.env.contains_key("PROJECT"), project);
                assert_eq!(execution.env["FROM_WRITER"], "yes");
                let snapshot = config
                    .config_inputs
                    .iter()
                    .find(|input| input.path == path)
                    .unwrap();
                assert_eq!(snapshot.contents.as_deref(), Some(original));
                assert!(!state.join("presets").exists());
            } else {
                assert!(result.unwrap_err().to_string().contains("Failed to parse"));
            }
            assert_eq!(fs::read_to_string(&path).await.unwrap(), contents);
            fs::remove_file(&path).await.unwrap();
        }
        drop(guard);
        fs::remove_dir_all(home).await.unwrap();
    }

    #[tokio::test(flavor = "current_thread")]
    async fn ordinary_save_rejects_a_concurrent_creation_or_edit() {
        let guard = env_lock();
        let dir = make_temp_dir().await;
        enter_project(&guard, &dir, &dir);
        let path = dir.join("config.toml");
        for replacement in [
            "# created\nschema_version = 2\n",
            "# edited\nschema_version = 2\n",
        ] {
            let mut config = Config::load_read_only().await.unwrap();
            config.sync_terminal_theme = false;
            fs::write(&path, replacement).await.unwrap();
            let error = config.save().await.unwrap_err();
            assert!(
                error.to_string().contains("configuration changed"),
                "{error}"
            );
            assert_eq!(fs::read_to_string(&path).await.unwrap(), replacement);
        }
        drop(guard);
        fs::remove_dir_all(dir).await.unwrap();
    }

    #[tokio::test(flavor = "current_thread")]
    async fn load_or_init_keeps_missing_env_defaults_runtime_only() {
        let guard = env_lock();
        let dir = make_temp_dir().await;
        fs::write(dir.join("config.toml"), "[env]\nCUSTOM = \"kept\"\n")
            .await
            .unwrap();

        set_config_dir(&guard, &dir);

        let config = Config::load_or_init().await.unwrap();

        assert_eq!(config.env.get("CUSTOM").map(String::as_str), Some("kept"));
        let content = fs::read_to_string(dir.join("config.toml")).await.unwrap();
        assert!(content.contains("CUSTOM = \"kept\""));
        for (key, value) in [
            ("HTTP_PROXY_PORT", "6152"),
            ("SOCKS5_PROXY_PORT", "6153"),
            ("IMAGE_QUALITY", "80"),
            ("IMAGE_MAX_WIDTH", "1920"),
            ("IMAGE_MAX_HEIGHT", "1080"),
        ] {
            assert_eq!(
                config.env.get(key).map(String::as_str),
                Some(value),
                "{key}"
            );
            assert!(
                !content.contains(&format!("{key} = \"{value}\"")),
                "unexpected persisted default {key}"
            );
        }

        fs::remove_dir_all(&dir).await.unwrap();
    }

    #[tokio::test(flavor = "current_thread")]
    async fn execution_discovers_project_but_user_initialization_ignores_it() {
        let guard = env_lock();
        let project_dir = make_temp_dir().await;
        let child_dir = project_dir.join("presets/shell/proxy");
        fs::create_dir_all(&child_dir).await.unwrap();
        let state_dir = make_temp_dir().await;
        fs::write(
            project_dir.join("shine.config.toml"),
            "presets_dir = \".\"\n[env]\nHTTP_PROXY_PORT = \"1111\"\nCONFIG_ONLY = \"config\"\n",
        )
        .await
        .unwrap();
        fs::write(
            project_dir.join("shine.env.toml"),
            "HTTP_PROXY_PORT = \"2222\"\nDOTENV_ONLY = \"dotenv\"\n",
        )
        .await
        .unwrap();
        fs::write(
            project_dir.join(".env.toml"),
            "HTTP_PROXY_PORT = \"3333\"\n",
        )
        .await
        .unwrap();

        enter_project(&guard, &state_dir, &child_dir);

        let user = Config::load_or_init().await.unwrap();
        assert!(!user.is_project_config());
        assert!(!user.env.contains_key("CONFIG_ONLY"));
        assert_eq!(user.presets_dir(), state_dir.join("presets"));
        let config = Config::load_read_only().await.unwrap();

        assert_same_path(&config.config_path, project_dir.join("shine.config.toml")).await;
        assert_eq!(config.shine_dir(), state_dir);
        assert_eq!(config.bin_dir(), state_dir.join("bin"));
        assert_same_path(config.presets_dir(), &project_dir).await;
        assert_eq!(
            config.env.get("HTTP_PROXY_PORT").map(String::as_str),
            Some("2222")
        );
        assert_eq!(
            config.env.get("CONFIG_ONLY").map(String::as_str),
            Some("config")
        );
        assert_eq!(
            config.env.get("DOTENV_ONLY").map(String::as_str),
            Some("dotenv")
        );

        drop(guard);
        fs::remove_dir_all(&project_dir).await.unwrap();
        fs::remove_dir_all(&state_dir).await.unwrap();
    }

    #[tokio::test(flavor = "current_thread")]
    async fn user_env_and_project_env_keep_independent_inputs_and_descriptions() {
        use crate::config::{EnvLayerKind, EnvWriteOptions, EnvWritePlan};
        let guard = env_lock();
        let root = make_temp_dir().await;
        let state = root.join("state");
        let project = root.join("project");
        fs::create_dir_all(state.join("shared")).await.unwrap();
        fs::create_dir(&project).await.unwrap();
        fs::write(
            state.join("config.toml"),
            "presets_overlay_dir='shared'\n[env]\nK='config'\n",
        )
        .await
        .unwrap();
        fs::write(
            state.join("shared/shine.env.toml"),
            "K={value='overlay',description='shared'}\n",
        )
        .await
        .unwrap();
        fs::write(state.join("shine.env.toml"), "K='user'\n")
            .await
            .unwrap();
        let marker = project.join("shine.config.toml");
        fs::write(&marker, "[env]\nK={value='project',description=''}\n")
            .await
            .unwrap();
        fs::write(project.join("shine.env.toml"), "K='local'\n")
            .await
            .unwrap();
        enter_project(&guard, &state, &project);
        let options = EnvWriteOptions {
            global: true,
            ..Default::default()
        };
        let user = options.load_config().await.unwrap();
        let execution = Config::load_read_only().await.unwrap();
        assert_eq!(user.env_layers.len(), 4);
        assert_eq!(user.env["K"], "user");
        assert_eq!(user.env_descriptions["K"], "shared");
        assert_eq!(user.env_description_sources["K"], EnvLayerKind::Overlay);
        assert_eq!(
            user.env_value_layer("K").unwrap().kind,
            EnvLayerKind::GlobalEnv
        );
        assert!(
            user.config_inputs
                .iter()
                .all(|i| i.path.starts_with(&state))
        );
        assert_eq!(execution.env_layers.len(), 6);
        assert_eq!(execution.env["K"], "local");
        assert_eq!(execution.env_descriptions["K"], "");
        assert_eq!(
            execution.env_description_sources["K"],
            EnvLayerKind::ProjectConfig
        );
        assert_eq!(
            execution.env_value_layer("K").unwrap().kind,
            EnvLayerKind::ProjectEnv
        );
        assert_eq!(execution.config_inputs.len(), user.config_inputs.len() + 2);
        assert!(execution.config_inputs.starts_with(&user.config_inputs));
        assert!(!state.join("bin").exists());
        let plan = EnvWritePlan::prepare(&user, "K", &options, false)
            .await
            .unwrap();
        fs::write(&marker, "[broken").await.unwrap();
        plan.commit(&user, "K", Some("edited")).await.unwrap();
        let reloaded = plan.reload().await.unwrap();
        assert_eq!(reloaded.env["K"], "user");
        assert!(reloaded.project_env_layers().await.is_err());
        fs::remove_file(state.join("config.toml")).await.unwrap();
        assert!(plan.reload().await.is_err());
        drop(guard);
        fs::remove_dir_all(root).await.unwrap();
    }

    #[tokio::test(flavor = "current_thread")]
    async fn load_global_runtime_ignores_project_config() {
        let guard = env_lock();
        let project_dir = make_temp_dir().await;
        let child_dir = project_dir.join("subdir");
        fs::create_dir_all(&child_dir).await.unwrap();
        let state_dir = make_temp_dir().await;
        fs::write(
            project_dir.join("shine.config.toml"),
            "schema_version = 7\npresets_dir = \".\"\n",
        )
        .await
        .unwrap();
        fs::write(
            state_dir.join("config.toml"),
            "schema_version = 0\nlast_cleared_schema_version = 0\n",
        )
        .await
        .unwrap();

        set_config_dir(&guard, &state_dir);
        std::env::set_current_dir(&child_dir).unwrap();

        let config = Config::load_or_init().await.unwrap();

        assert_same_path(config.config_path(), state_dir.join("config.toml")).await;
        assert_eq!(config.schema_version, 0);
        assert_eq!(config.last_cleared_schema_version, Some(0));
        assert_eq!(config.shine_dir(), state_dir);

        drop(guard);
        fs::remove_dir_all(&project_dir).await.unwrap();
        fs::remove_dir_all(&state_dir).await.unwrap();
    }

    #[tokio::test(flavor = "current_thread")]
    async fn load_global_runtime_for_dry_run_does_not_create_state() {
        let guard = env_lock();
        let dir = std::env::temp_dir().join(format!("shine-dry-run-{}", uuid::Uuid::new_v4()));
        assert!(!dir.exists());

        set_config_dir(&guard, &dir);

        let config = Config::load_global_runtime_for_dry_run().await.unwrap();

        assert_eq!(config.config_path(), dir.join("config.toml"));
        assert_eq!(config.schema_version, CURRENT_RUNTIME_SCHEMA_VERSION);
        assert!(!dir.exists(), "dry-run loader must not create state dir");
    }

    #[tokio::test(flavor = "current_thread")]
    async fn load_global_runtime_for_dry_run_ignores_removed_global_env_file() {
        let guard = env_lock();
        let dir = make_temp_dir().await;
        let removed_path = dir.join("env.toml");
        fs::write(&removed_path, "CUSTOM_TOKEN = \"abc\"\n")
            .await
            .unwrap();

        set_config_dir(&guard, &dir);

        let config = Config::load_global_runtime_for_dry_run().await.unwrap();

        assert_eq!(config.config_path(), dir.join("config.toml"));
        assert!(removed_path.exists());
        assert!(!dir.join("config.toml").exists());

        fs::remove_dir_all(&dir).await.unwrap();
    }

    #[tokio::test(flavor = "current_thread")]
    async fn global_config_with_presets_dir_remains_global_config() {
        let guard = env_lock();
        let home_dir = make_temp_dir().await;
        let shine_dir = home_dir.join(".shine");
        let child_dir = shine_dir.join("presets/shell/proxy");
        let external_presets = make_temp_dir().await.join("presets");
        fs::create_dir_all(&child_dir).await.unwrap();
        fs::create_dir_all(&external_presets).await.unwrap();
        fs::write(
            shine_dir.join("config.toml"),
            format!(
                "schema_version = 1\npresets_dir = {}\n",
                toml::Value::String(external_presets.to_string_lossy().into_owned())
            ),
        )
        .await
        .unwrap();

        // SAFETY: guard holds env_lock across config discovery.
        unsafe {
            std::env::set_var("HOME", &home_dir);
            std::env::remove_var("SHINE_CONFIG_DIR");
            std::env::remove_var("SHINE_PRESETS");
        }
        std::env::set_current_dir(&child_dir).unwrap();

        let config = Config::load_or_init().await.unwrap();

        assert_same_path(config.config_path(), shine_dir.join("config.toml")).await;
        assert!(
            !config.is_project_config,
            "global config.toml must not be treated as a project config"
        );
        assert_same_path(config.presets_dir(), &external_presets).await;

        drop(guard);
        fs::remove_dir_all(&home_dir).await.unwrap();
        fs::remove_dir_all(external_presets.parent().unwrap())
            .await
            .unwrap();
    }

    #[tokio::test(flavor = "current_thread")]
    async fn load_or_init_ignores_generic_project_config_and_dotenv() {
        let guard = env_lock();
        let project_dir = make_temp_dir().await;
        let child_dir = project_dir.join("subdir");
        fs::create_dir_all(&child_dir).await.unwrap();
        let state_dir = make_temp_dir().await;
        fs::write(
            project_dir.join("config.toml"),
            "presets_dir = \".\"\n[env]\nHTTP_PROXY_PORT = \"1111\"\n",
        )
        .await
        .unwrap();
        fs::write(
            project_dir.join(".env.toml"),
            "HTTP_PROXY_PORT = \"3333\"\n",
        )
        .await
        .unwrap();

        enter_project(&guard, &state_dir, &child_dir);

        let config = Config::load_or_init().await.unwrap();

        assert_same_path(&config.config_path, state_dir.join("config.toml")).await;
        assert!(!config.is_project_config);
        assert_same_path(config.presets_dir(), state_dir.join("presets")).await;
        assert_eq!(
            config.env.get("HTTP_PROXY_PORT").map(String::as_str),
            Some("6152")
        );

        drop(guard);
        fs::remove_dir_all(&project_dir).await.unwrap();
        fs::remove_dir_all(&state_dir).await.unwrap();
    }

    #[tokio::test(flavor = "current_thread")]
    async fn project_init_preserves_a_config_created_while_waiting_for_its_lock() {
        let _environment = env_lock();
        let dir = make_temp_dir().await;
        std::env::set_current_dir(&dir).unwrap();
        let path = dir.join(PROJECT_CONFIG_FILE);
        let lock = super::super::env_write::lock_target(&path).await.unwrap();
        let init = Config::init_current_dir_config();
        tokio::pin!(init);
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(50), &mut init)
                .await
                .is_err()
        );
        let winner = "# keep exact bytes\nproject_option = 'existing'\n";
        fs::write(&path, winner).await.unwrap();
        drop(lock);
        assert!(init.await.is_err());
        assert_eq!(fs::read(&path).await.unwrap(), winner.as_bytes());
        drop(_environment);
        fs::remove_dir_all(dir).await.unwrap();
    }

    #[tokio::test(flavor = "current_thread")]
    async fn init_current_dir_config_ignores_generic_config_and_refuses_existing_shine_config() {
        let guard = env_lock();
        let project_dir = make_temp_dir().await;
        fs::write(
            project_dir.join("config.toml"),
            "presets_dir = \"other-tool\"\n",
        )
        .await
        .unwrap();
        std::env::set_current_dir(&project_dir).unwrap();

        let path = Config::init_current_dir_config().await.unwrap();
        assert_eq!(
            path.file_name().and_then(|name| name.to_str()),
            Some("shine.config.toml")
        );
        assert_same_path(path.parent().unwrap(), &project_dir).await;

        let content = fs::read_to_string(&path).await.unwrap();
        let parsed: toml::Table = toml::from_str(&content).unwrap();
        assert_eq!(
            parsed.get("presets_dir").and_then(|value| value.as_str()),
            Some(".")
        );
        assert!(
            !parsed.contains_key("schema_version"),
            "project config must not persist runtime schema_version"
        );
        assert!(
            !parsed.contains_key("last_cleared_schema_version"),
            "project config must not persist runtime clear state"
        );

        let err = Config::init_current_dir_config().await.unwrap_err();
        assert!(
            err.to_string().contains("already exists"),
            "error should refuse overwrite: {err:#}"
        );

        drop(guard);
        fs::remove_dir_all(&project_dir).await.unwrap();
    }

    #[tokio::test(flavor = "current_thread")]
    async fn project_config_save_removes_runtime_schema_fields() {
        let guard = env_lock();
        let project_dir = make_temp_dir().await;
        let state_dir = make_temp_dir().await;
        fs::write(
            project_dir.join("shine.config.toml"),
            "schema_version = 0\nlast_cleared_schema_version = 0\npresets_dir = \".\"\n",
        )
        .await
        .unwrap();

        set_config_dir(&guard, &state_dir);
        std::env::set_current_dir(&project_dir).unwrap();

        let config = Config::load_read_only().await.unwrap();
        assert_eq!(config.schema_version, CURRENT_RUNTIME_SCHEMA_VERSION);
        assert_eq!(config.last_cleared_schema_version, None);

        config.save().await.unwrap();

        let content = fs::read_to_string(project_dir.join("shine.config.toml"))
            .await
            .unwrap();
        let parsed: toml::Table = toml::from_str(&content).unwrap();
        assert_eq!(
            parsed.get("presets_dir").and_then(|value| value.as_str()),
            Some(".")
        );
        assert!(!parsed.contains_key("schema_version"));
        assert!(!parsed.contains_key("last_cleared_schema_version"));

        drop(guard);
        fs::remove_dir_all(&project_dir).await.unwrap();
        fs::remove_dir_all(&state_dir).await.unwrap();
    }

    #[tokio::test(flavor = "current_thread")]
    async fn project_config_without_presets_dir_inherits_global_config() {
        let guard = env_lock();
        let project_dir = make_temp_dir().await;
        let home_dir = make_temp_dir().await;
        let state_dir = home_dir.join(".shine");
        fs::create_dir_all(&state_dir).await.unwrap();
        let global_presets = state_dir.join("shared-presets");
        fs::create_dir_all(&global_presets).await.unwrap();
        fs::write(
            state_dir.join("config.toml"),
            "presets_dir = \"shared-presets\"\ngpg_recipients = [\"global-key\"]\n",
        )
        .await
        .unwrap();
        fs::write(
            project_dir.join("shine.config.toml"),
            "[env]\nLOCAL = \"yes\"\n",
        )
        .await
        .unwrap();

        // SAFETY: guard holds env_lock across config discovery.
        unsafe {
            std::env::set_var("HOME", &home_dir);
            std::env::remove_var("SHINE_CONFIG_DIR");
            std::env::remove_var("SHINE_PRESETS");
        }
        std::env::set_current_dir(&project_dir).unwrap();

        let config = Config::load_read_only().await.unwrap();
        assert_same_path(config.presets_dir(), &global_presets).await;
        assert_eq!(config.gpg_recipients, ["global-key"]);
        assert!(config.is_external_presets);

        drop(guard);
        fs::remove_dir_all(&project_dir).await.unwrap();
        fs::remove_dir_all(&home_dir).await.unwrap();
    }

    #[tokio::test(flavor = "current_thread")]
    async fn project_config_merges_layers_and_saves_only_local_changes() {
        let guard = env_lock();
        let project_dir = make_temp_dir().await;
        let state_dir = make_temp_dir().await;
        fs::create_dir_all(project_dir.join("project-presets"))
            .await
            .unwrap();
        fs::write(
            state_dir.join("config.toml"),
            "presets_dir = \"global-presets\"\ngpg_recipients = [\"global-key\"]\n[env]\nGLOBAL = \"config\"\nSHARED = \"global-config\"\n",
        )
        .await
        .unwrap();
        fs::write(
            state_dir.join("shine.env.toml"),
            "SHARED = \"global-env\"\nGLOBAL_FILE = \"yes\"\n",
        )
        .await
        .unwrap();
        fs::write(
            project_dir.join("shine.config.toml"),
            "presets_dir = \"project-presets\"\n[env]\nPROJECT = \"config\"\nSHARED = \"project-config\"\n",
        )
        .await
        .unwrap();
        fs::write(
            project_dir.join("shine.env.toml"),
            "SHARED = \"project-env\"\nPROJECT_FILE = \"yes\"\n",
        )
        .await
        .unwrap();

        enter_project(&guard, &state_dir, &project_dir);

        let mut config = Config::load_read_only().await.unwrap();
        assert_same_path(config.presets_dir(), project_dir.join("project-presets")).await;
        assert_eq!(config.env.get("GLOBAL").map(String::as_str), Some("config"));
        assert_eq!(
            config.env.get("PROJECT").map(String::as_str),
            Some("config")
        );
        assert_eq!(
            config.env.get("GLOBAL_FILE").map(String::as_str),
            Some("yes")
        );
        assert_eq!(
            config.env.get("PROJECT_FILE").map(String::as_str),
            Some("yes")
        );
        assert_eq!(
            config.env.get("SHARED").map(String::as_str),
            Some("project-env")
        );

        config.env.insert("ADDED".into(), "new".into());
        config.save().await.unwrap();
        let saved = fs::read_to_string(project_dir.join("shine.config.toml"))
            .await
            .unwrap();
        let table: toml::Table = toml::from_str(&saved).unwrap();
        assert_eq!(
            table.get("presets_dir").and_then(toml::Value::as_str),
            Some("project-presets")
        );
        assert!(!table.contains_key("gpg_recipients"));
        let env = table.get("env").and_then(toml::Value::as_table).unwrap();
        assert_eq!(env.get("ADDED").and_then(toml::Value::as_str), Some("new"));
        assert!(!env.contains_key("GLOBAL"));
        assert!(!env.contains_key("GLOBAL_FILE"));
        assert!(!env.contains_key("PROJECT_FILE"));

        drop(guard);
        fs::remove_dir_all(&project_dir).await.unwrap();
        fs::remove_dir_all(&state_dir).await.unwrap();
    }

    #[tokio::test(flavor = "current_thread")]
    async fn project_config_overrides_age_backend_settings() {
        let guard = env_lock();
        let project_dir = make_temp_dir().await;
        let state_dir = make_temp_dir().await;
        fs::write(
            state_dir.join("config.toml"),
            "hybrid_decrypt_backend = \"gpg\"\nsecret_backend = \"gpg\"\nage_recipients = [\"age1global\"]\nage_identity = \"~/.shine/age/global.txt\"\n",
        )
        .await
        .unwrap();
        fs::write(
            project_dir.join("shine.config.toml"),
            "hybrid_decrypt_backend = \"age\"\npresets_dir = \".\"\nsecret_backend = \"age\"\nage_recipients = [\"age1project-a\", \"age1project-b\"]\n",
        )
        .await
        .unwrap();

        enter_project(&guard, &state_dir, &project_dir);

        let config = Config::load_read_only().await.unwrap();

        assert_eq!(config.secret_backend.as_deref(), Some("age"));
        assert_eq!(config.hybrid_decrypt_backend.as_deref(), Some("gpg"));
        config.save().await.unwrap();
        let saved = fs::read_to_string(config.config_path()).await.unwrap();
        assert!(!saved.contains("hybrid_decrypt_backend"));
        assert_eq!(
            config.age_recipients,
            vec!["age1project-a".to_string(), "age1project-b".to_string()]
        );
        // age_identity is absent from the project override, so the global value persists.
        assert_eq!(
            config.age_identity.as_deref(),
            Some("~/.shine/age/global.txt")
        );
        assert!(!config.project_overrides_age_identities());

        drop(guard);
        fs::remove_dir_all(&project_dir).await.unwrap();
        fs::remove_dir_all(&state_dir).await.unwrap();
    }

    #[tokio::test(flavor = "current_thread")]
    async fn project_age_identities_replace_the_global_identity_set() {
        let guard = env_lock();
        let project_dir = make_temp_dir().await;
        let state_dir = make_temp_dir().await;
        fs::write(
            state_dir.join("config.toml"),
            "age_identity = \"global-primary.txt\"\nage_identities = [\"global-extra.txt\"]\n",
        )
        .await
        .unwrap();
        fs::write(
            project_dir.join("shine.config.toml"),
            "presets_dir = \".\"\nage_identities = [\"project-phone.txt\", \"project-recovery.txt\"]\n",
        )
        .await
        .unwrap();

        enter_project(&guard, &state_dir, &project_dir);

        let config = Config::load_read_only().await.unwrap();
        assert!(config.age_identity.is_none());
        assert_eq!(
            config.age_identities,
            vec![
                "project-phone.txt".to_string(),
                "project-recovery.txt".to_string()
            ]
        );
        assert!(config.project_overrides_age_identities());

        drop(guard);
        fs::remove_dir_all(&project_dir).await.unwrap();
        fs::remove_dir_all(&state_dir).await.unwrap();
    }
}
