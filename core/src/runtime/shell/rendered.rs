//! Rendered resource preparation and shared-destination consistency.
use super::*;

impl<H: FileSystemObservationHost> CoreRuntime<H> {
    // A newly staged external snapshot has no published source mode yet.
    // Keep rendered values private and preserve the captured executable intent.
    pub(in crate::runtime) async fn shell_rendered_mode(
        &self,
        logical: &str,
        source: &Path,
    ) -> Option<u32> {
        if self.context().is_external_presets
            && self.context().external_shell_mode == ExternalShellMode::Snapshot
        {
            return cfg!(unix).then_some(
                if self
                    .presets()
                    .file(logical)
                    .is_some_and(|file| file.executable)
                {
                    0o100700
                } else {
                    0o100600
                },
            );
        }
        self.host()
            .metadata(source)
            .await
            .ok()
            .and_then(|m| m.unix_mode)
            .or_else(|| cfg!(unix).then_some(0o755))
    }

    pub(in crate::runtime) fn released_shell_outputs<'a>(
        &self,
        manifest: &'a ShellManifest,
        selected: impl Fn(&ShellManifestEntry) -> bool,
    ) -> BTreeMap<PathBuf, Vec<&'a ShellManifestEntry>> {
        let root = self
            .context()
            .shine_dir
            .join(crate::runtime::file_claims::SHELL_OUTPUT);
        let mut outputs = BTreeMap::<_, Vec<_>>::new();
        for entry in &manifest.entries {
            outputs
                .entry(entry.rendered_path.clone())
                .or_default()
                .push(entry);
        }
        outputs.retain(|path, consumers| {
            (path.starts_with(&root) || consumers.iter().any(|e| !e.transforms.is_empty()))
                && consumers.iter().all(|entry| selected(entry))
        });
        outputs
    }

    // The selected state directory may itself be an alias. Never follow links below it.
    pub(in crate::runtime) async fn validate_shell_output(
        &self,
        destination: &Path,
        rollback: Option<&Path>,
    ) -> Result<Option<crate::runtime::FileMetadata>> {
        use crate::runtime::file_claims::{SHELL_OUTPUT, directory_identity};
        use std::path::Component;

        let state = &self.context().shine_dir;
        let root = state.join(SHELL_OUTPUT);
        let relative = destination
            .strip_prefix(&root)
            .context("Shell output must stay inside rendered/shell")?;
        if relative.as_os_str().is_empty()
            || relative
                .components()
                .any(|c| !matches!(c, Component::Normal(_)))
            || rollback.is_some_and(|p| p != managed_file_rollback_path(destination))
        {
            bail!("invalid rendered/shell destination or rollback path");
        }
        let parent = destination
            .parent()
            .context("missing Shell output parent")?;
        let mut dir = state.clone();
        for component in parent.strip_prefix(state)?.components() {
            dir.push(component);
            match self.host().metadata(&dir).await {
                Ok(m) if m.kind == FileKind::Directory => {}
                Ok(m) if m.kind == FileKind::Symlink => {
                    bail!("symbolic link in Shell output directory: {}", dir.display())
                }
                Ok(_) => bail!(
                    "creating rendered script directory: expected a directory at {}",
                    dir.display()
                ),
                Err(e) if e.is_not_found() => {}
                Err(e) => return Err(e.into_anyhow("inspecting Shell output directory")),
            }
        }
        self.check_mirror_paths(&[destination]).await?;
        // Some directory redirects (e.g. junctions) can be reported as directories.
        let expected = directory_identity(self.host(), state)
            .await?
            .join(parent.strip_prefix(state)?);
        let physical = directory_identity(self.host(), parent).await?;
        if crate::install::manifest::claim_key(&physical)
            != crate::install::manifest::claim_key(&expected)
        {
            bail!("redirected rendered/shell directory: {}", parent.display());
        }
        let current = self.shell_output_metadata(destination).await?;
        if let Some(rollback) = rollback {
            self.shell_output_metadata(rollback).await?;
        }
        Ok(current)
    }

    // Preparation requires a free sibling. Commit and recovery may need an existing one.
    pub(in crate::runtime) async fn prepare_shell_output(
        &self,
        destination: &Path,
    ) -> Result<(Option<crate::runtime::FileMetadata>, PathBuf)> {
        let current = self.validate_shell_output(destination, None).await?;
        let rollback = managed_file_rollback_path(destination);
        if self.shell_output_metadata(&rollback).await?.is_some() {
            bail!(
                "Shell rendered-file rollback path is occupied: {}",
                rollback.display()
            );
        }
        Ok((current, rollback))
    }

    // Only for entries in an already validated parent.
    pub(in crate::runtime) async fn shell_output_metadata(
        &self,
        path: &Path,
    ) -> Result<Option<crate::runtime::FileMetadata>> {
        match self.host().metadata(path).await {
            Ok(m) if m.kind == FileKind::File => Ok(Some(m)),
            Ok(_) => bail!("non-regular rendered/shell path: {}", path.display()),
            Err(e) if e.is_not_found() => Ok(None),
            Err(e) => Err(e.into_anyhow("inspecting Shell output file")),
        }
    }
}

impl<H: FileSystemHost> CoreRuntime<H> {
    pub(super) async fn prepare_shell_rendered_replacements(
        &self,
        categories: &[ShellCategory],
        manifest_before: &ShellManifest,
        cache_receipts: &BTreeMap<String, ShellManifestEntry>,
        overwrite_embedded: bool,
        rendered_inputs: &RenderedInputs,
    ) -> Result<(Vec<ShellRenderedFileReplacement>, ShellTemplateReport)> {
        let mut replacements = BTreeMap::<PathBuf, ShellRenderedFileReplacement>::new();
        let mut report = ShellTemplateReport::default();
        for category in categories {
            for file in &category.files {
                let source = self.shell_deployment_source_path(&category.name, &file.source_rel);
                let (content, source_mode, transforms) = if self.context().is_external_presets {
                    let logical = format!(
                        "shell/{}/{}",
                        category.name,
                        shell_logical_path(&file.source_rel)
                    );
                    let desired = self
                        .presets()
                        .get(&logical)
                        .context("missing desired Shell rendered-file source")?;
                    let transforms = if !file.transforms.is_empty() {
                        file.transforms.clone()
                    } else if has_template_annotation(desired) {
                        vec!["template".to_string()]
                    } else {
                        continue;
                    };
                    let content =
                        if self.context().external_shell_mode == ExternalShellMode::Snapshot {
                            desired.to_vec()
                        } else {
                            self.host().read(&source).await.map_err(|error| {
                                error.into_anyhow("reading Shell rendered-file source")
                            })?
                        };
                    let mode = self.shell_rendered_mode(&logical, &source).await;
                    (content, mode, transforms)
                } else {
                    let (content, mode) = self
                        .planned_embedded_shell_source(category, file, overwrite_embedded)
                        .await?;
                    let transforms = if !file.transforms.is_empty() {
                        file.transforms.clone()
                    } else if has_template_annotation(&content) {
                        vec!["template".to_string()]
                    } else {
                        continue;
                    };
                    (content, mode, transforms)
                };
                let rendered =
                    crate::install::apply_transforms(&transforms, &content, &self.context().env)
                        .with_context(|| {
                            format!("template substitution failed for {}", source.display())
                        })?;
                let destination = self.shell_rendered_path(&category.name, &file.source_rel);
                let existing = self.validate_shell_output(&destination, None).await?;
                let unix_mode = source_mode.or_else(|| cfg!(unix).then_some(0o755));
                if let Some(metadata) = existing {
                    let bytes = self.host().read(&destination).await.map_err(|error| {
                        error.into_anyhow("reading current Shell rendered file")
                    })?;
                    if bytes == rendered
                        && crate::runtime::shell_action_executor::shell_unix_modes_match(
                            metadata.unix_mode,
                            unix_mode,
                        )
                    {
                        continue;
                    }
                }
                // A change to a previously current output cannot create a new action.
                let previous = rendered_inputs
                    .get(&destination)
                    .context("Shell rendered file changed after Plan approval")?
                    .clone();
                let target = format!("shell/{}/{}", category.name, file.command_name);
                let desired_receipt = if self.context().is_external_presets
                    && self.context().external_shell_mode == ExternalShellMode::Snapshot
                {
                    self.desired_shell_manifest_entry(category, file)?
                } else if self.context().is_external_presets {
                    self.shell_manifest_entry(category, file).await?
                } else {
                    cache_receipts
                        .get(&target)
                        .context("missing prepared Shell cache receipt")?
                        .clone()
                };
                let transition = ShellReceiptTransition {
                    target: target.clone(),
                    previous: manifest_before.find(&target).cloned(),
                    desired: desired_receipt,
                };
                if let Some(existing) = replacements.get_mut(&destination) {
                    if existing.bytes != rendered || existing.unix_mode != unix_mode {
                        bail!(
                            "Shell commands sharing rendered path {} produce different output",
                            destination.display()
                        );
                    }
                    existing.receipt_transitions.push(transition);
                } else {
                    replacements.insert(
                        destination.clone(),
                        ShellRenderedFileReplacement {
                            previous,
                            target,
                            destination,
                            bytes: rendered,
                            unix_mode,
                            receipt_transitions: vec![transition],
                        },
                    );
                }
                report
                    .updated
                    .push(format!("{}/{}", category.name, file.command_name));
            }
        }
        report.updated.sort();
        report.updated.dedup();
        Ok((replacements.into_values().collect(), report))
    }
}
