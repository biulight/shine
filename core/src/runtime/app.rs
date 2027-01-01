#[cfg(test)]
mod privileged_tests;
use super::managed_json::{
    installed_json_hash, managed_json_hash, merge_managed_json_bytes, remove_managed_json_bytes,
};
mod artifact;
mod assessment;
#[cfg(test)]
mod assessment_tests;
pub(super) mod cache;
#[cfg(test)]
mod execution_tests;
mod generator;
mod hooks;
mod inspect;
#[cfg(test)]
mod inspection_contract_tests;
mod lifecycle;
mod outcome;
mod refresh;
mod refresh_selection;
pub(super) use refresh_selection::{SelectedRefreshFile, select_refresh_files};
#[cfg(test)]
mod refresh_tests;
mod upgrade;
use outcome::{AppFileOutcome, AppFileReportContext, RefreshChange};

use super::metadata_diagnostic::{MetadataDiagnosticError, MetadataDiagnosticKind};
use crate::action::{ActionIrV1, ActionKindV1, DeclarativeActionV1};
use crate::env::EnvVarSpec;
use crate::install::file_ops::{
    InstallOutcome, UninstallOutcome, install_bytes_with_host, uninstall_entry_with_host,
};
use crate::install::manifest::app_source_parts;
use crate::install::{AppEntry, AppInstallStrategy, AppManifest, hash_content};
use crate::lifecycle::{
    LifecycleEffect, LifecycleOperation, LifecycleOutcomeV1, LifecycleResultV1, LifecycleStatus,
};
use crate::permission::PermissionDeclarationV1;
use crate::plan::{PermissionV1, PlanActionV1, PlanApprovalV1, PlanStepKindV1, PlanV1};
use crate::runtime::{
    AppFileInspection, CoreRuntime, FileSystemHost, FileSystemObservationHost, InspectionChange,
    InspectionFileStatus, PrivilegedFileSystemHost, ProcessHost, ProcessIo, ProcessRequest,
    RuntimeEvent, RuntimeInteraction, RuntimeObserver,
};
use crate::trust::TrustCapabilityV1;
use anyhow::{Context, Result, bail};
use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::path::PathBuf;

#[derive(Debug, Clone)]
pub struct AppCategory {
    pub name: String,
    pub description: Option<String>,
    pub destination_root: Option<String>,
    pub files: Vec<AppFile>,
    pub secret_files: Vec<super::secret_files::AppSecretFile>,
    pub list_mode: AppListMode,
    pub post_upgrade: Vec<AppHook>,
    pub post_install: Vec<AppHook>,
    pub uses_metadata: bool,
    pub has_explicit_files: bool,
    pub artifact: Option<AppArtifact>,
    pub permissions: Option<PermissionDeclarationV1>,
    /// Version of the App metadata grammar. Absence is the legacy v1 grammar.
    pub metadata_schema_version: u32,
    /// Whether the effective `shine.toml` came from the user overlay layer.
    pub metadata_is_overlay: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppListMode {
    Category,
    Files,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppHook {
    pub action: AppHookAction,
    pub args: Vec<String>,
    pub show_output: bool,
    pub env: Vec<EnvVarSpec>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AppHookAction {
    Command(String),
    Script {
        script: PathBuf,
        runtime: ArtifactRuntime,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ArtifactRuntime {
    #[default]
    Native,
    Bun,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppArtifact {
    pub script: String,
    pub teardown: Option<String>,
    pub runtime: ArtifactRuntime,
    pub env: Vec<EnvVarSpec>,
}

#[derive(Debug, Clone)]
pub struct AppFile {
    pub source_rel: PathBuf,
    pub target_rel: PathBuf,
    pub destination_root: Option<AppDestinationRoot>,
    pub description: Option<String>,
    pub display_name: Option<String>,
    pub legacy_dest_annotation: Option<String>,
    pub transforms: Vec<String>,
    pub install_strategy: AppInstallStrategy,
    pub requires_admin: bool,
    pub restart_hint: Option<String>,
    pub generator: Option<AppGenerator>,
}

impl AppInstallStrategy {
    pub(super) fn non_regular_diagnostic(&self) -> &'static str {
        if self.is_copy() {
            "app_copy_destination_not_regular"
        } else {
            "app_json_destination_not_regular"
        }
    }
}

impl AppFile {
    pub(super) fn is_static_copy(&self) -> bool {
        self.generator.is_none() && self.install_strategy.is_copy()
    }

    pub(super) fn plan_steps<'a>(
        &self,
        plan: &'a PlanV1,
        target: &str,
    ) -> impl Iterator<Item = &'a crate::plan::PlanStepV1> {
        let source = self.source_rel.to_string_lossy();
        plan.steps
            .iter()
            .filter(move |s| s.target == target && s.resource.as_deref() == Some(source.as_ref()))
    }

    pub(super) fn update_kind<'a>(
        &self,
        plan: &'a PlanV1,
        target: &str,
    ) -> Option<&'a PlanStepKindV1> {
        self.plan_steps(plan, target)
            .find(|step| step.action == PlanActionV1::Update)
            .and_then(|step| step.kind.as_ref())
    }

    pub(super) fn logical_source(&self, category: &str) -> String {
        logical_app_source_key(category, &self.source_rel)
    }
}

impl AppEntry {
    pub(super) fn logical_source(&self) -> String {
        app_source_parts(&self.source).map_or_else(
            || self.source.clone(),
            |(category, resource)| logical_app_source_key(category, Path::new(resource)),
        )
    }
}

impl AppManifest {
    fn matching_entry_mut(&mut self, entry: &AppEntry) -> Result<&mut AppEntry> {
        self.entries
            .iter_mut()
            .find(|e| *e == entry)
            .context("missing App receipt")
    }

    pub(super) fn installed_categories(
        &self,
        secrets: &super::secret_files::SecretStore,
    ) -> BTreeSet<String> {
        self.entries
            .iter()
            .filter_map(|entry| {
                app_source_parts(&entry.source).map(|(category, _)| category.to_owned())
            })
            .chain(secrets.entries.iter().map(|entry| entry.category.clone()))
            .collect()
    }

    /// Legacy relocations appended a second receipt. Only the newest receipt
    /// for each logical source authorizes changes to installed files.
    pub(super) fn effective_entries(&self, category: Option<&str>) -> Vec<&AppEntry> {
        let mut seen = BTreeSet::new();
        let mut entries: Vec<_> = self
            .entries
            .iter()
            .rev()
            .filter(|entry| entry.in_category(category) && seen.insert(entry.logical_source()))
            .collect();
        entries.reverse();
        entries
    }
}

fn logical_app_source_key(category: &str, resource: &Path) -> String {
    format!(
        "app/{category}/{}",
        super::review_path::logical_path(resource)
    )
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AppDestinationRoot {
    Path(String),
    DataDir(PathBuf),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppGenerator {
    pub script: PathBuf,
    pub runtime: ArtifactRuntime,
    pub env: Vec<EnvVarSpec>,
    pub when_env: String,
    pub auto: bool,
    pub fallback: Option<Box<AppGenerator>>,
}

impl AppGenerator {
    /// Called on the selected generator. Selection still uses key presence for compatibility.
    pub(super) fn refresh_input_missing(&self, env: &BTreeMap<String, String>) -> bool {
        env.get(&self.when_env)
            .is_none_or(|value| value.trim().is_empty())
    }

    pub(super) fn selected(&self, env: &BTreeMap<String, String>) -> &Self {
        if !env.contains_key(&self.when_env)
            && let Some(fallback) = self.fallback.as_deref()
            && env.contains_key(&fallback.when_env)
        {
            return fallback;
        }
        self
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AppHookPhase {
    PostInstall,
    PostUpgrade,
}

#[derive(Clone, Debug)]
pub struct AppHookRequest {
    pub categories: Vec<AppCategory>,
    pub changed: BTreeSet<String>,
    pub phase: AppHookPhase,
    pub show_success: bool,
}

#[derive(Clone, Debug)]
pub struct AppGeneratorRequest {
    pub category: String,
    pub source: String,
    pub generator: AppGenerator,
    pub explicit: bool,
}

#[derive(Clone, Debug, Default)]
pub struct AppInspectionOptions {
    /// Execute generators while deriving desired content. This is an explicit
    /// code-execution mode, not part of ordinary read-only inspection.
    pub run_generators: bool,
    /// Restrict inspection to these App categories when non-empty.
    pub categories: Vec<String>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AppArtifactAction {
    Apply,
    Remove,
}

#[derive(Clone, Debug)]
pub struct AppArtifactRequest {
    pub category: String,
    pub artifact: AppArtifact,
    pub action: AppArtifactAction,
    pub implicit: bool,
    pub dry_run: bool,
}

#[derive(Clone, Debug)]
pub struct AppCacheRequest {
    pub prefix: String,
    pub dry_run: bool,
    pub remove: bool,
    pub purge: bool,
    pub overwrite: bool,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct AppHookReport {
    pub outcomes: Vec<LifecycleOutcomeV1>,
    pub notes: Vec<String>,
}

/// Domain request for a complete App install. `target` is a category name;
/// source discovery, assessment and persistence remain inside Core.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct AppLifecycleRequest {
    pub target: Option<String>,
    pub dry_run: bool,
    pub force: bool,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct AppUninstallLifecycleRequest {
    pub target: Option<String>,
    pub dry_run: bool,
    pub force: bool,
    pub purge: bool,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct AppRefreshRequest {
    pub category: String,
    pub file: Option<PathBuf>,
    pub force: bool,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct AppUpgradeRequest {
    pub category: Option<String>,
    pub prune_stale: bool,
    pub prompt_stale: bool,
    pub show_hook_success: bool,
}

#[derive(Clone, Debug)]
pub struct AppUpgradeLifecycleReport {
    pub files: Vec<AppFileLifecycleReport>,
    pub updated_categories: Vec<String>,
    pub skipped: usize,
    pub failed: usize,
    pub user_modified: usize,
    pub restart_hints: BTreeSet<String>,
    pub lifecycle: LifecycleResultV1,
}

#[derive(Clone, Debug)]
pub struct AppFileLifecycleReport {
    pub category: String,
    pub source: PathBuf,
    pub destination: PathBuf,
    pub transforms: Vec<String>,
    pub backup: Option<PathBuf>,
    /// Receipt-owned strategy for uninstall guidance; absent for other operations.
    pub uninstall_strategy: Option<AppInstallStrategy>,
    pub restart_hint: Option<String>,
    pub generator_error: Option<String>,
    pub error: Option<String>,
    pub status: LifecycleStatus,
    pub action: AppFileAction,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AppFileAction {
    Installed,
    BackedUp,
    Unchanged,
    PreviewInstall,
    GeneratorPreserved,
    Removed,
    Restored,
    ForceRemoved,
    ForceRestored,
    Missing,
    UserModified,
    PreviewRemove,
    Failed,
}

#[derive(Clone, Debug)]
pub struct AppLifecycleReport {
    pub categories: Vec<AppCategory>,
    pub files: Vec<AppFileLifecycleReport>,
    pub lifecycle: LifecycleResultV1,
}

#[derive(Clone, Debug)]
struct AssessedAppFile {
    category: AppCategory,
    file: AppFile,
    destination: PathBuf,
    content: AppContentAssessment,
}

impl AssessedAppFile {
    fn uses_env(&self) -> bool {
        matches!(self.content, AppContentAssessment::Generated(_))
            || self.file.transforms.iter().any(|v| v == "template")
    }

    fn unchanged_by_plan(&self, plan: &PlanV1) -> bool {
        let upgrade = plan.operation == crate::plan::PlanOperationV1::Upgrade;
        if self.file.generator.is_some() {
            if !upgrade || self.defers_manual_refresh(plan) {
                return false;
            }
        } else if !self.file.requires_admin || (!upgrade && !self.file.install_strategy.is_copy()) {
            return false;
        }
        let target = format!("app/{}", self.category.name);
        self.file
            .plan_steps(plan, &target)
            .any(|step| step.action == PlanActionV1::None)
    }

    fn keeps_personal_file(&self, manifest: &AppManifest) -> bool {
        manifest
            .find_by_source(&self.file.logical_source(&self.category.name))
            .is_some_and(|entry| self.file.keeps_personal_file(entry, &self.destination))
    }
}

#[derive(Clone, Debug)]
enum AppContentAssessment {
    Ready(Vec<u8>),
    Generated(Vec<u8>),
    NotEvaluated,
    TrustRequired { error: String },
    EvaluationFailed { error: String },
}

impl AppContentAssessment {
    fn bytes(&self) -> Option<&[u8]> {
        match self {
            Self::Ready(bytes) | Self::Generated(bytes) => Some(bytes),
            Self::NotEvaluated | Self::TrustRequired { .. } | Self::EvaluationFailed { .. } => None,
        }
    }

    fn error(&self) -> Option<&str> {
        match self {
            Self::TrustRequired { error } | Self::EvaluationFailed { error } => Some(error),
            Self::Ready(_) | Self::Generated(_) | Self::NotEvaluated => None,
        }
    }

    fn diagnostic(&self) -> Option<&'static str> {
        match self {
            Self::Ready(_) | Self::Generated(_) => None,
            Self::NotEvaluated => Some("app_generator_not_evaluated"),
            Self::TrustRequired { .. } => Some("app_generator_trust_required"),
            Self::EvaluationFailed { .. } => Some("app_generator_evaluation_failed"),
        }
    }

    fn generator_status(&self) -> Option<InspectionFileStatus> {
        match self {
            Self::Ready(_) | Self::Generated(_) => None,
            Self::NotEvaluated => Some(InspectionFileStatus::GeneratorNotEvaluated),
            Self::TrustRequired { .. } => Some(InspectionFileStatus::GeneratorTrustRequired),
            Self::EvaluationFailed { .. } => Some(InspectionFileStatus::GeneratorEvaluationFailed),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum AppAssessmentPolicy<'a> {
    InstallPreview,
    Install,
    Upgrade(&'a PlanV1),
    InspectEvaluated,
}

const APP_RECOVERY_HINT: &str =
    "Review the interrupted operation with `shine app recover` before retrying.";

fn plan_preserves_app_file(plan: &PlanV1, target: &str, resource: &str) -> bool {
    plan.steps.iter().any(|step| {
        step.target == target
            && step.resource.as_deref() == Some(resource)
            && step.action == PlanActionV1::Preserve
    })
}

pub(super) struct AppActions {
    pub(super) files: Vec<ActionIrV1>,
    pub(super) changed: BTreeSet<String>,
}

pub(super) struct ApprovedAppInstall<'a> {
    pub(super) replace_managed: bool,
    pub(super) reviewed_targets: &'a BTreeMap<String, Vec<u8>>,
    pub(super) plan: &'a PlanV1,
    pub(super) approval: &'a PlanApprovalV1,
    pub(super) action_irs: Vec<ActionIrV1>,
}

impl ApprovedAppInstall<'_> {
    fn take_action(&mut self, target: &str, resource: &str) -> Option<ActionIrV1> {
        let index = self.action_irs.iter().position(|ir| {
            matches!(ir.actions.as_slice(), [a] if a.target == target && a.resource == resource)
        })?;
        Some(self.action_irs.remove(index))
    }
}

struct ApprovedAppUninstall<'a> {
    plan: &'a PlanV1,
    approval: &'a PlanApprovalV1,
    action_irs: Vec<ActionIrV1>,
}

impl LifecycleResultV1 {
    fn app_target_failed(&self, target: &str) -> bool {
        self.outcomes.iter().any(|row| {
            row.target == target
                && (row.status == LifecycleStatus::Failed
                    || row.diagnostic_codes == ["app_generator_unavailable"])
        })
    }
}

impl AppLifecycleReport {
    fn new(operation: LifecycleOperation, dry_run: bool, categories: Vec<AppCategory>) -> Self {
        Self {
            categories,
            files: Vec::new(),
            lifecycle: LifecycleResultV1::new(operation, dry_run),
        }
    }
}

impl<H> CoreRuntime<H>
where
    H: FileSystemHost + PrivilegedFileSystemHost + ProcessHost,
{
    /// Execute the complete App install lifecycle from one immutable preset
    /// snapshot. Generators are assessed once before the first mutation and
    /// their result is reused for installation, receipt hashing and hooks.
    #[cfg(test)]
    pub(crate) async fn install_apps(
        &self,
        request: AppLifecycleRequest,
        observer: &mut impl RuntimeObserver,
        interaction: &mut impl RuntimeInteraction,
    ) -> Result<AppLifecycleReport> {
        self.install_apps_inner(request, None, None, BTreeSet::new(), observer, interaction)
            .await
    }

    /// Reconcile installed resources and receipts while preserving unverified
    /// teardown scripts and preset files.
    pub(crate) async fn uninstall_apps(
        &self,
        request: AppUninstallLifecycleRequest,
        plan: &PlanV1,
        observer: &mut impl RuntimeObserver,
        interaction: &mut impl RuntimeInteraction,
    ) -> Result<AppLifecycleReport> {
        self.uninstall_apps_inner(request, plan, None, observer, interaction)
            .await
    }

    pub(crate) async fn uninstall_apps_with_approved_actions(
        &self,
        request: AppUninstallLifecycleRequest,
        plan: &PlanV1,
        approval: &PlanApprovalV1,
        action_irs: Vec<ActionIrV1>,
        observer: &mut impl RuntimeObserver,
        interaction: &mut impl RuntimeInteraction,
    ) -> Result<AppLifecycleReport> {
        self.uninstall_apps_inner(
            request,
            plan,
            Some(ApprovedAppUninstall {
                plan,
                approval,
                action_irs,
            }),
            observer,
            interaction,
        )
        .await
    }

    async fn execute_app_file_write(
        &self,
        approved: &ApprovedAppInstall<'_>,
        ir: ActionIrV1,
        content: &[u8],
    ) -> Result<super::AppOperationExecutionV1> {
        let (plan, approval) = (approved.plan, approved.approval);
        match ir.actions[0].kind {
            ActionKindV1::MergeManagedJson { .. } => {
                self.execute_app_managed_json_merge_approved(plan, approval, ir, content)
                    .await
            }
            ActionKindV1::UpdateManagedFile { .. } => {
                self.execute_app_managed_file_update_approved(plan, approval, ir, content)
                    .await
            }
            ActionKindV1::CreateManagedFile { .. }
            | ActionKindV1::CreateManagedFileWithBackup { .. } => {
                self.execute_app_managed_file_creation_approved(plan, approval, ir, content)
                    .await
            }
            _ => bail!("unexpected approved App write action"),
        }
    }

    // A first generation or narrower ownership can change only the receipt.
    // Never infer a successful evaluation from a static fallback.
    async fn update_matching_app_receipt(
        &self,
        approved: &ApprovedAppInstall<'_>,
        manifest: &mut AppManifest,
        assessment: &AssessedAppFile,
        entry: &AppEntry,
        hash: u64,
        effects: &mut Vec<LifecycleEffect>,
    ) -> Result<bool> {
        let file = &assessment.file;
        let same_strategy = entry.install_strategy == file.install_strategy;
        let first_generation = same_strategy
            && hash == entry.content_hash
            && !entry.uses_env
            && matches!(assessment.content, AppContentAssessment::Generated(_));
        let change_ownership = !same_strategy
            && entry.requires_admin == file.requires_admin
            && (file.generator.is_some()
                || file.reduces_json_ownership(entry)
                || entry.install_strategy.is_copy() != file.install_strategy.is_copy());
        if entry.destination != assessment.destination || !(first_generation || change_ownership) {
            return Ok(false);
        }
        let source = file.logical_source(&assessment.category.name);
        if !entry.matches_source(&source) {
            bail!("App source changed after approval");
        }
        let Some((bytes, _)) = self
            .reviewed_app_bytes(approved, &source, &entry.destination)
            .await?
        else {
            return Ok(false);
        };
        let current = installed_strategy_hash(&file.install_strategy, &bytes)?;
        // Bind the first generation before restoring missing keys or replacing a
        // reviewed edit. Only --replace-managed admits an edited file here.
        let repair = first_generation
            && current != Some(hash)
            && entry.requires_admin == file.requires_admin;
        if !repair && current != Some(hash) {
            return Ok(false);
        }
        if let Some(review) =
            file.reviewed_json_keys(approved.plan, &format!("app/{}", assessment.category.name))
        {
            review.validate_destination(Some(&bytes))?;
        }
        if self.inspect_app_manifest().await?.entries != manifest.entries {
            bail!("App installation records changed. Review the operation again.");
        }
        let saved = manifest.matching_entry_mut(entry)?;
        saved.uses_env |= assessment.uses_env();
        saved.content_hash = hash;
        saved.install_strategy = file.install_strategy.clone();
        manifest.save(&self.io(), &self.context.shine_dir).await?;
        if repair {
            effects.push(LifecycleEffect::ReceiptWritten);
            self.reviewed_app_bytes(approved, &source, &entry.destination)
                .await?;
        }
        Ok(!repair)
    }

    // Bind only the evaluated file effect. Recovery must never rerun the generator.
    async fn take_app_file_action(
        &self,
        approved: &mut ApprovedAppInstall<'_>,
        assessment: &AssessedAppFile,
        manifest: &AppManifest,
        hash: u64,
        payload: &mut Cow<'_, [u8]>,
    ) -> Result<Option<ActionIrV1>> {
        let file = &assessment.file;
        let target = format!("app/{}", assessment.category.name);
        let resource = file.source_rel.display().to_string();
        let kind = file.update_kind(approved.plan, &target);
        if kind == Some(&PlanStepKindV1::AppMatchingReceiptUpdate) {
            bail!("App content no longer matches the approved receipt-only update");
        }
        if let Some(action) = approved.take_action(&target, &resource) {
            return Ok(Some(action));
        }
        let bind = |mut action: DeclarativeActionV1| {
            let id = action.bind_generated_identity(&approved.approval.plan_fingerprint.as_hex());
            Some(ActionIrV1::new(id, vec![action]))
        };
        let source = file.logical_source(&assessment.category.name);
        let entry = manifest.find_by_source(&source);
        let switching = entry.filter(|e| {
            e.destination == assessment.destination
                && e.install_strategy.is_copy() != file.install_strategy.is_copy()
        });
        let original = if switching.is_some()
            || approved.plan.operation == crate::plan::PlanOperationV1::Install
        {
            self.reviewed_app_bytes(approved, &source, &assessment.destination)
                .await?
        } else {
            None
        };
        if let Some(previous) = switching {
            // Roll back to the exact previous bytes. Re-serializing a JSON subset
            // would invalidate the old Copy receipt even with identical values.
            let current = original.as_ref().map(|(bytes, _)| bytes.as_slice());
            if let AppInstallStrategy::JsonMerge { managed_keys, .. } = &file.install_strategy {
                *payload = Cow::Owned(merge_managed_json_bytes(current, payload, managed_keys)?);
            }
            let whole = hash_content(payload);
            let mut action = if let Some((bytes, mode)) = original {
                let mut spec = previous.copy_update_spec(mode, whole);
                spec.original_hash = hash_content(&bytes);
                DeclarativeActionV1::update_managed_file(
                    format!("switch:{target}/{resource}"),
                    &target,
                    &resource,
                    spec,
                )
            } else {
                previous.recreate_copy(&target, &resource, whole)
            };
            action.rollback = crate::action::RollbackSupportV1::RestoreAppStrategy {
                previous: Box::new(previous.clone()),
                desired: Box::new(app_entry(assessment, hash, previous.backup.clone())),
            };
            return Ok(bind(action));
        }
        // Forced static Copy replacements, like evaluated generators, bind
        // the reviewed bytes here. They may differ from the old receipt.
        let forced_copy = approved.replace_managed
            && file.is_static_copy()
            && original.is_some()
            && entry.is_some_and(|e| {
                e.destination == assessment.destination
                    && e.requires_admin == file.requires_admin
                    && e.content_hash != hash
            });
        if file.generator.is_none() && !forced_copy {
            return Ok(None);
        }
        let creation = entry.is_none() && (file.install_strategy.is_copy() || !file.requires_admin);
        let update = forced_copy
            || matches!(
                kind,
                Some(PlanStepKindV1::AppGeneratedFileUpdate | PlanStepKindV1::AppFileRecreation)
            );
        if !creation
            && !update
            && !file
                .reviewed_json_keys(approved.plan, &target)
                .is_some_and(|review| {
                    !review.adopted.is_empty() || !review.newly_personal.is_empty()
                })
        {
            return Ok(None);
        }

        let action = if file.install_strategy.is_copy() {
            let destination = &assessment.destination;
            if entry.is_some_and(|e| e.content_hash == hash) {
                return Ok(None);
            }
            if let Some(entry) = entry
                && kind == Some(&PlanStepKindV1::AppFileRecreation)
            {
                entry.recreate_copy(&target, &resource, hash)
            } else if let Some(entry) = entry {
                let (original_hash, mode) = if let Some((bytes, mode)) = &original {
                    (hash_content(bytes), *mode)
                } else {
                    let metadata = self
                        .copy_destination_metadata(destination)
                        .await?
                        .context("generated App update destination disappeared after approval")?;
                    (entry.content_hash, metadata.unix_mode)
                };
                let mut spec = entry.copy_update_spec(mode, hash);
                spec.original_hash = original_hash;
                let mut action = DeclarativeActionV1::update_managed_file(
                    format!("update:{target}/{resource}"),
                    &target,
                    &resource,
                    spec,
                );
                if original_hash != entry.content_hash {
                    if !approved.replace_managed {
                        bail!("App destination changed after Plan approval");
                    }
                    action.rollback = crate::action::RollbackSupportV1::RestoreEditedCopy {
                        previous_hash: entry.content_hash,
                        previous_uses_env: entry.uses_env,
                    };
                }
                action
            } else {
                self.app_copy_creation(
                    manifest,
                    (&target, &resource),
                    destination.clone(),
                    file,
                    original.as_ref().map(|(bytes, _)| bytes.as_slice()),
                    hash,
                )
                .await?
            }
        } else {
            // Adopting matching keys only changes ownership. Keep the user's original bytes.
            if creation
                && let Some((bytes, _)) = &original
                && installed_strategy_hash(&file.install_strategy, bytes)? == Some(hash)
            {
                return Ok(None);
            }
            let Some(spec) = self
                .app_json_merge_spec(approved.plan, manifest, &assessment.category, file, hash)
                .await?
            else {
                if creation
                    || (update
                        && entry.is_some_and(|e| {
                            e.content_hash != hash || e.install_strategy != file.install_strategy
                        }))
                {
                    bail!("missing generated JSON transaction after approval");
                }
                return Ok(None);
            };
            if let Some((bytes, mode)) = &original
                && (spec.original_hash != Some(hash_content(bytes)) || spec.original_mode != *mode)
            {
                bail!("App destination changed after Plan approval");
            }
            DeclarativeActionV1::merge_managed_json(
                format!("merge-json:{target}/{resource}"),
                &target,
                &resource,
                spec,
            )
        };
        Ok(bind(action))
    }

    async fn installed_app_bytes(&self, path: &Path) -> Result<Option<Vec<u8>>> {
        match self.host.read(path).await {
            Ok(bytes) => Ok(Some(bytes)),
            Err(error) if error.is_not_found() => Ok(None),
            Err(error) => Err(error.into_anyhow("reading installed App file")),
        }
    }

    async fn installed_app_hash(&self, entry: &AppEntry) -> Result<Option<u64>> {
        match self.installed_app_bytes(&entry.destination).await? {
            Some(bytes) => installed_strategy_hash(&entry.install_strategy, &bytes),
            None => Ok(None),
        }
    }

    // An ownership or lock failure invalidates the batch. Only publication
    // failure belongs to the individual file's lifecycle report.
    async fn recreate_unchanged_app_file(
        &self,
        manifest: &mut AppManifest,
        assessment: &AssessedAppFile,
        entry: &AppEntry,
        content: &[u8],
        desired_hash: u64,
        effects: &mut Vec<LifecycleEffect>,
    ) -> Result<Result<InstallOutcome>> {
        if entry.destination != assessment.destination
            || entry.requires_admin != assessment.file.requires_admin
            || desired_hash != entry.content_hash
            || entry.install_strategy != assessment.file.install_strategy
        {
            bail!("App recreation requires an approved file action");
        }
        // Identical receipts cannot distinguish commit from rollback. Publish
        // the complete file only while its reviewed location is still free.
        let io = self.action_io();
        let _guard = io.acquire_privileged_operation().await?;
        let current = self.inspect_app_manifest().await?;
        let paths = crate::runtime::file_claims::app_managed_paths(
            &entry.destination,
            entry.backup.as_deref(),
        );
        self.check_mirror_paths(&paths).await?;
        if current.entries != manifest.entries
            || crate::runtime::file_claims::AppPathClaims::recorded(&current)
                .conflict(self.host(), &paths)
                .await?
                .is_some()
        {
            bail!("App file ownership changed before recreation");
        }
        let merged;
        let bytes = match &entry.install_strategy {
            AppInstallStrategy::Copy => content,
            AppInstallStrategy::JsonMerge { managed_keys, .. } => {
                merged = merge_managed_json_bytes(None, content, managed_keys)?;
                &merged
            }
        };
        // A later key review must not mistake the first generated result for a
        // static file. Persist the marker first so a failed save leaves a retryable gap.
        if assessment.uses_env() && !entry.uses_env {
            if self
                .copy_destination_metadata(&entry.destination)
                .await?
                .is_some()
            {
                bail!("App recreation requires an absent destination");
            }
            manifest.matching_entry_mut(entry)?.uses_env = true;
            manifest.save(&self.io(), &self.context.shine_dir).await?;
            effects.push(LifecycleEffect::ReceiptWritten);
        }
        Ok(io
            .create_app_file(&entry.destination, bytes, entry.requires_admin, None)
            .await
            .map(|()| InstallOutcome::Installed { hash: desired_hash }))
    }

    async fn install_app_content(
        &self,
        file: &AppFile,
        content: &[u8],
        destination: &Path,
        previous: Option<(&AppEntry, Option<&crate::plan::AppJsonKeysV1>)>,
        dry_run: bool,
        force: bool,
    ) -> Result<InstallOutcome> {
        let present = self.copy_destination_metadata(destination).await?.is_some();
        let review = previous.and_then(|(_, review)| review);
        let previous = previous.map(|(entry, _)| entry);
        let transition = previous.filter(|entry| entry.install_strategy != file.install_strategy);
        // Validate new key claims against the same object used to build the merge.
        let current = if transition.is_some() || (!dry_run && !file.install_strategy.is_copy()) {
            self.installed_app_bytes(destination).await?
        } else {
            None
        };
        if let Some(review) = review {
            review.validate_destination(current.as_deref())?;
        }
        if let Some(entry) = transition {
            if let Some(code) = super::app_change::strategy_conflict(
                entry,
                &file.install_strategy,
                destination,
                current.as_deref(),
                review.map(|r| &r.adopted),
            ) {
                bail!("App installation strategy conflicts with the installed receipt ({code})");
            }
            if !force
                && let Some(bytes) = current.as_deref()
                && installed_strategy_hash(&entry.install_strategy, bytes)?
                    .is_some_and(|hash| hash != entry.content_hash)
            {
                bail!("installed App file changed during strategy transition");
            }
        }
        if !dry_run && !file.requires_admin {
            self.verify_action_inputs().await?;
        }
        let is_managed = previous.is_some();
        match &file.install_strategy {
            AppInstallStrategy::Copy if !dry_run && is_managed && !present => {
                let io = self.action_io();
                let _guard = io.acquire_privileged_operation().await?;
                io.create_app_file(destination, content, file.requires_admin, None)
                    .await?;
                Ok(InstallOutcome::Installed {
                    hash: hash_content(content),
                })
            }
            AppInstallStrategy::Copy if file.requires_admin => {
                install_privileged_bytes(
                    &self.action_io(),
                    content,
                    destination,
                    is_managed,
                    dry_run,
                    force,
                )
                .await
            }
            AppInstallStrategy::Copy => {
                install_bytes_with_host(
                    &self.io(),
                    content,
                    destination,
                    is_managed,
                    dry_run,
                    force,
                )
                .await
            }
            AppInstallStrategy::JsonMerge { .. } if dry_run => Ok(InstallOutcome::DryRun),
            AppInstallStrategy::JsonMerge { managed_keys, .. } => {
                install_json_merge(
                    &self.io(),
                    content,
                    destination,
                    current.as_deref(),
                    managed_keys,
                )
                .await
            }
        }
    }

    async fn uninstall_app_entry(
        &self,
        io: super::guarded_io::GuardedIo<'_, H>,
        entry: &AppEntry,
        dry_run: bool,
        force: bool,
    ) -> Result<UninstallOutcome> {
        if let Some(code) = entry.removal_conflict() {
            bail!("cannot remove this App receipt and restore its backup ({code})");
        }
        if entry.install_strategy.has_only_personal_keys() {
            return Ok(UninstallOutcome::NotFound);
        }
        if dry_run {
            if let Some(code) =
                crate::install::file_ops::backup_restore_conflict(&self.host, entry).await?
            {
                bail!("cannot preview restoration of the recorded backup ({code})");
            }
            let current = match self.host.read(&entry.destination).await {
                Ok(bytes) => Some(bytes),
                Err(error) if error.is_not_found() => None,
                Err(error) => return Err(error.into_anyhow("observing App uninstall preview")),
            };
            if let Some(bytes) = &current {
                let modified = installed_strategy_hash(&entry.install_strategy, bytes)?
                    .is_some_and(|hash| hash != entry.content_hash);
                if modified && !force {
                    return Ok(UninstallOutcome::UserModified);
                }
            }
            return Ok(UninstallOutcome::DryRun);
        }
        match &entry.install_strategy {
            AppInstallStrategy::Copy if entry.requires_admin => {
                uninstall_privileged_entry(&io, entry, dry_run, force).await
            }
            AppInstallStrategy::Copy => uninstall_entry_with_host(&io, entry, dry_run, force).await,
            AppInstallStrategy::JsonMerge { managed_keys, .. } => {
                uninstall_json_merge(&io, entry, dry_run, force, managed_keys).await
            }
        }
    }
}

pub(in crate::runtime) fn validate_app_destinations<H>(
    runtime: &CoreRuntime<H>,
    categories: &[AppCategory],
) -> Result<BTreeMap<PathBuf, String>> {
    use crate::install::manifest::claim_key;
    let mut destinations = BTreeMap::<PathBuf, String>::new();
    for category in categories {
        let mut sources = BTreeSet::new();
        for file in &category.files {
            let destination = runtime.app_destination(category, file)?;
            let source = file.logical_source(&category.name);
            if let Some(previous) = destinations.insert(claim_key(&destination), source.clone()) {
                bail!(MetadataDiagnosticError::new(
                    MetadataDiagnosticKind::DuplicateTarget,
                    format!(
                        "app destinations conflict: {previous} and {source} both resolve to {}",
                        destination.display()
                    ),
                ));
            }
            if !sources.insert(&file.source_rel) {
                bail!(MetadataDiagnosticError::new(
                    MetadataDiagnosticKind::DuplicateTarget,
                    format!("app source {source} has multiple effective destinations"),
                ));
            }
        }
    }
    for category in categories {
        for file in &category.secret_files {
            let destination = runtime.secret_destination(category, &file.target)?;
            let key = super::secret_files::path_key(&destination);
            if destinations.keys().any(|p| {
                let p = super::secret_files::path_key(p);
                p.starts_with(&key) || key.starts_with(&p)
            }) {
                bail!("secret destination overlaps another App resource");
            }
            let rollback = super::secret_files::managed::rollback_path(&destination);
            if destinations.contains_key(&claim_key(&rollback)) {
                bail!("secret rollback path overlaps an App resource");
            }
            destinations.insert(
                claim_key(&rollback),
                format!("app/{}/secret-rollback", category.name),
            );
            destinations.insert(
                claim_key(&destination),
                format!("app/{}/secret", category.name),
            );
        }
    }
    Ok(destinations)
}

fn app_entry(assessment: &AssessedAppFile, content_hash: u64, backup: Option<PathBuf>) -> AppEntry {
    AppEntry {
        source: assessment.file.logical_source(&assessment.category.name),
        destination: assessment.destination.clone(),
        backup,
        content_hash,
        install_strategy: assessment.file.install_strategy.clone(),
        uses_env: assessment.uses_env(),
        requires_admin: assessment.file.requires_admin,
    }
}

fn app_file_report(
    assessment: &AssessedAppFile,
    outcome: AppFileOutcome,
    backup: Option<PathBuf>,
) -> AppFileLifecycleReport {
    AppFileReportContext {
        category: assessment.category.name.clone(),
        source: assessment.file.source_rel.clone(),
        destination: assessment.destination.clone(),
        transforms: assessment.file.transforms.clone(),
        backup,
        uninstall_strategy: None,
        restart_hint: assessment.file.restart_hint.clone(),
    }
    .finish(outcome)
}

pub(crate) fn desired_app_hash(file: &AppFile, content: &[u8]) -> Result<u64> {
    match &file.install_strategy {
        AppInstallStrategy::Copy => Ok(hash_content(content)),
        AppInstallStrategy::JsonMerge { managed_keys, .. } => {
            managed_json_hash(content, managed_keys)
        }
    }
}

pub(in crate::runtime) fn installed_strategy_hash(
    strategy: &AppInstallStrategy,
    content: &[u8],
) -> Result<Option<u64>> {
    match strategy {
        AppInstallStrategy::Copy => Ok(Some(hash_content(content))),
        AppInstallStrategy::JsonMerge { managed_keys, .. } => {
            installed_json_hash(content, managed_keys)
        }
    }
}

async fn install_privileged_bytes<H>(
    host: &H,
    content: &[u8],
    destination: &Path,
    is_managed: bool,
    dry_run: bool,
    force: bool,
) -> Result<InstallOutcome>
where
    H: FileSystemHost + PrivilegedFileSystemHost,
{
    if dry_run {
        return Ok(InstallOutcome::DryRun);
    }
    super::privileged_files::install_bytes(
        host,
        content,
        destination,
        is_managed,
        force,
        super::privileged_files::APP,
    )
    .await
}

async fn uninstall_privileged_entry<H>(
    host: &H,
    entry: &AppEntry,
    dry_run: bool,
    force: bool,
) -> Result<UninstallOutcome>
where
    H: FileSystemHost + PrivilegedFileSystemHost,
{
    if dry_run {
        return Ok(UninstallOutcome::DryRun);
    }
    super::privileged_files::uninstall_entry(host, entry, force, super::privileged_files::APP).await
}

async fn install_json_merge(
    host: &impl FileSystemHost,
    source: &[u8],
    destination: &Path,
    current: Option<&[u8]>,
    managed_keys: &[String],
) -> Result<InstallOutcome> {
    if managed_keys.is_empty() && current.is_none() {
        return Ok(InstallOutcome::AlreadyManaged);
    }
    let hash = managed_json_hash(source, managed_keys)?;
    if let Some(existing) = current
        && installed_json_hash(existing, managed_keys)? == Some(hash)
    {
        return Ok(InstallOutcome::AlreadyManaged);
    }
    let merged = merge_managed_json_bytes(current, source, managed_keys)?;
    host.write_atomic(destination, &merged)
        .await
        .map_err(|error| error.into_anyhow("writing merged App JSON"))?;
    Ok(InstallOutcome::Installed { hash })
}

async fn uninstall_json_merge(
    host: &impl FileSystemHost,
    entry: &AppEntry,
    dry_run: bool,
    force: bool,
    managed_keys: &[String],
) -> Result<UninstallOutcome> {
    if dry_run {
        return Ok(UninstallOutcome::DryRun);
    }
    let existing = match host.read(&entry.destination).await {
        Ok(bytes) => bytes,
        Err(error) if error.is_not_found() => return Ok(UninstallOutcome::NotFound),
        Err(error) => return Err(error.into_anyhow("reading App JSON destination")),
    };
    let Some(current_hash) = installed_json_hash(&existing, managed_keys)? else {
        return Ok(UninstallOutcome::NotFound);
    };
    let user_modified = current_hash != entry.content_hash;
    if user_modified && !force {
        return Ok(UninstallOutcome::UserModified);
    }
    let remaining = remove_managed_json_bytes(&existing, managed_keys)?;
    host.write_atomic(&entry.destination, &remaining)
        .await
        .map_err(|error| error.into_anyhow("writing App JSON destination"))?;
    Ok(if user_modified {
        UninstallOutcome::ForceRemoved
    } else {
        UninstallOutcome::Removed
    })
}

impl<H: FileSystemHost + ProcessHost> CoreRuntime<H> {
    pub(super) fn validate_app_category_snapshot(&self, category: &str) -> Result<bool> {
        let metadata = format!("app/{category}/shine.toml");
        let has_metadata = self.presets.file(&metadata).is_some();
        let categories = if has_metadata {
            // Validate declared scripts even if no installable files were discovered.
            self.read_app_category(category, true)?
                .into_iter()
                .collect()
        } else {
            self.app_categories(Some(category))?
        };
        validate_app_destinations(self, &categories)?;
        for category in &categories {
            if let Some(artifact) = &category.artifact {
                self.validate_app_script_reference(
                    &category.name,
                    "artifact.script",
                    Path::new(&artifact.script),
                    artifact.runtime,
                )?;
                if let Some(teardown) = &artifact.teardown {
                    self.validate_app_script_reference(
                        &category.name,
                        "artifact.teardown",
                        Path::new(teardown),
                        artifact.runtime,
                    )?;
                }
            }
            for file in &category.files {
                if let Some(generator) = &file.generator {
                    for generator in std::iter::once(generator).chain(generator.fallback.as_deref())
                    {
                        if generator.runtime == ArtifactRuntime::Bun {
                            self.bun_dependency_arg(&format!(
                                "app/{}/{}",
                                category.name,
                                super::path_text::preset_path(&generator.script)
                            ))?;
                        }
                    }
                }
            }
            for (field, hooks) in [
                ("post_install.script", &category.post_install),
                ("post_upgrade.script", &category.post_upgrade),
            ] {
                for hook in hooks {
                    if let AppHookAction::Script { script, runtime } = &hook.action {
                        self.validate_app_script_reference(
                            &category.name,
                            field,
                            script,
                            *runtime,
                        )?;
                    }
                }
            }
        }
        Ok(has_metadata)
    }

    fn validate_app_script_reference(
        &self,
        category: &str,
        field: &str,
        script: &Path,
        runtime: ArtifactRuntime,
    ) -> Result<()> {
        let logical = super::path_text::preset_path(&Path::new("app").join(category).join(script));
        if self.presets.file(&logical).is_none() {
            bail!(MetadataDiagnosticError::new(
                MetadataDiagnosticKind::MissingReference,
                format!(
                    "app/{category}/shine.toml: {field} references missing script: {}",
                    super::path_text::preset_path(script)
                ),
            ));
        }
        if runtime == ArtifactRuntime::Bun {
            self.bun_dependency_arg(&logical)?;
        }
        Ok(())
    }

    fn ensure_app_code_allowed(&self, category: &str, capability: &str) -> Result<()> {
        let category = self
            .app_categories(Some(category))?
            .into_iter()
            .next()
            .with_context(|| format!("app preset category not found: {category}"))?;
        let trust_capability = if capability.starts_with("hook:") {
            TrustCapabilityV1::AppHook
        } else if capability.starts_with("artifact:") {
            TrustCapabilityV1::AppArtifact
        } else {
            TrustCapabilityV1::AppGenerator
        };
        if !self.app_capability_trusted(&category, trust_capability)? {
            bail!(
                "app '{}' {capability} requires scoped external-code trust; run `shine trust grant app/{}` after reviewing the active code and permissions",
                category.name,
                category.name,
            );
        }
        Ok(())
    }

    pub(crate) fn bun_dependency_arg(&self, logical: &str) -> Result<String> {
        self.bun_dependency_arg_inner(logical).map_err(|error| {
            MetadataDiagnosticError::wrap(MetadataDiagnosticKind::BunDependencyPolicy, error)
        })
    }

    fn bun_dependency_arg_inner(&self, logical: &str) -> Result<String> {
        let script = self
            .presets
            .file(logical)
            .context("Bun script disappeared from preset snapshot")?;
        if script.origin.source_kind == crate::runtime::PresetSourceKind::Embedded {
            return Ok("--no-install".to_string());
        }
        let mut parts = logical.split('/');
        let kind = parts.next().unwrap_or_default();
        let category = parts.next().unwrap_or_default();
        let package_key = format!("{kind}/{category}/package.json");
        let lock_key = format!("{kind}/{category}/bun.lock");
        let package = self
            .presets
            .file(&package_key)
            .filter(|candidate| candidate.origin.source_kind == script.origin.source_kind);
        let lock = self
            .presets
            .file(&lock_key)
            .filter(|candidate| candidate.origin.source_kind == script.origin.source_kind);
        match (package, lock) {
            (None, None) => Ok("--no-install".to_string()),
            (Some(_), None) | (None, Some(_)) => {
                bail!("external Bun preset requires both package.json and bun.lock")
            }
            (Some(package), Some(_)) => {
                let value: serde_json::Value = serde_json::from_slice(&package.bytes)
                    .context("invalid external Bun package.json")?;
                if value.get("trustedDependencies").is_some() {
                    bail!("external Bun preset must not declare trustedDependencies");
                }
                Ok("--install=fallback".to_string())
            }
        }
    }
}

impl<H> CoreRuntime<H> {
    pub(super) fn fixed_app_contract_env(
        &self,
        category: &str,
        app_dir: &Path,
    ) -> BTreeMap<String, String> {
        let mut env = BTreeMap::new();
        let source_dir = app_dir.to_path_buf();
        let cache_dir = self
            .context
            .cache_dir
            .join("shine")
            .join("app")
            .join(category);
        let state_dir = self
            .context
            .shine_dir
            .join("state")
            .join("app")
            .join(category);
        for (key, value) in [
            ("SHINE_APP_ID", category.to_string()),
            ("SHINE_APP_DIR", app_dir.display().to_string()),
            ("SHINE_APP_SOURCE_DIR", source_dir.display().to_string()),
            (
                "SHINE_CONFIG_DIR",
                self.context.shine_dir.display().to_string(),
            ),
            ("SHINE_CACHE_DIR", cache_dir.display().to_string()),
            ("SHINE_STATE_DIR", state_dir.display().to_string()),
        ] {
            env.insert(key.to_string(), value);
        }
        if self.context.overlay_dir.is_some() {
            env.insert(
                "SHINE_APP_OVERLAY_DIR".to_string(),
                app_dir
                    .parent()
                    .expect("staged App directory has a parent")
                    .join("overlay")
                    .display()
                    .to_string(),
            );
        }
        env
    }
}

impl<H: FileSystemHost> CoreRuntime<H> {
    pub(in crate::runtime) async fn reconcile_app_cache(
        &self,
        request: AppCacheRequest,
        plan: Option<&PlanV1>,
    ) -> Result<LifecycleOutcomeV1> {
        let target = request.prefix.trim_end_matches('/');
        anyhow::ensure!(
            !request.remove && !request.purge,
            "unverified App cache removal"
        );
        let mut changed = false;
        for (logical, bytes) in self
            .presets
            .iter_files()
            .filter(|(logical, _)| *logical == target || logical.starts_with(&format!("{target}/")))
        {
            let destination = self.context.presets_dir.join(logical);
            if let Some(plan) = plan {
                let relative = logical
                    .strip_prefix(target)
                    .unwrap_or(logical)
                    .trim_start_matches('/');
                let resource = format!("preset-cache:{relative}");
                let step = plan
                    .steps
                    .iter()
                    .find(|step| {
                        step.target == target && step.resource.as_deref() == Some(resource.as_str())
                    })
                    .context("missing App cache plan step")?;
                match step.action {
                    PlanActionV1::None | PlanActionV1::Preserve => continue,
                    PlanActionV1::Create => {}
                    _ => bail!("App cache write was not approved"),
                }
            }
            if !crate::runtime::file_claims::cache_parents_safe(
                self.host(),
                &self.context.presets_dir,
                &destination,
            )
            .await
            .context("checking app preset cache directory")?
            {
                if plan.is_some() {
                    bail!("app preset cache directory changed after review");
                }
                continue;
            }
            match self.host.metadata(&destination).await {
                Ok(_) if plan.is_none() => continue,
                Ok(_) => bail!("App cache destination appeared after review"),
                Err(e) if e.is_not_found() => {}
                Err(e) => return Err(e.into_anyhow("inspecting App cache")),
            }
            changed = true;
            if !request.dry_run {
                self.publish_cache_file(&destination, bytes)
                    .await
                    .context("writing app preset cache")?;
            }
        }
        let status = match (request.dry_run, changed) {
            (true, true) => LifecycleStatus::Previewed,
            (false, true) => LifecycleStatus::Changed,
            _ => LifecycleStatus::Unchanged,
        };
        let effects = match (request.dry_run, changed) {
            (_, false) => Vec::new(),
            (true, true) => vec![LifecycleEffect::CacheWritePreviewed],
            (false, true) => vec![LifecycleEffect::CacheWritten],
        };
        Ok(LifecycleOutcomeV1::new(
            target.to_string(),
            Some("preset-cache"),
            status,
            effects,
        ))
    }
}

fn display_exit_code(code: Option<i32>) -> String {
    code.map_or_else(|| "signal".to_string(), |code| code.to_string())
}

pub(super) fn generated_file_not_installed_message(category: &str, source: &Path) -> String {
    format!(
        "app '{category}' generated file is not installed: {}; run `shine install app/{category}` to install it before refreshing",
        source.display()
    )
}

impl<H: FileSystemObservationHost> CoreRuntime<H> {
    pub(crate) async fn inspect_app_manifest(&self) -> Result<AppManifest> {
        load_manifest(self.host(), &self.context().shine_dir)
            .await
            .map_err(super::inspection::manifest_diagnostic("app"))
    }
}

async fn load_manifest(
    host: &impl FileSystemObservationHost,
    shine_dir: &std::path::Path,
) -> Result<AppManifest> {
    let path = shine_dir.join("app-manifest.toml");
    let mut manifest = match host.read(&path).await {
        Ok(bytes) => toml::from_slice(&bytes).context("failed to parse app manifest")?,
        Err(error) if error.is_not_found() => AppManifest::default(),
        Err(error) => return Err(error.into_anyhow("failed to read app manifest")),
    };
    manifest.normalize_schema_version()?;
    Ok(manifest)
}

impl<H: FileSystemHost + PrivilegedFileSystemHost> CoreRuntime<H> {
    pub(super) async fn persist_app_operation(
        &self,
        manifest: &AppManifest,
        execution: &super::AppOperationExecutionV1,
    ) -> Result<()> {
        self.save_app_operation_receipt(manifest).await?;
        self.commit_app_managed_file_operation(execution).await
    }

    async fn save_app_operation_receipt(&self, manifest: &AppManifest) -> Result<()> {
        let paths = self.pending_app_file_paths().await?;
        anyhow::ensure!(
            !paths.is_empty(),
            "missing App operation paths before receipt publication"
        );
        self.check_mirror_paths(&paths).await?;
        manifest.save(&self.io(), &self.context.shine_dir).await
    }
}

#[cfg(test)]
mod lifecycle_tests {
    use super::generator::{generator_failure_detail, generator_failure_message};
    use super::*;
    use crate::runtime::{
        FileSystemObservationHost, HostOperation, InMemoryHost, NullObserver, PresetSnapshot,
        PresetSourceKind, RuntimeContext, RuntimePlatform,
    };
    use std::future::Future;
    use std::path::Path;
    use std::pin::Pin;

    #[test]
    fn generator_failure_diagnostics_allow_only_safe_fixed_details() {
        for (code, expected) in [
            ("http-status:403", "remote server returned HTTP 403"),
            ("request-timeout", "remote request timed out"),
            (
                "no-compatible-nodes",
                "response contained no compatible proxy nodes",
            ),
            (
                "invalid-surge-cache",
                "local Surge cache has no valid proxies defined in [Proxy]",
            ),
            (
                "surge-configuration-response",
                "remote server returned a complete Surge configuration; use a URI/Base64 subscription URL",
            ),
        ] {
            let stderr = format!("shine-generator-diagnostic-v1:{code}\n");
            assert_eq!(
                generator_failure_detail(stderr.as_bytes()).as_deref(),
                Some(expected),
                "{code}"
            );
        }
        assert_eq!(
            generator_failure_message(
                "surge",
                Some(1),
                b"shine-generator-diagnostic-v1:http-status:403\n"
            ),
            "app 'surge' generator exited with 1 (remote server returned HTTP 403)"
        );
    }

    #[test]
    fn generator_failure_diagnostics_reject_untrusted_stderr() {
        for stderr in [
            "provider token=secret\n",
            "shine-generator-diagnostic-v1:http-status:403\ntoken=secret\n",
            "shine-generator-diagnostic-v1:http-status:999\n",
            "shine-generator-diagnostic-v1:token=secret\n",
        ] {
            assert_eq!(
                generator_failure_detail(stderr.as_bytes()),
                None,
                "{stderr:?}"
            );
        }
    }

    fn runtime() -> CoreRuntime<InMemoryHost> {
        let home_dir = std::env::temp_dir().join("shine-core-app-lifecycle");
        let shine_dir = home_dir.join(".shine");
        let presets = PresetSnapshot::builder(PresetSourceKind::External)
            .file(
                "app/demo/shine.toml",
                b"dest = \"~/.config/demo\"\n[[files]]\nsource = \"config\"\n".to_vec(),
            )
            .file("app/demo/config", b"one".to_vec())
            .build();
        let mut context = RuntimeContext::isolated(
            home_dir,
            shine_dir.clone(),
            shine_dir.join("presets"),
            shine_dir.join("bin"),
            RuntimePlatform::Linux,
        );
        context.is_external_presets = true;
        CoreRuntime::new(InMemoryHost::new(), context, presets)
    }

    pub(super) struct Interaction;
    impl RuntimeInteraction for Interaction {
        fn confirm(&mut self, _code: &'static str, default: bool) -> Result<bool> {
            Ok(default)
        }
        fn authorize_admin<'a>(
            &'a mut self,
            _count: usize,
        ) -> Pin<Box<dyn Future<Output = Result<bool>> + Send + 'a>> {
            Box::pin(async { Ok(true) })
        }
        fn select_many(
            &mut self,
            _code: &'static str,
            _choices: &[String],
            defaults: &[String],
        ) -> Result<Vec<String>> {
            Ok(defaults.to_vec())
        }
    }

    #[tokio::test]
    async fn bun_script_hook_runs_from_the_parent_lifecycle_and_failure_is_non_fatal() {
        let home_dir = std::env::temp_dir().join("shine-core-script-hook");
        let shine_dir = home_dir.join(".shine");
        let snapshot = PresetSnapshot::builder(PresetSourceKind::Embedded)
            .file(
                "app/demo/shine.toml",
                b"metadata_schema_version = 2\ndest = '~/.config/demo'\npost_upgrade = { script = 'refresh.ts', runtime = 'bun', env = [{ source = 'TOKEN', sensitivity = 'plain' }] }\n[permissions]\nschema_version = 1\nfilesystem = [{ access = ['execute'], base = 'preset', path = 'refresh.ts' }]\ncommands = ['bun']\nenvironment = [{ name = 'TOKEN', sensitivity = 'plain' }]\n[[files]]\nsource = 'config'\n".to_vec(),
            )
            .file("app/demo/config", b"one".to_vec())
            .file("app/demo/refresh.ts", b"export {};".to_vec())
            .build();
        let mut context = RuntimeContext::isolated(
            home_dir,
            shine_dir.clone(),
            shine_dir.join("presets"),
            shine_dir.join("bin"),
            RuntimePlatform::Linux,
        );
        context
            .env
            .insert("TOKEN".to_string(), "opaque".to_string());
        let runtime = CoreRuntime::new(InMemoryHost::new(), context, snapshot);
        let categories = runtime.app_categories(Some("demo")).unwrap();
        runtime.lint_app_code(&categories[0]).await.unwrap();
        runtime
            .host()
            .queue_process_output(Ok(crate::runtime::ProcessOutput {
                exit_code: Some(0),
                ..Default::default()
            }));
        let mut observer = NullObserver;
        let request = AppHookRequest {
            categories,
            changed: BTreeSet::from(["demo".to_string()]),
            phase: AppHookPhase::PostUpgrade,
            show_success: false,
        };
        let success = runtime.run_app_hooks(request.clone(), &mut observer).await;
        assert_eq!(success.outcomes[0].status, LifecycleStatus::Changed);
        assert!(runtime.host().operations().iter().any(|operation| matches!(
            operation,
            HostOperation::Run { program, args }
                if program == "bun" && args.first().is_some_and(|arg| arg == "--no-install")
        )));

        runtime
            .host()
            .queue_process_output(Ok(crate::runtime::ProcessOutput {
                exit_code: Some(1),
                stderr: b"controller unavailable".to_vec(),
                ..Default::default()
            }));
        let failed = runtime.run_app_hooks(request, &mut observer).await;
        assert_eq!(failed.outcomes[0].status, LifecycleStatus::Failed);
        assert_eq!(failed.outcomes[0].diagnostic_codes, ["app_hook_failed"]);
    }

    #[tokio::test]
    async fn privileged_app_transaction_acquires_host_lock_before_mutation() {
        let host = InMemoryHost::new();
        install_privileged_bytes(
            &host,
            b"managed",
            Path::new("/etc/demo"),
            false,
            false,
            false,
        )
        .await
        .unwrap();

        let operations = host.operations();
        let lock = operations
            .iter()
            .position(|operation| matches!(operation, HostOperation::AcquirePrivilegedOperation))
            .unwrap();
        let write = operations
            .iter()
            .position(|operation| matches!(operation, HostOperation::Write(path) if path == Path::new("/etc/demo")))
            .unwrap();
        assert!(lock < write);
    }

    #[tokio::test]
    async fn app_executor_roundtrip_and_target_isolation_use_in_memory_host() {
        let runtime = runtime();
        let home_dir = runtime.context().home_dir.clone();
        let mut observer = NullObserver;
        let mut interaction = Interaction;
        let request = AppLifecycleRequest {
            target: Some("demo".into()),
            dry_run: false,
            force: false,
        };
        let installed = runtime
            .install_apps(request.clone(), &mut observer, &mut interaction)
            .await
            .unwrap();
        assert_eq!(installed.lifecycle.summary().changed, 1);
        let unchanged = runtime
            .install_apps(request, &mut observer, &mut interaction)
            .await
            .unwrap();
        assert_eq!(unchanged.lifecycle.summary().unchanged, 1);

        runtime
            .host()
            .put_file(home_dir.join("other"), b"other".to_vec());
        let plan = runtime
            .plan_apps(crate::runtime::AppPlanRequest {
                operation: LifecycleOperation::Uninstall,
                target: Some("demo".into()),
                force: false,
                purge: false,
                prune_stale: false,
                adopt_json_keys: Default::default(),
                input_versions: Default::default(),
            })
            .await
            .unwrap();
        let removed = runtime
            .uninstall_apps(
                AppUninstallLifecycleRequest {
                    target: Some("demo".into()),
                    dry_run: false,
                    force: false,
                    purge: false,
                },
                &plan,
                &mut observer,
                &mut interaction,
            )
            .await
            .unwrap();
        assert_eq!(removed.lifecycle.summary().changed, 1);
        assert!(
            runtime
                .host()
                .read(&home_dir.join(".config/demo/config"))
                .await
                .is_err()
        );
        assert_eq!(
            runtime.host().read(&home_dir.join("other")).await.unwrap(),
            b"other"
        );
    }
}

#[cfg(test)]
mod manifest_reader_tests {
    use super::*;
    use crate::runtime::{HostOperation, InMemoryHost};

    #[tokio::test]
    async fn app_manifest_reader_compatibility() {
        for &input in crate::install::manifest::APP_MANIFEST_COMPATIBILITY_CASES {
            let host = InMemoryHost::new();
            let root = Path::new("/state");
            let path = root.join("app-manifest.toml");
            if let Some(input) = input {
                host.put_file(&path, input.as_bytes().to_vec());
            }
            let loaded = load_manifest(&host, root).await;
            assert_eq!(host.operations(), vec![HostOperation::Read(path.clone())]);
            match input {
                Some("schema_version = 4\n") => assert_eq!(
                    loaded.unwrap_err().to_string(),
                    "app manifest schema version 4 is newer than this Shine supports (3)"
                ),
                Some("schema_version = -1\n" | "[") => {
                    let error = loaded.unwrap_err();
                    assert_eq!(error.to_string(), "failed to parse app manifest");
                    let parse_error = toml::from_str::<AppManifest>(input.unwrap()).unwrap_err();
                    assert_eq!(error.root_cause().to_string(), parse_error.to_string());
                }
                _ => {
                    let manifest = loaded.unwrap();
                    let parsed: AppManifest = toml::from_str(input.unwrap_or("")).unwrap();
                    assert_eq!(manifest.schema_version, parsed.schema_version.max(2));
                    assert_eq!(manifest.entries, parsed.entries);
                }
            }
            assert!(
                host.operations()
                    .iter()
                    .all(|op| matches!(op, HostOperation::Read(_)))
            );
            assert_eq!(
                host.read(&path).await.ok().as_deref(),
                input.map(str::as_bytes)
            );
        }
    }

    #[tokio::test]
    async fn app_manifest_reader_preserves_io_errors() {
        let host = crate::runtime::RealHost;
        let root = std::env::temp_dir().join(format!(
            "shine-manifest-read-error-{}",
            uuid::Uuid::new_v4()
        ));
        let path = root.join("app-manifest.toml");
        tokio::fs::create_dir_all(&path).await.unwrap();
        let error = load_manifest(&host, &root).await.unwrap_err();
        assert_eq!(error.to_string(), "failed to read app manifest");
        assert!(error.downcast_ref::<std::io::Error>().is_some());
        assert!(path.is_dir());
        tokio::fs::remove_dir_all(&root).await.unwrap();
    }
}
