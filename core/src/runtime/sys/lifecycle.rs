//! Managed Sys phases; the approved facade retains the outer lifecycle lock.
mod preflight;
mod receipt_only;
mod report;
mod resource;
mod selected;
mod selection;
use super::*;
use crate::plan::{PlanActionV1, PlanStepKindV1, PlanStepV1, PlanV1};
use selection::ManagedSysSelection;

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
    pub(crate) async fn run_managed_sys(
        &self,
        request: SysManagedRequest,
        interaction: &mut impl RuntimeInteraction,
        observer: &mut impl RuntimeObserver,
    ) -> Result<SysManagedReport> {
        self.run_managed_sys_with_approval(request, interaction, observer, None)
            .await
    }

    pub(crate) async fn run_managed_sys_with_approval(
        &self,
        request: SysManagedRequest,
        interaction: &mut impl RuntimeInteraction,
        observer: &mut impl RuntimeObserver,
        approval: Option<(&crate::plan::PlanV1, &crate::plan::PlanApprovalV1)>,
    ) -> Result<SysManagedReport> {
        let manifest = load_manifest_with_host(&self.host, &self.context.shine_dir).await?;
        let selected = self.select_managed_sys(&request, &manifest).await?;
        let items = match &selected {
            ManagedSysSelection::Current(items) => items.as_slice(),
            ManagedSysSelection::Removal(_) => &[],
        };
        let claims = self
            .sys_file_claims(
                &request.os_id,
                &manifest,
                items.iter(),
                request.target.as_deref(),
            )
            .await?;
        let conflict = match &selected {
            ManagedSysSelection::Current(items) => items
                .iter()
                .find_map(|item| claims.conflict(&request.os_id, &item.id)),
            ManagedSysSelection::Removal(entries) => entries
                .iter()
                .find_map(|entry| claims.conflict(&request.os_id, &entry.item_id)),
        };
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
        let ports = ManagedSysPorts {
            interaction,
            observer,
            approval,
        };
        match selected {
            ManagedSysSelection::Removal(entries) => {
                self.remove_recorded_sys(&request, &entries, &mut state, ports)
                    .await?
            }
            ManagedSysSelection::Current(items) if !items.is_empty() => {
                self.run_selected_managed_sys(&request, &items, &mut state, ports)
                    .await?
            }
            ManagedSysSelection::Current(_) => {}
        }
        Ok(state.report)
    }
}
