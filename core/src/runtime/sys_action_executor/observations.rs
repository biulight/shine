//! Sys observations; resource rules remain domain-owned.
use super::*;

#[derive(Default)]
pub(in crate::runtime) struct ReviewedSysFiles {
    paths: std::collections::BTreeMap<PathBuf, FileState>,
    dns: Vec<(SplitDnsRequest, Option<u64>)>,
}

impl ReviewedSysFiles {
    /// Use one observation for both the Plan digest and the eventual removal action.
    pub(in crate::runtime) async fn capture_regular(
        &mut self,
        host: &impl FileSystemObservationHost,
        path: &Path,
    ) -> Result<Option<(Vec<u8>, Option<u32>)>> {
        let observed = observe_file(host, path).await?;
        self.paths.insert(path.to_owned(), observed.identity());
        match observed {
            ObservedFile::Missing => Ok(None),
            ObservedFile::Regular(bytes, mode) => Ok(Some((bytes, mode))),
            ObservedFile::Other => {
                bail!("Expected a regular managed Sys file, refusing links or special files")
            }
        }
    }

    pub(in crate::runtime) fn regular(&self, path: &Path) -> Result<(u64, Option<u32>)> {
        match self.paths.get(path) {
            Some(FileState::Regular(hash, mode)) => Ok((*hash, *mode)),
            _ => bail!("Missing reviewed Sys file. Review removal again."),
        }
    }

    pub(super) fn present(&self, path: &Path) -> bool {
        matches!(self.paths.get(path), Some(FileState::Regular(..)))
    }

    pub(in crate::runtime) async fn recheck(
        &self,
        host: &(impl FileSystemObservationHost + SplitDnsObservationHost),
    ) -> Result<()> {
        for (request, expected) in &self.dns {
            let current = host.inspect_split_dns(request).await?;
            anyhow::ensure!(
                current.exists.then(|| hash_content(&current.content)) == *expected,
                crate::plan::PlanApprovalError::PlanChanged
            );
        }
        for path in self.paths.keys() {
            self.recheck_path(host, path).await?;
        }
        Ok(())
    }

    pub(super) async fn recheck_path(
        &self,
        host: &impl FileSystemObservationHost,
        path: &Path,
    ) -> Result<()> {
        let actual = observe_file(host, path).await?.identity();
        anyhow::ensure!(
            Some(&actual) == self.paths.get(path),
            crate::plan::PlanApprovalError::PlanChanged
        );
        Ok(())
    }
}

pub(super) async fn add_action_observations(
    host: &(impl FileSystemObservationHost + SplitDnsObservationHost),
    state: &mut crate::plan::SnapshotDigestBuilderV1,
    kind: &ActionKindV1,
) -> Result<ReviewedSysFiles> {
    let mut reviewed = ReviewedSysFiles::default();
    let mut paths = Vec::<PathBuf>::new();
    match SysAction::from_kind(kind)? {
        SysAction::CreateManagedFile { destination, .. } => paths.push(destination.clone()),
        SysAction::CreateManagedFileWithBackup {
            destination,
            backup,
            ..
        } => paths.extend([destination.clone(), backup.clone()]),
        SysAction::UpdateManagedFile {
            destination,
            rollback,
            ..
        }
        | SysAction::RemoveManagedFile {
            destination,
            rollback,
            ..
        } => paths.extend([destination.clone(), rollback.clone()]),
        SysAction::RemoveManagedFileWithBackup {
            destination,
            backup,
            rollback,
            ..
        } => paths.extend([destination.clone(), backup.clone(), rollback.clone()]),
        SysAction::RelocateManagedFile {
            previous_destination,
            previous_backup,
            previous_rollback,
            desired_destination,
            ..
        } => {
            paths.extend([
                previous_destination.clone(),
                previous_rollback.clone(),
                desired_destination.clone(),
            ]);
            if let Some(backup) = previous_backup {
                paths.push(backup.path.clone());
            }
        }
        SysAction::ReconcileSysSplitDns { previous, desired } => {
            for (index, dns) in previous.iter().chain(desired.iter()).enumerate() {
                let request = split_dns_request(dns);
                let current = host.inspect_split_dns(&request).await?;
                let digest = current.exists.then(|| hash_content(&current.content));
                state.add_observation(
                    format!("split-dns:{index}"),
                    match digest {
                        Some(hash) => format!("{}:{hash}", request.resource.display()),
                        None => format!("{}:missing", request.resource.display()),
                    },
                )?;
                reviewed.dns.push((request, digest));
            }
        }
        SysAction::ReconcileSysProfileBlocks { files, .. } => {
            for file in files {
                paths.extend([file.destination.clone(), file.rollback.clone()]);
            }
        }
    }
    for (index, path) in paths.iter().enumerate() {
        let identity = observe_file(host, path).await?.identity();
        reviewed.paths.insert(path.clone(), identity);
        let observation = match identity {
            FileState::Missing => "missing".to_string(),
            FileState::Regular(hash, mode) => format!("file:{hash}:{mode:?}"),
            FileState::Other => "other".to_string(),
        };
        state.add_observation(format!("path:{index}"), observation)?;
    }
    Ok(reviewed)
}
