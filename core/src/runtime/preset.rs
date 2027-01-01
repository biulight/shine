use std::collections::{BTreeMap, BTreeSet};
use std::ops::Bound::{Included, Unbounded};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use crate::plan::{SnapshotDigestError, SnapshotDigestV1};

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum PresetSourceKind {
    Embedded,
    External,
    Overlay,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PresetFileOrigin {
    pub source_kind: PresetSourceKind,
    pub physical_path: Option<PathBuf>,
    pub category_root: Option<PathBuf>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PresetFile {
    pub bytes: Vec<u8>,
    pub origin: PresetFileOrigin,
    /// Captured executable intent only; never retain setuid/setgid or source ownership.
    pub executable: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PresetValidationIssue {
    pub code: &'static str,
    pub path: String,
    pub message: String,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct PresetValidationReport {
    pub valid: bool,
    pub categories: Vec<String>,
    pub issues: Vec<PresetValidationIssue>,
}

#[derive(Clone, Debug)]
pub struct PresetSnapshot(Arc<SnapshotData>);

#[derive(Debug)]
struct SnapshotData {
    source_kind: PresetSourceKind,
    effective: BTreeMap<String, Arc<PresetFile>>,
    base: BTreeMap<String, Arc<PresetFile>>,
    overlay: BTreeMap<String, Arc<PresetFile>>,
    byte_map: OnceLock<BTreeMap<String, Vec<u8>>>,
    digest: OnceLock<Result<SnapshotDigestV1, SnapshotDigestError>>,
    lifecycle_digest: OnceLock<Result<SnapshotDigestV1, SnapshotDigestError>>,
    shell_code_digests: Mutex<BTreeMap<String, SnapshotDigestV1>>,
    #[cfg(test)]
    shell_digest_builds: std::sync::atomic::AtomicUsize,
}

impl PartialEq for PresetSnapshot {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
            || (self.0.source_kind == other.0.source_kind
                && self.0.base == other.0.base
                && self.0.overlay == other.0.overlay)
    }
}

impl Eq for PresetSnapshot {}

impl PresetSnapshot {
    pub fn builder(source_kind: PresetSourceKind) -> PresetSnapshotBuilder {
        PresetSnapshotBuilder {
            source_kind,
            base_root: None,
            overlay_root: None,
            base: BTreeMap::new(),
            overlay: BTreeMap::new(),
        }
    }

    /// Edit the effective file in its original layer. Removing an override reveals the base file.
    pub(super) fn with_file_edits<'a>(
        &self,
        edits: impl IntoIterator<Item = (&'a str, Option<&'a [u8]>)>,
    ) -> anyhow::Result<Self> {
        let mut builder = Self::builder(self.source_kind());
        builder.base = self.0.base.clone();
        builder.overlay = self.0.overlay.clone();
        for (path, replacement) in edits {
            let layer = if self.is_overlay(path) {
                &mut builder.overlay
            } else {
                &mut builder.base
            };
            let original = layer
                .get_mut(path)
                .ok_or_else(|| anyhow::anyhow!("missing snapshot member {path:?}"))?;
            match replacement {
                Some(bytes) => {
                    *original = Arc::new(PresetFile {
                        bytes: bytes.to_vec(),
                        executable: original.executable,
                        origin: original.origin.clone(),
                    });
                }
                None => {
                    layer.remove(path);
                }
            }
        }
        Ok(builder.build())
    }

    pub fn source_kind(&self) -> PresetSourceKind {
        self.0.source_kind
    }

    /// Materialized compatibility view. Prefer `iter_files` or `paths` for traversal.
    pub fn files(&self) -> &BTreeMap<String, Vec<u8>> {
        self.0.byte_map.get_or_init(|| {
            self.iter_files()
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect()
        })
    }

    pub fn contains_category(&self, kind: &str, category: &str) -> bool {
        self.files_with_prefix(&format!("{kind}/{category}/"))
            .next()
            .is_some()
    }

    pub fn paths(&self) -> impl Iterator<Item = &String> {
        self.0.effective.keys()
    }

    pub fn iter_files(&self) -> impl Iterator<Item = (&String, &Vec<u8>)> {
        self.effective_files()
            .map(|(path, file)| (path, &file.bytes))
    }

    pub(super) fn effective_files(&self) -> impl Iterator<Item = (&String, &PresetFile)> {
        self.0
            .effective
            .iter()
            .map(|(path, file)| (path, file.as_ref()))
    }

    pub(super) fn files_with_prefix(
        &self,
        prefix: &str,
    ) -> impl Iterator<Item = (&str, &PresetFile)> {
        self.0
            .effective
            .range::<str, _>((Included(prefix), Unbounded))
            .take_while(move |(path, _)| path.starts_with(prefix))
            .map(|(path, file)| (path.as_str(), file.as_ref()))
    }

    pub fn get(&self, path: &str) -> Option<&[u8]> {
        self.file(path).map(|file| file.bytes.as_slice())
    }

    pub fn file(&self, path: &str) -> Option<&PresetFile> {
        self.0.effective.get(path).map(Arc::as_ref)
    }

    pub fn origin(&self, path: &str) -> Option<&PresetFileOrigin> {
        self.file(path).map(|file| &file.origin)
    }

    pub fn is_overlay(&self, path: &str) -> bool {
        self.0.overlay.contains_key(path)
    }

    pub fn base_bytes(&self, path: &str) -> Option<&[u8]> {
        self.0.base.get(path).map(|file| file.bytes.as_slice())
    }

    /// Iterate the base then the overlay, in logical-path order within each layer.
    pub fn source_files(&self) -> impl Iterator<Item = (&String, &PresetFile)> {
        self.0
            .base
            .iter()
            .chain(&self.0.overlay)
            .map(|(path, file)| (path, file.as_ref()))
    }

    /// Bind the effective logical preset tree and trust layer without binding
    /// its machine-local checkout path.
    pub fn digest_v1(&self) -> Result<SnapshotDigestV1, SnapshotDigestError> {
        self.0
            .digest
            .get_or_init(|| self.digest_matching(|_| true))
            .clone()
    }

    /// Bind all effective category members, including undeclared helpers.
    /// A checkout may also contain projects or the runtime itself. Their
    /// files outside category trees have separate configuration/state checks.
    pub fn lifecycle_digest_v1(&self) -> Result<SnapshotDigestV1, SnapshotDigestError> {
        self.0
            .lifecycle_digest
            .get_or_init(|| self.digest_matching(|path| logical_category(path).is_some()))
            .clone()
    }

    fn digest_matching(
        &self,
        include: impl Fn(&str) -> bool,
    ) -> Result<SnapshotDigestV1, SnapshotDigestError> {
        let mut builder = SnapshotDigestV1::builder("preset");
        builder.add_observation("source-kind", source_kind_name(self.source_kind()))?;
        for (path, file) in &self.0.effective {
            if include(path) {
                add_file_observation(&mut builder, path, file)?;
            }
        }
        Ok(builder.finish())
    }

    /// Bind selected logical code inputs and their effective trust layers.
    /// Physical checkout locations are intentionally excluded.
    pub fn code_digest_v1<'a>(
        &self,
        paths: impl IntoIterator<Item = &'a str>,
    ) -> Result<SnapshotDigestV1, SnapshotDigestError> {
        let mut paths = paths.into_iter().collect::<Vec<_>>();
        paths.sort_unstable();
        paths.dedup();
        self.sorted_code_digest(&paths)
    }

    /// Category paths already have the effective map's unique logical order.
    pub(super) fn sorted_code_digest(
        &self,
        paths: &[&str],
    ) -> Result<SnapshotDigestV1, SnapshotDigestError> {
        debug_assert!(paths.windows(2).all(|w| w[0] < w[1]));
        // Only complete Shell categories share a digest. Subsets and mixed selections
        // must bind exactly the caller's paths, even after a full review.
        let category = self.complete_shell_category(paths);
        if let Some(category) = category
            && let Some(digest) = self
                .0
                .shell_code_digests
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .get(category)
        {
            return Ok(*digest);
        }
        let mut builder = SnapshotDigestV1::builder("external-code");
        for &path in paths {
            if let Some(file) = self.file(path) {
                add_file_observation(&mut builder, path, file)?;
            }
        }
        let digest = builder.finish();
        if let Some(category) = category {
            #[cfg(test)]
            self.0
                .shell_digest_builds
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            self.0
                .shell_code_digests
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(category.to_owned(), digest);
        }
        Ok(digest)
    }

    #[cfg(test)]
    pub(super) fn shell_digest_builds(&self) -> usize {
        self.0
            .shell_digest_builds
            .load(std::sync::atomic::Ordering::Relaxed)
    }

    fn complete_shell_category<'a>(&self, paths: &[&'a str]) -> Option<&'a str> {
        let ("shell", category) = logical_category(paths.first()?)? else {
            return None;
        };
        self.files_with_prefix(&format!("shell/{category}/"))
            .map(|(path, _)| path)
            .eq(paths.iter().copied())
            .then_some(category)
    }

    /// Validate the complete effective tree before any consumer turns keys back into paths.
    pub(super) fn check_tree_paths(&self) -> anyhow::Result<()> {
        self.check_tree_paths_with_ancestors(&BTreeSet::new())
    }

    pub(super) fn check_tree_paths_with_ancestors(
        &self,
        ancestors: &BTreeSet<String>,
    ) -> anyhow::Result<()> {
        self.paths()
            .try_for_each(|key| self.check_member_path(key, ancestors))
    }

    fn check_member_path(&self, key: &str, ancestors: &BTreeSet<String>) -> anyhow::Result<()> {
        anyhow::ensure!(
            super::is_relative_preset_path(key),
            "invalid preset path {key:?}"
        );
        for (end, _) in key.match_indices('/') {
            anyhow::ensure!(
                self.file(&key[..end]).is_none() && !ancestors.contains(&key[..end]),
                "preset file {:?} is also a directory in {key:?}",
                &key[..end]
            );
        }
        Ok(())
    }

    pub fn validate(&self) -> PresetValidationReport {
        let mut categories = BTreeSet::new();
        let mut issues = Vec::new();
        for path in self.paths() {
            let Some((kind, category)) = logical_category(path) else {
                issues.push(PresetValidationIssue {
                    code: "invalid_preset_path",
                    path: path.clone(),
                    message: "expected <app|shell|sys>/<category>/<file>".to_string(),
                });
                continue;
            };
            if let Err(error) = self.check_member_path(path, &BTreeSet::new()) {
                issues.push(PresetValidationIssue {
                    code: "invalid_preset_path",
                    path: path.clone(),
                    message: error.to_string(),
                });
                continue;
            }
            categories.insert(format!("{kind}/{category}"));
        }
        PresetValidationReport {
            valid: !categories.is_empty() && issues.is_empty(),
            categories: categories.into_iter().collect(),
            issues,
        }
    }
}

pub struct PresetSnapshotBuilder {
    source_kind: PresetSourceKind,
    base_root: Option<PathBuf>,
    overlay_root: Option<PathBuf>,
    base: BTreeMap<String, Arc<PresetFile>>,
    overlay: BTreeMap<String, Arc<PresetFile>>,
}

impl PresetSnapshotBuilder {
    pub fn file(self, path: impl Into<String>, bytes: Vec<u8>) -> Self {
        self.file_with_executable(path, bytes, false)
    }

    pub fn file_with_executable(
        mut self,
        path: impl Into<String>,
        bytes: Vec<u8>,
        executable: bool,
    ) -> Self {
        let path = normalize_logical_path(path.into());
        let physical_path = self.base_root.as_ref().map(|root| root.join(&path));
        let category_root = self
            .base_root
            .as_deref()
            .and_then(|root| category_root(root, &path));
        self.base.insert(
            path,
            Arc::new(PresetFile {
                bytes,
                executable,
                origin: PresetFileOrigin {
                    source_kind: self.source_kind,
                    physical_path,
                    category_root,
                },
            }),
        );
        self
    }

    pub fn base_root(mut self, root: impl Into<PathBuf>) -> Self {
        self.base_root = Some(root.into());
        self
    }

    pub fn overlay_root(mut self, root: impl Into<PathBuf>) -> Self {
        self.overlay_root = Some(root.into());
        self
    }

    pub fn overlay_file(self, path: impl Into<String>, bytes: Vec<u8>) -> Self {
        self.overlay_file_with_executable(path, bytes, false)
    }

    pub fn overlay_file_with_executable(
        mut self,
        path: impl Into<String>,
        bytes: Vec<u8>,
        executable: bool,
    ) -> Self {
        let path = normalize_logical_path(path.into());
        let physical_path = self.overlay_root.as_ref().map(|root| root.join(&path));
        let category_root = self
            .overlay_root
            .as_deref()
            .and_then(|root| category_root(root, &path));
        self.overlay.insert(
            path,
            Arc::new(PresetFile {
                bytes,
                executable,
                origin: PresetFileOrigin {
                    source_kind: PresetSourceKind::Overlay,
                    physical_path,
                    category_root,
                },
            }),
        );
        self
    }

    /// Files observed on a host have native names. Keep that provenance even when
    /// two spellings normalize to the same portable lookup key.
    pub(super) fn capture_file(
        &mut self,
        layer: PresetSourceKind,
        root: &Path,
        physical: &Path,
        bytes: Vec<u8>,
        executable: bool,
    ) -> anyhow::Result<()> {
        let relative = physical.strip_prefix(root)?;
        let key = normalize_logical_path(super::path_text::preset_path(relative));
        let files = if layer == PresetSourceKind::Overlay {
            &mut self.overlay
        } else {
            &mut self.base
        };
        if let Some(previous) = files.get(&key) {
            let previous = previous
                .origin
                .physical_path
                .as_deref()
                .unwrap_or(Path::new(&key));
            anyhow::bail!(
                "preset paths {previous:?} and {physical:?} resolve to the same logical path {key:?}"
            );
        }
        let origin = PresetFileOrigin {
            source_kind: layer,
            physical_path: Some(physical.to_owned()),
            category_root: category_root(root, &key)
                .filter(|category| physical.starts_with(category)),
        };
        files.insert(
            key,
            Arc::new(PresetFile {
                bytes,
                executable,
                origin,
            }),
        );
        Ok(())
    }

    pub fn build(self) -> PresetSnapshot {
        let mut effective = self.base.clone();
        effective.extend(
            self.overlay
                .iter()
                .map(|(path, file)| (path.clone(), Arc::clone(file))),
        );
        PresetSnapshot(Arc::new(SnapshotData {
            source_kind: self.source_kind,
            effective,
            base: self.base,
            overlay: self.overlay,
            byte_map: OnceLock::new(),
            digest: OnceLock::new(),
            lifecycle_digest: OnceLock::new(),
            shell_code_digests: Mutex::default(),
            #[cfg(test)]
            shell_digest_builds: Default::default(),
        }))
    }
}

fn normalize_logical_path(path: String) -> String {
    path.replace('\\', "/")
}

fn source_kind_name(source_kind: PresetSourceKind) -> &'static [u8] {
    match source_kind {
        PresetSourceKind::Embedded => b"embedded",
        PresetSourceKind::External => b"external",
        PresetSourceKind::Overlay => b"overlay",
    }
}

fn add_file_observation(
    builder: &mut crate::plan::SnapshotDigestBuilderV1,
    path: &str,
    file: &PresetFile,
) -> Result<(), SnapshotDigestError> {
    let mut framed = Vec::with_capacity(file.bytes.len() + 32);
    append_digest_frame(&mut framed, source_kind_name(file.origin.source_kind));
    append_digest_frame(&mut framed, &file.bytes);
    if file.executable {
        append_digest_frame(&mut framed, b"executable");
    }
    builder.add_observation(format!("file:{path}"), framed)?;
    Ok(())
}

fn append_digest_frame(output: &mut Vec<u8>, bytes: &[u8]) {
    output.extend_from_slice(&(bytes.len() as u64).to_be_bytes());
    output.extend_from_slice(bytes);
}

pub(super) fn logical_category(path: &str) -> Option<(&str, &str)> {
    let (kind, rest) = path.split_once('/')?;
    let (category, _) = rest.split_once('/')?;
    matches!(kind, "app" | "shell" | "sys").then_some((kind, category))
}

pub(super) fn category_root(root: &Path, logical_path: &str) -> Option<PathBuf> {
    let mut components = logical_path.split('/');
    let kind = components.next()?;
    let category = components.next()?;
    matches!(kind, "app" | "shell" | "sys").then(|| root.join(kind).join(category))
}

#[cfg(test)]
mod tests {
    use super::*;

    use PresetSourceKind::{Embedded, External};

    fn snapshot_digest(builder: PresetSnapshotBuilder) -> SnapshotDigestV1 {
        builder.build().digest_v1().unwrap()
    }

    #[test]
    fn lifecycle_digest_binds_category_members_by_role_instead_of_basename() {
        let snapshot = |path: &str, executable| {
            PresetSnapshot::builder(External)
                .file_with_executable(path, b"same".to_vec(), executable)
                .build()
        };
        let empty = PresetSnapshot::builder(External).build();
        for path in [
            "shine.config.toml",
            "project/shine.env.toml",
            ".state/app-manifest.toml",
            "shell/profile.sh",
        ] {
            let other = snapshot(path, false);
            assert_ne!(empty.digest_v1(), other.digest_v1());
            assert_eq!(empty.lifecycle_digest_v1(), other.lifecycle_digest_v1());
        }
        for path in [
            "app/demo/shine.env.toml",
            "shell/demo/app-lifecycle.lock",
            "sys/test/app-manifest.toml",
        ] {
            let category = snapshot(path, false);
            assert_eq!(category.digest_v1(), category.lifecycle_digest_v1());
            assert_ne!(
                category.lifecycle_digest_v1(),
                snapshot(path, true).lifecycle_digest_v1()
            );
            let overlay = PresetSnapshot::builder(External)
                .overlay_file(path, b"same".to_vec())
                .build();
            assert_ne!(
                category.lifecycle_digest_v1(),
                overlay.lifecycle_digest_v1()
            );
        }
    }

    #[test]
    fn digests_bind_effective_executable_intent() {
        let path = "app/demo/helper";
        let snapshot = |executable| {
            PresetSnapshot::builder(External)
                .file_with_executable(path, b"helper".to_vec(), executable)
                .build()
        };
        let plain = snapshot(false);
        let executable = snapshot(true);
        assert_ne!(plain.digest_v1().unwrap(), executable.digest_v1().unwrap());
        assert_ne!(
            plain.code_digest_v1([path]).unwrap(),
            executable.code_digest_v1([path]).unwrap()
        );
        let overlay_digests = |base_executable| {
            let snapshot = PresetSnapshot::builder(External)
                .file_with_executable(path, b"shadowed".to_vec(), base_executable)
                .overlay_file_with_executable(path, b"helper".to_vec(), true)
                .build();
            (
                snapshot.digest_v1().unwrap(),
                snapshot.code_digest_v1([path]).unwrap(),
            )
        };
        assert_eq!(overlay_digests(false), overlay_digests(true));
        assert_eq!(
            overlay_digests(false).0.as_hex(),
            "9f9069ebae057d3fc7e0db32bbf9ce1971db190fa6c1e8ffb412a8cc533e888b"
        );
    }

    #[test]
    fn snapshot_tree_checks_portable_components_and_cross_layer_ancestors() {
        for suffix in ["", ".", "..", "D:folder", "/empty", "nested/../item"] {
            let snapshot = PresetSnapshot::builder(External)
                .file(format!("shell/demo/{suffix}"), vec![])
                .build();
            assert!(snapshot.check_tree_paths().is_err(), "{suffix:?}");
        }
        let snapshot = PresetSnapshot::builder(External)
            .file("shell/demo/settings", vec![])
            .overlay_file("shell/demo/settings/common", vec![])
            .build();
        assert!(snapshot.check_tree_paths().is_err());
        assert!(
            PresetSnapshot::builder(External)
                .file("shell/demo/v1..2/config", vec![])
                .build()
                .check_tree_paths()
                .is_ok()
        );
    }

    #[test]
    fn editing_an_overlay_preserves_its_origin_and_removal_reveals_the_base() {
        let key = "app/demo/shine.toml";
        let snapshot = PresetSnapshot::builder(External)
            .base_root("/base")
            .file(key, b"base".to_vec())
            .overlay_root("/overlay")
            .overlay_file_with_executable(key, b"overlay".to_vec(), true)
            .build();
        let candidate = snapshot
            .with_file_edits([(key, Some(b"replacement".as_slice()))])
            .unwrap();
        let file = candidate.file(key).unwrap();
        assert_eq!(file.bytes, b"replacement");
        assert_eq!(candidate.origin(key), snapshot.origin(key));
        assert!(file.executable);
        let revealed = candidate.with_file_edits([(key, None)]).unwrap();
        let base = revealed.file(key).unwrap();
        assert_eq!(base.bytes, b"base");
        assert_eq!(base.origin.source_kind, External);
        assert!(!base.executable);
        assert_eq!(snapshot.get(key).unwrap(), b"overlay");
    }

    #[test]
    fn immutable_snapshot_rejects_paths_outside_known_kinds() {
        let snapshot = PresetSnapshot::builder(External)
            .file("../secret", Vec::new())
            .build();
        let report = snapshot.validate();
        assert!(!report.valid);
        assert_eq!(report.issues[0].code, "invalid_preset_path");
    }

    #[test]
    fn digest_binds_effective_content_and_layer_but_not_physical_root() {
        let config = "app/demo/config.toml";
        let files = |root: &str, metadata: &[u8], content: &[u8]| {
            PresetSnapshot::builder(External)
                .base_root(root)
                .file("app/demo/shine.toml", metadata.to_vec())
                .file(config, content.to_vec())
        };
        let root = "first-root";
        let original = |root| snapshot_digest(files(root, b"metadata", b"content"));
        let first = original(root);
        assert_eq!(first, original("other-root"));
        assert_ne!(first, snapshot_digest(files(root, b"changed", b"content")));

        let overlay = files(root, b"metadata", b"base").overlay_file(config, b"content".to_vec());
        assert_ne!(first, snapshot_digest(overlay));
    }

    #[test]
    fn code_digest_binds_selected_content_and_effective_layer() {
        let paths = ["app/demo/shine.toml", "app/demo/run.sh"];
        let digest = |source| {
            PresetSnapshot::builder(source)
                .file(paths[0], b"metadata".to_vec())
                .file(paths[1], b"echo ok".to_vec())
                .build()
                .code_digest_v1(paths)
                .unwrap()
        };
        assert_ne!(digest(Embedded), digest(External));
    }

    #[test]
    fn shell_code_digest_keeps_exact_selections_and_captures_separate() {
        let command = "shell/demo/run";
        let helper = "shell/demo/lib/helper";
        let other = "shell/demo-extra/run";
        let later = "shell/demo0/run";
        let snapshot = PresetSnapshot::builder(External)
            .file(command, b"run".to_vec())
            .file(helper, b"same".to_vec())
            .overlay_file(helper, b"same".to_vec())
            .file(other, b"run".to_vec())
            .file(later, b"run".to_vec())
            .build();
        let subset = snapshot.code_digest_v1([command]).unwrap();
        let full = snapshot.code_digest_v1([command, helper]).unwrap();
        assert_ne!(subset, full);
        assert_eq!(snapshot.code_digest_v1([command]).unwrap(), subset);
        assert_ne!(
            snapshot.code_digest_v1([command, helper, other]).unwrap(),
            full
        );
        assert_ne!(snapshot.code_digest_v1([other]).unwrap(), full);
        assert_eq!(
            snapshot
                .clone()
                .code_digest_v1([helper, command, helper])
                .unwrap(),
            full
        );

        // The two neighbors sort on opposite sides of the demo/ range.
        let edited = snapshot
            .with_file_edits([(later, Some(b"changed".as_slice()))])
            .unwrap();
        let paths = edited
            .files_with_prefix("shell/demo/")
            .map(|(path, _)| path);
        assert_eq!(edited.code_digest_v1(paths).unwrap(), full);

        // Revealing identical base bytes still changes the trusted source layer.
        for edit in [None, Some(b"changed".as_slice())] {
            let edited = snapshot.with_file_edits([(helper, edit)]).unwrap();
            assert_ne!(edited.code_digest_v1([command, helper]).unwrap(), full);
        }
    }

    #[test]
    fn digest_binds_logical_path_without_host_path_parsing() {
        let file = |path: &str| PresetSnapshot::builder(Embedded).file(path, b"content".to_vec());
        let first = snapshot_digest(file("app/demo/config.toml"));
        assert_ne!(first, snapshot_digest(file("app/demo/renamed.toml")));
    }
}
