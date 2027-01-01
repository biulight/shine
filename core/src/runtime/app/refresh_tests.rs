//! Refresh phase contracts through the approved production entry point.
use super::*;
use crate::runtime::tests::{assert_only_reads_and_locks, poll_once};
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
    save_manifest(&runtime, &manifest).await;
    runtime
}

async fn load_manifest(rt: &CoreRuntime<InMemoryHost>) -> AppManifest {
    AppManifest::load(rt.host(), &rt.context().shine_dir)
        .await
        .unwrap()
}

async fn save_manifest(rt: &CoreRuntime<InMemoryHost>, manifest: &AppManifest) {
    manifest
        .save(rt.host(), &rt.context().shine_dir)
        .await
        .unwrap();
}

async fn assert_destinations(rt: &CoreRuntime<InMemoryHost>, first: &[u8], second: &[u8]) {
    let dir = rt.context().home_dir.join(".config/demo");
    for (source, expected) in [("first", first), ("second", second)] {
        assert_eq!(rt.host().read(&dir.join(source)).await.unwrap(), expected);
    }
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

async fn refresh_file(
    rt: &CoreRuntime<InMemoryHost>,
    req: AppRefreshPlanRequest,
    plan: &PlanV1,
) -> AppLifecycleReport {
    let approval = PlanApprovalV1::for_reviewed_plan(plan).unwrap();
    let mut interaction = Interaction::new(true);
    rt.refresh_app_generators_approved(req, &approval, &mut NullObserver, &mut interaction)
        .await
        .unwrap()
}

async fn approve_refresh(rt: &CoreRuntime<InMemoryHost>) -> PlanApprovalV1 {
    let plan = rt.plan_app_refresh(request()).await.unwrap();
    assert!(plan.is_ready(), "{plan:#?}");
    PlanApprovalV1::for_reviewed_plan(&plan).unwrap()
}

#[tokio::test]
async fn first_matching_refresh_only_records_generation_and_can_retry() {
    let rt = runtime_with_mode(false, "restart_hint='Restart'").await;
    let (host, state) = (rt.host(), &rt.context().shine_dir);
    let mut manifest = load_manifest(&rt).await;
    manifest.entries[0].uses_env = false;
    save_manifest(&rt, &manifest).await;
    host.fail_write_after(state.join("app-manifest.toml"), 0);
    for entry in &manifest.entries {
        host.fail_write_after(&entry.destination, 0);
    }
    for round in 1..=3 {
        let approval = approve_refresh(&rt).await;
        host.queue_successful_output(b"old");
        host.queue_successful_output(b"old");
        let result = refresh(&rt, &approval, &mut Interaction::new(true)).await;
        assert_eq!(host.process_requests().len(), 2 * round);
        if round == 1 {
            result.unwrap_err();
        } else {
            let report = result.unwrap();
            assert_eq!(report.lifecycle.summary().unchanged, round - 1);
            if round == 2 {
                assert_eq!(
                    report.lifecycle.outcomes[0].effects,
                    [LifecycleEffect::ReceiptWritten]
                );
                assert!(report.files[0].restart_hint.is_none());
                manifest.entries[0].uses_env = true;
            }
        }
        assert_eq!(load_manifest(&rt).await, manifest);
    }
}

#[tokio::test]
async fn first_generation_repair_does_not_publish_other_pending_receipts() {
    let rt = runtime(false).await;
    let host = rt.host();
    let mut manifest = load_manifest(&rt).await;
    manifest.entries[1].uses_env = false;
    save_manifest(&rt, &manifest).await;
    host.remove_file(&manifest.entries[1].destination)
        .await
        .unwrap();
    let approval = approve_refresh(&rt).await;
    host.queue_successful_output(b"next");
    host.queue_successful_output(b"old");
    // Allow the second file's marker, then fail the batch save.
    host.fail_write_after(rt.context().shine_dir.join("app-manifest.toml"), 1);
    refresh(&rt, &approval, &mut Interaction::new(true))
        .await
        .unwrap_err();
    assert_destinations(&rt, b"next", b"old").await;
    manifest.entries[1].uses_env = true;
    assert_eq!(load_manifest(&rt).await, manifest);
    assert_eq!(host.process_requests().len(), 2);
}

#[tokio::test]
async fn first_generation_repair_requires_consent_and_a_durable_marker() {
    use LifecycleEffect::{ReceiptWritten, UserResourcePreserved};
    use LifecycleStatus::{Changed, Failed, Preserved};

    let rt = runtime_with_mode(false, "install_mode='json-merge'\nmanaged_keys=['key']").await;
    let host = rt.host();
    let desired = br#"{"key":1}"#;
    let mut manifest = load_manifest(&rt).await;
    let entry = &mut manifest.entries[1];
    let dest = entry.destination.clone();
    entry.uses_env = false;
    let managed_keys = vec!["key".into()];
    entry.content_hash = managed_json_hash(desired, &managed_keys).unwrap();
    entry.install_strategy = AppInstallStrategy::JsonMerge {
        managed_keys,
        personal_keys: Default::default(),
    };
    save_manifest(&rt, &manifest).await;
    let run = async |force, expected| {
        let req = AppRefreshPlanRequest {
            file: Some("second".into()),
            force,
            ..request()
        };
        let plan = rt.plan_app_refresh(req.clone()).await.unwrap();
        host.queue_successful_output(desired);
        if expected == Changed {
            host.queue_successful_output(b"");
        }
        let report = refresh_file(&rt, req, &plan).await;
        assert_eq!(report.files[0].status, expected);
        report.lifecycle.outcomes[0].effects.clone()
    };
    let edited = br#"{"key":9,"mine":2}"#;
    host.put_file(&dest, edited.to_vec());
    assert_eq!(run(false, Preserved).await, [UserResourcePreserved]);
    assert_eq!(host.read(&dest).await.unwrap(), edited);
    assert_eq!(load_manifest(&rt).await, manifest);
    host.fail_write_after(rt.context().shine_dir.join("app-manifest.toml"), 0);
    assert!(run(true, Failed).await.is_empty());
    assert_eq!(host.read(&dest).await.unwrap(), edited);
    assert_eq!(load_manifest(&rt).await, manifest);

    let partial = br#"{"mine":2}"#;
    host.put_file(&dest, partial.to_vec());
    host.fail_write_after(&dest, 0);
    assert_eq!(run(false, Failed).await, [ReceiptWritten]);
    manifest.entries[1].uses_env = true;
    assert_eq!(host.read(&dest).await.unwrap(), partial);
    assert_eq!(load_manifest(&rt).await, manifest);
    assert_eq!(host.process_requests().len(), 3);
    run(false, Changed).await;
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&host.read(&dest).await.unwrap()).unwrap(),
        serde_json::json!({"key":1,"mine":2})
    );
    assert_eq!(load_manifest(&rt).await, manifest);
    assert_eq!(host.process_requests().len(), 5);
}

#[tokio::test]
async fn explicit_refresh_checks_the_copy_receipt_before_adopting_json_keys() {
    let rt = runtime_with_mode(false, "install_mode='json-merge'\nmanaged_keys=['key']").await;
    let req = AppRefreshPlanRequest {
        file: Some("first".into()),
        ..request()
    };
    let mut manifest = load_manifest(&rt).await;
    let entry = &mut manifest.entries[0];
    let dest = entry.destination.clone();
    let existing = br#"{"key":1,"other":true}"#;
    entry.content_hash = hash_content(existing);
    save_manifest(&rt, &manifest).await;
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
    rt.host().queue_successful_output(br#"{"key":1}"#);
    let report = refresh_file(&rt, req, &plan).await;
    assert_eq!(report.files[0].status, LifecycleStatus::Changed);
    assert_eq!(rt.host().process_requests().len(), 1);
    assert_eq!(
        report.lifecycle.outcomes[0].effects,
        [LifecycleEffect::ReceiptWritten]
    );
    assert_eq!(rt.host().read(&dest).await.unwrap(), existing);
    let receipt = load_manifest(&rt).await;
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

#[tokio::test]
async fn explicit_refresh_cannot_select_a_superseded_destination() {
    let runtime = runtime(false).await;
    let mut manifest = load_manifest(&runtime).await;
    let historical = manifest.entries[0].clone();
    let latest = runtime.context().home_dir.join("relocated");
    runtime.host().put_file(&latest, b"new".to_vec());
    manifest.entries.push(AppEntry {
        destination: latest.clone(),
        content_hash: hash_content(b"new"),
        ..historical.clone()
    });
    save_manifest(&runtime, &manifest).await;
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
    runtime.host().queue_successful_output(b"next");
    runtime.host().queue_successful_output(b"");
    let approval = approve_refresh(&runtime).await;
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
    assert_destinations(&runtime, b"old", b"next").await;
    let receipt = runtime.context().shine_dir.join("app-manifest.toml");
    let operations = runtime.host().operations();
    let trace = &operations[since..];
    let events: Vec<_> = trace
        .iter()
        .filter_map(|operation| match operation {
            HostOperation::Write(path) if path == &receipt => Some("receipt"),
            HostOperation::Run { .. } => Some("run"),
            _ => None,
        })
        .collect();
    assert_eq!(events, ["run", "run", "receipt", "run"]);
}
#[tokio::test]
async fn refresh_admin_denial_and_failed_final_receipt_do_not_run_hooks() {
    for deny in [true, false] {
        let runtime = runtime(deny).await;
        let receipt = runtime.context().shine_dir.join("app-manifest.toml");
        let before = runtime.host().read(&receipt).await.unwrap();
        let approval = approve_refresh(&runtime).await;
        if !deny {
            runtime.host().fail_write_after(&receipt, 0);
        }
        for _ in 0..2 {
            runtime.host().queue_successful_output(b"next");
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
        let expected: &[u8] = if deny { b"old" } else { b"next" };
        assert_destinations(&runtime, expected, expected).await;
        if deny {
            assert_only_reads_and_locks(&runtime.host().operations()[since..]);
        }
    }
}

#[tokio::test]
async fn refresh_selection_preserves_declared_order_and_requires_exact_receipt_owner() {
    for foreign in [false, true] {
        let runtime = runtime(false).await;
        let mut manifest = load_manifest(&runtime).await;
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
        save_manifest(&runtime, &manifest).await;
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
            runtime.host().queue_successful_output(b"next");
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
        let after = load_manifest(&runtime).await;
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
    let approval = approve_refresh(&runtime).await;
    let receipt = runtime.context().shine_dir.join("app-manifest.toml");
    let before = runtime.host().read(&receipt).await.unwrap();
    let guard = runtime.host().acquire_privileged_operation().await.unwrap();
    runtime.host().queue_successful_output(b"next");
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
    assert_destinations(&runtime, b"old", b"old").await;
}

#[tokio::test]
async fn refresh_revalidates_receipts_after_waiting_for_the_lifecycle_lock() {
    let runtime = runtime(true).await;
    let approval = approve_refresh(&runtime).await;
    let guard = runtime.acquire_app_lifecycle_operation().await.unwrap();
    let mut interaction = Interaction::new(true);
    let since = runtime.host().operations().len();
    let pending = expect_pending(refresh(&runtime, &approval, &mut interaction)).await;
    assert_eq!(
        runtime.host().operations().len(),
        since,
        "no state capture before acquiring the lock"
    );
    let mut manifest = load_manifest(&runtime).await;
    manifest.entries[0].content_hash = hash_content(b"changed while waiting");
    save_manifest(&runtime, &manifest).await;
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
    let mut manifest = load_manifest(&runtime).await;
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
    save_manifest(&runtime, &manifest).await;
    assert_eq!(runtime.plan_app_refresh(request()).await.unwrap(), plan);
    for _ in 0..2 {
        runtime.host().queue_successful_output(b"next");
    }
    drop(guard);
    let report = pending.await.unwrap();
    assert!(
        report
            .files
            .iter()
            .all(|file| file.status == LifecycleStatus::Changed)
    );
    let after = load_manifest(&runtime).await;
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
    let error = interrupted
        .install_apps_approved(
            install,
            &approval,
            &mut NullObserver,
            &mut Interaction::new(true),
        )
        .await
        .unwrap_err();
    let error = format!("{error:#}");
    assert!(
        error.contains("failed to write app manifest") && error.contains("shine app recover"),
        "{error}"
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
        let approval = approve_refresh(&runtime).await;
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
