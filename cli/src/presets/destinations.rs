//! Resolve ambiguous export spellings using the destination directory's native name lookup.
use super::{escape_controls, overlay::open_asset_directory};
use anyhow::{Context, Result, bail};
use cap_fs_ext::{DirExt, FollowSymlinks, MetadataExt, OpenOptionsFollowExt};
use cap_std::fs::{Dir, DirBuilder, OpenOptions};
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsStr;
use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};

/// Resolve existing directory aliases before interpreting each subsequent `..`.
/// Missing directories stay virtual until the caller publishes its output.
pub(crate) fn resolve_output_directory(directory: &Path) -> std::io::Result<PathBuf> {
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

pub(super) async fn select(
    target: &Path,
    embedded: Vec<String>,
    overrides: &BTreeSet<String>,
    overwrite: bool,
) -> Result<BTreeSet<String>> {
    let mut paths: BTreeSet<_> = embedded
        .into_iter()
        .chain(overrides.iter().cloned())
        .collect();
    if overrides.is_empty() {
        return Ok(paths);
    }
    let directories: BTreeSet<_> = paths
        .iter()
        .flat_map(|path| path.match_indices('/').map(|(i, _)| &path[..i]))
        .collect();
    if let Some(name) = directories.iter().find(|name| paths.contains(**name)) {
        bail!(
            "export needs both a file and a directory at {}",
            escape_controls(name)
        );
    }
    // Byte-distinct Unicode spellings can alias even without an ASCII case difference.
    // For ordinary ASCII inventories only the groups with alternative spellings need I/O.
    let mut groups = BTreeMap::new();
    let ascii = paths.iter().all(|path| path.is_ascii());
    for path in paths
        .iter()
        .map(String::as_str)
        .chain(directories.iter().copied())
    {
        let group = if ascii {
            path.to_ascii_lowercase()
        } else {
            String::new()
        };
        groups.entry(group).or_insert_with(Vec::new).push(path);
    }
    let candidates: Vec<_> = groups
        .into_values()
        .filter(|group| group.len() > 1 && group.iter().any(|name| paths.contains(*name)))
        .flatten()
        .collect();
    if candidates.is_empty() {
        return Ok(paths);
    }
    tokio::fs::create_dir_all(target).await?;
    let root = tokio::fs::canonicalize(target).await?;
    let root_dir = Dir::open_ambient_dir(&root, cap_std::ambient_authority())?;
    let mut shadowed = Vec::new();
    // A single export may span mounts or per-directory case-sensitivity settings.
    let mut parents = BTreeMap::new();
    for path in candidates {
        let logical = Path::new(path);
        // Newly created descendants inherit name lookup from the nearest existing directory.
        // Probe there without creating any of the real export's missing subdirectories.
        for ancestor in logical.ancestors().skip(1) {
            let parent = match open_asset_directory(&root_dir, ancestor) {
                Ok(parent) => parent,
                Err(e)
                    if e.downcast_ref::<std::io::Error>()
                        .is_some_and(|io| io.kind() == ErrorKind::NotFound) =>
                {
                    continue;
                }
                Err(e) => {
                    return Err(e).with_context(|| {
                        format!(
                            "checking export directory {}",
                            escape_controls(&ancestor.display().to_string())
                        )
                    });
                }
            };
            let meta = parent.dir_metadata()?;
            let (_, names) = parents
                .entry((meta.dev(), meta.ino()))
                .or_insert_with(|| (ancestor, Vec::new()));
            names.push((path, logical.strip_prefix(ancestor)?));
            break;
        }
    }
    for (identity, (relative_parent, mut names)) in parents {
        if names.len() < 2 {
            continue;
        }
        // A Unicode name elsewhere in the tree need not trigger probes for unrelated siblings.
        let mut ascii_names = BTreeSet::new();
        if names.iter().all(|(path, _)| {
            let leaf = path.rsplit('/').next().unwrap_or(path);
            leaf.is_ascii() && ascii_names.insert(leaf.to_ascii_lowercase())
        }) {
            continue;
        }
        let parent = open_asset_directory(&root_dir, relative_parent)?;
        let meta = parent.dir_metadata()?;
        anyhow::ensure!(
            (meta.dev(), meta.ino()) == identity,
            "export directory changed during name checks"
        );
        names.sort_by_key(|(path, _)| !overrides.contains(*path));
        let temp = format!(".shine-export-names-{}", uuid::Uuid::new_v4());
        let builder = &mut DirBuilder::new();
        #[cfg(unix)]
        cap_std::fs::DirBuilderExt::mode(builder, 0o700);
        if let Err(error) = parent.create_dir_with(&temp, builder) {
            // Non-force exports can skip existing files even in a read-only directory.
            if !overwrite
                && matches!(
                    error.kind(),
                    ErrorKind::PermissionDenied | ErrorKind::ReadOnlyFilesystem
                )
                && can_skip_existing(&parent, &names, overrides, &directories)?
            {
                continue;
            }
            return Err(error).with_context(|| {
                format!(
                    "checking export names in {}",
                    escape_controls(&root.join(relative_parent).display().to_string())
                )
            });
        }
        let probe = parent.open_dir_nofollow(&temp).inspect_err(|_| {
            let _ = parent.remove_dir(&temp);
        })?;
        let mut markers = BTreeMap::new();
        let result = select_names(
            &probe,
            &names,
            overrides,
            &directories,
            &mut shadowed,
            &mut markers,
        );
        for name in markers.into_values() {
            probe.remove_file(name)?;
        }
        probe.remove_open_dir()?;
        result?;
    }
    for path in shadowed {
        paths.remove(&path);
    }
    Ok(paths)
}

// A read-only directory can still satisfy a non-force export. Prove that
// competing files within each source layer denote distinct directory entries.
fn can_skip_existing(
    parent: &Dir,
    names: &[(&str, &Path)],
    overrides: &BTreeSet<String>,
    directories: &BTreeSet<&str>,
) -> Result<bool> {
    let mut layers = [Vec::new(), Vec::new()];
    for &(path, suffix) in names {
        let meta = match parent.symlink_metadata(suffix) {
            Ok(meta) => meta,
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(false),
            Err(e) => return Err(e.into()),
        };
        if directories.contains(path) {
            if !meta.is_dir() {
                return Ok(false);
            }
        } else if meta.is_file() {
            layers[usize::from(overrides.contains(path))].push(suffix);
        } else {
            return Ok(false);
        }
    }
    if layers.iter().all(|names| names.len() < 2) {
        return Ok(true);
    }
    let entries = parent
        .entries()?
        .map(|entry| entry.map(|e| e.file_name()))
        .collect::<std::io::Result<BTreeSet<_>>>()?;
    for layer in layers {
        let mut seen = BTreeSet::new();
        if layer.len() < 2
            || layer
                .iter()
                .all(|path| entries.contains(path.as_os_str()) && seen.insert(*path))
        {
            continue;
        }
        // User-owned files can already have a different spelling on disk.
        // Distinct identities still prove the requested entries are independent.
        let mut identities = BTreeSet::new();
        for path in layer {
            #[cfg(unix)]
            let meta = parent.symlink_metadata(path)?;
            #[cfg(not(unix))]
            let meta = parent
                .open_with(
                    path,
                    OpenOptions::new().read(true).follow(FollowSymlinks::No),
                )?
                .metadata()?;
            if !identities.insert((meta.dev(), meta.ino())) {
                return Ok(false);
            }
        }
    }
    Ok(true)
}

fn select_names<'a>(
    probe: &Dir,
    names: &[(&str, &'a Path)],
    overrides: &BTreeSet<String>,
    directories: &BTreeSet<&str>,
    shadowed: &mut Vec<String>,
    markers: &mut BTreeMap<u64, &'a OsStr>,
) -> Result<()> {
    let mut winners = BTreeMap::new();
    let mut options = OpenOptions::new();
    options
        .read(true)
        .write(true)
        .create(true)
        .follow(FollowSymlinks::No);
    for &(path, suffix) in names {
        // Equivalent native spellings open the same empty marker. Comparing each component also
        // distinguishes differently nested paths without staging a replica of the output tree.
        let mut key = Vec::new();
        for name in suffix.iter() {
            let marker = probe.open_with(name, &options)?;
            let id = marker.metadata()?.ino();
            markers.entry(id).or_insert(name);
            key.push(id);
        }
        match winners.entry(key) {
            std::collections::btree_map::Entry::Vacant(entry) => {
                entry.insert(path);
            }
            std::collections::btree_map::Entry::Occupied(entry) => {
                let winner = *entry.get();
                if directories.contains(path) || directories.contains(winner) {
                    if directories.contains(path) && directories.contains(winner) {
                        continue;
                    }
                    bail!(
                        "export file and directory resolve to the same destination: {} and {}",
                        escape_controls(winner),
                        escape_controls(path)
                    );
                }
                if overrides.contains(path) || !overrides.contains(winner) {
                    bail!(
                        "export names resolve to the same destination: {} and {}",
                        escape_controls(winner),
                        escape_controls(path)
                    );
                }
                shadowed.push(path.to_owned());
            }
        }
    }
    Ok(())
}
