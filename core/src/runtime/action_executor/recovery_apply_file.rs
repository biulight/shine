//! App file recovery apply.

use super::*;

impl<H: FileSystemHost + PrivilegedFileSystemHost> CoreRuntime<H> {
    pub(super) async fn apply_recovery_create_managed_file(
        &self,
        action: &crate::action::DeclarativeActionV1,
        _manifest: &mut AppManifest,
        reviewed: &ReviewedAppFiles,
    ) -> Result<AppRecoveryEffect> {
        let ActionKindV1::CreateManagedFile {
            destination,
            desired_hash,
            requires_admin,
        } = &action.kind
        else {
            unreachable!("recovery dispatcher selects CreateManagedFile");
        };
        match reviewed.recheck(self.host(), destination).await? {
            RecoveryFileObservation::Missing => return Ok(AppRecoveryEffect::AlreadyRestored),
            RecoveryFileObservation::Regular(bytes, _) if hash_content(&bytes) == *desired_hash => {
                remove_app_managed_path(
                    &self.io(),
                    destination,
                    *requires_admin,
                    "failed to roll back managed App file",
                )
                .await?;
            }
            RecoveryFileObservation::Regular(_, _) | RecoveryFileObservation::Other(_) => {
                bail!(
                    "managed App file changed after the interrupted operation; recovery preserved it"
                )
            }
        }
        Ok(AppRecoveryEffect::RolledBack)
    }
}

impl<H: FileSystemHost + PrivilegedFileSystemHost> CoreRuntime<H> {
    pub(super) async fn apply_recovery_create_managed_file_with_backup(
        &self,
        action: &crate::action::DeclarativeActionV1,
        _manifest: &mut AppManifest,
        reviewed: &ReviewedAppFiles,
    ) -> Result<AppRecoveryEffect> {
        let ActionKindV1::CreateManagedFileWithBackup {
            destination,
            backup,
            original_hash,
            desired_hash,
            requires_admin,
        } = &action.kind
        else {
            unreachable!("recovery dispatcher selects CreateManagedFileWithBackup");
        };
        let current = reviewed.recheck(self.host(), destination).await?;
        let backup_current = reviewed.recheck(self.host(), backup).await?;
        let assessment =
            assess_backup_recovery(&current, &backup_current, *original_hash, *desired_hash);
        match assessment {
            BackupRecoveryAssessment::NotStarted => return Ok(AppRecoveryEffect::AlreadyRestored),
            BackupRecoveryAssessment::Restore { remove_destination } => {
                if remove_destination {
                    remove_app_managed_path(
                        &self.io(),
                        destination,
                        *requires_admin,
                        "failed to remove interrupted managed App file",
                    )
                    .await?;
                }
                self.restore_app_file(
                    reviewed,
                    backup,
                    destination,
                    *requires_admin,
                    "failed to restore managed App backup",
                )
                .await?;
            }
            BackupRecoveryAssessment::Blocked => bail!(
                "managed App destination or backup changed after the interrupted operation; recovery preserved both"
            ),
        }
        Ok(AppRecoveryEffect::RolledBack)
    }
}

impl<H: FileSystemHost + PrivilegedFileSystemHost> CoreRuntime<H> {
    pub(super) async fn apply_recovery_update_managed_file(
        &self,
        action: &crate::action::DeclarativeActionV1,
        manifest: &mut AppManifest,
        reviewed: &ReviewedAppFiles,
    ) -> Result<AppRecoveryEffect> {
        let ActionKindV1::UpdateManagedFile {
            destination,
            rollback,
            original_mode,
            original_hash,
            desired_hash,
            requires_admin,
            ..
        } = &action.kind
        else {
            unreachable!("recovery dispatcher selects UpdateManagedFile");
        };
        if matching_app_receipt(manifest, action) {
            match reviewed.recheck(self.host(), rollback).await? {
                RecoveryFileObservation::Missing => return Ok(AppRecoveryEffect::Committed),
                RecoveryFileObservation::Regular(bytes, mode)
                    if hash_content(&bytes) == *original_hash
                        && recovery_mode_matches(mode, *original_mode) =>
                {
                    remove_app_managed_path(
                        &self.io(),
                        rollback,
                        *requires_admin,
                        "failed to remove committed App update rollback material",
                    )
                    .await?;
                }
                RecoveryFileObservation::Regular(_, _) | RecoveryFileObservation::Other(_) => {
                    bail!(
                        "App update rollback material changed after receipt commit; recovery preserved it"
                    )
                }
            }
            return Ok(AppRecoveryEffect::CommittedCleanup);
        }
        let current = reviewed.recheck(self.host(), destination).await?;
        let rollback_current = reviewed.recheck(self.host(), rollback).await?;
        match assess_update_recovery(
            &current,
            &rollback_current,
            *original_hash,
            *desired_hash,
            *original_mode,
        ) {
            BackupRecoveryAssessment::NotStarted => return Ok(AppRecoveryEffect::AlreadyRestored),
            BackupRecoveryAssessment::Restore { remove_destination } => {
                if remove_destination {
                    remove_app_managed_path(
                        &self.io(),
                        destination,
                        *requires_admin,
                        "failed to remove interrupted managed App update",
                    )
                    .await?;
                }
                self.restore_app_file(
                    reviewed,
                    rollback,
                    destination,
                    *requires_admin,
                    "failed to restore previous managed App file",
                )
                .await?;
            }
            BackupRecoveryAssessment::Blocked => bail!(
                "managed App destination or rollback material changed after the interrupted update; recovery preserved both"
            ),
        }
        Ok(AppRecoveryEffect::RolledBack)
    }
}
