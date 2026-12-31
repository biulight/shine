use clap::{Args, Subcommand};

#[derive(Subcommand, Debug)]
pub enum StateCommands {
    /// Check maintenance and recovery evidence without applying repairs
    Check,
    /// Migrate and clean old shine-owned runtime state after schema changes
    Migrate(StateMigrateCommand),
}

#[derive(Args, Debug)]
pub struct StateMigrateCommand {
    /// Approve the displayed Sys migration plan without granting code trust
    #[arg(long, conflicts_with = "dry_run")]
    pub yes: bool,
    /// Workspace definition to migrate (defaults to the nearest shine.workspace.toml)
    #[arg(long, value_name = "FILE")]
    pub workspace: Option<std::path::PathBuf>,
    /// Print migration steps without changing files
    #[arg(long)]
    pub dry_run: bool,
    /// Convert verified project proxy disables. Applying confirms backups and retirement of all 2.x readers
    #[arg(long)]
    pub convert_project_disables: bool,
}
