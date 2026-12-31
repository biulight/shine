use anyhow::{Context, Result, bail};
use std::path::{Path, PathBuf};

use super::file_claims::ProfileClaims;
use super::sys_action_executor::SysReceiptTransitionV1;
use crate::action::{
    ActionIrV1, DeclarativeActionV1, ShellFileIdentityV1, SysProfileBlockFileV1,
    managed_file_rollback_path,
};
use crate::install::{eol_eq, normalize_eol};
use crate::runtime::{
    CoreRuntime, FileSystemHost, LoadedSysPreset, PresetSnapshot, ProcessHost, ShellType,
    SysItemMode, SysItemOutcome, SysItemStatus, SysProfilePhase, SysRunEntry,
};
use crate::trust::TrustCapabilityV1;

mod blocks;
mod compose;
mod files;
#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::runtime) enum ProfileWrite {
    Refresh,
    Bootstrap,
    Toggle,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::runtime) enum LoginProfile {
    Inactive,
    Install,
    Detach,
}

impl LoginProfile {
    pub(in crate::runtime) fn reviews_startup(self) -> bool {
        matches!(self, Self::Install | Self::Detach)
    }
}

mod detach;
mod inspection;
mod migration;
mod owner;
pub use detach::SysDetach;
pub use inspection::SysDifference;
pub(in crate::runtime) use owner::{LOGIN_OWNER, OWNER_SUFFIX, PROFILE_OSES};
mod reconcile;
pub(crate) use blocks::{
    positioned_sys_blocks_hash, restore_sys_owned_blocks, sys_owned_blocks_hash,
    validate_sys_markers,
};
use files::{PreparedPhase, prepare_composed_files};
pub(in crate::runtime) use files::{has_code, phase_path};

pub use blocks::detach_sys_loader;
pub(in crate::runtime) use blocks::trailing_sys_post_start;
use compose::ComposedSysProfiles;

pub(in crate::runtime) use reconcile::validate_profile_input_kind;

#[derive(Clone)]
struct SysProfileRuntimeConfig {
    home_dir: PathBuf,
    presets_dir: PathBuf,
    overlay_dir: Option<PathBuf>,
    is_external_presets: bool,
    external_code_trusted: bool,
    snapshot: PresetSnapshot,
}

impl SysProfileRuntimeConfig {
    fn active_presets_overlay_dir(&self) -> Option<&Path> {
        self.overlay_dir.as_deref()
    }

    fn preset_path(&self, relative: &Path) -> PathBuf {
        let logical = relative.to_string_lossy().replace('\\', "/");
        self.snapshot
            .origin(&logical)
            .and_then(|origin| origin.physical_path.clone())
            .unwrap_or_else(|| self.presets_dir.join(relative))
    }

    fn preset_bytes(&self, relative: &Path) -> Option<Vec<u8>> {
        let logical = relative.to_string_lossy().replace('\\', "/");
        self.snapshot.get(&logical).map(ToOwned::to_owned)
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SysProfileStateRequest {
    pub os_id: String,
    pub item_id: String,
    pub enabled: bool,
    pub dry_run: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SysProfileStateReport {
    pub outcome: Option<SysItemOutcome>,
}

pub(in crate::runtime) fn toggle_item<'a>(
    loaded: &'a LoadedSysPreset,
    request: &crate::runtime::SysProfilePlanRequest,
    recorded: bool,
) -> Result<Option<&'a crate::runtime::SysItem>> {
    if !request.enabled && recorded {
        return Ok(None);
    }
    let item = loaded
        .manifest
        .items
        .iter()
        .find(|item| item.id == request.item_id)
        .with_context(|| {
            format!(
                "unknown sys item `{}` for {}",
                request.item_id, request.os_id
            )
        })?;
    if item.mode != SysItemMode::Init {
        bail!(
            "managed sys item `{}` has no bootstrap shell integration",
            request.item_id
        );
    }
    if item.shell.is_empty() {
        bail!(
            "sys item `{}` declares no shell integration",
            request.item_id
        );
    }
    Ok(Some(item))
}

impl<H> CoreRuntime<H> {
    pub(in crate::runtime) async fn load_toggle_preset(
        &self,
        request: &crate::runtime::SysProfilePlanRequest,
        recorded: bool,
    ) -> Result<LoadedSysPreset> {
        if !request.enabled && recorded {
            return Ok(self
                .load_optional_sys_preset(&request.os_id)?
                .unwrap_or_else(|| LoadedSysPreset {
                    manifest: Default::default(),
                    root: self.context().presets_dir.join("sys").join(&request.os_id),
                }));
        }
        self.load_sys_preset(&request.os_id).await
    }
}

#[derive(Default)]
pub(in crate::runtime) struct ProfileWriteReview {
    pub phase_effects: Vec<(PathBuf, crate::plan::FilesystemAccessV1)>,
    pub startup_changes: Vec<PathBuf>,
    pub conflict: Option<&'static str>,
}

impl<H: crate::runtime::FileSystemObservationHost> CoreRuntime<H> {
    pub(in crate::runtime) async fn login_profile(
        &self,
        os: &str,
        loaded: &LoadedSysPreset,
        enabled: &std::collections::BTreeSet<String>,
    ) -> Result<LoginProfile> {
        if os != "macos" {
            return Ok(LoginProfile::Inactive);
        }
        if loaded.manifest.login_enabled(enabled) {
            return Ok(LoginProfile::Install);
        }
        self.observed_login_profile().await
    }

    async fn observed_login_profile(&self) -> Result<LoginProfile> {
        let path = self.context().home_dir.join(".zprofile");
        match self.host().metadata(&path).await {
            Err(e) if e.is_not_found() => return Ok(LoginProfile::Inactive),
            Err(e) => return Err(e.into_anyhow("observing login profile")),
            Ok(meta) if meta.kind != crate::runtime::FileKind::File => {
                anyhow::ensure!(
                    self.recorded_profile_owner("macos").await?.is_none()
                        && reconcile::read_optional_profile(
                            self.host(),
                            &phase_path(&self.context().home_dir, "macos", SysProfilePhase::Login)
                        )
                        .await?
                        .is_none(),
                    "Cannot verify the Sys login loader. Restore .zprofile as a regular file before retrying."
                );
                return Ok(LoginProfile::Inactive);
            }
            Ok(_) => {}
        }
        let bytes = self
            .host()
            .read(&path)
            .await
            .map_err(|e| e.into_anyhow("reading login profile"))?;
        Ok(if blocks::has_login_marker(&bytes) {
            LoginProfile::Detach
        } else {
            LoginProfile::Inactive
        })
    }

    fn sys_profile_config(&self, external_code_trusted: bool) -> SysProfileRuntimeConfig {
        SysProfileRuntimeConfig {
            home_dir: self.context().home_dir.clone(),
            presets_dir: self.context().presets_dir.clone(),
            overlay_dir: self.context().overlay_dir.clone(),
            is_external_presets: self.context().is_external_presets,
            external_code_trusted,
            snapshot: self.presets().clone(),
        }
    }

    pub(in crate::runtime) fn sys_profile_code_trusted(
        &self,
        os_id: &str,
        loaded: &LoadedSysPreset,
        enabled_items: &std::collections::BTreeSet<String>,
    ) -> Result<bool> {
        for item in loaded
            .manifest
            .items
            .iter()
            .filter(|item| enabled_items.contains(&item.id))
        {
            if !self.sys_capability_trusted(os_id, item, TrustCapabilityV1::SysProfileCode)? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    async fn prepare_profile_phases(
        &self,
        os_id: &str,
        loaded: &LoadedSysPreset,
        enabled: &std::collections::BTreeSet<String>,
        shell: &str,
    ) -> Result<Vec<PreparedPhase>> {
        let config =
            self.sys_profile_config(self.sys_profile_code_trusted(os_id, loaded, enabled)?);
        let templates =
            compose::compose_sys_profiles(&config, os_id, loaded, enabled, shell).await?;
        prepare_composed_files(self.host(), &config.home_dir, os_id, &templates).await
    }

    async fn prepare_profile_update(
        &self,
        os_id: &str,
        loaded: &LoadedSysPreset,
        enabled: &std::collections::BTreeSet<String>,
        shell: &str,
    ) -> Result<(
        Vec<PreparedPhase>,
        Vec<PlannedSysProfileBlockChange>,
        LoginProfile,
    )> {
        self.check_profile_directories(os_id).await?;
        let phases = self
            .prepare_profile_phases(os_id, loaded, enabled, shell)
            .await?;
        let login = if phases
            .iter()
            .any(|p| p.phase == SysProfilePhase::Login && p.desired.is_some())
        {
            LoginProfile::Install
        } else if os_id == "macos" {
            self.observed_login_profile().await?
        } else {
            LoginProfile::Inactive
        };
        if os_id == "macos"
            && login == LoginProfile::Inactive
            && phases.iter().any(|p| p.desired.is_some())
        {
            reconcile::read_optional_profile(
                self.host(),
                &self.context().home_dir.join(".zprofile"),
            )
            .await?;
        }
        let changes = planned_sys_profile_block_changes(
            self.host(),
            &self.context().home_dir,
            self.context().shell,
            os_id,
            login,
            interactive_phases(&phases),
        )
        .await?;
        Ok((phases, changes, login))
    }

    pub(in crate::runtime) async fn refresh_sys_profile_conflict(
        &self,
        os_id: &str,
        loaded: &LoadedSysPreset,
        enabled: &std::collections::BTreeSet<String>,
        shell: &str,
        write: ProfileWrite,
        manifest: &crate::runtime::SysRunManifest,
    ) -> Result<Option<&'static str>> {
        let owners = ProfileClaims::recorded(self, manifest).await?;
        let (phases, changes, _) = self
            .prepare_profile_update(os_id, loaded, enabled, shell)
            .await?;
        self.profile_file_conflict(os_id, &owners, &phases, &changes, write)
            .await
    }

    pub(in crate::runtime) async fn review_profile_write(
        &self,
        os_id: &str,
        loaded: &LoadedSysPreset,
        enabled: &std::collections::BTreeSet<String>,
        shell: &str,
        manifest: &crate::runtime::SysRunManifest,
        write: ProfileWrite,
    ) -> Result<ProfileWriteReview> {
        let owners = ProfileClaims::recorded(self, manifest).await?;
        let (phases, changes, _) = self
            .prepare_profile_update(os_id, loaded, enabled, shell)
            .await?;
        let conflict = self
            .profile_file_conflict(os_id, &owners, &phases, &changes, write)
            .await?;
        let desired = phases.iter().any(|p| p.desired.is_some());
        let owns = self.recorded_profile_owner_matches(os_id).await? == Some(true);
        let owner_effect = (desired != owns).then(|| {
            (
                self.sys_profile_owner_path(os_id),
                if desired {
                    crate::plan::FilesystemAccessV1::Write
                } else {
                    crate::plan::FilesystemAccessV1::Remove
                },
            )
        });
        Ok(ProfileWriteReview {
            phase_effects: phases
                .iter()
                .flat_map(PreparedPhase::effects)
                .map(|(p, access)| (p.to_owned(), access))
                .chain(owner_effect)
                .collect(),
            startup_changes: changes
                .into_iter()
                .map(|change| change.file.destination)
                .collect(),
            conflict,
        })
    }
}

pub(in crate::runtime) struct PreparedProfileRefresh<'a> {
    os_id: &'a str,
    phases: Vec<PreparedPhase>,
    changes: Vec<PlannedSysProfileBlockChange>,
}

fn interactive_phases(phases: &[PreparedPhase]) -> [bool; 2] {
    [SysProfilePhase::Pre, SysProfilePhase::Post].map(|phase| {
        phases
            .iter()
            .any(|p| p.phase == phase && p.desired.is_some())
    })
}

impl<H: FileSystemHost> CoreRuntime<H> {
    async fn publish_scripts(&self, os: &str, phases: &[PreparedPhase]) -> Result<bool> {
        let mut updated = false;
        if phases.iter().any(|p| p.desired.is_some()) {
            updated = self.claim_sys_profile(os).await?;
        }
        for phase in phases.iter().filter(|p| p.desired.is_some()) {
            updated |= phase.publish(&self.io()).await?;
        }
        Ok(updated)
    }

    async fn finish_scripts(&self, os: &str, phases: &[PreparedPhase]) -> Result<bool> {
        let mut updated = false;
        for phase in phases.iter().filter(|p| p.desired.is_none()) {
            updated |= phase.publish(&self.io()).await?;
        }
        if phases.iter().all(|p| p.desired.is_none())
            && self.recorded_profile_owner_matches(os).await? == Some(true)
        {
            self.verify_detached(os).await?;
            self.remove_profile_owner(os).await?;
            updated = true;
        }
        Ok(updated)
    }
    async fn verify_detached(&self, os: &str) -> Result<()> {
        for phase in SysProfilePhase::for_os(os) {
            anyhow::ensure!(
                reconcile::read_optional_profile(
                    self.host(),
                    &phase_path(&self.context().home_dir, os, phase)
                )
                .await?
                .is_none(),
                "Sys script remains"
            );
        }
        anyhow::ensure!(
            planned_sys_profile_block_changes(
                self.host(),
                &self.context().home_dir,
                self.context().shell,
                os,
                if os == "macos" {
                    LoginProfile::Detach
                } else {
                    LoginProfile::Inactive
                },
                [false; 2]
            )
            .await?
            .is_empty(),
            "Sys loaders remain; retry detach"
        );
        Ok(())
    }
}

impl<H: FileSystemHost + ProcessHost> CoreRuntime<H> {
    pub(in crate::runtime) async fn prepare_profile_refresh<'a>(
        &self,
        os_id: &'a str,
        loaded: &LoadedSysPreset,
        enabled_items: &std::collections::BTreeSet<String>,
        sys_shell: &str,
        write: ProfileWrite,
        approved_permissions: &'a crate::plan::PermissionSetV1,
    ) -> Result<PreparedProfileRefresh<'a>> {
        let (phases, changes, _) = self
            .prepare_profile_update(os_id, loaded, enabled_items, sys_shell)
            .await?;
        use crate::plan::FilesystemAccessV1::{Remove, Write};
        let desired = phases.iter().any(|p| p.desired.is_some());
        let owns = self.recorded_profile_owner_matches(os_id).await? == Some(true);
        let owner = self.sys_profile_owner_path(os_id);
        let owner_effect =
            (desired != owns).then_some((owner.as_path(), if desired { Write } else { Remove }));
        for (path, access) in changes
            .iter()
            .map(|c| (c.file.destination.as_path(), Write))
            .chain(phases.iter().filter_map(PreparedPhase::effects))
            .chain(owner_effect)
        {
            anyhow::ensure!(
                approved_permissions.contains(&crate::plan::PermissionV1::Filesystem {
                    access,
                    path: super::review_path::review_path(self.context(), path)
                }),
                "Writing {} was not approved. Review the updated plan and retry.",
                path.display()
            );
        }
        if let Some(reason) = self
            .profile_file_conflict(
                os_id,
                &ProfileClaims::recorded(self, &self.inspect_sys_run_manifest().await?).await?,
                &phases,
                &changes,
                write,
            )
            .await?
        {
            bail!("Sys profile blocked: {reason}");
        }
        Ok(PreparedProfileRefresh {
            os_id,
            phases,
            changes,
        })
    }

    pub(in crate::runtime) async fn publish_profile_refresh(
        &self,
        refresh: PreparedProfileRefresh<'_>,
    ) -> Result<SysItemOutcome> {
        let mut updated = self.publish_scripts(refresh.os_id, &refresh.phases).await?;
        updated |= files::publish_startup_changes(&self.io(), refresh.changes).await?;
        updated |= self.finish_scripts(refresh.os_id, &refresh.phases).await?;
        Ok(SysItemOutcome {
            item_id: "profile".into(),
            label: "Shell integration".into(),
            status: if updated {
                SysItemStatus::Updated
            } else {
                SysItemStatus::Skipped
            },
            detail: if updated { "updated" } else { "current" }.into(),
            logs: vec![],
        })
    }

    pub async fn init_sys_profile_approved(
        &self,
        request: crate::runtime::SysInitPlanRequest,
        approval: &crate::plan::PlanApprovalV1,
    ) -> Result<SysItemOutcome> {
        self.publish_sys_profile_approved(request, approval, &mut crate::runtime::NullObserver)
            .await
    }

    pub(crate) async fn publish_sys_profile_approved(
        &self,
        request: crate::runtime::SysInitPlanRequest,
        approval: &crate::plan::PlanApprovalV1,
        observer: &mut impl crate::runtime::RuntimeObserver,
    ) -> Result<SysItemOutcome> {
        let _file_guard = self.acquire_reviewed_operation(approval).await?;
        let _guard = self.acquire_sys_lifecycle_operation().await?;
        let _account_guard = self.lock_account_sys_profile().await?;
        self.verify_configuration().await?;
        approval.validate(&self.plan_sys_init(request.clone()).await?)?;
        for requirement in self.sys_base_profile_requirements(&request.os_id)? {
            if !self.trust_decision(&requirement).is_trusted() {
                bail!(
                    "external base profile requires trust: {}",
                    requirement.target
                );
            }
        }
        let loaded = self.load_sys_preset(&request.os_id).await?;
        let manifest =
            crate::runtime::sys::load_manifest_with_host(self.host(), &self.context().shine_dir)
                .await?;
        let enabled = self
            .enabled_profile_items(&loaded.manifest, &manifest, &request.os_id, None)
            .await?;
        let shell: &'static str = self.context().shell.into();
        // The shared installer authorizes integrations and composes all phases before writing.
        let refresh = self
            .prepare_profile_refresh(
                &request.os_id,
                &loaded,
                &enabled,
                shell,
                ProfileWrite::Refresh,
                &approval.approved_permissions,
            )
            .await?;
        if request.migrate {
            return self
                .migrate_profile(refresh, approval, &request, observer)
                .await;
        }
        self.publish_profile_refresh(refresh)
        .await
        .context("Sys Shell refresh failed; some profile files may already have changed. Review and rerun shine sys refresh to reconcile")
    }

    pub(in crate::runtime) async fn preflight_composed_sys_profile(
        &self,
        os_id: &str,
        loaded: &LoadedSysPreset,
        enabled_items: &std::collections::BTreeSet<String>,
        sys_shell: &str,
    ) -> Result<()> {
        self.prepare_profile_update(os_id, loaded, enabled_items, sys_shell)
            .await?;
        Ok(())
    }
}

impl<H> CoreRuntime<H>
where
    H: FileSystemHost
        + ProcessHost
        + crate::runtime::PrivilegedFileSystemHost
        + crate::runtime::SplitDnsHost,
{
    pub(crate) async fn set_sys_profile_state_with_approval(
        &self,
        request: crate::runtime::SysProfilePlanRequest,
        plan: &crate::plan::PlanV1,
        approval: &crate::plan::PlanApprovalV1,
    ) -> Result<SysProfileStateReport> {
        let mut manifest =
            super::sys::load_manifest_with_host(self.host(), &self.context().shine_dir).await?;
        manifest.ensure_bootstrap_item_unowned(&request.os_id, &request.item_id)?;
        let recorded = manifest
            .entries
            .iter()
            .any(|e| e.os_id == request.os_id && e.item_id == request.item_id);
        let loaded = self.load_toggle_preset(&request, recorded).await?;
        let item = toggle_item(&loaded, &request, recorded)?;
        if !request.enabled && !recorded {
            let item = item.context("missing unrecorded profile item")?;
            return Ok(SysProfileStateReport {
                outcome: Some(SysItemOutcome {
                    item_id: item.id.clone(),
                    label: item.label.clone(),
                    status: SysItemStatus::Skipped,
                    detail: "no recorded shell integration".into(),
                    logs: Vec::new(),
                }),
            });
        }
        if let Some(item) = item
            && request.enabled
            && !self.sys_item_is_present(item).await?
        {
            bail!(
                "sys item `{}` is not currently detected; run `shine sys bootstrap {}` first",
                request.item_id,
                request.item_id
            );
        }
        let previous_manifest = manifest.clone();
        let existing = manifest.entries.iter_mut().find(|entry| {
            entry.os_id == request.os_id && entry.item_id == request.item_id && !entry.managed
        });
        if let Some(entry) = existing {
            if !request.enabled
                && plan
                    .steps
                    .iter()
                    .any(|step| step.resource.as_deref() == Some("intent-only"))
            {
                let changed = entry.profile_enabled;
                if changed {
                    entry.profile_enabled = false;
                    entry.updated_at = self.context().captured_unix_time.to_string();
                    manifest.save(&self.io(), &self.context().shine_dir).await?;
                }
                return Ok(SysProfileStateReport {
                    outcome: Some(SysItemOutcome {
                        item_id: request.item_id,
                        label: "profile".into(),
                        status: if changed {
                            SysItemStatus::Updated
                        } else {
                            SysItemStatus::Skipped
                        },
                        detail: "Shell integration remains detached".into(),
                        logs: Vec::new(),
                    }),
                });
            }
            entry.profile_enabled = request.enabled;
        } else if let Some(item) = item {
            manifest.upsert(SysRunEntry {
                os_id: request.os_id.clone(),
                item_id: item.id.clone(),
                label: item.label.clone(),
                status: SysItemStatus::AlreadyInstalled,
                detail: "shell integration enabled after live detection".to_string(),
                updated_at: self.context().captured_unix_time.to_string(),
                managed: false,
                profile_enabled: true,
                receipt: None,
            });
        }
        let enabled = self
            .enabled_profile_items(&loaded.manifest, &manifest, &request.os_id, None)
            .await?;
        if enabled.is_empty() {
            for requirement in self.sys_base_profile_requirements(&request.os_id)? {
                anyhow::ensure!(
                    self.trust_decision(&requirement).is_trusted(),
                    "external base profile requires trust: {}",
                    requirement.target
                );
            }
        }
        let shell: &'static str = self.context().shell.into();
        let outcome = self
            .install_composed_sys_profile_transactional(
                &request.os_id,
                &loaded,
                &enabled,
                shell,
                &mut manifest,
                &previous_manifest,
                &request.item_id,
                plan,
                approval,
            )
            .await?;
        Ok(SysProfileStateReport {
            outcome: Some(outcome),
        })
    }

    #[allow(clippy::too_many_arguments)]
    async fn install_composed_sys_profile_transactional(
        &self,
        os_id: &str,
        loaded: &LoadedSysPreset,
        enabled: &std::collections::BTreeSet<String>,
        sys_shell: &str,
        manifest: &mut crate::runtime::SysRunManifest,
        previous_manifest: &crate::runtime::SysRunManifest,
        item_id: &str,
        plan: &crate::plan::PlanV1,
        approval: &crate::plan::PlanApprovalV1,
    ) -> Result<SysItemOutcome> {
        let (phases, changes, _) = self
            .prepare_profile_update(os_id, loaded, enabled, sys_shell)
            .await?;
        if let Some(reason) = self
            .profile_file_conflict(
                os_id,
                &ProfileClaims::recorded(self, previous_manifest).await?,
                &phases,
                &changes,
                ProfileWrite::Toggle,
            )
            .await?
        {
            bail!("Sys profile blocked: {reason}");
        }
        let published = self.publish_scripts(os_id, &phases).await?;
        let previous_entry = previous_manifest
            .entries
            .iter()
            .find(|entry| entry.os_id == os_id && entry.item_id == item_id && !entry.managed)
            .cloned();
        let entry = manifest
            .entries
            .iter_mut()
            .find(|entry| entry.os_id == os_id && entry.item_id == item_id && !entry.managed);
        let receipt_changed = entry.as_deref() != previous_entry.as_ref();
        let updated = published
            || receipt_changed
            || phases.iter().any(|p| p.effects().is_some())
            || !changes.is_empty();
        let desired_entry = entry.map(|entry| {
            if updated {
                entry.updated_at = self.context().captured_unix_time.to_string();
            }
            entry.clone()
        });
        if changes.is_empty() {
            if previous_entry != desired_entry {
                super::sys::save_manifest_with_host(
                    &self.io(),
                    &self.context().shine_dir,
                    manifest,
                )
                .await?;
            }
            let updated = self.finish_scripts(os_id, &phases).await? || updated;
            return Ok(SysItemOutcome {
                item_id: "profile".to_string(),
                label: "profile".to_string(),
                status: if updated {
                    SysItemStatus::Updated
                } else {
                    SysItemStatus::Skipped
                },
                detail: if updated { "updated" } else { "current" }.into(),
                logs: Vec::new(),
            });
        }
        let files = changes
            .iter()
            .map(|change| change.file.clone())
            .collect::<Vec<_>>();
        let desired_contents = changes
            .into_iter()
            .map(|change| Some(change.desired))
            .collect::<Vec<_>>();
        let action = DeclarativeActionV1::reconcile_sys_profile_blocks(
            format!("sys-profile:{os_id}:{item_id}"),
            "sys/profile",
            sys_shell,
            os_id,
            files,
        );
        let execution = self
            .execute_sys_profile_blocks_approved(
                plan,
                approval,
                ActionIrV1::new(
                    format!(
                        "sys-profile:{}:{os_id}:{item_id}",
                        self.context().captured_unix_time
                    ),
                    vec![action],
                ),
                SysReceiptTransitionV1 {
                    previous: previous_entry.map(Box::new),
                    desired: desired_entry.map(Box::new),
                },
                &desired_contents,
            )
            .await?;
        self.check_mirror_paths(&self.pending_sys_file_paths().await?)
            .await?;
        super::sys::save_manifest_with_host(&self.io(), &self.context().shine_dir, manifest)
            .await?;
        self.commit_sys_operation(&execution).await?;
        self.finish_scripts(os_id, &phases).await?;
        Ok(SysItemOutcome {
            item_id: "profile".to_string(),
            label: "profile".to_string(),
            status: SysItemStatus::Updated,
            detail: if updated { "updated" } else { "current" }.into(),
            logs: Vec::new(),
        })
    }
}

#[derive(Clone, PartialEq, Eq)]
struct PlannedSysProfileBlockChange {
    file: SysProfileBlockFileV1,
    previous_bytes: Option<Vec<u8>>,
    desired: Vec<u8>,
}

fn interactive_startup_files(
    shell: ShellType,
    os: &str,
) -> &'static [(&'static str, Option<&'static str>, bool)] {
    match (os, shell) {
        ("macos", _) => &[(".zshrc", None, true)],
        ("ubuntu" | "arch", ShellType::Bash) => {
            &[(".bashrc", Some("bash"), true), (".zshrc", None, false)]
        }
        ("ubuntu" | "arch", ShellType::Zsh) => {
            &[(".zshrc", Some("zsh"), true), (".bashrc", None, false)]
        }
        ("windows", _) => &[
            (
                "Documents/PowerShell/Microsoft.PowerShell_profile.ps1",
                None,
                true,
            ),
            (
                "Documents/WindowsPowerShell/Microsoft.PowerShell_profile.ps1",
                None,
                true,
            ),
        ],
        _ => &[],
    }
}

async fn planned_sys_profile_block_changes(
    host: &impl crate::runtime::FileSystemObservationHost,
    home_dir: &Path,
    shell_type: ShellType,
    os_id: &str,
    login: LoginProfile,
    phases: [bool; 2],
) -> Result<Vec<PlannedSysProfileBlockChange>> {
    let mut changes = Vec::new();
    let login_file =
        login
            .reviews_startup()
            .then_some((".zprofile", None, login == LoginProfile::Install));
    for (relative, shell_name, install) in interactive_startup_files(shell_type, os_id)
        .iter()
        .copied()
        .chain(login_file)
    {
        let destination = home_dir.join(relative);
        if let Some(change) =
            sys_profile_block_change(host, destination, shell_name, install, os_id, phases).await?
        {
            changes.push(change);
        }
    }
    Ok(changes)
}

async fn sys_profile_block_change(
    host: &impl crate::runtime::FileSystemObservationHost,
    destination: PathBuf,
    shell_name: Option<&str>,
    install: bool,
    os_id: &str,
    phases: [bool; 2],
) -> Result<Option<PlannedSysProfileBlockChange>> {
    let (previous_bytes, previous_mode) =
        reconcile::read_profile_with_mode(host, &destination).await?;
    let previous_content = previous_bytes
        .as_deref()
        .map(std::str::from_utf8)
        .transpose()
        .context("Sys profile is not UTF-8")?
        .unwrap_or_default();
    let desired_content = if destination.ends_with(".zprofile") {
        blocks::desired_login_content(previous_content, install)?
    } else {
        let shell_name = shell_name.or_else(|| destination.ends_with(".zshrc").then_some("zsh"));
        if !install || phases == [false; 2] {
            blocks::detach_sys_loader(previous_content, os_id, shell_name)?;
        }
        blocks::desired_phases(
            previous_content,
            os_id,
            shell_name,
            if install { phases } else { [false; 2] },
        )?
    };
    if previous_content == desired_content {
        return Ok(None);
    }
    let mut previous_owned_hash = blocks::sys_owned_blocks_hash(previous_content, os_id, true)?;
    let mut desired_owned_hash = blocks::sys_owned_blocks_hash(&desired_content, os_id, true)?;
    let position_only = previous_owned_hash.is_some() && previous_owned_hash == desired_owned_hash;
    if position_only {
        previous_owned_hash = blocks::positioned_sys_blocks_hash(previous_content, os_id)?;
        desired_owned_hash = blocks::positioned_sys_blocks_hash(&desired_content, os_id)?;
    }
    // Detaching a loader edits an existing user startup file, even if zero bytes remain.
    let desired = desired_content.into_bytes();
    let previous_identity = previous_bytes.as_ref().map(|bytes| ShellFileIdentityV1 {
        content_hash: crate::install::hash_content(bytes),
        unix_mode: previous_mode,
    });
    let desired_identity = ShellFileIdentityV1 {
        content_hash: crate::install::hash_content(&desired),
        unix_mode: previous_mode.or(Some(0o644)),
    };
    Ok(Some(PlannedSysProfileBlockChange {
        file: SysProfileBlockFileV1 {
            rollback: managed_file_rollback_path(&destination),
            destination,
            previous: previous_identity,
            desired: Some(desired_identity),
            ordered_blocks: true,
            position_only,
            previous_owned_hash,
            desired_owned_hash,
        },
        previous_bytes,
        desired,
    }))
}

impl<H: crate::runtime::FileSystemObservationHost> CoreRuntime<H> {
    async fn profile_file_conflict(
        &self,
        os_id: &str,
        owners: &ProfileClaims,
        phases: &[PreparedPhase],
        changes: &[PlannedSysProfileBlockChange],
        write: ProfileWrite,
    ) -> Result<Option<&'static str>> {
        let transactional = write == ProfileWrite::Toggle;
        let mut paths: Vec<_> = phases
            .iter()
            .flat_map(PreparedPhase::effects)
            .map(|(p, _)| p)
            .collect();
        for change in changes {
            paths.push(&change.file.destination);
            if transactional {
                paths.push(&change.file.rollback);
            }
        }
        if let Some(reason) = owners.conflict(self.host(), &paths).await? {
            return Ok(Some(reason));
        }
        if let Some(reason) = self
            .profile_owner_conflict(os_id, owners, phases, changes)
            .await?
        {
            return Ok(Some(reason));
        }
        if transactional {
            for change in changes {
                match self.host().metadata(&change.file.rollback).await {
                    Ok(_) => return Ok(Some("sys_profile_rollback_occupied")),
                    Err(error) if error.is_not_found() => {}
                    Err(error) => {
                        return Err(error.into_anyhow("inspecting Sys profile rollback path"));
                    }
                }
            }
        }
        Ok(None)
    }
}

fn require_external_code_permission(
    config: &SysProfileRuntimeConfig,
    path: &Path,
    label: &str,
) -> Result<()> {
    let overlay_code = config
        .active_presets_overlay_dir()
        .is_some_and(|overlay| path.starts_with(overlay));
    if (config.is_external_presets || overlay_code) && !config.external_code_trusted {
        return Err(external_code_permission_error(
            config,
            &format!("executable sys {label}"),
            Some(path),
        ));
    }
    Ok(())
}

fn external_code_permission_error(
    config: &SysProfileRuntimeConfig,
    capability: &str,
    code_path: Option<&Path>,
) -> anyhow::Error {
    let overlay = config.active_presets_overlay_dir();
    let (reason, remediation) = match (config.is_external_presets, overlay.is_some()) {
        (true, true) => (
            "an external preset source and preset overlay are active",
            "Disable both the external preset source and preset overlay",
        ),
        (true, false) => (
            "an external preset source is active",
            "Disable the external preset source",
        ),
        (false, true) => ("a preset overlay is active", "Disable the preset overlay"),
        (false, false) => unreachable!("external code permission error without an external source"),
    };
    let mut source_details = String::new();
    if config.is_external_presets {
        source_details.push_str(&format!(
            "Preset source:  {}\n",
            config.presets_dir.display()
        ));
    }
    if let Some(path) = overlay {
        source_details.push_str(&format!("Preset overlay: {}\n", path.display()));
    }
    if let Some(path) = code_path {
        source_details.push_str(&format!("Code path:      {}\n", path.display()));
    }
    anyhow::anyhow!(
        "{capability} is blocked because {reason}.\n\n{source_details}After reviewing the active preset sources, choose one:\n\n  Trust this target's current external code:\n    Run `shine trust grant sys/<item>`\n\n  Keep external sys code blocked:\n    {remediation}."
    )
}

#[cfg(test)]
mod tests {
    use super::files::publish_startup_changes;
    use super::*;
    use crate::runtime::{
        FileSystemObservationHost, InMemoryHost, PresetSnapshot, PresetSourceKind, RuntimeContext,
        RuntimePlatform,
    };
    use std::collections::BTreeSet;

    #[tokio::test]
    async fn startup_publication_rejects_late_creation_edits_and_permission_changes() {
        let home = std::env::temp_dir().join("sys-startup-preimage");
        let rc = home.join(".zshrc");
        for (initial, later_mode, later_bytes) in [
            (None, 0o100644, b"# appeared".as_slice()),
            (
                Some(b"# original".as_slice()),
                0o100644,
                b"# edited".as_slice(),
            ),
            (
                Some(b"# original".as_slice()),
                0o100600,
                b"# original".as_slice(),
            ),
        ] {
            let host = InMemoryHost::new();
            if let Some(bytes) = initial {
                host.put_file_with_mode(&rc, bytes.to_vec(), 0o100644);
            }
            let changes = planned_sys_profile_block_changes(
                &host,
                &home,
                ShellType::Zsh,
                "macos",
                LoginProfile::Inactive,
                [true; 2],
            )
            .await
            .unwrap();
            host.put_file_with_mode(&rc, later_bytes.to_vec(), later_mode);
            let error = publish_startup_changes(&host, changes).await.unwrap_err();
            assert!(
                error.to_string().contains("changed before publication"),
                "{error:#}"
            );
            assert_eq!(host.read(&rc).await.unwrap(), later_bytes);
            assert_eq!(
                host.metadata(&rc).await.unwrap().unix_mode,
                Some(later_mode)
            );
        }
    }

    #[tokio::test]
    async fn in_memory_profile_composition_updates_loaders_and_shell_blocks_through_host() {
        let host = InMemoryHost::new();
        let home_dir = std::env::temp_dir().join("shine-core-sys-profile");
        let shine_dir = home_dir.join(".shine");
        let mut context = RuntimeContext::isolated(
            home_dir.clone(),
            shine_dir.clone(),
            shine_dir.join("presets"),
            shine_dir.join("bin"),
            RuntimePlatform::Linux,
        );
        context.shell = ShellType::Zsh;
        let snapshot = PresetSnapshot::builder(PresetSourceKind::Embedded)
            .file(
                "sys/ubuntu/shine.toml",
                b"version = 2\nitems = []\n".to_vec(),
            )
            .file(
                "sys/ubuntu/profile/base.pre.sh",
                b"export SHINE_PRE=1\n".to_vec(),
            )
            .file(
                "sys/ubuntu/profile/base.post.sh",
                b"export SHINE_POST=1\n".to_vec(),
            )
            .build();
        let runtime = CoreRuntime::new(host.clone(), context, snapshot);
        let loaded = runtime.load_sys_preset("ubuntu").await.unwrap();
        let plan = runtime
            .plan_sys_init(crate::runtime::SysInitPlanRequest {
                attached_only: false,
                migrate: false,
                os_id: "ubuntu".into(),
            })
            .await
            .unwrap();

        let install_profile = async || {
            let refresh = runtime
                .prepare_profile_refresh(
                    "ubuntu",
                    &loaded,
                    &BTreeSet::new(),
                    "zsh",
                    ProfileWrite::Refresh,
                    &plan.permissions.required,
                )
                .await
                .unwrap();
            runtime.publish_profile_refresh(refresh).await.unwrap()
        };
        let first = install_profile().await;
        assert_eq!(first.status, SysItemStatus::Updated);
        assert!(
            host.read(&shine_dir.join("profile/ubuntu-sys.pre.sh"))
                .await
                .unwrap()
                .ends_with(b"export SHINE_PRE=1\n")
        );
        let zshrc = String::from_utf8(host.read(&home_dir.join(".zshrc")).await.unwrap()).unwrap();
        assert!(zshrc.contains("shine ubuntu sys pre"));
        assert!(zshrc.contains("shine ubuntu sys post"));

        // Preparation sees an inactive file with no loader. It gains a loader
        // immediately after that read, while the approved change set is empty.
        let inactive = home_dir.join(".bashrc");
        host.put_file(&inactive, b"personal\n".to_vec());
        let later = blocks::desired_sys_profile_content("personal\n", "ubuntu", Some("bash"), true)
            .unwrap();
        host.edit_after_next_read(&inactive, later.as_bytes());
        let second = install_profile().await;
        assert_eq!(second.status, SysItemStatus::Skipped);
        assert_eq!(host.read(&inactive).await.unwrap(), later.as_bytes());
    }
}
