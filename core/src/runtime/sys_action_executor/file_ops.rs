//! Sys file ops; resource rules remain domain-owned.
use super::*;

pub(super) fn mode_matches(observed: Option<u32>, expected: Option<u32>) -> bool {
    expected.is_none() || observed == expected
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum FileState {
    Missing,
    Regular(u64, Option<u32>),
    Other,
}

impl ObservedFile {
    pub(super) fn identity(&self) -> FileState {
        match self {
            Self::Missing => FileState::Missing,
            Self::Regular(bytes, mode) => FileState::Regular(hash_content(bytes), *mode),
            Self::Other => FileState::Other,
        }
    }
}

/// Each row describes all paths after an atomic step. Rollback traverses the same rows
/// in reverse. After the durable commit marker only the last row and its cleanup are valid.
pub(super) async fn assess_file_steps<const N: usize>(
    host: &impl FileSystemObservationHost,
    paths: [Option<&Path>; N],
    steps: &[[FileState; N]],
    rollback_slot: Option<usize>,
    committed: bool,
) -> Result<SysRecoveryAssessment> {
    let mut actual = [FileState::Missing; N];
    for (slot, path) in actual.iter_mut().zip(paths) {
        if let Some(path) = path {
            *slot = observe_file(host, path).await?.identity();
        }
    }
    let matches = |expected: &[FileState; N]| {
        actual
            .iter()
            .zip(expected)
            .all(|(observed, expected)| match (observed, expected) {
                (
                    FileState::Regular(hash, mode),
                    FileState::Regular(expected_hash, expected_mode),
                ) => hash == expected_hash && mode_matches(*mode, *expected_mode),
                _ => observed == expected,
            })
    };
    if committed {
        let mut final_state = *steps.last().expect("file action has a final state");
        if matches(&final_state) {
            return Ok(SysRecoveryAssessment::Unchanged);
        }
        if let Some(index) = rollback_slot {
            final_state[index] = FileState::Missing;
            if matches(&final_state) {
                return Ok(SysRecoveryAssessment::Unchanged);
            }
        }
    } else if matches(&steps[0]) {
        return Ok(SysRecoveryAssessment::Unchanged);
    } else if steps[1..].iter().any(matches) {
        return Ok(SysRecoveryAssessment::Rollback);
    }
    Ok(SysRecoveryAssessment::Blocked)
}

#[derive(Debug)]
pub(super) enum ObservedFile {
    Missing,
    Regular(Vec<u8>, Option<u32>),
    Other,
}

pub(super) async fn observe_file(
    host: &impl FileSystemObservationHost,
    path: &Path,
) -> Result<ObservedFile> {
    match host.metadata(path).await {
        Ok(metadata) if metadata.kind == FileKind::File => {
            let bytes = host
                .read(path)
                .await
                .map_err(|error| error.into_anyhow("reading Sys transaction file"))?;
            Ok(ObservedFile::Regular(bytes, metadata.unix_mode))
        }
        Ok(_) => Ok(ObservedFile::Other),
        Err(error) if error.is_not_found() => Ok(ObservedFile::Missing),
        Err(error) => Err(error.into_anyhow("inspecting Sys transaction file")),
    }
}

pub(super) async fn file_hash(host: &impl FileSystemHost, path: &Path) -> Result<Option<u64>> {
    match host.read(path).await {
        Ok(bytes) => Ok(Some(hash_content(&bytes))),
        Err(error) if error.is_not_found() => Ok(None),
        Err(error) => Err(error.into_anyhow("reading Sys transaction file")),
    }
}

pub(super) async fn write_path(
    host: &(impl FileSystemHost + PrivilegedFileSystemHost),
    path: &Path,
    bytes: &[u8],
    privileged: bool,
) -> Result<()> {
    if privileged {
        host.write_privileged(path, bytes).await
    } else {
        host.write_atomic(path, bytes)
            .await
            .map_err(|error| error.into_anyhow("writing managed Sys file"))
    }
}

pub(super) async fn move_path(
    host: &(impl FileSystemHost + PrivilegedFileSystemHost),
    from: &Path,
    to: &Path,
    privileged: bool,
) -> Result<()> {
    if privileged {
        host.move_privileged(from, to).await
    } else {
        host.rename(from, to)
            .await
            .map_err(|error| error.into_anyhow("moving managed Sys file"))
    }
}

pub(super) async fn remove_path(
    host: &(impl FileSystemHost + PrivilegedFileSystemHost),
    path: &Path,
    privileged: bool,
) -> Result<()> {
    if privileged {
        host.remove_privileged(path).await
    } else {
        match host.remove_file(path).await {
            Ok(()) => Ok(()),
            Err(error) if error.is_not_found() => Ok(()),
            Err(error) => Err(error.into_anyhow("removing managed Sys file")),
        }
    }
}

pub(super) async fn remove_exact(
    host: &(impl FileSystemHost + PrivilegedFileSystemHost),
    path: &Path,
    expected_hash: u64,
    privileged: bool,
) -> Result<bool> {
    match file_hash(host, path).await? {
        None => Ok(false),
        Some(hash) if hash == expected_hash => {
            remove_path(host, path, privileged).await?;
            Ok(true)
        }
        Some(_) => bail!("Sys rollback material changed before cleanup; journal preserved"),
    }
}
