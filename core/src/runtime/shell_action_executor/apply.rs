//! Shell transaction apply phase.
use super::*;
mod prepare;

#[derive(Default)]
struct PreparedOperation {
    steps: Vec<PreparedShellStep>,
}

// Keep the journal action and its executable payload together through preparation
// and application. The journal receives only the payload-free action projection.
struct PreparedShellStep {
    action: DeclarativeActionV1,
    prepared: PreparedShellAction,
}

impl<H: FileSystemHost + PrivilegedFileSystemHost> CoreRuntime<H> {
    pub(crate) async fn reconcile_shell_launchers_approved(
        &self,
        shared: ShellSharedReplacements<'_>,
        creations: &[ShellLauncherCreation<'_>],
        updates: &[ShellLauncherUpdate<'_>],
        removals: &[ShellLauncherRemoval],
        legacy_removals: &[ShellLegacyLauncherRemoval],
        approval: &PlanApprovalV1,
    ) -> Result<Option<ShellOperationExecutionV1>> {
        if shared.caches.is_empty()
            && shared.snapshots.is_empty()
            && shared.rendered_files.is_empty()
            && shared.rendered_removals.is_empty()
            && shared.cache_removals.is_empty()
            && shared.snapshot_removals.is_empty()
            && shared.profiles.is_empty()
            && creations.is_empty()
            && updates.is_empty()
            && removals.is_empty()
            && legacy_removals.is_empty()
        {
            // A receipt-only removal can still publish an empty manifest.
            if let Some(check) = &self.self_uninstall_check {
                check.check(self).await?;
            }
            return Ok(None);
        }
        let operation_guard = self.action_io().acquire_privileged_operation().await?;
        if load_shell_operation_journal(self.host(), &self.context().shine_dir)
            .await?
            .is_some()
        {
            bail!("an interrupted Shell operation requires explicit recovery");
        }
        if let Some(review) = shared.deployment {
            let current =
                load_shell_manifest_with_host(self.host(), &self.context().shine_dir).await?;
            if current != *review.before {
                bail!("Shell receipts changed before publication");
            }
            self.check_rendered_deployment(review.categories, &current, shared.rendered_files)
                .await?;
        }
        let mut pending = PreparedOperation::default();
        self.prepare_caches(shared.caches, &mut pending).await?;
        self.prepare_snapshots(shared.snapshots, &mut pending)
            .await?;
        self.prepare_rendered_files(shared.rendered_files, &mut pending)
            .await?;
        self.prepare_rendered_removals(shared.rendered_removals, &mut pending)
            .await?;
        self.prepare_cache_removals(shared.cache_removals, &mut pending)
            .await?;
        self.prepare_snapshot_removals(shared.snapshot_removals, &mut pending)
            .await?;
        self.prepare_profiles(shared.profiles, &mut pending).await?;
        self.prepare_creations(creations, &mut pending).await?;
        self.prepare_updates(updates, &mut pending).await?;
        self.prepare_removals(removals, &mut pending).await?;
        self.prepare_legacy_removals(legacy_removals, &mut pending)
            .await?;
        let action_ir = ActionIrV1::new(
            format!(
                "shell-launcher-reconcile:{}",
                approval.plan_fingerprint.as_hex()
            ),
            pending
                .steps
                .iter()
                .map(|step| step.action.clone())
                .collect(),
        );
        action_ir.validate()?;
        for action in &action_ir.actions {
            self.validate_shell_action_paths(&action.kind).await?;
        }
        let cache_paths = action_ir
            .actions
            .iter()
            .flat_map(|a| shell_cache_paths(&a.kind))
            .collect::<Vec<_>>();
        if self
            .shell_file_claim_conflict(&cache_paths)
            .await?
            .is_some()
        {
            bail!("Shell cache changes overlap an App or Sys file claim");
        }
        let requirements =
            action_ir.permission_requirements(|path| review_path(self.context(), path));
        if !requirements.uncomputable_codes.is_empty()
            || requirements
                .required
                .iter()
                .any(|permission| !approval.approved_permissions.contains(permission))
        {
            bail!("Shell launcher action permissions exceed the approved security Plan");
        }
        let journal_path = review_path(
            self.context(),
            &self.context().shine_dir.join(SHELL_OPERATION_JOURNAL_FILE),
        );
        for access in [FilesystemAccessV1::Write, FilesystemAccessV1::Remove] {
            if !approval
                .approved_permissions
                .contains(&PermissionV1::Filesystem {
                    access,
                    path: journal_path.clone(),
                })
            {
                bail!("Shell operation journal permissions exceed the approved security Plan");
            }
        }
        // A new program may have appeared while waiting for a lock or preparing resources.
        if let Some(check) = &self.self_uninstall_check {
            check.check(self).await?;
            // Inventory verification can take time. Reject occupied rollback paths
            // before starting any part of the transaction.
            for action in &action_ir.actions {
                if let ActionKindV1::ReconcileShellProfile { files, .. } = &action.kind {
                    for file in files {
                        self.check_profile_rollback(&file.rollback).await?;
                    }
                }
            }
        }
        let mut journal = ShellOperationJournalV1::new(action_ir, approval.clone());
        save_shell_operation_journal(&self.io(), &self.context().shine_dir, &journal).await?;
        for PreparedShellStep {
            action,
            prepared: prepared_action,
        } in &pending.steps
        {
            self.validate_shell_action_paths(&action.kind).await?;
            match prepared_action {
                PreparedShellAction::Cache { files } => {
                    for file in files {
                        let contract = &file.contract;
                        let current =
                            observe_shell_file(self.host(), &contract.destination).await?;
                        if !match &contract.previous {
                            Some(id) => current.matches(id),
                            None => current == ShellFileObservation::Missing,
                        } || observe_shell_file(self.host(), &contract.rollback).await?
                            != ShellFileObservation::Missing
                        {
                            bail!("Shell cache changed before publication");
                        }
                        if contract.previous.is_some() {
                            self.io()
                                .rename(&contract.destination, &contract.rollback)
                                .await
                                .map_err(|error| {
                                    error
                                        .into_anyhow("moving previous Shell cache file to rollback")
                                })?;
                        }
                        self.publish_cache_file(&contract.destination, &file.bytes)
                            .await
                            .context("writing Shell cache file")?;
                        if let Some(mode) = contract.desired.unix_mode {
                            self.io()
                                .set_mode(&contract.destination, mode)
                                .await
                                .map_err(|error| {
                                    error.into_anyhow("setting Shell cache file mode")
                                })?;
                        }
                    }
                }
                PreparedShellAction::Snapshot {
                    destination,
                    stage,
                    rollback,
                    previous_present,
                    files,
                } => {
                    let ActionKindV1::ReplaceShellSnapshot {
                        previous_files,
                        desired_files,
                        ..
                    } = &action.kind
                    else {
                        bail!("prepared Shell snapshot changed shape");
                    };
                    if collect_shell_tree(self.host(), stage).await?.is_some() {
                        bail!("Shell snapshot stage became occupied");
                    }
                    for file in files {
                        self.io()
                            .write_atomic(&stage.join(&file.relative_path), &file.bytes)
                            .await
                            .map_err(|error| error.into_anyhow("staging Shell snapshot"))?;
                        if file.executable {
                            self.io()
                                .set_executable(&stage.join(&file.relative_path))
                                .await
                                .map_err(|error| {
                                    error.into_anyhow("setting Shell snapshot executable mode")
                                })?;
                        }
                    }
                    let expected = if *previous_present {
                        ShellTreeObservation::Exact
                    } else {
                        ShellTreeObservation::Missing
                    };
                    if observe_shell_tree(self.host(), destination, previous_files, false).await?
                        != expected
                        || observe_shell_tree(self.host(), stage, desired_files, false).await?
                            != ShellTreeObservation::Exact
                        || collect_shell_tree(self.host(), rollback).await?.is_some()
                    {
                        bail!("Shell snapshot changed during staging");
                    }
                    if *previous_present {
                        self.io()
                            .rename(destination, rollback)
                            .await
                            .map_err(|error| {
                                error.into_anyhow("moving previous Shell snapshot to rollback")
                            })?;
                    }
                    self.io()
                        .rename(stage, destination)
                        .await
                        .map_err(|error| error.into_anyhow("installing staged Shell snapshot"))?;
                }
                PreparedShellAction::RenderedFile { bytes } => {
                    let ActionKindV1::ReplaceShellRenderedFile {
                        destination,
                        rollback,
                        previous,
                        desired,
                        ..
                    } = &action.kind
                    else {
                        bail!("prepared rendered action changed shape");
                    };
                    let current = observe_shell_file(self.host(), destination).await?;
                    if !match previous {
                        Some(id) => current.matches(id),
                        None => current == ShellFileObservation::Missing,
                    } || observe_shell_file(self.host(), rollback).await?
                        != ShellFileObservation::Missing
                    {
                        bail!("Shell rendered file changed before publication");
                    }
                    if let Some(id) = previous {
                        self.io()
                            .rename(destination, rollback)
                            .await
                            .map_err(|error| {
                                error.into_anyhow("moving previous Shell rendered file to rollback")
                            })?;
                        if !observe_shell_file(self.host(), rollback).await?.matches(id) {
                            bail!("Shell rendered file changed during rollback preparation");
                        }
                    }
                    self.validate_shell_output(destination, Some(rollback))
                        .await?;
                    self.host()
                        .create_rendered_file(
                            &self.context().shine_dir,
                            destination,
                            bytes,
                            desired.unix_mode,
                        )
                        .await
                        .context("writing Shell rendered file")?;
                }
                PreparedShellAction::RemoveRenderedFile {
                    destination,
                    rollback,
                } => {
                    let ActionKindV1::RemoveShellRenderedFile { previous, .. } = &action.kind
                    else {
                        bail!("prepared Shell rendered-file removal action changed shape");
                    };
                    if !observe_shell_file(self.host(), destination)
                        .await?
                        .matches(previous)
                    {
                        bail!("Shell rendered file changed before transactional removal");
                    }
                    self.io()
                        .rename(destination, rollback)
                        .await
                        .map_err(|error| {
                            error.into_anyhow("moving removed Shell rendered file to rollback")
                        })?;
                }
                PreparedShellAction::RemoveCache => {
                    let ActionKindV1::RemoveShellCache { files, .. } = &action.kind else {
                        bail!("prepared Shell cache removal action changed shape");
                    };
                    for file in files {
                        if !observe_shell_file(self.host(), &file.destination)
                            .await?
                            .matches(&file.previous)
                            || observe_shell_file(self.host(), &file.rollback).await?
                                != ShellFileObservation::Missing
                        {
                            bail!("Shell cache file changed before transactional removal");
                        }
                        self.io()
                            .rename(&file.destination, &file.rollback)
                            .await
                            .map_err(|error| {
                                error.into_anyhow("moving removed Shell cache file to rollback")
                            })?;
                    }
                }
                PreparedShellAction::RemoveSnapshot {
                    destination,
                    rollback,
                } => {
                    let ActionKindV1::RemoveShellSnapshot { previous_files, .. } = &action.kind
                    else {
                        bail!("prepared Shell snapshot removal action changed shape");
                    };
                    if observe_shell_tree(self.host(), destination, previous_files, false).await?
                        != ShellTreeObservation::Exact
                        || collect_shell_tree(self.host(), rollback).await?.is_some()
                    {
                        bail!("Shell snapshot changed before transactional removal");
                    }
                    self.io()
                        .rename(destination, rollback)
                        .await
                        .map_err(|error| {
                            error.into_anyhow("moving removed Shell snapshot to rollback")
                        })?;
                }
                PreparedShellAction::Profile { files } => {
                    let ActionKindV1::ReconcileShellProfile { .. } = &action.kind else {
                        bail!("prepared Shell profile action changed shape");
                    };
                    for prepared in files {
                        let file = &prepared.contract;
                        if self.context().self_uninstall_shell_profiles {
                            crate::runtime::shell::check_managed_profile_parent(
                                self.host(),
                                &file.destination,
                            )
                            .await?;
                        }
                        let previous = observe_shell_file(self.host(), &file.destination).await?;
                        if file
                            .previous
                            .as_ref()
                            .is_some_and(|expected| !previous.matches(expected))
                            || (file.previous.is_none()
                                && previous != ShellFileObservation::Missing)
                        {
                            bail!("Shell profile changed before transactional reconciliation");
                        }
                        if file.previous.is_some() {
                            if self.context().self_uninstall_shell_profiles {
                                self.check_profile_rollback(&file.rollback).await?;
                            }
                            self.io()
                                .rename(&file.destination, &file.rollback)
                                .await
                                .map_err(|error| {
                                    error.into_anyhow("moving previous Shell profile to rollback")
                                })?;
                        }
                        if let Some(desired) = &prepared.desired_bytes {
                            let io = self.io();
                            let write = if file.previous.is_some() {
                                io.write_profile_like(&file.destination, desired, &file.rollback)
                            } else {
                                io.write_atomic(&file.destination, desired)
                            };
                            write
                                .await
                                .map_err(|error| error.into_anyhow("writing Shell profile"))?;
                            if let Some(mode) = file
                                .desired
                                .as_ref()
                                .and_then(|identity| identity.unix_mode)
                            {
                                self.io().set_mode(&file.destination, mode).await.map_err(
                                    |error| error.into_anyhow("setting Shell profile mode"),
                                )?;
                            }
                        }
                        if file.ownership == ShellProfileFileOwnershipV1::SentinelBlock
                            && observe_shell_profile_block_hash(self.host(), &file.destination)
                                .await?
                                != file.desired_block_hash
                        {
                            bail!("Shell profile sentinel write did not match its action");
                        }
                    }
                }
                PreparedShellAction::Create(resources) => {
                    for resource in resources {
                        apply_prepared_launcher_resource(&self.io(), resource).await?;
                    }
                }
                PreparedShellAction::Update(resources) => {
                    for resource in resources {
                        if observe_launcher_resource(self.host(), &resource.previous).await?
                            != LauncherObservation::Exact
                        {
                            bail!("Shell launcher changed before transactional update");
                        }
                        self.io()
                            .rename(resource.previous.destination(), &resource.rollback)
                            .await
                            .map_err(|error| {
                                error.into_anyhow("moving previous Shell launcher to rollback")
                            })?;
                        apply_prepared_launcher_resource(&self.io(), &resource.desired).await?;
                    }
                }
                PreparedShellAction::Remove(resources) => {
                    for resource in resources {
                        if observe_launcher_resource(self.host(), &resource.previous).await?
                            != LauncherObservation::Exact
                        {
                            bail!("Shell launcher changed before transactional removal");
                        }
                        self.io()
                            .rename(resource.previous.destination(), &resource.rollback)
                            .await
                            .map_err(|error| {
                                error.into_anyhow("moving removed Shell launcher to rollback")
                            })?;
                    }
                }
            }
            journal.applied.push(action.action_id.clone());
            save_shell_operation_journal(&self.io(), &self.context().shine_dir, &journal).await?;
        }
        Ok(Some(ShellOperationExecutionV1 {
            operation_id: journal.action_ir.operation_id,
            _operation_guard: operation_guard,
        }))
    }
}
