//! The phase files and startup blocks are shared by configurations using the same home.
use super::*;
use crate::runtime::file_claims::directory_identity;
use crate::runtime::{FileSystemObservationHost, PrivilegedOperationGuard};

pub(in crate::runtime) const PROFILE_OSES: [&str; 4] = ["macos", "ubuntu", "arch", "windows"];

pub(in crate::runtime) const OWNER_SUFFIX: &str = "-sys.owner.json";

impl<H: FileSystemObservationHost> CoreRuntime<H> {
    pub(in crate::runtime) fn sys_profile_owner_path(&self, os: &str) -> PathBuf {
        self.context()
            .home_dir
            .join(".shine/profile")
            .join(format!("{os}{OWNER_SUFFIX}"))
    }

    pub(in crate::runtime) async fn account_config_identity(&self) -> Result<PathBuf> {
        directory_identity(self.host(), &self.context().shine_dir).await
    }

    async fn uses_default_profile_config(&self) -> Result<bool> {
        let default = self.context().home_dir.join(".shine");
        Ok(self.context().shine_dir == default
            || self.account_config_identity().await?
                == directory_identity(self.host(), &default).await?)
    }

    async fn recorded_profile_owner(&self, os: &str) -> Result<Option<PathBuf>> {
        let Some(bytes) =
            reconcile::read_optional_profile(self.host(), &self.sys_profile_owner_path(os)).await?
        else {
            return Ok(None);
        };
        let dir: PathBuf = serde_json::from_slice(&bytes).context("reading Sys profile owner")?;
        anyhow::ensure!(dir.is_absolute(), "invalid Sys profile owner");
        Ok(Some(dir))
    }

    pub(in crate::runtime) async fn recorded_profile_owner_matches(
        &self,
        os: &str,
    ) -> Result<Option<bool>> {
        let Some(dir) = self.recorded_profile_owner(os).await? else {
            return Ok(None);
        };
        Ok(Some(dir == self.account_config_identity().await?))
    }

    /// Finish an interrupted profile transaction before replacing or detaching its loaders.
    pub async fn check_previous_sys_profile_recovery(&self, os: &str) -> Result<()> {
        let Some(dir) = self.recorded_profile_owner(os).await? else {
            return Ok(());
        };
        for journal in [
            crate::runtime::sys_action_executor::SYS_OPERATION_JOURNAL_FILE,
            crate::runtime::shell_action_executor::SHELL_OPERATION_JOURNAL_FILE,
        ] {
            match self.host().metadata(&dir.join(journal)).await {
                Err(e) if e.is_not_found() => (),
                Err(e) => return Err(e.into_anyhow("checking previous profile recovery")),
                Ok(_) => bail!(
                    "pending {journal} in {dir:?}. Complete recovery using that configuration first"
                ),
            }
        }
        Ok(())
    }

    pub(super) async fn recorded_profile_sections(
        &self,
        os: &str,
        phases: impl IntoIterator<Item = SysProfilePhase>,
    ) -> Result<std::collections::BTreeSet<String>> {
        let dir = self.context().home_dir.join(".shine/profile");
        let ext = if os == "windows" { "ps1" } else { "sh" };
        let mut section_ids = std::collections::BTreeSet::new();
        for phase in phases {
            let [active, base, ..] = profile_phase_paths(&dir, os, phase.as_str(), ext);
            for path in [active, base] {
                if let Some(bytes) = reconcile::read_optional_profile(self.host(), &path).await? {
                    section_ids.extend(bytes.split(|c| *c == b'\n').filter_map(|line| {
                        line.strip_prefix(super::compose::SECTION_PREFIX.as_bytes())
                            .map(|id| {
                                String::from_utf8_lossy(id.strip_suffix(b"\r").unwrap_or(id))
                                    .into_owned()
                            })
                    }));
                }
            }
        }
        Ok(section_ids)
    }

    // An inactive script can outlive its loader. During a takeover the incoming
    // configuration's receipts say nothing about the shared script still on disk.
    pub(super) async fn login_sections_may_be_active(&self) -> Result<bool> {
        let sections = self
            .recorded_profile_sections("macos", [SysProfilePhase::Login])
            .await?;
        if sections.is_empty() {
            return Ok(false);
        }
        let manifest = if let Some(owner) = self.recorded_profile_owner("macos").await?
            && owner != self.account_config_identity().await?
        {
            let path = owner.join(crate::runtime::SYS_MANIFEST_FILE);
            let Some(bytes) = reconcile::read_optional_profile(self.host(), &path).await? else {
                // The prior configuration may have disappeared with its receipts.
                return Ok(true);
            };
            crate::runtime::SysRunManifest::parse(&bytes)?
        } else {
            self.inspect_sys_run_manifest().await?
        };
        Ok(manifest.entries.iter().any(|entry| {
            entry.os_id == "macos"
                && !entry.managed
                && entry.profile_enabled
                && sections.contains(&entry.item_id)
        }))
    }

    async fn legacy_profile_available(&self, os: &str) -> Result<bool> {
        let owner = self.sys_profile_owner_path(os);
        // Legacy profiles do not record which configuration wrote them. For
        // implicit writes only, keep the legacy default-configuration check.
        let dir = owner.parent().expect("profile directory");
        let ext = if os == "windows" { "ps1" } else { "sh" };
        if self.uses_default_profile_config().await? {
            let section_ids = self
                .recorded_profile_sections(os, SysProfilePhase::for_os(os))
                .await?;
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
            for phase in SysProfilePhase::for_os(os) {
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
            if os == "macos" && self.has_login_loader().await? {
                return Ok(false);
            }
            for &(relative, _, _) in super::interactive_startup_files(self.context().shell, os) {
                let path = self.context().home_dir.join(relative);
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
        write: ProfileWrite,
    ) -> Result<Option<&'static str>> {
        let owner = self.recorded_profile_owner_matches(os).await?;
        if owner == Some(true) {
            return Ok(None);
        }
        if matches!(write, ProfileWrite::Init { .. }) {
            if owner == Some(false) {
                self.check_previous_sys_profile_recovery(os).await?;
            }
        } else if owner.is_some() || !self.legacy_profile_available(os).await? {
            return Ok(Some("sys_profile_configuration_conflict"));
        }
        owners
            .conflict(self.host(), &[self.sys_profile_owner_path(os)])
            .await
    }
}

impl<H: FileSystemHost> CoreRuntime<H> {
    pub async fn lock_account_sys_profile(&self) -> Result<PrivilegedOperationGuard> {
        self.io()
            .acquire_operation_lock(&self.context().home_dir.join(".shine/sys-profile.lock"))
            .await
    }

    pub(super) async fn claim_sys_profile(&self, os: &str) -> Result<bool> {
        if self.recorded_profile_owner_matches(os).await? == Some(true) {
            return Ok(false);
        }
        self.publish_profile_owner(
            os,
            &serde_json::to_vec(&self.account_config_identity().await?)?,
        )
        .await?;
        Ok(true)
    }
}
