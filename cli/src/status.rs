//! Shared install-status row builders consumed by `list` and `info`.
//!
//! Not a routed command itself (`shine check` was removed) — this is a
//! status-row library: it computes per-file/per-category install status
//! (`FileStatus`) and renders it into `AppRow`/`ShellRow` for display.

mod shell;
pub(crate) use shell::ShellRowStatus;
pub(crate) use shell::inspect_shell_rows;
pub use shell::{ShellRow, build_shell_rows};

use crate::apps::{AppCategory, AppListMode};
use crate::path_display;
use anyhow::Result;
use shine_core::frontend::{InspectionOperationV1, app_update_operation};
use shine_core::lifecycle::LifecycleResultV1;
use shine_core::runtime::AppFileInspection;
use shine_core::runtime::secret_files::SecretFileState;

// ---------------------------------------------------------------------------
// Shared row types
// ---------------------------------------------------------------------------

pub(crate) use shine_core::runtime::InspectionChange as UpdateChange;
pub use shine_core::runtime::InspectionFileStatus as FileStatus;

pub(crate) fn secret_file_notice(
    state: shine_core::runtime::secret_files::SecretFileState,
) -> Option<&'static str> {
    use shine_core::runtime::secret_files::SecretFileState::*;
    Some(match state {
        Manual => "manual export (automatic decryption disabled)",
        Create => "pending creation after approval and decryption",
        Verify => {
            "verification required (upgrade can adopt this file only if the decrypted content matches)"
        }
        Update => "managed secret update pending",
        Modified => "user modified (file preserved)",
        Missing { auto_decrypt: true } => "managed secret file missing",
        Missing {
            auto_decrypt: false,
        } => "managed secret file missing (automatic decryption disabled)",
        RollbackOccupied => "secret rollback path occupied",
        NotInstalled | Current | Conflict => return None,
    })
}

pub(crate) fn app_file_label(category: &str, file: &crate::apps::AppFile) -> String {
    file.display_name
        .clone()
        .unwrap_or_else(|| format!("{category}/{}", file.source_rel.display()))
}

pub(crate) fn skipped_app_relocation(
    status: FileStatus,
    entry: Option<&crate::install_core::AppEntry>,
    destination: Option<&std::path::Path>,
) -> bool {
    status == FileStatus::UserModified
        && entry
            .zip(destination)
            .is_some_and(|(entry, dest)| entry.destination != dest)
}

pub struct AppRow {
    /// App preset category owning this row. Unlike `label`, this is stable
    /// even when a multi-file category supplies custom display names.
    pub category: String,
    /// Source of a file row. Category rows cover all inspected files in the category.
    pub(crate) source: Option<std::path::PathBuf>,
    pub sym: &'static str,
    pub label: String,
    pub simple_label: String,
    pub dest: Option<String>,
    pub status_text: &'static str,
    pub file_status: FileStatus,
    /// This row contains desired changes that ordinary App upgrade can apply.
    pub(crate) upgrade_available: bool,
    pub(crate) verification_only: bool,
    /// Manual-generator sources whose evaluated desired content differs from
    /// the installed receipt and therefore require explicit App refresh.
    pub(crate) refresh_sources: Vec<String>,
}

// ---------------------------------------------------------------------------
// Shared row builders (data-only, no printing)
// ---------------------------------------------------------------------------

pub(crate) async fn build_app_rows_with_lifecycle_options(
    service: &mut crate::core_runtime::ConfiguredFrontend,
    categories: &[AppCategory],
    run_generators: bool,
) -> Result<(
    Vec<AppRow>,
    LifecycleResultV1,
    Vec<shine_core::runtime::AppFileInspection>,
)> {
    let selected = categories
        .iter()
        .map(|category| category.name.as_str())
        .collect::<std::collections::BTreeSet<_>>();
    let inspections = crate::core_runtime::inspect_app_files(
        service,
        categories
            .iter()
            .map(|category| category.name.clone())
            .collect(),
        run_generators,
    )
    .await?
    .into_iter()
    .filter(|file| selected.contains(file.category.name.as_str()))
    .collect::<Vec<_>>();
    let home_dir = &service.runtime().context().home_dir;
    let mut rows = Vec::new();
    let lifecycle = shine_core::frontend::app_inspection_lifecycle(&inspections);

    for category in categories {
        let files = inspections
            .iter()
            .filter(|file| file.category.name == category.name)
            .collect::<Vec<_>>();

        if category.has_explicit_files && category.list_mode == AppListMode::Files {
            for inspection in files {
                let label = app_file_label(&category.name, &inspection.file);
                let simple_label = if category.files.len() == 1 {
                    category.name.clone()
                } else {
                    label.clone()
                };
                let verification_only = inspection.secret == Some(SecretFileState::Verify);
                let (sym, status_text) = if verification_only {
                    ("!", "verification required")
                } else {
                    app_status_presentation(inspection.status)
                };
                let upgrade_available = is_upgrade_available(inspection);
                let refresh_sources = manual_refresh_sources(std::iter::once(inspection));
                rows.push(AppRow {
                    category: category.name.clone(),
                    source: Some(inspection.file.source_rel.clone()),
                    sym,
                    label,
                    simple_label,
                    dest: inspection
                        .destination
                        .as_ref()
                        .map(|path| path_display::format_home(path, home_dir)),
                    status_text: app_action_status_text(
                        status_text,
                        upgrade_available,
                        !refresh_sources.is_empty(),
                    ),
                    file_status: inspection.status,
                    verification_only,
                    upgrade_available,
                    refresh_sources,
                });
            }
        } else {
            let statuses = files.iter().map(|file| file.status).collect::<Vec<_>>();
            let status = shine_core::frontend::app_category_status(&statuses);
            let destination = if let Some(root) = &category.destination_root {
                Some(path_display::format_tilde_path(root, home_dir))
            } else if files.len() == 1 {
                files[0]
                    .destination
                    .as_ref()
                    .map(|path| path_display::format_home(path, home_dir))
            } else {
                None
            };
            let verification_only = status == FileStatus::UpdateAvail
                && files
                    .iter()
                    .filter(|file| file.status == FileStatus::UpdateAvail)
                    .all(|file| file.secret == Some(SecretFileState::Verify));
            let (sym, status_text) = if verification_only {
                ("!", "verification required")
            } else {
                app_status_presentation(status)
            };
            let upgrade_available = files.iter().any(|file| is_upgrade_available(file));
            let refresh_sources = manual_refresh_sources(files.iter().copied());
            rows.push(AppRow {
                category: category.name.clone(),
                source: None,
                sym,
                label: category.name.clone(),
                simple_label: category.name.clone(),
                dest: destination,
                status_text: if status == FileStatus::Partial {
                    "partial install"
                } else if status != FileStatus::UpdateAvail {
                    status_text
                } else {
                    app_action_status_text(
                        status_text,
                        upgrade_available,
                        !refresh_sources.is_empty(),
                    )
                },
                file_status: status,
                verification_only,
                upgrade_available,
                refresh_sources,
            });
        }
    }
    Ok((rows, lifecycle, inspections))
}

pub(crate) fn refresh_command_hint(command: &str) -> String {
    if command.chars().any(char::is_control) {
        "shine app refresh with the original category and source arguments (control characters; copyable command omitted)".to_string()
    } else {
        format!("`{command}`")
    }
}

pub(crate) fn manual_generator_hint(file: &AppFileInspection) -> Option<String> {
    Some(render_manual_guidance(
        &file.category.name,
        &file.file,
        file.manual.as_ref()?,
        file.assessment_diagnostic,
    ))
}

pub(crate) fn render_manual_guidance(
    category: &str,
    file: &crate::apps::AppFile,
    guidance: &shine_core::frontend::ManualGeneratorGuidance,
    diagnostic: Option<&str>,
) -> String {
    use crate::output::escape_controls;
    use crate::shell_quote::command_positionals;
    use shine_core::frontend::ManualGeneratorGuidance as Guide;
    use shine_core::runtime::AppInstallBlocker;
    let mut hints = Vec::new();
    match guidance {
        Guide::InstallBlocked(AppInstallBlocker::Destination) =>
            hints.push("new generated file. Resolve the category's destination changes or conflicts before installation.".to_owned()),
        Guide::InstallBlocked(AppInstallBlocker::MissingTrigger { source, key }) =>
            hints.push(format!("new generated file. Configure {} before installation. Installing the category could replace {} with its static fallback.",
                escape_controls(key), escape_controls(&path_display::format(source)))),
        Guide::Install => {
            hints.push(if category.chars().any(char::is_control) {
                "new generated file. Use shine app install with the original category (control characters; copyable command omitted).".to_owned()
            } else {
                format!("new generated file. Run `shine app install {}` to install it.", command_positionals(&[category]))
            });
        }
        Guide::Refresh => {
            let command = format!("shine app refresh {}", command_positionals(&[category, &file.source_rel.to_string_lossy()]));
            hints.push(format!("Run {} to refresh generated configuration.", refresh_command_hint(&command)));
        }
        Guide::RefreshBlocked(code) => hints.push(match *code {
            "app_strategy_backup_requires_restore" => "Refresh unavailable. Restore the original backup before switching to JSON merge.",
            "app_strategy_unowned_json" => "Refresh unavailable. Whole-file copy would replace unmanaged JSON settings.",
            "app_strategy_json_key_occupied" => "Refresh unavailable. Review ownership of the newly declared JSON settings first.",
            _ => "Refresh unavailable. Review the installed file's ownership.",
        }.to_owned()),
        Guide::ReceiptRelocation { from, to } => {
            hints.push(format!("destination changed: {} → {}. Upgrade moves only the receipt. Both file paths are left untouched.",
                escape_controls(&path_display::format(from)), escape_controls(&path_display::format(to))));
        }
        Guide::DestinationChanged { from, to } => {
            hints.push(format!("destination changed: {} → {}. Automatic relocation unavailable. Installed file and receipt retained.",
                escape_controls(&path_display::format(from)), escape_controls(&path_display::format(to))));
        }
        Guide::MissingTrigger => {}
    }
    if diagnostic == Some("app_generator_trigger_missing")
        && let Some(generator) = &file.generator
    {
        let key = escape_controls(&generator.when_env);
        let mut hint = format!(
            "generator not evaluated: missing trigger input. Configure {key} with a nonblank value."
        );
        if let Some(fallback) = &generator.fallback {
            hint.push_str(&format!(
                " To use the fallback, unset {key} and configure {}.",
                escape_controls(&fallback.when_env)
            ));
        }
        hints.push(hint);
    }
    hints.join(" ")
}

fn is_upgrade_available(inspection: &shine_core::runtime::AppFileInspection) -> bool {
    inspection.secret != Some(SecretFileState::Verify)
        && app_update_operation(inspection) == Some(InspectionOperationV1::Upgrade)
}

fn manual_refresh_sources<'a>(
    inspections: impl IntoIterator<Item = &'a shine_core::runtime::AppFileInspection>,
) -> Vec<String> {
    inspections
        .into_iter()
        .filter(|inspection| {
            app_update_operation(inspection) == Some(InspectionOperationV1::Refresh)
        })
        .map(|inspection| inspection.file.source_rel.display().to_string())
        .collect()
}

fn app_action_status_text(
    fallback: &'static str,
    upgrade_available: bool,
    refresh_available: bool,
) -> &'static str {
    match (upgrade_available, refresh_available) {
        (true, true) => "update and refresh available",
        (false, true) => "refresh available",
        _ => fallback,
    }
}

pub(crate) fn app_destination_conflict(diagnostic: Option<&str>) -> &'static str {
    match diagnostic {
        Some("app_copy_destination_not_regular" | "app_json_destination_not_regular") => {
            "destination blocked (symbolic link or directory)"
        }
        Some("app_strategy_privilege_changed") => {
            "strategy change blocked. Restore the preset's original administrator requirements before retrying."
        }
        Some("app_recreation_privilege_changed") => {
            "destination or managed keys missing. Restore the preset's original administrator requirements before retrying."
        }
        _ => "destination occupied",
    }
}

pub(crate) fn app_status_presentation(status: FileStatus) -> (&'static str, &'static str) {
    match status {
        FileStatus::DestinationConflict => ("!", "destination occupied"),
        FileStatus::Missing => ("!", "destination missing"),
        FileStatus::UserModified => ("~", "user modified"),
        FileStatus::UpdateAvail => ("↑", "update available"),
        FileStatus::GeneratorNotEvaluated => ("!", "generator not evaluated"),
        FileStatus::GeneratorEvaluationFailed => ("!", "generator evaluation failed"),
        FileStatus::GeneratorTrustRequired => ("!", "generator trust required"),
        FileStatus::UpToDate => ("✓", "up-to-date"),
        FileStatus::Partial => ("~", "missing managed keys"),
        FileStatus::NotInstalled => ("✗", "not installed"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::apps::AppFile;
    use crate::config::Config;
    use crate::install_core::AppInstallStrategy;
    #[cfg(windows)]
    use crate::test_support::env_lock;
    use std::path::PathBuf;
    use tokio::fs;

    async fn make_temp_dir() -> std::path::PathBuf {
        crate::test_support::make_temp_dir("shine-check").await
    }

    async fn shell_row(config: &Config, label: &str) -> ShellRow {
        build_shell_rows(config)
            .await
            .unwrap()
            .into_iter()
            .find(|row| row.label == label)
            .unwrap_or_else(|| panic!("missing Shell status row {label}"))
    }

    async fn install_trusted_shell(config: &Config, category: &str) {
        fs::create_dir_all(config.bin_dir()).await.unwrap();
        crate::trust::grant_current_for_test(config, "preset").await;
        crate::shells::handle_install_approved(config, Some(category), false, true)
            .await
            .unwrap();
    }

    async fn install_old_ccenv(dir: &std::path::Path) -> Config {
        let cat_dir = dir.join("presets/shell/agent");
        fs::create_dir_all(&cat_dir).await.unwrap();
        let old_source = if cfg!(windows) { "cc.ps1" } else { "cc.sh" };
        fs::write(
            cat_dir.join("shine.toml"),
            format!(
                "[[files]]\nsource = \"{old_source}\"\ntarget = \"ccenv\"\nneeds_source = true\npermissions = {{ schema_version = 1 }}\n"
            ),
        )
        .await
        .unwrap();
        fs::write(cat_dir.join(old_source), b"# old sourced ccenv\n")
            .await
            .unwrap();

        let mut config = Config::new_for_test(dir);
        config.is_external_presets = true;
        install_trusted_shell(&config, "agent").await;
        config
    }

    #[cfg(not(unix))]
    #[tokio::test]
    async fn installed_shell_rows_use_windows_shim_path() {
        let dir = make_temp_dir().await;
        let cat_dir = dir.join("presets/shell/proxy");
        fs::create_dir_all(&cat_dir).await.unwrap();
        fs::write(
            cat_dir.join("shine.toml"),
            b"[[files]]\nsource = \"set_proxy.ps1\"\ntarget = \"setproxy\"\nneeds_source = true\npermissions = { schema_version = 1 }\n",
        )
        .await
        .unwrap();
        fs::write(cat_dir.join("set_proxy.ps1"), b"Write-Output proxy\n")
            .await
            .unwrap();

        let mut config = Config::new_for_test(&dir);
        config.is_external_presets = true;
        fs::create_dir_all(config.bin_dir()).await.unwrap();
        fs::write(config.bin_dir().join("setproxy.ps1"), b"# shine-managed\n")
            .await
            .unwrap();

        let row = shell_row(&config, "proxy/setproxy").await;

        assert_ne!(row.status_text, "not installed");
        assert!(row.is_installed);

        fs::remove_dir_all(&dir).await.unwrap();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn installed_shell_rows_report_up_to_date() {
        let dir = make_temp_dir().await;
        let cat_dir = dir.join("presets/shell/proxy");
        fs::create_dir_all(&cat_dir).await.unwrap();
        fs::write(
            cat_dir.join("shine.toml"),
            b"[[files]]\nsource = \"set_proxy.sh\"\ntarget = \"setproxy\"\nneeds_source = true\npermissions = { schema_version = 1 }\n",
        )
        .await
        .unwrap();
        let script = cat_dir.join("set_proxy.sh");
        fs::write(&script, b"#!/bin/bash\necho proxy\n")
            .await
            .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut perms = fs::metadata(&script).await.unwrap().permissions();
            perms.set_mode(0o755);
            fs::set_permissions(&script, perms).await.unwrap();
        }

        let mut config = Config::new_for_test(&dir);
        config.is_external_presets = true;
        install_trusted_shell(&config, "proxy").await;

        let row = shell_row(&config, "proxy/setproxy").await;

        assert_eq!(row.status_sym, "✓");
        assert_eq!(row.status_text, "up-to-date");

        fs::remove_dir_all(&dir).await.unwrap();
    }

    #[cfg(unix)]
    async fn write_custom_shell(category: &std::path::Path, contents: &[u8]) -> PathBuf {
        fs::create_dir_all(category).await.unwrap();
        fs::write(
            category.join("shine.toml"),
            b"[[files]]\nsource = \"tool.sh\"\ntarget = \"mytool\"\npermissions = { schema_version = 1 }\n",
        )
        .await
        .unwrap();
        let source = category.join("tool.sh");
        fs::write(&source, contents).await.unwrap();
        source
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn missing_shell_command_entry_is_an_update_reason() {
        let dir = make_temp_dir().await;
        let category = dir.join("presets/shell/custom");
        write_custom_shell(&category, b"#!/bin/sh\necho same\n").await;

        let mut config = Config::new_for_test(&dir);
        config.is_external_presets = true;
        install_trusted_shell(&config, "custom").await;
        fs::remove_file(config.bin_dir().join("mytool"))
            .await
            .unwrap();

        let row = shell_row(&config, "custom/mytool").await;
        assert_eq!(row.status_text, "update available");
        assert_eq!(
            row.changes,
            vec![UpdateChange::CommandEntryMissing {
                path: config.bin_dir().join("mytool"),
            }]
        );

        fs::remove_file(config.shine_dir().join("shell-manifest.toml"))
            .await
            .unwrap();
        let row = shell_row(&config, "custom/mytool").await;
        assert!(!row.is_installed);
        assert_eq!(row.status_text, "not installed");
        assert!(row.changes.is_empty());

        fs::remove_dir_all(&dir).await.unwrap();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn external_template_shell_change_reports_update_available() {
        let dir = make_temp_dir().await;
        let cat_dir = dir.join("presets/shell/proxy");
        fs::create_dir_all(&cat_dir).await.unwrap();
        fs::write(
            cat_dir.join("shine.toml"),
            b"[[files]]\nsource = \"set_proxy.sh\"\ntarget = \"setproxy\"\nneeds_source = true\npermissions = { schema_version = 1 }\n",
        )
        .await
        .unwrap();
        let script = cat_dir.join("set_proxy.sh");
        fs::write(
            &script,
            b"#!/bin/bash\n# shine-template: true\necho @@PROXY_HOST@@\n",
        )
        .await
        .unwrap();

        let mut config = Config::new_for_test(&dir);
        config.is_external_presets = true;
        install_trusted_shell(&config, "proxy").await;

        fs::write(
            &script,
            b"#!/bin/bash\n# shine-template: true\necho changed @@PROXY_HOST@@\n",
        )
        .await
        .unwrap();

        let row = shell_row(&config, "proxy/setproxy").await;

        assert_eq!(row.status_sym, "↑");
        assert_eq!(row.status_text, "update available");

        fs::remove_dir_all(&dir).await.unwrap();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn live_raw_shell_change_stays_live_and_current() {
        let dir = make_temp_dir().await;
        let cat_dir = dir.join("presets/shell/custom");
        let source = write_custom_shell(&cat_dir, b"#!/bin/sh\necho first\n").await;

        let mut config = Config::new_for_test(&dir);
        config.is_external_presets = true;
        config.external_shell_mode = crate::config::ExternalShellMode::Live;
        fs::create_dir_all(config.bin_dir()).await.unwrap();
        crate::trust::grant_development_for_test(&config, "preset").await;
        crate::shells::handle_install_approved(&config, Some("custom"), false, true)
            .await
            .unwrap();
        fs::write(&source, b"#!/bin/sh\necho second\n")
            .await
            .unwrap();

        let row = shell_row(&config, "custom/mytool").await;
        assert_eq!(row.status_sym, "✓");
        assert_eq!(row.status_text, "live source");

        crate::trust::grant_current_for_test(&config, "preset").await;
        let row = shell_row(&config, "custom/mytool").await;
        assert_eq!(row.status_sym, "↑");
        assert_eq!(row.status_text, "development trust required");
        assert!(row.changes.iter().any(|change| matches!(
            change,
            UpdateChange::DeploymentChanged { field: "trust", .. }
        )));
        crate::shells::handle_install_approved(&config, Some("custom"), false, true)
            .await
            .expect("a fully no-op live install remains removable/reviewable without new mutation");
        fs::remove_dir_all(&dir).await.unwrap();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn live_overlay_root_rename_reports_source_relocation_without_content_change() {
        let dir = make_temp_dir().await;
        let old_overlay = dir.join("shineOverlay");
        let new_overlay = dir.join("shineOverlayTest");
        let old_category = old_overlay.join("shell/custom");
        write_custom_shell(&old_category, b"#!/bin/sh\necho same\n").await;

        let mut old_config =
            Config::new_for_test(&dir).with_presets_overlay_dir_override(Some(old_overlay.clone()));
        old_config.is_external_presets = true;
        fs::create_dir_all(old_config.presets_dir()).await.unwrap();
        old_config.external_shell_mode = crate::config::ExternalShellMode::Live;
        fs::create_dir_all(old_config.bin_dir()).await.unwrap();
        crate::trust::grant_development_for_test(&old_config, "preset").await;
        crate::shells::handle_install_approved(&old_config, Some("custom"), false, true)
            .await
            .unwrap();

        fs::rename(&old_overlay, &new_overlay).await.unwrap();
        let new_config = old_config.with_presets_overlay_dir_override(Some(new_overlay.clone()));

        let relocated = UpdateChange::SourceRelocated {
            from: old_overlay.join("shell/custom/tool.sh"),
            to: new_overlay.join("shell/custom/tool.sh"),
        };
        let trust_changed = UpdateChange::DeploymentChanged {
            field: "trust",
            from: "legacy or snapshot trust".to_string(),
            to: "development trust".to_string(),
        };
        let row = shell_row(&new_config, "custom/mytool").await;
        assert_eq!(row.status_text, "development trust required");
        assert_eq!(row.changes, [relocated.clone(), trust_changed.clone()]);

        fs::write(
            new_overlay.join("shell/custom/tool.sh"),
            b"#!/bin/sh\necho changed\n",
        )
        .await
        .unwrap();
        let row = shell_row(&new_config, "custom/mytool").await;
        assert_eq!(
            row.changes,
            [relocated, UpdateChange::ContentChanged, trust_changed]
        );

        fs::remove_dir_all(&dir).await.unwrap();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn snapshot_overlay_root_rename_with_same_bytes_stays_current() {
        let dir = make_temp_dir().await;
        let old_overlay = dir.join("shineOverlay");
        let new_overlay = dir.join("shineOverlayTest");
        let old_category = old_overlay.join("shell/custom");
        write_custom_shell(&old_category, b"#!/bin/sh\necho same\n").await;

        let mut old_config =
            Config::new_for_test(&dir).with_presets_overlay_dir_override(Some(old_overlay.clone()));
        old_config.is_external_presets = true;
        fs::create_dir_all(old_config.presets_dir()).await.unwrap();
        install_trusted_shell(&old_config, "custom").await;

        fs::rename(&old_overlay, &new_overlay).await.unwrap();
        let new_config = old_config.with_presets_overlay_dir_override(Some(new_overlay));

        let row = shell_row(&new_config, "custom/mytool").await;
        assert_eq!(row.status_text, "up-to-date");
        assert!(row.changes.is_empty());

        fs::remove_dir_all(&dir).await.unwrap();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn shell_manifest_metadata_changes_are_reported_field_by_field() {
        use crate::shells::deployment::{ShellManifest, ShellManifestEntry};
        use std::os::unix::fs::symlink;

        let dir = make_temp_dir().await;
        let category = dir.join("presets/shell/custom");
        fs::create_dir_all(&category).await.unwrap();
        fs::write(
            category.join("shine.toml"),
            b"[[files]]\nsource = \"tool.sh\"\ntarget = \"mytool\"\n",
        )
        .await
        .unwrap();
        let source = category.join("tool.sh");
        let bytes = b"#!/bin/sh\necho same\n";
        fs::write(&source, bytes).await.unwrap();

        let mut config = Config::new_for_test(&dir);
        config.is_external_presets = true;
        config.external_shell_mode = crate::config::ExternalShellMode::Live;
        fs::create_dir_all(config.bin_dir()).await.unwrap();
        symlink(&source, config.bin_dir().join("mytool")).unwrap();

        ShellManifest {
            entries: vec![ShellManifestEntry {
                cache_helpers: Default::default(),
                snapshot_digest: None,
                launcher_format: None,
                launcher_config_dir: None,

                category: "custom".to_string(),
                command: "mytool".to_string(),
                mode: crate::config::ExternalShellMode::Snapshot,
                source_path: source.clone(),
                rendered_path: config.rendered_dir().join("shell/custom/tool.sh"),
                runtime: "bun".to_string(),
                bun_dependencies: None,
                dependency_hash: None,
                transforms: vec!["template".to_string()],
                env: vec!["OLD_KEY".to_string()],
                needs_source: true,
                content_hash: crate::install_core::hash_content(bytes),
            }],
            ..ShellManifest::default()
        }
        .save(&shine_core::runtime::RealHost, &config)
        .await
        .unwrap();

        let row = shell_row(&config, "custom/mytool").await;
        assert_eq!(row.status_text, "update available");
        assert_eq!(
            row.changes,
            vec![
                UpdateChange::DeploymentChanged {
                    field: "mode",
                    from: "snapshot".to_string(),
                    to: "live".to_string(),
                },
                UpdateChange::DeploymentChanged {
                    field: "runtime",
                    from: "bun".to_string(),
                    to: "native".to_string(),
                },
                UpdateChange::DeploymentChanged {
                    field: "transforms",
                    from: "template".to_string(),
                    to: "none".to_string(),
                },
                UpdateChange::DeploymentChanged {
                    field: "env",
                    from: "OLD_KEY".to_string(),
                    to: "none".to_string(),
                },
                UpdateChange::DeploymentChanged {
                    field: "needs source",
                    from: "true".to_string(),
                    to: "false".to_string(),
                },
            ]
        );

        fs::remove_dir_all(&dir).await.unwrap();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn external_bun_lock_change_reports_update_available() {
        let dir = make_temp_dir().await;
        let category = dir.join("presets/shell/custom");
        fs::create_dir_all(&category).await.unwrap();
        fs::write(
            category.join("shine.toml"),
            b"[[files]]\nsource = \"tool.ts\"\ntarget = \"mytool\"\nruntime = \"bun\"\npermissions = { schema_version = 1 }\n",
        )
        .await
        .unwrap();
        fs::write(category.join("tool.ts"), b"import 'zod'\n")
            .await
            .unwrap();
        fs::write(
            category.join("package.json"),
            b"{\"dependencies\":{\"zod\":\"4.0.0\"}}",
        )
        .await
        .unwrap();
        fs::write(category.join("bun.lock"), b"lockfileVersion = 1\n")
            .await
            .unwrap();
        let mut config = Config::new_for_test(&dir);
        config.is_external_presets = true;
        install_trusted_shell(&config, "custom").await;

        fs::write(
            category.join("bun.lock"),
            b"lockfileVersion = 1\n# dependency changed\n",
        )
        .await
        .unwrap();
        let row = shell_row(&config, "custom/mytool").await;
        assert_eq!(row.status_text, "update available");
        assert!(row.changes.iter().any(|change| matches!(
            change,
            UpdateChange::DeploymentChanged {
                field: "dependency lock",
                ..
            }
        )));

        fs::remove_dir_all(&dir).await.unwrap();
    }

    #[tokio::test]
    async fn embedded_bun_source_change_reports_update_available() {
        let dir = make_temp_dir().await;
        let config = Config::new_for_test(&dir);
        fs::create_dir_all(config.presets_dir()).await.unwrap();
        fs::create_dir_all(config.bin_dir()).await.unwrap();

        crate::shells::handle_install_approved(&config, Some("agent"), false, true)
            .await
            .unwrap();

        let extracted = config.presets_dir().join("shell/agent/cc.ts");
        fs::write(&extracted, b"// stale extracted ccenv\n")
            .await
            .unwrap();

        let row = shell_row(&config, "agent/ccenv").await;

        assert_eq!(row.status_sym, "↑");
        assert_eq!(row.status_text, "update available");

        fs::remove_dir_all(&dir).await.unwrap();
    }

    #[tokio::test]
    async fn embedded_shell_source_rename_reports_update_available() {
        let dir = make_temp_dir().await;
        let mut config = install_old_ccenv(&dir).await;

        config.is_external_presets = false;
        let row = shell_row(&config, "agent/ccenv").await;

        assert_eq!(row.status_sym, "↑");
        assert_eq!(row.status_text, "update available");

        fs::remove_dir_all(&dir).await.unwrap();
    }

    #[tokio::test]
    async fn external_shell_runtime_and_source_change_reports_update_available() {
        let dir = make_temp_dir().await;
        let config = install_old_ccenv(&dir).await;
        let cat_dir = config.presets_dir().join("shell/agent");

        fs::write(
            cat_dir.join("shine.toml"),
            b"[[files]]\nsource = \"cc.ts\"\ntarget = \"ccenv\"\nruntime = \"bun\"\nplatforms = [\"unix\", \"windows\"]\npermissions = { schema_version = 1 }\n",
        )
        .await
        .unwrap();
        fs::write(cat_dir.join("cc.ts"), b"console.log('new ccenv');\n")
            .await
            .unwrap();

        let row = shell_row(&config, "agent/ccenv").await;

        assert_eq!(row.status_sym, "↑");
        assert_eq!(row.status_text, "update available");

        fs::remove_dir_all(&dir).await.unwrap();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn shell_env_change_reports_update_available() {
        let dir = make_temp_dir().await;
        let cat_dir = dir.join("presets/shell/proxy");
        fs::create_dir_all(&cat_dir).await.unwrap();
        fs::write(
            cat_dir.join("shine.toml"),
            b"[[files]]\nsource = \"set_proxy.sh\"\ntarget = \"setproxy\"\nneeds_source = true\npermissions = { schema_version = 1, environment = [{ name = \"PROXY_NO_PROXY\", sensitivity = \"plain\" }] }\n",
        )
        .await
        .unwrap();
        fs::write(
            cat_dir.join("set_proxy.sh"),
            b"#!/bin/bash\n# shine-template: true\nPROXY_NO_PROXY=\"@@PROXY_NO_PROXY@@\"\n",
        )
        .await
        .unwrap();

        let mut config = Config::new_for_test(&dir);
        config.is_external_presets = true;
        install_trusted_shell(&config, "proxy").await;

        config.env.insert(
            "PROXY_NO_PROXY".to_string(),
            "localhost,127.0.0.1,::1,.local".to_string(),
        );

        let row = shell_row(&config, "proxy/setproxy").await;

        assert_eq!(row.status_sym, "↑");
        assert_eq!(row.status_text, "update available");

        fs::remove_dir_all(&dir).await.unwrap();
    }

    #[tokio::test]
    async fn category_list_mode_aggregates_explicit_app_files() {
        let dir = make_temp_dir().await;
        let config = Config::new_for_test(&dir);
        fs::create_dir_all(config.shine_dir()).await.unwrap();

        let category = AppCategory {
            secret_files: Vec::new(),
            name: "ghostty".to_string(),
            description: Some("Ghostty terminal configuration.".to_string()),
            destination_root: Some(dir.join(".config/ghostty").display().to_string()),
            files: vec![
                AppFile {
                    source_rel: PathBuf::from("config.ghostty"),
                    target_rel: PathBuf::from("config.ghostty"),
                    destination_root: None,
                    description: None,
                    display_name: None,
                    legacy_dest_annotation: None,
                    transforms: vec![],
                    install_strategy: AppInstallStrategy::Copy,
                    requires_admin: false,
                    restart_hint: None,
                    generator: None,
                },
                AppFile {
                    source_rel: PathBuf::from("themes/shine-light"),
                    target_rel: PathBuf::from("themes/shine-light"),
                    destination_root: None,
                    description: None,
                    display_name: None,
                    legacy_dest_annotation: None,
                    transforms: vec!["template".to_string()],
                    install_strategy: AppInstallStrategy::Copy,
                    requires_admin: false,
                    restart_hint: None,
                    generator: None,
                },
            ],
            list_mode: AppListMode::Category,
            post_upgrade: Vec::new(),
            post_install: Vec::new(),
            uses_metadata: true,
            has_explicit_files: true,
            artifact: None,
            permissions: None,
            metadata_schema_version: 2,
            metadata_is_overlay: false,
        };

        let mut service = crate::core_runtime::frontend_from_config(&config)
            .await
            .unwrap();
        let (rows, _, _) = build_app_rows_with_lifecycle_options(&mut service, &[category], false)
            .await
            .unwrap();

        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].label, "ghostty");
        assert_eq!(rows[0].simple_label, "ghostty");
        assert_eq!(rows[0].dest.as_deref(), Some("~/.config/ghostty"));
        assert_eq!(rows[0].file_status, FileStatus::NotInstalled);

        fs::remove_dir_all(&dir).await.unwrap();
    }

    #[tokio::test]
    async fn file_list_mode_keeps_file_labels_for_multi_file_app_simple_list() {
        let dir = make_temp_dir().await;
        let mut config = Config::new_for_test(&dir);
        config.is_external_presets = true;
        fs::create_dir_all(config.shine_dir()).await.unwrap();
        let preset = config.presets_dir().join("app/sample");
        fs::create_dir_all(&preset).await.unwrap();
        fs::write(
            preset.join("shine.toml"),
            format!(
                "metadata_schema_version = 2\nlist_mode = 'files'\ndest = {:?}\n[[files]]\nsource = \"config.toml\"\n[[files]]\nsource = \"theme.toml\"\n",
                dir.join(".config/sample").display().to_string()
            ),
        )
        .await
        .unwrap();
        fs::write(preset.join("config.toml"), b"config\n")
            .await
            .unwrap();
        fs::write(preset.join("theme.toml"), b"theme\n")
            .await
            .unwrap();

        let mut service = crate::core_runtime::frontend_from_config(&config)
            .await
            .unwrap();
        let categories = service.runtime().app_categories(Some("sample")).unwrap();
        let (rows, _, _) = build_app_rows_with_lifecycle_options(&mut service, &categories, false)
            .await
            .unwrap();

        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].label, "sample/config.toml");
        assert_eq!(rows[0].simple_label, "sample/config.toml");
        assert_eq!(rows[1].label, "sample/theme.toml");
        assert_eq!(rows[1].simple_label, "sample/theme.toml");

        fs::remove_dir_all(&dir).await.unwrap();
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn windows_docker_engine_row_uses_engine_destination() {
        let _guard = env_lock();
        let dir = make_temp_dir().await;
        // SAFETY: env_lock() serialises all env-mutation tests in this module,
        // preventing concurrent writes to the process environment from other test threads.
        unsafe { std::env::set_var("HOME", dir.to_str().unwrap()) };
        let config = Config::new_for_test(&dir);
        fs::create_dir_all(config.shine_dir()).await.unwrap();

        let categories = crate::apps::load_embedded_categories(Some("docker-engine")).unwrap();
        let mut service = crate::core_runtime::frontend_from_config(&config)
            .await
            .unwrap();
        let (rows, _, _) = build_app_rows_with_lifecycle_options(&mut service, &categories, false)
            .await
            .unwrap();

        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].label, "docker-engine/daemon.jsonc");
        assert_eq!(rows[0].simple_label, "docker-engine");
        assert_eq!(rows[0].file_status, FileStatus::NotInstalled);
        assert_eq!(rows[0].dest.as_deref(), Some("~/.docker/daemon.json"));

        // SAFETY: same env_lock() guard as above.
        unsafe { std::env::remove_var("HOME") };
        fs::remove_dir_all(&dir).await.unwrap();
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn windows_docker_desktop_row_uses_forward_slash_destination() {
        let _guard = env_lock();
        let dir = make_temp_dir().await;
        // SAFETY: env_lock() serialises all env-mutation tests in this module,
        // preventing concurrent writes to the process environment from other test threads.
        unsafe { std::env::set_var("HOME", dir.to_str().unwrap()) };
        let config = Config::new_for_test(&dir);
        fs::create_dir_all(config.shine_dir()).await.unwrap();

        let categories = crate::apps::load_embedded_categories(Some("docker-desktop")).unwrap();
        let mut service = crate::core_runtime::frontend_from_config(&config)
            .await
            .unwrap();
        let (rows, _, _) = build_app_rows_with_lifecycle_options(&mut service, &categories, false)
            .await
            .unwrap();

        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].label, "docker-desktop/settings-store.jsonc");
        assert_eq!(rows[0].simple_label, "docker-desktop");
        assert_eq!(rows[0].file_status, FileStatus::NotInstalled);
        assert_eq!(
            rows[0].dest.as_deref(),
            Some("~/AppData/Roaming/Docker/settings-store.json")
        );

        // SAFETY: same env_lock() guard as above.
        unsafe { std::env::remove_var("HOME") };
        fs::remove_dir_all(&dir).await.unwrap();
    }
}
