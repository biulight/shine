use crate::config::Config;
use crate::presentation::{
    LifecycleReporter, PresentationEvent, TerminalInteraction, TerminalRenderer,
};
use anyhow::{Result, bail};

use super::detect::detect_os_id;
use super::execution::{
    item_outcome_lines_with_status, presentation_bold, presentation_dim, presentation_symbol,
    presentation_symbol_stderr,
};
use super::{SysItemOutcome, SysItemStatus, SysUpgradeReport};
use shine_core::lifecycle::{LifecycleOperation, LifecycleResultV1};
use shine_core::runtime::{PlanningInputVersions, SysManagedPlanRequest};

use shine_core::runtime::SysManagedAction as SysAction;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ManagedOutputMode {
    Explicit,
    Upgrade { verbose: bool },
}

impl ManagedOutputMode {
    fn is_explicit(self) -> bool {
        matches!(self, Self::Explicit)
    }

    fn show_all_outcomes(self) -> bool {
        matches!(self, Self::Explicit)
            || (matches!(self, Self::Upgrade { verbose: true })
                && crate::presentation::full_upgrade_plan())
    }
}

pub async fn handle_apply_approved(
    config: &Config,
    item: Option<&str>,
    dry_run: bool,
    yes: bool,
) -> Result<()> {
    let (report, _) = run_managed(config, item, SysAction::Apply, dry_run, yes).await?;
    if report.failed > 0 {
        bail!(
            "{} managed system configuration item(s) failed",
            report.failed
        );
    }
    Ok(())
}

pub async fn handle_uninstall_approved(
    config: &Config,
    item: &str,
    dry_run: bool,
    yes: bool,
) -> Result<()> {
    let (report, _) = run_managed(config, Some(item), SysAction::Remove, dry_run, yes).await?;
    if report.failed > 0 {
        bail!("failed to remove managed system configuration `{item}`");
    }
    Ok(())
}

pub(crate) async fn handle_upgrade_managed_with_result_prepared(
    config: &Config,
    verbose: bool,
    prepared: crate::lifecycle_plan::PreparedSysManaged,
    sep: &mut crate::output::SectionSeparator,
) -> Result<(SysUpgradeReport, LifecycleResultV1)> {
    let mut renderer = TerminalRenderer::stdio_with_separator(sep);
    run_prepared(
        config,
        SysAction::Apply,
        ManagedOutputMode::Upgrade { verbose },
        prepared,
        &mut renderer,
    )
    .await
}

async fn run_managed(
    config: &Config,
    requested: Option<&str>,
    action: SysAction,
    dry_run: bool,
    yes: bool,
) -> Result<(SysUpgradeReport, LifecycleResultV1)> {
    let mut renderer = TerminalRenderer::stdio();
    let os_id = detect_os_id().await?;
    let operation = match action {
        SysAction::Remove => LifecycleOperation::Uninstall,
        SysAction::Apply => LifecycleOperation::Install,
    };
    let plan_request = SysManagedPlanRequest {
        skip_admin: false,
        operation,
        os_id: os_id.clone(),
        target: requested.map(str::to_string),
        input_versions: PlanningInputVersions::default(),
    };
    if !dry_run {
        let plan = crate::lifecycle_plan::LifecyclePlanRequest::sys(plan_request, config);
        let reviewed = crate::lifecycle_plan::review_plans(config, [plan], yes)
            .await?
            .remove(0);
        let prepared = crate::lifecycle_plan::PreparedSysManaged::prepare(config, reviewed).await?;
        return run_prepared(
            config,
            action,
            ManagedOutputMode::Explicit,
            prepared,
            &mut renderer,
        )
        .await;
    }

    let runtime = if crate::lifecycle_plan::legacy_removal(config, &plan_request).await? {
        crate::core_runtime::sys_records(config).await?
    } else if operation == LifecycleOperation::Uninstall {
        crate::core_runtime::from_config_for_cleanup(config).await?
    } else {
        crate::core_runtime::from_config(config).await?
    };
    let mut observer = ManagedObserver {
        reporter: &mut renderer,
        action,
        dry_run,
        started: false,
        show_item_progress: true,
    };
    let core = runtime
        .preview_managed_sys(
            shine_core::runtime::SysManagedRequest {
                os_id,
                target: requested.map(str::to_string),
                action,
                dry_run,
                operation,
            },
            &mut TerminalInteraction,
            &mut observer,
        )
        .await?;

    finish_managed_report(core, ManagedOutputMode::Explicit, &mut observer)
}

async fn run_prepared(
    config: &Config,
    action: SysAction,
    output_mode: ManagedOutputMode,
    prepared: crate::lifecycle_plan::PreparedSysManaged,
    reporter: &mut dyn LifecycleReporter,
) -> Result<(SysUpgradeReport, LifecycleResultV1)> {
    let mut observer = ManagedObserver {
        reporter,
        action,
        dry_run: false,
        started: false,
        show_item_progress: output_mode.show_all_outcomes(),
    };
    let core = prepared
        .execute(
            config,
            shine_core::frontend::ExecutionOptions::default(),
            &mut observer,
            &mut TerminalInteraction,
        )
        .await?;
    finish_managed_report(core, output_mode, &mut observer)
}

fn finish_managed_report(
    core: shine_core::runtime::SysManagedReport,
    output_mode: ManagedOutputMode,
    observer: &mut ManagedObserver<'_>,
) -> Result<(SysUpgradeReport, LifecycleResultV1)> {
    if core.items.is_empty() && output_mode.is_explicit() {
        observer
            .reporter
            .emit(PresentationEvent::stdout(presentation_dim(
                "No managed system configuration items selected.",
            )));
    }
    let show_all = output_mode.show_all_outcomes();
    let visible = core.items.iter().filter(|outcome| {
        should_print_managed_outcome(show_all, outcome.status)
            && !(matches!(output_mode, ManagedOutputMode::Upgrade { verbose: false })
                && outcome.status == SysItemStatus::Updated
                && outcome.logs.is_empty())
    });
    let label_width = visible
        .clone()
        .map(|outcome| console::measure_text_width(&crate::output::escape_controls(&outcome.label)))
        .max()
        .unwrap_or(0)
        .max(14);
    for outcome in visible {
        observer.begin();
        emit_item_outcome(
            observer.reporter,
            outcome,
            label_width,
            observer.action,
            observer.dry_run,
        );
    }
    Ok((core.summary, core.lifecycle))
}

struct ManagedObserver<'a> {
    reporter: &'a mut dyn LifecycleReporter,
    action: SysAction,
    dry_run: bool,
    started: bool,
    show_item_progress: bool,
}

impl ManagedObserver<'_> {
    fn begin(&mut self) {
        if self.started {
            return;
        }
        self.reporter.emit(PresentationEvent::SectionStart);
        self.reporter
            .emit(PresentationEvent::stdout(presentation_bold(
                &managed_header(self.action, self.dry_run),
            )));
        self.started = true;
    }
}

impl shine_core::runtime::RuntimeObserver for ManagedObserver<'_> {
    fn emit(&mut self, event: shine_core::runtime::RuntimeEvent) {
        match event {
            shine_core::runtime::RuntimeEvent::Progress {
                code: "sys_managed_item",
                target,
            } if self.show_item_progress => {
                self.begin();
                self.reporter.emit(PresentationEvent::stdout(format!(
                    "  {} {}",
                    presentation_symbol("•"),
                    crate::output::escape_controls(&target)
                )));
            }
            shine_core::runtime::RuntimeEvent::Warning { detail, .. } => {
                self.begin();
                self.reporter.emit(PresentationEvent::stderr(format!(
                    "  {} {detail}",
                    presentation_symbol_stderr("✗")
                )));
            }
            _ => {}
        }
    }
}
fn emit_item_outcome(
    reporter: &mut dyn LifecycleReporter,
    outcome: &SysItemOutcome,
    label_width: usize,
    action: SysAction,
    dry_run: bool,
) {
    let (symbol, status) = managed_outcome_status(outcome.status, action, dry_run);
    for line in item_outcome_lines_with_status(outcome, label_width, symbol, status) {
        reporter.emit(PresentationEvent::stdout(line));
    }
}

fn managed_header(action: SysAction, dry_run: bool) -> String {
    let title = match action {
        SysAction::Apply => "Managed System Configs",
        SysAction::Remove => "Remove Managed System Config",
    };
    if dry_run {
        format!("{title} (dry-run)")
    } else {
        title.to_string()
    }
}

fn managed_outcome_status(
    status: SysItemStatus,
    action: SysAction,
    dry_run: bool,
) -> (&'static str, &'static str) {
    if action == SysAction::Remove && status == SysItemStatus::AlreadyInstalled {
        return if dry_run {
            ("→", "would clear stale installation record")
        } else {
            ("✓", "cleared stale installation record")
        };
    }
    if !dry_run && status == SysItemStatus::NeedsAction {
        return ("!", "preserved");
    }
    if status == SysItemStatus::Updated {
        return match (action, dry_run) {
            (SysAction::Apply, true) => ("→", "would update"),
            (SysAction::Remove, true) => ("→", "would remove"),
            (SysAction::Remove, false) => ("✓", "removed"),
            (SysAction::Apply, false) => ("✓", "updated"),
        };
    }
    (
        super::execution::status_symbol(status),
        super::execution::status_text(status),
    )
}

fn should_print_managed_outcome(show_all: bool, status: SysItemStatus) -> bool {
    show_all
        || !matches!(
            status,
            SysItemStatus::AlreadyInstalled | SysItemStatus::Skipped
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use crate::test_support::RecordingReporter;
    use shine_core::lifecycle::LifecycleEffect;
    use shine_core::runtime::SYS_MANIFEST_FILE;
    use std::path::PathBuf;
    use tokio::fs;

    #[test]
    fn managed_output_distinguishes_previews_from_execution() {
        for (action, dry_run, header, expected_row) in [
            (
                SysAction::Remove,
                true,
                "Remove Managed System Config (dry-run)",
                "  → Private split DNS would remove      remove split DNS for biulight.internal",
            ),
            (
                SysAction::Remove,
                false,
                "Remove Managed System Config",
                "  ✓ Private split DNS removed           remove split DNS for biulight.internal",
            ),
            (
                SysAction::Apply,
                true,
                "Managed System Configs (dry-run)",
                "  → Private split DNS would update      biulight.internal -> 10.0.0.53",
            ),
            (
                SysAction::Apply,
                false,
                "Managed System Configs",
                "  ✓ Private split DNS updated           biulight.internal -> 10.0.0.53",
            ),
        ] {
            let detail = if action == SysAction::Remove {
                "remove split DNS for biulight.internal"
            } else {
                "biulight.internal -> 10.0.0.53"
            };
            // Explicit padding/columns keep the expectations independent of the renderer.
            // The combining label has 24 bytes but only eight display columns.
            for (label, padded_label, status_column) in [
                ("Private split DNS", "Private split DNS", 22),
                ("中文标签中文标签", "中文标签中文标签", 21),
                (
                    "e\u{301}e\u{301}e\u{301}e\u{301}e\u{301}e\u{301}e\u{301}e\u{301}",
                    "e\u{301}e\u{301}e\u{301}e\u{301}e\u{301}e\u{301}e\u{301}e\u{301}      ",
                    19,
                ),
            ] {
                let core = shine_core::runtime::SysManagedReport {
                    items: vec![SysItemOutcome {
                        item_id: "split-dns".into(),
                        label: label.into(),
                        status: SysItemStatus::Updated,
                        detail: detail.into(),
                        logs: vec!["detail log".into()],
                    }],
                    summary: SysUpgradeReport::default(),
                    lifecycle: LifecycleResultV1::new(LifecycleOperation::Upgrade, dry_run),
                };
                let mut reporter = RecordingReporter::default();
                let mut observer = ManagedObserver {
                    reporter: &mut reporter,
                    action,
                    dry_run,
                    started: false,
                    show_item_progress: true,
                };
                finish_managed_report(core, ManagedOutputMode::Explicit, &mut observer).unwrap();
                let lines = reporter
                    .events()
                    .iter()
                    .filter_map(|event| match event {
                        PresentationEvent::Line { text, .. } => Some(text.as_str()),
                        _ => None,
                    })
                    .collect::<Vec<_>>();
                let expected_row = expected_row.replace("Private split DNS", padded_label);
                assert_eq!(lines, vec![header, expected_row.as_str(), "    detail log"]);
                let status = match (action, dry_run) {
                    (SysAction::Apply, true) => "would update",
                    (SysAction::Apply, false) => "updated",
                    (SysAction::Remove, true) => "would remove",
                    (SysAction::Remove, false) => "removed",
                };
                assert_eq!(
                    console::measure_text_width(lines[1].split_once(status).unwrap().0),
                    status_column,
                    "{label:?}: {}",
                    lines[1]
                );
                assert_eq!(
                    console::measure_text_width(lines[1].split_once(detail).unwrap().0),
                    status_column + 18,
                    "{label:?}: {}",
                    lines[1]
                );
            }
        }
    }

    #[test]
    fn managed_preview_preserves_failure_and_no_op_statuses() {
        assert_eq!(
            managed_outcome_status(SysItemStatus::AlreadyInstalled, SysAction::Apply, true).1,
            "already installed"
        );
        for action in [SysAction::Apply, SysAction::Remove] {
            for status in [
                SysItemStatus::Failed,
                SysItemStatus::Skipped,
                SysItemStatus::NeedsAction,
            ] {
                assert_eq!(
                    managed_outcome_status(status, action, true),
                    (
                        super::super::execution::status_symbol(status),
                        super::super::execution::status_text(status)
                    ),
                );
            }
        }
    }

    #[test]
    fn managed_result_rows_share_the_visible_labels_width() {
        for mode in [
            ManagedOutputMode::Explicit,
            ManagedOutputMode::Upgrade { verbose: true },
        ] {
            let items = [
                ("Short", SysItemStatus::Updated),
                ("A much longer resource label\n", SysItemStatus::Updated),
                ("中文标签", SysItemStatus::Updated),
                ("e\u{301}", SysItemStatus::Updated),
                (
                    "An unchanged item longer than any visible changed label",
                    SysItemStatus::AlreadyInstalled,
                ),
            ]
            .into_iter()
            .map(|(label, status)| SysItemOutcome {
                item_id: label.into(),
                label: label.into(),
                status,
                detail: "detail".into(),
                logs: Vec::new(),
            })
            .collect();
            let mut reporter = RecordingReporter::default();
            let mut observer = ManagedObserver {
                reporter: &mut reporter,
                action: SysAction::Apply,
                dry_run: false,
                started: false,
                show_item_progress: false,
            };
            finish_managed_report(
                shine_core::runtime::SysManagedReport {
                    items,
                    summary: SysUpgradeReport::default(),
                    lifecycle: LifecycleResultV1::new(LifecycleOperation::Upgrade, false),
                },
                mode,
                &mut observer,
            )
            .unwrap();
            assert!(reporter.events().iter().any(|event| matches!(
                event,
                PresentationEvent::Line { text, .. } if text.contains(r"resource label\n")
            )));
            let prefixes = reporter
                .events()
                .iter()
                .filter_map(|event| match event {
                    PresentationEvent::Line { text, .. } => text
                        .split_once("updated")
                        .map(|(prefix, _)| console::measure_text_width(prefix)),
                    _ => None,
                })
                .collect::<Vec<_>>();
            let expected_label_width = if mode.is_explicit() { 55 } else { 30 };
            assert_eq!(prefixes, vec![expected_label_width + 5; 4]);
        }
    }

    async fn make_temp_dir() -> PathBuf {
        crate::test_support::make_temp_dir("shine-sys").await
    }

    async fn external_sys_fixture(dir: &std::path::Path, os_id: &str) -> (Config, PathBuf) {
        let mut config = Config::new_for_test(dir);
        config.is_external_presets = true;
        let os_dir = config.presets_dir().join("sys").join(os_id);
        fs::create_dir_all(&os_dir).await.unwrap();
        (config, os_dir)
    }

    #[tokio::test]
    async fn managed_updates_reports_split_dns_env_change() {
        let dir = make_temp_dir().await;
        let (mut config, os_dir) = external_sys_fixture(&dir, "macos").await;
        fs::write(
            os_dir.join("shine.toml"),
            r#"
version = 2

description = "Managed test"

[[items]]
id = "split-dns"
label = "Private split DNS"
mode = "managed"
driver = "split-dns"
requires_admin = true
required_env = ["PRIVATE_DNS_DOMAIN", "PRIVATE_DNS_SERVERS"]

[items.config]
domain_env = "PRIVATE_DNS_DOMAIN"
servers_env = "PRIVATE_DNS_SERVERS"
"#,
        )
        .await
        .unwrap();
        fs::write(os_dir.join("init.sh"), "#!/bin/bash\n")
            .await
            .unwrap();
        fs::write(
            dir.join(SYS_MANIFEST_FILE),
            r#"
[[entries]]
os_id = "macos"
item_id = "split-dns"
label = "Private split DNS"
status = "updated"
updated_at = "1"
managed = true

[entries.receipt]
driver = "split-dns"
version = 1
os_id = "macos"
item_id = "split-dns"
domain = "private.example"
servers = ["10.0.0.2"]
resource = "/etc/resolver/private.example"
"#,
        )
        .await
        .unwrap();

        config.env.insert(
            "PRIVATE_DNS_DOMAIN".to_string(),
            "private.example".to_string(),
        );
        config
            .env
            .insert("PRIVATE_DNS_SERVERS".to_string(), "10.0.0.3".to_string());

        let service = crate::core_runtime::frontend_from_config(&config)
            .await
            .unwrap();
        let shine_core::frontend::SysInspection {
            updates, lifecycle, ..
        } = service.inspect_sys("macos").await.unwrap();

        assert_eq!(updates.len(), 1);
        assert_eq!(updates[0].item_id, "split-dns");
        assert_eq!(updates[0].details, ["Servers: 10.0.0.2 -> 10.0.0.3"]);
        assert_eq!(lifecycle.summary().pending, 1);
        assert_eq!(
            lifecycle.outcomes[0].effects,
            [
                LifecycleEffect::ResourceWritePreviewed,
                LifecycleEffect::ReceiptWritePreviewed,
            ]
        );

        fs::remove_dir_all(&dir).await.unwrap();
    }

    #[tokio::test]
    async fn sys_inventory_lists_only_current_os_managed_entries() {
        let dir = make_temp_dir().await;
        fs::write(
            dir.join(SYS_MANIFEST_FILE),
            r#"
[[entries]]
os_id = "macos"
item_id = "split-dns"
label = "Private split DNS"
status = "already-installed"
updated_at = "1"
managed = true

[[entries]]
os_id = "macos"
item_id = "homebrew"
label = "Homebrew"
status = "installed"
updated_at = "1"

[[entries]]
os_id = "ubuntu"
item_id = "ubuntu-only"
label = "Ubuntu managed item"
status = "installed"
updated_at = "1"
managed = true
"#,
        )
        .await
        .unwrap();
        let config = Config::new_for_test(&dir);

        let before = fs::read(dir.join(SYS_MANIFEST_FILE)).await.unwrap();
        let service = crate::core_runtime::frontend_from_config(&config)
            .await
            .unwrap();
        // Distinct targets prevent inventory deduplication from hiding a broken OS filter.
        for (os_id, target) in [("macos", "sys/split-dns"), ("ubuntu", "sys/ubuntu-only")] {
            let inventory = service
                .inventory(
                    shine_core::frontend::InventoryRequest::for_kind(
                        shine_core::frontend::CapabilityKindV1::Sys,
                    )
                    .with_sys_os_id(os_id)
                    .installed_only(),
                )
                .await
                .unwrap();
            assert_eq!(inventory.items.len(), 1, "{os_id}: {inventory:?}");
            assert_eq!(inventory.items[0].target, target);
            assert!(inventory.items[0].installed);
            assert!(!inventory.items[0].available);
            assert!(inventory.diagnostics.is_empty());
        }
        assert_eq!(fs::read(dir.join(SYS_MANIFEST_FILE)).await.unwrap(), before);
        fs::remove_dir_all(&dir).await.unwrap();
    }

    #[tokio::test]
    async fn missing_env_maps_to_safe_structured_failure() {
        let dir = make_temp_dir().await;
        let (config, os_dir) = external_sys_fixture(&dir, &detect_os_id().await.unwrap()).await;
        fs::write(
            os_dir.join("shine.toml"),
            r#"version=2
[[items]]
id='dns'
label='DNS'
mode='managed'
driver = 'split-dns'
requires_admin = true
required_env = ['REQUIRED_TOKEN', 'SERVERS']
[items.config]
domain_env = 'REQUIRED_TOKEN'
servers_env = 'SERVERS'
"#,
        )
        .await
        .unwrap();
        let (report, lifecycle) = run_managed(&config, Some("dns"), SysAction::Apply, true, true)
            .await
            .unwrap();

        assert_eq!(report.failed, 1);
        assert_eq!(lifecycle.summary().failed, 1);
        assert_eq!(
            lifecycle.outcomes[0].diagnostic_codes,
            ["sys_missing_required_env"]
        );
        assert!(
            !serde_json::to_string(&lifecycle)
                .unwrap()
                .contains("REQUIRED_TOKEN")
        );
        fs::remove_dir_all(&dir).await.unwrap();
    }

    #[tokio::test]
    async fn future_manifest_rejects_apply_before_resource_mutation() {
        let dir = make_temp_dir().await;
        let (config, os_dir) = external_sys_fixture(&dir, &detect_os_id().await.unwrap()).await;
        let destination = dir.join("managed-output.txt");
        fs::write(os_dir.join("shine.toml"), "version=2")
            .await
            .unwrap();
        fs::write(
            dir.join(SYS_MANIFEST_FILE),
            "schema_version = 2\nentries = []\n",
        )
        .await
        .unwrap();

        let error = run_managed(&config, Some("dns"), SysAction::Apply, false, true)
            .await
            .unwrap_err();

        assert!(error.to_string().contains("newer than this Shine supports"));
        assert!(!destination.exists());
        fs::remove_dir_all(&dir).await.unwrap();
    }

    #[test]
    fn managed_output_hides_no_op_rows_unless_all_are_requested() {
        for status in [SysItemStatus::AlreadyInstalled, SysItemStatus::Skipped] {
            assert!(!should_print_managed_outcome(false, status), "{status:?}");
            assert!(should_print_managed_outcome(true, status), "{status:?}");
        }
        for status in [
            SysItemStatus::Installed,
            SysItemStatus::Updated,
            SysItemStatus::NeedsAction,
            SysItemStatus::Completed,
            SysItemStatus::Failed,
        ] {
            assert!(should_print_managed_outcome(false, status), "{status:?}");
        }
    }

    #[tokio::test]
    async fn verbose_upgrade_hides_current_sys_items_and_full_plan_restores_them() {
        let report = || shine_core::runtime::SysManagedReport {
            items: vec![SysItemOutcome {
                item_id: "split-dns".into(),
                label: "Private split DNS".into(),
                status: SysItemStatus::AlreadyInstalled,
                detail: "already installed".into(),
                logs: Vec::new(),
            }],
            summary: SysUpgradeReport::default(),
            lifecycle: LifecycleResultV1::new(LifecycleOperation::Upgrade, false),
        };
        let mode = ManagedOutputMode::Upgrade { verbose: true };
        let capture = || {
            let mut reporter = RecordingReporter::default();
            let mut observer = ManagedObserver {
                reporter: &mut reporter,
                action: SysAction::Apply,
                dry_run: false,
                started: false,
                show_item_progress: mode.show_all_outcomes(),
            };
            shine_core::runtime::RuntimeObserver::emit(
                &mut observer,
                shine_core::runtime::RuntimeEvent::Progress {
                    code: "sys_managed_item",
                    target: "Private split DNS".into(),
                },
            );
            finish_managed_report(report(), mode, &mut observer).unwrap();
            reporter
        };
        assert!(capture().events().is_empty());

        crate::presentation::with_full_upgrade_plan(true, async {
            let reporter = capture();
            assert!(reporter.events().iter().any(|event| matches!(
                event,
                PresentationEvent::Line { text, .. } if text.contains("already installed")
            )));
        })
        .await;
    }
}
