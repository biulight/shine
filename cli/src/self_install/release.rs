//! Release installation and best-effort synchronization of the configured binary copy.

use super::binary::sync_self_install_dest;
use crate::config::Config;
use crate::persist::OutputPath;
use crate::update_check::ReleaseChannel;
use crate::{colors, update_check, version};
use anyhow::Result;

pub(crate) fn upgrade_paths(config: &Config) -> Result<(OutputPath, Option<OutputPath>)> {
    let program = crate::persist::external_output(config.shine_dir(), &std::env::current_exe()?)?;
    let sync = config
        .self_install_dest
        .as_ref()
        .map(|path| program.related(path))
        .transpose()?;
    Ok((program, sync))
}

pub async fn handle_self_upgrade(config: &Config, channel: Option<ReleaseChannel>) -> Result<()> {
    let (program, sync) = upgrade_paths(config)?;
    let original = crate::env::workspace::file_groups::platform::path_identity(&program.resolved)?;
    let installation = super::receipt::lock(config).await?;
    // A completed uninstall may have retired the copy while we waited.
    config.verify_loaded_inputs("self upgrade")?;
    anyhow::ensure!(
        crate::env::workspace::file_groups::platform::path_identity(&program.resolved)? == original,
        "current program changed while waiting for the installation lock; retry"
    );
    program.verify()?;
    if let Some(copy) = &sync {
        copy.verify()?;
    }
    let owned_path = super::receipt::owned_upgrade_path(config, program.declared())?
        .map(|path| program.related(&path))
        .transpose()?;
    let current = version::semver();
    let selected_channel = channel.unwrap_or(ReleaseChannel::Stable);
    let force_install = channel.is_some();
    println!(
        "Checking for {} upgrades (current: {current})...",
        selected_channel.as_str()
    );

    match update_check::upgrade_to_release_locked(
        config,
        selected_channel,
        force_install,
        &installation,
    )
    .await
    {
        Ok(update_check::UpgradeResult::AlreadyUpToDate { channel, latest }) => {
            println!(
                "{}",
                colors::green(&format!(
                    "shine {current} is up to date on the {} channel ({latest}).",
                    channel.as_str()
                ))
            );
        }
        Ok(update_check::UpgradeResult::Upgraded {
            channel,
            previous: _,
            previous_display,
            release_tag,
            installed_version,
            installed_path,
        }) => {
            println!(
                "{}",
                colors::green(&format_self_upgrade_message(
                    channel,
                    &previous_display,
                    &installed_version,
                    &release_tag,
                ))
            );
            program.verify()?;
            if let Some(path) = owned_path {
                path.verify()?;
                super::receipt::record(config, &installed_path, path.declared(), &installation)
                    .await?;
            }
            if let Some(copy) = &sync {
                copy.verify()?;
            }
            sync_self_install_dest(config, &installed_path, &installation).await;
        }
        Err(e) => {
            if installation.verify().is_ok() {
                update_check::invalidate_update_cache(config).await;
            }
            return Err(e.context("Upgrade failed"));
        }
    }

    Ok(())
}

fn format_self_upgrade_message(
    channel: ReleaseChannel,
    previous_display: &str,
    installed_version: &str,
    release_tag: &str,
) -> String {
    match channel {
        ReleaseChannel::Stable => {
            format!("Installed shine {installed_version} over {previous_display}.")
        }
        ReleaseChannel::Preview => {
            let previous = semver::Version::parse(previous_display);
            if previous
                .as_ref()
                .is_ok_and(|v| v.pre.as_str().rsplit('.').next() == Some("preview"))
            {
                format!(
                    "Updated shine preview from {previous_display} to {installed_version} ({release_tag})."
                )
            } else if previous.is_ok_and(|v| v.pre.is_empty()) {
                format!(
                    "Installed shine preview {installed_version} over stable {previous_display} ({release_tag})."
                )
            } else {
                format!(
                    "Installed shine preview {installed_version} over {previous_display} ({release_tag})."
                )
            }
        }
    }
}

#[cfg(test)]
mod tests;
