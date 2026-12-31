//! The phase files and startup blocks are shared by configurations using the same home.
use super::*;
use crate::runtime::file_claims::directory_identity;
use crate::runtime::{FileSystemObservationHost, PrivilegedOperationGuard};

pub(in crate::runtime) const PROFILE_OSES: [&str; 4] = ["macos", "ubuntu", "arch", "windows"];

pub(in crate::runtime) const OWNER_SUFFIX: &str = "-sys.owner.json";
pub(in crate::runtime) const LOGIN_OWNER: &str = "macos-login";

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

    pub(in crate::runtime) async fn check_profile_directories(&self, os: &str) -> Result<()> {
        let dirs = [
            ".shine",
            ".shine/profile",
            "Documents",
            "Documents/PowerShell",
            "Documents/WindowsPowerShell",
        ];
        for name in &dirs[..if os == "windows" { 5 } else { 2 }] {
            let path = self.context().home_dir.join(name);
            match self.host().metadata(&path).await {
                Ok(m) => anyhow::ensure!(
                    m.kind == crate::runtime::FileKind::Directory,
                    "Unsafe Sys profile directory: {path:?}"
                ),
                Err(e) if e.is_not_found() => (),
                Err(e) => return Err(e.into_anyhow("checking Sys profile directories")),
            }
        }
        Ok(())
    }

    pub(super) async fn recorded_profile_owner(&self, os: &str) -> Result<Option<PathBuf>> {
        self.check_profile_directories(os).await?;
        let Some(bytes) =
            reconcile::read_optional_profile(self.host(), &self.sys_profile_owner_path(os)).await?
        else {
            return Ok(None);
        };
        let dir: PathBuf = serde_json::from_slice(&bytes).context("reading Sys profile owner")?;
        anyhow::ensure!(dir.is_absolute(), "invalid Sys profile owner");
        Ok(Some(dir))
    }

    pub async fn owns_sys_profile(&self, os: &str) -> Result<bool> {
        anyhow::ensure!(PROFILE_OSES.contains(&os), "unknown Sys platform");
        Ok(self.recorded_profile_owner_matches(os).await? == Some(true))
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
        let mut section_ids = std::collections::BTreeSet::new();
        for phase in phases {
            let path = phase_path(&self.context().home_dir, os, phase);
            {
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

    pub(super) async fn profile_owner_conflict(
        &self,
        os: &str,
        owners: &ProfileClaims,
        phases: &[PreparedPhase],
        changes: &[PlannedSysProfileBlockChange],
    ) -> Result<Option<&'static str>> {
        match self.recorded_profile_owner_matches(os).await? {
            Some(false) => return Ok(Some("sys_profile_configuration_conflict")),
            Some(true) => self.check_previous_sys_profile_recovery(os).await?,
            None if phases.iter().any(|p| p.previous.0.is_some())
                || changes.iter().any(|c| c.file.previous_owned_hash.is_some())
                || self.has_sys_loaders(os, false).await? =>
            {
                return Ok(Some("sys_profile_owner_missing"));
            }
            None => {}
        }
        owners
            .conflict(self.host(), &[self.sys_profile_owner_path(os)])
            .await
    }
}

impl<H: FileSystemHost> CoreRuntime<H> {
    pub async fn lock_account_sys_profile(&self) -> Result<PrivilegedOperationGuard> {
        self.check_profile_directories("").await?;
        self.io()
            .acquire_operation_lock(&self.context().home_dir.join(".shine/sys-profile.lock"))
            .await
    }

    pub(super) async fn claim_sys_profile(&self, os: &str) -> Result<bool> {
        match self.recorded_profile_owner_matches(os).await? {
            Some(true) => return Ok(false),
            Some(false) => {
                bail!("Sys profile belongs to another runtime. Run shine sys detach there first.")
            }
            None => {}
        }
        self.publish_profile_owner(
            os,
            &serde_json::to_vec(&self.account_config_identity().await?)?,
        )
        .await?;
        Ok(true)
    }
}
