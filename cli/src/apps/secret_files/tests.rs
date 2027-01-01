use super::*;
use crate::test_support::ordinary_creation_journal;
use base64::Engine as _;
use shine_core::lifecycle::{LifecycleEffect, LifecycleOperation};
use shine_core::plan::PlanApprovalV1;
use shine_core::runtime::*;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

struct Fake {
    io: Provider,
    calls: AtomicUsize,
    locked: AtomicBool,
    edit_after_locked_read: AtomicBool,
    edit_after_remove: AtomicBool,
    edit_after_move: AtomicBool,
    permission_writes: AtomicUsize,
    fail_decrypt: AtomicBool,
    fail_receipt: AtomicBool,
    fail_cleanup: AtomicBool,
    fail_journal_clear: AtomicBool,
    fail_create: AtomicBool,
    fail_rollback_access: AtomicBool,
    fail_applied_journal: AtomicBool,
    edit_during_decrypt: Option<PathBuf>,
}
impl Fake {
    fn journal(&self) -> Option<Zeroizing<Vec<u8>>> {
        self.state("app-secret-operation.json").unwrap()
    }

    fn receipt(&self) -> Option<Zeroizing<Vec<u8>>> {
        self.state("app-secret-manifest.json").unwrap()
    }
}

impl SecretFileObservation for Fake {
    fn verify_recovery_key(&self) -> Result<()> {
        self.io.verify_recovery_key()
    }
    fn exists(&self, p: &Path) -> Result<bool> {
        self.io.exists(p)
    }
    fn observe(&self, p: &Path) -> Result<Option<SecretObservation>> {
        let observed = self.io.observe(p)?;
        if self.locked.load(Ordering::SeqCst)
            && observed.is_some()
            && self.edit_after_locked_read.swap(false, Ordering::SeqCst)
        {
            replace_private_file(p, b"edited");
        }
        Ok(observed)
    }
    fn state(&self, n: &str) -> Result<Option<Zeroizing<Vec<u8>>>> {
        self.io.state(n)
    }
}
impl SecretFileIo for Fake {
    fn resolve_permissions(&self, p: &SecretFilePermissions) -> SecretFilePermissions {
        self.io.resolve_permissions(p)
    }
    fn fingerprint(&self, b: &[u8]) -> Result<String> {
        self.io.fingerprint(b)
    }
    fn save_state(&self, n: &str, b: Option<&[u8]>) -> Result<()> {
        if n == "app-secret-operation.json"
            && b.is_none()
            && self.fail_journal_clear.swap(false, Ordering::SeqCst)
        {
            anyhow::bail!("injected journal clear failure");
        }
        if n == "app-secret-operation.json"
            && b.is_some_and(|bytes| {
                serde_json::from_slice::<serde_json::Value>(bytes).unwrap()["applied"].is_object()
            })
            && self.fail_applied_journal.swap(false, Ordering::SeqCst)
        {
            anyhow::bail!("injected applied journal failure");
        }
        if n == "app-secret-manifest.json" && self.fail_receipt.swap(false, Ordering::SeqCst) {
            anyhow::bail!("injected receipt failure");
        }
        self.io.save_state(n, b)
    }
    fn prepare_key(&self) -> Result<()> {
        self.io.prepare_key()
    }
    fn lock_paths(&self, p: &[PathBuf]) -> Result<Box<dyn Send>> {
        let guard = self.io.lock_paths(p)?;
        self.locked.store(true, Ordering::SeqCst);
        Ok(guard)
    }
    fn create(&self, p: &Path, b: &[u8], m: &SecretFilePermissions) -> Result<()> {
        ensure!(
            !self.fail_create.swap(false, Ordering::SeqCst),
            "injected create failure"
        );
        self.io.create(p, b, m)
    }
    fn check_rollback_access(&self, p: &Path) -> Result<()> {
        ensure!(
            !self.fail_rollback_access.load(Ordering::SeqCst),
            "rollback access denied"
        );
        self.io.check_rollback_access(p)
    }
    fn set_permissions(&self, p: &Path, m: &SecretFilePermissions) -> Result<()> {
        self.permission_writes.fetch_add(1, Ordering::SeqCst);
        self.io.set_permissions(p, m)
    }
    fn rename(&self, a: &Path, b: &Path) -> Result<()> {
        self.io.rename(a, b)?;
        if self.edit_after_move.swap(false, Ordering::SeqCst) {
            replace_private_file(b, b"later save");
        }
        Ok(())
    }
    fn remove(&self, p: &Path) -> Result<()> {
        ensure!(
            !self.fail_cleanup.swap(false, Ordering::SeqCst),
            "injected rollback cleanup failure"
        );
        self.io.remove(p)?;
        if self.edit_after_remove.swap(false, Ordering::SeqCst) {
            replace_private_file(
                &p.with_file_name("password.shine.secret.rollback"),
                b"later save",
            );
        }
        Ok(())
    }
    fn check_target(&self, p: &Path, permissions: &SecretFilePermissions) -> Result<()> {
        self.io.check_target(p, permissions)
    }
}
impl SecretFileProvider for Fake {
    fn decrypt<'a>(&'a self, r: &'a FileReleaseRequest) -> SecretFuture<'a> {
        Box::pin(async move {
            self.calls.fetch_add(1, Ordering::SeqCst);
            if let Some(path) = &self.edit_during_decrypt {
                fs::write(path, b"concurrent edit")?;
            }
            ensure!(
                !self.fail_decrypt.load(Ordering::SeqCst),
                "injected decryption failure"
            );
            Ok(r.released_mappings()?
                .iter()
                .map(|m| {
                    Zeroizing::new(
                        base64::engine::general_purpose::STANDARD
                            .decode(&r.ciphertexts[&m.source])
                            .unwrap(),
                    )
                })
                .collect())
        })
    }
}
struct Interaction;
impl RuntimeInteraction for Interaction {
    fn confirm(&mut self, _: &'static str, _: bool) -> Result<bool> {
        Ok(true)
    }
    fn select_many(
        &mut self,
        _: &'static str,
        _: &[String],
        defaults: &[String],
    ) -> Result<Vec<String>> {
        Ok(defaults.to_vec())
    }
    fn authorize_admin<'a>(
        &'a mut self,
        _: usize,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<bool>> + Send + 'a>> {
        Box::pin(async { Ok(false) })
    }
}

fn secret_metadata(auto: bool) -> String {
    format!(
        r#"metadata_schema_version=3
dest='~/service'
[[files]]
source='compose.yml'
[[secret_files]]
workspace='shine.workspace.toml'
file_group='credentials'
mode='production'
auto_decrypt={auto}
{unix_mode}"#,
        unix_mode = if cfg!(unix) { "unix_mode='0400'\n" } else { "" }
    )
}

fn runtime(root: &Path, provider: Arc<Fake>, value: &str, auto: bool) -> CoreRuntime<RealHost> {
    runtime_with_metadata(root, provider, value, &secret_metadata(auto))
}

fn runtime_with_metadata(
    root: &Path,
    provider: Arc<Fake>,
    value: &str,
    metadata: &str,
) -> CoreRuntime<RealHost> {
    let workspace = r#"version=3
[env]
default_mode='production'
[[file_groups.credentials.files]]
source='encrypted/password.enc'
target='secrets/password'
"#;
    let snapshot = PresetSnapshot::builder(PresetSourceKind::Embedded)
        .file("app/demo/shine.toml", metadata.as_bytes().to_vec())
        .file("app/demo/compose.yml", b"services: {}".to_vec())
        .file("app/demo/settings.json", br#"{"services":{}}"#.to_vec())
        .file(
            "app/demo/shine.workspace.toml",
            workspace.as_bytes().to_vec(),
        )
        .file(
            "app/demo/encrypted/password.enc",
            base64::engine::general_purpose::STANDARD
                .encode(value)
                .into_bytes(),
        )
        .build();
    let context = RuntimeContext::isolated(
        root.into(),
        root.join(".shine"),
        root.join("presets"),
        root.join("bin"),
        RuntimePlatform::current(),
    );
    CoreRuntime::new(RealHost, context, snapshot).with_secret_file_provider(provider)
}
fn private_replacement(path: &Path, bytes: impl AsRef<[u8]>) {
    let mut file = platform::create_private(path).unwrap();
    file.write_all(bytes.as_ref()).unwrap();
    #[cfg(unix)]
    file.set_permissions(fs::Permissions::from_mode(0o400))
        .unwrap();
}

fn replace_private_file(target: &Path, bytes: &[u8]) {
    let replacement = target.with_file_name("replacement");
    private_replacement(&replacement, bytes);
    fs::rename(replacement, target).unwrap();
}

fn request(operation: LifecycleOperation) -> AppPlanRequest {
    AppPlanRequest {
        operation,
        target: Some("demo".into()),
        force: false,
        purge: false,
        prune_stale: false,
        adopt_json_keys: Default::default(),
        input_versions: PlanningInputVersions::default(),
    }
}
async fn install(runtime: &CoreRuntime<RealHost>, force: bool) -> Result<AppLifecycleReport> {
    let mut request = request(LifecycleOperation::Install);
    request.force = force;
    let plan = runtime.plan_apps(request.clone()).await?;
    let approval = PlanApprovalV1::for_reviewed_plan(&plan)?;
    runtime
        .install_apps_approved(request, &approval, &mut NullObserver, &mut Interaction)
        .await
}

async fn uninstall_with_approval(
    runtime: &CoreRuntime<RealHost>,
    request: AppPlanRequest,
    approval: &PlanApprovalV1,
) -> Result<AppLifecycleReport> {
    runtime
        .uninstall_apps_approved(request, approval, &mut NullObserver, &mut Interaction)
        .await
}

async fn approve_and_recover_app(
    runtime: &CoreRuntime<impl FileSystemHost + PrivilegedFileSystemHost>,
    plan: &shine_core::plan::PlanV1,
) -> AppRecoveryReportV1 {
    let approval = PlanApprovalV1::for_reviewed_plan(plan).unwrap();
    runtime
        .recover_app_operation_approved(&approval)
        .await
        .unwrap()
}

async fn assert_recovery_rejected(runtime: &CoreRuntime<RealHost>, approval: &PlanApprovalV1) {
    assert!(
        runtime
            .recover_app_operation_approved(approval)
            .await
            .is_err()
    );
}

async fn apply_upgrade(
    runtime: &CoreRuntime<impl FileSystemHost + PrivilegedFileSystemHost + ProcessHost>,
    req: AppPlanRequest,
) -> AppUpgradeLifecycleReport {
    let plan = runtime.plan_apps(req.clone()).await.unwrap();
    let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
    runtime
        .upgrade_apps_approved(
            req,
            &approval,
            AppApprovedUpgradeOptions::default(),
            &mut NullObserver,
            &mut Interaction,
        )
        .await
        .unwrap()
}

fn single_secret_effects(report: &AppUpgradeLifecycleReport) -> &[LifecycleEffect] {
    let mut rows = report
        .lifecycle
        .outcomes
        .iter()
        .filter(|o| o.diagnostic_codes == ["app_secret_file"]);
    let row = rows.next().unwrap();
    assert!(rows.next().is_none());
    &row.effects
}

async fn setup() -> (PathBuf, Arc<Fake>) {
    let root = crate::test_support::make_temp_dir("app-secret-lifecycle").await;
    let root = fs::canonicalize(root).unwrap();
    let config = crate::config::Config::new_for_test(&root.join(".shine"));
    (
        root,
        Arc::new(Fake {
            io: Provider::new(config),
            calls: AtomicUsize::new(0),
            locked: AtomicBool::new(false),
            edit_after_locked_read: AtomicBool::new(false),
            edit_after_remove: AtomicBool::new(false),
            edit_after_move: AtomicBool::new(false),
            permission_writes: AtomicUsize::new(0),
            fail_decrypt: AtomicBool::new(false),
            fail_receipt: AtomicBool::new(false),
            fail_cleanup: AtomicBool::new(false),
            fail_journal_clear: AtomicBool::new(false),
            fail_create: AtomicBool::new(false),
            fail_rollback_access: AtomicBool::new(false),
            fail_applied_journal: AtomicBool::new(false),
            edit_during_decrypt: None,
        }),
    )
}

#[tokio::test]
async fn secret_status_requires_observation_and_never_needs_decryption() {
    let (root, provider) = setup().await;
    let configured = runtime(&root, provider.clone(), "first", true);
    let bare = || {
        CoreRuntime::new(
            RealHost,
            configured.context().clone(),
            configured.presets().clone(),
        )
    };
    let service = shine_core::frontend::FrontendService::new(bare());
    assert_eq!(
        service
            .read_only()
            .inspect_apps(vec!["demo".into()])
            .await
            .unwrap_err()
            .code,
        "frontend_app_secret_observation_unavailable"
    );

    let observed = bare().with_secret_file_observer(provider.clone());
    let mut all = request(LifecycleOperation::Upgrade);
    all.target = None;
    // An available-only secret declaration has no work or decryption capability
    // requirement in a global upgrade.
    apply_upgrade(&observed, all).await;
    assert_eq!(provider.calls.load(Ordering::SeqCst), 0);
    let service = shine_core::frontend::FrontendService::new(observed);
    for expected in [
        InspectionFileStatus::NotInstalled,
        InspectionFileStatus::UpToDate,
    ] {
        let inspections = service.inspect_apps(vec!["demo".into()]).await.unwrap();
        let secret = inspections
            .files
            .iter()
            .find(|file| file.assessment_diagnostic == Some("app_secret_content_redacted"))
            .unwrap();
        assert_eq!(secret.status, expected);
        assert_eq!(
            secret.source_path,
            root.join("presets/app/demo/encrypted/password.enc")
        );
        assert!(secret.current_content.is_none() && secret.desired_content.is_none());
        if expected == InspectionFileStatus::NotInstalled {
            let error = install(service.runtime(), false).await.unwrap_err();
            assert!(
                error.to_string().contains("provider is unavailable"),
                "{error:#}"
            );
            assert_eq!(provider.calls.load(Ordering::SeqCst), 0);
            install(&configured, false).await.unwrap();
        }
    }
    assert_eq!(provider.calls.load(Ordering::SeqCst), 1);
    assert!(
        bare()
            .plan_apps(request(LifecycleOperation::Install))
            .await
            .is_err()
    );
    let inventory = shine_core::frontend::InventoryRequest::for_kind(
        shine_core::frontend::CapabilityKindV1::App,
    );
    let bare_service = shine_core::frontend::FrontendService::new(bare());
    assert_eq!(
        bare_service
            .read_only()
            .inventory(inventory)
            .await
            .unwrap_err()
            .code,
        "frontend_app_secret_observation_unavailable"
    );
    fs::remove_dir_all(root).unwrap();
}

async fn assert_interrupted_install(rt: &CoreRuntime<RealHost>, cause: &str) {
    let error = install(rt, false).await.unwrap_err();
    assert!(error.to_string().contains("shine app recover"), "{error:#}");
    assert!(
        error.chain().any(|e| e.to_string().contains(cause)),
        "{error:#}"
    );
}

#[tokio::test]
async fn missing_applied_identity_blocks_creation_and_update_recovery() {
    for update in [false, true] {
        for replaced in [false, true] {
            let (root, provider) = setup().await;
            if update {
                install(&runtime(&root, provider.clone(), "old", true), false)
                    .await
                    .unwrap();
            }
            let runtime = runtime(&root, provider.clone(), "new", true);
            provider.fail_applied_journal.store(true, Ordering::SeqCst);
            assert_interrupted_install(&runtime, "injected applied journal failure").await;
            let target = root.join("service/secrets/password");
            if replaced {
                replace_private_file(&target, b"new");
            }
            let before = provider.observe(&target).unwrap();
            let journal = provider.journal();
            let receipt = provider.receipt();
            let plan = runtime.plan_app_operation_recovery().await.unwrap();
            assert!(PlanApprovalV1::for_reviewed_plan(&plan).is_err());
            assert_eq!(provider.observe(&target).unwrap(), before);
            assert_eq!(provider.journal(), journal);
            assert_eq!(provider.receipt(), receipt);
            let rollback = root.join("service/secrets/password.shine.secret.rollback");
            if update {
                assert_eq!(fs::read(rollback).unwrap(), b"old");
            } else {
                assert!(!rollback.exists());
            }
            fs::remove_dir_all(root).unwrap();
        }
    }
}

#[cfg(unix)]
#[tokio::test]
async fn service_owner_missing_parents_fail_before_decryption_or_writes() {
    let (root, provider) = setup().await;
    let uid = unsafe { libc::geteuid() }.saturating_add(1);
    let metadata = format!("{}\nunix_uid={uid}\n", secret_metadata(true));
    let original = runtime_with_metadata(&root, provider.clone(), "password", &metadata);
    for (running_as_admin, expected_error) in [
        (false, "administrator permission was not granted"),
        (true, "pre-create secret parent directories"),
    ] {
        let mut context = original.context().clone();
        context.running_as_admin = running_as_admin;
        let runtime = CoreRuntime::new(RealHost, context, original.presets().clone())
            .with_secret_file_provider(provider.clone());
        let error = install(&runtime, false).await.unwrap_err();
        assert!(error.to_string().contains(expected_error), "{error:#}");
        assert_eq!(
            error.is::<shine_core::runtime::AdminAuthorizationDenied>(),
            !running_as_admin,
            "{error:#}"
        );
    }
    assert_eq!(provider.calls.load(Ordering::SeqCst), 0);
    assert!(!root.join("service").exists());
    assert!(provider.journal().is_none());
    assert!(provider.receipt().is_none());
    assert!(!root.join(".shine/app-secret-fingerprint.key").exists());
    fs::remove_dir_all(root).unwrap();
}

#[cfg(unix)]
#[test]
fn service_owner_requires_traversable_existing_parents() {
    use std::os::unix::fs::MetadataExt;
    // Use the shared temporary root, rather than a per-user 0700 temp directory.
    let root = fs::canonicalize("/tmp")
        .unwrap()
        .join(format!("shine-service-parent-{}", uuid::Uuid::new_v4()));
    fs::create_dir(&root).unwrap();
    fs::set_permissions(&root, fs::Permissions::from_mode(0o755)).unwrap();
    let parent = root.join("secrets");
    fs::create_dir(&parent).unwrap();
    let target = parent.join("password");
    let permissions = SecretFilePermissions {
        uid: Some(unsafe { libc::geteuid() }.saturating_add(1)),
        gid: Some(fs::metadata(&parent).unwrap().gid()),
        mode: 0o400,
    };
    // Group search suffices, but other search must not override a denying group class.
    for (mode, allowed) in [(0o710, true), (0o701, false), (0o700, false)] {
        fs::set_permissions(&parent, fs::Permissions::from_mode(mode)).unwrap();
        assert_eq!(check_parent_access(&target, &permissions).is_ok(), allowed);
        assert_eq!(
            fs::metadata(&parent).unwrap().permissions().mode() & 0o777,
            mode
        );
    }
    fs::set_permissions(&parent, fs::Permissions::from_mode(0o711)).unwrap();
    let other_group = SecretFilePermissions {
        gid: Some(permissions.gid.unwrap().saturating_add(1)),
        ..permissions.clone()
    };
    assert!(check_parent_access(&target, &other_group).is_ok());
    // A searchable immediate parent does not bypass an inaccessible ancestor.
    fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).unwrap();
    assert!(check_parent_access(&target, &permissions).is_err());
    assert!(!target.exists());
    fs::remove_dir_all(root).unwrap();
}

#[cfg(unix)]
#[tokio::test]
async fn f18_private_changes_only_sync_modified_directories() {
    let (root, provider) = setup().await;
    let state = root.join(".shine");
    fs::create_dir_all(&state).unwrap();
    let target = state.join("nested/secrets/password");
    let rollback = target.with_file_name("password.shine.secret.rollback");
    let io = &provider.io;
    fs::set_permissions(&root, fs::Permissions::from_mode(0o100)).unwrap();
    let result = (|| -> Result<()> {
        io.prepare_key()?;
        io.save_state(APP_SECRET_OPERATION_JOURNAL_FILE, Some(b"pending"))?;
        io.create(
            &target,
            b"original",
            &SecretFilePermissions {
                uid: None,
                gid: None,
                mode: 0o600,
            },
        )?;
        io.rename(&target, &rollback)?;
        io.rename(&rollback, &target)?;
        assert_eq!(fs::read(&target)?, b"original");
        io.remove(&target)?;
        io.save_state(APP_SECRET_OPERATION_JOURNAL_FILE, None)
    })();
    fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).unwrap();
    result.unwrap();
    assert!(!target.exists() && !rollback.exists() && provider.journal().is_none());
    fs::remove_dir_all(root).unwrap();
}

#[cfg(unix)]
#[tokio::test]
async fn f18_unreadable_changed_directory_blocks_before_publication_or_removal() {
    if unsafe { libc::geteuid() } == 0 {
        return;
    }
    let (root, provider) = setup().await;
    let state = root.join(".shine");
    let target = state.join("password");
    let rollback = state.join("password.shine.secret.rollback");
    let io = &provider.io;
    fs::create_dir_all(&state).unwrap();
    private_replacement(&state.join(APP_SECRET_OPERATION_JOURNAL_FILE), b"pending");
    fs::write(&target, "original").unwrap();
    fs::set_permissions(&state, fs::Permissions::from_mode(0o300)).unwrap();
    let permissions = SecretFilePermissions {
        uid: None,
        gid: None,
        mode: 0o600,
    };
    let preflight = io.check_target(&state.join("nested/new"), &permissions);
    let access = io.check_rollback_access(&target);
    let publish = write_private(&state.join("new"), b"new", &permissions, false);
    let nested = write_private(&state.join("nested/new"), b"new", &permissions, false);
    let rename = io.rename(&target, &rollback);
    let remove = io.remove(&target);
    let clear = io.save_state(APP_SECRET_OPERATION_JOURNAL_FILE, None);
    fs::set_permissions(&state, fs::Permissions::from_mode(0o700)).unwrap();
    assert!(preflight.is_err());
    for result in [publish, nested, rename, remove, clear, access] {
        assert_eq!(
            result
                .unwrap_err()
                .downcast_ref::<std::io::Error>()
                .unwrap()
                .kind(),
            std::io::ErrorKind::PermissionDenied
        );
    }
    assert!(!state.join("new").exists() && !state.join("nested").exists());
    assert_eq!(fs::read(&target).unwrap(), b"original");
    assert!(!rollback.exists());
    assert_eq!(provider.journal().unwrap().as_slice(), b"pending");
    fs::remove_dir_all(root).unwrap();
}

#[tokio::test]
async fn secret_install_update_preserve_uninstall_and_redaction() {
    let (root, provider) = setup().await;
    let first = runtime(&root, provider.clone(), "initial-password", true);
    let plan = first
        .plan_apps(request(LifecycleOperation::Install))
        .await
        .unwrap();
    assert!(
        !serde_json::to_string(&plan)
            .unwrap()
            .contains("initial-password")
    );
    assert_eq!(provider.calls.load(Ordering::SeqCst), 0);
    let report = install(&first, false).await.unwrap();
    assert!(
        report
            .files
            .iter()
            .any(|f| f.transforms.iter().any(|t| t == "secret-file"))
    );
    let target = root.join("service/secrets/password");
    assert_eq!(fs::read(&target).unwrap(), b"initial-password");
    #[cfg(unix)]
    assert_eq!(
        fs::metadata(&target).unwrap().permissions().mode() & 0o777,
        0o400
    );
    #[cfg(windows)]
    platform::verify_acl(&target).unwrap();
    install(&first, false).await.unwrap();
    assert_eq!(provider.calls.load(Ordering::SeqCst), 1);
    let second = runtime(&root, provider.clone(), "rotated-password", true);
    let inspection = second
        .inspect_apps_with_options(
            AppInspectionOptions {
                categories: vec!["demo".into()],
                run_generators: false,
            },
            &mut NullObserver,
        )
        .await
        .unwrap();
    let secret = inspection
        .iter()
        .find(|f| f.assessment_diagnostic == Some("app_secret_content_redacted"))
        .unwrap();
    assert_eq!(secret.status, InspectionFileStatus::UpdateAvail);
    assert!(secret.current_content.is_none() && secret.desired_content.is_none());
    let upgrade = request(LifecycleOperation::Upgrade);
    apply_upgrade(&second, upgrade).await;
    assert_eq!(fs::read(&target).unwrap(), b"rotated-password");
    #[cfg(unix)]
    fs::set_permissions(&target, fs::Permissions::from_mode(0o600)).unwrap();
    fs::write(&target, b"local-change").unwrap();
    install(&second, false).await.unwrap();
    assert_eq!(fs::read(&target).unwrap(), b"local-change");
    install(&second, true).await.unwrap();
    assert_eq!(fs::read(&target).unwrap(), b"rotated-password");
    let request = request(LifecycleOperation::Uninstall);
    let plan = second.plan_apps(request.clone()).await.unwrap();
    let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
    uninstall_with_approval(&second, request, &approval)
        .await
        .unwrap();
    assert!(!target.exists());
    for path in [
        root.join(".shine/app-secret-manifest.json"),
        root.join(".shine/app-manifest.toml"),
    ] {
        let bytes = fs::read(path).unwrap();
        assert!(!String::from_utf8_lossy(&bytes).contains("rotated-password"));
    }
    fs::remove_dir_all(root).unwrap();
}

#[tokio::test]
async fn full_app_cleanup_keeps_schema_guard_for_modified_secret() {
    let (root, provider) = setup().await;
    let runtime = runtime(&root, provider.clone(), "original", true);
    install(&runtime, false).await.unwrap();
    let target = root.join("service/secrets/password");
    #[cfg(unix)]
    fs::set_permissions(&target, fs::Permissions::from_mode(0o600)).unwrap();
    fs::write(&target, b"user edit").unwrap();
    let receipt = provider.receipt();
    let mut req = request(LifecycleOperation::Uninstall);
    req.target = None;
    req.purge = true;
    for force in [false, true] {
        req.force = force;
        let plan = runtime.plan_apps(req.clone()).await.unwrap();
        let preview = runtime
            .preview_uninstall_apps(
                AppUninstallLifecycleRequest {
                    target: None,
                    force,
                    purge: true,
                    dry_run: true,
                },
                &mut NullObserver,
                &mut Interaction,
            )
            .await
            .unwrap();
        assert_eq!(
            preview
                .lifecycle
                .outcomes
                .iter()
                .any(|row| row.resource.as_deref() == Some("purge")
                    && row
                        .effects
                        .contains(&shine_core::lifecycle::LifecycleEffect::ReceiptRemovePreviewed)),
            force
        );
        assert!(root.join(".shine/app-manifest.toml").exists());
        assert_eq!(fs::read(&target).unwrap(), b"user edit");
        let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
        uninstall_with_approval(&runtime, req.clone(), &approval)
            .await
            .unwrap();
        let guard = root.join(".shine/app-manifest.toml");
        if !force {
            assert_eq!(fs::read(&target).unwrap(), b"user edit");
            assert_eq!(provider.receipt(), receipt);
            assert!(
                guard.exists(),
                "missing v2 guard for retained secret receipt"
            );
            let manifest: shine_core::install::AppManifest =
                toml::from_str(&fs::read_to_string(guard).unwrap()).unwrap();
            assert_eq!(manifest.schema_version, 2);
            assert!(manifest.entries.is_empty());
        } else {
            assert!(!guard.exists());
            assert!(!target.exists());
            assert!(runtime.secret_store().unwrap().entries.is_empty());
        }
    }
    fs::remove_dir_all(root).unwrap();
}

#[tokio::test]
async fn category_uninstall_rechecks_approval_and_keeps_guard_for_sibling_secret() {
    // RealHost shares the admin lock by process temp directory, even for
    // distinct runtime roots. Keep all stages together in one private child.
    const CHILD: &str = "SHINE_TEST_SIBLING_SECRET_TMP";
    if let Some(temp) = std::env::var_os(CHILD) {
        assert_eq!(std::env::temp_dir(), PathBuf::from(temp));
    } else {
        let temp = crate::test_support::make_temp_dir("shine-sibling-secret").await;
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "apps::secret_files::tests::category_uninstall_rechecks_approval_and_keeps_guard_for_sibling_secret"])
            .env(CHILD, &temp)
            .env("TMP", &temp)
            .env("TEMP", &temp)
            .env("TMPDIR", &temp)
            .output()
            .unwrap();
        let used_private_lock = temp.join("shine-admin.lockfile").is_file();
        fs::remove_dir_all(temp).unwrap();
        assert!(output.status.success(), "{output:?}");
        assert!(
            used_private_lock,
            "child did not exercise the private admin lock"
        );
        return;
    }
    let (root, provider) = setup().await;
    let runtime = runtime(&root, provider.clone(), "original", true);
    install(&runtime, false).await.unwrap();
    let mut req = request(LifecycleOperation::Uninstall);
    req.purge = true;
    let plan = runtime.plan_apps(req.clone()).await.unwrap();
    let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
    // Model an intervening receipt change: a retired sibling owns the only
    // secret, while the selected category owns all ordinary App files.
    let mut store = runtime.secret_store().unwrap();
    store.entries[0].category = "retired".into();
    let private = serde_json::to_vec(&store).unwrap();
    provider
        .save_state("app-secret-manifest.json", Some(&private))
        .unwrap();
    let guard = root.join(".shine/app-manifest.toml");
    let before = fs::read(&guard).unwrap();
    assert!(
        uninstall_with_approval(&runtime, req.clone(), &approval)
            .await
            .is_err()
    );
    assert_eq!(fs::read(&guard).unwrap(), before);
    assert!(root.join("service/compose.yml").exists());

    let plan = runtime.plan_apps(req.clone()).await.unwrap();
    let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
    uninstall_with_approval(&runtime, req, &approval)
        .await
        .unwrap();
    let manifest: shine_core::install::AppManifest =
        toml::from_str(&fs::read_to_string(&guard).unwrap()).unwrap();
    assert!(manifest.entries.is_empty());
    assert_eq!(manifest.schema_version, 2);
    assert!(!root.join("service/compose.yml").exists());
    assert_eq!(
        fs::read(root.join("service/secrets/password")).unwrap(),
        b"original"
    );
    assert_eq!(provider.receipt().unwrap().as_slice(), private);
    fs::remove_dir_all(root).unwrap();
}

#[tokio::test]
async fn secret_adoption_conflict_and_decrypt_failure_do_not_write_configs() {
    let (root, provider) = setup().await;
    let runtime = runtime(&root, provider.clone(), "password", true);
    provider.fail_decrypt.store(true, Ordering::SeqCst);
    assert!(install(&runtime, false).await.is_err());
    assert!(!root.join("service/compose.yml").exists());
    provider.fail_decrypt.store(false, Ordering::SeqCst);
    fs::create_dir_all(root.join("service/secrets")).unwrap();
    let target = root.join("service/secrets/password");
    private_replacement(&target, b"different");
    assert!(install(&runtime, true).await.is_err());
    assert!(!root.join("service/compose.yml").exists());
    fs::remove_file(&target).unwrap();
    private_replacement(&target, b"password");
    #[cfg(unix)]
    fs::set_permissions(&target, fs::Permissions::from_mode(0o644)).unwrap();
    let calls = provider.calls.load(Ordering::SeqCst);
    provider.fail_rollback_access.store(true, Ordering::SeqCst);
    assert!(
        install(&runtime, false)
            .await
            .unwrap_err()
            .to_string()
            .contains("rollback access denied")
    );
    assert_eq!(provider.calls.load(Ordering::SeqCst), calls);
    assert!(provider.journal().is_none());
    assert!(!root.join("service/compose.yml").exists());
    provider.fail_rollback_access.store(false, Ordering::SeqCst);
    install(&runtime, false).await.unwrap();
    assert!(!target.with_extension("shine.bak").exists());
    assert_eq!(runtime.secret_store().unwrap().entries.len(), 1);
    fs::remove_dir_all(root).unwrap();
}

#[tokio::test]
async fn removal_preflight_failure_preserves_the_secret_and_its_receipt() {
    let (root, provider) = setup().await;
    let runtime = runtime(&root, provider.clone(), "password", true);
    install(&runtime, false).await.unwrap();
    let target = root.join("service/secrets/password");
    let store = runtime.secret_store().unwrap();
    let request = request(LifecycleOperation::Uninstall);
    let plan = runtime.plan_apps(request.clone()).await.unwrap();
    let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();

    provider.fail_rollback_access.store(true, Ordering::SeqCst);
    let error = uninstall_with_approval(&runtime, request.clone(), &approval)
        .await
        .unwrap_err();
    assert!(error.to_string().contains("rollback access denied"));
    assert!(provider.journal().is_none());
    assert_eq!(runtime.secret_store().unwrap(), store);
    assert_eq!(fs::read(&target).unwrap(), b"password");

    provider.fail_rollback_access.store(false, Ordering::SeqCst);
    uninstall_with_approval(&runtime, request, &approval)
        .await
        .unwrap();
    assert!(!target.exists());
    fs::remove_dir_all(root).unwrap();
}

#[tokio::test]
async fn f18_private_removal_distinguishes_missing_and_empty_receipts() {
    for committed in [false, true] {
        let (root, provider) = setup().await;
        let runtime = runtime(&root, provider.clone(), "original", true);
        install(&runtime, false).await.unwrap();
        let request = request(LifecycleOperation::Uninstall);
        let plan = runtime.plan_apps(request.clone()).await.unwrap();
        let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
        provider.fail_receipt.store(!committed, Ordering::SeqCst);
        provider.fail_cleanup.store(committed, Ordering::SeqCst);
        let error = uninstall_with_approval(&runtime, request, &approval)
            .await
            .unwrap_err();
        assert!(format!("{error:#}").contains("injected"), "{error:#}");
        let target = root.join("service/secrets/password");
        let rollback = target.with_file_name("password.shine.secret.rollback");
        let journal = provider.journal().unwrap();
        let receipt = provider.receipt().unwrap();
        assert_eq!(
            runtime.secret_store().unwrap().entries.is_empty(),
            committed
        );
        let plan = runtime.plan_app_operation_recovery().await.unwrap();
        let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
        provider
            .save_state("app-secret-manifest.json", None)
            .unwrap();
        assert_eq!(
            inspect_recovery(&root, &provider).await.app_private,
            RecoveryCheck::Incomplete {
                journal_seen: true,
                reason: RecoveryIssue::Evidence,
            }
        );
        assert!(runtime.plan_app_operation_recovery().await.is_err());
        assert_recovery_rejected(&runtime, &approval).await;
        assert_eq!(provider.journal().unwrap(), journal);
        assert!(!target.exists() && provider.receipt().is_none());
        assert_eq!(fs::read(&rollback).unwrap(), b"original");

        provider
            .save_state("app-secret-manifest.json", Some(&receipt))
            .unwrap();
        assert_eq!(
            inspect_recovery(&root, &provider).await.app_private,
            RecoveryCheck::Ready
        );
        let plan = runtime.plan_app_operation_recovery().await.unwrap();
        let report = approve_and_recover_app(&runtime, &plan).await;
        assert_eq!(report.rolled_back_actions.is_empty(), committed);
        assert!(report.private_files);
        assert_eq!(report.summary.rolled_back, usize::from(!committed));
        assert_eq!(report.summary.committed_cleanup, usize::from(committed));
        assert!(!rollback.exists() && provider.journal().is_none());
        assert_eq!(provider.receipt().unwrap(), receipt);
        if committed {
            assert!(!target.exists());
        } else {
            assert_eq!(fs::read(target).unwrap(), b"original");
        }
        fs::remove_dir_all(root).unwrap();
    }
}

#[cfg(windows)]
#[tokio::test]
async fn secret_adoption_rejects_inherited_acl_even_when_content_matches() {
    let (root, provider) = setup().await;
    let runtime = runtime(&root, provider.clone(), "password", true);
    let target = root.join("service/secrets/password");
    fs::create_dir_all(target.parent().unwrap()).unwrap();
    fs::write(&target, b"password").unwrap();
    assert!(platform::verify_acl(&target).is_err());
    let error = install(&runtime, false).await.unwrap_err();
    assert!(
        format!("{error:#}").contains("private path ACL"),
        "{error:#}"
    );
    assert_eq!(provider.calls.load(Ordering::SeqCst), 0);
    assert_eq!(fs::read(&target).unwrap(), b"password");
    assert!(runtime.secret_store().unwrap().entries.is_empty());
    assert!(provider.journal().is_none());
    assert!(!root.join("service/compose.yml").exists());

    fs::remove_file(&target).unwrap();
    private_replacement(&target, b"password");
    install(&runtime, false).await.unwrap();
    assert_eq!(runtime.secret_store().unwrap().entries.len(), 1);
    fs::remove_dir_all(root).unwrap();
}

#[tokio::test]
async fn secret_path_lock_rechecks_approval_before_backend_contact() {
    struct Check(Arc<Fake>);
    impl ConfigurationCheck for Check {
        fn verify(
            &self,
        ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<()>> + Send + '_>> {
            Box::pin(async {
                ensure!(
                    !self.0.locked.load(Ordering::SeqCst),
                    "inputs changed during private file lock"
                );
                Ok(())
            })
        }
    }
    let (root, provider) = setup().await;
    let runtime = runtime(&root, provider.clone(), "password", true)
        .with_configuration_check(Box::new(Check(provider.clone())));
    let error = install(&runtime, false).await.unwrap_err();
    assert!(
        error
            .to_string()
            .contains("inputs changed during private file lock"),
        "{error:#}"
    );
    assert_eq!(provider.calls.load(Ordering::SeqCst), 0);
    assert!(provider.journal().is_none() && provider.receipt().is_none());
    assert!(!root.join("service/secrets/password").exists());
    assert!(!root.join(".shine/app-manifest.toml").exists());
    fs::remove_dir_all(root).unwrap();
}

#[tokio::test]
async fn edit_during_secret_preparation_invalidates_approval_before_writes() {
    let (root, mut provider) = setup().await;
    let ordinary = root.join("service/compose.yml");
    fs::create_dir(root.join("service")).unwrap();
    Arc::get_mut(&mut provider).unwrap().edit_during_decrypt = Some(ordinary.clone());
    let runtime = runtime(&root, provider.clone(), "password", true);
    let error = install(&runtime, false).await.unwrap_err();
    assert!(
        error.is::<shine_core::plan::PlanApprovalError>(),
        "{error:#}"
    );
    assert_eq!(provider.calls.load(Ordering::SeqCst), 1);
    assert_eq!(fs::read(ordinary).unwrap(), b"concurrent edit");
    assert!(!root.join("service/secrets/password").exists());
    assert!(!root.join(".shine/app-manifest.toml").exists());
    assert!(runtime.secret_store().unwrap().entries.is_empty());
    fs::remove_dir_all(root).unwrap();
}

#[tokio::test]
async fn ordinary_install_failure_preserves_committed_secret_on_retry() {
    let (root, provider) = setup().await;
    let retry = runtime(&root, provider.clone(), "password", true);
    let secret = root.join("service/secrets/password");
    // Once the secret is committed, this cache path has a regular file as its parent.
    let mut context = retry.context().clone();
    context.presets_dir = secret.join("cache");
    let blocked = CoreRuntime::new(RealHost, context, retry.presets().clone())
        .with_secret_file_provider(provider.clone());
    let error = install(&blocked, false).await.unwrap_err();
    assert!(
        format!("{error:#}").contains("app preset cache"),
        "{error:#}"
    );
    let receipt = provider.receipt().unwrap();
    let target = root.join("service/compose.yml");
    assert_eq!(fs::read(&secret).unwrap(), b"password");
    assert!(!target.exists());
    assert!(provider.journal().is_none());

    install(&retry, false).await.unwrap();
    assert_eq!(fs::read(target).unwrap(), b"services: {}");
    assert_eq!(fs::read(secret).unwrap(), b"password");
    assert_eq!(provider.receipt(), Some(receipt));
    assert_eq!(provider.calls.load(Ordering::SeqCst), 1);
    fs::remove_dir_all(root).unwrap();
}

#[tokio::test]
async fn secret_receipt_failure_recovers_the_previous_file() {
    let (root, provider) = setup().await;
    install(&runtime(&root, provider.clone(), "old", true), false)
        .await
        .unwrap();
    let new = runtime(&root, provider.clone(), "new", true);
    provider.fail_receipt.store(true, Ordering::SeqCst);
    assert_interrupted_install(&new, "injected receipt failure").await;
    let plan = new.plan_app_operation_recovery().await.unwrap();
    let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
    let receipt = provider.receipt().unwrap();
    let mut conflicting: SecretStore = serde_json::from_slice(&receipt).unwrap();
    conflicting.entries[0].source_version.push_str("-changed");
    provider
        .save_state(
            "app-secret-manifest.json",
            Some(&serde_json::to_vec(&conflicting).unwrap()),
        )
        .unwrap();
    assert_eq!(
        inspect_recovery(&root, &provider).await.app_private,
        RecoveryCheck::Blocked
    );
    assert_recovery_rejected(&new, &approval).await;
    provider
        .save_state("app-secret-manifest.json", Some(&receipt))
        .unwrap();
    let plan = new.plan_app_operation_recovery().await.unwrap();
    let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
    #[cfg(unix)]
    {
        // A detached mirror can start pointing at an existing destination
        // without any change to the secret, rollback, receipt or journal.
        let mirror = root.join(".shine/overlay");
        let evidence = provider.journal().unwrap();
        let receipt = provider.receipt().unwrap();
        let calls = provider.calls.load(Ordering::SeqCst);
        std::os::unix::fs::symlink(root.join("service/secrets"), &mirror).unwrap();
        assert!(!new.plan_app_operation_recovery().await.unwrap().is_ready());
        assert_recovery_rejected(&new, &approval).await;
        assert_eq!(provider.calls.load(Ordering::SeqCst), calls);
        assert_eq!(provider.journal().unwrap(), evidence);
        assert_eq!(provider.receipt().unwrap(), receipt);
        assert_eq!(fs::read(mirror.join("password")).unwrap(), b"new");
        assert_eq!(
            fs::read(mirror.join("password.shine.secret.rollback")).unwrap(),
            b"old"
        );
        fs::remove_file(mirror).unwrap();
    }
    new.recover_app_operation_approved(&approval).await.unwrap();
    assert_eq!(
        fs::read(root.join("service/secrets/password")).unwrap(),
        b"old"
    );
    assert!(!root.join(".shine/app-secret-operation.json").exists());
    install(&new, false).await.unwrap();
    fs::remove_dir_all(root).unwrap();
}

#[tokio::test]
async fn f18_private_recovery_requires_the_durable_key_before_the_first_receipt() {
    for missing_target in [false, true] {
        let (root, provider) = setup().await;
        let runtime = runtime(&root, provider.clone(), "new", true);
        provider.fail_receipt.store(true, Ordering::SeqCst);
        assert!(install(&runtime, false).await.is_err());
        let journal = provider.journal().unwrap();
        assert!(provider.receipt().is_none());
        let key = root.join(".shine/app-secret-fingerprint.key");
        let target = root.join("service/secrets/password");
        if missing_target {
            fs::remove_file(&target).unwrap();
        }
        let saved = root.join("saved-key");
        fs::rename(&key, &saved).unwrap();
        if missing_target {
            // Simulate a new process without the initial review key.
            KEYS.get().unwrap().lock().unwrap().remove(&key);
        }
        let error = runtime.plan_app_operation_recovery().await.unwrap_err();
        assert!(error.to_string().contains("fingerprint key"), "{error:#}");
        assert_eq!(
            inspect_recovery(&root, &provider).await.app_private,
            RecoveryCheck::Incomplete {
                journal_seen: true,
                reason: RecoveryIssue::FingerprintKey,
            }
        );
        assert!(!key.exists());
        assert_eq!(
            KEYS.get().unwrap().lock().unwrap().contains_key(&key),
            !missing_target
        );
        assert_eq!(provider.journal().unwrap(), journal);
        assert_eq!(target.exists(), !missing_target);
        fs::rename(saved, &key).unwrap();
        assert!(
            runtime
                .plan_app_operation_recovery()
                .await
                .unwrap()
                .is_ready()
        );
        assert_eq!(
            inspect_recovery(&root, &provider).await.app_private,
            RecoveryCheck::Ready
        );
        fs::remove_dir_all(root).unwrap();
    }
}

async fn inspect_recovery(root: &Path, provider: &Arc<Fake>) -> RecoveryChecks {
    let calls = provider.calls.load(Ordering::SeqCst);
    let checks = RecoveryChecks::inspect(
        &RealHost,
        root,
        &root.join(".shine"),
        Some(provider.clone()),
    )
    .await;
    assert_eq!(provider.calls.load(Ordering::SeqCst), calls);
    checks
}

#[tokio::test]
async fn f18_ordinary_recovery_preserves_private_claims() {
    let (root, provider) = setup().await;
    let runtime = runtime(&root, provider.clone(), "owned", true);
    install(&runtime, false).await.unwrap();
    let receipt = provider.receipt().unwrap();
    let ordinary = root.join(".shine").join(APP_OPERATION_JOURNAL_FILE);
    let target = root.join("service/secrets/password");
    let rollback = target.with_file_name("password.shine.secret.rollback");
    for path in [&target, &rollback] {
        let bytes = ordinary_creation_journal(path);
        fs::write(&ordinary, &bytes).unwrap();
        assert_eq!(
            inspect_recovery(&root, &provider).await.app_files,
            RecoveryCheck::Blocked
        );
        let plan = runtime.plan_app_operation_recovery().await.unwrap();
        assert!(PlanApprovalV1::for_reviewed_plan(&plan).is_err());
        assert_eq!(fs::read_to_string(&ordinary).unwrap(), bytes);
    }
    let parent = root.join("other");
    let destination = parent.join("password");
    fs::create_dir(&parent).unwrap();
    fs::write(&destination, b"owned").unwrap();
    let bytes = ordinary_creation_journal(&destination);
    fs::write(&ordinary, &bytes).unwrap();
    let plan = runtime.plan_app_operation_recovery().await.unwrap();
    let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
    provider
        .save_state("app-secret-manifest.json", Some(b"{"))
        .unwrap();
    assert_eq!(
        inspect_recovery(&root, &provider).await.app_files,
        RecoveryCheck::Incomplete {
            journal_seen: true,
            reason: RecoveryIssue::Evidence,
        }
    );
    assert_recovery_rejected(&runtime, &approval).await;
    provider
        .save_state("app-secret-manifest.json", Some(&receipt))
        .unwrap();
    #[cfg(unix)]
    {
        let saved = root.join("saved");
        fs::rename(&parent, &saved).unwrap();
        std::os::unix::fs::symlink(target.parent().unwrap(), &parent).unwrap();
        assert_eq!(
            inspect_recovery(&root, &provider).await.app_files,
            RecoveryCheck::Blocked
        );
        assert_recovery_rejected(&runtime, &approval).await;
        fs::remove_file(&parent).unwrap();
        fs::rename(saved, &parent).unwrap();
    }
    assert_eq!(fs::read_to_string(&ordinary).unwrap(), bytes);
    assert_eq!(fs::read(&destination).unwrap(), b"owned");
    let plan = runtime.plan_app_operation_recovery().await.unwrap();
    approve_and_recover_app(&runtime, &plan).await;
    assert!(!ordinary.exists() && !destination.exists());
    assert_eq!(provider.receipt().unwrap(), receipt);
    assert_eq!(fs::read(target).unwrap(), b"owned");
    fs::remove_dir_all(root).unwrap();
}

#[tokio::test]
async fn f18_private_and_ordinary_journals_require_separate_reviews() {
    let (root, provider) = setup().await;
    let runtime = runtime(&root, provider.clone(), "new", true);
    assert_eq!(
        inspect_recovery(&root, &provider).await.app_private,
        RecoveryCheck::NoJournal
    );
    assert!(!root.join(".shine").exists());
    provider.fail_receipt.store(true, Ordering::SeqCst);
    assert!(install(&runtime, false).await.is_err());
    let private = provider.journal().unwrap();
    let ordinary = root.join(".shine").join(APP_OPERATION_JOURNAL_FILE);
    let destination = root.join("other-file");
    fs::write(&destination, b"owned").unwrap();
    let bytes = ordinary_creation_journal(&destination);
    fs::write(&ordinary, &bytes).unwrap();
    let checks = inspect_recovery(&root, &provider).await;
    assert_eq!(checks.app_private, RecoveryCheck::Ready);
    assert_eq!(checks.app_files, RecoveryCheck::AfterPrivate);
    assert_eq!(provider.journal().unwrap(), private);
    let original: serde_json::Value = serde_json::from_slice(&private).unwrap();
    let mut future = original.clone();
    future["version"] = 999.into();
    let mut wrong_target = original.clone();
    wrong_target["desired"]["target"] = serde_json::json!(destination);
    let mut wrong_applied = original.clone();
    wrong_applied["applied"]["fingerprint"] = "changed".into();
    let mut missing_protection = original.clone();
    missing_protection["before"] = original["applied"].clone();
    let mut no_transition = original;
    no_transition["desired"] = serde_json::Value::Null;
    no_transition["applied"] = serde_json::Value::Null;
    for invalid in [
        future,
        wrong_target,
        no_transition,
        wrong_applied,
        missing_protection,
    ] {
        let damaged = serde_json::to_vec(&invalid).unwrap();
        provider
            .save_state("app-secret-operation.json", Some(&damaged))
            .unwrap();
        let checks = inspect_recovery(&root, &provider).await;
        assert_eq!(
            checks.app_private,
            RecoveryCheck::Incomplete {
                journal_seen: true,
                reason: RecoveryIssue::Evidence,
            }
        );
        assert_eq!(checks.app_files, RecoveryCheck::AfterPrivate);
        assert!(runtime.plan_app_operation_recovery().await.is_err());
        assert_eq!(provider.journal().unwrap().as_slice(), damaged);
    }
    provider
        .save_state("app-secret-operation.json", Some(&private))
        .unwrap();
    let plan = runtime.plan_app_operation_recovery().await.unwrap();
    let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
    runtime
        .recover_app_operation_approved(&approval)
        .await
        .unwrap();
    assert_eq!(fs::read_to_string(&ordinary).unwrap(), bytes);
    let checks = inspect_recovery(&root, &provider).await;
    assert_eq!(checks.app_private, RecoveryCheck::NoJournal);
    assert_eq!(checks.app_files, RecoveryCheck::Ready);
    assert_recovery_rejected(&runtime, &approval).await;
    assert_eq!(fs::read_to_string(&ordinary).unwrap(), bytes);
    assert_eq!(fs::read(&destination).unwrap(), b"owned");
    let plan = runtime.plan_app_operation_recovery().await.unwrap();
    let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
    runtime
        .recover_app_operation_approved(&approval)
        .await
        .unwrap();
    assert!(!ordinary.exists() && !destination.exists());
    fs::remove_dir_all(root).unwrap();
}

#[tokio::test]
async fn private_recovery_preserves_a_damaged_ordinary_journal_for_reinspection() {
    let (root, provider) = setup().await;
    let runtime = runtime(&root, provider.clone(), "new", true);
    provider.fail_receipt.store(true, Ordering::SeqCst);
    assert!(install(&runtime, false).await.is_err());
    assert!(!provider.fail_receipt.load(Ordering::SeqCst));
    assert!(provider.receipt().is_none());
    let private = provider.journal().unwrap();
    let target = root.join("service/secrets/password");
    assert_eq!(fs::read(&target).unwrap(), b"new");

    // Simulate a second interrupted operation. Failure to parse its journal
    // must not hide the private recovery or let that recovery consume both.
    let ordinary = root.join(".shine").join(APP_OPERATION_JOURNAL_FILE);
    let damaged = b"schema_version = [";
    assert!(!ordinary.try_exists().unwrap());
    fs::write(&ordinary, damaged).unwrap();
    let checks = inspect_recovery(&root, &provider).await;
    assert_eq!(checks.app_private, RecoveryCheck::Ready);
    assert_eq!(
        checks.app_files,
        RecoveryCheck::Incomplete {
            journal_seen: true,
            reason: RecoveryIssue::Evidence,
        }
    );
    let plan = runtime.plan_app_operation_recovery().await.unwrap();
    assert_eq!(provider.journal(), Some(private));
    assert_eq!(fs::read(&ordinary).unwrap(), damaged);
    assert_eq!(fs::read(&target).unwrap(), b"new");
    approve_and_recover_app(&runtime, &plan).await;
    assert!(provider.journal().is_none());
    assert!(!target.try_exists().unwrap());
    let error = runtime.plan_app_operation_recovery().await.unwrap_err();
    assert!(error.to_string().contains("parse App operation journal"));
    assert_eq!(fs::read(&ordinary).unwrap(), damaged);
    fs::remove_dir_all(root).unwrap();
}

#[tokio::test]
async fn secret_update_checks_match_planned_actions_without_decrypting() {
    use shine_core::plan::PlanActionV1;
    let (root, provider) = setup().await;
    install(&runtime(&root, provider.clone(), "cipher", false), false)
        .await
        .unwrap();
    let target = root.join("service/secrets/password");
    for (existing, action, code) in [
        (false, PlanActionV1::Create, "app_secret_decrypt_create"),
        (true, PlanActionV1::Update, "app_secret_adopt_only_if_equal"),
    ] {
        if existing {
            fs::create_dir_all(target.parent().unwrap()).unwrap();
            private_replacement(&target, b"unverified");
        }
        let service = shine_core::frontend::FrontendService::new(runtime(
            &root,
            provider.clone(),
            "cipher",
            true,
        ));
        let inspection = service.inspect_apps(vec!["demo".into()]).await.unwrap();
        let plan = service
            .runtime()
            .plan_apps(request(LifecycleOperation::Upgrade))
            .await
            .unwrap();
        let step = plan
            .steps
            .iter()
            .find(|s| {
                s.resource
                    .as_deref()
                    .is_some_and(|r| r.starts_with("secret:"))
            })
            .unwrap();
        let pending = inspection
            .lifecycle
            .outcomes
            .iter()
            .find(|o| o.resource == step.resource)
            .unwrap();
        assert_eq!(step.action, action);
        assert_eq!(step.diagnostic_codes, [code]);
        assert_eq!(pending.diagnostic_codes, step.diagnostic_codes);
        assert_eq!(provider.calls.load(Ordering::SeqCst), 0);
        assert!(provider.receipt().is_none() && provider.journal().is_none());
        assert!(!provider.io.key_path().exists());
        assert_eq!(target.exists(), existing);
    }
    fs::remove_dir_all(root).unwrap();
}

#[tokio::test]
async fn manual_declaration_installs_only_ciphertext_and_workspace() {
    let (root, provider) = setup().await;
    install(&runtime(&root, provider.clone(), "cipher", false), false)
        .await
        .unwrap();
    assert!(root.join("service/encrypted/password.enc").exists());
    assert!(!root.join("service/secrets/password").exists());
    assert_eq!(provider.calls.load(Ordering::SeqCst), 0);
    fs::remove_dir_all(root).unwrap();
}

#[tokio::test]
async fn preview_and_stale_approval_never_decrypt_or_overwrite() {
    let (root, provider) = setup().await;
    let runtime = runtime(&root, provider.clone(), "approved", true);
    let preview = runtime
        .preview_install_apps(
            AppLifecycleRequest {
                target: Some("demo".into()),
                dry_run: true,
                force: false,
            },
            &mut NullObserver,
            &mut Interaction,
        )
        .await
        .unwrap();
    assert!(
        preview
            .files
            .iter()
            .any(|f| f.transforms.iter().any(|t| t == "secret-file"))
    );
    assert_eq!(provider.calls.load(Ordering::SeqCst), 0);
    let request = request(LifecycleOperation::Install);
    let plan = runtime.plan_apps(request.clone()).await.unwrap();
    let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
    fs::create_dir_all(root.join("service/secrets")).unwrap();
    fs::write(root.join("service/secrets/password"), "concurrent").unwrap();
    assert!(
        runtime
            .install_apps_approved(request, &approval, &mut NullObserver, &mut Interaction)
            .await
            .is_err()
    );
    assert_eq!(provider.calls.load(Ordering::SeqCst), 0);
    assert!(!root.join("service/compose.yml").exists());
    fs::remove_dir_all(root).unwrap();
}

#[tokio::test]
async fn disabling_auto_keeps_ownership_and_missing_key_blocks_mutation() {
    let (root, provider) = setup().await;
    install(&runtime(&root, provider.clone(), "old", true), false)
        .await
        .unwrap();
    let manual = runtime(&root, provider.clone(), "new", false);
    install(&manual, false).await.unwrap();
    assert_eq!(
        fs::read(root.join("service/secrets/password")).unwrap(),
        b"old"
    );
    assert_eq!(manual.secret_store().unwrap().entries.len(), 1);
    assert_eq!(provider.calls.load(Ordering::SeqCst), 1);
    fs::remove_file(root.join(".shine/app-secret-fingerprint.key")).unwrap();
    assert_eq!(
        inspect_recovery(&root, &provider).await.app_private,
        RecoveryCheck::Incomplete {
            journal_seen: false,
            reason: RecoveryIssue::FingerprintKey,
        }
    );
    assert!(install(&manual, false).await.is_err());
    assert_eq!(
        fs::read(root.join("service/secrets/password")).unwrap(),
        b"old"
    );
    fs::remove_dir_all(root).unwrap();
}

#[tokio::test]
async fn f18_private_save_before_rollback_move() {
    check_private_save(false).await;
}

#[tokio::test]
async fn f18_private_save_after_rollback_move() {
    check_private_save(true).await;
}

async fn check_private_save(after_move: bool) {
    let (root, provider) = setup().await;
    install(&runtime(&root, provider.clone(), "old", true), false)
        .await
        .unwrap();
    let rt = runtime(&root, provider.clone(), "new", true);
    provider.fail_receipt.store(true, Ordering::SeqCst);
    assert!(install(&rt, false).await.is_err());
    let target = root.join("service/secrets/password");
    let rollback = target.with_file_name("password.shine.secret.rollback");
    let journal = provider.journal().unwrap();
    let plan = rt.plan_app_operation_recovery().await.unwrap();
    let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
    let writes = provider.permission_writes.load(Ordering::SeqCst);
    provider.edit_after_move.store(after_move, Ordering::SeqCst);
    provider
        .edit_after_remove
        .store(!after_move, Ordering::SeqCst);
    let result = rt.recover_app_operation_approved(&approval).await;
    let preserved = fs::read(if after_move { &target } else { &rollback }).ok();
    let pending = provider.journal();
    fs::remove_dir_all(root).unwrap();
    assert!(result.is_err());
    assert_eq!(preserved.as_deref(), Some(b"later save".as_slice()));
    assert_eq!(provider.permission_writes.load(Ordering::SeqCst), writes);
    assert_eq!(pending, Some(journal));
}

#[tokio::test]
async fn f18_private_recovery_preserves_an_edit_during_the_final_review() {
    let (root, provider) = setup().await;
    let runtime = runtime(&root, provider.clone(), "original", true);
    provider.fail_receipt.store(true, Ordering::SeqCst);
    assert!(install(&runtime, false).await.is_err());
    let target = root.join("service/secrets/password");
    let journal = provider.journal().unwrap();
    let plan = runtime.plan_app_operation_recovery().await.unwrap();
    let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
    provider.locked.store(false, Ordering::SeqCst);
    provider
        .edit_after_locked_read
        .store(true, Ordering::SeqCst);
    assert_recovery_rejected(&runtime, &approval).await;
    assert_eq!(fs::read(&target).unwrap(), b"edited");
    assert_eq!(provider.journal().unwrap(), journal);
    assert!(
        !runtime
            .plan_app_operation_recovery()
            .await
            .unwrap()
            .is_ready()
    );
    fs::remove_dir_all(root).unwrap();
}

#[cfg(unix)]
#[tokio::test]
async fn f18_private_retry_only_writes_changed_permissions() {
    for mode in [0o600, 0o400] {
        let (root, provider) = setup().await;
        let initial = runtime_with_metadata(
            &root,
            provider.clone(),
            "old",
            &secret_metadata(true).replace("0400", &format!("{mode:04o}")),
        );
        install(&initial, false).await.unwrap();
        let runtime = runtime(&root, provider.clone(), "new", true);
        provider.fail_create.store(true, Ordering::SeqCst);
        assert!(install(&runtime, false).await.is_err());
        let target = root.join("service/secrets/password");
        let rollback = target.with_file_name("password.shine.secret.rollback");
        // A prior attempt restored the file and stopped before retiring its journal.
        fs::rename(&rollback, &target).unwrap();
        let plan = runtime.plan_app_operation_recovery().await.unwrap();
        let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
        let before = provider.permission_writes.load(Ordering::SeqCst);
        let report = runtime
            .recover_app_operation_approved(&approval)
            .await
            .unwrap();
        let changed = usize::from(mode != 0o600);
        assert_eq!(
            provider.permission_writes.load(Ordering::SeqCst) - before,
            changed
        );
        assert_eq!(report.summary.rolled_back, changed);
        assert_eq!(report.rolled_back_actions.len(), 1);
        assert_eq!(
            fs::metadata(&target).unwrap().permissions().mode() & 0o777,
            mode
        );
        assert_eq!(fs::read(target).unwrap(), b"old");
        assert!(provider.journal().is_none());
        fs::remove_dir_all(root).unwrap();
    }
}

#[tokio::test]
async fn recovery_preserves_replaced_destination() {
    let (root, provider) = setup().await;
    install(&runtime(&root, provider.clone(), "old", true), false)
        .await
        .unwrap();
    let updated = runtime(&root, provider.clone(), "new", true);
    provider.fail_receipt.store(true, Ordering::SeqCst);
    assert!(install(&updated, false).await.is_err());
    let target = root.join("service/secrets/password");
    replace_private_file(&target, b"new");
    let plan = updated.plan_app_operation_recovery().await.unwrap();
    assert!(PlanApprovalV1::for_reviewed_plan(&plan).is_err());
    assert!(root.join(".shine/app-secret-operation.json").exists());
    assert_eq!(fs::read(&target).unwrap(), b"new");
    fs::remove_dir_all(root).unwrap();
}

async fn retain_only_secret(first: &CoreRuntime<RealHost>) -> PathBuf {
    let root = &first.context().home_dir;
    install(first, false).await.unwrap();
    let target = root.join("service/secrets/password");
    replace_private_file(&target, b"local edit");
    let req = request(LifecycleOperation::Uninstall);
    let plan = first.plan_apps(req.clone()).await.unwrap();
    let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
    uninstall_with_approval(first, req, &approval)
        .await
        .unwrap();
    assert!(!root.join("service/compose.yml").exists());
    assert_eq!(first.secret_store().unwrap().entries.len(), 1);
    replace_private_file(&target, b"old");
    target
}

async fn failed_upgrade(
    rt: &CoreRuntime<impl FileSystemHost + PrivilegedFileSystemHost + ProcessHost>,
    req: &AppPlanRequest,
    approval: &PlanApprovalV1,
) -> String {
    let error = rt
        .upgrade_apps_approved(
            req.clone(),
            approval,
            Default::default(),
            &mut NullObserver,
            &mut Interaction,
        )
        .await
        .unwrap_err();
    format!("{error:#}")
}

#[tokio::test]
async fn generator_failure_after_pruning_the_last_secret_reports_reinstallation() {
    // Redirect the mirror after generation so a valid merge fails at the guarded write.
    struct Redirect(InMemoryHost, PathBuf);
    impl ConfigurationCheck for Redirect {
        fn verify(
            &self,
        ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<()>> + Send + '_>> {
            Box::pin(async {
                let operations = self.0.operations();
                if operations
                    .iter()
                    .any(|op| matches!(op, HostOperation::Run { .. }))
                    && !operations
                        .iter()
                        .any(|op| matches!(op, HostOperation::CreateSymlink { .. }))
                {
                    self.0
                        .symlink(&self.1.join("service"), &self.1.join(".shine/overlay"))
                        .await
                        .unwrap();
                }
                Ok(())
            })
        }
    }
    let mut req = request(LifecycleOperation::Upgrade);
    req.target = None;
    req.prune_stale = true;
    let failures = [
        "receipt",
        "rollback cleanup",
        "journal clear",
        "generator",
        "admin JSON",
        "admin write",
    ];
    for failure in failures {
        let write = failure == "admin write";
        let admin = write || failure == "admin JSON";
        let mut metadata = "dest='~/service'\npost_upgrade={command='reload'}\n[permissions]\nschema_version=1\ncommands=['reload']\nadministrator=true\nenvironment=[{name='ENABLE',sensitivity='plain'}]\n\
            [[files]]\nsource='compose.yml'\ngenerator={script='gen.sh',when_env='ENABLE',auto=true,env=[{source='ENABLE',sensitivity='plain'}]}\n".to_owned();
        if admin {
            metadata.push_str(
                "requires_admin=true\ninstall_mode='json-merge'\nmanaged_keys=['services']\n",
            );
        }
        let snapshot = PresetSnapshot::builder(PresetSourceKind::Embedded)
            .file("app/demo/shine.toml", metadata.into_bytes())
            .file("app/demo/compose.yml", b"services: {}".to_vec())
            .file("app/demo/gen.sh", b"#!/bin/sh\nexit 7".to_vec())
            .build();
        let (root, provider) = setup().await;
        let first = runtime(&root, provider.clone(), "old", true);
        let target = retain_only_secret(&first).await;
        let mut context = first.context().clone();
        context.running_as_admin = admin;
        context.env.insert("ENABLE".into(), "1".into());
        let host = InMemoryHost::new();
        let mut next = CoreRuntime::new(host.clone(), context, snapshot)
            .with_secret_file_provider(provider.clone());
        if write {
            next = next.with_configuration_check(Box::new(Redirect(host, root.clone())));
        }
        let plan = next.plan_apps(req.clone()).await.unwrap();
        let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
        provider
            .fail_receipt
            .store(failure == "receipt", Ordering::SeqCst);
        provider
            .fail_cleanup
            .store(failure == "rollback cleanup", Ordering::SeqCst);
        provider
            .fail_journal_clear
            .store(failure == "journal clear", Ordering::SeqCst);
        next.host().queue_process_output(Ok(ProcessOutput {
            exit_code: Some(if admin { 0 } else { 7 }),
            stdout: if write {
                br#"{"services":{}}"#.to_vec()
            } else {
                b"{}".to_vec()
            },
            ..Default::default()
        }));
        let message = failed_upgrade(&next, &req, &approval).await;
        let committed = failure != "receipt";
        let pending = failure != "generator" && !admin;
        assert_eq!(message.contains("shine app recover"), pending, "{message}");
        assert!(!target.exists());
        assert_eq!(provider.journal().is_some(), pending);
        if pending {
            assert!(
                message.contains(&format!("injected {failure} failure")),
                "{message}"
            );
            let recovery = next.plan_app_operation_recovery().await.unwrap();
            let report = approve_and_recover_app(&next, &recovery).await;
            assert!(report.private_files);
            assert_eq!(report.summary.rolled_back, usize::from(!committed));
        } else if write {
            assert!(
                message.contains("writing merged App JSON")
                    && message.contains("reserved for Shine state"),
                "{message}"
            );
            next.host()
                .remove_file(&root.join(".shine/overlay"))
                .await
                .unwrap();
        } else if admin {
            assert!(message.contains("source missing managed key"), "{message}");
        } else {
            assert!(
                message.contains("app 'demo' generator exited with 7"),
                "{message}"
            );
        }
        if committed {
            assert!(!target.exists());
        } else {
            assert_eq!(fs::read(&target).unwrap(), b"old");
        }
        for hint in [
            "App changes started for app/demo",
            "post-upgrade hooks did not run",
            "app/demo still has no installation record",
            "shine app install <category> --dry-run",
        ] {
            assert_eq!(message.contains(hint), committed, "{message}");
        }
        assert_eq!(next.secret_store().unwrap().entries.is_empty(), committed);
        assert!(provider.journal().is_none());
        assert!(
            !target
                .with_file_name("password.shine.secret.rollback")
                .exists()
        );
        let retry = next.plan_apps(req.clone()).await.unwrap();
        assert!(retry.is_ready());
        assert_eq!(retry.is_converged_upgrade(), committed);
        if write {
            let report = apply_upgrade(&next, req.clone()).await;
            assert!(report.files.is_empty() && report.updated_categories.is_empty());
            assert!(
                next.host()
                    .metadata(&root.join("service/compose.yml"))
                    .await
                    .unwrap_err()
                    .is_not_found()
            );
        }
        assert_eq!(
            next.host()
                .operations()
                .iter()
                .filter(|op| matches!(op, HostOperation::Run { .. }))
                .count(),
            usize::from(!pending)
        );
        assert_eq!(provider.calls.load(Ordering::SeqCst), 1);
        fs::remove_dir_all(root).unwrap();
    }
}

#[tokio::test]
async fn recreating_a_missing_secret_keeps_its_matching_receipt_through_cleanup_failure() {
    use shine_core::lifecycle::LifecycleEffect::{ReceiptWritten, ResourceWritten};
    let (root, provider) = setup().await;
    let rt = runtime(&root, provider.clone(), "old", true);
    install(&rt, false).await.unwrap();
    let receipt = provider.receipt().unwrap();
    let target = root.join("service/secrets/password");
    fs::remove_file(&target).unwrap();
    provider.fail_receipt.store(true, Ordering::SeqCst);
    provider.fail_journal_clear.store(true, Ordering::SeqCst);
    let req = request(LifecycleOperation::Upgrade);
    let plan = rt.plan_apps(req.clone()).await.unwrap();
    let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
    let message = failed_upgrade(&rt, &req, &approval).await;
    for hint in [
        "injected journal clear failure",
        "App changes started for app/demo",
        "shine app recover",
    ] {
        assert!(message.contains(hint), "{message}");
    }
    assert!(provider.fail_receipt.load(Ordering::SeqCst));
    let recovery = rt.plan_app_operation_recovery().await.unwrap();
    let report = approve_and_recover_app(&rt, &recovery).await;
    assert!(report.private_files && report.rolled_back_actions.is_empty());
    assert!(provider.journal().is_none());
    assert_eq!(provider.receipt().unwrap(), receipt);
    assert_eq!(fs::read(&target).unwrap(), b"old");
    apply_upgrade(&rt, req.clone()).await;
    assert_eq!(provider.calls.load(Ordering::SeqCst), 2);
    for (value, expected) in [
        ("old", &[ResourceWritten][..]),
        ("rotated", &[ResourceWritten, ReceiptWritten]),
    ] {
        fs::remove_file(&target).unwrap();
        let changed = value != "old";
        provider.fail_receipt.store(!changed, Ordering::SeqCst);
        let next = runtime(&root, provider.clone(), value, true);
        let report = apply_upgrade(&next, req.clone()).await;
        assert_eq!(single_secret_effects(&report), expected);
        assert_eq!(provider.receipt().unwrap() != receipt, changed);
        assert_eq!(fs::read(&target).unwrap(), value.as_bytes());
    }
    fs::remove_dir_all(root).unwrap();
}

#[cfg(unix)]
#[tokio::test]
async fn dangling_json_blocks_upgrade_before_secret_rotation() {
    let (root, provider) = setup().await;
    let metadata = secret_metadata(true)
        + "[[files]]\nsource='settings.json'\ninstall_mode='json-merge'\nmanaged_keys=['services']\n";
    let configured = |value| runtime_with_metadata(&root, provider.clone(), value, &metadata);
    install(&configured("old"), false).await.unwrap();
    let receipt = provider.receipt().unwrap();
    let next = configured("rotated");
    let req = request(LifecycleOperation::Upgrade);
    let plan = next.plan_apps(req.clone()).await.unwrap();
    let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
    let json = root.join("service/settings.json");
    fs::remove_file(&json).unwrap();
    std::os::unix::fs::symlink("missing", &json).unwrap();
    let plan = next.plan_apps(req.clone()).await.unwrap();
    assert!(
        plan.steps
            .iter()
            .any(|s| s.diagnostic_codes == ["app_json_destination_not_regular"])
    );
    assert!(PlanApprovalV1::for_reviewed_plan(&plan).is_err());
    failed_upgrade(&next, &req, &approval).await;
    assert_eq!(provider.calls.load(Ordering::SeqCst), 1);
    assert_eq!(provider.receipt().unwrap(), receipt);
    assert_eq!(
        fs::read(root.join("service/secrets/password")).unwrap(),
        b"old"
    );
    fs::remove_dir_all(root).unwrap();
}

#[tokio::test]
async fn upgrade_reinstalls_auxiliaries_when_only_the_secret_receipt_remains() {
    let (root, provider) = setup().await;
    let first = runtime(&root, provider.clone(), "old", true);
    let target = retain_only_secret(&first).await;
    let next = runtime(&root, provider.clone(), "rotated", true);
    let inspection = next
        .inspect_apps_with_options(
            AppInspectionOptions {
                categories: vec!["demo".into()],
                run_generators: false,
            },
            &mut NullObserver,
        )
        .await
        .unwrap();
    assert!(
        inspection
            .iter()
            .any(|row| row.file.source_rel == Path::new("compose.yml")
                && row.status == InspectionFileStatus::UpdateAvail)
    );
    for _ in 0..2 {
        let req = request(LifecycleOperation::Upgrade);
        apply_upgrade(&next, req).await;
        assert_eq!(fs::read(&target).unwrap(), b"rotated");
        assert_eq!(
            fs::read(root.join("service/compose.yml")).unwrap(),
            b"services: {}"
        );
        assert_eq!(provider.calls.load(Ordering::SeqCst), 2);
        assert!(provider.journal().is_none());
    }
    fs::remove_dir_all(root).unwrap();
}

#[tokio::test]
async fn missing_secret_target_still_blocks_an_ordinary_backup() {
    let (root, provider) = setup().await;
    let ordinary = runtime_with_metadata(
        &root,
        provider.clone(),
        "old",
        "metadata_schema_version=2\ndest='~/service'\n[[files]]\nsource='compose.yml'\ntarget='config'\n",
    );
    let secret_runtime = runtime(&root, provider.clone(), "old", true);
    install(&secret_runtime, false).await.unwrap();
    let mut store = secret_runtime.secret_store().unwrap();
    store.entries[0].category = "other".into();
    store.entries[0].target = root.join("service/config.shine.bak");
    provider
        .save_state(
            "app-secret-manifest.json",
            Some(&serde_json::to_vec(&store).unwrap()),
        )
        .unwrap();
    let manifest = root.join(".shine/app-manifest.toml");
    fs::remove_file(&manifest).unwrap();
    let destination = root.join("service/config");
    fs::write(&destination, b"original").unwrap();
    let plan = ordinary
        .plan_apps(request(LifecycleOperation::Install))
        .await
        .unwrap();
    assert!(!plan.is_ready());
    assert!(plan.steps.iter().any(|s| {
        s.diagnostic_codes
            .iter()
            .any(|code| code == "app_backup_occupied")
    }));
    assert_eq!(fs::read(destination).unwrap(), b"original");
    fs::remove_dir_all(root).unwrap();
}

#[tokio::test]
async fn filtered_upgrade_prunes_only_selected_file_and_secret_receipts() {
    let (root, provider) = setup().await;
    let first = runtime(&root, provider.clone(), "original", true);
    install(&first, false).await.unwrap();
    // Two retired categories, one with only a secret receipt.
    let mut store = first.secret_store().unwrap();
    store.entries[0].category = "private".into();
    let private = serde_json::to_vec(&store).unwrap();
    provider
        .save_state("app-secret-manifest.json", Some(&private))
        .unwrap();
    let empty = CoreRuntime::new(
        RealHost,
        first.context().clone(),
        PresetSnapshot::builder(PresetSourceKind::Embedded).build(),
    );
    let mut batch = request(LifecycleOperation::Upgrade);
    batch.target = None;
    batch.prune_stale = true;
    let selected = |id: &str| {
        empty
            .installed_app_upgrade(&batch, [id.to_owned()])
            .unwrap()
    };
    let public = selected("demo");
    let secret = selected("private");
    // No provider is needed for the ordinary category, even with --prune-stale.
    let observed = empty.with_secret_file_observer(provider.clone());
    apply_upgrade(&observed, public).await;
    assert!(!root.join("service/compose.yml").exists());
    assert_eq!(provider.receipt().unwrap().as_slice(), private);
    let target = root.join("service/secrets/password");
    assert_eq!(fs::read(&target).unwrap(), b"original");
    let runtime = observed.with_secret_file_provider(provider.clone());
    apply_upgrade(&runtime, secret).await;
    assert!(!target.exists());
    assert!(runtime.secret_store().unwrap().entries.is_empty());
    assert!(provider.journal().is_none());
    assert_eq!(provider.calls.load(Ordering::SeqCst), 1);
    fs::remove_dir_all(root).unwrap();
}

#[tokio::test]
async fn removed_secret_declaration_requires_explicit_prune() {
    use shine_core::lifecycle::LifecycleEffect::{ReceiptRemoved, ResourceRemoved};
    let metadata = secret_metadata(true);
    let (ordinary, _) = metadata.split_once("[[secret_files]]").unwrap();
    for (missing, expected) in [
        (false, &[ResourceRemoved, ReceiptRemoved][..]),
        (true, &[ReceiptRemoved]),
    ] {
        let (root, provider) = setup().await;
        let original = runtime(&root, provider.clone(), "password", true);
        install(&original, false).await.unwrap();
        let path = root.join("service/secrets/password");
        if missing {
            fs::remove_file(&path).unwrap();
        }
        let changed = runtime_with_metadata(&root, provider.clone(), "password", ordinary);
        let mut req = request(LifecycleOperation::Upgrade);
        apply_upgrade(&changed, req.clone()).await;
        assert_eq!(path.exists(), !missing);
        assert_eq!(changed.secret_store().unwrap().entries.len(), 1);
        req.prune_stale = true;
        let report = apply_upgrade(&changed, req).await;
        assert_eq!(single_secret_effects(&report), expected);
        assert!(!path.exists());
        assert!(changed.secret_store().unwrap().entries.is_empty());
        assert_eq!(provider.calls.load(Ordering::SeqCst), 1);
        fs::remove_dir_all(root).unwrap();
    }
}

#[cfg(unix)]
#[tokio::test]
async fn interrupted_permission_repair_protects_rollback_and_restores_original() {
    let (root, provider) = setup().await;
    let runtime = runtime(&root, provider.clone(), "password", true);
    install(&runtime, false).await.unwrap();
    let target = root.join("service/secrets/password");
    fs::set_permissions(&target, fs::Permissions::from_mode(0o644)).unwrap();
    fs::write(&target, "local-change").unwrap();
    provider.fail_create.store(true, Ordering::SeqCst);
    assert!(install(&runtime, true).await.is_err());
    let rollback = root.join("service/secrets/password.shine.secret.rollback");
    assert_eq!(
        fs::metadata(&rollback).unwrap().permissions().mode() & 0o777,
        0o600
    );
    assert_eq!(fs::read(&rollback).unwrap(), b"local-change");
    let plan = runtime.plan_app_operation_recovery().await.unwrap();
    approve_and_recover_app(&runtime, &plan).await;
    assert_eq!(fs::read(&target).unwrap(), b"local-change");
    assert_eq!(
        fs::metadata(&target).unwrap().permissions().mode() & 0o777,
        0o644
    );
    assert!(!rollback.exists());
    fs::remove_dir_all(root).unwrap();
}

#[tokio::test]
async fn initial_secret_receipt_failure_recovers_only_the_created_file() {
    for replaced in [false, true] {
        let (root, provider) = setup().await;
        let runtime = runtime(&root, provider.clone(), "new", true);
        provider.fail_receipt.store(true, Ordering::SeqCst);
        assert!(install(&runtime, false).await.is_err());
        let target = root.join("service/secrets/password");
        if replaced {
            replace_private_file(&target, b"new");
        }
        let check = inspect_recovery(&root, &provider).await.app_private;
        assert_eq!(
            check,
            if replaced {
                RecoveryCheck::Blocked
            } else {
                RecoveryCheck::Ready
            }
        );
        let plan = runtime.plan_app_operation_recovery().await.unwrap();
        let approval = PlanApprovalV1::for_reviewed_plan(&plan);
        if replaced {
            assert!(approval.is_err());
            assert_eq!(fs::read(&target).unwrap(), b"new");
            assert!(root.join(".shine/app-secret-operation.json").exists());
        } else {
            runtime
                .recover_app_operation_approved(&approval.unwrap())
                .await
                .unwrap();
            assert!(!target.exists());
            assert!(!root.join(".shine/app-secret-operation.json").exists());
        }
        fs::remove_dir_all(root).unwrap();
    }
}

#[tokio::test]
async fn secret_and_ordinary_ownership_reject_case_alias_takeover() {
    for secret_first in [false, true] {
        let (root, provider) = setup().await;
        let secret = runtime(&root, provider.clone(), "password", true);
        let ordinary = runtime_with_metadata(
            &root,
            provider.clone(),
            "password",
            "metadata_schema_version=2\ndest='~/service'\n[[files]]\nsource='compose.yml'\ntarget='SECRETS/password'\n",
        );
        let (first, next) = if secret_first {
            (&secret, &ordinary)
        } else {
            (&ordinary, &secret)
        };
        install(first, false).await.unwrap();
        let plan = next
            .plan_apps(request(LifecycleOperation::Install))
            .await
            .unwrap();
        assert!(PlanApprovalV1::for_reviewed_plan(&plan).is_err());
        assert!(install(next, true).await.is_err());
        fs::remove_dir_all(root).unwrap();
    }
}

#[cfg(unix)]
#[tokio::test]
async fn app_secret_target_cannot_enter_reserved_paths_through_an_alias() {
    for (dir, diagnostic) in [
        (".shine/rendered/shell", "shell_output_reserved"),
        (".shine/tasks.lock", "shine_state_reserved"),
        (".shine/overlay/sub", "shine_state_reserved"),
    ] {
        let (root, provider) = setup().await;
        let output = root.join(dir);
        fs::create_dir_all(&output).unwrap();
        fs::create_dir_all(root.join("service")).unwrap();
        std::os::unix::fs::symlink(&output, root.join("service/secrets")).unwrap();
        let runtime = runtime(&root, provider, "password", true);
        let plan = runtime
            .plan_apps(request(LifecycleOperation::Install))
            .await
            .unwrap();
        assert!(!plan.is_ready());
        assert!(plan.steps.iter().any(|s| {
            s.resource.as_deref() == Some("secret-file")
                && s.diagnostic_codes.iter().any(|code| code == diagnostic)
        }));
        fs::remove_dir_all(root).unwrap();
    }
}
