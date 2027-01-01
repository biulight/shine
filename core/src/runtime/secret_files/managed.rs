//! Secret ownership and recoverable mutation. Platform I/O never decides ownership.
use super::*;
use crate::lifecycle::LifecycleOperation;
use crate::runtime::{AppCategory, AppPlanRequest, CoreRuntime};
use zeroize::Zeroizing;

pub const STORE: &str = "app-secret-manifest.json";
pub const JOURNAL: &str = "app-secret-operation.json";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SecretObservation {
    pub fingerprint: String,
    pub permissions: SecretFilePermissions,
    pub identity: String,
}

#[derive(Debug)]
pub(crate) struct SecretObservationUnavailable;

impl std::fmt::Display for SecretObservationUnavailable {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("App secret file observation is unavailable")
    }
}

impl std::error::Error for SecretObservationUnavailable {}

/// Read access to private receipts, journals, and keyed target fingerprints.
pub trait SecretFileObservation: Send + Sync {
    /// Require the existing installation key even if neither live file exists.
    fn verify_recovery_key(&self) -> Result<()> {
        Err(SecretObservationUnavailable.into())
    }

    fn observe(&self, path: &Path) -> Result<Option<SecretObservation>>;
    /// Observe a candidate or rollback path without requiring a fingerprint key.
    fn exists(&self, path: &Path) -> Result<bool> {
        Ok(self.observe(path)?.is_some())
    }
    fn state(&self, name: &str) -> Result<Option<Zeroizing<Vec<u8>>>>;
}

/// Primitives only. The domain owns release selection, conflict rules and recovery.
pub trait SecretFileIo: SecretFileObservation {
    fn resolve_permissions(&self, permissions: &SecretFilePermissions) -> SecretFilePermissions;
    fn fingerprint(&self, bytes: &[u8]) -> Result<String>;
    fn save_state(&self, name: &str, bytes: Option<&[u8]>) -> Result<()>;
    fn prepare_key(&self) -> Result<()>;
    fn lock_paths(&self, paths: &[PathBuf]) -> Result<Box<dyn Send>>;
    fn create(&self, path: &Path, bytes: &[u8], permissions: &SecretFilePermissions) -> Result<()>;
    /// Check whether an existing target can be secured before moving it aside.
    fn check_rollback_access(&self, path: &Path) -> Result<()>;
    fn set_permissions(&self, path: &Path, permissions: &SecretFilePermissions) -> Result<()>;
    fn rename(&self, from: &Path, to: &Path) -> Result<()>;
    fn remove(&self, path: &Path) -> Result<()>;
    fn check_target(&self, path: &Path, permissions: &SecretFilePermissions) -> Result<()>;
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SecretEntry {
    pub category: String,
    pub source: PathBuf,
    pub target: PathBuf,
    pub source_version: String,
    pub fingerprint: String,
    pub permissions: SecretFilePermissions,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SecretStore {
    pub version: u32,
    pub entries: Vec<SecretEntry>,
}
impl Default for SecretStore {
    fn default() -> Self {
        Self {
            version: 2,
            entries: Vec::new(),
        }
    }
}
impl SecretStore {
    pub fn load(io: &dyn SecretFileObservation) -> Result<Self> {
        Self::read_with(|name| io.state(name))
    }

    pub(in crate::runtime) fn into_claim_paths(self) -> impl Iterator<Item = PathBuf> {
        self.entries
            .into_iter()
            .flat_map(|entry| [rollback_path(&entry.target), entry.target])
    }

    /// Read the private receipt without requiring access to installed secret files.
    pub fn read_with(
        read_state: impl FnOnce(&str) -> Result<Option<Zeroizing<Vec<u8>>>>,
    ) -> Result<Self> {
        let Some(bytes) = read_state(STORE)? else {
            return Ok(Self::default());
        };
        let state: Self = serde_json::from_slice(&bytes).map_err(|_| {
            anyhow::anyhow!("invalid private App secret manifest (contents omitted)")
        })?;
        ensure!(
            state.version == 2,
            "unsupported App secret manifest version"
        );
        let mut paths = BTreeSet::new();
        for entry in &state.entries {
            ensure!(
                entry.target.is_absolute() && paths.insert(path_key(&entry.target)),
                "invalid/duplicate secret receipt target"
            );
        }
        Ok(state)
    }
    fn save(&self, io: &dyn SecretFileIo) -> Result<()> {
        io.save_state(STORE, Some(&serde_json::to_vec(self)?))
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Journal {
    version: u32,
    target: PathBuf,
    rollback: PathBuf,
    before: Option<SecretObservation>,
    protected: Option<SecretObservation>,
    applied: Option<SecretObservation>,
    previous: Option<SecretEntry>,
    desired: Option<SecretEntry>,
}

impl Journal {
    fn parse(bytes: &[u8]) -> Result<Self> {
        let journal: Journal = serde_json::from_slice(bytes)
            .map_err(|_| anyhow::anyhow!("invalid secret recovery journal (contents omitted)"))?;
        ensure!(
            journal.version == 2
                && journal.target.is_absolute()
                && journal.rollback == rollback_path(&journal.target),
            "invalid secret recovery contract"
        );
        // The writer records one target and a receipt transition. Restricting
        // the preimage for rollback changes only its permissions.
        fn identity(o: &SecretObservation) -> (&str, &str) {
            (&o.identity, &o.fingerprint)
        }
        ensure!(
            (journal.previous.is_some() || journal.desired.is_some())
                && journal
                    .previous
                    .iter()
                    .chain(&journal.desired)
                    .all(|entry| entry.target == journal.target)
                && journal.before.as_ref().map(identity)
                    == journal.protected.as_ref().map(identity)
                && journal.applied.as_ref().is_none_or(|applied| {
                    journal
                        .desired
                        .as_ref()
                        .is_some_and(|entry| matches(entry, applied))
                }),
            "inconsistent private App recovery evidence"
        );
        Ok(journal)
    }
}

pub(in crate::runtime) fn migration_paths(bytes: &[u8]) -> Result<Vec<PathBuf>> {
    let journal = Journal::parse(bytes)?;
    Ok(vec![journal.target, journal.rollback])
}

#[derive(PartialEq, Eq)]
struct RecoveryFacts {
    journal: Journal,
    store: SecretStore,
    current: Option<SecretObservation>,
    rollback: Option<SecretObservation>,
    committed: bool,
}

#[derive(Debug)]
pub(in crate::runtime) struct ReceiptConflict;

impl std::fmt::Display for ReceiptConflict {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("secret receipt changed; recovery blocked")
    }
}

struct Pending {
    target: PathBuf,
    previous: Option<SecretEntry>,
    before: Option<SecretObservation>,
    desired: Option<SecretEntry>,
    bytes: Option<Zeroizing<Vec<u8>>>,
}
pub(crate) struct PreparedSecrets {
    pending: Vec<Pending>,
    _paths: Box<dyn Send>,
}

impl PreparedSecrets {
    pub(crate) fn has_changes(&self) -> bool {
        !self.pending.is_empty()
    }
}

pub(crate) fn rollback_path(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(".shine.secret.rollback");
    PathBuf::from(name)
}
pub(crate) fn source_version(
    snapshot: &PresetSnapshot,
    category: &str,
    file: &AppSecretFile,
) -> Result<String> {
    let prefix = format!("app/{category}/");
    let cipher = snapshot
        .get(&format!(
            "{prefix}{}",
            crate::runtime::path_text::preset_path(&file.source)
        ))
        .context("ciphertext missing")?;
    let workspace = snapshot
        .get(&format!(
            "{prefix}{}",
            crate::runtime::path_text::preset_path(&file.workspace)
        ))
        .context("workspace missing")?;
    Ok(crate::digest::sha256_hex(&serde_json::to_vec(&(
        crate::digest::sha256_hex(workspace),
        crate::digest::sha256_hex(cipher),
        &file.mode,
        &file.group,
        &file.permissions,
    ))?))
}
pub(crate) fn matches(entry: &SecretEntry, observation: &SecretObservation) -> bool {
    entry.fingerprint == observation.fingerprint && entry.permissions == observation.permissions
}

/// Read-only facts used by local inspection. Only the planner can authorize a release.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SecretFileState {
    NotInstalled,
    Manual,
    Create,
    Verify,
    Current,
    Update,
    Modified,
    Missing { auto_decrypt: bool },
    Conflict,
    RollbackOccupied,
}

impl SecretFileState {
    pub(crate) fn diagnostic(self) -> &'static str {
        match self {
            Self::NotInstalled => "app_secret_not_installed",
            Self::Conflict => "app_secret_destination_conflict",
            Self::Manual
            | Self::Missing {
                auto_decrypt: false,
            } => "app_secret_manual_export",
            Self::RollbackOccupied => "app_secret_rollback_occupied",
            Self::Modified => "app_secret_user_modified",
            Self::Current => "app_secret_current",
            Self::Update => "app_secret_decrypt_update",
            Self::Verify => "app_secret_adopt_only_if_equal",
            Self::Create | Self::Missing { auto_decrypt: true } => "app_secret_decrypt_create",
        }
    }

    pub(crate) fn unowned(exists: bool) -> Self {
        if exists { Self::Verify } else { Self::Create }
    }

    pub(crate) fn owned(
        entry: &SecretEntry,
        current: Option<&SecretObservation>,
        desired_version: Option<&str>,
    ) -> Self {
        match current {
            None => Self::Missing {
                auto_decrypt: desired_version.is_some(),
            },
            Some(observed) if !matches(entry, observed) => Self::Modified,
            Some(_) if desired_version.is_some_and(|v| entry.source_version != v) => Self::Update,
            Some(_) => Self::Current,
        }
    }
}

impl<H> CoreRuntime<H> {
    pub(crate) fn secret_destination_conflict(
        &self,
        manifest: &crate::install::AppManifest,
        store: &SecretStore,
        category: &str,
        file: &AppSecretFile,
        target: &Path,
        previous: Option<&SecretEntry>,
    ) -> bool {
        let key = path_key(target);
        target.starts_with(&self.context().shine_dir)
            || manifest
                .entries
                .iter()
                .any(|e| e.claimed_paths().any(|p| path_key(p) == key))
            || previous.is_some_and(|e| e.target != target)
            || store.entries.iter().any(|e| {
                path_key(&e.target) == key && (e.category != category || e.source != file.source)
            })
    }
}

impl<H: crate::runtime::FileSystemObservationHost> CoreRuntime<H> {
    async fn require_absent_without_secret_observer(&self, path: &Path) -> Result<()> {
        match self.host().metadata(path).await {
            Err(error) if error.is_not_found() => Ok(()),
            Err(error) => Err(error.into_anyhow("checking App secret state")),
            Ok(_) => Err(SecretObservationUnavailable.into()),
        }
    }

    pub(crate) async fn observed_secret_store(&self) -> Result<SecretStore> {
        if let Some(io) = self.secret_observer() {
            return SecretStore::load(io);
        }
        self.require_absent_without_secret_observer(&self.context().shine_dir.join(STORE))
            .await?;
        Ok(SecretStore::default())
    }

    pub(crate) async fn secret_observe(&self, path: &Path) -> Result<Option<SecretObservation>> {
        if let Some(io) = self.secret_observer() {
            return io.observe(path);
        }
        self.require_absent_without_secret_observer(path).await?;
        Ok(None)
    }

    pub(crate) async fn secret_journal(&self) -> Result<Option<Zeroizing<Vec<u8>>>> {
        if let Some(io) = self.secret_observer() {
            return io.state(JOURNAL);
        }
        self.require_absent_without_secret_observer(&self.context().shine_dir.join(JOURNAL))
            .await?;
        Ok(None)
    }
}

impl<H> CoreRuntime<H> {
    pub fn secret_store(&self) -> Result<SecretStore> {
        SecretStore::load(self.secret_observer().ok_or(SecretObservationUnavailable)?)
    }

    pub fn app_file_release_requests(
        &self,
        category: &AppCategory,
        operation: &str,
    ) -> Result<Vec<FileReleaseRequest>> {
        let prefix = format!("app/{}/", category.name);
        let metadata = std::str::from_utf8(
            self.presets()
                .get(&format!("{prefix}shine.toml"))
                .context("App metadata missing")?,
        )?
        .to_string();
        let snapshot_sha256 = crate::digest::sha256_hex(&serde_json::to_vec(
            &self
                .presets()
                .iter_files()
                .filter(|(p, _)| p.starts_with(&prefix))
                .collect::<BTreeMap<_, _>>(),
        )?);
        let mut requests: BTreeMap<(PathBuf, String), FileReleaseRequest> = BTreeMap::new();
        for file in category.secret_files.iter().filter(|f| f.auto_decrypt) {
            let workspace_target = self.secret_destination(category, &file.workspace)?;
            let request = requests
                .entry((file.workspace.clone(), file.mode.clone()))
                .or_insert_with(|| FileReleaseRequest {
                    operation: operation.into(),
                    workspace_path: workspace_target.to_string_lossy().into(),
                    workspace_contents: String::new(),
                    mode: file.mode.clone(),
                    groups: Vec::new(),
                    release: Vec::new(),
                    ciphertexts: BTreeMap::new(),
                    permissions: BTreeMap::new(),
                    app: Some(AppReleaseBinding {
                        category: category.name.clone(),
                        metadata: metadata.clone(),
                        snapshot_sha256: snapshot_sha256.clone(),
                    }),
                });
            request.workspace_contents = std::str::from_utf8(
                self.presets()
                    .get(&format!(
                        "{prefix}{}",
                        crate::runtime::path_text::preset_path(&file.workspace)
                    ))
                    .context("workspace missing")?,
            )?
            .into();
            if !request.groups.contains(&file.group) {
                request.groups.push(file.group.clone());
            }
            let parent = file
                .workspace
                .parent()
                .context("workspace parent missing")?;
            let source = crate::runtime::path_text::preset_path(file.source.strip_prefix(parent)?);
            let target = crate::runtime::path_text::preset_path(file.target.strip_prefix(parent)?);
            request.release.push(source.clone());
            request.ciphertexts.insert(
                source,
                std::str::from_utf8(
                    self.presets()
                        .get(&format!(
                            "{prefix}{}",
                            crate::runtime::path_text::preset_path(&file.source)
                        ))
                        .context("ciphertext missing")?,
                )?
                .into(),
            );
            request.permissions.insert(target, file.permissions.clone());
        }
        for request in requests.values() {
            request.mappings()?;
        }
        Ok(requests.into_values().collect())
    }
    pub(crate) fn secret_destination(
        &self,
        category: &AppCategory,
        relative: &Path,
    ) -> Result<PathBuf> {
        let file = AppFile {
            source_rel: relative.into(),
            target_rel: relative.into(),
            destination_root: None,
            description: None,
            display_name: None,
            legacy_dest_annotation: None,
            transforms: Vec::new(),
            install_strategy: AppInstallStrategy::Copy,
            requires_admin: false,
            restart_hint: None,
            generator: None,
        };
        self.app_destination(category, &file)
    }
}

impl<H: crate::runtime::FileSystemObservationHost> CoreRuntime<H> {
    pub(crate) async fn prepare_secrets(
        &self,
        request: &AppPlanRequest,
        plan: &crate::plan::PlanV1,
        installed_categories: &BTreeSet<String>,
    ) -> Result<Option<PreparedSecrets>> {
        let store = self.observed_secret_store().await?;
        let mut categories = self.app_plan_categories(request)?;
        if request.operation == LifecycleOperation::Upgrade {
            categories.retain(|category| installed_categories.contains(&category.name));
        }
        let selected = |e: &SecretEntry| request.selects_category(&e.category);
        if !store.entries.iter().any(selected)
            && categories.iter().all(|c| c.secret_files.is_empty())
        {
            return Ok(None);
        }
        let io = self
            .secret_provider()
            .context("App secret file provider is unavailable")?;
        ensure!(
            io.state(JOURNAL)?.is_none(),
            "App secret recovery required; run shine app recover"
        );
        let mut paths = store
            .entries
            .iter()
            .filter(|entry| selected(entry))
            .map(|e| e.target.clone())
            .collect::<Vec<_>>();
        for category in &categories {
            for file in &category.secret_files {
                paths.push(self.secret_destination(category, &file.target)?);
            }
        }
        let writes = paths
            .iter()
            .flat_map(|p| [p.clone(), rollback_path(p)])
            .collect::<Vec<_>>();
        crate::runtime::file_claims::ReservedPaths::new(self.host(), &self.context().shine_dir)
            .await?
            .exclude(self.host(), &writes)
            .await?;
        let locks = io.lock_paths(&paths)?;
        self.verify_configuration().await?;
        self.check_mirror_paths(&writes).await?;
        let mut pending = Vec::new();
        let mut total_plaintext = 0usize;
        let mut total_ciphertext = 0usize;
        let mut active = BTreeSet::new();
        if request.operation != LifecycleOperation::Uninstall {
            let mut releases = Vec::new();
            let mut groups = Vec::new();
            for category in &categories {
                let mut desired = Vec::new();
                for file in &category.secret_files {
                    active.insert((category.name.clone(), file.source.clone()));
                    let target = self.secret_destination(category, &file.target)?;
                    let previous = store
                        .entries
                        .iter()
                        .find(|e| e.category == category.name && e.source == file.source)
                        .cloned();
                    ensure!(
                        previous.as_ref().is_none_or(|e| e.target == target),
                        "secret destination changed; explicitly uninstall the old target first"
                    );
                    ensure!(
                        !store
                            .entries
                            .iter()
                            .any(|e| path_key(&e.target) == path_key(&target)
                                && (e.category != category.name || e.source != file.source)),
                        "secret target owned by another resource"
                    );
                    if !file.auto_decrypt {
                        continue;
                    }
                    if !plan.steps.iter().any(|s| {
                        s.target == format!("app/{}", category.name)
                            && s.resource.as_deref()
                                == Some(format!("secret:{}", file.target.display()).as_str())
                            && matches!(
                                s.action,
                                crate::plan::PlanActionV1::Create
                                    | crate::plan::PlanActionV1::Update
                            )
                    }) {
                        continue;
                    }
                    io.check_target(&target, &file.permissions)?;
                    let before = io.observe(&target)?;
                    if let (Some(entry), Some(current)) = (&previous, &before) {
                        if !matches(entry, current) && !request.force {
                            continue;
                        }
                        if matches(entry, current)
                            && entry.source_version
                                == source_version(self.presets(), &category.name, file)?
                        {
                            continue;
                        }
                    }
                    if before.is_some() {
                        io.check_rollback_access(&target)?;
                    }
                    desired.push((file, target, previous, before));
                }
                if desired.is_empty() {
                    continue;
                }
                // Capture and decrypt the complete selected group, but write only reviewed targets.
                let operation = if request.operation == LifecycleOperation::Upgrade {
                    "upgrade"
                } else {
                    "install"
                };
                let start = releases.len();
                for mut release in self.app_file_release_requests(category, operation)? {
                    let release_root = Path::new(&release.workspace_path)
                        .parent()
                        .context("workspace parent missing")?
                        .to_owned();
                    let targets = desired
                        .iter()
                        .map(|(_, t, _, _)| t)
                        .collect::<BTreeSet<_>>();
                    release.release = release
                        .mappings()?
                        .iter()
                        .filter(|m| targets.contains(&release_root.join(&m.target)))
                        .map(|m| m.source.clone())
                        .collect();
                    if release.release.is_empty() {
                        continue;
                    }
                    total_ciphertext +=
                        release.ciphertexts.values().map(String::len).sum::<usize>();
                    ensure!(
                        total_ciphertext <= MAX_CIPHER_TOTAL,
                        "selected ciphertext exceeds 128 MiB"
                    );
                    release.released_mappings()?;
                    releases.push(release);
                }
                groups.push((category, desired, start..releases.len()));
            }
            if !releases.is_empty() {
                io.preflight_decryption(&releases).await?;
            }
            for (category, desired, range) in groups {
                let mut released = BTreeMap::new();
                for release in &releases[range] {
                    let bytes = io.decrypt(release).await?;
                    for file in &bytes {
                        ensure!(
                            file.len() <= MAX_FILE,
                            "secret provider file exceeds 16 MiB"
                        );
                        total_plaintext += file.len();
                        ensure!(
                            total_plaintext <= MAX_TOTAL,
                            "selected plaintext exceeds 64 MiB"
                        );
                    }
                    let mappings = release.released_mappings()?;
                    ensure!(
                        bytes.len() == mappings.len(),
                        "incomplete secret provider response"
                    );
                    let root = Path::new(&release.workspace_path)
                        .parent()
                        .context("workspace parent missing")?;
                    for (mapping, bytes) in mappings.into_iter().zip(bytes) {
                        released.insert(root.join(mapping.target), bytes);
                    }
                }
                for (file, target, previous, before) in desired {
                    let bytes = released
                        .remove(&target)
                        .context("secret provider omitted a file")?;
                    let fingerprint = io.fingerprint(&bytes)?;
                    if previous.is_none()
                        && let Some(current) = &before
                    {
                        ensure!(
                            current.fingerprint == fingerprint,
                            "existing secret differs from decrypted content; refusing adoption"
                        );
                    }
                    let permissions = io.resolve_permissions(&file.permissions);
                    let desired = SecretEntry {
                        category: category.name.clone(),
                        source: file.source.clone(),
                        target: target.clone(),
                        source_version: source_version(self.presets(), &category.name, file)?,
                        fingerprint,
                        permissions,
                    };
                    pending.push(Pending {
                        target,
                        previous,
                        before,
                        desired: Some(desired),
                        bytes: Some(bytes),
                    });
                }
            }
        }
        for entry in store.entries.iter().filter(|entry| selected(entry)) {
            if request.operation != LifecycleOperation::Uninstall
                && (!request.prune_stale
                    || active.contains(&(entry.category.clone(), entry.source.clone())))
            {
                continue;
            }
            if !plan.steps.iter().any(|s| {
                s.target == format!("app/{}", entry.category)
                    && s.resource.as_deref()
                        == Some(format!("secret:{}", entry.target.display()).as_str())
                    && s.action == crate::plan::PlanActionV1::Remove
            }) {
                continue;
            }
            let before = io.observe(&entry.target)?;
            if before.as_ref().is_some_and(|o| !matches(entry, o)) && !request.force {
                continue;
            }
            if before.is_some() {
                io.check_rollback_access(&entry.target)?;
            }
            pending.push(Pending {
                target: entry.target.clone(),
                previous: Some(entry.clone()),
                before,
                desired: None,
                bytes: None,
            });
        }
        for item in &pending {
            ensure!(
                io.observe(&rollback_path(&item.target))?.is_none(),
                "secret rollback path is occupied"
            );
        }
        Ok(Some(PreparedSecrets {
            pending,
            _paths: locks,
        }))
    }

    pub(crate) async fn apply_secrets(
        &self,
        prepared: Option<PreparedSecrets>,
        changed: &mut BTreeSet<String>,
    ) -> Result<BTreeSet<PathBuf>> {
        let mut single_effect = BTreeSet::new();
        let Some(prepared) = prepared.filter(|p| p.has_changes()) else {
            return Ok(single_effect);
        };
        let io = self.secret_provider().context("secret provider missing")?;
        let writes = prepared
            .pending
            .iter()
            .flat_map(|item| [item.target.clone(), rollback_path(&item.target)])
            .collect::<Vec<_>>();
        self.check_mirror_paths(&writes).await?;
        io.prepare_key()?;
        let mut store = SecretStore::load(io)?;
        for item in prepared.pending {
            self.verify_action_inputs().await?;
            ensure!(
                io.observe(&item.target)? == item.before,
                "secret target changed after review"
            );
            let mut journal = Journal {
                version: 2,
                target: item.target.clone(),
                rollback: rollback_path(&item.target),
                protected: item.before.as_ref().map(|before| SecretObservation {
                    permissions: io.resolve_permissions(&SecretFilePermissions {
                        uid: None,
                        gid: None,
                        mode: 0o600,
                    }),
                    ..before.clone()
                }),
                before: item.before,
                applied: None,
                previous: item.previous,
                desired: item.desired,
            };
            ensure!(
                io.observe(&journal.rollback)?.is_none(),
                "secret rollback path is occupied"
            );
            let paths = [&journal.target, &journal.rollback];
            self.check_mirror_paths(&paths).await?;
            io.save_state(JOURNAL, Some(&serde_json::to_vec(&journal)?))?;
            if let Some(protected) = &journal.protected {
                self.check_mirror_paths(&paths).await?;
                io.set_permissions(&journal.target, &protected.permissions)?;
                ensure!(
                    io.observe(&journal.target)?.as_ref() == Some(protected),
                    "secret changed while securing rollback"
                );
                self.check_mirror_paths(&paths).await?;
                io.rename(&journal.target, &journal.rollback)?;
            }
            if let (Some(bytes), Some(entry)) = (item.bytes.as_ref(), journal.desired.as_ref()) {
                self.check_mirror_paths(&paths).await?;
                io.create(&journal.target, bytes, &entry.permissions)?;
            }
            if let Some(entry) = &journal.desired {
                let observed = io
                    .observe(&journal.target)?
                    .context("secret disappeared before receipt commit")?;
                ensure!(
                    matches(entry, &observed),
                    "secret changed before receipt commit"
                );
                journal.applied = Some(observed);
                io.save_state(JOURNAL, Some(&serde_json::to_vec(&journal)?))?;
            } else {
                ensure!(
                    io.observe(&journal.target)?.is_none(),
                    "removed secret target was replaced"
                );
            }
            self.check_mirror_paths(&paths).await?;
            // With an identical receipt, the durable applied observation already proves commit.
            if journal.previous != journal.desired {
                store.entries.retain(|e| e.target != journal.target);
                store.entries.extend(journal.desired.clone());
                store.save(io)?;
            }
            if journal.previous == journal.desired
                || (journal.desired.is_none() && journal.before.is_none())
            {
                single_effect.insert(item.target);
            }
            if let Some(entry) = journal.desired.as_ref().or(journal.previous.as_ref()) {
                changed.insert(entry.category.clone());
            }
            ensure!(
                io.observe(&journal.target)? == journal.applied,
                "secret changed after receipt commit; recovery required"
            );
            if let Some(protected) = &journal.protected {
                let current = io
                    .observe(&journal.rollback)?
                    .context("secret rollback disappeared")?;
                ensure!(
                    current == *protected,
                    "secret rollback changed; recovery required"
                );
                self.check_mirror_paths(&paths).await?;
                io.remove(&journal.rollback)?;
            }
            self.check_mirror_paths(&paths).await?;
            io.save_state(JOURNAL, None)?;
        }
        Ok(single_effect)
    }

    async fn pending_secret_journal(&self) -> Result<Option<Journal>> {
        let Some(bytes) = self.secret_journal().await? else {
            return Ok(None);
        };
        Journal::parse(&bytes).map(Some)
    }

    pub(in crate::runtime) async fn pending_secret_file_paths(&self) -> Result<Vec<PathBuf>> {
        Ok(self
            .pending_secret_journal()
            .await?
            .map(|j| vec![j.target, j.rollback])
            .unwrap_or_default())
    }

    pub(in crate::runtime) fn verify_secret_recovery_key(&self) -> Result<()> {
        self.secret_observer()
            .ok_or(SecretObservationUnavailable)?
            .verify_recovery_key()
            .context(crate::runtime::RecoveryIssue::FingerprintKey)
    }

    async fn secret_recovery_facts(&self) -> Result<Option<RecoveryFacts>> {
        let Some(journal) = self.pending_secret_journal().await? else {
            return Ok(None);
        };
        self.verify_secret_recovery_key()?;
        let observer = self.secret_observer().ok_or(SecretObservationUnavailable)?;
        let store = SecretStore::read_with(|name| {
            let bytes = observer.state(name)?;
            // Removing the final entry persists an empty store. Losing the
            // entire store cannot prove that the removal committed.
            ensure!(
                journal.previous.is_none() || bytes.is_some(),
                "missing private App manifest during recovery"
            );
            Ok(bytes)
        })?;
        let receipt = store.entries.iter().find(|e| e.target == journal.target);
        let committed = receipt == journal.desired.as_ref()
            && (journal.previous != journal.desired || journal.applied.is_some());
        ensure!(
            committed || receipt == journal.previous.as_ref(),
            ReceiptConflict
        );
        let current = self.secret_observe(&journal.target).await?;
        let rollback = self.secret_observe(&journal.rollback).await?;
        Ok(Some(RecoveryFacts {
            journal,
            store,
            current,
            rollback,
            committed,
        }))
    }

    pub(crate) async fn plan_secret_recovery(&self) -> Result<Option<crate::plan::PlanV1>> {
        let Some(facts) = self.secret_recovery_facts().await? else {
            return Ok(None);
        };
        self.plan_secret_recovery_from_facts(&facts).await.map(Some)
    }

    async fn plan_secret_recovery_from_facts(
        &self,
        facts: &RecoveryFacts,
    ) -> Result<crate::plan::PlanV1> {
        use crate::plan::*;
        let RecoveryFacts {
            journal,
            store,
            current,
            rollback,
            committed,
        } = facts;
        let desired_matches = match (current, &journal.desired) {
            (None, None) => true,
            (Some(o), Some(e)) => matches(e, o),
            _ => false,
        };
        // A missing observation is not evidence of ownership. A crash (or failed
        // journal write) after creation leaves an indistinguishable replacement.
        let applied_matches = current == &journal.applied;
        let foreign_owner = self
            .foreign_claims_for_app()
            .await?
            .conflict(
                self.host(),
                &[journal.target.clone(), journal.rollback.clone()],
            )
            .await?
            .is_some();
        let safe = !foreign_owner
            && if *committed {
                desired_matches
                    && applied_matches
                    && (rollback.is_none() || rollback == &journal.protected)
            } else if rollback.is_none() {
                current == &journal.before
                    || current == &journal.protected
                    || (journal.before.is_none() && desired_matches && applied_matches)
            } else {
                rollback == &journal.protected
                    && (current.is_none() || (desired_matches && applied_matches))
            };
        let mut state = SnapshotDigestV1::builder("state:app-secret-recovery-v2");
        state.add_observation(
            "facts",
            serde_json::to_vec(&(journal, store, current, rollback))?,
        )?;
        let mut permissions = PermissionSetV1::default();
        for path in [
            &journal.target,
            &journal.rollback,
            &self.context().shine_dir.join(JOURNAL),
        ] {
            for access in [FilesystemAccessV1::Write, FilesystemAccessV1::Remove] {
                permissions.insert(PermissionV1::Filesystem {
                    access,
                    path: crate::runtime::review_path::review_path(self.context(), path),
                });
            }
        }
        if !journal.target.starts_with(&self.context().home_dir) {
            permissions.insert(PermissionV1::Administrator);
        }
        Ok(PlanV1::new(
            PlanOperationV1::AppRecovery,
            PlanInputsV1 {
                preset: self.presets().lifecycle_digest_v1()?,
                state: state.finish(),
            },
            vec![
                PlanStepV1::new(
                    "app",
                    Some("secret-operation"),
                    if safe {
                        PlanActionV1::Update
                    } else {
                        PlanActionV1::Blocked
                    },
                )
                .with_diagnostic_code(if safe {
                    "app_secret_recovery"
                } else {
                    "app_secret_recovery_conflict"
                }),
            ],
            permissions.clone(),
            &permissions,
            std::iter::empty::<String>(),
        ))
    }

    pub(crate) async fn recover_secrets(
        &self,
        approval: &crate::plan::PlanApprovalV1,
    ) -> Result<crate::runtime::AppRecoveryReportV1> {
        let io = self.secret_provider().context("secret provider missing")?;
        let Some(RecoveryFacts { journal, .. }) = self.secret_recovery_facts().await? else {
            bail!("no secret recovery journal");
        };
        self.check_mirror_paths(&[&journal.target, &journal.rollback])
            .await?;
        let _paths = io.lock_paths(&[journal.target.clone(), journal.rollback.clone()])?;
        self.verify_configuration().await?;
        let facts = self
            .secret_recovery_facts()
            .await?
            .context("secret journal disappeared")?;
        ensure!(
            journal.target == facts.journal.target,
            crate::plan::PlanApprovalError::PlanChanged
        );
        approval.validate(&self.plan_secret_recovery_from_facts(&facts).await?)?;
        // A later observation may veto the reviewed facts, never replace them.
        ensure!(
            self.secret_recovery_facts().await?.as_ref() == Some(&facts),
            crate::plan::PlanApprovalError::PlanChanged
        );
        let RecoveryFacts {
            journal,
            current,
            rollback,
            committed,
            ..
        } = facts;
        let paths = [&journal.target, &journal.rollback];
        self.check_mirror_paths(&paths).await?;
        let mut summary = crate::runtime::RecoverySummary::default();
        let verify = |target: Option<&SecretObservation>,
                      backup: Option<&SecretObservation>|
         -> Result<()> {
            ensure!(
                io.observe(&journal.target)?.as_ref() == target
                    && io.observe(&journal.rollback)?.as_ref() == backup,
                crate::plan::PlanApprovalError::PlanChanged
            );
            Ok(())
        };
        if committed {
            if rollback.is_some() {
                io.remove(&journal.rollback)?;
                summary.committed_cleanup = 1;
            }
        } else if let Some(before) = &journal.before {
            if rollback.is_some() {
                if current.is_some() {
                    io.remove(&journal.target)?;
                }
                self.check_mirror_paths(&paths).await?;
                verify(None, rollback.as_ref())?;
                io.rename(&journal.rollback, &journal.target)?;
                summary.rolled_back = 1;
            }
            let restored = rollback.as_ref().or(current.as_ref());
            if restored != Some(before) {
                self.check_mirror_paths(&paths).await?;
                verify(restored, None)?;
                io.set_permissions(&journal.target, &before.permissions)?;
                summary.rolled_back = 1;
            }
        } else if current.is_some() {
            io.remove(&journal.target)?;
            summary.rolled_back = 1;
        }
        self.check_mirror_paths(&paths).await?;
        verify(
            if committed {
                current.as_ref()
            } else {
                journal.before.as_ref()
            },
            None,
        )?;
        io.save_state(JOURNAL, None)?;
        Ok(crate::runtime::AppRecoveryReportV1 {
            operation_id: "app-secret-operation".into(),
            private_files: true,
            summary,
            rolled_back_actions: if committed {
                Vec::new()
            } else {
                vec!["secret-file".into()]
            },
        })
    }
}

impl<H> CoreRuntime<H> {
    pub(crate) fn secret_report_rows(
        &self,
        plan: &crate::plan::PlanV1,
        preview: bool,
    ) -> Result<Vec<crate::runtime::AppFileLifecycleReport>> {
        use crate::lifecycle::LifecycleStatus as Status;
        use crate::plan::PlanActionV1;
        use crate::runtime::{AppFileAction as Action, AppFileLifecycleReport};
        let mut rows = Vec::new();
        for step in &plan.steps {
            let Some(resource) = step
                .resource
                .as_deref()
                .and_then(|s| s.strip_prefix("secret:"))
            else {
                continue;
            };
            let Some(category) = step.target.strip_prefix("app/") else {
                continue;
            };
            let destination = if Path::new(resource).is_absolute() {
                PathBuf::from(resource)
            } else {
                let categories = self.app_categories(Some(category))?;
                self.secret_destination(
                    categories
                        .first()
                        .context("secret report category missing")?,
                    Path::new(resource),
                )?
            };
            let (action, status) = match step.action {
                PlanActionV1::Create | PlanActionV1::Update if preview => {
                    (Action::PreviewInstall, Status::Previewed)
                }
                PlanActionV1::Create | PlanActionV1::Update => (Action::Installed, Status::Changed),
                PlanActionV1::Remove if preview => (Action::PreviewRemove, Status::Previewed),
                PlanActionV1::Remove => (Action::Removed, Status::Changed),
                PlanActionV1::Preserve | PlanActionV1::Blocked => {
                    (Action::UserModified, Status::Preserved)
                }
                _ => (Action::Unchanged, Status::Skipped),
            };
            rows.push(AppFileLifecycleReport {
                category: category.into(),
                source: PathBuf::from(format!("secret:{resource}")),
                destination,
                transforms: vec!["secret-file".into()],
                backup: None,
                uninstall_strategy: None,
                restart_hint: None,
                generator_error: None,
                error: None,
                status,
                action,
            });
        }
        Ok(rows)
    }
    pub(crate) fn secret_report_outcome(
        &self,
        row: &crate::runtime::AppFileLifecycleReport,
        single_effect: &BTreeSet<PathBuf>,
    ) -> crate::lifecycle::LifecycleOutcomeV1 {
        use crate::lifecycle::{LifecycleEffect as Effect, LifecycleOutcomeV1};
        use crate::runtime::AppFileAction;
        let effects = match row.action {
            AppFileAction::Removed if single_effect.contains(&row.destination) => {
                vec![Effect::ReceiptRemoved]
            }
            AppFileAction::Installed if single_effect.contains(&row.destination) => {
                vec![Effect::ResourceWritten]
            }
            AppFileAction::Installed => vec![Effect::ResourceWritten, Effect::ReceiptWritten],
            AppFileAction::Removed => vec![Effect::ResourceRemoved, Effect::ReceiptRemoved],
            AppFileAction::UserModified => vec![Effect::UserResourcePreserved],
            AppFileAction::PreviewInstall => vec![Effect::ResourceWritePreviewed],
            AppFileAction::PreviewRemove => vec![Effect::ResourceRemovePreviewed],
            _ => Vec::new(),
        };
        LifecycleOutcomeV1::new(
            format!("app/{}", row.category),
            Some(row.source.display().to_string()),
            row.status,
            effects,
        )
        .with_diagnostic_code("app_secret_file")
    }
}

impl<H: crate::runtime::FileSystemObservationHost> CoreRuntime<H> {
    pub(crate) async fn inspect_secret_files(
        &self,
        categories: &[AppCategory],
        manifest: &crate::install::AppManifest,
        store: &SecretStore,
        installed: &BTreeSet<String>,
    ) -> Result<Vec<crate::runtime::AppFileInspection>> {
        use crate::runtime::{AppFileInspection, InspectionChange, InspectionFileStatus as Status};
        use SecretFileState as State;
        if categories.iter().all(|c| c.secret_files.is_empty()) {
            return Ok(Vec::new());
        }
        let observer = self.secret_observer().ok_or(SecretObservationUnavailable)?;
        let mut result = Vec::new();
        for category in categories {
            for file in &category.secret_files {
                let destination = self.secret_destination(category, &file.target)?;
                let entry = store
                    .entries
                    .iter()
                    .find(|e| e.category == category.name && e.source == file.source);
                let state = if !installed.contains(&category.name) {
                    State::NotInstalled
                } else if self.secret_destination_conflict(
                    manifest,
                    store,
                    &category.name,
                    file,
                    &destination,
                    entry,
                ) {
                    State::Conflict
                } else if file.auto_decrypt && observer.exists(&rollback_path(&destination))? {
                    State::RollbackOccupied
                } else if let Some(entry) = entry {
                    let version = file
                        .auto_decrypt
                        .then(|| source_version(self.presets(), &category.name, file))
                        .transpose()?;
                    State::owned(
                        entry,
                        observer.observe(&destination)?.as_ref(),
                        version.as_deref(),
                    )
                } else if file.auto_decrypt {
                    State::unowned(observer.exists(&destination)?)
                } else {
                    State::Manual
                };
                let status = match state {
                    State::NotInstalled => Status::NotInstalled,
                    State::Manual | State::Current => Status::UpToDate,
                    State::Create | State::Verify | State::Update => Status::UpdateAvail,
                    State::Missing { .. } => Status::Missing,
                    State::Modified => Status::UserModified,
                    State::Conflict | State::RollbackOccupied => Status::DestinationConflict,
                };
                result.push(AppFileInspection {
                    source_path: self.preset_source_path("app", &category.name, &file.source),
                    category: category.clone(),
                    file: AppFile {
                        source_rel: PathBuf::from(format!("secret:{}", file.target.display())),
                        target_rel: file.target.clone(),
                        destination_root: None,
                        description: Some("Managed secret file (content redacted)".into()),
                        display_name: None,
                        legacy_dest_annotation: None,
                        transforms: Vec::new(),
                        install_strategy: AppInstallStrategy::Copy,
                        requires_admin: file.permissions.uid.is_some(),
                        restart_hint: None,
                        generator: None,
                    },
                    destination: Some(destination),
                    status,
                    category_install_blocked: false,
                    manual: None,
                    secret: Some(state),
                    manifest_entry: None,
                    desired_content: None,
                    current_content: None,
                    changes: match state {
                        State::Update => vec![InspectionChange::ContentChanged],
                        _ => Vec::new(),
                    },
                    code_analysis: None,
                    generator_trust_sources: Default::default(),
                    assessment_error: None,
                    assessment_diagnostic: Some("app_secret_content_redacted"),
                });
            }
        }
        Ok(result)
    }
}
