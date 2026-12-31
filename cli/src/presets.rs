mod destinations;
mod overlay;
use crate::output::escape_controls;
use crate::persist::resolve_output_directory;
use anyhow::{Context, Result, bail};
use overlay::Overlay;
pub(crate) use overlay::read_env_catalog;
use shine_core::runtime::is_git_metadata_entry;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use tokio::fs;

pub(crate) const ENV_CATALOG_FILE: &str = "env.toml";

#[derive(rust_embed::RustEmbed)]
#[folder = "$CARGO_MANIFEST_DIR/presets"]
#[exclude = "**/.DS_Store"]
#[exclude = "**/node_modules/**"]
struct PresetAssets;

/// A live view of the embedded bundle with one explicitly selected overlay.
///
/// Enumeration and reads share the same source selection. This is not a frozen
/// runtime snapshot; Core continues to receive its snapshot through the host.
pub struct PresetAssetReader<'a> {
    overlay_dir: Option<&'a Path>,
}

impl<'a> PresetAssetReader<'a> {
    pub fn new(overlay_dir: Option<&'a Path>) -> Self {
        Self { overlay_dir }
    }

    pub fn asset_paths(&self, prefix: &str) -> Vec<String> {
        let prefix = prefix.trim_end_matches('/');
        let mut paths: BTreeSet<_> = embedded_asset_paths(prefix).into_iter().collect();
        if let Some(overlay) = self.overlay_dir.and_then(|path| Overlay::open(path).ok()) {
            let _ = overlay.collect_paths(prefix, &mut paths, None);
        }
        paths.into_iter().collect()
    }

    pub fn read_asset_bytes(&self, path: &str) -> Option<Vec<u8>> {
        self.overlay_dir
            .and_then(|root| read_asset(root, path).ok())
            .or_else(|| read_embedded_asset_bytes(path))
    }
}

fn read_asset(root: &Path, path: &str) -> Result<Vec<u8>> {
    anyhow::ensure!(is_safe_asset_path(path), "invalid preset asset path");
    Overlay::open(root)?.read(Path::new(path))
}

/// Optional diagnostics and completion only. Never use live bytes to approve a Plan.
pub(crate) fn sys_catalog_entry(
    os: &str,
    external_root: Option<&Path>,
    overlay_root: Option<&Path>,
) -> Option<shine_core::runtime::LoadedSysPreset> {
    let category = format!("sys/{os}");
    let path = format!("{category}/shine.toml");
    let parse = |root: &Path, bytes: Vec<u8>| {
        Some(shine_core::runtime::LoadedSysPreset {
            manifest: shine_core::runtime::parse_sys_manifest(std::str::from_utf8(&bytes).ok()?)
                .ok()?,
            root: root.join(&category),
        })
    };
    for root in overlay_root.into_iter().chain(external_root) {
        match read_asset(root, &path) {
            Ok(bytes) => return parse(root, bytes),
            Err(e)
                if e.downcast_ref::<std::io::Error>()
                    .is_some_and(|err| err.kind() == std::io::ErrorKind::NotFound) => {}
            Err(_) => return None,
        }
    }
    if external_root.is_some() {
        return None;
    }
    parse(Path::new(""), read_embedded_asset_bytes(&path)?)
}

/// Read names and the winning Shell manifests. Tab completion never needs script contents.
pub(crate) fn shell_completion_commands(
    external_root: Option<&Path>,
    overlay_root: Option<&Path>,
) -> Result<BTreeMap<String, BTreeSet<String>>> {
    let external = external_root.and_then(|root| Overlay::open(root).ok());
    let overlay = overlay_root.map(Overlay::open).transpose()?;
    let paths_in = |layer: Option<&Overlay<'_>>| -> Result<_> {
        let mut paths = BTreeSet::new();
        if let Some(layer) = layer {
            layer.collect_paths("shell", &mut paths, None)?;
        }
        Ok(paths)
    };
    let base_paths = if external_root.is_some() {
        paths_in(external.as_ref())?
    } else {
        embedded_asset_paths("shell").into_iter().collect()
    };
    let overlay_paths = paths_in(overlay.as_ref())?;
    let mut categories: BTreeMap<&str, BTreeSet<String>> = BTreeMap::new();
    for path in base_paths.union(&overlay_paths) {
        if let Some((category, relative)) =
            path.strip_prefix("shell/").and_then(|p| p.split_once('/'))
        {
            categories
                .entry(category)
                .or_default()
                .insert(relative.to_owned());
        }
    }
    let platform = shine_core::runtime::RuntimePlatform::current();
    let shell = crate::shells::get_shell().unwrap_or_default();
    let names = categories
        .into_iter()
        .filter_map(|(category, sources)| {
            let manifest = if sources.contains("shine.toml") {
                let key = format!("shell/{category}/shine.toml");
                let bytes = if overlay_paths.contains(&key) {
                    overlay.as_ref()?.read(Path::new(&key)).ok()?
                } else if let Some(external) = &external {
                    external.read(Path::new(&key)).ok()?
                } else {
                    read_embedded_asset_bytes(&key)?
                };
                Some(bytes)
            } else {
                None
            };
            let commands = shine_core::runtime::shell_catalog_command_names(
                &sources,
                manifest.as_deref(),
                platform,
                shell,
            )
            .ok()?;
            (!commands.is_empty()).then(|| (category.to_owned(), commands))
        })
        .collect();
    Ok(names)
}

pub struct ExtractReport {
    pub created: Vec<PathBuf>,
    pub skipped: Vec<PathBuf>,
    pub overwritten: Vec<PathBuf>,
}

/// Return paths from the binary's embedded preset bundle only.
///
/// Unlike [`PresetAssetReader::asset_paths`], this deliberately excludes overlays.
/// It is used when users ask for a pristine copy of what the current binary ships.
pub fn embedded_asset_paths(prefix: &str) -> Vec<String> {
    let normalized = prefix.trim_end_matches('/');
    let filter = if normalized.is_empty() {
        String::new()
    } else {
        format!("{normalized}/")
    };
    let mut paths = BTreeSet::new();
    for asset_path in PresetAssets::iter() {
        let relative: &str = asset_path.as_ref();
        if (filter.is_empty() || relative.starts_with(filter.as_str()))
            && !contains_git_metadata(relative)
        {
            paths.insert(relative.to_string());
        }
    }
    paths.into_iter().collect()
}

/// Read a file from the binary's embedded preset bundle, ignoring overlays.
pub fn read_embedded_asset_bytes(path: &str) -> Option<Vec<u8>> {
    if !is_safe_asset_path(path) {
        return None;
    }
    PresetAssets::get(path).map(|file| file.data.as_ref().to_vec())
}

fn contains_git_metadata(path: &str) -> bool {
    Path::new(path)
        .components()
        .any(|part| is_git_metadata_entry(Path::new(part.as_os_str())))
}

fn is_safe_asset_path(path: &str) -> bool {
    shine_core::runtime::is_relative_preset_path(path) && !contains_git_metadata(path)
}

pub(crate) struct PresetExport<'a> {
    target: PathBuf,
    root: PathBuf,
    overwrite: bool,
    overlay: Option<Overlay<'a>>,
    overrides: BTreeSet<String>,
    embedded: Vec<String>,
}

impl<'a> PresetAssetReader<'a> {
    pub(crate) fn prepare_export(
        &self,
        target: &Path,
        overwrite: bool,
    ) -> Result<PresetExport<'a>> {
        let overlay = self.overlay_dir.map(Overlay::open).transpose()?;
        let mut overrides = BTreeSet::new();
        let directory = resolve_output_directory(&std::path::absolute(target)?)?;
        if let Some(overlay) = &overlay {
            let output_dir = match cap_std::fs::Dir::open_ambient_dir(
                &directory,
                cap_std::ambient_authority(),
            ) {
                Ok(dir) => Some(dir),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
                Err(e) => return Err(e).context("opening preset export destination"),
            };
            overlay.collect_paths("", &mut overrides, output_dir.as_ref())?;
            overrides
                .retain(|path| !shine_core::runtime::is_configuration_sidecar(Path::new(path)));
            if overwrite && let Some(output) = &output_dir {
                overlay.check_export_overwrites(output, &directory, &overrides)?;
            }
        }
        Ok(PresetExport {
            target: target.to_owned(),
            root: directory,
            overwrite,
            overlay,
            overrides,
            embedded: embedded_asset_paths(""),
        })
    }

    pub async fn extract_all(&self, target_dir: &Path, overwrite: bool) -> Result<ExtractReport> {
        self.prepare_export(target_dir, overwrite)?
            .extract(&crate::config::early_runtime_dir()?)
            .await
    }
}

impl PresetExport<'_> {
    pub(crate) fn output_paths(&self) -> impl Iterator<Item = &str> {
        // Report collisions introduced by the overlay before common embedded
        // assets (e.g. env.toml when exporting into the runtime itself).
        self.overrides
            .iter()
            .chain(&self.embedded)
            .map(String::as_str)
    }

    pub(crate) fn verify_destination(&self) -> Result<&Path> {
        anyhow::ensure!(
            resolve_output_directory(&std::path::absolute(&self.target)?)? == self.root,
            "preset export destination changed after preflight; retry"
        );
        Ok(&self.root)
    }

    pub(crate) async fn extract(self, state: &Path) -> Result<ExtractReport> {
        self.verify_destination()?;
        crate::persist::check_output_directory(
            state,
            &self.target,
            self.output_paths().map(Path::new),
        )?;
        let target_dir = &self.root;
        let overwrite = self.overwrite;
        let paths =
            destinations::select(state, target_dir, self.embedded, &self.overrides, overwrite)
                .await?;
        extract_files_at_root(
            paths.iter().map(String::as_str),
            |path| {
                if let Some(overlay) = &self.overlay
                    && self.overrides.contains(path)
                {
                    overlay.read_with_mode(Path::new(path))
                } else {
                    embedded_export_file(path)
                }
            },
            state,
            target_dir,
            &self.target,
            overwrite,
        )
        .await
    }
}

fn embedded_export_file(path: &str) -> Result<(Vec<u8>, bool)> {
    read_embedded_asset_bytes(path)
        .map(|bytes| (bytes, path.ends_with(".sh")))
        .with_context(|| format!("preset asset missing: {}", escape_controls(path)))
}

/// Extract one prefix from the binary's embedded preset bundle only.
pub async fn extract_embedded_prefix(
    prefix: &str,
    target_dir: &Path,
    overwrite: bool,
) -> Result<ExtractReport> {
    let paths = if prefix.trim_end_matches('/').is_empty() {
        Vec::new()
    } else {
        embedded_asset_paths(prefix)
    };
    extract_files(
        paths.iter().map(String::as_str),
        embedded_export_file,
        target_dir,
        overwrite,
    )
    .await
}

async fn extract_files<'a>(
    paths: impl Iterator<Item = &'a str> + Clone,
    read: impl Fn(&str) -> Result<(Vec<u8>, bool)>,
    target_dir: &Path,
    overwrite: bool,
) -> Result<ExtractReport> {
    let state = crate::config::early_runtime_dir()?;
    let root =
        crate::persist::check_output_directory(&state, target_dir, paths.clone().map(Path::new))?;
    extract_files_at_root(paths, read, &state, &root, target_dir, overwrite).await
}

async fn extract_files_at_root<'a>(
    paths: impl Iterator<Item = &'a str> + Clone,
    read: impl Fn(&str) -> Result<(Vec<u8>, bool)>,
    state: &Path,
    target_dir: &Path,
    reported_dir: &Path,
    overwrite: bool,
) -> Result<ExtractReport> {
    anyhow::ensure!(
        crate::persist::check_output_directory(state, reported_dir, paths.clone().map(Path::new))?
            == target_dir,
        "preset output directory changed before extraction"
    );
    fs::create_dir_all(target_dir).await?;
    let root = fs::canonicalize(target_dir).await?;
    anyhow::ensure!(
        root == target_dir,
        "preset output directory changed during extraction"
    );
    let mut report = ExtractReport {
        created: Vec::new(),
        skipped: Vec::new(),
        overwritten: Vec::new(),
    };

    // Check every selected destination before publishing the first file.
    for relative in paths.clone() {
        if !is_safe_asset_path(relative) {
            bail!("Unsafe asset path rejected: {relative}");
        }
        let dest = root.join(relative);
        check_extraction_parents(&root, &dest, false).await?;
        extraction_file_metadata(&dest).await?;
    }
    for relative in paths {
        let dest = root.join(relative);
        let reported_dest = reported_dir.join(relative);

        let output = crate::persist::external_output(state, &reported_dest)?;
        anyhow::ensure!(
            output.resolved == dest,
            "preset output directory changed during extraction"
        );
        check_extraction_parents(&root, &dest, true).await?;
        let previous = extraction_file_metadata(&dest).await?;
        if previous.is_some() && !overwrite {
            report.skipped.push(reported_dest);
            continue;
        }

        let (file, source_executable) = read(relative)?;
        // Only fresh destinations take source intent. Overwrites keep the legacy .sh +x rule.
        let executable = if previous.is_some() {
            relative.ends_with(".sh")
        } else {
            source_executable
        };

        check_extraction_parents(&root, &dest, false).await?;
        if !write_extracted_file(output, file, overwrite, executable).await? {
            report.skipped.push(reported_dest);
            continue;
        }

        if previous.is_some() {
            report.overwritten.push(reported_dest);
        } else {
            report.created.push(reported_dest);
        }
    }

    Ok(report)
}

fn is_extraction_link(metadata: &std::fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        metadata.file_attributes() & 0x400 != 0 // FILE_ATTRIBUTE_REPARSE_POINT
    }
    #[cfg(not(windows))]
    {
        metadata.file_type().is_symlink()
    }
}

async fn check_extraction_parents(root: &Path, dest: &Path, create_missing: bool) -> Result<()> {
    let mut current = root.to_path_buf();
    let root_metadata = fs::symlink_metadata(root).await?;
    if !root_metadata.is_dir()
        || is_extraction_link(&root_metadata)
        || fs::canonicalize(root).await? != root
    {
        bail!(
            "preset output root must remain a regular directory: {}",
            escape_controls(&root.display().to_string())
        );
    }
    let parent = dest.parent().context("preset output has no parent")?;
    for component in parent.strip_prefix(root)?.components() {
        if !matches!(component, std::path::Component::Normal(_)) {
            bail!("invalid preset output component");
        }
        current.push(component);
        let metadata = match fs::symlink_metadata(&current).await {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                if !create_missing {
                    return Ok(());
                }
                if let Err(error) = fs::create_dir(&current).await
                    && error.kind() != std::io::ErrorKind::AlreadyExists
                {
                    return Err(error).with_context(|| {
                        format!(
                            "creating {}",
                            escape_controls(&current.display().to_string())
                        )
                    });
                }
                fs::symlink_metadata(&current).await?
            }
            Err(error) => return Err(error.into()),
        };
        if !metadata.is_dir() || is_extraction_link(&metadata) {
            bail!(
                "preset output parent must not be a link or special file: {}",
                escape_controls(&current.display().to_string())
            );
        }
    }
    Ok(())
}

async fn extraction_file_metadata(path: &Path) -> Result<Option<std::fs::Metadata>> {
    match fs::symlink_metadata(path).await {
        Ok(metadata) if metadata.is_file() && !is_extraction_link(&metadata) => Ok(Some(metadata)),
        Ok(_) => bail!(
            "preset output must be a regular file, not a link or special file: {}",
            escape_controls(&path.display().to_string())
        ),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error)
            .with_context(|| format!("checking {}", escape_controls(&path.display().to_string()))),
    }
}

async fn write_extracted_file(
    output: crate::persist::OutputPath,
    bytes: Vec<u8>,
    overwrite: bool,
    executable: bool,
) -> Result<bool> {
    let dest = output.resolved.clone();
    let result = crate::persist::publish_asset(output, bytes, overwrite, executable).await;
    match result {
        Ok(()) => Ok(true),
        Err(error)
            if !overwrite
                && error
                    .downcast_ref::<std::io::Error>()
                    .is_some_and(|error| error.kind() == std::io::ErrorKind::AlreadyExists) =>
        {
            Ok(false)
        }
        Err(error) => Err(error).with_context(|| {
            format!(
                "writing preset: {}",
                escape_controls(&dest.display().to_string())
            )
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn external_shell_runtime(
        root: &Path,
    ) -> shine_core::runtime::CoreRuntime<shine_core::runtime::RealHost> {
        use shine_core::runtime::*;
        let snapshot = capture_preset_snapshot(
            &RealHost,
            PresetSnapshotRequest {
                source: PresetSnapshotSource::External(root.to_path_buf()),
                overlay_root: None,
            },
        )
        .await
        .unwrap();
        let mut context = RuntimeContext::isolated(
            root.join("home"),
            root.join("state"),
            root.to_path_buf(),
            root.join("bin"),
            RuntimePlatform::Linux,
        );
        context.is_external_presets = true;
        context.shell = ShellType::Zsh;
        CoreRuntime::new(RealHost, context, snapshot)
    }

    use tokio::fs;

    #[test]
    fn embedded_bundle_excludes_finder_metadata_and_dependency_trees() {
        assert!(PresetAssets::get("env.toml").is_some());
        for name in [
            ".DS_Store",
            "app/.DS_Store",
            "node_modules/probe",
            "tooling/node_modules/probe",
        ] {
            assert!(PresetAssets::get(name).is_none(), "{name}");
        }
        assert!(!PresetAssets::iter().any(|name| {
            let path = Path::new(name.as_ref());
            path.ends_with(".DS_Store")
                || path
                    .parent()
                    .is_some_and(|dir| dir.components().any(|c| c.as_os_str() == "node_modules"))
        }));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn linked_catalog_uses_open_root_and_requires_a_regular_target() {
        use std::os::unix::fs::symlink;
        let temp = make_temp_dir().await;
        let root = temp.join("base");
        fs::create_dir(&root).await.unwrap();
        fs::write(temp.join("catalog"), b"original").await.unwrap();
        symlink("../catalog", root.join("env.toml")).unwrap();
        let opened =
            cap_std::fs::Dir::open_ambient_dir(&root, cap_std::ambient_authority()).unwrap();
        fs::rename(&root, temp.join("old")).await.unwrap();
        fs::create_dir(&root).await.unwrap();
        fs::write(root.join("env.toml"), b"replacement")
            .await
            .unwrap();
        assert_eq!(
            overlay::read_catalog_entry(&opened, true).unwrap().unwrap(),
            b"original"
        );
        fs::remove_file(temp.join("catalog")).await.unwrap();
        symlink("/dev/null", temp.join("catalog")).unwrap();
        assert!(overlay::read_catalog_entry(&opened, true).is_err());
        let leaf = temp.join("old/env.toml");
        fs::remove_file(&leaf).await.unwrap();
        fs::create_dir(&leaf).await.unwrap();
        for follow_links in [false, true] {
            let error = overlay::read_catalog_entry(&opened, follow_links).unwrap_err();
            assert_eq!(error.to_string(), "catalog must be a regular file");
        }
        fs::remove_dir_all(temp).await.unwrap();
    }

    async fn make_temp_dir() -> PathBuf {
        crate::test_support::make_temp_dir("shine-presets").await
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn extraction_rejects_linked_files_and_parents_without_touching_referents() {
        use std::os::unix::fs::symlink;
        for (parent_link, dangling, force) in [
            (false, false, true),
            (false, true, false),
            (true, false, false),
            (true, false, true),
        ] {
            let root = make_temp_dir().await;
            let target = root.join("output\nFORGED\r\t\u{1b}");
            let outside = root.join("outside");
            fs::create_dir_all(target.join("app/demo")).await.unwrap();
            fs::create_dir_all(&outside).await.unwrap();
            let victim = outside.join("config");
            if !dangling {
                fs::write(&victim, b"user contents").await.unwrap();
            }
            if parent_link {
                fs::remove_dir(target.join("app/demo")).await.unwrap();
                symlink(&outside, target.join("app/demo")).unwrap();
            } else {
                symlink(&victim, target.join("app/demo/config")).unwrap();
            }
            let result = extract_files(
                std::iter::once("app/demo/config"),
                |_| Ok((b"preset contents".to_vec(), false)),
                &target,
                force,
            )
            .await;
            let message = result
                .err()
                .expect("linked extraction was accepted")
                .to_string();
            assert!(!message.contains(['\r', '\t', '\u{1b}']), "{message:?}");
            assert!(message.contains(r"output\nFORGED\r\t\u{1b}"), "{message}");
            if dangling {
                assert!(!victim.exists());
            } else {
                assert_eq!(fs::read(&victim).await.unwrap(), b"user contents");
            }
            fs::remove_dir_all(root).await.unwrap();
        }
    }

    #[tokio::test]
    async fn forced_extraction_replaces_hard_links_without_modifying_other_names() {
        let root = make_temp_dir().await;
        let target = root.join("output");
        fs::create_dir_all(&target).await.unwrap();
        let outside = root.join("outside");
        fs::write(&outside, b"user contents").await.unwrap();
        fs::hard_link(&outside, target.join("config"))
            .await
            .unwrap();
        extract_files(
            std::iter::once("config"),
            |_| Ok((b"preset contents".to_vec(), false)),
            &target,
            true,
        )
        .await
        .unwrap();
        assert_eq!(fs::read(&outside).await.unwrap(), b"user contents");
        assert_eq!(
            fs::read(target.join("config")).await.unwrap(),
            b"preset contents"
        );
        fs::remove_dir_all(root).await.unwrap();
    }

    #[tokio::test]
    async fn concurrent_nonforce_extraction_publishes_one_complete_file() {
        let root = make_temp_dir().await;
        let first = vec![b'a'; 64 * 1024];
        let second = vec![b'b'; 64 * 1024];
        let extract = |contents: Vec<u8>| {
            extract_files(
                std::iter::once("config"),
                move |_| Ok((contents.clone(), false)),
                &root,
                false,
            )
        };
        let (a, b) = tokio::join!(extract(first.clone()), extract(second.clone()));
        let a = a.unwrap();
        let b = b.unwrap();
        assert_eq!(a.created.len() + b.created.len(), 1);
        assert_eq!(a.skipped.len() + b.skipped.len(), 1);
        let contents = fs::read(root.join("config")).await.unwrap();
        assert!(contents == first || contents == second);
        assert_eq!(std::fs::read_dir(&root).unwrap().count(), 1);
        fs::remove_dir_all(root).await.unwrap();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn extraction_preserves_regular_file_modes_and_publishes_executable_scripts() {
        use std::os::unix::fs::PermissionsExt;
        let root = make_temp_dir().await;
        for (name, original, expected) in [("config", 0o640, 0o640), ("tool.sh", 0o600, 0o711)] {
            let dest = root.join(name);
            fs::write(&dest, b"old").await.unwrap();
            fs::set_permissions(&dest, std::fs::Permissions::from_mode(original))
                .await
                .unwrap();
            extract_files(
                std::iter::once(name),
                |path| Ok((b"new".to_vec(), path.ends_with(".sh"))),
                &root,
                true,
            )
            .await
            .unwrap();
            assert_eq!(
                fs::metadata(&dest).await.unwrap().permissions().mode() & 0o777,
                expected
            );
            assert_eq!(fs::read(dest).await.unwrap(), b"new");
        }
        fs::remove_dir_all(root).await.unwrap();
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn extraction_excludes_windows_junctions_in_sources_and_destinations() {
        let root = make_temp_dir().await;
        let target = root.join("output");
        let outside = root.join("outside");
        fs::create_dir_all(&target).await.unwrap();
        fs::create_dir_all(&outside).await.unwrap();
        let link = target.join("shell");
        let status = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&link)
            .arg(&outside)
            .status()
            .unwrap();
        assert!(status.success());
        let result = extract_files(
            std::iter::once("shell/config"),
            |_| Ok((b"preset".to_vec(), false)),
            &target,
            true,
        )
        .await;
        assert!(result.is_err());
        assert!(!outside.join("config").exists());
        let key = "shell/proxy/set_proxy.sh";
        fs::create_dir_all(outside.join("proxy")).await.unwrap();
        fs::write(outside.join("proxy/set_proxy.sh"), b"outside overlay")
            .await
            .unwrap();
        let reader = PresetAssetReader::new(Some(&target));
        let exported = root.join("exported");
        reader.extract_all(&exported, false).await.unwrap();
        let builtin = read_embedded_asset_bytes(key).unwrap();
        assert_eq!(reader.read_asset_bytes(key).unwrap(), builtin);
        assert_eq!(fs::read(exported.join(key)).await.unwrap(), builtin);
        fs::remove_dir(link).await.unwrap();
        fs::remove_dir_all(root).await.unwrap();
    }

    #[tokio::test]
    async fn overlay_asset_paths_include_new_files_and_skip_node_modules() {
        let dir = make_temp_dir().await;
        fs::create_dir_all(dir.join("shell/personal/node_modules/zod"))
            .await
            .unwrap();
        fs::write(dir.join("shell/personal/hello.sh"), b"#!/bin/bash\n")
            .await
            .unwrap();
        fs::write(dir.join("shell/personal/package.json"), b"{}")
            .await
            .unwrap();
        fs::write(
            dir.join("shell/personal/bun.lock"),
            b"lockfileVersion = 1\n",
        )
        .await
        .unwrap();
        fs::write(
            dir.join("shell/personal/node_modules/zod/index.js"),
            b"export {}",
        )
        .await
        .unwrap();

        let reader = PresetAssetReader::new(Some(&dir));
        assert!(
            reader
                .asset_paths("shell")
                .contains(&"shell/personal/hello.sh".to_string())
        );
        let paths = reader.asset_paths("shell/personal");

        assert!(paths.contains(&"shell/personal/package.json".to_string()));
        assert!(paths.contains(&"shell/personal/bun.lock".to_string()));
        assert!(paths.iter().all(|path| !path.contains("node_modules")));
        fs::remove_dir_all(&dir).await.unwrap();
    }

    #[tokio::test]
    async fn readers_keep_overlay_enumeration_reads_and_extraction_isolated() {
        let root = make_temp_dir().await;
        let a = root.join("a");
        let b = root.join("b");
        let key = "shell/proxy/set_proxy.sh";
        for (dir, marker) in [(&a, b"a"), (&b, b"b")] {
            fs::create_dir_all(dir.join("shell/proxy")).await.unwrap();
            fs::write(dir.join(key), marker).await.unwrap();
        }
        fs::write(a.join("shell/proxy/a-only.txt"), b"only a")
            .await
            .unwrap();
        let readers = [
            PresetAssetReader::new(Some(&a)),
            PresetAssetReader::new(Some(&b)),
            PresetAssetReader::new(None),
        ];
        let embedded = read_embedded_asset_bytes(key).unwrap();
        for _ in 0..2 {
            for (reader, expected) in readers.iter().zip([b"a".as_slice(), b"b", &embedded]) {
                assert_eq!(reader.read_asset_bytes(key).unwrap(), expected);
                assert_eq!(
                    reader.read_asset_bytes("env.toml"),
                    read_embedded_asset_bytes("env.toml")
                );
                for unsafe_path in ["../env.toml", "/env.toml", "shell/../../env.toml"] {
                    assert!(reader.read_asset_bytes(unsafe_path).is_none());
                }
            }
        }
        let paths = readers[0].asset_paths("shell/proxy/");
        assert!(paths.windows(2).all(|pair| pair[0] < pair[1]));
        assert!(paths.contains(&"shell/proxy/a-only.txt".to_string()));
        assert!(
            !readers[1]
                .asset_paths("shell/proxy")
                .contains(&"shell/proxy/a-only.txt".to_string())
        );
        let config_a = crate::config::Config::new_for_test(&root.join("config-a"))
            .with_presets_overlay_dir_override(Some(a.clone()));
        let config_b = crate::config::Config::new_for_test(&root.join("config-b"))
            .with_presets_overlay_dir_override(Some(b.clone()));
        let out_a = root.join("out-a");
        let out_b = root.join("out-b");
        let (a_result, b_result) = tokio::join!(
            crate::preset_commands::handle_preset_export(&config_a, Some(out_a.clone()), false),
            crate::preset_commands::handle_preset_export(&config_b, Some(out_b.clone()), false),
        );
        a_result.unwrap();
        b_result.unwrap();
        assert_eq!(fs::read(out_a.join(key)).await.unwrap(), b"a");
        assert_eq!(fs::read(out_b.join(key)).await.unwrap(), b"b");
        assert!(!out_b.join("shell/proxy/a-only.txt").exists());
        fs::remove_dir_all(root).await.unwrap();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn overlay_enumeration_preserves_root_alias_and_excludes_tree_links() {
        use std::os::unix::fs::symlink;
        let root = make_temp_dir().await;
        let overlay = root.join("overlay");
        fs::create_dir_all(overlay.join("shell/personal"))
            .await
            .unwrap();
        fs::write(overlay.join("shell/personal/real.sh"), b"real")
            .await
            .unwrap();
        let alias = root.join("alias");
        symlink(&overlay, &alias).unwrap();
        symlink(
            overlay.join("shell/personal/real.sh"),
            overlay.join("shell/personal/link.sh"),
        )
        .unwrap();
        symlink(overlay.join("shell/personal"), overlay.join("shell/linked")).unwrap();
        symlink(
            overlay.join("shell/personal/real.sh"),
            overlay.join("env.toml"),
        )
        .unwrap();
        symlink(overlay.join("shell/personal"), overlay.join("shell/proxy")).unwrap();
        fs::write(
            overlay.join("shell/personal/set_proxy.sh"),
            b"outside selected category",
        )
        .await
        .unwrap();
        let reader = PresetAssetReader::new(Some(&alias));
        let output = root.join("export");
        reader.extract_all(&output, false).await.unwrap();
        for key in ["env.toml", "shell/proxy/set_proxy.sh"] {
            assert_eq!(reader.read_asset_bytes(key), read_embedded_asset_bytes(key));
            assert_eq!(
                fs::read(output.join(key)).await.unwrap(),
                read_embedded_asset_bytes(key).unwrap()
            );
        }
        let paths = reader.asset_paths("shell");
        assert!(paths.contains(&"shell/personal/real.sh".to_string()));
        assert!(
            !paths
                .iter()
                .any(|path| path.contains("/link.sh") || path.starts_with("shell/linked/"))
        );
        assert_eq!(
            reader.read_asset_bytes("shell/personal/real.sh").unwrap(),
            b"real"
        );
        fs::remove_dir_all(root).await.unwrap();
    }

    #[cfg(unix)]
    #[tokio::test]
    #[allow(clippy::await_holding_lock)]
    async fn mirror_extraction_rechecks_after_reading_the_asset() {
        let _guard = crate::test_support::env_lock();
        let root = make_temp_dir().await;
        let out = root.join("out");
        let state = root.join("state");
        std::fs::create_dir_all(&out).unwrap();
        std::fs::create_dir(&state).unwrap();
        unsafe {
            std::env::set_var("SHINE_CONFIG_DIR", &state);
        }
        let file = out.join("asset");
        std::fs::write(&file, b"old").unwrap();
        let result = extract_files(
            std::iter::once("asset"),
            |_| {
                std::os::unix::fs::symlink(&out, state.join("overlay"))?;
                Ok((b"changed".to_vec(), false))
            },
            &out,
            true,
        )
        .await;
        let bytes = std::fs::read(&file).unwrap();
        let count = std::fs::read_dir(&out).unwrap().count();
        std::fs::remove_dir_all(root).unwrap();
        assert!(
            result.is_err() && bytes == b"old" && count == 1,
            "{bytes:?}"
        );
    }

    #[tokio::test]
    async fn prepared_export_keeps_the_directory_selected_through_a_root_alias() {
        let root = make_temp_dir().await;
        let original = root.join("original");
        let replacement = root.join("replacement");
        let alias = root.join("alias");
        for (dir, contents) in [(&original, "selected"), (&replacement, "replacement")] {
            fs::create_dir(dir).await.unwrap();
            fs::write(dir.join("env.toml"), contents).await.unwrap();
        }
        #[cfg(unix)]
        let link = |target: &Path| std::os::unix::fs::symlink(target, &alias).unwrap();
        #[cfg(windows)]
        let link = |target: &Path| {
            assert!(
                std::process::Command::new("cmd")
                    .args(["/C", "mklink", "/J"])
                    .arg(&alias)
                    .arg(target)
                    .status()
                    .unwrap()
                    .success()
            );
        };
        link(&original);
        let out = root.join("export");
        let export = PresetAssetReader::new(Some(&alias))
            .prepare_export(&out, true)
            .unwrap();
        #[cfg(unix)]
        {
            fs::remove_file(&alias).await.unwrap();
            // Also replace the resolved path, so caching a canonical path would fail.
            fs::rename(&original, root.join("retired")).await.unwrap();
            fs::rename(&replacement, &original).await.unwrap();
            link(&original);
        }
        #[cfg(windows)]
        {
            fs::remove_dir(&alias).await.unwrap();
            link(&replacement);
        }
        export.extract(&root).await.unwrap();
        assert_eq!(fs::read(out.join("env.toml")).await.unwrap(), b"selected");
        fs::remove_dir_all(root).await.unwrap();
    }

    #[test]
    fn embedded_shell_metadata_missing_category_returns_empty() {
        let cats = crate::core_runtime::from_embedded_presets_for_platform(
            shine_core::runtime::RuntimePlatform::Linux,
        )
        .shell_categories(Some("nonexistent"))
        .unwrap();
        assert!(cats.is_empty());
    }

    // Production snapshot discovery and metadata regressions.

    #[tokio::test]
    async fn external_shell_metadata_returns_empty_for_missing_dir() {
        let missing =
            std::env::temp_dir().join(format!("shine-presets-no-{}", uuid::Uuid::new_v4()));
        let runtime = external_shell_runtime(&missing).await;
        let cats = runtime.shell_categories(None).unwrap();
        assert!(
            runtime
                .shell_categories(Some("missing"))
                .unwrap_err()
                .to_string()
                .contains("not found")
        );
        assert!(cats.is_empty());
    }

    #[tokio::test]
    async fn external_shell_metadata_discovers_scripts_and_ignores_non_script_assets() {
        let dir = make_temp_dir().await;
        let cat_dir = dir.join("shell/myplugin");
        fs::create_dir_all(&cat_dir).await.unwrap();
        fs::write(
            cat_dir.join("hello.sh"),
            b"#!/bin/bash\n# Says hello.\necho hello\n",
        )
        .await
        .unwrap();

        fs::write(cat_dir.join("readme.md"), b"# readme\n")
            .await
            .unwrap();
        let cats = external_shell_runtime(&dir)
            .await
            .shell_categories(None)
            .unwrap();

        assert_eq!(cats.len(), 1, "should find exactly one category");
        assert_eq!(cats[0].name, "myplugin");
        assert_eq!(cats[0].files.len(), 1);
        assert_eq!(cats[0].files[0].source_rel, Path::new("hello.sh"));
        assert_eq!(cats[0].files[0].description, vec!["Says hello."]);

        fs::remove_dir_all(&dir).await.unwrap();
    }

    #[tokio::test]
    async fn external_shell_metadata_returns_alphabetical_order() {
        let dir = make_temp_dir().await;
        for cat in ["zzz", "aaa", "mmm"] {
            let cat_dir = dir.join("shell").join(cat);
            fs::create_dir_all(&cat_dir).await.unwrap();
            fs::write(cat_dir.join("s.sh"), b"#!/bin/bash\n")
                .await
                .unwrap();
        }

        let cats = external_shell_runtime(&dir)
            .await
            .shell_categories(None)
            .unwrap();
        let names: Vec<&str> = cats.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, vec!["aaa", "mmm", "zzz"]);

        fs::remove_dir_all(&dir).await.unwrap();
    }

    // Legacy recursive source discovery through the same metadata entry point.

    #[tokio::test]
    async fn external_shell_sources_finds_sh_files_recursively() {
        let dir = make_temp_dir().await;
        let cat_dir = dir.join("shell/myplugin");
        fs::create_dir_all(&cat_dir).await.unwrap();
        fs::write(cat_dir.join("a.sh"), b"#!/bin/bash\n")
            .await
            .unwrap();
        fs::write(cat_dir.join("b.sh"), b"#!/bin/bash\n")
            .await
            .unwrap();
        fs::write(cat_dir.join("readme.txt"), b"ignore me\n")
            .await
            .unwrap();

        fs::create_dir_all(cat_dir.join("nested")).await.unwrap();
        fs::write(cat_dir.join("nested/c.sh"), b"#!/bin/sh\n")
            .await
            .unwrap();
        let categories = external_shell_runtime(&dir)
            .await
            .shell_categories(Some("myplugin"))
            .unwrap();
        let scripts = &categories[0].files;

        let names: Vec<_> = scripts
            .iter()
            .map(|file| file.source_rel.file_name().unwrap().to_str().unwrap())
            .collect();
        assert_eq!(names, ["a.sh", "b.sh", "c.sh"]);
        assert!(
            !names.contains(&"readme.txt"),
            "non-script should be excluded"
        );
        assert!(
            scripts
                .iter()
                .any(|file| file.source_rel == Path::new("nested/c.sh"))
        );

        fs::remove_dir_all(&dir).await.unwrap();
    }

    #[tokio::test]
    async fn external_shell_metadata_preserves_declared_sources_and_platform_selection() {
        use shine_core::runtime::{CoreRuntime, LinkRuntime, RealHost, RuntimePlatform, ShellType};
        let dir = make_temp_dir().await;
        let category = dir.join("shell/declared");
        fs::create_dir_all(&category).await.unwrap();
        fs::write(category.join("shine.toml"), "[[files]]\nsource = 'native.sh'\ntarget = 'native'\nplatforms = ['unix']\n[[files]]\nsource = 'native.ps1'\ntarget = 'native'\nplatforms = ['windows']\n[[files]]\nsource = 'run.ts'\nruntime = 'bun'\n").await.unwrap();
        for (name, bytes) in [
            ("native.sh", "# Unix description\necho native\n"),
            ("native.ps1", "# Windows description\nWrite-Output native\n"),
            ("run.ts", "// Bun description\nconsole.log('run');\n"),
            ("unlisted.sh", "echo unlisted\n"),
        ] {
            fs::write(category.join(name), bytes).await.unwrap();
        }
        let captured = external_shell_runtime(&dir).await;
        for platform in RuntimePlatform::ALL {
            let mut context = captured.context().clone();
            context.platform = platform;
            context.shell = if platform == RuntimePlatform::Windows {
                ShellType::PowerShell
            } else {
                ShellType::Zsh
            };
            let runtime = CoreRuntime::new(RealHost, context, captured.presets().clone());
            let categories = runtime.shell_categories(Some("declared")).unwrap();
            assert!(categories[0].uses_metadata);
            let files = &categories[0].files;
            assert_eq!(files.len(), 2);
            assert_eq!(files[0].command_name, "native");
            let windows = platform == RuntimePlatform::Windows;
            assert_eq!(
                files[0].source_rel,
                Path::new(if windows { "native.ps1" } else { "native.sh" })
            );
            assert_eq!(
                files[0].description,
                [if windows {
                    "Windows description"
                } else {
                    "Unix description"
                }]
            );
            assert_eq!(files[1].command_name, "run");
            assert_eq!(files[1].runtime, LinkRuntime::Bun);
            assert_eq!(files[1].description, ["Bun description"]);
        }
        fs::remove_dir_all(dir).await.unwrap();
    }

    // --- extract_all (presets export) tests ---

    #[tokio::test]
    async fn extract_all_creates_files_in_target_dir() {
        let dir = make_temp_dir().await;
        let report = PresetAssetReader::new(None)
            .extract_all(&dir, false)
            .await
            .unwrap();

        assert!(
            !report.created.is_empty(),
            "should create at least one file"
        );
        assert!(report.skipped.is_empty());
        assert!(report.overwritten.is_empty());

        for path in &report.created {
            assert!(path.exists(), "{path:?} should exist after export");
            let content = fs::read(path).await.unwrap();
            assert!(!content.is_empty(), "{path:?} should not be empty");
        }

        let mut legacy_paths = Vec::new();
        for (os, ext) in [("ubuntu", "sh"), ("macos", "sh"), ("windows", "ps1")] {
            let category = dir.join("sys").join(os);
            let metadata = fs::read_to_string(category.join("shine.toml"))
                .await
                .unwrap();
            let manifest = shine_core::runtime::parse_sys_manifest(&metadata).unwrap();
            for phase in ["pre", "post"] {
                assert!(
                    category
                        .join(format!("profile/base.{phase}.{ext}"))
                        .is_file()
                );
                let legacy = category.join(format!("profile.{phase}.{ext}"));
                assert!(
                    !legacy.exists(),
                    "unexpected legacy template: {}",
                    legacy.display()
                );
                legacy_paths.push(legacy);
            }
            for integration in manifest.items.iter().flat_map(|item| &item.shell) {
                if let Some(fragment) = &integration.fragment {
                    assert!(category.join(fragment).is_file(), "missing {os}/{fragment}");
                }
            }
        }

        // Export updates bundled assets, but must not prune an older user's files.
        for legacy in &legacy_paths {
            fs::write(legacy, b"user-owned legacy profile\n")
                .await
                .unwrap();
        }
        PresetAssetReader::new(None)
            .extract_all(&dir, true)
            .await
            .unwrap();
        for legacy in &legacy_paths {
            assert_eq!(
                fs::read(legacy).await.unwrap(),
                b"user-owned legacy profile\n"
            );
        }

        fs::remove_dir_all(&dir).await.unwrap();
    }

    #[tokio::test]
    async fn export_resolves_case_aliases_on_the_destination_and_keeps_regular_node_modules() {
        let root = make_temp_dir().await;
        let overlay = root.join("overlay");
        fs::create_dir_all(overlay.join("p/node_modules"))
            .await
            .unwrap();
        fs::write(overlay.join("p/node_modules/ignored"), b"dependency")
            .await
            .unwrap();
        fs::write(overlay.join("node_modules"), b"ordinary file")
            .await
            .unwrap();
        fs::write(overlay.join("ENV.toml"), b"override")
            .await
            .unwrap();
        let out = root.join("out");
        fs::create_dir(&out).await.unwrap();
        fs::write(out.join("probe"), b"").await.unwrap();
        let aliases = out.join("PROBE").exists();
        let reader = PresetAssetReader::new(Some(&overlay));
        for overwrite in [false, true] {
            let report = reader.extract_all(&out, overwrite).await.unwrap();
            assert_eq!(fs::read(out.join("ENV.toml")).await.unwrap(), b"override");
            let lower = fs::read(out.join("env.toml")).await.unwrap();
            if aliases {
                assert_eq!(lower, b"override");
            } else {
                assert_eq!(lower, read_embedded_asset_bytes("env.toml").unwrap());
            }
            let written = if overwrite {
                report.overwritten
            } else {
                report.created
            };
            assert!(written.contains(&out.join("ENV.toml")));
            assert_eq!(written.contains(&out.join("env.toml")), !aliases);
            assert_eq!(
                fs::read(out.join("node_modules")).await.unwrap(),
                b"ordinary file"
            );
            assert!(!out.join("p/node_modules/ignored").exists());
        }
        fs::remove_dir_all(root).await.unwrap();
    }

    #[tokio::test]
    async fn export_preserves_dots_inside_path_components() {
        let root = make_temp_dir().await;
        let overlay = root.join("overlay");
        let output = root.join("out");
        let key = "notes..old/v1..2.txt";
        fs::create_dir_all(overlay.join("notes..old"))
            .await
            .unwrap();
        fs::write(overlay.join(key), b"dotted asset").await.unwrap();
        let report = PresetAssetReader::new(Some(&overlay))
            .extract_all(&output, false)
            .await
            .unwrap();
        assert!(report.created.contains(&output.join(key)));
        assert_eq!(fs::read(output.join(key)).await.unwrap(), b"dotted asset");
        fs::remove_dir_all(root).await.unwrap();
    }

    #[tokio::test]
    async fn export_rejects_a_file_used_as_a_directory_before_writing_assets() {
        let root = make_temp_dir().await;
        for name in ["env.toml", "ENV.TOML"] {
            let overlay = root.join("overlay");
            let out = root.join("out");
            fs::create_dir_all(overlay.join(name)).await.unwrap();
            fs::write(overlay.join(name).join("setting"), b"overlay")
                .await
                .unwrap();
            fs::create_dir(&out).await.unwrap();
            fs::write(out.join("probe"), b"existing").await.unwrap();
            let aliases = name == "env.toml" || out.join("PROBE").exists();
            let result = PresetAssetReader::new(Some(&overlay))
                .extract_all(&out, true)
                .await;
            if aliases {
                assert!(result.err().unwrap().to_string().contains("file and"));
                assert_eq!(std::fs::read_dir(&out).unwrap().count(), 1);
            } else {
                result.unwrap();
                assert!(out.join("env.toml").is_file());
                assert_eq!(
                    fs::read(out.join(name).join("setting")).await.unwrap(),
                    b"overlay"
                );
            }
            assert_eq!(fs::read(out.join("probe")).await.unwrap(), b"existing");
            fs::remove_dir_all(overlay).await.unwrap();
            fs::remove_dir_all(out).await.unwrap();
        }
        fs::remove_dir_all(root).await.unwrap();
    }

    #[tokio::test]
    async fn competing_overlay_spellings_leave_existing_output_untouched() {
        let dir = make_temp_dir().await;
        let out = dir.join("out");
        fs::create_dir(&out).await.unwrap();
        // Model a source that supports both spellings even when the host volume does not.
        for (first, second) in [("example", "EXAMPLE"), ("café", "cafe\u{301}")] {
            fs::write(out.join(first), b"existing").await.unwrap();
            let aliases = out.join(second).exists();
            let overrides = BTreeSet::from([format!("new/{first}"), format!("new/{second}")]);
            let plan = destinations::select(&dir, &out, vec![], &overrides, true).await;
            if aliases {
                assert!(plan.unwrap_err().to_string().contains("same destination"));
            } else {
                assert_eq!(plan.unwrap(), overrides);
            }
            assert_eq!(fs::read(out.join(first)).await.unwrap(), b"existing");
            assert!(!out.join("new").exists());
            assert_eq!(std::fs::read_dir(&out).unwrap().count(), 1);
            #[cfg(unix)]
            if aliases && unsafe { libc::geteuid() } != 0 {
                use std::os::unix::fs::PermissionsExt;
                let existing = BTreeSet::from([first.to_string(), second.to_string()]);
                fs::set_permissions(&out, std::fs::Permissions::from_mode(0o555))
                    .await
                    .unwrap();
                let plan = destinations::select(&dir, &out, vec![], &existing, false).await;
                fs::set_permissions(&out, std::fs::Permissions::from_mode(0o755))
                    .await
                    .unwrap();
                assert!(
                    plan.is_err(),
                    "read-only skip must still reject competing overlays"
                );
            }
            fs::remove_file(out.join(first)).await.unwrap();
        }
        fs::remove_dir_all(dir).await.unwrap();
    }

    #[tokio::test]
    async fn reexport_preserves_modified_file_until_forced() {
        let dir = make_temp_dir().await;
        let reader = PresetAssetReader::new(None);
        let key = "shell/proxy/set_proxy.sh";
        let path = dir.join(key);
        let first = reader.extract_all(&dir, false).await.unwrap();
        assert!(first.created.contains(&path));
        let original = read_embedded_asset_bytes(key).unwrap();
        let marker = b"user edit";
        assert_ne!(original, marker);
        fs::write(&path, marker).await.unwrap();

        let skipped = reader.extract_all(&dir, false).await.unwrap();
        assert!(skipped.skipped.contains(&path));
        assert_eq!(fs::read(&path).await.unwrap(), marker);

        let forced = reader.extract_all(&dir, true).await.unwrap();
        assert!(forced.overwritten.contains(&path));
        assert_eq!(fs::read(&path).await.unwrap(), original);
        fs::remove_dir_all(dir).await.unwrap();
    }
}
