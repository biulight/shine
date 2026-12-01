//! Selection keeps missing-preset receipts distinct from current executable metadata.
use super::*;
pub(super) enum ManagedSysSelection {
    Current(Vec<SysItem>),
    Removal(Vec<SysRunEntry>),
}
impl<H: FileSystemHost + PrivilegedFileSystemHost + SplitDnsHost> CoreRuntime<H> {
    pub(super) async fn select_managed_sys(
        &self,
        request: &SysManagedRequest,
        manifest: &SysRunManifest,
    ) -> Result<ManagedSysSelection> {
        if request.action == SysManagedAction::Remove {
            let entries: Vec<_> = manifest
                .entries
                .iter()
                .filter(|entry| {
                    entry.managed
                        && entry.os_id == request.os_id
                        && request
                            .target
                            .as_ref()
                            .is_none_or(|id| *id == entry.item_id)
                })
                .cloned()
                .collect();
            if let Some(target) = &request.target
                && entries.is_empty()
            {
                bail!("unknown or unrecorded managed sys item `{target}`");
            }
            return Ok(ManagedSysSelection::Removal(entries));
        }
        let loaded = self.load_optional_sys_preset(&request.os_id)?;
        let available = loaded
            .as_ref()
            .map(|loaded| loaded.manifest.items.as_slice())
            .unwrap_or_default();
        let selected: Vec<_> = manifest
            .selected_managed_items(&request.os_id, request.target.as_deref(), available)
            .into_iter()
            .cloned()
            .collect();
        if let Some(target) = &request.target
            && available
                .iter()
                .any(|item| item.id == *target && item.mode != SysItemMode::Managed)
        {
            bail!("sys item `{target}` is not managed and cannot be reapplied");
        }
        if let Some(target) = &request.target
            && selected.is_empty()
        {
            bail!("unknown sys item `{target}`");
        }
        Ok(ManagedSysSelection::Current(selected))
    }
}
