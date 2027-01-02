//! App file preflight observes ownership before generated/static planning phases.
use super::*;
mod generated;
mod static_file;

pub(super) const ADMIN_JSON_HANDOFF: &str = "app_admin_json_handoff_unsupported";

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
                if diagnostic == ADMIN_JSON_HANDOFF {
                    permissions.implicit(PermissionV1::Administrator);
                }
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
        let receipt_step = |permissions: &mut PermissionAccumulator, kind| {
            add_shine_receipt_permission(
                self.context(),
                permissions,
                "app-manifest.toml",
                inputs.request.operation,
            );
            PlanStepV1::new(target, Some(resource.clone()), PlanActionV1::Update).with_kind(kind)
        };
        // Moving personal ownership or retiring the last key at a missing path
        // changes the receipt without requesting a category reload.
        if let Some(entry) = observed.entry
            && file.has_unchanged_personal_ownership(entry)
        {
            let mut step = if entry.destination == destination {
                PlanStepV1::new(target, Some(resource.clone()), PlanActionV1::None)
            } else {
                receipt_step(permissions, PlanStepKindV1::AppPersonalReceiptRelocation)
            };
            step.json_keys = review.map(Box::new);
            steps.push(step);
            return Ok(false);
        }
        if inputs.request.operation == LifecycleOperation::Upgrade
            && file.install_strategy.has_only_personal_keys()
            && observed.current.is_none()
            && observed.entry.is_some_and(|e| e.destination == destination)
        {
            let mut step = receipt_step(permissions, PlanStepKindV1::AppPersonalReceiptUpdate);
            step.json_keys = review.map(Box::new);
            steps.push(step);
            return Ok(false);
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
        let generator = file
            .generator
            .as_ref()
            .map(|g| g.selected(&self.context().env));
        let upgrading = inputs.request.operation == LifecycleOperation::Upgrade;
        let installing = inputs.request.operation == LifecycleOperation::Install;
        let generated_creation =
            (installing || upgrading) && generator.is_some() && observed.entry.is_none();
        let capture_inputs = |state: &mut StateCapture, permissions: &mut PermissionAccumulator| {
            capture_declared_env_inputs(
                self.context(),
                &inputs.request.input_versions,
                inputs.category.permissions.as_ref(),
                state,
                permissions,
            )
        };
        let missing_gate = generator
            .filter(|g| (installing || upgrading) && !self.context().env.contains_key(&g.when_env));
        if let Some(g) = missing_gate {
            state.public(format!("app-generator-gate:{}", g.when_env), "missing")?;
            if upgrading
                && g.auto
                && let Some(entry) = observed.entry
                && !review
                    .as_ref()
                    .is_some_and(|r| r.uses_static_fallback(entry))
            {
                let current = entry.requires_admin == file.requires_admin
                    && matches!(
                        self.static_app_file_action(&file, &inputs, &observed),
                        Ok((PlanActionV1::None, _))
                    );
                let mut step = if current {
                    if !file.transforms.is_empty() {
                        capture_inputs(state, permissions)?;
                    }
                    PlanStepV1::new(target, Some(resource), PlanActionV1::None)
                } else {
                    let declaration = inputs.category.permissions.as_ref();
                    if declaration_sensitivity(declaration).get(&g.when_env)
                        == Some(&EnvironmentSensitivityV1::Secret)
                    {
                        capture_env_identity(
                            self.context(),
                            &inputs.request.input_versions,
                            &g.when_env,
                            Some(EnvironmentSensitivityV1::Secret),
                            state,
                            permissions,
                        )?;
                    }
                    let step = if review
                        .as_ref()
                        .is_some_and(|r| !r.newly_personal.is_empty())
                    {
                        // Remember the exceptions even though the generated bytes stay put.
                        receipt_step(permissions, PlanStepKindV1::AppPersonalReceiptUpdate)
                    } else {
                        PlanStepV1::new(target, Some(resource), PlanActionV1::Preserve)
                    };
                    step.with_diagnostic_code("app_generator_trigger_missing")
                };
                step.json_keys = review.map(Box::new);
                steps.push(step);
                return Ok(false);
            }
        }
        let existing = observed.entry.filter(|e| e.destination == destination);
        let missing = existing.is_some() && observed.current.is_none();
        let switching = existing.is_some_and(|entry| {
            entry.install_strategy.is_copy() != file.install_strategy.is_copy()
        });
        // Check only the actual merge input, never a donor or a deferred generator.
        let conflict = if missing && installing && file.install_strategy.has_only_personal_keys() {
            Some("app_personal_receipt_requires_upgrade")
        } else if (upgrading || installing)
            && let Some(code) =
                existing.and_then(|e| file.privilege_conflict(e, observed.current.as_deref()))
        {
            Some(code)
        } else if (installing && observed.entry.is_none() || switching)
            && !file.install_strategy.is_copy()
            && observed.current.as_deref().is_some_and(|bytes| {
                installed_strategy_hash(&file.install_strategy, bytes).is_err()
            })
        {
            Some("app_json_destination_invalid")
        } else {
            None
        };
        if let Some(code) = conflict {
            steps.push(
                PlanStepV1::new(target, Some(resource), PlanActionV1::Blocked)
                    .with_diagnostic_code(code),
            );
            return Ok(false);
        }
        let active = generator.filter(|_| missing_gate.is_none());
        let static_action = if active.is_none() {
            let (action, hash) = self.static_app_file_action(&file, &inputs, &observed)?;
            if !file.transforms.is_empty() && !file.install_strategy.has_only_personal_keys() {
                capture_inputs(state, permissions)?;
            }
            // No resource write or reload is approved for an already matching JSON subset.
            if (installing || upgrading)
                && !inputs.request.force
                && existing.is_some_and(|e| file.can_reduce_ownership_without_write(e))
                && let Some(bytes) = observed.current.as_deref()
                && installed_strategy_hash(&file.install_strategy, bytes)? == Some(hash)
            {
                let mut step = receipt_step(permissions, PlanStepKindV1::AppMatchingReceiptUpdate);
                step.json_keys = review.map(Box::new);
                steps.push(step);
                return Ok(false);
            }
            Some((action, hash))
        } else {
            None
        };
        let journaled_update = (upgrading || (installing && (missing || generator.is_some())))
            && existing.is_some_and(|entry| {
                entry.requires_admin == file.requires_admin
                    && entry.install_strategy.is_copy() == file.install_strategy.is_copy()
                    && (file.install_strategy.is_copy()
                        || (!file.requires_admin && entry.backup.is_none()))
            });
        let recreation = (journaled_update || switching) && missing;
        let generated_update = journaled_update
            && generator.is_some()
            && !matches!(static_action, Some((PlanActionV1::None, _)));
        let generated_adoption = file.generator.is_some()
            && review
                .as_ref()
                .is_some_and(|r| !r.newly_personal.is_empty() || !r.adopted.is_empty())
            && existing.is_some_and(|e| !e.requires_admin && e.backup.is_none());
        if (generated_creation || recreation) && (switching || file.install_strategy.is_copy()) {
            add_app_journal_permissions(self.context(), permissions);
        } else if switching
            || generated_update
            || ((generated_creation || generated_adoption) && !file.requires_admin)
        {
            if !file.install_strategy.is_copy()
                && observed.current.is_some()
                && !self.regular_app_json_destination(&destination).await?
            {
                steps.push(
                    PlanStepV1::new(target, Some(resource), PlanActionV1::Blocked)
                        .with_diagnostic_code("app_json_destination_not_regular"),
                );
                return Ok(false);
            }
            if !self
                .plan_app_update_rollback(
                    inputs.manifest,
                    &observed.source,
                    &destination,
                    state,
                    permissions,
                )
                .await?
            {
                steps.push(
                    PlanStepV1::new(target, Some(resource), PlanActionV1::Blocked)
                        .with_diagnostic_code("app_update_rollback_occupied"),
                );
                return Ok(false);
            }
        }
        let update_kind = if recreation {
            Some(PlanStepKindV1::AppFileRecreation)
        } else if generated_update {
            Some(PlanStepKindV1::AppGeneratedFileUpdate)
        } else {
            None
        };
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
        let changed = if let Some(generator) = active {
            self.plan_generated_app_file(file, generator, inputs, observed, &mut planning)
                .await?
        } else {
            let action = static_action.context("missing static App action")?;
            self.plan_static_app_file(file, inputs, observed, action, &mut planning)
                .await?
        };
        attach_ownership_review(
            steps,
            &target,
            &resource,
            review,
            copy_replaces,
            update_kind,
        );
        Ok(changed)
    }

    async fn regular_app_json_destination(&self, destination: &Path) -> Result<bool> {
        let metadata = self
            .host()
            .metadata(destination)
            .await
            .map_err(|e| e.into_anyhow("observing managed JSON destination"))?;
        Ok(metadata.kind == FileKind::File)
    }

    async fn plan_app_update_rollback(
        &self,
        manifest: &AppManifest,
        source: &str,
        destination: &Path,
        state: &mut StateCapture,
        permissions: &mut PermissionAccumulator,
    ) -> Result<bool> {
        let rollback = managed_file_rollback_path(destination);
        capture_path_state(
            self.host(),
            state,
            format!("update-rollback:{source}"),
            &rollback,
        )
        .await?;
        if manifest.claims_path(&rollback) || path_exists(self.host(), &rollback).await? {
            return Ok(false);
        }
        add_app_journal_permissions(self.context(), permissions);
        add_app_update_permissions(self.context(), permissions, destination, &rollback);
        Ok(true)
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
        if let Some(diagnostic) = manifest.reserved_destination(&destination).or_else(|| {
            (matches!(
                request.operation,
                LifecycleOperation::Upgrade | LifecycleOperation::Install
            ) && manifest.has_multiple_receipts(&destination))
            .then_some("app_destination_occupied")
        }) {
            return Ok(AppFileAssessment::Stop {
                action: PlanActionV1::Blocked,
                diagnostic,
            });
        }
        let direct = manifest.find_by_dest(&destination);
        let entry = manifest.find_by_source(&source);

        let metadata = capture_path_state_checked(
            self.host(),
            state,
            format!("resource:{source}"),
            &destination,
            |_| Ok(()),
        )
        .await?;
        // The resource namespace is also retained for revalidation under the admin lock.
        if file.requires_admin
            && let Some(access) = metadata.as_ref().and_then(|m| m.restricted_app_access())
        {
            state.public(format!("resource:group:{source}"), access)?;
        }
        let kind = metadata.map(|m| m.kind);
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

        let manual = file
            .generator
            .as_ref()
            .is_some_and(|generator| !generator.selected(&self.context().env).auto);
        let destination_exists = kind.is_some();
        let adopting = request.adopt_json_keys.iter().any(|(target, resource, _)| {
            target == &format!("app/{}", category.name) && Path::new(resource) == file.source_rel
        });
        let installing = request.operation == LifecycleOperation::Install;
        let backup = (installing
            && entry.is_none()
            && direct.is_none()
            && destination_exists
            && file.install_strategy.is_copy())
        .then(|| crate::install::backup_path(&destination));
        let writes_here = installing
            || entry.is_some_and(|e| {
                e.destination == destination
                    && (file.is_static_copy()
                        || (request.operation == LifecycleOperation::Upgrade
                            && (!manual || adopting)))
            });
        if kind.is_some_and(|kind| kind != FileKind::File)
            && writes_here
            && (adopting || !entry.is_some_and(|e| file.only_saved_personal_keys(e)))
        {
            return Ok(AppFileAssessment::Stop {
                action: PlanActionV1::Blocked,
                diagnostic: if backup.is_some() {
                    "app_backup_source_not_regular"
                } else {
                    file.install_strategy.non_regular_diagnostic()
                },
            });
        }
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
            && !manual
            && let Some(entry) = other_owner.filter(|entry| {
                request.selects_entry(entry)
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
        // The JSON journal cannot represent an administrator-owned receipt.
        if stale_destination_released && file.requires_admin && !file.install_strategy.is_copy() {
            return Ok(AppFileAssessment::Stop {
                action: PlanActionV1::Blocked,
                diagnostic: ADMIN_JSON_HANDOFF,
            });
        }
        let destination_unowned =
            entry.is_none() && destination_exists && !stale_destination_released;
        let occupied_relocation =
            super::super::app_change::occupied_relocation(entry, &destination, destination_exists);
        let occupied = destination_owned_by_other
            || (destination_unowned && request.operation != LifecycleOperation::Install)
            || occupied_relocation;
        if destination_owned_by_other || (occupied && !request.force) {
            return Ok(AppFileAssessment::Stop {
                action: PlanActionV1::Blocked,
                diagnostic: "app_destination_occupied",
            });
        }

        let current = match entry {
            Some(entry) => read_optional(self.host(), &entry.destination).await?,
            // The donor's Copy bytes are not the recipient's JSON document.
            None if stale_destination_released => None,
            None => read_optional(self.host(), &destination).await?,
        };
        let user_modified =
            super::super::app_change::app_file_modified(entry, current.as_deref(), &destination);
        if user_modified && !request.force {
            return Ok(AppFileAssessment::Stop {
                action: PlanActionV1::Preserve,
                diagnostic: "app_user_modified",
            });
        }

        if matches!(
            request.operation,
            LifecycleOperation::Update | LifecycleOperation::Upgrade
        ) && !adopting
            && !entry.is_some_and(|entry| {
                if entry.destination != destination {
                    file.only_saved_personal_keys(entry)
                } else {
                    request.operation == LifecycleOperation::Upgrade
                        && !destination_exists
                        && file.declares_only_saved_personal_keys(entry)
                }
            })
            && manual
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
    update_kind: Option<PlanStepKindV1>,
) {
    if let Some(step) = steps
        .iter_mut()
        .rev()
        .find(|s| s.target == target && s.resource.as_deref() == Some(resource))
    {
        step.json_keys = review.map(Box::new);
        if step.action == PlanActionV1::Update && step.kind.is_none() {
            step.kind = update_kind;
        }
        if matches!(step.action, PlanActionV1::Update | PlanActionV1::Create) {
            step.copy_replaces_personal_keys = copy_replaces.cloned();
        }
    }
}
