//! Safe inspection projections and same-observation local presentation details.

use super::{
    CapabilityKindV1, FrontendDiagnosticV1, FrontendService, FrontendServiceError, InventoryRequest,
};
use crate::digest::sha256_hex;
use crate::lifecycle::{
    LifecycleEffect, LifecycleOperation, LifecycleOutcomeV1, LifecycleResultV1, LifecycleStatus,
};
use crate::runtime::secret_files::SecretFileState;
use crate::runtime::{
    AppFileInspection, AppInspectionOptions, AppInstallBlocker, FileSystemHost,
    InspectionChange as UpdateChange, InspectionFileStatus as FileStatus, PrivilegedFileSystemHost,
    ProcessHost, RuntimeObserver, ShellFileInspection, SysInstalledRow, SysUpdateRow,
};
use serde::{Deserialize, Serialize};

pub const INSPECTION_REPORT_SCHEMA_VERSION: u32 = 1;

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum InspectionStateV1 {
    NotInstalled,
    Current,
    UpdateAvailable,
    GeneratorNotEvaluated,
    GeneratorEvaluationFailed,
    GeneratorTrustRequired,
    Partial,
    UserModified,
    Missing,
    Conflict,
    PresetMissing,
    Recorded,
    Unavailable,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum InspectionOperationV1 {
    Install,
    Upgrade,
    Refresh,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct InspectionItemV1 {
    pub target: String,
    pub kind: CapabilityKindV1,
    /// Opaque identity of a logical resource, never a physical path or file content.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resource: Option<String>,
    pub state: InspectionStateV1,
    /// Guidance only: every operation still requires a fresh security Plan.
    pub operations: Vec<InspectionOperationV1>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct InspectionReportV1 {
    pub schema_version: u32,
    pub items: Vec<InspectionItemV1>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub code_analysis: Vec<crate::analysis::Scope>,
    pub diagnostics: Vec<FrontendDiagnosticV1>,
}

impl Default for InspectionReportV1 {
    fn default() -> Self {
        Self {
            schema_version: INSPECTION_REPORT_SCHEMA_VERSION,
            items: Vec::new(),
            code_analysis: Vec::new(),
            diagnostics: Vec::new(),
        }
    }
}

/// Local-only details retain existing CLI diffs and errors from the same inspection.
/// Deliberately not serializable.
pub struct AppInspection {
    pub report: InspectionReportV1,
    pub files: Vec<AppFileInspection>,
    pub lifecycle: LifecycleResultV1,
}

pub struct ShellInspection {
    pub report: InspectionReportV1,
    pub files: Vec<ShellFileInspection>,
}

pub struct SysInspection {
    pub report: InspectionReportV1,
    pub installed: Vec<SysInstalledRow>,
    pub updates: Vec<SysUpdateRow>,
    pub lifecycle: LifecycleResultV1,
}

fn state(status: FileStatus) -> InspectionStateV1 {
    match status {
        FileStatus::NotInstalled => InspectionStateV1::NotInstalled,
        FileStatus::UpToDate => InspectionStateV1::Current,
        FileStatus::UpdateAvail => InspectionStateV1::UpdateAvailable,
        FileStatus::GeneratorNotEvaluated => InspectionStateV1::GeneratorNotEvaluated,
        FileStatus::GeneratorEvaluationFailed => InspectionStateV1::GeneratorEvaluationFailed,
        FileStatus::GeneratorTrustRequired => InspectionStateV1::GeneratorTrustRequired,
        FileStatus::Partial => InspectionStateV1::Partial,
        FileStatus::UserModified => InspectionStateV1::UserModified,
        FileStatus::DestinationConflict => InspectionStateV1::Conflict,
        FileStatus::Missing => InspectionStateV1::Missing,
    }
}

pub use crate::runtime::ManualGeneratorGuidance;

impl ManualGeneratorGuidance {
    fn operation(&self) -> Option<InspectionOperationV1> {
        match self {
            Self::Install => Some(InspectionOperationV1::Install),
            Self::Refresh => Some(InspectionOperationV1::Refresh),
            Self::ReceiptRelocation { .. } => Some(InspectionOperationV1::Upgrade),
            _ => None,
        }
    }

    fn diagnostic(&self) -> &'static str {
        match self {
            Self::Install => "app_manual_install_required",
            Self::InstallBlocked(AppInstallBlocker::Destination) => {
                "app_install_destination_blocked"
            }
            Self::InstallBlocked(AppInstallBlocker::MissingTrigger { .. }) => {
                "app_install_generator_input_required"
            }
            Self::Refresh => "app_manual_refresh_required",
            Self::RefreshBlocked(code) => code,
            Self::ReceiptRelocation { .. } => "app_personal_receipt_relocation",
            Self::DestinationChanged { .. } => "app_manual_destination_changed",
            Self::MissingTrigger => "app_generator_trigger_missing",
        }
    }
}

pub fn app_update_operation(file: &AppFileInspection) -> Option<InspectionOperationV1> {
    if let Some(guide) = &file.manual {
        return guide.operation();
    }
    let restore = file.static_restore_available()
        && (!file.category_install_blocked
            || file.assessment_diagnostic == Some("app_restore_requires_upgrade"));
    (file.status == FileStatus::UpdateAvail || restore).then_some(InspectionOperationV1::Upgrade)
}

fn resource_id(source: &std::path::Path) -> String {
    // Normalize native separators so the same logical source has the same identity on every host.
    format!(
        "resource:{}",
        sha256_hex(source.to_string_lossy().replace('\\', "/").as_bytes())
    )
}

fn sort_report(report: &mut InspectionReportV1) {
    report
        .items
        .sort_by(|a, b| (a.kind, &a.target, &a.resource).cmp(&(b.kind, &b.target, &b.resource)));
}

impl<H: crate::runtime::FileSystemObservationHost> FrontendService<H> {
    /// Default inspection is process-free, including for generator-backed files.
    pub async fn inspect_apps(
        &self,
        categories: Vec<String>,
    ) -> Result<AppInspection, FrontendServiceError> {
        let files = self
            .runtime
            .inspect_apps_read_only(&categories)
            .await
            .map_err(|error| FrontendServiceError::new("frontend_inspection_app_failed", error))?;
        self.project_app_inspection(files, &categories).await
    }

    /// Local presentation details for receipt-owned sources absent from effective metadata.
    /// Logical category/resource names only; no destination paths or file contents.
    pub async fn missing_app_sources(&self) -> Result<Vec<(String, String)>, FrontendServiceError> {
        self.runtime
            .missing_app_sources()
            .await
            .map_err(|error| FrontendServiceError::new("frontend_inspection_app_failed", error))
    }
}

impl<H: FileSystemHost + PrivilegedFileSystemHost + ProcessHost> FrontendService<H> {
    /// Trusted-local explicit evaluation; never expose this option through a read-only AI adapter.
    pub async fn inspect_apps_with_options(
        &self,
        options: AppInspectionOptions,
        observer: &mut impl RuntimeObserver,
    ) -> Result<AppInspection, FrontendServiceError> {
        let categories = options.categories.clone();
        let files = self
            .runtime
            .inspect_apps_with_options(options, observer)
            .await
            .map_err(|error| FrontendServiceError::new("frontend_inspection_app_failed", error))?;
        self.project_app_inspection(files, &categories).await
    }
}

impl<H: crate::runtime::FileSystemObservationHost> FrontendService<H> {
    async fn project_app_inspection(
        &self,
        files: Vec<AppFileInspection>,
        categories: &[String],
    ) -> Result<AppInspection, FrontendServiceError> {
        let mut report = InspectionReportV1::default();
        for file in &files {
            report.code_analysis.extend(file.code_analysis.clone());
            let operations = if file.status == FileStatus::NotInstalled {
                (!file.category_install_blocked)
                    .then_some(InspectionOperationV1::Install)
                    .into_iter()
                    .collect()
            } else {
                app_update_operation(file).into_iter().collect()
            };
            report.items.push(InspectionItemV1 {
                target: format!("app/{}", file.category.name),
                kind: CapabilityKindV1::App,
                resource: Some(resource_id(&file.file.source_rel)),
                state: state(file.status),
                operations,
            });
        }
        self.add_missing_presets(&mut report, CapabilityKindV1::App, None, categories)
            .await?;
        sort_report(&mut report);
        let lifecycle = app_inspection_lifecycle(&files);
        Ok(AppInspection {
            report,
            files,
            lifecycle,
        })
    }
}

impl<H: crate::runtime::FileSystemObservationHost> FrontendService<H> {
    pub async fn inspect_shells(&self) -> Result<ShellInspection, FrontendServiceError> {
        self.inspect_shells_with_content(true).await
    }

    /// Inspect status and installed diffs without rendering commands that have no installation.
    pub async fn inspect_shell_statuses(&self) -> Result<ShellInspection, FrontendServiceError> {
        self.inspect_shells_with_content(false).await
    }

    /// Local status details for one category, including commands present only in receipts.
    pub async fn inspect_shell_category_statuses(
        &self,
        category: &str,
    ) -> Result<Vec<ShellFileInspection>, FrontendServiceError> {
        self.shell_inspection_files(Some(category), false).await
    }

    async fn shell_inspection_files(
        &self,
        category: Option<&str>,
        include_available_content: bool,
    ) -> Result<Vec<ShellFileInspection>, FrontendServiceError> {
        self.runtime
            .inspect_shells_with_content(category, include_available_content)
            .await
            .map_err(|error| FrontendServiceError::new("frontend_inspection_shell_failed", error))
    }

    async fn inspect_shells_with_content(
        &self,
        include_available_content: bool,
    ) -> Result<ShellInspection, FrontendServiceError> {
        let files = self
            .shell_inspection_files(None, include_available_content)
            .await?;
        let mut report = InspectionReportV1::default();
        for file in &files {
            // Inventory supplies the canonical receipt-only item and diagnostic below.
            if file.preset_missing && !file.link_conflict {
                continue;
            }
            let (state, operations) = if file.link_conflict {
                (InspectionStateV1::Conflict, Vec::new())
            } else {
                (
                    state(file.status),
                    match file.status {
                        FileStatus::NotInstalled => vec![InspectionOperationV1::Install],
                        FileStatus::UpdateAvail => vec![InspectionOperationV1::Upgrade],
                        _ => Vec::new(),
                    },
                )
            };
            report.items.push(InspectionItemV1 {
                target: format!("shell/{}/{}", file.category.name, file.file.command_name),
                kind: CapabilityKindV1::Shell,
                resource: None,
                state,
                operations,
            });
        }
        self.add_missing_presets(&mut report, CapabilityKindV1::Shell, None, &[])
            .await?;
        sort_report(&mut report);
        Ok(ShellInspection { report, files })
    }
}

impl<H: crate::runtime::FileSystemObservationHost> FrontendService<H> {
    pub async fn inspect_sys(&self, os_id: &str) -> Result<SysInspection, FrontendServiceError> {
        let (installed, updates, lifecycle) = self
            .runtime
            .inspect_managed_sys(os_id)
            .await
            .map_err(|error| FrontendServiceError::new("frontend_inspection_sys_failed", error))?;
        // Inventory v1 intentionally exposes managed Sys receipts only for CLI list compatibility.
        // Inspection also distinguishes recorded bootstrap items without executing detection.
        let receipts = self
            .runtime
            .inspect_sys_run_manifest()
            .await
            .map_err(|error| FrontendServiceError::new("frontend_inspection_sys_failed", error))?;
        let mut states = std::collections::BTreeMap::new();
        if self
            .runtime
            .presets()
            .get(&format!("sys/{os_id}/shine.toml"))
            .is_some()
        {
            let loaded = self.runtime.load_sys_preset(os_id).await.map_err(|error| {
                FrontendServiceError::new("frontend_inspection_sys_failed", error)
            })?;
            for item in loaded.manifest.items {
                states.insert(item.id, (true, false));
            }
        }
        let mut report = InspectionReportV1::default();
        for entry in receipts.entries.iter().filter(|entry| entry.os_id == os_id) {
            if !super::valid_segment(&entry.item_id) {
                report.diagnostics.push(FrontendDiagnosticV1::warning(
                    "frontend_inspection_receipt_target_invalid",
                    None,
                ));
                continue;
            }
            states
                .entry(entry.item_id.clone())
                .or_insert((false, false))
                .1 = true;
        }
        for (item_id, (available, installed)) in states {
            let target = format!("sys/{item_id}");
            let outcome = lifecycle
                .outcomes
                .iter()
                .find(|outcome| outcome.target == target);
            let state = if receipts
                .entries
                .iter()
                .any(|e| e.os_id == os_id && e.item_id == item_id && e.legacy_file().is_some())
            {
                report.diagnostics.push(FrontendDiagnosticV1::warning(
                    "sys_managed_file_removed",
                    Some(target.clone()),
                ));
                InspectionStateV1::Recorded
            } else if !available {
                report.diagnostics.push(FrontendDiagnosticV1::warning(
                    "frontend_inspection_preset_missing",
                    Some(target.clone()),
                ));
                InspectionStateV1::PresetMissing
            } else if !installed {
                InspectionStateV1::NotInstalled
            } else {
                match outcome.map(|outcome| outcome.status) {
                    Some(LifecycleStatus::Unchanged) => InspectionStateV1::Current,
                    Some(LifecycleStatus::Pending) => InspectionStateV1::UpdateAvailable,
                    Some(_) => InspectionStateV1::Unavailable,
                    None => InspectionStateV1::Recorded,
                }
            };
            let operations = match state {
                InspectionStateV1::NotInstalled => vec![InspectionOperationV1::Install],
                InspectionStateV1::UpdateAvailable => vec![InspectionOperationV1::Upgrade],
                _ => Vec::new(),
            };
            report.items.push(InspectionItemV1 {
                target,
                kind: CapabilityKindV1::Sys,
                resource: None,
                state,
                operations,
            });
        }
        sort_report(&mut report);
        Ok(SysInspection {
            report,
            installed,
            updates,
            lifecycle,
        })
    }
}

impl<H: crate::runtime::FileSystemObservationHost> FrontendService<H> {
    async fn add_missing_presets(
        &self,
        report: &mut InspectionReportV1,
        kind: CapabilityKindV1,
        os: Option<&str>,
        categories: &[String],
    ) -> Result<(), FrontendServiceError> {
        let mut request = InventoryRequest::for_kind(kind);
        if let Some(os) = os {
            request = request.with_sys_os_id(os);
        }
        // App rows already describe every available file in the inspected scope.
        // Query receipts alone so inventory does not reparse other categories.
        if kind == CapabilityKindV1::App {
            request = request.installed_only();
        }
        let inventory = self.inventory(request).await?;
        for item in inventory
            .items
            .into_iter()
            .filter(|item| item.installed && !item.available)
        {
            if !categories.is_empty()
                && !categories
                    .iter()
                    .any(|name| item.target == format!("app/{name}"))
            {
                continue;
            }
            let observed = report
                .items
                .iter()
                .any(|existing| existing.target == item.target);
            if kind == CapabilityKindV1::App && observed {
                continue;
            }
            report.diagnostics.push(FrontendDiagnosticV1::warning(
                "frontend_inspection_preset_missing",
                Some(item.target.clone()),
            ));
            if observed {
                continue;
            }
            report.items.push(InspectionItemV1 {
                target: item.target,
                kind,
                resource: None,
                state: InspectionStateV1::PresetMissing,
                operations: Vec::new(),
            });
        }
        Ok(())
    }
}

/// Existing CLI lifecycle semantics, owned by the service rather than each adapter.
pub fn app_inspection_lifecycle(inspections: &[AppFileInspection]) -> LifecycleResultV1 {
    let mut lifecycle = LifecycleResultV1::new(LifecycleOperation::Update, false);
    for inspection in inspections {
        let category = &inspection.category;
        let manifest_owned = inspection.manifest_entry.is_some()
            || inspection
                .changes
                .iter()
                .any(|change| matches!(change, UpdateChange::NewFile { .. }));
        if manifest_owned
            || inspection.secret.is_some()
            || inspection.status == FileStatus::DestinationConflict
        {
            let target = format!("app/{}", category.name);
            let resource = Some(inspection.file.source_rel.display().to_string());
            let manual = &inspection.manual;
            let outcome = match inspection.status {
                FileStatus::UpToDate => Some(LifecycleOutcomeV1::new(
                    target,
                    resource,
                    LifecycleStatus::Unchanged,
                    [],
                )),
                FileStatus::UpdateAvail => {
                    let effects = match manual {
                        _ if inspection.secret == Some(SecretFileState::Verify) => Vec::new(),
                        Some(guide) if guide.operation().is_none() => Vec::new(),
                        _ if matches!(
                            inspection.assessment_diagnostic,
                            Some(
                                "app_personal_keys_only"
                                    | "app_personal_receipt_relocation"
                                    | "app_matching_receipt_update"
                            )
                        ) =>
                        {
                            vec![LifecycleEffect::ReceiptWritePreviewed]
                        }
                        _ => {
                            let mut effects = Vec::new();
                            if inspection.changes.iter().any(|change| {
                                matches!(change, UpdateChange::DestinationRelocated { .. })
                            }) {
                                effects.push(LifecycleEffect::ResourceRemovePreviewed);
                            }
                            effects.push(LifecycleEffect::ResourceWritePreviewed);
                            effects.push(LifecycleEffect::ReceiptWritePreviewed);
                            effects
                        }
                    };
                    let outcome = LifecycleOutcomeV1::new(
                        target,
                        resource,
                        LifecycleStatus::Pending,
                        effects,
                    );
                    Some(match manual {
                        Some(guide) => outcome.with_diagnostic_code(guide.diagnostic()),
                        None => outcome,
                    })
                }
                FileStatus::GeneratorNotEvaluated => Some(
                    LifecycleOutcomeV1::new(target, resource, LifecycleStatus::Pending, [])
                        .with_diagnostic_code(
                            inspection
                                .assessment_diagnostic
                                .unwrap_or("app_generator_not_evaluated"),
                        ),
                ),
                FileStatus::GeneratorEvaluationFailed => Some(
                    LifecycleOutcomeV1::new(target, resource, LifecycleStatus::Failed, [])
                        .with_diagnostic_code("app_generator_evaluation_failed"),
                ),
                FileStatus::GeneratorTrustRequired => Some(
                    LifecycleOutcomeV1::new(target, resource, LifecycleStatus::Failed, [])
                        .with_diagnostic_code("app_generator_trust_required"),
                ),
                FileStatus::Missing
                    if matches!(
                        inspection.secret,
                        Some(SecretFileState::Missing {
                            auto_decrypt: false
                        })
                    ) =>
                {
                    Some(LifecycleOutcomeV1::new(
                        target,
                        resource,
                        LifecycleStatus::Skipped,
                        [],
                    ))
                }
                FileStatus::Partial if app_update_operation(inspection).is_none() => None,
                FileStatus::Missing | FileStatus::Partial => Some(LifecycleOutcomeV1::new(
                    target,
                    resource,
                    LifecycleStatus::Pending,
                    [
                        LifecycleEffect::ResourceWritePreviewed,
                        LifecycleEffect::ReceiptWritePreviewed,
                    ],
                )),
                FileStatus::UserModified => Some(
                    LifecycleOutcomeV1::new(
                        target,
                        resource,
                        LifecycleStatus::Conflict,
                        [LifecycleEffect::UserResourcePreserved],
                    )
                    .with_diagnostic_code("app_user_modified"),
                ),
                FileStatus::DestinationConflict => Some(
                    LifecycleOutcomeV1::new(target, resource, LifecycleStatus::Conflict, [])
                        .with_diagnostic_code(
                            inspection
                                .assessment_diagnostic
                                .filter(|code| {
                                    matches!(
                                        *code,
                                        "app_copy_destination_not_regular"
                                            | "app_json_destination_not_regular"
                                            | "app_recreation_privilege_changed"
                                            | "app_strategy_privilege_changed"
                                    )
                                })
                                .unwrap_or("app_destination_occupied"),
                        ),
                ),
                FileStatus::NotInstalled => None,
            };
            if let Some(mut outcome) = outcome {
                if let Some(secret) = inspection.secret {
                    outcome = outcome.with_diagnostic_code(secret.diagnostic());
                }
                lifecycle.push(outcome);
            }
        }
    }

    lifecycle
}

/// Preserve the domain aggregate status for partial App category installations.
pub fn app_category_status(statuses: &[FileStatus]) -> FileStatus {
    let has_installed = statuses.iter().any(|status| {
        matches!(
            status,
            FileStatus::UpToDate
                | FileStatus::UpdateAvail
                | FileStatus::GeneratorNotEvaluated
                | FileStatus::GeneratorEvaluationFailed
                | FileStatus::GeneratorTrustRequired
                | FileStatus::UserModified
        )
    });
    let has_not_installed = statuses.contains(&FileStatus::NotInstalled);
    if has_installed && has_not_installed {
        let installed_max = statuses
            .iter()
            .copied()
            .filter(|status| *status != FileStatus::NotInstalled)
            .max()
            .unwrap_or(FileStatus::Partial);
        if installed_max == FileStatus::UpToDate {
            FileStatus::Partial
        } else {
            installed_max
        }
    } else {
        statuses
            .iter()
            .copied()
            .max()
            .unwrap_or(FileStatus::NotInstalled)
    }
}
