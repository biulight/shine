//! Selection keeps missing-preset receipts distinct from current executable metadata.
use super::*;
pub(super) enum ManagedSysSelection {
    Current(Vec<SysItem>),
    ReceiptOnly(Box<ReceiptOnlySelection>),
}
pub(super) struct ReceiptOnlySelection {
    pub entry: SysRunEntry,
    pub receipt: SystemReceipt,
}
impl<H: FileSystemHost + PrivilegedFileSystemHost + SplitDnsHost> CoreRuntime<H> {
    pub(super) async fn select_managed_sys(
        &self,
        request: &SysManagedRequest,
        manifest: &SysRunManifest,
    ) -> Result<ManagedSysSelection> {
        let loaded = self.load_sys_preset(&request.os_id).await;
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
        if selected.is_empty()
            && request.action == SysManagedAction::Remove
            && let Some(target) = &request.target
            && let Some(entry) = manifest
                .entries
                .iter()
                .find(|entry| entry.os_id == request.os_id && entry.item_id == *target)
                .cloned()
            && let Some(receipt) = entry.receipt.clone()
        {
            return Ok(ManagedSysSelection::ReceiptOnly(Box::new(
                ReceiptOnlySelection { entry, receipt },
            )));
        }
        if let Some(target) = &request.target
            && selected.is_empty()
        {
            bail!("unknown sys item `{target}`");
        }
        Ok(ManagedSysSelection::Current(selected))
    }
}
