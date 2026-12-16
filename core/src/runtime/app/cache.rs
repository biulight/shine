//! Shared boundaries for App installation and cache cleanup.
use super::*;
use crate::runtime::FileKind;
use crate::runtime::file_claims::{
    AppPathClaims, ForeignFileClaims, claim_key, directory_identity,
};

pub(in crate::runtime) struct CacheClaims {
    pub retained: BTreeSet<PathBuf>,
    pub own: AppPathClaims,
    pub foreign: ForeignFileClaims,
}

impl CacheClaims {
    pub async fn conflict(
        &self,
        host: &impl FileSystemObservationHost,
        files: &[PathBuf],
        purge_root: Option<&Path>,
    ) -> Result<Option<&'static str>> {
        if self.own.cache_overlap(host, files, purge_root).await? {
            return Ok(Some("app_cache_ownership_conflict"));
        }
        self.foreign.cache_conflict(host, files, purge_root).await
    }
}

impl<H: FileSystemObservationHost> CoreRuntime<H> {
    async fn directory_key(&self, dir: &Path) -> Result<PathBuf> {
        Ok(crate::install::manifest::claim_key(
            &directory_identity(self.host(), dir).await?,
        ))
    }

    pub(in crate::runtime) async fn inside_internal_cache(&self, path: &Path) -> Result<bool> {
        // External sources are never purged. A separate internal cache can still
        // be selected again by a project using the same installation state.
        let root = if self.context().is_external_presets {
            self.context().shine_dir.join("presets")
        } else {
            self.context().presets_dir.clone()
        };
        let key = claim_key(self.host(), path).await?;
        for domain in ["app", "shell"] {
            let tree = root.join(domain);
            if crate::install::manifest::claim_key(path)
                .starts_with(crate::install::manifest::claim_key(&tree))
                || key.starts_with(claim_key(self.host(), &tree).await?)
                || key.starts_with(self.directory_key(&tree).await?)
            {
                return Ok(true);
            }
        }
        Ok(false)
    }

    pub(in crate::runtime) async fn overlaps_overlay(&self, path: &Path) -> Result<bool> {
        let Some(overlay) = &self.context().overlay_dir else {
            return Ok(false);
        };
        self.overlaps_source(path, overlay).await
    }

    pub(in crate::runtime) async fn overlaps_preset_source(&self, path: &Path) -> Result<bool> {
        if self.context().is_external_presets
            && self
                .overlaps_source(path, &self.context().presets_dir)
                .await?
        {
            return Ok(true);
        }
        self.overlaps_overlay(path).await
    }

    async fn overlaps_source(&self, path: &Path, source: &Path) -> Result<bool> {
        if source.starts_with(path) || path.starts_with(source) {
            return Ok(true);
        }
        let dir = self.directory_key(path).await?;
        let source = self.directory_key(source).await?;
        Ok(source.starts_with(&dir) || dir.starts_with(&source))
    }

    pub(in crate::runtime) async fn app_cache_cleanup_scopes(
        &self,
        target: &str,
        purge: bool,
        claims: &CacheClaims,
    ) -> Result<Vec<(String, Option<&'static str>)>> {
        let mut pending = vec![target.to_owned()];
        let mut scopes = Vec::new();
        while let Some(target) = pending.pop() {
            let root = self.context().presets_dir.join(&target);
            // Match exact scopes. Retaining the global root still checks its children.
            let mut reason = if claims.retained.contains(&root) {
                Some("app_cache_retained_for_uninstall")
            } else {
                self.overlaps_overlay(&root)
                    .await?
                    .then_some("app_cache_retained_for_overlay")
            };
            if reason.is_none() {
                let conflict = if purge {
                    claims.conflict(self.host(), &[], Some(&root)).await?
                } else {
                    let prefix = format!("{target}/");
                    let files = self
                        .presets()
                        .paths()
                        .filter(|p| p.starts_with(&prefix))
                        .map(|p| self.context().presets_dir.join(p))
                        .collect::<Vec<_>>();
                    claims.conflict(self.host(), &files, None).await?
                };
                reason = match conflict {
                    Some("app_cache_ownership_conflict") => Some("app_cache_retained_for_app"),
                    Some("shell_profile_recovery_required") => {
                        Some("app_cache_retained_for_shell_recovery")
                    }
                    Some(crate::runtime::file_claims::SHELL_RESERVED) => {
                        Some("app_cache_retained_for_shell_output")
                    }
                    Some(crate::runtime::file_claims::STATE_RESERVED) => {
                        Some("app_cache_retained_for_state")
                    }
                    Some(_) => Some("app_cache_retained_for_sys"),
                    None => None,
                };
            }
            // A protected global root can still contain unrelated category caches.
            if reason.is_some() && purge && target == "app" {
                let mut children = match self.host().metadata(&root).await {
                    Ok(meta) if meta.kind == FileKind::Directory => self
                        .host()
                        .read_dir(&root)
                        .await
                        .map_err(|e| e.into_anyhow("listing App caches"))?,
                    Ok(_) => Vec::new(),
                    Err(e) if e.is_not_found() => Vec::new(),
                    Err(e) => return Err(e.into_anyhow("inspecting App cache")),
                };
                children.sort();
                for child in children.into_iter().rev() {
                    if let Some(name) = child.file_name().and_then(|n| n.to_str())
                        && self
                            .host()
                            .metadata(&child)
                            .await
                            .map_err(|e| e.into_anyhow("inspecting App cache category"))?
                            .kind
                            == FileKind::Directory
                    {
                        pending.push(format!("app/{name}"));
                    }
                }
            }
            scopes.push((target, reason));
        }
        Ok(scopes)
    }
}
