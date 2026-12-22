//! Shared atomic-write primitives.
//!
//! Several modules (config, app/sys/task manifests, ssh transfer, workspace
//! env files, self-install) each hand-rolled their own "write to a temp file,
//! then rename over the destination" sequence. This module is the single
//! place that logic lives.

mod output;
pub use output::*;

#[cfg(any(windows, test))]
mod proxy_replace;
#[cfg(windows)]
mod windows_profile;
#[cfg(windows)]
pub use windows_profile::{replace_profile_like, write_profile_like};

use anyhow::{Context, Result};
use std::path::Path;
use tokio::io::AsyncWriteExt;

/// Durably writes `contents` to `path`.
///
/// Creates the parent directory if missing, writes to a uniquely-named temp
/// file in the same directory with existing regular-file permissions, fsyncs it,
/// then replaces `path` and synchronizes the directory entry. If
/// anything fails after the temp file is created, the temp file is removed.
pub async fn atomic_write(path: &Path, contents: &[u8]) -> Result<()> {
    let permissions = match tokio::fs::symlink_metadata(path).await {
        Ok(metadata) if metadata.is_file() => Some(metadata.permissions()),
        Ok(_) => None,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => return Err(error).with_context(|| format!("reading {}", path.display())),
    };
    atomic_write_with_permissions(path, contents, permissions).await
}

// Sys profile restoration may have moved the only restrictive mode to its rollback file.
#[cfg(unix)]
pub(crate) async fn replace_profile_like(
    path: &Path,
    contents: &[u8],
    previous: &Path,
) -> Result<()> {
    let permissions = profile_permissions(path, previous).await?;
    atomic_write_with_permissions(path, contents, Some(permissions)).await
}

#[cfg(unix)]
async fn profile_permissions(path: &Path, previous: &Path) -> Result<std::fs::Permissions> {
    let source = tokio::fs::symlink_metadata(previous).await?;
    anyhow::ensure!(
        source.is_file(),
        "profile permission source is not a regular file"
    );
    use std::os::unix::fs::PermissionsExt;
    let mode = match tokio::fs::symlink_metadata(path).await {
        Ok(metadata) if metadata.is_file() => {
            metadata.permissions().mode() & source.permissions().mode()
        }
        Ok(_) => anyhow::bail!("profile destination is not a regular file"),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => source.permissions().mode(),
        Err(error) => return Err(error.into()),
    };
    Ok(std::fs::Permissions::from_mode(mode))
}

/// Lifecycle publication is exclusive. Live may replace a previously
/// observed output. Set the final mode before the new bytes become visible.
pub(crate) async fn publish_rendered(
    output: OutputPath,
    bytes: &[u8],
    unix_mode: Option<u32>,
    replace: bool,
) -> Result<()> {
    output.verify()?;
    let path = output.resolved.clone();
    tokio::fs::create_dir_all(path.parent().context("missing render parent")?).await?;
    #[cfg(unix)]
    let mode = {
        use std::os::unix::fs::PermissionsExt;
        let bits = unix_mode.context("missing Unix render mode")?;
        PublicationMode::Exact(std::fs::Permissions::from_mode(bits & 0o7777))
    };
    #[cfg(not(unix))]
    let mode = {
        let _ = unix_mode;
        PublicationMode::Regular
    };
    checked_publication(&path, bytes.to_vec(), replace, mode, move |_| {
        output.verify()
    })
    .await
}

pub async fn publish_profile(
    output: OutputPath,
    bytes: &[u8],
    previous: OutputPath,
    replace: bool,
) -> Result<()> {
    output.verify()?;
    #[cfg(unix)]
    {
        // Both profile operations use replacement on Unix. The restrictive
        // permissions can be held solely by the rollback file at this point.
        let _ = replace;
        let permissions = profile_permissions(&output.resolved, &previous.resolved).await?;
        output.verify()?;
        let path = output.resolved.clone();
        tokio::fs::create_dir_all(path.parent().context("missing profile parent")?).await?;
        checked_publication(
            &path,
            bytes.to_vec(),
            true,
            PublicationMode::Exact(permissions),
            move |_| {
                previous.verify()?;
                output.verify()
            },
        )
        .await
    }
    #[cfg(windows)]
    {
        windows_profile::write_profile_like_inner(
            &output.resolved,
            bytes,
            &previous.resolved,
            replace,
            || {
                previous.verify()?;
                output.verify()
            },
        )
        .await
    }
}

async fn atomic_write_with_permissions(
    path: &Path,
    contents: &[u8],
    permissions: Option<std::fs::Permissions>,
) -> Result<()> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    tokio::fs::create_dir_all(parent)
        .await
        .with_context(|| format!("creating {}", parent.display()))?;
    let temp = parent.join(format!(".shine-write-{}", uuid::Uuid::new_v4()));
    if let Err(error) = write_temp(&temp, contents, permissions).await {
        let _ = tokio::fs::remove_file(&temp).await;
        return Err(error);
    }

    finalize_temp(&temp, path).await
}

/// Durably publishes a complete new file without replacing any existing entry.
/// Concurrent writers cannot both succeed, including through path aliases.
pub async fn atomic_write_new(path: &Path, contents: &[u8]) -> Result<()> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    tokio::fs::create_dir_all(parent)
        .await
        .with_context(|| format!("creating {}", parent.display()))?;
    let temp = parent.join(format!(".shine-write-{}", uuid::Uuid::new_v4()));
    if let Err(error) = write_temp(&temp, contents, None).await {
        let _ = tokio::fs::remove_file(&temp).await;
        return Err(error);
    }
    finalize_temp_new(&temp, path).await
}

/// Durably writes a private file with owner-only permissions on Unix.
///
/// The temporary file receives the restrictive mode before any content is
/// written, so plaintext never has a wider visibility window before rename.
pub async fn atomic_write_private(path: &Path, contents: &[u8]) -> Result<()> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    tokio::fs::create_dir_all(parent)
        .await
        .with_context(|| format!("creating {}", parent.display()))?;
    let temp = parent.join(format!(".shine-write-{}", uuid::Uuid::new_v4()));

    if let Err(error) = write_private_temp(&temp, contents).await {
        let _ = tokio::fs::remove_file(&temp).await;
        return Err(error);
    }

    finalize_temp(&temp, path).await
}

/// Publish a file in an existing parent. Check the caller's
/// original path again after staging, and keep cleanup relative to the open directory.
pub async fn write_checked(
    path: &Path,
    contents: impl AsRef<[u8]> + Send + 'static,
    replace_existing: bool,
    private: bool,
    verify: impl Fn() -> Result<()> + Send + 'static,
) -> Result<()> {
    let mode = if private {
        PublicationMode::Private
    } else {
        PublicationMode::Regular
    };
    checked_publication(path, contents, replace_existing, mode, move |_| verify()).await
}

/// The caller holds a shared lock on a same-named source in another
/// directory. Keep that guard in `verify` through the replacement.
#[cfg(windows)]
pub async fn replace_locked_seal_source(
    path: &Path,
    contents: impl AsRef<[u8]> + Send + 'static,
    verify: impl Fn() -> Result<()> + Send + 'static,
) -> Result<()> {
    checked_publication(
        path,
        contents,
        true,
        PublicationMode::LockedSealSource,
        move |_| verify(),
    )
    .await
}

/// Replace an existing startup file, keeping its permissions and
/// Windows streams. The blocking worker owns the checks through replacement.
pub async fn rewrite_profile_checked(
    output: OutputPath,
    contents: Vec<u8>,
    verify: impl Fn(&OutputPath) -> Result<()> + Send + 'static,
) -> Result<()> {
    let path = output.resolved.clone();
    checked_publication(
        &path,
        contents,
        true,
        PublicationMode::ExistingProfile,
        move |_| {
            output.verify()?;
            verify(&output)
        },
    )
    .await
}

/// An error after publication (e.g. directory sync) must still undo this write.
#[derive(Debug)]
pub struct WritePublished;

impl std::fmt::Display for WritePublished {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("file published before failure")
    }
}

/// Stage privately and publish with the requested final mode. Recheck the
/// preimage after staging, and on Windows at its backup path before recovery
/// or cleanup. The caller must verify the original destination and locks too.
pub async fn write_private_checked(
    path: &Path,
    contents: Vec<u8>,
    replace: bool,
    unix_mode: Option<u32>,
    verify: impl Fn(&Path) -> Result<()> + Send + 'static,
) -> Result<()> {
    #[cfg(unix)]
    let mode = PublicationMode::PrivateExact(
        unix_mode.context("missing private output mode")?,
        std::fs::File::sync_all,
    );
    #[cfg(windows)]
    let mode = {
        let _ = unix_mode;
        if replace {
            PublicationMode::PreserveSecurity(windows_profile::replace_with_backup)
        } else {
            PublicationMode::Private
        }
    };
    checked_publication(path, contents, replace, mode, verify).await
}

enum PublicationMode {
    Regular,
    ExistingProfile,
    Private,
    #[cfg(windows)]
    LockedSealSource,
    #[cfg(unix)]
    PrivateExact(u32, fn(&std::fs::File) -> std::io::Result<()>),
    #[cfg(any(windows, test))]
    PreserveSecurity(proxy_replace::Replace),
    #[cfg(unix)]
    Exact(std::fs::Permissions),
    Asset {
        executable: bool,
    },
}

/// Preserve the destination mode on overwrite and apply script permissions
/// before the staged asset becomes visible.
pub async fn publish_asset(
    output: OutputPath,
    bytes: Vec<u8>,
    overwrite: bool,
    executable: bool,
) -> Result<()> {
    let path = output.resolved.clone();
    checked_publication(
        &path,
        bytes,
        overwrite,
        PublicationMode::Asset { executable },
        move |_| {
            output.verify()?;
            match std::fs::symlink_metadata(&output.resolved) {
                Ok(meta) => {
                    anyhow::ensure!(meta.is_file(), "preset output is no longer a regular file");
                    #[cfg(windows)]
                    anyhow::ensure!(
                        std::os::windows::fs::MetadataExt::file_attributes(&meta) & 0x400 == 0,
                        "preset output is a reparse point"
                    );
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(e.into()),
            }
            Ok(())
        },
    )
    .await
}

/// Rename one entry within a held directory without replacing a racing
/// creation. Used by managed checkouts and single-link proxy files.
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub fn rename_exclusive(
    root: &cap_std::fs::Dir,
    source: &str,
    dest: &std::ffi::OsStr,
) -> std::io::Result<()> {
    use std::os::unix::{ffi::OsStrExt, io::AsRawFd};
    // A raw *at call must not let either name escape the directory capability.
    for name in [std::ffi::OsStr::new(source), dest] {
        if Path::new(name).file_name() != Some(name) {
            return Err(std::io::ErrorKind::InvalidInput.into());
        }
    }
    let from = std::ffi::CString::new(source)?;
    let to = std::ffi::CString::new(dest.as_bytes())?;
    let fd = root.as_raw_fd();
    // SAFETY: both names are single NUL-terminated components relative to the held directory.
    let rc = unsafe {
        #[cfg(target_os = "macos")]
        {
            libc::renameatx_np(fd, from.as_ptr(), fd, to.as_ptr(), libc::RENAME_EXCL)
        }
        #[cfg(target_os = "linux")]
        {
            libc::renameat2(fd, from.as_ptr(), fd, to.as_ptr(), libc::RENAME_NOREPLACE)
        }
    };
    if rc == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

async fn checked_publication(
    path: &Path,
    contents: impl AsRef<[u8]> + Send + 'static,
    replace_existing: bool,
    mode: PublicationMode,
    verify: impl Fn(&Path) -> Result<()> + Send + 'static,
) -> Result<()> {
    let path = path.to_owned();
    tokio::task::spawn_blocking(move || {
        use cap_fs_ext::MetadataExt;
        use cap_std::fs::{Dir, OpenOptions};
        use std::io::Write;

        let parent = path.parent().context("missing output directory")?;
        #[cfg(unix)]
        let dir = Dir::from_std_file(std::fs::File::open(parent)?);
        #[cfg(windows)]
        let dir = Dir::open_ambient_dir(parent, cap_std::ambient_authority())?;
        let held = dir.dir_metadata()?;
        let recheck = |original: &Path| -> Result<()> {
            verify(original)?;
            let fresh =
                Dir::open_ambient_dir(parent, cap_std::ambient_authority())?.dir_metadata()?;
            anyhow::ensure!(
                (held.dev(), held.ino()) == (fresh.dev(), fresh.ino()),
                "output directory changed; retry"
            );
            Ok(())
        };
        recheck(&path)?;
        let temp = format!(".shine-write-{}", uuid::Uuid::new_v4());
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        let private = matches!(mode, PublicationMode::Private);
        #[cfg(unix)]
        let private_exact = matches!(mode, PublicationMode::PrivateExact(..));
        #[cfg(unix)]
        let sync_parent = match mode {
            PublicationMode::PrivateExact(_, sync) => sync,
            _ => std::fs::File::sync_all,
        };
        #[cfg(unix)]
        let private = private || private_exact;
        #[cfg(windows)]
        let preserve_security = matches!(
            mode,
            PublicationMode::PreserveSecurity(_) | PublicationMode::ExistingProfile
        );
        #[cfg(windows)]
        let private =
            private || preserve_security || matches!(mode, PublicationMode::LockedSealSource);
        let executable = matches!(mode, PublicationMode::Asset { executable: true });
        #[cfg(not(unix))]
        let _ = executable;
        #[cfg(unix)]
        let exact_permissions = match mode {
            PublicationMode::Exact(ref permissions) => Some(permissions.clone()),
            PublicationMode::PrivateExact(bits, _) => {
                use std::os::unix::fs::PermissionsExt;
                Some(std::fs::Permissions::from_mode(bits & 0o7777))
            }
            _ => None,
        };
        #[cfg(not(unix))]
        let exact_permissions: Option<std::fs::Permissions> = None;
        #[cfg(unix)]
        if private {
            cap_std::fs::OpenOptionsExt::mode(&mut options, 0o600);
        }
        let permissions = if let Some(permissions) = exact_permissions {
            Some(cap_std::fs::Permissions::from_std(permissions))
        } else if replace_existing && !private {
            match dir.symlink_metadata(path.file_name().context("missing output name")?) {
                Ok(meta) if meta.is_file() => Some(meta.permissions()),
                Ok(_) => None,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
                Err(error) => return Err(error.into()),
            }
        } else {
            None
        };
        #[cfg(unix)]
        if !private && let Some(mode) = &permissions {
            use cap_std::fs::PermissionsExt;
            cap_std::fs::OpenOptionsExt::mode(&mut options, mode.mode());
        }
        #[cfg(unix)]
        let mut file = dir.open_with(&temp, &options)?;
        #[cfg(windows)]
        let mut file = if preserve_security {
            cap_std::fs::File::from_std(windows_profile::stage_like(&path, &parent.join(&temp))?)
        } else {
            dir.open_with(&temp, &options)?
        };
        let staged = file.metadata()?;
        #[cfg(unix)]
        let permissions = if executable {
            use cap_std::fs::PermissionsExt;
            let mut mode = permissions.unwrap_or_else(|| staged.permissions());
            mode.set_mode(mode.mode() | 0o111);
            Some(mode)
        } else {
            permissions
        };
        let owns_temp = || -> Result<bool> {
            let current = dir.symlink_metadata(&temp)?;
            if !current.is_file() {
                return Ok(false);
            }
            #[cfg(windows)]
            let current = {
                use cap_fs_ext::{FollowSymlinks, OpenOptionsFollowExt};
                dir.open_with(
                    &temp,
                    OpenOptions::new().read(true).follow(FollowSymlinks::No),
                )?
                .metadata()?
            };
            Ok((current.dev(), current.ino()) == (staged.dev(), staged.ino()))
        };
        #[cfg(unix)]
        let after_publish = |error: std::io::Error| {
            let error = anyhow::Error::from(error);
            if private_exact {
                error.context(WritePublished)
            } else {
                error
            }
        };
        let result = (|| -> Result<()> {
            file.write_all(contents.as_ref())?;
            if let Some(mode) = permissions {
                file.set_permissions(mode)?;
            }
            file.sync_all()?;
            #[cfg(windows)]
            let seal_stage = if matches!(mode, PublicationMode::LockedSealSource) {
                Some(file)
            } else {
                // The protected staging handle does not share deletion with ReplaceFileW.
                if preserve_security {
                    drop(file);
                }
                None
            };
            recheck(&path)?;
            anyhow::ensure!(owns_temp()?, "staging file changed; retry");
            #[cfg(any(windows, test))]
            if let PublicationMode::PreserveSecurity(replace) = &mode {
                return proxy_replace::publish(&path, &parent.join(&temp), *replace, recheck);
            }
            #[cfg(windows)]
            if matches!(mode, PublicationMode::ExistingProfile) {
                return windows_profile::replace_profile(&path, &parent.join(&temp));
            }
            #[cfg(unix)]
            {
                let name = path.file_name().context("missing output name")?;
                if private_exact {
                    anyhow::ensure!(
                        file.metadata()?.nlink() == 1,
                        "proxy staging file has multiple links"
                    );
                }
                if replace_existing {
                    dir.rename(&temp, &dir, name)?;
                } else if private_exact {
                    // A link followed by unlink can strand both names on process
                    // exit. The next proxy reader must reject such an alias.
                    #[cfg(any(target_os = "macos", target_os = "linux"))]
                    rename_exclusive(&dir, &temp, name)?;
                    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
                    anyhow::bail!("exclusive proxy publication is unsupported on this platform");
                    #[cfg(all(test, any(target_os = "macos", target_os = "linux")))]
                    if std::env::var_os("SHINE_TEST_PROXY_FIRST_ENTRY").as_deref()
                        == Some(path.as_os_str())
                    {
                        std::process::exit(73);
                    }
                } else {
                    dir.hard_link(&temp, &dir, name)?;
                    dir.remove_file(&temp)?;
                }
            }
            #[cfg(windows)]
            if let Some(stage) = seal_stage {
                // MoveFileExW cannot replace the open source. Rust's rename
                // can use FileRenameInfoEx while the shared lock remains held.
                // Flush the same staged file again after the rename.
                std::fs::rename(parent.join(&temp), &path)?;
                return stage.sync_all().context(WritePublished);
            }
            #[cfg(windows)]
            replace_synced_blocking(&parent.join(&temp), &path, replace_existing)?;
            Ok(())
        })();
        #[cfg(any(windows, test))]
        if result
            .as_ref()
            .is_err_and(|e| e.is::<proxy_replace::RecoveryNeeded>())
        {
            return result;
        }
        if let Err(error) = result {
            if owns_temp().unwrap_or(false)
                && let Err(cleanup) = dir.remove_file(&temp)
                && cleanup.kind() != std::io::ErrorKind::NotFound
            {
                return Err(error.context(format!(
                    "could not remove staging file {:?}. Keep it private. {cleanup}",
                    parent.join(&temp)
                )));
            }
            return Err(error);
        }
        #[cfg(all(test, unix))]
        if let Some(root) = std::env::var_os("SHINE_TEST_RENDER_ROOT")
            && path == Path::new(&root).join("state/rendered/shell/demo/demo.sh")
        {
            use cap_std::fs::PermissionsExt;
            anyhow::bail!(
                "interrupted rendered publication, stage={:o}",
                staged.permissions().mode() & 0o777
            );
        }
        #[cfg(unix)]
        sync_parent(&dir.into_std_file()).map_err(after_publish)?;
        Ok(())
    })
    .await?
}

/// Durably publishes a private file without replacing any existing entry.
/// The temporary file is private before writing, and publication preserves its mode.
pub async fn atomic_write_private_new(path: &Path, contents: &[u8]) -> Result<()> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    tokio::fs::create_dir_all(parent)
        .await
        .with_context(|| format!("creating {}", parent.display()))?;
    let temp = parent.join(format!(".shine-write-{}", uuid::Uuid::new_v4()));

    if let Err(error) = write_private_temp(&temp, contents).await {
        let _ = tokio::fs::remove_file(&temp).await;
        return Err(error);
    }

    finalize_temp_new(&temp, path).await
}

#[cfg(unix)]
async fn write_private_temp(temp: &Path, contents: &[u8]) -> Result<()> {
    let mut file = tokio::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(temp)
        .await
        .with_context(|| format!("creating {}", temp.display()))?;
    file.write_all(contents)
        .await
        .with_context(|| format!("writing {}", temp.display()))?;
    file.sync_all()
        .await
        .with_context(|| format!("syncing {}", temp.display()))?;
    Ok(())
}

#[cfg(not(unix))]
async fn write_private_temp(temp: &Path, contents: &[u8]) -> Result<()> {
    write_temp(temp, contents, None).await
}

async fn write_temp(
    temp: &Path,
    contents: &[u8],
    permissions: Option<std::fs::Permissions>,
) -> Result<()> {
    let mut options = tokio::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    if let Some(permissions) = &permissions {
        use std::os::unix::fs::PermissionsExt;
        options.mode(permissions.mode() & 0o7777);
    }
    let mut file = options
        .open(temp)
        .await
        .with_context(|| format!("creating {}", temp.display()))?;
    if let Some(permissions) = permissions {
        file.set_permissions(permissions)
            .await
            .with_context(|| format!("setting permissions for {}", temp.display()))?;
    }
    file.write_all(contents)
        .await
        .with_context(|| format!("writing {}", temp.display()))?;
    file.sync_all()
        .await
        .with_context(|| format!("syncing {}", temp.display()))?;
    Ok(())
}

/// Renames `temp` over `dest`, for callers that already wrote/streamed their
/// own temp file (e.g. large-file copies) and only need the finalize step.
///
/// Rename replaces an existing file on both Unix and Windows. Never unlink
/// `dest` first: a failed replacement must retain the previous contents.
/// On failure, only `temp` is removed. A synchronization error after replacement
/// is reported even though the new destination may already be visible.
pub async fn finalize_temp(temp: &Path, dest: &Path) -> Result<()> {
    if let Err(error) = replace_synced(temp, dest, true).await {
        let _ = tokio::fs::remove_file(temp).await;
        return Err(error).with_context(|| format!("replacing {}", dest.display()));
    }
    Ok(())
}

/// Publishes a caller-prepared temporary file without replacing any existing entry.
/// The caller can set final permissions before publication. On failure, only the
/// temporary file is removed, including when another writer wins the destination.
pub async fn finalize_temp_new(temp: &Path, dest: &Path) -> Result<()> {
    if let Err(error) = replace_synced(temp, dest, false).await {
        let _ = tokio::fs::remove_file(temp).await;
        return Err(error).with_context(|| format!("publishing {}", dest.display()));
    }
    Ok(())
}

/// Publish an already synced temporary file. Callers retain responsibility for
/// identity-checked cleanup when publication fails.
pub async fn replace_synced(
    temp: &Path,
    dest: &Path,
    replace_existing: bool,
) -> std::io::Result<()> {
    let temp = temp.to_path_buf();
    let dest = dest.to_path_buf();
    tokio::task::spawn_blocking(move || replace_synced_blocking(&temp, &dest, replace_existing))
        .await
        .map_err(std::io::Error::other)?
}

pub(crate) fn replace_synced_blocking(
    temp: &Path,
    dest: &Path,
    replace_existing: bool,
) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        if replace_existing {
            std::fs::rename(temp, dest)?;
        } else {
            // Linking is atomic and fails if any destination entry exists.
            std::fs::hard_link(temp, dest)?;
            std::fs::remove_file(temp)?;
        }
        let parent = dest
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        std::fs::File::open(parent)?.sync_all()?;
        let source_parent = temp
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        if source_parent != parent {
            std::fs::File::open(source_parent)?.sync_all()?;
        }
        Ok(())
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn MoveFileExW(existing: *const u16, new: *const u16, flags: u32) -> i32;
        }
        let encode = |path: &Path| -> std::io::Result<Vec<u16>> {
            let mut value: Vec<u16> = path.as_os_str().encode_wide().collect();
            if value.contains(&0) {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    "path contains NUL",
                ));
            }
            value.push(0);
            Ok(value)
        };
        // std canonicalization supplies verbatim paths, retaining long-path support.
        let existing = encode(&std::fs::canonicalize(temp)?)?;
        let parent = dest
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        let name = dest.file_name().ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "destination has no filename",
            )
        })?;
        let new = encode(&std::fs::canonicalize(parent)?.join(name))?;
        const MOVEFILE_REPLACE_EXISTING: u32 = 0x1;
        const MOVEFILE_WRITE_THROUGH: u32 = 0x8;
        let flags = MOVEFILE_WRITE_THROUGH
            | if replace_existing {
                MOVEFILE_REPLACE_EXISTING
            } else {
                0
            };
        // Never unlink the destination; request completion of the move on disk.
        // SAFETY: both buffers are NUL-terminated and live for this call.
        if unsafe { MoveFileExW(existing.as_ptr(), new.as_ptr(), flags) } == 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(())
    }
}

/// Loads and parses a TOML file at `path`, or returns `T::default()` if it
/// doesn't exist yet. `what` is a human-readable label used in error
/// messages (e.g. `"app manifest"`).
pub async fn load_toml_or_default<T>(path: &Path, what: &str) -> Result<T>
where
    T: serde::de::DeserializeOwned + Default,
{
    match tokio::fs::read_to_string(path).await {
        Ok(content) => toml::from_str(&content).with_context(|| format!("failed to parse {what}")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(T::default()),
        Err(e) => Err(e).with_context(|| format!("failed to read {what}")),
    }
}

/// Serializes `value` as pretty TOML and atomically writes it to `path`.
/// `what` is a human-readable label used in error messages.
pub async fn save_toml_atomic<T: serde::Serialize>(
    value: &T,
    path: &Path,
    what: &str,
) -> Result<()> {
    let content =
        toml::to_string_pretty(value).with_context(|| format!("failed to serialize {what}"))?;
    atomic_write(path, content.as_bytes())
        .await
        .with_context(|| format!("failed to write {what}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[tokio::test]
    async fn exclusive_rename_accepts_only_sibling_names() {
        let root = make_temp_dir("shine-exclusive").await;
        let dir = cap_std::fs::Dir::open_ambient_dir(&root, cap_std::ambient_authority()).unwrap();
        for invalid in ["", ".", "..", "../other", "sub/item", "/root", "name/"] {
            for (from, to) in [(invalid, "dest"), ("stage", invalid)] {
                let error = rename_exclusive(&dir, from, to.as_ref()).unwrap_err();
                assert_eq!(error.kind(), std::io::ErrorKind::InvalidInput);
            }
        }
        std::fs::remove_dir(root).unwrap();
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[tokio::test]
    async fn f17_proxy_first_visible_entry_has_no_staging_alias() {
        use std::{fs, os::unix::fs::MetadataExt};
        const CHILD: &str = "SHINE_TEST_PROXY_FIRST_ENTRY";
        if let Some(path) = std::env::var_os(CHILD) {
            let path = Path::new(&path);
            assert_eq!(path, std::env::current_dir().unwrap().join("launcher"));
            write_private_checked(path, b"complete".to_vec(), false, Some(0o755), |_| Ok(()))
                .await
                .unwrap();
            panic!("missed first publication");
        }
        let dir = make_temp_dir("shine-first-entry")
            .await
            .canonicalize()
            .unwrap();
        let path = dir.join("launcher");
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "persist::tests::f17_proxy_first_visible_entry_has_no_staging_alias",
            ])
            .current_dir(&dir)
            .env(CHILD, &path)
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(73), "{out:?}");
        let metadata = fs::metadata(&path).unwrap();
        let count = fs::read_dir(&dir).unwrap().count();
        let bytes = fs::read(&path).unwrap();
        fs::remove_dir_all(dir).unwrap();
        assert_eq!(bytes, b"complete");
        assert_eq!(metadata.mode() & 0o777, 0o755);
        assert_eq!((metadata.nlink(), count), (1, 1));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn f17_proxy_refuses_a_concurrent_hard_link_to_the_stage() {
        use std::fs;
        let dir = make_temp_dir("shine-stage-alias").await;
        let path = dir.join("launcher");
        let alias = dir.join("independent");
        let sibling = alias.clone();
        let result = write_private_checked(
            &path,
            b"complete".to_vec(),
            false,
            Some(0o755),
            move |dest| {
                if let Some(stage) = fs::read_dir(dest.parent().unwrap())?.next() {
                    fs::hard_link(stage?.path(), &sibling)?;
                }
                Ok(())
            },
        )
        .await;
        let published = path.exists();
        let contents = fs::read(&alias).unwrap();
        let count = fs::read_dir(&dir).unwrap().count();
        fs::remove_dir_all(dir).unwrap();
        assert!(result.is_err() && !published, "{result:?}");
        assert_eq!(contents, b"complete");
        assert_eq!(count, 1);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn proxy_parent_sync_error_marks_real_publication() {
        let dir = std::env::temp_dir().join(format!("shine-sync-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join("config.toml");
        for (replace, bytes) in [(false, b"first"), (true, b"other")] {
            let mode = PublicationMode::PrivateExact(0o600, |_| {
                Err(std::io::Error::other("injected directory sync failure"))
            });
            let error = checked_publication(&path, bytes.to_vec(), replace, mode, |_| Ok(()))
                .await
                .unwrap_err();
            assert!(error.is::<WritePublished>(), "{error:#}");
            assert!(format!("{error:#}").contains("injected directory sync failure"));
            assert_eq!(std::fs::read(&path).unwrap(), bytes);
            assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn proxy_failed_stage_cleanup_reports_escaped_path_and_original_error() {
        use std::fs;
        #[cfg(unix)]
        use std::os::unix::fs::PermissionsExt;
        #[cfg(windows)]
        use std::os::windows::fs::OpenOptionsExt;

        #[cfg(unix)]
        // SAFETY: geteuid takes no arguments. Root can unlink despite directory permissions.
        if unsafe { libc::geteuid() } == 0 {
            return;
        }
        let mut dir = std::env::temp_dir().join(format!("shine-stage-{}", uuid::Uuid::new_v4()));
        dir.push(if cfg!(unix) {
            "path\nFORGED\t\u{1b}"
        } else {
            "locked"
        });
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        fs::write(&path, b"original").unwrap();
        #[cfg(windows)]
        let held = std::sync::Arc::new(std::sync::Mutex::new(None));
        #[cfg(windows)]
        let lock = held.clone();
        let error = write_private_checked(
            &path,
            b"PRIVATE_CANARY".to_vec(),
            true,
            Some(0o600),
            move |original| {
                let parent = original.parent().unwrap();
                for entry in fs::read_dir(parent)? {
                    let entry = entry?;
                    if entry
                        .file_name()
                        .to_string_lossy()
                        .starts_with(".shine-write-")
                    {
                        #[cfg(unix)]
                        fs::set_permissions(parent, fs::Permissions::from_mode(0o500))?;
                        #[cfg(windows)]
                        {
                            use windows_sys::Win32::Storage::FileSystem::{
                                FILE_SHARE_READ, FILE_SHARE_WRITE,
                            };
                            let file = fs::OpenOptions::new()
                                .read(true)
                                .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
                                .open(entry.path())?;
                            *lock.lock().unwrap() = Some(file);
                        }
                        anyhow::bail!("injected precondition failure");
                    }
                }
                Ok(())
            },
        )
        .await
        .unwrap_err();
        #[cfg(windows)]
        drop(held);
        #[cfg(unix)]
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).unwrap();
        let stage = fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().path())
            .find(|p| p != &path)
            .unwrap();
        assert_eq!(fs::read(&stage).unwrap(), b"PRIVATE_CANARY");
        assert_eq!(fs::read(&path).unwrap(), b"original");
        fs::remove_dir_all(dir.parent().unwrap()).unwrap();
        let report = format!("{error:#}");
        assert!(!error.is::<WritePublished>());
        assert!(
            report.contains("injected precondition failure"),
            "{report:?}"
        );
        assert!(
            !report.contains("PRIVATE_CANARY") && !report.contains(['\n', '\r', '\t', '\u{1b}']),
            "{report:?}"
        );
        assert!(report.contains(&format!("{stage:?}")), "{report:?}");
    }

    #[tokio::test]
    async fn proxy_private_replacement_cleans_only_its_stage_on_conflict() {
        use std::fs;
        let dir =
            std::env::temp_dir().join(format!("shine-proxy-replace-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&dir).unwrap();
        let path = dir.join("config.toml");
        fs::write(&path, b"reviewed").unwrap();
        let destination = path.clone();
        let error = write_private_checked(&path, b"ours".to_vec(), true, Some(0o600), move |_| {
            if fs::read_dir(destination.parent().unwrap())?.count() > 1 {
                fs::write(&destination, b"concurrent")?;
                anyhow::bail!("changed during staging");
            }
            Ok(())
        })
        .await
        .unwrap_err();
        assert!(!error.is::<WritePublished>());
        assert_eq!(fs::read(&path).unwrap(), b"concurrent");
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
        fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn proxy_private_publication_rechecks_after_staging_and_preserves_new_entries() {
        use std::fs;
        let dir =
            std::env::temp_dir().join(format!("shine-proxy-publish-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&dir).unwrap();
        let path = dir.join("launcher");
        let destination = path.clone();
        let error = write_private_checked(&path, b"ours".to_vec(), false, Some(0o755), move |_| {
            if fs::read_dir(destination.parent().unwrap())?.count() != 0 {
                fs::write(&destination, b"independent")?;
            }
            Ok(())
        })
        .await
        .unwrap_err();
        assert!(!error.is::<WritePublished>());
        assert_eq!(fs::read(&path).unwrap(), b"independent");
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
        fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn checked_private_write_does_not_publish_through_a_replaced_directory() {
        use std::fs;
        let root = std::env::temp_dir().join(format!("shine-publish-{}", uuid::Uuid::new_v4()));
        let output = root.join("out");
        let original = root.join("original");
        let mirror = root.join("overlay");
        fs::create_dir_all(&output).unwrap();
        fs::create_dir(&mirror).unwrap();
        let path = output.join("config.toml");
        fs::write(&path, "previous").unwrap();
        let dir = root.clone();
        let result = write_checked(&path, b"new".to_vec(), true, true, move || {
            let out = dir.join("out");
            if fs::read_dir(&out)?.count() == 2 {
                fs::rename(&out, dir.join("original"))?;
                std::os::unix::fs::symlink(dir.join("overlay"), &out)?;
            }
            Ok(())
        })
        .await;
        assert!(
            result
                .unwrap_err()
                .to_string()
                .contains("directory changed")
        );
        assert_eq!(fs::read(original.join("config.toml")).unwrap(), b"previous");
        assert_eq!(fs::read_dir(original).unwrap().count(), 1);
        assert_eq!(fs::read_dir(mirror).unwrap().count(), 0);
        fs::remove_dir_all(root).unwrap();
    }

    async fn assert_create_only_publication(
        path: &Path,
        publish: impl AsyncFn(&Path, &[u8]) -> Result<()>,
    ) {
        let (first, second) = tokio::join!(publish(path, b"first"), publish(path, b"second"));
        let (expected, error) = match (first, second) {
            (Ok(()), Err(error)) => (b"first".as_slice(), error),
            (Err(error), Ok(())) => (b"second".as_slice(), error),
            result => panic!("exactly one publication must succeed: {result:?}"),
        };
        assert_eq!(
            error.downcast_ref::<std::io::Error>().unwrap().kind(),
            std::io::ErrorKind::AlreadyExists
        );
        assert_eq!(tokio::fs::read(path).await.unwrap(), expected);
        assert!(publish(path, b"replacement").await.is_err());
        assert_eq!(tokio::fs::read(path).await.unwrap(), expected);
        assert_eq!(
            std::fs::read_dir(path.parent().unwrap()).unwrap().count(),
            1
        );
    }

    #[cfg(unix)]
    async fn assert_owner_only(path: &Path) {
        use std::os::unix::fs::PermissionsExt;
        let mode = tokio::fs::metadata(path)
            .await
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn profile_replacement_inherits_restrictive_rollback_permissions_on_publication() {
        let root = make_temp_dir("shine-sys-profile-mode").await;
        let backup = root.join("rollback");
        let destination = root.join("profile");
        atomic_write_private(&backup, b"original").await.unwrap();
        replace_profile_like(&destination, b"restored", &backup)
            .await
            .unwrap();
        assert_owner_only(&destination).await;
        assert_eq!(tokio::fs::read(&destination).await.unwrap(), b"restored");
        tokio::fs::remove_dir_all(root).await.unwrap();
    }

    #[tokio::test]
    async fn atomic_write_private_new_preserves_the_concurrent_winner_and_cleans_staging() {
        let root = make_temp_dir("shine-private-new").await;
        let path = root.join("nested/secret.env");
        assert_create_only_publication(&path, atomic_write_private_new).await;
        #[cfg(unix)]
        assert_owner_only(&path).await;
        // Publication failure for a directory also removes only the staged file.
        assert!(
            atomic_write_private_new(path.parent().unwrap(), b"secret")
                .await
                .is_err()
        );
        assert_eq!(std::fs::read_dir(&root).unwrap().count(), 1);
        tokio::fs::remove_dir_all(root).await.unwrap();
    }

    #[tokio::test]
    async fn stage36_rendered_publication_preserves_concurrent_winner_and_mirror() {
        let root = make_temp_dir("shine-rendered-new").await;
        let path = root.join("rendered/shell/demo/file");
        assert_create_only_publication(&path, async |path, bytes| {
            publish_rendered(
                OutputPath::new(&root, path)?,
                bytes,
                cfg!(unix).then_some(0o600),
                false,
            )
            .await
        })
        .await;
        #[cfg(unix)]
        assert_owner_only(&path).await;
        assert!(OutputPath::new(&root, &root.join("overlay/demo/file")).is_err());
        assert!(!root.join("overlay").exists());
        tokio::fs::remove_dir_all(root).await.unwrap();
    }

    #[tokio::test]
    async fn atomic_write_new_never_replaces_a_concurrent_or_existing_file() {
        let root = std::env::temp_dir().join(format!("shine-new-write-{}", uuid::Uuid::new_v4()));
        let path = root.join("nested/output");
        assert_create_only_publication(&path, atomic_write_new).await;
        tokio::fs::remove_dir_all(root).await.unwrap();
    }

    async fn make_temp_dir(label: &str) -> std::path::PathBuf {
        let path = std::env::temp_dir().join(format!("{label}-{}", uuid::Uuid::new_v4()));
        tokio::fs::create_dir_all(&path).await.unwrap();
        path
    }

    #[tokio::test]
    async fn atomic_write_relative_file_syncs_the_current_directory() {
        const CHILD: &str = "SHINE_TEST_RELATIVE_PERSIST_CHILD";
        if std::env::var_os(CHILD).is_some() {
            atomic_write(Path::new("receipt.toml"), b"committed")
                .await
                .unwrap();
            assert_eq!(tokio::fs::read("receipt.toml").await.unwrap(), b"committed");
            return;
        }
        let dir = make_temp_dir("shine-relative-persist").await;
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "persist::tests::atomic_write_relative_file_syncs_the_current_directory",
                "--nocapture",
            ])
            .env(CHILD, "1")
            .current_dir(&dir)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{} {}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        tokio::fs::remove_dir_all(dir).await.unwrap();
    }

    #[tokio::test]
    async fn atomic_write_creates_parents_and_replaces_contents_without_leaving_temp_files() {
        let dir = make_temp_dir("shine-persist").await;
        let parent = dir.join("nested/deep");
        let path = parent.join("file.txt");
        for contents in [b"old".as_slice(), b"new"] {
            atomic_write(&path, contents).await.unwrap();
            assert_eq!(tokio::fs::read(&path).await.unwrap(), contents);
            assert_eq!(std::fs::read_dir(&parent).unwrap().count(), 1);
        }
        tokio::fs::remove_dir_all(&dir).await.unwrap();
    }

    #[tokio::test]
    async fn finalize_temp_removes_temp_on_rename_failure() {
        let dir = make_temp_dir("shine-persist").await;
        let temp = dir.join(".shine-write-test");
        tokio::fs::write(&temp, b"content").await.unwrap();
        // A destination inside a nonexistent directory makes rename fail.
        let dest = dir.join("missing-dir").join("dest.txt");

        let result = finalize_temp(&temp, &dest).await;

        assert!(result.is_err());
        assert!(!temp.exists(), "temp file should be cleaned up on failure");
        tokio::fs::remove_dir_all(&dir).await.unwrap();
    }

    #[tokio::test]
    async fn failed_replacement_preserves_existing_destination() {
        let dir = make_temp_dir("shine-persist-failure").await;
        let dest = dir.join("config.toml");
        tokio::fs::write(&dest, b"retained configuration")
            .await
            .unwrap();
        // A missing staged file forces rename to fail even with a writable
        // destination. In particular, Windows must not unlink dest beforehand.
        assert!(
            finalize_temp(&dir.join("missing-stage"), &dest)
                .await
                .is_err()
        );
        assert_eq!(
            tokio::fs::read(&dest).await.unwrap(),
            b"retained configuration"
        );
        tokio::fs::remove_dir_all(dir).await.unwrap();
    }

    #[derive(Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
    struct SampleToml {
        #[serde(default)]
        name: String,
        #[serde(default)]
        count: u32,
    }

    #[tokio::test]
    async fn missing_toml_defaults_and_saved_values_round_trip() {
        let dir = make_temp_dir("shine-persist").await;
        let path = dir.join("sample.toml");
        let missing: SampleToml = load_toml_or_default(&path, "sample").await.unwrap();
        assert_eq!(missing, SampleToml::default());
        let nested = dir.join("nested/sample.toml");
        save_toml_atomic(&missing, &nested, "sample").await.unwrap();
        assert!(nested.is_file());

        let value = SampleToml {
            name: "hi".to_string(),
            count: 3,
        };

        save_toml_atomic(&value, &path, "sample").await.unwrap();
        let loaded: SampleToml = load_toml_or_default(&path, "sample").await.unwrap();

        assert_eq!(loaded, value);
        tokio::fs::remove_dir_all(&dir).await.unwrap();
    }
}
