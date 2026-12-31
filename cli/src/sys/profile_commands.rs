use anyhow::Result;

use crate::{colors, config::Config};

use super::detect::detect_os_id;

pub async fn handle_profile_enable_approved(
    config: &Config,
    item_id: &str,
    dry_run: bool,
    yes: bool,
) -> Result<()> {
    handle_profile_state(config, item_id, true, dry_run, yes).await
}

pub async fn handle_profile_disable_approved(
    config: &Config,
    item_id: &str,
    dry_run: bool,
    yes: bool,
) -> Result<()> {
    handle_profile_state(config, item_id, false, dry_run, yes).await
}

async fn handle_profile_state(
    config: &Config,
    item_id: &str,
    enabled: bool,
    dry_run: bool,
    yes: bool,
) -> Result<()> {
    crate::config::print_presets_note(config);
    let os_id = detect_os_id().await?;
    let sys_shell: &'static str = config.shell_type.into();
    let plan_request = shine_core::runtime::SysProfilePlanRequest {
        os_id: os_id.clone(),
        item_id: item_id.to_string(),
        enabled,
    };
    let request = crate::lifecycle_plan::LifecyclePlanRequest::sys_profile(plan_request.clone());
    if dry_run {
        let runtime = crate::core_runtime::from_config(config).await?;
        let plan = runtime.plan_sys_profile(plan_request).await?;
        crate::lifecycle_plan::print_sys_profile_preview(&plan)?;
        let action = profile_preview_action(&plan, enabled);
        println!(
            "{} sys/{item_id}: {action} shell integration for {sys_shell}",
            colors::dim("[dry-run]")
        );
        return Ok(());
    }
    let reviewed = crate::lifecycle_plan::review_plans(config, [request], yes)
        .await?
        .into_iter()
        .next()
        .expect("one reviewed Sys profile Plan");
    let runtime = crate::lifecycle_plan::prepare_runtime(config, &reviewed).await?;
    let report = match super::execute_sys_review(config, runtime, reviewed).await? {
        shine_core::frontend::OperationDetails::SysProfile(report) => *report,
        _ => unreachable!("reviewed operation result type"),
    };
    let outcome = report
        .outcome
        .expect("Core profile mutation returns an outcome");
    println!("{}", profile_outcome_text(item_id, enabled, &outcome));
    Ok(())
}

fn profile_preview_action(plan: &shine_core::plan::PlanV1, enabled: bool) -> &'static str {
    let changes = plan
        .steps
        .iter()
        .any(|step| step.action == shine_core::plan::PlanActionV1::Update);
    match (enabled, changes) {
        (true, true) => "would enable",
        (true, false) => "already enabled",
        (false, true) => "would disable",
        (false, false) => "already disabled",
    }
}

fn profile_outcome_text(item_id: &str, enabled: bool, outcome: &super::SysItemOutcome) -> String {
    use super::SysItemStatus;
    let state = match outcome.status {
        SysItemStatus::NeedsAction => "needs action",
        SysItemStatus::Failed => "failed",
        SysItemStatus::Skipped | SysItemStatus::AlreadyInstalled => {
            if enabled {
                "already enabled"
            } else {
                "already disabled"
            }
        }
        SysItemStatus::Installed | SysItemStatus::Updated | SysItemStatus::Completed => {
            if enabled {
                "enabled"
            } else {
                "disabled"
            }
        }
    };
    let symbol = super::execution::status_symbol(outcome.status);
    format!(
        "{} sys/{item_id}: shell integration {} ({})",
        colors::symbol(symbol),
        colors::status_label(state, symbol),
        outcome.detail
    )
}
