//! Shell profile assessment, using observation capabilities only.

use super::*;
use crate::action::ShellProfileFileOwnershipV1;
use crate::runtime::shell_action_executor::ShellProfilePreparedFile;

impl<H: FileSystemObservationHost> CoreRuntime<H> {
    pub(super) async fn plan_shell_profile(
        &self,
        request: &ShellPlanRequest,
        selection: &Option<crate::runtime::ShellTarget<'_>>,
        manifest: &ShellManifest,
        profile_selected_categories: &[crate::runtime::ShellCategory],
        self_uninstall_profiles: Option<&[ShellProfilePreparedFile]>,
        planning: &mut ShellPlanning,
    ) -> Result<()> {
        let removing_receipts = request.operation == LifecycleOperation::Uninstall
            && manifest
                .entries
                .iter()
                .any(|entry| shell_entry_selected(entry, selection.as_ref()));
        let profile_changes = if let Some(files) = self_uninstall_profiles {
            files
                .iter()
                .map(|file| (file.destination.clone(), file.ownership))
                .collect()
        } else if request.operation == LifecycleOperation::Install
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
            self.planned_shell_manifest_profile(&mut planning.state, &projected, false)
                .await?
        } else if request.operation == LifecycleOperation::Upgrade {
            self.planned_shell_upgrade_profiles(manifest, profile_selected_categories)
                .await?
        } else if request.operation == LifecycleOperation::Uninstall
            && (request.target.is_none()
                || removing_receipts
                || planning.typed_launcher_transaction)
        {
            let mut remaining = manifest.clone();
            remaining
                .entries
                .retain(|entry| !shell_entry_selected(entry, selection.as_ref()));
            self.planned_shell_manifest_profile(
                &mut planning.state,
                &remaining,
                request.target.is_none(),
            )
            .await?
        } else {
            BTreeMap::new()
        };

        let paths = crate::runtime::shell::profile_transaction_paths(profile_changes.keys());
        if let Some(owner) = planning.claims.conflict(self, &paths).await? {
            planning.steps.push(
                PlanStepV1::new("shell/profile", None::<String>, PlanActionV1::Blocked)
                    .with_diagnostic_code(owner.diagnostic()),
            );
            return Ok(());
        }

        let has_effects = planning.steps.iter().any(|step| {
            matches!(
                step.action,
                PlanActionV1::Create | PlanActionV1::Update | PlanActionV1::Remove
            )
        });
        if !has_effects && profile_changes.is_empty() && !removing_receipts {
            return Ok(());
        }
        add_shine_receipt_permission(
            self.context(),
            &mut planning.permissions,
            "shell-manifest.toml",
            request.operation,
        );
        if let Some(files) = self_uninstall_profiles {
            for (index, file) in files.iter().enumerate() {
                planning.state.bytes(
                    format!("shell-profile:{index}"),
                    file.reviewed_previous_bytes.as_deref(),
                )?;
                planning.state.public(
                    format!("shell-profile-removal-mode:{index}"),
                    format!("{:?}", file.unix_mode),
                )?;
                self.plan_profile_rollback(planning, index, &file.destination, true)
                    .await?;
            }
        } else {
            let managed_profile = crate::runtime::managed_shell_profile_path(
                &self.context().shine_dir,
                self.context().shell,
            );
            for (index, path) in std::iter::once(&managed_profile)
                .chain(&self.context().shell_config_paths)
                .enumerate()
            {
                capture_path_state_checked(
                    self.host(),
                    &mut planning.state,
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
                self.plan_profile_rollback(
                    planning,
                    index,
                    path,
                    profile_changes.contains_key(path),
                )
                .await?;
            }
        }
        for (path, ownership) in &profile_changes {
            let managed = *ownership == ShellProfileFileOwnershipV1::WholeFile;
            add_shell_profile_permissions(self.context(), &mut planning.permissions, path, managed);
            let action = if managed
                && request.operation == LifecycleOperation::Uninstall
                && request.target.is_none()
            {
                PlanActionV1::Remove
            } else if path_exists(self.host(), path).await? {
                PlanActionV1::Update
            } else {
                PlanActionV1::Create
            };
            planning.steps.push(
                PlanStepV1::new(
                    "shell/profile",
                    Some(review_path(self.context(), path)),
                    action,
                )
                .with_diagnostic_code("shell_profile_reconcile_transaction"),
            );
        }

        planning.typed_launcher_transaction |= !profile_changes.is_empty();
        Ok(())
    }

    async fn plan_profile_rollback(
        &self,
        planning: &mut ShellPlanning,
        index: usize,
        path: &Path,
        changed: bool,
    ) -> Result<()> {
        let rollback = managed_file_rollback_path(path);
        let kind = capture_path_state(
            self.host(),
            &mut planning.state,
            format!("shell-profile-rollback:{index}"),
            &rollback,
        )
        .await?;
        if changed && kind.is_some() {
            planning.steps.push(
                PlanStepV1::new(
                    "shell/profile",
                    Some(review_path(self.context(), &rollback)),
                    PlanActionV1::Blocked,
                )
                .with_diagnostic_code("shell_profile_rollback_occupied"),
            );
        }
        Ok(())
    }

    async fn planned_shell_upgrade_profiles(
        &self,
        manifest: &ShellManifest,
        categories: &[crate::runtime::ShellCategory],
    ) -> Result<BTreeMap<PathBuf, ShellProfileFileOwnershipV1>> {
        let mut projected = manifest
            .entries
            .iter()
            .filter(|entry| entry.needs_source)
            .map(|entry| {
                (
                    (entry.category.clone(), entry.command.clone()),
                    entry.profile_live_target(),
                )
            })
            .collect::<BTreeMap<_, _>>();
        let selected = categories
            .iter()
            .flat_map(|category| {
                category.files.iter().map(move |file| {
                    (
                        (category.name.clone(), file.command_name.clone()),
                        (category, file),
                    )
                })
            })
            .collect::<BTreeMap<_, _>>();
        let mut changed = BTreeMap::new();
        for (target, (category, file)) in selected {
            if file.needs_source {
                let live = if self.context().shell == crate::runtime::ShellType::Fish {
                    self.desired_shell_manifest_entry(category, file)?
                        .profile_live_target()
                } else {
                    None
                };
                projected.insert(target, live);
            } else {
                projected.remove(&target);
            }
            let commands = projected
                .iter()
                .map(|((_, command), live)| (command.clone(), live.clone()))
                .collect();
            let files = crate::runtime::shell::prepare_shell_profile_files(
                self.host(),
                self.context(),
                &commands,
                crate::runtime::shell::ShellProfileEdit::Refresh,
            )
            .await?;
            changed.extend(
                files
                    .into_iter()
                    .map(|file| (file.destination, file.ownership)),
            );
        }

        Ok(changed)
    }

    async fn planned_shell_manifest_profile(
        &self,
        state: &mut StateCapture,
        manifest: &ShellManifest,
        remove_all: bool,
    ) -> Result<BTreeMap<PathBuf, ShellProfileFileOwnershipV1>> {
        let files = self
            .shell_profile_files_for_manifest(manifest, remove_all)
            .await?;
        let mut changed = BTreeMap::new();
        for file in files {
            state.bytes(
                format!(
                    "shell-profile-desired:{}",
                    review_path(self.context(), &file.destination)
                ),
                file.desired.as_deref(),
            )?;
            changed.insert(file.destination, file.ownership);
        }
        Ok(changed)
    }
}
