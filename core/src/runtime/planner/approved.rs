//! Approved.

use super::*;
use crate::runtime::app::{AppActions, ApprovedAppInstall};

/// Carries the original plan so frontends can explain a rejected preview
/// using the same diagnostics as an approval request.
#[derive(Debug)]
pub struct BlockedAppPreview(pub Box<PlanV1>);

impl std::fmt::Display for BlockedAppPreview {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "App preview is blocked")?;
        for step in self
            .0
            .steps
            .iter()
            .filter(|s| s.action == PlanActionV1::Blocked)
        {
            write!(f, " ({})", step.diagnostic_codes.join(", "))?;
        }
        Ok(())
    }
}

impl std::error::Error for BlockedAppPreview {}

fn app_preview_plan(plan: PlanV1) -> Result<PlanV1> {
    // Dry runs skip hooks and use generator fallbacks without executing code.
    // Only a trust-only execution blocker is irrelevant to that read-only path.
    if plan.steps.iter().any(|step| {
        step.action == PlanActionV1::Blocked
            && step.diagnostic_codes != ["app_external_code_not_allowed"]
    }) {
        return Err(BlockedAppPreview(Box::new(plan)).into());
    }
    Ok(plan)
}

impl<H> CoreRuntime<H>
where
    H: FileSystemHost + PrivilegedFileSystemHost + ProcessHost,
{
    pub(in crate::runtime) async fn reviewed_app_bytes(
        &self,
        approved: &ApprovedAppInstall<'_>,
        source: &str,
        path: &Path,
    ) -> Result<Option<(Vec<u8>, Option<u32>)>> {
        let metadata = self.copy_destination_metadata(path).await?;
        let bytes = read_optional(self.host(), path).await?;
        let observed = match (&metadata, &bytes) {
            (Some(meta), Some(bytes)) => {
                path_observation(meta.kind, meta.unix_mode, &sha256_hex(bytes))
            }
            (None, None) => "missing".into(),
            _ => bail!("App destination changed during installation"),
        };
        if approved.reviewed_targets.get(source).map(Vec::as_slice) != Some(observed.as_bytes()) {
            bail!("App destination changed after Plan approval");
        }
        Ok(bytes
            .zip(metadata)
            .map(|(bytes, meta)| (bytes, meta.unix_mode)))
    }

    fn append_secret_rows(
        &self,
        rows: Vec<crate::runtime::AppFileLifecycleReport>,
        single: &BTreeSet<PathBuf>,
        files: &mut Vec<crate::runtime::AppFileLifecycleReport>,
        lifecycle: &mut crate::lifecycle::LifecycleResultV1,
    ) {
        for row in rows {
            lifecycle.push(self.secret_report_outcome(&row, single));
            files.push(row);
        }
    }

    pub async fn preview_install_apps(
        &self,
        request: AppLifecycleRequest,
        observer: &mut impl RuntimeObserver,
        interaction: &mut impl RuntimeInteraction,
    ) -> Result<AppLifecycleReport> {
        if !request.dry_run {
            bail!("App install mutation requires snapshot-bound approval");
        }
        let plan = self
            .plan_apps(AppPlanRequest {
                operation: LifecycleOperation::Install,
                target: request.target.clone(),
                force: request.force,
                purge: false,
                prune_stale: false,
                adopt_json_keys: Default::default(),
                input_versions: PlanningInputVersions::default(),
            })
            .await?;
        let plan = app_preview_plan(plan)?;
        let rows = self.secret_report_rows(&plan, true)?;
        let mut report = self
            .install_apps_inner(
                request,
                Some(&plan),
                None,
                BTreeSet::new(),
                observer,
                interaction,
            )
            .await?;
        self.append_secret_rows(
            rows,
            &BTreeSet::new(),
            &mut report.files,
            &mut report.lifecycle,
        );
        Ok(report)
    }
}

impl<H> CoreRuntime<H>
where
    H: FileSystemHost + PrivilegedFileSystemHost + ProcessHost,
{
    pub async fn preview_uninstall_apps(
        &self,
        request: AppUninstallLifecycleRequest,
        observer: &mut impl RuntimeObserver,
        interaction: &mut impl RuntimeInteraction,
    ) -> Result<AppLifecycleReport> {
        if !request.dry_run {
            bail!("App uninstall mutation requires snapshot-bound approval");
        }
        let plan = self
            .plan_apps(AppPlanRequest {
                operation: LifecycleOperation::Uninstall,
                target: request.target.clone(),
                force: request.force,
                purge: request.purge,
                prune_stale: false,
                adopt_json_keys: Default::default(),
                input_versions: PlanningInputVersions::default(),
            })
            .await?;
        let plan = app_preview_plan(plan)?;
        let rows = self.secret_report_rows(&plan, true)?;
        let mut report = self
            .uninstall_apps(request, &plan, observer, interaction)
            .await?;
        self.reconcile_empty_app_manifest(&plan, &mut report, true)
            .await?;
        self.append_secret_rows(
            rows,
            &BTreeSet::new(),
            &mut report.files,
            &mut report.lifecycle,
        );
        Ok(report)
    }
}

impl<H> CoreRuntime<H>
where
    H: FileSystemHost + PrivilegedFileSystemHost + ProcessHost,
{
    // The caller holds the App lifecycle lock through the subsequent file actions and receipts.
    async fn prepare_app_actions_and_apply_secrets(
        &self,
        request: &AppPlanRequest,
        approval: &PlanApprovalV1,
        interaction: &mut impl RuntimeInteraction,
    ) -> Result<(PreparedAppPlan, AppActions, BTreeSet<PathBuf>)> {
        self.verify_configuration().await?;
        let prepared = self.plan_apps_with_scope(request.clone()).await?;
        let plan = &prepared.plan;
        approval.validate(plan)?;
        if request.operation == LifecycleOperation::Upgrade
            && let Some(target) = &request.target
            && !prepared.installed_categories.contains(target)
        {
            bail!("app preset is not installed: {target}");
        }
        if plan.steps.iter().any(|s| {
            s.resource
                .as_deref()
                .is_some_and(|r| r.starts_with("secret:"))
                && matches!(
                    s.action,
                    PlanActionV1::Create | PlanActionV1::Update | PlanActionV1::Remove
                )
        }) && plan
            .permissions
            .required
            .contains(&PermissionV1::Administrator)
            && !self.context().running_as_admin
            && !interaction.authorize_admin(1).await?
        {
            bail!(crate::runtime::AdminAuthorizationDenied);
        }
        let prepared_secrets = self
            .prepare_secrets(request, plan, &prepared.installed_categories)
            .await?;
        self.verify_configuration().await?;
        approval.validate(&self.plan_apps_prepared(request.clone()).await?)?;
        let files = self
            .approved_app_file_action_irs(request, plan, approval)
            .await?;
        // Secret preparation happens before any category destination mutation. Each
        // secret transaction commits independently and retains durable recovery state.
        if prepared_secrets.as_ref().is_some_and(|p| p.has_changes()) {
            let manifest = self.inspect_app_manifest().await?;
            manifest.save(&self.io(), &self.context().shine_dir).await?;
        }
        let mut changed = BTreeSet::new();
        let single = match self.apply_secrets(prepared_secrets, &mut changed).await {
            Ok(single) => single,
            Err(error) if request.operation == LifecycleOperation::Upgrade => {
                return Err(self
                    .upgrade_failure(error, &prepared, &changed, &BTreeSet::new())
                    .await);
            }
            Err(error) => {
                let error = if request.operation == LifecycleOperation::Install {
                    Self::app_partial_failure(error, plan, &changed, &BTreeSet::new())
                } else {
                    error
                };
                return Err(self.app_recovery_hint(error).await);
            }
        };
        Ok((prepared, AppActions { files, changed }, single))
    }

    pub async fn install_apps_approved(
        &self,
        request: AppPlanRequest,
        approval: &PlanApprovalV1,
        observer: &mut impl RuntimeObserver,
        interaction: &mut impl RuntimeInteraction,
    ) -> Result<AppLifecycleReport> {
        if request.operation != LifecycleOperation::Install {
            bail!("approved App install requires an install Plan");
        }
        let _lifecycle_guard = self.acquire_reviewed_operation(approval).await?;
        let (
            PreparedAppPlan {
                plan,
                reviewed_targets,
                ..
            },
            actions,
            single,
        ) = self
            .prepare_app_actions_and_apply_secrets(&request, approval, interaction)
            .await?;

        let result = self
            .install_apps_inner(
                AppLifecycleRequest {
                    target: request.target,
                    dry_run: false,
                    force: request.force,
                },
                Some(&plan),
                Some(ApprovedAppInstall {
                    replace_managed: request.force,
                    reviewed_targets: &reviewed_targets,
                    plan: &plan,
                    approval,
                    action_irs: actions.files,
                }),
                actions.changed,
                observer,
                interaction,
            )
            .await;
        self.check_analysis_command()?;
        let mut report = match result {
            Ok(report) => report,
            Err(error) => return Err(self.app_recovery_hint(error).await),
        };
        let rows = self.secret_report_rows(&plan, false)?;
        self.append_secret_rows(rows, &single, &mut report.files, &mut report.lifecycle);
        Ok(report)
    }
}

impl<H> CoreRuntime<H>
where
    H: FileSystemHost + PrivilegedFileSystemHost + ProcessHost,
{
    pub async fn uninstall_apps_approved(
        &self,
        request: AppPlanRequest,
        approval: &PlanApprovalV1,
        observer: &mut impl RuntimeObserver,
        interaction: &mut impl RuntimeInteraction,
    ) -> Result<AppLifecycleReport> {
        if request.operation != LifecycleOperation::Uninstall {
            bail!("approved App uninstall requires an uninstall Plan");
        }
        let _lifecycle_guard = self.acquire_reviewed_operation(approval).await?;
        let (PreparedAppPlan { plan, .. }, actions, single) = self
            .prepare_app_actions_and_apply_secrets(&request, approval, interaction)
            .await?;

        let result = self
            .uninstall_apps_with_approved_actions(
                AppUninstallLifecycleRequest {
                    target: request.target,
                    dry_run: false,
                    force: request.force,
                    purge: request.purge,
                },
                &plan,
                approval,
                actions.files,
                observer,
                interaction,
            )
            .await;
        self.check_analysis_command()?;
        let mut report = result?;
        self.reconcile_empty_app_manifest(&plan, &mut report, false)
            .await?;
        let rows = self.secret_report_rows(&plan, false)?;
        self.append_secret_rows(rows, &single, &mut report.files, &mut report.lifecycle);
        Ok(report)
    }
}

impl<H> CoreRuntime<H>
where
    H: FileSystemHost + PrivilegedFileSystemHost + ProcessHost,
{
    pub async fn upgrade_apps_approved(
        &self,
        request: AppPlanRequest,
        approval: &PlanApprovalV1,
        options: AppApprovedUpgradeOptions,
        observer: &mut impl RuntimeObserver,
        interaction: &mut impl RuntimeInteraction,
    ) -> Result<AppUpgradeLifecycleReport> {
        if request.operation != LifecycleOperation::Upgrade {
            bail!("approved App upgrade requires an upgrade Plan");
        }
        let _lifecycle_guard = self.acquire_reviewed_operation(approval).await?;
        let (prepared, actions, single) = self
            .prepare_app_actions_and_apply_secrets(&request, approval, interaction)
            .await?;

        let result = self
            .upgrade_apps(
                AppUpgradeRequest {
                    category: request.target,
                    prune_stale: request.prune_stale,
                    prompt_stale: false,
                    show_hook_success: options.show_hook_success,
                },
                &prepared,
                approval,
                actions,
                observer,
                interaction,
            )
            .await;
        self.check_analysis_command()?;
        result.and_then(|mut report| {
            let rows = self.secret_report_rows(&prepared.plan, false)?;
            report.user_modified += rows
                .iter()
                .filter(|r| r.action == crate::runtime::AppFileAction::UserModified)
                .count();
            report.skipped += rows
                .iter()
                .filter(|r| r.action == crate::runtime::AppFileAction::Unchanged)
                .count();
            self.append_secret_rows(rows, &single, &mut report.files, &mut report.lifecycle);
            Ok(report)
        })
    }
}

impl<H> CoreRuntime<H>
where
    H: FileSystemHost + PrivilegedFileSystemHost + ProcessHost,
{
    pub async fn refresh_app_generators_approved(
        &self,
        request: AppRefreshPlanRequest,
        approval: &PlanApprovalV1,
        observer: &mut impl RuntimeObserver,
        interaction: &mut impl RuntimeInteraction,
    ) -> Result<AppLifecycleReport> {
        let _lifecycle_guard = self.acquire_reviewed_operation(approval).await?;
        self.verify_configuration().await?;
        approval.validate(&self.plan_app_refresh_prepared(request.clone()).await?)?;
        let result = self
            .refresh_app_generators(
                AppRefreshRequest {
                    category: request.category,
                    file: request.file,
                    force: request.force,
                },
                observer,
                interaction,
            )
            .await;
        self.check_analysis_command()?;
        result
    }
}

impl<H> CoreRuntime<H>
where
    H: FileSystemHost + PrivilegedFileSystemHost + ProcessHost,
{
    pub async fn run_app_artifact_approved(
        &self,
        request: AppArtifactPlanRequest,
        approval: &PlanApprovalV1,
        observer: &mut impl RuntimeObserver,
    ) -> Result<crate::lifecycle::LifecycleOutcomeV1> {
        let _lifecycle_guard = self.acquire_reviewed_operation(approval).await?;
        self.verify_configuration().await?;
        approval.validate(&self.plan_app_artifact_prepared(request.clone()).await?)?;
        let category = self
            .app_categories(Some(&request.category))?
            .into_iter()
            .next()
            .with_context(|| format!("app preset category not found: {}", request.category))?;
        let artifact = category.artifact.with_context(|| {
            format!(
                "app '{}' does not define an artifact script",
                request.category
            )
        })?;
        let result = self
            .run_app_artifact(
                AppArtifactRequest {
                    category: request.category,
                    artifact,
                    action: request.action,
                    implicit: false,
                    dry_run: false,
                },
                observer,
            )
            .await;
        self.check_analysis_command()?;
        result
    }
}

impl<H: FileSystemHost + PrivilegedFileSystemHost> CoreRuntime<H> {
    pub async fn preview_uninstall_shells(
        &self,
        request: ShellUninstallRequest,
    ) -> Result<ShellUninstallReport> {
        if !request.dry_run {
            bail!("Shell uninstall mutation requires snapshot-bound approval");
        }
        let plan_request = ShellPlanRequest {
            operation: LifecycleOperation::Uninstall,
            target: request.target.clone(),
            force: false,
            purge: request.purge,
            input_versions: PlanningInputVersions::default(),
        };
        let shell_plan::PreparedShellPlan { plan, profiles, .. } =
            self.prepare_shell_plan(&plan_request).await?;
        if !plan.is_ready() {
            let mut reasons = Vec::new();
            for step in plan
                .steps
                .iter()
                .filter(|step| step.action == PlanActionV1::Blocked)
            {
                if step
                    .diagnostic_codes
                    .iter()
                    .any(|code| code == "shell_recovery_required")
                {
                    bail!(
                        "An interrupted Shell operation requires 'shine shell recover' before uninstall"
                    );
                }
                reasons.push(format!(
                    "{}: {}",
                    step.resource.as_deref().unwrap_or(&step.target),
                    step.diagnostic_codes.join(", ")
                ));
            }
            reasons.extend(plan.permissions.uncomputable_codes.iter().cloned());
            bail!("Shell uninstall preview is blocked: {}", reasons.join(", "));
        }
        self.reconcile_shell_removal(request.target, request.purge, None, profiles)
            .await
    }
}

impl<H: FileSystemHost + PrivilegedFileSystemHost> CoreRuntime<H> {
    pub async fn install_shells_approved(
        &self,
        request: ShellPlanRequest,
        approval: &PlanApprovalV1,
    ) -> Result<ShellLifecycleReport> {
        if request.operation != LifecycleOperation::Install {
            bail!("approved Shell install requires an install Plan");
        }
        let _file_guard = self.acquire_reviewed_operation(approval).await?;
        let _lifecycle_guard = self.acquire_shell_lifecycle_operation().await?;
        self.verify_configuration().await?;
        let mut prepared = self.prepare_shell_plan(&request).await?;
        approval.validate(&prepared.plan)?;
        self.reconcile_shell_deployment(
            ShellLifecycleRequest {
                target: request.target,
                dry_run: false,
                force: request.force,
            },
            LifecycleOperation::Install,
            approval,
            &mut prepared.deployment_inputs,
        )
        .await
    }
}

impl<H: FileSystemHost + PrivilegedFileSystemHost> CoreRuntime<H> {
    pub async fn uninstall_shells_approved(
        &self,
        request: ShellPlanRequest,
        approval: &PlanApprovalV1,
    ) -> Result<ShellUninstallReport> {
        if request.operation != LifecycleOperation::Uninstall {
            bail!("approved Shell uninstall requires an uninstall Plan");
        }
        let _file_guard = self.acquire_reviewed_operation(approval).await?;
        let _lifecycle_guard = self.acquire_shell_lifecycle_operation().await?;
        // Serialize publication of new copies through the entire approved Shell removal.
        // Self-install can take the privileged operation lock after its receipt lock.
        let _install_guard = if self.context().self_uninstall_shell_profiles {
            anyhow::ensure!(
                request.target.is_none() && self.self_uninstall_check.is_some(),
                "self uninstall requires a reviewed installation inventory"
            );
            Some(
                self.io()
                    .acquire_operation_lock(&self.context().shine_dir.join("self-install.lock"))
                    .await?,
            )
        } else {
            None
        };
        self.verify_configuration().await?;
        let shell_plan::PreparedShellPlan { plan, profiles, .. } =
            self.prepare_shell_plan(&request).await?;
        approval.validate(&plan)?;
        self.reconcile_shell_removal(request.target, request.purge, Some(approval), profiles)
            .await
    }
}

impl<H: FileSystemHost + PrivilegedFileSystemHost> CoreRuntime<H> {
    pub async fn upgrade_shells_approved(
        &self,
        request: ShellPlanRequest,
        approval: &PlanApprovalV1,
    ) -> Result<ShellUpgradeLifecycleReport> {
        if request.operation != LifecycleOperation::Upgrade {
            bail!("approved Shell upgrade requires an upgrade Plan");
        }
        let _file_guard = self.acquire_reviewed_operation(approval).await?;
        let _lifecycle_guard = self.acquire_shell_lifecycle_operation().await?;
        self.verify_configuration().await?;
        let mut prepared = self.prepare_shell_plan(&request).await?;
        approval.validate(&prepared.plan)?;
        self.upgrade_shells(
            ShellUpgradeRequest {
                category: request.target,
            },
            approval,
            &mut prepared.deployment_inputs,
        )
        .await
    }
}

impl<H> CoreRuntime<H>
where
    H: FileSystemHost + PrivilegedFileSystemHost + SplitDnsHost,
{
    pub async fn preview_managed_sys(
        &self,
        request: SysManagedRequest,
        interaction: &mut impl RuntimeInteraction,
        observer: &mut impl RuntimeObserver,
    ) -> Result<SysManagedReport> {
        if !request.dry_run {
            bail!("managed Sys mutation requires snapshot-bound approval");
        }
        let mut files = ReviewedSysFiles::default();
        let plan = if request.action == SysManagedAction::Remove {
            let plan = self
                .plan_managed_sys_with_files(
                    SysManagedPlanRequest {
                        skip_admin: false,
                        operation: LifecycleOperation::Uninstall,
                        os_id: request.os_id.clone(),
                        target: request.target.clone(),
                        input_versions: Default::default(),
                    },
                    &mut files,
                )
                .await?;
            if !plan.is_ready() {
                for code in plan.steps.iter().flat_map(|s| &s.diagnostic_codes) {
                    match code.as_str() {
                        "sys_backup_requires_target" => {
                            bail!(crate::runtime::ManagedFileReceipt::BACKUP_REQUIRES_TARGET)
                        }
                        "sys_recovery_required" => bail!(
                            "An interrupted Sys operation requires shine sys recover before removal."
                        ),
                        _ => {}
                    }
                }
                bail!(
                    "Managed Sys removal blocked. Check resource ownership and installation records."
                );
            }
            Some(plan)
        } else {
            None
        };
        self.run_managed_sys(request, interaction, observer, plan.as_ref(), None, &files)
            .await
    }

    pub async fn run_managed_sys_approved(
        &self,
        request: SysManagedPlanRequest,
        approval: &PlanApprovalV1,
        interaction: &mut impl RuntimeInteraction,
        observer: &mut impl RuntimeObserver,
    ) -> Result<SysManagedReport> {
        let _file_guard = self.acquire_reviewed_operation(approval).await?;
        let _lifecycle_guard = self.acquire_sys_lifecycle_operation().await?;
        self.verify_configuration().await?;
        let mut files = ReviewedSysFiles::default();
        let plan = self
            .plan_managed_sys_with_files(request.clone(), &mut files)
            .await?;
        approval.validate(&plan)?;
        let action = if request.operation == LifecycleOperation::Uninstall {
            SysManagedAction::Remove
        } else {
            SysManagedAction::Apply
        };
        self.run_managed_sys(
            SysManagedRequest {
                os_id: request.os_id,
                target: request.target,
                action,
                dry_run: false,
                operation: request.operation,
            },
            interaction,
            observer,
            Some(&plan),
            Some(approval),
            &files,
        )
        .await
    }
}

impl<H> CoreRuntime<H>
where
    H: FileSystemHost + PrivilegedFileSystemHost + SplitDnsHost + ProcessHost,
{
    pub async fn preview_sys_profile(
        &self,
        request: SysProfileStateRequest,
    ) -> Result<SysProfileStateReport> {
        if !request.dry_run {
            bail!("Sys profile mutation requires snapshot-bound approval");
        }
        let plan = self
            .plan_sys_profile(SysProfilePlanRequest {
                os_id: request.os_id,
                item_id: request.item_id,
                enabled: request.enabled,
            })
            .await?;
        if !plan.is_ready() {
            let reasons = plan
                .steps
                .iter()
                .filter(|s| s.action == PlanActionV1::Blocked)
                .flat_map(|s| &s.diagnostic_codes)
                .chain(&plan.permissions.uncomputable_codes)
                .cloned()
                .collect::<Vec<_>>();
            bail!("Sys profile Plan is blocked: {reasons:?}");
        }
        Ok(SysProfileStateReport { outcome: None })
    }
}

impl<H> CoreRuntime<H>
where
    H: FileSystemHost + PrivilegedFileSystemHost + SplitDnsHost + ProcessHost,
{
    pub async fn set_sys_profile_approved(
        &self,
        request: SysProfilePlanRequest,
        approval: &PlanApprovalV1,
    ) -> Result<SysProfileStateReport> {
        let _file_guard = self.acquire_reviewed_operation(approval).await?;
        let _lifecycle_guard = self.acquire_sys_lifecycle_operation().await?;
        let _account_guard = if request.enabled || self.owns_sys_profile(&request.os_id).await? {
            Some(self.lock_account_sys_profile().await?)
        } else {
            None
        };
        self.verify_configuration().await?;
        let plan = self.plan_sys_profile(request.clone()).await?;
        approval.validate(&plan)?;
        self.set_sys_profile_state_with_approval(request, &plan, approval)
            .await
    }
}

impl<H> CoreRuntime<H>
where
    H: FileSystemHost + PrivilegedFileSystemHost + SplitDnsHost + ProcessHost,
{
    pub async fn preview_sys_bootstrap(
        &self,
        request: SysBootstrapBatchRequest,
        interaction: &mut impl RuntimeInteraction,
        observer: &mut impl RuntimeObserver,
    ) -> Result<SysBootstrapBatchReport> {
        let (report, plan) = self
            .review_sys_bootstrap_preview(
                request,
                PlanningInputVersions::default(),
                interaction,
                observer,
            )
            .await?;
        if let Some(plan) = plan
            && !plan.is_ready()
        {
            let reasons = plan
                .steps
                .iter()
                .filter(|s| s.action == PlanActionV1::Blocked)
                .flat_map(|s| &s.diagnostic_codes)
                .chain(&plan.permissions.uncomputable_codes)
                .collect::<Vec<_>>();
            bail!("Sys bootstrap Plan is blocked: {reasons:?}");
        }
        Ok(report)
    }

    /// Resolve the selection once so a frontend can display the commands and any plan blockers.
    pub async fn review_sys_bootstrap_preview(
        &self,
        request: SysBootstrapBatchRequest,
        input_versions: PlanningInputVersions,
        interaction: &mut impl RuntimeInteraction,
        observer: &mut impl RuntimeObserver,
    ) -> Result<(SysBootstrapBatchReport, Option<PlanV1>)> {
        if !request.dry_run {
            bail!("Sys bootstrap mutation requires snapshot-bound approval");
        }
        let os_id = request.os_id.clone();
        let sys_shell = request.sys_shell.clone();
        let report = self
            .run_sys_bootstrap_batch(request, &Default::default(), interaction, observer)
            .await?;
        if report.selection.item_ids.is_empty() {
            return Ok((report, None));
        }
        let plan = self
            .plan_sys_bootstrap(SysBootstrapPlanRequest {
                os_id,
                sys_shell,
                item_ids: report.selection.item_ids.clone(),
                input_versions,
            })
            .await?;
        Ok((report, Some(plan)))
    }
}

impl<H> CoreRuntime<H>
where
    H: FileSystemHost + PrivilegedFileSystemHost + SplitDnsHost + ProcessHost,
{
    pub async fn run_sys_bootstrap_approved(
        &self,
        request: SysBootstrapPlanRequest,
        approval: &PlanApprovalV1,
        interaction: &mut impl RuntimeInteraction,
        observer: &mut impl RuntimeObserver,
    ) -> Result<SysBootstrapBatchReport> {
        let _file_guard = self.acquire_reviewed_operation(approval).await?;
        let _lifecycle_guard = self.acquire_sys_lifecycle_operation().await?;
        let loaded = self.load_sys_preset(&request.os_id).await?;
        let _account_guard = if loaded
            .manifest
            .items
            .iter()
            .any(|i| request.item_ids.contains(&i.id) && i.integrates_with(&request.sys_shell))
        {
            Some(self.lock_account_sys_profile().await?)
        } else {
            None
        };
        self.verify_configuration().await?;
        approval.validate(&self.plan_sys_bootstrap(request.clone()).await?)?;
        // Empty exact IDs mean no work. The batch selector interprets an empty
        // request as implicit profile selection, which must never happen after review.
        if request.item_ids.is_empty() {
            return Ok(SysBootstrapBatchReport {
                loaded: self.load_sys_preset(&request.os_id).await?,
                selection: crate::runtime::ResolvedSelection {
                    item_ids: Vec::new(),
                    source: crate::runtime::SelectionSource::Items,
                },
                previews: Vec::new(),
                outcomes: Vec::new(),
            });
        }
        self.run_sys_bootstrap_batch(
            SysBootstrapBatchRequest {
                os_id: request.os_id,
                requested: request.item_ids,
                preset: None,
                interactive: false,
                sys_shell: request.sys_shell,
                dry_run: false,
            },
            &approval.approved_permissions,
            interaction,
            observer,
        )
        .await
    }
}
