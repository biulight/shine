//! Shell lifecycle phases. The approved caller retains the lifecycle lock throughout.
//! Preparation retains legacy filesystem effects; it is not an observation-only plan.
mod deploy;
mod remove;
mod report;
use super::*;
use report::{shell_deployment_report, shell_removal_report};

struct ShellDeploymentTargets {
    manifest_before: ShellManifest,
    categories: Vec<ShellCategory>,
    planned_links: Vec<(String, PathBuf, PathBuf)>,
    scope: ShellManifestUpdateScope,
}
struct ShellDeploymentSelection {
    targets: ShellDeploymentTargets,
    specs: Vec<LinkSpec>,
}
struct PreparedShellDelivery {
    targets: ShellDeploymentTargets,
    cache_replacements: Vec<ShellCacheReplacement>,
    cache_receipts: BTreeMap<String, ShellManifestEntry>,
    transactional_snapshot_categories: BTreeSet<String>,
    snapshots_updated: usize,
    cache: ShellCacheReport,
    links: LinkReport,
    launcher_creations: Vec<(String, LinkSpec, ShellManifestEntry)>,
    launcher_updates: Vec<(String, PreviousLauncher, LinkSpec, ShellManifestEntry)>,
    foreign_commands: BTreeSet<String>,
}
struct AppliedShellDelivery {
    manifest_after: ShellManifest,
    targets: ShellDeploymentTargets,
    snapshots_updated: usize,
    cache: ShellCacheReport,
    templates: ShellTemplateReport,
    links: LinkReport,
    profile: ShellConfigUpdate,
}
struct ShellRemovalSelection {
    manifest: ShellManifest,
    legacy_launcher_removals: Vec<ShellLegacyLauncherRemoval>,
    targets: BTreeSet<(String, String)>,
    categories_removed: BTreeSet<String>,
    whole_shell: bool,
}
struct PreparedShellRemoval {
    selection: ShellRemovalSelection,
    launcher_removals: Vec<ShellLauncherRemoval>,
    transactional_targets: BTreeSet<String>,
    legacy_targets: Vec<String>,
    rendered_removals: Vec<ShellRenderedFileRemoval>,
    cache_removals: Vec<ShellCacheRemoval>,
    snapshot_removals: Vec<ShellSnapshotRemoval>,
    profile_reconciliations: Vec<ShellProfileReconciliation>,
}
struct AppliedShellRemoval {
    links: UnlinkReport,
    cache: ShellCacheReport,
    profile: Option<ShellProfileRemoval>,
    target_states: Vec<(String, String, bool, bool)>,
    cache_categories: BTreeSet<String>,
}

struct RemovedShellTrees {
    cache_removals: Vec<ShellCacheRemoval>,
    snapshot_removals: Vec<ShellSnapshotRemoval>,
}

impl<H: FileSystemHost + PrivilegedFileSystemHost> CoreRuntime<H> {
    pub async fn preview_install_shells(
        &self,
        request: ShellLifecycleRequest,
    ) -> Result<ShellLifecycleReport> {
        if !request.dry_run {
            bail!("Shell install mutation requires snapshot-bound approval");
        }
        let selected = self.select_shell_deployment(&request, None).await?;
        self.preview_shell_deployment(selected, LifecycleOperation::Install)
    }

    pub(in crate::runtime) async fn reconcile_shell_deployment(
        &self,
        request: ShellLifecycleRequest,
        operation: LifecycleOperation,
        approval: &PlanApprovalV1,
        deployment_inputs: &mut ShellDeploymentInputs,
    ) -> Result<ShellLifecycleReport> {
        let group = request.target.as_ref().and_then(|name| {
            deployment_inputs
                .render_groups
                .iter()
                .find(|g| g.contains(name))
        });
        let selected = self.select_shell_deployment(&request, group).await?;
        let prepared = self
            .prepare_shell_delivery(selected, &request, operation, deployment_inputs)
            .await?;
        let applied = self
            .apply_shell_delivery(prepared, &request, approval, deployment_inputs)
            .await?;
        Ok(shell_deployment_report(
            &self.context().bin_dir,
            operation,
            applied,
        ))
    }

    pub(in crate::runtime) async fn reconcile_shell_removal(
        &self,
        target: Option<String>,
        purge: bool,
        approval: Option<&PlanApprovalV1>,
        self_uninstall_profiles: Option<Vec<ShellProfilePreparedFile>>,
    ) -> Result<ShellUninstallReport> {
        let request = ShellUninstallRequest {
            target,
            purge,
            dry_run: approval.is_none(),
        };
        let selected = self.select_shell_removal(&request).await?;
        let prepared = self
            .prepare_shell_removal(selected, &request, self_uninstall_profiles)
            .await?;
        let applied = self
            .apply_shell_removal(prepared, &request, approval)
            .await?;
        Ok(shell_removal_report(applied, request.dry_run))
    }
}
