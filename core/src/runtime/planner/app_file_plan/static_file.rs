//! Static file planning from captured App preflight facts.
use super::*;
impl<H: FileSystemObservationHost> CoreRuntime<H> {
    pub(super) fn static_app_file_action(
        &self,
        file: &AppFile,
        inputs: &AppFilePlanInputs<'_>,
        observed: &ObservedAppFile<'_>,
    ) -> Result<(PlanActionV1, u64)> {
        let desired = self.static_app_content(&inputs.category.name, file)?;
        let desired_hash = desired_app_hash(file, &desired)?;
        let action = match observed.entry {
            None if observed.occupied => PlanActionV1::Update,
            None => PlanActionV1::Create,
            Some(entry)
                if !(inputs.request.operation == LifecycleOperation::Install
                    && inputs.request.force)
                    && entry.destination == observed.destination
                    && observed.current.as_deref().and_then(|bytes| {
                        installed_strategy_hash(&entry.install_strategy, bytes)
                            .ok()
                            .flatten()
                    }) == Some(entry.content_hash)
                    && entry.install_strategy == file.install_strategy
                    && desired_hash == entry.content_hash =>
            {
                PlanActionV1::None
            }
            Some(_) => PlanActionV1::Update,
        };
        Ok((action, desired_hash))
    }

    pub(super) async fn plan_static_app_file(
        &self,
        file: &AppFile,
        inputs: AppFilePlanInputs<'_>,
        observed: ObservedAppFile<'_>,
        (action, desired_hash): (PlanActionV1, u64),
        planning: &mut AppFilePlanning<'_>,
    ) -> Result<bool> {
        let AppFilePlanInputs {
            request, manifest, ..
        } = inputs;
        let ObservedAppFile {
            source,
            target,
            destination,
            entry,
            current,
            backup,
            occupied,
            user_modified,
        } = observed;
        let AppFilePlanning {
            state,
            permissions,
            steps,
        } = planning;

        if action != PlanActionV1::None {
            add_app_typed_permissions(
                self.context(),
                permissions,
                file,
                &destination,
                request.operation,
            );
        }
        let file_step =
            |action| PlanStepV1::new(&target, Some(file.source_rel.display().to_string()), action);
        let blocked =
            |code: &'static str| file_step(PlanActionV1::Blocked).with_diagnostic_code(code);
        let relocation = entry.and_then(|entry| {
            (action == PlanActionV1::Update)
                .then(|| {
                    static_app_relocation(
                        request.operation,
                        request.force,
                        file,
                        entry,
                        &destination,
                    )
                })
                .flatten()
        });
        if entry.is_some_and(|entry| entry.destination != destination) && relocation.is_none() {
            steps.push(blocked("app_relocation_unsupported"));
            return Ok(false);
        }
        let relocation_entry = entry.filter(|_| relocation.is_some());
        let relocation_rollback = if let Some(entry) = relocation_entry {
            if current.is_none() && entry.backup.is_some() {
                steps.push(blocked("app_relocation_backup_source_missing"));
                return Ok(false);
            }
            if current.is_some() {
                let metadata = self
                    .host()
                    .metadata(&entry.destination)
                    .await
                    .map_err(|error| error.into_anyhow("observing App relocation source"))?;
                if metadata.kind != FileKind::File {
                    steps.push(blocked("app_relocation_source_not_regular"));
                    return Ok(false);
                }
                if let crate::install::AppInstallStrategy::JsonMerge { managed_keys, .. } =
                    &entry.install_strategy
                    && !managed_keys.is_empty()
                {
                    let current = current
                        .as_deref()
                        .context("observed App JSON relocation source disappeared")?;
                    if installed_json_hash(current, managed_keys)? != Some(entry.content_hash) {
                        steps.push(
                            file_step(PlanActionV1::Preserve)
                                .with_diagnostic_code("app_user_modified"),
                        );
                        return Ok(false);
                    }
                }
            }
            if let Some(backup) = &entry.backup {
                capture_path_state(
                    self.host(),
                    state,
                    format!("relocation-backup:{source}"),
                    backup,
                )
                .await?;
                let canonical = crate::install::backup_path(&entry.destination);
                let backup_regular = match self.host().metadata(backup).await {
                    Ok(metadata) => metadata.kind == FileKind::File,
                    Err(error) if error.is_not_found() => false,
                    Err(error) => {
                        return Err(error.into_anyhow("observing App relocation persistent backup"));
                    }
                };
                if *backup != canonical || !backup_regular {
                    steps.push(blocked("app_relocation_backup_unsupported"));
                    return Ok(false);
                }
            }
            let rollback = crate::action::managed_file_rollback_path(&entry.destination);
            if rollback == destination {
                steps.push(blocked("app_relocation_path_conflict"));
                return Ok(false);
            }
            capture_path_state(
                self.host(),
                state,
                format!("relocation-rollback:{source}"),
                &rollback,
            )
            .await?;
            if manifest.claims_path(&rollback) || path_exists(self.host(), &rollback).await? {
                steps.push(blocked("app_relocation_rollback_occupied"));
                return Ok(false);
            }
            Some(rollback)
        } else {
            None
        };
        let update_action_candidate = action == PlanActionV1::Update
            && file.is_static_copy()
            && current.is_some()
            && entry.is_some_and(|entry| {
                entry.destination == destination
                    && entry.install_strategy.is_copy()
                    && entry.requires_admin == file.requires_admin
                    && entry.content_hash != desired_hash
            });
        let json_action_candidate = !file.install_strategy.is_copy()
            && file.generator.is_none()
            && !file.requires_admin
            && matches!(action, PlanActionV1::Create | PlanActionV1::Update)
            && entry.is_none_or(|entry| {
                entry.destination == destination
                    && !entry.install_strategy.is_copy()
                    && !entry.requires_admin
            });
        if json_action_candidate
            && current.is_some()
            && !self.regular_app_json_destination(&destination).await?
        {
            steps.push(blocked("app_json_destination_not_regular"));
            return Ok(false);
        }
        if json_action_candidate
            && entry.is_some()
            && current.as_deref().is_some_and(|bytes| {
                installed_strategy_hash(&file.install_strategy, bytes).is_err()
            })
        {
            steps.push(blocked("app_json_destination_invalid"));
            return Ok(false);
        }
        // Older JSON receipts may carry a persistent backup the typed merge cannot represent.
        let journaled_json =
            json_action_candidate && entry.is_none_or(|entry| entry.backup.is_none());
        if (update_action_candidate || journaled_json)
            && !self
                .plan_app_update_rollback(manifest, &source, &destination, state, permissions)
                .await?
        {
            steps.push(blocked("app_update_rollback_occupied"));
            return Ok(false);
        }
        let mut step = file_step(action);
        if relocation_rollback.is_some() {
            step = step
                .with_kind(
                    relocation
                        .expect("relocation rollback requires a typed transition")
                        .step_kind(),
                )
                .with_diagnostic_code("app_destination_relocated");
        } else if user_modified && request.force {
            step = step.with_diagnostic_code("app_user_modification_override");
        } else if occupied && request.force {
            step = step.with_diagnostic_code("app_destination_occupation_override");
        }
        let changed = matches!(action, PlanActionV1::Create | PlanActionV1::Update);
        if matches!(
            request.operation,
            LifecycleOperation::Install | LifecycleOperation::Upgrade
        ) && action == PlanActionV1::Create
            && file.install_strategy == crate::install::AppInstallStrategy::Copy
        {
            // Generated upgrades already captured journal permissions before fallback selection.
            if file.generator.is_none() {
                add_app_journal_permissions(self.context(), permissions);
            }
            if let Some(backup) = &backup {
                add_app_backup_creation_permissions(
                    self.context(),
                    permissions,
                    &destination,
                    backup,
                );
            }
        } else if let (Some(entry), Some(rollback)) =
            (relocation_entry, relocation_rollback.as_ref())
        {
            add_app_journal_permissions(self.context(), permissions);
            add_app_relocation_permissions(
                self.context(),
                permissions,
                entry,
                current.is_some(),
                &destination,
                rollback,
                file.requires_admin,
            );
        }
        steps.push(step);
        Ok(changed)
    }
}
