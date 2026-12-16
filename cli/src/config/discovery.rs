use anyhow::{Context, Result};
use serde::{Deserialize, de::DeserializeOwned};
use std::path::{Path, PathBuf};

use super::{ConfigInput, GLOBAL_CONFIG_FILE, PROJECT_CONFIG_FILE, tilde_expand};
use crate::home::default_config_and_presets_dir;

#[derive(Clone, Debug)]
pub(crate) struct ProjectConfig {
    pub(crate) path: PathBuf,
    pub(crate) root: PathBuf,
}

pub(crate) fn find_project_config(start: &Path) -> Result<Option<ProjectConfig>> {
    for root in start.ancestors() {
        let path = root.join(PROJECT_CONFIG_FILE);
        if ConfigInput::is_present(&path)? {
            return Ok(Some(ProjectConfig {
                root: root.to_owned(),
                path,
            }));
        }
    }
    Ok(None)
}

/// Minimal view of a config file used before full `Config` deserialization.
#[derive(Deserialize)]
pub(super) struct MinimalConfig {
    #[serde(default)]
    pub(super) presets_dir: Option<PathBuf>,
    #[serde(default)]
    pub(super) presets_overlay_dir: Option<PathBuf>,
    #[serde(default)]
    pub(super) presets_overlay_git: Option<String>,
    #[serde(default)]
    pub(super) schema_version: u32,
}

pub(super) fn read_minimal_config(content: &str) -> anyhow::Result<MinimalConfig> {
    toml::from_str(content).map_err(super::config_parse_error)
}

/// Anchor explicit paths before any child can change cwd.
///
/// # Safety
/// Call only during single-threaded startup, before any concurrent environment access.
pub unsafe fn anchor_path_overrides(config_dir: Option<&std::ffi::OsStr>) -> Result<()> {
    for (name, argument) in [("SHINE_CONFIG_DIR", config_dir), ("SHINE_PRESETS", None)] {
        let Some(value) = argument
            .map(std::ffi::OsString::from)
            .or_else(|| std::env::var_os(name))
        else {
            continue;
        };
        let label = if argument.is_some() {
            "--config-dir"
        } else {
            name
        };
        let invalid = || format!("{label} path is not valid UTF-8");
        let raw = value.to_str().with_context(invalid)?;
        if raw.trim().is_empty() {
            anyhow::ensure!(
                argument.is_none(),
                "--config-dir is required when using --config-dir"
            );
            continue;
        }
        // Only the legacy preset override trims surrounding whitespace.
        let raw = if name == "SHINE_PRESETS" {
            raw.trim()
        } else {
            raw
        };
        // Keep native home bytes until the UTF-8 check. Joining as a Path would
        // let an extra slash in `~//dir` replace the home directory.
        let expanded = if let Some(suffix) = raw.strip_prefix('~')
            && (suffix.is_empty() || suffix.starts_with(std::path::is_separator))
        {
            let mut home = crate::home::effective_home_dir().into_os_string();
            home.push(suffix);
            home
        } else {
            raw.into()
        };
        let mut path = std::path::absolute(expanded)
            .with_context(|| format!("resolving {label} against the current directory"))?;
        let text = path.to_str().with_context(invalid)?;
        // A relative "." can resolve to a directory ending in whitespace.
        // Protect that name from the legacy trim, including in nested invocations.
        if name == "SHINE_PRESETS" && text.ends_with(char::is_whitespace) {
            path.push("");
        }
        // SAFETY: the caller guarantees single-threaded startup.
        unsafe { std::env::set_var(name, path) }
    }
    Ok(())
}

/// Whitespace-only overrides are absent; whitespace in a selected path is literal.
pub(crate) fn config_dir_override() -> Option<PathBuf> {
    std::env::var("SHINE_CONFIG_DIR")
        .ok()
        .filter(|value| !value.trim().is_empty())
        .map(|value| PathBuf::from(tilde_expand(&value)))
}

pub(super) fn preliminary_shine_dir_from_env(default: &Path) -> PathBuf {
    config_dir_override().unwrap_or_else(|| default.to_owned())
}

pub(crate) fn resolve_config_path(path: &Path, config_dir: &Path) -> PathBuf {
    if let Some(s) = path.to_str()
        && s.starts_with('~')
    {
        return config_dir.join(tilde_expand(s));
    }

    config_dir.join(path)
}

/// Paths needed by latency-sensitive, read-only commands such as dynamic shell
/// completion. Discovery never creates config or preset directories.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ReadOnlyRuntimePaths {
    pub(crate) shine_dir: PathBuf,
    pub(crate) presets_dir: PathBuf,
    pub(crate) presets_overlay_dir: Option<PathBuf>,
    pub(crate) preset_root: PresetRoot,
}

/// Resolve the active runtime paths without initializing `Config` or writing
/// any state. Only user settings participate in catalog and migration discovery.
pub(crate) fn discover_runtime_paths_read_only() -> Result<ReadOnlyRuntimePaths> {
    let (default_shine_dir, _) = default_config_and_presets_dir()?;
    let global_dir = preliminary_shine_dir_from_env(&default_shine_dir);
    let global = read_minimal_config_file(&global_dir.join(GLOBAL_CONFIG_FILE))?;
    resolve_read_only_paths(&default_shine_dir, &global_dir, global)
}

pub(crate) async fn discover_migration_paths() -> Result<ReadOnlyRuntimePaths> {
    tokio::task::spawn_blocking(discover_runtime_paths_read_only).await?
}

fn read_minimal_config_file<T: DeserializeOwned>(path: &Path) -> Result<Option<T>> {
    ConfigInput::capture_sync(path)?
        .contents
        .as_deref()
        .map(|contents| toml::from_str(contents).map_err(super::config_parse_error))
        .transpose()
        .with_context(|| {
            format!(
                "parsing {}",
                crate::output::escape_controls(&path.display().to_string())
            )
        })
}

fn resolve_read_only_paths(
    default_shine_dir: &Path,
    global_dir: &Path,
    global: Option<MinimalConfig>,
) -> Result<ReadOnlyRuntimePaths> {
    let global_presets = global
        .as_ref()
        .and_then(|config| config.presets_dir.as_deref())
        .map(|path| resolve_config_path(path, global_dir));
    let (global_presets_dir, global_source) =
        resolve_presets_dir(global_dir, default_shine_dir, global_presets.as_deref());
    crate::git_pull::recovery::check_pending(global_dir)?;
    let global_overlay = match global {
        Some(config) if config.presets_overlay_dir.is_some() => config
            .presets_overlay_dir
            .map(|path| resolve_config_path(&path, global_dir)),
        Some(config) if config.presets_overlay_git.is_some() => {
            let dir = global_dir.join("overlay");
            super::Config::managed_overlay_present(&dir)?.then_some(dir)
        }
        _ => None,
    };

    Ok(ReadOnlyRuntimePaths {
        shine_dir: global_dir.to_owned(),
        presets_dir: global_presets_dir,
        presets_overlay_dir: global_overlay,
        preset_root: global_source,
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PresetRoot {
    Embedded,
    StateDefault,
    Explicit,
}

impl PresetRoot {
    pub(crate) fn is_external(self) -> bool {
        self != Self::Embedded
    }
}

fn invocation_presets() -> Option<PathBuf> {
    let value = std::env::var("SHINE_PRESETS").ok()?;
    let path = value.trim();
    (!path.is_empty()).then(|| PathBuf::from(tilde_expand(path)))
}

/// Select the source for the runtime whose user config was read. Only compare
/// physical paths for classification. Keep the original path for consumers.
pub(super) fn resolve_presets_dir(
    state: &Path,
    default: &Path,
    configured: Option<&Path>,
) -> (PathBuf, PresetRoot) {
    if let Some(path) = invocation_presets().or_else(|| configured.map(Path::to_owned)) {
        return (path, PresetRoot::Explicit);
    }
    let is_default = state == default
        || matches!(
            (crate::persist::resolve_output_directory(state), crate::persist::resolve_output_directory(default)),
            (Ok(a), Ok(b)) if a == b
        );
    let root = if is_default {
        PresetRoot::Embedded
    } else {
        PresetRoot::StateDefault
    };
    (state.join("presets"), root)
}

#[cfg(test)]
mod tests {
    use super::super::test_util::make_temp_dir;
    use super::*;
    use crate::test_support::env_lock;
    use tokio::fs;

    #[test]
    fn read_only_discovery_marks_existing_git_overlay_as_managed() {
        let _guard = env_lock();
        let root = std::env::temp_dir().join(format!(
            "shine-discovery-managed-overlay-{}",
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(root.join("overlay")).unwrap();
        std::fs::write(
            root.join(GLOBAL_CONFIG_FILE),
            "presets_overlay_git = 'https://example.invalid/presets.git'\n",
        )
        .unwrap();
        // SAFETY: env_lock serializes process-global environment and cwd mutation.
        unsafe {
            std::env::set_var("SHINE_CONFIG_DIR", &root);
            std::env::remove_var("SHINE_PRESETS");
        }
        std::env::set_current_dir(&root).unwrap();

        let runtime = discover_runtime_paths_read_only().unwrap();

        drop(_guard);

        assert_eq!(runtime.presets_overlay_dir, Some(root.join("overlay")));
        std::fs::remove_dir_all(root).unwrap();
    }

    fn resolve_with_overrides(
        config_dir: Option<&str>,
        presets_env: Option<&str>,
        toml_presets: Option<&str>,
    ) -> (PathBuf, PathBuf, bool) {
        let _guard = env_lock();
        // SAFETY: the guard serializes these changes and restores the caller's environment.
        for (name, value) in [
            ("SHINE_CONFIG_DIR", config_dir),
            ("SHINE_PRESETS", presets_env),
        ] {
            unsafe {
                match value {
                    Some(value) => std::env::set_var(name, value),
                    None => std::env::remove_var(name),
                }
            }
        }
        let default = Path::new("/default");
        let state = preliminary_shine_dir_from_env(default);
        let (presets, root) = resolve_presets_dir(&state, default, toml_presets.map(Path::new));
        (state, presets, root != PresetRoot::Embedded)
    }

    #[test]
    fn global_config_resolves_state_and_presets_in_priority_order() {
        let state = Some("/state");
        let env = Some("/env");
        let configured = Some("/configured");
        let from_state = ("/state", "/state/presets", true);
        let from_env = ("/default", "/env", true);
        for (config_dir, presets_env, toml_presets, expected) in [
            (None, None, None, ("/default", "/default/presets", false)),
            (None, None, configured, ("/default", "/configured", true)),
            (None, env, None, from_env),
            (None, env, configured, from_env),
            (state, None, None, from_state),
            (state, env, None, ("/state", "/env", true)),
            (state, None, configured, ("/state", "/configured", true)),
            (state, env, configured, ("/state", "/env", true)),
            (
                Some("/default"),
                None,
                None,
                ("/default", "/default/presets", false),
            ),
            (
                Some("/default"),
                None,
                Some("/default/presets"),
                ("/default", "/default/presets", true),
            ),
        ] {
            let (state_dir, presets_dir, external) = expected;
            assert_eq!(
                resolve_with_overrides(config_dir, presets_env, toml_presets),
                (state_dir.into(), presets_dir.into(), external),
                "SHINE_CONFIG_DIR={config_dir:?}, SHINE_PRESETS={presets_env:?}, presets_dir={toml_presets:?}"
            );
        }
    }

    #[tokio::test]
    async fn minimal_config_distinguishes_missing_file_absent_key_and_configured_path() {
        let dir = make_temp_dir().await;
        let path = dir.join("config.toml");
        let read = || read_minimal_config_file::<MinimalConfig>(&path).unwrap();
        assert!(read().is_none());

        for (contents, expected) in [
            ("schema_version = 0\n", None),
            (
                "schema_version = 0\npresets_dir = \"/my/presets\"\n",
                Some(PathBuf::from("/my/presets")),
            ),
        ] {
            fs::write(&path, contents).await.unwrap();
            assert_eq!(read().unwrap().presets_dir, expected, "{contents}");
        }
        fs::remove_dir_all(dir).await.unwrap();
    }
}
