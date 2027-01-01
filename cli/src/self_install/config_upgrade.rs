//! Configuration upgrade orchestration; review, prevalidation and execution retain their order.

mod summary;
use crate::config::{self, Config};
use crate::lifecycle_plan::{self as review, LifecyclePlanRequest as Request};
use crate::{apps, colors, core_runtime, output, shells, sys};
use anyhow::{Context, Result, bail, ensure};
use shine_core::frontend::{FrontendService, FrontendServiceError};
use shine_core::lifecycle::LifecycleOperation;
use shine_core::plan::{PermissionV1, PlanV1};
use shine_core::runtime::{
    AppPlanRequest, CoreRuntime, FileSystemObservationHost, RealHost, ShellPlanRequest,
    SplitDnsObservationHost,
};
use summary::{
    TargetUpgradeSummary, cache_updated, changed_shell_categories, config_upgrade_summary_parts,
};

// Only the read-only pass collects previews. Formal review consumes requests
// and observes fresh plans, including permissions, before any approval.
async fn select_upgrade_requests<H: FileSystemObservationHost + SplitDnsObservationHost>(
    service: &FrontendService<H>,
    requests: Vec<Request>,
    skip_admin: bool,
    mut previews: Option<&mut Vec<PlanV1>>,
) -> Result<(Vec<Request>, Vec<String>, Option<&'static str>)> {
    if !skip_admin && previews.is_none() {
        return Ok((requests, Vec::new(), None));
    }
    let mut notice = None;
    let mut skipped = Vec::new();
    let mut selected = Vec::new();
    let preview = async |req: &Request| {
        service
            .review(&req.service_request())
            .await
            .map(|report| report.plan)
            .map_err(FrontendServiceError::into_source)
    };
    for mut req in requests {
        if skip_admin && let Request::App(batch) = &req {
            let (plan, filtered, deferred) = service.runtime().preview_app_upgrade(batch).await?;
            if deferred.is_empty()
                && plan
                    .permissions
                    .required
                    .contains(&PermissionV1::Administrator)
            {
                review::ensure_preview_ready(&plan)?;
            }
            let changed = !deferred.is_empty();
            if changed
                && plan
                    .steps
                    .iter()
                    .any(|s| s.diagnostic_codes == ["app_admin_json_handoff_unsupported"])
            {
                notice = Some(review::ADMIN_JSON_HANDOFF_NOTICE);
            }
            skipped.extend(deferred);
            let Some(scope) = filtered else { continue };
            req = Request::App(scope);
            if let Some(plans) = &mut previews {
                plans.push(if changed { preview(&req).await? } else { plan });
            }
        } else if let Some(plans) = &mut previews {
            plans.push(preview(&req).await?);
        }
        selected.push(req);
    }
    Ok((selected, skipped, notice))
}

// A speculative review may still fall through to a fresh selection.
fn print_skipped_apps(skipped: &[String], prune_stale: bool, notice: Option<&str>) {
    let reason = if prune_stale && skipped.len() > 1 {
        "administrator required for this category or a linked transfer"
    } else {
        "administrator required"
    };
    for id in skipped {
        println!("Skip app/{} ({reason})", output::escape_controls(id));
    }
    if let Some(notice) = notice {
        println!("{notice}");
    }
}

pub async fn handle_config_upgrade(
    config: &Config,
    target: Option<&str>,
    verbose: bool,
    prune_stale: bool,
    yes: bool,
    review_keys: bool,
    skip_admin: bool,
) -> Result<()> {
    let (canonical, compatibility) =
        crate::preset_migration::prepare_upgrade_target(config, target).await?;
    crate::preset_migration::print_compatibility(&compatibility);
    if crate::preset_migration::compatibility_required(&compatibility) {
        bail!(
            "{}",
            crate::preset_migration::compatibility_failure_message(&compatibility)
        );
    }
    let heading = match target {
        Some(name) => format!("Upgrading {}", output::escape_controls(name)),
        None => "Upgrading installed configs".to_owned(),
    };
    let mut sep = if verbose {
        println!("{}", colors::bold(&heading));
        config::print_presets_note(config);
        output::SectionSeparator::new()
    } else {
        output::SectionSeparator::with_preamble(colors::bold(&heading))
    };
    if let Some(canonical) = canonical {
        return handle_config_target_upgrade(
            config,
            &canonical,
            sep,
            verbose,
            prune_stale,
            yes,
            review_keys,
            skip_admin,
        )
        .await;
    }

    // Share only the selection snapshot. Formal review captures fresh inputs.
    let (requests, skipped_apps, notice) = {
        let service = crate::core_runtime::frontend_from_config(config).await?;
        let os_id = sys::detect_os_id().await?;
        sys::warn_removed(service.runtime(), &os_id);
        let requests =
            upgrade_plan_requests(config, service.runtime(), &os_id, prune_stale, skip_admin)
                .await?;
        select_upgrade_requests(&service, requests, skip_admin, None).await?
    };
    print_skipped_apps(&skipped_apps, prune_stale, notice);
    let mut skipped = skipped_apps.len();
    let reviewed =
        review::review_upgrade_plans(config, requests, yes, verbose, review_keys, skip_admin)
            .await?;
    if (review_keys || skipped > 0) && reviewed.iter().all(|plan| plan.converged_upgrade) {
        finish_unchanged_upgrade(skipped);
        return Ok(());
    }
    let prepared = crate::lifecycle_plan::prepare_upgrade_plans(config, reviewed).await?;

    let profile_changed = if let Some(reviewed) = prepared.profile {
        apply_profile(config, reviewed).await?
    } else {
        false
    };

    let (shell_report, shell_lifecycle) =
        Box::pin(shells::handle_upgrade_installed_with_result_prepared(
            config,
            verbose,
            prepared.shell,
            &mut sep,
        ))
        .await
        .context("Upgrade stopped during Shell")?;
    let shell_changed = shell_lifecycle.summary().changed > 0
        || shell_report.path_changed
        || cache_updated(&shell_lifecycle);
    let app = if let Some(prepared_app) = prepared.app {
        let (report, lifecycle) = Box::pin(
            apps::handle_upgrade_installed_with_output_with_result_prepared(
                config,
                verbose,
                prepared_app,
                &mut sep,
            ),
        )
        .await
        .context(if shell_changed {
            "Upgrade stopped during App. Shell changes were kept"
        } else {
            "Upgrade stopped during App"
        })?;
        TargetUpgradeSummary::from_app(report, &lifecycle)
    } else {
        TargetUpgradeSummary::default()
    };
    let app_changed = app.updated > 0 || app.maintenance;
    let sys_summary = Box::pin(sys::handle_upgrade_managed_with_result_prepared(
        config,
        verbose,
        prepared.sys.into_managed(),
        &mut sep,
    ))
    .await
    .and_then(|(_, lifecycle)| sys::managed_summary(&lifecycle))
    .inspect_err(|_| {
        for line in restart_hints(&app) {
            eprintln!("{line}");
        }
    })
    .context(match (shell_changed, app_changed) {
        (true, true) => "Upgrade stopped during Sys. Shell and App changes were kept",
        (true, false) => "Upgrade stopped during Sys. Shell changes were kept",
        (false, true) => "Upgrade stopped during Sys. App changes were kept",
        (false, false) => "Upgrade stopped during Sys",
    })?;

    let fatal_app_failures = app.failed;
    let summary = TargetUpgradeSummary {
        updated: changed_shell_categories(&shell_lifecycle) + app.updated,
        other_updates: usize::from(shell_report.path_changed)
            + sys_summary.changed
            + usize::from(profile_changed),
        maintenance: cache_updated(&shell_lifecycle) || app.maintenance,
        user_modified: app.user_modified + sys_summary.preserved + sys_summary.conflicts,
        link_conflicts: shell_report.link_conflicts,
        failed: app.failed + sys_summary.failed,
        restart_hints: app.restart_hints,
    };
    skipped += sys_summary.skipped;
    finish_upgrade_output(&summary, skipped, &sep);

    if fatal_app_failures > 0 {
        bail!("{} app configuration item(s) failed", fatal_app_failures);
    }

    if sys_summary.failed > 0 {
        bail!(
            "{} managed system configuration item(s) failed",
            sys_summary.failed
        );
    }

    Ok(())
}

/// The early dispatch path observes the same target scope as execution, without
/// initializing config or entering compatibility migration, trust or apply.
pub(crate) async fn finish_converged_upgrade(
    config: &Config,
    command: &crate::commands::UpgradeCommand,
    sys_item: Option<&str>,
) -> Result<bool> {
    let presets = core_runtime::UpdatePresets::capture(config).await?;
    let service = presets.frontend(config).await?;
    let target = match command.target.as_deref() {
        Some(name) => Some(match sys_item {
            Some(item) => sys_upgrade_request(config, item, command.skip_admin).await?,
            None => preset_upgrade_request(config, service.runtime(), name, command.prune_stale)?,
        }),
        None => None,
    };
    // A bare name can exist in both trees but resolve to just one category
    // on this platform. Assess the same scope as the resolved request.
    let category = match &target {
        Some(Request::App(app)) => app.target.as_ref().map(|id| format!("app/{id}")),
        Some(Request::Shell(shell)) => shell.target.as_ref().map(|id| format!("shell/{id}")),
        _ => None,
    };
    let compatibility = crate::preset_migration::compatibility_from_snapshot(
        &presets.snapshot,
        &presets.managed_roots,
        category.as_deref().or(command.target.as_deref()),
    )
    .await?;
    if crate::preset_migration::compatibility_required(&compatibility) {
        return Ok(false);
    }
    // Profile selection and all three reviews observe the same source snapshot.
    // A non-converged upgrade still starts a fresh review in normal dispatch.
    let (requests, os_id) = match target {
        Some(request) => {
            if command.review_keys && !matches!(request, Request::App(_)) {
                return Ok(false);
            }
            (vec![request], None)
        }
        None => {
            let os_id = sys::detect_os_id().await?;
            let requests = upgrade_plan_requests(
                config,
                service.runtime(),
                &os_id,
                command.prune_stale,
                command.skip_admin,
            )
            .await?;
            (requests, Some(os_id))
        }
    };
    // An explicitly skipped App may leave no App request for key review. Check
    // the original target above and let Core check every remaining request.
    let mut plans = Vec::new();
    let (_, skipped, notice) =
        select_upgrade_requests(&service, requests, command.skip_admin, Some(&mut plans)).await?;
    if !review::render_converged_upgrade(config, &plans, command.verbose, command.review_keys)
        .await?
    {
        return Ok(false);
    }
    crate::preset_migration::print_compatibility(&compatibility);
    if let Some(os_id) = os_id {
        sys::warn_removed(service.runtime(), &os_id);
    }
    print_skipped_apps(&skipped, command.prune_stale, notice);
    finish_unchanged_upgrade(skipped.len());
    Ok(true)
}

fn shell_upgrade(config: &Config, target: Option<String>) -> Request {
    Request::shell(
        ShellPlanRequest {
            operation: LifecycleOperation::Upgrade,
            target,
            force: false,
            purge: false,
            input_versions: Default::default(),
        },
        config,
    )
}

fn app_upgrade(config: &Config, target: Option<String>, prune_stale: bool) -> Request {
    Request::app(
        AppPlanRequest {
            operation: LifecycleOperation::Upgrade,
            target,
            force: false,
            purge: false,
            prune_stale,
            adopt_json_keys: Default::default(),
            input_versions: Default::default(),
        },
        config,
    )
}

async fn upgrade_plan_requests(
    config: &Config,
    runtime: &CoreRuntime<RealHost>,
    os_id: &str,
    prune_stale: bool,
    skip_admin: bool,
) -> Result<Vec<Request>> {
    let mut requests = vec![
        shell_upgrade(config, None),
        app_upgrade(config, None, prune_stale),
        Request::Sys(sys::managed_request(config, os_id, None, skip_admin)),
    ];
    if let sys::ProfileStatus::Changed(profile) =
        sys::profile_update(config, runtime, os_id).await?
    {
        requests.push(Request::SysInit(profile));
    }
    Ok(requests)
}

async fn apply_profile(
    config: &Config,
    (runtime, reviewed): (CoreRuntime<RealHost>, review::ReviewedLifecyclePlan),
) -> Result<bool> {
    let shine_core::frontend::OperationDetails::SysInit(result) =
        sys::execute_sys_review(config, runtime, reviewed).await?
    else {
        unreachable!()
    };
    let changed = result.status == shine_core::runtime::SysItemStatus::Updated;
    if changed {
        println!("Updated Sys Shell integration.");
    }
    Ok(changed)
}

pub(crate) fn validate_upgrade_target(
    target: Option<&str>,
    prune_stale: bool,
    review_keys: bool,
) -> Result<Option<&str>> {
    let item = target.and_then(|name| name.strip_prefix("sys/"));
    if let Some(id) = item {
        ensure!(
            shine_core::runtime::SysItem::is_valid_id(id),
            "invalid system target `sys/{}`; expected sys/<item>",
            output::escape_controls(id)
        );
    } else if !target.is_some_and(|name| name.starts_with("shell/")) {
        return Ok(None);
    }
    ensure!(!prune_stale, "`--prune-stale` applies only to app targets");
    ensure!(!review_keys, "--review-keys applies only to App settings");
    Ok(item)
}

async fn sys_upgrade_request(config: &Config, item: &str, skip_admin: bool) -> Result<Request> {
    Ok(Request::Sys(sys::managed_request(
        config,
        &sys::detect_os_id().await?,
        Some(item.to_owned()),
        skip_admin,
    )))
}

fn preset_upgrade_request<H>(
    config: &Config,
    runtime: &CoreRuntime<H>,
    target: &str,
    prune_stale: bool,
) -> Result<Request> {
    use crate::shim::{PresetKind, resolve_preset_kind};
    let category = crate::preset_migration::qualified_app_shell_category(target);
    let (kind, category) = resolve_preset_kind(runtime, category.as_deref().unwrap_or(target))?;
    Ok(match kind {
        PresetKind::App => app_upgrade(config, Some(category), prune_stale),
        PresetKind::Shell => {
            if prune_stale {
                bail!("`--prune-stale` applies only to app targets");
            }
            shell_upgrade(config, Some(category))
        }
    })
}

#[allow(clippy::too_many_arguments)]
async fn handle_config_target_upgrade(
    config: &Config,
    canonical: &str,
    mut sep: output::SectionSeparator,
    verbose: bool,
    prune_stale: bool,
    yes: bool,
    review_keys: bool,
    skip_admin: bool,
) -> Result<()> {
    let request = if let Some(item) =
        validate_upgrade_target(Some(canonical), prune_stale, review_keys)?
    {
        sys_upgrade_request(config, item, skip_admin).await?
    } else {
        let service = core_runtime::frontend_from_config(config).await?;
        let request = preset_upgrade_request(config, service.runtime(), canonical, prune_stale)?;
        if review_keys && !matches!(request, Request::App(_)) {
            bail!("--review-keys applies only to App settings");
        }
        let (mut selected, skipped, notice) =
            select_upgrade_requests(&service, vec![request], skip_admin, None).await?;
        let Some(request) = selected.pop() else {
            print_skipped_apps(&skipped, prune_stale, notice);
            finish_unchanged_upgrade(skipped.len());
            return Ok(());
        };
        request
    };
    let mut skipped = 0;
    let summary = match request {
        request @ (Request::Sys(_) | Request::App(_)) => {
            let mut plans = review::review_upgrade_plans(
                config,
                [request],
                yes,
                verbose,
                review_keys,
                skip_admin,
            )
            .await?;
            let plan = plans.remove(0);
            if review_keys && plan.converged_upgrade {
                finish_unchanged_upgrade(0);
                return Ok(());
            }
            if matches!(plan.request(), Request::Sys(_)) {
                let prepared = review::PreparedSysManaged::prepare(config, plan).await?;
                let (_, lifecycle) = sys::handle_upgrade_managed_with_result_prepared(
                    config, verbose, prepared, &mut sep,
                )
                .await?;
                let sys = sys::managed_summary(&lifecycle)?;
                skipped += sys.skipped;
                TargetUpgradeSummary::from_sys(sys)
            } else {
                let prepared = review::PreparedAppUpgrade::prepare(config, plan).await?;
                let (report, lifecycle) =
                    apps::handle_upgrade_installed_with_output_with_result_prepared(
                        config, verbose, prepared, &mut sep,
                    )
                    .await?;
                TargetUpgradeSummary::from_app(report, &lifecycle)
            }
        }
        Request::Shell(request) => {
            let (report, lifecycle) = Box::pin(
                shells::handle_upgrade_installed_target_with_result_approved(
                    config,
                    request.target.as_deref(),
                    verbose,
                    yes,
                    &mut sep,
                ),
            )
            .await?;
            TargetUpgradeSummary::from_shell(&report, &lifecycle)
        }
        _ => unreachable!("target upgrade request is App, Shell or managed Sys"),
    };

    finish_upgrade_output(&summary, skipped, &sep);
    if summary.failed > 0 {
        bail!("{} managed configuration item(s) failed", summary.failed);
    }
    Ok(())
}

fn finish_unchanged_upgrade(skipped: usize) {
    if skipped == 0 {
        println!("{}", colors::dim("Nothing to upgrade."));
    } else {
        output::footer("No changes applied", &[format!("{skipped} skipped")]);
    }
}

fn finish_upgrade_output(
    result: &TargetUpgradeSummary,
    skipped: usize,
    sep: &output::SectionSeparator,
) {
    let mut summary = config_upgrade_summary_parts(
        result.updated,
        result.other_updates,
        result.user_modified,
        result.link_conflicts,
        result.failed,
    );
    if summary.is_empty() && !result.maintenance && (skipped > 0 || !sep.has_printed()) {
        finish_unchanged_upgrade(skipped);
    } else {
        if summary.is_empty() && result.maintenance {
            summary.push("preset cache updated".into());
        }
        if skipped > 0 {
            summary.push(format!("{skipped} skipped"));
        }
        output::footer(
            if result.failed > 0 {
                "Upgrade incomplete"
            } else {
                "Done"
            },
            &summary,
        );
    }
    for line in restart_hints(result) {
        println!("{line}");
    }
}

fn restart_hints(result: &TargetUpgradeSummary) -> impl Iterator<Item = String> {
    result.restart_hints.iter().map(|hint| {
        format!(
            "  {} {}",
            colors::symbol("!"),
            colors::yellow(&output::escape_controls(hint))
        )
    })
}

#[cfg(test)]
#[tokio::test]
async fn skip_admin_reuses_the_app_observation_only_within_preflight() {
    use shine_core::plan::PlanActionV1;
    use shine_core::runtime::{
        HostOperation, InMemoryHost, PresetSnapshot, PresetSourceKind, RuntimeContext,
        RuntimePlatform,
    };

    let root = std::env::temp_dir().join(format!("shine-observe-{}", uuid::Uuid::new_v4()));
    let config = Config::new_for_test(&root);
    let mut ctx = RuntimeContext::isolated(
        root.join("home"),
        root.clone(),
        root.join("presets"),
        root.join("bin"),
        RuntimePlatform::current(),
    );
    ctx.is_external_presets = true;
    // The installed target and its source exist only in the captured runtime.
    let host = InMemoryHost::new();
    let manifest = root.join("app-manifest.toml");
    let destination = |name: &str| root.join("home").join(name).join("data");
    let content: &[u8] = b"managed";
    let receipt = |name: &str, source: &str| {
        format!(
            "[[entries]]\nsource='app/{source}'\ndestination={}\ncontent_hash={}\n",
            toml::Value::String(destination(name).to_string_lossy().into_owned()),
            shine_core::install::hash_content(content)
        )
    };
    let admin = "requires_admin=true\n[permissions]\nschema_version=1\nadministrator=true\n";
    let mut snapshot = PresetSnapshot::builder(PresetSourceKind::External);
    for (name, desired, extra) in [
        ("demo", content, ""),
        ("notes", b"updated", ""),
        ("protected", b"updated", admin),
    ] {
        let meta = format!("dest='~/{name}'\n[[files]]\nsource='data'\n{extra}");
        snapshot = snapshot
            .file(format!("app/{name}/shine.toml"), meta.into_bytes())
            .file(format!("app/{name}/data"), desired.to_vec());
    }
    let snapshot = snapshot.build();
    let service = FrontendService::new(CoreRuntime::new(host.clone(), ctx, snapshot));
    let target =
        preset_upgrade_request(&config, service.runtime(), "app/demo/data", false).unwrap();
    let check = async |request, converged: bool, excluded: &[&str], expected: [usize; 3]| {
        let start = host.operations().len();
        let mut plans = Vec::new();
        let (selected, skipped, notice) =
            select_upgrade_requests(&service, vec![request], true, Some(&mut plans))
                .await
                .unwrap();
        assert!(matches!(selected.as_slice(), [Request::App(_)]));
        assert_eq!(skipped, excluded);
        assert!(notice.is_none());
        assert_eq!(plans.len(), 1);
        assert_eq!(
            review::render_converged_upgrade(&config, &plans, false, false)
                .await
                .unwrap(),
            converged
        );
        // One read per manifest, two per selected file (fingerprint and ownership).
        let ops = host.operations();
        let ops = &ops[start..];
        assert!(ops.iter().all(|op| matches!(op, HostOperation::Read(_))));
        let reads = |path: &std::path::Path| {
            ops.iter()
                .filter(|op| matches!(op, HostOperation::Read(p) if p == path))
                .count()
        };
        let demo = reads(&destination("demo"));
        let protected = reads(&destination("protected"));
        assert_eq!([reads(&manifest), demo, protected], expected);
        plans.remove(0)
    };
    let all = app_upgrade(&config, None, false);
    check(all.clone(), true, &[], [1, 0, 0]).await;
    check(target.clone(), true, &[], [1, 0, 0]).await;
    host.put_file(&manifest, receipt("demo", "demo/data").into_bytes());
    host.put_file(destination("demo"), content.to_vec());
    check(all.clone(), true, &[], [1, 2, 0]).await;
    check(target.clone(), true, &[], [1, 2, 0]).await;
    host.put_file(destination("demo"), b"personal".to_vec());
    check(target, false, &[], [1, 2, 0]).await;

    // Classify all three once, then review both ordinary categories together.
    let mut records = String::new();
    for name in ["demo", "notes", "protected"] {
        records.push_str(&receipt(name, &format!("{name}/data")));
        host.put_file(destination(name), content.to_vec());
    }
    host.put_file(&manifest, records.into_bytes());
    let plan = check(all, false, &["protected"], [2, 4, 2]).await;
    assert!(plan.is_ready());
    let required = &plan.permissions.required;
    assert!(!required.contains(&PermissionV1::Administrator));
    assert!(!plan.steps.iter().any(|s| s.target == "app/protected"));
    assert!(
        plan.steps
            .iter()
            .any(|s| s.target == "app/notes" && s.action == PlanActionV1::Update)
    );

    // The privileged end is last. A single forward pass would leave earlier owners selected.
    let chain = receipt("demo", "retired/old")
        + &receipt("notes", "demo/old")
        + &receipt("protected", "notes/old")
        + &receipt("keep", "protected/old");
    host.put_file(&manifest, chain.into_bytes());
    host.put_file(destination("keep"), content.to_vec());
    let request = app_upgrade(&config, None, true);
    let (selected, skipped, notice) = select_upgrade_requests(&service, vec![request], true, None)
        .await
        .unwrap();
    assert!(selected.is_empty());
    assert_eq!(skipped, ["demo", "notes", "protected", "retired"]);
    assert!(notice.is_none());
}
