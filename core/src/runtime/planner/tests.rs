use super::*;
use crate::plan::OpaqueCodeScopeV1;
use crate::runtime::tests::assert_only_reads_and_locks;
use crate::runtime::{
    FileMetadata, HostError, HostOperation, InMemoryHost, PresetSnapshot, PresetSourceKind,
    RuntimeContext, RuntimePlatform, SplitDnsRequest, SplitDnsState, SysRunEntry,
};
use crate::runtime::{RecoveryCheck, RecoveryChecks, RecoveryIssue};
use std::future::Future;
use std::pin::Pin;

async fn recovery_checks(runtime: &CoreRuntime<InMemoryHost>) -> RecoveryChecks {
    let host = runtime.host();
    let since = host.operations().len();
    let checks = RecoveryChecks::inspect(
        host,
        &runtime.context().home_dir,
        &runtime.context().shine_dir,
        None,
    )
    .await;
    assert!(
        host.operations()[since..]
            .iter()
            .all(|op| matches!(op, HostOperation::Read(_)))
    );
    checks
}

#[track_caller]
fn assert_file_permissions(
    runtime: &CoreRuntime<InMemoryHost>,
    plan: &PlanV1,
    expected: &[(FilesystemAccessV1, &std::path::Path)],
) {
    for &(access, path) in expected {
        let permission = PermissionV1::Filesystem {
            access,
            path: review_path(runtime.context(), path),
        };
        assert!(
            plan.permissions.required.contains(&permission),
            "missing {permission:?}"
        );
    }
}

#[track_caller]
fn assert_plan_diagnostic(plan: &PlanV1, code: &str) {
    assert!(
        plan.steps
            .iter()
            .any(|step| step.diagnostic_codes.iter().any(|actual| actual == code)),
        "missing plan diagnostic {code}"
    );
}

async fn assert_frontend_journal(
    runtime: &CoreRuntime<InMemoryHost>,
    kind: crate::frontend::CapabilityKindV1,
    ready: bool,
) {
    use crate::frontend::{FrontendService, OperationStateV1};
    let expected = match kind {
        crate::frontend::CapabilityKindV1::App => {
            runtime.plan_app_operation_recovery().await.unwrap()
        }
        crate::frontend::CapabilityKindV1::Shell => {
            runtime.plan_shell_operation_recovery().await.unwrap()
        }
        crate::frontend::CapabilityKindV1::Sys => {
            runtime.plan_sys_operation_recovery().await.unwrap()
        }
    };
    let since = runtime.host().operations().len();
    let service = FrontendService::new(CoreRuntime::new(
        runtime.host().clone(),
        runtime.context().clone(),
        runtime.presets().clone(),
    ));
    let report = service.operation_state(kind).await.unwrap();
    assert_eq!(
        report.state,
        if ready {
            OperationStateV1::RecoveryReady
        } else {
            OperationStateV1::RecoveryBlocked
        }
    );
    assert_eq!(
        serde_json::to_value(report.recovery_plan.as_ref().unwrap()).unwrap(),
        serde_json::to_value(expected).unwrap()
    );
    let progress = report.journal.as_ref().unwrap();
    assert!(
        progress.prepared_actions + progress.applied_actions + progress.receipt_committed_actions
            > 0
    );
    let encoded = serde_json::to_string(&report).unwrap();
    let private_root = serde_json::to_string(&runtime.context().home_dir).unwrap();
    assert!(
        !encoded.contains(private_root.trim_matches('"')),
        "{encoded}"
    );
    assert!(!encoded.contains("approved_permissions"));
    assert!(
        runtime.host().operations()[since..]
            .iter()
            .all(|op| matches!(
                op,
                HostOperation::Read(_) | HostOperation::InspectSplitDns { .. }
            ))
    );
}
async fn frontend_recover(
    runtime: &CoreRuntime<InMemoryHost>,
    request: crate::frontend::ReviewRequest,
    expected: &PlanV1,
) {
    use crate::frontend::{ExecutionOptions, ExecutionResultV1, FrontendService};
    let service = FrontendService::new(CoreRuntime::new(
        runtime.host().clone(),
        runtime.context().clone(),
        runtime.presets().clone(),
    ));
    let readonly = service.read_only().request_review(&request).await.unwrap();
    assert_eq!(
        serde_json::to_value(&readonly.plan).unwrap(),
        serde_json::to_value(expected).unwrap()
    );
    let trusted = service.into_trusted();
    let reviewed = trusted.review(request).await.unwrap();
    let approved = reviewed.approve_after_human_confirmation().unwrap();
    let mut events = Vec::new();
    let execution = trusted
        .apply(
            approved,
            ExecutionOptions::default(),
            &mut super::super::NullObserver,
            &mut Interaction,
            &mut events,
        )
        .await
        .unwrap();
    assert!(matches!(
        execution.report.result,
        ExecutionResultV1::Recovery { .. }
    ));
    assert_eq!(execution.report.operation, expected.operation);
    let encoded = serde_json::to_string(&execution.report).unwrap();
    assert!(!encoded.contains("approved_permissions"));
    assert!(!encoded.contains(runtime.context().home_dir.to_string_lossy().as_ref()));
    assert_eq!(events.len(), 2);
}

struct Interaction;

impl RuntimeInteraction for Interaction {
    fn confirm(&mut self, _code: &'static str, default: bool) -> Result<bool> {
        Ok(default)
    }

    fn authorize_admin<'a>(
        &'a mut self,
        _item_count: usize,
    ) -> Pin<Box<dyn Future<Output = Result<bool>> + Send + 'a>> {
        Box::pin(async { Ok(true) })
    }

    fn select_many(
        &mut self,
        _code: &'static str,
        _choices: &[String],
        defaults: &[String],
    ) -> Result<Vec<String>> {
        Ok(defaults.to_vec())
    }
}

struct NoAdminInteraction;

impl RuntimeInteraction for NoAdminInteraction {
    fn confirm(&mut self, _code: &'static str, default: bool) -> Result<bool> {
        Ok(default)
    }

    fn authorize_admin<'a>(
        &'a mut self,
        _item_count: usize,
    ) -> Pin<Box<dyn Future<Output = Result<bool>> + Send + 'a>> {
        Box::pin(async { panic!("preserved App files must not request administrator access") })
    }

    fn select_many(
        &mut self,
        _code: &'static str,
        _choices: &[String],
        defaults: &[String],
    ) -> Result<Vec<String>> {
        Ok(defaults.to_vec())
    }
}

#[derive(Clone)]
struct ObservationOnlyHost(InMemoryHost, std::process::ExitStatus);

impl FileSystemObservationHost for ObservationOnlyHost {
    fn canonicalize<'a>(
        &'a self,
        path: &'a Path,
    ) -> Pin<Box<dyn Future<Output = Result<PathBuf, HostError>> + Send + 'a>> {
        self.0.canonicalize(path)
    }
    fn read<'a>(
        &'a self,
        path: &'a Path,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<u8>, HostError>> + Send + 'a>> {
        self.0.read(path)
    }
    fn metadata<'a>(
        &'a self,
        path: &'a Path,
    ) -> Pin<Box<dyn Future<Output = Result<FileMetadata, HostError>> + Send + 'a>> {
        self.0.metadata(path)
    }
    fn read_dir<'a>(
        &'a self,
        path: &'a Path,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<PathBuf>, HostError>> + Send + 'a>> {
        self.0.read_dir(path)
    }
    fn read_link<'a>(
        &'a self,
        path: &'a Path,
    ) -> Pin<Box<dyn Future<Output = Result<PathBuf, HostError>> + Send + 'a>> {
        self.0.read_link(path)
    }
}

impl SplitDnsObservationHost for ObservationOnlyHost {
    fn inspect_split_dns<'a>(
        &'a self,
        request: &'a SplitDnsRequest,
    ) -> Pin<Box<dyn Future<Output = Result<SplitDnsState>> + Send + 'a>> {
        Box::pin(async move {
            let observed = self.0.inspect_split_dns(request).await?;
            if request.os_id == "windows" && observed.exists {
                // Seed NRPT query JSON and use the real Windows projection, including
                // returning request.content when the live rule exactly matches.
                return crate::runtime::host::decode_windows_split_dns_state(
                    request,
                    self.1,
                    &observed.content,
                );
            }
            Ok(observed)
        })
    }
}

fn runtime(snapshot: PresetSnapshot) -> CoreRuntime<InMemoryHost> {
    let home = std::env::temp_dir().join("shine-planner-home");
    let shine = home.join(".shine");
    let mut context = RuntimeContext::isolated(
        home.clone(),
        shine.clone(),
        shine.join("presets"),
        shine.join("bin"),
        RuntimePlatform::Linux,
    );
    context.shell = super::super::ShellType::Bash;
    CoreRuntime::new(InMemoryHost::new(), context, snapshot)
}

fn app_request(operation: LifecycleOperation, target: Option<&str>) -> AppPlanRequest {
    AppPlanRequest {
        operation,
        target: target.map(str::to_owned),
        force: false,
        purge: false,
        prune_stale: false,
        adopt_json_keys: Default::default(),
        input_versions: PlanningInputVersions::default(),
    }
}

#[track_caller]
fn approval_for(plan: &PlanV1) -> PlanApprovalV1 {
    PlanApprovalV1::for_reviewed_plan(plan).unwrap()
}

async fn review_and_approve_app(
    runtime: &CoreRuntime<InMemoryHost>,
    request: &AppPlanRequest,
) -> PlanApprovalV1 {
    let plan = runtime.plan_apps(request.clone()).await.unwrap();
    PlanApprovalV1::for_reviewed_plan(&plan).unwrap()
}

async fn install_app_approved(
    runtime: &CoreRuntime<InMemoryHost>,
    request: AppPlanRequest,
    approval: &PlanApprovalV1,
) -> Result<AppLifecycleReport> {
    runtime
        .install_apps_approved(
            request,
            approval,
            &mut crate::runtime::NullObserver,
            &mut Interaction,
        )
        .await
}

async fn upgrade(
    runtime: &CoreRuntime<InMemoryHost>,
    request: AppPlanRequest,
    approval: &PlanApprovalV1,
) -> Result<AppUpgradeLifecycleReport> {
    upgrade_with(runtime, request, approval, &mut Interaction).await
}

async fn upgrade_with(
    runtime: &CoreRuntime<InMemoryHost>,
    request: AppPlanRequest,
    approval: &PlanApprovalV1,
    interaction: &mut impl RuntimeInteraction,
) -> Result<AppUpgradeLifecycleReport> {
    runtime
        .upgrade_apps_approved(
            request,
            approval,
            AppApprovedUpgradeOptions::default(),
            &mut crate::runtime::NullObserver,
            interaction,
        )
        .await
}

async fn assert_no_app_journal(runtime: &CoreRuntime<InMemoryHost>) {
    let journal = runtime
        .context()
        .shine_dir
        .join(crate::runtime::APP_OPERATION_JOURNAL_FILE);
    let error = runtime
        .host()
        .read(&journal)
        .await
        .expect_err("unexpected App operation journal");
    assert!(error.is_not_found(), "{error:?}");
}

async fn app_manifest(runtime: &CoreRuntime<InMemoryHost>) -> AppManifest {
    AppManifest::load(runtime.host(), &runtime.context().shine_dir)
        .await
        .unwrap()
}

fn static_copy_app_snapshot(content: &[u8]) -> PresetSnapshot {
    PresetSnapshot::builder(PresetSourceKind::Embedded)
            .file(
                "app/demo/shine.toml",
                b"dest = '~/.config/demo'\n[permissions]\nschema_version = 1\n[[files]]\nsource = 'config.toml'\n".to_vec(),
            )
            .file("app/demo/config.toml", content.to_vec())
            .build()
}

fn app_backup_fixture() -> (CoreRuntime<InMemoryHost>, PathBuf, PathBuf) {
    let snapshot = static_copy_app_snapshot(b"desired");
    let runtime = runtime(snapshot);
    let destination = runtime.context().home_dir.join(".config/demo/config.toml");
    let backup = crate::install::backup_path(&destination);
    runtime
        .host()
        .put_file(&destination, b"user-original".to_vec());
    (runtime, destination, backup)
}

fn privileged_static_copy_app_snapshot() -> PresetSnapshot {
    PresetSnapshot::builder(PresetSourceKind::Embedded)
            .file(
                "app/demo/shine.toml",
                b"dest = '/etc/demo'\n[permissions]\nschema_version = 1\nadministrator = true\n[[files]]\nsource = 'config.toml'\nrequires_admin = true\n".to_vec(),
            )
            .file("app/demo/config.toml", b"managed".to_vec())
            .build()
}

async fn generated_handoff(
    auto: bool,
    mode: &str,
    fallback: &[u8],
) -> (CoreRuntime<InMemoryHost>, PathBuf, AppManifest) {
    let metadata = format!(
        "dest='~/shared'\n[permissions]\nschema_version=1\nenvironment=[{{name='ENABLE',sensitivity='plain'}}]\n\
             [[files]]\nsource='config.toml'\n[[files]]\nsource='data'\n\
             {mode}generator={{script='gen.sh',when_env='ENABLE',auto={auto},env=[{{source='ENABLE',sensitivity='plain'}}]}}\n"
    );
    let rt = runtime(
        PresetSnapshot::builder(PresetSourceKind::Embedded)
            .file("app/b/shine.toml", metadata.into_bytes())
            .file("app/b/config.toml", b"managed".to_vec())
            .file("app/b/data", fallback.to_vec())
            .file("app/b/gen.sh", b"#!/bin/sh\nexit 7".to_vec())
            .build(),
    );
    let dir = rt.context().home_dir.join("shared");
    let path = dir.join("data");
    let manifest = seed_app_copies(
        &rt,
        &[
            ("app/a/config.toml", &path, b"old"),
            ("app/b/config.toml", &dir.join("config.toml"), b"managed"),
        ],
    )
    .await;
    (rt, path, manifest)
}

fn copy_entry(source: &str, destination: &Path, installed: &[u8]) -> AppEntry {
    AppEntry {
        source: source.to_owned(),
        destination: destination.to_owned(),
        backup: None,
        content_hash: crate::install::hash_content(installed),
        install_strategy: crate::install::AppInstallStrategy::Copy,
        uses_env: false,
        requires_admin: false,
    }
}

async fn seed_app_copies(
    runtime: &CoreRuntime<InMemoryHost>,
    files: &[(&str, &Path, &[u8])],
) -> AppManifest {
    let mut manifest = AppManifest::default();
    for &(source, path, content) in files {
        runtime.host().put_file(path, content.to_vec());
        // Legacy manifests can contain multiple receipts for one logical source.
        manifest.entries.push(copy_entry(source, path, content));
    }
    manifest
        .save(runtime.host(), &runtime.context().shine_dir)
        .await
        .unwrap();
    manifest
}

fn json_entry(resource: &str, destination: &Path, key: &str, managed: &[u8]) -> AppEntry {
    let managed_keys = vec![key.to_owned()];
    AppEntry {
        source: format!("app/demo/{resource}"),
        destination: destination.to_owned(),
        backup: None,
        content_hash: crate::runtime::managed_json::managed_json_hash(managed, &managed_keys)
            .unwrap(),
        install_strategy: crate::install::AppInstallStrategy::JsonMerge {
            managed_keys,
            personal_keys: Default::default(),
        },
        uses_env: false,
        requires_admin: false,
    }
}

async fn save_app_receipt(runtime: &CoreRuntime<InMemoryHost>, entry: AppEntry) -> AppManifest {
    let manifest = AppManifest {
        schema_version: APP_MANIFEST_SCHEMA_VERSION,
        entries: vec![entry],
    };
    manifest
        .save(runtime.host(), &runtime.context().shine_dir)
        .await
        .unwrap();
    manifest
}

async fn save_previous_json_receipt(runtime: &CoreRuntime<InMemoryHost>, previous: &Path) {
    let entry = json_entry(
        "settings.json",
        previous,
        "proxy",
        br#"{"proxy":"previous"}"#,
    );
    save_app_receipt(runtime, entry).await;
}

// Preserve the supplied schema. AppManifest::save emits v2 for copies.
fn put_raw_app_manifest(runtime: &CoreRuntime<InMemoryHost>, manifest: &AppManifest) {
    runtime.host().put_file(
        runtime.context().shine_dir.join("app-manifest.toml"),
        toml::to_string(manifest).unwrap().into_bytes(),
    );
}

fn put_copy_receipt(
    runtime: &CoreRuntime<InMemoryHost>,
    destination: &Path,
    installed: &[u8],
    backup: Option<PathBuf>,
) {
    let manifest = AppManifest {
        schema_version: APP_MANIFEST_SCHEMA_VERSION,
        entries: vec![AppEntry {
            backup,
            ..copy_entry("app/demo/config.toml", destination, installed)
        }],
    };
    put_raw_app_manifest(runtime, &manifest);
}

async fn seed_static_copy_app(
    runtime: &CoreRuntime<InMemoryHost>,
    current: &[u8],
    backup_content: Option<&[u8]>,
) -> (PathBuf, Option<PathBuf>) {
    seed_copy_receipt(runtime, current, backup_content, false).await
}

async fn seed_privileged_static_copy_app(
    runtime: &CoreRuntime<InMemoryHost>,
    current: &[u8],
    backup_content: Option<&[u8]>,
) -> (PathBuf, Option<PathBuf>) {
    seed_copy_receipt(runtime, current, backup_content, true).await
}

async fn seed_copy_receipt(
    runtime: &CoreRuntime<InMemoryHost>,
    current: &[u8],
    backup_content: Option<&[u8]>,
    requires_admin: bool,
) -> (PathBuf, Option<PathBuf>) {
    let destination = if requires_admin {
        PathBuf::from("/etc/demo/config.toml")
    } else {
        runtime.context().home_dir.join(".config/demo/config.toml")
    };
    runtime.host().put_file(&destination, current.to_vec());
    let backup = backup_content.map(|content| {
        let backup = crate::install::backup_path(&destination);
        runtime.host().put_file(&backup, content.to_vec());
        backup
    });
    save_app_receipt(
        runtime,
        AppEntry {
            backup: backup.clone(),
            requires_admin,
            ..copy_entry("app/demo/config.toml", &destination, b"managed")
        },
    )
    .await;
    (destination, backup)
}

fn observation_runtime(
    snapshot: PresetSnapshot,
) -> (CoreRuntime<ObservationOnlyHost>, InMemoryHost) {
    let home = std::env::temp_dir().join("shine-observation-only-home");
    let shine = home.join(".shine");
    let inner = InMemoryHost::new();
    (
        CoreRuntime::new(
            ObservationOnlyHost(inner.clone(), Default::default()),
            RuntimeContext::isolated(
                home,
                shine.clone(),
                shine.join("presets"),
                shine.join("bin"),
                RuntimePlatform::current(),
            ),
            snapshot,
        ),
        inner,
    )
}

fn bootstrap_snapshot(source: PresetSourceKind, with_permissions: bool) -> PresetSnapshot {
    let permissions = if with_permissions {
        "permissions = { schema_version = 1 }"
    } else {
        ""
    };
    PresetSnapshot::builder(source)
        .file(
            "sys/ubuntu/shine.toml",
            format!(
                r#"version = 2
[[items]]
id = 'tool'
label = 'Tool'
{permissions}
detect = {{ kind = 'path', path = '$HOME/.tool-present' }}
install = {{ kind = 'package', provider = 'homebrew', package = 'tool' }}
"#
            )
            .into_bytes(),
        )
        .build()
}

fn bootstrap_command_snapshot() -> PresetSnapshot {
    PresetSnapshot::builder(PresetSourceKind::Embedded)
        .file(
            "sys/ubuntu/shine.toml",
            br#"version = 2
[[items]]
id = 'tool'
label = 'Tool'
permissions = { schema_version = 1 }
detect = { kind = 'command', command = 'tool', version_args = ['--version'] }
install = { kind = 'package', provider = 'homebrew', package = 'tool' }
"#
            .to_vec(),
        )
        .build()
}

fn bootstrap_request() -> SysBootstrapPlanRequest {
    SysBootstrapPlanRequest {
        os_id: "ubuntu".to_string(),
        item_ids: vec!["tool".to_string()],
        sys_shell: "bash".to_string(),
        input_versions: PlanningInputVersions::default(),
    }
}

fn static_relocation_fixture() -> (CoreRuntime<InMemoryHost>, PathBuf, PathBuf) {
    let snapshot = PresetSnapshot::builder(PresetSourceKind::Embedded)
            .file(
                "app/demo/shine.toml",
                b"dest = '~/.config/demo-next'\n[permissions]\nschema_version = 1\n[[files]]\nsource = 'config.toml'\n".to_vec(),
            )
            .file("app/demo/config.toml", b"next-managed".to_vec())
            .build();
    let runtime = runtime(snapshot);
    let previous = runtime
        .context()
        .home_dir
        .join(".config/demo-old/config.toml");
    let desired = runtime
        .context()
        .home_dir
        .join(".config/demo-next/config.toml");
    (runtime, previous, desired)
}

async fn save_previous_copy_receipt(
    runtime: &CoreRuntime<InMemoryHost>,
    previous: &std::path::Path,
    backup: Option<PathBuf>,
    requires_admin: bool,
) {
    save_app_receipt(
        runtime,
        AppEntry {
            backup,
            requires_admin,
            ..copy_entry("app/demo/config.toml", previous, b"previous-managed")
        },
    )
    .await;
}

async fn generated_relocation_fixture(
    requires_admin: bool,
) -> (
    CoreRuntime<InMemoryHost>,
    AppPlanRequest,
    PathBuf,
    PathBuf,
    PathBuf,
) {
    let snapshot = PresetSnapshot::builder(PresetSourceKind::Embedded)
        .file(
            "app/demo/shine.toml",
            br#"
dest = '~/.config/demo-next'
[permissions]
schema_version = 1
environment = [{ name = 'ENABLE', sensitivity = 'plain' }]
[[files]]
source = 'config.toml'
generator = { script = 'gen.sh', env = [{ source = 'ENABLE', sensitivity = 'plain' }], when_env = 'ENABLE', auto = true }
"#
            .to_vec(),
        )
        .file("app/demo/config.toml", b"fallback".to_vec())
        .file("app/demo/gen.sh", b"#!/bin/sh\nprintf generated".to_vec())
        .build();
    let mut runtime = runtime(snapshot);
    runtime
        .context_mut_for_test()
        .env
        .insert("ENABLE".into(), "1".into());
    let previous = runtime
        .context()
        .home_dir
        .join(".config/demo-old/config.toml");
    let desired = runtime
        .context()
        .home_dir
        .join(".config/demo-next/config.toml");
    let backup = crate::install::backup_path(&previous);
    runtime.host().put_file(&previous, b"managed".to_vec());
    runtime.host().put_file(&backup, b"user-original".to_vec());
    AppManifest {
        entries: vec![AppEntry {
            backup: Some(backup.clone()),
            requires_admin,
            ..copy_entry("app/demo/config.toml", &previous, b"managed")
        }],
        ..Default::default()
    }
    .save(runtime.host(), &runtime.context().shine_dir)
    .await
    .unwrap();
    let request = app_request(LifecycleOperation::Upgrade, Some("demo"));
    (runtime, request, previous, desired, backup)
}

fn shell_launcher_snapshot() -> PresetSnapshot {
    PresetSnapshot::builder(PresetSourceKind::Embedded)
            .file(
                "shell/demo/shine.toml",
                b"[[files]]\nsource = 'demo.sh'\ntarget = 'demo'\n[files.permissions]\nschema_version = 1\n"
                    .to_vec(),
            )
            .file("shell/demo/demo.sh", b"#!/bin/sh\necho demo\n".to_vec())
            .build()
}

fn shell_bun_launcher_snapshot() -> PresetSnapshot {
    PresetSnapshot::builder(PresetSourceKind::Embedded)
            .file(
                "shell/demo/shine.toml",
                b"[[files]]\nsource = 'demo.ts'\ntarget = 'demo'\nruntime = 'bun'\n[files.permissions]\nschema_version = 1\n"
                    .to_vec(),
            )
            .file("shell/demo/demo.ts", b"console.log('demo')\n".to_vec())
            .build()
}

fn transformed_shell_snapshot(script: &[u8]) -> PresetSnapshot {
    PresetSnapshot::builder(PresetSourceKind::Embedded)
            .file(
                "shell/demo/shine.toml",
                b"[[files]]\nsource = 'demo.sh'\ntarget = 'demo'\ntransforms = ['template']\n[files.permissions]\nschema_version = 1\n"
                    .to_vec(),
            )
            .file("shell/demo/demo.sh", script.to_vec())
            .build()
}

fn shell_install_request() -> ShellPlanRequest {
    ShellPlanRequest {
        operation: LifecycleOperation::Install,
        target: Some("demo/demo".to_string()),
        force: false,
        purge: false,
        input_versions: PlanningInputVersions::default(),
    }
}

fn external_shell_runtime(snapshot: PresetSnapshot) -> CoreRuntime<InMemoryHost> {
    let home = std::env::temp_dir().join("shine-planner-external-shell-home");
    let shine = home.join(".shine");
    let mut context = RuntimeContext::isolated(
        home.clone(),
        shine.clone(),
        home.join("external-presets"),
        shine.join("bin"),
        RuntimePlatform::Linux,
    );
    context.shell = super::super::ShellType::Bash;
    context.is_external_presets = true;
    context.external_shell_mode = ExternalShellMode::Snapshot;
    let mut runtime = CoreRuntime::new(InMemoryHost::new(), context, snapshot);
    trust_current_external_shell(&mut runtime);
    runtime
}

fn trust_current_external_shell(runtime: &mut CoreRuntime<InMemoryHost>) {
    let requirements = runtime
        .shell_categories(None)
        .unwrap()
        .into_iter()
        .flat_map(|category| {
            category
                .files
                .iter()
                .flat_map(|file| {
                    runtime
                        .shell_external_code_requirements(&category, file)
                        .unwrap()
                })
                .collect::<Vec<_>>()
        })
        .collect::<Vec<_>>();
    runtime.context_mut_for_test().trust_grants = requirements
        .iter()
        .map(crate::trust::TrustGrantV1::for_reviewed_requirement)
        .collect();
}

async fn relocated_bun_shell_runtime() -> (CoreRuntime<InMemoryHost>, ShellPlanRequest) {
    let metadata = ["compress", "convert", "resize"].map(|name| format!(
            "[[files]]\nsource = '{name}.ts'\ntarget = 'img-{name}'\nruntime = 'bun'\nenv = [{{ source = 'IMAGE_QUALITY', sensitivity = 'plain' }}]\n[files.permissions]\nschema_version = 1\nenvironment = [{{ name = 'IMAGE_QUALITY', sensitivity = 'plain' }}]\n"
        )).join("\n");
    let snapshot = |source| {
        let mut builder = PresetSnapshot::builder(source)
            .file("shell/demo/shine.toml", metadata.as_bytes().to_vec());
        for name in ["compress", "convert", "resize"] {
            builder = builder.file(
                format!("shell/demo/{name}.ts"),
                b"console.log('fixture');\n".to_vec(),
            );
        }
        builder.build()
    };
    let mut original = runtime(snapshot(PresetSourceKind::Embedded));
    original
        .context_mut_for_test()
        .env
        .insert("IMAGE_QUALITY".into(), "80".into());
    let mut request = shell_install_request();
    request.target = Some("demo".into());
    let plan = original.plan_shells(request.clone()).await.unwrap();
    let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
    original
        .install_shells_approved(request.clone(), &approval)
        .await
        .unwrap();
    let mut context = original.context().clone();
    context.presets_dir = context.home_dir.join("moved-external-presets");
    context.is_external_presets = true;
    context.external_shell_mode = ExternalShellMode::Snapshot;
    let mut moved = CoreRuntime::new(
        original.host().clone(),
        context,
        snapshot(PresetSourceKind::External),
    );
    trust_current_external_shell(&mut moved);
    for (logical, bytes) in moved.presets().files() {
        moved
            .host()
            .put_file(moved.context().presets_dir.join(logical), bytes.clone());
    }
    request.operation = LifecycleOperation::Upgrade;
    (moved, request)
}

fn shell_uninstall_request() -> ShellPlanRequest {
    ShellPlanRequest {
        operation: LifecycleOperation::Uninstall,
        target: Some("demo/demo".to_string()),
        force: false,
        purge: false,
        input_versions: PlanningInputVersions::default(),
    }
}

async fn installed_shell_runtime() -> CoreRuntime<InMemoryHost> {
    let runtime = runtime(shell_launcher_snapshot());
    let install = shell_install_request();
    let approval =
        PlanApprovalV1::for_reviewed_plan(&runtime.plan_shells(install.clone()).await.unwrap())
            .unwrap();
    runtime
        .install_shells_approved(install, &approval)
        .await
        .unwrap();
    runtime
}

mod app_planning;

// Keep the assertion at the call site and name the exact file on read or byte mismatch.
macro_rules! assert_file_bytes {
    ($host:expr, $path:expr, $expected:expr $(,)?) => {{
        let path = $path;
        let bytes = $host
            .read(path)
            .await
            .unwrap_or_else(|e| panic!("{}: {e:?}", path.display()));
        assert_eq!(bytes, $expected, "{}", path.display());
    }};
}

mod app_recovery;

mod app_transactions;

mod contracts;

mod frontend;

mod shell_planning;

mod shell_recovery;

mod shell_transactions;

mod sys;
mod sys_init;

mod app_action_factory;
