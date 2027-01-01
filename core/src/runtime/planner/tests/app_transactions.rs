//! App transactions regressions.
use super::*;
use crate::action::ActionKindV1;
use crate::runtime::tests::poll_once;
use FilesystemAccessV1::{Remove, Write};

async fn uninstall_with_approval(
    runtime: &CoreRuntime<InMemoryHost>,
    request: AppPlanRequest,
    approval: &PlanApprovalV1,
) -> AppLifecycleReport {
    runtime
        .uninstall_apps_approved(
            request,
            approval,
            &mut crate::runtime::NullObserver,
            &mut Interaction,
        )
        .await
        .unwrap()
}

async fn single_approved_action(
    runtime: &CoreRuntime<InMemoryHost>,
    request: &AppPlanRequest,
    plan: &PlanV1,
    approval: &PlanApprovalV1,
) -> ActionKindV1 {
    let irs = runtime
        .approved_app_file_action_irs(request, plan, approval)
        .await
        .unwrap();
    let [ir]: [_; 1] = irs.try_into().expect("expected exactly one action IR");
    let [action]: [_; 1] = ir
        .actions
        .try_into()
        .expect("expected exactly one action in the IR");
    action.kind
}

#[derive(Default)]
struct AdminReview {
    edit: Option<(InMemoryHost, PathBuf)>,
    grant: bool,
    calls: usize,
}
impl RuntimeInteraction for AdminReview {
    fn confirm(&mut self, _code: &'static str, default: bool) -> Result<bool> {
        Ok(default)
    }
    fn authorize_admin<'a>(
        &'a mut self,
        count: usize,
    ) -> Pin<Box<dyn Future<Output = Result<bool>> + Send + 'a>> {
        assert_eq!(count, 1);
        self.calls += 1;
        if let Some((host, path)) = self.edit.take() {
            host.put_file(path, b"later edit".to_vec());
        }
        Box::pin(async move { Ok(self.grant) })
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

#[tokio::test]
async fn whole_app_cleanup_retains_failed_receipts_until_approved_retry() {
    let runtime = runtime(privileged_static_copy_app_snapshot());
    let (destination, backup) =
        seed_privileged_static_copy_app(&runtime, b"managed", Some(b"original")).await;
    let backup = backup.unwrap();
    let manifest_path = runtime.context().shine_dir.join("app-manifest.toml");
    let before = app_manifest(&runtime).await;
    let extra = runtime.context().presets_dir.join("app/demo/extra.txt");
    runtime.host().put_file(&extra, b"extra cache".to_vec());
    let request = AppPlanRequest {
        purge: true,
        ..app_request(LifecycleOperation::Uninstall, None)
    };
    let plan = runtime.plan_apps(request.clone()).await.unwrap();
    let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
    let report = runtime
        .uninstall_apps_approved(
            request.clone(),
            &approval,
            &mut crate::runtime::NullObserver,
            &mut AdminReview::default(),
        )
        .await
        .unwrap();
    assert_eq!(report.lifecycle.summary().failed, 1);
    assert_eq!(app_manifest(&runtime).await, before);
    assert_eq!(runtime.host().read(&destination).await.unwrap(), b"managed");
    assert_eq!(runtime.host().read(&backup).await.unwrap(), b"original");
    assert_eq!(runtime.host().read(&extra).await.unwrap(), b"extra cache");
    assert!(!report.lifecycle.outcomes.iter().any(|row| {
        row.resource.as_deref() == Some("purge")
            && row
                .effects
                .contains(&crate::lifecycle::LifecycleEffect::ReceiptRemoved)
    }));

    // The denied attempt preserves the cache. A new Sys claim now changes
    // the reviewed ownership evidence and must invalidate that approval.
    super::sys::record_sys_file_owner(&runtime, &extra).await;
    let stale = runtime
        .uninstall_apps_approved(
            request.clone(),
            &approval,
            &mut crate::runtime::NullObserver,
            &mut Interaction,
        )
        .await
        .unwrap_err();
    assert!(stale.is::<crate::plan::PlanApprovalError>(), "{stale:#}");
    assert_eq!(runtime.host().read(&destination).await.unwrap(), b"managed");
    assert_eq!(app_manifest(&runtime).await, before);

    // Re-review the changed cache state; the failed receipt still drives backup restoration.
    let approval = review_and_approve_app(&runtime, &request).await;
    let report = uninstall_with_approval(&runtime, request, &approval).await;
    assert_eq!(report.lifecycle.summary().failed, 0);
    assert_file_bytes!(runtime.host(), &destination, b"original");
    assert!(runtime.host().read(&backup).await.is_err());
    assert!(runtime.host().read(&manifest_path).await.is_err());
    assert!(report.lifecycle.outcomes.iter().any(|row| {
        row.resource.as_deref() == Some("purge")
            && row
                .effects
                .contains(&crate::lifecycle::LifecycleEffect::ReceiptRemoved)
    }));
}

#[tokio::test]
async fn waiting_app_install_revalidates_approval_before_preparation_effects() {
    let runtime = runtime(static_copy_app_snapshot(b"managed"));
    let request = app_request(LifecycleOperation::Install, Some("demo"));
    let plan = runtime.plan_apps(request.clone()).await.unwrap();
    let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
    let lock_path = runtime.context().shine_dir.join("app-lifecycle.lock");
    let guard = runtime
        .host()
        .acquire_operation_lock(&lock_path)
        .await
        .unwrap();
    let since = runtime.host().operations().len();
    let mut observer = crate::runtime::NullObserver;
    let mut interaction = Interaction;
    let pending =
        runtime.install_apps_approved(request, &approval, &mut observer, &mut interaction);
    tokio::pin!(pending);
    assert!(poll_once(pending.as_mut()).await.is_pending());
    // The in-memory host records acquisition only after the holder releases the lock.
    assert!(runtime.host().operations()[since..].is_empty());
    let destination = runtime.context().home_dir.join(".config/demo/config.toml");
    runtime
        .host()
        .put_file(&destination, b"concurrent-user-file".to_vec());
    drop(guard);
    let error = pending.await.unwrap_err();
    assert!(error.is::<crate::plan::PlanApprovalError>(), "{error:#}");
    assert_only_reads_and_locks(&runtime.host().operations()[since..]);
    assert_file_bytes!(runtime.host(), &destination, b"concurrent-user-file");
    assert!(
        runtime
            .host()
            .read(&crate::install::backup_path(&destination))
            .await
            .is_err()
    );
    assert!(
        runtime
            .host()
            .read(&runtime.context().shine_dir.join("app-manifest.toml"))
            .await
            .is_err()
    );
    assert_no_app_journal(&runtime).await;
    // Rejection releases the outer lifecycle guard as well as preserving resources.
    let next = runtime.host().acquire_operation_lock(&lock_path);
    tokio::pin!(next);
    assert!(matches!(
        poll_once(next.as_mut()).await,
        std::task::Poll::Ready(Ok(_))
    ));
}

#[tokio::test]
async fn app_upgrade_ignores_permissions_from_uninstalled_presets() {
    let snapshot = PresetSnapshot::builder(PresetSourceKind::Embedded)
            .file(
                "app/demo/shine.toml",
                b"dest = '~/.config/demo'\n[permissions]\nschema_version = 1\n[[files]]\nsource = 'config.toml'\n".to_vec(),
            )
            .file("app/demo/config.toml", b"managed".to_vec())
            .file(
                "app/admin/shine.toml",
                b"dest = '/etc/admin'\n[permissions]\nschema_version = 1\nadministrator = true\n[[files]]\nsource = 'config.toml'\nrequires_admin = true\n".to_vec(),
            )
            .file("app/admin/config.toml", b"managed".to_vec())
            .file(
                "app/legacy/shine.toml",
                b"dest = '~/.config/legacy'\n[[files]]\nsource = 'config.toml'\n".to_vec(),
            )
            .file("app/legacy/config.toml", b"managed".to_vec())
            .build();
    let runtime = runtime(snapshot);
    seed_static_copy_app(&runtime, b"managed", None).await;

    let plan = runtime
        .plan_apps(app_request(LifecycleOperation::Upgrade, None))
        .await
        .unwrap();

    assert!(plan.is_ready());
    assert!(
        !plan
            .permissions
            .required
            .contains(&PermissionV1::Administrator)
    );
    assert!(plan.permissions.uncomputable_codes.is_empty());
    assert!(
        plan.steps
            .iter()
            .all(|step| step.target != "app/admin" && step.target != "app/legacy")
    );
}

#[tokio::test]
async fn app_upgrade_uses_the_latest_legacy_receipt_after_a_relocation() {
    let runtime = runtime(static_copy_app_snapshot(b"managed"));
    let source = "app/demo/config.toml".to_string();
    let old_destination = runtime.context().home_dir.join(".legacy/demo/config.toml");
    let destination = runtime.context().home_dir.join(".config/demo/config.toml");
    runtime.host().put_file(&destination, b"managed".to_vec());
    let legacy_manifest = AppManifest {
        schema_version: 0,
        entries: vec![
            AppEntry {
                source: source.clone(),
                destination: old_destination,
                backup: None,
                content_hash: crate::install::hash_content(b"managed"),
                install_strategy: crate::install::AppInstallStrategy::Copy,
                uses_env: false,
                requires_admin: false,
            },
            AppEntry {
                source,
                destination,
                backup: None,
                content_hash: crate::install::hash_content(b"managed"),
                install_strategy: crate::install::AppInstallStrategy::Copy,
                uses_env: false,
                requires_admin: false,
            },
        ],
    };
    runtime.host().put_file(
        runtime.context().shine_dir.join("app-manifest.toml"),
        toml::to_string(&legacy_manifest).unwrap().into_bytes(),
    );

    let plan = runtime
        .plan_apps(app_request(LifecycleOperation::Upgrade, Some("demo")))
        .await
        .unwrap();

    assert!(plan.is_ready());
    assert!(!plan.steps.iter().any(|step| {
        step.action == PlanActionV1::Blocked
            && step
                .diagnostic_codes
                .contains(&"app_destination_occupied".to_string())
    }));
}

#[tokio::test]
async fn approved_app_install_rejects_changed_state_before_mutation() {
    let snapshot = static_copy_app_snapshot(b"desired");
    let runtime = runtime(snapshot);
    let request = app_request(LifecycleOperation::Install, Some("demo"));
    let approval = review_and_approve_app(&runtime, &request).await;
    runtime.host().put_file(
        runtime.context().home_dir.join(".config/demo/config.toml"),
        b"foreign".to_vec(),
    );

    let error = install_app_approved(&runtime, request, &approval)
        .await
        .unwrap_err();
    assert!(error.to_string().contains("Plan"));
    assert!(
        !runtime.host().operations().iter().any(|operation| matches!(
            operation,
            crate::runtime::HostOperation::Write(_)
                | crate::runtime::HostOperation::Remove(_)
                | crate::runtime::HostOperation::Run { .. }
        ))
    );
}

#[tokio::test]
async fn approved_app_install_journals_create_and_commits_only_after_receipt_write() {
    let snapshot = static_copy_app_snapshot(b"secret-managed-bytes");
    let runtime = runtime(snapshot);
    let request = app_request(LifecycleOperation::Install, Some("demo"));
    let plan = runtime.plan_apps(request.clone()).await.unwrap();
    let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
    let actions = runtime
        .approved_app_file_action_irs(&request, &plan, &approval)
        .await
        .unwrap();
    assert_eq!(actions.len(), 1);
    let encoded = toml::to_string(&actions[0]).unwrap();
    assert!(encoded.contains(&crate::install::hash_content(b"secret-managed-bytes").to_string()));
    assert!(!encoded.contains("secret-managed-bytes"));

    install_app_approved(&runtime, request, &approval)
        .await
        .unwrap();

    let destination = runtime.context().home_dir.join(".config/demo/config.toml");
    let journal = runtime
        .context()
        .shine_dir
        .join(crate::runtime::APP_OPERATION_JOURNAL_FILE);
    let manifest_path = runtime.context().shine_dir.join("app-manifest.toml");
    let manifest = app_manifest(&runtime).await;
    assert_eq!(
        manifest
            .find_by_source("app/demo/config.toml")
            .map(|entry| entry.content_hash),
        Some(crate::install::hash_content(b"secret-managed-bytes"))
    );
    assert!(runtime.host().read(&journal).await.is_err());

    let operations = runtime.host().operations();
    let journal_writes = operations
        .iter()
        .enumerate()
        .filter_map(|(index, operation)| {
            matches!(operation, crate::runtime::HostOperation::Write(path) if path == &journal)
                .then_some(index)
        })
        .collect::<Vec<_>>();
    let destination_write = operations
            .iter()
            .position(|operation| matches!(operation, crate::runtime::HostOperation::Write(path) if path == &destination))
            .unwrap();
    let receipt_write = operations
            .iter()
            .position(|operation| matches!(operation, crate::runtime::HostOperation::Write(path) if path == &manifest_path))
            .unwrap();
    let journal_commit = operations
            .iter()
            .position(|operation| matches!(operation, crate::runtime::HostOperation::Remove(path) if path == &journal))
            .unwrap();
    assert_eq!(journal_writes.len(), 2);
    assert!(journal_writes[0] < destination_write);
    assert!(destination_write < journal_writes[1]);
    assert!(journal_writes[1] < receipt_write);
    assert!(receipt_write < journal_commit);
}

#[tokio::test]
async fn approved_json_merge_install_and_uninstall_use_key_owned_actions() {
    let snapshot = PresetSnapshot::builder(PresetSourceKind::Embedded)
            .file(
                "app/demo/shine.toml",
                b"dest = '~/.config/demo'\n[permissions]\nschema_version = 1\n[[files]]\nsource = 'settings.json'\ninstall_mode = 'json-merge'\nmanaged_keys = ['proxy', 'containersProxy']\n".to_vec(),
            )
            .file(
                "app/demo/settings.json",
                br#"{"proxy":"managed","containersProxy":"managed"}"#.to_vec(),
            )
            .build();
    let runtime = runtime(snapshot);
    let destination = runtime
        .context()
        .home_dir
        .join(".config/demo/settings.json");
    let rollback = crate::action::managed_file_rollback_path(&destination);
    runtime
        .host()
        .put_file(&destination, br#"{"theme":"dark"}"#.to_vec());
    let install_request = app_request(LifecycleOperation::Install, Some("demo"));
    let install_plan = runtime.plan_apps(install_request.clone()).await.unwrap();
    let install_approval = PlanApprovalV1::for_reviewed_plan(&install_plan).unwrap();
    let kind =
        single_approved_action(&runtime, &install_request, &install_plan, &install_approval).await;
    assert!(matches!(kind, ActionKindV1::MergeManagedJson { .. }));
    install_app_approved(&runtime, install_request, &install_approval)
        .await
        .unwrap();
    let installed = runtime.host().read(&destination).await.unwrap();
    let installed: serde_json::Value = serde_json::from_slice(&installed).unwrap();
    assert_eq!(installed["theme"], "dark");
    assert_eq!(installed["proxy"], "managed");
    assert!(runtime.host().read(&rollback).await.is_err());

    let uninstall_request = app_request(LifecycleOperation::Uninstall, Some("demo"));
    let uninstall_plan = runtime.plan_apps(uninstall_request.clone()).await.unwrap();
    assert_file_permissions(&runtime, &uninstall_plan, &[(Write, &destination)]);
    let uninstall_approval = PlanApprovalV1::for_reviewed_plan(&uninstall_plan).unwrap();
    let kind = single_approved_action(
        &runtime,
        &uninstall_request,
        &uninstall_plan,
        &uninstall_approval,
    )
    .await;
    assert!(matches!(kind, ActionKindV1::RemoveManagedJson { .. }));
    uninstall_with_approval(&runtime, uninstall_request, &uninstall_approval).await;
    let remaining = runtime.host().read(&destination).await.unwrap();
    let remaining: serde_json::Value = serde_json::from_slice(&remaining).unwrap();
    assert_eq!(remaining, serde_json::json!({"theme": "dark"}));
    assert!(runtime.host().read(&rollback).await.is_err());
}

#[tokio::test]
async fn approved_app_upgrade_journals_key_owned_json_relocation() {
    let snapshot = PresetSnapshot::builder(PresetSourceKind::Embedded)
            .file(
                "app/demo/shine.toml",
                b"dest = '~/.config/demo-next'\n[permissions]\nschema_version = 1\n[[files]]\nsource = 'settings.json'\ninstall_mode = 'json-merge'\nmanaged_keys = ['containersProxy']\n".to_vec(),
            )
            .file(
                "app/demo/settings.json",
                br#"{"containersProxy":"next"}"#.to_vec(),
            )
            .build();
    let runtime = runtime(snapshot);
    let previous = runtime
        .context()
        .home_dir
        .join(".config/demo-old/settings.json");
    let desired = runtime
        .context()
        .home_dir
        .join(".config/demo-next/settings.json");
    let rollback = crate::action::managed_file_rollback_path(&previous);
    runtime.host().put_file(
        &previous,
        br#"{"proxy":"previous","theme":"dark"}"#.to_vec(),
    );
    save_previous_json_receipt(&runtime, &previous).await;
    let request = app_request(LifecycleOperation::Upgrade, Some("demo"));

    let plan = runtime.plan_apps(request.clone()).await.unwrap();
    assert!(plan.is_ready());
    assert!(plan.steps.iter().any(|step| {
        step.action == PlanActionV1::Update
            && step
                .diagnostic_codes
                .contains(&"app_destination_relocated".to_string())
    }));
    let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
    let kind = single_approved_action(&runtime, &request, &plan, &approval).await;
    assert!(matches!(kind, ActionKindV1::RelocateManagedJson { .. }));
    assert_file_permissions(
        &runtime,
        &plan,
        &[
            (Write, &previous),
            (Remove, &previous),
            (Write, &desired),
            (Write, &rollback),
            (Remove, &rollback),
        ],
    );

    upgrade(&runtime, request, &approval).await.unwrap();
    let previous_json: serde_json::Value =
        serde_json::from_slice(&runtime.host().read(&previous).await.unwrap()).unwrap();
    let desired_json: serde_json::Value =
        serde_json::from_slice(&runtime.host().read(&desired).await.unwrap()).unwrap();
    assert_eq!(previous_json, serde_json::json!({"theme": "dark"}));
    assert_eq!(desired_json, serde_json::json!({"containersProxy": "next"}));
    assert!(runtime.host().read(&rollback).await.is_err());
    let manifest = app_manifest(&runtime).await;
    let entry = manifest.find_by_source("app/demo/settings.json").unwrap();
    assert_eq!(entry.destination, desired);
    assert_eq!(
        entry.content_hash,
        crate::runtime::managed_json::managed_json_hash(
            br#"{"containersProxy":"next"}"#,
            &["containersProxy".to_string()],
        )
        .unwrap()
    );
}

#[tokio::test]
async fn denied_app_install_never_leaves_a_fallback_without_its_receipt() {
    // Even a generator fallback must wait for category-wide authorization.
    let fallback = "[[files]]\nsource='plain'\ngenerator={script='gen.sh',when_env='ENABLE',auto=false,env=[{source='ENABLE',sensitivity='plain'}]}\n";
    let protected = "[[files]]\nsource='protected'\nrequires_admin=true\n";
    for files in [[fallback, protected], [protected, fallback]] {
        let metadata = format!(
            "metadata_schema_version=2\ndest='/etc/demo'\n[permissions]\nschema_version=1\nadministrator=true\nfilesystem=[{{access=['execute'],base='preset',path='gen.sh'}}]\nenvironment=[{{name='ENABLE',sensitivity='plain'}}]\n{}",
            files.concat()
        );
        let runtime = runtime(
            PresetSnapshot::builder(PresetSourceKind::Embedded)
                .file("app/demo/shine.toml", metadata.into_bytes())
                .file("app/demo/plain", b"fallback".to_vec())
                .file("app/demo/protected", b"managed".to_vec())
                .file("app/demo/gen.sh", b"# not triggered".to_vec())
                .build(),
        );
        let plain = PathBuf::from("/etc/demo/plain");
        let protected = PathBuf::from("/etc/demo/protected");
        let backup = crate::install::backup_path(&plain);
        runtime.host().put_file(&plain, b"original".to_vec());
        let request = app_request(LifecycleOperation::Install, Some("demo"));
        let approval = review_and_approve_app(&runtime, &request).await;
        let mut observer = crate::runtime::NullObserver;
        let mut denied = AdminReview::default();
        let error = runtime
            .install_apps_approved(request.clone(), &approval, &mut observer, &mut denied)
            .await
            .unwrap_err();
        assert_eq!(denied.calls, 1);
        assert!(
            error
                .to_string()
                .contains("administrator permission was not granted")
        );
        assert_eq!(runtime.host().read(&plain).await.unwrap(), b"original");
        for path in [
            &protected,
            &backup,
            &runtime.context().shine_dir.join("app-manifest.toml"),
        ] {
            assert!(runtime.host().read(path).await.unwrap_err().is_not_found());
        }
        assert_no_app_journal(&runtime).await;
        if files[0] == fallback {
            // The backup must still match the review after generator assessment and admin consent.
            let mut review = AdminReview {
                grant: true,
                edit: Some((runtime.host().clone(), plain.clone())),
                ..Default::default()
            };
            let approval = review_and_approve_app(&runtime, &request).await;
            let err = runtime
                .install_apps_approved(request.clone(), &approval, &mut observer, &mut review)
                .await
                .unwrap_err();
            assert!(
                format!("{err:#}").contains("destination changed"),
                "{err:#}"
            );
            assert_eq!(runtime.host().read(&plain).await.unwrap(), b"later edit");
            assert!(
                runtime
                    .host()
                    .metadata(&backup)
                    .await
                    .unwrap_err()
                    .is_not_found()
            );
            assert_no_app_journal(&runtime).await;
            runtime.host().put_file(&plain, b"original".to_vec());
            // A committed fallback must survive the next transaction's failure.
            let approval = review_and_approve_app(&runtime, &request).await;
            runtime.host().fail_write_after(&protected, 0);
            let err = install_app_approved(&runtime, request.clone(), &approval)
                .await
                .unwrap_err();
            assert!(format!("{err:#}").contains("shine app recover"));
            let committed = app_manifest(&runtime).await;
            assert_eq!(
                committed.find_by_dest(&plain).unwrap().backup.as_ref(),
                Some(&backup)
            );
            super::app_recovery::recover_pending_app(&runtime).await;
            assert_eq!(app_manifest(&runtime).await, committed);
        }
        // The denied run may have reconciled the embedded cache. Review the retry anew.
        let approval = review_and_approve_app(&runtime, &request).await;
        install_app_approved(&runtime, request, &approval)
            .await
            .unwrap();
        assert_eq!(runtime.host().read(&plain).await.unwrap(), b"fallback");
        assert_eq!(runtime.host().read(&protected).await.unwrap(), b"managed");
        assert_eq!(runtime.host().read(&backup).await.unwrap(), b"original");
        assert_eq!(app_manifest(&runtime).await.entries.len(), 2);
        assert_no_app_journal(&runtime).await;
    }
}

#[tokio::test]
async fn privileged_app_install_skips_current_copy() {
    let runtime = runtime(privileged_static_copy_app_snapshot());
    let request = app_request(LifecycleOperation::Install, Some("demo"));
    let mut observer = crate::runtime::NullObserver;
    let (destination, backup) =
        seed_privileged_static_copy_app(&runtime, b"managed", Some(b"original")).await;
    let approval = review_and_approve_app(&runtime, &request).await;
    let report = runtime
        .install_apps_approved(request, &approval, &mut observer, &mut NoAdminInteraction)
        .await
        .unwrap();
    assert_eq!(
        report.files[0].action,
        crate::runtime::AppFileAction::Unchanged
    );
    assert_eq!(report.files[0].backup, backup);
    assert_eq!(runtime.host().read(&destination).await.unwrap(), b"managed");
}

#[tokio::test]
async fn privileged_app_upgrade_skips_current_and_preserved_copies() {
    let runtime = runtime(privileged_static_copy_app_snapshot());
    for content in [b"managed".as_slice(), b"personal"] {
        let (destination, _) = seed_privileged_static_copy_app(&runtime, content, None).await;
        let request = app_request(LifecycleOperation::Upgrade, Some("demo"));
        let approval = review_and_approve_app(&runtime, &request).await;
        let report = upgrade_with(&runtime, request, &approval, &mut NoAdminInteraction)
            .await
            .unwrap();
        assert_eq!(report.skipped, 1);
        assert_eq!(report.user_modified, usize::from(content == b"personal"));
        assert_eq!(runtime.host().read(&destination).await.unwrap(), content);
    }
}

#[tokio::test]
async fn missing_app_file_cannot_silently_change_privilege() {
    let rt = runtime(static_copy_app_snapshot(b"managed"));
    let path = rt.context().home_dir.join(".config/demo/config.toml");
    let mut entry = copy_entry("app/demo/config.toml", &path, b"managed");
    entry.requires_admin = true;
    save_app_receipt(&rt, entry).await;
    for op in [LifecycleOperation::Install, LifecycleOperation::Upgrade] {
        let plan = rt.plan_apps(app_request(op, Some("demo"))).await.unwrap();
        assert!(!plan.is_ready());
        assert_plan_diagnostic(&plan, "app_recreation_privilege_changed");
    }
}

#[tokio::test]
async fn privileged_copy_repair_rechecks_absence_after_lock_wait() {
    let rt = runtime(privileged_static_copy_app_snapshot());
    let host = rt.host();
    let (path, backup) = seed_privileged_static_copy_app(&rt, b"managed", Some(b"original")).await;
    host.remove_file(&path).await.unwrap();
    let receipt = app_manifest(&rt).await;
    let request = app_request(LifecycleOperation::Upgrade, Some("demo"));
    for drift in [true, false] {
        let approval = review_and_approve_app(&rt, &request).await;
        let lock = host.acquire_privileged_operation().await.unwrap();
        let mut pending = std::pin::pin!(upgrade(&rt, request.clone(), &approval));
        assert!(poll_once(pending.as_mut()).await.is_pending());
        if drift {
            let mut newer = receipt.clone();
            newer.entries[0].uses_env = !newer.entries[0].uses_env;
            put_raw_app_manifest(&rt, &newer);
            drop(lock);
            assert!(
                pending
                    .await
                    .unwrap_err()
                    .to_string()
                    .contains("ownership changed")
            );
            assert_eq!(app_manifest(&rt).await, newer);
            assert!(host.metadata(&path).await.unwrap_err().is_not_found());
            put_raw_app_manifest(&rt, &receipt);
        } else {
            host.put_file(&path, b"late".to_vec());
            drop(lock);
            assert_eq!(pending.await.unwrap().failed, 1);
        }
    }
    assert_eq!(host.read(&path).await.unwrap(), b"late");
    host.remove_file(&path).await.unwrap();
    let retry = review_and_approve_app(&rt, &request).await;
    assert_eq!(upgrade(&rt, request, &retry).await.unwrap().failed, 0);
    assert_eq!(host.read(&path).await.unwrap(), b"managed");
    assert_eq!(host.read(&backup.unwrap()).await.unwrap(), b"original");
    assert_eq!(app_manifest(&rt).await, receipt);
    assert_no_app_journal(&rt).await;
}

#[tokio::test]
async fn approved_privileged_app_install_journals_static_copy_creation() {
    let runtime = runtime(privileged_static_copy_app_snapshot());
    let request = app_request(LifecycleOperation::Install, Some("demo"));
    let plan = runtime.plan_apps(request.clone()).await.unwrap();
    assert!(
        plan.permissions
            .required
            .contains(&PermissionV1::Administrator)
    );
    let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
    let kind = single_approved_action(&runtime, &request, &plan, &approval).await;
    assert!(matches!(
        kind,
        ActionKindV1::CreateManagedFile {
            requires_admin: true,
            ..
        }
    ));

    // Stall ordinary file execution after the shared preparation has returned.
    let privileged_guard = runtime.host().acquire_privileged_operation().await.unwrap();
    let mut observer = crate::runtime::NullObserver;
    let mut interaction = Interaction;
    let install =
        runtime.install_apps_approved(request, &approval, &mut observer, &mut interaction);
    tokio::pin!(install);
    assert!(poll_once(install.as_mut()).await.is_pending());
    let competing_app = runtime.acquire_app_lifecycle_operation();
    assert!(poll_once(std::pin::pin!(competing_app)).await.is_pending());
    drop(privileged_guard);
    install.await.unwrap();
    let destination = PathBuf::from("/etc/demo/config.toml");
    assert_eq!(runtime.host().read(&destination).await.unwrap(), b"managed");
    assert!(
        runtime
            .host()
            .operations()
            .contains(&HostOperation::WritePrivileged(destination))
    );
}

#[tokio::test]
async fn approved_privileged_app_install_journals_backup_aware_creation() {
    let runtime = runtime(privileged_static_copy_app_snapshot());
    let destination = PathBuf::from("/etc/demo/config.toml");
    let backup = crate::install::backup_path(&destination);
    runtime
        .host()
        .put_file(&destination, b"user-original".to_vec());
    let request = app_request(LifecycleOperation::Install, Some("demo"));
    let plan = runtime.plan_apps(request.clone()).await.unwrap();
    let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
    let kind = single_approved_action(&runtime, &request, &plan, &approval).await;
    assert!(matches!(
        kind,
        ActionKindV1::CreateManagedFileWithBackup {
            requires_admin: true,
            ..
        }
    ));

    install_app_approved(&runtime, request, &approval)
        .await
        .unwrap();
    assert_eq!(runtime.host().read(&destination).await.unwrap(), b"managed");
    assert_file_bytes!(runtime.host(), &backup, b"user-original");
    assert!(
        runtime
            .host()
            .operations()
            .contains(&HostOperation::MovePrivileged {
                from: destination,
                to: backup,
            })
    );
}

#[tokio::test]
async fn approved_app_copy_rejects_a_link_substituted_after_review() {
    let runtime = runtime(static_copy_app_snapshot(b"new"));
    let (destination, backup) = seed_static_copy_app(&runtime, b"managed", Some(b"original")).await;
    let receipt = runtime.context().shine_dir.join("app-manifest.toml");
    let before = runtime.host().read(&receipt).await.unwrap();
    let request = app_request(LifecycleOperation::Upgrade, Some("demo"));
    let plan = runtime.plan_apps(request.clone()).await.unwrap();
    let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();

    let other = runtime.context().home_dir.join("other");
    runtime.host().rename(&destination, &other).await.unwrap();
    runtime.host().symlink(&other, &destination).await.unwrap();
    // Even after the last plan validation, action construction must not fall back to a copy.
    assert!(
        runtime
            .approved_app_file_action_irs(&request, &plan, &approval)
            .await
            .is_err()
    );
    assert!(upgrade(&runtime, request, &approval).await.is_err());
    assert_eq!(runtime.host().read_link(&destination).await.unwrap(), other);
    assert_eq!(runtime.host().read(&other).await.unwrap(), b"managed");
    assert_eq!(
        runtime.host().read(&backup.unwrap()).await.unwrap(),
        b"original"
    );
    assert_eq!(runtime.host().read(&receipt).await.unwrap(), before);
    assert_no_app_journal(&runtime).await;
}

#[tokio::test]
async fn approved_app_upgrade_journals_static_in_place_managed_update() {
    let snapshot = static_copy_app_snapshot(b"next-managed");
    let runtime = runtime(snapshot);
    let destination = runtime.context().home_dir.join(".config/demo/config.toml");
    let rollback = crate::action::managed_file_rollback_path(&destination);
    runtime
        .host()
        .put_file(&destination, b"previous-managed".to_vec());
    runtime
        .host()
        .set_mode(&destination, 0o100600)
        .await
        .unwrap();
    put_copy_receipt(&runtime, &destination, b"previous-managed", None);
    let request = app_request(LifecycleOperation::Upgrade, Some("demo"));
    let plan = runtime.plan_apps(request.clone()).await.unwrap();
    let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
    let kind = single_approved_action(&runtime, &request, &plan, &approval).await;
    assert!(matches!(kind, ActionKindV1::UpdateManagedFile { .. }));
    assert_file_permissions(&runtime, &plan, &[(Write, &rollback), (Remove, &rollback)]);

    let report = upgrade(&runtime, request, &approval).await.unwrap();
    assert_eq!(report.updated_categories, vec!["demo"]);
    assert_file_bytes!(runtime.host(), &destination, b"next-managed");
    assert_eq!(
        runtime
            .host()
            .metadata(&destination)
            .await
            .unwrap()
            .unix_mode,
        Some(0o100600)
    );
    assert!(runtime.host().read(&rollback).await.is_err());
    assert_no_app_journal(&runtime).await;
    let manifest = app_manifest(&runtime).await;
    assert_eq!(
        manifest
            .find_by_source("app/demo/config.toml")
            .map(|entry| entry.content_hash),
        Some(crate::install::hash_content(b"next-managed"))
    );
}

#[tokio::test]
async fn approved_app_upgrade_converges_legacy_duplicate_relocation_receipts() {
    let snapshot = PresetSnapshot::builder(PresetSourceKind::Embedded)
            .file(
                "app/demo/shine.toml",
                b"dest = '~/.shine/demo'\n[permissions]\nschema_version = 1\n[[files]]\nsource = 'sub//config.toml'\ntarget = 'config.toml'\n".to_vec(),
            )
            .file("app/demo/sub/config.toml", b"next-managed".to_vec())
            .build();
    let runtime = runtime(snapshot);
    let previous_destination = runtime.context().home_dir.join(".config/demo/config.toml");
    let destination = runtime.context().shine_dir.join("demo/config.toml");
    for path in [&previous_destination, &destination] {
        runtime.host().put_file(path, b"previous-managed".to_vec());
    }
    let manifest = AppManifest {
        schema_version: APP_MANIFEST_SCHEMA_VERSION,
        entries: vec![
            copy_entry(
                "app/demo/sub/config.toml",
                &previous_destination,
                b"previous-managed",
            ),
            copy_entry(
                "app/demo/sub/./config.toml",
                &destination,
                b"previous-managed",
            ),
        ],
    };
    put_raw_app_manifest(&runtime, &manifest);
    let request = AppPlanRequest {
        prune_stale: true,
        ..app_request(LifecycleOperation::Upgrade, Some("demo"))
    };
    let plan = runtime.plan_apps(request.clone()).await.unwrap();
    assert!(plan.is_ready());
    let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();

    assert!(matches!(
        single_approved_action(&runtime, &request, &plan, &approval).await,
        ActionKindV1::UpdateManagedFile { .. }
    ));
    let report = upgrade(&runtime, request, &approval).await.unwrap();

    assert_eq!(report.updated_categories, vec!["demo"]);
    assert_file_bytes!(runtime.host(), &destination, b"next-managed");
    assert_file_bytes!(runtime.host(), &previous_destination, b"previous-managed");
    let manifest = app_manifest(&runtime).await;
    assert_eq!(manifest.entries.len(), 1);
    let current = &manifest.entries[0];
    assert_eq!(current.source, "app/demo/sub/config.toml");
    assert_eq!(current.destination, destination);
    assert_no_app_journal(&runtime).await;
    assert_eq!(
        current.content_hash,
        crate::install::hash_content(b"next-managed")
    );
}

#[tokio::test]
async fn global_upgrade_renders_only_reviewed_static_files() {
    let runtime = runtime(
        PresetSnapshot::builder(PresetSourceKind::Embedded)
            .file(
                "app/demo/shine.toml",
                b"dest='~/demo'\n[[files]]\nsource='config'\n".to_vec(),
            )
            .file("app/demo/config", b"new".to_vec())
            .file(
                "app/other/shine.toml",
                b"dest='~/other'\n[[files]]\nsource='template'\ntransforms=['template']\n".to_vec(),
            )
            .file("app/other/template", b"@@UNCONFIGURED@@".to_vec())
            .file(
                "app/legacy/config",
                b"# shine-dest: relative/path\n".to_vec(),
            )
            .build(),
    );
    let dest = runtime.context().home_dir.join("demo/config");
    seed_app_copies(&runtime, &[("app/demo/config", &dest, b"old")]).await;
    let req = app_request(LifecycleOperation::Upgrade, None);
    let approval = review_and_approve_app(&runtime, &req).await;
    let report = upgrade(&runtime, req, &approval).await.unwrap();
    assert_eq!(report.updated_categories, ["demo"]);
    assert_eq!(runtime.host().read(&dest).await.unwrap(), b"new");
    assert!(
        runtime
            .host()
            .metadata(&runtime.context().home_dir.join("other/template"))
            .await
            .is_err()
    );
}

#[tokio::test]
async fn stale_prune_removes_only_the_latest_legacy_relocation() {
    let runtime = runtime(
        PresetSnapshot::builder(PresetSourceKind::Embedded)
            .file(
                "app/demo/shine.toml",
                b"dest='~/demo'\n[[files]]\nsource='keep'\n".to_vec(),
            )
            .file("app/demo/keep", b"keep".to_vec())
            .build(),
    );
    let dest = runtime.context().home_dir.join("demo");
    let historical = dest.join("previous");
    let latest = dest.join("latest");
    let manifest = seed_app_copies(
        &runtime,
        &[
            ("app/demo/sub/./old", &historical, b"historical"),
            ("app/demo/sub/old", &latest, b"latest"),
            ("app/demo/keep", &dest.join("keep"), b"keep"),
        ],
    )
    .await;
    let req = AppPlanRequest {
        prune_stale: true,
        ..app_request(LifecycleOperation::Upgrade, Some("demo"))
    };
    // A new resource targeting the historical path must not rely on the
    // latest receipt's prune to make that different path available.
    let conflict = dest.join("keep");
    let mut overlap = manifest.clone();
    overlap.entries.pop();
    overlap.entries[0].destination = conflict.clone();
    runtime.host().put_file(&conflict, b"historical".to_vec());
    overlap
        .save(runtime.host(), &runtime.context().shine_dir)
        .await
        .unwrap();
    let blocked = runtime.plan_apps(req.clone()).await.unwrap();
    assert!(!blocked.is_ready());
    assert_plan_diagnostic(&blocked, "app_destination_occupied");
    manifest
        .save(runtime.host(), &runtime.context().shine_dir)
        .await
        .unwrap();
    runtime.host().put_file(&conflict, b"keep".to_vec());
    let plan = runtime.plan_apps(req.clone()).await.unwrap();
    assert_eq!(
        plan.steps
            .iter()
            .filter(|s| s.kind == Some(PlanStepKindV1::AppStalePrune))
            .count(),
        1
    );
    let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
    assert!(
        matches!(single_approved_action(&runtime, &req, &plan, &approval).await, ActionKindV1::RemoveManagedFile { destination, .. } if destination == latest)
    );
    upgrade(&runtime, req.clone(), &approval).await.unwrap();
    assert_file_bytes!(runtime.host(), &historical, b"historical");
    assert!(runtime.host().read(&latest).await.is_err());
    assert_eq!(app_manifest(&runtime).await.entries.len(), 1);
    assert_no_app_journal(&runtime).await;
    assert!(
        !runtime
            .plan_apps(req)
            .await
            .unwrap()
            .steps
            .iter()
            .any(|s| s.kind == Some(PlanStepKindV1::AppStalePrune))
    );
}

#[tokio::test]
async fn approved_app_upgrade_journals_static_copy_relocation() {
    let (runtime, previous, desired) = static_relocation_fixture();
    let rollback = crate::action::managed_file_rollback_path(&previous);
    runtime
        .host()
        .put_file(&previous, b"previous-managed".to_vec());
    save_previous_copy_receipt(&runtime, &previous, None, false).await;
    let request = app_request(LifecycleOperation::Upgrade, Some("demo"));

    let plan = runtime.plan_apps(request.clone()).await.unwrap();
    assert!(plan.is_ready());
    assert!(plan.steps.iter().any(|step| {
        step.action == PlanActionV1::Update
            && step
                .diagnostic_codes
                .contains(&"app_destination_relocated".to_string())
    }));
    let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
    let kind = single_approved_action(&runtime, &request, &plan, &approval).await;
    assert!(matches!(kind, ActionKindV1::RelocateManagedFile { .. }));
    assert_file_permissions(
        &runtime,
        &plan,
        &[
            (Remove, &previous),
            (Write, &desired),
            (Write, &rollback),
            (Remove, &rollback),
        ],
    );

    upgrade(&runtime, request, &approval).await.unwrap();
    assert!(runtime.host().read(&previous).await.is_err());
    assert_file_bytes!(runtime.host(), &desired, b"next-managed");
    assert!(runtime.host().read(&rollback).await.is_err());
    let manifest = app_manifest(&runtime).await;
    let entry = manifest.find_by_source("app/demo/config.toml").unwrap();
    assert_eq!(entry.destination, desired);
    assert!(entry.backup.is_none());
}

#[tokio::test]
async fn app_relocation_uses_previous_receipt_administrator_identity() {
    let (runtime, _, desired) = static_relocation_fixture();
    let previous = PathBuf::from("/etc/demo-old/config.toml");
    let rollback = crate::action::managed_file_rollback_path(&previous);
    runtime
        .host()
        .put_file(&previous, b"previous-managed".to_vec());
    save_previous_copy_receipt(&runtime, &previous, None, true).await;
    let request = app_request(LifecycleOperation::Upgrade, Some("demo"));
    let plan = runtime.plan_apps(request.clone()).await.unwrap();
    assert!(
        plan.permissions
            .required
            .contains(&PermissionV1::Administrator)
    );
    let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
    upgrade(&runtime, request, &approval).await.unwrap();
    assert!(runtime.host().read(&previous).await.is_err());
    assert_file_bytes!(runtime.host(), &desired, b"next-managed");
    assert!(runtime.host().read(&rollback).await.is_err());
    assert!(
        runtime
            .host()
            .operations()
            .contains(&HostOperation::MovePrivileged {
                from: previous,
                to: rollback,
            })
    );
}

#[tokio::test]
async fn generated_relocation_binds_backup_changes_before_any_execution() {
    for change_mode_only in [false, true] {
        let (runtime, request, previous, desired, backup) =
            generated_relocation_fixture(false).await;
        let plan = runtime.plan_apps(request.clone()).await.unwrap();
        let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
        assert_file_permissions(
            &runtime,
            &plan,
            &[
                (Write, &desired),
                (Remove, &desired),
                (Remove, &previous),
                (Write, &previous),
                (Remove, &backup),
            ],
        );
        assert!(
            plan.steps
                .iter()
                .any(|step| step.action == PlanActionV1::Remove
                    && step.resource.as_deref() == Some("relocation-source:config.toml"))
        );
        assert!(plan.steps.iter().any(|step| {
            step.diagnostic_codes
                .iter()
                .any(|code| code == "app_generated_relocation_backup_restored")
        }));
        let operations = runtime.host().operations().len();
        if change_mode_only {
            runtime
                .host()
                .put_file_with_mode(&backup, b"user-original".to_vec(), 0o600);
        } else {
            runtime.host().put_file(&backup, b"changed-backup".to_vec());
        }
        let changed = runtime.plan_apps(request.clone()).await.unwrap();
        assert_ne!(plan.fingerprint().unwrap(), changed.fingerprint().unwrap());
        assert!(upgrade(&runtime, request, &approval).await.is_err());
        assert!(runtime.host().operations()[operations..].iter().all(
            |operation| match operation {
                HostOperation::Read(_) => true,
                HostOperation::AcquireOperationLock(path) => {
                    path == &runtime.context().shine_dir.join("app-lifecycle.lock")
                }
                _ => false,
            }
        ));
        assert_eq!(runtime.host().read(&previous).await.unwrap(), b"managed");
        assert!(runtime.host().read(&desired).await.is_err());
    }
}

#[tokio::test]
async fn denied_app_upgrade_preserves_the_original_installation() {
    let (runtime, _, desired) = static_relocation_fixture();
    let (previous, backup) =
        seed_privileged_static_copy_app(&runtime, b"managed", Some(b"user-original")).await;
    let request = app_request(LifecycleOperation::Upgrade, Some("demo"));
    let manifest = app_manifest(&runtime).await;
    let approval = review_and_approve_app(&runtime, &request).await;
    let mut denied = AdminReview::default();
    let since = runtime.host().operations().len();
    let error = upgrade_with(&runtime, request, &approval, &mut denied)
        .await
        .unwrap_err();
    assert_eq!(denied.calls, 1);
    assert!(
        error.is::<crate::runtime::AdminAuthorizationDenied>(),
        "{error:#}"
    );
    // Only the reviewed embedded cache can be populated before the prompt.
    let cache = ["app/demo/config.toml", "app/demo/shine.toml"]
        .map(|name| runtime.context().presets_dir.join(name));
    let lock = runtime.context().shine_dir.join("app-lifecycle.lock");
    for op in &runtime.host().operations()[since..] {
        match op {
            HostOperation::Read(_) => {}
            HostOperation::AcquireOperationLock(path) if path == &lock => {}
            HostOperation::Write(path) if cache.contains(path) => {}
            _ => panic!("unexpected operation on refusal: {op:?}"),
        }
    }
    assert_eq!(runtime.host().read(&previous).await.unwrap(), b"managed");
    assert_eq!(
        runtime.host().read(&backup.unwrap()).await.unwrap(),
        b"user-original"
    );
    let missing = runtime.host().read(&desired).await.unwrap_err();
    assert!(missing.is_not_found(), "{missing:?}");
    assert_eq!(app_manifest(&runtime).await, manifest);
    assert_no_app_journal(&runtime).await;
}

#[tokio::test]
async fn generated_relocation_restores_backup_and_checks_old_admin_identity() {
    for requires_admin in [false, true] {
        let (runtime, request, previous, desired, backup) =
            generated_relocation_fixture(requires_admin).await;
        let plan = runtime.plan_apps(request.clone()).await.unwrap();
        assert_eq!(
            plan.permissions
                .required
                .contains(&PermissionV1::Administrator),
            requires_admin
        );
        let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
        runtime.host().queue_successful_output(b"generated");
        let mut interaction = AdminReview {
            grant: true,
            ..Default::default()
        };
        let report = upgrade_with(&runtime, request, &approval, &mut interaction)
            .await
            .unwrap();
        assert_eq!(interaction.calls, usize::from(requires_admin));
        assert_eq!(report.failed, 0);
        assert_eq!(runtime.host().read(&desired).await.unwrap(), b"generated");
        assert_file_bytes!(runtime.host(), &previous, b"user-original");
        assert!(runtime.host().read(&backup).await.is_err());
        let manifest = app_manifest(&runtime).await;
        let entry = manifest.find_by_source("app/demo/config.toml").unwrap();
        assert_eq!(entry.destination, desired);
        assert!(entry.backup.is_none());
    }
}

#[tokio::test]
async fn generated_relocation_preserves_incomplete_backup_state() {
    for missing_source in [false, true] {
        let (runtime, request, previous, _, backup) = generated_relocation_fixture(false).await;
        runtime
            .host()
            .remove_file(if missing_source { &previous } else { &backup })
            .await
            .unwrap();
        let plan = runtime.plan_apps(request).await.unwrap();
        assert!(!plan.is_ready());
        let expected = if missing_source {
            "app_relocation_backup_source_missing"
        } else {
            "app_relocation_backup_unsupported"
        };
        assert!(
            plan.steps
                .iter()
                .any(|step| step.action == PlanActionV1::Blocked
                    && step.diagnostic_codes.iter().any(|code| code == expected))
        );
        assert!(
            !runtime
                .host()
                .operations()
                .iter()
                .any(|op| matches!(op, HostOperation::Run { .. }))
        );
    }
}

#[tokio::test]
async fn app_relocation_rejects_destination_created_after_review() {
    let (runtime, previous, desired) = static_relocation_fixture();
    runtime
        .host()
        .put_file(&previous, b"previous-managed".to_vec());
    save_previous_copy_receipt(&runtime, &previous, None, false).await;
    let request = app_request(LifecycleOperation::Upgrade, Some("demo"));
    let approval = review_and_approve_app(&runtime, &request).await;
    runtime
        .host()
        .put_file(&desired, b"late-user-file".to_vec());

    let error = upgrade(&runtime, request, &approval).await.unwrap_err();
    assert!(error.to_string().contains("Plan"));
    assert_file_bytes!(runtime.host(), &previous, b"previous-managed");
    assert_file_bytes!(runtime.host(), &desired, b"late-user-file");
    assert_no_app_journal(&runtime).await;
}

#[tokio::test]
async fn waiting_app_upgrade_preserves_receipt_and_rollback_paths_if_inputs_change() {
    let inputs = crate::runtime::tests::ChangingInputs::default();
    let runtime = runtime(static_copy_app_snapshot(b"new"))
        .with_configuration_check(Box::new(inputs.clone()));
    let (destination, backup) = seed_static_copy_app(&runtime, b"managed", Some(b"original")).await;
    runtime
        .host()
        .set_mode(&destination, 0o100600)
        .await
        .unwrap();
    let receipt = runtime.context().shine_dir.join("app-manifest.toml");
    let before = runtime.host().read(&receipt).await.unwrap();
    let request = app_request(LifecycleOperation::Upgrade, Some("demo"));
    let approval = review_and_approve_app(&runtime, &request).await;
    let guard = runtime.host().acquire_privileged_operation().await.unwrap();
    let pending = upgrade(&runtime, request, &approval);
    tokio::pin!(pending);
    assert!(poll_once(pending.as_mut()).await.is_pending());
    inputs.invalidate();
    drop(guard);
    assert!(
        pending
            .await
            .unwrap_err()
            .to_string()
            .contains("stale test inputs")
    );
    assert_eq!(runtime.host().read(&destination).await.unwrap(), b"managed");
    assert_eq!(
        runtime.host().read(&backup.unwrap()).await.unwrap(),
        b"original"
    );
    assert_eq!(runtime.host().read(&receipt).await.unwrap(), before);
    assert!(
        runtime
            .host()
            .metadata(&crate::action::managed_file_rollback_path(&destination))
            .await
            .is_err()
    );
    assert_no_app_journal(&runtime).await;
}

#[tokio::test]
async fn approved_privileged_app_upgrade_journals_static_copy_update() {
    let snapshot = PresetSnapshot::builder(PresetSourceKind::Embedded)
            .file(
                "app/demo/shine.toml",
                b"dest = '/etc/demo'\n[permissions]\nschema_version = 1\nadministrator = true\n[[files]]\nsource = 'config.toml'\nrequires_admin = true\n".to_vec(),
            )
            .file("app/demo/config.toml", b"next-managed".to_vec())
            .build();
    let runtime = runtime(snapshot);
    let (destination, _) = seed_privileged_static_copy_app(&runtime, b"managed", None).await;
    runtime
        .host()
        .set_mode(&destination, 0o100600)
        .await
        .unwrap();
    let rollback = crate::action::managed_file_rollback_path(&destination);
    let request = app_request(LifecycleOperation::Upgrade, Some("demo"));
    let plan = runtime.plan_apps(request.clone()).await.unwrap();
    let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
    let kind = single_approved_action(&runtime, &request, &plan, &approval).await;
    assert!(matches!(
        kind,
        ActionKindV1::UpdateManagedFile {
            requires_admin: true,
            ..
        }
    ));

    upgrade(&runtime, request, &approval).await.unwrap();
    assert_file_bytes!(runtime.host(), &destination, b"next-managed");
    assert!(runtime.host().read(&rollback).await.is_err());
    runtime
        .host()
        .assert_privileged_update(destination, rollback)
        .await;
}

#[tokio::test]
async fn approved_app_install_journals_an_existing_static_managed_update() {
    let snapshot = static_copy_app_snapshot(b"next-managed");
    let runtime = runtime(snapshot);
    let destination = runtime.context().home_dir.join(".config/demo/config.toml");
    let rollback = crate::action::managed_file_rollback_path(&destination);
    runtime
        .host()
        .put_file(&destination, b"previous-managed".to_vec());
    put_copy_receipt(&runtime, &destination, b"previous-managed", None);
    let request = app_request(LifecycleOperation::Install, Some("demo"));
    let approval = review_and_approve_app(&runtime, &request).await;
    let report = install_app_approved(&runtime, request, &approval)
        .await
        .unwrap();
    assert!(report.lifecycle.summary().changed > 0);
    assert_file_bytes!(runtime.host(), &destination, b"next-managed");
    assert!(runtime.host().read(&rollback).await.is_err());
    assert_no_app_journal(&runtime).await;
}

#[tokio::test]
async fn approved_app_install_journals_backup_creation_and_commits_both_paths() {
    let (runtime, destination, backup) = app_backup_fixture();
    let request = app_request(LifecycleOperation::Install, Some("demo"));
    let plan = runtime.plan_apps(request.clone()).await.unwrap();
    assert!(plan.is_ready());
    for permission in [
        PermissionV1::Filesystem {
            access: FilesystemAccessV1::Remove,
            path: "home:.config/demo/config.toml".to_string(),
        },
        PermissionV1::Filesystem {
            access: FilesystemAccessV1::Write,
            path: "home:.config/demo/config.toml.shine.bak".to_string(),
        },
    ] {
        assert!(plan.permissions.required.contains(&permission));
    }
    let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
    let kind = single_approved_action(&runtime, &request, &plan, &approval).await;
    assert!(matches!(
        kind,
        ActionKindV1::CreateManagedFileWithBackup { .. }
    ));

    install_app_approved(&runtime, request, &approval)
        .await
        .unwrap();

    let manifest = app_manifest(&runtime).await;
    let entry = manifest
        .find_by_source("app/demo/config.toml")
        .expect("backup-aware receipt");
    assert_eq!(entry.backup.as_ref(), Some(&backup));
    assert_eq!(runtime.host().read(&destination).await.unwrap(), b"desired");
    assert_file_bytes!(runtime.host(), &backup, b"user-original");
    assert_no_app_journal(&runtime).await;
}

#[tokio::test]
async fn app_install_blocks_instead_of_replacing_an_existing_backup() {
    let (runtime, destination, backup) = app_backup_fixture();
    runtime.host().put_file(&backup, b"older-backup".to_vec());
    let request = app_request(LifecycleOperation::Install, Some("demo"));

    let plan = runtime.plan_apps(request).await.unwrap();
    assert!(!plan.is_ready());
    assert!(plan.steps.iter().any(|step| {
        step.action == PlanActionV1::Blocked
            && step
                .diagnostic_codes
                .contains(&"app_backup_occupied".to_string())
    }));
    assert_file_bytes!(runtime.host(), &destination, b"user-original");
    assert_eq!(runtime.host().read(&backup).await.unwrap(), b"older-backup");
}

#[tokio::test]
async fn generated_app_install_is_backup_aware() {
    let snapshot = PresetSnapshot::builder(PresetSourceKind::Embedded)
        .file(
            "app/demo/shine.toml",
            br#"dest = '~/.config/demo'
[permissions]
schema_version = 1
filesystem = [{ access = ['execute'], base = 'preset', path = 'gen.ts' }]
commands = ['bun']
environment = [{ name = 'SOURCE', sensitivity = 'plain' }]
[[files]]
source = 'generated.txt'
generator = { script = 'gen.ts', runtime = 'bun', env = [{ source = 'SOURCE', sensitivity = 'plain' }], when_env = 'SOURCE' }
"#
            .to_vec(),
        )
        .file("app/demo/generated.txt", b"fallback".to_vec())
        .file(
            "app/demo/gen.ts",
            b"process.stdout.write('generated')".to_vec(),
        )
        .build();
    for (exists, triggered) in [(true, true), (true, false), (false, true), (false, false)] {
        let mut rt = runtime(snapshot.clone());
        if triggered {
            rt.context_mut_for_test()
                .env
                .insert("SOURCE".into(), "available".into());
        }
        let host = rt.host();
        let path = rt.context().home_dir.join(".config/demo/generated.txt");
        let backup = crate::install::backup_path(&path);
        let request = app_request(LifecycleOperation::Install, Some("demo"));
        if exists {
            host.put_file(&path, b"user-original".to_vec());
            let ready = rt.plan_apps(request.clone()).await.unwrap();
            assert!(ready.is_ready());
            assert_file_permissions(&rt, &ready, &[(Remove, &path), (Write, &backup)]);
            host.put_file(&backup, b"older-backup".to_vec());
            let blocked = rt.plan_apps(request.clone()).await.unwrap();
            assert!(!blocked.is_ready());
            assert!(blocked.steps.iter().any(|s| {
                s.action == PlanActionV1::Blocked
                    && s.diagnostic_codes
                        .iter()
                        .any(|c| c == "app_backup_occupied")
            }));
            host.remove_file(&backup).await.unwrap();
        }
        let install = async || {
            let approval = review_and_approve_app(&rt, &request).await;
            if triggered {
                host.queue_successful_output(b"generated");
            }
            install_app_approved(&rt, request.clone(), &approval).await
        };
        let original = async || {
            assert_no_app_journal(&rt).await;
            assert!(app_manifest(&rt).await.entries.is_empty());
            assert!(host.metadata(&backup).await.unwrap_err().is_not_found());
            if exists {
                assert_file_bytes!(host, &path, b"user-original");
            } else {
                assert!(host.metadata(&path).await.unwrap_err().is_not_found());
            }
        };
        let expected = if triggered {
            b"generated".as_slice()
        } else {
            b"fallback"
        };
        host.fail_write_after(rt.context().shine_dir.join("app-manifest.toml"), 0);
        let err = install().await.unwrap_err();
        assert!(format!("{err:#}").contains("shine app recover"), "{err:#}");
        assert_file_bytes!(host, &path, expected);
        if exists {
            assert_file_bytes!(host, &backup, b"user-original");
        }
        super::app_recovery::recover_pending_app(&rt).await;
        original().await;
        assert_eq!(host.process_requests().len(), usize::from(triggered));

        assert_eq!(install().await.unwrap().lifecycle.summary().failed, 0);
        assert_file_bytes!(host, &path, expected);
        assert_eq!(
            app_manifest(&rt).await.entries[0].backup.as_ref(),
            exists.then_some(&backup)
        );
        if !triggered {
            let rollback = crate::action::managed_file_rollback_path(&path);
            host.put_file(&rollback, b"unrelated".to_vec());
            assert!(rt.plan_apps(request.clone()).await.unwrap().is_ready());
            install().await.unwrap();
            assert_eq!(host.read(&rollback).await.unwrap(), b"unrelated");
            host.remove_file(&rollback).await.unwrap();
        }
        let remove = app_request(LifecycleOperation::Uninstall, Some("demo"));
        let approval = review_and_approve_app(&rt, &remove).await;
        uninstall_with_approval(&rt, remove, &approval).await;
        original().await;
        assert_eq!(host.process_requests().len(), 2 * usize::from(triggered));
    }
}

#[tokio::test]
async fn backup_aware_install_blocks_a_non_regular_destination() {
    let snapshot = static_copy_app_snapshot(b"desired");
    let runtime = runtime(snapshot);
    let destination = runtime.context().home_dir.join(".config/demo/config.toml");
    let target = runtime.context().home_dir.join("user-config.toml");
    runtime.host().put_file(&target, b"user-original".to_vec());
    runtime.host().symlink(&target, &destination).await.unwrap();
    let request = app_request(LifecycleOperation::Install, Some("demo"));

    let plan = runtime.plan_apps(request).await.unwrap();
    assert!(!plan.is_ready());
    assert!(plan.steps.iter().any(|step| {
        step.action == PlanActionV1::Blocked
            && step
                .diagnostic_codes
                .contains(&"app_backup_source_not_regular".to_string())
    }));
    assert_file_bytes!(runtime.host(), &destination, b"user-original");
}

#[tokio::test]
async fn approved_backup_install_rejects_a_backup_created_after_review() {
    let (runtime, destination, backup) = app_backup_fixture();
    let request = app_request(LifecycleOperation::Install, Some("demo"));
    let approval = review_and_approve_app(&runtime, &request).await;
    runtime.host().put_file(&backup, b"late-backup".to_vec());

    let error = install_app_approved(&runtime, request, &approval)
        .await
        .unwrap_err();
    assert!(error.to_string().contains("Plan"));
    assert_file_bytes!(runtime.host(), &destination, b"user-original");
    assert_eq!(runtime.host().read(&backup).await.unwrap(), b"late-backup");
    assert_no_app_journal(&runtime).await;
}

#[tokio::test]
async fn targeted_app_refresh_points_uninstalled_generator_to_install() {
    let snapshot = PresetSnapshot::builder(PresetSourceKind::Embedded)
            .file(
                "app/demo/shine.toml",
                br#"dest = '~/.config/demo'
[[files]]
source = 'generated.txt'
generator = { script = 'gen.ts', runtime = 'bun', env = [{ source = 'SOURCE', sensitivity = 'plain' }], when_env = 'SOURCE', auto = false }
"#
                .to_vec(),
            )
            .file("app/demo/generated.txt", b"fallback".to_vec())
            .file("app/demo/gen.ts", b"process.stdout.write('generated')".to_vec())
            .build();
    let runtime = runtime(snapshot);

    let error = runtime
        .plan_app_refresh(AppRefreshPlanRequest {
            category: "demo".to_string(),
            file: Some(PathBuf::from("generated.txt")),
            force: false,
            input_versions: PlanningInputVersions::default(),
        })
        .await
        .unwrap_err();

    assert_eq!(
        error.to_string(),
        "app 'demo' generated file is not installed: generated.txt; run `shine install app/demo` to install it before refreshing"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn shared_snapshot_change_requires_trust_for_installed_siblings() {
    fn snapshot(helper: &[u8]) -> PresetSnapshot {
        PresetSnapshot::builder(PresetSourceKind::External)
                .file(
                    "shell/demo/shine.toml",
                    b"[[files]]\nsource = 'a.sh'\ntarget = 'a'\n\n[[files]]\nsource = 'b.sh'\ntarget = 'b'\n"
                        .to_vec(),
                )
                .file("shell/demo/a.sh", b"#!/bin/sh\necho a\n".to_vec())
                .file("shell/demo/b.sh", b"#!/bin/sh\necho b\n".to_vec())
                .file("shell/demo/helper.data", helper.to_vec())
                .build()
    }

    let previous = external_shell_runtime(snapshot(b"before"));
    let host = previous.host().clone();
    let context = previous.context().clone();
    let deployed = context.shine_dir.join("installed/shell/demo");
    for (name, bytes) in [
        (
            "shine.toml",
            previous.presets().get("shell/demo/shine.toml").unwrap(),
        ),
        ("a.sh", previous.presets().get("shell/demo/a.sh").unwrap()),
        ("b.sh", previous.presets().get("shell/demo/b.sh").unwrap()),
        (
            "helper.data",
            previous.presets().get("shell/demo/helper.data").unwrap(),
        ),
    ] {
        host.put_file(deployed.join(name), bytes.to_vec());
    }
    let entries = ["a", "b"]
        .into_iter()
        .map(|command| ShellManifestEntry {
            cache_helpers: Default::default(),
            snapshot_digest: Some(previous.shell_snapshot_digest("demo").unwrap()),
            launcher_format: None,
            launcher_config_dir: None,

            category: "demo".to_string(),
            command: command.to_string(),
            mode: ExternalShellMode::Snapshot,
            source_path: deployed.join(format!("{command}.sh")),
            rendered_path: context
                .shine_dir
                .join(format!("rendered/shell/demo/{command}.sh")),
            runtime: "native".to_string(),
            bun_dependencies: None,
            dependency_hash: None,
            transforms: Vec::new(),
            env: Vec::new(),
            needs_source: false,
            content_hash: crate::install::hash_content(
                previous
                    .presets()
                    .get(&format!("shell/demo/{command}.sh"))
                    .unwrap(),
            ),
        })
        .collect();
    host.put_file(
        context.shine_dir.join("shell-manifest.toml"),
        toml::to_string(&ShellManifest {
            schema_version: crate::runtime::SHELL_MANIFEST_SCHEMA_VERSION,
            entries,
        })
        .unwrap()
        .into_bytes(),
    );

    let mut changed = CoreRuntime::new(host, context, snapshot(b"after"));
    let a_requirement = changed
        .external_code_requirements("shell/demo/a")
        .await
        .unwrap()
        .requirements
        .remove(0);
    changed
        .context_mut_for_test()
        .trust_grants
        .retain(|grant| grant.target != "shell/demo/a");
    changed.context_mut_for_test().trust_grants.push(
        crate::trust::TrustGrantV1::for_reviewed_requirement(&a_requirement),
    );

    let plan = changed
        .plan_shells(ShellPlanRequest {
            operation: LifecycleOperation::Upgrade,
            target: Some("demo/a".to_string()),
            force: false,
            purge: false,
            input_versions: PlanningInputVersions::default(),
        })
        .await
        .unwrap();
    assert!(!plan.is_ready());
    assert!(plan.steps.iter().any(|step| {
        step.target == "shell/demo/b"
            && step
                .diagnostic_codes
                .contains(&"shell_shared_code_target_trust_required".to_string())
    }));

    let b_requirement = changed
        .external_code_requirements("shell/demo/b")
        .await
        .unwrap()
        .requirements
        .remove(0);
    changed.context_mut_for_test().trust_grants.push(
        crate::trust::TrustGrantV1::for_reviewed_requirement(&b_requirement),
    );
    let ready = changed
        .plan_shells(ShellPlanRequest {
            operation: LifecycleOperation::Upgrade,
            target: Some("demo/a".to_string()),
            force: false,
            purge: false,
            input_versions: PlanningInputVersions::default(),
        })
        .await
        .unwrap();
    assert!(ready.is_ready());
    assert!(ready.code_boundaries.iter().any(|boundary| {
        boundary.target == "shell/demo/b"
            && boundary.target_role == CodeTargetRoleV2::SharedResourceAffected
            && boundary.shared_resource.as_deref() == Some("shell/demo/shared-category")
    }));
}

#[tokio::test]
async fn rendered_uninstall_preserves_a_file_with_an_unselected_consumer() {
    let runtime = runtime(PresetSnapshot::builder(PresetSourceKind::Embedded).build());
    let rendered = runtime
        .context()
        .shine_dir
        .join("rendered/shell/demo/shared.sh");
    runtime
        .host()
        .put_file(&rendered, b"#!/bin/sh\necho shared\n".to_vec());
    let entries = ["one", "two"]
        .into_iter()
        .map(|command| ShellManifestEntry {
            cache_helpers: Default::default(),
            snapshot_digest: None,
            launcher_format: None,
            launcher_config_dir: None,

            category: "demo".to_string(),
            command: command.to_string(),
            mode: ExternalShellMode::Snapshot,
            source_path: runtime.context().presets_dir.join("shell/demo/shared.sh"),
            rendered_path: rendered.clone(),
            runtime: "native".to_string(),
            bun_dependencies: None,
            dependency_hash: None,
            transforms: vec!["template".to_string()],
            env: Vec::new(),
            needs_source: false,
            content_hash: 1,
        })
        .collect();
    runtime.host().put_file(
        runtime.context().shine_dir.join("shell-manifest.toml"),
        toml::to_string(&ShellManifest {
            schema_version: crate::runtime::SHELL_MANIFEST_SCHEMA_VERSION,
            entries,
        })
        .unwrap()
        .into_bytes(),
    );
    let plan = runtime
        .plan_shells(ShellPlanRequest {
            operation: LifecycleOperation::Uninstall,
            target: Some("demo/one".to_string()),
            force: false,
            purge: false,
            input_versions: PlanningInputVersions::default(),
        })
        .await
        .unwrap();
    assert!(!plan.steps.iter().any(|step| {
        step.resource.as_deref() == Some("rendered-output") && step.action == PlanActionV1::Remove
    }));
    assert_file_bytes!(runtime.host(), &rendered, b"#!/bin/sh\necho shared\n");
}

#[tokio::test]
async fn rendered_uninstall_blocks_an_occupied_rollback_when_destination_is_missing() {
    let runtime = runtime(transformed_shell_snapshot(b"#!/bin/sh\necho rendered\n"));
    let rendered = runtime
        .context()
        .shine_dir
        .join("rendered/shell/demo/demo.sh");
    let rollback = managed_file_rollback_path(&rendered);
    runtime.host().put_file(
        runtime.context().shine_dir.join("shell-manifest.toml"),
        toml::to_string(&ShellManifest {
            schema_version: crate::runtime::SHELL_MANIFEST_SCHEMA_VERSION,
            entries: vec![ShellManifestEntry {
                cache_helpers: Default::default(),
                snapshot_digest: None,
                launcher_format: None,
                launcher_config_dir: None,

                category: "demo".to_string(),
                command: "demo".to_string(),
                mode: ExternalShellMode::Snapshot,
                source_path: runtime.context().presets_dir.join("shell/demo/demo.sh"),
                rendered_path: rendered.clone(),
                runtime: "native".to_string(),
                bun_dependencies: None,
                dependency_hash: None,
                transforms: vec!["template".to_string()],
                env: Vec::new(),
                needs_source: false,
                content_hash: 1,
            }],
        })
        .unwrap()
        .into_bytes(),
    );
    runtime
        .host()
        .put_file(&rollback, b"unclaimed rollback".to_vec());

    let plan = runtime
        .plan_shells(shell_uninstall_request())
        .await
        .unwrap();
    assert!(!plan.is_ready());
    assert!(plan.steps.iter().any(|step| {
        step.action == PlanActionV1::Blocked
            && step
                .diagnostic_codes
                .contains(&"shell_rendered_file_removal_rollback_occupied".to_string())
    }));
    assert_file_bytes!(runtime.host(), &rollback, b"unclaimed rollback");
}

#[tokio::test]
async fn uninstall_retires_legacy_receipts_without_removing_historical_files() {
    for has_source in [true, false] {
        let mut snapshot = PresetSnapshot::builder(PresetSourceKind::Embedded);
        if has_source {
            snapshot = snapshot.file("app/demo/sub/config", b"latest".to_vec());
        }
        let runtime = runtime(snapshot.build());
        let historic = runtime.context().home_dir.join("historical/config");
        let latest = runtime.context().home_dir.join("current/config");
        let old_source = if has_source {
            "app/demo/sub/config"
        } else {
            "app/demo/sub/./config"
        };
        seed_app_copies(
            &runtime,
            &[
                (old_source, &historic, b"old"),
                ("app/demo/sub/config", &latest, b"latest"),
            ],
        )
        .await;
        let request = AppPlanRequest {
            purge: true,
            ..app_request(LifecycleOperation::Uninstall, Some("demo"))
        };
        let plan = runtime.plan_apps(request.clone()).await.unwrap();
        assert_eq!(
            plan.steps
                .iter()
                .filter(|s| s.target == "app/demo"
                    && s.resource.as_deref() == Some("sub/config")
                    && s.action == PlanActionV1::Remove)
                .count(),
            1
        );
        let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
        uninstall_with_approval(&runtime, request, &approval).await;
        assert_eq!(runtime.host().read(&historic).await.unwrap(), b"old");
        assert!(
            runtime
                .host()
                .metadata(&latest)
                .await
                .unwrap_err()
                .is_not_found()
        );
        assert!(
            runtime
                .host()
                .metadata(&runtime.context().shine_dir.join("app-manifest.toml"))
                .await
                .unwrap_err()
                .is_not_found()
        );
        assert_no_app_journal(&runtime).await;
    }
}

#[tokio::test]
async fn app_uninstall_can_use_manifest_without_original_preset() {
    let snapshot = PresetSnapshot::builder(PresetSourceKind::External)
        .file("app/other/config", b"other".to_vec())
        .build();
    let runtime = runtime(snapshot);
    let destination = runtime
        .context()
        .home_dir
        .join(".config/retired/config.toml");
    runtime.host().put_file(&destination, b"installed".to_vec());
    let manifest = AppManifest {
        schema_version: APP_MANIFEST_SCHEMA_VERSION,
        entries: vec![copy_entry(
            "app/retired/config.toml",
            &destination,
            b"installed",
        )],
    };
    put_raw_app_manifest(&runtime, &manifest);

    let plan = runtime
        .plan_apps(app_request(LifecycleOperation::Uninstall, Some("retired")))
        .await
        .unwrap();
    assert!(plan.is_ready());
    assert!(plan.steps.iter().any(|step| {
        step.target == "app/retired"
            && step.resource.as_deref() == Some("config.toml")
            && step.action == PlanActionV1::Remove
    }));
    assert!(
        !plan
            .steps
            .iter()
            .any(|step| step.action == PlanActionV1::Execute)
    );
}

#[tokio::test]
async fn filtered_prune_keeps_the_old_owner_when_a_generator_cannot_take_over() {
    let json = "install_mode='json-merge'\nmanaged_keys=['mine']\n";
    for (auto, mode, output, expected) in [
        (false, "", None, ""),
        (true, "", Some((7, "")), "app 'b' generator exited with 7"),
        (true, json, Some((0, "bad")), "json-merge: source"),
        (true, json, Some((0, "{}")), "source missing managed key"),
        (true, json, None, "source missing managed key"),
    ] {
        let (mut runtime, destination, manifest) = generated_handoff(auto, mode, b"{}").await;
        if !auto || output.is_some() {
            runtime
                .context_mut_for_test()
                .env
                .insert("ENABLE".into(), "1".into());
        }
        let host = runtime.host();
        let mut batch = app_request(LifecycleOperation::Upgrade, None);
        batch.prune_stale = true;
        let request = runtime
            .installed_app_upgrade(&batch, ["a".into(), "b".into()])
            .unwrap();
        let since = host.operations().len();
        let plan = runtime.plan_apps(request.clone()).await;
        if auto {
            let error = if let Some((code, stdout)) = output {
                let approval = approval_for(&plan.unwrap());
                host.queue_process_output(Ok(crate::runtime::ProcessOutput {
                    exit_code: Some(code),
                    stdout: stdout.as_bytes().to_vec(),
                    ..Default::default()
                }));
                upgrade(&runtime, request, &approval).await.unwrap_err()
            } else {
                plan.unwrap_err()
            };
            assert!(format!("{error:#}").contains(expected), "{error:#}");
        } else {
            let plan = plan.unwrap();
            assert!(!plan.is_ready());
            assert!(plan.steps.iter().any(|step| step.target == "app/b"
                && step.action == PlanActionV1::Blocked
                && step.diagnostic_codes == ["app_destination_occupied"]));
        }
        assert!(!host.operations()[since..].iter().any(|op| {
            matches!(op, HostOperation::Write(path) | HostOperation::Remove(path) if path == &destination)
        }));
        assert_eq!(host.read(&destination).await.unwrap(), b"old");
        assert_eq!(app_manifest(&runtime).await, manifest);
        assert_no_app_journal(&runtime).await;
    }
}

#[tokio::test]
async fn generated_update_recovers_the_previous_receipt_before_a_fresh_retry() {
    let check_update = async |mode: &str, install: bool| {
        // Complete the handoff with the fallback before enabling automatic updates.
        let (mut rt, path, _) = generated_handoff(true, mode, br#"{"mine":0}"#).await;
        let mut request = app_request(LifecycleOperation::Upgrade, None);
        request.prune_stale = true;
        let approval = review_and_approve_app(&rt, &request).await;
        upgrade(&rt, request.clone(), &approval).await.unwrap();
        if install {
            request = app_request(LifecycleOperation::Install, Some("b"));
        }
        let mut manifest = app_manifest(&rt).await;
        rt.context_mut_for_test()
            .env
            .insert("ENABLE".into(), "1".into());
        let host = rt.host();
        assert!(host.process_requests().is_empty());
        let rollback = crate::action::managed_file_rollback_path(&path);
        let old = host.read(&path).await.unwrap();
        let output = |mine: u8| format!(r#"{{"mine":{mine}}}"#).into_bytes();
        let run = async |mine: u8| {
            let approval = review_and_approve_app(&rt, &request).await;
            host.queue_successful_output(output(mine));
            if install {
                install_app_approved(&rt, request.clone(), &approval)
                    .await
                    .map(|r| r.lifecycle.summary().failed)
            } else {
                upgrade(&rt, request.clone(), &approval)
                    .await
                    .map(|r| r.failed)
            }
        };
        let receipt = rt.context().shine_dir.join("app-manifest.toml");
        host.fail_write_after(&receipt, 0);
        let err = run(1).await.unwrap_err();
        assert!(format!("{err:#}").contains("shine app recover"), "{err:#}");
        assert_eq!(host.read(&rollback).await.unwrap(), old);
        assert_eq!(app_manifest(&rt).await, manifest);
        let read = async || {
            serde_json::from_slice::<serde_json::Value>(&host.read(&path).await.unwrap()).unwrap()
        };
        assert_eq!(read().await, serde_json::json!({"mine":1}));
        if !mode.is_empty() {
            host.put_file(&path, br#"{"mine":1,"personal":3}"#.to_vec());
        }
        super::app_recovery::recover_pending_app(&rt).await;
        let check = async |mine: u8, expected: &AppManifest| {
            assert_eq!(app_manifest(&rt).await, *expected);
            assert_no_app_journal(&rt).await;
            assert!(host.metadata(&rollback).await.unwrap_err().is_not_found());
            if mode.is_empty() {
                assert_eq!(host.read(&path).await.unwrap(), output(mine));
            } else {
                assert_eq!(read().await, serde_json::json!({"mine":mine,"personal":3}));
            }
        };
        assert_eq!(host.process_requests().len(), 1);
        check(0, &manifest).await;
        assert_eq!(run(2).await.unwrap(), 0);
        let mut entry = manifest.find_by_source("app/b/data").unwrap().clone();
        assert!(!entry.uses_env, "the handoff used the static fallback");
        entry.uses_env = true;
        entry.content_hash = if mode.is_empty() {
            crate::install::hash_content(&output(2))
        } else {
            json_entry("data", &path, "mine", &output(2)).content_hash
        };
        manifest.upsert(entry);
        check(2, &manifest).await;
        if install {
            let journal = rt
                .context()
                .shine_dir
                .join(crate::runtime::APP_OPERATION_JOURNAL_FILE);
            let since = host.operations().len();
            assert_eq!(run(2).await.unwrap(), 0);
            assert_eq!(host.process_requests().len(), 3);
            assert!(!host.operations()[since..].iter().any(|op| {
                matches!(op, HostOperation::Write(p) | HostOperation::Remove(p)
                    if [&path, &receipt, &rollback, &journal].contains(&p))
            }));
            check(2, &manifest).await;
            return;
        }

        // Losing a plain trigger must not replace the last good output with the fallback.
        let mut context = rt.context().clone();
        context.env.remove("ENABLE");
        let disabled = CoreRuntime::new(host.clone(), context, rt.presets().clone());
        let since = host.operations().len();
        let plan = disabled.plan_apps(request.clone()).await.unwrap();
        assert!(plan.steps.iter().any(|s| s.target == "app/b"
            && s.resource.as_deref() == Some("data")
            && s.action == PlanActionV1::Preserve));
        assert!(plan.steps.iter().all(|s| s.action != PlanActionV1::Execute));
        let report = upgrade(&disabled, request.clone(), &approval_for(&plan))
            .await
            .unwrap();
        assert!(report.updated_categories.is_empty());
        assert_only_reads_and_locks(&host.operations()[since..]);
        check(2, &manifest).await;

        host.put_file(&rollback, b"local".to_vec());
        let plan = rt.plan_apps(request).await.unwrap();
        assert!(!plan.is_ready());
        assert_plan_diagnostic(&plan, "app_update_rollback_occupied");
        assert_eq!(host.read(&rollback).await.unwrap(), b"local");
        assert_eq!(host.process_requests().len(), 2);
    };
    for mode in ["", "install_mode='json-merge'\nmanaged_keys=['mine']\n"] {
        check_update(mode, false).await;
        check_update(mode, true).await;
    }
}

#[tokio::test]
async fn generated_json_handoff_requires_a_recoverable_creation() {
    for admin in [false, true] {
        let mode =
            format!("install_mode='json-merge'\nmanaged_keys=['mine']\nrequires_admin={admin}\n");
        let (rt, path, _) = generated_handoff(true, &mode, br#"{"mine":1}"#).await;
        let mut request = app_request(LifecycleOperation::Upgrade, None);
        request.prune_stale = true;
        let expected = if admin {
            "app_admin_json_handoff_unsupported"
        } else {
            rt.host().put_file(
                crate::action::managed_file_rollback_path(&path),
                b"local".to_vec(),
            );
            "app_update_rollback_occupied"
        };
        let plan = rt.plan_apps(request).await.unwrap();
        assert!(!plan.is_ready());
        assert_plan_diagnostic(&plan, expected);
    }
}

#[tokio::test]
async fn approved_app_upgrade_prune_journals_stale_static_copy_removal() {
    let runtime = runtime(PresetSnapshot::builder(PresetSourceKind::Embedded).build());
    let (destination, _) = seed_static_copy_app(&runtime, b"managed", None).await;
    let rollback = crate::action::managed_file_rollback_path(&destination);
    let request = AppPlanRequest {
        prune_stale: true,
        ..app_request(LifecycleOperation::Upgrade, None)
    };

    let plan = runtime.plan_apps(request.clone()).await.unwrap();
    assert!(plan.is_ready());
    assert!(plan.steps.iter().any(|step| {
        step.action == PlanActionV1::Remove
            && step
                .diagnostic_codes
                .contains(&"app_stale_source_pruned".to_string())
    }));
    assert_file_permissions(
        &runtime,
        &plan,
        &[
            (Remove, &destination),
            (Write, &rollback),
            (Remove, &rollback),
        ],
    );
    let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
    let kind = single_approved_action(&runtime, &request, &plan, &approval).await;
    assert!(matches!(kind, ActionKindV1::RemoveManagedFile { .. }));

    let report = upgrade(&runtime, request, &approval).await.unwrap();
    assert_eq!(report.lifecycle.summary().changed, 1);
    assert!(runtime.host().read(&destination).await.is_err());
    assert!(runtime.host().read(&rollback).await.is_err());
    assert_no_app_journal(&runtime).await;
    let manifest = app_manifest(&runtime).await;
    assert!(manifest.entries.is_empty());
}

#[tokio::test]
async fn prune_only_upgrade_reviews_and_runs_the_hook_once() {
    for interrupt_cleanup in [false, true] {
        let runtime = runtime(PresetSnapshot::builder(PresetSourceKind::Embedded)
        .file("app/demo/shine.toml", b"metadata_schema_version=2\ndest='~/demo'\npost_upgrade={command='reload'}\n[permissions]\nschema_version=1\ncommands=['reload']\n[[files]]\nsource='keep'\n".to_vec())
        .file("app/demo/keep", b"keep".to_vec()).build());
        let dir = runtime.context().home_dir.join("demo");
        seed_app_copies(
            &runtime,
            &[
                ("app/demo/keep", &dir.join("keep"), b"keep"),
                ("app/demo/retired", &dir.join("retired"), b"retired"),
            ],
        )
        .await;
        let req = AppPlanRequest {
            prune_stale: true,
            ..app_request(LifecycleOperation::Upgrade, Some("demo"))
        };
        for expect_hook in [true, false] {
            let plan = runtime.plan_apps(req.clone()).await.unwrap();
            assert_eq!(
                plan.steps.iter().any(|s| s.target == "app/demo"
                    && s.resource.as_deref() == Some("hook:0")
                    && s.action == PlanActionV1::Execute),
                expect_hook
            );
            if expect_hook && interrupt_cleanup {
                runtime.host().fail_remove_after(
                    runtime
                        .context()
                        .shine_dir
                        .join(crate::runtime::APP_OPERATION_JOURNAL_FILE),
                    0,
                );
            } else if expect_hook {
                runtime.host().queue_successful_output(b"");
            }
            let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
            let start = runtime.host().operations().len();
            let result = upgrade(&runtime, req.clone(), &approval).await;
            if expect_hook && interrupt_cleanup {
                let message = format!("{:#}", result.unwrap_err());
                for hint in [
                    "App changes started for app/demo",
                    "post-upgrade hooks did not run",
                    "shine app recover",
                ] {
                    assert!(message.contains(hint), "{message}");
                }
                let plan = runtime.plan_app_operation_recovery().await.unwrap();
                runtime
                    .recover_app_operation_approved(&approval_for(&plan))
                    .await
                    .unwrap();
                assert_no_app_journal(&runtime).await;
            } else {
                result.unwrap();
            }
            assert_eq!(
                runtime.host().operations()[start..]
                    .iter()
                    .filter(|op| matches!(op, HostOperation::Run { .. }))
                    .count(),
                usize::from(expect_hook && !interrupt_cleanup)
            );
        }
    }
}

#[tokio::test]
async fn approved_app_upgrade_prune_journals_stale_json_keys() {
    let runtime = runtime(PresetSnapshot::builder(PresetSourceKind::Embedded).build());
    let destination = runtime.context().home_dir.join(".config/demo/config.json");
    let current = br#"{"proxy":{"mode":"managed"},"theme":"dark"}"#;
    let managed_source = br#"{"proxy":{"mode":"managed"}}"#;
    runtime.host().put_file(&destination, current.to_vec());
    let entry = json_entry("config.json", &destination, "proxy", managed_source);
    save_app_receipt(&runtime, entry).await;
    let request = AppPlanRequest {
        prune_stale: true,
        ..app_request(LifecycleOperation::Upgrade, None)
    };
    let plan = runtime.plan_apps(request.clone()).await.unwrap();
    assert!(plan.is_ready());
    let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
    let kind = single_approved_action(&runtime, &request, &plan, &approval).await;
    assert!(matches!(kind, ActionKindV1::RemoveManagedJson { .. }));

    upgrade(&runtime, request, &approval).await.unwrap();
    let remaining = runtime.host().read(&destination).await.unwrap();
    let remaining: serde_json::Value = serde_json::from_slice(&remaining).unwrap();
    assert_eq!(remaining, serde_json::json!({ "theme": "dark" }));
}

#[tokio::test]
async fn approved_app_uninstall_journals_static_managed_removal() {
    let snapshot = static_copy_app_snapshot(b"managed");
    let runtime = runtime(snapshot);
    let destination = runtime.context().home_dir.join(".config/demo/config.toml");
    let rollback = crate::action::managed_file_rollback_path(&destination);
    runtime.host().put_file(&destination, b"managed".to_vec());
    put_copy_receipt(&runtime, &destination, b"managed", None);
    let request = app_request(LifecycleOperation::Uninstall, Some("demo"));
    let plan = runtime.plan_apps(request.clone()).await.unwrap();
    assert!(plan.is_ready());
    assert_file_permissions(&runtime, &plan, &[(Write, &rollback), (Remove, &rollback)]);
    let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
    let kind = single_approved_action(&runtime, &request, &plan, &approval).await;
    assert!(matches!(kind, ActionKindV1::RemoveManagedFile { .. }));

    let report = uninstall_with_approval(&runtime, request, &approval).await;
    assert_eq!(report.lifecycle.summary().changed, 1);
    assert!(runtime.host().read(&destination).await.is_err());
    assert!(runtime.host().read(&rollback).await.is_err());
    assert_no_app_journal(&runtime).await;
    let manifest = app_manifest(&runtime).await;
    assert!(manifest.entries.is_empty());
}

#[tokio::test]
async fn approved_app_uninstall_journals_backup_restoration() {
    let snapshot = static_copy_app_snapshot(b"managed");
    let runtime = runtime(snapshot);
    let destination = runtime.context().home_dir.join(".config/demo/config.toml");
    let backup = crate::install::backup_path(&destination);
    let rollback = crate::action::managed_file_rollback_path(&destination);
    runtime.host().put_file(&destination, b"managed".to_vec());
    runtime.host().put_file(&backup, b"user-original".to_vec());
    put_copy_receipt(&runtime, &destination, b"managed", Some(backup.clone()));
    let request = app_request(LifecycleOperation::Uninstall, Some("demo"));
    let plan = runtime.plan_apps(request.clone()).await.unwrap();
    assert!(plan.is_ready());
    assert_file_permissions(
        &runtime,
        &plan,
        &[
            (Write, &destination),
            (Remove, &backup),
            (Write, &rollback),
            (Remove, &rollback),
        ],
    );
    let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
    let kind = single_approved_action(&runtime, &request, &plan, &approval).await;
    assert!(matches!(
        kind,
        ActionKindV1::RemoveManagedFileWithBackup { .. }
    ));

    let report = uninstall_with_approval(&runtime, request, &approval).await;
    assert_eq!(
        report.files[0].action,
        crate::runtime::AppFileAction::Restored
    );
    assert_file_bytes!(runtime.host(), &destination, b"user-original");
    assert!(runtime.host().read(&backup).await.is_err());
    assert!(runtime.host().read(&rollback).await.is_err());
    assert_no_app_journal(&runtime).await;
    let manifest = app_manifest(&runtime).await;
    assert!(manifest.entries.is_empty());
}

#[tokio::test]
async fn approved_privileged_app_uninstall_journals_static_copy_removal() {
    let runtime = runtime(privileged_static_copy_app_snapshot());
    let (destination, _) = seed_privileged_static_copy_app(&runtime, b"managed", None).await;
    let rollback = crate::action::managed_file_rollback_path(&destination);
    let request = app_request(LifecycleOperation::Uninstall, Some("demo"));

    let plan = runtime.plan_apps(request.clone()).await.unwrap();
    assert!(plan.is_ready());
    assert!(
        plan.permissions
            .required
            .contains(&PermissionV1::Administrator)
    );
    let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
    let kind = single_approved_action(&runtime, &request, &plan, &approval).await;
    assert!(matches!(
        kind,
        ActionKindV1::RemoveManagedFile {
            requires_admin: true,
            ..
        }
    ));

    let report = uninstall_with_approval(&runtime, request, &approval).await;
    assert_eq!(
        report.files[0].action,
        crate::runtime::AppFileAction::Removed
    );
    assert!(runtime.host().read(&destination).await.is_err());
    assert!(runtime.host().read(&rollback).await.is_err());
    let operations = runtime.host().operations();
    assert!(operations.contains(&HostOperation::MovePrivileged {
        from: destination,
        to: rollback.clone(),
    }));
    assert!(operations.contains(&HostOperation::RemovePrivileged(rollback)));
}

#[tokio::test]
async fn approved_privileged_forced_app_uninstall_journals_backup_restoration() {
    let runtime = runtime(privileged_static_copy_app_snapshot());
    let (destination, backup) =
        seed_privileged_static_copy_app(&runtime, b"user-modified", Some(b"user-original")).await;
    let backup = backup.unwrap();
    let rollback = crate::action::managed_file_rollback_path(&destination);
    let request = AppPlanRequest {
        force: true,
        ..app_request(LifecycleOperation::Uninstall, Some("demo"))
    };

    let plan = runtime.plan_apps(request.clone()).await.unwrap();
    assert!(plan.is_ready());
    assert!(
        plan.permissions
            .required
            .contains(&PermissionV1::Administrator)
    );
    for access in [FilesystemAccessV1::Write, FilesystemAccessV1::Remove] {
        assert!(
            plan.permissions
                .required
                .contains(&PermissionV1::Filesystem {
                    access,
                    path: "absolute:/etc/demo/config.toml".into(),
                })
        );
    }
    let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
    let kind = single_approved_action(&runtime, &request, &plan, &approval).await;
    assert!(matches!(
        kind,
        ActionKindV1::ForceRemoveManagedFile {
            persistent_backup: Some(_),
            requires_admin: true,
            ..
        }
    ));

    let report = uninstall_with_approval(&runtime, request, &approval).await;
    assert_eq!(
        report.files[0].action,
        crate::runtime::AppFileAction::ForceRestored
    );
    assert_file_bytes!(runtime.host(), &destination, b"user-original");
    assert!(runtime.host().read(&backup).await.is_err());
    assert!(runtime.host().read(&rollback).await.is_err());
    let operations = runtime.host().operations();
    assert!(operations.contains(&HostOperation::MovePrivileged {
        from: backup,
        to: destination,
    }));
    assert!(operations.contains(&HostOperation::RemovePrivileged(rollback)));
}

#[tokio::test]
async fn approved_forced_app_uninstall_journals_modified_static_copy_removal() {
    let runtime = runtime(static_copy_app_snapshot(b"managed"));
    let (destination, _) = seed_static_copy_app(&runtime, b"user-modified", None).await;
    let rollback = crate::action::managed_file_rollback_path(&destination);
    let request = AppPlanRequest {
        force: true,
        ..app_request(LifecycleOperation::Uninstall, Some("demo"))
    };

    let plan = runtime.plan_apps(request.clone()).await.unwrap();
    assert!(plan.is_ready());
    assert!(plan.steps.iter().any(|step| {
        step.action == PlanActionV1::Remove
            && step
                .diagnostic_codes
                .contains(&"app_user_modification_override".to_string())
    }));
    let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
    let kind = single_approved_action(&runtime, &request, &plan, &approval).await;
    assert!(matches!(kind, ActionKindV1::ForceRemoveManagedFile { .. }));

    let report = uninstall_with_approval(&runtime, request, &approval).await;
    assert_eq!(
        report.files[0].action,
        crate::runtime::AppFileAction::ForceRemoved
    );
    assert!(runtime.host().read(&destination).await.is_err());
    assert!(runtime.host().read(&rollback).await.is_err());
    let manifest = app_manifest(&runtime).await;
    assert!(manifest.entries.is_empty());
}

#[tokio::test]
async fn approved_forced_app_uninstall_journals_backup_restoration() {
    let runtime = runtime(static_copy_app_snapshot(b"managed"));
    let (destination, backup) =
        seed_static_copy_app(&runtime, b"user-modified", Some(b"user-original")).await;
    let backup = backup.unwrap();
    let rollback = crate::action::managed_file_rollback_path(&destination);
    let request = AppPlanRequest {
        force: true,
        ..app_request(LifecycleOperation::Uninstall, Some("demo"))
    };

    let plan = runtime.plan_apps(request.clone()).await.unwrap();
    assert!(plan.is_ready());
    let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
    let kind = single_approved_action(&runtime, &request, &plan, &approval).await;
    assert!(matches!(
        kind,
        ActionKindV1::ForceRemoveManagedFile {
            persistent_backup: Some(_),
            ..
        }
    ));

    let report = uninstall_with_approval(&runtime, request, &approval).await;
    assert_eq!(
        report.files[0].action,
        crate::runtime::AppFileAction::ForceRestored
    );
    assert_file_bytes!(runtime.host(), &destination, b"user-original");
    assert!(runtime.host().read(&backup).await.is_err());
    assert!(runtime.host().read(&rollback).await.is_err());
}

#[tokio::test]
async fn app_cache_cleanup_respects_initial_receipts_and_continues_other_removals() {
    for case in ["clean", "modified", "backup", "denied", "json"] {
        let runtime = runtime(static_copy_app_snapshot(b"managed"));
        let (outside, _) = seed_static_copy_app(&runtime, b"managed", None).await;
        let root = runtime.context().presets_dir.join("app");
        let file = root.join("demo/config.toml");
        let backup = crate::install::backup_path(&file);
        let extra = root.join("another/extra");
        runtime.host().put_file(&extra, b"edited cache".to_vec());
        let content = match case {
            "modified" => b"personal".as_slice(),
            "json" => br#"{"personal":1}"#,
            _ => b"managed",
        };
        runtime.host().put_file(&file, content.to_vec());
        let mut manifest = app_manifest(&runtime).await;
        let mut entry = manifest.entries[0].clone();
        entry.source = "app/demo/legacy".into();
        entry.destination = file.clone();
        entry.requires_admin = case == "denied";
        if case == "backup" {
            entry.backup = Some(backup.clone());
            runtime.host().put_file(&backup, b"original".to_vec());
        }
        if case == "json" {
            entry.install_strategy = crate::install::AppInstallStrategy::JsonMerge {
                managed_keys: vec![],
                personal_keys: BTreeSet::from(["personal".into()]),
            };
        }
        manifest.entries.push(entry.clone());
        manifest
            .save(runtime.host(), &runtime.context().shine_dir)
            .await
            .unwrap();
        let cached = root.join("demo/extra");
        runtime.host().put_file(&cached, b"same category".to_vec());
        let mut request = app_request(LifecycleOperation::Uninstall, None);
        request.purge = true;
        let plan = runtime.plan_apps(request.clone()).await.unwrap();
        assert!(plan.is_ready(), "{case}: {plan:?}");
        assert_plan_diagnostic(&plan, "app_cache_retained_for_app");
        let report = runtime
            .uninstall_apps_approved(
                request.clone(),
                &approval_for(&plan),
                &mut crate::runtime::NullObserver,
                &mut AdminReview::default(),
            )
            .await
            .unwrap();
        assert!(runtime.host().read(&outside).await.is_err(), "{case}");
        assert_eq!(
            runtime.host().read(&extra).await.unwrap(),
            b"edited cache",
            "{case}"
        );
        assert_file_bytes!(runtime.host(), &cached, b"same category");
        match case {
            "clean" => assert!(runtime.host().read(&file).await.is_err()),
            "backup" => {
                assert_eq!(runtime.host().read(&file).await.unwrap(), b"original");
                assert!(runtime.host().read(&backup).await.is_err());
            }
            _ => assert_eq!(runtime.host().read(&file).await.unwrap(), content),
        }
        if matches!(case, "denied" | "modified") {
            assert_eq!(app_manifest(&runtime).await.entries, vec![entry]);
        } else {
            assert!(app_manifest(&runtime).await.entries.is_empty());
        }
        assert!(report.lifecycle.outcomes.iter().any(|s| {
            s.diagnostic_codes
                .iter()
                .any(|c| c == "app_cache_retained_for_app")
        }));
    }
}

#[tokio::test]
async fn self_uninstall_inventory_still_detects_new_categories_and_receipts() {
    let runtime = runtime(static_copy_app_snapshot(b"managed"));
    let root = runtime.context().presets_dir.join("app");
    let skipped = BTreeSet::from([root.clone(), root.join("demo")]);
    runtime
        .host()
        .put_file(root.join("demo/restored"), b"original".to_vec());
    let next = runtime
        .inventory_app_uninstall(&BTreeSet::new())
        .await
        .unwrap();
    assert!(next.steps.iter().any(|s| s.target == "app"
        && s.action == PlanActionV1::Preserve
        && s.resource.as_deref() == Some("preset-cache")));
    runtime
        .host()
        .put_file(root.join("new/extra"), b"cache".to_vec());
    seed_static_copy_app(&runtime, b"managed", None).await;
    let recheck = runtime.inventory_app_uninstall(&skipped).await.unwrap();
    for (target, resource, action) in [
        ("app/demo", "preset-cache", PlanActionV1::Preserve),
        ("app/new", "preset-cache", PlanActionV1::Preserve),
        ("app/demo", "config.toml", PlanActionV1::Remove),
    ] {
        assert!(
            recheck.steps.iter().any(|s| s.target == target
                && s.resource.as_deref() == Some(resource)
                && s.action == action),
            "{recheck:?}"
        );
    }
}

#[tokio::test]
async fn new_and_relocated_app_targets_cannot_enter_cache_through_an_alias() {
    let snap = PresetSnapshot::builder(PresetSourceKind::Embedded)
        .file(
            "app/demo/shine.toml",
            b"dest='~/alias'\n[permissions]\nschema_version=1\n[[files]]\nsource='config.toml'\n"
                .to_vec(),
        )
        .file("app/demo/config.toml", b"managed".to_vec())
        .build();
    for rendered in [false, true] {
        let runtime = runtime(snap.clone());
        let root = if rendered {
            runtime.context().shine_dir.join("rendered/shell/another")
        } else {
            runtime.context().presets_dir.join("app/another")
        };
        runtime.host().create_dir_all(&root).await.unwrap();
        if rendered {
            let foreign = runtime.foreign_claims_for_app().await.unwrap();
            assert_eq!(
                foreign
                    .cache_conflict(runtime.host(), &[], Some(&root))
                    .await
                    .unwrap(),
                Some("shell_output_reserved")
            );
        }
        runtime
            .host()
            .symlink(&root, &runtime.context().home_dir.join("alias"))
            .await
            .unwrap();
        for operation in [LifecycleOperation::Install, LifecycleOperation::Upgrade] {
            if operation == LifecycleOperation::Upgrade {
                seed_static_copy_app(&runtime, b"managed", None).await;
            }
            let blocked = runtime
                .plan_apps(app_request(operation, Some("demo")))
                .await
                .unwrap();
            assert!(!blocked.is_ready());
            assert_plan_diagnostic(
                &blocked,
                if rendered {
                    "shell_output_reserved"
                } else {
                    "app_destination_inside_cache"
                },
            );
        }
    }
}

#[tokio::test]
async fn app_cache_writes_follow_review_and_respect_sys_claims() {
    let runtime = runtime(static_copy_app_snapshot(b"managed"));
    let file = runtime.context().presets_dir.join("app/demo/config.toml");
    runtime.host().put_file(&file, b"local".to_vec());
    let mut request = app_request(LifecycleOperation::Install, Some("demo"));
    let plan = runtime.plan_apps(request.clone()).await.unwrap();
    assert!(plan.steps.iter().any(
        |s| s.resource.as_deref() == Some("preset-cache:config.toml")
            && s.action == PlanActionV1::None
    ));
    install_app_approved(&runtime, request.clone(), &approval_for(&plan))
        .await
        .unwrap();
    assert_eq!(runtime.host().read(&file).await.unwrap(), b"local");
    request.force = true;
    let plan = runtime.plan_apps(request.clone()).await.unwrap();
    install_app_approved(&runtime, request.clone(), &approval_for(&plan))
        .await
        .unwrap();
    assert_eq!(runtime.host().read(&file).await.unwrap(), b"local");
    let upgrade_plan = runtime
        .plan_apps(app_request(LifecycleOperation::Upgrade, Some("demo")))
        .await
        .unwrap();
    for plan in [&plan, &upgrade_plan] {
        assert!(plan.steps.iter().any(|s| s.resource.as_deref()
            == Some("preset-cache:config.toml")
            && s.action == PlanActionV1::Preserve));
        assert!(
            !plan
                .permissions
                .required
                .contains(&PermissionV1::Filesystem {
                    access: FilesystemAccessV1::Write,
                    path: review_path(runtime.context(), &file)
                })
        );
    }
    upgrade(
        &runtime,
        app_request(LifecycleOperation::Upgrade, Some("demo")),
        &approval_for(&upgrade_plan),
    )
    .await
    .unwrap();
    assert_eq!(runtime.host().read(&file).await.unwrap(), b"local");
    runtime.host().put_file(&file, b"sys".to_vec());
    super::sys::record_sys_file_owner(&runtime, &file).await;
    for request in [
        request,
        app_request(LifecycleOperation::Upgrade, Some("demo")),
    ] {
        let plan = runtime.plan_apps(request).await.unwrap();
        assert!(!plan.is_ready());
        assert_plan_diagnostic(&plan, "app_sys_file_ownership_conflict");
    }
}

#[tokio::test]
async fn app_cache_cleanup_keeps_nested_overlay_and_unverified_categories() {
    let mut runtime = runtime(static_copy_app_snapshot(b"managed"));
    let root = runtime.context().presets_dir.join("app");
    let overlay = root.join("demo");
    runtime.context_mut_for_test().overlay_dir = Some(overlay.clone());
    let blocked = runtime
        .plan_apps(app_request(LifecycleOperation::Install, Some("demo")))
        .await
        .unwrap();
    assert_plan_diagnostic(&blocked, "app_cache_overlay_conflict");
    let source = overlay.join("extra");
    let other = root.join("other/extra");
    runtime.host().put_file(&source, b"source".to_vec());
    runtime.host().put_file(&other, b"cache".to_vec());
    let mut request = app_request(LifecycleOperation::Uninstall, None);
    request.purge = true;
    let plan = runtime.plan_apps(request.clone()).await.unwrap();
    assert_plan_diagnostic(&plan, "app_cache_retained_for_overlay");
    runtime
        .uninstall_apps_approved(
            request,
            &approval_for(&plan),
            &mut crate::runtime::NullObserver,
            &mut Interaction,
        )
        .await
        .unwrap();
    assert_eq!(runtime.host().read(&source).await.unwrap(), b"source");
    assert_eq!(runtime.host().read(&other).await.unwrap(), b"cache");
}

#[tokio::test]
async fn historical_app_checkout_and_redirected_cache_never_receive_new_files() {
    for alias in [false, true] {
        let runtime = runtime(static_copy_app_snapshot(b"managed"));
        let root = &runtime.context().presets_dir;
        let checkout = runtime.context().home_dir.join("checkout");
        if alias {
            runtime.host().create_dir_all(&checkout).await.unwrap();
            runtime
                .host()
                .symlink(&checkout, &root.join("app"))
                .await
                .unwrap();
        } else {
            runtime
                .host()
                .put_file(root.join(".git/HEAD"), b"checkout".to_vec());
        }
        let mut request = app_request(LifecycleOperation::Install, Some("demo"));
        request.force = true;
        let plan = runtime.plan_apps(request.clone()).await.unwrap();
        assert_plan_diagnostic(&plan, "app_cache_retained_for_unknown_ownership");
        install_app_approved(&runtime, request, &approval_for(&plan))
            .await
            .unwrap();
        assert!(
            runtime
                .host()
                .metadata(&root.join("app/demo/config.toml"))
                .await
                .is_err()
        );
        assert!(
            runtime
                .host()
                .metadata(&checkout.join("demo/config.toml"))
                .await
                .is_err()
        );
        assert_eq!(
            runtime
                .host()
                .read(&runtime.context().home_dir.join(".config/demo/config.toml"))
                .await
                .unwrap(),
            b"managed"
        );
    }
}
