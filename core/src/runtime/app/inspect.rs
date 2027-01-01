//! Read-only App observations and pure status projection, separate from explicit generator execution.
use super::assessment::StaticAssessmentMode;
use super::*;
use crate::runtime::{AppInstallBlocker, FileKind, FileMetadata, ManualGeneratorGuidance as Guide};

#[derive(Clone, Copy, Eq, PartialEq)]
enum AppInspectionMode {
    Deferred,
    Evaluated,
}

impl AppFileInspection {
    pub(crate) fn static_restore_available(&self) -> bool {
        self.secret.is_none()
            && self.file.generator.is_none()
            && self.desired_content.is_some()
            && (self.status == InspectionFileStatus::Missing
                || (self.status == InspectionFileStatus::Partial
                    && !self.file.install_strategy.is_copy()
                    && !self.file.install_strategy.has_only_personal_keys()
                    && self
                        .manifest_entry
                        .as_ref()
                        .is_some_and(|e| e.requires_admin == self.file.requires_admin)))
    }
}

impl<H: FileSystemObservationHost> CoreRuntime<H> {
    pub(super) async fn app_destination_metadata(
        &self,
        path: &Path,
    ) -> Result<Option<FileMetadata>> {
        match self.host.metadata(path).await {
            Ok(metadata) => Ok(Some(metadata)),
            Err(error) if error.is_not_found() => Ok(None),
            Err(error) => Err(error.into_anyhow("observing App destination")),
        }
    }

    pub(in crate::runtime) async fn copy_destination_metadata(
        &self,
        path: &Path,
    ) -> Result<Option<FileMetadata>> {
        let metadata = self.app_destination_metadata(path).await?;
        if metadata.as_ref().is_some_and(|m| m.kind != FileKind::File) {
            bail!("App write blocked. The destination must be a regular file.");
        }
        Ok(metadata)
    }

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
        let manifest = self.inspect_app_manifest().await?;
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
        let manifest = self.inspect_app_manifest().await?;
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
        let mut install_blockers = BTreeMap::new();
        for mut assessment in assessments {
            let source = assessment.file.logical_source(&assessment.category.name);
            let entry = manifest.find_by_source(&source);
            let relocating = entry.is_some_and(|entry| entry.destination != assessment.destination);
            let manual = assessment.file.generator.as_ref().is_some_and(|g| !g.auto);
            let kind = if relocating
                || (!manual && entry.is_some_and(|e| !assessment.file.only_saved_personal_keys(e)))
            {
                self.app_destination_metadata(&assessment.destination)
                    .await?
                    .map(|m| m.kind)
            } else {
                None
            };
            let non_regular = !relocating && kind.is_some_and(|kind| kind != FileKind::File);
            let occupied = if let Some(entry) = entry.filter(|_| manual && !relocating) {
                !refresh_selection::refresh_receipt_matches(
                    manifest,
                    entry,
                    &assessment.destination,
                )
            } else {
                non_regular
                    || super::super::app_change::occupied_relocation(
                        entry,
                        &assessment.destination,
                        kind.is_some(),
                    )
                    || manifest
                        .reserved_destination(&assessment.destination)
                        .is_some()
                    || manifest
                        .find_by_dest(&assessment.destination)
                        .is_some_and(|entry| !entry.matches_source(&source))
            };
            let current_content = match entry.filter(|_| !occupied) {
                Some(entry) => match self.host.read(&entry.destination).await {
                    Ok(bytes) => Some(bytes),
                    Err(error) if error.is_not_found() => None,
                    Err(error) => return Err(error.into_anyhow("reading installed App file")),
                },
                None => None,
            };
            let refresh_blocker = entry
                .filter(|_| manual && !occupied && !relocating)
                .and_then(|entry| {
                    let mut strategy = assessment.file.install_strategy.clone();
                    refresh_selection::retain_personal_keys(&mut strategy, entry);
                    super::super::app_change::strategy_conflict(
                        entry,
                        &strategy,
                        &assessment.destination,
                        current_content.as_deref(),
                        None,
                    )
                });
            let mut use_static = assessment.file.generator.is_none();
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
                if review.uses_static_fallback(entry)
                    && let Some(g) = &assessment.file.generator
                    && !super::super::app_change::app_file_modified(
                        Some(entry),
                        current_content.as_deref(),
                        &assessment.destination,
                    )
                {
                    let selected = g.selected(&self.context.env);
                    use_static =
                        selected.auto && !self.context.env.contains_key(&selected.when_env);
                }
            }
            if use_static && matches!(assessment.content, AppContentAssessment::NotEvaluated) {
                assessment.content = AppContentAssessment::Ready(
                    self.static_app_content(&assessment.category.name, &assessment.file)?,
                );
            }
            let source_path = self.preset_source_path(
                "app",
                &assessment.category.name,
                &assessment.file.source_rel,
            );
            let mut inspection = match project_app_inspection(
                assessment,
                source_path,
                entry.cloned(),
                occupied,
                current_content,
                &installed_categories,
                mode,
            ) {
                Ok(file) => file,
                Err(error) => {
                    if let Some(entry) = entry
                        && self
                            .pending_app_file_paths()
                            .await
                            .is_ok_and(|paths| paths.contains(&entry.destination))
                    {
                        return Err(error.context(APP_RECOVERY_HINT));
                    }
                    return Err(error);
                }
            };
            if non_regular {
                inspection.assessment_diagnostic =
                    Some(inspection.file.install_strategy.non_regular_diagnostic());
            }
            if inspection.manual == Some(Guide::Refresh)
                && let Some(code) = refresh_blocker
            {
                inspection.manual = Some(Guide::RefreshBlocked(code));
            }
            if inspection.status == InspectionFileStatus::GeneratorTrustRequired {
                inspection.generator_trust_sources =
                    self.app_external_source_kinds(&inspection.category.name);
            }
            if mode == AppInspectionMode::Evaluated
                && inspection.assessment_diagnostic != Some("app_personal_keys_only")
                && let Some(generator) = inspection
                    .file
                    .generator
                    .as_ref()
                    .map(|generator| generator.selected(&self.context().env))
                && self.context().env.contains_key(&generator.when_env)
                && (generator.auto || !generator.refresh_input_missing(&self.context.env))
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
            // An install of a new sibling would also revisit every installed generator.
            // Keep this observation with the category before any frontend filters by source.
            if relocating || inspection.status == InspectionFileStatus::DestinationConflict {
                install_blockers.insert(
                    inspection.category.name.clone(),
                    (AppInstallBlocker::Destination, false),
                );
            } else if inspection.status == InspectionFileStatus::UpdateAvail
                && inspection.assessment_diagnostic == Some("app_personal_keys_only")
            {
                install_blockers
                    .entry(inspection.category.name.clone())
                    .or_insert((AppInstallBlocker::Destination, true));
            } else if entry
                .is_some_and(|entry| !inspection.file.has_unchanged_personal_ownership(entry))
                && let Some(generator) = inspection.file.generator.as_ref()
                && (!generator.auto || inspection.current_content.is_some())
                && !self
                    .context
                    .env
                    .contains_key(&generator.selected(&self.context.env).when_env)
            {
                install_blockers
                    .entry(inspection.category.name.clone())
                    .or_insert_with(|| {
                        (
                            AppInstallBlocker::MissingTrigger {
                                source: inspection.file.source_rel.clone(),
                                key: generator.when_env.clone(),
                            },
                            true,
                        )
                    });
            }
            files.push(inspection);
        }
        for file in self
            .inspect_secret_files(categories, manifest, &store, &installed_categories)
            .await?
        {
            if file.status == InspectionFileStatus::DestinationConflict {
                install_blockers.insert(
                    file.category.name.clone(),
                    (AppInstallBlocker::Destination, false),
                );
            }
            files.push(file);
        }
        for file in &mut files {
            if let Some((blocker, can_upgrade)) = install_blockers.get(&file.category.name) {
                file.category_install_blocked = true;
                if *can_upgrade && file.static_restore_available() {
                    file.assessment_diagnostic = Some("app_restore_requires_upgrade");
                }
                if file.manual == Some(Guide::Install) {
                    file.manual = Some(Guide::InstallBlocked(blocker.clone()));
                }
            }
        }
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
        AppInstallStrategy::JsonMerge {
            managed_keys,
            personal_keys,
        } => {
            let mut label = format!("json-merge ({})", managed_keys.join(", "));
            if !personal_keys.is_empty() {
                label.push_str(&format!(
                    " personal ({})",
                    personal_keys.iter().cloned().collect::<Vec<_>>().join(", ")
                ));
            }
            label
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
    let personal_only = entry
        .as_ref()
        .is_some_and(|entry| assessment.file.has_unchanged_personal_ownership(entry));
    let missing = !occupied
        && !personal_only
        && assessment.content.error().is_none()
        && current_content.is_none()
        && entry
            .as_ref()
            .is_some_and(|e| e.destination == assessment.destination);
    let receipt_only = missing && assessment.file.install_strategy.has_only_personal_keys();
    let privilege_conflict = entry
        .as_ref()
        .filter(|e| {
            !receipt_only
                && !occupied
                && e.destination == assessment.destination
                && (missing || current_content.is_some())
        })
        .and_then(|e| {
            assessment
                .file
                .privilege_conflict(e, current_content.as_deref())
        });
    let trigger_missing = !receipt_only
        && privilege_conflict.is_none()
        && mode == AppInspectionMode::Evaluated
        && assessment.file.generator.is_some()
        && !personal_only
        && matches!(assessment.content, AppContentAssessment::NotEvaluated);
    let mut changes = Vec::new();
    let mut matching_receipt = false;
    let status = if receipt_only {
        InspectionFileStatus::UpdateAvail
    } else if occupied || privilege_conflict.is_some() {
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
    } else if personal_only
        && manual_generator
        && let Some(
            failure @ (InspectionFileStatus::GeneratorEvaluationFailed
            | InspectionFileStatus::GeneratorTrustRequired),
        ) = assessment.content.generator_status()
    {
        failure
    } else if let Some(entry) = entry.as_ref().filter(|_| personal_only) {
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
                    let current = current_content.as_deref().and_then(|bytes| {
                        installed_strategy_hash(desired_strategy, bytes)
                            .ok()
                            .flatten()
                    });
                    matching_receipt = matches!(assessment.content, AppContentAssessment::Ready(_))
                        && desired.is_some()
                        && desired == current
                        && assessment.file.can_reduce_ownership_without_write(entry);
                    changes.push(InspectionChange::DeploymentChanged {
                        field: if matching_receipt {
                            "installation record only"
                        } else {
                            "install strategy"
                        },
                        from: strategy_label(&entry.install_strategy),
                        to: strategy_label(desired_strategy),
                    });
                    current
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
        // Destination drift is observable even when generated bytes are unavailable.
        if assessment.content.bytes().is_some() || manual_generator {
            changes.push(InspectionChange::DestinationRelocated {
                from: entry.destination.clone(),
                to: assessment.destination.clone(),
            });
        }
        if let Some(status) = assessment.content.generator_status() {
            status
        } else {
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
    } else if installed_categories.contains(&assessment.category.name) {
        if assessment.content.bytes().is_some() || trigger_missing {
            changes.push(InspectionChange::NewFile {
                destination: assessment.destination.clone(),
            });
        }
        assessment
            .content
            .generator_status()
            .unwrap_or(InspectionFileStatus::UpdateAvail)
    } else {
        InspectionFileStatus::NotInstalled
    };
    let content = assessment.content;
    let manual = if !manual_generator || receipt_only {
        trigger_missing.then_some(Guide::MissingTrigger)
    } else if let Some((from, to)) = changes.iter().find_map(|change| match change {
        InspectionChange::DestinationRelocated { from, to } => Some((from, to)),
        _ => None,
    }) {
        let (from, to) = (from.clone(), to.clone());
        Some(if personal_only {
            Guide::ReceiptRelocation { from, to }
        } else {
            Guide::DestinationChanged { from, to }
        })
    } else if changes
        .iter()
        .any(|change| matches!(change, InspectionChange::NewFile { .. }))
    {
        Some(Guide::Install)
    } else if trigger_missing {
        Some(Guide::MissingTrigger)
    } else if status == InspectionFileStatus::UpdateAvail {
        Some(Guide::Refresh)
    } else {
        None
    };
    Ok(AppFileInspection {
        category: assessment.category,
        file: assessment.file,
        source_path,
        destination: Some(assessment.destination),
        status,
        category_install_blocked: false,
        manual,
        secret: None,
        manifest_entry: entry,
        desired_content: content.bytes().map(<[u8]>::to_vec),
        current_content,
        changes,
        code_analysis: None,
        generator_trust_sources: Default::default(),
        assessment_error: content.error().map(str::to_owned),
        assessment_diagnostic: if privilege_conflict.is_some() {
            privilege_conflict
        } else if matching_receipt {
            Some("app_matching_receipt_update")
        } else if receipt_only
            || (personal_only && matches!(content, AppContentAssessment::NotEvaluated))
        {
            Some("app_personal_keys_only")
        } else if personal_only
            && status == InspectionFileStatus::UpdateAvail
            && content.bytes().is_some()
        {
            Some("app_personal_receipt_relocation")
        } else if trigger_missing {
            Some("app_generator_trigger_missing")
        } else {
            content.diagnostic()
        },
    })
}
