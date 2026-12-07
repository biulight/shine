use clap::{Args, Subcommand};

#[derive(Subcommand, Debug)]
pub enum StateCommands {
    /// Run maintenance checks now and report manual actions without applying them
    Check,
    /// Migrate and clean old shine-owned runtime state after schema changes
    Migrate(StateMigrateCommand),
}

#[derive(Args, Debug)]
pub struct StateMigrateCommand {
    /// Workspace definition to migrate (defaults to the nearest shine.workspace.toml)
    #[arg(long, value_name = "FILE")]
    pub workspace: Option<std::path::PathBuf>,
    /// Print migration steps without changing files
    #[arg(long)]
    pub dry_run: bool,
}
