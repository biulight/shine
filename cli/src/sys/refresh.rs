use super::inspection::{show_managed_diff, show_profile_diff};
use super::*;
use crate::config::Config;
use crate::output::escape_controls;
use anyhow::{Context, ensure};
use shine_core::runtime::{CoreRuntime, RealHost};

pub async fn handle_detach(dry_run: bool, yes: bool) -> Result<()> {
    let config = Config::for_user_registry();
    let runtime = crate::core_runtime::account_runtime(&config).await?;
    let os = detect_os_id().await?;
    let Some(plan) = runtime.review_sys_detach(&os).await? else {
        println!("No Sys Shell integration to detach.");
        return Ok(());
    };
    if !plan.missing() {
        ensure!(
            Config::read_global_runtime_schema_version().await?
                == crate::config::CURRENT_RUNTIME_SCHEMA_VERSION,
            "Run shine state migrate before detaching."
        );
    }
    println!(
        "{}runtime: {}",
        if plan.missing() { "Missing " } else { "" },
        escape_controls(&plan.owner().display().to_string())
    );
    for path in plan.paths() {
        println!("Detach {}", escape_controls(&path.display().to_string()));
    }
    println!(
        "Release Sys ownership. Keep installed software, enabled settings and personal startup content."
    );
    if dry_run {
        return Ok(());
    }
    crate::self_install::confirm_removal("Detach this Sys Shell integration?", yes)?;
    runtime.detach_sys_approved(plan).await
}

pub async fn handle_item(
    config: &Config,
    id: &str,
    enabled: bool,
    dry_run: bool,
    yes: bool,
) -> Result<()> {
    let os = detect_os_id().await?;
    let manifest =
        shine_core::runtime::SysRunManifest::inspect(&RealHost, config.shine_dir()).await?;
    let entry = manifest.unique_entry(&os, id)?;
    if !enabled && entry.is_some_and(|e| e.managed) {
        return handle_uninstall_approved(config, id, dry_run, yes).await;
    }
    if !enabled && entry.is_some_and(|e| e.profile_enabled) {
        return handle_profile_disable_approved(config, id, dry_run, yes).await;
    }
    let runtime = crate::core_runtime::from_config_for_cleanup(config).await?;
    let preset = runtime.load_optional_sys_preset(&os)?;
    super::inspection::check_removed(preset.as_ref(), Some(id))?;
    if enabled && entry.is_some_and(|e| e.legacy_file().is_some()) {
        anyhow::bail!(
            "{} Review shine sys info -- {id} before using shine sys disable -- {id}.",
            shine_core::runtime::REMOVED_FILE_DRIVER
        );
    }
    let item = preset
        .as_ref()
        .and_then(|p| p.manifest.items.iter().find(|i| i.id == id));
    let item = item.with_context(|| format!("unknown sys item {id:?} for {os}"))?;
    if item.mode == SysItemMode::Managed {
        if enabled {
            return handle_apply_approved(config, Some(id), dry_run, yes).await;
        }
        println!("Managed setting is already disabled.");
    } else if !item.integrates_with(config.shell_type.into()) {
        println!("No shell integration to enable or disable.");
    } else if enabled {
        return handle_profile_enable_approved(config, id, dry_run, yes).await;
    } else {
        return handle_profile_disable_approved(config, id, dry_run, yes).await;
    }
    Ok(())
}

use crate::lifecycle_plan::{self as review, LifecyclePlanRequest as Request};
use shine_core::{
    frontend::OperationDetails,
    plan::PlanActionV1,
    runtime::{SysInitPlanRequest, SysManagedPlanRequest},
};

struct ProfileProgress;
impl shine_core::runtime::RuntimeObserver for ProfileProgress {
    fn emit(&mut self, event: shine_core::runtime::RuntimeEvent) {
        if let shine_core::runtime::RuntimeEvent::Progress {
            code: "sys_profile_backup_verified",
            target,
        } = event
        {
            println!(
                "Previous shell customizations preserved at {}. After replacement these edits are no longer active. Move them to a user overlay or outside Shine-managed blocks.",
                escape_controls(&target)
            );
        }
    }
}

pub(crate) async fn execute(
    config: &Config,
    runtime: CoreRuntime<RealHost>,
    reviewed: review::ReviewedLifecyclePlan,
) -> Result<OperationDetails> {
    review::execute_reviewed(
        config,
        runtime,
        reviewed,
        Default::default(),
        &mut ProfileProgress,
        &mut crate::presentation::TerminalInteraction,
    )
    .await
}

pub(crate) async fn migrate_profile(
    config: &Config,
    os_id: String,
    dry_run: bool,
    yes: bool,
) -> Result<()> {
    let req = SysInitPlanRequest {
        os_id,
        attached_only: false,
        migrate: true,
    };
    println!(
        "Migrate this runtime's Sys Shell integration. Preserve changed scripts before replacing them."
    );
    if dry_run {
        let runtime = crate::core_runtime::from_config(config).await?;
        return review::print_sys_profile_preview(&runtime.plan_sys_init(req).await?);
    }
    let approved = review::review_plans(config, [Request::SysInit(req)], yes)
        .await?
        .remove(0);
    let OperationDetails::SysInit(outcome) = execute(
        config,
        review::prepare_runtime(config, &approved).await?,
        approved,
    )
    .await?
    else {
        unreachable!()
    };
    println!("{}", escape_controls(&outcome.detail));
    Ok(())
}

pub async fn handle_refresh(
    config: &Config,
    dry_run: bool,
    diff: bool,
    skip_admin: bool,
    yes: bool,
) -> Result<()> {
    let os_id = detect_os_id().await?;
    let runtime = crate::core_runtime::from_config(config).await?;
    warn_removed(&runtime, &os_id);
    let shell = runtime
        .needs_sys_profile_refresh(&os_id)
        .await?
        .then(|| SysInitPlanRequest {
            os_id: os_id.clone(),
            attached_only: false,
            migrate: false,
        });
    let managed = managed_request(config, &os_id, None, skip_admin);
    if dry_run {
        let plan = runtime.plan_managed_sys(managed).await?;
        if shell.is_none() && plan.is_converged_upgrade() {
            println!("Nothing to refresh.");
            return Ok(());
        }
        println!("Refresh plan");
        if let Some(req) = shell {
            review::print_sys_profile_preview(&runtime.plan_sys_init(req).await?)?;
            if diff {
                show_profile_diff(&runtime, &os_id, None).await?;
            }
        }
        print_deferred(&plan);
        review::print_sys_profile_preview(&plan)?;
        for step in &plan.steps {
            if step.action == PlanActionV1::Preserve {
                println!(
                    "  Preserve {} (user modified)",
                    escape_controls(&step.target)
                );
            } else if diff
                && matches!(step.action, PlanActionV1::Create | PlanActionV1::Update)
                && let Some(id) = step.target.strip_prefix("sys/")
            {
                show_managed_diff(&runtime, &os_id, id).await?;
            }
        }
        println!("[dry-run] No changes applied.");
        return Ok(());
    }
    let requests = shell
        .map(Request::SysInit)
        .into_iter()
        .chain([Request::Sys(managed)]);
    let plans = review::review_plans(config, requests, yes).await?;
    if plans.iter().all(|p| p.converged_upgrade) {
        println!("Nothing to refresh.");
        return Ok(());
    }
    let mut updated = 0;
    let mut current = 0;
    let mut skipped = 0;
    let mut preserved = 0;
    let mut failed = 0;
    for (rt, plan) in review::prepare_refresh(config, plans).await? {
        match execute(config, rt, plan).await? {
            OperationDetails::SysInit(outcome) => {
                if outcome.status == SysItemStatus::Updated {
                    updated += 1;
                } else {
                    current += 1;
                }
                println!("Shell integration: {}", escape_controls(&outcome.detail));
            }
            OperationDetails::SysManaged(report) => {
                for row in &report.items {
                    println!(
                        "{}: {}",
                        escape_controls(&row.label),
                        escape_controls(&row.detail)
                    );
                }
                let summary = managed_summary(&report.lifecycle)
                    .map_err(|error| crate::privilege::skip_admin_hint(error, skip_admin))?;
                updated += summary.changed;
                current += summary.unchanged;
                skipped += summary.skipped;
                preserved += summary.preserved + summary.conflicts;
                failed += summary.failed;
            }
            _ => unreachable!(),
        }
    }
    println!(
        "{updated} updated, {current} current, {skipped} skipped, {preserved} preserved, {failed} failed."
    );
    ensure!(failed == 0, "Managed refresh incomplete");
    Ok(())
}

pub(crate) fn managed_request(
    config: &Config,
    os: &str,
    target: Option<String>,
    skip_admin: bool,
) -> SysManagedPlanRequest {
    SysManagedPlanRequest {
        operation: shine_core::lifecycle::LifecycleOperation::Upgrade,
        os_id: os.into(),
        target,
        skip_admin,
        input_versions: review::planning_input_versions(config),
    }
}

pub(crate) fn print_deferred(plan: &shine_core::plan::PlanV1) {
    for step in &plan.steps {
        if let Some((_, reason)) = super::inspection::deferred(step) {
            println!("  Skip     {} ({reason})", escape_controls(&step.target));
        }
    }
}

pub(crate) fn managed_summary(
    report: &shine_core::lifecycle::LifecycleResultV1,
) -> Result<shine_core::lifecycle::LifecycleSummaryV1> {
    ensure!(
        !report
            .outcomes
            .iter()
            .flat_map(|o| &o.diagnostic_codes)
            .any(|code| code == "sys_admin_not_authorized"),
        shine_core::runtime::AdminAuthorizationDenied
    );
    Ok(report.summary())
}
