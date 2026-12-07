//! Observation-only discovery and immutable source capture.

use super::super::path_text::is_git_metadata_entry;
use super::{CategoryPath, PresetDiagnostic, PresetSourceScope, error};
use crate::runtime::{
    FileKind, FileSystemObservationHost, PresetSnapshot, PresetSourceKind, PresetTreeHost,
};
use anyhow::Context;
use std::path::{Path, PathBuf};

pub(in crate::runtime) async fn load_preset_source_scope(
    host: &impl PresetTreeHost,
    cwd: &Path,
    path: &Path,
) -> Result<PresetSourceScope, PresetDiagnostic> {
    let display_path = absolute_path(cwd, path);
    let canonical = host
        .canonicalize(&display_path)
        .await
        .map_err(|error_value| {
            error(
                "invalid_input",
                format!(
                    "cannot resolve preset path {}: {:#}",
                    display_path.display(),
                    error_value.into_anyhow("canonicalizing preset path")
                ),
                &display_path,
            )
        })?;
    let categories = discover_categories(host, &canonical).await?;
    if categories.is_empty() {
        return Err(error(
            "invalid_input",
            "no preset categories found directly under app/, shell/, or sys/",
            &canonical,
        ));
    }
    let repository_root = common_repository_root(&categories);
    let capture_root = match categories.as_slice() {
        [category]
            if canonical == category.root || canonical == category.root.join("shine.toml") =>
        {
            &category.root
        }
        _ => &repository_root,
    };
    let tree = host.read_preset_tree(capture_root).await.map_err(|e| {
        error(
            "read_failed",
            format!("{:#}", e.into_anyhow("reading preset snapshot")),
            capture_root,
        )
    })?;
    let snapshot = external_snapshot(&repository_root, tree.files)?;
    Ok(PresetSourceScope {
        links: tree.links,
        dependency_entries: tree.dependency_entries,
        canonical,
        categories,
        repository_root,
        snapshot,
    })
}

fn external_snapshot(
    repository_root: &Path,
    files: Vec<(PathBuf, Vec<u8>, bool)>,
) -> Result<PresetSnapshot, PresetDiagnostic> {
    let mut builder = PresetSnapshot::builder(PresetSourceKind::External);
    for (path, bytes, executable) in files {
        builder
            .capture_file(
                PresetSourceKind::External,
                repository_root,
                &path,
                bytes,
                executable,
            )
            .map_err(|e| error("invalid_preset_path", e.to_string(), &path))?;
    }
    let snapshot = builder.build();
    snapshot
        .check_tree_paths()
        .map_err(|e| error("invalid_preset_path", e.to_string(), repository_root))?;
    Ok(snapshot)
}

/// Capture the explicitly named repository, category or manifest with repository-relative keys.
pub async fn capture_preset_migration_path(
    host: &impl PresetTreeHost,
    path: &Path,
) -> anyhow::Result<(PresetSnapshot, Option<String>)> {
    let canonical = host
        .canonicalize(path)
        .await
        .map_err(|e| e.into_anyhow("resolving Preset path"))
        .with_context(|| format!("resolving Preset path {path:?}"))?;
    let category = explicit_category(host, &canonical)
        .await
        .map_err(|e| anyhow::anyhow!(e.message))?;
    let (capture_root, repository_root) = if let Some(category) = &category {
        let repository = category
            .root
            .parent()
            .and_then(Path::parent)
            .context("Preset category has no repository root")?;
        (category.root.as_path(), repository)
    } else {
        (canonical.as_path(), canonical.as_path())
    };
    let tree = host
        .read_preset_tree(capture_root)
        .await
        .map_err(|e| e.into_anyhow("capturing preset tree"))?;
    let snapshot =
        external_snapshot(repository_root, tree.files).map_err(|e| anyhow::anyhow!(e.message))?;
    Ok((snapshot, category.map(|c| format!("{}/{}", c.kind, c.name))))
}

async fn explicit_category(
    host: &impl FileSystemObservationHost,
    path: &Path,
) -> Result<Option<CategoryPath>, PresetDiagnostic> {
    let metadata = host.metadata(path).await.map_err(|error_value| {
        error(
            "invalid_input",
            format!(
                "cannot inspect {}: {:#}",
                path.display(),
                error_value.into_anyhow("inspecting preset path")
            ),
            path,
        )
    })?;
    if metadata.kind == FileKind::File {
        if path.file_name().and_then(|name| name.to_str()) != Some("shine.toml") {
            return Err(error(
                "invalid_input",
                "preset manifest input must be named shine.toml",
                path,
            ));
        }
        return Ok(Some(category_from_root(
            path.parent().expect("canonical file parent"),
        )?));
    }
    if metadata.kind != FileKind::Directory {
        return Err(error(
            "invalid_input",
            "preset path must be a directory or shine.toml",
            path,
        ));
    }
    if path
        .parent()
        .and_then(Path::file_name)
        .and_then(|name| name.to_str())
        .is_some_and(is_kind)
    {
        return Ok(Some(category_from_root(path)?));
    }
    Ok(None)
}

async fn discover_categories(
    host: &impl FileSystemObservationHost,
    path: &Path,
) -> Result<Vec<CategoryPath>, PresetDiagnostic> {
    if let Some(category) = explicit_category(host, path).await? {
        return Ok(vec![category]);
    }
    let mut categories = Vec::new();
    for kind in ["app", "shell", "sys"] {
        let kind_root = path.join(kind);
        let Ok(metadata) = host.metadata(&kind_root).await else {
            continue;
        };
        if metadata.kind != FileKind::Directory {
            continue;
        }
        let entries = host.read_dir(&kind_root).await.map_err(|error_value| {
            error(
                "read_failed",
                format!(
                    "cannot read {}: {:#}",
                    kind_root.display(),
                    error_value.into_anyhow("reading preset category directory")
                ),
                &kind_root,
            )
        })?;
        for entry in entries {
            if excluded_category(&entry) {
                continue;
            }
            let entry_metadata = host.metadata(&entry).await.map_err(|error_value| {
                error(
                    "read_failed",
                    format!(
                        "{:#}",
                        error_value.into_anyhow("inspecting preset category")
                    ),
                    &entry,
                )
            })?;
            if entry_metadata.kind != FileKind::Directory {
                continue;
            }
            categories.push(CategoryPath {
                kind,
                name: entry
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .to_string(),
                root: host.canonicalize(&entry).await.map_err(|error_value| {
                    error(
                        "read_failed",
                        format!(
                            "{:#}",
                            error_value.into_anyhow("canonicalizing preset category")
                        ),
                        &kind_root,
                    )
                })?,
            });
        }
    }
    categories.sort_by(|left, right| {
        (left.kind, left.name.as_str()).cmp(&(right.kind, right.name.as_str()))
    });
    Ok(categories)
}

fn excluded_category(path: &Path) -> bool {
    is_git_metadata_entry(path) || path.file_name().is_some_and(|name| name == "node_modules")
}

pub(super) fn category_from_root(root: &Path) -> Result<CategoryPath, PresetDiagnostic> {
    if excluded_category(root) {
        return Err(error(
            "invalid_input",
            "the selected category is excluded from the preset source",
            root,
        ));
    }
    let kind = root
        .parent()
        .and_then(Path::file_name)
        .and_then(|name| name.to_str())
        .filter(|kind| is_kind(kind))
        .ok_or_else(|| {
            error(
                "invalid_input",
                "category directory must be app/<name>, shell/<name>, or sys/<name>",
                root,
            )
        })?;
    let name = root
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| !name.is_empty())
        .ok_or_else(|| {
            error(
                "invalid_input",
                "preset category name must be valid UTF-8",
                root,
            )
        })?;
    Ok(CategoryPath {
        kind: match kind {
            "app" => "app",
            "shell" => "shell",
            "sys" => "sys",
            _ => unreachable!(),
        },
        name: name.to_string(),
        root: root.to_path_buf(),
    })
}

fn common_repository_root(categories: &[CategoryPath]) -> PathBuf {
    categories
        .first()
        .and_then(|category| category.root.parent())
        .and_then(Path::parent)
        .unwrap_or_else(|| Path::new("."))
        .to_path_buf()
}

pub(super) fn absolute_path(cwd: &Path, path: &Path) -> PathBuf {
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        cwd.join(path)
    }
}

fn is_kind(value: &str) -> bool {
    matches!(value, "app" | "shell" | "sys")
}
