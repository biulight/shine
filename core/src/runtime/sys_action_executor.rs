//! Receipt-bound operation journal for declarative managed Sys resources.
mod action;
use action::SysAction;
mod resources;
use resources::{
    apply_sys_action, assess_sys_action, cleanup_sys_action, preflight_sys_action, recover_files,
    recovery_file_changes,
};
mod profile;
use profile::{apply_sys_profile_blocks, assess_sys_profile_blocks, recover_sys_profile_blocks};
mod split_dns;
use split_dns::{
    apply_split_dns_transition, assess_split_dns, recover_split_dns_transition, split_dns_request,
};
mod file_ops;
use file_ops::{
    FileState, ObservedFile, assess_file_steps, mode_matches, move_path, observe_file,
    remove_exact, remove_path,
};
mod journal_io;
use journal_io::{
    load_sys_operation_journal, remove_sys_operation_journal, save_sys_operation_journal,
};
mod observations;
pub(super) use observations::ReviewedSysFiles;
use observations::add_action_observations;

use super::inspection::RecoverySnapshot;
use super::review_path::review_path;
use super::sys::{
    SYS_MANIFEST_FILE, load_manifest_snapshot, load_manifest_with_host, save_manifest_with_host,
};
use super::{
    CoreRuntime, FileKind, FileSystemHost, FileSystemObservationHost, PrivilegedFileSystemHost,
    SplitDnsHost, SplitDnsObservationHost, SplitDnsRequest, SysRunEntry, SysRunManifest,
};
use crate::action::{ACTION_IR_SCHEMA_VERSION, ActionIrV1, ActionKindV1, SysSplitDnsStateV1};
use crate::install::hash_content;
use crate::plan::{
    FilesystemAccessV1, PLAN_APPROVAL_SCHEMA_VERSION, PermissionSetV1, PermissionV1, PlanActionV1,
    PlanApprovalV1, PlanInputsV1, PlanOperationV1, PlanStepV1, PlanV1, SnapshotDigestV1,
};
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub const SYS_OPERATION_JOURNAL_FILE: &str = "sys-operation-journal.toml";
const SYS_OPERATION_JOURNAL_SCHEMA_VERSION: u32 = 1;

struct SysReview {
    files: ReviewedSysFiles,
    changes: Vec<resources::FileChange>,
    profile: Vec<Option<FilesystemAccessV1>>,
    assessment: SysRecoveryAssessment,
}

pub struct SysOperationExecutionV1 {
    pub operation_id: String,
    privileged_operation: Option<super::PrivilegedOperationGuard>,
}

impl std::fmt::Debug for SysOperationExecutionV1 {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("SysOperationExecutionV1")
            .field("operation_id", &self.operation_id)
            .field(
                "holds_privileged_operation",
                &self.privileged_operation.is_some(),
            )
            .finish()
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SysRecoveryReportV1 {
    pub operation_id: String,
    pub rolled_back_actions: Vec<String>,
    pub summary: super::RecoverySummary,
    /// The files matched on entry, so a prior service restart cannot be confirmed.
    pub verify_systemd_resolved: bool,
    /// Profile rollback restores startup entries but may leave generated scripts stale.
    pub review_profile_scripts: bool,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct SysReceiptTransitionV1 {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous: Option<Box<SysRunEntry>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub desired: Option<Box<SysRunEntry>>,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
enum SysJournalStateV1 {
    Prepared,
    Applied,
    ReceiptCommitted,
    RestoringProfile,
    ProfileRestored,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
struct SysOperationJournalV1 {
    schema_version: u32,
    action_ir: ActionIrV1,
    approval: PlanApprovalV1,
    receipt: SysReceiptTransitionV1,
    state: SysJournalStateV1,
}

impl SysOperationJournalV1 {
    fn new(
        action_ir: ActionIrV1,
        approval: PlanApprovalV1,
        receipt: SysReceiptTransitionV1,
    ) -> Self {
        Self {
            schema_version: SYS_OPERATION_JOURNAL_SCHEMA_VERSION,
            action_ir,
            approval,
            receipt,
            state: SysJournalStateV1::Prepared,
        }
    }

    fn validate(&self) -> Result<()> {
        if self.schema_version != SYS_OPERATION_JOURNAL_SCHEMA_VERSION {
            bail!(
                "Sys operation journal schema version {} is newer than this Shine supports ({SYS_OPERATION_JOURNAL_SCHEMA_VERSION})",
                self.schema_version
            );
        }
        self.action_ir.validate()?;
        if self.action_ir.schema_version != ACTION_IR_SCHEMA_VERSION
            || self.approval.schema_version != PLAN_APPROVAL_SCHEMA_VERSION
        {
            bail!("unsupported action IR or Plan approval in Sys operation journal");
        }
        let [action] = self.action_ir.actions.as_slice() else {
            bail!("a Sys operation journal must contain exactly one action");
        };
        for entry in self.receipt.previous.iter().chain(&self.receipt.desired) {
            if let Some(receipt) = &entry.receipt {
                receipt.ensure_supported()?;
            }
        }
        let profile = matches!(&action.kind, ActionKindV1::ReconcileSysProfileBlocks { os_id, .. }
            if action.target == "sys/profile" && self.receipt.previous.iter().chain(&self.receipt.desired)
                .all(|entry| !entry.managed && &entry.os_id == os_id));
        if matches!(
            self.state,
            SysJournalStateV1::RestoringProfile | SysJournalStateV1::ProfileRestored
        ) && !profile
        {
            bail!("profile rollback marker requires a Sys profile action");
        }
        if self.receipt.previous.is_none() && self.receipt.desired.is_none() {
            bail!("a Sys operation journal requires a receipt transition");
        }
        if self.receipt.previous == self.receipt.desired && !profile {
            bail!(
                "a Sys operation journal requires distinct receipt states outside profile reconciliation"
            );
        }
        let matches_target =
            if matches!(action.kind, ActionKindV1::ReconcileSysProfileBlocks { .. }) {
                profile
            } else {
                self.receipt
                    .previous
                    .as_deref()
                    .or(self.receipt.desired.as_deref())
                    .is_some_and(|entry| action.target == format!("sys/{}", entry.item_id))
            };
        if !matches_target {
            bail!("Sys action target does not match its receipt transition");
        }
        if SysAction::from_kind(&action.kind).is_err() {
            bail!("Sys operation journal contains a non-Sys declarative action");
        }
        Ok(())
    }
}

pub(super) fn migration_paths(bytes: &[u8]) -> Result<Vec<PathBuf>> {
    let journal = journal_io::parse_sys_journal(bytes)?;
    let mut paths = journal.claim_paths();
    // A historical receipt alone need not describe all the action's resources.
    match &journal.action_ir.actions[0].kind {
        ActionKindV1::ReconcileSysProfileBlocks { .. } => {}
        ActionKindV1::ReconcileSysSplitDns { previous, desired } => {
            for state in previous.iter().chain(desired) {
                if state.os_id != "windows" {
                    paths.push(state.resource.clone());
                }
            }
        }
        kind => {
            let claims = super::file_claims::app_action_paths(kind);
            if claims.is_empty() {
                bail!("unknown Sys recovery dependencies");
            }
            paths.extend(
                claims
                    .into_iter()
                    .map(super::file_claims::AppClaim::into_path),
            );
        }
    }
    Ok(paths)
}

impl SysOperationJournalV1 {
    fn claim_paths(&self) -> Vec<PathBuf> {
        let mut paths = Vec::new();
        for action in &self.action_ir.actions {
            if let ActionKindV1::ReconcileSysProfileBlocks { files, .. } = &action.kind {
                for file in files {
                    paths.extend([file.destination.clone(), file.rollback.clone()]);
                }
            }
        }
        for entry in self.receipt.previous.iter().chain(&self.receipt.desired) {
            if let Some(receipt) = &entry.receipt {
                paths.extend(receipt.file_claim_paths());
            }
        }
        paths
    }
}

impl<H: FileSystemObservationHost> CoreRuntime<H> {
    pub(in crate::runtime) async fn pending_sys_file_paths(&self) -> Result<Vec<PathBuf>> {
        Ok(
            load_sys_operation_journal(self.host(), &self.context().shine_dir)
                .await?
                .map(|(journal, _)| journal.claim_paths())
                .unwrap_or_default(),
        )
    }
    pub(crate) async fn sys_operation_journal_bytes(&self) -> Result<Option<Vec<u8>>> {
        Ok(
            load_sys_operation_journal(self.host(), &self.context().shine_dir)
                .await?
                .map(|(_, bytes)| bytes),
        )
    }
}

impl<H> CoreRuntime<H>
where
    H: FileSystemObservationHost + SplitDnsObservationHost,
{
    pub async fn plan_sys_operation_recovery(&self) -> Result<PlanV1> {
        let (journal, journal_bytes) =
            load_sys_operation_journal(self.host(), &self.context().shine_dir)
                .await?
                .context("no interrupted Sys operation is available for recovery")?;
        Ok(self
            .plan_sys_operation_recovery_from_journal(&journal, &journal_bytes)
            .await?
            .plan)
    }

    pub(crate) async fn inspect_sys_operation_journal(
        &self,
    ) -> Result<Option<super::JournalInspection>> {
        let Some((journal, journal_bytes)) =
            load_sys_operation_journal(self.host(), &self.context().shine_dir).await?
        else {
            return Ok(None);
        };
        let total = journal.action_ir.actions.len() as u64;
        let (prepared_actions, applied_actions, receipt_committed_actions) = match journal.state {
            SysJournalStateV1::Prepared => (total, 0, 0),
            // The action remains in progress until its final journal cleanup.
            SysJournalStateV1::Applied
            | SysJournalStateV1::RestoringProfile
            | SysJournalStateV1::ProfileRestored => (0, total, 0),
            SysJournalStateV1::ReceiptCommitted => (0, 0, total),
        };
        Ok(Some(super::JournalInspection {
            operation_id: journal.action_ir.operation_id.clone(),
            prepared_actions,
            applied_actions,
            receipt_committed_actions,
            recovery_plan: self
                .plan_sys_operation_recovery_from_journal(&journal, &journal_bytes)
                .await?
                .plan,
        }))
    }

    async fn plan_sys_operation_recovery_from_journal(
        &self,
        journal: &SysOperationJournalV1,
        journal_bytes: &[u8],
    ) -> Result<RecoverySnapshot<(SysRunManifest, SysReview)>> {
        let (manifest, manifest_bytes) =
            load_manifest_snapshot(self.host(), &self.context().shine_dir)
                .await
                .map_err(super::inspection::manifest_diagnostic("sys"))?;
        let receipt_state = receipt_boundary(
            self,
            &manifest,
            &journal.receipt,
            &journal.action_ir.actions[0].kind,
        )
        .await?;
        let action = &journal.action_ir.actions[0];
        let committed = journal.state == SysJournalStateV1::ReceiptCommitted;
        let (assessment, profile) =
            if matches!(action.kind, ActionKindV1::ReconcileSysProfileBlocks { .. }) {
                profile::review_profile(self.host(), &action.kind, journal.state).await?
            } else {
                (
                    assess_sys_action(self.host(), &action.kind, journal.state).await?,
                    Vec::new(),
                )
            };
        let receipt_conflict = !receipt_state.allows_recovery(journal.state);
        let foreign_profile =
            if let ActionKindV1::ReconcileSysProfileBlocks { os_id, .. } = &action.kind {
                self.recorded_profile_owner_matches(os_id).await? == Some(false)
            } else {
                false
            };
        let blocked = foreign_profile || receipt_conflict || !assessment.allows_recovery(committed);

        let mut state = SnapshotDigestV1::builder("state:sys-recovery");
        state.add_observation("operation", PlanOperationV1::SysRecovery.as_str())?;
        state.add_observation("journal", journal_bytes)?;
        state.add_observation(
            "sys-manifest",
            manifest_bytes.as_deref().unwrap_or(b"missing"),
        )?;
        let files = add_action_observations(self.host(), &mut state, &action.kind).await?;
        let changes = recovery_file_changes(&action.kind, &files, assessment, committed)?;
        let mut required = PermissionSetV1::default();
        let mut file_permission = |access, path: &Path| {
            required.insert(PermissionV1::Filesystem {
                access,
                path: review_path(self.context(), path),
            });
        };
        let journal_path = self.context().shine_dir.join(SYS_OPERATION_JOURNAL_FILE);
        file_permission(FilesystemAccessV1::Remove, &journal_path);
        let restore_receipt = !committed && receipt_state == ReceiptBoundary::Desired;
        if restore_receipt {
            file_permission(
                FilesystemAccessV1::Write,
                &self.context().shine_dir.join(SYS_MANIFEST_FILE),
            );
        }
        for change in &changes {
            file_permission(FilesystemAccessV1::Remove, &change.source);
            if let Some(to) = &change.destination {
                file_permission(FilesystemAccessV1::Write, to);
            }
        }
        if let ActionKindV1::ReconcileSysProfileBlocks { files: targets, .. } = &action.kind {
            if !committed && journal.state != SysJournalStateV1::ProfileRestored {
                file_permission(FilesystemAccessV1::Write, &journal_path);
            }
            for (file, access) in targets.iter().zip(&profile) {
                if let Some(access) = access {
                    file_permission(*access, &file.destination);
                }
                if files.present(&file.rollback) {
                    file_permission(FilesystemAccessV1::Remove, &file.rollback);
                }
            }
        }
        if changes.iter().any(|step| step.admin)
            || (matches!(action.kind, ActionKindV1::ReconcileSysSplitDns { .. })
                && !committed
                && assessment != SysRecoveryAssessment::Unchanged)
        {
            required.insert(PermissionV1::Administrator);
        }
        let reviewed = SysReview {
            files,
            changes,
            profile,
            assessment,
        };
        let steps = vec![
            PlanStepV1::new(
                &action.target,
                // Journal resource labels may contain legacy physical destinations. Keep those
                // local; the Plan already carries exact scoped filesystem permissions.
                Some(match &action.kind {
                    ActionKindV1::ReconcileSysSplitDns { .. } => "split-dns",
                    ActionKindV1::ReconcileSysProfileBlocks { .. } => "profile-blocks",
                    _ if committed && !reviewed.changes.is_empty() => "managed-file-rollback",
                    _ => "managed-file",
                }),
                if blocked {
                    PlanActionV1::Blocked
                } else if !reviewed.changes.is_empty()
                    && reviewed.changes.iter().all(|c| c.destination.is_none())
                {
                    PlanActionV1::Remove
                } else if !restore_receipt
                    && assessment == SysRecoveryAssessment::Unchanged
                    && reviewed.changes.is_empty()
                {
                    PlanActionV1::None
                } else {
                    PlanActionV1::Update
                },
            )
            .with_diagnostic_code(if foreign_profile {
                "sys_profile_configuration_conflict"
            } else if receipt_conflict {
                "sys_recovery_receipt_conflict"
            } else if blocked {
                "sys_recovery_resource_changed"
            } else {
                "sys_recovery_transaction"
            }),
            PlanStepV1::new(
                "sys",
                Some("operation-journal"),
                if blocked {
                    PlanActionV1::Preserve
                } else {
                    PlanActionV1::Remove
                },
            ),
        ];
        let plan = PlanV1::new(
            PlanOperationV1::SysRecovery,
            PlanInputsV1 {
                preset: SnapshotDigestV1::builder("preset:sys-recovery").finish(),
                state: state.finish(),
            },
            steps,
            required.clone(),
            &required,
            std::iter::empty::<String>(),
        );
        Ok(RecoverySnapshot {
            plan,
            manifest: (manifest, reviewed),
            manifest_bytes,
        })
    }
}

impl<H> CoreRuntime<H>
where
    H: FileSystemHost + PrivilegedFileSystemHost + SplitDnsHost,
{
    pub(crate) async fn execute_sys_action_approved(
        &self,
        plan: &PlanV1,
        approval: &PlanApprovalV1,
        action_ir: ActionIrV1,
        receipt: SysReceiptTransitionV1,
    ) -> Result<SysOperationExecutionV1> {
        approval.validate(plan)?;
        action_ir.validate()?;
        let requirements =
            action_ir.permission_requirements(|path| review_path(self.context(), path));
        if !requirements.uncomputable_codes.is_empty()
            || requirements
                .required
                .iter()
                .any(|permission| !approval.approved_permissions.contains(permission))
        {
            bail!("Sys action permissions were not included in the approved security Plan");
        }
        let [action] = action_ir.actions.as_slice() else {
            bail!("the Sys transaction slice accepts exactly one action");
        };
        if !plan.steps.iter().any(|step| {
            step.target == action.target
                && step.kind != Some(crate::plan::PlanStepKindV1::SysMissingFileReceiptRemoval)
                && matches!(
                    step.action,
                    PlanActionV1::Create | PlanActionV1::Update | PlanActionV1::Remove
                )
        }) {
            bail!("the Sys action was not described by the approved security Plan");
        }
        let action_kind = action.kind.clone();
        let operation_guard = self.action_io().acquire_privileged_operation().await?;
        if load_sys_operation_journal(self.host(), &self.context().shine_dir)
            .await?
            .is_some()
        {
            bail!("an interrupted Sys operation must be recovered before starting another one");
        }
        let manifest = load_manifest_with_host(self.host(), &self.context().shine_dir).await?;
        if receipt_boundary(self, &manifest, &receipt, &action.kind).await?
            != ReceiptBoundary::Previous
        {
            bail!("Sys action requires its exact previous receipt boundary");
        }
        preflight_sys_action(self.host(), &action_kind).await?;
        let mut journal = SysOperationJournalV1::new(action_ir, approval.clone(), receipt.clone());
        save_sys_operation_journal(&self.io(), &self.context().shine_dir, &journal).await?;
        apply_sys_action(&self.io(), &action_kind).await?;
        journal.state = SysJournalStateV1::Applied;
        save_sys_operation_journal(&self.io(), &self.context().shine_dir, &journal).await?;
        Ok(SysOperationExecutionV1 {
            operation_id: journal.action_ir.operation_id,
            privileged_operation: Some(operation_guard),
        })
    }

    pub(crate) async fn execute_sys_profile_blocks_approved(
        &self,
        plan: &PlanV1,
        approval: &PlanApprovalV1,
        action_ir: ActionIrV1,
        receipt: SysReceiptTransitionV1,
        desired_contents: &[Option<Vec<u8>>],
    ) -> Result<SysOperationExecutionV1> {
        approval.validate(plan)?;
        action_ir.validate()?;
        let requirements =
            action_ir.permission_requirements(|path| review_path(self.context(), path));
        if !requirements.uncomputable_codes.is_empty()
            || requirements
                .required
                .iter()
                .any(|permission| !approval.approved_permissions.contains(permission))
        {
            bail!("Sys profile action permissions were not included in the approved Plan");
        }
        let [action] = action_ir.actions.as_slice() else {
            bail!("the Sys profile transaction accepts exactly one action");
        };
        let ActionKindV1::ReconcileSysProfileBlocks { files, .. } = &action.kind else {
            bail!("the Sys profile transaction requires a profile-block action");
        };
        if files.len() != desired_contents.len()
            || !plan.steps.iter().any(|step| {
                step.target == action.target
                    && matches!(step.action, PlanActionV1::Create | PlanActionV1::Update)
            })
        {
            bail!("the Sys profile action was not described by the approved Plan");
        }
        let operation_guard = self.action_io().acquire_privileged_operation().await?;
        if load_sys_operation_journal(self.host(), &self.context().shine_dir)
            .await?
            .is_some()
        {
            bail!("an interrupted Sys operation must be recovered before starting another one");
        }
        let manifest = load_manifest_with_host(self.host(), &self.context().shine_dir).await?;
        if !matches!(
            receipt_boundary(self, &manifest, &receipt, &action.kind).await?,
            ReceiptBoundary::Previous | ReceiptBoundary::Unchanged
        ) || assess_sys_profile_blocks(self.host(), &action.kind, SysJournalStateV1::Prepared)
            .await?
            != SysRecoveryAssessment::Unchanged
        {
            bail!("Sys profile state changed after Plan approval");
        }
        for (file, content) in files.iter().zip(desired_contents) {
            if content.as_deref().map(hash_content)
                != file.desired.as_ref().map(|id| id.content_hash)
            {
                bail!("Sys profile content does not match its action identity");
            }
        }
        let action_kind = action.kind.clone();
        let mut journal = SysOperationJournalV1::new(action_ir, approval.clone(), receipt);
        save_sys_operation_journal(&self.io(), &self.context().shine_dir, &journal).await?;
        apply_sys_profile_blocks(&self.io(), &action_kind, desired_contents).await?;
        journal.state = SysJournalStateV1::Applied;
        save_sys_operation_journal(&self.io(), &self.context().shine_dir, &journal).await?;
        Ok(SysOperationExecutionV1 {
            operation_id: journal.action_ir.operation_id,
            privileged_operation: Some(operation_guard),
        })
    }

    pub(crate) async fn commit_sys_operation(
        &self,
        execution: &SysOperationExecutionV1,
    ) -> Result<()> {
        let _guard = if execution.privileged_operation.is_some() {
            None
        } else {
            Some(self.io().acquire_privileged_operation().await?)
        };
        let (mut journal, _) = load_sys_operation_journal(self.host(), &self.context().shine_dir)
            .await?
            .context("no Sys operation journal is available to commit")?;
        if journal.action_ir.operation_id != execution.operation_id
            || journal.state != SysJournalStateV1::Applied
        {
            bail!("Sys operation journal is not at its applied commit boundary");
        }
        let manifest = load_manifest_with_host(self.host(), &self.context().shine_dir).await?;
        if !matches!(
            receipt_boundary(
                self,
                &manifest,
                &journal.receipt,
                &journal.action_ir.actions[0].kind
            )
            .await?,
            ReceiptBoundary::Desired | ReceiptBoundary::Unchanged
        ) {
            bail!("Sys operation cannot commit before its desired receipt boundary is durable");
        }
        journal.state = SysJournalStateV1::ReceiptCommitted;
        save_sys_operation_journal(&self.io(), &self.context().shine_dir, &journal).await?;
        cleanup_sys_action(&self.io(), &journal.action_ir.actions[0].kind).await?;
        remove_sys_operation_journal(&self.io(), &self.context().shine_dir).await
    }

    pub async fn recover_sys_operation_approved(
        &self,
        approval: &PlanApprovalV1,
    ) -> Result<SysRecoveryReportV1> {
        let _file_guard = self.acquire_reviewed_operation(approval).await?;
        let _lifecycle_guard = self.acquire_sys_lifecycle_operation().await?;
        let (journal, journal_bytes) =
            load_sys_operation_journal(self.host(), &self.context().shine_dir)
                .await?
                .context("no interrupted Sys operation is available for recovery")?;
        let _account_guard = if matches!(
            journal.action_ir.actions[0].kind,
            ActionKindV1::ReconcileSysProfileBlocks { .. }
        ) {
            Some(self.lock_account_sys_profile().await?)
        } else {
            None
        };
        self.verify_configuration().await?;
        let plan = self
            .plan_sys_operation_recovery_from_journal(&journal, &journal_bytes)
            .await?
            .plan;
        approval.validate(&plan)?;
        let _guard = self.io().acquire_privileged_operation().await?;
        self.verify_configuration().await?;
        let (mut journal, journal_bytes) =
            load_sys_operation_journal(self.host(), &self.context().shine_dir)
                .await?
                .context("no interrupted Sys operation is available for recovery")?;
        // Bind the exact journal used below, even when its receipt transition is still valid.
        let snapshot = self
            .plan_sys_operation_recovery_from_journal(&journal, &journal_bytes)
            .await?;
        approval.validate(&snapshot.plan)?;
        let action = &journal.action_ir.actions[0];
        let (manifest, reviewed) = snapshot
            .into_verified_manifest(
                self.host(),
                &self.context().shine_dir.join(SYS_OPERATION_JOURNAL_FILE),
                &journal_bytes,
                &self.context().shine_dir.join(SYS_MANIFEST_FILE),
            )
            .await?;
        let boundary = receipt_boundary(
            self,
            &manifest,
            &journal.receipt,
            &journal.action_ir.actions[0].kind,
        )
        .await?;
        let committed = journal.state == SysJournalStateV1::ReceiptCommitted;
        if !boundary.allows_recovery(journal.state) {
            bail!("Sys receipt state changed after recovery approval");
        }
        let is_profile = matches!(action.kind, ActionKindV1::ReconcileSysProfileBlocks { .. });
        let assessment = if is_profile {
            let (assessment, profile) =
                profile::review_profile(self.host(), &action.kind, journal.state).await?;
            anyhow::ensure!(
                profile == reviewed.profile,
                crate::plan::PlanApprovalError::PlanChanged
            );
            assessment
        } else {
            assess_sys_action(self.host(), &action.kind, journal.state).await?
        };
        anyhow::ensure!(
            assessment == reviewed.assessment && assessment.allows_recovery(committed),
            crate::plan::PlanApprovalError::PlanChanged
        );
        reviewed.files.recheck(self.host()).await?;
        let mut rolled_back_actions = Vec::new();
        let mut summary = super::RecoverySummary::default();
        if committed {
            summary.committed_cleanup = if let ActionKindV1::ReconcileSysProfileBlocks {
                files,
                ..
            } = &action.kind
            {
                usize::from(
                    profile::cleanup_profile_backups(&self.io(), files, &[], Some(&reviewed.files))
                        .await?,
                )
            } else {
                recover_files(&self.io(), &reviewed.files, &reviewed.changes).await?;
                usize::from(!reviewed.changes.is_empty())
            };
        } else {
            if boundary == ReceiptBoundary::Desired {
                let mut previous_manifest = manifest;
                apply_receipt_transition(&mut previous_manifest, &journal.receipt, false)?;
                save_manifest_with_host(&self.io(), &self.context().shine_dir, &previous_manifest)
                    .await?;
                reviewed.files.recheck(self.host()).await?;
                summary.rolled_back = 1;
            }
            if let ActionKindV1::ReconcileSysProfileBlocks { os_id, files } = &action.kind {
                // A retry may accept restored blocks only after a reviewed rollback began.
                // Keep exact backups until restoration of every file is durable.
                let mut restored = Vec::new();
                if journal.state != SysJournalStateV1::ProfileRestored {
                    if journal.state != SysJournalStateV1::RestoringProfile {
                        journal.state = SysJournalStateV1::RestoringProfile;
                        save_sys_operation_journal(&self.io(), &self.context().shine_dir, &journal)
                            .await?;
                    }
                    restored =
                        recover_sys_profile_blocks(&self.io(), os_id, files, &reviewed).await?;
                    if !restored.is_empty() {
                        summary.rolled_back = 1;
                    }
                    // A later profile write may overlap a save to an earlier one.
                    // Require the previous owned blocks, allowing unrelated edits.
                    profile::verify_restored_profiles(self.host(), &action.kind).await?;
                    journal.state = SysJournalStateV1::ProfileRestored;
                    save_sys_operation_journal(&self.io(), &self.context().shine_dir, &journal)
                        .await?;
                }
                // Saving the completion marker is itself an interruption point.
                profile::verify_restored_profiles(self.host(), &action.kind).await?;
                summary.restored_cleanup = profile::cleanup_profile_backups(
                    &self.io(),
                    files,
                    &restored,
                    Some(&reviewed.files),
                )
                .await?;
            } else if assessment != SysRecoveryAssessment::Unchanged {
                if let ActionKindV1::ReconcileSysSplitDns { previous, desired } = &action.kind {
                    recover_split_dns_transition(
                        &self.io(),
                        previous.as_ref(),
                        desired.as_ref(),
                        assessment,
                    )
                    .await?;
                } else {
                    recover_files(&self.io(), &reviewed.files, &reviewed.changes).await?;
                }
                summary.rolled_back = 1;
            }
            rolled_back_actions.push(action.action_id.clone());
        }
        remove_sys_operation_journal(&self.io(), &self.context().shine_dir).await?;
        // A failed restart can leave exactly the same files as a completed
        // rollback. Do not infer service state or repeat a privileged operation.
        let verify_systemd_resolved = !committed
            && assessment == SysRecoveryAssessment::Unchanged
            && matches!(&action.kind, ActionKindV1::ReconcileSysSplitDns { previous, desired }
                if previous.iter().chain(desired).any(|dns| dns.os_id == "ubuntu"));
        Ok(SysRecoveryReportV1 {
            verify_systemd_resolved,
            // A retry may finish a rollback without restoring any more files.
            review_profile_scripts: is_profile && !committed,
            operation_id: journal.action_ir.operation_id,
            rolled_back_actions,
            summary,
        })
    }
}

pub(crate) fn apply_receipt_transition(
    manifest: &mut SysRunManifest,
    transition: &SysReceiptTransitionV1,
    desired: bool,
) -> Result<()> {
    let target = if desired {
        transition.desired.as_deref()
    } else {
        transition.previous.as_deref()
    };
    let identity = transition
        .previous
        .as_deref()
        .or(transition.desired.as_deref())
        .context("Sys receipt transition identity")?;
    manifest
        .entries
        .retain(|entry| !(entry.os_id == identity.os_id && entry.item_id == identity.item_id));
    if let Some(entry) = target {
        manifest.upsert(entry.clone());
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ReceiptBoundary {
    Previous,
    Desired,
    // Exact, nonempty receipt shared by both sides of a profile-only operation.
    // The durable ReceiptCommitted marker decides cleanup versus rollback.
    Unchanged,
    Conflict,
}

impl ReceiptBoundary {
    fn allows_recovery(self, state: SysJournalStateV1) -> bool {
        match state {
            SysJournalStateV1::ReceiptCommitted => matches!(self, Self::Desired | Self::Unchanged),
            SysJournalStateV1::RestoringProfile | SysJournalStateV1::ProfileRestored => {
                matches!(self, Self::Previous | Self::Unchanged)
            }
            _ => self != Self::Conflict,
        }
    }
}

async fn receipt_boundary<H: FileSystemObservationHost>(
    runtime: &CoreRuntime<H>,
    manifest: &SysRunManifest,
    transition: &SysReceiptTransitionV1,
    kind: &ActionKindV1,
) -> Result<ReceiptBoundary> {
    let identity = transition
        .previous
        .as_deref()
        .or(transition.desired.as_deref())
        .context("Sys receipt transition identity")?;
    let current = manifest.unique_entry(&identity.os_id, &identity.item_id)?;
    if let Some(receipt) = current.and_then(|entry| entry.receipt.as_ref()) {
        receipt.ensure_supported()?;
    }
    if let ActionKindV1::ReconcileSysProfileBlocks { files, .. } = kind {
        let paths = files
            .iter()
            .flat_map(|file| [&file.destination, &file.rollback])
            .collect::<Vec<_>>();
        if super::file_claims::ProfileClaims::recorded(runtime, manifest)
            .await?
            .conflict(runtime.host(), &paths)
            .await?
            .is_some()
        {
            return Ok(ReceiptBoundary::Conflict);
        }
    }
    let owned_files = [&transition.previous, &transition.desired]
        .into_iter()
        .filter_map(|side| side.as_deref())
        .filter(|entry| {
            entry
                .receipt
                .as_ref()
                .is_some_and(super::SystemReceipt::claims_files)
        });
    let mut files = owned_files.peekable();
    if files.peek().is_some() {
        let mut claims = super::sys::SysFileClaims::recorded(
            runtime.host(),
            manifest,
            runtime.foreign_claims_for_managed_sys().await?,
        )
        .await?;
        for entry in files {
            claims.add_receipt(runtime.host(), entry).await?;
            if claims.conflict(&entry.os_id, &entry.item_id).is_some() {
                return Ok(ReceiptBoundary::Conflict);
            }
        }
    }
    Ok(
        if current.is_some()
            && current == transition.previous.as_deref()
            && current == transition.desired.as_deref()
        {
            ReceiptBoundary::Unchanged
        } else if current == transition.previous.as_deref() {
            ReceiptBoundary::Previous
        } else if current == transition.desired.as_deref() {
            ReceiptBoundary::Desired
        } else {
            ReceiptBoundary::Conflict
        },
    )
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum SysRecoveryAssessment {
    Unchanged,
    Rollback,
    BothDnsFilesPresent,
    Blocked,
}

impl SysRecoveryAssessment {
    fn allows_recovery(self, committed: bool) -> bool {
        self != Self::Blocked && !(committed && self == Self::BothDnsFilesPresent)
    }
}
