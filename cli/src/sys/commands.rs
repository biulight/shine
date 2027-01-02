use anyhow::{Context, Result, bail};
use std::io::IsTerminal;

use crate::colors;
use crate::config::Config;
use crate::output::escape_controls;

use super::detect::detect_os_id;
use super::inspection::{ManagedCheck, ProfileStatus, profile_update, show_profile_diff};
use shine_core::runtime::{SysRunEntry, SystemReceipt};

use super::execution::{
    bootstrap_outcome_lines, item_install_start_line, print_run_header, print_sys_summary,
    status_text, sys_item_label_width,
};
use super::render::{
    driver_name, item_mode_name, print_dry_run, print_shell_mismatch, shell_scope,
};
use super::{
    SysDetection, SysDetectionProbe, SysInstall, SysItemMode, SysItemOutcome, SysItemStatus,
    SysPackageProvider,
};
use shine_core::runtime::{CoreRuntime, RealHost};

fn yes(v: bool) -> &'static str {
    if v { "Yes" } else { "No" }
}

fn recorded_intent(entry: &SysRunEntry) -> bool {
    if entry.managed {
        entry.receipt.is_some()
    } else {
        entry.profile_enabled
    }
}

fn enabled(item: &super::SysItem, entry: Option<&SysRunEntry>) -> &'static str {
    if item.mode == SysItemMode::Init && item.shell.is_empty() {
        "—"
    } else {
        yes(entry.is_some_and(|e| {
            e.managed == (item.mode == SysItemMode::Managed) && recorded_intent(e)
        }))
    }
}

async fn shell_status(
    config: &Config,
    runtime: &CoreRuntime<RealHost>,
    os: &str,
    diff: Option<&str>,
) {
    print!("Shell integration: ");
    match profile_update(config, runtime, os).await {
        Ok(ProfileStatus::Detached) => println!("Not attached to this runtime"),
        Ok(ProfileStatus::Current) => println!("Configured, current"),
        Ok(ProfileStatus::Changed(_)) => {
            if let Some(id) = diff {
                println!("Update available");
                if let Err(e) = show_profile_diff(runtime, os, Some(id)).await {
                    println!("  Check incomplete: {}", escape_controls(&e.to_string()));
                }
            } else {
                println!("Update available. See shine update --diff.");
            }
        }
        Err(e) => println!(
            "Unknown (check incomplete: {})",
            escape_controls(&e.to_string())
        ),
    }
}

async fn print_legacy_file(
    config: &Config,
    runtime: &CoreRuntime<RealHost>,
    entry: &SysRunEntry,
    diff: bool,
) {
    use shine_core::plan::{PlanActionV1 as Action, PlanStepKindV1 as Kind};
    let Some(file) = entry.legacy_file() else {
        return;
    };
    let id = escape_controls(&entry.item_id);
    println!("{id}  Legacy managed-file (removed in Shine 3.0). Recorded, no updates.");
    println!(
        "  Target: {}",
        escape_controls(&file.destination.display().to_string())
    );
    if let Some(path) = &file.backup {
        println!(
            "  Recorded backup: {}",
            escape_controls(&path.display().to_string())
        );
    }
    let mut request =
        super::managed_request(config, &entry.os_id, Some(entry.item_id.clone()), false);
    request.operation = shine_core::lifecycle::LifecycleOperation::Uninstall;
    let plan = runtime.plan_managed_sys(request).await;
    let status = match &plan {
        Ok(p) if p.is_ready() => match p.steps.first() {
            Some(s) if s.action == Action::Preserve => "User modified. Keep the file and record.",
            Some(s) if s.kind == Some(Kind::SysMissingFileReceiptRemoval) => {
                "Resource missing. Can clear the record only."
            }
            Some(s) if s.action == Action::Remove && file.backup.is_some() => {
                "Can restore the recorded backup."
            }
            Some(s) if s.action == Action::Remove => "Can remove the managed file.",
            _ => "Unknown. Keep the file and record.",
        },
        Ok(p)
            if p.steps.iter().any(|s| {
                s.diagnostic_codes
                    .iter()
                    .any(|c| c == "sys_backup_requires_target")
            }) =>
        {
            shine_core::runtime::ManagedFileReceipt::BACKUP_REQUIRES_TARGET
        }
        _ => "Blocked or unverified. Preserve the file, backup and record.",
    };
    println!("  {status} Review with shine sys disable --dry-run -- {id}.");
    if diff {
        println!("  No update diff is available for this retired driver.");
    }
}

pub async fn handle_list(config: &Config, all: bool) -> Result<()> {
    let overlay = crate::config::print_presets_note_and_get_overlay(config)?;
    let service = crate::core_runtime::inventory_frontend(config, overlay).await?;
    print_list(config, service.runtime(), all).await
}

pub(crate) async fn print_list(
    config: &Config,
    runtime: &CoreRuntime<RealHost>,
    all: bool,
) -> Result<()> {
    let current = detect_os_id().await?;
    let manifest = runtime.inspect_sys_run_manifest().await?;
    let mut presets = if all {
        runtime.available_sys_manifests()?
    } else {
        vec![]
    };
    if !presets.iter().any(|(os, _)| os == &current) {
        presets.insert(
            0,
            (
                current.clone(),
                match runtime.load_optional_sys_preset(&current) {
                    Ok(p) => p.map(|p| p.manifest).unwrap_or_default(),
                    Err(e)
                        if manifest
                            .entries
                            .iter()
                            .any(|r| r.os_id == current && r.legacy_file().is_some()) =>
                    {
                        eprintln!("Warning: {}", escape_controls(&format!("{e:#}")));
                        Default::default()
                    }
                    Err(e) => return Err(e),
                },
            ),
        );
    }
    let shell: &str = config.shell_type.into();
    let check = ManagedCheck::observe(config, runtime, &current, None).await;
    for (os, preset) in presets {
        let local = current == os;
        if !preset.removed_files.is_empty() {
            super::warn_removed(runtime, &os);
        }
        println!(
            "System Items · {}{}",
            escape_controls(&os),
            if local && all {
                " (current)"
            } else if local {
                ""
            } else {
                " (catalog only)"
            }
        );
        if !preset.description.is_empty() {
            println!("{}", escape_controls(&preset.description));
        }
        println!(
            "{:<21} {:<10} {:<11} ENABLED   RESOURCE / LABEL",
            "ITEM", "TYPE", "INSTALLED"
        );
        for item in &preset.items {
            let entry = if local {
                let Ok(entry) = manifest.unique_entry(&current, &item.id) else {
                    continue;
                };
                if entry.is_some_and(|e| e.legacy_file().is_some()) {
                    continue;
                }
                entry
            } else {
                None
            };
            if !all && !item.matches_shell(shell) {
                continue;
            }
            let managed = item.mode == SysItemMode::Managed;
            let installed = if !local || managed {
                "—"
            } else {
                runtime
                    .installed_sys_software(item)
                    .await
                    .map(yes)
                    .unwrap_or("Unknown")
            };
            let enabled = if local { enabled(item, entry) } else { "—" };
            let resource = if entry.is_some_and(|e| e.managed != managed) {
                "Type changed · ".into()
            } else if managed && entry.is_some() {
                format!("{} · ", check.state(&item.id).1)
            } else {
                String::new()
            };
            println!(
                "{:<21} {:<10} {installed:<11} {enabled:<9} {resource} {}",
                escape_controls(&item.id),
                if managed { "Managed" } else { "Software" },
                escape_controls(&item.label)
            );
            if managed && local && entry.is_none() {
                println!(
                    "  Run: shine sys enable {}",
                    crate::shell_quote::command_positionals(&[&item.id])
                );
            }
            if all && !managed {
                println!("  Shell integration: {}", shell_scope(item));
            }
        }
        if local {
            let mut shown = std::collections::BTreeSet::new();
            for e in manifest.entries.iter().filter(|e| e.os_id == current) {
                if !shown.insert(&e.item_id) {
                    continue;
                }
                if let Err(error) = manifest.unique_entry(&current, &e.item_id) {
                    println!("{}  Blocked. {error}", escape_controls(&e.item_id));
                    continue;
                }
                if e.legacy_file().is_some() {
                    print_legacy_file(config, runtime, e, false).await;
                    continue;
                }
                if preset.items.iter().any(|i| i.id == e.item_id) {
                    continue;
                }
                println!(
                    "{:<21} {:<10} {:<11} {:<9} {} (preset missing) · Unknown",
                    escape_controls(&e.item_id),
                    if e.managed { "Managed" } else { "Software" },
                    if e.managed { "—" } else { "Unknown" },
                    yes(recorded_intent(e)),
                    escape_controls(&e.label)
                );
            }
            shell_status(config, runtime, &os, None).await;
        }
    }
    if all {
        println!("Commands use the current OS. Other entries are catalog only.");
    }
    println!("Use `shine sys info <ITEM>` for details.");
    Ok(())
}

pub async fn handle_info(config: &Config, item_id: &str, diff: bool) -> Result<()> {
    let overlay = crate::config::print_presets_note_and_get_overlay(config)?;
    let os_id = detect_os_id().await?;
    let run_manifest =
        shine_core::runtime::SysRunManifest::inspect(&RealHost, config.shine_dir()).await?;
    let entry = run_manifest.unique_entry(&os_id, item_id)?;
    if let Some(record) = entry
        && record.legacy_file().is_some()
    {
        let runtime = crate::core_runtime::sys_records(config).await?;
        let preset = crate::presets::sys_catalog_entry(
            &os_id,
            config.is_external_presets.then(|| config.presets_dir()),
            overlay,
        );
        super::inspection::check_removed(preset.as_ref(), None)?;
        print_legacy_file(config, &runtime, record, diff).await;
        return Ok(());
    }
    let service = crate::core_runtime::inventory_frontend(config, overlay).await?;
    let runtime = service.runtime();
    let preset = runtime.load_optional_sys_preset(&os_id)?;
    super::inspection::check_removed(preset.as_ref(), entry.is_none().then_some(item_id))?;
    let manifest = preset.map(|p| p.manifest).unwrap_or_default();
    let Some(item) = manifest.items.iter().find(|i| i.id == item_id) else {
        if let Some(e) = entry {
            println!(
                "System Item · {} ({})",
                escape_controls(&e.label),
                escape_controls(item_id)
            );
            println!("  OS             {os_id}");
            println!(
                "  Type           {}",
                if e.managed { "Managed" } else { "Software" }
            );
            if !e.managed {
                println!("  Installed      Unknown");
            }
            println!("  Enabled        {}", yes(recorded_intent(e)));
            println!("  Unknown (preset missing). Cannot verify differences.");
            return Ok(());
        }
        let available = manifest
            .items
            .iter()
            .map(|i| i.id.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        bail!("unknown sys item `{item_id}` for {os_id}. Available: {available}");
    };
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
    let intent = enabled(item, entry);
    println!("  {:<14} {}", "Enabled", intent);
    if entry.is_some_and(|e| e.managed != (item.mode == SysItemMode::Managed) && recorded_intent(e))
    {
        println!("  Type changed. Disable the recorded item before enabling the new type.");
        return Ok(());
    }
    let mut next = None;
    let missing = item
        .required_env
        .iter()
        .filter(|key| {
            runtime
                .context()
                .env
                .get(*key)
                .is_none_or(|v| v.trim().is_empty())
        })
        .cloned()
        .collect::<Vec<_>>();
    if item.mode == SysItemMode::Managed {
        println!("  {:<14} {}", "Driver", driver_name(item.driver));
        if entry.is_some_and(|e| e.managed) {
            let check = ManagedCheck::observe(config, runtime, &os_id, Some(item_id)).await;
            let (_, message) = check.state(item_id);
            println!("  {:<14} {message}", "Resource");
            if diff && intent == "Yes" {
                check.print_diff(runtime, &os_id, item_id).await?;
            }
        } else {
            println!("  Not enabled. No managed resource to compare.");
            next = Some("enable");
        }
    } else {
        let installed = runtime.installed_sys_software(item).await;
        println!(
            "  {:<14} {}",
            "Installed",
            installed.map(yes).unwrap_or("Unknown")
        );
        let applicable = item.integrates_with(config.shell_type.into());
        if applicable && intent == "Yes" {
            shell_status(config, runtime, &os_id, diff.then_some(item_id)).await;
        } else if diff {
            println!(
                "{}",
                if applicable {
                    "  Integration not enabled."
                } else {
                    "  No applicable Shell configuration."
                }
            );
        }
        next = match installed {
            Some(false) => Some("bootstrap"),
            Some(true) if applicable && intent != "Yes" => Some("enable"),
            _ => None,
        };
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
        "Last Status",
        entry
            .map(|entry| status_text(entry.status))
            .unwrap_or("not recorded")
    );
    if let Some(entry) = entry
        && !entry.detail.is_empty()
        && !matches!(entry.receipt, Some(SystemReceipt::SplitDns(_)))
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
    if !missing.is_empty() {
        println!("  Missing user configuration: {}", missing.join(", "));
    } else if let Some(action) = next {
        let item_arg = crate::shell_quote::command_positionals(&[&item.id]);
        println!("  Next: run `shine sys {action} {item_arg}`.");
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

pub async fn handle_init(config: &Config, options: BootstrapCliOptions<'_>) -> Result<()> {
    let os_id = detect_os_id().await?;
    handle_init_for_os(config, &os_id, options).await
}

pub struct BootstrapCliOptions<'a> {
    pub requested: &'a [String],
    pub preset: Option<&'a str>,
    pub dry_run: bool,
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
    super::warn_removed(&runtime, os_id);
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
            plan.as_ref(),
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
