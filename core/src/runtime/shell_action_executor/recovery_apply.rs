//! Shell transaction recovery apply phase.
use super::*;
mod resources;

enum Cleanup {
    None,
    Committed,
    Restored,
}

struct RecoveryState<'a> {
    cleanup: Cleanup,
    manifest: &'a mut ShellManifest,
    journal: &'a mut ShellOperationJournalV1,
    restored_shared_receipts: &'a BTreeSet<String>,
}

impl<H: FileSystemHost + PrivilegedFileSystemHost> CoreRuntime<H> {
    pub async fn recover_shell_operation_approved(
        &self,
        approval: &PlanApprovalV1,
    ) -> Result<ShellRecoveryReportV1> {
        let _file_guard = self.acquire_reviewed_operation(approval).await?;
        let _lifecycle_guard = self.acquire_shell_lifecycle_operation().await?;
        self.verify_configuration().await?;
        approval.validate(&self.plan_shell_operation_recovery().await?)?;
        let _guard = self.io().acquire_privileged_operation().await?;
        self.verify_configuration().await?;
        let (mut journal, bytes) =
            load_shell_operation_journal(self.host(), &self.context().shine_dir)
                .await?
                .context("no interrupted Shell operation is available for recovery")?;
        let snapshot = self
            .plan_shell_operation_recovery_from_journal(&journal, &bytes)
            .await?;
        approval.validate(&snapshot.plan)?;
        let mut manifest = snapshot
            .into_verified_manifest(
                self.host(),
                &self.context().shine_dir.join(SHELL_OPERATION_JOURNAL_FILE),
                &bytes,
                &self
                    .context()
                    .shine_dir
                    .join(crate::runtime::SHELL_MANIFEST_FILE),
            )
            .await?;
        let mut rolled_back_actions = Vec::new();
        let mut summary = crate::runtime::RecoverySummary::default();
        let mut restored_shared_receipts = BTreeSet::new();
        for action in &journal.action_ir.actions {
            match ShellAction::from_kind(&action.kind)? {
                ShellAction::RemoveShellRenderedFile { receipts, .. }
                | ShellAction::RemoveShellCache { receipts, .. }
                | ShellAction::RemoveShellSnapshot { receipts, .. } => {
                    if journal.receipt_committed.contains(&action.action_id) {
                        if !shell_removal_receipts_match_missing(&manifest, receipts) {
                            bail!(
                                "Shell rendered-file removal receipts changed after recovery approval"
                            );
                        }
                    } else if shell_removal_receipts_match_previous(&manifest, receipts) {
                    } else if shell_removal_receipts_match_missing(&manifest, receipts) {
                        restore_shell_removed_receipts(&mut manifest, receipts)?;
                        restored_shared_receipts.insert(action.action_id.clone());
                    } else {
                        bail!(
                            "Shell rendered-file removal receipts changed after recovery approval"
                        );
                    }
                }
                ShellAction::ReconcileShellProfile {
                    receipt_transitions,
                    receipt_removals,
                    legacy_targets,
                    ..
                } => {
                    if journal.receipt_committed.contains(&action.action_id) {
                        if !shell_profile_receipts_match_desired(
                            &manifest,
                            receipt_transitions,
                            receipt_removals,
                            legacy_targets,
                        ) {
                            bail!("Shell profile receipts changed after recovery approval");
                        }
                    } else if shell_profile_receipts_match_previous(
                        &manifest,
                        receipt_transitions,
                        receipt_removals,
                        legacy_targets,
                    ) {
                    } else if shell_profile_receipts_match_desired(
                        &manifest,
                        receipt_transitions,
                        receipt_removals,
                        legacy_targets,
                    ) {
                        restore_shell_previous_receipts(&mut manifest, receipt_transitions)?;
                        restore_shell_removed_receipts(&mut manifest, receipt_removals)?;
                        restored_shared_receipts.insert(action.action_id.clone());
                    } else {
                        bail!("Shell profile receipts changed after recovery approval");
                    }
                }
                ShellAction::CreateShellLauncher { .. }
                | ShellAction::UpdateShellLauncher { .. }
                | ShellAction::RemoveShellLauncher { .. }
                | ShellAction::RemoveLegacyShellLauncher { .. } => {}
                ShellAction::ReplaceShellSnapshot { receipts, .. }
                | ShellAction::ReplaceShellCache { receipts, .. }
                | ShellAction::ReplaceShellRenderedFile { receipts, .. } => {
                    if journal.receipt_committed.contains(&action.action_id) {
                        if !shell_receipts_match_desired(&manifest, receipts) {
                            bail!("Shell shared-resource receipts changed after recovery approval");
                        }
                    } else if shell_receipts_match_previous(&manifest, receipts) {
                    } else if shell_receipts_match_desired(&manifest, receipts) {
                        restore_shell_previous_receipts(&mut manifest, receipts)?;
                        restored_shared_receipts.insert(action.action_id.clone());
                    } else {
                        bail!("Shell shared-resource receipts changed after recovery approval");
                    }
                }
            }
        }
        if !restored_shared_receipts.is_empty() {
            manifest.save(&self.io(), &self.context().shine_dir).await?;
        }
        for index in (0..journal.action_ir.actions.len()).rev() {
            let action = &journal.action_ir.actions[index].clone();
            self.validate_shell_action_paths(&action.kind).await?;
            let mut recovery = RecoveryState {
                cleanup: Cleanup::None,
                manifest: &mut manifest,
                journal: &mut journal,
                restored_shared_receipts: &restored_shared_receipts,
            };
            let rolled_back = match ShellAction::from_kind(&action.kind)? {
                ShellAction::CreateShellLauncher { .. } => {
                    self.recover_create_shell_launcher(action, &mut recovery)
                        .await?
                }
                ShellAction::UpdateShellLauncher { .. } => {
                    self.recover_update_shell_launcher(action, &mut recovery)
                        .await?
                }
                ShellAction::RemoveShellLauncher { .. } => {
                    self.recover_remove_shell_launcher(action, &mut recovery)
                        .await?
                }
                ShellAction::RemoveLegacyShellLauncher { .. } => {
                    self.recover_remove_legacy_shell_launcher(action, &mut recovery)
                        .await?
                }
                ShellAction::ReplaceShellSnapshot { .. } => {
                    self.recover_replace_shell_snapshot(action, &mut recovery)
                        .await?
                }
                ShellAction::ReplaceShellCache { .. } => {
                    self.recover_replace_shell_cache(action, &mut recovery)
                        .await?
                }
                ShellAction::RemoveShellCache { .. } => {
                    self.recover_remove_shell_cache(action, &mut recovery)
                        .await?
                }
                ShellAction::RemoveShellSnapshot { .. } => {
                    self.recover_remove_shell_snapshot(action, &mut recovery)
                        .await?
                }
                ShellAction::ReconcileShellProfile { .. } => {
                    self.recover_reconcile_shell_profile(action, &mut recovery)
                        .await?
                }
                ShellAction::ReplaceShellRenderedFile { .. } => {
                    self.recover_replace_shell_rendered_file(action, &mut recovery)
                        .await?
                }
                ShellAction::RemoveShellRenderedFile { .. } => {
                    self.recover_remove_shell_rendered_file(action, &mut recovery)
                        .await?
                }
            };
            summary.rolled_back += usize::from(rolled_back);
            match recovery.cleanup {
                Cleanup::Committed => summary.committed_cleanup += 1,
                Cleanup::Restored => summary.restored_cleanup = true,
                Cleanup::None if !rolled_back => continue,
                Cleanup::None => {}
            }
            // V1 counts any changed action once, including cleanup after commit.
            rolled_back_actions.push(action.action_id.clone());
        }
        remove_shell_operation_journal(&self.io(), &self.context().shine_dir).await?;
        Ok(ShellRecoveryReportV1 {
            operation_id: journal.action_ir.operation_id,
            rolled_back_actions,
            summary,
        })
    }
}
