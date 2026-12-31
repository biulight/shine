//! Sys managed plan.

use super::*;

impl<H: FileSystemObservationHost + SplitDnsObservationHost> CoreRuntime<H> {
    pub async fn plan_managed_sys(&self, request: SysManagedPlanRequest) -> Result<PlanV1> {
        self.plan_managed_sys_with_files(request, &mut ReviewedSysFiles::default())
            .await
    }

    pub(super) async fn plan_managed_sys_with_files(
        &self,
        request: SysManagedPlanRequest,
        files: &mut ReviewedSysFiles,
    ) -> Result<PlanV1> {
        validate_sys_request(&request)?;
        anyhow::ensure!(
            !request.skip_admin || request.operation == LifecycleOperation::Upgrade,
            "skip-admin requires upgrade"
        );
        let mut state = StateCapture::new("sys", request.operation)?;
        capture_request_mode(&mut state, request.target.as_deref(), false, false, false)?;
        capture_context(&mut state, self.context())?;
        let interrupted_operation =
            if let Some(journal_bytes) = self.sys_operation_journal_bytes().await? {
                state.bytes("journal:sys-operation", Some(&journal_bytes))?;
                true
            } else {
                false
            };
        state.public("os-id", &request.os_id)?;
        let (manifest, manifest_bytes) =
            load_sys_manifest(self.host(), &self.context().shine_dir).await?;
        capture_manifest_selection(
            &mut state,
            "manifest:sys",
            manifest_bytes.is_some(),
            manifest.schema_version,
            &manifest
                .entries
                .iter()
                .filter(|entry| {
                    entry.os_id == request.os_id
                        && request
                            .target
                            .as_ref()
                            .is_none_or(|target| entry.item_id == *target)
                })
                .collect::<Vec<_>>(),
        )?;
        let mut permissions = PermissionAccumulator::default();
        let mut steps = Vec::new();

        if interrupted_operation {
            steps.push(
                PlanStepV1::new(
                    request
                        .target
                        .as_ref()
                        .map(|target| format!("sys/{target}"))
                        .unwrap_or_else(|| "sys".to_string()),
                    Some("operation-journal"),
                    PlanActionV1::Blocked,
                )
                .with_diagnostic_code("sys_recovery_required"),
            );
            return finish_plan(self, request.operation, state, permissions, steps).await;
        }

        let selection = self
            .select_managed_sys(
                request.operation,
                &request.os_id,
                request.target.as_deref(),
                &manifest,
            )
            .await?;
        let claims = selection.claims;
        let candidates = selection
            .items
            .iter()
            .map(|item| {
                let entry = manifest
                    .entries
                    .iter()
                    .find(|e| e.os_id == request.os_id && e.item_id == item.id);
                (
                    item.id.as_str(),
                    Some(item),
                    entry.and_then(|e| e.receipt.as_ref()),
                )
            })
            .chain(
                selection
                    .removals
                    .iter()
                    .map(|entry| (entry.item_id.as_str(), None, entry.receipt.as_ref())),
            );
        if request.operation == LifecycleOperation::Upgrade && request.target.is_none() {
            for e in manifest
                .entries
                .iter()
                .filter(|e| e.managed && e.os_id == request.os_id && e.legacy_file().is_none())
            {
                if !selection.items.iter().any(|item| item.id == e.item_id) {
                    steps.push(
                        PlanStepV1::new(
                            format!("sys/{}", e.item_id),
                            None::<String>,
                            PlanActionV1::None,
                        )
                        .with_diagnostic_code("sys_preset_missing"),
                    );
                }
            }
        }
        let mut changes_resource = false;
        for (item_id, item, previous) in candidates {
            let target = format!("sys/{item_id}");
            if let Some(code) = claims.conflict(&request.os_id, item_id) {
                steps.push(
                    PlanStepV1::new(&target, None::<String>, PlanActionV1::Blocked)
                        .with_diagnostic_code(code),
                );
                continue;
            }
            match self
                .plan_managed_item(
                    &request,
                    &target,
                    (item, previous),
                    files,
                    &mut state,
                    &mut permissions,
                )
                .await
            {
                Ok((step, write)) => {
                    changes_resource |= write;
                    steps.push(step);
                }
                // An unreadable item blocks the batch. Preserve independently verified
                // observations for list/update and never grant a partial approval.
                Err(_)
                    if request.operation == LifecycleOperation::Upgrade
                        && request.target.is_none() =>
                {
                    steps.push(
                        PlanStepV1::new(&target, None::<String>, PlanActionV1::Blocked)
                            .with_diagnostic_code("sys_observation_failed"),
                    );
                }
                Err(error) => return Err(error),
            }
        }
        if steps.iter().any(|step| {
            matches!(
                step.action,
                PlanActionV1::Create | PlanActionV1::Update | PlanActionV1::Remove
            )
        }) {
            add_shine_receipt_permission(
                self.context(),
                &mut permissions,
                "sys-manifest.toml",
                request.operation,
            );
        }
        if changes_resource {
            for access in [FilesystemAccessV1::Write, FilesystemAccessV1::Remove] {
                permissions.implicit_for(
                    PermissionV1::Filesystem {
                        access,
                        path: review_path(
                            self.context(),
                            &self
                                .context()
                                .shine_dir
                                .join(crate::runtime::SYS_OPERATION_JOURNAL_FILE),
                        ),
                    },
                    FilesystemPurposeV1::Maintenance,
                    "installation state",
                );
            }
        }
        finish_plan(self, request.operation, state, permissions, steps).await
    }
    async fn plan_managed_item(
        &self,
        request: &SysManagedPlanRequest,
        target: &str,
        (item, previous): (Option<&SysItem>, Option<&SystemReceipt>),
        files: &mut ReviewedSysFiles,
        state: &mut StateCapture,
        permissions: &mut PermissionAccumulator,
    ) -> Result<(PlanStepV1, bool)> {
        let mut item_permissions = PermissionAccumulator::default();
        if let Some(item) = item {
            item_permissions.declaration_without_opaque_code(
                item.permissions.as_ref(),
                "sys_permission_declaration_missing",
            );
            capture_sys_env(
                self.context(),
                &request.input_versions,
                item,
                state,
                &mut item_permissions,
            )?;
            if item.requires_admin {
                item_permissions.implicit(PermissionV1::Administrator);
            }
        }
        if let Some(receipt) = previous {
            add_sys_receipt_permissions(
                self.context(),
                &mut item_permissions,
                receipt,
                request.operation,
            );
        }
        if let Some(receipt @ SystemReceipt::ManagedFile(file)) = previous {
            anyhow::ensure!(
                request.operation == LifecycleOperation::Uninstall,
                crate::runtime::REMOVED_FILE_DRIVER
            );
            let path = &file.destination;
            let rollback = crate::action::managed_file_rollback_path(path);
            anyhow::ensure!(
                !path_exists(self.host(), &rollback).await?,
                "Managed Sys rollback path is occupied. Preserve the file and installation record."
            );
            if let Some(backup) = &file.backup {
                anyhow::ensure!(
                    *backup == crate::install::backup_path(path)
                        && capture_sys_file(
                            self.host(),
                            state,
                            files,
                            format!("transaction:{target}:0:backup"),
                            backup,
                        )
                        .await
                        .context("Cannot restore the recorded backup. Preserve the file and installation record.")?,
                    "Cannot restore the recorded backup. Keep the managed file and installation record until the backup is available at its recorded path."
                );
            }
            let destination = review_path(self.context(), path);
            for resource in receipt.file_claim_paths() {
                let purpose = if resource == *path {
                    FilesystemPurposeV1::UserTarget
                } else {
                    FilesystemPurposeV1::Recovery
                };
                let path = review_path(self.context(), &resource);
                for access in [FilesystemAccessV1::Write, FilesystemAccessV1::Remove] {
                    item_permissions.implicit_for(
                        PermissionV1::Filesystem {
                            access,
                            path: path.clone(),
                        },
                        purpose,
                        &destination,
                    );
                }
            }
        }
        let mut receipt_only = false;
        let mut observation = None;
        let recorded = match previous {
            Some(receipt) => Some(sys_receipt_state(self, receipt, state, target, files).await?),
            None => None,
        };
        // Restore-only removal cannot exchange the original for an absent managed file.
        if recorded == Some(SysReceiptState::MissingWithBackup) {
            return Ok((
                PlanStepV1::new(target, None::<String>, PlanActionV1::Blocked)
                    .with_diagnostic_code("sys_backup_requires_target"),
                false,
            ));
        }
        let action = if request.operation == LifecycleOperation::Uninstall {
            match recorded {
                Some(SysReceiptState::Modified) => PlanActionV1::Preserve,
                Some(SysReceiptState::MissingWithoutBackup) => {
                    receipt_only = true;
                    PlanActionV1::Remove
                }
                Some(_) => PlanActionV1::Remove,
                None => PlanActionV1::None,
            }
        } else {
            let item = item.context("missing managed Sys declaration")?;
            if item.driver == SysDriverKind::Script {
                item_permissions
                    .uncomputable
                    .insert("sys_managed_driver_uncomputable".to_string());
                PlanActionV1::Blocked
            } else if item.required_env.iter().any(|key| {
                self.context()
                    .env
                    .get(key)
                    .is_none_or(|value| value.trim().is_empty())
            }) {
                PlanActionV1::Blocked
            } else if recorded == Some(SysReceiptState::Modified) {
                PlanActionV1::Preserve
            } else {
                let desired = sys_desired_state(
                    self,
                    &request.os_id,
                    item,
                    previous,
                    state,
                    target,
                    &mut item_permissions,
                )
                .await?;
                match desired {
                    SysDesiredState::Current => PlanActionV1::None,
                    SysDesiredState::Missing | SysDesiredState::ChangeResource => {
                        if matches!(desired, SysDesiredState::Missing)
                            && request.operation == LifecycleOperation::Upgrade
                        {
                            observation = Some("sys_resource_missing");
                        }
                        if previous.is_some() {
                            PlanActionV1::Update
                        } else {
                            PlanActionV1::Create
                        }
                    }
                }
            }
        };
        // Keep all selected targets in claims and observations, including deferred work.
        if request.skip_admin
            && matches!(action, PlanActionV1::Create | PlanActionV1::Update)
            && item_permissions
                .required
                .contains(&PermissionV1::Administrator)
        {
            return Ok((
                PlanStepV1::new(target, None::<String>, PlanActionV1::None)
                    .with_diagnostic_code("sys_admin_deferred"),
                false,
            ));
        }
        let mut step = PlanStepV1::new(target, None::<String>, action);
        if let Some(code) = observation {
            step = step.with_diagnostic_code(code);
        } else if action == PlanActionV1::Preserve {
            step = step.with_diagnostic_code("sys_resource_user_modified");
        } else if action == PlanActionV1::Blocked {
            step = step.with_diagnostic_code(
                if item
                    .as_ref()
                    .is_some_and(|item| item.driver == SysDriverKind::Script)
                {
                    "sys_managed_driver_uncomputable"
                } else {
                    "sys_missing_required_env"
                },
            );
        }
        if receipt_only && action == PlanActionV1::Remove {
            step = step.with_kind(PlanStepKindV1::SysMissingFileReceiptRemoval);
        }
        if matches!(action, PlanActionV1::None | PlanActionV1::Preserve)
            || step.kind == Some(PlanStepKindV1::SysMissingFileReceiptRemoval)
        {
            // Keep author statements and observations, but no operation capabilities
            // for a resource that the reviewed operation must leave untouched.
            item_permissions.required.clear();
            item_permissions.filesystem_review.clear();
        }
        let writes_resource = !receipt_only
            && matches!(
                action,
                PlanActionV1::Create | PlanActionV1::Update | PlanActionV1::Remove
            );
        permissions.merge(item_permissions);
        Ok((step, writes_resource))
    }
}

impl PlanStepV1 {
    /// Deferred Sys steps retain their receipt and all file claims during upgrade.
    pub fn deferred_sys_code(&self) -> Option<&str> {
        if self.action != PlanActionV1::None {
            return None;
        }
        self.diagnostic_codes
            .iter()
            .map(String::as_str)
            .find(|code| matches!(*code, "sys_admin_deferred" | "sys_preset_missing"))
    }
}
