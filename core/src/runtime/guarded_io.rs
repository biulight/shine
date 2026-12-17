//! Keep the runtime's mirror reservation in force at each host mutation. A
//! preflight alone cannot cover an alias replaced while a transaction waits.
use super::host::*;
use super::{CoreRuntime, file_claims::ReservedPaths};
use std::{
    future::Future,
    path::{Path, PathBuf},
    pin::Pin,
};

type Call<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;
type FileResult<T> = Result<T, HostError>;

pub(super) struct GuardedIo<'a, H> {
    locks: &'a super::operation_lock::HeldLocks,
    host: &'a H,
    state: &'a Path,
    start: Option<&'a dyn super::ConfigurationCheck>,
}

impl<H> CoreRuntime<H> {
    // Only use for entering a new transaction. Commit, rollback and cleanup
    // must remain possible once a journal has been published.
    pub(super) fn action_io(&self) -> GuardedIo<'_, H> {
        GuardedIo {
            start: self.configuration_check.as_deref(),
            ..self.io()
        }
    }

    pub(super) fn io(&self) -> GuardedIo<'_, H> {
        GuardedIo {
            start: None,
            locks: &self.held_locks,
            host: self.host(),
            state: &self.context().shine_dir,
        }
    }
}

impl<H: FileSystemObservationHost> GuardedIo<'_, H> {
    async fn check(&self, paths: &[&Path]) -> anyhow::Result<()> {
        self.locks.verify()?;
        let reserved = ReservedPaths::new(self.host, self.state).await?;
        for path in paths {
            reserved.check_mirror(self.host, path).await?;
        }
        Ok(())
    }

    async fn check_trees(&self, paths: &[&Path]) -> anyhow::Result<()> {
        self.locks.verify()?;
        let reserved = ReservedPaths::new(self.host, self.state).await?;
        for path in paths {
            reserved.check_tree(self.host, path).await?;
        }
        Ok(())
    }

    // In-place writes and chmod follow the final component. Reject dangling
    // links too: opening one with create would materialize its referent.
    async fn check_in_place(&self, path: &Path) -> FileResult<()> {
        self.check_files(&[path]).await?;
        match self.host.metadata(path).await {
            Ok(meta) if matches!(meta.kind, FileKind::Symlink | FileKind::Directory) => {
                let target = self.host.canonicalize(path).await?;
                self.check_files(&[&target]).await?;
                if meta.kind == FileKind::Symlink
                    && self.host.metadata(&target).await?.kind == FileKind::File
                {
                    self.host.check_file_links(&target)?;
                }
                Ok(())
            }
            Ok(meta) if meta.kind == FileKind::File => self.host.check_file_links(path),
            Err(error) if !error.is_not_found() => Err(error),
            _ => Ok(()),
        }
    }

    async fn check_files(&self, paths: &[&Path]) -> FileResult<()> {
        self.check(paths)
            .await
            .map_err(|e| HostError::new(std::io::ErrorKind::PermissionDenied, e))
    }
}

impl<H: FileSystemObservationHost> FileSystemObservationHost for GuardedIo<'_, H> {
    fn check_file_links(&self, path: &Path) -> FileResult<()> {
        self.host.check_file_links(path)
    }
    fn canonicalize<'a>(&'a self, p: &'a Path) -> Call<'a, FileResult<PathBuf>> {
        self.host.canonicalize(p)
    }
    fn read<'a>(&'a self, p: &'a Path) -> Call<'a, FileResult<Vec<u8>>> {
        self.host.read(p)
    }
    fn metadata<'a>(&'a self, p: &'a Path) -> Call<'a, FileResult<FileMetadata>> {
        self.host.metadata(p)
    }
    fn read_dir<'a>(&'a self, p: &'a Path) -> Call<'a, FileResult<Vec<PathBuf>>> {
        self.host.read_dir(p)
    }
    fn read_link<'a>(&'a self, p: &'a Path) -> Call<'a, FileResult<PathBuf>> {
        self.host.read_link(p)
    }
}

macro_rules! file_mutation {
    ($method:ident ($($arg:ident: $ty:ty),*) => [$($path:ident),+]) => {
        fn $method<'a>(&'a self, $($arg: $ty),*) -> Call<'a,FileResult<()>> {
            Box::pin(async move {
                self.check_files(&[$($path),+]).await?;
                self.host.$method($($arg),*).await
            })
        }
    };
}

impl<H: FileSystemHost> CoreRuntime<H> {
    pub(super) async fn publish_cache_file(&self, path: &Path, bytes: &[u8]) -> anyhow::Result<()> {
        self.check_mirror_paths(&[path]).await?;
        anyhow::ensure!(
            super::file_claims::cache_parents_safe(self.host(), &self.context().presets_dir, path)
                .await?,
            "unverified preset cache directory"
        );
        self.host()
            .create_cache_file(
                &self.context().shine_dir,
                &self.context().presets_dir,
                path,
                bytes,
            )
            .await
    }
}

impl<H: FileSystemHost> FileSystemHost for GuardedIo<'_, H> {
    fn acquire_operation_lock<'a>(
        &'a self,
        path: &'a Path,
    ) -> Call<'a, anyhow::Result<PrivilegedOperationGuard>> {
        Box::pin(async move {
            self.check_in_place(path)
                .await
                .map_err(|e| e.into_anyhow("checking in-place operation"))?;
            let guard = self.locks.acquire(self.host, path).await?;
            self.check_in_place(path)
                .await
                .map_err(|e| e.into_anyhow("checking in-place operation"))?;
            Ok(guard)
        })
    }
    fn write_atomic<'a>(&'a self, path: &'a Path, bytes: &'a [u8]) -> Call<'a, FileResult<()>> {
        Box::pin(async move {
            self.check_files(&[path]).await?;
            self.host
                .publish_in_state(self.state, path, bytes, None)
                .await
        })
    }
    fn write_profile_like<'a>(
        &'a self,
        path: &'a Path,
        bytes: &'a [u8],
        previous: &'a Path,
    ) -> Call<'a, FileResult<()>> {
        Box::pin(async move {
            self.check_files(&[path, previous]).await?;
            self.host
                .publish_in_state(self.state, path, bytes, Some((previous, false)))
                .await
        })
    }
    fn replace_profile_like<'a>(
        &'a self,
        path: &'a Path,
        bytes: &'a [u8],
        previous: &'a Path,
    ) -> Call<'a, FileResult<()>> {
        Box::pin(async move {
            self.check_files(&[path, previous]).await?;
            self.host
                .publish_in_state(self.state, path, bytes, Some((previous, true)))
                .await
        })
    }
    fn write<'a>(&'a self, path: &'a Path, bytes: &'a [u8]) -> Call<'a, FileResult<()>> {
        Box::pin(async move {
            self.check_in_place(path).await?;
            self.host.write(path, bytes).await
        })
    }
    fn create_dir_all<'a>(&'a self, path: &'a Path) -> Call<'a, FileResult<()>> {
        Box::pin(async move {
            self.check_in_place(path).await?;
            self.host.create_dir_all(path).await
        })
    }
    file_mutation!(remove_file(path: &'a Path) => [path]);
    file_mutation!(remove_dir_if_empty(path: &'a Path) => [path]);
    fn remove_dir_all<'a>(&'a self, path: &'a Path) -> Call<'a, FileResult<()>> {
        Box::pin(async move {
            self.check_trees(&[path])
                .await
                .map_err(|e| HostError::new(std::io::ErrorKind::PermissionDenied, e))?;
            self.host.remove_dir_all(path).await
        })
    }
    fn set_executable<'a>(&'a self, path: &'a Path) -> Call<'a, FileResult<()>> {
        Box::pin(async move {
            self.check_in_place(path).await?;
            self.host.set_executable(path).await
        })
    }
    fn set_mode<'a>(&'a self, path: &'a Path, mode: u32) -> Call<'a, FileResult<()>> {
        Box::pin(async move {
            self.check_in_place(path).await?;
            self.host.set_mode(path, mode).await
        })
    }
    fn rename<'a>(&'a self, from: &'a Path, to: &'a Path) -> Call<'a, FileResult<()>> {
        Box::pin(async move {
            self.check_trees(&[from, to])
                .await
                .map_err(|e| HostError::new(std::io::ErrorKind::PermissionDenied, e))?;
            self.host.rename(from, to).await
        })
    }
    // A launcher can refer to a read-only source. Only the link is created.
    file_mutation!(symlink(target: &'a Path, link: &'a Path) => [link]);
}

impl<H: FileSystemHost + PrivilegedFileSystemHost> PrivilegedFileSystemHost for GuardedIo<'_, H> {
    fn acquire_privileged_operation<'a>(
        &'a self,
    ) -> Call<'a, anyhow::Result<PrivilegedOperationGuard>> {
        Box::pin(async move {
            let lock = self.host.privileged_lock_path();
            if let Some(path) = &lock {
                self.check(&[path]).await?;
            }
            let (guard, waited) = self.host.acquire_privileged_operation_observed().await?;
            if let Some(path) = &lock {
                self.check(&[path]).await?;
            }
            if let Some(check) = self.start {
                if waited {
                    check.verify_contended().await?;
                } else {
                    check.verify_uncontended().await?;
                }
            }
            Ok(guard)
        })
    }
    fn write_privileged<'a>(
        &'a self,
        path: &'a Path,
        bytes: &'a [u8],
    ) -> Call<'a, anyhow::Result<()>> {
        Box::pin(async move {
            self.check_in_place(path)
                .await
                .map_err(|e| e.into_anyhow("checking in-place operation"))?;
            self.host
                .write_privileged_in_state(self.state, path, bytes)
                .await
        })
    }
    fn set_mode_privileged<'a>(
        &'a self,
        path: &'a Path,
        mode: u32,
    ) -> Call<'a, anyhow::Result<()>> {
        Box::pin(async move {
            self.check_in_place(path)
                .await
                .map_err(|e| e.into_anyhow("checking in-place operation"))?;
            self.host.set_mode_privileged(path, mode).await
        })
    }
    fn move_privileged<'a>(&'a self, from: &'a Path, to: &'a Path) -> Call<'a, anyhow::Result<()>> {
        Box::pin(async move {
            self.check_trees(&[from, to]).await?;
            self.host.move_privileged(from, to).await
        })
    }
    fn remove_privileged<'a>(&'a self, path: &'a Path) -> Call<'a, anyhow::Result<()>> {
        Box::pin(async move {
            self.check(&[path]).await?;
            self.host.remove_privileged(path).await
        })
    }
}

impl<H: SplitDnsObservationHost> SplitDnsObservationHost for GuardedIo<'_, H> {
    fn inspect_split_dns<'a>(
        &'a self,
        request: &'a SplitDnsRequest,
    ) -> Call<'a, anyhow::Result<SplitDnsState>> {
        self.host.inspect_split_dns(request)
    }
}
impl<H: FileSystemHost + SplitDnsHost> SplitDnsHost for GuardedIo<'_, H> {
    fn apply_split_dns<'a>(&'a self, request: &'a SplitDnsRequest) -> Call<'a, anyhow::Result<()>> {
        Box::pin(async move {
            if super::sys::split_dns_uses_file(&request.os_id) {
                self.check_in_place(&request.resource)
                    .await
                    .map_err(|e| e.into_anyhow("checking resolver file"))?;
            }
            self.host
                .change_split_dns_in_state(self.state, request, false)
                .await
        })
    }
    fn remove_split_dns<'a>(
        &'a self,
        request: &'a SplitDnsRequest,
    ) -> Call<'a, anyhow::Result<()>> {
        Box::pin(async move {
            if super::sys::split_dns_uses_file(&request.os_id) {
                self.check(&[&request.resource]).await?;
            }
            self.host
                .change_split_dns_in_state(self.state, request, true)
                .await
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime::InMemoryHost;

    #[tokio::test]
    async fn mirror_hard_link_cannot_be_overwritten_in_place() {
        let root = std::env::temp_dir().join(format!("shine-links-{}", uuid::Uuid::new_v4()));
        let mirror = root.join("overlay");
        std::fs::create_dir_all(&mirror).unwrap();
        let source = mirror.join("source");
        let path = root.join("managed");
        std::fs::write(&source, b"original").unwrap();
        std::fs::hard_link(&source, &path).unwrap();
        let io = GuardedIo {
            start: None,
            locks: &Default::default(),
            host: &RealHost,
            state: &root,
        };
        let mode = io.set_mode(&path, 0o600).await;
        let write = crate::install::file_ops::install_bytes_with_host(
            &io, b"new", &path, true, false, true,
        )
        .await;
        // Replacing the directory entry is safe even if its old inode has another name.
        io.write_atomic(&path, b"replacement").await.unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"replacement");
        let bytes = std::fs::read(source).unwrap();
        std::fs::remove_dir_all(root).unwrap();
        assert!(
            mode.is_err() && write.is_err() && bytes == b"original",
            "mode={mode:?}, write={write:?}, source={bytes:?}"
        );
    }

    #[tokio::test]
    async fn mirror_native_alias_blocks_staging_and_keeps_recovery_evidence() {
        let root = std::env::temp_dir().join(format!("shine-core-{}", uuid::Uuid::new_v4()));
        let state = root.join("state");
        let mirror = state.join("overlay");
        let alias = root.join("target");
        std::fs::create_dir_all(&mirror).unwrap();
        std::fs::create_dir_all(&alias).unwrap();
        let io = GuardedIo {
            start: None,
            locks: &Default::default(),
            host: &RealHost,
            state: &state,
        };
        let destination = alias.join("file");
        let rollback = alias.join("rollback");
        io.write_atomic(&destination, b"previous").await.unwrap();
        io.rename(&destination, &rollback).await.unwrap();
        let reviewed = crate::persist::OutputPath::new(&state, &destination).unwrap();
        let saved = root.join("saved");
        std::fs::rename(&alias, &saved).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&mirror, &alias).unwrap();
        #[cfg(windows)]
        assert!(
            std::process::Command::new("cmd.exe")
                .args(["/d", "/c", "mklink", "/J"])
                .arg(&alias)
                .arg(&mirror)
                .output()
                .unwrap()
                .status
                .success()
        );
        assert!(reviewed.write(b"bad", true, false).await.is_err());
        assert!(
            io.write_atomic(&alias.join("missing/new"), b"bad")
                .await
                .is_err()
        );
        assert!(
            io.acquire_operation_lock(&alias.join("lock"))
                .await
                .is_err()
        );
        assert!(
            io.rename(&saved.join("rollback"), &destination)
                .await
                .is_err()
        );
        assert_eq!(std::fs::read_dir(&mirror).unwrap().count(), 0);
        assert_eq!(std::fs::read(saved.join("rollback")).unwrap(), b"previous");
        #[cfg(unix)]
        std::fs::remove_file(&alias).unwrap();
        #[cfg(windows)]
        std::fs::remove_dir(&alias).unwrap();
        std::fs::rename(&saved, &alias).unwrap();
        io.rename(&rollback, &destination).await.unwrap();
        assert_eq!(std::fs::read(&destination).unwrap(), b"previous");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    async fn mirror_below_a_snapshot_blocks_recursive_cleanup_or_relocation() {
        let state = Path::new("/state");
        let host = InMemoryHost::new();
        let snapshot = state.join("installed/shell/demo");
        let checkout = snapshot.join("checkout");
        let source = checkout.join("source");
        host.put_file(&source, b"keep".to_vec());
        host.symlink(&checkout, &state.join("overlay"))
            .await
            .unwrap();
        let io = GuardedIo {
            start: None,
            locks: &Default::default(),
            host: &host,
            state,
        };
        assert!(io.remove_dir_all(&snapshot).await.is_err());
        assert!(io.rename(&snapshot, &state.join("rollback")).await.is_err());
        assert_eq!(host.read(&source).await.unwrap(), b"keep");
        io.write_atomic(&snapshot.join("sibling"), b"allowed")
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn mirror_blocks_mutations_but_allows_read_only_link_sources() {
        let host = InMemoryHost::default();
        let state = Path::new("/state");
        let mirror = state.join("overlay/sub");
        let source = mirror.join("file");
        let alias = state.join("alias");
        let outside = state.join("outside");
        host.put_file(&source, b"source".to_vec());
        host.symlink(&mirror, &alias).await.unwrap();
        let io = GuardedIo {
            start: None,
            locks: &Default::default(),
            host: &host,
            state,
        };
        io.symlink(&source, &outside).await.unwrap();
        let start = host.operations().len();
        assert!(io.write(&outside, b"bad").await.is_err());
        assert!(io.set_mode(&outside, 0o600).await.is_err());
        assert!(io.write_privileged(&outside, b"bad").await.is_err());
        assert!(io.acquire_operation_lock(&outside).await.is_err());
        assert!(io.rename(&alias.join("file"), &outside).await.is_err());
        assert!(
            io.move_privileged(&outside, &alias.join("file"))
                .await
                .is_err()
        );
        assert!(
            io.create_dir_all(&alias.join("missing/../../.."))
                .await
                .is_err()
        );
        assert!(
            io.write_atomic(&alias.join("missing/../file"), b"bad")
                .await
                .is_err()
        );
        assert!(io.remove_dir_all(&alias.join("missing")).await.is_err());
        assert!(io.remove_privileged(&alias.join("file")).await.is_err());
        assert_eq!(host.operations().len(), start);
        assert_eq!(io.read(&source).await.unwrap(), b"source");
        io.remove_file(&outside).await.unwrap();
        io.write_atomic(&outside, b"ok").await.unwrap();
    }
}
