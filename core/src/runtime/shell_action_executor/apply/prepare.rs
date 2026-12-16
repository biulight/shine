//! Revalidate and prepare resources in their existing transaction order.
use super::*;

impl<H: FileSystemHost + PrivilegedFileSystemHost> CoreRuntime<H> {
    pub(super) async fn prepare_caches(
        &self,
        resources: &[ShellCacheReplacement],
        pending: &mut PreparedOperation,
    ) -> Result<()> {
        for cache in resources {
            let mut prepared_files = Vec::new();
            for file in &cache.files {
                let rollback = managed_file_rollback_path(&file.destination);
                match self.host().metadata(&rollback).await {
                    Err(error) if error.is_not_found() => {}
                    Ok(_) => bail!(
                        "Shell cache rollback path is occupied: {}",
                        rollback.display()
                    ),
                    Err(error) => {
                        return Err(error.into_anyhow("revalidating Shell cache rollback path"));
                    }
                }
                let previous = observe_shell_file(self.host(), &file.destination).await?;
                let previous_identity = match previous {
                    ShellFileObservation::Missing => None,
                    ShellFileObservation::Regular(identity) => Some(identity),
                    ShellFileObservation::Other => {
                        bail!(
                            "Shell cache destination is not a regular file: {}",
                            file.destination.display()
                        )
                    }
                };
                if previous_identity != file.previous {
                    bail!("Shell cache file changed after review");
                }
                let desired = ShellFileIdentityV1 {
                    content_hash: hash_content(&file.bytes),
                    unix_mode: file.unix_mode,
                };
                if previous_identity.as_ref() == Some(&desired) {
                    bail!("Shell cache replacement contains no changed file");
                }
                prepared_files.push(PreparedShellCacheFile {
                    contract: ShellCacheFileReplacementV1 {
                        destination: file.destination.clone(),
                        rollback,
                        previous: previous_identity,
                        desired,
                    },
                    bytes: file.bytes.clone(),
                });
            }
            let receipts = cache
                .receipt_transitions
                .iter()
                .map(ShellReceiptTransition::contract)
                .collect();
            pending.steps.push(PreparedShellStep {
                action: DeclarativeActionV1::replace_shell_cache(
                    format!("replace-cache:{}", cache.target),
                    &cache.target,
                    "preset-cache",
                    ShellCacheReplacementSpecV1 {
                        files: prepared_files
                            .iter()
                            .map(|file| file.contract.clone())
                            .collect(),
                        receipts,
                    },
                ),
                prepared: PreparedShellAction::Cache {
                    files: prepared_files,
                },
            });
        }
        Ok(())
    }
    pub(super) async fn prepare_snapshots(
        &self,
        resources: &[ShellSnapshotReplacement],
        pending: &mut PreparedOperation,
    ) -> Result<()> {
        for snapshot in resources {
            let stage = shell_snapshot_stage_path(&snapshot.destination);
            let rollback = shell_snapshot_rollback_path(&snapshot.destination);
            for (path, label) in [(&stage, "stage"), (&rollback, "rollback")] {
                match self.host().metadata(path).await {
                    Err(error) if error.is_not_found() => {}
                    Ok(_) => bail!(
                        "Shell snapshot {label} path is occupied: {}",
                        path.display()
                    ),
                    Err(error) => {
                        return Err(
                            error.into_anyhow("revalidating Shell snapshot transaction path")
                        );
                    }
                }
            }
            let previous = collect_shell_tree(self.host(), &snapshot.destination).await?;
            if previous != snapshot.previous {
                bail!("Shell snapshot changed before preparing the transaction");
            }
            let desired_files = shell_tree_contract(&snapshot.files);
            let receipts = snapshot
                .receipt_transitions
                .iter()
                .map(ShellReceiptTransition::contract)
                .collect();
            pending.steps.push(PreparedShellStep {
                action: DeclarativeActionV1::replace_shell_snapshot(
                    format!("replace-snapshot:{}", snapshot.target),
                    &snapshot.target,
                    "shared-snapshot",
                    ShellSnapshotReplacementSpecV1 {
                        destination: snapshot.destination.clone(),
                        previous_present: previous.is_some(),
                        previous_files: previous.unwrap_or_default(),
                        desired_files,
                        receipts,
                    },
                ),
                prepared: PreparedShellAction::Snapshot {
                    destination: snapshot.destination.clone(),
                    stage,
                    rollback,
                    previous_present: snapshot.previous.is_some(),
                    files: snapshot.files.clone(),
                },
            });
        }
        Ok(())
    }
    pub(super) async fn prepare_rendered_files(
        &self,
        resources: &[ShellRenderedFileReplacement],
        pending: &mut PreparedOperation,
    ) -> Result<()> {
        for rendered in resources {
            self.prepare_shell_output(&rendered.destination).await?;
            let previous = observe_shell_file(self.host(), &rendered.destination).await?;
            let previous_identity = match previous {
                ShellFileObservation::Missing => None,
                ShellFileObservation::Regular(identity) => Some(identity),
                ShellFileObservation::Other => {
                    bail!(
                        "Shell rendered-file destination is not a regular file: {}",
                        rendered.destination.display()
                    )
                }
            };
            if previous_identity != rendered.previous {
                bail!("Shell rendered file changed after Plan approval");
            }
            let desired = ShellFileIdentityV1 {
                content_hash: hash_content(&rendered.bytes),
                unix_mode: rendered.unix_mode,
            };
            if previous_identity.as_ref() == Some(&desired) {
                bail!("Shell rendered-file replacement contains no changed file");
            }
            let receipts = rendered
                .receipt_transitions
                .iter()
                .map(ShellReceiptTransition::contract)
                .collect();
            pending.steps.push(PreparedShellStep {
                action: DeclarativeActionV1::replace_shell_rendered_file(
                    format!("replace-rendered:{}", rendered.target),
                    &rendered.target,
                    "rendered-output",
                    ShellRenderedFileReplacementSpecV1 {
                        destination: rendered.destination.clone(),
                        previous: previous_identity,
                        desired,
                        receipts,
                    },
                ),
                prepared: PreparedShellAction::RenderedFile {
                    bytes: rendered.bytes.clone(),
                },
            });
        }
        Ok(())
    }
    pub(super) async fn prepare_rendered_removals(
        &self,
        resources: &[ShellRenderedFileRemoval],
        pending: &mut PreparedOperation,
    ) -> Result<()> {
        for removal in resources {
            let (_, rollback) = self.prepare_shell_output(&removal.destination).await?;
            if !observe_shell_file(self.host(), &removal.destination)
                .await?
                .matches(&removal.previous)
            {
                bail!("Shell rendered file changed after Plan approval");
            }
            let manifest =
                load_shell_manifest_with_host(self.host(), &self.context().shine_dir).await?;
            let receipts = removal
                .previous_receipts
                .iter()
                .map(ShellReceiptRemoval::contract)
                .collect::<Vec<_>>();
            if !shell_removal_receipts_match_previous(&manifest, &receipts) {
                bail!("Shell rendered-file receipts changed after Plan approval");
            }
            pending.steps.push(PreparedShellStep {
                action: DeclarativeActionV1::remove_shell_rendered_file(
                    format!("remove-rendered:{}", removal.target),
                    &removal.target,
                    "rendered-output",
                    ShellRenderedFileRemovalSpecV1 {
                        destination: removal.destination.clone(),
                        previous: removal.previous.clone(),
                        receipts,
                    },
                ),
                prepared: PreparedShellAction::RemoveRenderedFile {
                    destination: removal.destination.clone(),
                    rollback,
                },
            });
        }
        Ok(())
    }
    pub(super) async fn prepare_cache_removals(
        &self,
        resources: &[ShellCacheRemoval],
        pending: &mut PreparedOperation,
    ) -> Result<()> {
        for removal in resources {
            let mut files = Vec::new();
            for (destination, previous) in &removal.files {
                let rollback = managed_file_rollback_path(destination);
                match self.host().metadata(&rollback).await {
                    Err(error) if error.is_not_found() => {}
                    Ok(_) => bail!(
                        "Shell cache removal rollback path is occupied: {}",
                        rollback.display()
                    ),
                    Err(error) => {
                        return Err(
                            error.into_anyhow("revalidating Shell cache removal rollback path")
                        );
                    }
                }
                if !observe_shell_file(self.host(), destination)
                    .await?
                    .matches(previous)
                {
                    bail!("Shell cache file changed after Plan approval");
                }
                files.push(ShellCacheFileRemovalV1 {
                    destination: destination.clone(),
                    rollback,
                    previous: previous.clone(),
                });
            }
            let receipts = removal
                .previous_receipts
                .iter()
                .map(ShellReceiptRemoval::contract)
                .collect::<Vec<_>>();
            let manifest =
                load_shell_manifest_with_host(self.host(), &self.context().shine_dir).await?;
            if !shell_removal_receipts_match_previous(&manifest, &receipts) {
                bail!("Shell cache receipts changed after Plan approval");
            }
            pending.steps.push(PreparedShellStep {
                action: DeclarativeActionV1::remove_shell_cache(
                    format!("remove-cache:{}", removal.target),
                    &removal.target,
                    "preset-cache",
                    ShellCacheRemovalSpecV1 { files, receipts },
                ),
                prepared: PreparedShellAction::RemoveCache,
            });
        }
        Ok(())
    }
    pub(super) async fn prepare_snapshot_removals(
        &self,
        resources: &[ShellSnapshotRemoval],
        pending: &mut PreparedOperation,
    ) -> Result<()> {
        for removal in resources {
            let rollback = shell_snapshot_rollback_path(&removal.destination);
            match self.host().metadata(&rollback).await {
                Err(error) if error.is_not_found() => {}
                Ok(_) => bail!(
                    "Shell snapshot removal rollback path is occupied: {}",
                    rollback.display()
                ),
                Err(error) => {
                    return Err(
                        error.into_anyhow("revalidating Shell snapshot removal rollback path")
                    );
                }
            }
            if observe_shell_tree(
                self.host(),
                &removal.destination,
                &removal.previous_files,
                false,
            )
            .await?
                != ShellTreeObservation::Exact
            {
                bail!("Shell snapshot changed after Plan approval");
            }
            let receipts = removal
                .previous_receipts
                .iter()
                .map(ShellReceiptRemoval::contract)
                .collect::<Vec<_>>();
            let manifest =
                load_shell_manifest_with_host(self.host(), &self.context().shine_dir).await?;
            if !shell_removal_receipts_match_previous(&manifest, &receipts) {
                bail!("Shell snapshot receipts changed after Plan approval");
            }
            pending.steps.push(PreparedShellStep {
                action: DeclarativeActionV1::remove_shell_snapshot(
                    format!("remove-snapshot:{}", removal.target),
                    &removal.target,
                    "shared-snapshot",
                    ShellSnapshotRemovalSpecV1 {
                        destination: removal.destination.clone(),
                        previous_files: removal.previous_files.clone(),
                        receipts,
                    },
                ),
                prepared: PreparedShellAction::RemoveSnapshot {
                    destination: removal.destination.clone(),
                    rollback,
                },
            });
        }
        Ok(())
    }

    pub(super) async fn check_profile_rollback(&self, rollback: &Path) -> Result<()> {
        match self.host().metadata(rollback).await {
            Err(error) if error.is_not_found() => Ok(()),
            Ok(_) => bail!(
                "Shell profile rollback path is occupied: {}",
                rollback.display()
            ),
            Err(error) => Err(error.into_anyhow("revalidating Shell profile rollback path")),
        }
    }

    pub(super) async fn prepare_profiles(
        &self,
        resources: &[ShellProfileReconciliation],
        pending: &mut PreparedOperation,
    ) -> Result<()> {
        for profile in resources {
            let mut prepared_files = Vec::new();
            for file in &profile.files {
                if file.reviewed_previous_bytes.is_some() {
                    crate::runtime::shell::check_managed_profile_parent(
                        self.host(),
                        &file.destination,
                    )
                    .await?;
                }
                let rollback = managed_file_rollback_path(&file.destination);
                self.check_profile_rollback(&rollback).await?;
                let previous = match observe_shell_file(self.host(), &file.destination).await? {
                    ShellFileObservation::Missing => None,
                    ShellFileObservation::Regular(identity) => Some(identity),
                    ShellFileObservation::Other => {
                        bail!(
                            "Shell profile destination is not a regular file: {}",
                            file.destination.display()
                        )
                    }
                };
                let desired = file.desired.as_ref().map(|bytes| ShellFileIdentityV1 {
                    content_hash: hash_content(bytes),
                    unix_mode: file.unix_mode,
                });
                if file.reviewed_previous_bytes.as_ref().is_some_and(|bytes| {
                    previous
                        != Some(ShellFileIdentityV1 {
                            content_hash: hash_content(bytes),
                            unix_mode: file.unix_mode,
                        })
                }) {
                    bail!("Shell profile changed after Plan approval");
                }
                if previous == desired {
                    bail!("Shell profile action contains no file change");
                }
                if file.ownership == ShellProfileFileOwnershipV1::SentinelBlock {
                    let previous_block_hash =
                        observe_shell_profile_block_hash(self.host(), &file.destination).await?;
                    let desired_block_hash = match file.desired.as_deref() {
                        Some(bytes) => shell_profile_block_hash(bytes)?,
                        None => None,
                    };
                    if previous_block_hash != file.previous_block_hash
                        || desired_block_hash != file.desired_block_hash
                    {
                        bail!("Shell profile sentinel changed after Plan approval");
                    }
                }
                prepared_files.push(PreparedShellProfileFile {
                    contract: ShellProfileFileV1 {
                        destination: file.destination.clone(),
                        rollback,
                        ownership: file.ownership,
                        previous,
                        desired,
                        previous_block_hash: file.previous_block_hash,
                        desired_block_hash: file.desired_block_hash,
                    },
                    desired_bytes: file.desired.clone(),
                });
            }
            let receipt_transitions = profile
                .receipt_transitions
                .iter()
                .map(ShellReceiptTransition::contract)
                .collect::<Vec<_>>();
            let receipt_removals = profile
                .receipt_removals
                .iter()
                .map(ShellReceiptRemoval::contract)
                .collect::<Vec<_>>();
            let manifest =
                load_shell_manifest_with_host(self.host(), &self.context().shine_dir).await?;
            if !shell_profile_receipts_match_previous(
                &manifest,
                &receipt_transitions,
                &receipt_removals,
                &profile.legacy_targets,
            ) {
                bail!("Shell profile receipts changed after Plan approval");
            }
            pending.steps.push(PreparedShellStep {
                action: DeclarativeActionV1::reconcile_shell_profile(
                    format!("reconcile-profile:{}", profile.target),
                    &profile.target,
                    "profile",
                    ShellProfileReconciliationSpecV1 {
                        files: prepared_files
                            .iter()
                            .map(|file| file.contract.clone())
                            .collect(),
                        receipt_transitions,
                        receipt_removals,
                        legacy_targets: profile.legacy_targets.clone(),
                    },
                ),
                prepared: PreparedShellAction::Profile {
                    files: prepared_files,
                },
            });
        }
        Ok(())
    }
    pub(super) async fn prepare_creations(
        &self,
        resources: &[ShellLauncherCreation<'_>],
        pending: &mut PreparedOperation,
    ) -> Result<()> {
        for creation in resources {
            let resources = prepare_launcher_resources(&self.context().bin_dir, creation.spec);
            for resource in &resources {
                match self.host().metadata(resource.destination()).await {
                    Err(error) if error.is_not_found() => {}
                    Ok(_) => bail!(
                        "Shell launcher path changed after Plan approval: {}",
                        resource.destination().display()
                    ),
                    Err(error) => {
                        return Err(error.into_anyhow("revalidating Shell launcher creation"));
                    }
                }
            }
            pending.steps.push(PreparedShellStep {
                action: DeclarativeActionV1::create_shell_launcher(
                    format!("create-launcher:{}", creation.target),
                    &creation.target,
                    "launcher",
                    receipt_contract(&creation.receipt),
                    resources.iter().map(resource_contract).collect(),
                ),
                prepared: PreparedShellAction::Create(resources),
            });
        }
        Ok(())
    }
    pub(super) async fn prepare_updates(
        &self,
        resources: &[ShellLauncherUpdate<'_>],
        pending: &mut PreparedOperation,
    ) -> Result<()> {
        if resources.is_empty() {
            return Ok(());
        }
        let manifest =
            load_shell_manifest_with_host(self.host(), &self.context().shine_dir).await?;
        for update in resources {
            if manifest.find(&update.target) != update.previous.receipt.as_ref() {
                bail!("Shell launcher receipt changed after Plan approval");
            }
            let previous_resources = &update.previous.resources;
            let desired_resources =
                prepare_launcher_resources(&self.context().bin_dir, update.desired_spec);
            if previous_resources.len() != desired_resources.len()
                || previous_resources
                    .iter()
                    .zip(&desired_resources)
                    .any(|(previous, desired)| previous.destination() != desired.destination())
            {
                bail!(
                    "Shell launcher resource shape changed outside the supported update boundary"
                );
            }
            let mut prepared_resources = Vec::new();
            let mut action_resources = Vec::new();
            for (previous, desired) in previous_resources.iter().zip(desired_resources) {
                let previous = resource_contract(previous);
                let desired_contract = resource_contract(&desired);
                if observe_launcher_resource(self.host(), &previous).await?
                    != LauncherObservation::Exact
                {
                    bail!(
                        "Shell launcher changed after Plan approval: {}",
                        previous.destination().display()
                    );
                }
                if previous == desired_contract {
                    continue;
                }
                let rollback = managed_file_rollback_path(previous.destination());
                match self.host().metadata(&rollback).await {
                    Err(error) if error.is_not_found() => {}
                    Ok(_) => bail!(
                        "Shell launcher rollback path is occupied: {}",
                        rollback.display()
                    ),
                    Err(error) => {
                        return Err(error.into_anyhow("revalidating Shell launcher rollback path"));
                    }
                }
                action_resources.push(ShellLauncherUpdateResourceV1 {
                    previous: previous.clone(),
                    desired: desired_contract,
                    rollback: rollback.clone(),
                });
                prepared_resources.push(PreparedShellLauncherUpdateResource {
                    previous,
                    desired,
                    rollback,
                });
            }
            if action_resources.is_empty() {
                bail!("Shell launcher update contains no changed launcher resource");
            }
            pending.steps.push(PreparedShellStep {
                action: match &update.previous.receipt {
                    Some(entry) if entry != &update.desired_receipt => {
                        DeclarativeActionV1::update_shell_launcher(
                            format!("update-launcher:{}", update.target),
                            &update.target,
                            "launcher",
                            receipt_contract(entry),
                            receipt_contract(&update.desired_receipt),
                            action_resources,
                        )
                    }
                    previous => DeclarativeActionV1 {
                        action_id: format!("migrate-launcher:{}", update.target),
                        target: update.target.clone(),
                        resource: "launcher".into(),
                        kind: ActionKindV1::MigrateLegacyShellLauncher {
                            receipt_unchanged: previous.is_some(),
                            desired_receipt: Box::new(receipt_contract(&update.desired_receipt)),
                            resources: action_resources,
                        },
                        rollback:
                            crate::action::RollbackSupportV1::RestorePreviousLauncherIfUnchanged,
                    },
                },
                prepared: PreparedShellAction::Update(prepared_resources),
            });
        }
        Ok(())
    }
    pub(super) async fn prepare_removals(
        &self,
        resources: &[ShellLauncherRemoval],
        pending: &mut PreparedOperation,
    ) -> Result<()> {
        for removal in resources {
            let previous_spec = shell_link_spec_from_manifest_entry(&removal.previous_receipt)?;
            let previous_resources =
                prepare_launcher_resources(&self.context().bin_dir, &previous_spec);
            let mut action_resources = Vec::new();
            for previous in &previous_resources {
                let previous = resource_contract(previous);
                if observe_launcher_resource(self.host(), &previous).await?
                    != LauncherObservation::Exact
                {
                    bail!(
                        "Shell launcher changed after Plan approval: {}",
                        previous.destination().display()
                    );
                }
                let rollback = managed_file_rollback_path(previous.destination());
                match self.host().metadata(&rollback).await {
                    Err(error) if error.is_not_found() => {}
                    Ok(_) => bail!(
                        "Shell launcher rollback path is occupied: {}",
                        rollback.display()
                    ),
                    Err(error) => {
                        return Err(error.into_anyhow("revalidating Shell launcher rollback path"));
                    }
                }
                action_resources.push(ShellLauncherRemovalResourceV1 { previous, rollback });
            }
            pending.steps.push(PreparedShellStep {
                action: DeclarativeActionV1::remove_shell_launcher(
                    format!("remove-launcher:{}", removal.target),
                    &removal.target,
                    "launcher",
                    receipt_contract(&removal.previous_receipt),
                    action_resources.clone(),
                ),
                prepared: PreparedShellAction::Remove(action_resources),
            });
        }
        Ok(())
    }
    pub(super) async fn prepare_legacy_removals(
        &self,
        resources: &[ShellLegacyLauncherRemoval],
        pending: &mut PreparedOperation,
    ) -> Result<()> {
        for removal in resources {
            let mut action_resources = Vec::new();
            for previous in &removal.resources {
                let previous = resource_contract(previous);
                if observe_launcher_resource(self.host(), &previous).await?
                    != LauncherObservation::Exact
                {
                    bail!(
                        "Legacy Shell launcher changed after Plan approval: {}",
                        previous.destination().display()
                    );
                }
                let rollback = managed_file_rollback_path(previous.destination());
                match self.host().metadata(&rollback).await {
                    Err(error) if error.is_not_found() => {}
                    Ok(_) => bail!(
                        "Legacy Shell launcher rollback path is occupied: {}",
                        rollback.display()
                    ),
                    Err(error) => {
                        return Err(
                            error.into_anyhow("revalidating legacy Shell launcher rollback path")
                        );
                    }
                }
                action_resources.push(ShellLauncherRemovalResourceV1 { previous, rollback });
            }
            pending.steps.push(PreparedShellStep {
                action: DeclarativeActionV1::remove_legacy_shell_launcher(
                    format!("remove-legacy-launcher:{}", removal.target),
                    &removal.target,
                    "launcher",
                    action_resources.clone(),
                ),
                prepared: PreparedShellAction::Remove(action_resources),
            });
        }
        Ok(())
    }
}
