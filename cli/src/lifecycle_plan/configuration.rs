//! Bind approval to the files behind the resolved settings, including absent inputs.
use crate::config::{Config, ConfigInput, EnvLayerKind};
use anyhow::{Context, Result, ensure};
use shine_core::{digest::sha256_hex, plan::SnapshotDigestV1, runtime::ConfigurationCheck};
use std::{
    future::Future,
    path::PathBuf,
    pin::Pin,
    sync::atomic::{AtomicBool, Ordering},
};

pub(super) struct VerifiedConfig {
    // The CLI continues to display just the active config file's version.
    pub display: String,
    pub revision: String,
    pub inputs: Inputs,
}

// Share the first observed directory handle across all domains of one
// review. A fresh installation may create it when taking its first lock.
pub(crate) type RuntimeIdentity = std::sync::Arc<std::sync::OnceLock<same_file::Handle>>;

pub(super) struct Inputs {
    files: Vec<(PathBuf, String)>,
    managed_overlay: Option<(PathBuf, bool)>,
    roots: Vec<(PathBuf, PathBuf)>,
    sys_records_only: bool,
    pub(super) state: RuntimeDirectory,
}

#[derive(Clone, Debug)]
pub(crate) struct RuntimeDirectory {
    path: PathBuf,
    resolved: PathBuf,
    pub(super) identity: RuntimeIdentity,
}

impl RuntimeDirectory {
    const CHANGED: &'static str =
        "runtime directory changed after configuration review; retry the command";
    pub(crate) fn capture(path: &std::path::Path, identity: RuntimeIdentity) -> Result<Self> {
        let path = std::path::absolute(path)?;
        let resolved = crate::persist::resolve_output_directory(&path)?;
        let state = Self {
            path,
            resolved,
            identity,
        };
        state.observe_directory()?;
        Ok(state)
    }

    pub(crate) fn verify(&self) -> Result<()> {
        ensure!(
            crate::persist::resolve_output_directory(&self.path)? == self.resolved,
            Self::CHANGED
        );
        self.observe_directory()
    }

    pub(crate) fn resolved(&self) -> &std::path::Path {
        &self.resolved
    }

    fn observe_directory(&self) -> Result<()> {
        let opened = directory_handle(&self.path);
        let current = match opened {
            Ok(handle) => handle,
            Err(error)
                if error.kind() == std::io::ErrorKind::NotFound
                    && self.identity.get().is_none() =>
            {
                return Ok(());
            }
            Err(error) => return Err(error).context(Self::CHANGED),
        };
        if let Err(handle) = self.identity.set(current) {
            ensure!(self.identity.get() == Some(&handle), Self::CHANGED);
        }
        Ok(())
    }
}

pub(crate) fn directory_handle(path: &std::path::Path) -> std::io::Result<same_file::Handle> {
    // A long-lived Windows directory capability can prevent renames.
    // Observe with ordinary sharing instead. On Unix require a directory
    // even if a special file appeared since path resolution.
    #[cfg(windows)]
    let opened = same_file::Handle::from_path(path);
    #[cfg(unix)]
    let opened = {
        use std::os::unix::fs::OpenOptionsExt;
        // Identifying a directory must not require listing its entries.
        let open = |flags| {
            std::fs::File::options()
                .read(true)
                .custom_flags(libc::O_DIRECTORY | flags)
                .open(path)
        };
        let file = open(0);
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        let file = match file {
            Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
                #[cfg(target_os = "linux")]
                let flags = libc::O_PATH;
                #[cfg(target_os = "macos")]
                let flags = libc::O_SEARCH;
                open(flags)
            }
            result => result,
        };
        file.and_then(same_file::Handle::from_file)
    };
    opened
}

fn file_version(input: &ConfigInput) -> String {
    match &input.contents {
        Some(text) => format!("present:{}", sha256_hex(text.as_bytes())),
        None => "missing".to_owned(),
    }
}

// A retired source root may now be a regular file. Still bind its resolved path.
fn source_path(path: &std::path::Path, sys_records_only: bool) -> std::io::Result<PathBuf> {
    if sys_records_only && path.symlink_metadata().is_ok_and(|m| m.is_file()) {
        return path.canonicalize();
    }
    crate::persist::resolve_output_directory(path)
}

impl ConfigurationCheck for Inputs {
    fn verify(&self) -> Pin<Box<dyn Future<Output = Result<()>> + Send + '_>> {
        Box::pin(async move {
            self.state.verify()?;
            // A managed checkout can appear for the first time without an Env file.
            if let Some((path, expected)) = &self.managed_overlay {
                if let Some(state) = path.parent() {
                    crate::git_pull::recovery::check_pending(state)?;
                }
                let present = Config::managed_overlay_present(path)?;
                ensure!(
                    present == *expected,
                    "configuration changed during overlay selection; retry the command"
                );
            }
            for (path, expected) in &self.roots {
                ensure!(
                    source_path(path, self.sys_records_only)? == *expected,
                    "preset source changed after review; retry the command"
                );
            }
            for (path, expected) in &self.files {
                ensure!(
                    file_version(&ConfigInput::capture(path).await?) == *expected,
                    "configuration changed at {}; retry the command",
                    crate::output::escape_controls(&path.display().to_string())
                );
            }
            Ok(())
        })
    }
}

// Live and final self-removal can recheck the user's files and source roots
// locally, without starting Git while holding locks.
pub(crate) async fn local_config_check(
    config: &Config,
) -> Result<(Box<dyn ConfigurationCheck>, RuntimeDirectory)> {
    let inputs = capture_inputs(config, Default::default(), false).await?;
    let state = inputs.state.clone();
    Ok((Box::new(inputs), state))
}

async fn capture_inputs(
    config: &Config,
    identity: RuntimeIdentity,
    sys_records_only: bool,
) -> Result<Inputs> {
    let state = RuntimeDirectory::capture(config.shine_dir(), identity)?;
    let mut files = config
        .config_inputs
        .iter()
        .map(|input| (input.path.clone(), file_version(input)))
        .collect::<Vec<_>>();
    let active = config.config_path();
    if !files.iter().any(|(path, _)| path == active) {
        // Programmatically constructed configs can omit the active file.
        files.push((
            active.to_owned(),
            file_version(&ConfigInput::capture(active).await?),
        ));
    }
    let overlay = config.checked_presets_overlay_dir()?;
    let managed_overlay = config.active_overlay_git_source().map(|(_, _, dir)| {
        (
            dir.to_owned(),
            if config.env_layers.is_empty() {
                overlay.is_some()
            } else {
                config
                    .env_layers
                    .iter()
                    .any(|l| l.kind == EnvLayerKind::Overlay)
            },
        )
    });
    if let Some((dir, true)) = &managed_overlay
        && Config::managed_overlay_present(&dir.join(".git"))?
    {
        // A relink or sync can reuse both the directory and identical Env bytes.
        // The local Git config holds origin and the verified selector/commit.
        let path = dir.join(".git/config");
        let version = file_version(&ConfigInput::capture(&path).await?);
        files.push((path, version));
    }
    // Even roots excluded from development trust (e.g. a detached mirror)
    // must not be redirected between review and execution.
    let roots = config
        .is_external_presets
        .then(|| config.presets_dir())
        .into_iter()
        .chain(overlay)
        .map(|path| {
            let path = std::path::absolute(path)?;
            Ok((path.clone(), source_path(&path, sys_records_only)?))
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(Inputs {
        sys_records_only,
        state,
        files,
        roots,
        managed_overlay,
    })
}

pub(super) async fn verified_config(
    config: &Config,
    identity: RuntimeIdentity,
    sys_records_only: bool,
) -> Result<VerifiedConfig> {
    let active = config.config_path();
    let inputs = capture_inputs(config, identity, sys_records_only).await?;
    inputs.verify().await?;

    let mut revision = SnapshotDigestV1::builder("shine-cli-config-v1");
    revision.add_observation("active", active.as_os_str().as_encoded_bytes())?;
    revision.add_observation(
        "runtime",
        inputs.state.resolved.as_os_str().as_encoded_bytes(),
    )?;
    for (index, (path, resolved)) in inputs.roots.iter().enumerate() {
        revision.add_observation(format!("root:{index}"), path.as_os_str().as_encoded_bytes())?;
        revision.add_observation(
            format!("resolved:{index}"),
            resolved.as_os_str().as_encoded_bytes(),
        )?;
    }
    let mut display = String::new();
    for (index, (path, version)) in inputs.files.iter().enumerate() {
        revision.add_observation(format!("path:{index}"), path.as_os_str().as_encoded_bytes())?;
        revision.add_observation(format!("file:{index}"), version)?;
        if path == active {
            display.clone_from(version);
        }
    }
    Ok(VerifiedConfig {
        display,
        revision: revision.finish().as_hex(),
        inputs,
    })
}

type Observation = shine_core::frontend::UpgradeObservation<shine_core::runtime::RealHost>;

pub(super) struct UpgradeStart {
    current: Observation,
    peers: Vec<Observation>,
    started: AtomicBool,
}

impl UpgradeStart {
    pub(super) fn new(current: Observation, peers: Vec<Observation>) -> Self {
        Self {
            current,
            peers,
            started: AtomicBool::new(false),
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Checkpoint {
    Domain,
    ContendedAction,
    UncontendedAction,
}

struct ApplyInputs {
    config: Inputs,
    state: PathBuf,
    sources: Option<crate::core_runtime::LifecycleSources>,
    grants: Option<Vec<shine_core::trust::TrustGrantV1>>,
    stale: AtomicBool,
    upgrade: Option<UpgradeStart>,
}

pub(super) async fn apply_inputs(
    config: &Config,
    runtime: &shine_core::runtime::CoreRuntime<shine_core::runtime::RealHost>,
    request: &super::LifecyclePlanRequest,
    inputs: Inputs,
    upgrade: Option<UpgradeStart>,
) -> Result<Box<dyn ConfigurationCheck>> {
    use super::LifecyclePlanRequest::{AppRecovery, ShellRecovery, SysRecovery};
    // Only App and Shell recovery bind a preset digest. Recovery does not
    // authorize code, so none of the three plans binds persistent grants.
    let sources = if inputs.sys_records_only {
        None
    } else {
        let sources = crate::core_runtime::LifecycleSources::prepared(
            config,
            runtime,
            request.permits_missing_sources(),
        )?;
        sources.verify().await?;
        Some(sources)
    };
    let check = ApplyInputs {
        config: inputs,
        state: runtime.context().shine_dir.clone(),
        sources,
        grants: (!matches!(request, AppRecovery | ShellRecovery | SysRecovery))
            .then(|| runtime.context().trust_grants.clone()),
        stale: AtomicBool::new(false),
        upgrade,
    };
    check.verify_grants().await?;
    Ok(Box::new(check))
}

impl ApplyInputs {
    fn mark_started(&self) {
        if let Some(upgrade) = &self.upgrade {
            upgrade.started.store(true, Ordering::Relaxed);
        }
    }

    async fn verify_grants(&self) -> Result<()> {
        if let Some(expected) = &self.grants {
            ensure!(
                &crate::trust::load_store_in(&self.state).await?.grants == expected,
                "persistent trust changed after review; retry the command"
            );
        }
        Ok(())
    }

    async fn check(&self, point: Checkpoint) -> Result<()> {
        ensure!(
            !self.stale.load(Ordering::Relaxed),
            "approval inputs changed; retry the command"
        );
        // A per-file failure can be reported and execution can continue. A
        // lighter check must never revive a failed source or trust check.
        let result = async {
            crate::git_pull::recovery::check_pending(&self.state)?;
            if point != Checkpoint::UncontendedAction {
                if let Some(upgrade) = &self.upgrade
                    && !upgrade.started.load(Ordering::Relaxed)
                {
                    for domain in &upgrade.peers {
                        domain.verify().await?;
                    }
                    // Core checks its own Plan at the domain gate. A second
                    // lock wait invalidates that observation too.
                    if point == Checkpoint::ContendedAction {
                        upgrade.current.verify().await?;
                    }
                }
                if let Some(sources) = &self.sources {
                    sources.verify().await?;
                }
            }
            self.config.verify().await?;
            self.verify_grants().await?;
            // Subsequent transactions can see our own committed receipts.
            // Keep checking their inputs without replaying the original batch.
            if point != Checkpoint::Domain {
                self.mark_started();
            }
            Ok(())
        }
        .await;
        if result.is_err() {
            self.stale.store(true, Ordering::Relaxed);
        }
        result
    }
}

impl ConfigurationCheck for ApplyInputs {
    fn record_unlocked_change(&self) {
        self.mark_started();
    }

    fn verify(&self) -> Pin<Box<dyn Future<Output = Result<()>> + Send + '_>> {
        Box::pin(self.check(Checkpoint::Domain))
    }

    fn verify_contended(&self) -> Pin<Box<dyn Future<Output = Result<()>> + Send + '_>> {
        Box::pin(self.check(Checkpoint::ContendedAction))
    }

    fn verify_uncontended(&self) -> Pin<Box<dyn Future<Output = Result<()>> + Send + '_>> {
        Box::pin(self.check(Checkpoint::UncontendedAction))
    }
}

#[cfg(test)]
#[tokio::test]
async fn managed_overlay_pending_switch_invalidates_a_waiting_plan() {
    let state = crate::test_support::make_temp_dir("waiting-plan").await;
    let inputs = Inputs {
        sys_records_only: false,
        state: RuntimeDirectory::capture(&state, Default::default()).unwrap(),
        files: vec![],
        roots: vec![],
        managed_overlay: Some((state.join("overlay"), false)),
    };
    inputs.verify().await.unwrap();
    // A killed switch can leave the mirror absent, just as it was at review.
    std::fs::write(state.join(".shine-overlay-clone-switch.json"), b"{}").unwrap();
    assert!(
        inputs
            .verify()
            .await
            .unwrap_err()
            .to_string()
            .contains("shine preset pull")
    );
    std::fs::remove_dir_all(state).unwrap();
}
