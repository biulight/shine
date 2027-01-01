//! Secret planning observes keyed fingerprints, never decrypted desired content.
use super::*;
use crate::runtime::secret_files::managed::{
    SecretFileState, matches, rollback_path, source_version,
};

impl<H: FileSystemObservationHost> CoreRuntime<H> {
    pub(super) async fn plan_app_secrets(
        &self,
        request: &AppPlanRequest,
        sources: &AppPlanSources<'_>,
        state: &mut StateCapture,
        permissions: &mut PermissionAccumulator,
        steps: &mut Vec<PlanStepV1>,
    ) -> Result<usize> {
        let AppPlanSources {
            categories,
            manifest,
            secrets: store,
        } = *sources;
        state.bytes("secret-manifest", Some(&serde_json::to_vec(&store)?))?;
        let mut active = BTreeSet::new();
        for category in categories {
            for file in &category.secret_files {
                let target = self.secret_destination(category, &file.target)?;
                active.insert((category.name.clone(), file.source.clone()));
                let resource = format!("secret:{}", file.target.display());
                let previous = store
                    .entries
                    .iter()
                    .find(|e| e.category == category.name && e.source == file.source);
                let current = self.secret_observe(&target).await?;
                let rollback = rollback_path(&target);
                let rollback_state = self.secret_observe(&rollback).await?;
                state.bytes(
                    format!("secret-target:{}", target.display()),
                    Some(&serde_json::to_vec(&(
                        &current,
                        &rollback_state,
                        &file.permissions,
                    ))?),
                )?;
                let version = source_version(self.presets(), &category.name, file)?;
                state.public(
                    format!("secret-source:{}/{resource}", category.name),
                    &version,
                )?;
                let change = if self.secret_destination_conflict(
                    manifest,
                    store,
                    &category.name,
                    file,
                    &target,
                    previous,
                ) {
                    SecretFileState::Conflict
                } else if !file.auto_decrypt {
                    SecretFileState::Manual
                } else if rollback_state.is_some() {
                    SecretFileState::RollbackOccupied
                } else if let Some(entry) = previous {
                    SecretFileState::owned(entry, current.as_ref(), Some(&version))
                } else {
                    SecretFileState::unowned(current.is_some())
                };
                let change = match change {
                    SecretFileState::Modified if request.force => SecretFileState::Update,
                    other => other,
                };
                let action = match change {
                    SecretFileState::Conflict | SecretFileState::RollbackOccupied => {
                        PlanActionV1::Blocked
                    }
                    SecretFileState::Manual
                    | SecretFileState::Current
                    | SecretFileState::Missing {
                        auto_decrypt: false,
                    } => PlanActionV1::None,
                    SecretFileState::Modified => PlanActionV1::Preserve,
                    SecretFileState::Update | SecretFileState::Verify => PlanActionV1::Update,
                    SecretFileState::Create | SecretFileState::Missing { auto_decrypt: true } => {
                        PlanActionV1::Create
                    }
                    SecretFileState::NotInstalled => {
                        unreachable!("only selected categories are planned")
                    }
                };
                if matches!(action, PlanActionV1::Create | PlanActionV1::Update) {
                    let start = permissions.required.len();
                    self.secret_plan_permissions(permissions, &category.name, &target, false);
                    permissions.implicit(PermissionV1::System {
                        capability: "secret-file-permissions".into(),
                        resource: Some(format!(
                            "uid={} gid={} mode={:04o}",
                            file.permissions
                                .uid
                                .map(|v| v.to_string())
                                .unwrap_or_else(|| "current".into()),
                            file.permissions
                                .gid
                                .map(|v| v.to_string())
                                .unwrap_or_else(|| "current".into()),
                            file.permissions.mode
                        )),
                    });
                    if file.permissions.uid.is_some() || file.permissions.gid.is_some() {
                        permissions.implicit(PermissionV1::Administrator);
                    }
                    permissions.record_app_admin(&category.name, start);
                    permissions.implicit(PermissionV1::System {
                        capability: "decrypt-secret-files".into(),
                        resource: Some(format!(
                            "{}: {} -> {}",
                            file.group,
                            crate::runtime::path_text::preset_path(&file.source),
                            target.display()
                        )),
                    });
                }
                steps.push(
                    PlanStepV1::new(format!("app/{}", category.name), Some(resource), action)
                        .with_diagnostic_code(change.diagnostic()),
                );
            }
        }
        let mut remaining = store.entries.len();
        for entry in &store.entries {
            if !request.selects_category(&entry.category) {
                continue;
            }
            let current = self.secret_observe(&entry.target).await?;
            state.bytes(
                format!("secret-receipt:{}", entry.target.display()),
                Some(&serde_json::to_vec(&(entry, &current))?),
            )?;
            if request.operation != LifecycleOperation::Uninstall
                && (!request.prune_stale
                    || active.contains(&(entry.category.clone(), entry.source.clone())))
            {
                continue;
            }
            let action = if current.as_ref().is_some_and(|o| !matches(entry, o)) && !request.force {
                PlanActionV1::Preserve
            } else {
                PlanActionV1::Remove
            };
            if action == PlanActionV1::Remove {
                remaining -= 1;
                let start = permissions.required.len();
                self.secret_plan_permissions(permissions, &entry.category, &entry.target, true);
                permissions.record_app_admin(&entry.category, start);
            }
            steps.push(
                PlanStepV1::new(
                    format!("app/{}", entry.category),
                    Some(format!("secret:{}", entry.target.display())),
                    action,
                )
                .with_diagnostic_code(if action == PlanActionV1::Preserve {
                    "app_secret_user_modified"
                } else {
                    "app_secret_remove"
                }),
            );
        }
        Ok(remaining)
    }

    fn secret_plan_permissions(
        &self,
        permissions: &mut PermissionAccumulator,
        category: &str,
        path: &Path,
        remove: bool,
    ) {
        let target = format!("app/{category}");
        add_shine_receipt_permission(
            self.context(),
            permissions,
            "app-manifest.toml",
            if remove {
                LifecycleOperation::Uninstall
            } else {
                LifecycleOperation::Install
            },
        );
        permissions.implicit(PermissionV1::Filesystem {
            access: if remove {
                FilesystemAccessV1::Remove
            } else {
                FilesystemAccessV1::Write
            },
            path: review_path(self.context(), path),
        });
        for p in [
            rollback_path(path),
            self.context().shine_dir.join("app-secret-manifest.json"),
            self.context().shine_dir.join("app-secret-operation.json"),
            self.context().shine_dir.join("app-secret-fingerprint.key"),
        ] {
            for access in [FilesystemAccessV1::Write, FilesystemAccessV1::Remove] {
                permissions.implicit_for(
                    PermissionV1::Filesystem {
                        access,
                        path: review_path(self.context(), &p),
                    },
                    FilesystemPurposeV1::Recovery,
                    &target,
                );
            }
        }
        if !path.starts_with(&self.context().home_dir) {
            permissions.implicit(PermissionV1::Administrator);
        }
    }
}
