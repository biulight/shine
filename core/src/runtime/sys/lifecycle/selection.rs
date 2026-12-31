//! Select executors separately from the enabled declarations that can conflict with them.
use super::*;
use crate::runtime::FileSystemObservationHost;

pub(in crate::runtime) struct ManagedSysSelection {
    pub items: Vec<SysItem>,
    pub removals: Vec<SysRunEntry>,
    pub claims: SysFileClaims,
}

impl<H: FileSystemObservationHost> CoreRuntime<H> {
    pub(in crate::runtime) async fn select_managed_sys(
        &self,
        operation: LifecycleOperation,
        os: &str,
        target: Option<&str>,
        manifest: &SysRunManifest,
    ) -> Result<ManagedSysSelection> {
        let mut removals = Vec::new();
        let loaded = if operation == LifecycleOperation::Uninstall {
            removals.extend(
                manifest
                    .entries
                    .iter()
                    .filter(|e| {
                        e.managed && e.os_id == os && target.is_none_or(|id| e.item_id == id)
                    })
                    .cloned(),
            );
            for entry in &removals {
                manifest.unique_entry(os, &entry.item_id)?;
                if let Some(receipt) = &entry.receipt {
                    receipt.ensure_supported()?;
                }
            }
            if let Some(id) = target
                && removals.is_empty()
            {
                bail!("unknown or unrecorded managed sys item `{id}`");
            }
            None
        } else {
            self.load_optional_sys_preset(os)?
        };
        if let (Some(id), Some(preset)) = (target, &loaded)
            && preset.manifest.removed_files.iter().any(|old| old == id)
        {
            bail!("{}", preset.removed_file_notice().unwrap());
        }
        let available = loaded
            .as_ref()
            .map(|p| p.manifest.items.as_slice())
            .unwrap_or_default();
        let items = if operation == LifecycleOperation::Uninstall {
            Vec::new()
        } else {
            manifest
                .selected_managed_items(operation, os, target, available)?
                .into_iter()
                .cloned()
                .collect()
        };
        let claims = if items.is_empty() && removals.is_empty() {
            SysFileClaims::default()
        } else {
            self.sys_file_claims(os, manifest, &items, available, target)
                .await?
        };
        Ok(ManagedSysSelection {
            items,
            removals,
            claims,
        })
    }
}
