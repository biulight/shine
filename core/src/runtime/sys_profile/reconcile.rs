//! File publication and cleanup for prepared Sys profile updates.
use super::*;

// Artifacts can contain private user edits. Set security before copying any bytes.
pub(super) async fn write_profile_artifact(
    host: &impl FileSystemHost,
    path: &Path,
    content: &[u8],
    active_path: &Path,
) -> Result<()> {
    let previous = host
        .metadata(active_path)
        .await
        .map_err(|error| error.into_anyhow("reading sys profile permissions"))?;
    if previous.kind != crate::runtime::FileKind::File {
        bail!(
            "active sys profile is not a regular file: {}",
            active_path.display()
        );
    }
    let existing = match host.metadata(path).await {
        Ok(metadata) if metadata.kind == crate::runtime::FileKind::File => Some(metadata),
        Ok(_) => bail!(
            "sys profile artifact is not a regular file: {}",
            path.display()
        ),
        Err(error) if error.is_not_found() => None,
        Err(error) => return Err(error.into_anyhow("reading sys profile artifact permissions")),
    };
    if let Some(mode) = previous.unix_mode {
        if existing.is_none() {
            host.write_atomic(path, &[])
                .await
                .map_err(|error| error.into_anyhow("preparing sys profile artifact"))?;
        }
        let mode = existing
            .and_then(|metadata| metadata.unix_mode)
            .map_or(mode, |current| mode & current);
        host.set_mode(path, mode)
            .await
            .map_err(|error| error.into_anyhow("protecting sys profile artifact"))?;
    }
    host.replace_profile_like(path, content, active_path)
        .await
        .map_err(|error| error.into_anyhow("writing sys profile artifact"))
}

pub(in crate::runtime) fn validate_profile_input_kind(
    path: &Path,
    kind: Option<crate::runtime::FileKind>,
) -> Result<()> {
    anyhow::ensure!(
        kind.is_none_or(|kind| kind == crate::runtime::FileKind::File),
        "sys profile is not a regular file: {}",
        path.display()
    );
    Ok(())
}

pub(super) async fn read_optional_profile(
    host: &impl crate::runtime::FileSystemObservationHost,
    path: &Path,
) -> Result<Option<Vec<u8>>> {
    Ok(read_profile_with_mode(host, path).await?.0)
}

pub(super) async fn read_profile_with_mode(
    host: &impl crate::runtime::FileSystemObservationHost,
    path: &Path,
) -> Result<(Option<Vec<u8>>, Option<u32>)> {
    let metadata = match host.metadata(path).await {
        Ok(metadata) => metadata,
        Err(error) if error.is_not_found() => return Ok((None, None)),
        Err(error) => return Err(error.into_anyhow("observing sys profile before replacement")),
    };
    validate_profile_input_kind(path, Some(metadata.kind))?;
    let bytes = host
        .read(path)
        .await
        .map_err(|error| error.into_anyhow("reading sys profile before replacement"))?;
    Ok((Some(bytes), metadata.unix_mode))
}

pub(super) async fn write_if_changed(
    host: &impl FileSystemHost,
    path: &Path,
    content: &[u8],
) -> Result<bool> {
    let current = read_optional_profile(host, path).await?;
    if current.as_deref() == Some(content) {
        return Ok(false);
    }
    if current.is_some() {
        host.write_profile_like(path, content, path).await
    } else {
        host.write_atomic(path, content).await
    }
    .map_err(|error| error.into_anyhow("writing sys profile"))?;
    Ok(true)
}

pub(super) async fn remove_if_exists(host: &impl FileSystemHost, path: &Path) -> Result<bool> {
    match host.remove_file(path).await {
        Ok(()) => Ok(true),
        Err(error) if error.is_not_found() => Ok(false),
        Err(error) => Err(error.into_anyhow("removing sys profile artifact")),
    }
}

pub(super) fn profile_backup_path(active_path: &Path, ext: &str) -> PathBuf {
    active_path.with_extension(format!("{ext}.bak.{}", uuid::Uuid::new_v4().simple()))
}
