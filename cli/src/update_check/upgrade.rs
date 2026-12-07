use super::github::{GithubRelease, fetch_release, stable_upgrade_release, tagged_asset_url};
use super::{ReleaseChannel, UpgradeResult, parse_release_tag, unix_timestamp_now};
use crate::config::Config;
use crate::{output::escape_controls, platform, version};
use anyhow::{Context, Result, anyhow, bail};
use flate2::read::GzDecoder;
use semver::Version;
use std::ffi::OsStr;
use std::io::Write;
use std::path::Path;
use tar::Archive;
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
    let current = Version::parse(env!("CARGO_PKG_VERSION"))
        .context("current package version must be valid semver")?;
    let current_display = version::semver();

    let os = std::env::consts::OS;
    let arch = std::env::consts::ARCH;
    let (asset, latest) = match channel {
        ReleaseChannel::Stable => {
            let (latest, release) = stable_upgrade_release().await?;
            let now_secs = unix_timestamp_now()?;
            let cache_path = config.shine_dir().join(super::UPDATE_CACHE_FILE);
            super::store_cache_if_possible(&cache_path, &latest, now_secs).await;

            if !force_install && latest <= current {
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
    let current_exe = std::env::current_exe().context("failed to resolve current executable")?;
    let _ = writeln!(std::io::stderr(), "Installing...");
    let installed_version = install_downloaded_archive(
        &archive_bytes,
        &current_exe,
        platform::current_executable_name(),
    )
    .await?;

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
        installed_path: current_exe,
    })
}

async fn install_downloaded_archive(
    archive_bytes: &[u8],
    current_exe: &Path,
    binary_name: &str,
) -> Result<String> {
    let extracted = extract_binary_from_archive(archive_bytes, binary_name)?;

    let parent_dir = current_exe
        .parent()
        .context("current executable path must have a parent directory")?;
    let staged_path = parent_dir.join(format!(
        ".shine-upgrade-{}{}",
        uuid::Uuid::new_v4(),
        std::env::consts::EXE_SUFFIX
    ));
    let result = async {
        fs::write(&staged_path, extracted).await.with_context(|| {
            format!(
                "failed to stage upgrade binary at {}",
                escape_controls(&staged_path.display().to_string())
            )
        })?;
        set_executable_permissions(&staged_path).await?;
        let version = staged_binary_version(&staged_path).await?;
        replace_current_binary(current_exe, &staged_path).await?;
        Ok(version)
    }
    .await;
    if result.is_err() {
        let _ = fs::remove_file(&staged_path).await;
    }
    result
}

async fn replace_current_binary(current_exe: &Path, staged_path: &Path) -> Result<()> {
    let backup_path = current_exe.with_file_name(format!(".shine-backup-{}", uuid::Uuid::new_v4()));
    match fs::rename(current_exe, &backup_path).await {
        Ok(()) => {}
        Err(err) if err.kind() == std::io::ErrorKind::PermissionDenied => {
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

    match fs::rename(staged_path, current_exe).await {
        Ok(()) => {
            let _ = fs::remove_file(&backup_path).await;
            Ok(())
        }
        Err(err) => match fs::rename(&backup_path, current_exe).await {
            Ok(()) => Err(err).with_context(|| {
                format!(
                    "failed to install upgraded binary at {}; \
                             original binary has been restored",
                    escape_controls(&current_exe.display().to_string())
                )
            }),
            Err(rollback_err) => Err(err).with_context(|| {
                format!(
                    "failed to install upgraded binary at {} \
                             and rollback also failed ({rollback_err:#}); \
                             {} may be missing — reinstall from install.sh",
                    escape_controls(&current_exe.display().to_string()),
                    escape_controls(&current_exe.display().to_string())
                )
            }),
        },
    }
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

async fn staged_binary_version(path: &Path) -> Result<String> {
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
        .map(str::to_owned)
        .context("staged Shine binary did not report a valid Shine version")
}

fn parse_binary_version_output(output: &str) -> Option<&str> {
    let version = output
        .trim()
        .strip_prefix("shine ")?
        .split_whitespace()
        .next()?;
    Version::parse(version).ok()?;
    Some(version)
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

#[cfg(unix)]
async fn set_executable_permissions(path: &Path) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;

    let mut permissions = fs::metadata(path)
        .await
        .with_context(|| {
            format!(
                "failed to read metadata for {}",
                escape_controls(&path.display().to_string())
            )
        })?
        .permissions();
    permissions.set_mode(0o755);
    fs::set_permissions(path, permissions)
        .await
        .with_context(|| {
            format!(
                "failed to mark {} as executable",
                escape_controls(&path.display().to_string())
            )
        })
}

#[cfg(not(unix))]
async fn set_executable_permissions(_path: &Path) -> Result<()> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::github::GithubReleaseAsset;
    use super::*;
    use flate2::{Compression, write::GzEncoder};
    use tar::{Builder, Header};

    #[test]
    fn parse_binary_version_output_reads_shine_version() {
        assert_eq!(
            parse_binary_version_output("shine 1.0.0-preview (30a34c682 2026-05-25)\n"),
            Some("1.0.0-preview")
        );
    }

    #[test]
    fn parse_binary_version_output_rejects_unexpected_output() {
        assert_eq!(parse_binary_version_output("0.21.3"), None);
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
            let result = install_downloaded_archive(&archive, &current, name).await;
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
            let error = install_downloaded_archive(&archive, &binary, name)
                .await
                .unwrap_err();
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
        let version = install_downloaded_archive(&archive, &binary, name)
            .await
            .unwrap();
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
