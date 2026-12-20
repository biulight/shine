//! One preflighted destination and a proof of the locks held for its publication.
use super::{Config, ConfigInput};
use crate::{lifecycle_plan::RuntimeDirectory, persist::OutputPath};
use anyhow::{Context, Result, ensure};
use shine_core::runtime::{HeldLocks, PublicationLocks};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

#[derive(Debug, Clone)]
pub(crate) struct ConfigTarget {
    output: OutputPath,
    runtime: RuntimeDirectory,
}

#[derive(Clone)]
pub(crate) struct ConfigWriteGuard {
    target: ConfigTarget,
    locks: Arc<PublicationLocks>,
}

impl Config {
    pub(crate) fn write_runtime(&self) -> Result<RuntimeDirectory> {
        if let Some(runtime) = &self.write_runtime {
            runtime.verify()?;
            Ok(runtime.clone())
        } else {
            RuntimeDirectory::capture(self.shine_dir(), Default::default())
        }
    }

    pub(crate) fn config_target(&self, path: &Path) -> Result<ConfigTarget> {
        let state = self.shine_dir();
        let output = if path == state.join(super::GLOBAL_CONFIG_FILE) {
            OutputPath::new(state, path)?
        } else {
            ConfigTarget::env_output(state, path)?
        };
        ConfigTarget::checked(output, self.write_runtime()?)
    }
}

impl ConfigTarget {
    pub(super) fn env_target(state: &Path, path: &Path) -> Result<Self> {
        Self::checked(
            Self::env_output(state, path)?,
            RuntimeDirectory::capture(state, Default::default())?,
        )
    }

    fn env_output(state: &Path, path: &Path) -> Result<OutputPath> {
        if path == state.join(super::PROJECT_ENV_FILE) {
            OutputPath::new(state, path)
        } else {
            crate::persist::external_output(state, path)
        }
    }

    fn checked(output: OutputPath, runtime: RuntimeDirectory) -> Result<Self> {
        sidecar(&output.resolved)?;
        Ok(Self { output, runtime })
    }

    pub(crate) fn verify(&self) -> Result<()> {
        self.output.verify()?;
        self.runtime.verify()?;
        sidecar(&self.output.resolved)?;
        Ok(())
    }

    pub(crate) async fn lock(&self) -> Result<ConfigWriteGuard> {
        self.lock_tracked(&HeldLocks::default()).await
    }

    pub(crate) async fn lock_tracked(&self, held: &HeldLocks) -> Result<ConfigWriteGuard> {
        held.verify()?;
        self.verify()?;
        // The target parent must exist independently of where the lock lives.
        let parent = self
            .output
            .resolved
            .parent()
            .context("write target has no parent")?;
        if !parent.is_dir() {
            tokio::fs::create_dir_all(parent).await?;
            self.verify()?;
        }
        let locks = held
            .acquire_for_publication(&sidecar(&self.output.resolved)?)
            .await?;
        let guard = ConfigWriteGuard {
            target: self.clone(),
            locks: Arc::new(locks),
        };
        guard.verify()?;
        Ok(guard)
    }
}

impl ConfigWriteGuard {
    pub(crate) fn verify(&self) -> Result<()> {
        self.target.verify()?;
        self.locks.verify()
    }

    pub(crate) fn verify_for(&self, config: &Config, path: &Path) -> Result<()> {
        self.verify()?;
        let selected = config.config_target(path)?;
        ensure!(
            self.target.output.state() == selected.output.state()
                && self.target.output.declared() == selected.output.declared()
                && self.target.output.resolved == selected.output.resolved,
            "configuration guard belongs to another runtime or target"
        );
        Ok(())
    }

    pub(crate) async fn replace(
        &self,
        input: ConfigInput,
        contents: impl AsRef<[u8]> + Send + 'static,
    ) -> Result<()> {
        self.replace_checked(input, contents, || Ok(())).await
    }

    pub(crate) async fn replace_checked(
        &self,
        input: ConfigInput,
        contents: impl AsRef<[u8]> + Send + 'static,
        verify: impl Fn() -> Result<()> + Send + 'static,
    ) -> Result<()> {
        // Match OutputPath's anchoring without normalizing directory aliases.
        let declared = if input.path.is_absolute() {
            input.path.clone()
        } else {
            std::env::current_dir()?.join(&input.path)
        };
        ensure!(
            self.target.output.declared() == declared,
            "configuration input does not match the locked target"
        );
        self.publish(contents, input.contents.is_some(), move || {
            input.verify_sync()?;
            verify()
        })
        .await
    }

    /// Self removal preserves the existing Windows security descriptor and
    /// streams. ReplaceFile can present the original at its backup name.
    pub(crate) async fn rewrite_existing(
        &self,
        contents: Vec<u8>,
        verify: impl Fn(&Path) -> Result<()> + Send + 'static,
    ) -> Result<()> {
        let guard = self.clone();
        crate::persist::write_private_checked(
            &self.target.output.resolved,
            contents,
            true,
            Some(0o600),
            move |original| {
                guard.verify()?;
                verify(original)
            },
        )
        .await
    }

    pub(super) async fn publish(
        &self,
        contents: impl AsRef<[u8]> + Send + 'static,
        replace: bool,
        verify: impl Fn() -> Result<()> + Send + 'static,
    ) -> Result<()> {
        let guard = self.clone();
        crate::persist::write_checked(
            &self.target.output.resolved,
            contents,
            replace,
            true,
            move || {
                guard.verify()?;
                verify()
            },
        )
        .await
    }
}

// Retain the existing per-target protocol until every writer switches together.
fn sidecar(path: &Path) -> Result<PathBuf> {
    let lock = path.with_file_name(lock_name(path)?);
    crate::persist::check_lock_file(&lock, "configuration")?;
    Ok(lock)
}

fn lock_name(path: &Path) -> Result<std::ffi::OsString> {
    let name = path.file_name().context("write target has no filename")?;
    let mut lock = std::ffi::OsString::from(".");
    lock.push(name);
    lock.push(".shine.lock");
    Ok(lock)
}

#[cfg(test)]
pub(crate) async fn lock_target(
    path: &Path,
) -> Result<shine_core::runtime::PrivilegedOperationGuard> {
    use shine_core::runtime::{FileSystemHost, RealHost};
    let parent = path.parent().context("write target has no parent")?;
    tokio::fs::create_dir_all(parent).await?;
    // Canonical parent makes directory aliases share the same persistent OS lock.
    let parent = tokio::fs::canonicalize(parent).await?;
    RealHost
        .acquire_operation_lock(&parent.join(lock_name(path)?))
        .await
}

#[cfg(test)]
mod tests {
    use crate::config::{
        Config, ConfigTarget,
        test_util::{isolated_runtime, make_temp_dir},
    };
    use shine_core::runtime::{HeldLocks, RealHost};
    use std::fs;

    #[tokio::test]
    async fn f16_save_locked_reuses_only_the_reviewed_runtime_and_target() {
        let root = make_temp_dir().await;
        let config = Config::new_for_test(&root);
        let target = config.config_target(config.config_path()).unwrap();
        let guard = target.lock().await.unwrap();
        let other = Config::new_for_test(&root.join("other"));
        assert!(other.save_locked(&guard).await.is_err());
        assert!(!other.shine_dir().exists());
        let wrong = config
            .config_target(&root.join("shine.env.toml"))
            .unwrap()
            .lock()
            .await
            .unwrap();
        assert!(config.save_locked(&wrong).await.is_err());
        assert!(!config.config_path().exists());
        tokio::time::timeout(
            std::time::Duration::from_secs(3),
            config.save_locked(&guard),
        )
        .await
        .expect("nested save tried to reacquire the sidecar")
        .unwrap();
        assert!(config.config_path().is_file());
        assert!(!root.join("config-write.lock").exists());
        guard.verify().unwrap();
        drop((guard, wrong));
        fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    async fn f16_staging_rechecks_the_input_and_retained_domain_lock() {
        // The checked writer asks for the bytes after its first check and
        // before its final publication check, on the blocking worker.
        struct DuringStage(std::path::PathBuf);
        impl AsRef<[u8]> for DuringStage {
            fn as_ref(&self) -> &[u8] {
                fs::rename(&self.0, self.0.with_extension("saved")).unwrap();
                fs::write(&self.0, b"concurrent").unwrap();
                b"unexpected"
            }
        }
        for swap_lock in [false, true] {
            let root = make_temp_dir().await;
            let path = root.join("config.toml");
            fs::write(&path, b"# keep").unwrap();
            let outer = root.join("self-install.lock");
            let held = HeldLocks::default();
            let _outer = held.acquire(&RealHost, &outer).await.unwrap();
            let guard = Config::new_for_test(&root)
                .config_target(&path)
                .unwrap()
                .lock_tracked(&held)
                .await
                .unwrap();
            let input = super::ConfigInput::capture(&path).await.unwrap();
            let swap = if swap_lock { outer } else { path.clone() };
            let err = guard.replace(input, DuringStage(swap)).await.unwrap_err();
            assert!(format!("{err:#}").contains(if swap_lock {
                "lock changed"
            } else {
                "configuration changed"
            }));
            assert_eq!(
                fs::read(&path).unwrap(),
                if swap_lock {
                    b"# keep".as_slice()
                } else {
                    b"concurrent"
                }
            );
            assert!(!fs::read_dir(&root).unwrap().any(|p| {
                p.unwrap()
                    .file_name()
                    .to_string_lossy()
                    .starts_with(".shine-write-")
            }));
            drop((guard, _outer));
            fs::remove_dir_all(root).unwrap();
        }
    }

    #[tokio::test]
    async fn f16_save_rejects_same_path_runtime_replacement_after_load() {
        assert_replaced_runtime_rejected(false).await;
        #[cfg(unix)]
        if unsafe { libc::geteuid() } != 0 {
            assert_replaced_runtime_rejected(true).await;
        }
    }

    async fn assert_replaced_runtime_rejected(search_only: bool) {
        let root = make_temp_dir().await;
        let _env = isolated_runtime(&root);
        let state = root.join("state");
        let path = state.join("config.toml");
        fs::create_dir(&state).unwrap();
        fs::write(&path, "# original\n").unwrap();
        #[cfg(unix)]
        let permissions = |mode| {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&state, fs::Permissions::from_mode(mode)).unwrap();
        };
        #[cfg(unix)]
        if search_only {
            permissions(0o100);
        }
        let loaded = Config::load_global_runtime_for_dry_run().await;
        #[cfg(unix)]
        if search_only {
            permissions(0o700);
        }
        let mut config = loaded.unwrap();
        config.last_cleared_schema_version = Some(2);
        fs::rename(&state, root.join("old")).unwrap();
        fs::create_dir(&state).unwrap();
        fs::write(&path, "# original\n").unwrap();
        let result = config.save().await;
        assert!(
            result.is_err(),
            "saved to a different runtime (search only: {search_only})"
        );
        assert_eq!(fs::read(&path).unwrap(), b"# original\n");
        assert!(!state.join(".config.toml.shine.lock").exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    async fn f16_project_target_rejects_replaced_runtime_before_locking() {
        let root = make_temp_dir().await;
        let state = root.join("state");
        fs::create_dir(&state).unwrap();
        let path = root.join("project/shine.env.toml");
        let target = ConfigTarget::env_target(&state, &path).unwrap();
        fs::rename(&state, root.join("old")).unwrap();
        fs::create_dir(&state).unwrap();
        assert!(target.lock().await.is_err());
        assert!(!path.parent().unwrap().exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    async fn f16_replaced_sidecar_cannot_authorize_publication() {
        let root = make_temp_dir().await;
        let path = root.join("config.toml");
        let lock = root.join(".config.toml.shine.lock");
        let target = Config::new_for_test(&root).config_target(&path).unwrap();
        let guard = target.lock().await.unwrap();
        fs::rename(&lock, root.join("old.lock")).unwrap();
        fs::write(&lock, b"other").unwrap();
        let result = guard
            .publish(b"unexpected".to_vec(), false, || Ok(()))
            .await;
        drop(guard);
        assert!(result.is_err() && !path.exists());
        assert_eq!(fs::read(lock).unwrap(), b"other");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn f16_cancelled_save_keeps_the_lock_until_blocking_publication_finishes() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .max_blocking_threads(1)
            .build()
            .unwrap();
        runtime.block_on(async {
            let root = make_temp_dir().await;
            let path = root.join("config.toml");
            let target = Config::new_for_test(&root).config_target(&path).unwrap();
            let held = HeldLocks::default();
            let lifecycle = root.join("proxy-lifecycle.lock");
            let outer = held.acquire(&RealHost, &lifecycle).await.unwrap();
            let guard = target.lock_tracked(&held).await.unwrap();
            let probes = [root.join(".config.toml.shine.lock"), lifecycle]
                .map(|path| fs::File::options().write(true).open(path).unwrap());
            let (release, wait) = std::sync::mpsc::channel();
            let (started, ready) = tokio::sync::oneshot::channel();
            let blocker = tokio::task::spawn_blocking(move || {
                started.send(()).unwrap();
                let _ = wait.recv();
            });
            ready.await.unwrap();
            // Poll through submission to the only blocking worker, then cancel the waiter.
            {
                let mut write = Box::pin(guard.publish(b"complete".to_vec(), false, || Ok(())));
                std::future::poll_fn(|cx| {
                    assert!(write.as_mut().poll(cx).is_pending());
                    std::task::Poll::Ready(())
                })
                .await;
            }
            drop((guard, outer));
            let while_queued = probes.each_ref().map(fs::File::try_lock);
            release.send(()).unwrap();
            blocker.await.unwrap();
            tokio::task::spawn_blocking(|| ()).await.unwrap();
            for (probe, result) in probes.into_iter().zip(while_queued) {
                assert!(matches!(result, Err(fs::TryLockError::WouldBlock)));
                probe.try_lock().unwrap();
            }
            assert_eq!(fs::read(path).unwrap(), b"complete");
            fs::remove_dir_all(root).unwrap();
        });
    }
}
