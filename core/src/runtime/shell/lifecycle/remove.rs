//! Uninstall selection, per-resource preparation, apply and cleanup.
use super::*;
use crate::runtime::launcher::{ManagedLauncherProbe, SnapshotDependency};

impl<H: FileSystemObservationHost> CoreRuntime<H> {
    // A category uninstall can select receipts and legacy launchers together.
    // In that case only admit complete launchers for the verified snapshot's
    // declared scripts. Never widen removal to other roots or categories.
    pub(in crate::runtime) async fn legacy_shell_removal_candidates(
        &self,
        selection: Option<ShellTarget<'_>>,
        manifest: &ShellManifest,
        mixed: bool,
    ) -> Result<Vec<(String, String, ManagedLauncherProbe)>> {
        let mut candidates = Vec::new();
        if mixed && selection.is_some_and(|target| target.command.is_some()) {
            return Ok(candidates);
        }
        for category in self.shell_categories_or_missing(selection.map(|target| target.category))? {
            let name = &category.name;
            let (roots, legacy) = if mixed {
                if !manifest.entries.iter().any(|entry| entry.category == *name) {
                    continue;
                }
                let Some(installed) = self.verified_shell_snapshot(name, manifest).await? else {
                    continue;
                };
                if installed.is_empty() {
                    continue;
                }
                let root = self.context().shine_dir.join("installed/shell").join(name);
                let consumers = self
                    .legacy_snapshot_consumers(name, manifest, &installed)
                    .await?;
                (vec![root], Some((installed, consumers)))
            } else {
                (planned_shell_managed_roots(self.context(), name), None)
            };
            for file in category.files {
                let command = file.command_name;
                if selection
                    .and_then(|target| target.command)
                    .is_some_and(|target| target != command)
                    || manifest.find(&format!("shell/{name}/{command}")).is_some()
                {
                    continue;
                }
                if let Some((installed, consumers)) = &legacy {
                    let Some(SnapshotDependency::Source(source)) = consumers.get(&command) else {
                        continue;
                    };
                    if *source != file.source_rel
                        || !installed.iter().any(|old| old.relative_path == *source)
                    {
                        continue;
                    }
                }
                let probe = probe_managed_command_with_host(
                    self.host(),
                    &self.context().bin_dir,
                    command.as_ref(),
                    &roots,
                )
                .await?;
                if !probe.resources.is_empty() || (!mixed && !probe.conflicts.is_empty()) {
                    candidates.push((name.clone(), command, probe));
                }
            }
        }
        Ok(candidates)
    }
}

impl<H: FileSystemHost + PrivilegedFileSystemHost> CoreRuntime<H> {
    pub(super) async fn select_shell_removal(
        &self,
        request: &ShellUninstallRequest,
    ) -> Result<ShellRemovalSelection> {
        let manifest =
            load_shell_manifest_with_host(self.host(), &self.context().shine_dir).await?;
        let selection = request
            .target
            .as_deref()
            .map(parse_shell_lifecycle_target)
            .transpose()?;
        let mut targets = manifest
            .entries
            .iter()
            .filter(|entry| {
                selection.as_ref().is_none_or(|target| {
                    entry.category == target.category
                        && target
                            .command
                            .is_none_or(|command| entry.command == command)
                })
            })
            .map(|entry| (entry.category.clone(), entry.command.clone()))
            .collect::<BTreeSet<_>>();
        let mut legacy_launcher_removals = Vec::new();
        for (category, command, probe) in self
            .legacy_shell_removal_candidates(selection, &manifest, !targets.is_empty())
            .await?
        {
            if !probe.resources.is_empty() {
                legacy_launcher_removals.push(ShellLegacyLauncherRemoval {
                    target: format!("shell/{category}/{command}"),
                    resources: probe.resources,
                });
            }
            targets.insert((category, command));
        }
        if let Some(target) = &request.target
            && targets.is_empty()
        {
            bail!("shell command is not installed: {target}");
        }

        let categories_removed = targets
            .iter()
            .map(|(category, _)| category.clone())
            .filter(|category| {
                !manifest.entries.iter().any(|entry| {
                    entry.category == *category
                        && !targets.contains(&(entry.category.clone(), entry.command.clone()))
                })
            })
            .collect::<BTreeSet<_>>();
        Ok(ShellRemovalSelection {
            manifest,
            legacy_launcher_removals,
            targets,
            categories_removed,
            whole_shell: selection.is_none(),
        })
    }

    pub(super) async fn prepare_shell_removal(
        &self,
        selection: ShellRemovalSelection,
        request: &ShellUninstallRequest,
        self_uninstall_profiles: Option<Vec<ShellProfilePreparedFile>>,
    ) -> Result<PreparedShellRemoval> {
        let ShellRemovalSelection {
            manifest,
            targets,
            whole_shell,
            ..
        } = &selection;
        let whole_shell = *whole_shell;
        let mut launcher_removals = Vec::new();
        if !request.dry_run {
            for (category, command) in targets {
                let target = format!("shell/{category}/{command}");
                let Some(entry) = manifest.find(&target).cloned() else {
                    continue;
                };
                let spec = shell_link_spec_from_manifest_entry(&entry)?;
                let resources = prepare_launcher_resources(&self.context().bin_dir, &spec);
                let mut exact = true;
                let mut rollback_absent = true;
                for resource in &resources {
                    exact &= prepared_launcher_resource_is_exact(self.host(), resource).await?;
                    let rollback = managed_file_rollback_path(resource.destination());
                    match self.host().metadata(&rollback).await {
                        Err(error) if error.is_not_found() => {}
                        Ok(_) => rollback_absent = false,
                        Err(error) => {
                            return Err(
                                error.into_anyhow("inspecting Shell launcher rollback path")
                            );
                        }
                    }
                }
                if exact && rollback_absent {
                    launcher_removals.push(ShellLauncherRemoval {
                        target,
                        previous_receipt: entry,
                    });
                }
            }
        }
        let transactional_targets = launcher_removals
            .iter()
            .map(|removal| removal.target.clone())
            .collect::<BTreeSet<_>>();
        let legacy_targets = selection
            .legacy_launcher_removals
            .iter()
            .map(|removal| removal.target.clone())
            .collect::<Vec<_>>();
        let rendered_removals = self
            .prepare_shell_rendered_removals(&selection, request)
            .await?;
        let RemovedShellTrees {
            cache_removals,
            snapshot_removals,
        } = self
            .prepare_shell_tree_removals(&selection, request, &legacy_targets)
            .await?;
        let profile_reconciliations = {
            let mut planned_manifest = manifest.clone();
            for (category, command) in targets {
                planned_manifest.remove_target(category, command);
            }
            let files = match self_uninstall_profiles {
                Some(files) => files,
                None => {
                    self.shell_profile_files_for_manifest(&planned_manifest, whole_shell)
                        .await?
                }
            };
            self.prepare_shell_profile_reconciliation(
                manifest,
                &planned_manifest,
                whole_shell,
                &legacy_targets,
                files,
            )
            .await?
        };
        Ok(PreparedShellRemoval {
            selection,
            launcher_removals,
            transactional_targets,
            legacy_targets,
            rendered_removals,
            cache_removals,
            snapshot_removals,
            profile_reconciliations,
        })
    }

    pub(super) async fn apply_shell_removal(
        &self,
        prepared: PreparedShellRemoval,
        request: &ShellUninstallRequest,
        approval: Option<&PlanApprovalV1>,
    ) -> Result<AppliedShellRemoval> {
        let PreparedShellRemoval {
            selection,
            launcher_removals,
            transactional_targets,
            legacy_targets,
            rendered_removals,
            cache_removals,
            snapshot_removals,
            profile_reconciliations,
        } = prepared;
        let ShellRemovalSelection {
            mut manifest,
            legacy_launcher_removals,
            targets,
            whole_shell,
            ..
        } = selection;
        let shell_execution = if let Some(approval) = approval {
            self.reconcile_shell_launchers_approved(
                ShellSharedReplacements {
                    deployment: None,
                    caches: &[],
                    snapshots: &[],
                    rendered_files: &[],
                    rendered_removals: &rendered_removals,
                    cache_removals: &cache_removals,
                    snapshot_removals: &snapshot_removals,
                    profiles: &profile_reconciliations,
                },
                &[],
                &[],
                &launcher_removals,
                &legacy_launcher_removals,
                approval,
            )
            .await?
        } else {
            None
        };
        let mut links = empty_unlink_report();
        let mut target_states = Vec::new();
        for (category, command) in &targets {
            let canonical = format!("shell/{category}/{command}");
            let entry = manifest.find(&canonical).cloned();
            let (managed, foreign) = if transactional_targets.contains(&canonical) {
                let entry = entry
                    .as_ref()
                    .context("transactional Shell launcher receipt disappeared")?;
                let spec = shell_link_spec_from_manifest_entry(entry)?;
                links.removed.extend(
                    prepare_launcher_resources(&self.context().bin_dir, &spec)
                        .into_iter()
                        .map(|resource| resource.destination().to_path_buf()),
                );
                (true, false)
            } else if legacy_targets.contains(&canonical) {
                links.removed.extend(
                    legacy_launcher_removals
                        .iter()
                        .find(|removal| removal.target == canonical)
                        .into_iter()
                        .flat_map(|removal| removal.resources.iter())
                        .map(|resource| resource.destination().to_path_buf()),
                );
                (true, false)
            } else if !request.dry_run
                && let Some(entry) = &entry
            {
                let spec = shell_link_spec_from_manifest_entry(entry)?;
                links.skipped.extend(
                    prepare_launcher_resources(&self.context().bin_dir, &spec)
                        .into_iter()
                        .map(|resource| resource.destination().to_path_buf()),
                );
                (false, true)
            } else {
                let roots = self.shell_managed_roots(category, entry.as_ref());
                let report = unlink_managed_command_with_host(
                    &self.io(),
                    &self.context().bin_dir,
                    std::ffi::OsStr::new(command),
                    &roots,
                    request.dry_run,
                )
                .await?;
                let managed = !report.removed.is_empty();
                let foreign = !report.skipped.is_empty();
                links.removed.extend(report.removed);
                links.skipped.extend(report.skipped);
                (managed, foreign)
            };
            target_states.push((category.clone(), command.clone(), managed, foreign));

            if !request.dry_run {
                manifest.remove_target(category, command);
            }
        }

        if !request.dry_run {
            self.check_pending_shell_outputs().await?;
            save_shell_manifest_with_host(&self.io(), &self.context().shine_dir, &manifest).await?;
            if let Some(execution) = &shell_execution {
                self.mark_shell_launcher_receipt_committed(execution)
                    .await?;
                self.commit_shell_launcher_operation(execution).await?;
            }
        }
        let cache_categories = if self.context().is_external_presets {
            snapshot_removals
                .iter()
                .filter_map(|removal| removal.target.strip_prefix("shell/").map(str::to_owned))
                .collect()
        } else {
            cache_removals
                .iter()
                .filter_map(|removal| removal.target.strip_prefix("shell/").map(str::to_owned))
                .collect()
        };
        let mut cache = ShellCacheReport::default();
        cache.removed.extend(
            cache_removals
                .iter()
                .flat_map(|removal| removal.files.iter().map(|(path, _)| path.clone())),
        );
        if !request.dry_run && request.purge && !self.context().is_external_presets {
            self.remove_empty_shell_roots(&cache.removed).await?;
        }
        let profile = {
            let mut changes = ShellProfileRemoval::default();
            for file in profile_reconciliations.iter().flat_map(|r| &r.files) {
                if !whole_shell {
                    changes.refreshed_paths.push(file.destination.clone());
                } else if file.ownership == ShellProfileFileOwnershipV1::SentinelBlock {
                    changes.config_paths.push(file.destination.clone());
                } else {
                    changes.managed_profiles.push(file.destination.clone());
                }
            }
            (whole_shell || !changes.refreshed_paths.is_empty()).then_some(changes)
        };

        Ok(AppliedShellRemoval {
            links,
            cache,
            profile,
            target_states,
            cache_categories,
        })
    }
    async fn prepare_shell_rendered_removals(
        &self,
        selection: &ShellRemovalSelection,
        request: &ShellUninstallRequest,
    ) -> Result<Vec<ShellRenderedFileRemoval>> {
        let ShellRemovalSelection {
            manifest, targets, ..
        } = selection;
        let mut rendered_removals = Vec::new();
        if !request.dry_run {
            for (destination, consumers) in self.released_shell_outputs(manifest, |entry| {
                targets.contains(&(entry.category.clone(), entry.command.clone()))
            }) {
                let (Some(metadata), _) = self.prepare_shell_output(&destination).await? else {
                    continue;
                };
                let previous = ShellFileIdentityV1 {
                    content_hash: crate::install::hash_content(
                        &self.host().read(&destination).await.map_err(|error| {
                            error.into_anyhow("reading Shell rendered-file removal target")
                        })?,
                    ),
                    unix_mode: metadata.unix_mode,
                };
                let previous_receipts = consumers
                    .into_iter()
                    .map(|entry| ShellReceiptRemoval {
                        target: format!("shell/{}/{}", entry.category, entry.command),
                        previous: entry.clone(),
                    })
                    .collect::<Vec<_>>();
                let target = previous_receipts
                    .first()
                    .map(|receipt| receipt.target.clone())
                    .context("Shell rendered-file removal has no receipt consumer")?;
                rendered_removals.push(ShellRenderedFileRemoval {
                    target,
                    destination,
                    previous,
                    previous_receipts,
                });
            }
        }
        Ok(rendered_removals)
    }

    async fn prepare_shell_tree_removals(
        &self,
        selection: &ShellRemovalSelection,
        request: &ShellUninstallRequest,
        legacy_targets: &[String],
    ) -> Result<RemovedShellTrees> {
        let ShellRemovalSelection {
            manifest,
            targets: selected,
            categories_removed,
            ..
        } = selection;
        let mut cache_removals = Vec::new();
        let mut snapshot_removals = Vec::new();
        let receipt_removals_for = |category: &str| {
            manifest
                .entries
                .iter()
                .filter(|entry| {
                    entry.category == category
                        && selected.contains(&(entry.category.clone(), entry.command.clone()))
                })
                .map(|entry| ShellReceiptRemoval {
                    target: format!("shell/{}/{}", entry.category, entry.command),
                    previous: entry.clone(),
                })
                .collect::<Vec<_>>()
        };
        if !self.context().is_external_presets {
            for category in categories_removed {
                let files = self.removable_shell_cache(category, manifest).await?;
                if !files.is_empty() {
                    cache_removals.push(ShellCacheRemoval {
                        target: format!("shell/{category}"),
                        files,
                        previous_receipts: receipt_removals_for(category),
                    });
                }
            }
        }
        for category in categories_removed {
            let Some(installed) = self.verified_shell_snapshot(category, manifest).await? else {
                continue;
            };
            if installed.is_empty()
                || self
                    .legacy_snapshot_consumers(category, manifest, &installed)
                    .await?
                    .keys()
                    .any(|command| !legacy_targets.contains(&format!("shell/{category}/{command}")))
            {
                continue;
            }
            let destination = self
                .context()
                .shine_dir
                .join("installed/shell")
                .join(category);
            if !request.dry_run {
                let rollback = shell_snapshot_rollback_path(&destination);
                match self.host().metadata(&rollback).await {
                    Err(error) if error.is_not_found() => {}
                    Ok(_) => bail!(
                        "Shell snapshot removal rollback path is occupied: {}",
                        rollback.display()
                    ),
                    Err(error) => {
                        return Err(error.into_anyhow("inspecting Shell snapshot removal rollback"));
                    }
                }
                anyhow::ensure!(
                    crate::runtime::shell_action_executor::collect_shell_tree_for_action(
                        self.host(),
                        &destination
                    )
                    .await?
                    .as_ref()
                        == Some(&installed),
                    "Shell snapshot changed before removal"
                );
            }
            snapshot_removals.push(ShellSnapshotRemoval {
                target: format!("shell/{category}"),
                destination,
                previous_files: installed,
                previous_receipts: receipt_removals_for(category),
            });
        }
        Ok(RemovedShellTrees {
            cache_removals,
            snapshot_removals,
        })
    }
}
