//! Managed Sys phases; the approved facade retains the outer lifecycle lock.
mod preflight;
mod receipt_only;
mod report;
mod resource;
mod selected;
mod selection;
use super::*;
use crate::plan::{PlanActionV1, PlanStepKindV1, PlanStepV1, PlanV1};

fn reviewed_step<'a>(plan: Option<&'a PlanV1>, id: &str) -> Option<&'a PlanStepV1> {
    let target = format!("sys/{id}");
    plan?.steps.iter().find(|step| step.target == target)
}

fn preserved_resource(receipt: &SystemReceipt) -> anyhow::Error {
    let resource = match receipt {
        SystemReceipt::ManagedFile(file) => format!("managed file {}", file.destination.display()),
        SystemReceipt::SplitDns(dns) => format!("split DNS resource {}", dns.resource),
        SystemReceipt::Script { .. } => {
            return anyhow::anyhow!("script receipt is not a managed system resource");
        }
    };
    ResourceConflict::user_modified(format!("{resource} was modified; keeping user content")).into()
}

struct ManagedSysState {
    manifest: SysRunManifest,
    report: SysManagedReport,
}
struct ManagedSysPorts<'a, I, O> {
    interaction: &'a mut I,
    observer: &'a mut O,
    approval: Option<(&'a crate::plan::PlanV1, &'a crate::plan::PlanApprovalV1)>,
}
impl<H: FileSystemHost + PrivilegedFileSystemHost + SplitDnsHost> CoreRuntime<H> {
    pub(in crate::runtime) async fn run_managed_sys(
        &self,
        request: SysManagedRequest,
        interaction: &mut impl RuntimeInteraction,
        observer: &mut impl RuntimeObserver,
        plan: Option<&PlanV1>,
        approval: Option<&crate::plan::PlanApprovalV1>,
        files: &ReviewedSysFiles,
    ) -> Result<SysManagedReport> {
        let manifest = load_manifest_with_host(&self.host, &self.context.shine_dir).await?;
        let selection = self
            .select_managed_sys(
                request.operation,
                &request.os_id,
                request.target.as_deref(),
                &manifest,
            )
            .await?;
        let mut items = selection.items;
        let entries = selection.removals;
        let conflict = items
            .iter()
            .map(|i| &i.id)
            .chain(entries.iter().map(|e| &e.item_id))
            .find_map(|id| selection.claims.conflict(&request.os_id, id));
        if conflict == Some(crate::runtime::file_claims::SHELL_RESERVED) {
            bail!("{}", crate::runtime::file_claims::SHELL_RESERVED_MESSAGE);
        }
        if conflict == Some(crate::runtime::file_claims::STATE_RESERVED) {
            bail!("{}", crate::runtime::file_claims::STATE_RESERVED_MESSAGE);
        }
        if conflict.is_some() {
            bail!("Managed items claim overlapping file or transaction paths");
        }
        let mut state = ManagedSysState {
            manifest,
            report: SysManagedReport {
                items: Vec::new(),
                summary: SysUpgradeReport::default(),
                lifecycle: LifecycleResultV1::new(request.operation, request.dry_run),
            },
        };
        let approval = plan.zip(approval);
        let ports = ManagedSysPorts {
            interaction,
            observer,
            approval,
        };
        let mut deferred = BTreeSet::new();
        if let Some((plan, _)) = approval {
            for step in &plan.steps {
                if let Some(code) = step.deferred_sys_code() {
                    deferred.insert(step.target.as_str());
                    state.report.summary.skipped += 1;
                    state.report.lifecycle.push(
                        LifecycleOutcomeV1::new(
                            step.target.clone(),
                            None::<String>,
                            LifecycleStatus::Skipped,
                            [],
                        )
                        .with_diagnostic_code(code),
                    );
                }
            }
        }
        if request.action == SysManagedAction::Remove {
            self.remove_recorded_sys(
                &request,
                &entries,
                &mut state,
                ports,
                plan.context("missing removal Plan")?,
                files,
            )
            .await?;
        } else {
            items.retain(|item| !deferred.contains(format!("sys/{}", item.id).as_str()));
            if !items.is_empty() {
                self.run_selected_managed_sys(&request, &items, &mut state, ports)
                    .await?;
            }
        }
        Ok(state.report)
    }
}
