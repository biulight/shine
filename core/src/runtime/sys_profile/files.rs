//! Prepare all applicable profile phases before publishing their ordered file changes.
use super::reconcile::{
    profile_backup_path, read_optional_profile, remove_if_exists, write_if_changed,
    write_profile_artifact,
};
use super::three_way::is_initial_user_profile_edit;
use super::*;
use crate::runtime::{FileKind, FileSystemObservationHost};

pub(super) async fn publish_profile_with_loaders(
    host: &impl FileSystemHost,
    phases: Vec<PreparedPhase>,
    changes: Vec<PlannedSysProfileBlockChange>,
    loader: String,
    force_profile: bool,
) -> Result<SysItemOutcome> {
    let update = publish_profile_files(host, phases).await?;
    let loaders_updated = publish_startup_changes(host, changes).await?;
    let status = if update.needs_action {
        SysItemStatus::NeedsAction
    } else if update.updated || loaders_updated {
        SysItemStatus::Updated
    } else {
        SysItemStatus::Skipped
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

pub(super) async fn publish_startup_changes(
    host: &impl FileSystemHost,
    changes: Vec<PlannedSysProfileBlockChange>,
) -> Result<bool> {
    let updated = !changes.is_empty();
    for change in changes {
        let path = &change.file.destination;
        if change.previous_bytes.is_none()
            && let Some(parent) = path.parent()
        {
            host.create_dir_all(parent)
                .await
                .map_err(|error| error.into_anyhow("creating sys shell profile directory"))?;
        }
        let (current, mode) = reconcile::read_profile_with_mode(host, path).await?;
        anyhow::ensure!(
            current == change.previous_bytes
                && mode == change.file.previous.as_ref().and_then(|id| id.unix_mode),
            "Sys startup file changed before publication: {}. Review and retry.",
            path.display()
        );
        if current.is_some() {
            host.write_profile_like(path, &change.desired, path).await
        } else {
            host.write_atomic(path, &change.desired).await
        }
        .map_err(|error| error.into_anyhow("writing Sys startup file"))?;
    }
    Ok(updated)
}

pub(super) async fn prepare_composed_files(
    host: &impl FileSystemObservationHost,
    config: &SysProfileRuntimeConfig,
    os_id: &str,
    force: bool,
    templates: &ComposedSysProfiles,
) -> Result<Vec<PreparedPhase>> {
    let dir = config.home_dir.join(".shine/profile");
    let ext = if os_id == "windows" { "ps1" } else { "sh" };
    let mut phases = Vec::new();
    for phase in SysProfilePhase::for_os(os_id) {
        let template = match phase {
            SysProfilePhase::Login if templates.login.is_empty() => continue,
            SysProfilePhase::Login => &templates.login,
            SysProfilePhase::Pre => &templates.pre,
            SysProfilePhase::Post => &templates.post,
        };
        phases.push(
            prepare_phase(
                host,
                ProfilePhaseInstall {
                    profile_dir: &dir,
                    os_id,
                    phase,
                    ext,
                    force_profile: force,
                    template,
                },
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
    for prepared in phases {
        let phase = prepared.phase;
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
    pub(super) phase: SysProfilePhase,
    pub(super) ext: &'a str,
    pub(super) force_profile: bool,
    pub(super) template: &'a [u8],
}

#[cfg(test)]
pub(super) async fn install_sys_profile_phase_with_template(
    host: &impl FileSystemHost,
    request: ProfilePhaseInstall<'_>,
) -> Result<SysProfileFileUpdate> {
    let prepared = prepare_phase(host, request).await?;
    prepared.publish(host).await
}

pub(super) struct PreparedPhase {
    pub(super) phase: SysProfilePhase,
    active: PathBuf,
    effects: Vec<ProfileEffect>,
    pub(super) needs_action: bool,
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
) -> Result<PreparedPhase> {
    let ProfilePhaseInstall {
        profile_dir,
        os_id,
        phase,
        ext,
        force_profile,
        template: template_raw,
    } = request;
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
                match super::three_way::fallback_three_way_merge(old, user, &template) {
                    Some(merged) => {
                        desired_active = Some(merged);
                        write_base = true;
                        detail = format!("{path} merged");
                    }
                    None => {
                        new_template = true;
                        conflict = Some(super::three_way::conflict_marker_merge(
                            old, user, &template,
                        ));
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
        phase,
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
