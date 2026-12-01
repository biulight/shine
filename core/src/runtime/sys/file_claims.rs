//! File ownership is shared across managed Sys items, including transaction paths.
use super::*;
use crate::runtime::FileSystemObservationHost;

// Resolve the parent, not the final entry: a rename acts on the directory entry.
// Absent directories can still be reserved by a receipt or by another selected item.
async fn claim_key(host: &impl FileSystemObservationHost, path: &Path) -> Result<PathBuf> {
    for parent in path.ancestors().skip(1) {
        match host.canonicalize(parent).await {
            Ok(directory) => {
                return Ok(crate::install::manifest::claim_key(
                    &directory.join(path.strip_prefix(parent)?),
                ));
            }
            Err(error) if error.is_not_found() => continue,
            Err(error) => return Err(error.into_anyhow("resolving managed Sys file claim")),
        }
    }
    Ok(crate::install::manifest::claim_key(path))
}

#[derive(Default)]
pub(in crate::runtime) struct SysFileClaims {
    owners: BTreeMap<PathBuf, (String, String)>,
    conflicts: BTreeSet<(String, String)>,
}

impl SystemReceipt {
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
    ) -> Result<Self> {
        let mut claims = Self::default();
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
        if let Some(SystemReceipt::ManagedFile(file)) = &entry.receipt {
            self.add(
                host,
                &entry.os_id,
                &entry.item_id,
                &file.destination,
                file.backup.as_deref(),
            )
            .await?;
        } else if let Some(receipt @ SystemReceipt::SplitDns(dns)) = &entry.receipt
            && receipt.claims_files()
        {
            self.add_path(host, &entry.os_id, &entry.item_id, Path::new(&dns.resource))
                .await?;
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
        let rollback = crate::action::managed_file_rollback_path(dest);
        for path in [Some(dest), Some(rollback.as_path()), backup]
            .into_iter()
            .flatten()
        {
            self.add_path(host, os_id, item_id, path).await?;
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
        let other = self.owners.entry(key).or_insert_with(|| owner.clone());
        if other != &owner {
            self.conflicts.insert(other.clone());
            self.conflicts.insert(owner);
        }
        Ok(())
    }

    pub(in crate::runtime) fn conflicts(&self, os_id: &str, item: &str) -> bool {
        self.conflicts
            .contains(&(os_id.to_owned(), item.to_owned()))
    }
}

impl<H: FileSystemObservationHost> CoreRuntime<H> {
    pub(in crate::runtime) async fn sys_file_claims<'a>(
        &self,
        os_id: &str,
        manifest: &SysRunManifest,
        proposed: impl Iterator<Item = &'a SysItem>,
    ) -> Result<SysFileClaims> {
        let mut claims = SysFileClaims::recorded(self.host(), manifest).await?;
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
