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
    Init { force: bool },
    Bootstrap { force: bool },
    Toggle,
}

impl ProfileWrite {
    fn force(self) -> bool {
        matches!(
            self,
            Self::Init { force: true } | Self::Bootstrap { force: true }
        )
    }
}

/// The optional login file has no OS-wide base. Keep inactive snapshots detached
/// so disabling the last item can roll back the loader without losing its input.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::runtime) enum LoginProfile {
    Inactive,
    Install,
    Detach,
}

mod owner;
pub(in crate::runtime) use owner::{OWNER_SUFFIX, PROFILE_OSES};
mod reconcile;
mod three_way;
use files::{
    PreparedPhase, prepare_composed_files, publish_profile_files, publish_profile_with_loaders,
};
#[cfg(test)]
use files::{ProfilePhaseInstall, install_sys_profile_phase_with_template};

pub(crate) use blocks::{
    positioned_sys_blocks_hash, restore_sys_owned_blocks, sys_owned_blocks_hash,
    validate_sys_markers,
};

pub(in crate::runtime) use blocks::trailing_sys_post_start;
pub use blocks::{detach_account_sys_loaders, detach_sys_loader};
use compose::ComposedSysProfiles;
pub(in crate::runtime) use files::{profile_phase_paths, validate_profile_artifact_kind};
pub(in crate::runtime) use reconcile::validate_profile_input_kind;

#[derive(Clone)]
struct SysProfileRuntimeConfig {
    home_dir: PathBuf,
    presets_dir: PathBuf,
    overlay_dir: Option<PathBuf>,
    shell_type: ShellType,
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
    pub needs_action: bool,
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
        if self.has_login_loader().await? {
            Ok(LoginProfile::Detach)
        } else {
            Ok(LoginProfile::Inactive)
        }
    }

    async fn has_login_loader(&self) -> Result<bool> {
        let path = self.context().home_dir.join(".zprofile");
        match self.host().metadata(&path).await {
            Err(e) if e.is_not_found() => return Ok(false),
            Err(e) => return Err(e.into_anyhow("observing login profile")),
            Ok(meta) if meta.kind != crate::runtime::FileKind::File => {
                anyhow::ensure!(
                    !self.login_sections_may_be_active().await?,
                    "Cannot verify the Sys login loader in {}. Restore .zprofile as a regular file before disabling login integration or switching configurations.",
                    path.display()
                );
                return Ok(false);
            }
            Ok(_) => {}
        }
        let bytes = self
            .host()
            .read(&path)
            .await
            .map_err(|e| e.into_anyhow("reading login profile"))?;
        Ok(blocks::has_login_marker(&bytes))
    }

    fn sys_profile_config(&self, external_code_trusted: bool) -> SysProfileRuntimeConfig {
        SysProfileRuntimeConfig {
            home_dir: self.context().home_dir.clone(),
            presets_dir: self.context().presets_dir.clone(),
            overlay_dir: self.context().overlay_dir.clone(),
            shell_type: self.context().shell,
            is_external_presets: self.context().is_external_presets,
            external_code_trusted,
            snapshot: self.presets().clone(),
        }
    }

    fn sys_profile_code_trusted(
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
        force: bool,
    ) -> Result<Vec<PreparedPhase>> {
        let config =
            self.sys_profile_config(self.sys_profile_code_trusted(os_id, loaded, enabled)?);
        let templates =
            compose::compose_sys_profiles(&config, os_id, loaded, enabled, shell).await?;
        prepare_composed_files(self.host(), &config, os_id, force, &templates).await
    }

    async fn prepare_profile_update(
        &self,
        os_id: &str,
        loaded: &LoadedSysPreset,
        enabled: &std::collections::BTreeSet<String>,
        shell: &str,
        force: bool,
    ) -> Result<(
        Vec<PreparedPhase>,
        Vec<PlannedSysProfileBlockChange>,
        LoginProfile,
    )> {
        let phases = self
            .prepare_profile_phases(os_id, loaded, enabled, shell, force)
            .await?;
        // A conflict leaves the active script unchanged. Never attach a dormant or
        // unrelated script in place of the reviewed login integration.
        let login = if phases
            .iter()
            .any(|p| p.phase == SysProfilePhase::Login && p.needs_action)
        {
            LoginProfile::Inactive
        } else {
            self.login_profile(os_id, loaded, enabled).await?
        };
        let changes = planned_sys_profile_block_changes(
            self.host(),
            &self.context().home_dir,
            self.context().shell,
            os_id,
            login,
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
        // Reservation checks also apply before any file has a receipt.
        // In particular, an unrelated bootstrap Plan need not render profile fragments.
        let mut phases = Vec::new();
        {
            let dir = self.context().home_dir.join(".shine/profile");
            let ext = if os_id == "windows" { "ps1" } else { "sh" };
            let candidates: Vec<_> = SysProfilePhase::for_os(os_id)
                .filter(|p| *p != SysProfilePhase::Login || loaded.manifest.login_enabled(enabled))
                .flat_map(|phase| profile_phase_paths(&dir, os_id, phase.as_str(), ext))
                .collect();
            if owners.conflict(self.host(), &candidates).await?.is_some() {
                phases = self
                    .prepare_profile_phases(os_id, loaded, enabled, shell, write.force())
                    .await?;
            }
        }
        let changes = planned_sys_profile_block_changes(
            self.host(),
            &self.context().home_dir,
            self.context().shell,
            os_id,
            self.login_profile(os_id, loaded, enabled).await?,
        )
        .await?;
        self.profile_file_conflict(os_id, &owners, &phases, &changes, write)
            .await
    }

    pub(in crate::runtime) async fn review_profile_toggle(
        &self,
        os_id: &str,
        loaded: &LoadedSysPreset,
        enabled: &std::collections::BTreeSet<String>,
        shell: &str,
        manifest: &crate::runtime::SysRunManifest,
    ) -> Result<ProfileWriteReview> {
        let owners = ProfileClaims::recorded(self, manifest).await?;
        let (phases, changes, _) = self
            .prepare_profile_update(os_id, loaded, enabled, shell, false)
            .await?;
        let conflict = self
            .profile_file_conflict(os_id, &owners, &phases, &changes, ProfileWrite::Toggle)
            .await?;
        Ok(ProfileWriteReview {
            needs_action: phases.iter().any(|p| p.needs_action),
            phase_effects: phases
                .iter()
                .flat_map(PreparedPhase::effects)
                .map(|(p, access)| (p.to_owned(), access))
                .collect(),
            startup_changes: changes
                .into_iter()
                .map(|change| change.file.destination)
                .collect(),
            conflict,
        })
    }
}

impl<H: FileSystemHost + ProcessHost> CoreRuntime<H> {
    pub(in crate::runtime) async fn install_composed_sys_profile(
        &self,
        os_id: &str,
        loaded: &LoadedSysPreset,
        enabled_items: &std::collections::BTreeSet<String>,
        sys_shell: &str,
        write: ProfileWrite,
        approved_permissions: &crate::plan::PermissionSetV1,
    ) -> Result<SysItemOutcome> {
        let force_profile = write.force();
        let (phases, changes, login) = self
            .prepare_profile_update(os_id, loaded, enabled_items, sys_shell, force_profile)
            .await?;
        // Recomposition after installers may narrow the reviewed set on partial
        // success. A newly discovered loader must never add a startup file to it.
        for change in &changes {
            let path = &change.file.destination;
            anyhow::ensure!(
                approved_permissions.contains(&crate::plan::PermissionV1::Filesystem {
                    access: crate::plan::FilesystemAccessV1::Write,
                    path: super::review_path::review_path(self.context(), path),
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
        let mut outcome = publish_profile_with_loaders(
            &self.io(),
            phases,
            changes,
            startup_detail(os_id, self.context().shell, sys_shell, login),
            force_profile,
        )
        .await?;
        let claimed =
            outcome.status != SysItemStatus::NeedsAction && self.claim_sys_profile(os_id).await?;
        if claimed && outcome.status == SysItemStatus::Skipped {
            outcome.status = SysItemStatus::Updated;
            outcome.detail = "recorded Sys profile ownership".into();
        }
        Ok(outcome)
    }

    pub async fn init_sys_profile_approved(
        &self,
        request: crate::runtime::SysInitPlanRequest,
        approval: &crate::plan::PlanApprovalV1,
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
            .enabled_profile_items(&loaded.manifest, &manifest.entries, &request.os_id, None)
            .await?;
        let shell: &'static str = self.context().shell.into();
        // The shared installer authorizes integrations and composes all phases before writing.
        self.install_composed_sys_profile(
            &request.os_id,
            &loaded,
            &enabled,
            shell,
            ProfileWrite::Init { force: request.force_profile },
            &approval.approved_permissions,
        )
        .await
        .context("Sys initialization refresh failed; some profile files may already have changed. Review and rerun sys init to reconcile")
    }

    pub(in crate::runtime) async fn preflight_composed_sys_profile(
        &self,
        os_id: &str,
        loaded: &LoadedSysPreset,
        enabled_items: &std::collections::BTreeSet<String>,
        sys_shell: &str,
    ) -> Result<()> {
        let config =
            self.sys_profile_config(self.sys_profile_code_trusted(os_id, loaded, enabled_items)?);
        compose::compose_sys_profiles(&config, os_id, loaded, enabled_items, sys_shell).await?;
        planned_sys_profile_block_changes(
            self.host(),
            &config.home_dir,
            config.shell_type,
            os_id,
            self.login_profile(os_id, loaded, enabled_items).await?,
        )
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
            .enabled_profile_items(&loaded.manifest, &manifest.entries, &request.os_id, None)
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
            .prepare_profile_update(os_id, loaded, enabled, sys_shell, false)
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
        let claimed = self.claim_sys_profile(os_id).await?;
        let file_update = publish_profile_files(&self.io(), phases).await?;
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
        let updated = claimed || receipt_changed || file_update.updated || !changes.is_empty();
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
            return Ok(SysItemOutcome {
                item_id: "profile".to_string(),
                label: "profile".to_string(),
                status: if file_update.needs_action {
                    SysItemStatus::NeedsAction
                } else if updated {
                    SysItemStatus::Updated
                } else {
                    SysItemStatus::Skipped
                },
                detail: file_update.detail,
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
        Ok(SysItemOutcome {
            item_id: "profile".to_string(),
            label: "profile".to_string(),
            status: if file_update.needs_action {
                SysItemStatus::NeedsAction
            } else {
                SysItemStatus::Updated
            },
            detail: file_update.detail,
            logs: Vec::new(),
        })
    }
}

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

fn startup_detail(os: &str, shell: ShellType, sys_shell: &str, login: LoginProfile) -> String {
    match interactive_startup_files(shell, os).first() {
        None => format!("unsupported shell for sys profile: {sys_shell}"),
        Some(_) if os == "windows" => "PowerShell profiles".into(),
        Some(_) if login == LoginProfile::Install => concat!(
            "~/.zprofile -> ~/.shine/profile/macos-sys.login.sh, ",
            "~/.zshrc -> ~/.shine/profile/macos-sys.{pre,post}.sh"
        )
        .into(),
        Some((rc, _, _)) => format!("~/{rc} -> ~/.shine/profile/{os}-sys.{{pre,post}}.sh"),
    }
}

async fn planned_sys_profile_block_changes(
    host: &impl crate::runtime::FileSystemObservationHost,
    home_dir: &Path,
    shell_type: ShellType,
    os_id: &str,
    login: LoginProfile,
) -> Result<Vec<PlannedSysProfileBlockChange>> {
    let mut changes = Vec::new();
    let login_file = (login != LoginProfile::Inactive).then_some((
        ".zprofile",
        None,
        login == LoginProfile::Install,
    ));
    for (relative, shell_name, install) in interactive_startup_files(shell_type, os_id)
        .iter()
        .copied()
        .chain(login_file)
    {
        let destination = home_dir.join(relative);
        if let Some(change) =
            sys_profile_block_change(host, destination, shell_name, install, os_id).await?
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
        blocks::desired_sys_profile_content(previous_content, os_id, shell_name, install)?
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
        if let Some(reason) = self.profile_owner_conflict(os_id, owners, write).await? {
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

#[derive(Debug)]
pub(super) struct SysProfileFileUpdate {
    pub(super) updated: bool,
    pub(super) needs_action: bool,
    detail: String,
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
    use tokio::fs;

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
                os_id: "ubuntu".into(),
                force_profile: false,
            })
            .await
            .unwrap();

        let install_profile = async || {
            runtime
                .install_composed_sys_profile(
                    "ubuntu",
                    &loaded,
                    &BTreeSet::new(),
                    "zsh",
                    ProfileWrite::Init { force: false },
                    &plan.permissions.required,
                )
                .await
                .unwrap()
        };
        let first = install_profile().await;
        assert_eq!(first.status, SysItemStatus::Updated);
        assert_eq!(
            host.read(&shine_dir.join("profile/ubuntu-sys.pre.sh"))
                .await
                .unwrap(),
            b"export SHINE_PRE=1\n"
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

    async fn make_temp_dir(label: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!("{label}-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&path).await.unwrap();
        path
    }

    /// Fresh-installs `template` into a temp profile dir and returns
    /// `(profile_dir, script_dir, active_path)` for follow-up assertions.
    async fn setup_phase(template: &str) -> (PathBuf, PathBuf, PathBuf) {
        let dir = make_temp_dir("shine-sys-profile-eol").await;
        let profile_dir = dir.join("profile");
        let script_dir = dir.join("script");
        fs::create_dir_all(&profile_dir).await.unwrap();
        fs::create_dir_all(&script_dir).await.unwrap();
        fs::write(script_dir.join("profile.pre.sh"), template)
            .await
            .unwrap();

        let update = run_phase(&profile_dir, &script_dir).await;
        assert!(update.updated, "fresh install should write the loader file");

        let [active_path, ..] = profile_phase_paths(&profile_dir, "ubuntu", "pre", "sh");
        (profile_dir, script_dir, active_path)
    }

    async fn run_phase(profile_dir: &Path, script_dir: &Path) -> SysProfileFileUpdate {
        install_sys_profile_phase_with_template(
            &crate::runtime::RealHost,
            ProfilePhaseInstall {
                profile_dir,
                os_id: "ubuntu",
                phase: SysProfilePhase::Pre,
                ext: "sh",
                force_profile: false,
                template: &fs::read(script_dir.join("profile.pre.sh")).await.unwrap(),
            },
        )
        .await
        .unwrap()
    }

    #[tokio::test]
    async fn crlf_only_difference_is_not_reported_as_an_update_and_preserves_endings() {
        let (profile_dir, script_dir, active_path) = setup_phase("line1\nline2\n").await;

        // Simulate a Windows editor re-saving the same content with CRLF endings.
        fs::write(&active_path, "line1\r\nline2\r\n").await.unwrap();

        let update = run_phase(&profile_dir, &script_dir).await;
        assert!(
            !update.updated,
            "a pure CRLF/LF difference must not count as an update"
        );
        assert!(!update.needs_action);

        // The user's CRLF bytes are left untouched (no silent normalization).
        let after = fs::read(&active_path).await.unwrap();
        assert_eq!(after, b"line1\r\nline2\r\n");

        fs::remove_dir_all(profile_dir.parent().unwrap())
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn crlf_active_with_real_user_edit_merges_cleanly_without_false_conflict() {
        let (profile_dir, script_dir, active_path) = setup_phase("a\nb\nc\n").await;

        // User appends a line and (as a Windows editor would) saves as CRLF.
        fs::write(&active_path, "a\r\nb\r\nc\r\nuser\r\n")
            .await
            .unwrap();
        // A new template changes a different, non-overlapping line.
        fs::write(script_dir.join("profile.pre.sh"), "a2\nb\nc\n")
            .await
            .unwrap();

        let update = run_phase(&profile_dir, &script_dir).await;
        assert!(update.updated);
        assert!(
            !update.needs_action,
            "CRLF endings must not fabricate a merge conflict"
        );

        // Non-overlapping template + user edits merge into LF output.
        let merged = fs::read(&active_path).await.unwrap();
        assert_eq!(merged, b"a2\nb\nc\nuser\n");

        fs::remove_dir_all(profile_dir.parent().unwrap())
            .await
            .unwrap();
    }
}
