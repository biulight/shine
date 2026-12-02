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
            Self::SplitDns(dns) => matches!(dns.os_id.as_str(), "macos" | "ubuntu"),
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

    async fn add(
        &mut self,
        host: &impl FileSystemObservationHost,
        os_id: &str,
        item_id: &str,
        dest: &Path,
        backup: Option<&Path>,
    ) -> Result<()> {
        for path in managed_paths(dest, backup) {
            self.add_path(host, os_id, item_id, &path).await?;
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
    pub(in crate::runtime) async fn sys_file_claims<'a>(
        &self,
        os_id: &str,
        manifest: &SysRunManifest,
        proposed: impl Iterator<Item = &'a SysItem> + Clone,
        target: Option<&str>,
    ) -> Result<SysFileClaims> {
        let uses_files = proposed.clone().any(|item| {
            item.driver == SysDriverKind::ManagedFile
                || (item.driver == SysDriverKind::SplitDns && matches!(os_id, "macos" | "ubuntu"))
        }) || manifest.entries.iter().any(|entry| {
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
        for item in proposed {
            if item.driver == SysDriverKind::SplitDns
                && matches!(os_id, "macos" | "ubuntu")
                && !item.required_env.iter().any(|key| {
                    self.context()
                        .env
                        .get(key)
                        .is_none_or(|v| v.trim().is_empty())
                })
            {
                let dns = split_dns_receipt(&self.split_dns_item_request(os_id, item, true)?)?;
                claims
                    .add_path(self.host(), os_id, &item.id, Path::new(&dns.resource))
                    .await?;
            }
            if item.driver != SysDriverKind::ManagedFile {
                continue;
            }
            let destination = captured_sys_path(
                &sys_config_string(&item.config, "target")?,
                &self.context().home_dir,
            )?;
            let already_recorded = manifest.entries.iter().any(|entry| {
                entry.os_id == os_id && entry.item_id == item.id
                    && matches!(&entry.receipt, Some(SystemReceipt::ManagedFile(file)) if file.destination == destination)
            });
            let backup = if !already_recorded {
                match self.host().metadata(&destination).await {
                    Ok(_) => Some(crate::install::backup_path(&destination)),
                    Err(error) if error.is_not_found() => None,
                    Err(error) => {
                        return Err(error.into_anyhow("observing managed Sys destination"));
                    }
                }
            } else {
                None
            };
            claims
                .add(
                    self.host(),
                    os_id,
                    &item.id,
                    &destination,
                    backup.as_deref(),
                )
                .await?;
        }
        Ok(claims)
    }
}
