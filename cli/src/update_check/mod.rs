use crate::commands::{AppCommands, Commands, ShellCommands, SysCommands, TaskCommands};
use crate::{config::Config, version};
use anyhow::{Context, Result, anyhow, bail};
use clap::ValueEnum;
use semver::Version;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::fs;

mod download;
mod github;
mod upgrade;

pub(crate) use github::rate_limit_http_status;
use github::{current_auth_mode, fetch_latest_release_for_version_check};
pub use upgrade::upgrade_to_release;
pub(crate) use upgrade::upgrade_to_release_locked;

const GITHUB_LATEST_RELEASE_URL: &str =
    "https://api.github.com/repos/biulight/shine/releases/latest";
const GITHUB_PREVIEW_RELEASE_URL: &str =
    "https://api.github.com/repos/biulight/shine/releases/tags/preview";
const UPDATE_CACHE_FILE: &str = "update-check.json";
const UPDATE_CACHE_TTL: Duration = Duration::from_secs(24 * 60 * 60);

#[derive(Copy, Clone, Debug, PartialEq, Eq, ValueEnum)]
pub enum ReleaseChannel {
    Stable,
    Preview,
}

impl ReleaseChannel {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Stable => "stable",
            Self::Preview => "preview",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateStatus {
    UpToDate,
    UpdateAvailable { latest: Version },
    UpdateRequired { latest: Version },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpgradeResult {
    AlreadyUpToDate {
        channel: ReleaseChannel,
        latest: String,
    },
    Upgraded {
        channel: ReleaseChannel,
        previous: Version,
        previous_display: String,
        release_tag: String,
        installed_version: String,
        installed_path: PathBuf,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
struct UpdateCache {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    latest_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    checked_at_unix_secs: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    rate_limited_until_unix_secs: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    rate_limited_auth_mode: Option<AuthMode>,
}

#[derive(Copy, Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum AuthMode {
    Anonymous,
    Token,
}

/// Always fetches from GitHub, ignoring the 24-hour cache.
pub async fn check_for_update_forced(config: &Config) -> Result<UpdateStatus> {
    let current = Version::parse(env!("CARGO_PKG_VERSION"))
        .context("current package version must be valid semver")?;
    let now_secs = unix_timestamp_now()?;
    let cache_path = config.shine_dir().join(UPDATE_CACHE_FILE);

    guard_rate_limit_cooldown(&cache_path, now_secs, current_auth_mode()).await?;
    let release = fetch_latest_release_for_version_check(&cache_path, now_secs).await?;
    let latest = parse_release_tag(&release.tag_name)?;
    store_cache_if_possible(&cache_path, &latest, now_secs).await;

    Ok(compare_versions(&current, &latest))
}

pub async fn check_for_update(config: &Config) -> Result<UpdateStatus> {
    check_cached_or_fetch(config, true).await
}

async fn check_cached_or_fetch(config: &Config, fetch: bool) -> Result<UpdateStatus> {
    let current = Version::parse(env!("CARGO_PKG_VERSION"))
        .context("current package version must be valid semver")?;
    let now_secs = unix_timestamp_now()?;
    let cache_path = config.shine_dir().join(UPDATE_CACHE_FILE);

    let latest = match load_cached_version_if_fresh(&cache_path, now_secs).await? {
        Some(version) => version,
        None if !fetch => return Ok(UpdateStatus::UpToDate),
        None => {
            guard_rate_limit_cooldown(&cache_path, now_secs, current_auth_mode()).await?;
            let release = fetch_latest_release_for_version_check(&cache_path, now_secs).await?;
            let fetched = parse_release_tag(&release.tag_name)?;
            store_cache_if_possible(&cache_path, &fetched, now_secs).await;
            fetched
        }
    };

    Ok(compare_versions(&current, &latest))
}

/// Runs the background version check for `command`, unless `command` is one
/// that already does its own forced fetch (`shine update`, `shine self
/// upgrade`) or otherwise shouldn't be gated on it (`shine self install`
/// should stay available even when the current binary is version-gated).
///
/// A check failure must never fail the user's command: network errors,
/// GitHub API errors, and the like are swallowed silently here, same as
/// before this was extracted from `main.rs`.
pub async fn maybe_notify(config: &Config, command: &Commands) -> Result<()> {
    // Skip the background version check for update/self commands. `shine update`
    // and `shine self upgrade` do their own forced fetch below; `shine self install`
    // should remain available even when the current binary is version-gated.
    if !skip_background_update_check(command) {
        // Honor an existing patch gate on reads without fetching or writing state.
        let fetch = !command.is_inspection()
            && !matches!(command, Commands::Ssh { .. } | Commands::Local { .. });
        match check_cached_or_fetch(config, fetch).await {
            Ok(UpdateStatus::UpToDate) => {}
            Ok(UpdateStatus::UpdateAvailable { latest }) => {
                eprintln!(
                    "A newer version of shine is available: {} -> {}. Run `shine self upgrade` when convenient.",
                    version::semver(),
                    latest
                );
            }
            Ok(UpdateStatus::UpdateRequired { latest }) => {
                bail!(
                    "A newer patch release of shine is required: {} -> {}. Run `shine self upgrade` before continuing.",
                    version::semver(),
                    latest
                );
            }
            Err(_) => {}
        }
    }
    Ok(())
}

fn skip_background_update_check(command: &Commands) -> bool {
    matches!(
        command,
        Commands::Update(..)
            | Commands::Preset { .. }
            | Commands::State { .. }
            | Commands::Clear { .. }
            | Commands::Self_ { .. }
            | Commands::Env { .. }
            | Commands::Run(..)
    ) || matches!(command, Commands::Upgrade(cmd) if cmd.pull)
        || matches!(
            command,
            Commands::App {
                command: AppCommands::Recover { .. }
            }
        )
        || matches!(
            command,
            Commands::Shell {
                command: ShellCommands::Recover { .. }
            }
        )
        || matches!(
            command,
            Commands::Sys {
                command: SysCommands::Recover { .. }
            }
        )
        || matches!(
            command,
            Commands::Task {
                command: TaskCommands::Run(..)
            }
        )
}

fn compare_versions(current: &Version, latest: &Version) -> UpdateStatus {
    if latest <= current {
        return UpdateStatus::UpToDate;
    }

    if current.major == latest.major && current.minor == latest.minor {
        return UpdateStatus::UpdateRequired {
            latest: latest.clone(),
        };
    }

    UpdateStatus::UpdateAvailable {
        latest: latest.clone(),
    }
}

fn parse_release_tag(tag_name: &str) -> Result<Version> {
    let normalized = tag_name.trim().trim_start_matches('v');
    let version = Version::parse(normalized)
        .with_context(|| format!("invalid release tag version: {tag_name}"))?;

    if !version.pre.is_empty() {
        return Err(anyhow!(
            "pre-release tags are not eligible for update checks"
        ));
    }

    Ok(version)
}

async fn load_cached_version_if_fresh(cache_path: &Path, now_secs: u64) -> Result<Option<Version>> {
    let cache = match fs::read_to_string(cache_path).await {
        Ok(content) => serde_json::from_str::<UpdateCache>(&content).ok(),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => None,
        Err(err) => return Err(err).context("failed to read update cache"),
    };

    let Some(cache) = cache else {
        return Ok(None);
    };

    let Some(checked_at_unix_secs) = cache.checked_at_unix_secs else {
        return Ok(None);
    };
    let Some(latest_version) = cache.latest_version else {
        return Ok(None);
    };

    if checked_at_unix_secs > now_secs {
        return Ok(None);
    }

    if now_secs - checked_at_unix_secs >= UPDATE_CACHE_TTL.as_secs() {
        return Ok(None);
    }

    Ok(parse_release_tag(&latest_version).ok())
}

async fn store_cache(cache_path: &Path, latest: &Version, checked_at_unix_secs: u64) -> Result<()> {
    let cache = UpdateCache {
        latest_version: Some(latest.to_string()),
        checked_at_unix_secs: Some(checked_at_unix_secs),
        rate_limited_until_unix_secs: None,
        rate_limited_auth_mode: None,
    };
    write_cache(cache_path, &cache).await
}

async fn store_rate_limit_cache(
    cache_path: &Path,
    rate_limited_until_unix_secs: u64,
    auth_mode: AuthMode,
) -> Result<()> {
    let mut cache = load_cache(cache_path).await?.unwrap_or(UpdateCache {
        latest_version: None,
        checked_at_unix_secs: None,
        rate_limited_until_unix_secs: None,
        rate_limited_auth_mode: None,
    });
    cache.rate_limited_until_unix_secs = Some(rate_limited_until_unix_secs);
    cache.rate_limited_auth_mode = Some(auth_mode);
    write_cache(cache_path, &cache).await
}

async fn write_cache(cache_path: &Path, cache: &UpdateCache) -> Result<()> {
    let state = cache_path.parent().context("missing cache directory")?;
    let output = crate::persist::OutputPath::new(state, cache_path)
        .with_context(|| format!("failed to create update cache dir {}", state.display()))?;
    let encoded = serde_json::to_vec_pretty(&cache).context("failed to serialize update cache")?;
    output
        .write(encoded, true, false)
        .await
        .context("failed to write update cache")?;
    Ok(())
}

async fn store_cache_if_possible(cache_path: &Path, latest: &Version, checked_at_unix_secs: u64) {
    if let Err(e) = store_cache(cache_path, latest, checked_at_unix_secs).await {
        eprintln!(
            "warning: failed to write update cache: {}",
            crate::output::escape_controls(&format!("{e:#}"))
        );
    }
}

async fn store_rate_limit_cache_if_possible(
    cache_path: &Path,
    rate_limited_until_unix_secs: u64,
    auth_mode: AuthMode,
) {
    if let Err(e) =
        store_rate_limit_cache(cache_path, rate_limited_until_unix_secs, auth_mode).await
    {
        eprintln!(
            "warning: failed to write update rate-limit cache: {}",
            crate::output::escape_controls(&format!("{e:#}"))
        );
    }
}

async fn load_cache(cache_path: &Path) -> Result<Option<UpdateCache>> {
    match fs::read_to_string(cache_path).await {
        Ok(content) => Ok(serde_json::from_str::<UpdateCache>(&content).ok()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err).context("failed to read update cache"),
    }
}

async fn guard_rate_limit_cooldown(
    cache_path: &Path,
    now_secs: u64,
    auth_mode: AuthMode,
) -> Result<()> {
    let Some(cache) = load_cache(cache_path).await? else {
        return Ok(());
    };
    let Some(rate_limited_until) = cache.rate_limited_until_unix_secs else {
        return Ok(());
    };
    let Some(rate_limited_auth_mode) = cache.rate_limited_auth_mode else {
        return Ok(());
    };

    if rate_limited_auth_mode == auth_mode && rate_limited_until > now_secs {
        bail!(
            "GitHub version check skipped until Unix timestamp {rate_limited_until} due to rate limiting"
        );
    }

    Ok(())
}

/// Removes the on-disk update cache so the next command performs a fresh fetch
/// rather than reading a stale "update required" entry left behind by a failed upgrade.
pub async fn invalidate_update_cache(config: &Config) {
    let cache_path = config.shine_dir().join(UPDATE_CACHE_FILE);
    let Ok(output) = crate::persist::OutputPath::new(config.shine_dir(), &cache_path) else {
        return;
    };
    if let Err(e) = fs::remove_file(&output.resolved).await
        && e.kind() != std::io::ErrorKind::NotFound
    {
        eprintln!(
            "warning: failed to remove update cache: {}",
            crate::output::escape_controls(&format!("{e:#}"))
        );
    }
}

fn unix_timestamp_now() -> Result<u64> {
    Ok(SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .context("system clock is before unix epoch")?
        .as_secs())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    async fn make_temp_dir() -> PathBuf {
        crate::test_support::make_temp_dir("shine-update-check").await
    }

    #[tokio::test]
    async fn cache_warning_controls_preserve_best_effort_failure() {
        const CHILD_ROOT: &str = "SHINE_TEST_UPDATE_WARNING_ROOT";
        if let Some(root) = std::env::var_os(CHILD_ROOT) {
            let root = PathBuf::from(root);
            let path = root.join("blocked/cache.json");
            store_cache_if_possible(&path, &Version::new(2, 5, 0), 1000).await;
            store_rate_limit_cache_if_possible(&path, 2000, AuthMode::Anonymous).await;
            invalidate_update_cache(&Config::new_for_test(&root)).await;
            return;
        }
        let original = make_temp_dir().await;
        let root = original.with_extension(if cfg!(unix) {
            "warning\nFORGED=cache\r\t\u{1b}\\literal中文"
        } else {
            "warning中文"
        });
        fs::rename(&original, &root).await.unwrap();
        fs::write(root.join("blocked"), b"preserved blocker")
            .await
            .unwrap();
        fs::create_dir(root.join(UPDATE_CACHE_FILE)).await.unwrap();
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "update_check::tests::cache_warning_controls_preserve_best_effort_failure",
                "--nocapture",
            ])
            .env(CHILD_ROOT, &root)
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        let stderr = String::from_utf8(out.stderr).unwrap();
        assert_eq!(stderr.lines().count(), 3, "{stderr:?}");
        assert!(!stderr.contains(['\r', '\t', '\u{1b}']), "{stderr:?}");
        assert!(
            stderr.contains(&crate::output::escape_controls(&root.display().to_string())),
            "{stderr:?}"
        );
        assert!(stderr.contains("failed to write update cache"));
        assert!(stderr.contains("failed to write update rate-limit cache"));
        assert!(stderr.contains("failed to remove update cache"));
        assert_eq!(
            fs::read(root.join("blocked")).await.unwrap(),
            b"preserved blocker"
        );
        assert!(root.join(UPDATE_CACHE_FILE).is_dir());
        fs::remove_dir_all(root).await.unwrap();
    }

    #[test]
    fn explicit_recovery_commands_skip_background_update_gate() {
        for command in [
            Commands::App {
                command: AppCommands::Recover {
                    yes: false,
                    verbose: false,
                },
            },
            Commands::Shell {
                command: ShellCommands::Recover {
                    yes: false,
                    verbose: false,
                },
            },
            Commands::Sys {
                command: SysCommands::Recover {
                    yes: false,
                    verbose: false,
                },
            },
        ] {
            assert!(skip_background_update_check(&command), "{command:?}");
        }
    }

    #[test]
    fn compares_equal_patch_and_minor_releases() {
        let current = Version::new(0, 2, 0);
        let patch = Version::new(0, 2, 1);
        let minor = Version::new(0, 3, 0);
        assert_eq!(compare_versions(&current, &current), UpdateStatus::UpToDate);
        assert_eq!(
            compare_versions(&current, &patch),
            UpdateStatus::UpdateRequired { latest: patch }
        );
        assert_eq!(
            compare_versions(&current, &minor),
            UpdateStatus::UpdateAvailable { latest: minor }
        );
    }

    #[test]
    fn parse_release_tag_rejects_prerelease_versions() {
        assert!(parse_release_tag("v1.2.3-beta.1").is_err());
    }

    #[tokio::test]
    async fn cached_version_expires_at_ttl_boundary() {
        let latest = Version::new(0, 2, 3);
        let expires = 1_000 + UPDATE_CACHE_TTL.as_secs();
        for (now, expected) in [(expires - 1, Some(&latest)), (expires, None)] {
            let dir = make_temp_dir().await;
            let path = dir.join(UPDATE_CACHE_FILE);
            store_cache(&path, &latest, 1_000).await.unwrap();
            let cached = load_cached_version_if_fresh(&path, now).await.unwrap();
            assert_eq!(cached.as_ref(), expected, "cache read at {now}");
            fs::remove_dir_all(dir).await.unwrap();
        }
    }

    #[tokio::test]
    async fn cached_version_handles_absent_invalid_and_legacy_files() {
        let ttl = UPDATE_CACHE_TTL.as_secs();
        for (contents, now, expected) in [
            (None, ttl, None),
            (Some("{not valid json"), ttl, None),
            (
                Some(r#"{"latest_version":"0.2.3","checked_at_unix_secs":1000}"#),
                1_001,
                Some(Version::new(0, 2, 3)),
            ),
        ] {
            let dir = make_temp_dir().await;
            let path = dir.join(UPDATE_CACHE_FILE);
            if let Some(contents) = contents {
                fs::write(&path, contents).await.unwrap();
            }
            assert_eq!(
                load_cached_version_if_fresh(&path, now).await.unwrap(),
                expected,
                "{contents:?}"
            );
            fs::remove_dir_all(dir).await.unwrap();
        }
    }

    #[tokio::test]
    async fn store_cache_creates_missing_parent_directory() {
        let dir = make_temp_dir().await;
        let cache_path = dir.join("nested").join(UPDATE_CACHE_FILE);

        store_cache(&cache_path, &Version::new(0, 2, 3), 1_000)
            .await
            .unwrap();

        let cached = load_cached_version_if_fresh(&cache_path, 1_000 + 1)
            .await
            .unwrap();
        assert_eq!(cached, Some(Version::new(0, 2, 3)));

        fs::remove_dir_all(dir).await.unwrap();
    }

    #[tokio::test]
    async fn rate_limit_cooldown_allows_changed_auth_mode_or_expired_reset() {
        for (cached_mode, now) in [(AuthMode::Anonymous, 1_000), (AuthMode::Token, 2_001)] {
            let dir = make_temp_dir().await;
            let path = dir.join(UPDATE_CACHE_FILE);
            store_rate_limit_cache(&path, 2_000, cached_mode)
                .await
                .unwrap();
            guard_rate_limit_cooldown(&path, now, AuthMode::Token)
                .await
                .unwrap();
            fs::remove_dir_all(dir).await.unwrap();
        }
    }

    #[tokio::test]
    async fn successful_cache_write_clears_rate_limit_cooldown() {
        let dir = make_temp_dir().await;
        let cache_path = dir.join(UPDATE_CACHE_FILE);
        store_rate_limit_cache(&cache_path, 2_000, AuthMode::Anonymous)
            .await
            .unwrap();
        let err = guard_rate_limit_cooldown(&cache_path, 1_000, AuthMode::Anonymous)
            .await
            .unwrap_err();
        assert!(
            err.to_string()
                .contains("GitHub version check skipped until Unix timestamp 2000")
        );

        store_cache(&cache_path, &Version::new(0, 2, 3), 1_000)
            .await
            .unwrap();

        let cache = load_cache(&cache_path).await.unwrap().unwrap();
        assert_eq!(cache.latest_version.as_deref(), Some("0.2.3"));
        assert_eq!(cache.rate_limited_until_unix_secs, None);
        assert_eq!(cache.rate_limited_auth_mode, None);

        fs::remove_dir_all(dir).await.unwrap();
    }

    #[tokio::test]
    async fn invalidate_update_cache_handles_absent_and_existing_files() {
        use crate::config::Config;

        let dir = make_temp_dir().await;
        let config = Config::new_for_test(&dir);
        let cache_path = dir.join(UPDATE_CACHE_FILE);

        invalidate_update_cache(&config).await;
        assert!(!cache_path.exists());

        store_cache(&cache_path, &Version::new(0, 2, 3), 1_000)
            .await
            .unwrap();
        assert!(
            cache_path.exists(),
            "cache file should exist before invalidation"
        );

        invalidate_update_cache(&config).await;
        assert!(
            !cache_path.exists(),
            "cache file should be removed after invalidation"
        );

        fs::remove_dir_all(dir).await.unwrap();
    }
}
