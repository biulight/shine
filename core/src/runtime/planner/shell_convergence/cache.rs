//! Embedded category cache observation and permission projection.
use super::*;
impl<H: FileSystemObservationHost> CoreRuntime<H> {
    pub(super) async fn plan_shell_category_cache(
        &self,
        request: &ShellPlanRequest,
        category: &crate::runtime::ShellCategory,
        manifest: &ShellManifest,
        planning: &mut ShellPlanning,
    ) -> Result<()> {
        let ShellPlanning {
            state,
            permissions,
            steps,
            typed_launcher_transaction,
            claims,
            ..
        } = planning;

        if !self.context().is_external_presets {
            let prefix = format!("shell/{}/", category.name);
            let effective_logicals = self.effective_shell_cache_logicals(category)?;
            let mut cache_mutations = Vec::new();
            let mut cache_created = false;
            let mut cache_updated = false;
            let mut cache_conflict = false;
            let mut cache_rollback_occupied = false;
            for (logical, desired) in self.presets().iter_files().filter(|(logical, _)| {
                logical.starts_with(&prefix) && effective_logicals.contains(*logical)
            }) {
                let destination = self.context().presets_dir.join(logical);
                use crate::runtime::shell::CacheDecision;
                let overwrite = request.force || request.operation == LifecycleOperation::Upgrade;
                let mutation = match self
                    .shell_cache_decision(category, manifest, logical, desired, overwrite)
                    .await?
                {
                    CacheDecision::Create => {
                        cache_created = true;
                        true
                    }
                    CacheDecision::Replace(_) => {
                        cache_updated = true;
                        true
                    }
                    CacheDecision::Keep(_) => false,
                    CacheDecision::Unverified => {
                        steps.push(
                            PlanStepV1::new(
                                format!("shell/{}", category.name),
                                Some(format!("preset-cache:{logical}")),
                                PlanActionV1::Blocked,
                            )
                            .with_diagnostic_code("shell_cache_unverified"),
                        );
                        false
                    }
                    CacheDecision::Conflict => {
                        capture_path_state(
                            self.host(),
                            state,
                            format!("shell-cache-conflict:{}:{}", category.name, logical),
                            &destination,
                        )
                        .await?;
                        cache_conflict = true;
                        false
                    }
                };
                if mutation {
                    let rollback = managed_file_rollback_path(&destination);
                    capture_path_state(
                        self.host(),
                        state,
                        format!("shell-cache:{}:{}", category.name, logical),
                        &destination,
                    )
                    .await?;
                    capture_path_state(
                        self.host(),
                        state,
                        format!("shell-cache-rollback:{}:{}", category.name, logical),
                        &rollback,
                    )
                    .await?;
                    cache_rollback_occupied |= path_exists(self.host(), &rollback).await?;
                    cache_mutations.push((destination, rollback));
                }
            }
            cache_rollback_occupied |= cache_mutations.iter().any(|(destination, _)| {
                cache_mutations
                    .iter()
                    .any(|(_, rollback)| destination == rollback)
            });
            if cache_conflict || !cache_mutations.is_empty() {
                let paths = cache_mutations
                    .iter()
                    .flat_map(|(dest, rollback)| [dest, rollback])
                    .collect::<Vec<_>>();
                let foreign = claims.conflict(self, &paths).await?.is_some();
                let blocked = foreign || cache_conflict || cache_rollback_occupied;
                if !blocked {
                    *typed_launcher_transaction = true;
                    for (destination, rollback) in &cache_mutations {
                        for (access, path) in [
                            (FilesystemAccessV1::Write, destination),
                            (FilesystemAccessV1::Remove, destination),
                            (FilesystemAccessV1::Write, rollback),
                            (FilesystemAccessV1::Remove, rollback),
                        ] {
                            permissions.implicit_for(
                                PermissionV1::Filesystem {
                                    access,
                                    path: review_path(self.context(), path),
                                },
                                FilesystemPurposeV1::Maintenance,
                                format!("shell/{}", category.name),
                            );
                        }
                    }
                }
                steps.push(
                    PlanStepV1::new(
                        format!("shell/{}", category.name),
                        Some("preset-cache"),
                        if blocked {
                            PlanActionV1::Blocked
                        } else if cache_updated {
                            PlanActionV1::Update
                        } else if cache_created {
                            PlanActionV1::Create
                        } else {
                            PlanActionV1::Update
                        },
                    )
                    .with_diagnostic_code(if foreign {
                        "shell_cache_ownership_conflict"
                    } else if cache_conflict {
                        "shell_cache_destination_conflict"
                    } else if cache_rollback_occupied {
                        "shell_cache_rollback_occupied"
                    } else {
                        "shell_cache_replace_transaction"
                    }),
                );
            }
        }
        Ok(())
    }
}
