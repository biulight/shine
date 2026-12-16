//! Install and upgrade phases, in the original effect and persistence order.
use super::*;

impl<H: FileSystemHost + PrivilegedFileSystemHost> CoreRuntime<H> {
    pub(super) async fn select_shell_deployment(
        &self,
        request: &ShellLifecycleRequest,
    ) -> Result<ShellDeploymentSelection> {
        // Future-version rejection is deliberately the first stateful check.
        let manifest_before =
            load_shell_manifest_with_host(self.host(), &self.context().shine_dir).await?;
        let selection = request
            .target
            .as_deref()
            .map(parse_shell_lifecycle_target)
            .transpose()?;
        let category_filter = selection.as_ref().map(|target| target.category);
        let mut categories = self.shell_categories(category_filter)?;
        let category_found = !categories.is_empty();
        if let Some(target) = &selection
            && let Some(command) = target.command
        {
            for category in &mut categories {
                category.files.retain(|file| file.command_name == command);
            }
            categories.retain(|category| !category.files.is_empty());
        }
        if categories.is_empty() {
            if let Some(target) = &request.target {
                if category_found
                    && selection
                        .as_ref()
                        .is_some_and(|value| value.command.is_some())
                {
                    bail!("shell preset command not found: {target}");
                }
                let category = selection
                    .as_ref()
                    .map_or(target.as_str(), |value| value.category);
                bail!("shell preset category not found: {category}");
            }
            bail!("no shell preset categories found");
        }
        self.validate_shell_snapshot(&categories)?;
        let specs = self.shell_link_specs(&categories).await?;
        let planned_links = specs
            .iter()
            .map(|spec| {
                let command = spec.link_name.to_string_lossy().to_string();
                (
                    command,
                    command_path_for_name(&self.context().bin_dir, &spec.link_name),
                    spec.source.clone(),
                )
            })
            .collect::<Vec<_>>();
        let mut names = BTreeSet::new();
        for (command, _, _) in &planned_links {
            if !names.insert(command.clone()) {
                bail!("duplicate requested shell command: {command}");
            }
        }

        let scope = ShellManifestUpdateScope::for_selection(selection.as_ref());
        Ok(ShellDeploymentSelection {
            targets: ShellDeploymentTargets {
                manifest_before,
                categories,
                planned_links,
                scope,
            },
            specs,
        })
    }

    pub(super) fn preview_shell_deployment(
        &self,
        selected: ShellDeploymentSelection,
        operation: LifecycleOperation,
    ) -> Result<ShellLifecycleReport> {
        let ShellDeploymentTargets {
            categories,
            planned_links,
            ..
        } = selected.targets;
        let mut lifecycle = LifecycleResultV1::new(operation, true);
        for category in &categories {
            for file in &category.files {
                let mut effects = vec![
                    LifecycleEffect::ResourceWritePreviewed,
                    LifecycleEffect::ReceiptWritePreviewed,
                ];
                if !self.context().is_external_presets
                    || self.context().external_shell_mode == ExternalShellMode::Snapshot
                {
                    effects.push(LifecycleEffect::CacheWritePreviewed);
                }
                lifecycle.push(LifecycleOutcomeV1::new(
                    format!("shell/{}/{}", category.name, file.command_name),
                    None::<String>,
                    LifecycleStatus::Previewed,
                    effects,
                ));
            }
        }
        Ok(ShellLifecycleReport {
            categories,
            cache: ShellCacheReport::default(),
            snapshots_updated: 0,
            templates: ShellTemplateReport::default(),
            links: empty_link_report(),
            profile: None,
            source_commands: Vec::new(),
            planned_links,
            lifecycle,
        })
    }

    pub(super) async fn prepare_shell_delivery(
        &self,
        selected: ShellDeploymentSelection,
        request: &ShellLifecycleRequest,
        operation: LifecycleOperation,
    ) -> Result<PreparedShellDelivery> {
        let ShellDeploymentSelection { targets, specs } = selected;
        let ShellDeploymentTargets {
            manifest_before,
            categories,
            planned_links,
            scope,
        } = targets;
        let (cache_replacements, cache, cache_receipts) = if self.context().is_external_presets {
            (Vec::new(), ShellCacheReport::default(), BTreeMap::new())
        } else {
            self.prepare_shell_cache_replacements(&categories, &manifest_before, request.force)
                .await?
        };
        let (transactional_snapshot_categories, snapshots_updated) = self
            .prepare_shell_snapshots(&categories, &manifest_before)
            .await?;
        let mut applicable_specs = Vec::new();
        let mut foreign_commands = BTreeSet::new();
        let mut links = empty_link_report();
        if operation == LifecycleOperation::Upgrade {
            for spec in &specs {
                let command = spec.link_name.to_string_lossy().to_string();
                let category = categories
                    .iter()
                    .find(|category| {
                        category
                            .files
                            .iter()
                            .any(|file| file.command_name == command)
                    })
                    .map(|category| category.name.as_str())
                    .unwrap_or_default();
                let target = format!("shell/{category}/{command}");
                // The planner includes the receipt's old paths when sources move.
                // Reuse that ownership boundary instead of dropping valid launchers.
                let roots = self.shell_managed_roots(category, manifest_before.find(&target));
                let probe = unlink_managed_command_with_host(
                    &self.io(),
                    &self.context().bin_dir,
                    &spec.link_name,
                    &roots,
                    true,
                )
                .await?;
                let link_path = command_path_for_name(&self.context().bin_dir, &spec.link_name);
                let stale_symlink = self
                    .host()
                    .metadata(&link_path)
                    .await
                    .is_ok_and(|metadata| metadata.kind == FileKind::Symlink);
                if !probe.skipped.is_empty() && !stale_symlink {
                    foreign_commands.insert(command);
                    links.conflicts.push(LinkConflict {
                        link_path,
                        source: spec.source.clone(),
                        kind: LinkConflictKind::ExistingEntry,
                    });
                } else {
                    applicable_specs.push(spec.clone());
                }
            }
        } else {
            applicable_specs.extend(specs.iter().cloned());
        }
        let mut legacy_specs = Vec::new();
        let mut launcher_creations = Vec::new();
        let mut launcher_updates = Vec::new();
        for spec in applicable_specs {
            let command = spec.link_name.to_string_lossy().to_string();
            let category = categories
                .iter()
                .find(|category| {
                    category
                        .files
                        .iter()
                        .any(|file| file.command_name == command)
                })
                .context("Shell launcher category disappeared before execution")?;
            let file = category
                .files
                .iter()
                .find(|file| file.command_name == command)
                .context("Shell launcher command disappeared before execution")?;
            let target = format!("shell/{}/{}", category.name, command);
            let resources = prepare_launcher_resources(&self.context().bin_dir, &spec);
            let desired_receipt = if let Some(receipt) = cache_receipts.get(&target) {
                receipt.clone()
            } else if transactional_snapshot_categories.contains(&category.name) {
                self.desired_shell_manifest_entry(category, file)?
            } else {
                self.shell_manifest_entry(category, file).await?
            };
            let all_absent = if operation == LifecycleOperation::Install
                && manifest_before.find(&target).is_none()
            {
                let mut absent = true;
                for resource in &resources {
                    match self.host().metadata(resource.destination()).await {
                        Err(error) if error.is_not_found() => {}
                        Ok(_) => absent = false,
                        Err(error) => {
                            return Err(error.into_anyhow("inspecting Shell launcher creation"));
                        }
                    }
                }
                absent
            } else {
                false
            };
            if all_absent {
                launcher_creations.push((target, spec, desired_receipt));
            } else if let Some(previous_receipt) = manifest_before.find(&target)
                && *previous_receipt != desired_receipt
            {
                let previous_spec = shell_link_spec_from_manifest_entry(previous_receipt)?;
                let previous_resources =
                    prepare_launcher_resources(&self.context().bin_dir, &previous_spec);
                let same_shape = previous_resources.len() == resources.len()
                    && previous_resources
                        .iter()
                        .zip(&resources)
                        .all(|(previous, desired)| previous.destination() == desired.destination());
                let mut exact = same_shape;
                let mut changed = false;
                let mut rollback_absent = true;
                if same_shape {
                    for (previous, desired) in previous_resources.iter().zip(&resources) {
                        exact &= prepared_launcher_resource_is_exact(self.host(), previous).await?;
                        if previous != desired {
                            changed = true;
                            let rollback = managed_file_rollback_path(previous.destination());
                            match self.host().metadata(&rollback).await {
                                Err(error) if error.is_not_found() => {}
                                Ok(_) => rollback_absent = false,
                                Err(error) => {
                                    return Err(error
                                        .into_anyhow("inspecting Shell launcher rollback path"));
                                }
                            }
                        }
                    }
                }
                if exact && changed && rollback_absent {
                    launcher_updates.push((
                        target,
                        previous_receipt.clone(),
                        spec,
                        desired_receipt,
                    ));
                } else {
                    legacy_specs.push(spec);
                }
            } else {
                legacy_specs.push(spec);
            }
        }
        let applied = link_executables_with_host(
            &self.io(),
            &self.context().bin_dir,
            &legacy_specs,
            request.force,
        )
        .await?;
        if (!applied.created.is_empty() || !applied.overwritten.is_empty())
            && let Some(check) = &self.configuration_check
        {
            check.record_unlocked_change();
        }
        links.created.extend(applied.created);
        links.skipped.extend(applied.skipped);
        links.conflicts.extend(applied.conflicts);
        links.overwritten.extend(applied.overwritten);
        Ok(PreparedShellDelivery {
            targets: ShellDeploymentTargets {
                manifest_before,
                categories,
                planned_links,
                scope,
            },
            cache_replacements,
            cache_receipts,
            transactional_snapshot_categories,
            snapshots_updated,
            cache,
            links,
            launcher_creations,
            launcher_updates,
            foreign_commands,
        })
    }

    pub(super) async fn apply_shell_delivery(
        &self,
        prepared: PreparedShellDelivery,
        request: &ShellLifecycleRequest,
        approval: &PlanApprovalV1,
        rendered_inputs: &RenderedInputs,
    ) -> Result<AppliedShellDelivery> {
        let PreparedShellDelivery {
            targets,
            cache_replacements,
            cache_receipts,
            transactional_snapshot_categories,
            snapshots_updated,
            cache,
            mut links,
            launcher_creations,
            launcher_updates,
            foreign_commands,
        } = prepared;
        let ShellDeploymentTargets {
            manifest_before,
            categories,
            planned_links,
            scope,
        } = targets;
        let launcher_creation_refs = launcher_creations
            .iter()
            .map(|(target, spec, receipt)| ShellLauncherCreation {
                target: target.clone(),
                spec,
                receipt: receipt.clone(),
            })
            .collect::<Vec<_>>();
        let launcher_update_refs = launcher_updates
            .iter()
            .map(
                |(target, previous_receipt, desired_spec, desired_receipt)| ShellLauncherUpdate {
                    target: target.clone(),
                    previous_receipt: previous_receipt.clone(),
                    desired_spec,
                    desired_receipt: desired_receipt.clone(),
                },
            )
            .collect::<Vec<_>>();
        let mut manifest_categories = categories.clone();
        for category in &mut manifest_categories {
            category
                .files
                .retain(|file| !foreign_commands.contains(&file.command_name));
        }
        let mut snapshot_replacements = Vec::new();
        let mut planned_manifest = manifest_before.clone();
        for category in &manifest_categories {
            if !transactional_snapshot_categories.contains(&category.name) {
                continue;
            }
            let files = self.shell_snapshot_files(&category.name);
            let mut receipt_transitions = Vec::new();
            for file in &category.files {
                let target = format!("shell/{}/{}", category.name, file.command_name);
                receipt_transitions.push(ShellReceiptTransition {
                    target: target.clone(),
                    previous: manifest_before.find(&target).cloned(),
                    desired: self.desired_shell_manifest_entry(category, file)?,
                });
            }
            let destination = self
                .context()
                .shine_dir
                .join("installed/shell")
                .join(&category.name);
            let previous = crate::runtime::shell_action_executor::collect_shell_tree_for_action(
                self.host(),
                &destination,
            )
            .await?;
            if let Some(files) = &previous {
                let old = manifest_before
                    .verified_snapshot_digest(&category.name, &destination, files)?
                    .context("unverified previous Shell snapshot")?;
                if scope == ShellManifestUpdateScope::Commands {
                    let new = self.shell_snapshot_digest(&category.name)?;
                    let inventory = self.shell_snapshot_identities(&category.name);
                    // Transfer only inventory evidence. The sibling must already prove
                    // the old tree and still consume the same file with the same bytes.
                    for sibling in &mut planned_manifest.entries {
                        if sibling.category != category.name
                            || sibling.snapshot_digest != Some(old)
                            || old == new
                            || category
                                .files
                                .iter()
                                .any(|f| f.command_name == sibling.command)
                        {
                            continue;
                        }
                        let relative = sibling.source_path.strip_prefix(&destination)?;
                        if inventory
                            .get(relative)
                            .is_none_or(|(hash, _)| *hash != sibling.content_hash)
                        {
                            continue;
                        }
                        let previous = sibling.clone();
                        sibling.snapshot_digest = Some(new);
                        receipt_transitions.push(ShellReceiptTransition {
                            target: canonical_target(sibling),
                            previous: Some(previous),
                            desired: sibling.clone(),
                        });
                    }
                }
            }
            snapshot_replacements.push(ShellSnapshotReplacement {
                target: format!("shell/{}", category.name),
                destination,
                previous,
                files,
                receipt_transitions,
            });
        }
        let (rendered_replacements, templates) = self
            .prepare_shell_rendered_replacements(
                &manifest_categories,
                &manifest_before,
                &cache_receipts,
                request.force,
                rendered_inputs,
            )
            .await?;
        let profile_reconciliations = {
            let mut planned_entries = Vec::new();
            for category in &manifest_categories {
                for file in &category.files {
                    let target = format!("shell/{}/{}", category.name, file.command_name);
                    let entry = if let Some(receipt) = cache_receipts.get(&target) {
                        receipt.clone()
                    } else if transactional_snapshot_categories.contains(&category.name) {
                        self.desired_shell_manifest_entry(category, file)?
                    } else {
                        self.shell_manifest_entry(category, file).await?
                    };
                    planned_entries.push(entry);
                }
            }
            planned_manifest.replace_selection(scope, &manifest_categories, planned_entries);
            let files = self
                .shell_profile_files_for_manifest(&planned_manifest, false)
                .await?;
            self.prepare_shell_profile_reconciliation(
                &manifest_before,
                &planned_manifest,
                false,
                &[],
                files,
            )
            .await?
        };
        let shell_execution = self
            .reconcile_shell_launchers_approved(
                ShellSharedReplacements {
                    caches: &cache_replacements,
                    snapshots: &snapshot_replacements,
                    rendered_files: &rendered_replacements,
                    rendered_removals: &[],
                    cache_removals: &[],
                    snapshot_removals: &[],
                    profiles: &profile_reconciliations,
                },
                &launcher_creation_refs,
                &launcher_update_refs,
                &[],
                &[],
                approval,
            )
            .await?;
        links.created.extend(
            launcher_creations.iter().map(|(_, spec, _)| {
                command_path_for_name(&self.context().bin_dir, &spec.link_name)
            }),
        );
        links
            .overwritten
            .extend(launcher_updates.iter().map(|(_, _, spec, _)| {
                command_path_for_name(&self.context().bin_dir, &spec.link_name)
            }));
        let manifest_after = self
            .update_shell_manifest_unlocked(
                &manifest_categories,
                scope,
                &manifest_before,
                planned_manifest,
            )
            .await?;
        if let Some(execution) = &shell_execution {
            self.mark_shell_launcher_receipt_committed(execution)
                .await?;
            self.commit_shell_launcher_operation(execution).await?;
        } else if manifest_after != manifest_before
            && let Some(check) = &self.configuration_check
        {
            check.record_unlocked_change();
        }
        let profile = {
            let managed = crate::runtime::managed_shell_profile_path(
                &self.context().shine_dir,
                self.context().shell,
            );
            let managed_changed = profile_reconciliations
                .iter()
                .any(|profile| profile.files.iter().any(|file| file.destination == managed));
            let updated_config = profile_reconciliations.iter().find_map(|profile| {
                profile
                    .files
                    .iter()
                    .find(|file| file.ownership == ShellProfileFileOwnershipV1::SentinelBlock)
                    .map(|file| file.destination.clone())
            });
            ShellConfigUpdate {
                profile_updated: managed_changed,
                config_status: updated_config.map_or(
                    PathUpdateStatus::AlreadyConfigured,
                    PathUpdateStatus::Updated,
                ),
            }
        };
        Ok(AppliedShellDelivery {
            manifest_after,
            targets: ShellDeploymentTargets {
                manifest_before,
                categories,
                planned_links,
                scope,
            },
            snapshots_updated,
            cache,
            templates,
            links,
            profile,
        })
    }
}
