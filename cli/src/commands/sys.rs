use clap::Subcommand;

#[derive(Subcommand, Debug)]
pub enum SysCommands {
    /// Refresh Shell integration and all enabled managed settings
    Refresh {
        /// Show differences without applying changes (implies --dry-run). Only Shine blocks are shown in startup files
        #[arg(long, conflicts_with = "yes")]
        diff: bool,
        /// Leave changes requiring administrator privileges for later
        #[arg(long)]
        skip_admin: bool,
        /// Show all security Plan paths, identities, and diagnostics
        #[arg(long)]
        verbose: bool,
        /// Preview without changing profiles or executing initialization code
        #[arg(long)]
        dry_run: bool,
        /// Approve the security Plan; matching external-code trust is still required
        #[arg(long, conflicts_with = "dry_run")]
        yes: bool,
    },
    /// Review and recover an interrupted managed system operation
    Recover {
        /// Show all security Plan paths, identities, and diagnostics
        #[arg(long)]
        verbose: bool,
        /// Approve the displayed recovery Plan without prompting
        #[arg(long)]
        yes: bool,
    },
    /// Check software, enabled resources and connected Shell startup on this OS
    List {
        /// Show all items across operating systems and shell integration ranges
        #[arg(long)]
        all: bool,
    },
    /// Show detailed information about a system item
    Info {
        /// System item to inspect
        #[arg(value_name = "ITEM")]
        item: String,
        /// Show safe differences for this item without applying changes
        #[arg(long)]
        diff: bool,
    },
    /// Bootstrap software and shell integration for the current OS
    Bootstrap {
        /// Show the full security Plan, including complete snapshot identities
        #[arg(long)]
        verbose: bool,
        /// Bootstrap only these system items, in the given order
        #[arg(value_name = "ITEM", conflicts_with_all = ["preset", "exact_items"])]
        items: Vec<String>,
        /// Bootstrap one exact system item; repeat to preserve an explicit order
        #[arg(long = "item", value_name = "ITEM", action = clap::ArgAction::Append, conflicts_with_all = ["items", "preset"])]
        exact_items: Vec<String>,
        /// Select a named profile, filtered for the current shell
        #[arg(long, value_name = "PROFILE", conflicts_with = "items")]
        preset: Option<String>,
        /// Print what would run without executing
        #[arg(long)]
        dry_run: bool,
        /// Route installer downloads through shine's preset proxy ([env] PROXY_HOST/HTTP_PROXY_PORT)
        #[arg(long)]
        proxy: bool,
        /// Approve the displayed security Plan without prompting
        #[arg(long, conflicts_with = "dry_run")]
        yes: bool,
    },
    /// Enable one shell integration or managed system setting
    Enable {
        /// Show all security Plan paths, identities, and diagnostics
        #[arg(long)]
        verbose: bool,
        #[arg(value_name = "ITEM")]
        item: String,
        #[arg(long)]
        dry_run: bool,
        /// Approve the displayed security Plan without prompting
        #[arg(long, conflicts_with = "dry_run")]
        yes: bool,
    },
    /// Disable an integration or setting, or safely remove a legacy managed-file by receipt
    Disable {
        /// Show all security Plan paths, identities, and diagnostics
        #[arg(long)]
        verbose: bool,
        #[arg(value_name = "ITEM")]
        item: String,
        #[arg(long)]
        dry_run: bool,
        /// Approve the displayed security Plan without prompting
        #[arg(long, conflicts_with = "dry_run")]
        yes: bool,
    },
    /// Remove this runtime's Shell loaders and generated files, keeping software and settings
    Detach {
        #[arg(long)]
        verbose: bool,
        #[arg(long)]
        dry_run: bool,
        #[arg(long, conflicts_with = "dry_run")]
        yes: bool,
    },
}
