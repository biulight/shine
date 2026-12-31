use crate::shells::ShellType;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

mod discovery;
mod env_layer;
mod env_resolution;
pub(crate) mod env_write;
pub use env_resolution::{ConfigInput, EnvLayer, EnvLayerKind};
pub use env_write::{EnvWriteOptions, EnvWritePlan};
mod identity;
mod load;
mod save;
mod write;
#[cfg(test)]
pub(crate) use write::lock_runtime;
pub(crate) use write::{ConfigTarget, ConfigWriteGuard, RuntimeWriteGuard};

pub use discovery::anchor_path_overrides;
pub(crate) use discovery::{
    PresetRoot, ReadOnlyRuntimePaths, config_dir_override, discover_migration_paths,
    discover_runtime_paths_read_only, find_project_config, resolve_config_path,
};
use env_layer::deserialize_env_values;

pub use crate::home::{full_expand, full_expand_with_home, tilde_expand};
pub use env_layer::{validate_env_override_file, write_env_override_entry};

const GLOBAL_CONFIG_FILE: &str = "config.toml";
const PROJECT_CONFIG_FILE: &str = "shine.config.toml";
const PROJECT_ENV_FILE: &str = "shine.env.toml";

/// Pre-configuration commands must not discover projects or parse user settings.
pub(crate) fn early_runtime_dir() -> anyhow::Result<PathBuf> {
    match config_dir_override() {
        Some(path) => Ok(path),
        None => Ok(crate::home::default_config_and_presets_dir()?.0),
    }
}

// TOML errors can retain source excerpts and include supplied values in their
// messages. Keep caller-owned file/field context, but discard the parser chain.
pub(crate) fn config_parse_error<E>(_: E) -> anyhow::Error {
    anyhow::anyhow!("TOML parse error in configuration (contents omitted)")
}

pub const CURRENT_RUNTIME_SCHEMA_VERSION: u32 = 3;

pub const DEFAULT_ENV_VARS: &[(&str, &str)] = &[
    ("HTTP_PROXY_PORT", "6152"),
    ("SOCKS5_PROXY_PORT", "6153"),
    ("PROXY_HOST", "127.0.0.1"),
    ("PROXY_NO_PROXY", "localhost,127.0.0.1,::1"),
    ("IMAGE_QUALITY", "80"),
    ("IMAGE_MAX_WIDTH", "1920"),
    ("IMAGE_MAX_HEIGHT", "1080"),
    ("GHOSTTY_BG_LIGHT", ""),
    ("GHOSTTY_BG_DARK", ""),
];

pub fn default_env_map() -> BTreeMap<String, String> {
    DEFAULT_ENV_VARS
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect()
}

fn default_sync_terminal_theme() -> bool {
    true
}

fn default_shell_type() -> ShellType {
    crate::shells::get_shell().unwrap_or_default()
}

fn is_true(value: &bool) -> bool {
    *value
}

pub use shine_core::runtime::ExternalShellMode;

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
#[serde(rename_all = "lowercase")]
pub enum ProxySource {
    Inherit,
    Project,
}

impl ProxySource {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Inherit => "inherit",
            Self::Project => "project",
        }
    }
}

// A rule has exactly one wire format. In particular, a partial new grant must
// never fall back to a legacy mapping just because it also contains "with".
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(untagged, deny_unknown_fields)]
pub(crate) enum ProxyMapping {
    Legacy {
        with: Vec<String>,
    },
    Bound {
        grant_id: String,
        mappings: Vec<String>,
        source: ProxySource,
    },
}

/// A stored proxy rule. Only the user scope may supply an authorization.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct EnvProxyRule {
    pub command: String,
    #[serde(flatten)]
    pub(crate) mapping: ProxyMapping,
    /// Whether the proxy injects its configured values. Disabled proxies still
    /// forward to their recorded target without resolving any secret.
    #[serde(default = "default_env_proxy_enabled", skip_serializing_if = "is_true")]
    pub enabled: bool,
}

impl EnvProxyRule {
    pub(crate) fn legacy(command: &str, with: Vec<String>, enabled: bool) -> Self {
        Self {
            command: command.into(),
            mapping: ProxyMapping::Legacy { with },
            enabled,
        }
    }

    pub(crate) fn mappings(&self) -> &[String] {
        match &self.mapping {
            ProxyMapping::Legacy { with } => with,
            ProxyMapping::Bound { mappings, .. } => mappings,
        }
    }

    pub(crate) fn is_bound(&self) -> bool {
        matches!(self.mapping, ProxyMapping::Bound { .. })
    }

    pub(crate) fn matches_command(&self, command: &str, windows: bool) -> bool {
        self.command == command || (windows && self.command.eq_ignore_ascii_case(command))
    }

    pub(crate) fn unique<'a>(rules: &'a [Self], command: &str) -> anyhow::Result<Option<&'a Self>> {
        Self::unique_for_platform(rules, command, cfg!(windows))
    }

    pub(crate) fn unique_for_platform<'a>(
        rules: &'a [Self],
        command: &str,
        windows: bool,
    ) -> anyhow::Result<Option<&'a Self>> {
        let mut matches = rules
            .iter()
            .filter(|rule| rule.matches_command(command, windows));
        let first = matches.next();
        anyhow::ensure!(
            matches.next().is_none(),
            "ambiguous proxy rules; review duplicate entries for this command"
        );
        Ok(first)
    }
}

fn default_env_proxy_enabled() -> bool {
    true
}

fn is_snapshot_mode(value: &ExternalShellMode) -> bool {
    *value == ExternalShellMode::Snapshot
}

/// Presence only. Retired project settings can restrict an operation, never supply policy.
#[derive(Clone, Debug, Default)]
pub(crate) struct LegacyProject {
    pub source: bool,
    pub overlay: bool,
    pub installation: bool,
    pub identity: bool,
    pub gpg_key: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Config {
    /// Presets directory - computed at runtime, not serialized
    #[serde(skip)]
    presets_dir: PathBuf,
    /// Bin directory for symlinks - computed from home
    #[serde(skip)]
    bin_dir: PathBuf,
    /// Path to the active config file.
    #[serde(skip)]
    config_path: PathBuf,
    /// True when the execution view includes a project configuration.
    #[serde(skip)]
    is_project_config: bool,
    /// A Workspace and explicit --with values can depend on different projects.
    #[serde(skip)]
    project_checks: Vec<load::ProjectCheck>,
    /// Original user file plus the effective user config at load time.
    /// Used to avoid materializing inherited env and configuration values when saving.
    #[serde(skip)]
    save_state: Option<ConfigSaveState>,
    #[serde(skip)]
    pub(crate) legacy_project: LegacyProject,
    /// Shared by workspace and broker clones, never persisted across invocations.
    #[serde(skip)]
    identity_review: identity::Review,
    /// Self uninstall reviews account startup files together after domain cleanup.
    #[serde(skip)]
    pub(crate) defer_shell_loaders: bool,
    /// Directory used for shine runtime state.
    #[serde(skip)]
    shine_dir: PathBuf,
    #[serde(skip)]
    write_runtime: Option<crate::lifecycle_plan::RuntimeDirectory>,
    #[serde(skip)]
    pub home_dir: PathBuf,
    #[serde(default)]
    pub schema_version: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_cleared_schema_version: Option<u32>,
    #[serde(skip, default = "default_shell_type")]
    pub shell_type: ShellType,
    /// Optional persistent presets_dir override stored in user settings.
    /// Takes priority over runtime defaults unless SHINE_PRESETS is set.
    #[serde(
        rename = "presets_dir",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub presets_dir_override: Option<PathBuf>,
    /// Deployment policy for shell commands sourced from an external presets directory.
    /// Snapshot mode is the safe default; live mode is an explicit preset-development opt-in.
    #[serde(default, skip_serializing_if = "is_snapshot_mode")]
    pub external_shell_mode: ExternalShellMode,
    /// Optional overlay directory merged over the active presets source.
    #[serde(
        rename = "presets_overlay_dir",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub presets_overlay_dir_override: Option<PathBuf>,
    /// Optional Git URL for a shine-managed overlay. When set (and no explicit
    /// `presets_overlay_dir` is configured), shine owns the overlay checkout at
    /// `<shine_dir>/overlay`, cloning it `--depth 1` on `shine preset pull` and keeping
    /// it as an always-latest mirror of the remote tip.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub presets_overlay_git: Option<String>,
    /// Optional branch to track for `presets_overlay_git`. When unset, the
    /// remote's default branch is used.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub presets_overlay_git_branch: Option<String>,
    /// Resolved `<shine_dir>/overlay` path when `presets_overlay_git` is set.
    /// Computed at load time, never serialized. `None` when no Git overlay is
    /// configured.
    #[serde(skip)]
    managed_overlay_dir: Option<PathBuf>,
    /// Optional override for the default destination root used by `shine app install`
    /// when a preset file carries no `shine-dest:` annotation.
    /// Defaults to `~/.config` when not set.
    #[serde(
        rename = "app_default_dest_root",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub app_default_dest_root_override: Option<PathBuf>,
    /// Read presets from disk for an explicit source or a custom runtime default.
    /// Shell deployment then follows `external_shell_mode`.
    #[serde(skip)]
    pub is_external_presets: bool,
    /// The implicit state-local presets directory can be absent before first use.
    #[serde(skip)]
    pub(crate) allow_missing_presets_root: bool,
    /// Retired coarse App trust flag, read only to emit a migration warning.
    #[serde(rename = "allow_app_hooks", default, skip_serializing)]
    pub legacy_allow_app_hooks: bool,
    /// Retired coarse Sys trust flag, read only to emit a migration warning.
    #[serde(rename = "allow_sys_code", default, skip_serializing)]
    pub legacy_allow_sys_code: bool,
    /// Whether the managed sys `pre` profile auto-syncs the terminal theme
    /// (`shine theme sync --auto`) on interactive shell startup. Defaults to
    /// `true`. The `SHINE_SYNC_TERMINAL_THEME` env var overrides this at
    /// runtime regardless of value (docs/terminal-theme-sync-prd.md §5).
    /// Deliberately not project-overridable: this is a terminal/session-level
    /// toggle, not something that varies per project.
    #[serde(
        default = "default_sync_terminal_theme",
        skip_serializing_if = "is_true"
    )]
    pub sync_terminal_theme: bool,
    /// Path where `shine self install` last copied the binary.
    /// When set, `shine self upgrade` will try to sync the new binary there automatically.
    #[serde(
        rename = "self_install_dest",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub self_install_dest: Option<PathBuf>,
    /// Default GPG recipients used by `shine env secret encrypt`/`seal` when
    /// neither `-r/--recipient` nor a workspace GPG recipient list is given.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub gpg_recipients: Vec<String>,
    #[serde(
        rename = "gpg_key_id",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub legacy_gpg_key_id: Option<String>,
    /// Selects the default [`crate::secret::BackendKind`] used by `shine env
    /// encrypt`/`seal` when neither `-r/--recipient` nor a workspace backend
    /// override is given. Absent means GPG. Decryption never consults this
    /// field — it is resolved purely from the ciphertext's backend tag.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secret_backend: Option<String>,
    /// Global default for hybrid envelopes; shared project config cannot override it.
    /// Local workspace handlers may apply a personal shine.config.local.toml override.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hybrid_decrypt_backend: Option<String>,
    /// Default age recipients (`age1...` / `age1tag1...`) used by `shine env
    /// encrypt`/`seal` when the age backend is active and no `-r/--recipient`
    /// is given. Encrypting to every team member's recipient lets any of them
    /// decrypt the resulting ciphertext with their own identity.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub age_recipients: Vec<String>,
    /// Legacy primary age identity file used to decrypt `age:`-tagged secrets.
    /// The file may itself contain multiple identity lines. Defaults to
    /// `<shine_dir>/age/identity.txt` when unset and that file exists.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub age_identity: Option<String>,
    /// Additional age identity files. These are merged after `age_identity`
    /// and allow hardware-backed identities to coexist without copying them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub age_identities: Vec<String>,
    /// Environment variables substituted into template-enabled presets.
    #[serde(default, deserialize_with = "deserialize_env_values")]
    pub env: BTreeMap<String, String>,
    /// Command-specific, explicitly allow-listed secret injection rules.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub env_proxy: Vec<EnvProxyRule>,
    /// Legacy project rules are restrictions only. Keep duplicates for conflict detection.
    #[serde(skip)]
    pub(crate) project_env_proxy: Vec<EnvProxyRule>,
    /// Only proxy operations interpret project restrictions. Never serialize them as user settings.
    #[serde(skip)]
    pub(crate) project_proxy: Option<toml::Value>,
    /// Per-variable descriptions read from detailed `[env]` entries.
    #[serde(skip)]
    pub env_descriptions: BTreeMap<String, String>,
    /// Effective value sources, including builtin and configuration layers.
    #[serde(skip)]
    pub env_override_sources: BTreeMap<String, EnvOverrideSource>,
    #[serde(skip)]
    pub env_description_sources: BTreeMap<String, EnvLayerKind>,
    #[serde(skip)]
    pub env_layers: Vec<EnvLayer>,
    #[serde(skip)]
    pub config_inputs: Vec<ConfigInput>,
    #[serde(skip)]
    pub(crate) env_pending: BTreeMap<String, Option<String>>,
}

/// Identifies the layer currently supplying an env key's effective value.
/// Builtin sources have an empty path; file sources retain their actual path.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EnvOverrideSource {
    pub path: PathBuf,
    /// Which override layer `path` belongs to. Drives the source labels in
    /// `shine env list`; `is_managed_overlay` further distinguishes the two
    /// `Overlay` variants.
    pub kind: EnvOverrideKind,
    /// `true` when `path` is inside the shine-managed Git overlay checkout
    /// (force-mirrored, read-only per ADR 0010) rather than the global/project
    /// override file or a manual overlay directory.
    pub is_managed_overlay: bool,
}

/// Compatibility source labels; precedence is defined by `EnvLayerKind`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EnvOverrideKind {
    /// Global `<shine_dir>/shine.env.toml`.
    Global,
    Builtin,
    GlobalConfig,
    ProjectConfig,
    /// Overlay `<overlay_dir>/shine.env.toml` (managed-git or manual overlay).
    Overlay,
    /// Project `<project_root>/shine.env.toml`.
    Project,
}

#[derive(Clone, Debug)]
struct ConfigSaveState {
    original: toml::Table,
    loaded: toml::Table,
}

impl Config {
    pub fn presets_dir(&self) -> &Path {
        &self.presets_dir
    }

    pub fn bin_dir(&self) -> &Path {
        &self.bin_dir
    }

    pub fn shine_dir(&self) -> &Path {
        &self.shine_dir
    }

    pub fn config_path(&self) -> &Path {
        &self.config_path
    }

    /// Global configuration path, even when a project configuration is active.
    pub fn global_config_path(&self) -> PathBuf {
        self.shine_dir.join(GLOBAL_CONFIG_FILE)
    }

    /// Whether configuration was discovered from a project `shine.config.toml`.
    pub fn is_project_config(&self) -> bool {
        self.is_project_config
    }

    /// Directory where template-rendered shell scripts are written.
    /// Always inside shine_dir so it is never confused with user-owned presets.
    pub fn rendered_dir(&self) -> PathBuf {
        self.shine_dir().join("rendered")
    }

    /// Shine-owned snapshots of external shell categories.
    #[cfg(test)]
    pub(crate) fn installed_shell_dir(&self) -> PathBuf {
        self.shine_dir().join("installed").join("shell")
    }

    pub fn app_default_dest_root(&self) -> PathBuf {
        match &self.app_default_dest_root_override {
            Some(p) => {
                let s = p.to_str().unwrap_or("~/.config");
                PathBuf::from(tilde_expand(s))
            }
            None => self.home_dir.join(".config"),
        }
    }

    pub fn new_for_test(dir: &Path) -> Self {
        Self {
            config_path: dir.join("config.toml"),
            is_project_config: false,
            project_checks: Vec::new(),
            save_state: None,
            legacy_project: LegacyProject::default(),
            identity_review: Default::default(),
            defer_shell_loaders: false,
            shine_dir: dir.to_path_buf(),
            write_runtime: None,
            presets_dir: dir.join("presets"),
            bin_dir: dir.join("bin"),
            home_dir: dir.to_path_buf(),
            schema_version: CURRENT_RUNTIME_SCHEMA_VERSION,
            last_cleared_schema_version: None,
            shell_type: default_shell_type(),
            presets_dir_override: None,
            external_shell_mode: ExternalShellMode::Snapshot,
            presets_overlay_dir_override: None,
            presets_overlay_git: None,
            presets_overlay_git_branch: None,
            managed_overlay_dir: None,
            app_default_dest_root_override: None,
            is_external_presets: false,
            allow_missing_presets_root: false,
            legacy_allow_app_hooks: false,
            legacy_allow_sys_code: false,
            sync_terminal_theme: default_sync_terminal_theme(),
            self_install_dest: None,
            gpg_recipients: Vec::new(),
            legacy_gpg_key_id: None,
            secret_backend: None,
            hybrid_decrypt_backend: None,
            age_recipients: Vec::new(),
            age_identity: None,
            age_identities: Vec::new(),
            env: default_env_map(),
            env_proxy: Vec::new(),
            project_env_proxy: Vec::new(),
            project_proxy: None,
            env_descriptions: BTreeMap::new(),
            env_override_sources: BTreeMap::new(),
            env_description_sources: BTreeMap::new(),
            env_layers: Vec::new(),
            config_inputs: Vec::new(),
            env_pending: BTreeMap::new(),
        }
    }

    /// Return a clone of this config with `presets_dir_override` replaced.
    pub fn with_presets_dir_override(self, value: Option<PathBuf>) -> Self {
        Self {
            presets_dir_override: value,
            ..self
        }
    }

    pub fn with_external_shell_mode(self, value: ExternalShellMode) -> Self {
        Self {
            external_shell_mode: value,
            ..self
        }
    }

    /// Return a clone of this config with the Git-managed overlay source
    /// replaced. Setting a URL clears any manual `presets_overlay_dir` override
    /// so the two overlay modes never coexist; clearing the URL leaves the
    /// managed checkout on disk untouched.
    pub fn with_presets_overlay_git(self, url: Option<String>, branch: Option<String>) -> Self {
        let managed_overlay_dir = url.as_ref().map(|_| self.shine_dir.join("overlay"));
        Self {
            presets_overlay_dir_override: if url.is_some() {
                None
            } else {
                self.presets_overlay_dir_override
            },
            presets_overlay_git_branch: branch,
            presets_overlay_git: url,
            managed_overlay_dir,
            ..self
        }
    }

    /// Return a clone of this config with `presets_overlay_dir_override` replaced.
    pub fn with_presets_overlay_dir_override(self, value: Option<PathBuf>) -> Self {
        Self {
            presets_overlay_dir_override: value,
            ..self
        }
    }

    /// Effective source for `key`, including builtin and config layers.
    #[cfg(test)]
    fn env_override_source(&self, key: &str) -> Option<&EnvOverrideSource> {
        self.env_override_sources.get(key)
    }

    /// Unlinking a checkout never turns its reserved location into a writable source.
    pub(crate) fn check_manual_directory(&self, directory: &Path) -> anyhow::Result<PathBuf> {
        self.check_manual_outputs(directory, std::iter::empty())
    }

    /// Only resolve the two roots. Export rejects interior links independently
    /// and can supply the exact relative paths it will publish below the root.
    pub(crate) fn check_manual_outputs<'a>(
        &self,
        directory: &Path,
        outputs: impl Iterator<Item = &'a str>,
    ) -> anyhow::Result<PathBuf> {
        crate::persist::check_output_directory(self.shine_dir(), directory, outputs.map(Path::new))
    }

    pub fn active_presets_overlay_dir(&self) -> Option<&Path> {
        self.presets_overlay_dir_override.as_deref().or_else(|| {
            self.managed_overlay_dir
                .as_deref()
                .filter(|dir| dir.exists())
        })
    }

    pub(crate) fn checked_presets_overlay_dir(&self) -> anyhow::Result<Option<&Path>> {
        crate::git_pull::recovery::check_pending(self.shine_dir())?;
        if let Some(dir) = self.presets_overlay_dir_override.as_deref() {
            return Ok(Some(dir));
        }
        let Some(dir) = self.managed_overlay_dir.as_deref() else {
            return Ok(None);
        };
        Ok(Self::managed_overlay_present(dir)?.then_some(dir))
    }

    /// Only an absent checkout permits using the remaining layers. Never
    /// interpret a failed lookup or a replaced checkout as an empty overlay.
    pub(crate) fn managed_overlay_present(dir: &Path) -> anyhow::Result<bool> {
        use anyhow::Context;
        let label = || crate::output::escape_controls(&dir.display().to_string());
        match std::fs::symlink_metadata(dir) {
            Ok(metadata) => {
                #[cfg(windows)]
                let linked = {
                    use std::os::windows::fs::MetadataExt;
                    metadata.file_attributes() & 0x400 != 0
                };
                #[cfg(not(windows))]
                let linked = metadata.file_type().is_symlink();
                anyhow::ensure!(
                    metadata.is_dir() && !linked,
                    "managed overlay must be a regular directory: {}",
                    label()
                );
                Ok(true)
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Err(error) => {
                Err(error).with_context(|| format!("inspecting managed overlay {}", label()))
            }
        }
    }

    /// Git source for a shine-managed overlay, if configured: `(url, branch,
    /// managed_dir)`. Returned regardless of whether the checkout exists yet,
    /// so `shine preset pull` can clone it on first use.
    pub fn overlay_git_source(&self) -> Option<(&str, Option<&str>, &Path)> {
        let url = self.presets_overlay_git.as_deref()?;
        let dir = self.managed_overlay_dir.as_deref()?;
        Some((url, self.presets_overlay_git_branch.as_deref(), dir))
    }

    /// Only the selected Git source participates in pull and overlay info.
    pub(crate) fn active_overlay_git_source(&self) -> Option<(&str, Option<&str>, &Path)> {
        if self.presets_overlay_dir_override.is_some() {
            return None;
        }
        self.overlay_git_source()
    }

    /// Resolve a preset file with the overlay taking precedence over the base source.
    pub fn preset_path(&self, relative: impl AsRef<Path>) -> PathBuf {
        let relative = relative.as_ref();
        if let Some(overlay) = self.active_presets_overlay_dir() {
            let candidate = overlay.join(relative);
            if candidate.exists() {
                return candidate;
            }
        }
        self.presets_dir().join(relative)
    }

    fn resolve_presets_overlay_dir(&mut self, config_dir: &Path) {
        if let Some(path) = self.presets_overlay_dir_override.as_deref() {
            self.presets_overlay_dir_override = Some(resolve_config_path(path, config_dir));
        }
    }

    /// Populate `managed_overlay_dir` from `presets_overlay_git`. Must be called
    /// after `shine_dir` is resolved. The managed overlay always lives at
    /// `<shine_dir>/overlay` so it follows `SHINE_CONFIG_DIR` automatically.
    fn resolve_managed_overlay_dir(&mut self) {
        self.managed_overlay_dir = self
            .presets_overlay_git
            .as_ref()
            .map(|_| self.shine_dir.join("overlay"));
    }
}

impl AsRef<Path> for Config {
    fn as_ref(&self) -> &Path {
        self.shine_dir()
    }
}

/// Print the effective base preset source, optional overlay, and external
/// shell deployment mode. This makes built-in, external, and overlay-backed
/// runs report provenance with the same vocabulary.
pub fn print_presets_note(config: &Config) {
    print_presets_note_with_overlay(config, config.active_presets_overlay_dir());
}

pub(crate) fn print_presets_note_and_get_overlay(config: &Config) -> anyhow::Result<Option<&Path>> {
    let overlay = config.checked_presets_overlay_dir()?;
    print_presets_note_with_overlay(config, overlay);
    Ok(overlay)
}

pub(crate) fn print_presets_note_with_overlay(config: &Config, overlay: Option<&Path>) {
    for line in presets_note_lines_with_overlay(config, overlay) {
        println!("{line}");
    }
}

pub(crate) fn presets_note_lines(config: &Config) -> Vec<String> {
    presets_note_lines_with_overlay(config, config.active_presets_overlay_dir())
}

fn presets_note_lines_with_overlay(config: &Config, overlay: Option<&Path>) -> Vec<String> {
    let mut lines = presets_source_note_lines(config, overlay);
    if config.is_external_presets {
        let deployment = match config.external_shell_mode {
            ExternalShellMode::Snapshot => "snapshot · changes require `shine upgrade`",
            ExternalShellMode::Live => "live · content applies on next invocation",
        };
        lines.push(crate::colors::dim(&crate::colors::shell_deployment_note(
            deployment,
        )));
    }
    lines.push(String::new());
    lines
}

pub(crate) fn presets_source_note_lines(config: &Config, overlay: Option<&Path>) -> Vec<String> {
    let source = if config.is_external_presets {
        crate::colors::external_presets_note(config.presets_dir())
    } else {
        crate::colors::presets_source_note("built-in")
    };
    let mut lines = vec![source];
    if let Some(dir) = overlay {
        lines.push(crate::colors::presets_overlay_note(dir));
    }
    lines
}

impl Default for Config {
    fn default() -> Self {
        let home_dir = crate::home::effective_home_dir();
        let shine_dir = home_dir.join(".shine");

        Self {
            presets_dir: shine_dir.join("presets"),
            bin_dir: shine_dir.join("bin"),
            config_path: shine_dir.join("config.toml"),
            is_project_config: false,
            project_checks: Vec::new(),
            save_state: None,
            legacy_project: LegacyProject::default(),
            identity_review: Default::default(),
            defer_shell_loaders: false,
            shine_dir,
            write_runtime: None,
            home_dir,
            schema_version: CURRENT_RUNTIME_SCHEMA_VERSION,
            last_cleared_schema_version: None,
            shell_type: default_shell_type(),
            presets_dir_override: None,
            external_shell_mode: ExternalShellMode::Snapshot,
            presets_overlay_dir_override: None,
            presets_overlay_git: None,
            presets_overlay_git_branch: None,
            managed_overlay_dir: None,
            app_default_dest_root_override: None,
            is_external_presets: false,
            allow_missing_presets_root: false,
            legacy_allow_app_hooks: false,
            legacy_allow_sys_code: false,
            sync_terminal_theme: default_sync_terminal_theme(),
            self_install_dest: None,
            gpg_recipients: Vec::new(),
            legacy_gpg_key_id: None,
            secret_backend: None,
            hybrid_decrypt_backend: None,
            age_recipients: Vec::new(),
            age_identity: None,
            age_identities: Vec::new(),
            env: BTreeMap::new(),
            env_proxy: Vec::new(),
            project_env_proxy: Vec::new(),
            project_proxy: None,
            env_descriptions: BTreeMap::new(),
            env_override_sources: BTreeMap::new(),
            env_description_sources: BTreeMap::new(),
            env_layers: Vec::new(),
            config_inputs: Vec::new(),
            env_pending: BTreeMap::new(),
        }
    }
}

#[cfg(test)]
pub(super) mod test_util {
    use super::Config;
    use std::path::{Path, PathBuf};

    pub(crate) fn isolated_runtime(root: &Path) -> crate::test_support::TestEnvironmentGuard {
        let guard = crate::test_support::env_lock();
        // SAFETY: the guard serializes and restores these process variables.
        unsafe {
            std::env::set_var("SHINE_CONFIG_DIR", root.join("state"));
            std::env::remove_var("SHINE_PRESETS");
        }
        guard
    }

    /// Config rooted in `dir` with a separate `home` subdirectory, mirroring
    /// the layout most config tests expect. Distinct from
    /// `crate::test_support::test_config`, which roots `home_dir` at `dir`
    /// itself — do not merge the two.
    pub(crate) fn config_in(dir: &Path) -> Config {
        Config {
            home_dir: dir.join("home"),
            ..Config::new_for_test(dir)
        }
    }

    pub(crate) async fn make_temp_dir() -> PathBuf {
        crate::test_support::make_temp_dir("shine-test").await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn proxy_command_case_collisions_are_platform_specific() {
        let rule =
            |command: &str, enabled| EnvProxyRule::legacy(command, vec!["TOKEN".into()], enabled);
        let rules = [rule("Demo", true), rule("demo", false)];
        for name in ["demo", "Demo", "DEMO"] {
            assert!(EnvProxyRule::unique_for_platform(&rules, name, true).is_err());
        }
        assert_eq!(
            EnvProxyRule::unique_for_platform(&rules, "Demo", false).unwrap(),
            Some(&rules[0])
        );
        assert_eq!(
            EnvProxyRule::unique_for_platform(&rules, "demo", false).unwrap(),
            Some(&rules[1])
        );
        assert_eq!(
            EnvProxyRule::unique_for_platform(&rules[1..], "DEMO", true).unwrap(),
            Some(&rules[1])
        );
    }

    #[test]
    fn new_for_test_bin_dir_is_under_root() {
        let dir = std::env::temp_dir().join("shine-test-bin-dir");
        let config = Config::new_for_test(&dir);
        assert_eq!(config.bin_dir(), dir.join("bin"));
    }

    #[test]
    fn git_overlay_is_inactive_until_checkout_exists() {
        let dir = std::env::temp_dir().join(format!("shine-overlay-git-{}", uuid::Uuid::new_v4()));
        let config = Config::new_for_test(&dir)
            .with_presets_overlay_git(Some("https://example.com/o.git".to_string()), None);

        // The source is recorded regardless of on-disk state.
        let (url, branch, managed) = config.overlay_git_source().unwrap();
        assert_eq!(url, "https://example.com/o.git");
        assert_eq!(branch, None);
        assert_eq!(managed, dir.join("overlay"));

        // But the overlay only becomes active once its checkout exists on disk.
        assert!(config.active_presets_overlay_dir().is_none());
        std::fs::create_dir_all(dir.join("overlay")).unwrap();
        assert_eq!(
            config.active_presets_overlay_dir(),
            Some(dir.join("overlay").as_path())
        );

        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn manual_overlay_path_takes_precedence_over_git() {
        let dir = std::env::temp_dir().join(format!("shine-overlay-prec-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(dir.join("overlay")).unwrap();
        let manual = dir.join("manual");
        let config = Config::new_for_test(&dir)
            .with_presets_overlay_git(Some("https://example.com/o.git".to_string()), None)
            .with_presets_overlay_dir_override(Some(manual.clone()));

        assert_eq!(config.active_presets_overlay_dir(), Some(manual.as_path()));

        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn setting_git_overlay_clears_manual_path() {
        let dir = std::env::temp_dir().join("shine-overlay-clear");
        let config = Config::new_for_test(&dir)
            .with_presets_overlay_dir_override(Some(dir.join("manual")))
            .with_presets_overlay_git(
                Some("https://example.com/o.git".to_string()),
                Some("dev".to_string()),
            );

        assert!(config.presets_overlay_dir_override.is_none());
        assert_eq!(
            config.presets_overlay_git.as_deref(),
            Some("https://example.com/o.git")
        );
        assert_eq!(config.overlay_git_source().unwrap().1, Some("dev"));
    }

    #[test]
    fn age_identities_resolve_configured_paths_without_a_default_file() {
        let dir =
            std::env::temp_dir().join(format!("shine-age-identities-{}", uuid::Uuid::new_v4()));
        let mut config = Config::new_for_test(&dir);
        assert!(config.resolved_age_identities().is_empty());
        config.age_identity = Some("   ".into());
        assert!(config.resolved_age_identities().is_empty());

        let primary = dir.join("my-identity.txt");
        let additional = dir.join("additional.txt");
        config.age_identity = Some(primary.to_str().unwrap().into());
        assert_eq!(
            config.resolved_age_identities(),
            std::slice::from_ref(&primary)
        );
        config.age_identities = vec![
            additional.to_str().unwrap().into(),
            primary.to_str().unwrap().into(),
            "  ".into(),
        ];
        assert_eq!(config.resolved_age_identities(), [primary, additional]);
    }
}
