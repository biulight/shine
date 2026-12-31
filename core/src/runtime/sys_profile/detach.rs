//! A removal approval binds every startup edit, generated file and the original owner.
use super::*;
use crate::runtime::{FileKind, FileSystemObservationHost, RealHost};

#[derive(PartialEq, Eq)]
pub struct SysDetach {
    os: String,
    owner: PathBuf,
    missing: bool,
    scripts: Vec<PreparedPhase>,
    changes: Vec<PlannedSysProfileBlockChange>,
    identity: Option<same_file::Handle>,
}
impl SysDetach {
    pub fn owner(&self) -> &Path {
        &self.owner
    }
    pub fn missing(&self) -> bool {
        self.missing
    }
    pub fn paths(&self) -> impl Iterator<Item = &Path> {
        self.changes
            .iter()
            .map(|c| c.file.destination.as_path())
            .chain(
                self.scripts
                    .iter()
                    .filter_map(|p| p.effects().map(|(path, _)| path)),
            )
    }
    pub fn startup_after(&self, path: &Path) -> Option<&[u8]> {
        self.changes
            .iter()
            .find(|c| c.file.destination == path)
            .map(|c| c.desired.as_slice())
    }
}

impl CoreRuntime<RealHost> {
    pub async fn review_sys_detach(&self, os: &str) -> Result<Option<SysDetach>> {
        anyhow::ensure!(PROFILE_OSES.contains(&os), "unknown Sys platform");
        let home = &self.context().home_dir;
        let Some(owner) = self.recorded_profile_owner(os).await? else {
            self.verify_detached(os).await?;
            return Ok(None);
        };
        let missing = match self.host().metadata(&owner).await {
            Ok(m) => {
                anyhow::ensure!(
                    m.kind == FileKind::Directory
                        && self.recorded_profile_owner_matches(os).await? == Some(true),
                    "Sys integration belongs to {owner:?}. Run shine sys detach from that runtime."
                );
                false
            }
            Err(e) if e.is_not_found() => {
                let parent = owner.parent().context("invalid Sys owner")?;
                let physical = std::fs::canonicalize(parent)
                    .context("cannot verify the previous runtime parent")?;
                anyhow::ensure!(
                    physical == parent && physical.starts_with(std::fs::canonicalize(home)?),
                    "Cannot confirm removal of a runtime on a different or unavailable volume: {owner:?}"
                );
                true
            }
            Err(e) => return Err(e.into_anyhow("checking previous Sys owner")),
        };
        self.check_previous_sys_profile_recovery(os).await?;
        if os == "macos" {
            anyhow::ensure!(
                self.recorded_profile_owner(LOGIN_OWNER).await?.is_none(),
                "Legacy login evidence remains; run shine state migrate first"
            );
        }
        let changes = planned_sys_profile_block_changes(
            self.host(),
            home,
            self.context().shell,
            os,
            if os == "macos" {
                LoginProfile::Detach
            } else {
                LoginProfile::Inactive
            },
            [false; 2],
        )
        .await?;
        let scripts = prepare_composed_files(
            self.host(),
            home,
            os,
            &ComposedSysProfiles {
                pre: vec![],
                post: vec![],
                login: vec![],
            },
        )
        .await?;
        let plan = SysDetach {
            os: os.into(),
            identity: if missing {
                None
            } else {
                Some(same_file::Handle::from_path(&owner)?)
            },
            owner,
            missing,
            scripts,
            changes,
        };
        let paths = plan
            .paths()
            .map(Path::to_owned)
            .chain([self.sys_profile_owner_path(os)])
            .collect::<Vec<_>>();
        let claims = ProfileClaims::recorded(self, &self.inspect_sys_run_manifest().await?).await?;
        if let Some(reason) = claims.conflict(self.host(), &paths).await? {
            bail!("Cannot detach: {reason}")
        }
        // The owner uses guarded runtime I/O. Ordinary file writes cannot address it.
        self.check_mirror_paths(&paths[..paths.len() - 1]).await?;
        Ok(Some(plan))
    }
    pub async fn detach_sys_approved(&self, plan: SysDetach) -> Result<()> {
        let _locks = if plan.missing {
            None
        } else {
            Some((
                self.acquire_app_lifecycle_operation().await?,
                self.acquire_sys_lifecycle_operation().await?,
            ))
        };
        let _account = self.lock_account_sys_profile().await?;
        self.detach_sys_locked(plan).await
    }

    pub async fn detach_sys_locked(&self, plan: SysDetach) -> Result<()> {
        self.held_locks().verify()?;
        anyhow::ensure!(
            self.held_locks()
                .holds(&self.context().home_dir.join(".shine/sys-profile.lock")),
            "Sys account lock required"
        );
        let os = &plan.os;
        anyhow::ensure!(
            self.review_sys_detach(os).await?.as_ref() == Some(&plan),
            "Sys integration changed during review; retry"
        );
        files::publish_startup_changes(&self.io(), plan.changes).await?;
        for p in plan.scripts {
            p.publish(&self.io()).await?;
        }
        self.verify_detached(os).await?;
        anyhow::ensure!(
            self.recorded_profile_owner(os).await?.as_ref() == Some(&plan.owner),
            "Sys owner changed"
        );
        self.remove_profile_owner(os).await
    }
}
