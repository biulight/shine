//! App recovery plan.

use super::*;
use crate::runtime::inspection::RecoverySnapshot;

impl<H: FileSystemObservationHost> CoreRuntime<H> {
    pub(super) async fn plan_app_operation_recovery_from_journal(
        &self,
        journal: &AppOperationJournalV1,
        journal_bytes: &[u8],
    ) -> Result<RecoverySnapshot<(AppManifest, ReviewedAppFiles)>> {
        let (manifest, manifest_bytes) =
            load_app_manifest_receipts(self.host(), &self.context().shine_dir)
                .await
                .map_err(crate::runtime::inspection::manifest_diagnostic("app"))?;
        let mut state = SnapshotDigestV1::builder("state:app-recovery");
        state.add_observation("operation", PlanOperationV1::AppRecovery.as_str())?;
        state.add_observation("journal", journal_bytes)?;
        state.add_observation(
            "app-manifest",
            manifest_bytes.as_deref().unwrap_or(b"missing"),
        )?;
        let required = PermissionSetV1::new([PermissionV1::Filesystem {
            access: FilesystemAccessV1::Remove,
            path: review_path(
                self.context(),
                &self.context().shine_dir.join(APP_OPERATION_JOURNAL_FILE),
            ),
        }]);

        let mut planning = AppRecoveryPlanning {
            state,
            reviewed_files: ReviewedAppFiles::default(),
            required,
            steps: Vec::new(),
            blocked: false,
        };

        let mut claims = crate::runtime::file_claims::AppPathClaims::recorded(&manifest);
        let private = crate::runtime::file_claims::FileClaims::from_paths(
            self.observed_secret_store().await?.into_claim_paths(),
        );
        let foreign = self.foreign_claims_for_app().await?;
        for action in &journal.action_ir.actions {
            let action_state = journal.action_state(&action.action_id)?;
            let restored_json = matches!(action_state, JournalActionStateV1::JsonRestored { .. });
            let receipt_conflict = if is_app_removal_action(&action.kind) {
                removal_receipt_conflict(
                    &manifest,
                    action,
                    action_state == JournalActionStateV1::ReceiptCommitted,
                ) || (restored_json && !matching_previous_app_receipt(&manifest, action))
            } else {
                conflicting_app_receipt(&manifest, action)
                    || (restored_json && matching_app_receipt(&manifest, action))
            };
            let paths = crate::runtime::file_claims::app_action_paths(&action.kind);
            if receipt_conflict
                || private.overlaps(self.host(), &paths).await?
                || claims.conflict(self.host(), &paths).await?.is_some()
                || foreign.conflict(self.host(), &paths).await?.is_some()
            {
                planning.blocked = true;
                planning.steps.push(
                    PlanStepV1::new(
                        &action.target,
                        Some(&action.resource),
                        PlanActionV1::Blocked,
                    )
                    .with_diagnostic_code("app_recovery_receipt_conflict"),
                );
                continue;
            }
            match &action.kind {
                ActionKindV1::CreateManagedFile { .. } => {
                    self.plan_recovery_create_managed_file(
                        action,
                        &manifest,
                        action_state,
                        &mut planning,
                    )
                    .await?;
                }
                ActionKindV1::CreateManagedFileWithBackup { .. } => {
                    self.plan_recovery_create_managed_file_with_backup(
                        action,
                        &manifest,
                        action_state,
                        &mut planning,
                    )
                    .await?;
                }
                ActionKindV1::UpdateManagedFile { .. } => {
                    self.plan_recovery_update_managed_file(
                        action,
                        &manifest,
                        action_state,
                        &mut planning,
                    )
                    .await?;
                }
                ActionKindV1::RelocateManagedFile { .. } => {
                    self.plan_recovery_relocate_managed_file(
                        action,
                        &manifest,
                        action_state,
                        &mut planning,
                    )
                    .await?;
                }
                ActionKindV1::RelocateManagedJson { .. } => {
                    self.plan_recovery_relocate_managed_json(
                        action,
                        &manifest,
                        action_state,
                        &mut planning,
                    )
                    .await?;
                }
                ActionKindV1::RemoveManagedFile { .. } => {
                    self.plan_recovery_remove_managed_file(
                        action,
                        &manifest,
                        action_state,
                        &mut planning,
                    )
                    .await?;
                }
                ActionKindV1::RemoveManagedFileWithBackup { .. } => {
                    self.plan_recovery_remove_managed_file_with_backup(
                        action,
                        &manifest,
                        action_state,
                        &mut planning,
                    )
                    .await?;
                }
                ActionKindV1::ForceRemoveManagedFile { .. } => {
                    self.plan_recovery_force_remove_managed_file(
                        action,
                        &manifest,
                        action_state,
                        &mut planning,
                    )
                    .await?;
                }
                ActionKindV1::MergeManagedJson { .. } => {
                    self.plan_recovery_merge_managed_json(
                        action,
                        &manifest,
                        action_state,
                        &mut planning,
                    )
                    .await?;
                }
                ActionKindV1::RemoveManagedJson { .. } => {
                    self.plan_recovery_remove_managed_json(
                        action,
                        &manifest,
                        action_state,
                        &mut planning,
                    )
                    .await?;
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
                    planning.blocked = true;
                    planning.steps.push(
                        PlanStepV1::new(
                            &action.target,
                            Some(&action.resource),
                            PlanActionV1::Blocked,
                        )
                        .with_diagnostic_code("app_recovery_opaque_action"),
                    );
                }
            }
        }

        let AppRecoveryPlanning {
            state,
            reviewed_files,
            required,
            mut steps,
            blocked,
        } = planning;

        steps.push(
            PlanStepV1::new(
                "app",
                Some("operation-journal"),
                if blocked {
                    PlanActionV1::Preserve
                } else {
                    PlanActionV1::Remove
                },
            )
            .with_diagnostic_code(if blocked {
                "app_recovery_journal_preserved"
            } else {
                "app_recovery_clear_journal"
            }),
        );

        let preset = self.presets().lifecycle_digest_v1()?;
        let plan = PlanV1::new(
            PlanOperationV1::AppRecovery,
            PlanInputsV1 {
                preset,
                state: state.finish(),
            },
            steps,
            required.clone(),
            &required,
            std::iter::empty::<String>(),
        );
        Ok(RecoverySnapshot {
            plan,
            manifest: (manifest, reviewed_files),
            manifest_bytes,
        })
    }
}

/// Both reads precede digest registration; preserve error and observation order.
pub(super) async fn observe_recovery_pair(
    reviewed: &mut ReviewedAppFiles,
    host: &impl FileSystemObservationHost,
    state: &mut SnapshotDigestBuilderV1,
    action_id: &str,
    destination: &Path,
    rollback: &Path,
) -> Result<(RecoveryFileObservation, RecoveryFileObservation)> {
    let current = reviewed.observe(host, destination).await?;
    let rollback_current = reviewed.observe(host, rollback).await?;
    state.add_observation(format!("destination:{action_id}"), current.identity())?;
    state.add_observation(format!("rollback:{action_id}"), rollback_current.identity())?;
    Ok((current, rollback_current))
}
