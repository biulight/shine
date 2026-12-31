//! One-time schema 3 conversion. Never move a live script out of the way.
use super::*;
use crate::digest::sha256_hex;
use crate::plan::{FilesystemAccessV1, PlanApprovalV1};
use crate::runtime::{FileSystemObservationHost, SysInitPlanRequest};

#[derive(Default)]
pub(in crate::runtime) struct LegacyProfile {
    pub inputs: Vec<PathBuf>,
    pub backups: Vec<(PathBuf, Vec<u8>)>,
    pub cleanup: Vec<(PathBuf, Vec<u8>)>,
}

impl<H: FileSystemObservationHost> CoreRuntime<H> {
    pub async fn owns_sys_integration(&self, os: &str) -> Result<bool> {
        anyhow::ensure!(PROFILE_OSES.contains(&os), "unknown Sys platform");
        let owner = self.recorded_profile_owner(os).await?;
        if os == "macos"
            && let Some(writer) = self.recorded_profile_owner(LOGIN_OWNER).await?
        {
            anyhow::ensure!(
                Some(writer) == owner,
                "Conflicting Sys login and account owners. Preserve both records and inspect the startup files before migration."
            );
        }
        if let Some(owner) = owner {
            return Ok(owner == self.account_config_identity().await?);
        }
        for phase in SysProfilePhase::for_os(os) {
            let active = phase_path(&self.context().home_dir, os, phase);
            anyhow::ensure!(
                reconcile::read_optional_profile(self.host(), &active)
                    .await?
                    .is_none(),
                "Unowned Sys script at {active:?}; inspect ownership before migrating"
            );
        }
        anyhow::ensure!(
            !self.has_sys_loaders(os, false).await?,
            "Sys startup entries have no owner. Inspect startup files before migrating."
        );
        Ok(false)
    }

    pub(in crate::runtime) async fn legacy_profile(&self, os: &str) -> Result<LegacyProfile> {
        anyhow::ensure!(
            self.owns_sys_integration(os).await?,
            "Account owner changed; retry migration"
        );
        let mut result = LegacyProfile::default();
        let ext = if os == "windows" { "ps1" } else { "sh" };
        for phase in SysProfilePhase::for_os(os) {
            let path = phase_path(&self.context().home_dir, os, phase);
            let base = path.with_extension(format!("base.{ext}"));
            let original = reconcile::read_optional_profile(self.host(), &path).await?;
            let baseline = reconcile::read_optional_profile(self.host(), &base).await?;
            result.inputs.push(base.clone());
            if let Some(bytes) = original
                && !baseline.as_ref().is_some_and(|b| eol_eq(b, &bytes))
            {
                let digest = sha256_hex(&bytes);
                for index in 0.. {
                    let backup = path.with_extension(format!("{ext}.bak.{digest}.{index}"));
                    result.inputs.push(backup.clone());
                    match reconcile::read_optional_profile(self.host(), &backup).await? {
                        Some(contents) if contents != bytes => continue,
                        _ => {
                            result.backups.push((backup, bytes));
                            break;
                        }
                    }
                }
            }
            if let Some(bytes) = baseline {
                result.cleanup.push((base, bytes));
            }
        }
        if os == "macos" {
            let path = self.sys_profile_owner_path(LOGIN_OWNER);
            result.inputs.push(path.clone());
            if let Some(bytes) = reconcile::read_optional_profile(self.host(), &path).await? {
                result.cleanup.push((path, bytes));
            }
        }
        let claims = ProfileClaims::recorded(self, &self.inspect_sys_run_manifest().await?).await?;
        if let Some(reason) = claims.conflict(self.host(), &result.inputs).await? {
            bail!("Cannot migrate Sys files: {reason}")
        }
        Ok(result)
    }
}

impl<H: FileSystemHost + ProcessHost> CoreRuntime<H> {
    pub(super) async fn migrate_profile(
        &self,
        refresh: PreparedProfileRefresh<'_>,
        approval: &PlanApprovalV1,
        request: &SysInitPlanRequest,
        observer: &mut impl crate::runtime::RuntimeObserver,
    ) -> Result<SysItemOutcome> {
        let os = refresh.os_id;
        let mut legacy = self.legacy_profile(os).await?;
        approval.validate(&self.plan_sys_init(request.clone()).await?)?;
        let verify_permission = |path: &Path, access| -> Result<()> {
            anyhow::ensure!(
                approval
                    .approved_permissions
                    .contains(&crate::plan::PermissionV1::Filesystem {
                        access,
                        path: crate::runtime::review_path::review_path(self.context(), path)
                    }),
                "Unapproved migration destination {path:?}"
            );
            Ok(())
        };
        // On retry, a published script already equal to the composed target is not a customization.
        for (path, bytes) in &legacy.backups {
            let phase = refresh
                .phases
                .iter()
                .find(|p| {
                    path.to_string_lossy()
                        .starts_with(&format!("{}.bak.", p.active.display()))
                })
                .context("unknown migration phase")?;
            anyhow::ensure!(
                phase.previous.0.as_ref() == Some(bytes),
                "Sys migration inputs changed"
            );
            if phase.desired.as_ref() == Some(bytes) {
                continue;
            }
            verify_permission(path, FilesystemAccessV1::Write)?;
            if reconcile::read_optional_profile(self.host(), path)
                .await?
                .is_none()
            {
                self.check_mirror_paths(std::slice::from_ref(path)).await?;
                #[cfg(windows)]
                self.io()
                    .write_profile_like(path, bytes, &phase.active)
                    .await
                    .map_err(|e| e.into_anyhow("saving private profile backup"))?;
                #[cfg(not(windows))]
                self.host()
                    .create_rendered_file(&self.context().shine_dir, path, bytes, Some(0o600))
                    .await?;
            }
            anyhow::ensure!(
                reconcile::read_optional_profile(self.host(), path)
                    .await?
                    .as_ref()
                    == Some(bytes),
                "Sys backup verification failed at {path:?}"
            );
            observer.emit(crate::runtime::RuntimeEvent::Progress {
                code: "sys_profile_backup_verified",
                target: path.display().to_string(),
            });
        }
        let mut updated = self.publish_scripts(os, &refresh.phases).await?;
        updated |= files::publish_startup_changes(&self.io(), refresh.changes).await?;
        for p in &refresh.phases {
            if p.desired.is_none() {
                updated |= p.publish(&self.io()).await?;
            }
            let live = reconcile::read_optional_profile(self.host(), &p.active).await?;
            anyhow::ensure!(
                match (&live, &p.desired) {
                    (Some(a), Some(b)) => eol_eq(a, b),
                    (None, None) => true,
                    _ => false,
                },
                "Sys delivery changed, retry migration"
            );
        }
        let login = if os != "macos" {
            LoginProfile::Inactive
        } else if refresh
            .phases
            .iter()
            .any(|p| p.phase == SysProfilePhase::Login && p.desired.is_some())
        {
            LoginProfile::Install
        } else {
            LoginProfile::Detach
        };
        anyhow::ensure!(
            planned_sys_profile_block_changes(
                self.host(),
                &self.context().home_dir,
                self.context().shell,
                os,
                login,
                interactive_phases(&refresh.phases)
            )
            .await?
            .is_empty(),
            "Sys startup verification failed"
        );
        for (path, bytes) in legacy.cleanup.drain(..) {
            verify_permission(&path, FilesystemAccessV1::Remove)?;
            anyhow::ensure!(
                reconcile::read_optional_profile(self.host(), &path).await? == Some(bytes),
                "Legacy file changed: {path:?}"
            );
            if path == self.sys_profile_owner_path(LOGIN_OWNER) {
                self.remove_profile_owner(LOGIN_OWNER).await?;
            } else {
                self.io()
                    .remove_file(&path)
                    .await
                    .map_err(|e| e.into_anyhow("removing legacy baseline"))?;
            }
        }
        if refresh.phases.iter().all(|p| p.desired.is_none()) {
            self.verify_detached(os).await?;
            self.remove_profile_owner(os).await?;
        }
        Ok(SysItemOutcome {
            item_id: "profile".into(),
            label: "Shell integration".into(),
            status: if updated {
                SysItemStatus::Updated
            } else {
                SysItemStatus::Skipped
            },
            detail: "Migrated Sys Shell integration".into(),
            logs: vec![],
        })
    }
}
