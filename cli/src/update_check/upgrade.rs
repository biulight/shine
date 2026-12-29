use super::github::{GithubRelease, fetch_release, stable_upgrade_release, tagged_asset_url};
use super::{ReleaseChannel, UpgradeResult, parse_release_tag, unix_timestamp_now};
use crate::config::Config;
use crate::{
    env::workspace::file_groups::platform as native, persist::OutputPath,
    self_install::program::StagedProgram,
};
use crate::{output::escape_controls, platform, version};
use anyhow::{Context, Result, anyhow, bail};
use flate2::read::GzDecoder;
use semver::Version;
use std::ffi::OsStr;
use std::io::Write;
use std::path::Path;
use tar::Archive;
#[cfg(test)]
use tokio::fs;

#[derive(Debug, Clone, PartialEq, Eq)]
struct ReleaseAsset {
    release_tag: String,
    target: String,
    download_url: String,
}

pub async fn upgrade_to_release(
    config: &Config,
    channel: ReleaseChannel,
    force_install: bool,
) -> Result<UpgradeResult> {
    crate::self_install::upgrade_paths(config)?;
    let installation = crate::self_install::lock_installation(config).await?;
    upgrade_to_release_locked(config, channel, force_install, &installation).await
}

pub(crate) async fn upgrade_to_release_locked(
    config: &Config,
    channel: ReleaseChannel,
    force_install: bool,
    installation: &crate::self_install::InstallLock,
) -> Result<UpgradeResult> {
    installation.verify()?;
    let (program, sync) = crate::self_install::upgrade_paths(config)?;
    let original = native::path_identity(&program.resolved)?;
    let current = Version::parse(env!("CARGO_PKG_VERSION"))
        .context("current package version must be valid semver")?;
    let current_display = version::semver();

    let os = std::env::consts::OS;
    let arch = std::env::consts::ARCH;
    let (asset, latest) = match channel {
        ReleaseChannel::Stable => {
            let (latest, release) = stable_upgrade_release().await?;
            installation.verify()?;
            let now_secs = unix_timestamp_now()?;
            let cache_path = config.shine_dir().join(super::UPDATE_CACHE_FILE);
            super::store_cache_if_possible(&cache_path, &latest, now_secs).await;

            if !stable_install_needed(&current, &latest, force_install)? {
                return Ok(UpgradeResult::AlreadyUpToDate {
                    channel,
                    latest: latest.to_string(),
                });
            }
            let asset = match release {
                Some(release) => find_release_asset(&release, channel, os, arch)?,
                None => tagged_stable_asset(&latest, os, arch)?,
            };
            (asset, Some(latest))
        }
        ReleaseChannel::Preview => {
            let release = fetch_release(channel).await?;
            installation.verify()?;
            if preview_release_matches_commit(&release, version::preview_commit()) {
                return Ok(UpgradeResult::AlreadyUpToDate {
                    channel,
                    latest: current_display.to_string(),
                });
            }
            (find_release_asset(&release, channel, os, arch)?, None)
        }
    };

    let archive_bytes =
        super::download::release_archive(&asset.download_url, &asset.release_tag).await?;
    installation.verify()?;
    program.verify()?;
    anyhow::ensure!(
        native::path_identity(&program.resolved)? == original,
        "current program changed during download; retry"
    );
    let _ = writeln!(std::io::stderr(), "Installing...");
    let installed_version = install_downloaded_archive(
        &archive_bytes,
        &program,
        sync.as_ref(),
        platform::current_executable_name(),
        current.major,
        || installation.verify(),
    )
    .await?;
    installation.verify()?;

    if let Some(latest) = &latest {
        let now_secs = unix_timestamp_now()?;
        let cache_path = config.shine_dir().join(super::UPDATE_CACHE_FILE);
        super::store_cache_if_possible(&cache_path, latest, now_secs).await;
    }

    Ok(UpgradeResult::Upgraded {
        channel,
        previous: current,
        previous_display: current_display.to_string(),
        release_tag: asset.release_tag,
        installed_version,
        installed_path: program.declared().to_owned(),
    })
}

fn stable_install_needed(current: &Version, latest: &Version, force: bool) -> Result<bool> {
    if !force && latest <= current {
        return Ok(false);
    }
    check_upgrade_major(current.major, latest)?;
    Ok(true)
}

fn check_upgrade_major(current_major: u64, target: &Version) -> Result<()> {
    anyhow::ensure!(
        target.major >= current_major,
        "cannot switch from Shine {current_major}.x to {target} with self upgrade. Restore the matching program, runtime and project files together before using an older major version"
    );
    Ok(())
}

async fn install_downloaded_archive(
    archive_bytes: &[u8],
    program: &OutputPath,
    sync: Option<&OutputPath>,
    binary_name: &str,
    current_major: u64,
    verify_installation: impl Fn() -> Result<()>,
) -> Result<String> {
    let extracted = extract_binary_from_archive(archive_bytes, binary_name)?;
    let verify = || -> Result<()> {
        verify_installation()?;
        program.verify()?;
        if let Some(copy) = sync {
            copy.verify()?;
        }
        Ok(())
    };
    verify()?;
    let path = &program.resolved;
    let original = native::path_identity(path).with_context(|| {
        format!(
            "failed to prepare existing binary {}",
            escape_controls(&path.display().to_string())
        )
    })?;
    let stage = StagedProgram::stage(program, ".shine-upgrade-", extracted.as_slice(), 0o755)
        .context("failed to stage upgrade binary")?;
    verify()?;
    let version = staged_binary_version(stage.path()).await?;
    verify()?;
    stage.verify()?;
    // The rolling preview tag has no version. Check the actual binary on both channels.
    check_upgrade_major(current_major, &version)?;
    replace_current_binary(program, &stage, original, verify_installation)?;
    Ok(version.to_string())
}

fn replace_current_binary(
    program: &OutputPath,
    stage: &StagedProgram,
    original: native::Identity,
    verify_installation: impl Fn() -> Result<()>,
) -> Result<()> {
    let current_exe = &program.resolved;
    let backup = program.sibling(format!(".shine-backup-{}", uuid::Uuid::new_v4()).as_ref())?;
    let backup_path = &backup.resolved;
    anyhow::ensure!(
        native::path_identity(current_exe)? == original,
        "current program changed before upgrade; retry"
    );
    verify_installation()?;
    match native::publish_new(current_exe, backup_path) {
        Ok(()) => {}
        Err(err)
            if err
                .downcast_ref::<std::io::Error>()
                .is_some_and(|e| e.kind() == std::io::ErrorKind::PermissionDenied) =>
        {
            if cfg!(windows) {
                bail!(
                    "cannot replace {} due to insufficient permissions; rerun from an elevated terminal or install to a user-writable path",
                    escape_controls(&current_exe.display().to_string())
                );
            } else {
                bail!(
                    "cannot replace {} due to insufficient permissions; reinstall with install.sh into a user-writable directory such as ~/.local/bin",
                    escape_controls(&current_exe.display().to_string())
                );
            }
        }
        Err(err) => {
            return Err(err).with_context(|| {
                format!(
                    "failed to prepare existing binary {}",
                    escape_controls(&current_exe.display().to_string())
                )
            });
        }
    }

    let verify_backup = || -> Result<()> {
        program.verify()?;
        backup.verify()?;
        anyhow::ensure!(
            native::path_identity(backup_path)? == original,
            "upgrade backup changed"
        );
        verify_installation()
    };
    let publish = || -> Result<()> {
        verify_backup()?;
        stage.verify()?;
        native::publish_new(stage.path(), current_exe)
    };
    if let Err(error) = publish() {
        let rollback = verify_backup().and_then(|()| native::publish_new(backup_path, current_exe));
        return match rollback {
            Ok(()) => Err(error
                .context("failed to install upgraded binary; original binary has been restored")),
            Err(failure) => Err(error.context(format!(
                "upgrade rollback stopped ({failure:#}); inspect backup {}",
                escape_controls(&backup_path.display().to_string())
            ))),
        };
    }
    verify_backup().with_context(|| {
        format!(
            "upgrade already published; inspect backup {}",
            escape_controls(&backup_path.display().to_string())
        )
    })?;
    let _ = std::fs::remove_file(backup_path);
    Ok(())
}

fn extract_binary_from_archive(archive_bytes: &[u8], binary_name: &str) -> Result<Vec<u8>> {
    let decoder = GzDecoder::new(std::io::Cursor::new(archive_bytes));
    let mut archive = Archive::new(decoder);

    for entry_result in archive
        .entries()
        .context("failed to read archive entries")?
    {
        let mut entry = entry_result.context("failed to read release archive entry")?;
        let path = entry
            .path()
            .context("failed to inspect archive entry path")?;

        if path.file_name() == Some(OsStr::new(binary_name)) {
            let mut extracted = Vec::new();
            std::io::copy(&mut entry, &mut extracted)
                .context("failed to extract shine binary from release archive")?;
            if extracted.is_empty() {
                bail!("release archive contained an empty shine binary");
            }
            return Ok(extracted);
        }
    }

    bail!("release archive does not contain a {binary_name} binary")
}

fn find_release_asset(
    release: &GithubRelease,
    channel: ReleaseChannel,
    os: &str,
    arch: &str,
) -> Result<ReleaseAsset> {
    let target = platform::release_target(os, arch)?;
    let expected_name = asset_file_name(release, channel, &target)?;

    let asset = release
        .assets
        .iter()
        .find(|asset| asset.name == expected_name)
        .ok_or_else(|| {
            anyhow!(
                "no release asset named {expected_name} found for {os}/{arch}; expected it to be published with the release"
            )
        })?;

    Ok(ReleaseAsset {
        release_tag: release.tag_name.clone(),
        target,
        download_url: asset.browser_download_url.clone(),
    })
}

fn tagged_stable_asset(version: &Version, os: &str, arch: &str) -> Result<ReleaseAsset> {
    let target = platform::release_target(os, arch)?;
    let release_tag = format!("v{version}");
    let download_url = tagged_asset_url(&release_tag, &stable_asset_name(version, &target));
    Ok(ReleaseAsset {
        release_tag,
        target,
        download_url,
    })
}

fn stable_asset_name(version: &Version, target: &str) -> String {
    format!("shine-v{version}-{target}.tar.gz")
}

fn asset_file_name(
    release: &GithubRelease,
    channel: ReleaseChannel,
    target: &str,
) -> Result<String> {
    match channel {
        ReleaseChannel::Stable => {
            let version = parse_release_tag(&release.tag_name)?;
            Ok(stable_asset_name(&version, target))
        }
        ReleaseChannel::Preview => Ok(format!("shine-preview-{target}.tar.gz")),
    }
}

async fn staged_binary_version(path: &Path) -> Result<Version> {
    let output = tokio::process::Command::new(path)
        .arg("--version")
        .output()
        .await
        .context("failed to run staged Shine binary with --version")?;
    if !output.status.success() {
        bail!("staged Shine binary failed --version ({})", output.status);
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    parse_binary_version_output(&stdout)
        .context("staged Shine binary did not report a valid Shine version")
}

fn parse_binary_version_output(output: &str) -> Option<Version> {
    let version = output
        .trim()
        .strip_prefix("shine ")?
        .split_whitespace()
        .next()?;
    Version::parse(version).ok()
}

fn preview_release_matches_commit(release: &GithubRelease, current_commit: Option<&str>) -> bool {
    let Some(release_commit) = parse_preview_release_commit(&release.body) else {
        return false;
    };
    let Some(current_commit) = current_commit.filter(|commit| !commit.is_empty()) else {
        return false;
    };

    release_commit.starts_with(current_commit) || current_commit.starts_with(release_commit)
}

fn parse_preview_release_commit(body: &str) -> Option<&str> {
    body.lines().find_map(|line| {
        line.trim()
            .strip_prefix("- Commit: `")
            .and_then(|rest| rest.strip_suffix('`'))
    })
}

#[cfg(test)]
mod tests {
    use super::super::github::GithubReleaseAsset;
    use super::*;
    use flate2::{Compression, write::GzEncoder};
    use tar::{Builder, Header};

    #[test]
    fn stable_channel_does_not_force_an_older_major() {
        let stable = Version::new(2, 14, 2);
        for from in ["3.0.0-preview", "3.0.0-rc.1", "3.0.0-rc.1.preview", "3.0.0"] {
            let current = Version::parse(from).unwrap();
            assert!(!stable_install_needed(&current, &stable, false).unwrap());
            let error = stable_install_needed(&current, &stable, true).unwrap_err();
            assert!(error.to_string().contains("Restore the matching program"));
        }
        assert!(stable_install_needed(&stable, &stable, true).unwrap());
        assert!(stable_install_needed(&Version::new(2, 15, 0), &stable, true).unwrap());
        assert!(stable_install_needed(&stable, &Version::new(3, 0, 0), false).unwrap());
    }

    #[test]
    fn parse_binary_version_output_reads_shine_version() {
        assert_eq!(
            parse_binary_version_output("shine 1.0.0-preview (30a34c682 2026-05-25)\n"),
            Some(Version::parse("1.0.0-preview").unwrap())
        );
    }

    #[test]
    fn parse_binary_version_output_rejects_unexpected_output() {
        assert_eq!(parse_binary_version_output("0.21.3"), None);
    }

    async fn install_fixture(archive: &[u8], current: &Path, name: &str) -> Result<String> {
        let output = OutputPath::new(
            &current.parent().unwrap().parent().unwrap().join("state"),
            current,
        )
        .context("failed to stage upgrade binary")?;
        install_downloaded_archive(archive, &output, None, name, 1, || Ok(())).await
    }
    fn archive_with_file(name: &str, content: &[u8]) -> Vec<u8> {
        let encoder = GzEncoder::new(Vec::new(), Compression::default());
        let mut builder = Builder::new(encoder);
        let mut header = Header::new_gnu();
        header.set_size(content.len() as u64);
        header.set_mode(0o755);
        header.set_cksum();
        builder
            .append_data(&mut header, name, content)
            .expect("archive entry should be written");
        let encoder = builder.into_inner().expect("archive should finish");
        encoder.finish().expect("gzip should finish")
    }

    #[cfg(unix)]
    async fn interrupted_upgrade(swap_runtime: bool) {
        let root = crate::test_support::make_temp_dir("shine-upgrade-identity").await;
        let state = root.join("state");
        let current = root.join("program/shine");
        let config = Config::new_for_test(&state);
        crate::self_install::handle_self_install(config.clone(), Some(current.clone()))
            .await
            .unwrap();
        let before = native::path_identity(&current).unwrap();
        let receipt = fs::read(state.join("self-installed.json")).await.unwrap();
        let program = OutputPath::new(&state, &current).unwrap();
        let lock = crate::self_install::lock_installation(&config)
            .await
            .unwrap();
        let change = if swap_runtime {
            "mv state previous && mkdir state && cp previous/config.toml state/ && mv previous/self-install.lock state/"
        } else {
            "mv state/self-install.lock old-lock && touch state/self-install.lock"
        };
        let probe = format!(
            r#"#!/bin/sh
set -e
cd "$(dirname "$0")/.."
{change}
touch probed
echo 'shine 1.2.3'
"#
        );
        let archive = archive_with_file("shine", probe.as_bytes());
        let result =
            install_downloaded_archive(&archive, &program, None, "shine", 1, || lock.verify())
                .await;
        assert!(root.join("probed").is_file(), "{result:?}");
        assert!(
            native::path_identity(&current).unwrap() == before,
            "replaced program: {result:?}"
        );
        assert!(format!("{:#}", result.unwrap_err()).contains("changed"));
        assert_eq!(
            std::fs::read_dir(current.parent().unwrap())
                .unwrap()
                .count(),
            1
        );
        let owner = if swap_runtime {
            assert!(!state.join("self-installed.json").exists());
            root.join("previous")
        } else {
            state
        };
        assert_eq!(
            fs::read(owner.join("self-installed.json")).await.unwrap(),
            receipt
        );
        drop(lock);
        fs::remove_dir_all(root).await.unwrap();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn f16_upgrade_rechecks_runtime_after_probe() {
        interrupted_upgrade(true).await;
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn f16_upgrade_rechecks_install_lock_after_probe() {
        interrupted_upgrade(false).await;
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn self_mirror_redirect_during_probe_preserves_both_directories() {
        let root = crate::test_support::make_temp_dir("shine-upgrade-redirect").await;
        let mirror = root.join("overlay");
        let original = root.join("original");
        let alias = root.join("link");
        std::fs::create_dir_all(&original).unwrap();
        std::fs::create_dir_all(&mirror).unwrap();
        std::os::unix::fs::symlink(&original, &alias).unwrap();
        let name = "shine";
        fs::write(original.join(name), b"old").await.unwrap();
        fs::write(mirror.join(name), b"untouched").await.unwrap();
        let program = OutputPath::new(&root, &alias.join(name)).unwrap();
        let archive = archive_with_file(
            name,
            br#"#!/bin/sh
set -e
cd "$(dirname "$0")/.."
rm link
ln -s overlay link
echo 'shine 1.2.3'
"#,
        );
        let error = install_downloaded_archive(&archive, &program, None, name, 1, || Ok(()))
            .await
            .unwrap_err();
        assert!(
            format!("{error:#}").contains("managed mirrors"),
            "{error:#}"
        );
        assert_eq!(fs::read(original.join(name)).await.unwrap(), b"old");
        assert_eq!(fs::read(mirror.join(name)).await.unwrap(), b"untouched");
        assert_eq!(std::fs::read_dir(&mirror).unwrap().count(), 1);
        fs::remove_dir_all(root).await.unwrap();
    }

    #[tokio::test]
    async fn f16_upgrade_preserves_backup_if_install_lock_is_lost_after_moving_program() {
        use std::fs;
        let root = crate::test_support::make_temp_dir("shine-upgrade-lost-lock").await;
        let state = root.join("state");
        let installation = crate::self_install::lock_installation(&Config::new_for_test(&state))
            .await
            .unwrap();
        let current = root.join("shine");
        fs::write(&current, b"original").unwrap();
        let program = OutputPath::new(&state, &current).unwrap();
        let original = native::path_identity(&current).unwrap();
        let stage =
            StagedProgram::stage(&program, ".test-", b"candidate".as_slice(), 0o755).unwrap();
        let error = replace_current_binary(&program, &stage, original, || {
            if !current.exists() && !state.join("held").exists() {
                let entry = state.join("self-install.lock");
                fs::rename(&entry, state.join("held"))?;
                fs::write(entry, "")?;
            }
            installation.verify()
        })
        .unwrap_err();
        assert!(error.to_string().contains("inspect backup"), "{error:#}");
        assert!(!current.exists());
        let backup = fs::read_dir(&root)
            .unwrap()
            .flatten()
            .find(|e| {
                e.file_name()
                    .to_string_lossy()
                    .starts_with(".shine-backup-")
            })
            .unwrap();
        assert!(native::path_identity(&backup.path()).unwrap() == original);
        drop((stage, installation));
        fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    async fn self_mirror_rollback_restores_only_the_original_when_staging_is_replaced() {
        let root = crate::test_support::make_temp_dir("shine-upgrade-rollback").await;
        let current = root.join("shine");
        std::fs::write(&current, b"previous").unwrap();
        let program = OutputPath::new(&root, &current).unwrap();
        let original = native::path_identity(&current).unwrap();
        let stage =
            StagedProgram::stage(&program, ".test-", b"candidate".as_slice(), 0o755).unwrap();
        let path = stage.path().to_owned();
        std::fs::rename(&path, root.join("saved")).unwrap();
        std::fs::write(&path, b"replacement").unwrap();
        let error = replace_current_binary(&program, &stage, original, || Ok(())).unwrap_err();
        assert!(
            format!("{error:#}").contains("original binary has been restored"),
            "{error:#}"
        );
        drop(stage);
        assert_eq!(std::fs::read(path).unwrap(), b"replacement");
        assert_eq!(std::fs::read(&current).unwrap(), b"previous");
        assert!(native::path_identity(&current).unwrap() == original);
        assert_eq!(std::fs::read_dir(&root).unwrap().count(), 3);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    async fn unusable_upgrade_preserves_the_current_program() {
        let root = crate::test_support::make_temp_dir("shine-invalid-upgrade").await;
        let name = platform::current_executable_name();
        let current = root.join(name);
        fs::write(&current, b"previous program").await.unwrap();
        let mut candidates: Vec<&[u8]> = vec![b"not an executable"];
        if cfg!(unix) {
            candidates.extend_from_slice(&[
                b"#!/bin/sh\necho 'shine 1.2.3'\nexit 1\n",
                b"#!/bin/sh\necho 'shine unknown'\n",
            ]);
        }
        for candidate in candidates {
            let archive = archive_with_file(name, candidate);
            let result = install_fixture(&archive, &current, name).await;
            assert!(result.is_err(), "{result:?}");
            assert_eq!(fs::read(&current).await.unwrap(), b"previous program");
            assert_eq!(std::fs::read_dir(&root).unwrap().count(), 1);
        }
        fs::remove_dir_all(root).await.unwrap();
    }

    #[tokio::test]
    async fn verified_upgrade_reports_version_and_cleans_staging_on_path_errors() {
        let root =
            std::env::temp_dir().join(format!("shine-upgrade-error-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&root).await.unwrap();
        let parent = root.join(if cfg!(unix) {
            "parent\nFORGED\r\t\u{1b}"
        } else {
            "parent中文"
        });
        let name = platform::current_executable_name();
        let binary = parent.join(name);
        let probe = root.join(name);
        let source = root.join("probe.rs");
        fs::write(
            &source,
            r#"fn main() {
            assert_eq!(std::env::args().nth(1).as_deref(), Some("--version"));
            println!("shine 1.2.3-preview (012345678 2026-05-25)");
        }"#,
        )
        .await
        .unwrap();
        let build = std::process::Command::new("rustc")
            .current_dir(&root)
            .arg(&source)
            .arg("-o")
            .arg(&probe)
            .output()
            .unwrap();
        assert!(build.status.success(), "{build:?}");
        let candidate = fs::read(probe).await.unwrap();
        let archive = archive_with_file(name, &candidate);
        for parent_is_file in [true, false] {
            if parent_is_file {
                fs::write(&parent, b"retained parent").await.unwrap();
            } else {
                fs::create_dir(&parent).await.unwrap();
            }
            let error = install_fixture(&archive, &binary, name).await.unwrap_err();
            assert!(
                error
                    .chain()
                    .any(|cause| cause.downcast_ref::<std::io::Error>().is_some())
            );
            let text = format!("{error:#}");
            assert!(
                text.contains(if parent_is_file {
                    "failed to stage"
                } else {
                    "failed to prepare existing binary"
                }),
                "{text}"
            );
            assert!(
                !text.contains(['\r', '\t', '\u{1b}']) && !text.contains("\nFORGED"),
                "{text:?}"
            );
            if parent_is_file {
                assert_eq!(fs::read(&parent).await.unwrap(), b"retained parent");
                fs::remove_file(&parent).await.unwrap();
            } else {
                assert_eq!(
                    std::fs::read_dir(&parent).unwrap().count(),
                    0,
                    "staging file leaked"
                );
            }
        }
        fs::write(&binary, b"previous program").await.unwrap();
        let output = OutputPath::new(&root.join("state"), &binary).unwrap();
        let original = native::path_identity(&binary).unwrap();
        let error = install_downloaded_archive(&archive, &output, None, name, 2, || Ok(()))
            .await
            .unwrap_err();
        assert!(
            error
                .to_string()
                .contains("cannot switch from Shine 2.x to 1.2.3-preview")
        );
        assert_eq!(fs::read(&binary).await.unwrap(), b"previous program");
        assert!(native::path_identity(&binary).unwrap() == original);
        assert_eq!(std::fs::read_dir(&parent).unwrap().count(), 1);
        let version = install_fixture(&archive, &binary, name).await.unwrap();
        assert_eq!(version, "1.2.3-preview");
        assert_eq!(fs::read(&binary).await.unwrap(), candidate);
        assert_eq!(std::fs::read_dir(&parent).unwrap().count(), 1);
        fs::remove_dir_all(root).await.unwrap();
    }

    #[test]
    fn extract_binary_from_archive_uses_platform_binary_name() {
        let archive = archive_with_file("shine.exe", b"windows-binary");
        assert_eq!(
            extract_binary_from_archive(&archive, "shine.exe").unwrap(),
            b"windows-binary"
        );

        let err = extract_binary_from_archive(&archive, "shine").unwrap_err();
        assert!(err.to_string().contains("shine binary"));
    }

    fn release_with_assets(tag: &str, assets: &[(&str, &str)]) -> GithubRelease {
        GithubRelease {
            tag_name: tag.into(),
            body: String::new(),
            assets: assets
                .iter()
                .map(|&(name, path)| GithubReleaseAsset {
                    name: name.into(),
                    browser_download_url: format!("https://example.test/{path}"),
                })
                .collect(),
        }
    }

    fn assert_selected_assets(
        release: &GithubRelease,
        channel: ReleaseChannel,
        cases: &[(&str, &str, &str, &str)],
    ) {
        for &(os, arch, target, path) in cases {
            let asset = find_release_asset(release, channel, os, arch).unwrap();
            assert_eq!(asset.release_tag, release.tag_name);
            assert_eq!(asset.target, target);
            assert_eq!(asset.download_url, format!("https://example.test/{path}"));
        }
    }

    #[test]
    fn stable_assets_match_platform_and_architecture() {
        let release = release_with_assets(
            "v1.2.3",
            &[
                ("shine-v1.2.3-linux-x86_64.tar.gz", "linux"),
                ("shine-v1.2.3-darwin-aarch64.tar.gz", "macos"),
                ("shine-v1.2.3-windows-x86_64.tar.gz", "windows"),
                ("shine-v1.2.3-windows-aarch64.tar.gz", "windows-arm64"),
            ],
        );
        assert_selected_assets(
            &release,
            ReleaseChannel::Stable,
            &[
                ("macos", "aarch64", "darwin-aarch64", "macos"),
                ("windows", "x86_64", "windows-x86_64", "windows"),
                ("windows", "aarch64", "windows-aarch64", "windows-arm64"),
            ],
        );
    }

    #[test]
    fn redirected_tag_pins_the_download_to_the_selected_platform_archive() {
        let asset = tagged_stable_asset(&Version::new(2, 13, 0), "macos", "aarch64").unwrap();
        assert_eq!(asset.release_tag, "v2.13.0");
        assert_eq!(
            asset.download_url,
            "https://github.com/biulight/shine/releases/download/v2.13.0/shine-v2.13.0-darwin-aarch64.tar.gz"
        );
    }

    #[test]
    fn preview_assets_match_without_semver_tag() {
        let release = release_with_assets(
            "preview",
            &[
                ("shine-preview-linux-x86_64.tar.gz", "preview"),
                ("shine-preview-windows-x86_64.tar.gz", "preview-windows"),
            ],
        );
        assert_selected_assets(
            &release,
            ReleaseChannel::Preview,
            &[
                ("linux", "x86_64", "linux-x86_64", "preview"),
                ("windows", "x86_64", "windows-x86_64", "preview-windows"),
            ],
        );
    }

    #[test]
    fn find_release_asset_errors_when_target_missing() {
        let release = release_with_assets("v1.2.3", &[]);
        let error =
            find_release_asset(&release, ReleaseChannel::Stable, "linux", "x86_64").unwrap_err();
        assert!(
            error
                .to_string()
                .contains("no release asset named shine-v1.2.3-linux-x86_64.tar.gz")
        );
    }

    #[test]
    fn parse_preview_release_commit_reads_commit_line_from_release_body() {
        let body = "Automated preview build from the release branch.\n- Commit: `a618d4af0a8ec0f0d0c5d4f6f9e3e2970cb12345`\n";

        assert_eq!(
            parse_preview_release_commit(body),
            Some("a618d4af0a8ec0f0d0c5d4f6f9e3e2970cb12345")
        );
    }

    #[test]
    fn preview_release_matches_current_commit_by_prefix() {
        let release = GithubRelease {
            tag_name: "preview".to_string(),
            body:
                "Automated preview build.\n- Commit: `a618d4af0a8ec0f0d0c5d4f6f9e3e2970cb12345`\n"
                    .to_string(),
            assets: vec![],
        };

        assert!(preview_release_matches_commit(&release, Some("a618d4af0")));
        assert!(!preview_release_matches_commit(&release, Some("b00000000")));
        assert!(!preview_release_matches_commit(&release, None));
    }
}
