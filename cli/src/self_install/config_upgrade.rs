//! Configuration upgrade orchestration; review, prevalidation and execution retain their order.

mod summary;
use crate::config::{self, Config};
use crate::{apps, colors, output, shells, sys};
use anyhow::{Context, Result, bail};
use shine_core::lifecycle::LifecycleOperation;
use shine_core::runtime::{
    AppPlanRequest, PlanningInputVersions, ShellPlanRequest, SysManagedPlanRequest,
};
use summary::{
    TargetUpgradeSummary, app_upgrade_failure_count, cache_updated, changed_app_categories,
    changed_shell_categories, config_upgrade_summary_parts, preserved_app_resources,
};

pub async fn handle_config_upgrade(
    config: &Config,
    target: Option<&str>,
    verbose: bool,
    prune_stale: bool,
    yes: bool,
    review_keys: bool,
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

    let reviewed = crate::lifecycle_plan::review_upgrade_plans(
        config,
        upgrade_plan_requests(config, None, prune_stale).await?,
        yes,
        verbose,
        review_keys,
    )
    .await?;
    if review_keys && reviewed.iter().all(|plan| plan.converged_upgrade) {
        println!("{}", colors::dim("Nothing to upgrade."));
        return Ok(());
    }
    let prepared = crate::lifecycle_plan::prepare_upgrade_plans(config, reviewed).await?;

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
    let (app_report, app_lifecycle) = Box::pin(
        apps::handle_upgrade_installed_with_output_with_result_prepared(
            config,
            prune_stale,
            verbose,
            prepared.app,
            &mut sep,
        ),
    )
    .await
    .context(if shell_changed {
        "Upgrade stopped during App. Shell changes were kept"
    } else {
        "Upgrade stopped during App"
    })?;
    let app_changed = app_lifecycle.summary().changed > 0 || cache_updated(&app_lifecycle);
    let (sys_report, sys_lifecycle) = Box::pin(sys::handle_upgrade_managed_with_result_prepared(
        config,
        verbose,
        prepared.sys,
        &mut sep,
    ))
    .await
    .context(match (shell_changed, app_changed) {
        (true, true) => "Upgrade stopped during Sys. Shell and App changes were kept",
        (true, false) => "Upgrade stopped during Sys. Shell changes were kept",
        (false, true) => "Upgrade stopped during Sys. App changes were kept",
        (false, false) => "Upgrade stopped during Sys",
    })?;

    let updated =
        changed_shell_categories(&shell_lifecycle) + changed_app_categories(&app_lifecycle);
    let other_updates = usize::from(shell_report.path_changed) + sys_report.updated;
    let maintenance = cache_updated(&shell_lifecycle) || cache_updated(&app_lifecycle);
    let sys_summary = sys_lifecycle.summary();
    let user_modified =
        preserved_app_resources(&app_lifecycle) + sys_summary.preserved + sys_summary.conflicts;
    let fatal_app_failures = app_upgrade_failure_count(&app_report);
    let failed = fatal_app_failures + sys_report.failed;

    let summary = config_upgrade_summary_parts(
        updated,
        other_updates,
        user_modified,
        shell_report.link_conflicts,
        failed,
    );
    finish_upgrade_output(summary, failed, maintenance, &sep);
    for hint in &app_report.restart_hints {
        println!(
            "  {} {}",
            colors::symbol("!"),
            colors::yellow(&output::escape_controls(hint))
        );
    }

    if fatal_app_failures > 0 {
        bail!("{} app configuration item(s) failed", fatal_app_failures);
    }

    if sys_report.failed > 0 {
        bail!(
            "{} managed system configuration item(s) failed",
            sys_report.failed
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
    Ok(vec![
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
                operation: LifecycleOperation::Upgrade,
                os_id: sys::detect_os_id().await?,
                target: None,
                input_versions: PlanningInputVersions::default(),
            },
            config,
        ),
    ])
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

async fn handle_config_target_upgrade(
    config: &Config,
    target: &str,
    canonical: &str,
    verbose: bool,
    prune_stale: bool,
    yes: bool,
    review_keys: bool,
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
    let TargetUpgradeSummary {
        updated,
        other_updates,
        maintenance,
        user_modified,
        link_conflicts,
        failed,
        restart_hints,
    } = match request {
        _ if review_keys
            && !matches!(request, crate::lifecycle_plan::LifecyclePlanRequest::App(_)) =>
        {
            bail!("`--review-keys` applies only to App settings");
        }
        crate::lifecycle_plan::LifecyclePlanRequest::Sys(request) => {
            let (report, lifecycle) =
                Box::pin(sys::handle_upgrade_managed_target_with_result_approved(
                    config,
                    request.target.as_deref(),
                    verbose,
                    yes,
                    &mut sep,
                ))
                .await?;
            TargetUpgradeSummary::from_sys(&report, &lifecycle)
        }
        crate::lifecycle_plan::LifecyclePlanRequest::App(request) => {
            let (report, lifecycle) =
                Box::pin(apps::handle_upgrade_installed_target_with_result_approved(
                    config,
                    request.target.as_deref(),
                    prune_stale,
                    verbose,
                    yes,
                    review_keys,
                    &mut sep,
                ))
                .await?;
            TargetUpgradeSummary::from_app(report, &lifecycle)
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
    finish_upgrade_output(summary, failed, maintenance, &sep);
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
    sep: &output::SectionSeparator,
) {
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
