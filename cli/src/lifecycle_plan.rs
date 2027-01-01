mod json_keys;
mod prepared;
pub(crate) use prepared::prepare_refresh;
pub(crate) use prepared::{
    PreparedAppUpgrade, PreparedShellUpgrade, PreparedSysManaged, prepare_upgrade_plans,
};
mod classification;
mod configuration;
use configuration::verified_config;
pub(crate) use configuration::{RuntimeDirectory, directory_handle, local_config_check};
mod render;
use render::*;
pub(crate) use render::{permission_group, permission_name, styled_action_name};

use crate::config::Config;
use anyhow::{Result, bail};
use shine_core::digest::sha256_hex as hex_digest;
use shine_core::plan::{CodeSourceV2, PlanActionV1, PlanV1};
use shine_core::runtime::{
    AppArtifactPlanRequest, AppPlanRequest, AppRefreshPlanRequest, CoreRuntime,
    OpaqueSecretVersion, PlanningInputVersions, RealHost, ShellPlanRequest,
    SysBootstrapPlanRequest, SysInitPlanRequest, SysManagedPlanRequest, SysProfilePlanRequest,
};
use std::io::IsTerminal;

#[derive(Clone, Debug)]
pub(crate) enum LifecyclePlanRequest {
    App(AppPlanRequest),
    AppRecovery,
    AppRefresh(AppRefreshPlanRequest),
    AppArtifact(AppArtifactPlanRequest),
    Shell(ShellPlanRequest),
    ShellRecovery,
    Sys(SysManagedPlanRequest),
    SysRecovery,
    SysInit(SysInitPlanRequest),
    SysProfile(SysProfilePlanRequest),
    SysBootstrap {
        request: SysBootstrapPlanRequest,
        proxy_env: std::collections::BTreeMap<String, String>,
    },
}

impl LifecyclePlanRequest {
    pub(crate) fn app(mut request: AppPlanRequest, config: &Config) -> Self {
        request.input_versions = planning_input_versions(config);
        Self::App(request)
    }

    pub(crate) fn app_recovery() -> Self {
        Self::AppRecovery
    }

    pub(crate) fn shell(mut request: ShellPlanRequest, config: &Config) -> Self {
        request.input_versions = planning_input_versions(config);
        Self::Shell(request)
    }

    pub(crate) fn shell_recovery() -> Self {
        Self::ShellRecovery
    }

    pub(crate) fn app_refresh(mut request: AppRefreshPlanRequest, config: &Config) -> Self {
        request.input_versions = planning_input_versions(config);
        Self::AppRefresh(request)
    }

    pub(crate) fn app_artifact(mut request: AppArtifactPlanRequest, config: &Config) -> Self {
        request.input_versions = planning_input_versions(config);
        Self::AppArtifact(request)
    }

    pub(crate) fn sys(mut request: SysManagedPlanRequest, config: &Config) -> Self {
        request.input_versions = planning_input_versions(config);
        Self::Sys(request)
    }

    pub(crate) fn sys_recovery() -> Self {
        Self::SysRecovery
    }

    pub(crate) fn sys_profile(request: SysProfilePlanRequest) -> Self {
        Self::SysProfile(request)
    }

    pub(crate) fn sys_bootstrap(
        mut request: SysBootstrapPlanRequest,
        config: &Config,
        proxy_env: impl IntoIterator<Item = (String, String)>,
    ) -> Self {
        request.input_versions = planning_input_versions(config);
        Self::SysBootstrap {
            request,
            proxy_env: proxy_env.into_iter().collect(),
        }
    }

    fn permits_missing_sources(&self) -> bool {
        use shine_core::lifecycle::LifecycleOperation::Uninstall;
        match self {
            Self::AppRecovery | Self::ShellRecovery | Self::SysRecovery => true,
            Self::App(r) => r.operation == Uninstall,
            Self::Shell(r) => r.operation == Uninstall,
            Self::Sys(r) => r.operation == Uninstall,
            _ => false,
        }
    }

    fn configure_runtime(&self, runtime: CoreRuntime<RealHost>) -> CoreRuntime<RealHost> {
        match self {
            Self::SysBootstrap { request, proxy_env } => {
                let (progress, width) =
                    crate::sys::execution::installer_progress_settings(&request.item_ids);
                runtime
                    .with_proxy_env(proxy_env.clone())
                    .with_installer_color(
                        crate::sys::execution::installer_color_enabled()
                            && std::env::var_os("CARGO_TERM_COLOR").is_none(),
                    )
                    .with_installer_progress(progress, width)
            }
            _ => runtime,
        }
    }

    pub(crate) fn service_request(&self) -> shine_core::frontend::ReviewRequest {
        use shine_core::frontend::ReviewRequest;
        match self {
            Self::App(request) => ReviewRequest::App(request.clone()),
            Self::AppRecovery => ReviewRequest::AppRecovery,
            Self::AppRefresh(request) => ReviewRequest::AppRefresh(request.clone()),
            Self::AppArtifact(request) => ReviewRequest::AppArtifact(request.clone()),
            Self::Shell(request) => ReviewRequest::Shell(request.clone()),
            Self::ShellRecovery => ReviewRequest::ShellRecovery,
            Self::Sys(request) => ReviewRequest::Sys(request.clone()),
            Self::SysRecovery => ReviewRequest::SysRecovery,
            Self::SysInit(request) => ReviewRequest::SysInit(request.clone()),
            Self::SysProfile(request) => ReviewRequest::SysProfile(request.clone()),
            Self::SysBootstrap { request, .. } => ReviewRequest::SysBootstrap(request.clone()),
        }
    }

    fn section_label(&self) -> &'static str {
        match self {
            Self::App(_) => "App Configs",
            Self::AppRecovery => "App Recovery",
            Self::AppRefresh(_) => "App Refresh",
            Self::AppArtifact(_) => "App Artifact",
            Self::Shell(_) => "Shell Presets",
            Self::ShellRecovery => "Shell Recovery",
            Self::Sys(_) => "System Configs",
            Self::SysRecovery => "System Recovery",
            Self::SysInit(_) => "Sys Shell integration",
            Self::SysProfile(_) => "System Profile",
            Self::SysBootstrap { .. } => "System Bootstrap",
        }
    }
}

fn has_protected_action(plan: &PlanV1) -> bool {
    plan.steps.iter().any(|step| {
        matches!(
            step.action,
            PlanActionV1::Create
                | PlanActionV1::Update
                | PlanActionV1::Remove
                | PlanActionV1::Execute
        )
    })
}

#[derive(Debug)]
pub(crate) struct ReviewedLifecyclePlan {
    sys_records_only: bool,
    runtime_identity: configuration::RuntimeIdentity,
    pub(crate) converged_upgrade: bool,
    request: LifecyclePlanRequest,
    approved: shine_core::frontend::ApprovedOperation,
    has_upgrade_action: bool,
    pending: Vec<shine_core::frontend::UpgradeObservation<RealHost>>,
}

impl ReviewedLifecyclePlan {
    pub(crate) fn request(&self) -> &LifecyclePlanRequest {
        &self.request
    }
    pub(crate) fn permissions(&self) -> &shine_core::plan::PermissionSetV1 {
        self.approved.permissions()
    }
}

pub(crate) async fn review_plans(
    config: &Config,
    requests: impl IntoIterator<Item = LifecyclePlanRequest>,
    yes: bool,
) -> Result<Vec<ReviewedLifecyclePlan>> {
    review_plans_with_render_mode(
        config,
        requests,
        yes,
        false,
        false,
        if crate::presentation::security_plan_verbose() {
            PlanRenderMode::Detailed
        } else {
            PlanRenderMode::Compact
        },
    )
    .await
}

pub(crate) async fn review_bootstrap_plans(
    config: &Config,
    requests: impl IntoIterator<Item = LifecyclePlanRequest>,
    yes: bool,
    verbose: bool,
) -> Result<Vec<ReviewedLifecyclePlan>> {
    review_plans_with_render_mode(
        config,
        requests,
        yes,
        false,
        false,
        if verbose {
            PlanRenderMode::Detailed
        } else {
            PlanRenderMode::Bootstrap
        },
    )
    .await
}

pub(crate) async fn review_upgrade_plans(
    config: &Config,
    requests: impl IntoIterator<Item = LifecyclePlanRequest>,
    yes: bool,
    verbose: bool,
    review_keys: bool,
    skip_admin: bool,
) -> Result<Vec<ReviewedLifecyclePlan>> {
    let reviewed = review_plans_with_render_mode(
        config,
        requests,
        yes,
        review_keys,
        skip_admin,
        if verbose {
            if crate::presentation::full_upgrade_plan() {
                PlanRenderMode::Detailed
            } else {
                PlanRenderMode::UpgradeDetailed
            }
        } else {
            PlanRenderMode::Compact
        },
    )
    .await?;
    if skip_admin
        && reviewed.iter().any(|p| {
            p.permissions()
                .contains(&shine_core::plan::PermissionV1::Administrator)
        })
    {
        bail!("Privilege requirements changed. Retry --skip-admin.");
    }
    Ok(reviewed)
}

/// Observe only. Non-converged requests still use the existing human review and
/// fresh approval path; no reviewed request or approval leaves this fast path.
pub(crate) async fn render_converged_upgrade(
    config: &Config,
    planned: &[PlanV1],
    verbose: bool,
    review_keys: bool,
) -> Result<bool> {
    if !planned.iter().all(|plan| plan.is_converged_upgrade()) {
        return Ok(false);
    }
    if review_keys
        && planned.iter().any(|plan| {
            plan.steps
                .iter()
                .any(|step| json_keys::offers_choice(step, true))
        })
    {
        return Ok(false);
    }
    let config_digest = verified_config(config, Default::default(), false)
        .await?
        .display;
    if verbose {
        crate::config::print_presets_note(config);
        if crate::presentation::full_upgrade_plan() {
            for plan in planned {
                for line in render_plan_lines(plan, &config_digest)? {
                    println!("{line}");
                }
            }
        }
    }
    Ok(true)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PlanRenderMode {
    Bootstrap,
    Compact,
    Detailed,
    UpgradeDetailed,
}

async fn review_plans_with_render_mode(
    config: &Config,
    requests: impl IntoIterator<Item = LifecyclePlanRequest>,
    yes: bool,
    review_keys: bool,
    skip_admin: bool,
    render_mode: PlanRenderMode,
) -> Result<Vec<ReviewedLifecyclePlan>> {
    let code_confirmation =
        !yes && std::io::stdin().is_terminal() && std::io::stdout().is_terminal();
    let requests: Vec<_> = requests.into_iter().collect();
    let sys_records_only = match requests.as_slice() {
        [LifecyclePlanRequest::SysRecovery] => true,
        [LifecyclePlanRequest::Sys(request)] => legacy_removal(config, request).await?,
        _ => false,
    };
    let verified = verified_config(config, Default::default(), sys_records_only).await?;
    let config_digest = verified.display;
    let revision = verified.revision;
    let mut runtime = runtime_for_requests(config, &requests, sys_records_only).await?;
    let mut planned = Vec::new();
    let mut human_reviews = Vec::new();
    let mut key_summaries = Vec::new();
    let mut needs_confirmation = false;
    let mut blocked = false;
    let mut blocked_diagnostics = std::collections::BTreeSet::new();
    for mut request in requests {
        runtime = request.configure_runtime(runtime);
        let mut trusted = shine_core::frontend::FrontendService::new(runtime)
            .with_configuration_revision(Some(revision.clone()))
            .into_trusted();
        let mut human_review = if code_confirmation {
            trusted
                .review_with_code_confirmation(request.service_request())
                .await
        } else {
            trusted.review(request.service_request()).await
        }
        .map_err(shine_core::frontend::FrontendServiceError::into_source)?;
        runtime = trusted.into_runtime();
        let initial = &human_review.report().plan;
        let key_review = if code_confirmation
            && initial.is_ready()
            && let LifecyclePlanRequest::App(app) = &request
            && app.operation == shine_core::lifecycle::LifecycleOperation::Upgrade
        {
            json_keys::choose(&runtime, initial, review_keys, app.target.is_none()).await?
        } else {
            json_keys::KeyReview::default()
        };
        let choices = &key_review.adoptions;
        if !choices.is_empty()
            && let LifecyclePlanRequest::App(app) = &mut request
        {
            let mut trusted = shine_core::frontend::FrontendService::new(runtime)
                .with_configuration_revision(Some(revision.clone()))
                .into_trusted();
            // Adopting a saved key can add rollback and hook observations to a formerly
            // converged plan. Check the original request against the same inputs first.
            let original = trusted
                .review_with_code_confirmation(shine_core::frontend::ReviewRequest::App(
                    app.clone(),
                ))
                .await
                .map_err(shine_core::frontend::FrontendServiceError::into_source)?;
            if original.report().plan != *initial {
                bail!(
                    "App settings changed during JSON ownership review. Review the upgrade again."
                );
            }
            app.adopt_json_keys.extend(choices.keys().cloned());
            let selected = trusted
                .review_with_code_confirmation(request.service_request())
                .await
                .map_err(shine_core::frontend::FrontendServiceError::into_source)?;
            if !json_keys::matches_selection(&selected.report().plan, choices)
                || selected.report().plan.inputs.preset != initial.inputs.preset
            {
                bail!(
                    "App settings changed during JSON ownership review. Review the upgrade again."
                );
            }
            let plan = &selected.report().plan;
            if skip_admin
                && plan.is_ready()
                && plan
                    .permissions
                    .required
                    .contains(&shine_core::plan::PermissionV1::Administrator)
            {
                bail!(
                    "Taking over these settings requires administrator access. Keep personal keys or rerun without --skip-admin."
                );
            }
            runtime = trusted.into_runtime();
            human_review = selected;
        }
        let plan = human_review.report().plan.clone();
        if matches!(request, LifecyclePlanRequest::Sys(_)) {
            crate::sys::print_deferred(&plan);
        }
        key_summaries.push(key_review.into_summary(&plan));
        human_reviews.push(human_review);
        blocked |= !plan.is_ready();
        blocked_diagnostics.extend(
            plan.steps
                .iter()
                .flat_map(|step| step.diagnostic_codes.iter().cloned()),
        );
        needs_confirmation |= plan.code_boundaries.iter().any(|boundary| {
            boundary.trust == shine_core::plan::CodeTrustStateV2::OperationConfirmation
        });
        needs_confirmation |= has_protected_action(&plan);
        planned.push((request, plan));
    }

    let filtered_upgrade = matches!(
        render_mode,
        PlanRenderMode::Compact | PlanRenderMode::UpgradeDetailed
    ) && planned
        .iter()
        .all(|(_, plan)| plan.operation == shine_core::plan::PlanOperationV1::Upgrade);
    let development_trust_targets =
        active_development_trust_targets(&runtime, &planned, filtered_upgrade).await;
    let mut rendered = match render_mode {
        PlanRenderMode::Compact
            if planned.iter().all(|(_, plan)| {
                plan.operation != shine_core::plan::PlanOperationV1::SysBootstrap
            }) =>
        {
            render_compact_plan_lines(&planned, &config_digest)?
        }
        PlanRenderMode::UpgradeDetailed => {
            render_upgrade_detailed_plan_lines(&planned, &config_digest)?
        }
        PlanRenderMode::Detailed | PlanRenderMode::Bootstrap | PlanRenderMode::Compact => planned
            .iter()
            .map(|(_, plan)| {
                if plan.operation == shine_core::plan::PlanOperationV1::SysBootstrap
                    && !plan.permission_scopes.is_empty()
                {
                    render_bootstrap_plan_lines(
                        plan,
                        &config_digest,
                        render_mode == PlanRenderMode::Detailed,
                    )
                } else {
                    render_plan_lines(plan, &config_digest)
                }
            })
            .collect::<Result<Vec<_>>>()?
            .into_iter()
            .flatten()
            .collect(),
    };
    for ((_, plan), summary) in planned.iter().zip(key_summaries) {
        rendered.extend(summary);
        for step in &plan.steps {
            if let Some(keys) = &step.copy_replaces_personal_keys {
                let target = crate::output::escape_controls(&step.target);
                let file =
                    crate::output::escape_controls(step.resource.as_deref().unwrap_or_default());
                rendered.push(format!("  {target}/{file}: switch from JSON merge to whole-file copy. Uninstall will delete the entire file."));
                if !keys.is_empty() {
                    rendered.push(format!(
                        "    Saved personal choices removed: {}",
                        keys.iter()
                            .map(|k| crate::output::escape_controls(k))
                            .collect::<Vec<_>>()
                            .join(", ")
                    ));
                }
            }
        }
        rendered.extend(crate::code_analysis::plan_lines(
            plan.code_analysis.iter().map(|binding| &binding.scope),
            matches!(
                render_mode,
                PlanRenderMode::Detailed | PlanRenderMode::UpgradeDetailed
            ),
        ));
    }
    if !rendered.is_empty() && !development_trust_targets.is_empty() {
        rendered.push(String::new());
        rendered.push(format!("  {}", crate::colors::bold("Development trust")));
        for target in development_trust_targets {
            rendered.push(format!(
                "    {} {} · code changes allowed from the enrolled local source",
                crate::colors::symbol("✓"),
                crate::output::escape_controls(&target)
            ));
        }
    }
    for line in rendered {
        println!("{line}");
    }
    if !(render_mode == PlanRenderMode::Compact && filtered_upgrade)
        && planned.iter().any(|(_, plan)| {
            plan.steps.iter().any(|step| {
                step.resource
                    .as_deref()
                    .is_some_and(|resource| resource.starts_with("preset-cache:"))
                    && matches!(step.action, PlanActionV1::Create | PlanActionV1::Update)
            })
        })
    {
        println!(
            "Preset cache steps maintain internal source copies; their counts are not application configuration updates."
        );
    }

    if blocked {
        let plans = planned.iter().map(|(_, plan)| plan).collect::<Vec<_>>();
        bail!(blocked_plan_error(&plans, &blocked_diagnostics));
    }

    if needs_confirmation && !yes {
        if !(std::io::stdin().is_terminal() && std::io::stdout().is_terminal()) {
            for review in &human_reviews {
                review
                    .ensure_automation_allowed()
                    .map_err(shine_core::frontend::FrontendServiceError::into_source)?;
            }
            bail!("security Plan approval requires an interactive terminal or explicit --yes");
        }
        let confirmed = dialoguer::Confirm::new()
            .with_prompt(confirmation_prompt(&planned))
            .default(false)
            .interact()?;
        if !confirmed {
            bail!("security Plan was not approved; no changes were made");
        }
    }
    planned
        .into_iter()
        .zip(human_reviews)
        .map(|((request, plan), human_review)| {
            Ok(ReviewedLifecyclePlan {
                sys_records_only,
                runtime_identity: verified.inputs.state.identity.clone(),
                converged_upgrade: plan.is_converged_upgrade(),
                pending: Vec::new(),
                has_upgrade_action: (plan.operation == shine_core::plan::PlanOperationV1::Upgrade
                    || matches!(&request,LifecyclePlanRequest::SysInit(r) if !r.migrate))
                    && has_protected_action(&plan),
                request,
                approved: if yes {
                    human_review.approve_for_automation()
                } else {
                    human_review.approve_after_human_confirmation()
                }
                .map_err(shine_core::frontend::FrontendServiceError::into_source)?,
            })
        })
        .collect()
}

async fn active_development_trust_targets<H>(
    runtime: &shine_core::runtime::CoreRuntime<H>,
    planned: &[(LifecyclePlanRequest, PlanV1)],
    filtered_upgrade: bool,
) -> Vec<String> {
    let involved = planned
        .iter()
        .flat_map(|(_, plan)| {
            if filtered_upgrade {
                plan.code_boundaries
                    .iter()
                    .map(|boundary| boundary.target.as_str())
                    .collect::<Vec<_>>()
            } else {
                plan.steps
                    .iter()
                    .map(|step| step.target.as_str())
                    .chain(
                        plan.permission_scopes
                            .iter()
                            .filter_map(|scope| scope.target.as_deref()),
                    )
                    .collect::<Vec<_>>()
            }
        })
        .collect::<std::collections::BTreeSet<_>>();
    let candidates = runtime
        .context()
        .trust_grants
        .iter()
        .filter(|grant| grant.mode == shine_core::trust::TrustModeV1::Development)
        .map(|grant| grant.target.clone())
        .filter(|target| involved.contains(target.as_str()))
        .collect::<std::collections::BTreeSet<_>>();
    let mut active = Vec::new();
    for target in candidates {
        let Ok(report) = runtime.external_code_requirements(&target).await else {
            continue;
        };
        if !report.requirements.is_empty()
            && report.requirements.iter().all(|requirement| {
                shine_core::trust::evaluate_trust(&runtime.context().trust_grants, requirement)
                    == shine_core::trust::TrustDecisionV1::DevelopmentTrusted
            })
        {
            active.push(target);
        }
    }
    active
}

fn blocked_plan_error(
    plans: &[&PlanV1],
    diagnostics: &std::collections::BTreeSet<String>,
) -> String {
    if let Some(message) = blocked_plan_message(diagnostics) {
        return message.to_string();
    }

    let mut reasons = Vec::new();
    if plans.iter().any(|plan| {
        plan.code_analysis
            .iter()
            .any(|binding| !binding.scope.report.allowed)
    }) {
        reasons.push("code analysis blocked this operation; fix the reported declarations or source before retrying".into());
    }
    if diagnostics.contains("app_relocation_requires_upgrade") {
        reasons.push("an installed App file has moved in the preset; run `shine upgrade app/<category>` to review the relocation".into());
    }
    if diagnostics.contains("shell_rendering_conflict") {
        reasons.push("commands sharing a rendered Shell script must use the same transforms in the same order. Use separate source files for different transformations".into());
    }
    if diagnostics.contains("shell_shared_render_requires_category") {
        reasons.push("another command uses this rendered Shell script. Review the installed commands together with `shine upgrade shell/<category>` before retrying".into());
    }
    if diagnostics.contains("shell_snapshot_sibling_source_changed") {
        reasons.push("another installed command's source would change in the shared Shell snapshot. Review the whole category with `shine upgrade shell/<category>` before retrying".into());
    }
    if diagnostics.contains("shell_snapshot_contains_missing_preset") {
        reasons.push("a shared Shell snapshot still serves an installed command whose Preset is missing; restore its Preset or explicitly uninstall that command before replacing the snapshot".to_string());
    }
    if diagnostics.contains("sys_external_code_not_allowed") {
        reasons.push(
            "external Sys preset code is not trusted; review the trust targets listed in the plan"
                .to_string(),
        );
    }
    if diagnostics.contains("shell_legacy_launcher_requires_replacement") {
        reasons.push("an existing Shell launcher differs from its installation record or has no record. Inspect it, then review `shine upgrade shell/<category>` or retry installation with `--replace-managed`".into());
    }
    if diagnostics.contains("shell_foreign_launcher_conflict") {
        reasons.push("a Shell launcher has an ownership conflict; inspect the blocked target and resolve the conflict before retrying (existing files were preserved)".to_string());
    }
    let legacy_targets = |diagnostic: &str| {
        plans
            .iter()
            .flat_map(|plan| &plan.steps)
            .filter(|step| step.diagnostic_codes.iter().any(|code| code == diagnostic))
            .map(|step| step.target.as_str())
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .map(crate::output::escape_controls)
    };
    for target in legacy_targets("app_legacy_overlay_metadata") {
        reasons.push(format!(
            "{target}: legacy v1 overlay metadata contains a recursive artifact hook that is incompatible with Shine 2. Remove or migrate only `{target}/shine.toml`; retain overlay payload files such as `merge.yaml` and `rules/`. `shine state migrate` does not modify Preset overlays"
        ));
    }
    for target in legacy_targets("app_legacy_metadata") {
        reasons.push(format!(
            "{target}: legacy v1 App metadata contains a recursive artifact hook that is incompatible with Shine 2. Migrate `{target}/shine.toml` to metadata schema v2 and remove the recursive hook; `shine state migrate` does not modify Preset metadata"
        ));
    }
    let external_app_and_shell_targets = plans
        .iter()
        .flat_map(|plan| &plan.steps)
        .filter(|step| {
            step.diagnostic_codes.iter().any(|code| {
                matches!(
                    code.as_str(),
                    "app_external_code_not_allowed"
                        | "shell_external_code_not_allowed"
                        | "shell_live_requires_development_trust"
                        | "shell_shared_code_target_trust_required"
                )
            })
        })
        .fold(
            std::collections::BTreeMap::<&str, bool>::new(),
            |mut targets, step| {
                *targets.entry(step.target.as_str()).or_default() |= step
                    .diagnostic_codes
                    .iter()
                    .any(|code| code == "shell_live_requires_development_trust");
                targets
            },
        );

    let missing = plans
        .iter()
        .flat_map(|plan| plan.permissions.missing_declarations.iter())
        .map(permission_name)
        .collect::<std::collections::BTreeSet<_>>();
    for (target, development) in external_app_and_shell_targets {
        let inspect = crate::trust::trust_command_hint("inspect", target);
        let grant = crate::trust::trust_command_hint("grant", target);
        let controls = target.chars().any(char::is_control);
        let inspect = if controls {
            inspect
        } else {
            format!("`{inspect}`")
        };
        let grant = if controls {
            if development {
                format!("{grant}, adding --development")
            } else {
                grant
            }
        } else if development {
            format!("`{grant} --development`")
        } else {
            format!("`{grant}`")
        };
        let target = crate::output::escape_controls(target);
        reasons.push(if development {
            format!("{target}: live Shell deployment requires development trust; run {inspect} to review the current scope. If you accept long-term authorization of future code from this local source, run {grant}; otherwise set `external_shell_mode = \"snapshot\"` and review again")
        } else {
            format!("{target}: external Preset code is not trusted; run {inspect} to review the current scope, then {grant} if you accept it")
        });
    }
    if !missing.is_empty() {
        reasons.push(format!(
            "effective Preset metadata is missing permission declarations for {}; update its `[permissions]` table",
            missing.into_iter().collect::<Vec<_>>().join(", ")
        ));
    }

    let uncomputable = plans
        .iter()
        .flat_map(|plan| plan.permissions.uncomputable_codes.iter())
        .filter(|code| !code.ends_with("_permission_declaration_missing"))
        .cloned()
        .collect::<std::collections::BTreeSet<_>>();
    if !uncomputable.is_empty() {
        reasons.push(format!(
            "permissions could not be computed: {}",
            uncomputable.into_iter().collect::<Vec<_>>().join(", ")
        ));
    }

    let message = "security Plan is blocked; no changes were made";
    if reasons.is_empty() {
        message.to_string()
    } else {
        format!("{message}:\n  - {}", reasons.join("\n  - "))
    }
}

pub(crate) const ADMIN_JSON_HANDOFF_NOTICE: &str = "An administrator-managed JSON file cannot take over a retiring path. Review the old installation separately before installing the replacement.";

fn blocked_plan_message(diagnostics: &std::collections::BTreeSet<String>) -> Option<&'static str> {
    let message = if diagnostics.contains("app_recovery_required") {
        "security Plan is blocked by an interrupted App operation; run `shine app recover` to review and resolve it"
    } else if diagnostics.contains("shell_recovery_required")
        || diagnostics.contains("shell_profile_recovery_required")
    {
        "security Plan is blocked by an interrupted Shell operation; run `shine shell recover` to review and resolve it"
    } else if diagnostics.contains("sys_recovery_required") {
        "security Plan is blocked by an interrupted Sys operation; run `shine sys recover` to review and resolve it"
    } else if diagnostics.contains("sys_recovery_receipt_conflict") {
        "Sys recovery is blocked because Sys ownership receipts conflict with the interrupted operation; resources and the operation journal were preserved"
    } else if diagnostics.contains("sys_recovery_resource_changed") {
        "Sys recovery is blocked because a managed Sys resource changed after the interrupted operation; the resource and operation journal were preserved"
    } else if diagnostics.contains("shell_recovery_launcher_changed") {
        "Shell recovery is blocked because a transaction-created launcher changed after the interrupted operation; the launcher and operation journal were preserved"
    } else if diagnostics.contains("shell_recovery_receipt_conflict") {
        "Shell recovery is blocked because Shell ownership receipts conflict with the interrupted operation; launchers and the operation journal were preserved"
    } else if diagnostics.contains("app_recovery_user_modified") {
        "App recovery is blocked because a managed file changed after the interrupted operation; the file and operation journal were preserved"
    } else if diagnostics.contains("app_recovery_backup_state_changed") {
        "App recovery is blocked because the managed destination or its backup changed after the interrupted operation; both paths and the operation journal were preserved"
    } else if diagnostics.contains("app_recovery_rollback_state_changed") {
        "App recovery is blocked because the managed destination or update rollback material changed after the interrupted operation; both paths and the operation journal were preserved"
    } else if diagnostics.contains("app_recovery_receipt_conflict") {
        "App recovery is blocked because App ownership receipts conflict with the interrupted operation; managed paths and the operation journal were preserved"
    } else if diagnostics.contains("app_recovery_opaque_action") {
        "App recovery is blocked because the interrupted operation contains an action that cannot be rolled back automatically; no changes were made"
    } else if diagnostics.contains("app_backup_restore_unavailable") {
        "Backup restoration requires the installed file and its recorded backup. Recover the missing file at its recorded path, then retry."
    } else if diagnostics.contains("app_admin_json_handoff_unsupported") {
        ADMIN_JSON_HANDOFF_NOTICE
    } else if diagnostics.contains("app_relocation_unsupported") {
        "This static App move has no supported relocation action. Uninstall the old installation before installing at the new destination."
    } else if diagnostics.contains("app_strategy_json_key_occupied") {
        "A newly declared JSON setting requires ownership review. Review the App install or upgrade before refreshing."
    } else if diagnostics.contains("app_strategy_backup_requires_restore") {
        "Uninstall the App to restore its original backup before installing the JSON merge preset."
    } else if diagnostics.contains("app_rollback_ownership_conflict") {
        "An App destination overlaps a reserved rollback path. Review the preset destinations and installation records."
    } else if diagnostics.contains("shine_state_reserved") {
        "This path is reserved for Shine state. Choose a different target path."
    } else if diagnostics.contains("shell_output_reserved") {
        "Shine's rendered/shell directory is reserved for Shell. Choose a different target path."
    } else if diagnostics.contains("shell_snapshot_unverified") {
        "Shine cannot verify the installed Shell snapshot. Check the original source, then back up and move the affected installed/shell/<category> directory aside before reinstalling."
    } else if diagnostics.contains("shell_cache_unverified") {
        "Shine cannot verify ownership of an existing Shell preset. Select the source explicitly with SHINE_PRESETS or move the conflicting files aside before retrying."
    } else if diagnostics.contains("shell_cache_ownership_conflict") {
        "Shell cache changes overlap an App or Sys file or transaction path. Review those installation and recovery records before retrying."
    } else if diagnostics.contains("app_cache_overlay_conflict") {
        "App cache writes overlap the preset overlay. Move the overlay outside the cache before retrying."
    } else if diagnostics.contains("app_destination_inside_cache") {
        "App destination is inside a disposable Shine cache. Change dest to a directory outside the App and Shell caches."
    } else if diagnostics.contains("app_cache_ownership_conflict") {
        "App cache changes overlap an App destination, backup or rollback path. Review the installation with its original preset source."
    } else if diagnostics.contains("app_file_directory_conflict") {
        "An App file, backup or rollback path is also required as a directory. Choose non-overlapping targets."
    } else if diagnostics.contains("app_path_alias_conflict") {
        "App paths alias the same file or transaction path. Review the preset destinations and installation records."
    } else if diagnostics.contains("shell_profile_rollback_occupied") {
        "A Shell profile needs updating, but its rollback path is occupied. Inspect the rollback file before retrying."
    } else if diagnostics.contains("sys_profile_owner_missing") {
        "Sys startup files remain without a verified owner. Inspect the generated scripts and startup blocks before retrying."
    } else if diagnostics.contains("sys_profile_configuration_conflict") {
        "This account already has a Sys owner. Run shine sys detach from that runtime first. If the directory was removed, review shine sys detach here."
    } else if diagnostics.contains("sys_profile_rollback_occupied") {
        "A Sys startup file needs updating, but its rollback path is occupied. Inspect the rollback file before retrying."
    } else if diagnostics.contains("sys_shell_profile_ownership_conflict") {
        "Shell profile changes overlap a Sys-managed file or pending transaction. Review the Sys installation and recovery records before retrying."
    } else if diagnostics.contains("app_shell_profile_ownership_conflict") {
        "Shell profile changes overlap an App-managed file or transaction path. Review the App installation records before retrying."
    } else if diagnostics.contains("app_sys_file_ownership_conflict") {
        "App and Sys claim overlapping file or transaction paths. Review the destinations and installation records before retrying."
    } else if diagnostics.contains("sys_observation_failed") {
        "Managed Sys checks are incomplete. Inspect the blocked item with shine sys info <ITEM> before retrying."
    } else if diagnostics.contains("sys_backup_requires_target") {
        shine_core::runtime::ManagedFileReceipt::BACKUP_REQUIRES_TARGET
    } else if diagnostics.contains("sys_file_ownership_conflict") {
        "Managed items claim overlapping file or transaction paths. Review their destinations and installation records before retrying."
    } else if diagnostics.contains("app_strategy_unowned_json") {
        "The installed receipt covers only selected JSON keys. Preserve the other settings before switching this destination to whole-file copy."
    } else if diagnostics.contains("app_json_receipt_with_backup") {
        "The installed JSON merge receipt also claims a whole-file backup. Inspect the original backup and destination before repairing the receipt."
    } else if diagnostics.contains("app_strategy_privilege_changed") {
        "Cannot switch App file strategies and administrator requirements together. Restore the original administrator requirements before retrying."
    } else if diagnostics.contains("app_json_destination_invalid") {
        "App JSON merge blocked. Back up the existing file and check that it contains a valid JSON object."
    } else if diagnostics.contains("app_recreation_privilege_changed") {
        "Cannot restore a missing App file or managed keys with changed administrator requirements. Restore the original preset permissions before retrying."
    } else if diagnostics.contains("app_personal_receipt_requires_upgrade") {
        "Only personal settings remain. Run `shine upgrade app/<category>` to update the installation record without creating a file."
    } else if diagnostics.contains("app_backup_occupied") {
        "security Plan is blocked because the App backup path already exists or is reserved by another resource; check the preset destinations and installation receipts"
    } else if diagnostics.contains("app_copy_destination_not_regular") {
        "App copy blocked. The destination must be a regular file. Symbolic links and directories are preserved."
    } else if diagnostics.contains("app_json_destination_not_regular") {
        "App JSON merge blocked. The destination must be a regular file. Symbolic links and directories are preserved."
    } else if diagnostics.contains("app_backup_source_not_regular") {
        "security Plan is blocked because backup-aware App creation requires an unowned regular file; the destination was preserved"
    } else if diagnostics.contains("app_update_rollback_occupied") {
        "security Plan is blocked because the App update rollback path already exists; the destination and existing rollback material were preserved"
    } else {
        return None;
    };
    Some(message)
}

pub(crate) async fn legacy_removal(
    config: &Config,
    request: &SysManagedPlanRequest,
) -> Result<bool> {
    if request.operation == shine_core::lifecycle::LifecycleOperation::Uninstall
        && let Some(id) = &request.target
    {
        return Ok(
            shine_core::runtime::SysRunManifest::inspect(&RealHost, config.shine_dir())
                .await?
                .unique_entry(&request.os_id, id)?
                .is_some_and(|e| e.legacy_file().is_some()),
        );
    }
    Ok(false)
}

async fn runtime_for_requests(
    config: &Config,
    requests: &[LifecyclePlanRequest],
    sys_records_only: bool,
) -> Result<CoreRuntime<RealHost>> {
    if sys_records_only {
        return crate::core_runtime::sys_records(config).await;
    }
    if requests
        .iter()
        .all(LifecyclePlanRequest::permits_missing_sources)
    {
        crate::core_runtime::from_config_for_cleanup(config).await
    } else {
        crate::core_runtime::from_config(config).await
    }
}

pub(crate) async fn prepare_runtime(
    config: &Config,
    reviewed: &ReviewedLifecyclePlan,
) -> Result<CoreRuntime<RealHost>> {
    let revision = verified_config(
        config,
        reviewed.runtime_identity.clone(),
        reviewed.sys_records_only,
    )
    .await?
    .revision;
    let runtime = reviewed.request.configure_runtime(
        runtime_for_requests(
            config,
            std::slice::from_ref(&reviewed.request),
            reviewed.sys_records_only,
        )
        .await?,
    );
    let trusted = shine_core::frontend::FrontendService::new(runtime)
        .with_configuration_revision(Some(revision))
        .into_trusted();
    let trusted = trusted.with_approved_code(&reviewed.approved);
    trusted
        .validate_approved(&reviewed.approved)
        .await
        .map_err(shine_core::frontend::FrontendServiceError::into_source)?;
    Ok(trusted.into_runtime())
}

pub(crate) async fn execute_reviewed(
    config: &Config,
    runtime: CoreRuntime<RealHost>,
    reviewed: ReviewedLifecyclePlan,
    options: shine_core::frontend::ExecutionOptions,
    observer: &mut impl shine_core::runtime::RuntimeObserver,
    interaction: &mut impl shine_core::runtime::RuntimeInteraction,
) -> Result<shine_core::frontend::OperationDetails> {
    let verified = verified_config(
        config,
        reviewed.runtime_identity.clone(),
        reviewed.sys_records_only,
    )
    .await?;
    let check = configuration::apply_inputs(
        config,
        &runtime,
        &reviewed.request,
        verified.inputs,
        reviewed.has_upgrade_action.then(|| {
            configuration::UpgradeStart::new(
                reviewed.approved.upgrade_observation(&runtime),
                reviewed.pending,
            )
        }),
    )
    .await?;
    let runtime = runtime.with_configuration_check(check);
    let trusted = shine_core::frontend::FrontendService::new(runtime)
        .with_configuration_revision(Some(verified.revision))
        .into_trusted();
    let execution = trusted
        .apply(
            reviewed.approved,
            options,
            observer,
            interaction,
            &mut Vec::new(),
        )
        .await
        .map_err(shine_core::frontend::FrontendServiceError::into_source)?;
    Ok(execution.details)
}

fn confirmation_prompt(planned: &[(LifecyclePlanRequest, PlanV1)]) -> String {
    if !planned.is_empty()
        && planned
            .iter()
            .all(|(_, plan)| plan.operation == shine_core::plan::PlanOperationV1::Upgrade)
    {
        let confirmations = planned
            .iter()
            .flat_map(|(_, plan)| &plan.code_boundaries)
            .filter(|entry| {
                entry.source == CodeSourceV2::ExternalOrOverlay
                    && entry.trust == shine_core::plan::CodeTrustStateV2::OperationConfirmation
            })
            .map(|entry| entry.target.as_str())
            .collect::<std::collections::BTreeSet<_>>();
        return match confirmations.len() {
            0 => "Apply this upgrade?".into(),
            1 => format!(
                "Apply this upgrade and authorize external code for {} this time only?",
                crate::output::escape_controls(confirmations.first().expect("one target"))
            ),
            count => format!(
                "Apply this upgrade and authorize the listed external code requiring approval ({count} targets) this time only?"
            ),
        };
    }
    if render_install_summary(planned).is_some() {
        return "Apply?".into();
    }
    if planned.iter().any(|(_, plan)| {
        plan.code_boundaries
            .iter()
            .any(|boundary| boundary.source == CodeSourceV2::ExternalOrOverlay)
    }) {
        "Apply this Plan and authorize its listed external code for this operation only?".into()
    } else {
        "Apply this Plan?".into()
    }
}

pub(crate) fn planning_input_versions(config: &Config) -> PlanningInputVersions {
    let mut versions = PlanningInputVersions::default();
    for (name, value) in &config.env {
        let identity = format!("config-sha256:{}", hex_digest(value.as_bytes()));
        versions.insert_secret_version(name, OpaqueSecretVersion::new(identity.clone()));
        if let Some(base) = name.strip_suffix("_SECRET") {
            versions.insert_secret_version(base, OpaqueSecretVersion::new(identity));
        }
    }
    versions
}

pub(crate) fn print_sys_profile_preview(plan: &PlanV1) -> Result<()> {
    for line in render_plan_lines(plan, "preview")? {
        println!("{line}");
    }
    ensure_preview_ready(plan)
}

pub(crate) fn app_preview_error(error: anyhow::Error) -> anyhow::Error {
    if let Some(blocked) = error.downcast_ref::<shine_core::runtime::BlockedAppPreview>()
        && let Err(reason) = ensure_preview_ready(&blocked.0)
    {
        return reason;
    }
    error
}

pub(crate) fn ensure_preview_ready(plan: &PlanV1) -> Result<()> {
    if !plan.is_ready() {
        let diagnostics = plan
            .steps
            .iter()
            .flat_map(|step| step.diagnostic_codes.iter().cloned())
            .collect();
        let mut reason = blocked_plan_error(&[plan], &diagnostics);
        // A blocked upgrade can stop in --skip-admin selection, before normal rendering.
        if plan.operation == shine_core::plan::PlanOperationV1::Upgrade {
            for line in render_compact_steps(plan) {
                reason.push('\n');
                reason.push_str(&line);
            }
        }
        bail!(reason);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::classification::{is_routine_cache_maintenance, is_stale_app_preservation};
    use super::*;
    use shine_core::lifecycle::LifecycleOperation;
    use shine_core::plan::{
        CodeEntryKindV2, CodeTargetRoleV2, CodeTimingV2, CodeTrustStateV2, FilesystemAccessV1,
        NetworkScopeV1, PermissionV1,
    };
    use shine_core::plan::{PermissionSetV1, PlanInputsV1, PlanStepV1, SnapshotDigestV1};

    #[allow(clippy::await_holding_lock)]
    #[tokio::test(flavor = "current_thread")]
    async fn user_approval_rechecks_layer_inputs_before_preparation_and_apply() {
        let guard = crate::test_support::env_lock();
        let root = crate::test_support::make_temp_dir("shine-layer-review").await;
        let state = root.join("state");
        std::fs::create_dir_all(state.join("presets")).unwrap();
        std::env::set_current_dir(&root).unwrap();
        // SAFETY: the shared environment guard is held for the entire test.
        unsafe {
            std::env::set_var("SHINE_CONFIG_DIR", &state);
            std::env::remove_var("SHINE_PRESETS");
        }
        std::fs::write(state.join("config.toml"), "presets_overlay_git='fixture'\n").unwrap();
        let env = state.join("shine.env.toml");
        let overlay = state.join("overlay");
        let config = Config::load_user_read_only().await.unwrap();
        let reviewed = review_plans(&config, [shell_upgrade_request(None)], true)
            .await
            .unwrap()
            .remove(0);
        std::fs::write(root.join("shine.config.toml"), "[broken").unwrap();
        let runtime = prepare_runtime(&config, &reviewed).await.unwrap();
        std::fs::write(&env, "TOKEN='PRIVATE_INPUT_CANARY'").unwrap();
        let error = prepare_runtime(&config, &reviewed)
            .await
            .err()
            .expect("new user Env");
        assert!(
            error.to_string().contains("configuration changed"),
            "{error:#}"
        );
        assert!(!format!("{error:#}").contains("PRIVATE_INPUT_CANARY"));
        let fresh = Config::load_user_read_only().await.unwrap();
        assert!(prepare_runtime(&fresh, &reviewed).await.is_err());
        std::fs::remove_file(&env).unwrap();
        std::fs::create_dir(&overlay).unwrap();
        let error = execute_reviewed(
            &config,
            runtime,
            reviewed,
            Default::default(),
            &mut shine_core::runtime::NullObserver,
            &mut crate::presentation::TerminalInteraction,
        )
        .await
        .err()
        .expect("newly active managed overlay");
        assert!(
            error.to_string().contains("configuration changed"),
            "{error:#}"
        );
        let config = Config::load_user_read_only().await.unwrap();
        let reviewed = review_plans(&config, [app_upgrade_request(None)], true)
            .await
            .unwrap()
            .remove(0);
        std::fs::write(overlay.join("shine.env.toml"), "TOKEN='overlay'").unwrap();
        assert!(prepare_runtime(&config, &reviewed).await.is_err());
        assert!(!state.join("shell-lifecycle.lock").exists());
        drop(guard);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    async fn approved_app_install_rejects_a_new_subscription_in_an_env_file() {
        let root = crate::test_support::make_temp_dir("shine-app-install-env-review").await;
        let mut config = Config::new_for_test(&root);
        config.is_external_presets = true;
        let preset = root.join("presets/app/demo");
        std::fs::create_dir_all(&preset).unwrap();
        std::fs::write(
            preset.join("shine.toml"),
            r#"dest = '~/.config/demo'
[[files]]
source = 'subscription.conf'
generator = { script = 'gen.ts', runtime = 'bun', env = [{ source = 'SUBSCRIPTION_URL', sensitivity = 'secret' }], when_env = 'SUBSCRIPTION_URL' }
"#,
        )
        .unwrap();
        std::fs::write(preset.join("subscription.conf"), "fallback").unwrap();
        std::fs::write(preset.join("gen.ts"), "throw new Error('must not run');").unwrap();
        let env_file = root.join("shine.env.toml");
        config.config_inputs.push(
            crate::config::ConfigInput::capture(&env_file)
                .await
                .unwrap(),
        );
        let request = LifecyclePlanRequest::app(
            AppPlanRequest {
                operation: LifecycleOperation::Install,
                target: Some("demo".into()),
                force: false,
                purge: false,
                prune_stale: false,
                adopt_json_keys: Default::default(),
                input_versions: PlanningInputVersions::default(),
            },
            &config,
        );
        let reviewed = review_plans(&config, [request], true)
            .await
            .unwrap()
            .remove(0);
        let runtime = prepare_runtime(&config, &reviewed).await.unwrap();
        std::fs::write(
            &env_file,
            "SUBSCRIPTION_URL = 'https://example.invalid/sub'\n",
        )
        .unwrap();
        let error = execute_reviewed(
            &config,
            runtime,
            reviewed,
            Default::default(),
            &mut shine_core::runtime::NullObserver,
            &mut crate::presentation::TerminalInteraction,
        )
        .await
        .err()
        .expect("the approved install used a stale environment");
        assert!(
            error.to_string().contains("configuration changed"),
            "{error:#}"
        );
        assert!(!root.join(".config/demo/subscription.conf").exists());
        assert!(!root.join("app-manifest.toml").exists());
        std::fs::remove_dir_all(root).unwrap();
    }

    fn plan_inputs(preset: &str, state: &str) -> PlanInputsV1 {
        PlanInputsV1 {
            preset: digest(preset),
            state: digest(state),
        }
    }

    fn app_upgrade_request(target: Option<&str>) -> LifecyclePlanRequest {
        LifecyclePlanRequest::App(AppPlanRequest {
            operation: LifecycleOperation::Upgrade,
            target: target.map(str::to_owned),
            force: false,
            purge: false,
            prune_stale: false,
            adopt_json_keys: Default::default(),
            input_versions: PlanningInputVersions::default(),
        })
    }

    fn shell_upgrade_request(target: Option<&str>) -> LifecyclePlanRequest {
        LifecyclePlanRequest::Shell(ShellPlanRequest {
            operation: LifecycleOperation::Upgrade,
            target: target.map(str::to_owned),
            force: false,
            purge: false,

            input_versions: PlanningInputVersions::default(),
        })
    }

    fn digest(label: &str) -> shine_core::plan::SnapshotDigestV1 {
        let mut builder = SnapshotDigestV1::builder("test");
        builder.add_observation(label, b"value").unwrap();
        builder.finish()
    }

    async fn built_in_shell_install_plan(target: &str) -> (ShellPlanRequest, PlanV1) {
        use shine_core::runtime::{
            InMemoryHost, RuntimeContext, RuntimePlatform, capture_embedded_preset_snapshot,
        };
        let home = std::env::temp_dir().join(format!("shine-{target}-review"));
        let mut context = RuntimeContext::isolated(
            home.clone(),
            home.join(".shine"),
            home.join(".shine/presets"),
            home.join(".shine/bin"),
            RuntimePlatform::Linux,
        );
        context.shell = shine_core::runtime::ShellType::Bash;
        context.shell_config_paths = vec![home.join(".bashrc")];
        let runtime = CoreRuntime::new(
            InMemoryHost::new(),
            context,
            capture_embedded_preset_snapshot(crate::core_runtime::embedded_preset_files()),
        );
        let request = ShellPlanRequest {
            operation: LifecycleOperation::Install,
            target: Some(target.into()),
            force: false,
            purge: false,
            input_versions: PlanningInputVersions::default(),
        };
        let plan = runtime.plan_shells(request.clone()).await.unwrap();
        assert!(plan.is_ready());
        (request, plan)
    }

    #[tokio::test]
    async fn built_in_utils_review_is_concise_without_changing_approval() {
        let (request, plan) = built_in_shell_install_plan("utils").await;
        assert_eq!(plan.code_boundaries.len(), 3);
        assert!(plan.code_boundaries.iter().all(|entry| {
            entry.source == CodeSourceV2::ShineDistribution
                && entry.trust == CodeTrustStateV2::Distribution
                && entry.timing == CodeTimingV2::DeliverForLater
        }));
        assert!(plan.author_capabilities.contains(&PermissionV1::Command {
            program: "shine".into(),
        }));
        let before = serde_json::to_value(&plan).unwrap();
        let fingerprint = plan.fingerprint().unwrap();
        let planned = vec![(LifecyclePlanRequest::Shell(request), plan)];
        let compact = render_compact_plan_lines(&planned, "config")
            .unwrap()
            .join("\n");
        assert_eq!(
            format!("{compact}\n{} [y/N]", confirmation_prompt(&planned)),
            "Install · utils\n  Source       built-in · Shine distribution\n  Commands     copyfile, shine-env-export, shine-theme-sync\n  Changes      install 3 commands; update shell integration and ~/.bashrc\n  Backup       ~/.bashrc\n\nApply? [y/N]"
        );
        let verbose = render_plan_lines(&planned[0].1, "config")
            .unwrap()
            .join("\n");
        for expected in [
            "Author capability statement",
            "command shine",
            "unrestricted effects",
            "shell_cache_replace_transaction",
            "Fingerprint",
        ] {
            assert!(verbose.contains(expected), "missing {expected}: {verbose}");
        }
        assert_eq!(serde_json::to_value(&planned[0].1).unwrap(), before);
        assert_eq!(planned[0].1.fingerprint().unwrap(), fingerprint);

        for exception in [
            "external",
            "execute",
            "shared",
            "privilege",
            "unknown",
            "missing-provenance",
            "conflicting-provenance",
            "blocked",
            "force",
        ] {
            let mut exceptional = planned.clone();
            let plan = &mut exceptional[0].1;
            match exception {
                "external" => {
                    plan.code_boundaries[0].source = CodeSourceV2::ExternalOrOverlay;
                    plan.code_boundaries[0].trust = CodeTrustStateV2::OperationConfirmation;
                }
                "execute" => plan.code_boundaries[0].timing = CodeTimingV2::ExecuteNow,
                "shared" => {
                    plan.code_boundaries[0].target_role = CodeTargetRoleV2::SharedResourceAffected
                }
                "privilege" => {
                    plan.permissions
                        .required
                        .insert(PermissionV1::Administrator);
                }
                "unknown" => plan.steps[0].diagnostic_codes.push("future_warning".into()),
                "missing-provenance" => plan.filesystem_review.clear(),
                "conflicting-provenance" => {
                    let mut conflicting = plan.filesystem_review[0].clone();
                    conflicting.purpose = if conflicting.purpose
                        == shine_core::plan::FilesystemPurposeV1::UserTarget
                    {
                        shine_core::plan::FilesystemPurposeV1::Maintenance
                    } else {
                        shine_core::plan::FilesystemPurposeV1::UserTarget
                    };
                    plan.filesystem_review.push(conflicting);
                }
                "blocked" => plan.steps[0].action = PlanActionV1::Blocked,
                "force" => {
                    let LifecyclePlanRequest::Shell(request) = &mut exceptional[0].0 else {
                        unreachable!()
                    };
                    request.force = true;
                }
                _ => unreachable!(),
            }
            let before = serde_json::to_value(&exceptional[0].1).unwrap();
            assert!(
                render_install_summary(&exceptional).is_none(),
                "{exception}"
            );
            assert!(
                render_compact_plan_lines(&exceptional, "config").unwrap()[0]
                    .contains("Security Plan")
            );
            assert_eq!(serde_json::to_value(&exceptional[0].1).unwrap(), before);
        }
    }

    #[tokio::test]
    async fn built_in_image_tools_review_summarizes_plain_environment_without_changing_approval() {
        use shine_core::plan::EnvironmentSensitivityV1;
        let (request, plan) = built_in_shell_install_plan("image-tools").await;
        let before = serde_json::to_value(&plan).unwrap();
        let fingerprint = plan.fingerprint().unwrap();
        let planned = vec![(LifecyclePlanRequest::Shell(request), plan)];
        let compact = render_compact_plan_lines(&planned, "config")
            .unwrap()
            .join("\n");
        assert_eq!(
            format!("{compact}\n{} [y/N]", confirmation_prompt(&planned)),
            "Install · image-tools\n  Source       built-in · Shine distribution\n  Commands     img-compress, img-convert, img-resize\n  Changes      install 3 commands; update shell integration and ~/.bashrc\n  Environment  IMAGE_MAX_HEIGHT, IMAGE_MAX_WIDTH, IMAGE_QUALITY\n  Backup       ~/.bashrc\n\nApply? [y/N]"
        );
        let verbose = render_plan_lines(&planned[0].1, "config")
            .unwrap()
            .join("\n");
        for name in ["IMAGE_MAX_HEIGHT", "IMAGE_MAX_WIDTH", "IMAGE_QUALITY"] {
            assert!(verbose.contains(name), "{verbose}");
        }
        assert!(verbose.contains("plain"), "{verbose}");
        assert_eq!(serde_json::to_value(&planned[0].1).unwrap(), before);
        assert_eq!(planned[0].1.fingerprint().unwrap(), fingerprint);

        // A plain variable must not hide a secret requirement with the same name,
        // or allow unrelated capabilities into the summary.
        for permission in [
            PermissionV1::Environment {
                name: "IMAGE_QUALITY".into(),
                sensitivity: EnvironmentSensitivityV1::Secret,
            },
            PermissionV1::Network {
                scope: NetworkScopeV1::Any,
            },
            PermissionV1::Command {
                program: "bun".into(),
            },
        ] {
            let mut exceptional = planned.clone();
            exceptional[0].1.permissions.required.insert(permission);
            let before = serde_json::to_value(&exceptional[0].1).unwrap();
            assert!(render_install_summary(&exceptional).is_none());
            assert!(
                render_compact_plan_lines(&exceptional, "config").unwrap()[0]
                    .contains("Security Plan")
            );
            assert_eq!(confirmation_prompt(&exceptional), "Apply this Plan?");
            assert_eq!(serde_json::to_value(&exceptional[0].1).unwrap(), before);
        }
    }

    #[test]
    fn confirmation_mentions_external_code_only_when_listed() {
        use shine_core::plan::CodeBoundaryV2;
        let mut planned = vec![(
            LifecyclePlanRequest::AppRecovery,
            filesystem_summary_fixture(),
        )];
        assert_eq!(confirmation_prompt(&planned), "Apply this Plan?");
        planned[0].1.code_boundaries.push(CodeBoundaryV2 {
            target: "shell/test/mytool".into(),
            entry_kind: CodeEntryKindV2::ShellCommand,
            timing: CodeTimingV2::DeliverForLater,
            source: CodeSourceV2::ShineDistribution,
            trust: CodeTrustStateV2::OperationConfirmation,
            unisolated: true,
            target_role: CodeTargetRoleV2::Selected,
            shared_resource: None,
        });
        assert_eq!(confirmation_prompt(&planned), "Apply this Plan?");
        let mut external = planned[0].clone();
        external.1.code_boundaries[0].source = CodeSourceV2::ExternalOrOverlay;
        planned.push(external);
        assert_eq!(
            confirmation_prompt(&planned),
            "Apply this Plan and authorize its listed external code for this operation only?"
        );
    }

    #[test]
    fn absolute_permission_display_preserves_recovery_associations_and_approval() {
        let mut plan = filesystem_summary_fixture();
        // Replace the home target and its associated rollback permission, retaining Core provenance.
        let replace =
            |value: &str| value.replace("home:.zshrc", "absolute:/etc/docker/daemon.json");
        let map_permission = |permission: &PermissionV1| match permission {
            PermissionV1::Filesystem { access, path } => PermissionV1::Filesystem {
                access: *access,
                path: replace(path),
            },
            other => other.clone(),
        };
        plan.permissions.required =
            PermissionSetV1::new(plan.permissions.required.iter().map(map_permission));
        for group in &mut plan.filesystem_review {
            group.target = replace(&group.target);
            group.permissions = PermissionSetV1::new(group.permissions.iter().map(map_permission));
        }
        let fingerprint = plan.fingerprint().unwrap();
        let permissions = plan.permissions.required.clone();
        let compact = render_compact_permissions(&plan).join("\n");
        assert!(compact.contains("- /etc/docker/daemon.json"));
        assert!(compact.contains("backups for /etc/docker/daemon.json"));
        let verbose = render_plan_lines(&plan, "config").unwrap().join("\n");
        assert!(verbose.contains("filesystem remove /etc/docker/daemon.json"));
        assert!(!verbose.contains("absolute:"));
        assert_eq!(plan.permissions.required, permissions);
        assert_eq!(plan.fingerprint().unwrap(), fingerprint);
    }

    #[test]
    fn unrestricted_opaque_code_permission_has_human_readable_output() {
        let permission = PermissionV1::OpaqueCode {
            scope: shine_core::plan::OpaqueCodeScopeV1::Unrestricted,
        };

        assert_eq!(
            permission_group(&permission),
            (
                "opaque Preset code".to_string(),
                "unrestricted effects".to_string()
            )
        );
        assert_eq!(
            permission_name(&permission),
            "opaque Preset code with unrestricted effects"
        );
    }

    pub(in crate::lifecycle_plan) fn bootstrap_display_plan() -> PlanV1 {
        use shine_core::plan::{PermissionResolutionV1, PlanOperationV1, PlanPermissionScopeV1};
        let scopes = vec![
            (
                Some("sys/rust"),
                vec![
                    PermissionV1::Command {
                        program: "curl".into(),
                    },
                    PermissionV1::Network {
                        scope: NetworkScopeV1::Any,
                    },
                ],
            ),
            (
                Some("sys/fzf"),
                vec![
                    PermissionV1::Command {
                        program: "apt-get".into(),
                    },
                    PermissionV1::Administrator,
                ],
            ),
            (
                Some("sys/profile"),
                vec![PermissionV1::Filesystem {
                    access: FilesystemAccessV1::Write,
                    path: "home:.bashrc".into(),
                }],
            ),
            (
                None,
                vec![PermissionV1::Filesystem {
                    access: FilesystemAccessV1::Write,
                    path: "shine:sys-manifest.toml".into(),
                }],
            ),
        ]
        .into_iter()
        .map(|(target, required)| {
            let required = PermissionSetV1::new(required);
            PlanPermissionScopeV1 {
                target: target.map(str::to_string),
                permissions: PermissionResolutionV1::resolve(
                    required.clone(),
                    &required,
                    Vec::<String>::new(),
                ),
            }
        })
        .collect::<Vec<_>>();
        let required = PermissionSetV1::new(
            scopes
                .iter()
                .flat_map(|scope| scope.permissions.required.iter().cloned()),
        );
        let mut plan = PlanV1::new(
            PlanOperationV1::SysBootstrap,
            plan_inputs("preset", "state"),
            vec![
                PlanStepV1::new("sys/rust", Some("bootstrap"), PlanActionV1::Execute),
                PlanStepV1::new("sys/fzf", Some("bootstrap"), PlanActionV1::Update),
                PlanStepV1::new("sys/profile", Some("bash"), PlanActionV1::Update)
                    .with_diagnostic_code("sys_bootstrap_profile_recovery_unsupported"),
            ],
            required.clone(),
            &required,
            Vec::<String>::new(),
        );
        plan.permission_scopes = scopes;
        plan.author_capabilities = PermissionSetV1::default();
        plan
    }

    // Ubuntu's full selection contains absolute Unix detection paths. InMemoryHost
    // isolates I/O, but PathBuf still uses the compiled host's path grammar.
    #[cfg(unix)]
    #[tokio::test]
    async fn bootstrap_renderer_uses_embedded_ubuntu_permission_provenance() {
        assert_embedded_bootstrap_permission_provenance("ubuntu").await;
    }

    #[tokio::test]
    async fn bootstrap_renderer_uses_embedded_windows_permission_provenance() {
        assert_embedded_bootstrap_permission_provenance("windows").await;
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn bootstrap_renderer_uses_embedded_macos_permission_provenance() {
        assert_embedded_bootstrap_permission_provenance("macos").await;
    }

    async fn assert_embedded_bootstrap_permission_provenance(os_id: &str) {
        use shine_core::runtime::{
            InMemoryHost, RuntimeContext, RuntimePlatform, capture_embedded_preset_snapshot,
        };
        let (platform, shell, profile, package_command, administrator, runtime_permissions) =
            match os_id {
                "ubuntu" => (
                    RuntimePlatform::Linux,
                    shine_core::runtime::ShellType::Bash,
                    ".bashrc",
                    "apt-get",
                    true,
                    2,
                ),
                "windows" => (
                    RuntimePlatform::Windows,
                    shine_core::runtime::ShellType::PowerShell,
                    "Documents/PowerShell/Microsoft.PowerShell_profile.ps1",
                    "winget",
                    false,
                    0,
                ),
                "macos" => (
                    RuntimePlatform::Macos,
                    shine_core::runtime::ShellType::Zsh,
                    ".zshrc",
                    "brew",
                    false,
                    2,
                ),
                _ => unreachable!("unsupported test platform"),
            };
        let home = std::env::temp_dir().join(format!("shine-bootstrap-render-{os_id}"));
        let mut context = RuntimeContext::isolated(
            home.clone(),
            home.join(".shine"),
            home.join(".shine/presets"),
            home.join(".shine/bin"),
            platform,
        );
        context.shell = shell;
        context.shell_config_paths = vec![home.join(profile)];
        let runtime = CoreRuntime::new(
            InMemoryHost::new(),
            context,
            capture_embedded_preset_snapshot(crate::core_runtime::embedded_preset_files()),
        );
        let loaded = runtime.load_sys_preset(os_id).await.unwrap();
        let items = loaded
            .manifest
            .profiles
            .get("recommended")
            .unwrap()
            .items
            .clone();
        let plan = runtime
            .plan_sys_bootstrap(SysBootstrapPlanRequest {
                os_id: os_id.into(),
                item_ids: items.clone(),
                sys_shell: <&str>::from(shell).to_string(),
                input_versions: PlanningInputVersions::default(),
            })
            .await
            .unwrap();
        assert!(plan.is_ready());
        let before = serde_json::to_value(&plan).unwrap();
        let fingerprint = plan.fingerprint().unwrap();
        let rendered = render_bootstrap_plan_lines(&plan, "missing", false)
            .unwrap()
            .join("\n");
        assert!(!rendered.contains("Author capability statement"));
        assert!(!rendered.contains("unisolated code"));
        assert!(!rendered.contains("unrestricted effects"));
        assert!(rendered.contains("Shared changes"));
        assert!(rendered.contains("Installation state and recovery files"));
        assert!(!rendered.contains("shine:sys-manifest.toml"));
        let detailed = render_bootstrap_plan_lines(&plan, "missing", true)
            .unwrap()
            .join("\n");
        assert_eq!(serde_json::to_value(&plan).unwrap(), before);
        assert_eq!(plan.fingerprint().unwrap(), fingerprint);
        assert!(rendered.contains("#   Item"), "{rendered}");
        assert_eq!(
            rendered.matches("distribution trust").count(),
            1,
            "{rendered}"
        );
        assert!(rendered.contains("Profile code is delivered for later execution/source"));
        assert_eq!(rendered.matches("Recovery is unsupported").count(), 1);
        if os_id == "ubuntu" {
            assert_eq!(
                rendered,
                r"Security Plan · sys-bootstrap
  12 bootstrap items · 1 profile configuration

  Attention
    ! Administrator access required: neovim, fzf, docker
    ! Unrestricted network access required: neovim, fzf
    ! docker: Installer may remove declared conflicting packages and their dependents; package rollback is unsupported
    ! Profile configuration: Recovery is unsupported for this profile step
  Code execution and trust
    built-in · distribution trust
      Bootstrap code executes during this operation · all 12 bootstrap items
      Profile code is delivered for later execution/source · atuin, bat, eza, fzf, rust, starship, yazi, zoxide

  Bootstrap items
    #   Item         Installation  Commands        Execute
    01  rust         run           bash, rustup    preset:install/rust.sh
    02  neovim       run           apt-get, nvim   —
    03  astronvim    run           bash            preset:install/astronvim.sh
    04  atuin        run           atuin, bash     preset:install/atuin.sh
    05  yazi         run           bash, yazi      preset:install/yazi.sh
    06  starship     run           bash, starship  preset:install/starship.sh
    07  zoxide       run           bash, zoxide    preset:install/zoxide.sh
    08  zsh-vi-mode  run           bash            preset:install/zsh-vi-mode.sh
    09  fzf          run           apt-get, fzf    —
    10  bat          run           bash, bat       preset:install/bat.sh
    11  eza          run           bash, eza       preset:install/eza.sh
    12  docker       run           bash            preset:install/docker.sh

  Profile configuration
    ~  bash
      filesystem write: ~/.bashrc, ~/.zshrc
      Installation state and recovery files · remove/write (1 path)
      Shell integration · remove/write (2 paths)

  Shared changes
    Installation state and recovery files · remove/write (2 paths)
  Use --verbose for all paths, identities and diagnostic codes."
            );
        }
        assert_eq!(
            detailed
                .matches(&format!("Shine state/runtime/sys/{os_id}"))
                .count(),
            runtime_permissions
        );
        assert_eq!(detailed.matches("Shine state/sys-manifest.toml").count(), 1);
        for item in &items {
            assert!(
                plan.permission_scopes
                    .iter()
                    .any(|scope| scope.target.as_deref() == Some(&format!("sys/{item}")))
            );
        }
        for item in ["neovim", "fzf"] {
            let scope = plan
                .permission_scopes
                .iter()
                .find(|scope| scope.target.as_deref() == Some(&format!("sys/{item}")))
                .unwrap();
            assert!(scope.permissions.required.contains(&PermissionV1::Command {
                program: package_command.into()
            }));
            assert_eq!(
                scope
                    .permissions
                    .required
                    .contains(&PermissionV1::Administrator),
                administrator,
            );
        }
        assert!(
            runtime
                .host()
                .operations()
                .iter()
                .all(|operation| matches!(operation, shine_core::runtime::HostOperation::Read(_)))
        );
        println!("{rendered}");
    }

    #[test]
    fn dpkg_conflict_removal_is_visible_in_bootstrap_review() {
        let mut plan = bootstrap_display_plan();
        plan.steps[0]
            .diagnostic_codes
            .push("sys_dpkg_conflicts_may_be_removed".into());
        let fingerprint = plan.fingerprint().unwrap();
        for verbose in [false, true] {
            let rendered = render_bootstrap_plan_lines(&plan, "missing", verbose)
                .unwrap()
                .join("\n");
            assert!(
                rendered.contains("may remove declared conflicting packages and their dependents")
            );
            assert!(rendered.contains("package rollback is unsupported"));
        }
        assert_eq!(plan.fingerprint().unwrap(), fingerprint);
    }

    #[test]
    fn pacman_preparation_is_visible_once_in_all_review_layouts_without_mutating_plan() {
        let mut plan = bootstrap_display_plan();
        for step in &mut plan.steps[..2] {
            step.diagnostic_codes
                .push("sys_pacman_existing_database".into());
        }
        let before = plan.fingerprint().unwrap();
        let mut outputs = vec![
            render_bootstrap_plan_lines(&plan, "missing", false).unwrap(),
            render_bootstrap_plan_lines(&plan, "missing", true).unwrap(),
            render_plan_lines(&plan, "missing").unwrap(),
        ];
        assert_eq!(plan.fingerprint().unwrap(), before);
        plan.permission_scopes.clear();
        outputs.push(render_bootstrap_plan_lines(&plan, "missing", false).unwrap());
        for lines in outputs {
            let output = lines.join("\n");
            assert_eq!(
                output
                    .matches("Arch package installation uses the existing pacman database.")
                    .count(),
                1
            );
            assert!(output.contains("pacman -Syu"));
            assert!(output.contains(
                "Native pacman installation does not refresh databases or upgrade the system"
            ));
            assert!(!output.contains("Shine does not refresh"));
            assert!(output.contains("do not use pacman -Sy alone"));
        }
        let other = render_bootstrap_plan_lines(&bootstrap_display_plan(), "missing", false)
            .unwrap()
            .join("\n");
        assert!(!other.contains("pacman -Syu"));
    }

    #[test]
    fn bootstrap_renderer_groups_real_permissions_and_keeps_full_audit_option() {
        let plan = bootstrap_display_plan();
        let before = plan.fingerprint().unwrap();
        let compact = render_bootstrap_plan_lines(&plan, "present:0123456789abcdef", false)
            .unwrap()
            .join("\n");
        let rust = compact.find("01  rust").unwrap();
        let fzf = compact.find("02  fzf").unwrap();
        let profile = compact.find("\n  Profile configuration\n").unwrap();
        let shared = compact.find("Shared changes").unwrap();
        assert!(compact[..rust].contains("Administrator access required"));
        assert!(compact[rust..fzf].contains("curl"));
        assert!(!compact[rust..fzf].contains("apt-get"));
        assert!(compact[fzf..profile].contains("apt-get"));
        assert!(compact[profile..shared].contains("~/.bashrc"));
        assert_eq!(compact.matches("Shine state/sys-manifest.toml").count(), 1);
        assert!(compact.contains("Recovery is unsupported for this profile step"));
        assert!(!compact.contains("sys_bootstrap_profile_recovery_unsupported"));
        assert!(!compact.contains(&before.as_hex()));
        assert!(!compact.contains("Plan identity"));
        let verbose = render_bootstrap_plan_lines(&plan, "present:0123456789abcdef", true)
            .unwrap()
            .join("\n");
        assert!(verbose.contains(&before.as_hex()));
        assert!(verbose.contains("sys_bootstrap_profile_recovery_unsupported"));
        assert_eq!(plan.fingerprint().unwrap(), before);
    }

    #[test]
    fn bootstrap_renderer_keeps_blockers_and_falls_back_for_unattributed_permissions() {
        let mut plan = bootstrap_display_plan();
        plan.steps[0].action = PlanActionV1::Blocked;
        plan.steps[0]
            .diagnostic_codes
            .push("sys_external_code_not_allowed".into());
        plan.permission_scopes[0]
            .permissions
            .uncomputable_codes
            .insert("sys_bootstrap_permission_declaration_missing".into());
        plan.permissions
            .uncomputable_codes
            .insert("sys_bootstrap_permission_declaration_missing".into());
        let output = render_bootstrap_plan_lines(&plan, "missing", false)
            .unwrap()
            .join("\n");
        assert!(output.contains("Plan is blocked"));
        assert!(output.contains("External preset code is not trusted"));
        assert!(output.contains("sys_bootstrap_permission_declaration_missing"));
        plan.permissions.required.insert(PermissionV1::Command {
            program: "unattributed".into(),
        });
        let fallback = render_bootstrap_plan_lines(&plan, "missing", false)
            .unwrap()
            .join("\n");
        assert!(fallback.contains("command unattributed"));
        assert!(fallback.contains(&plan.fingerprint().unwrap().as_hex()));
    }

    #[test]
    fn protected_uninstall_compacts_known_notices_without_changing_review_identity() {
        let plan = PlanV1::new(
            LifecycleOperation::Uninstall,
            plan_inputs("preset", "state"),
            vec![
                PlanStepV1::new("app/demo", Some("config"), PlanActionV1::Preserve)
                    .with_diagnostic_code("app_user_modified"),
                PlanStepV1::new("app/demo", Some("preset-cache"), PlanActionV1::None)
                    .with_diagnostic_code("app_preset_cache_remove"),
            ],
            PermissionSetV1::default(),
            &PermissionSetV1::default(),
            std::iter::empty::<String>(),
        );
        let request = LifecyclePlanRequest::App(AppPlanRequest {
            operation: LifecycleOperation::Uninstall,
            target: Some("demo".into()),
            force: false,
            purge: false,
            prune_stale: false,
            adopt_json_keys: Default::default(),
            input_versions: PlanningInputVersions::default(),
        });
        let before = plan.fingerprint().unwrap();
        let compact = render_compact_plan_lines(&[(request.clone(), plan.clone())], "missing")
            .unwrap()
            .join("\n");
        assert!(compact.contains("app/demo · config: modified, will be preserved"));
        assert!(!compact.contains("preset-cache"));
        assert!(!compact.contains("Required permissions"));
        let verbose = render_plan_lines(&plan, "missing").unwrap().join("\n");
        assert!(verbose.contains("app_user_modified"));
        assert!(verbose.contains("preset-cache"));
        assert!(verbose.contains("Required permissions"));
        assert_eq!(plan.fingerprint().unwrap(), before);
        let mut unknown = plan.clone();
        unknown.steps[1].diagnostic_codes = vec!["future_cache_diagnostic".into()];
        let output = render_compact_plan_lines(&[(request, unknown)], "missing")
            .unwrap()
            .join("\n");
        assert!(output.contains("future_cache_diagnostic"));
    }

    #[test]
    fn lifecycle_review_data_controls_leave_plan_and_fingerprint_intact() {
        use shine_core::plan::EnvironmentSensitivityV1;
        let value = "data\nFORGED\r\t\u{1b}\\literal中文";
        let mut plan = bootstrap_display_plan();
        plan.steps[0].target = format!("sys/{value}");
        plan.permission_scopes[0].target = Some(plan.steps[0].target.clone());
        plan.steps[2].resource = Some(value.into());
        plan.steps[0].diagnostic_codes.push(value.into());
        let permissions = [
            PermissionV1::Filesystem {
                access: FilesystemAccessV1::Write,
                path: format!("home:{value}"),
            },
            PermissionV1::Network {
                scope: NetworkScopeV1::Host(value.into()),
            },
            PermissionV1::Command {
                program: value.into(),
            },
            PermissionV1::Environment {
                name: value.into(),
                sensitivity: EnvironmentSensitivityV1::Secret,
            },
            PermissionV1::System {
                capability: value.into(),
                resource: Some(value.into()),
            },
        ];
        for permission in permissions {
            plan.permissions.required.insert(permission.clone());
            plan.permission_scopes[0]
                .permissions
                .required
                .insert(permission.clone());
            plan.author_capabilities.insert(permission.clone());
            plan.permissions.missing_declarations.insert(permission);
        }
        plan.permissions.uncomputable_codes.insert(value.into());
        plan.code_boundaries.push(shine_core::plan::CodeBoundaryV2 {
            target: value.into(),
            entry_kind: CodeEntryKindV2::SysBootstrapScript,
            timing: CodeTimingV2::ExecuteNow,
            source: CodeSourceV2::ExternalOrOverlay,
            trust: CodeTrustStateV2::MissingOrStale,
            unisolated: true,
            shared_resource: None,
            target_role: CodeTargetRoleV2::Selected,
        });
        let before = serde_json::to_value(&plan).unwrap();
        let fingerprint = plan.fingerprint().unwrap();
        let request = LifecyclePlanRequest::SysBootstrap {
            request: SysBootstrapPlanRequest {
                os_id: "ubuntu".into(),
                item_ids: vec![],
                sys_shell: "bash".into(),
                input_versions: PlanningInputVersions::default(),
            },
            proxy_env: Default::default(),
        };
        let planned = vec![(request, plan.clone())];
        let layouts = [
            render_plan_lines(&plan, "config").unwrap(),
            render_compact_plan_lines(&planned, "config").unwrap(),
            render_upgrade_detailed_plan_lines(&planned, "config").unwrap(),
            render_bootstrap_plan_lines(&plan, "config", false).unwrap(),
            render_bootstrap_plan_lines(&plan, "config", true).unwrap(),
        ];
        for lines in layouts {
            let text = lines.join("\n");
            assert!(!text.contains(['\r', '\t', '\u{1b}']), "{text:?}");
            assert!(
                !text.lines().any(|line| line.starts_with("FORGED")),
                "{text:?}"
            );
            assert!(
                text.contains(r"data\nFORGED\r\t\u{1b}\literal中文"),
                "{text:?}"
            );
            assert!(text.contains("trust missing or stale"));
            assert!(text.to_lowercase().contains("administrator"));
        }
        assert_eq!(serde_json::to_value(&plan).unwrap(), before);
        assert_eq!(plan.fingerprint().unwrap(), fingerprint);
    }

    #[test]
    fn renderer_includes_steps_permissions_and_fingerprint() {
        let permission = PermissionV1::Command {
            program: "demo".to_string(),
        };
        let plan = PlanV1::new(
            LifecycleOperation::Install,
            plan_inputs("preset", "state"),
            vec![
                PlanStepV1::new("app/demo", Some("config"), PlanActionV1::Create),
                PlanStepV1::new("app/demo", Some("generated"), PlanActionV1::Update),
                PlanStepV1::new("app/demo", Some("user"), PlanActionV1::Preserve)
                    .with_diagnostic_code("app_user_modified"),
            ],
            PermissionSetV1::new([permission.clone()]),
            &PermissionSetV1::new([permission]),
            std::iter::empty::<String>(),
        );
        let preset_digest = plan.inputs.preset.as_hex();
        let state_digest = plan.inputs.state.as_hex();
        let fingerprint = plan.fingerprint().unwrap().as_hex();
        let rendered = render_plan_lines(&plan, "missing").unwrap().join("\n");
        assert!(rendered.contains("+ app/demo · config"));
        assert!(rendered.contains("~ app/demo · generated"));
        assert!(rendered.contains("! preserve app/demo · user [app_user_modified]"));
        assert!(rendered.contains("command demo"));
        assert!(rendered.contains(&format!("Preset snapshot  {preset_digest}")));
        assert!(rendered.contains("Config snapshot  missing"));
        assert!(rendered.contains(&format!("State snapshot   {state_digest}")));
        assert!(rendered.contains(&format!("Fingerprint      {fingerprint}")));
        assert!(!rendered.contains('\u{1b}'));
    }

    fn filesystem_summary_fixture() -> PlanV1 {
        use shine_core::plan::{FilesystemPurposeV1, FilesystemReviewGroupV1};
        let mut plan = PlanV1::new(
            LifecycleOperation::Install,
            plan_inputs("preset", "state"),
            vec![PlanStepV1::new(
                "shell/test/mytool",
                None::<String>,
                PlanActionV1::Create,
            )],
            PermissionSetV1::default(),
            &PermissionSetV1::default(),
            std::iter::empty::<String>(),
        );
        for (purpose, target, paths) in [
            (
                FilesystemPurposeV1::UserTarget,
                "home:.zshrc",
                vec!["home:.zshrc"],
            ),
            (
                FilesystemPurposeV1::Installation,
                "shell/test/mytool",
                vec!["shine:bin/mytool"],
            ),
            (
                FilesystemPurposeV1::Recovery,
                "home:.zshrc",
                vec!["home:.zshrc.shine.rollback"],
            ),
            (
                FilesystemPurposeV1::Maintenance,
                "shell/test",
                vec![
                    "shine:installed/shell/.test.shine.stage",
                    "shine:installed/shell/.test.shine.rollback",
                    "shine:installed/shell/test",
                    "shine:shell-operation-journal.toml",
                    "shine:shell-manifest.toml",
                ],
            ),
        ] {
            let permissions = PermissionSetV1::new(paths.into_iter().flat_map(|path| {
                [FilesystemAccessV1::Write, FilesystemAccessV1::Remove].map(|access| {
                    PermissionV1::Filesystem {
                        access,
                        path: path.into(),
                    }
                })
            }));
            for permission in permissions.iter() {
                plan.permissions.required.insert(permission.clone());
            }
            plan.filesystem_review.push(FilesystemReviewGroupV1 {
                purpose,
                target: target.into(),
                permissions,
            });
        }
        plan
    }

    #[test]
    fn permission_summary_controls_preserve_backup_association_and_counts() {
        let mut plan = filesystem_summary_fixture();
        let suffix = "\nFORGED\r\t\u{1b}";
        for group in &mut plan.filesystem_review {
            group.target.push_str(suffix);
            group.permissions =
                PermissionSetV1::new(group.permissions.iter().cloned().map(|permission| {
                    let PermissionV1::Filesystem { access, mut path } = permission else {
                        panic!("filesystem fixture")
                    };
                    path.push_str(suffix);
                    PermissionV1::Filesystem { access, path }
                }));
        }
        plan.permissions.required = PermissionSetV1::new(
            plan.filesystem_review
                .iter()
                .flat_map(|group| group.permissions.iter().cloned()),
        );
        let before = serde_json::to_value(&plan).unwrap();
        let fingerprint = plan.fingerprint().unwrap();
        let compact = render_compact_permissions(&plan).join("\n");
        assert!(!compact.contains(['\r', '\t', '\u{1b}']), "{compact:?}");
        assert!(compact.contains(r"Installed files · shell/test/mytool\nFORGED\r\t\u{1b}"));
        assert!(
            compact.contains(r"remove/write (6 paths; backups for ~/.zshrc\nFORGED\r\t\u{1b})"),
            "{compact:?}"
        );
        assert_eq!(serde_json::to_value(&plan).unwrap(), before);
        assert_eq!(plan.fingerprint().unwrap(), fingerprint);
    }

    #[test]
    fn filesystem_summary_preserves_exact_permissions_and_verbose_details() {
        let plan = filesystem_summary_fixture();
        let fingerprint = plan.fingerprint().unwrap();
        let compact = render_compact_permissions(&plan).join("\n");
        assert!(compact.contains("- ~/.zshrc"));
        assert!(compact.contains("Installed files · shell/test/mytool"));
        assert!(compact.contains("backups for ~/.zshrc"));
        assert!(compact.contains(
            "Installation state and recovery files · remove/write (6 paths; backups for ~/.zshrc)"
        ));
        assert!(!compact.contains(".shine.stage"));
        assert!(!compact.contains("shell-manifest.toml"));
        let full = render_plan_lines(&plan, "missing").unwrap().join("\n");
        for permission in plan.permissions.required.iter() {
            assert!(full.contains(&permission_name(permission)));
        }
        assert_eq!(plan.fingerprint().unwrap(), fingerprint);
    }

    #[test]
    fn stale_source_guidance_never_copies_a_display_escape_as_an_operand() {
        let step = PlanStepV1::new(
            "app/item\nFORGED\r\t\u{1b}",
            Some("preset-cache:config"),
            PlanActionV1::Preserve,
        )
        .with_diagnostic_code("app_stale_source_preserved");
        let lines = render::stale_app_source_guidance(&step, "  ");
        assert_eq!(lines.len(), 2);
        assert!(lines[1].contains("original category argument (copyable command omitted)"));
        assert!(!lines.join("").chars().any(char::is_control));
    }

    #[test]
    fn cache_diagnostics_remain_visible_without_changing_reviewed_plan() {
        let mut plan = filesystem_summary_fixture();
        plan.operation = shine_core::plan::PlanOperationV1::Upgrade;
        plan.steps = vec![
            PlanStepV1::new("shell/demo", Some("preset-cache"), PlanActionV1::Update)
                .with_diagnostic_code("shell_cache_replace_transaction")
                .with_diagnostic_code("future_cache_warning"),
            PlanStepV1::new(
                "app/demo",
                Some("preset-cache:config"),
                PlanActionV1::Preserve,
            )
            .with_diagnostic_code("app_stale_source_preserved")
            .with_diagnostic_code("future_preservation_warning"),
            PlanStepV1::new("app/demo", Some("config"), PlanActionV1::Blocked)
                .with_diagnostic_code("shell_managed_launcher_update_transaction"),
        ];
        let before = serde_json::to_value(&plan).unwrap();
        let fingerprint = plan.fingerprint().unwrap();
        let compact = render_compact_steps(&plan).join("\n");
        assert!(compact.contains("future_cache_warning"));
        assert!(compact.contains("future_preservation_warning"));
        assert!(compact.contains("shell_managed_launcher_update_transaction"));
        assert!(!is_routine_cache_maintenance(&plan.steps[0]));
        assert!(!is_stale_app_preservation(&plan.steps[1]));
        assert_eq!(serde_json::to_value(&plan).unwrap(), before);
        assert_eq!(plan.fingerprint().unwrap(), fingerprint);
    }

    #[test]
    fn compact_steps_hide_routine_codes_but_keep_unknown_diagnostics() {
        let mut plan = filesystem_summary_fixture();
        plan.steps = vec![
            PlanStepV1::new("shell/demo/tool", None::<String>, PlanActionV1::Update)
                .with_diagnostic_code("shell_managed_launcher_update_transaction"),
            PlanStepV1::new("shell/demo/other", None::<String>, PlanActionV1::Blocked)
                .with_diagnostic_code("future_ownership_conflict"),
        ];
        let compact = render_compact_steps(&plan).join("\n");
        assert!(!compact.contains("shell_managed_launcher_update_transaction"));
        assert!(compact.contains("future_ownership_conflict"));
        let verbose = render_plan_lines(&plan, "missing").unwrap().join("\n");
        assert!(verbose.contains("shell_managed_launcher_update_transaction"));
        assert!(verbose.contains(&plan.fingerprint().unwrap().as_hex()));
    }

    #[test]
    fn filesystem_summary_merges_commands_and_internal_transactions() {
        use shine_core::plan::{CodeBoundaryV2, FilesystemPurposeV1, FilesystemReviewGroupV1};
        let mut plan = filesystem_summary_fixture();
        for command in ["mytool", "convert", "resize"] {
            let target = format!("shell/test/{command}");
            plan.code_boundaries.push(CodeBoundaryV2 {
                target: target.clone(),
                entry_kind: CodeEntryKindV2::ShellCommand,
                timing: CodeTimingV2::DeliverForLater,
                source: CodeSourceV2::ExternalOrOverlay,
                trust: CodeTrustStateV2::OperationConfirmation,
                unisolated: true,
                target_role: CodeTargetRoleV2::Selected,
                shared_resource: None,
            });
            if command != "mytool" {
                let permissions = PermissionSetV1::new([PermissionV1::Filesystem {
                    access: FilesystemAccessV1::Write,
                    path: format!("shine:bin/{command}"),
                }]);
                for permission in permissions.iter() {
                    plan.permissions.required.insert(permission.clone());
                }
                plan.filesystem_review.push(FilesystemReviewGroupV1 {
                    purpose: FilesystemPurposeV1::Installation,
                    target: target.clone(),
                    permissions,
                });
            }
            for (purpose, path) in [
                (
                    FilesystemPurposeV1::Maintenance,
                    format!("shine:installed/shell/test/{command}.ts"),
                ),
                (
                    FilesystemPurposeV1::Recovery,
                    format!("shine:bin/{command}.shine.rollback"),
                ),
            ] {
                let permissions = PermissionSetV1::new([PermissionV1::Filesystem {
                    access: FilesystemAccessV1::Write,
                    path,
                }]);
                for permission in permissions.iter() {
                    plan.permissions.required.insert(permission.clone());
                }
                plan.filesystem_review.push(FilesystemReviewGroupV1 {
                    purpose,
                    target: target.clone(),
                    permissions,
                });
            }
        }
        let profile = PermissionV1::Filesystem {
            access: FilesystemAccessV1::Write,
            path: "shine:shell/profile.sh".into(),
        };
        plan.permissions.required.insert(profile.clone());
        plan.filesystem_review.push(FilesystemReviewGroupV1 {
            purpose: FilesystemPurposeV1::Installation,
            target: "shell/profile".into(),
            permissions: PermissionSetV1::new([profile]),
        });
        let summary = render_compact_permissions(&plan).join("\n");
        assert!(summary.contains("Installed commands (3) · remove/write (3 paths)"));
        assert!(summary.contains("Shell integration · write (1 path)"));
        assert_eq!(
            summary
                .matches("Installation state and recovery files")
                .count(),
            1
        );
        assert!(summary.contains("12 paths; backups for ~/.zshrc"));
        assert!(!summary.contains("shell/test/convert"));
        let full = render_plan_lines(&plan, "missing").unwrap().join("\n");
        for permission in plan.permissions.required.iter() {
            assert!(full.contains(&permission_name(permission)));
        }
    }

    #[test]
    fn filesystem_summary_never_infers_hidden_paths_and_falls_back_on_conflicts() {
        use shine_core::plan::FilesystemPurposeV1;
        let mut plan = filesystem_summary_fixture();
        let maintenance = plan.filesystem_review.last().unwrap().clone();
        plan.filesystem_review.clear();
        let legacy = render_compact_permissions(&plan).join("\n");
        assert!(legacy.contains("Shine state/installed/shell/.test.shine.stage"));
        assert!(legacy.contains("~/.zshrc.shine.rollback"));
        plan.filesystem_review.push(maintenance.clone());
        let mut conflict = maintenance.clone();
        conflict.purpose = FilesystemPurposeV1::UserTarget;
        plan.filesystem_review.push(conflict);
        assert!(
            render_compact_permissions(&plan)
                .join("\n")
                .contains("Shine state/shell-manifest.toml")
        );
        plan.filesystem_review.pop();
        plan.filesystem_review[0]
            .permissions
            .insert(PermissionV1::Filesystem {
                access: FilesystemAccessV1::Write,
                path: "shine:unplanned".into(),
            });
        assert!(
            render_compact_permissions(&plan)
                .join("\n")
                .contains("Shine state/shell-manifest.toml")
        );
    }

    #[test]
    fn filesystem_summary_keeps_recovery_and_blocked_plans_explicit() {
        for operation in [
            shine_core::plan::PlanOperationV1::AppRecovery,
            shine_core::plan::PlanOperationV1::ShellRecovery,
            shine_core::plan::PlanOperationV1::SysRecovery,
        ] {
            let mut plan = filesystem_summary_fixture();
            plan.operation = operation;
            let rendered = render_compact_permissions(&plan).join("\n");
            for permission in plan.permissions.required.iter() {
                assert!(rendered.contains(&crate::path_display::permission_path(
                    &permission_group(permission).1
                )));
            }
        }
        let mut plan = filesystem_summary_fixture();
        plan.steps[0].action = PlanActionV1::Blocked;
        plan.steps[0]
            .diagnostic_codes
            .push("transaction_occupied".into());
        assert!(
            render_compact_permissions(&plan)
                .join("\n")
                .contains("Shine state/shell-manifest.toml")
        );
        assert!(
            render_compact_steps(&plan)
                .join("\n")
                .contains("transaction_occupied")
        );
    }

    #[test]
    fn filesystem_summary_provenance_is_bound_and_legacy_field_is_optional() {
        let mut plan = filesystem_summary_fixture();
        let before = plan.permissions.required.clone();
        let fingerprint = plan.fingerprint().unwrap();
        plan.filesystem_review[0].target.push_str("-changed");
        assert_ne!(plan.fingerprint().unwrap(), fingerprint);
        assert_eq!(plan.permissions.required, before);
        let mut encoded = serde_json::to_value(&plan).unwrap();
        encoded.as_object_mut().unwrap().remove("filesystem_review");
        let legacy: PlanV1 = serde_json::from_value(encoded).unwrap();
        assert!(legacy.filesystem_review.is_empty());
        assert_eq!(legacy.permissions.required, before);
    }

    #[test]
    fn lifecycle_plan_actions_use_stable_semantic_tones() {
        assert_eq!(plan_action_tone(PlanActionV1::None), PlanActionTone::Dim);
        assert_eq!(
            plan_action_tone(PlanActionV1::Create),
            PlanActionTone::Green
        );
        assert_eq!(
            plan_action_tone(PlanActionV1::Update),
            PlanActionTone::Yellow
        );
        assert_eq!(plan_action_tone(PlanActionV1::Remove), PlanActionTone::Red);
        assert_eq!(
            plan_action_tone(PlanActionV1::Execute),
            PlanActionTone::Cyan
        );
        assert_eq!(
            plan_action_tone(PlanActionV1::Preserve),
            PlanActionTone::Yellow
        );
        assert_eq!(plan_action_tone(PlanActionV1::Blocked), PlanActionTone::Red);
    }

    #[test]
    fn upgrade_review_keeps_code_timing_and_one_time_consent_with_their_targets() {
        use shine_core::plan::{CodeBoundaryV2, EnvironmentSensitivityV1};
        let mut shell = filesystem_summary_fixture();
        shell.operation = shine_core::plan::PlanOperationV1::Upgrade;
        shell.steps[0].action = PlanActionV1::Update;
        shell.steps.push(PlanStepV1::new(
            "shell/test",
            Some("shared-snapshot"),
            PlanActionV1::Update,
        ));
        let env = PermissionV1::Environment {
            name: "SURGE_PROFILE".into(),
            sensitivity: EnvironmentSensitivityV1::Plain,
        };
        shell.permissions.required.insert(env);
        shell.code_boundaries.push(CodeBoundaryV2 {
            target: "shell/test/mytool".into(),
            entry_kind: CodeEntryKindV2::ShellCommand,
            timing: CodeTimingV2::DeliverForLater,
            source: CodeSourceV2::ExternalOrOverlay,
            trust: CodeTrustStateV2::OperationConfirmation,
            unisolated: true,
            target_role: CodeTargetRoleV2::Selected,
            shared_resource: None,
        });
        let fingerprint = shell.fingerprint().unwrap();
        let mut planned = vec![(shell_upgrade_request(Some("test")), shell)];
        let render = |plans: &[_]| {
            render_compact_plan_lines(plans, "config")
                .unwrap()
                .join("\n")
        };
        let single = render(&planned);
        assert!(
            single.starts_with("Upgrade shell/test\n  Update command: mytool"),
            "{single}"
        );
        assert!(single.contains("Update shared files for this preset"));
        assert!(single.contains("mytool runs only when invoked or sourced"));
        assert!(single.contains("Environment variable (plain): SURGE_PROFILE"));
        assert!(single.contains("backups for ~/.zshrc"));
        assert_eq!(planned[0].1.fingerprint().unwrap(), fingerprint);
        let mut app = PlanV1::new(
            LifecycleOperation::Upgrade,
            plan_inputs("app", "state"),
            vec![
                PlanStepV1::new("app/demo", Some("hook:0"), PlanActionV1::Execute)
                    .with_diagnostic_code("app_hook_execution"),
            ],
            PermissionSetV1::default(),
            &PermissionSetV1::default(),
            std::iter::empty::<String>(),
        );
        app.code_boundaries.push(CodeBoundaryV2 {
            target: "app/demo".into(),
            entry_kind: CodeEntryKindV2::AppHook,
            timing: CodeTimingV2::ExecuteNow,
            source: CodeSourceV2::ExternalOrOverlay,
            trust: CodeTrustStateV2::SnapshotTrusted,
            ..planned[0].1.code_boundaries[0].clone()
        });
        app.steps.insert(
            0,
            PlanStepV1::new("app/demo", Some("hook:0:snapshot"), PlanActionV1::Create)
                .with_diagnostic_code("app_execution_snapshot_materialization"),
        );
        app.steps.push(
            PlanStepV1::new(
                "app/demo",
                Some("hook:0:snapshot:cleanup"),
                PlanActionV1::Remove,
            )
            .with_diagnostic_code("app_execution_snapshot_cleanup"),
        );
        planned[0].0 = shell_upgrade_request(None);
        planned.push((app_upgrade_request(None), app));
        let batch = render(&planned);
        let (shell, app) = batch.split_once("\n  app/demo\n").unwrap();
        assert!(shell.starts_with("Upgrade plan · 2 presets"));
        let (app, shared_shell) = app.split_once("Shell Presets · planned effects").unwrap();
        assert!(!shell.contains("SURGE_PROFILE") && !app.contains("SURGE_PROFILE"));
        assert!(shared_shell.contains("Environment variable (plain): SURGE_PROFILE"));
        assert!(app.contains("Prepare execution snapshot: hook:0:snapshot"));
        assert!(app.contains("Run during upgrade: hook:0"));
        assert!(app.contains("Clean up execution snapshot: hook:0:snapshot:cleanup"));
        assert!(app.contains("app hook runs during this upgrade · snapshot trusted"));
        assert_eq!(
            confirmation_prompt(&planned),
            "Apply this upgrade and authorize external code for shell/test/mytool this time only?"
        );
        planned[1].1.code_boundaries[0].trust = CodeTrustStateV2::OperationConfirmation;
        assert!(confirmation_prompt(&planned).contains("2 targets"));
        planned[0].1.code_boundaries[0].trust = CodeTrustStateV2::SnapshotTrusted;
        planned[1].1.code_boundaries[0].trust = CodeTrustStateV2::DevelopmentTrusted;
        assert_eq!(confirmation_prompt(&planned), "Apply this upgrade?");
    }

    #[test]
    fn rendered_shell_upgrade_groups_four_presets_and_preserves_consent() {
        let mut plan = PlanV1::new(
            LifecycleOperation::Upgrade,
            plan_inputs("shell", "state"),
            vec![
                PlanStepV1::new(
                    "shell/proxy/setproxy",
                    Some("rendered-output"),
                    PlanActionV1::Update,
                )
                .with_diagnostic_code("shell_rendered_replace_transaction"),
            ],
            PermissionSetV1::default(),
            &PermissionSetV1::default(),
            std::iter::empty::<String>(),
        );
        for category in ["agent", "image-tools", "utils"] {
            plan.steps.push(
                PlanStepV1::new(
                    format!("shell/{category}"),
                    Some("shared-snapshot"),
                    PlanActionV1::Update,
                )
                .with_diagnostic_code("shell_snapshot_replace_transaction"),
            );
        }
        for target in [
            "shell/agent/ccenv",
            "shell/proxy/setproxy",
            "shell/proxy/usetproxy",
            "shell/utils/copyfile",
        ] {
            plan.steps.push(PlanStepV1::new(
                target,
                None::<String>,
                PlanActionV1::Update,
            ));
            plan.code_boundaries.push(shine_core::plan::CodeBoundaryV2 {
                target: target.into(),
                entry_kind: CodeEntryKindV2::ShellCommand,
                timing: CodeTimingV2::DeliverForLater,
                source: CodeSourceV2::ExternalOrOverlay,
                trust: CodeTrustStateV2::OperationConfirmation,
                unisolated: true,
                target_role: CodeTargetRoleV2::Selected,
                shared_resource: None,
            });
        }
        let before = serde_json::to_vec(&plan).unwrap();
        let fingerprint = plan.fingerprint().unwrap();
        let planned = [(shell_upgrade_request(None), plan)];
        let output = render_compact_plan_lines(&planned, "config")
            .unwrap()
            .join("\n");
        assert!(output.starts_with("Upgrade plan · 4 presets"), "{output}");
        assert!(output.contains(concat!(
            "  shell/proxy\n",
            "    Update rendered output for setproxy\n",
            "    Update command: setproxy\n",
            "    Update command: usetproxy"
        )));
        assert!(output.contains("  shell/image-tools\n    Update shared files for this preset"));
        assert_eq!(
            output
                .matches("runs only when invoked or sourced · approval required")
                .count(),
            4
        );
        assert!(confirmation_prompt(&planned).contains("(4 targets) this time only?"));
        assert_eq!(serde_json::to_vec(&planned[0].1).unwrap(), before);
        assert_eq!(planned[0].1.fingerprint().unwrap(), fingerprint);
    }

    #[test]
    fn rendered_shell_upgrade_limits_fallback_to_the_diagnostic_step() {
        let mut plan = filesystem_summary_fixture();
        plan.operation = shine_core::plan::PlanOperationV1::Upgrade;
        plan.steps[0].action = PlanActionV1::Update;
        let step = PlanStepV1::new(
            "shell/proxy/setproxy",
            Some("rendered-output"),
            PlanActionV1::Create,
        )
        .with_diagnostic_code("shell_rendered_replace_transaction");
        plan.steps.push(step.clone());
        let mut planned = [(shell_upgrade_request(None), plan)];
        let render = |plans: &[_]| {
            render_compact_plan_lines(plans, "config")
                .unwrap()
                .join("\n")
        };
        assert!(render(&planned).contains("Create rendered output for setproxy"));
        planned[0].1.steps[1].resource = Some("other".into());
        assert!(render(&planned).contains("· other [shell_rendered_replace_transaction]"));
        planned[0].1.steps[1] = step.clone();
        for codes in [
            vec!["unknown\nnotice"],
            vec!["shell_rendered_replace_transaction", "unknown\nnotice"],
        ] {
            planned[0].1.steps[1].diagnostic_codes = codes.into_iter().map(String::from).collect();
            let output = render(&planned);
            assert!(output.starts_with("Upgrade plan · 2 presets"), "{output}");
            assert!(output.contains("  shell/test\n    Update command: mytool"));
            assert!(
                output.contains("  shell/proxy\n    + shell/proxy/setproxy · rendered-output [")
            );
            assert!(output.contains("unknown\\nnotice]"));
            assert!(!output.contains("Create rendered output"));
        }
        planned[0].1.steps[1].target = "shell/proxy/setproxy/extra".into();
        let unassigned = render(&planned);
        assert!(unassigned.starts_with("Security Plan · upgrade"));
        assert!(unassigned.contains("shell/proxy/setproxy/extra · rendered-output"));
        for code in [
            "shell_rendered_rollback_occupied",
            "shell_template_inputs_missing",
        ] {
            planned[0].1.steps[1] =
                PlanStepV1::new(&step.target, step.resource.clone(), PlanActionV1::Blocked)
                    .with_diagnostic_code(code);
            let output = render(&planned);
            assert!(output.starts_with("Security Plan · upgrade"), "{output}");
            assert!(output.contains(&format!(
                "x blocked shell/proxy/setproxy · rendered-output [{code}]"
            )));
        }
    }

    #[test]
    fn multi_preset_upgrade_keeps_unattributed_permissions_at_domain_level() {
        let mut plan = filesystem_summary_fixture();
        plan.operation = shine_core::plan::PlanOperationV1::Upgrade;
        plan.steps.push(PlanStepV1::new(
            "shell/other/tool",
            None::<String>,
            PlanActionV1::Update,
        ));
        plan.permissions
            .required
            .insert(PermissionV1::Administrator);
        let rendered = render_compact_plan_lines(&[(shell_upgrade_request(None), plan)], "config")
            .unwrap()
            .join("\n");
        let (targets, effects) = rendered
            .split_once("Shell Presets · planned effects")
            .unwrap();
        assert!(targets.contains("shell/test") && targets.contains("shell/other"));
        assert!(targets.contains("Installed files · shell/test/mytool"));
        assert!(!targets.contains("administrator") && !targets.contains("~/.zshrc"));
        assert!(effects.contains("administrator: required"));
        assert!(effects.contains("File access (remove/write): ~/.zshrc"));
        assert!(effects.contains("backups for ~/.zshrc"));
    }

    #[test]
    fn compact_upgrade_renderer_groups_scopes_and_preset_cache_steps() {
        let shell = PlanV1::new(
            LifecycleOperation::Upgrade,
            plan_inputs("shell-preset", "shell-state"),
            vec![PlanStepV1::new(
                "shell/proxy/setproxy",
                None::<String>,
                PlanActionV1::None,
            )],
            PermissionSetV1::default(),
            &PermissionSetV1::default(),
            std::iter::empty::<String>(),
        );
        let app = PlanV1::new(
            LifecycleOperation::Upgrade,
            plan_inputs("app-preset", "app-state"),
            vec![
                PlanStepV1::new(
                    "app/starship",
                    Some("preset-cache:shine.toml"),
                    PlanActionV1::Create,
                ),
                PlanStepV1::new(
                    "app/starship",
                    Some("preset-cache:starship.toml"),
                    PlanActionV1::Update,
                ),
                PlanStepV1::new(
                    "app/starship",
                    Some("preset-cache:shared.toml"),
                    PlanActionV1::None,
                ),
                PlanStepV1::new("app/starship", Some("starship.toml"), PlanActionV1::None),
                PlanStepV1::new("app/starship", Some("generated.toml"), PlanActionV1::Update),
                PlanStepV1::new("app/starship", Some("user.toml"), PlanActionV1::Preserve)
                    .with_diagnostic_code("app_user_modified"),
                PlanStepV1::new("app/starship", Some("hook:0"), PlanActionV1::Blocked)
                    .with_diagnostic_code("app_external_code_not_allowed"),
            ],
            PermissionSetV1::new([PermissionV1::Filesystem {
                access: FilesystemAccessV1::Write,
                path: "shine:presets/app/starship/shine.toml".to_string(),
            }]),
            &PermissionSetV1::default(),
            std::iter::empty::<String>(),
        );
        let planned = vec![
            (shell_upgrade_request(None), shell),
            (app_upgrade_request(None), app),
        ];

        let rendered = render_compact_plan_lines(&planned, "present:0123456789abcdef")
            .unwrap()
            .join("\n");

        assert_eq!(rendered.matches("Security Plan · upgrade").count(), 1);
        assert!(!rendered.contains("Shell Presets"));
        assert!(rendered.contains("Internal preset cache maintenance · 1 category"));
        assert!(!rendered.contains("app/starship · preset cache"));
        assert!(rendered.contains("~ app/starship · generated.toml"));
        assert!(!rendered.contains("unchanged"));
        assert!(rendered.contains("! preserve app/starship · user.toml [app_user_modified]"));
        assert!(
            rendered.contains("x blocked app/starship · hook:0 [app_external_code_not_allowed]")
        );
        assert!(rendered.contains("filesystem write"));
        assert!(!rendered.contains("Identity"));
        assert!(!rendered.contains("present:0123456789"));
        assert!(!rendered.contains("preset-cache:shine.toml"));
        assert!(!rendered.contains('\u{1b}'));
    }

    #[test]
    fn compact_upgrade_summarizes_cache_only_work_but_retains_warnings_and_permissions() {
        let plan = PlanV1::new(
            LifecycleOperation::Upgrade,
            plan_inputs("preset", "state"),
            vec![
                PlanStepV1::new("shell/proxy", Some("preset-cache"), PlanActionV1::Update)
                    .with_diagnostic_code("shell_cache_replace_transaction"),
                PlanStepV1::new("shell/utils", Some("preset-cache"), PlanActionV1::Create)
                    .with_diagnostic_code("shell_cache_replace_transaction"),
                PlanStepV1::new("shell/utils/copyfile", None::<String>, PlanActionV1::Update),
                // An unchanged cache row before a mutation must not group it back into view.
                PlanStepV1::new("app/git", Some("preset-cache:old.toml"), PlanActionV1::None),
                PlanStepV1::new(
                    "app/git",
                    Some("preset-cache:shine.toml"),
                    PlanActionV1::Create,
                ),
                PlanStepV1::new(
                    "app/git",
                    Some("preset-cache:gitconfig"),
                    PlanActionV1::Create,
                ),
                PlanStepV1::new(
                    "app/starship",
                    Some("preset-cache:shine.toml"),
                    PlanActionV1::Create,
                ),
                PlanStepV1::new("app/docker", Some("daemon.jsonc"), PlanActionV1::Preserve)
                    .with_diagnostic_code("app_stale_source_preserved"),
                PlanStepV1::new(
                    "shell/conflict",
                    Some("preset-cache"),
                    PlanActionV1::Blocked,
                )
                .with_diagnostic_code("shell_cache_destination_conflict"),
                PlanStepV1::new(
                    "app/exception",
                    Some("preset-cache:shine.toml"),
                    PlanActionV1::Update,
                )
                .with_diagnostic_code("unexpected_cache_diagnostic"),
            ],
            PermissionSetV1::new([PermissionV1::Filesystem {
                access: FilesystemAccessV1::Write,
                path: "shine:presets/app/git/gitconfig".into(),
            }]),
            &PermissionSetV1::default(),
            std::iter::empty::<String>(),
        );
        let planned = vec![(app_upgrade_request(None), plan)];
        let fingerprint = planned[0].1.fingerprint().unwrap();
        let permissions = planned[0].1.permissions.required.clone();
        let compact = render_compact_plan_lines(&planned, "config")
            .unwrap()
            .join("\n");
        assert!(compact.contains("Internal preset cache maintenance · 4 categories"));
        assert!(!compact.contains("shell/proxy"));
        assert!(!compact.contains("app/git · preset cache"));
        assert!(!compact.contains("app/git · preset-cache"));
        assert!(!compact.contains("app/starship"));
        assert!(!compact.contains("shell_cache_replace_transaction"));
        assert!(compact.contains("~ shell/utils/copyfile"));
        assert!(compact.contains("app/docker · daemon.jsonc [app_stale_source_preserved]"));
        assert!(compact.contains("Preset source missing; installed content and receipt retained."));
        assert!(compact.contains("shine app uninstall --dry-run docker"));
        assert!(compact.contains("shell_cache_destination_conflict"));
        assert!(compact.contains("unexpected_cache_diagnostic"));
        assert!(compact.contains("filesystem write"));
        let verbose = render_upgrade_detailed_plan_lines(&planned, "config")
            .unwrap()
            .join("\n");
        assert!(verbose.contains("shell/proxy · preset-cache [shell_cache_replace_transaction]"));
        assert!(verbose.contains("app/git · preset-cache:gitconfig"));
        assert!(verbose.contains("Shine state/presets/app/git/gitconfig"));
        assert_eq!(planned[0].1.fingerprint().unwrap(), fingerprint);
        assert_eq!(planned[0].1.permissions.required, permissions);

        let mut cache_only = planned.clone();
        cache_only[0].1.steps.retain(is_routine_cache_maintenance);
        let compact = render_compact_plan_lines(&cache_only, "config")
            .unwrap()
            .join("\n");
        assert!(compact.contains("Internal preset cache maintenance · 4 categories"));
        assert!(compact.contains("filesystem write"));
        assert!(!compact.contains("Steps"));

        cache_only[0].1.operation = shine_core::plan::PlanOperationV1::Install;
        let compact = render_compact_plan_lines(&cache_only, "config")
            .unwrap()
            .join("\n");
        assert!(!compact.contains("Internal preset cache maintenance"));
        assert!(compact.contains("shell/proxy · preset-cache"));
        assert!(compact.contains("app/git · preset cache"));
    }

    #[test]
    fn compact_upgrade_moves_cache_only_app_permissions_and_stale_warning_out_of_configs() {
        use shine_core::plan::{FilesystemPurposeV1, FilesystemReviewGroupV1};
        let required = PermissionSetV1::new([PermissionV1::Filesystem {
            access: FilesystemAccessV1::Write,
            path: "shine:presets/app/git/gitconfig".into(),
        }]);
        let mut app = PlanV1::new(
            LifecycleOperation::Upgrade,
            plan_inputs("preset", "state"),
            vec![
                PlanStepV1::new(
                    "app/git",
                    Some("preset-cache:gitconfig"),
                    PlanActionV1::Create,
                ),
                PlanStepV1::new("app/docker", Some("daemon.jsonc"), PlanActionV1::Preserve)
                    .with_diagnostic_code("app_stale_source_preserved"),
            ],
            required.clone(),
            &PermissionSetV1::default(),
            std::iter::empty::<String>(),
        );
        app.filesystem_review.push(FilesystemReviewGroupV1 {
            purpose: FilesystemPurposeV1::Maintenance,
            target: "app/git".into(),
            permissions: required,
        });
        let request = app_upgrade_request(None);
        let fingerprint = app.fingerprint().unwrap();
        let planned = vec![(request, app)];
        let render = |planned: &[(LifecyclePlanRequest, PlanV1)]| {
            render_compact_plan_lines(planned, "config")
                .unwrap()
                .join("\n")
        };
        let compact = render(&planned);
        assert!(!compact.contains("App Configs"));
        assert!(!compact.contains("Steps"));
        assert!(compact.contains("Internal preset cache maintenance · 1 category"));
        assert!(compact.contains("Installation state and recovery files · write (1 path)"));
        assert!(compact.contains("Warnings"));
        assert!(compact.contains("app/docker · daemon.jsonc [app_stale_source_preserved]"));
        assert!(compact.contains("Preset source missing; installed content and receipt retained."));
        assert!(compact.contains("shine app uninstall --dry-run docker"));
        assert_eq!(planned[0].1.fingerprint().unwrap(), fingerprint);
        let verbose = render_upgrade_detailed_plan_lines(&planned, "config")
            .unwrap()
            .join("\n");
        assert!(verbose.contains("Shine state/presets/app/git/gitconfig"));
        assert!(verbose.contains("app/git · preset-cache:gitconfig"));

        let mut changed = planned.clone();
        changed[0].1.steps.push(PlanStepV1::new(
            "app/git",
            Some("gitconfig"),
            PlanActionV1::Update,
        ));
        assert!(render(&changed).contains("App Configs"));
        let mut ambiguous = planned.clone();
        ambiguous[0].1.filesystem_review.clear();
        let compact = render(&ambiguous);
        assert!(compact.contains("App Configs"));
        assert!(compact.contains("Shine state/presets/app/git/gitconfig"));
        let mut conflict = planned.clone();
        let duplicate = conflict[0].1.filesystem_review[0].clone();
        conflict[0].1.filesystem_review.push(duplicate);
        assert!(render(&conflict).contains("App Configs"));
        let mut user_effect = planned.clone();
        user_effect[0].1.filesystem_review[0].purpose = FilesystemPurposeV1::UserTarget;
        assert!(render(&user_effect).contains("App Configs"));
        let mut author = planned.clone();
        author[0].1.author_capabilities = PermissionSetV1::new([PermissionV1::Network {
            scope: NetworkScopeV1::Any,
        }]);
        assert!(render(&author).contains("App Configs"));
        assert!(!render(&author).contains("Author capability statement (unverified)"));
        let mut unknown = planned.clone();
        unknown[0].1.steps[1]
            .diagnostic_codes
            .push("unknown_warning".into());
        assert!(render(&unknown).contains("App Configs"));
        let mut warning_only = planned.clone();
        warning_only[0].1.steps.remove(0);
        warning_only[0].1.permissions.required = PermissionSetV1::default();
        warning_only[0].1.filesystem_review.clear();
        let compact = render(&warning_only);
        assert!(compact.contains("Warnings"));
        assert!(!compact.contains("App Configs"));
        assert!(!compact.contains("Required permissions"));
        assert!(!compact.contains("Internal preset cache maintenance"));
    }

    #[test]
    fn compact_upgrade_hides_manual_refresh_and_fully_unchanged_scopes() {
        let mut app = PlanV1::new(
            LifecycleOperation::Upgrade,
            plan_inputs("app-preset", "app-state"),
            vec![
                PlanStepV1::new("app/surge", Some("generated.conf"), PlanActionV1::None)
                    .with_diagnostic_code("app_manual_refresh_required"),
                PlanStepV1::new("app/demo", Some("static.conf"), PlanActionV1::None),
            ],
            PermissionSetV1::default(),
            &PermissionSetV1::default(),
            std::iter::empty::<String>(),
        );
        app.author_capabilities = PermissionSetV1::new([PermissionV1::Network {
            scope: NetworkScopeV1::Any,
        }]);
        let request = app_upgrade_request(None);
        let mut planned = vec![(request, app)];

        assert!(
            render_compact_plan_lines(&planned, "config")
                .unwrap()
                .is_empty()
        );
        let detailed = render_plan_lines(&planned[0].1, "config")
            .unwrap()
            .join("\n");
        assert!(detailed.contains("app/surge · generated.conf [app_manual_refresh_required]"));

        planned[0].1.steps.push(PlanStepV1::new(
            "app/demo",
            Some("updated.conf"),
            PlanActionV1::Update,
        ));
        let rendered = render_compact_plan_lines(&planned, "config")
            .unwrap()
            .join("\n");
        assert!(rendered.contains("Upgrade app/demo\n  Update: updated.conf"));
        assert!(!rendered.contains("app/surge"));
        assert!(!rendered.contains("unchanged"));
    }

    #[test]
    fn verbose_upgrade_expands_only_scopes_and_steps_needing_review() {
        let shell = PlanV1::new(
            LifecycleOperation::Upgrade,
            plan_inputs("shell-preset", "shell-state"),
            vec![
                PlanStepV1::new("shell/agent/ccenv", None::<String>, PlanActionV1::None),
                PlanStepV1::new("shell/utils", Some("shared-snapshot"), PlanActionV1::Update)
                    .with_diagnostic_code("shell_snapshot_replace_transaction"),
                PlanStepV1::new("shell/utils/copyfile", None::<String>, PlanActionV1::None),
            ],
            PermissionSetV1::new([PermissionV1::Filesystem {
                access: FilesystemAccessV1::Write,
                path: "shine:installed/shell/utils".into(),
            }]),
            &PermissionSetV1::default(),
            std::iter::empty::<String>(),
        );
        let mut app = PlanV1::new(
            LifecycleOperation::Upgrade,
            plan_inputs("app-preset", "app-state"),
            vec![
                PlanStepV1::new(
                    "app/surge",
                    Some("subscription-proxies.conf"),
                    PlanActionV1::None,
                )
                .with_diagnostic_code("app_manual_refresh_required"),
            ],
            PermissionSetV1::default(),
            &PermissionSetV1::default(),
            std::iter::empty::<String>(),
        );
        app.author_capabilities = PermissionSetV1::new([PermissionV1::Network {
            scope: NetworkScopeV1::Any,
        }]);
        let sys = PlanV1::new(
            LifecycleOperation::Upgrade,
            plan_inputs("sys-preset", "sys-state"),
            vec![PlanStepV1::new(
                "sys/split-dns",
                None::<String>,
                PlanActionV1::None,
            )],
            PermissionSetV1::default(),
            &PermissionSetV1::default(),
            std::iter::empty::<String>(),
        );
        let planned = vec![
            (shell_upgrade_request(None), shell),
            (app_upgrade_request(None), app),
            (
                LifecyclePlanRequest::Sys(SysManagedPlanRequest {
                    skip_admin: false,
                    operation: LifecycleOperation::Upgrade,
                    os_id: "macos".into(),
                    target: None,
                    input_versions: PlanningInputVersions::default(),
                }),
                sys,
            ),
        ];

        let rendered = render_upgrade_detailed_plan_lines(&planned, "config-snapshot")
            .unwrap()
            .join("\n");
        assert_eq!(rendered.matches("Security Plan · upgrade").count(), 1);
        assert!(
            rendered
                .contains("~ shell/utils · shared-snapshot [shell_snapshot_replace_transaction]")
        );
        assert!(rendered.contains("filesystem write Shine state/installed/shell/utils"));
        assert!(rendered.contains("Config snapshot  config-snapshot"));
        assert!(rendered.contains("Fingerprint"));
        assert!(!rendered.contains("shell/agent/ccenv"));
        assert!(!rendered.contains("shell/utils/copyfile"));
        assert!(!rendered.contains("app/surge"));
        assert!(!rendered.contains("sys/split-dns"));
        assert!(!rendered.contains("Author capability statement"));

        let full = planned
            .iter()
            .flat_map(|(_, plan)| render_plan_lines(plan, "config-snapshot").unwrap())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(full.contains("shell/agent/ccenv"));
        assert!(full.contains("app/surge"));
        assert!(full.contains("sys/split-dns"));
    }

    #[test]
    fn compact_upgrade_keeps_permissions_and_unexpected_diagnostics_visible() {
        let mut plan = PlanV1::new(
            LifecycleOperation::Upgrade,
            plan_inputs("shell-preset", "shell-state"),
            vec![PlanStepV1::new(
                "shell/demo/tool",
                None::<String>,
                PlanActionV1::None,
            )],
            PermissionSetV1::new([PermissionV1::Filesystem {
                access: FilesystemAccessV1::Write,
                path: "home:.zshrc".into(),
            }]),
            &PermissionSetV1::default(),
            std::iter::empty::<String>(),
        );
        let request = shell_upgrade_request(None);
        let mut planned = vec![(request, plan.clone())];
        let rendered = render_compact_plan_lines(&planned, "config")
            .unwrap()
            .join("\n");
        assert!(rendered.contains("filesystem write"));
        assert!(rendered.contains("~/.zshrc"));
        let detailed = render_upgrade_detailed_plan_lines(&planned, "config")
            .unwrap()
            .join("\n");
        assert!(detailed.contains("filesystem write ~/.zshrc"));
        assert!(!detailed.contains("shell/demo/tool"));

        plan.permissions.required = PermissionSetV1::default();
        plan.steps[0]
            .diagnostic_codes
            .push("unexpected_state".into());
        planned[0].1 = plan;
        let rendered = render_compact_plan_lines(&planned, "config")
            .unwrap()
            .join("\n");
        assert!(rendered.contains("unexpected_state"));
        let detailed = render_upgrade_detailed_plan_lines(&planned, "config")
            .unwrap()
            .join("\n");
        assert!(detailed.contains("shell/demo/tool [unexpected_state]"));
    }

    #[test]
    fn compact_upgrade_separates_internal_shell_integration_from_presets() {
        let plan = PlanV1::new(
            LifecycleOperation::Upgrade,
            plan_inputs("shell-preset", "shell-state"),
            vec![
                PlanStepV1::new("shell/utils", Some("shared-snapshot"), PlanActionV1::Update),
                PlanStepV1::new("shell/profile", Some("home:.zshrc"), PlanActionV1::Update)
                    .with_diagnostic_code("shell_profile_reconcile_transaction"),
            ],
            PermissionSetV1::default(),
            &PermissionSetV1::default(),
            std::iter::empty::<String>(),
        );
        let planned = vec![(shell_upgrade_request(None), plan)];
        let rendered = render_compact_plan_lines(&planned, "config")
            .unwrap()
            .join("\n");
        assert!(rendered.contains("Steps\n      ~ shell/utils · shared-snapshot"));
        assert!(rendered.contains("Shell integration (internal)\n      ~ home:.zshrc"));
        assert!(!rendered.contains("~ shell/profile"));
    }

    #[test]
    fn stage36_blocked_sibling_source_explains_category_review() {
        let diagnostics =
            std::collections::BTreeSet::from(["shell_snapshot_sibling_source_changed".to_string()]);
        let error = blocked_plan_error(&[], &diagnostics);
        assert!(error.contains("shine upgrade shell/<category>"), "{error}");
        assert!(error.contains("no changes were made"), "{error}");
    }

    #[test]
    fn blocked_plan_falls_back_for_unknown_codes_and_prioritizes_recovery() {
        let mut codes = std::collections::BTreeSet::from(["future_blocker".into()]);
        assert_eq!(
            blocked_plan_error(&[], &codes),
            "security Plan is blocked; no changes were made"
        );
        codes.insert("app_relocation_requires_upgrade".into());
        assert!(blocked_plan_error(&[], &codes).contains("review the relocation"));
        codes.insert("shell_recovery_required".into());
        codes.insert("app_recovery_required".into());
        assert_eq!(
            blocked_plan_error(&[], &codes),
            "security Plan is blocked by an interrupted App operation; run `shine app recover` to review and resolve it"
        );
    }

    #[test]
    fn blocked_plan_groups_legacy_targets_before_escaping_each_name() {
        let overlay = "app_legacy_overlay_metadata";
        let app = "app_legacy_metadata";
        let step = |target: &str| PlanStepV1::new(target, Some("hook:0"), PlanActionV1::Blocked);
        let plan = PlanV1::new(
            LifecycleOperation::Upgrade,
            plan_inputs("preset", "state"),
            vec![
                step("app/a").with_diagnostic_code(app),
                step("app/b-").with_diagnostic_code(overlay),
                step("app/b\n")
                    .with_diagnostic_code(overlay)
                    .with_diagnostic_code(app),
            ],
            PermissionSetV1::default(),
            &PermissionSetV1::default(),
            std::iter::empty::<String>(),
        );
        let codes = std::collections::BTreeSet::from([overlay.into(), app.into()]);
        let error = blocked_plan_error(&[&plan, &plan], &codes);
        let mut lines = error.lines().skip(1);
        for prefix in [
            "  - app/b\\n: legacy v1 overlay metadata",
            "  - app/b-: legacy v1 overlay metadata",
            "  - app/a: legacy v1 App metadata",
            "  - app/b\\n: legacy v1 App metadata",
        ] {
            assert!(
                lines.next().is_some_and(|line| line.starts_with(prefix)),
                "{error}"
            );
        }
        assert_eq!(lines.next(), None);
    }

    #[test]
    fn blocked_upgrade_error_explains_legacy_overlay_metadata_migration() {
        let plan = PlanV1::new(
            LifecycleOperation::Upgrade,
            plan_inputs("preset", "state"),
            vec![
                PlanStepV1::new("app/clash-verge", Some("hook:0"), PlanActionV1::Blocked)
                    .with_diagnostic_code("app_legacy_overlay_metadata"),
            ],
            PermissionSetV1::default(),
            &PermissionSetV1::default(),
            std::iter::empty::<String>(),
        );
        let diagnostics =
            std::collections::BTreeSet::from(["app_legacy_overlay_metadata".to_string()]);

        let error = blocked_plan_error(&[&plan], &diagnostics);

        assert!(error.contains("legacy v1 overlay metadata"));
        assert!(error.contains("app/clash-verge/shine.toml"));
        assert!(error.contains("retain overlay payload files such as `merge.yaml` and `rules/`"));
        assert!(error.contains("`shine state migrate` does not modify Preset overlays"));
        assert!(error.contains("no changes were made"));
    }

    #[test]
    fn blocked_app_error_explains_inspection_and_trust_enrollment() {
        let plan = PlanV1::new(
            LifecycleOperation::Upgrade,
            plan_inputs("preset", "state"),
            vec![
                PlanStepV1::new("app/surge", Some("hook:0"), PlanActionV1::Blocked)
                    .with_diagnostic_code("app_external_code_not_allowed"),
            ],
            PermissionSetV1::default(),
            &PermissionSetV1::default(),
            std::iter::empty::<String>(),
        );
        let diagnostics =
            std::collections::BTreeSet::from(["app_external_code_not_allowed".to_string()]);

        let error = blocked_plan_error(&[&plan], &diagnostics);

        assert!(error.contains("`shine trust inspect app/surge` to review the current scope"));
        assert!(error.contains("then `shine trust grant app/surge` if you accept it"));
    }

    #[test]
    fn blocked_shell_error_explains_command_scoped_inspection_and_trust_enrollment() {
        let plan = PlanV1::new(
            LifecycleOperation::Upgrade,
            plan_inputs("preset", "state"),
            vec![
                PlanStepV1::new(
                    "shell/proxy/setproxy",
                    Some("external-code-trust"),
                    PlanActionV1::Blocked,
                )
                .with_diagnostic_code("shell_external_code_not_allowed"),
            ],
            PermissionSetV1::default(),
            &PermissionSetV1::default(),
            std::iter::empty::<String>(),
        );
        let diagnostics =
            std::collections::BTreeSet::from(["shell_external_code_not_allowed".to_string()]);

        let error = blocked_plan_error(&[&plan], &diagnostics);

        assert!(
            error
                .contains("`shine trust inspect shell/proxy/setproxy` to review the current scope")
        );
        assert!(error.contains("then `shine trust grant shell/proxy/setproxy` if you accept it"));
        assert!(!error.contains("shine trust inspect shell/proxy`"));
    }

    fn blocked_message_for(code: &str) -> &'static str {
        let codes = std::collections::BTreeSet::from([code.to_owned()]);
        blocked_plan_message(&codes).unwrap_or_else(|| panic!("no message for {code}"))
    }

    #[test]
    fn blocked_plan_messages_point_to_explicit_app_recovery() {
        assert_eq!(
            blocked_message_for("app_recovery_required"),
            "security Plan is blocked by an interrupted App operation; run `shine app recover` to review and resolve it"
        );
        assert!(
            blocked_message_for("app_recovery_user_modified")
                .contains("operation journal were preserved")
        );
        assert!(blocked_message_for("app_recovery_backup_state_changed").contains("both paths"));
        assert!(
            blocked_message_for("app_recovery_rollback_state_changed")
                .contains("rollback material")
        );
        assert!(blocked_message_for("app_backup_occupied").contains("already exists"));
        assert!(
            blocked_message_for("app_recovery_receipt_conflict").contains("ownership receipts")
        );
        assert!(blocked_message_for("app_backup_source_not_regular").contains("regular file"));
        assert!(blocked_message_for("app_update_rollback_occupied").contains("already exists"));
    }

    #[test]
    fn blocked_plan_messages_point_to_explicit_shell_recovery() {
        assert_eq!(
            blocked_message_for("shell_recovery_required"),
            "security Plan is blocked by an interrupted Shell operation; run `shine shell recover` to review and resolve it"
        );
        assert!(
            blocked_message_for("shell_recovery_launcher_changed").contains("launcher changed")
        );
        assert!(
            blocked_message_for("shell_recovery_receipt_conflict").contains("ownership receipts")
        );
    }

    #[test]
    fn bootstrap_attribution_failures_preserve_the_exact_full_review() {
        let plan = bootstrap_display_plan();
        for invalid in ["duplicate", "unknown-target", "incomplete-union"] {
            let mut plan = plan.clone();
            match invalid {
                "duplicate" => plan
                    .permission_scopes
                    .push(plan.permission_scopes[0].clone()),
                "unknown-target" => {
                    plan.permission_scopes[0].target = Some("sys/not-selected".into())
                }
                "incomplete-union" => {
                    plan.permissions.required.insert(PermissionV1::Command {
                        program: "unattributed".into(),
                    });
                }
                _ => unreachable!(),
            }
            let before = serde_json::to_value(&plan).unwrap();
            let full = render_plan_lines(&plan, "config").unwrap();
            for verbose in [false, true] {
                assert_eq!(
                    render_bootstrap_plan_lines(&plan, "config", verbose).unwrap(),
                    full,
                    "{invalid}"
                );
            }
            assert_eq!(serde_json::to_value(&plan).unwrap(), before);
        }
    }

    #[test]
    fn all_review_layouts_retain_code_boundaries_privilege_and_unknown_blockers() {
        let mut plan = bootstrap_display_plan();
        plan.steps[0].action = PlanActionV1::Blocked;
        plan.steps[0]
            .diagnostic_codes
            .push("future_blocking_diagnostic".into());
        plan.code_boundaries.push(shine_core::plan::CodeBoundaryV2 {
            target: "sys/rust".into(),
            entry_kind: CodeEntryKindV2::SysBootstrapScript,
            timing: CodeTimingV2::ExecuteNow,
            source: CodeSourceV2::ExternalOrOverlay,
            trust: CodeTrustStateV2::MissingOrStale,
            unisolated: true,
            shared_resource: None,
            target_role: CodeTargetRoleV2::Selected,
        });
        plan.permissions
            .uncomputable_codes
            .insert("future_permission_diagnostic".into());
        let before = plan.fingerprint().unwrap();
        let request = LifecyclePlanRequest::SysBootstrap {
            request: SysBootstrapPlanRequest {
                os_id: "ubuntu".into(),
                item_ids: vec![],
                sys_shell: "bash".into(),
                input_versions: PlanningInputVersions::default(),
            },
            proxy_env: Default::default(),
        };
        let planned = vec![(request, plan.clone())];
        let mut layouts = vec![
            render_plan_lines(&plan, "config").unwrap(),
            render_compact_plan_lines(&planned, "config").unwrap(),
            render_upgrade_detailed_plan_lines(&planned, "config").unwrap(),
        ];
        for verbose in [false, true] {
            layouts.push(render_bootstrap_plan_lines(&plan, "config", verbose).unwrap());
        }
        for lines in layouts {
            let text = lines.join("\n");
            for required in [
                "future_blocking_diagnostic",
                "future_permission_diagnostic",
                "Code execution and trust",
                "trust missing or stale",
            ] {
                assert!(text.contains(required), "missing {required}: {text}");
            }
            assert!(text.to_lowercase().contains("administrator"));
        }
        assert_eq!(plan.fingerprint().unwrap(), before);
    }
}
