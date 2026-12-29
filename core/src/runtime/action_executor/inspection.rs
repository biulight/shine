//! App inspection.

use super::*;

impl<H: FileSystemObservationHost> CoreRuntime<H> {
    pub(in crate::runtime) async fn pending_app_file_paths(&self) -> Result<Vec<PathBuf>> {
        Ok(
            load_app_operation_journal(self.host(), &self.context().shine_dir)
                .await?
                .into_iter()
                .flat_map(|(journal, _)| journal.action_ir.actions.into_iter())
                .flat_map(|action| crate::runtime::file_claims::app_action_paths(&action.kind))
                .map(crate::runtime::file_claims::AppClaim::into_path)
                .collect(),
        )
    }
    pub(crate) async fn app_operation_journal_bytes(&self) -> Result<Option<Vec<u8>>> {
        Ok(
            load_app_operation_journal(self.host(), &self.context().shine_dir)
                .await?
                .map(|(_, bytes)| bytes),
        )
    }
}

impl<H: FileSystemObservationHost> CoreRuntime<H> {
    /// Plan an explicit rollback of an interrupted App managed-file action.
    /// Recovery is never an implicit side effect of ordinary planning.
    pub async fn plan_app_operation_recovery(&self) -> Result<PlanV1> {
        if let Some(plan) = self.plan_secret_recovery().await? {
            return Ok(plan);
        }
        self.check_app_files().await
    }

    pub(in crate::runtime) async fn check_app_files(&self) -> Result<PlanV1> {
        let (journal, journal_bytes) =
            load_app_operation_journal(self.host(), &self.context().shine_dir)
                .await?
                .context("no interrupted App operation is available for recovery")?;
        self.plan_app_operation_recovery_from_journal(&journal, &journal_bytes)
            .await
            .map(|snapshot| snapshot.plan)
    }
}

impl<H: FileSystemObservationHost> CoreRuntime<H> {
    pub(crate) async fn inspect_app_operation_journal(
        &self,
    ) -> Result<Option<crate::runtime::JournalInspection>> {
        if let Some(plan) = self.plan_secret_recovery().await? {
            return Ok(Some(crate::runtime::JournalInspection {
                operation_id: "app-secret-operation".into(),
                prepared_actions: 1,
                applied_actions: 0,
                receipt_committed_actions: 0,
                recovery_plan: plan,
            }));
        }
        let Some((journal, journal_bytes)) =
            load_app_operation_journal(self.host(), &self.context().shine_dir).await?
        else {
            return Ok(None);
        };
        let prepared_actions = journal
            .actions
            .iter()
            .filter(|action| action.state == JournalActionStateV1::Prepared)
            .count() as u64;
        let applied_actions = journal
            .actions
            .iter()
            .filter(|action| {
                matches!(
                    action.state,
                    JournalActionStateV1::Applied | JournalActionStateV1::JsonRestored { .. }
                )
            })
            .count() as u64;
        let receipt_committed_actions = journal
            .actions
            .iter()
            .filter(|action| action.state == JournalActionStateV1::ReceiptCommitted)
            .count() as u64;
        Ok(Some(crate::runtime::JournalInspection {
            operation_id: journal.action_ir.operation_id.clone(),
            prepared_actions,
            applied_actions,
            receipt_committed_actions,
            recovery_plan: self
                .plan_app_operation_recovery_from_journal(&journal, &journal_bytes)
                .await?
                .plan,
        }))
    }
}
