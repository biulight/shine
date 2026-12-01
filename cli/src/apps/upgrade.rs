use anyhow::{Result, anyhow};
use std::collections::{BTreeMap, BTreeSet};

use crate::config::Config;
use crate::presentation::{
    LifecycleReporter, PresentationEvent, TerminalInteraction, TerminalRenderer,
};
use shine_core::lifecycle::LifecycleOperation;
use shine_core::lifecycle::{LifecycleResultV1, LifecycleStatus};
use shine_core::runtime::{
    AppFileAction, AppPlanRequest, PlanningInputVersions, RuntimeEvent, RuntimeObserver,
};

use super::report;

#[derive(Debug, Default)]
pub struct AppUpgradeReport {
    /// Physical files changed, retained for diagnostics and tests.
    pub updated: usize,
    /// User-facing app targets changed. Default summaries count this value.
    pub updated_categories: usize,
    pub skipped: usize,
    pub failed: usize,
    pub user_modified: usize,
    pub restart_hints: BTreeSet<String>,
}

pub(crate) async fn handle_upgrade_installed_with_output_with_result_prepared(
    config: &Config,
    prune_stale: bool,
    verbose: bool,
    prepared: crate::lifecycle_plan::PreparedAppUpgrade,
    sep: &mut crate::output::SectionSeparator,
) -> Result<(AppUpgradeReport, LifecycleResultV1)> {
    let mut renderer = TerminalRenderer::stdio_with_separator(sep);
    handle_upgrade_installed_target_with_prepared_reporter(
        config,
        None,
        prune_stale,
        verbose,
        prepared,
        &mut renderer,
    )
    .await
}

#[cfg(all(test, unix))]
pub(crate) async fn handle_upgrade_installed_target_with_result(
    config: &Config,
    category_filter: Option<&str>,
    prune_stale: bool,
    verbose: bool,
    sep: &mut crate::output::SectionSeparator,
) -> Result<(AppUpgradeReport, LifecycleResultV1)> {
    handle_upgrade_installed_target_with_result_approved(
        config,
        category_filter,
        prune_stale,
        verbose,
        true,
        false,
        sep,
    )
    .await
}

pub(crate) async fn handle_upgrade_installed_target_with_result_approved(
    config: &Config,
    category_filter: Option<&str>,
    prune_stale: bool,
    verbose: bool,
    yes: bool,
    review_keys: bool,
    sep: &mut crate::output::SectionSeparator,
) -> Result<(AppUpgradeReport, LifecycleResultV1)> {
    let mut renderer = TerminalRenderer::stdio_with_separator(sep);
    handle_upgrade_installed_target_with_reporter(
        config,
        category_filter,
        prune_stale,
        verbose,
        yes,
        review_keys,
        &mut renderer,
    )
    .await
}

async fn handle_upgrade_installed_target_with_reporter(
    config: &Config,
    category_filter: Option<&str>,
    prune_stale: bool,
    verbose: bool,
    yes: bool,
    review_keys: bool,
    reporter: &mut dyn LifecycleReporter,
) -> Result<(AppUpgradeReport, LifecycleResultV1)> {
    let reviewed = crate::lifecycle_plan::review_upgrade_plans(
        config,
        [crate::lifecycle_plan::LifecyclePlanRequest::app(
            AppPlanRequest {
                operation: LifecycleOperation::Upgrade,
                target: category_filter.map(str::to_string),
                force: false,
                purge: false,
                prune_stale,
                adopt_json_keys: Default::default(),
                input_versions: PlanningInputVersions::default(),
            },
            config,
        )],
        yes,
        verbose,
        review_keys,
    )
    .await?
    .into_iter()
    .next()
    .expect("one reviewed App Plan");
    if review_keys && reviewed.converged_upgrade {
        return Ok((
            AppUpgradeReport::default(),
            LifecycleResultV1::new(LifecycleOperation::Upgrade, false),
        ));
    }
    let prepared = crate::lifecycle_plan::PreparedAppUpgrade::prepare(config, reviewed).await?;
    handle_upgrade_installed_target_with_prepared_reporter(
        config,
        category_filter,
        prune_stale,
        verbose,
        prepared,
        reporter,
    )
    .await
}

async fn handle_upgrade_installed_target_with_prepared_reporter(
    config: &Config,
    _category_filter: Option<&str>,
    _prune_stale: bool,
    verbose: bool,
    prepared: crate::lifecycle_plan::PreparedAppUpgrade,
    reporter: &mut dyn LifecycleReporter,
) -> Result<(AppUpgradeReport, LifecycleResultV1)> {
    let mut observer = UpgradeObserver::default();
    let mut interaction = TerminalInteraction;
    let artifact_categories = prepared
        .runtime()
        .app_categories(None)?
        .into_iter()
        .filter(|category| category.artifact.is_some())
        .map(|category| category.name)
        .collect::<BTreeSet<_>>();
    let core = prepared
        .execute(
            config,
            shine_core::frontend::ExecutionOptions {
                show_hook_success: verbose,
            },
            &mut observer,
            &mut interaction,
        )
        .await?;

    let show_unchanged = verbose && crate::presentation::full_upgrade_plan();
    let mut started = false;
    let begin = |reporter: &mut dyn LifecycleReporter, started: &mut bool| {
        if !*started {
            reporter.emit(PresentationEvent::SectionStart);
            reporter.emit(PresentationEvent::stdout(report::upgrade_header_text(
                show_unchanged,
                core.files.len(),
            )));
            *started = true;
        }
    };
    if show_unchanged && !core.files.is_empty() {
        begin(reporter, &mut started);
    }

    let mut updated_files = BTreeMap::<String, usize>::new();
    for file in &core.files {
        let source = format!("app/{}/{}", file.category, file.source.display());
        match file.action {
            AppFileAction::Installed | AppFileAction::BackedUp => {
                *updated_files.entry(file.category.clone()).or_default() += 1;
                if verbose {
                    begin(reporter, &mut started);
                    reporter.emit(PresentationEvent::stdout(report::install_success_text(
                        &source,
                        "",
                        &file.destination,
                        config,
                    )));
                }
            }
            AppFileAction::Removed | AppFileAction::Restored | AppFileAction::Missing => {
                *updated_files.entry(file.category.clone()).or_default() += 1;
                begin(reporter, &mut started);
                reporter.emit(PresentationEvent::stdout(report::stale_removed_text(
                    config,
                    &file.destination,
                    if file.action == AppFileAction::Missing {
                        "(stale managed file already missing)"
                    } else {
                        "(removed stale managed file)"
                    },
                )));
            }
            AppFileAction::Unchanged if show_unchanged => {
                begin(reporter, &mut started);
                reporter.emit(PresentationEvent::stdout(report::up_to_date_text(&source)));
            }
            AppFileAction::UserModified => {
                begin(reporter, &mut started);
                reporter.emit(PresentationEvent::stderr(report::warning_text(
                    &source,
                    "user-modified, skipped",
                )));
            }
            AppFileAction::GeneratorPreserved | AppFileAction::Failed => {
                begin(reporter, &mut started);
                let detail = file
                    .generator_error
                    .as_ref()
                    .or(file.error.as_ref())
                    .cloned()
                    .unwrap_or_else(|| "upgrade failed".to_string());
                reporter.emit(PresentationEvent::stderr(report::install_error_text(
                    &source,
                    &anyhow!(detail),
                )));
            }
            _ => {}
        }
    }
    if !verbose && !updated_files.is_empty() {
        begin(reporter, &mut started);
        for (category, count) in &updated_files {
            reporter.emit(PresentationEvent::stdout(report::category_updated_text(
                category, *count,
            )));
        }
    }
    let changed_categories = core
        .files
        .iter()
        .filter(|file| {
            matches!(
                file.action,
                AppFileAction::Installed
                    | AppFileAction::BackedUp
                    | AppFileAction::Removed
                    | AppFileAction::Restored
            )
        })
        .map(|file| file.category.clone())
        .collect::<BTreeSet<_>>();
    for category in report::artifact_apply_categories(&artifact_categories, changed_categories) {
        begin(reporter, &mut started);
        reporter.emit(PresentationEvent::stdout(report::artifact_apply_hint_text(
            &category,
        )));
    }
    for event in observer.events {
        if matches!(
            &event,
            RuntimeEvent::Warning { .. }
                | RuntimeEvent::Progress {
                    code: "app_hook_completed",
                    ..
                }
                | RuntimeEvent::ProcessOutput { .. }
        ) {
            begin(reporter, &mut started);
            render_runtime_event(reporter, event);
        }
    }

    let updated = core
        .files
        .iter()
        .filter(|file| file.status == LifecycleStatus::Changed)
        .count();
    let result = AppUpgradeReport {
        updated,
        updated_categories: core.updated_categories.len(),
        skipped: core.skipped,
        failed: core.failed,
        user_modified: core.user_modified,
        restart_hints: core.restart_hints,
    };
    Ok((result, core.lifecycle))
}

#[derive(Default)]
struct UpgradeObserver {
    events: Vec<RuntimeEvent>,
}

impl RuntimeObserver for UpgradeObserver {
    fn emit(&mut self, event: RuntimeEvent) {
        self.events.push(event);
    }
}

fn render_runtime_event(reporter: &mut dyn LifecycleReporter, event: RuntimeEvent) {
    match event {
        RuntimeEvent::Warning { target, detail, .. } => reporter.emit(PresentationEvent::stderr(
            report::warning_text(target.as_deref().unwrap_or("app"), detail),
        )),
        RuntimeEvent::Progress {
            code: "app_hook_completed",
            target,
        } => {
            reporter.emit(PresentationEvent::stdout(format!(
                "  {} {}: post-upgrade hook completed",
                report::symbol("✓"),
                target.trim_start_matches("app/")
            )));
        }
        RuntimeEvent::ProcessOutput { stream, text, .. } => {
            crate::presentation::emit_process_output(reporter, stream, &text);
        }
        _ => {}
    }
}

#[cfg(all(test, unix))]
mod tests {
    // HOME must remain stable across the asynchronous lifecycle calls.
    #![allow(clippy::await_holding_lock)]

    use super::*;
    use crate::apps::tests::external_app_config;
    use crate::test_support::{RecordingReporter, env_lock};
    use tokio::fs;

    async fn verbose_sample_upgrade(config: &Config) -> RecordingReporter {
        let mut reporter = RecordingReporter::default();
        handle_upgrade_installed_target_with_reporter(
            config,
            Some("sample"),
            false,
            true,
            true,
            false,
            &mut reporter,
        )
        .await
        .unwrap();
        reporter
    }

    #[tokio::test(flavor = "current_thread")]
    async fn verbose_upgrade_reports_changed_app_files_but_not_current_files() {
        let _guard = env_lock();
        let dir = crate::test_support::make_temp_dir("shine-app-upgrade-report").await;
        // SAFETY: `_guard` serializes HOME changes across tests in this process.
        unsafe { std::env::set_var("HOME", &dir) };
        let category = dir.join("presets/app/sample");
        fs::create_dir_all(&category).await.unwrap();
        fs::write(
            category.join("shine.toml"),
            "description = 'Sample app'\ndest = '~/.config/sample'\n\n[permissions]\nschema_version = 1\n\n[[files]]\nsource = 'config.txt'\ntarget = 'config.txt'\n",
        )
        .await
        .unwrap();
        fs::write(category.join("config.txt"), b"old\n")
            .await
            .unwrap();
        let config = external_app_config(&dir).await;
        super::super::install::handle_install_approved(&config, Some("sample"), false, false, true)
            .await
            .unwrap();

        assert!(verbose_sample_upgrade(&config).await.events().is_empty());
        let full =
            crate::presentation::with_full_upgrade_plan(true, verbose_sample_upgrade(&config))
                .await;
        assert!(full.text().contains("up to date"));

        fs::write(category.join("config.txt"), b"new\n")
            .await
            .unwrap();
        assert!(
            verbose_sample_upgrade(&config)
                .await
                .text()
                .contains("config.txt")
        );

        drop(_guard);
        fs::remove_dir_all(dir).await.unwrap();
    }
}
