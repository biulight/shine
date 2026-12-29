//! Explicit CLI recovery for interrupted App action-journal operations.

use crate::config::Config;
use anyhow::{Result, bail};
use shine_core::plan::PermissionV1;
use shine_core::runtime::{
    APP_OPERATION_JOURNAL_FILE, secret_files::APP_SECRET_OPERATION_JOURNAL_FILE,
};

pub async fn handle_recover_approved(config: &Config, yes: bool) -> Result<()> {
    // Presence is only a hint. Core selects the transaction and validates its approval.
    let ordinary = config.shine_dir().join(APP_OPERATION_JOURNAL_FILE);
    if std::fs::symlink_metadata(config.shine_dir().join(APP_SECRET_OPERATION_JOURNAL_FILE)).is_ok()
        && std::fs::symlink_metadata(&ordinary).is_ok()
    {
        eprintln!(
            "Both App journals are present. Review private files first. Ordinary files require separate approval, even with `--yes`."
        );
    }
    let reviewed = crate::lifecycle_plan::review_plans(
        config,
        [crate::lifecycle_plan::LifecyclePlanRequest::app_recovery()],
        yes,
    )
    .await?
    .into_iter()
    .next()
    .expect("one reviewed App recovery Plan");
    if reviewed
        .permissions()
        .contains(&PermissionV1::Administrator)
        && !crate::privilege::ensure_admin(1).await?
    {
        bail!("administrator permission was not granted");
    }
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
        shine_core::frontend::OperationDetails::AppRecovery(report) => *report,
        _ => unreachable!("reviewed operation result type"),
    };

    crate::presentation::print_recovery("App", report.summary);
    if report.private_files {
        match std::fs::symlink_metadata(ordinary) {
            Ok(_) => eprintln!(
                "The ordinary App journal remains. Run `shine app recover` again for a fresh review and separate approval. Keep the same runtime (`--config-dir` or `SHINE_CONFIG_DIR` if set)."
            ),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => eprintln!(
                "Could not recheck the ordinary App journal. Run `shine state check` with the same runtime."
            ),
        }
    }
    Ok(())
}
