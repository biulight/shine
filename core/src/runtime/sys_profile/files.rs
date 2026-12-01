//! Prepare both profile phases before publishing their ordered file changes.
use super::merge::ProfileMerge;
use super::reconcile::{
    profile_backup_path, read_optional_profile, remove_if_exists, write_if_changed,
    write_profile_artifact,
};
use super::three_way::is_initial_user_profile_edit;
use super::*;
use crate::runtime::{FileKind, FileSystemObservationHost};

pub(super) async fn publish_profile_with_loaders(
    host: &(impl FileSystemHost + ProcessHost),
    config: &SysProfileRuntimeConfig,
    os_id: &str,
    sys_shell: &str,
    phases: Vec<PreparedPhase>,
    force_profile: bool,
) -> Result<SysItemOutcome> {
    let update = publish_profile_files(host, phases).await?;
    let shell_update = update_sys_shell_profiles(host, config, os_id, sys_shell).await?;
    let status = if update.needs_action {
        SysItemStatus::NeedsAction
    } else if update.updated || shell_update.updated {
        SysItemStatus::Updated
    } else {
        SysItemStatus::Skipped
    };
    let loader = if shell_update.unsupported_shell {
        format!("unsupported shell for sys profile: {sys_shell}")
    } else {
        shell_update.detail
    };
    let detail = if update.needs_action {
        update.detail
    } else if force_profile && update.updated {
        format!("{}; {loader}", update.detail)
    } else {
        loader
    };

    Ok(SysItemOutcome {
        item_id: "profile".to_string(),
        label: "profile".to_string(),
        status,
        detail,
        logs: Vec::new(),
    })
}

pub(super) async fn prepare_composed_files(
    host: &impl FileSystemObservationHost,
    config: &SysProfileRuntimeConfig,
    os_id: &str,
    force: bool,
    templates: &ComposedSysProfiles,
    script_dir: &Path,
    merge_file: impl AsyncFn(&Path, &Path, &Path) -> Result<Option<ProfileMerge>>,
) -> Result<Vec<PreparedPhase>> {
    let dir = config.home_dir.join(".shine/profile");
    let ext = if os_id == "windows" { "ps1" } else { "sh" };
    let mut phases = Vec::new();
    for (phase, template) in SYS_PROFILE_PHASES
        .into_iter()
        .zip([&templates.pre, &templates.post])
    {
        phases.push(
            prepare_phase(
                host,
                ProfilePhaseInstall {
                    profile_dir: &dir,
                    os_id,
                    script_dir,
                    phase,
                    ext,
                    force_profile: force,
                    template_override: Some(template),
                },
                &merge_file,
            )
            .await?,
        );
    }
    Ok(phases)
}

pub(super) async fn publish_profile_files(
    host: &impl FileSystemHost,
    phases: Vec<PreparedPhase>,
) -> Result<SysProfileFileUpdate> {
    let mut updated = false;
    let mut needs_action = false;
    let mut details = Vec::new();
    for (phase, prepared) in SYS_PROFILE_PHASES.into_iter().zip(phases) {
        let report = prepared.publish(host).await?;
        updated |= report.updated;
        needs_action |= report.needs_action;
        details.push(format!("{}: {}", phase.as_str(), report.detail));
    }
    Ok(SysProfileFileUpdate {
        updated,
        needs_action,
        detail: details.join("; "),
    })
}

pub(super) struct ProfilePhaseInstall<'a> {
    pub(super) profile_dir: &'a Path,
    pub(super) os_id: &'a str,
    pub(super) script_dir: &'a Path,
    pub(super) phase: SysProfilePhase,
    pub(super) ext: &'a str,
    pub(super) force_profile: bool,
    pub(super) template_override: Option<&'a [u8]>,
}

#[cfg(test)]
pub(super) async fn install_sys_profile_phase_with_template(
    host: &(impl FileSystemHost + ProcessHost),
    request: ProfilePhaseInstall<'_>,
) -> Result<SysProfileFileUpdate> {
    let prepared = prepare_phase(host, request, async |active, base, template| {
        super::merge::try_git_merge_file(host, active, base, template).await
    })
    .await?;
    prepared.publish(host).await
}

pub(super) struct PreparedPhase {
    active: PathBuf,
    effects: Vec<ProfileEffect>,
    needs_action: bool,
    detail: String,
}

enum ProfileEffect {
    Write(PathBuf, Vec<u8>),
    WriteBase(PathBuf, Vec<u8>),
    Artifact(PathBuf, Vec<u8>),
    Remove(PathBuf),
}

impl PreparedPhase {
    pub(super) fn effects(&self) -> impl Iterator<Item = (&Path, crate::plan::FilesystemAccessV1)> {
        use crate::plan::FilesystemAccessV1::{Remove, Write};
        self.effects.iter().map(|effect| match effect {
            ProfileEffect::Write(p, _)
            | ProfileEffect::WriteBase(p, _)
            | ProfileEffect::Artifact(p, _) => (p.as_path(), Write),
            ProfileEffect::Remove(p) => (p.as_path(), Remove),
        })
    }

    async fn publish(self, host: &impl FileSystemHost) -> Result<SysProfileFileUpdate> {
        let mut updated = false;
        let mut detail = self.detail;
        for effect in self.effects {
            updated |= match effect {
                ProfileEffect::Write(path, bytes) => write_if_changed(host, &path, &bytes).await?,
                ProfileEffect::WriteBase(path, bytes) => write_if_changed(host, &path, &bytes)
                    .await
                    .context("writing sys profile merge base")?,
                ProfileEffect::Artifact(path, bytes) => {
                    write_profile_artifact(host, &path, &bytes, &self.active).await?;
                    true
                }
                ProfileEffect::Remove(path) => {
                    let removed = remove_if_exists(host, &path).await?;
                    if removed {
                        detail.push_str(&format!("; removed {}", path.display()));
                    }
                    removed
                }
            };
        }
        Ok(SysProfileFileUpdate {
            updated,
            needs_action: self.needs_action,
            detail,
        })
    }
}

async fn prepare_phase(
    host: &impl FileSystemObservationHost,
    request: ProfilePhaseInstall<'_>,
    merge_file: impl AsyncFn(&Path, &Path, &Path) -> Result<Option<ProfileMerge>>,
) -> Result<PreparedPhase> {
    let ProfilePhaseInstall {
        profile_dir,
        os_id,
        script_dir,
        phase,
        ext,
        force_profile,
        template_override,
    } = request;
    let template_path = script_dir.join(format!("profile.{}.{ext}", phase.as_str()));
    let disk_template;
    let template_raw = match template_override {
        Some(template) => template,
        None => {
            disk_template = host
                .read(&template_path)
                .await
                .map_err(|e| e.into_anyhow("reading sys profile template"))?;
            &disk_template
        }
    };
    let [active, base, new, merge_path] =
        profile_phase_paths(profile_dir, os_id, phase.as_str(), ext);
    let active_raw = read_optional_profile(host, &active).await?;
    let base_raw = read_optional_profile(host, &base).await?;
    let active_text = active_raw.as_deref().map(normalize_eol);
    let base_text = base_raw.as_deref().map(normalize_eol);
    let template = normalize_eol(template_raw);
    let mut effects = Vec::new();
    let mut desired_active = None;
    let mut write_base = false;
    let mut new_template = false;
    let mut conflict = None;
    let path = active.display();
    let detail;
    if force_profile {
        detail = if let Some(bytes) = &active_raw
            && !eol_eq(bytes, &template)
        {
            let backup = profile_backup_path(&active, ext);
            let detail = format!(
                "{path} replaced; previous profile backed up to {}",
                backup.display()
            );
            effects.push(ProfileEffect::Artifact(backup, bytes.clone()));
            detail
        } else {
            format!("{path} refreshed")
        };
        desired_active = Some(template.clone());
        write_base = true;
    } else {
        match (active_text.as_deref(), base_text.as_deref()) {
            (None, _) => {
                desired_active = Some(template.clone());
                write_base = true;
                detail = format!("{path} created");
            }
            (Some(user), None)
                if user == template || is_initial_user_profile_edit(&template, user) =>
            {
                write_base = true;
                detail = if user == template {
                    format!("{path} initialized")
                } else {
                    format!("{path} initialized with user edits")
                };
            }
            (Some(_), None) => {
                new_template = true;
                detail = format!(
                    "no merge base for {path}; review new template at {} or rerun with --force-profile",
                    new.display()
                );
            }
            (Some(user), Some(_)) if user == template => {
                write_base = true;
                detail = format!("{path} already current");
            }
            (Some(_), Some(old)) if old == template => {
                detail = format!("{path} already configured");
            }
            (Some(user), Some(old)) if user == old => {
                desired_active = Some(template.clone());
                write_base = true;
                detail = format!("{path} updated");
            }
            (Some(user), Some(old)) => {
                let git_result = if template_override.is_none()
                    && Some(user) == active_raw.as_deref()
                    && Some(old) == base_raw.as_deref()
                    && template == template_raw
                {
                    merge_file(&active, &base, &template_path).await?
                } else {
                    None
                };
                match git_result
                    .unwrap_or_else(|| super::merge::merge_normalized(old, user, &template))
                {
                    ProfileMerge::Clean(merged) => {
                        desired_active = Some(merged);
                        write_base = true;
                        detail = format!("{path} merged");
                    }
                    ProfileMerge::Conflict(merged) => {
                        new_template = true;
                        conflict = Some(merged);
                        detail = format!(
                            "merge conflict for {path}; review {} and {}",
                            new.display(),
                            merge_path.display()
                        );
                    }
                }
            }
        }
    }
    if let Some(bytes) = desired_active
        && active_raw.as_deref() != Some(&bytes)
    {
        effects.push(ProfileEffect::Write(active.clone(), bytes));
    }
    if write_base && base_raw.as_deref() != Some(&template) {
        effects.push(ProfileEffect::WriteBase(base, template.clone()));
    }
    for (path, desired) in [
        (new, new_template.then_some(template)),
        (merge_path, conflict),
    ] {
        let kind = match host.metadata(&path).await {
            Ok(metadata) => Some(metadata.kind),
            Err(error) if error.is_not_found() => None,
            Err(error) => return Err(error.into_anyhow("inspecting sys profile artifact")),
        };
        validate_profile_artifact_kind(&path, kind)?;
        if let Some(bytes) = desired {
            if kind == Some(FileKind::Symlink) {
                bail!(
                    "sys profile artifact is not a regular file: {}",
                    path.display()
                );
            }
            effects.push(ProfileEffect::Artifact(path, bytes));
        } else if kind.is_some() {
            effects.push(ProfileEffect::Remove(path));
        }
    }
    Ok(PreparedPhase {
        active,
        effects,
        needs_action: new_template,
        detail,
    })
}

pub(in crate::runtime) fn validate_profile_artifact_kind(
    path: &Path,
    kind: Option<FileKind>,
) -> Result<()> {
    anyhow::ensure!(
        kind != Some(FileKind::Directory),
        "sys profile artifact is a directory: {}",
        path.display()
    );
    Ok(())
}

pub(in crate::runtime) fn profile_phase_paths(
    dir: &Path,
    os: &str,
    phase: &str,
    ext: &str,
) -> [PathBuf; 4] {
    ["", ".base", ".new", ".merge"]
        .map(|suffix| dir.join(format!("{os}-sys.{phase}{suffix}.{ext}")))
}

#[cfg(test)]
mod tests;
