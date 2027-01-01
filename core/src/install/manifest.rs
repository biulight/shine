use crate::runtime::{FileSystemHost, FileSystemObservationHost};
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub(crate) const MANIFEST_FILE: &str = "app-manifest.toml";
pub const APP_MANIFEST_SCHEMA_VERSION: u32 = 3;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct AppManifest {
    #[serde(default = "legacy_manifest_schema_version")]
    pub schema_version: u32,
    #[serde(default)]
    pub entries: Vec<AppEntry>,
}

fn legacy_manifest_schema_version() -> u32 {
    0
}

impl Default for AppManifest {
    fn default() -> Self {
        Self {
            schema_version: 2,
            entries: Vec::new(),
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, Eq, Default)]
#[serde(tag = "mode", rename_all = "kebab-case")]
pub enum AppInstallStrategy {
    #[default]
    Copy,
    JsonMerge {
        managed_keys: Vec<String>,
        #[serde(default, skip_serializing_if = "std::collections::BTreeSet::is_empty")]
        personal_keys: std::collections::BTreeSet<String>,
    },
}

// Key order has no effect on JSON ownership. Preserve the on-disk order
// for old receipts and journals while comparing their strategies by membership.
impl PartialEq for AppInstallStrategy {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Copy, Self::Copy) => true,
            (
                Self::JsonMerge {
                    managed_keys: left,
                    personal_keys: left_personal,
                },
                Self::JsonMerge {
                    managed_keys: right,
                    personal_keys: right_personal,
                },
            ) => {
                if left_personal != right_personal {
                    return false;
                }
                if left == right {
                    return true;
                }
                if left.len() != right.len() {
                    return false;
                }
                let mut left: Vec<_> = left.iter().collect();
                let mut right: Vec<_> = right.iter().collect();
                left.sort_unstable();
                right.sort_unstable();
                left == right
            }
            _ => false,
        }
    }
}

impl AppInstallStrategy {
    pub(crate) fn owns_json_key(&self, key: &str) -> bool {
        matches!(self, Self::JsonMerge { managed_keys, .. } if managed_keys.iter().any(|owned| owned == key))
    }

    pub(crate) fn has_only_personal_keys(&self) -> bool {
        matches!(self, Self::JsonMerge { managed_keys, personal_keys } if managed_keys.is_empty() && !personal_keys.is_empty())
    }

    pub fn is_copy(&self) -> bool {
        matches!(self, Self::Copy)
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct AppEntry {
    pub source: String,
    pub destination: PathBuf,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backup: Option<PathBuf>,
    pub content_hash: u64,
    #[serde(default, skip_serializing_if = "AppInstallStrategy::is_copy")]
    pub install_strategy: AppInstallStrategy,
    /// The installed result used a template or successful generator. A static
    /// fallback alone cannot establish generation, even when the hashes match.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub uses_env: bool,
    /// True when installing/removing this file requires elevated (sudo) permissions.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub requires_admin: bool,
}

pub(crate) fn app_source_parts(source: &str) -> Option<(&str, &str)> {
    source.strip_prefix("app/")?.split_once('/')
}

pub(crate) fn valid_receipt_segment(value: &str) -> bool {
    !value.is_empty() && !matches!(value, "." | "..") && !value.contains(['/', '\\'])
}

pub(crate) fn folded_path_key(path: &Path) -> PathBuf {
    // Match the workspace's conservative case and Unicode alias policy.
    use unicode_normalization::UnicodeNormalization;
    PathBuf::from(
        path.to_string_lossy()
            .nfd()
            .flat_map(char::to_lowercase)
            .collect::<String>(),
    )
}

/// Use a conservative key for ownership checks on platforms with case-insensitive volumes.
pub(crate) fn claim_key(path: &Path) -> PathBuf {
    if cfg!(any(windows, target_os = "macos")) {
        folded_path_key(path)
    } else {
        path.to_path_buf()
    }
}

impl AppEntry {
    pub(crate) fn inventory_category(&self) -> Option<&str> {
        let (category, resource) = app_source_parts(&self.source)?;
        (valid_receipt_segment(category) && !resource.is_empty()).then_some(category)
    }

    /// Older releases could carry a whole-file backup into a key-owned receipt.
    pub(crate) fn removal_conflict(&self) -> Option<&'static str> {
        (!self.install_strategy.is_copy() && self.backup.is_some())
            .then_some("app_json_receipt_with_backup")
    }

    pub(crate) fn claimed_paths(&self) -> impl Iterator<Item = &Path> {
        std::iter::once(self.destination.as_path()).chain(self.backup.as_deref())
    }

    pub(crate) fn in_category(&self, selected: Option<&str>) -> bool {
        selected.is_none_or(|target| {
            app_source_parts(&self.source).is_some_and(|(name, _)| name == target)
        })
    }

    pub(crate) fn matches_source(&self, source: &str) -> bool {
        self.source == source
            || matches!(
                (app_source_parts(&self.source), app_source_parts(source)),
                (Some((category, resource)), Some((other_category, other_resource)))
                    if category == other_category && Path::new(resource) == Path::new(other_resource)
            )
    }
}

pub fn hash_content(bytes: &[u8]) -> u64 {
    // FNV-1a: stable across Rust versions, unlike DefaultHasher
    const FNV_OFFSET: u64 = 14695981039346656037;
    const FNV_PRIME: u64 = 1099511628211;
    bytes.iter().fold(FNV_OFFSET, |hash, &byte| {
        (hash ^ (byte as u64)).wrapping_mul(FNV_PRIME)
    })
}

impl AppManifest {
    /// Normalize supported read-time schemas without writing or changing receipts.
    pub(crate) fn normalize_schema_version(&mut self) -> Result<()> {
        match self.schema_version {
            0 | 1 => self.schema_version = 2,
            2..=APP_MANIFEST_SCHEMA_VERSION => {}
            version => bail!(
                "app manifest schema version {version} is newer than this Shine supports ({APP_MANIFEST_SCHEMA_VERSION})"
            ),
        }
        Ok(())
    }

    pub async fn load(host: &impl FileSystemObservationHost, shine_dir: &Path) -> Result<Self> {
        let path = shine_dir.join(MANIFEST_FILE);
        let mut manifest: Self = match host.read(&path).await {
            Ok(bytes) => toml::from_slice(&bytes)?,
            Err(error) if error.is_not_found() => Self::default(),
            Err(error) => return Err(error.into_anyhow("failed to read app manifest")),
        };
        manifest.normalize_schema_version()?;
        Ok(manifest)
    }

    pub async fn save(&self, host: &impl FileSystemHost, shine_dir: &Path) -> Result<()> {
        if !(2..=APP_MANIFEST_SCHEMA_VERSION).contains(&self.schema_version) {
            bail!(
                "cannot write app manifest schema version {}; supported write versions are 2 through {APP_MANIFEST_SCHEMA_VERSION}",
                self.schema_version
            );
        }
        let bytes = self
            .to_receipt_toml()
            .context("failed to serialize app manifest")?;
        host.write_atomic(&shine_dir.join(MANIFEST_FILE), bytes.as_bytes())
            .await
            .map_err(|error| error.into_anyhow("failed to write app manifest"))
    }

    pub(crate) fn to_receipt_toml(&self) -> Result<String> {
        #[derive(Serialize)]
        struct Receipt<'a> {
            schema_version: u32,
            entries: &'a [AppEntry],
        }
        let has_personal = self.entries.iter().any(|entry| {
            matches!(&entry.install_strategy,
            AppInstallStrategy::JsonMerge { personal_keys, .. } if !personal_keys.is_empty())
        });
        Ok(toml::to_string_pretty(&Receipt {
            schema_version: if has_personal {
                APP_MANIFEST_SCHEMA_VERSION
            } else {
                2
            },
            entries: &self.entries,
        })?)
    }

    pub fn upsert(&mut self, entry: AppEntry) {
        if matches!(&entry.install_strategy, AppInstallStrategy::JsonMerge { personal_keys, .. } if !personal_keys.is_empty())
        {
            self.schema_version = APP_MANIFEST_SCHEMA_VERSION;
        }
        self.entries.retain(|existing| {
            existing.destination != entry.destination && !existing.matches_source(&entry.source)
        });
        self.entries.push(entry);
    }

    pub(crate) fn remove_by_source(&mut self, source: &str) {
        self.entries.retain(|entry| !entry.matches_source(source));
    }

    pub fn remove_by_dest(&mut self, dest: &Path) -> Option<AppEntry> {
        if let Some(pos) = self.entries.iter().position(|e| e.destination == dest) {
            Some(self.entries.remove(pos))
        } else {
            None
        }
    }

    pub(crate) fn claims_path(&self, path: &Path) -> bool {
        let key = claim_key(path);
        self.entries
            .iter()
            .flat_map(AppEntry::claimed_paths)
            .any(|p| claim_key(p) == key)
    }

    /// Distinct spellings with the same claim key cannot establish which
    /// directory entry the filesystem will mutate. Require the recorded path.
    fn has_destination_alias(&self, path: &Path) -> bool {
        if !cfg!(any(windows, target_os = "macos")) {
            return false;
        }
        let key = claim_key(path);
        self.entries
            .iter()
            .any(|entry| entry.destination != path && claim_key(&entry.destination) == key)
    }

    fn claims_backup(&self, path: &Path) -> bool {
        let key = claim_key(path);
        self.entries
            .iter()
            .filter_map(|entry| entry.backup.as_deref())
            .any(|backup| claim_key(backup) == key)
    }

    /// Older manifests may already contain a destination overlapping another receipt's backup.
    fn has_backup_conflict(&self, entry: &AppEntry) -> bool {
        entry.backup.as_ref().is_some_and(|backup| {
            let key = claim_key(backup);
            self.entries
                .iter()
                .filter(|other| !std::ptr::eq(*other, entry))
                .flat_map(AppEntry::claimed_paths)
                .any(|path| claim_key(path) == key)
        })
    }

    pub(crate) fn reserved_destination(&self, path: &Path) -> Option<&'static str> {
        if self.has_destination_alias(path) {
            Some("app_destination_occupied")
        } else if self.claims_backup(path) {
            Some("app_backup_occupied")
        } else {
            None
        }
    }

    pub(crate) fn receipt_conflict(&self, entry: &AppEntry) -> Option<&'static str> {
        if let AppInstallStrategy::JsonMerge {
            managed_keys,
            personal_keys,
        } = &entry.install_strategy
            && managed_keys.iter().any(|key| personal_keys.contains(key))
        {
            return Some("app_json_key_ownership_conflict");
        }
        self.reserved_destination(&entry.destination).or_else(|| {
            self.has_backup_conflict(entry)
                .then_some("app_backup_occupied")
        })
    }

    pub(crate) fn has_multiple_receipts(&self, dest: &Path) -> bool {
        self.entries
            .iter()
            .filter(|e| e.destination == dest)
            .nth(1)
            .is_some()
    }

    pub fn find_by_dest(&self, dest: &Path) -> Option<&AppEntry> {
        self.entries.iter().find(|e| e.destination == dest)
    }

    pub fn find_by_source(&self, source: &str) -> Option<&AppEntry> {
        // Current writes replace an entry by source, but older releases could
        // leave both sides of a relocation behind. Those manifests append the
        // newer receipt, so it must win until a later mutation rewrites the
        // manifest through `upsert` and removes the stale receipt.
        self.entries
            .iter()
            .rev()
            .find(|entry| entry.matches_source(source))
    }
}

#[cfg(test)]
pub(crate) const APP_MANIFEST_COMPATIBILITY_CASES: &[Option<&str>] = &[
    None,
    Some("entries = []\n"),
    Some("# legacy\nentries = []\n"),
    // Keep both historical spellings for readers that bind the original bytes.
    Some(
        "[[entries]]\nsource = 'app/demo/config'\ndestination = '/old/config'\ncontent_hash = 7\n[[entries]]\nsource = 'app/demo/config'\ndestination = '/new/config'\ncontent_hash = 8\n",
    ),
    Some(
        r#"[[entries]]
source = "app/demo/config"
destination = "/old/config"
content_hash = 7
[[entries]]
source = "app/demo/config"
destination = "/new/config"
content_hash = 8
"#,
    ),
    Some("schema_version = 0\n"),
    Some("schema_version = 1\n"),
    Some("schema_version = 2\n"),
    Some("schema_version = 3\n"),
    Some("schema_version = 4\n"),
    Some("schema_version = -1\n"),
    Some("["),
];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime::RealHost;
    use tokio::fs;

    async fn make_temp_dir() -> PathBuf {
        let path = std::env::temp_dir().join(format!("shine-manifest-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&path).await.unwrap();
        path
    }

    #[tokio::test]
    async fn app_manifest_direct_reader_compatibility() {
        use crate::runtime::{HostOperation, InMemoryHost};
        for &input in APP_MANIFEST_COMPATIBILITY_CASES {
            let host = InMemoryHost::new();
            let root = Path::new("/state");
            let path = root.join(MANIFEST_FILE);
            if let Some(input) = input {
                host.put_file(&path, input.as_bytes().to_vec());
            }
            let direct = AppManifest::load(&host, root).await;
            match input {
                Some("schema_version = 4\n") => assert_eq!(
                    direct.unwrap_err().to_string(),
                    "app manifest schema version 4 is newer than this Shine supports (3)"
                ),
                Some("schema_version = -1\n" | "[") => assert_eq!(
                    direct.unwrap_err().to_string(),
                    toml::from_str::<AppManifest>(input.unwrap())
                        .unwrap_err()
                        .to_string()
                ),
                _ => {
                    let manifest = direct.unwrap();
                    let parsed: AppManifest = toml::from_str(input.unwrap_or("")).unwrap();
                    assert_eq!(manifest.schema_version, parsed.schema_version.max(2));
                    assert_eq!(manifest.entries, parsed.entries);
                }
            }
            assert_eq!(host.operations(), vec![HostOperation::Read(path.clone())]);
            assert_eq!(
                host.read(&path).await.ok().as_deref(),
                input.map(str::as_bytes)
            );
        }
    }

    #[tokio::test]
    async fn app_manifest_direct_reader_preserves_io_errors() {
        let root = make_temp_dir().await;
        let path = root.join(MANIFEST_FILE);
        fs::create_dir_all(&path).await.unwrap();
        let error = AppManifest::load(&RealHost, &root).await.unwrap_err();
        assert_eq!(error.to_string(), "failed to read app manifest");
        assert!(error.downcast_ref::<std::io::Error>().is_some());
        assert!(path.is_dir());
        fs::remove_dir_all(root).await.unwrap();
    }

    fn sample_entry(dest: &str) -> AppEntry {
        AppEntry {
            source: format!(
                "app/test/{}",
                Path::new(dest).file_name().unwrap().to_string_lossy()
            ),
            destination: PathBuf::from(dest),
            backup: None,
            content_hash: 42,
            install_strategy: AppInstallStrategy::Copy,
            uses_env: false,
            requires_admin: false,
        }
    }

    #[tokio::test]
    async fn load_returns_empty_when_missing() {
        let dir = make_temp_dir().await;
        let manifest = AppManifest::load(&RealHost, &dir).await.unwrap();
        assert!(manifest.entries.is_empty());
        fs::remove_dir_all(&dir).await.unwrap();
    }

    #[tokio::test]
    async fn upserted_entries_roundtrip_through_disk() {
        let dir = make_temp_dir().await;
        let entries = [sample_entry("/tmp/foo.toml"), sample_entry("/tmp/b.toml")];
        let mut manifest = AppManifest::default();
        for (index, entry) in entries.iter().enumerate() {
            manifest.upsert(entry.clone());
            manifest.save(&RealHost, &dir).await.unwrap();
            let loaded = AppManifest::load(&RealHost, &dir).await.unwrap();
            assert_eq!(loaded.schema_version, 2);
            assert_eq!(loaded.entries, entries[..=index]);
        }
        fs::remove_dir_all(&dir).await.unwrap();
    }

    #[tokio::test]
    async fn legacy_unversioned_manifest_normalizes_and_writes_current_version() {
        let dir = make_temp_dir().await;
        fs::write(
            dir.join(MANIFEST_FILE),
            r#"[[entries]]
source = "app/test/foo.toml"
destination = "/tmp/foo.toml"
content_hash = 7
"#,
        )
        .await
        .unwrap();

        let manifest = AppManifest::load(&RealHost, &dir).await.unwrap();
        assert_eq!(manifest.schema_version, 2);
        let after_read = fs::read_to_string(dir.join(MANIFEST_FILE)).await.unwrap();
        assert!(!after_read.contains("schema_version"));
        manifest.save(&RealHost, &dir).await.unwrap();

        let written = fs::read_to_string(dir.join(MANIFEST_FILE)).await.unwrap();
        assert!(written.contains("schema_version = 2"));
        fs::remove_dir_all(&dir).await.unwrap();
    }

    #[test]
    fn upsert_updates_existing_entry_by_destination() {
        let original = sample_entry("/tmp/foo.toml");
        for source in [original.source.as_str(), "app/other/foo.toml"] {
            let mut manifest = AppManifest::default();
            manifest.upsert(original.clone());
            let updated = AppEntry {
                source: source.into(),
                content_hash: 2,
                ..original.clone()
            };
            manifest.upsert(updated.clone());
            assert_eq!(manifest.entries, [updated]);
        }
    }

    #[test]
    fn upsert_relocates_existing_entry_by_source() {
        let mut manifest = AppManifest::default();
        let old = sample_entry("/tmp/old.toml");
        let mut relocated = sample_entry("/tmp/new.toml");
        relocated.source = old.source.clone();
        manifest.upsert(old.clone());
        manifest.upsert(relocated);
        assert_eq!(manifest.entries.len(), 1);
        assert_eq!(manifest.entries[0].destination, Path::new("/tmp/new.toml"));
        assert!(manifest.find_by_source(&old.source).is_some());
    }

    #[test]
    fn find_by_source_prefers_the_latest_legacy_relocation_receipt() {
        let source = "app/clash-verge/merge.yaml".to_string();
        let old = AppEntry {
            source: source.clone(),
            destination: PathBuf::from("C:/Users/example/.config/clash-verge/merge.yaml"),
            content_hash: 1,
            ..sample_entry("merge.yaml")
        };
        let current = AppEntry {
            destination: PathBuf::from("C:/Users/example/.shine/clash-verge/merge.yaml"),
            ..old.clone()
        };
        let manifest = AppManifest {
            schema_version: 0,
            entries: vec![old, current.clone()],
        };

        assert_eq!(manifest.find_by_source(&source), Some(&current));
    }

    #[test]
    fn destination_lookup_and_removal_preserve_the_other_entry() {
        let mut manifest = AppManifest::default();
        let keep = sample_entry("/tmp/a.toml");
        let remove = sample_entry("/tmp/b.toml");
        manifest.upsert(keep.clone());
        manifest.upsert(remove.clone());

        let dest = remove.destination.as_path();
        assert_eq!(manifest.find_by_dest(dest), Some(&remove));
        assert_eq!(manifest.remove_by_dest(dest).as_ref(), Some(&remove));
        assert_eq!(manifest.find_by_dest(dest), None);
        assert_eq!(manifest.remove_by_dest(dest), None);
        assert_eq!(manifest.entries, [keep]);
    }

    #[test]
    fn install_strategy_defaults_to_copy() {
        let entry: AppEntry = toml::from_str(
            r#"
source = "app/test/foo.toml"
destination = "/tmp/foo.toml"
content_hash = 7
"#,
        )
        .unwrap();

        assert_eq!(entry.install_strategy, AppInstallStrategy::Copy);
    }

    #[test]
    fn receipt_conflicts_distinguish_aliases_and_preserve_diagnostic_priority() {
        let backed = |dest: &str, backup: &str| AppEntry {
            backup: Some(backup.into()),
            ..sample_entry(dest)
        };
        let json = AppEntry {
            install_strategy: AppInstallStrategy::JsonMerge {
                managed_keys: vec!["key".into()],
                personal_keys: ["key".into()].into(),
            },
            ..sample_entry("saved")
        };
        let backup = Some("app_backup_occupied");
        let alias = cfg!(any(windows, target_os = "macos")).then_some("app_destination_occupied");
        for (peer, expected) in [
            (sample_entry("É"), [None, None]),
            (sample_entry("e\u{301}"), [alias, alias]),
            (backed("e\u{301}", "É"), [alias.or(backup); 2]),
            (sample_entry("saved"), [backup, backup]),
            (backed("other", "saved"), [backup, backup]),
            (backed("É", "saved"), [backup, backup]),
            (backed("other", "other"), [None, backup]),
            (json, [backup, Some("app_json_key_ownership_conflict")]),
        ] {
            let manifest = AppManifest {
                entries: vec![backed("É", "saved"), peer],
                ..Default::default()
            };
            assert_eq!(
                manifest
                    .entries
                    .iter()
                    .map(|entry| manifest.receipt_conflict(entry))
                    .collect::<Vec<_>>(),
                expected,
                "{manifest:?}"
            );
        }
    }
}
