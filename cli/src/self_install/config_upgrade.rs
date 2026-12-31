//! Configuration upgrade orchestration; review, prevalidation and execution retain their order.

mod summary;
use crate::config::{self, Config};
use crate::lifecycle_plan::{self as review, LifecyclePlanRequest as Request};
use crate::{apps, colors, output, shells, sys};
use anyhow::{Context, Result, bail};
use shine_core::lifecycle::LifecycleOperation;
use shine_core::plan::PermissionV1;
use shine_core::runtime::{
    AppPlanRequest, PlanningInputVersions, ShellPlanRequest, SysManagedPlanRequest,
};
use summary::{
    TargetUpgradeSummary, cache_updated, changed_shell_categories, config_upgrade_summary_parts,
};

fn verify_privileges(plans: &[review::ReviewedLifecyclePlan], skip: bool) -> Result<()> {
    anyhow::ensure!(
        !skip
            || plans
                .iter()
                .all(|p| !p.permissions().contains(&PermissionV1::Administrator)),
        "Privilege requirements changed. Retry --skip-admin."
    );
    Ok(())
}

// Sys filters after full ownership checks. Only split an App batch when it actually
// needs elevation. Each category retains its hooks, secrets and stale-resource policy.
async fn without_admin(config: &Config, requests: Vec<Request>) -> Result<(Vec<Request>, usize)> {
    let mut skipped = 0;
    let service = crate::core_runtime::frontend_from_config(config).await?;
    let mut selected = Vec::new();
    let mut queue = std::collections::VecDeque::from(requests);
    while let Some(mut req) = queue.pop_front() {
        if let Request::Sys(r) = &mut req {
            r.skip_admin = true;
        } else if let Request::App(r) = &req {
            let plan = service
                .review(&req.service_request())
                .await
                .map_err(shine_core::frontend::FrontendServiceError::into_source)?
                .plan;
            if plan
                .permissions
                .required
                .contains(&PermissionV1::Administrator)
            {
                review::ensure_preview_ready(&plan)?;
                if let Some(id) = &r.target {
                    skipped += 1;
                    println!(
                        "Skip app/{} (administrator required)",
                        output::escape_controls(id)
                    );
                } else {
                    for id in crate::core_runtime::installed_app_categories(&service)
                        .await?
                        .into_iter()
                        .rev()
                    {
                        queue.push_front(Request::App(AppPlanRequest {
                            target: Some(id),
                            ..r.clone()
                        }));
                    }
                }
                continue;
            }
        }
        selected.push(req);
    }
    Ok((selected, skipped))
}

#[allow(clippy::too_many_arguments)]
pub async fn handle_config_upgrade(
    config: &Config,
    target: Option<&str>,
    verbose: bool,
    prune_stale: bool,
    yes: bool,
    review_keys: bool,
    skip_admin: bool,
) -> Result<()> {
    let (canonical, compatibility) =
        crate::preset_migration::prepare_upgrade_target(config, target).await?;
    crate::preset_migration::print_compatibility(&compatibility);
    if crate::preset_migration::compatibility_required(&compatibility) {
        bail!(
            "{}",
            crate::preset_migration::compatibility_failure_message(&compatibility)
        );
    }
    if let (Some(target), Some(canonical)) = (target, canonical) {
        return handle_config_target_upgrade(
            config,
            target,
            &canonical,
            verbose,
            prune_stale,
            yes,
            review_keys,
            skip_admin,
        )
        .await;
    }
    if verbose {
        println!("{}", colors::bold("Upgrading installed configs"));
        config::print_presets_note(config);
    }

    let mut sep = if verbose {
        output::SectionSeparator::new()
    } else {
        output::SectionSeparator::with_preamble(colors::bold("Upgrading installed configs"))
    };

    let mut requests = upgrade_plan_requests(config, None, prune_stale).await?;
    let mut skipped = 0;
    if skip_admin {
        (requests, skipped) = without_admin(config, requests).await?;
    }
    let reviewed =
        crate::lifecycle_plan::review_upgrade_plans(config, requests, yes, verbose, review_keys)
            .await?;
    verify_privileges(&reviewed, skip_admin)?;
    if review_keys && reviewed.iter().all(|plan| plan.converged_upgrade) {
        println!("{}", colors::dim("Nothing to upgrade."));
        return Ok(());
    }
    let prepared = crate::lifecycle_plan::prepare_upgrade_plans(config, reviewed).await?;

    let profile_changed = if let Some(reviewed) = prepared.profile {
        apply_profile(config, reviewed).await?
    } else {
        false
    };

    let (shell_report, shell_lifecycle) =
        Box::pin(shells::handle_upgrade_installed_with_result_prepared(
            config,
            verbose,
            prepared.shell,
            &mut sep,
        ))
        .await
        .context("Upgrade stopped during Shell")?;
    let shell_changed = shell_lifecycle.summary().changed > 0
        || shell_report.path_changed
        || cache_updated(&shell_lifecycle);
    let mut app = TargetUpgradeSummary::default();
    for prepared_app in prepared.apps {
        let (report, lifecycle) = Box::pin(
            apps::handle_upgrade_installed_with_output_with_result_prepared(
                config,
                prune_stale,
                verbose,
                prepared_app,
                &mut sep,
            ),
        )
        .await
        .context(if shell_changed {
            "Upgrade stopped during App. Shell changes were kept"
        } else {
            "Upgrade stopped during App"
        })?;
        let outcome = TargetUpgradeSummary::from_app(report, &lifecycle);
        app.updated += outcome.updated;
        app.failed += outcome.failed;
        app.maintenance |= outcome.maintenance;
        app.user_modified += outcome.user_modified;
        app.restart_hints.extend(outcome.restart_hints);
    }
    let app_changed = app.updated > 0 || app.maintenance;
    let (_, sys_lifecycle) = Box::pin(sys::handle_upgrade_managed_with_result_prepared(
        config,
        verbose,
        prepared.sys.into_managed(),
        &mut sep,
    ))
    .await
    .context(match (shell_changed, app_changed) {
        (true, true) => "Upgrade stopped during Sys. Shell and App changes were kept",
        (true, false) => "Upgrade stopped during Sys. Shell changes were kept",
        (false, true) => "Upgrade stopped during Sys. App changes were kept",
        (false, false) => "Upgrade stopped during Sys",
    })?;

    let sys_summary = sys::managed_summary(&sys_lifecycle, "upgrade")?;
    let updated = changed_shell_categories(&shell_lifecycle) + app.updated;
    let other_updates =
        usize::from(shell_report.path_changed) + sys_summary.changed + usize::from(profile_changed);
    let maintenance = cache_updated(&shell_lifecycle) || app.maintenance;
    skipped += sys_summary.skipped;
    let user_modified = app.user_modified + sys_summary.preserved + sys_summary.conflicts;
    let fatal_app_failures = app.failed;
    let failed = fatal_app_failures + sys_summary.failed;

    let summary = config_upgrade_summary_parts(
        updated,
        other_updates,
        user_modified,
        shell_report.link_conflicts,
        failed,
    );
    finish_upgrade_output(summary, failed, maintenance, skipped, &sep);
    for hint in &app.restart_hints {
        println!(
            "  {} {}",
            colors::symbol("!"),
            colors::yellow(&output::escape_controls(hint))
        );
    }

    if fatal_app_failures > 0 {
        bail!("{} app configuration item(s) failed", fatal_app_failures);
    }

    if sys_summary.failed > 0 {
        bail!(
            "{} managed system configuration item(s) failed",
            sys_summary.failed
        );
    }

    Ok(())
}

/// The early dispatch path observes the same target scope as execution, without
/// initializing config or entering compatibility migration, trust or apply.
pub(crate) async fn finish_converged_upgrade(
    config: &Config,
    target: Option<&str>,
    prune_stale: bool,
    verbose: bool,
    review_keys: bool,
) -> Result<bool> {
    let (canonical, compatibility) =
        crate::preset_migration::prepare_upgrade_target(config, target).await?;
    if crate::preset_migration::compatibility_required(&compatibility) {
        return Ok(false);
    }
    crate::lifecycle_plan::finish_converged_upgrade(
        config,
        upgrade_plan_requests(config, canonical.as_deref(), prune_stale).await?,
        verbose,
        review_keys,
    )
    .await
}

async fn upgrade_plan_requests(
    config: &Config,
    target: Option<&str>,
    prune_stale: bool,
) -> Result<Vec<crate::lifecycle_plan::LifecyclePlanRequest>> {
    use crate::lifecycle_plan::LifecyclePlanRequest;
    if let Some(target) = target {
        return Ok(vec![
            target_upgrade_request(config, target, prune_stale).await?,
        ]);
    }
    let mut requests = vec![
        LifecyclePlanRequest::shell(
            ShellPlanRequest {
                operation: LifecycleOperation::Upgrade,
                target: None,
                force: false,
                purge: false,
                input_versions: PlanningInputVersions::default(),
            },
            config,
        ),
        LifecyclePlanRequest::app(
            AppPlanRequest {
                operation: LifecycleOperation::Upgrade,
                target: None,
                force: false,
                purge: false,
                prune_stale,
                adopt_json_keys: Default::default(),
                input_versions: PlanningInputVersions::default(),
            },
            config,
        ),
        LifecyclePlanRequest::sys(
            SysManagedPlanRequest {
                skip_admin: false,
                operation: LifecycleOperation::Upgrade,
                os_id: sys::detect_os_id().await?,
                target: None,
                input_versions: PlanningInputVersions::default(),
            },
            config,
        ),
    ];
    let runtime = crate::core_runtime::from_config(config).await?;
    let os_id = sys::detect_os_id().await?;
    sys::warn_removed(&runtime, &os_id);
    if let sys::ProfileStatus::Changed(profile) =
        sys::profile_update(config, &runtime, &os_id).await?
    {
        requests.push(LifecyclePlanRequest::SysInit(profile));
    }
    Ok(requests)
}

async fn apply_profile(
    config: &Config,
    (runtime, reviewed): (
        shine_core::runtime::CoreRuntime<shine_core::runtime::RealHost>,
        review::ReviewedLifecyclePlan,
    ),
) -> Result<bool> {
    let shine_core::frontend::OperationDetails::SysInit(result) =
        sys::execute_sys_review(config, runtime, reviewed).await?
    else {
        unreachable!()
    };
    let changed = result.status == shine_core::runtime::SysItemStatus::Updated;
    if changed {
        println!("Updated Sys Shell integration.");
    }
    Ok(changed)
}

async fn target_upgrade_request(
    config: &Config,
    target: &str,
    prune_stale: bool,
) -> Result<crate::lifecycle_plan::LifecyclePlanRequest> {
    use crate::lifecycle_plan::LifecyclePlanRequest;
    use crate::shim::{PresetKind, resolve_preset_kind};
    if target.trim().is_empty() {
        bail!("upgrade target must not be empty");
    }
    if let Some(item) = target.strip_prefix("sys/") {
        if item.is_empty() || item.contains('/') {
            bail!("invalid system target `{target}`; expected sys/<item>");
        }
        if prune_stale {
            bail!("`--prune-stale` applies only to app targets");
        }
        return Ok(LifecyclePlanRequest::sys(
            SysManagedPlanRequest {
                skip_admin: false,
                operation: LifecycleOperation::Upgrade,
                os_id: sys::detect_os_id().await?,
                target: Some(item.to_string()),
                input_versions: PlanningInputVersions::default(),
            },
            config,
        ));
    }
    let normalized = if let Some(rest) = target.strip_prefix("app/") {
        format!("app/{}", rest.split('/').next().unwrap_or_default())
    } else if let Some(rest) = target.strip_prefix("shell/") {
        format!("shell/{}", rest.split('/').next().unwrap_or_default())
    } else {
        target.to_string()
    };
    let (kind, category) = resolve_preset_kind(config, &normalized).await?;
    Ok(match kind {
        PresetKind::App => LifecyclePlanRequest::app(
            AppPlanRequest {
                operation: LifecycleOperation::Upgrade,
                target: Some(category),
                force: false,
                purge: false,
                prune_stale,
                adopt_json_keys: Default::default(),
                input_versions: PlanningInputVersions::default(),
            },
            config,
        ),
        PresetKind::Shell => {
            if prune_stale {
                bail!("`--prune-stale` applies only to app targets");
            }
            LifecyclePlanRequest::shell(
                ShellPlanRequest {
                    operation: LifecycleOperation::Upgrade,
                    target: Some(category),
                    force: false,
                    purge: false,
                    input_versions: PlanningInputVersions::default(),
                },
                config,
            )
        }
    })
}

#[allow(clippy::too_many_arguments)]
async fn handle_config_target_upgrade(
    config: &Config,
    target: &str,
    canonical: &str,
    verbose: bool,
    prune_stale: bool,
    yes: bool,
    review_keys: bool,
    skip_admin: bool,
) -> Result<()> {
    if target.trim().is_empty() {
        bail!("upgrade target must not be empty");
    }
    let mut sep = if verbose {
        println!(
            "{}",
            colors::bold(&format!("Upgrading {}", output::escape_controls(target)))
        );
        config::print_presets_note(config);
        output::SectionSeparator::new()
    } else {
        output::SectionSeparator::with_preamble(colors::bold(&format!(
            "Upgrading {}",
            output::escape_controls(target)
        )))
    };

    let request = target_upgrade_request(config, canonical, prune_stale).await?;
    if review_keys && !matches!(request, Request::App(_)) {
        bail!("--review-keys applies only to App settings");
    }
    let mut requests = vec![request];
    let mut skipped = 0;
    if skip_admin {
        (requests, skipped) = without_admin(config, requests).await?;
    }
    let Some(request) = requests.pop() else {
        return Ok(());
    };
    let TargetUpgradeSummary {
        updated,
        other_updates,
        maintenance,
        user_modified,
        link_conflicts,
        failed,
        restart_hints,
    } = match request {
        request @ (Request::Sys(_) | Request::App(_)) => {
            let mut plans =
                review::review_upgrade_plans(config, [request], yes, verbose, review_keys).await?;
            verify_privileges(&plans, skip_admin)?;
            let plan = plans.remove(0);
            if matches!(plan.request(), Request::Sys(_)) {
                let prepared = review::PreparedSysManaged::prepare(config, plan).await?;
                let (_, lifecycle) = sys::handle_upgrade_managed_with_result_prepared(
                    config, verbose, prepared, &mut sep,
                )
                .await?;
                let sys = sys::managed_summary(&lifecycle, "upgrade")?;
                skipped += sys.skipped;
                TargetUpgradeSummary::from_sys(sys)
            } else {
                let prepared = review::PreparedAppUpgrade::prepare(config, plan).await?;
                let (report, lifecycle) =
                    apps::handle_upgrade_installed_with_output_with_result_prepared(
                        config,
                        prune_stale,
                        verbose,
                        prepared,
                        &mut sep,
                    )
                    .await?;
                TargetUpgradeSummary::from_app(report, &lifecycle)
            }
        }
        crate::lifecycle_plan::LifecyclePlanRequest::Shell(request) => {
            let (report, lifecycle) = Box::pin(
                shells::handle_upgrade_installed_target_with_result_approved(
                    config,
                    request.target.as_deref(),
                    verbose,
                    yes,
                    &mut sep,
                ),
            )
            .await?;
            TargetUpgradeSummary::from_shell(&report, &lifecycle)
        }
        _ => unreachable!("target upgrade request is App, Shell or managed Sys"),
    };

    let summary = config_upgrade_summary_parts(
        updated,
        other_updates,
        user_modified,
        link_conflicts,
        failed,
    );
    finish_upgrade_output(summary, failed, maintenance, skipped, &sep);
    for hint in restart_hints {
        println!(
            "  {} {}",
            colors::symbol("!"),
            colors::yellow(&output::escape_controls(&hint))
        );
    }
    if failed > 0 {
        bail!("{failed} managed configuration item(s) failed");
    }
    Ok(())
}

fn finish_upgrade_output(
    mut summary: Vec<String>,
    failed: usize,
    maintenance: bool,
    skipped: usize,
    sep: &output::SectionSeparator,
) {
    if skipped > 0 {
        summary.push(format!("{skipped} skipped"));
    }
    if summary.is_empty() && maintenance {
        summary.push("preset cache updated".into());
    }
    if summary.is_empty() && !sep.has_printed() {
        println!("{}", colors::dim("Nothing to upgrade."));
    } else {
        output::footer(
            if failed > 0 {
                "Upgrade incomplete"
            } else {
                "Done"
            },
            &summary,
        );
    }
}
