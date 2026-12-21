//! Recovery may reject a changed resource, but cannot select a different operation.
use super::*;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ShellDecision {
    Render(ShellRenderedFileRecoveryAssessment),
    Remove(ShellRenderedFileRemovalRecoveryAssessment),
    Snapshot(ShellSnapshotRecoveryAssessment),
    RemoveTree(ShellTreeRemovalRecoveryAssessment),
}

#[derive(Default)]
pub(super) struct ReviewedShellResources {
    pub restore_receipts: BTreeSet<String>,
    pub profiles: ReviewedProfiles,
    pub files: BTreeMap<PathBuf, ShellFileObservation>,
    pub trees: BTreeMap<PathBuf, Option<Vec<ShellTreeFileV1>>>,
    pub decisions: BTreeMap<PathBuf, ShellDecision>,
    pub launchers: BTreeMap<PathBuf, (bool, &'static [u8])>,
}

impl ReviewedShellResources {
    pub(super) fn tree_present(&self, path: &Path) -> bool {
        self.trees.get(path).is_some_and(Option::is_some)
    }

    pub fn launcher(&self, path: &Path, committed: bool, identity: &'static [u8]) -> Result<()> {
        anyhow::ensure!(
            self.launchers.get(path) == Some(&(committed, identity)),
            crate::plan::PlanApprovalError::PlanChanged
        );
        Ok(())
    }

    pub async fn verify(
        &self,
        host: &impl FileSystemObservationHost,
        paths: &[&Path],
        decision: ShellDecision,
    ) -> Result<()> {
        anyhow::ensure!(
            self.decisions.get(paths[0]) == Some(&decision),
            crate::plan::PlanApprovalError::PlanChanged
        );
        for path in paths {
            self.check_path(host, path).await?;
        }
        Ok(())
    }

    pub(super) async fn check_move(
        &self,
        host: &impl FileSystemObservationHost,
        from: &Path,
        to: &Path,
    ) -> Result<()> {
        self.check_path(host, from).await?;
        match host.metadata(to).await {
            Err(error) if error.is_not_found() => Ok(()),
            Err(error) => Err(error.into_anyhow("checking Shell recovery destination")),
            Ok(_) => Err(crate::plan::PlanApprovalError::PlanChanged.into()),
        }
    }

    async fn check_path(&self, host: &impl FileSystemObservationHost, path: &Path) -> Result<()> {
        let same = if let Some(expected) = self.files.get(path) {
            observe_shell_file(host, path).await? == *expected
        } else {
            self.trees.get(path) == Some(&collect_shell_tree(host, path).await?)
        };
        anyhow::ensure!(same, crate::plan::PlanApprovalError::PlanChanged);
        Ok(())
    }

    /// Check the entire reviewed set before any receipt or resource is changed.
    pub async fn preflight(
        &self,
        host: &impl FileSystemObservationHost,
        journal: &ShellOperationJournalV1,
    ) -> Result<()> {
        for path in self.files.keys().chain(self.trees.keys()) {
            self.check_path(host, path).await?;
        }
        for action in &journal.action_ir.actions {
            match ShellAction::from_kind(&action.kind)? {
                ShellAction::CreateShellLauncher { resources, .. } => {
                    for resource in resources {
                        let observed = observe_launcher_resource(host, resource).await?;
                        self.launcher(resource.destination(), false, observed.identity())?;
                    }
                }
                ShellAction::UpdateShellLauncher { resources, .. } => {
                    for resource in resources {
                        let path = resource.previous.destination();
                        let (committed, _) = *self
                            .launchers
                            .get(path)
                            .context("missing launcher update review")?;
                        let observed =
                            observe_launcher_update_resource(host, resource, committed).await?;
                        self.launcher(path, committed, observed.identity())?;
                    }
                }
                ShellAction::RemoveShellLauncher { resources, .. }
                | ShellAction::RemoveLegacyShellLauncher { resources } => {
                    for resource in resources {
                        let path = resource.previous.destination();
                        let (committed, _) = *self
                            .launchers
                            .get(path)
                            .context("missing launcher removal review")?;
                        let observed =
                            observe_launcher_removal_resource(host, resource, committed).await?;
                        self.launcher(path, committed, observed.identity())?;
                    }
                }
                ShellAction::ReconcileShellProfile { files, .. } => {
                    for file in files {
                        self.profiles
                            .get(&file.destination)
                            .context("missing Shell profile review")?
                            .recheck(host, file)
                            .await?;
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }
}
