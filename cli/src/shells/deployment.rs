use crate::config::Config;
use anyhow::Result;

#[cfg(test)]
pub(crate) use shine_core::runtime::ShellManifest;
#[cfg(all(test, unix))]
pub(crate) use shine_core::runtime::ShellManifestEntry;

pub async fn handle_render_live(config: &Config, target: &str) -> Result<()> {
    let runtime = crate::core_runtime::from_config(config).await?;
    runtime.render_live_shell(target).await
}

/// Render with user inputs under the receipt lock. Resolve declared process values afterward.
pub async fn handle_launch_live(
    config: &Config,
    target: &str,
    args: &[std::ffi::OsString],
) -> Result<()> {
    let launch = {
        let runtime = crate::core_runtime::from_config(config).await?;
        runtime.prepare_live_bun_launch(target).await?
    }; // Drop the captured preset tree before decryption and long-lived Bun.
    crate::env::live_bun::run_declared_bun(launch, args).await
}
