//! Sys profile rollback preserves unowned content and retains evidence through cleanup.
use super::*;
use crate::action::{ShellFileIdentityV1, SysProfileBlockFileV1};

enum ProfileRecovery {
    Keep,
    Write(Vec<u8>, Option<u32>),
    Remove,
    RestoreMode(u32),
    Blocked,
}

fn exact(file: &ObservedFile, identity: Option<&ShellFileIdentityV1>) -> bool {
    match (file, identity) {
        (ObservedFile::Missing, None) => true,
        (ObservedFile::Regular(bytes, mode), Some(id)) => {
            hash_content(bytes) == id.content_hash && mode_matches(*mode, id.unix_mode)
        }
        _ => false,
    }
}

async fn profile_recovery(
    host: &impl FileSystemObservationHost,
    os_id: &str,
    file: &SysProfileBlockFileV1,
    state: SysJournalStateV1,
) -> Result<ProfileRecovery> {
    use ProfileRecovery::*;
    let destination = observe_file(host, &file.destination).await?;
    let rollback = observe_file(host, &file.rollback).await?;
    let no_backup = matches!(rollback, ObservedFile::Missing);
    let exact_backup = exact(&rollback, file.previous.as_ref());
    let (current, mode) = match &destination {
        ObservedFile::Regular(bytes, mode) => match std::str::from_utf8(bytes) {
            Ok(text) => (Some(text), *mode),
            Err(_) => return Ok(Blocked),
        },
        ObservedFile::Missing => (None, None),
        ObservedFile::Other => return Ok(Blocked),
    };
    if current
        .is_some_and(|text| crate::runtime::sys_profile::validate_sys_markers(text, os_id).is_err())
    {
        return Ok(Blocked);
    }
    let owned =
        current.and_then(|text| crate::runtime::sys_profile::sys_owned_blocks_hash(text, os_id));
    if matches!(
        state,
        SysJournalStateV1::ReceiptCommitted | SysJournalStateV1::ProfileRestored
    ) {
        let (target, target_owned) = if state == SysJournalStateV1::ReceiptCommitted {
            (&file.desired, file.desired_owned_hash)
        } else {
            (&file.previous, file.previous_owned_hash)
        };
        return Ok(
            if (no_backup || exact_backup)
                && (current.is_some() || target.is_none())
                && owned == target_owned
            {
                Keep
            } else {
                Blocked
            },
        );
    }
    if no_backup && exact(&destination, file.previous.as_ref()) {
        return Ok(Keep);
    }
    if !exact_backup {
        return Ok(Blocked);
    }
    let previous = match rollback {
        ObservedFile::Regular(bytes, _) => Some(bytes),
        _ => None,
    };
    let restore_mode = file
        .previous
        .as_ref()
        .and_then(|id| id.unix_mode)
        .map(|original| mode.map_or(original, |current| current & original));
    let Some(current) = current else {
        // The rename finished but the replacement has not been written. The backup
        // contains the user's entire profile, including all bytes outside Shine's blocks.
        return Ok(
            if state == SysJournalStateV1::Applied && file.desired.is_some() {
                Blocked
            } else {
                previous.map_or(Blocked, |bytes| Write(bytes, restore_mode))
            },
        );
    };
    if state == SysJournalStateV1::RestoringProfile && owned == file.previous_owned_hash {
        return Ok(restore_mode
            .filter(|desired| Some(*desired) != mode)
            .map_or(Keep, RestoreMode));
    }
    if owned != file.desired_owned_hash {
        return Ok(Blocked);
    }
    if exact(&destination, file.desired.as_ref())
        && let Some(original) = previous
    {
        return Ok(Write(original, restore_mode));
    }
    let original = previous
        .as_deref()
        .map(std::str::from_utf8)
        .transpose()?
        .unwrap_or_default();
    if crate::runtime::sys_profile::validate_sys_markers(original, os_id).is_err() {
        return Ok(Blocked);
    }
    let restored = crate::runtime::sys_profile::restore_sys_owned_blocks(current, original, os_id);
    Ok(if restored.is_empty() && file.previous.is_none() {
        Remove
    } else {
        Write(restored.into_bytes(), restore_mode.or(mode))
    })
}

pub(super) async fn assess_sys_profile_blocks(
    host: &impl FileSystemObservationHost,
    kind: &ActionKindV1,
    state: SysJournalStateV1,
) -> Result<SysRecoveryAssessment> {
    let ActionKindV1::ReconcileSysProfileBlocks { os_id, files } = kind else {
        bail!("expected Sys profile block action");
    };
    let mut assessment = SysRecoveryAssessment::Unchanged;
    for file in files {
        match profile_recovery(host, os_id, file, state).await? {
            ProfileRecovery::Keep => {}
            ProfileRecovery::Blocked => return Ok(SysRecoveryAssessment::Blocked),
            _ => assessment = SysRecoveryAssessment::Rollback,
        }
    }
    Ok(assessment)
}

pub(super) async fn apply_sys_profile_blocks(
    host: &impl FileSystemHost,
    kind: &ActionKindV1,
    desired_contents: &[Option<Vec<u8>>],
) -> Result<()> {
    let ActionKindV1::ReconcileSysProfileBlocks { files, .. } = kind else {
        bail!("expected Sys profile block action");
    };
    for (file, desired) in files.iter().zip(desired_contents) {
        if file.previous.is_some() {
            host.rename(&file.destination, &file.rollback)
                .await
                .map_err(|error| error.into_anyhow("staging Sys profile block rollback"))?;
        }
        if let Some(desired) = desired {
            let write = if file.previous.is_some() {
                host.replace_profile_like(&file.destination, desired, &file.rollback)
            } else {
                host.write_atomic(&file.destination, desired)
            };
            write
                .await
                .map_err(|error| error.into_anyhow("writing Sys profile blocks"))?;
            if let Some(mode) = file
                .previous
                .as_ref()
                .and_then(|identity| identity.unix_mode)
                .or(Some(0o644))
            {
                host.set_mode(&file.destination, mode)
                    .await
                    .map_err(|error| error.into_anyhow("restoring Sys profile mode"))?;
            }
        }
    }
    Ok(())
}

pub(super) async fn recover_sys_profile_blocks(
    host: &impl FileSystemHost,
    kind: &ActionKindV1,
) -> Result<()> {
    let ActionKindV1::ReconcileSysProfileBlocks { os_id, files } = kind else {
        bail!("expected Sys profile block action");
    };
    for file in files.iter().rev() {
        let mode =
            match profile_recovery(host, os_id, file, SysJournalStateV1::RestoringProfile).await? {
                ProfileRecovery::Keep => continue,
                ProfileRecovery::Blocked => bail!("Sys profile changed during recovery"),
                ProfileRecovery::Remove => {
                    host.remove_file(&file.destination)
                        .await
                        .map_err(|error| error.into_anyhow("removing created Sys profile"))?;
                    continue;
                }
                ProfileRecovery::Write(bytes, mode) => {
                    let template = if file.previous.is_some() {
                        &file.rollback
                    } else {
                        &file.destination
                    };
                    host.replace_profile_like(&file.destination, &bytes, template)
                        .await
                        .map_err(|error| error.into_anyhow("restoring Sys profile"))?;
                    mode
                }
                ProfileRecovery::RestoreMode(mode) => Some(mode),
            };
        if let Some(mode) = mode {
            host.set_mode(&file.destination, mode)
                .await
                .map_err(|error| error.into_anyhow("restoring Sys profile mode"))?;
        }
    }
    Ok(())
}
