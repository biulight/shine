//! Side-effect-free Preset authoring reports over synthetic host state.

use super::validation::{
    PresetSourceScope, load_preset_source_scope, validate_preset_source_scope,
};
use super::{
    AppPlanRequest, CoreRuntime, InMemoryHost, OpaqueSecretVersion, PlanningInputVersions,
    PresetTreeHost, RuntimeContext, RuntimePlatform, ShellPlanRequest, SysBootstrapPlanRequest,
    SysItemMode, SysManagedPlanRequest,
};
use crate::lifecycle::LifecycleOperation;
use crate::plan::{CodeBoundaryV2, PermissionResolutionV1, PlanOperationV1, PlanStepV1, PlanV1};
use crate::trust::TrustGrantV1;
use schemars::JsonSchema;
use serde::Serialize;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use super::validation::{PresetDiagnostic, PresetDiagnosticSeverity};

pub const PRESET_AUTHORING_PLAN_SCHEMA_VERSION: u32 = 3;

pub(super) fn synthetic_root() -> PathBuf {
    // Path semantics follow the compiling host, independently of the simulated platform.
    #[cfg(windows)]
    let root = PathBuf::from(r"C:\shine-author");
    #[cfg(not(windows))]
    let root = PathBuf::from("/shine-author");
    root
}

#[derive(Clone, Debug, Eq, JsonSchema, PartialEq, Serialize)]
pub struct PresetAuthoringPlanAssumptionsV1 {
    pub lifecycle_state: String,
    pub environment: String,
    pub secrets: String,
    pub trust_grants: String,
    pub detected_commands: String,
    pub administrator: bool,
}

impl Default for PresetAuthoringPlanAssumptionsV1 {
    fn default() -> Self {
        Self {
            lifecycle_state: "empty".to_string(),
            environment: "absent".to_string(),
            secrets: "absent".to_string(),
            trust_grants: "none".to_string(),
            detected_commands: "absent".to_string(),
            administrator: false,
        }
    }
}

#[derive(Clone, Debug, Eq, JsonSchema, PartialEq, Serialize)]
pub struct PresetAuthoringPlanSectionV1 {
    pub kind: String,
    pub target: String,
    pub operation: PlanOperationV1,
    pub ready: bool,
    pub steps: Vec<PlanStepV1>,
    pub permissions: PermissionResolutionV1,
    pub author_capabilities: crate::plan::PermissionSetV1,
    pub code_boundaries: Vec<CodeBoundaryV2>,
    pub code_analysis: Vec<crate::analysis::Scope>,
}

#[derive(Clone, Debug, Eq, JsonSchema, PartialEq, Serialize)]
pub struct PresetAuthoringPlanReportV1 {
    pub schema_version: u32,
    pub valid: bool,
    pub complete: bool,
    pub ready: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
    pub platform: String,
    pub assumptions: PresetAuthoringPlanAssumptionsV1,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub diagnostics: Vec<PresetDiagnostic>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub plans: Vec<PresetAuthoringPlanSectionV1>,
}

pub type PresetAuthoringPlanReportV2 = PresetAuthoringPlanReportV1;

impl PresetAuthoringPlanReportV1 {
    fn empty(platform: RuntimePlatform) -> Self {
        Self {
            schema_version: PRESET_AUTHORING_PLAN_SCHEMA_VERSION,
            valid: false,
            complete: true,
            ready: false,
            target: None,
            platform: platform.as_str().to_string(),
            assumptions: PresetAuthoringPlanAssumptionsV1::default(),
            diagnostics: Vec::new(),
            plans: Vec::new(),
        }
    }
}

#[derive(Clone)]
pub(super) struct PresetAuthoringSyntheticState {
    pub host: InMemoryHost,
    pub environment: BTreeMap<String, String>,
    pub secret_versions: BTreeMap<String, String>,
    pub path_env: Option<String>,
    pub running_as_admin: bool,
    pub trust_grants: Vec<TrustGrantV1>,
    pub lifecycle_state_present: bool,
}

impl PresetAuthoringSyntheticState {
    pub(super) fn empty(host: InMemoryHost) -> Self {
        Self {
            host,
            environment: BTreeMap::new(),
            secret_versions: BTreeMap::new(),
            path_env: None,
            running_as_admin: false,
            trust_grants: Vec::new(),
            lifecycle_state_present: false,
        }
    }

    pub(super) fn context(&self, platform: RuntimePlatform) -> RuntimeContext {
        let root = synthetic_root();
        let home = root.join("home");
        let shine = home.join(".shine");
        let mut context = RuntimeContext::isolated(
            home,
            shine.clone(),
            root.join("presets"),
            shine.join("bin"),
            platform,
        );
        // Preview the requested platform, never the compiling host's default shell.
        context.shell = if platform == RuntimePlatform::Windows {
            super::ShellType::PowerShell
        } else {
            super::ShellType::Zsh
        };
        if platform == RuntimePlatform::Windows {
            context.shell_config_paths = vec![
                context
                    .home_dir
                    .join("Documents/PowerShell/Microsoft.PowerShell_profile.ps1"),
                context
                    .home_dir
                    .join("Documents/WindowsPowerShell/Microsoft.PowerShell_profile.ps1"),
            ];
        }
        context.is_external_presets = true;
        context.running_as_admin = self.running_as_admin;
        context.path_env = self.path_env.clone();
        context.env = self.environment.clone();
        context.trust_grants = self.trust_grants.clone();
        for (name, version) in &self.secret_versions {
            context
                .env
                .insert(name.clone(), format!("<secret-version:{version}>"));
        }
        context
    }

    fn assumptions(&self) -> PresetAuthoringPlanAssumptionsV1 {
        PresetAuthoringPlanAssumptionsV1 {
            lifecycle_state: if self.lifecycle_state_present {
                "provided"
            } else {
                "empty"
            }
            .to_string(),
            environment: presence_summary(self.environment.len()),
            secrets: version_summary(self.secret_versions.len()),
            trust_grants: presence_summary(self.trust_grants.len()),
            detected_commands: if self.path_env.is_some() {
                "provided"
            } else {
                "absent"
            }
            .to_string(),
            administrator: self.running_as_admin,
        }
    }
}

fn presence_summary(count: usize) -> String {
    if count == 0 {
        "absent".to_string()
    } else {
        format!("provided:{count}")
    }
}

fn version_summary(count: usize) -> String {
    if count == 0 {
        "absent".to_string()
    } else {
        format!("versioned:{count}")
    }
}

pub async fn plan_preset_path(
    source_host: &impl PresetTreeHost,
    cwd: &Path,
    path: &Path,
    platform: RuntimePlatform,
) -> PresetAuthoringPlanReportV1 {
    let mut report = PresetAuthoringPlanReportV1::empty(platform);
    let scope = match load_preset_source_scope(source_host, cwd, path).await {
        Ok(scope) => scope,
        Err(diagnostic) => {
            report.diagnostics.push(PresetDiagnostic {
                severity: PresetDiagnosticSeverity::Error,
                code: diagnostic.code,
                message:
                    "preset input could not be loaded; run `shine preset validate` for path details"
                        .to_string(),
                path: None,
            });
            return report;
        }
    };
    plan_preset_source_scope(scope, platform, InMemoryHost::new()).await
}

pub(super) async fn plan_preset_source_scope(
    scope: PresetSourceScope,
    platform: RuntimePlatform,
    synthetic_host: InMemoryHost,
) -> PresetAuthoringPlanReportV1 {
    plan_preset_source_scope_with_state(
        scope,
        platform,
        PresetAuthoringSyntheticState::empty(synthetic_host),
    )
    .await
}

pub(super) async fn plan_preset_source_scope_with_state(
    scope: PresetSourceScope,
    platform: RuntimePlatform,
    state: PresetAuthoringSyntheticState,
) -> PresetAuthoringPlanReportV1 {
    plan_preset_source_scope_with_analysis(
        scope,
        platform,
        state,
        super::CodeAnalysisSession::default(),
    )
    .await
}

pub(super) async fn plan_preset_source_scope_with_analysis(
    scope: PresetSourceScope,
    platform: RuntimePlatform,
    state: PresetAuthoringSyntheticState,
    analysis: super::CodeAnalysisSession,
) -> PresetAuthoringPlanReportV1 {
    let mut report = PresetAuthoringPlanReportV1::empty(platform);
    report.assumptions = state.assumptions();
    let validation = validate_preset_source_scope(&scope).await;
    if scope.categories.len() != 1
        || (scope.canonical != scope.categories[0].root
            && scope.canonical != scope.categories[0].root.join("shine.toml"))
    {
        report.diagnostics.push(PresetDiagnostic {
            severity: PresetDiagnosticSeverity::Error,
            code: "single_category_required".to_string(),
            message: "preset plan accepts exactly one category directory or shine.toml".to_string(),
            path: None,
        });
        return report;
    }

    let category = scope.categories[0].clone();
    let target = format!("{}/{}", category.kind, category.name);
    report.target = Some(target.clone());
    if !validation.valid {
        report.diagnostics.push(PresetDiagnostic {
            severity: PresetDiagnosticSeverity::Error,
            code: "preset_validation_failed".to_string(),
            message: format!("{target} failed static validation"),
            path: None,
        });
        // Local validation can quote source lines and metadata values. Build the shareable
        // diagnostic from its stable code and the manifest's numeric syntax location only.
        let location = scope
            .snapshot
            .get(&format!("{target}/shine.toml"))
            .and_then(manifest_syntax_location);
        for diagnostic in validation
            .categories
            .into_iter()
            .flat_map(|c| c.diagnostics)
            .filter(|d| d.severity == PresetDiagnosticSeverity::Error)
        {
            let message = match location {
                _ if diagnostic.code == "sys_managed_file_removed" => {
                    crate::runtime::REMOVED_FILE_DRIVER.into()
                }
                Some((line, column)) => {
                    format!("Invalid shine.toml at line {line}, column {column}.")
                }
                None => "Invalid preset metadata; run `shine preset validate` for details.".into(),
            };
            report.diagnostics.push(PresetDiagnostic {
                severity: diagnostic.severity,
                code: diagnostic.code,
                message,
                path: None,
            });
        }
        return report;
    }
    report.diagnostics.extend(
        validation.categories[0]
            .diagnostics
            .iter()
            .filter(|diagnostic| diagnostic.severity == PresetDiagnosticSeverity::Warning)
            .cloned()
            .map(|mut diagnostic| {
                diagnostic.path = None;
                diagnostic
            }),
    );

    let sys_platform = match (category.kind, category.name.as_str()) {
        ("sys", "arch" | "ubuntu") => Some(RuntimePlatform::Linux),
        ("sys", "macos") => Some(RuntimePlatform::Macos),
        ("sys", "windows") => Some(RuntimePlatform::Windows),
        _ => None,
    };
    if let Some(required) = sys_platform
        && required != platform
    {
        report.diagnostics.push(PresetDiagnostic {
            severity: PresetDiagnosticSeverity::Error,
            code: "sys_category_platform_mismatch".into(),
            message: format!(
                "{target} requires platform {} but the selected platform is {}",
                required.as_str(),
                platform.as_str()
            ),
            path: None,
        });
        return report;
    }
    let context = state.context(platform);
    let mut input_versions = PlanningInputVersions::default();
    for (name, version) in &state.secret_versions {
        input_versions.insert_secret_version(name, OpaqueSecretVersion::new(version));
    }
    let mut runtime = CoreRuntime::new(state.host, context, scope.snapshot);
    runtime.analysis = analysis;
    let planned = build_sections(&runtime, category.kind, &category.name, &input_versions).await;
    match planned {
        Ok(plans) if !plans.is_empty() => {
            report.valid = true;
            report.ready = plans.iter().all(|plan| plan.ready);
            report.plans = plans;
        }
        Ok(_) => report.diagnostics.push(PresetDiagnostic {
            severity: PresetDiagnosticSeverity::Error,
            code: "no_plannable_items".to_string(),
            message: format!("{target} contains no lifecycle items to plan"),
            path: None,
        }),
        Err(error) => {
            if let Some(terminal) = error.downcast_ref::<crate::analysis::TerminalFailure>() {
                report.complete = false;
                report.diagnostics.push(PresetDiagnostic {
                    severity: PresetDiagnosticSeverity::Error,
                    code: terminal.to_string(),
                    message: "Analysis terminated; this hypothetical plan is incomplete.".into(),
                    path: None,
                });
                return report;
            }
            report.diagnostics.push(PresetDiagnostic {
                severity: PresetDiagnosticSeverity::Error,
                code: "authoring_plan_failed".to_string(),
                message: format!(
                    "Core could not build a hypothetical first-install plan for {target}"
                ),
                path: None,
            });
        }
    }
    report
}

fn manifest_syntax_location(bytes: &[u8]) -> Option<(usize, usize)> {
    let text = std::str::from_utf8(bytes).ok()?;
    let error = toml::from_str::<toml::Table>(text).err()?;
    let before = text.get(..error.span()?.start)?;
    let line = before.bytes().filter(|&b| b == b'\n').count() + 1;
    let column = before.rsplit('\n').next()?.chars().count() + 1;
    Some((line, column))
}

async fn build_sections(
    runtime: &CoreRuntime<InMemoryHost>,
    kind: &str,
    name: &str,
    input_versions: &PlanningInputVersions,
) -> anyhow::Result<Vec<PresetAuthoringPlanSectionV1>> {
    match kind {
        "app" => Ok(vec![section(
            "lifecycle-install",
            format!("app/{name}"),
            runtime
                .plan_apps(AppPlanRequest {
                    operation: LifecycleOperation::Install,
                    target: Some(name.to_string()),
                    force: false,
                    purge: false,
                    prune_stale: false,
                    adopt_json_keys: Default::default(),
                    input_versions: input_versions.clone(),
                })
                .await?,
        )]),
        "shell" => Ok(vec![section(
            "lifecycle-install",
            format!("shell/{name}"),
            runtime
                .plan_shells(ShellPlanRequest {
                    operation: LifecycleOperation::Install,
                    target: Some(name.to_string()),
                    force: false,
                    purge: false,
                    input_versions: input_versions.clone(),
                })
                .await?,
        )]),
        "sys" => {
            let loaded = runtime.load_sys_preset(name).await?;
            let mut managed = Vec::new();
            let mut bootstrap = Vec::new();
            for item in loaded.manifest.items {
                match item.mode {
                    SysItemMode::Managed => managed.push(item.id),
                    SysItemMode::Init => bootstrap.push(item.id),
                }
            }
            let mut sections = Vec::new();
            if !managed.is_empty() {
                sections.push(section(
                    "managed-install",
                    format!("sys/{name}"),
                    runtime
                        .plan_managed_sys(SysManagedPlanRequest {
                            skip_admin: false,
                            operation: LifecycleOperation::Install,
                            os_id: name.to_string(),
                            target: None,
                            input_versions: input_versions.clone(),
                        })
                        .await?,
                ));
            }
            if !bootstrap.is_empty() {
                let sys_shell = if runtime.context().platform == RuntimePlatform::Windows {
                    "powershell"
                } else {
                    "zsh"
                };
                sections.push(section(
                    "bootstrap",
                    format!("sys/{name}"),
                    runtime
                        .plan_synthetic_sys_bootstrap(SysBootstrapPlanRequest {
                            os_id: name.to_string(),
                            item_ids: bootstrap,
                            sys_shell: sys_shell.to_string(),
                            input_versions: input_versions.clone(),
                        })
                        .await?,
                ));
            }
            Ok(sections)
        }
        _ => unreachable!("validated preset kind"),
    }
}

fn section(kind: &str, target: String, plan: PlanV1) -> PresetAuthoringPlanSectionV1 {
    PresetAuthoringPlanSectionV1 {
        kind: kind.to_string(),
        target,
        operation: plan.operation,
        ready: plan.is_ready(),
        steps: plan.steps,
        permissions: plan.permissions,
        author_capabilities: plan.author_capabilities,
        code_boundaries: plan.code_boundaries,
        code_analysis: plan.code_analysis.into_iter().map(|b| b.scope).collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime::HostOperation;

    async fn linux_plan(source: &InMemoryHost, target: &str) -> PresetAuthoringPlanReportV1 {
        plan_preset_path(
            source,
            Path::new("/repo"),
            Path::new(target),
            RuntimePlatform::Linux,
        )
        .await
    }

    fn proxy_source() -> InMemoryHost {
        let source = InMemoryHost::new();
        let root = Path::new("/repo/shell/proxy");
        source.put_file(
            root.join("shine.toml"),
            br#"
[[files]]
source = "set_proxy.sh"
target = "setproxy"
needs_source = true
platforms = ["unix"]
[files.permissions]
schema_version = 1

[[files]]
source = "set_proxy.ps1"
target = "setproxy"
needs_source = true
platforms = ["windows"]
[files.permissions]
schema_version = 1
"#
            .to_vec(),
        );
        for name in ["set_proxy.sh", "set_proxy.ps1"] {
            source.put_file(
                root.join(name),
                b"# shine-template: true\n# @@HTTP_PROXY_PORT@@\n".to_vec(),
            );
        }
        source
    }

    #[tokio::test]
    async fn proxy_authoring_templates_block_safely_on_all_platforms() {
        for platform in RuntimePlatform::ALL {
            let source = proxy_source();
            let scope =
                load_preset_source_scope(&source, Path::new("/repo"), Path::new("shell/proxy"))
                    .await
                    .unwrap();
            assert!(validate_preset_source_scope(&scope).await.valid);
            // The captured source, not any subsequent source-host change, is authoritative.
            source.put_file(
                "/repo/shell/proxy/shine.toml",
                b"invalid source after capture".to_vec(),
            );
            let host = InMemoryHost::new();
            let blocked = plan_preset_source_scope(scope.clone(), platform, host.clone()).await;
            assert!(blocked.valid, "{platform:?}: {:?}", blocked.diagnostics);
            assert!(!blocked.ready);
            assert!(blocked.plans[0].steps.iter().any(|step| {
                step.target == "shell/proxy/setproxy"
                    && step.action == crate::plan::PlanActionV1::Blocked
                    && step.diagnostic_codes == ["shell_template_inputs_missing"]
            }));
            assert!(
                host.operations()
                    .iter()
                    .all(|op| matches!(op, HostOperation::Read(_)))
            );
            let mut state = PresetAuthoringSyntheticState::empty(InMemoryHost::new());
            state
                .environment
                .insert("HTTP_PROXY_PORT".into(), "private-template-value".into());
            let supplied_host = state.host.clone();
            let supplied = plan_preset_source_scope_with_state(scope, platform, state).await;
            assert!(
                supplied.valid && !supplied.ready,
                "{platform:?}: {supplied:?}"
            );
            assert!(supplied.plans[0].steps.iter().any(|step| {
                step.diagnostic_codes
                    .iter()
                    .any(|code| code == "shell_external_code_not_allowed")
            }));
            assert!(
                supplied_host
                    .operations()
                    .iter()
                    .all(|op| matches!(op, HostOperation::Read(_)))
            );
            let json = serde_json::to_string(&supplied).unwrap();
            let windows = platform == RuntimePlatform::Windows;
            assert_eq!(json.contains("set_proxy.ps1"), windows, "{json}");
            assert_eq!(json.contains("set_proxy.sh"), !windows, "{json}");
            assert_eq!(json.contains("Microsoft.PowerShell_profile.ps1"), windows);
            for report in [&blocked, &supplied] {
                let json = serde_json::to_string(report).unwrap();
                for forbidden in [
                    "/repo",
                    "shine-author",
                    "private-template-value",
                    "HTTP_PROXY_PORT",
                    "undefined template",
                    "fingerprint",
                    "source_digest",
                    "state_digest",
                    "PlanApproval",
                    "argv",
                ] {
                    assert!(!json.contains(forbidden), "leaked {forbidden}: {json}");
                }
                assert_eq!(report.assumptions.trust_grants, "absent");
                assert_eq!(report.assumptions.secrets, "absent");
            }
        }
    }

    fn app_source() -> InMemoryHost {
        let host = InMemoryHost::new();
        host.put_file(
            "/repo/app/demo/shine.toml",
            b"description = 'Demo'\ndest = '~/.config/demo'\n[permissions]\nschema_version = 1\n[[files]]\nsource = 'config.toml'\n"
                .to_vec(),
        );
        host.put_file("/repo/app/demo/config.toml", b"value = true\n".to_vec());
        host
    }

    #[tokio::test]
    async fn app_authoring_plan_is_deterministic_and_has_no_private_path() {
        let source = app_source();
        let first = linux_plan(&source, "app/demo").await;
        let second = linux_plan(&source, "app/demo/shine.toml").await;

        assert!(first.valid);
        assert!(first.ready);
        assert_eq!(first.target.as_deref(), Some("app/demo"));
        assert_eq!(first, second);
        let json = serde_json::to_string(&first).unwrap();
        assert!(!json.contains("/repo"));
        assert!(!json.contains("shine-author"));
        assert!(!json.contains("PlanApproval"));
    }

    #[tokio::test]
    async fn authoring_plan_uses_observation_only_synthetic_state() {
        let source = app_source();
        let scope = load_preset_source_scope(&source, Path::new("/repo"), Path::new("app/demo"))
            .await
            .unwrap();
        let synthetic = InMemoryHost::new();
        let report =
            plan_preset_source_scope(scope, RuntimePlatform::Linux, synthetic.clone()).await;

        assert!(report.valid);
        assert!(synthetic.operations().iter().all(|operation| matches!(
            operation,
            HostOperation::Read(_) | HostOperation::InspectSplitDns { .. }
        )));
    }

    #[tokio::test]
    async fn authoring_validation_errors_exclude_toml_source_lines() {
        let host = InMemoryHost::new();
        for kind in ["app", "shell", "sys"] {
            let target = format!("{kind}/demo");
            host.put_file(
                format!("/repo/{target}/shine.toml"),
                b"description = 'LOCAL_DRAFT_MARKER' trailing\n".to_vec(),
            );
            let report = linux_plan(&host, &target).await;
            assert!(!report.valid);
            assert_eq!(report.target.as_deref(), Some(target.as_str()));
            assert_eq!(report.diagnostics[1].code, "invalid_metadata");
            assert!(report.diagnostics[1].message.contains("line 1, column 36"));
            let json = serde_json::to_string(&report).unwrap();
            assert!(!json.contains("LOCAL_DRAFT_MARKER"), "{json}");
            assert!(!json.contains("/repo"));
        }
    }

    #[tokio::test]
    async fn invalid_authoring_plan_includes_safe_validation_details() {
        let source = app_source();
        source.put_file(
            "/repo/app/demo/shine.toml",
            b"dest = '~/.config/demo'\n[permissions]\nschema_version = 3\n[[files]]\nsource = 'config.toml'\n"
                .to_vec(),
        );

        let report = linux_plan(&source, "app/demo").await;

        assert!(!report.valid);
        assert_eq!(report.diagnostics[0].code, "preset_validation_failed");
        assert_eq!(report.diagnostics[1].code, "unsupported_permission_schema");
        assert!(report.diagnostics.iter().all(|item| item.path.is_none()));
        assert!(!serde_json::to_string(&report).unwrap().contains("/repo"));
    }

    #[tokio::test]
    async fn repository_scope_is_rejected_without_planning_categories() {
        let report = linux_plan(&app_source(), ".").await;

        assert!(!report.valid);
        assert_eq!(report.diagnostics[0].code, "single_category_required");
        assert!(report.plans.is_empty());
    }

    #[tokio::test]
    async fn sys_authoring_plan_partitions_managed_and_bootstrap_items() {
        let source = InMemoryHost::new();
        source.put_file(
            "/repo/sys/demo/shine.toml",
            br#"version = 2
description = "Demo system"

[[items]]
id = "managed"
label = "Managed"
mode = "managed"
driver = 'split-dns'
requires_admin = true
required_env = ['DOMAIN', 'SERVERS']
permissions = {schema_version=1, administrator=true, environment=[{name='DOMAIN',sensitivity='plain'},{name='SERVERS',sensitivity='plain'}],system=[{capability='split-dns',resource='private-domain'}]}
[items.config]
domain_env = 'DOMAIN'
servers_env = 'SERVERS'

[[items]]
id = "bootstrap"
label = "Bootstrap"
detect = { kind = "command", command = "demo" }
install = { kind = "script", path = "install.sh" }
[items.permissions]
schema_version = 1
filesystem = [{ access = ["execute"], base = "preset", path = "install.sh" }]
commands = ["sh"]
"#
            .to_vec(),
        );
        source.put_file("/repo/sys/demo/managed.txt", b"managed\n".to_vec());
        source.put_file("/repo/sys/demo/install.sh", b"#!/bin/sh\n".to_vec());

        let report = linux_plan(&source, "sys/demo").await;

        assert!(report.valid, "{:?}", report.diagnostics);
        assert_eq!(report.plans.len(), 2);
        assert_eq!(report.plans[0].kind, "managed-install");
        assert_eq!(report.plans[1].kind, "bootstrap");
        assert_eq!(report.plans[1].operation, PlanOperationV1::SysBootstrap);
        assert!(!report.ready);
    }
}
