use super::metadata;
use crate::colors;
use crate::config::Config;
use crate::output::escape_controls;
use crate::path_display;
use crate::status::FileStatus;
use anyhow::Result;
use shine_core::runtime::AppFileInspection;
use shine_core::runtime::secret_files::SecretFileState;
use std::collections::BTreeMap;
use std::path::Path;

pub async fn handle_info(
    config: &Config,
    category: &str,
    run_generators: bool,
    diff: bool,
) -> Result<()> {
    let overlay = config.checked_presets_overlay_dir()?;
    print_info_note(config, overlay);
    let mut frontend = crate::core_runtime::frontend_with_overlay(config, overlay).await?;
    print_info(config, &mut frontend, category, run_generators, diff).await
}

pub(crate) fn print_info_note(config: &Config, overlay: Option<&Path>) {
    for line in crate::config::presets_source_note_lines(config, overlay) {
        println!("{line}");
    }
    println!();
}

pub(crate) async fn print_info(
    config: &Config,
    frontend: &mut crate::core_runtime::ConfiguredFrontend,
    category: &str,
    run_generators: bool,
    diff: bool,
) -> Result<()> {
    let inspections =
        crate::core_runtime::inspect_app_files(frontend, vec![category.to_owned()], run_generators)
            .await?;
    let selected = inspections
        .iter()
        .filter(|inspection| inspection.category.name == category)
        .collect::<Vec<_>>();
    let cat = selected
        .first()
        .map(|inspection| &inspection.category)
        .ok_or_else(|| {
            anyhow::anyhow!(
                "app preset category not found: {}",
                escape_controls(category)
            )
        })?;

    // Header
    if let Some(desc) = &cat.description {
        println!(
            "{}  {}",
            colors::bold(&escape_controls(&cat.name)),
            colors::dim(&escape_controls(desc))
        );
    } else {
        println!("{}", colors::bold(&escape_controls(&cat.name)));
    }
    println!();

    // A declaration that no file uses may be unresolvable. Each row still has its
    // own resolved destination, so display those paths without a root in that case.
    let runtime = frontend.runtime();
    let home = &runtime.context().home_dir;
    let destination_root = runtime.app_category_destination_root(cat).ok().flatten();
    if let Some(root) = &destination_root {
        println!(
            "  {}  {}",
            colors::dim("Destination"),
            escape_controls(&path_display::format_home(root, home))
        );
    }
    println!("  {}  {}", colors::dim("Files      "), selected.len());
    println!();

    for inspection in &selected {
        print_app_info_file(inspection, destination_root.as_deref(), home);
        if let Some(hint) = inspection
            .secret
            .and_then(crate::status::secret_file_notice)
        {
            println!("       {hint}");
        }
        if let Some(hint) = crate::status::manual_generator_hint(inspection) {
            println!("       {hint}");
        }
        if inspection.status == FileStatus::UpdateAvail
            && inspection.manual.is_none()
            && inspection.assessment_diagnostic == Some("app_personal_keys_only")
        {
            println!(
                "       Upgrade updates only the installation record for personal settings. No file is required."
            );
        }
        if diff {
            crate::info::print_app_inspection_diff(config, inspection).await?;
        }
    }

    for inspection in &selected {
        if let Some(scope) = &inspection.code_analysis {
            for line in crate::code_analysis::lines(scope, true) {
                println!("{line}");
            }
        }
    }
    let generator_failures = selected
        .iter()
        .filter(|inspection| {
            matches!(
                inspection.assessment_diagnostic,
                Some("app_generator_evaluation_failed" | "app_generator_trust_required")
            )
        })
        .collect::<Vec<_>>();
    for inspection in &generator_failures {
        println!();
        let reason = if inspection.assessment_diagnostic == Some("app_generator_trust_required") {
            "generator trust required"
        } else {
            "generator evaluation failed"
        };
        println!(
            "{}",
            colors::yellow(&format!(
                "! {}: {reason}",
                escape_controls(&inspection.file.source_rel.display().to_string())
            ))
        );
        if let Some(error) = &inspection.assessment_error {
            println!("{}", colors::dim(&format!("  {}", escape_controls(error))));
        }
    }

    print_app_info_summary(&selected, category);

    if !generator_failures.is_empty() {
        anyhow::bail!("one or more App generators could not be evaluated");
    }
    Ok(())
}

fn print_app_info_file(inspection: &AppFileInspection, root: Option<&Path>, home: &Path) {
    let detail_indent = "       ";
    let source = inspection.file.source_rel.as_path();
    let destination = inspection.destination.as_deref();
    let relative_destination =
        destination.and_then(|destination| destination.strip_prefix(root?).ok());
    let inline_mapping = relative_destination
        .filter(|relative| *relative != source)
        .map_or_else(String::new, |relative| {
            let target = escape_controls(&path_display::format(relative));
            format!("  {}", colors::dim(&format!("→ {target}")))
        });
    let (label, symbol) = match inspection.secret {
        Some(SecretFileState::Verify) => ("verification required", "!"),
        Some(SecretFileState::Manual) => ("manual export", "·"),
        _ if inspection.status == FileStatus::DestinationConflict => (
            crate::status::app_destination_conflict(inspection.assessment_diagnostic),
            "!",
        ),
        _ => app_info_status(inspection.status),
    };
    let status = colors::status_label(&format!("[{label}]"), symbol);
    println!(
        "  {}  {}  {status}{inline_mapping}",
        colors::symbol(symbol),
        escape_controls(&path_display::format(source))
    );
    if let Some(entry) = &inspection.manifest_entry
        && let shine_core::install::AppInstallStrategy::JsonMerge {
            managed_keys,
            personal_keys,
        } = &entry.install_strategy
    {
        let names = |keys: Vec<&String>| {
            keys.into_iter()
                .map(|k| escape_controls(k))
                .collect::<Vec<_>>()
                .join(", ")
        };
        if !managed_keys.is_empty() {
            println!(
                "{detail_indent}Shine manages: {}",
                names(managed_keys.iter().collect())
            );
        }
        if !personal_keys.is_empty() {
            println!(
                "{detail_indent}Personal (kept on uninstall): {}",
                names(personal_keys.iter().collect())
            );
        }
        if let shine_core::install::AppInstallStrategy::JsonMerge {
            personal_keys: next,
            ..
        } = &inspection.file.install_strategy
        {
            let new = next.difference(personal_keys).collect::<Vec<_>>();
            if !new.is_empty() {
                println!(
                    "{detail_indent}Personal (choose on upgrade): {}",
                    names(new)
                );
            }
        }
    }
    if let Some(description) = &inspection.file.description {
        println!(
            "{detail_indent}{}",
            colors::dim(&escape_controls(description))
        );
    }
    if relative_destination.is_none() {
        let detail = match destination {
            Some(path) => format!(
                "→ {}",
                escape_controls(&path_display::format_home(path, home))
            ),
            None => "(destination unresolvable)".to_string(),
        };
        println!("{detail_indent}{}", colors::dim(&detail));
    }
}

fn app_info_status(status: FileStatus) -> (&'static str, &'static str) {
    match status {
        FileStatus::DestinationConflict => ("destination occupied", "!"),
        FileStatus::NotInstalled => ("not installed", "✗"),
        FileStatus::UpToDate => ("up to date", "✓"),
        FileStatus::UpdateAvail => ("update available", "↑"),
        FileStatus::GeneratorNotEvaluated => ("generator not evaluated", "!"),
        FileStatus::GeneratorEvaluationFailed => ("generator evaluation failed", "!"),
        FileStatus::GeneratorTrustRequired => ("generator trust required", "!"),
        FileStatus::Partial => ("missing managed keys", "~"),
        FileStatus::UserModified => ("user modified", "~"),
        FileStatus::Missing => ("missing on disk", "!"),
    }
}

pub(crate) fn reviewable_personal_keys(file: &AppFileInspection) -> Vec<&String> {
    use shine_core::install::AppInstallStrategy::JsonMerge;
    let Some(JsonMerge { personal_keys, .. }) =
        file.manifest_entry.as_ref().map(|e| &e.install_strategy)
    else {
        return Vec::new();
    };
    let declared = file
        .category
        .files
        .iter()
        .find(|declared| declared.source_rel == file.file.source_rel);
    match declared.map(|f| &f.install_strategy) {
        Some(JsonMerge { managed_keys, .. }) => managed_keys
            .iter()
            .filter(|key| personal_keys.contains(*key))
            .collect(),
        _ => Vec::new(),
    }
}

fn print_app_info_summary(files: &[&AppFileInspection], category: &str) {
    let mut counts = BTreeMap::new();
    let mut deferred = 0;
    let mut conflicts = 0;
    let mut verification = 0;
    let mut manual = 0;
    for file in files {
        if file.secret == Some(SecretFileState::Verify) {
            verification += 1;
        } else if file.secret == Some(SecretFileState::Manual) {
            manual += 1;
        } else if file.status == FileStatus::DestinationConflict {
            conflicts += 1;
        } else if file.status != FileStatus::GeneratorNotEvaluated
            || file.assessment_diagnostic == Some("app_generator_trigger_missing")
        {
            *counts.entry(file.status).or_insert(0) += 1;
        }
        // A missing, modified, or uninstalled file can also have deferred generator output.
        if file.assessment_diagnostic == Some("app_generator_not_evaluated") {
            deferred += 1;
        }
    }
    if deferred > 0 {
        counts.insert(FileStatus::GeneratorNotEvaluated, deferred);
    }
    let mut summary = counts
        .iter()
        .map(|(&status, &count)| {
            let label = match (status, count) {
                (FileStatus::GeneratorNotEvaluated, 2..) => "generators not evaluated",
                (FileStatus::GeneratorEvaluationFailed, 2..) => "generator evaluations failed",
                _ => app_info_status(status).0,
            };
            format!("{count} {label}")
        })
        .collect::<Vec<_>>();
    if verification > 0 {
        summary.push(format!("{verification} requiring verification"));
    }
    if manual > 0 {
        summary.push(format!("{manual} for manual export"));
    }
    if conflicts > 0 {
        let label = if files.iter().any(|f| {
            matches!(
                f.assessment_diagnostic,
                Some("app_recreation_privilege_changed" | "app_strategy_privilege_changed")
            )
        }) {
            "blocked"
        } else if conflicts == 1 {
            "destination occupied"
        } else {
            "destinations occupied"
        };
        summary.push(format!("{conflicts} {label}"));
    }
    println!("\n  {}", summary.join(" · "));

    let controls = category.chars().any(char::is_control);
    if deferred > 0 {
        let hint = if controls {
            "Re-run with `--run-generators` and the original category (control characters; copyable command omitted).".to_string()
        } else {
            let command = if category.starts_with('-') {
                let operand = crate::shell_quote::command_positionals(&[category]);
                format!("shine app info --run-generators {operand}")
            } else {
                let operand = crate::shell_quote::command_arg(category);
                format!("shine app info {operand} --run-generators")
            };
            format!("Run generators to check output with `{command}`.")
        };
        println!("  {}", colors::dim(&hint));
    }

    let target_arg = crate::shell_quote::command_arg(&format!("app/{category}"));
    if !controls
        && files
            .iter()
            .any(|file| !reviewable_personal_keys(file).is_empty())
    {
        println!("  To review personal settings: shine upgrade {target_arg} --review-keys");
    }

    if files.iter().any(|file| file.category_install_blocked) {
        if !controls
            && files
                .iter()
                .any(|file| file.assessment_diagnostic == Some("app_restore_requires_upgrade"))
        {
            println!(
                "  Review restoration of missing files or missing managed keys with `shine upgrade {target_arg}`."
            );
        }
        return;
    }
    let install = format!("shine install {target_arg}");
    let restorable = files.iter().any(|file| {
        file.status == FileStatus::Missing
            && file.secret
                != Some(SecretFileState::Missing {
                    auto_decrypt: false,
                })
    });
    if restorable || counts.contains_key(&FileStatus::Partial) {
        print_app_install_hint(controls, &install, "restore missing files or managed keys");
    } else if counts.contains_key(&FileStatus::NotInstalled) {
        print_app_install_hint(controls, &install, "install");
    }

    if files.iter().any(|file| {
        file.status == FileStatus::UserModified
            && file
                .manifest_entry
                .as_ref()
                .is_some_and(|entry| Some(&entry.destination) == file.destination.as_ref())
    }) {
        print_app_install_hint(
            controls,
            &format!("{install} --replace-managed"),
            "replace user-modified managed files",
        );
    }
}

fn print_app_install_hint(controls: bool, command: &str, purpose: &str) {
    let hint = if controls {
        format!(
            "Use shine install with the original target (control characters; copyable command omitted) to {purpose}."
        )
    } else {
        format!("Run `{command}` to {purpose}.")
    };
    println!("  {}", colors::dim(&hint));
}

pub async fn handle_list(config: &Config) -> Result<()> {
    handle_list_with_presets_note(config, true).await
}

#[doc(hidden)]
pub async fn handle_list_with_presets_note(
    config: &Config,
    print_presets_note: bool,
) -> Result<()> {
    let overlay = config.checked_presets_overlay_dir()?;
    if print_presets_note {
        print_info_note(config, overlay);
    }
    let service = crate::core_runtime::frontend_with_overlay(config, overlay).await?;
    let categories = service.runtime().app_categories(None)?;
    print_categories(&categories);
    Ok(())
}

pub(crate) fn print_categories(categories: &[metadata::AppCategory]) {
    if categories.is_empty() {
        println!("{}", colors::dim("No app preset categories found."));
        return;
    }

    println!("{}\n", colors::bold("App Preset Categories"));

    let name_width = categories
        .iter()
        .map(|c| console::measure_text_width(&escape_controls(&c.name)))
        .max()
        .unwrap_or(0);
    let description_indent = " ".repeat(4 + name_width);

    for cat in categories {
        let effective_desc = cat.description.as_deref().or_else(|| {
            if cat.files.len() == 1 {
                cat.files[0].description.as_deref()
            } else {
                None
            }
        });

        let name = escape_controls(&cat.name);
        if let Some(description) = effective_desc
            .map(escape_controls)
            .filter(|description| !description.trim().is_empty())
        {
            let name_pad =
                " ".repeat(name_width.saturating_sub(console::measure_text_width(&name)));
            let mut output = String::new();
            crate::preset_report::write_wrapped_with_continuation(
                &mut output,
                &format!("  {name}{name_pad}  "),
                &description_indent,
                &description,
            );
            print!("{output}");
        } else {
            println!("  {name}");
        }
    }

    println!();
    for hint in [
        "View files and status with `shine app info <CATEGORY>`.",
        "Preview installation with `shine app install <CATEGORY> --dry-run`.",
    ] {
        println!("{}", colors::dim(hint));
    }
}
