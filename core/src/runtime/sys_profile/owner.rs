//! The phase files and startup blocks are shared by configurations using the same home.
use super::*;
use crate::runtime::{FileSystemObservationHost, PrivilegedOperationGuard};

impl<H: FileSystemObservationHost> CoreRuntime<H> {
    pub(in crate::runtime) fn sys_profile_owner_path(&self, os: &str) -> PathBuf {
        self.context()
            .home_dir
            .join(".shine/profile")
            .join(format!("{os}-sys.owner.json"))
    }

    pub(in crate::runtime) async fn account_config_identity(&self) -> Result<PathBuf> {
        let path = &self.context().shine_dir;
        for parent in path.ancestors() {
            match self.host().canonicalize(parent).await {
                Ok(dir) if parent == path => return Ok(dir),
                Ok(dir) => return Ok(dir.join(path.strip_prefix(parent)?)),
                Err(error) if error.is_not_found() => continue,
                Err(error) => return Err(error.into_anyhow("resolving Sys profile configuration")),
            }
        }
        Ok(path.clone())
    }

    pub(in crate::runtime) async fn recorded_profile_owner_matches(
        &self,
        os: &str,
    ) -> Result<Option<bool>> {
        let Some(bytes) =
            reconcile::read_optional_profile(self.host(), &self.sys_profile_owner_path(os)).await?
        else {
            return Ok(None);
        };
        let recorded: PathBuf =
            serde_json::from_slice(&bytes).context("reading Sys profile owner")?;
        Ok(Some(recorded == self.account_config_identity().await?))
    }

    pub async fn owns_account_sys_loaders(&self, os: &str) -> Result<bool> {
        if !matches!(os, "macos" | "arch" | "ubuntu" | "windows") {
            return Ok(false);
        }
        match self.recorded_profile_owner_matches(os).await? {
            Some(matches) => Ok(matches),
            None if self.context().shine_dir == self.context().home_dir.join(".shine") => {
                self.legacy_profile_available(os).await
            }
            None => Ok(false),
        }
    }

    async fn legacy_profile_available(&self, os: &str) -> Result<bool> {
        let owner = self.sys_profile_owner_path(os);
        // Untagged installations used the default account directory. Never infer a
        // custom configuration's ownership from the mere existence of its receipts.
        let dir = owner.parent().expect("profile directory");
        let ext = if os == "windows" { "ps1" } else { "sh" };
        if self.context().shine_dir == self.context().home_dir.join(".shine") {
            let mut section_ids = std::collections::BTreeSet::new();
            for phase in SYS_PROFILE_PHASES {
                let [active, base, ..] = profile_phase_paths(dir, os, phase.as_str(), ext);
                for path in [active, base] {
                    if let Some(bytes) =
                        reconcile::read_optional_profile(self.host(), &path).await?
                    {
                        section_ids.extend(bytes.split(|c| *c == b'\n').filter_map(|line| {
                            line.strip_prefix(b"# shine sys/").map(|id| {
                                String::from_utf8_lossy(id.strip_suffix(b"\r").unwrap_or(id))
                                    .into_owned()
                            })
                        }));
                    }
                }
            }
            if !section_ids.is_empty() {
                let manifest = self.inspect_sys_run_manifest().await?;
                return Ok(section_ids.iter().all(|id| {
                    manifest
                        .entries
                        .iter()
                        .any(|entry| entry.os_id == os && !entry.managed && entry.item_id == *id)
                }));
            }
        } else {
            for phase in SYS_PROFILE_PHASES {
                for path in profile_phase_paths(dir, os, phase.as_str(), ext) {
                    match self.host().metadata(&path).await {
                        Ok(_) => return Ok(false),
                        Err(error) if error.is_not_found() => {}
                        Err(error) => {
                            return Err(error.into_anyhow("inspecting legacy Sys profile"));
                        }
                    }
                }
            }
            for (path, _, _) in
                super::startup_files(&self.context().home_dir, self.context().shell, os)
            {
                if let Some(bytes) = reconcile::read_optional_profile(self.host(), &path).await?
                    && sys_owned_blocks_hash(std::str::from_utf8(&bytes)?, os, true)?.is_some()
                {
                    return Ok(false);
                }
            }
        }
        Ok(true)
    }

    pub(super) async fn profile_owner_conflict(
        &self,
        os: &str,
        owners: &ProfileClaims,
    ) -> Result<Option<&'static str>> {
        match self.recorded_profile_owner_matches(os).await? {
            Some(true) => Ok(None),
            None if self.legacy_profile_available(os).await? => {
                owners
                    .conflict(self.host(), &[self.sys_profile_owner_path(os)])
                    .await
            }
            _ => Ok(Some("sys_profile_configuration_conflict")),
        }
    }
}

impl<H: FileSystemHost> CoreRuntime<H> {
    pub async fn lock_account_sys_profile(&self) -> Result<PrivilegedOperationGuard> {
        self.host()
            .acquire_operation_lock(&self.context().home_dir.join(".shine/sys-profile.lock"))
            .await
    }

    pub(super) async fn claim_sys_profile(&self, os: &str) -> Result<bool> {
        match self.recorded_profile_owner_matches(os).await? {
            Some(true) => return Ok(false),
            Some(false) => bail!("Sys profile belongs to another configuration"),
            None => anyhow::ensure!(
                self.legacy_profile_available(os).await?,
                "legacy Sys profile needs ownership review"
            ),
        }
        self.host()
            .write_atomic(
                &self.sys_profile_owner_path(os),
                &serde_json::to_vec(&self.account_config_identity().await?)?,
            )
            .await
            .map_err(|error| error.into_anyhow("recording Sys profile owner"))?;
        Ok(true)
    }
}
