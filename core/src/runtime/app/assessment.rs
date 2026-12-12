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
                let defer_generator = entry.is_some_and(|entry| {
                    entry.install_strategy.has_only_personal_keys()
                        && file.declares_only_saved_personal_keys(entry)
                });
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
        let mut assessed = Vec::new();
        for category in categories {
            for file in &category.files {
                self.check_analysis_command()?;
                let destination = self.app_destination(category, file)?;
                let entry = manifest.find_by_source(&file.logical_source(&category.name));
                if (preserve_errors && needs_ownership_observation(file, entry))
                    || (file.generator.is_some()
                        && !preserve_errors
                        && entry.is_some_and(|entry| file.has_unchanged_personal_ownership(entry)))
                {
                    assessed.push(AssessedAppFile {
                        category: category.clone(),
                        file: file.clone(),
                        destination,
                        content: AppContentAssessment::NotEvaluated,
                    });
                    continue;
                }
                if let AppAssessmentPolicy::Upgrade(plan) = policy
                    && plan_preserves_app_file(
                        plan,
                        &format!("app/{}", category.name),
                        &file.source_rel.display().to_string(),
                    )
                {
                    assessed.push(AssessedAppFile {
                        category: category.clone(),
                        file: file.clone(),
                        destination,
                        content: AppContentAssessment::NotEvaluated,
                    });
                    continue;
                }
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
                    // Install may use the static source. It cannot predict a manual refresh.
                    if preserve_errors
                        && !generator.auto
                        && generator.refresh_input_missing(&self.context.env)
                    {
                        assessed.push(AssessedAppFile {
                            category: category.clone(),
                            file: file.clone(),
                            destination,
                            content: AppContentAssessment::NotEvaluated,
                        });
                        continue;
                    }
                    if preserve_errors && triggered {
                        let binding = self.generator_analysis(
                            category,
                            file.source_rel
                                .to_str()
                                .context("App source is not UTF-8")?,
                            generator,
                        )?;
                        self.prepare_code_analysis(&[binding]).await?;
                        let binding = self.generator_analysis(
                            category,
                            file.source_rel
                                .to_str()
                                .context("App source is not UTF-8")?,
                            generator,
                        )?;
                        if let Err(error) = self.require_code_analysis(&binding) {
                            if error.is::<crate::analysis::TerminalFailure>() {
                                return Err(error);
                            }
                            assessed.push(AssessedAppFile {
                                category: category.clone(),
                                file: file.clone(),
                                destination,
                                content: AppContentAssessment::EvaluationFailed {
                                    error: format!("{error:#}"),
                                },
                            });
                            continue;
                        }
                    }
                    if preserve_errors
                        && triggered
                        && let Err(error) =
                            self.ensure_app_code_allowed(&category.name, "generator")
                    {
                        assessed.push(AssessedAppFile {
                            category: category.clone(),
                            file: file.clone(),
                            destination,
                            content: AppContentAssessment::TrustRequired {
                                error: format!("{error:#}"),
                            },
                        });
                        continue;
                    }
                    let raw = match self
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
                        Ok(Some(bytes)) => bytes,
                        Ok(None) => self.app_source_bytes(&category.name, file)?.to_vec(),
                        Err(error) if error.is::<crate::analysis::TerminalFailure>() => {
                            return Err(error);
                        }
                        Err(error)
                            if preserve_errors
                                || (manifest.find_by_dest(&destination).is_some()
                                    && self.host.metadata(&destination).await.is_ok()) =>
                        {
                            assessed.push(AssessedAppFile {
                                category: category.clone(),
                                file: file.clone(),
                                destination,
                                content: AppContentAssessment::EvaluationFailed {
                                    error: format!("{error:#}"),
                                },
                            });
                            continue;
                        }
                        Err(error) => return Err(error),
                    };
                    crate::install::transforms::apply(&file.transforms, &raw, &self.context.env)
                        .with_context(|| {
                            format!("transform failed: {}", file.transforms.join(", "))
                        })?
                } else {
                    self.static_app_content(&category.name, file)?
                };
                assessed.push(AssessedAppFile {
                    category: category.clone(),
                    file: file.clone(),
                    destination,
                    content: AppContentAssessment::Ready(content),
                });
            }
        }
        Ok(assessed)
    }
}
