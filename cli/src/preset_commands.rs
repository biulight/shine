use anyhow::{Result, bail};
use std::path::PathBuf;

use crate::commands::OverlayLinkCommand;
use crate::config::{self, Config};
use crate::output::escape_controls;
use crate::preset_report::count_phrase;
use crate::{colors, presets};

pub(crate) fn write_template(kind: &str, force: bool, template: &str) -> Result<()> {
    let dir = std::env::current_dir()?;
    let output =
        crate::persist::external_output(&config::early_runtime_dir()?, &dir.join("shine.toml"))?;
    let (path, overwritten) =
        shine_core::init_template::write_checked_template(&dir, force, template, || {
            output.verify()
        })?;
    let action = if overwritten { "Updated" } else { "Created" };
    println!(
        "{action} {kind} preset template: {}",
        escape_controls(&path.display().to_string())
    );
    Ok(())
}

pub async fn handle_preset_copy(target: &str, force: bool) -> Result<()> {
    use anyhow::Context as _;

    let current_dir = std::env::current_dir().context("reading current directory")?;
    println!(
        "Copying built-in preset {} to {} ...",
        crate::output::escape_controls(target),
        crate::output::escape_controls(&current_dir.display().to_string())
    );

    let report = copy_embedded_preset(target, &current_dir, force).await?;
    print_extract_report(&report);

    println!();
    println!(
        "Tip: delete files you do not plan to customize so they continue to follow built-in updates."
    );
    print_activation_hint("shine preset overlay link", &current_dir);

    Ok(())
}

async fn copy_embedded_preset(
    target: &str,
    target_dir: &std::path::Path,
    force: bool,
) -> Result<presets::ExtractReport> {
    crate::commands::parse_copy_target(target).map_err(anyhow::Error::msg)?;
    let paths = presets::embedded_asset_paths(target);
    if paths.is_empty() {
        bail!("built-in preset not found: {}", escape_controls(target));
    }
    presets::extract_embedded_prefix(target, target_dir, force).await
}

fn print_extract_report(report: &presets::ExtractReport) {
    let created = report.created.len();
    let overwritten = report.overwritten.len();
    let skipped = report.skipped.len();

    if created > 0 {
        println!(
            "{}",
            colors::green(&format!(
                "  {} created",
                count_phrase(created, "file", "files")
            ))
        );
    }
    if overwritten > 0 {
        println!(
            "{}",
            colors::yellow(&format!(
                "  {} updated (overwritten)",
                count_phrase(overwritten, "file", "files")
            ))
        );
    }
    if skipped > 0 {
        println!(
            "  {} skipped (already exist; use --force to overwrite)",
            count_phrase(skipped, "file", "files")
        );
    }
}

pub async fn handle_preset_export(
    config: &Config,
    dir: Option<PathBuf>,
    force: bool,
) -> Result<()> {
    use anyhow::Context as _;

    let mut refreshed = None;
    let (config, target, overlay, export) = loop {
        let config = refreshed.as_ref().unwrap_or(config);
        let target = dir.as_deref().unwrap_or_else(|| config.presets_dir());
        config.check_manual_directory(target).with_context(|| {
            format!(
                "creating export directory: {}",
                escape_controls(&target.display().to_string())
            )
        })?;
        let overlay = config.checked_presets_overlay_dir()?;
        let export = presets::PresetAssetReader::new(overlay).prepare_export(target, force)?;
        config.check_manual_outputs(export.verify_destination()?, export.output_paths())?;
        let updated = config.initialize_after_export_preflight().await?;
        // Initialization can wait on a different writer even when it returns
        // no new configuration. Never follow an alias retargeted during that wait.
        config.check_manual_outputs(export.verify_destination()?, export.output_paths())?;
        if let Some(updated) = updated {
            refreshed = Some(updated);
            continue;
        }
        break (config, target, overlay, export);
    };

    println!(
        "Exporting {} to {} ...",
        if overlay.is_some() {
            "built-in presets with overlay overrides and additions"
        } else {
            "built-in presets"
        },
        crate::output::escape_controls(&target.display().to_string())
    );

    let report = export.extract(config.shine_dir()).await?;

    let created = report.created.len();
    let overwritten = report.overwritten.len();
    let skipped = report.skipped.len();
    print_extract_report(&report);
    if created == 0 && overwritten == 0 && skipped == 0 {
        println!("  No files exported (empty embedded asset set).");
    }

    if !config.is_external_presets {
        println!();
        print_activation_hint("shine preset link", target);
    }

    Ok(())
}

// Show a command template and a separate display-only path, not shell-specific code.
fn print_activation_hint(command: &str, path: &std::path::Path) {
    println!("Tip: activate this directory with `{command} <PATH>`.");
    println!("  PATH (display-escaped): {:?}", path.to_string_lossy());
}

/// Which override a `handle_link`-style command is pointing at. The two link
/// commands share the same expand/create/stat/canonicalize prelude but differ
/// in which config field they touch and what they print afterward.
enum LinkKind {
    Presets,
    Overlay,
}

async fn handle_link(
    config: &Config,
    path: PathBuf,
    create: bool,
    kind: LinkKind,
    live: bool,
) -> Result<()> {
    use anyhow::Context as _;

    let raw = path
        .to_str()
        .context("preset source path is not valid UTF-8")?;
    let expanded = config::full_expand_with_home(raw, &config.home_dir)
        .with_context(|| format!("expanding path: {}", escape_controls(raw)))?;
    let expanded = PathBuf::from(expanded);

    if create {
        config.user_write_target()?;
        config.check_manual_directory(&expanded).with_context(|| {
            format!(
                "creating directory: {}",
                escape_controls(&expanded.display().to_string())
            )
        })?;
        tokio::fs::create_dir_all(&expanded)
            .await
            .with_context(|| {
                format!(
                    "creating directory: {}",
                    escape_controls(&expanded.display().to_string())
                )
            })?;
    }

    let meta = tokio::fs::metadata(&expanded).await.with_context(|| {
        if create {
            format!(
                "accessing directory: {}",
                escape_controls(&expanded.display().to_string())
            )
        } else {
            format!(
                "path does not exist: {} (use --create to create it)",
                escape_controls(&expanded.display().to_string())
            )
        }
    })?;

    if !meta.is_dir() {
        bail!(
            "path is not a directory: {}",
            escape_controls(&expanded.display().to_string())
        );
    }

    let absolute = tokio::fs::canonicalize(&expanded).await.with_context(|| {
        format!(
            "resolving directory: {}",
            escape_controls(&expanded.display().to_string())
        )
    })?;
    config.check_manual_directory(&absolute)?;
    absolute
        .to_str()
        .context("resolved preset source path is not valid UTF-8")?;

    let wanted_mode = if live {
        config::ExternalShellMode::Live
    } else {
        config::ExternalShellMode::Snapshot
    };
    match kind {
        LinkKind::Presets => {
            if !config
                .save_preset_link(Some((&absolute, wanted_mode)))
                .await?
            {
                println!(
                    "{}",
                    colors::dim(&escape_controls(&format!(
                        "already linked: {}",
                        absolute.display()
                    )))
                );
                return Ok(());
            }
            if std::env::var("SHINE_PRESETS")
                .map(|v| !v.trim().is_empty())
                .unwrap_or(false)
            {
                println!(
                    "{}",
                    colors::yellow(
                        "Warning: SHINE_PRESETS is set and takes priority over \
                         the user config at runtime. Unset the env var for this setting to take effect."
                    )
                );
            }

            println!("{}", colors::external_presets_note(&absolute));
            println!(
                "{}",
                colors::dim(match wanted_mode {
                    config::ExternalShellMode::Snapshot => {
                        "Shell mode: snapshot (run `shine upgrade` to apply source changes)."
                    }
                    config::ExternalShellMode::Live => {
                        "Shell mode: live (content changes apply on the next invocation)."
                    }
                })
            );
            println!(
                "{}",
                colors::dim(
                    "Run `shine preset export` to populate the directory with built-in presets."
                )
            );
        }
        LinkKind::Overlay => {
            if !config.save_overlay_link(Some(&absolute)).await? {
                println!(
                    "{}",
                    colors::dim(&escape_controls(&format!(
                        "overlay already linked: {}",
                        absolute.display()
                    )))
                );
                return Ok(());
            }
            println!("{}", colors::presets_overlay_note(&absolute));
            println!(
                "{}",
                colors::dim("Overlay files override the active presets source by matching path.")
            );
        }
    }

    Ok(())
}

pub async fn handle_preset_link(
    config: &Config,
    path: PathBuf,
    create: bool,
    live: bool,
) -> Result<()> {
    handle_link(config, path, create, LinkKind::Presets, live).await
}

pub async fn handle_preset_unlink(config: &Config) -> Result<()> {
    if !config.save_preset_link(None).await? {
        println!(
            "{}",
            colors::dim("No preset link is configured in the user config.")
        );
        return Ok(());
    }

    println!(
        "{}",
        colors::green("Preset link settings removed from the user config.")
    );
    println!(
        "{}",
        colors::dim("SHINE_PRESETS and SHINE_CONFIG_DIR still apply on the next run.")
    );

    Ok(())
}

pub async fn handle_overlay_link(config: &Config, cmd: OverlayLinkCommand) -> Result<()> {
    if let Some(url) = cmd.git {
        return handle_overlay_link_git(config, url, cmd.branch).await;
    }
    match cmd.path {
        Some(path) => handle_link(config, path, cmd.create, LinkKind::Overlay, false).await,
        None => bail!("provide a local PATH or --git <URL> for the overlay"),
    }
}

/// Point the overlay at a shine-managed Git source: record the URL (clearing any
/// manual overlay path) and clone/mirror it immediately so it's ready to use.
async fn handle_overlay_link_git(
    config: &Config,
    url: String,
    branch: Option<String>,
) -> Result<()> {
    anyhow::ensure!(
        !config.is_project_config(),
        "preset links require user settings"
    );
    let url = resolve_overlay_git_source(&url)?;
    let branch = branch
        .map(|b| b.trim().to_string())
        .filter(|b| !b.is_empty());

    let settings = config.user_write_target()?;
    let mirror = config.shine_dir().join("overlay");
    let existing = !std::fs::symlink_metadata(&mirror)
        .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound);
    let updated = config.clone().with_presets_overlay_git(Some(url), branch);
    let (url, branch, dir) = updated
        .overlay_git_source()
        .expect("overlay Git source was just set");
    use anyhow::Context as _;
    let first = !existing
        && config
            .active_overlay_git_source()
            .is_none_or(|(previous, selected, _)| previous == url && selected == branch)
        && config.presets_overlay_dir_override.is_none();
    if !first {
        crate::git_pull::sync_overlay_selection(
            url,
            branch,
            dir,
            false,
            crate::git_pull::Selection::Link(&updated),
        )
        .await
        .context("managed overlay switch failed; check the previous checkout and settings")?;
    } else {
        // Preserve the first-clone retry contract when no previous source exists.
        let guard = settings.lock().await?;
        updated
            .save_locked_checked(&guard, move || {
                anyhow::ensure!(
                    !Config::managed_overlay_present(&mirror)?,
                    "overlay appeared before saving; retry the command"
                );
                Ok(())
            })
            .await?;
    }
    println!(
        "{}",
        colors::green(&format!(
            "Overlay Git source set: {}",
            crate::output::escape_controls(url)
        ))
    );
    if let Some(branch) = branch {
        println!(
            "  {} {}",
            colors::dim("branch:"),
            crate::output::escape_controls(branch)
        );
    }
    println!(
        "  {} {}",
        colors::dim("managed dir:"),
        crate::output::escape_controls(&dir.display().to_string())
    );

    if first {
        let saved = Config::load_global_runtime_for_dry_run().await?;
        anyhow::ensure!(
            saved.active_overlay_git_source() == Some((url, branch, dir)),
            "overlay selection changed before first clone; retry"
        );
        crate::git_pull::sync_overlay_selection(url, branch, dir, false, crate::git_pull::Selection::Pull(&saved))
            .await
            .context("overlay settings were saved, but synchronization failed; retry with 'shine preset pull'")?;
    }
    Ok(())
}

fn resolve_overlay_git_source(source: &str) -> Result<String> {
    use anyhow::Context as _;
    use std::path::{Component, Path};

    if source.trim().is_empty() {
        bail!("overlay Git URL must not be empty");
    }
    let path = Path::new(source);
    // Git treats a colon before the first path separator as a transport scheme
    // or SCP-style host, except for native Windows drive prefixes.
    let remote = source.split_once(':').is_some_and(|(prefix, _)| {
        !prefix.contains(std::path::is_separator)
            && !matches!(path.components().next(), Some(Component::Prefix(_)))
    });
    if path.is_absolute() || remote {
        return Ok(source.to_owned());
    }

    let absolute = std::path::absolute(path).context("resolving local overlay Git source")?;
    // Keep the configured absolute path on a failed first clone so pull can retry.
    let resolved = absolute.canonicalize().unwrap_or(absolute);
    let text = resolved
        .to_str()
        .context("local overlay Git source path is not valid UTF-8")?;
    if cfg!(windows) {
        Ok(crate::path_display::strip_windows_verbatim_prefix(text))
    } else {
        Ok(text.to_owned())
    }
}

pub async fn handle_overlay_unlink(config: &Config) -> Result<()> {
    if !config.save_overlay_link(None).await? {
        println!("{}", colors::dim("No presets overlay is configured."));
        return Ok(());
    }

    println!(
        "{}",
        colors::green("Presets overlay removed from the user config.")
    );
    println!(
        "{}",
        colors::dim("The base presets source will be used without this overlay on the next run.")
    );
    if let Some((_, _, dir)) = config.overlay_git_source()
        && dir.exists()
    {
        println!(
            "{}",
            colors::dim(&format!(
                "The managed overlay checkout remains at {}. Remove it manually if unwanted.",
                crate::output::escape_controls(&dir.display().to_string())
            ))
        );
    }

    Ok(())
}

pub fn handle_overlay_info(config: &Config) -> Result<()> {
    if let Some((url, branch, dir)) = config.active_overlay_git_source() {
        let present = Config::managed_overlay_present(dir)?;
        println!(
            "{}",
            colors::green(&format!(
                "Overlay Git source: {}",
                crate::output::escape_controls(url)
            ))
        );
        if let Some(branch) = branch {
            println!(
                "  {} {}",
                colors::dim("branch:"),
                crate::output::escape_controls(branch)
            );
        }
        println!(
            "  {} {}",
            colors::dim("managed dir:"),
            crate::output::escape_controls(&dir.display().to_string())
        );
        if present {
            println!("{}", colors::green("Managed directory exists"));
        } else {
            println!(
                "{}",
                colors::dim("Not cloned yet — run `shine preset pull` to fetch it.")
            );
        }
        return Ok(());
    }

    if let Some(dir) = config.active_presets_overlay_dir() {
        println!("{}", colors::presets_overlay_note(dir));
        println!("{}", colors::green("Active"));
    } else {
        println!("{}", colors::dim("No presets overlay is configured."));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::env_lock;
    use std::time::{SystemTime, UNIX_EPOCH};
    use tokio::fs;

    #[test]
    fn overlay_git_transport_addresses_are_preserved() {
        for source in [
            "https://example.invalid/team/repo.git",
            "ssh://git@example.invalid:2222/team/repo",
            "git@example.invalid:team/repo",
            "host:repo",
            "git@[2001:db8::1]:team/repo",
            "file:///shared/team/repo",
        ] {
            assert_eq!(resolve_overlay_git_source(source).unwrap(), source);
        }
    }

    async fn make_temp_dir() -> PathBuf {
        crate::test_support::make_temp_dir("shine-preset-commands-test").await
    }

    fn config_in(dir: &std::path::Path) -> Config {
        crate::test_support::test_config(dir)
    }

    #[tokio::test(flavor = "current_thread")]
    async fn export_rechecks_the_overlay_when_global_config_appears_after_discovery() {
        let guard = env_lock();
        let root = make_temp_dir().await;
        let state = root.join("state");
        // SAFETY: the guard restores cwd and environment after the export.
        unsafe { std::env::set_var("SHINE_CONFIG_DIR", &state) };
        std::env::set_current_dir(&root).unwrap();
        let config = Config::load_read_only().await.unwrap();
        assert!(!state.exists());
        fs::create_dir_all(state.join("overlay")).await.unwrap();
        fs::write(state.join("overlay/marker.txt"), "winner")
            .await
            .unwrap();
        let contents = "# preserve\nschema_version = 2\npresets_overlay_dir = 'overlay'\n";
        fs::write(state.join("config.toml"), contents)
            .await
            .unwrap();

        handle_preset_export(&config, None, false).await.unwrap();

        assert_eq!(
            fs::read(state.join("presets/marker.txt")).await.unwrap(),
            b"winner"
        );
        assert_eq!(
            fs::read_to_string(state.join("config.toml")).await.unwrap(),
            contents
        );
        drop(guard);
        fs::remove_dir_all(root).await.unwrap();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn stage2_export_rejects_output_alias_changed_during_initialization() {
        let root = make_temp_dir().await;
        let config = config_in(&root);
        let mirror = config.shine_dir().join("overlay");
        let safe = root.join("safe");
        let alias = root.join("alias");
        fs::create_dir_all(&mirror).await.unwrap();
        fs::create_dir_all(&safe).await.unwrap();
        fs::write(mirror.join("env.toml"), "protected")
            .await
            .unwrap();
        std::os::unix::fs::symlink(&safe, &alias).unwrap();
        let lock = crate::config::lock_runtime(config.shine_dir())
            .await
            .unwrap();
        let export = handle_preset_export(&config, Some(alias.clone()), true);
        tokio::pin!(export);
        // Preflight is synchronous. Poll through its first await with the lock held.
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(100), &mut export)
                .await
                .is_err()
        );
        fs::remove_file(&alias).await.unwrap();
        std::os::unix::fs::symlink(&mirror, &alias).unwrap();
        drop(lock);
        assert!(export.await.is_err());
        assert_eq!(
            fs::read(mirror.join("env.toml")).await.unwrap(),
            b"protected"
        );
        assert_eq!(std::fs::read_dir(&mirror).unwrap().count(), 1);
        assert_eq!(std::fs::read_dir(&safe).unwrap().count(), 0);
        fs::remove_dir_all(&root).await.unwrap();
    }

    #[tokio::test]
    async fn export_uses_its_config_overlay_and_retains_collision_and_builtin_copy_policy() {
        let root = make_temp_dir().await;
        let key = "app/clash-verge/merge.yaml";
        let overlay = root.join("overlay");
        fs::create_dir_all(overlay.join("app/clash-verge"))
            .await
            .unwrap();
        fs::write(overlay.join(key), b"overlay marker")
            .await
            .unwrap();
        fs::write(overlay.join("overlay-only.txt"), b"overlay addition")
            .await
            .unwrap();
        let mut config = config_in(&root).with_presets_overlay_dir_override(Some(overlay));
        // Export still means embedded bundle + overlay, even in full external mode.
        config.is_external_presets = true;
        fs::create_dir_all(config.presets_dir()).await.unwrap();
        fs::write(config.presets_dir().join("external-only.txt"), b"external")
            .await
            .unwrap();
        let builtin = config_in(&root.join("builtin"));
        let out = root.join("export");
        let out_builtin = root.join("export-builtin");
        let (a, b) = tokio::join!(
            handle_preset_export(&config, Some(out.clone()), false),
            handle_preset_export(&builtin, Some(out_builtin.clone()), false),
        );
        a.unwrap();
        b.unwrap();
        assert_eq!(fs::read(out.join(key)).await.unwrap(), b"overlay marker");
        assert!(out.join("overlay-only.txt").is_file());
        assert!(!out.join("external-only.txt").exists());
        assert_eq!(
            fs::read(out_builtin.join(key)).await.unwrap(),
            presets::read_embedded_asset_bytes(key).unwrap()
        );
        assert!(!out_builtin.join("overlay-only.txt").exists());
        fs::write(out.join(key), b"user content").await.unwrap();
        handle_preset_export(&config, Some(out.clone()), false)
            .await
            .unwrap();
        assert_eq!(fs::read(out.join(key)).await.unwrap(), b"user content");
        handle_preset_export(&config, Some(out.clone()), true)
            .await
            .unwrap();
        assert_eq!(fs::read(out.join(key)).await.unwrap(), b"overlay marker");
        let pristine = root.join("pristine");
        copy_embedded_preset("app/clash-verge", &pristine, false)
            .await
            .unwrap();
        assert_eq!(
            fs::read(pristine.join(key)).await.unwrap(),
            presets::read_embedded_asset_bytes(key).unwrap()
        );
        fs::remove_dir_all(root).await.unwrap();
    }

    #[tokio::test]
    async fn copy_shell_category_preserves_scope_and_script_permissions() {
        let dir = make_temp_dir().await;
        let report = copy_embedded_preset("shell/proxy", &dir, false)
            .await
            .unwrap();

        assert!(
            dir.join("shell/proxy").is_dir(),
            "shell/proxy/ subdirectory should be created"
        );
        assert!(!report.created.is_empty());
        for path in &report.created {
            assert!(
                path.starts_with(dir.join("shell/proxy")),
                "{path:?} should be under shell/proxy/"
            );
        }

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let scripts: Vec<_> = report
                .created
                .iter()
                .filter(|path| path.extension().is_some_and(|ext| ext == "sh"))
                .collect();
            assert!(!scripts.is_empty());
            for path in scripts {
                let mode = fs::metadata(path).await.unwrap().permissions().mode();
                assert!(mode & 0o111 != 0, "{path:?} should be executable");
            }
        }
        fs::remove_dir_all(&dir).await.unwrap();
    }

    #[tokio::test]
    async fn copy_preserves_or_replaces_existing_files_according_to_force() {
        let marker = b"original content";
        for force in [false, true] {
            let dir = make_temp_dir().await;
            copy_embedded_preset("shell/proxy", &dir, false)
                .await
                .unwrap();
            let asset = presets::embedded_asset_paths("shell/proxy")
                .into_iter()
                .find(|path| path.starts_with("shell/proxy/"))
                .unwrap();
            let dest = dir.join(&asset);
            fs::write(&dest, marker).await.unwrap();

            let report = copy_embedded_preset("shell/proxy", &dir, force)
                .await
                .unwrap();
            let content = fs::read(&dest).await.unwrap();
            if force {
                assert!(report.overwritten.contains(&dest));
                assert_eq!(content, presets::read_embedded_asset_bytes(&asset).unwrap());
            } else {
                assert!(report.skipped.contains(&dest));
                assert_eq!(content, marker);
            }
            fs::remove_dir_all(&dir).await.unwrap();
        }
    }

    #[test]
    fn copy_target_requires_canonical_safe_category() {
        for valid in ["app/surge", "shell/proxy", "sys/macos"] {
            crate::commands::parse_copy_target(valid).unwrap();
        }
        for invalid in [
            "surge",
            "app",
            "app/",
            "/app/surge",
            "app/../surge",
            "app/.",
            "app/surge/extra",
            "other/surge",
            "app\\surge",
        ] {
            assert!(
                crate::commands::parse_copy_target(invalid).is_err(),
                "target should be rejected: {invalid}"
            );
        }
    }

    #[tokio::test]
    async fn copy_one_builtin_preset_preserves_prefix_and_collision_policy() {
        let dir = make_temp_dir().await;
        let first = copy_embedded_preset("app/clash-verge", &dir, false)
            .await
            .unwrap();
        assert!(!first.created.is_empty());
        assert!(dir.join("app/clash-verge/shine.toml").is_file());
        assert!(dir.join("app/clash-verge/merge.yaml").is_file());
        assert!(!dir.join("app/surge/shine.toml").exists());

        let marker_path = dir.join("app/clash-verge/merge.yaml");
        fs::write(&marker_path, "user customization").await.unwrap();
        let second = copy_embedded_preset("app/clash-verge", &dir, false)
            .await
            .unwrap();
        assert!(second.skipped.contains(&marker_path));
        assert_eq!(
            fs::read_to_string(&marker_path).await.unwrap(),
            "user customization"
        );

        let third = copy_embedded_preset("app/clash-verge", &dir, true)
            .await
            .unwrap();
        assert!(third.overwritten.contains(&marker_path));
        assert_ne!(
            fs::read_to_string(&marker_path).await.unwrap(),
            "user customization"
        );
        fs::remove_dir_all(dir).await.unwrap();
    }

    #[tokio::test]
    async fn copy_unknown_builtin_preset_creates_nothing() {
        let dir = make_temp_dir().await;
        let error = match copy_embedded_preset("app/not-a-real-preset", &dir, false).await {
            Ok(_) => panic!("unknown preset should fail"),
            Err(error) => error,
        };
        assert!(error.to_string().contains("built-in preset not found"));
        assert!(
            fs::read_dir(&dir)
                .await
                .unwrap()
                .next_entry()
                .await
                .unwrap()
                .is_none()
        );
        fs::remove_dir_all(dir).await.unwrap();
    }

    #[allow(clippy::await_holding_lock)]
    #[tokio::test]
    async fn f16_source_link_rechecks_inputs_after_configuration_contention() {
        for change in ["directory", "env", "journal", "checkout"] {
            let root = make_temp_dir().await;
            let state = root.join("state");
            let source = root.join("manual");
            fs::create_dir(&source).await.unwrap();
            let config = config_in(&state);
            let blocker = crate::config::lock_runtime(&state).await.unwrap();
            let link = async {
                match change {
                    "checkout" => {
                        handle_overlay_link_git(
                            &config,
                            source.to_string_lossy().into_owned(),
                            None,
                        )
                        .await
                    }
                    "env" => {
                        handle_link(&config, source.clone(), false, LinkKind::Overlay, false).await
                    }
                    _ => handle_preset_link(&config, source.clone(), false, false).await,
                }
            };
            tokio::pin!(link);
            assert!(
                tokio::time::timeout(std::time::Duration::from_millis(150), &mut link)
                    .await
                    .is_err()
            );
            match change {
                "directory" => {
                    fs::rename(&source, root.join("previous")).await.unwrap();
                    fs::create_dir(&source).await.unwrap();
                }
                "env" => fs::write(source.join("shine.env.toml"), "KEY='new'")
                    .await
                    .unwrap(),
                "journal" => fs::write(state.join(".shine-overlay-clone-switch.json"), "pending")
                    .await
                    .unwrap(),
                _ => fs::create_dir(state.join("overlay")).await.unwrap(),
            }
            drop(blocker);
            let result = link.await;
            assert!(
                result.is_err() && !config.config_path().exists(),
                "{change}: {result:?}"
            );
            fs::remove_dir_all(&root).await.unwrap();
        }
    }

    #[tokio::test(flavor = "current_thread")]
    async fn overlay_link_rejects_invalid_env_without_saving_link() {
        let _guard = env_lock();
        let suffix = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("shine-overlay-link-{suffix}"));
        let state_dir = root.join("state");
        let overlay_dir = root.join("overlay");
        tokio::fs::create_dir_all(&overlay_dir).await.unwrap();
        tokio::fs::write(
            overlay_dir.join("shine.env.toml"),
            "INVALID = \"unterminated\n",
        )
        .await
        .unwrap();

        // SAFETY: env_lock serializes process-global environment changes in tests.
        unsafe {
            std::env::set_var("SHINE_CONFIG_DIR", &state_dir);
            std::env::remove_var("SHINE_PRESETS");
        }
        let config = Config::load_or_init().await.unwrap();
        let error = handle_overlay_link(
            &config,
            OverlayLinkCommand {
                path: Some(overlay_dir.clone()),
                git: None,
                branch: None,
                create: false,
            },
        )
        .await
        .unwrap_err();
        assert!(error.to_string().contains("shine.env.toml"));

        let saved = tokio::fs::read_to_string(state_dir.join("config.toml"))
            .await
            .unwrap();
        assert!(!saved.contains("presets_overlay_dir"));

        // SAFETY: env_lock serializes process-global environment changes in tests.
        unsafe { std::env::remove_var("SHINE_CONFIG_DIR") };
        tokio::fs::remove_dir_all(root).await.unwrap();
    }

    #[tokio::test]
    async fn link_saves_canonical_presets_dir_and_requested_live_mode() {
        for live in [false, true] {
            let dir = make_temp_dir().await;
            let presets = make_temp_dir().await;
            let config = config_in(&dir);
            handle_preset_link(&config, presets.clone(), false, live)
                .await
                .unwrap();

            let content = fs::read_to_string(dir.join("config.toml")).await.unwrap();
            let parsed: toml::Table = toml::from_str(&content).unwrap();
            let saved = parsed
                .get("presets_dir")
                .and_then(toml::Value::as_str)
                .map(PathBuf::from);
            assert_eq!(
                saved,
                Some(fs::canonicalize(&presets).await.unwrap()),
                "live={live}"
            );
            if live {
                assert!(content.contains("external_shell_mode = \"live\""));
            }
            fs::remove_dir_all(&dir).await.unwrap();
            fs::remove_dir_all(&presets).await.unwrap();
        }
    }

    #[tokio::test]
    async fn link_without_create_rejects_missing_paths_and_regular_files() {
        let dir = make_temp_dir().await;
        let config = config_in(&dir);
        let missing = dir.join("does-not-exist");
        let file = dir.join("not-a-dir.txt");
        fs::write(&file, b"hello").await.unwrap();

        for (path, diagnostic) in [(&missing, "--create"), (&file, "not a directory")] {
            let error = handle_preset_link(&config, path.clone(), false, false)
                .await
                .unwrap_err();
            assert!(error.to_string().contains(diagnostic), "{error:#}");
            assert!(!dir.join("config.toml").exists());
        }
        assert!(!missing.exists());
        assert_eq!(fs::read(&file).await.unwrap(), b"hello");
        fs::remove_dir_all(dir).await.unwrap();
    }

    #[tokio::test]
    async fn link_is_noop_when_already_linked_to_same_path() {
        let dir = make_temp_dir().await;
        let presets = make_temp_dir().await;
        let abs = tokio::fs::canonicalize(&presets)
            .await
            .unwrap_or(presets.clone());
        let config = config_in(&dir).with_presets_dir_override(Some(abs.clone()));

        // Should return Ok without error
        handle_preset_link(&config, presets.clone(), false, false)
            .await
            .unwrap();

        // Config file should not be written (config_in has no pre-existing file)
        assert!(!dir.join("config.toml").exists());

        fs::remove_dir_all(&dir).await.unwrap();
        fs::remove_dir_all(&presets).await.unwrap();
    }

    #[allow(clippy::await_holding_lock)]
    #[tokio::test(flavor = "current_thread")]
    async fn link_warns_when_env_var_overrides() {
        let _guard = env_lock();
        let dir = make_temp_dir().await;
        let presets = make_temp_dir().await;
        let config = config_in(&dir);

        // SAFETY: `_guard` holds `env_lock()`, serialising SHINE_PRESETS mutations across test threads.
        unsafe { std::env::set_var("SHINE_PRESETS", "/some/override") };
        // Should succeed even with env var set
        handle_preset_link(&config, presets.clone(), false, false)
            .await
            .unwrap();
        // SAFETY: `_guard` holds `env_lock()`, serialising SHINE_PRESETS mutations across test threads.
        unsafe { std::env::remove_var("SHINE_PRESETS") };

        fs::remove_dir_all(&dir).await.unwrap();
        fs::remove_dir_all(&presets).await.unwrap();
    }

    #[tokio::test]
    async fn unlink_removes_presets_dir_key() {
        let dir = make_temp_dir().await;
        let presets = make_temp_dir().await;
        let config = config_in(&dir).with_presets_dir_override(Some(presets.clone()));
        // Write initial config with presets_dir set
        config.save().await.unwrap();

        handle_preset_unlink(&config).await.unwrap();

        let content = fs::read_to_string(dir.join("config.toml")).await.unwrap();
        let parsed: toml::Table = toml::from_str(&content).unwrap();
        assert!(
            !parsed.contains_key("presets_dir"),
            "presets_dir key must be absent after unlink"
        );

        fs::remove_dir_all(&dir).await.unwrap();
        fs::remove_dir_all(&presets).await.unwrap();
    }

    #[tokio::test]
    async fn unlink_is_noop_when_no_override_set() {
        let dir = make_temp_dir().await;
        let config = config_in(&dir);

        // Should return Ok, no file written
        handle_preset_unlink(&config).await.unwrap();
        assert!(!dir.join("config.toml").exists());

        fs::remove_dir_all(&dir).await.unwrap();
    }
}
