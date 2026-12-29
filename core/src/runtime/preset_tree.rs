//! Directory-relative observation used by both runtime capture and preset authoring.
use super::path_text::is_git_metadata_entry;
use super::{FileKind, HostError};
use anyhow::{Context, Result, ensure};
use cap_fs_ext::{DirExt, FollowSymlinks, OpenOptionsFollowExt};
use cap_std::fs::{Dir, Metadata, OpenOptions};
use std::ffi::{OsStr, OsString};
use std::io::Read;
use std::path::{Path, PathBuf};

#[derive(Default)]
pub struct PresetTree {
    pub files: Vec<(PathBuf, Vec<u8>, bool)>,
    /// Entries intentionally excluded from snapshots but relevant to bundle policy.
    pub links: Vec<PathBuf>,
    pub dependency_entries: Vec<PathBuf>,
}

pub(super) trait PresetDirectory: Sized {
    fn names(&self) -> Result<Vec<OsString>>;
    fn kind(&self, name: &OsStr) -> Result<FileKind>;
    fn child(&self, name: &OsStr) -> Result<Self>;
    fn regular(&self, name: &OsStr) -> Result<(Vec<u8>, bool)>;
}

pub(super) fn walk(root: &Path, dir: impl PresetDirectory) -> Result<PresetTree> {
    walk_selected(root, dir, None)
}

fn walk_selected(
    root: &Path,
    dir: impl PresetDirectory,
    mut lifecycle: Option<&mut Vec<String>>,
) -> Result<PresetTree> {
    fn frame<D: PresetDirectory>(
        path: PathBuf,
        dir: D,
    ) -> Result<(PathBuf, D, std::vec::IntoIter<OsString>)> {
        let mut names = dir
            .names()
            .with_context(|| format!("reading preset directory {path:?}"))?;
        names.sort();
        Ok((path, dir, names.into_iter()))
    }
    let mut stack = vec![frame(root.to_owned(), dir)?];
    let mut tree = PresetTree::default();
    while let Some((path, parent, names)) = stack.last_mut() {
        let Some(name) = names.next() else {
            stack.pop();
            continue;
        };
        // Native names can include backslashes which the snapshot interprets
        // as separators. Keep such aliases in the same collision checks.
        if lifecycle.is_some()
            && path == root
            && !matches!(
                name.as_encoded_bytes().split(|b| *b == b'\\').next(),
                Some(b"app" | b"shell" | b"sys")
            )
        {
            continue;
        }
        let child = path.join(&name);
        let kind = parent
            .kind(&name)
            .with_context(|| format!("inspecting preset entry {child:?}"))?;
        if name == "node_modules" {
            tree.dependency_entries.push(child.clone());
        }
        match kind {
            FileKind::Symlink => tree.links.push(child),
            _ if is_git_metadata_entry(Path::new(&name)) => {}
            FileKind::Directory if name == "node_modules" => {}
            FileKind::Directory => {
                let dir = parent
                    .child(&name)
                    .with_context(|| format!("opening preset directory {child:?}"))?;
                let next = frame(child, dir)?;
                stack.push(next);
            }
            FileKind::File => {
                if let Some(ancestors) = lifecycle.as_mut()
                    && (path == root || path.parent() == Some(root))
                {
                    let key =
                        super::path_text::preset_path(child.strip_prefix(root)?).replace('\\', "/");
                    if super::preset::logical_category(&key).is_none() {
                        // A file where the other layer needs a directory still
                        // blocks that category. Its content is never an input.
                        ancestors.push(key);
                        continue;
                    }
                }
                let (bytes, executable) = parent
                    .regular(&name)
                    .with_context(|| format!("reading preset file {child:?}"))?;
                tree.files.push((child, bytes, executable));
            }
        }
    }
    Ok(tree)
}

pub(super) fn read_real(
    root: &Path,
    lifecycle: Option<&mut Vec<String>>,
) -> Result<PresetTree, HostError> {
    // The caller has resolved the selected root alias. Do not follow a replacement at its leaf.
    let dir = match (root.parent(), root.file_name()) {
        (Some(parent), Some(name)) => Dir::open_ambient_dir(
            if parent.as_os_str().is_empty() {
                Path::new(".")
            } else {
                parent
            },
            cap_std::ambient_authority(),
        )
        .and_then(|dir| dir.open_dir_nofollow(name)),
        _ => Dir::open_ambient_dir(root, cap_std::ambient_authority()),
    }
    .map_err(HostError::io)?;
    if is_link(&dir.dir_metadata().map_err(HostError::io)?) {
        return Err(HostError::new(
            std::io::ErrorKind::InvalidInput,
            anyhow::anyhow!("expected regular preset directory {root:?}"),
        ));
    }
    walk_selected(root, dir, lifecycle)
        .map_err(|e| HostError::new(std::io::ErrorKind::InvalidData, e))
}

fn is_link(meta: &Metadata) -> bool {
    #[cfg(windows)]
    {
        use cap_std::fs::MetadataExt;
        meta.file_attributes()
            & windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT
            != 0
    }
    #[cfg(not(windows))]
    {
        meta.is_symlink()
    }
}

impl PresetDirectory for Dir {
    fn names(&self) -> Result<Vec<OsString>> {
        self.entries()?
            .map(|entry| Ok(entry?.file_name()))
            .collect()
    }

    fn kind(&self, name: &OsStr) -> Result<FileKind> {
        let meta = self.symlink_metadata(name)?;
        if is_link(&meta) {
            Ok(FileKind::Symlink)
        } else if meta.is_dir() {
            Ok(FileKind::Directory)
        } else if meta.is_file() {
            Ok(FileKind::File)
        } else {
            anyhow::bail!("special filesystem entries are not supported")
        }
    }

    fn child(&self, name: &OsStr) -> Result<Self> {
        let dir = self.open_dir_nofollow(name)?;
        ensure!(
            !is_link(&dir.dir_metadata()?),
            "expected regular preset directory"
        );
        Ok(dir)
    }

    fn regular(&self, name: &OsStr) -> Result<(Vec<u8>, bool)> {
        read_preset_file_at(self, name)
    }
}

/// Read one regular child of an open preset directory. The bytes and mode come from the same file.
pub fn read_preset_file_at(parent: &Dir, name: &OsStr) -> Result<(Vec<u8>, bool)> {
    ensure!(
        Path::new(name).file_name() == Some(name),
        "expected one preset filename"
    );
    let mut options = OpenOptions::new();
    options.read(true).follow(FollowSymlinks::No);
    #[cfg(unix)]
    cap_std::fs::OpenOptionsExt::custom_flags(&mut options, libc::O_NONBLOCK);
    let mut file = parent.open_with(name, &options)?;
    let meta = file.metadata()?;
    ensure!(
        meta.is_file() && !is_link(&meta),
        "expected regular preset file"
    );
    #[cfg(unix)]
    let executable = cap_std::fs::PermissionsExt::mode(&meta.permissions()) & 0o111 != 0;
    #[cfg(not(unix))]
    let executable = false;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)?;
    Ok((bytes, executable))
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn open_directory_retains_its_files_and_modes_after_rename() {
        use std::os::unix::fs::PermissionsExt;
        let temp = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        let root = temp.join("selected");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("data"), b"first").unwrap();
        std::fs::set_permissions(root.join("data"), std::fs::Permissions::from_mode(0o700))
            .unwrap();
        let dir = Dir::open_ambient_dir(&root, cap_std::ambient_authority()).unwrap();
        std::fs::rename(&root, temp.join("old")).unwrap();
        std::fs::create_dir(&root).unwrap();
        std::fs::write(root.join("data"), b"second").unwrap();
        // A newly published regular file must contribute both its own mode and its own bytes.
        let leaf = OsStr::new("data");
        assert_eq!(dir.kind(leaf).unwrap(), FileKind::File);
        let current = dir.regular(leaf).unwrap();
        assert_eq!(current, (b"first".to_vec(), true));
        let replacement = temp.join("replacement");
        std::fs::write(&replacement, b"new contents").unwrap();
        std::fs::set_permissions(&replacement, std::fs::Permissions::from_mode(0o600)).unwrap();
        std::fs::rename(replacement, temp.join("old/data")).unwrap();
        let tree = walk(&root, dir).unwrap();
        assert_eq!(
            tree.files,
            [(root.join("data"), b"new contents".to_vec(), false)]
        );
        std::fs::remove_dir_all(temp).unwrap();
    }
}
