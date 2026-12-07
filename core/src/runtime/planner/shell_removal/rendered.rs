//! Observation-only Shell removal resource assessment.
use super::*;

impl<H: FileSystemObservationHost> CoreRuntime<H> {
    pub(super) async fn plan_rendered_shell_removal(
        &self,
        manifest: &ShellManifest,
        selected_keys: &BTreeSet<(&str, &str)>,
        planning: &mut ShellPlanning,
    ) -> Result<()> {
        let ShellPlanning {
            state,
            permissions,
            steps,
            typed_launcher_transaction,
            ..
        } = planning;
        for (destination, consumers) in self.released_shell_outputs(manifest, |entry| {
            selected_keys.contains(&(entry.category.as_str(), entry.command.as_str()))
        }) {
            let target = consumers
                .first()
                .map(|entry| format!("shell/{}/{}", entry.category, entry.command))
                .context("Shell rendered-file removal has no receipt consumer")?;
            let rollback = managed_file_rollback_path(&destination);
            self.validate_shell_output(&destination, Some(&rollback))
                .await?;
            let destination_state = capture_path_state(
                self.host(),
                state,
                format!("rendered-remove:{target}"),
                &destination,
            )
            .await?;
            let rollback_state = capture_path_state(
                self.host(),
                state,
                format!("rendered-remove-rollback:{target}"),
                &rollback,
            )
            .await?;
            let (action, diagnostic) = match destination_state {
                Some(kind) if kind != FileKind::File => (
                    PlanActionV1::Blocked,
                    "shell_rendered_file_removal_not_regular",
                ),
                _ if rollback_state.is_some() => (
                    PlanActionV1::Blocked,
                    "shell_rendered_file_removal_rollback_occupied",
                ),
                None => (PlanActionV1::None, "shell_rendered_file_removal_not_needed"),
                Some(_) => {
                    *typed_launcher_transaction = true;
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
                            if path == rollback.as_path() {
                                FilesystemPurposeV1::Recovery
                            } else {
                                FilesystemPurposeV1::Installation
                            },
                            &target,
                        );
                    }
                    (
                        PlanActionV1::Remove,
                        "shell_rendered_file_remove_transaction",
                    )
                }
            };
            steps.push(
                PlanStepV1::new(target, Some("rendered-output"), action)
                    .with_diagnostic_code(diagnostic),
            );
        }

        Ok(())
    }
}
