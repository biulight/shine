//! Managed PATH shims. Legacy rules cannot authorize automatic injection.

mod authorization;
mod launcher;
#[cfg(test)]
mod publication;
mod rules;
mod transaction;
mod values;

use crate::config::{Config, EnvProxyRule};
use crate::output::escape_controls;
use crate::{lifecycle_plan::RuntimeDirectory, persist::OutputPath, shell_quote};
use anyhow::{Context, Result, bail};
use authorization::{Association, Receipt};
#[cfg(test)]
use launcher::prepare_shims;
use rules::{Effective, RuleEdit, View};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    ffi::OsString,
    path::{Path, PathBuf},
};
use tokio::process::Command;
use transaction::{Operation, Scope};

const MARKER: &str = "shine-env-proxy";

#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ProxyManifest {
    entries: BTreeMap<String, Receipt>,
}

impl ProxyManifest {
    fn parse(snapshot: Option<&FileSnapshot>) -> Result<Self> {
        let Some(snapshot) = snapshot else {
            return Ok(Self::default());
        };
        toml::from_str(std::str::from_utf8(&snapshot.bytes)?)
            .map_err(crate::config::config_parse_error)
            .context("parsing env proxy manifest")
    }
}

pub async fn install(
    config: &Config,
    command: &str,
    with: &[String],
    source: Option<crate::config::ProxySource>,
    expected: Option<&Path>,
) -> Result<()> {
    use crate::config::{ProxyMapping, ProxySource};
    use std::io::IsTerminal;
    validate_command(command)?;
    if command.eq_ignore_ascii_case("shine") || command.eq_ignore_ascii_case("shine.exe") {
        bail!("cannot proxy Shine itself: the launcher would recursively invoke itself");
    }
    validate_install_command(command, cfg!(windows))?;
    let previous = EnvProxyRule::unique(&config.env_proxy, command)?;
    authorization::parse_mappings(with, cfg!(windows))?;
    let source = source.unwrap_or_else(|| match previous.map(|r| &r.mapping) {
        Some(ProxyMapping::Bound { source, .. }) => *source,
        _ => ProxySource::Inherit,
    });
    let rule = EnvProxyRule {
        command: command.into(),
        mapping: ProxyMapping::Bound {
            grant_id: uuid::Uuid::new_v4().to_string(),
            mappings: with.to_vec(),
            source,
        },
        enabled: previous.is_none_or(|r| r.enabled),
    };
    let target = find_target(command, config.bin_dir())?;
    anyhow::ensure!(
        expected.is_none_or(|p| p.is_absolute() && p.as_os_str() == target.as_os_str()),
        "--expect-target must match the exact absolute executable found on PATH"
    );
    let reviewed = inspect_target(&target, config.bin_dir())?.context("proxy target changed")?;
    let confirm = |recorded: bool| {
        // Quote the native path so a literal escape cannot look like a control character.
        eprintln!(
            "Proxy {command} -> {target:?} | mappings {} | source {} | {}",
            escape_controls(&with.join(", ")),
            source.name(),
            if rule.enabled { "enabled" } else { "disabled" }
        );
        eprintln!(
            "Warning: enabled wrappers automatically pass the mapped values to this program. \
             Shine 2.14.2 cannot load this user configuration. Back up the runtime and project settings before migration."
        );
        if expected.is_none() && (recorded || previous.is_some()) {
            anyhow::ensure!(
                std::io::stdin().is_terminal() && std::io::stderr().is_terminal(),
                "noninteractive proxy rebind requires --expect-target with the reviewed absolute path"
            );
            anyhow::ensure!(
                dialoguer::Confirm::new()
                    .with_prompt("Rebind this proxy?")
                    .default(false)
                    .interact()?,
                "proxy rebind cancelled"
            );
        }
        Ok(())
    };
    transaction::run(
        config,
        command,
        cfg!(windows),
        Operation::Grant {
            rule: &rule,
            target: &target,
        },
        None,
        confirm,
        |_, _| {
            anyhow::ensure!(
                find_target(command, config.bin_dir())?.as_os_str() == target.as_os_str()
                    && inspect_target(&target, config.bin_dir())?.as_ref() == Some(&reviewed),
                "proxy target changed during installation. Review and retry"
            );
            Ok(())
        },
    )
    .await?;
    println!(
        "installed transparent proxy {command} -> {}",
        escape_controls(&target.display().to_string())
    );
    Ok(())
}

async fn checked_launchers(
    state: &Path,
    command: &str,
    windows: bool,
    legacy_target: Option<&Path>,
) -> Result<(Vec<OutputPath>, Vec<Option<FileSnapshot>>)> {
    validate_install_command(command, windows)?;
    let paths = launcher::paths(command, state, windows)?;
    let snapshots = capture_files(&paths).await?;
    if legacy_target.is_some() {
        anyhow::ensure!(
            snapshots.iter().all(Option::is_some)
                && launcher::verify(state, command, legacy_target, windows, &snapshots)?
                    == Some(launcher::Format::Bound),
            "proxy launcher is missing or unbound; reinstall the proxy"
        );
    } else {
        launcher::verify_grant(state, command, windows, &snapshots)?;
    }
    Ok((paths, snapshots))
}

pub async fn list(config: &Config) -> Result<()> {
    let manifest = load_manifest(config.shine_dir()).await?;
    let view = View::read(config, cfg!(windows))?;
    let mut seen = std::collections::BTreeSet::new();
    let rules = view
        .entries()
        .map(|(name, mappings)| (name, Some(mappings)));
    let installed = manifest.entries.keys().map(|name| (name.as_str(), None));
    for (raw, mappings) in rules.chain(installed) {
        let name = if cfg!(windows) {
            raw.to_ascii_lowercase()
        } else {
            raw.to_owned()
        };
        if !seen.insert(name) {
            continue;
        }
        if mappings.is_none() && validate_install_command(raw, cfg!(windows)).is_err() {
            println!("Blocked: invalid proxy command in manifest");
            continue;
        }
        let command = escape_controls(raw);
        let mappings = mappings.unwrap_or_default();
        match view.describe(&manifest, raw).await {
            Ok(status) if mappings.is_empty() => println!("{command}: {status}"),
            Ok(status) => println!(
                "{command}: {} ({status})",
                escape_controls(&mappings.join(", "))
            ),
            Err(reason) => println!("{command}: blocked ({reason})"),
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
    let (existing_disable, list_edit) = {
        let scope = Scope::new(config.shine_dir(), path, None)?;
        let _guards = scope.lock().await?;
        config.verify_loaded_inputs("proxy toggle")?;
        let edit = if project {
            View::read(config, cfg!(windows))?.project_toggle(command, enabled)?
        } else {
            Some(RuleEdit::Toggle { enabled })
        };
        if let Some(edit) = edit {
            let list = matches!(edit, RuleEdit::ProjectList { .. });
            rules::save_locked(&scope, config, path, command, edit).await?;
            (false, list)
        } else {
            (true, false)
        }
    };
    println!(
        "{} transparent proxy {command} in {} ({})",
        if list_edit && enabled {
            "removed project restriction for"
        } else if project && enabled {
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
    if existing_disable {
        println!("Already listed in proxy.disable. Shine 2.14.2 ignores this restriction.");
    } else if list_edit && !enabled {
        println!("Shine 2.14.2 ignores proxy.disable. Keep older wrappers disabled separately.");
    } else if project && !enabled {
        println!(
            "This project restriction requires review before migration. The ordinary enable command cannot clear it."
        );
    }
    // Observational only: a successful save must not become a failed command
    // because a subsequent read races another editor or encounters invalid config.
    let inspection: Result<_> = async {
        let current = Config::load_read_only_without_env().await?;
        let manifest = load_manifest(current.shine_dir()).await?;
        Ok(View::read(&current, cfg!(windows))?
            .describe(&manifest, command)
            .await)
    }
    .await;
    match inspection {
        Ok(status) => match status {
            Ok(label) => println!("Current effective state: {label}"),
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
            *text = rules::render(text, command, RuleEdit::Remove, false, cfg!(windows))?;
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
    installation: &RuntimeDirectory,
    command: &str,
    dry_run: bool,
    yes: bool,
) -> Result<()> {
    validate_command(command)?;
    transaction::run(
        config,
        command,
        cfg!(windows),
        Operation::Remove(Some((dry_run, yes))),
        Some(installation),
        |yes| crate::self_install::confirm_removal("Remove this proxy?", yes),
        |_, _| Ok(()),
    )
    .await
}

async fn uninstall_reviewed(
    config: &Config,
    command: &str,
    windows: bool,
    review: Option<(bool, bool)>,
) -> Result<()> {
    uninstall_with(
        config,
        command,
        windows,
        review,
        |yes| crate::self_install::confirm_removal("Remove this proxy?", yes),
        |_, _| Ok(()),
    )
    .await
}

async fn uninstall_with(
    config: &Config,
    command: &str,
    windows: bool,
    review: Option<(bool, bool)>,
    confirm: impl FnOnce(bool) -> Result<()>,
    hook: impl FnMut(&Path, bool) -> Result<()>,
) -> Result<()> {
    transaction::run(
        config,
        command,
        windows,
        Operation::Remove(review),
        None,
        confirm,
        hook,
    )
    .await
}

pub async fn exec(
    config: &Config,
    legacy_target: Option<&Path>,
    command: &str,
    args: &[OsString],
    warn: fn(&Config),
) -> Result<()> {
    let mut child = verified_launch(
        config,
        legacy_target,
        command,
        cfg!(windows),
        Config::load_global_runtime_for_dry_run(),
        async |config| {
            config.apply_project(None).await?;
            warn(config);
            Ok(())
        },
        |mut program| {
            program
                .args(args)
                .spawn()
                .with_context(|| format!("running proxy target for {command}"))
        },
    )
    .await?;
    super::workspace::finish_command_status(child.wait().await?)
}

// Only final verification and synchronous spawn run under the second pair of
// guards. Neither credential preparation nor the child wait can hold them.
async fn verified_launch<T>(
    runtime: &Config,
    legacy_target: Option<&Path>,
    command: &str,
    windows: bool,
    load: impl Future<Output = Result<Config>>,
    discover: impl AsyncFnOnce(&mut Config) -> Result<()>,
    launch: impl FnOnce(Command) -> Result<T>,
) -> Result<T> {
    validate_install_command(command, windows)?;
    let state = runtime.shine_dir();
    const MISSING: &str =
        "missing proxy manifest. Restore a matching authorization or explicitly rebind the proxy";
    anyhow::ensure!(state.try_exists()?, "{MISSING}");
    let scope = Scope::new(state, &runtime.global_config_path(), None)?;
    let receipt = manifest_path(state);
    let guards = scope.lock().await?;
    let mut config = load.await?;
    anyhow::ensure!(
        config.shine_dir().as_os_str() == state.as_os_str(),
        "proxy runtime changed; retry the command"
    );
    let manifest = capture_file(&receipt).await?;
    let recorded = ProxyManifest::parse(manifest.as_ref())?;
    let (target, installed) = match (
        legacy_target,
        recorded.association(&config, command, windows)?,
    ) {
        (Some(target), Association::Legacy(installed)) => (target, installed),
        (None, Association::Bound(target)) => (target, Some(target)),
        (Some(_), Association::Bound(_)) => {
            bail!("a bound proxy authorization cannot use the legacy --target entry point")
        }
        (None, Association::Legacy(_)) => bail!("proxy __launch requires a bound authorization"),
    };
    // Keep project conflict diagnostics. Never resolve Env just to report a
    // legacy refusal: even verifying a managed overlay can invoke a Git wrapper.
    let target_exists = target.is_file();
    if !target_exists || manifest.is_none() {
        anyhow::ensure!(
            legacy_target.is_some(),
            "bound proxy target is missing; review the installation"
        );
        scope.verify()?;
        drop(guards);
        discover(&mut config).await?;
        View::read(&config, windows)?.effective(command)?;
        anyhow::ensure!(!target_exists, "{MISSING}");
        bail!(
            "proxy target {} no longer exists; rerun `shine env proxy install {command} --with ...`",
            target.display()
        );
    }
    anyhow::ensure!(
        target.is_absolute()
            && installed.is_some_and(|path| path.as_os_str() == target.as_os_str()),
        "proxy target does not match a unique installed target"
    );
    let check_target = || {
        anyhow::ensure!(
            preferred_exe(target, windows)?.is_none(),
            "Windows would launch a different .exe file. Verify the program on PATH before you reinstall the proxy"
        );
        inspect_target(target, runtime.bin_dir())
    };
    let (resolved, original) =
        check_target()?.context("unsafe or recursive proxy target; review the installed target")?;
    let directory = RuntimeDirectory::capture(
        resolved.parent().context("proxy target has no parent")?,
        Default::default(),
    )?;
    let (shims, snapshots) = checked_launchers(state, command, windows, legacy_target).await?;
    scope.verify()?;
    drop(guards);

    discover(&mut config).await?;
    let prepared = if legacy_target.is_none() {
        values::prepare(config, &recorded, command, windows).await?
    } else {
        if View::read(&config, windows)?.effective(command)? == Effective::Enabled {
            bail!(
                "no joint authorization for this legacy proxy. Rebind with `shine env proxy install {command} --with ...` or disable the proxy for verified pass-through"
            );
        }
        values::Prepared::without_injection(config)
    };

    let _guards = scope.lock().await?;
    // Exact input equality preserves the checked association, including absence
    // of a rule, and rediscovers the nearest project before dispatch.
    anyhow::ensure!(
        capture_file(&receipt).await? == manifest,
        "proxy manifest changed before launch; retry the command"
    );
    const LAUNCHER_CHANGED: &str = "proxy launcher changed before launch; retry the command";
    let mut launchers = Vec::with_capacity(shims.len());
    for (shim, expected) in shims.iter().zip(&snapshots) {
        shim.verify()?;
        let (current, file) = open_snapshot(shim.declared())
            .await?
            .context(LAUNCHER_CHANGED)?;
        anyhow::ensure!(Some(&current) == expected.as_ref(), "{LAUNCHER_CHANGED}");
        launchers.push(same_file::Handle::from_file(file)?);
    }
    for shim in shims {
        shim.verify()?;
    }
    let values = prepared.verified_values()?;
    directory.verify()?;
    // Never reopen a target by name for comparison. It may have become a
    // FIFO while the locks were released, or changed since inspection.
    const CHANGED: &str = "proxy target changed before launch; retry the command";
    let (current, executable) = check_target()?.context(CHANGED)?;
    anyhow::ensure!(current == resolved, "{CHANGED}");
    anyhow::ensure!(!launchers.contains(&executable), "recursive proxy launcher");
    // Upgrades between invocations are fine. A replacement during credential
    // preparation must be inspected by a fresh invocation before it gets values.
    anyhow::ensure!(values.is_empty() || executable == original, "{CHANGED}");
    scope.verify()?;
    let mut program = Command::new(target);
    program.envs(values);
    launch(program)
}

fn validate_command(command: &str) -> Result<()> {
    if command.is_empty()
        || !command
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.'))
        || command == "."
        || command == ".."
    {
        bail!("proxy command must be a bare command name");
    }
    Ok(())
}

fn validate_install_command(command: &str, windows: bool) -> Result<()> {
    validate_command(command)?;
    if !windows {
        return Ok(());
    }
    launcher::check_windows_name(command)?;
    if let Some((name, extension)) = command.rsplit_once('.')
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
    find_target_in_paths(
        command,
        shine_bin,
        std::env::split_paths(&paths),
        cfg!(windows),
    )
}

fn find_target_in_paths(
    command: &str,
    shine_bin: &Path,
    paths: impl IntoIterator<Item = PathBuf>,
    windows: bool,
) -> Result<PathBuf> {
    for dir in paths {
        let path = absolute_path(dir.join(command))?;
        let candidate = preferred_exe(&path, windows)?.unwrap_or(path);
        if inspect_target(&candidate, shine_bin)?.is_some() {
            // rustup dispatches by argv[0]. Never store or launch the resolved name.
            return Ok(candidate);
        }
    }
    bail!(
        "{command} is not installed on PATH outside {}",
        shine_bin.display()
    )
}

// Windows Command tries the appended .exe first, even for absolute paths
// with another extension. Its existence probe also sees dangling links.
fn preferred_exe(path: &Path, windows: bool) -> Result<Option<PathBuf>> {
    if !windows
        || path
            .as_os_str()
            .as_encoded_bytes()
            .last_chunk::<4>()
            .is_some_and(|suffix| suffix.eq_ignore_ascii_case(b".exe"))
    {
        return Ok(None);
    }
    let mut exe = path.to_owned();
    exe.as_mut_os_string().push(".exe");
    match std::fs::symlink_metadata(&exe) {
        Ok(_) => Ok(Some(exe)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error).context("checking Windows proxy target"),
    }
}

fn executable(path: &Path, metadata: &std::fs::Metadata) -> bool {
    if !metadata.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::{ffi::CString, os::unix::ffi::OsStrExt};
        let Ok(path) = CString::new(path.as_os_str().as_bytes()) else {
            return false;
        };
        // SAFETY: the NUL-terminated path remains live for the access check.
        unsafe { libc::access(path.as_ptr(), libc::X_OK) == 0 }
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        true
    }
}

// Resolve links for observation only. Check both the PATH entry and the final
// directory: a link outside bin can point in, and a link in bin can point out.
fn inspect_target(path: &Path, shine_bin: &Path) -> Result<Option<(PathBuf, same_file::Handle)>> {
    use super::workspace::file_groups::platform;
    use std::io::Read;

    let Ok(metadata) = std::fs::metadata(path) else {
        return Ok(None);
    };
    if !executable(path, &metadata) {
        return Ok(None);
    }
    let resolved = path.canonicalize()?;
    if shine_bin.try_exists()? {
        anyhow::ensure!(shine_bin.is_dir(), "invalid Shine bin directory");
        let bin = comparison_handle(shine_bin)?;
        for parent in [path.parent(), resolved.parent()].into_iter().flatten() {
            if comparison_handle(parent)? == bin {
                return Ok(None);
            }
        }
    }
    let file = platform::open_read(&resolved).context("inspecting proxy target")?;
    let metadata = file.metadata()?;
    if !executable(&resolved, &metadata) || platform::is_link(&metadata) {
        return Ok(None);
    }
    let target = same_file::Handle::from_file(file)?;
    if target == comparison_handle(&std::env::current_exe()?)? {
        return Ok(None);
    }
    // A generated header can exclude a routing candidate. It never establishes
    // ownership for overwrite or removal. Both historical templates share it.
    let mut prefix = Vec::new();
    target.as_file().take(160).read_to_end(&mut prefix)?;
    let prefix = prefix.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&prefix);
    let mut lines = prefix
        .split(|&b| b == b'\n')
        .map(|line| line.strip_suffix(b"\r").unwrap_or(line));
    let launcher = match (lines.next(), lines.next(), lines.next()) {
        (Some(b"#!/bin/sh"), Some(b"# shine-env-proxy"), Some(call)) => {
            call.starts_with(b"exec shine ")
        }
        (Some(b"@echo off"), Some(b"REM shine-env-proxy"), Some(call)) => {
            call.starts_with(b"shine ")
                || (call == b"setlocal EnableExtensions DisableDelayedExpansion"
                    && lines.next() == Some(b"setlocal")
                    && lines.next()
                        == Some(b"for %%I in (shine.exe) do set \"_shine_proxy_exe=%%~$PATH:I\""))
        }
        (Some(b"# shine-env-proxy"), Some(call), _) => {
            call.starts_with(b"& shine ") || call.starts_with(b"$shine = Get-Command shine.exe ")
        }
        _ => false,
    };
    if launcher {
        return Ok(None);
    }
    Ok(Some((resolved, target)))
}

// Follow directory and executable aliases as same-file does, but never wait
// for a FIFO writer if an entry changes between metadata and open.
fn comparison_handle(path: &Path) -> std::io::Result<same_file::Handle> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        let file = std::fs::File::options()
            .read(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(path)?;
        same_file::Handle::from_file(file)
    }
    #[cfg(windows)]
    same_file::Handle::from_path(path)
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

#[derive(Clone, PartialEq, Eq)]
struct FileSnapshot {
    bytes: Vec<u8>,
    mode: Option<u32>,
}

async fn capture_file(path: &Path) -> Result<Option<FileSnapshot>> {
    Ok(open_snapshot(path).await?.map(|(snapshot, _)| snapshot))
}

async fn open_snapshot(path: &Path) -> Result<Option<(FileSnapshot, std::fs::File)>> {
    let path = path.to_owned();
    tokio::task::spawn_blocking(move || open_snapshot_sync(&path)).await?
}

fn capture_sync(path: &Path) -> Result<Option<FileSnapshot>> {
    Ok(open_snapshot_sync(path)?.map(|(snapshot, _)| snapshot))
}

fn open_snapshot_sync(path: &Path) -> Result<Option<(FileSnapshot, std::fs::File)>> {
    use super::workspace::file_groups::platform;
    use std::io::Read;
    let display = || escape_controls(&path.display().to_string());
    let metadata = match std::fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error).with_context(|| format!("inspecting {}", display())),
    };
    anyhow::ensure!(
        metadata.is_file() && !platform::is_link(&metadata),
        "refusing to replace non-regular file {}",
        display()
    );
    let mut file = platform::open_read(path).with_context(|| format!("opening {}", display()))?;
    let identity = platform::identity(&file)?;
    #[cfg(unix)]
    let mode = {
        use std::os::unix::fs::PermissionsExt;
        Some(file.metadata()?.permissions().mode() & 0o7777)
    };
    #[cfg(not(unix))]
    let mode = None;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)?;
    anyhow::ensure!(
        platform::path_identity(path)? == identity,
        "proxy file changed while reading {}",
        display()
    );
    Ok(Some((FileSnapshot { bytes, mode }, file)))
}

async fn capture_files<'a>(
    paths: impl IntoIterator<Item = &'a OutputPath>,
) -> Result<Vec<Option<FileSnapshot>>> {
    let mut snapshots = Vec::new();
    for path in paths {
        path.verify()?;
        snapshots.push(capture_file(path.declared()).await?);
    }
    Ok(snapshots)
}

#[cfg(test)]
async fn install_proxy_files(
    config: &Config,
    command: &str,
    with: &[String],
    target: &Path,
    rule_path: &Path,
    windows: bool,
) -> Result<()> {
    transaction::run(
        config,
        command,
        windows,
        Operation::Install {
            with,
            target,
            rule_path,
        },
        None,
        |_| unreachable!("only self removal requests confirmation"),
        |_, _| Ok(()),
    )
    .await
}

fn manifest_path(shine_dir: &Path) -> PathBuf {
    shine_dir.join("proxy-manifest.toml")
}

async fn load_manifest(shine_dir: &Path) -> Result<ProxyManifest> {
    let path = manifest_path(shine_dir);
    ProxyManifest::parse(capture_file(&path).await?.as_ref())
        .with_context(|| format!("parsing {}", escape_controls(&path.display().to_string())))
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn verified_command(
        config: &Config,
        target: &Path,
        command: &str,
        windows: bool,
        during_prepare: impl Future<Output = Result<()>>,
    ) -> Result<Command> {
        verified_launch(
            config,
            Some(target),
            command,
            windows,
            async { Ok(config.clone()) },
            async |_| during_prepare.await,
            Ok,
        )
        .await
    }

    const DISABLED_DEMO: &str = "[[env_proxy]]\ncommand='demo'\nwith=['TOKEN']\nenabled=false\n";

    async fn load_proxy_fixture(config: &Config) -> Result<Config> {
        let mut loaded = config.clone();
        let input = crate::config::ConfigInput::capture(&config.global_config_path()).await?;
        loaded.env_proxy = toml::from_str::<Config>(input.contents.as_ref().unwrap())?.env_proxy;
        loaded.config_inputs.push(input);
        Ok(loaded)
    }

    #[tokio::test]
    async fn f03_proxy_rechecks_unlocked_preparation_and_holds_both_locks_at_spawn() {
        use std::fs;
        let root = crate::test_support::make_temp_dir("shine-proxy-prepare").await;
        for change in [
            "none", "user", "project", "disable", "nearer", "receipt", "launcher",
        ] {
            let dir = root.join(change);
            let state = dir.join("state");
            let work = dir.join("project/work");
            fs::create_dir_all(&work).unwrap();
            let config = Config::new_for_test(&state);
            let target = dir.join("demo.exe");
            write_program(&target, b"real");
            install_windows_demo(&config, &target).await.unwrap();
            let user = config.global_config_path();
            let project = dir.join("project/shine.config.toml");
            fs::write(&user, DISABLED_DEMO).unwrap();
            fs::write(&project, "# original\n").unwrap();
            let locks = [
                state.join("proxy-lifecycle.lock"),
                state.join(".config.toml.shine.lock"),
            ];
            let check_locks = |held: bool| {
                for path in &locks {
                    let lock = fs::File::options()
                        .read(true)
                        .write(true)
                        .open(path)
                        .unwrap();
                    if held {
                        assert!(
                            matches!(lock.try_lock(), Err(fs::TryLockError::WouldBlock)),
                            "{path:?}"
                        );
                    } else {
                        lock.try_lock().expect("lock held during preparation");
                    }
                }
            };
            let result = verified_launch(
                &config,
                Some(&target),
                "demo",
                true,
                async {
                    check_locks(true);
                    load_proxy_fixture(&config).await
                },
                async |loaded| {
                    loaded.apply_project(Some(&work)).await?;
                    check_locks(false);
                    match change {
                        "user" => fs::write(&user, "")?,
                        "disable" => fs::write(&project, "[proxy]\ndisable=['demo']\n")?,
                        "project" => fs::write(
                            &project,
                            "[[env_proxy]]\ncommand='demo'\nwith=[]\nenabled=false\n",
                        )?,
                        "nearer" => fs::write(work.join("shine.config.toml"), "# original\n")?,
                        "receipt" => fs::write(manifest_path(&state), "[entries]\n")?,
                        "launcher" => fs::remove_file(state.join("bin/demo.ps1"))?,
                        "none" => (),
                        _ => unreachable!(),
                    }
                    Ok(())
                },
                |program| {
                    assert_eq!(change, "none", "stale snapshot reached spawn");
                    check_locks(true);
                    assert_eq!(program.as_std().get_program(), target.as_os_str());
                    Ok(())
                },
            )
            .await;
            assert_eq!(result.is_ok(), change == "none", "{change}: {result:?}");
            check_locks(false);
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn f03_proxy_fifo_replacement_rejects_without_blocking_or_launching() {
        use std::{fs, time::Duration};
        const CHILD: &str = "SHINE_TEST_PROXY_FIFO_CHILD";
        if std::env::var_os(CHILD).is_none() {
            // A blocking open also stalls the Tokio executor. Bound the entire
            // worker process, including its synchronous pre-spawn checks.
            let root = crate::test_support::make_temp_dir("shine-proxy-fifo").await;
            let mut worker = Command::new(std::env::current_exe().unwrap())
                .arg("--exact")
                .arg("env::proxy::tests::f03_proxy_fifo_replacement_rejects_without_blocking_or_launching")
                .arg("--nocapture")
                .env(CHILD, "1")
                .current_dir(&root)
                .kill_on_drop(true)
                .spawn()
                .unwrap();
            let result = tokio::time::timeout(Duration::from_secs(5), worker.wait()).await;
            if result.is_err() {
                worker.kill().await.unwrap();
            }
            let exercised = root.join("fixture/demo").exists();
            fs::remove_dir_all(root).unwrap();
            assert!(
                result
                    .expect("proxy blocked opening a FIFO")
                    .unwrap()
                    .success()
            );
            assert!(exercised, "FIFO worker did not run");
            return;
        }

        let root = std::env::current_dir().unwrap().join("fixture");
        fs::create_dir(&root).unwrap();
        let config = Config::new_for_test(&root.join("state"));
        let target = root.join("demo");
        write_program(&target, b"real");
        install_proxy_files(
            &config,
            "demo",
            &["TOKEN".into()],
            &target,
            config.config_path(),
            false,
        )
        .await
        .unwrap();
        fs::write(config.global_config_path(), DISABLED_DEMO).unwrap();
        let result: Result<()> = verified_launch(
            &config,
            Some(&target),
            "demo",
            false,
            load_proxy_fixture(&config),
            async |_| {
                fs::remove_file(&target)?;
                let name = std::ffi::CString::new(target.as_os_str().as_encoded_bytes())?;
                // SAFETY: the live NUL-terminated path belongs to this fixture.
                assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o700) }, 0);
                Ok(())
            },
            |_| panic!("FIFO reached spawn"),
        )
        .await;
        let error = result.unwrap_err();
        assert!(
            error.to_string().contains("proxy target changed"),
            "{error:#}"
        );
        for name in ["proxy-lifecycle.lock", ".config.toml.shine.lock"] {
            let file = fs::File::options()
                .read(true)
                .write(true)
                .open(config.shine_dir().join(name))
                .unwrap();
            file.try_lock().expect("lock retained after FIFO rejection");
        }
    }

    fn write_program(path: &Path, bytes: &[u8]) {
        std::fs::write(path, bytes).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
    }

    #[tokio::test]
    async fn f01_windows_proxy_discovers_only_the_path_that_would_launch() {
        let root = crate::test_support::make_temp_dir("shine-proxy-exe").await;
        let bin = root.join("bin");
        let later = root.join("later");
        std::fs::create_dir(&later).unwrap();
        for name in ["probe", "probe.v2"] {
            let plain = root.join(name);
            let exe = root.join(format!("{name}.exe"));
            let fallback = later.join(format!("{name}.exe"));
            let find = || find_target_in_paths(name, &bin, [root.clone(), later.clone()], true);
            write_program(&plain, b"plain");
            write_program(&fallback, b"later");
            assert_eq!(find().unwrap(), plain);
            write_program(&exe, b"native");
            assert_eq!(find().unwrap(), exe);
            // An inspection error must propagate even with a valid later candidate.
            std::fs::write(&bin, b"occupied").unwrap();
            let paths = [root.clone(), later.clone()].into_iter().inspect(|path| {
                assert_ne!(path, &later, "searched past an inspection error");
            });
            let error = find_target_in_paths(name, &bin, paths, true).unwrap_err();
            assert!(
                error.to_string().contains("invalid Shine bin directory"),
                "{error:#}"
            );
            std::fs::remove_file(&bin).unwrap();
            // A rejected .exe still shadows the plain file in this directory.
            write_program(
                &exe,
                b"#!/bin/sh\n# shine-env-proxy\nexec shine env proxy exec --target /old demo",
            );
            assert_eq!(find().unwrap(), fallback);
            #[cfg(unix)]
            for link in [std::env::current_exe().unwrap(), root.join("missing")] {
                std::fs::remove_file(&exe).unwrap();
                std::os::unix::fs::symlink(link, &exe).unwrap();
                assert_eq!(find().unwrap(), fallback);
            }
        }
        std::fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    async fn f01_windows_proxy_rejects_exe_shadow_before_and_during_reload() {
        let root = crate::test_support::make_temp_dir("shine-proxy-shadow").await;
        let config = Config::new_for_test(&root.join("state"));
        let plain = root.join("demo");
        let exe = root.join("demo.exe");
        write_program(&plain, b"original");
        install_windows_demo(&config, &plain).await.unwrap();
        for during in [true, false] {
            let result = verified_command(&config, &plain, "demo", true, async {
                assert!(during, "shadowed target reached configuration reload");
                write_program(&exe, b"unexpected");
                Ok(())
            })
            .await;
            let error = result.unwrap_err();
            assert!(error.to_string().contains("reinstall"), "{error:#}");
        }
        std::fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    async fn f01_proxy_rechecks_both_directories_and_the_executable_after_reload() {
        use std::fs;
        let root = crate::test_support::make_temp_dir("shine-proxy-swap").await;
        let state = root.join("state");
        let tools = root.join("tools");
        let target = tools.join("demo.exe");
        fs::create_dir(&tools).unwrap();
        write_program(&target, b"original");
        let config = Config::new_for_test(&state);
        install_windows_demo(&config, &target).await.unwrap();
        for dir in [&tools, &state] {
            let result = verified_command(&config, &target, "demo", true, async {
                // Move the same files back under a different directory object.
                let old = dir.with_extension("old");
                fs::rename(dir, &old)?;
                fs::create_dir(dir)?;
                for entry in fs::read_dir(old)? {
                    let entry = entry?;
                    fs::rename(entry.path(), dir.join(entry.file_name()))?;
                }
                Ok(())
            })
            .await;
            let error = result.unwrap_err();
            assert!(error.to_string().contains("directory changed"), "{error:#}");
        }

        let other = root.join("other");
        let shim = prepare_shims("demo", &other.join("real"), &other, false)
            .unwrap()
            .remove(0);
        for (bytes, allowed) in [(b"updated".as_slice(), true), (&shim[..], false)] {
            let result = verified_command(&config, &target, "demo", true, async {
                let update = tools.join("update");
                write_program(&update, bytes);
                fs::rename(&update, &target)?;
                Ok(())
            })
            .await;
            if allowed {
                assert_eq!(result.unwrap().as_std().get_program(), target.as_os_str());
            } else {
                let error = result.unwrap_err();
                assert!(
                    error.to_string().contains("proxy target changed"),
                    "{error:#}"
                );
            }
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn f01_proxy_rechecks_alias_destination_without_changing_dispatch_name() {
        use std::os::unix::fs::symlink;
        let root = crate::test_support::make_temp_dir("shine-proxy-alias").await;
        let config = Config::new_for_test(&root.join("state"));
        let alias = root.join("tools");
        let target = alias.join("demo");
        let original = root.join("original");
        let replacement = root.join("replacement");
        for dir in [&original, &replacement] {
            std::fs::create_dir(dir).unwrap();
            write_program(&dir.join("demo"), b"identical");
        }
        symlink(&original, &alias).unwrap();
        install_proxy_files(&config, "demo", &[], &target, config.config_path(), false)
            .await
            .unwrap();
        for dir in [&original, &replacement] {
            let result = verified_command(&config, &target, "demo", false, async {
                std::fs::remove_file(&alias)?;
                symlink(dir, &alias)?;
                Ok(())
            })
            .await;
            if dir == &original {
                assert_eq!(result.unwrap().as_std().get_program(), target.as_os_str());
            } else {
                let error = result.unwrap_err();
                assert!(
                    error.to_string().contains("proxy target changed"),
                    "{error:#}"
                );
            }
        }
        std::fs::remove_dir_all(root).unwrap();
    }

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
                let result = prepare_shims("demo", target, state, windows);
                let error = match result {
                    Ok(files) => panic!("lossy launcher: {:?}", String::from_utf8_lossy(&files[0])),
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
            let target = dir.join("real/demo");
            let path = dir.join("project/shine.config.toml");
            tokio::fs::create_dir_all(path.parent().unwrap())
                .await
                .unwrap();
            tokio::fs::write(&path, "# retain this comment\n[env]\nPRIVATE = 'keep'\n[[env_proxy]]\ncommand = 'other'\nwith = ['OTHER']\n").await.unwrap();
            install_proxy_files(
                &config,
                "demo",
                &["KEY=ALIAS".into()],
                &target,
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
                    .mappings(),
                ["KEY=ALIAS"]
            );
            assert_eq!(
                load_manifest(config.shine_dir())
                    .await
                    .unwrap()
                    .legacy_target("demo", windows)
                    .unwrap()
                    .unwrap(),
                target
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
            let dir = crate::test_support::make_temp_dir("shine-proxy-rollback").await;
            let config = if existing {
                uninstall_fixture(&dir).await
            } else {
                Config::new_for_test(&dir)
            };
            let paths = proxy_files(&config);
            let before = capture_files(&paths).await.unwrap();
            for after_write in [false, true] {
                for failed in &paths {
                    let error = install_fault(&config, |path, visible| {
                        if path == failed.declared() && visible == after_write {
                            bail!("injected installation failure");
                        }
                        Ok(())
                    })
                    .await
                    .unwrap_err();
                    assert!(
                        format!("{error:#}").contains("injected installation failure"),
                        "{error:#}"
                    );
                    assert_eq!(error.is::<crate::persist::WritePublished>(), after_write);
                    assert!(
                        capture_files(&paths).await.unwrap() == before,
                        "{}",
                        failed.declared().display()
                    );
                }
            }
            tokio::fs::remove_dir_all(dir).await.unwrap();
        }
    }

    async fn install_fault(
        config: &Config,
        hook: impl FnMut(&Path, bool) -> Result<()>,
    ) -> Result<()> {
        transaction::run(
            config,
            "demo",
            true,
            Operation::Install {
                with: &["NEW".into()],
                target: &config.shine_dir().join("new-target"),
                rule_path: config.config_path(),
            },
            None,
            |_| unreachable!(),
            hook,
        )
        .await
    }

    #[tokio::test]
    async fn proxy_rollback_preserves_concurrent_edits_and_reports_incomplete_restore() {
        let dir = crate::test_support::make_temp_dir("shine-proxy-rollback-edit").await;
        let config = Config::new_for_test(&dir);
        let edited = config.bin_dir().join("demo");
        let error = install_fault(&config, |path, visible| {
            if !visible && path.ends_with("demo.ps1") {
                std::fs::write(&edited, b"user edit")?;
                bail!("injected failure");
            }
            Ok(())
        })
        .await
        .unwrap_err();
        assert!(error.to_string().contains("rollback incomplete"));
        assert_eq!(tokio::fs::read(&edited).await.unwrap(), b"user edit");
        assert!(!config.bin_dir().join("demo.cmd").exists());
        tokio::fs::remove_dir_all(dir).await.unwrap();
    }

    #[test]
    fn proxy_command_must_be_a_bare_name() {
        assert!(validate_command("gh").is_ok());
        assert!(validate_command("tool-name").is_ok());
        assert!(validate_command("../gh").is_err());
        assert!(validate_command("a/b").is_err());
    }

    #[test]
    fn proxy_orphan_names_follow_windows_launcher_trailing_dot_rules() {
        for name in ["demo.", "demo.."] {
            assert!(launcher::check_names(name, std::iter::empty()).is_err());
            assert!(validate_install_command(name, true).is_err(), "{name}");
            assert!(validate_install_command(name, false).is_ok(), "{name}");
        }
        assert!(launcher::check_names("tool.v2", std::iter::empty()).is_ok());
        assert!(validate_install_command("tool.v2", true).is_ok());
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
        assert!(validate_install_command("gh.exe", false).is_ok());
        assert!(std::fs::read_dir(&dir).unwrap().next().is_none());
        tokio::fs::remove_dir_all(dir).await.unwrap();
    }

    #[tokio::test]
    async fn proxy_install_rejects_shine_before_writing_state() {
        let dir = crate::test_support::make_temp_dir("shine-proxy-self").await;
        let config = Config::new_for_test(&dir);
        for name in ["shine", "ShInE", "shine.exe", "SHINE.EXE"] {
            let error = install(&config, name, &["TOKEN".into()], None, None)
                .await
                .unwrap_err();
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

    #[tokio::test]
    async fn f04_proxy_windows_project_only_status_uses_the_unique_installation_spelling() {
        let root = crate::test_support::make_temp_dir("shine-project-only-case").await;
        let mut config = Config::new_for_test(&root.join("state"));
        let target = root.join("demo.exe");
        write_program(&target, b"real");
        install_windows_demo(&config, &target).await.unwrap();
        std::fs::write(config.global_config_path(), "schema_version=2\n").unwrap();
        let mut manifest = load_manifest(config.shine_dir()).await.unwrap();
        for legacy in [false, true] {
            let project = if legacy {
                config.project_proxy = None;
                config.project_env_proxy = vec![EnvProxyRule::legacy("DEMO", vec![], false)];
                "[[env_proxy]]\ncommand='DEMO'\nwith=[]\nenabled=false\n"
            } else {
                config.project_proxy = Some(toml::from_str("disable=['DEMO']").unwrap());
                "[proxy]\ndisable=['DEMO']\n"
            };
            let view = View::read(&config, true).unwrap();
            let (listed, _) = view.entries().next().unwrap();
            assert_eq!(listed, "DEMO");
            assert_eq!(
                view.installation_status(&manifest, listed).await.unwrap(),
                Effective::Disabled
            );
            for name in ["demo", "DEMO"] {
                if let Some(edit) = view.project_toggle(name, false).unwrap() {
                    assert_eq!(
                        rules::render(project, name, edit, false, true).unwrap(),
                        project
                    );
                }
                assert_eq!(
                    view.installation_status(&manifest, name).await.unwrap(),
                    Effective::Disabled
                );
            }
            if legacy {
                let enabled = project.replace("enabled=false", "enabled=true");
                let edit = view.project_toggle("demo", false).unwrap().unwrap();
                assert!(rules::render(&enabled, "demo", edit, false, true).is_err());
                assert!(rules::render(project, "demo", RuleEdit::Remove, false, true).is_err());
            }
            verified_command(&config, &target, "demo", true, async { Ok(()) })
                .await
                .unwrap();
            assert!(manifest.association(&config, "DEMO", true).is_err());
            assert!(manifest.legacy_target("DEMO", true).is_err());
            assert_eq!(
                View::read(&config, false)
                    .unwrap()
                    .status(&manifest, "demo")
                    .unwrap(),
                (Effective::Absent, "demo")
            );
            for conflict in ["Demo", "demo.cmd", "DEMO.ps1"] {
                manifest
                    .entries
                    .insert(conflict.into(), Receipt::Legacy(target.clone()));
                assert!(view.status(&manifest, listed).is_err(), "{conflict}");
                manifest.entries.remove(conflict);
            }
        }
        config
            .env_proxy
            .push(EnvProxyRule::legacy("DEMO", vec![], false));
        assert!(
            View::read(&config, true)
                .unwrap()
                .status(&manifest, "DEMO")
                .is_err()
        );
        config.env_proxy.clear();
        manifest.entries.insert(
            "demo".into(),
            Receipt::Bound {
                format: "bound-v1".into(),
                migration: None,
                target,
                binding: String::new(),
            },
        );
        let error = View::read(&config, true)
            .unwrap()
            .status(&manifest, "DEMO")
            .unwrap_err();
        assert!(error.to_string().contains("rebind"), "{error:#}");
        assert_eq!(
            View::read(&config, false)
                .unwrap()
                .status(&manifest, "DEMO")
                .unwrap(),
            (Effective::Disabled, "DEMO")
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    async fn f05_proxy_duplicate_and_windows_case_conflicts_preserve_the_full_group() {
        let root = crate::test_support::make_temp_dir("shine-proxy-duplicate").await;
        let config = uninstall_fixture(&root).await;
        for duplicate in ["demo", "DEMO"] {
            let input =
                format!("{DISABLED_DEMO}[[env_proxy]]\ncommand='{duplicate}'\nwith=['OTHER']\n");
            std::fs::write(config.config_path(), &input).unwrap();
            assert_proxy_group_preserved(&config).await;
            for edit in [
                RuleEdit::Toggle { enabled: true },
                RuleEdit::ProjectToggle {
                    enabled: false,
                    has_user: true,
                },
            ] {
                let error = rules::render(&input, "demo", edit, false, true).unwrap_err();
                assert!(error.to_string().contains("ambiguous"), "{error:#}");
            }
            if duplicate == "DEMO" {
                let remaining =
                    rules::render(&input, "demo", RuleEdit::Remove, false, false).unwrap();
                assert!(
                    remaining.contains("command='DEMO'") && !remaining.contains("command='demo'")
                );
            }
        }
        std::fs::remove_dir_all(root).unwrap();
    }

    async fn assert_proxy_group_preserved(config: &Config) {
        let image = || {
            [
                "config.toml",
                "proxy-manifest.toml",
                "bin/demo",
                "bin/demo.cmd",
                "bin/demo.ps1",
            ]
            .map(|name| {
                let path = config.shine_dir().join(name);
                match std::fs::symlink_metadata(&path) {
                    Ok(meta) => Some((
                        meta.file_type(),
                        meta.permissions(),
                        meta.is_file().then(|| std::fs::read(&path).unwrap()),
                    )),
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
                    Err(e) => panic!("{e}"),
                }
            })
        };
        let before = image();
        for review in [Some((true, false)), Some((false, true)), None] {
            assert!(
                uninstall_reviewed(config, "demo", true, review)
                    .await
                    .is_err(),
                "{review:?}"
            );
            assert_eq!(image(), before);
        }
        assert!(
            install_windows_demo(config, &config.shine_dir().join("replacement"))
                .await
                .is_err()
        );
        assert_eq!(image(), before);
    }

    #[tokio::test]
    async fn f02_proxy_unrecorded_marker_and_exact_copies_remain_unowned() {
        let root = crate::test_support::make_temp_dir("shine-proxy-unrecorded").await;
        let config = uninstall_fixture(&root).await;
        std::fs::remove_file(manifest_path(&root)).unwrap();
        assert_proxy_group_preserved(&config).await;
        std::fs::write(config.bin_dir().join("demo"), "# shine-env-proxy\nlocal").unwrap();
        assert_proxy_group_preserved(&config).await;
        std::fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    async fn f02_proxy_edited_member_blocks_the_whole_group_even_with_marker() {
        let root = crate::test_support::make_temp_dir("shine-proxy-edits").await;
        for name in ["demo", "demo.cmd", "demo.ps1"] {
            let config = uninstall_fixture(&root.join(name)).await;
            let path = config.bin_dir().join(name);
            let mut edited = std::fs::read(&path).unwrap();
            edited.extend_from_slice(b"# changed\n");
            std::fs::write(path, edited).unwrap();
            assert_proxy_group_preserved(&config).await;
        }
        std::fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    async fn f02_proxy_wrong_target_and_windows_receipt_collisions_block_changes() {
        let root = crate::test_support::make_temp_dir("shine-proxy-receipt").await;
        let config = uninstall_fixture(&root).await;
        let mut receipt = load_manifest(&root).await.unwrap();
        for name in ["DEMO", "demo.CMD", "demo.ps1", "demo"] {
            receipt
                .entries
                .insert(name.into(), Receipt::Legacy(root.join("other")));
            std::fs::write(manifest_path(&root), toml::to_string(&receipt).unwrap()).unwrap();
            assert_proxy_group_preserved(&config).await;
            receipt.entries.remove(name);
        }
        std::fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    async fn f02_proxy_shared_files_and_nonregular_members_block_the_set() {
        use std::fs;
        let root = crate::test_support::make_temp_dir("shine-proxy-links").await;
        let config = uninstall_fixture(&root).await;
        let member = config.bin_dir().join("demo.cmd");
        let copy = root.join("other");
        for path in [&member, &manifest_path(&root)] {
            fs::hard_link(path, &copy).unwrap();
            assert_proxy_group_preserved(&config).await;
            assert!(same_file::is_same_file(path, &copy).unwrap());
            fs::remove_file(&copy).unwrap();
        }
        fs::remove_file(&member).unwrap();
        fs::create_dir(&member).unwrap();
        assert_proxy_group_preserved(&config).await;
        #[cfg(unix)]
        {
            fs::remove_dir(&member).unwrap();
            let name = std::ffi::CString::new(member.as_os_str().as_encoded_bytes()).unwrap();
            // SAFETY: name is a live NUL-terminated path inside this fixture.
            assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
            assert_proxy_group_preserved(&config).await;
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    async fn f02_proxy_legacy_windows_suffix_is_removable_without_the_target() {
        let root = crate::test_support::make_temp_dir("shine-proxy-suffix").await;
        let config = Config::new_for_test(&root);
        let command = "demo.exe";
        let target = root.join("gone.exe");
        let files = launcher::paths(command, &root, true).unwrap();
        std::fs::create_dir(config.bin_dir()).unwrap();
        for (path, bytes) in files
            .iter()
            .zip(prepare_shims(command, &target, &root, true).unwrap())
        {
            write_program(path.declared(), &bytes);
        }
        let manifest = ProxyManifest {
            entries: BTreeMap::from([(command.to_owned(), Receipt::Legacy(target))]),
        };
        std::fs::write(manifest_path(&root), toml::to_string(&manifest).unwrap()).unwrap();
        uninstall_for_platform(&config, command, true)
            .await
            .unwrap();
        assert!(files.iter().all(|file| !file.declared().exists()));
        assert!(load_manifest(&root).await.unwrap().entries.is_empty());
        std::fs::remove_dir_all(root).unwrap();
    }

    fn legacy_demo(target: &Path) -> [String; 3] {
        // Historical bytes from before 97186645. In particular CMD did not double %.
        let raw = target.to_str().unwrap();
        let sh = shell_quote::single_quote(raw);
        let ps = raw.replace('\'', "''");
        [
            format!(
                "#!/bin/sh\n# shine-env-proxy\nexec shine env proxy exec --target {sh} 'demo' \"$@\"\n"
            ),
            format!(
                "@echo off\r\nREM shine-env-proxy\r\nshine env proxy exec --target \"{raw}\" demo %*\r\n"
            ),
            format!(
                "# shine-env-proxy\n& shine env proxy exec --target '{ps}' demo @args\nexit $LASTEXITCODE\n"
            ),
        ]
    }

    fn link_directory(target: &Path, link: &Path) {
        #[cfg(unix)]
        std::os::unix::fs::symlink(target, link).unwrap();
        #[cfg(windows)]
        {
            let out = std::process::Command::new("cmd.exe")
                .args(["/d", "/c", "mklink", "/J"])
                .arg(link)
                .arg(target)
                .output()
                .unwrap();
            assert!(out.status.success(), "{out:?}");
        }
    }

    #[tokio::test]
    async fn f02_proxy_bin_respects_the_volumes_case_behavior() {
        use std::fs;
        let root = crate::test_support::make_temp_dir("shine-proxy-bin-case").await;
        let config = Config::new_for_test(&root);
        let other = root.join("Bin");
        fs::create_dir(&other).unwrap();
        let distinct = !config.bin_dir().try_exists().unwrap();
        if distinct {
            fs::create_dir(config.bin_dir()).unwrap();
            fs::write(other.join("demo"), b"unrelated").unwrap();
        }
        let target = root.join("tool");
        write_program(&target, b"real");
        for review in [None, Some((false, true))] {
            install_windows_demo(&config, &target).await.unwrap();
            install_windows_demo(&config, &target).await.unwrap();
            verified_command(&config, &target, "demo", true, async { Ok(()) })
                .await
                .unwrap();
            uninstall_reviewed(&config, "demo", true, Some((true, false)))
                .await
                .unwrap();
            assert_eq!(fs::read_dir(config.bin_dir()).unwrap().count(), 3);
            uninstall_reviewed(&config, "demo", true, review)
                .await
                .unwrap();
            assert_eq!(fs::read_dir(config.bin_dir()).unwrap().count(), 0);
            if distinct {
                assert_eq!(fs::read(other.join("demo")).unwrap(), b"unrelated");
            }
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    async fn f02_proxy_redirect_to_another_identical_legacy_set_preserves_both_runtimes() {
        use std::fs;
        let root = crate::test_support::make_temp_dir("shine-proxy-redirect").await;
        let target = root.join("real");
        let [a, b] = ["a", "b"].map(|name| Config::new_for_test(&root.join(name)));
        for config in [&a, &b] {
            install_windows_demo(config, &target).await.unwrap();
            for (name, bytes) in ["demo", "demo.cmd", "demo.ps1"]
                .into_iter()
                .zip(legacy_demo(&target))
            {
                fs::write(config.bin_dir().join(name), bytes).unwrap();
            }
            uninstall_reviewed(config, "demo", true, Some((true, false)))
                .await
                .unwrap();
        }
        let before = proxy_state_bytes(&b).await;
        let planned = launcher::paths("demo", a.shine_dir(), true).unwrap();
        let saved = root.join("original-bin");
        fs::rename(a.bin_dir(), &saved).unwrap();
        link_directory(b.bin_dir(), a.bin_dir());
        assert!(capture_files(&planned).await.is_err());
        assert_proxy_group_preserved(&a).await;
        let original = proxy_state_bytes(&a).await;
        assert!(
            install_proxy_files(&a, "new", &[], &target, a.config_path(), true)
                .await
                .is_err()
        );
        assert_eq!(proxy_state_bytes(&a).await, original);
        assert_eq!(fs::read_dir(b.bin_dir()).unwrap().count(), 3);
        assert_eq!(proxy_state_bytes(&b).await, before);
        for name in ["demo", "demo.cmd", "demo.ps1"] {
            assert_eq!(
                fs::read(saved.join(name)).unwrap(),
                fs::read(b.bin_dir().join(name)).unwrap()
            );
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    async fn f02_proxy_redirect_allows_runtime_alias_but_rejects_moved_bound_launchers() {
        use std::fs;
        let root = crate::test_support::make_temp_dir("shine-proxy-alias").await;
        let real = root.join("real");
        fs::create_dir(&real).unwrap();
        let alias = root.join("alias");
        link_directory(&real, &alias);
        let config = Config::new_for_test(&alias);
        let target = root.join("tool");
        write_program(&target, b"real");
        let verify = || verified_command(&config, &target, "demo", true, async { Ok(()) });
        install_windows_demo(&config, &target).await.unwrap();
        install_windows_demo(&config, &target).await.unwrap();
        verify().await.unwrap();
        let moved = root.join("moved");
        fs::rename(config.bin_dir(), &moved).unwrap();
        link_directory(&moved, config.bin_dir());
        assert!(verify().await.is_err());
        assert_proxy_group_preserved(&config).await;
        fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    async fn f02_proxy_legacy_set_requires_one_format_and_explicit_rebuild_or_removal() {
        use std::fs;
        let root = crate::test_support::make_temp_dir("shine-proxy-legacy").await;
        let target = root.join("real %NAME%'s tool");
        write_program(&target, b"real");
        let legacy = legacy_demo(&target);
        for (i, review) in [None, Some((false, true))].into_iter().enumerate() {
            let config = Config::new_for_test(&root.join(i.to_string()));
            install_windows_demo(&config, &target).await.unwrap();
            let paths = ["demo", "demo.cmd", "demo.ps1"].map(|name| config.bin_dir().join(name));
            let bound = paths.each_ref().map(|path| fs::read(path).unwrap());
            for (index, (path, bytes)) in paths.iter().zip(&legacy).enumerate() {
                fs::write(path, bytes).unwrap();
                if index == 0 {
                    assert_proxy_group_preserved(&config).await;
                }
            }
            uninstall_reviewed(&config, "demo", true, Some((true, false)))
                .await
                .unwrap();
            let error = verified_command(&config, &target, "demo", true, async { Ok(()) })
                .await
                .unwrap_err();
            assert!(error.to_string().contains("unbound"), "{error:#}");
            assert_eq!(
                paths.each_ref().map(|p| fs::read_to_string(p).unwrap()),
                legacy
            );
            if i == 0 {
                fs::remove_file(&paths[1]).unwrap();
                install_windows_demo(&config, &target).await.unwrap();
                assert_eq!(paths.each_ref().map(|p| fs::read(p).unwrap()), bound);
            }
            fs::remove_file(&paths[2]).unwrap();
            uninstall_reviewed(&config, "demo", true, review)
                .await
                .unwrap();
            assert!(paths.iter().all(|p| !p.exists()));
            assert!(
                load_manifest(config.shine_dir())
                    .await
                    .unwrap()
                    .entries
                    .is_empty()
            );
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn f02_proxy_permission_edit_blocks_management_and_pass_through() {
        use std::os::unix::fs::PermissionsExt;
        let root = crate::test_support::make_temp_dir("shine-proxy-mode").await;
        let config = uninstall_fixture(&root).await;
        let target = root.join("real");
        write_program(&target, b"real");
        std::fs::set_permissions(
            config.bin_dir().join("demo"),
            std::fs::Permissions::from_mode(0o700),
        )
        .unwrap();
        assert!(
            verified_command(&config, &target, "demo", true, async { Ok(()) })
                .await
                .is_err()
        );
        assert_proxy_group_preserved(&config).await;
        std::fs::remove_dir_all(root).unwrap();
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
            assert_proxy_group_preserved(&config).await;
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
        use shine_core::runtime::{FileSystemHost, RealHost};
        let guard = RealHost
            .acquire_operation_lock(&dir.join("proxy-lifecycle.lock"))
            .await
            .unwrap();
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
        assert_eq!(
            manifest.legacy_target("other", true).unwrap().unwrap(),
            target
        );
        assert!(config.bin_dir().join("other.cmd").exists());
        tokio::fs::remove_dir_all(dir).await.unwrap();
    }

    #[tokio::test]
    #[allow(clippy::await_holding_lock)]
    async fn f02_proxy_relative_runtime_keeps_first_global_schema() {
        let dir = crate::test_support::make_temp_dir("shine-proxy-relative").await;
        {
            let _guard = crate::test_support::env_lock();
            std::env::set_current_dir(&dir).unwrap();
            let config = Config::new_for_test(Path::new("state"));
            install_windows_demo(&config, &dir.join("real"))
                .await
                .unwrap();
            let text = std::fs::read_to_string(config.config_path()).unwrap();
            let table: toml::Table = toml::from_str(&text).unwrap();
            assert_eq!(
                table
                    .get("schema_version")
                    .and_then(toml::Value::as_integer),
                Some(i64::from(crate::config::CURRENT_RUNTIME_SCHEMA_VERSION))
            );
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn f02_proxy_unlocked_confirmation_rechecks_every_input() {
        use std::fs;
        let root = crate::test_support::make_temp_dir("shine-proxy-confirm").await;
        for name in ["config.toml", "proxy-manifest.toml", "bin/demo.cmd"] {
            let dir = root.join(name);
            let config = uninstall_fixture(&dir).await;
            let paths = proxy_files(&config);
            let mut expected = capture_files(&paths).await.unwrap();
            let changed = dir.join(name);
            let index = paths.iter().position(|p| p.declared() == changed).unwrap();
            let edit = &mut expected[index].as_mut().unwrap().bytes;
            edit.extend_from_slice(b"\n# concurrent change\n");
            let result = uninstall_with(
                &config,
                "demo",
                true,
                Some((false, false)),
                |_| {
                    let open = |name| {
                        fs::File::options()
                            .read(true)
                            .write(true)
                            .open(dir.join(name))
                            .unwrap()
                    };
                    let lifecycle = open("proxy-lifecycle.lock");
                    lifecycle
                        .try_lock()
                        .expect("lifecycle held during confirmation");
                    let rules = open(".config.toml.shine.lock");
                    rules
                        .try_lock()
                        .expect("configuration held during confirmation");
                    fs::write(&changed, &*edit)?;
                    Ok(())
                },
                |_, _| panic!("changed approval reached mutation"),
            )
            .await;
            assert!(result.is_err());
            assert!(capture_files(&paths).await.unwrap() == expected, "{name}");
        }
        fs::remove_dir_all(root).unwrap();
    }

    fn proxy_files(config: &Config) -> Vec<OutputPath> {
        let state = config.shine_dir();
        [
            "config.toml",
            "bin/demo",
            "bin/demo.cmd",
            "bin/demo.ps1",
            "proxy-manifest.toml",
        ]
        .map(|name| OutputPath::new(state, &state.join(name)).unwrap())
        .into()
    }

    #[tokio::test]
    async fn f02_proxy_uninstall_rolls_back_each_reported_failure() {
        let root = crate::test_support::make_temp_dir("shine-proxy-remove-fail").await;
        let config = uninstall_fixture(&root).await;
        let paths = proxy_files(&config);
        let before = capture_files(&paths).await.unwrap();
        for (index, failed) in paths.iter().enumerate() {
            for after in [false, true] {
                let review = after.then_some((false, true));
                let error = uninstall_with(
                    &config,
                    "demo",
                    true,
                    review,
                    |_| Ok(()),
                    |path, visible| {
                        if path == failed.declared() && visible == after {
                            bail!("injected removal failure");
                        }
                        Ok(())
                    },
                )
                .await
                .unwrap_err();
                assert!(
                    format!("{error:#}").contains("injected removal failure"),
                    "{error:#}"
                );
                assert_eq!(error.is::<crate::persist::WritePublished>(), after);
                assert!(
                    capture_files(&paths).await.unwrap() == before,
                    "{index} after={after}"
                );
            }
        }
        std::fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    async fn f02_proxy_uninstall_rollback_preserves_recreated_and_edited_members() {
        use std::fs;
        let root = crate::test_support::make_temp_dir("shine-proxy-recreate").await;
        let config = uninstall_fixture(&root).await;
        let paths = proxy_files(&config);
        let mut expected = capture_files(&paths).await.unwrap();
        let error = uninstall_with(
            &config,
            "demo",
            true,
            None,
            |_| unreachable!(),
            |path, visible| {
                if visible && path.ends_with("proxy-manifest.toml") {
                    let recreated = config.bin_dir().join("demo");
                    fs::write(&recreated, b"new owner")?;
                    expected[1] = capture_sync(&recreated)?;
                    fs::write(path, b"# new receipt\n[entries]\n")?;
                    expected[4] = capture_sync(path)?;
                    bail!("injected late failure");
                }
                Ok(())
            },
        )
        .await
        .unwrap_err();
        let report = error.to_string();
        assert!(
            report.contains("rollback incomplete")
                && report.contains("demo")
                && report.contains("proxy-manifest.toml"),
            "{report}"
        );
        assert!(capture_files(&paths).await.unwrap() == expected);
        fs::remove_dir_all(root).unwrap();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn f02_proxy_install_rollback_preserves_concurrent_mode_only_edit() {
        use std::{fs, os::unix::fs::PermissionsExt};
        let root = crate::test_support::make_temp_dir("shine-proxy-mode-edit").await;
        let config = Config::new_for_test(&root);
        let edited = config.bin_dir().join("demo");
        let error = install_fault(&config, |path, visible| {
            if visible && path.ends_with("demo.cmd") {
                fs::set_permissions(&edited, fs::Permissions::from_mode(0o600))?;
                bail!("injected failure");
            }
            Ok(())
        })
        .await
        .unwrap_err();
        assert!(
            error.to_string().contains("rollback incomplete"),
            "{error:#}"
        );
        assert_eq!(capture_sync(&edited).unwrap().unwrap().mode, Some(0o600));
        assert!(!config.bin_dir().join("demo.cmd").exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    async fn f02_proxy_rejects_replaced_locks_before_mutation() {
        use std::fs;
        let root = crate::test_support::make_temp_dir("shine-proxy-stale-lock").await;
        for name in ["proxy-lifecycle.lock", ".config.toml.shine.lock"] {
            let config = uninstall_fixture(&root.join(name)).await;
            let paths = proxy_files(&config);
            let before = capture_files(&paths).await.unwrap();
            let lock = config.shine_dir().join(name);
            let error = uninstall_with(
                &config,
                "demo",
                true,
                Some((false, true)),
                |_| Ok(()),
                |_, visible| {
                    assert!(!visible);
                    let held = fs::File::options().read(true).write(true).open(&lock)?;
                    assert!(matches!(held.try_lock(), Err(fs::TryLockError::WouldBlock)));
                    drop(held);
                    fs::rename(&lock, lock.with_extension("old"))?;
                    fs::write(&lock, b"")?;
                    Ok(())
                },
            )
            .await
            .unwrap_err();
            assert!(error.to_string().contains("lock changed"), "{error:#}");
            assert!(capture_files(&paths).await.unwrap() == before);
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    async fn f02_proxy_self_removal_keeps_one_runtime_across_commands() {
        use std::fs;
        let root = crate::test_support::make_temp_dir("shine-proxy-multi").await;
        for replace in [false, true] {
            let dir = root.join(replace.to_string());
            let physical = dir.join("real");
            fs::create_dir_all(&physical).unwrap();
            let alias = dir.join("selected");
            link_directory(&physical, &alias);
            let config = Config::new_for_test(&alias);
            for command in ["first", "demo"] {
                install_proxy_files(
                    &config,
                    command,
                    &["TOKEN".into()],
                    &dir.join("real-tool"),
                    config.config_path(),
                    cfg!(windows),
                )
                .await
                .unwrap();
            }
            let installation = RuntimeDirectory::capture(&alias, Default::default()).unwrap();
            installation.verify().unwrap();
            review_self_removal(&config, &installation, "first", false, true)
                .await
                .unwrap();
            let paths = proxy_files(&config);
            let expected = capture_files(&paths).await.unwrap();
            assert!(!config.bin_dir().join("first").exists());
            if replace {
                let old = dir.join("old");
                fs::rename(&physical, &old).unwrap();
                fs::create_dir_all(physical.join("bin")).unwrap();
                for (path, snapshot) in paths.iter().zip(&expected) {
                    if snapshot.is_some() {
                        let relative = path.declared().strip_prefix(&alias).unwrap();
                        fs::copy(old.join(relative), path.declared()).unwrap();
                    }
                }
                assert!(capture_files(&paths).await.unwrap() == expected);
            } else {
                #[cfg(unix)]
                fs::remove_file(&alias).unwrap();
                #[cfg(windows)]
                fs::remove_dir(&alias).unwrap();
                link_directory(&physical, &alias);
            }
            let result = review_self_removal(&config, &installation, "demo", false, true).await;
            if replace {
                let error = result.unwrap_err();
                assert!(error.to_string().contains("directory changed"), "{error:#}");
                assert!(capture_files(&paths).await.unwrap() == expected);
                assert!(!physical.join("proxy-lifecycle.lock").exists());
            } else {
                result.unwrap();
                assert!(!config.bin_dir().join("demo").exists());
                assert!(load_manifest(&alias).await.unwrap().entries.is_empty());
            }
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    async fn f02_proxy_confirmation_cannot_move_to_an_identical_runtime() {
        use std::fs;
        let root = crate::test_support::make_temp_dir("shine-proxy-review-dir").await;
        let dir = root.join("state");
        let config = uninstall_fixture(&dir).await;
        let paths = proxy_files(&config);
        let before = capture_files(&paths).await.unwrap();
        let old = root.join("old");
        let error = uninstall_with(
            &config,
            "demo",
            true,
            Some((false, false)),
            |_| {
                fs::rename(&dir, &old)?;
                fs::create_dir_all(config.bin_dir())?;
                for path in &paths {
                    fs::copy(
                        old.join(path.declared().strip_prefix(&dir)?),
                        path.declared(),
                    )?;
                }
                Ok(())
            },
            |_, _| panic!("runtime replacement reached mutation"),
        )
        .await
        .unwrap_err();
        assert!(error.to_string().contains("directory changed"), "{error:#}");
        assert!(capture_files(&paths).await.unwrap() == before);
        fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    async fn proxy_uninstall_rechecks_launchers_before_each_removal() {
        for missing in [false, true] {
            let dir = crate::test_support::make_temp_dir("shine-proxy-uninstall-recheck").await;
            let config = uninstall_fixture(&dir).await;
            let path = config.bin_dir().join("demo.cmd");
            if missing {
                std::fs::remove_file(&path).unwrap();
            }
            let paths = proxy_files(&config);
            let mut before = capture_files(&paths).await.unwrap();
            let result = uninstall_with(
                &config,
                "demo",
                true,
                None,
                |_| unreachable!(),
                |name, visible| {
                    if visible && name.ends_with("demo") {
                        std::fs::write(&path, b"replacement after preflight")?;
                        before[2] = capture_sync(&path)?;
                    }
                    Ok(())
                },
            )
            .await;
            assert!(result.is_err());
            assert_eq!(
                std::fs::read(&path).unwrap(),
                b"replacement after preflight"
            );
            assert!(capture_files(&paths).await.unwrap() == before);
            std::fs::remove_dir_all(dir).unwrap();
        }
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
        tokio::fs::write(real.join("rustup"), b"real executable")
            .await
            .unwrap();
        tokio::fs::set_permissions(real.join("rustup"), std::fs::Permissions::from_mode(0o755))
            .await
            .unwrap();
        tokio::fs::symlink(real.join("rustup"), real.join("cargo"))
            .await
            .unwrap();
        // Executable links crossing the bin boundary in either direction.
        tokio::fs::symlink(real.join("rustup"), bin.join("cargo"))
            .await
            .unwrap();
        tokio::fs::copy(real.join("rustup"), bin.join("tool"))
            .await
            .unwrap();
        tokio::fs::symlink(bin.join("tool"), real.join("tool"))
            .await
            .unwrap();
        assert!(find_target_in_paths("tool", &bin, [real.clone()], false).is_err());
        let alias = dir.join("bin-alias");
        tokio::fs::symlink(&bin, &alias).await.unwrap();
        assert!(find_target_in_paths("cargo", &bin, [alias.clone()], false).is_err());
        assert_eq!(
            find_target_in_paths("cargo", &bin, [alias, real.clone()], false).unwrap(),
            real.join("cargo")
        );
        tokio::fs::remove_dir_all(dir).await.unwrap();
    }

    #[tokio::test]
    async fn f01_proxy_target_checks_every_launcher_header_without_claiming_marker_text() {
        let dir = crate::test_support::make_temp_dir("shine-proxy-headers").await;
        let bin = dir.join("bin");
        let candidate = dir.join("candidate");
        let check = |bytes: &[u8]| {
            write_program(&candidate, bytes);
            inspect_target(&candidate, &bin).unwrap().is_some()
        };
        for shim in prepare_shims("demo", &dir.join("real"), &dir, true).unwrap() {
            assert!(!check(&shim));
        }
        for shim in launcher::grant_shims(&dir, "demo", true).unwrap() {
            assert!(!check(&shim));
        }
        assert!(check(b"@echo off\r\nREM shine-env-proxy\r\nsetlocal DisableDelayedExpansion\r\necho ordinary"));
        assert!(!check(
            b"#!/bin/sh\n# shine-env-proxy\nexec shine env proxy exec --target /old demo \"$@\"\n"
        ));
        assert!(!check(b"\xef\xbb\xbf# shine-env-proxy\r\n& shine env proxy exec --target 'C:\\old' demo @args\r\n"));
        assert!(check(b"#!/bin/sh\n# shine-env-proxy\necho ordinary\n"));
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
        assert!(find_target_in_paths("tool", &bin, [shadow.clone()], false).is_err());
        assert_eq!(
            find_target_in_paths("tool", &bin, [shadow.clone(), real.clone()], false).unwrap(),
            real.join("tool")
        );
        tokio::fs::symlink(shadow.join("tool"), shadow.join("linked"))
            .await
            .unwrap();
        assert!(find_target_in_paths("linked", &bin, [shadow], false).is_err());
        tokio::fs::remove_dir_all(dir).await.unwrap();
    }

    #[cfg(unix)]
    #[allow(clippy::await_holding_lock)]
    #[tokio::test]
    async fn proxy_without_active_rule_needs_verified_installation() {
        let _guard = crate::test_support::env_lock();
        let dir = crate::test_support::make_temp_dir("shine-proxy-no-rule").await;
        std::env::set_current_dir(&dir).unwrap();
        // SAFETY: env_lock restores the environment and working directory.
        unsafe { std::env::set_var("SHINE_CONFIG_DIR", &dir) };
        let config = Config::new_for_test(&dir);
        let output = dir.join("executed");
        exec(
            &config,
            Some(Path::new("/bin/sh")),
            "project-command",
            &[
                "-c".into(),
                "printf reached > \"$1\"".into(),
                "sh".into(),
                output.clone().into_os_string(),
            ],
            |_| {},
        )
        .await
        .unwrap_err();
        assert!(!output.exists());
        assert!(
            exec(
                &config,
                Some(&dir.join("missing")),
                "project-command",
                &[],
                |_| {}
            )
            .await
            .is_err()
        );
        drop(_guard);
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
        let config = Config::load_global_runtime_for_dry_run().await.unwrap();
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
        let removed = rules::render(
            &std::fs::read_to_string(&path).unwrap(),
            "demo",
            RuleEdit::Remove,
            false,
            cfg!(windows),
        )
        .unwrap();
        std::fs::write(&path, removed).unwrap();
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
            rules
                .iter()
                .find(|rule| rule.command == "gh")
                .unwrap()
                .mappings(),
            ["GH_TOKEN"]
        );
        assert!(rules.iter().any(|rule| rule.command == "docker"));
        tokio::fs::remove_dir_all(dir).await.unwrap();
    }

    #[tokio::test]
    async fn proxy_launchers_pin_absolute_config_with_platform_quoting() {
        let dir = crate::test_support::make_temp_dir("shine-proxy-config").await;
        let state = dir.join("state with 'quotes' and %NAME%");
        let target = dir.join("real tool's %PATH%");
        let config = Config::new_for_test(&state);
        install_windows_demo(&config, &target).await.unwrap();
        // Freeze v2.14.2 bytes independently of the ownership renderer.
        let root = state.to_str().unwrap();
        let program = target.to_str().unwrap();
        let sh = tokio::fs::read_to_string(config.bin_dir().join("demo"))
            .await
            .unwrap();
        assert_eq!(
            sh,
            format!(
                "#!/bin/sh\n# shine-env-proxy\nexec shine --config-dir '{}' env proxy exec --target '{}' 'demo' \"$@\"\n",
                root.replace('\'', "'\\''"),
                program.replace('\'', "'\\''")
            )
        );
        let cmd = tokio::fs::read_to_string(config.bin_dir().join("demo.cmd"))
            .await
            .unwrap();
        assert_eq!(
            cmd,
            format!(
                "@echo off\r\nREM shine-env-proxy\r\nshine --config-dir \"{}\" env proxy exec --target \"{}\" demo %*\r\n",
                root.replace('%', "%%"),
                program.replace('%', "%%")
            )
        );
        let ps = tokio::fs::read_to_string(config.bin_dir().join("demo.ps1"))
            .await
            .unwrap();
        assert_eq!(
            ps,
            format!(
                "# shine-env-proxy\n& shine --config-dir '{}' env proxy exec --target '{}' demo @args\nexit $LASTEXITCODE\n",
                root.replace('\'', "''"),
                program.replace('\'', "''")
            )
        );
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
