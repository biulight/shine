//! Native output paths shared by the CLI and Core lifecycle host.

use std::path::{Component, Path, PathBuf};

use super::write_checked;
use crate::runtime::{
    ControlEntry, STATE_RESERVED_MESSAGE, contains_sidecar_lock, control_entry, maintenance_scope,
};

#[derive(Clone, Debug, PartialEq, Eq)]
enum OutputKind {
    Runtime,
    // The lifecycle publishes its own receipts and journals, never a lock.
    Lifecycle,
    External,
    User(PathBuf),
    // Ordinary seal checks its own lock by handle, including across aliases.
    SealSource(PathBuf),
}

/// Unlike replaceable outputs, persistent locks are opened in place.
pub fn check_lock_file(path: &Path, kind: &str) -> anyhow::Result<()> {
    let meta = match std::fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error.into()),
    };
    if !meta.is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!("{kind} lock must be a regular file"),
        )
        .into());
    }
    #[cfg(unix)]
    anyhow::ensure!(
        std::os::unix::fs::MetadataExt::nlink(&meta) == 1,
        "{kind} lock has multiple links"
    );
    #[cfg(windows)]
    check_windows_lock_file(
        path,
        kind,
        std::os::windows::fs::MetadataExt::file_attributes(&meta),
    )?;
    Ok(())
}

#[cfg(any(windows, test))]
fn check_windows_lock_file(path: &Path, kind: &str, attributes: u32) -> anyhow::Result<()> {
    use crate::runtime::{FileSystemObservationHost, RealHost};
    anyhow::ensure!(
        attributes & 0x400 == 0,
        "{kind} lock cannot be a reparse point"
    );
    // Windows directory-entry metadata lacks the link count. RealHost checks
    // it with a metadata-only handle, without acquiring or creating the lock.
    RealHost
        .check_file_links(path)
        .map_err(|error| error.into_anyhow("checking persistent lock links"))
}

#[test]
fn f16_windows_lock_preflight_checks_links_before_acquisition() {
    let root = std::env::temp_dir().join(format!("shine-lock-links-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&root).unwrap();
    let path = root.join("config-write.lock");
    std::fs::write(&path, "keep").unwrap();
    check_windows_lock_file(&path, "configuration", 0).unwrap();
    assert!(check_windows_lock_file(&path, "configuration", 0x400).is_err());
    let alias = root.join("other");
    std::fs::hard_link(&path, &alias).unwrap();
    let result = check_windows_lock_file(&path, "configuration", 0);
    assert_eq!(std::fs::read(&alias).unwrap(), b"keep");
    std::fs::remove_dir_all(root).unwrap();
    assert!(format!("{:#}", result.unwrap_err()).contains("multiple links"));
}

// std::path::absolute on Windows collapses '..' even after a regular file
// or a junction. Anchor relative paths without losing those components.
fn anchored(path: &Path) -> std::io::Result<PathBuf> {
    if path.is_absolute() {
        return Ok(path.to_owned());
    }
    let anchored = std::env::current_dir()?.join(path);
    if !anchored.is_absolute() {
        return Err(std::io::Error::other("ambiguous output path"));
    }
    Ok(anchored)
}

/// Return the exact directory to use for mutation. Callers that can wait must
/// recheck the original spelling against this result before publishing.
pub fn check_output_directory<'a>(
    state: &Path,
    home: &Path,
    directory: &Path,
    outputs: impl Iterator<Item = &'a Path>,
) -> anyhow::Result<PathBuf> {
    check_directory(
        state,
        directory,
        outputs,
        &OutputKind::User(anchored(home)?),
        false,
    )
}

/// A recursive writer has no closed inventory. It cannot claim an ancestor
/// of the runtime mirror, a detached checkout or account control files either.
pub fn check_output_tree(state: &Path, home: &Path, directory: &Path) -> anyhow::Result<PathBuf> {
    check_directory(
        state,
        directory,
        std::iter::empty(),
        &OutputKind::User(anchored(home)?),
        true,
    )
}

fn check_directory<'a>(
    state: &Path,
    directory: &Path,
    outputs: impl Iterator<Item = &'a Path>,
    kind: &OutputKind,
    tree: bool,
) -> anyhow::Result<PathBuf> {
    let key = |path: &Path| crate::install::manifest::claim_key(path);
    let state = anchored(state)?;
    let physical = resolve_output_directory(&state)?;
    let roots = [key(&state), key(&physical)];
    // Reserve physical roots too, including a dangling directory alias.
    let control_directory = |name: &str| -> std::io::Result<PathBuf> {
        let path = physical.join(name);
        Ok(match std::fs::symlink_metadata(&path) {
            Ok(metadata) if metadata.is_symlink() => {
                let target = physical.join(std::fs::read_link(&path)?);
                key(&resolve_output_directory(&target)?)
            }
            Ok(_) => key(&std::fs::canonicalize(path)?),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => key(&path),
            Err(e) => return Err(e),
        })
    };
    let mirror = control_directory("overlay")?;
    let maintenance = (*kind != OutputKind::Runtime)
        .then(|| control_directory("maintenance"))
        .transpose()?;
    let check = |path: &Path, file: bool| -> std::io::Result<()> {
        let candidate = key(path);
        if candidate.starts_with(&mirror)
            || roots.iter().any(|root| {
                candidate
                    .strip_prefix(root)
                    .is_ok_and(crate::runtime::is_overlay_entry)
            })
        {
            return Err(std::io::Error::new(
                std::io::ErrorKind::ReadOnlyFilesystem,
                "managed mirrors are read-only; choose a different directory",
            ));
        }
        if *kind != OutputKind::Runtime {
            let sidecar = if file
                && matches!(kind, OutputKind::SealSource(_))
                && candidate.ends_with(".shine-seal.lock")
            {
                candidate.parent().is_some_and(contains_sidecar_lock)
            } else {
                contains_sidecar_lock(&candidate)
            };
            if sidecar
                || account_control(kind, &candidate, file)?
                || maintenance.as_ref().is_some_and(|root| {
                    maintenance_scope(root, &candidate) || (file && root.starts_with(&candidate))
                })
                || roots.iter().any(|root| {
                    (file && root.starts_with(&candidate))
                        || match candidate.strip_prefix(root).ok().and_then(control_entry) {
                            Some(ControlEntry::Reserved) => true,
                            Some(ControlEntry::Lifecycle) => {
                                !file || *kind != OutputKind::Lifecycle
                            }
                            None => false,
                        }
                })
            {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    STATE_RESERVED_MESSAGE,
                ));
            }
        }
        Ok(())
    };
    let declared = anchored(directory)?;
    check(&declared, false)?;
    // create_dir_all can create a missing component even when a later '..' leaves it.
    let target = resolve_with_check(&declared, |path| check(path, false))?;
    check(&target, false)?;
    if tree {
        let root = key(&target);
        let declared = key(&declared);
        // A transfer's child filters never see the receiving root itself.
        for path in [&declared, &root] {
            anyhow::ensure!(
                !path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(crate::runtime::is_file_group_lock_directory),
                STATE_RESERVED_MESSAGE
            );
        }
        anyhow::ensure!(
            !mirror.starts_with(&root) && !roots.iter().any(|state| state.starts_with(&root)),
            "managed mirrors are read-only; choose a different directory"
        );
        anyhow::ensure!(
            !maintenance
                .as_ref()
                .is_some_and(|path| path.starts_with(&root)),
            STATE_RESERVED_MESSAGE
        );
        // The account lock and owner records can live outside the runtime,
        // and either parent can be redirected independently.
        if let OutputKind::User(home) = kind {
            for parent in [home.join(".shine"), home.join(".shine/profile")] {
                anyhow::ensure!(
                    !key(&parent).starts_with(&declared)
                        && !key(&resolve_output_directory(&parent)?).starts_with(&root),
                    STATE_RESERVED_MESSAGE
                );
            }
        }
    }
    // Export rejects interior links independently and supplies its complete inventory.
    for relative in outputs {
        check(&declared.join(relative), true)?;
        if declared != target {
            check(&target.join(relative), true)?;
        }
    }
    Ok(target)
}

// A replacement acts on the final entry, which may itself be a directory link.
// Resolve only its parent, including when the account uses a custom runtime.
fn account_control(kind: &OutputKind, candidate: &Path, file: bool) -> std::io::Result<bool> {
    use crate::install::manifest::claim_key;
    let (OutputKind::User(home) | OutputKind::SealSource(home)) = kind else {
        return Ok(false);
    };
    for (parent, relative) in crate::runtime::account_control_parents(candidate, file) {
        let directory = home.join(relative);
        if parent == claim_key(&directory)
            || parent == claim_key(&resolve_output_directory(&directory)?)
        {
            return Ok(true);
        }
    }
    Ok(false)
}

/// A path selected before a lock wait, external tool, or staging operation.
#[derive(Debug, Clone)]
pub struct OutputPath {
    kind: OutputKind,
    state: PathBuf,
    declared: PathBuf,
    pub resolved: PathBuf,
}

impl OutputPath {
    /// Fixed paths owned by the runtime, including receipts and lock files.
    pub fn new(state: &Path, declared: &Path) -> anyhow::Result<Self> {
        Self::select(state, declared, OutputKind::Runtime)
    }

    pub(crate) fn external(state: &Path, declared: &Path) -> anyhow::Result<Self> {
        Self::select(state, declared, OutputKind::External)
    }

    /// A destination chosen by an operand, configuration or asset inventory.
    pub fn for_user(state: &Path, home: &Path, declared: &Path) -> anyhow::Result<Self> {
        Self::select(state, declared, OutputKind::User(anchored(home)?))
    }

    pub(crate) fn lifecycle(state: &Path, declared: &Path) -> anyhow::Result<Self> {
        Self::select(state, declared, OutputKind::Lifecycle)
    }

    pub fn seal_source(state: &Path, home: &Path, declared: &Path) -> anyhow::Result<Self> {
        Self::select(state, declared, OutputKind::SealSource(anchored(home)?))
    }

    fn select(state: &Path, declared: &Path, kind: OutputKind) -> anyhow::Result<Self> {
        let state = anchored(state)?;
        let declared = anchored(declared)?;
        let resolved = Self::resolve(&state, &declared, &kind)?;
        Ok(Self {
            kind,
            state,
            declared,
            resolved,
        })
    }

    pub fn declared(&self) -> &Path {
        &self.declared
    }

    pub fn state(&self) -> &Path {
        &self.state
    }

    pub fn related(&self, path: &Path) -> anyhow::Result<Self> {
        self.verify()?;
        Self::select(&self.state, path, self.kind.clone())
    }

    pub fn sibling(&self, name: &std::ffi::OsStr) -> anyhow::Result<Self> {
        self.related(&self.declared.with_file_name(name))
    }

    fn resolve(state: &Path, path: &Path, kind: &OutputKind) -> anyhow::Result<PathBuf> {
        use anyhow::Context;
        let parent = path.parent().context("output has no parent")?;
        let name = path.file_name().context("output has no filename")?;
        Ok(
            check_directory(state, parent, std::iter::once(Path::new(name)), kind, false)?
                .join(name),
        )
    }

    pub fn verify(&self) -> anyhow::Result<()> {
        anyhow::ensure!(
            Self::resolve(&self.state, &self.declared, &self.kind)? == self.resolved,
            "output destination changed; retry the command"
        );
        Ok(())
    }

    pub async fn write(
        self,
        bytes: impl AsRef<[u8]> + Send + 'static,
        replace: bool,
        private: bool,
    ) -> anyhow::Result<()> {
        self.verify()?;
        let path = self.resolved.clone();
        tokio::fs::create_dir_all(path.parent().expect("validated output parent")).await?;
        write_checked(&path, bytes, replace, private, move || self.verify()).await
    }
}

/// Resolve existing directory aliases before interpreting each subsequent `..`.
/// Missing directories stay virtual until the caller publishes its output.
pub fn resolve_output_directory(directory: &Path) -> std::io::Result<PathBuf> {
    resolve_with_check(directory, |_| Ok(()))
}

fn resolve_with_check(
    directory: &Path,
    check: impl Fn(&Path) -> std::io::Result<()>,
) -> std::io::Result<PathBuf> {
    let mut resolved = PathBuf::new();
    for part in directory.components() {
        match part {
            Component::ParentDir => {
                resolved.pop();
            }
            Component::CurDir => {}
            Component::Prefix(_) | Component::RootDir => resolved.push(part.as_os_str()),
            Component::Normal(_) => {
                resolved.push(part.as_os_str());
                check(&resolved)?;
                match std::fs::symlink_metadata(&resolved) {
                    Ok(_) => {
                        resolved = std::fs::canonicalize(&resolved)?;
                        if !std::fs::metadata(&resolved)?.is_dir() {
                            return Err(std::io::ErrorKind::NotADirectory.into());
                        }
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                    Err(error) => return Err(error),
                }
            }
        }
    }
    Ok(resolved)
}

pub fn resolved_output_path(output: &Path) -> std::io::Result<PathBuf> {
    let parent = output
        .parent()
        .ok_or_else(|| std::io::Error::other("output has no parent"))?;
    let name = output
        .file_name()
        .ok_or_else(|| std::io::Error::other("output has no filename"))?;
    Ok(resolve_output_directory(parent)?.join(name))
}
