//! Only copies actually published by self install have binary removal authority.
use crate::{config::Config, output::escape_controls, persist::OutputPath};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use shine_core::runtime::{HeldLocks, PublicationLocks};
use std::{
    fs::File,
    io::{self, Read},
    path::{Path, PathBuf},
    sync::Arc,
};

const FILE: &str = "self-installed.json";

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct CopyReceipt {
    pub path: PathBuf,
    canonical: PathBuf,
    identity: String,
    digest: String,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Copies {
    version: u32,
    copies: Vec<CopyReceipt>,
}

pub(super) fn check_paths(config: &Config) -> Result<OutputPath> {
    let state = config.shine_dir();
    OutputPath::new(state, &state.join(FILE))?;
    let lock = OutputPath::new(state, &state.join("self-install.lock"))?;
    crate::persist::check_lock_file(&lock.resolved, "self-install")?;
    Ok(lock)
}

/// Retain the original installation and its native lock even when a blocking
/// receipt publication outlives the command that submitted it.
#[derive(Clone)]
pub(crate) struct InstallLock {
    runtime: crate::lifecycle_plan::RuntimeDirectory,
    pub(super) held: HeldLocks,
    locks: Arc<PublicationLocks>,
}

impl InstallLock {
    pub(crate) fn verify(&self) -> Result<()> {
        self.runtime.verify()?;
        self.locks.verify()
    }
}

pub(crate) async fn lock(config: &Config) -> Result<InstallLock> {
    let runtime = config.write_runtime()?;
    let path = check_paths(config)?;
    let held = HeldLocks::default();
    let locks = Arc::new(held.acquire_for_publication(&path.resolved).await?);
    let guard = InstallLock {
        runtime,
        held,
        locks,
    };
    guard.verify()?;
    path.verify()?;
    Ok(guard)
}

fn digest(file: &mut File) -> Result<String> {
    let mut hash = Sha256::new();
    let mut buffer = [0u8; 16 * 1024];
    loop {
        match file.read(&mut buffer) {
            Ok(0) => break,
            Ok(count) => hash.update(&buffer[..count]),
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error.into()),
        }
    }
    Ok(shine_core::digest::encode_sha256(&hash.finalize().into()))
}

fn observe(path: &Path) -> Result<Option<CopyReceipt>> {
    let stat = match std::fs::symlink_metadata(path) {
        Ok(s) => s,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    ensure!(
        path.is_absolute() && stat.is_file(),
        "expected a regular installed program"
    );
    let file = crate::env::workspace::file_groups::platform::open_read(path)?;
    observe_open_file(path, file).map(Some)
}

fn observe_open_file(path: &Path, mut file: File) -> Result<CopyReceipt> {
    use crate::env::workspace::file_groups::platform;
    let identity = platform::identity(&file)?;
    let canonical = path.canonicalize()?;
    let digest = digest(&mut file)?;
    // A rename can replace the directory entry while a large executable is being hashed.
    ensure!(
        platform::path_identity(path)? == identity,
        "installed program changed while hashing {}; retry",
        escape_controls(&path.display().to_string())
    );
    Ok(CopyReceipt {
        path: path.into(),
        canonical,
        identity: identity.binary_identity(),
        digest,
    })
}

pub(super) fn load(config: &Config) -> Result<Vec<CopyReceipt>> {
    load_dir(config.shine_dir())
}

/// Match the directory entry removed by self uninstall. A symlink at another
/// destination may point at this binary but remains a separate entry.
pub(super) fn contains_destination(copies: &[CopyReceipt], path: &Path) -> bool {
    if copies.iter().any(|copy| copy.path == path) {
        return true;
    }
    let (Some(name), Some(parent)) = (path.file_name(), path.parent()) else {
        return false;
    };
    let Ok(parent) = parent.canonicalize() else {
        return false;
    };
    copies.iter().any(|copy| {
        copy.path.file_name() == Some(name)
            && copy
                .path
                .parent()
                .is_some_and(|dir| dir.canonicalize().is_ok_and(|dir| dir == parent))
    })
}

fn load_dir(dir: &Path) -> Result<Vec<CopyReceipt>> {
    let path = dir.join(FILE);
    let stat = match std::fs::symlink_metadata(&path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(vec![]),
        other => other?,
    };
    ensure!(
        stat.is_file() && stat.len() <= 1024 * 1024,
        "invalid self-install receipt"
    );
    let file = crate::env::workspace::file_groups::platform::open_read(&path)?;
    let store: Copies = serde_json::from_reader(std::io::Read::take(file, 1024 * 1024 + 1))?;
    ensure!(store.version == 1, "unsupported self-install receipt");
    let mut seen = std::collections::BTreeSet::new();
    for copy in &store.copies {
        ensure!(
            copy.path.is_absolute() && copy.canonical.is_absolute() && seen.insert(&copy.canonical),
            "invalid self-install receipt paths"
        );
    }
    Ok(store.copies)
}

/// Carry ownership across an actual upgrade only if the pre-upgrade copy still matches.
/// Discovery can veto startup cleanup. Only verified receipts authorize deletion.
#[derive(PartialEq, Eq)]
pub(super) struct Programs {
    pub current: PathBuf,
    pub current_tracked: bool,
    // Canonical paths collapse symlinks. A distinct hard link remains usable after unlink.
    pub paths: std::collections::BTreeMap<PathBuf, (String, bool)>,
    pub warnings: Vec<String>,
}

impl Programs {
    pub fn last(&self) -> bool {
        self.current_tracked
            && self.warnings.is_empty()
            && self.paths.values().all(|(_, remove)| *remove)
    }

    pub fn discover(
        config: &Config,
        copies: &[CopyReceipt],
        protected: &[PathBuf],
    ) -> Result<Self> {
        let current = std::env::current_exe()?.canonicalize()?;
        let mut candidates = std::collections::BTreeSet::from([current.clone()]);
        candidates.extend(copies.iter().map(|c| c.path.clone()));
        candidates.extend(config.self_install_dest.iter().cloned());
        let mut warnings = Vec::new();
        let default = config.home_dir.join(".shine");
        if default != config.shine_dir() {
            match load_dir(&default) {
                Ok(records) => candidates.extend(records.into_iter().map(|c| c.path)),
                Err(e) => {
                    warnings.push(format!("Cannot inspect account installation records: {e}"))
                }
            }
        }
        if let Some(path) = std::env::var_os("PATH") {
            candidates.extend(
                std::env::split_paths(&path)
                    .map(|d| d.join(crate::platform::current_executable_name())),
            );
        }
        let mut paths = std::collections::BTreeMap::new();
        for path in candidates {
            let actual = match path.canonicalize() {
                Ok(p) => p,
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
                    ) =>
                {
                    continue;
                }
                Err(e) => {
                    warnings.push(format!("Cannot inspect {}: {e}", path.display()));
                    continue;
                }
            };
            if paths.contains_key(&actual) {
                continue;
            }
            let inspect = || -> Result<Option<String>> {
                let meta = std::fs::metadata(&actual)?;
                if !meta.is_file() {
                    return Ok(None);
                }
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    if actual != current && meta.permissions().mode() & 0o111 == 0 {
                        return Ok(None);
                    }
                }
                Ok(Some(
                    crate::env::workspace::file_groups::platform::path_identity(&actual)?
                        .binary_identity(),
                ))
            };
            match inspect() {
                Ok(Some(id)) => {
                    let remove = copies.iter().any(|c| {
                        c.identity == id && c.canonical == actual && !protected.contains(&c.path)
                    });
                    paths.insert(actual, (id, remove));
                }
                Ok(None) => (),
                Err(e) => warnings.push(format!("Cannot identify {}: {e}", actual.display())),
            }
        }
        let current_tracked = paths.get(&current).is_some_and(|(_, remove)| *remove);
        Ok(Self {
            current,
            current_tracked,
            paths,
            warnings,
        })
    }
}

pub(super) fn owned_upgrade_path(config: &Config, running: &Path) -> Result<Option<PathBuf>> {
    let canonical = running.canonicalize()?;
    for copy in load(config)? {
        if copy.canonical == canonical && observe(&copy.path)?.as_ref() == Some(&copy) {
            return Ok(Some(copy.path));
        }
    }
    Ok(None)
}

pub(super) async fn record(
    config: &Config,
    src: &Path,
    dest: &Path,
    installation: &InstallLock,
) -> Result<()> {
    installation.verify()?;
    let destination = crate::persist::external_output(config.shine_dir(), dest)?;
    let mut copies = load(config)?;
    let copy = observe(dest)?.context("installed program disappeared")?;
    ensure!(
        copy.digest == digest(&mut File::open(src)?)?,
        "installed program changed before receipt publication"
    );
    copies.retain(|c| c.path != copy.path && c.canonical != copy.canonical);
    copies.push(copy);
    let output = OutputPath::new(config.shine_dir(), &config.shine_dir().join(FILE))?;
    let installation = installation.clone();
    crate::persist::write_checked(
        &output.resolved.clone(),
        serde_json::to_vec(&Copies { version: 1, copies })?,
        true,
        true,
        move || {
            installation.verify()?;
            destination.verify()?;
            output.verify()
        },
    )
    .await
}

// Check the directory as the invoking user without creating a probe file during preview.
#[cfg(unix)]
fn protected_directory(path: &Path) -> Result<bool> {
    use std::{ffi::CString, os::unix::ffi::OsStrExt};
    let parent = path.parent().context("installed program has no parent")?;
    let name = CString::new(parent.as_os_str().as_bytes())?;
    // SAFETY: name is NUL-terminated and remains alive through access().
    if unsafe { libc::access(name.as_ptr(), libc::W_OK | libc::X_OK) } == 0 {
        return Ok(false);
    }
    let error = io::Error::last_os_error();
    if matches!(
        error.raw_os_error(),
        Some(libc::EACCES | libc::EPERM | libc::EROFS)
    ) {
        return Ok(true);
    }
    Err(error).with_context(|| {
        format!(
            "checking directory access for {}",
            escape_controls(&path.display().to_string())
        )
    })
}

pub(super) fn verify(copies: &[CopyReceipt]) -> Result<Vec<PathBuf>> {
    if copies.is_empty() {
        return Ok(Vec::new());
    }
    static RUNNING_HASH: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    let executable_hash = if let Some(hash) = RUNNING_HASH.get() {
        hash
    } else {
        let hash = digest(&mut File::open(std::env::current_exe()?)?)?;
        RUNNING_HASH.get_or_init(|| hash)
    };
    #[cfg(unix)]
    let mut protected = Vec::new();
    #[cfg(not(unix))]
    let protected = Vec::new();
    for receipt in copies {
        let current = observe(&receipt.path).with_context(|| format!(
            "Cannot verify {}. Startup blocks and program retained. Inspect the file and its links before retrying",escape_controls(&receipt.path.display().to_string())))?;
        ensure!(
            current.is_none() || &receipt.digest == executable_hash,
            "binary at {} differs from this Shine build; inspect the other installation before retrying",
            escape_controls(&receipt.path.display().to_string())
        );
        ensure!(
            current.as_ref().is_none_or(|r| r == receipt),
            "installed program changed; preserving {}",
            escape_controls(&receipt.path.display().to_string())
        );
        #[cfg(unix)]
        if current.is_some() && protected_directory(&receipt.path)? {
            protected.push(receipt.path.clone());
        }
    }
    Ok(protected)
}

// A copy removed manually leaves a receipt to retire, but no program to unlink.
pub(super) fn removal_target(config: &Config, copy: &CopyReceipt) -> Result<Option<OutputPath>> {
    match std::fs::symlink_metadata(&copy.path) {
        Ok(_) => crate::persist::external_output(config.shine_dir(), &copy.path)
            .with_context(|| {
                format!(
                    "cannot remove recorded program {}",
                    escape_controls(&copy.path.display().to_string())
                )
            })
            .map(Some),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

pub(super) fn remove(config: &Config, copies: &[CopyReceipt]) -> Result<()> {
    ensure!(
        load(config)? == copies,
        "self-install receipts changed; retry"
    );
    let running = std::env::current_exe()?.canonicalize()?;
    let mut ordered = copies.iter().collect::<Vec<_>>();
    ordered.sort_by_key(|copy| copy.canonical == running);
    let outputs = ordered
        .iter()
        .map(|copy| removal_target(config, copy))
        .collect::<Result<Vec<_>>>()?;
    for (receipt, output) in ordered.into_iter().zip(outputs) {
        if let Some(current) = observe(&receipt.path)? {
            ensure!(&current == receipt, "installed program changed; retry");
            let output = output.context("installed program reappeared; retry")?;
            output.verify()?;
            std::fs::remove_file(&output.resolved).with_context(|| {
                let path = escape_controls(&receipt.path.display().to_string());
                if cfg!(windows) {
                    format!("could not remove {path}; close running instances and retry from another Shine copy with the same configuration")
                } else {
                    format!("could not remove {path}; check directory permissions and retry self uninstall as the installation user")
                }
            })?;
        }
    }
    if !copies.is_empty() {
        std::fs::remove_file(
            OutputPath::new(config.shine_dir(), &config.shine_dir().join(FILE))?.resolved,
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #[tokio::test]
    async fn streamed_digest_preserves_binary_bytes_and_partial_final_chunk() {
        let dir = crate::test_support::make_temp_dir("shine-receipt-digest").await;
        let path = dir.join("program");
        let mut bytes = (0u8..=255).cycle().take(32 * 1024).collect::<Vec<_>>();
        bytes.push(255);
        std::fs::write(&path, bytes).unwrap();
        let mut file = std::fs::File::open(&path).unwrap();
        assert_eq!(
            super::digest(&mut file).unwrap(),
            "450f4b5f4f85c70445cc18862d8d61317ea86936734daf8013caf2fe18189197"
        );
        // A second read at EOF is the empty-input digest, not stale buffer content.
        assert_eq!(
            super::digest(&mut file).unwrap(),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    use super::*;

    #[tokio::test]
    async fn receipt_rejects_a_replacement_after_open_even_when_bytes_match() {
        let dir = crate::test_support::make_temp_dir("shine-receipt-path-replaced").await;
        let path = dir.join("program");
        std::fs::write(&path, b"same").unwrap();
        let file = crate::env::workspace::file_groups::platform::open_read(&path).unwrap();
        std::fs::rename(&path, dir.join("previous")).unwrap();
        std::fs::write(&path, b"same").unwrap();
        assert!(
            observe_open_file(&path, file)
                .unwrap_err()
                .to_string()
                .contains("changed")
        );
        assert_eq!(std::fs::read(&path).unwrap(), b"same");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn discovery_recheck_detects_a_new_or_replaced_unregistered_copy() {
        use std::os::unix::fs::PermissionsExt;
        let dir = crate::test_support::make_temp_dir("shine-discovery").await;
        let mut config = crate::test_support::test_config(&dir);
        let path = dir.join("shine");
        config.self_install_dest = Some(path.clone());
        let discover = || Programs::discover(&config, &[], &[]).unwrap();
        let absent = discover();
        let publish = || {
            std::fs::write(&path, b"candidate").unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        };
        publish();
        let first = discover();
        assert!(first != absent && !first.last());
        std::fs::rename(&path, dir.join("previous")).unwrap();
        publish();
        assert!(first != discover());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn f16_queued_receipt_rechecks_the_install_lock_before_publication() {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .max_blocking_threads(1)
            .build()
            .unwrap()
            .block_on(async {
                let dir = crate::test_support::make_temp_dir("shine-queued-receipt").await;
                let config = crate::test_support::test_config(&dir);
                let path = dir.join("program");
                std::fs::write(&path, b"local copy").unwrap();
                let installation = lock(&config).await.unwrap();
                let (release, wait) = std::sync::mpsc::channel();
                let (started, ready) = tokio::sync::oneshot::channel();
                let blocker = tokio::task::spawn_blocking(move || {
                    started.send(()).unwrap();
                    let _ = wait.recv();
                });
                ready.await.unwrap();
                let mut pending = Box::pin(record(&config, &path, &path, &installation));
                std::future::poll_fn(|cx| {
                    assert!(pending.as_mut().poll(cx).is_pending());
                    std::task::Poll::Ready(())
                })
                .await;
                let entry = dir.join("self-install.lock");
                std::fs::rename(&entry, dir.join("old-lock")).unwrap();
                std::fs::write(&entry, "").unwrap();
                release.send(()).unwrap();
                blocker.await.unwrap();
                let result = pending.await;
                assert!(!dir.join(FILE).exists(), "{result:?}");
                assert!(format!("{:#}", result.unwrap_err()).contains("lock changed"));
                drop(installation);
                std::fs::remove_dir_all(dir).unwrap();
            });
    }

    #[tokio::test]
    async fn upgrade_retains_only_proven_program_ownership() {
        let dir = crate::test_support::make_temp_dir("shine-self-upgrade-receipt").await;
        let config = crate::test_support::test_config(&dir);
        let path = dir.join("program");
        std::fs::write(&path, b"version one").unwrap();
        assert!(owned_upgrade_path(&config, &path).unwrap().is_none());
        record(&config, &path, &path, &lock(&config).await.unwrap())
            .await
            .unwrap();
        assert_eq!(
            owned_upgrade_path(&config, &path).unwrap(),
            Some(path.clone())
        );
        std::fs::rename(&path, dir.join("previous")).unwrap();
        std::fs::write(&path, b"version one").unwrap();
        assert!(owned_upgrade_path(&config, &path).unwrap().is_none());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
