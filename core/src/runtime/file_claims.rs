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
pub(crate) const STATE_RESERVED_MESSAGE: &str =
    "This path is reserved for Shine state. Choose a different target path.";

pub const OVERLAY_STAGE_PREFIX: &str = ".shine-overlay-clone-";

/// The first component under the runtime root is reserved even without a Git link.
/// Callers compare both the declared and resolved paths using platform claim keys.
pub fn is_overlay_entry(relative: &Path) -> bool {
    relative.iter().next().is_some_and(|name| {
        name == "overlay"
            || name == "overlay.shine-clone-tmp"
            || name
                .as_encoded_bytes()
                .starts_with(OVERLAY_STAGE_PREFIX.as_bytes())
    })
}

// Reserve these entries even before the first transaction creates them.
const LIFECYCLE_FILES: &[&str] = &[
    crate::install::manifest::MANIFEST_FILE,
    super::shell::SHELL_MANIFEST_FILE,
    super::sys::SYS_MANIFEST_FILE,
    super::action_executor::APP_OPERATION_JOURNAL_FILE,
    super::shell_action_executor::SHELL_OPERATION_JOURNAL_FILE,
    super::sys_action_executor::SYS_OPERATION_JOURNAL_FILE,
    super::secret_files::managed::STORE,
    super::secret_files::managed::JOURNAL,
    "app-secret-fingerprint.key",
];

/// Shared by all cooperating configuration writers in one runtime.
pub const CONFIG_WRITE_LOCK: &str = "config-write.lock";

const OTHER_CONTROL_ENTRIES: &[&str] = &[
    super::operation_lock::APP_LOCK,
    super::operation_lock::SHELL_LOCK,
    super::operation_lock::SYS_LOCK,
    "config.toml",
    CONFIG_WRITE_LOCK,
    "env.toml",
    ".config.toml.shine.lock",
    "shine.env.toml",
    ".shine.env.toml.shine.lock",
    "maintenance",
    "update-check.json",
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

/// Both lifecycle claims and native CLI outputs use platform-normalized keys.
fn entry_component(name: &std::ffi::OsStr) -> Option<&str> {
    let name = name.to_str()?;
    // Win32 may address the same entry with trailing dots/spaces or a stream suffix.
    #[cfg(windows)]
    let name = name.split(':').next()?.trim_end_matches(['.', ' ']);
    Some(name)
}

#[derive(PartialEq, Eq)]
pub(crate) enum ControlEntry {
    Lifecycle,
    Reserved,
}

pub(crate) fn control_entry(relative: &Path) -> Option<ControlEntry> {
    let mut parts = relative.iter();
    let name = entry_component(parts.next()?)?;
    if LIFECYCLE_FILES.contains(&name) {
        return Some(if parts.next().is_none() {
            ControlEntry::Lifecycle
        } else {
            ControlEntry::Reserved
        });
    }
    OTHER_CONTROL_ENTRIES
        .contains(&name)
        .then_some(ControlEntry::Reserved)
}

/// Exact basenames reserved even in a project outside the runtime.
pub const CONFIGURATION_SIDECARS: &[&str] = &[
    ".shine.config.toml.shine.lock",
    ".shine.env.toml.shine.lock",
    ".config.toml.shine.lock",
    ".shine-seal.lock",
];

/// Neither historical configuration locks nor active seal locks are preset assets.
pub fn is_configuration_sidecar(path: &Path) -> bool {
    crate::install::manifest::claim_key(path)
        .file_name()
        .and_then(entry_component)
        .is_some_and(|name| CONFIGURATION_SIDECARS.contains(&name))
}

pub(crate) fn is_file_group_lock_directory(name: &str) -> bool {
    name.starts_with("shine-file-group-locks-")
}

/// These names also live outside the runtime, beside the files they coordinate.
pub(crate) fn contains_sidecar_lock(path: &Path) -> bool {
    let mut parent = None;
    for name in path.iter().map(entry_component) {
        if name.is_some_and(|name| CONFIGURATION_SIDECARS.contains(&name))
            || name == Some("shine-admin.lockfile")
            || (parent == Some(".shine") && name == Some("sys-profile.lock"))
            || (parent.is_some_and(is_file_group_lock_directory)
                && name.is_some_and(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())))
        {
            return true;
        }
        parent = name;
    }
    false
}

/// Parent relative to the effective home. A directory is reserved only when
/// the writer would replace its entry with a file.
fn account_control_parent(name: &std::ffi::OsStr, replace_entry: bool) -> Option<&'static str> {
    match entry_component(name)? {
        ".shine" if replace_entry => Some(""),
        "profile" if replace_entry => Some(".shine"),
        "sys-profile.lock" => Some(".shine"),
        name => name
            .strip_suffix(super::sys_profile::OWNER_SUFFIX)
            .filter(|os| {
                super::sys_profile::PROFILE_OSES.contains(os)
                    || *os == super::sys_profile::LOGIN_OWNER
            })
            .map(|_| ".shine/profile"),
    }
}

pub(crate) fn account_control_parents(
    candidate: &Path,
    file: bool,
) -> impl Iterator<Item = (&Path, &'static str)> {
    candidate.ancestors().filter_map(move |entry| {
        let directory = account_control_parent(entry.file_name()?, file && entry == candidate)?;
        Some((entry.parent()?, directory))
    })
}

async fn account_conflict(
    host: &impl FileSystemObservationHost,
    home: &Path,
    path: &Path,
    physical: &Path,
    file: bool,
) -> Result<bool> {
    use crate::install::manifest::claim_key as normalize;
    let spelling = normalize(path);
    for candidate in [spelling.as_path(), physical] {
        for (parent, relative) in account_control_parents(candidate, file) {
            let directory = home.join(relative);
            if parent == normalize(&directory)
                || parent == normalize(&directory_identity(host, &directory).await?)
            {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

// A redirected maintenance root can share its destination with unrelated files.
// Only the scope directories belong to Shine there.
pub(crate) fn maintenance_scope(root: &Path, candidate: &Path) -> bool {
    candidate
        .strip_prefix(root)
        .ok()
        .and_then(|relative| relative.iter().next())
        .and_then(entry_component)
        .is_some_and(|name| name.len() == 64 && name.bytes().all(|b| b.is_ascii_hexdigit()))
}

#[derive(Clone, Copy)]
pub(super) enum Mutation<'a> {
    File(&'a Path),
    Directory(&'a Path),
    OpenLock,
    // Shared preflight also sees legitimate Sys owner writes. The concrete
    // managed destinations are checked by their planners and again at mutation.
    Runtime,
}

pub(super) struct ReservedPaths {
    spelling: PathBuf,
    physical: PathBuf,
    mirror: PathBuf,
    maintenance: PathBuf,
}

impl ReservedPaths {
    pub(super) async fn new(host: &impl FileSystemObservationHost, state: &Path) -> Result<Self> {
        use crate::install::manifest::claim_key as normalize;
        let physical = directory_identity(host, state).await?;
        let mirror = Self::control_directory(host, &physical, "overlay").await?;
        let maintenance = Self::control_directory(host, &physical, "maintenance").await?;
        Ok(Self {
            spelling: normalize(state),
            physical: normalize(&physical),
            mirror: normalize(&mirror),
            maintenance: normalize(&maintenance),
        })
    }

    async fn control_directory(
        host: &impl FileSystemObservationHost,
        physical: &Path,
        name: &str,
    ) -> Result<PathBuf> {
        let path = physical.join(name);
        Ok(match host.canonicalize(&path).await {
            Ok(resolved) => resolved,
            Err(error) if error.is_not_found() => {
                if matches!(host.metadata(&path).await, Ok(m) if m.kind == super::FileKind::Symlink)
                {
                    let alias = host
                        .read_link(&path)
                        .await
                        .map_err(|e| e.into_anyhow("reading control directory alias"))?;
                    directory_identity(host, &physical.join(alias)).await?
                } else {
                    path
                }
            }
            Err(error) => return Err(error.into_anyhow("resolving control directory")),
        })
    }

    fn mirror_entry(&self, candidate: &Path) -> bool {
        candidate.starts_with(&self.mirror)
            || [&self.spelling, &self.physical]
                .iter()
                .any(|root| candidate.strip_prefix(root).is_ok_and(is_overlay_entry))
    }

    fn protected_entry(&self, candidate: &Path) -> bool {
        contains_sidecar_lock(candidate)
            || maintenance_scope(&self.maintenance, candidate)
            || [&self.spelling, &self.physical].iter().any(|root| {
                candidate.strip_prefix(root).ok().and_then(control_entry)
                    == Some(ControlEntry::Reserved)
            })
    }

    pub(super) async fn check_mutation(
        &self,
        host: &impl FileSystemObservationHost,
        path: &Path,
        mutation: Mutation<'_>,
    ) -> Result<()> {
        use crate::install::manifest::claim_key as normalize;
        // Domain owners may open a lock in place. No mutation, including a
        // rollback through a redirected parent, may replace its directory entry.
        let reserved = |key: &Path| {
            self.mirror_entry(key)
                || (!matches!(mutation, Mutation::OpenLock) && self.protected_entry(key))
        };
        let physical = claim_key(host, path).await?;
        anyhow::ensure!(
            !reserved(&normalize(path)) && !reserved(&physical),
            STATE_RESERVED_MESSAGE
        );
        if let Mutation::File(home) | Mutation::Directory(home) = mutation {
            anyhow::ensure!(
                !account_conflict(
                    host,
                    home,
                    path,
                    &physical,
                    matches!(mutation, Mutation::File(_))
                )
                .await?,
                STATE_RESERVED_MESSAGE
            );
        }
        if path
            .components()
            .any(|c| c == std::path::Component::ParentDir)
        {
            // create_dir_all can touch a prefix even if a later '..' exits it.
            for ancestor in path.ancestors().skip(1) {
                anyhow::ensure!(
                    !reserved(&normalize(&directory_identity(host, ancestor).await?)),
                    STATE_RESERVED_MESSAGE
                );
            }
        }
        Ok(())
    }

    // Moving or deleting a directory can also affect a mirror nested below it.
    pub(super) async fn check_tree(
        &self,
        host: &impl FileSystemObservationHost,
        home: &Path,
        path: &Path,
    ) -> Result<()> {
        self.check_mutation(host, path, Mutation::File(home))
            .await?;
        for root in [
            crate::install::manifest::claim_key(path),
            claim_key(host, path).await?,
        ] {
            anyhow::ensure!(
                !self.mirror.starts_with(&root)
                    && !self.maintenance.starts_with(&root)
                    && !self.physical.starts_with(&root)
                    && !self.spelling.starts_with(&root),
                STATE_RESERVED_MESSAGE
            );
        }
        Ok(())
    }

    fn conflict(&self, path: &Path, key: &Path) -> Option<&'static str> {
        let spelling = crate::install::manifest::claim_key(path);
        if self.mirror_entry(&spelling)
            || self.mirror_entry(key)
            || self.protected_entry(&spelling)
            || self.protected_entry(key)
            || self.maintenance.starts_with(&spelling)
            || self.maintenance.starts_with(key)
            || self.mirror.starts_with(&spelling)
            || self.mirror.starts_with(key)
        {
            return Some(STATE_RESERVED);
        }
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
                if control_entry(relative).is_some() {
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

async fn has_checkout_marker(host: &impl FileSystemObservationHost, dir: &Path) -> Result<bool> {
    match host.metadata(&dir.join(".git")).await {
        Ok(_) => Ok(true),
        Err(e) if e.is_not_found() => Ok(false),
        Err(e) => Err(e.into_anyhow("checking for a cache checkout")),
    }
}

/// The state root itself may be an alias. Links beneath it and nested
/// checkouts are not evidence of a cache, even for a missing destination.
pub(super) async fn cache_parents_safe(
    host: &impl FileSystemObservationHost,
    root: &Path,
    path: &Path,
) -> Result<bool> {
    let Some(base) = root.parent() else {
        return Ok(false);
    };
    let Some(parent) = path.parent() else {
        return Ok(false);
    };
    if !parent.starts_with(root) {
        return Ok(false);
    }
    // R/presets can itself be a source subtree of a versioned runtime.
    // Stop at R: an unrelated enclosing repository does not own the runtime.
    if root.ends_with("presets") && has_checkout_marker(host, base).await? {
        return Ok(false);
    }
    let mut dir = base.to_owned();
    for component in parent.strip_prefix(base)?.components() {
        let std::path::Component::Normal(name) = component else {
            return Ok(false);
        };
        dir.push(name);
        match host.metadata(&dir).await {
            Ok(m) if m.kind == super::FileKind::Directory => {}
            Ok(_) => return Ok(false),
            Err(e) if e.is_not_found() => break,
            Err(e) => return Err(e.into_anyhow("checking cache directory")),
        }
        if has_checkout_marker(host, &dir).await? {
            return Ok(false);
        }
    }
    // A Windows junction may be reported as an ordinary directory.
    let expected = directory_identity(host, base)
        .await?
        .join(parent.strip_prefix(base)?);
    Ok(
        crate::install::manifest::claim_key(&directory_identity(host, parent).await?)
            == crate::install::manifest::claim_key(&expected),
    )
}

pub(super) async fn directory_identity(
    host: &impl FileSystemObservationHost,
    path: &Path,
) -> Result<PathBuf> {
    if path
        .components()
        .any(|c| c == std::path::Component::ParentDir)
    {
        // Resolve links before '..' even when a component in between is missing.
        let mut dir = PathBuf::new();
        for part in path.components() {
            match part {
                std::path::Component::ParentDir => {
                    dir.pop();
                }
                std::path::Component::CurDir => {}
                std::path::Component::Normal(name) => {
                    dir.push(name);
                    dir = existing_parent(host, &dir).await?;
                }
                _ => dir.push(part),
            }
        }
        return Ok(dir);
    }
    existing_parent(host, path).await
}

async fn existing_parent(host: &impl FileSystemObservationHost, path: &Path) -> Result<PathBuf> {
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

pub(super) fn app_action_paths(action: &crate::action::DeclarativeActionV1) -> Vec<AppClaim> {
    use ActionKindV1::*;
    match &action.kind {
        // Recreating the destination leaves its existing backup claimed.
        CreateManagedFile { destination, .. } => app_managed_paths(
            destination,
            match &action.rollback {
                crate::action::RollbackSupportV1::RemoveRecreatedIfUnchanged {
                    previous_backup,
                    ..
                } => previous_backup.as_deref(),
                crate::action::RollbackSupportV1::RestoreAppStrategy { previous, .. } => {
                    previous.backup.as_deref()
                }
                _ => None,
            },
        ),
        RemoveManagedFile { destination, .. }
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
    pub(super) async fn check_mirror_paths(&self, paths: &[impl AsRef<Path>]) -> Result<()> {
        self.check_output_paths(paths, Mutation::File(&self.context().home_dir))
            .await
    }

    async fn check_output_paths(
        &self,
        paths: &[impl AsRef<Path>],
        mutation: Mutation<'_>,
    ) -> Result<()> {
        if paths.is_empty() {
            return Ok(());
        }
        let reserved = ReservedPaths::new(self.host(), &self.context().shine_dir).await?;
        for path in paths {
            reserved
                .check_mutation(self.host(), path.as_ref(), mutation)
                .await?;
        }
        Ok(())
    }

    // Early rejection only. Review identities never authorize a mutation and must
    // never replace the native paths in a transaction, receipt or recovery journal.
    pub(super) async fn check_reviewed_outputs(
        &self,
        permissions: &crate::plan::PermissionSetV1,
    ) -> Result<()> {
        use crate::plan::{FilesystemAccessV1 as Access, PermissionV1};
        let context = self.context();
        let paths: BTreeSet<_> = permissions
            .iter()
            .filter_map(|p| {
                let PermissionV1::Filesystem {
                    access: Access::Write | Access::Remove,
                    path,
                } = p
                else {
                    return None;
                };
                let (base, relative) = path.split_once(':')?;
                Some(match base {
                    "shine" => context.shine_dir.join(relative),
                    "home" => context.home_dir.join(relative),
                    "data-dir" => context.data_dir.join(relative),
                    "absolute" => PathBuf::from(relative),
                    _ => return None,
                })
            })
            .collect();
        self.check_output_paths(&paths.into_iter().collect::<Vec<_>>(), Mutation::Runtime)
            .await
    }

    pub(super) async fn foreign_claims_for_app(&self) -> Result<ForeignFileClaims> {
        Ok(ForeignFileClaims {
            home: self.context().home_dir.clone(),
            reserved: Some(ReservedPaths::new(self.host(), &self.context().shine_dir).await?),
            other: self.sys_managed_file_claims().await?,
            shell: self.pending_shell_file_claims().await?,
        })
    }

    pub(super) async fn foreign_claims_for_sys(&self) -> Result<ForeignFileClaims> {
        Ok(ForeignFileClaims {
            home: self.context().home_dir.clone(),
            reserved: None,
            other: self.app_file_claims().await?,
            shell: self.pending_shell_file_claims().await?,
        })
    }

    // Only Sys profile reconciliation may publish these account-wide records.
    fn reserve_profile_owners(&self, claims: &mut FileClaims) {
        claims.insert(self.context().home_dir.join(".shine/sys-profile.lock"));
        claims.insert(self.sys_profile_owner_path(super::sys_profile::LOGIN_OWNER));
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
        let manifest = self.inspect_app_manifest().await?;
        let mut paths = self.pending_app_file_paths().await?;
        for entry in manifest.entries {
            paths.extend(managed_paths(&entry.destination, entry.backup.as_deref()));
        }
        paths.extend(self.observed_secret_store().await?.into_claim_paths());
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
    home: PathBuf,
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
        if let Some(reserved) = &self.reserved {
            if let Some(code) = reserved.conflict(path, key) {
                return Ok(Some(code));
            }
            if account_conflict(host, &self.home, path, key, true).await? {
                return Ok(Some(other_code));
            }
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
    reserved: ReservedPaths,
    foreign: ForeignFileClaims,
    sys: FileClaims,
}

impl ProfileClaims {
    pub(super) async fn recorded<H: FileSystemObservationHost>(
        runtime: &CoreRuntime<H>,
        manifest: &super::SysRunManifest,
    ) -> Result<Self> {
        Ok(Self {
            reserved: ReservedPaths::new(runtime.host(), &runtime.context().shine_dir).await?,
            foreign: runtime.foreign_claims_for_sys().await?,
            sys: FileClaims::from_paths(sys_receipt_paths(manifest)),
        })
    }

    pub(super) async fn conflict(
        &self,
        host: &impl FileSystemObservationHost,
        paths: &[impl AsRef<Path>],
    ) -> Result<Option<&'static str>> {
        for path in paths {
            let path = path.as_ref();
            if self
                .reserved
                .mirror_entry(&crate::install::manifest::claim_key(path))
                || self.reserved.mirror_entry(&claim_key(host, path).await?)
            {
                return Ok(Some(STATE_RESERVED));
            }
        }
        if let Some(reason) = self.foreign.conflict(host, paths).await? {
            Ok(Some(reason))
        } else if self.sys.overlaps(host, paths).await? {
            Ok(Some("sys_file_ownership_conflict"))
        } else {
            Ok(None)
        }
    }
}
