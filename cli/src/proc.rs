//! Shared subprocess helpers and child exit status propagation.

use anyhow::{Result, bail};

const PROXY_CHAIN: &str = "_SHINE_PROXY_CHAIN";
const RECURSION: &str = "recursive proxy dependency while preparing values. Disable the tool's proxy or put the original tool first on PATH";

#[derive(Debug)]
pub(crate) struct RecursiveProxy;

impl std::fmt::Display for RecursiveProxy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(RECURSION)
    }
}

impl std::error::Error for RecursiveProxy {}

// Version probes and key unwraps suppress stderr. Recognize only our fixed
// refusal during preparation, without forwarding arbitrary tool output.
pub(crate) fn check_proxy_failure(stderr: &[u8]) -> Result<()> {
    if preparing_proxy()
        && stderr
            .windows(RECURSION.len())
            .any(|part| part == RECURSION.as_bytes())
    {
        bail!(RecursiveProxy);
    }
    Ok(())
}

tokio::task_local! {
    static PREPARING: String;
}

pub(crate) fn preparing_proxy() -> bool {
    PREPARING.try_with(|_| ()).is_ok()
}

// Only enabled wrappers extend the chain. It holds validated command names,
// never values, and inherited input can only cause refusal, not authorize a call.
pub(crate) async fn with_proxy_tools<T>(
    name: &str,
    prepare: impl Future<Output = Result<T>>,
) -> Result<T> {
    let mut chain = std::env::var_os(PROXY_CHAIN)
        .unwrap_or_default()
        .into_string()
        .map_err(|_| anyhow::anyhow!("invalid proxy dependency chain"))?;
    if chain.split(':').any(|entry| {
        if cfg!(windows) {
            entry.eq_ignore_ascii_case(name)
        } else {
            entry == name
        }
    }) {
        bail!(RecursiveProxy);
    }
    if !chain.is_empty() {
        chain.push(':');
    }
    chain.push_str(name);
    PREPARING.scope(chain, prepare).await
}

// Tag only preparation subprocesses. Never mutate the host environment or
// change PATH for the final target and its own nested commands.
pub(crate) fn tool_command(name: &str) -> tokio::process::Command {
    let mut command = tokio::process::Command::new(name);
    let _ = PREPARING.try_with(|chain| {
        command.env(PROXY_CHAIN, chain);
    });
    command
}

/// Checks whether `name` resolves to a file on `PATH` (including the `.exe`
/// suffix on Windows), without spawning it or checking executable permissions.
///
/// Used before shelling out to an external CLI (`gpg`, `age`, `age-keygen`,
/// `age-plugin-se`, `age-plugin-phone`) so a missing dependency fails with a clear
/// "not installed" message instead of a raw spawn error.
pub(crate) fn ensure_command(name: &str) -> Result<()> {
    let found = std::env::var_os("PATH")
        .map(|paths| {
            std::env::split_paths(&paths).any(|dir| {
                let found = dir.join(name).is_file();
                #[cfg(windows)]
                let found = found || dir.join(format!("{name}.exe")).is_file();
                found
            })
        })
        .unwrap_or(false);
    if !found {
        bail!("{name} is not installed or not on PATH");
    }
    Ok(())
}

/// Call after cleanup. A nonzero exit bypasses Rust destructors.
pub(crate) fn finish_command_status(status: std::process::ExitStatus) -> Result<()> {
    if status.success() {
        return Ok(());
    }
    if let Some(code) = status.code() {
        std::process::exit(code);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        std::process::exit(128 + status.signal().unwrap_or(1));
    }
    #[cfg(not(unix))]
    std::process::exit(1);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::env_lock;

    #[tokio::test]
    async fn ensure_command_succeeds_when_binary_on_path() {
        let dir = crate::test_support::make_temp_dir("shine-proc").await;
        let bin_path = dir.join("myfakebin");
        tokio::fs::write(&bin_path, b"").await.unwrap();

        let result = {
            let _guard = env_lock();
            // SAFETY: env_lock() serialises all env-mutation tests in this
            // crate, preventing concurrent writes to the process environment.
            // No `.await` occurs while the guard is held.
            unsafe { std::env::set_var("PATH", &dir) };

            ensure_command("myfakebin")
        };

        tokio::fs::remove_dir_all(&dir).await.unwrap();

        assert!(result.is_ok());
    }
}
