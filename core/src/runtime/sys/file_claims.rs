//! File ownership is shared across managed Sys items, including transaction paths.
use super::*;
use crate::runtime::FileSystemObservationHost;

use crate::runtime::file_claims::{ForeignFileClaims, claim_key, managed_paths};

#[derive(Default)]
pub(in crate::runtime) struct SysFileClaims {
    foreign: ForeignFileClaims,
    owners: BTreeMap<PathBuf, (String, String)>,
    conflicts: BTreeMap<(String, String), &'static str>,
}

impl SystemReceipt {
    pub(in crate::runtime) fn file_claim_paths(&self) -> Vec<PathBuf> {
        match self {
            Self::ManagedFile(file) => managed_paths(&file.destination, file.backup.as_deref()),
            Self::SplitDns(dns) if self.claims_files() => vec![PathBuf::from(&dns.resource)],
            _ => Vec::new(),
        }
    }

    pub(in crate::runtime) fn claims_files(&self) -> bool {
        match self {
            Self::ManagedFile(_) => true,
            Self::SplitDns(dns) => split_dns_uses_file(&dns.os_id),
            Self::Script { .. } => false,
        }
    }
}

impl SysFileClaims {
    pub(in crate::runtime) async fn recorded(
        host: &impl FileSystemObservationHost,
        manifest: &SysRunManifest,
        foreign: ForeignFileClaims,
    ) -> Result<Self> {
        let mut claims = Self {
            foreign,
            ..Self::default()
        };
        for entry in &manifest.entries {
            claims.add_receipt(host, entry).await?;
        }
        Ok(claims)
    }

    pub(in crate::runtime) async fn add_receipt(
        &mut self,
        host: &impl FileSystemObservationHost,
        entry: &SysRunEntry,
    ) -> Result<()> {
        if let Some(receipt) = &entry.receipt {
            for path in receipt.file_claim_paths() {
                self.add_path(host, &entry.os_id, &entry.item_id, &path)
                    .await?;
            }
        }
        Ok(())
    }

    async fn add_path(
        &mut self,
        host: &impl FileSystemObservationHost,
        os_id: &str,
        item_id: &str,
        path: &Path,
    ) -> Result<()> {
        let owner = (os_id.to_owned(), item_id.to_owned());
        let key = claim_key(host, path).await?;
        if let Some(code) = self
            .foreign
            .conflict_key(host, path, &key, "sys_file_ownership_conflict")
            .await?
        {
            self.conflicts.entry(owner.clone()).or_insert(code);
        }
        let other = self.owners.entry(key).or_insert_with(|| owner.clone());
        if other != &owner {
            self.conflicts
                .entry(other.clone())
                .or_insert("sys_file_ownership_conflict");
            self.conflicts
                .entry(owner)
                .or_insert("sys_file_ownership_conflict");
        }
        Ok(())
    }

    pub(in crate::runtime) fn conflict(&self, os_id: &str, item: &str) -> Option<&'static str> {
        self.conflicts
            .get(&(os_id.to_owned(), item.to_owned()))
            .copied()
    }
}

impl<H: FileSystemObservationHost> CoreRuntime<H> {
    pub(in crate::runtime) async fn sys_file_claims(
        &self,
        os_id: &str,
        manifest: &SysRunManifest,
        proposed: &[SysItem],
        available: &[SysItem],
        target: Option<&str>,
    ) -> Result<SysFileClaims> {
        let uses_files = proposed
            .iter()
            .any(|item| item.driver == SysDriverKind::SplitDns && split_dns_uses_file(os_id))
            || manifest.entries.iter().any(|entry| {
                entry.os_id == os_id
                    && target.is_none_or(|id| entry.item_id == id)
                    && entry
                        .receipt
                        .as_ref()
                        .is_some_and(SystemReceipt::claims_files)
            });
        if !uses_files {
            return Ok(SysFileClaims::default());
        }
        let mut claims = SysFileClaims::recorded(
            self.host(),
            manifest,
            self.foreign_claims_for_managed_sys().await?,
        )
        .await?;
        // Resolve sibling declarations only where the final entry could collide.
        // Never open sibling sources or observe provider state for a targeted action.
        let siblings = if target.is_some() && !proposed.is_empty() {
            manifest.selected_managed_items(LifecycleOperation::Upgrade, os_id, None, available)?
        } else {
            Vec::new()
        };
        for item in proposed.iter().chain(
            siblings
                .into_iter()
                .filter(|i| Some(i.id.as_str()) != target),
        ) {
            let sibling = target.is_some_and(|id| id != item.id);
            let paths = match item.driver {
                SysDriverKind::SplitDns if split_dns_uses_file(os_id) => {
                    let domain = if os_id == "macos" {
                        let key = sys_config_string(&item.config, "domain_env")?;
                        let Some(value) = self
                            .context()
                            .env
                            .get(&key)
                            .and_then(|d| normalize_dns_domain(d).ok())
                        else {
                            continue;
                        };
                        value
                    } else {
                        String::new()
                    };
                    vec![PathBuf::from(split_dns_resource(os_id, &item.id, &domain)?)]
                }
                _ => continue,
            };
            for path in paths {
                if sibling {
                    let name = crate::install::manifest::claim_key(&path);
                    if !claims.owners.iter().any(|(k, (os, id))| {
                        os == os_id
                            && Some(id.as_str()) == target
                            && k.file_name() == name.file_name()
                    }) {
                        continue;
                    }
                }
                claims.add_path(self.host(), os_id, &item.id, &path).await?;
            }
        }
        Ok(claims)
    }
}
