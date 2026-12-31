//! Sys specialized.

use super::*;
use crate::runtime::RuntimePlatform;
use crate::runtime::sys_profile::ProfileWriteReview;

impl<H: FileSystemObservationHost> CoreRuntime<H> {
    fn validate_sys_profile_target(&self, os_id: &str, shell: &str) -> Result<()> {
        let platform = self.context().platform;
        let supported: &[&str] = match (platform, os_id) {
            (RuntimePlatform::Macos, "macos") => &["zsh"],
            (RuntimePlatform::Linux, "ubuntu" | "arch") => &["bash", "zsh"],
            (RuntimePlatform::Windows, "windows") => &["powershell"],
            _ => bail!(
                "unsupported Sys profile target {os_id}/{shell} on {}",
                platform.as_str()
            ),
        };
        if !supported.contains(&shell) {
            bail!(
                "unsupported Sys profile OS/shell combination: {os_id}/{shell}. Use {}.",
                supported.join(" or ")
            );
        }
        // The composer uses the requested shell, but startup files follow the captured shell.
        let captured: &str = self.context().shell.into();
        if shell != captured {
            bail!("Sys profile shell {shell} does not match the captured shell {captured}");
        }
        Ok(())
    }

    pub async fn plan_sys_profile(&self, request: SysProfilePlanRequest) -> Result<PlanV1> {
        validate_sys_profile_request(&request)?;
        let operation = if request.enabled {
            PlanOperationV1::SysProfileEnable
        } else {
            PlanOperationV1::SysProfileDisable
        };
        let mut state = StateCapture::new("sys-profile", operation)?;
        capture_context(&mut state, self.context())?;
        if let Some(journal_bytes) = self.sys_operation_journal_bytes().await? {
            state.bytes("journal:sys-operation", Some(&journal_bytes))?;
            return finish_specialized_plan(
                self,
                operation,
                state,
                PermissionAccumulator::default(),
                vec![
                    PlanStepV1::new(
                        format!("sys/{}", request.item_id),
                        Some("operation-journal"),
                        PlanActionV1::Blocked,
                    )
                    .with_diagnostic_code("sys_recovery_required"),
                ],
            )
            .await;
        }
        state.public("os-id", &request.os_id)?;
        state.public("item-id", &request.item_id)?;
        state.public("enabled", request.enabled.to_string())?;
        let (manifest, manifest_bytes) =
            load_sys_manifest(self.host(), &self.context().shine_dir).await?;
        manifest.ensure_bootstrap_item_unowned(&request.os_id, &request.item_id)?;
        let existing = manifest.entries.iter().find(|entry| {
            entry.os_id == request.os_id && entry.item_id == request.item_id && !entry.managed
        });
        let loaded = self
            .load_toggle_preset(&request, existing.is_some())
            .await?;
        let item = crate::runtime::sys_profile::toggle_item(&loaded, &request, existing.is_some())?;
        capture_manifest_selection(
            &mut state,
            "manifest:sys-profile",
            manifest_bytes.is_some(),
            manifest.schema_version,
            &existing,
        )?;

        let mut permissions = PermissionAccumulator::default();
        if !request.enabled && existing.is_none() {
            return finish_specialized_plan(
                self,
                operation,
                state,
                permissions,
                vec![PlanStepV1::new(
                    format!("sys/{}", request.item_id),
                    Some("profile-state"),
                    PlanActionV1::None,
                )],
            )
            .await;
        }
        if !request.enabled && !self.attached_sys_profile(&request.os_id).await? {
            let change = existing.is_some_and(|e| e.profile_enabled);
            if change {
                add_shine_write_permission(
                    self.context(),
                    &mut permissions,
                    &self.context().shine_dir.join("sys-manifest.toml"),
                    FilesystemPurposeV1::Maintenance,
                    "installation state",
                );
            }
            return finish_specialized_plan(
                self,
                operation,
                state,
                permissions,
                vec![PlanStepV1::new(
                    format!("sys/{}", request.item_id),
                    Some("intent-only"),
                    if change {
                        PlanActionV1::Update
                    } else {
                        PlanActionV1::None
                    },
                )],
            )
            .await;
        }
        let sys_shell: &'static str = self.context().shell.into();
        if request.enabled && item.is_some_and(|i| !i.integrates_with(sys_shell)) {
            bail!("no integration for {sys_shell}");
        }
        self.validate_sys_profile_target(&request.os_id, sys_shell)?;
        let detected = if request.enabled {
            let item = item.context("missing profile item to enable")?;
            let detection = item
                .detect
                .as_ref()
                .with_context(|| format!("sys item `{}` has no standard detection", item.id))?;
            observe_sys_detection(
                self,
                detection,
                &mut state,
                &format!("sys/{}", item.id),
                &mut permissions,
            )
            .await?
        } else {
            true
        };

        let mut enabled = self
            .enabled_profile_items(
                &loaded.manifest,
                &manifest,
                &request.os_id,
                (!request.enabled).then_some(request.item_id.as_str()),
            )
            .await?;
        if request.enabled {
            enabled.insert(request.item_id.clone());
        }
        state.public("profile-enabled-items", serde_json::to_vec(&enabled)?)?;
        for enabled_item in loaded
            .manifest
            .items
            .iter()
            .filter(|candidate| enabled.contains(candidate.id.as_str()))
        {
            permissions.declaration_without_opaque_code(
                enabled_item.permissions.as_ref(),
                "sys_profile_permission_declaration_missing",
            );
            if sys_item_has_executable_profile_code(enabled_item)
                || sys_profile_base_code_present(self, &request.os_id)
            {
                permissions.opaque_code_declaration(
                    enabled_item.permissions.as_ref(),
                    "sys_profile_permission_declaration_missing",
                );
            }
        }
        capture_sys_profile_state(
            self,
            &request.os_id,
            sys_shell,
            self.login_profile(&request.os_id, &loaded, &enabled)
                .await?,
            &mut state,
        )
        .await?;
        // With no retained item, the base is the only code delivered by the toggle.
        let base_requirements = if enabled.is_empty() {
            self.sys_base_profile_requirements(&request.os_id)?
        } else {
            Vec::new()
        };
        let external_code_blocked =
            !self.sys_profile_code_trusted(&request.os_id, &loaded, &enabled)?
                || base_requirements
                    .iter()
                    .any(|req| !self.trust_decision(req).is_trusted());
        let state_changes = existing.is_none_or(|entry| entry.profile_enabled != request.enabled);
        let writes = if external_code_blocked {
            ProfileWriteReview::default()
        } else {
            self.review_profile_write(
                &request.os_id,
                &loaded,
                &enabled,
                sys_shell,
                &manifest,
                crate::runtime::sys_profile::ProfileWrite::Toggle,
            )
            .await?
        };

        let files_change = !writes.startup_changes.is_empty() || !writes.phase_effects.is_empty();
        if state_changes || files_change {
            add_shine_write_permission(
                self.context(),
                &mut permissions,
                &self.context().shine_dir.join("sys-manifest.toml"),
                FilesystemPurposeV1::Maintenance,
                "installation state",
            );
        }
        for (path, access) in &writes.phase_effects {
            permissions.implicit_for(
                PermissionV1::Filesystem {
                    access: *access,
                    path: review_path(self.context(), path),
                },
                FilesystemPurposeV1::Installation,
                "sys/profile",
            );
        }
        for (index, path) in writes.startup_changes.iter().enumerate() {
            let rollback = crate::action::managed_file_rollback_path(path);
            capture_path_state(
                self.host(),
                &mut state,
                format!("sys-profile-block-rollback:{index}"),
                &rollback,
            )
            .await?;
            for (access, transaction_path) in [
                (FilesystemAccessV1::Write, path.as_path()),
                (FilesystemAccessV1::Remove, path.as_path()),
                (FilesystemAccessV1::Write, rollback.as_path()),
                (FilesystemAccessV1::Remove, rollback.as_path()),
            ] {
                permissions.implicit_for(
                    PermissionV1::Filesystem {
                        access,
                        path: review_path(self.context(), transaction_path),
                    },
                    if transaction_path == path.as_path() {
                        FilesystemPurposeV1::UserTarget
                    } else {
                        FilesystemPurposeV1::Recovery
                    },
                    review_path(self.context(), path),
                );
            }
        }
        if !writes.startup_changes.is_empty() {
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
        let mut state_step = PlanStepV1::new(
            format!("sys/{}", request.item_id),
            Some("profile-state"),
            if request.enabled && !detected {
                PlanActionV1::Blocked
            } else if state_changes {
                PlanActionV1::Update
            } else {
                PlanActionV1::None
            },
        );
        if request.enabled && !detected {
            state_step = state_step.with_diagnostic_code("sys_profile_item_not_detected");
        }
        let mut profile_step = PlanStepV1::new(
            "sys/profile",
            Some(sys_shell),
            if external_code_blocked || writes.conflict.is_some() {
                PlanActionV1::Blocked
            } else if files_change {
                PlanActionV1::Update
            } else {
                PlanActionV1::None
            },
        );
        if external_code_blocked {
            profile_step = profile_step.with_diagnostic_code("sys_external_code_not_allowed");
        }
        if let Some(reason) = writes.conflict {
            profile_step = profile_step.with_diagnostic_code(reason);
        }
        if !writes.startup_changes.is_empty() {
            profile_step = profile_step.with_diagnostic_code("sys_profile_block_transaction");
        }
        if !writes.phase_effects.is_empty() {
            profile_step =
                profile_step.with_diagnostic_code("sys_profile_script_recovery_unsupported");
        }
        let mut plan = finish_specialized_plan(
            self,
            operation,
            state,
            permissions,
            vec![state_step, profile_step],
        )
        .await?;
        attach_sys_profile_boundaries(self, &mut plan, &request.os_id, &loaded.manifest, &enabled)?;
        if enabled.is_empty() {
            self.attach_base_profile_boundary(&mut plan, &request.os_id, &base_requirements);
        }
        Ok(plan)
    }
}

impl CoreRuntime<crate::runtime::InMemoryHost> {
    // Authoring can inspect a custom category without a native startup-file target.
    pub(in crate::runtime) async fn plan_synthetic_sys_bootstrap(
        &self,
        request: SysBootstrapPlanRequest,
    ) -> Result<PlanV1> {
        let custom_category =
            !crate::runtime::sys_profile::PROFILE_OSES.contains(&request.os_id.as_str());
        self.build_sys_bootstrap_plan(request, custom_category)
            .await
    }
}

impl<H: FileSystemObservationHost> CoreRuntime<H> {
    pub async fn plan_sys_bootstrap(&self, request: SysBootstrapPlanRequest) -> Result<PlanV1> {
        self.build_sys_bootstrap_plan(request, false).await
    }

    async fn build_sys_bootstrap_plan(
        &self,
        request: SysBootstrapPlanRequest,
        custom_authoring_category: bool,
    ) -> Result<PlanV1> {
        validate_sys_bootstrap_request(&request)?;
        let loaded = self.load_sys_preset(&request.os_id).await?;
        let mut selected = Vec::with_capacity(request.item_ids.len());
        let mut seen = BTreeSet::new();
        for item_id in &request.item_ids {
            if !seen.insert(item_id.as_str()) {
                bail!("duplicate sys bootstrap item `{item_id}`");
            }
            let item = loaded
                .manifest
                .items
                .iter()
                .find(|item| item.id == *item_id)
                .with_context(|| format!("unknown sys bootstrap item `{item_id}`"))?;
            if item.mode != SysItemMode::Init {
                bail!("`{item_id}` is a managed system resource; use `shine sys enable {item_id}`");
            }
            selected.push(item);
        }

        let mut state = StateCapture::new("sys-bootstrap", PlanOperationV1::SysBootstrap)?;
        capture_context(&mut state, self.context())?;
        if let Some(journal_bytes) = self.sys_operation_journal_bytes().await? {
            state.bytes("journal:sys-operation", Some(&journal_bytes))?;
            return finish_specialized_plan(
                self,
                PlanOperationV1::SysBootstrap,
                state,
                PermissionAccumulator::default(),
                vec![
                    PlanStepV1::new("sys", Some("operation-journal"), PlanActionV1::Blocked)
                        .with_diagnostic_code("sys_recovery_required"),
                ],
            )
            .await;
        }
        state.public("os-id", &request.os_id)?;
        state.public("items", serde_json::to_vec(&request.item_ids)?)?;
        state.public("sys-shell", &request.sys_shell)?;
        state.public(
            "path-env",
            self.context()
                .path_env
                .as_deref()
                .map(|value| sha256_hex(value.as_bytes()))
                .unwrap_or_else(|| "missing".to_string()),
        )?;
        capture_proxy_env(self.context(), &mut state)?;

        let (run_manifest, manifest_bytes) =
            load_sys_manifest(self.host(), &self.context().shine_dir).await?;
        for item in &selected {
            run_manifest.ensure_bootstrap_item_unowned(&request.os_id, &item.id)?;
        }
        let integrates = selected
            .iter()
            .any(|i| i.integrates_with(&request.sys_shell));
        if integrates && !custom_authoring_category {
            self.validate_sys_profile_target(&request.os_id, &request.sys_shell)?;
        }
        capture_manifest_selection(
            &mut state,
            "manifest:sys-bootstrap",
            manifest_bytes.is_some(),
            run_manifest.schema_version,
            &run_manifest
                .entries
                .iter()
                .filter(|entry| {
                    entry.os_id == request.os_id && seen.contains(entry.item_id.as_str())
                })
                .collect::<Vec<_>>(),
        )?;

        let mut permissions = PermissionAccumulator::default();
        let mut steps = Vec::new();
        let mut permission_scopes = Vec::new();
        let mut shared_permissions = PermissionAccumulator::default();
        for item in &selected {
            let mut item_permissions = PermissionAccumulator::default();
            item_permissions.declaration_without_opaque_code(
                item.permissions.as_ref(),
                "sys_bootstrap_permission_declaration_missing",
            );
            capture_sys_env(
                self.context(),
                &request.input_versions,
                item,
                &mut state,
                &mut item_permissions,
            )?;
            let present = observe_sys_detection(
                self,
                item.detect
                    .as_ref()
                    .with_context(|| format!("sys item `{}` has no standard detection", item.id))?,
                &mut state,
                &format!("sys/{}", item.id),
                &mut item_permissions,
            )
            .await?;
            let install = item
                .install
                .as_ref()
                .with_context(|| format!("sys item `{}` has no standard installer", item.id))?;
            if (!present && matches!(install, SysInstall::Script { .. }))
                || (item.integrates_with(&request.sys_shell)
                    && (sys_item_has_executable_profile_code(item)
                        || sys_profile_base_code_present(self, &request.os_id)))
            {
                item_permissions.opaque_code_declaration(
                    item.permissions.as_ref(),
                    "sys_bootstrap_permission_declaration_missing",
                );
            }
            if !present {
                add_sys_bootstrap_install_permissions(
                    self,
                    &request.os_id,
                    item,
                    install,
                    &mut item_permissions,
                    &mut shared_permissions,
                )?;
            }

            let missing_env = item.required_env.iter().any(|name| {
                self.context()
                    .env
                    .get(name)
                    .is_none_or(|value| value.trim().is_empty())
            });
            let external_code_blocked = sys_bootstrap_code_blocked(self, &request.os_id, item)?;
            let action = if missing_env || external_code_blocked {
                PlanActionV1::Blocked
            } else if present {
                PlanActionV1::Update
            } else {
                PlanActionV1::Execute
            };
            let mut step = PlanStepV1::new(format!("sys/{}", item.id), Some("bootstrap"), action);
            if !present
                && matches!(&item.detect, Some(SysDetection::Dpkg { conflicts, .. }) if !conflicts.is_empty())
            {
                step = step.with_diagnostic_code("sys_dpkg_conflicts_may_be_removed");
            }
            if !present
                && matches!(
                    install,
                    SysInstall::Package {
                        provider: SysPackageProvider::Pacman,
                        ..
                    }
                )
            {
                step = step.with_diagnostic_code("sys_pacman_existing_database");
            }
            if missing_env {
                step = step.with_diagnostic_code("sys_bootstrap_required_env_missing");
            }
            if external_code_blocked {
                step = step.with_diagnostic_code("sys_external_code_not_allowed");
            }
            permission_scopes.push(item_permissions.scope(Some(format!("sys/{}", item.id))));
            permissions.merge(item_permissions);
            steps.push(step);
        }

        if !selected.is_empty() {
            add_shine_write_permission(
                self.context(),
                &mut shared_permissions,
                &self.context().shine_dir.join("sys-manifest.toml"),
                FilesystemPurposeV1::Maintenance,
                "installation state",
            );
        }
        let mut affected = BTreeSet::new();
        if integrates {
            // Composition preserves integrations outside this batch. Their PATH-only
            // changes need not affect permissions or executable-code boundaries.
            let mut enabled = self
                .enabled_profile_items(&loaded.manifest, &run_manifest, &request.os_id, None)
                .await?;
            state.public("profile-enabled-items", serde_json::to_vec(&enabled)?)?;
            enabled.extend(
                selected
                    .iter()
                    .filter(|item| item.integrates_with(&request.sys_shell))
                    .map(|item| item.id.clone()),
            );
            let mut profile_permissions = PermissionAccumulator::default();
            let login = self
                .login_profile(&request.os_id, &loaded, &enabled)
                .await?;
            capture_sys_profile_state(self, &request.os_id, &request.sys_shell, login, &mut state)
                .await?;

            add_sys_profile_refresh_permissions(
                self.context(),
                &request.os_id,
                login,
                &mut profile_permissions,
            );
            let mut profile = PlanStepV1::new(
                "sys/profile",
                Some(request.sys_shell.clone()),
                PlanActionV1::Update,
            );
            affected = enabled.clone();
            if !self.sys_profile_code_trusted(&request.os_id, &loaded, &enabled)? {
                profile = profile.with_diagnostic_code("sys_external_code_not_allowed");
                profile.action = PlanActionV1::Blocked;
            }
            if profile.action != PlanActionV1::Blocked
                && let Some(reason) = self
                    .refresh_sys_profile_conflict(
                        &request.os_id,
                        &loaded,
                        &enabled,
                        &request.sys_shell,
                        crate::runtime::sys_profile::ProfileWrite::Bootstrap,
                        &run_manifest,
                    )
                    .await?
            {
                profile.action = PlanActionV1::Blocked;
                profile = profile.with_diagnostic_code(reason);
            }
            profile = profile.with_diagnostic_code("sys_bootstrap_profile_recovery_unsupported");
            permission_scopes.push(profile_permissions.scope(Some("sys/profile".to_string())));
            permissions.merge(profile_permissions);
            steps.push(profile);
        }

        if !shared_permissions.required.is_empty() {
            permission_scopes.push(shared_permissions.scope(None));
        }
        permissions.merge(shared_permissions);

        let filesystem_review = permissions.review_groups();
        let (required, declared, author, uncomputable) = permissions.finish();
        let mut plan = PlanV1::new(
            PlanOperationV1::SysBootstrap,
            PlanInputsV1 {
                preset: self.presets().lifecycle_digest_v1()?,
                state: state.finish(),
            },
            steps,
            required,
            &declared,
            uncomputable,
        );
        super::code_boundaries::check_plan_outputs(self, &mut plan).await;
        plan.filesystem_review = filesystem_review;
        plan.author_capabilities = author;
        attach_code_boundaries(self, &mut plan, BTreeMap::new())?;
        plan.permission_scopes = permission_scopes;
        if integrates {
            attach_sys_profile_boundaries(
                self,
                &mut plan,
                &request.os_id,
                &loaded.manifest,
                &affected,
            )?;
        }
        Ok(plan)
    }
}

impl<H: FileSystemObservationHost> CoreRuntime<H> {
    /// Explicit refresh may attach new content or retire an existing attachment.
    /// A foreign owner alone never creates work for the current runtime.
    pub async fn needs_sys_profile_refresh(&self, os: &str) -> Result<bool> {
        if sys_profile_base_code_present(self, os) {
            return Ok(true);
        }
        match self.recorded_profile_owner_matches(os).await? {
            Some(true) => return Ok(true),
            None if self.has_sys_profile_artifacts(os, false).await? => return Ok(true),
            _ => {}
        }
        let manifest = self.inspect_sys_run_manifest().await?;
        let preset = self
            .load_optional_sys_preset(os)?
            .map(|p| p.manifest)
            .unwrap_or_default();
        let enabled = self
            .enabled_profile_items(&preset, &manifest, os, None)
            .await?;
        let shell = crate::runtime::SysShellKind::from_runtime(self.context().shell.into());
        Ok(preset
            .items
            .iter()
            .filter(|i| enabled.contains(&i.id))
            .flat_map(|i| &i.shell)
            .filter(|s| shell.is_some_and(|kind| s.shells.contains(&kind)))
            .any(|s| {
                // Only a known empty, unguarded fragment can be discarded here.
                // Missing inputs and command guards still require normal review.
                s.when_command.is_some()
                    || s.fragment.as_ref().is_none_or(|path| {
                        self.presets()
                            .get(&format!("sys/{os}/{}", path.replace('\\', "/")))
                            .is_none_or(crate::runtime::sys_profile::has_code)
                    })
            }))
    }

    pub async fn plan_sys_init(&self, request: SysInitPlanRequest) -> Result<PlanV1> {
        let shell: &'static str = self.context().shell.into();
        self.validate_sys_profile_target(&request.os_id, shell)?;
        let loaded = self.load_sys_preset(&request.os_id).await?;
        let operation = PlanOperationV1::SysInit;
        let mut state = StateCapture::new("sys-init", operation)?;
        capture_context(&mut state, self.context())?;
        state.public("os-id", &request.os_id)?;
        state.public("sys-shell", shell)?;
        if let Some(bytes) = self.sys_operation_journal_bytes().await? {
            state.bytes("journal:sys-operation", Some(&bytes))?;
            return finish_specialized_plan(
                self,
                operation,
                state,
                PermissionAccumulator::default(),
                vec![
                    PlanStepV1::new("sys", Some("operation-journal"), PlanActionV1::Blocked)
                        .with_diagnostic_code("sys_recovery_required"),
                ],
            )
            .await;
        }
        let (manifest, bytes) = load_sys_manifest(self.host(), &self.context().shine_dir).await?;
        state.bytes("manifest:sys-init", bytes.as_deref())?;
        let enabled = self
            .enabled_profile_items(&loaded.manifest, &manifest, &request.os_id, None)
            .await?;
        let mut permissions = PermissionAccumulator::default();
        for item in loaded
            .manifest
            .items
            .iter()
            .filter(|item| enabled.contains(&item.id))
        {
            permissions.declaration_without_opaque_code(
                item.permissions.as_ref(),
                "sys_profile_permission_declaration_missing",
            );
        }
        let login = self
            .login_profile(&request.os_id, &loaded, &enabled)
            .await?;
        capture_sys_profile_state(self, &request.os_id, shell, login, &mut state).await?;

        state.public("attached-only", request.attached_only.to_string())?;
        if request.attached_only {
            anyhow::ensure!(
                !request.migrate && self.attached_sys_profile(&request.os_id).await?,
                "Sys integration was detached or changed; retry upgrade"
            );
        }
        state.public("migrate", request.migrate.to_string())?;
        if request.migrate {
            let legacy = self.legacy_profile(&request.os_id).await?;
            for (index, path) in legacy.inputs.iter().enumerate() {
                capture_path_state(self.host(), &mut state, format!("legacy:{index}"), path)
                    .await?;
            }
            for (set, access) in [
                (&legacy.backups, FilesystemAccessV1::Write),
                (&legacy.cleanup, FilesystemAccessV1::Remove),
            ] {
                for (path, _) in set {
                    permissions.implicit_for(
                        PermissionV1::Filesystem {
                            access,
                            path: review_path(self.context(), path),
                        },
                        FilesystemPurposeV1::Maintenance,
                        "sys/profile",
                    );
                }
            }
        }
        let requirements = self.sys_base_profile_requirements(&request.os_id)?;
        let blocked = requirements
            .iter()
            .any(|requirement| !self.trust_decision(requirement).is_trusted())
            || !self.sys_profile_code_trusted(&request.os_id, &loaded, &enabled)?;
        let mut step = PlanStepV1::new(
            "sys/profile",
            Some(shell),
            if blocked {
                PlanActionV1::Blocked
            } else {
                PlanActionV1::Update
            },
        )
        .with_diagnostic_code("sys_bootstrap_profile_recovery_unsupported");
        if blocked {
            step = step.with_diagnostic_code("sys_external_code_not_allowed");
        }
        if !blocked {
            let review = self
                .review_profile_write(
                    &request.os_id,
                    &loaded,
                    &enabled,
                    shell,
                    &manifest,
                    crate::runtime::sys_profile::ProfileWrite::Refresh,
                )
                .await?;
            if let Some(reason) = review.conflict {
                step.action = PlanActionV1::Blocked;
                step = step.with_diagnostic_code(reason);
            } else if review.phase_effects.is_empty()
                && review.startup_changes.is_empty()
                && !request.migrate
            {
                step.action = PlanActionV1::None;
            }
            for (path, access) in review.phase_effects {
                permissions.implicit_for(
                    PermissionV1::Filesystem {
                        access,
                        path: review_path(self.context(), &path),
                    },
                    FilesystemPurposeV1::Installation,
                    "sys/profile",
                );
            }
            for path in review.startup_changes {
                add_shine_write_permission(
                    self.context(),
                    &mut permissions,
                    &path,
                    FilesystemPurposeV1::UserTarget,
                    &review_path(self.context(), &path),
                );
            }
        }
        let mut steps = vec![step];
        steps.extend(enabled.iter().map(|item| {
            PlanStepV1::new(
                format!("sys/{item}"),
                Some("preserved-integration"),
                PlanActionV1::None,
            )
        }));
        let mut plan = finish_specialized_plan(self, operation, state, permissions, steps).await?;
        attach_sys_profile_boundaries(self, &mut plan, &request.os_id, &loaded.manifest, &enabled)?;
        self.attach_base_profile_boundary(&mut plan, &request.os_id, &requirements);
        Ok(plan)
    }

    fn attach_base_profile_boundary(
        &self,
        plan: &mut PlanV1,
        os_id: &str,
        requirements: &[crate::trust::TrustRequirementV1],
    ) {
        if sys_profile_base_code_present(self, os_id) {
            let (source, trust) = if let Some(requirement) = requirements.first() {
                let trust = if self
                    .operation_code_grants
                    .iter()
                    .any(|grant| grant.matches(requirement))
                {
                    CodeTrustStateV2::OperationConfirmation
                } else {
                    match self.trust_decision(requirement) {
                        TrustDecisionV1::Trusted => CodeTrustStateV2::SnapshotTrusted,
                        TrustDecisionV1::DevelopmentTrusted => CodeTrustStateV2::DevelopmentTrusted,
                        _ => CodeTrustStateV2::MissingOrStale,
                    }
                };
                (CodeSourceV2::ExternalOrOverlay, trust)
            } else {
                (
                    CodeSourceV2::ShineDistribution,
                    CodeTrustStateV2::Distribution,
                )
            };
            plan.code_boundaries.push(CodeBoundaryV2 {
                target: format!("sys/profile/{os_id}"),
                entry_kind: CodeEntryKindV2::SysProfileCode,
                timing: CodeTimingV2::DeliverForLater,
                source,
                trust,
                unisolated: true,
                target_role: CodeTargetRoleV2::Selected,
                shared_resource: Some(format!("sys/{os_id}/profile")),
            });
        }
    }
}
