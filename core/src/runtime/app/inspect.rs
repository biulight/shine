//! Read-only App observations and pure status projection, separate from explicit generator execution.
use super::assessment::StaticAssessmentMode;
use super::*;

#[derive(Clone, Copy, Eq, PartialEq)]
enum AppInspectionMode {
    Deferred,
    Evaluated,
}

impl<H: FileSystemObservationHost> CoreRuntime<H> {
    pub(crate) async fn inspect_apps_read_only(
        &self,
        selected: &[String],
    ) -> Result<Vec<AppFileInspection>> {
        let (categories, manifest) = self.app_inspection_inputs(selected).await?;
        let assessments =
            self.assess_app_files_static(&categories, &manifest, StaticAssessmentMode::Inspect)?;
        self.observe_app_inspections(
            &categories,
            assessments,
            &manifest,
            AppInspectionMode::Deferred,
        )
        .await
    }
    /// Receipt-owned resources absent from the effective App metadata. No code is evaluated.
    pub(crate) async fn missing_app_sources(&self) -> Result<Vec<(String, String)>> {
        let manifest = load_manifest(&self.host, &self.context.shine_dir).await?;
        let mut receipts = BTreeMap::<&str, BTreeSet<&str>>::new();
        for entry in manifest.effective_entries(None) {
            if let Some((category, resource)) = app_source_parts(&entry.source) {
                receipts.entry(category).or_default().insert(resource);
            }
        }
        let mut missing = Vec::new();
        for (name, resources) in receipts {
            let active: BTreeSet<_> = self
                .parse_app_category(name)
                .with_context(|| format!("checking preset sources for installed App {name:?}"))?
                .into_iter()
                .flat_map(|category| category.files)
                .map(|file| file.logical_source(name))
                .collect();
            for resource in resources {
                if !active.contains(&logical_app_source_key(name, Path::new(resource))) {
                    missing.push((name.to_owned(), resource.to_owned()));
                }
            }
        }
        Ok(missing)
    }

    async fn app_inspection_inputs(
        &self,
        selected: &[String],
    ) -> Result<(Vec<AppCategory>, AppManifest)> {
        let categories = if selected.is_empty() {
            self.app_categories(None)?
        } else {
            selected
                .iter()
                .collect::<BTreeSet<_>>()
                .into_iter()
                .filter(|name| !name.is_empty() && !name.contains('/'))
                .filter_map(|name| self.parse_app_category(name).transpose())
                .collect::<Result<Vec<_>>>()?
        };
        let manifest = load_manifest(&self.host, &self.context.shine_dir).await?;
        if self.secret_observer().is_none()
            && categories
                .iter()
                .any(|category| !category.secret_files.is_empty())
        {
            return Err(crate::runtime::secret_files::managed::SecretObservationUnavailable.into());
        }
        Ok((categories, manifest))
    }
    async fn observe_app_inspections(
        &self,
        categories: &[AppCategory],
        assessments: Vec<AssessedAppFile>,
        manifest: &AppManifest,
        mode: AppInspectionMode,
    ) -> Result<Vec<AppFileInspection>> {
        let store = self.observed_secret_store().await?;
        let installed_categories = manifest.installed_categories(&store);
        let mut files = Vec::new();
        for mut assessment in assessments {
            let source = assessment.file.logical_source(&assessment.category.name);
            let entry = manifest.find_by_source(&source);
            let relocating = entry.is_some_and(|entry| entry.destination != assessment.destination);
            let exists = relocating
                && match self.host.metadata(&assessment.destination).await {
                    Ok(_) => true,
                    Err(error) if error.is_not_found() => false,
                    Err(error) => {
                        return Err(error.into_anyhow("observing App relocation destination"));
                    }
                };
            let occupied = super::super::app_change::occupied_relocation(
                entry,
                &assessment.destination,
                exists,
            ) || manifest
                .reserved_destination(&assessment.destination)
                .is_some()
                || manifest
                    .find_by_dest(&assessment.destination)
                    .is_some_and(|entry| !entry.matches_source(&source));
            let current_content = match entry.filter(|_| !occupied) {
                Some(entry) => match self.host.read(&entry.destination).await {
                    Ok(bytes) => Some(bytes),
                    Err(error) if error.is_not_found() => None,
                    Err(error) => return Err(error.into_anyhow("reading installed App file")),
                },
                None => None,
            };
            if let Some(entry) = entry
                && let Some(review) = super::super::app_change::json_key_review(
                    &assessment.file.install_strategy,
                    entry,
                    &assessment.destination,
                    current_content.as_deref(),
                    &Default::default(),
                )?
            {
                assessment.file.apply_json_review(&review);
            }
            if assessment.file.generator.is_none()
                && matches!(assessment.content, AppContentAssessment::NotEvaluated)
            {
                assessment.content = AppContentAssessment::Ready(
                    self.static_app_content(&assessment.category.name, &assessment.file)?,
                );
            }
            let source_path = self.preset_source_path(
                "app",
                &assessment.category.name,
                &assessment.file.source_rel,
            );
            let mut inspection = project_app_inspection(
                assessment,
                source_path,
                entry.cloned(),
                occupied,
                current_content,
                &installed_categories,
                mode,
            )?;
            if inspection.status == InspectionFileStatus::GeneratorTrustRequired {
                inspection.generator_trust_sources =
                    self.app_external_source_kinds(&inspection.category.name);
            }
            if mode == AppInspectionMode::Evaluated
                && let Some(generator) = inspection
                    .file
                    .generator
                    .as_ref()
                    .map(|generator| generator.selected(&self.context().env))
                && self.context().env.contains_key(&generator.when_env)
            {
                inspection.code_analysis = Some(
                    self.generator_analysis(
                        &inspection.category,
                        inspection
                            .file
                            .source_rel
                            .to_str()
                            .context("App source is not UTF-8")?,
                        generator,
                    )?
                    .scope,
                );
            }
            files.push(inspection);
        }
        files.extend(self.inspect_secret_files(categories, &store).await?);
        Ok(files)
    }
}

impl<H: FileSystemHost + ProcessHost> CoreRuntime<H> {
    pub async fn inspect_apps_with_options(
        &self,
        options: AppInspectionOptions,
        observer: &mut impl RuntimeObserver,
    ) -> Result<Vec<AppFileInspection>> {
        if !options.run_generators {
            return self.inspect_apps_read_only(&options.categories).await;
        }
        let (categories, manifest) = self.app_inspection_inputs(&options.categories).await?;
        let assessments = self
            .assess_app_files(
                &categories,
                AppAssessmentPolicy::InspectEvaluated,
                &manifest,
                observer,
            )
            .await?;
        self.observe_app_inspections(
            &categories,
            assessments,
            &manifest,
            AppInspectionMode::Evaluated,
        )
        .await
    }
}

impl AppFile {
    pub fn expected_json_relocation(
        &self,
        entry: &AppEntry,
        destination: &Path,
        current: Option<&[u8]>,
        desired: &[u8],
    ) -> Result<Option<crate::runtime::AppJsonRelocationContent>> {
        use super::super::app_change::{StaticAppRelocation, static_app_relocation};
        if static_app_relocation(LifecycleOperation::Upgrade, false, self, entry, destination)
            != Some(StaticAppRelocation::Json)
        {
            return Ok(None);
        }
        let (
            AppInstallStrategy::JsonMerge {
                managed_keys: previous_keys,
                ..
            },
            AppInstallStrategy::JsonMerge {
                managed_keys: desired_keys,
                ..
            },
        ) = (&entry.install_strategy, &self.install_strategy)
        else {
            unreachable!("verified JSON relocation")
        };
        Ok(Some(crate::runtime::AppJsonRelocationContent::from_keys(
            current.filter(|_| !previous_keys.is_empty()),
            desired,
            previous_keys,
            desired_keys,
        )?))
    }

    /// Render a local diff against the effective merge, preserving excluded personal settings.
    pub fn expected_diff_content<'a>(
        &self,
        current: Option<&'a [u8]>,
        desired: &'a [u8],
    ) -> Result<std::borrow::Cow<'a, [u8]>> {
        use std::borrow::Cow;
        if self.install_strategy.has_only_personal_keys() {
            return Ok(Cow::Borrowed(current.unwrap_or_default()));
        }
        if let AppInstallStrategy::JsonMerge { managed_keys, .. } = &self.install_strategy {
            if let Some(current) = current
                && installed_json_hash(current, managed_keys)?
                    == Some(managed_json_hash(desired, managed_keys)?)
            {
                return Ok(Cow::Borrowed(current));
            }
            return Ok(Cow::Owned(
                super::super::managed_json::merge_managed_json_bytes(
                    current,
                    desired,
                    managed_keys,
                )?,
            ));
        }
        Ok(Cow::Borrowed(desired))
    }
}

fn strategy_label(strategy: &AppInstallStrategy) -> String {
    match strategy {
        AppInstallStrategy::Copy => "copy".into(),
        AppInstallStrategy::JsonMerge { managed_keys, .. } => {
            format!("json-merge ({})", managed_keys.join(", "))
        }
    }
}

fn project_app_inspection(
    assessment: AssessedAppFile,
    source_path: PathBuf,
    entry: Option<AppEntry>,
    occupied: bool,
    current_content: Option<Vec<u8>>,
    installed_categories: &BTreeSet<String>,
    mode: AppInspectionMode,
) -> Result<AppFileInspection> {
    let manual_generator = assessment
        .file
        .generator
        .as_ref()
        .is_some_and(|generator| !generator.auto);
    let mut changes = Vec::new();
    let status = if occupied {
        InspectionFileStatus::DestinationConflict
    } else if entry
        .as_ref()
        .is_some_and(|entry| entry.destination != assessment.destination)
        && super::super::app_change::app_file_modified(
            entry.as_ref(),
            current_content.as_deref(),
            &assessment.destination,
        )
    {
        InspectionFileStatus::UserModified
    } else if let Some(entry) = entry
        .as_ref()
        .filter(|entry| assessment.file.has_unchanged_personal_ownership(entry))
    {
        if entry.destination == assessment.destination {
            InspectionFileStatus::UpToDate
        } else {
            changes.push(InspectionChange::DestinationRelocated {
                from: entry.destination.clone(),
                to: assessment.destination.clone(),
            });
            InspectionFileStatus::UpdateAvail
        }
    } else if let Some(entry) = entry
        .as_ref()
        .filter(|entry| entry.destination == assessment.destination)
    {
        let current_hash = current_content
            .as_deref()
            .map(|bytes| installed_strategy_hash(&entry.install_strategy, bytes))
            .transpose()?;
        match (current_hash, assessment.content.generator_status()) {
            (None, _) => InspectionFileStatus::Missing,
            (Some(None), _) => InspectionFileStatus::Partial,
            (Some(Some(hash)), _) if hash != entry.content_hash => {
                InspectionFileStatus::UserModified
            }
            (Some(Some(_)), Some(status)) => status,
            (Some(Some(_)), None) => {
                let desired = assessment
                    .content
                    .bytes()
                    .map(|content| desired_app_hash(&assessment.file, content))
                    .transpose()?;
                let desired_strategy = &assessment.file.install_strategy;
                let current_for_comparison = if &entry.install_strategy != desired_strategy {
                    changes.push(InspectionChange::DeploymentChanged {
                        field: "install strategy",
                        from: strategy_label(&entry.install_strategy),
                        to: strategy_label(desired_strategy),
                    });
                    current_content.as_deref().and_then(|bytes| {
                        installed_strategy_hash(desired_strategy, bytes)
                            .ok()
                            .flatten()
                    })
                } else {
                    Some(entry.content_hash)
                };
                if desired.is_some() && desired != current_for_comparison {
                    changes.push(InspectionChange::ContentChanged);
                }
                if !changes.is_empty() {
                    InspectionFileStatus::UpdateAvail
                } else {
                    InspectionFileStatus::UpToDate
                }
            }
        }
    } else if let Some(entry) = entry.as_ref() {
        if let Some(status) = assessment.content.generator_status() {
            status
        } else if manual_generator && mode != AppInspectionMode::Evaluated {
            let current_hash = current_content
                .as_deref()
                .map(|bytes| installed_strategy_hash(&entry.install_strategy, bytes))
                .transpose()?;
            match current_hash {
                None => InspectionFileStatus::Missing,
                Some(None) => InspectionFileStatus::Partial,
                Some(Some(hash)) if hash != entry.content_hash => {
                    InspectionFileStatus::UserModified
                }
                Some(Some(_)) => InspectionFileStatus::UpToDate,
            }
        } else {
            changes.push(InspectionChange::DestinationRelocated {
                from: entry.destination.clone(),
                to: assessment.destination.clone(),
            });
            if assessment
                .content
                .bytes()
                .map(|content| desired_app_hash(&assessment.file, content))
                .transpose()?
                .is_some_and(|hash| hash != entry.content_hash)
            {
                changes.push(InspectionChange::ContentChanged);
            }
            InspectionFileStatus::UpdateAvail
        }
    } else if installed_categories.contains(&assessment.category.name)
        && let Some(status) = assessment.content.generator_status()
    {
        status
    } else if installed_categories.contains(&assessment.category.name)
        && (!manual_generator || mode == AppInspectionMode::Evaluated)
        && assessment.content.bytes().is_some()
    {
        changes.push(InspectionChange::NewFile {
            destination: assessment.destination.clone(),
        });
        InspectionFileStatus::UpdateAvail
    } else {
        InspectionFileStatus::NotInstalled
    };
    let content = assessment.content;
    Ok(AppFileInspection {
        category: assessment.category,
        file: assessment.file,
        source_path,
        destination: Some(assessment.destination),
        status,
        manifest_entry: entry,
        desired_content: content.bytes().map(<[u8]>::to_vec),
        current_content,
        changes,
        code_analysis: None,
        generator_trust_sources: Default::default(),
        assessment_error: content.error().map(str::to_owned),
        assessment_diagnostic: content.diagnostic(),
    })
}
