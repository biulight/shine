//! App recovery apply.

use super::*;

impl<H> CoreRuntime<H>
where
    H: FileSystemHost + PrivilegedFileSystemHost,
{
    // A prior step may have vacated this path. A new save must survive.
    pub(super) async fn restore_app_file(
        &self,
        reviewed: &ReviewedAppFiles,
        from: &Path,
        to: &Path,
        requires_admin: bool,
        context: &'static str,
    ) -> Result<()> {
        reviewed.recheck(self.host(), from).await?;
        anyhow::ensure!(
            matches!(
                observe_recovery_file(self.host(), to).await?,
                RecoveryFileObservation::Missing
            ),
            crate::plan::PlanApprovalError::PlanChanged
        );
        move_app_managed_path(&self.io(), from, to, requires_admin, context).await
    }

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
        let (mut journal, bytes) =
            load_app_operation_journal(self.host(), &self.context().shine_dir)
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
        let (mut manifest, reviewed_files) = snapshot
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
        for action in journal.action_ir.actions.clone().iter().rev() {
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
                    self.apply_recovery_create_managed_file(action, &mut manifest, &reviewed_files)
                        .await?
                }
                ActionKindV1::CreateManagedFileWithBackup { .. } => {
                    self.apply_recovery_create_managed_file_with_backup(
                        action,
                        &mut manifest,
                        &reviewed_files,
                    )
                    .await?
                }
                ActionKindV1::UpdateManagedFile { .. } => {
                    self.apply_recovery_update_managed_file(action, &mut manifest, &reviewed_files)
                        .await?
                }
                ActionKindV1::RelocateManagedFile { .. } => {
                    self.apply_recovery_relocate_managed_file(
                        action,
                        &mut manifest,
                        &reviewed_files,
                    )
                    .await?
                }
                ActionKindV1::RelocateManagedJson { .. } => {
                    self.apply_recovery_relocate_managed_json(
                        action,
                        &mut manifest,
                        &mut journal,
                        &reviewed_files,
                    )
                    .await?
                }
                ActionKindV1::RemoveManagedFile { .. } => {
                    self.apply_recovery_remove_managed_file(
                        action,
                        &mut manifest,
                        action_state,
                        &reviewed_files,
                    )
                    .await?
                }
                ActionKindV1::RemoveManagedFileWithBackup { .. } => {
                    self.apply_recovery_remove_managed_file_with_backup(
                        action,
                        &mut manifest,
                        action_state,
                        &reviewed_files,
                    )
                    .await?
                }
                ActionKindV1::ForceRemoveManagedFile { .. } => {
                    self.apply_recovery_force_remove_managed_file(
                        action,
                        &mut manifest,
                        action_state,
                        &reviewed_files,
                    )
                    .await?
                }
                ActionKindV1::MergeManagedJson { .. } => {
                    self.apply_recovery_merge_managed_json(
                        action,
                        &mut manifest,
                        &mut journal,
                        &reviewed_files,
                    )
                    .await?
                }
                ActionKindV1::RemoveManagedJson { .. } => {
                    self.apply_recovery_remove_managed_json(
                        action,
                        &mut manifest,
                        &mut journal,
                        &reviewed_files,
                    )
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

    pub(super) async fn publish_recovered_json(
        &self,
        destination: &Path,
        restored: &[u8],
        mode: Option<u32>,
    ) -> Result<()> {
        // Atomic replacement already preserves the mode. A later chmod could
        // instead change a file saved by another program after publication.
        write_app_managed_path(
            &self.io(),
            destination,
            restored,
            false,
            "failed to publish recovered managed JSON",
        )
        .await?;
        anyhow::ensure!(
            matches!(
                observe_recovery_file(self.host(), destination).await?,
                RecoveryFileObservation::Regular(bytes, actual_mode)
                    if bytes == restored && actual_mode == mode
            ),
            crate::plan::PlanApprovalError::PlanChanged
        );
        Ok(())
    }

    pub(super) async fn finish_json_restore(
        &self,
        journal: &mut AppOperationJournalV1,
        action: &crate::action::DeclarativeActionV1,
        assessed_current: &RecoveryFileObservation,
        assessed_rollback: &RecoveryFileObservation,
    ) -> Result<()> {
        let (destination, rollback, managed_keys) = match &action.kind {
            ActionKindV1::MergeManagedJson {
                destination,
                rollback,
                managed_keys,
                ..
            }
            | ActionKindV1::RemoveManagedJson {
                destination,
                rollback,
                managed_keys,
                ..
            }
            | ActionKindV1::RelocateManagedJson {
                previous_destination: destination,
                previous_rollback: rollback,
                previous_managed_keys: managed_keys,
                ..
            } => (destination, rollback, managed_keys),
            _ => unreachable!("only JSON actions restore keys"),
        };
        let host = &self.io();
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
        if !managed_json_keys_match(current, original, managed_keys)? {
            let restored = restore_managed_json_bytes(current, original, managed_keys)?;
            self.publish_recovered_json(destination, &restored, *mode)
                .await?;
            anyhow::ensure!(
                observe_recovery_file(host, rollback).await? == *assessed_rollback,
                crate::plan::PlanApprovalError::PlanChanged
            );
        }
        // The original file hash cannot prove a key-only rollback after unrelated edits.
        // Record only the verified subset and preserved mode before dropping its source.
        let progress = journal
            .actions
            .iter_mut()
            .find(|entry| entry.action_id == action.action_id)
            .context("missing JSON recovery action")?;
        if !matches!(progress.state, JournalActionStateV1::JsonRestored { .. }) {
            progress.state = JournalActionStateV1::JsonRestored {
                managed_hash: restored_json_hash(original, managed_keys)?,
                mode: *mode,
            };
            save_app_operation_journal(host, &self.context().shine_dir, journal).await?;
        }
        anyhow::ensure!(
            matches!(observe_recovery_file(host, destination).await?,
                RecoveryFileObservation::Regular(bytes, actual_mode)
                    if actual_mode == *mode && managed_json_keys_match(&bytes, original, managed_keys)?)
                && observe_recovery_file(host, rollback).await? == *assessed_rollback,
            crate::plan::PlanApprovalError::PlanChanged
        );
        remove_app_managed_path(
            host,
            rollback,
            false,
            "failed to remove restored managed JSON rollback material",
        )
        .await
    }
}
