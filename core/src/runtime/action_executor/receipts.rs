//! App receipts.

use super::*;

pub(super) async fn load_app_manifest_for_action(
    host: &impl FileSystemObservationHost,
    shine_dir: &Path,
    action: &crate::action::DeclarativeActionV1,
) -> Result<AppManifest> {
    let (manifest, _) = load_app_manifest_receipts(host, shine_dir).await?;
    let mut claims = crate::runtime::file_claims::AppPathClaims::recorded(&manifest);
    let paths = crate::runtime::file_claims::app_action_paths(&action.kind);
    crate::runtime::file_claims::ReservedPaths::new(host, shine_dir)
        .await?
        .exclude(host, &paths)
        .await?;
    if let Some(code) = claims.conflict(host, &paths).await? {
        bail!("App file ownership conflict ({code})");
    }
    Ok(manifest)
}

pub(super) async fn load_app_manifest_receipts(
    host: &impl FileSystemObservationHost,
    shine_dir: &Path,
) -> Result<(AppManifest, Option<Vec<u8>>)> {
    let bytes = read_optional(host, &shine_dir.join("app-manifest.toml")).await?;
    let mut manifest: AppManifest = bytes
        .as_deref()
        .map(toml::from_slice)
        .transpose()
        .context("failed to parse app manifest")?
        .unwrap_or_default();
    manifest.normalize_schema_version()?;
    Ok((manifest, bytes))
}

pub(super) fn matching_app_receipt(
    manifest: &AppManifest,
    action: &crate::action::DeclarativeActionV1,
) -> bool {
    manifest
        .find_by_source(&action_source_identity(action))
        .filter(|entry| manifest.receipt_conflict(entry).is_none())
        .is_some_and(|entry| match &action.kind {
            ActionKindV1::CreateManagedFile {
                destination,
                desired_hash,
                requires_admin,
            } => {
                entry.destination == *destination
                    && entry.content_hash == *desired_hash
                    && entry.backup.is_none()
                    && entry.install_strategy == AppInstallStrategy::Copy
                    && entry.requires_admin == *requires_admin
            }
            ActionKindV1::CreateManagedFileWithBackup {
                destination,
                backup,
                desired_hash,
                requires_admin,
                ..
            } => {
                entry.destination == *destination
                    && entry.content_hash == *desired_hash
                    && entry.backup.as_ref() == Some(backup)
                    && entry.install_strategy == AppInstallStrategy::Copy
                    && entry.requires_admin == *requires_admin
            }
            ActionKindV1::UpdateManagedFile {
                destination,
                previous_backup,
                desired_hash,
                requires_admin,
                ..
            } => {
                entry.destination == *destination
                    && entry.content_hash == *desired_hash
                    && entry.backup == *previous_backup
                    && entry.install_strategy == AppInstallStrategy::Copy
                    && entry.requires_admin == *requires_admin
            }
            ActionKindV1::RelocateManagedFile {
                desired_destination,
                desired_hash,
                desired_uses_env,
                desired_requires_admin,
                ..
            } => {
                entry.destination == *desired_destination
                    && entry.content_hash == *desired_hash
                    && entry.backup.is_none()
                    && entry.install_strategy == AppInstallStrategy::Copy
                    && entry.uses_env == *desired_uses_env
                    && entry.requires_admin == *desired_requires_admin
            }
            ActionKindV1::RelocateManagedJson {
                personal_keys,
                desired_destination,
                desired_managed_hash,
                desired_managed_keys,
                desired_uses_env,
                ..
            } => {
                entry.destination == *desired_destination
                    && entry.content_hash == *desired_managed_hash
                    && entry.backup.is_none()
                    && entry.install_strategy
                        == AppInstallStrategy::JsonMerge {
                            managed_keys: desired_managed_keys.clone(),
                            personal_keys: personal_keys.clone(),
                        }
                    && entry.uses_env == *desired_uses_env
                    && !entry.requires_admin
            }
            ActionKindV1::MergeManagedJson {
                personal_keys,
                destination,
                desired_managed_hash,
                managed_keys,
                ..
            } => {
                entry.destination == *destination
                    && entry.content_hash == *desired_managed_hash
                    && entry.backup.is_none()
                    && entry.install_strategy
                        == AppInstallStrategy::JsonMerge {
                            managed_keys: managed_keys.clone(),
                            personal_keys: personal_keys.clone(),
                        }
                    && !entry.requires_admin
            }
            ActionKindV1::RemoveManagedFile { .. } => false,
            ActionKindV1::RemoveManagedFileWithBackup { .. } => false,
            ActionKindV1::ForceRemoveManagedFile { .. } => false,
            ActionKindV1::RemoveManagedJson { .. } => false,
            ActionKindV1::CreateShellLauncher { .. } => false,
            ActionKindV1::UpdateShellLauncher { .. }
            | ActionKindV1::MigrateLegacyShellLauncher { .. } => false,
            ActionKindV1::RemoveShellLauncher { .. } => false,
            ActionKindV1::RemoveLegacyShellLauncher { .. } => false,
            ActionKindV1::ReplaceShellSnapshot { .. } => false,
            ActionKindV1::ReplaceShellCache { .. } => false,
            ActionKindV1::RemoveShellCache { .. } => false,
            ActionKindV1::RemoveShellSnapshot { .. } => false,
            ActionKindV1::ReconcileShellProfile { .. } => false,
            ActionKindV1::ReconcileSysSplitDns { .. } => false,
            ActionKindV1::ReconcileSysProfileBlocks { .. } => false,
            ActionKindV1::ReplaceShellRenderedFile { .. } => false,
            ActionKindV1::RemoveShellRenderedFile { .. } => false,
            ActionKindV1::OpaqueExecution { .. } => false,
        })
}

pub(super) fn matching_previous_app_receipt(
    manifest: &AppManifest,
    action: &crate::action::DeclarativeActionV1,
) -> bool {
    let receipt = manifest
        .find_by_source(&action_source_identity(action))
        .filter(|entry| manifest.receipt_conflict(entry).is_none());

    if let ActionKindV1::RelocateManagedFile {
        previous_destination,
        previous_backup,
        previous_hash,
        previous_uses_env,
        previous_requires_admin,
        ..
    } = &action.kind
    {
        return receipt.is_some_and(|entry| {
            entry.destination == *previous_destination
                && entry.content_hash == *previous_hash
                && entry.backup.as_ref() == previous_backup.as_ref().map(|backup| &backup.path)
                && entry.install_strategy == AppInstallStrategy::Copy
                && entry.uses_env == *previous_uses_env
                && entry.requires_admin == *previous_requires_admin
        });
    }
    if let ActionKindV1::RelocateManagedJson {
        previous_personal_keys,
        previous_destination,
        previous_receipt_hash,
        previous_managed_keys,
        previous_uses_env,
        ..
    } = &action.kind
    {
        return receipt.is_some_and(|entry| {
            entry.destination == *previous_destination
                && entry.content_hash == *previous_receipt_hash
                && entry.backup.is_none()
                && entry.install_strategy
                    == AppInstallStrategy::JsonMerge {
                        managed_keys: previous_managed_keys.clone(),
                        personal_keys: previous_personal_keys.clone(),
                    }
                && entry.uses_env == *previous_uses_env
                && !entry.requires_admin
        });
    }
    if let ActionKindV1::MergeManagedJson {
        previous_strategy,
        personal_keys,
        destination,
        previous_receipt_hash: Some(previous_receipt_hash),
        managed_keys,
        ..
    } = &action.kind
    {
        return receipt.is_some_and(|entry| {
            entry.destination == *destination
                && entry.content_hash == *previous_receipt_hash
                && entry.backup.is_none()
                && entry.install_strategy
                    == previous_strategy
                        .clone()
                        .unwrap_or_else(|| AppInstallStrategy::JsonMerge {
                            managed_keys: managed_keys.clone(),
                            personal_keys: personal_keys.clone(),
                        })
                && !entry.requires_admin
        });
    }
    if let ActionKindV1::RemoveManagedJson {
        personal_keys,
        destination,
        receipt_managed_hash,
        managed_keys,
        uses_env,
        ..
    } = &action.kind
    {
        return receipt.is_some_and(|entry| {
            entry.destination == *destination
                && entry.content_hash == *receipt_managed_hash
                && entry.backup.is_none()
                && entry.install_strategy
                    == AppInstallStrategy::JsonMerge {
                        managed_keys: managed_keys.clone(),
                        personal_keys: personal_keys.clone(),
                    }
                && entry.uses_env == *uses_env
                && !entry.requires_admin
        });
    }
    let (destination, previous_backup, original_hash, uses_env, requires_admin) = match &action.kind
    {
        ActionKindV1::UpdateManagedFile {
            destination,
            previous_backup,
            original_hash,
            requires_admin,
            ..
        } => (
            destination,
            previous_backup.as_ref(),
            original_hash,
            None,
            *requires_admin,
        ),
        ActionKindV1::RemoveManagedFile {
            destination,
            original_hash,
            uses_env,
            requires_admin,
            ..
        } => (
            destination,
            None,
            original_hash,
            Some(*uses_env),
            *requires_admin,
        ),
        ActionKindV1::RemoveManagedFileWithBackup {
            destination,
            backup,
            managed_hash,
            uses_env,
            requires_admin,
            ..
        } => (
            destination,
            Some(backup),
            managed_hash,
            Some(*uses_env),
            *requires_admin,
        ),
        ActionKindV1::ForceRemoveManagedFile {
            destination,
            persistent_backup,
            receipt_hash,
            uses_env,
            requires_admin,
            ..
        } => (
            destination,
            persistent_backup.as_ref().map(|backup| &backup.path),
            receipt_hash,
            Some(*uses_env),
            *requires_admin,
        ),
        ActionKindV1::MergeManagedJson { .. }
        | ActionKindV1::RelocateManagedJson { .. }
        | ActionKindV1::RemoveManagedJson { .. } => {
            return false;
        }
        _ => return false,
    };
    receipt.is_some_and(|entry| {
        entry.destination == *destination
            && entry.content_hash == *original_hash
            && entry.backup.as_ref() == previous_backup
            && entry.install_strategy == AppInstallStrategy::Copy
            && entry.requires_admin == requires_admin
            && uses_env.is_none_or(|uses_env| entry.uses_env == uses_env)
    })
}

pub(super) fn previous_removed_app_receipt(
    action: &crate::action::DeclarativeActionV1,
) -> Result<crate::install::AppEntry> {
    let (destination, backup, original_hash, uses_env, requires_admin) = match &action.kind {
        ActionKindV1::RemoveManagedFile {
            destination,
            original_hash,
            uses_env,
            requires_admin,
            ..
        } => (destination, None, original_hash, uses_env, requires_admin),
        ActionKindV1::RemoveManagedFileWithBackup {
            destination,
            backup,
            managed_hash,
            uses_env,
            requires_admin,
            ..
        } => (
            destination,
            Some(backup.clone()),
            managed_hash,
            uses_env,
            requires_admin,
        ),
        ActionKindV1::ForceRemoveManagedFile {
            destination,
            persistent_backup,
            receipt_hash,
            uses_env,
            requires_admin,
            ..
        } => (
            destination,
            persistent_backup.as_ref().map(|backup| backup.path.clone()),
            receipt_hash,
            uses_env,
            requires_admin,
        ),
        ActionKindV1::RemoveManagedJson {
            personal_keys,
            destination,
            receipt_managed_hash,
            managed_keys,
            uses_env,
            ..
        } => {
            return Ok(crate::install::AppEntry {
                source: action_source_identity(action),
                destination: destination.clone(),
                backup: None,
                content_hash: *receipt_managed_hash,
                install_strategy: AppInstallStrategy::JsonMerge {
                    managed_keys: managed_keys.clone(),
                    personal_keys: personal_keys.clone(),
                },
                uses_env: *uses_env,
                requires_admin: false,
            });
        }
        _ => bail!("only a managed-file removal has a restorable previous receipt"),
    };
    Ok(crate::install::AppEntry {
        source: action_source_identity(action),
        destination: destination.clone(),
        backup,
        content_hash: *original_hash,
        install_strategy: AppInstallStrategy::Copy,
        uses_env: *uses_env,
        requires_admin: *requires_admin,
    })
}

pub(super) fn removed_app_receipt_committed(
    manifest: &AppManifest,
    action: &crate::action::DeclarativeActionV1,
) -> bool {
    let (destination, backup, rollback) = match &action.kind {
        ActionKindV1::RemoveManagedFile {
            destination,
            rollback,
            ..
        } => (destination, None, rollback),
        ActionKindV1::RemoveManagedFileWithBackup {
            destination,
            backup,
            rollback,
            ..
        } => (destination, Some(backup), rollback),
        ActionKindV1::ForceRemoveManagedFile {
            destination,
            persistent_backup,
            rollback,
            ..
        } => (
            destination,
            persistent_backup.as_ref().map(|backup| &backup.path),
            rollback,
        ),
        ActionKindV1::RemoveManagedJson {
            destination,
            rollback,
            ..
        } => (destination, None, rollback),
        _ => return false,
    };
    let source = action_source_identity(action);
    manifest.find_by_source(&source).is_none()
        && !manifest.claims_path(destination)
        && !manifest.claims_path(rollback)
        && backup.is_none_or(|backup| !manifest.claims_path(backup))
}

pub(super) fn removal_receipt_conflict(
    manifest: &AppManifest,
    action: &crate::action::DeclarativeActionV1,
    receipt_committed: bool,
) -> bool {
    let rollback = match &action.kind {
        ActionKindV1::RemoveManagedFile { rollback, .. }
        | ActionKindV1::RemoveManagedFileWithBackup { rollback, .. }
        | ActionKindV1::ForceRemoveManagedFile { rollback, .. }
        | ActionKindV1::RemoveManagedJson { rollback, .. } => rollback,
        _ => return true,
    };
    if receipt_committed {
        return !removed_app_receipt_committed(manifest, action);
    }
    !(matching_previous_app_receipt(manifest, action)
        || removed_app_receipt_committed(manifest, action))
        || manifest.claims_path(rollback)
}

pub(super) fn conflicting_app_receipt(
    manifest: &AppManifest,
    action: &crate::action::DeclarativeActionV1,
) -> bool {
    // A matching destination receipt permits cleanup only while all other
    // paths touched by this action remain available to the operation.
    let relocation_paths = match &action.kind {
        ActionKindV1::RelocateManagedFile {
            previous_destination,
            previous_backup,
            previous_rollback,
            desired_destination,
            ..
        } => Some((
            previous_destination,
            previous_backup.as_ref().map(|b| &b.path),
            previous_rollback,
            desired_destination,
        )),
        ActionKindV1::RelocateManagedJson {
            previous_destination,
            previous_rollback,
            desired_destination,
            ..
        } => Some((
            previous_destination,
            None,
            previous_rollback,
            desired_destination,
        )),
        _ => None,
    };
    if let Some((previous, backup, rollback, desired)) = relocation_paths {
        if !matching_app_receipt(manifest, action)
            && !matching_previous_app_receipt(manifest, action)
        {
            return true;
        }
        let source = action_source_identity(action);
        let paths = [Some(previous), backup, Some(rollback), Some(desired)]
            .into_iter()
            .flatten()
            .map(|path| crate::install::manifest::claim_key(path))
            .collect::<std::collections::BTreeSet<_>>();
        return manifest
            .entries
            .iter()
            .filter(|entry| !entry.matches_source(&source))
            .flat_map(crate::install::AppEntry::claimed_paths)
            .any(|path| paths.contains(&crate::install::manifest::claim_key(path)));
    }
    if let ActionKindV1::UpdateManagedFile { rollback, .. }
    | ActionKindV1::MergeManagedJson { rollback, .. } = &action.kind
        && manifest.claims_path(rollback)
    {
        return true;
    }
    if matching_app_receipt(manifest, action) {
        return false;
    }
    if matches!(
        action.kind,
        ActionKindV1::UpdateManagedFile { .. } | ActionKindV1::MergeManagedJson { .. }
    ) {
        if !matching_previous_app_receipt(manifest, action) {
            if !matches!(
                action.kind,
                ActionKindV1::MergeManagedJson {
                    previous_receipt_hash: None,
                    ..
                }
            ) {
                return true;
            }
            let source = action_source_identity(action);
            let destination = match &action.kind {
                ActionKindV1::MergeManagedJson { destination, .. } => destination,
                _ => unreachable!(),
            };
            if manifest.find_by_source(&source).is_some() || manifest.claims_path(destination) {
                return true;
            }
        }
        return false;
    }
    let source = action_source_identity(action);
    if manifest.find_by_source(&source).is_some() {
        return true;
    }
    match &action.kind {
        ActionKindV1::CreateManagedFile { destination, .. } => manifest.claims_path(destination),
        ActionKindV1::CreateManagedFileWithBackup {
            destination,
            backup,
            ..
        } => manifest.claims_path(destination) || manifest.claims_path(backup),
        ActionKindV1::UpdateManagedFile { .. }
        | ActionKindV1::RelocateManagedFile { .. }
        | ActionKindV1::RelocateManagedJson { .. } => false,
        ActionKindV1::MergeManagedJson {
            destination,
            rollback,
            ..
        } => manifest.claims_path(destination) || manifest.claims_path(rollback),
        ActionKindV1::RemoveManagedFile { .. }
        | ActionKindV1::RemoveManagedFileWithBackup { .. }
        | ActionKindV1::ForceRemoveManagedFile { .. }
        | ActionKindV1::RemoveManagedJson { .. } => true,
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
        | ActionKindV1::OpaqueExecution { .. } => false,
    }
}

pub(super) fn is_app_removal_action(kind: &ActionKindV1) -> bool {
    matches!(
        kind,
        ActionKindV1::RemoveManagedFile { .. }
            | ActionKindV1::RemoveManagedFileWithBackup { .. }
            | ActionKindV1::ForceRemoveManagedFile { .. }
            | ActionKindV1::RemoveManagedJson { .. }
    )
}

pub(super) fn app_removal_plan_authorizes(
    plan: &PlanV1,
    action: &crate::action::DeclarativeActionV1,
    forced: bool,
) -> bool {
    plan.steps.iter().any(|step| {
        step.target == action.target
            && step.resource.as_deref() == Some(action.resource.as_str())
            && step.action == PlanActionV1::Remove
            && match plan.operation {
                PlanOperationV1::Uninstall => {
                    !forced || step.kind == Some(PlanStepKindV1::AppForcedRemoval)
                }
                PlanOperationV1::Upgrade => {
                    !forced && step.kind == Some(PlanStepKindV1::AppStalePrune)
                }
                _ => false,
            }
    })
}

pub(super) fn action_source_identity(action: &crate::action::DeclarativeActionV1) -> String {
    format!(
        "{}/{}",
        action.target.trim_end_matches('/'),
        action.resource.trim_start_matches('/')
    )
}

#[cfg(test)]
mod manifest_reader_tests {
    use super::*;
    use crate::runtime::{HostOperation, InMemoryHost};

    #[tokio::test]
    async fn app_receipt_reader_compatibility() {
        for &input in crate::install::manifest::APP_MANIFEST_COMPATIBILITY_CASES {
            let host = InMemoryHost::new();
            let root = Path::new("/state");
            let path = root.join("app-manifest.toml");
            if let Some(input) = input {
                host.put_file(&path, input.as_bytes().to_vec());
            }
            let loaded = load_app_manifest_receipts(&host, root).await;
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
                    let (manifest, raw) = loaded.unwrap();
                    assert_eq!(raw.as_deref(), input.map(str::as_bytes));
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
    async fn app_receipt_reader_preserves_io_errors() {
        let host = crate::runtime::RealHost;
        let root = std::env::temp_dir().join(format!(
            "shine-manifest-read-error-{}",
            uuid::Uuid::new_v4()
        ));
        let path = root.join("app-manifest.toml");
        tokio::fs::create_dir_all(&path).await.unwrap();
        let error = load_app_manifest_receipts(&host, &root).await.unwrap_err();
        assert_eq!(error.to_string(), "failed to observe App recovery resource");
        assert!(error.downcast_ref::<std::io::Error>().is_some());
        assert!(path.is_dir());
        tokio::fs::remove_dir_all(&root).await.unwrap();
    }
}
