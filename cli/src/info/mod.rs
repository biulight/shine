mod collect;
mod render;
mod resolve;

use crate::config::Config;
use crate::core_runtime::{ConfiguredFrontend, frontend_from_config};
use crate::output::escape_controls;
use crate::status::FileStatus;
use crate::{apps, colors, path_display, shells};
use anyhow::{Context, Result, bail};
use resolve::InfoRef;
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

pub(crate) async fn print_app_inspection_diff(
    config: &Config,
    inspection: &shine_core::runtime::AppFileInspection,
) -> Result<()> {
    let item = collect::app_info_file_from_inspection(inspection.clone())
        .context("App inspection destination is unavailable")?;
    render::print_app_expected_diff(config, &item).await
}

pub(crate) struct UpdateDiffs {
    app_files: Vec<collect::AppInfoFile>,
    shell_files: Vec<collect::ShellInfoFile>,
    frontend: ConfiguredFrontend,
}

type ShellContent<'a> = (PathBuf, Option<&'a [u8]>, Option<&'a [u8]>);

#[derive(Default)]
pub(crate) struct ShellDiffState<'a> {
    snapshots: BTreeMap<String, Vec<shine_core::runtime::ShellSnapshotFileInspection>>,
    contents: BTreeSet<ShellContent<'a>>,
}

impl ShellDiffState<'_> {
    pub(crate) fn print_snapshot(&self, category: &str) {
        if let Some(files) = self.snapshots.get(category) {
            render::print_shell_snapshot_diff(category, files);
        }
    }
}

impl UpdateDiffs {
    async fn for_target(mut frontend: ConfiguredFrontend, target: &str) -> Result<Self> {
        if let Some(rest) = target.strip_prefix("shell/") {
            let (category, command) = rest
                .split_once('/')
                .map_or((rest, None), |(cat, cmd)| (cat, Some(cmd)));
            let scoped = frontend
                .inspect_shell_category_statuses(category)
                .await
                .map_err(shine_core::frontend::FrontendServiceError::into_source)?;
            let installed = scoped.iter().any(|file| {
                file.installed && command.is_none_or(|cmd| cmd == file.file.command_name)
            });
            let presets = frontend.runtime().presets();
            let shell_files = if installed || presets.contains_category("shell", category) {
                let mut files = collect::shell_info_files_from_inspections(scoped);
                if !installed {
                    // Installed aliases take precedence over the available-target fallback.
                    for name in resolve::shell_alias_categories(presets, target, category) {
                        let aliases = frontend
                            .inspect_shell_category_statuses(name)
                            .await
                            .map_err(shine_core::frontend::FrontendServiceError::into_source)?;
                        files.extend(collect::shell_info_files_from_inspections(aliases));
                    }
                }
                files
            } else {
                collect::collect_shell_files(&frontend).await?
            };
            let app_files = if installed {
                Vec::new()
            } else {
                // A qualified spelling can still be an installed App display alias.
                let categories = crate::core_runtime::installed_app_categories(&frontend).await?;
                collect::collect_app_files(&mut frontend, false, categories).await?
            };
            return Ok(Self {
                app_files,
                shell_files,
                frontend,
            });
        }
        let categories = crate::core_runtime::installed_app_categories(&frontend).await?;
        if let Some(category) = target
            .strip_prefix("app/")
            .and_then(|rest| rest.split('/').next())
            && categories.iter().any(|name| name == category)
        {
            // A qualified name can also be a display alias. Only a canonical match
            // establishes the scope without consulting other installed targets.
            let app_files =
                collect::collect_app_files(&mut frontend, false, vec![category.to_owned()]).await?;
            if app_files.iter().any(|file| {
                target == format!("app/{}", file.category.name)
                    || target
                        == format!(
                            "app/{}/{}",
                            file.category.name,
                            file.file.source_rel.display()
                        )
            }) {
                return Ok(Self {
                    app_files,
                    shell_files: Vec::new(),
                    frontend,
                });
            }
        }
        let inspections =
            crate::core_runtime::inspect_app_files(&mut frontend, categories, false).await?;
        Self::collect_with_app_inspections(frontend, inspections).await
    }

    pub(crate) async fn collect_with_app_inspections(
        frontend: ConfiguredFrontend,
        inspections: Vec<shine_core::runtime::AppFileInspection>,
    ) -> Result<Self> {
        let app_files = collect::app_info_files_from_inspections(inspections);
        let shell_files = collect::collect_shell_files(&frontend).await?;
        Ok(Self {
            app_files,
            shell_files,
            frontend,
        })
    }

    pub(crate) async fn print_shell_for_row<'a>(
        &'a self,
        config: &Config,
        label: &str,
        state: &mut ShellDiffState<'a>,
    ) -> Result<()> {
        for file in self.shell_files.iter().filter(|file| {
            file.row_status.pending()
                && format!("{}/{}", file.category.name, file.file.command_name) == label
        }) {
            self.print_shell_update(config, file, state).await?;
        }
        Ok(())
    }

    async fn print_shell_update<'a>(
        &'a self,
        config: &Config,
        file: &'a collect::ShellInfoFile,
        state: &mut ShellDiffState<'a>,
    ) -> Result<()> {
        if file
            .row_status
            .needs_development_trust(config.external_shell_mode)
        {
            // Show the inspected deployment changes without reading additional script bytes.
            render::print_shell_trust_review(config, file);
            return Ok(());
        }
        let category = &file.category.name;
        if !state.snapshots.contains_key(category) {
            let files = self
                .frontend
                .runtime()
                .inspect_shell_snapshot_changes(category)
                .await?;
            state.snapshots.insert(category.clone(), files);
        }
        let files = &state.snapshots[category];
        // Compare complete byte pairs, not truncated display text or hashes. Raw snapshots
        // and transformed output remain separate whenever their evidence differs.
        let content_note = if !crate::status::UpdateChange::includes_content(&file.changes) {
            None
        } else if files.iter().any(|raw| {
            raw.relative_path == file.file.source_rel
                && raw.current_content == file.current_content
                && raw.desired_content == file.desired_content
        }) {
            Some("content diff: see category snapshot")
        } else if !state.contents.insert((
            render::shell_content_path(file),
            file.current_content.as_deref(),
            file.desired_content.as_deref(),
        )) {
            Some("content diff: already shown")
        } else {
            None
        };
        render::print_shell_update_diff(config, file, content_note).await?;
        Ok(())
    }

    pub(crate) async fn print_app_for_row(
        &self,
        config: &Config,
        category: &str,
        source: Option<&std::path::Path>,
    ) -> Result<()> {
        for file in self.app_files.iter().filter(|file| {
            file.status == FileStatus::UpdateAvail
                && file.category.name == category
                && source.is_none_or(|path| file.file.source_rel == path)
        }) {
            render::print_app_update_diff(config, file).await?;
        }
        Ok(())
    }
}

fn app_categories_for_refs(refs: &[InfoRef]) -> Vec<String> {
    refs.iter()
        .filter_map(|item| match item {
            InfoRef::AppCategory(category) | InfoRef::AppFile { category, .. } => {
                Some(category.clone())
            }
            InfoRef::ShellCategory(_) | InfoRef::ShellFile { .. } => None,
        })
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect()
}

fn print_generator_notice(
    files: &[collect::AppInfoFile],
    refs: &[InfoRef],
    run_generators: bool,
    detailed: bool,
) -> (bool, bool) {
    let categories = app_categories_for_refs(refs);
    let relevant = files
        .iter()
        .filter(|file| categories.is_empty() || categories.contains(&file.category.name))
        .collect::<Vec<_>>();
    for file in &relevant {
        if let Some(scope) = &file.code_analysis {
            for line in crate::code_analysis::lines(scope, detailed) {
                println!("{line}");
            }
        }
    }
    let not_evaluated = relevant.iter().any(|file| {
        file.assessment_diagnostic == Some("app_generator_not_evaluated")
            && refs.iter().any(|item| match item {
                InfoRef::AppCategory(category) => &file.category.name == category,
                InfoRef::AppFile { category, source } => {
                    &file.category.name == category && &file.file.source_rel == source
                }
                InfoRef::ShellCategory(_) | InfoRef::ShellFile { .. } => false,
            })
    });
    // Explicit evaluation remains category-scoped. Keep all its failures visible and fatal,
    // including an evaluated sibling outside the selected file's deferred notice scope.
    let failures = relevant
        .iter()
        .filter(|file| {
            matches!(
                file.assessment_diagnostic,
                Some("app_generator_evaluation_failed" | "app_generator_trust_required")
            )
        })
        .collect::<Vec<_>>();

    if !run_generators && not_evaluated {
        println!();
        println!(
            "{}",
            colors::yellow("! Generated configuration was not evaluated.")
        );
        println!(
            "{}",
            colors::dim(
                "  Update status may be incomplete. Re-run with `--run-generators` to evaluate generator output."
            )
        );
    }
    for file in &failures {
        println!();
        let reason = if file.assessment_diagnostic == Some("app_generator_trust_required") {
            "generator trust required"
        } else {
            "generator evaluation failed"
        };
        println!(
            "{}",
            colors::yellow(&format!(
                "! {}/{}: {reason}",
                escape_controls(&file.category.name),
                escape_controls(&file.file.source_rel.display().to_string())
            ))
        );
        if let Some(error) = &file.assessment_error {
            println!("{}", colors::dim(&format!("  {}", escape_controls(error))));
        }
    }
    (!failures.is_empty(), not_evaluated)
}

pub async fn handle_update_target(
    config: &Config,
    target: &str,
    run_generators: bool,
) -> Result<()> {
    let overlay = crate::config::print_presets_note_and_get_overlay(config)?;
    let service = crate::core_runtime::frontend_with_overlay(config, overlay).await?;
    let prepared = ResolvedUpdateTarget::prepare(service, target).await?;
    render_update_target(prepared, config, target, run_generators, false).await
}

pub(crate) struct ResolvedUpdateTarget {
    diffs: UpdateDiffs,
    refs: Vec<InfoRef>,
}

impl ResolvedUpdateTarget {
    pub(crate) async fn prepare(service: ConfiguredFrontend, target: &str) -> Result<Self> {
        let diffs = UpdateDiffs::for_target(service, target).await?;

        let candidates = resolve::build_candidates(&diffs.app_files, &diffs.shell_files);
        let refs = resolve::resolve_target(target, &candidates)?;
        Ok(Self { diffs, refs })
    }

    pub(crate) fn categories(&self) -> BTreeSet<String> {
        self.refs
            .iter()
            .map(|item| match item {
                InfoRef::AppCategory(category) | InfoRef::AppFile { category, .. } => {
                    format!("app/{category}")
                }
                InfoRef::ShellCategory(category) | InfoRef::ShellFile { category, .. } => {
                    format!("shell/{category}")
                }
            })
            .collect()
    }
}

pub(crate) async fn render_update_target(
    prepared: ResolvedUpdateTarget,
    config: &Config,
    target: &str,
    run_generators: bool,
    verbose: bool,
) -> Result<()> {
    let ResolvedUpdateTarget { mut diffs, refs } = prepared;
    let failure = if run_generators {
        let categories = app_categories_for_refs(&refs);
        if categories.is_empty() {
            bail!("--run-generators requires an App target");
        }
        let mut inspections =
            crate::core_runtime::inspect_app_files(&mut diffs.frontend, categories, true).await?;
        // Match the installed target projection before rendering any sibling assessments.
        inspections
            .retain(|file| file.status != FileStatus::NotInstalled && file.destination.is_some());
        let failure =
            crate::generator_review::print_target_generator_review(config, &inspections, verbose);
        diffs.app_files = collect::app_info_files_from_inspections(inspections);
        failure
    } else {
        None
    };
    let mut printed = false;
    let mut shell_diff_state = ShellDiffState::default();

    for item in &refs {
        match item {
            InfoRef::AppCategory(category) => {
                let mut files = diffs
                    .app_files
                    .iter()
                    .filter(|file| &file.category.name == category && app_update_visible(file))
                    .collect::<Vec<_>>();
                files.sort_by_key(|file| file.file.source_rel.clone());
                for file in files {
                    print_update_separator(printed);
                    print_app_update_row(config, file);
                    render::print_app_update_diff(config, file).await?;
                    printed = true;
                }
            }
            InfoRef::AppFile { category, source } => {
                if let Some(file) = diffs.app_files.iter().find(|file| {
                    &file.category.name == category
                        && &file.file.source_rel == source
                        && app_update_visible(file)
                }) {
                    print_app_update_row(config, file);
                    render::print_app_update_diff(config, file).await?;
                    printed = true;
                }
            }
            InfoRef::ShellCategory(category) => {
                let mut files = diffs
                    .shell_files
                    .iter()
                    .filter(|file| {
                        &file.category.name == category
                            && (file.row_status.pending() || file.attention_required)
                    })
                    .collect::<Vec<_>>();
                files.sort_by_key(|file| file.file.command_name.clone());
                for file in files {
                    print_update_separator(printed);
                    print_shell_update_row(file);
                    if !file.attention_required {
                        diffs
                            .print_shell_update(config, file, &mut shell_diff_state)
                            .await?;
                    }
                    printed = true;
                }
                shell_diff_state.print_snapshot(category);
            }
            InfoRef::ShellFile { category, command } => {
                if let Some(file) = diffs.shell_files.iter().find(|file| {
                    &file.category.name == category
                        && &file.file.command_name == command
                        && (file.row_status.pending() || file.attention_required)
                }) {
                    print_shell_update_row(file);
                    if !file.attention_required {
                        diffs
                            .print_shell_update(config, file, &mut shell_diff_state)
                            .await?;
                    }
                    shell_diff_state.print_snapshot(category);
                    printed = true;
                }
            }
        }
    }

    if let Some(failure) = failure {
        if verbose {
            eprintln!("\n{}  {failure}.", colors::bold_stderr("Result"));
        }
        return Err(crate::output::ReportedCommandFailure.into());
    }
    let incomplete =
        !run_generators && print_generator_notice(&diffs.app_files, &refs, false, true).1;
    if !printed && !incomplete {
        println!(
            "{}",
            colors::dim(&format!(
                "No update available for {}.",
                escape_controls(target)
            ))
        );
    }
    Ok(())
}

fn print_update_separator(printed: bool) {
    if printed {
        println!();
    }
}

fn print_shell_update_row(file: &collect::ShellInfoFile) {
    let symbol = if file.attention_required { "!" } else { "↑" };
    println!(
        "  {}  {}/{}  {}",
        colors::symbol(symbol),
        escape_controls(&file.category.name),
        escape_controls(&file.file.command_name),
        colors::status_label(file.status, symbol)
    );
    if file.attention_required {
        let target = format!("{}/{}", file.category.name, file.file.command_name);
        let removal = if target.chars().any(char::is_control) {
            "shine shell uninstall with the original target (control characters; copyable command omitted)".to_string()
        } else {
            format!(
                "`shine shell uninstall {}`",
                crate::shell_quote::command_positionals(&[&target])
            )
        };
        println!(
            "    Installed files are preserved. Restore the Preset or inspect the launcher before retrying; use {removal} for explicit removal."
        );
    }
}

fn app_update_visible(file: &collect::AppInfoFile) -> bool {
    file.manual.is_some()
        || file.restore
        || matches!(
            file.status,
            FileStatus::UpdateAvail
                | FileStatus::DestinationConflict
                | FileStatus::Missing
                | FileStatus::UserModified
        )
}

fn print_app_update_row(config: &Config, file: &collect::AppInfoFile) {
    let label = escape_controls(&crate::status::app_file_label(
        &file.category.name,
        &file.file,
    ));
    if crate::status::skipped_app_relocation(
        file.status,
        file.manifest_entry.as_ref(),
        Some(&file.destination),
    ) {
        println!("  !  {}  user modified; relocation skipped", label);
    } else if file.restore {
        let target = crate::shell_quote::command_arg(&format!("app/{}", file.category.name));
        let reason = if file.status == FileStatus::Partial {
            "missing managed keys"
        } else {
            "destination missing"
        };
        println!("  !  {label}  {reason}. Review restoration with `shine upgrade {target}`.");
    } else if file.status == FileStatus::UserModified && file.secret.is_none() {
        println!(
            "  ~  {label}  Local changes preserved. Use `shine info <TARGET> --diff` to compare."
        );
    } else if file.secret == Some(shine_core::runtime::secret_files::SecretFileState::Verify) {
        println!("  !  {label}");
    } else if file.status == FileStatus::DestinationConflict {
        println!(
            "  !  {label}  {}",
            crate::status::app_destination_conflict(file.assessment_diagnostic)
        );
    } else {
        let (sym, status) = crate::status::app_status_presentation(file.status);
        println!(
            "  {}  {}  {}  {}  {}",
            colors::symbol(sym),
            label,
            colors::dim("→"),
            colors::dim(&escape_controls(&path_display::format_home(
                &file.destination,
                &config.home_dir
            ))),
            colors::status_label(status, sym),
        );
    }
    if let Some(hint) = file.manual_hint() {
        println!("     {hint}");
    }
    if let Some(hint) = file.secret.and_then(crate::status::secret_file_notice) {
        println!("     {hint}");
    }
}

pub async fn handle_info(
    config: &Config,
    target: &str,
    diff: bool,
    verbose: bool,
    run_generators: bool,
) -> Result<()> {
    let UpdateDiffs {
        mut app_files,
        shell_files,
        frontend: mut service,
    } = UpdateDiffs::for_target(frontend_from_config(config).await?, target).await?;

    let candidates = resolve::build_candidates(&app_files, &shell_files);
    let refs = match resolve::resolve_target(target, &candidates) {
        Ok(refs) => refs,
        Err(installed_error) => {
            if verbose || (diff && !run_generators) {
                return Err(installed_error.context(
                    "--verbose requires an installed target; --diff for an available App also requires --run-generators",
                ));
            }
            return handle_available_info(
                config,
                &mut service,
                target,
                installed_error,
                run_generators,
                diff,
            )
            .await;
        }
    };

    if run_generators {
        let categories = app_categories_for_refs(&refs);
        if categories.is_empty() {
            bail!("--run-generators requires an App target");
        }
        app_files = collect::collect_app_files(&mut service, true, categories).await?;
    }
    crate::config::print_presets_note_with_overlay(
        config,
        service.runtime().context().overlay_dir.as_deref(),
    );

    let mut first = true;
    for item in &refs {
        if !first {
            println!();
        }
        first = false;
        match item {
            InfoRef::AppCategory(category) => {
                let mut files: Vec<_> = app_files
                    .iter()
                    .filter(|f| &f.category.name == category)
                    .cloned()
                    .collect();
                files.sort_by_key(|f| f.file.source_rel.clone());
                for (index, file) in files.iter().enumerate() {
                    if index > 0 {
                        println!();
                    }
                    render::print_app_file(config, file, diff, verbose).await?;
                }
            }
            InfoRef::AppFile { category, source } => {
                let file = app_files
                    .iter()
                    .find(|f| &f.category.name == category && &f.file.source_rel == source)
                    .ok_or_else(|| anyhow::anyhow!("installed app config not found"))?;
                render::print_app_file(config, file, diff, verbose).await?;
            }
            InfoRef::ShellCategory(category) => {
                let mut files: Vec<_> = shell_files
                    .iter()
                    .filter(|f| &f.category.name == category)
                    .cloned()
                    .collect();
                files.sort_by_key(|f| f.file.command_name.clone());
                for (index, file) in files.iter().enumerate() {
                    if index > 0 {
                        println!();
                    }
                    render::print_shell_file(config, file, diff, verbose).await?;
                }
            }
            InfoRef::ShellFile { category, command } => {
                let file = shell_files
                    .iter()
                    .find(|f| &f.category.name == category && &f.file.command_name == command)
                    .ok_or_else(|| anyhow::anyhow!("installed shell preset not found"))?;
                render::print_shell_file(config, file, diff, verbose).await?;
            }
        }
    }

    let (generator_failed, _) =
        print_generator_notice(&app_files, &refs, run_generators, verbose || diff);
    if generator_failed {
        bail!("one or more App generators could not be evaluated");
    }

    Ok(())
}

async fn handle_available_info(
    config: &Config,
    service: &mut ConfiguredFrontend,
    target: &str,
    installed_error: anyhow::Error,
    run_generators: bool,
    diff: bool,
) -> Result<()> {
    if target.trim().is_empty() {
        return Err(installed_error);
    }
    let (is_app, operand) = if let Some(rest) = target.strip_prefix("app/") {
        let category = rest.split('/').next().unwrap_or_default();
        if category.is_empty() || rest.contains('/') {
            return Err(installed_error);
        }
        (true, category)
    } else if let Some(rest) = target.strip_prefix("shell/") {
        if rest.is_empty() {
            return Err(installed_error);
        }
        if run_generators {
            bail!("--run-generators requires an App target");
        }
        (false, rest)
    } else {
        let runtime = service.runtime();
        let app_matches = !target.contains('/')
            && runtime.presets().contains_category("app", target)
            && !runtime.app_categories(Some(target))?.is_empty();
        let shell_categories = runtime.shell_categories(None)?;
        let shell_matches = if let Some((name, command)) = target.split_once('/') {
            shell_categories.iter().any(|category| {
                category.name == name
                    && category
                        .files
                        .iter()
                        .any(|file| file.command_name == command)
            })
        } else {
            shell_categories.iter().any(|category| {
                category.name == target
                    || category
                        .files
                        .iter()
                        .any(|file| file.command_name == target)
            })
        };

        match (app_matches, shell_matches) {
            (true, false) => (true, target),
            (false, true) if run_generators => bail!("--run-generators requires an App target"),
            (false, true) => (false, target),
            (true, true) => {
                bail!(
                    "ambiguous available target `{target}`; use `app/{target}` or `shell/{target}`"
                )
            }
            (false, false) => return Err(installed_error),
        }
    };
    if is_app {
        apps::print_info_note(config, service.runtime().context().overlay_dir.as_deref());
        Box::pin(apps::print_info(
            config,
            service,
            operand,
            run_generators,
            diff,
        ))
        .await
    } else {
        crate::config::print_presets_note_with_overlay(
            config,
            service.runtime().context().overlay_dir.as_deref(),
        );
        Box::pin(shells::print_info(service, operand)).await
    }
}
