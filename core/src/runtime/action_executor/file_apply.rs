//! App file apply.

use super::*;

impl<H> CoreRuntime<H>
where
    H: FileSystemHost + PrivilegedFileSystemHost,
{
    /// Execute the Phase 4 managed-file creation slice, either at an absent
    /// destination or by preserving an unowned destination at its fixed
    /// backup path. The journal remains active until its owner persists the
    /// corresponding receipt and commits the operation.
    pub(in crate::runtime) async fn execute_app_managed_file_creation_approved(
        &self,
        plan: &PlanV1,
        approval: &PlanApprovalV1,
        action_ir: ActionIrV1,
        content: &[u8],
    ) -> Result<AppOperationExecutionV1> {
        if !matches!(
            plan.operation,
            PlanOperationV1::Install | PlanOperationV1::Upgrade
        ) {
            bail!("App managed-file creation requires an install or upgrade Plan");
        }
        let action = validate_app_action_authority(self.context(), plan, approval, &action_ir)?;
        let recreate = is_app_recreation(action);
        if !plan.steps.iter().any(|step| {
            step.target == action.target
                && step.resource.as_deref() == Some(action.app_resource().as_ref())
                && if recreate {
                    step.action == PlanActionV1::Update
                        && step.kind == Some(PlanStepKindV1::AppFileRecreation)
                } else {
                    step.action == PlanActionV1::Create
                }
        }) {
            bail!("App managed-file action was not described by the approved security Plan");
        }
        let (destination, backup, original_hash, desired_hash, requires_admin) = match (
            &action.kind,
            &action.rollback,
        ) {
            (
                ActionKindV1::CreateManagedFile {
                    destination,
                    desired_hash,
                    requires_admin,
                },
                RollbackSupportV1::RemoveCreatedIfUnchanged
                | RollbackSupportV1::RemoveRecreatedIfUnchanged { .. }
                | RollbackSupportV1::RestoreAppStrategy { .. },
            ) => (
                destination.clone(),
                None,
                None,
                *desired_hash,
                *requires_admin,
            ),
            (
                ActionKindV1::CreateManagedFileWithBackup {
                    destination,
                    backup,
                    original_hash,
                    desired_hash,
                    requires_admin,
                },
                RollbackSupportV1::RestoreBackupIfUnchanged,
            ) if plan.operation == PlanOperationV1::Install => (
                destination.clone(),
                Some(backup.clone()),
                Some(*original_hash),
                *desired_hash,
                *requires_admin,
            ),
            _ => bail!(
                "the App managed-file creation slice accepts only safely reversible declarative file creation"
            ),
        };
        if hash_content(content) != desired_hash {
            bail!("managed-file content does not match the action IR identity");
        }
        let action_id = action.action_id.clone();

        let operation_guard = self.action_io().acquire_privileged_operation().await?;
        if load_app_operation_journal(self.host(), &self.context().shine_dir)
            .await?
            .is_some()
        {
            bail!("an interrupted App operation must be recovered before starting another one");
        }
        let manifest =
            load_app_manifest_for_action(self.host(), &self.context().shine_dir, action).await?;
        if recreate {
            if !matching_previous_app_receipt(&manifest, action) {
                bail!("managed-file recreation requires its exact previous App receipt");
            }
        } else if manifest
            .find_by_source(&action_source_identity(action))
            .is_some()
            || manifest.claims_path(&destination)
        {
            bail!("managed-file creation requires an unowned destination");
        }
        match (&backup, original_hash) {
            (None, None) => {
                if path_exists(self.host(), &destination).await? {
                    bail!("managed-file creation requires an absent destination");
                }
            }
            (Some(backup), Some(original_hash)) => {
                if crate::install::backup_path(&destination) != *backup {
                    bail!("backup-aware managed-file creation requires the fixed backup path");
                }
                let metadata = self.host().metadata(&destination).await.map_err(|error| {
                    error.into_anyhow("failed to inspect backup-aware App destination")
                })?;
                if metadata.kind != FileKind::File {
                    bail!("backup-aware managed-file creation requires a regular file");
                }
                let original = read_optional(self.host(), &destination).await?.context(
                    "backup-aware managed-file creation requires an existing destination",
                )?;
                if hash_content(&original) != original_hash {
                    bail!("managed-file destination changed after Plan approval");
                }
                if manifest.claims_path(backup) || path_exists(self.host(), backup).await? {
                    bail!("managed-file backup path must be absent before creation");
                }
            }
            _ => unreachable!("backup and original hash are paired"),
        }

        let mut journal = AppOperationJournalV1::new(action_ir, approval.clone());
        save_app_operation_journal(&self.io(), &self.context().shine_dir, &journal).await?;
        if let Some(backup) = &backup {
            move_app_managed_path(
                &self.io(),
                &destination,
                backup,
                requires_admin,
                "failed to back up managed App destination",
            )
            .await?;
        }
        if recreate {
            self.action_io()
                .create_app_file(&destination, content, requires_admin, None)
                .await?;
        } else {
            write_app_managed_path(
                &self.io(),
                &destination,
                content,
                requires_admin,
                "failed to create managed App file",
            )
            .await?;
        }
        journal.mark_applied(&action_id)?;
        save_app_operation_journal(&self.io(), &self.context().shine_dir, &journal).await?;

        Ok(AppOperationExecutionV1 {
            operation_id: journal.action_ir.operation_id,
            backup,
            forced: false,
            privileged_operation: requires_admin.then_some(operation_guard),
        })
    }
}

impl<H> CoreRuntime<H>
where
    H: FileSystemHost + PrivilegedFileSystemHost,
{
    /// Replace one existing Copy receipt while retaining
    /// the previous managed bytes at a same-directory transaction path until
    /// the new receipt is durable.
    pub(in crate::runtime) async fn execute_app_managed_file_update_approved(
        &self,
        plan: &PlanV1,
        approval: &PlanApprovalV1,
        action_ir: ActionIrV1,
        content: &[u8],
        reviewed_targets: &BTreeMap<String, Vec<u8>>,
    ) -> Result<AppOperationExecutionV1> {
        if !matches!(
            plan.operation,
            PlanOperationV1::Install | PlanOperationV1::Upgrade
        ) {
            bail!("App managed-file update requires an install or upgrade Plan");
        }
        let action = validate_app_action_authority(self.context(), plan, approval, &action_ir)?;
        if !plan.steps.iter().any(|step| {
            step.target == action.target
                && step.resource.as_deref() == Some(action.app_resource().as_ref())
                && step.action == PlanActionV1::Update
        }) {
            bail!("App managed-file update was not described by the approved security Plan");
        }
        let (
            destination,
            rollback,
            previous_backup,
            original_mode,
            original_hash,
            desired_hash,
            requires_admin,
        ) = match (&action.kind, &action.rollback) {
            (
                ActionKindV1::UpdateManagedFile {
                    destination,
                    rollback,
                    previous_backup,
                    original_mode,
                    original_hash,
                    desired_hash,
                    requires_admin,
                },
                RollbackSupportV1::RestorePreviousIfUnchanged
                | RollbackSupportV1::RestoreEditedCopy { .. }
                | RollbackSupportV1::RestoreAppStrategy { .. },
            ) => (
                destination.clone(),
                rollback.clone(),
                previous_backup.clone(),
                *original_mode,
                *original_hash,
                *desired_hash,
                *requires_admin,
            ),
            _ => bail!(
                "the App managed-file update slice accepts only safely reversible declarative file replacement"
            ),
        };
        if hash_content(content) != desired_hash {
            bail!("managed-file content does not match the update action IR identity");
        }
        let action_id = action.action_id.clone();

        let operation_guard = self.action_io().acquire_privileged_operation().await?;
        if load_app_operation_journal(self.host(), &self.context().shine_dir)
            .await?
            .is_some()
        {
            bail!("an interrupted App operation must be recovered before starting another one");
        }
        let manifest =
            load_app_manifest_for_action(self.host(), &self.context().shine_dir, action).await?;
        if !matching_previous_app_receipt(&manifest, action) {
            bail!("managed-file update requires its exact previous App receipt");
        }
        if previous_backup.as_ref() == Some(&rollback)
            || managed_file_rollback_path(&destination) != rollback
        {
            bail!("managed-file update requires a distinct canonical rollback path");
        }
        let metadata = self
            .host()
            .metadata(&destination)
            .await
            .map_err(|error| error.into_anyhow("failed to inspect managed App destination"))?;
        if metadata.kind != FileKind::File {
            bail!("managed-file update requires a regular destination");
        }
        if metadata.unix_mode != original_mode {
            bail!("managed App destination mode changed after Plan approval");
        }
        let group = if requires_admin {
            let entry = manifest
                .find_by_source(&action_source_identity(action))
                .context("missing managed App update receipt")?;
            let key = format!("group:{}", entry.logical_source());
            metadata.approved_app_group(reviewed_targets.get(&key).map(Vec::as_slice))?
        } else {
            None
        };
        let original = read_optional(self.host(), &destination)
            .await?
            .context("managed-file update requires an existing destination")?;
        if hash_content(&original) != original_hash {
            bail!("managed App destination changed after Plan approval");
        }
        if path_exists(self.host(), &rollback).await? || manifest.claims_path(&rollback) {
            bail!("managed-file rollback path must be absent before update");
        }

        let mut journal = AppOperationJournalV1::new(action_ir, approval.clone());
        save_app_operation_journal(&self.io(), &self.context().shine_dir, &journal).await?;
        move_app_managed_path(
            &self.io(),
            &destination,
            &rollback,
            requires_admin,
            "failed to stage previous managed App file",
        )
        .await?;
        self.io()
            .publish_app_file(&destination, content, requires_admin, original_mode, group)
            .await
            .context("failed to update managed App file")?;
        journal.mark_applied(&action_id)?;
        save_app_operation_journal(&self.io(), &self.context().shine_dir, &journal).await?;

        Ok(AppOperationExecutionV1 {
            operation_id: journal.action_ir.operation_id,
            backup: previous_backup,
            forced: false,
            privileged_operation: requires_admin.then_some(operation_guard),
        })
    }
}
