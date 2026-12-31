//! Explicit CLI recovery for interrupted managed Sys actions.

use crate::config::Config;
use anyhow::Result;

pub async fn handle_recover_approved(config: &Config, yes: bool) -> Result<()> {
    let reviewed = crate::lifecycle_plan::review_plans(
        config,
        [crate::lifecycle_plan::LifecyclePlanRequest::sys_recovery()],
        yes,
    )
    .await?
    .into_iter()
    .next()
    .expect("one reviewed Sys recovery Plan");
    let runtime = crate::lifecycle_plan::prepare_runtime(config, &reviewed).await?;
    let report = match crate::lifecycle_plan::execute_reviewed(
        config,
        runtime,
        reviewed,
        shine_core::frontend::ExecutionOptions::default(),
        &mut shine_core::runtime::NullObserver,
        &mut crate::presentation::TerminalInteraction,
    )
    .await?
    {
        shine_core::frontend::OperationDetails::SysRecovery(report) => *report,
        _ => unreachable!("reviewed operation result type"),
    };
    if report.verify_systemd_resolved {
        crate::presentation::print_recovery("Ubuntu Split DNS configuration", report.summary);
        eprintln!(
            "Active DNS rules are unverified. Check `systemctl status systemd-resolved` and compare the DNS servers and routing domains in `resolvectl status` with the intended configuration."
        );
    } else {
        crate::presentation::print_recovery("Sys", report.summary);
    }
    if report.review_profile_scripts {
        eprintln!(
            "Generated shell scripts may still reflect the interrupted change. In the same configuration, review `shine sys refresh --dry-run`. Refresh also updates enabled managed settings. Use `shine sys refresh --skip-admin` to skip administrator changes."
        );
    }
    Ok(())
}
