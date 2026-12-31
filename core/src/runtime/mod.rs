//! Workspace-internal, frontend-neutral runtime seams.
//!
//! These APIs are public only so the `shine-cli` package can consume them.
//! They are not a stable third-party API during the Roadmap Core/runtime phases.

mod action_executor;
mod app;
mod app_change;
mod app_metadata;
mod app_script;
mod authoring;
mod bootstrap;
mod code_analysis;
mod command_detection;
pub(crate) use code_analysis::CodeAnalysisSession;
mod fixture;
mod host;
mod inspection;
mod launcher;
mod lint;
mod managed_json;
pub use managed_json::AppJsonRelocationContent;
mod file_claims;
mod guarded_io;
pub use file_claims::{
    CONFIG_WRITE_LOCK, CONFIGURATION_SIDECARS, OVERLAY_STAGE_PREFIX, is_configuration_sidecar,
    is_overlay_entry,
};
pub(crate) use file_claims::{
    ControlEntry, STATE_RESERVED_MESSAGE, account_control_parents, contains_sidecar_lock,
    control_entry, is_file_group_lock_directory, maintenance_scope,
};
mod memory;
mod metadata_diagnostic;
mod operation_lock;
mod pack;
mod path_text;
mod planner;
mod preset;
mod preset_migration;
mod preset_tree;
mod privileged_files;
mod process_scope;
mod profile;
mod recovery_check;
mod review_path;
mod schema;
pub mod secret_files;
mod shell;
mod shell_action_executor;
mod shell_launch;
mod sys;
mod sys_action_executor;
mod sys_bootstrap;
mod sys_dpkg;
mod sys_manifest;
mod sys_model;
mod sys_profile;
#[cfg(test)]
mod tests;
mod trust;
mod validation;

use std::collections::BTreeMap;
use std::path::PathBuf;

pub use crate::action::shell_receipt::LauncherFormat;
pub use action_executor::{
    APP_OPERATION_JOURNAL_FILE, AppOperationExecutionV1, AppRecoveryReportV1,
};
pub use authoring::{
    PRESET_AUTHORING_PLAN_SCHEMA_VERSION, PresetAuthoringPlanAssumptionsV1,
    PresetAuthoringPlanReportV1, PresetAuthoringPlanReportV2, PresetAuthoringPlanSectionV1,
    plan_preset_path,
};
pub use fixture::{
    PRESET_TEST_FIXTURE_FILE, PRESET_TEST_FIXTURE_SCHEMA_VERSION, PRESET_TEST_SCHEMA_VERSION,
    PresetTestCaseResultV1, PresetTestReportV1, PresetTestSummaryV1, test_preset_path,
};
pub use host::{
    FileKind, FileMetadata, FileSystemHost, FileSystemObservationHost, HostError, HostOperation,
    NullObserver, PresetTreeHost, PrivilegedFileSystemHost, PrivilegedOperationGuard, ProcessHost,
    ProcessIo, ProcessOutput, ProcessOutputChunk, ProcessRequest, RealHost, RuntimeEvent,
    RuntimeInteraction, RuntimeObserver, SplitDnsHost, SplitDnsObservationHost, SplitDnsRequest,
    SplitDnsState,
};
pub(crate) use inspection::JournalInspection;
pub use inspection::{
    AppFileInspection, AppInstallBlocker, InspectionChange, InspectionFileStatus,
    ManualGeneratorGuidance, ShellFileInspection, ShellSnapshotFileInspection,
};
pub use launcher::{
    LinkConflict, LinkConflictKind, LinkReport, LinkSpec, UnlinkReport, command_path_for_name,
    link_executables_with_host, link_stem, unlink_managed_command_with_host,
};
pub use lint::{
    PRESET_LINT_SCHEMA_VERSION, PresetLintDiagnosticV1, PresetLintReportV1, PresetLintSeverity,
    PresetLintSummaryV1, lint_preset_path,
};
pub use memory::InMemoryHost;
pub use operation_lock::{HeldLocks, PublicationLocks};
pub use pack::{
    PRESET_BUNDLE_SCHEMA_VERSION, PresetPackArtifactV1, PresetPackArtifactV2, PresetPackArtifactV3,
    PresetPackReportV1, PresetPackReportV2, PresetPackReportV3, pack_preset_path,
    pack_preset_path_with_root,
};
pub use path_text::{is_git_metadata_entry, is_relative_preset_path};
pub use planner::{
    AppApprovedUpgradeOptions, AppArtifactPlanRequest, AppPlanRequest, AppRefreshPlanRequest,
    OpaqueSecretVersion, PlanningInputVersions, ShellPlanRequest, SysBootstrapPlanRequest,
    SysInitPlanRequest, SysManagedPlanRequest, SysProfilePlanRequest,
};
pub use planner::{BlockedAppPreview, sys_profile_block_paths};
pub use preset::{
    PresetFile, PresetFileOrigin, PresetSnapshot, PresetSourceKind, PresetValidationIssue,
    PresetValidationReport,
};
pub use preset_migration::{
    PRESET_MIGRATION_SCHEMA_VERSION, PresetMigrationActionV1, PresetMigrationBaseline,
    PresetMigrationDiagnosticV1, PresetMigrationEdit, PresetMigrationFileV1, PresetMigrationPlan,
    PresetMigrationReportV1, PresetMigrationSeverityV1, PresetMigrationStatusV1,
    PresetMigrationSummaryV1, plan_preset_migration, sha256,
};
pub use profile::{
    ManagedShellProfile, PathUpdateStatus, SHELL_SENTINEL_END, SHELL_SENTINEL_START,
    ShellConfigUpdate, ShellProfileRemoval, detach_account_shell_loader,
    managed_shell_profile_path, shell_source_command, supports_completion_registration,
};
pub use recovery_check::{RecoveryCheck, RecoveryChecks, RecoveryIssue, check_migration_journal};
pub use schema::{
    PRESET_SCHEMA_REFERENCE_VERSION, PresetSchemaReferenceV1, PresetSchemaReferenceV2,
    preset_schema_reference_v1, preset_schema_reference_v2,
};
pub use shell::{
    BunDependencyMode, BunRuntimeSpec, ExternalShellMode, LinkRuntime, SHELL_MANIFEST_FILE,
    SHELL_MANIFEST_SCHEMA_VERSION, ShellCacheReport, ShellCacheRequest, ShellCategory,
    ShellCompletionReport, ShellFile, ShellLifecycleReport, ShellLifecycleRequest, ShellManifest,
    ShellManifestEntry, ShellManifestUpdateScope, ShellScriptTemplate, ShellTarget,
    ShellTemplateReport, ShellType, ShellUninstallReport, ShellUninstallRequest,
    ShellUpgradeLifecycleReport, ShellUpgradeRequest, parse_shell_lifecycle_target,
    shell_catalog_command_names,
};
pub use shell_action_executor::{
    SHELL_OPERATION_JOURNAL_FILE, ShellOperationExecutionV1, ShellRecoveryReportV1,
};
pub use shell_launch::LiveBunLaunch;
use sys::split_dns_receipt;
pub use sys::{
    ManagedFileReceipt, RECEIPT_VERSION, REMOVED_FILE_DRIVER, ResourceConflict, ResourceOutcome,
    SYS_MANIFEST_FILE, SYS_MANIFEST_SCHEMA_VERSION, SplitDnsDomainRequest, SplitDnsReceipt,
    SysDriverKind, SysItemStatus, SysManagedAction, SysManagedReport, SysManagedRequest,
    SysRunEntry, SysRunManifest, SystemReceipt,
};
pub use sys_action_executor::{
    SYS_OPERATION_JOURNAL_FILE, SysOperationExecutionV1, SysRecoveryReportV1,
};
pub use sys_bootstrap::{
    SysBootstrapBatchReport, SysBootstrapBatchRequest, SysBootstrapReport, SysBootstrapRequest,
};
pub use sys_manifest::parse_sys_manifest;
pub use sys_model::{
    LoadedSysPreset, ResolvedSelection, SYS_PROFILE_PHASES, SelectionSource,
    ShellProfileBlockPosition, SysDetection, SysDetectionProbe, SysInstall, SysInstalledRow,
    SysItem, SysItemMode, SysItemOutcome, SysManifest, SysPackageProvider, SysProfile,
    SysProfilePhase, SysShellIntegration, SysShellKind, SysUpdateRow, SysUpgradeReport,
};
pub use sys_profile::{
    SysDetach, SysDifference, SysProfileStateReport, SysProfileStateRequest, detach_sys_loader,
};
pub use trust::ExternalCodeRequirementReport;
pub use validation::{
    PRESET_VALIDATION_SCHEMA_VERSION, PresetCategoryValidation, PresetDiagnostic,
    PresetDiagnosticSeverity, PresetValidationReportV1, PresetValidationSummary,
    capture_preset_migration_path, validate_preset_migration_candidate, validate_preset_path,
};

/// Local execution effects, separate from the historical V1 action lists.
/// Count actions, not files. A cleared journal alone is not a rollback.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct RecoverySummary {
    pub rolled_back: usize,
    pub committed_cleanup: usize,
    /// A retry may also discard backups for files restored by an earlier attempt.
    pub restored_cleanup: bool,
}

/// Development trust must distinguish managed Git sources at a reused path.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum OverlaySource {
    #[default]
    Local,
    Unverified,
    Managed(crate::plan::SnapshotDigestV1),
}

/// Fully resolved runtime inputs. Domain code must not rediscover these from
/// ambient process state.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RuntimeContext {
    /// Physical launcher binding when the selected state path traverses a parent.
    pub launcher_root: Option<PathBuf>,
    pub home_dir: PathBuf,
    pub shine_dir: PathBuf,
    pub presets_dir: PathBuf,
    pub bin_dir: PathBuf,
    pub cache_dir: PathBuf,
    pub data_dir: PathBuf,
    pub app_default_dest_root: PathBuf,
    pub overlay_dir: Option<PathBuf>,
    pub platform: RuntimePlatform,
    pub shell: ShellType,
    pub shell_config_paths: Vec<PathBuf>,
    /// Whole-Shell removal reviews every generated script. Account loaders are handled separately.
    pub self_uninstall_shell_profiles: bool,
    pub external_shell_mode: ExternalShellMode,
    pub is_external_presets: bool,
    /// Categories with ambiguous source provenance in an implicit state-local base.
    pub implicit_cache_categories: Option<std::collections::BTreeSet<String>>,
    /// Local selector evidence, independent of the reviewable code snapshot.
    pub overlay_source: OverlaySource,
    /// When supplied, only these captured physical roots can receive development
    /// grants. Isolated callers may use the category origins of their snapshot.
    pub development_roots: Option<BTreeMap<PresetSourceKind, PathBuf>>,
    pub trust_grants: Vec<crate::trust::TrustGrantV1>,
    pub linux_split_dns_ready: bool,
    pub running_as_admin: bool,
    pub captured_unix_time: u64,
    pub env: BTreeMap<String, String>,
    pub path_env: Option<String>,
    pub proxy_env: BTreeMap<String, String>,
}

impl RuntimeContext {
    /// Construct the deterministic defaults used by Core-only tests and
    /// embedders that do not need distribution policy.
    pub fn isolated(
        home_dir: PathBuf,
        shine_dir: PathBuf,
        presets_dir: PathBuf,
        bin_dir: PathBuf,
        platform: RuntimePlatform,
    ) -> Self {
        Self {
            launcher_root: None,
            cache_dir: shine_dir.join("cache"),
            data_dir: home_dir.join(".local/share"),
            app_default_dest_root: home_dir.join(".config"),
            home_dir: home_dir.clone(),
            shine_dir,
            presets_dir,
            bin_dir,
            overlay_dir: None,
            platform,
            shell: ShellType::default(),
            shell_config_paths: vec![home_dir.join(".zshrc")],
            self_uninstall_shell_profiles: false,
            external_shell_mode: ExternalShellMode::Snapshot,
            is_external_presets: false,
            implicit_cache_categories: Default::default(),
            overlay_source: OverlaySource::Local,
            development_roots: None,
            trust_grants: Vec::new(),
            linux_split_dns_ready: true,
            running_as_admin: false,
            captured_unix_time: 0,
            env: BTreeMap::new(),
            path_env: None,
            proxy_env: BTreeMap::new(),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum RuntimePlatform {
    Macos,
    Linux,
    Windows,
}

impl RuntimePlatform {
    pub const ALL: [Self; 3] = [Self::Macos, Self::Linux, Self::Windows];

    pub fn current() -> Self {
        if cfg!(target_os = "macos") {
            Self::Macos
        } else if cfg!(target_os = "windows") {
            Self::Windows
        } else {
            Self::Linux
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Macos => "macos",
            Self::Linux => "linux",
            Self::Windows => "windows",
        }
    }

    pub const fn is_unix(self) -> bool {
        matches!(self, Self::Macos | Self::Linux)
    }
}

enum SecretFileAccess {
    Observation(std::sync::Arc<dyn secret_files::SecretFileObservation>),
    Provider(std::sync::Arc<dyn secret_files::SecretFileProvider>),
}

/// Revalidate frontend-owned configuration after waiting for lifecycle locks.
/// A successful check still requires Core's ordinary plan and permission validation.
pub trait ConfigurationCheck: Send + Sync {
    fn verify(&self) -> std::pin::Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send + '_>>;

    /// Legacy Shell links and receipt-only changes can precede the first
    /// transaction. Notify only on actual publication, never on inspection.
    fn record_unlocked_change(&self) {}

    /// A new action that had to wait for the independent operation lock.
    fn verify_contended(
        &self,
    ) -> std::pin::Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send + '_>> {
        self.verify()
    }

    /// A new action under an already checked domain lock, with no further lock wait.
    fn verify_uncontended(
        &self,
    ) -> std::pin::Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send + '_>> {
        self.verify()
    }
}

/// Recheck the frontend's approved installation inventory under the Shell transaction locks.
pub trait SelfUninstallCheck<H>: Send + Sync {
    fn check<'a>(
        &'a self,
        runtime: &'a CoreRuntime<H>,
    ) -> std::pin::Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send + 'a>>;
}

/// Frontend-neutral runtime facade. Domain executors are added behind this
/// facade as their Phase 2 slices migrate.
pub struct CoreRuntime<H> {
    pub(crate) analysis: CodeAnalysisSession,
    analysis_source: std::sync::OnceLock<crate::plan::SnapshotDigestV1>,
    // Only source bytes from this runtime's immutable PresetSnapshot, never installed state.
    shell_snapshots: std::sync::Mutex<
        std::collections::BTreeMap<String, std::sync::Arc<shell::ShellSnapshotInventory>>,
    >,
    pub(crate) operation_code_grants: Vec<crate::trust::TrustGrantV1>,
    secret_changes: std::sync::Mutex<std::collections::BTreeSet<String>>,
    secret_access: Option<SecretFileAccess>,
    configuration_check: Option<Box<dyn ConfigurationCheck>>,
    held_locks: operation_lock::HeldLocks,
    self_uninstall_check: Option<Box<dyn SelfUninstallCheck<H>>>,
    host: H,
    installer_color: bool,
    installer_progress: (bool, Option<u16>),
    context: RuntimeContext,
    presets: std::sync::Arc<PresetSnapshot>,
}

impl<H> CoreRuntime<H> {
    pub fn new(host: H, context: RuntimeContext, presets: PresetSnapshot) -> Self {
        Self {
            operation_code_grants: Vec::new(),
            secret_access: None,
            configuration_check: None,
            held_locks: Default::default(),
            self_uninstall_check: None,
            secret_changes: std::sync::Mutex::new(Default::default()),
            analysis: CodeAnalysisSession::default(),
            analysis_source: std::sync::OnceLock::new(),
            shell_snapshots: Default::default(),
            host,
            installer_color: false,
            installer_progress: (false, None),
            context,
            presets: std::sync::Arc::new(presets),
        }
    }

    /// Share immutable inputs for a batch recheck, without copying action
    /// callbacks, decryption authority, transaction state or execution grants.
    pub(crate) fn observation_runtime(&self) -> Self
    where
        H: Clone,
    {
        let mut runtime = Self::new(
            self.host.clone(),
            self.context.clone(),
            self.presets().clone(),
        );
        runtime.secret_access = self.secret_access.as_ref().map(|access| {
            SecretFileAccess::Observation(match access {
                SecretFileAccess::Observation(io) => io.clone(),
                SecretFileAccess::Provider(io) => io.clone(),
            })
        });
        runtime
    }

    pub fn with_secret_file_provider(
        mut self,
        provider: std::sync::Arc<dyn secret_files::SecretFileProvider>,
    ) -> Self {
        self.secret_access = Some(SecretFileAccess::Provider(provider));
        self
    }

    pub fn with_configuration_check(mut self, check: Box<dyn ConfigurationCheck>) -> Self {
        self.configuration_check = Some(check);
        self
    }

    async fn verify_configuration(&self) -> anyhow::Result<()> {
        if let Some(check) = &self.configuration_check {
            check.verify().await?;
        }
        self.held_locks.verify()
    }

    async fn verify_action_inputs(&self) -> anyhow::Result<()> {
        if let Some(check) = &self.configuration_check {
            check.verify_uncontended().await?;
        }
        self.held_locks.verify()
    }

    pub fn with_self_uninstall_check(mut self, check: Box<dyn SelfUninstallCheck<H>>) -> Self {
        self.self_uninstall_check = Some(check);
        self
    }

    pub fn with_secret_file_observer(
        mut self,
        observer: std::sync::Arc<dyn secret_files::SecretFileObservation>,
    ) -> Self {
        self.secret_access = Some(SecretFileAccess::Observation(observer));
        self
    }

    fn secret_observer(&self) -> Option<&dyn secret_files::SecretFileObservation> {
        match self.secret_access.as_ref()? {
            SecretFileAccess::Observation(io) => Some(io.as_ref()),
            SecretFileAccess::Provider(io) => Some(io.as_ref()),
        }
    }

    fn secret_provider(&self) -> Option<&dyn secret_files::SecretFileProvider> {
        match self.secret_access.as_ref()? {
            SecretFileAccess::Observation(_) => None,
            SecretFileAccess::Provider(io) => Some(io.as_ref()),
        }
    }

    pub(crate) fn replace_persistent_trust_grants(
        &mut self,
        grants: Vec<crate::trust::TrustGrantV1>,
    ) {
        self.context.trust_grants = grants;
    }

    pub fn context(&self) -> &RuntimeContext {
        &self.context
    }

    /// Supply explicit Sys bootstrap proxy inputs before review or execution.
    /// Approval validation still binds the resulting captured inputs.
    pub fn with_proxy_env(mut self, proxy_env: BTreeMap<String, String>) -> Self {
        self.context.proxy_env = proxy_env;
        self
    }

    /// Cosmetic Cargo color preference for captured Sys installers; defaults to off.
    /// Frontends must respect explicit user color settings before enabling this fallback.
    pub fn with_installer_color(mut self, enabled: bool) -> Self {
        self.installer_color = enabled;
        self
    }

    /// Cosmetic Cargo single-line progress defaults, selected by the frontend.
    pub fn with_installer_progress(mut self, enable: bool, width: Option<u16>) -> Self {
        self.installer_progress = (enable, width);
        self
    }

    #[cfg(test)]
    pub(crate) fn context_mut_for_test(&mut self) -> &mut RuntimeContext {
        &mut self.context
    }

    pub fn presets(&self) -> &PresetSnapshot {
        &self.presets
    }

    /// Local source label, using the installed preset cache path for embedded resources.
    fn preset_source_path(&self, kind: &str, category: &str, source: &std::path::Path) -> PathBuf {
        let logical = format!("{kind}/{category}/{}", path_text::preset_path(source));
        self.presets()
            .origin(&logical)
            .and_then(|origin| origin.physical_path.clone())
            .unwrap_or_else(|| self.context().presets_dir.join(logical))
    }

    /// Transfer captured source bytes and origins independently of the runtime's approval state.
    pub fn into_presets(self) -> PresetSnapshot {
        std::sync::Arc::unwrap_or_clone(self.presets)
    }

    pub fn host(&self) -> &H {
        &self.host
    }

    pub fn validate(&self) -> PresetValidationReport {
        self.presets.validate()
    }
}

pub use app::{
    AppArtifact, AppArtifactAction, AppArtifactRequest, AppCacheRequest, AppCategory,
    AppDestinationRoot, AppFile, AppFileAction, AppFileLifecycleReport, AppGenerator,
    AppGeneratorRequest, AppHook, AppHookAction, AppHookPhase, AppHookReport, AppHookRequest,
    AppInspectionOptions, AppLifecycleReport, AppLifecycleRequest, AppListMode, AppRefreshRequest,
    AppUninstallLifecycleRequest, AppUpgradeLifecycleReport, AppUpgradeRequest, ArtifactRuntime,
};
pub use bootstrap::{
    MissingPresetRoots, PresetSnapshotRequest, PresetSnapshotSource,
    capture_embedded_preset_snapshot, capture_lifecycle_preset_snapshot, capture_preset_snapshot,
    capture_preset_snapshot_with_policy,
};
pub use preset_tree::{PresetTree, read_preset_file_at};
