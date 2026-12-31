//! Embedded source selection and ordered transactional cache preparation.
use super::*;

pub(in crate::runtime) enum CacheDecision {
    Create,
    Replace(ShellFileIdentityV1),
    Keep(Option<u64>),
    Unverified,
    Conflict,
}

impl ShellManifestEntry {
    // Another command may have committed the category tree before this command
    // could publish its own receipt. A matching file alone is insufficient.
    pub(in crate::runtime) fn snapshot_receipt_current(
        &self,
        source: &[u8],
        digest: crate::plan::SnapshotDigestV1,
    ) -> bool {
        self.snapshot_digest == Some(digest)
            && self.content_hash == crate::install::hash_content(source)
    }
}

impl ShellManifest {
    pub(in crate::runtime) fn owns_snapshot_tree(
        &self,
        category: &str,
        root: &Path,
        files: &[crate::action::ShellTreeFileV1],
    ) -> Result<bool> {
        Ok(self
            .verified_snapshot_digest(category, root, files)?
            .is_some())
    }

    pub(super) fn verified_snapshot_digest(
        &self,
        category: &str,
        root: &Path,
        files: &[crate::action::ShellTreeFileV1],
    ) -> Result<Option<crate::plan::SnapshotDigestV1>> {
        let digest = inventory_digest(
            files
                .iter()
                .map(|file| (file.relative_path.as_path(), file.content_hash)),
        )?;
        // A command-scoped update may leave siblings on an older digest. Every
        // receipt claiming this inventory must name its actual source and bytes.
        let mut found = false;
        for entry in self
            .entries
            .iter()
            .filter(|entry| entry.category == category && entry.snapshot_digest == Some(digest))
        {
            if entry.mode != ExternalShellMode::Snapshot
                || !files.iter().any(|file| {
                    entry.source_path == root.join(&file.relative_path)
                        && entry.content_hash == file.content_hash
                })
            {
                return Ok(None);
            }
            found = true;
        }
        Ok(found.then_some(digest))
    }

    pub(super) fn owns_embedded_source(&self, category: &str, path: &Path, hash: u64) -> bool {
        let mut found = false;
        for entry in self
            .entries
            .iter()
            .filter(|entry| entry.source_path == path)
        {
            if entry.category != category
                || entry.snapshot_digest.is_some()
                || entry.mode != ExternalShellMode::Snapshot
                || entry.content_hash != hash
            {
                return false;
            }
            found = true;
        }
        found
    }
}

fn inventory_digest<'a>(
    files: impl IntoIterator<Item = (&'a Path, u64)>,
) -> Result<crate::plan::SnapshotDigestV1> {
    let mut digest = crate::plan::SnapshotDigestV1::builder("shine.shell.installed.v1");
    // Modes are bound by the transaction. A mode-only repair keeps ownership.
    for (path, hash) in files {
        path.to_str().context("non-UTF-8 Shell snapshot path")?;
        let label = shell_logical_path(path);
        digest.add_observation(label, hash.to_be_bytes())?;
    }
    Ok(digest.finish())
}

impl<H> CoreRuntime<H> {
    pub(in crate::runtime) fn shell_snapshot_inventory(
        &self,
        category: &str,
    ) -> Result<Arc<ShellSnapshotInventory>> {
        let mut snapshots = self
            .shell_snapshots
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if let Some(inventory) = snapshots.get(category) {
            return Ok(Arc::clone(inventory));
        }
        let files = self.shell_snapshot_identities(category);
        let digest = inventory_digest(
            files
                .iter()
                .map(|(path, (hash, _))| (path.as_path(), *hash)),
        )?;
        let inventory = Arc::new(ShellSnapshotInventory { files, digest });
        if !inventory.files.is_empty() {
            snapshots.insert(category.to_owned(), Arc::clone(&inventory));
        }
        Ok(inventory)
    }

    pub(in crate::runtime) fn shell_snapshot_digest(
        &self,
        category: &str,
    ) -> Result<crate::plan::SnapshotDigestV1> {
        Ok(self.shell_snapshot_inventory(category)?.digest)
    }
}

impl<H: FileSystemObservationHost> CoreRuntime<H> {
    /// Cache paths are shared with old external checkouts. Even identical
    /// bytes cannot turn an unreceipted script into a removable source.
    pub(in crate::runtime) async fn shell_cache_decision(
        &self,
        category: &ShellCategory,
        manifest: &ShellManifest,
        logical: &str,
        desired: &[u8],
        overwrite: bool,
    ) -> Result<CacheDecision> {
        use CacheDecision::*;
        let root = &self.context().presets_dir;
        let path = root.join(logical);
        if !crate::runtime::file_claims::cache_parents_safe(self.host(), root, &path).await?
            || self.overlaps_overlay(&path).await?
        {
            return Ok(Unverified);
        }
        let meta = match self.host().metadata(&path).await {
            Ok(meta) if meta.kind == FileKind::File => meta,
            Ok(_) => return Ok(Conflict),
            Err(e) if e.is_not_found() => return Ok(Create),
            Err(e) => return Err(e.into_anyhow("inspecting Shell cache file")),
        };
        let current = self
            .host()
            .read(&path)
            .await
            .map_err(|e| e.into_anyhow("reading Shell cache file"))?;
        let hash = crate::install::hash_content(&current);
        let command = category.files.iter().any(|file| {
            self.shell_deployment_source_path(&category.name, &file.source_rel) == path
        });
        let owned_helper = !command
            && manifest.entries.iter().any(|entry| {
                entry.category == category.name
                    && entry.mode == ExternalShellMode::Snapshot
                    && entry.snapshot_digest.is_none()
                    && entry.cache_helpers.get(&path) == Some(&hash)
            });
        if !owned_helper && !manifest.owns_embedded_source(&category.name, &path, hash) {
            // Metadata is parsed from the captured snapshot. Identical helpers
            // are read-only inputs and never receive a command receipt.
            return Ok(
                if !command
                    && (current == desired
                        || logical == format!("shell/{}/shine.toml", category.name))
                {
                    Keep(None)
                } else {
                    Unverified
                },
            );
        }
        if current == desired || !overwrite {
            return Ok(Keep(owned_helper.then_some(hash)));
        }
        Ok(Replace(ShellFileIdentityV1 {
            content_hash: hash,
            unix_mode: meta.unix_mode,
        }))
    }

    /// A category name alone does not establish that this is an installed
    /// external snapshot. Keep unknown siblings out of whole-tree actions.
    pub(in crate::runtime) async fn verified_shell_snapshot(
        &self,
        category: &str,
        manifest: &ShellManifest,
    ) -> Result<Option<Vec<crate::action::ShellTreeFileV1>>> {
        use crate::runtime::file_claims::cache_parents_safe;
        let installed = self.context().shine_dir.join("installed");
        let root = installed.join("shell").join(category);
        if !cache_parents_safe(self.host(), &installed, &root.join("shine.toml")).await?
            || self.overlaps_preset_source(&root).await?
        {
            return Ok(None);
        }
        match self.host().metadata(&root).await {
            Err(e) if e.is_not_found() => return Ok(Some(Vec::new())),
            Err(e) => return Err(e.into_anyhow("checking installed Shell snapshot")),
            Ok(m) if m.kind != FileKind::Directory => return Ok(None),
            _ => {}
        }
        if !manifest.entries.iter().any(|entry| {
            entry.category == category
                && entry.mode == ExternalShellMode::Snapshot
                && entry.snapshot_digest.is_some()
                && entry.source_path.starts_with(&root)
        }) {
            return Ok(None);
        }
        let Some(files) = crate::runtime::shell_action_executor::collect_shell_tree_for_action(
            self.host(),
            &root,
        )
        .await?
        else {
            return Ok(None);
        };
        Ok(manifest
            .owns_snapshot_tree(category, &root, &files)?
            .then_some(files))
    }

    // Only use installed metadata from the verified inventory. A command
    // removed from the incoming catalog can still have a working launcher.
    pub(in crate::runtime) async fn legacy_snapshot_consumers(
        &self,
        category: &str,
        manifest: &ShellManifest,
        installed: &[crate::action::ShellTreeFileV1],
    ) -> Result<BTreeMap<String, crate::runtime::launcher::SnapshotDependency>> {
        let root = self
            .context()
            .shine_dir
            .join("installed/shell")
            .join(category);
        let bin = &self.context().bin_dir;
        let mut names = self
            .shell_categories_or_missing(Some(category))?
            .into_iter()
            .flat_map(|c| c.files.into_iter().map(|file| file.command_name))
            .collect::<BTreeSet<_>>();
        let declared = if let Some(meta) = installed
            .iter()
            .find(|f| f.relative_path == Path::new("shine.toml"))
        {
            let bytes = self
                .host()
                .read(&root.join("shine.toml"))
                .await
                .map_err(|e| e.into_anyhow("reading installed Shell metadata"))?;
            anyhow::ensure!(
                crate::install::hash_content(&bytes) == meta.content_hash,
                "installed Shell metadata changed"
            );
            crate::runtime::metadata_diagnostic::parse::<ShellCategoryToml>(&bytes)?.files
        } else {
            None
        };
        if let Some(files) = declared {
            for file in files {
                names.insert(metadata::shell_command_name(
                    Path::new(&file.source),
                    file.target.as_deref(),
                )?);
            }
        } else {
            for file in installed
                .iter()
                .filter(|f| is_native_shell_script(&f.relative_path))
            {
                names.insert(metadata::shell_command_name(&file.relative_path, None)?);
            }
        }
        let mut consumers = BTreeMap::new();
        for name in names {
            if manifest.find(&format!("shell/{category}/{name}")).is_some() {
                continue;
            }
            if let Some(dependency) =
                super::super::launcher::snapshot_dependency(self.host(), bin, name.as_ref(), &root)
                    .await?
            {
                consumers.insert(name, dependency);
            }
        }
        Ok(consumers)
    }

    /// A 2.x external checkout can occupy the Embedded cache path. Only a
    /// snapshot receipt naming this exact source, with unchanged installed
    /// bytes matching the bundle, permits removal. Never infer ownership of
    /// metadata, helpers or adjacent files from a category name.
    pub(in crate::runtime) async fn removable_shell_cache(
        &self,
        category: &str,
        manifest: &ShellManifest,
    ) -> Result<Vec<(PathBuf, ShellFileIdentityV1)>> {
        let mut files = Vec::new();
        let prefix = format!("shell/{category}/");
        let root = &self.context().presets_dir;
        for (logical, file) in self.presets().effective_files().filter(|(p, file)| {
            p.starts_with(&prefix)
                && file.origin.source_kind == crate::runtime::PresetSourceKind::Embedded
        }) {
            let expected = &file.bytes;
            let destination = root.join(logical);
            let hash = crate::install::hash_content(expected);
            if !manifest.owns_embedded_source(category, &destination, hash)
                || !crate::runtime::file_claims::cache_parents_safe(self.host(), root, &destination)
                    .await?
                || self.overlaps_overlay(&destination).await?
            {
                continue;
            }
            let meta = match self.host().metadata(&destination).await {
                Ok(meta) if meta.kind == FileKind::File => meta,
                Ok(_) => continue,
                Err(e) if e.is_not_found() => continue,
                Err(e) => return Err(e.into_anyhow("checking Shell cache source")),
            };
            if self
                .host()
                .read(&destination)
                .await
                .map_err(|e| e.into_anyhow("reading Shell cache source"))?
                == *expected
            {
                files.push((
                    destination,
                    ShellFileIdentityV1 {
                        content_hash: hash,
                        unix_mode: meta.unix_mode,
                    },
                ));
            }
        }
        Ok(files)
    }
}

impl<H: FileSystemHost> CoreRuntime<H> {
    pub(super) async fn planned_embedded_shell_source(
        &self,
        category: &ShellCategory,
        file: &ShellFile,
        overwrite: bool,
    ) -> Result<(Vec<u8>, Option<u32>)> {
        let logical = format!(
            "shell/{}/{}",
            category.name,
            shell_logical_path(&file.source_rel)
        );
        let desired = self
            .presets()
            .get(&logical)
            .context("missing desired embedded Shell source")?;
        let source_path = self.shell_deployment_source_path(&category.name, &file.source_rel);
        match self.host().metadata(&source_path).await {
            Ok(metadata) if metadata.kind == FileKind::File => {
                let current =
                    self.host().read(&source_path).await.map_err(|error| {
                        error.into_anyhow("reading embedded Shell cache source")
                    })?;
                if overwrite && current != *desired {
                    Ok((desired.to_vec(), embedded_shell_cache_mode(&logical)))
                } else {
                    Ok((current, metadata.unix_mode))
                }
            }
            Ok(_) => bail!(
                "embedded Shell cache source is not a regular file: {}",
                source_path.display()
            ),
            Err(error) if error.is_not_found() => {
                Ok((desired.to_vec(), embedded_shell_cache_mode(&logical)))
            }
            Err(error) => Err(error.into_anyhow("inspecting embedded Shell cache source")),
        }
    }

    pub(super) async fn planned_embedded_shell_manifest_entry(
        &self,
        category: &ShellCategory,
        file: &ShellFile,
        overwrite: bool,
    ) -> Result<ShellManifestEntry> {
        let source_path = self.shell_deployment_source_path(&category.name, &file.source_rel);
        let (bytes, _) = self
            .planned_embedded_shell_source(category, file, overwrite)
            .await?;
        let transforms = if !file.transforms.is_empty() {
            file.transforms.clone()
        } else if has_template_annotation(&bytes) {
            vec!["template".to_string()]
        } else {
            Vec::new()
        };
        self.shell_manifest_entry_for_content(category, file, source_path, transforms, &bytes)
    }

    pub(super) async fn prepare_shell_cache_replacements(
        &self,
        categories: &[ShellCategory],
        manifest_before: &ShellManifest,
        overwrite: bool,
    ) -> Result<(
        Vec<ShellCacheReplacement>,
        ShellCacheReport,
        BTreeMap<String, ShellManifestEntry>,
    )> {
        let mut receipts = BTreeMap::new();
        let mut replacements = Vec::new();
        let mut report = ShellCacheReport::default();
        for category in categories {
            let prefix = format!("shell/{}/", category.name);
            let effective_logicals = self.effective_shell_cache_logicals(category)?;
            let mut files = Vec::new();
            let mut helpers = BTreeMap::new();
            for (logical, bytes) in self.presets().iter_files().filter(|(logical, _)| {
                logical.starts_with(&prefix) && effective_logicals.contains(*logical)
            }) {
                let destination = self.context().presets_dir.join(logical);
                let previous = match self
                    .shell_cache_decision(category, manifest_before, logical, bytes, overwrite)
                    .await?
                {
                    CacheDecision::Create => {
                        report.created.push(destination.clone());
                        None
                    }
                    CacheDecision::Replace(previous) => {
                        report.overwritten.push(destination.clone());
                        Some(previous)
                    }
                    CacheDecision::Keep(proof) => {
                        if let Some(hash) = proof {
                            helpers.insert(destination.clone(), hash);
                        }
                        report.skipped.push(destination);
                        continue;
                    }
                    CacheDecision::Unverified | CacheDecision::Conflict => {
                        bail!("unverified Shell cache file: {}", destination.display())
                    }
                };
                let rollback = managed_file_rollback_path(&destination);
                match self.host().metadata(&rollback).await {
                    Err(error) if error.is_not_found() => {}
                    Ok(_) => bail!(
                        "embedded Shell cache rollback path is occupied: {}",
                        rollback.display()
                    ),
                    Err(error) => {
                        return Err(error.into_anyhow("inspecting embedded Shell cache rollback"));
                    }
                }
                let unix_mode = embedded_shell_cache_mode(logical);
                let desired = ShellFileIdentityV1 {
                    content_hash: crate::install::hash_content(bytes),
                    unix_mode,
                };
                if previous.as_ref() == Some(&desired) {
                    report.skipped.push(destination);
                    continue;
                }
                if logical != &format!("{prefix}shine.toml")
                    && !category.files.iter().any(|file| {
                        self.shell_deployment_source_path(&category.name, &file.source_rel)
                            == destination
                    })
                {
                    helpers.insert(destination.clone(), desired.content_hash);
                }
                files.push(ShellCacheReplacementFile {
                    previous,
                    destination,
                    bytes: bytes.clone(),
                    unix_mode,
                });
            }
            let mut receipt_transitions = Vec::new();
            for file in &category.files {
                let target = format!("shell/{}/{}", category.name, file.command_name);
                let mut desired = self
                    .planned_embedded_shell_manifest_entry(category, file, overwrite)
                    .await?;
                if desired.source_path.starts_with(&self.context().presets_dir)
                    && !files.iter().any(|write| {
                        write.destination == desired.source_path
                            && crate::install::hash_content(&write.bytes) == desired.content_hash
                    })
                    && !manifest_before.owns_embedded_source(
                        &category.name,
                        &desired.source_path,
                        desired.content_hash,
                    )
                {
                    bail!("Shell source changed before cache preparation");
                }
                desired.cache_helpers = helpers.clone();
                receipts.insert(target.clone(), desired.clone());
                receipt_transitions.push(ShellReceiptTransition {
                    previous: manifest_before.find(&target).cloned(),
                    target,
                    desired,
                });
            }
            if files.is_empty() {
                continue;
            }
            replacements.push(ShellCacheReplacement {
                target: format!("shell/{}", category.name),
                files,
                receipt_transitions,
            });
        }
        Ok((replacements, report, receipts))
    }
}
