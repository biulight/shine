//! Directory-entry ownership shared by App and managed Sys lifecycles.
use super::{CoreRuntime, FileSystemObservationHost};
use crate::action::{ActionKindV1, managed_file_rollback_path};
use anyhow::Result;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

// Resolve the parent, not the final entry: a rename acts on the directory entry.
// Absent directories can still be reserved by a receipt or by another selected item.
pub(super) async fn claim_key(
    host: &impl FileSystemObservationHost,
    path: &Path,
) -> Result<PathBuf> {
    for parent in path.ancestors().skip(1) {
        match host.canonicalize(parent).await {
            Ok(directory) => {
                return Ok(crate::install::manifest::claim_key(
                    &directory.join(path.strip_prefix(parent)?),
                ));
            }
            Err(error) if error.is_not_found() => continue,
            Err(error) => return Err(error.into_anyhow("resolving managed file claim")),
        }
    }
    Ok(crate::install::manifest::claim_key(path))
}

pub(super) fn managed_paths(destination: &Path, backup: Option<&Path>) -> Vec<PathBuf> {
    let mut paths = vec![
        destination.to_owned(),
        managed_file_rollback_path(destination),
    ];
    paths.extend(backup.map(Path::to_owned));
    paths
}

// Ordinary receipt rules decide whether the same spelling may be reused (e.g. stale
// ownership transfer). A distinct spelling of the same entry cannot use that exception.
#[derive(Default)]
pub(super) struct AppPathAliases(BTreeMap<PathBuf, BTreeSet<PathBuf>>);

impl AppPathAliases {
    // Only equal entry names can alias via their parents. Keep unrelated receipt paths
    // observation-free, including receipts on currently unavailable filesystems.
    fn spellings(&mut self, path: &Path) -> &mut BTreeSet<PathBuf> {
        let name = Path::new(path.file_name().unwrap_or_default());
        self.0
            .entry(crate::install::manifest::claim_key(name))
            .or_default()
    }

    pub(super) fn record(&mut self, path: PathBuf) {
        self.spellings(&path).insert(path);
    }

    pub(super) fn recorded(manifest: &crate::install::AppManifest) -> Self {
        let mut aliases = Self::default();
        for entry in &manifest.entries {
            for path in managed_paths(&entry.destination, entry.backup.as_deref()) {
                aliases.record(path);
            }
        }
        aliases
    }

    pub(super) async fn overlaps(
        &mut self,
        host: &impl FileSystemObservationHost,
        paths: &[PathBuf],
    ) -> Result<bool> {
        for path in paths {
            let spellings = self.spellings(path);
            let lexical = crate::install::manifest::claim_key(path);
            let mut others = spellings
                .iter()
                .filter(|other| crate::install::manifest::claim_key(other) != lexical)
                .peekable();
            if others.peek().is_some() {
                let key = claim_key(host, path).await?;
                for other in others {
                    if claim_key(host, other).await? == key {
                        return Ok(true);
                    }
                }
            }
            spellings.insert(path.clone());
        }
        Ok(false)
    }
}

#[derive(Default)]
pub(super) struct FileClaims(BTreeSet<PathBuf>);

impl FileClaims {
    pub(super) async fn from_paths(
        host: &impl FileSystemObservationHost,
        paths: Vec<PathBuf>,
    ) -> Result<Self> {
        let mut keys = BTreeSet::new();
        for path in paths {
            keys.insert(claim_key(host, &path).await?);
        }
        Ok(Self(keys))
    }

    pub(super) fn contains_key(&self, key: &Path) -> bool {
        self.0.contains(key)
    }
    pub(super) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
    pub(super) async fn overlaps(
        &self,
        host: &impl FileSystemObservationHost,
        paths: &[PathBuf],
    ) -> Result<bool> {
        if !self.is_empty() {
            for path in paths {
                if self.contains_key(&claim_key(host, path).await?) {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }
}

pub(super) fn app_action_paths(kind: &ActionKindV1) -> Vec<PathBuf> {
    use ActionKindV1::*;
    match kind {
        CreateManagedFile { destination, .. }
        | RemoveManagedFile { destination, .. }
        | MergeManagedJson { destination, .. }
        | RemoveManagedJson { destination, .. } => managed_paths(destination, None),
        CreateManagedFileWithBackup {
            destination,
            backup,
            ..
        }
        | RemoveManagedFileWithBackup {
            destination,
            backup,
            ..
        } => managed_paths(destination, Some(backup)),
        UpdateManagedFile {
            destination,
            previous_backup,
            ..
        } => managed_paths(destination, previous_backup.as_deref()),
        ForceRemoveManagedFile {
            destination,
            persistent_backup,
            ..
        } => managed_paths(
            destination,
            persistent_backup.as_ref().map(|b| b.path.as_path()),
        ),
        RelocateManagedFile {
            previous_destination,
            desired_destination,
            previous_backup,
            ..
        } => {
            let mut paths = managed_paths(
                previous_destination,
                previous_backup.as_ref().map(|b| b.path.as_path()),
            );
            paths.extend(managed_paths(desired_destination, None));
            paths
        }
        RelocateManagedJson {
            previous_destination,
            desired_destination,
            ..
        } => {
            let mut paths = managed_paths(previous_destination, None);
            paths.extend(managed_paths(desired_destination, None));
            paths
        }
        _ => Vec::new(),
    }
}

impl<H: FileSystemObservationHost> CoreRuntime<H> {
    pub(super) async fn app_file_claims(&self) -> Result<FileClaims> {
        let manifest =
            crate::install::AppManifest::load(self.host(), &self.context().shine_dir).await?;
        let mut paths = self.pending_app_file_paths().await?;
        for entry in manifest.entries {
            paths.extend(managed_paths(&entry.destination, entry.backup.as_deref()));
        }
        for entry in self.observed_secret_store().await?.entries {
            paths.push(super::secret_files::managed::rollback_path(&entry.target));
            paths.push(entry.target);
        }
        paths.extend(self.pending_secret_file_paths().await?);
        FileClaims::from_paths(self.host(), paths).await
    }

    pub(super) async fn sys_managed_file_claims(&self) -> Result<FileClaims> {
        let manifest = self.inspect_sys_run_manifest().await?;
        let mut paths = self.pending_sys_file_paths().await?;
        for receipt in manifest.entries.iter().filter_map(|e| e.receipt.as_ref()) {
            paths.extend(receipt.file_claim_paths());
        }
        FileClaims::from_paths(self.host(), paths).await
    }
}
