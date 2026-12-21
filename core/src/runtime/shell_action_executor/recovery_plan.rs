//! Observation-only recovery orchestration and resource assessments.
use super::*;
use crate::runtime::inspection::RecoverySnapshot;
use crate::runtime::shell::load_shell_manifest_receipts;
mod cache;
mod launcher;
mod profile;
mod rendered;
mod snapshot;

struct RecoveryReview<'a> {
    reviewed: &'a mut ReviewedShellResources,
    manifest: &'a ShellManifest,
    journal: &'a ShellOperationJournalV1,
    state: &'a mut crate::plan::SnapshotDigestBuilderV1,
    required: &'a mut PermissionSetV1,
    shared_receipts_to_restore: &'a BTreeSet<String>,
    projected_previous_receipt_targets: &'a BTreeSet<String>,
    shared_receipt_conflicts: &'a BTreeSet<String>,
}

impl<H: FileSystemObservationHost> CoreRuntime<H> {
    pub(super) async fn plan_shell_operation_recovery_from_journal(
        &self,
        journal: &ShellOperationJournalV1,
        journal_bytes: &[u8],
    ) -> Result<RecoverySnapshot<(ShellManifest, ReviewedShellResources)>> {
        let (original, manifest_bytes) =
            load_shell_manifest_receipts(self.host(), &self.context().shine_dir)
                .await
                .map_err(crate::runtime::inspection::manifest_diagnostic("shell"))?;
        // Overlapping actions must all see the same original receipt boundary.
        let mut manifest = std::borrow::Cow::Borrowed(&original);
        let mut shared_receipts_to_restore = BTreeSet::new();
        let mut projected_previous_receipt_targets = BTreeSet::new();
        let mut shared_receipt_conflicts = BTreeSet::new();
        for action in &journal.action_ir.actions {
            self.validate_shell_action_paths(&action.kind).await?;
            match ShellAction::from_kind(&action.kind)? {
                ShellAction::RemoveShellRenderedFile { receipts, .. }
                | ShellAction::RemoveShellCache { receipts, .. }
                | ShellAction::RemoveShellSnapshot { receipts, .. } => {
                    if journal.receipt_committed.contains(&action.action_id) {
                        if !shell_removal_receipts_match_missing(&original, receipts) {
                            shared_receipt_conflicts.insert(action.action_id.clone());
                        }
                    } else if shell_removal_receipts_match_previous(&original, receipts) {
                    } else if shell_removal_receipts_match_missing(&original, receipts) {
                        restore_shell_removed_receipts(manifest.to_mut(), receipts)?;
                        projected_previous_receipt_targets
                            .extend(receipts.iter().map(|receipt| receipt.target.clone()));
                        shared_receipts_to_restore.insert(action.action_id.clone());
                    } else {
                        shared_receipt_conflicts.insert(action.action_id.clone());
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
                            &original,
                            receipt_transitions,
                            receipt_removals,
                            legacy_targets,
                        ) {
                            shared_receipt_conflicts.insert(action.action_id.clone());
                        }
                    } else if shell_profile_receipts_match_previous(
                        &original,
                        receipt_transitions,
                        receipt_removals,
                        legacy_targets,
                    ) {
                    } else if shell_profile_receipts_match_desired(
                        &original,
                        receipt_transitions,
                        receipt_removals,
                        legacy_targets,
                    ) {
                        restore_shell_previous_receipts(manifest.to_mut(), receipt_transitions)?;
                        restore_shell_removed_receipts(manifest.to_mut(), receipt_removals)?;
                        projected_previous_receipt_targets.extend(
                            receipt_transitions
                                .iter()
                                .map(|receipt| receipt.target.clone())
                                .chain(
                                    receipt_removals
                                        .iter()
                                        .map(|receipt| receipt.target.clone()),
                                ),
                        );
                        shared_receipts_to_restore.insert(action.action_id.clone());
                    } else {
                        shared_receipt_conflicts.insert(action.action_id.clone());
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
                        if !shell_receipts_match_desired(&original, receipts) {
                            shared_receipt_conflicts.insert(action.action_id.clone());
                        }
                    } else if shell_receipts_match_previous(&original, receipts) {
                    } else if shell_receipts_match_desired(&original, receipts) {
                        restore_shell_previous_receipts(manifest.to_mut(), receipts)?;
                        projected_previous_receipt_targets
                            .extend(receipts.iter().map(|receipt| receipt.target.clone()));
                        shared_receipts_to_restore.insert(action.action_id.clone());
                    } else {
                        shared_receipt_conflicts.insert(action.action_id.clone());
                    }
                }
            }
        }
        let mut state = SnapshotDigestV1::builder("state:shell-recovery");
        state.add_observation("operation", PlanOperationV1::ShellRecovery.as_str())?;
        state.add_observation("journal", journal_bytes)?;
        state.add_observation(
            "shell-manifest",
            manifest_bytes.as_deref().unwrap_or(b"missing"),
        )?;
        let mut required = PermissionSetV1::new([PermissionV1::Filesystem {
            access: FilesystemAccessV1::Remove,
            path: review_path(
                self.context(),
                &self.context().shine_dir.join(SHELL_OPERATION_JOURNAL_FILE),
            ),
        }]);
        let mut steps = Vec::new();
        let mut reviewed = ReviewedShellResources::default();
        let mut blocked = false;
        for action in &journal.action_ir.actions {
            if self
                .shell_file_claim_conflict(&shell_cache_paths(&action.kind))
                .await?
                .is_some()
            {
                blocked = true;
                steps.push(
                    PlanStepV1::new(
                        &action.target,
                        Some(&action.resource),
                        PlanActionV1::Blocked,
                    )
                    .with_diagnostic_code("shell_cache_ownership_conflict"),
                );
                continue;
            }
            let mut review = RecoveryReview {
                reviewed: &mut reviewed,
                manifest: &manifest,
                journal,
                state: &mut state,
                required: &mut required,
                shared_receipts_to_restore: &shared_receipts_to_restore,
                projected_previous_receipt_targets: &projected_previous_receipt_targets,
                shared_receipt_conflicts: &shared_receipt_conflicts,
            };
            let (plan_action, code, action_blocked) = match ShellAction::from_kind(&action.kind)? {
                ShellAction::CreateShellLauncher { .. } => {
                    self.review_create_shell_launcher(action, &mut review)
                        .await?
                }
                ShellAction::UpdateShellLauncher { .. } => {
                    self.review_update_shell_launcher(action, &mut review)
                        .await?
                }
                ShellAction::RemoveShellLauncher { .. } => {
                    self.review_remove_shell_launcher(action, &mut review)
                        .await?
                }
                ShellAction::RemoveLegacyShellLauncher { .. } => {
                    self.review_remove_legacy_shell_launcher(action, &mut review)
                        .await?
                }
                ShellAction::ReplaceShellSnapshot { .. } => {
                    self.review_replace_shell_snapshot(action, &mut review)
                        .await?
                }
                ShellAction::ReplaceShellCache { .. } => {
                    self.review_replace_shell_cache(action, &mut review).await?
                }
                ShellAction::RemoveShellCache { .. } => {
                    self.review_remove_shell_cache(action, &mut review).await?
                }
                ShellAction::RemoveShellSnapshot { .. } => {
                    self.review_remove_shell_snapshot(action, &mut review)
                        .await?
                }
                ShellAction::ReconcileShellProfile { .. } => {
                    self.review_reconcile_shell_profile(action, &mut review)
                        .await?
                }
                ShellAction::ReplaceShellRenderedFile { .. } => {
                    self.review_replace_shell_rendered_file(action, &mut review)
                        .await?
                }
                ShellAction::RemoveShellRenderedFile { .. } => {
                    self.review_remove_shell_rendered_file(action, &mut review)
                        .await?
                }
            };
            blocked |= action_blocked;
            steps.push(
                PlanStepV1::new(&action.target, Some(&action.resource), plan_action)
                    .with_diagnostic_code(code),
            );
        }
        steps.push(
            PlanStepV1::new(
                "shell",
                Some("operation-journal"),
                if blocked {
                    PlanActionV1::Preserve
                } else {
                    PlanActionV1::Remove
                },
            )
            .with_diagnostic_code(if blocked {
                "shell_recovery_journal_preserved"
            } else {
                "shell_recovery_clear_journal"
            }),
        );
        let preset = self.presets().lifecycle_digest_v1()?;
        let plan = PlanV1::new(
            PlanOperationV1::ShellRecovery,
            PlanInputsV1 {
                preset,
                state: state.finish(),
            },
            steps,
            required.clone(),
            &required,
            std::iter::empty::<String>(),
        );
        reviewed.restore_receipts = shared_receipts_to_restore;
        Ok(RecoverySnapshot {
            plan,
            manifest: (original, reviewed),
            manifest_bytes,
        })
    }
}
