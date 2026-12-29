//! Shared runtime bootstrap over explicit host capabilities.
//!
//! Frontends provide distribution-owned embedded bytes and resolved settings.
//! External directory discovery and snapshot construction stay reusable and
//! testable by observing the selected host through `PresetTreeHost`.

use super::preset::PresetSnapshotBuilder;
use super::{FileKind, PresetSnapshot, PresetSourceKind, PresetTreeHost};
use anyhow::{Context, Result};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug)]
pub enum PresetSnapshotSource {
    Embedded(Vec<(String, Vec<u8>)>),
    External(PathBuf),
}

/// Inventory and recovery can inspect installed state after sources have been moved.
#[derive(Clone, Copy, Eq, PartialEq)]
pub enum MissingPresetRoots {
    Allow,
    AllowBaseOnly,
    Reject,
}

#[derive(Clone, Debug)]
pub struct PresetSnapshotRequest {
    pub source: PresetSnapshotSource,
    pub overlay_root: Option<PathBuf>,
}

pub fn capture_embedded_preset_snapshot(files: Vec<(String, Vec<u8>)>) -> PresetSnapshot {
    embedded_snapshot_builder(files).build()
}

fn embedded_snapshot_builder(files: Vec<(String, Vec<u8>)>) -> PresetSnapshotBuilder {
    let mut builder = PresetSnapshot::builder(PresetSourceKind::Embedded);
    for (logical, bytes) in files {
        builder = builder.file(logical, bytes);
    }
    builder
}

pub async fn capture_preset_snapshot(
    host: &impl PresetTreeHost,
    request: PresetSnapshotRequest,
) -> Result<PresetSnapshot> {
    capture_preset_snapshot_with_policy(host, request, MissingPresetRoots::Allow).await
}

pub async fn capture_preset_snapshot_with_policy(
    host: &impl PresetTreeHost,
    request: PresetSnapshotRequest,
    missing: MissingPresetRoots,
) -> Result<PresetSnapshot> {
    capture_with_reader(host, request, missing, |root: PathBuf| async move {
        Ok((host.read_preset_tree(&root).await?, Vec::new()))
    })
    .await
}

/// Native runtime capture reads only category content. Authoring and migration
/// continue to use the complete host tree.
pub async fn capture_lifecycle_preset_snapshot(
    request: PresetSnapshotRequest,
    missing: MissingPresetRoots,
) -> Result<PresetSnapshot> {
    capture_with_reader(
        &super::RealHost,
        request,
        missing,
        super::RealHost::read_lifecycle_tree,
    )
    .await
}

type Layer = Result<(super::PresetTree, Vec<String>), super::HostError>;

async fn capture_with_reader<F: Future<Output = Layer>>(
    host: &impl PresetTreeHost,
    request: PresetSnapshotRequest,
    missing: MissingPresetRoots,
    read: impl Fn(PathBuf) -> F,
) -> Result<PresetSnapshot> {
    let mut ancestors = std::collections::BTreeSet::new();
    let mut builder = match request.source {
        PresetSnapshotSource::Embedded(files) => embedded_snapshot_builder(files),
        PresetSnapshotSource::External(root) => {
            let mut builder = PresetSnapshot::builder(PresetSourceKind::External);
            ancestors.extend(
                capture_preset_tree(
                    host,
                    &read,
                    &root,
                    missing != MissingPresetRoots::Reject,
                    PresetSourceKind::External,
                    &mut builder,
                )
                .await?,
            );
            builder
        }
    };
    if let Some(root) = request.overlay_root {
        ancestors.extend(
            capture_preset_tree(
                host,
                &read,
                &root,
                missing == MissingPresetRoots::Allow,
                PresetSourceKind::Overlay,
                &mut builder,
            )
            .await?,
        );
    }
    let snapshot = builder.build();
    snapshot.check_tree_paths_with_ancestors(&ancestors)?;
    Ok(snapshot)
}

// Resolve only the selected root. Links inside the tree remain excluded, and
// origins bind the resolved source so retargeting a link changes development trust.
async fn resolve_preset_root(
    host: &impl PresetTreeHost,
    root: &Path,
    optional: bool,
) -> Result<Option<PathBuf>> {
    match host.metadata(root).await {
        // Preserve existing lexical origins for ordinary directories (for
        // example macOS /var versus /private/var) and their stored receipts.
        Ok(metadata) if metadata.kind == FileKind::Directory => {
            return Ok(Some(root.to_path_buf()));
        }
        Err(error) if optional && error.is_not_found() => return Ok(None),
        Err(error) => return Err(error.into_anyhow("inspecting preset root")),
        Ok(_) => {}
    }
    let resolved = host
        .canonicalize(root)
        .await
        .map_err(|error| error.into_anyhow("resolving preset root"))?;
    let metadata = host
        .metadata(&resolved)
        .await
        .map_err(|error| error.into_anyhow("inspecting resolved preset root"))?;
    anyhow::ensure!(
        metadata.kind == FileKind::Directory,
        "preset root is not a directory"
    );
    Ok(Some(resolved))
}

async fn capture_preset_tree<F: Future<Output = Layer>>(
    host: &impl PresetTreeHost,
    read: &impl Fn(PathBuf) -> F,
    root: &Path,
    optional: bool,
    layer: PresetSourceKind,
    builder: &mut PresetSnapshotBuilder,
) -> Result<Vec<String>> {
    let Some(root) = resolve_preset_root(host, root, optional)
        .await
        .with_context(|| format!("selecting preset root {root:?}"))?
    else {
        return Ok(Vec::new());
    };
    let (tree, ancestors) = read(root.clone())
        .await
        .map_err(|e| e.into_anyhow("capturing preset tree"))?;
    for (path, bytes, executable) in tree.files {
        builder.capture_file(layer, &root, &path, bytes, executable)?;
    }
    Ok(ancestors)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime::{FileSystemHost, InMemoryHost};

    async fn capture_external(
        host: &InMemoryHost,
        base: &str,
        overlay: Option<&str>,
    ) -> Result<PresetSnapshot> {
        capture_preset_snapshot(
            host,
            PresetSnapshotRequest {
                source: PresetSnapshotSource::External(base.into()),
                overlay_root: overlay.map(PathBuf::from),
            },
        )
        .await
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn native_snapshot_paths_must_be_unique_within_each_layer() {
        let host = InMemoryHost::new();
        let base = "/virtual/base";
        let overlay = "/virtual/overlay";
        let key = "app/demo/shine.toml";
        let literal = Path::new(overlay).join(r"app/demo\shine.toml");
        host.put_file(Path::new(base).join(key), b"base".to_vec());
        host.put_file(&literal, b"overlay".to_vec());
        let snapshot = capture_external(&host, base, Some(overlay)).await.unwrap();
        assert_eq!(snapshot.get(key), Some(b"overlay".as_slice()));
        assert_eq!(
            snapshot.origin(key).unwrap().physical_path.as_deref(),
            Some(literal.as_path())
        );
        let nested = Path::new(overlay).join(key);
        host.put_file(&nested, b"other".to_vec());
        for result in [
            capture_external(&host, base, Some(overlay)).await,
            capture_external(&host, overlay, None).await,
        ] {
            let message = result.unwrap_err().to_string();
            for path in [&literal, &nested] {
                assert!(message.contains(&format!("{path:?}")), "{message}");
            }
        }
    }

    #[tokio::test]
    async fn external_and_overlay_discovery_use_the_selected_host() {
        let host = InMemoryHost::new();
        host.put_file("/virtual/base/app/demo/shine.toml", b"base".to_vec());
        host.put_file("/virtual/base/node_modules/ignored.js", b"ignored".to_vec());
        host.put_file("/virtual/overlay/app/demo/shine.toml", b"overlay".to_vec());

        let snapshot = capture_external(&host, "/virtual/base", Some("/virtual/overlay"))
            .await
            .unwrap();

        assert_eq!(
            snapshot.get("app/demo/shine.toml"),
            Some(b"overlay".as_slice())
        );
        assert!(snapshot.get("node_modules/ignored.js").is_none());
        assert_eq!(
            snapshot
                .origin("app/demo/shine.toml")
                .and_then(|origin| origin.physical_path.as_deref()),
            Some(Path::new("/virtual/overlay/app/demo/shine.toml"))
        );
    }
    #[tokio::test]
    async fn git_metadata_changes_do_not_change_external_or_overlay_snapshots() {
        let host = InMemoryHost::new();
        host.put_file("/base/.gitignore", b"ignored".to_vec());
        host.put_file("/overlay/app/demo/.github/config", b"config".to_vec());
        let capture = || capture_external(&host, "/base", Some("/overlay"));
        let before = capture().await.unwrap();
        for path in ["/base/.git/objects/pack/data", "/overlay/app/demo/.GiT"] {
            host.put_file(path, b"git metadata".to_vec());
        }
        let after = capture().await.unwrap();
        assert_eq!(after.get(".gitignore"), Some(b"ignored".as_slice()));
        assert_eq!(
            after.get("app/demo/.github/config"),
            Some(b"config".as_slice())
        );
        assert_eq!(after.digest_v1().unwrap(), before.digest_v1().unwrap());
        assert_eq!(after, before);
        assert!(!host.operations().iter().any(|op| matches!(op,
            crate::runtime::HostOperation::Read(path)
                if path.components().any(|part| part.as_os_str().eq_ignore_ascii_case(".git"))
        )));
    }

    #[tokio::test]
    async fn linked_roots_capture_canonical_sources_but_skip_nested_links() {
        let host = InMemoryHost::new();
        host.put_file("/virtual/base/app/demo/data", b"base".to_vec());
        host.put_file("/virtual/overlay/app/demo/data", b"overlay".to_vec());
        host.put_file("/virtual/outside", b"not captured".to_vec());
        for (target, link) in [
            ("/virtual/base", "/virtual/base-link"),
            ("/virtual/overlay", "/virtual/overlay-link"),
            ("/virtual/outside", "/virtual/base/app/demo/link"),
        ] {
            host.symlink(Path::new(target), Path::new(link))
                .await
                .unwrap();
        }
        let snapshot = capture_external(&host, "/virtual/base-link", Some("/virtual/overlay-link"))
            .await
            .unwrap();
        assert_eq!(snapshot.get("app/demo/data"), Some(b"overlay".as_slice()));
        assert_eq!(
            snapshot.base_bytes("app/demo/data"),
            Some(b"base".as_slice())
        );
        assert!(snapshot.get("app/demo/link").is_none());
        assert_eq!(
            snapshot
                .origin("app/demo/data")
                .unwrap()
                .category_root
                .as_deref(),
            Some(Path::new("/virtual/overlay/app/demo"))
        );
        let direct = capture_external(&host, "/virtual/base", Some("/virtual/overlay"))
            .await
            .unwrap();
        assert_eq!(snapshot, direct);
    }

    #[tokio::test]
    async fn broken_root_link_fails_instead_of_hiding_presets() {
        let host = InMemoryHost::new();
        host.symlink(Path::new("/missing"), Path::new("/virtual/link"))
            .await
            .unwrap();
        let error = capture_external(&host, "/virtual/link", None)
            .await
            .unwrap_err();
        assert!(format!("{error:#}").contains("resolving preset root"));
    }
}
