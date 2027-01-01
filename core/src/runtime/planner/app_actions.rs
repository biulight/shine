//! Approved static App Action construction with observation-only capability.
use super::*;
use crate::action::{
    ManagedFileRelocationBackupV1, ManagedFileRelocationSpecV1, ManagedFileUpdateSpecV1,
    ManagedJsonMergeSpecV1, ManagedJsonRelocationSpecV1,
};

impl AppEntry {
    pub(in crate::runtime) fn recreate_copy(
        &self,
        target: &str,
        resource: &str,
        desired_hash: u64,
    ) -> DeclarativeActionV1 {
        let mut action = DeclarativeActionV1::create_managed_file(
            format!("recreate:{target}/{resource}"),
            target,
            resource,
            self.destination.clone(),
            desired_hash,
            self.requires_admin,
        );
        action.rollback = crate::action::RollbackSupportV1::RemoveRecreatedIfUnchanged {
            previous_hash: self.content_hash,
            previous_backup: self.backup.clone(),
            previous_uses_env: self.uses_env,
        };
        action
    }

    pub(in crate::runtime) fn copy_update_spec(
        &self,
        original_mode: Option<u32>,
        desired_hash: u64,
    ) -> ManagedFileUpdateSpecV1 {
        ManagedFileUpdateSpecV1 {
            destination: self.destination.clone(),
            previous_backup: self.backup.clone(),
            original_mode,
            original_hash: self.content_hash,
            desired_hash,
            requires_admin: self.requires_admin,
        }
    }
}

impl<H: FileSystemObservationHost> CoreRuntime<H> {
    /// Emit exact static actions only after the corresponding Plan has been freshly approved.
    /// Managed bytes remain outside the Action IR and are checked again by the executor.
    pub(super) async fn approved_app_file_action_irs(
        &self,
        request: &AppPlanRequest,
        plan: &PlanV1,
        approval: &PlanApprovalV1,
    ) -> Result<Vec<ActionIrV1>> {
        approval.validate(plan)?;
        let fingerprint = approval.plan_fingerprint.as_hex();
        if request.operation == LifecycleOperation::Uninstall {
            return self
                .approved_app_remove_action_irs(request, plan, &fingerprint)
                .await;
        }
        let operation = match request.operation {
            LifecycleOperation::Install => "install",
            LifecycleOperation::Upgrade => "upgrade",
            _ => return Ok(Vec::new()),
        };
        let categories = self.app_plan_categories(request)?;
        let (manifest, _) = self.planned_app_manifest().await?;
        let mut actions = Vec::new();
        for category in &categories {
            for file in &category.files {
                if file.generator.is_some() {
                    continue;
                }
                let resource = file.source_rel.display().to_string();
                let target = format!("app/{}", category.name);
                let source = file.logical_source(&category.name);
                let direct = manifest.find_by_source(&source);
                let expected = if direct.is_some() {
                    PlanActionV1::Update
                } else {
                    PlanActionV1::Create
                };
                let Some(step) = plan.steps.iter().find(|step| {
                    step.target == target
                        && step.resource.as_deref() == Some(resource.as_str())
                        && step.action == expected
                        && !matches!(
                            step.kind,
                            Some(
                                PlanStepKindV1::AppPersonalReceiptRelocation
                                    | PlanStepKindV1::AppPersonalReceiptUpdate
                                    | PlanStepKindV1::AppMatchingReceiptUpdate
                            )
                        )
                }) else {
                    continue;
                };
                let mut file = file.clone();
                let review = file.reviewed_json_keys(plan, &target);
                if let Some(review) = review {
                    file.apply_json_review(review);
                }
                let file = &file;
                let destination = self.app_destination(category, file)?;
                let desired = self.static_app_content(&category.name, file)?;
                let action_identity = format!("{target}/{resource}");
                let desired_hash = desired_app_hash(file, &desired)?;
                let ir_id = format!("app-{operation}:{fingerprint}:{action_identity}");
                let relocation = direct.and_then(|entry| {
                    static_app_relocation(
                        request.operation,
                        request.force,
                        file,
                        entry,
                        &destination,
                    )
                    .filter(|kind| step.kind == Some(kind.step_kind()))
                    .map(|kind| (entry, kind))
                });
                let action = if let Some((entry, StaticAppRelocation::Json)) = relocation {
                    if manifest.claims_path(&destination)
                        || path_exists(self.host(), &destination).await?
                    {
                        bail!("managed JSON relocation destination changed after Plan approval");
                    }
                    let crate::install::AppInstallStrategy::JsonMerge {
                        managed_keys: previous_managed_keys,
                        personal_keys: previous_personal_keys,
                    } = &entry.install_strategy
                    else {
                        unreachable!("JSON relocation entry checked above")
                    };
                    let crate::install::AppInstallStrategy::JsonMerge {
                        managed_keys: desired_managed_keys,
                        personal_keys,
                    } = &file.install_strategy
                    else {
                        unreachable!("JSON relocation file checked above")
                    };
                    let previous = if previous_managed_keys.is_empty() {
                        None
                    } else {
                        read_optional(self.host(), &entry.destination).await?
                    };
                    let (previous_present, previous_mode, previous_original_hash) = if let Some(
                        bytes,
                    ) = &previous
                    {
                        if installed_json_hash(bytes, previous_managed_keys)?
                            != Some(entry.content_hash)
                        {
                            bail!("managed JSON relocation source changed after Plan approval");
                        }
                        let metadata =
                            self.host()
                                .metadata(&entry.destination)
                                .await
                                .map_err(|error| {
                                    error.into_anyhow(
                                        "observing managed JSON relocation source mode",
                                    )
                                })?;
                        if metadata.kind != FileKind::File {
                            bail!(
                                "managed JSON relocation source changed kind after Plan approval"
                            );
                        }
                        (
                            true,
                            metadata.unix_mode,
                            Some(crate::install::hash_content(bytes)),
                        )
                    } else {
                        (false, None, None)
                    };
                    let rollback = crate::action::managed_file_rollback_path(&entry.destination);
                    if manifest.claims_path(&rollback)
                        || path_exists(self.host(), &rollback).await?
                    {
                        bail!("managed JSON relocation rollback path changed after Plan approval");
                    }
                    DeclarativeActionV1::relocate_managed_json(
                        format!("relocate-json:{action_identity}"),
                        target,
                        resource,
                        ManagedJsonRelocationSpecV1 {
                            personal_keys: personal_keys.clone(),
                            previous_personal_keys: previous_personal_keys.clone(),
                            previous_destination: entry.destination.clone(),
                            desired_destination: destination,
                            previous_present,
                            previous_mode,
                            previous_original_hash,
                            previous_receipt_hash: entry.content_hash,
                            previous_managed_keys: previous_managed_keys.clone(),
                            desired_managed_hash: desired_hash,
                            desired_managed_keys: desired_managed_keys.clone(),
                            previous_uses_env: entry.uses_env,
                            desired_uses_env: file
                                .transforms
                                .iter()
                                .any(|transform| transform == "template"),
                        },
                    )
                } else if let Some((entry, StaticAppRelocation::File)) = relocation {
                    if manifest.claims_path(&destination)
                        || path_exists(self.host(), &destination).await?
                    {
                        bail!("App relocation destination changed after Plan approval");
                    }
                    let previous = read_optional(self.host(), &entry.destination).await?;
                    if previous.is_none() && entry.backup.is_some() {
                        bail!("App relocation source disappeared while its backup remains owned");
                    }
                    let (previous_present, previous_mode) =
                        if let Some(bytes) = &previous {
                            if crate::install::hash_content(bytes) != entry.content_hash {
                                bail!("App relocation source changed after Plan approval");
                            }
                            let metadata = self.host().metadata(&entry.destination).await.map_err(
                                |error| error.into_anyhow("observing App relocation source mode"),
                            )?;
                            if metadata.kind != FileKind::File {
                                bail!("App relocation source changed kind after Plan approval");
                            }
                            (true, metadata.unix_mode)
                        } else {
                            (false, None)
                        };
                    let previous_backup = if let Some(backup) = &entry.backup {
                        if *backup != crate::install::backup_path(&entry.destination) {
                            bail!("App relocation backup changed after Plan approval");
                        }
                        let metadata = self.host().metadata(backup).await.map_err(|error| {
                            error.into_anyhow("observing App relocation backup mode")
                        })?;
                        if metadata.kind != FileKind::File {
                            bail!("App relocation backup changed kind after Plan approval");
                        }
                        let bytes = read_optional(self.host(), backup)
                            .await?
                            .context("App relocation backup disappeared after Plan approval")?;
                        Some(ManagedFileRelocationBackupV1 {
                            path: backup.clone(),
                            mode: metadata.unix_mode,
                            hash: crate::install::hash_content(&bytes),
                        })
                    } else {
                        None
                    };
                    let rollback = crate::action::managed_file_rollback_path(&entry.destination);
                    if manifest.claims_path(&rollback)
                        || path_exists(self.host(), &rollback).await?
                    {
                        bail!("App relocation rollback path changed after Plan approval");
                    }
                    DeclarativeActionV1::relocate_managed_file(
                        format!("relocate:{action_identity}"),
                        target,
                        resource,
                        ManagedFileRelocationSpecV1 {
                            previous_destination: entry.destination.clone(),
                            previous_backup,
                            desired_destination: destination,
                            previous_present,
                            previous_mode,
                            previous_hash: entry.content_hash,
                            desired_hash,
                            previous_uses_env: entry.uses_env,
                            desired_uses_env: file
                                .transforms
                                .iter()
                                .any(|transform| transform == "template"),
                            previous_requires_admin: entry.requires_admin,
                            desired_requires_admin: file.requires_admin,
                        },
                    )
                } else if !file.install_strategy.is_copy() {
                    let Some(spec) = self
                        .app_json_merge_spec(plan, &manifest, category, file, desired_hash)
                        .await?
                    else {
                        continue;
                    };
                    DeclarativeActionV1::merge_managed_json(
                        format!("merge-json:{action_identity}"),
                        target,
                        resource,
                        spec,
                    )
                } else if let Some(entry) = direct {
                    if entry.destination != destination
                        || entry.install_strategy != crate::install::AppInstallStrategy::Copy
                        || entry.requires_admin != file.requires_admin
                        || (request.force && step.kind != Some(PlanStepKindV1::AppFileRecreation))
                        || desired_hash == entry.content_hash
                    {
                        continue;
                    }
                    if step.kind == Some(PlanStepKindV1::AppFileRecreation) {
                        entry.recreate_copy(&target, &resource, desired_hash)
                    } else {
                        let Some(metadata) = self.copy_destination_metadata(&destination).await?
                        else {
                            continue;
                        };
                        let original = read_optional(self.host(), &destination)
                            .await?
                            .context("managed App update destination disappeared after approval")?;
                        if crate::install::hash_content(&original) != entry.content_hash {
                            continue;
                        }
                        let rollback = crate::action::managed_file_rollback_path(&destination);
                        if manifest.claims_path(&rollback)
                            || path_exists(self.host(), &rollback).await?
                        {
                            bail!("App update rollback path changed after Plan approval");
                        }
                        DeclarativeActionV1::update_managed_file(
                            format!("update:{action_identity}"),
                            target,
                            resource,
                            entry.copy_update_spec(metadata.unix_mode, desired_hash),
                        )
                    }
                } else {
                    // During an upgrade a reviewed stale owner can still be present.
                    // Creation rechecks absence after the owner's prune has committed.
                    let original = if request.operation == LifecycleOperation::Install {
                        if manifest.claims_path(&destination) {
                            continue;
                        }
                        read_optional(self.host(), &destination).await?
                    } else {
                        None
                    };
                    self.app_copy_creation(
                        &manifest,
                        (&target, &resource),
                        destination,
                        file,
                        original.as_deref(),
                        desired_hash,
                    )
                    .await?
                };
                actions.push(ActionIrV1::new(ir_id, vec![action]));
            }
        }
        if request.operation == LifecycleOperation::Upgrade && request.prune_stale {
            actions.extend(
                self.approved_app_stale_remove_action_irs(request, plan, &categories, &fingerprint)
                    .await?,
            );
        }
        Ok(actions)
    }
}

impl<H: FileSystemObservationHost> CoreRuntime<H> {
    pub(in crate::runtime) async fn app_copy_creation(
        &self,
        manifest: &AppManifest,
        (target, resource): (&str, &str),
        destination: PathBuf,
        file: &AppFile,
        original: Option<&[u8]>,
        desired_hash: u64,
    ) -> Result<DeclarativeActionV1> {
        let requires_admin = file.requires_admin;
        let action_identity = format!("{target}/{resource}");
        Ok(match original {
            None => DeclarativeActionV1::create_managed_file(
                format!("create:{action_identity}"),
                target,
                resource,
                destination,
                desired_hash,
                requires_admin,
            ),
            Some(original) => {
                let backup = crate::install::backup_path(&destination);
                if manifest.claims_path(&backup) || path_exists(self.host(), &backup).await? {
                    bail!("App backup path changed after Plan approval");
                }
                DeclarativeActionV1::create_managed_file_with_backup(
                    format!("create-with-backup:{action_identity}"),
                    target,
                    resource,
                    crate::action::ManagedFileCreationWithBackupSpecV1 {
                        destination,
                        backup,
                        original_hash: crate::install::hash_content(original),
                        desired_hash,
                        requires_admin,
                    },
                )
            }
        })
    }

    /// Capture exact transaction inputs from the effective, reviewed App file. For a generator
    /// the desired subset hash becomes available only after its approved evaluation.
    pub(in crate::runtime) async fn app_json_merge_spec(
        &self,
        plan: &PlanV1,
        manifest: &AppManifest,
        category: &AppCategory,
        file: &AppFile,
        desired_hash: u64,
    ) -> Result<Option<ManagedJsonMergeSpecV1>> {
        let crate::install::AppInstallStrategy::JsonMerge {
            managed_keys,
            personal_keys,
        } = &file.install_strategy
        else {
            return Ok(None);
        };
        let destination = self.app_destination(category, file)?;
        let direct = manifest.find_by_source(&file.logical_source(&category.name));
        if file.requires_admin
            || direct.is_some_and(|entry| {
                entry.destination != destination
                    || entry.install_strategy.is_copy()
                    || entry.backup.is_some()
                    || entry.requires_admin
                    || (desired_hash == entry.content_hash
                        && entry.install_strategy == file.install_strategy)
            })
        {
            return Ok(None);
        }
        let target = format!("app/{}", category.name);
        let review = file.reviewed_json_keys(plan, &target);
        let recreation =
            file.update_kind(plan, &target) == Some(&PlanStepKindV1::AppFileRecreation);
        // An upgrade creates only on an empty path. A stale owner's bytes, if
        // present during planning, belong to the separate removal transaction.
        let current =
            if recreation || (direct.is_none() && plan.operation == PlanOperationV1::Upgrade) {
                None
            } else {
                read_optional(self.host(), &destination).await?
            };
        if let Some(entry) = direct
            && let Some(code) = strategy_conflict(
                entry,
                &file.install_strategy,
                &destination,
                current.as_deref(),
                review.map(|r| &r.adopted),
            )
        {
            bail!("JSON ownership changed after review ({code})");
        }
        let (original_mode, original_hash) = if let Some(bytes) = &current {
            let metadata =
                self.host().metadata(&destination).await.map_err(|error| {
                    error.into_anyhow("observing managed JSON destination mode")
                })?;
            if metadata.kind != FileKind::File {
                if review.is_some_and(|r| !r.adopted.is_empty() || !r.newly_personal.is_empty()) {
                    bail!("reviewed JSON setting requires a regular destination file");
                }
                return Ok(None);
            }
            if installed_json_hash(bytes, managed_keys)? == Some(desired_hash)
                && direct.is_some_and(|entry| file.reduces_json_ownership(entry))
            {
                // Execution rechecks the reviewed bytes and updates only the receipt.
                return Ok(None);
            }
            (
                metadata.unix_mode,
                Some(crate::install::hash_content(bytes)),
            )
        } else {
            (None, None)
        };
        if direct.is_some() && current.is_none() && !recreation {
            return Ok(None);
        }
        let rollback = crate::action::managed_file_rollback_path(&destination);
        if manifest.claims_path(&rollback) || path_exists(self.host(), &rollback).await? {
            bail!("managed JSON rollback path changed after Plan approval");
        }

        Ok(Some(ManagedJsonMergeSpecV1 {
            personal_keys: personal_keys.clone(),
            previous_strategy: direct
                .filter(|entry| recreation || entry.install_strategy != file.install_strategy)
                .map(|entry| entry.install_strategy.clone()),
            destination,
            original_mode,
            original_hash,
            previous_receipt_hash: direct.map(|entry| entry.content_hash),
            desired_managed_hash: desired_hash,
            managed_keys: managed_keys.clone(),
        }))
    }
}
