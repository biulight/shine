//! Deterministic, policy-gated Preset bundle construction.

use super::validation::{
    CategoryPath, PresetSourceScope, load_preset_source_scope, validate_preset_source_scope,
};
use super::{PresetTreeHost, SysInstall, SysManifest};
use crate::digest::sha256_hex as sha256;
use crate::permission::{PermissionDeclarationV1, PermissionPathBaseV1};
use crate::plan::FilesystemAccessV1;
use flate2::{Compression, GzBuilder};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

pub const PRESET_BUNDLE_SCHEMA_VERSION: u32 = 3;

#[derive(Clone, Debug, Eq, JsonSchema, PartialEq, Serialize)]
pub struct PresetPackReportV3 {
    pub schema_version: u32,
    pub valid: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
    pub files: usize,
    pub unrestricted_opaque_code: bool,
    pub unisolated_code: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub author_capability_source: Option<String>,
    pub archive_bytes: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bundle_sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub diagnostics: Vec<String>,
}

pub struct PresetPackArtifactV3 {
    pub report: PresetPackReportV3,
    pub bytes: Vec<u8>,
}

#[derive(JsonSchema, Serialize)]
pub(crate) struct BundleManifestV3 {
    schema_version: u32,
    target: String,
    unrestricted_opaque_code: bool,
    unisolated_code: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    author_capability_source: Option<String>,
    files: Vec<BundleFileV1>,
}

#[derive(JsonSchema, Serialize)]
pub(crate) struct BundleFileV1 {
    path: String,
    sha256: String,
    mode: u32,
}

pub async fn pack_preset_path(
    source_host: &impl PresetTreeHost,
    cwd: &Path,
    path: &Path,
) -> PresetPackArtifactV3 {
    pack_preset_path_with_root(source_host, cwd, path).await.0
}

/// Return the captured category root alongside the artifact for local output checks.
/// The path is independent of the portable report and archive.
pub async fn pack_preset_path_with_root(
    source_host: &impl PresetTreeHost,
    cwd: &Path,
    path: &Path,
) -> (PresetPackArtifactV3, Option<PathBuf>) {
    let Ok(scope) = load_preset_source_scope(source_host, cwd, path).await else {
        return (invalid(None, "invalid_input"), None);
    };
    let category = match scope.categories.as_slice() {
        [category]
            if scope.canonical == category.root
                || scope.canonical == category.root.join("shine.toml") =>
        {
            category.clone()
        }
        _ => return (invalid(None, "single_category_required"), None),
    };
    (pack_category(scope, &category).await, Some(category.root))
}

async fn pack_category(
    mut scope: PresetSourceScope,
    category: &CategoryPath,
) -> PresetPackArtifactV3 {
    let validation = validate_preset_source_scope(&scope).await;
    let target = format!("{}/{}", category.kind, category.name);
    if !validation.valid {
        return invalid(Some(target), "preset_validation_failed");
    }
    if scope
        .dependency_entries
        .iter()
        .any(|p| p.starts_with(&category.root))
    {
        return invalid(Some(target), "node_modules_forbidden");
    }
    if scope.links.iter().any(|p| p.starts_with(&category.root)) {
        return invalid(Some(target), "symlink_forbidden");
    }
    let prefix = format!("{target}/");
    let fixture = format!("{prefix}{}", super::PRESET_TEST_FIXTURE_FILE);
    if scope.snapshot.get(&fixture).is_some() {
        let Ok(snapshot) = scope.snapshot.with_file_edits([(fixture.as_str(), None)]) else {
            return invalid(Some(target), "preset_validation_failed");
        };
        scope.snapshot = snapshot;
        if !validate_preset_source_scope(&scope).await.valid {
            return invalid(Some(target), "preset_validation_failed");
        }
    }
    let manifest_bytes = scope
        .snapshot
        .get(&format!("{prefix}shine.toml"))
        .unwrap_or_default();
    let declared = declared_executable_paths(category.kind, manifest_bytes);
    let mut files = Vec::new();
    let mut diagnostics = BTreeSet::new();
    for (logical, file) in scope.snapshot.effective_files() {
        let bytes = &file.bytes;
        let Some(relative) = logical.strip_prefix(&prefix) else {
            continue;
        };
        if private_material(bytes) {
            diagnostics.insert("private_absolute_path".to_string());
        }
        if plaintext_secret_candidate(relative, bytes) {
            diagnostics.insert("plaintext_secret_candidate".to_string());
        }
        let mode = if file.executable { 0o755 } else { 0o644 };
        if relative != "shine.toml"
            && (mode == 0o755 || bytes.starts_with(b"#!"))
            && !declared.contains(relative)
        {
            diagnostics.insert("undeclared_executable_code".to_string());
        }
        files.push((relative.to_string(), bytes.clone(), mode));
    }
    if !diagnostics.is_empty() {
        return PresetPackArtifactV3 {
            report: PresetPackReportV3 {
                schema_version: PRESET_BUNDLE_SCHEMA_VERSION,
                valid: false,
                target: Some(target),
                files: 0,
                unrestricted_opaque_code: false,
                unisolated_code: false,
                author_capability_source: None,
                archive_bytes: 0,
                bundle_sha256: None,
                diagnostics: diagnostics.into_iter().collect(),
            },
            bytes: Vec::new(),
        };
    }
    files.sort_by(|left, right| left.0.cmp(&right.0));
    let unrestricted_opaque_code = declares_unrestricted_opaque_code(category.kind, manifest_bytes);
    let unisolated_code = has_unisolated_code(
        category.kind,
        manifest_bytes,
        files.iter().map(|(path, _, _)| Path::new(path)),
    );
    let author_capability_source = has_author_capabilities(category.kind, manifest_bytes)
        .then(|| "preset-metadata".to_string());
    let manifest = BundleManifestV3 {
        schema_version: PRESET_BUNDLE_SCHEMA_VERSION,
        target: target.clone(),
        unrestricted_opaque_code,
        unisolated_code,
        author_capability_source: author_capability_source.clone(),
        files: files
            .iter()
            .map(|(path, bytes, mode)| BundleFileV1 {
                path: path.clone(),
                sha256: sha256(bytes),
                mode: *mode,
            })
            .collect(),
    };
    let manifest_json = serde_json::to_vec_pretty(&manifest).expect("serializing bundle manifest");
    let Ok(bytes) = archive(&target, &manifest_json, &files) else {
        return invalid(Some(target), "bundle_encoding_failed");
    };
    PresetPackArtifactV3 {
        report: PresetPackReportV3 {
            schema_version: PRESET_BUNDLE_SCHEMA_VERSION,
            valid: true,
            target: Some(target),
            files: files.len(),
            unrestricted_opaque_code,
            unisolated_code,
            author_capability_source,
            archive_bytes: bytes.len(),
            bundle_sha256: Some(sha256(&bytes)),
            diagnostics: Vec::new(),
        },
        bytes,
    }
}

#[derive(Deserialize)]
struct PackAppManifest {
    artifact: Option<PackArtifact>,
    post_install: Option<PackHookSpec>,
    post_upgrade: Option<PackHookSpec>,
    #[serde(default)]
    files: Vec<PackAppFile>,
    permissions: Option<PermissionDeclarationV1>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum PackHookSpec {
    Single(PackHook),
    Multiple(Vec<PackHook>),
}

#[derive(Deserialize)]
struct PackHook {
    script: Option<String>,
}

#[derive(Deserialize)]
struct PackArtifact {
    script: String,
    teardown: Option<String>,
}

#[derive(Deserialize)]
struct PackAppFile {
    source: String,
    generator: Option<PackGenerator>,
}

#[derive(Deserialize)]
struct PackGenerator {
    script: String,
    fallback: Option<Box<PackGenerator>>,
}

#[derive(Deserialize)]
struct PackShellManifest {
    permission_defaults: Option<PermissionDeclarationV1>,
    files: Option<Vec<PackShellFile>>,
}

#[derive(Deserialize)]
struct PackShellFile {
    source: String,
    permissions: Option<PermissionDeclarationV1>,
}

fn declared_executable_paths(kind: &str, bytes: &[u8]) -> BTreeSet<String> {
    let mut paths = BTreeSet::new();
    match kind {
        "app" => {
            let Ok(manifest) = toml::from_slice::<PackAppManifest>(bytes) else {
                return paths;
            };
            if let Some(artifact) = manifest.artifact {
                insert_path(&mut paths, artifact.script);
                if let Some(teardown) = artifact.teardown {
                    insert_path(&mut paths, teardown);
                }
            }
            collect_hook_paths(&mut paths, manifest.post_install);
            collect_hook_paths(&mut paths, manifest.post_upgrade);
            for file in manifest.files {
                insert_path(&mut paths, file.source);
                if let Some(generator) = file.generator {
                    insert_path(&mut paths, generator.script);
                    if let Some(fallback) = generator.fallback {
                        insert_path(&mut paths, fallback.script);
                    }
                }
            }
            collect_permission_executables(&mut paths, manifest.permissions.as_ref());
        }
        "shell" => {
            let Ok(manifest) = toml::from_slice::<PackShellManifest>(bytes) else {
                return paths;
            };
            collect_permission_executables(&mut paths, manifest.permission_defaults.as_ref());
            for file in manifest.files.into_iter().flatten() {
                if let Ok(source) = super::path_text::normalize_source_path(&file.source) {
                    paths.insert(super::path_text::preset_path(&source));
                }
                collect_permission_executables(&mut paths, file.permissions.as_ref());
            }
        }
        "sys" => {
            let Ok(manifest) = toml::from_slice::<SysManifest>(bytes) else {
                return paths;
            };
            collect_permission_executables(&mut paths, manifest.permission_defaults.as_ref());
            for item in manifest.items {
                if let Some(SysInstall::Script { path, .. }) = item.install {
                    insert_path(&mut paths, path);
                }
                if let Some(source) = item.config.get("source").and_then(toml::Value::as_str) {
                    insert_path(&mut paths, source.to_string());
                }
                for integration in item.shell {
                    if let Some(source) = integration.source {
                        insert_path(&mut paths, source);
                    }
                    if let Some(fragment) = integration.fragment {
                        insert_path(&mut paths, fragment);
                    }
                }
                collect_permission_executables(&mut paths, item.permissions.as_ref());
            }
        }
        _ => {}
    }
    paths
}

fn collect_hook_paths(paths: &mut BTreeSet<String>, hooks: Option<PackHookSpec>) {
    let hooks = match hooks {
        Some(PackHookSpec::Single(hook)) => vec![hook],
        Some(PackHookSpec::Multiple(hooks)) => hooks,
        None => Vec::new(),
    };
    for hook in hooks {
        if let Some(script) = hook.script {
            insert_path(paths, script);
        }
    }
}

fn declares_unrestricted_opaque_code(kind: &str, bytes: &[u8]) -> bool {
    match kind {
        "app" => toml::from_slice::<PackAppManifest>(bytes)
            .ok()
            .and_then(|manifest| manifest.permissions)
            .is_some_and(|permissions| permissions.opaque_code.is_some()),
        "shell" => toml::from_slice::<PackShellManifest>(bytes)
            .ok()
            .is_some_and(|manifest| {
                manifest
                    .permission_defaults
                    .as_ref()
                    .is_some_and(|permissions| permissions.opaque_code.is_some())
                    || manifest.files.iter().flatten().any(|file| {
                        file.permissions
                            .as_ref()
                            .is_some_and(|permissions| permissions.opaque_code.is_some())
                    })
            }),
        "sys" => toml::from_slice::<SysManifest>(bytes)
            .ok()
            .is_some_and(|manifest| {
                manifest
                    .permission_defaults
                    .as_ref()
                    .is_some_and(|permissions| permissions.opaque_code.is_some())
                    || manifest.items.iter().any(|item| {
                        item.permissions
                            .as_ref()
                            .is_some_and(|permissions| permissions.opaque_code.is_some())
                    })
            }),
        _ => false,
    }
}

fn has_unisolated_code<'a>(
    kind: &str,
    bytes: &[u8],
    mut paths: impl Iterator<Item = &'a Path>,
) -> bool {
    match kind {
        "app" => toml::from_slice::<PackAppManifest>(bytes)
            .ok()
            .is_some_and(|manifest| {
                manifest.artifact.is_some()
                    || manifest.post_install.is_some()
                    || manifest.post_upgrade.is_some()
                    || manifest.files.iter().any(|file| file.generator.is_some())
            }),
        "shell" => toml::from_slice::<PackShellManifest>(bytes)
            .ok()
            .is_some_and(|manifest| match manifest.files {
                Some(files) => !files.is_empty(),
                None => paths.any(super::shell::is_native_shell_script),
            }),
        "sys" => toml::from_slice::<SysManifest>(bytes)
            .ok()
            .is_some_and(|manifest| {
                manifest.items.iter().any(|item| {
                    matches!(item.install, Some(SysInstall::Script { .. }))
                        || item
                            .shell
                            .iter()
                            .any(|integration| integration.has_executable_code())
                })
            }),
        _ => false,
    }
}

fn has_author_capabilities(kind: &str, bytes: &[u8]) -> bool {
    match kind {
        "app" => toml::from_slice::<PackAppManifest>(bytes)
            .ok()
            .is_some_and(|manifest| manifest.permissions.is_some()),
        "shell" => toml::from_slice::<PackShellManifest>(bytes)
            .ok()
            .is_some_and(|manifest| {
                manifest.permission_defaults.is_some()
                    || manifest
                        .files
                        .iter()
                        .flatten()
                        .any(|file| file.permissions.is_some())
            }),
        "sys" => toml::from_slice::<SysManifest>(bytes)
            .ok()
            .is_some_and(|manifest| {
                manifest.permission_defaults.is_some()
                    || manifest.items.iter().any(|item| item.permissions.is_some())
            }),
        _ => false,
    }
}

fn collect_permission_executables(
    paths: &mut BTreeSet<String>,
    permissions: Option<&PermissionDeclarationV1>,
) {
    let Some(permissions) = permissions else {
        return;
    };
    for declaration in &permissions.filesystem {
        if declaration.base == PermissionPathBaseV1::Preset
            && declaration.access.contains(&FilesystemAccessV1::Execute)
        {
            insert_path(paths, declaration.path.clone());
        }
    }
}

fn insert_path(paths: &mut BTreeSet<String>, path: String) {
    if let Ok(relative) = super::path_text::normalize_source_path(&path) {
        paths.insert(super::path_text::preset_path(&relative).replace('\\', "/"));
    }
}

fn private_material(bytes: &[u8]) -> bool {
    let Ok(text) = std::str::from_utf8(bytes) else {
        return false;
    };
    let normalized = text.replace('\\', "/");
    normalized.contains("/Users/")
        || normalized.contains("/home/")
        || normalized.to_ascii_lowercase().contains("c:/users/")
}

fn plaintext_secret_candidate(path: &str, bytes: &[u8]) -> bool {
    let name = Path::new(path)
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    if name == ".env" || name == "id_rsa" || name == "id_ed25519" || name.ends_with(".key") {
        return true;
    }
    let Ok(text) = std::str::from_utf8(bytes) else {
        return false;
    };
    text.contains("BEGIN PRIVATE KEY")
        || text.contains("BEGIN OPENSSH PRIVATE KEY")
        || text.contains("BEGIN RSA PRIVATE KEY")
}

fn archive(
    target: &str,
    manifest: &[u8],
    files: &[(String, Vec<u8>, u32)],
) -> anyhow::Result<Vec<u8>> {
    let encoder = GzBuilder::new()
        .mtime(0)
        .operating_system(255)
        .write(Vec::new(), Compression::best());
    let mut tar = tar::Builder::new(encoder);
    append(&mut tar, "shine.bundle.json", manifest, 0o644)?;
    for (path, bytes, mode) in files {
        append(&mut tar, &format!("preset/{target}/{path}"), bytes, *mode)?;
    }
    let encoder = tar.into_inner()?;
    Ok(encoder.finish()?)
}

fn append(
    tar: &mut tar::Builder<flate2::write::GzEncoder<Vec<u8>>>,
    path: &str,
    bytes: &[u8],
    mode: u32,
) -> anyhow::Result<()> {
    let mut header = tar::Header::new_gnu();
    header.set_size(bytes.len() as u64);
    header.set_mode(mode);
    header.set_uid(0);
    header.set_gid(0);
    header.set_mtime(0);
    header.set_cksum();
    tar.append_data(&mut header, path, bytes)?;
    Ok(())
}

fn invalid(target: Option<String>, code: &str) -> PresetPackArtifactV3 {
    PresetPackArtifactV3 {
        report: PresetPackReportV3 {
            schema_version: PRESET_BUNDLE_SCHEMA_VERSION,
            valid: false,
            target,
            files: 0,
            unrestricted_opaque_code: false,
            unisolated_code: false,
            author_capability_source: None,
            archive_bytes: 0,
            bundle_sha256: None,
            diagnostics: vec![code.to_string()],
        },
        bytes: Vec::new(),
    }
}

// Compatibility aliases for internal callers compiled against the earlier report names.
pub type PresetPackReportV2 = PresetPackReportV3;
pub type PresetPackArtifactV2 = PresetPackArtifactV3;
pub type PresetPackReportV1 = PresetPackReportV3;
pub type PresetPackArtifactV1 = PresetPackArtifactV3;

#[cfg(test)]
mod tests {
    use super::super::InMemoryHost;
    use super::*;
    use std::io::Read;

    fn source(root: &str) -> InMemoryHost {
        let host = InMemoryHost::new();
        host.put_file(
            format!("{root}/app/demo/shine.toml"),
            b"description = 'Demo'\ndest = '~/.config/demo'\n[permissions]\nschema_version = 1\n[[files]]\nsource = 'config.toml'\ndescription = 'Config'\n".to_vec(),
        );
        host.put_file(
            format!("{root}/app/demo/config.toml"),
            b"enabled = true\n".to_vec(),
        );
        host.put_file(
            format!("{root}/app/demo/shine.test.toml"),
            b"author-only fixture\n".to_vec(),
        );
        host
    }

    async fn pack_demo(host: &InMemoryHost, root: &str) -> PresetPackArtifactV3 {
        pack_preset_path(host, Path::new(root), Path::new("app/demo")).await
    }

    #[tokio::test]
    async fn declared_shell_source_must_exist_even_when_filtered_from_planning() {
        let host = InMemoryHost::new();
        let cwd = Path::new("/repo");
        let category = Path::new("shell/demo");
        host.put_file(
            cwd.join(category).join("shine.toml"),
            b"[[files]]\nsource='./report.ps1'\nplatforms=['macos']\n".to_vec(),
        );
        let report = crate::runtime::validate_preset_path(&host, cwd, category).await;
        assert!(!report.valid);
        let diagnostic = &report.categories[0].diagnostics[0];
        assert_eq!(diagnostic.code, "missing_reference");
        assert!(diagnostic.message.contains("report.ps1"));
        let pack = pack_preset_path(&host, cwd, category).await;
        assert_eq!(pack.report.diagnostics, ["preset_validation_failed"]);
        assert!(pack.bytes.is_empty());

        host.put_file(cwd.join(category).join("report.ps1"), Vec::new());
        assert!(pack_preset_path(&host, cwd, category).await.report.valid);
    }

    #[tokio::test]
    async fn shell_bundle_marks_declared_and_auto_discovered_commands() {
        for (source, metadata, expected) in [
            ("hello.sh", "", true),
            ("hello.ps1", "", true),
            ("hello.sh", "files = []", false),
            ("hello.sh", "[[files]]\nsource = 'hello.sh'", true),
            ("notes.txt", "", false),
        ] {
            let host = InMemoryHost::new();
            host.put_file("/repo/shell/demo/shine.toml", metadata.as_bytes().to_vec());
            host.put_file(format!("/repo/shell/demo/{source}"), b"# demo\n".to_vec());
            let pack = pack_preset_path(&host, Path::new("/repo"), Path::new("shell/demo")).await;
            assert!(pack.report.valid, "{:?}", pack.report.diagnostics);
            assert_eq!(pack.report.unisolated_code, expected, "{source} {metadata}");

            let decoder = flate2::read::GzDecoder::new(pack.bytes.as_slice());
            let mut archive = tar::Archive::new(decoder);
            let first = archive.entries().unwrap().next().unwrap().unwrap();
            assert_eq!(first.path().unwrap(), Path::new("shine.bundle.json"));
            let manifest: serde_json::Value = serde_json::from_reader(first).unwrap();
            assert_eq!(manifest["unisolated_code"], expected, "{source} {metadata}");
        }
    }

    #[tokio::test]
    async fn bundle_matches_declared_shell_source_with_current_directory_components() {
        let host = InMemoryHost::new();
        let cwd = Path::new("/repo");
        let category = Path::new("shell/demo");
        host.put_file(
            cwd.join(category).join("shine.toml"),
            b"[[files]]\nsource='./tools/./report.sh'\n".to_vec(),
        );
        host.put_file(
            cwd.join(category).join("tools/report.sh"),
            b"#!/bin/sh\n".to_vec(),
        );
        let pack = pack_preset_path(&host, cwd, category).await;
        assert!(pack.report.valid, "{:?}", pack.report.diagnostics);
        host.put_file(
            cwd.join(category).join("report.sh"),
            b"#!/bin/sh\n".to_vec(),
        );
        let pack = pack_preset_path(&host, cwd, category).await;
        assert_eq!(pack.report.diagnostics, ["undeclared_executable_code"]);
    }

    #[tokio::test]
    async fn bundle_is_independent_of_checkout_root() {
        let left = pack_demo(&source("/one"), "/one").await;
        let checkout = source("/two");
        checkout.put_file("/two/app/demo/.Git/hooks/pre-commit", b"#!/bin/sh".to_vec());
        checkout.put_file("/two/app/demo/sub/.git", b"gitdir: elsewhere".to_vec());
        let right = pack_demo(&checkout, "/two").await;
        assert!(left.report.valid);
        assert_eq!(left.bytes, right.bytes);
        assert_eq!(left.report.bundle_sha256, right.report.bundle_sha256);
        let decoder = flate2::read::GzDecoder::new(left.bytes.as_slice());
        let mut archive = tar::Archive::new(decoder);
        let paths = archive
            .entries()
            .unwrap()
            .map(|entry| entry.unwrap().path().unwrap().to_string_lossy().to_string())
            .collect::<Vec<_>>();
        assert!(!paths.iter().any(|path| path.ends_with("shine.test.toml")));
    }

    #[tokio::test]
    async fn bundle_manifest_exposes_unrestricted_opaque_code() {
        let host = source("/repo");
        host.put_file(
            "/repo/app/demo/shine.toml",
            b"description = 'Demo'\ndest = '~/.config/demo'\npost_install = { script = 'hook.sh' }\n[permissions]\nschema_version = 2\nopaque_code = 'unrestricted'\n[[files]]\nsource = 'config.toml'\ndescription = 'Config'\n"
                .to_vec(),
        );
        host.put_file("/repo/app/demo/hook.sh", b"#!/bin/sh\n".to_vec());
        let artifact = pack_demo(&host, "/repo").await;
        assert!(artifact.report.valid);
        assert!(artifact.report.unrestricted_opaque_code);
        assert!(artifact.report.unisolated_code);
        assert_eq!(
            artifact.report.author_capability_source.as_deref(),
            Some("preset-metadata")
        );

        let decoder = flate2::read::GzDecoder::new(artifact.bytes.as_slice());
        let mut archive = tar::Archive::new(decoder);
        let mut first = archive.entries().unwrap().next().unwrap().unwrap();
        assert_eq!(first.path().unwrap(), Path::new("shine.bundle.json"));
        let mut manifest = String::new();
        first.read_to_string(&mut manifest).unwrap();
        assert!(manifest.contains("\"schema_version\": 3"));
        assert!(manifest.contains("\"unrestricted_opaque_code\": true"));
        assert!(manifest.contains("\"unisolated_code\": true"));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn bundle_uses_captured_mode_for_normalized_names() {
        let host = source("/repo");
        host.put_file_with_mode(r"/repo/app/demo/tools\helper", b"fixture".to_vec(), 0o755);
        let artifact = pack_demo(&host, "/repo").await;
        assert_eq!(artifact.report.diagnostics, ["undeclared_executable_code"]);
    }

    #[tokio::test]
    async fn bundle_rejects_ignored_dependency_trees() {
        let host = source("/repo");
        host.put_file(
            "/repo/app/demo/node_modules/pkg/index.js",
            b"code\n".to_vec(),
        );
        let artifact = pack_demo(&host, "/repo").await;
        assert!(!artifact.report.valid);
        assert_eq!(artifact.report.diagnostics, vec!["node_modules_forbidden"]);
    }

    #[tokio::test]
    async fn bundle_rejects_secret_candidates_and_undeclared_executables() {
        let host = source("/repo");
        host.put_file("/repo/app/demo/private.key", b"secret\n".to_vec());
        host.put_file("/repo/app/demo/helper.sh", b"#!/bin/sh\n".to_vec());
        let artifact = pack_demo(&host, "/repo").await;
        assert!(!artifact.report.valid);
        assert_eq!(
            artifact.report.diagnostics,
            vec!["plaintext_secret_candidate", "undeclared_executable_code"]
        );
    }

    #[tokio::test]
    async fn executable_declaration_requires_a_typed_source_field() {
        for (description, source_file, file_description, declared) in [
            ("tools/helper.sh", "config.toml", "Config", false),
            ("Demo", "tools/helper.sh", "Helper", true),
            ("Demo", "tools/./helper.sh", "Helper", true),
        ] {
            let host = source("/repo");
            let metadata = format!(
                "description = '{description}'\ndest = '~/.config/demo'\n[permissions]\nschema_version = 1\n[[files]]\nsource = '{source_file}'\ndescription = '{file_description}'\n"
            );
            host.put_file("/repo/app/demo/shine.toml", metadata.into_bytes());
            host.put_file("/repo/app/demo/tools/helper.sh", b"#!/bin/sh\n".to_vec());
            let report = pack_demo(&host, "/repo").await.report;
            assert_eq!(report.valid, declared, "{report:?}");
            if !declared {
                assert_eq!(report.diagnostics, ["undeclared_executable_code"]);
            }
        }
    }
}
