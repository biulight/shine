use crate::commands::CompletionShell;
use clap::CommandFactory;
use clap_complete::engine::{ArgValueCandidates, CompletionCandidate};
use shine_core::runtime::{SysItemMode, is_git_metadata_entry};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

pub fn complete_from_env() {
    clap_complete::CompleteEnv::with_factory(|| {
        // The protocol supplies the command line after its own `--`. Let Clap interpret
        // global options and trailing child argv just as it does for a real invocation.
        let words: Vec<_> = std::env::args_os()
            .skip_while(|arg| arg != "--")
            .skip(1)
            .collect();
        let cursor = std::env::var("_CLAP_COMPLETE_INDEX")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or_else(|| words.len().saturating_sub(1));
        let Ok(matches) = crate::commands::Cli::command()
            // Keep the raw operand. With a String parser, ignore_errors would
            // silently discard a completed non-UTF-8 override.
            .mut_arg("config_dir", |arg| {
                arg.value_parser(clap::value_parser!(std::ffi::OsString))
            })
            .ignore_errors(true)
            .try_get_matches_from(words.iter().take(cursor))
        else {
            return crate::commands::Cli::command();
        };
        let dir = matches
            .get_one::<std::ffi::OsString>("config_dir")
            .map(|v| v.as_os_str());
        // SAFETY: completion runs before Tokio starts and exits after printing candidates.
        if unsafe { crate::config::anchor_path_overrides(dir) }.is_err() {
            // Never offer dynamic candidates from a fallback registry.
            return crate::commands::Cli::command();
        }
        let mut active = &matches;
        while let Some((_, child)) = active.subcommand() {
            active = child;
        }
        let workspace = active.try_get_one::<PathBuf>("workspace").ok().flatten();
        command_with_workspace(workspace.cloned())
    })
    .bin("shine")
    .complete();
}

pub fn generate_registration(shell: CompletionShell) {
    // SAFETY: this is called during single-threaded startup before Tokio is
    // initialized, and `CompleteEnv` removes the variable before returning.
    unsafe { std::env::set_var("COMPLETE", shell.as_str()) };
    let _ = clap_complete::CompleteEnv::with_factory(command)
        .bin("shine")
        .completer("shine")
        .try_complete(["shine"], std::env::current_dir().ok().as_deref())
        .unwrap_or_else(|e| e.exit());
}

pub fn command() -> clap::Command {
    command_with_workspace(None)
}

#[derive(Clone, Copy)]
enum PresetCandidates {
    Available,
    AvailableOrInstalled,
}

fn command_with_workspace(workspace: Option<PathBuf>) -> clap::Command {
    use PresetCandidates::{Available, AvailableOrInstalled};

    let file_groups = ArgValueCandidates::new(move || {
        crate::env::workspace::file_group_names(workspace.as_deref())
            .unwrap_or_default()
            .into_iter()
            .map(CompletionCandidate::new)
            .collect()
    });
    let preset_targets = |scope| ArgValueCandidates::new(move || preset_target_candidates(scope));
    let shell_lifecycle_targets =
        |scope| ArgValueCandidates::new(move || shell_lifecycle_candidates(scope));
    let shell_targets = ArgValueCandidates::new(shell_info_candidates);
    let app_categories =
        |scope| ArgValueCandidates::new(move || completion_candidates(app_category_names(scope)));
    let app_build_categories = ArgValueCandidates::new(app_build_candidates);
    let app_unbuild_categories = ArgValueCandidates::new(app_unbuild_candidates);
    let app_refresh_categories = ArgValueCandidates::new(app_refresh_candidates);
    let sys_candidates =
        |kind| ArgValueCandidates::new(move || completion_candidates(sys_item_names(kind)));
    let sys_init = sys_candidates(SysCandidates::Init);

    let resource_targets = ArgValueCandidates::new(resource_target_candidates);
    let upgrade_targets = ArgValueCandidates::new(upgrade_target_candidates);
    let installed_targets = ArgValueCandidates::new(installed_target_candidates);
    let task_names = ArgValueCandidates::new(task_name_candidates);
    let preset_copy_targets = ArgValueCandidates::new(preset_copy_candidates);

    crate::commands::Cli::command()
        .mut_subcommand("install", |cmd| {
            cmd.mut_arg("target", |arg| arg.add(preset_targets(Available)))
        })
        .mut_subcommand("uninstall", |cmd| {
            cmd.mut_arg("target", |arg| {
                arg.add(preset_targets(AvailableOrInstalled))
            })
        })
        .mut_subcommand("info", |cmd| {
            cmd.mut_arg("target", |arg| arg.add(resource_targets.clone()))
        })
        .mut_subcommand("update", |cmd| {
            cmd.mut_arg("target", |arg| arg.add(installed_targets.clone()))
        })
        .mut_subcommand("upgrade", |cmd| {
            cmd.mut_arg("target", |arg| arg.add(upgrade_targets))
        })
        .mut_subcommand("shell", |cmd| {
            cmd.mut_subcommand("info", |cmd| {
                cmd.mut_arg("target", |arg| arg.add(shell_targets.clone()))
            })
            .mut_subcommand("install", |cmd| {
                cmd.mut_arg("target", |arg| arg.add(shell_lifecycle_targets(Available)))
            })
            .mut_subcommand("uninstall", |cmd| {
                cmd.mut_arg("target", |arg| {
                    arg.add(shell_lifecycle_targets(AvailableOrInstalled))
                })
            })
        })
        .mut_subcommand("app", |cmd| {
            cmd.mut_subcommand("info", |cmd| {
                cmd.mut_arg("category", |arg| arg.add(app_categories(Available)))
            })
            .mut_subcommand("install", |cmd| {
                cmd.mut_arg("category", |arg| arg.add(app_categories(Available)))
            })
            .mut_subcommand("uninstall", |cmd| {
                cmd.mut_arg("category", |arg| {
                    arg.add(app_categories(AvailableOrInstalled))
                })
            })
            .mut_subcommand("refresh", |cmd| {
                cmd.mut_arg("category", |arg| {
                    arg.index(1).add(app_refresh_categories.clone())
                })
                .mut_arg("file", |arg| arg.index(2))
            })
            .mut_subcommand("artifact", |cmd| {
                cmd.mut_subcommand("apply", |cmd| {
                    cmd.mut_arg("app_id", |arg| arg.add(app_build_categories.clone()))
                })
                .mut_subcommand("remove", |cmd| {
                    cmd.mut_arg("app_id", |arg| arg.add(app_unbuild_categories.clone()))
                })
            })
        })
        .mut_subcommand("sys", |cmd| {
            cmd.mut_subcommand("info", |cmd| {
                cmd.mut_arg("item", |arg| arg.add(sys_candidates(SysCandidates::All)))
            })
            .mut_subcommand("bootstrap", |cmd| {
                cmd.mut_arg("items", |arg| arg.add(sys_init.clone()))
                    .mut_arg("exact_items", |arg| arg.add(sys_init.clone()))
            })
            .mut_subcommand("profile", |cmd| {
                cmd.mut_subcommand("enable", |cmd| {
                    cmd.mut_arg("item", |arg| arg.add(sys_candidates(SysCandidates::Enable)))
                })
                .mut_subcommand("disable", |cmd| {
                    cmd.mut_arg("item", |arg| {
                        arg.add(sys_candidates(SysCandidates::Disable))
                    })
                })
            })
            .mut_subcommand("apply", |cmd| {
                cmd.mut_arg("item", |arg| {
                    arg.add(sys_candidates(SysCandidates::Managed))
                })
            })
            .mut_subcommand("uninstall", |cmd| {
                cmd.mut_arg("item", |arg| {
                    arg.add(sys_candidates(SysCandidates::Uninstall))
                })
            })
        })
        .mut_subcommand("env", |cmd| {
            cmd.mut_subcommand("run", |cmd| {
                cmd.mut_arg("file_groups", |arg| arg.add(file_groups.clone()))
            })
            .mut_subcommand("workspace", |cmd| {
                cmd.mut_subcommand("export", |cmd| {
                    cmd.mut_arg("file_groups", |arg| arg.add(file_groups.clone()))
                })
            })
            .mut_subcommand("secret", |cmd| {
                cmd.mut_subcommand("seal", |cmd| {
                    cmd.mut_arg("file_groups", |arg| arg.add(file_groups))
                })
            })
        })
        .mut_subcommand("task", |cmd| {
            cmd.mut_subcommand("run", |cmd| {
                cmd.mut_arg("name", |arg| arg.index(1).add(task_names.clone()))
                    .mut_arg("extra", |arg| arg.index(2))
            })
            .mut_subcommand("info", |cmd| {
                cmd.mut_arg("name", |arg| arg.add(task_names.clone()))
            })
            .mut_subcommand("delete", |cmd| {
                cmd.mut_arg("name", |arg| arg.add(task_names.clone()))
            })
        })
        .mut_subcommand("preset", |cmd| {
            cmd.mut_subcommand("copy", |cmd| {
                cmd.mut_arg("target", |arg| arg.add(preset_copy_targets))
            })
        })
        .mut_subcommand("run", |cmd| {
            cmd.mut_arg("name", |arg| arg.index(1).add(task_names))
                .mut_arg("extra", |arg| arg.index(2))
        })
}

fn preset_copy_candidates() -> Vec<CompletionCandidate> {
    let targets = crate::presets::embedded_asset_paths("")
        .into_iter()
        .filter_map(|path| {
            let mut parts = path.split('/');
            let kind = parts.next()?;
            let name = parts.next()?;
            matches!(kind, "app" | "shell" | "sys").then(|| format!("{kind}/{name}"))
        })
        .collect();
    completion_candidates(targets)
}

fn preset_target_candidates(scope: PresetCandidates) -> Vec<CompletionCandidate> {
    let mut targets = BTreeSet::new();
    for category in app_category_names(scope) {
        targets.insert(category.clone());
        targets.insert(format!("app/{category}"));
    }
    for (category, commands) in shell_command_names(scope) {
        targets.insert(category.clone());
        targets.insert(format!("shell/{category}"));
        for command in commands {
            targets.insert(format!("shell/{category}/{command}"));
        }
    }
    completion_candidates(targets)
}

fn shell_lifecycle_candidates(scope: PresetCandidates) -> Vec<CompletionCandidate> {
    let mut names = BTreeSet::new();
    for (category, commands) in shell_command_names(scope) {
        names.insert(category.clone());
        names.extend(
            commands
                .into_iter()
                .map(|command| format!("{category}/{command}")),
        );
    }
    completion_candidates(names)
}

fn shell_info_candidates() -> Vec<CompletionCandidate> {
    let mut names = BTreeSet::new();
    for (category, commands) in shell_command_names(PresetCandidates::Available) {
        names.insert(category.clone());
        for command in commands {
            names.insert(command.clone());
            names.insert(format!("{category}/{command}"));
        }
    }
    completion_candidates(names)
}

fn shell_command_names(scope: PresetCandidates) -> BTreeMap<String, BTreeSet<String>> {
    let mut names = runtime_paths()
        .and_then(|paths| {
            crate::presets::shell_completion_commands(
                paths
                    .preset_root
                    .is_external()
                    .then_some(paths.presets_dir.as_path()),
                paths.presets_overlay_dir.as_deref(),
            )
            .ok()
        })
        .unwrap_or_default();
    if matches!(scope, PresetCandidates::AvailableOrInstalled) {
        let config = crate::config::Config::for_user_registry();
        for entry in installed_shell_entries(config.shine_dir()) {
            names
                .entry(entry.category)
                .or_default()
                .insert(entry.command);
        }
    }
    names
}

fn app_category_names(scope: PresetCandidates) -> BTreeSet<String> {
    let mut names = runtime_paths()
        .map(|paths| category_names(&paths, "app"))
        .unwrap_or_default();
    if matches!(scope, PresetCandidates::AvailableOrInstalled) {
        let config = crate::config::Config::for_user_registry();
        for_each_installed_app_file(config.shine_dir(), |category, _| {
            names.insert(category.to_owned());
        });
        if let Ok(categories) = crate::apps::secret_files::recorded_categories(config.shine_dir()) {
            names.extend(categories);
        }
    }
    names
}

fn app_build_candidates() -> Vec<CompletionCandidate> {
    completion_candidates(app_capability_names(AppCapability::Build))
}

fn app_unbuild_candidates() -> Vec<CompletionCandidate> {
    completion_candidates(app_capability_names(AppCapability::Unbuild))
}

fn app_refresh_candidates() -> Vec<CompletionCandidate> {
    completion_candidates(app_capability_names(AppCapability::Refresh))
}

#[derive(Clone, Copy)]
enum AppCapability {
    Build,
    Unbuild,
    Refresh,
}

fn app_capability_names(capability: AppCapability) -> BTreeSet<String> {
    let Some(paths) = runtime_paths() else {
        return BTreeSet::new();
    };
    let external = paths
        .preset_root
        .is_external()
        .then_some(&paths.presets_dir);
    let mut manifests = BTreeMap::new();
    for root in external
        .into_iter()
        .chain(paths.presets_overlay_dir.as_ref())
    {
        let apps = root.join("app");
        let Some(categories) = fs_category_names(&apps) else {
            return BTreeSet::new();
        };
        for name in categories {
            let manifest = apps.join(&name).join("shine.toml");
            match manifest.symlink_metadata() {
                Ok(meta) if meta.is_file() => {
                    manifests.insert(name, Some(manifest));
                }
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                    // An inaccessible override cannot inherit base capabilities.
                    manifests.insert(name, None);
                }
                _ => {}
            }
        }
    }

    let mut names = BTreeSet::new();
    if external.is_none() {
        // The embedded catalog already filters destinations and generators for this platform.
        names.extend(
            crate::apps::load_embedded_categories(None)
                .unwrap_or_default()
                .into_iter()
                .filter(|category| !manifests.contains_key(&category.name))
                .filter(|category| match capability {
                    AppCapability::Build => category.artifact.is_some(),
                    AppCapability::Unbuild => category
                        .artifact
                        .as_ref()
                        .is_some_and(|artifact| artifact.teardown.is_some()),
                    AppCapability::Refresh => {
                        category.files.iter().any(|file| file.generator.is_some())
                    }
                })
                .map(|category| category.name),
        );
    }
    names.extend(manifests.into_iter().filter_map(|(name, path)| {
        let bytes = std::fs::read(path?).ok()?;
        let manifest = toml::from_slice::<toml::Value>(&bytes).ok()?;
        app_manifest_has_capability(&manifest, capability).then_some(name)
    }));
    names
}

fn app_manifest_has_capability(value: &toml::Value, capability: AppCapability) -> bool {
    match capability {
        AppCapability::Build => value.get("artifact").is_some_and(|artifact| {
            artifact
                .get("script")
                .and_then(toml::Value::as_str)
                .is_some()
        }),
        AppCapability::Unbuild => value.get("artifact").is_some_and(|artifact| {
            artifact
                .get("teardown")
                .and_then(toml::Value::as_str)
                .is_some()
        }),
        AppCapability::Refresh => value
            .get("files")
            .and_then(toml::Value::as_array)
            .is_some_and(|files| files.iter().any(|file| file.get("generator").is_some())),
    }
}

fn installed_target_candidates() -> Vec<CompletionCandidate> {
    completion_candidates(installed_target_names())
}

fn resource_target_candidates() -> Vec<CompletionCandidate> {
    let mut names = installed_target_names();
    for category in app_category_names(PresetCandidates::Available) {
        names.insert(category.clone());
        names.insert(format!("app/{category}"));
    }
    for (category, commands) in shell_command_names(PresetCandidates::Available) {
        names.insert(category.clone());
        names.insert(format!("shell/{category}"));
        for command in commands {
            names.insert(command.clone());
            names.insert(format!("{category}/{command}"));
            names.insert(format!("shell/{category}/{command}"));
        }
    }
    names.extend(
        sys_item_names(SysCandidates::All)
            .into_iter()
            .map(|item| format!("sys/{item}")),
    );
    completion_candidates(names)
}

fn upgrade_target_candidates() -> Vec<CompletionCandidate> {
    let mut names = installed_target_names();
    // Upgrade reserves sys/ even when an App or Shell category has the same alias.
    names.retain(|name| !name.starts_with("sys/"));
    names.extend(
        sys_item_names(SysCandidates::Upgrade)
            .into_iter()
            .map(|item| format!("sys/{item}")),
    );
    completion_candidates(names)
}

fn installed_target_names() -> BTreeSet<String> {
    let config = crate::config::Config::for_user_registry();
    let mut names = BTreeSet::new();
    for_each_installed_app_file(config.shine_dir(), |category, file| {
        names.insert(category.to_owned());
        names.insert(format!("app/{category}"));
        names.insert(format!("{category}/{file}"));
        names.insert(format!("app/{category}/{file}"));
    });
    for entry in installed_shell_entries(config.shine_dir()) {
        let category = entry.category;
        let command = entry.command;
        names.insert(category.clone());
        names.insert(format!("shell/{category}"));
        names.insert(format!("{category}/{command}"));
        names.insert(format!("shell/{category}/{command}"));
        names.insert(command);
    }
    names
}

// Completion runs before Tokio. Use the regular-file, nonblocking reader here too.
fn receipt_contents(path: &Path) -> Option<String> {
    crate::config::ConfigInput::capture_sync(path)
        .ok()?
        .contents
}

fn for_each_installed_app_file(shine_dir: &Path, mut visit: impl FnMut(&str, &str)) {
    #[derive(serde::Deserialize)]
    struct AppManifest {
        #[serde(default)]
        entries: Vec<AppEntry>,
    }
    #[derive(serde::Deserialize)]
    struct AppEntry {
        source: String,
    }

    if let Some(content) = receipt_contents(&shine_dir.join("app-manifest.toml"))
        && let Ok(manifest) = toml::from_str::<AppManifest>(&content)
    {
        for entry in manifest.entries {
            let mut parts = entry.source.splitn(3, '/');
            if let (Some("app"), Some(category), Some(file)) =
                (parts.next(), parts.next(), parts.next())
            {
                visit(category, file);
            }
        }
    }
}

fn installed_shell_entries(shine_dir: &Path) -> Vec<shine_core::runtime::ShellManifestEntry> {
    use shine_core::runtime::{SHELL_MANIFEST_FILE, SHELL_MANIFEST_SCHEMA_VERSION, ShellManifest};
    if let Some(content) = receipt_contents(&shine_dir.join(SHELL_MANIFEST_FILE))
        && let Ok(manifest) = toml::from_str::<ShellManifest>(&content)
        && manifest.schema_version <= SHELL_MANIFEST_SCHEMA_VERSION
    {
        return manifest.entries;
    }
    Vec::new()
}

#[derive(Clone, Copy)]
enum SysCandidates {
    All,
    Init,
    Enable,
    Disable,
    Managed,
    Upgrade,
    Uninstall,
}

fn sys_item_names(kind: SysCandidates) -> BTreeSet<String> {
    let Ok(os) = crate::sys::completion_os_id() else {
        return BTreeSet::new();
    };
    let mut names = BTreeSet::new();
    let mut managed_records = BTreeSet::new();
    if matches!(
        kind,
        SysCandidates::Disable | SysCandidates::Upgrade | SysCandidates::Uninstall
    ) {
        use shine_core::runtime::{SYS_MANIFEST_FILE, SysRunManifest};
        let config = crate::config::Config::for_user_registry();
        if let Some(content) = receipt_contents(&config.shine_dir().join(SYS_MANIFEST_FILE))
            && let Ok(manifest) = SysRunManifest::parse(content.as_bytes())
        {
            for entry in manifest.entries.into_iter().filter(|e| e.os_id == os) {
                if entry.managed {
                    managed_records.insert(entry.item_id);
                } else if matches!(kind, SysCandidates::Disable) {
                    names.insert(entry.item_id);
                }
            }
        }
        if matches!(kind, SysCandidates::Uninstall) {
            return managed_records;
        }
    }
    let Some(paths) = runtime_paths() else {
        return names;
    };
    let manifest = crate::presets::read_completion_asset_bytes(
        &format!("sys/{os}/shine.toml"),
        paths
            .preset_root
            .is_external()
            .then_some(paths.presets_dir.as_path()),
        paths.presets_overlay_dir.as_deref(),
    )
    .and_then(|bytes| {
        shine_core::runtime::parse_sys_manifest(std::str::from_utf8(&bytes).ok()?).ok()
    });
    if let Some(manifest) = manifest {
        names.extend(
            manifest
                .items
                .into_iter()
                .filter(|item| match kind {
                    SysCandidates::All => true,
                    SysCandidates::Init => item.mode == SysItemMode::Init,
                    SysCandidates::Enable | SysCandidates::Disable => {
                        item.mode == SysItemMode::Init && !item.shell.is_empty()
                    }
                    SysCandidates::Managed => item.mode == SysItemMode::Managed,
                    SysCandidates::Upgrade => {
                        item.mode == SysItemMode::Managed && managed_records.contains(&item.id)
                    }
                    SysCandidates::Uninstall => false,
                })
                .map(|item| item.id),
        );
    }
    if matches!(kind, SysCandidates::Disable) {
        names.retain(|id| !managed_records.contains(id));
    }
    names
}

fn task_name_candidates() -> Vec<CompletionCandidate> {
    use crate::task::manifest::{TASKS_FILE, TaskManifest};

    let config = crate::config::Config::for_user_registry();
    let names = std::fs::read_to_string(config.shine_dir().join(TASKS_FILE))
        .ok()
        .and_then(|content| toml::from_str::<TaskManifest>(&content).ok())
        .map(|manifest| manifest.tasks.into_keys().collect())
        .unwrap_or_default();
    completion_candidates(names)
}

fn completion_candidates(names: BTreeSet<String>) -> Vec<CompletionCandidate> {
    names.into_iter().map(CompletionCandidate::new).collect()
}

fn category_names(paths: &crate::config::ReadOnlyRuntimePaths, kind: &str) -> BTreeSet<String> {
    let mut names = if paths.preset_root.is_external() {
        fs_category_names(&paths.presets_dir.join(kind)).unwrap_or_default()
    } else {
        embedded_category_names(kind)
    };
    if let Some(overlay_dir) = &paths.presets_overlay_dir {
        let Some(fs_names) = fs_category_names(&overlay_dir.join(kind)) else {
            return BTreeSet::new();
        };
        names.extend(fs_names);
    }
    names
}

fn runtime_paths() -> Option<crate::config::ReadOnlyRuntimePaths> {
    let paths = crate::config::discover_runtime_paths_read_only().ok()?;
    if let Some(root) = &paths.presets_overlay_dir {
        // A searchable directory can still deny enumeration of the active overlay.
        std::fs::read_dir(root).ok()?;
    }
    Some(paths)
}

fn fs_category_names(root: &Path) -> Option<BTreeSet<String>> {
    let entries = match std::fs::read_dir(root) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Some(BTreeSet::new()),
        Err(_) => return None,
    };
    let mut names = BTreeSet::new();
    for entry in entries {
        let entry = entry.ok()?;
        if !is_git_metadata_entry(&entry.path())
            && entry.file_type().ok()?.is_dir()
            && let Some(name) = entry.file_name().to_str()
        {
            names.insert(name.to_string());
        }
    }
    Some(names)
}

fn embedded_category_names(kind: &str) -> BTreeSet<String> {
    let prefix = format!("{kind}/");
    crate::presets::embedded_asset_paths(kind)
        .into_iter()
        .filter_map(|path| {
            let rest = path.strip_prefix(&prefix)?;
            let (category, _) = rest.split_once('/')?;
            Some(category.to_string())
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::env_lock;
    use std::ffi::OsString;

    fn temp_dir(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("shine-completion-{name}-{}", uuid::Uuid::new_v4()))
    }

    fn candidate_values(candidates: Vec<CompletionCandidate>) -> BTreeSet<String> {
        candidates
            .into_iter()
            .map(|candidate| candidate.get_value().to_string_lossy().into_owned())
            .collect()
    }

    fn complete_values(args: &[&str]) -> BTreeSet<String> {
        let candidates = clap_complete::engine::complete(
            &mut command(),
            args.iter().map(OsString::from).collect(),
            args.len() - 1,
            None,
        )
        .unwrap();
        candidate_values(candidates)
    }

    #[test]
    fn uninstall_completion_omits_removed_purge_option() {
        for args in [
            vec!["shine", "uninstall", "--"],
            vec!["shine", "app", "uninstall", "--"],
            vec!["shine", "shell", "uninstall", "--"],
        ] {
            let values = complete_values(&args);
            assert!(values.contains("--dry-run"), "{values:?}");
            assert!(!values.contains("--purge"), "{values:?}");
        }
    }

    #[test]
    fn embedded_candidates_include_known_categories() {
        let _guard = env_lock();
        let dir = temp_dir("embedded");
        std::fs::create_dir_all(&dir).unwrap();
        // Select Embedded with an isolated implicit home, independent of the marker.
        std::fs::write(dir.join("shine.config.toml"), "broken = [").unwrap();
        let original_dir = std::env::current_dir().unwrap();
        std::env::set_current_dir(&dir).unwrap();
        unsafe {
            std::env::set_var("HOME", &dir);
            std::env::set_var("USERPROFILE", &dir);
            std::env::remove_var("SUDO_USER");
            std::env::remove_var("SHINE_CONFIG_DIR");
            std::env::remove_var("SHINE_PRESETS");
        }

        let paths = runtime_paths().unwrap();
        let shell = category_names(&paths, "shell");
        let app = category_names(&paths, "app");
        let os = crate::sys::completion_os_id().unwrap();
        let has_split_dns = matches!(os.as_str(), "macos" | "windows" | "ubuntu");

        assert!(shell.contains("proxy"), "shell candidates: {shell:?}");
        assert!(app.contains("starship"), "app candidates: {app:?}");
        let shell_info = candidate_values(shell_info_candidates());
        assert!(shell_info.contains("setproxy"));
        assert!(shell_info.contains("proxy/setproxy"));
        let build = complete_values(&["shine", "app", "artifact", "apply", ""]);
        assert_eq!(build.contains("surge"), cfg!(target_os = "macos"));
        assert!(!build.contains("starship"));
        assert_eq!(
            complete_values(&["shine", "app", "refresh", ""]).contains("surge"),
            cfg!(target_os = "macos")
        );
        let info = complete_values(&["shine", "info", ""]);
        assert_eq!(info.contains("sys/split-dns"), has_split_dns);
        assert!(info.contains("app/starship"));
        let install = complete_values(&["shine", "install", ""]);
        assert!(install.contains("shell/proxy"));
        assert!(install.contains("shell/utils/shine-env-export"));
        assert!(
            complete_values(&["shine", "shell", "install", ""]).contains("utils/shine-env-export")
        );
        let preset_copy = complete_values(&["shine", "preset", "copy", ""]);
        assert!(preset_copy.contains("app/surge"));
        assert!(preset_copy.contains("shell/proxy"));
        assert!(preset_copy.contains("sys/macos"));
        assert!(!preset_copy.contains("surge"));
        assert!(
            !dir.join(".shine").exists(),
            "completion initialized runtime state"
        );
        assert_eq!(
            std::fs::read(dir.join("shine.config.toml")).unwrap(),
            b"broken = ["
        );
        std::env::set_current_dir(original_dir).unwrap();
        std::fs::remove_dir_all(dir).unwrap();
    }

    fn write_managed_sys_manifest(root: &Path, os: &str, id: &str) {
        let dir = root.join("sys").join(os);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("shine.toml"), format!("version=2\n[[items]]\nid='{id}'\nlabel='{id}'\nmode='managed'\ndriver='managed-file'\n[items.config]\nsource='data'\ntarget='~/data'\n")).unwrap();
    }

    #[test]
    fn config_dir_candidates_read_external_presets_without_creating_config() {
        let _guard = env_lock();
        let dir = temp_dir("config-dir");
        let os = crate::sys::completion_os_id().unwrap();
        write_managed_sys_manifest(&dir.join("presets"), &os, "custom-sys");
        for category in ["shell/.GiT", "shell/custom-shell", "app/custom-app"] {
            std::fs::create_dir_all(dir.join("presets").join(category)).unwrap();
        }
        for (file, contents) in [
            (
                "presets/shell/custom-shell/shine.toml",
                "[[files]]\nsource = \"tool.ts\"\nruntime = \"bun\"\ntarget = \"custom-tool\"\n",
            ),
            ("presets/shell/custom-shell/tool.ts", "// fixture\n"),
            (
                "tasks.toml",
                "[tasks.ship]\ncommand = [\"cargo\", \"publish\"]\n",
            ),
        ] {
            std::fs::write(dir.join(file), contents).unwrap();
        }
        unsafe {
            std::env::set_var("SHINE_CONFIG_DIR", &dir);
            std::env::remove_var("SHINE_PRESETS");
        }

        let paths = runtime_paths().unwrap();
        let shell = category_names(&paths, "shell");
        assert!(!shell.contains(".GiT"));
        assert!(shell.contains("custom-shell"));
        assert!(category_names(&paths, "app").contains("custom-app"));
        assert!(sys_item_names(SysCandidates::All).contains("custom-sys"));
        let shell_info = candidate_values(shell_info_candidates());
        assert!(shell_info.contains("custom-tool"));
        assert!(shell_info.contains("custom-shell/custom-tool"));
        assert!(complete_values(&["shine", "run", ""]).contains("ship"));
        let sys_apply = complete_values(&["shine", "sys", "apply", ""]);
        assert!(sys_apply.contains("custom-sys"));
        assert!(!sys_apply.contains("split-dns"));
        assert!(
            !dir.join("config.toml").exists(),
            "completion must not initialize config files"
        );

        unsafe {
            std::env::remove_var("SHINE_CONFIG_DIR");
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn external_candidates_include_overlay_without_loading_runtime_state() {
        let _guard = env_lock();
        let dir = temp_dir("external-overlay");
        let overlay = dir.join("overlay");
        for (root, name) in [(dir.join("presets"), "base"), (overlay.clone(), "extra")] {
            for kind in ["shell", "app"] {
                std::fs::create_dir_all(root.join(kind).join(name)).unwrap();
            }
            std::fs::write(
                root.join(format!("shell/{name}/shine.toml")),
                "[[files]]\nsource = 'tool.ts'\nruntime = 'bun'\ntarget = 'tool'\n",
            )
            .unwrap();
            std::fs::write(root.join(format!("shell/{name}/tool.ts")), "// fixture").unwrap();
            std::fs::write(
                root.join(format!("app/{name}/shine.toml")),
                "[artifact]\nscript = 'never.ts'\nteardown = 'never.ts'\n[[files]]\nsource = 'config.txt'\ngenerator = { script = 'never.ts' }\n",
            )
            .unwrap();
            write_managed_sys_manifest(
                &root,
                &crate::sys::completion_os_id().unwrap(),
                &format!("{name}-item"),
            );
        }
        let config = format!("presets_overlay_dir = {:?}\n", overlay.to_str().unwrap());
        std::fs::write(dir.join("config.toml"), &config).unwrap();
        std::fs::write(dir.join("trust.toml"), "malformed [").unwrap();
        unsafe {
            std::env::set_var("SHINE_CONFIG_DIR", &dir);
            std::env::remove_var("SHINE_PRESETS");
        }
        for (args, expected) in [
            (
                vec!["shine", "shell", "install", ""],
                vec!["base/tool", "extra/tool"],
            ),
            (vec!["shine", "app", "install", ""], vec!["base", "extra"]),
            (
                vec!["shine", "app", "artifact", "apply", ""],
                vec!["base", "extra"],
            ),
            (
                vec!["shine", "app", "artifact", "remove", ""],
                vec!["base", "extra"],
            ),
            (vec!["shine", "app", "refresh", ""], vec!["base", "extra"]),
            (vec!["shine", "sys", "apply", ""], vec!["extra-item"]),
        ] {
            let values = complete_values(&args);
            for value in expected {
                assert!(values.contains(value), "{args:?}: {values:?}");
            }
            assert!(!values.contains("proxy"), "{values:?}");
            assert!(!values.contains("starship"), "{values:?}");
            assert!(!values.contains("split-dns"), "{values:?}");
            assert!(!values.contains("base-item"), "{values:?}");
        }
        assert_eq!(
            std::fs::read_to_string(dir.join("config.toml")).unwrap(),
            config
        );
        assert_eq!(
            std::fs::read_to_string(dir.join("trust.toml")).unwrap(),
            "malformed ["
        );
        assert!(!dir.join("app-manifest.toml").exists());
        assert!(!dir.join("installed").exists());
        std::fs::remove_dir_all(dir).unwrap();
    }

    fn write_overlay_config(config_dir: &Path, overlay: &Path) {
        std::fs::write(
            config_dir.join("config.toml"),
            format!(
                "presets_overlay_dir = \"{}\"\n",
                overlay.to_string_lossy().replace('\\', "\\\\")
            ),
        )
        .unwrap();
    }

    #[tokio::test]
    async fn completion_uses_discovered_overlay_after_loading_another_config() {
        let _guard = env_lock();
        let home = temp_dir("completion-config-isolation");
        let overlay = home.join("active-overlay");
        let other = home.join("other-config");
        let other_overlay = home.join("other-overlay");
        std::fs::create_dir_all(home.join(".shine")).unwrap();
        std::fs::create_dir_all(&other).unwrap();
        for (dir, id) in [(&overlay, "active-item"), (&other_overlay, "other-item")] {
            write_managed_sys_manifest(dir, &crate::sys::completion_os_id().unwrap(), id);
            std::fs::create_dir_all(dir.join(format!("shell/{id}"))).unwrap();
        }
        write_overlay_config(&home.join(".shine"), &overlay);
        write_overlay_config(&other, &other_overlay);
        unsafe {
            std::env::set_var("HOME", &home);
            std::env::set_var("SHINE_CONFIG_DIR", &other);
            std::env::remove_var("SHINE_PRESETS");
        }
        std::env::set_current_dir(&home).unwrap();
        let unrelated = crate::config::Config::load_read_only().await.unwrap();
        assert_eq!(
            unrelated.active_presets_overlay_dir(),
            Some(other_overlay.as_path())
        );
        unsafe { std::env::remove_var("SHINE_CONFIG_DIR") };
        let shell = category_names(&runtime_paths().unwrap(), "shell");
        assert!(shell.contains("proxy"));
        assert!(shell.contains("active-item"));
        assert!(!shell.contains("other-item"));
        let sys = sys_item_names(SysCandidates::All);
        assert!(sys.contains("active-item"));
        assert!(!sys.contains("other-item"));
        assert!(!sys.contains("split-dns"));
        assert!(!other.join("presets").exists());
        std::env::set_current_dir(home.parent().unwrap()).unwrap();
        std::fs::remove_dir_all(home).unwrap();
    }
}
