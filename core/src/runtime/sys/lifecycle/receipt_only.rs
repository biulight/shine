//! Removal uses only the recorded resource and its privilege requirements.
use super::*;
impl<H: FileSystemHost + PrivilegedFileSystemHost + SplitDnsHost> CoreRuntime<H> {
    pub(super) async fn remove_recorded_sys(
        &self,
        request: &SysManagedRequest,
        entries: &[SysRunEntry],
        state: &mut ManagedSysState,
        ports: ManagedSysPorts<'_, impl RuntimeInteraction, impl RuntimeObserver>,
    ) -> Result<()> {
        let ManagedSysState { manifest, report } = state;
        let ManagedSysPorts {
            interaction,
            observer,
            approval,
        } = ports;
        let admin_count = entries
            .iter()
            .filter(|entry| {
                entry
                    .receipt
                    .as_ref()
                    .is_some_and(SystemReceipt::requires_admin)
            })
            .count();
        if admin_count > 0
            && !request.dry_run
            && !self.context.running_as_admin
            && !interaction.authorize_admin(admin_count).await?
        {
            for entry in entries {
                report.lifecycle.push(
                    LifecycleOutcomeV1::new(
                        format!("sys/{}", entry.item_id),
                        None::<String>,
                        LifecycleStatus::Failed,
                        [],
                    )
                    .with_diagnostic_code("sys_admin_not_authorized"),
                );
            }
            report.summary.failed = entries.len();
            return Ok(());
        }
        for entry in entries {
            let receipt = entry
                .receipt
                .as_ref()
                .context("managed Sys removal requires an installed receipt")?;
            observer.emit(RuntimeEvent::Progress {
                code: "sys_managed_item",
                target: entry.label.clone(),
            });
            let (outcome, execution) = if let Some((plan, approval)) = approval {
                match self.prepare_sys_removal_transaction(entry).await {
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
                    Ok(None) => (self.remove_system_receipt(receipt, false).await, None),
                    Err(error) => (Err(error), None),
                }
            } else {
                (
                    self.remove_system_receipt(receipt, request.dry_run).await,
                    None,
                )
            };
            self.record_managed_resource_result(
                request,
                &entry.item_id,
                &entry.label,
                outcome,
                manifest,
                report,
            )
            .await?;
            if let Some(execution) = execution {
                self.commit_sys_operation(&execution).await?;
            }
        }
        Ok(())
    }
}
