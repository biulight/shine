//! Approved.

use super::*;

fn ensure_app_preview_file_ownership(plan: &PlanV1) -> Result<()> {
    if plan
        .steps
        .iter()
        .flat_map(|s| &s.diagnostic_codes)
        .any(|code| code == "app_destination_inside_cache")
    {
        bail!(
            "App destination is inside a disposable Shine cache. Change dest to a directory outside the App and Shell caches."
        );
    }
    if plan
        .steps
        .iter()
        .flat_map(|s| &s.diagnostic_codes)
        .any(|code| code == "app_cache_ownership_conflict")
    {
        bail!("App cache changes overlap an App destination, backup or rollback path");
    }
    if plan.steps.iter().any(|step| {
        step.diagnostic_codes
            .iter()
            .any(|code| code == "app_rollback_ownership_conflict")
    }) {
        bail!("App destination overlaps a reserved rollback path");
    }
    if plan.steps.iter().any(|step| {
        step.diagnostic_codes
            .iter()
            .any(|code| code == "app_path_alias_conflict")
    }) {
        bail!("App paths alias the same file or transaction path");
    }
    if plan.steps.iter().any(|step| {
        step.diagnostic_codes
            .iter()
            .any(|code| code == "shell_profile_recovery_required")
    }) {
        bail!("File reserved by an interrupted Shell operation; run 'shine shell recover'");
    }
    if plan.steps.iter().any(|step| {
        step.diagnostic_codes
            .iter()
            .any(|code| code == "app_sys_file_ownership_conflict")
    }) {
        bail!("App and Sys claim overlapping file or transaction paths");
    }
    Ok(())
}

impl<H> CoreRuntime<H>
where
    H: FileSystemHost + PrivilegedFileSystemHost + ProcessHost,
{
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
        ensure_app_preview_file_ownership(&plan)?;
        let rows = self.secret_report_rows(&plan, true)?;
        let mut report = self
            .install_apps_inner(request, Some(&plan), None, observer, interaction)
            .await?;
        for row in &rows {
            report.lifecycle.push(self.secret_report_outcome(row));
        }
        report.files.extend(rows);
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
        ensure_app_preview_file_ownership(&plan)?;
        let rows = self.secret_report_rows(&plan, true)?;
        let mut report = self
            .uninstall_apps(request, &plan, observer, interaction)
            .await?;
        self.reconcile_empty_app_manifest(&plan, &mut report, true)
            .await?;
        for row in &rows {
            report.lifecycle.push(self.secret_report_outcome(row));
        }
        report.files.extend(rows);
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
    ) -> Result<(PreparedAppPlan, Vec<ActionIrV1>)> {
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
            bail!("administrator permission was not granted");
        }
        let prepared_secrets = self
            .prepare_secrets(request, plan, &prepared.installed_categories)
            .await?;
        approval.validate(&self.plan_apps_prepared(request.clone()).await?)?;
        let action_irs = self
            .approved_app_file_action_irs(request, plan, approval)
            .await?;
        // Secret preparation happens before any category destination mutation. Each
        // secret transaction commits independently and retains durable recovery state.
        if prepared_secrets.as_ref().is_some_and(|p| p.has_changes()) {
            let manifest =
                crate::install::AppManifest::load(self.host(), &self.context().shine_dir).await?;
            manifest
                .save(self.host(), &self.context().shine_dir)
                .await?;
        }
        *self
            .secret_changes
            .lock()
            .map_err(|_| anyhow::anyhow!("secret change lock poisoned"))? =
            self.apply_secrets(prepared_secrets)?;
        Ok((prepared, action_irs))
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
        let _lifecycle_guard = self.acquire_app_lifecycle_operation().await?;
        let (PreparedAppPlan { plan, .. }, action_irs) = self
            .prepare_app_actions_and_apply_secrets(&request, approval, interaction)
            .await?;

        let result = self
            .install_apps_with_approved_actions(
                AppLifecycleRequest {
                    target: request.target,
                    dry_run: false,
                    force: request.force,
                },
                &plan,
                approval,
                action_irs,
                observer,
                interaction,
            )
            .await;
        self.check_analysis_command()?;
        result.and_then(|mut report| {
            let rows = self.secret_report_rows(&plan, false)?;
            for row in &rows {
                report.lifecycle.push(self.secret_report_outcome(row));
            }
            report.files.extend(rows);
            Ok(report)
        })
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
        let _lifecycle_guard = self.acquire_app_lifecycle_operation().await?;
        let (PreparedAppPlan { plan, .. }, action_irs) = self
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
                action_irs,
                observer,
                interaction,
            )
            .await;
        self.check_analysis_command()?;
        let mut report = result?;
        self.reconcile_empty_app_manifest(&plan, &mut report, false)
            .await?;
        let rows = self.secret_report_rows(&plan, false)?;
        for row in &rows {
            report.lifecycle.push(self.secret_report_outcome(row));
        }
        report.files.extend(rows);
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
        let _lifecycle_guard = self.acquire_app_lifecycle_operation().await?;
        let (prepared, action_irs) = self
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
                action_irs,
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
            for row in &rows {
                report.lifecycle.push(self.secret_report_outcome(row));
            }
            report.files.extend(rows);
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
        let _lifecycle_guard = self.acquire_app_lifecycle_operation().await?;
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
        let _lifecycle_guard = self.acquire_app_lifecycle_operation().await?;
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
    pub async fn preview_install_shells(
        &self,
        request: ShellLifecycleRequest,
    ) -> Result<ShellLifecycleReport> {
        if !request.dry_run {
            bail!("Shell install mutation requires snapshot-bound approval");
        }
        self.install_shells(request).await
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
        let plan = self
            .plan_shells(ShellPlanRequest {
                operation: LifecycleOperation::Uninstall,
                target: request.target.clone(),
                force: false,
                purge: request.purge,
                input_versions: PlanningInputVersions::default(),
            })
            .await?;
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
        self.uninstall_shells(request).await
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
        let _file_guard = self.acquire_app_lifecycle_operation().await?;
        let _lifecycle_guard = self.acquire_shell_lifecycle_operation().await?;
        approval.validate(&self.plan_shells(request.clone()).await?)?;
        self.install_shells_with_approval(
            ShellLifecycleRequest {
                target: request.target,
                dry_run: false,
                force: request.force,
            },
            approval,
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
        let _file_guard = self.acquire_app_lifecycle_operation().await?;
        let _lifecycle_guard = self.acquire_shell_lifecycle_operation().await?;
        approval.validate(&self.plan_shells(request.clone()).await?)?;
        self.uninstall_shells_with_approval(
            ShellUninstallRequest {
                target: request.target,
                dry_run: false,
                purge: request.purge,
            },
            Some(approval),
        )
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
        let _file_guard = self.acquire_app_lifecycle_operation().await?;
        let _lifecycle_guard = self.acquire_shell_lifecycle_operation().await?;
        approval.validate(&self.plan_shells(request.clone()).await?)?;
        self.upgrade_shells(
            ShellUpgradeRequest {
                category: request.target,
            },
            approval,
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
        self.run_managed_sys(request, interaction, observer).await
    }
}

impl<H> CoreRuntime<H>
where
    H: FileSystemHost + PrivilegedFileSystemHost + SplitDnsHost,
{
    pub async fn run_managed_sys_approved(
        &self,
        request: SysManagedPlanRequest,
        approval: &PlanApprovalV1,
        interaction: &mut impl RuntimeInteraction,
        observer: &mut impl RuntimeObserver,
    ) -> Result<SysManagedReport> {
        let _file_guard = self.acquire_app_lifecycle_operation().await?;
        let _lifecycle_guard = self.acquire_sys_lifecycle_operation().await?;
        let plan = self.plan_managed_sys(request.clone()).await?;
        approval.validate(&plan)?;
        let action = if request.operation == LifecycleOperation::Uninstall {
            SysManagedAction::Remove
        } else {
            SysManagedAction::Apply
        };
        self.run_managed_sys_with_approval(
            SysManagedRequest {
                os_id: request.os_id,
                target: request.target,
                action,
                dry_run: false,
                operation: request.operation,
            },
            interaction,
            observer,
            Some((&plan, approval)),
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
        let _file_guard = self.acquire_app_lifecycle_operation().await?;
        let _lifecycle_guard = self.acquire_sys_lifecycle_operation().await?;
        let _account_guard = self.lock_account_sys_profile().await?;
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
        let force_profile = request.force_profile;
        let report = self
            .run_sys_bootstrap_batch(request, interaction, observer)
            .await?;
        if report.selection.item_ids.is_empty() {
            return Ok((report, None));
        }
        let plan = self
            .plan_sys_bootstrap(SysBootstrapPlanRequest {
                os_id,
                sys_shell,
                force_profile,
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
        let _file_guard = self.acquire_app_lifecycle_operation().await?;
        let _lifecycle_guard = self.acquire_sys_lifecycle_operation().await?;
        let _account_guard = self.lock_account_sys_profile().await?;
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
                force_profile: request.force_profile,
            },
            interaction,
            observer,
        )
        .await
    }
}
