//! App json recovery apply.

use super::*;

impl<H: FileSystemHost + PrivilegedFileSystemHost> CoreRuntime<H> {
    pub(super) async fn apply_recovery_merge_managed_json(
        &self,
        action: &crate::action::DeclarativeActionV1,
        manifest: &mut AppManifest,
        journal: &mut AppOperationJournalV1,
        reviewed: &ReviewedAppFiles,
    ) -> Result<AppRecoveryEffect> {
        let ActionKindV1::MergeManagedJson {
            destination,
            rollback,
            original_mode,
            original_hash,
            desired_managed_hash,
            managed_keys,
            ..
        } = &action.kind
        else {
            unreachable!("recovery dispatcher selects MergeManagedJson");
        };
        let current = reviewed.recheck(self.host(), destination).await?;
        let rollback_current = reviewed.recheck(self.host(), rollback).await?;
        if matching_app_receipt(manifest, action) {
            match json_rollback_is_exact(&rollback_current, *original_hash, *original_mode) {
                None => return Ok(AppRecoveryEffect::Committed),
                Some(true) => {
                    remove_app_managed_path(
                        &self.io(),
                        rollback,
                        false,
                        "failed to remove committed managed JSON rollback material",
                    )
                    .await?;
                }
                Some(false) => bail!(
                    "managed JSON rollback material changed after receipt commit; recovery preserved it"
                ),
            }
            return Ok(AppRecoveryEffect::CommittedCleanup);
        }
        match assess_json_merge_recovery(
            &current,
            &rollback_current,
            *original_hash,
            *original_mode,
            *desired_managed_hash,
            managed_keys,
            journal.action_state(&action.action_id)?,
        )? {
            JsonRecoveryAssessment::NotStarted => return Ok(AppRecoveryEffect::AlreadyRestored),
            JsonRecoveryAssessment::RestoreByMove => {
                self.restore_app_file(
                    reviewed,
                    rollback,
                    destination,
                    false,
                    "failed to restore previous managed JSON file",
                )
                .await?;
            }
            JsonRecoveryAssessment::RestoreKeys => {
                self.finish_json_restore(journal, action, &current, &rollback_current)
                    .await?;
            }
            JsonRecoveryAssessment::AlreadyRestored => {
                if matches!(rollback_current, RecoveryFileObservation::Regular(_, _)) {
                    self.finish_json_restore(journal, action, &current, &rollback_current)
                        .await?;
                    return Ok(AppRecoveryEffect::RestoredCleanup { rolled_back: false });
                }
                return Ok(AppRecoveryEffect::AlreadyRestored);
            }
            JsonRecoveryAssessment::RemoveCreatedFile => {
                remove_app_managed_path(
                    &self.io(),
                    destination,
                    false,
                    "failed to remove interrupted managed JSON file",
                )
                .await?;
            }
            JsonRecoveryAssessment::RemoveCreatedKeys => {
                let RecoveryFileObservation::Regular(bytes, mode) = current else {
                    unreachable!("assessment requires a regular JSON destination")
                };
                let removed = remove_managed_json_bytes(&bytes, managed_keys)?;
                self.publish_recovered_json(destination, &removed, mode)
                    .await?;
            }
            JsonRecoveryAssessment::Blocked => bail!(
                "managed JSON keys or rollback material changed after the interrupted merge; recovery preserved both"
            ),
        }
        Ok(AppRecoveryEffect::RolledBack)
    }
}

impl<H: FileSystemHost + PrivilegedFileSystemHost> CoreRuntime<H> {
    pub(super) async fn apply_recovery_remove_managed_json(
        &self,
        action: &crate::action::DeclarativeActionV1,
        manifest: &mut AppManifest,
        journal: &mut AppOperationJournalV1,
        reviewed: &ReviewedAppFiles,
    ) -> Result<AppRecoveryEffect> {
        let ActionKindV1::RemoveManagedJson {
            destination,
            rollback,
            original_mode,
            original_hash,
            managed_keys,
            ..
        } = &action.kind
        else {
            unreachable!("recovery dispatcher selects RemoveManagedJson");
        };
        let current = reviewed.recheck(self.host(), destination).await?;
        let rollback_current = reviewed.recheck(self.host(), rollback).await?;
        let action_state = journal.action_state(&action.action_id)?;
        if action_state == JournalActionStateV1::ReceiptCommitted {
            match json_rollback_is_exact(&rollback_current, Some(*original_hash), *original_mode) {
                None => return Ok(AppRecoveryEffect::Committed),
                Some(true) => {
                    remove_app_removal_path(
                        &self.io(),
                        rollback,
                        false,
                        "failed to remove committed managed JSON removal rollback material",
                    )
                    .await?;
                }
                Some(false) => bail!(
                    "managed JSON removal rollback material changed after receipt commit; recovery preserved it"
                ),
            }
            return Ok(AppRecoveryEffect::CommittedCleanup);
        }
        let assessment = assess_existing_json_recovery(
            &current,
            &rollback_current,
            *original_hash,
            *original_mode,
            managed_keys,
            None,
            action_state,
        )?;
        if assessment == JsonRecoveryAssessment::Blocked {
            bail!(
                "managed JSON keys or rollback material changed after the interrupted uninstall; recovery preserved both"
            );
        }
        let restore_receipt = self
            .restore_removal_receipt(manifest, action, reviewed, &[destination, rollback])
            .await?;
        match assessment {
            JsonRecoveryAssessment::NotStarted if !restore_receipt => {
                return Ok(AppRecoveryEffect::AlreadyRestored);
            }
            JsonRecoveryAssessment::NotStarted => {}
            JsonRecoveryAssessment::RestoreByMove => {
                self.restore_app_file(
                    reviewed,
                    rollback,
                    destination,
                    false,
                    "failed to restore removed managed JSON file",
                )
                .await?;
            }
            JsonRecoveryAssessment::RestoreKeys => {
                self.finish_json_restore(journal, action, &current, &rollback_current)
                    .await?;
            }
            JsonRecoveryAssessment::AlreadyRestored => {
                if matches!(rollback_current, RecoveryFileObservation::Missing) {
                    return Ok(AppRecoveryEffect::AlreadyRestored);
                }
                self.finish_json_restore(journal, action, &current, &rollback_current)
                    .await?;
                return Ok(AppRecoveryEffect::RestoredCleanup {
                    rolled_back: restore_receipt,
                });
            }
            JsonRecoveryAssessment::Blocked
            | JsonRecoveryAssessment::RemoveCreatedFile
            | JsonRecoveryAssessment::RemoveCreatedKeys => {
                unreachable!("managed JSON removal assessment checked above")
            }
        }
        Ok(AppRecoveryEffect::RolledBack)
    }
}
