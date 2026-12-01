use anyhow::{Context, Result, bail};
use std::io::IsTerminal;

use crate::colors;
use crate::config::Config;
use crate::output::escape_controls;

use super::detect::detect_os_id;
use super::execution::{
    bootstrap_outcome_lines, item_install_start_line, print_item_outcome, print_run_header,
    print_sys_summary, status_text, sys_item_label_width,
};
use super::managed::managed_inspection_for_os;
use super::render::{
    driver_name, item_mode_name, print_available_item, print_dry_run, print_shell_mismatch,
    shell_scope,
};
use super::run_manifest::SysRunEntry;
use super::{
    SysDetection, SysDetectionProbe, SysInstall, SysItemMode, SysItemOutcome, SysItemStatus,
    SysPackageProvider,
};

pub async fn handle_list(config: &Config, all: bool) -> Result<()> {
    let overlay = crate::config::print_presets_note_and_get_overlay(config)?;
    let current_os = if all {
        detect_os_id().await.ok()
    } else {
        Some(detect_os_id().await?)
    };
    let service = crate::core_runtime::frontend_with_overlay(config, overlay).await?;
    print_list(
        config,
        all,
        current_os.as_deref(),
        service.runtime().available_sys_manifests()?,
    )
}

pub(crate) fn print_list(
    config: &Config,
    all: bool,
    current_os: Option<&str>,
    mut presets: Vec<(String, shine_core::runtime::SysManifest)>,
) -> Result<()> {
    if !all {
        presets.retain(|(os_id, _)| Some(os_id.as_str()) == current_os);
    }
    if presets.is_empty() {
        if all {
            println!("{}", colors::dim("No system presets found."));
            return Ok(());
        }
        let current_os = current_os.unwrap_or("unknown");
        bail!("No system preset found for `{current_os}`");
    }

    let sys_shell: &str = config.shell_type.into();
    println!("{}\n", colors::bold("System Items"));
    for (index, (os_id, manifest)) in presets.iter().enumerate() {
        if index > 0 {
            println!();
        }
        let is_current = Some(os_id.as_str()) == current_os;
        if all {
            let scope = if is_current {
                " (current)"
            } else {
                " (catalog only)"
            };
            println!("  {}{}", colors::bold(os_id), colors::dim(scope));
        }
        if !manifest.description.is_empty() {
            println!(
                "    {}",
                colors::dim(&escape_controls(&manifest.description))
            );
        }
        let visible = manifest
            .items
            .iter()
            .filter(|item| all || item.matches_shell(sys_shell))
            .collect::<Vec<_>>();
        if visible.is_empty() {
            println!("    {}", colors::dim("No items available."));
        }
        for item in visible {
            print_available_item(item);
            if all && item.mode == SysItemMode::Init {
                println!("      Shell integration: {}", shell_scope(item));
            }
            if is_current && item.mode == SysItemMode::Managed {
                println!(
                    "      {}",
                    colors::dim(&format!(
                        "Run: shine sys apply {}",
                        crate::shell_quote::command_positionals(&[&item.id])
                    ))
                );
            }
        }
    }

    println!();
    if all {
        println!(
            "{}",
            colors::dim("Commands use the current OS; other OS entries are catalog-only.")
        );
    }
    println!(
        "{}",
        colors::dim("Use `shine sys info <ITEM>` for details.")
    );
    println!("{}", colors::dim("Bootstrap items: `shine sys bootstrap`."));
    println!(
        "{}",
        colors::dim("Managed items: `shine sys apply <ITEM>`.")
    );
    if !all {
        println!(
            "{}",
            colors::dim("Use `shine sys list --all` to show every OS and shell integration range.")
        );
    }
    Ok(())
}

pub async fn handle_info(config: &Config, item_id: &str) -> Result<()> {
    let overlay = crate::config::print_presets_note_and_get_overlay(config)?;
    let os_id = detect_os_id().await?;
    let service = crate::core_runtime::frontend_with_overlay(config, overlay).await?;
    let runtime = service.runtime();
    let presets = runtime.available_sys_manifests()?;
    let manifest = presets
        .iter()
        .find(|(candidate, _)| candidate == &os_id)
        .map(|(_, manifest)| manifest)
        .with_context(|| format!("No system preset found for `{os_id}`"))?;
    let item = manifest
        .items
        .iter()
        .find(|candidate| candidate.id == item_id)
        .with_context(|| {
            let available = manifest
                .items
                .iter()
                .map(|candidate| candidate.id.as_str())
                .collect::<Vec<_>>()
                .join(", ");
            format!("unknown sys item `{item_id}` for {os_id}. Available: {available}")
        })?;
    let run_manifest = runtime.inspect_sys_run_manifest().await?;
    let entry = run_manifest
        .entries
        .iter()
        .find(|entry| entry.os_id == os_id && entry.item_id == item.id);

    println!("{}\n", colors::bold("System Item"));
    println!(
        "  {}  {}",
        colors::bold(&escape_controls(&item.label)),
        colors::dim(&format!("({})", item.id))
    );
    if !item.description.is_empty() {
        println!("  {}", escape_controls(&item.description));
    }
    println!();
    println!("  {:<14} {}", "OS", os_id);
    println!("  {:<14} {}", "Type", item_mode_name(item.mode));
    if item.mode == SysItemMode::Managed {
        println!("  {:<14} {}", "Driver", driver_name(item.driver));
    } else {
        println!(
            "  {:<14} {}",
            "Detection",
            describe_detection(item.detect.as_ref())
        );
        println!(
            "  {:<14} {}",
            "Installer",
            describe_install(item.install.as_ref())
        );
        println!(
            "  {:<14} {}",
            "Integration",
            if item.shell.is_empty() {
                "none".to_string()
            } else if entry.is_some_and(|entry| entry.profile_enabled) {
                format!("enabled ({} declaration(s))", item.shell.len())
            } else {
                format!("disabled ({} declaration(s))", item.shell.len())
            }
        );
        let sys_shell: &str = config.shell_type.into();
        println!("  {:<14} {}", "Shells", shell_scope(item));
        println!(
            "  {:<14} {} ({})",
            "Current shell",
            sys_shell,
            if item.matches_shell(sys_shell) {
                "included in automatic selection"
            } else {
                "excluded from automatic selection; explicit installation allowed"
            }
        );
    }
    let admin_access = match item.install.as_ref() {
        Some(SysInstall::Package {
            provider: SysPackageProvider::Apt | SysPackageProvider::Pacman,
            ..
        }) => "required",
        Some(SysInstall::Package {
            provider: SysPackageProvider::Winget,
            ..
        }) => "package-dependent",
        _ if item.requires_admin => "required",
        _ => "not required",
    };
    println!("  {:<14} {}", "Admin access", admin_access);
    println!(
        "  {:<14} {}",
        "Status",
        entry
            .map(|entry| status_text(entry.status))
            .unwrap_or("not recorded")
    );
    if let Some(entry) = entry
        && !entry.detail.is_empty()
    {
        println!(
            "  {:<14} {}",
            "Status detail",
            escape_controls(&entry.detail)
        );
    }
    println!(
        "  {:<14} {}",
        "Required env",
        if item.required_env.is_empty() {
            "none".to_string()
        } else {
            item.required_env.join(", ")
        }
    );
    if item.mode == SysItemMode::Managed
        && entry.is_some()
        && let Some(update) = managed_inspection_for_os(&service, &os_id)
            .await?
            .updates
            .into_iter()
            .find(|update| update.item_id == item.id)
    {
        println!("  {:<14} update available", "Pending");
        for detail in update.details {
            println!("  {:<14} {}", "", detail);
        }
    }
    println!();
    let item_arg = crate::shell_quote::command_positionals(&[&item.id]);
    match item.mode {
        SysItemMode::Init => println!("  Next: run `shine sys bootstrap {item_arg}`."),
        SysItemMode::Managed if entry.is_some() => {
            println!("  Apply:     `shine sys apply {item_arg}`");
            println!("  Uninstall: `shine sys uninstall {item_arg}`");
        }
        SysItemMode::Managed => println!("  Next: run `shine sys apply {item_arg}`."),
    }
    Ok(())
}

fn describe_detection(detect: Option<&SysDetection>) -> String {
    match detect {
        Some(SysDetection::Dpkg {
            packages,
            conflicts,
        }) => format!(
            "dpkg installed: {}; without: {}",
            packages.join(", "),
            conflicts.join(", ")
        ),
        Some(SysDetection::Command {
            command,
            version_args,
        }) => std::iter::once(crate::shell_quote::command_program(command))
            .chain(
                version_args
                    .iter()
                    .map(|arg| crate::shell_quote::command_arg(arg)),
            )
            .collect::<Vec<_>>()
            .join(" "),
        Some(SysDetection::Path { path }) => format!("path {path}"),
        Some(SysDetection::Any { probes }) => format!(
            "any of {}",
            probes
                .iter()
                .map(|probe| match probe {
                    SysDetectionProbe::Command { command } => format!("command {command}"),
                    SysDetectionProbe::Path { path } => format!("path {path}"),
                })
                .collect::<Vec<_>>()
                .join(", ")
        ),
        None => "legacy platform script".to_string(),
    }
}

fn describe_install(install: Option<&SysInstall>) -> String {
    match install {
        Some(SysInstall::Package {
            provider, package, ..
        }) => format!("{} package {package}", package_provider_name(*provider)),
        Some(SysInstall::Script { path, .. }) => format!("item script {path}"),
        None => "legacy platform script".to_string(),
    }
}

fn package_provider_name(provider: SysPackageProvider) -> &'static str {
    match provider {
        SysPackageProvider::Homebrew => "homebrew",
        SysPackageProvider::HomebrewCask => "homebrew-cask",
        SysPackageProvider::Apt => "apt",
        SysPackageProvider::Pacman => "pacman",
        SysPackageProvider::Winget => "winget",
    }
}

pub async fn handle_status(config: &Config) -> Result<()> {
    let os_id = detect_os_id().await?;
    let manifest = crate::core_runtime::from_config(config)
        .await?
        .inspect_sys_run_manifest()
        .await?;
    let entries: Vec<&SysRunEntry> = manifest
        .entries
        .iter()
        .filter(|entry| entry.os_id == os_id)
        .collect();

    if entries.is_empty() {
        println!(
            "{}",
            colors::dim(&format!(
                "No system operation results recorded for {os_id}. Use `shine sys list` to view available items."
            ))
        );
        return Ok(());
    }

    println!("{}\n", colors::bold("Recorded System Operation Results"));
    println!(
        "{}\n",
        colors::dim(
            "These are the latest recorded results per item across system operations, not live checks."
        )
    );

    let label_width = entries
        .iter()
        .map(|entry| console::measure_text_width(&escape_controls(&entry.label)))
        .max()
        .unwrap_or(14)
        .max(14);

    for entry in entries {
        print_item_outcome(
            &SysItemOutcome {
                item_id: entry.item_id.clone(),
                label: entry.label.clone(),
                status: entry.status,
                detail: entry.detail.clone(),
                logs: Vec::new(),
            },
            label_width,
        );
    }

    Ok(())
}

pub async fn handle_init(config: &Config, options: BootstrapCliOptions<'_>) -> Result<()> {
    let os_id = detect_os_id().await?;
    handle_init_for_os(config, &os_id, options).await
}

pub struct BootstrapCliOptions<'a> {
    pub requested: &'a [String],
    pub preset: Option<&'a str>,
    pub dry_run: bool,
    pub force_profile: bool,
    pub proxy: bool,
    pub yes: bool,
    pub verbose: bool,
}

async fn handle_init_for_os(
    config: &Config,
    os_id: &str,
    options: BootstrapCliOptions<'_>,
) -> Result<()> {
    let BootstrapCliOptions {
        requested,
        preset,
        dry_run,
        force_profile,
        proxy,
        yes,
        verbose,
    } = options;
    crate::config::print_presets_note(config);
    let interactive = std::io::stdin().is_terminal() && std::io::stdout().is_terminal();
    let sys_shell: &'static str = config.shell_type.into();
    let proxy_env = if proxy {
        super::execution::proxy_env_vars(config)
    } else {
        Vec::new()
    };
    let proxy_env_map = proxy_env
        .iter()
        .map(|(key, value)| ((*key).to_string(), value.clone()))
        .collect::<std::collections::BTreeMap<_, _>>();

    let runtime = crate::core_runtime::from_config(config)
        .await?
        .with_proxy_env(proxy_env_map.clone());
    let mut interaction = crate::presentation::TerminalInteraction;
    let mut observer = BatchBootstrapObserver::default();
    if dry_run {
        let (report, plan) = runtime
            .review_sys_bootstrap_preview(
                shine_core::runtime::SysBootstrapBatchRequest {
                    os_id: os_id.to_string(),
                    requested: requested.to_vec(),
                    preset: preset.map(str::to_string),
                    interactive,
                    sys_shell: sys_shell.to_string(),
                    dry_run: true,
                    force_profile,
                },
                crate::lifecycle_plan::planning_input_versions(config),
                &mut interaction,
                &mut observer,
            )
            .await?;
        print_dry_run(
            os_id,
            &report.loaded,
            &report.selection,
            sys_shell,
            &proxy_env,
            &report.previews,
        )
        .await?;
        if let Some(plan) = plan {
            crate::lifecycle_plan::ensure_preview_ready(&plan)?;
        }
        return Ok(());
    }

    let selection = runtime
        .resolve_sys_bootstrap_selection(
            os_id,
            requested,
            preset,
            interactive,
            &mut interaction,
            &mut observer,
        )
        .await?;
    if selection.item_ids.is_empty() {
        println!(
            "{}",
            colors::dim(&format!(
                "No sys bootstrap items selected for {} ({}).",
                os_id,
                escape_controls(&selection.source.describe())
            ))
        );
        return Ok(());
    }
    if selection.source == shine_core::runtime::SelectionSource::Items {
        let loaded = runtime.load_sys_preset(os_id).await?;
        print_shell_mismatch(&loaded, &selection, sys_shell);
    }
    observer.selection_source = Some(selection.source);
    let plan_request = shine_core::runtime::SysBootstrapPlanRequest {
        os_id: os_id.to_string(),
        item_ids: selection.item_ids,
        sys_shell: sys_shell.to_string(),
        force_profile,
        input_versions: shine_core::runtime::PlanningInputVersions::default(),
    };
    let reviewed = crate::lifecycle_plan::review_bootstrap_plans(
        config,
        [crate::lifecycle_plan::LifecyclePlanRequest::sys_bootstrap(
            plan_request.clone(),
            config,
            proxy_env_map,
        )],
        yes,
        verbose,
    )
    .await?
    .into_iter()
    .next()
    .context("missing reviewed Sys bootstrap Plan")?;
    let runtime = crate::lifecycle_plan::prepare_runtime(config, &reviewed).await?;
    let execution = crate::lifecycle_plan::execute_reviewed(
        config,
        runtime,
        reviewed,
        shine_core::frontend::ExecutionOptions::default(),
        &mut observer,
        &mut interaction,
    )
    .await;
    observer.logs.finish(&mut std::io::stdout().lock())?;
    let report = match execution? {
        shine_core::frontend::OperationDetails::SysBootstrap(report) => *report,
        _ => unreachable!("reviewed operation result type"),
    };
    println!();
    print_sys_summary(&report.outcomes);
    if report
        .outcomes
        .iter()
        .any(|outcome| outcome.status == SysItemStatus::Failed)
    {
        bail!("sys bootstrap failed");
    }

    Ok(())
}

#[derive(Default)]
struct BatchBootstrapObserver {
    // Execution receives exact reviewed IDs; retain how the user chose them only for display.
    selection_source: Option<shine_core::runtime::SelectionSource>,
    label_width: usize,
    separate_next_install: bool,
    logs: super::log_output::InstallerOutput,
}

impl BatchBootstrapObserver {
    fn finish_outcome(&mut self, outcome: &SysItemOutcome, profile: bool) {
        self.logs
            .finish(&mut std::io::stdout().lock())
            .expect("finishing installer output");
        for line in bootstrap_outcome_lines(outcome, self.label_width.max(14), profile) {
            println!("{line}");
        }
        self.separate_next_install = true;
    }
}

impl shine_core::runtime::RuntimeObserver for BatchBootstrapObserver {
    fn emit(&mut self, event: shine_core::runtime::RuntimeEvent) {
        match event {
            shine_core::runtime::RuntimeEvent::Interaction {
                code: "sys_bootstrap_selection",
                target,
            } => {
                if !target.is_empty() {
                    println!(
                        "{}",
                        colors::dim(&format!("Default profile: {}", escape_controls(&target)))
                    );
                }
                println!("{}", colors::dim("Use Space to toggle, Enter to confirm."));
                println!();
            }
            shine_core::runtime::RuntimeEvent::SysBootstrapSelection {
                os_id,
                shell,
                item_ids,
                item_labels,
                source,
            } => {
                let selection = super::ResolvedSelection {
                    item_ids,
                    source: self.selection_source.clone().unwrap_or(source),
                };
                let labels = item_labels
                    .iter()
                    .map(|(id, label)| (id.as_str(), label.clone()))
                    .collect();
                self.label_width = sys_item_label_width(&selection, &labels);
                print_run_header(&os_id, &shell, &selection);
            }
            shine_core::runtime::RuntimeEvent::SysBootstrapItemStart {
                item_id,
                label,
                requires_admin,
            } => {
                if std::mem::take(&mut self.separate_next_install) {
                    println!();
                }
                println!(
                    "{}",
                    item_install_start_line(&item_id, &label, requires_admin)
                );
            }
            shine_core::runtime::RuntimeEvent::ProcessOutput {
                code:
                    code @ ("sys_bootstrap_installer"
                    | "sys_bootstrap_installer_progress"
                    | "sys_bootstrap_installer_partial"
                    | "sys_bootstrap_installer_tick"),
                target,
                stream,
                text,
            } => {
                self.logs
                    .write(
                        &mut std::io::stdout().lock(),
                        super::log_output::Update {
                            item: &target,
                            stream,
                            text: &text,
                            code,
                        },
                    )
                    .expect("writing installer output");
                // Also show prompts/progress promptly when stdout is redirected.
                use std::io::Write;
                let _ = std::io::stdout().flush();
            }
            shine_core::runtime::RuntimeEvent::SysBootstrapOutcome(outcome) => {
                self.finish_outcome(&outcome, false);
            }
            shine_core::runtime::RuntimeEvent::SysBootstrapProfileOutcome(outcome) => {
                self.finish_outcome(&outcome, true);
            }
            _ => {}
        }
    }
}

impl Drop for BatchBootstrapObserver {
    fn drop(&mut self) {
        // No raw terminal mode is used; commit a pending row on cancellation too.
        let _ = self.logs.finish(&mut std::io::stdout().lock());
    }
}
