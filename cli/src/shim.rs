//! Top-level `shine install/uninstall <target>` shims: they resolve canonical
//! or unambiguous preset targets and delegate to the corresponding handler.

use anyhow::{Result, bail};
use shine_core::runtime::CoreRuntime;

use crate::config::Config;
use crate::output::escape_controls;
use crate::{apps, shells};

#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub(crate) enum PresetKind {
    Shell,
    App,
}

#[derive(Copy, Clone, Debug, Eq, PartialEq)]
enum ShimResolution {
    Found(PresetKind),
    Conflict,
    Missing,
}

pub async fn handle_install_shim_approved(
    config: &Config,
    target: &str,
    replace_managed: bool,
    yes: bool,
) -> Result<()> {
    handle_install_shim(config, target, false, replace_managed, yes).await
}

pub(crate) async fn handle_install_shim(
    config: &Config,
    target: &str,
    dry_run: bool,
    replace_managed: bool,
    yes: bool,
) -> Result<()> {
    let (explicit_kind, category) = parse_preset_target(target)?;
    let resolution = resolve_shim_target(config, explicit_kind, category).await?;
    match resolution {
        ShimResolution::Found(PresetKind::Shell) if dry_run => {
            Box::pin(shells::handle_install_dry_run(config, Some(category))).await
        }
        ShimResolution::Found(PresetKind::Shell) => {
            Box::pin(shells::handle_install_approved(
                config,
                Some(category),
                replace_managed,
                yes,
            ))
            .await
        }
        ShimResolution::Found(PresetKind::App) => {
            Box::pin(apps::handle_install_approved(
                config,
                Some(category),
                dry_run,
                replace_managed,
                yes,
            ))
            .await
        }
        ShimResolution::Conflict => bail_ambiguous(category),
        ShimResolution::Missing => bail_shim_missing(category),
    }
}

pub async fn handle_uninstall_shim_approved(
    config: &Config,
    target: &str,
    force: bool,
    dry_run: bool,
    yes: bool,
) -> Result<()> {
    let (explicit_kind, category) = parse_preset_target(target)?;
    // Explicit namespaces select a handler, even after the source disappears.
    // Bare names must include receipt-only targets when checking ambiguity.
    let resolution = match explicit_kind {
        Some(kind) => ShimResolution::Found(kind),
        None => resolve_uninstall_category(config, category).await?,
    };
    match resolution {
        ShimResolution::Found(PresetKind::Shell) => {
            if force {
                bail!("`--force` applies only to app presets");
            }
            Box::pin(shells::handle_uninstall_approved(
                config,
                Some(category),
                dry_run,
                yes,
            ))
            .await
        }
        ShimResolution::Found(PresetKind::App) => {
            Box::pin(apps::handle_uninstall_approved(
                config,
                Some(category),
                force,
                dry_run,
                yes,
            ))
            .await
        }
        ShimResolution::Conflict => bail_ambiguous(category),
        ShimResolution::Missing => bail_shim_missing(category),
    }
}

pub(crate) fn resolve_preset_kind<H>(
    runtime: &CoreRuntime<H>,
    target: &str,
) -> Result<(PresetKind, String)> {
    let (explicit_kind, target) = parse_preset_target(target)?;
    let category = if explicit_kind == Some(PresetKind::Shell) {
        target.split('/').next().unwrap_or_default()
    } else {
        target
    };
    match resolve_category(runtime, explicit_kind, category)? {
        ShimResolution::Found(kind) => Ok((kind, category.to_string())),
        ShimResolution::Conflict => bail_ambiguous(category),
        ShimResolution::Missing => bail_shim_missing(category),
    }
}

fn parse_preset_target(target: &str) -> Result<(Option<PresetKind>, &str)> {
    if target.trim().is_empty() {
        bail!("preset target must not be empty");
    }
    let (kind, category) = match target.split_once('/') {
        Some(("app", category)) => (Some(PresetKind::App), category),
        Some(("shell", category)) => (Some(PresetKind::Shell), category),
        Some(("sys", item))
            if !item.is_empty() && !item.contains('/') && !item.chars().any(char::is_control) =>
        {
            bail!(
                "Sys items use separate commands. Inspect this item with `shine sys info {}`.",
                crate::shell_quote::command_positionals(&[item])
            )
        }
        Some((kind, _)) => bail!(
            "unsupported preset target kind `{}`; expected app/<category> or shell/<category>[/<command>]",
            escape_controls(kind)
        ),
        None => (None, target),
    };
    let valid = match kind {
        Some(PresetKind::Shell) => {
            let mut parts = category.split('/');
            parts.next().is_some_and(|part| !part.is_empty())
                && parts.next().is_none_or(|part| !part.is_empty())
                && parts.next().is_none()
        }
        Some(PresetKind::App) | None => !category.is_empty() && !category.contains('/'),
    };
    if !valid {
        let target = escape_controls(target);
        bail!(
            "invalid preset target `{target}`; expected app/<category>, shell/<category>[/<command>], or a unique category name"
        );
    }
    Ok((kind, category))
}

async fn resolve_shim_target(
    config: &Config,
    explicit_kind: Option<PresetKind>,
    category: &str,
) -> Result<ShimResolution> {
    if explicit_kind == Some(PresetKind::Shell) && category.contains('/') {
        return Ok(ShimResolution::Found(PresetKind::Shell));
    }
    let runtime = crate::core_runtime::from_config(config).await?;
    resolve_category(&runtime, explicit_kind, category)
}

fn resolve_category<H>(
    runtime: &CoreRuntime<H>,
    explicit_kind: Option<PresetKind>,
    category: &str,
) -> Result<ShimResolution> {
    let shell_matches = explicit_kind != Some(PresetKind::App)
        && runtime.presets().contains_category("shell", category)
        && !runtime.shell_categories(Some(category))?.is_empty();
    let app_matches = explicit_kind != Some(PresetKind::Shell)
        && runtime.presets().contains_category("app", category)
        && !runtime.app_categories(Some(category))?.is_empty();
    Ok(classify_shim_resolution(shell_matches, app_matches))
}

async fn resolve_uninstall_category(config: &Config, category: &str) -> Result<ShimResolution> {
    use shine_core::frontend::{CapabilityKindV1, FrontendServiceError, InventoryRequest};

    let frontend =
        crate::core_runtime::inventory_frontend(config, config.checked_presets_overlay_dir()?)
            .await?;
    let apps = frontend
        .inventory(InventoryRequest::for_kind(CapabilityKindV1::App))
        .await
        .map_err(FrontendServiceError::into_source)?;
    let shells = frontend
        .inventory(InventoryRequest::for_kind(CapabilityKindV1::Shell))
        .await
        .map_err(FrontendServiceError::into_source)?;
    let app_target = format!("app/{category}");
    let shell_prefix = format!("shell/{category}/");
    Ok(classify_shim_resolution(
        shells
            .items
            .iter()
            .any(|item| item.target.starts_with(&shell_prefix)),
        apps.items.iter().any(|item| item.target == app_target),
    ))
}

fn classify_shim_resolution(shell_matches: bool, app_matches: bool) -> ShimResolution {
    match (shell_matches, app_matches) {
        (true, false) => ShimResolution::Found(PresetKind::Shell),
        (false, true) => ShimResolution::Found(PresetKind::App),
        (true, true) => ShimResolution::Conflict,
        (false, false) => ShimResolution::Missing,
    }
}

fn bail_ambiguous<T>(category: &str) -> Result<T> {
    if category.chars().any(char::is_control) {
        bail!(
            "ambiguous preset target `{}`; select app or shell with the original category argument (copyable target omitted)",
            escape_controls(category)
        );
    }
    bail!("ambiguous preset target `{category}`; use `app/{category}` or `shell/{category}`")
}

fn bail_shim_missing<T>(category: &str) -> Result<T> {
    let category = escape_controls(category);
    bail!(
        "preset category not found in shell or app presets: {category}\nUse `shine info <COMMAND>` to find its category or browse `shine list --available`."
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{make_temp_dir, test_config};
    use tokio::fs;

    #[test]
    fn shim_diagnostics_encode_controls_without_changing_target_parsing() {
        let category = "demo\nFORGED\r\t\u{1b}";
        let target = format!("app/{category}");
        assert_eq!(
            parse_preset_target(&target).unwrap(),
            (Some(PresetKind::App), category)
        );
        let missing = bail_shim_missing::<()>(category).unwrap_err().to_string();
        assert_eq!(missing.lines().count(), 2);
        assert!(missing.contains(r"demo\nFORGED\r\t\u{1b}"));
        assert!(missing.ends_with(
            "Use `shine info <COMMAND>` to find its category or browse `shine list --available`."
        ));
        let ambiguous = bail_ambiguous::<()>(category).unwrap_err().to_string();
        assert!(ambiguous.contains("original category argument"));
        assert!(!ambiguous.contains(r"app/demo\n"));
        for error in [
            missing,
            ambiguous,
            parse_preset_target(&format!("{category}/demo"))
                .unwrap_err()
                .to_string(),
            parse_preset_target(&format!("app/{category}/extra"))
                .unwrap_err()
                .to_string(),
        ] {
            assert!(!error.contains(['\r', '\t', '\u{1b}']), "{error:?}");
            assert!(
                !error.lines().any(|line| line.starts_with("FORGED")),
                "{error:?}"
            );
        }
        assert_eq!(
            bail_ambiguous::<()>("demo").unwrap_err().to_string(),
            "ambiguous preset target `demo`; use `app/demo` or `shell/demo`"
        );
    }

    #[test]
    fn preset_target_preserves_whitespace_identity() {
        for category in [" demo", "demo ", "demo\u{a0}"] {
            assert_eq!(parse_preset_target(category).unwrap(), (None, category));
            let target = format!("app/{category}");
            assert_eq!(
                parse_preset_target(&target).unwrap(),
                (Some(PresetKind::App), category)
            );
        }
        for blank in ["", " \t\n", "\u{a0}"] {
            assert!(parse_preset_target(blank).is_err());
        }
    }

    #[test]
    fn parse_preset_target_accepts_canonical_and_unique_shorthand_forms() {
        assert_eq!(
            parse_preset_target("app/starship").unwrap(),
            (Some(PresetKind::App), "starship")
        );
        assert_eq!(
            parse_preset_target("shell/proxy").unwrap(),
            (Some(PresetKind::Shell), "proxy")
        );
        assert_eq!(
            parse_preset_target("shell/utils/shine-env-export").unwrap(),
            (Some(PresetKind::Shell), "utils/shine-env-export")
        );
        assert_eq!(parse_preset_target("proxy").unwrap(), (None, "proxy"));
        assert!(parse_preset_target("sys/split-dns").is_err());
        assert!(parse_preset_target("app/surge/file").is_err());
        assert!(parse_preset_target("shell/utils/tool/extra").is_err());
    }

    #[tokio::test]
    async fn resolve_shim_category_distinguishes_embedded_shell_app_and_missing_categories() {
        let dir = make_temp_dir("shine-shim-test").await;
        let config = test_config(&dir);
        for (name, expected) in [
            ("proxy", ShimResolution::Found(PresetKind::Shell)),
            ("starship", ShimResolution::Found(PresetKind::App)),
            ("does-not-exist", ShimResolution::Missing),
        ] {
            assert_eq!(
                resolve_shim_target(&config, None, name).await.unwrap(),
                expected,
                "{name}"
            );
        }
        fs::remove_dir_all(dir).await.unwrap();
    }

    #[tokio::test]
    async fn resolve_shim_category_matches_overlay_only_categories_with_embedded_base() {
        let dir = make_temp_dir("shine-shim-test").await;
        let overlay = dir.join("overlay");
        fs::create_dir_all(overlay.join("shell/custom-shell"))
            .await
            .unwrap();
        fs::write(
            overlay.join("shell/custom-shell/shine.toml"),
            "description = 'Overlay Shell'\n[[files]]\nsource = 'custom.sh'\ntarget = 'custom'\n[files.permissions]\nschema_version = 1\n",
        )
        .await
        .unwrap();
        fs::write(overlay.join("shell/custom-shell/custom.sh"), "#!/bin/sh\n")
            .await
            .unwrap();
        fs::create_dir_all(overlay.join("app/custom-app"))
            .await
            .unwrap();
        fs::write(
            overlay.join("app/custom-app/shine.toml"),
            "metadata_schema_version = 2\ndescription = 'Overlay App'\ndest = '~/.config/custom-app'\n[permissions]\nschema_version = 1\n[[files]]\nsource = 'config.toml'\ntarget = 'config.toml'\n",
        )
        .await
        .unwrap();
        fs::write(
            overlay.join("app/custom-app/config.toml"),
            "enabled = true\n",
        )
        .await
        .unwrap();
        let config = test_config(&dir).with_presets_overlay_dir_override(Some(overlay));

        assert_eq!(
            resolve_shim_target(&config, None, "custom-shell")
                .await
                .unwrap(),
            ShimResolution::Found(PresetKind::Shell)
        );
        assert_eq!(
            resolve_shim_target(&config, None, "custom-app")
                .await
                .unwrap(),
            ShimResolution::Found(PresetKind::App)
        );

        fs::remove_dir_all(dir).await.unwrap();
    }

    #[tokio::test]
    async fn explicit_install_ignores_invalid_metadata_in_the_other_namespace() {
        let dir = make_temp_dir("shine-shim-scoped").await;
        let overlay = dir.join("overlay");
        for path in ["shell/starship", "app/proxy"] {
            let category = overlay.join(path);
            fs::create_dir_all(&category).await.unwrap();
            fs::write(category.join("shine.toml"), "files = 7")
                .await
                .unwrap();
        }
        let config = test_config(&dir).with_presets_overlay_dir_override(Some(overlay.clone()));
        for (target, bare) in [("app/starship", "starship"), ("shell/proxy", "proxy")] {
            handle_install_shim(&config, target, true, false, false)
                .await
                .unwrap();
            assert!(resolve_shim_target(&config, None, bare).await.is_err());
        }
        let app = overlay.join("app/proxy");
        fs::write(
            app.join("shine.toml"),
            "dest='~/demo'\n[[files]]\nsource='config'",
        )
        .await
        .unwrap();
        fs::write(app.join("config"), b"data").await.unwrap();
        let ambiguous = handle_install_shim(&config, "proxy", true, false, false)
            .await
            .unwrap_err();
        assert!(ambiguous.to_string().contains("ambiguous preset target"));
        fs::remove_dir_all(dir).await.unwrap();
    }

    #[tokio::test]
    async fn canonical_shell_command_target_installs_and_uninstalls_one_command() {
        let dir = make_temp_dir("shine-shim-test").await;
        let config = test_config(&dir);
        fs::create_dir_all(config.bin_dir()).await.unwrap();

        handle_install_shim_approved(&config, "shell/utils/shine-env-export", false, true)
            .await
            .unwrap();
        let selected = crate::bin_links::command_path_for_name(
            config.bin_dir(),
            std::ffi::OsStr::new("shine-env-export"),
        );
        let sibling = crate::bin_links::command_path_for_name(
            config.bin_dir(),
            std::ffi::OsStr::new("shine-theme-sync"),
        );
        assert!(selected.exists());
        assert!(!sibling.exists());

        handle_uninstall_shim_approved(&config, "shell/utils/shine-env-export", false, false, true)
            .await
            .unwrap();
        assert!(!selected.exists());

        fs::remove_dir_all(dir).await.unwrap();
    }
}
