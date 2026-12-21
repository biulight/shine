//! Sys resources; resource rules remain domain-owned.
use super::*;

pub(super) async fn preflight_sys_action(
    host: &(impl FileSystemObservationHost + SplitDnsObservationHost),
    kind: &ActionKindV1,
    desired_content: Option<&[u8]>,
) -> Result<()> {
    let assessment = assess_sys_action(host, kind, SysJournalStateV1::Prepared).await?;
    if assessment != SysRecoveryAssessment::Unchanged {
        bail!("Sys resource changed after Plan approval or transaction material is occupied");
    }
    match SysAction::from_kind(kind)? {
        SysAction::CreateManagedFile { desired_hash, .. }
        | SysAction::CreateManagedFileWithBackup { desired_hash, .. }
        | SysAction::UpdateManagedFile { desired_hash, .. }
        | SysAction::RelocateManagedFile { desired_hash, .. } => {
            let content = desired_content.context("managed Sys file action requires content")?;
            if hash_content(content) != *desired_hash {
                bail!("managed Sys file content does not match its action identity");
            }
        }
        SysAction::RemoveManagedFile { .. }
        | SysAction::RemoveManagedFileWithBackup { .. }
        | SysAction::ReconcileSysSplitDns { .. }
        | SysAction::ReconcileSysProfileBlocks { .. }
            if desired_content.is_some() =>
        {
            bail!("non-file Sys action received unexpected managed content")
        }
        SysAction::RemoveManagedFile { .. }
        | SysAction::RemoveManagedFileWithBackup { .. }
        | SysAction::ReconcileSysSplitDns { .. }
        | SysAction::ReconcileSysProfileBlocks { .. } => {}
    }
    Ok(())
}

pub(super) async fn assess_sys_action(
    host: &(impl FileSystemObservationHost + SplitDnsObservationHost),
    kind: &ActionKindV1,
    state: SysJournalStateV1,
) -> Result<SysRecoveryAssessment> {
    let committed = state == SysJournalStateV1::ReceiptCommitted;
    use FileState::Missing;
    let file = |hash: &u64| FileState::Regular(*hash, None);
    match SysAction::from_kind(kind)? {
        SysAction::CreateManagedFile {
            destination,
            desired_hash,
            ..
        } => {
            assess_file_steps(
                host,
                [Some(destination.as_path())],
                &[[Missing], [file(desired_hash)]],
                None,
                committed,
            )
            .await
        }
        SysAction::CreateManagedFileWithBackup {
            destination,
            backup,
            original_hash,
            desired_hash,
            ..
        } => {
            let original = file(original_hash);
            assess_file_steps(
                host,
                [Some(destination.as_path()), Some(backup.as_path())],
                &[
                    [original, Missing],
                    [Missing, original],
                    [file(desired_hash), original],
                ],
                None,
                committed,
            )
            .await
        }
        SysAction::UpdateManagedFile {
            destination,
            rollback,
            original_hash,
            original_mode,
            desired_hash,
            ..
        } => {
            let original = FileState::Regular(*original_hash, *original_mode);
            assess_file_steps(
                host,
                [Some(destination.as_path()), Some(rollback.as_path())],
                &[
                    [original, Missing],
                    [Missing, original],
                    [file(desired_hash), original],
                ],
                Some(1),
                committed,
            )
            .await
        }
        SysAction::RelocateManagedFile {
            previous_destination,
            previous_backup,
            previous_rollback,
            desired_destination,
            previous_present,
            previous_hash,
            previous_mode,
            desired_hash,
            ..
        } => {
            let old = if *previous_present {
                FileState::Regular(*previous_hash, *previous_mode)
            } else {
                Missing
            };
            let backup = previous_backup
                .as_ref()
                .map_or(Missing, |b| FileState::Regular(b.hash, b.mode));
            // Columns: old destination, rollback, backup, new destination.
            assess_file_steps(
                host,
                [
                    Some(previous_destination.as_path()),
                    Some(previous_rollback.as_path()),
                    previous_backup.as_ref().map(|b| b.path.as_path()),
                    Some(desired_destination.as_path()),
                ],
                &[
                    [old, Missing, backup, Missing],
                    [Missing, old, backup, Missing],
                    [backup, old, Missing, Missing],
                    [backup, old, Missing, file(desired_hash)],
                ],
                Some(1),
                committed,
            )
            .await
        }
        SysAction::RemoveManagedFile {
            destination,
            rollback,
            original_hash,
            original_mode,
            ..
        } => {
            let original = FileState::Regular(*original_hash, *original_mode);
            assess_file_steps(
                host,
                [Some(destination.as_path()), Some(rollback.as_path())],
                &[[original, Missing], [Missing, original]],
                Some(1),
                committed,
            )
            .await
        }
        SysAction::RemoveManagedFileWithBackup {
            destination,
            rollback,
            backup,
            managed_hash,
            managed_mode,
            backup_hash,
            backup_mode,
            ..
        } => {
            let managed = FileState::Regular(*managed_hash, *managed_mode);
            let original = FileState::Regular(*backup_hash, *backup_mode);
            assess_file_steps(
                host,
                [
                    Some(destination.as_path()),
                    Some(rollback.as_path()),
                    Some(backup.as_path()),
                ],
                &[
                    [managed, Missing, original],
                    [Missing, managed, original],
                    [original, managed, Missing],
                ],
                Some(1),
                committed,
            )
            .await
        }
        SysAction::ReconcileSysSplitDns { previous, desired } => {
            assess_split_dns(host, previous.as_ref(), desired.as_ref(), committed).await
        }
        SysAction::ReconcileSysProfileBlocks { .. } => {
            assess_sys_profile_blocks(host, kind, state).await
        }
    }
}

pub(super) async fn apply_sys_action(
    host: &(impl FileSystemHost + PrivilegedFileSystemHost + SplitDnsHost),
    kind: &ActionKindV1,
    desired_content: Option<&[u8]>,
) -> Result<()> {
    match SysAction::from_kind(kind)? {
        SysAction::CreateManagedFile {
            destination,
            requires_admin,
            ..
        } => {
            write_path(
                host,
                destination,
                desired_content.unwrap_or_default(),
                *requires_admin,
            )
            .await
        }
        SysAction::CreateManagedFileWithBackup {
            destination,
            backup,
            requires_admin,
            ..
        } => {
            move_path(host, destination, backup, *requires_admin).await?;
            write_path(
                host,
                destination,
                desired_content.unwrap_or_default(),
                *requires_admin,
            )
            .await
        }
        SysAction::UpdateManagedFile {
            destination,
            rollback,
            requires_admin,
            ..
        } => {
            move_path(host, destination, rollback, *requires_admin).await?;
            write_path(
                host,
                destination,
                desired_content.unwrap_or_default(),
                *requires_admin,
            )
            .await
        }
        SysAction::RelocateManagedFile {
            previous_destination,
            previous_backup,
            previous_rollback,
            desired_destination,
            previous_present,
            previous_requires_admin,
            desired_requires_admin,
            ..
        } => {
            if *previous_present {
                move_path(
                    host,
                    previous_destination,
                    previous_rollback,
                    *previous_requires_admin,
                )
                .await?;
            }
            if let Some(backup) = previous_backup {
                move_path(
                    host,
                    &backup.path,
                    previous_destination,
                    *previous_requires_admin,
                )
                .await?;
            }
            write_path(
                host,
                desired_destination,
                desired_content.unwrap_or_default(),
                *desired_requires_admin,
            )
            .await
        }
        SysAction::RemoveManagedFile {
            destination,
            rollback,
            requires_admin,
            ..
        } => move_path(host, destination, rollback, *requires_admin).await,
        SysAction::RemoveManagedFileWithBackup {
            destination,
            backup,
            rollback,
            requires_admin,
            ..
        } => {
            move_path(host, destination, rollback, *requires_admin).await?;
            move_path(host, backup, destination, *requires_admin).await
        }
        SysAction::ReconcileSysSplitDns { previous, desired } => {
            apply_split_dns_transition(host, previous.as_ref(), desired.as_ref()).await
        }
        SysAction::ReconcileSysProfileBlocks { .. } => {
            bail!("Sys profile block actions require the profile executor")
        }
    }
}

/// Reverse only completed steps of the reviewed layout. A move removes its
/// source and writes its destination. Use these same steps for Plan and apply.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct FileChange {
    pub source: PathBuf,
    pub destination: Option<PathBuf>,
    pub admin: bool,
}

pub(super) fn recovery_file_changes(
    kind: &ActionKindV1,
    files: &ReviewedSysFiles,
    assessment: SysRecoveryAssessment,
    committed: bool,
) -> Result<Vec<FileChange>> {
    let action = SysAction::from_kind(kind)?;
    let mut changes = Vec::new();
    if assessment == SysRecoveryAssessment::Blocked
        || (!committed && assessment == SysRecoveryAssessment::Unchanged)
    {
        return Ok(changes);
    }
    let mut add = |from: &Path, to: Option<&Path>, admin: bool| {
        if files.present(from) {
            changes.push(FileChange {
                source: from.to_owned(),
                destination: to.map(Path::to_owned),
                admin,
            });
        }
    };
    match action {
        SysAction::CreateManagedFile {
            destination,
            requires_admin,
            ..
        } => {
            if !committed {
                add(destination, None, *requires_admin);
            }
        }
        SysAction::CreateManagedFileWithBackup {
            destination,
            backup,
            requires_admin,
            ..
        } => {
            if !committed {
                add(destination, None, *requires_admin);
                add(backup, Some(destination), *requires_admin);
            }
        }
        SysAction::UpdateManagedFile {
            destination,
            rollback,
            requires_admin,
            ..
        } => {
            if !committed {
                add(destination, None, *requires_admin);
            }
            add(
                rollback,
                (!committed).then_some(destination.as_path()),
                *requires_admin,
            );
        }
        SysAction::RelocateManagedFile {
            previous_destination,
            previous_backup,
            previous_rollback,
            desired_destination,
            previous_requires_admin,
            desired_requires_admin,
            ..
        } => {
            if !committed {
                add(desired_destination, None, *desired_requires_admin);
                if let Some(backup) = previous_backup {
                    add(
                        previous_destination,
                        Some(&backup.path),
                        *previous_requires_admin,
                    );
                }
            }
            add(
                previous_rollback,
                (!committed).then_some(previous_destination.as_path()),
                *previous_requires_admin,
            );
        }
        SysAction::RemoveManagedFile {
            destination,
            rollback,
            requires_admin,
            ..
        } => {
            add(
                rollback,
                (!committed).then_some(destination.as_path()),
                *requires_admin,
            );
        }
        SysAction::RemoveManagedFileWithBackup {
            destination,
            backup,
            rollback,
            requires_admin,
            ..
        } => {
            if !committed {
                add(destination, Some(backup), *requires_admin);
            }
            add(
                rollback,
                (!committed).then_some(destination.as_path()),
                *requires_admin,
            );
        }
        SysAction::ReconcileSysSplitDns { .. } | SysAction::ReconcileSysProfileBlocks { .. } => {}
    }
    Ok(changes)
}

pub(super) async fn recover_files(
    host: &(impl FileSystemHost + PrivilegedFileSystemHost),
    reviewed: &ReviewedSysFiles,
    changes: &[FileChange],
) -> Result<()> {
    for change in changes {
        reviewed.recheck_path(host, &change.source).await?;
        if let Some(destination) = &change.destination {
            anyhow::ensure!(
                matches!(
                    observe_file(host, destination).await?,
                    ObservedFile::Missing
                ),
                crate::plan::PlanApprovalError::PlanChanged
            );
            move_path(host, &change.source, destination, change.admin).await?;
        } else {
            remove_path(host, &change.source, change.admin).await?;
        }
    }
    Ok(())
}

pub(super) async fn cleanup_sys_action(
    host: &(impl FileSystemHost + PrivilegedFileSystemHost + SplitDnsHost),
    kind: &ActionKindV1,
) -> Result<bool> {
    match SysAction::from_kind(kind)? {
        SysAction::UpdateManagedFile {
            rollback,
            original_hash,
            requires_admin,
            ..
        }
        | SysAction::RemoveManagedFile {
            rollback,
            original_hash,
            requires_admin,
            ..
        } => remove_exact(host, rollback, *original_hash, *requires_admin).await,
        SysAction::RelocateManagedFile {
            previous_rollback,
            previous_present,
            previous_hash,
            previous_requires_admin,
            ..
        } if *previous_present => {
            remove_exact(
                host,
                previous_rollback,
                *previous_hash,
                *previous_requires_admin,
            )
            .await
        }
        SysAction::RemoveManagedFileWithBackup {
            rollback,
            managed_hash,
            requires_admin,
            ..
        } => remove_exact(host, rollback, *managed_hash, *requires_admin).await,
        SysAction::ReconcileSysProfileBlocks { files, .. } => {
            profile::cleanup_profile_backups(host, files, &[], None).await
        }
        SysAction::CreateManagedFile { .. }
        | SysAction::CreateManagedFileWithBackup { .. }
        | SysAction::RelocateManagedFile { .. }
        | SysAction::ReconcileSysSplitDns { .. } => Ok(false),
    }
}
