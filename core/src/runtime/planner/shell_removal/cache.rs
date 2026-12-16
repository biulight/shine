//! Observation-only Shell removal resource assessment.
use super::*;

impl<H: FileSystemObservationHost> CoreRuntime<H> {
    pub(super) async fn plan_shell_category_cache_removal(
        &self,
        category: &str,
        manifest: &ShellManifest,
        planning: &mut ShellPlanning,
        cache_files: &mut Vec<PathBuf>,
    ) -> Result<()> {
        let ShellPlanning {
            state,
            permissions,
            steps,
            typed_launcher_transaction,
            claims,
            ..
        } = planning;
        let mut paths = Vec::new();
        let mut blocked = false;
        let files = self.removable_shell_cache(category, manifest).await?;
        let file_count = files.len();
        for (index, (destination, _)) in files.into_iter().enumerate() {
            cache_files.push(destination.clone());
            let rollback = managed_file_rollback_path(&destination);
            capture_path_state(
                self.host(),
                state,
                format!("shell-cache-remove:{category}:{index}"),
                &destination,
            )
            .await?;
            capture_path_state(
                self.host(),
                state,
                format!("shell-cache-remove-rollback:{category}:{index}"),
                &rollback,
            )
            .await?;
            paths.extend([destination.clone(), rollback.clone()]);
            blocked |= path_exists(self.host(), &rollback).await?;
            for (access, path) in [
                (FilesystemAccessV1::Remove, &destination),
                (FilesystemAccessV1::Write, &rollback),
                (FilesystemAccessV1::Remove, &rollback),
            ] {
                permissions.implicit_for(
                    PermissionV1::Filesystem {
                        access,
                        path: review_path(self.context(), path),
                    },
                    FilesystemPurposeV1::Maintenance,
                    "shell cache and snapshots",
                );
            }
        }
        let foreign = claims.conflict(self, &paths).await?.is_some();
        blocked |= foreign;
        if file_count > 0 && !blocked {
            *typed_launcher_transaction = true;
        }
        steps.push(
            PlanStepV1::new(
                format!("shell/{category}"),
                Some("preset-cache"),
                if blocked {
                    PlanActionV1::Blocked
                } else if file_count > 0 {
                    PlanActionV1::Remove
                } else {
                    PlanActionV1::None
                },
            )
            .with_diagnostic_code(if foreign {
                "shell_cache_ownership_conflict"
            } else if blocked {
                "shell_cache_removal_conflict"
            } else {
                "shell_cache_remove_transaction"
            }),
        );

        Ok(())
    }
}
