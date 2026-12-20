use super::{Cache, Scope};
use anyhow::{Context, Result, ensure};
use std::{
    fs::{File, OpenOptions, TryLockError},
    path::Path,
};

fn maintenance_output(state: &Path, path: &Path) -> Result<crate::persist::OutputPath> {
    let output = crate::persist::OutputPath::new(state, path)?;
    // The maintenance root can be an alias. Its hash directory must stay
    // directly below that root so other writers can recognize the scope.
    let scope = path.parent().context("missing maintenance scope")?;
    ensure!(
        output.resolved.parent() == Some(crate::persist::resolved_output_path(scope)?.as_path()),
        "maintenance scope directory cannot be redirected"
    );
    Ok(output)
}

/// Nonblocking OS locks. Never unlink a lock file: that would split concurrent users.
pub(super) fn lock(state: &Path, path: &Path) -> Result<File> {
    let output = maintenance_output(state, path)?;
    let path = &output.resolved;
    crate::persist::check_lock_file(path, "maintenance")?;
    std::fs::create_dir_all(path.parent().context("missing maintenance directory")?)?;
    let mut options = OpenOptions::new();
    options.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    output.verify()?;
    let file = options.open(path)?;
    ensure!(
        file.metadata()?.is_file(),
        "maintenance lock is not a regular file"
    );
    file.try_lock()?;
    output.verify()?;
    Ok(file)
}

pub(super) async fn lock_wait(state: &Path, path: &Path) -> Result<File> {
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(2);
    loop {
        match lock(state, path) {
            Ok(file) => return Ok(file),
            Err(error)
                if matches!(error.downcast_ref(), Some(TryLockError::WouldBlock))
                    && tokio::time::Instant::now() < deadline =>
            {
                tokio::time::sleep(std::time::Duration::from_millis(10)).await
            }
            Err(error) => return Err(error),
        }
    }
}

pub(super) async fn load(scope: &Scope) -> Cache {
    // Missing, corrupt, foreign and old-build caches are advisory misses, never gates.
    let path = scope.root.join("checks.json");
    if let Ok(metadata) = tokio::fs::symlink_metadata(&path).await
        && metadata.is_file()
        && metadata.len() <= 1024 * 1024
        && let Ok(bytes) = tokio::fs::read(&path).await
        && let Ok(cache) = serde_json::from_slice::<Cache>(&bytes)
        && cache.schema == 1
        && cache.scope == scope.key
        && cache.build == crate::version::display()
    {
        return cache;
    }
    Cache::new(scope)
}

pub(super) async fn save(scope: &Scope, cache: &Cache) -> Result<()> {
    maintenance_output(&scope.config_dir, &scope.root.join("checks.json"))?
        .write(serde_json::to_vec(cache)?, true, true)
        .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    use tokio::time::{Instant, timeout};

    #[cfg(unix)]
    #[tokio::test]
    async fn f16_maintenance_scope_stays_below_the_selected_maintenance_root() {
        let root = crate::test_support::make_temp_dir("shine-maintenance-directory").await;
        let scope = Scope::new(root.clone(), root.join("home"), None, "linux").unwrap();
        let shared = root.join("shared");
        let other = root.join("other");
        std::fs::create_dir(&shared).unwrap();
        std::fs::create_dir(&other).unwrap();
        std::os::unix::fs::symlink(&shared, root.join("maintenance")).unwrap();
        let path = scope.root.join("state.lock");
        let held = lock(&root, &path).unwrap();
        let physical = std::fs::canonicalize(&path).unwrap();
        assert!(crate::persist::external_output(&root, &physical).is_err());
        save(&scope, &Cache::new(&scope)).await.unwrap();
        drop(held);
        std::fs::rename(&scope.root, root.join("saved")).unwrap();
        std::os::unix::fs::symlink(&other, &scope.root).unwrap();
        assert!(lock(&root, &path).is_err());
        assert!(save(&scope, &Cache::new(&scope)).await.is_err());
        assert_eq!(std::fs::read_dir(other).unwrap().count(), 0);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn self_mirror_blocks_service_maintenance_lock_and_cache() {
        let root = crate::test_support::make_temp_dir("shine-mirror-maintenance").await;
        let scope = Scope::new(root.clone(), root.join("home"), None, "linux").unwrap();
        let mirror = root.join("overlay");
        std::fs::create_dir(&mirror).unwrap();
        std::os::unix::fs::symlink(&mirror, root.join("maintenance")).unwrap();
        assert!(lock(&root, &scope.root.join("worker.lock")).is_err());
        assert!(save(&scope, &Cache::new(&scope)).await.is_err());
        assert_eq!(std::fs::read_dir(&mirror).unwrap().count(), 0);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test(start_paused = true)]
    async fn contention_waits_for_release_and_preserves_the_lock_file() {
        let root = crate::test_support::make_temp_dir("shine-maintenance-lock").await;
        let path = root.join("state.lock");
        let holder = lock(&root, &path).unwrap();
        let waiter = lock_wait(&root, &path);
        tokio::pin!(waiter);
        assert!(
            timeout(Duration::from_millis(30), &mut waiter)
                .await
                .is_err()
        );
        drop(holder);
        let guard = waiter.await.unwrap();
        assert!(matches!(
            lock(&root, &path).unwrap_err().downcast_ref(),
            Some(TryLockError::WouldBlock)
        ));
        drop(guard);
        assert!(path.is_file());
        drop(lock(&root, &path).unwrap());
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[tokio::test(start_paused = true)]
    async fn contention_timeout_and_io_failure_remain_distinct() {
        let root = crate::test_support::make_temp_dir("shine-maintenance-lock-errors").await;
        let path = root.join("state.lock");
        let holder = lock(&root, &path).unwrap();
        let wait_limit = Duration::from_secs(2);
        let start = Instant::now();
        // Allow the final retry to run after the deadline.
        let error = timeout(
            wait_limit + Duration::from_millis(20),
            lock_wait(&root, &path),
        )
        .await
        .expect("lock waiter did not stop after the deadline")
        .unwrap_err();
        assert!(start.elapsed() >= wait_limit);
        assert!(matches!(
            error.downcast_ref(),
            Some(TryLockError::WouldBlock)
        ));
        assert!(path.is_file());
        assert!(matches!(
            lock(&root, &path).unwrap_err().downcast_ref(),
            Some(TryLockError::WouldBlock)
        ));
        let error = lock_wait(&root, &root).await.unwrap_err();
        assert!(error.downcast_ref::<std::io::Error>().is_some());
        drop(holder);
        std::fs::remove_dir_all(&root).unwrap();
    }
}
