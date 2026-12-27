//! CLI adapters for platform-private files and configured local/broker decryption.
use crate::env::workspace::file_groups::{filesystem, platform};
use anyhow::{Context, Result, ensure};
use shine_core::runtime::secret_files::*;
use std::{
    collections::BTreeMap,
    fs,
    io::Write,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock},
};
use zeroize::Zeroizing;
#[cfg(test)]
mod tests;

pub(crate) struct Provider {
    config: crate::config::Config,
    broker: OnceLock<bool>,
}
impl Provider {
    pub fn new(config: crate::config::Config) -> Self {
        Self {
            config,
            broker: OnceLock::new(),
        }
    }
}

type Keys = Mutex<BTreeMap<PathBuf, Arc<Zeroizing<Vec<u8>>>>>;
static KEYS: OnceLock<Keys> = OnceLock::new();
impl Provider {
    fn key_path(&self) -> PathBuf {
        self.config.shine_dir().join("app-secret-fingerprint.key")
    }
    fn key(&self, require_durable: bool) -> Result<Arc<Zeroizing<Vec<u8>>>> {
        let path = self.key_path();
        let mut keys = KEYS
            .get_or_init(Mutex::default)
            .lock()
            .map_err(|_| anyhow::anyhow!("fingerprint key lock poisoned"))?;
        let durable = private_read(&path)?;
        if durable.is_none() {
            // The first journal can predate the first receipt. A cached
            // preview key cannot replace the installation key in that gap.
            let absent = |name: &str| {
                matches!(fs::symlink_metadata(self.config.shine_dir().join(name)),
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound)
            };
            ensure!(
                !require_durable
                    && absent("app-secret-manifest.json")
                    && absent("app-secret-operation.json"),
                "App secret fingerprint key missing; preserve state and restore the key"
            );
        }
        if let Some(key) = keys.get(&path) {
            if let Some(bytes) = durable {
                ensure!(
                    bytes.as_slice() == key.as_slice(),
                    "App fingerprint key changed; retry with fresh state"
                );
            }
            return Ok(key.clone());
        }
        let bytes = match durable {
            Some(bytes) => {
                ensure!(bytes.len() == 32, "invalid App secret fingerprint key");
                bytes
            }
            None => {
                let mut key = Zeroizing::new(vec![0; 32]);
                getrandom::fill(&mut key)
                    .map_err(|_| anyhow::anyhow!("cannot generate fingerprint key"))?;
                key
            }
        };
        let key = Arc::new(bytes);
        keys.insert(path, key.clone());
        Ok(key)
    }
}

fn root_for(path: &Path) -> Result<&Path> {
    ensure!(path.is_absolute(), "secret path must be absolute");
    path.ancestors().last().context("secret path root missing")
}
fn check(path: &Path) -> Result<()> {
    filesystem::check_path(root_for(path)?, path)
}

pub(crate) fn recorded_categories(shine_dir: &Path) -> Result<impl Iterator<Item = String>> {
    let dir = std::path::absolute(shine_dir)?;
    let store = SecretStore::read_with(|name| private_read(&dir.join(name)))?;
    Ok(store.entries.into_iter().map(|entry| entry.category))
}

pub(crate) fn recovery_journal(root: &Path) -> Result<Option<Zeroizing<Vec<u8>>>> {
    private_read(&root.join(APP_SECRET_OPERATION_JOURNAL_FILE))
}

fn private_read(path: &Path) -> Result<Option<Zeroizing<Vec<u8>>>> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    check(path)?;
    #[cfg(windows)]
    platform::verify_acl(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        ensure!(
            metadata.uid() == unsafe { libc::geteuid() } && metadata.mode() & 0o077 == 0,
            "App secret state must be owned by the current user and private"
        );
    }
    let _ = metadata;
    Ok(Some(filesystem::read_file(path, 8 * 1024 * 1024)?.1))
}

// Only the directory containing the changed entry needs syncing. Open it
// before mutation: an existing ancestor may grant search but not read access.
fn change_entry(path: &Path, change: impl FnOnce() -> Result<()>) -> Result<()> {
    #[cfg(unix)]
    let directory = platform::open_directory(path.parent().context("secret parent missing")?)?;
    #[cfg(not(unix))]
    let _ = path;
    change()?;
    #[cfg(unix)]
    directory.sync_all()?;
    Ok(())
}

fn parents(path: &Path) -> Result<()> {
    let parent = path.parent().context("secret target parent missing")?;
    if parent.try_exists()? {
        return Ok(());
    }
    parents(parent)?;
    change_entry(parent, || platform::private_directory(parent).map(|_| ()))
}

fn check_parent_access(path: &Path, permissions: &SecretFilePermissions) -> Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let uid = permissions.uid.unwrap_or(unsafe { libc::geteuid() });
        if uid == unsafe { libc::geteuid() } || uid == 0 {
            return Ok(());
        }
        let gid = permissions.gid.unwrap_or(unsafe { libc::getegid() });
        for parent in path.ancestors().skip(1) {
            let metadata = fs::symlink_metadata(parent).with_context(|| {
                format!(
                    "pre-create secret parent directories accessible to uid {uid}: {}",
                    parent.display()
                )
            })?;
            let execute = if metadata.uid() == uid {
                0o100
            } else if metadata.gid() == gid {
                0o010
            } else {
                0o001
            };
            ensure!(
                metadata.is_dir() && metadata.mode() & execute != 0,
                "secret parent must grant Unix directory traversal to uid {uid}, gid {gid}: {}",
                parent.display()
            );
        }
    }
    #[cfg(not(unix))]
    let _ = (path, permissions);
    Ok(())
}

fn write_private(
    path: &Path,
    bytes: &[u8],
    permissions: &SecretFilePermissions,
    replace: bool,
) -> Result<()> {
    check(path)?;
    check_parent_access(path, permissions)?;
    parents(path)?;
    let temp = path.with_file_name(format!(".shine-secret-{}", uuid::Uuid::new_v4()));
    #[cfg(not(unix))]
    ensure!(
        permissions.uid.is_none() && permissions.gid.is_none(),
        "Unix ownership is unsupported on this platform"
    );
    let result = change_entry(path, || {
        let mut file = platform::create_private(&temp)?;
        file.write_all(bytes)?;
        #[cfg(unix)]
        {
            use std::os::fd::AsRawFd;
            use std::os::unix::fs::PermissionsExt;
            let uid = permissions.uid.unwrap_or(unsafe { libc::geteuid() });
            let gid = permissions.gid.unwrap_or(unsafe { libc::getegid() });
            ensure!(
                unsafe { libc::fchown(file.as_raw_fd(), uid, gid) } == 0,
                "cannot set secret file owner/group"
            );
            file.set_permissions(fs::Permissions::from_mode(permissions.mode))?;
        }
        file.sync_all()?;
        check(path)?;
        if replace {
            fs::rename(&temp, path)?;
        } else {
            platform::publish_new(&temp, path)?;
        }
        Ok(())
    });
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result
}
impl SecretFileObservation for Provider {
    fn verify_recovery_key(&self) -> Result<()> {
        self.key(true).map(drop)
    }

    fn exists(&self, path: &Path) -> Result<bool> {
        check(path)?;
        match fs::symlink_metadata(path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Err(e) => Err(e.into()),
            Ok(_) => Ok(true),
        }
    }

    fn observe(&self, path: &Path) -> Result<Option<SecretObservation>> {
        if !self.exists(path)? {
            return Ok(None);
        }
        let (file, bytes) = filesystem::read_file(path, MAX_FILE)?;
        #[cfg(unix)]
        let metadata = file.metadata()?;
        #[cfg(unix)]
        let (permissions, identity) = {
            use std::os::unix::fs::MetadataExt;
            (
                SecretFilePermissions {
                    uid: Some(metadata.uid()),
                    gid: Some(metadata.gid()),
                    mode: metadata.mode() & 0o7777,
                },
                format!("{}:{}", metadata.dev(), metadata.ino()),
            )
        };
        #[cfg(windows)]
        let (permissions, identity) = (
            SecretFilePermissions {
                uid: None,
                gid: None,
                mode: if platform::verify_acl(path).is_ok() {
                    0o600
                } else {
                    0o777
                },
            },
            format!("{:?}", platform::identity(&file)?),
        );
        Ok(Some(SecretObservation {
            fingerprint: self.fingerprint(&bytes)?,
            permissions,
            identity,
        }))
    }
    fn state(&self, name: &str) -> Result<Option<Zeroizing<Vec<u8>>>> {
        ensure!(
            matches!(
                name,
                "app-secret-manifest.json" | "app-secret-operation.json"
            ),
            "invalid secret state name"
        );
        private_read(&self.config.shine_dir().join(name))
    }
}
impl SecretFileIo for Provider {
    fn resolve_permissions(&self, permissions: &SecretFilePermissions) -> SecretFilePermissions {
        #[cfg(unix)]
        {
            SecretFilePermissions {
                uid: Some(permissions.uid.unwrap_or(unsafe { libc::geteuid() })),
                gid: Some(permissions.gid.unwrap_or(unsafe { libc::getegid() })),
                mode: permissions.mode,
            }
        }
        #[cfg(not(unix))]
        {
            permissions.clone()
        }
    }
    fn fingerprint(&self, bytes: &[u8]) -> Result<String> {
        keyed_fingerprint(&self.key(false)?, bytes)
    }
    fn save_state(&self, name: &str, bytes: Option<&[u8]>) -> Result<()> {
        self.state(name)?;
        let path = self.config.shine_dir().join(name);
        match bytes {
            Some(bytes) => write_private(
                &path,
                bytes,
                &SecretFilePermissions {
                    uid: None,
                    gid: None,
                    mode: 0o600,
                },
                true,
            ),
            None => self.remove(&path),
        }
    }
    fn prepare_key(&self) -> Result<()> {
        let key = self.key(false)?;
        let path = self.key_path();
        match private_read(&path)? {
            Some(bytes) => ensure!(
                bytes.as_slice() == key.as_slice(),
                "fingerprint key changed"
            ),
            None => write_private(
                &path,
                &key,
                &SecretFilePermissions {
                    uid: None,
                    gid: None,
                    mode: 0o600,
                },
                false,
            )?,
        }
        Ok(())
    }
    fn lock_paths(&self, paths: &[PathBuf]) -> Result<Box<dyn Send>> {
        if paths.is_empty() {
            return Ok(Box::new(()));
        }
        let root = root_for(&paths[0])?;
        Ok(Box::new(filesystem::PathLocks::acquire(
            self.config.shine_dir(),
            root,
            &paths[0],
            &paths
                .iter()
                .map(|p| (p.clone(), p.clone()))
                .collect::<Vec<_>>(),
        )?))
    }
    fn create(&self, path: &Path, bytes: &[u8], permissions: &SecretFilePermissions) -> Result<()> {
        self.check_target(path, permissions)?;
        write_private(path, bytes, permissions, false)
    }
    fn check_rollback_access(&self, path: &Path) -> Result<()> {
        #[cfg(windows)]
        platform::verify_acl(path)?;
        // Reject an unsyncable rollback move before restricting the old file.
        #[cfg(unix)]
        platform::open_directory(path.parent().context("secret parent missing")?)?;
        Ok(())
    }
    fn set_permissions(&self, path: &Path, permissions: &SecretFilePermissions) -> Result<()> {
        check(path)?;
        #[cfg(unix)]
        {
            use std::os::fd::AsRawFd;
            use std::os::unix::fs::PermissionsExt;
            let file = platform::open_read(path)?;
            platform::identity(&file)?;
            // Restrict access before changing ownership; the final mode is the approved one.
            file.set_permissions(fs::Permissions::from_mode(0o600))?;
            ensure!(
                unsafe {
                    libc::fchown(
                        file.as_raw_fd(),
                        permissions.uid.unwrap_or(libc::geteuid()),
                        permissions.gid.unwrap_or(libc::getegid()),
                    )
                } == 0,
                "cannot set secret rollback ownership"
            );
            file.set_permissions(fs::Permissions::from_mode(permissions.mode))?;
            file.sync_all()?;
        }
        #[cfg(windows)]
        {
            let _ = permissions;
            platform::verify_acl(path)?;
        }
        Ok(())
    }
    fn rename(&self, from: &Path, to: &Path) -> Result<()> {
        check(from)?;
        check(to)?;
        ensure!(
            from.parent() == to.parent(),
            "secret rollback must be a sibling"
        );
        ensure!(!to.try_exists()?, "secret rename destination occupied");
        change_entry(to, || Ok(fs::rename(from, to)?))
    }
    fn remove(&self, path: &Path) -> Result<()> {
        check(path)?;
        change_entry(path, || Ok(fs::remove_file(path)?))
    }
    fn check_target(&self, path: &Path, permissions: &SecretFilePermissions) -> Result<()> {
        filesystem::check_git(root_for(path)?, path)?;
        check_parent_access(path, permissions)?;
        // For a new target, the first existing parent will gain either a
        // directory or the file itself. Check before decryption and journaling.
        #[cfg(unix)]
        if !path.try_exists()? {
            for parent in path.ancestors().skip(1) {
                if parent.try_exists()? {
                    platform::open_directory(parent)?;
                    break;
                }
            }
        }
        Ok(())
    }
}
impl SecretFileProvider for Provider {
    fn preflight_decryption<'a>(
        &'a self,
        requests: &'a [FileReleaseRequest],
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<()>> + Send + 'a>> {
        Box::pin(async move {
            let broker = crate::ssh::file_broker::enabled().await?;
            ensure!(
                *self.broker.get_or_init(|| broker) == broker,
                "secret provider changed; retry"
            );
            if !broker {
                crate::secret::review_identities(
                    &self.config,
                    requests.iter().flat_map(|request| {
                        request
                            .release
                            .iter()
                            .map(|source| request.ciphertexts[source].as_str())
                    }),
                )?;
            }
            Ok(())
        })
    }

    fn decrypt<'a>(&'a self, request: &'a FileReleaseRequest) -> SecretFuture<'a> {
        Box::pin(platform::prepare(async move {
            let broker = crate::ssh::file_broker::enabled().await?;
            ensure!(
                self.broker.get() == Some(&broker),
                "secret provider changed after preflight; retry"
            );
            if broker {
                crate::ssh::file_broker::request(request.clone(), false).await
            } else {
                crate::ssh::file_broker::decrypt(&self.config, request).await
            }
        }))
    }
}
