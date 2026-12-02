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
    let resolved = match (path.parent(), path.file_name()) {
        (Some(parent), Some(name)) => directory_identity(host, parent).await?.join(name),
        _ => path.to_owned(),
    };
    Ok(crate::install::manifest::claim_key(&resolved))
}

pub(super) async fn directory_identity(
    host: &impl FileSystemObservationHost,
    path: &Path,
) -> Result<PathBuf> {
    for ancestor in path.ancestors() {
        match host.canonicalize(ancestor).await {
            Ok(dir) if ancestor == path => return Ok(dir),
            Ok(dir) => return Ok(dir.join(path.strip_prefix(ancestor)?)),
            Err(error) if error.is_not_found() => continue,
            Err(error) => return Err(error.into_anyhow("resolving managed file claim")),
        }
    }
    Ok(path.to_owned())
}

#[derive(Clone, Eq, Ord, PartialEq, PartialOrd)]
pub(super) enum AppClaim {
    File(PathBuf),
    Rollback(PathBuf),
}

impl AsRef<Path> for AppClaim {
    fn as_ref(&self) -> &Path {
        match self {
            Self::File(p) | Self::Rollback(p) => p,
        }
    }
}

pub(super) fn app_managed_paths(destination: &Path, backup: Option<&Path>) -> Vec<AppClaim> {
    let mut paths = vec![
        AppClaim::File(destination.to_owned()),
        AppClaim::Rollback(managed_file_rollback_path(destination)),
    ];
    paths.extend(backup.map(|p| AppClaim::File(p.to_owned())));
    paths
}

pub(super) fn managed_paths(destination: &Path, backup: Option<&Path>) -> Vec<PathBuf> {
    app_managed_paths(destination, backup)
        .into_iter()
        .map(AppClaim::into_path)
        .collect()
}

impl AppClaim {
    pub(super) fn into_path(self) -> PathBuf {
        match self {
            Self::File(p) | Self::Rollback(p) => p,
        }
    }

    pub(super) fn secret_paths(target: &Path) -> Vec<Self> {
        vec![
            Self::File(target.to_owned()),
            Self::Rollback(super::secret_files::managed::rollback_path(target)),
        ]
    }
}

#[derive(Default)]
pub(super) struct AppPathClaims(BTreeMap<PathBuf, BTreeSet<AppClaim>>);

impl AppPathClaims {
    pub(super) async fn cache_overlap(
        &self,
        host: &impl FileSystemObservationHost,
        files: &[PathBuf],
        purge_root: Option<&Path>,
    ) -> Result<bool> {
        if let Some(root) = purge_root {
            let spelling = crate::install::manifest::claim_key(root);
            let root = claim_key(host, root).await?;
            for claim in self.0.values().flatten() {
                if crate::install::manifest::claim_key(claim.as_ref()).starts_with(&spelling)
                    || claim_key(host, claim.as_ref()).await?.starts_with(&root)
                {
                    return Ok(true);
                }
            }
        }
        for file in files {
            let name = Path::new(file.file_name().unwrap_or_default());
            if let Some(claims) = self.0.get(&crate::install::manifest::claim_key(name)) {
                let key = claim_key(host, file).await?;
                for claim in claims {
                    if claim_key(host, claim.as_ref()).await? == key {
                        return Ok(true);
                    }
                }
            }
        }
        Ok(false)
    }

    // Only equal entry names can alias via their parents. Keep unrelated receipt paths
    // observation-free, including receipts on currently unavailable filesystems.
    fn spellings(&mut self, path: &Path) -> &mut BTreeSet<AppClaim> {
        let name = Path::new(path.file_name().unwrap_or_default());
        self.0
            .entry(crate::install::manifest::claim_key(name))
            .or_default()
    }

    pub(super) fn record(&mut self, claim: AppClaim) {
        self.spellings(claim.as_ref()).insert(claim);
    }

    pub(super) fn recorded(manifest: &crate::install::AppManifest) -> Self {
        let mut claims = Self::default();
        for entry in &manifest.entries {
            for claim in app_managed_paths(&entry.destination, entry.backup.as_deref()) {
                claims.record(claim);
            }
        }
        claims
    }

    pub(super) async fn conflict(
        &mut self,
        host: &impl FileSystemObservationHost,
        claims: &[AppClaim],
    ) -> Result<Option<&'static str>> {
        for claim in claims {
            let path = claim.as_ref();
            let spellings = self.spellings(path);
            let lexical = crate::install::manifest::claim_key(path);
            let mut physical = None;
            for other in spellings.iter() {
                if crate::install::manifest::claim_key(other.as_ref()) == lexical {
                    if matches!(claim, AppClaim::Rollback(_))
                        != matches!(other, AppClaim::Rollback(_))
                    {
                        return Ok(Some("app_rollback_ownership_conflict"));
                    }
                } else {
                    let key = match &physical {
                        Some(key) => key,
                        None => physical.insert(claim_key(host, path).await?),
                    };
                    if claim_key(host, other.as_ref()).await? == *key {
                        return Ok(Some("app_path_alias_conflict"));
                    }
                }
            }
            spellings.insert(claim.clone());
        }
        Ok(None)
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
            keys.insert(crate::install::manifest::claim_key(&path));
            keys.insert(claim_key(host, &path).await?);
        }
        Ok(Self(keys))
    }

    fn within(&self, root: &Path) -> bool {
        self.0.iter().any(|path| path.starts_with(root))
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
        paths: &[impl AsRef<Path>],
    ) -> Result<bool> {
        if !self.is_empty() {
            for path in paths {
                if self.contains_key(&claim_key(host, path.as_ref()).await?) {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }
}

pub(super) fn app_action_paths(kind: &ActionKindV1) -> Vec<AppClaim> {
    use ActionKindV1::*;
    match kind {
        CreateManagedFile { destination, .. }
        | RemoveManagedFile { destination, .. }
        | MergeManagedJson { destination, .. }
        | RemoveManagedJson { destination, .. } => app_managed_paths(destination, None),
        CreateManagedFileWithBackup {
            destination,
            backup,
            ..
        }
        | RemoveManagedFileWithBackup {
            destination,
            backup,
            ..
        } => app_managed_paths(destination, Some(backup)),
        UpdateManagedFile {
            destination,
            previous_backup,
            ..
        } => app_managed_paths(destination, previous_backup.as_deref()),
        ForceRemoveManagedFile {
            destination,
            persistent_backup,
            ..
        } => app_managed_paths(
            destination,
            persistent_backup.as_ref().map(|b| b.path.as_path()),
        ),
        RelocateManagedFile {
            previous_destination,
            desired_destination,
            previous_backup,
            ..
        } => {
            let mut paths = app_managed_paths(
                previous_destination,
                previous_backup.as_ref().map(|b| b.path.as_path()),
            );
            paths.extend(app_managed_paths(desired_destination, None));
            paths
        }
        RelocateManagedJson {
            previous_destination,
            desired_destination,
            ..
        } => {
            let mut paths = app_managed_paths(previous_destination, None);
            paths.extend(app_managed_paths(desired_destination, None));
            paths
        }
        _ => Vec::new(),
    }
}

impl<H: FileSystemObservationHost> CoreRuntime<H> {
    pub(super) async fn foreign_claims_for_app(&self) -> Result<ForeignFileClaims> {
        Ok(ForeignFileClaims {
            other: self.sys_managed_file_claims().await?,
            shell: self.pending_shell_file_claims().await?,
        })
    }

    pub(super) async fn foreign_claims_for_sys(&self) -> Result<ForeignFileClaims> {
        Ok(ForeignFileClaims {
            other: self.app_file_claims().await?,
            shell: self.pending_shell_file_claims().await?,
        })
    }

    // Only Sys profile reconciliation may publish these account-wide records.
    async fn reserve_profile_owners(&self, claims: &mut FileClaims) -> Result<()> {
        for os in super::sys_profile::PROFILE_OSES {
            claims
                .0
                .insert(claim_key(self.host(), &self.sys_profile_owner_path(os)).await?);
        }
        Ok(())
    }

    pub(super) async fn foreign_claims_for_managed_sys(&self) -> Result<ForeignFileClaims> {
        let mut claims = self.foreign_claims_for_sys().await?;
        self.reserve_profile_owners(&mut claims.other).await?;
        Ok(claims)
    }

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
        paths.extend(sys_receipt_paths(&manifest));
        let mut claims = FileClaims::from_paths(self.host(), paths).await?;
        self.reserve_profile_owners(&mut claims).await?;
        Ok(claims)
    }
}

fn sys_receipt_paths(manifest: &super::SysRunManifest) -> impl Iterator<Item = PathBuf> + '_ {
    manifest
        .entries
        .iter()
        .filter_map(|entry| entry.receipt.as_ref())
        .flat_map(|receipt| receipt.file_claim_paths())
}

#[derive(Default)]
pub(super) struct ForeignFileClaims {
    other: FileClaims,
    shell: FileClaims,
}
impl ForeignFileClaims {
    pub(super) async fn cache_conflict(
        &self,
        host: &impl FileSystemObservationHost,
        files: &[PathBuf],
        purge_root: Option<&Path>,
    ) -> Result<Option<&'static str>> {
        if let Some(root) = purge_root {
            let spelling = crate::install::manifest::claim_key(root);
            let root = claim_key(host, root).await?;
            if self.shell.within(&root) || self.shell.within(&spelling) {
                return Ok(Some("shell_profile_recovery_required"));
            }
            if self.other.within(&root) || self.other.within(&spelling) {
                return Ok(Some("app_sys_file_ownership_conflict"));
            }
        }
        self.conflict(host, files).await
    }
    pub(super) fn conflict_key(
        &self,
        key: &Path,
        other_code: &'static str,
    ) -> Option<&'static str> {
        if self.shell.contains_key(key) {
            Some("shell_profile_recovery_required")
        } else {
            self.other.contains_key(key).then_some(other_code)
        }
    }

    pub(super) async fn conflict(
        &self,
        host: &impl FileSystemObservationHost,
        paths: &[impl AsRef<Path>],
    ) -> Result<Option<&'static str>> {
        if !self.shell.is_empty() || !self.other.is_empty() {
            for path in paths {
                let key = claim_key(host, path.as_ref()).await?;
                if let Some(code) = self.conflict_key(&key, "app_sys_file_ownership_conflict") {
                    return Ok(Some(code));
                }
            }
        }
        Ok(None)
    }
}

pub(super) struct ProfileClaims {
    foreign: ForeignFileClaims,
    sys: FileClaims,
}

impl ProfileClaims {
    pub(super) async fn recorded<H: FileSystemObservationHost>(
        runtime: &CoreRuntime<H>,
        manifest: &super::SysRunManifest,
    ) -> Result<Self> {
        Ok(Self {
            foreign: runtime.foreign_claims_for_sys().await?,
            sys: FileClaims::from_paths(runtime.host(), sys_receipt_paths(manifest).collect())
                .await?,
        })
    }

    pub(super) fn is_empty(&self) -> bool {
        self.foreign.other.is_empty() && self.foreign.shell.is_empty() && self.sys.is_empty()
    }

    pub(super) async fn conflict(
        &self,
        host: &impl FileSystemObservationHost,
        paths: &[impl AsRef<Path>],
    ) -> Result<Option<&'static str>> {
        if let Some(reason) = self.foreign.conflict(host, paths).await? {
            Ok(Some(reason))
        } else if self.sys.overlaps(host, paths).await? {
            Ok(Some("sys_file_ownership_conflict"))
        } else {
            Ok(None)
        }
    }
}
