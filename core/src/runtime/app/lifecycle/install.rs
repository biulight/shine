//! App install phases. The caller retains the lifecycle lock and exact approval.
use super::super::*;

struct InstallState {
    manifest: AppManifest,
    report: AppLifecycleReport,
    changed: BTreeSet<String>,
}
struct PreparedInstall {
    state: InstallState,
    categories: Vec<AppCategory>,
    assessed: Vec<AssessedAppFile>,
}
impl<H: FileSystemHost + PrivilegedFileSystemHost + ProcessHost> CoreRuntime<H> {
    pub(in crate::runtime) async fn install_apps_inner(
        &self,
        request: AppLifecycleRequest,
        plan: Option<&PlanV1>,
        mut approved: Option<ApprovedAppInstall<'_>>,
        changed: BTreeSet<String>,
        observer: &mut impl RuntimeObserver,
        interaction: &mut impl RuntimeInteraction,
    ) -> Result<AppLifecycleReport> {
        let PreparedInstall {
            mut state,
            categories,
            assessed,
        } = self
            .prepare_app_install(&request, plan, changed.clone(), observer, interaction)
            .await
            .map_err(|error| match plan {
                Some(plan) => Self::app_partial_failure(error, plan, &changed, &BTreeSet::new()),
                None => error,
            })?;
        for assessment in assessed {
            if let Err(error) = self
                .install_app_file(assessment, &request, plan, &mut approved, &mut state)
                .await
            {
                let Some(plan) = plan else { return Err(error) };
                // Include durable receipt-only changes without scheduling a reload.
                let mut completed = state.changed;
                let mut hints = BTreeSet::new();
                for file in state.report.files {
                    if file.status == LifecycleStatus::Changed {
                        completed.insert(file.category);
                        hints.extend(file.restart_hint);
                    }
                }
                return Err(Self::app_partial_failure(error, plan, &completed, &hints));
            }
        }

        if let Some(approved) = approved
            && !approved.action_irs.is_empty()
        {
            bail!("approved App creation actions were not consumed by lifecycle execution");
        }
        self.finish_app_install(&request, categories, state, observer)
            .await
    }

    // Preparation intentionally retains cache reconciliation and generator effects.
    async fn prepare_app_install(
        &self,
        request: &AppLifecycleRequest,
        plan: Option<&PlanV1>,
        changed: BTreeSet<String>,
        observer: &mut impl RuntimeObserver,
        interaction: &mut impl RuntimeInteraction,
    ) -> Result<PreparedInstall> {
        let categories = self.app_categories(request.target.as_deref())?;
        if let Some(target) = &request.target
            && categories.is_empty()
        {
            bail!("app preset category not found: {target}");
        }
        validate_app_destinations(self, &categories)?;

        // Schema compatibility is checked before cache extraction, generator
        // execution, authorization, or destination mutation.
        let manifest = self.inspect_app_manifest().await?;
        let mut report = AppLifecycleReport::new(
            LifecycleOperation::Install,
            request.dry_run,
            categories.clone(),
        );
        for category in &categories {
            let cache = if self.context.is_external_presets {
                LifecycleOutcomeV1::new(
                    format!("app/{}", category.name),
                    Some("preset-cache"),
                    LifecycleStatus::Skipped,
                    [LifecycleEffect::UserResourcePreserved],
                )
                .with_diagnostic_code("app_external_preset_cache_preserved")
            } else {
                self.reconcile_app_cache(
                    AppCacheRequest {
                        prefix: format!("app/{}", category.name),
                        dry_run: request.dry_run,
                        remove: false,
                        purge: false,
                        overwrite: request.force,
                    },
                    plan,
                )
                .await?
            };
            report.lifecycle.push(cache);
        }

        // Preserve steps have no execution authority, including generator code.
        // Remove their files before assessment, not merely before the final write.
        let mut execution_categories = categories.clone();
        if let Some(plan) = plan {
            for category in &mut execution_categories {
                let target = format!("app/{}", category.name);
                let mut selected = Vec::new();
                for mut file in std::mem::take(&mut category.files) {
                    let resource = file.source_rel.display().to_string();
                    if !plan_preserves_app_file(plan, &target, &resource) {
                        if let Some(review) = file.reviewed_json_keys(plan, &target) {
                            file.apply_json_review(review);
                        }
                        selected.push(file);
                        continue;
                    }
                    let destination = self.app_destination(category, &file)?;
                    let backup = manifest
                        .find_by_dest(&destination)
                        .and_then(|entry| entry.backup.clone());
                    report.lifecycle.push(
                        LifecycleOutcomeV1::new(
                            &target,
                            Some(resource),
                            LifecycleStatus::Preserved,
                            [LifecycleEffect::UserResourcePreserved],
                        )
                        .with_diagnostic_code("app_user_modified"),
                    );
                    report.files.push(
                        AppFileReportContext {
                            category: category.name.clone(),
                            source: file.source_rel,
                            destination,
                            transforms: file.transforms,
                            backup,
                            uninstall_strategy: None,
                            restart_hint: file.restart_hint,
                        }
                        .finish(AppFileOutcome::UserModified),
                    );
                }
                category.files = selected;
            }
        }
        let assessed = self
            .assess_app_files(
                &execution_categories,
                if request.dry_run {
                    AppAssessmentPolicy::InstallPreview
                } else {
                    AppAssessmentPolicy::Install
                },
                &manifest,
                observer,
            )
            .await?;
        let admin_count = assessed
            .iter()
            .filter(|assessment| {
                assessment.file.requires_admin
                    && !assessment.keeps_personal_file(&manifest)
                    && !plan.is_some_and(|plan| assessment.unchanged_by_plan(plan))
            })
            .count();
        // Decide before dispatch, including any unprivileged sibling writes.
        if !request.dry_run
            && admin_count > 0
            && !self.context.running_as_admin
            && !interaction.authorize_admin(admin_count).await?
        {
            bail!("administrator permission was not granted");
        }

        Ok(PreparedInstall {
            state: InstallState {
                manifest,
                report,
                changed,
            },
            categories,
            assessed,
        })
    }

    async fn install_app_file(
        &self,
        assessment: AssessedAppFile,
        request: &AppLifecycleRequest,
        plan: Option<&PlanV1>,
        approved: &mut Option<ApprovedAppInstall<'_>>,
        state: &mut InstallState,
    ) -> Result<()> {
        let InstallState {
            manifest,
            report,
            changed,
        } = state;

        if let Some(conflict) = manifest.reserved_destination(&assessment.destination) {
            bail!("App install destination is reserved by an installation receipt ({conflict})");
        }
        let source = assessment.file.source_rel.clone();
        let target = format!("app/{}", assessment.category.name);
        if assessment.keeps_personal_file(manifest)
            || approved
                .as_ref()
                .is_some_and(|a| assessment.unchanged_by_plan(a.plan))
        {
            report.lifecycle.push(LifecycleOutcomeV1::new(
                &target,
                Some(source.display().to_string()),
                LifecycleStatus::Unchanged,
                [],
            ));
            let backup = manifest
                .find_by_dest(&assessment.destination)
                .and_then(|entry| entry.backup.clone());
            report.files.push(app_file_report(
                &assessment,
                AppFileOutcome::Unchanged,
                backup,
            ));
            return Ok(());
        }
        let content = match &assessment.content {
            AppContentAssessment::Ready(content) | AppContentAssessment::Generated(content) => {
                content.as_slice()
            }
            AppContentAssessment::NotEvaluated => {
                bail!("App assessment did not contain install content")
            }
            AppContentAssessment::TrustRequired { error }
            | AppContentAssessment::EvaluationFailed { error } => {
                report.lifecycle.push(
                    LifecycleOutcomeV1::new(
                        &target,
                        Some(source.display().to_string()),
                        LifecycleStatus::Preserved,
                        [LifecycleEffect::ManagedResourcePreserved],
                    )
                    .with_diagnostic_code("app_generator_unavailable"),
                );
                report.files.push(app_file_report(
                    &assessment,
                    AppFileOutcome::GeneratorPreserved(error.clone()),
                    None,
                ));
                return Ok(());
            }
        };
        let previous = manifest.find_by_dest(&assessment.destination).cloned();
        let mut journal_execution = None;
        let mut effects = Vec::new();
        let recreation = approved.as_ref().is_some_and(|a| {
            assessment.file.update_kind(a.plan, &target) == Some(&PlanStepKindV1::AppFileRecreation)
        });
        // Invalid generator output fails this file before any transaction starts.
        let reviewed = approved
            .as_mut()
            .map(|a| desired_app_hash(&assessment.file, content).map(|hash| (a, hash)));
        if !recreation
            && let Some(Ok((approved, hash))) = &reviewed
            && let Some(entry) = &previous
            && self
                .update_matching_app_receipt(
                    approved,
                    manifest,
                    &assessment,
                    entry,
                    *hash,
                    &mut effects,
                )
                .await?
        {
            report.lifecycle.push(LifecycleOutcomeV1::new(
                target,
                Some(source.display().to_string()),
                LifecycleStatus::Changed,
                [LifecycleEffect::ReceiptWritten],
            ));
            let mut file =
                app_file_report(&assessment, AppFileOutcome::Installed, entry.backup.clone());
            file.restart_hint = None;
            report.files.push(file);
            return Ok(());
        }
        let mut payload = Cow::Borrowed(content);
        let outcome = if let Some(Err(error)) = reviewed {
            Err(error)
        } else if let Some(Ok((approved, hash))) = reviewed
            && let Some(ir) = self
                .take_app_file_action(approved, &assessment, manifest, hash, &mut payload)
                .await?
        {
            let creates_backup = matches!(
                ir.actions[0].kind,
                ActionKindV1::CreateManagedFileWithBackup { .. }
            );
            let execution = self.execute_app_file_write(approved, ir, &payload).await?;
            let backup = execution.backup.clone().filter(|_| creates_backup);
            journal_execution = Some(execution);
            Ok(match backup {
                Some(backup) => InstallOutcome::BackedUpAndInstalled { backup, hash },
                None => InstallOutcome::Installed { hash },
            })
        } else if recreation {
            let entry = previous
                .as_ref()
                .context("missing App recreation receipt")?;
            self.recreate_unchanged_app_file(
                manifest,
                &assessment,
                entry,
                content,
                desired_app_hash(&assessment.file, content)?,
                &mut effects,
            )
            .await?
        } else {
            self.install_app_content(
                &assessment.file,
                content,
                &assessment.destination,
                previous.as_ref().map(|entry| {
                    (
                        entry,
                        approved
                            .as_ref()
                            .and_then(|a| assessment.file.reviewed_json_keys(a.plan, &target)),
                    )
                }),
                request.dry_run,
                request.force,
            )
            .await
        };
        let mut backup = previous.as_ref().and_then(|e| e.backup.clone());
        let (new_hash, file_outcome) = match outcome {
            Ok(InstallOutcome::Installed { hash }) => {
                effects.insert(0, LifecycleEffect::ResourceWritten);
                (
                    (!recreation || journal_execution.is_some()).then_some(hash),
                    AppFileOutcome::Installed,
                )
            }
            Ok(InstallOutcome::BackedUpAndInstalled { backup: path, hash }) => {
                effects.extend([
                    LifecycleEffect::BackupCreated,
                    LifecycleEffect::ResourceWritten,
                ]);
                backup = Some(path.clone());
                (Some(hash), AppFileOutcome::BackedUp(path))
            }
            Ok(InstallOutcome::AlreadyManaged) => {
                let hash = desired_app_hash(&assessment.file, content)?;
                if previous.as_ref().is_some_and(|entry| {
                    entry.content_hash == hash
                        && entry.install_strategy == assessment.file.install_strategy
                }) {
                    (None, AppFileOutcome::Unchanged)
                } else {
                    (Some(hash), AppFileOutcome::Installed)
                }
            }
            Ok(InstallOutcome::DryRun) => {
                if plan.and_then(|p| assessment.file.update_kind(p, &target))
                    != Some(&PlanStepKindV1::AppMatchingReceiptUpdate)
                {
                    effects.push(LifecycleEffect::ResourceWritePreviewed);
                }
                effects.push(LifecycleEffect::ReceiptWritePreviewed);
                (None, AppFileOutcome::PreviewInstall)
            }
            Err(error) => (None, AppFileOutcome::Failed(format!("{error:#}"))),
        };
        // A cleanup failure still leaves a durable change. Record it only after saving.
        if !request.dry_run
            && !effects.contains(&LifecycleEffect::ReceiptWritten)
            && let Some(hash) = new_hash
        {
            let mut next = app_entry(&assessment, hash, backup.clone());
            // A fallback may repair the same generated values while recording
            // new personal exceptions. Those exceptions still need to be saved.
            let same_fallback = if let Some(old) = &previous
                && old.uses_env
                && !next.uses_env
                && assessment.file.generator.is_some()
                && old.matches_source(&next.source)
                && old.requires_admin == next.requires_admin
                && old.content_hash == hash
            {
                let same = old.install_strategy == next.install_strategy;
                next.uses_env = same
                    || matches!((&old.install_strategy, &next.install_strategy),
                    (AppInstallStrategy::JsonMerge { managed_keys: before, .. },
                     AppInstallStrategy::JsonMerge { managed_keys: after, .. })
                    if before.len() == after.len() && assessment.file.reduces_json_ownership(old));
                same
            } else {
                false
            };
            if !same_fallback || journal_execution.is_some() {
                manifest.upsert(next);
                effects.push(LifecycleEffect::ReceiptWritten);
                if journal_execution.is_some() {
                    self.save_app_operation_receipt(manifest).await?;
                } else {
                    manifest.save(&self.io(), &self.context.shine_dir).await?;
                }
            }
        }
        let status = file_outcome.status();
        if status == LifecycleStatus::Changed {
            changed.insert(assessment.category.name.clone());
        }
        let mut lifecycle =
            LifecycleOutcomeV1::new(target, Some(source.display().to_string()), status, effects);
        if file_outcome.has_error() {
            lifecycle = lifecycle.with_diagnostic_code("app_install_failed");
        }
        let mut file = app_file_report(&assessment, file_outcome, backup);
        if lifecycle.effects == [LifecycleEffect::ReceiptWritePreviewed] {
            file.restart_hint = None;
        }
        report.lifecycle.push(lifecycle);
        report.files.push(file);
        if let Some(execution) = journal_execution {
            self.commit_app_managed_file_operation(&execution).await?;
        }
        Ok(())
    }

    async fn finish_app_install(
        &self,
        request: &AppLifecycleRequest,
        categories: Vec<AppCategory>,
        state: InstallState,
        observer: &mut impl RuntimeObserver,
    ) -> Result<AppLifecycleReport> {
        let InstallState {
            mut report,
            mut changed,
            manifest,
        } = state;
        if !request.dry_run {
            // Retain the empty installation record when no file succeeded.
            if manifest.entries.is_empty() {
                manifest.save(&self.io(), &self.context.shine_dir).await?;
            }
            changed.retain(|id| !report.lifecycle.app_target_failed(&format!("app/{id}")));
            let hooks = self
                .run_app_hooks(
                    AppHookRequest {
                        categories,
                        changed,
                        phase: AppHookPhase::PostInstall,
                        show_success: true,
                    },
                    observer,
                )
                .await;
            report.lifecycle.outcomes.extend(hooks.outcomes);
        }
        Ok(report)
    }
}
