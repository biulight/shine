//! A live overlay rooted at one open directory. Only its explicitly selected root may be a link.
use super::{escape_controls, is_git_metadata_entry, is_safe_asset_path};
use anyhow::{Context, Result, ensure};
use cap_fs_ext::{DirExt, FollowSymlinks, OpenOptionsFollowExt};
use cap_std::fs::{Dir, Metadata, OpenOptions};
use std::collections::BTreeSet;
use std::io::Read;
use std::path::{Component, Path, PathBuf};

pub(super) struct Overlay<'a> {
    root: Dir,
    display: &'a Path,
}

impl<'a> Overlay<'a> {
    pub(super) fn open(path: &'a Path) -> Result<Self> {
        let root =
            Dir::open_ambient_dir(path, cap_std::ambient_authority()).with_context(|| {
                format!(
                    "opening preset overlay {}",
                    escape_controls(&path.display().to_string())
                )
            })?;
        Ok(Self {
            root,
            display: path,
        })
    }

    fn display_path(&self, relative: &Path) -> String {
        escape_controls(&self.display.join(relative).display().to_string())
    }

    pub(super) fn collect_paths(&self, prefix: &str, paths: &mut BTreeSet<String>) -> Result<()> {
        let prefix = Path::new(prefix);
        let mut pending = vec![PathBuf::new()];
        while let Some(relative) = pending.pop() {
            let dir = open_asset_directory(&self.root, &relative).with_context(|| {
                format!("opening overlay directory {}", self.display_path(&relative))
            })?;
            let context = || {
                format!(
                    "enumerating overlay directory {}",
                    self.display_path(&relative)
                )
            };
            for entry in dir.entries().with_context(context)? {
                let name = entry.with_context(context)?.file_name();
                if is_git_metadata_entry(Path::new(&name)) {
                    continue;
                }
                let child = relative.join(&name);
                let metadata = dir.symlink_metadata(&name).with_context(|| {
                    format!("inspecting overlay entry {}", self.display_path(&child))
                })?;
                if is_link(&metadata) {
                    continue;
                }
                if metadata.is_dir() {
                    if name != "node_modules"
                        && (child.starts_with(prefix) || prefix.starts_with(&child))
                    {
                        pending.push(child);
                    }
                } else if metadata.is_file()
                    && child.starts_with(prefix)
                    && child != prefix
                    && let Some(path) = child.to_str()
                {
                    let path = path.replace(std::path::MAIN_SEPARATOR, "/");
                    if is_safe_asset_path(&path) {
                        paths.insert(path);
                    }
                }
            }
        }
        Ok(())
    }

    pub(super) fn read(&self, path: &Path) -> Result<Vec<u8>> {
        let read = || -> Result<Vec<u8>> {
            let parent = open_asset_directory(
                &self.root,
                path.parent().context("overlay path has no parent")?,
            )?;
            let name = path.file_name().context("overlay path has no filename")?;
            let mut options = OpenOptions::new();
            options.read(true).follow(FollowSymlinks::No);
            #[cfg(unix)]
            cap_std::fs::OpenOptionsExt::custom_flags(&mut options, libc::O_NONBLOCK);
            let mut file = parent.open_with(name, &options)?;
            let metadata = file.metadata()?;
            ensure!(
                metadata.is_file() && !is_link(&metadata),
                "overlay entry must be a regular file"
            );
            let mut bytes = Vec::new();
            file.read_to_end(&mut bytes)?;
            Ok(bytes)
        };
        read().with_context(|| format!("reading overlay file {}", self.display_path(path)))
    }
}

/// Only a missing catalog entry allows fallback. Keep a selected root open through lookup.
pub(crate) fn read_overlay_env_catalog(
    root: &Path,
    external_base: bool,
) -> Result<Option<Vec<u8>>> {
    let overlay = Overlay::open(root)?;
    let path = Path::new(super::ENV_CATALOG_FILE);
    let metadata = match overlay.root.symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(error)
                .with_context(|| format!("inspecting catalog {}", overlay.display_path(path)));
        }
    };
    // The full-external catalog historically follows an explicitly linked catalog file.
    if external_base && is_link(&metadata) {
        return std::fs::read(root.join(path))
            .map(Some)
            .with_context(|| format!("reading catalog {}", overlay.display_path(path)));
    }
    overlay.read(path).map(Some)
}

pub(super) fn open_asset_directory(root: &Dir, relative: &Path) -> Result<Dir> {
    let mut dir = root.try_clone()?;
    for part in relative.components() {
        let Component::Normal(name) = part else {
            anyhow::bail!("invalid preset directory");
        };
        ensure!(name != "node_modules", "invalid preset directory");
        dir = dir.open_dir_nofollow(name)?;
        #[cfg(windows)]
        ensure!(
            !is_link(&dir.dir_metadata()?),
            "preset directory is a reparse point"
        );
    }
    Ok(dir)
}

fn is_link(metadata: &Metadata) -> bool {
    #[cfg(windows)]
    {
        use cap_std::fs::MetadataExt;
        metadata.file_attributes()
            & windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT
            != 0
    }
    #[cfg(not(windows))]
    {
        metadata.is_symlink()
    }
}
