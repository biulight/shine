//! App upgrade phases. The caller retains the operation lock across every phase.
use super::*;

struct UpgradeState<'a> {
    approved: ApprovedAppInstall<'a>,
    manifest: AppManifest,
    report: AppUpgradeLifecycleReport,
    changed: BTreeSet<String>,
}
struct PreparedUpgrade {
    manifest: AppManifest,
    selected_entries: Vec<AppEntry>,
    categories: Vec<AppCategory>,
    assessments: BTreeMap<String, AssessedAppFile>,
}

/// Holds the transaction capability until the receipt is durable and commit finishes.
/// Relocation transactions already own source cleanup; other paths retain legacy cleanup.
enum FileUpgradeCompletion {
    Unjournaled,
    JournaledUpdate(crate::runtime::AppOperationExecutionV1),
    JournaledRelocation(crate::runtime::AppOperationExecutionV1),
}

impl<H> CoreRuntime<H>
where
    H: FileSystemHost + PrivilegedFileSystemHost + ProcessHost,
{
    pub(in crate::runtime) async fn upgrade_apps(
        &self,
        request: AppUpgradeRequest,
        prepared: &crate::runtime::planner::PreparedAppPlan,
        approval: &PlanApprovalV1,
        action_irs: Vec<ActionIrV1>,
        observer: &mut impl RuntimeObserver,
        interaction: &mut impl RuntimeInteraction,
    ) -> Result<AppUpgradeLifecycleReport> {
        let approved = ApprovedAppInstall {
            plan: &prepared.plan,
            approval,
            action_irs,
        };
        let PreparedUpgrade {
            manifest,
            selected_entries,
            categories,
            mut assessments,
        } = self
            .prepare_app_upgrade(&request, prepared, observer)
            .await?;
        let additional_admin_count = approved
            .action_irs
            .iter()
            .filter(|ir| {
                ir.actions.iter().any(|action| {
                    matches!(
                        action.kind,
                        ActionKindV1::RemoveManagedFile {
                            requires_admin: true,
                            ..
                        } | ActionKindV1::RemoveManagedFileWithBackup {
                            requires_admin: true,
                            ..
                        }
                    ) || matches!(
                        action.kind,
                        ActionKindV1::RelocateManagedFile {
                            previous_requires_admin: true,
                            desired_requires_admin: false,
                            previous_present: true,
                            ..
                        }
                    )
                })
            })
            .count();
        let generated_relocation_admin_count = selected_entries
            .iter()
            .filter(|entry| {
                entry.requires_admin
                    && assessments.get(&entry.logical_source()).is_some_and(|assessment| {
                        assessment.file.generator.is_some()
                            && !assessment.file.requires_admin
                            && approved.plan.steps.iter().any(|step| {
                                step.target == format!("app/{}", assessment.category.name)
                                    && step.resource.as_deref()
                                        == Some(
                                            format!(
                                                "relocation-source:{}",
                                                assessment.file.source_rel.display()
                                            )
                                            .as_str(),
                                        )
                                    && step.kind == Some(crate::plan::PlanStepKindV1::AppGeneratedRelocationSourceRemoval)
                            })
                    })
            })
            .count();
        let admin_count = assessments
            .values()
            .filter(|assessment| {
                assessment.file.requires_admin
                    && assessment.content.bytes().is_some()
                    && !assessment.unchanged_privileged_copy(approved.plan)
                    && !manifest
                        .find_by_source(&assessment.file.logical_source(&assessment.category.name))
                        .is_some_and(|entry| {
                            assessment.file.has_unchanged_personal_ownership(entry)
                        })
            })
            .count()
            + additional_admin_count
            + generated_relocation_admin_count;
        if admin_count > 0
            && !self.context.running_as_admin
            && !interaction.authorize_admin(admin_count).await?
        {
            bail!("administrator permission was not granted");
        }

        let report = AppUpgradeLifecycleReport {
            files: Vec::new(),
            updated_categories: Vec::new(),
            skipped: 0,
            failed: 0,
            user_modified: 0,
            restart_hints: BTreeSet::new(),
            lifecycle: LifecycleResultV1::new(LifecycleOperation::Upgrade, false),
        };
        let changed = self
            .secret_changes
            .lock()
            .map_err(|_| anyhow::anyhow!("secret change lock poisoned"))?
            .clone();
        // A permission-bearing template still takes the reviewed path on a
        // byte-identical upgrade. Do not rewrite its unchanged file receipts.
        let original_manifest = manifest.clone();
        let mut state = UpgradeState {
            approved,
            manifest,
            report,
            changed,
        };
        for entry in selected_entries {
            self.upgrade_installed_app_file(
                entry,
                &mut assessments,
                &request,
                &mut state,
                interaction,
            )
            .await?;
        }

        self.install_added_app_files(assessments, &mut state)
            .await?;
        let UpgradeState {
            approved,
            manifest,
            mut report,
            changed,
        } = state;
        if !approved.action_irs.is_empty() {
            bail!("approved App update actions were not consumed by lifecycle execution");
        }
        if manifest != original_manifest || !changed.is_empty() {
            save_manifest(&self.io(), &self.context.shine_dir, &manifest).await?;
        }
        // A changed receipt alone gives no execution authority. Only dispatch
        // a category's hook list if each indexed hook was reviewed for execution.
        let categories = categories
            .into_iter()
            .filter(|category| {
                let target = format!("app/{}", category.name);
                (0..category.post_upgrade.len()).all(|index| {
                    let resource = format!("hook:{index}");
                    approved.plan.steps.iter().any(|step| {
                        step.target == target
                            && step.resource.as_deref() == Some(resource.as_str())
                            && step.action == PlanActionV1::Execute
                    })
                })
            })
            .collect();
        let hooks = self
            .run_app_hooks(
                AppHookRequest {
                    categories,
                    changed: changed.clone(),
                    phase: AppHookPhase::PostUpgrade,
                    show_success: request.show_hook_success,
                },
                observer,
            )
            .await;
        report.lifecycle.outcomes.extend(hooks.outcomes);
        report.updated_categories = changed.into_iter().collect();
        Ok(report)
    }

    async fn prepare_app_upgrade(
        &self,
        request: &AppUpgradeRequest,
        prepared: &crate::runtime::planner::PreparedAppPlan,
        observer: &mut impl RuntimeObserver,
    ) -> Result<PreparedUpgrade> {
        let manifest = load_manifest(&self.host, &self.context.shine_dir).await?;
        let selected_entries = manifest
            .effective_entries(request.category.as_deref())
            .into_iter()
            .cloned()
            .collect();
        let mut categories = Vec::new();
        for category in &prepared.installed_categories {
            let prefix = format!("app/{category}/");
            if !self
                .presets
                .paths()
                .any(|logical| logical.starts_with(&prefix))
            {
                continue;
            }
            let mut loaded = self.app_categories(Some(category))?;
            categories.append(&mut loaded);
            if !self.context.is_external_presets {
                let _ = self
                    .reconcile_app_cache(
                        AppCacheRequest {
                            prefix: format!("app/{category}"),
                            dry_run: false,
                            remove: false,
                            purge: false,
                            overwrite: true,
                        },
                        Some(&prepared.plan),
                    )
                    .await?;
            }
        }
        for category in &mut categories {
            for file in &mut category.files {
                if let Some(review) =
                    file.reviewed_json_keys(&prepared.plan, &format!("app/{}", category.name))
                {
                    file.apply_json_review(review);
                }
            }
        }
        validate_app_destinations(self, &categories)?;
        let assessments = self
            .assess_app_files(
                &categories,
                AppAssessmentPolicy::Upgrade(&prepared.plan),
                &manifest,
                observer,
            )
            .await?
            .into_iter()
            .map(|assessment| {
                (
                    assessment.file.logical_source(&assessment.category.name),
                    assessment,
                )
            })
            .collect::<BTreeMap<_, _>>();
        Ok(PreparedUpgrade {
            manifest,
            selected_entries,
            categories,
            assessments,
        })
    }
    async fn upgrade_installed_app_file(
        &self,
        entry: AppEntry,
        assessments: &mut BTreeMap<String, AssessedAppFile>,
        request: &AppUpgradeRequest,
        state: &mut UpgradeState<'_>,
        interaction: &mut impl RuntimeInteraction,
    ) -> Result<()> {
        let UpgradeState {
            approved,
            manifest,
            report,
            changed,
        } = state;

        let Some((category_name, file_rel)) = app_source_parts(&entry.source) else {
            report.skipped += 1;
            report.lifecycle.push(
                LifecycleOutcomeV1::new(
                    "app/unknown",
                    None::<String>,
                    LifecycleStatus::Skipped,
                    [],
                )
                .with_diagnostic_code("app_manifest_source_invalid"),
            );
            return Ok(());
        };

        let Some(assessment) = assessments.remove(&entry.logical_source()) else {
            return self
                .prune_stale_app_file(entry, request, state, interaction)
                .await;
        };
        if entry.destination != assessment.destination
            && assessment.file.has_unchanged_personal_ownership(&entry)
        {
            let resource = assessment.file.source_rel.display().to_string();
            let target = format!("app/{category_name}");
            let approved_move = approved.plan.steps.iter().any(|step| {
                step.target == target
                    && step.resource.as_deref() == Some(resource.as_str())
                    && step.kind == Some(crate::plan::PlanStepKindV1::AppPersonalReceiptRelocation)
            });
            if approved_move {
                match self.host.metadata(&assessment.destination).await {
                    Err(error)
                        if error.is_not_found()
                            && !manifest.claims_path(&assessment.destination) => {}
                    Err(error) if !error.is_not_found() => {
                        return Err(
                            error.into_anyhow("checking personal JSON relocation destination")
                        );
                    }
                    _ => bail!("personal JSON relocation destination is occupied"),
                }
                manifest.upsert(app_entry(&assessment, entry.content_hash, None));
                changed.insert(category_name.to_owned());
                report.lifecycle.push(LifecycleOutcomeV1::new(
                    target,
                    Some(resource),
                    LifecycleStatus::Changed,
                    [LifecycleEffect::ReceiptWritten],
                ));
                report.files.push(app_upgrade_file_report(
                    &assessment,
                    AppFileOutcome::Installed,
                ));
                return Ok(());
            }
        }
        if assessment
            .file
            .keeps_personal_file(&entry, &assessment.destination)
            || assessment.unchanged_privileged_copy(approved.plan)
        {
            report.skipped += 1;
            report.lifecycle.push(LifecycleOutcomeV1::new(
                format!("app/{category_name}"),
                Some(file_rel.to_string()),
                LifecycleStatus::Unchanged,
                [],
            ));
            report.files.push(app_upgrade_file_report(
                &assessment,
                AppFileOutcome::Unchanged,
            ));
            return Ok(());
        }
        if assessment
            .file
            .generator
            .as_ref()
            .is_some_and(|generator| !generator.auto)
            && !assessment
                .file
                .reviewed_json_keys(approved.plan, &format!("app/{category_name}"))
                .is_some_and(|r| !r.adopted.is_empty())
        {
            report.skipped += 1;
            report.lifecycle.push(
                LifecycleOutcomeV1::new(
                    format!("app/{category_name}"),
                    Some(file_rel.to_string()),
                    LifecycleStatus::Skipped,
                    [],
                )
                .with_diagnostic_code("app_manual_refresh_required"),
            );
            return Ok(());
        }
        let record_modified = |report: &mut AppUpgradeLifecycleReport| {
            report.user_modified += 1;
            report.skipped += 1;
            report.lifecycle.push(LifecycleOutcomeV1::new(
                format!("app/{category_name}"),
                Some(file_rel.to_string()),
                LifecycleStatus::Preserved,
                [LifecycleEffect::UserResourcePreserved],
            ));
            report.files.push(app_upgrade_file_report(
                &assessment,
                AppFileOutcome::UserModified,
            ));
        };
        let content = match &assessment.content {
            AppContentAssessment::Ready(content) => content.as_slice(),
            AppContentAssessment::NotEvaluated => {
                // Upgrade assessment skips files the approved plan preserves.
                record_modified(report);
                return Ok(());
            }
            AppContentAssessment::TrustRequired { error }
            | AppContentAssessment::EvaluationFailed { error } => {
                report.failed += 1;
                report.lifecycle.push(
                    LifecycleOutcomeV1::new(
                        format!("app/{category_name}"),
                        Some(file_rel.to_string()),
                        LifecycleStatus::Failed,
                        [LifecycleEffect::ManagedResourcePreserved],
                    )
                    .with_diagnostic_code("app_generator_unavailable"),
                );
                report.files.push(app_upgrade_file_report(
                    &assessment,
                    AppFileOutcome::GeneratorFailed(error.clone()),
                ));
                return Ok(());
            }
        };
        let desired_hash = desired_app_hash(&assessment.file, content)?;
        let desired_destination = assessment.destination.clone();
        let relocated = desired_destination != entry.destination;
        if relocated
            && (manifest.claims_path(&desired_destination)
                || self.host.metadata(&desired_destination).await.is_ok())
        {
            report.user_modified += 1;
            report.skipped += 1;
            report.lifecycle.push(
                LifecycleOutcomeV1::new(
                    format!("app/{category_name}"),
                    Some(file_rel.to_string()),
                    LifecycleStatus::Conflict,
                    [],
                )
                .with_diagnostic_code("app_destination_occupied"),
            );
            return Ok(());
        }
        let current_hash = if relocated && entry.install_strategy.has_only_personal_keys() {
            None
        } else {
            self.installed_app_hash(&entry).await?
        };
        if current_hash.is_some_and(|hash| hash != entry.content_hash) {
            record_modified(report);
            return Ok(());
        }
        if !relocated
            && entry.install_strategy == assessment.file.install_strategy
            && current_hash == Some(entry.content_hash)
            && desired_hash == entry.content_hash
        {
            report.skipped += 1;
            report.lifecycle.push(LifecycleOutcomeV1::new(
                format!("app/{category_name}"),
                Some(file_rel.to_string()),
                LifecycleStatus::Unchanged,
                [],
            ));
            report.files.push(app_upgrade_file_report(
                &assessment,
                AppFileOutcome::Unchanged,
            ));
            return Ok(());
        }
        let target = format!("app/{category_name}");
        let resource = assessment.file.source_rel.display().to_string();
        self.prepare_generated_json_adoption(approved, &assessment, manifest, content)
            .await?;
        let action_index = approved.action_irs.iter().position(|ir| {
                matches!(ir.actions.as_slice(), [action] if action.target == target && action.resource == resource)
            });
        let mut completion = FileUpgradeCompletion::Unjournaled;
        let installed = if let Some(index) = action_index {
            let action_ir = approved.action_irs.remove(index);
            let is_json = matches!(
                action_ir.actions.as_slice(),
                [action] if matches!(action.kind, crate::action::ActionKindV1::MergeManagedJson { .. })
            );
            let is_relocation = matches!(
                action_ir.actions.as_slice(),
                [action] if matches!(
                    action.kind,
                    crate::action::ActionKindV1::RelocateManagedFile { .. }
                        | crate::action::ActionKindV1::RelocateManagedJson { .. }
                )
            );
            let execution = if is_relocation {
                if matches!(
                    action_ir.actions.as_slice(),
                    [action] if matches!(
                        action.kind,
                        crate::action::ActionKindV1::RelocateManagedJson { .. }
                    )
                ) {
                    self.execute_app_managed_json_relocation_approved(
                        approved.plan,
                        approved.approval,
                        action_ir,
                        content,
                    )
                    .await?
                } else {
                    self.execute_app_managed_file_relocation_approved(
                        approved.plan,
                        approved.approval,
                        action_ir,
                        content,
                    )
                    .await?
                }
            } else if is_json {
                self.execute_app_managed_json_merge_approved(
                    approved.plan,
                    approved.approval,
                    action_ir,
                    content,
                )
                .await?
            } else {
                self.execute_app_managed_file_update_approved(
                    approved.plan,
                    approved.approval,
                    action_ir,
                    content,
                )
                .await?
            };
            completion = if is_relocation {
                FileUpgradeCompletion::JournaledRelocation(execution)
            } else {
                FileUpgradeCompletion::JournaledUpdate(execution)
            };
            Ok(InstallOutcome::Installed { hash: desired_hash })
        } else {
            if relocated && assessment.file.generator.is_none() {
                bail!("static App relocation requires an approved relocation action");
            }
            self.install_app_content(
                &assessment.file,
                content,
                &desired_destination,
                (!relocated).then(|| {
                    (
                        &entry,
                        assessment.file.reviewed_json_keys(approved.plan, &target),
                    )
                }),
                false,
                false,
            )
            .await
        };
        let resource_written = !matches!(installed, Ok(InstallOutcome::AlreadyManaged));
        let hash = match installed {
            Ok(InstallOutcome::Installed { hash })
            | Ok(InstallOutcome::BackedUpAndInstalled { hash, .. }) => hash,
            Ok(InstallOutcome::AlreadyManaged) => desired_hash,
            Ok(InstallOutcome::DryRun) => unreachable!(),
            Err(error) => {
                report.failed += 1;
                report.lifecycle.push(
                    LifecycleOutcomeV1::new(
                        format!("app/{category_name}"),
                        Some(file_rel.to_string()),
                        LifecycleStatus::Failed,
                        [],
                    )
                    .with_diagnostic_code("app_upgrade_failed"),
                );
                report.files.push(app_upgrade_file_report(
                    &assessment,
                    AppFileOutcome::Failed(format!("{error:#}")),
                ));
                return Ok(());
            }
        };
        if relocated && !matches!(&completion, FileUpgradeCompletion::JournaledRelocation(_)) {
            match self
                .uninstall_app_entry(self.io(), &entry, false, false)
                .await
            {
                Ok(UninstallOutcome::Removed)
                | Ok(UninstallOutcome::RestoredBackup { .. })
                | Ok(UninstallOutcome::NotFound) => {
                    manifest.remove_by_dest(&entry.destination);
                }
                _ => {
                    let rollback = AppEntry {
                        source: entry.source.clone(),
                        destination: desired_destination.clone(),
                        backup: None,
                        content_hash: hash,
                        install_strategy: assessment.file.install_strategy.clone(),
                        uses_env: true,
                        requires_admin: assessment.file.requires_admin,
                    };
                    let _ = self
                        .uninstall_app_entry(self.io(), &rollback, false, true)
                        .await;
                    report.failed += 1;
                    report.lifecycle.push(
                        LifecycleOutcomeV1::new(
                            format!("app/{category_name}"),
                            Some(file_rel.to_string()),
                            LifecycleStatus::Failed,
                            [],
                        )
                        .with_diagnostic_code("app_relocation_rollback"),
                    );
                    return Ok(());
                }
            }
        }
        manifest.upsert(app_entry(
            &assessment,
            hash,
            if relocated {
                None
            } else {
                entry.backup.clone()
            },
        ));
        match completion {
            FileUpgradeCompletion::Unjournaled => {}
            FileUpgradeCompletion::JournaledUpdate(execution)
            | FileUpgradeCompletion::JournaledRelocation(execution) => {
                self.persist_app_operation(manifest, &execution).await?;
            }
        }
        changed.insert(category_name.to_string());
        if let Some(hint) = &assessment.file.restart_hint {
            report.restart_hints.insert(hint.clone());
        }
        let mut effects = Vec::new();
        if resource_written {
            effects.push(LifecycleEffect::ResourceWritten);
        }
        effects.push(LifecycleEffect::ReceiptWritten);
        if relocated {
            effects.push(LifecycleEffect::ResourceRemoved);
        }
        report.lifecycle.push(LifecycleOutcomeV1::new(
            format!("app/{category_name}"),
            Some(file_rel.to_string()),
            LifecycleStatus::Changed,
            effects,
        ));
        report.files.push(app_upgrade_file_report(
            &assessment,
            AppFileOutcome::Installed,
        ));
        Ok(())
    }
    async fn install_added_app_files(
        &self,
        assessments: BTreeMap<String, AssessedAppFile>,
        state: &mut UpgradeState<'_>,
    ) -> Result<()> {
        let UpgradeState {
            manifest,
            report,
            changed,
            ..
        } = state;
        // Newly introduced files are installed only within already-installed
        // categories and never for manual-refresh generators.
        for (source, assessment) in assessments {
            if assessment
                .file
                .generator
                .as_ref()
                .is_some_and(|generator| !generator.auto)
                || manifest.find_by_source(&source).is_some()
                || manifest.claims_path(&assessment.destination)
            {
                continue;
            }
            if assessment.file.install_strategy.is_copy()
                && self.host.metadata(&assessment.destination).await.is_ok()
            {
                report.skipped += 1;
                report.lifecycle.push(
                    LifecycleOutcomeV1::new(
                        format!("app/{}", assessment.category.name),
                        Some(assessment.file.source_rel.display().to_string()),
                        LifecycleStatus::Conflict,
                        [],
                    )
                    .with_diagnostic_code("app_destination_occupied"),
                );
                continue;
            }
            let Some(content) = assessment.content.bytes() else {
                report.failed += 1;
                continue;
            };
            match self
                .install_app_content(
                    &assessment.file,
                    content,
                    &assessment.destination,
                    None,
                    false,
                    true,
                )
                .await
            {
                Ok(InstallOutcome::Installed { hash })
                | Ok(InstallOutcome::BackedUpAndInstalled { hash, .. }) => {
                    manifest.upsert(app_entry(&assessment, hash, None));
                    changed.insert(assessment.category.name.clone());
                    if let Some(hint) = &assessment.file.restart_hint {
                        report.restart_hints.insert(hint.clone());
                    }
                    report.lifecycle.push(LifecycleOutcomeV1::new(
                        format!("app/{}", assessment.category.name),
                        Some(assessment.file.source_rel.display().to_string()),
                        LifecycleStatus::Changed,
                        [
                            LifecycleEffect::ResourceWritten,
                            LifecycleEffect::ReceiptWritten,
                        ],
                    ));
                    report.files.push(app_upgrade_file_report(
                        &assessment,
                        AppFileOutcome::Installed,
                    ));
                }
                Ok(InstallOutcome::AlreadyManaged | InstallOutcome::DryRun) => {
                    report.skipped += 1;
                }
                Err(error) => {
                    report.failed += 1;
                    report.lifecycle.push(
                        LifecycleOutcomeV1::new(
                            format!("app/{}", assessment.category.name),
                            Some(assessment.file.source_rel.display().to_string()),
                            LifecycleStatus::Failed,
                            [],
                        )
                        .with_diagnostic_code("app_install_failed"),
                    );
                    report.files.push(app_upgrade_file_report(
                        &assessment,
                        AppFileOutcome::Failed(format!("{error:#}")),
                    ));
                }
            }
        }
        Ok(())
    }
    async fn prune_stale_app_file(
        &self,
        entry: AppEntry,
        request: &AppUpgradeRequest,
        state: &mut UpgradeState<'_>,
        interaction: &mut impl RuntimeInteraction,
    ) -> Result<()> {
        let UpgradeState {
            approved,
            manifest,
            report,
            changed,
        } = state;
        let (category_name, file_rel) =
            app_source_parts(&entry.source).expect("validated App source");

        let should_remove = request.prune_stale
            || (request.prompt_stale && interaction.confirm("app_prune_stale", false)?);
        if !should_remove {
            report.skipped += 1;
            report.lifecycle.push(
                LifecycleOutcomeV1::new(
                    format!("app/{category_name}"),
                    Some(file_rel.to_string()),
                    LifecycleStatus::Skipped,
                    [],
                )
                .with_diagnostic_code("app_stale_source_preserved"),
            );
            return Ok(());
        }
        let target = format!("app/{category_name}");
        let resource = file_rel.to_string();
        let action_index = approved.action_irs.iter().position(|ir| {
                    matches!(ir.actions.as_slice(), [action] if action.target == target && action.resource == resource)
                });
        let approved_remove = approved.plan.steps.iter().any(|step| {
            step.target == target
                && step.resource.as_deref() == Some(resource.as_str())
                && step.action == crate::plan::PlanActionV1::Remove
                && step.kind == Some(crate::plan::PlanStepKindV1::AppStalePrune)
        });
        let mut journal_execution = None;
        let outcome = if let Some(index) = action_index {
            let action_ir = approved.action_irs.remove(index);
            let is_json = matches!(
                action_ir.actions.as_slice(),
                [action] if matches!(action.kind, ActionKindV1::RemoveManagedJson { .. })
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
            let outcome = match execution.backup.clone() {
                Some(backup) => UninstallOutcome::RestoredBackup { backup },
                None => UninstallOutcome::Removed,
            };
            journal_execution = Some(execution);
            outcome
        } else if approved_remove && entry.install_strategy.has_only_personal_keys() {
            UninstallOutcome::NotFound
        } else if approved_remove {
            match self.host.metadata(&entry.destination).await {
                Err(error) if error.is_not_found() && entry.backup.is_none() => {
                    UninstallOutcome::NotFound
                }
                Ok(_) => {
                    bail!("stale App removal destination changed after Plan approval")
                }
                Err(error) => {
                    return Err(
                        error.into_anyhow("observing stale App removal destination after approval")
                    );
                }
            }
        } else {
            self.uninstall_app_entry(self.action_io(), &entry, false, false)
                .await?
        };
        let (effects, remove, file_outcome) = match outcome {
            UninstallOutcome::Removed => (
                vec![
                    LifecycleEffect::ResourceRemoved,
                    LifecycleEffect::ReceiptRemoved,
                ],
                true,
                AppFileOutcome::Removed,
            ),
            UninstallOutcome::RestoredBackup { .. } => (
                vec![
                    LifecycleEffect::BackupRestored,
                    LifecycleEffect::ReceiptRemoved,
                ],
                true,
                AppFileOutcome::Restored,
            ),
            UninstallOutcome::NotFound => (
                vec![LifecycleEffect::ReceiptRemoved],
                true,
                AppFileOutcome::Missing,
            ),
            UninstallOutcome::UserModified => (
                vec![LifecycleEffect::UserResourcePreserved],
                false,
                AppFileOutcome::UserModified,
            ),
            UninstallOutcome::ForceRemoved | UninstallOutcome::ForceRestoredBackup { .. } => {
                unreachable!()
            }
            UninstallOutcome::DryRun => unreachable!(),
        };
        let status = file_outcome.status();
        if remove {
            manifest.remove_by_source(&entry.source);
            if let Some(execution) = journal_execution {
                self.persist_app_operation(manifest, &execution).await?;
            }
            changed.insert(category_name.to_string());
        } else {
            report.user_modified += 1;
            report.skipped += 1;
        }
        report.lifecycle.push(LifecycleOutcomeV1::new(
            format!("app/{category_name}"),
            Some(file_rel.to_string()),
            status,
            effects,
        ));
        report.files.push(
            AppFileReportContext {
                category: category_name.to_string(),
                source: PathBuf::from(file_rel),
                destination: entry.destination,
                transforms: Vec::new(),
                backup: entry.backup,
                uninstall_strategy: None,
                restart_hint: None,
            }
            .finish(file_outcome),
        );
        Ok(())
    }
}
