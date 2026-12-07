//! Configuration and release checks, explicit generator evaluation and independent error policies.

use crate::config::Config;
use crate::core_runtime::UpdatePresets;
use crate::generator_review::GeneratorCheckFailure;
use crate::update_check::UpdateStatus;
use crate::{colors, info, list, update_check, version};
use anyhow::{Result, bail};

pub async fn handle_update(
    config: &Config,
    target: Option<&str>,
    diff: bool,
    verbose: bool,
    refresh_release: bool,
    run_generators: bool,
) -> Result<()> {
    let presets = UpdatePresets::capture(config).await?;
    handle_captured_update(
        config,
        presets,
        target,
        diff,
        verbose,
        refresh_release,
        run_generators,
    )
    .await
}

async fn handle_captured_update(
    config: &Config,
    presets: UpdatePresets,
    target: Option<&str>,
    diff: bool,
    verbose: bool,
    refresh_release: bool,
    run_generators: bool,
) -> Result<()> {
    if let Some(target) = target {
        return handle_targeted_update(config, &presets, target, verbose, run_generators).await;
    }
    let compatibility = crate::preset_migration::compatibility_from_snapshot(
        &presets.snapshot,
        &presets.managed_roots,
        None,
    )
    .await?;
    let migration_required = crate::preset_migration::compatibility_required(&compatibility);
    crate::preset_migration::print_compatibility(&compatibility);
    if verbose {
        crate::config::print_presets_note_with_overlay(config, presets.overlay.as_deref());
    }
    let frontend = presets.frontend(config).await;

    let generator_overview = verbose && run_generators && !diff;
    let config_updates = async {
        let service = frontend?;
        if verbose {
            Box::pin(list::status_with_frontend(
                config,
                service,
                diff,
                run_generators,
            ))
            .await?;
            if !generator_overview {
                println!();
            }
            Ok(true)
        } else {
            Box::pin(list::update_with_frontend(
                config,
                service,
                diff,
                run_generators,
            ))
            .await
        }
    }
    .await;
    let (mut printed_update, config_update_error) = match config_updates {
        Ok(printed) => (printed, None),
        Err(error)
            if error.is::<crate::output::ReportedCommandFailure>()
                || error.is::<GeneratorCheckFailure>() =>
        {
            (false, Some(error))
        }
        Err(error) => {
            eprintln!(
                "{}",
                colors::yellow_stderr(&format!(
                    "warning: configuration update check failed: {error:#}"
                ))
            );
            (false, Some(error))
        }
    };

    let current = version::semver();
    if generator_overview {
        println!("\n{}", colors::bold("Shine version"));
        println!("  Installed version: {current}");
    } else if verbose {
        println!("Checking for updates (current: {current})...");
    }

    let update_status = if refresh_release {
        update_check::check_for_update_forced(config).await
    } else {
        update_check::check_for_update(config).await
    };

    let release_check_completed = update_status.is_ok();
    match update_status {
        Ok(UpdateStatus::UpToDate) => {
            if verbose {
                println!(
                    "{}",
                    colors::green(&format!("shine {current} is up to date."))
                );
            }
        }
        Ok(UpdateStatus::UpdateAvailable { latest }) => {
            if printed_update && !verbose {
                println!();
            }
            println!(
                "{}",
                colors::yellow(&format!(
                    "A newer version of shine is available: {current} -> {latest}."
                ))
            );
            println!("Run `shine self upgrade` to install it.");
            printed_update = true;
        }
        Ok(UpdateStatus::UpdateRequired { latest }) => {
            if printed_update && !verbose {
                println!();
            }
            println!(
                "{}",
                colors::yellow(&format!(
                    "A newer patch release of shine is available: {current} -> {latest}."
                ))
            );
            println!("Run `shine self upgrade` to install it.");
            printed_update = true;
        }
        Err(e) => {
            if generator_overview {
                let reason = update_check::rate_limit_http_status(&e)
                    .map(|status| {
                        format!("GitHub API rate limit reached (HTTP {})", status.as_u16())
                    })
                    .unwrap_or_else(|| crate::output::escape_controls(&e.to_string()));
                eprintln!("  {}  Check skipped · {reason}", colors::yellow_stderr("!"));
            } else {
                eprintln!("{}", format_update_check_failure_warning(&e));
            }
        }
    }

    if !printed_update && config_update_error.is_none() && !migration_required {
        println!(
            "{}",
            colors::dim(if release_check_completed {
                "Nothing to update."
            } else {
                "No configuration updates found; Shine version check incomplete."
            })
        );
    }

    if let Some(error) = config_update_error {
        if error.is::<GeneratorCheckFailure>() {
            eprintln!("\n{}  {error}.", colors::bold_stderr("Result"));
            return Err(crate::output::ReportedCommandFailure.into());
        }
        return Err(error);
    }
    if migration_required {
        bail!(
            "{}",
            crate::preset_migration::compatibility_failure_message(&compatibility)
        );
    }

    Ok(())
}

async fn handle_targeted_update(
    config: &Config,
    presets: &UpdatePresets,
    target: &str,
    verbose: bool,
    run_generators: bool,
) -> Result<()> {
    use crate::preset_migration::{compatibility_for_categories, compatibility_from_snapshot};
    // Qualified operands can provide migration guidance even when the installed
    // source or trust store cannot be loaded. A file alias needs the installed resolver.
    let early = match crate::preset_migration::qualified_app_shell_category(target) {
        Some(category) => {
            let scope = std::collections::BTreeSet::from([category]);
            let plan = compatibility_for_categories(
                &presets.snapshot,
                &presets.managed_roots,
                Some(&scope),
            )
            .await?;
            Some((scope, plan))
        }
        _ => None,
    };
    let resolved = async {
        let frontend = presets.frontend(config).await?;
        info::ResolvedUpdateTarget::prepare(frontend, target).await
    }
    .await;
    let scope = resolved
        .as_ref()
        .ok()
        .map(info::ResolvedUpdateTarget::categories);
    let compatibility = match (scope, early) {
        (Some(scope), Some((hint, plan))) if scope == hint => plan,
        (Some(scope), _) => {
            compatibility_for_categories(&presets.snapshot, &presets.managed_roots, Some(&scope))
                .await?
        }
        (None, Some((_, plan))) => plan,
        (None, None) => {
            compatibility_from_snapshot(&presets.snapshot, &presets.managed_roots, Some(target))
                .await?
        }
    };
    crate::preset_migration::print_compatibility(&compatibility);
    crate::config::print_presets_note_with_overlay(config, presets.overlay.as_deref());
    info::render_update_target(resolved?, config, target, run_generators, verbose).await?;
    if crate::preset_migration::compatibility_required(&compatibility) {
        bail!(
            "{}",
            crate::preset_migration::compatibility_failure_message(&compatibility)
        );
    }
    Ok(())
}

fn format_update_check_failure_warning(err: &anyhow::Error) -> String {
    colors::yellow_stderr(&format!("warning: skipped shine version check: {err}"))
}

#[cfg(test)]
mod tests;
