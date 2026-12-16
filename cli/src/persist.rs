//! Shared persistence helpers and native path resolution for CLI writes.

pub use shine_core::persist::*;

use anyhow::Result;
use shine_core::runtime::{FileSystemHost, PrivilegedOperationGuard, RealHost};
use std::path::Path;

/// Keep the selected output and persistent lock together across the fresh read
/// and publication. All three registries use a sibling with the .lock extension.
pub(crate) struct RegistryWrite {
    output: OutputPath,
    _guard: PrivilegedOperationGuard,
}

impl RegistryWrite {
    pub(crate) async fn acquire(state: &Path, name: &str) -> Result<Self> {
        let output = OutputPath::new(state, &state.join(name))?;
        let lock = output.related(&output.declared().with_extension("lock"))?;
        check_lock_file(&lock.resolved, "registry")?;
        let guard = RealHost.acquire_operation_lock(&lock.resolved).await?;
        lock.verify()?;
        output.verify()?;
        Ok(Self {
            output,
            _guard: guard,
        })
    }

    pub(crate) fn output(&self) -> &OutputPath {
        &self.output
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[tokio::test]
    async fn mirror_registry_rechecks_after_lock_wait_and_before_publication() {
        let root = crate::test_support::make_temp_dir("shine-mirror-registry").await;
        let state = root.join("state");
        let mirror = state.join("overlay");
        let path = state.join("tasks.toml");
        let held = RealHost
            .acquire_operation_lock(&state.join("tasks.lock"))
            .await
            .unwrap();
        std::fs::write(&path, b"keep").unwrap();
        let pending = RegistryWrite::acquire(&state, "tasks.toml");
        tokio::pin!(pending);
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(100), &mut pending)
                .await
                .is_err()
        );
        std::os::unix::fs::symlink(&root, &mirror).unwrap();
        drop(held);
        assert!(pending.await.is_err());
        std::fs::remove_file(&mirror).unwrap();
        let write = RegistryWrite::acquire(&state, "tasks.toml").await.unwrap();
        std::os::unix::fs::symlink(&root, &mirror).unwrap();
        assert!(
            write
                .output()
                .clone()
                .write(b"bad", true, false)
                .await
                .is_err()
        );
        assert_eq!(std::fs::read(path).unwrap(), b"keep");
        drop(write);
        std::fs::remove_dir_all(&root).unwrap();
    }
}
