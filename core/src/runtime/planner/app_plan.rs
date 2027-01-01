//! App plan.

use super::*;
use crate::runtime::app::cache::CacheClaims;
use crate::runtime::file_claims::AppPathClaims;

impl AppPlanRequest {
    pub(in crate::runtime) fn selects_category(&self, name: &str) -> bool {
        self.target.as_deref().is_none_or(|target| target == name)
            && self
                .input_versions
                .app_upgrade
                .as_ref()
                .is_none_or(|scope| scope.categories.contains(name))
    }

    pub(super) fn selects_entry(&self, entry: &AppEntry) -> bool {
        app_source_parts(&entry.source).map_or(
            self.target.is_none() && self.input_versions.app_upgrade.is_none(),
            |(name, _)| self.selects_category(name),
        )
    }
}

impl<H: FileSystemObservationHost> CoreRuntime<H> {
    /// Classify once from the full observation. A filtered request still needs its own
    /// fresh review and approval, and can never authorize an omitted owner.
    pub async fn preview_app_upgrade(
        &self,
        request: &AppPlanRequest,
    ) -> Result<(PlanV1, Option<AppPlanRequest>, Vec<String>)> {
        anyhow::ensure!(
            request.operation == LifecycleOperation::Upgrade,
            "expected an App upgrade"
        );
        let PreparedAppPlan {
            plan,
            installed_categories,
            deferred,
            ..
        } = self.review_app_plan(request.clone()).await?;
        // Only selection may defer an unsupported admin transfer. The full Plan
        // stays blocked and the remaining categories require a fresh Plan.
        if !plan.requirements_satisfied()
            || plan.steps.iter().any(|step| {
                step.action == PlanActionV1::Blocked
                    && step.diagnostic_codes != [app_file_plan::ADMIN_JSON_HANDOFF]
            })
            || !plan
                .permissions
                .required
                .contains(&PermissionV1::Administrator)
        {
            return Ok((plan, Some(request.clone()), Vec::new()));
        }
        if let Some(id) = &request.target {
            return Ok((plan, None, vec![id.clone()]));
        }
        let deferred = deferred.filter(|ids| !ids.is_empty() && ids.is_subset(&installed_categories))
            .context("Cannot determine installed App categories for --skip-admin. Check the App manifest.")?;
        let selected = if installed_categories == deferred {
            None
        } else {
            Some(self.installed_app_upgrade(
                request,
                installed_categories.difference(&deferred).cloned(),
            )?)
        };
        Ok((plan, selected, deferred.into_iter().collect()))
    }

    /// Review the unprivileged part of an installed batch as one App upgrade.
    pub fn installed_app_upgrade(
        &self,
        batch: &AppPlanRequest,
        categories: impl IntoIterator<Item = String>,
    ) -> Result<AppPlanRequest> {
        let categories: BTreeSet<_> = categories.into_iter().collect();
        anyhow::ensure!(
            batch.operation == LifecycleOperation::Upgrade
                && batch.target.is_none()
                && batch.input_versions.app_upgrade.is_none()
                && !categories.is_empty()
                && categories
                    .iter()
                    .all(|c| crate::install::manifest::valid_receipt_segment(c)),
            "expected installed categories in an untargeted App upgrade"
        );
        let mut request = batch.clone();
        request.input_versions.app_upgrade = Some(AppUpgradeSelection {
            categories,
            preset: self.presets().lifecycle_digest_v1()?,
            platform: self.context().platform,
        });
        Ok(request)
    }

    /// Resolve declarations from the same snapshot and scope used to review this request.
    pub fn app_plan_categories(&self, request: &AppPlanRequest) -> Result<Vec<AppCategory>> {
        if let Some(scope) = &request.input_versions.app_upgrade {
            anyhow::ensure!(
                request.operation == LifecycleOperation::Upgrade
                    && request.target.is_none()
                    && scope.preset == self.presets().lifecycle_digest_v1()?
                    && scope.platform == self.context().platform,
                "App source changed during upgrade selection. Review the upgrade again."
            );
            return scope
                .categories
                .iter()
                .filter_map(|id| self.parse_app_category(id).transpose())
                .collect();
        }
        if request.operation == LifecycleOperation::Uninstall {
            return Ok(Vec::new());
        }
        let categories = self.app_categories(request.target.as_deref())?;
        if let Some(id) = &request.target
            && categories.is_empty()
        {
            bail!("app preset category not found: {id}");
        }
        Ok(categories)
    }

    async fn app_file_conflict(
        &self,
        request: &AppPlanRequest,
        sources: &AppPlanSources<'_>,
        cache: &mut CacheClaims,
    ) -> Result<Option<PlanStepV1>> {
        use crate::runtime::file_claims::{AppClaim, app_managed_paths};
        let CacheClaims {
            foreign,
            own: claims,
            ..
        } = cache;
        for entry in &sources.secrets.entries {
            for path in AppClaim::secret_paths(&entry.target) {
                claims.record(path);
            }
        }
        let mut files = (request.operation != LifecycleOperation::Uninstall).then(BTreeSet::new);
        let mut conflict = async |category: &str,
                                  resource: &str,
                                  paths: Vec<AppClaim>|
               -> Result<Option<PlanStepV1>> {
            let blocked = |code| {
                PlanStepV1::new(
                    format!("app/{category}"),
                    Some(resource),
                    PlanActionV1::Blocked,
                )
                .with_diagnostic_code(code)
            };
            for claim in &paths {
                let path = claim.as_ref();
                let physical = crate::runtime::file_claims::claim_key(self.host(), path).await?;
                if let Some(code) = foreign
                    .conflict_key(
                        self.host(),
                        path,
                        &physical,
                        "app_sys_file_ownership_conflict",
                    )
                    .await?
                {
                    return Ok(Some(blocked(code)));
                }
                if let Some(files) = &mut files {
                    // An existing directory may be reached by an unrelated
                    // alias name that the receipt basename check cannot match.
                    if matches!(claim, AppClaim::Rollback(_)) && !files.contains(&physical) {
                        match self.host().metadata(path).await {
                            Ok(meta) if meta.kind == FileKind::Directory => {
                                return Ok(Some(blocked("app_file_directory_conflict")));
                            }
                            Err(e) if !e.is_not_found() => {
                                return Err(e.into_anyhow("checking App rollback path"));
                            }
                            _ => {}
                        }
                    }
                    files.insert(crate::install::manifest::claim_key(path));
                    files.insert(physical);
                }
            }
            Ok(claims.conflict(self.host(), &paths).await?.map(blocked))
        };
        for entry in sources
            .manifest
            .entries
            .iter()
            .filter(|e| request.selects_entry(e))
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
            .filter(|e| request.selects_category(&e.category))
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
                let previous = sources
                    .manifest
                    .find_by_source(&file.logical_source(&category.name));
                if previous.is_none_or(|entry| entry.destination != dest)
                    && self.inside_internal_cache(&dest).await?
                {
                    return Ok(Some(
                        PlanStepV1::new(
                            format!("app/{}", category.name),
                            Some(file.source_rel.display().to_string()),
                            PlanActionV1::Blocked,
                        )
                        .with_diagnostic_code("app_destination_inside_cache"),
                    ));
                }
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
                if !sources
                    .secrets
                    .entries
                    .iter()
                    .any(|entry| entry.target == dest)
                    && self.inside_internal_cache(&dest).await?
                {
                    return Ok(Some(
                        PlanStepV1::new(
                            format!("app/{}", category.name),
                            Some("secret-file"),
                            PlanActionV1::Blocked,
                        )
                        .with_diagnostic_code("app_destination_inside_cache"),
                    ));
                }
                if let Some(step) =
                    conflict(&category.name, "secret-file", AppClaim::secret_paths(&dest)).await?
                {
                    return Ok(Some(step));
                }
            }
        }
        if let Some(files) = files
            && claims.directory_conflict(self.host(), &files).await?
        {
            let target = request
                .target
                .as_ref()
                .map_or_else(|| "app".to_owned(), |c| format!("app/{c}"));
            return Ok(Some(
                PlanStepV1::new(target, None::<String>, PlanActionV1::Blocked)
                    .with_diagnostic_code("app_file_directory_conflict"),
            ));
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
        Ok(self.review_app_plan(request).await?.plan)
    }

    async fn review_app_plan(&self, request: AppPlanRequest) -> Result<PreparedAppPlan> {
        let initial = self.plan_apps_with_scope(request.clone()).await?;
        if self
            .prepare_code_analysis(&initial.plan.code_analysis)
            .await?
        {
            self.plan_apps_with_scope(request).await
        } else {
            Ok(initial)
        }
    }

    pub(crate) async fn plan_apps_prepared(&self, request: AppPlanRequest) -> Result<PlanV1> {
        Ok(self.plan_apps_with_scope(request).await?.plan)
    }

    pub(super) async fn plan_apps_with_scope(
        &self,
        request: AppPlanRequest,
    ) -> Result<PreparedAppPlan> {
        self.plan_apps_with_retained_cache(request, BTreeSet::new())
            .await
    }

    /// Read-only self-uninstall inventory. Mutation always replans without exclusions.
    pub async fn inventory_app_uninstall(&self, skipped: &BTreeSet<PathBuf>) -> Result<PlanV1> {
        let request = AppPlanRequest {
            operation: LifecycleOperation::Uninstall,
            target: None,
            purge: true,
            force: false,
            prune_stale: false,
            adopt_json_keys: Default::default(),
            input_versions: Default::default(),
        };
        if skipped.is_empty() {
            return self.plan_apps(request).await;
        }
        Ok(self
            .plan_apps_with_retained_cache(request, skipped.clone())
            .await?
            .plan)
    }

    async fn plan_apps_with_retained_cache(
        &self,
        request: AppPlanRequest,
        retained: BTreeSet<PathBuf>,
    ) -> Result<PreparedAppPlan> {
        validate_app_request(&request)?;

        let mut categories = self.app_plan_categories(&request)?;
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
        let (manifest, manifest_bytes) = self.planned_app_manifest().await?;
        // Even a filtered batch shares the whole receipt file. Only explicit
        // single-target requests ignore unrelated entries.
        let entries: Vec<_> = manifest
            .entries
            .iter()
            .filter(|entry| entry.in_category(request.target.as_deref()))
            .collect();
        capture_manifest_selection(
            &mut state,
            "manifest:app",
            manifest_bytes.is_some(),
            manifest.schema_version,
            &entries,
        )?;
        let mut permissions = PermissionAccumulator::default();
        let mut steps = Vec::new();

        for entry in entries {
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
        if let Some(scope) = &request.input_versions.app_upgrade {
            anyhow::ensure!(
                scope.categories.is_subset(&installed_categories)
                    && manifest
                        .entries
                        .iter()
                        .all(|entry| entry.inventory_category().is_some()),
                "App installation records changed. Review the upgrade again."
            );
            state.bytes(
                "app-upgrade-selection",
                Some(&serde_json::to_vec(&scope.categories)?),
            )?;
        }
        installed_categories.retain(|name| request.selects_category(name));
        if request.operation == LifecycleOperation::Upgrade {
            categories.retain(|category| installed_categories.contains(&category.name));
        }
        let sources = AppPlanSources {
            categories: &categories,
            manifest: &manifest,
            secrets: &secrets,
        };
        let mut cache = CacheClaims {
            retained,
            foreign: self.foreign_claims_for_app().await?,
            own: AppPathClaims::recorded(&manifest),
        };
        if let Some(step) = self
            .app_file_conflict(&request, &sources, &mut cache)
            .await?
        {
            steps.push(step);
            return Ok(PreparedAppPlan {
                plan: finish_plan(self, request.operation, state, permissions, steps).await?,
                installed_categories,
                deferred: None,
                reviewed_targets: Default::default(),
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
                plan: finish_plan(self, request.operation, state, permissions, steps).await?,
                installed_categories,
                deferred: None,
                reviewed_targets: Default::default(),
            });
        }

        if request.operation == LifecycleOperation::Uninstall {
            let removed_entries = self
                .plan_app_uninstall(
                    &request,
                    &sources,
                    &cache,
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
            self.plan_app_convergence(
                &request,
                &sources,
                &cache,
                &mut state,
                &mut permissions,
                &mut steps,
            )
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
        let deferred = (permissions.app_admin.is_empty()
            || manifest
                .entries
                .iter()
                .all(|entry| entry.inventory_category().is_some()))
        .then(|| std::mem::take(&mut permissions.app_admin));
        let reviewed_targets = if matches!(
            request.operation,
            LifecycleOperation::Install | LifecycleOperation::Upgrade
        ) {
            state
                .seen
                .iter()
                .filter_map(|(key, value)| {
                    key.strip_prefix("resource:")
                        .map(|source| (source.to_owned(), value.clone()))
                })
                .collect()
        } else {
            BTreeMap::new()
        };
        Ok(PreparedAppPlan {
            reviewed_targets,
            deferred,
            plan: finish_plan(self, request.operation, state, permissions, steps).await?,
            installed_categories,
        })
    }
}

impl<H: FileSystemObservationHost> CoreRuntime<H> {
    pub(super) async fn plan_app_cache_convergence(
        &self,
        request: &AppPlanRequest,
        category: &AppCategory,
        cache: &CacheClaims,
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
            let relative = logical
                .strip_prefix(&prefix)
                .context("invalid App cache prefix")?;
            let mut step = PlanStepV1::new(
                format!("app/{}", category.name),
                Some(format!("preset-cache:{relative}")),
                PlanActionV1::None,
            );
            // App receipts describe installed files, never the physical source copy.
            // Execution and transforms already use bytes from the captured snapshot.
            if !crate::runtime::file_claims::cache_parents_safe(
                self.host(),
                &self.context().presets_dir,
                &destination,
            )
            .await?
            {
                step.action = PlanActionV1::Preserve;
                steps.push(step.with_diagnostic_code("app_cache_retained_for_unknown_ownership"));
                continue;
            }
            capture_path_state(self.host(), state, format!("cache:{logical}"), &destination)
                .await?;
            let current = match self.host().metadata(&destination).await {
                Ok(m) if m.kind == crate::runtime::FileKind::File => {
                    read_optional(self.host(), &destination).await?
                }
                Ok(_) => {
                    step.action = PlanActionV1::Preserve;
                    steps.push(
                        step.with_diagnostic_code("app_cache_retained_for_unknown_ownership"),
                    );
                    continue;
                }
                Err(e) if e.is_not_found() => None,
                Err(e) => return Err(e.into_anyhow("inspecting App cache")),
            };
            if current.is_none() || (overwrite && current.as_deref() != Some(desired.as_slice())) {
                if self.overlaps_overlay(&destination).await? {
                    step.action = PlanActionV1::Blocked;
                    steps.push(step.with_diagnostic_code("app_cache_overlay_conflict"));
                    continue;
                }
                if let Some(reason) = cache
                    .conflict(self.host(), std::slice::from_ref(&destination), None)
                    .await?
                {
                    step.action = PlanActionV1::Blocked;
                    steps.push(step.with_diagnostic_code(reason));
                    continue;
                }
                if current.is_some() {
                    step.action = PlanActionV1::Preserve;
                    steps.push(
                        step.with_diagnostic_code("app_cache_retained_for_unknown_ownership"),
                    );
                    continue;
                }
                step.action = PlanActionV1::Create;
                permissions.implicit_for(
                    PermissionV1::Filesystem {
                        access: FilesystemAccessV1::Write,
                        path: review_path(self.context(), &destination),
                    },
                    FilesystemPurposeV1::Maintenance,
                    format!("app/{}", category.name),
                );
            }
            steps.push(step);
        }
        Ok(())
    }
}

impl<H: FileSystemObservationHost> CoreRuntime<H> {
    pub(super) async fn plan_app_uninstall(
        &self,
        request: &AppPlanRequest,
        sources: &AppPlanSources<'_>,
        claims: &CacheClaims,
        state: &mut StateCapture,
        permissions: &mut PermissionAccumulator,
        steps: &mut Vec<PlanStepV1>,
    ) -> Result<usize> {
        let manifest = sources.manifest;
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
            // A logical AppEntry source does not bind the installed artifact to
            // today's checkout, even when today's code is independently trusted.
            if category
                .artifact
                .as_ref()
                .is_some_and(|artifact| artifact.teardown.is_some())
            {
                steps.push(
                    PlanStepV1::new(
                        format!("app/{category_name}"),
                        Some("artifact:teardown"),
                        PlanActionV1::Preserve,
                    )
                    .with_diagnostic_code("app_artifact_teardown_unverified"),
                );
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
            let mut scopes = Vec::new();
            for target in cache_targets {
                scopes.extend(
                    self.app_cache_cleanup_scopes(&target, request.purge, claims)
                        .await?,
                );
            }
            for (target, reason) in scopes {
                let root = self.context().presets_dir.join(&target);
                if let Some(reason) = reason {
                    steps.push(
                        PlanStepV1::new(target, Some("preset-cache"), PlanActionV1::Preserve)
                            .with_diagnostic_code(reason),
                    );
                    continue;
                }
                // App receipts bind the installation destination, never a
                // physical cache file. Even an exact category name can belong
                // to a historical external checkout in this runtime.
                if path_exists(self.host(), &root).await? {
                    steps.push(
                        PlanStepV1::new(target, Some("preset-cache"), PlanActionV1::Preserve)
                            .with_diagnostic_code("app_cache_retained_for_unknown_ownership"),
                    );
                }
            }
        }
        Ok(removed_entries)
    }
}
