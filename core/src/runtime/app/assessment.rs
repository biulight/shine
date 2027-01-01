//! One-pass App content assessment; named policies retain generator execution and failure timing.
use super::*;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum StaticAssessmentMode {
    Inspect,
    InstallPreview,
}

// Only a static JSON merge that might relinquish all declared keys needs the
// installed object before rendering. Other transform failures keep their ordering.
fn needs_ownership_observation(file: &AppFile, entry: Option<&AppEntry>) -> bool {
    file.generator.is_none()
        && matches!(
            (&file.install_strategy, entry.map(|e| &e.install_strategy)),
            (AppInstallStrategy::JsonMerge { managed_keys: declared, .. },
             Some(AppInstallStrategy::JsonMerge { managed_keys: owned, .. }))
             if declared.iter().all(|key| !owned.contains(key))
        )
}

impl<H> CoreRuntime<H> {
    /// A merge with no owned keys needs only an empty object, even when retiring old keys.
    pub(in crate::runtime) fn static_app_content(
        &self,
        category: &str,
        file: &AppFile,
    ) -> Result<Vec<u8>> {
        if file.install_strategy.has_only_personal_keys() {
            return Ok(b"{}".to_vec());
        }
        crate::install::transforms::apply(
            &file.transforms,
            self.app_source_bytes(category, file)?,
            &self.context.env,
        )
        .with_context(|| format!("transform failed: {}", file.transforms.join(", ")))
    }

    pub(super) fn assess_app_files_static(
        &self,
        categories: &[AppCategory],
        manifest: &AppManifest,
        mode: StaticAssessmentMode,
    ) -> Result<Vec<AssessedAppFile>> {
        let mut assessed = Vec::new();
        for category in categories {
            for file in &category.files {
                let destination = self.app_destination(category, file)?;
                let entry = manifest.find_by_source(&file.logical_source(&category.name));
                let defer_generator =
                    entry.is_some_and(|entry| file.only_saved_personal_keys(entry));
                let defer = match mode {
                    StaticAssessmentMode::Inspect => {
                        file.generator.is_some() || needs_ownership_observation(file, entry)
                    }
                    StaticAssessmentMode::InstallPreview => {
                        file.generator.is_some() && defer_generator
                    }
                };
                let content = if defer {
                    AppContentAssessment::NotEvaluated
                } else {
                    AppContentAssessment::Ready(self.static_app_content(&category.name, file)?)
                };
                assessed.push(AssessedAppFile {
                    category: category.clone(),
                    file: file.clone(),
                    destination,
                    content,
                });
            }
        }
        Ok(assessed)
    }
}

impl<H: FileSystemHost + ProcessHost> CoreRuntime<H> {
    pub(super) async fn assess_app_files(
        &self,
        categories: &[AppCategory],
        policy: AppAssessmentPolicy<'_>,
        manifest: &AppManifest,
        observer: &mut impl RuntimeObserver,
    ) -> Result<Vec<AssessedAppFile>> {
        if policy == AppAssessmentPolicy::InstallPreview {
            return self.assess_app_files_static(
                categories,
                manifest,
                StaticAssessmentMode::InstallPreview,
            );
        }
        let preserve_errors = policy == AppAssessmentPolicy::InspectEvaluated;
        let mut ran_generator = false;
        let mut assessed = Vec::new();
        for category in categories {
            for file in &category.files {
                self.check_analysis_command()?;
                let destination = self.app_destination(category, file)?;
                let entry = manifest.find_by_source(&file.logical_source(&category.name));
                let row = |destination, content| AssessedAppFile {
                    category: category.clone(),
                    file: file.clone(),
                    destination,
                    content,
                };
                let deferred = match policy {
                    AppAssessmentPolicy::Upgrade(plan) => file
                        .plan_steps(plan, &format!("app/{}", category.name))
                        .any(|step| {
                            step.kind == Some(PlanStepKindV1::AppPersonalReceiptUpdate)
                                || step.action == PlanActionV1::Preserve
                                || (file.generator.is_some() && step.action == PlanActionV1::None)
                        }),
                    _ => false,
                };
                if deferred
                    || (preserve_errors && needs_ownership_observation(file, entry))
                    || (file.generator.is_some()
                        && !preserve_errors
                        && entry.is_some_and(|entry| file.has_unchanged_personal_ownership(entry)))
                {
                    assessed.push(row(destination, AppContentAssessment::NotEvaluated));
                    continue;
                }
                let fallback = || {
                    self.static_app_content(&category.name, file)
                        .map(AppContentAssessment::Ready)
                };
                let content = if let Some(generator) = &file.generator {
                    let generator = generator.selected(&self.context.env);
                    let explicit = match policy {
                        AppAssessmentPolicy::Upgrade(plan) => file
                            .reviewed_json_keys(plan, &format!("app/{}", category.name))
                            .is_some_and(|review| !review.adopted.is_empty()),
                        _ => true,
                    };
                    let triggered = self.context.env.contains_key(&generator.when_env)
                        && (explicit || generator.auto);
                    // A new automatic file can use the static fallback. A manual
                    // refresh requires a nonblank input even for a new file.
                    let missing = if generator.auto {
                        entry.is_some() && !triggered
                    } else {
                        generator.refresh_input_missing(&self.context.env)
                    };
                    let receipt_only = preserve_errors
                        && triggered
                        && entry.is_some_and(|e| {
                            e.destination == destination
                                && file.declares_only_saved_personal_keys(e)
                        })
                        && self.app_destination_metadata(&destination).await?.is_none();
                    if receipt_only || (preserve_errors && missing) {
                        assessed.push(row(destination, AppContentAssessment::NotEvaluated));
                        continue;
                    }
                    if preserve_errors && triggered {
                        let binding = || {
                            self.generator_analysis(
                                category,
                                file.source_rel
                                    .to_str()
                                    .context("App source is not UTF-8")?,
                                generator,
                            )
                        };
                        self.prepare_code_analysis(&[binding()?]).await?;
                        if let Err(error) = self.require_code_analysis(&binding()?) {
                            if error.is::<crate::analysis::TerminalFailure>() {
                                return Err(error);
                            }
                            assessed.push(row(
                                destination,
                                AppContentAssessment::EvaluationFailed {
                                    error: format!("{error:#}"),
                                },
                            ));
                            continue;
                        }
                    }
                    if preserve_errors
                        && triggered
                        && let Err(error) =
                            self.ensure_app_code_allowed(&category.name, "generator")
                    {
                        assessed.push(row(
                            destination,
                            AppContentAssessment::TrustRequired {
                                error: format!("{error:#}"),
                            },
                        ));
                        continue;
                    }
                    ran_generator |= triggered;
                    let content = match self
                        .run_app_generator(
                            AppGeneratorRequest {
                                category: category.name.clone(),
                                source: file.source_rel.display().to_string(),
                                generator: generator.clone(),
                                explicit,
                            },
                            observer,
                        )
                        .await
                    {
                        Ok(Some(bytes)) => AppContentAssessment::Generated(
                            crate::install::transforms::apply(
                                &file.transforms,
                                &bytes,
                                &self.context.env,
                            )
                            .with_context(|| {
                                format!("transform failed: {}", file.transforms.join(", "))
                            })?,
                        ),
                        Ok(None) => fallback()?,
                        Err(error) if error.is::<crate::analysis::TerminalFailure>() => {
                            return Err(error);
                        }
                        // A new source cannot fall back to a file the same upgrade will prune.
                        Err(error)
                            if matches!(policy, AppAssessmentPolicy::Upgrade(_))
                                && entry.is_none() =>
                        {
                            return Err(error);
                        }
                        Err(error)
                            if preserve_errors
                                || (manifest.find_by_dest(&destination).is_some()
                                    && self.host.metadata(&destination).await.is_ok()) =>
                        {
                            assessed.push(row(
                                destination,
                                AppContentAssessment::EvaluationFailed {
                                    error: format!("{error:#}"),
                                },
                            ));
                            continue;
                        }
                        Err(error) => return Err(error),
                    };
                    // Validate the effective output (including fallback) before pruning its donor.
                    if matches!(policy, AppAssessmentPolicy::Upgrade(_))
                        && generator.auto
                        && entry.is_none()
                        && !file.install_strategy.is_copy()
                    {
                        desired_app_hash(
                            file,
                            content.bytes().context("missing evaluated App content")?,
                        )?;
                    }
                    content
                } else {
                    fallback()?
                };
                assessed.push(row(destination, content));
            }
        }
        // A generator can change the reviewed source even without a lock wait.
        if ran_generator && !preserve_errors {
            self.verify_configuration().await?;
        }
        Ok(assessed)
    }
}
