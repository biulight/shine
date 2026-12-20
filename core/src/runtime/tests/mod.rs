//! Runtime regression tests that span domain modules.

mod harness;
mod lifecycle_concurrency;
mod refactoring_contracts;
mod shell_inspection;

pub(crate) mod privileged_contracts;

use super::{FileMetadata, FileSystemObservationHost, HostError, InMemoryHost};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::task::Poll;

#[derive(Clone, Default)]
pub(super) struct ChangingInputs(std::sync::Arc<std::sync::atomic::AtomicBool>);

impl ChangingInputs {
    pub(super) fn invalidate(&self) {
        self.0.store(true, std::sync::atomic::Ordering::SeqCst);
    }
}

impl super::ConfigurationCheck for ChangingInputs {
    fn verify(&self) -> Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send + '_>> {
        Box::pin(async {
            anyhow::ensure!(
                !self.0.load(std::sync::atomic::Ordering::SeqCst),
                "stale test inputs"
            );
            Ok(())
        })
    }
}

pub(super) async fn install_reviewed_shell(
    runtime: &super::CoreRuntime<InMemoryHost>,
    target: &str,
) -> anyhow::Result<super::ShellLifecycleReport> {
    let request = super::ShellPlanRequest {
        operation: crate::lifecycle::LifecycleOperation::Install,
        target: Some(target.into()),
        force: false,
        purge: false,
        input_versions: Default::default(),
    };
    let plan = runtime.plan_shells(request.clone()).await?;
    let approval = crate::plan::PlanApprovalV1::for_reviewed_plan(&plan)?;
    runtime.install_shells_approved(request, &approval).await
}

/// Observe one poll with the current task's waker, even when the future is pending.
pub(super) async fn poll_once<F: Future>(mut future: Pin<&mut F>) -> Poll<F::Output> {
    std::future::poll_fn(|cx| Poll::Ready(future.as_mut().poll(cx))).await
}

/// Refresh only a comment after the locked review reads its manifest.
pub(super) async fn assert_recovery_rechecks_manifest<T>(
    host: &InMemoryHost,
    manifest: &Path,
    journal: &Path,
    recovery: impl Future<Output = anyhow::Result<T>>,
) {
    use super::{HostOperation, PrivilegedFileSystemHost};
    let evidence = host.read(journal).await.unwrap();
    let mut refreshed = host.read(manifest).await.unwrap();
    refreshed.extend_from_slice(b"\n# refreshed during review\n");
    let guard = host.acquire_privileged_operation().await.unwrap();
    let start = host.operations().len();
    tokio::pin!(recovery);
    assert!(poll_once(recovery.as_mut()).await.is_pending());
    // Use the pre-lock review to locate the last planning read in the locked review.
    let reads = host.operations()[start..]
        .iter()
        .filter(|op| matches!(op, HostOperation::Read(path) if path == manifest))
        .count();
    host.edit_after_reads(manifest, reads, &refreshed);
    drop(guard);
    let error = recovery
        .await
        .err()
        .expect("a manifest refresh requires fresh review");
    assert_eq!(
        error.downcast_ref::<crate::plan::PlanApprovalError>(),
        Some(&crate::plan::PlanApprovalError::PlanChanged)
    );
    assert_eq!(reads, 1, "parse and fingerprint one manifest snapshot");
    assert!(host.operations()[start..].iter().all(|op| matches!(
        op,
        HostOperation::Read(_)
            | HostOperation::AcquireOperationLock(_)
            | HostOperation::AcquirePrivilegedOperation
    )));
    assert_eq!(host.read(manifest).await.unwrap(), refreshed);
    assert_eq!(host.read(journal).await.unwrap(), evidence);
}

// The consumer must compile with filesystem observation as its only host capability.
pub(super) struct ObservationOnlyHost(pub(super) InMemoryHost);

type ReadFuture<'a, T> = Pin<Box<dyn Future<Output = Result<T, HostError>> + Send + 'a>>;

impl crate::runtime::PresetTreeHost for ObservationOnlyHost {
    fn read_preset_tree<'a>(
        &'a self,
        root: &'a Path,
    ) -> Pin<Box<dyn Future<Output = Result<crate::runtime::PresetTree, HostError>> + Send + 'a>>
    {
        self.0.read_preset_tree(root)
    }
}

impl FileSystemObservationHost for ObservationOnlyHost {
    fn canonicalize<'a>(&'a self, path: &'a Path) -> ReadFuture<'a, PathBuf> {
        self.0.canonicalize(path)
    }

    fn read<'a>(&'a self, path: &'a Path) -> ReadFuture<'a, Vec<u8>> {
        self.0.read(path)
    }

    fn metadata<'a>(&'a self, path: &'a Path) -> ReadFuture<'a, FileMetadata> {
        self.0.metadata(path)
    }

    fn read_dir<'a>(&'a self, path: &'a Path) -> ReadFuture<'a, Vec<PathBuf>> {
        self.0.read_dir(path)
    }

    fn read_link<'a>(&'a self, path: &'a Path) -> ReadFuture<'a, PathBuf> {
        self.0.read_link(path)
    }
}
