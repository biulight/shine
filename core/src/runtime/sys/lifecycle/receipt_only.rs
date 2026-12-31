//! Removal uses only the recorded resource and its privilege requirements.
use super::*;
impl<H: FileSystemHost + PrivilegedFileSystemHost + SplitDnsHost> CoreRuntime<H> {
    pub(super) async fn remove_recorded_sys(
        &self,
        request: &SysManagedRequest,
        entries: &[SysRunEntry],
        state: &mut ManagedSysState,
        ports: ManagedSysPorts<'_, impl RuntimeInteraction, impl RuntimeObserver>,
        plan: &PlanV1,
        files: &ReviewedSysFiles,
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
                    && reviewed_step(Some(plan), &entry.item_id).is_some_and(|step| {
                        step.action == PlanActionV1::Remove
                            && step.kind != Some(PlanStepKindV1::SysMissingFileReceiptRemoval)
                    })
            })
            .count();
        if admin_count > 0 && !request.dry_run && !self.context.running_as_admin {
            if !interaction.authorize_admin(admin_count).await? {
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
            // Do not adopt changes made while approval was waiting.
            self.verify_configuration().await?;
            files.recheck(self.host()).await?;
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
            let step = reviewed_step(Some(plan), &entry.item_id)
                .context("Missing reviewed removal step")?;
            let receipt_only = step.kind == Some(PlanStepKindV1::SysMissingFileReceiptRemoval);
            let _guard;
            let (outcome, execution) = if step.action == PlanActionV1::Preserve {
                (Err(preserved_resource(receipt)), None)
            } else if receipt_only || (request.dry_run && entry.legacy_file().is_some()) {
                let file = entry
                    .legacy_file()
                    .context("Expected a managed Sys file receipt")?;
                if !request.dry_run {
                    // A receipt-only approval must never remove a reappearing file.
                    receipt.ensure_supported()?;
                    _guard = self.action_io().acquire_privileged_operation().await?;
                    if file.backup.is_some()
                        || self.sys_operation_journal_bytes().await?.is_some()
                        || load_manifest_with_host(&self.host, &self.context.shine_dir).await?
                            != *manifest
                    {
                        bail!("Sys state changed; review removal again");
                    }
                    let rollback = crate::action::managed_file_rollback_path(&file.destination);
                    for path in [&file.destination, &rollback] {
                        match self.host.metadata(path).await {
                            Err(e) if e.is_not_found() => {}
                            Err(e) => {
                                return Err(e.into_anyhow("checking missing managed Sys file"));
                            }
                            Ok(_) => bail!("Managed Sys path is occupied; review removal again"),
                        }
                    }
                }
                (
                    Ok(ResourceOutcome {
                        changed: !receipt_only,
                        effects: (!receipt_only)
                            .then_some(LifecycleEffect::ResourceRemovePreviewed)
                            .into_iter()
                            .collect(),
                        detail: file.destination.display().to_string(),
                        receipt: None,
                        restart_hint: file.restart_hint.clone(),
                    }),
                    None,
                )
            } else if let Some((plan, approval)) = approval {
                match self.prepare_sys_removal_transaction(entry, files).await {
                    Ok(Some(prepared)) => {
                        let execution = self
                            .execute_sys_action_approved(
                                plan,
                                approval,
                                prepared.action_ir,
                                prepared.receipt,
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
