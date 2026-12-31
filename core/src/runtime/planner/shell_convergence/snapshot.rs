//! Shared snapshot assessment and affected sibling code review.
use super::*;
impl<H: FileSystemObservationHost> CoreRuntime<H> {
    pub(super) async fn plan_shell_shared_snapshot(
        &self,
        category: &crate::runtime::ShellCategory,
        manifest: &ShellManifest,
        missing_entries: &[&ShellManifestEntry],
        planning: &mut ShellPlanning,
    ) -> Result<SharedSnapshotAssessment> {
        let ShellPlanning {
            state,
            permissions,
            steps,
            typed_launcher_transaction,
            ..
        } = planning;
        let external_snapshot = self.context().is_external_presets
            && self.context().external_shell_mode == ExternalShellMode::Snapshot;
        if external_snapshot {
            let Some(installed) = self
                .verified_shell_snapshot(&category.name, manifest)
                .await?
            else {
                steps.push(
                    PlanStepV1::new(
                        format!("shell/{}", category.name),
                        Some("shared-snapshot"),
                        PlanActionV1::Blocked,
                    )
                    .with_diagnostic_code("shell_snapshot_unverified"),
                );
                return Ok(SharedSnapshotAssessment::Blocked);
            };
            let inventory = self.shell_snapshot_inventory(&category.name)?;
            let expected = &inventory.files;
            // Both inventories are sorted by relative path. Ownership ignores mode,
            // but convergence must also compare executable intent from this same read.
            let current = installed
                .iter()
                .map(|file| {
                    (
                        &file.relative_path,
                        (file.content_hash, file.executable.unwrap_or(false)),
                    )
                })
                .eq(expected.iter().map(|(path, identity)| (path, *identity)));
            if !current {
                let destination = self
                    .context()
                    .shine_dir
                    .join("installed/shell")
                    .join(&category.name);
                if missing_entries
                    .iter()
                    .any(|entry| entry.category == category.name)
                {
                    steps.push(
                        PlanStepV1::new(
                            format!("shell/{}", category.name),
                            Some("shared-snapshot"),
                            PlanActionV1::Blocked,
                        )
                        .with_diagnostic_code("shell_snapshot_contains_missing_preset"),
                    );
                    return Ok(SharedSnapshotAssessment::Blocked);
                }
                let stage = shell_snapshot_stage_path(&destination);
                let rollback = shell_snapshot_rollback_path(&destination);
                for (label, path) in [
                    ("destination", &destination),
                    ("stage", &stage),
                    ("rollback", &rollback),
                ] {
                    capture_tree_state(
                        self.host(),
                        state,
                        format!("shell-snapshot-{}:{label}", category.name),
                        path,
                    )
                    .await?;
                }
                let transaction_path_occupied = path_exists(self.host(), &stage).await?
                    || path_exists(self.host(), &rollback).await?;
                if !transaction_path_occupied {
                    *typed_launcher_transaction = true;
                    for (access, path) in [
                        (FilesystemAccessV1::Write, &destination),
                        (FilesystemAccessV1::Remove, &destination),
                        (FilesystemAccessV1::Write, &stage),
                        (FilesystemAccessV1::Remove, &stage),
                        (FilesystemAccessV1::Write, &rollback),
                        (FilesystemAccessV1::Remove, &rollback),
                    ] {
                        permissions.implicit_for(
                            PermissionV1::Filesystem {
                                access,
                                path: review_path(self.context(), path),
                            },
                            FilesystemPurposeV1::Maintenance,
                            format!("shell/{}", category.name),
                        );
                    }
                }
                steps.push(
                    PlanStepV1::new(
                        format!("shell/{}", category.name),
                        Some("shared-snapshot"),
                        if transaction_path_occupied {
                            PlanActionV1::Blocked
                        } else if path_exists(self.host(), &destination).await? {
                            PlanActionV1::Update
                        } else {
                            PlanActionV1::Create
                        },
                    )
                    .with_diagnostic_code(if transaction_path_occupied {
                        "shell_snapshot_transaction_path_occupied"
                    } else {
                        "shell_snapshot_replace_transaction"
                    }),
                );
                self.plan_shell_shared_code(category, manifest, &installed, expected, planning)
                    .await?;
                return Ok(SharedSnapshotAssessment::Replacing);
            }
            return Ok(SharedSnapshotAssessment::Current(inventory.digest));
        }
        Ok(SharedSnapshotAssessment::NotApplicable)
    }

    async fn plan_shell_shared_code(
        &self,
        category: &crate::runtime::ShellCategory,
        manifest: &ShellManifest,
        installed: &[crate::action::ShellTreeFileV1],
        inventory: &BTreeMap<PathBuf, (u64, bool)>,
        planning: &mut ShellPlanning,
    ) -> Result<()> {
        use crate::runtime::launcher::SnapshotDependency;
        let root = self
            .context()
            .shine_dir
            .join("installed/shell")
            .join(&category.name);
        let legacy = self
            .capture_legacy_snapshot_consumers(
                &category.name,
                manifest,
                installed,
                &mut planning.state,
            )
            .await?;
        let full_category = self
            .shell_categories(Some(&category.name))?
            .into_iter()
            .find(|candidate| candidate.name == category.name)
            .with_context(|| format!("shell preset category not found: {}", category.name))?;
        let selected_commands = category
            .files
            .iter()
            .map(|file| file.command_name.as_str())
            .collect::<BTreeSet<_>>();
        let siblings = manifest
            .entries
            .iter()
            .filter(|entry| {
                entry.category == category.name
                    && !selected_commands.contains(entry.command.as_str())
            })
            .collect::<Vec<_>>();
        if !siblings.is_empty() {
            // A shared replacement can publish inventory changes for these receipts.
            planning.state.bytes(
                format!("manifest:shell-siblings:{}", category.name),
                Some(&serde_json::to_vec(&siblings)?),
            )?;
        }
        for (name, dependency) in &legacy {
            let code = if !full_category
                .files
                .iter()
                .any(|file| file.command_name == *name)
            {
                "shell_snapshot_contains_missing_preset"
            } else if matches!(dependency, SnapshotDependency::Ambiguous) {
                "shell_foreign_launcher_conflict"
            } else {
                continue;
            };
            planning.steps.push(
                PlanStepV1::new(
                    format!("shell/{}", category.name),
                    Some("shared-snapshot"),
                    PlanActionV1::Blocked,
                )
                .with_diagnostic_code(code),
            );
        }
        for file in &full_category.files {
            let name = &file.command_name;
            if selected_commands.contains(name.as_str()) {
                continue;
            }
            let target = format!("shell/{}/{name}", category.name);
            // A grant to share helpers does not upgrade the command's own source.
            let blocked = if let Some(entry) = manifest.find(&target) {
                (entry.mode == ExternalShellMode::Snapshot
                    && entry.source_path.strip_prefix(&root).is_ok_and(|relative| {
                        inventory
                            .get(relative)
                            .is_none_or(|(hash, _)| *hash != entry.content_hash)
                    }))
                .then_some("shell_snapshot_sibling_source_changed")
            } else if let Some(SnapshotDependency::Source(source)) = legacy.get(name) {
                let current = installed.iter().find(|old| old.relative_path == *source);
                let desired = inventory.get(source);
                let unchanged = current
                    .zip(desired)
                    .is_some_and(|(old, (hash, executable))| {
                        *hash == old.content_hash
                            && old.executable.is_none_or(|mode| mode == *executable)
                    });
                if *source != file.source_rel {
                    Some("shell_foreign_launcher_conflict")
                } else {
                    (!unchanged).then_some("shell_snapshot_sibling_source_changed")
                }
            } else {
                continue;
            };
            let (action, code) = if let Some(code) = blocked {
                (PlanActionV1::Blocked, code)
            } else if !self.shell_command_trusted(&full_category, file)? {
                (
                    PlanActionV1::Blocked,
                    "shell_shared_code_target_trust_required",
                )
            } else {
                (PlanActionV1::Preserve, "shell_shared_code_target_affected")
            };
            planning.steps.push(
                PlanStepV1::new(target, Some("shared-category-code"), action)
                    .with_kind(PlanStepKindV1::ShellSharedCodeAffected)
                    .with_diagnostic_code(code),
            );
        }
        Ok(())
    }
}
