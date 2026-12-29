use crate::{config::Config, lifecycle_plan::RuntimeDirectory};
use anyhow::Result;

#[cfg(test)]
pub(crate) use shine_core::runtime::ShellManifest;
#[cfg(all(test, unix))]
pub(crate) use shine_core::runtime::ShellManifestEntry;

async fn live_runtime(
    config: &Config,
) -> Result<(
    shine_core::runtime::CoreRuntime<shine_core::runtime::RealHost>,
    RuntimeDirectory,
)> {
    let (check, state) = crate::lifecycle_plan::local_config_check(config).await?;
    Ok((
        crate::core_runtime::from_config(config)
            .await?
            .with_configuration_check(check),
        state,
    ))
}

pub async fn handle_render_live(config: &Config, target: &str) -> Result<()> {
    let (runtime, _) = live_runtime(config).await?;
    runtime.render_live_shell(target).await
}

pub async fn handle_source_live(config: &Config, target: &str) -> Result<()> {
    let (runtime, _) = live_runtime(config).await?;
    let path = runtime.prepare_live_shell_source(target).await?;
    println!("{path}");
    Ok(())
}

/// Render with user inputs under the receipt lock. Resolve declared process values afterward.
pub async fn handle_launch_live(
    config: &Config,
    target: &str,
    args: &[std::ffi::OsString],
) -> Result<()> {
    let (launch, state) = {
        let (runtime, state) = live_runtime(config).await?;
        (runtime.prepare_live_bun_launch(target).await?, state)
    }; // Drop the captured preset tree before decryption and long-lived Bun.
    crate::env::live_bun::run_declared_bun(launch, args, state).await
}
