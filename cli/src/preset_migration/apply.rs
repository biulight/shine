//! Post-confirmation source rechecks, private backups and ordered atomic edits.
use super::*;

#[derive(Serialize)]
struct BackupManifest<'a> {
    schema_version: u32,
    files: Vec<BackupEntry<'a>>,
}

#[derive(Serialize)]
struct BackupEntry<'a> {
    logical_path: &'a str,
    source_layer: &'a str,
    original_sha256: String,
    mode: Option<u32>,
}

pub(super) struct ReviewedSources<'a> {
    path: Option<&'a Path>,
    snapshot: &'a PresetSnapshot,
    managed_overlay: Option<&'a Path>,
    categories: BTreeSet<&'a str>,
}

impl<'a> ReviewedSources<'a> {
    pub(super) fn new(
        path: Option<&'a Path>,
        snapshot: &'a PresetSnapshot,
        managed_overlay: Option<&'a Path>,
        edits: &'a [PresetMigrationEdit],
    ) -> Self {
        Self {
            path,
            snapshot,
            managed_overlay,
            categories: edits
                .iter()
                .filter_map(|edit| category_key(&edit.logical_path))
                .collect(),
        }
    }

    fn members<'b>(
        &'b self,
        snapshot: &'b PresetSnapshot,
    ) -> impl Iterator<Item = (&'b String, &'b shine_core::runtime::PresetFile)> {
        snapshot.source_files().filter(|(logical, _)| {
            category_key(logical).is_some_and(|category| self.categories.contains(category))
        })
    }

    async fn recheck(&self) -> Result<PathBuf> {
        let fresh = migration_inputs(self.path)
            .await
            .context("rechecking reviewed Preset sources")?;
        if self.managed_overlay != fresh.managed_overlay.as_deref()
            || !self
                .members(self.snapshot)
                .eq(self.members(&fresh.snapshot))
        {
            bail!("Preset source changed after review");
        }
        Ok(fresh.shine_dir)
    }
}

fn category_key(logical: &str) -> Option<&str> {
    logical
        .match_indices('/')
        .nth(1)
        .map(|(end, _)| &logical[..end])
}

pub(super) async fn create_backup_set(
    shine_dir: &Path,
    edits: &[PresetMigrationEdit],
    sources: &ReviewedSources<'_>,
) -> Result<PathBuf> {
    anyhow::ensure!(
        sources.recheck().await? == shine_dir,
        "Preset runtime changed after review"
    );
    for edit in edits {
        persist::OutputPath::new(shine_dir, &edit.physical_path)?;
    }
    let root = shine_dir
        .join("preset-migration-backups")
        .join(uuid::Uuid::new_v4().to_string());
    let destination = persist::OutputPath::new(shine_dir, &root)?;
    tokio::fs::create_dir_all(
        destination
            .resolved
            .parent()
            .context("missing backup parent")?,
    )
    .await?;
    destination.verify()?;
    let builder = &mut tokio::fs::DirBuilder::new();
    #[cfg(unix)]
    builder.mode(0o700);
    builder.create(&destination.resolved).await?;
    let mut entries = Vec::new();
    for edit in edits {
        let backup = root.join(&edit.logical_path);
        destination.verify()?;
        persist::OutputPath::new(shine_dir, &backup)?
            .write(edit.original.clone(), false, true)
            .await?;
        entries.push(BackupEntry {
            logical_path: &edit.logical_path,
            source_layer: &edit.source_layer,
            original_sha256: sha256(&edit.original),
            mode: file_mode(&edit.physical_path).await?,
        });
    }
    let manifest = toml::to_string_pretty(&BackupManifest {
        schema_version: 1,
        files: entries,
    })?;
    destination.verify()?;
    persist::OutputPath::new(shine_dir, &root.join("manifest.toml"))?
        .write(manifest.into_bytes(), false, true)
        .await?;
    Ok(root)
}

pub(super) async fn apply_edits(
    edits: &[PresetMigrationEdit],
    sources: &ReviewedSources<'_>,
) -> Result<()> {
    let state = sources.recheck().await?;
    write_reviewed_edits(&state, edits).await
}

async fn write_reviewed_edits(state: &Path, edits: &[PresetMigrationEdit]) -> Result<()> {
    for edit in edits {
        let target = persist::OutputPath::new(state, &edit.physical_path)?;
        let current = tokio::fs::read(&edit.physical_path)
            .await
            .with_context(|| {
                format!("reading {} before migration", edit.physical_path.display())
            })?;
        if current != edit.original {
            bail!("Preset source changed after review: {}", edit.logical_path);
        }
        target.verify()?;
        match &edit.candidate {
            Some(candidate) => {
                let path = target.resolved.clone();
                persist::write_checked(&path, candidate.clone(), true, false, move || {
                    target.verify()
                })
                .await?;
            }
            None => tokio::fs::remove_file(&target.resolved).await?,
        }
    }
    Ok(())
}

#[cfg(unix)]
pub(super) async fn file_mode(path: &Path) -> Result<Option<u32>> {
    use std::os::unix::fs::PermissionsExt;
    Ok(Some(tokio::fs::metadata(path).await?.permissions().mode()))
}

#[cfg(not(unix))]
pub(super) async fn file_mode(_path: &Path) -> Result<Option<u32>> {
    Ok(None)
}

#[cfg(test)]
mod tests;
