//! Domain-specific, one-shot CLI handoffs; Core retains every authority check.
use super::{LifecyclePlanRequest, ReviewedLifecyclePlan, execute_reviewed, prepare_runtime};
use crate::config::Config;
use anyhow::{Result, bail, ensure};
use shine_core::frontend::{ExecutionOptions, OperationDetails};
use shine_core::lifecycle::LifecycleOperation;
use shine_core::runtime::{CoreRuntime, RealHost, RuntimeInteraction, RuntimeObserver};

pub(crate) struct PreparedUpgradePlans {
    pub(crate) shell: PreparedShellUpgrade,
    pub(crate) apps: Vec<PreparedAppUpgrade>,
    pub(crate) sys: PreparedSysUpgrade,
    pub(crate) profile: Option<(CoreRuntime<RealHost>, ReviewedLifecyclePlan)>,
}

// The complete batch shape is validated before capturing or preparing any runtime.
// Keep the existing review/prevalidation order rather than sorting partially valid input.
pub(crate) async fn prepare_upgrade_plans(
    config: &Config,
    mut reviewed: Vec<ReviewedLifecyclePlan>,
) -> Result<PreparedUpgradePlans> {
    let profile = if matches!(
        reviewed.last().map(ReviewedLifecyclePlan::request),
        Some(LifecyclePlanRequest::SysInit(r)) if r.attached_only && !r.migrate
    ) {
        reviewed.pop()
    } else {
        None
    };
    ensure!(
        reviewed.len() >= 2 && is_shell_upgrade(&reviewed[0].request),
        "upgrade requires Shell first and Sys last"
    );
    let sys = reviewed.pop().unwrap();
    let LifecyclePlanRequest::Sys(r) = &sys.request else {
        bail!("upgrade requires managed Sys last")
    };
    ensure!(
        r.operation == LifecycleOperation::Upgrade,
        "upgrade requires a managed Sys upgrade Plan"
    );
    let shell = reviewed.remove(0);
    let mut categories = std::collections::BTreeSet::new();
    let valid_apps = reviewed.iter().all(|a| {
        let LifecyclePlanRequest::App(app) = &a.request else {
            return false;
        };
        app.operation == LifecycleOperation::Upgrade
            && (reviewed.len() == 1 || app.target.as_ref().is_some_and(|id| categories.insert(id)))
    });
    ensure!(
        valid_apps && (reviewed.len() == 1 || r.skip_admin),
        "upgrade requires one App plan or distinct filtered categories"
    );
    let mut shell = PreparedShellUpgrade::prepare(config, shell).await?;
    let mut apps = Vec::new();
    for app in reviewed {
        apps.push(PreparedAppUpgrade::prepare(config, app).await?);
    }
    let mut sys = PreparedSysUpgrade(PreparedSysManaged::prepare(config, sys).await?);
    let mut profile = match profile {
        Some(p) => Some((prepare_runtime(config, &p).await?, p)),
        None => None,
    };
    let mut batch = vec![(&mut shell.reviewed, &shell.runtime)];
    batch.extend(apps.iter_mut().map(|a| (&mut a.reviewed, &a.runtime)));
    batch.push((&mut sys.0.reviewed, &sys.0.runtime));
    if let Some((rt, p)) = &mut profile {
        batch.insert(0, (p, rt));
    }
    bind_first_write(batch);
    Ok(PreparedUpgradePlans {
        shell,
        apps,
        sys,
        profile,
    })
}

fn bind_first_write(mut batch: Vec<(&mut ReviewedLifecyclePlan, &CoreRuntime<RealHost>)>) {
    if let Some(first) = batch.iter().position(|(plan, _)| plan.has_upgrade_action) {
        let checks = batch
            .iter()
            .enumerate()
            .filter(|(index, _)| *index != first)
            .map(|(_, (plan, runtime))| plan.approved.upgrade_observation(runtime))
            .collect();
        batch[first].0.pending = checks;
    }
}

pub(crate) async fn prepare_refresh(
    config: &Config,
    plans: Vec<ReviewedLifecyclePlan>,
) -> Result<Vec<(CoreRuntime<RealHost>, ReviewedLifecyclePlan)>> {
    let mut prepared = Vec::new();
    for p in plans {
        let rt = prepare_runtime(config, &p).await?;
        prepared.push((rt, p));
    }
    bind_first_write(prepared.iter_mut().map(|(r, p)| (p, &*r)).collect());
    Ok(prepared)
}

fn is_shell_upgrade(request: &LifecyclePlanRequest) -> bool {
    matches!(request, LifecyclePlanRequest::Shell(request) if request.operation == LifecycleOperation::Upgrade)
}
fn is_app_upgrade(request: &LifecyclePlanRequest) -> bool {
    matches!(request, LifecyclePlanRequest::App(request) if request.operation == LifecycleOperation::Upgrade)
}

pub(crate) struct PreparedAppUpgrade {
    reviewed: ReviewedLifecyclePlan,
    runtime: CoreRuntime<RealHost>,
}

impl PreparedAppUpgrade {
    pub(crate) async fn prepare(config: &Config, reviewed: ReviewedLifecyclePlan) -> Result<Self> {
        ensure!(
            is_app_upgrade(&reviewed.request),
            "unexpected reviewed request for PreparedAppUpgrade"
        );
        let runtime = prepare_runtime(config, &reviewed).await?;
        Ok(Self { reviewed, runtime })
    }

    pub(crate) async fn execute(
        self,
        config: &Config,
        options: ExecutionOptions,
        observer: &mut impl RuntimeObserver,
        interaction: &mut impl RuntimeInteraction,
    ) -> Result<shine_core::runtime::AppUpgradeLifecycleReport> {
        match execute_reviewed(
            config,
            self.runtime,
            self.reviewed,
            options,
            observer,
            interaction,
        )
        .await?
        {
            OperationDetails::AppUpgrade(report) => Ok(*report),
            _ => bail!("unexpected Core result for PreparedAppUpgrade"),
        }
    }
}

pub(crate) struct PreparedShellUpgrade {
    reviewed: ReviewedLifecyclePlan,
    runtime: CoreRuntime<RealHost>,
}

impl PreparedShellUpgrade {
    pub(crate) async fn prepare(config: &Config, reviewed: ReviewedLifecyclePlan) -> Result<Self> {
        ensure!(
            is_shell_upgrade(&reviewed.request),
            "unexpected reviewed request for PreparedShellUpgrade"
        );
        let runtime = prepare_runtime(config, &reviewed).await?;
        Ok(Self { reviewed, runtime })
    }

    pub(crate) async fn execute(
        self,
        config: &Config,
        options: ExecutionOptions,
        observer: &mut impl RuntimeObserver,
        interaction: &mut impl RuntimeInteraction,
    ) -> Result<shine_core::runtime::ShellUpgradeLifecycleReport> {
        match execute_reviewed(
            config,
            self.runtime,
            self.reviewed,
            options,
            observer,
            interaction,
        )
        .await?
        {
            OperationDetails::ShellUpgrade(report) => Ok(*report),
            _ => bail!("unexpected Core result for PreparedShellUpgrade"),
        }
    }
}

// Only the complete upgrade batch can construct this stricter handoff.
pub(crate) struct PreparedSysUpgrade(PreparedSysManaged);

impl PreparedSysUpgrade {
    pub(crate) fn into_managed(self) -> PreparedSysManaged {
        self.0
    }
}

pub(crate) struct PreparedSysManaged {
    reviewed: ReviewedLifecyclePlan,
    runtime: CoreRuntime<RealHost>,
}

impl PreparedSysManaged {
    pub(crate) async fn prepare(config: &Config, reviewed: ReviewedLifecyclePlan) -> Result<Self> {
        ensure!(
            matches!(&reviewed.request, LifecyclePlanRequest::Sys(_)),
            "unexpected reviewed request for PreparedSysManaged"
        );
        let runtime = prepare_runtime(config, &reviewed).await?;
        Ok(Self { reviewed, runtime })
    }

    pub(crate) async fn execute(
        self,
        config: &Config,
        options: ExecutionOptions,
        observer: &mut impl RuntimeObserver,
        interaction: &mut impl RuntimeInteraction,
    ) -> Result<shine_core::runtime::SysManagedReport> {
        match execute_reviewed(
            config,
            self.runtime,
            self.reviewed,
            options,
            observer,
            interaction,
        )
        .await?
        {
            OperationDetails::SysManaged(report) => Ok(*report),
            _ => bail!("unexpected Core result for PreparedSysManaged"),
        }
    }
}

impl PreparedAppUpgrade {
    pub(crate) fn runtime(&self) -> &CoreRuntime<RealHost> {
        &self.runtime
    }
}

#[cfg(test)]
mod tests;
