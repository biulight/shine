//! Shared persistence helpers and native path resolution for CLI exports.

use std::path::{Component, Path, PathBuf};

pub use shine_core::persist::*;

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

pub(crate) fn resolved_output_path(output: &Path) -> std::io::Result<PathBuf> {
    let parent = output
        .parent()
        .ok_or_else(|| std::io::Error::other("output has no parent"))?;
    let name = output
        .file_name()
        .ok_or_else(|| std::io::Error::other("output has no filename"))?;
    Ok(resolve_output_directory(parent)?.join(name))
}
