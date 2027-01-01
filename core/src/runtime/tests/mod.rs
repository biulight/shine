//! Runtime regression tests that span domain modules.

mod harness;
mod lifecycle_concurrency;
mod refactoring_contracts;
mod shell_inspection;

pub(crate) mod privileged_contracts;

use super::{FileMetadata, FileSystemObservationHost, HostError, HostOperation, InMemoryHost};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::task::Poll;

pub(super) struct AllowAdminInteraction;

impl super::RuntimeInteraction for AllowAdminInteraction {
    fn confirm(&mut self, _code: &'static str, default: bool) -> anyhow::Result<bool> {
        Ok(default)
    }

    fn authorize_admin<'a>(
        &'a mut self,
        _item_count: usize,
    ) -> Pin<Box<dyn Future<Output = anyhow::Result<bool>> + Send + 'a>> {
        Box::pin(async { Ok(true) })
    }

    fn select_many(
        &mut self,
        _code: &'static str,
        _choices: &[String],
        defaults: &[String],
    ) -> anyhow::Result<Vec<String>> {
        Ok(defaults.to_vec())
    }
}

pub(super) fn only_reads(operations: &[HostOperation]) -> bool {
    operations
        .iter()
        .all(|op| matches!(op, HostOperation::Read(_)))
}

#[track_caller]
pub(super) fn assert_only_reads_and_locks(operations: &[HostOperation]) {
    for operation in operations {
        assert!(
            matches!(
                operation,
                HostOperation::Read(_) | HostOperation::AcquireOperationLock(_)
            ),
            "unexpected host operation: {operation:?} in {operations:?}"
        );
    }
}

pub(super) fn ubuntu_dns_snapshot(items: &[(&str, &str)]) -> super::PresetSnapshot {
    use std::fmt::Write as _;
    let mut manifest = String::from("version = 2\n");
    for (id, label) in items {
        writeln!(manifest, "[[items]]\nid = '{id}'\nlabel = '{label}'").unwrap();
        manifest.push_str(r"mode = 'managed'
driver = 'split-dns'
requires_admin = true
required_env = ['DOMAIN', 'SERVERS']
permissions = {schema_version=1, administrator=true, environment=[{name='DOMAIN',sensitivity='plain'},{name='SERVERS',sensitivity='plain'}],system=[{capability='split-dns',resource='private-domain'}]}
[items.config]
domain_env = 'DOMAIN'
servers_env = 'SERVERS'
");
    }
    super::PresetSnapshot::builder(super::PresetSourceKind::Embedded)
        .file("sys/ubuntu/shine.toml", manifest.into_bytes())
        .build()
}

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

/// Interrupt the last cleanup after restoring managed keys alongside unrelated edits.
pub(super) async fn assert_json_journal_cleanup_retry(
    runtime: &super::CoreRuntime<InMemoryHost>,
    plan: &crate::plan::PlanV1,
    destination: &Path,
) {
    use crate::plan::PlanApprovalV1;
    let host = runtime.host();
    let journal = runtime
        .context()
        .shine_dir
        .join(super::APP_OPERATION_JOURNAL_FILE);
    let rollback = crate::action::managed_file_rollback_path(destination);
    let approval = PlanApprovalV1::for_reviewed_plan(plan).unwrap();
    host.fail_remove_after(&journal, 0);
    assert!(
        runtime
            .recover_app_operation_approved(&approval)
            .await
            .is_err()
    );
    assert!(host.read(&rollback).await.unwrap_err().is_not_found());
    let evidence = host.read(&journal).await.unwrap();
    let restored = host.read(destination).await.unwrap();
    let retry = runtime.plan_app_operation_recovery().await.unwrap();
    assert!(
        retry.is_ready(),
        "restored JSON should allow journal cleanup"
    );
    assert!(
        retry
            .steps
            .iter()
            .all(|step| step.resource.as_deref() == Some("operation-journal")
                || step.action == crate::plan::PlanActionV1::None)
    );
    assert!(
        runtime
            .recover_app_operation_approved(&approval)
            .await
            .is_err()
    );
    let mut edited: serde_json::Value = serde_json::from_slice(&restored).unwrap();
    if edited["proxy"].is_null() {
        edited.as_object_mut().unwrap().remove("proxy");
    } else {
        edited["proxy"] = serde_json::json!("user edit");
    }
    host.put_file(destination, serde_json::to_vec(&edited).unwrap());
    assert!(
        !runtime
            .plan_app_operation_recovery()
            .await
            .unwrap()
            .is_ready()
    );
    assert_eq!(host.read(&journal).await.unwrap(), evidence);
    // Later unrelated edits require fresh review but cannot invalidate the restored subset.
    let restored = String::from_utf8(restored)
        .unwrap()
        .replace("\"dark\"", "\"blue\"")
        .into_bytes();
    host.put_file(destination, restored.clone());
    let retry = runtime.plan_app_operation_recovery().await.unwrap();
    let approval = PlanApprovalV1::for_reviewed_plan(&retry).unwrap();
    let report = runtime
        .recover_app_operation_approved(&approval)
        .await
        .unwrap();
    assert_eq!(report.summary, super::RecoverySummary::default());
    assert_eq!(host.read(destination).await.unwrap(), restored);
    assert!(host.read(&journal).await.unwrap_err().is_not_found());
}

/// Simulate an application's autosave after the final locked JSON observation.
pub(super) async fn assert_json_autosave_requires_review(
    runtime: &super::CoreRuntime<InMemoryHost>,
    path: &Path,
    edited: &[u8],
) {
    let plan = runtime.plan_app_operation_recovery().await.unwrap();
    let approval = crate::plan::PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
    assert_recovery_rechecks_file(
        runtime.host(),
        path,
        edited,
        &runtime
            .context()
            .shine_dir
            .join(super::APP_OPERATION_JOURNAL_FILE),
        runtime.recover_app_operation_approved(&approval),
        SavePoint::AfterFileRead,
    )
    .await;
}

/// Refresh only a comment after the locked review reads its manifest.
pub(super) async fn assert_recovery_rechecks_manifest<T>(
    host: &InMemoryHost,
    manifest: &Path,
    journal: &Path,
    recovery: impl Future<Output = anyhow::Result<T>>,
) {
    let mut refreshed = host.read(manifest).await.unwrap();
    refreshed.extend_from_slice(b"\n# refreshed during review\n");
    assert_recovery_rechecks_file(
        host,
        manifest,
        &refreshed,
        journal,
        recovery,
        SavePoint::AfterFileRead,
    )
    .await;
}

pub(super) async fn assert_save_after_locked_review_stops_recovery<T>(
    host: &InMemoryHost,
    file: &Path,
    refreshed: &[u8],
    journal: &Path,
    recovery: impl Future<Output = anyhow::Result<T>>,
) {
    assert_recovery_rechecks_file(
        host,
        file,
        refreshed,
        journal,
        recovery,
        SavePoint::AfterReview,
    )
    .await;
}

enum SavePoint {
    AfterFileRead,
    AfterReview,
}

async fn assert_recovery_rechecks_file<T>(
    host: &InMemoryHost,
    file: &Path,
    refreshed: &[u8],
    journal: &Path,
    recovery: impl Future<Output = anyhow::Result<T>>,
    save: SavePoint,
) {
    use super::{HostOperation, PrivilegedFileSystemHost};
    let evidence = host.read(journal).await.unwrap();
    let guard = host.acquire_privileged_operation().await.unwrap();
    let start = host.operations().len();
    tokio::pin!(recovery);
    assert!(poll_once(recovery.as_mut()).await.is_pending());
    match save {
        SavePoint::AfterFileRead => {
            let reads = host.operations()[start..]
                .iter()
                .filter(|op| matches!(op, HostOperation::Read(path) if path == file))
                .count();
            assert_eq!(reads, 1, "assess and fingerprint one file snapshot");
            host.edit_after_next_read(file, refreshed);
        }
        SavePoint::AfterReview => {
            // The locked review loads the journal, then verifies it before execution.
            host.save_after_reads(journal, 2, file, refreshed);
        }
    }
    drop(guard);
    let error = recovery
        .await
        .err()
        .expect("a file refresh requires fresh review");
    assert_eq!(
        error.downcast_ref::<crate::plan::PlanApprovalError>(),
        Some(&crate::plan::PlanApprovalError::PlanChanged)
    );
    assert!(host.operations()[start..].iter().all(|op| matches!(
        op,
        HostOperation::Read(_)
            | HostOperation::AcquireOperationLock(_)
            | HostOperation::AcquirePrivilegedOperation
    )));
    assert_eq!(host.read(file).await.unwrap(), refreshed);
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
