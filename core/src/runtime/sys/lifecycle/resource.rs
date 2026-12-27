//! Approved resource execution; receipt publication remains with the caller.
use super::*;
use crate::runtime::sys_action_executor::SysOperationExecutionV1;
impl<H: FileSystemHost + PrivilegedFileSystemHost + SplitDnsHost> CoreRuntime<H> {
    pub(super) async fn execute_managed_sys_resource(
        &self,
        request: &SysManagedRequest,
        item: &SysItem,
        manifest: &SysRunManifest,
        approval: Option<(&crate::plan::PlanV1, &crate::plan::PlanApprovalV1)>,
    ) -> Result<(Result<ResourceOutcome>, Option<SysOperationExecutionV1>)> {
        let previous_entry = manifest
            .entries
            .iter()
            .find(|entry| entry.os_id == request.os_id && entry.item_id == item.id);
        let previous = previous_entry.and_then(|entry| entry.receipt.as_ref());
        let (resource, execution) = if let Some((plan, approval)) = approval {
            if reviewed_step(Some(plan), &item.id)
                .is_some_and(|step| step.action == PlanActionV1::Preserve)
            {
                return Ok((
                    Err(preserved_resource(
                        previous.context("missing preserved Sys receipt")?,
                    )),
                    None,
                ));
            }
            let prepared = self
                .prepare_sys_apply_transaction(&request.os_id, item, previous_entry)
                .await;
            match prepared {
                Ok(Some(prepared)) => {
                    let execution = self
                        .execute_sys_action_approved(
                            plan,
                            approval,
                            prepared.action_ir,
                            prepared.receipt,
                            prepared.desired_content.as_deref(),
                        )
                        .await?;
                    (Ok(prepared.outcome), Some(execution))
                }
                Ok(None) => {
                    let unchanged = if item.driver == SysDriverKind::ManagedFile {
                        match previous {
                            Some(SystemReceipt::ManagedFile(file)) => {
                                Ok(file.with_desired_privilege(item.requires_admin))
                            }
                            _ => bail!("unchanged managed file requires an installed receipt"),
                        }
                    } else {
                        self.apply_system_item(&request.os_id, item, previous, request.dry_run)
                            .await
                    };
                    (unchanged, None)
                }
                Err(error) => (Err(error), None),
            }
        } else {
            let resource = self
                .apply_system_item(&request.os_id, item, previous, request.dry_run)
                .await;
            (resource, None)
        };
        Ok((resource, execution))
    }
}
