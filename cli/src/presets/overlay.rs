//! A live overlay rooted at one open directory. Only its explicitly selected root may be a link.
use super::{escape_controls, is_git_metadata_entry, is_safe_asset_path};
use anyhow::{Context, Result, ensure};
use cap_fs_ext::{DirExt, MetadataExt};
use cap_std::fs::{Dir, Metadata};
use std::collections::BTreeSet;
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

    pub(super) fn collect_paths(
        &self,
        prefix: &str,
        paths: &mut BTreeSet<String>,
        exclude: Option<&Dir>,
    ) -> Result<()> {
        let excluded = exclude.map(dir_identity).transpose()?;
        let prefix = Path::new(prefix);
        let mut pending = vec![PathBuf::new()];
        while let Some(relative) = pending.pop() {
            let dir = open_asset_directory(&self.root, &relative).with_context(|| {
                format!("opening overlay directory {}", self.display_path(&relative))
            })?;
            // In-place export still inventories the root. A nested output is destination-only.
            if !relative.as_os_str().is_empty()
                && let Some(excluded) = excluded
                && dir_identity(&dir)? == excluded
            {
                continue;
            }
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

    // A strict ancestor output can replace an input under a different logical name.
    // Compare open directories so case folding and explicitly selected aliases agree.
    pub(super) fn check_export_overwrites(
        &self,
        output: &Dir,
        target: &Path,
        overrides: &BTreeSet<String>,
    ) -> Result<()> {
        let source = dir_identity(&self.root)?;
        if dir_identity(output)? == source {
            return Ok(());
        }
        let embedded = super::embedded_asset_paths("");
        let paths: Vec<_> = embedded.iter().chain(overrides).map(Path::new).collect();
        let prefixes: BTreeSet<_> = paths
            .iter()
            .flat_map(|p| p.ancestors().skip(1))
            .filter(|p| !p.as_os_str().is_empty())
            .collect();
        for prefix in prefixes {
            let dir = match open_asset_directory(output, prefix) {
                Ok(dir) => dir,
                Err(e)
                    if e.downcast_ref::<std::io::Error>()
                        .is_some_and(|e| e.kind() == std::io::ErrorKind::NotFound) =>
                {
                    continue;
                }
                Err(e) => {
                    return Err(e).with_context(|| {
                        format!("checking export directory {:?}", target.join(prefix))
                    });
                }
            };
            if dir_identity(&dir)? != source {
                continue;
            }
            for path in &paths {
                let Ok(relative) = path.strip_prefix(prefix) else {
                    continue;
                };
                match self.root.symlink_metadata(relative) {
                    Ok(meta) if meta.is_file() => anyhow::bail!(
                        "exporting {path:?} to {:?} would overwrite overlay input {relative:?}",
                        target.join(path)
                    ),
                    Ok(_) => {}
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                    Err(e) => return Err(e.into()),
                }
            }
        }
        Ok(())
    }

    pub(super) fn read(&self, path: &Path) -> Result<Vec<u8>> {
        self.read_with_mode(path).map(|(bytes, _)| bytes)
    }

    pub(super) fn read_with_mode(&self, path: &Path) -> Result<(Vec<u8>, bool)> {
        let read = || {
            let parent = open_asset_directory(
                &self.root,
                path.parent().context("overlay path has no parent")?,
            )?;
            let name = path.file_name().context("overlay path has no filename")?;
            shine_core::runtime::read_preset_file_at(&parent, name)
        };
        read().with_context(|| format!("reading overlay file {}", self.display_path(path)))
    }
}

fn dir_identity(dir: &Dir) -> std::io::Result<(u64, u64)> {
    let meta = dir.dir_metadata()?;
    Ok((meta.dev(), meta.ino()))
}

fn read_regular(parent: &Dir, name: &std::ffi::OsStr) -> Result<Vec<u8>> {
    shine_core::runtime::read_preset_file_at(parent, name).map(|(bytes, _)| bytes)
}

/// Full-external catalogs allow relative and absolute links, including targets outside the tree.
/// Resolve relative targets against the open containing directory at each hop.
fn read_linked_catalog(root: &Dir, leaf: &Path) -> Result<Vec<u8>> {
    let mut dir = root.try_clone()?;
    let mut path = leaf.to_owned();
    let mut links = 0;
    loop {
        if path.is_absolute() {
            let anchor = path
                .ancestors()
                .last()
                .context("missing catalog path root")?;
            dir = Dir::open_ambient_dir(anchor, cap_std::ambient_authority())?;
            path = path.strip_prefix(anchor)?.to_owned();
        }
        let mut parts = path.components();
        let mut next_target = None;
        while let Some(part) = parts.next() {
            match part {
                Component::CurDir => continue,
                Component::ParentDir => dir = dir.open_parent_dir(cap_std::ambient_authority())?,
                Component::Normal(name) => {
                    let metadata = dir.symlink_metadata(name)?;
                    if is_link(&metadata) {
                        links += 1;
                        ensure!(links <= 40, "too many catalog links");
                        let mut target = dir.read_link_contents(name)?;
                        if !parts.as_path().as_os_str().is_empty() {
                            target.push(parts.as_path());
                        }
                        next_target = Some(target);
                        break;
                    }
                    if parts.as_path().as_os_str().is_empty() {
                        ensure!(metadata.is_file(), "catalog must be a regular file");
                        return read_regular(&dir, name);
                    }
                    dir = dir.open_dir_nofollow(name)?;
                }
                _ => anyhow::bail!("invalid catalog link target"),
            }
        }
        path = next_target.context("catalog must be a regular file")?;
    }
}

/// Only a missing catalog entry allows fallback. Keep a selected root open through lookup.
pub(crate) fn read_env_catalog(root: &Path, external_base: bool) -> Result<Option<Vec<u8>>> {
    let dir = Dir::open_ambient_dir(root, cap_std::ambient_authority())
        .with_context(|| format!("opening preset catalog directory {root:?}"))?;
    read_catalog_entry(&dir, external_base)
        .with_context(|| format!("reading catalog {:?}", root.join(super::ENV_CATALOG_FILE)))
}

pub(super) fn read_catalog_entry(dir: &Dir, follow_links: bool) -> Result<Option<Vec<u8>>> {
    let path = Path::new(super::ENV_CATALOG_FILE);
    let metadata = match dir.symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    if follow_links && is_link(&metadata) {
        return read_linked_catalog(dir, path).map(Some);
    }
    ensure!(
        metadata.is_file() && !is_link(&metadata),
        "catalog must be a regular file"
    );
    read_regular(dir, path.as_os_str()).map(Some)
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
