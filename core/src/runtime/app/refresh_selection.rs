//! Shared refresh selection over captured metadata and the caller's fresh manifest.
//! No IO, approval, or cached observations cross the planning/execution boundary.
use super::*;

pub(in crate::runtime) struct SelectedRefreshFile {
    pub(in crate::runtime) file: AppFile,
    pub(in crate::runtime) destination: PathBuf,
    pub(in crate::runtime) entry: AppEntry,
}

pub(in crate::runtime) fn select_refresh_files(
    category: &AppCategory,
    selector: Option<&Path>,
) -> Result<Vec<AppFile>> {
    let candidates = if let Some(selector) = selector {
        let file = category
            .files
            .iter()
            .find(|file| file.source_rel == selector)
            .with_context(|| {
                format!(
                    "app '{}' file not found: {}",
                    category.name,
                    selector.display()
                )
            })?;
        if file.generator.is_none() {
            bail!(
                "app '{}' file is not generated: {}",
                category.name,
                selector.display()
            );
        }
        vec![file.clone()]
    } else {
        category
            .files
            .iter()
            .filter(|file| file.generator.is_some())
            .cloned()
            .collect::<Vec<_>>()
    };
    if candidates.is_empty() {
        bail!("app '{}' has no generated files", category.name);
    }
    Ok(candidates)
}

pub(super) fn refresh_receipt_matches(
    manifest: &AppManifest,
    latest: &AppEntry,
    destination: &Path,
) -> bool {
    latest.destination == destination
        && manifest.receipt_conflict(latest).is_none()
        && manifest
            .find_by_dest(destination)
            .is_some_and(|owner| owner.matches_source(&latest.source))
}

// Refresh honors saved exceptions. Only install/upgrade can review newly occupied keys.
pub(super) fn retain_personal_keys(strategy: &mut AppInstallStrategy, entry: &AppEntry) {
    if let AppInstallStrategy::JsonMerge { personal_keys, .. } = &entry.install_strategy
        && let AppInstallStrategy::JsonMerge {
            managed_keys,
            personal_keys: retained,
        } = strategy
    {
        retained.clone_from(personal_keys);
        managed_keys.retain(|key| !retained.contains(key));
    }
}

impl<H: FileSystemObservationHost> CoreRuntime<H> {
    pub(in crate::runtime) fn select_installed_refresh_files(
        &self,
        category: &AppCategory,
        candidates: Vec<AppFile>,
        manifest: &AppManifest,
        explicit_file: bool,
    ) -> Result<Vec<SelectedRefreshFile>> {
        let mut selected = Vec::new();
        for mut file in candidates {
            let destination = self.app_destination(category, &file)?;
            let latest = manifest.find_by_source(&file.logical_source(&category.name));
            if explicit_file && latest.is_some_and(|entry| entry.destination != destination) {
                bail!(
                    "cannot refresh {}/{}: the latest installation receipt records a different destination",
                    category.name,
                    file.source_rel.display()
                );
            }
            let Some(entry) = latest
                .filter(|entry| refresh_receipt_matches(manifest, entry, &destination))
                .cloned()
            else {
                if explicit_file {
                    bail!(generated_file_not_installed_message(
                        &category.name,
                        &file.source_rel
                    ));
                }
                continue;
            };
            retain_personal_keys(&mut file.install_strategy, &entry);
            selected.push(SelectedRefreshFile {
                file,
                destination,
                entry,
            });
        }
        if selected.is_empty() {
            bail!(
                "app '{}' has no installed generated files; run `shine install app/{}` first",
                category.name,
                category.name
            );
        }
        Ok(selected)
    }
}
