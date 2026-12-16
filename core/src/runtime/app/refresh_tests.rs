//! Refresh phase contracts through the approved production entry point.
use super::*;
use crate::runtime::tests::poll_once;
use crate::runtime::{
    AppRefreshPlanRequest, HostOperation, InMemoryHost, NullObserver, PresetSnapshot,
    PresetSourceKind, ProcessOutput, RuntimeContext, RuntimePlatform,
};
use std::{future::Future, pin::Pin};

struct Interaction {
    allow: bool,
    calls: usize,
}
impl Interaction {
    fn new(allow: bool) -> Self {
        Self { allow, calls: 0 }
    }
}

impl RuntimeInteraction for Interaction {
    fn confirm(&mut self, _: &'static str, default: bool) -> Result<bool> {
        Ok(default)
    }
    fn authorize_admin<'a>(
        &'a mut self,
        _: usize,
    ) -> Pin<Box<dyn Future<Output = Result<bool>> + Send + 'a>> {
        self.calls += 1;
        Box::pin(async { Ok(self.allow) })
    }
    fn select_many(
        &mut self,
        _: &'static str,
        _: &[String],
        defaults: &[String],
    ) -> Result<Vec<String>> {
        Ok(defaults.to_vec())
    }
}
async fn runtime(admin: bool) -> CoreRuntime<InMemoryHost> {
    runtime_with_mode(admin, "").await
}

async fn runtime_with_mode(admin: bool, mode: &str) -> CoreRuntime<InMemoryHost> {
    let root = std::env::temp_dir().join("shine-refresh-phases");
    let mut context = RuntimeContext::isolated(
        root.join("home"),
        root.join("state"),
        root.join("presets"),
        root.join("bin"),
        RuntimePlatform::current(),
    );
    context.env.insert("ENABLE".into(), "1".into());
    let mut metadata = String::from(
        "metadata_schema_version = 2\ndest = '~/.config/demo'\npost_upgrade = { script = 'hook.sh' }\n[artifact]\nscript='hook.sh'\nteardown='hook.sh'\n[permissions]\nschema_version = 2\nopaque_code = 'unrestricted'\nenvironment = [{ name = 'ENABLE', sensitivity = 'plain' }]\n",
    );
    for source in ["first", "second"] {
        metadata.push_str(&format!("[[files]]\nsource = '{source}'\nrequires_admin = {admin}\n{mode}\ngenerator = {{ script = 'generate.sh', when_env = 'ENABLE', env = [{{ source = 'ENABLE', sensitivity = 'plain' }}], auto = false }}\n"));
    }
    let runtime = CoreRuntime::new(
        InMemoryHost::new(),
        context,
        PresetSnapshot::builder(PresetSourceKind::Embedded)
            .file("app/demo/shine.toml", metadata.into_bytes())
            .file("app/demo/first", b"fallback".to_vec())
            .file("app/demo/second", b"fallback".to_vec())
            .file("app/demo/generate.sh", b"#!/bin/sh\nexit 0\n".to_vec())
            .file("app/demo/hook.sh", b"#!/bin/sh\nexit 0\n".to_vec())
            .build(),
    );
    let mut manifest = AppManifest::default();
    for source in ["first", "second"] {
        let destination = runtime.context().home_dir.join(".config/demo").join(source);
        runtime.host().put_file(&destination, b"old".to_vec());
        manifest.upsert(AppEntry {
            source: format!("app/demo/{source}"),
            destination,
            backup: None,
            content_hash: hash_content(b"old"),
            install_strategy: AppInstallStrategy::Copy,
            uses_env: true,
            requires_admin: admin,
        });
    }
    manifest
        .save(runtime.host(), &runtime.context().shine_dir)
        .await
        .unwrap();
    runtime
}
fn request() -> AppRefreshPlanRequest {
    AppRefreshPlanRequest {
        category: "demo".into(),
        file: None,
        force: false,
        input_versions: Default::default(),
    }
}
async fn refresh(
    runtime: &CoreRuntime<InMemoryHost>,
    approval: &PlanApprovalV1,
    interaction: &mut Interaction,
) -> Result<AppLifecycleReport> {
    runtime
        .refresh_app_generators_approved(request(), approval, &mut NullObserver, interaction)
        .await
}

#[tokio::test]
async fn explicit_refresh_checks_the_copy_receipt_before_adopting_json_keys() {
    let rt = runtime_with_mode(false, "install_mode='json-merge'\nmanaged_keys=['key']").await;
    let req = AppRefreshPlanRequest {
        file: Some("first".into()),
        ..request()
    };
    let mut manifest = AppManifest::load(rt.host(), &rt.context().shine_dir)
        .await
        .unwrap();
    let entry = &mut manifest.entries[0];
    let dest = entry.destination.clone();
    let existing = br#"{"key":1,"other":true}"#;
    entry.content_hash = hash_content(existing);
    manifest
        .save(rt.host(), &rt.context().shine_dir)
        .await
        .unwrap();
    rt.host()
        .put_file(&dest, br#"{"key":1,"other":false}"#.to_vec());
    let edited = rt.plan_app_refresh(req.clone()).await.unwrap();
    assert!(edited.steps.iter().any(|step| {
        step.diagnostic_codes
            .iter()
            .any(|code| code == "app_user_modified")
    }));
    rt.host().put_file(&dest, existing.to_vec());
    let plan = rt.plan_app_refresh(req.clone()).await.unwrap();
    assert!(plan.is_ready(), "{plan:#?}");
    assert!(!plan.steps.iter().any(|step| {
        step.diagnostic_codes
            .iter()
            .any(|code| code == "app_user_modified")
    }));
    let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
    queue_successful_output(rt.host(), br#"{"key":1}"#);
    queue_successful_output(rt.host(), b"");
    let report = rt
        .refresh_app_generators_approved(
            req,
            &approval,
            &mut NullObserver,
            &mut Interaction::new(true),
        )
        .await
        .unwrap();
    assert_eq!(report.files[0].status, LifecycleStatus::Changed);
    assert_eq!(
        report.lifecycle.outcomes[0].effects,
        [LifecycleEffect::ReceiptWritten]
    );
    assert_eq!(rt.host().read(&dest).await.unwrap(), existing);
    let receipt = AppManifest::load(rt.host(), &rt.context().shine_dir)
        .await
        .unwrap();
    let entry = receipt.find_by_dest(&dest).unwrap();
    assert_eq!(
        entry.install_strategy,
        AppInstallStrategy::JsonMerge {
            managed_keys: vec!["key".into()],
            personal_keys: Default::default()
        }
    );
    assert_eq!(
        installed_strategy_hash(&entry.install_strategy, existing).unwrap(),
        Some(entry.content_hash)
    );
}

#[tokio::test]
async fn private_app_journal_invalidates_refresh_and_both_artifact_approvals() {
    use crate::runtime::secret_files::{
        SecretFileObservation, SecretObservation, managed::JOURNAL,
    };
    use crate::runtime::{AppArtifactAction, AppArtifactPlanRequest};

    struct Interrupted;
    impl SecretFileObservation for Interrupted {
        fn observe(&self, _: &Path) -> Result<Option<SecretObservation>> {
            unreachable!("specialized plans do not observe secret targets")
        }
        fn state(&self, name: &str) -> Result<Option<zeroize::Zeroizing<Vec<u8>>>> {
            assert_eq!(name, JOURNAL);
            Ok(Some(zeroize::Zeroizing::new(
                b"private journal contents".to_vec(),
            )))
        }
    }

    let rt = runtime(false).await;
    let approval =
        PlanApprovalV1::for_reviewed_plan(&rt.plan_app_refresh(request()).await.unwrap()).unwrap();
    let mut artifacts = Vec::new();
    for action in [AppArtifactAction::Apply, AppArtifactAction::Remove] {
        let req = AppArtifactPlanRequest {
            category: "demo".into(),
            action,
            input_versions: Default::default(),
        };
        let plan = rt.plan_app_artifact(req.clone()).await.unwrap();
        artifacts.push((req, PlanApprovalV1::for_reviewed_plan(&plan).unwrap()));
    }
    let rt = rt.with_secret_file_observer(std::sync::Arc::new(Interrupted));
    let since = rt.host().operations().len();
    let assert_blocked = |plan: PlanV1| {
        assert!(!plan.is_ready());
        assert!(plan.steps.iter().any(|step| {
            step.diagnostic_codes
                .iter()
                .any(|code| code == "app_recovery_required")
        }));
        assert!(
            !serde_json::to_string(&plan)
                .unwrap()
                .contains("private journal contents")
        );
    };
    assert_blocked(rt.plan_app_refresh(request()).await.unwrap());
    assert!(
        refresh(&rt, &approval, &mut Interaction::new(true))
            .await
            .is_err()
    );
    for (req, approval) in artifacts {
        assert_blocked(rt.plan_app_artifact(req.clone()).await.unwrap());
        assert!(
            rt.run_app_artifact_approved(req, &approval, &mut NullObserver)
                .await
                .is_err()
        );
    }
    assert_only_reads_and_locks(&rt.host().operations()[since..]);
}

async fn expect_pending<F: Future>(future: F) -> Pin<Box<F>> {
    let mut future = Box::pin(future);
    assert!(
        poll_once(future.as_mut()).await.is_pending(),
        "refresh finished while the lifecycle lock was held"
    );
    future
}

fn queue_successful_output(host: &InMemoryHost, stdout: &[u8]) {
    host.queue_process_output(Ok(ProcessOutput {
        exit_code: Some(0),
        stdout: stdout.to_vec(),
        ..Default::default()
    }));
}

#[track_caller]
fn assert_only_reads_and_locks(operations: &[HostOperation]) {
    for operation in operations {
        assert!(
            matches!(
                operation,
                HostOperation::Read(_) | HostOperation::AcquireOperationLock(_)
            ),
            "unexpected host operation: {operation:?}"
        );
    }
}

#[tokio::test]
async fn explicit_refresh_cannot_select_a_superseded_destination() {
    let runtime = runtime(false).await;
    let mut manifest = AppManifest::load(runtime.host(), &runtime.context().shine_dir)
        .await
        .unwrap();
    let historical = manifest.entries[0].clone();
    let latest = runtime.context().home_dir.join("relocated");
    runtime.host().put_file(&latest, b"new".to_vec());
    manifest.entries.push(AppEntry {
        destination: latest.clone(),
        content_hash: hash_content(b"new"),
        ..historical.clone()
    });
    manifest
        .save(runtime.host(), &runtime.context().shine_dir)
        .await
        .unwrap();
    let req = AppRefreshPlanRequest {
        file: Some("first".into()),
        ..request()
    };
    let since = runtime.host().operations().len();
    assert!(
        runtime
            .plan_app_refresh(req)
            .await
            .unwrap_err()
            .to_string()
            .contains("latest installation receipt records a different destination")
    );
    assert_only_reads_and_locks(&runtime.host().operations()[since..]);
    assert_eq!(
        runtime.host().read(&historical.destination).await.unwrap(),
        b"old"
    );
    assert_eq!(runtime.host().read(&latest).await.unwrap(), b"new");
}

#[tokio::test]
async fn refresh_continues_after_file_failure_saves_once_and_runs_hooks_after_receipt() {
    let runtime = runtime(false).await;
    runtime.host().queue_process_output(Ok(ProcessOutput {
        exit_code: Some(1),
        stderr: b"private diagnostic".to_vec(),
        ..Default::default()
    }));
    queue_successful_output(runtime.host(), b"next");
    queue_successful_output(runtime.host(), b"");
    let plan = runtime.plan_app_refresh(request()).await.unwrap();
    assert!(plan.is_ready(), "{plan:#?}");
    let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
    let since = runtime.host().operations().len();
    let report = refresh(&runtime, &approval, &mut Interaction::new(true))
        .await
        .unwrap();
    assert_eq!(
        report
            .files
            .iter()
            .map(|file| file.status)
            .collect::<Vec<_>>(),
        [LifecycleStatus::Failed, LifecycleStatus::Changed]
    );
    assert!(!format!("{report:?}").contains("private diagnostic"));
    let destination = runtime.context().home_dir.join(".config/demo");
    assert_eq!(
        runtime
            .host()
            .read(&destination.join("first"))
            .await
            .unwrap(),
        b"old"
    );
    assert_eq!(
        runtime
            .host()
            .read(&destination.join("second"))
            .await
            .unwrap(),
        b"next"
    );
    let receipt = runtime.context().shine_dir.join("app-manifest.toml");
    let operations = runtime.host().operations();
    let trace = &operations[since..];
    let writes = trace
        .iter()
        .enumerate()
        .filter(|(_, op)| matches!(op, HostOperation::Write(path) if path == &receipt))
        .map(|(i, _)| i)
        .collect::<Vec<_>>();
    assert_eq!(writes.len(), 1);
    let runs = trace
        .iter()
        .enumerate()
        .filter(|(_, op)| matches!(op, HostOperation::Run { .. }))
        .map(|(i, _)| i)
        .collect::<Vec<_>>();
    assert_eq!(runs.len(), 3);
    assert!(runs[1] < writes[0] && writes[0] < runs[2]);
}
#[tokio::test]
async fn refresh_admin_denial_and_failed_final_receipt_do_not_run_hooks() {
    for deny in [true, false] {
        let runtime = runtime(deny).await;
        let receipt = runtime.context().shine_dir.join("app-manifest.toml");
        let before = runtime.host().read(&receipt).await.unwrap();
        let plan = runtime.plan_app_refresh(request()).await.unwrap();
        assert!(plan.is_ready(), "{plan:#?}");
        let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
        if !deny {
            runtime.host().fail_write_after(&receipt, 0);
        }
        for _ in 0..2 {
            queue_successful_output(runtime.host(), b"next");
        }
        let since = runtime.host().operations().len();
        let mut interaction = Interaction::new(!deny);
        assert!(
            refresh(&runtime, &approval, &mut interaction)
                .await
                .is_err()
        );
        assert_eq!(interaction.calls, usize::from(deny));
        assert_eq!(runtime.host().read(&receipt).await.unwrap(), before);
        assert!(
            runtime
                .app_operation_journal_bytes()
                .await
                .unwrap()
                .is_none()
        );
        assert!(runtime.plan_app_operation_recovery().await.is_err());
        assert_eq!(
            runtime.host().process_requests().len(),
            if deny { 0 } else { 2 }
        );
        for source in ["first", "second"] {
            assert_eq!(
                runtime
                    .host()
                    .read(&runtime.context().home_dir.join(".config/demo").join(source))
                    .await
                    .unwrap(),
                if deny {
                    b"old".as_slice()
                } else {
                    b"next".as_slice()
                }
            );
        }
        if deny {
            assert_only_reads_and_locks(&runtime.host().operations()[since..]);
        }
    }
}

#[tokio::test]
async fn refresh_selection_preserves_declared_order_and_requires_exact_receipt_owner() {
    for foreign in [false, true] {
        let runtime = runtime(false).await;
        let mut manifest = AppManifest::load(runtime.host(), &runtime.context().shine_dir)
            .await
            .unwrap();
        // Receipt order must not decide generator order.
        manifest.entries.reverse();
        if foreign {
            manifest
                .entries
                .iter_mut()
                .find(|entry| entry.source == "app/demo/first")
                .unwrap()
                .source = "app/other/first".into();
        }
        manifest
            .save(runtime.host(), &runtime.context().shine_dir)
            .await
            .unwrap();
        let receipt = runtime.context().shine_dir.join("app-manifest.toml");
        let before = runtime.host().read(&receipt).await.unwrap();
        let since = runtime.host().operations().len();
        let plan = runtime.plan_app_refresh(request()).await.unwrap();
        let selected = plan
            .steps
            .iter()
            .filter_map(|step| step.resource.as_deref())
            .filter(|resource| resource.starts_with("generator:"))
            .collect::<Vec<_>>();
        assert_eq!(
            selected,
            if foreign {
                vec!["generator:second"]
            } else {
                vec!["generator:first", "generator:second"]
            }
        );
        if foreign {
            let mut targeted = request();
            targeted.file = Some("first".into());
            assert_eq!(
                runtime
                    .plan_app_refresh(targeted)
                    .await
                    .unwrap_err()
                    .to_string(),
                "app 'demo' generated file is not installed: first; run `shine install app/demo` to install it before refreshing"
            );
        }
        assert!(
            runtime.host().operations()[since..]
                .iter()
                .all(|operation| matches!(operation, HostOperation::Read(_)))
        );
        assert_eq!(runtime.host().read(&receipt).await.unwrap(), before);
        for _ in 0..if foreign { 1 } else { 2 } {
            queue_successful_output(runtime.host(), b"next");
        }
        let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
        let report = refresh(&runtime, &approval, &mut Interaction::new(true))
            .await
            .unwrap();
        assert_eq!(
            report
                .files
                .iter()
                .map(|file| file.source.to_str().unwrap())
                .collect::<Vec<_>>(),
            if foreign {
                vec!["second"]
            } else {
                vec!["first", "second"]
            }
        );
        let after = AppManifest::load(runtime.host(), &runtime.context().shine_dir)
            .await
            .unwrap();
        for file in &report.files {
            assert_eq!(
                after.find_by_dest(&file.destination).unwrap().content_hash,
                hash_content(b"next")
            );
        }
        if foreign {
            assert_eq!(
                after.find_by_source("app/other/first"),
                manifest.find_by_source("app/other/first")
            );
            assert_eq!(
                runtime
                    .host()
                    .read(&runtime.context().home_dir.join(".config/demo/first"))
                    .await
                    .unwrap(),
                b"old"
            );
        }
    }
}

#[tokio::test]
async fn refresh_rechecks_inputs_after_privileged_wait_before_writing_or_running_more_code() {
    let inputs = crate::runtime::tests::ChangingInputs::default();
    let runtime = runtime(true)
        .await
        .with_configuration_check(Box::new(inputs.clone()));
    let plan = runtime.plan_app_refresh(request()).await.unwrap();
    let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
    let receipt = runtime.context().shine_dir.join("app-manifest.toml");
    let before = runtime.host().read(&receipt).await.unwrap();
    let guard = runtime.host().acquire_privileged_operation().await.unwrap();
    queue_successful_output(runtime.host(), b"next");
    let mut interaction = Interaction::new(true);
    let pending = expect_pending(refresh(&runtime, &approval, &mut interaction)).await;
    assert_eq!(runtime.host().process_requests().len(), 1);
    inputs.invalidate();
    drop(guard);
    let report = pending.await.unwrap();
    assert_eq!(report.files.len(), 2);
    assert!(
        report
            .files
            .iter()
            .all(|file| file.status == LifecycleStatus::Failed)
    );
    assert_eq!(runtime.host().process_requests().len(), 1);
    assert_eq!(runtime.host().read(&receipt).await.unwrap(), before);
    for file in ["first", "second"] {
        assert_eq!(
            runtime
                .host()
                .read(&runtime.context().home_dir.join(".config/demo").join(file))
                .await
                .unwrap(),
            b"old"
        );
    }
}

#[tokio::test]
async fn refresh_revalidates_receipts_after_waiting_for_the_lifecycle_lock() {
    let runtime = runtime(true).await;
    let plan = runtime.plan_app_refresh(request()).await.unwrap();
    let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
    let guard = runtime.acquire_app_lifecycle_operation().await.unwrap();
    let mut interaction = Interaction::new(true);
    let since = runtime.host().operations().len();
    let pending = expect_pending(refresh(&runtime, &approval, &mut interaction)).await;
    assert_eq!(
        runtime.host().operations().len(),
        since,
        "no state capture before acquiring the lock"
    );
    let mut manifest = AppManifest::load(runtime.host(), &runtime.context().shine_dir)
        .await
        .unwrap();
    manifest.entries[0].content_hash = hash_content(b"changed while waiting");
    manifest
        .save(runtime.host(), &runtime.context().shine_dir)
        .await
        .unwrap();
    let receipt = runtime.context().shine_dir.join("app-manifest.toml");
    let changed = runtime.host().read(&receipt).await.unwrap();
    let since = runtime.host().operations().len();
    drop(guard);
    let error = pending.await.unwrap_err();
    assert_eq!(
        error.downcast_ref::<crate::plan::PlanApprovalError>(),
        Some(&crate::plan::PlanApprovalError::PlanChanged)
    );
    assert_eq!(interaction.calls, 0);
    assert!(runtime.host().process_requests().is_empty());
    assert_only_reads_and_locks(&runtime.host().operations()[since..]);
    assert_eq!(runtime.host().read(&receipt).await.unwrap(), changed);
}

#[tokio::test]
async fn refresh_preserves_unrelated_receipts_added_while_waiting_for_the_lock() {
    let runtime = runtime(false).await;
    let plan = runtime.plan_app_refresh(request()).await.unwrap();
    let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
    let guard = runtime.acquire_app_lifecycle_operation().await.unwrap();
    let mut interaction = Interaction::new(true);
    let pending = expect_pending(refresh(&runtime, &approval, &mut interaction)).await;
    let mut manifest = AppManifest::load(runtime.host(), &runtime.context().shine_dir)
        .await
        .unwrap();
    let unrelated = AppEntry {
        source: "app/other/config".into(),
        destination: runtime.context().home_dir.join(".config/other/config"),
        backup: Some(runtime.context().home_dir.join(".config/other/config.bak")),
        content_hash: hash_content(b"unrelated"),
        install_strategy: AppInstallStrategy::Copy,
        uses_env: false,
        requires_admin: false,
    };
    runtime
        .host()
        .put_file(&unrelated.destination, b"unrelated".to_vec());
    manifest.upsert(unrelated.clone());
    manifest
        .save(runtime.host(), &runtime.context().shine_dir)
        .await
        .unwrap();
    assert_eq!(runtime.plan_app_refresh(request()).await.unwrap(), plan);
    for _ in 0..2 {
        queue_successful_output(runtime.host(), b"next");
    }
    drop(guard);
    let report = pending.await.unwrap();
    assert!(
        report
            .files
            .iter()
            .all(|file| file.status == LifecycleStatus::Changed)
    );
    let after = AppManifest::load(runtime.host(), &runtime.context().shine_dir)
        .await
        .unwrap();
    assert_eq!(after.find_by_source(&unrelated.source), Some(&unrelated));
    assert_eq!(
        runtime.host().read(&unrelated.destination).await.unwrap(),
        b"unrelated"
    );
    for source in ["first", "second"] {
        assert_eq!(
            after
                .find_by_source(&format!("app/demo/{source}"))
                .unwrap()
                .content_hash,
            hash_content(b"next")
        );
    }
    // Completion releases the guard after receipt persistence and hooks.
    let mut next = Box::pin(runtime.acquire_app_lifecycle_operation());
    assert!(matches!(
        poll_once(next.as_mut()).await,
        std::task::Poll::Ready(Ok(_))
    ));
}

#[tokio::test]
async fn refresh_waiting_on_lock_never_recovers_an_interrupted_operation_implicitly() {
    // Obtain a real journal from an approved static install whose receipt save fails.
    let original = runtime(false).await;
    let interrupted = CoreRuntime::new(InMemoryHost::new(), original.context().clone(),
        PresetSnapshot::builder(PresetSourceKind::Embedded)
            .file("app/other/shine.toml", b"dest = '~/.config/other'\n[permissions]\nschema_version = 1\n[[files]]\nsource = 'config'\n".to_vec())
            .file("app/other/config", b"interrupted".to_vec()).build());
    let install = crate::runtime::AppPlanRequest {
        operation: LifecycleOperation::Install,
        target: Some("other".into()),
        force: false,
        purge: false,
        prune_stale: false,
        adopt_json_keys: Default::default(),
        input_versions: Default::default(),
    };
    let approval =
        PlanApprovalV1::for_reviewed_plan(&interrupted.plan_apps(install.clone()).await.unwrap())
            .unwrap();
    interrupted
        .host()
        .fail_write_after(interrupted.context().shine_dir.join("app-manifest.toml"), 0);
    assert!(
        interrupted
            .install_apps_approved(
                install,
                &approval,
                &mut NullObserver,
                &mut Interaction::new(true)
            )
            .await
            .unwrap_err()
            .to_string()
            .contains("failed to write app manifest")
    );
    let journal_path = original
        .context()
        .shine_dir
        .join(crate::runtime::APP_OPERATION_JOURNAL_FILE);
    let journal = interrupted.host().read(&journal_path).await.unwrap();
    let resource = original.context().home_dir.join(".config/other/config");
    let content = interrupted.host().read(&resource).await.unwrap();
    let mut future: toml::Value = toml::from_slice(&journal).unwrap();
    future["schema_version"] = toml::Value::Integer(999);

    for (journal, valid) in [
        (journal, true),
        (b"corrupt journal".to_vec(), false),
        (toml::to_string(&future).unwrap().into_bytes(), false),
    ] {
        let runtime = runtime(true).await;
        let plan = runtime.plan_app_refresh(request()).await.unwrap();
        let approval = PlanApprovalV1::for_reviewed_plan(&plan).unwrap();
        let receipt = runtime.context().shine_dir.join("app-manifest.toml");
        let before = runtime.host().read(&receipt).await.unwrap();
        let guard = runtime.acquire_app_lifecycle_operation().await.unwrap();
        let mut interaction = Interaction::new(true);
        let pending = expect_pending(refresh(&runtime, &approval, &mut interaction)).await;
        runtime.host().put_file(&journal_path, journal.clone());
        runtime.host().put_file(&resource, content.clone());
        let since = runtime.host().operations().len();
        drop(guard);
        let error = pending.await.unwrap_err();
        if valid {
            assert_eq!(
                error.downcast_ref::<crate::plan::PlanApprovalError>(),
                Some(&crate::plan::PlanApprovalError::PlanNotReady)
            );
            let blocked = runtime.plan_app_refresh(request()).await.unwrap();
            assert!(!blocked.is_ready());
            assert!(blocked.steps.iter().any(|step| {
                step.diagnostic_codes
                    .iter()
                    .any(|code| code == "app_recovery_required")
            }));
        } else {
            assert!(runtime.plan_app_refresh(request()).await.is_err());
        }
        assert_eq!(interaction.calls, 0);
        assert!(runtime.host().process_requests().is_empty());
        assert_only_reads_and_locks(&runtime.host().operations()[since..]);
        assert_eq!(runtime.host().read(&journal_path).await.unwrap(), journal);
        assert_eq!(runtime.host().read(&resource).await.unwrap(), content);
        assert_eq!(runtime.host().read(&receipt).await.unwrap(), before);
        if valid {
            // Only separately approved recovery may remove the interrupted resource/journal.
            let recovery = runtime.plan_app_operation_recovery().await.unwrap();
            let approval = PlanApprovalV1::for_reviewed_plan(&recovery).unwrap();
            let report = runtime
                .recover_app_operation_approved(&approval)
                .await
                .unwrap();
            assert_eq!(report.rolled_back_actions.len(), 1);
            assert!(runtime.host().read(&resource).await.is_err());
            assert!(runtime.host().read(&journal_path).await.is_err());
            assert_eq!(runtime.host().read(&receipt).await.unwrap(), before);
            assert!(
                runtime
                    .plan_app_refresh(request())
                    .await
                    .unwrap()
                    .is_ready()
            );
        }
    }
}
