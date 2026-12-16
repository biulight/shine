//! Stable command facade for version checks, binary installation and configuration upgrades.

mod binary;
mod config_upgrade;
pub(crate) mod program;
mod receipt;
mod release;
mod uninstall;
pub(crate) use uninstall::confirm_removal;
pub use uninstall::handle_self_uninstall;
mod update;

pub use binary::handle_self_install;
pub(crate) use config_upgrade::finish_converged_upgrade;
pub use config_upgrade::handle_config_upgrade;
pub use release::handle_self_upgrade;
pub(crate) use release::upgrade_paths;
pub use update::handle_update;

/// Reject a reserved program or lock before first-run configuration publication.
pub(crate) async fn load_settings(
    command: &crate::commands::SelfCommands,
) -> anyhow::Result<crate::config::Config> {
    use crate::{commands::SelfCommands, config::Config};
    let config = Config::load_global_runtime_for_dry_run().await?;
    receipt::check_paths(&config)?;
    match command {
        SelfCommands::Install { dest } => {
            binary::destination(&config, dest.clone())?;
            crate::config::env_write::ConfigTarget::new(
                config.shine_dir(),
                &config.global_config_path(),
            )?;
        }
        SelfCommands::Upgrade { .. } => {
            release::upgrade_paths(&config)?;
        }
        SelfCommands::Uninstall { .. } => unreachable!("uninstall is handled before configuration"),
    }
    config.initialize_user_settings().await
}
