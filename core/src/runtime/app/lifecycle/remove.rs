//! App removal phases retain teardown, per-file receipt commits and cache cleanup order.
use super::super::*;

struct RemovalState {
    manifest: AppManifest,
    report: AppLifecycleReport,
}
struct PreparedRemoval {
    state: RemovalState,
    selected: Vec<AppEntry>,
    categories: Vec<AppCategory>,
}
impl<H: FileSystemHost + PrivilegedFileSystemHost + ProcessHost> CoreRuntime<H> {
    pub(in super::super) async fn uninstall_apps_inner(
        &self,
        request: AppUninstallLifecycleRequest,
        plan: &PlanV1,
        mut approved: Option<ApprovedAppUninstall<'_>>,
        observer: &mut impl RuntimeObserver,
        interaction: &mut impl RuntimeInteraction,
    ) -> Result<AppLifecycleReport> {
        let PreparedRemoval {
            mut state,
            selected,
            categories,
        } = self.prepare_app_removal(&request).await?;
        if request.target.is_some() && selected.is_empty() {
            return Ok(state.report);
        }
        let admin_count = removal_admin_count(&selected, approved.as_ref());
        let admin_authorized = request.dry_run
            || admin_count == 0
            || self.context.running_as_admin
            || interaction.authorize_admin(admin_count).await?;

        self.run_app_teardown(&categories, request.dry_run, &mut state.report, observer)
            .await?;
        let had_selected_entries = !selected.is_empty();
        for entry in selected {
            self.remove_app_file(entry, &request, &mut approved, admin_authorized, &mut state)
                .await?;
        }
        if !request.dry_run
            && (had_selected_entries
                || !request.purge
                || !self.observed_secret_store().await?.entries.is_empty())
        {
            save_manifest(&self.host, &self.context.shine_dir, &state.manifest).await?;
        }
        self.finish_app_removal(&request, plan, state.report).await
    }

    async fn prepare_app_removal(
        &self,
        request: &AppUninstallLifecycleRequest,
    ) -> Result<PreparedRemoval> {
        let manifest = load_manifest(&self.host, &self.context.shine_dir).await?;
        let selected = manifest
            .effective_entries(request.target.as_deref())
            .into_iter()
            .cloned()
            .collect::<Vec<_>>();
        let category_names = selected
            .iter()
            .filter_map(|entry| entry.source.split('/').nth(1).map(str::to_string))
            .collect::<BTreeSet<_>>();
        let categories = category_names
            .iter()
            .filter_map(|name| self.parse_app_category(name).transpose())
            .collect::<Result<Vec<_>>>()?;
        let report = AppLifecycleReport::new(
            LifecycleOperation::Uninstall,
            request.dry_run,
            categories.clone(),
        );
        Ok(PreparedRemoval {
            state: RemovalState { manifest, report },
            selected,
            categories,
        })
    }

    async fn run_app_teardown(
        &self,
        categories: &[AppCategory],
        dry_run: bool,
        report: &mut AppLifecycleReport,
        observer: &mut impl RuntimeObserver,
    ) -> Result<()> {
        // Teardown belongs to uninstall and always precedes file removal. It is
        // non-fatal for ordinary script failures, never for command cancellation.
        for category in categories {
            self.check_analysis_command()?;
            if let Some(artifact) = category.artifact.clone()
                && artifact.teardown.is_some()
            {
                let outcome = match self
                    .run_app_artifact(
                        AppArtifactRequest {
                            category: category.name.clone(),
                            artifact,
                            action: AppArtifactAction::Remove,
                            implicit: true,
                            dry_run,
                        },
                        observer,
                    )
                    .await
                {
                    Ok(outcome) => outcome,
                    Err(error) if error.is::<crate::analysis::TerminalFailure>() => {
                        return Err(error);
                    }
                    Err(error) => {
                        observer.emit(RuntimeEvent::Warning {
                            code: "app_artifact_teardown_failed",
                            target: Some(format!("app/{}", category.name)),
                            detail: format!("{error:#}"),
                        });
                        LifecycleOutcomeV1::new(
                            format!("app/{}", category.name),
                            Some("artifact:teardown"),
                            LifecycleStatus::Failed,
                            [],
                        )
                        .with_diagnostic_code("app_teardown_setup_failed")
                    }
                };
                report.lifecycle.push(outcome);
            }
        }
        Ok(())
    }

    async fn remove_app_file(
        &self,
        entry: AppEntry,
        request: &AppUninstallLifecycleRequest,
        approved: &mut Option<ApprovedAppUninstall<'_>>,
        admin_authorized: bool,
        state: &mut RemovalState,
    ) -> Result<()> {
        let RemovalState { manifest, report } = state;

        let category = entry.source.split('/').nth(1).unwrap_or("app").to_string();
        let source = PathBuf::from(
            entry
                .source
                .splitn(3, '/')
                .nth(2)
                .unwrap_or(entry.source.as_str()),
        );
        if entry.requires_admin && !admin_authorized {
            report.lifecycle.push(
                LifecycleOutcomeV1::new(
                    format!("app/{category}"),
                    Some(source.display().to_string()),
                    LifecycleStatus::Failed,
                    [],
                )
                .with_diagnostic_code("app_admin_not_authorized"),
            );
            report.files.push(
                AppFileReportContext {
                    category,
                    source,
                    destination: entry.destination,
                    transforms: Vec::new(),
                    backup: entry.backup,
                    uninstall_strategy: Some(entry.install_strategy.clone()),
                    restart_hint: None,
                }
                .finish(AppFileOutcome::Failed(
                    "administrator permission was not granted".to_string(),
                )),
            );
            return Ok(());
        }
        let target = format!("app/{category}");
        let resource = source.display().to_string();
        let action_index = approved.as_ref().and_then(|approved| {
                approved.action_irs.iter().position(|ir| {
                    matches!(ir.actions.as_slice(), [action] if action.target == target && action.resource == resource)
                })
            });
        let mut journal_execution = None;
        let outcome = if let Some(index) = action_index {
            let approved = approved.as_mut().expect("approved App uninstall actions");
            let action_ir = approved.action_irs.remove(index);
            let is_json = matches!(
                action_ir.actions.as_slice(),
                [action] if matches!(action.kind, crate::action::ActionKindV1::RemoveManagedJson { .. })
            );
            let execution = if is_json {
                self.execute_app_managed_json_removal_approved(
                    approved.plan,
                    approved.approval,
                    action_ir,
                )
                .await?
            } else {
                self.execute_app_managed_file_removal_approved(
                    approved.plan,
                    approved.approval,
                    action_ir,
                )
                .await?
            };
            let outcome = match (execution.forced, execution.backup.clone()) {
                (false, None) => UninstallOutcome::Removed,
                (false, Some(backup)) => UninstallOutcome::RestoredBackup { backup },
                (true, None) => UninstallOutcome::ForceRemoved,
                (true, Some(backup)) => UninstallOutcome::ForceRestoredBackup { backup },
            };
            journal_execution = Some(execution);
            Ok(outcome)
        } else {
            self.uninstall_app_entry(&entry, request.dry_run, request.force)
                .await
        };
        let (effects, remove_receipt, file_outcome) = match outcome {
            Ok(UninstallOutcome::Removed) => (
                vec![
                    LifecycleEffect::ResourceRemoved,
                    LifecycleEffect::ReceiptRemoved,
                ],
                true,
                AppFileOutcome::Removed,
            ),
            Ok(UninstallOutcome::ForceRemoved) => (
                vec![
                    LifecycleEffect::UserModificationOverridden,
                    LifecycleEffect::ResourceRemoved,
                    LifecycleEffect::ReceiptRemoved,
                ],
                true,
                AppFileOutcome::ForceRemoved,
            ),
            Ok(UninstallOutcome::RestoredBackup { .. }) => (
                vec![
                    LifecycleEffect::BackupRestored,
                    LifecycleEffect::ReceiptRemoved,
                ],
                true,
                AppFileOutcome::Restored,
            ),
            Ok(UninstallOutcome::ForceRestoredBackup { .. }) => (
                vec![
                    LifecycleEffect::UserModificationOverridden,
                    LifecycleEffect::BackupRestored,
                    LifecycleEffect::ReceiptRemoved,
                ],
                true,
                AppFileOutcome::ForceRestored,
            ),
            Ok(UninstallOutcome::NotFound) => (
                vec![LifecycleEffect::ReceiptRemoved],
                true,
                AppFileOutcome::Missing,
            ),
            Ok(UninstallOutcome::UserModified) => (
                vec![LifecycleEffect::UserResourcePreserved],
                false,
                AppFileOutcome::UserModified,
            ),
            Ok(UninstallOutcome::DryRun) => (
                vec![
                    LifecycleEffect::ResourceRemovePreviewed,
                    LifecycleEffect::ReceiptRemovePreviewed,
                ],
                true,
                AppFileOutcome::PreviewRemove,
            ),
            Err(error) => (
                Vec::new(),
                false,
                AppFileOutcome::Failed(format!("{error:#}")),
            ),
        };
        let status = file_outcome.status();
        if remove_receipt {
            manifest.remove_by_source(&entry.source);
            if let Some(execution) = journal_execution {
                save_manifest(&self.host, &self.context.shine_dir, manifest).await?;
                self.commit_app_managed_file_operation(&execution).await?;
            }
        }
        let mut lifecycle = LifecycleOutcomeV1::new(
            format!("app/{category}"),
            Some(source.display().to_string()),
            status,
            effects,
        );
        if file_outcome.has_error() {
            lifecycle = lifecycle.with_diagnostic_code("app_uninstall_failed");
        }
        report.lifecycle.push(lifecycle);
        report.files.push(
            AppFileReportContext {
                category,
                source,
                destination: entry.destination,
                transforms: Vec::new(),
                backup: entry.backup,
                uninstall_strategy: Some(entry.install_strategy.clone()),
                restart_hint: None,
            }
            .finish(file_outcome),
        );
        Ok(())
    }

    async fn finish_app_removal(
        &self,
        request: &AppUninstallLifecycleRequest,
        plan: &PlanV1,
        mut report: AppLifecycleReport,
    ) -> Result<AppLifecycleReport> {
        if !self.context.is_external_presets {
            // The initial receipts protect this entire uninstall, including restored originals.
            for step in &plan.steps {
                if step.resource.as_deref() != Some("preset-cache") {
                    continue;
                }
                let Some(code) = step.diagnostic_codes.first() else {
                    continue;
                };
                if step.action == PlanActionV1::Preserve
                    && code.starts_with("app_cache_retained_for_")
                {
                    report.lifecycle.push(
                        LifecycleOutcomeV1::new(
                            &step.target,
                            Some("purge"),
                            LifecycleStatus::Skipped,
                            [LifecycleEffect::UserResourcePreserved],
                        )
                        .with_diagnostic_code(code),
                    );
                    continue;
                }
                if step.action != PlanActionV1::Remove
                    || !matches!(
                        code.as_str(),
                        "app_preset_cache_remove" | "app_preset_cache_purge"
                    )
                {
                    continue;
                }
                let outcome = self
                    .reconcile_app_cache(
                        AppCacheRequest {
                            prefix: step.target.clone(),
                            dry_run: request.dry_run,
                            remove: true,
                            purge: request.purge,
                            overwrite: false,
                        },
                        None,
                    )
                    .await?;
                report.lifecycle.push(outcome);
            }
        } else if request.purge {
            report.lifecycle.push(
                LifecycleOutcomeV1::new(
                    request
                        .target
                        .as_ref()
                        .map(|category| format!("app/{category}"))
                        .unwrap_or_else(|| "app".to_string()),
                    Some("purge"),
                    LifecycleStatus::Skipped,
                    [LifecycleEffect::UserResourcePreserved],
                )
                .with_diagnostic_code("app_external_preset_cache_preserved"),
            );
        }
        Ok(report)
    }

    /// Called under the lifecycle lock for execution. A failed per-file removal
    /// may have retained receipts even when the reviewed Plan projected none.
    pub(crate) async fn reconcile_empty_app_manifest(
        &self,
        plan: &crate::plan::PlanV1,
        report: &mut AppLifecycleReport,
        preview: bool,
    ) -> Result<()> {
        if !plan.steps.iter().any(|step| {
            step.target == "app"
                && step.resource.as_deref() == Some("app-manifest.toml")
                && step.action == PlanActionV1::Remove
        }) {
            return Ok(());
        }
        if preview
            && report.files.iter().any(|file| {
                matches!(
                    file.action,
                    AppFileAction::Failed | AppFileAction::UserModified
                )
            })
        {
            return Ok(());
        }
        if !preview {
            if !load_manifest(&self.host, &self.context.shine_dir)
                .await?
                .entries
                .is_empty()
                || !self.observed_secret_store().await?.entries.is_empty()
                || self.secret_journal().await?.is_some()
                || self.app_operation_journal_bytes().await?.is_some()
            {
                return Ok(());
            }
            self.host
                .remove_file(&self.context.shine_dir.join("app-manifest.toml"))
                .await
                .map_err(|error| error.into_anyhow("removing empty App manifest"))?;
        }
        report.lifecycle.push(LifecycleOutcomeV1::new(
            "app",
            Some("purge"),
            if preview {
                LifecycleStatus::Previewed
            } else {
                LifecycleStatus::Changed
            },
            [if preview {
                LifecycleEffect::ReceiptRemovePreviewed
            } else {
                LifecycleEffect::ReceiptRemoved
            }],
        ));
        Ok(())
    }
}

fn removal_admin_count(
    selected: &[AppEntry],
    approved: Option<&ApprovedAppUninstall<'_>>,
) -> usize {
    if let Some(approved) = approved {
        if approved
            .plan
            .permissions
            .required
            .contains(&PermissionV1::Administrator)
        {
            selected
                .iter()
                .filter(|entry| {
                    if !entry.requires_admin {
                        return false;
                    }
                    let Some((category, resource)) = app_source_parts(&entry.source) else {
                        return false;
                    };
                    approved.plan.steps.iter().any(|step| {
                        step.target == format!("app/{category}")
                            && step.resource.as_deref() == Some(resource)
                            && step.action == PlanActionV1::Remove
                    })
                })
                .count()
        } else {
            0
        }
    } else {
        selected.iter().filter(|entry| entry.requires_admin).count()
    }
}
