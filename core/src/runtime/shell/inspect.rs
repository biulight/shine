//! Read-only Shell inspection: host observations followed by pure report projection.
use super::delivery::DesiredShellDelivery;
use super::*;
use crate::runtime::launcher::link_is_current_with_host;
use crate::runtime::planner::shell_snapshot_tree_current;
use crate::runtime::{InspectionChange, InspectionFileStatus, ShellFileInspection};
use crate::runtime::{PresetSnapshot, RuntimeContext};

struct ShellInspectionTarget<'a> {
    category: &'a ShellCategory,
    file: &'a ShellFile,
    entry: Option<&'a ShellManifestEntry>,
    snapshot_current: bool,
    current_digest: Option<crate::plan::SnapshotDigestV1>,
}

struct ShellLauncherObservation {
    path: PathBuf,
    target: Option<PathBuf>,
    exists: bool,
    current: bool,
    conflict: bool,
    installed: bool,
}

struct ShellCommandObservation {
    desired_path: PathBuf,
    delivery: DesiredShellDelivery,
    desired_content: Option<Vec<u8>>,
    current_content: Option<Vec<u8>>,
    launcher: ShellLauncherObservation,
    source_exists: bool,
    source_status: InspectionFileStatus,
    live_trust_review_required: bool,
    stale_snapshot_receipt: bool,
}

impl<H: FileSystemObservationHost> CoreRuntime<H> {
    /// Observe raw category files only when a local consumer requests a detailed diff.
    /// The desired side comes from this runtime's captured effective Preset, including overlays.
    pub async fn inspect_shell_snapshot_changes(
        &self,
        category: &str,
    ) -> Result<Vec<crate::runtime::ShellSnapshotFileInspection>> {
        use crate::runtime::ShellSnapshotFileInspection;

        if !self.context().is_external_presets
            || self.context().external_shell_mode != ExternalShellMode::Snapshot
        {
            return Ok(Vec::new());
        }
        // Admit only a captured category name before joining it to the installed root.
        let mut components = Path::new(category).components();
        if !matches!(components.next(), Some(std::path::Component::Normal(_)))
            || components.next().is_some()
            || category.contains(['/', '\\'])
        {
            bail!("invalid Shell snapshot category");
        }
        if self.shell_categories_or_missing(Some(category))?.is_empty() {
            bail!("Shell snapshot category is not present in the active Preset");
        }
        let mut files = self
            .shell_snapshot_files(category)
            .into_iter()
            .map(|file| {
                (
                    file.relative_path.clone(),
                    ShellSnapshotFileInspection {
                        relative_path: file.relative_path,
                        current_content: None,
                        desired_content: Some(file.bytes),
                        current_executable: None,
                        desired_executable: cfg!(unix).then_some(file.executable),
                    },
                )
            })
            .collect::<BTreeMap<_, _>>();
        let root = self
            .context()
            .shine_dir
            .join("installed/shell")
            .join(category);
        let mut pending = match self.host().metadata(&root).await {
            Ok(metadata) if metadata.kind == FileKind::Directory => vec![root.clone()],
            Ok(_) => bail!("Shell snapshot root is not a directory; content diff unavailable"),
            Err(error) if error.is_not_found() => Vec::new(),
            Err(error) => return Err(error.into_anyhow("observing Shell snapshot diff root")),
        };
        while let Some(directory) = pending.pop() {
            for path in self
                .host()
                .read_dir(&directory)
                .await
                .map_err(|error| error.into_anyhow("reading Shell snapshot diff tree"))?
            {
                let relative = path
                    .strip_prefix(&root)
                    .context("Shell snapshot diff entry escaped its root")?
                    .to_path_buf();
                let metadata =
                    self.host().metadata(&path).await.map_err(|error| {
                        error.into_anyhow("observing Shell snapshot diff entry")
                    })?;
                match metadata.kind {
                    FileKind::Directory => pending.push(path),
                    FileKind::Symlink => {
                        bail!("Shell snapshot contains a symbolic link; content diff unavailable")
                    }
                    FileKind::File => {
                        let bytes = self.host().read(&path).await.map_err(|error| {
                            error.into_anyhow("reading Shell snapshot diff file")
                        })?;
                        let file = files.entry(relative.clone()).or_insert_with(|| {
                            ShellSnapshotFileInspection {
                                relative_path: relative,
                                current_content: None,
                                desired_content: None,
                                current_executable: None,
                                desired_executable: None,
                            }
                        });
                        file.current_content = Some(bytes);
                        file.current_executable = cfg!(unix)
                            .then_some(metadata.unix_mode.is_some_and(|mode| mode & 0o111 != 0));
                    }
                }
            }
        }
        Ok(files
            .into_values()
            .filter(|file| {
                file.current_content != file.desired_content
                    || file.current_executable != file.desired_executable
            })
            .collect())
    }

    pub async fn shell_snapshot_current(&self, category: &str) -> Result<bool> {
        Ok(self.inspected_snapshot(category).await?.0)
    }

    async fn inspected_snapshot(
        &self,
        category: &str,
    ) -> Result<(bool, Option<crate::plan::SnapshotDigestV1>)> {
        if !self.context().is_external_presets
            || self.context().external_shell_mode != ExternalShellMode::Snapshot
        {
            return Ok((true, None));
        }
        let expected = self.shell_snapshot_identities(category);
        let root = self
            .context()
            .shine_dir
            .join("installed/shell")
            .join(category);
        if !shell_snapshot_tree_current(self.host(), &root, &expected).await? {
            return Ok((false, None));
        }
        Ok((
            true,
            Some(ShellManifest::inventory_digest_for_sources(expected)?),
        ))
    }

    pub async fn inspect_shells(&self) -> Result<Vec<ShellFileInspection>> {
        self.inspect_shells_with_content(None, true).await
    }

    pub(crate) async fn inspect_shells_with_content(
        &self,
        category_filter: Option<&str>,
        include_available_content: bool,
    ) -> Result<Vec<ShellFileInspection>> {
        let categories = self.shell_categories_or_missing(category_filter)?;
        let manifest =
            load_shell_manifest_with_host(self.host(), &self.context().shine_dir).await?;
        let mut files = Vec::new();
        for category in categories {
            let (snapshot_current, current_digest) = self
                .inspected_snapshot(&category.name)
                .await
                .unwrap_or((false, None));
            for file in &category.files {
                let canonical = format!("shell/{}/{}", category.name, file.command_name);
                let target = ShellInspectionTarget {
                    category: &category,
                    file,
                    entry: manifest.find(&canonical),
                    snapshot_current,
                    current_digest,
                };
                let observed = self
                    .observe_shell_command(&target, include_available_content)
                    .await?;
                files.push(observed.into_inspection(self.context(), self.presets(), &target));
            }
        }
        // Receipt-only entries are inspection records, never executable Preset metadata.
        let present = files
            .iter()
            .map(|file| (file.category.name.clone(), file.file.command_name.clone()))
            .collect::<BTreeSet<_>>();
        for entry in &manifest.entries {
            if category_filter.is_some_and(|category| category != entry.category) {
                continue;
            }
            if present.contains(&(entry.category.clone(), entry.command.clone())) {
                continue;
            }
            files.push(self.inspect_missing_shell_preset(entry).await?);
        }
        Ok(files)
    }

    async fn observe_shell_command(
        &self,
        target: &ShellInspectionTarget<'_>,
        include_available_content: bool,
    ) -> Result<ShellCommandObservation> {
        let category = target.category;
        let file = target.file;
        let desired_path = self.preset_source_path("shell", &category.name, &file.source_rel);
        let logical_source = format!(
            "shell/{}/{}",
            category.name,
            shell_logical_path(&file.source_rel)
        );
        let raw_source = self
            .presets()
            .get(&logical_source)
            .context("missing Shell source")?;
        let layout = self.shell_source_layout(&category.name, file, raw_source);
        let source_path = layout.source.clone();
        let effective_source = layout.effective_source().to_path_buf();
        let read_content = async |layout: &ShellSourceLayout| -> Result<_> {
            let desired = crate::install::apply_transforms(
                &layout.transforms,
                raw_source,
                &self.context().env,
            )?;
            let current = match self.host().read(layout.effective_source()).await {
                Ok(bytes) => Some(bytes),
                Err(error) if error.is_not_found() => None,
                Err(error) => return Err(error.into_anyhow("reading installed Shell content")),
            };
            Ok((desired, current))
        };
        // A receipt or an explicit content request establishes the need before probing the
        // launcher. Only status queries for receiptless commands defer these reads.
        let mut content = if include_available_content || target.entry.is_some() {
            Some(read_content(&layout).await?)
        } else {
            None
        };
        let link_path = command_path_for_name(
            &self.context().bin_dir,
            std::ffi::OsStr::new(&file.command_name),
        );
        let file_exists = self.host().metadata(&source_path).await.is_ok();
        let link_metadata = self.host().metadata(&link_path).await.ok();
        let link_exists = link_metadata.is_some();
        let link_target = if link_metadata
            .as_ref()
            .is_some_and(|metadata| metadata.kind == FileKind::Symlink)
        {
            self.host().read_link(&link_path).await.ok()
        } else {
            None
        };
        let delivery = self.desired_shell_delivery(&category.name, file, layout)?;
        let bun = delivery.bun;
        let runtime_env = &delivery.spec.env;
        let render_target = &delivery.spec.render_target;
        let live_launch_config = &delivery.spec.live_launch_config;
        let link_current = if live_launch_config.is_some() {
            let spec = &delivery.spec;
            let mut exact = true;
            for resource in prepare_launcher_resources(&self.context().bin_dir, spec) {
                exact &= prepared_launcher_resource_is_exact(self.host(), &resource).await?;
            }
            exact
        } else if link_exists {
            link_is_current_with_host(
                self.host(),
                &link_path,
                &effective_source,
                file.runtime,
                bun.dependency_mode,
                runtime_env,
                render_target.as_deref(),
            )
            .await?
        } else {
            false
        };
        let entry = target.entry;
        let live_trust_review_required = self.context().is_external_presets
            && entry.is_some_and(|entry| entry.mode == ExternalShellMode::Live)
            && !self.shell_command_development_trusted(category, file)?;
        let launcher_probe = probe_shell_launcher(
            self.host(),
            self.context(),
            &category.name,
            &file.command_name,
            entry,
        )
        .await?;
        let link_conflict = !launcher_probe.conflicts.is_empty();
        let installed =
            entry.is_some() || link_exists || link_conflict || !launcher_probe.resources.is_empty();
        if content.is_none() && installed {
            content = Some(read_content(&delivery.layout).await?);
        }
        let (desired_content, current_content, source_status) =
            if let Some((desired_content, current_content)) = content {
                let source_status = self
                    .inspect_shell_source(
                        &category.name,
                        file,
                        &delivery.layout.source,
                        &delivery.layout.rendered,
                        &delivery.layout.transforms,
                    )
                    .await?;
                (Some(desired_content), current_content, source_status)
            } else {
                (None, None, InspectionFileStatus::NotInstalled)
            };
        Ok(ShellCommandObservation {
            desired_path,
            delivery,
            desired_content,
            current_content,
            launcher: ShellLauncherObservation {
                path: link_path,
                target: link_target,
                exists: link_exists,
                current: link_current,
                conflict: link_conflict,
                installed,
            },
            source_exists: file_exists,
            source_status,
            live_trust_review_required,
            stale_snapshot_receipt: entry
                .zip(target.current_digest)
                .is_some_and(|(entry, digest)| !entry.snapshot_receipt_current(raw_source, digest)),
        })
    }

    async fn inspect_missing_shell_preset(
        &self,
        entry: &ShellManifestEntry,
    ) -> Result<ShellFileInspection> {
        let probe = probe_shell_launcher(
            self.host(),
            self.context(),
            &entry.category,
            &entry.command,
            Some(entry),
        )
        .await?;
        let link_conflict = !probe.conflicts.is_empty();
        let file = ShellFile {
            source_rel: entry.source_path.file_name().unwrap_or_default().into(),
            command_name: entry.command.clone(),
            description: Vec::new(),
            needs_source: entry.needs_source,
            runtime: if entry.runtime == "bun" {
                LinkRuntime::Bun
            } else {
                LinkRuntime::Native
            },
            transforms: entry.transforms.clone(),
            env: Vec::new(),
            permissions: None,
        };
        Ok(ShellFileInspection {
            category: ShellCategory {
                name: entry.category.clone(),
                description: None,
                files: Vec::new(),
                uses_metadata: false,
            },
            file,
            source_path: entry.source_path.clone(),
            installed_source_path: entry.source_path.clone(),
            rendered_path: entry.rendered_path.clone(),
            link_path: command_path_for_name(&self.context().bin_dir, entry.command.as_ref()),
            link_target: None,
            desired_content: None,
            current_content: None,
            status: if link_conflict {
                InspectionFileStatus::UserModified
            } else {
                InspectionFileStatus::Missing
            },
            status_text: if link_conflict {
                "preset missing; launcher ownership conflict"
            } else {
                "preset missing; installed entry preserved"
            },
            installed: true,
            link_conflict,
            preset_missing: true,
            changes: Vec::new(),
        })
    }

    async fn inspect_shell_source(
        &self,
        category: &str,
        file: &ShellFile,
        source_path: &Path,
        rendered_path: &Path,
        transforms: &[String],
    ) -> Result<InspectionFileStatus> {
        let logical = format!("shell/{category}/{}", shell_logical_path(&file.source_rel));
        let desired = self
            .presets()
            .get(&logical)
            .context("missing Shell source")?;
        let current = match self.host().read(source_path).await {
            Ok(bytes) => bytes,
            Err(error) if error.is_not_found() => return Ok(InspectionFileStatus::UpdateAvail),
            Err(error) => return Err(error.into_anyhow("reading deployed Shell source")),
        };
        if self.context().is_external_presets
            && self.context().external_shell_mode == ExternalShellMode::Live
        {
            return Ok(InspectionFileStatus::UpToDate);
        }
        if current != desired {
            return Ok(InspectionFileStatus::UpdateAvail);
        }
        if transforms.is_empty() {
            return Ok(InspectionFileStatus::UpToDate);
        }
        let expected = crate::install::apply_transforms(transforms, desired, &self.context().env)?;
        match self.host().read(rendered_path).await {
            Ok(current) if current == expected => Ok(InspectionFileStatus::UpToDate),
            Ok(_) => Ok(InspectionFileStatus::UpdateAvail),
            Err(error) if error.is_not_found() => Ok(InspectionFileStatus::Missing),
            Err(error) => Err(error.into_anyhow("reading rendered Shell source")),
        }
    }
}

impl ShellCommandObservation {
    fn changes(
        &self,
        context: &RuntimeContext,
        presets: &PresetSnapshot,
        target: &ShellInspectionTarget<'_>,
    ) -> Vec<InspectionChange> {
        let file = target.file;
        let category = target.category;
        let entry = target.entry;
        let delivery = &self.delivery;
        let layout = &delivery.layout;
        let launcher = &self.launcher;
        let canonical = format!("shell/{}/{}", category.name, file.command_name);
        let mut changes = Vec::new();
        if self.source_status == InspectionFileStatus::UpdateAvail {
            changes.push(InspectionChange::ContentChanged);
        }
        let expected_runtime = match file.runtime {
            LinkRuntime::Native => "native",
            LinkRuntime::Bun => "bun",
        };
        let desired_launcher_format = delivery.launcher_format();
        if let Some(entry) = entry {
            push_inspection_change(
                &mut changes,
                "launcher format",
                entry
                    .launcher_format
                    .clone()
                    .unwrap_or_else(|| "legacy".into()),
                desired_launcher_format.unwrap_or("legacy").into(),
            );
            if entry.source_path != layout.source {
                changes.push(InspectionChange::SourceRelocated {
                    from: entry.source_path.clone(),
                    to: layout.source.clone(),
                });
            }
            if context.is_external_presets
                && context.external_shell_mode == ExternalShellMode::Live
                && presets
                    .get(&format!(
                        "shell/{}/{}",
                        category.name,
                        shell_logical_path(&file.source_rel)
                    ))
                    .is_some_and(|bytes| crate::install::hash_content(bytes) != entry.content_hash)
            {
                changes.push(InspectionChange::ContentChanged);
            }
            push_inspection_change(
                &mut changes,
                "mode",
                format!("{:?}", entry.mode).to_lowercase(),
                format!("{:?}", context.external_shell_mode).to_lowercase(),
            );
            push_inspection_change(
                &mut changes,
                "runtime",
                entry.runtime.clone(),
                expected_runtime.to_string(),
            );
            push_inspection_change(
                &mut changes,
                "bun dependencies",
                entry
                    .bun_dependencies
                    .clone()
                    .unwrap_or_else(|| "disabled".to_string()),
                delivery
                    .bun
                    .dependency_mode
                    .as_manifest_value()
                    .unwrap_or("disabled")
                    .to_string(),
            );
            push_inspection_change(
                &mut changes,
                "dependency lock",
                entry
                    .dependency_hash
                    .map(|hash| format!("{hash:016x}"))
                    .unwrap_or_else(|| "none".to_string()),
                delivery
                    .bun
                    .dependency_hash
                    .map(|hash| format!("{hash:016x}"))
                    .unwrap_or_else(|| "none".to_string()),
            );
            push_inspection_change(
                &mut changes,
                "transforms",
                inspection_list(&entry.transforms),
                inspection_list(&layout.transforms),
            );
            push_inspection_change(
                &mut changes,
                "env",
                inspection_list(&entry.env),
                inspection_list(&delivery.spec.env),
            );
            push_inspection_change(
                &mut changes,
                "needs source",
                entry.needs_source.to_string(),
                file.needs_source.to_string(),
            );
        }
        if launcher.installed && self.source_exists && !launcher.exists {
            changes.push(InspectionChange::CommandEntryMissing {
                path: launcher.path.clone(),
            });
        }
        if context.is_external_presets && entry.is_none() && launcher.exists {
            changes.push(InspectionChange::ManifestEntryMissing { target: canonical });
        }
        if self.live_trust_review_required {
            changes.push(InspectionChange::DeploymentChanged {
                field: "trust",
                from: "legacy or snapshot trust".to_string(),
                to: "development trust".to_string(),
            });
        }
        if self.stale_snapshot_receipt {
            changes.push(InspectionChange::DeploymentChanged {
                field: "snapshot receipt",
                from: "previous snapshot".into(),
                to: "installed snapshot".into(),
            });
        }
        if !target.snapshot_current
            && self.source_status != InspectionFileStatus::UpdateAvail
            && context.external_shell_mode == ExternalShellMode::Snapshot
        {
            changes.push(InspectionChange::DeploymentChanged {
                field: "snapshot",
                from: "installed layout".to_string(),
                to: "active preset layout".to_string(),
            });
        }
        let rebuild_explained = changes.iter().any(|change| {
            matches!(
                change,
                InspectionChange::SourceRelocated { .. }
                    | InspectionChange::DeploymentChanged { .. }
                    | InspectionChange::CommandEntryMissing { .. }
            )
        });
        if !launcher.current && launcher.exists && !launcher.conflict && !rebuild_explained {
            changes.push(InspectionChange::CommandEntryOutdated {
                path: launcher.path.clone(),
            });
        }
        if !launcher.installed {
            changes.clear();
        }
        changes
    }

    fn status(
        &self,
        context: &RuntimeContext,
        target: &ShellInspectionTarget<'_>,
    ) -> (InspectionFileStatus, &'static str) {
        let entry = target.entry;
        let delivery = &self.delivery;
        let layout = &delivery.layout;
        let launcher = &self.launcher;
        let manifest_current = (!context.is_external_presets && entry.is_none())
            || entry.is_some_and(|entry| delivery.receipt_is_current(entry));
        if launcher.conflict {
            (
                InspectionFileStatus::UserModified,
                "launcher ownership conflict",
            )
        } else if !launcher.installed {
            (InspectionFileStatus::NotInstalled, "not installed")
        } else if self.live_trust_review_required {
            (
                InspectionFileStatus::UpdateAvail,
                "development trust required",
            )
        } else if (launcher.installed && !launcher.exists)
            || (launcher.exists
                && (!launcher.current || !manifest_current || !target.snapshot_current))
            || self.stale_snapshot_receipt
            || self.source_status == InspectionFileStatus::UpdateAvail
        {
            (InspectionFileStatus::UpdateAvail, "update available")
        } else if self.source_status == InspectionFileStatus::Missing && launcher.exists {
            (InspectionFileStatus::Missing, "rendered script missing")
        } else if context.is_external_presets
            && context.external_shell_mode == ExternalShellMode::Live
            && self.source_exists
            && launcher.exists
        {
            (
                InspectionFileStatus::UpToDate,
                if layout.transforms.is_empty() {
                    "live source"
                } else {
                    "rendered on next run"
                },
            )
        } else {
            (InspectionFileStatus::UpToDate, "up-to-date")
        }
    }

    fn into_inspection(
        self,
        context: &RuntimeContext,
        presets: &PresetSnapshot,
        target: &ShellInspectionTarget<'_>,
    ) -> ShellFileInspection {
        let changes = self.changes(context, presets, target);
        let (status, status_text) = self.status(context, target);
        ShellFileInspection {
            category: target.category.clone(),
            file: target.file.clone(),
            source_path: self.desired_path,
            installed_source_path: self.delivery.layout.source,
            rendered_path: self.delivery.layout.rendered,
            link_path: self.launcher.path,
            link_target: self.launcher.target,
            desired_content: self.desired_content,
            current_content: self.current_content,
            status,
            status_text,
            installed: self.launcher.installed,
            link_conflict: self.launcher.conflict,
            preset_missing: false,
            changes,
        }
    }
}

fn inspection_list(values: &[String]) -> String {
    if values.is_empty() {
        "none".to_string()
    } else {
        values.join(", ")
    }
}

fn push_inspection_change(
    changes: &mut Vec<InspectionChange>,
    field: &'static str,
    from: String,
    to: String,
) {
    if from != to {
        changes.push(InspectionChange::DeploymentChanged { field, from, to });
    }
}
