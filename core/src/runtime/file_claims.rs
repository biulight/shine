//! Directory-entry ownership shared by App and managed Sys lifecycles.
use super::{CoreRuntime, FileSystemObservationHost};
use crate::action::{ActionKindV1, managed_file_rollback_path};
use anyhow::{Context, Result};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

pub(super) const SHELL_OUTPUT: &str = "rendered/shell";
pub(super) const SHELL_RESERVED: &str = "shell_output_reserved";
pub(super) const SHELL_RESERVED_MESSAGE: &str =
    "Shine's rendered/shell directory is reserved for Shell. Choose a different target path.";

pub(super) const STATE_RESERVED: &str = "shine_state_reserved";
pub(super) const STATE_RESERVED_MESSAGE: &str =
    "This path is reserved for Shine state. Choose a different target path.";

// Reserve these entries even before the first transaction creates them.
const STATE_ENTRIES: &[&str] = &[
    crate::install::manifest::MANIFEST_FILE,
    super::shell::SHELL_MANIFEST_FILE,
    super::sys::SYS_MANIFEST_FILE,
    super::action_executor::APP_OPERATION_JOURNAL_FILE,
    super::shell_action_executor::SHELL_OPERATION_JOURNAL_FILE,
    super::sys_action_executor::SYS_OPERATION_JOURNAL_FILE,
    super::secret_files::managed::STORE,
    super::secret_files::managed::JOURNAL,
    super::operation_lock::APP_LOCK,
    super::operation_lock::SHELL_LOCK,
    super::operation_lock::SYS_LOCK,
    "config.toml",
    "env.toml",
    ".config.toml.shine.lock",
    "shine.env.toml",
    ".shine.env.toml.shine.lock",
    "maintenance",
    "update-check.json",
    "app-secret-fingerprint.key",
    "proxy-manifest.toml",
    "proxy-lifecycle.lock",
    "self-installed.json",
    "self-install.lock",
    "trust.toml",
    "trust.lock",
    "tasks.toml",
    "tasks.lock",
    "ssh-secret-broker.toml",
    "ssh-secret-broker.lock",
    "sys-profile.lock",
];

pub(super) struct ReservedPaths {
    spelling: PathBuf,
    physical: PathBuf,
}

impl ReservedPaths {
    pub(super) async fn new(host: &impl FileSystemObservationHost, state: &Path) -> Result<Self> {
        use crate::install::manifest::claim_key as normalize;
        Ok(Self {
            spelling: normalize(state),
            physical: normalize(&directory_identity(host, state).await?),
        })
    }

    fn conflict(&self, path: &Path, key: &Path) -> Option<&'static str> {
        let spelling = crate::install::manifest::claim_key(path);
        for root in [&self.spelling, &self.physical] {
            for candidate in [spelling.as_path(), key] {
                if root.starts_with(candidate) {
                    return Some(STATE_RESERVED);
                }
                let Ok(relative) = candidate.strip_prefix(root) else {
                    continue;
                };
                if relative.starts_with(SHELL_OUTPUT)
                    || Path::new(SHELL_OUTPUT).starts_with(relative)
                {
                    return Some(SHELL_RESERVED);
                }
                if relative
                    .iter()
                    .next()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| STATE_ENTRIES.contains(&name))
                {
                    return Some(STATE_RESERVED);
                }
            }
        }
        None
    }

    pub(super) async fn exclude(
        &self,
        host: &impl FileSystemObservationHost,
        paths: &[impl AsRef<Path>],
    ) -> Result<()> {
        for path in paths {
            let path = path.as_ref();
            if let Some(code) = self.conflict(path, &claim_key(host, path).await?) {
                anyhow::bail!(
                    "{}",
                    if code == SHELL_RESERVED {
                        SHELL_RESERVED_MESSAGE
                    } else {
                        STATE_RESERVED_MESSAGE
                    }
                );
            }
        }
        Ok(())
    }
}

// Resolve the parent, not the final entry: a rename acts on the directory entry.
// Absent directories can still be reserved by a receipt or by another selected item.
pub(super) async fn claim_key(
    host: &impl FileSystemObservationHost,
    path: &Path,
) -> Result<PathBuf> {
    let resolved = match (path.parent(), path.file_name()) {
        (Some(parent), Some(name)) => directory_identity(host, parent)
            .await
            .with_context(|| format!("resolving file claim for {}", path.display()))?
            .join(name),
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

fn entry_name(path: &Path) -> PathBuf {
    crate::install::manifest::claim_key(Path::new(path.file_name().unwrap_or_default()))
}

#[derive(Default)]
pub(super) struct AppPathClaims(BTreeMap<PathBuf, BTreeSet<AppClaim>>);

impl AppPathClaims {
    // Selected paths include both declared and resolved spellings. For other
    // receipts only resolve parents whose names can form a file/directory pair.
    pub(super) async fn directory_conflict(
        &self,
        host: &impl FileSystemObservationHost,
        files: &BTreeSet<PathBuf>,
    ) -> Result<bool> {
        let dirs: BTreeSet<_> = files.iter().flat_map(|p| p.ancestors().skip(1)).collect();
        if dirs.iter().any(|dir| files.contains(*dir)) {
            return Ok(true);
        }
        let dir_names: BTreeSet<_> = dirs.iter().filter_map(|p| p.file_name()).collect();
        let file_names: BTreeSet<_> = files.iter().filter_map(|p| p.file_name()).collect();
        let overlaps = |path: &Path| {
            dirs.contains(path) || path.ancestors().skip(1).any(|p| files.contains(p))
        };
        for claim in self.0.values().flatten() {
            let path = crate::install::manifest::claim_key(claim.as_ref());
            if files.contains(&path) {
                continue;
            }
            let related = path
                .file_name()
                .is_some_and(|name| dir_names.contains(name))
                || path
                    .ancestors()
                    .skip(1)
                    .filter_map(Path::file_name)
                    .any(|name| file_names.contains(name));
            if related && (overlaps(&path) || overlaps(&claim_key(host, claim.as_ref()).await?)) {
                return Ok(true);
            }
        }
        Ok(false)
    }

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
            if let Some(claims) = self.0.get(&entry_name(file)) {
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
        self.0.entry(entry_name(path)).or_default()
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
pub(super) struct FileClaims(BTreeMap<PathBuf, BTreeSet<PathBuf>>);

impl FileClaims {
    pub(super) fn from_paths(paths: impl IntoIterator<Item = PathBuf>) -> Self {
        let mut claims = Self::default();
        for path in paths {
            claims.insert(path);
        }
        claims
    }

    fn insert(&mut self, path: PathBuf) {
        self.0.entry(entry_name(&path)).or_default().insert(path);
    }

    // A recursive purge can touch any entry, including aliases outside the tree.
    async fn within(
        &self,
        host: &impl FileSystemObservationHost,
        roots: &[PathBuf],
    ) -> Result<bool> {
        for path in self.0.values().flatten() {
            let spelling = crate::install::manifest::claim_key(path);
            let physical = claim_key(host, path).await?;
            if roots
                .iter()
                .any(|root| spelling.starts_with(root) || physical.starts_with(root))
            {
                return Ok(true);
            }
        }
        Ok(false)
    }

    async fn contains_key(
        &self,
        host: &impl FileSystemObservationHost,
        key: &Path,
    ) -> Result<bool> {
        if let Some(paths) = self.0.get(&entry_name(key)) {
            for path in paths {
                if crate::install::manifest::claim_key(path) == key
                    || claim_key(host, path).await? == key
                {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }

    pub(super) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
    pub(super) async fn overlaps(
        &self,
        host: &impl FileSystemObservationHost,
        paths: &[impl AsRef<Path>],
    ) -> Result<bool> {
        for path in paths {
            let path = path.as_ref();
            if self.0.contains_key(&entry_name(path))
                && self
                    .contains_key(host, &claim_key(host, path).await?)
                    .await?
            {
                return Ok(true);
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
            reserved: Some(ReservedPaths::new(self.host(), &self.context().shine_dir).await?),
            other: self.sys_managed_file_claims().await?,
            shell: self.pending_shell_file_claims().await?,
        })
    }

    pub(super) async fn foreign_claims_for_sys(&self) -> Result<ForeignFileClaims> {
        Ok(ForeignFileClaims {
            reserved: None,
            other: self.app_file_claims().await?,
            shell: self.pending_shell_file_claims().await?,
        })
    }

    // Only Sys profile reconciliation may publish these account-wide records.
    fn reserve_profile_owners(&self, claims: &mut FileClaims) {
        claims.insert(self.context().home_dir.join(".shine/sys-profile.lock"));
        for os in super::sys_profile::PROFILE_OSES {
            claims.insert(self.sys_profile_owner_path(os));
        }
    }

    pub(super) async fn foreign_claims_for_managed_sys(&self) -> Result<ForeignFileClaims> {
        let mut claims = self.foreign_claims_for_sys().await?;
        claims.reserved = Some(ReservedPaths::new(self.host(), &self.context().shine_dir).await?);
        self.reserve_profile_owners(&mut claims.other);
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
        Ok(FileClaims::from_paths(paths))
    }

    pub(super) async fn sys_managed_file_claims(&self) -> Result<FileClaims> {
        let manifest = self.inspect_sys_run_manifest().await?;
        let mut paths = self.pending_sys_file_paths().await?;
        paths.extend(sys_receipt_paths(&manifest));
        let mut claims = FileClaims::from_paths(paths);
        self.reserve_profile_owners(&mut claims);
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
    reserved: Option<ReservedPaths>,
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
            if let Some(code) = self
                .reserved
                .as_ref()
                .and_then(|r| r.conflict(&spelling, &root))
            {
                return Ok(Some(code));
            }
            let roots = [root, spelling];
            if self.shell.within(host, &roots).await? {
                return Ok(Some("shell_profile_recovery_required"));
            }
            if self.other.within(host, &roots).await? {
                return Ok(Some("app_sys_file_ownership_conflict"));
            }
        }
        self.conflict(host, files).await
    }
    pub(super) async fn conflict_key(
        &self,
        host: &impl FileSystemObservationHost,
        path: &Path,
        key: &Path,
        other_code: &'static str,
    ) -> Result<Option<&'static str>> {
        if let Some(code) = self.reserved.as_ref().and_then(|r| r.conflict(path, key)) {
            return Ok(Some(code));
        }
        if self.shell.contains_key(host, key).await? {
            Ok(Some("shell_profile_recovery_required"))
        } else {
            Ok(self
                .other
                .contains_key(host, key)
                .await?
                .then_some(other_code))
        }
    }

    pub(super) async fn conflict(
        &self,
        host: &impl FileSystemObservationHost,
        paths: &[impl AsRef<Path>],
    ) -> Result<Option<&'static str>> {
        for path in paths {
            let path = path.as_ref();
            let name = entry_name(path);
            if self.reserved.is_none()
                && !self.shell.0.contains_key(&name)
                && !self.other.0.contains_key(&name)
            {
                continue;
            }
            let key = claim_key(host, path).await?;
            if let Some(code) = self
                .conflict_key(host, path, &key, "app_sys_file_ownership_conflict")
                .await?
            {
                return Ok(Some(code));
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
            sys: FileClaims::from_paths(sys_receipt_paths(manifest)),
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
