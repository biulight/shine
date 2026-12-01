//! Shell profile assessment, using observation capabilities only.

use super::*;

impl<H: FileSystemObservationHost> CoreRuntime<H> {
    pub(super) async fn plan_shell_profile(
        &self,
        request: &ShellPlanRequest,
        selection: &Option<crate::runtime::ShellTarget<'_>>,
        manifest: &ShellManifest,
        profile_selected_categories: &[crate::runtime::ShellCategory],
        planning: &mut ShellPlanning,
    ) -> Result<()> {
        let ShellPlanning {
            state,
            permissions,
            steps,
            typed_launcher_transaction,
        } = planning;

        let removing_receipts = request.operation == LifecycleOperation::Uninstall
            && manifest
                .entries
                .iter()
                .any(|entry| shell_entry_selected(entry, selection.as_ref()));
        let profile_changes = if request.operation == LifecycleOperation::Install
            && !profile_selected_categories.is_empty()
        {
            let mut projected = manifest.clone();
            let mut entries = Vec::new();
            for category in profile_selected_categories {
                for file in &category.files {
                    entries.push(self.desired_shell_manifest_entry(category, file)?);
                }
            }
            projected.replace_selection(
                crate::runtime::ShellManifestUpdateScope::for_selection(selection.as_ref()),
                profile_selected_categories,
                entries,
            );
            self.planned_shell_manifest_profile(state, &projected, false)
                .await?
        } else if request.operation == LifecycleOperation::Upgrade {
            let mut projected = manifest
                .entries
                .iter()
                .map(|entry| {
                    (
                        (entry.category.clone(), entry.command.clone()),
                        entry.needs_source,
                    )
                })
                .collect::<BTreeMap<_, _>>();
            let selected = profile_selected_categories
                .iter()
                .flat_map(|category| {
                    category.files.iter().map(|file| {
                        (
                            (category.name.clone(), file.command_name.clone()),
                            file.needs_source,
                        )
                    })
                })
                .collect::<BTreeMap<_, _>>();
            let mut changed = BTreeSet::new();
            for (target, needs_source) in selected {
                projected.insert(target, needs_source);
                let commands = projected
                    .iter()
                    .filter_map(|((_, command), needs_source)| {
                        needs_source.then_some(command.clone())
                    })
                    .collect();
                changed.extend(self.changed_shell_profile_paths(commands).await?);
            }
            changed
        } else if request.operation == LifecycleOperation::Uninstall
            && (request.target.is_none() || removing_receipts || *typed_launcher_transaction)
        {
            let mut remaining = manifest.clone();
            remaining
                .entries
                .retain(|entry| !shell_entry_selected(entry, selection.as_ref()));
            self.planned_shell_manifest_profile(state, &remaining, request.target.is_none())
                .await?
        } else {
            BTreeSet::new()
        };

        if let Some(owner) = self
            .shell_profile_transaction_claim_conflict(profile_changes.iter())
            .await?
        {
            steps.push(
                PlanStepV1::new("shell/profile", None::<String>, PlanActionV1::Blocked)
                    .with_diagnostic_code(owner.diagnostic()),
            );
            return Ok(());
        }

        if steps.iter().any(|step| {
            matches!(
                step.action,
                PlanActionV1::Create | PlanActionV1::Update | PlanActionV1::Remove
            )
        }) || !profile_changes.is_empty()
            || removing_receipts
        {
            add_shine_receipt_permission(
                self.context(),
                permissions,
                "shell-manifest.toml",
                request.operation,
            );
            let profile_action = if request.operation == LifecycleOperation::Uninstall {
                if request.target.is_none() {
                    PlanActionV1::Remove
                } else {
                    PlanActionV1::Update
                }
            } else {
                PlanActionV1::Update
            };
            let managed_profile = crate::runtime::managed_shell_profile_path(
                &self.context().shine_dir,
                self.context().shell,
            );
            for (index, path) in std::iter::once(&managed_profile)
                .chain(self.context().shell_config_paths.iter())
                .enumerate()
            {
                capture_path_state_checked(
                    self.host(),
                    state,
                    format!("shell-profile:{index}"),
                    path,
                    |bytes| {
                        if request.operation == LifecycleOperation::Install
                            && path != &managed_profile
                        {
                            let text =
                                std::str::from_utf8(bytes).context("Shell profile is not UTF-8")?;
                            crate::runtime::profile::shell_sentinel_block(text)
                                .with_context(|| format!("checking Shell loader in {path:?}"))?;
                        }
                        Ok(())
                    },
                )
                .await?;
                let rollback = managed_file_rollback_path(path);
                let kind = capture_path_state(
                    self.host(),
                    state,
                    format!("shell-profile-rollback:{index}"),
                    &rollback,
                )
                .await?;
                if kind.is_some() && profile_changes.contains(path) {
                    steps.push(
                        PlanStepV1::new(
                            "shell/profile",
                            Some(review_path(self.context(), &rollback)),
                            PlanActionV1::Blocked,
                        )
                        .with_diagnostic_code("shell_profile_rollback_occupied"),
                    );
                }
            }
            if request.operation == LifecycleOperation::Upgrade {
                let changed_paths = profile_changes.into_iter().collect::<Vec<_>>();
                add_shell_profile_permissions(self.context(), permissions, &changed_paths);
                for path in &changed_paths {
                    let action = if path_exists(self.host(), path).await? {
                        PlanActionV1::Update
                    } else {
                        PlanActionV1::Create
                    };
                    steps.push(
                        PlanStepV1::new(
                            "shell/profile",
                            Some(review_path(self.context(), path)),
                            action,
                        )
                        .with_diagnostic_code("shell_profile_reconcile_transaction"),
                    );
                }
                *typed_launcher_transaction |= !changed_paths.is_empty();
            } else {
                let profile_paths = std::iter::once(managed_profile)
                    .chain(self.context().shell_config_paths.iter().cloned())
                    .collect::<Vec<_>>();
                add_shell_profile_permissions(self.context(), permissions, &profile_paths);
                *typed_launcher_transaction = true;
                steps.push(
                    PlanStepV1::new("shell/profile", None::<String>, profile_action)
                        .with_diagnostic_code("shell_profile_reconcile_transaction"),
                );
            }
        }

        Ok(())
    }

    async fn planned_shell_manifest_profile(
        &self,
        state: &mut StateCapture,
        manifest: &ShellManifest,
        remove_all: bool,
    ) -> Result<BTreeSet<PathBuf>> {
        let files = self
            .shell_profile_files_for_manifest(manifest, remove_all)
            .await?;
        let mut changed = BTreeSet::new();
        for file in files {
            state.bytes(
                format!(
                    "shell-profile-desired:{}",
                    review_path(self.context(), &file.destination)
                ),
                file.desired.as_deref(),
            )?;
            changed.insert(file.destination);
        }
        Ok(changed)
    }

    async fn changed_shell_profile_paths(
        &self,
        commands: BTreeSet<String>,
    ) -> Result<BTreeSet<PathBuf>> {
        let files = crate::runtime::shell::prepare_shell_profile_files(
            self.host(),
            self.context(),
            &commands.into_iter().collect::<Vec<_>>(),
            crate::runtime::shell::ShellProfileEdit::Refresh,
        )
        .await?;
        Ok(files.into_iter().map(|file| file.destination).collect())
    }
}
