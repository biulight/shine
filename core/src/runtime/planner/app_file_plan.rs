//! App file preflight observes ownership before generated/static planning phases.
use super::*;
mod generated;
mod static_file;

struct ObservedAppFile<'a> {
    source: String,
    target: String,
    destination: PathBuf,
    entry: Option<&'a AppEntry>,
    current: Option<Vec<u8>>,
    backup: Option<PathBuf>,
    occupied: bool,
    user_modified: bool,
}
enum AppFileAssessment<'a> {
    Stop {
        action: PlanActionV1,
        diagnostic: &'static str,
    },
    Ready(ObservedAppFile<'a>),
}
struct AppFilePlanning<'a> {
    state: &'a mut StateCapture,
    permissions: &'a mut PermissionAccumulator,
    steps: &'a mut Vec<PlanStepV1>,
}
impl<H: FileSystemObservationHost> CoreRuntime<H> {
    pub(super) async fn plan_app_file(
        &self,
        file: &AppFile,
        inputs: AppFilePlanInputs<'_>,
        state: &mut StateCapture,
        permissions: &mut PermissionAccumulator,
        steps: &mut Vec<PlanStepV1>,
    ) -> Result<bool> {
        let destination = self.app_destination(inputs.category, file)?;
        if inputs
            .secret_targets
            .contains(&crate::runtime::secret_files::path_key(&destination))
        {
            steps.push(
                PlanStepV1::new(
                    format!("app/{}", inputs.category.name),
                    Some(file.source_rel.display().to_string()),
                    PlanActionV1::Blocked,
                )
                .with_diagnostic_code("app_secret_owned_target"),
            );
            return Ok(false);
        }
        let observed = match self.observe_app_file(file, &inputs, state).await? {
            AppFileAssessment::Stop { action, diagnostic } => {
                steps.push(
                    PlanStepV1::new(
                        format!("app/{}", inputs.category.name),
                        Some(file.source_rel.display().to_string()),
                        action,
                    )
                    .with_diagnostic_code(diagnostic),
                );
                return Ok(false);
            }
            AppFileAssessment::Ready(observed) => observed,
        };
        let mut file = file.clone();
        let resource = file.source_rel.display().to_string();
        let target = &observed.target;
        let adopt = inputs
            .request
            .adopt_json_keys
            .iter()
            .filter(|(t, r, _)| t == target && r == &resource)
            .map(|(_, _, k)| k.clone())
            .collect();
        let review = observed
            .entry
            .map(|entry| {
                super::super::app_change::json_key_review(
                    &file.install_strategy,
                    entry,
                    &destination,
                    observed.current.as_deref(),
                    &adopt,
                )
            })
            .transpose()?
            .flatten();
        if let Some(review) = &review {
            file.apply_json_review(review);
        }
        if let Some(entry) = observed.entry
            && file.has_unchanged_personal_ownership(entry)
        {
            let relocating = entry.destination != destination;
            let mut step = PlanStepV1::new(target, Some(resource.clone()), PlanActionV1::None);
            if relocating {
                step.action = PlanActionV1::Update;
                step = step.with_kind(PlanStepKindV1::AppPersonalReceiptRelocation);
            }
            step.json_keys = review.map(Box::new);
            steps.push(step);
            return Ok(relocating);
        }
        if let Some(diagnostic) = inputs
            .manifest
            .find_by_dest(&destination)
            .and_then(|entry| {
                strategy_conflict(
                    entry,
                    &file.install_strategy,
                    &destination,
                    observed.current.as_deref(),
                    review.as_ref().map(|r| &r.adopted),
                )
            })
        {
            steps.push(
                PlanStepV1::new(target, Some(resource), PlanActionV1::Blocked)
                    .with_diagnostic_code(diagnostic),
            );
            return Ok(false);
        }
        if file.generator.is_some()
            && review
                .as_ref()
                .is_some_and(|r| !r.newly_personal.is_empty() || !r.adopted.is_empty())
            && !file.requires_admin
            && observed.entry.is_some_and(|e| {
                e.destination == destination && !e.requires_admin && e.backup.is_none()
            })
        {
            if observed.current.is_some()
                && self
                    .host()
                    .metadata(&destination)
                    .await
                    .map_err(|e| e.into_anyhow("observing JSON ownership destination"))?
                    .kind
                    != FileKind::File
            {
                steps.push(
                    PlanStepV1::new(target, Some(resource), PlanActionV1::Blocked)
                        .with_diagnostic_code("app_json_destination_not_regular"),
                );
                return Ok(false);
            }
            let rollback = crate::action::managed_file_rollback_path(&destination);
            capture_path_state(
                self.host(),
                state,
                format!("update-rollback:{}", observed.source),
                &rollback,
            )
            .await?;
            if inputs.manifest.claims_path(&rollback) || path_exists(self.host(), &rollback).await?
            {
                steps.push(
                    PlanStepV1::new(target, Some(resource), PlanActionV1::Blocked)
                        .with_diagnostic_code("app_update_rollback_occupied"),
                );
                return Ok(false);
            }
            add_app_journal_permissions(self.context(), permissions);
            add_app_update_permissions(self.context(), permissions, &destination, &rollback);
        }
        let target = target.clone();
        let file = &file;
        let mut planning = AppFilePlanning {
            state,
            permissions,
            steps,
        };
        let copy_replaces = inputs
            .manifest
            .find_by_dest(&destination)
            .and_then(|entry| file.copy_replaces_personal_keys(entry, &destination));
        if let Some(generator) = &file.generator {
            let generator = generator.selected(&self.context().env);
            if inputs.request.operation == LifecycleOperation::Install
                && !self.context().env.contains_key(&generator.when_env)
            {
                planning.state.public(
                    format!("app-generator-gate:{}", generator.when_env),
                    "missing",
                )?;
            } else {
                let changed = self
                    .plan_generated_app_file(file, generator, inputs, observed, &mut planning)
                    .await?;
                attach_ownership_review(steps, &target, &resource, review, copy_replaces);
                return Ok(changed);
            }
        }
        let changed = self
            .plan_static_app_file(file, inputs, observed, &mut planning)
            .await?;
        attach_ownership_review(steps, &target, &resource, review, copy_replaces);
        Ok(changed)
    }

    async fn observe_app_file<'a>(
        &self,
        file: &AppFile,
        inputs: &AppFilePlanInputs<'a>,
        state: &mut StateCapture,
    ) -> Result<AppFileAssessment<'a>> {
        let AppFilePlanInputs {
            request,
            category,
            manifest,
            active_sources,
            declared_targets,
            secret_targets,
        } = *inputs;
        let source = file.logical_source(&category.name);
        let destination = self.app_destination(category, file)?;
        if let Some(diagnostic) = manifest.reserved_destination(&destination) {
            return Ok(AppFileAssessment::Stop {
                action: PlanActionV1::Blocked,
                diagnostic,
            });
        }
        let direct = manifest.find_by_dest(&destination);
        let entry = manifest.find_by_source(&source);

        capture_path_state(
            self.host(),
            state,
            format!("resource:{source}"),
            &destination,
        )
        .await?;
        if let Some(entry) = entry.filter(|entry| entry.destination != destination) {
            if request.operation == LifecycleOperation::Install {
                return Ok(AppFileAssessment::Stop {
                    action: PlanActionV1::Blocked,
                    diagnostic: "app_relocation_requires_upgrade",
                });
            }
            if let Some(diagnostic) = entry.removal_conflict() {
                return Ok(AppFileAssessment::Stop {
                    action: PlanActionV1::Blocked,
                    diagnostic,
                });
            }
            capture_path_state(
                self.host(),
                state,
                format!("relocation-source:{source}"),
                &entry.destination,
            )
            .await?;
        }

        let destination_exists = path_exists(self.host(), &destination).await?;
        let backup_action_candidate = request.operation == LifecycleOperation::Install
            && entry.is_none()
            && direct.is_none()
            && destination_exists
            && file.install_strategy == crate::install::AppInstallStrategy::Copy;
        let backup = if backup_action_candidate {
            let metadata = self
                .host()
                .metadata(&destination)
                .await
                .map_err(|error| error.into_anyhow("observing backup-aware App destination"))?;
            if metadata.kind != FileKind::File {
                return Ok(AppFileAssessment::Stop {
                    action: PlanActionV1::Blocked,
                    diagnostic: "app_backup_source_not_regular",
                });
            }
            Some(crate::install::backup_path(&destination))
        } else {
            None
        };
        if let Some(backup) = &backup {
            capture_path_state(self.host(), state, format!("backup:{source}"), backup).await?;
            if secret_targets.contains(&crate::runtime::secret_files::path_key(backup))
                || declared_targets.contains_key(&crate::install::manifest::claim_key(backup))
                || manifest.claims_path(backup)
                || path_exists(self.host(), backup).await?
            {
                return Ok(AppFileAssessment::Stop {
                    action: PlanActionV1::Blocked,
                    diagnostic: "app_backup_occupied",
                });
            }
        }
        let other_owner = direct.filter(|entry| !entry.matches_source(&source));
        let stale_destination_released = if request.operation == LifecycleOperation::Upgrade
            && request.prune_stale
            && let Some(entry) = other_owner.filter(|entry| {
                entry.in_category(request.target.as_deref())
                    && manifest.find_by_source(&entry.source) == Some(*entry)
                    && entry.backup.is_none()
                    && entry.install_strategy == crate::install::AppInstallStrategy::Copy
                    && !active_sources.contains(&entry.logical_source())
            }) {
            read_optional(self.host(), &entry.destination)
                .await?
                .as_deref()
                .is_some_and(|bytes| crate::install::hash_content(bytes) == entry.content_hash)
        } else {
            false
        };
        let destination_owned_by_other = other_owner.is_some() && !stale_destination_released;
        let destination_unowned =
            entry.is_none() && destination_exists && !stale_destination_released;
        let occupied_relocation =
            entry.is_some_and(|entry| entry.destination != destination) && destination_exists;
        let occupied = destination_owned_by_other
            || (destination_unowned && request.operation != LifecycleOperation::Install)
            || occupied_relocation;
        if occupied && !request.force {
            return Ok(AppFileAssessment::Stop {
                action: PlanActionV1::Blocked,
                diagnostic: "app_destination_occupied",
            });
        }

        let current = match entry {
            Some(entry) => read_optional(self.host(), &entry.destination).await?,
            None => read_optional(self.host(), &destination).await?,
        };
        let user_modified = match (entry, current.as_deref()) {
            (Some(entry), Some(_)) if entry.install_strategy.has_only_personal_keys() => false,
            (Some(entry), Some(bytes)) => installed_strategy_hash(&entry.install_strategy, bytes)
                .map(|hash| hash.is_some_and(|hash| hash != entry.content_hash))
                .unwrap_or(true),
            _ => false,
        };
        if user_modified && !request.force {
            return Ok(AppFileAssessment::Stop {
                action: PlanActionV1::Preserve,
                diagnostic: "app_user_modified",
            });
        }

        if matches!(
            request.operation,
            LifecycleOperation::Update | LifecycleOperation::Upgrade
        ) && !request.adopt_json_keys.iter().any(|(target, resource, _)| {
            target == &format!("app/{}", category.name) && Path::new(resource) == file.source_rel
        }) && !entry.is_some_and(|entry| {
            entry.destination != destination
                && entry.install_strategy.has_only_personal_keys()
                && file.declares_only_saved_personal_keys(entry)
        }) && file
            .generator
            .as_ref()
            .is_some_and(|generator| !generator.selected(&self.context().env).auto)
        {
            return Ok(AppFileAssessment::Stop {
                action: PlanActionV1::None,
                diagnostic: "app_manual_refresh_required",
            });
        }
        Ok(AppFileAssessment::Ready(ObservedAppFile {
            source,
            target: format!("app/{}", category.name),
            destination,
            entry,
            current,
            backup,
            occupied,
            user_modified,
        }))
    }
}

fn attach_ownership_review(
    steps: &mut [PlanStepV1],
    target: &str,
    resource: &str,
    review: Option<crate::plan::AppJsonKeysV1>,
    copy_replaces: Option<&BTreeSet<String>>,
) {
    if let Some(step) = steps
        .iter_mut()
        .rev()
        .find(|s| s.target == target && s.resource.as_deref() == Some(resource))
    {
        step.json_keys = review.map(Box::new);
        if matches!(step.action, PlanActionV1::Update | PlanActionV1::Create) {
            step.copy_replaces_personal_keys = copy_replaces.cloned();
        }
    }
}
