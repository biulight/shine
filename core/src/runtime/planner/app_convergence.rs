//! App convergence.

use super::*;

impl<H: FileSystemObservationHost> CoreRuntime<H> {
    pub(super) async fn plan_app_convergence(
        &self,
        request: &AppPlanRequest,
        sources: &AppPlanSources<'_>,
        cache: &crate::runtime::app::cache::CacheClaims,
        state: &mut StateCapture,
        permissions: &mut PermissionAccumulator,
        steps: &mut Vec<PlanStepV1>,
    ) -> Result<()> {
        let AppPlanSources {
            categories,
            manifest,
            secrets,
        } = *sources;
        let declared_targets = crate::runtime::app::validate_app_destinations(self, categories)?;
        let secret_targets: BTreeSet<_> = secrets
            .entries
            .iter()
            .map(|entry| crate::runtime::secret_files::path_key(&entry.target))
            .collect();
        let active_sources = categories
            .iter()
            .flat_map(|category| {
                category
                    .files
                    .iter()
                    .map(|file| file.logical_source(&category.name))
            })
            .collect::<BTreeSet<_>>();

        let mut changed_categories = BTreeSet::new();
        for category in categories {
            permissions.declaration_without_opaque_code(
                category.permissions.as_ref(),
                "app_permission_declaration_missing",
            );
            if !self.context().is_external_presets {
                self.plan_app_cache_convergence(
                    request,
                    category,
                    cache,
                    state,
                    permissions,
                    steps,
                )
                .await?;
            }
            let mut category_changes = steps.iter().any(|s| {
                s.target == format!("app/{}", category.name)
                    && s.resource
                        .as_deref()
                        .is_some_and(|r| r.starts_with("secret:"))
                    && matches!(
                        s.action,
                        PlanActionV1::Create | PlanActionV1::Update | PlanActionV1::Remove
                    )
            });
            for file in &category.files {
                category_changes |= self
                    .plan_app_file(
                        file,
                        AppFilePlanInputs {
                            request,
                            category,
                            manifest,
                            active_sources: &active_sources,
                            declared_targets: &declared_targets,
                            secret_targets: &secret_targets,
                        },
                        state,
                        permissions,
                        steps,
                    )
                    .await?;
            }

            if category_changes {
                add_shine_receipt_permission(
                    self.context(),
                    permissions,
                    "app-manifest.toml",
                    request.operation,
                );
                changed_categories.insert(format!("app/{}", category.name));
            }
        }

        self.plan_app_stale_resources(
            request,
            manifest,
            &active_sources,
            state,
            permissions,
            steps,
        )
        .await?;

        changed_categories.extend(
            steps
                .iter()
                .filter(|step| {
                    step.kind == Some(PlanStepKindV1::AppStalePrune)
                        && step.action == PlanActionV1::Remove
                })
                .map(|step| step.target.clone()),
        );
        for category in categories {
            if changed_categories.contains(&format!("app/{}", category.name)) {
                let hooks: &[crate::runtime::AppHook] = match request.operation {
                    LifecycleOperation::Install => &category.post_install,
                    LifecycleOperation::Upgrade => &category.post_upgrade,
                    _ => &[],
                };
                plan_app_hooks(
                    self,
                    category,
                    hooks,
                    &request.input_versions,
                    state,
                    permissions,
                    steps,
                )
                .await?;
            }
        }

        Ok(())
    }
}

pub(super) async fn generated_relocation_blocker(
    host: &impl FileSystemObservationHost,
    state: &mut StateCapture,
    source: &str,
    previous: &AppEntry,
    previous_present: bool,
) -> Result<Option<&'static str>> {
    if !previous_present && previous.backup.is_some() {
        return Ok(Some("app_relocation_backup_source_missing"));
    }
    if previous_present
        && host
            .metadata(&previous.destination)
            .await
            .map_err(|error| error.into_anyhow("observing generated App relocation source"))?
            .kind
            != FileKind::File
    {
        return Ok(Some("app_relocation_source_not_regular"));
    }
    if let Some(backup) = &previous.backup {
        capture_path_state(host, state, format!("relocation-backup:{source}"), backup).await?;
        let regular = match host.metadata(backup).await {
            Ok(metadata) => metadata.kind == FileKind::File,
            Err(error) if error.is_not_found() => false,
            Err(error) => {
                return Err(error.into_anyhow("observing generated App relocation backup"));
            }
        };
        if *backup != crate::install::backup_path(&previous.destination) || !regular {
            return Ok(Some("app_relocation_backup_unsupported"));
        }
    }
    Ok(None)
}
