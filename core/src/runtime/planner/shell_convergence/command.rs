//! Per-command convergence after shared category resources have been assessed.
mod rendered;
use super::*;
use rendered::{RenderedCommandState, ShellCommandSource};
impl<H: FileSystemObservationHost> CoreRuntime<H> {
    pub(super) async fn plan_shell_command(
        &self,
        request: &ShellPlanRequest,
        category: &crate::runtime::ShellCategory,
        file: &crate::runtime::ShellFile,
        manifest: &ShellManifest,
        snapshot: SharedSnapshotAssessment,
        planning: &mut ShellPlanning,
    ) -> Result<()> {
        let state = &mut planning.state;

        let canonical = format!("shell/{}/{}", category.name, file.command_name);
        let entry = manifest.find(&canonical);
        let link = command_path_for_name(&self.context().bin_dir, file.command_name.as_ref());
        let exists = self.host().metadata(&link).await.is_ok();
        if request.operation != LifecycleOperation::Install && entry.is_none() && !exists {
            return Ok(());
        }
        let mut file_permissions = PermissionAccumulator::default();
        if request.operation == LifecycleOperation::Uninstall {
            file_permissions.declaration_without_opaque_code(
                file.permissions.as_ref(),
                "shell_permission_declaration_missing",
            );
        } else {
            file_permissions.declaration(
                file.permissions.as_ref(),
                "shell_permission_declaration_missing",
            );
        }
        capture_shell_inputs(
            self.context(),
            &request.input_versions,
            file,
            state,
            &mut file_permissions,
        )?;
        let probe = crate::runtime::shell::probe_shell_launcher(
            self.host(),
            self.context(),
            &category.name,
            &file.command_name,
            entry,
        )
        .await?;
        let managed = !probe.resources.is_empty() && probe.conflicts.is_empty();
        let source = self.shell_deployment_source_path(&category.name, &file.source_rel);
        let rendered = self.shell_rendered_path(&category.name, &file.source_rel);
        let logical_source = format!("shell/{}/{}", category.name, logical_path(&file.source_rel));
        let desired_source = self
            .presets()
            .get(&logical_source)
            .context("missing Shell source")?;
        let layout = self.shell_source_layout(&category.name, file, desired_source);
        let effective_transforms = &layout.transforms;
        state.public(
            format!("desired:{logical_source}"),
            sha256_hex(desired_source),
        )?;
        capture_path_state(self.host(), state, format!("source:{canonical}"), &source).await?;
        let rendered_current = match self
            .plan_shell_command_rendered(
                ShellCommandSource {
                    canonical: &canonical,
                    logical: &logical_source,
                    source: &source,
                    rendered: &rendered,
                    transforms: effective_transforms,
                    bytes: desired_source,
                },
                planning,
                &mut file_permissions,
            )
            .await?
        {
            RenderedCommandState::Current => true,
            RenderedCommandState::Outdated => false,
            RenderedCommandState::Blocked => {
                planning.permissions.merge(file_permissions);
                return Ok(());
            }
        };
        if !effective_transforms.is_empty() {
            if planning
                .deployment_inputs
                .unrecorded
                .consumes(
                    self.host(),
                    &self.context().bin_dir,
                    manifest,
                    &rendered,
                    Some(category),
                )
                .await?
            {
                planning.steps.push(
                    PlanStepV1::new(&canonical, Some("rendered-output"), PlanActionV1::Blocked)
                        .with_diagnostic_code("shell_shared_render_requires_category"),
                );
                return Ok(());
            }
            let peers = self.rendered_consumers(manifest, &rendered).await?;
            planning.state.bytes(
                format!("render-consumers:{canonical}"),
                Some(&serde_json::to_vec(&peers)?),
            )?;
            let mut group = BTreeSet::from([format!("{}/{}", category.name, file.command_name)]);
            for peer in peers {
                let name = format!("{}/{}", peer.category, peer.command);
                if peer.category == category.name
                    && category
                        .files
                        .iter()
                        .any(|f| f.command_name == peer.command)
                {
                    group.insert(name);
                } else if !rendered_current
                    || !self.same_rendering(peer, &source, effective_transforms)
                {
                    planning.steps.push(
                        PlanStepV1::new(&canonical, Some("rendered-output"), PlanActionV1::Blocked)
                            .with_diagnostic_code("shell_shared_render_requires_category"),
                    );
                    planning.permissions.merge(file_permissions);
                    return Ok(());
                }
            }
            // Identical output today does not make different transform
            // pipelines compatible after the next source or user Env edit.
            let first = planning
                .renderings
                .entry(crate::install::manifest::claim_key(&rendered))
                .or_insert_with(|| crate::runtime::ShellScriptTemplate {
                    display_name: format!("{}/{}", category.name, file.command_name),
                    source_path: source.clone(),
                    rendered_path: rendered.clone(),
                    transforms: effective_transforms.clone(),
                });
            if first.rendered_path != rendered
                || first.source_path != source
                || first.transforms != *effective_transforms
            {
                planning.steps.push(
                    PlanStepV1::new(&canonical, Some("rendered-output"), PlanActionV1::Blocked)
                        .with_diagnostic_code("shell_rendering_conflict"),
                );
                planning.permissions.merge(file_permissions);
                return Ok(());
            }
            group.insert(first.display_name.clone());
            if group.len() > 1 {
                let groups = &mut planning.deployment_inputs.render_groups;
                groups.retain(|other| {
                    if other.is_disjoint(&group) {
                        return true;
                    }
                    group.extend(other.iter().cloned());
                    false
                });
                groups.push(group);
            }
        }
        let ShellPlanning {
            state,
            permissions,
            steps,
            typed_launcher_transaction,
            ..
        } = planning;
        let delivery = self.desired_shell_delivery(&category.name, file, layout)?;
        let desired_spec = &delivery.spec;
        let desired_resources = prepare_launcher_resources(&self.context().bin_dir, desired_spec);
        let mut all_launcher_resources_absent = true;
        for (index, resource) in desired_resources.iter().enumerate() {
            capture_path_state(
                self.host(),
                state,
                format!("launcher:{canonical}:{index}"),
                resource.destination(),
            )
            .await?;
            all_launcher_resources_absent &=
                self.host().metadata(resource.destination()).await.is_err();
        }
        let mut link_current = exists && managed;
        for resource in &desired_resources {
            link_current &= prepared_launcher_resource_is_exact(self.host(), resource).await?;
        }
        let source_current = if self.context().is_external_presets
            && self.context().external_shell_mode == ExternalShellMode::Live
        {
            true
        } else {
            match self.host().metadata(&source).await {
                Ok(metadata) if metadata.kind == FileKind::File => {
                    self.host()
                        .read(&source)
                        .await
                        .map_err(|error| error.into_anyhow("reading Shell deployment source"))?
                        .as_slice()
                        == desired_source
                }
                Ok(_) => false,
                Err(error) if error.is_not_found() => false,
                Err(error) => {
                    return Err(error.into_anyhow("inspecting Shell deployment source"));
                }
            }
        };
        let manifest_current = entry.is_some_and(|entry| delivery.receipt_is_current(entry));
        let current = link_current && source_current && rendered_current && manifest_current;
        let mut action = if exists && !managed && !request.force {
            PlanActionV1::Blocked
        } else if !exists {
            PlanActionV1::Create
        } else if current {
            PlanActionV1::None
        } else {
            PlanActionV1::Update
        };
        if action == PlanActionV1::Create && !all_launcher_resources_absent {
            action = PlanActionV1::Blocked;
        }
        // Keep the command-local action unchanged. A shared replacement still
        // delivers code, and an interrupted category upgrade may owe a receipt.
        let shared_effect = match (action, snapshot) {
            (PlanActionV1::None, SharedSnapshotAssessment::Replacing) => {
                Some(("shared-category-code", PlanActionV1::Preserve))
            }
            (PlanActionV1::None, SharedSnapshotAssessment::Current(digest))
                if entry.is_some_and(|e| !e.snapshot_receipt_current(desired_source, digest)) =>
            {
                Some(("snapshot-receipt", PlanActionV1::Update))
            }
            _ => None,
        };
        if request.operation != LifecycleOperation::Uninstall
            && (action != PlanActionV1::None || shared_effect.is_some())
            && !self.shell_command_trusted(category, file)?
        {
            steps.push(
                PlanStepV1::new(
                    &canonical,
                    Some("external-code-trust"),
                    PlanActionV1::Blocked,
                )
                .with_diagnostic_code(
                    if self.context().external_shell_mode == ExternalShellMode::Live {
                        "shell_live_requires_development_trust"
                    } else {
                        "shell_external_code_not_allowed"
                    },
                ),
            );
            if action != PlanActionV1::None {
                permissions.merge(file_permissions);
            }
            return Ok(());
        }
        if let Some((resource, effect)) = shared_effect {
            steps.push(PlanStepV1::new(&canonical, Some(resource), effect));
            return Ok(());
        }
        let first_time_creation = request.operation == LifecycleOperation::Install
            && action == PlanActionV1::Create
            && entry.is_none()
            && all_launcher_resources_absent;
        let mut managed_update = false;
        let mut rollback_occupied = false;
        let mut managed_update_permissions = Vec::new();
        // A normal install can transition a verified receipt. It cannot silently
        // switch an unrecorded launcher or repair drift from a recorded one.
        let mut requires_replacement = false;
        if action == PlanActionV1::Update && managed && !link_current {
            let previous_resources = probe.resources;
            if request.operation == LifecycleOperation::Install && !request.force {
                requires_replacement = match entry {
                    Some(entry) => {
                        prepare_launcher_resources(
                            &self.context().bin_dir,
                            &shell_link_spec_from_manifest_entry(entry)?,
                        ) != previous_resources
                    }
                    None => true,
                };
            }
            if requires_replacement {
                action = PlanActionV1::Blocked;
            } else if previous_resources.len() == desired_resources.len()
                && previous_resources
                    .iter()
                    .zip(&desired_resources)
                    .all(|(previous, desired)| previous.destination() == desired.destination())
            {
                let mut previous_exact = true;
                let mut changed_resource = false;
                for (index, (previous, desired)) in previous_resources
                    .iter()
                    .zip(&desired_resources)
                    .enumerate()
                {
                    previous_exact &=
                        prepared_launcher_resource_is_exact(self.host(), previous).await?;
                    if previous == desired {
                        continue;
                    }
                    changed_resource = true;
                    let rollback = managed_file_rollback_path(previous.destination());
                    capture_path_state(
                        self.host(),
                        state,
                        format!("launcher-rollback:{canonical}:{index}"),
                        &rollback,
                    )
                    .await?;
                    rollback_occupied |= self.host().metadata(&rollback).await.is_ok();
                    for (access, path) in [
                        (
                            FilesystemAccessV1::Remove,
                            previous.destination().to_path_buf(),
                        ),
                        (FilesystemAccessV1::Write, rollback.clone()),
                        (FilesystemAccessV1::Remove, rollback),
                    ] {
                        let purpose = if path == previous.destination() {
                            FilesystemPurposeV1::Installation
                        } else {
                            FilesystemPurposeV1::Recovery
                        };
                        managed_update_permissions.push((access, path, purpose));
                    }
                }
                managed_update = previous_exact && changed_resource;
                if managed_update {
                    planning.deployment_inputs.launchers.insert(
                        canonical.clone(),
                        crate::runtime::shell_action_executor::PreviousLauncher {
                            receipt: entry.cloned(),
                            resources: previous_resources,
                        },
                    );
                } else {
                    action = PlanActionV1::Blocked;
                }
            } else {
                action = PlanActionV1::Blocked;
            }
        }
        if managed_update && rollback_occupied {
            action = PlanActionV1::Blocked;
        }
        if managed_update && !rollback_occupied {
            for (access, path, purpose) in managed_update_permissions {
                file_permissions.implicit_for(
                    PermissionV1::Filesystem {
                        access,
                        path: review_path(self.context(), &path),
                    },
                    purpose,
                    &canonical,
                );
            }
        }
        *typed_launcher_transaction |=
            first_time_creation || (managed_update && !rollback_occupied);
        if matches!(action, PlanActionV1::Create | PlanActionV1::Update) {
            for resource in &desired_resources {
                add_shell_typed_permissions(
                    self.context(),
                    &mut file_permissions,
                    resource.destination(),
                    request.operation,
                    FilesystemPurposeV1::Installation,
                    &canonical,
                );
            }
            if !(self.context().is_external_presets
                && self.context().external_shell_mode == ExternalShellMode::Live)
            {
                add_shell_typed_permissions(
                    self.context(),
                    &mut file_permissions,
                    &source,
                    request.operation,
                    FilesystemPurposeV1::Maintenance,
                    &canonical,
                );
            }
            if !delivery.layout.transforms.is_empty() {
                add_shell_typed_permissions(
                    self.context(),
                    &mut file_permissions,
                    &rendered,
                    request.operation,
                    FilesystemPurposeV1::Installation,
                    &canonical,
                );
            }
        }
        let mut step = PlanStepV1::new(&canonical, None::<String>, action);
        if action == PlanActionV1::Blocked {
            step = step.with_diagnostic_code(if requires_replacement {
                "shell_legacy_launcher_requires_replacement"
            } else if rollback_occupied {
                "shell_launcher_rollback_occupied"
            } else if !all_launcher_resources_absent && !exists {
                "shell_launcher_resource_conflict"
            } else {
                "shell_foreign_launcher_conflict"
            });
        } else if managed_update {
            step = step.with_diagnostic_code("shell_managed_launcher_update_transaction");
        } else if exists && !managed && request.force {
            step = step.with_diagnostic_code("shell_foreign_launcher_override");
        } else if request.force && action == PlanActionV1::Update {
            step = step.with_diagnostic_code("shell_forced_reconciliation");
        }
        steps.push(step);
        if action != PlanActionV1::None {
            permissions.merge(file_permissions);
        }
        Ok(())
    }
}
