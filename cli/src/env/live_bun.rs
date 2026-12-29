//! Receipt-prepared Bun launch; no workspace discovery or nested Shine invocation.
use super::workspace::{command_builder, finish_command_status, resolve_explicit_values};
use crate::{config::Config, lifecycle_plan::RuntimeDirectory};
use anyhow::{Context, Result};
use std::{
    collections::BTreeMap,
    ffi::OsString,
    path::{Path, PathBuf},
};
use zeroize::Zeroize;

// Both Bun routes preserve the script spelling (including aliases and
// parent components). Its directory can change independently of --config-dir.
pub(super) struct BunLaunchPaths {
    installation: RuntimeDirectory,
    script: PathBuf,
    target: Option<(PathBuf, RuntimeDirectory)>,
}

impl BunLaunchPaths {
    pub(super) fn capture(installation: RuntimeDirectory, script: &Path) -> Result<Self> {
        let target = match script.canonicalize() {
            Ok(path) => {
                let parent = path.parent().unwrap_or(&path);
                let directory = RuntimeDirectory::capture(parent, Default::default())?;
                Some((path, directory))
            }
            // An identical manual env run can pass a Bun option or package
            // name instead of an installed script. Leave its lookup to Bun.
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(error) => return Err(error.into()),
        };
        Ok(Self {
            installation,
            script: script.to_owned(),
            target,
        })
    }

    pub(super) fn verify(self) -> Result<()> {
        self.installation.verify()?;
        // An atomic refresh in the same directory can change the file inode.
        let unchanged = match (self.target, self.script.canonicalize()) {
            (Some((path, directory)), Ok(current)) => current == path && directory.verify().is_ok(),
            (None, Err(error)) => error.kind() == std::io::ErrorKind::NotFound,
            _ => false,
        };
        anyhow::ensure!(unchanged, "Bun script location changed; retry the command");
        Ok(())
    }
}

pub(crate) async fn run_declared_bun(
    launch: shine_core::runtime::LiveBunLaunch,
    args: &[OsString],
    state: RuntimeDirectory,
) -> Result<()> {
    let paths = BunLaunchPaths::capture(state, &launch.script)?;
    let mut explicit = if launch.env.is_empty() {
        super::workspace::SensitiveValues::default()
    } else {
        let config = Config::load_read_only().await?;
        super::workspace::check_declared_bun(&config, &launch.env)?;
        resolve_explicit_values(&config, &launch.env).await?
    };
    let mut command = vec![
        OsString::from("bun"),
        OsString::from(launch.dependencies.install_arg()),
        launch.script.into_os_string(),
    ];
    command.extend_from_slice(args);
    // Project decryption may have waited after both render locks were
    // released. A peer can refresh the script in the same installation.
    paths.verify()?;
    let result = launch_status(&command, &explicit).await;
    explicit.zeroize();
    match result {
        Ok(status) => finish_command_status(status),
        Err(error)
            if error
                .downcast_ref::<std::io::Error>()
                .is_some_and(|error| error.kind() == std::io::ErrorKind::NotFound) =>
        {
            eprintln!("shine: Bun was not found on PATH. Install Bun from https://bun.sh");
            std::process::exit(127);
        }
        Err(error) => Err(error),
    }
}

async fn launch_status(
    command: &[OsString],
    explicit: &BTreeMap<String, String>,
) -> Result<std::process::ExitStatus> {
    #[cfg(unix)]
    let mut signals = [
        tokio::signal::unix::signal(tokio::signal::unix::SignalKind::interrupt())?,
        tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?,
        tokio::signal::unix::signal(tokio::signal::unix::SignalKind::hangup())?,
    ];
    let mut child = command_builder(command, &BTreeMap::new(), false, explicit)?
        .kill_on_drop(true)
        .spawn()
        .context("starting Bun")?;
    #[cfg(unix)]
    loop {
        let [interrupt, terminate, hangup] = &mut signals;
        let signal = tokio::select! {
            status = child.wait() => return status.context("waiting for Bun"),
            _ = interrupt.recv() => libc::SIGINT,
            _ = terminate.recv() => libc::SIGTERM,
            _ = hangup.recv() => libc::SIGHUP,
        };
        if let Some(pid) = child.id() {
            // The child keeps the caller's foreground process group/terminal.
            // Also relay signals sent to the waiting Shine PID alone. No new
            // process group or descendant-containment contract is introduced.
            unsafe {
                libc::kill(pid as libc::pid_t, signal);
            }
        }
    }
    #[cfg(not(unix))]
    child.wait().await.context("waiting for Bun")
}
