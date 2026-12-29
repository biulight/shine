//! Observation-only Shell removal resource assessment.
use super::*;

impl<H: FileSystemObservationHost> CoreRuntime<H> {
    pub(super) async fn plan_shell_purge_roots(
        &self,
        request: &ShellPlanRequest,
        cache_files: &[PathBuf],
        planning: &mut ShellPlanning,
    ) -> Result<()> {
        let ShellPlanning {
            state, permissions, ..
        } = planning;
        if request.purge && !self.context().is_external_presets {
            let purge_roots = self.shell_cleanup_dirs(cache_files);
            for (index, path) in purge_roots.iter().enumerate() {
                capture_path_state(
                    self.host(),
                    state,
                    format!("shell-purge-root:{index}"),
                    path,
                )
                .await?;
                if path_exists(self.host(), path).await? {
                    permissions.implicit_for(
                        PermissionV1::Filesystem {
                            access: FilesystemAccessV1::Remove,
                            path: review_path(self.context(), path),
                        },
                        FilesystemPurposeV1::Maintenance,
                        "shell cache and snapshots",
                    );
                }
            }
        }

        Ok(())
    }
}
