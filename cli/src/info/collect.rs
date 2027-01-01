use crate::apps::{AppCategory, AppFile};
#[cfg(test)]
use crate::config::Config;
use crate::core_runtime::ConfiguredFrontend;
use crate::shells::metadata::ShellCategory;
use crate::status::{FileStatus, UpdateChange};
use anyhow::Result;
use std::path::PathBuf;

#[derive(Clone)]
pub(crate) struct AppInfoFile {
    pub(super) restore: bool,
    pub(crate) secret: Option<shine_core::runtime::secret_files::SecretFileState>,
    pub(crate) category: AppCategory,
    pub(crate) file: AppFile,
    pub(crate) source_path: PathBuf,
    pub(crate) destination: PathBuf,
    pub(crate) status: FileStatus,
    pub(crate) manual: Option<shine_core::frontend::ManualGeneratorGuidance>,
    pub(crate) manifest_entry: Option<crate::install_core::AppEntry>,
    pub(crate) desired_content: Option<Vec<u8>>,
    pub(crate) current_content: Option<Vec<u8>>,
    pub(crate) changes: Vec<UpdateChange>,
    pub(crate) code_analysis: Option<shine_core::analysis::Scope>,
    pub(crate) assessment_error: Option<String>,
    pub(crate) assessment_diagnostic: Option<&'static str>,
}

#[derive(Clone)]
pub(super) struct ShellInfoFile {
    pub(super) category: ShellCategory,
    pub(super) file: crate::shells::metadata::ShellFile,
    pub(super) source_path: PathBuf,
    pub(super) installed_source_path: PathBuf,
    pub(super) rendered_path: PathBuf,
    pub(super) link_path: PathBuf,
    pub(super) link_target: Option<PathBuf>,
    pub(super) desired_content: Option<Vec<u8>>,
    pub(super) current_content: Option<Vec<u8>>,
    pub(super) status: &'static str,
    pub(super) row_status: crate::status::ShellRowStatus,
    pub(super) attention_required: bool,
    pub(super) changes: Vec<UpdateChange>,
}

pub(super) async fn collect_app_files(
    service: &mut ConfiguredFrontend,
    run_generators: bool,
    categories: Vec<String>,
) -> Result<Vec<AppInfoFile>> {
    Ok(app_info_files_from_inspections(
        crate::core_runtime::inspect_app_files(service, categories, run_generators).await?,
    ))
}

pub(super) fn app_info_files_from_inspections(
    inspections: Vec<shine_core::runtime::AppFileInspection>,
) -> Vec<AppInfoFile> {
    inspections
        .into_iter()
        .filter(|file| file.status != FileStatus::NotInstalled)
        .filter_map(app_info_file_from_inspection)
        .collect()
}

impl AppInfoFile {
    pub(super) fn manual_hint(&self) -> Option<String> {
        Some(crate::status::render_manual_guidance(
            &self.category.name,
            &self.file,
            self.manual.as_ref()?,
            self.assessment_diagnostic,
        ))
    }
}

pub(crate) fn app_info_file_from_inspection(
    file: shine_core::runtime::AppFileInspection,
) -> Option<AppInfoFile> {
    Some(AppInfoFile {
        restore: matches!(file.status, FileStatus::Missing | FileStatus::Partial)
            && shine_core::frontend::app_update_operation(&file)
                == Some(shine_core::frontend::InspectionOperationV1::Upgrade),
        secret: file.secret,
        manual: file.manual,
        category: file.category,
        file: file.file,
        source_path: file.source_path,
        destination: file.destination?,
        status: file.status,
        manifest_entry: file.manifest_entry,
        desired_content: file.desired_content,
        current_content: file.current_content,
        changes: file.changes,
        code_analysis: file.code_analysis,
        assessment_error: file.assessment_error,
        assessment_diagnostic: file.assessment_diagnostic,
    })
}

pub(super) async fn collect_shell_files(
    service: &ConfiguredFrontend,
) -> Result<Vec<ShellInfoFile>> {
    Ok(shell_info_files_from_inspections(
        service
            .inspect_shell_statuses()
            .await
            .map_err(shine_core::frontend::FrontendServiceError::into_source)?
            .files,
    ))
}

pub(super) fn shell_info_files_from_inspections(
    inspections: Vec<shine_core::runtime::ShellFileInspection>,
) -> Vec<ShellInfoFile> {
    inspections
        .into_iter()
        .filter(|file| file.installed)
        .map(|file| ShellInfoFile {
            row_status: crate::status::ShellRowStatus::from_inspection(&file),
            category: file.category,
            file: file.file,
            source_path: file.source_path,
            installed_source_path: file.installed_source_path,
            rendered_path: file.rendered_path,
            link_path: file.link_path,
            link_target: file.link_target,
            desired_content: file.desired_content,
            current_content: file.current_content,
            status: file.status_text,
            attention_required: file.link_conflict || file.preset_missing,
            changes: file.changes,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shells::handle_install_approved;
    use tokio::fs;

    #[cfg(windows)]
    #[tokio::test]
    async fn renamed_docker_category_has_no_legacy_alias() {
        let dir = std::env::temp_dir().join(format!("shine-info-{}", uuid::Uuid::new_v4()));
        tokio::fs::create_dir_all(&dir).await.unwrap();

        let config = Config::new_for_test(&dir);
        tokio::fs::create_dir_all(config.shine_dir()).await.unwrap();

        let service = crate::core_runtime::frontend_from_config(&config)
            .await
            .unwrap();
        let files = service.inspect_apps(Vec::new()).await.unwrap().files;
        assert!(files.iter().all(|file| file.category.name != "docker"));

        tokio::fs::remove_dir_all(&dir).await.unwrap();
    }

    #[tokio::test]
    async fn shell_info_excludes_uninstalled_snapshot_siblings() {
        let dir = crate::test_support::make_temp_dir("shine-info-shell").await;
        let mut config = Config::new_for_test(&dir);
        config.is_external_presets = true;
        let source_extension = if config.shell_type == crate::shells::ShellType::PowerShell {
            "ps1"
        } else {
            "sh"
        };
        let category = dir.join("presets/shell/custom");
        fs::create_dir_all(&category).await.unwrap();
        let mut declarations = Vec::new();
        for name in ["one", "two"] {
            let source = format!("{name}.{source_extension}");
            declarations.push(format!(
                "[[files]]\nsource = \"{source}\"\ntarget = \"{name}\"\npermissions = {{ schema_version = 1 }}\n"
            ));
            fs::write(category.join(source), format!("echo {name}\n"))
                .await
                .unwrap();
        }
        fs::write(category.join("shine.toml"), declarations.join("\n"))
            .await
            .unwrap();
        fs::create_dir_all(config.bin_dir()).await.unwrap();

        crate::trust::grant_current_for_test(&config, "shell/custom/one").await;
        handle_install_approved(&config, Some("custom/one"), false, true)
            .await
            .unwrap();

        let service = crate::core_runtime::frontend_from_config(&config)
            .await
            .unwrap();
        let files = collect_shell_files(&service).await.unwrap();
        assert!(files.iter().any(|file| file.file.command_name == "one"));
        assert!(files.iter().all(|file| file.file.command_name != "two"));

        fs::remove_dir_all(&dir).await.unwrap();
    }
}
