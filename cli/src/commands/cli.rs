use crate::completion;
use crate::version;
use clap::{Args, Parser, Subcommand, ValueEnum};
use std::path::PathBuf;

use super::{
    AppCommands, ClearCommands, EnvCommands, LocalCommands, PresetCommands, SelfCommands,
    ShellCommands, StateCommands, SysCommands, TaskCommands, TaskRunCommand, ThemeCommands,
    TrustCommands,
};

/// Give personal automation a reviewable lifecycle
#[derive(Parser, Debug)]
#[command(name = "shine")]
#[command(version = version::display(), about, long_about = None)]
#[command(
    after_help = "QUICK START:\n  shine list --available\n  shine info shell/utils\n  shine install shell/utils\n  shine list\n\nTARGETS:\n  Use app/<category>, shell/<category>[/<command>], or sys/<item>. A bare app/shell category is accepted when unique.\n\nNAMESPACES:\n  app, shell, and sys expose resource-specific operations; preset, trust, state, clear, self, completions, theme, and local are advanced tools."
)]
pub struct Cli {
    #[arg(long, global = true)]
    pub config_dir: Option<String>,

    #[command(subcommand)]
    pub command: Commands,
}

impl Cli {
    /// Resolve the launcher's alternate spelling before anchoring path overrides.
    pub fn startup_config_dir(&self) -> anyhow::Result<Option<&str>> {
        if let Commands::Env {
            command: EnvCommands::Proxy(proxy),
        } = &self.command
            && let super::EnvProxySubcommand::Launch {
                decoded_root: Some(root),
                ..
            } = &proxy.command
        {
            anyhow::ensure!(
                self.config_dir.is_none(),
                "proxy launch requires exactly one runtime path"
            );
            return Ok(Some(root));
        }
        Ok(self.config_dir.as_deref())
    }
}

#[derive(Subcommand, Debug)]
pub enum Commands {
    #[command(name = "__maintenance-worker", hide = true)]
    MaintenanceWorker {
        #[arg(long)]
        scope: String,
        #[arg(long)]
        ticket: uuid::Uuid,
    },
    #[command(name = "__shell-launch", hide = true)]
    ShellLaunch {
        #[arg(value_name = "TARGET")]
        target: String,
        #[arg(last = true, value_name = "ARGS")]
        args: Vec<std::ffi::OsString>,
    },
    #[command(name = "__shell-render", hide = true)]
    ShellRender {
        #[arg(long)]
        source_command: bool,
        #[arg(value_name = "TARGET")]
        target: String,
    },
    /// Create shine.config.toml with an empty [env] table in the current directory
    Init(InitCommand),
    /// Manage shell command presets
    Shell {
        #[command(subcommand)]
        command: ShellCommands,
    },
    /// Manage application configuration presets
    App {
        #[command(subcommand)]
        command: AppCommands,
    },
    /// Install or repair one shell or app preset
    Install {
        /// Show all security Plan paths, identities, and diagnostics
        #[arg(long)]
        verbose: bool,
        /// Preset target: app/<category>, shell/<category>[/<command>], or a unique category name
        #[arg(value_name = "TARGET")]
        target: String,
        /// Preview the selected app files or shell links without installing them
        #[arg(long)]
        dry_run: bool,
        /// Replace user-modified files that are already managed by shine
        #[arg(long)]
        replace_managed: bool,
        /// Approve the displayed lifecycle Plan without prompting
        #[arg(long, conflicts_with = "dry_run")]
        yes: bool,
    },
    /// Uninstall one shell or app preset
    #[command(
        after_help = "Internal cleanup is included: App targets preserve preset files without verified cache ownership. Shell targets remove empty managed directories while preserving extra cache files and shared files needed by installed siblings. External preset sources and config.toml are preserved."
    )]
    Uninstall {
        /// Show all security Plan paths, identities, and diagnostics
        #[arg(long)]
        verbose: bool,
        /// Preset target: app/<category>, shell/<category>[/<command>], or a unique category name
        #[arg(value_name = "TARGET")]
        target: String,
        /// Remove managed files even when they were modified after installation (app only)
        #[arg(long)]
        force: bool,
        /// Print what would be removed without changing anything
        #[arg(long)]
        dry_run: bool,
        /// Approve the displayed lifecycle Plan without prompting
        #[arg(long, conflicts_with = "dry_run")]
        yes: bool,
    },
    /// Generate or install shell completion scripts
    Completions {
        #[command(subcommand)]
        command: CompletionCommands,
    },
    /// List installed resources, or browse available resources with --available
    List {
        /// List available resources instead of installed resources
        #[arg(long)]
        available: bool,
        /// Limit --available output to app, shell, or sys resources
        #[arg(value_enum, requires = "available", value_name = "KIND")]
        kind: Option<ResourceKind>,
    },
    /// Show details for an available or installed app/shell target, or `sys/<ITEM>`
    Info {
        /// Available or installed target to inspect (e.g. app/starship or shell/proxy)
        #[arg(value_name = "TARGET")]
        target: String,
        /// Show safe differences against expected content, including sys/<item>
        #[arg(long)]
        diff: bool,
        /// Also print the installed or rendered file content
        #[arg(long)]
        verbose: bool,
        /// Explicitly execute App generators while evaluating installed content
        #[arg(long)]
        run_generators: bool,
    },
    /// Manage preset sources, overlays, exports, and Git synchronization
    Preset {
        #[command(subcommand)]
        command: PresetCommands,
    },
    /// Check installed configurations, attached Sys startup and Shine releases
    Update(UpdateCommand),
    /// Apply configuration updates, including attached Sys startup when untargeted
    Upgrade(UpgradeCommand),
    /// Manage shine-owned runtime state
    State {
        #[command(subcommand)]
        command: StateCommands,
    },
    /// Manage the shine binary itself
    #[command(name = "self")]
    Self_ {
        #[command(subcommand)]
        command: SelfCommands,
    },
    /// Manage preset variables and workspace command environments
    Env {
        #[command(subcommand)]
        command: EnvCommands,
    },
    /// Clean up a specific resource
    Clear {
        #[command(subcommand)]
        command: ClearCommands,
    },
    /// Manage system bootstrap and configuration for the current OS
    Sys {
        #[command(subcommand)]
        command: SysCommands,
    },
    /// Resolve and sync the terminal's light/dark theme (see `shine theme sync`)
    Theme {
        #[command(subcommand)]
        command: ThemeCommands,
    },
    /// Open an interactive SSH session with a session-scoped file transfer channel
    Ssh {
        /// Remote command shell (must appear before the SSH destination).
        /// Windows mode injects environment variables only; `shine local` is unavailable.
        #[arg(long, value_enum, default_value_t = RemoteShell::Posix)]
        remote_shell: RemoteShell,
        /// Inject a plaintext config [env] value as KEY or KEY=ALIAS (repeatable;
        /// must appear before the SSH destination)
        #[arg(long = "with", value_name = "KEY[=ALIAS]")]
        with: Vec<String>,
        /// Decrypt KEY_SECRET and inject it as KEY or ALIAS (repeatable; must
        /// appear before the SSH destination)
        #[arg(long = "with-secret", value_name = "KEY[=ALIAS]")]
        with_secret: Vec<String>,
        /// Enable the session-scoped, on-demand secret broker
        #[arg(long)]
        secret_broker: bool,
        /// Merge an additional local broker policy file (repeatable). The same
        /// ownership, permission, and symlink checks apply.
        #[arg(
            long = "secret-broker-policy",
            value_name = "FILE",
            requires = "secret_broker"
        )]
        secret_broker_policy: Vec<PathBuf>,
        /// Allow one encrypted local config key to be requested by a direct
        /// broker command (repeatable; requires local confirmation per request)
        #[arg(
            long = "allow-secret",
            value_name = "KEY[=ALIAS]",
            requires = "secret_broker"
        )]
        allow_secret: Vec<String>,
        /// Trust the entire remote session and auto-approve matching workspace
        /// policies. Never applies to direct --allow-secret requests.
        #[arg(long, requires = "secret_broker")]
        trust_remote_session: bool,
        /// Inspect one remote workspace broker description without writing a
        /// policy or releasing secrets
        #[arg(long, conflicts_with_all = ["secret_broker", "secret_broker_enroll"])]
        secret_broker_inspect: bool,
        /// Enroll one policy from explicitly trusted remote metadata; never
        /// decrypts or runs the described command
        #[arg(long, conflicts_with_all = ["secret_broker", "secret_broker_inspect"])]
        secret_broker_enroll: bool,
        /// Required acknowledgement that enrollment trusts remote metadata
        #[arg(long, requires = "secret_broker_enroll")]
        trust_remote_metadata: bool,
        /// Replace this existing local policy from the trusted remote
        /// description instead of creating a new policy
        #[arg(
            long = "update-policy",
            value_name = "NAME",
            requires = "secret_broker_enroll"
        )]
        secret_broker_update_policy: Option<String>,
        /// ssh options, the destination, and an optional remote command
        /// (passed through to the system `ssh` binary; see `ssh(1)`)
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Transfer files between this machine and the other end of a `shine ssh` session
    Local {
        #[command(subcommand)]
        command: LocalCommands,
    },
    /// Save, run, and manage personal shortcut commands
    Task {
        #[command(subcommand)]
        command: TaskCommands,
    },
    /// Review and manage target-scoped trust for external Preset code
    Trust {
        #[command(subcommand)]
        command: TrustCommands,
    },
    /// Run a saved task (alias for `shine task run`)
    Run(TaskRunCommand),
}

/// Shell used by the remote SSH server to interpret Shine's command wrapper.
#[derive(Copy, Clone, Debug, Eq, PartialEq, ValueEnum)]
pub enum RemoteShell {
    /// POSIX shell with session-scoped `shine local` file transfer support.
    Posix,
    /// Windows PowerShell environment injection only; `shine local` is unavailable.
    Windows,
}

#[derive(Copy, Clone, Debug, Eq, PartialEq, ValueEnum)]
pub enum ResourceKind {
    App,
    Shell,
    Sys,
}

#[derive(Args, Debug)]
pub struct InitCommand {
    /// Skip the confirmation prompt
    #[arg(long)]
    pub yes: bool,
}

#[derive(Copy, Clone, Debug, Eq, PartialEq, ValueEnum)]
pub enum CompletionShell {
    #[value(name = "bash")]
    Bash,
    #[value(name = "powershell")]
    PowerShell,
    #[value(name = "zsh")]
    Zsh,
}

#[derive(Copy, Clone, Debug, Eq, PartialEq, Subcommand)]
pub enum CompletionCommands {
    /// Install completions into the managed shell profile without installing presets
    Install,
    /// Generate bash completion registration script
    Bash,
    /// Generate PowerShell completion registration script
    #[command(name = "powershell")]
    PowerShell,
    /// Generate zsh completion registration script
    Zsh,
}

impl CompletionCommands {
    pub fn generate(self) {
        match self {
            CompletionCommands::Bash => completion::generate_registration(CompletionShell::Bash),
            CompletionCommands::PowerShell => {
                completion::generate_registration(CompletionShell::PowerShell)
            }
            CompletionCommands::Zsh => completion::generate_registration(CompletionShell::Zsh),
            CompletionCommands::Install => unreachable!("install is handled by the async runtime"),
        }
    }
}

impl CompletionShell {
    pub fn from_command(command: &CompletionCommands) -> Option<Self> {
        match command {
            CompletionCommands::Bash => Some(CompletionShell::Bash),
            CompletionCommands::PowerShell => Some(CompletionShell::PowerShell),
            CompletionCommands::Zsh => Some(CompletionShell::Zsh),
            CompletionCommands::Install => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            CompletionShell::Bash => "bash",
            CompletionShell::PowerShell => "powershell",
            CompletionShell::Zsh => "zsh",
        }
    }
}

#[derive(Parser, Debug)]
pub struct UpdateCommand {
    /// Installed shell or app target to inspect (shows reconciliation details)
    #[arg(value_name = "TARGET")]
    pub target: Option<String>,
    /// Pull Git-managed preset sources before checking status
    #[arg(long)]
    pub pull: bool,
    /// Show content differences for all updates (targeted checks are already detailed)
    #[arg(long)]
    pub diff: bool,
    /// Show installed entries that are already current or need attention (targeted checks are already detailed)
    #[arg(long)]
    pub verbose: bool,
    /// Explicitly execute App generators while checking update status
    #[arg(long)]
    pub run_generators: bool,
    /// Bypass the 24-hour version cache and check GitHub now
    #[arg(long, conflicts_with = "target")]
    pub refresh_release: bool,
}

#[derive(Parser, Debug)]
#[command(
    after_help = "To inspect changes before upgrading, use shine update [TARGET] or shine update --diff."
)]
pub struct UpgradeCommand {
    /// Skip changes that require administrator privileges
    #[arg(long)]
    pub skip_admin: bool,
    /// Installed app, shell, or managed sys target to upgrade
    #[arg(value_name = "TARGET")]
    pub target: Option<String>,
    /// Pull Git-managed preset sources before upgrading installed configs
    #[arg(long)]
    pub pull: bool,
    /// Show detailed results for changes and items needing attention
    #[arg(long)]
    pub verbose: bool,
    /// Show every Plan scope, step, and execution row, including unchanged entries
    #[arg(long, requires = "verbose")]
    pub full_plan: bool,
    /// Remove stale managed app files whose preset source no longer exists
    #[arg(long)]
    pub prune_stale: bool,
    /// Revisit saved personal JSON settings interactively during App upgrades
    #[arg(long, conflicts_with = "yes")]
    pub review_keys: bool,
    /// Approve every displayed lifecycle Plan without prompting
    #[arg(long)]
    pub yes: bool,
}

impl Commands {
    pub(crate) fn is_recovery(&self) -> bool {
        matches!(
            self,
            Self::App {
                command: AppCommands::Recover { .. }
            } | Self::Shell {
                command: ShellCommands::Recover { .. }
            } | Self::Sys {
                command: SysCommands::Recover { .. }
            }
        )
    }

    /// Read-only queries and previews must not start workers or populate caches.
    pub(crate) fn is_inspection(&self) -> bool {
        match self {
            Self::App { command } => matches!(
                command,
                AppCommands::List
                    | AppCommands::Info { .. }
                    | AppCommands::Install { dry_run: true, .. }
                    | AppCommands::Uninstall { dry_run: true, .. }
            ),
            Self::Shell { command } => matches!(
                command,
                ShellCommands::List
                    | ShellCommands::Info { .. }
                    | ShellCommands::Install { dry_run: true, .. }
                    | ShellCommands::Uninstall { dry_run: true, .. }
            ),
            Self::Sys { command } => matches!(
                command,
                SysCommands::List { .. }
                    | SysCommands::Info { .. }
                    | SysCommands::Refresh { dry_run: true, .. }
                    | SysCommands::Refresh { diff: true, .. }
                    | SysCommands::Bootstrap { dry_run: true, .. }
                    | SysCommands::Enable { dry_run: true, .. }
                    | SysCommands::Disable { dry_run: true, .. }
                    | SysCommands::Detach { dry_run: true, .. }
            ),
            Self::Update(cmd) => cmd.target.is_some() && !cmd.pull,
            Self::List { .. }
            | Self::Info { .. }
            | Self::Install { dry_run: true, .. }
            | Self::Uninstall { dry_run: true, .. }
            | Self::Trust {
                command: TrustCommands::Inspect { .. },
            }
            | Self::Task {
                command: TaskCommands::List | TaskCommands::Info { .. },
            } => true,
            _ => false,
        }
    }

    pub fn full_upgrade_plan(&self) -> bool {
        matches!(self, Self::Upgrade(command) if command.full_plan)
    }

    pub fn security_plan_verbose(&self) -> bool {
        match self {
            Self::Install { verbose, .. } | Self::Uninstall { verbose, .. } => *verbose,
            Self::Upgrade(command) => command.verbose,
            Self::App { command } => match command {
                AppCommands::Install { verbose, .. }
                | AppCommands::Uninstall { verbose, .. }
                | AppCommands::Refresh { verbose, .. }
                | AppCommands::Recover { verbose, .. } => *verbose,
                AppCommands::Artifact { command } => match command {
                    super::AppArtifactCommands::Apply { verbose, .. }
                    | super::AppArtifactCommands::Remove { verbose, .. } => *verbose,
                },
                _ => false,
            },
            Self::Shell {
                command:
                    ShellCommands::Install { verbose, .. }
                    | ShellCommands::Uninstall { verbose, .. }
                    | ShellCommands::Recover { verbose, .. },
            } => *verbose,
            Self::Sys { command } => match command {
                SysCommands::Refresh { verbose, .. }
                | SysCommands::Bootstrap { verbose, .. }
                | SysCommands::Enable { verbose, .. }
                | SysCommands::Disable { verbose, .. }
                | SysCommands::Recover { verbose, .. } => *verbose,
                SysCommands::Detach { verbose, .. } => *verbose,
                _ => false,
            },
            _ => false,
        }
    }
}

#[cfg(test)]
mod security_review_tests {
    use super::*;

    #[test]
    fn every_security_review_entry_accepts_verbose() {
        for command in [
            "install app/demo",
            "uninstall shell/demo",
            "upgrade",
            "app install",
            "app uninstall",
            "app recover",
            "app refresh demo",
            "app artifact apply demo",
            "app artifact remove demo",
            "shell install",
            "shell uninstall",
            "shell recover",
            "sys refresh",
            "sys disable demo",
            "sys recover",
            "sys bootstrap",
            "sys enable demo",
            "sys disable demo",
        ] {
            for verbose in [false, true] {
                let args = std::iter::once("shine")
                    .chain(command.split_ascii_whitespace())
                    .chain(verbose.then_some("--verbose"));
                let parsed = Cli::try_parse_from(args).unwrap();
                assert_eq!(parsed.command.security_plan_verbose(), verbose, "{command}");
            }
        }
    }
}
