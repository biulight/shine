//! Managed PATH shims. Legacy rules cannot authorize automatic injection.

mod rules;

use super::parse_env_specs;
use crate::config::{Config, EnvProxyRule};
use crate::output::escape_controls;
use crate::{persist::OutputPath, shell_quote};
use anyhow::{Context, Result, bail};
use rules::RuleEdit;
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    ffi::OsString,
    path::{Path, PathBuf},
};
use tokio::process::Command;

const MARKER: &str = "shine-env-proxy";

#[derive(Default, Serialize, Deserialize)]
struct ProxyManifest {
    entries: BTreeMap<String, PathBuf>,
}

pub async fn install(config: &Config, command: &str, with: &[String]) -> Result<()> {
    validate_command(command)?;
    if command.eq_ignore_ascii_case("shine") || command.eq_ignore_ascii_case("shine.exe") {
        bail!("cannot proxy Shine itself: the launcher would recursively invoke itself");
    }
    validate_install_command(command, cfg!(windows))?;
    parse_env_specs(with)?;
    let target = find_target(command, config.bin_dir())?;
    install_proxy_files(
        config,
        command,
        with,
        &target,
        &config.global_config_path(),
        cfg!(windows),
    )
    .await?;
    eprintln!(
        "Warning: automatic injection is paused until target and mapping authorization can be verified. Disable the rule for verified pass-through."
    );
    println!(
        "installed transparent proxy {command} -> {}",
        escape_controls(&target.display().to_string())
    );
    Ok(())
}

pub async fn list(config: &Config) -> Result<()> {
    let mut seen = std::collections::BTreeSet::new();
    for rule in config.env_proxy.iter().chain(&config.project_env_proxy) {
        let name = if cfg!(windows) {
            rule.command.to_ascii_lowercase()
        } else {
            rule.command.clone()
        };
        if !seen.insert(name) {
            continue;
        }
        let command = escape_controls(&rule.command);
        match config.proxy_rule(&rule.command) {
            Ok(Some(_)) if rule.with.is_empty() && !rule.enabled => {
                println!("{command}: disabled")
            }
            Ok(Some(effective)) => println!(
                "{command}: {} ({})",
                escape_controls(&rule.with.join(", ")),
                if effective.enabled {
                    "enabled, injection paused"
                } else {
                    "disabled"
                }
            ),
            Err(reason) => println!("{command}: blocked ({reason})"),
            Ok(None) => unreachable!("command came from a configured rule"),
        }
    }
    if seen.is_empty() {
        println!("No transparent command proxies configured.");
    }
    Ok(())
}

pub async fn set_enabled(
    config: &Config,
    command: &str,
    enabled: bool,
    project: bool,
) -> Result<()> {
    validate_command(command)?;
    if project && !config.is_project_config() {
        bail!("--project requires a shine.config.toml in the current directory or an ancestor");
    }
    let global_path = config.shine_dir().join("config.toml");
    let path = if project {
        config.config_path()
    } else {
        &global_path
    };
    {
        let target = crate::config::env_write::ConfigTarget::new(config.shine_dir(), path)?;
        let _guard = target.lock().await?;
        let edit = if project {
            let user = EnvProxyRule::unique(&config.env_proxy, command)?;
            anyhow::ensure!(
                user.is_none_or(|rule| rule.command == command),
                "proxy command case differs from the user rule; use the recorded spelling"
            );
            RuleEdit::ProjectToggle {
                enabled,
                has_user: user.is_some(),
            }
        } else {
            RuleEdit::Toggle { enabled }
        };
        rules::save_locked(&target, path, command, edit).await?;
    }
    println!(
        "{} transparent proxy {command} in {} ({})",
        if project && enabled {
            "no project restriction to remove for"
        } else if enabled {
            "enabled"
        } else {
            "disabled"
        },
        if project {
            "project config"
        } else {
            "global config"
        },
        escape_controls(&path.display().to_string()),
    );
    if project && !enabled {
        println!(
            "This project restriction requires review before migration. The ordinary enable command cannot clear it."
        );
    }
    // Observational only: a successful save must not become a failed command
    // because a subsequent read races another editor or encounters invalid config.
    match Config::load_read_only_without_env().await {
        Ok(current) => match current.proxy_rule(command) {
            Ok(Some(rule)) if rule.enabled => {
                println!("Current effective state: enabled (automatic injection paused)")
            }
            Ok(Some(_)) => println!("Current effective state: disabled"),
            Ok(None) => println!("Current effective state: not configured"),
            Err(reason) => println!("Current effective state: blocked ({reason})"),
        },
        Err(error) => eprintln!(
            "Warning: proxy rule was saved, but effective state could not be verified: {}",
            escape_controls(&format!("{error:#}"))
        ),
    }
    Ok(())
}

pub async fn uninstall(config: &Config, command: &str) -> Result<()> {
    validate_command(command)?;
    uninstall_for_platform(config, command, cfg!(windows)).await
}

/// Self removal can review a Shell operation after it removes global rules.
/// Accept exactly those edits, without adopting concurrent changes to other settings.
pub(crate) async fn reload_after_removal(
    mut config: Config,
    commands: &[String],
) -> Result<Config> {
    let path = config.global_config_path();
    let input = config
        .config_inputs
        .iter_mut()
        .find(|i| i.path == path)
        .context("missing user config snapshot")?;
    if let Some(text) = &mut input.contents {
        for command in commands {
            *text = rules::render(text, command, RuleEdit::Remove, false)?;
        }
    }
    let current = Config::load_user_read_only().await?;
    anyhow::ensure!(
        current.config_inputs == config.config_inputs,
        "configuration changed while removing proxies; retry self uninstall"
    );
    Ok(current)
}

async fn uninstall_for_platform(config: &Config, command: &str, windows: bool) -> Result<()> {
    uninstall_reviewed(config, command, windows, None).await
}

pub(crate) async fn installed_commands(config: &Config) -> Result<Vec<String>> {
    Ok(load_manifest(config.shine_dir())
        .await?
        .entries
        .into_keys()
        .collect())
}

pub(crate) async fn review_self_removal(
    config: &Config,
    command: &str,
    dry_run: bool,
    yes: bool,
) -> Result<()> {
    validate_command(command)?;
    uninstall_reviewed(config, command, cfg!(windows), Some((dry_run, yes))).await
}

async fn uninstall_reviewed(
    config: &Config,
    command: &str,
    windows: bool,
    review: Option<(bool, bool)>,
) -> Result<()> {
    let preview = review.is_some_and(|(dry, _)| dry);
    let state = config.shine_dir();
    let path = state.join("config.toml");
    let mut launchers = vec![config.bin_dir().join(command)];
    if windows {
        for ext in ["cmd", "ps1"] {
            launchers.push(config.bin_dir().join(format!("{command}.{ext}")));
        }
    }
    let launchers = launchers
        .into_iter()
        .map(|p| OutputPath::new(state, &p))
        .collect::<Result<Vec<_>>>()?;
    let receipt = OutputPath::new(state, &manifest_path(state))?;
    let target = crate::config::env_write::ConfigTarget::new(state, &path)?;
    let _lifecycle_guard = if preview {
        None
    } else {
        Some(lock_proxy_lifecycle(config).await?)
    };
    let _config_guard = if preview {
        None
    } else {
        Some(target.lock().await?)
    };
    receipt.verify()?;
    let mut manifest = load_manifest(state).await?;
    let mut owned = Vec::new();
    // Inspect every member before changing rules, receipts, or another launcher.
    for launcher in launchers {
        launcher.verify()?;
        let snapshot = capture_file(launcher.declared()).await?;
        if snapshot
            .as_ref()
            .is_some_and(|snapshot| !String::from_utf8_lossy(&snapshot.bytes).contains(MARKER))
        {
            bail!(
                "refusing to remove {}: it is not a shine env proxy",
                launcher.declared().display()
            );
        }
        owned.push((launcher, snapshot));
    }
    if let Some((dry_run, yes)) = review {
        let target = manifest
            .entries
            .get(command)
            .context("proxy receipt changed; retry")?;
        let expected = prepare_shims(
            config.bin_dir(),
            command,
            target,
            config.shine_dir(),
            windows,
        )?;
        for ((path, snapshot), shim) in owned.iter().zip(expected) {
            anyhow::ensure!(
                snapshot.as_ref().is_none_or(|s| s.bytes == shim.bytes),
                "proxy launcher was edited; preserving {}",
                escape_controls(&path.declared().display().to_string())
            );
        }
        println!(
            "Remove proxy {} and its global rule in {}",
            escape_controls(command),
            escape_controls(&path.display().to_string())
        );
        for (launcher, snapshot) in &owned {
            if snapshot.is_some() {
                println!(
                    "  {}",
                    escape_controls(&launcher.declared().display().to_string())
                );
            }
        }
        if dry_run {
            return Ok(());
        }
        crate::self_install::confirm_removal("Remove this proxy?", yes)?;
    }
    for (launcher, snapshot) in &owned {
        launcher.verify()?;
        verify_uninstall_launcher(launcher.declared(), snapshot.as_ref()).await?;
    }
    rules::save_locked(&target, &path, command, RuleEdit::Remove).await?;
    for (launcher, snapshot) in owned {
        remove_uninstall_launcher(&launcher, snapshot.as_ref()).await?;
    }
    manifest.entries.remove(command);
    receipt
        .write(toml::to_string_pretty(&manifest)?.into_bytes(), true, false)
        .await?;
    println!("removed transparent proxy {command}");
    Ok(())
}

async fn lock_proxy_lifecycle(
    config: &Config,
) -> Result<shine_core::runtime::PrivilegedOperationGuard> {
    use shine_core::runtime::{FileSystemHost, RealHost};
    let lock = OutputPath::new(
        config.shine_dir(),
        &config.shine_dir().join("proxy-lifecycle.lock"),
    )?;
    let guard = RealHost.acquire_operation_lock(&lock.resolved).await?;
    lock.verify()?;
    Ok(guard)
}

async fn verify_uninstall_launcher(path: &Path, snapshot: Option<&FileSnapshot>) -> Result<()> {
    if capture_file(path).await?.as_ref() != snapshot {
        bail!(
            "proxy launcher changed during uninstall; preserving {}",
            path.display()
        );
    }
    Ok(())
}

async fn remove_uninstall_launcher(
    path: &OutputPath,
    snapshot: Option<&FileSnapshot>,
) -> Result<()> {
    verify_uninstall_launcher(path.declared(), snapshot).await?;
    if snapshot.is_some() {
        path.verify()?;
        tokio::fs::remove_file(&path.resolved).await?;
    }
    Ok(())
}

pub async fn exec(config: &Config, target: &Path, command: &str, args: &[OsString]) -> Result<()> {
    if !target.is_file() {
        bail!(
            "proxy target {} no longer exists; rerun `shine env proxy install {command} --with ...`",
            target.display()
        );
    }
    validate_install_command(command, cfg!(windows))?;
    // The legacy manifest binds a name to a path, never a mapping to that target.
    // Even reinstalling with this format cannot establish joint authorization.
    if config.enabled_proxy_rule(command)?.is_some() {
        bail!(
            "automatic proxy injection paused: no joint authorization for this target and mapping; review both before migration or disable the proxy for verified pass-through"
        );
    }
    let state = config.shine_dir();
    let manifest = crate::config::ConfigInput::capture(&manifest_path(state)).await?;
    let recorded: ProxyManifest = toml::from_str(
        manifest
            .contents
            .as_deref()
            .context("missing proxy manifest")?,
    )
    .map_err(crate::config::config_parse_error)?;
    anyhow::ensure!(
        target.is_absolute()
            && is_executable_target(target)
            && recorded
                .entries
                .get(command)
                .is_some_and(|path| path.as_os_str() == target.as_os_str())
            && recorded
                .entries
                .keys()
                .filter(|name| if cfg!(windows) {
                    name.eq_ignore_ascii_case(command)
                } else {
                    name.as_str() == command
                })
                .count()
                == 1,
        "proxy target does not match a unique installed target"
    );
    let shims = prepare_shims(config.bin_dir(), command, target, state, cfg!(windows))?;
    // Recheck the rule after any filesystem wait, including a newly discovered project.
    let current = Config::load_for_proxy_exec(command).await?;
    anyhow::ensure!(
        current.config_inputs == config.config_inputs
            && current.proxy_rule(command)? == config.proxy_rule(command)?,
        "proxy configuration changed before launch; retry the command"
    );
    manifest.verify().await?;
    for shim in shims {
        shim.path.verify()?;
        anyhow::ensure!(
            capture_file(shim.path.declared())
                .await?
                .is_some_and(|s| s.bytes == shim.bytes)
                && !same_file::is_same_file(target, shim.path.declared())?,
            "proxy launcher is missing, changed or recursive; refusing pass-through"
        );
    }
    let status = Command::new(target)
        .args(args)
        .status()
        .await
        .with_context(|| format!("running proxy target {}", target.display()))?;
    super::workspace::finish_command_status(status)
}

fn validate_command(command: &str) -> Result<()> {
    if command.is_empty()
        || !command
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.'))
        || command == "."
        || command == ".."
    {
        bail!("proxy command must be a bare command name: {command}");
    }
    Ok(())
}

fn validate_install_command(command: &str, windows: bool) -> Result<()> {
    validate_command(command)?;
    if windows
        && let Some((name, extension)) = command.rsplit_once('.')
        && ["exe", "com", "bat", "cmd", "ps1"]
            .iter()
            .any(|ext| extension.eq_ignore_ascii_case(ext))
    {
        bail!(
            "Windows proxy command must omit executable extensions; use `{name}` instead of `{command}`"
        );
    }
    Ok(())
}

fn find_target(command: &str, shine_bin: &Path) -> Result<PathBuf> {
    let paths = std::env::var_os("PATH").context("PATH is not set")?;
    find_target_in_paths(command, shine_bin, std::env::split_paths(&paths))
}

fn find_target_in_paths(
    command: &str,
    shine_bin: &Path,
    paths: impl IntoIterator<Item = PathBuf>,
) -> Result<PathBuf> {
    let canonical_bin = std::fs::canonicalize(shine_bin).ok();
    for dir in paths {
        if dir == shine_bin
            || canonical_bin
                .as_ref()
                .is_some_and(|bin| std::fs::canonicalize(&dir).is_ok_and(|path| &path == bin))
        {
            continue;
        }
        let candidate = dir.join(command);
        if is_executable_target(&candidate) {
            // Do not canonicalize here. Cargo (and other rustup proxies) are
            // symlinks whose filename is their dispatch identity: resolving
            // `.../cargo` to `.../rustup` makes rustup see `argv[0] == rustup`
            // and reject Cargo's arguments. Keep the executable path exactly
            // as PATH selected it, merely making relative PATH segments absolute.
            return absolute_path(candidate);
        }
        #[cfg(windows)]
        {
            let candidate = dir.join(format!("{command}.exe"));
            if candidate.is_file() {
                return absolute_path(candidate);
            }
        }
    }
    bail!(
        "{command} is not installed on PATH outside {}",
        shine_bin.display()
    )
}

fn is_executable_target(path: &Path) -> bool {
    let Ok(metadata) = std::fs::metadata(path) else {
        return false;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        metadata.is_file() && metadata.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        metadata.is_file()
    }
}

fn absolute_path(path: PathBuf) -> Result<PathBuf> {
    if path.is_absolute() {
        Ok(path)
    } else {
        Ok(std::env::current_dir()
            .context("reading current directory")?
            .join(path))
    }
}

struct InstallFile {
    path: OutputPath,
    bytes: Vec<u8>,
    mode: Option<u32>,
}

#[derive(Clone, PartialEq, Eq)]
struct FileSnapshot {
    bytes: Vec<u8>,
    mode: Option<u32>,
}

async fn capture_file(path: &Path) -> Result<Option<FileSnapshot>> {
    let metadata = match tokio::fs::symlink_metadata(path).await {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error).with_context(|| format!("inspecting {}", path.display())),
    };
    if !metadata.is_file() {
        bail!("refusing to replace non-regular file {}", path.display());
    }
    #[cfg(unix)]
    let mode = {
        use std::os::unix::fs::PermissionsExt;
        Some(metadata.permissions().mode() & 0o7777)
    };
    #[cfg(not(unix))]
    let mode = None;
    Ok(Some(FileSnapshot {
        bytes: tokio::fs::read(path).await?,
        mode,
    }))
}

fn prepare_shims(
    bin_dir: &Path,
    command: &str,
    target: &Path,
    shine_dir: &Path,
    windows: bool,
) -> Result<Vec<InstallFile>> {
    let config_path = absolute_path(shine_dir.to_path_buf())?;
    let config_string = config_path
        .to_str()
        .context("proxy configuration path is not valid UTF-8")?;
    let config_q = shell_quote::single_quote(config_string);
    let target_string = target
        .to_str()
        .context("proxy target path is not valid UTF-8")?;
    let target_q = shell_quote::single_quote(target_string);
    let command_q = shell_quote::single_quote(command);
    let mut files = vec![InstallFile {
        path: OutputPath::new(shine_dir,&bin_dir.join(command))?,
        bytes: format!("#!/bin/sh\n# {MARKER}\nexec shine --config-dir {config_q} env proxy exec --target {target_q} {command_q} \"$@\"\n").into_bytes(),
        mode: Some(0o755),
    }];
    if windows {
        let config_cmd = config_string.replace('%', "%%");
        let target_cmd = target_string.replace('%', "%%");
        let config_ps = config_string.replace('\'', "''");
        let target_ps = target_string.replace('\'', "''");
        files.extend([
            InstallFile {
                path: OutputPath::new(shine_dir,&bin_dir.join(format!("{command}.cmd")))?,
                bytes: format!("@echo off\r\nREM {MARKER}\r\nshine --config-dir \"{config_cmd}\" env proxy exec --target \"{target_cmd}\" {command} %*\r\n").into_bytes(),
                mode: None,
            },
            InstallFile {
                path: OutputPath::new(shine_dir,&bin_dir.join(format!("{command}.ps1")))?,
                bytes: format!("# {MARKER}\n& shine --config-dir '{config_ps}' env proxy exec --target '{target_ps}' {command} @args\nexit $LASTEXITCODE\n").into_bytes(),
                mode: None,
            },
        ]);
    }
    Ok(files)
}

async fn capture_install_files(
    files: &[InstallFile],
    launcher_count: usize,
) -> Result<Vec<Option<FileSnapshot>>> {
    let mut snapshots = Vec::new();
    for (index, file) in files.iter().enumerate() {
        let snapshot = capture_file(file.path.declared()).await?;
        if index < launcher_count
            && snapshot
                .as_ref()
                .is_some_and(|previous| !String::from_utf8_lossy(&previous.bytes).contains(MARKER))
        {
            bail!(
                "{} already exists and is not a shine env proxy",
                file.path.declared().display()
            );
        }
        snapshots.push(snapshot);
    }
    Ok(snapshots)
}

async fn install_proxy_files(
    config: &Config,
    command: &str,
    with: &[String],
    target: &Path,
    rule_path: &Path,
    windows: bool,
) -> Result<()> {
    validate_install_command(command, windows)?;
    let mut files = prepare_shims(
        config.bin_dir(),
        command,
        target,
        config.shine_dir(),
        windows,
    )?;
    let launcher_count = files.len();
    files.push(InstallFile {
        path: OutputPath::new(config.shine_dir(), rule_path)?,
        bytes: Vec::new(),
        mode: Some(0o600),
    });
    files.push(InstallFile {
        path: OutputPath::new(config.shine_dir(), &manifest_path(config.shine_dir()))?,
        bytes: Vec::new(),
        mode: None,
    });
    let rule_target = crate::config::env_write::ConfigTarget::new(config.shine_dir(), rule_path)?;
    let _lifecycle_guard = lock_proxy_lifecycle(config).await?;
    let _config_guard = rule_target.lock().await?;
    for file in &files {
        file.path.verify()?;
    }
    // Capture and parse the same bytes before changing any launcher or rule.
    let snapshots = capture_install_files(&files, launcher_count).await?;
    let text = snapshots[launcher_count]
        .as_ref()
        .map(|snapshot| std::str::from_utf8(&snapshot.bytes))
        .transpose()?
        .unwrap_or_default();
    let manifest_text = snapshots[launcher_count + 1]
        .as_ref()
        .map(|snapshot| std::str::from_utf8(&snapshot.bytes))
        .transpose()?
        .unwrap_or_default();
    let mut manifest: ProxyManifest = if snapshots[launcher_count + 1].is_some() {
        toml::from_str(manifest_text)
            .map_err(crate::config::config_parse_error)
            .context("parsing env proxy manifest")?
    } else {
        ProxyManifest::default()
    };
    manifest
        .entries
        .insert(command.into(), target.to_path_buf());
    let rule = EnvProxyRule {
        command: command.into(),
        with: with.to_vec(),
        enabled: true,
    };
    let new_global =
        snapshots[launcher_count].is_none() && rule_path == config.global_config_path();
    files[launcher_count].bytes =
        rules::render(text, command, RuleEdit::Install(rule), new_global)?.into_bytes();
    files[launcher_count + 1].bytes = toml::to_string_pretty(&manifest)?.into_bytes();
    for (file, snapshot) in files.iter_mut().zip(&snapshots) {
        if file.mode.is_none() {
            file.mode = snapshot
                .as_ref()
                .and_then(|snapshot| snapshot.mode)
                .or(Some(0o644));
        }
    }
    apply_install_files(&files, &snapshots, |file| {
        Box::pin(write_install_file(file))
    })
    .await
}

async fn write_install_file(file: &InstallFile) -> Result<()> {
    // Keep configuration and rollback plaintext private during replacement.
    file.path
        .clone()
        .write(file.bytes.clone(), true, true)
        .await?;
    #[cfg(unix)]
    if let Some(mode) = file.mode {
        use std::os::unix::fs::PermissionsExt;
        file.path.verify()?;
        let published =
            crate::env::workspace::file_groups::platform::open_read(&file.path.resolved)?;
        crate::env::workspace::file_groups::platform::identity(&published)?;
        published.set_permissions(std::fs::Permissions::from_mode(mode))?;
    }
    Ok(())
}

async fn apply_install_files<F>(
    files: &[InstallFile],
    snapshots: &[Option<FileSnapshot>],
    mut write: F,
) -> Result<()>
where
    F: for<'a> FnMut(
        &'a InstallFile,
    ) -> std::pin::Pin<
        Box<dyn std::future::Future<Output = Result<()>> + Send + 'a>,
    >,
{
    for (index, file) in files.iter().enumerate() {
        let mut attempted = false;
        let result = async {
            if capture_file(file.path.declared()).await? != snapshots[index] {
                bail!(
                    "proxy installation input changed: {}",
                    file.path.declared().display()
                );
            }
            attempted = true;
            write(file).await
        }
        .await;
        if let Err(error) = result {
            let mut rollback_errors = Vec::new();
            let touched = index + usize::from(attempted);
            for previous in (0..touched).rev() {
                if let Err(rollback) =
                    restore_install_file(&files[previous], snapshots[previous].as_ref()).await
                {
                    rollback_errors.push(format!(
                        "{}: {rollback:#}",
                        files[previous].path.declared().display()
                    ));
                }
            }
            if rollback_errors.is_empty() {
                return Err(error);
            }
            return Err(error.context(format!(
                "proxy installation rollback incomplete: {}",
                rollback_errors.join("; ")
            )));
        }
    }
    Ok(())
}

async fn restore_install_file(file: &InstallFile, snapshot: Option<&FileSnapshot>) -> Result<()> {
    let current = capture_file(file.path.declared()).await?;
    if current.as_ref() == snapshot {
        return Ok(());
    }
    if current
        .as_ref()
        .is_none_or(|current| current.bytes != file.bytes)
    {
        bail!("file changed during installation; preserving it");
    }
    #[cfg(unix)]
    if current
        .as_ref()
        .is_some_and(|current| current.mode != Some(0o600) && current.mode != file.mode)
    {
        bail!("file permissions changed during installation; preserving it");
    }
    if let Some(snapshot) = snapshot {
        write_install_file(&InstallFile {
            path: file.path.clone(),
            bytes: snapshot.bytes.clone(),
            mode: snapshot.mode,
        })
        .await
    } else {
        file.path.verify()?;
        tokio::fs::remove_file(&file.path.resolved)
            .await
            .context("removing newly installed proxy file")
    }
}

fn manifest_path(shine_dir: &Path) -> PathBuf {
    shine_dir.join("proxy-manifest.toml")
}

async fn load_manifest(shine_dir: &Path) -> Result<ProxyManifest> {
    let path = manifest_path(shine_dir);
    match tokio::fs::read_to_string(&path).await {
        Ok(contents) => toml::from_str(&contents)
            .map_err(crate::config::config_parse_error)
            .with_context(|| format!("parsing {}", path.display())),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(ProxyManifest::default()),
        Err(error) => Err(error).with_context(|| format!("reading {}", path.display())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(any(unix, windows))]
    #[test]
    fn proxy_launcher_rendering_rejects_unrepresentable_paths() {
        #[cfg(unix)]
        let raw = {
            use std::os::unix::ffi::OsStringExt;
            PathBuf::from(OsString::from_vec(b"state-\xff".to_vec()))
        };
        #[cfg(windows)]
        let raw = {
            use std::os::windows::ffi::OsStringExt;
            PathBuf::from(OsString::from_wide(&[b's' as u16, 0xd800]))
        };
        for windows in [false, true] {
            for (state, target, field) in [
                (raw.as_path(), Path::new("real-tool"), "configuration"),
                (Path::new("state"), raw.as_path(), "target"),
            ] {
                let result = prepare_shims(Path::new("bin"), "demo", target, state, windows);
                let error = match result {
                    Ok(files) => panic!(
                        "lossy launcher: {:?}",
                        String::from_utf8_lossy(&files[0].bytes)
                    ),
                    Err(error) => error,
                };
                assert!(error.to_string().contains(field), "{error:#}");
                assert!(error.to_string().contains("not valid UTF-8"), "{error:#}");
            }
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn proxy_install_rejects_native_runtime_alias_before_writing_installation_files() {
        use std::os::unix::ffi::OsStringExt;
        let root = crate::test_support::make_temp_dir("shine-proxy-native-path").await;
        let state = root.join(OsString::from_vec(b"state-\xff".to_vec()));
        if let Err(error) = std::fs::create_dir(&state) {
            eprintln!("filesystem cannot create non-UTF-8 fixture: {error}");
            std::fs::remove_dir_all(root).unwrap();
            return;
        }
        let alias = root.join("state-\u{fffd}");
        std::fs::create_dir(&alias).unwrap();
        std::fs::write(alias.join("preserve.txt"), "untouched").unwrap();
        let config = Config::new_for_test(&state);
        let original = "# retain configuration\n[env]\nTOKEN = 'original'\n";
        std::fs::write(config.config_path(), original).unwrap();

        let result = install_proxy_files(
            &config,
            "demo",
            &["TOKEN".into()],
            Path::new("/real/demo"),
            config.config_path(),
            false,
        )
        .await;

        assert!(
            result.is_err(),
            "unsupported runtime path published a launcher: {:?}",
            std::fs::read_to_string(config.bin_dir().join("demo"))
        );
        assert_eq!(
            std::fs::read_to_string(config.config_path()).unwrap(),
            original
        );
        assert!(!config.bin_dir().join("demo").exists());
        assert!(!manifest_path(&state).exists());
        assert_eq!(std::fs::read_dir(&alias).unwrap().count(), 1);
        assert_eq!(
            std::fs::read(alias.join("preserve.txt")).unwrap(),
            b"untouched"
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    async fn proxy_install_commits_requested_mapping_and_preserves_unrelated_config() {
        for windows in [false, true] {
            let dir = crate::test_support::make_temp_dir("shine-proxy-install-success").await;
            let config = Config::new_for_test(&dir);
            let path = dir.join("project/shine.config.toml");
            tokio::fs::create_dir_all(path.parent().unwrap())
                .await
                .unwrap();
            tokio::fs::write(&path, "# retain this comment\n[env]\nPRIVATE = 'keep'\n[[env_proxy]]\ncommand = 'other'\nwith = ['OTHER']\n").await.unwrap();
            install_proxy_files(
                &config,
                "demo",
                &["KEY=ALIAS".into()],
                Path::new("/real/demo"),
                &path,
                windows,
            )
            .await
            .unwrap();
            let contents = tokio::fs::read_to_string(&path).await.unwrap();
            assert!(contents.contains("# retain this comment"));
            let table: toml::Table = toml::from_str(&contents).unwrap();
            assert_eq!(table["env"]["PRIVATE"].as_str(), Some("keep"));
            let rules: Vec<EnvProxyRule> = table["env_proxy"].clone().try_into().unwrap();
            assert_eq!(rules.len(), 2);
            assert_eq!(
                rules
                    .iter()
                    .find(|rule| rule.command == "demo")
                    .unwrap()
                    .with,
                ["KEY=ALIAS"]
            );
            assert_eq!(
                load_manifest(config.shine_dir()).await.unwrap().entries["demo"],
                Path::new("/real/demo")
            );
            assert!(config.bin_dir().join("demo").is_file());
            assert_eq!(config.bin_dir().join("demo.cmd").is_file(), windows);
            assert_eq!(config.bin_dir().join("demo.ps1").is_file(), windows);
            #[cfg(unix)]
            assert_eq!(
                capture_file(&path).await.unwrap().unwrap().mode,
                Some(0o600)
            );
            tokio::fs::remove_dir_all(dir).await.unwrap();
        }
    }

    #[tokio::test]
    async fn invalid_proxy_state_preserves_all_installation_files() {
        for windows in [false, true] {
            for (rules, manifest) in [
                ("unknown='PROXY_DOCUMENT_CANARY' invalid\n", "[entries]\n"),
                ("env_proxy='PROXY_DOCUMENT_CANARY'\n", "[entries]\n"),
                ("[env]\nKEY='value'\n", "entries='PROXY_DOCUMENT_CANARY'\n"),
                (
                    "[env]\nKEY='value'\n",
                    "unknown='PROXY_DOCUMENT_CANARY' invalid\n",
                ),
            ] {
                let dir = crate::test_support::make_temp_dir("shine-proxy-invalid-state").await;
                let config = Config::new_for_test(&dir);
                let rule_path = config.shine_dir().join("config.toml");
                tokio::fs::create_dir_all(config.bin_dir()).await.unwrap();
                let launcher = config.bin_dir().join("demo");
                tokio::fs::write(&launcher, format!("# {MARKER} original"))
                    .await
                    .unwrap();
                tokio::fs::write(&rule_path, rules).await.unwrap();
                tokio::fs::write(manifest_path(config.shine_dir()), manifest)
                    .await
                    .unwrap();
                let paths = [
                    launcher.clone(),
                    rule_path.clone(),
                    manifest_path(config.shine_dir()),
                ];
                let mut before = Vec::new();
                for path in &paths {
                    before.push(capture_file(path).await.unwrap());
                }
                let error = install_proxy_files(
                    &config,
                    "demo",
                    &["KEY".into()],
                    Path::new("/real/demo"),
                    &rule_path,
                    windows,
                )
                .await
                .unwrap_err();
                let text = format!("{error:#}\n{error:?}");
                assert!(!text.contains("PROXY_DOCUMENT_CANARY"), "{text}");
                assert!(text.contains("parsing env proxy"), "{text}");
                if manifest != "[entries]\n" {
                    let error = uninstall_for_platform(&config, "demo", windows)
                        .await
                        .unwrap_err();
                    let text = format!("{error:#}\n{error:?}");
                    assert!(!text.contains("PROXY_DOCUMENT_CANARY"), "{text}");
                    assert!(text.contains("proxy-manifest.toml"), "{text}");
                }
                for (path, previous) in paths.iter().zip(before) {
                    assert!(capture_file(path).await.unwrap() == previous);
                }
                assert!(!config.bin_dir().join("demo.cmd").exists());
                assert!(!config.bin_dir().join("demo.ps1").exists());
                tokio::fs::remove_dir_all(dir).await.unwrap();
            }
        }
    }

    #[tokio::test]
    async fn proxy_install_rolls_back_every_failed_write_including_visible_replacements() {
        for existing in [false, true] {
            for after_write in [false, true] {
                for failed_index in 0..5 {
                    let dir = crate::test_support::make_temp_dir("shine-proxy-rollback").await;
                    let mut files = prepare_shims(
                        &dir.join("bin"),
                        "demo",
                        Path::new("/real/demo"),
                        &dir,
                        true,
                    )
                    .unwrap();
                    files.extend([
                        InstallFile {
                            path: OutputPath::new(&dir, &dir.join("config.toml")).unwrap(),
                            bytes: b"new rules".to_vec(),
                            mode: Some(0o600),
                        },
                        InstallFile {
                            path: OutputPath::new(&dir, &dir.join("proxy-manifest.toml")).unwrap(),
                            bytes: b"new receipt".to_vec(),
                            mode: Some(0o600),
                        },
                    ]);
                    if existing {
                        for file in &files {
                            write_install_file(&InstallFile {
                                path: file.path.clone(),
                                bytes: format!("# {MARKER} original").into_bytes(),
                                mode: Some(0o600),
                            })
                            .await
                            .unwrap();
                        }
                    }
                    let snapshots = capture_install_files(&files, 3).await.unwrap();
                    let failed_path = files[failed_index].path.clone();
                    let result = apply_install_files(&files, &snapshots, |file| {
                        let fail = file.path.resolved == failed_path.resolved;
                        Box::pin(async move {
                            if fail && !after_write {
                                bail!("injected write failure");
                            }
                            write_install_file(file).await?;
                            if fail {
                                bail!("injected synchronization failure");
                            }
                            Ok(())
                        })
                    })
                    .await;
                    assert!(result.is_err());
                    for (file, previous) in files.iter().zip(&snapshots) {
                        assert!(
                            capture_file(file.path.declared()).await.unwrap() == *previous,
                            "{}",
                            file.path.declared().display()
                        );
                    }
                    tokio::fs::remove_dir_all(dir).await.unwrap();
                }
            }
        }
    }

    #[tokio::test]
    async fn proxy_rollback_preserves_concurrent_edits_and_reports_incomplete_restore() {
        let dir = crate::test_support::make_temp_dir("shine-proxy-rollback-edit").await;
        let files = prepare_shims(&dir, "demo", Path::new("/real/demo"), &dir, true).unwrap();
        let snapshots = capture_install_files(&files, 3).await.unwrap();
        let edited = files[0].path.resolved.clone();
        let failed = files[2].path.clone();
        let error = apply_install_files(&files, &snapshots, |file| {
            let edited = edited.clone();
            let fail = file.path.resolved == failed.resolved;
            Box::pin(async move {
                if fail {
                    tokio::fs::write(edited, b"user edit").await?;
                    bail!("injected failure");
                }
                write_install_file(file).await
            })
        })
        .await
        .unwrap_err();
        assert!(error.to_string().contains("rollback incomplete"));
        assert_eq!(tokio::fs::read(&edited).await.unwrap(), b"user edit");
        assert!(!files[1].path.resolved.exists());
        tokio::fs::remove_dir_all(dir).await.unwrap();
    }

    #[test]
    fn proxy_command_must_be_a_bare_name() {
        assert!(validate_command("gh").is_ok());
        assert!(validate_command("tool-name").is_ok());
        assert!(validate_command("../gh").is_err());
        assert!(validate_command("a/b").is_err());
    }

    #[tokio::test]
    async fn windows_proxy_rejects_executable_names_before_writing_state() {
        let dir = crate::test_support::make_temp_dir("shine-proxy-extension").await;
        let config = Config::new_for_test(&dir);
        for name in [
            "gh.exe", "gh.EXE", "tool.com", "tool.bat", "tool.cmd", "tool.ps1",
        ] {
            let error = install_proxy_files(
                &config,
                name,
                &["TOKEN".into()],
                &dir.join("target.exe"),
                &dir.join("config.toml"),
                true,
            )
            .await
            .unwrap_err();
            assert!(
                error
                    .to_string()
                    .contains("must omit executable extensions")
            );
            // Legacy names remain accepted for uninstall so users can remove old shims.
            assert!(validate_command(name).is_ok());
        }
        assert!(validate_install_command("gh", true).is_ok());
        assert!(validate_install_command("tool.v2", true).is_ok());
        assert!(validate_install_command("gh.exe", false).is_ok());
        assert!(std::fs::read_dir(&dir).unwrap().next().is_none());
        tokio::fs::remove_dir_all(dir).await.unwrap();
    }

    #[tokio::test]
    async fn proxy_install_rejects_shine_before_writing_state() {
        let dir = crate::test_support::make_temp_dir("shine-proxy-self").await;
        let config = Config::new_for_test(&dir);
        for name in ["shine", "ShInE", "shine.exe", "SHINE.EXE"] {
            let error = install(&config, name, &["TOKEN".into()]).await.unwrap_err();
            assert!(error.to_string().contains("cannot proxy Shine itself"));
        }
        assert!(std::fs::read_dir(&dir).unwrap().next().is_none());
        tokio::fs::remove_dir_all(dir).await.unwrap();
    }

    async fn install_windows_demo(config: &Config, target: &Path) -> Result<()> {
        install_proxy_files(config, "demo", &[], target, config.config_path(), true).await
    }

    async fn proxy_state_bytes(config: &Config) -> (Vec<u8>, Vec<u8>) {
        let rules = tokio::fs::read(config.config_path()).await.unwrap();
        let receipt = tokio::fs::read(manifest_path(config.shine_dir()))
            .await
            .unwrap();
        (rules, receipt)
    }

    async fn uninstall_fixture(dir: &Path) -> Config {
        let config = Config::new_for_test(dir);
        install_proxy_files(
            &config,
            "demo",
            &["TOKEN".into()],
            &dir.join("real"),
            config.config_path(),
            true,
        )
        .await
        .unwrap();
        assert!(
            load_manifest(config.shine_dir())
                .await
                .unwrap()
                .entries
                .contains_key("demo")
        );
        config
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn self_mirror_proxy_cleanup_preserves_rule_receipt_and_launchers() {
        let dir = crate::test_support::make_temp_dir("shine-mirror-proxy").await;
        let config = uninstall_fixture(&dir).await;
        let before = proxy_state_bytes(&config).await;
        let mirror = dir.join("overlay");
        std::os::unix::fs::symlink(config.bin_dir(), &mirror).unwrap();
        let error = uninstall_reviewed(&config, "demo", true, Some((false, true)))
            .await
            .unwrap_err();
        assert!(format!("{error:#}").contains("managed mirrors"));
        assert_eq!(proxy_state_bytes(&config).await, before);
        assert!(config.bin_dir().join("demo").is_file());
        assert!(
            install_proxy_files(
                &config,
                "other",
                &[],
                &dir.join("real"),
                config.config_path(),
                true
            )
            .await
            .is_err()
        );
        assert!(!config.bin_dir().join("other").exists());
        tokio::fs::remove_dir_all(dir).await.unwrap();
    }

    #[tokio::test]
    async fn proxy_uninstall_preflights_every_launcher_and_preserves_state_on_conflict() {
        let dir = crate::test_support::make_temp_dir("shine-proxy-uninstall-conflict").await;
        for name in ["demo", "demo.cmd", "demo.ps1"] {
            let config = uninstall_fixture(&dir.join(name)).await;
            let foreign = config.bin_dir().join(name);
            tokio::fs::write(&foreign, b"user replacement")
                .await
                .unwrap();
            let state_before = proxy_state_bytes(&config).await;
            let mut launchers = Vec::new();
            for candidate in ["demo", "demo.cmd", "demo.ps1"] {
                let path = config.bin_dir().join(candidate);
                launchers.push((path.clone(), tokio::fs::read(path).await.unwrap()));
            }
            assert!(uninstall_for_platform(&config, "demo", true).await.is_err());
            assert_eq!(proxy_state_bytes(&config).await, state_before);
            for (path, bytes) in launchers {
                assert_eq!(tokio::fs::read(path).await.unwrap(), bytes);
            }
        }
        tokio::fs::remove_dir_all(dir).await.unwrap();
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn self_removal_preserves_proxy_config_security_and_streams() {
        let dir = crate::test_support::make_temp_dir("shine-self-proxy-security").await;
        let config = uninstall_fixture(&dir).await;
        let path = config.config_path();
        let stream = dir.join("config.toml:personal");
        std::fs::write(&stream, b"personal stream").unwrap();
        let security = |script: &str| {
            let result = std::process::Command::new("powershell.exe")
                .args(["-NoProfile", "-NonInteractive", "-Command", script])
                .env_remove("PSModulePath")
                .env("SHINE_TEST_CONFIG", path)
                .output()
                .unwrap();
            assert!(result.status.success(), "{result:?}");
            result.stdout
        };
        security(
            "$ErrorActionPreference='Stop'; $a=Get-Acl -LiteralPath $env:SHINE_TEST_CONFIG; $a.SetAccessRuleProtection($true,$true); Set-Acl -LiteralPath $env:SHINE_TEST_CONFIG -AclObject $a",
        );
        let query = "(Get-Acl -LiteralPath $env:SHINE_TEST_CONFIG).Sddl";
        let before = security(query);
        uninstall_reviewed(&config, "demo", true, Some((false, true)))
            .await
            .unwrap();
        assert_eq!(security(query), before);
        assert_eq!(std::fs::read(stream).unwrap(), b"personal stream");
        assert!(!std::fs::read_to_string(path).unwrap().contains("env_proxy"));
        tokio::fs::remove_dir_all(dir).await.unwrap();
    }

    #[tokio::test]
    async fn self_removal_preserves_proxy_edits_even_with_the_original_marker() {
        let dir = crate::test_support::make_temp_dir("shine-self-proxy-edit").await;
        let config = uninstall_fixture(&dir).await;
        let path = config.bin_dir().join("demo.cmd");
        let mut edited = tokio::fs::read(&path).await.unwrap();
        edited.extend_from_slice(b"REM custom setting\r\n");
        tokio::fs::write(&path, &edited).await.unwrap();
        let before = proxy_state_bytes(&config).await;
        for dry in [true, false] {
            let error = uninstall_reviewed(&config, "demo", true, Some((dry, true)))
                .await
                .unwrap_err();
            assert!(error.to_string().contains("edited"));
            assert_eq!(tokio::fs::read(&path).await.unwrap(), edited);
            assert_eq!(proxy_state_bytes(&config).await, before);
        }
        tokio::fs::remove_dir_all(dir).await.unwrap();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn proxy_uninstall_rejects_links_even_when_the_target_has_a_proxy_marker() {
        let dir = crate::test_support::make_temp_dir("shine-proxy-uninstall-link").await;
        for dangling in [false, true] {
            let config = uninstall_fixture(&dir.join(dangling.to_string())).await;
            let launcher = config.bin_dir().join("demo.ps1");
            tokio::fs::remove_file(&launcher).await.unwrap();
            let target = config.shine_dir().join("target");
            if !dangling {
                tokio::fs::write(&target, MARKER).await.unwrap();
            }
            tokio::fs::symlink(&target, &launcher).await.unwrap();
            let before = proxy_state_bytes(&config).await;
            assert!(uninstall_for_platform(&config, "demo", true).await.is_err());
            assert_eq!(tokio::fs::read_link(launcher).await.unwrap(), target);
            assert!(config.bin_dir().join("demo").is_file());
            assert_eq!(proxy_state_bytes(&config).await, before);
        }
        tokio::fs::remove_dir_all(dir).await.unwrap();
    }

    #[tokio::test]
    async fn proxy_project_install_and_uninstall_share_lifecycle_lock_and_receipts() {
        let dir = crate::test_support::make_temp_dir("shine-proxy-lifecycle").await;
        let config = uninstall_fixture(&dir).await;
        let project = dir.join("project/shine.config.toml");
        tokio::fs::create_dir_all(project.parent().unwrap())
            .await
            .unwrap();
        tokio::fs::write(&project, "schema_version = 2\n")
            .await
            .unwrap();
        let guard = lock_proxy_lifecycle(&config).await.unwrap();
        let target = dir.join("real-other");
        let with = vec!["TOKEN".to_string()];
        let mut install = Box::pin(install_proxy_files(
            &config, "other", &with, &target, &project, true,
        ));
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(100), &mut install)
                .await
                .is_err()
        );
        assert!(!config.bin_dir().join("other").exists());
        assert!(
            !load_manifest(&dir)
                .await
                .unwrap()
                .entries
                .contains_key("other")
        );
        drop(guard);
        install.await.unwrap();
        uninstall_for_platform(&config, "demo", true).await.unwrap();
        let manifest = load_manifest(&dir).await.unwrap();
        assert_eq!(manifest.entries.len(), 1);
        assert_eq!(manifest.entries["other"], target);
        assert!(config.bin_dir().join("other.cmd").exists());
        tokio::fs::remove_dir_all(dir).await.unwrap();
    }

    #[tokio::test]
    async fn proxy_uninstall_rechecks_launchers_before_each_removal() {
        let dir = crate::test_support::make_temp_dir("shine-proxy-uninstall-recheck").await;
        let config = uninstall_fixture(&dir).await;
        let path = config.bin_dir().join("demo.cmd");
        let snapshot = capture_file(&path).await.unwrap();
        tokio::fs::remove_file(&path).await.unwrap();
        tokio::fs::write(&path, b"replacement after preflight")
            .await
            .unwrap();
        assert!(
            remove_uninstall_launcher(&OutputPath::new(&dir, &path).unwrap(), snapshot.as_ref())
                .await
                .is_err()
        );
        assert_eq!(
            tokio::fs::read(&path).await.unwrap(),
            b"replacement after preflight"
        );
        let absent = config.bin_dir().join("new-launcher");
        tokio::fs::write(&absent, b"new file after preflight")
            .await
            .unwrap();
        assert!(
            remove_uninstall_launcher(&OutputPath::new(&dir, &absent).unwrap(), None)
                .await
                .is_err()
        );
        assert!(absent.is_file());
        tokio::fs::remove_dir_all(dir).await.unwrap();
    }

    #[tokio::test]
    async fn proxy_uninstall_preserves_replacement_while_waiting_for_config_lock() {
        let dir = crate::test_support::make_temp_dir("shine-proxy-uninstall-race").await;
        let config = uninstall_fixture(&dir).await;
        let state_before = proxy_state_bytes(&config).await;
        let guard = crate::config::env_write::lock_target(config.config_path())
            .await
            .unwrap();
        let mut uninstall = Box::pin(uninstall_for_platform(&config, "demo", true));
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(250), &mut uninstall)
                .await
                .is_err()
        );
        let replaced = config.bin_dir().join("demo.ps1");
        tokio::fs::remove_file(&replaced).await.unwrap();
        tokio::fs::write(&replaced, b"independently installed replacement")
            .await
            .unwrap();
        drop(guard);
        assert!(uninstall.await.is_err());
        assert_eq!(
            tokio::fs::read(&replaced).await.unwrap(),
            b"independently installed replacement"
        );
        assert_eq!(proxy_state_bytes(&config).await, state_before);
        assert!(config.bin_dir().join("demo").exists());
        assert!(config.bin_dir().join("demo.cmd").exists());
        tokio::fs::remove_dir_all(dir).await.unwrap();
    }

    #[tokio::test]
    async fn proxy_uninstall_removes_owned_launchers_rule_and_receipt() {
        let dir = crate::test_support::make_temp_dir("shine-proxy-uninstall-owned").await;
        let config = uninstall_fixture(&dir).await;
        uninstall_for_platform(&config, "demo", true).await.unwrap();
        for name in ["demo", "demo.cmd", "demo.ps1"] {
            assert!(!config.bin_dir().join(name).exists());
        }
        let table: toml::Table = toml::from_str(
            &tokio::fs::read_to_string(config.config_path())
                .await
                .unwrap(),
        )
        .unwrap();
        assert!(!table.contains_key("env_proxy"));
        assert!(
            load_manifest(config.shine_dir())
                .await
                .unwrap()
                .entries
                .is_empty()
        );
        tokio::fs::remove_dir_all(dir).await.unwrap();
    }

    #[test]
    fn absolute_target_preserves_symlink_dispatch_name() {
        let relative = PathBuf::from("bin/cargo");
        let resolved = absolute_path(relative).unwrap();
        assert!(resolved.ends_with("bin/cargo"));
        assert!(!resolved.ends_with("rustup"));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn target_discovery_skips_bin_alias_without_resolving_executable_name() {
        use std::os::unix::fs::PermissionsExt;
        let dir = crate::test_support::make_temp_dir("shine-proxy-paths").await;
        let bin = dir.join("bin");
        let real = dir.join("real");
        tokio::fs::create_dir_all(&bin).await.unwrap();
        tokio::fs::create_dir_all(&real).await.unwrap();
        tokio::fs::write(bin.join("cargo"), MARKER).await.unwrap();
        tokio::fs::write(real.join("rustup"), b"real executable")
            .await
            .unwrap();
        tokio::fs::set_permissions(real.join("rustup"), std::fs::Permissions::from_mode(0o755))
            .await
            .unwrap();
        tokio::fs::symlink(real.join("rustup"), real.join("cargo"))
            .await
            .unwrap();
        let alias = dir.join("bin-alias");
        tokio::fs::symlink(&bin, &alias).await.unwrap();
        assert!(find_target_in_paths("cargo", &bin, [alias.clone()]).is_err());
        assert_eq!(
            find_target_in_paths("cargo", &bin, [alias, real.clone()]).unwrap(),
            real.join("cargo")
        );
        tokio::fs::remove_dir_all(dir).await.unwrap();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn target_discovery_skips_non_executable_files_and_links() {
        use std::os::unix::fs::PermissionsExt;
        let dir = crate::test_support::make_temp_dir("shine-proxy-executable").await;
        let shadow = dir.join("shadow");
        let real = dir.join("real");
        tokio::fs::create_dir_all(&shadow).await.unwrap();
        tokio::fs::create_dir_all(&real).await.unwrap();
        tokio::fs::write(shadow.join("tool"), b"not executable")
            .await
            .unwrap();
        tokio::fs::set_permissions(shadow.join("tool"), std::fs::Permissions::from_mode(0o644))
            .await
            .unwrap();
        tokio::fs::write(real.join("tool"), b"executable")
            .await
            .unwrap();
        tokio::fs::set_permissions(real.join("tool"), std::fs::Permissions::from_mode(0o755))
            .await
            .unwrap();
        let bin = dir.join("bin");
        assert!(find_target_in_paths("tool", &bin, [shadow.clone()]).is_err());
        assert_eq!(
            find_target_in_paths("tool", &bin, [shadow.clone(), real.clone()]).unwrap(),
            real.join("tool")
        );
        tokio::fs::symlink(shadow.join("tool"), shadow.join("linked"))
            .await
            .unwrap();
        assert!(find_target_in_paths("linked", &bin, [shadow]).is_err());
        tokio::fs::remove_dir_all(dir).await.unwrap();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn proxy_without_active_rule_needs_verified_installation() {
        let dir = crate::test_support::make_temp_dir("shine-proxy-no-rule").await;
        let config = Config::new_for_test(&dir);
        let output = dir.join("executed");
        exec(
            &config,
            Path::new("/bin/sh"),
            "project-command",
            &[
                "-c".into(),
                "printf reached > \"$1\"".into(),
                "sh".into(),
                output.clone().into_os_string(),
            ],
        )
        .await
        .unwrap_err();
        assert!(!output.exists());
        assert!(
            exec(&config, &dir.join("missing"), "project-command", &[])
                .await
                .is_err()
        );
        tokio::fs::remove_dir_all(dir).await.unwrap();
    }

    #[allow(clippy::await_holding_lock)]
    #[tokio::test(flavor = "current_thread")]
    async fn toggle_save_stays_successful_when_effective_state_reload_fails() {
        const CHILD: &str = "SHINE_TEST_PROXY_RELOAD_OUTPUT_CHILD";
        if std::env::var_os(CHILD).is_none() {
            // A separate test process captures the real println!/eprintln! streams
            // without changing production output plumbing or racing global descriptors.
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "env::proxy::tests::toggle_save_stays_successful_when_effective_state_reload_fails",
                    "--nocapture",
                ])
                .current_dir(env!("CARGO_MANIFEST_DIR"))
                .env(CHILD, "1")
                .output()
                .unwrap();
            assert_eq!(output.status.code(), Some(0), "{output:?}");
            let stdout = String::from_utf8_lossy(&output.stdout);
            let stderr = String::from_utf8_lossy(&output.stderr);
            let warning =
                "Warning: proxy rule was saved, but effective state could not be verified:";
            assert!(stderr.contains(warning), "{output:?}");
            assert!(!stdout.contains(warning), "{output:?}");
            assert!(
                stdout.contains("disabled transparent proxy demo in global config"),
                "{output:?}"
            );
            assert!(
                !stderr.contains("disabled transparent proxy demo"),
                "{output:?}"
            );
            for stream in [&stdout, &stderr] {
                assert!(!stream.contains("Current effective state:"), "{output:?}");
                assert!(!stream.contains(['\r', '\t', '\u{1b}']), "{stream:?}");
                assert!(
                    !stream.lines().any(|line| line.starts_with("FORGED=")),
                    "{stream:?}"
                );
            }
            return;
        }
        let _guard = crate::test_support::env_lock();
        let dir = crate::test_support::make_temp_dir("shine-proxy-reload").await;
        let renamed = dir.with_extension(if cfg!(unix) {
            "display\nFORGED=path\r\t\u{1b}中文"
        } else {
            "display中文"
        });
        std::fs::rename(&dir, &renamed).unwrap();
        let dir = renamed;
        let original_cwd = std::env::current_dir().unwrap();
        std::env::set_current_dir(&dir).unwrap();
        // SAFETY: the environment guard restores process state on return or panic.
        unsafe { std::env::set_var("SHINE_CONFIG_DIR", &dir) };
        let config = Config::new_for_test(&dir);
        tokio::fs::write(
            config.config_path(),
            "[[env_proxy]]\ncommand = 'demo'\nwith = ['DEMO']\n",
        )
        .await
        .unwrap();
        // Only a failure to resolve rules prevents a post-save report.
        tokio::fs::write(dir.join("shine.config.toml"), "invalid = [")
            .await
            .unwrap();
        assert!(Config::load_read_only_without_env().await.is_err());
        set_enabled(&config, "demo", false, false).await.unwrap();
        let document: toml::Value = toml::from_str(
            &tokio::fs::read_to_string(config.config_path())
                .await
                .unwrap(),
        )
        .unwrap();
        assert_eq!(document["env_proxy"][0]["enabled"].as_bool(), Some(false));
        assert_eq!(
            tokio::fs::read_to_string(dir.join("shine.config.toml"))
                .await
                .unwrap(),
            "invalid = ["
        );
        std::env::set_current_dir(original_cwd).unwrap();
        tokio::fs::remove_dir_all(dir).await.unwrap();
    }

    #[allow(clippy::await_holding_lock)]
    #[tokio::test(flavor = "current_thread")]
    async fn proxy_removal_reload_rejects_unrelated_concurrent_edits() {
        let guard = crate::test_support::env_lock();
        let root = crate::test_support::make_temp_dir("shine-proxy-removal").await;
        std::env::set_current_dir(&root).unwrap();
        // SAFETY: the environment guard restores process state and cwd.
        unsafe { std::env::set_var("SHINE_CONFIG_DIR", &root) };
        let path = root.join("config.toml");
        std::fs::write(&path, "[[env_proxy]]\ncommand='demo'\nwith=['TEST']\n").unwrap();
        let config = Config::load_read_only().await.unwrap();
        let target = crate::config::env_write::ConfigTarget::new(&root, &path).unwrap();
        rules::save_locked(&target, &path, "demo", RuleEdit::Remove)
            .await
            .unwrap();
        let concurrent = "self_install_dest='different'\n";
        std::fs::write(&path, concurrent).unwrap();
        let err = reload_after_removal(config, &["demo".into()])
            .await
            .unwrap_err();
        assert!(err.to_string().contains("configuration changed"), "{err:#}");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), concurrent);
        drop(guard);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    async fn rule_mutation_replaces_only_matching_command() {
        let dir = crate::test_support::make_temp_dir("shine-env-proxy").await;
        let config = Config::new_for_test(&dir);
        let path = config.config_path();
        tokio::fs::write(
            path,
            "[[env_proxy]]\ncommand = \"gh\"\nwith = [\"OLD\"]\n\n[[env_proxy]]\ncommand = \"docker\"\nwith = [\"DOCKER_TOKEN\"]\n",
        )
        .await
        .unwrap();
        install_proxy_files(
            &config,
            "gh",
            &["GH_TOKEN".into()],
            &dir.join("real-gh"),
            path,
            true,
        )
        .await
        .unwrap();
        let parsed: toml::Table =
            toml::from_str(&tokio::fs::read_to_string(path).await.unwrap()).unwrap();
        let rules: Vec<EnvProxyRule> = parsed["env_proxy"].clone().try_into().unwrap();
        assert_eq!(rules.len(), 2);
        assert_eq!(
            rules.iter().find(|rule| rule.command == "gh").unwrap().with,
            ["GH_TOKEN"]
        );
        assert!(rules.iter().any(|rule| rule.command == "docker"));
        tokio::fs::remove_dir_all(dir).await.unwrap();
    }

    #[tokio::test]
    async fn proxy_launchers_pin_absolute_config_with_platform_quoting() {
        let dir = crate::test_support::make_temp_dir("shine-proxy-config").await;
        let state = dir.join("state with 'quotes' and %NAME%");
        let target = dir.join("real tool");
        let config = Config::new_for_test(&state);
        install_windows_demo(&config, &target).await.unwrap();
        let sh = tokio::fs::read_to_string(config.bin_dir().join("demo"))
            .await
            .unwrap();
        assert!(sh.contains(&format!(
            "--config-dir {} env proxy",
            shell_quote::single_quote(&state.display().to_string())
        )));
        let cmd = tokio::fs::read_to_string(config.bin_dir().join("demo.cmd"))
            .await
            .unwrap();
        assert!(cmd.contains(&format!(
            "--config-dir \"{}\" env proxy",
            state.display().to_string().replace('%', "%%")
        )));
        let ps = tokio::fs::read_to_string(config.bin_dir().join("demo.ps1"))
            .await
            .unwrap();
        assert!(ps.contains(&format!(
            "--config-dir '{}' env proxy",
            state.display().to_string().replace('\'', "''")
        )));
        tokio::fs::remove_dir_all(dir).await.unwrap();
    }

    #[test]
    fn legacy_rule_defaults_to_enabled() {
        let rule: EnvProxyRule =
            toml::from_str("command = \"gh\"\nwith = [\"GH_TOKEN\"]\n").unwrap();
        assert!(rule.enabled);
    }

    #[cfg(unix)]
    #[allow(clippy::await_holding_lock)]
    #[tokio::test(flavor = "current_thread")]
    async fn proxy_rule_mutations_keep_config_private_and_preserve_env() {
        use std::os::unix::fs::PermissionsExt;
        let _guard = crate::test_support::env_lock();
        let dir = crate::test_support::make_temp_dir("shine-proxy-private").await;
        let dir = tokio::fs::canonicalize(dir).await.unwrap();
        for project in [false, true] {
            let root = dir.join(if project { "project" } else { "global" });
            let state = root.join("state");
            tokio::fs::create_dir_all(&state).await.unwrap();
            std::env::set_current_dir(&root).unwrap();
            // SAFETY: env_lock holds and restores the process environment and cwd.
            unsafe { std::env::set_var("SHINE_CONFIG_DIR", &state) };
            let path = if project {
                root.join("shine.config.toml")
            } else {
                state.join("config.toml")
            };
            crate::persist::atomic_write_private(
                &path,
                b"# retained\n[env]\nTOKEN = 'synthetic-value'\n",
            )
            .await
            .unwrap();
            let config = Config::load_read_only().await.unwrap();
            assert_eq!(config.is_project_config(), project);
            assert_eq!(config.config_path(), path);
            let mut before_uninstall = Vec::new();
            for action in 0..3 {
                match action {
                    0 => install_proxy_files(
                        &config,
                        "demo",
                        &["TOKEN".into()],
                        &root.join("real-demo"),
                        &path,
                        true,
                    )
                    .await
                    .unwrap(),
                    1 => {
                        let config = Config::load_read_only().await.unwrap();
                        set_enabled(&config, "demo", false, project).await.unwrap();
                        before_uninstall = tokio::fs::read(&path).await.unwrap();
                    }
                    _ => uninstall_for_platform(&config, "demo", true).await.unwrap(),
                }
                assert_eq!(
                    tokio::fs::metadata(&path)
                        .await
                        .unwrap()
                        .permissions()
                        .mode()
                        & 0o777,
                    0o600
                );
                let contents = tokio::fs::read_to_string(&path).await.unwrap();
                assert!(contents.contains("# retained"));
                let table: toml::Table = toml::from_str(&contents).unwrap();
                assert_eq!(table["env"]["TOKEN"].as_str(), Some("synthetic-value"));
                if action < 2 || project {
                    let rules: Vec<EnvProxyRule> = table["env_proxy"].clone().try_into().unwrap();
                    assert_eq!(rules.len(), 1);
                    assert_eq!(rules[0].enabled, action == 0);
                } else {
                    assert!(!table.contains_key("env_proxy"));
                }
            }
            // Uninstall owns global rules and launchers; a project override remains intact.
            if project {
                assert_eq!(tokio::fs::read(&path).await.unwrap(), before_uninstall);
            }
            assert!(
                load_manifest(config.shine_dir())
                    .await
                    .unwrap()
                    .entries
                    .is_empty()
            );
            for name in ["demo", "demo.cmd", "demo.ps1"] {
                assert!(!config.bin_dir().join(name).exists());
            }
        }
        drop(_guard);
        tokio::fs::remove_dir_all(dir).await.unwrap();
    }

    #[tokio::test]
    async fn windows_proxy_preflights_all_launchers_before_writing() {
        let dir = crate::test_support::make_temp_dir("shine-proxy-conflict").await;
        for occupied in ["demo", "demo.cmd", "demo.ps1"] {
            let config = Config::new_for_test(&dir.join(occupied));
            let bin = config.bin_dir();
            tokio::fs::create_dir_all(bin).await.unwrap();
            let foreign = bin.join(occupied);
            tokio::fs::write(&foreign, b"user launcher").await.unwrap();
            assert!(
                install_windows_demo(&config, &dir.join("real-demo"))
                    .await
                    .is_err()
            );
            assert_eq!(tokio::fs::read(&foreign).await.unwrap(), b"user launcher");
            assert!(!config.config_path().exists());
            assert!(!manifest_path(config.shine_dir()).exists());
            for candidate in ["demo", "demo.cmd", "demo.ps1"] {
                assert_eq!(bin.join(candidate).exists(), candidate == occupied);
            }
        }
        let config = Config::new_for_test(&dir.join("owned"));
        let bin = config.bin_dir();
        install_windows_demo(&config, &dir.join("first"))
            .await
            .unwrap();
        let before = tokio::fs::read(bin.join("demo")).await.unwrap();
        let state_before = proxy_state_bytes(&config).await;
        tokio::fs::write(bin.join("demo.ps1"), b"user replacement")
            .await
            .unwrap();
        assert!(
            install_windows_demo(&config, &dir.join("second"))
                .await
                .is_err()
        );
        assert_eq!(tokio::fs::read(bin.join("demo")).await.unwrap(), before);
        assert_eq!(proxy_state_bytes(&config).await, state_before);
        tokio::fs::remove_file(bin.join("demo.ps1")).await.unwrap();
        install_windows_demo(&config, &dir.join("second"))
            .await
            .unwrap();
        for name in ["demo", "demo.cmd", "demo.ps1"] {
            assert!(
                tokio::fs::read_to_string(bin.join(name))
                    .await
                    .unwrap()
                    .contains("second")
            );
        }
        tokio::fs::remove_dir_all(dir).await.unwrap();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn proxy_refuses_dangling_launcher_links() {
        let dir = crate::test_support::make_temp_dir("shine-proxy-link").await;
        let config = Config::new_for_test(&dir);
        tokio::fs::create_dir_all(config.bin_dir()).await.unwrap();
        let missing = dir.join("missing");
        tokio::fs::symlink(&missing, config.bin_dir().join("demo.cmd"))
            .await
            .unwrap();
        assert!(
            install_windows_demo(&config, &dir.join("real"))
                .await
                .is_err()
        );
        assert_eq!(
            tokio::fs::read_link(config.bin_dir().join("demo.cmd"))
                .await
                .unwrap(),
            missing
        );
        assert!(!config.bin_dir().join("demo").exists());
        assert!(!config.config_path().exists());
        assert!(!manifest_path(config.shine_dir()).exists());
        tokio::fs::remove_dir_all(dir).await.unwrap();
    }
}
