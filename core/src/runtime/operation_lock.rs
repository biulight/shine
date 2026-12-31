//! Persistent OS locks: waiting or dropping a guard never unlinks another lock.

use super::FileSystemHost;
use anyhow::{Context, Result, bail};
use std::{
    fs::{File, TryLockError},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, Weak},
    time::Duration,
};

pub(super) const APP_LOCK: &str = "app-lifecycle.lock";

pub(super) const SYS_LOCK: &str = "sys-lifecycle.lock";

pub(super) const SHELL_LOCK: &str = "shell-lifecycle.lock";

impl<H: super::FileSystemHost> super::CoreRuntime<H> {
    /// Final self-uninstall also holds the account lock on this runtime.
    pub fn held_locks(&self) -> &HeldLocks {
        &self.held_locks
    }

    pub(super) async fn acquire_reviewed_operation(
        &self,
        approval: &crate::plan::PlanApprovalV1,
    ) -> Result<super::PrivilegedOperationGuard> {
        self.check_reviewed_outputs(&approval.approved_permissions)
            .await?;
        let guard = self.acquire_app_lifecycle_operation().await?;
        self.check_reviewed_outputs(&approval.approved_permissions)
            .await?;
        Ok(guard)
    }

    pub(super) async fn acquire_shell_lifecycle_operation(
        &self,
    ) -> Result<super::PrivilegedOperationGuard> {
        self.io()
            .acquire_operation_lock(&self.context().shine_dir.join(SHELL_LOCK))
            .await
    }

    pub(super) async fn acquire_sys_lifecycle_operation(
        &self,
    ) -> Result<super::PrivilegedOperationGuard> {
        self.io()
            .acquire_operation_lock(&self.context().shine_dir.join(SYS_LOCK))
            .await
    }

    pub(super) async fn acquire_app_lifecycle_operation(
        &self,
    ) -> Result<super::PrivilegedOperationGuard> {
        self.io()
            .acquire_operation_lock(&self.context().shine_dir.join(APP_LOCK))
            .await
    }
}

/// Check native locks across successive waits. The caller retains the
/// returned guards. Observations expire with the last owning handle.
#[derive(Default, Clone)]
pub struct HeldLocks(Arc<Mutex<Vec<HeldLock>>>);

/// A blocking publisher can outlive the future that submitted it. Pin the
/// native handles, including earlier domain locks, until publication finishes.
pub struct PublicationLocks {
    held: HeldLocks,
    _files: Vec<Arc<File>>,
}

impl PublicationLocks {
    pub fn verify(&self) -> Result<()> {
        self.held.verify()
    }
}

struct HeldLock {
    path: PathBuf,
    file: Weak<File>,
    waited: bool,
    stale: bool,
}

impl HeldLocks {
    pub(super) fn holds(&self, path: &Path) -> bool {
        self.0
            .lock()
            .unwrap()
            .iter()
            .any(|lock| lock.path == path && lock.file.strong_count() != 0 && !lock.stale)
    }

    pub async fn acquire_for_publication(&self, path: &Path) -> Result<PublicationLocks> {
        let _guard = self.acquire(&super::RealHost, path).await?;
        let files = self
            .0
            .lock()
            .unwrap()
            .iter()
            .rev()
            .filter_map(|lock| lock.file.upgrade())
            .collect();
        Ok(PublicationLocks {
            held: self.clone(),
            _files: files,
        })
    }

    pub async fn acquire(
        &self,
        host: &impl FileSystemHost,
        path: &Path,
    ) -> Result<super::PrivilegedOperationGuard> {
        self.verify()?;
        let (guard, file) = host.acquire_tracked_lock_with_wait(path).await?;
        if let Some((file, waited)) = file {
            self.track(path, file, waited);
        }
        self.verify()?;
        Ok(guard)
    }

    /// A non-file observation made before acquisition needs refreshing after
    /// contention. Released guards must not affect a subsequent attempt.
    pub fn waited(&self) -> bool {
        self.0
            .lock()
            .unwrap()
            .iter()
            .any(|lock| lock.waited && lock.file.strong_count() != 0)
    }

    fn track(&self, path: &Path, file: Weak<File>, waited: bool) {
        let mut locks = self.0.lock().unwrap();
        locks.retain(|lock| lock.file.strong_count() != 0);
        locks.push(HeldLock {
            path: path.to_owned(),
            file,
            waited,
            stale: false,
        });
    }

    pub fn verify(&self) -> Result<()> {
        for lock in self.0.lock().unwrap().iter_mut() {
            if let Some(file) = lock.file.upgrade() {
                // A per-file failure must not authorize the next file.
                if lock.stale || verify_held_file(&lock.path, &file, "lifecycle lock").is_err() {
                    lock.stale = true;
                    bail!("lifecycle lock changed; retry the command");
                }
            }
        }
        Ok(())
    }
}

pub(super) async fn acquire_tracked(
    path: &Path,
) -> Result<(super::PrivilegedOperationGuard, Option<(Weak<File>, bool)>)> {
    let (file, waited) = acquire_with_timeout(path, Duration::from_secs(30)).await?;
    let file = Arc::new(file);
    let weak = Arc::downgrade(&file);
    Ok((Box::new(file), Some((weak, waited))))
}

pub(super) async fn acquire(path: &Path) -> Result<super::PrivilegedOperationGuard> {
    Ok(acquire_observed(path).await?.0)
}

pub(super) async fn acquire_observed(
    path: &Path,
) -> Result<(super::PrivilegedOperationGuard, bool)> {
    let (file, waited) = acquire_with_timeout(path, Duration::from_secs(30)).await?;
    Ok((Box::new(file), waited))
}

async fn acquire_with_timeout(path: &Path, timeout: Duration) -> Result<(File, bool)> {
    let lock_path = path.to_path_buf();
    let file = tokio::task::spawn_blocking(move || -> Result<std::fs::File> {
        let path = &lock_path;
        crate::persist::check_lock_file(path, "operation")?;
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).context("creating operation lock directory")?;
        }
        let mut options = std::fs::OpenOptions::new();
        options.read(true).write(true).create(true).truncate(false);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options
                .mode(0o600)
                .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            options.custom_flags(0x0020_0000); // FILE_FLAG_OPEN_REPARSE_POINT
        }
        let file = options.open(path).context("opening operation lock")?;
        if !file.metadata()?.is_file() {
            bail!("operation lock must be a regular file");
        }
        Ok(file)
    })
    .await??;
    wait_for_lock(path, file, timeout).await
}

async fn wait_for_lock(path: &Path, file: File, timeout: Duration) -> Result<(File, bool)> {
    let mut waited = false;
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        match file.try_lock() {
            Ok(()) => {
                verify_held_file(path, &file, "operation lock")?;
                return Ok((file, waited));
            }
            Err(TryLockError::WouldBlock) => {
                waited = true;
                if tokio::time::Instant::now() >= deadline {
                    bail!("timed out waiting for operation lock");
                }
                tokio::time::sleep_until(
                    deadline.min(tokio::time::Instant::now() + Duration::from_millis(50)),
                )
                .await;
            }
            Err(TryLockError::Error(error)) => {
                return Err(error).context("acquiring operation lock");
            }
        }
    }
}

// Entries can be replaced while waiting for a lock or an external program.
pub(super) fn verify_held_file(path: &Path, file: &std::fs::File, label: &str) -> Result<()> {
    use cap_fs_ext::MetadataExt;
    use cap_std::fs::File;
    crate::persist::check_lock_file(path, "operation")?;
    let held = File::from_std(file.try_clone()?).metadata()?;
    let current = File::from_std(std::fs::File::open(path)?).metadata()?;
    anyhow::ensure!(
        held.nlink() == 1 && (held.dev(), held.ino()) == (current.dev(), current.ino()),
        "{label} changed; retry"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn mirror_lock_must_not_alias_another_file_or_change_while_waiting() {
        let root = std::env::temp_dir().join(format!("shine-lock-test-{}", uuid::Uuid::new_v4()));
        let path = root.join("operation.lock");
        std::fs::create_dir_all(root.join("overlay")).unwrap();
        let target = root.join("overlay/file");
        std::fs::write(&target, b"keep").unwrap();
        std::fs::hard_link(&target, &path).unwrap();
        assert!(acquire(&path).await.is_err());
        std::fs::remove_file(&path).unwrap();
        let file = std::fs::File::create(&path).unwrap();
        std::fs::rename(&path, root.join("old.lock")).unwrap();
        std::fs::write(&path, b"replacement").unwrap();
        assert!(verify_held_file(&path, &file, "operation lock").is_err());
        assert_eq!(std::fs::read(target).unwrap(), b"keep");
        drop(file);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn stage46_lock_replacement_invalidates_only_the_current_guard() {
        let root = std::env::temp_dir().join(format!("shine-lock-test-{}", uuid::Uuid::new_v4()));
        let path = root.join(APP_LOCK);
        let old = root.join("old.lock");
        let locks = HeldLocks::default();
        let guard = locks
            .acquire(&crate::runtime::RealHost, &path)
            .await
            .unwrap();
        locks.verify().unwrap();
        std::fs::rename(&path, &old).unwrap();
        std::fs::write(&path, b"replacement").unwrap();
        assert!(locks.verify().is_err());
        std::fs::rename(&old, &path).unwrap();
        assert!(locks.verify().is_err());
        drop(guard);
        let next = locks
            .acquire(&crate::runtime::RealHost, &path)
            .await
            .unwrap();
        locks.verify().unwrap();
        drop(next);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    async fn f16_contention_expires_with_the_last_publication_handle() {
        let root = std::env::temp_dir().join(format!("shine-wait-{}", uuid::Uuid::new_v4()));
        let path = root.join(APP_LOCK);
        let holder = acquire(&path).await.unwrap();
        let next = File::options().write(true).open(&path).unwrap();
        let mut request = Box::pin(wait_for_lock(&path, next, Duration::from_secs(5)));
        // The first poll has reached WouldBlock, regardless of scheduler speed.
        std::future::poll_fn(|cx| {
            assert!(request.as_mut().poll(cx).is_pending());
            std::task::Poll::Ready(())
        })
        .await;
        drop(holder);
        let (file, waited) = request.await.unwrap();
        let guard = Arc::new(file);
        let held = HeldLocks::default();
        held.track(&path, Arc::downgrade(&guard), waited);
        let publication = held
            .acquire_for_publication(&root.join("config.lock"))
            .await
            .unwrap();
        drop(guard);
        assert!(held.waited());
        drop(publication);
        let retry = held
            .acquire(&crate::runtime::RealHost, &path)
            .await
            .unwrap();
        assert!(!held.waited());
        drop(retry);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    async fn timeout_preserves_the_holder_and_release_keeps_the_same_lock_file() {
        let root = std::env::temp_dir().join(format!("shine-lock-test-{}", uuid::Uuid::new_v4()));
        let path = root.join("operation.lock");
        let first = acquire(&path).await.unwrap();
        assert!(acquire_with_timeout(&path, Duration::ZERO).await.is_err());
        assert!(path.is_file());
        drop(first);
        let second = acquire(&path).await.unwrap();
        assert!(acquire_with_timeout(&path, Duration::ZERO).await.is_err());
        drop(second);
        assert!(path.is_file());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    async fn process_exit_releases_the_lock_without_stale_reclamation() {
        const CHILD: &str = "SHINE_TEST_LOCK_CHILD";
        const CONTENDER: &str = "SHINE_TEST_LOCK_CONTENDER";
        if let Some(path) = std::env::var_os(CHILD) {
            if std::env::var_os(CONTENDER).is_some() {
                assert!(
                    acquire_with_timeout(Path::new(&path), Duration::ZERO)
                        .await
                        .is_err()
                );
                return;
            }
            let _guard = acquire(Path::new(&path)).await.unwrap();
            // Deliberately skip Rust destructors to model a terminated worker.
            std::process::exit(0);
        }
        let root = std::env::temp_dir().join(format!("shine-lock-exit-{}", uuid::Uuid::new_v4()));
        let path = root.join("operation.lock");
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "runtime::operation_lock::tests::process_exit_releases_the_lock_without_stale_reclamation"])
            .env(CHILD, &path)
            .status().unwrap();
        assert!(status.success());
        let guard = acquire_with_timeout(&path, Duration::ZERO).await.unwrap();
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "runtime::operation_lock::tests::process_exit_releases_the_lock_without_stale_reclamation"])
            .env(CHILD, &path)
            .env(CONTENDER, "1")
            .status().unwrap();
        assert!(
            status.success(),
            "a child process stole the live parent's lock"
        );
        drop(guard);
        std::fs::remove_dir_all(root).unwrap();
    }
}
