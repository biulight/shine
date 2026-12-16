//! Native output paths shared by the CLI and Core lifecycle host.

use std::path::{Component, Path, PathBuf};

use super::write_checked;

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
    anyhow::ensure!(
        std::os::windows::fs::MetadataExt::file_attributes(&meta) & 0x400 == 0,
        "{kind} lock cannot be a reparse point"
    );
    Ok(())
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
    directory: &Path,
    outputs: impl Iterator<Item = &'a Path>,
) -> anyhow::Result<PathBuf> {
    check_directory(state, directory, outputs, false)
}

/// A recursive writer has no closed inventory. It cannot claim an ancestor
/// of the runtime mirror or a detached checkout either.
pub fn check_output_tree(state: &Path, directory: &Path) -> anyhow::Result<PathBuf> {
    check_directory(state, directory, std::iter::empty(), true)
}

fn check_directory<'a>(
    state: &Path,
    directory: &Path,
    outputs: impl Iterator<Item = &'a Path>,
    tree: bool,
) -> anyhow::Result<PathBuf> {
    let key = |path: &Path| crate::install::manifest::claim_key(path);
    let state = anchored(state)?;
    let physical = resolve_output_directory(&state)?;
    let roots = [key(&state), key(&physical)];
    // Also protect the referent of a detached mirror that has become a link.
    let mirror = physical.join("overlay");
    let mirror = match std::fs::symlink_metadata(&mirror) {
        Ok(metadata) if metadata.is_symlink() => {
            // Keep a dangling destination reserved without blocking unrelated recovery
            // writes such as disabling a proxy in the user configuration.
            let target = physical.join(std::fs::read_link(&mirror)?);
            key(&resolve_output_directory(&target)?)
        }
        Ok(_) => key(&std::fs::canonicalize(mirror)?),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => key(&mirror),
        Err(e) => return Err(e.into()),
    };
    let check = |path: &Path| -> std::io::Result<()> {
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
        Ok(())
    };
    let declared = anchored(directory)?;
    check(&declared)?;
    // create_dir_all can create a missing component even when a later '..' leaves it.
    let target = resolve_with_check(&declared, check)?;
    check(&target)?;
    if tree {
        let root = key(&target);
        anyhow::ensure!(
            !mirror.starts_with(&root) && !roots.iter().any(|state| state.starts_with(&root)),
            "managed mirrors are read-only; choose a different directory"
        );
    }
    // Export rejects interior links independently and supplies its complete inventory.
    for relative in outputs {
        check(&target.join(relative))?;
    }
    Ok(target)
}

/// A path selected before a lock wait, external tool, or staging operation.
#[derive(Debug, Clone)]
pub struct OutputPath {
    state: PathBuf,
    declared: PathBuf,
    pub resolved: PathBuf,
}

impl OutputPath {
    pub fn new(state: &Path, declared: &Path) -> anyhow::Result<Self> {
        let state = anchored(state)?;
        let declared = anchored(declared)?;
        let resolved = Self::resolve(&state, &declared)?;
        Ok(Self {
            state,
            declared,
            resolved,
        })
    }

    pub fn declared(&self) -> &Path {
        &self.declared
    }

    pub fn related(&self, path: &Path) -> anyhow::Result<Self> {
        self.verify()?;
        Self::new(&self.state, path)
    }

    pub fn sibling(&self, name: &std::ffi::OsStr) -> anyhow::Result<Self> {
        self.related(&self.declared.with_file_name(name))
    }

    fn resolve(state: &Path, path: &Path) -> anyhow::Result<PathBuf> {
        use anyhow::Context;
        let parent = path.parent().context("output has no parent")?;
        let name = path.file_name().context("output has no filename")?;
        Ok(check_output_directory(state, parent, std::iter::once(Path::new(name)))?.join(name))
    }

    pub fn verify(&self) -> anyhow::Result<()> {
        anyhow::ensure!(
            Self::resolve(&self.state, &self.declared)? == self.resolved,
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
