//! Local binary publication, persisted destination and existing elevation policy.

use super::receipt::InstallLock;
use crate::config::Config;
use crate::persist::OutputPath;
#[cfg(unix)]
use crate::privilege;
use crate::{colors, output::escape_controls, platform};
use anyhow::{Context, Result};
use std::path::{Path, PathBuf};

/// After a successful self-upgrade, try to sync the new binary to the self-install destination.
/// If the copy fails due to permissions, print a targeted hint instead of failing.
pub(super) async fn sync_self_install_dest(
    config: &Config,
    src: &std::path::Path,
    installation: &InstallLock,
) {
    let Some(dest) = &config.self_install_dest else {
        return;
    };
    let sync = async {
        let target = checked_destination(config.shine_dir(), dest)?;
        let outcome = sync_self_install_dest_from(src, &target, installation).await?;
        target.verify()?;
        if matches!(outcome, SelfInstallSync::Synced) {
            super::receipt::record(config, src, dest, installation).await?;
        }
        Ok(outcome)
    };
    match sync.await {
        Ok(SelfInstallSync::Synced) => println!(
            "{}",
            colors::green(&format!(
                "Synced system copy at {}",
                escape_controls(&dest.display().to_string())
            ))
        ),
        Ok(SelfInstallSync::AlreadyCurrent) => {}
        Err(e) => eprintln!(
            "{}",
            colors::yellow_stderr(&self_install_sync_warning(dest, &e))
        ),
    }
}

fn self_install_sync_warning(dest: &std::path::Path, error: &anyhow::Error) -> String {
    let mut warning = escape_controls(&format!(
        "Warning: failed to sync system copy at {}: {error:#}",
        dest.display()
    ));
    // Unix already attempted elevation; Windows retains its manual recovery hint.
    if cfg!(windows) && has_io_error_kind(error, std::io::ErrorKind::PermissionDenied) {
        warning.push_str(" Rerun from an elevated terminal to sync the installed copy if needed.");
    }
    warning
}

enum SelfInstallSync {
    Synced,
    AlreadyCurrent,
}

async fn sync_self_install_dest_from(
    src: &std::path::Path,
    target: &OutputPath,
    installation: &InstallLock,
) -> Result<SelfInstallSync> {
    let dest = target.declared();
    if dest.exists() {
        let canonical_src = src.canonicalize().unwrap_or_else(|_| src.to_path_buf());
        let canonical_dest = dest.canonicalize().unwrap_or_else(|_| dest.to_path_buf());
        if canonical_src == canonical_dest {
            return Ok(SelfInstallSync::AlreadyCurrent);
        }
    }

    install_binary_with_elevation(src, target, installation)
        .await
        .map(|()| SelfInstallSync::Synced)
}

fn has_io_error_kind(err: &anyhow::Error, kind: std::io::ErrorKind) -> bool {
    err.chain().any(|cause| {
        cause
            .downcast_ref::<std::io::Error>()
            .is_some_and(|io_err| io_err.kind() == kind)
    })
}

fn checked_destination(state: &Path, dest: &Path) -> Result<OutputPath> {
    crate::persist::external_output(state, dest).with_context(|| {
        format!(
            "failed to create destination dir: {}",
            escape_controls(&dest.parent().unwrap_or(dest).display().to_string())
        )
    })
}

pub(super) fn destination(config: &Config, dest: Option<PathBuf>) -> Result<OutputPath> {
    let dest = match dest {
        Some(path) => path,
        None => platform::default_self_install_dest()?,
    };
    checked_destination(config.shine_dir(), &dest).with_context(|| self_install_failure_hint(&dest))
}

pub async fn handle_self_install(
    mut config: Config,
    dest: Option<std::path::PathBuf>,
) -> Result<()> {
    use anyhow::{Context as _, bail};

    let src = std::env::current_exe().context("failed to resolve current executable path")?;
    let target = destination(&config, dest)?;
    let dest = target.declared().to_owned();
    let settings = config.user_write_target()?;

    if dest.exists() {
        let canonical_src = src.canonicalize().unwrap_or_else(|_| src.clone());
        let canonical_dest = dest.canonicalize().unwrap_or_else(|_| dest.clone());
        if canonical_src == canonical_dest {
            let example = if cfg!(windows) {
                r"C:\path\to\new\shine.exe self install"
            } else {
                "sudo /path/to/new/shine self install"
            };
            bail!(
                "source and destination are the same binary: {}. Run the newer binary by full path, e.g. `{example}`, to overwrite this copy.",
                escape_controls(&dest.display().to_string())
            );
        }
    }

    let installation = super::receipt::lock(&config).await?;
    super::receipt::load(&config)?;
    crate::git_pull::recovery::check_pending(config.shine_dir())?;
    settings.verify()?;
    target.verify()?;
    install_binary_with_elevation(&src, &target, &installation)
        .await
        .with_context(|| self_install_failure_hint(&dest))?;

    #[cfg(test)]
    let _ = tests::AFTER_COPY.try_with(|swap| swap());
    target.verify()?;
    super::receipt::record(&config, &src, &dest, &installation).await?;
    settings.verify()?;
    target.verify()?;

    // Remember where we installed so `shine self upgrade` can sync this copy automatically.
    config.self_install_dest = Some(dest.clone());
    config
        .save_locked(&settings.lock_tracked(&installation.held).await?)
        .await
        .context("failed to save self_install_dest to config")?;

    println!(
        "{}",
        colors::green(&format!(
            "installed to {}",
            escape_controls(&dest.display().to_string())
        ))
    );
    print_self_install_activation_hint(&dest);

    Ok(())
}

fn self_install_failure_hint(dest: &std::path::Path) -> String {
    format!(
        "failed to copy to {}",
        escape_controls(&dest.display().to_string())
    )
}

fn print_self_install_activation_hint(dest: &std::path::Path) {
    let Some(dir) = dest.parent() else {
        return;
    };
    if platform::current_path_contains_dir(dir) {
        println!(
            "{}",
            colors::dim("The install directory is already on PATH.")
        );
    } else {
        println!(
            "{}",
            colors::yellow(&format!(
                "Install directory is not on PATH: {}",
                escape_controls(&dir.display().to_string())
            ))
        );
        println!("{}", colors::dim(&platform::path_install_hint(dir)));
    }
}

fn install_binary_atomically(
    src: &Path,
    target: &OutputPath,
    installation: &InstallLock,
) -> Result<()> {
    installation.verify()?;
    target.verify()?;
    let dest = &target.resolved;
    let parent = dest.parent().context("destination has no parent")?;
    std::fs::create_dir_all(parent).with_context(|| {
        format!(
            "failed to create destination dir: {}",
            escape_controls(&parent.display().to_string())
        )
    })?;
    let source = std::fs::File::open(src).with_context(|| {
        format!(
            "failed to stage binary from {}",
            escape_controls(&src.display().to_string())
        )
    })?;
    #[cfg(unix)]
    let mode = std::os::unix::fs::PermissionsExt::mode(&source.metadata()?.permissions());
    #[cfg(windows)]
    let mode = 0;
    let stage = super::program::StagedProgram::stage(target, ".shine-self-install-", source, mode)?;
    target.verify()?;
    stage.verify()?;
    installation.verify()?;
    std::fs::rename(stage.path(), dest).with_context(|| {
        format!(
            "failed to replace {} with staged binary",
            escape_controls(&dest.display().to_string())
        )
    })
}

/// Installs the binary, auto-elevating via `sudo` on Unix if the plain copy
/// fails because the destination isn't user-writable (e.g. `/usr/local/bin`
/// owned by root). The CLI-owned administrator adapter serializes this with
/// other privileged Shine writes so parallel installs cannot race.
async fn install_binary_with_elevation(
    src: &std::path::Path,
    target: &OutputPath,
    installation: &InstallLock,
) -> Result<()> {
    match install_binary_atomically(src, target, installation) {
        Ok(()) => Ok(()),
        Err(e)
            if has_io_error_kind(&e, std::io::ErrorKind::PermissionDenied)
                && shine_core::runtime::RealHost::needs_unix_elevation() =>
        {
            use shine_core::runtime::{PrivilegedFileSystemHost, RealHost};
            target.verify()?;
            let lock = OutputPath::new(
                target.state(),
                &RealHost
                    .privileged_lock_path()
                    .context("missing administrator lock")?,
            )?;
            crate::persist::check_lock_file(&lock.resolved, "administrator")?;
            let _lock = installation.held.acquire(&RealHost, &lock.resolved).await?;
            installation.verify()?;
            lock.verify()?;
            target.verify()?;
            install_binary_privileged(src, target, installation).await
        }
        Err(e) => Err(e),
    }
}

#[cfg(unix)]
fn privileged_install_mode(src: &Path) -> Result<u32> {
    use std::os::unix::fs::PermissionsExt;

    // install(1) changes ownership. The caller must still be able to hash the
    // copy for its receipt and run it, regardless of the installed file's group.
    let mode = std::fs::File::open(src)?.metadata()?.permissions().mode() & 0o777;
    anyhow::ensure!(
        mode & 0o055 == 0o055,
        "source mode {mode:04o} cannot be used for a root-owned copy. Group and others both need read and execute permissions. Choose a user-writable destination"
    );
    Ok(mode)
}

#[cfg(unix)]
fn privileged_install_command(
    src: &std::path::Path,
    dest: &std::path::Path,
    approved_mode: u32,
) -> Result<tokio::process::Command> {
    let mode = privileged_install_mode(src)?;
    anyhow::ensure!(
        mode == approved_mode,
        "source permissions changed. Retry the command"
    );
    let mut command = crate::admin_fs::sudo_command();
    command
        .args(["install", "-m", &format!("{mode:o}"), "--"])
        .arg(src)
        .arg(dest);
    Ok(command)
}

#[cfg(unix)]
async fn install_binary_privileged(
    src: &std::path::Path,
    target: &OutputPath,
    installation: &InstallLock,
) -> Result<()> {
    use anyhow::Context as _;

    let mode = privileged_install_mode(src)?;
    if !privilege::ensure_admin(1).await? {
        anyhow::bail!("administrator permission was not granted");
    }

    installation.verify()?;
    target.verify()?;
    let dest = &target.resolved;
    let parent = dest.parent().with_context(|| {
        format!(
            "destination has no parent: {}",
            escape_controls(&dest.display().to_string())
        )
    })?;
    let status = crate::admin_fs::sudo_command()
        .arg("mkdir")
        .arg("-p")
        .arg(parent)
        .status()
        .await
        .context("failed to create privileged destination directory")?;
    if !status.success() {
        anyhow::bail!("administrator permission was not granted");
    }

    installation.verify()?;
    target.verify()?;
    // install(1) interprets an existing directory as a request to copy into it.
    match std::fs::symlink_metadata(dest) {
        Ok(metadata) => anyhow::ensure!(
            metadata.is_file(),
            "privileged installation needs a regular destination"
        ),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
        Err(e) => return Err(e.into()),
    }
    let status = privileged_install_command(src, dest, mode)?
        .status()
        .await
        .context("failed to install shine binary with administrator privileges")?;
    if !status.success() {
        anyhow::bail!("failed to install shine binary with administrator privileges");
    }

    Ok(())
}

#[cfg(not(unix))]
async fn install_binary_privileged(
    src: &std::path::Path,
    target: &OutputPath,
    installation: &InstallLock,
) -> Result<()> {
    // No auto-elevation path on Windows: privileged binary copies go through
    // an elevated terminal instead. Fall back to the plain unprivileged copy
    // so the caller's original error surfaces if it still fails.
    install_binary_atomically(src, target, installation)
}

#[cfg(test)]
mod tests;
