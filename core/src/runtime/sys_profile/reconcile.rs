//! File publication and cleanup for prepared Sys profile updates.
use super::*;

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
    host.check_file_links(path)
        .map_err(|e| e.into_anyhow("unsafe Sys file links"))?;
    let bytes = host
        .read(path)
        .await
        .map_err(|error| error.into_anyhow("reading sys profile before replacement"))?;
    Ok((Some(bytes), metadata.unix_mode))
}
