//! Shell category convergence phases, using observation capabilities only.
use super::*;
mod cache;
mod command;
mod snapshot;

#[derive(Clone, Copy)]
enum SharedSnapshotAssessment {
    NotApplicable,
    Current(crate::plan::SnapshotDigestV1),
    Replacing,
    Blocked,
}
impl<H: FileSystemObservationHost> CoreRuntime<H> {
    pub(super) async fn capture_legacy_snapshot_consumers(
        &self,
        category: &str,
        manifest: &ShellManifest,
        installed: &[crate::action::ShellTreeFileV1],
        state: &mut StateCapture,
    ) -> Result<BTreeMap<String, crate::runtime::launcher::SnapshotDependency>> {
        let consumers = self
            .legacy_snapshot_consumers(category, manifest, installed)
            .await?;
        for (name, dependency) in &consumers {
            // A directory alias can change the script without changing the link text.
            if let crate::runtime::launcher::SnapshotDependency::Source(source) = dependency {
                state.bytes(
                    format!("snapshot-source:{category}/{name}"),
                    Some(source.as_os_str().as_encoded_bytes()),
                )?;
            }
            let path = command_path_for_name(&self.context().bin_dir, name.as_ref());
            let label = format!("snapshot-launcher:{category}/{name}");
            capture_path_state(self.host(), state, label.clone(), &path).await?;
            #[cfg(windows)]
            capture_path_state(
                self.host(),
                state,
                format!("{label}:cmd"),
                &path.with_extension("cmd"),
            )
            .await?;
        }
        Ok(consumers)
    }

    pub(super) async fn plan_shell_convergence(
        &self,
        request: &ShellPlanRequest,
        categories: &[crate::runtime::ShellCategory],
        manifest: &ShellManifest,
        missing_entries: &[&ShellManifestEntry],
        planning: &mut ShellPlanning,
    ) -> Result<()> {
        for category in categories {
            self.plan_shell_category_cache(request, category, manifest, planning)
                .await?;
            let snapshot = self
                .plan_shell_shared_snapshot(category, manifest, missing_entries, planning)
                .await?;
            if matches!(snapshot, SharedSnapshotAssessment::Blocked) {
                continue;
            }
            for file in &category.files {
                self.plan_shell_command(request, category, file, manifest, snapshot, planning)
                    .await?;
            }
        }
        Ok(())
    }
}
