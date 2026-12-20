//! App recovery apply.

use super::*;

impl<H> CoreRuntime<H>
where
    H: FileSystemHost + PrivilegedFileSystemHost,
{
    /// Roll back an interrupted creation only after reviewing an exact
    /// recovery Plan. A changed destination, backup, or ownership receipt
    /// blocks before any mutation.
    pub async fn recover_app_operation_approved(
        &self,
        approval: &PlanApprovalV1,
    ) -> Result<AppRecoveryReportV1> {
        let _lifecycle_guard = self.acquire_reviewed_operation(approval).await?;
        self.verify_configuration().await?;
        approval.validate(&self.plan_app_operation_recovery().await?)?;
        if self.secret_journal().await?.is_some() {
            return self.recover_secrets(approval).await;
        }
        let _guard = self.io().acquire_privileged_operation().await?;
        self.verify_configuration().await?;
        let (journal, bytes) = load_app_operation_journal(self.host(), &self.context().shine_dir)
            .await?
            .context("no interrupted App operation is available for recovery")?;
        let snapshot = self
            .plan_app_operation_recovery_from_journal(&journal, &bytes)
            .await?;
        approval.validate(&snapshot.plan)?;
        anyhow::ensure!(
            self.secret_journal().await?.is_none(),
            crate::plan::PlanApprovalError::PlanChanged
        );
        let mut manifest = snapshot
            .into_verified_manifest(
                self.host(),
                &self.context().shine_dir.join(APP_OPERATION_JOURNAL_FILE),
                &bytes,
                &self
                    .context()
                    .shine_dir
                    .join(crate::install::manifest::MANIFEST_FILE),
            )
            .await?;
        let mut rolled_back_actions = Vec::new();
        let mut summary = crate::runtime::RecoverySummary::default();
        for action in journal.action_ir.actions.iter().rev() {
            self.check_mirror_paths(&crate::runtime::file_claims::app_action_paths(&action.kind))
                .await?;
            let action_state = journal.action_state(&action.action_id)?;
            // Only creation has no rollback material to clean after receipt commit.
            if matches!(
                action.kind,
                ActionKindV1::CreateManagedFile { .. }
                    | ActionKindV1::CreateManagedFileWithBackup { .. }
            ) && matching_app_receipt(&manifest, action)
            {
                continue;
            }
            let effect = match &action.kind {
                ActionKindV1::CreateManagedFile { .. } => {
                    self.apply_recovery_create_managed_file(action, &mut manifest, action_state)
                        .await?
                }
                ActionKindV1::CreateManagedFileWithBackup { .. } => {
                    self.apply_recovery_create_managed_file_with_backup(
                        action,
                        &mut manifest,
                        action_state,
                    )
                    .await?
                }
                ActionKindV1::UpdateManagedFile { .. } => {
                    self.apply_recovery_update_managed_file(action, &mut manifest, action_state)
                        .await?
                }
                ActionKindV1::RelocateManagedFile { .. } => {
                    self.apply_recovery_relocate_managed_file(action, &mut manifest, action_state)
                        .await?
                }
                ActionKindV1::RelocateManagedJson { .. } => {
                    self.apply_recovery_relocate_managed_json(action, &mut manifest, action_state)
                        .await?
                }
                ActionKindV1::RemoveManagedFile { .. } => {
                    self.apply_recovery_remove_managed_file(action, &mut manifest, action_state)
                        .await?
                }
                ActionKindV1::RemoveManagedFileWithBackup { .. } => {
                    self.apply_recovery_remove_managed_file_with_backup(
                        action,
                        &mut manifest,
                        action_state,
                    )
                    .await?
                }
                ActionKindV1::ForceRemoveManagedFile { .. } => {
                    self.apply_recovery_force_remove_managed_file(
                        action,
                        &mut manifest,
                        action_state,
                    )
                    .await?
                }
                ActionKindV1::MergeManagedJson { .. } => {
                    self.apply_recovery_merge_managed_json(action, &mut manifest, action_state)
                        .await?
                }
                ActionKindV1::RemoveManagedJson { .. } => {
                    self.apply_recovery_remove_managed_json(action, &mut manifest, action_state)
                        .await?
                }
                ActionKindV1::CreateShellLauncher { .. }
                | ActionKindV1::UpdateShellLauncher { .. }
                | ActionKindV1::MigrateLegacyShellLauncher { .. }
                | ActionKindV1::RemoveShellLauncher { .. }
                | ActionKindV1::RemoveLegacyShellLauncher { .. }
                | ActionKindV1::ReplaceShellSnapshot { .. }
                | ActionKindV1::ReplaceShellCache { .. }
                | ActionKindV1::RemoveShellCache { .. }
                | ActionKindV1::RemoveShellSnapshot { .. }
                | ActionKindV1::ReconcileShellProfile { .. }
                | ActionKindV1::ReconcileSysSplitDns { .. }
                | ActionKindV1::ReconcileSysProfileBlocks { .. }
                | ActionKindV1::ReplaceShellRenderedFile { .. }
                | ActionKindV1::RemoveShellRenderedFile { .. }
                | ActionKindV1::OpaqueExecution { .. } => {
                    bail!("opaque App actions cannot be rolled back automatically");
                }
            };
            match effect {
                AppRecoveryEffect::RolledBack => summary.rolled_back += 1,
                AppRecoveryEffect::RestoredCleanup { rolled_back } => {
                    summary.restored_cleanup = true;
                    summary.rolled_back += usize::from(rolled_back);
                }
                AppRecoveryEffect::AlreadyRestored => {}
                AppRecoveryEffect::Committed => continue,
                AppRecoveryEffect::CommittedCleanup => {
                    summary.committed_cleanup += 1;
                    continue;
                }
            }
            // The V1 list includes all uncommitted actions, even on a retry.
            rolled_back_actions.push(action.action_id.clone());
        }
        remove_app_operation_journal(&self.io(), &self.context().shine_dir).await?;
        Ok(AppRecoveryReportV1 {
            operation_id: journal.action_ir.operation_id,
            rolled_back_actions,
            summary,
            private_files: false,
        })
    }
}

pub(super) async fn restore_json_keys_from_rollback<H>(
    host: &H,
    destination: &Path,
    rollback: &Path,
    managed_keys: &[String],
    assessed_current: &RecoveryFileObservation,
    assessed_rollback: &RecoveryFileObservation,
) -> Result<()>
where
    H: FileSystemHost + PrivilegedFileSystemHost,
{
    anyhow::ensure!(
        observe_recovery_file(host, destination).await? == *assessed_current
            && observe_recovery_file(host, rollback).await? == *assessed_rollback,
        crate::plan::PlanApprovalError::PlanChanged
    );
    let (
        RecoveryFileObservation::Regular(current, mode),
        RecoveryFileObservation::Regular(original, _),
    ) = (assessed_current, assessed_rollback)
    else {
        bail!("managed JSON recovery requires both files");
    };
    let restored = restore_managed_json_bytes(current, original, managed_keys)?;
    write_app_managed_path(
        host,
        destination,
        &restored,
        false,
        "failed to restore managed JSON keys",
    )
    .await?;
    if let Some(mode) = *mode {
        set_app_managed_mode(
            host,
            destination,
            mode,
            false,
            "failed to preserve managed JSON recovery mode",
        )
        .await?;
    }
    remove_app_managed_path(
        host,
        rollback,
        false,
        "failed to remove restored managed JSON rollback material",
    )
    .await
}
