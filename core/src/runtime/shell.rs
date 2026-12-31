mod metadata;
use crate::runtime::metadata_diagnostic::COMPATIBILITY_HINT;
pub use metadata::shell_catalog_command_names;
use metadata::{ShellCategoryToml, normalize_shell_metadata_source, shell_logical_path};
pub(super) use metadata::{is_native_shell_script, validate_declared_shell_sources};
mod cache;
pub(super) use cache::CacheDecision;
mod delivery;
mod inspect;
mod lifecycle;
mod rendered;
use delivery::{ShellSourceLayout, source_transforms};

use super::launcher::{
    prepare_launcher_resources, prepared_launcher_resource_is_exact,
    probe_managed_command_with_host, uses_native_cmd_literal_path,
};
use super::metadata_diagnostic::{MetadataDiagnosticError, MetadataDiagnosticKind};
use super::shell_action_executor::{
    PreviousLauncher, ShellCacheRemoval, ShellCacheReplacement, ShellCacheReplacementFile,
    ShellLauncherCreation, ShellLauncherRemoval, ShellLauncherUpdate, ShellLegacyLauncherRemoval,
    ShellProfilePreparedFile, ShellProfileReconciliation, ShellReceiptRemoval,
    ShellReceiptTransition, ShellRenderedFileRemoval, ShellRenderedFileReplacement,
    ShellSharedReplacements, ShellSnapshotFile, ShellSnapshotRemoval, ShellSnapshotReplacement,
};
use super::{
    CoreRuntime, FileKind, FileSystemHost, FileSystemObservationHost, LinkConflict,
    LinkConflictKind, LinkReport, LinkSpec, PathUpdateStatus, PrivilegedFileSystemHost,
    ShellConfigUpdate, ShellProfileRemoval, UnlinkReport, command_path_for_name,
    link_executables_with_host, unlink_managed_command_with_host,
};
use crate::action::{
    ShellFileIdentityV1, ShellProfileFileOwnershipV1, managed_file_rollback_path,
    shell_snapshot_rollback_path,
};
use crate::lifecycle::{
    LifecycleEffect, LifecycleOperation, LifecycleOutcomeV1, LifecycleResultV1, LifecycleStatus,
};
use crate::permission::PermissionDeclarationV1;
use crate::plan::PlanApprovalV1;
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::str::FromStr;

#[derive(Default)]
pub(crate) struct ShellDeploymentInputs {
    pub(super) rendered: BTreeMap<PathBuf, Option<ShellFileIdentityV1>>,
    pub(super) launchers: BTreeMap<String, PreviousLauncher>,
    // Only selected commands tied by a common rendering share an upgrade transaction.
    pub(super) render_groups: Vec<BTreeSet<String>>,
    pub(super) unrecorded: super::launcher::UnrecordedLaunchers,
}

pub const SHELL_MANIFEST_FILE: &str = "shell-manifest.toml";
pub const SHELL_MANIFEST_SCHEMA_VERSION: u32 = 3;
const HISTORICAL_SHELL_SCHEMA: u32 = 2;
#[cfg(test)]
pub use crate::action::shell_receipt::{LIVE_BUN_LAUNCHER_FORMAT, NATIVE_CMD_LAUNCHER_FORMAT};
use crate::action::shell_receipt::{
    LauncherFormat, ReceiptDependencies, ReceiptRuntime, ShellReceiptConfiguration,
};

#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum ExternalShellMode {
    #[default]
    Snapshot,
    Live,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LinkRuntime {
    #[default]
    Native,
    Bun,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum BunDependencyMode {
    #[default]
    Disabled,
    Locked,
}

impl BunDependencyMode {
    pub const fn as_manifest_value(self) -> Option<&'static str> {
        match self {
            Self::Disabled => None,
            Self::Locked => Some("locked"),
        }
    }

    pub const fn install_arg(self) -> &'static str {
        match self {
            Self::Disabled => "--no-install",
            Self::Locked => "--install=fallback",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct BunRuntimeSpec {
    pub dependency_mode: BunDependencyMode,
    pub dependency_hash: Option<u64>,
}

fn receipt_configuration(
    entry: &ShellManifestEntry,
) -> Result<crate::action::shell_receipt::ValidatedShellConfiguration> {
    ShellReceiptConfiguration {
        format: entry.launcher_format.as_deref(),
        config_dir: entry.launcher_config_dir.as_deref(),
        mode: match entry.mode {
            ExternalShellMode::Snapshot => "snapshot",
            ExternalShellMode::Live => "live",
        },
        runtime: &entry.runtime,
        source: &entry.source_path,
        transforms: &entry.transforms,
        needs_source: entry.needs_source,
        dependencies: entry.bun_dependencies.as_deref(),
    }
    .validate()
}

pub(crate) fn shell_link_spec_from_manifest_entry(entry: &ShellManifestEntry) -> Result<LinkSpec> {
    let delivery = receipt_configuration(entry)?;
    let runtime = match delivery.runtime {
        ReceiptRuntime::Native => LinkRuntime::Native,
        ReceiptRuntime::Bun => LinkRuntime::Bun,
    };
    let bun_dependencies = match delivery.dependencies {
        ReceiptDependencies::Disabled => BunDependencyMode::Disabled,
        ReceiptDependencies::Locked => BunDependencyMode::Locked,
    };
    let source = if entry.transforms.is_empty() {
        entry.source_path.clone()
    } else {
        entry.rendered_path.clone()
    };
    let render_target = (entry.mode == ExternalShellMode::Live && !entry.transforms.is_empty())
        .then(|| format!("shell/{}/{}", entry.category, entry.command));
    Ok(LinkSpec {
        format: delivery.format,
        source,
        link_name: OsString::from(&entry.command),
        runtime,
        bun_dependencies,
        env: entry.env.clone(),
        render_target,
    })
}

#[derive(Debug, Clone, Copy, Eq, PartialEq, Serialize, Deserialize)]
pub enum ShellType {
    Bash,
    Fish,
    Zsh,
    PowerShell,
    Elvish,
}

impl ShellType {
    pub const ALL: [Self; 5] = [
        Self::Bash,
        Self::Zsh,
        Self::Fish,
        Self::PowerShell,
        Self::Elvish,
    ];
}

impl FromStr for ShellType {
    type Err = anyhow::Error;

    fn from_str(value: &str) -> Result<Self> {
        let shell_name = value
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or(value)
            .to_ascii_lowercase();
        match shell_name.trim_end_matches(".exe") {
            "bash" => Ok(Self::Bash),
            "fish" => Ok(Self::Fish),
            "zsh" => Ok(Self::Zsh),
            "powershell" | "pwsh" => Ok(Self::PowerShell),
            "elvish" => Ok(Self::Elvish),
            _ => bail!("Unknown shell item type: {value}"),
        }
    }
}

impl From<ShellType> for &'static str {
    fn from(value: ShellType) -> Self {
        match value {
            ShellType::Bash => "bash",
            ShellType::Fish => "fish",
            ShellType::Zsh => "zsh",
            ShellType::PowerShell => "powershell",
            ShellType::Elvish => "elvish",
        }
    }
}

impl Default for ShellType {
    fn default() -> Self {
        if cfg!(windows) {
            Self::PowerShell
        } else {
            Self::Zsh
        }
    }
}

#[derive(Debug, Clone)]
pub struct ShellCategory {
    pub name: String,
    pub description: Option<String>,
    pub files: Vec<ShellFile>,
    pub uses_metadata: bool,
}

#[derive(Debug, Clone)]
pub struct ShellFile {
    pub source_rel: PathBuf,
    pub command_name: String,
    pub description: Vec<String>,
    pub needs_source: bool,
    pub runtime: LinkRuntime,
    pub transforms: Vec<String>,
    pub env: Vec<crate::env::EnvVarSpec>,
    pub permissions: Option<PermissionDeclarationV1>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ShellScriptTemplate {
    pub source_path: PathBuf,
    pub rendered_path: PathBuf,
    pub display_name: String,
    pub transforms: Vec<String>,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ShellTemplateReport {
    pub updated: Vec<String>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ShellManifestUpdateScope {
    Categories,
    Commands,
}

impl ShellManifestUpdateScope {
    pub(in crate::runtime) fn for_selection(target: Option<&ShellTarget<'_>>) -> Self {
        if target.is_some_and(|target| target.command.is_some()) {
            Self::Commands
        } else {
            Self::Categories
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ShellCacheRequest {
    pub prefix: String,
    pub dry_run: bool,
    pub remove: bool,
    pub overwrite: bool,
    pub purge: bool,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ShellCacheReport {
    pub created: Vec<PathBuf>,
    pub skipped: Vec<PathBuf>,
    pub overwritten: Vec<PathBuf>,
    pub removed: Vec<PathBuf>,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ShellLifecycleRequest {
    pub target: Option<String>,
    pub dry_run: bool,
    pub force: bool,
}

pub struct ShellLifecycleReport {
    pub categories: Vec<ShellCategory>,
    pub cache: ShellCacheReport,
    pub snapshots_updated: usize,
    pub templates: ShellTemplateReport,
    pub links: LinkReport,
    pub profile: Option<ShellConfigUpdate>,
    pub source_commands: Vec<String>,
    pub planned_links: Vec<(String, PathBuf, PathBuf)>,
    pub lifecycle: LifecycleResultV1,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ShellCompletionReport {
    pub source_commands: Vec<String>,
    pub profile: ShellConfigUpdate,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ShellUpgradeRequest {
    pub category: Option<String>,
}

pub struct ShellUpgradeLifecycleReport {
    pub runs: Vec<ShellLifecycleReport>,
    pub updated_targets: Vec<String>,
    pub updated_categories: Vec<String>,
    pub lifecycle: LifecycleResultV1,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ShellUninstallRequest {
    pub target: Option<String>,
    pub dry_run: bool,
    pub purge: bool,
}

pub struct ShellUninstallReport {
    pub links: UnlinkReport,
    pub cache: ShellCacheReport,
    pub profile: Option<ShellProfileRemoval>,
    pub lifecycle: LifecycleResultV1,
}

pub(crate) fn has_template_annotation(content: &[u8]) -> bool {
    let Ok(text) = std::str::from_utf8(content) else {
        return false;
    };
    for line in text.lines() {
        if line.starts_with("#!") {
            continue;
        }
        let trimmed = line.trim_start();
        if trimmed == "# shine-template: true" {
            return true;
        }
        if !trimmed.starts_with('#') && !trimmed.is_empty() {
            break;
        }
    }
    false
}

fn empty_link_report() -> LinkReport {
    LinkReport {
        created: Vec::new(),
        skipped: Vec::new(),
        conflicts: Vec::new(),
        overwritten: Vec::new(),
    }
}

fn empty_unlink_report() -> UnlinkReport {
    UnlinkReport {
        removed: Vec::new(),
        skipped: Vec::new(),
    }
}

fn embedded_shell_cache_mode(logical: &str) -> Option<u32> {
    #[cfg(unix)]
    {
        Some(if logical.ends_with(".sh") {
            0o100755
        } else {
            0o100644
        })
    }
    #[cfg(not(unix))]
    {
        let _ = logical;
        None
    }
}

/// Command name to the canonical target when sourcing requires a fresh Live render.
pub(super) type ProfileCommands = BTreeMap<String, Option<String>>;

impl ShellManifestEntry {
    pub(super) fn profile_live_target(&self) -> Option<String> {
        (self.mode == ExternalShellMode::Live && !self.transforms.is_empty())
            .then(|| canonical_target(self))
    }
}

impl<H: FileSystemObservationHost> CoreRuntime<H> {
    pub async fn installed_shell_source_commands(
        &self,
        category: Option<&str>,
    ) -> Result<Vec<String>> {
        Ok(self
            .installed_profile_commands(category)
            .await?
            .into_keys()
            .collect())
    }

    pub(super) async fn installed_profile_commands(
        &self,
        category: Option<&str>,
    ) -> Result<ProfileCommands> {
        let manifest =
            load_shell_manifest_with_host(self.host(), &self.context().shine_dir).await?;
        let mut commands = ProfileCommands::new();
        for entry in manifest.entries {
            if !entry.needs_source || category.is_some_and(|value| value != entry.category) {
                continue;
            }
            let launcher = command_path_for_name(
                &self.context().bin_dir,
                std::ffi::OsStr::new(&entry.command),
            );
            match self.host().metadata(&launcher).await {
                Ok(_) => {
                    commands.insert(entry.command.clone(), entry.profile_live_target());
                }
                Err(error) if error.is_not_found() => {}
                Err(error) => {
                    return Err(error.into_anyhow("inspecting installed shell launcher"));
                }
            }
        }
        Ok(commands)
    }
}

impl<H: FileSystemHost + PrivilegedFileSystemHost> CoreRuntime<H> {
    pub async fn install_shell_completion(&self, force: bool) -> Result<ShellCompletionReport> {
        let mut outputs = self.context().shell_config_paths.clone();
        outputs.push(super::managed_shell_profile_path(
            &self.context().shine_dir,
            self.context().shell,
        ));
        self.check_mirror_paths(&outputs).await?;
        let _file_guard = self.acquire_app_lifecycle_operation().await?;
        let _lifecycle_guard = self.acquire_shell_lifecycle_operation().await?;
        if self.shell_operation_journal_bytes().await?.is_some() {
            bail!(
                "an interrupted Shell operation must be recovered with 'shine shell recover' before installing completions"
            );
        }
        let source_commands = self.installed_profile_commands(None).await?;
        let profile = self.install_shell_profile(force, &source_commands).await?;
        Ok(ShellCompletionReport {
            source_commands: source_commands.into_keys().collect(),
            profile,
        })
    }

    pub(in crate::runtime) async fn validate_shell_category_snapshot(
        &self,
        category: &str,
    ) -> Result<bool> {
        let metadata = format!("shell/{category}/shine.toml");
        let has_metadata = self.presets().file(&metadata).is_some();
        let categories = self.shell_categories(Some(category))?;
        for category in &categories {
            let mut commands = BTreeSet::new();
            for file in &category.files {
                if !commands.insert(file.command_name.clone()) {
                    bail!(MetadataDiagnosticError::new(
                        MetadataDiagnosticKind::DuplicateCommand,
                        format!(
                            "shell/{} declares command `{}` more than once",
                            category.name, file.command_name
                        ),
                    ));
                }
                if file.runtime == LinkRuntime::Bun {
                    self.shell_bun_runtime_spec(&category.name, file)?;
                }
            }
        }
        Ok(has_metadata)
    }

    /// Upgrade only commands recorded as installed. Category-targeted upgrade
    /// never widens into uninstalled siblings.
    pub(crate) async fn upgrade_shells(
        &self,
        request: ShellUpgradeRequest,
        approval: &PlanApprovalV1,
        deployment_inputs: &mut ShellDeploymentInputs,
    ) -> Result<ShellUpgradeLifecycleReport> {
        let manifest =
            load_shell_manifest_with_host(self.host(), &self.context().shine_dir).await?;
        let selection = request
            .category
            .as_deref()
            .map(parse_shell_lifecycle_target)
            .transpose()?;
        let mut targets = manifest
            .entries
            .iter()
            .filter(|entry| {
                selection.as_ref().is_none_or(|target| {
                    entry.category == target.category
                        && target
                            .command
                            .is_none_or(|command| entry.command == command)
                })
            })
            .map(|entry| (entry.category.clone(), entry.command.clone()))
            .collect::<BTreeSet<_>>();
        // Legacy installs predate the Shell receipt. Recover only launchers
        // whose target is inside a captured Shine/preset-managed root.
        let available_categories =
            self.shell_categories_or_missing(selection.as_ref().map(|target| target.category))?;
        let available = available_categories
            .iter()
            .flat_map(|category| {
                category
                    .files
                    .iter()
                    .map(|file| (category.name.clone(), file.command_name.clone()))
            })
            .collect::<BTreeSet<_>>();
        for category in available_categories {
            for file in category.files {
                if selection
                    .as_ref()
                    .and_then(|target| target.command)
                    .is_some_and(|command| command != file.command_name)
                {
                    continue;
                }
                let roots = self.shell_managed_roots(&category.name, None);
                let probe = unlink_managed_command_with_host(
                    &self.io(),
                    &self.context().bin_dir,
                    std::ffi::OsStr::new(&file.command_name),
                    &roots,
                    true,
                )
                .await?;
                if !probe.removed.is_empty() {
                    targets.insert((category.name.clone(), file.command_name));
                }
            }
        }
        if let Some(category) = &request.category
            && targets.is_empty()
        {
            bail!("shell preset is not installed: {category}");
        }
        let mut report = ShellUpgradeLifecycleReport {
            runs: Vec::new(),
            updated_targets: Vec::new(),
            updated_categories: Vec::new(),
            lifecycle: LifecycleResultV1::new(LifecycleOperation::Upgrade, false),
        };
        let mut updated_categories = BTreeSet::new();
        while let Some((category, command)) = targets.pop_first() {
            let target = format!("{category}/{command}");
            if !available.contains(&(category.clone(), command.clone())) {
                report.lifecycle.push(
                    LifecycleOutcomeV1::new(
                        format!("shell/{target}"),
                        None::<String>,
                        LifecycleStatus::Preserved,
                        vec![LifecycleEffect::ManagedResourcePreserved],
                    )
                    .with_diagnostic_code("shell_preset_missing"),
                );
                continue;
            }
            let run = self
                .reconcile_shell_deployment(
                    ShellLifecycleRequest {
                        target: Some(target.clone()),
                        dry_run: false,
                        force: true,
                    },
                    LifecycleOperation::Upgrade,
                    approval,
                    deployment_inputs,
                )
                .await?;
            for file in run.categories.iter().flat_map(|c| &c.files) {
                targets.remove(&(category.clone(), file.command_name.clone()));
                let name = format!("{category}/{}", file.command_name);
                let canonical = format!("shell/{name}");
                if run.lifecycle.outcomes.iter().any(|outcome| {
                    outcome.target == canonical && outcome.status == LifecycleStatus::Changed
                }) {
                    report.updated_targets.push(name);
                    updated_categories.insert(category.clone());
                }
            }
            report
                .lifecycle
                .outcomes
                .extend(run.lifecycle.outcomes.iter().cloned());
            report.runs.push(run);
        }
        report.updated_targets.sort();
        report.updated_categories = updated_categories.into_iter().collect();
        Ok(report)
    }

    fn shell_managed_roots(
        &self,
        category: &str,
        entry: Option<&ShellManifestEntry>,
    ) -> Vec<PathBuf> {
        shell_managed_roots(self.context(), category, entry)
    }

    async fn shell_link_specs(&self, categories: &[ShellCategory]) -> Result<Vec<LinkSpec>> {
        let mut specs = Vec::new();
        for category in categories {
            for file in &category.files {
                let logical = format!(
                    "shell/{}/{}",
                    category.name,
                    shell_logical_path(&file.source_rel)
                );
                let bytes = self.presets().get(&logical).unwrap_or_default();
                let layout = self.shell_source_layout(&category.name, file, bytes);
                specs.push(
                    self.desired_shell_delivery(&category.name, file, layout)?
                        .spec,
                );
            }
        }
        Ok(specs)
    }
}

pub(super) async fn probe_shell_launcher(
    host: &impl super::FileSystemObservationHost,
    context: &super::RuntimeContext,
    category: &str,
    command: &str,
    entry: Option<&ShellManifestEntry>,
) -> Result<super::launcher::ManagedLauncherProbe> {
    let mut roots = shell_managed_roots(context, category, entry);
    let probe =
        probe_managed_command_with_host(host, &context.bin_dir, command.as_ref(), &roots).await?;
    // Retain upgrade repair of receipt-backed legacy symlinks inside Shine's own
    // roots. Do not broaden the ownership proof for regular launcher files.
    if entry.is_some() && !probe.conflicts.is_empty() {
        let mut only_symlinks = true;
        for path in &probe.conflicts {
            only_symlinks &= host
                .metadata(path)
                .await
                .is_ok_and(|metadata| metadata.kind == FileKind::Symlink);
        }
        if only_symlinks {
            roots.push(context.shine_dir.clone());
            roots.push(context.presets_dir.clone());
            return probe_managed_command_with_host(
                host,
                &context.bin_dir,
                command.as_ref(),
                &roots,
            )
            .await;
        }
    }
    Ok(probe)
}

pub(super) fn shell_managed_roots(
    context: &super::RuntimeContext,
    category: &str,
    entry: Option<&ShellManifestEntry>,
) -> Vec<PathBuf> {
    let mut roots = planned_shell_managed_roots(context, category);
    if let Some(entry) = entry {
        roots.push(entry.source_path.clone());
        roots.push(entry.rendered_path.clone());
    }
    roots
}

pub(super) fn planned_shell_managed_roots(
    context: &super::RuntimeContext,
    category: &str,
) -> Vec<PathBuf> {
    let mut roots = vec![
        context.presets_dir.join("shell").join(category),
        context
            .shine_dir
            .join(super::file_claims::SHELL_OUTPUT)
            .join(category),
        context.shine_dir.join("installed/shell").join(category),
    ];
    if let Some(overlay) = &context.overlay_dir {
        roots.push(overlay.join("shell").join(category));
    }
    roots
}

impl<H> CoreRuntime<H> {
    pub(super) fn shell_snapshot_identities(
        &self,
        category: &str,
    ) -> BTreeMap<PathBuf, (u64, bool)> {
        let prefix = format!("shell/{category}/");
        self.presets()
            .iter_files()
            .filter_map(|(logical, bytes)| {
                logical.strip_prefix(&prefix).map(|relative| {
                    (
                        PathBuf::from(relative),
                        (
                            crate::install::hash_content(bytes),
                            cfg!(unix)
                                && self
                                    .presets()
                                    .file(logical)
                                    .is_some_and(|file| file.executable),
                        ),
                    )
                })
            })
            .collect()
    }

    pub(in crate::runtime) fn validate_shell_snapshot(
        &self,
        categories: &[ShellCategory],
    ) -> Result<()> {
        if !self.context().is_external_presets
            || self.context().external_shell_mode != ExternalShellMode::Snapshot
        {
            return Ok(());
        }
        self.presets().check_tree_paths()?;
        for category in categories {
            for file in &category.files {
                let logical = format!(
                    "shell/{}/{}",
                    category.name,
                    shell_logical_path(&file.source_rel)
                );
                let bytes = self
                    .presets()
                    .get(&logical)
                    .with_context(|| format!("missing Shell snapshot member {logical:?}"))?;
                let transforms = source_transforms(file, bytes);
                if !transforms.is_empty() {
                    crate::install::apply_transforms(&transforms, bytes, &self.context().env)
                        .with_context(|| {
                            format!("validating transformed shell source {logical:?}")
                        })?;
                }
            }
        }
        Ok(())
    }

    pub(super) fn shell_snapshot_files(&self, category: &str) -> Vec<ShellSnapshotFile> {
        let prefix = format!("shell/{category}/");
        self.presets()
            .iter_files()
            .filter_map(|(logical, bytes)| {
                logical
                    .strip_prefix(&prefix)
                    .map(|relative| ShellSnapshotFile {
                        relative_path: PathBuf::from(relative),
                        bytes: bytes.clone(),
                        executable: self
                            .presets()
                            .file(logical)
                            .is_some_and(|file| file.executable),
                    })
            })
            .collect()
    }

    pub(super) fn shell_deployment_source_path(
        &self,
        category: &str,
        source_rel: &Path,
    ) -> PathBuf {
        if self.context().is_external_presets
            && self.context().external_shell_mode == ExternalShellMode::Snapshot
        {
            self.context()
                .shine_dir
                .join("installed/shell")
                .join(category)
                .join(source_rel)
        } else {
            self.preset_source_path("shell", category, source_rel)
        }
    }

    pub(super) fn shell_rendered_path(&self, category: &str, source_rel: &Path) -> PathBuf {
        self.context()
            .shine_dir
            .join(super::file_claims::SHELL_OUTPUT)
            .join(category)
            .join(source_rel)
    }

    pub(in crate::runtime) fn shell_bun_runtime_spec(
        &self,
        category: &str,
        file: &ShellFile,
    ) -> Result<BunRuntimeSpec> {
        // Validate for authoring and delivery, leaving historical receipts readable for removal.
        crate::env::validate_shell_env_targets(&file.env, self.context().platform)?;
        self.shell_bun_runtime_spec_inner(category, file)
            .map_err(|error| {
                MetadataDiagnosticError::wrap(MetadataDiagnosticKind::BunDependencyPolicy, error)
            })
    }

    fn shell_bun_runtime_spec_inner(
        &self,
        category: &str,
        file: &ShellFile,
    ) -> Result<BunRuntimeSpec> {
        if file.runtime != LinkRuntime::Bun {
            return Ok(BunRuntimeSpec::default());
        }
        let logical = format!("shell/{category}/{}", shell_logical_path(&file.source_rel));
        let Some(source) = self.presets().file(&logical) else {
            if !self.context().is_external_presets {
                return Ok(BunRuntimeSpec::default());
            }
            bail!("Bun shell source missing from snapshot");
        };
        if source.origin.source_kind == super::PresetSourceKind::Embedded {
            return Ok(BunRuntimeSpec::default());
        }
        let package_key = format!("shell/{category}/package.json");
        let lock_key = format!("shell/{category}/bun.lock");
        let package = self
            .presets()
            .file(&package_key)
            .filter(|file| file.origin.source_kind == source.origin.source_kind);
        let lock = self
            .presets()
            .file(&lock_key)
            .filter(|file| file.origin.source_kind == source.origin.source_kind);
        match (package, lock) {
            (None, None) => Ok(BunRuntimeSpec::default()),
            (Some(_), None) => bail!(
                "external Bun preset dependency declaration requires bun.lock beside package.json"
            ),
            (None, Some(_)) => {
                bail!("external Bun preset dependency lock requires package.json beside bun.lock")
            }
            (Some(package), Some(lock)) => {
                let parsed: serde_json::Value =
                    serde_json::from_slice(&package.bytes).context("parsing Bun preset package")?;
                if parsed.get("trustedDependencies").is_some() {
                    bail!("external Bun preset package must not declare trustedDependencies");
                }
                let mut bytes = package.bytes.clone();
                bytes.push(0);
                bytes.extend_from_slice(&lock.bytes);
                Ok(BunRuntimeSpec {
                    dependency_mode: BunDependencyMode::Locked,
                    dependency_hash: Some(crate::install::hash_content(&bytes)),
                })
            }
        }
    }
}

impl<H: FileSystemHost> CoreRuntime<H> {
    pub(in crate::runtime) async fn effective_shell_transforms(
        &self,
        file: &ShellFile,
        source: &Path,
    ) -> Result<Vec<String>> {
        if !file.transforms.is_empty() {
            return Ok(file.transforms.clone());
        }
        let bytes = self
            .host()
            .read(source)
            .await
            .map_err(|error| error.into_anyhow("reading shell source"))?;
        Ok(source_transforms(file, &bytes))
    }

    pub(in crate::runtime) async fn prepare_shell_snapshots(
        &self,
        categories: &[ShellCategory],
        manifest: &ShellManifest,
    ) -> Result<(BTreeSet<String>, usize)> {
        let mut transactional = BTreeSet::new();
        if !self.context().is_external_presets
            || self.context().external_shell_mode != ExternalShellMode::Snapshot
        {
            return Ok((transactional, 0));
        }
        // Render from the captured source. All snapshot swaps and consumer
        // receipt changes must share the same recovery journal.
        for category in categories {
            let current = self.shell_snapshot_current(&category.name).await?;
            anyhow::ensure!(
                self.verified_shell_snapshot(&category.name, manifest)
                    .await?
                    .is_some(),
                "unverified Shell snapshot"
            );
            if !current {
                transactional.insert(category.name.clone());
            }
        }
        let changed = transactional.len();
        Ok((transactional, changed))
    }

    async fn update_shell_manifest_unlocked(
        &self,
        categories: &[ShellCategory],
        before: &ShellManifest,
        planned: ShellManifest,
    ) -> Result<ShellManifest> {
        let manifest =
            load_shell_manifest_with_host(self.host(), &self.context().shine_dir).await?;
        anyhow::ensure!(
            &manifest == before,
            "Shell receipts changed before publication"
        );
        for category in categories {
            for file in &category.files {
                let mut entry = self.shell_manifest_entry(category, file).await?;
                let reviewed = planned
                    .find(&canonical_target(&entry))
                    .context("missing planned Shell receipt")?;
                entry.cache_helpers.clone_from(&reviewed.cache_helpers);
                anyhow::ensure!(
                    &entry == reviewed,
                    "Shell source changed before receipt publication"
                );
                let spec = shell_link_spec_from_manifest_entry(&entry)?;
                let mut current = true;
                for resource in prepare_launcher_resources(&self.context().bin_dir, &spec) {
                    current &= prepared_launcher_resource_is_exact(self.host(), &resource).await?;
                }
                anyhow::ensure!(current, "Shell launcher changed before receipt publication");
            }
        }
        if &planned != before {
            self.check_pending_shell_outputs().await?;
            save_shell_manifest_with_host(&self.io(), &self.context().shine_dir, &planned).await?;
        }
        Ok(planned)
    }

    async fn shell_manifest_entry(
        &self,
        category: &ShellCategory,
        file: &ShellFile,
    ) -> Result<ShellManifestEntry> {
        let source_path = self.shell_deployment_source_path(&category.name, &file.source_rel);
        let bytes = self
            .host()
            .read(&source_path)
            .await
            .map_err(|error| error.into_anyhow("reading installed shell source"))?;
        let transforms = self.effective_shell_transforms(file, &source_path).await?;
        self.shell_manifest_entry_for_content(category, file, source_path, transforms, &bytes)
    }
}

impl<H> CoreRuntime<H> {
    pub(in crate::runtime) fn desired_shell_manifest_entry(
        &self,
        category: &ShellCategory,
        file: &ShellFile,
    ) -> Result<ShellManifestEntry> {
        let source_path = self.shell_deployment_source_path(&category.name, &file.source_rel);
        let logical = format!(
            "shell/{}/{}",
            category.name,
            shell_logical_path(&file.source_rel)
        );
        let bytes = self
            .presets()
            .get(&logical)
            .context("missing desired Shell source")?;
        let transforms = source_transforms(file, bytes);
        self.shell_manifest_entry_for_content(category, file, source_path, transforms, bytes)
    }

    fn shell_manifest_entry_for_content(
        &self,
        category: &ShellCategory,
        file: &ShellFile,
        source_path: PathBuf,
        transforms: Vec<String>,
        bytes: &[u8],
    ) -> Result<ShellManifestEntry> {
        let layout = ShellSourceLayout {
            source: source_path,
            rendered: self.shell_rendered_path(&category.name, &file.source_rel),
            transforms,
        };
        let delivery = self.desired_shell_delivery(&category.name, file, layout)?;
        let mode = if self.context().is_external_presets {
            self.context().external_shell_mode
        } else {
            ExternalShellMode::Snapshot
        };
        let mut entry = delivery.into_receipt(&category.name, &file.command_name, mode, bytes);
        if self.context().is_external_presets && mode == ExternalShellMode::Snapshot {
            entry.snapshot_digest = Some(self.shell_snapshot_digest(&category.name)?);
        }
        Ok(entry)
    }
}

impl<H: FileSystemHost> CoreRuntime<H> {
    pub(super) async fn check_live_shell_output(&self, target: &str) -> Result<()> {
        let manifest =
            load_shell_manifest_with_host(self.host(), &self.context().shine_dir).await?;
        for entry in &manifest.entries {
            if canonical_target(entry) == target && !entry.transforms.is_empty() {
                self.check_mirror_paths(&[&entry.rendered_path]).await?;
            }
        }
        Ok(())
    }

    pub(in crate::runtime) async fn remove_empty_shell_roots(
        &self,
        removed: &[PathBuf],
    ) -> Result<()> {
        let directories = self.shell_cleanup_dirs(removed);
        // Children sort after their ancestors. A concurrent insertion makes removal a no-op.
        for dir in directories.into_iter().rev() {
            self.io()
                .remove_dir_if_empty(&dir)
                .await
                .map_err(|error| error.into_anyhow("removing empty Shell directory"))?;
        }
        Ok(())
    }
}

impl<H> CoreRuntime<H> {
    pub(in crate::runtime) fn shell_cleanup_dirs(&self, removed: &[PathBuf]) -> BTreeSet<PathBuf> {
        let root = self.context().presets_dir.join("shell");
        let mut directories = BTreeSet::from([self.context().bin_dir.clone()]);
        for file in removed {
            directories.extend(
                file.ancestors()
                    .skip(1)
                    .take_while(|dir| dir.starts_with(&root))
                    .map(Path::to_owned),
            );
        }
        directories
    }

    pub(crate) fn effective_shell_cache_logicals(
        &self,
        category: &ShellCategory,
    ) -> Result<BTreeSet<String>> {
        let prefix = format!("shell/{}/", category.name);
        let mut selected = self
            .presets()
            .paths()
            .filter(|logical| logical.starts_with(&prefix))
            .cloned()
            .collect::<BTreeSet<_>>();
        let metadata_path = format!("{prefix}shine.toml");
        let active_sources = category
            .files
            .iter()
            .map(|file| format!("{prefix}{}", shell_logical_path(&file.source_rel)))
            .collect::<BTreeSet<_>>();
        let declared_files = self
            .presets()
            .get(&metadata_path)
            .map(|metadata| {
                crate::runtime::metadata_diagnostic::parse::<ShellCategoryToml>(metadata)
                    .with_context(|| format!("failed to parse {metadata_path}"))
                    .map(|parsed| parsed.files)
            })
            .transpose()?
            .flatten();
        if let Some(entries) = declared_files {
            for entry in entries {
                let runtime = match entry.runtime.as_deref() {
                    None | Some("native") => LinkRuntime::Native,
                    Some("bun") => LinkRuntime::Bun,
                    Some(other) => bail!(
                        "unsupported runtime `{other}` (expected `bun`). {COMPATIBILITY_HINT}"
                    ),
                };
                let source = normalize_shell_metadata_source(&entry.source, runtime)
                    .with_context(|| format!("invalid source in {metadata_path}"))?;
                let logical = format!("{prefix}{}", shell_logical_path(&source));
                if !active_sources.contains(&logical) {
                    selected.remove(&logical);
                }
            }
        } else {
            selected.retain(|logical| {
                let relative = logical.strip_prefix(&prefix).unwrap_or(logical);
                !is_native_shell_script(Path::new(relative)) || active_sources.contains(logical)
            });
        }
        Ok(selected)
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) enum ShellProfileEdit {
    ManagedOnly,
    Refresh,
    ForceRefresh,
    Remove,
}

async fn read_shell_profile_file(
    host: &impl FileSystemObservationHost,
    path: &Path,
    inspect_link_for_removal: bool,
) -> Result<Option<(Vec<u8>, Option<u32>)>> {
    let metadata = match host.metadata(path).await {
        Ok(metadata) if metadata.kind == FileKind::File => metadata,
        Ok(metadata) if metadata.kind == FileKind::Symlink && inspect_link_for_removal => {
            // An unrelated dotfile link must not block cleanup of independently owned files.
            let bytes = match host.read(path).await {
                Ok(bytes) => bytes,
                Err(error) if error.is_not_found() => return Ok(None),
                Err(error) => return Err(error.into_anyhow("inspecting linked Shell profile")),
            };
            let text = std::str::from_utf8(&bytes).context("linked Shell profile is not UTF-8")?;
            if super::profile::shell_sentinel_block(text)?.is_some() {
                bail!(
                    "Shell loader in linked startup file {} needs manual review",
                    path.display()
                );
            }
            return Ok(None);
        }
        Ok(_) => bail!(
            "Shell profile {} is not a regular file; inspect it before retrying",
            path.display()
        ),
        Err(error) if error.is_not_found() => return Ok(None),
        Err(error) => return Err(error.into_anyhow("inspecting Shell profile")),
    };
    let bytes = host
        .read(path)
        .await
        .map_err(|error| error.into_anyhow("reading Shell profile"))?;
    Ok(Some((bytes, metadata.unix_mode)))
}

pub(super) async fn prepare_shell_profile_files(
    host: &impl FileSystemObservationHost,
    context: &super::RuntimeContext,
    source_commands: &ProfileCommands,
    edit: ShellProfileEdit,
) -> Result<Vec<ShellProfilePreparedFile>> {
    let mut files = Vec::new();
    let managed_profile = super::managed_shell_profile_path(&context.shine_dir, context.shell);
    let desired_profile = (edit != ShellProfileEdit::Remove).then(|| {
        super::profile::profile_for_commands(
            context.shell,
            &context.bin_dir,
            &context.home_dir,
            source_commands,
        )
        .into_bytes()
    });
    let current_profile = read_shell_profile_file(host, &managed_profile, false).await?;
    if current_profile.as_ref().map(|(bytes, _)| bytes) != desired_profile.as_ref() {
        let mode = current_profile
            .and_then(|(_, mode)| mode)
            .or_else(|| cfg!(unix).then_some(0o644));
        files.push(ShellProfilePreparedFile {
            destination: managed_profile.clone(),
            desired: desired_profile,
            unix_mode: mode,
            reviewed_previous_bytes: None,
            ownership: ShellProfileFileOwnershipV1::WholeFile,
            previous_block_hash: None,
            desired_block_hash: None,
        });
    }

    if edit != ShellProfileEdit::ManagedOnly {
        let profile = managed_profile.clone();
        let snippet =
            super::profile::shell_config_snippet(context.shell, &profile, &context.home_dir);
        let original =
            super::profile::original_shell_loader(context.shell, &profile, &context.home_dir);
        for path in &context.shell_config_paths {
            let (bytes, mode) =
                read_shell_profile_file(host, path, edit == ShellProfileEdit::Remove)
                    .await?
                    .unwrap_or_default();
            let existing = String::from_utf8(bytes)
                .with_context(|| format!("Shell configuration {} is not UTF-8", path.display()))?;
            let range = super::profile::shell_sentinel_range(&existing)?;
            let previous_block = range.clone().map(|r| &existing[r]);
            let previous_block_hash =
                previous_block.map(|block| crate::install::hash_content(block.as_bytes()));
            let literal_range = range.filter(|r| {
                original != snippet
                    && crate::install::eol_eq(
                        existing[r.clone()].as_bytes(),
                        original.trim_end_matches('\n').as_bytes(),
                    )
            });
            let desired = if edit == ShellProfileEdit::Remove {
                let expected = if literal_range.is_some() {
                    &original
                } else {
                    &snippet
                };
                let Some(cleaned) = super::profile::detach_shell_loader(&existing, expected)
                    .with_context(|| format!("checking Shell loader in {path:?}"))?
                else {
                    continue;
                };
                cleaned
            } else if let Some(range) = literal_range {
                // Keep personal commands on the same side of the old loader.
                let mut updated = existing;
                updated.replace_range(range, snippet.trim_end_matches('\n'));
                updated
            } else {
                if let Some(block) = previous_block {
                    if crate::install::eol_eq(
                        block.as_bytes(),
                        snippet.trim_end_matches('\n').as_bytes(),
                    ) {
                        if edit != ShellProfileEdit::ForceRefresh {
                            continue;
                        }
                    } else if !super::profile::is_legacy_inline_loader(
                        block,
                        context.shell,
                        &context.bin_dir,
                        &context.home_dir,
                        &source_commands.keys().cloned().collect::<Vec<_>>(),
                    ) {
                        bail!(
                            "Shell loader in {} differs from this configuration; inspect the startup file before retrying",
                            path.display()
                        );
                    }
                }
                let cleaned = super::profile::remove_shell_sentinel(&existing)?;
                let split =
                    super::sys_profile::trailing_sys_post_start(&cleaned)?.unwrap_or(cleaned.len());
                let (before, after) = cleaned.split_at(split);
                format!("{before}\n{snippet}{after}")
            };
            let desired_block_hash = super::profile::shell_sentinel_block(&desired)?
                .map(|block| crate::install::hash_content(block.as_bytes()));
            let mode = mode.or_else(|| cfg!(unix).then_some(0o644));
            files.push(ShellProfilePreparedFile {
                destination: path.clone(),
                desired: Some(desired.into_bytes()),
                unix_mode: mode,
                reviewed_previous_bytes: None,
                ownership: ShellProfileFileOwnershipV1::SentinelBlock,
                previous_block_hash,
                desired_block_hash,
            });
        }
    }
    Ok(files)
}

#[derive(Debug)]
pub(in crate::runtime) enum ShellFileOwner {
    Mirror,
    App,
    Sys,
}

impl ShellFileOwner {
    pub(in crate::runtime) fn diagnostic(&self) -> &'static str {
        match self {
            Self::Mirror => super::file_claims::STATE_RESERVED,
            Self::App => "app_shell_profile_ownership_conflict",
            Self::Sys => "sys_shell_profile_ownership_conflict",
        }
    }
}

// Owned by one plan. Mutation and recovery use fresh observations.
#[derive(Default)]
pub(super) struct ShellClaims {
    app: Option<super::file_claims::FileClaims>,
    sys: Option<super::file_claims::FileClaims>,
}

impl ShellClaims {
    pub(super) async fn conflict<H: FileSystemObservationHost>(
        &mut self,
        runtime: &CoreRuntime<H>,
        paths: &[impl AsRef<Path>],
    ) -> Result<Option<ShellFileOwner>> {
        if paths.is_empty() {
            return Ok(None);
        }
        if runtime.check_mirror_paths(paths).await.is_err() {
            return Ok(Some(ShellFileOwner::Mirror));
        }
        let app = match &self.app {
            Some(claims) => claims,
            None => self.app.insert(runtime.app_file_claims().await?),
        };
        if app.overlaps(runtime.host(), paths).await? {
            return Ok(Some(ShellFileOwner::App));
        }
        let sys = match &self.sys {
            Some(claims) => claims,
            None => self.sys.insert(runtime.sys_managed_file_claims().await?),
        };
        if sys.overlaps(runtime.host(), paths).await? {
            return Ok(Some(ShellFileOwner::Sys));
        }
        Ok(None)
    }
}

pub(super) fn profile_transaction_paths<'a>(
    destinations: impl Iterator<Item = &'a PathBuf>,
) -> Vec<PathBuf> {
    destinations
        .flat_map(|path| [path.clone(), managed_file_rollback_path(path)])
        .collect()
}

impl<H: FileSystemObservationHost> CoreRuntime<H> {
    pub(in crate::runtime) async fn self_uninstall_profile_files(
        &self,
    ) -> Result<Vec<ShellProfilePreparedFile>> {
        let mut files = Vec::new();
        for profile in self.managed_shell_profiles().await? {
            check_managed_profile_parent(self.host(), &profile.path).await?;
            let Some((bytes, unix_mode)) =
                read_shell_profile_file(self.host(), &profile.path, false).await?
            else {
                continue;
            };
            anyhow::ensure!(
                profile.matches(&bytes),
                "Shell profile {} differs from the generated script; retry self uninstall",
                profile.path.display()
            );
            files.push(ShellProfilePreparedFile {
                destination: profile.path,
                desired: None,
                unix_mode,
                reviewed_previous_bytes: Some(bytes),
                ownership: ShellProfileFileOwnershipV1::WholeFile,
                previous_block_hash: None,
                desired_block_hash: None,
            });
        }
        Ok(files)
    }

    pub(in crate::runtime) async fn shell_file_claim_conflict(
        &self,
        paths: &[impl AsRef<Path>],
    ) -> Result<Option<ShellFileOwner>> {
        ShellClaims::default().conflict(self, paths).await
    }

    pub(in crate::runtime) async fn shell_profile_files_for_manifest(
        &self,
        manifest_after: &ShellManifest,
        remove_all: bool,
    ) -> Result<Vec<ShellProfilePreparedFile>> {
        let source_commands = manifest_after
            .entries
            .iter()
            .filter(|entry| entry.needs_source)
            .map(|entry| (entry.command.clone(), entry.profile_live_target()))
            .collect();
        prepare_shell_profile_files(
            self.host(),
            self.context(),
            &source_commands,
            if remove_all {
                ShellProfileEdit::Remove
            } else if manifest_after.entries.is_empty() {
                ShellProfileEdit::ManagedOnly
            } else {
                ShellProfileEdit::Refresh
            },
        )
        .await
    }
}

pub(super) async fn check_managed_profile_parent(
    host: &impl FileSystemObservationHost,
    path: &Path,
) -> Result<()> {
    let parent = path
        .parent()
        .context("managed Shell profile has no directory")?;
    match host.metadata(parent).await {
        Ok(metadata) if metadata.kind == FileKind::Directory => Ok(()),
        Err(error) if error.is_not_found() => Ok(()),
        Ok(_) => bail!(
            "managed Shell profile directory is not a regular directory: {}",
            parent.display()
        ),
        Err(error) => Err(error.into_anyhow("inspecting managed Shell profile directory")),
    }
}

impl<H: FileSystemHost> CoreRuntime<H> {
    async fn prepare_shell_profile_reconciliation(
        &self,
        manifest_before: &ShellManifest,
        manifest_after: &ShellManifest,
        remove_all: bool,
        legacy_targets: &[String],
        files: Vec<ShellProfilePreparedFile>,
    ) -> Result<Vec<ShellProfileReconciliation>> {
        if files.is_empty() {
            return Ok(Vec::new());
        }

        if let Some(owner) = self
            .shell_file_claim_conflict(&profile_transaction_paths(
                files.iter().map(|file| &file.destination),
            ))
            .await?
        {
            bail!("Shell profile overlaps a file or transaction path owned by {owner:?}");
        }
        let before = manifest_before
            .entries
            .iter()
            .map(|entry| (format!("shell/{}/{}", entry.category, entry.command), entry))
            .collect::<BTreeMap<_, _>>();
        let after = manifest_after
            .entries
            .iter()
            .map(|entry| (format!("shell/{}/{}", entry.category, entry.command), entry))
            .collect::<BTreeMap<_, _>>();
        let mut receipt_transitions = Vec::new();
        let mut receipt_removals = Vec::new();
        for target in before
            .keys()
            .chain(after.keys())
            .cloned()
            .collect::<BTreeSet<_>>()
        {
            match (before.get(&target), after.get(&target)) {
                (previous, Some(desired)) => receipt_transitions.push(ShellReceiptTransition {
                    target,
                    previous: previous.map(|entry| (*entry).clone()),
                    desired: (*desired).clone(),
                }),
                (Some(previous), None) => {
                    receipt_removals.push(ShellReceiptRemoval {
                        target,
                        previous: (*previous).clone(),
                    });
                }
                (None, None) => unreachable!(),
            }
        }
        let legacy_targets =
            if remove_all && before.is_empty() && after.is_empty() && legacy_targets.is_empty() {
                vec![crate::action::SHELL_PROFILE_ONLY_TARGET.to_string()]
            } else {
                legacy_targets.to_vec()
            };
        Ok(vec![ShellProfileReconciliation {
            target: "shell/profile".to_string(),
            files,
            receipt_transitions,
            receipt_removals,
            legacy_targets,
        }])
    }
}

pub(crate) async fn load_shell_manifest_with_host(
    host: &impl super::FileSystemObservationHost,
    shine_dir: &Path,
) -> Result<ShellManifest> {
    load_shell_manifest_receipts(host, shine_dir)
        .await
        .map(|(manifest, _)| manifest)
}

pub(super) async fn load_shell_manifest_receipts(
    host: &impl super::FileSystemObservationHost,
    shine_dir: &Path,
) -> Result<(ShellManifest, Option<Vec<u8>>)> {
    let path = shine_dir.join(SHELL_MANIFEST_FILE);
    let bytes = match host.read(&path).await {
        Ok(bytes) => Some(bytes),
        Err(error) if error.is_not_found() => None,
        Err(error) => return Err(error.into_anyhow("failed to read shell manifest")),
    };
    let mut manifest = bytes
        .as_deref()
        .map(toml::from_slice)
        .transpose()
        .context("failed to parse shell manifest")?
        .unwrap_or_default();
    normalize_shell_manifest(&mut manifest)?;
    Ok((manifest, bytes))
}

pub(crate) fn normalize_shell_manifest(manifest: &mut ShellManifest) -> Result<()> {
    match manifest.schema_version {
        0 | 1 => {
            if manifest
                .entries
                .iter()
                .any(|entry| entry.launcher_format.is_some() || entry.launcher_config_dir.is_some())
            {
                bail!("new Shell launcher format requires manifest schema version 2");
            }
        }
        HISTORICAL_SHELL_SCHEMA | SHELL_MANIFEST_SCHEMA_VERSION => {}
        version => bail!(
            "shell manifest schema version {version} is newer than this Shine supports ({SHELL_MANIFEST_SCHEMA_VERSION})"
        ),
    }
    if manifest.required_schema()? > manifest.schema_version.max(HISTORICAL_SHELL_SCHEMA) {
        bail!("runtime-bound Shell launcher format requires manifest schema version 3");
    }
    manifest.schema_version = SHELL_MANIFEST_SCHEMA_VERSION;
    Ok(())
}

async fn save_shell_manifest_with_host(
    host: &impl FileSystemHost,
    shine_dir: &Path,
    manifest: &ShellManifest,
) -> Result<()> {
    let bytes = manifest.encode()?;
    host.write_atomic(&shine_dir.join(SHELL_MANIFEST_FILE), bytes.as_bytes())
        .await
        .map_err(|error| error.into_anyhow("failed to write shell manifest"))
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ShellTarget<'a> {
    pub category: &'a str,
    pub command: Option<&'a str>,
}

pub fn parse_shell_lifecycle_target(target: &str) -> Result<ShellTarget<'_>> {
    if target.trim().is_empty() {
        bail!("shell preset target must not be empty");
    }
    let mut parts = target.split('/');
    let category = parts.next().unwrap_or_default();
    let command = parts.next();
    if category.is_empty() || command.is_some_and(str::is_empty) || parts.next().is_some() {
        bail!(
            "invalid shell preset target `{target}`; expected <category> or <category>/<command>"
        );
    }
    Ok(ShellTarget { category, command })
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ShellManifestEntry {
    /// Exact cache helpers written by Shine. No uninstall rights are implied.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub cache_helpers: std::collections::BTreeMap<PathBuf, u64>,
    /// Inventory of a shared installed external snapshot, when recorded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snapshot_digest: Option<crate::plan::SnapshotDigestV1>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub launcher_format: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub launcher_config_dir: Option<PathBuf>,
    pub category: String,
    pub command: String,
    pub mode: ExternalShellMode,
    pub source_path: PathBuf,
    pub rendered_path: PathBuf,
    pub runtime: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bun_dependencies: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dependency_hash: Option<u64>,
    #[serde(default)]
    pub transforms: Vec<String>,
    #[serde(default)]
    pub env: Vec<String>,
    #[serde(default)]
    pub needs_source: bool,
    pub content_hash: u64,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ShellManifest {
    #[serde(default = "legacy_manifest_schema_version")]
    pub schema_version: u32,
    #[serde(default)]
    pub entries: Vec<ShellManifestEntry>,
}

fn legacy_manifest_schema_version() -> u32 {
    0
}

impl Default for ShellManifest {
    fn default() -> Self {
        Self {
            schema_version: SHELL_MANIFEST_SCHEMA_VERSION,
            entries: Vec::new(),
        }
    }
}

impl ShellManifest {
    /// Exact persisted bytes, including the version used for an empty self-removal receipt.
    pub fn encode(&self) -> Result<String> {
        if self.schema_version != SHELL_MANIFEST_SCHEMA_VERSION {
            bail!(
                "cannot write shell manifest schema version {}; expected {SHELL_MANIFEST_SCHEMA_VERSION}",
                self.schema_version
            );
        }
        // Keep 2.x readers compatible until the first explicit runtime-bound delivery.
        #[derive(Serialize)]
        struct WireManifest<'a> {
            schema_version: u32,
            entries: &'a [ShellManifestEntry],
        }
        toml::to_string_pretty(&WireManifest {
            schema_version: self.required_schema()?,
            entries: &self.entries,
        })
        .context("failed to serialize shell manifest")
    }

    fn required_schema(&self) -> Result<u32> {
        let mut version = HISTORICAL_SHELL_SCHEMA;
        for entry in &self.entries {
            if matches!(
                receipt_configuration(entry)?.format,
                LauncherFormat::RuntimeBoundV1 { .. }
                    | LauncherFormat::LiveBunV3 { .. }
                    | LauncherFormat::WindowsUtf8Bun { .. }
            ) {
                version = SHELL_MANIFEST_SCHEMA_VERSION;
            }
        }
        Ok(version)
    }

    pub async fn load(
        host: &impl super::FileSystemObservationHost,
        shine_dir: &(impl AsRef<Path> + ?Sized),
    ) -> Result<Self> {
        load_shell_manifest_with_host(host, shine_dir.as_ref()).await
    }

    pub async fn save(
        &self,
        host: &impl FileSystemHost,
        shine_dir: &(impl AsRef<Path> + ?Sized),
    ) -> Result<()> {
        save_shell_manifest_with_host(host, shine_dir.as_ref(), self).await
    }

    pub fn find(&self, target: &str) -> Option<&ShellManifestEntry> {
        self.entries
            .iter()
            .find(|entry| canonical_target(entry) == target)
    }

    pub(in crate::runtime) fn replace_selection(
        &mut self,
        scope: ShellManifestUpdateScope,
        categories: &[ShellCategory],
        entries: Vec<ShellManifestEntry>,
    ) {
        match scope {
            ShellManifestUpdateScope::Categories => {
                let names: BTreeSet<_> = categories
                    .iter()
                    .map(|category| category.name.clone())
                    .collect();
                self.entries
                    .retain(|entry| !names.contains(&entry.category));
                self.entries.extend(entries);
                self.entries.sort_by_key(canonical_target);
            }
            ShellManifestUpdateScope::Commands => {
                let targets = categories
                    .iter()
                    .flat_map(|category| {
                        category
                            .files
                            .iter()
                            .map(|file| format!("shell/{}/{}", category.name, file.command_name))
                    })
                    .collect();
                self.replace_targets(&targets, entries);
            }
        }
    }

    pub(in crate::runtime) fn remove_target(&mut self, category: &str, command: &str) {
        self.entries
            .retain(|entry| entry.category != category || entry.command != command);
    }

    pub fn replace_targets(
        &mut self,
        targets: &BTreeSet<String>,
        entries: Vec<ShellManifestEntry>,
    ) {
        self.entries
            .retain(|entry| !targets.contains(&canonical_target(entry)));
        self.entries.extend(entries);
        self.entries.sort_by_key(canonical_target);
    }
}

pub(super) fn canonical_target(entry: &ShellManifestEntry) -> String {
    format!("shell/{}/{}", entry.category, entry.command)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plan::{OpaqueCodeScopeV1, PermissionV1};
    use crate::runtime::{
        FileSystemObservationHost, InMemoryHost, PresetSnapshot, PresetSourceKind, RealHost,
        RuntimeContext, RuntimePlatform,
    };

    fn shell_context(root: &str, platform: RuntimePlatform) -> RuntimeContext {
        let home = std::env::temp_dir().join(root);
        let shine = home.join(".shine");
        RuntimeContext::isolated(
            home,
            shine.clone(),
            shine.join("presets"),
            shine.join("bin"),
            platform,
        )
    }

    fn targeted_plan(
        operation: LifecycleOperation,
        target: &str,
    ) -> super::super::ShellPlanRequest {
        super::super::ShellPlanRequest {
            operation,
            target: Some(target.into()),
            force: false,
            purge: false,
            input_versions: Default::default(),
        }
    }

    async fn uninstall_legacy(
        runtime: &CoreRuntime<InMemoryHost>,
        plan: &crate::plan::PlanV1,
    ) -> ShellUninstallReport {
        let approval = PlanApprovalV1::for_reviewed_plan(plan).unwrap();
        runtime
            .uninstall_shells_approved(
                targeted_plan(LifecycleOperation::Uninstall, "legacy"),
                &approval,
            )
            .await
            .unwrap()
    }

    #[test]
    fn shell_target_preserves_whitespace_identity() {
        for category in [" demo", "demo ", "demo\u{a0}"] {
            assert_eq!(
                parse_shell_lifecycle_target(category).unwrap(),
                ShellTarget {
                    category,
                    command: None
                }
            );
            let target = format!("{category}/tool");
            assert_eq!(
                parse_shell_lifecycle_target(&target).unwrap(),
                ShellTarget {
                    category,
                    command: Some("tool")
                }
            );
        }
        assert_eq!(
            parse_shell_lifecycle_target("demo/tool ").unwrap().command,
            Some("tool ")
        );
        for invalid in ["", " \t\n", "\u{a0}", "demo/", "/tool", "demo/tool/extra"] {
            assert!(parse_shell_lifecycle_target(invalid).is_err());
        }
    }

    #[test]
    fn native_cmd_receipts_keep_legacy_format_and_validate_new_format() {
        let mut entry: ShellManifestEntry = toml::from_str(
            r#"
category = "demo"
command = "run"
mode = "snapshot"
source_path = "C:/Users/O'Connor/.shine/presets/shell/demo/run.ps1"
rendered_path = "C:/Users/O'Connor/.shine/rendered/shell/demo/run.ps1"
runtime = "native"
content_hash = 1
"#,
        )
        .unwrap();
        assert!(
            shell_link_spec_from_manifest_entry(&entry).unwrap().format == LauncherFormat::Legacy
        );
        entry.launcher_format = Some(NATIVE_CMD_LAUNCHER_FORMAT.into());
        let round_trip: ShellManifestEntry =
            toml::from_str(&toml::to_string(&entry).unwrap()).unwrap();
        assert!(
            shell_link_spec_from_manifest_entry(&round_trip)
                .unwrap()
                .format
                == LauncherFormat::NativeCmdV2
        );
        entry.runtime = "bun".into();
        assert!(shell_link_spec_from_manifest_entry(&entry).is_err());
        entry.runtime = "native".into();
        entry.source_path = "C:/other.sh".into();
        assert!(shell_link_spec_from_manifest_entry(&entry).is_err());
        entry.source_path = "C:/other.ps1".into();
        entry.launcher_config_dir = Some("C:/state".into());
        assert!(shell_link_spec_from_manifest_entry(&entry).is_err());
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn native_cmd_legacy_receipt_upgrades_and_uninstalls_through_approval() {
        let host = InMemoryHost::new();
        let mut context = shell_context("shine-native-cmd-O'Connor", RuntimePlatform::Windows);
        context.shell = ShellType::PowerShell;
        let snapshot = PresetSnapshot::builder(PresetSourceKind::Embedded)
            .file(
                "shell/demo/shine.toml",
                b"[[files]]\nsource = 'run.ps1'\ntarget = 'run'\n".to_vec(),
            )
            .file("shell/demo/run.ps1", b"Write-Output 'demo'\n".to_vec())
            .build();
        let runtime = CoreRuntime::new(host.clone(), context, snapshot);
        crate::runtime::tests::install_reviewed_shell(&runtime, "demo/run")
            .await
            .unwrap();
        let mut manifest = ShellManifest::load(&host, &runtime.context().shine_dir)
            .await
            .unwrap();
        let entry = manifest.entries.first_mut().unwrap();
        assert_eq!(
            entry.launcher_format.as_deref(),
            Some(NATIVE_CMD_LAUNCHER_FORMAT)
        );
        entry.launcher_format = None;
        let legacy_spec = shell_link_spec_from_manifest_entry(entry).unwrap();
        let legacy_resources = prepare_launcher_resources(&runtime.context().bin_dir, &legacy_spec);
        let cmd = runtime.context().bin_dir.join("run.cmd");
        for resource in legacy_resources {
            if let super::super::launcher::PreparedLauncherResource::File {
                destination,
                bytes,
                ..
            } = resource
            {
                host.put_file(destination, bytes);
            }
        }
        manifest
            .save(&host, &runtime.context().shine_dir)
            .await
            .unwrap();
        let before = host.read(&cmd).await.unwrap();
        assert!(String::from_utf8_lossy(&before).contains("O''Connor"));
        let request = targeted_plan(LifecycleOperation::Upgrade, "demo/run");
        let plan = runtime.plan_shells(request.clone()).await.unwrap();
        let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
        runtime
            .upgrade_shells_approved(request, &approval)
            .await
            .unwrap();
        let after = host.read(&cmd).await.unwrap();
        assert_ne!(before, after);
        assert!(!String::from_utf8_lossy(&after).contains("O''Connor"));
        let manifest = ShellManifest::load(&host, &runtime.context().shine_dir)
            .await
            .unwrap();
        assert_eq!(
            manifest.entries[0].launcher_format.as_deref(),
            Some(NATIVE_CMD_LAUNCHER_FORMAT)
        );
        // The newly written native-cmd-v2 receipt must converge on the next review.
        let current = runtime
            .plan_shells(targeted_plan(LifecycleOperation::Upgrade, "demo/run"))
            .await
            .unwrap();
        assert!(
            current
                .steps
                .iter()
                .find(|step| step.target == "shell/demo/run" && step.resource.is_none())
                .is_some_and(|step| step.action == crate::plan::PlanActionV1::None),
            "{current:?}"
        );
        assert_eq!(
            runtime.inspect_shells().await.unwrap()[0].status,
            crate::runtime::InspectionFileStatus::UpToDate
        );
        let request = targeted_plan(LifecycleOperation::Uninstall, "demo/run");
        let approval =
            PlanApprovalV1::for_reviewed_plan(&runtime.plan_shells(request.clone()).await.unwrap())
                .unwrap();
        runtime
            .uninstall_shells_approved(request, &approval)
            .await
            .unwrap();
        assert!(host.metadata(&cmd).await.is_err());
    }

    #[tokio::test]
    async fn shell_permission_defaults_apply_to_compatible_auto_discovery() {
        let mut context = shell_context("shine-shell-permission-defaults", RuntimePlatform::Linux);
        context.shell = ShellType::Bash;
        let snapshot = PresetSnapshot::builder(PresetSourceKind::External)
            .file(
                "shell/tools/shine.toml",
                b"[permission_defaults]\nschema_version = 2\nopaque_code = 'unrestricted'\n"
                    .to_vec(),
            )
            .file("shell/tools/tool.sh", b"#!/bin/sh\n".to_vec())
            .build();
        let runtime = CoreRuntime::new(InMemoryHost::new(), context, snapshot);

        let category = runtime
            .shell_categories(Some("tools"))
            .unwrap()
            .into_iter()
            .next()
            .unwrap();

        assert!(
            category.files[0]
                .permissions
                .as_ref()
                .unwrap()
                .permission_set()
                .unwrap()
                .contains(&PermissionV1::OpaqueCode {
                    scope: OpaqueCodeScopeV1::Unrestricted,
                })
        );
    }

    #[tokio::test]
    async fn in_memory_shell_lifecycle_covers_cache_launcher_profile_and_receipt() {
        let host = InMemoryHost::new();
        let mut context = shell_context("shine-core-shell-lifecycle", RuntimePlatform::Linux);
        context.shell = ShellType::Bash;
        let snapshot = PresetSnapshot::builder(PresetSourceKind::Embedded)
            .file(
                "shell/tools/shine.toml",
                b"description = \"tools\"\n[[files]]\nsource = \"tool.sh\"\ntarget = \"tool\"\nneeds_source = true\n"
                    .to_vec(),
            )
            .file("shell/tools/tool.sh", b"#!/bin/sh\necho tool\n".to_vec())
            .build();
        let runtime = CoreRuntime::new(host.clone(), context, snapshot);
        let launcher_path =
            command_path_for_name(&runtime.context().bin_dir, std::ffi::OsStr::new("tool"));

        let installed = crate::runtime::tests::install_reviewed_shell(&runtime, "tools/tool")
            .await
            .unwrap();
        assert_eq!(installed.source_commands, vec!["tool"]);
        assert_eq!(installed.links.created.len(), 1);
        assert!(host.metadata(&launcher_path).await.is_ok());
        assert!(
            host.read(&runtime.context().shine_dir.join("shell-manifest.toml"))
                .await
                .unwrap()
                .starts_with(b"schema_version = 2")
        );
        assert_eq!(
            runtime.installed_shell_source_commands(None).await.unwrap(),
            vec!["tool"]
        );

        let request = super::super::ShellPlanRequest {
            operation: LifecycleOperation::Uninstall,
            target: None,
            force: false,
            purge: true,
            input_versions: Default::default(),
        };
        let plan = runtime.plan_shells(request.clone()).await.unwrap();
        let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
        let removed = runtime
            .uninstall_shells_approved(request, &approval)
            .await
            .unwrap();
        assert_eq!(
            removed.links.removed.len(),
            if cfg!(windows) { 2 } else { 1 }
        );
        assert!(host.metadata(&launcher_path).await.is_err());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn approved_uninstall_removes_receiptless_legacy_launcher_and_reconciles_profile() {
        let host = InMemoryHost::new();
        let context = shell_context("shine-core-legacy-shell-uninstall", RuntimePlatform::Linux);
        let snapshot = PresetSnapshot::builder(PresetSourceKind::Embedded)
            .file(
                "shell/legacy/shine.toml",
                b"[[files]]\nsource = 'tool.sh'\ntarget = 'tool'\n[files.permissions]\nschema_version = 1\n"
                    .to_vec(),
            )
            .file("shell/legacy/tool.sh", b"#!/bin/sh\n".to_vec())
            .build();
        let runtime = CoreRuntime::new(host.clone(), context, snapshot);
        let legacy_source = runtime.context().presets_dir.join("shell/legacy/tool.sh");
        let launcher =
            command_path_for_name(&runtime.context().bin_dir, std::ffi::OsStr::new("tool"));
        host.symlink(&legacy_source, &launcher).await.unwrap();
        let managed_profile = super::super::managed_shell_profile_path(
            &runtime.context().shine_dir,
            runtime.context().shell,
        );
        host.put_file(&managed_profile, b"legacy profile\n".to_vec());

        let plan = runtime
            .plan_shells(targeted_plan(LifecycleOperation::Uninstall, "legacy"))
            .await
            .unwrap();
        assert!(plan.is_ready());
        assert!(plan.steps.iter().any(|step| {
            step.target == "shell/legacy/tool"
                && step.action == crate::plan::PlanActionV1::Remove
                && step
                    .diagnostic_codes
                    .contains(&"shell_legacy_launcher_remove_transaction".to_string())
        }));
        assert!(plan.steps.iter().any(|step| step.target == "shell/profile"));

        uninstall_legacy(&runtime, &plan).await;

        assert!(host.metadata(&launcher).await.is_err());
        assert!(
            host.metadata(
                &runtime
                    .context()
                    .shine_dir
                    .join(super::super::SHELL_OPERATION_JOURNAL_FILE)
            )
            .await
            .is_err()
        );
        assert_ne!(
            host.read(&managed_profile).await.unwrap(),
            b"legacy profile\n"
        );
        assert!(
            host.read(&runtime.context().shine_dir.join(SHELL_MANIFEST_FILE))
                .await
                .unwrap()
                .starts_with(b"schema_version = 2")
        );
    }

    #[cfg(not(unix))]
    #[tokio::test]
    async fn approved_uninstall_removes_receiptless_legacy_windows_launcher_pair() {
        let host = InMemoryHost::new();
        let context = shell_context(
            "shine-core-legacy-windows-shell-uninstall",
            RuntimePlatform::Windows,
        );
        let snapshot = PresetSnapshot::builder(PresetSourceKind::Embedded)
            .file(
                "shell/legacy/shine.toml",
                b"[[files]]\nsource = 'tool.ps1'\ntarget = 'tool'\n[files.permissions]\nschema_version = 1\n"
                    .to_vec(),
            )
            .file("shell/legacy/tool.ps1", b"Write-Output 'legacy'\n".to_vec())
            .build();
        let runtime = CoreRuntime::new(host.clone(), context, snapshot);
        let legacy_source = runtime.context().presets_dir.join("shell/legacy/tool.ps1");
        let launcher =
            command_path_for_name(&runtime.context().bin_dir, std::ffi::OsStr::new("tool"));
        let marker = format!(
            "# shine-managed\r\n# shine-target: {}\r\n",
            legacy_source.display()
        );
        host.put_file(&launcher, marker.as_bytes().to_vec());
        host.put_file(launcher.with_extension("cmd"), marker.as_bytes().to_vec());

        let plan = runtime
            .plan_shells(targeted_plan(LifecycleOperation::Uninstall, "legacy"))
            .await
            .unwrap();
        assert!(plan.is_ready());
        assert!(plan.steps.iter().any(|step| {
            step.target == "shell/legacy/tool"
                && step
                    .diagnostic_codes
                    .contains(&"shell_legacy_launcher_remove_transaction".to_string())
        }));

        let report = uninstall_legacy(&runtime, &plan).await;

        assert_eq!(report.links.removed.len(), 2);
        assert!(host.metadata(&launcher).await.is_err());
        assert!(
            host.metadata(&launcher.with_extension("cmd"))
                .await
                .is_err()
        );
        assert!(
            host.metadata(
                &runtime
                    .context()
                    .shine_dir
                    .join(super::super::SHELL_OPERATION_JOURNAL_FILE)
            )
            .await
            .is_err()
        );
    }

    #[tokio::test]
    async fn legacy_and_future_versions_are_gated_in_core() {
        let root =
            std::env::temp_dir().join(format!("shine-shell-manifest-{}", uuid::Uuid::new_v4()));
        tokio::fs::create_dir_all(&root).await.unwrap();
        let path = root.join(SHELL_MANIFEST_FILE);
        tokio::fs::write(&path, "entries = []\n").await.unwrap();

        let legacy = ShellManifest::load(&RealHost, &root).await.unwrap();
        assert_eq!(legacy.schema_version, SHELL_MANIFEST_SCHEMA_VERSION);
        assert!(
            !tokio::fs::read_to_string(&path)
                .await
                .unwrap()
                .contains("schema_version")
        );
        legacy.save(&RealHost, &root).await.unwrap();
        assert!(
            tokio::fs::read_to_string(&path)
                .await
                .unwrap()
                .contains("schema_version = 2")
        );

        tokio::fs::write(&path, "schema_version = 4\nentries = []\n")
            .await
            .unwrap();
        assert!(
            ShellManifest::load(&RealHost, &root)
                .await
                .unwrap_err()
                .to_string()
                .contains("newer")
        );
        tokio::fs::remove_dir_all(root).await.unwrap();
    }
}
