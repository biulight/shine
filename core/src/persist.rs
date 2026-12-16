//! Shared atomic-write primitives.
//!
//! Several modules (config, app/sys/task manifests, ssh transfer, workspace
//! env files, self-install) each hand-rolled their own "write to a temp file,
//! then rename over the destination" sequence. This module is the single
//! place that logic lives.

mod output;
pub use output::*;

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
    checked_publication(&path, bytes.to_vec(), replace, mode, move || {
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
            move || {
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
    checked_publication(path, contents, replace_existing, mode, verify).await
}

enum PublicationMode {
    Regular,
    Private,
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
        move || {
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

async fn checked_publication(
    path: &Path,
    contents: impl AsRef<[u8]> + Send + 'static,
    replace_existing: bool,
    mode: PublicationMode,
    verify: impl Fn() -> Result<()> + Send + 'static,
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
        let recheck = || -> Result<()> {
            verify()?;
            let fresh =
                Dir::open_ambient_dir(parent, cap_std::ambient_authority())?.dir_metadata()?;
            anyhow::ensure!(
                (held.dev(), held.ino()) == (fresh.dev(), fresh.ino()),
                "output directory changed; retry"
            );
            Ok(())
        };
        recheck()?;
        let temp = format!(".shine-write-{}", uuid::Uuid::new_v4());
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        let private = matches!(mode, PublicationMode::Private);
        let executable = matches!(mode, PublicationMode::Asset { executable: true });
        #[cfg(not(unix))]
        let _ = executable;
        #[cfg(unix)]
        let exact_permissions = match mode {
            PublicationMode::Exact(permissions) => Some(permissions),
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
        if let Some(mode) = &permissions {
            use cap_std::fs::PermissionsExt;
            cap_std::fs::OpenOptionsExt::mode(&mut options, mode.mode());
        }
        let mut file = dir.open_with(&temp, &options)?;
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
        let result = (|| -> Result<()> {
            file.write_all(contents.as_ref())?;
            if let Some(mode) = permissions {
                file.set_permissions(mode)?;
            }
            file.sync_all()?;
            recheck()?;
            anyhow::ensure!(owns_temp()?, "staging file changed; retry");
            #[cfg(unix)]
            {
                let name = path.file_name().context("missing output name")?;
                if replace_existing {
                    dir.rename(&temp, &dir, name)?;
                } else {
                    dir.hard_link(&temp, &dir, name)?;
                    dir.remove_file(&temp)?;
                }
            }
            #[cfg(windows)]
            replace_synced_blocking(&parent.join(&temp), &path, replace_existing)?;
            Ok(())
        })();
        if result.is_err() && owns_temp().unwrap_or(false) {
            let _ = dir.remove_file(&temp);
        }
        result?;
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
        dir.into_std_file().sync_all()?;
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
