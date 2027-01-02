use crate::shell_quote::powershell_single_quote_contents as powershell_quote;
use std::collections::BTreeMap;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::process::Stdio;
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FileKind {
    File,
    Directory,
    Symlink,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FileMetadata {
    pub kind: FileKind,
    pub len: u64,
    pub unix_mode: Option<u32>,
    pub unix_gid: Option<u32>,
}

impl FileMetadata {
    /// A root-owned replacement with no public read bit must retain the reviewed group.
    /// Include mode here too: a generated update can build its action after approval.
    pub(super) fn restricted_app_access(&self) -> Option<String> {
        let mode = self.unix_mode? & 0o7777;
        if self.kind != FileKind::File || mode & 0o004 != 0 {
            return None;
        }
        Some(format!("{mode:o}:{}", self.unix_gid?))
    }

    pub(super) fn approved_app_group(
        &self,
        reviewed: Option<&[u8]>,
    ) -> anyhow::Result<Option<u32>> {
        let current = self.restricted_app_access();
        anyhow::ensure!(
            current.as_ref().map(String::as_bytes) == reviewed,
            "managed App destination group or mode changed after Plan approval"
        );
        #[cfg(unix)]
        if let Some(gid) = self.unix_gid
            && current.is_some()
            && RealHost::needs_unix_elevation()
        {
            // Never grant a newly selected group set-ID execution on a root-owned copy.
            anyhow::ensure!(
                self.unix_mode.is_some_and(|mode| mode & 0o6000 == 0),
                "cannot preserve set-ID bits on a privileged App group replacement"
            );
            anyhow::ensure!(
                self.unix_mode.is_some_and(|mode| mode & 0o040 != 0) && in_group(gid)?,
                "privileged App update requires group read access to the replacement file"
            );
            return Ok(Some(gid));
        }
        Ok(None)
    }
}

#[cfg(unix)]
fn in_group(gid: libc::gid_t) -> std::io::Result<bool> {
    // SAFETY: getegid takes no arguments. A zero-length getgroups query reads no buffer.
    if gid == unsafe { libc::getegid() } {
        return Ok(true);
    }
    let count = unsafe { libc::getgroups(0, std::ptr::null_mut()) };
    if count < 0 {
        return Err(std::io::Error::last_os_error());
    }
    let mut groups = vec![0; count as usize];
    // SAFETY: the buffer has space for count group IDs.
    let actual = unsafe { libc::getgroups(count, groups.as_mut_ptr()) };
    if actual < 0 {
        return Err(std::io::Error::last_os_error());
    }
    groups.truncate(actual as usize);
    Ok(groups.contains(&gid))
}

#[derive(Debug)]
pub struct HostError {
    kind: std::io::ErrorKind,
    error: anyhow::Error,
}

impl HostError {
    pub fn new(kind: std::io::ErrorKind, error: impl Into<anyhow::Error>) -> Self {
        Self {
            kind,
            error: error.into(),
        }
    }

    pub fn io(error: std::io::Error) -> Self {
        Self::new(error.kind(), error)
    }

    pub(super) fn is_unsupported(&self) -> bool {
        self.kind == std::io::ErrorKind::Unsupported
    }

    pub fn is_not_found(&self) -> bool {
        self.kind == std::io::ErrorKind::NotFound
    }

    pub fn into_anyhow(self, context: &'static str) -> anyhow::Error {
        self.error.context(context)
    }
}

/// Observation-only filesystem capability used by security planning and
/// read-oriented runtime paths.
///
/// Mutation is unavailable through this capability, irrespective of module layout.
///
/// ```compile_fail,E0599
/// use shine_core::runtime::FileSystemObservationHost;
/// fn cannot_write<H: FileSystemObservationHost>(host: &H) {
///     let _ = host.write_atomic(std::path::Path::new("destination"), b"data");
/// }
/// ```
pub trait FileSystemObservationHost {
    /// In-place writes also mutate other names of the same file. Virtual hosts
    /// without hard links have no additional aliases to check.
    fn check_file_links(&self, _path: &Path) -> Result<(), HostError> {
        Ok(())
    }

    fn canonicalize<'a>(
        &'a self,
        path: &'a Path,
    ) -> Pin<Box<dyn Future<Output = Result<PathBuf, HostError>> + Send + 'a>>;

    fn read<'a>(
        &'a self,
        path: &'a Path,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<u8>, HostError>> + Send + 'a>>;

    /// The target marker is in the first few lines. Native hosts can avoid
    /// loading unrelated programs in the installation's bin directory.
    fn launcher_header<'a>(
        &'a self,
        path: &'a Path,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<u8>, HostError>> + Send + 'a>> {
        self.read(path)
    }

    fn metadata<'a>(
        &'a self,
        path: &'a Path,
    ) -> Pin<Box<dyn Future<Output = Result<FileMetadata, HostError>> + Send + 'a>>;

    fn read_dir<'a>(
        &'a self,
        path: &'a Path,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<PathBuf>, HostError>> + Send + 'a>>;

    fn read_link<'a>(
        &'a self,
        path: &'a Path,
    ) -> Pin<Box<dyn Future<Output = Result<PathBuf, HostError>> + Send + 'a>>;
}

/// Additional read-only capability for consumers that capture preset sources.
pub trait PresetTreeHost: FileSystemObservationHost {
    /// Enumerate the selected tree and obtain bytes and executable mode from each open regular file.
    fn read_preset_tree<'a>(
        &'a self,
        root: &'a Path,
    ) -> Pin<Box<dyn Future<Output = Result<super::PresetTree, HostError>> + Send + 'a>>;
}

/// Filesystem mutation capability. Security planners deliberately bind only
/// [`FileSystemObservationHost`].
pub trait FileSystemHost: FileSystemObservationHost + Sync {
    /// Hold a configuration-scoped lifecycle transaction across fresh planning,
    /// effects and receipt persistence. The lock is infrastructure, not approval.
    fn acquire_operation_lock<'a>(
        &'a self,
        path: &'a Path,
    ) -> Pin<Box<dyn Future<Output = anyhow::Result<PrivilegedOperationGuard>> + Send + 'a>>;

    /// A native lock can be detached from its path while its owner waits
    /// for another lock. Keyed in-memory locks have no filesystem entry.
    fn acquire_tracked_operation_lock<'a>(&'a self, path: &'a Path) -> TrackedLock<'a> {
        Box::pin(async move { Ok((self.acquire_operation_lock(path).await?, None)) })
    }

    /// Also report contention for operations that depend on an external observation.
    fn acquire_tracked_lock_with_wait<'a>(
        &'a self,
        path: &'a Path,
    ) -> TrackedLock<'a, (std::sync::Weak<std::fs::File>, bool)> {
        Box::pin(async move {
            let (guard, file) = self.acquire_tracked_operation_lock(path).await?;
            Ok((guard, file.map(|file| (file, false))))
        })
    }

    fn write_atomic<'a>(
        &'a self,
        path: &'a Path,
        bytes: &'a [u8],
    ) -> Pin<Box<dyn Future<Output = Result<(), HostError>> + Send + 'a>>;

    /// Replace an existing shared Live output under the invocation locks.
    fn replace_live_rendered_file<'a>(
        &'a self,
        _state: &'a Path,
        path: &'a Path,
        bytes: &'a [u8],
        unix_mode: Option<u32>,
    ) -> Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send + 'a>> {
        Box::pin(async move {
            self.write_atomic(path, bytes)
                .await
                .map_err(|e| e.into_anyhow("writing live rendered shell source"))?;
            if let Some(mode) = unix_mode {
                self.set_mode(path, mode)
                    .await
                    .map_err(|e| e.into_anyhow("setting live rendered shell mode"))?;
            }
            Ok(())
        })
    }

    /// Publish a rendered file exclusively, including its reviewed mode.
    fn create_rendered_file<'a>(
        &'a self,
        _state: &'a Path,
        _path: &'a Path,
        _bytes: &'a [u8],
        _unix_mode: Option<u32>,
    ) -> Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send + 'a>> {
        Box::pin(async {
            anyhow::bail!("host does not support exclusive rendered file publication")
        })
    }

    /// Cache creation must never replace an intervening file. Hosts without
    /// exclusive publication cannot safely materialize an Embedded cache.
    fn create_cache_file<'a>(
        &'a self,
        _state: &'a Path,
        _root: &'a Path,
        _path: &'a Path,
        _bytes: &'a [u8],
    ) -> Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send + 'a>> {
        Box::pin(async { anyhow::bail!("host does not support exclusive cache publication") })
    }

    /// Native hosts can revalidate the selected directory inside atomic publication.
    fn publish_in_state<'a>(
        &'a self,
        _state: &'a Path,
        path: &'a Path,
        bytes: &'a [u8],
        profile: Option<(&'a Path, bool)>,
    ) -> Pin<Box<dyn Future<Output = Result<(), HostError>> + Send + 'a>> {
        match profile {
            Some((previous, true)) => self.replace_profile_like(path, bytes, previous),
            Some((previous, false)) => self.write_profile_like(path, bytes, previous),
            None => self.write_atomic(path, bytes),
        }
    }

    /// Retain the security of a previous profile that the lifecycle moved to rollback.
    fn write_profile_like<'a>(
        &'a self,
        path: &'a Path,
        bytes: &'a [u8],
        previous: &'a Path,
    ) -> Pin<Box<dyn Future<Output = Result<(), HostError>> + Send + 'a>> {
        self.replace_profile_like(path, bytes, previous)
    }

    /// Publish profile bytes with source-profile security. May replace an existing destination.
    fn replace_profile_like<'a>(
        &'a self,
        path: &'a Path,
        bytes: &'a [u8],
        _previous: &'a Path,
    ) -> Pin<Box<dyn Future<Output = Result<(), HostError>> + Send + 'a>> {
        self.write_atomic(path, bytes)
    }

    fn write<'a>(
        &'a self,
        path: &'a Path,
        bytes: &'a [u8],
    ) -> Pin<Box<dyn Future<Output = Result<(), HostError>> + Send + 'a>>;

    fn create_dir_all<'a>(
        &'a self,
        path: &'a Path,
    ) -> Pin<Box<dyn Future<Output = Result<(), HostError>> + Send + 'a>>;

    fn remove_file<'a>(
        &'a self,
        path: &'a Path,
    ) -> Pin<Box<dyn Future<Output = Result<(), HostError>> + Send + 'a>>;

    /// Optional cache cleanup. Hosts without an atomic empty-directory removal leave it in place.
    fn remove_dir_if_empty<'a>(
        &'a self,
        _path: &'a Path,
    ) -> Pin<Box<dyn Future<Output = Result<(), HostError>> + Send + 'a>> {
        Box::pin(async { Ok(()) })
    }

    fn remove_dir_all<'a>(
        &'a self,
        path: &'a Path,
    ) -> Pin<Box<dyn Future<Output = Result<(), HostError>> + Send + 'a>>;

    fn set_executable<'a>(
        &'a self,
        path: &'a Path,
    ) -> Pin<Box<dyn Future<Output = Result<(), HostError>> + Send + 'a>>;

    fn set_mode<'a>(
        &'a self,
        path: &'a Path,
        mode: u32,
    ) -> Pin<Box<dyn Future<Output = Result<(), HostError>> + Send + 'a>>;

    fn rename<'a>(
        &'a self,
        from: &'a Path,
        to: &'a Path,
    ) -> Pin<Box<dyn Future<Output = Result<(), HostError>> + Send + 'a>>;

    fn symlink<'a>(
        &'a self,
        target: &'a Path,
        link: &'a Path,
    ) -> Pin<Box<dyn Future<Output = Result<(), HostError>> + Send + 'a>>;
}

/// Minimal privileged filesystem primitives. Core performs ownership,
/// backup/conflict and receipt decisions before invoking these operations.
pub type PrivilegedOperationGuard = Box<dyn Send>;

type TrackedLock<'a, T = std::sync::Weak<std::fs::File>> = Pin<
    Box<dyn Future<Output = anyhow::Result<(PrivilegedOperationGuard, Option<T>)>> + Send + 'a>,
>;

type ObservedLock<'a> =
    Pin<Box<dyn Future<Output = anyhow::Result<(PrivilegedOperationGuard, bool)>> + Send + 'a>>;

pub trait PrivilegedFileSystemHost {
    fn privileged_lock_path(&self) -> Option<PathBuf> {
        None
    }

    /// Serializes the complete ownership-check/backup/mutation transaction.
    fn acquire_privileged_operation<'a>(
        &'a self,
    ) -> Pin<Box<dyn Future<Output = anyhow::Result<PrivilegedOperationGuard>> + Send + 'a>>;

    /// Report contention when known. Other hosts conservatively require full revalidation.
    fn acquire_privileged_operation_observed(&self) -> ObservedLock<'_> {
        let acquire = self.acquire_privileged_operation();
        Box::pin(async move { Ok((acquire.await?, true)) })
    }

    fn write_privileged<'a>(
        &'a self,
        path: &'a Path,
        bytes: &'a [u8],
    ) -> Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send + 'a>>;
    /// Native elevation may need to stage the bytes in the system temp directory.
    fn write_privileged_in_state<'a>(
        &'a self,
        _state: &'a Path,
        path: &'a Path,
        bytes: &'a [u8],
    ) -> Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send + 'a>> {
        self.write_privileged(path, bytes)
    }
    /// Publish all bytes or none, never replacing an intervening directory entry.
    fn create_app_file_in_state<'a>(
        &'a self,
        _state: &'a Path,
        _path: &'a Path,
        _bytes: &'a [u8],
        _requires_admin: bool,
        _unix_mode: Option<u32>,
        _unix_gid: Option<u32>,
    ) -> Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send + 'a>> {
        Box::pin(async { anyhow::bail!("host does not support exclusive App publication") })
    }
    fn set_mode_privileged<'a>(
        &'a self,
        path: &'a Path,
        mode: u32,
    ) -> Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send + 'a>>;
    fn move_privileged<'a>(
        &'a self,
        from: &'a Path,
        to: &'a Path,
    ) -> Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send + 'a>>;
    fn remove_privileged<'a>(
        &'a self,
        path: &'a Path,
    ) -> Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send + 'a>>;
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ProcessRequest {
    pub program: String,
    pub args: Vec<String>,
    pub cwd: Option<PathBuf>,
    pub env: BTreeMap<String, String>,
    pub stdin: Vec<u8>,
    pub inherit_stdin: bool,
    /// Start a new Unix session without a controlling terminal.
    /// Incompatible with inherited stdin; other platforms already lack Unix job control.
    pub detach_terminal: bool,
    pub timeout: Option<Duration>,
    pub io: ProcessIo,
    pub stdout_limit: Option<usize>,
    pub stderr_limit: Option<usize>,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum ProcessIo {
    #[default]
    Captured,
    /// Keep only the tail within each stream limit; excess logs do not fail the process.
    CapturedTail,
    Inherit,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ProcessOutput {
    /// The child was terminated by an interrupt or termination signal.
    pub interrupted: bool,
    /// At least one captured stream discarded bytes in tail mode.
    pub output_truncated: bool,
    pub exit_code: Option<i32>,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

/// A bounded chunk from a captured child pipe. Stream order is preserved per pipe.
#[derive(Debug)]
pub struct ProcessOutputChunk {
    pub stream: &'static str,
    pub bytes: Vec<u8>,
}

pub trait ProcessHost {
    /// Execute a captured App script, distinct from an arbitrary command hook.
    fn run_app_script<'a>(
        &'a self,
        request: ProcessRequest,
    ) -> Pin<Box<dyn Future<Output = anyhow::Result<ProcessOutput>> + Send + 'a>> {
        self.run(request)
    }

    /// Forward captured output through a bounded channel while retaining normal supervision.
    /// Hosts without streaming support deliver their captured output at completion.
    fn run_with_output<'a>(
        &'a self,
        request: ProcessRequest,
        output: tokio::sync::mpsc::Sender<ProcessOutputChunk>,
    ) -> Pin<Box<dyn Future<Output = anyhow::Result<ProcessOutput>> + Send + 'a>> {
        let run = self.run(request);
        Box::pin(async move {
            let result = run.await?;
            for (stream, bytes) in [("stdout", &result.stdout), ("stderr", &result.stderr)] {
                for chunk in bytes.chunks(8192) {
                    let _ = output
                        .send(ProcessOutputChunk {
                            stream,
                            bytes: chunk.to_vec(),
                        })
                        .await;
                }
            }
            Ok(result)
        })
    }

    fn run<'a>(
        &'a self,
        request: ProcessRequest,
    ) -> Pin<Box<dyn Future<Output = anyhow::Result<ProcessOutput>> + Send + 'a>>;
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SplitDnsRequest {
    pub os_id: String,
    pub item_id: String,
    pub domain: String,
    pub servers: Vec<String>,
    pub resource: PathBuf,
    pub content: Vec<u8>,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct SplitDnsState {
    pub exists: bool,
    pub content: Vec<u8>,
}

/// Platform resource port used by the Core split-DNS driver. Core owns
/// normalization, receipt, conflict and privileged-operation serialization;
/// the host owns only the platform-specific observation and mutation primitive.
pub trait SplitDnsObservationHost {
    fn inspect_split_dns<'a>(
        &'a self,
        request: &'a SplitDnsRequest,
    ) -> Pin<Box<dyn Future<Output = anyhow::Result<SplitDnsState>> + Send + 'a>>;
}

pub trait SplitDnsHost: SplitDnsObservationHost {
    fn change_split_dns_in_state<'a>(
        &'a self,
        _state: &'a Path,
        request: &'a SplitDnsRequest,
        remove: bool,
    ) -> Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send + 'a>> {
        if remove {
            self.remove_split_dns(request)
        } else {
            self.apply_split_dns(request)
        }
    }

    fn apply_split_dns<'a>(
        &'a self,
        request: &'a SplitDnsRequest,
    ) -> Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send + 'a>>;

    fn remove_split_dns<'a>(
        &'a self,
        request: &'a SplitDnsRequest,
    ) -> Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send + 'a>>;
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum HostOperation {
    AcquireOperationLock(PathBuf),
    AcquirePrivilegedOperation,
    WritePrivileged(PathBuf),
    SetModePrivileged { path: PathBuf, mode: u32 },
    MovePrivileged { from: PathBuf, to: PathBuf },
    RemovePrivileged(PathBuf),
    Read(PathBuf),
    Write(PathBuf),
    CreateDirectory(PathBuf),
    Remove(PathBuf),
    RemoveDirectory(PathBuf),
    SetExecutable(PathBuf),
    SetMode { path: PathBuf, mode: u32 },
    CreateSymlink { link: PathBuf, target: PathBuf },
    Run { program: String, args: Vec<String> },
    InspectSplitDns { domain: String },
    ApplySplitDns { domain: String },
    RemoveSplitDns { domain: String },
    Confirm { code: String },
    AuthorizeAdmin { item_count: usize },
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum RuntimeEvent {
    Section {
        domain: &'static str,
    },
    Progress {
        code: &'static str,
        target: String,
    },
    Warning {
        code: &'static str,
        target: Option<String>,
        detail: String,
    },
    ProcessOutput {
        code: &'static str,
        target: String,
        stream: &'static str,
        text: String,
    },
    Interaction {
        code: &'static str,
        target: String,
    },
    SysBootstrapSelection {
        os_id: String,
        shell: String,
        item_ids: Vec<String>,
        item_labels: BTreeMap<String, String>,
        source: super::SelectionSource,
    },
    SysBootstrapOutcome(super::SysItemOutcome),
    SysBootstrapProfileOutcome(super::SysItemOutcome),
    SysBootstrapItemStart {
        item_id: String,
        label: String,
        requires_admin: bool,
    },
}

pub trait RuntimeObserver {
    fn emit(&mut self, event: RuntimeEvent);
}

#[derive(Default)]
pub struct NullObserver;

impl RuntimeObserver for NullObserver {
    fn emit(&mut self, _event: RuntimeEvent) {}
}

/// An explicit refusal from [`RuntimeInteraction::authorize_admin`].
#[derive(Debug)]
pub struct AdminAuthorizationDenied;

impl std::fmt::Display for AdminAuthorizationDenied {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("administrator permission was not granted")
    }
}

impl std::error::Error for AdminAuthorizationDenied {}

pub trait RuntimeInteraction {
    fn confirm(&mut self, code: &'static str, default: bool) -> anyhow::Result<bool>;

    fn authorize_admin<'a>(
        &'a mut self,
        item_count: usize,
    ) -> Pin<Box<dyn Future<Output = anyhow::Result<bool>> + Send + 'a>>;

    fn select_many(
        &mut self,
        code: &'static str,
        choices: &[String],
        defaults: &[String],
    ) -> anyhow::Result<Vec<String>>;
}

#[derive(Clone, Copy, Debug, Default)]
pub struct RealHost;

impl RealHost {
    pub(super) async fn read_lifecycle_tree(
        root: PathBuf,
    ) -> Result<(super::PresetTree, Vec<String>), HostError> {
        tokio::task::spawn_blocking(move || {
            let mut files = Vec::new();
            let tree = super::preset_tree::read_real(&root, Some(&mut files))?;
            Ok((tree, files))
        })
        .await
        .map_err(|e| HostError::new(std::io::ErrorKind::Other, e))?
    }
}

impl crate::runtime::PresetTreeHost for RealHost {
    fn read_preset_tree<'a>(
        &'a self,
        root: &'a Path,
    ) -> Pin<Box<dyn Future<Output = Result<super::PresetTree, HostError>> + Send + 'a>> {
        let root = root.to_owned();
        Box::pin(async move {
            tokio::task::spawn_blocking(move || super::preset_tree::read_real(&root, None))
                .await
                .map_err(|e| HostError::new(std::io::ErrorKind::Other, e))?
        })
    }
}

impl FileSystemObservationHost for RealHost {
    fn check_file_links(&self, path: &Path) -> Result<(), HostError> {
        #[cfg(unix)]
        let links = {
            use std::os::unix::fs::MetadataExt;
            std::fs::metadata(path).map_err(HostError::io)?.nlink()
        };
        #[cfg(windows)]
        let links = {
            use cap_fs_ext::MetadataExt;
            use std::os::windows::fs::OpenOptionsExt;
            let file = std::fs::OpenOptions::new()
                .access_mode(0)
                .open(path)
                .map_err(HostError::io)?;
            cap_std::fs::File::from_std(file)
                .metadata()
                .map_err(HostError::io)?
                .nlink()
        };
        if links != 1 {
            return Err(HostError::io(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "cannot modify a file with multiple links in place",
            )));
        }
        Ok(())
    }

    fn canonicalize<'a>(
        &'a self,
        path: &'a Path,
    ) -> Pin<Box<dyn Future<Output = Result<PathBuf, HostError>> + Send + 'a>> {
        Box::pin(async move { tokio::fs::canonicalize(path).await.map_err(HostError::io) })
    }

    fn read<'a>(
        &'a self,
        path: &'a Path,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<u8>, HostError>> + Send + 'a>> {
        Box::pin(async move { tokio::fs::read(path).await.map_err(HostError::io) })
    }

    fn launcher_header<'a>(
        &'a self,
        path: &'a Path,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<u8>, HostError>> + Send + 'a>> {
        Box::pin(async move {
            let mut options = tokio::fs::OpenOptions::new();
            options.read(true);
            #[cfg(unix)]
            options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
            #[cfg(windows)]
            options.custom_flags(0x0020_0000);
            let file = options.open(path).await.map_err(HostError::io)?;
            if !file.metadata().await.map_err(HostError::io)?.is_file() {
                return Ok(Vec::new());
            }
            // Accommodate even an extended Windows path encoded in UTF-8.
            let mut bytes = Vec::new();
            file.take(128 * 1024)
                .read_to_end(&mut bytes)
                .await
                .map_err(HostError::io)?;
            Ok(bytes)
        })
    }

    fn metadata<'a>(
        &'a self,
        path: &'a Path,
    ) -> Pin<Box<dyn Future<Output = Result<FileMetadata, HostError>> + Send + 'a>> {
        Box::pin(async move {
            let metadata = tokio::fs::symlink_metadata(path)
                .await
                .map_err(HostError::io)?;
            let kind = if metadata.file_type().is_symlink() {
                FileKind::Symlink
            } else if metadata.is_dir() {
                FileKind::Directory
            } else if metadata.is_file() {
                FileKind::File
            } else {
                return Err(HostError::io(std::io::Error::new(
                    std::io::ErrorKind::Unsupported,
                    "special filesystem entries are not supported",
                )));
            };
            #[cfg(unix)]
            let unix_mode = {
                use std::os::unix::fs::PermissionsExt;
                Some(metadata.permissions().mode())
            };
            #[cfg(windows)]
            let unix_mode = None;
            Ok(FileMetadata {
                kind,
                len: metadata.len(),
                unix_mode,
                #[cfg(unix)]
                unix_gid: Some(std::os::unix::fs::MetadataExt::gid(&metadata)),
                #[cfg(not(unix))]
                unix_gid: None,
            })
        })
    }

    fn read_dir<'a>(
        &'a self,
        path: &'a Path,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<PathBuf>, HostError>> + Send + 'a>> {
        Box::pin(async move {
            let mut entries = tokio::fs::read_dir(path).await.map_err(HostError::io)?;
            let mut paths = Vec::new();
            while let Some(entry) = entries.next_entry().await.map_err(HostError::io)? {
                paths.push(entry.path());
            }
            paths.sort();
            Ok(paths)
        })
    }

    fn read_link<'a>(
        &'a self,
        path: &'a Path,
    ) -> Pin<Box<dyn Future<Output = Result<PathBuf, HostError>> + Send + 'a>> {
        Box::pin(async move { tokio::fs::read_link(path).await.map_err(HostError::io) })
    }
}

impl FileSystemHost for RealHost {
    fn acquire_operation_lock<'a>(
        &'a self,
        path: &'a Path,
    ) -> Pin<Box<dyn Future<Output = anyhow::Result<PrivilegedOperationGuard>> + Send + 'a>> {
        Box::pin(super::operation_lock::acquire(path))
    }

    fn acquire_tracked_operation_lock<'a>(&'a self, path: &'a Path) -> TrackedLock<'a> {
        Box::pin(async move {
            let (guard, file) = self.acquire_tracked_lock_with_wait(path).await?;
            Ok((guard, file.map(|(file, _)| file)))
        })
    }

    fn acquire_tracked_lock_with_wait<'a>(
        &'a self,
        path: &'a Path,
    ) -> TrackedLock<'a, (std::sync::Weak<std::fs::File>, bool)> {
        Box::pin(super::operation_lock::acquire_tracked(path))
    }

    fn set_mode<'a>(
        &'a self,
        path: &'a Path,
        mode: u32,
    ) -> Pin<Box<dyn Future<Output = Result<(), HostError>> + Send + 'a>> {
        Box::pin(async move {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                tokio::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))
                    .await
                    .map_err(HostError::io)?;
            }
            #[cfg(windows)]
            let _ = (path, mode);
            Ok(())
        })
    }

    fn write_atomic<'a>(
        &'a self,
        path: &'a Path,
        bytes: &'a [u8],
    ) -> Pin<Box<dyn Future<Output = Result<(), HostError>> + Send + 'a>> {
        Box::pin(async move {
            crate::persist::atomic_write(path, bytes)
                .await
                .map_err(|error| {
                    let kind = error
                        .downcast_ref::<std::io::Error>()
                        .map_or(std::io::ErrorKind::Other, std::io::Error::kind);
                    HostError::new(kind, error)
                })
        })
    }

    fn create_rendered_file<'a>(
        &'a self,
        state: &'a Path,
        path: &'a Path,
        bytes: &'a [u8],
        unix_mode: Option<u32>,
    ) -> Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send + 'a>> {
        Box::pin(async move {
            let output = crate::persist::OutputPath::external(state, path)?;
            crate::persist::publish_rendered(output, bytes, unix_mode, false).await
        })
    }

    fn replace_live_rendered_file<'a>(
        &'a self,
        state: &'a Path,
        path: &'a Path,
        bytes: &'a [u8],
        unix_mode: Option<u32>,
    ) -> Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send + 'a>> {
        Box::pin(async move {
            let output = crate::persist::OutputPath::external(state, path)?;
            crate::persist::publish_rendered(output, bytes, unix_mode, true).await
        })
    }

    fn create_cache_file<'a>(
        &'a self,
        state: &'a Path,
        root: &'a Path,
        path: &'a Path,
        bytes: &'a [u8],
    ) -> Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send + 'a>> {
        Box::pin(async move {
            let output = crate::persist::OutputPath::external(state, path)?;
            anyhow::ensure!(
                super::file_claims::cache_parents_safe(self, root, path).await?,
                "unverified preset cache directory"
            );
            output.write(bytes.to_vec(), false, false).await
        })
    }

    fn publish_in_state<'a>(
        &'a self,
        state: &'a Path,
        path: &'a Path,
        bytes: &'a [u8],
        profile: Option<(&'a Path, bool)>,
    ) -> Pin<Box<dyn Future<Output = Result<(), HostError>> + Send + 'a>> {
        Box::pin(async move {
            let output = crate::persist::OutputPath::lifecycle(state, path)
                .map_err(|err| HostError::new(std::io::ErrorKind::PermissionDenied, err))?;
            match profile {
                Some((previous, replace)) => {
                    let template = crate::persist::OutputPath::external(state, previous)
                        .map_err(|err| HostError::new(std::io::ErrorKind::PermissionDenied, err))?;
                    crate::persist::publish_profile(output, bytes, template, replace).await
                }
                None => output.write(bytes.to_vec(), true, false).await,
            }
            .map_err(|error| {
                let kind = error
                    .downcast_ref::<std::io::Error>()
                    .map_or(std::io::ErrorKind::Other, std::io::Error::kind);
                HostError::new(kind, error)
            })
        })
    }

    #[cfg(any(unix, windows))]
    fn replace_profile_like<'a>(
        &'a self,
        path: &'a Path,
        bytes: &'a [u8],
        previous: &'a Path,
    ) -> Pin<Box<dyn Future<Output = Result<(), HostError>> + Send + 'a>> {
        Box::pin(async move {
            crate::persist::replace_profile_like(path, bytes, previous)
                .await
                .map_err(|err| HostError::new(std::io::ErrorKind::Other, err))
        })
    }

    #[cfg(windows)]
    fn write_profile_like<'a>(
        &'a self,
        path: &'a Path,
        bytes: &'a [u8],
        previous: &'a Path,
    ) -> Pin<Box<dyn Future<Output = Result<(), HostError>> + Send + 'a>> {
        Box::pin(async move {
            crate::persist::write_profile_like(path, bytes, previous)
                .await
                .map_err(|err| HostError::new(std::io::ErrorKind::Other, err))
        })
    }

    fn write<'a>(
        &'a self,
        path: &'a Path,
        bytes: &'a [u8],
    ) -> Pin<Box<dyn Future<Output = Result<(), HostError>> + Send + 'a>> {
        Box::pin(async move { tokio::fs::write(path, bytes).await.map_err(HostError::io) })
    }

    fn create_dir_all<'a>(
        &'a self,
        path: &'a Path,
    ) -> Pin<Box<dyn Future<Output = Result<(), HostError>> + Send + 'a>> {
        Box::pin(async move { tokio::fs::create_dir_all(path).await.map_err(HostError::io) })
    }

    fn remove_file<'a>(
        &'a self,
        path: &'a Path,
    ) -> Pin<Box<dyn Future<Output = Result<(), HostError>> + Send + 'a>> {
        Box::pin(async move { tokio::fs::remove_file(path).await.map_err(HostError::io) })
    }

    fn remove_dir_if_empty<'a>(
        &'a self,
        path: &'a Path,
    ) -> Pin<Box<dyn Future<Output = Result<(), HostError>> + Send + 'a>> {
        Box::pin(async move {
            match tokio::fs::remove_dir(path).await {
                Err(error)
                    if matches!(
                        error.kind(),
                        std::io::ErrorKind::NotFound | std::io::ErrorKind::DirectoryNotEmpty
                    ) =>
                {
                    Ok(())
                }
                result => result.map_err(HostError::io),
            }
        })
    }

    fn remove_dir_all<'a>(
        &'a self,
        path: &'a Path,
    ) -> Pin<Box<dyn Future<Output = Result<(), HostError>> + Send + 'a>> {
        Box::pin(async move { tokio::fs::remove_dir_all(path).await.map_err(HostError::io) })
    }

    fn set_executable<'a>(
        &'a self,
        path: &'a Path,
    ) -> Pin<Box<dyn Future<Output = Result<(), HostError>> + Send + 'a>> {
        Box::pin(async move {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let metadata = tokio::fs::metadata(path).await.map_err(HostError::io)?;
                let mut permissions = metadata.permissions();
                permissions.set_mode(permissions.mode() | 0o111);
                tokio::fs::set_permissions(path, permissions)
                    .await
                    .map_err(HostError::io)?;
            }
            #[cfg(windows)]
            let _ = path;
            Ok(())
        })
    }

    fn rename<'a>(
        &'a self,
        from: &'a Path,
        to: &'a Path,
    ) -> Pin<Box<dyn Future<Output = Result<(), HostError>> + Send + 'a>> {
        Box::pin(async move { tokio::fs::rename(from, to).await.map_err(HostError::io) })
    }

    fn symlink<'a>(
        &'a self,
        target: &'a Path,
        link: &'a Path,
    ) -> Pin<Box<dyn Future<Output = Result<(), HostError>> + Send + 'a>> {
        Box::pin(async move {
            #[cfg(unix)]
            {
                tokio::fs::symlink(target, link)
                    .await
                    .map_err(HostError::io)
            }
            #[cfg(windows)]
            {
                tokio::fs::symlink_file(target, link)
                    .await
                    .map_err(HostError::io)
            }
        })
    }
}

impl ProcessHost for RealHost {
    fn run_app_script<'a>(
        &'a self,
        request: ProcessRequest,
    ) -> Pin<Box<dyn Future<Output = anyhow::Result<ProcessOutput>> + Send + 'a>> {
        self.run_process(request, None, true)
    }

    fn run<'a>(
        &'a self,
        request: ProcessRequest,
    ) -> Pin<Box<dyn Future<Output = anyhow::Result<ProcessOutput>> + Send + 'a>> {
        self.run_process(request, None, false)
    }

    fn run_with_output<'a>(
        &'a self,
        request: ProcessRequest,
        output: tokio::sync::mpsc::Sender<ProcessOutputChunk>,
    ) -> Pin<Box<dyn Future<Output = anyhow::Result<ProcessOutput>> + Send + 'a>> {
        self.run_process(request, Some(output), false)
    }
}

impl RealHost {
    /// Unix drivers use sudo when the process lacks effective root privileges.
    /// Windows drivers handle elevation separately.
    pub fn needs_unix_elevation() -> bool {
        #[cfg(unix)]
        {
            // SAFETY: geteuid takes no arguments and returns the process's effective UID.
            unsafe { libc::geteuid() != 0 }
        }
        #[cfg(not(unix))]
        {
            false
        }
    }

    fn run_process<'a>(
        &'a self,
        request: ProcessRequest,
        output: Option<tokio::sync::mpsc::Sender<ProcessOutputChunk>>,
        app_script: bool,
    ) -> Pin<Box<dyn Future<Output = anyhow::Result<ProcessOutput>> + Send + 'a>> {
        Box::pin(async move {
            anyhow::ensure!(
                !(request.detach_terminal && request.inherit_stdin),
                "detached terminal cannot inherit stdin"
            );
            let mut command = tokio::process::Command::new(&request.program);
            command
                .args(&request.args)
                .envs(&request.env)
                .stdin(if request.stdin.is_empty() {
                    if request.inherit_stdin {
                        Stdio::inherit()
                    } else {
                        Stdio::null()
                    }
                } else {
                    Stdio::piped()
                });
            match request.io {
                ProcessIo::Captured | ProcessIo::CapturedTail => {
                    command.stdout(Stdio::piped()).stderr(Stdio::piped());
                }
                ProcessIo::Inherit => {
                    command.stdout(Stdio::inherit()).stderr(Stdio::inherit());
                }
            }
            if let Some(cwd) = &request.cwd {
                command.current_dir(cwd);
            }
            let bounded = request.detach_terminal
                || request.timeout.is_some()
                || request.stdout_limit.is_some()
                || request.stderr_limit.is_some();
            #[cfg(unix)]
            if bounded {
                use std::os::unix::process::CommandExt;
                if request.detach_terminal {
                    // setsid also creates the process group tracked by ProcessScope.
                    // Do not call setpgid first: a group leader cannot call setsid.
                    // SAFETY: setsid is async-signal-safe; no allocation or locking
                    // occurs in this post-fork closure.
                    unsafe {
                        command.as_std_mut().pre_exec(|| {
                            if libc::setsid() == -1 {
                                return Err(std::io::Error::last_os_error());
                            }
                            Ok(())
                        });
                    }
                } else {
                    command.as_std_mut().process_group(0);
                }
            }
            let (mut child, mut scope) =
                super::process_scope::ProcessScope::spawn(&mut command, bounded, app_script)
                    .await?;
            if request.inherit_stdin
                && request.stdin.is_empty()
                && let Err(error) = scope.inherit_terminal()
            {
                scope.stop();
                let _ = child.kill().await;
                return Err(error.into());
            }
            let stdin = child.stdin.take();
            let mut stdout = child.stdout.take();
            let mut stderr = child.stderr.take();
            let mut stdout_bytes = Vec::new();
            let mut stderr_bytes = Vec::new();
            let mut completion = Box::pin(async {
                let (status, (), stdout_truncated, stderr_truncated) = tokio::try_join!(
                    async {
                        let status = child.wait().await?;
                        if !status.success() {
                            // Descendants may keep the captured pipes open after
                            // the foreground child fails or receives a signal.
                            scope.stop();
                        }
                        Ok::<_, std::io::Error>(status)
                    },
                    async {
                        if let Some(mut stdin) = stdin {
                            stdin.write_all(&request.stdin).await?;
                            // ChildStdin::shutdown is a no-op on Unix. Drop the
                            // pipe here so EOF reaches the child before wait().
                            drop(stdin);
                        }
                        Ok::<_, std::io::Error>(())
                    },
                    read_process_stream(
                        &mut stdout,
                        &mut stdout_bytes,
                        request.stdout_limit,
                        request.io,
                        "stdout",
                        output.as_ref()
                    ),
                    read_process_stream(
                        &mut stderr,
                        &mut stderr_bytes,
                        request.stderr_limit,
                        request.io,
                        "stderr",
                        output.as_ref()
                    ),
                )?;
                Ok::<_, std::io::Error>((status, stdout_truncated || stderr_truncated))
            });
            let result = if let Some(timeout) = request.timeout {
                match tokio::time::timeout(timeout, &mut completion).await {
                    Ok(result) => result,
                    Err(_) => Err(std::io::Error::new(
                        std::io::ErrorKind::TimedOut,
                        "process timed out",
                    )),
                }
            } else {
                (&mut completion).await
            };
            drop(completion);
            let (status, output_truncated) = match result {
                Ok(status) => status,
                Err(error) => {
                    scope.stop();
                    let _ = child.start_kill();
                    let _ = child.wait().await;
                    return Err(error.into());
                }
            };

            if status.success() {
                scope.finish(bounded)?;
            } else {
                // A signal or failed installer must not leave background work
                // running after the foreground command has returned.
                scope.stop();
            }
            Ok(ProcessOutput {
                interrupted: process_interrupted(status),
                output_truncated,
                exit_code: status.code(),
                stdout: stdout_bytes,
                stderr: stderr_bytes,
            })
        })
    }
}

fn process_interrupted(status: std::process::ExitStatus) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        matches!(status.signal(), Some(libc::SIGINT | libc::SIGTERM))
    }
    #[cfg(windows)]
    {
        status.code() == Some(-1073741510)
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = status;
        false
    }
}

async fn read_process_stream<R: AsyncRead + Unpin>(
    stream: &mut Option<R>,
    output: &mut Vec<u8>,
    limit: Option<usize>,
    io: ProcessIo,
    name: &'static str,
    live_output: Option<&tokio::sync::mpsc::Sender<ProcessOutputChunk>>,
) -> std::io::Result<bool> {
    let mut truncated = false;
    if let Some(stream) = stream {
        let mut buffer = [0u8; 8192];
        loop {
            let count = stream.read(&mut buffer).await?;
            if count == 0 {
                break;
            }
            if let Some(sender) = live_output {
                // Closing the presentation channel must not change installer semantics.
                let _ = sender
                    .send(ProcessOutputChunk {
                        stream: name,
                        bytes: buffer[..count].to_vec(),
                    })
                    .await;
            }
            if limit.is_some_and(|limit| count > limit.saturating_sub(output.len())) {
                if io != ProcessIo::CapturedTail {
                    return Err(std::io::Error::other(format!(
                        "process {name} exceeded configured limit"
                    )));
                }
                truncated = true;
                let limit = limit.expect("overflow requires a limit");
                if count >= limit {
                    output.clear();
                    output.extend_from_slice(&buffer[count - limit..count]);
                } else {
                    output.drain(..output.len() - (limit - count));
                    output.extend_from_slice(&buffer[..count]);
                }
                continue;
            }
            output.extend_from_slice(&buffer[..count]);
        }
    }
    Ok(truncated)
}

impl PrivilegedFileSystemHost for RealHost {
    fn privileged_lock_path(&self) -> Option<PathBuf> {
        Some(std::env::temp_dir().join("shine-admin.lockfile"))
    }

    fn acquire_privileged_operation<'a>(
        &'a self,
    ) -> Pin<Box<dyn Future<Output = anyhow::Result<PrivilegedOperationGuard>> + Send + 'a>> {
        Box::pin(async {
            super::operation_lock::acquire(&self.privileged_lock_path().expect("native lock path"))
                .await
        })
    }

    fn acquire_privileged_operation_observed(&self) -> ObservedLock<'_> {
        Box::pin(async {
            super::operation_lock::acquire_observed(
                &self.privileged_lock_path().expect("native lock path"),
            )
            .await
        })
    }

    fn write_privileged<'a>(
        &'a self,
        path: &'a Path,
        bytes: &'a [u8],
    ) -> Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send + 'a>> {
        Box::pin(privileged_write(None, path, bytes, 0o644, None))
    }

    fn write_privileged_in_state<'a>(
        &'a self,
        state: &'a Path,
        path: &'a Path,
        bytes: &'a [u8],
    ) -> Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send + 'a>> {
        Box::pin(privileged_write(Some(state), path, bytes, 0o644, None))
    }

    fn create_app_file_in_state<'a>(
        &'a self,
        state: &'a Path,
        path: &'a Path,
        bytes: &'a [u8],
        requires_admin: bool,
        unix_mode: Option<u32>,
        unix_gid: Option<u32>,
    ) -> Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send + 'a>> {
        Box::pin(async move {
            let output = crate::persist::OutputPath::external(state, path)?;
            if !requires_admin || !Self::needs_unix_elevation() {
                if unix_mode.is_some() {
                    return crate::persist::publish_rendered(output, bytes, unix_mode, false).await;
                }
                return output.write(bytes.to_vec(), false, false).await;
            }
            // POSIX link(1) rejects even a directory or dangling symlink at
            // the destination. Stage beside it so the link is on one volume.
            let name = format!(".shine-write-{}", uuid::Uuid::new_v4());
            let staged = output.sibling(name.as_ref())?;
            privileged_write(
                Some(state),
                &staged.resolved,
                bytes,
                unix_mode.unwrap_or(0o644),
                unix_gid,
            )
            .await?;
            let file = std::fs::File::open(&staged.resolved)?;
            let linked = async {
                #[cfg(unix)]
                if let Some(gid) = unix_gid {
                    use std::os::unix::fs::MetadataExt;
                    let meta = file.metadata()?;
                    anyhow::ensure!(
                        meta.is_file()
                            && meta.nlink() == 1
                            && meta.gid() == gid
                            && Some(meta.mode() & 0o7777) == unix_mode.map(|mode| mode & 0o7777),
                        "privileged App staging file group or mode changed"
                    );
                }
                file.sync_all()?;
                staged.verify()?;
                output.verify()?;
                super::operation_lock::verify_held_file(
                    &staged.resolved,
                    &file,
                    "App staging file",
                )?;
                let status = tokio::process::Command::new("sudo")
                    .args(["-n", "link"])
                    .arg(&staged.resolved)
                    .arg(&output.resolved)
                    .status()
                    .await?;
                anyhow::ensure!(status.success(), "failed to create privileged App file");
                Ok::<_, anyhow::Error>(())
            }
            .await;
            staged.verify()?;
            anyhow::ensure!(
                std::fs::symlink_metadata(&staged.resolved)?.is_file()
                    && same_file::Handle::from_file(file)?
                        == same_file::Handle::from_path(&staged.resolved)?,
                "App staging file changed"
            );
            privileged_remove(&staged.resolved).await?;
            linked?;
            std::fs::File::open(output.resolved.parent().expect("validated output parent"))?
                .sync_all()?;
            Ok(())
        })
    }

    fn set_mode_privileged<'a>(
        &'a self,
        path: &'a Path,
        mode: u32,
    ) -> Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send + 'a>> {
        Box::pin(privileged_set_mode(path, mode))
    }
    fn move_privileged<'a>(
        &'a self,
        from: &'a Path,
        to: &'a Path,
    ) -> Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send + 'a>> {
        Box::pin(async move {
            if !RealHost::needs_unix_elevation() {
                tokio::fs::rename(from, to).await?;
                return Ok(());
            }
            let status = tokio::process::Command::new("sudo")
                .args(["-n", "mv", "--"])
                .arg(from)
                .arg(to)
                .status()
                .await?;
            if !status.success() {
                anyhow::bail!("administrator permission was not granted");
            }
            Ok(())
        })
    }
    fn remove_privileged<'a>(
        &'a self,
        path: &'a Path,
    ) -> Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send + 'a>> {
        Box::pin(privileged_remove(path))
    }
}

impl SplitDnsObservationHost for RealHost {
    fn inspect_split_dns<'a>(
        &'a self,
        request: &'a SplitDnsRequest,
    ) -> Pin<Box<dyn Future<Output = anyhow::Result<SplitDnsState>> + Send + 'a>> {
        Box::pin(async move {
            if request.os_id == "windows" {
                return inspect_windows_split_dns(request).await;
            }
            match tokio::fs::symlink_metadata(&request.resource).await {
                Ok(m) => anyhow::ensure!(
                    m.is_file(),
                    "Cannot inspect a linked or non-regular DNS resource"
                ),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    return Ok(SplitDnsState::default());
                }
                Err(e) => return Err(e.into()),
            }
            match tokio::fs::read(&request.resource).await {
                Ok(content) => Ok(SplitDnsState {
                    exists: true,
                    content,
                }),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    Ok(SplitDnsState::default())
                }
                Err(error) => Err(error.into()),
            }
        })
    }
}

impl SplitDnsHost for RealHost {
    fn change_split_dns_in_state<'a>(
        &'a self,
        state: &'a Path,
        request: &'a SplitDnsRequest,
        remove: bool,
    ) -> Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send + 'a>> {
        Box::pin(change_split_dns(Some(state), request, remove))
    }

    fn apply_split_dns<'a>(
        &'a self,
        request: &'a SplitDnsRequest,
    ) -> Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send + 'a>> {
        Box::pin(change_split_dns(None, request, false))
    }

    fn remove_split_dns<'a>(
        &'a self,
        request: &'a SplitDnsRequest,
    ) -> Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send + 'a>> {
        Box::pin(change_split_dns(None, request, true))
    }
}

async fn change_split_dns(
    state: Option<&Path>,
    request: &SplitDnsRequest,
    remove: bool,
) -> anyhow::Result<()> {
    if request.os_id == "windows" {
        return if remove {
            remove_windows_split_dns(state, request).await
        } else {
            apply_windows_split_dns(state, request).await
        };
    }
    if remove {
        privileged_remove(&request.resource).await?;
    } else {
        privileged_write(state, &request.resource, &request.content, 0o644, None).await?;
    }
    if request.os_id == "ubuntu" {
        restart_systemd_resolved()
            .await
            .map_err(resolved_restart_error)?;
    }
    Ok(())
}

fn split_dns_marker(item_id: &str) -> String {
    format!("Managed by shine: split-dns:{item_id}")
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "PascalCase")]
struct WindowsNrptRule {
    comment: String,
    namespace: Vec<String>,
    name_servers: Vec<String>,
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "PascalCase")]
struct WindowsNrptQuery {
    rules: Vec<WindowsNrptRule>,
}

#[cfg(windows)]
fn nrpt_query_command() -> anyhow::Result<tokio::process::Command> {
    use std::os::windows::ffi::OsStringExt;
    let mut buf = [0u16; 32768];
    // SAFETY: the buffer holds the declared number of writable UTF-16 code units.
    let len = unsafe {
        windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW(
            buf.as_mut_ptr(),
            buf.len() as u32,
        )
    } as usize;
    anyhow::ensure!(
        len > 0 && len < buf.len(),
        "Cannot resolve Windows system directory"
    );
    let system = PathBuf::from(std::ffi::OsString::from_wide(&buf[..len]));
    let ps = system.join("WindowsPowerShell/v1.0");
    let mut cmd = tokio::process::Command::new(ps.join("powershell.exe"));
    cmd.current_dir(&system)
        .env("PSModulePath", ps.join("Modules"));
    Ok(cmd)
}

#[cfg(not(windows))]
fn nrpt_query_command() -> anyhow::Result<tokio::process::Command> {
    anyhow::bail!("Windows NRPT observation requires Windows")
}

async fn inspect_windows_split_dns(request: &SplitDnsRequest) -> anyhow::Result<SplitDnsState> {
    let marker = split_dns_marker(&request.item_id);
    let query = format!(
        "$ErrorActionPreference='Stop'; $rules=@(Get-DnsClientNrptRule | Where-Object {{$_.Comment -ceq '{}'}} | ForEach-Object {{[PSCustomObject]@{{Comment=$_.Comment;Namespace=@($_.Namespace | ForEach-Object {{$_.ToString()}});NameServers=@($_.NameServers | ForEach-Object {{$_.ToString()}})}}}}); [PSCustomObject]@{{Rules=@($rules)}} | ConvertTo-Json -Compress -Depth 3",
        powershell_quote(&marker),
    );
    let output = nrpt_query_command()?
        .args([
            "-NoLogo",
            "-NonInteractive",
            "-NoProfile",
            "-Command",
            &query,
        ])
        .output()
        .await?;
    decode_windows_split_dns_state(request, output.status, &output.stdout)
}

pub(super) fn decode_windows_split_dns_state(
    request: &SplitDnsRequest,
    status: std::process::ExitStatus,
    output: &[u8],
) -> anyhow::Result<SplitDnsState> {
    anyhow::ensure!(status.success(), "Windows NRPT query failed ({status})");
    let marker = split_dns_marker(&request.item_id);
    let query: WindowsNrptQuery = serde_json::from_slice(output)?;
    if query.rules.is_empty() {
        return Ok(SplitDnsState::default());
    }
    anyhow::ensure!(
        query.rules.len() == 1 && query.rules[0].comment == marker,
        "Ambiguous Windows NRPT ownership"
    );
    let exact = query.rules.as_slice()
        == [WindowsNrptRule {
            comment: marker.clone(),
            namespace: vec![request.resource.display().to_string()],
            name_servers: request.servers.clone(),
        }];
    Ok(SplitDnsState {
        exists: true,
        content: if exact {
            request.content.clone()
        } else {
            let rule = &query.rules[0];
            format!(
                "{marker}\n{}",
                serde_json::to_string(&(&rule.namespace, &rule.name_servers))?
            )
            .into_bytes()
        },
    })
}

impl PartialEq for WindowsNrptRule {
    fn eq(&self, other: &Self) -> bool {
        self.comment == other.comment
            && self.namespace == other.namespace
            && self.name_servers == other.name_servers
    }
}

async fn apply_windows_split_dns(
    state: Option<&Path>,
    request: &SplitDnsRequest,
) -> anyhow::Result<()> {
    let marker = split_dns_marker(&request.item_id);
    let servers = request
        .servers
        .iter()
        .map(|server| format!("'{}'", powershell_quote(server)))
        .collect::<Vec<_>>()
        .join(",");
    let script = format!(
        "$rules=@(Get-DnsClientNrptRule | Where-Object {{$_.Comment -ceq '{marker}'}}); $settings=@{{Namespace='{namespace}';NameServers=@({servers});Comment='{marker}'}}; if($rules.Count -eq 0){{Add-DnsClientNrptRule @settings | Out-Null}} elseif($rules.Count -eq 1){{Set-DnsClientNrptRule -Name $rules[0].Name @settings}} else {{throw 'Multiple NRPT rules have the same Shine marker'}}",
        marker = powershell_quote(&marker),
        namespace = powershell_quote(&request.resource.display().to_string()),
    );
    elevated_powershell(state, &script).await
}

async fn remove_windows_split_dns(
    state: Option<&Path>,
    request: &SplitDnsRequest,
) -> anyhow::Result<()> {
    let marker = powershell_quote(&split_dns_marker(&request.item_id));
    elevated_powershell(state,&format!("$rules=@(Get-DnsClientNrptRule | Where-Object {{$_.Comment -ceq '{marker}'}}); foreach($rule in $rules){{Remove-DnsClientNrptRule -Name $rule.Name -Force}}")).await
}

// Administrator helpers can outlive the directory spelling selected at
// lock acquisition. Keep ownership until cleanup, including spawn failures.
struct AdminTemp {
    path: PathBuf,
    output: Option<crate::persist::OutputPath>,
    held: std::fs::File,
}

impl AdminTemp {
    async fn stage(state: Option<&Path>, path: PathBuf, bytes: &[u8]) -> anyhow::Result<Self> {
        let output = state
            .map(|state| crate::persist::OutputPath::new(state, &path))
            .transpose()?;
        // Keep the original Windows spelling for Windows PowerShell 5.1.
        #[cfg(unix)]
        let path = output.as_ref().map_or(path, |o| o.resolved.clone());
        let mut options = std::fs::OpenOptions::new();
        options.read(true).write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let file = options.open(&path)?;
        // PowerShell readers may deny write sharing. Keep a read handle on
        // the same object before closing our exclusive creation handle.
        let held = std::fs::File::open(&path)?;
        super::operation_lock::verify_held_file(&path, &file, "administrator staging file")?;
        let stage = Self { path, output, held };
        stage.verify()?;
        let mut writer = tokio::fs::File::from_std(file);
        writer.write_all(bytes).await?;
        writer.flush().await?;
        drop(writer);
        stage.verify()?;
        Ok(stage)
    }

    fn verify(&self) -> anyhow::Result<()> {
        if let Some(output) = &self.output {
            output.verify()?;
        }
        super::operation_lock::verify_held_file(
            &self.path,
            &self.held,
            "administrator staging file",
        )
    }
}

impl Drop for AdminTemp {
    fn drop(&mut self) {
        if self.verify().is_ok() {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

fn admin_powershell_script(script: &str, result_path: &Path) -> String {
    // Windows PowerShell 5.1 Set-Content conflicts with AdminTemp's read handle.
    // Open the existing file before touching NRPT and allow that reader throughout.
    format!(
        r#"$ErrorActionPreference='Stop'
$resultFile = [IO.File]::Open('{path}', 'Open', 'Write', 'Read')
try {{
    try {{
        {script}
        $message = 'ok'
        $code = 0
    }} catch {{
        $message = $_.Exception.Message
        $code = 1
    }}
    $bytes = [Text.Encoding]::UTF8.GetBytes($message)
    $resultFile.Write($bytes, 0, $bytes.Length)
}} finally {{
    $resultFile.Dispose()
}}
exit $code
"#,
        path = powershell_quote(&result_path.display().to_string()),
    )
}

async fn elevated_powershell(state: Option<&Path>, script: &str) -> anyhow::Result<()> {
    let id = uuid::Uuid::new_v4();
    let result_file = AdminTemp::stage(
        state,
        std::env::temp_dir().join(format!("shine-system-{id}.result")),
        b"",
    )
    .await?;
    let result_path = &result_file.path;
    let body = admin_powershell_script(script, result_path);
    let script_file = AdminTemp::stage(
        state,
        std::env::temp_dir().join(format!("shine-system-{id}.ps1")),
        body.as_bytes(),
    )
    .await?;
    script_file.verify()?;
    result_file.verify()?;
    let arguments = format!(
        "@('-NoProfile','-ExecutionPolicy','Bypass','-File','\"{}\"')",
        powershell_quote(&script_file.path.display().to_string())
    );
    let wrapper = format!(
        "$p=Start-Process powershell.exe -Verb RunAs -Wait -PassThru -ArgumentList {arguments}; exit $p.ExitCode"
    );
    let status = tokio::process::Command::new("powershell.exe")
        .args(["-NoProfile", "-Command", &wrapper])
        .stdin(Stdio::inherit())
        .status()
        .await?;
    result_file.verify()?;
    let result = tokio::fs::read_to_string(result_path)
        .await
        .unwrap_or_else(|_| "elevated process did not return a result".to_string());
    if !status.success() {
        anyhow::bail!("elevated PowerShell operation failed: {}", result.trim());
    }
    Ok(())
}

async fn privileged_write(
    state: Option<&Path>,
    path: &Path,
    content: &[u8],
    mode: u32,
    group: Option<u32>,
) -> anyhow::Result<()> {
    let output = state
        .map(|root| crate::persist::OutputPath::external(root, path))
        .transpose()?;
    let verify = || -> anyhow::Result<()> {
        if let Some(output) = &output {
            output.verify()?;
        }
        Ok(())
    };
    if !RealHost::needs_unix_elevation() {
        if let Some(parent) = path.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }
        verify()?;
        tokio::fs::write(path, content).await?;
        return Ok(());
    }
    let temp = AdminTemp::stage(
        state,
        std::env::temp_dir().join(format!("shine-system-{}", uuid::Uuid::new_v4())),
        content,
    )
    .await?;
    verify()?;
    let parent = path
        .parent()
        .ok_or_else(|| anyhow::anyhow!("split DNS resource has no parent"))?;
    let mkdir = tokio::process::Command::new("sudo")
        .args(["-n", "mkdir", "-p"])
        .arg(parent)
        .status()
        .await?;
    if !mkdir.success() {
        anyhow::bail!("administrator permission was not granted");
    }
    temp.verify()?;
    verify()?;
    let mut install = tokio::process::Command::new("sudo");
    install
        .args(["-n", "install", "-m"])
        .arg(format!("{:04o}", mode & 0o7777));
    if let Some(gid) = group {
        install.arg("-g").arg(gid.to_string());
    }
    let install = install.arg("--").arg(&temp.path).arg(path).status().await?;
    if !install.success() {
        anyhow::bail!("failed to install privileged split DNS resource");
    }
    Ok(())
}

async fn privileged_set_mode(path: &Path, mode: u32) -> anyhow::Result<()> {
    #[cfg(windows)]
    {
        let _ = (path, mode);
        Ok(())
    }
    #[cfg(unix)]
    {
        if !RealHost::needs_unix_elevation() {
            use std::os::unix::fs::PermissionsExt;
            tokio::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).await?;
            return Ok(());
        }
        let status = tokio::process::Command::new("sudo")
            .args(["-n", "chmod"])
            .arg(format!("{:o}", mode & 0o7777))
            .arg(path)
            .status()
            .await?;
        if !status.success() {
            anyhow::bail!("administrator permission was not granted");
        }
        Ok(())
    }
}

async fn privileged_remove(path: &Path) -> anyhow::Result<()> {
    if !RealHost::needs_unix_elevation() {
        match tokio::fs::remove_file(path).await {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
        return Ok(());
    }
    let status = tokio::process::Command::new("sudo")
        .args(["-n", "rm", "-f", "--"])
        .arg(path)
        .status()
        .await?;
    if !status.success() {
        anyhow::bail!("administrator permission was not granted");
    }
    Ok(())
}

pub(super) fn resolved_restart_error(error: anyhow::Error) -> anyhow::Error {
    error.context("Split DNS configuration changed, but systemd-resolved did not restart successfully. Check `systemctl status systemd-resolved` and verify the active DNS servers and routing domains with `resolvectl status`.")
}

async fn restart_systemd_resolved() -> anyhow::Result<()> {
    let status = if !RealHost::needs_unix_elevation() {
        tokio::process::Command::new("systemctl")
            .args(["restart", "systemd-resolved"])
            .status()
            .await?
    } else {
        tokio::process::Command::new("sudo")
            .args(["-n", "systemctl", "restart", "systemd-resolved"])
            .status()
            .await?
    };
    if !status.success() {
        anyhow::bail!("failed to restart systemd-resolved");
    }
    Ok(())
}

#[cfg(test)]
mod atomic_write_tests {
    use super::*;

    #[cfg(windows)]
    #[tokio::test]
    async fn nrpt_script_reports_through_held_admin_result_without_elevation() {
        async fn run(action: &str, path: &Path) -> std::process::Output {
            let body = admin_powershell_script(action, path);
            let script = AdminTemp::stage(None, path.with_extension("ps1"), body.as_bytes())
                .await
                .unwrap();
            let output = nrpt_query_command()
                .unwrap()
                .args([
                    "-NonInteractive",
                    "-NoProfile",
                    "-ExecutionPolicy",
                    "Bypass",
                    "-File",
                ])
                .arg(&script.path)
                .output()
                .await
                .unwrap();
            script.verify().unwrap();
            output
        }

        let path = std::env::temp_dir().join(format!("shine test-{}.result", uuid::Uuid::new_v4()));
        let action = "[Console]::WriteLine('done')";
        let missing = run(action, &path).await;
        assert!(!missing.status.success());
        assert!(missing.stdout.is_empty());
        assert!(!path.exists());

        for (script, code, message) in [
            (action, 0, "ok"),
            ("throw 'fixture failure'", 1, "fixture failure"),
        ] {
            let result = AdminTemp::stage(None, path.clone(), b"").await.unwrap();
            let output = run(script, &path).await;
            result.verify().unwrap();
            assert_eq!(output.status.code(), Some(code), "{output:?}");
            assert_eq!(output.stdout == b"done\r\n", code == 0);
            assert_eq!(
                std::fs::read_to_string(&result.path).unwrap().trim(),
                message
            );
        }
    }

    #[tokio::test]
    async fn mirror_admin_staging_checks_location_and_retains_replacements() {
        let root = std::env::temp_dir().join(format!("shine-admin-{}", uuid::Uuid::new_v4()));
        let mirror = root.join("overlay");
        std::fs::create_dir_all(&mirror).unwrap();
        assert!(
            AdminTemp::stage(Some(&root), mirror.join("script"), b"blocked")
                .await
                .is_err()
        );
        assert_eq!(std::fs::read_dir(&mirror).unwrap().count(), 0);
        let path = root.join("script");
        let stage = AdminTemp::stage(Some(&root), path.clone(), b"owned")
            .await
            .unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"owned");
        assert!(
            AdminTemp::stage(Some(&root), path.clone(), b"bad")
                .await
                .is_err()
        );
        std::fs::rename(&path, root.join("saved")).unwrap();
        std::fs::write(&path, b"new").unwrap();
        assert!(stage.verify().is_err());
        drop(stage);
        assert_eq!(std::fs::read(&path).unwrap(), b"new");
        let ordinary = root.join("result");
        drop(
            AdminTemp::stage(Some(&root), ordinary.clone(), b"")
                .await
                .unwrap(),
        );
        assert!(!ordinary.exists());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    async fn atomic_replacement_failure_preserves_destination_and_cleans_stage() {
        let dir = std::env::temp_dir().join(format!("shine-host-atomic-{}", uuid::Uuid::new_v4()));
        let destination = dir.join("destination");
        std::fs::create_dir_all(&destination).unwrap();
        std::fs::write(destination.join("retained"), "previous state").unwrap();
        assert!(RealHost.write_atomic(&destination, b"new").await.is_err());
        assert_eq!(
            std::fs::read(destination.join("retained")).unwrap(),
            b"previous state"
        );
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn atomic_replacement_updates_existing_receipt_without_leaving_a_stage() {
        let dir = std::env::temp_dir().join(format!("shine-host-receipt-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("receipt");
        std::fs::write(&path, "previous").unwrap();
        RealHost.write_atomic(&path, b"committed").await.unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"committed");
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        std::fs::remove_dir_all(dir).unwrap();
    }
}

#[cfg(all(test, unix))]
mod tests {
    #[test]
    fn restricted_app_update_rechecks_both_group_and_mode() {
        let mut meta = super::FileMetadata {
            kind: super::FileKind::File,
            len: 12,
            unix_mode: Some(0o100640),
            unix_gid: Some(42),
        };
        let reviewed = meta.restricted_app_access().unwrap();
        let reviewed = Some(reviewed.as_bytes());
        assert!(meta.approved_app_group(None).is_err());
        meta.unix_gid = Some(43);
        assert!(meta.approved_app_group(reviewed).is_err());
        meta.unix_gid = Some(42);
        for mode in [0o100660, 0o100644] {
            meta.unix_mode = Some(mode);
            assert!(meta.approved_app_group(reviewed).is_err());
        }
        assert_eq!(meta.approved_app_group(None).unwrap(), None);
        if super::RealHost::needs_unix_elevation() {
            for mode in [0o104750, 0o102750] {
                meta.unix_mode = Some(mode);
                let same = meta.restricted_app_access().unwrap();
                let error = meta.approved_app_group(Some(same.as_bytes())).unwrap_err();
                assert!(error.to_string().contains("set-ID"));
            }
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn special_entries_fail_snapshot_capture_without_opening_them() {
        let root = std::env::temp_dir().join(format!("shine-fifo-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
        let fifo = root.join("pipe");
        let name = std::ffi::CString::new(fifo.as_os_str().as_encoded_bytes()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
        let result = tokio::time::timeout(
            std::time::Duration::from_secs(1),
            super::super::capture_preset_snapshot(
                &super::super::RealHost,
                super::super::PresetSnapshotRequest {
                    source: super::super::PresetSnapshotSource::External(root.clone()),
                    overlay_root: None,
                },
            ),
        )
        .await
        .expect("snapshot capture opened a FIFO");
        assert!(format!("{:#}", result.unwrap_err()).contains("inspecting preset entry"));
        assert!(fifo.exists());
        std::fs::remove_dir_all(root).unwrap();
    }

    use super::*;

    #[tokio::test]
    async fn staged_shell_profile_inherits_private_mode_before_final_chmod() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("shine-profile-mode-{}", uuid::Uuid::new_v4()));
        tokio::fs::create_dir(&dir).await.unwrap();
        let rollback = dir.join("profile.rollback");
        let destination = dir.join("profile");
        tokio::fs::write(&rollback, b"old").await.unwrap();
        tokio::fs::set_permissions(&rollback, std::fs::Permissions::from_mode(0o400))
            .await
            .unwrap();
        RealHost
            .write_profile_like(&destination, b"new", &rollback)
            .await
            .unwrap();
        assert_eq!(
            tokio::fs::metadata(&destination)
                .await
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o400
        );
        tokio::fs::remove_dir_all(dir).await.unwrap();
    }

    #[tokio::test]
    async fn empty_directory_cleanup_preserves_a_child_added_after_inspection() {
        let dir = std::env::temp_dir().join(format!("shine-prune-{}", uuid::Uuid::new_v4()));
        tokio::fs::create_dir(&dir).await.unwrap();
        assert!(RealHost.read_dir(&dir).await.unwrap().is_empty());
        let child = dir.join("personal");
        tokio::fs::write(&child, b"keep").await.unwrap();
        RealHost.remove_dir_if_empty(&dir).await.unwrap();
        assert_eq!(tokio::fs::read(&child).await.unwrap(), b"keep");
        tokio::fs::remove_file(child).await.unwrap();
        RealHost.remove_dir_if_empty(&dir).await.unwrap();
        assert!(!dir.exists());
        RealHost.remove_dir_if_empty(&dir).await.unwrap();
    }

    fn shell_probe(script: &str, paths: &[&Path]) -> ProcessRequest {
        let mut args = vec!["-c".into(), script.into(), "probe".into()];
        args.extend(paths.iter().map(|path| path.display().to_string()));
        ProcessRequest {
            program: "sh".into(),
            args,
            ..Default::default()
        }
    }

    fn tail_timeout_probe(script: &str, marker: &Path) -> ProcessRequest {
        ProcessRequest {
            io: ProcessIo::CapturedTail,
            stdout_limit: Some(4),
            stderr_limit: Some(4),
            timeout: Some(Duration::from_millis(50)),
            ..shell_probe(script, &[marker])
        }
    }

    #[tokio::test]
    async fn failed_parent_stops_descendants_before_draining_their_pipes() {
        let marker =
            std::env::temp_dir().join(format!("shine-failed-child-{}", uuid::Uuid::new_v4()));
        let output = RealHost
            .run(ProcessRequest {
                timeout: Some(Duration::from_secs(5)),
                ..shell_probe("(sleep 0.3; printf leaked > \"$1\") & exit 2", &[&marker])
            })
            .await
            .unwrap();
        assert_eq!(output.exit_code, Some(2));
        tokio::time::sleep(Duration::from_millis(400)).await;
        assert!(
            !marker.exists(),
            "descendant survived failed foreground child"
        );
    }

    #[tokio::test]
    async fn cancellation_terminates_descendants_even_after_parent_exit() {
        for (parent_exits, detach_terminal) in
            [(false, false), (true, false), (false, true), (true, true)]
        {
            let root = std::env::temp_dir().join(format!("shine-cancel-{}", uuid::Uuid::new_v4()));
            std::fs::create_dir_all(&root).unwrap();
            let ready = root.join("ready");
            let marker = root.join("continued");
            let tail = if parent_exits { "exit 0" } else { "wait" };
            let script =
                format!("(printf ready > \"$1\"; sleep 0.5; printf continued > \"$2\") & {tail}");
            let task = tokio::spawn(RealHost.run(ProcessRequest {
                detach_terminal,
                timeout: Some(Duration::from_secs(5)),
                ..shell_probe(&script, &[&ready, &marker])
            }));
            tokio::time::timeout(Duration::from_secs(5), async {
                while !ready.exists() {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            })
            .await
            .unwrap();
            if parent_exits {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            task.abort();
            assert!(task.await.unwrap_err().is_cancelled());
            tokio::time::sleep(Duration::from_millis(700)).await;
            assert!(!marker.exists(), "descendant survived cancellation");
            std::fs::remove_dir_all(root).unwrap();
        }
    }

    #[tokio::test]
    async fn inherited_terminal_is_usable_and_restored_on_every_exit() {
        const FIXTURE: &str = "SHINE_PROCESS_TTY_FIXTURE";
        if let Ok(mode) = std::env::var(FIXTURE) {
            let original = unsafe { libc::tcgetpgrp(libc::STDIN_FILENO) };
            assert_eq!(original, unsafe { libc::getpgrp() });
            let request = ProcessRequest {
                program: "sh".into(),
                args: vec!["-c".into(), "read value; printf '%s' \"$value\"".into()],
                inherit_stdin: true,
                timeout: Some(Duration::from_secs(if mode == "success" { 5 } else { 1 })),
                ..Default::default()
            };
            if mode == "cancel" {
                let task = tokio::spawn(RealHost.run(request));
                tokio::time::timeout(Duration::from_secs(5), async {
                    while unsafe { libc::tcgetpgrp(libc::STDIN_FILENO) } == original {
                        tokio::time::sleep(Duration::from_millis(10)).await;
                    }
                })
                .await
                .unwrap();
                task.abort();
                assert!(task.await.unwrap_err().is_cancelled());
            } else {
                let result = RealHost.run(request).await;
                if mode == "success" {
                    let output = result.unwrap();
                    assert_eq!(output.exit_code, Some(0));
                    assert_eq!(output.stdout, b"hello");
                } else if mode == "timeout" {
                    assert!(
                        result
                            .unwrap_err()
                            .to_string()
                            .contains("process timed out")
                    );
                } else {
                    let output = result.unwrap();
                    assert_ne!(output.exit_code, Some(0));
                    assert!(output.interrupted);
                }
            }
            assert_eq!(unsafe { libc::tcgetpgrp(libc::STDIN_FILENO) }, original);
            return;
        }
        for mode in ["success", "timeout", "cancel", "interrupt"] {
            let mode = mode.to_string();
            // Each fixture owns a separate controlling terminal and process
            // environment, so test workers never alter the developer's terminal.
            let output = tokio::task::spawn_blocking(move || {
                // Use a single-threaded driver: macOS terminal setup after a
                // fork from Tokio's multithreaded process is not reliable.
                std::process::Command::new("python3")
                    .args(["-c", r#"
import os, pty, select, signal, sys, time
pid, fd = pty.fork()
if pid == 0:
    os.environ['SHINE_PROCESS_TTY_FIXTURE'] = sys.argv[2]
    os.execv(sys.argv[1], [sys.argv[1], '--exact', 'runtime::host::tests::inherited_terminal_is_usable_and_restored_on_every_exit', '--nocapture'])
output = bytearray()
sent = False
status = None
deadline = time.monotonic() + 10
while time.monotonic() < deadline:
    if select.select([fd], [], [], 0.05)[0]:
        try: chunk = os.read(fd, 4096)
        except OSError: break
        if not chunk: break
        output.extend(chunk)
        if sys.argv[2] == 'success' and not sent:
            os.write(fd, b'hello\n')
            sent = True
    if sys.argv[2] == 'interrupt' and not sent and os.tcgetpgrp(fd) != pid:
        os.write(fd, b'\x03')
        sent = True
    done, value = os.waitpid(pid, os.WNOHANG)
    if done:
        status = value
        break
if status is None:
    done, value = os.waitpid(pid, os.WNOHANG)
    if done: status = value
    else:
        os.kill(pid, signal.SIGKILL)
        _, status = os.waitpid(pid, 0)
os.close(fd)
sys.stdout.buffer.write(output)
sys.exit(os.waitstatus_to_exitcode(status))
"#])
                    .arg(std::env::current_exe().unwrap()).arg(mode)
                    .output().unwrap()
            }).await.unwrap();
            assert!(
                output.status.success(),
                "PTY fixture failed: {}{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
        }
    }

    #[tokio::test]
    async fn timed_process_terminates_its_process_group_before_returning() {
        for detach_terminal in [false, true] {
            let marker = std::env::temp_dir().join(format!(
                "shine-timeout-process-group-{}",
                uuid::Uuid::new_v4()
            ));
            let error = RealHost
                .run(ProcessRequest {
                    detach_terminal,
                    timeout: Some(Duration::from_millis(50)),
                    ..shell_probe("(sleep 0.3; printf leaked > \"$1\") & wait", &[&marker])
                })
                .await
                .unwrap_err();

            assert!(error.to_string().contains("process timed out"));
            tokio::time::sleep(Duration::from_millis(400)).await;
            assert!(tokio::fs::metadata(&marker).await.is_err());
        }
    }
    #[tokio::test]
    async fn output_limits_kill_children_before_later_side_effects() {
        for stream in ["stdout", "stderr"] {
            let marker =
                std::env::temp_dir().join(format!("shine-output-limit-{}", uuid::Uuid::new_v4()));
            let redirection = if stream == "stderr" { " >&2" } else { "" };
            let script = format!(
                "(sleep 0.3; printf leaked > \"$1\") & printf 123456789{redirection}; wait"
            );
            let error = RealHost
                .run(ProcessRequest {
                    stdout_limit: (stream == "stdout").then_some(4),
                    stderr_limit: (stream == "stderr").then_some(4),
                    ..shell_probe(&script, &[&marker])
                })
                .await
                .unwrap_err();
            assert!(
                error
                    .to_string()
                    .contains(&format!("process {stream} exceeded configured limit"))
            );
            tokio::time::sleep(Duration::from_millis(400)).await;
            assert!(
                !marker.exists(),
                "child continued after {stream} exceeded its limit"
            );
        }
    }

    #[tokio::test]
    async fn tail_capture_still_times_out_and_terminates_descendants() {
        let marker =
            std::env::temp_dir().join(format!("shine-tail-timeout-{}", uuid::Uuid::new_v4()));
        let request = tail_timeout_probe(
            "(sleep 0.3; printf leaked > \"$1\") & while :; do printf 123456789; printf 123456789 >&2; done",
            &marker,
        );
        let error = RealHost.run(request).await.unwrap_err();
        assert!(error.to_string().contains("process timed out"));
        tokio::time::sleep(Duration::from_millis(400)).await;
        assert!(!marker.exists());
    }

    #[tokio::test]
    async fn live_output_closed_receiver_preserves_result_and_stalled_receiver_still_times_out() {
        let (sender, receiver) = tokio::sync::mpsc::channel(1);
        drop(receiver);
        let output = RealHost
            .run_with_output(
                ProcessRequest {
                    program: "sh".into(),
                    args: vec![
                        "-c".into(),
                        "printf result; printf warning >&2; exit 7".into(),
                    ],
                    io: ProcessIo::CapturedTail,
                    stdout_limit: Some(64),
                    stderr_limit: Some(64),
                    timeout: Some(Duration::from_secs(5)),
                    ..Default::default()
                },
                sender,
            )
            .await
            .unwrap();
        assert_eq!(output.exit_code, Some(7));
        assert_eq!(output.stdout, b"result");
        assert_eq!(output.stderr, b"warning");

        let marker =
            std::env::temp_dir().join(format!("shine-live-timeout-{}", uuid::Uuid::new_v4()));
        let (sender, _receiver) = tokio::sync::mpsc::channel(1);
        let request = tail_timeout_probe(
            "(sleep 0.3; printf leaked > \"$1\") & while :; do printf 123456789; done",
            &marker,
        );
        let error = RealHost.run_with_output(request, sender).await.unwrap_err();
        assert!(
            error
                .downcast_ref::<std::io::Error>()
                .is_some_and(|error| error.kind() == std::io::ErrorKind::TimedOut)
        );
        tokio::time::sleep(Duration::from_millis(400)).await;
        assert!(
            !marker.exists(),
            "stalled presentation left descendants running"
        );
    }

    #[tokio::test]
    async fn tail_reader_retains_exact_suffix_across_chunks_and_reports_loss() {
        let input = (0..25000).map(|n| (n % 251) as u8).collect::<Vec<_>>();
        for limit in [0, 4, 8192, 10000, input.len(), input.len() + 1] {
            let mut stream = Some(input.as_slice());
            let mut output = Vec::new();
            let truncated = read_process_stream(
                &mut stream,
                &mut output,
                Some(limit),
                ProcessIo::CapturedTail,
                "stdout",
                None,
            )
            .await
            .unwrap();
            assert_eq!(output, input[input.len().saturating_sub(limit)..]);
            assert_eq!(truncated, input.len() > limit);
        }
    }

    #[tokio::test]
    async fn bounded_reader_accepts_exact_limit_without_retaining_overflow() {
        async fn read(input: &[u8], output: &mut Vec<u8>) -> std::io::Result<bool> {
            read_process_stream(
                &mut Some(input),
                output,
                Some(4),
                ProcessIo::Captured,
                "stdout",
                None,
            )
            .await
        }

        let mut output = Vec::new();
        read(b"1234", &mut output).await.unwrap();
        assert_eq!(output, b"1234");
        output.clear();
        assert!(read(b"123456789", &mut output).await.is_err());
        assert!(output.len() <= 4);
    }

    #[tokio::test]
    async fn timeout_also_bounds_a_child_that_never_reads_stdin() {
        let error = RealHost
            .run(ProcessRequest {
                program: "sh".into(),
                args: vec!["-c".into(), "sleep 5".into()],
                stdin: vec![b'x'; 1024 * 1024],
                timeout: Some(Duration::from_millis(50)),
                ..Default::default()
            })
            .await
            .unwrap_err();
        assert!(error.to_string().contains("process timed out"));
    }

    #[tokio::test]
    async fn process_receives_stdin_eof_while_output_is_drained() {
        let input = vec![b'x'; 1024 * 1024];
        let output = RealHost
            .run(ProcessRequest {
                program: "cat".into(),
                stdin: input.clone(),
                timeout: Some(Duration::from_secs(5)),
                stdout_limit: Some(input.len()),
                ..Default::default()
            })
            .await
            .unwrap();
        assert_eq!(output.exit_code, Some(0));
        assert_eq!(output.stdout, input);
    }
}
