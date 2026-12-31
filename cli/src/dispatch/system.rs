//! Sys command dispatch.
use super::*;

pub(super) async fn dispatch(config: &Config, command: SysCommands) -> Result<()> {
    if matches!(
        command,
        SysCommands::Refresh { .. }
            | SysCommands::Enable { .. }
            | SysCommands::Disable { .. }
            | SysCommands::Bootstrap { .. }
    ) {
        anyhow::ensure!(
            config.schema_version == crate::config::CURRENT_RUNTIME_SCHEMA_VERSION,
            "Sys changes require runtime schema 3. Run shine state migrate with a compatible version first."
        );
    }
    match command {
        SysCommands::Refresh {
            dry_run,
            diff,
            skip_admin,
            yes,
            ..
        } => {
            Box::pin(sys::handle_refresh(
                config,
                dry_run || diff,
                diff,
                skip_admin,
                yes,
            ))
            .await
        }
        SysCommands::Detach { .. } => unreachable!("before configuration"),
        SysCommands::Recover { yes, .. } => {
            Box::pin(sys::handle_recover_approved(config, yes)).await
        }
        SysCommands::List { all } => Box::pin(sys::handle_list(config, all)).await,
        SysCommands::Info { item, diff } => Box::pin(sys::handle_info(config, &item, diff)).await,
        SysCommands::Bootstrap {
            items,
            exact_items,
            preset,
            dry_run,
            proxy,
            yes,
            verbose,
        } => {
            let requested = if exact_items.is_empty() {
                items
            } else {
                exact_items
            };
            Box::pin(sys::handle_init(
                config,
                sys::BootstrapCliOptions {
                    requested: &requested,
                    preset: preset.as_deref(),
                    dry_run,
                    proxy,
                    yes,
                    verbose,
                },
            ))
            .await
        }
        SysCommands::Enable {
            item, dry_run, yes, ..
        } => Box::pin(sys::handle_item(config, &item, true, dry_run, yes)).await,
        SysCommands::Disable {
            item, dry_run, yes, ..
        } => Box::pin(sys::handle_item(config, &item, false, dry_run, yes)).await,
    }
}
