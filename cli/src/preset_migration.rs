//! Reviewed CLI adapter for Preset source migration.

use crate::commands::PresetReportFormat;
use crate::config::discover_migration_paths;
use crate::{core_runtime, persist};
use anyhow::{Context, Result, bail};
use serde::Serialize;
use shine_core::runtime::{
    MissingPresetRoots, PresetDiagnosticSeverity, PresetMigrationBaseline,
    PresetMigrationDiagnosticV1, PresetMigrationEdit, PresetMigrationPlan,
    PresetMigrationSeverityV1, PresetMigrationStatusV1, PresetSnapshot, PresetSnapshotRequest,
    PresetSnapshotSource, RealHost, capture_embedded_preset_snapshot,
    capture_preset_snapshot_with_policy, plan_preset_migration, sha256,
    validate_preset_migration_candidate,
};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::io::IsTerminal;
use std::path::{Path, PathBuf};

mod apply;
mod assessment;
mod discovery;
mod render;
use apply::*;
use assessment::*;
pub(crate) use discovery::canonical_source_root;
use discovery::{MigrationInputs, migration_inputs};
use render::*;
pub use render::{compatibility_failure_message, compatibility_required, print_compatibility};

pub async fn handle_migrate(
    path: Option<&Path>,
    dry_run: bool,
    yes: bool,
    format: PresetReportFormat,
) -> Result<bool> {
    if format == PresetReportFormat::Json && !dry_run && !yes {
        bail!("`shine preset migrate --format json` requires --dry-run or --yes");
    }

    let MigrationInputs {
        snapshot,
        scope,
        selected,
        shine_dir,
        managed_overlay,
    } = migration_inputs(path).await?;
    let current = capture_embedded_preset_snapshot(core_runtime::embedded_preset_files());
    let legacy = legacy_metadata_hashes();
    let mut plan = plan_preset_migration(
        &snapshot,
        scope,
        selected.as_ref(),
        Some(PresetMigrationBaseline {
            current: &current,
            legacy_metadata_sha256: &legacy,
        }),
    );
    validate_candidate(&snapshot, &mut plan).await?;
    let display_edits = plan.edits.clone();
    if let Some(root) = managed_overlay.as_deref() {
        mark_managed_overlay_read_only(&mut plan, root);
    }

    if format == PresetReportFormat::Text {
        print_text(&plan, &snapshot, path.is_none());
        print_diffs(&display_edits, managed_overlay.as_deref());
    }
    if dry_run {
        if format == PresetReportFormat::Json {
            println!("{}", serde_json::to_string_pretty(&plan.report)?);
        }
        return Ok(plan.report.summary.blockers == 0);
    }

    if plan.edits.is_empty() {
        if format == PresetReportFormat::Json {
            println!("{}", serde_json::to_string_pretty(&plan.report)?);
        }
        return Ok(plan.report.summary.blockers == 0);
    }
    if !yes {
        if !(std::io::stdin().is_terminal() && std::io::stdout().is_terminal()) {
            bail!("Preset migration approval requires an interactive terminal or explicit --yes");
        }
        let approved = dialoguer::Confirm::new()
            .with_prompt("Apply this Preset migration?")
            .default(false)
            .interact()?;
        if !approved {
            bail!("Preset migration was not approved; no changes were made");
        }
    }

    let sources = ReviewedSources::new(path, &snapshot, managed_overlay.as_deref(), &plan.edits);
    let backup = create_backup_set(&shine_dir, &plan.edits, &sources).await?;
    plan.report.backup_set = backup
        .file_name()
        .and_then(|name| name.to_str())
        .map(|name| format!("preset-migration-backups/{name}"));
    if let Err(error) = apply_edits(&plan.edits, &sources).await {
        bail!(
            "Preset migration stopped; backup retained at {}: {error:#}",
            backup.display()
        );
    }
    plan.report.status = if plan.report.summary.blockers > 0 {
        PresetMigrationStatusV1::PartiallyApplied
    } else {
        PresetMigrationStatusV1::Applied
    };
    if format == PresetReportFormat::Json {
        println!("{}", serde_json::to_string_pretty(&plan.report)?);
    } else {
        println!();
        println!("Migrated {} Preset metadata file(s).", plan.edits.len());
        println!(
            "Backup: {}",
            crate::output::escape_controls(&backup.display().to_string())
        );
        if plan.report.summary.blockers > 0 {
            println!(
                "Manual migration is still required for {} blocker(s).",
                plan.report.summary.blockers
            );
        }
    }
    Ok(plan.report.summary.blockers == 0)
}

pub async fn active_compatibility_plan(target: Option<&str>) -> Result<PresetMigrationPlan> {
    let inputs = discovery::compatibility_inputs().await?;
    compatibility_from_snapshot(&inputs.snapshot, inputs.managed_overlay.as_slice(), target).await
}

fn app_shell_categories_named(snapshot: &PresetSnapshot, name: &str) -> BTreeSet<String> {
    ["app", "shell"]
        .into_iter()
        .map(|kind| format!("{kind}/{name}"))
        .filter(|target| {
            let prefix = format!("{target}/");
            snapshot.paths().any(|path| path.starts_with(&prefix))
        })
        .collect()
}

/// Carry the selected namespace into upgrade planning as well as migration assessment.
pub(crate) async fn prepare_upgrade_target(
    config: &crate::config::Config,
    target: Option<&str>,
) -> Result<(Option<String>, PresetMigrationPlan)> {
    let inputs = discovery::compatibility_inputs().await?;
    let canonical = match target {
        Some(name) if !name.contains('/') => {
            if name.trim().is_empty() {
                bail!("upgrade target must not be empty");
            }
            let mut candidates = app_shell_categories_named(&inputs.snapshot, name).into_iter();
            // An unambiguous legacy category can require migration before its metadata parses.
            match (candidates.next(), candidates.next()) {
                (Some(target), None) => Some(target),
                _ => {
                    let (kind, category) = crate::shim::resolve_preset_kind(config, name).await?;
                    let namespace = match kind {
                        crate::shim::PresetKind::App => "app",
                        crate::shim::PresetKind::Shell => "shell",
                    };
                    Some(format!("{namespace}/{category}"))
                }
            }
        }
        _ => target.map(str::to_owned),
    };
    let plan = compatibility_from_snapshot(
        &inputs.snapshot,
        inputs.managed_overlay.as_slice(),
        canonical.as_deref(),
    )
    .await?;
    Ok((canonical, plan))
}

pub(crate) fn qualified_app_shell_category(target: &str) -> Option<String> {
    let (kind @ ("app" | "shell"), rest) = target.split_once('/')? else {
        return None;
    };
    let category = rest.split('/').next()?;
    Some(format!("{kind}/{category}"))
}

pub(crate) async fn compatibility_from_snapshot(
    snapshot: &PresetSnapshot,
    managed_roots: &[PathBuf],
    target: Option<&str>,
) -> Result<PresetMigrationPlan> {
    let selected = if let Some(target) = target {
        let canonical = if target.starts_with("sys/") {
            let os_id = crate::sys::detect_os_id().await?;
            BTreeSet::from([format!("sys/{os_id}")])
        } else if let Some(category) = qualified_app_shell_category(target) {
            BTreeSet::from([category])
        } else {
            let categories = app_shell_categories_named(snapshot, target);
            if categories.len() == 1 {
                categories
            } else {
                let sys_categories = sys_categories_for_item(snapshot, target);
                if sys_categories.is_empty() {
                    BTreeSet::from([target.to_string()])
                } else {
                    sys_categories
                }
            }
        };
        Some(canonical)
    } else {
        None
    };
    compatibility_for_categories(snapshot, managed_roots, selected.as_ref()).await
}

pub(crate) async fn compatibility_for_categories(
    snapshot: &PresetSnapshot,
    managed_roots: &[PathBuf],
    selected: Option<&BTreeSet<String>>,
) -> Result<PresetMigrationPlan> {
    let current = capture_embedded_preset_snapshot(core_runtime::embedded_preset_files());
    let legacy = legacy_metadata_hashes();
    let mut plan = plan_preset_migration(
        snapshot,
        "active",
        selected,
        Some(PresetMigrationBaseline {
            current: &current,
            legacy_metadata_sha256: &legacy,
        }),
    );
    validate_candidate(snapshot, &mut plan).await?;
    for root in managed_roots {
        mark_managed_overlay_read_only(&mut plan, root);
    }
    Ok(plan)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::{Cli, Commands, PresetCommands};
    use crate::test_support::{env_lock, make_temp_dir};
    use clap::Parser;
    use shine_core::runtime::PresetSourceKind;

    #[test]
    fn migration_notices_encode_fields_without_changing_report_or_candidates() {
        let category = "demo\nFORGED\r\t\u{1b}";
        let logical = format!("app/{category}/shine.toml");
        let original = format!(
            "dest = '~/.demo'\npost_install = {{ command = 'shine', args = ['app', 'artifact', 'apply', {}] }}\n[artifact]\nscript = 'build.ts'\n",
            toml::Value::String(category.into())
        );
        let snapshot = PresetSnapshot::builder(PresetSourceKind::External)
            .base_root(std::env::temp_dir())
            .file(&logical, original.as_bytes().to_vec())
            .file(format!("app/{category}/build.ts"), b"// inert".to_vec())
            .build();
        let plan = plan_preset_migration(&snapshot, "active", None, None);
        assert_eq!(plan.edits.len(), 1);
        assert!(compatibility_required(&plan));
        let report = serde_json::to_value(&plan.report).unwrap();
        let candidate = plan.edits[0].candidate.clone();
        for text in [
            compatibility_text(&plan),
            migration_text(&plan, &snapshot, true),
        ] {
            assert!(!text.contains(['\r', '\t', '\u{1b}']), "{text:?}");
            assert!(!text.contains("\nFORGED"), "{text:?}");
            assert!(text.contains(r"app/demo\nFORGED\r\t\u{1b}"), "{text:?}");
        }
        let text = migration_text(&plan, &snapshot, false);
        assert!(text.contains("original category (control characters; copyable command omitted)"));
        assert!(!text.contains("`shine app artifact apply"));
        assert_eq!(serde_json::to_value(&plan.report).unwrap(), report);
        assert_eq!(plan.edits[0].candidate, candidate);
        assert_eq!(report["files"][0]["target"], logical);
        assert_eq!(plan.edits[0].original, original.as_bytes());
    }

    #[test]
    fn migrate_cli_parses_review_flags_and_rejects_yes_with_dry_run() {
        let cli = Cli::try_parse_from([
            "shine",
            "preset",
            "migrate",
            "presets/app/demo",
            "--dry-run",
            "--format",
            "json",
        ])
        .unwrap();
        assert!(matches!(
            cli.command,
            Commands::Preset {
                command: PresetCommands::Migrate {
                    path: Some(_),
                    dry_run: true,
                    yes: false,
                    format: PresetReportFormat::Json,
                }
            }
        ));
        assert!(Cli::try_parse_from(["shine", "preset", "migrate", "--dry-run", "--yes"]).is_err());
    }

    #[test]
    fn managed_overlay_candidates_are_diagnostic_only() {
        let root = Path::new("/managed-overlay");
        let snapshot = PresetSnapshot::builder(shine_core::runtime::PresetSourceKind::Embedded)
            .file(
                "app/demo/shine.toml",
                b"metadata_schema_version = 2\ndest = '~/.demo'\n[permissions]\nschema_version = 1\n"
                    .to_vec(),
            )
            .overlay_root(root)
            .overlay_file(
                "app/demo/shine.toml",
                LEGACY_APP_METADATA.to_vec(),
            )
            .overlay_file("app/demo/config.toml", Vec::new())
            .build();
        let mut plan = plan_preset_migration(&snapshot, "active", None, None);
        assert_eq!(plan.edits.len(), 1);

        mark_managed_overlay_read_only(&mut plan, root);

        assert!(plan.edits.is_empty());
        assert!(plan.report.diagnostics.iter().any(|item| {
            item.code == "managed_overlay_read_only"
                && item.source_layer.as_deref() == Some("overlay")
        }));
        let output = migration_text(&plan, &snapshot, true);
        assert!(output.contains("upstream checkout"));
        assert!(output.contains("shine preset pull"));
        assert!(
            output.contains("Commit and push the upstream changes to the configured remote branch")
        );
        assert!(!output.contains("Edit: /managed-overlay"));
    }

    #[test]
    fn migration_diff_handles_crlf_without_hiding_controls_or_changing_bytes() {
        let root = std::env::temp_dir().join("managed-overlay");
        let mut edit = PresetMigrationEdit {
            logical_path: "shell/demo\nFORGED/shine.toml".into(),
            physical_path: root.join("shell/demo/shine.toml"),
            source_layer: "overlay".into(),
            operations: vec!["structure_env_declarations".into()],
            original: b"same\r\nold\rtab\t\x1b\r\n".to_vec(),
            candidate: Some(b"same\r\nnew\rtab\t\x1b\r\n".to_vec()),
        };
        let original = edit.original.clone();
        let candidate = edit.candidate.clone();
        let output = migration_diff(&edit, Some(&root));
        assert!(output.contains(
            "Preview only: update the upstream checkout; this managed overlay will not be changed."
        ));
        assert!(output.contains("Line endings: CRLF (displayed as LF)."));
        assert!(output.contains(" same\n"), "{output:?}");
        assert!(!output.contains("-same"), "{output:?}");
        assert!(output.contains(r"-old\rtab\t\u{1b}"), "{output:?}");
        assert!(output.contains(r"+new\rtab\t\u{1b}"), "{output:?}");
        assert!(output.contains(r"--- a/shell/demo\nFORGED/shine.toml"));
        assert!(!output.contains(['\r', '\t', '\u{1b}']));
        assert!(!output.contains("\nFORGED"));
        assert_eq!(edit.original, original);
        assert_eq!(edit.candidate, candidate);
        assert!(!migration_diff(&edit, None).contains("Preview only"));

        // A standalone final CR must remain visible, including the missing-LF marker.
        edit.original = b"old\r".to_vec();
        edit.candidate = Some(b"new\r".to_vec());
        let output = migration_diff(&edit, None);
        assert!(
            output.contains("-old\\r\n\\ No newline at end of file"),
            "{output:?}"
        );
        assert!(
            output.contains("+new\\r\n\\ No newline at end of file"),
            "{output:?}"
        );
        assert!(!output.contains("Line endings:"));
    }

    #[test]
    fn targeted_sys_compatibility_selects_only_the_item_category() {
        let snapshot = PresetSnapshot::builder(shine_core::runtime::PresetSourceKind::External)
            .file(
                "sys/macos/shine.toml",
                b"version = 2\n[[items]]\nid = 'one'\n".to_vec(),
            )
            .file(
                "sys/ubuntu/shine.toml",
                b"version = 2\n[[items]]\nid = 'two'\n".to_vec(),
            )
            .build();

        assert_eq!(
            sys_categories_for_item(&snapshot, "two"),
            BTreeSet::from(["sys/ubuntu".to_string()])
        );
    }

    #[test]
    fn shell_commands_without_optional_capability_statements_need_no_remediation() {
        for (root, commands) in [
            ("/presets", &["open"][..]),
            ("/preset root", &["open", "close"][..]),
        ] {
            let mut snapshot = PresetSnapshot::builder(PresetSourceKind::External).base_root(root);
            let mut metadata = String::new();
            for command in commands {
                writeln!(
                    metadata,
                    "[[files]]\nsource = '{command}.sh'\ntarget = '{command}-chrome'"
                )
                .unwrap();
                snapshot = snapshot.file(format!("shell/chrome/{command}.sh"), Vec::new());
            }
            let snapshot = snapshot
                .file("shell/chrome/shine.toml", metadata.into_bytes())
                .build();
            let plan = plan_preset_migration(&snapshot, "active", None, None);
            let output = migration_text(&plan, &snapshot, true);
            assert!(compatibility_text(&plan).is_empty());
            assert!(!compatibility_required(&plan));
            assert!(output.contains("0 blockers · 0 automatic changes · 0 advisories"));
            assert!(!output.contains("shine preset validate"));
            assert!(!output.contains("shine trust"));
        }
    }

    #[test]
    fn executable_code_without_capability_tables_needs_no_metadata_migration() {
        let snapshot = PresetSnapshot::builder(shine_core::runtime::PresetSourceKind::External)
            .base_root("/presets")
            .file(
                "app/demo/shine.toml",
                b"dest = '~/.demo'\n[artifact]\nscript = 'build.ts'\n".to_vec(),
            )
            .file("app/demo/build.ts", Vec::new())
            .file(
                "sys/ubuntu/shine.toml",
                b"version = 2\n[[items]]\nid = 'scripted'\ninstall = { kind = 'script', path = 'install.sh' }\n\n[[items]]\nid = 'package-only'\ninstall = { kind = 'package', provider = 'apt', package = 'demo' }\n".to_vec(),
            )
            .file("sys/ubuntu/install.sh", Vec::new())
            .build();
        let plan = plan_preset_migration(&snapshot, "active", None, None);

        let output = migration_text(&plan, &snapshot, true);

        assert!(output.contains("0 blockers · 1 automatic change · 0 advisories"));
        assert!(!output.contains("shine trust"));
    }

    #[test]
    fn managed_overlay_missing_capability_tables_needs_no_remediation() {
        let root = Path::new("/managed overlay");
        let snapshot = PresetSnapshot::builder(shine_core::runtime::PresetSourceKind::Embedded)
            .overlay_root(root)
            .overlay_file(
                "shell/chrome/shine.toml",
                b"[[files]]\nsource = 'open.sh'\ntarget = 'open-chrome'\n".to_vec(),
            )
            .overlay_file("shell/chrome/open.sh", Vec::new())
            .overlay_file(
                "shell/test/shine.toml",
                b"[[files]]\nsource = 'test.sh'\ntarget = 'mytool'\n".to_vec(),
            )
            .overlay_file("shell/test/test.sh", Vec::new())
            .build();
        let plan = plan_preset_migration(&snapshot, "active", None, None);

        let output = migration_text(&plan, &snapshot, true);

        assert!(output.contains("0 blockers · 0 automatic changes · 0 advisories"));
        assert!(!output.contains("upstream checkout"));
        assert!(!output.contains("shine preset pull"));
    }

    #[test]
    fn released_executable_migration_retains_external_trust_guidance() {
        let logical = "app/demo/shine.toml";
        let original = b"dest = '~/.demo'\n";
        let current = PresetSnapshot::builder(PresetSourceKind::Embedded)
            .file(logical, b"metadata_schema_version = 2\ndest = '~/.demo'\n[permissions]\nschema_version = 1\nfilesystem = [{ base = 'preset', path = 'build.ts', access = ['execute'] }]\n[artifact]\nscript = 'build.ts'\n".to_vec())
            .file("app/demo/build.ts", b"// never executed".to_vec())
            .build();
        let legacy = BTreeMap::from([(logical.to_string(), BTreeSet::from([sha256(original)]))]);
        for source in [PresetSourceKind::External, PresetSourceKind::Embedded] {
            let mut builder = PresetSnapshot::builder(source);
            if source == PresetSourceKind::External {
                builder = builder.base_root(std::env::temp_dir());
            }
            let snapshot = builder
                .file(logical, original.to_vec())
                .file("app/demo/build.ts", b"// never executed".to_vec())
                .build();
            let plan = plan_preset_migration(
                &snapshot,
                "test",
                None,
                Some(PresetMigrationBaseline {
                    current: &current,
                    legacy_metadata_sha256: &legacy,
                }),
            );
            assert_eq!(
                plan.edits.len(),
                usize::from(source == PresetSourceKind::External)
            );
            assert_eq!(
                plan.report.summary.blockers,
                usize::from(source == PresetSourceKind::Embedded)
            );
            for active in [false, true] {
                let output = migration_text(&plan, &snapshot, active);
                if source == PresetSourceKind::External {
                    assert!(
                        output.contains("`shine trust inspect app/demo`"),
                        "{output}"
                    );
                    assert!(output.contains("`shine trust grant app/demo`"), "{output}");
                    assert!(
                        output.contains(if active {
                            "After validation"
                        } else {
                            "After this source becomes active"
                        }),
                        "{output}"
                    );
                } else {
                    assert!(!output.contains("shine trust"), "{output}");
                }
                assert!(!output.contains("shine preset pull"), "{output}");
            }
        }
    }

    const LEGACY_APP_METADATA: &[u8] = b"dest = '~/.demo'\n[[files]]\nsource = 'config.toml'\n";

    async fn write_legacy_app(presets: &Path) -> PathBuf {
        let category = presets.join("app/demo");
        tokio::fs::create_dir_all(&category).await.unwrap();
        let metadata = category.join("shine.toml");
        tokio::fs::write(&metadata, LEGACY_APP_METADATA)
            .await
            .unwrap();
        tokio::fs::write(category.join("config.toml"), b"payload")
            .await
            .unwrap();
        metadata
    }

    #[tokio::test]
    #[allow(clippy::await_holding_lock)] // env_lock serializes process-global discovery state.
    async fn dry_run_is_read_only_and_apply_creates_private_backup_state() {
        let _guard = env_lock();
        let root = make_temp_dir("shine-preset-migrate").await;
        let state = root.join("state");
        let presets = root.join("source");
        let metadata = write_legacy_app(&presets).await;

        // SAFETY: env_lock serializes process-global environment mutation.
        unsafe {
            std::env::set_var("SHINE_CONFIG_DIR", &state);
            std::env::remove_var("SHINE_PRESETS");
        }

        let dry = handle_migrate(Some(&presets), true, false, PresetReportFormat::Text)
            .await
            .unwrap();
        assert!(dry);
        assert_eq!(
            tokio::fs::read(&metadata).await.unwrap(),
            LEGACY_APP_METADATA
        );
        assert!(!state.exists());

        for (format, required) in [
            (PresetReportFormat::Json, "--dry-run or --yes"),
            (PresetReportFormat::Text, "explicit --yes"),
        ] {
            let error = handle_migrate(Some(&presets), false, false, format)
                .await
                .unwrap_err();
            assert!(error.to_string().contains(required), "{error}");
            assert_eq!(
                tokio::fs::read(&metadata).await.unwrap(),
                LEGACY_APP_METADATA
            );
            assert!(!state.exists());
        }

        let applied = handle_migrate(Some(&presets), false, true, PresetReportFormat::Text)
            .await
            .unwrap();
        assert!(applied);
        let migrated = tokio::fs::read_to_string(&metadata).await.unwrap();
        assert!(migrated.contains("metadata_schema_version = 2"));
        assert!(!migrated.contains("[permissions]"));
        let backups = state.join("preset-migration-backups");
        assert!(backups.is_dir());
        let mut sets = tokio::fs::read_dir(&backups).await.unwrap();
        let backup = sets.next_entry().await.unwrap().unwrap().path();
        let manifest = tokio::fs::read_to_string(backup.join("manifest.toml"))
            .await
            .unwrap();
        assert!(manifest.contains("source_layer = \"external\""));
        assert!(!manifest.contains("source_path"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                tokio::fs::metadata(&backup)
                    .await
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o777,
                0o700
            );
        }

        drop(_guard);
        tokio::fs::remove_dir_all(root).await.unwrap();
    }

    #[tokio::test]
    #[allow(clippy::await_holding_lock)] // env_lock serializes process-global discovery state.
    async fn migration_backup_failure_prevents_source_edits_and_runtime_initialization() {
        let _guard = env_lock();
        let root = make_temp_dir("shine-migration-backup-failure").await;
        let state = root.join("state");
        let presets = root.join("source");
        let metadata = write_legacy_app(&presets).await;
        tokio::fs::create_dir_all(&state).await.unwrap();
        // A real filesystem failure at backup creation must not reach apply.
        let backup_root = state.join("preset-migration-backups");
        tokio::fs::write(&backup_root, b"occupied").await.unwrap();
        // SAFETY: the guard restores environment/cwd before releasing the shared lock.
        unsafe {
            std::env::set_var("SHINE_CONFIG_DIR", &state);
            std::env::remove_var("SHINE_PRESETS");
        }
        assert!(
            handle_migrate(Some(&presets), true, false, PresetReportFormat::Json)
                .await
                .unwrap()
        );
        let error = handle_migrate(Some(&presets), false, true, PresetReportFormat::Json)
            .await
            .unwrap_err();
        assert!(
            error.downcast_ref::<std::io::Error>().is_some(),
            "{error:#}"
        );
        assert_eq!(
            tokio::fs::read(&metadata).await.unwrap(),
            LEGACY_APP_METADATA
        );
        assert_eq!(
            tokio::fs::read(presets.join("app/demo/config.toml"))
                .await
                .unwrap(),
            b"payload"
        );
        assert_eq!(tokio::fs::read(&backup_root).await.unwrap(), b"occupied");
        let mut entries = tokio::fs::read_dir(&state).await.unwrap();
        assert_eq!(
            entries.next_entry().await.unwrap().unwrap().path(),
            backup_root
        );
        assert!(entries.next_entry().await.unwrap().is_none());
        tokio::fs::remove_dir_all(root).await.unwrap();
    }

    #[tokio::test]
    #[allow(clippy::await_holding_lock)]
    async fn backup_refuses_a_source_changed_after_review() {
        let guard = env_lock();
        let root = make_temp_dir("shine-preset-source-change").await;
        // SAFETY: env_lock restores process-global discovery settings after the test.
        unsafe {
            std::env::set_var("SHINE_CONFIG_DIR", root.join("state"));
        }
        std::env::set_current_dir(&root).unwrap();
        let source_root = root.join("base");
        let source = source_root.join("app/demo/shine.toml");
        tokio::fs::create_dir_all(source.parent().unwrap())
            .await
            .unwrap();
        let original = b"original\r\n";
        tokio::fs::write(&source, original).await.unwrap();
        let edit = PresetMigrationEdit {
            logical_path: "app/demo/shine.toml".to_string(),
            physical_path: source.clone(),
            source_layer: "external".to_string(),
            operations: vec!["test".to_string()],
            original: original.to_vec(),
            candidate: Some(b"candidate".to_vec()),
        };
        let inputs = migration_inputs(Some(&source_root)).await.unwrap();
        let sources = ReviewedSources::new(
            Some(&source_root),
            &inputs.snapshot,
            inputs.managed_overlay.as_deref(),
            std::slice::from_ref(&edit),
        );
        for current in [b"changed\r\n".as_slice(), b"original\n".as_slice()] {
            tokio::fs::write(&source, current).await.unwrap();
            let error =
                create_backup_set(&root.join("state"), std::slice::from_ref(&edit), &sources)
                    .await
                    .unwrap_err();
            assert!(error.to_string().contains("changed after review"));
            assert!(!root.join("state").exists());
            assert_eq!(tokio::fs::read(&source).await.unwrap(), current);
        }

        drop(guard);
        tokio::fs::remove_dir_all(root).await.unwrap();
    }

    #[tokio::test]
    async fn migration_candidate_validates_bun_dependencies_in_the_scripts_layer() {
        use shine_core::runtime::PresetSourceKind;
        let metadata = b"[[files]]\nsource='run.ts'\nruntime='bun'\nenv=['DEMO_VALUE=ALIAS']\n[files.permissions]\nschema_version=1\nenvironment=[{name='DEMO_VALUE',sensitivity='plain'}]\n";
        for same_layer in [false, true] {
            let mut builder = PresetSnapshot::builder(PresetSourceKind::External)
                .base_root("/base")
                .overlay_root("/overlay")
                .overlay_file("shell/demo/shine.toml", metadata.to_vec())
                .overlay_file_with_executable("shell/demo/run.ts", b"// fixture".to_vec(), true);
            builder = if same_layer {
                builder.overlay_file("shell/demo/package.json", b"{}".to_vec())
            } else {
                builder.file("shell/demo/package.json", b"{}".to_vec())
            };
            let snapshot = builder.build();
            let mut plan = plan_preset_migration(&snapshot, "test", None, None);
            assert_eq!(plan.edits.len(), 1);
            validate_candidate(&snapshot, &mut plan).await.unwrap();
            assert_eq!(plan.edits.len(), usize::from(!same_layer));
            assert_eq!(
                plan.report
                    .diagnostics
                    .iter()
                    .any(|d| d.code == "candidate_bun_dependency_policy"),
                same_layer
            );
        }
    }

    #[tokio::test]
    async fn invalid_candidate_report_omits_private_metadata() {
        let snapshot = PresetSnapshot::builder(PresetSourceKind::External)
            .base_root("/presets")
            .file(
                "app/demo/shine.toml",
                [
                    LEGACY_APP_METADATA,
                    b"requires_admin = 'private-fixture-value'\n",
                ]
                .concat(),
            )
            .file("app/demo/config.toml", Vec::new())
            .build();
        let mut plan = plan_preset_migration(&snapshot, "test", None, None);
        validate_candidate(&snapshot, &mut plan).await.unwrap();
        assert!(plan.edits.is_empty());
        assert!(
            plan.report
                .diagnostics
                .iter()
                .any(|d| d.target == "app/demo" && d.code == "candidate_invalid_metadata")
        );
        assert!(
            !serde_json::to_string(&plan.report)
                .unwrap()
                .contains("private-fixture-value")
        );
    }

    #[tokio::test]
    async fn qualified_sys_compatibility_uses_only_the_active_os() {
        let active = crate::sys::detect_os_id().await.unwrap();
        let legacy = b"version=1\n[[items]]\nid='demo'\n";
        let current = b"version=2\n[[items]]\nid='demo'\n";
        for (metadata, blocked) in [(current.as_slice(), false), (legacy.as_slice(), true)] {
            let snapshot = PresetSnapshot::builder(PresetSourceKind::External)
                .base_root("/presets")
                .file(format!("sys/{active}/shine.toml"), metadata.to_vec())
                .file("sys/inactive-os/shine.toml", legacy.to_vec())
                .build();
            let targeted = compatibility_from_snapshot(&snapshot, &[], Some("sys/demo"))
                .await
                .unwrap();
            assert_eq!(compatibility_required(&targeted), blocked);
            let global = compatibility_from_snapshot(&snapshot, &[], None)
                .await
                .unwrap();
            assert!(
                global
                    .report
                    .diagnostics
                    .iter()
                    .any(|d| d.target.starts_with("sys/inactive-os")
                        && d.code == "sys_v1_manual_migration_required")
            );
        }
    }

    #[test]
    fn report_drops_rejected_edits() {
        let snapshot = PresetSnapshot::builder(shine_core::runtime::PresetSourceKind::External)
            .base_root("/presets")
            .file("app/demo/shine.toml", LEGACY_APP_METADATA.to_vec())
            .file("app/demo/config.toml", Vec::new())
            .build();
        let mut plan = plan_preset_migration(&snapshot, "test", None, None);

        plan.edits.clear();
        sync_report_with_edits(&mut plan);

        assert!(plan.report.files.is_empty());
        assert_eq!(plan.report.summary.changes, 0);
        assert_eq!(plan.report.status, PresetMigrationStatusV1::Current);
    }
}
