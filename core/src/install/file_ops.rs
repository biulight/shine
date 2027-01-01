use super::manifest::{AppEntry, hash_content};
use crate::runtime::{FileKind, FileSystemHost, FileSystemObservationHost, HostError};
use anyhow::Result;
use std::path::{Path, PathBuf};

#[derive(Debug)]
pub enum InstallOutcome {
    Installed { hash: u64 },
    AlreadyManaged,
    BackedUpAndInstalled { backup: PathBuf, hash: u64 },
    DryRun,
}

#[derive(Debug)]
pub enum UninstallOutcome {
    Removed,
    RestoredBackup { backup: PathBuf },
    ForceRemoved,
    ForceRestoredBackup { backup: PathBuf },
    NotFound,
    UserModified,
    DryRun,
}

pub async fn install_bytes_with_host<H: FileSystemHost>(
    host: &H,
    content: &[u8],
    destination: &Path,
    is_managed: bool,
    dry_run: bool,
    force: bool,
) -> Result<InstallOutcome> {
    if dry_run {
        return Ok(InstallOutcome::DryRun);
    }
    if let Some(parent) = destination.parent() {
        host.create_dir_all(parent)
            .await
            .map_err(|error| host_context(error, "failed to create directory"))?;
    }

    let hash = hash_content(content);
    if path_exists(host, destination).await? {
        if is_managed {
            let existing = host
                .read(destination)
                .await
                .map_err(|e| host_context(e, "failed to read managed destination"))?;
            if !force && hash_content(&existing) == hash {
                return Ok(InstallOutcome::AlreadyManaged);
            }
            host.check_file_links(destination)
                .map_err(|e| host_context(e, "checking managed file links"))?;
            host.replace_profile_like(destination, content, destination)
                .await
                .map_err(|error| host_context(error, "failed to overwrite"))?;
            return Ok(InstallOutcome::Installed { hash });
        }

        let backup = backup_path(destination);
        if path_exists(host, &backup).await? {
            anyhow::bail!(
                "refusing to replace existing managed backup {}",
                backup.display()
            );
        }
        host.rename(destination, &backup)
            .await
            .map_err(|error| host_context(error, "failed to back up destination"))?;
        host.write(destination, content)
            .await
            .map_err(|error| host_context(error, "failed to install destination"))?;
        return Ok(InstallOutcome::BackedUpAndInstalled { backup, hash });
    }

    host.write(destination, content)
        .await
        .map_err(|error| host_context(error, "failed to install destination"))?;
    Ok(InstallOutcome::Installed { hash })
}

/// Restore-only removal has no journal action. Keep both paths claimed until
/// the reviewed removal can exchange a regular managed file for its backup.
pub(crate) async fn backup_restore_conflict(
    host: &impl FileSystemObservationHost,
    entry: &AppEntry,
) -> Result<Option<&'static str>> {
    let Some(backup) = &entry.backup else {
        return Ok(None);
    };
    for path in [&entry.destination, backup] {
        match host.metadata(path).await {
            Ok(meta) if meta.kind == FileKind::File => {}
            Ok(_) => return Ok(Some("app_backup_restore_unavailable")),
            Err(error) if error.is_not_found() => {
                return Ok(Some("app_backup_restore_unavailable"));
            }
            Err(error) => return Err(error.into_anyhow("inspecting backup restoration paths")),
        }
    }
    Ok(None)
}

pub async fn uninstall_entry_with_host<H: FileSystemHost>(
    host: &H,
    entry: &AppEntry,
    dry_run: bool,
    force: bool,
) -> Result<UninstallOutcome> {
    if dry_run {
        return Ok(UninstallOutcome::DryRun);
    }
    if let Some(code) = backup_restore_conflict(host, entry).await? {
        anyhow::bail!("cannot restore the recorded backup ({code})");
    }
    if entry.backup.is_none() && !path_exists(host, &entry.destination).await? {
        return Ok(UninstallOutcome::NotFound);
    }

    let current = host
        .read(&entry.destination)
        .await
        .map_err(|error| host_context(error, "reading managed resource"))?;
    let user_modified = hash_content(&current) != entry.content_hash;
    if user_modified && !force {
        return Ok(UninstallOutcome::UserModified);
    }

    if let Some(backup) = &entry.backup {
        host.rename(backup, &entry.destination)
            .await
            .map_err(|error| host_context(error, "restoring managed backup"))?;
        return Ok(if user_modified {
            UninstallOutcome::ForceRestoredBackup {
                backup: backup.clone(),
            }
        } else {
            UninstallOutcome::RestoredBackup {
                backup: backup.clone(),
            }
        });
    }

    host.remove_file(&entry.destination)
        .await
        .map_err(|error| host_context(error, "removing managed resource"))?;
    Ok(if user_modified {
        UninstallOutcome::ForceRemoved
    } else {
        UninstallOutcome::Removed
    })
}

async fn path_exists(host: &impl FileSystemHost, path: &Path) -> Result<bool> {
    match host.metadata(path).await {
        Ok(_) => Ok(true),
        Err(error) if error.is_not_found() => Ok(false),
        Err(error) => Err(error.into_anyhow("inspecting managed resource")),
    }
}

fn host_context(error: HostError, context: &'static str) -> anyhow::Error {
    error.into_anyhow(context).context(context)
}

pub fn backup_path(dest: &Path) -> PathBuf {
    let name = dest
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("file");
    dest.with_file_name(format!("{name}.shine.bak"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::install::AppInstallStrategy;
    use crate::runtime::{FileSystemObservationHost, HostOperation, InMemoryHost};

    fn entry(destination: &str, bytes: &[u8]) -> AppEntry {
        AppEntry {
            source: "app/test/file".to_string(),
            destination: PathBuf::from(destination),
            backup: None,
            content_hash: hash_content(bytes),
            install_strategy: AppInstallStrategy::Copy,
            uses_env: false,
            requires_admin: false,
        }
    }

    #[tokio::test]
    async fn in_memory_install_noop_update_and_uninstall_chain() {
        let host = InMemoryHost::new();
        let destination = Path::new("/home/test/config");
        let installed = install_bytes_with_host(&host, b"one", destination, false, false, false)
            .await
            .unwrap();
        assert!(matches!(installed, InstallOutcome::Installed { .. }));

        let unchanged = install_bytes_with_host(&host, b"one", destination, true, false, false)
            .await
            .unwrap();
        assert!(matches!(unchanged, InstallOutcome::AlreadyManaged));

        let removed =
            uninstall_entry_with_host(&host, &entry("/home/test/config", b"one"), false, false)
                .await
                .unwrap();
        assert!(matches!(removed, UninstallOutcome::Removed));
        assert!(host.operations().iter().any(|operation| matches!(
            operation,
            HostOperation::Remove(path) if path == destination
        )));
    }

    #[tokio::test]
    async fn in_memory_uninstall_preserves_user_modification() {
        let host = InMemoryHost::new();
        host.put_file("/home/test/config", b"changed".to_vec());
        let outcome =
            uninstall_entry_with_host(&host, &entry("/home/test/config", b"managed"), false, false)
                .await
                .unwrap();
        assert!(matches!(outcome, UninstallOutcome::UserModified));
        assert_eq!(
            host.read(Path::new("/home/test/config")).await.unwrap(),
            b"changed"
        );
    }

    #[tokio::test]
    async fn in_memory_install_preserves_an_existing_backup() {
        let host = InMemoryHost::new();
        let destination = Path::new("/home/test/config");
        let backup = backup_path(destination);
        host.put_file(destination, b"user-original".to_vec());
        host.put_file(&backup, b"older-backup".to_vec());

        let error = install_bytes_with_host(&host, b"managed", destination, false, false, false)
            .await
            .unwrap_err();

        assert!(error.to_string().contains("existing managed backup"));
        assert_eq!(host.read(destination).await.unwrap(), b"user-original");
        assert_eq!(host.read(&backup).await.unwrap(), b"older-backup");
    }
}
