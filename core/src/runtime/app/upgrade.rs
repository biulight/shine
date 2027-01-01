//! App upgrade phases. The caller retains the operation lock across every phase.
use super::*;

impl AssessedAppFile {
    pub(super) fn defers_manual_refresh(&self, plan: &PlanV1) -> bool {
        self.file.generator.as_ref().is_some_and(|g| !g.auto)
            && self
                .file
                .reviewed_json_keys(plan, &format!("app/{}", self.category.name))
                .is_none_or(|review| review.adopted.is_empty())
    }
}

struct UpgradeState<'a> {
    approved: ApprovedAppInstall<'a>,
    manifest: AppManifest,
    report: AppUpgradeLifecycleReport,
    changed: BTreeSet<String>,
}

impl UpgradeState<'_> {
    fn mark_changed(&mut self, a: &AssessedAppFile) {
        self.changed.insert(a.category.name.clone());
        self.report
            .restart_hints
            .extend(a.file.restart_hint.clone());
    }
}

impl AppUpgradeLifecycleReport {
    fn record_receipt_change(&mut self, assessment: &AssessedAppFile, resource: &str) {
        self.updated_categories
            .push(assessment.category.name.clone());
        self.record_file(
            assessment,
            resource,
            AppFileOutcome::Installed,
            [LifecycleEffect::ReceiptWritten],
            None,
        );
    }

    // The lifecycle row and file report describe the same outcome. Legacy
    // receipt paths can differ from the source spelling in the current preset.
    fn record_file(
        &mut self,
        assessment: &AssessedAppFile,
        resource: &str,
        outcome: AppFileOutcome,
        effects: impl IntoIterator<Item = LifecycleEffect>,
        diagnostic: Option<&str>,
    ) {
        let mut row = LifecycleOutcomeV1::new(
            format!("app/{}", assessment.category.name),
            Some(resource),
            outcome.status(),
            effects,
        );
        if let Some(code) = diagnostic {
            row = row.with_diagnostic_code(code);
        }
        let mut file = app_file_report(assessment, outcome, None);
        if row.effects == [LifecycleEffect::ReceiptWritten] {
            file.restart_hint = None;
        }
        self.lifecycle.push(row);
        self.files.push(file);
    }
}

struct PreparedUpgrade {
    lifecycle: LifecycleResultV1,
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
        actions: AppActions,
        observer: &mut impl RuntimeObserver,
        interaction: &mut impl RuntimeInteraction,
    ) -> Result<AppUpgradeLifecycleReport> {
        let AppActions {
            files: action_irs,
            changed,
        } = actions;
        let PreparedUpgrade {
            lifecycle,
            manifest,
            selected_entries,
            categories,
            mut assessments,
        } = match self
            .prepare_app_upgrade(&request, prepared, &action_irs, observer, interaction)
            .await
        {
            Ok(upgrade) => upgrade,
            // Secret files commit independently before ordinary file assessment.
            Err(error) if !changed.is_empty() => {
                return Err(self
                    .upgrade_failure(error, prepared, &changed, &BTreeSet::new())
                    .await);
            }
            Err(error) => return Err(error),
        };
        let report = AppUpgradeLifecycleReport {
            files: Vec::new(),
            updated_categories: Vec::new(),
            skipped: 0,
            failed: 0,
            user_modified: 0,
            restart_hints: BTreeSet::new(),
            lifecycle,
        };
        let mut state = UpgradeState {
            approved: ApprovedAppInstall {
                replace_managed: false,
                reviewed_targets: &prepared.reviewed_targets,
                plan: &prepared.plan,
                approval,
                action_irs,
            },
            manifest,
            report,
            changed,
        };
        let apply = async {
            // If all old sources retire, establish a new receipt before pruning
            // the last one. Claimed destinations still need their owner's removal.
            if request.prune_stale {
                let mut retiring = prepared
                    .plan
                    .steps
                    .iter()
                    .filter(|s| s.kind == Some(PlanStepKindV1::AppStalePrune))
                    .filter_map(|s| s.target.strip_prefix("app/"))
                    .collect::<BTreeSet<_>>();
                for entry in &selected_entries {
                    if assessments.contains_key(&entry.logical_source())
                        && let Some(id) = entry.inventory_category()
                    {
                        retiring.remove(id);
                    }
                }
                if !retiring.is_empty() {
                    let (free, pending) = assessments.into_iter().partition(|(_, a)| {
                        retiring.contains(a.category.name.as_str())
                            && !state.manifest.claims_path(&a.destination)
                    });
                    self.install_added_app_files(free, &mut state).await?;
                    assessments = pending;
                }
            }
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
            if !state.approved.action_irs.is_empty() {
                bail!("approved App update actions were not consumed by lifecycle execution");
            }
            Ok(())
        }
        .await;
        let UpgradeState {
            approved,
            mut report,
            changed,
            ..
        } = state;
        // Receipt-only changes are durable but do not request a reload.
        let mut updated = changed.clone();
        updated.extend(report.updated_categories);
        if let Err(error) = apply {
            return Err(self
                .upgrade_failure(error, prepared, &updated, &report.restart_hints)
                .await);
        }
        // A changed receipt alone gives no execution authority. Only dispatch
        // a category's hook list if each indexed hook was reviewed for execution.
        let categories: Vec<_> = categories
            .into_iter()
            .filter(|c| changed.contains(&c.name) && !c.post_upgrade.is_empty())
            .filter(|category| {
                let target = format!("app/{}", category.name);
                // A durable sibling does not make a partial category ready to reload.
                if report.lifecycle.app_target_failed(&target) {
                    return false;
                }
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
                    changed,
                    phase: AppHookPhase::PostUpgrade,
                    show_success: request.show_hook_success,
                },
                observer,
            )
            .await;
        report.lifecycle.outcomes.extend(hooks.outcomes);
        report.updated_categories = updated.into_iter().collect();
        Ok(report)
    }

    // Publish at the resource boundary. A later action may fail before the batch ends.
    async fn publish_upgrade_receipt(
        &self,
        state: &mut UpgradeState<'_>,
        assessment: &AssessedAppFile,
        transaction: Option<crate::runtime::AppOperationExecutionV1>,
    ) -> Result<()> {
        if transaction.is_some() {
            self.save_app_operation_receipt(&state.manifest).await?;
        } else {
            state
                .manifest
                .save(&self.io(), &self.context.shine_dir)
                .await?;
        }
        // The receipt is durable even if journal cleanup now fails.
        state.mark_changed(assessment);
        if let Some(execution) = transaction {
            self.commit_app_managed_file_operation(&execution).await?;
        }
        Ok(())
    }

    pub(in crate::runtime) fn app_partial_failure(
        mut error: anyhow::Error,
        plan: &PlanV1,
        changed: &BTreeSet<String>,
        restart_hints: &BTreeSet<String>,
    ) -> anyhow::Error {
        // The next transaction can fail after earlier receipts are durable.
        // Never run or retry a hook against an interrupted batch.
        if !changed.is_empty() {
            let targets = changed
                .iter()
                .map(|id| format!("app/{}", id.escape_debug()))
                .collect::<Vec<_>>()
                .join(", ");
            let mut detail =
                format!("App changes started for {targets}. Completed changes remain in place.");
            if plan.steps.iter().any(|step| {
                step.action == PlanActionV1::Execute
                    && step.resource.as_deref() == Some("hook:0")
                    && step
                        .target
                        .strip_prefix("app/")
                        .is_some_and(|id| changed.contains(id))
            }) {
                detail.push_str(if plan.operation == crate::plan::PlanOperationV1::Install {
                    " Pending post-install hooks did not run."
                } else {
                    " Pending post-upgrade hooks did not run."
                });
            }
            for hint in restart_hints {
                detail.push_str(&format!("\n  ! {}", hint.escape_debug()));
            }
            error = error.context(detail);
        }
        error
    }

    pub(in crate::runtime) async fn upgrade_failure(
        &self,
        mut error: anyhow::Error,
        prepared: &crate::runtime::planner::PreparedAppPlan,
        changed: &BTreeSet<String>,
        restart_hints: &BTreeSet<String>,
    ) -> anyhow::Error {
        error = Self::app_partial_failure(error, &prepared.plan, changed, restart_hints);
        // Only a planned replacement needs reinstallation, never a retired donor.
        if let Ok(manifest) = self.inspect_app_manifest().await
            && let Ok(secrets) = self.observed_secret_store().await
        {
            let installed = manifest.installed_categories(&secrets);
            for id in prepared.installed_categories.difference(&installed) {
                let target = format!("app/{id}");
                if let Ok(Some(category)) = self.parse_app_category(id)
                    && category.files.iter().any(|file| {
                        prepared.plan.steps.iter().any(|step| {
                            step.target == target
                                && step.action == PlanActionV1::Create
                                && step.resource.as_deref() == file.source_rel.to_str()
                        })
                    })
                {
                    error = error.context(format!(
                        "If app/{} still has no installation record after any pending recovery, preview `shine app install <category> --dry-run` before reinstalling.",
                        id.escape_debug()
                    ));
                }
            }
        }
        self.app_recovery_hint(error).await
    }

    pub(in crate::runtime) async fn app_recovery_hint(
        &self,
        mut error: anyhow::Error,
    ) -> anyhow::Error {
        let journal = self
            .context
            .shine_dir
            .join(crate::runtime::APP_OPERATION_JOURNAL_FILE);
        if self.host.metadata(&journal).await.is_ok()
            || self.secret_journal().await.is_ok_and(|j| j.is_some())
        {
            error = error.context(APP_RECOVERY_HINT);
        }
        error
    }

    async fn prepare_app_upgrade(
        &self,
        request: &AppUpgradeRequest,
        prepared: &crate::runtime::planner::PreparedAppPlan,
        action_irs: &[ActionIrV1],
        observer: &mut impl RuntimeObserver,
        interaction: &mut impl RuntimeInteraction,
    ) -> Result<PreparedUpgrade> {
        let manifest = self.inspect_app_manifest().await?;
        let selected_entries: Vec<_> = manifest
            .effective_entries(request.category.as_deref())
            .into_iter()
            .filter(|entry| {
                app_source_parts(&entry.source)
                    .is_none_or(|(id, _)| prepared.installed_categories.contains(id))
            })
            .cloned()
            .collect();
        let mut lifecycle = LifecycleResultV1::new(LifecycleOperation::Upgrade, false);
        let mut categories = Vec::new();
        for category in &prepared.installed_categories {
            let Some(loaded) = self.parse_app_category(category)? else {
                continue;
            };
            categories.push(loaded);
            if !self.context.is_external_presets {
                let outcome = self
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
                if outcome.status == LifecycleStatus::Changed {
                    lifecycle.push(outcome);
                }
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
        let additional_admin_count = action_irs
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
                        } | ActionKindV1::RelocateManagedFile {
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
            .filter(|entry| entry.requires_admin)
            .filter_map(|entry| assessments.get(&entry.logical_source()))
            .filter(|a| a.file.generator.is_some() && !a.file.requires_admin)
            .filter(|a| {
                let target = format!("app/{}", a.category.name);
                let source = format!("relocation-source:{}", a.file.source_rel.display());
                prepared.plan.steps.iter().any(|step| {
                    step.target == target
                        && step.resource.as_deref() == Some(&source)
                        && step.kind == Some(PlanStepKindV1::AppGeneratedRelocationSourceRemoval)
                })
            })
            .count();
        let admin_count = assessments
            .values()
            .filter(|assessment| {
                assessment.file.requires_admin
                    && assessment.content.bytes().is_some()
                    && !assessment.defers_manual_refresh(&prepared.plan)
                    && !assessment.unchanged_by_plan(&prepared.plan)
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
            && !prepared
                .plan
                .permissions
                .required
                .contains(&PermissionV1::Administrator)
        {
            bail!("App permissions changed after approval. Review the upgrade again.");
        }
        if admin_count > 0
            && !self.context.running_as_admin
            && !interaction.authorize_admin(admin_count).await?
        {
            bail!(crate::runtime::AdminAuthorizationDenied);
        }

        Ok(PreparedUpgrade {
            lifecycle,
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
            ..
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
        let target = format!("app/{category_name}");
        let kind = assessment.file.update_kind(approved.plan, &target);
        if matches!(
            kind,
            Some(
                PlanStepKindV1::AppPersonalReceiptRelocation
                    | PlanStepKindV1::AppPersonalReceiptUpdate
            )
        ) {
            let relocating = entry.destination != assessment.destination;
            let present = self
                .copy_destination_metadata(&assessment.destination)
                .await?
                .is_some();
            let receipt = if let Some(review) =
                assessment.file.reviewed_json_keys(approved.plan, &target)
                && !review.newly_personal.is_empty()
            {
                // No generator input. Add exceptions to the previous receipt without
                // accepting any other change in the declared managed set.
                let current = self
                    .host
                    .read(&entry.destination)
                    .await
                    .map_err(|e| e.into_anyhow("checking personal JSON settings"))?;
                review.validate_destination(Some(&current))?;
                let mut receipt = entry.clone();
                let AppInstallStrategy::JsonMerge { personal_keys, .. } =
                    &mut receipt.install_strategy
                else {
                    bail!("personal settings require a JSON receipt");
                };
                personal_keys.extend(review.newly_personal.iter().cloned());
                receipt
            } else {
                if present || (relocating && manifest.claims_path(&assessment.destination)) {
                    bail!("personal JSON destination is occupied");
                }
                let hash = if relocating {
                    entry.content_hash
                } else {
                    desired_app_hash(&assessment.file, b"{}")?
                };
                AppEntry {
                    uses_env: entry.uses_env,
                    ..app_entry(&assessment, hash, entry.backup.clone())
                }
            };
            if self.inspect_app_manifest().await?.entries != manifest.entries {
                bail!("App installation records changed. Review the upgrade again.");
            }
            manifest.upsert(receipt);
            manifest.save(&self.io(), &self.context.shine_dir).await?;
            report.record_receipt_change(&assessment, file_rel);
            return Ok(());
        }
        if assessment
            .file
            .keeps_personal_file(&entry, &assessment.destination)
            || assessment.unchanged_by_plan(approved.plan)
        {
            report.skipped += 1;
            report.record_file(&assessment, file_rel, AppFileOutcome::Unchanged, [], None);
            return Ok(());
        }
        if assessment.defers_manual_refresh(approved.plan) {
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
            report.record_file(
                &assessment,
                file_rel,
                AppFileOutcome::UserModified,
                [LifecycleEffect::UserResourcePreserved],
                None,
            );
        };
        let content = match &assessment.content {
            AppContentAssessment::Ready(content) | AppContentAssessment::Generated(content) => {
                content.as_slice()
            }
            AppContentAssessment::NotEvaluated => {
                if assessment
                    .file
                    .plan_steps(approved.plan, &target)
                    .any(|s| s.diagnostic_codes == ["app_generator_trigger_missing"])
                {
                    report.skipped += 1;
                    report.record_file(
                        &assessment,
                        file_rel,
                        AppFileOutcome::GeneratorPreserved(
                            "generator input missing, skipped update".into(),
                        ),
                        [LifecycleEffect::ManagedResourcePreserved],
                        Some("app_generator_trigger_missing"),
                    );
                } else {
                    record_modified(report);
                }
                return Ok(());
            }
            AppContentAssessment::TrustRequired { error }
            | AppContentAssessment::EvaluationFailed { error } => {
                report.failed += 1;
                report.record_file(
                    &assessment,
                    file_rel,
                    AppFileOutcome::GeneratorFailed(error.clone()),
                    [LifecycleEffect::ManagedResourcePreserved],
                    Some("app_generator_unavailable"),
                );
                return Ok(());
            }
        };
        let record_failure =
            |report: &mut AppUpgradeLifecycleReport, error: anyhow::Error, effects: Vec<_>| {
                report.failed += 1;
                report.record_file(
                    &assessment,
                    file_rel,
                    AppFileOutcome::Failed(format!("{error:#}")),
                    effects,
                    Some("app_upgrade_failed"),
                );
            };
        let desired_hash = match desired_app_hash(&assessment.file, content) {
            Ok(hash) => hash,
            Err(error)
                if assessment.file.generator.is_some()
                    && entry.destination == assessment.destination =>
            {
                record_failure(report, error, vec![]);
                return Ok(());
            }
            Err(error) => return Err(error),
        };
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
        let recreation = kind == Some(&PlanStepKindV1::AppFileRecreation);
        if (recreation || kind == Some(&PlanStepKindV1::AppGeneratedFileUpdate))
            && self
                .copy_destination_metadata(&desired_destination)
                .await?
                .is_none()
                != recreation
        {
            bail!("App update destination presence changed after approval");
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
        let mut effects = Vec::new();
        if !recreation
            && self
                .update_matching_app_receipt(
                    approved,
                    manifest,
                    &assessment,
                    &entry,
                    desired_hash,
                    &mut effects,
                )
                .await?
        {
            report.record_receipt_change(&assessment, file_rel);
            return Ok(());
        }
        if !relocated
            && entry.install_strategy == assessment.file.install_strategy
            && current_hash == Some(entry.content_hash)
            && desired_hash == entry.content_hash
        {
            report.skipped += 1;
            report.record_file(&assessment, file_rel, AppFileOutcome::Unchanged, [], None);
            return Ok(());
        }
        let mut completion = FileUpgradeCompletion::Unjournaled;
        let mut payload = Cow::Borrowed(content);
        let installed = if let Some(ir) = self
            .take_app_file_action(approved, &assessment, manifest, desired_hash, &mut payload)
            .await?
        {
            use FileUpgradeCompletion::{JournaledRelocation, JournaledUpdate};
            let (plan, approval) = (approved.plan, approved.approval);
            completion = match ir.actions[0].kind {
                ActionKindV1::RelocateManagedJson { .. } => JournaledRelocation(
                    self.execute_app_managed_json_relocation_approved(plan, approval, ir, content)
                        .await?,
                ),
                ActionKindV1::RelocateManagedFile { .. } => JournaledRelocation(
                    self.execute_app_managed_file_relocation_approved(plan, approval, ir, content)
                        .await?,
                ),
                _ => JournaledUpdate(self.execute_app_file_write(approved, ir, &payload).await?),
            };
            Ok(InstallOutcome::Installed { hash: desired_hash })
        } else if recreation {
            self.recreate_unchanged_app_file(
                manifest,
                &assessment,
                &entry,
                content,
                desired_hash,
                &mut effects,
            )
            .await?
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
                record_failure(report, error, effects);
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
        let transaction = match completion {
            FileUpgradeCompletion::Unjournaled => None,
            FileUpgradeCompletion::JournaledUpdate(execution)
            | FileUpgradeCompletion::JournaledRelocation(execution) => Some(execution),
        };
        if resource_written {
            effects.insert(0, LifecycleEffect::ResourceWritten);
        }
        if (recreation && transaction.is_none())
            || effects.contains(&LifecycleEffect::ReceiptWritten)
        {
            state.mark_changed(&assessment);
        } else {
            let backup = if relocated {
                None
            } else {
                entry.backup.clone()
            };
            manifest.upsert(app_entry(&assessment, hash, backup));
            self.publish_upgrade_receipt(state, &assessment, transaction)
                .await?;
            effects.push(LifecycleEffect::ReceiptWritten);
        }
        if relocated {
            effects.push(LifecycleEffect::ResourceRemoved);
        }
        state.report.record_file(
            &assessment,
            file_rel,
            AppFileOutcome::Installed,
            effects,
            None,
        );
        Ok(())
    }
    async fn install_added_app_files(
        &self,
        assessments: BTreeMap<String, AssessedAppFile>,
        state: &mut UpgradeState<'_>,
    ) -> Result<()> {
        // Newly introduced files are installed only within already-installed
        // categories and never for manual-refresh generators.
        for (source, assessment) in assessments {
            let UpgradeState {
                approved,
                manifest,
                report,
                ..
            } = state;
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
            let file = &assessment.file;
            let admin_json = file.requires_admin && !file.install_strategy.is_copy();
            if admin_json {
                self.verify_action_inputs().await?;
            }
            match self.host.metadata(&assessment.destination).await {
                Ok(_) => bail!("App creation destination is occupied after Plan approval"),
                Err(error) if !error.is_not_found() => {
                    return Err(error.into_anyhow("checking new App file destination"));
                }
                Err(_) => {}
            }
            let resource = assessment.file.source_rel.display().to_string();
            let Some(content) = assessment.content.bytes() else {
                report.failed += 1;
                report.record_file(
                    &assessment,
                    &resource,
                    AppFileOutcome::Failed("New App content unavailable".into()),
                    [],
                    Some("app_install_failed"),
                );
                continue;
            };
            let target = format!("app/{}", assessment.category.name);
            let inspect_json = |status: &str| {
                format!(
                    "Administrator JSON {} was {status}. Check the destination and back up personal settings before previewing `shine app install <category> --dry-run`.",
                    assessment.destination.display().to_string().escape_debug()
                )
            };
            let (hash, creation) = if !admin_json {
                let hash = desired_app_hash(file, content)?;
                let mut payload = Cow::Borrowed(content);
                let ir = self
                    .take_app_file_action(approved, &assessment, manifest, hash, &mut payload)
                    .await?
                    .context("missing approved App file creation")?;
                let execution = self.execute_app_file_write(approved, ir, &payload).await?;
                (hash, Some(execution))
            } else {
                let AppInstallStrategy::JsonMerge { managed_keys, .. } = &file.install_strategy
                else {
                    unreachable!()
                };
                match install_json_merge(
                    &self.io(),
                    content,
                    &assessment.destination,
                    None,
                    managed_keys,
                )
                .await
                .with_context(|| inspect_json("not confirmed written"))
                {
                    Ok(
                        InstallOutcome::Installed { hash }
                        | InstallOutcome::BackedUpAndInstalled { hash, .. },
                    ) => (hash, None),
                    Ok(InstallOutcome::AlreadyManaged | InstallOutcome::DryRun) => {
                        report.skipped += 1;
                        continue;
                    }
                    Err(error)
                        if state.changed.contains(&assessment.category.name)
                            || approved.plan.steps.iter().any(|s| {
                                s.target == target && s.kind == Some(PlanStepKindV1::AppStalePrune)
                            }) =>
                    {
                        return Err(error.context("failed to install new App file during upgrade"));
                    }
                    Err(error) => {
                        report.failed += 1;
                        report.record_file(
                            &assessment,
                            &resource,
                            AppFileOutcome::Failed(format!("{error:#}")),
                            [],
                            Some("app_install_failed"),
                        );
                        continue;
                    }
                }
            };
            manifest.upsert(app_entry(&assessment, hash, None));
            let published = self
                .publish_upgrade_receipt(state, &assessment, creation)
                .await;
            if admin_json {
                published.with_context(|| {
                    inspect_json("written but its installation record was not confirmed")
                })?;
            } else {
                published?;
            }
            state.report.record_file(
                &assessment,
                &resource,
                AppFileOutcome::Installed,
                [
                    LifecycleEffect::ResourceWritten,
                    LifecycleEffect::ReceiptWritten,
                ],
                None,
            );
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
        let mut steps = approved
            .plan
            .steps
            .iter()
            .filter(|step| step.target == target && step.resource.as_deref() == Some(file_rel));
        let remove = steps.clone().any(|step| {
            step.action == PlanActionV1::Remove && step.kind == Some(PlanStepKindV1::AppStalePrune)
        });
        let mut journal_execution = None;
        let outcome = if !remove {
            // A missing managed key is a user edit, not a missing destination.
            if !steps.any(|step| step.action == PlanActionV1::Preserve) {
                bail!("stale App resource has no matching approved step");
            }
            UninstallOutcome::UserModified
        } else if let Some(ir) = approved.take_action(&target, file_rel) {
            let (plan, approval) = (approved.plan, approved.approval);
            let execution = if matches!(ir.actions[0].kind, ActionKindV1::RemoveManagedJson { .. })
            {
                self.execute_app_managed_json_removal_approved(plan, approval, ir)
                    .await?
            } else {
                self.execute_app_managed_file_removal_approved(plan, approval, ir)
                    .await?
            };
            let outcome = match execution.backup.clone() {
                Some(backup) => UninstallOutcome::RestoredBackup { backup },
                None => UninstallOutcome::Removed,
            };
            journal_execution = Some(execution);
            outcome
        } else if entry.install_strategy.has_only_personal_keys() {
            UninstallOutcome::NotFound
        } else {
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
                if let Err(error) = self.persist_app_operation(manifest, &execution).await {
                    if self.app_removal_committed(&execution).await {
                        changed.insert(category_name.to_string());
                    }
                    return Err(error);
                }
            } else {
                manifest.save(&self.io(), &self.context.shine_dir).await?;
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
                uninstall_strategy: Some(entry.install_strategy),
                restart_hint: None,
            }
            .finish(file_outcome),
        );
        Ok(())
    }
}
