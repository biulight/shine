use crate::colors;
use crate::output::escape_controls;
use crate::sys::{LoadedSysPreset, ResolvedSelection, SysDriverKind, SysItem, SysItemMode};
use anyhow::Result;
use shine_core::plan::{FilesystemAccessV1, FilesystemPurposeV1, PermissionV1};

pub(crate) const PACMAN_PREPARATION: [&str; 3] = [
    "Arch package installation uses the existing pacman database.",
    "First complete a full system update: pacman -Syu (use sudo if needed).",
    "Native pacman installation does not refresh databases or upgrade the system; do not use pacman -Sy alone.",
];

pub(super) fn shell_scope(item: &SysItem) -> String {
    if item.shell.is_empty() {
        return "unrestricted (no integration declared)".into();
    }
    item.shell
        .iter()
        .flat_map(|integration| &integration.shells)
        .map(|shell| shell.as_str())
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect::<Vec<_>>()
        .join(", ")
}

pub(super) fn print_shell_mismatch(
    loaded: &LoadedSysPreset,
    selection: &ResolvedSelection,
    sys_shell: &str,
) {
    if selection.source != shine_core::runtime::SelectionSource::Items {
        return;
    }
    let mismatched = selection
        .item_ids
        .iter()
        .filter(|id| {
            loaded
                .manifest
                .items
                .iter()
                .any(|item| item.id == **id && !item.matches_shell(sys_shell))
        })
        .cloned()
        .collect::<Vec<_>>();
    if !mismatched.is_empty() {
        println!(
            "  {}",
            colors::dim(&format!(
                "Explicitly selected {} without a declared shell integration for {sys_shell}.",
                escape_controls(&mismatched.join(", "))
            ))
        );
    }
}

fn preview_pacman_preparation(
    loaded: &LoadedSysPreset,
    selection: &ResolvedSelection,
) -> &'static [&'static str] {
    if loaded.manifest.items.iter().any(|item| {
        selection.item_ids.contains(&item.id)
            && matches!(
                item.install,
                Some(super::SysInstall::Package {
                    provider: super::SysPackageProvider::Pacman,
                    ..
                })
            )
    }) {
        &PACMAN_PREPARATION
    } else {
        &[]
    }
}

pub(in crate::sys) fn item_mode_name(mode: SysItemMode) -> &'static str {
    match mode {
        SysItemMode::Init => "software",
        SysItemMode::Managed => "managed",
    }
}

pub(in crate::sys) fn driver_name(driver: SysDriverKind) -> &'static str {
    match driver {
        SysDriverKind::Script => "script",
        SysDriverKind::SplitDns => "split-dns",
        SysDriverKind::ManagedFile => "managed-file",
    }
}

pub(in crate::sys) async fn print_dry_run(
    os_id: &str,
    loaded: &LoadedSysPreset,
    selection: &ResolvedSelection,
    sys_shell: &str,
    proxy_env: &[(&'static str, String)],
    previews: &[String],
    plan: Option<&shine_core::plan::PlanV1>,
) -> Result<()> {
    println!("{}", colors::dim("[dry-run] System bootstrap preview"));
    println!("  OS: {os_id}");
    println!("  Shell: {sys_shell}");
    print_shell_mismatch(loaded, selection, sys_shell);
    println!(
        "  Selection: {}",
        escape_controls(&selection.source.describe())
    );
    if !proxy_env.is_empty() {
        println!("  Proxy env:");
        for (key, value) in proxy_env {
            println!(
                "    {}",
                colors::dim(&format!("{key}={}", escape_controls(value)))
            );
        }
    }
    println!(
        "  Items: {}",
        if selection.item_ids.is_empty() {
            "(none)".to_string()
        } else {
            selection.item_ids.join(", ")
        }
    );
    for line in preview_pacman_preparation(loaded, selection) {
        println!("  {} {line}", colors::yellow("!"));
    }
    println!("  Commands:");
    for preview in previews {
        println!("    {}", escape_controls(preview));
    }
    let integrations = selection
        .item_ids
        .iter()
        .filter_map(|item_id| {
            loaded
                .manifest
                .items
                .iter()
                .find(|item| item.id == *item_id)
        })
        .flat_map(|item| {
            item.shell
                .iter()
                .filter(|integration| integration.shells.iter().any(|s| s.as_str() == sys_shell))
                .map(move |integration| (item, integration))
        })
        .collect::<Vec<_>>();
    if !integrations.is_empty() {
        println!("  Shell integrations:");
        for (item, integration) in integrations {
            let action = if let Some(fragment) = &integration.fragment {
                format!("fragment {fragment}")
            } else if integration.path.is_some() {
                "PATH".to_string()
            } else if !integration.env.is_empty() {
                "environment".to_string()
            } else if !integration.eval_argv.is_empty() {
                "guarded eval".to_string()
            } else if integration.source.is_some() {
                "guarded source".to_string()
            } else {
                "aliases".to_string()
            };
            println!(
                "    sys/{}: {} · {:?} · {}",
                item.id,
                integration.phase.as_str(),
                integration.shells,
                escape_controls(&action)
            );
        }
    }
    // Bootstrap writes startup files, including loaders retained from earlier
    // selections. Installer scripts are also UserTarget entries, but execute only.
    if let Some(plan) = plan {
        for group in &plan.filesystem_review {
            if group.purpose == FilesystemPurposeV1::UserTarget
                && group.permissions.iter().any(|permission| {
                    matches!(
                        permission,
                        PermissionV1::Filesystem {
                            access: FilesystemAccessV1::Write,
                            ..
                        }
                    )
                })
            {
                println!(
                    "  Startup file: {}",
                    escape_controls(&crate::path_display::permission_path(&group.target))
                );
            }
        }
    }
    println!();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pacman_preview_guidance_is_once_and_scoped_to_selected_native_items() {
        let loaded = LoadedSysPreset {
            root: "arch".into(),
            manifest: shine_core::runtime::parse_sys_manifest(
                r#"version = 2
[[items]]
id = 'native'
label = 'Native'
detect = { kind = 'command', command = 'fzf' }
install = { kind = 'package', provider = 'pacman', package = 'fzf' }
[[items]]
id = 'script'
label = 'Script'
detect = { kind = 'command', command = 'tool' }
install = { kind = 'script', path = 'tool.sh' }
"#,
            )
            .unwrap(),
        };
        for items in [
            vec![],
            vec!["script"],
            vec!["native"],
            vec!["native", "script"],
        ] {
            let selection = ResolvedSelection {
                item_ids: items.iter().map(|s| s.to_string()).collect(),
                source: shine_core::runtime::SelectionSource::Items,
            };
            let lines = preview_pacman_preparation(&loaded, &selection);
            assert_eq!(lines.len(), if items.contains(&"native") { 3 } else { 0 });
            if !lines.is_empty() {
                assert!(lines.join(" ").contains("pacman -Syu"));
                assert!(!lines.join(" ").contains("database is outdated"));
                // A selection may include a script that performs its own system maintenance.
                assert!(lines.join(" ").contains(
                    "Native pacman installation does not refresh databases or upgrade the system"
                ));
                assert!(!lines.join(" ").contains("Shine does not refresh"));
            }
        }
    }
}
