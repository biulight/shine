//! Configuration-free observation of one installation. No Plan leaves this boundary.
use super::secret_files::{SecretFileObservation, managed};
use super::*;
use anyhow::{Context, Result, ensure};
use std::{future::Future, path::Path, pin::Pin, sync::Arc};

/// Check native resource paths without planning recovery, opening managed files
/// or requiring preset sources, decryption keys or a DNS provider.
pub fn check_migration_journal(
    name: &str,
    bytes: &[u8],
    mut check: impl FnMut(&Path) -> Result<()>,
) -> Result<()> {
    let paths = match name {
        managed::JOURNAL => managed::migration_paths(bytes)?,
        APP_OPERATION_JOURNAL_FILE => action_executor::migration_paths(bytes)?,
        SHELL_OPERATION_JOURNAL_FILE => shell_action_executor::migration_paths(bytes)?,
        SYS_OPERATION_JOURNAL_FILE => sys_action_executor::migration_paths(bytes)?,
        _ => anyhow::bail!("unknown recovery journal"),
    };
    for path in paths {
        ensure!(path.is_absolute(), "unknown recovery path");
        check(&path)?;
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RecoveryCheck {
    NoJournal,
    Ready,
    Blocked,
    AfterPrivate,
    Incomplete {
        journal_seen: bool,
        reason: RecoveryIssue,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RecoveryIssue {
    Evidence,
    FingerprintKey,
    PresetSource,
    NativeDns,
}

impl std::fmt::Display for RecoveryIssue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Evidence => "could not verify recovery evidence",
            Self::FingerprintKey => "could not verify the App fingerprint key",
            Self::PresetSource => "Shell recovery requires the selected preset roots",
            Self::NativeDns => "Sys recovery requires a native DNS query",
        })
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RecoveryChecks {
    pub app_private: RecoveryCheck,
    pub app_files: RecoveryCheck,
    pub shell: RecoveryCheck,
    pub sys: RecoveryCheck,
}

impl RecoveryChecks {
    /// The observer, when supplied, must belong to this runtime. Check each
    /// domain independently, including when another domain cannot be decoded.
    pub async fn inspect(
        host: &(impl FileSystemObservationHost + Sync),
        home: &Path,
        root: &Path,
        observer: Option<Arc<dyn SecretFileObservation>>,
    ) -> Self {
        let context = RuntimeContext::isolated(
            home.into(),
            root.into(),
            root.join("presets"),
            root.join("bin"),
            RuntimePlatform::current(),
        );
        let mut runtime = CoreRuntime::new(
            CheckFiles(host),
            context,
            PresetSnapshot::builder(PresetSourceKind::Embedded).build(),
        );
        if let Some(observer) = observer {
            runtime = runtime.with_secret_file_observer(observer);
        }
        let private = entry(host, &root.join(managed::JOURNAL)).await;
        let defer = !matches!(private, Ok(false));
        let app_private = if defer {
            assess(private, async {
                runtime
                    .plan_secret_recovery()
                    .await?
                    .context("private journal disappeared")
            })
            .await
        } else {
            // A missing key can strand receipts even without a pending transaction.
            let status = async {
                if entry(host, &root.join(managed::STORE)).await? {
                    runtime.observed_secret_store().await?;
                    runtime.verify_secret_recovery_key()?;
                }
                Ok(RecoveryCheck::NoJournal)
            }
            .await;
            project(status, false)
        };
        let ordinary = entry(host, &root.join(APP_OPERATION_JOURNAL_FILE)).await;
        let app_files = if defer && matches!(ordinary, Ok(true)) {
            let decoded = runtime
                .app_operation_journal_bytes()
                .await
                .and_then(|journal| journal.context("App journal disappeared"));
            project(decoded.map(|_| RecoveryCheck::AfterPrivate), true)
        } else {
            assess(ordinary, runtime.check_app_files()).await
        };
        let shell = assess(
            entry(host, &root.join(SHELL_OPERATION_JOURNAL_FILE)).await,
            runtime.check_shell_without_sources(),
        )
        .await;
        let sys = assess(
            entry(host, &root.join(SYS_OPERATION_JOURNAL_FILE)).await,
            runtime.plan_sys_operation_recovery(),
        )
        .await;
        Self {
            app_private,
            app_files,
            shell,
            sys,
        }
    }
}

async fn entry(host: &impl FileSystemObservationHost, path: &Path) -> Result<bool> {
    match host.metadata(path).await {
        Err(e) if e.is_not_found() => Ok(false),
        Err(e) => Err(e.into_anyhow("checking recovery evidence")),
        Ok(_) => Ok(true),
    }
}

async fn assess(
    present: Result<bool>,
    check: impl Future<Output = Result<crate::plan::PlanV1>>,
) -> RecoveryCheck {
    match present {
        Ok(false) => RecoveryCheck::NoJournal,
        Ok(true) => match check.await {
            Ok(plan) if plan.is_ready() => RecoveryCheck::Ready,
            Ok(_) => RecoveryCheck::Blocked,
            Err(e) if e.is::<managed::ReceiptConflict>() => RecoveryCheck::Blocked,
            Err(e) => project(Err(e), true),
        },
        Err(e) => project(Err(e), false),
    }
}

fn project(result: Result<RecoveryCheck>, journal_seen: bool) -> RecoveryCheck {
    result.unwrap_or_else(|error| RecoveryCheck::Incomplete {
        journal_seen,
        reason: error
            .downcast_ref::<RecoveryIssue>()
            .copied()
            .unwrap_or(RecoveryIssue::Evidence),
    })
}

// Keep the observation capability limited to files, including indirect reads
// of other domains' receipts. Never start a native provider during inspection.
struct CheckFiles<'a, H>(&'a H);
type Read<'a, T> = Pin<Box<dyn Future<Output = Result<T, HostError>> + Send + 'a>>;

impl<H: FileSystemObservationHost + Sync> FileSystemObservationHost for CheckFiles<'_, H> {
    fn check_file_links(&self, path: &Path) -> Result<(), HostError> {
        self.0.check_file_links(path)
    }
    fn canonicalize<'a>(&'a self, path: &'a Path) -> Read<'a, PathBuf> {
        self.0.canonicalize(path)
    }
    fn metadata<'a>(&'a self, path: &'a Path) -> Read<'a, FileMetadata> {
        self.0.metadata(path)
    }
    fn read<'a>(&'a self, path: &'a Path) -> Read<'a, Vec<u8>> {
        Box::pin(async move {
            if self.metadata(path).await?.kind != FileKind::File {
                return Err(HostError::new(
                    std::io::ErrorKind::InvalidData,
                    anyhow::anyhow!("expected a regular file"),
                ));
            }
            self.0.read(path).await
        })
    }
    fn read_dir<'a>(&'a self, path: &'a Path) -> Read<'a, Vec<PathBuf>> {
        self.0.read_dir(path)
    }
    fn read_link<'a>(&'a self, path: &'a Path) -> Read<'a, PathBuf> {
        self.0.read_link(path)
    }
}

impl<H: FileSystemObservationHost + Sync> SplitDnsObservationHost for CheckFiles<'_, H> {
    fn inspect_split_dns<'a>(
        &'a self,
        request: &'a SplitDnsRequest,
    ) -> Pin<Box<dyn Future<Output = Result<SplitDnsState>> + Send + 'a>> {
        Box::pin(async move {
            ensure!(
                sys::split_dns_uses_file(&request.os_id),
                RecoveryIssue::NativeDns
            );
            match self.read(&request.resource).await {
                Ok(content) => Ok(SplitDnsState {
                    exists: true,
                    content,
                }),
                Err(e) if e.is_not_found() => Ok(SplitDnsState::default()),
                Err(e) => Err(e.into_anyhow("checking DNS file")),
            }
        })
    }
}
