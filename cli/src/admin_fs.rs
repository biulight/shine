//! CLI-only administrator helpers for self-installation.

#[cfg(unix)]
use std::io::IsTerminal;

/// Builds a sudo command which fails fast rather than prompting without a TTY.
#[cfg(unix)]
pub(crate) fn sudo_command() -> tokio::process::Command {
    let mut command = tokio::process::Command::new("sudo");
    if !std::io::stdin().is_terminal() {
        command.arg("-n");
    }
    command
}
