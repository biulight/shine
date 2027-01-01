//! App stale receipt assessment.

use super::*;

impl<H: FileSystemObservationHost> CoreRuntime<H> {
    pub(super) async fn plan_app_stale_resources(
        &self,
        request: &AppPlanRequest,
        manifest: &AppManifest,
        active_sources: &BTreeSet<String>,
        state: &mut StateCapture,
        permissions: &mut PermissionAccumulator,
        steps: &mut Vec<PlanStepV1>,
    ) -> Result<()> {
        if request.operation == LifecycleOperation::Upgrade {
            let mut stale_receipt_changes = false;
            for entry in manifest.effective_entries(request.target.as_deref()) {
                if request.selects_entry(entry) && !active_sources.contains(&entry.logical_source())
                {
                    let (category, resource) =
                        app_source_parts(&entry.source).unwrap_or(("unknown", "unknown"));
                    if !request.prune_stale {
                        steps.push(
                            PlanStepV1::new(
                                format!("app/{category}"),
                                Some(resource),
                                PlanActionV1::Preserve,
                            )
                            .with_diagnostic_code("app_stale_source_preserved"),
                        );
                        continue;
                    }
                    if let Some(code) = entry.removal_conflict() {
                        steps.push(
                            PlanStepV1::new(
                                format!("app/{category}"),
                                Some(resource),
                                PlanActionV1::Blocked,
                            )
                            .with_diagnostic_code(code),
                        );
                        continue;
                    }
                    let kind = capture_path_state(
                        self.host(),
                        state,
                        format!("stale-resource:{}", entry.source),
                        &entry.destination,
                    )
                    .await?;
                    if let Some(backup) = &entry.backup {
                        capture_path_state(
                            self.host(),
                            state,
                            format!("stale-backup:{}", entry.source),
                            backup,
                        )
                        .await?;
                    }
                    let conflict = if kind.is_some_and(|k| k != FileKind::File)
                        && !entry.install_strategy.has_only_personal_keys()
                    {
                        Some(entry.install_strategy.non_regular_diagnostic())
                    } else {
                        crate::install::file_ops::backup_restore_conflict(self.host(), entry)
                            .await?
                    };
                    if let Some(code) = conflict {
                        steps.push(
                            PlanStepV1::new(
                                format!("app/{category}"),
                                Some(resource),
                                PlanActionV1::Blocked,
                            )
                            .with_diagnostic_code(code),
                        );
                        continue;
                    }
                    let current = if entry.install_strategy.has_only_personal_keys() {
                        None
                    } else {
                        read_optional(self.host(), &entry.destination).await?
                    };
                    let current_matches_receipt = current.as_deref().is_none_or(|bytes| {
                        installed_strategy_hash(&entry.install_strategy, bytes)
                            .ok()
                            .flatten()
                            == Some(entry.content_hash)
                    });
                    let removal_supported = current.is_none()
                        || match &entry.install_strategy {
                            crate::install::AppInstallStrategy::Copy => {
                                entry.backup.as_ref().is_none_or(|backup| {
                                    *backup == crate::install::backup_path(&entry.destination)
                                })
                            }
                            crate::install::AppInstallStrategy::JsonMerge { .. } => {
                                !entry.requires_admin && entry.backup.is_none()
                            }
                        };
                    let action = if current_matches_receipt && removal_supported {
                        PlanActionV1::Remove
                    } else if current_matches_receipt {
                        PlanActionV1::Blocked
                    } else {
                        PlanActionV1::Preserve
                    };
                    if action == PlanActionV1::Remove {
                        stale_receipt_changes = true;
                        if current.is_some() {
                            let start = permissions.required.len();
                            add_app_entry_permissions(
                                self.context(),
                                permissions,
                                entry,
                                LifecycleOperation::Uninstall,
                            );
                            permissions.record_app_admin(category, start);
                            let rollback =
                                crate::action::managed_file_rollback_path(&entry.destination);
                            capture_path_state(
                                self.host(),
                                state,
                                format!("stale-remove-rollback:{}", entry.source),
                                &rollback,
                            )
                            .await?;
                            if manifest.claims_path(&rollback)
                                || path_exists(self.host(), &rollback).await?
                            {
                                steps.push(
                                    PlanStepV1::new(
                                        format!("app/{category}"),
                                        Some(resource),
                                        PlanActionV1::Blocked,
                                    )
                                    .with_diagnostic_code("app_remove_rollback_occupied"),
                                );
                                continue;
                            }
                            add_app_journal_permissions(self.context(), permissions);
                            add_app_update_permissions(
                                self.context(),
                                permissions,
                                &entry.destination,
                                &rollback,
                            );
                            if matches!(
                                entry.install_strategy,
                                crate::install::AppInstallStrategy::JsonMerge { .. }
                            ) {
                                permissions.implicit(PermissionV1::Filesystem {
                                    access: FilesystemAccessV1::Write,
                                    path: review_path(self.context(), &entry.destination),
                                });
                            }
                        }
                    }
                    let mut step =
                        PlanStepV1::new(format!("app/{category}"), Some(resource), action)
                            .with_diagnostic_code(if action == PlanActionV1::Remove {
                                "app_stale_source_pruned"
                            } else if action == PlanActionV1::Blocked {
                                "app_stale_removal_unsupported"
                            } else {
                                "app_stale_source_preserved"
                            });
                    if action == PlanActionV1::Remove {
                        step = step.with_kind(PlanStepKindV1::AppStalePrune);
                    }
                    if !current_matches_receipt {
                        step = step.with_diagnostic_code("app_user_modified");
                    }
                    steps.push(step);
                }
            }
            if stale_receipt_changes {
                add_shine_receipt_permission(
                    self.context(),
                    permissions,
                    "app-manifest.toml",
                    LifecycleOperation::Upgrade,
                );
            }
        }
        Ok(())
    }
}
