//! App convergence.

use super::*;

pub(super) fn active_app_sources(categories: &[AppCategory]) -> BTreeSet<String> {
    categories
        .iter()
        .flat_map(|category| {
            category
                .files
                .iter()
                .map(|file| file.logical_source(&category.name))
        })
        .collect()
}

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
        let active_sources = active_app_sources(categories);
        // Secret steps precede file and cache planning. Collect their changes once.
        let mut changed_categories: BTreeSet<_> = steps
            .iter()
            .filter(|s| {
                s.resource
                    .as_deref()
                    .is_some_and(|r| r.starts_with("secret:"))
                    && matches!(
                        s.action,
                        PlanActionV1::Create | PlanActionV1::Update | PlanActionV1::Remove
                    )
            })
            .map(|s| s.target.clone())
            .collect();
        for category in categories {
            let start = permissions.required.len();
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
            let target = format!("app/{}", category.name);
            let mut category_changes = changed_categories.contains(&target);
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

            permissions.record_app_admin(&category.name, start);
            if category_changes {
                add_shine_receipt_permission(
                    self.context(),
                    permissions,
                    "app-manifest.toml",
                    request.operation,
                );
                changed_categories.insert(target);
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
                let start = permissions.required.len();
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
                permissions.record_app_admin(&category.name, start);
            }
        }

        // If a stale path passes to another category, defer both ends of the transfer.
        // Repeat only for chained handoffs, regardless of manifest order.
        if request.prune_stale
            && request.target.is_none()
            && request.input_versions.app_upgrade.is_none()
            && !permissions.app_admin.is_empty()
        {
            let links = manifest
                .effective_entries(None)
                .into_iter()
                .filter_map(|entry| {
                    let owner = entry.inventory_category()?;
                    let source = declared_targets
                        .get(&crate::install::manifest::claim_key(&entry.destination))?;
                    let (next, _) = app_source_parts(source)?;
                    (owner != next).then_some((owner, next))
                })
                .collect::<Vec<_>>();
            loop {
                let before = permissions.app_admin.len();
                for &(old, new) in &links {
                    if permissions.app_admin.contains(old) || permissions.app_admin.contains(new) {
                        permissions.app_admin.insert(old.to_owned());
                        permissions.app_admin.insert(new.to_owned());
                    }
                }
                if before == permissions.app_admin.len() {
                    break;
                }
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
