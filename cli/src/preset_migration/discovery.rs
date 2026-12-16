//! Read-only source discovery and named migration inputs.
use super::*;
use crate::config::PresetRoot;

pub(super) struct MigrationInputs {
    pub(super) snapshot: PresetSnapshot,
    pub(super) scope: String,
    pub(super) selected: Option<BTreeSet<String>>,
    pub(super) shine_dir: PathBuf,
    pub(super) managed_overlay: Option<PathBuf>,
}

pub(super) async fn migration_inputs(path: Option<&Path>) -> Result<MigrationInputs> {
    discover(InputUse::Migration(path)).await
}

pub(super) async fn compatibility_inputs() -> Result<MigrationInputs> {
    discover(InputUse::Compatibility).await
}

enum InputUse<'a> {
    Migration(Option<&'a Path>),
    Compatibility,
}

async fn discover(purpose: InputUse<'_>) -> Result<MigrationInputs> {
    let mut runtime = discover_migration_paths()
        .await
        .context("resolving active Preset paths")?;
    let mirror = runtime.shine_dir.join("overlay");
    let managed = match tokio::fs::symlink_metadata(&mirror).await {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => return Err(error).context("inspecting managed overlay"),
        Ok(_) => Some(canonical_source_root(mirror).await?),
    };
    if let InputUse::Migration(Some(path)) = purpose {
        let (snapshot, category) =
            shine_core::runtime::capture_preset_migration_path(&RealHost, path).await?;
        let scope = category
            .clone()
            .unwrap_or_else(|| "explicit-repository".to_string());
        let selected = category.map(|name| BTreeSet::from([name]));
        return Ok(MigrationInputs {
            snapshot,
            scope,
            selected,
            shine_dir: runtime.shine_dir,
            managed_overlay: managed,
        });
    }

    // Compare edit origins and the globally owned checkout in the same path namespace,
    // including when a previous managed checkout is no longer linked.
    if managed.is_some() {
        if runtime.preset_root.is_external() {
            runtime.presets_dir = canonical_source_root(runtime.presets_dir).await?;
        }
        if let Some(dir) = runtime.presets_overlay_dir {
            runtime.presets_overlay_dir = Some(canonical_source_root(dir).await?);
        }
    }
    let source = if runtime.preset_root.is_external() {
        PresetSnapshotSource::External(runtime.presets_dir)
    } else {
        PresetSnapshotSource::Embedded(core_runtime::embedded_preset_files())
    };
    let missing = if runtime.preset_root == PresetRoot::StateDefault {
        MissingPresetRoots::AllowBaseOnly
    } else {
        MissingPresetRoots::Reject
    };
    // Keep the same missing-root and detached mirror ownership rules.
    // Only metadata migration needs the full repository outside category trees.
    let request = PresetSnapshotRequest {
        source,
        overlay_root: runtime.presets_overlay_dir,
    };
    let snapshot = match purpose {
        InputUse::Compatibility => {
            shine_core::runtime::capture_lifecycle_preset_snapshot(request, missing).await?
        }
        InputUse::Migration(_) => {
            capture_preset_snapshot_with_policy(&RealHost, request, missing).await?
        }
    };
    Ok(MigrationInputs {
        snapshot,
        scope: "active".to_string(),
        selected: None,
        shine_dir: runtime.shine_dir,
        managed_overlay: managed,
    })
}

pub(crate) async fn canonical_source_root(path: PathBuf) -> Result<PathBuf> {
    match tokio::fs::canonicalize(&path).await {
        Ok(root) => Ok(root),
        // A configured checkout may not have been created yet.
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(path),
        Err(error) => Err(error).with_context(|| {
            format!(
                "resolving Preset source {}",
                crate::output::escape_controls(&path.display().to_string())
            )
        }),
    }
}
