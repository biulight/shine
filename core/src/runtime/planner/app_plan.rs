//! App plan.

use super::*;

impl<H: FileSystemObservationHost> CoreRuntime<H> {
    async fn app_file_conflict(
        &self,
        request: &AppPlanRequest,
        sources: &AppPlanSources<'_>,
    ) -> Result<Option<PlanStepV1>> {
        use crate::runtime::file_claims::{AppClaim, AppPathClaims, app_managed_paths};
        let foreign = self.foreign_claims_for_app().await?;
        let mut claims = AppPathClaims::recorded(sources.manifest);
        for entry in &sources.secrets.entries {
            for path in AppClaim::secret_paths(&entry.target) {
                claims.record(path);
            }
        }
        let mut conflict = async |category: &str,
                                  resource: &str,
                                  paths: Vec<AppClaim>|
               -> Result<Option<PlanStepV1>> {
            let diagnostic = if let Some(reason) = foreign.conflict(self.host(), &paths).await? {
                reason
            } else if let Some(code) = claims.conflict(self.host(), &paths).await? {
                code
            } else {
                return Ok(None);
            };
            Ok(Some(
                PlanStepV1::new(
                    format!("app/{category}"),
                    Some(resource),
                    PlanActionV1::Blocked,
                )
                .with_diagnostic_code(diagnostic),
            ))
        };
        for entry in sources
            .manifest
            .entries
            .iter()
            .filter(|e| e.in_category(request.target.as_deref()))
        {
            let (category, resource) =
                app_source_parts(&entry.source).unwrap_or(("unknown", "file"));
            if let Some(step) = conflict(
                category,
                resource,
                app_managed_paths(&entry.destination, entry.backup.as_deref()),
            )
            .await?
            {
                return Ok(Some(step));
            }
        }
        for entry in sources
            .secrets
            .entries
            .iter()
            .filter(|e| request.target.as_ref().is_none_or(|t| t == &e.category))
        {
            if let Some(step) = conflict(
                &entry.category,
                "secret-file",
                AppClaim::secret_paths(&entry.target),
            )
            .await?
            {
                return Ok(Some(step));
            }
        }
        for category in sources.categories {
            for file in &category.files {
                let dest = self.app_destination(category, file)?;
                let creates_backup = request.operation == LifecycleOperation::Install
                    && file.install_strategy.is_copy()
                    && sources.manifest.find_by_dest(&dest).is_none()
                    && path_exists(self.host(), &dest).await?;
                let backup = creates_backup.then(|| crate::install::backup_path(&dest));
                if let Some(step) = conflict(
                    &category.name,
                    &file.source_rel.to_string_lossy(),
                    app_managed_paths(&dest, backup.as_deref()),
                )
                .await?
                {
                    return Ok(Some(step));
                }
            }
            for file in &category.secret_files {
                let dest = self.secret_destination(category, &file.target)?;
                if let Some(step) =
                    conflict(&category.name, "secret-file", AppClaim::secret_paths(&dest)).await?
                {
                    return Ok(Some(step));
                }
            }
        }
        Ok(None)
    }

    pub(super) async fn capture_app_journals(&self, state: &mut StateCapture) -> Result<bool> {
        let ordinary = self.app_operation_journal_bytes().await?;
        let private = self.secret_journal().await?;
        state.bytes("journal:app-operation", ordinary.as_deref())?;
        state.bytes("secret-journal", private.as_deref().map(Vec::as_slice))?;
        Ok(ordinary.is_some() || private.is_some())
    }

    pub async fn plan_apps(&self, request: AppPlanRequest) -> Result<PlanV1> {
        let initial = self.plan_apps_prepared(request.clone()).await?;
        if self.prepare_code_analysis(&initial.code_analysis).await? {
            self.plan_apps_prepared(request).await
        } else {
            Ok(initial)
        }
    }

    pub(in crate::runtime) async fn plan_apps_prepared(
        &self,
        request: AppPlanRequest,
    ) -> Result<PlanV1> {
        Ok(self.plan_apps_with_scope(request).await?.plan)
    }

    pub(super) async fn plan_apps_with_scope(
        &self,
        request: AppPlanRequest,
    ) -> Result<PreparedAppPlan> {
        validate_app_request(&request)?;

        let mut categories = if request.operation == LifecycleOperation::Uninstall {
            Vec::new()
        } else {
            let categories = self.app_categories(request.target.as_deref())?;
            if request.target.is_some() && categories.is_empty() {
                bail!(
                    "app preset category not found: {}",
                    request.target.as_deref().unwrap_or_default()
                );
            }
            categories
        };
        let mut state = StateCapture::new("app", request.operation)?;
        capture_request_mode(
            &mut state,
            request.target.as_deref(),
            request.force,
            request.purge,
            request.prune_stale,
        )?;
        capture_context(&mut state, self.context())?;
        let interrupted_operation = self.capture_app_journals(&mut state).await?;
        let (manifest, manifest_bytes) =
            load_app_manifest(self.host(), &self.context().shine_dir).await?;
        capture_manifest_selection(
            &mut state,
            "manifest:app",
            manifest_bytes.is_some(),
            manifest.schema_version,
            &manifest
                .entries
                .iter()
                .filter(|entry| {
                    request.target.as_ref().is_none_or(|target| {
                        app_source_parts(&entry.source)
                            .is_some_and(|(category, _)| category == target)
                    })
                })
                .collect::<Vec<_>>(),
        )?;
        let mut permissions = PermissionAccumulator::default();
        let mut steps = Vec::new();

        for entry in manifest
            .entries
            .iter()
            .filter(|entry| entry.in_category(request.target.as_deref()))
        {
            let removal_conflict = (request.operation == LifecycleOperation::Uninstall)
                .then(|| entry.removal_conflict())
                .flatten();
            if let Some(diagnostic) = manifest.receipt_conflict(entry).or(removal_conflict) {
                steps.push(
                    PlanStepV1::new(
                        format!(
                            "app/{}",
                            app_source_parts(&entry.source)
                                .map_or("unknown", |(category, _)| category)
                        ),
                        Some(entry.source.clone()),
                        PlanActionV1::Blocked,
                    )
                    .with_diagnostic_code(diagnostic),
                );
            }
        }

        let secrets = self.observed_secret_store().await?;
        let mut installed_categories = manifest.installed_categories(&secrets);
        if let Some(target) = &request.target {
            installed_categories.retain(|name| name == target);
        }
        if request.operation == LifecycleOperation::Upgrade {
            categories.retain(|category| installed_categories.contains(&category.name));
        }
        let sources = AppPlanSources {
            categories: &categories,
            manifest: &manifest,
            secrets: &secrets,
        };
        if let Some(step) = self.app_file_conflict(&request, &sources).await? {
            steps.push(step);
            return Ok(PreparedAppPlan {
                plan: finish_plan(self, request.operation, state, permissions, steps)?,
                installed_categories,
            });
        }
        let remaining_secrets = self
            .plan_app_secrets(&request, &sources, &mut state, &mut permissions, &mut steps)
            .await?;

        if interrupted_operation {
            steps.push(
                PlanStepV1::new(
                    request
                        .target
                        .as_ref()
                        .map(|category| format!("app/{category}"))
                        .unwrap_or_else(|| "app".to_string()),
                    Some("operation-journal"),
                    PlanActionV1::Blocked,
                )
                .with_diagnostic_code("app_recovery_required"),
            );
            return Ok(PreparedAppPlan {
                plan: finish_plan(self, request.operation, state, permissions, steps)?,
                installed_categories,
            });
        }

        if request.operation == LifecycleOperation::Uninstall {
            let removed_entries = self
                .plan_app_uninstall(
                    &request,
                    &manifest,
                    &mut state,
                    &mut permissions,
                    &mut steps,
                )
                .await?;
            if request.purge
                && manifest_bytes.is_some()
                && remaining_secrets == 0
                && removed_entries == manifest.effective_entries(None).len()
            {
                add_shine_receipt_permission(
                    self.context(),
                    &mut permissions,
                    "app-manifest.toml",
                    request.operation,
                );
                steps.push(PlanStepV1::new(
                    "app",
                    Some("app-manifest.toml"),
                    PlanActionV1::Remove,
                ));
            }
        } else {
            self.plan_app_convergence(&request, &sources, &mut state, &mut permissions, &mut steps)
                .await?;
        }

        for (target, resource, key) in &request.adopt_json_keys {
            // A retried category upgrade may already have committed this particular file.
            let declared = categories
                .iter()
                .find(|category| Some(category.name.as_str()) == target.strip_prefix("app/"))
                .and_then(|category| {
                    category
                        .files
                        .iter()
                        .find(|file| file.source_rel == Path::new(resource))
                });
            let source = format!("{target}/{resource}");
            let already_managed = declared
                .is_some_and(|file| file.install_strategy.owns_json_key(key))
                && manifest
                    .find_by_source(&source)
                    .is_some_and(|entry| entry.install_strategy.owns_json_key(key));
            if !already_managed
                && !steps.iter().any(|s| {
                    s.target == *target
                        && s.resource.as_ref() == Some(resource)
                        && s.action == PlanActionV1::Update
                        && s.json_keys
                            .as_ref()
                            .is_some_and(|r| r.adopted.contains(key))
                })
            {
                bail!("selected JSON setting is not available for adoption in this plan");
            }
        }
        Ok(PreparedAppPlan {
            plan: finish_plan(self, request.operation, state, permissions, steps)?,
            installed_categories,
        })
    }
}

impl<H: FileSystemObservationHost> CoreRuntime<H> {
    pub(super) async fn plan_app_cache_convergence(
        &self,
        request: &AppPlanRequest,
        category: &AppCategory,
        state: &mut StateCapture,
        permissions: &mut PermissionAccumulator,
        steps: &mut Vec<PlanStepV1>,
    ) -> Result<()> {
        let prefix = format!("app/{}/", category.name);
        let overwrite = request.operation == LifecycleOperation::Upgrade || request.force;
        for (logical, desired) in self
            .presets()
            .iter_files()
            .filter(|(logical, _)| logical.starts_with(&prefix))
        {
            let destination = self.context().presets_dir.join(logical);
            capture_path_state(self.host(), state, format!("cache:{logical}"), &destination)
                .await?;
            let current = read_optional(self.host(), &destination).await?;
            let action = match current {
                None => PlanActionV1::Create,
                Some(current) if overwrite && current.as_slice() != desired.as_slice() => {
                    PlanActionV1::Update
                }
                Some(_) => PlanActionV1::None,
            };
            if matches!(action, PlanActionV1::Create | PlanActionV1::Update) {
                permissions.implicit_for(
                    PermissionV1::Filesystem {
                        access: FilesystemAccessV1::Write,
                        path: review_path(self.context(), &destination),
                    },
                    FilesystemPurposeV1::Maintenance,
                    format!("app/{}", category.name),
                );
            }
            steps.push(PlanStepV1::new(
                format!("app/{}", category.name),
                Some(format!(
                    "preset-cache:{}",
                    logical.trim_start_matches(&prefix)
                )),
                action,
            ));
        }
        Ok(())
    }
}

impl<H: FileSystemObservationHost> CoreRuntime<H> {
    pub(super) async fn plan_app_uninstall(
        &self,
        request: &AppPlanRequest,
        manifest: &AppManifest,
        state: &mut StateCapture,
        permissions: &mut PermissionAccumulator,
        steps: &mut Vec<PlanStepV1>,
    ) -> Result<usize> {
        let entries = manifest.effective_entries(request.target.as_deref());
        let receipt_categories = entries
            .iter()
            .filter_map(|entry| {
                app_source_parts(&entry.source).map(|(category, _)| category.to_string())
            })
            .collect::<BTreeSet<_>>();
        // A targeted retry with no ordinary receipts only reconciles shared
        // installation state; the executor skips teardown and cache removal.
        if request.target.is_some() && receipt_categories.is_empty() {
            return Ok(0);
        }
        for category_name in &receipt_categories {
            let Some(category) = self.parse_app_category(category_name)? else {
                continue;
            };
            if let Some((artifact, teardown)) = category.artifact.as_ref().and_then(|artifact| {
                artifact
                    .teardown
                    .as_deref()
                    .map(|teardown| (artifact, teardown))
            }) {
                state.analysis(self.app_analysis_binding(
                    &category,
                    "artifact",
                    Some(teardown),
                    artifact.runtime,
                    &artifact.env,
                )?);
                let blocked = app_code_blocked(self, &category, Path::new(teardown))?;
                if blocked {
                    steps.push(
                        PlanStepV1::new(
                            format!("app/{category_name}"),
                            Some("artifact:teardown"),
                            PlanActionV1::Preserve,
                        )
                        .with_diagnostic_code("app_artifact_teardown_skipped"),
                    );
                } else {
                    permissions.declaration(
                        category.permissions.as_ref(),
                        "app_artifact_permission_declaration_missing",
                    );
                    capture_app_artifact_inputs(
                        self.context(),
                        &request.input_versions,
                        category.permissions.as_ref(),
                        artifact,
                        state,
                        permissions,
                    )?;
                    let snapshot_cleanup = add_app_artifact_permissions(
                        self,
                        &category,
                        teardown,
                        artifact.runtime,
                        state,
                        permissions,
                        steps,
                    )
                    .await?;
                    steps.push(
                        PlanStepV1::new(
                            format!("app/{category_name}"),
                            Some("artifact:teardown"),
                            PlanActionV1::Execute,
                        )
                        .with_diagnostic_code("app_artifact_execution"),
                    );
                    steps.push(snapshot_cleanup);
                }
            }
        }
        let mut changed_categories = BTreeSet::new();
        let mut removed_entries = 0;
        for entry in entries {
            let (category, resource) =
                app_source_parts(&entry.source).unwrap_or(("unknown", "unknown"));
            capture_path_state(
                self.host(),
                state,
                format!("resource:{}", entry.source),
                &entry.destination,
            )
            .await?;
            if let Some(backup) = &entry.backup {
                capture_path_state(
                    self.host(),
                    state,
                    format!("backup:{}", entry.source),
                    backup,
                )
                .await?;
            }
            if entry.install_strategy.is_copy()
                && let Some(code) =
                    crate::install::file_ops::backup_restore_conflict(self.host(), entry).await?
            {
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
            let hash = match current.as_deref() {
                Some(bytes) => installed_strategy_hash(&entry.install_strategy, bytes),
                None => Ok(None),
            };
            let modified = match &hash {
                Ok(value) => value.is_some_and(|value| value != entry.content_hash),
                Err(_) => true,
            };
            let action = if modified && !request.force {
                PlanActionV1::Preserve
            } else {
                PlanActionV1::Remove
            };
            if action == PlanActionV1::Remove && current.is_some() {
                add_app_entry_permissions(self.context(), permissions, entry, request.operation);
            }
            let typed_removal_candidate = self
                .matches_static_removal_declaration(category, entry)?
                && matches!(hash, Ok(Some(value)) if value == entry.content_hash || request.force);
            let remove_rollback = if action == PlanActionV1::Remove && typed_removal_candidate {
                let metadata = self
                    .host()
                    .metadata(&entry.destination)
                    .await
                    .map_err(|error| {
                        error.into_anyhow("observing managed App removal destination")
                    })?;
                (metadata.kind == FileKind::File
                    && entry.backup.as_ref().is_none_or(|backup| {
                        *backup == crate::install::backup_path(&entry.destination)
                    }))
                .then(|| crate::action::managed_file_rollback_path(&entry.destination))
            } else {
                None
            };
            if let Some(rollback) = &remove_rollback {
                capture_path_state(
                    self.host(),
                    state,
                    format!("remove-rollback:{}", entry.source),
                    rollback,
                )
                .await?;
                if manifest.claims_path(rollback) || path_exists(self.host(), rollback).await? {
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
                    rollback,
                );
            }
            if action == PlanActionV1::Remove
                && matches!(hash, Ok(Some(_)))
                && matches!(
                    entry.install_strategy,
                    crate::install::AppInstallStrategy::JsonMerge { .. }
                )
            {
                permissions.implicit(PermissionV1::Filesystem {
                    access: FilesystemAccessV1::Write,
                    path: review_path(self.context(), &entry.destination),
                });
            }
            let mut step = PlanStepV1::new(format!("app/{category}"), Some(resource), action);
            if modified && request.force && action == PlanActionV1::Remove {
                step = step.with_kind(PlanStepKindV1::AppForcedRemoval);
            }
            if modified {
                step = step.with_diagnostic_code(if request.force {
                    "app_user_modification_override"
                } else {
                    "app_user_modified"
                });
            }
            if action == PlanActionV1::Remove {
                // Force can request removal, but an unreadable JSON document still retains its receipt.
                if hash.is_ok() {
                    removed_entries += 1;
                }
                changed_categories.insert(category.to_string());
            }
            steps.push(step);
        }
        if !changed_categories.is_empty() {
            add_shine_receipt_permission(
                self.context(),
                permissions,
                "app-manifest.toml",
                request.operation,
            );
        }
        if self.context().is_external_presets {
            if request.purge {
                steps.push(
                    PlanStepV1::new(
                        request
                            .target
                            .as_ref()
                            .map(|category| format!("app/{category}"))
                            .unwrap_or_else(|| "app".to_string()),
                        Some("preset-cache"),
                        PlanActionV1::Preserve,
                    )
                    .with_diagnostic_code("app_external_preset_cache_preserved"),
                );
            }
        } else {
            let cache_targets = if request.purge && request.target.is_none() {
                vec!["app".to_string()]
            } else if let Some(category) = &request.target {
                vec![format!("app/{category}")]
            } else {
                receipt_categories
                    .into_iter()
                    .map(|category| format!("app/{category}"))
                    .collect()
            };
            let foreign = self.foreign_claims_for_app().await?;
            for target in cache_targets {
                let root = self.context().presets_dir.join(&target);
                let files = self
                    .presets()
                    .iter_files()
                    .map(|(logical, _)| self.context().presets_dir.join(logical))
                    .filter(|file| file.starts_with(&root))
                    .collect::<Vec<_>>();
                if let Some(reason) = foreign
                    .cache_removal_conflict(self.host(), &root, request.purge, &files)
                    .await?
                {
                    steps.push(
                        PlanStepV1::new(target, Some("preset-cache"), PlanActionV1::Blocked)
                            .with_diagnostic_code(reason),
                    );
                    continue;
                }
                let exists = path_exists(self.host(), &root).await?;
                capture_tree_state(self.host(), state, format!("cache:{target}"), &root).await?;
                if exists {
                    permissions.implicit(PermissionV1::Filesystem {
                        access: FilesystemAccessV1::Remove,
                        path: review_path(self.context(), &root),
                    });
                }
                steps.push(
                    PlanStepV1::new(
                        target,
                        Some("preset-cache"),
                        if exists {
                            PlanActionV1::Remove
                        } else {
                            PlanActionV1::None
                        },
                    )
                    .with_diagnostic_code(if request.purge {
                        "app_preset_cache_purge"
                    } else {
                        "app_preset_cache_remove"
                    }),
                );
            }
        }
        Ok(removed_entries)
    }
}
