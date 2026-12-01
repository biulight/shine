//! Explicit refresh selection, per-file application and final receipt/hook completion.
use super::*;

impl<H: FileSystemHost + PrivilegedFileSystemHost + ProcessHost> CoreRuntime<H> {
    /// The approved caller retains the lifecycle lock and fresh approval boundary.
    pub(crate) async fn refresh_app_generators(
        &self,
        request: AppRefreshRequest,
        observer: &mut impl RuntimeObserver,
        interaction: &mut impl RuntimeInteraction,
    ) -> Result<AppLifecycleReport> {
        let categories = self.app_categories(Some(&request.category))?;
        let category = categories
            .first()
            .cloned()
            .with_context(|| format!("app preset category not found: {}", request.category))?;
        let mut manifest = load_manifest(&self.host, &self.context.shine_dir).await?;
        let candidates = select_refresh_files(&category, request.file.as_deref())?;
        let selected = self.select_installed_refresh_files(
            &category,
            candidates,
            &manifest,
            request.file.is_some(),
        )?;

        let admin_count = selected
            .iter()
            .filter(|selected| {
                selected.file.requires_admin
                    && !selected
                        .file
                        .keeps_personal_file(&selected.entry, &selected.destination)
            })
            .count();
        if admin_count > 0
            && !self.context.running_as_admin
            && !interaction.authorize_admin(admin_count).await?
        {
            bail!("administrator permission was not granted");
        }

        let mut report =
            AppLifecycleReport::new(LifecycleOperation::Update, false, vec![category.clone()]);
        let mut changed = BTreeSet::new();
        for selected in selected {
            let source = selected.file.source_rel.clone();
            let result = self
                .refresh_app_file(&request, &selected, &mut manifest, observer)
                .await;
            let SelectedRefreshFile {
                file,
                destination,
                entry,
            } = selected;
            let receipt_only = matches!(result, Ok(RefreshChange::ReceiptUpdated));
            let file_outcome = match result {
                Ok(RefreshChange::Installed | RefreshChange::ReceiptUpdated) => {
                    changed.insert(request.category.clone());
                    AppFileOutcome::Installed
                }
                Ok(RefreshChange::Unchanged) => AppFileOutcome::Unchanged,
                Ok(RefreshChange::UserModified) => AppFileOutcome::UserModified,
                Err(error) => AppFileOutcome::Failed(format!("{error:#}")),
            };
            let status = file_outcome.status();
            let effects = match status {
                LifecycleStatus::Changed if receipt_only => vec![LifecycleEffect::ReceiptWritten],
                LifecycleStatus::Changed => {
                    vec![
                        LifecycleEffect::ResourceWritten,
                        LifecycleEffect::ReceiptWritten,
                    ]
                }
                LifecycleStatus::Preserved => vec![LifecycleEffect::UserResourcePreserved],
                _ => Vec::new(),
            };
            let mut outcome = LifecycleOutcomeV1::new(
                format!("app/{}", request.category),
                Some(source.display().to_string()),
                status,
                effects,
            );
            if file_outcome.has_error() {
                outcome = outcome.with_diagnostic_code("app_refresh_failed");
            }
            report.lifecycle.push(outcome);
            report.files.push(
                AppFileReportContext {
                    category: request.category.clone(),
                    source,
                    destination,
                    transforms: file.transforms,
                    backup: entry.backup,
                    uninstall_strategy: None,
                    restart_hint: file.restart_hint,
                }
                .finish(file_outcome),
            );
        }
        if !changed.is_empty() {
            save_manifest(&self.host, &self.context.shine_dir, &manifest).await?;
            let hooks = self
                .run_app_hooks(
                    AppHookRequest {
                        categories: vec![category],
                        changed,
                        phase: AppHookPhase::PostUpgrade,
                        show_success: true,
                    },
                    observer,
                )
                .await;
            report.lifecycle.outcomes.extend(hooks.outcomes);
        }
        Ok(report)
    }

    async fn refresh_app_file(
        &self,
        request: &AppRefreshRequest,
        selected: &SelectedRefreshFile,
        manifest: &mut AppManifest,
        observer: &mut impl RuntimeObserver,
    ) -> Result<RefreshChange> {
        let SelectedRefreshFile {
            file,
            destination,
            entry,
        } = selected;
        if file.keeps_personal_file(entry, destination) {
            return Ok(RefreshChange::Unchanged);
        }
        let source = &file.source_rel;
        let generator = file
            .generator
            .as_ref()
            .expect("selected generated App file")
            .selected(&self.context.env);

        if !self.context.env.contains_key(&generator.when_env) {
            bail!(
                "app '{}' generator requires config env '{}'",
                request.category,
                generator.when_env
            );
        }
        let bytes = self
            .run_app_generator(
                AppGeneratorRequest {
                    category: request.category.clone(),
                    source: source.display().to_string(),
                    generator: generator.clone(),
                    explicit: true,
                },
                observer,
            )
            .await?
            .context("explicit App generator produced no content")?;
        let content =
            crate::install::transforms::apply(&file.transforms, &bytes, &self.context.env)?;
        let desired_hash = desired_app_hash(file, &content)?;
        let current_hash = self.installed_app_hash(entry).await?;
        let strategy_changed = file.install_strategy != entry.install_strategy;
        if !strategy_changed
            && current_hash == Some(entry.content_hash)
            && desired_hash == entry.content_hash
        {
            return Ok(RefreshChange::Unchanged);
        }
        if current_hash.is_some_and(|hash| hash != entry.content_hash) && !request.force {
            return Ok(RefreshChange::UserModified);
        }
        let outcome = self
            .install_app_content(
                file,
                &content,
                destination,
                Some((entry, None)),
                false,
                request.force,
            )
            .await?;
        let (hash, change) = match outcome {
            InstallOutcome::Installed { hash }
            | InstallOutcome::BackedUpAndInstalled { hash, .. } => (hash, RefreshChange::Installed),
            InstallOutcome::AlreadyManaged
                if strategy_changed || desired_hash != entry.content_hash =>
            {
                (desired_hash, RefreshChange::ReceiptUpdated)
            }
            InstallOutcome::AlreadyManaged => return Ok(RefreshChange::Unchanged),
            InstallOutcome::DryRun => unreachable!("refresh is never dry-run"),
        };
        manifest.upsert(AppEntry {
            source: entry.source.clone(),
            destination: destination.clone(),
            backup: entry.backup.clone(),
            content_hash: hash,
            install_strategy: file.install_strategy.clone(),
            uses_env: true,
            requires_admin: file.requires_admin,
        });
        Ok(change)
    }
}
